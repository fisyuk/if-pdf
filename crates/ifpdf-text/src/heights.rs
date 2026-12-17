//! The heights of letters, measured or declared (ISO 32000-2, 9.8, Table 120).
use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::{Font, FontKind};
use ifpdf_font::{Fonts, Refusal};
use ifpdf_model::{Document, Object, Value};

use crate::shape::extent;
use crate::walk::{Used, resolve};
use crate::{Error, HeightFrom, limit_error};

/// Letters with a flat top, in the order they are asked; the round, accented, dotted and pointed
/// ones are out.
const LOWER: [char; 15] = [
    'x', '\u{445}', 'z', 'v', 'w', '\u{438}', '\u{43d}', '\u{43f}', '\u{442}', '\u{448}',
    '\u{433}', '\u{446}', '\u{43c}', '\u{43a}', 'u',
];
const UPPER: [char; 20] = [
    'H', '\u{41d}', 'E', 'I', 'F', 'T', 'L', 'K', 'M', 'N', 'X', 'Z', '\u{41f}', '\u{418}',
    '\u{415}', '\u{422}', '\u{413}', '\u{41a}', '\u{41c}', '\u{428}',
];

/// The heights at size 1 of a lower case letter and of a capital.
pub(crate) type Heights = [Option<(f64, HeightFrom)>; 2];

/// Asked after the walk of the page: `Fonts::cid_code` for a letter the page does not show would
/// fix the glyph of its CID before the page's own code does.
pub(crate) fn heights(
    doc: &Document,
    fonts: &mut Fonts<'_, '_>,
    used: &Used,
) -> Result<Heights, Error> {
    let font = &used.font;
    if font.kind == FontKind::Type3 {
        return Ok([None, None]);
    }
    let mut found: Heights = [None, None];
    if used.readable {
        let codes = simple_codes(fonts, font)?;
        for (slot, letters) in found.iter_mut().zip([&LOWER[..], &UPPER[..]]) {
            for &letter in letters {
                if let Some(top) = measured(fonts, font, &codes, letter)? {
                    *slot = Some((top, HeightFrom::Outline(letter)));
                    break;
                }
            }
        }
    }
    // The descriptor speaks of the named font, not of the substitute in the boxes.
    if used.substitute.is_none() {
        let keys: [&[u8]; 2] = [b"XHeight", b"CapHeight"];
        for (slot, key) in found.iter_mut().zip(keys) {
            if slot.is_none() {
                *slot = declared(doc, font, key).map(|height| (height, HeightFrom::Descriptor));
            }
        }
    }
    Ok(found)
}

/// The first code of each letter a simple font has by the file's word.
fn simple_codes(fonts: &mut Fonts<'_, '_>, font: &Arc<Font>) -> Result<HashMap<char, u32>, Error> {
    let mut codes = HashMap::new();
    if font.kind == FontKind::Type0 {
        return Ok(codes);
    }
    let mut text = Vec::new();
    for code in 0..=255u32 {
        text.clear();
        match fonts.unicode_stated(font, code, (u64::from(code), 1), &mut text) {
            Ok(Some(_)) => {}
            Err(Refusal::Limit { what, limit }) => return Err(limit_error(what, limit)),
            Ok(None) | Err(_) => continue,
        }
        if let [letter] = text.as_slice() {
            codes.entry(*letter).or_insert(code);
        }
    }
    Ok(codes)
}

/// The top of the outline of `letter` over the baseline at size 1. `None`: the font has no such
/// letter. Glyph 0, the blank glyphs of the CJK substitute and an empty outline are not letters:
/// an encoding may name what the program lacks, and a subset that keeps its glyph numbers leaves
/// blank glyphs.
fn measured(
    fonts: &mut Fonts<'_, '_>,
    font: &Arc<Font>,
    codes: &HashMap<char, u32>,
    letter: char,
) -> Result<Option<f64>, Error> {
    match top(fonts, font, codes, letter) {
        Ok(top) => Ok(top.filter(|top| *top > 0.0)),
        Err(Refusal::Limit { what, limit }) => Err(limit_error(what, limit)),
        Err(_) => Ok(None),
    }
}

fn top(
    fonts: &mut Fonts<'_, '_>,
    font: &Arc<Font>,
    codes: &HashMap<char, u32>,
    letter: char,
) -> Result<Option<f64>, Refusal> {
    let code = if font.kind == FontKind::Type0 {
        let Some((raw, len)) = fonts.code_of(font, letter)? else {
            return Ok(None);
        };
        let bytes = raw.to_be_bytes();
        let string = bytes.len().checked_sub(len).and_then(|at| bytes.get(at..));
        let Some(cid) = string.and_then(|string| font.codes(string).next()) else {
            return Ok(None);
        };
        if fonts.cid_code(font, cid, raw, u8::try_from(len).unwrap_or(u8::MAX))? {
            return Ok(None);
        }
        cid
    } else {
        match codes.get(&letter) {
            Some(code) => *code,
            None => return Ok(None),
        }
    };
    if fonts.pick_glyph(font, code)?.gid == 0 {
        return Ok(None);
    }
    Ok(fonts
        .outline(font, code)?
        .and_then(|outline| extent(&outline.segments, outline.matrix))
        .map(|[_, _, _, top]| top))
}

/// A height of the font descriptor (Type 0: the descendant's) at size 1; 0 and below are absent.
fn declared(doc: &Document, font: &Font, key: &[u8]) -> Option<f64> {
    let get = |value: &Value, key: &[u8]| value.key(key).and_then(|value| resolve(doc, value));
    let descriptor = if font.kind == FontKind::Type0 {
        let descendants = get(&font.value, b"DescendantFonts")?;
        let descendant = resolve(doc, descendants.item(0)?)?;
        get(&descendant, b"FontDescriptor")?
    } else {
        get(&font.value, b"FontDescriptor")?
    };
    let height = match get(&descriptor, key)?.object()? {
        Object::Int(value) => *value as f64,
        Object::Real(value) => value.value(),
        _ => return None,
    };
    (height > 0.0).then_some(height / 1000.0)
}
