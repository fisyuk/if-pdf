//! «Ленивый арбитр» однопроходного эталона (бриф S1-36, Р8 (б)): однопроходный кадр gs
//! (`frame=single`) молча теряет содержимое на части больших страниц (`docs/tasks/S1-36/
//! measurements.md` §4), а полосы gs (`frame=bands`) целы, но отличаются от однопроходного
//! сдвигом края на 1 (§2). Арбитр сравнивает два выхода gs одной страницы по пластинам:
//! - разницы только «сдвиг края» (значение пикселя есть в окне 3 × 3 другого выхода, и
//!   наоборот — правило `method/shiftcheck.py`) — однопроходный цел;
//! - **признак потери** — пластины нет у однопроходного или однопроходный «площе» полос:
//!   среди пикселей вне сдвига доля нулевых или ровных (окно 3 × 3 одного значения) у него
//!   больше, чем у полос, на [`FLATTER`] — однопроходный неполон;
//! - иначе — «разбор»: разница вне сдвига без признака потери.
//!
//! Композит не сравнивается: у `tiffsep` он производный от пластин.
use crate::{Plane, Rendered, Samples};

pub mod rows;

/// Порог «площе» (бриф S1-36, Р8 (б)): доля нулевых или ровных пикселей вне сдвига у
/// однопроходного выхода больше, чем у полос, не меньше чем на эту долю (замер `prod-2`
/// при 1200 dpi, `docs/tasks/S1-36/measurements.md`, «Посадка 1», шаг 1).
pub const FLATTER: f64 = 0.25;

/// Пластина: однопроходный против полос.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlaneCheck {
    /// Номер пластины в выходе полос.
    pub index: usize,
    /// Разных пикселей.
    pub diff: u64,
    /// Из них «сдвиг края на 1».
    pub shift: u64,
    /// Вне сдвига: нулевых или ровных у однопроходного и у полос.
    pub flat_single: u64,
    pub flat_bands: u64,
}

impl PlaneCheck {
    /// Разных пикселей вне сдвига.
    pub fn other(&self) -> u64 {
        self.diff - self.shift
    }

    /// Однопроходный «площе» полос: доля нулевых или ровных вне сдвига больше на `margin`.
    pub fn flatter(&self, margin: f64) -> bool {
        let other = self.other();
        other > 0 && (self.flat_single as f64 - self.flat_bands as f64) >= margin * other as f64
    }
}

/// Итог сравнения однопроходного выхода с полосами.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arbitration {
    /// Пластин полос, которых нет у однопроходного (по имени).
    pub missing: usize,
    /// Пластин однопроходного, которых нет у полос.
    pub extra: usize,
    pub size_equal: bool,
    /// Пластины, общие по имени, с разницей (без разницы — не перечисляются).
    pub planes: Vec<PlaneCheck>,
}

/// Решение арбитра и прочие причины выбора эталона итога (ревью диффа посадки 1 S1-36,
/// Ж8 и вопрос 1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    /// Только «сдвиг края»: однопроходный цел, итог страницы — по нему.
    Intact,
    /// Признак потери: эталон — полосы.
    Incomplete,
    /// Разница вне сдвига без признака потери: итог «разбор».
    Unexplained,
    /// Однопроходный gs дал строку отказа (`gs.error`): эталон — полосы. Не итог
    /// [`Arbitration::decision`].
    Error,
    /// Однопроходный gs снят сторожем (`gs.memory`): эталон — полосы. Не итог
    /// [`Arbitration::decision`].
    Memory,
    /// Признак был, полос нет («нет эталона» у полос): итог — по однопроходному. Не итог
    /// [`Arbitration::decision`].
    NoBands,
}

impl Decision {
    /// Все решения: порядок кодов отчёта.
    pub const ALL: [Self; 6] = [
        Self::Intact,
        Self::Incomplete,
        Self::Unexplained,
        Self::Error,
        Self::Memory,
        Self::NoBands,
    ];

    /// Код в отчёте и в построчных итогах.
    pub fn code(self) -> &'static str {
        match self {
            Self::Intact => "intact",
            Self::Incomplete => "incomplete",
            Self::Unexplained => "unexplained",
            Self::Error => "error",
            Self::Memory => "memory",
            Self::NoBands => "no_bands",
        }
    }

    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.code() == code)
    }

    /// Отказ однопроходного gs, после которого эталон — полосы (ревью диффа посадки 1,
    /// вопрос 1; Р8 (г)): `gs.error` и `gs.memory`. Прочие коды — «нет эталона».
    pub fn after_single(code: &str) -> Option<Self> {
        match code {
            "gs.error" => Some(Self::Error),
            "gs.memory" => Some(Self::Memory),
            _ => None,
        }
    }

    /// Однопроходный не годится в эталон: эталон итога — полосы.
    pub fn loses_single(self) -> bool {
        matches!(self, Self::Incomplete | Self::Error | Self::Memory)
    }
}

impl Arbitration {
    pub fn decision(&self, margin: f64) -> Decision {
        if self.missing > 0 {
            return Decision::Incomplete;
        }
        if !self.size_equal || self.extra > 0 {
            return Decision::Unexplained;
        }
        if self.planes.iter().all(|p| p.other() == 0) {
            return Decision::Intact;
        }
        if self.planes.iter().any(|p| p.flatter(margin)) {
            Decision::Incomplete
        } else {
            Decision::Unexplained
        }
    }
}

/// Сравнить однопроходный выход `single` с полосами `bands` по пластинам (по имени).
pub fn check(single: &Rendered, bands: &Rendered) -> Arbitration {
    let mut out = Arbitration {
        size_equal: (single.width, single.height) == (bands.width, bands.height),
        ..Arbitration::default()
    };
    let find = |plates: &[Plane], name: &[u8]| plates.iter().position(|p| p.name == name);
    out.extra = single
        .plates
        .iter()
        .filter(|p| find(&bands.plates, &p.name).is_none())
        .count();
    for (index, plate) in bands.plates.iter().enumerate() {
        let Some(k) = find(&single.plates, &plate.name) else {
            out.missing += 1;
            continue;
        };
        if !out.size_equal {
            continue;
        }
        let Some(other) = single.plates.get(k) else {
            continue;
        };
        let (w, h) = (bands.width as usize, bands.height as usize);
        let check = match (&other.ink, &plate.ink) {
            (Samples::U8(a), Samples::U8(b)) => plane(a, b, w, h),
            (Samples::U16(a), Samples::U16(b)) => plane(a, b, w, h),
            _ => PlaneCheck {
                diff: 1,
                ..PlaneCheck::default()
            },
        };
        if check.diff > 0 {
            out.planes.push(PlaneCheck { index, ..check });
        }
    }
    out
}

/// Целые пластины однопроходного (ревью диффа посадки 1, вопрос 2; решение координатора
/// 6): есть у полос под тем же именем и отличаются от них не больше «сдвига края» — их
/// сверяют с однопроходным (полосы gs против однопроходного сдвигают края с перекосом
/// знака, `measurements.md`, «Вопрос 2»). Пластины — переносом из `single`; при разном
/// размере растров — ни одной.
pub fn intact(single: Rendered, bands: &Rendered, check: &Arbitration) -> Vec<Plane> {
    if !check.size_equal || single.bits != bands.bits {
        return Vec::new();
    }
    let other = |index: usize| {
        check
            .planes
            .iter()
            .find(|p| p.index == index)
            .map_or(0, PlaneCheck::other)
    };
    let mut plates = single.plates;
    let mut out = Vec::new();
    for (index, plate) in bands.plates.iter().enumerate() {
        if other(index) > 0 {
            continue;
        }
        if let Some(k) = plates.iter().position(|p| p.name == plate.name) {
            out.push(plates.swap_remove(k));
        }
    }
    out
}

/// Эталон по пластинам: пластины `bands` с именами из `kept` заменяются ими (композит —
/// полос). Итог — число замен.
pub fn mix(bands: &mut Rendered, kept: Vec<Plane>) -> u32 {
    let mut n = 0;
    for plate in kept {
        if let Some(slot) = bands.plates.iter_mut().find(|p| p.name == plate.name) {
            *slot = plate;
            n += 1;
        }
    }
    n
}

/// Одна пластина `a` (однопроходный) против `b` (полосы), `w × h`.
fn plane<T: Copy + Eq + Default>(a: &[T], b: &[T], w: usize, h: usize) -> PlaneCheck {
    let mut out = PlaneCheck::default();
    if a.len() != w * h || b.len() != w * h {
        out.diff = 1;
        return out;
    }
    let zero = T::default();
    // Значение `v` есть в окне 3 × 3 вокруг (x, y) плоскости `p`.
    let in_window = |p: &[T], x: usize, y: usize, v: T| -> bool {
        for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                if p.get(yy * w + xx) == Some(&v) {
                    return true;
                }
            }
        }
        false
    };
    // Нулевой или ровный: окно 3 × 3 (в пределах плоскости) одного значения.
    let flat = |p: &[T], x: usize, y: usize| -> bool {
        let Some(&v) = p.get(y * w + x) else {
            return false;
        };
        v == zero || in_window_all(p, x, y, w, h, v)
    };
    for y in 0..h {
        let (Some(ra), Some(rb)) = (a.get(y * w..(y + 1) * w), b.get(y * w..(y + 1) * w)) else {
            continue;
        };
        if ra == rb {
            continue;
        }
        for x in 0..w {
            let (Some(&va), Some(&vb)) = (ra.get(x), rb.get(x)) else {
                continue;
            };
            if va == vb {
                continue;
            }
            out.diff += 1;
            if in_window(a, x, y, vb) && in_window(b, x, y, va) {
                out.shift += 1;
                continue;
            }
            out.flat_single += u64::from(flat(a, x, y));
            out.flat_bands += u64::from(flat(b, x, y));
        }
    }
    out
}

/// Все отсчёты окна 3 × 3 вокруг (x, y) (в пределах плоскости) равны `v`.
pub(crate) fn in_window_all<T: Copy + Eq>(
    p: &[T],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    v: T,
) -> bool {
    for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
        for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
            if p.get(yy * w + xx) != Some(&v) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Bits;

    fn page(w: u32, h: u32, plates: &[(&str, Vec<u8>)]) -> Rendered {
        Rendered {
            width: w,
            height: h,
            bits: Bits::Eight,
            plates: plates
                .iter()
                .map(|(name, ink)| Plane {
                    name: name.as_bytes().to_vec(),
                    ink: Samples::U8(ink.clone()),
                })
                .collect(),
            rgb: None,
            composite: None,
        }
    }

    /// Полоса 4 × 6 с краем: столбцы 0–1 — 0, 2–3 — 200.
    fn edge(at: usize) -> Vec<u8> {
        (0..6)
            .flat_map(|_| (0..4).map(move |x| if x < at { 0 } else { 200 }))
            .collect()
    }

    /// Пятна разной краски: однопроходный «площе» — у него поле ровное.
    fn spotted() -> Vec<u8> {
        (0..24).map(|i| [10, 90, 170][i % 3]).collect()
    }

    /// Эталон по пластинам (вопрос 2): целые пластины однопроходного (только сдвиг или
    /// равные) — его, потерянная («площе») и недостающая — полос.
    #[test]
    fn intact_plates_replace_bands() {
        let bands = page(
            4,
            6,
            &[
                ("Cyan", edge(2)),
                ("Magenta", spotted()),
                ("Yellow", edge(1)),
                ("Black", edge(2)),
            ],
        );
        let single = page(
            4,
            6,
            &[
                ("Black", edge(2)),
                ("Magenta", vec![0; 24]),
                ("Cyan", edge(3)),
            ],
        );
        let a = check(&single, &bands);
        assert_eq!(a.decision(FLATTER), Decision::Incomplete);
        let kept = intact(single.clone(), &bands, &a);
        let names: Vec<&[u8]> = kept.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(names, [b"Cyan".as_slice(), b"Black"]);
        let mut mixed = bands.clone();
        assert_eq!(mix(&mut mixed, kept), 2);
        assert_eq!(mixed.plates[0], single.plates[2]);
        assert_eq!(mixed.plates[1..3], bands.plates[1..3]);
        assert_eq!(mixed.plates[3], bands.plates[3]);
        // Растры разного размера — пластин однопроходного нет.
        let small = page(4, 5, &[("Cyan", edge(3)[..20].to_vec())]);
        assert!(intact(small.clone(), &bands, &check(&small, &bands)).is_empty());
    }

    #[test]
    fn shift_only_is_intact() {
        let bands = page(4, 6, &[("Cyan", edge(2))]);
        let single = page(4, 6, &[("Cyan", edge(3))]);
        let a = check(&single, &bands);
        assert_eq!(a.planes.len(), 1);
        assert_eq!(a.planes[0].diff, 6);
        assert_eq!(a.planes[0].shift, 6);
        assert_eq!(a.decision(FLATTER), Decision::Intact);
        assert_eq!(check(&bands, &bands).decision(FLATTER), Decision::Intact);
        assert!(check(&bands, &bands).planes.is_empty());
    }

    #[test]
    fn missing_plate_or_flat_field_is_loss() {
        let bands = page(4, 6, &[("Cyan", spotted()), ("Die", edge(2))]);
        let lost = page(4, 6, &[("Cyan", spotted())]);
        let a = check(&lost, &bands);
        assert_eq!((a.missing, a.extra), (1, 0));
        assert_eq!(a.decision(FLATTER), Decision::Incomplete);

        // Пластина — ровное поле там, где у полос пятна: «площе».
        let flat = page(4, 6, &[("Cyan", vec![0; 24]), ("Die", edge(2))]);
        let a = check(&flat, &bands);
        let p = a.planes[0];
        assert_eq!(p.index, 0);
        assert!(p.other() > 0);
        assert_eq!(p.flat_single, p.other());
        assert_eq!(p.flat_bands, 0);
        assert_eq!(a.decision(FLATTER), Decision::Incomplete);
    }

    /// Порог «площе» — по доле вне сдвига: разница 0,26 — потеря, 0,24 — нет (ревью диффа
    /// посадки 1, Ж3).
    #[test]
    fn flatter_boundary() {
        let at = |flat_single: u64| PlaneCheck {
            diff: 100,
            flat_single,
            flat_bands: 10,
            ..PlaneCheck::default()
        };
        assert!(at(36).flatter(FLATTER));
        assert!(!at(34).flatter(FLATTER));
        // Без разницы вне сдвига «площе» не бывает.
        let shift = PlaneCheck {
            diff: 5,
            shift: 5,
            flat_single: 5,
            ..PlaneCheck::default()
        };
        assert!(!shift.flatter(0.0));
    }

    /// Отказ однопроходного gs: строка отказа и сторож — полосы; прочие коды — «нет
    /// эталона» (ревью диффа посадки 1, вопрос 1). Коды решений читаются обратно.
    #[test]
    fn single_failure_goes_to_bands() {
        assert_eq!(Decision::after_single("gs.error"), Some(Decision::Error));
        assert_eq!(Decision::after_single("gs.memory"), Some(Decision::Memory));
        for code in [
            "gs.exit",
            "gs.timeout",
            "gs.signal",
            "gs.nopage",
            "stand.limit",
        ] {
            assert_eq!(Decision::after_single(code), None, "{code}");
        }
        for d in Decision::ALL {
            assert_eq!(Decision::parse(d.code()), Some(d));
        }
        assert_eq!(Decision::parse("x"), None);
    }

    #[test]
    fn other_difference_without_loss_is_unexplained() {
        // Другой цвет того же рисунка: вне сдвига, но не «площе».
        let bands = page(4, 6, &[("Cyan", spotted())]);
        let recolored: Vec<u8> = spotted().iter().map(|v| v + 30).collect();
        let a = check(&page(4, 6, &[("Cyan", recolored)]), &bands);
        assert!(a.planes[0].other() > 0);
        assert_eq!(a.decision(FLATTER), Decision::Unexplained);
        // Другой размер и лишняя пластина — тоже «разбор».
        let wide = page(6, 4, &[("Cyan", spotted())]);
        assert_eq!(
            check(&wide, &bands).decision(FLATTER),
            Decision::Unexplained
        );
        let extra = page(4, 6, &[("Cyan", spotted()), ("Die", edge(2))]);
        assert_eq!(
            check(&extra, &bands).decision(FLATTER),
            Decision::Unexplained
        );
    }
}
