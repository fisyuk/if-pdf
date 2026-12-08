//! PDF names and text strings as strings (brief S1-9, R10).

/// A name: UTF-8 if the bytes are valid UTF-8; otherwise every byte ≥ 0x80 is lower-case `#xx`. `#`
/// itself is always `#23`: the spelling is reversible, `/A#23C4` (bytes `A#C4`) and `/A#C4` (bytes
/// `A`, `0xC4`) differ.
pub fn name(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.replace('#', "#23"),
        Err(_) => {
            let mut out = String::with_capacity(bytes.len());
            for &byte in bytes {
                match byte {
                    b'#' => out.push_str("#23"),
                    0x80.. => out.push_str(&format!("#{byte:02x}")),
                    _ => out.push(char::from(byte)),
                }
            }
            out
        }
    }
}

/// The inverse of [`name`] (brief S1-43, R1): `#xx` (two hexadecimal digits, any case) is a byte,
/// including `#23` as `#`; other characters are their UTF-8 bytes. A `#` without two digits is an
/// error with a place.
pub fn name_bytes(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte != b'#' {
            out.push(byte);
            at += 1;
            continue;
        }
        let digit = |offset: usize| {
            bytes
                .get(at + offset)
                .and_then(|&b| char::from(b).to_digit(16))
        };
        match (digit(1), digit(2)) {
            (Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                return Err(format!(
                    "in the name '{text}' there are no two hexadecimal digits after # at {at}"
                ));
            }
        }
    }
    Ok(out)
}

/// Invalid and undefined.
const REPLACEMENT: char = '\u{FFFD}';

/// A text string (ISO 32000-1 §7.9.2.2; ISO 32000-2 §7.9.2.2): `FE FF` is UTF-16BE with the
/// language marks `U+001B … U+001B` cut out; `EF BB BF` is UTF-8; otherwise PDFDocEncoding (Table
/// D.2). Invalid and undefined are U+FFFD.
pub fn text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes.iter().map(|&byte| doc_encoding(byte)).collect()
}

/// UTF-16BE: byte pairs, surrogates; language tags `ESC … ESC` are cut out; an odd last byte —
/// U+FFFD.
fn utf16(bytes: &[u8]) -> String {
    let (pairs, rest) = bytes.as_chunks::<2>();
    // Language tag (§7.9.2.2): U+001B, language code (and country), U+001B.
    let mut kept = Vec::with_capacity(pairs.len());
    let mut escape = false;
    for pair in pairs {
        let unit = u16::from_be_bytes(*pair);
        if unit == 0x001B {
            escape = !escape;
            continue;
        }
        if !escape {
            kept.push(unit);
        }
    }
    let mut out: String = char::decode_utf16(kept)
        .map(|unit| unit.unwrap_or(REPLACEMENT))
        .collect();
    if !rest.is_empty() {
        out.push(REPLACEMENT);
    }
    out
}

/// PDFDocEncoding, ISO 32000-1 Annex D, Table D.2: 0x18–0x1F and 0x80–0xA0 — own characters,
/// 0xA1–0xFF — Latin-1; undefined are 0x00–0x08, 0x0B, 0x0C, 0x0E–0x17, 0x7F, 0x9F, 0xAD.
fn doc_encoding(byte: u8) -> char {
    match byte {
        0x09 | 0x0A | 0x0D | 0x20..=0x7E => char::from(byte),
        0x18 => '\u{02D8}',
        0x19 => '\u{02C7}',
        0x1A => '\u{02C6}',
        0x1B => '\u{02D9}',
        0x1C => '\u{02DD}',
        0x1D => '\u{02DB}',
        0x1E => '\u{02DA}',
        0x1F => '\u{02DC}',
        0x80 => '\u{2022}',
        0x81 => '\u{2020}',
        0x82 => '\u{2021}',
        0x83 => '\u{2026}',
        0x84 => '\u{2014}',
        0x85 => '\u{2013}',
        0x86 => '\u{0192}',
        0x87 => '\u{2044}',
        0x88 => '\u{2039}',
        0x89 => '\u{203A}',
        0x8A => '\u{2212}',
        0x8B => '\u{2030}',
        0x8C => '\u{201E}',
        0x8D => '\u{201C}',
        0x8E => '\u{201D}',
        0x8F => '\u{2018}',
        0x90 => '\u{2019}',
        0x91 => '\u{201A}',
        0x92 => '\u{2122}',
        0x93 => '\u{FB01}',
        0x94 => '\u{FB02}',
        0x95 => '\u{0141}',
        0x96 => '\u{0152}',
        0x97 => '\u{0160}',
        0x98 => '\u{0178}',
        0x99 => '\u{017D}',
        0x9A => '\u{0131}',
        0x9B => '\u{0142}',
        0x9C => '\u{0153}',
        0x9D => '\u{0161}',
        0x9E => '\u{017E}',
        0xA0 => '\u{20AC}',
        0xAD => REPLACEMENT,
        0xA1..=0xFF => char::from(byte),
        _ => REPLACEMENT,
    }
}

/// Bytes as a lower-case hex string.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Subset tag (§9.6.4): six upper-case Latin letters and `+` at the start of the name.
pub fn subset(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 7
        && bytes.get(6) == Some(&b'+')
        && bytes.iter().take(6).all(u8::is_ascii_uppercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_reversible() {
        assert_eq!(name(b"A#C4"), "A#23C4");
        assert_eq!(name(b"A\xC4"), "A#c4");
        assert_eq!(name(b"\xFF"), "#ff");
        assert_eq!(name("Ä".as_bytes()), "Ä");
    }

    #[test]
    fn text_strings() {
        assert_eq!(
            text(b"\xFE\xFF\x00A\x00\x1Bru\x00\x1B\x04\x10"),
            "A\u{0410}"
        );
        assert_eq!(text(b"\xEF\xBB\xBFA\xC3\x84"), "AÄ");
        assert_eq!(
            text(b"\xA0\x18\x80\x9E"),
            "\u{20AC}\u{02D8}\u{2022}\u{017E}"
        );
        for undefined in [0x01u8, 0x7F, 0x9F, 0xAD] {
            assert_eq!(text(&[undefined]), "\u{FFFD}");
        }
        assert_eq!(text(b"\xFE\xFF\x00"), "\u{FFFD}");
    }

    #[test]
    fn subset_tag() {
        assert!(subset("ABCDEF+Name"));
        assert!(!subset("ABCDE+Name"));
        assert!(!subset("ABCDEf+Name"));
        assert!(!subset("ABCDEF+"));
    }
}
