//! Type 1 (PFB, PFA, a `FontFile` stream): bounds before FreeType and an identity FontMatrix in the
//! clear-text part (brief S1-18, R5; research/25 §4.4).
//!
//! The `/FontMatrix` of the clear-text part (an array or a procedure) is replaced by `[1 0 0 1 0
//! 0]`; with no key, the line `/FontMatrix [1 0 0 1 0 0] readonly def` is inserted at the start of
//! the line with `eexec`. For PFB the first segment's length is adjusted. A `/FontMatrix` in the
//! encrypted part — `Later`. Broken: no `eexec`, a PFB segment past the end, an encrypted part
//! shorter than 4 bytes.

use crate::bytes::{byte, find, le32, rfind, slice};
use crate::program::{DEFAULT_MATRIX, Fault};

const IDENTITY: &[u8] = b"[1 0 0 1 0 0]";

/// The result of preparing a Type 1.
pub(crate) struct Normalized {
    pub bytes: Vec<u8>,
    pub matrix: [f64; 6],
}

/// PFB segments: (type, data). Type 3 is the end.
fn pfb_segments(data: &[u8]) -> Result<Vec<(u8, &[u8])>, Fault> {
    let bad = Fault::Broken("Type 1: PFB segment past the end of the program");
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        if byte(data, at) != Some(0x80) {
            return Err(Fault::Broken("Type 1: broken PFB segment header"));
        }
        let kind = byte(data, at + 1).ok_or(bad)?;
        if kind == 3 {
            break;
        }
        if !(1..=2).contains(&kind) {
            return Err(Fault::Broken("Type 1: broken PFB segment header"));
        }
        let len = le32(data, at + 2).ok_or(bad)?;
        let start = at + 6;
        let end = start.checked_add(len).ok_or(bad)?;
        out.push((kind, slice(data, start, end).ok_or(bad)?));
        at = end;
    }
    Ok(out)
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | 0)
}

/// The clear-text part and the encrypted one (after `eexec` and the white space).
pub(crate) fn split(data: &[u8]) -> Result<(usize, usize), Fault> {
    let eexec = find(data, b"eexec", 0).ok_or(Fault::Broken("Type 1: no eexec"))?;
    let mut start = eexec + 5;
    while byte(data, start).is_some_and(is_space) {
        start += 1;
    }
    Ok((eexec, start))
}

/// eexec decryption (r = 55665); the hexadecimal form is detected by the first 4 bytes, as in
/// FreeType's `src/type1/t1parse.c`.
fn decrypt(cipher: &[u8]) -> Vec<u8> {
    let hex = cipher.len() >= 4 && cipher.iter().take(4).all(u8::is_ascii_hexdigit);
    let bytes: Vec<u8> = if hex {
        let digits: Vec<u8> = cipher
            .iter()
            .filter_map(|&b| char::from(b).to_digit(16).map(|d| d as u8))
            .collect();
        let (pairs, _) = digits.as_chunks::<2>();
        pairs.iter().map(|&[hi, lo]| (hi << 4) | lo).collect()
    } else {
        cipher.to_vec()
    };
    let mut r: u16 = 55665;
    bytes
        .iter()
        .map(|&c| {
            let p = c ^ (r >> 8) as u8;
            r = (u16::from(c).wrapping_add(r))
                .wrapping_mul(52845)
                .wrapping_add(22719);
            p
        })
        .skip(4)
        .collect()
}

/// The key `/name` as a separate name (not followed by a name letter).
pub(crate) fn find_key(data: &[u8], key: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        let hit = find(data, key, at)?;
        let next = byte(data, hit + key.len());
        if next.is_none_or(|b| is_space(b) || b"[{(/<".contains(&b)) {
            return Some(hit);
        }
        at = hit + 1;
    }
}

/// The FontMatrix value after the key: the `[...]`/`{...}` range and the numbers.
fn matrix_value(data: &[u8], key_end: usize) -> Result<((usize, usize), [f64; 6]), Fault> {
    let bad = Fault::Broken("Type 1: broken FontMatrix");
    let mut start = key_end;
    while byte(data, start).is_some_and(is_space) {
        start += 1;
    }
    let close = match byte(data, start) {
        Some(b'[') => b']',
        Some(b'{') => b'}',
        _ => return Err(bad),
    };
    let end = find(data, &[close], start).ok_or(bad)? + 1;
    let body = slice(data, start + 1, end - 1).ok_or(bad)?;
    let text = std::str::from_utf8(body).map_err(|_| bad)?;
    let numbers: Vec<f64> = text
        .split_ascii_whitespace()
        .map(str::parse::<f64>)
        .collect::<Result<_, _>>()
        .map_err(|_| bad)?;
    let matrix = <[f64; 6]>::try_from(numbers).map_err(|_| bad)?;
    Ok(((start, end), matrix))
}

/// The clear-text part with an identity FontMatrix and the source matrix.
fn fix_clear(clear: &[u8], eexec: usize) -> Result<(Vec<u8>, [f64; 6]), Fault> {
    if let Some(at) = find_key(clear, b"/PaintType", 0) {
        let rest = slice(clear, at + 10, (at + 24).min(clear.len())).unwrap_or_default();
        let value = rest
            .split(|&b| is_space(b))
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        if value != b"0" {
            return Err(Fault::Later("PaintType ≠ 0"));
        }
    }
    match find_key(clear, b"/FontMatrix", 0) {
        Some(at) if at < eexec => {
            let ((start, end), matrix) = matrix_value(clear, at + 11)?;
            let mut out = Vec::with_capacity(clear.len() + 16);
            out.extend_from_slice(slice(clear, 0, start).unwrap_or_default());
            out.extend_from_slice(IDENTITY);
            out.extend_from_slice(clear.get(end..).unwrap_or_default());
            Ok((out, matrix))
        }
        _ => {
            let line = rfind(slice(clear, 0, eexec).unwrap_or_default(), b"\n")
                .or_else(|| rfind(slice(clear, 0, eexec).unwrap_or_default(), b"\r"))
                .map_or(0, |p| p + 1);
            let mut out = Vec::with_capacity(clear.len() + 48);
            out.extend_from_slice(slice(clear, 0, line).unwrap_or_default());
            out.extend_from_slice(b"/FontMatrix [1 0 0 1 0 0] readonly def\n");
            out.extend_from_slice(clear.get(line..).unwrap_or_default());
            Ok((out, DEFAULT_MATRIX))
        }
    }
}

/// A `/FontMatrix` in the encrypted part — `Later`.
fn check_private(cipher: &[u8]) -> Result<(), Fault> {
    if cipher.len() < 4 {
        return Err(Fault::Broken(
            "Type 1: encrypted part is shorter than 4 bytes",
        ));
    }
    if find_key(&decrypt(cipher), b"/FontMatrix", 0).is_some() {
        return Err(Fault::Later("FontMatrix in the encrypted part of Type 1"));
    }
    Ok(())
}

/// A Type 1 with an identity FontMatrix; bounds checked.
pub(crate) fn normalize(data: &[u8]) -> Result<Normalized, Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    if slice(data, 0, 2) == Some(&[0x80, 0x01]) {
        let segments = pfb_segments(data)?;
        let Some(&(1, clear)) = segments.first() else {
            return Err(Fault::Broken("Type 1: broken PFB segment header"));
        };
        let (eexec, _) = split(clear)?;
        let cipher: Vec<u8> = segments
            .iter()
            .skip(1)
            .take_while(|(kind, _)| *kind == 2)
            .flat_map(|(_, d)| d.iter().copied())
            .collect();
        check_private(&cipher)?;
        let (fixed, matrix) = fix_clear(clear, eexec)?;
        let len = u32::try_from(fixed.len()).map_err(|_| Fault::Broken("Type 1: segment"))?;
        let mut out = Vec::with_capacity(data.len() + 48);
        out.extend_from_slice(&[0x80, 0x01]);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&fixed);
        let rest = 6 + clear.len();
        out.extend_from_slice(data.get(rest..).unwrap_or_default());
        return Ok(Normalized { bytes: out, matrix });
    }
    let (eexec, start) = split(data)?;
    check_private(data.get(start..).unwrap_or_default())?;
    let (fixed, matrix) = fix_clear(slice(data, 0, start).unwrap_or_default(), eexec)?;
    let mut out = fixed;
    out.extend_from_slice(data.get(start..).unwrap_or_default());
    Ok(Normalized { bytes: out, matrix })
}

/// The program's own name (brief S1-129, D2): in the clear-text part (the first PFB segment, else
/// the bytes before `eexec`), the name literal after the first `/FontName` token, without its `/`,
/// up to PostScript white space or a delimiter `()<>[]{}/%`; `None` without a non-empty one.
pub(crate) fn font_name(data: &[u8]) -> Option<Vec<u8>> {
    let clear = if slice(data, 0, 2) == Some(&[0x80, 0x01]) {
        pfb_segments(data).ok()?.first()?.1
    } else {
        data.get(..split(data).ok()?.0)?
    };
    let key = b"/FontName";
    let rest = clear.get(find_key(clear, key, 0)? + key.len()..)?;
    let at = rest.iter().position(|&b| !is_space(b))?;
    let name = rest.get(at..)?.strip_prefix(b"/")?;
    let end = name
        .iter()
        .position(|&b| is_space(b) || b"()<>[]{}/%".contains(&b))
        .unwrap_or(name.len());
    name.get(..end)
        .filter(|n| !n.is_empty())
        .map(<[u8]>::to_vec)
}

/// The `/FontName` and `/FamilyName` of the clear-text part — for the Reserved Font Name test.
#[cfg(test)]
pub(crate) fn names(data: &[u8]) -> Vec<Vec<u8>> {
    let clear = if slice(data, 0, 2) == Some(&[0x80, 0x01]) {
        pfb_segments(data)
            .ok()
            .and_then(|s| s.first().map(|(_, d)| d.to_vec()))
            .unwrap_or_default()
    } else {
        data.to_vec()
    };
    let mut out = Vec::new();
    for key in [&b"/FontName"[..], b"/FamilyName", b"/FullName"] {
        if let Some(at) = find_key(&clear, key, 0) {
            let rest = clear.get(at + key.len()..).unwrap_or_default();
            let end = find(rest, b"def", 0).unwrap_or(rest.len()).min(rest.len());
            out.push(rest.get(..end).unwrap_or_default().trim_ascii().to_vec());
        }
    }
    out
}
