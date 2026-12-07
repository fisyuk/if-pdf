//! Тип программы шрифта и подготовка для FreeType (бриф S1-18, Р5;
//! research/25 §12.1, §4.4, §16).

use std::sync::Arc;

use crate::bytes::slice;
use crate::{cff, sfnt, type1};

/// Отказ разбора программы: битая (границы), «R8+» или «gs рисует, мы нет».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Broken(&'static str),
    Later(&'static str),
    /// gs рисует, мы нет.
    GsOnly(&'static str),
}

/// FontMatrix по умолчанию у CFF и Type 1.
pub(crate) const DEFAULT_MATRIX: [f64; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];

/// The program stream key in the descriptor and its `/Subtype` (for `FontFile3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    FontFile,
    FontFile2,
    /// `FontFile3` with `/Subtype` `Type1C`, `CIDFontType0C` or `OpenType`.
    FontFile3Type1C,
    FontFile3CidType0C,
    FontFile3OpenType,
    /// `FontFile3` without a known `/Subtype`.
    FontFile3,
}

/// The program format as FreeType sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    TrueType,
    Type1,
    /// A bare CFF (including one taken out of OpenType); `cid` means CID-keyed.
    Cff,
}

/// Тип по первым байтам (§12.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sniffed {
    TrueType,
    OpenTypeCff,
    Type1,
    Cff,
}

fn sniff(data: &[u8]) -> Option<Sniffed> {
    let head = |n: usize| slice(data, 0, n);
    if head(4) == Some(&[0, 1, 0, 0]) || head(4) == Some(b"true") || head(4) == Some(b"ttcf") {
        Some(Sniffed::TrueType)
    } else if head(4) == Some(b"OTTO") {
        Some(Sniffed::OpenTypeCff)
    } else if head(3) == Some(b"%!P") {
        Some(Sniffed::Type1)
    } else if head(3) == Some(&[1, 0, 4]) {
        Some(Sniffed::Cff)
    } else if head(2) == Some(&[0x80, 0x01]) {
        Some(Sniffed::Type1)
    } else {
        None
    }
}

fn by_key(key: Key) -> Sniffed {
    match key {
        Key::FontFile => Sniffed::Type1,
        Key::FontFile2 => Sniffed::TrueType,
        Key::FontFile3OpenType => Sniffed::OpenTypeCff,
        Key::FontFile3Type1C | Key::FontFile3CidType0C | Key::FontFile3 => Sniffed::Cff,
    }
}

/// Программа для FreeType: байты, формат, исходная FontMatrix.
#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    pub bytes: Arc<[u8]>,
    pub format: Format,
    pub matrix: [f64; 6],
    pub cid: bool,
    /// Тип по байтам не совпал с ключом: gs молчит, у нас — предупреждение класса 2.
    pub mismatch: bool,
    /// Матрицы ширины `/W` у CIDFontType0 (только CFF).
    pub widths: Option<Arc<cff::CidMatrices>>,
    /// Данные мастеров Multiple Master (бриф S1-34, Р4): у CFF — оператор Top DICT
    /// (12, 24) MultipleMaster, у Type 1 — `/Blend` или `/WeightVector` в открытой части.
    /// BaseFontName (12, 22) и BaseFontBlend (12, 23) — признаки экземпляра, не мастеров.
    pub masters: bool,
}

/// Мастера Multiple Master в программе (Р4): ISO 32000-1 §9.6.2.3 требует у встроенного
/// MMType1 «an ordinary Type 1 font program, not a multiple master font program».
fn cff_masters(data: &[u8]) -> bool {
    cff::parse(data).is_ok_and(|p| p.entries.iter().any(|e| e.op == 1224))
}

fn type1_masters(data: &[u8]) -> bool {
    let Some(clear) = type1::split(data)
        .ok()
        .and_then(|(eexec, _)| data.get(..eexec))
    else {
        return false;
    };
    type1::find_key(clear, b"/Blend", 0).is_some()
        || type1::find_key(clear, b"/WeightVector", 0).is_some()
}

/// Тип по байтам, затем по ключу; границы; единичная FontMatrix у Type 1 и CFF.
pub(crate) fn prepare(data: &[u8], key: Key) -> Result<Prepared, Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    let keyed = by_key(key);
    let sniffed = sniff(data);
    let kind = sniffed.unwrap_or(keyed);
    let mismatch = sniffed.is_some_and(|s| s != keyed)
        && !(s_is_sfnt(sniffed) && matches!(key, Key::FontFile3OpenType));
    let truetype = |data: &[u8]| -> Result<Prepared, Fault> {
        sfnt::check_truetype(data)?;
        Ok(Prepared {
            bytes: Arc::from(data),
            format: Format::TrueType,
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            cid: false,
            mismatch,
            widths: None,
            masters: false,
        })
    };
    let cff = |data: &[u8]| -> Result<Prepared, Fault> {
        let n = cff::normalize(data)?;
        Ok(Prepared {
            bytes: Arc::from(n.bytes),
            format: Format::Cff,
            matrix: n.matrix,
            cid: n.cid,
            mismatch,
            widths: n.widths.map(Arc::new),
            masters: cff_masters(data),
        })
    };
    match kind {
        Sniffed::TrueType => truetype(data),
        Sniffed::OpenTypeCff => {
            if sfnt::has_glyf(data)? {
                truetype(data)
            } else {
                cff(&sfnt::extract_cff(data)?)
            }
        }
        Sniffed::Cff => cff(data),
        Sniffed::Type1 => {
            let n = type1::normalize(data)?;
            Ok(Prepared {
                bytes: Arc::from(n.bytes),
                format: Format::Type1,
                matrix: n.matrix,
                cid: false,
                mismatch,
                widths: None,
                masters: type1_masters(data),
            })
        }
    }
}

/// OpenType под `FontFile3/OpenType` с TrueType-заголовком — не расхождение.
fn s_is_sfnt(s: Option<Sniffed>) -> bool {
    matches!(s, Some(Sniffed::TrueType | Sniffed::OpenTypeCff))
}
