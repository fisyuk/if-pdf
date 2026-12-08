//! PDF values for writing: numbers by rule R3, names, dictionaries in the given order.
use ifpdf_cos::{Dict, Name, Object, Real};

use crate::error::{Error, finite};

/// A number by rule R3: an integer value in the `i32` range — `Int` (no point, `-0.0` — `0`),
/// otherwise `Real::new`. The same token as `write::content::number`.
pub(crate) fn num(value: f64) -> Result<Object, Error> {
    finite(value, "number")?;
    if value.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value) {
        return Ok(Object::Int(value as i64));
    }
    Ok(Object::Real(Real::new(value)?))
}

pub(crate) fn nums(values: &[f64]) -> Result<Object, Error> {
    Ok(Object::Array(
        values
            .iter()
            .map(|value| num(*value))
            .collect::<Result<_, _>>()?,
    ))
}

pub(crate) fn name(value: impl Into<Vec<u8>>) -> Object {
    Object::Name(Name::new(value))
}

/// A dictionary from pairs in the given order; the keys are own, without repeats.
pub(crate) fn dict(pairs: Vec<(&str, Object)>) -> Result<Dict, Error> {
    Ok(Dict::from_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (Name::new(key), value))
            .collect(),
    )?)
}

/// A number from a PDF value: an integer or a real.
pub(crate) fn number_of(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// An array of numbers from a PDF value.
pub(crate) fn numbers_of(object: &Object) -> Option<Vec<f64>> {
    match object {
        Object::Array(items) => items.iter().map(number_of).collect(),
        _ => None,
    }
}

/// A text string (§7.9.2.2): only printable ASCII — bytes as is (in it PDFDocEncoding coincides
/// with ASCII), otherwise UTF-16BE with the BOM `FE FF`; characters outside the BMP — as surrogate
/// pairs.
pub(crate) fn text(value: &str) -> Object {
    if value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return Object::Str(value.as_bytes().to_vec());
    }
    let mut bytes = vec![0xfe, 0xff];
    for unit in value.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    Object::Str(bytes)
}

/// PDFDocEncoding 0x18–0x1F and 0x80–0xA0 (ISO 32000-1, Annex D, Table D.2); 0x7F, 0x9F, 0xAD are
/// not defined; other bytes — as Latin-1.
const PDF_DOC: [(u8, char); 40] = [
    (0x18, '\u{02D8}'),
    (0x19, '\u{02C7}'),
    (0x1A, '\u{02C6}'),
    (0x1B, '\u{02D9}'),
    (0x1C, '\u{02DD}'),
    (0x1D, '\u{02DB}'),
    (0x1E, '\u{02DA}'),
    (0x1F, '\u{02DC}'),
    (0x80, '\u{2022}'),
    (0x81, '\u{2020}'),
    (0x82, '\u{2021}'),
    (0x83, '\u{2026}'),
    (0x84, '\u{2014}'),
    (0x85, '\u{2013}'),
    (0x86, '\u{0192}'),
    (0x87, '\u{2044}'),
    (0x88, '\u{2039}'),
    (0x89, '\u{203A}'),
    (0x8A, '\u{2212}'),
    (0x8B, '\u{2030}'),
    (0x8C, '\u{201E}'),
    (0x8D, '\u{201C}'),
    (0x8E, '\u{201D}'),
    (0x8F, '\u{2018}'),
    (0x90, '\u{2019}'),
    (0x91, '\u{201A}'),
    (0x92, '\u{2122}'),
    (0x93, '\u{FB01}'),
    (0x94, '\u{FB02}'),
    (0x95, '\u{0141}'),
    (0x96, '\u{0152}'),
    (0x97, '\u{0160}'),
    (0x98, '\u{0178}'),
    (0x99, '\u{017D}'),
    (0x9A, '\u{0131}'),
    (0x9B, '\u{0142}'),
    (0x9C, '\u{0153}'),
    (0x9D, '\u{0161}'),
    (0x9E, '\u{017E}'),
    (0xA0, '\u{20AC}'),
];

/// A text string (§7.9.2.2): UTF-16BE with the BOM `FE FF` or PDFDocEncoding; a byte with no
/// character — U+FFFD.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    if let Some(body) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let units: Vec<u16> = body
            .chunks(2)
            .map(|pair| match pair {
                [high, low] => u16::from_be_bytes([*high, *low]),
                _ => 0xfffd,
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    bytes
        .iter()
        .map(|byte| match *byte {
            0x7f | 0x9f | 0xad => '\u{FFFD}',
            byte => PDF_DOC
                .iter()
                .find(|(code, _)| *code == byte)
                .map_or(char::from(byte), |(_, ch)| *ch),
        })
        .collect()
}
