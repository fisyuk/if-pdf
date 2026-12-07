//! Adobe Glyph List (бриф S1-18, Р6): `fonts/agl/glyphlist.txt` коммита
//! `4036a9ca80a62f64f9de4f7321a9a045ad0ecfd6`. Берутся строки с одним кодом;
//! строки с несколькими пропускаются. Имя `uniXXXX` ровно из 7 символов —
//! юникод XXXX (research/25 §12.2, §12.3).

use std::collections::HashMap;
use std::sync::OnceLock;

/// Текст списка.
pub const GLYPHLIST: &str = include_str!("../fonts/agl/glyphlist.txt");

struct Tables {
    by_name: HashMap<&'static str, u32>,
    /// Юникод → имена списка с ним (порядок списка).
    by_code: HashMap<u32, Vec<&'static str>>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut by_name = HashMap::new();
        let mut by_code: HashMap<u32, Vec<&'static str>> = HashMap::new();
        for line in GLYPHLIST.lines() {
            if line.starts_with('#') {
                continue;
            }
            let Some((name, codes)) = line.split_once(';') else {
                continue;
            };
            let mut parts = codes.split_ascii_whitespace();
            let (Some(code), None) = (parts.next(), parts.next()) else {
                continue;
            };
            let Ok(code) = u32::from_str_radix(code, 16) else {
                continue;
            };
            by_name.insert(name, code);
            by_code.entry(code).or_default().push(name);
        }
        Tables { by_name, by_code }
    })
}

/// Юникод имени: строка AGL с одним кодом или `uniXXXX` ровно из 7 символов.
pub(crate) fn unicode(name: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(name).ok()?;
    if let Some(&code) = tables().by_name.get(text) {
        return Some(code);
    }
    uni(name)
}

/// Юникод имени вида `uniXXXX` ровно из 7 символов.
pub(crate) fn uni(name: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(name).ok()?;
    let hex = text.strip_prefix("uni").filter(|h| h.len() == 4)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Имена списка с юникодом `code` (строки с одним кодом).
pub(crate) fn names(code: u32) -> &'static [&'static str] {
    tables().by_code.get(&code).map_or(&[], Vec::as_slice)
}
