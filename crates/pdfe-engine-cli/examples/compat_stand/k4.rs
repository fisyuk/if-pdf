//! Строки К4 стенда (бриф S1-47 П6б, пп. 4, 5): числа `inkcov`, `ink_cov` сторон против
//! композита `tiff32nc` той же стороны и допуск разности по классам пары. Общий для примера
//! `compat_stand` и теста `compat_stand` (`#[path]`); нужен соседний модуль `check`.
#![allow(dead_code)]

use gsref::classes::{Thresholds, compare};
use gsref::{Bits, Plane, Rendered, Samples};

/// Страница больше этого числа пикселей идёт без классов (бриф П6б, п. 4).
pub const BIG: u64 = 50_000_000;

/// Пластины композита по порядку каналов.
pub const PLATES: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// Устройство покрытия.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dev {
    /// `inkcov`: доля пикселей с ненулевым каналом.
    Share,
    /// `ink_cov`: средний тон канала × 100.
    Tone,
}

impl Dev {
    pub const ALL: [Dev; 2] = [Dev::Share, Dev::Tone];

    pub fn name(self) -> &'static str {
        match self {
            Dev::Share => "inkcov",
            Dev::Tone => "ink_cov",
        }
    }
}

/// Число ненулевых пикселей и сумма 8-битных значений по каналу C, M, Y, K композита
/// (пиксели по четыре байта).
pub fn stats(cmyk: &[u8]) -> ([u64; 4], [u64; 4]) {
    let (mut nonzero, mut sum) = ([0u64; 4], [0u64; 4]);
    for px in cmyk.as_chunks::<4>().0 {
        for c in 0..4 {
            nonzero[c] += u64::from(px[c] != 0);
            sum[c] += u64::from(px[c]);
        }
    }
    (nonzero, sum)
}

/// `z` по каналу (бриф П6б, п. 4): пиксели, где у одной стороны 0, а у другой 1.
pub fn zero_one(a: &[u8], b: &[u8]) -> [u64; 4] {
    let mut z = [0u64; 4];
    for (pa, pb) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        for c in 0..4 {
            z[c] += u64::from(matches!((pa[c], pb[c]), (0, 1) | (1, 0)));
        }
    }
    z
}

/// Число устройства по композиту в единицах 10⁻⁵ (сверка формулы, бриф П6б, п. 5): то же
/// f64 и тот же `{:8.5}`, что `coverage` (`src/gs/raster.rs`); `None` — `n` = 0.
pub fn formula(dev: Dev, nonzero: u64, sum: u64, n: u64) -> Option<i64> {
    if n == 0 {
        return None;
    }
    let n = n as f64;
    let v = match dev {
        Dev::Share => nonzero as f64 / n,
        Dev::Tone => sum as f64 * 100.0 / (n * 255.0),
    };
    crate::check::fixed5(format!("{v:8.5}").trim())
}

/// Допуск К4 (бриф П6б, п. 5) в целых: `delta` — наше минус gs в 10⁻⁵, `shift` (k) и `z` —
/// по каналу, `n` = W × H. `slack` — с членом `z` у `inkcov` и 1/255 у `ink_cov`.
/// `inkcov`: |Δ| ≤ (shift + z) / N + 10⁻⁵ ⇔ |Δ| · N ≤ (shift + z) · 10⁵ + N.
/// `ink_cov`: |Δ| ≤ 100 · (shift / N + 1/255) + 10⁻⁵ ⇔
/// |Δ| · 255 · N ≤ 255 · 10⁷ · shift + 10⁷ · N + 255 · N.
pub fn bound(dev: Dev, delta: i64, shift: u64, z: u64, n: u64, slack: bool) -> bool {
    let d = u128::from(delta.unsigned_abs());
    let (n, shift, z) = (u128::from(n), u128::from(shift), u128::from(z));
    let on = u128::from(slack);
    match dev {
        Dev::Share => d * n <= (shift + on * z) * 100_000 + n,
        Dev::Tone => d * 255 * n <= 255 * 10_000_000 * shift + on * 10_000_000 * n + 255 * n,
    }
}

/// Сторона страницы в записи пары: W × H и, если страница прочитана и не велика, число
/// ненулевых и сумма по каналу.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    pub w: u32,
    pub h: u32,
    pub stats: Option<([u64; 4], [u64; 4])>,
}

/// Классы пары по каналу: `rounding`, `shift`, `real`.
pub type Classes = [[u64; 3]; 4];

/// Итог страницы К4 (бриф П6б, п. 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Page {
    /// В допуске; `slack` — только благодаря `z` (`inkcov`) или 1/255 (`ink_cov`).
    Within { slack: bool },
    /// Вне допуска.
    Outside,
    /// W × H разный.
    Size,
    /// Больше [`BIG`] пикселей.
    Big,
    /// Число gs ≠ формула по его композиту.
    GsFormula,
    /// Наше число ≠ формула по нашему композиту (ворота 1 П3).
    OurFormula,
    /// Сторона страницы не прочитана.
    NoPair,
}

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Page::Within { .. } => "в допуске",
            Page::Outside => "вне допуска",
            Page::Size => "размер",
            Page::Big => "велика",
            Page::GsFormula => "gs ≠ композит",
            Page::OurFormula => "наше ≠ композит",
            Page::NoPair => "нет пары",
        }
    }
}

/// Итог страницы по каналам: `gs_cov`, `our_cov` — числа устройства сторон (10⁻⁵).
/// Порядок: размер, велика, не прочитана, наша сверка, сверка gs, допуск.
pub fn page(
    dev: Dev,
    gs: &Side,
    ours: &Side,
    gs_cov: [i64; 4],
    our_cov: [i64; 4],
    cls: Option<&Classes>,
    z: Option<&[u64; 4]>,
) -> Page {
    if (gs.w, gs.h) != (ours.w, ours.h) {
        return Page::Size;
    }
    let n = u64::from(gs.w) * u64::from(gs.h);
    if n > BIG {
        return Page::Big;
    }
    let (Some(gst), Some(ost), Some(cls), Some(z)) = (&gs.stats, &ours.stats, cls, z) else {
        return Page::NoPair;
    };
    let off = |st: &([u64; 4], [u64; 4]), cov: [i64; 4]| {
        (0..4).any(|c| formula(dev, st.0[c], st.1[c], n).is_none_or(|f| (cov[c] - f).abs() > 1))
    };
    if off(ost, our_cov) {
        return Page::OurFormula;
    }
    if off(gst, gs_cov) {
        return Page::GsFormula;
    }
    let mut slack = false;
    for c in 0..4 {
        let delta = our_cov[c] - gs_cov[c];
        if !bound(dev, delta, cls[c][1], z[c], n, true) {
            return Page::Outside;
        }
        slack |= !bound(dev, delta, cls[c][1], z[c], n, false);
    }
    Page::Within { slack }
}

/// Файл «страницы» (бриф П6б, п. 5): у стороны строк устройства не столько, сколько кадров
/// композита, или у сторон разное число страниц.
pub fn pages_differ(
    gs_frames: usize,
    our_frames: usize,
    gs_lines: usize,
    our_lines: usize,
) -> bool {
    gs_frames != gs_lines || our_frames != our_lines || gs_frames != our_frames
}

/// Растр композита для `gsref::classes::compare`: пластины [`PLATES`], 8 бит.
fn rendered(w: u32, h: u32, cmyk: &[u8]) -> Rendered {
    let plates = PLATES
        .iter()
        .enumerate()
        .map(|(c, name)| Plane {
            name: name.as_bytes().to_vec(),
            ink: Samples::U8(cmyk.iter().skip(c).step_by(4).copied().collect()),
        })
        .collect();
    Rendered {
        width: w,
        height: h,
        bits: Bits::Eight,
        plates,
        rgb: None,
        composite: None,
    }
}

/// Классы пары (наша сторона против gs) с `Thresholds::default()` по пластинам [`PLATES`].
pub fn classes(w: u32, h: u32, ours: &[u8], gs: &[u8]) -> Classes {
    let r = compare(
        &rendered(w, h, ours),
        &rendered(w, h, gs),
        &Thresholds::default(),
    );
    let mut out = [[0u64; 3]; 4];
    for (c, name) in PLATES.iter().enumerate() {
        if let Some(u) = r.units.iter().find(|u| u.name == name.as_bytes()) {
            out[c] = [u.rounding, u.shift, u.real];
        }
    }
    out
}
