//! Класс «плавный цвет» (бриф S1-19, Р12; Контракт п. 1).
//!
//! Сторона даёт маску M: на пиксель — источник «плавного цвета» или ничего. Внутри M по
//! каждой единице: |Δ| = 0 — «равно»; 1 ≤ |Δ| ≤ порога источника для разрядности растра
//! — «плавный цвет»; больше — «выше порога». Пиксели выше порога — кандидаты допуска
//! (решения Ильи 2026-11-28, вариант (Б), и 2026-11-29, варианты (А) и (1)). Пятно —
//! 8-связное множество кандидатов одного источника в одной единице. В допуск идут пятна не
//! больше [`Thresholds::smooth_spot`] пикселей (одиночные и пары); есть пятно больше — все
//! кандидаты источника в единице «настоящие». Затем доля: кандидатов больше одного на
//! [`Thresholds::smooth_per`] пикселей M источника в единице — тоже все «настоящие»;
//! иначе они «плавный цвет».
//! Пиксель вне M кандидатом не бывает (кроме «трещины» ниже) — его судит свой класс.
//! Округления, сдвига, знакового теста и пометок «систематическое округление» и «16 бит»
//! внутри M нет; эрозии нет. «Плавный цвет» принимается, как округление: итог — «совпал с
//! допуском».
//!
//! Край M патчей ([`Source::Patch`], типы 6–7; решение Ильи 2026-11-28, вариант (1)):
//! пиксели, у которых в окне радиуса сдвига есть и пиксель M, и пиксель вне M. На краю
//! пиксель, который объясняет «сдвиг», — «сдвиг на краю»: он не идёт в знаковый тест
//! (группы, перекос страницы, «рассеянный перекос»); внутри M прежде — только выше порога.
//! Не объяснил точный «сдвиг» — «плавный сдвиг» (решение координатора 2026-11-28 по (Б) и
//! (1)): у A(i) в окне B и у B(i) в окне A есть отсчёт, отличный не больше порога T той же
//! разрядности; тоже без знакового теста, отдельным счётом. «Трещина» стороны (решения
//! координатора 2026-11-28 по (1) и по ревью диффа части 1б): пиксель вне M, у которого
//! оба соседа по одному из четырёх направлений — в M патчей (щель ровно в 1 пиксель), а
//! отсчёт эталона объяснён соседом стороны из M патчей (не больше T). «Трещины» — тоже
//! кандидаты допуска своего источника, под тем же правилом пятен и доли: трещина и
//! соседний пиксель выше порога — одно пятно; в допуске — «совпал с допуском» без
//! знакового теста, отдельным счётом.
//! Вне M — прежние классы. Маски нет — итог тот же, что у [`compare`](crate::compare).
use std::collections::BTreeMap;

use crate::classes::{self, Thresholds, UnitResults};
use crate::{Bits, Rendered};

/// Источник «плавного цвета» на пикселе стороны.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Source {
    /// Шейдинг типов 1, 4, 5 (S1-19).
    Shade,
    /// Шейдинг-патчи типов 6, 7 (S1-19): край M — «сдвигом» без знакового теста.
    Patch,
    /// Фильтр `/Interpolate` изображения (бриф S1-17, Р9, Р14): последнее значение
    /// пикселя дал фильтр; сглаживающее увеличение маски ближайшим соседом в M не входит.
    Interpolate,
}

impl Source {
    /// Машинное имя в `report.json`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Shade => "shade",
            Self::Patch => "patch",
            Self::Interpolate => "interpolate",
        }
    }

    pub fn russian(self) -> &'static str {
        match self {
            Self::Shade => "шейдинг",
            Self::Patch => "шейдинг-патчи",
            Self::Interpolate => "интерполяция",
        }
    }

    /// Край M сверяется «сдвигом» без знакового теста.
    pub fn edge(self) -> bool {
        matches!(self, Self::Patch)
    }
}

/// Порог в единицах устройства: (8 бит, 16 бит), как `rounding` и `wide16`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Levels {
    pub eight: u32,
    pub sixteen: u32,
}

impl Levels {
    /// (T, 257·T): уровень 8 бит — 257 уровней 16 бит (65535 = 257·255).
    pub const fn of_eight(t: u32) -> Self {
        Self {
            eight: t,
            sixteen: t.saturating_mul(257),
        }
    }

    /// Порог для разрядности растра.
    pub fn at(self, bits: Bits) -> u32 {
        match bits {
            Bits::Eight => self.eight,
            Bits::Sixteen => self.sixteen,
        }
    }
}

/// T шейдингов — решение Ильи 2026-11-28, вариант (Б): 13 — наибольшая |Δ| типов 1, 4, 5
/// в замере шага 0 «gs против gs» (`docs/tasks/S1-19/measurements.md`, §2, «**Порог.**»).
pub const SMOOTH_SHADE: u32 = 13;

/// Допуск шейдингов — то же решение: не больше 1 пикселя выше порога на 10 000 пикселей M.
pub const SMOOTH_SHADE_PER: u64 = 10_000;

/// Пятно шейдингов в допуске — решения Ильи 2026-11-29, варианты (А) и (1): связное
/// множество кандидатов до 2 пикселей идёт в допуск, от 3 — ошибка. 2 — наибольшее пятно
/// в замере «gs против gs» (`docs/tasks/S1-19/measurements.md`, §7).
pub const SMOOTH_SHADE_SPOT: u64 = 2;
/// Порог интерполяции (бриф S1-17, Р9 вариант (А), Р14; до решения Ильи — вариант (А)):
/// 8 бит — 0 (фильтр точен по `research/24` §4.4), 16 бит — 2 (путь K-кривой DeviceGray
/// на `psdcmyk16`, §4.4 «Проверка»). Допуска нет (решение Ильи по S1-17 (А): порог без
/// допуска; [`Thresholds::smooth_per`] — 0).
pub const INTERPOLATE: Levels = Levels {
    eight: 0,
    sixteen: 2,
};

/// Маска стороны: источник на пиксель растра стороны, по строкам сверху вниз.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Smooth {
    pub width: u32,
    pub height: u32,
    /// `width × height` отсчётов; `None` — пиксель вне M.
    pub sources: Vec<Option<Source>>,
}

impl Smooth {
    /// Пустая маска: ни одного пикселя в M.
    pub fn new(width: u32, height: u32) -> Self {
        let area = u64::from(width) * u64::from(height);
        Self {
            width,
            height,
            sources: vec![None; usize::try_from(area).unwrap_or(0)],
        }
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.height).then(|| y as usize * self.width as usize + x as usize)
    }

    /// Источник пикселя; вне растра — `None`.
    pub fn get(&self, x: u32, y: u32) -> Option<Source> {
        self.index(x, y)
            .and_then(|i| self.sources.get(i).copied().flatten())
    }

    /// Поставить источник пикселя; вне растра — ничего.
    pub fn set(&mut self, x: u32, y: u32, source: Option<Source>) {
        if let Some(slot) = self.index(x, y).and_then(|i| self.sources.get_mut(i)) {
            *slot = source;
        }
    }

    /// Размер маски совпадает с растром стороны.
    pub(crate) fn fits(&self, side: &Rendered) -> bool {
        self.width == side.width
            && self.height == side.height
            && u64::try_from(self.sources.len()).is_ok_and(|n| n == side.area())
    }
}

/// Счёт «плавного цвета» одной единицы по одному источнику.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SmoothStats {
    pub source: Source,
    /// Порог источника для разрядности растра.
    pub threshold: u32,
    /// Пикселей M в общей части.
    pub mask: u64,
    /// Пикселей «плавного цвета»: 1 ≤ |Δ| ≤ `threshold`.
    pub smooth: u64,
    /// Пикселей M выше порога (без «сдвига на краю»): кандидаты допуска.
    pub above: u64,
    /// Кандидаты допуска («выше порога» и «трещины») «настоящие»: есть пятно больше
    /// [`Thresholds::smooth_spot`] или их больше допуска.
    pub over: bool,
    /// Пятен: 8-связных множеств из 2 и более кандидатов допуска этого источника, в том
    /// числе в допуске (решения Ильи 2026-11-29, (А) и (1)).
    pub spots: u64,
    /// Пикселей в наибольшем связном множестве кандидатов (одиночный — 1). 0 — кандидатов
    /// нет или пятна не искались: итог источника решён долей (без допуска или доля
    /// превышена), все кандидаты и так «настоящие».
    pub spot_max: u64,
    /// «Сдвиг на краю» M ([`Source::edge`]), внутри M и рядом: без знакового теста.
    pub edge_shift: u64,
    /// «Плавный сдвиг на краю»: сосед другой стороны в радиусе сдвига отличается не больше
    /// `threshold` (точного совпадения нет); тоже без знакового теста.
    pub edge_smooth: u64,
    /// «Трещина» стороны у патчей: щель ровно в 1 пиксель вне M, отсчёт эталона объяснён
    /// соседом из M (не больше `threshold`); кандидат допуска, как `above`; в допуске — без
    /// знакового теста.
    pub edge_crack: u64,
    /// Наибольшая |Δ| в M (вместе с «настоящими») и пикселей на ней.
    pub max_delta: u32,
    pub at_max: u64,
    /// Гистограмма |Δ| от 1 до `threshold`: только непустые.
    pub histogram: BTreeMap<u32, u64>,
}

impl SmoothStats {
    pub(crate) fn new(source: Source, threshold: u32) -> Self {
        Self {
            source,
            threshold,
            mask: 0,
            smooth: 0,
            above: 0,
            over: false,
            spots: 0,
            spot_max: 0,
            edge_shift: 0,
            edge_smooth: 0,
            edge_crack: 0,
            max_delta: 0,
            at_max: 0,
            histogram: BTreeMap::new(),
        }
    }

    /// Учесть пиксель M с |Δ| = `delta`; `true` — «плавный цвет».
    pub(crate) fn note(&mut self, delta: u32) -> bool {
        self.mask += 1;
        match delta.cmp(&self.max_delta) {
            std::cmp::Ordering::Greater => {
                self.max_delta = delta;
                self.at_max = 1;
            }
            std::cmp::Ordering::Equal => self.at_max += 1,
            std::cmp::Ordering::Less => {}
        }
        if delta == 0 || delta > self.threshold {
            return false;
        }
        self.smooth += 1;
        *self.histogram.entry(delta).or_default() += 1;
        true
    }
}

/// Сравнить растр стороны с эталоном с маской «плавного цвета» стороны.
/// `compare(s, r, t) == compare_smooth(s, r, None, t)`; маска другого размера, чем растр
/// стороны, — отказ `side.format`.
pub fn compare_smooth(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&Smooth>,
    t: &Thresholds,
) -> UnitResults {
    classes::compare_masked(side, reference, smooth, t)
}

#[cfg(test)]
mod tests;
