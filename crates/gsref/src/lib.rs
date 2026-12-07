//! Стенд сверки с Ghostscript (бриф S1-13): эталон gs по закреплённой сборке, растр
//! сравниваемой стороны по каналам и класс каждой разницы.
//!
//! Только для разработки: Ghostscript (AGPL) — внешняя программа, его код не берётся.
//! Платформенное — только через `cfg!()` в теле функций: крейт собирается везде, а
//! манифест и эталон считаются только на macOS.
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::fmt;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

pub mod aa;
pub mod arbiter;
pub mod cache;
pub mod classes;
pub mod cli;
pub mod fonts;
pub mod gs;
pub mod inks;
pub mod inputs;
pub mod manifest;
pub mod progress;
pub mod read;
pub mod recipe;
pub mod report;
pub mod run;
pub mod sample;
pub mod side;
pub mod smooth;

pub use aa::{AaResult, AaThresholds, SignGroup, SignTest, compare_aa, compare_aa_units};
pub use arbiter::rows::{CHECK_BAND, Mix, check_bound, check_rows};
pub use cache::{Cache, FetchedRows, Options, fetch_rows, reference, reference_full};
pub use classes::stream::{
    Comparator, Head, RenderedRows, RowSource, Rows, StreamError, Streamed, bound,
};
pub use classes::{COMPOSITE, Thresholds, UnitResult, UnitResults, Verdict, compare};
pub use manifest::{Manifest, manifest};
pub use read::rows::{Band, PageRows, PlaneRows};
pub use recipe::{Annots, Device, Frame, Media, PageBox, Profiles, Recipe};
pub use smooth::{INTERPOLATE, Levels, SMOOTH_SHADE, Smooth, SmoothStats, Source, compare_smooth};

/// Разрядность растра.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Bits {
    Eight,
    Sixteen,
}

impl Bits {
    /// Наибольшее значение отсчёта.
    pub fn max(self) -> u32 {
        match self {
            Self::Eight => 255,
            Self::Sixteen => 65535,
        }
    }

    /// Число бит отсчёта.
    pub fn depth(self) -> u8 {
        match self {
            Self::Eight => 8,
            Self::Sixteen => 16,
        }
    }
}

/// Отсчёты одной плоскости по строкам сверху вниз: краска, 0 — нет краски.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

impl Samples {
    pub fn len(&self) -> usize {
        match self {
            Self::U8(values) => values.len(),
            Self::U16(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn bits(&self) -> Bits {
        match self {
            Self::U8(_) => Bits::Eight,
            Self::U16(_) => Bits::Sixteen,
        }
    }

    /// Нет ни одного отсчёта с краской.
    pub fn is_blank(&self) -> bool {
        match self {
            Self::U8(values) => values.iter().all(|&v| v == 0),
            Self::U16(values) => values.iter().all(|&v| v == 0),
        }
    }

    /// Пустая плоскость той же разрядности.
    pub fn blank(bits: Bits, len: usize) -> Self {
        match bits {
            Bits::Eight => Self::U8(vec![0; len]),
            Bits::Sixteen => Self::U16(vec![0; len]),
        }
    }
}

/// Плоскость: пластина краски или канал RGB. Имя — байты как есть.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plane {
    pub name: Vec<u8>,
    pub ink: Samples,
}

/// Растр страницы: пластины (процессные и плашки) или RGB (`R`, `G`, `B`); у `tiffsep` —
/// ещё композит CMYK (бриф S1-16, Р14).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub bits: Bits,
    pub plates: Vec<Plane>,
    pub rgb: Option<Vec<Plane>>,
    /// Композит: у эталона — `p<N>.tif` рецепта `tiffsep` ([`reference_full`]), у стороны —
    /// если она его дала.
    pub composite: Option<Composite>,
}

impl Rendered {
    /// Число отсчётов одной плоскости.
    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Все плоскости: пластины, затем каналы RGB.
    pub fn planes(&self) -> impl Iterator<Item = &Plane> {
        self.plates.iter().chain(self.rgb.iter().flatten())
    }

    /// Размер и разрядность каждой плоскости согласованы с заголовком растра.
    pub fn check(&self) -> Result<(), String> {
        let area = usize::try_from(self.area()).map_err(|_| "растр слишком велик".to_string())?;
        for plane in self.planes() {
            if plane.ink.len() != area {
                return Err(format!(
                    "плоскость {} — {} отсчётов вместо {area}",
                    inks::encode(&plane.name),
                    plane.ink.len()
                ));
            }
            if plane.ink.bits() != self.bits {
                return Err(format!(
                    "плоскость {} другой разрядности",
                    inks::encode(&plane.name)
                ));
            }
        }
        if let Some(rgb) = &self.rgb
            && rgb.len() != 3
        {
            return Err(format!("каналов RGB {} вместо 3", rgb.len()));
        }
        if let Some(composite) = &self.composite
            && ((composite.width, composite.height) != (self.width, self.height)
                || composite.cmyk.len() as u64 != self.area() * 4)
        {
            return Err("композит другого размера, чем растр".into());
        }
        Ok(())
    }
}

/// Композит CMYK 8 бит (бриф S1-16, Р14): `p<N>.tif` `tiffsep` или композит стороны.
/// Сравнивается единицей [`COMPOSITE`] — кортежем четырёх каналов, если его дали обе
/// стороны (у эталона он есть только при рецепте `tiffsep`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Composite {
    pub width: u32,
    pub height: u32,
    /// C, M, Y, K по пикселям, строки сверху вниз; краска как есть.
    pub cmyk: Vec<u8>,
    /// CMYK-эквиваленты плашек во frac 0…32760 (`%%SeparationColor`) по порядку пластин
    /// после процессных; у стороны — пусто.
    pub colors: Vec<[u16; 4]>,
}

/// Хеш композита: sha256 от `gsref-composite-1`, ширины и высоты (`u32` BE) и байтов
/// C, M, Y, K по пикселям (по образцу [`plane_hash`]).
pub fn composite_hash(composite: &Composite) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"gsref-composite-1");
    hasher.update(composite.width.to_be_bytes());
    hasher.update(composite.height.to_be_bytes());
    hasher.update(&composite.cmyk);
    hasher.finalize().into()
}

/// Входной файл: копия в хранилище входов (`<входы>/<sha256>.pdf`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Input {
    pub path: PathBuf,
    pub label: Option<String>,
    pub sha256: [u8; 32],
    pub tags: Vec<String>,
}

impl Input {
    /// Имя входа в отчёте: метка, иначе первые 12 знаков sha256.
    pub fn name(&self) -> String {
        match &self.label {
            Some(label) => label.clone(),
            None => hex(&self.sha256).chars().take(12).collect(),
        }
    }
}

/// Ошибка стенда: прогон невозможен (код выхода 2). `code` — машинный код.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

/// Почему эталона нет.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefError {
    /// Итог страницы «нет эталона» с кодом (`gs.exit`, `gs.spots`…) — не ошибка стенда.
    NoReference { code: &'static str, complaint: bool },
    /// Ошибка кеша или запуска: прогон невозможен.
    Cache(Error),
}

impl From<Error> for RefError {
    fn from(error: Error) -> Self {
        Self::Cache(error)
    }
}

/// sha256 байтов.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Строчные шестнадцатеричные цифры.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Разбор 64 шестнадцатеричных цифр.
pub fn parse_sha256(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (slot, pair) in out.iter_mut().zip(bytes.chunks(2)) {
        let pair = std::str::from_utf8(pair).ok()?;
        *slot = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

/// Хеш плоскости (бриф, Р9): sha256 от `gsref-plane-1`, длины имени (`u32` BE), имени,
/// ширины и высоты (`u32` BE), разрядности (`u8`) и значений краски (байт или `u16` BE).
pub fn plane_hash(width: u32, height: u32, bits: Bits, plane: &Plane) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"gsref-plane-1");
    let name_len = u32::try_from(plane.name.len()).unwrap_or(u32::MAX);
    hasher.update(name_len.to_be_bytes());
    hasher.update(&plane.name);
    hasher.update(width.to_be_bytes());
    hasher.update(height.to_be_bytes());
    hasher.update([bits.depth()]);
    match &plane.ink {
        Samples::U8(values) => hasher.update(values),
        Samples::U16(values) => {
            let mut buffer = Vec::with_capacity(values.len().min(1 << 20) * 2);
            for chunk in values.chunks(1 << 20) {
                buffer.clear();
                for value in chunk {
                    buffer.extend_from_slice(&value.to_be_bytes());
                }
                hasher.update(&buffer);
            }
        }
    }
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha_text_round_trip() {
        let digest = sha256(b"abc");
        assert_eq!(
            hex(&digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(parse_sha256(&hex(&digest)), Some(digest));
        assert_eq!(parse_sha256("xyz"), None);
    }

    #[test]
    fn plane_hash_covers_every_field() {
        let plane = Plane {
            name: b"Die".to_vec(),
            ink: Samples::U8(vec![0, 1, 2, 3]),
        };
        let base = plane_hash(2, 2, Bits::Eight, &plane);
        assert_ne!(base, plane_hash(4, 1, Bits::Eight, &plane));
        assert_ne!(base, plane_hash(2, 2, Bits::Sixteen, &plane));
        let renamed = Plane {
            name: b"Die2".to_vec(),
            ..plane.clone()
        };
        assert_ne!(base, plane_hash(2, 2, Bits::Eight, &renamed));
        let wide = Plane {
            name: b"Die".to_vec(),
            ink: Samples::U16(vec![0, 1, 2, 3]),
        };
        assert_ne!(base, plane_hash(2, 2, Bits::Eight, &wide));
    }
}
