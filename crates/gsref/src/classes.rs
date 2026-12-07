//! Классы разницы растров (бриф, Р8) и итог страницы (Р9).
//!
//! Единица сравнения — каждая пластина отдельно; RGB — кортежем трёх каналов; композит
//! CMYK (бриф S1-16, Р14) — кортежем четырёх каналов, если его дали обе стороны.
//! A — сторона, B — эталон. Сравнивается левый верхний угол min(w) × min(h); соседи
//! пикселя берутся внутри этой общей части, как в методике §5 (`method/classify.py`).
use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::aa::SignTest;
use crate::smooth::{
    INTERPOLATE, Levels, SMOOTH_SHADE, SMOOTH_SHADE_PER, SMOOTH_SHADE_SPOT, Smooth, SmoothStats,
    Source,
};
use crate::{Bits, Composite, Plane, Rendered, Samples, composite_hash, plane_hash};

/// Имя единицы «композит»: всегда последняя в [`UnitResults::units`].
pub const COMPOSITE: &[u8] = b"CMYK";

/// Пороги классов. Числа — DECISIONS 2026-11-27, «Пороги классов разницы с
/// Ghostscript…»; смена — решением Ильи. Порог — в единицах устройства для обеих
/// разрядностей (решение координатора 7).
#[derive(Clone, Debug, PartialEq)]
pub struct Thresholds {
    /// Допуск размера страницы, пикселей.
    pub size: u32,
    /// Округление: наибольшая по каналам |Δ| не больше этого.
    pub rounding: u32,
    /// Сдвиг края: радиус окрестности (расстояние Чебышёва).
    pub shift_radius: u32,
    /// Знаковый тест: наименьшая группа сдвигов.
    pub sign_group: usize,
    /// Знаковый тест: ошибка при |n₊ − n₋| > `sign_k`·√n + `sign_c`.
    pub sign_k: f64,
    pub sign_c: f64,
    /// Пометка «систематическое округление»: область одного знака от стольких пикселей.
    pub rounding_region: usize,
    /// Пометка «краска»: |ΣA − ΣB| / max(ΣB, 1) больше этой доли.
    pub ink: f64,
    /// Пометка «рассеянный перекос»: радиус группы (окрестность 5×5 — 2).
    pub scatter_radius: u32,
    /// Счётчик 16 бит: пиксели с `rounding` < |Δ| ≤ этого.
    pub wide16: u32,
    /// «Плавный цвет» шейдингов (бриф S1-19, Р12): (T, 257·T), T — [`SMOOTH_SHADE`].
    pub smooth_shade: Levels,
    /// Допуск шейдингов: пикселей M выше порога — не больше одного на столько пикселей M
    /// источника, иначе все они «настоящие» ([`SMOOTH_SHADE_PER`]); 0 — без допуска.
    pub smooth_shade_per: u64,
    /// Пятно шейдингов в допуске: связное множество кандидатов (одиночный — пятно из 1
    /// пикселя) больше стольких пикселей — ошибка, все кандидаты источника «настоящие»
    /// ([`SMOOTH_SHADE_SPOT`]); 0 — любой кандидат ошибка.
    pub smooth_shade_spot: u64,
    /// «Плавный цвет» `/Interpolate` (бриф S1-17, Р14): [`INTERPOLATE`], без допуска.
    pub interpolate: Levels,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            size: 0,
            rounding: 1,
            shift_radius: 1,
            sign_group: 13,
            sign_k: 3.0,
            sign_c: 2.0,
            rounding_region: 64,
            ink: 0.001,
            scatter_radius: 2,
            wide16: 257,
            smooth_shade: Levels::of_eight(SMOOTH_SHADE),
            smooth_shade_per: SMOOTH_SHADE_PER,
            smooth_shade_spot: SMOOTH_SHADE_SPOT,
            interpolate: INTERPOLATE,
        }
    }
}

impl Thresholds {
    /// Порог «плавного цвета» источника.
    pub fn smooth(&self, source: Source) -> Levels {
        match source {
            Source::Shade | Source::Patch => self.smooth_shade,
            Source::Interpolate => self.interpolate,
        }
    }

    /// Допуск «плавного цвета» источника: один пиксель выше порога на столько пикселей M.
    /// Допуск есть только у шейдингов (решение Ильи 2026-11-28, (Б)); у нового источника
    /// — 0 (без допуска), пока нет решения (у S1-17 по решению (А) — порог без допуска).
    pub fn smooth_per(&self, source: Source) -> u64 {
        if matches!(source, Source::Shade | Source::Patch) {
            self.smooth_shade_per
        } else {
            0
        }
    }

    /// Наибольшее пятно кандидатов в допуске у источника: у шейдингов —
    /// [`Self::smooth_shade_spot`] (решения Ильи 2026-11-29, (А) и (1)); у нового источника
    /// допуска нет ([`Self::smooth_per`] — 0), граница не нужна.
    pub fn smooth_spot(&self, source: Source) -> u64 {
        if matches!(source, Source::Shade | Source::Patch) {
            self.smooth_shade_spot
        } else {
            0
        }
    }

    pub(crate) fn biased(&self, plus: usize, minus: usize) -> bool {
        let n = (plus + minus) as f64;
        (plus.abs_diff(minus) as f64) > self.sign_k * n.sqrt() + self.sign_c
    }
}

/// Группа пикселей «сдвиг» и её знаки.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Group {
    pub size: usize,
    pub plus: usize,
    pub minus: usize,
}

/// 8-связная область настоящих отличий.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    /// Рамка: x0, y0, x1, y1 включительно.
    pub bbox: [u32; 4],
    pub area: usize,
    /// Наибольшая по каналам |Δ|.
    pub max_delta: u32,
    /// Σ(A − B) краски по области.
    pub ink_delta: i64,
}

/// Пометки: итог не меняют.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Marks {
    /// Областей округления одного знака от `rounding_region` пикселей.
    pub systematic_rounding: usize,
    /// Групп с перекосом по окрестности `scatter_radius`.
    pub scattered_bias: usize,
    /// Разница краски по единице больше порога.
    pub ink: bool,
    /// У 16 бит: пикселей с 1 < |Δ| ≤ 257.
    pub wide16: Option<u64>,
    /// Знаковый тест класса «край сглаживания» (`crate::aa`, бриф S1-21, Р13): только в
    /// отчёт (DECISIONS 2026-11-30); `None` — сравнение без сглаживания.
    pub aa_sign: Option<SignTest>,
}

/// Чья единица.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    Both,
    /// Только у стороны: эталон считается пустым.
    SideOnly,
    /// Только у эталона: сторона считается пустой.
    ReferenceOnly,
}

/// Итог одной единицы сравнения (пластины или RGB).
#[derive(Clone, Debug, PartialEq)]
pub struct UnitResult {
    /// Имя пластины или `RGB`.
    pub name: Vec<u8>,
    pub presence: Presence,
    pub n: u64,
    pub diff: u64,
    pub rounding: u64,
    pub shift: u64,
    pub shift_plus: u64,
    pub shift_minus: u64,
    /// Перекос сдвигов по всей единице.
    pub page_bias: bool,
    /// Группы с перекосом (знаковый тест), по порядку обхода.
    pub biased_groups: Vec<Group>,
    pub real: u64,
    pub real_comps: u64,
    pub real_big: u64,
    pub real_maxd: u32,
    pub ink_ours: u64,
    pub ink_ref: u64,
    pub marks: Marks,
    /// До 8 крупнейших настоящих областей.
    pub regions: Vec<Region>,
    /// Хеши плоскостей стороны и эталона (у RGB — три).
    pub hash_side: Vec<[u8; 32]>,
    pub hash_ref: Vec<[u8; 32]>,
    /// «Плавный цвет» по источникам, у которых есть пиксели M в общей части (Р12 S1-19);
    /// без маски — пусто.
    pub smooth: Vec<SmoothStats>,
}

impl UnitResult {
    /// Ошибка классов: настоящее или систематический сдвиг.
    pub fn is_error(&self) -> bool {
        self.real > 0 || self.page_bias || !self.biased_groups.is_empty()
    }
}

/// Итог сравнения страницы при одном разрешении.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitResults {
    /// Отказ стороны до сравнения (`side.bits`, `side.format`).
    pub refusal: Option<&'static str>,
    pub side_size: (u32, u32),
    pub ref_size: (u32, u32),
    /// Общая часть.
    pub width: u32,
    pub height: u32,
    pub size_equal: bool,
    pub plates_equal: bool,
    pub units: Vec<UnitResult>,
}

impl UnitResults {
    /// Итог страницы: «совпал», «совпал с допуском», «расхождение» или «отказ стороны».
    pub fn verdict(&self) -> Verdict {
        if self.refusal.is_some() {
            Verdict::SideRefusal
        } else if !self.size_equal
            || !self.plates_equal
            || self.units.iter().any(UnitResult::is_error)
        {
            Verdict::Divergence
        } else if self.units.iter().all(|u| u.diff == 0) {
            Verdict::Match
        } else {
            Verdict::Tolerance
        }
    }
}

/// Итог страницы. Порядок — от худшего к лучшему (бриф, Р9).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Verdict {
    Divergence,
    /// «Разбор» (бриф S1-36, Р8 (б)): однопроходный эталон отличается от полос gs вне
    /// «сдвига края» без признака потери — эталон под вопросом, итог не выносится.
    Review,
    SideRefusal,
    NoReference,
    /// Эталон «gs полосами»: не сверено, вне «нет эталона» (Н5).
    Banded,
    NotReady,
    /// «По решению» (бриф S1-41, Р8): сторона подставила невстроенный CID-шрифт своим
    /// TTF (решение Ильи 2026-12-01), а её рендер побайтно равен эталону-двойнику — gs с
    /// тем же TTF (`-sCIDFSubstFont`). Разница с эталоном — выбор шрифта, не ошибка;
    /// хуже «по стандарту»: объяснена решением, а не правилом стандарта.
    Decision,
    /// Сравнено, не побайтно равно, а сторона нарисовала по стандарту там, где gs иначе
    /// (`DpiResult::by_standard` > 0; S1-24, решение Ильи 2026-11-29 «стандарт сильнее
    /// gs»): разница объяснена, не «расхождение».
    Standard,
    /// «Сверено с полосами gs» (бриф S1-36, Р8 (г)): эталон — полосы gs (однопроходный за
    /// бюджетом или неполон), сторона с ним — «совпал» или «совпал с допуском» со знаковым
    /// тестом; «совпал» на таких страницах невозможен.
    Bands,
    Tolerance,
    Match,
}

impl Verdict {
    pub fn code(self) -> &'static str {
        match self {
            Self::Divergence => "divergence",
            Self::Review => "review",
            Self::SideRefusal => "side_refusal",
            Self::NoReference => "no_reference",
            Self::Banded => "banded",
            Self::NotReady => "not_ready",
            Self::Decision => "decision",
            Self::Standard => "standard",
            Self::Bands => "bands",
            Self::Tolerance => "tolerance",
            Self::Match => "match",
        }
    }

    /// Итог по коду [`Self::code`].
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.code() == code)
    }

    pub fn russian(self) -> &'static str {
        match self {
            Self::Divergence => "расхождение",
            Self::Review => "разбор",
            Self::SideRefusal => "отказ стороны",
            Self::NoReference => "нет эталона",
            Self::Banded => "gs полосами",
            Self::NotReady => "не умеем",
            Self::Decision => "по решению",
            Self::Standard => "по стандарту",
            Self::Bands => "сверено с полосами gs",
            Self::Tolerance => "совпал с допуском",
            Self::Match => "совпал",
        }
    }

    pub const ALL: [Self; 11] = [
        Self::Divergence,
        Self::Review,
        Self::SideRefusal,
        Self::NoReference,
        Self::Banded,
        Self::NotReady,
        Self::Decision,
        Self::Standard,
        Self::Bands,
        Self::Tolerance,
        Self::Match,
    ];

    /// Худший итог по разрешениям.
    pub fn worst(verdicts: impl IntoIterator<Item = Self>) -> Option<Self> {
        verdicts.into_iter().min()
    }
}

// ---------- единицы ----------

struct Channel<'a> {
    side: Cow<'a, Samples>,
    side_width: u32,
    reference: Cow<'a, Samples>,
    ref_width: u32,
}

struct Unit<'a> {
    name: Vec<u8>,
    presence: Presence,
    channels: Vec<Channel<'a>>,
    hash_side: Vec<[u8; 32]>,
    hash_ref: Vec<[u8; 32]>,
}

/// Сравнить растр стороны с эталоном (бриф, Р6, Р8).
pub fn compare(side: &Rendered, reference: &Rendered, t: &Thresholds) -> UnitResults {
    compare_masked(side, reference, None, t)
}

/// [`compare`] с маской «плавного цвета» стороны (`crate::smooth`).
pub(crate) fn compare_masked(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&Smooth>,
    t: &Thresholds,
) -> UnitResults {
    let results = compare_whole(side, reference, smooth, t);
    // The oracle of S1-75-P4b (D11): the stream on the same page gives the same totals and
    // windows.
    #[cfg(test)]
    stream::oracle(side, reference, smooth, t, &results);
    results
}

/// The whole path of [`compare_masked`].
fn compare_whole(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&Smooth>,
    t: &Thresholds,
) -> UnitResults {
    let side_size = (side.width, side.height);
    let ref_size = (reference.width, reference.height);
    let width = side.width.min(reference.width);
    let height = side.height.min(reference.height);
    let mut results = UnitResults {
        refusal: None,
        side_size,
        ref_size,
        width,
        height,
        size_equal: side.width.abs_diff(reference.width) <= t.size
            && side.height.abs_diff(reference.height) <= t.size,
        plates_equal: true,
        units: Vec::new(),
    };
    if side.bits != reference.bits {
        results.refusal = Some("side.bits");
        return results;
    }
    if side.check().is_err() || reference.check().is_err() || smooth.is_some_and(|m| !m.fits(side))
    {
        results.refusal = Some("side.format");
        return results;
    }
    // Маска — в координатах стороны: берётся та же общая часть.
    let inside = smooth.map(|m| crop(&m.sources, side.width, width, height));
    let units = pair_units(side, reference);
    results.plates_equal = units.iter().all(|u| u.presence == Presence::Both);
    results.units = units
        .into_iter()
        .map(|unit| classify(unit, width, height, side.bits, t, inside.as_deref()))
        .collect();
    if let (Some(own), Some(theirs)) = (&side.composite, &reference.composite) {
        let unit = composite_unit(own, theirs);
        // Маска стороны — и у композита (промежуточное ревью диффа S1-19, п. 6; часть 3):
        // его растр — в пикселях пластин стороны.
        let mask = inside.as_deref().filter(|_| own.width == side.width);
        results
            .units
            .push(classify(unit, width, height, Bits::Eight, t, mask));
    }
    results
}

/// Единица «композит»: каналы C, M, Y, K стороны и эталона; знак — по Σ краски (Р14).
fn composite_unit<'a>(side: &Composite, reference: &Composite) -> Unit<'a> {
    let split = |c: &Composite| -> [Samples; 4] {
        let mut planes: [Vec<u8>; 4] = Default::default();
        for plane in &mut planes {
            plane.reserve_exact(c.cmyk.len() / 4);
        }
        for pixel in c.cmyk.as_chunks::<4>().0 {
            for (plane, &v) in planes.iter_mut().zip(pixel) {
                plane.push(v);
            }
        }
        planes.map(Samples::U8)
    };
    let channels = split(side)
        .into_iter()
        .zip(split(reference))
        .map(|(own, theirs)| Channel {
            side: Cow::Owned(own),
            side_width: side.width,
            reference: Cow::Owned(theirs),
            ref_width: reference.width,
        })
        .collect();
    Unit {
        name: COMPOSITE.to_vec(),
        presence: Presence::Both,
        channels,
        hash_side: vec![composite_hash(side)],
        hash_ref: vec![composite_hash(reference)],
    }
}

fn pair_units<'a>(side: &'a Rendered, reference: &'a Rendered) -> Vec<Unit<'a>> {
    let hash = |r: &Rendered, p: &Plane| plane_hash(r.width, r.height, r.bits, p);
    let blank = |r: &Rendered| Cow::Owned(Samples::blank(r.bits, r.area() as usize));
    let mut used = vec![false; side.plates.len()];
    let mut units = Vec::new();
    for plate in &reference.plates {
        let found = side
            .plates
            .iter()
            .enumerate()
            .position(|(k, p)| !used.get(k).copied().unwrap_or(true) && p.name == plate.name);
        let (presence, side_ink, hash_side) = match found {
            Some(k) => {
                if let Some(slot) = used.get_mut(k) {
                    *slot = true;
                }
                match side.plates.get(k) {
                    Some(own) => (
                        Presence::Both,
                        Cow::Borrowed(&own.ink),
                        vec![hash(side, own)],
                    ),
                    None => (Presence::ReferenceOnly, blank(side), Vec::new()),
                }
            }
            None => (Presence::ReferenceOnly, blank(side), Vec::new()),
        };
        units.push(Unit {
            name: plate.name.clone(),
            presence,
            channels: vec![Channel {
                side: side_ink,
                side_width: side.width,
                reference: Cow::Borrowed(&plate.ink),
                ref_width: reference.width,
            }],
            hash_side,
            hash_ref: vec![hash(reference, plate)],
        });
    }
    for (plate, _) in side.plates.iter().zip(&used).filter(|(_, used)| !**used) {
        units.push(Unit {
            name: plate.name.clone(),
            presence: Presence::SideOnly,
            channels: vec![Channel {
                side: Cow::Borrowed(&plate.ink),
                side_width: side.width,
                reference: blank(reference),
                ref_width: reference.width,
            }],
            hash_side: vec![hash(side, plate)],
            hash_ref: Vec::new(),
        });
    }
    let rgb_channels = |r: &'a Rendered| r.rgb.as_ref();
    match (rgb_channels(side), rgb_channels(reference)) {
        (None, None) => {}
        (own, theirs) => {
            let presence = match (own, theirs) {
                (Some(_), Some(_)) => Presence::Both,
                (Some(_), None) => Presence::SideOnly,
                _ => Presence::ReferenceOnly,
            };
            let mut channels = Vec::new();
            for k in 0..3 {
                let pick = |r: &'a Rendered, planes: Option<&'a Vec<Plane>>| match planes
                    .and_then(|p| p.get(k))
                {
                    Some(plane) => Cow::Borrowed(&plane.ink),
                    None => blank(r),
                };
                channels.push(Channel {
                    side: pick(side, own),
                    side_width: side.width,
                    reference: pick(reference, theirs),
                    ref_width: reference.width,
                });
            }
            let hashes = |r: &Rendered, planes: Option<&Vec<Plane>>| {
                planes
                    .map(|p| p.iter().map(|plane| hash(r, plane)).collect())
                    .unwrap_or_default()
            };
            units.push(Unit {
                name: b"RGB".to_vec(),
                presence,
                channels,
                hash_side: hashes(side, own),
                hash_ref: hashes(reference, theirs),
            });
        }
    }
    units
}

/// Отсчёт растра.
trait Sample: Copy + Eq {
    fn value(self) -> u32;
}

impl Sample for u8 {
    fn value(self) -> u32 {
        u32::from(self)
    }
}

impl Sample for u16 {
    fn value(self) -> u32 {
        u32::from(self)
    }
}

/// Общая часть плоскости: строки по `width` отсчётов.
fn crop<T: Copy>(values: &[T], stride: u32, width: u32, height: u32) -> Cow<'_, [T]> {
    let (stride, width, height) = (stride as usize, width as usize, height as usize);
    if stride == width {
        return Cow::Borrowed(values.get(..width * height).unwrap_or(values));
    }
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height {
        if let Some(row) = values.get(y * stride..y * stride + width) {
            out.extend_from_slice(row);
        }
    }
    Cow::Owned(out)
}

pub(crate) const EQUAL: u8 = 0;
pub(crate) const ROUND_PLUS: u8 = 1;
pub(crate) const ROUND_MINUS: u8 = 2;
pub(crate) const SHIFT_PLUS: u8 = 3;
pub(crate) const SHIFT_MINUS: u8 = 4;
pub(crate) const REAL: u8 = 5;
/// Внутри M: 1 ≤ |Δ| ≤ порога источника или выше порога в допуске (Р12 S1-19).
pub(crate) const SMOOTH: u8 = 6;
/// Внутри M выше порога — до решения о допуске.
pub(crate) const ABOVE: u8 = 7;
/// «Сдвиг», «плавный сдвиг» на краю M патчей и «трещина» в допуске: без знакового теста.
pub(crate) const EDGE_SHIFT: u8 = 8;
/// «Трещина» стороны — до решения о допуске.
pub(crate) const CRACK: u8 = 9;

/// Маска общей части: источник на пиксель.
type Inside<'a> = Option<&'a [Option<Source>]>;

fn classify(
    unit: Unit<'_>,
    width: u32,
    height: u32,
    bits: Bits,
    t: &Thresholds,
    inside: Inside<'_>,
) -> UnitResult {
    let mut result = UnitResult {
        name: unit.name,
        presence: unit.presence,
        n: u64::from(width) * u64::from(height),
        diff: 0,
        rounding: 0,
        shift: 0,
        shift_plus: 0,
        shift_minus: 0,
        page_bias: false,
        biased_groups: Vec::new(),
        real: 0,
        real_comps: 0,
        real_big: 0,
        real_maxd: 0,
        ink_ours: 0,
        ink_ref: 0,
        marks: Marks::default(),
        regions: Vec::new(),
        hash_side: unit.hash_side,
        hash_ref: unit.hash_ref,
        smooth: Vec::new(),
    };
    match bits {
        Bits::Eight => {
            let planes: Vec<(&[u8], u32, &[u8], u32)> = unit
                .channels
                .iter()
                .map(|c| match (c.side.as_ref(), c.reference.as_ref()) {
                    (Samples::U8(a), Samples::U8(b)) => {
                        (a.as_slice(), c.side_width, b.as_slice(), c.ref_width)
                    }
                    _ => (&[][..], c.side_width, &[][..], c.ref_width),
                })
                .collect();
            run(&planes, width, height, bits, t, inside, &mut result);
        }
        Bits::Sixteen => {
            let planes: Vec<(&[u16], u32, &[u16], u32)> = unit
                .channels
                .iter()
                .map(|c| match (c.side.as_ref(), c.reference.as_ref()) {
                    (Samples::U16(a), Samples::U16(b)) => {
                        (a.as_slice(), c.side_width, b.as_slice(), c.ref_width)
                    }
                    _ => (&[][..], c.side_width, &[][..], c.ref_width),
                })
                .collect();
            run(&planes, width, height, bits, t, inside, &mut result);
        }
    }
    result
}

/// Отсчёты единицы в общей части: по каналу A и B.
struct Data<'a, T: Clone> {
    a: Vec<Cow<'a, [T]>>,
    b: Vec<Cow<'a, [T]>>,
}

impl<T: Sample> Data<'_, T> {
    fn at(plane: &[T], i: usize) -> u32 {
        plane.get(i).map_or(0, |v| v.value())
    }

    /// Кортеж A в `i` равен кортежу B в `j`.
    fn a_eq_b(&self, i: usize, j: usize) -> bool {
        self.a
            .iter()
            .zip(&self.b)
            .all(|(a, b)| a.get(i) == b.get(j))
    }

    fn ink_a(&self, i: usize) -> u64 {
        self.a.iter().map(|p| u64::from(Self::at(p, i))).sum()
    }

    fn ink_b(&self, i: usize) -> u64 {
        self.b.iter().map(|p| u64::from(Self::at(p, i))).sum()
    }

    fn max_delta(&self, i: usize) -> u32 {
        self.cross_delta(i, i)
    }

    /// Наибольшая по каналам |A(i) − B(j)|.
    fn cross_delta(&self, i: usize, j: usize) -> u32 {
        self.a
            .iter()
            .zip(&self.b)
            .map(|(a, b)| Self::at(a, i).abs_diff(Self::at(b, j)))
            .max()
            .unwrap_or(0)
    }
}

/// Pixel position in the common part: x, y.
pub(crate) type Pos = (usize, usize);

/// A unit around a pixel (S1-75-P4b, D1): samples of A and B and the mask in coordinates of
/// the common part. The whole path reads whole planes, the stream its held rows.
pub(crate) trait Window {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    /// Tuple A at `p` equals tuple B at `q`.
    fn a_eq_b(&self, p: Pos, q: Pos) -> bool;
    /// Largest per-channel |A(p) − B(q)|.
    fn cross_delta(&self, p: Pos, q: Pos) -> u32;
    /// Ink of A and of B at `p`.
    fn ink(&self, p: Pos) -> (u64, u64);
    /// The unit is compared with a mask.
    fn masked(&self) -> bool;
    /// Mask source at `p`.
    fn mask(&self, p: Pos) -> Option<Source>;
}

/// Parameters of the pixel rule.
pub(crate) struct Rule<'a> {
    pub(crate) t: &'a Thresholds,
    pub(crate) bits: Bits,
    /// Radius of the window, `shift_radius`.
    pub(crate) r: isize,
}

/// Counts of a unit outside [`UnitResult`]: pixels with `rounding` < |Δ| ≤ `wide16`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Extra {
    pub(crate) wide: u64,
}

/// The class of one pixel over its window of radius r (S1-75-P4b, D1): one rule for the
/// whole path and the stream. Counts go to `result`, `extra` and `smooth`; the source is
/// the M source of `ABOVE` and the owner of `CRACK`.
#[inline]
pub(crate) fn pixel<W: Window>(
    win: &W,
    p: Pos,
    rule: &Rule<'_>,
    smooth: &mut BTreeMap<Source, SmoothStats>,
    result: &mut UnitResult,
    extra: &mut Extra,
) -> (u8, Option<Source>) {
    let (ink_a, ink_b) = win.ink(p);
    result.ink_ours += ink_a;
    result.ink_ref += ink_b;
    // Equal tuples outside M: the common case, kept inline.
    if (!win.masked() || win.mask(p).is_none()) && win.a_eq_b(p, p) {
        return (EQUAL, None);
    }
    differing(win, p, rule, smooth, result, extra, (ink_a, ink_b))
}

/// [`pixel`] past the equal tuples outside M.
#[inline(never)]
fn differing<W: Window>(
    win: &W,
    p: Pos,
    rule: &Rule<'_>,
    smooth: &mut BTreeMap<Source, SmoothStats>,
    result: &mut UnitResult,
    extra: &mut Extra,
    (ink_a, ink_b): (u64, u64),
) -> (u8, Option<Source>) {
    let (t, bits, r) = (rule.t, rule.bits, rule.r);
    let (w, h) = (win.width() as isize, win.height() as isize);
    let (x, y) = (p.0 as isize, p.1 as isize);
    let at = |xx: isize, yy: isize| -> Option<Pos> {
        (xx >= 0 && yy >= 0 && xx < w && yy < h).then_some((xx as usize, yy as usize))
    };
    // Край M источников с краем (патчи 6–7, решение 2026-11-28, (1)): пиксели, у которых
    // в окне радиуса сдвига есть и пиксель M этого источника, и пиксель вне его.
    let on_edge = || -> Option<Source> {
        if win.masked() {
            edge_at(win, x, y, r)
        } else {
            None
        }
    };
    // Соседи A и B в радиусе сдвига: A(i) среди B и B(i) среди A.
    let shifted = || -> bool {
        let (mut found_a, mut found_b) = (false, false);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let Some(q) = at(x + dx, y + dy) else {
                    continue;
                };
                found_a = found_a || win.a_eq_b(p, q);
                found_b = found_b || win.a_eq_b(q, p);
                if found_a && found_b {
                    return true;
                }
            }
        }
        false
    };
    // «Плавный сдвиг» на краю M патчей (решение координатора 2026-11-28 по (Б) и (1)): как
    // «сдвиг», но отсчёты соседа другой стороны отличаются не больше порога `limit`.
    let smooth_shifted = |limit: u32| -> bool {
        let (mut found_a, mut found_b) = (false, false);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let Some(q) = at(x + dx, y + dy) else {
                    continue;
                };
                found_a = found_a || win.cross_delta(p, q) <= limit;
                found_b = found_b || win.cross_delta(q, p) <= limit;
                if found_a && found_b {
                    return true;
                }
            }
        }
        false
    };
    let limit = |owner: Source| t.smooth(owner).at(bits);
    // Пиксель M патчей (источник с краем).
    let patch = |q: Pos| -> Option<Source> { win.mask(q).filter(|s| s.edge()) };
    // «Трещина» стороны у патчей (решения координатора 2026-11-28 по (1) и по ревью диффа
    // части 1б): пиксель вне M, а оба его соседа по одному из четырёх направлений — в M
    // патчей (щель ровно в 1 пиксель); отсчёт эталона объясняется (не больше порога)
    // соседом стороны из M патчей. Такие пиксели — кандидаты допуска вместе с «выше порога»
    // (решения 2026-11-29 по (А)).
    let crack = || -> Option<Source> {
        let owner = [(1, 0), (0, 1), (1, 1), (1, -1)]
            .iter()
            .find_map(|&(dx, dy)| {
                let p = patch(at(x - dx, y - dy)?)?;
                patch(at(x + dx, y + dy)?)?;
                Some(p)
            })?;
        let lim = limit(owner);
        for dy in -r..=r {
            for dx in -r..=r {
                let Some(q) = at(x + dx, y + dy).filter(|&q| q != p) else {
                    continue;
                };
                if patch(q).is_some() && win.cross_delta(q, p) <= lim {
                    return Some(owner);
                }
            }
        }
        None
    };
    // Внутри M: «равно», «плавный цвет» (|Δ| ≤ T) и «выше порога» — в допуске или
    // «настоящее» (решение 2026-11-28, (Б)); на краю M патчей выше порога — сначала
    // «сдвиг» без знакового теста (решение 2026-11-28, (1)).
    if let Some(source) = win.mask(p) {
        let equal = win.a_eq_b(p, p);
        let delta = if equal { 0 } else { win.cross_delta(p, p) };
        if stats(smooth, source, t, bits).note(delta) {
            result.diff += 1;
            return (SMOOTH, None);
        }
        if equal {
            return (EQUAL, None);
        }
        result.diff += 1;
        return match on_edge() {
            Some(owner) if shifted() => {
                stats(smooth, owner, t, bits).edge_shift += 1;
                (EDGE_SHIFT, None)
            }
            Some(owner) if smooth_shifted(limit(owner)) => {
                stats(smooth, owner, t, bits).edge_smooth += 1;
                (EDGE_SHIFT, None)
            }
            _ => {
                stats(smooth, source, t, bits).above += 1;
                (ABOVE, Some(source))
            }
        };
    }
    if win.a_eq_b(p, p) {
        return (EQUAL, None);
    }
    result.diff += 1;
    let delta = win.cross_delta(p, p);
    if delta > t.rounding && delta <= t.wide16 {
        extra.wide += 1;
    }
    let plus = ink_a > ink_b;
    if delta <= t.rounding {
        result.rounding += 1;
        return (if plus { ROUND_PLUS } else { ROUND_MINUS }, None);
    }
    if shifted() {
        if let Some(owner) = on_edge() {
            stats(smooth, owner, t, bits).edge_shift += 1;
            (EDGE_SHIFT, None)
        } else {
            result.shift += 1;
            if plus {
                result.shift_plus += 1;
                (SHIFT_PLUS, None)
            } else {
                result.shift_minus += 1;
                (SHIFT_MINUS, None)
            }
        }
    } else if let Some(owner) = on_edge().filter(|&o| smooth_shifted(limit(o))) {
        stats(smooth, owner, t, bits).edge_smooth += 1;
        (EDGE_SHIFT, None)
    } else if let Some(owner) = crack() {
        stats(smooth, owner, t, bits).edge_crack += 1;
        (CRACK, Some(owner))
    } else {
        result.real += 1;
        result.real_maxd = result.real_maxd.max(delta);
        (REAL, None)
    }
}

/// Край M источников с краем ([`Source::edge`]): у пикселя общей части в окне радиуса
/// `r` (с ним самим) есть пиксель M этого источника и пиксель вне его. Значение — источник
/// края; пиксели за общей частью не считаются.
fn edge_at<W: Window>(win: &W, x: isize, y: isize, r: isize) -> Option<Source> {
    let (w, h) = (win.width() as isize, win.height() as isize);
    let (mut owner, mut outside) = (None, false);
    for dy in -r..=r {
        for dx in -r..=r {
            let (xx, yy) = (x + dx, y + dy);
            if xx < 0 || yy < 0 || xx >= w || yy >= h {
                continue;
            }
            match win.mask((xx as usize, yy as usize)) {
                Some(source) if source.edge() => owner = owner.or(Some(source)),
                _ => outside = true,
            }
        }
    }
    if outside { owner } else { None }
}

/// The whole path's [`Window`]: cropped planes and mask of the common part.
struct Whole<'a, 'b, T: Clone> {
    data: &'a Data<'b, T>,
    inside: Inside<'a>,
    w: usize,
    h: usize,
}

impl<T: Sample> Window for Whole<'_, '_, T> {
    fn width(&self) -> usize {
        self.w
    }

    fn height(&self) -> usize {
        self.h
    }

    fn a_eq_b(&self, p: Pos, q: Pos) -> bool {
        self.data.a_eq_b(p.1 * self.w + p.0, q.1 * self.w + q.0)
    }

    fn cross_delta(&self, p: Pos, q: Pos) -> u32 {
        self.data
            .cross_delta(p.1 * self.w + p.0, q.1 * self.w + q.0)
    }

    fn ink(&self, p: Pos) -> (u64, u64) {
        let i = p.1 * self.w + p.0;
        (self.data.ink_a(i), self.data.ink_b(i))
    }

    fn masked(&self) -> bool {
        self.inside.is_some()
    }

    fn mask(&self, p: Pos) -> Option<Source> {
        self.inside
            .and_then(|m| m.get(p.1 * self.w + p.0).copied().flatten())
    }
}

fn run<T: Sample>(
    planes: &[(&[T], u32, &[T], u32)],
    width: u32,
    height: u32,
    bits: Bits,
    t: &Thresholds,
    inside: Inside<'_>,
    result: &mut UnitResult,
) {
    let data = Data {
        a: planes
            .iter()
            .map(|(a, aw, _, _)| crop(a, *aw, width, height))
            .collect(),
        b: planes
            .iter()
            .map(|(_, _, b, bw)| crop(b, *bw, width, height))
            .collect(),
    };
    let (w, h) = (width as usize, height as usize);
    let mut class = vec![EQUAL; w * h];
    let mut extra = Extra::default();
    let mut smooth: BTreeMap<Source, SmoothStats> = BTreeMap::new();
    let win = Whole {
        data: &data,
        inside,
        w,
        h,
    };
    let rule = Rule {
        t,
        bits,
        r: t.shift_radius as isize,
    };
    let mut cracks: Vec<(usize, Source)> = Vec::new();
    for (y, row) in class.chunks_mut(w.max(1)).enumerate() {
        for (x, slot) in row.iter_mut().enumerate() {
            let (c, source) = pixel(&win, (x, y), &rule, &mut smooth, result, &mut extra);
            *slot = c;
            if let (CRACK, Some(owner)) = (c, source) {
                cracks.push((y * w + x, owner));
            }
        }
    }
    let wide = extra.wide;
    if bits == Bits::Sixteen {
        result.marks.wide16 = Some(wide);
    }
    // Допуск (решения Ильи 2026-11-28 (Б), 2026-11-29 (А) и (1)). Кандидаты — «выше
    // порога» (внутри M своего источника) и «трещины» (источник патчей, чья это щель);
    // прочие пиксели вне M судит свой класс, кандидатами они не бывают. Доля — по всем
    // кандидатам (одиночным и в пятнах): больше одного на `per` пикселей M источника — все
    // кандидаты источника «настоящие». Пятно — 8-связное множество кандидатов одного
    // источника, одиночный кандидат — пятно из 1 пикселя; пятно больше `smooth_spot`
    // пикселей — тоже все «настоящие»; иначе — «плавный цвет» и «трещина».
    let decided = |s: &SmoothStats| -> bool {
        let per = t.smooth_per(s.source);
        let count = s.above + s.edge_crack;
        count > 0 && (per == 0 || count.saturating_mul(per) > s.mask)
    };
    // Источники с кандидатами, у которых итог не решён долей: только их пятна ищутся. У
    // решённых (без допуска или доля превышена) все кандидаты и так «настоящие» — обход не
    // нужен, их `spots` и `spot_max` остаются 0.
    let open: Vec<Source> = smooth
        .values()
        .filter(|s| s.above + s.edge_crack > 0 && !decided(s))
        .map(|s| s.source)
        .collect();
    if !open.is_empty() {
        let mut candidates: Vec<Option<Source>> = vec![None; class.len()];
        for (i, (c, slot)) in class.iter().zip(candidates.iter_mut()).enumerate() {
            if *c == ABOVE {
                *slot = inside
                    .and_then(|m| m.get(i).copied().flatten())
                    .filter(|s| open.contains(s));
            }
        }
        for &(i, owner) in &cracks {
            if let Some(slot) = candidates.get_mut(i)
                && open.contains(&owner)
            {
                *slot = Some(owner);
            }
        }
        components(
            w,
            h,
            &candidates,
            1,
            |c| c.is_some(),
            |a, b| a == b,
            |members| {
                let source = members
                    .first()
                    .and_then(|&i| candidates.get(i).copied().flatten());
                if let Some(s) = source.and_then(|s| smooth.get_mut(&s)) {
                    s.spots += u64::from(members.len() >= 2);
                    s.spot_max = s.spot_max.max(members.len() as u64);
                }
            },
        );
    }
    for s in smooth.values_mut() {
        let count = s.above + s.edge_crack;
        s.over = count > 0 && (decided(s) || s.spot_max > t.smooth_spot(s.source));
    }
    for &(i, owner) in &cracks {
        let over = smooth.get(&owner).is_some_and(|s| s.over);
        if let Some(slot) = class.get_mut(i) {
            if over {
                result.real += 1;
                result.real_maxd = result.real_maxd.max(data.max_delta(i));
                *slot = REAL;
            } else {
                *slot = EDGE_SHIFT;
            }
        }
    }
    if smooth.values().any(|s| s.above > 0) {
        for (i, slot) in class.iter_mut().enumerate() {
            if *slot != ABOVE {
                continue;
            }
            let over = inside
                .and_then(|m| m.get(i).copied().flatten())
                .and_then(|source| smooth.get(&source))
                .is_some_and(|s| s.over);
            if over {
                result.real += 1;
                result.real_maxd = result.real_maxd.max(data.max_delta(i));
                *slot = REAL;
            } else {
                *slot = SMOOTH;
            }
        }
    }
    result.smooth = smooth.into_values().collect();
    result.page_bias = t.biased(result.shift_plus as usize, result.shift_minus as usize);

    let is_shift = |c: u8| c == SHIFT_PLUS || c == SHIFT_MINUS;
    let count = |members: &[usize]| {
        let plus = members
            .iter()
            .filter(|&&i| class.get(i) == Some(&SHIFT_PLUS))
            .count();
        Group {
            size: members.len(),
            plus,
            minus: members.len() - plus,
        }
    };
    let mut groups = Vec::new();
    components(
        w,
        h,
        &class,
        1,
        is_shift,
        |_, _| true,
        |members| {
            let group = count(members);
            if group.size >= t.sign_group && t.biased(group.plus, group.minus) {
                groups.push(group);
            }
        },
    );
    result.biased_groups = groups;
    let mut scattered = 0;
    components(
        w,
        h,
        &class,
        t.scatter_radius as usize,
        is_shift,
        |_, _| true,
        |members| {
            let group = count(members);
            if group.size >= t.sign_group && t.biased(group.plus, group.minus) {
                scattered += 1;
            }
        },
    );
    result.marks.scattered_bias = scattered;
    let mut systematic = 0;
    components(
        w,
        h,
        &class,
        1,
        |c| c == ROUND_PLUS || c == ROUND_MINUS,
        |a, b| a == b,
        |members| {
            if members.len() >= t.rounding_region {
                systematic += 1;
            }
        },
    );
    result.marks.systematic_rounding = systematic;

    let mut regions = Vec::new();
    components(
        w,
        h,
        &class,
        1,
        |c| c == REAL,
        |_, _| true,
        |members| {
            let mut bbox = [u32::MAX, u32::MAX, 0, 0];
            let mut max_delta = 0;
            let mut ink_delta = 0i64;
            for &i in members {
                let (x, y) = ((i % w) as u32, (i / w) as u32);
                bbox = [
                    bbox[0].min(x),
                    bbox[1].min(y),
                    bbox[2].max(x),
                    bbox[3].max(y),
                ];
                max_delta = max_delta.max(data.max_delta(i));
                ink_delta += data.ink_a(i) as i64 - data.ink_b(i) as i64;
            }
            regions.push(Region {
                bbox,
                area: members.len(),
                max_delta,
                ink_delta,
            });
        },
    );
    result.real_comps = regions.len() as u64;
    result.real_big = regions.iter().map(|r| r.area as u64).max().unwrap_or(0);
    // Крупнейшие первыми; при равной площади — по порядку обхода.
    regions.sort_by_key(|r| std::cmp::Reverse(r.area));
    regions.truncate(8);
    result.regions = regions;
    let ink_ref = result.ink_ref as f64;
    result.marks.ink = (result.ink_ours.abs_diff(result.ink_ref) as f64) / ink_ref.max(1.0) > t.ink;
}

/// Счёт «плавного цвета» источника в единице; порог — по разрядности растра.
pub(crate) fn stats<'m>(
    map: &'m mut BTreeMap<Source, SmoothStats>,
    source: Source,
    t: &Thresholds,
    bits: Bits,
) -> &'m mut SmoothStats {
    map.entry(source)
        .or_insert_with(|| SmoothStats::new(source, t.smooth(source).at(bits)))
}

/// Связные области пикселей с `member(класс)`: соседи — в окрестности `radius`
/// (расстояние Чебышёва), пары — при `same(класс, класс)`. Обход — по порядку
/// пикселей, `visit` получает пиксели области.
fn components<C: Copy>(
    w: usize,
    h: usize,
    class: &[C],
    radius: usize,
    member: impl Fn(C) -> bool,
    same: impl Fn(C, C) -> bool,
    mut visit: impl FnMut(&[usize]),
) {
    let mut seen = vec![false; class.len()];
    let mut stack = Vec::new();
    let mut members = Vec::new();
    let r = radius as isize;
    for start in 0..class.len() {
        let Some(&c) = class.get(start) else { continue };
        if !member(c) || seen.get(start).copied().unwrap_or(true) {
            continue;
        }
        members.clear();
        stack.push(start);
        if let Some(s) = seen.get_mut(start) {
            *s = true;
        }
        while let Some(i) = stack.pop() {
            members.push(i);
            let Some(&ci) = class.get(i) else { continue };
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            for dy in -r..=r {
                for dx in -r..=r {
                    let (xx, yy) = (x + dx, y + dy);
                    if xx < 0 || yy < 0 || xx >= w as isize || yy >= h as isize {
                        continue;
                    }
                    let j = yy as usize * w + xx as usize;
                    let Some(&cj) = class.get(j) else { continue };
                    if member(cj) && same(ci, cj) && !seen.get(j).copied().unwrap_or(true) {
                        if let Some(s) = seen.get_mut(j) {
                            *s = true;
                        }
                        stack.push(j);
                    }
                }
            }
        }
        members.sort_unstable();
        visit(&members);
    }
}

pub(crate) mod spool;
pub mod stream;

#[cfg(test)]
mod tests;
