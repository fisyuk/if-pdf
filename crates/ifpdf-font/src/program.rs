//! The font program type and the preparation for FreeType (brief S1-18, R5; research/25 §12.1,
//! §4.4, §16).

use std::sync::Arc;

use crate::bytes::slice;
use crate::{cff, sfnt, type1};

/// Refusal to parse a program: broken (bounds), 'R8+' or 'gs draws, we do not'.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Broken(&'static str),
    Later(&'static str),
    /// gs draws, we do not.
    GsOnly(&'static str),
}

/// The default FontMatrix of CFF and Type 1.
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

/// The type by the first bytes (§12.1).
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

/// A program for FreeType: bytes, format, the source FontMatrix.
#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    pub bytes: Arc<[u8]>,
    pub format: Format,
    pub matrix: [f64; 6],
    pub cid: bool,
    /// The type by bytes does not match the key: gs is silent, we give a class 2 warning.
    pub mismatch: bool,
    /// The `/W` width matrices of CIDFontType0 (CFF only).
    pub widths: Option<Arc<cff::CidMatrices>>,
    /// Multiple Master data (brief S1-34, R4): for CFF — the Top DICT operator (12, 24)
    /// MultipleMaster, for Type 1 — `/Blend` or `/WeightVector` in the clear-text part.
    /// BaseFontName (12, 22) and BaseFontBlend (12, 23) are signs of an instance, not of masters.
    pub masters: bool,
}

/// Multiple Master masters in a program (R4): ISO 32000-1 §9.6.2.3 requires of an embedded MMType1
/// 'an ordinary Type 1 font program, not a multiple master font program'.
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

/// The type by bytes, then by key; bounds; an identity FontMatrix for Type 1 and CFF.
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

/// OpenType under `FontFile3/OpenType` with a TrueType header is not a mismatch.
fn s_is_sfnt(s: Option<Sniffed>) -> bool {
    matches!(s, Some(Sniffed::TrueType | Sniffed::OpenTypeCff))
}
