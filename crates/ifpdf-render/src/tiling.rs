//! Решётка плиточного узора на устройстве (бриф S1-49, посадка 3, правила 3 и 4). Модель gs
//! снята замером: `docs/tasks/S1-49/measurements.md`, «Посадка 3», «Шаг 0»; расчёт-эталон —
//! `docs/tasks/S1-49/method/s149_tile.py` (`axis_mask`), он повторяет gs на 1 118 сценах.
//!
//! Числа файла и элементы матрицы узора на устройстве — во `f32`, перевод точки — в `f64`;
//! округление «половина вверх». По оси: s = f32(шаг·xx), b = f32(|xx|·ширина `BBox`), lo —
//! наименьший край `BBox` на устройстве.
//!
//! - **Режим постоянного шага** (TT 1/3; |b − |s|| < 0,5 по обеим осям): период
//!   p = max(1, round(b)), содержимое — с масштабом σ = (p − 1/256)/|s|; начало растра
//!   G = round(lo) (у отрицательной оси ещё + round(|s|) − p), начало ячейки
//!   t₀ = G + σ·(X(0) − lo) до 1/256 px; плитка k — сдвиг k·p, обтравка [G, G + p).
//! - **Иначе** (TT 2; TT 1/3 вне режима): масштаба нет; G = round(lo), t₀ = G + X(0) − lo до
//!   1/256 px; плитка k — сдвиг ⌊f32(k·s)⌋. Обтравка: TT 2 — [G, ⌈G + b⌉), у ячейки с
//!   прозрачностью при b ≤ |s| — ещё до начала соседней плитки; TT 1/3 — [G, G + max(1,
//!   round(b))). Движок по стандарту держит у TT 1/3 постоянный шаг p = max(1, round(|s|))
//!   (табл. 75; запись `tiling_tt1_spacing`), начало и обтравка — те же.

/// Сверх стольких столбцов (или строк) решётки на область — предел плиток без перебора:
/// в каждом непустом столбце хоть одна плитка, а 2²⁶ > 2²⁴ (умолчание `Limits::tiles`).
pub(crate) const MAX_LINES: i64 = 1 << 26;

/// Дальше 2³¹ px от начала устройства (край `BBox`, ширина ячейки, шаг) номера и начала
/// плиток в `i64` не считаются без переполнения — предел без перебора (С1 ревью диффа
/// посадки 3: перенос `/Matrix` 9,3·10¹⁸ — зависание).
pub(crate) const FAR: f64 = 2_147_483_648.0;

/// Округление «половина вверх»: ⌊v + 0,5⌋.
fn round_up(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

/// До 1/256 px: ⌊256·v + 0,5⌋/256 (`ifpdf_raster::to_fixed`).
fn to_256(v: f64) -> f64 {
    (v * 256.0 + 0.5).floor() / 256.0
}

fn f32_of(v: f64) -> f64 {
    f64::from(v as f32)
}

/// Шаг плиток по оси.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    /// Постоянный период, px.
    Period(i64),
    /// Плитка k — сдвиг ⌊f32(k·s)⌋ px.
    Floor(f64),
}

/// Ось решётки на устройстве.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Axis {
    /// Начало растра плитки 0, px.
    pub(crate) start: i64,
    /// Начало ячейки (точка узора 0) в рамке плитки: t₀ − start, кратно 1/256 px.
    pub(crate) origin: f64,
    /// Элемент матрицы ячейки в рамке плитки: σ·xx (вне режима — xx).
    pub(crate) scale: f64,
    pub(crate) step: Step,
    /// Длина обтравки плитки от её начала, px.
    pub(crate) clip: i64,
    /// Обтравка клеткой решётки: до начала соседней по оси плитки.
    pub(crate) cell: bool,
    /// Режим постоянного шага (общий для осей).
    pub(crate) constant: bool,
    /// Шаг на устройстве s — не целый: ⌊k·s⌋ gs и постоянный шаг расходятся.
    pub(crate) fractional: bool,
}

/// Вход оси: элементы матрицы узора на устройстве, шаг и края `BBox` в пространстве узора.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AxisIn {
    pub(crate) xx: f32,
    pub(crate) tx: f32,
    pub(crate) step: f64,
    pub(crate) b0: f64,
    pub(crate) b1: f64,
}

impl AxisIn {
    /// s и b оси (`f32`).
    fn s_b(&self) -> (f64, f64) {
        let xx = f64::from(self.xx);
        (
            f32_of(self.step * xx),
            f32_of(xx.abs() * (self.b1 - self.b0).abs()),
        )
    }
}

/// Как строится решётка.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mode {
    /// `/TilingType`.
    pub(crate) tiling_type: u8,
    /// В ресурсах узора есть прозрачность (класс B шага 0, п. 4).
    pub(crate) transparent: bool,
    /// TT 1/3 вне режима постоянного шага — постоянный шаг по стандарту (иначе ⌊k·s⌋ gs).
    pub(crate) by_standard: bool,
    /// Узор в ячейке узора: содержимое режима постоянного шага — без сжатия на 1/256 px
    /// (масштаб p/|s|; замер A3 `nested`, `tests/tiling.rs`).
    pub(crate) nested: bool,
}

/// Режим постоянного шага у TT 1/3: |b − |s|| < 0,5 по обеим осям (общий для осей; ровно
/// 0,5 — уже нет).
pub(crate) fn constant(tiling_type: u8, x: &AxisIn, y: &AxisIn) -> bool {
    let near = |a: &AxisIn| {
        let xx = f64::from(a.xx).abs();
        let b = xx * (a.b1 - a.b0).abs();
        let s = (f64::from(a.xx) * a.step).abs();
        (b - s).abs() < 0.5
    };
    tiling_type != 2 && near(x) && near(y)
}

/// Ось без решётки — `BBox` нулевой ширины, нулевой или нечисловой шаг: ячейка ничего не
/// рисует (замер `bb_zero`, `bb_flat`); у такой оси [`axis`] — `None`.
pub(crate) fn empty(a: &AxisIn) -> bool {
    let (s, b) = a.s_b();
    b == 0.0 || s == 0.0 || !s.is_finite() || !b.is_finite()
}

/// Ось дальше [`FAR`]: нижний край `BBox` на устройстве, его ширина или шаг (для оси, у
/// которой [`empty`] — нет). Проверяется до [`axis`]: её целые начала дальше `FAR`
/// переполняют `i64` (Н1 повторного ревью диффа посадки 3).
pub(crate) fn far(a: &AxisIn) -> bool {
    let xx = f64::from(a.xx);
    let tx = f64::from(a.tx);
    let (s, b) = a.s_b();
    let lo = (a.b0 * xx + tx).min(a.b1 * xx + tx);
    !(lo.abs() <= FAR && s.abs() <= FAR && b <= FAR)
}

/// Ось решётки; `None` — `BBox` нулевой ширины: ячейка ничего не рисует (замер `bb_zero`,
/// `bb_flat`).
pub(crate) fn axis(a: &AxisIn, mode: Mode, constant: bool) -> Option<Axis> {
    let xx = f64::from(a.xx);
    let tx = f64::from(a.tx);
    let (s, b) = a.s_b();
    if empty(a) {
        return None;
    }
    let point = |u: f64| u * xx + tx;
    let lo = point(a.b0).min(point(a.b1));
    if mode.tiling_type != 2 && constant {
        let p = round_up(b).max(1);
        let shrink = if mode.nested { 0.0 } else { 1.0 / 256.0 };
        let sigma = (p as f64 - shrink) / s.abs();
        let start = round_up(lo) + if xx < 0.0 { round_up(s.abs()) - p } else { 0 };
        let t0 = to_256(start as f64 + sigma * (point(0.0) - lo));
        return Some(Axis {
            start,
            origin: t0 - start as f64,
            scale: sigma * xx,
            step: Step::Period(p),
            clip: p,
            cell: false,
            constant: true,
            fractional: s.fract() != 0.0,
        });
    }
    let start = round_up(lo);
    let t0 = to_256(start as f64 + (point(0.0) - lo));
    let (step, clip, cell) = if mode.tiling_type == 2 {
        (
            Step::Floor(s),
            b.ceil() as i64,
            mode.transparent && b <= s.abs(),
        )
    } else if mode.by_standard {
        (
            Step::Period(round_up(s.abs()).max(1)),
            round_up(b).max(1),
            false,
        )
    } else {
        (Step::Floor(s), round_up(b).max(1), false)
    };
    Some(Axis {
        start,
        origin: t0 - start as f64,
        scale: xx,
        step,
        clip,
        cell,
        constant: false,
        fractional: s.fract() != 0.0,
    })
}

impl Axis {
    /// Сдвиг плитки k от плитки 0, px.
    pub(crate) fn offset(&self, k: i64) -> i64 {
        match self.step {
            Step::Period(p) => k.saturating_mul(p),
            Step::Floor(s) => f32_of(k as f64 * s).floor() as i64,
        }
    }

    /// Пиксели плитки k по оси: [начало, конец) обтравки.
    pub(crate) fn span(&self, k: i64) -> (i64, i64) {
        let from = self.start.saturating_add(self.offset(k));
        let mut to = from.saturating_add(self.clip);
        if self.cell {
            let sign = match self.step {
                Step::Floor(s) if s < 0.0 => -1,
                _ => 1,
            };
            to = to.min(self.start.saturating_add(self.offset(k + sign)));
        }
        (from, to)
    }

    /// Номера плиток, чья обтравка задевает пиксели [lo, hi), по возрастанию сдвига;
    /// пусто — `None`.
    pub(crate) fn tiles(&self, lo: i64, hi: i64) -> Option<(i64, i64)> {
        if hi <= lo {
            return None;
        }
        let per = match self.step {
            Step::Period(p) => p as f64,
            Step::Floor(s) => s,
        };
        // Грубо по шагу (в `f64`: без переполнения), затем на плитку шире и точный отбор
        // краями; перебор не длиннее [`MAX_LINES`] + 3 — столько линий над рамкой вызывающий
        // проверяет до (иначе предел), здесь — только защита.
        let a = (lo as f64 - self.start as f64 - self.clip as f64) / per;
        let b = (hi as f64 - self.start as f64) / per;
        let k0 = (a.min(b).floor() as i64).saturating_sub(1);
        let k1 = (a.max(b).ceil() as i64).saturating_add(1);
        if k1.saturating_sub(k0) > MAX_LINES + 3 {
            return None;
        }
        let hit = |k: i64| {
            let (from, to) = self.span(k);
            from < hi && to > lo && from < to
        };
        let first = (k0..=k1).find(|&k| hit(k))?;
        let last = (k0..=k1).rev().find(|&k| hit(k))?;
        Some((first.min(last), first.max(last)))
    }
}

/// Различные начала плиток оси по возрастанию (ускорение, правило 7; решение координатора
/// по проверке безопасности, п. 2): пиксель `at` берут плитки с началом в (at − clip, at] —
/// смещения образца at − начало, без повторов, без перебора плиток на пиксель. Строится
/// один раз на заливку (фаза А), память — в оценке.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Starts(Vec<i64>);

impl Starts {
    /// Начала плиток `first..=last` оси (перебор — `last − first + 1`, его списывает
    /// вызывающий до постройки); `None` — память не выделилась.
    pub(crate) fn new(axis: &Axis, first: i64, last: i64) -> Option<Starts> {
        let mut starts: Vec<i64> = Vec::new();
        for k in first..=last {
            let from = axis.span(k).0;
            // Начала монотонны по k (сдвиг ⌊f32(k·s)⌋ или k·p): повтор — только подряд.
            if starts.last() != Some(&from) {
                starts.try_reserve(1).ok()?;
                starts.push(from);
            }
        }
        starts.sort_unstable();
        starts.dedup();
        Some(Starts(starts))
    }

    /// Начала плиток, задевающих пиксель `at`, по возрастанию.
    pub(crate) fn window(&self, at: i64, clip: i64) -> &[i64] {
        let lo = self.0.partition_point(|&t| t <= at.saturating_sub(clip));
        let hi = self.0.partition_point(|&t| t <= at);
        self.0.get(lo..hi).unwrap_or(&[])
    }

    /// Наибольшее число начал на пиксель (смещений образца по оси).
    pub(crate) fn widest(&self, clip: i64) -> u64 {
        let mut j = 0;
        let mut most = 0;
        for (i, &t) in self.0.iter().enumerate() {
            while self.0.get(j).is_some_and(|&u| u < t.saturating_add(clip)) {
                j += 1;
            }
            most = most.max(j - i);
        }
        most as u64
    }

    /// Байт в памяти.
    pub(crate) fn bytes(&self) -> u64 {
        (self.0.len() as u64).saturating_mul(std::mem::size_of::<i64>() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ось x страницы при `dpi`: xx = f32(dpi/72), без сдвига `/Matrix`; числа файла — во
    /// `f32`, как их читает gs.
    fn x_axis(dpi: f64, step: f32, width: f32) -> AxisIn {
        AxisIn {
            xx: (dpi / 72.0) as f32,
            tx: 0.0,
            step: f64::from(step),
            b0: 0.0,
            b1: f64::from(width),
        }
    }

    fn starts(axis: &Axis, n: i64) -> Vec<i64> {
        (0..n).map(|k| axis.span(k).0).collect()
    }

    const GS: Mode = Mode {
        tiling_type: 1,
        transparent: false,
        by_standard: false,
        nested: false,
    };

    /// `measurements.md` §6.4 (`frac_*`, 300 dpi) и §8.1 (72 dpi, `BBox` 5,3 при шаге 10,3):
    /// начала плиток gs.
    #[test]
    fn starts_follow_gs() {
        let a = x_axis(300.0, 10.3, 10.3);
        let tt1 = axis(&a, GS, constant(1, &a, &a)).unwrap();
        assert_eq!(tt1.step, Step::Period(43));
        assert_eq!(starts(&tt1, 3), vec![0, 43, 86]);
        let tt2 = Mode {
            tiling_type: 2,
            ..GS
        };
        let tt2 = axis(&a, tt2, false).unwrap();
        assert_eq!(
            starts(&tt2, 11),
            vec![0, 42, 85, 128, 171, 214, 257, 300, 343, 386, 429]
        );
        let narrow = x_axis(72.0, 10.3, 5.3);
        assert!(!constant(1, &narrow, &narrow));
        let floor = axis(&narrow, GS, false).unwrap();
        assert_eq!(starts(&floor, 8), vec![0, 10, 20, 30, 41, 51, 61, 72]);
        // По стандарту (табл. 75): постоянный шаг round(|s|) — запись `tiling_tt1_spacing`.
        let standard = Mode {
            by_standard: true,
            ..GS
        };
        let standard = axis(&narrow, standard, false).unwrap();
        assert_eq!(starts(&standard, 8), vec![0, 10, 20, 30, 40, 50, 60, 70]);
    }

    /// `measurements.md` §8.1: период режима — round(b), не round(|s|): 300 dpi, `BBox` 10,2 pt
    /// (b = 42,5 px во `f32` чуть меньше) — 42, 10,4 pt — 43; 72 dpi, шаг 10,3, `BBox` 10,5 —
    /// 11; `BBox` 10,81 — уже не режим.
    #[test]
    fn period_is_round_of_bbox() {
        for (dpi, width, want) in [
            (300.0, 10.2, Step::Period(42)),
            (300.0, 10.4, Step::Period(43)),
            (72.0, 10.5, Step::Period(11)),
            (72.0, 9.81, Step::Period(10)),
        ] {
            let a = x_axis(dpi, 10.3, width);
            assert!(constant(1, &a, &a), "{dpi} {width}");
            assert_eq!(axis(&a, GS, true).unwrap().step, want, "{dpi} {width}");
        }
        let a = x_axis(72.0, 10.3, 10.81);
        assert!(!constant(1, &a, &a));
    }

    /// Режим общий для осей: ось y вне его переводит и ось x (§8.1, `BBox` 5,3 × 10,3).
    #[test]
    fn mode_is_common_to_axes() {
        let x = x_axis(72.0, 10.3, 10.3);
        let y = x_axis(72.0, 10.3, 5.3);
        assert!(!constant(1, &x, &y));
        assert!(constant(1, &x, &x));
        assert!(!constant(2, &x, &x));
    }

    /// Обтравка: клетка у TT 2 с прозрачностью — до начала соседней плитки; плитки с
    /// перекрытием (`BBox` больше шага) клеткой не режутся.
    #[test]
    fn cell_clip_only_for_transparent_tt2() {
        let a = x_axis(72.0, 10.3, 10.3);
        let opaque = Mode {
            tiling_type: 2,
            ..GS
        };
        let clear = Mode {
            transparent: true,
            ..opaque
        };
        let o = axis(&a, opaque, false).unwrap();
        let t = axis(&a, clear, false).unwrap();
        for k in 0..8 {
            assert_eq!(t.span(k).1, t.span(k + 1).0, "клетка {k}");
            assert_eq!(
                o.span(k).1 - o.span(k).0,
                11,
                "BBox 10,3 px задевает 11 пикселей"
            );
        }
        let wide = x_axis(72.0, 10.3, 10.5);
        let w = axis(&wide, clear, false).unwrap();
        assert!(w.span(0).1 > w.span(1).0, "b > |s|: перекрытие");
    }

    /// Номера плиток, задевающих пиксели, — те и только те, чья обтравка их задевает.
    #[test]
    fn tiles_cover_exactly() {
        for (dpi, step, width, tt) in [
            (72.0, 10.3, 10.3, 2u8),
            (300.0, 10.3, 10.3, 1),
            (72.0, -10.3, 10.3, 2),
            (600.0, 0.01, 0.01, 2),
        ] {
            let a = x_axis(dpi, step, width);
            let mode = Mode {
                tiling_type: tt,
                ..GS
            };
            let axis = axis(&a, mode, constant(tt, &a, &a)).unwrap();
            let (lo, hi) = (-37, 211);
            let (k0, k1) = axis.tiles(lo, hi).unwrap();
            let hit = |k: i64| {
                let (from, to) = axis.span(k);
                from < hi && to > lo && from < to
            };
            assert!((k0..=k1).all(hit), "{dpi} {step}");
            assert!(!hit(k0 - 1) && !hit(k1 + 1), "{dpi} {step}");
        }
    }

    /// Окно начал пикселя = различные начала плиток, чья обтравка его задевает (перебор
    /// плиток `Axis::tiles`); наибольшее окно — наибольшее из окон пикселей.
    #[test]
    fn starts_window_is_tiles_of_pixel() {
        for (dpi, step, width, tt) in [
            (72.0, 10.3, 10.3, 2u8),
            (300.0, 10.3, 30.0, 1),
            (72.0, -10.3, 25.0, 2),
            (600.0, 0.01, 0.01, 2),
            (600.0, 0.06, 2.0, 2),
            (600.0, 0.06, 2.0, 1),
        ] {
            let a = x_axis(dpi, step, width);
            let mode = Mode {
                tiling_type: tt,
                by_standard: true,
                ..GS
            };
            let axis = axis(&a, mode, constant(tt, &a, &a)).unwrap();
            let (lo, hi) = (-37, 211);
            let (k0, k1) = axis.tiles(lo, hi).unwrap();
            let starts = Starts::new(&axis, k0, k1).unwrap();
            let mut widest = 0;
            for at in lo..hi {
                let (a0, a1) = axis.tiles(at, at + 1).unwrap();
                let mut own: Vec<i64> = (a0..=a1)
                    .map(|k| axis.span(k))
                    .filter(|&(from, to)| from <= at && at < to)
                    .map(|(from, _)| from)
                    .collect();
                own.sort_unstable();
                own.dedup();
                assert_eq!(starts.window(at, axis.clip), own, "{dpi} {step} {at}");
                widest = widest.max(own.len() as u64);
            }
            assert!(starts.widest(axis.clip) >= widest, "{dpi} {step}");
            assert!(starts.widest(axis.clip) <= axis.clip as u64, "{dpi} {step}");
        }
    }

    #[test]
    fn zero_bbox_draws_nothing() {
        assert_eq!(axis(&x_axis(72.0, 20.0, 0.0), GS, false), None);
    }
}
