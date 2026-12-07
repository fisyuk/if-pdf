//! Шрифты подстановки невстроенных Symbol и ZapfDingbats (бриф S1-74, шаг 2, A2):
//! `fonts/symbol/*.pfa` через FreeType против таблиц D.5/D.6 движка и Core 14 AFM рядом.
//! Без `build.py`: встроенная кодировка (таблица и коды AFM вне её, S1-74 П3, Р1), ширина,
//! непустой контур, уведомления лицензии.
use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_freetype::{Face, Format, LoadFlags};

const SYMBOL_PFA: &[u8] = include_bytes!("../fonts/symbol/PDFESymbol-Regular.pfa");
const DINGBATS_PFA: &[u8] = include_bytes!("../fonts/symbol/PDFEDingbats-Regular.pfa");
const SYMBOL_AFM: &str = include_str!("../fonts/symbol/Symbol.afm");
const DINGBATS_AFM: &str = include_str!("../fonts/symbol/ZapfDingbats.afm");
const LICENSE: &str = include_str!("../fonts/symbol/LICENSE");
const ENCODINGS: &str = include_str!("../src/encodings.rs");

/// Таблица `const <name>: [&str; 256]` из `src/encodings.rs` (D.5, D.6).
fn table(name: &str) -> Vec<&'static str> {
    let head = format!("const {name}: [&str; 256] = [");
    let start = ENCODINGS.find(&head).expect("таблица") + head.len();
    let body = &ENCODINGS[start..start + ENCODINGS[start..].find("];").expect("конец")];
    let t: Vec<&str> = body.split('"').skip(1).step_by(2).collect();
    assert_eq!(t.len(), 256, "{name}");
    t
}

/// Имя → WX из AFM (строки `C … ; WX … ; N … ;`).
fn widths(afm: &str) -> HashMap<&str, i64> {
    let mut m = HashMap::new();
    for line in afm.lines().filter(|l| l.starts_with("C ")) {
        let field = |key: &str| {
            line.split(';')
                .map(str::trim)
                .find_map(|f| f.strip_prefix(key))
                .map(str::trim)
                .expect(key)
        };
        m.insert(field("N "), field("WX ").parse().unwrap());
    }
    m
}

/// Код → имя из AFM, строки с `C` ≥ 0 по порядку кодов.
fn codes(afm: &str) -> Vec<(usize, &str)> {
    let mut v: Vec<(usize, &str)> = afm
        .lines()
        .filter(|l| l.starts_with("C "))
        .filter_map(|line| {
            let field = |key: &str| {
                line.split(';')
                    .map(str::trim)
                    .find_map(|f| f.strip_prefix(key))
                    .map(str::trim)
                    .expect(key)
            };
            let code: i64 = field("C ").parse().unwrap();
            Some((usize::try_from(code).ok()?, field("N ")))
        })
        .collect();
    v.sort_unstable();
    v
}

/// Добавки AFM к D.6 — коды 128–141 метрик Core 14 (решение 2026-12-06; S1-74 П3, Р1,
/// `measurements.md` §3.0).
const DINGBATS_EXTRA: [(usize, &str); 14] = [
    (0x80, "a89"),
    (0x81, "a90"),
    (0x82, "a93"),
    (0x83, "a94"),
    (0x84, "a91"),
    (0x85, "a92"),
    (0x86, "a205"),
    (0x87, "a85"),
    (0x88, "a206"),
    (0x89, "a86"),
    (0x8A, "a87"),
    (0x8B, "a88"),
    (0x8C, "a95"),
    (0x8D, "a96"),
];

/// Открытая часть PFA — до `currentfile eexec`.
fn clear_part(pfa: &[u8]) -> &str {
    let text = std::str::from_utf8(pfa).expect("PFA — ASCII");
    &text[..text.find("currentfile eexec").expect("eexec")]
}

/// Встроенная кодировка программы — таблица `table_name` и коды AFM, которых в таблице нет;
/// эти добавки равны `extra`, всего кодов — `count`.
fn check(pfa: &[u8], afm: &str, table_name: &str, extra: &[(usize, &str)], count: usize) {
    let mut names: Vec<&str> = table(table_name);
    let added: Vec<(usize, &str)> = codes(afm)
        .into_iter()
        .filter(|&(code, _)| names[code].is_empty())
        .collect();
    assert_eq!(added, extra, "{table_name}: добавки AFM к таблице");
    for &(code, name) in &added {
        names[code] = name;
    }
    assert_eq!(names.iter().filter(|n| !n.is_empty()).count(), count);
    let wx = widths(afm);
    let library = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face = Face::new(&library, Arc::from(pfa)).unwrap();
    assert_eq!(face.format(), Format::Type1);
    assert_eq!(face.units_per_em(), 1000);
    // Встроенная кодировка Type 1 — cmap `FT_ENCODING_ADOBE_CUSTOM` ('ADBC', платформа 7).
    let custom = face
        .charmaps()
        .iter()
        .position(|c| c.encoding == u32::from_be_bytes(*b"ADBC"))
        .expect("встроенная кодировка");
    face.select_charmap(custom).unwrap();
    for (code, &name) in names.iter().enumerate() {
        let gid = face.char_index(code as u32).unwrap();
        if name.is_empty() {
            assert_eq!(gid, 0, "{table_name} {code:#04x}: код вне таблицы");
            continue;
        }
        assert_ne!(gid, 0, "{table_name} {code:#04x} {name}");
        assert_eq!(
            face.glyph_name(gid).unwrap().as_deref(),
            Some(name),
            "{code:#04x}"
        );
        let loaded = face.load(gid, LoadFlags::NO_SCALE).unwrap();
        assert_eq!(
            loaded.metrics.hori_advance, wx[name],
            "{name}: ширина ≠ WX AFM"
        );
        // Пустой — только `space` (пустых глифов Р4 нет: U+2502, U+2500 и U+2768–U+2775
        // в DejaVu Sans есть).
        assert_eq!(loaded.contours == 0, name == "space", "{name}: контур");
    }
    let clear = clear_part(pfa);
    for key in ["/Copyright (", "/Notice ("] {
        assert!(clear.lines().any(|l| l.starts_with(key)), "{key}");
    }
    let copyright = clear.lines().find(|l| l.starts_with("/Copyright")).unwrap();
    assert!(copyright.contains("Bitstream, Inc.") && copyright.contains("Tavmjong Bah"));
    // Полный LICENSE — комментариями `%` подряд (типографские кавычки — ASCII).
    let lic = LICENSE.replace(['\u{201c}', '\u{201d}'], "\"");
    let commented: String = lic
        .trim_end_matches('\n')
        .split('\n')
        .map(|l| format!("% {l}").trim_end().to_string() + "\n")
        .collect();
    assert!(clear.contains(&commented), "текст LICENSE в шапке");
}

#[test]
fn symbol_substitute_matches_d5_and_afm() {
    check(SYMBOL_PFA, SYMBOL_AFM, "SYMBOL", &[], 189);
}

#[test]
fn dingbats_substitute_matches_d6_and_afm() {
    check(
        DINGBATS_PFA,
        DINGBATS_AFM,
        "ZAPF_DINGBATS",
        &DINGBATS_EXTRA,
        202,
    );
}

/// ©®™ обоих видов (PUA-имена Symbol, `pua.tsv`) закодированы и непусты.
#[test]
fn symbol_sans_serif_marks_are_drawn() {
    let names = table("SYMBOL");
    let library = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face = Face::new(&library, Arc::from(SYMBOL_PFA)).unwrap();
    for name in [
        "copyrightsans",
        "copyrightserif",
        "registersans",
        "registerserif",
        "trademarksans",
        "trademarkserif",
    ] {
        assert!(names.contains(&name), "{name} в D.5");
        let gid = face.name_index(name).unwrap();
        assert_ne!(gid, 0, "{name}");
        assert!(
            face.load(gid, LoadFlags::NO_SCALE).unwrap().contours > 0,
            "{name}"
        );
    }
}

/// A1 в тестах: каждая строка `fonts/symbol/SHA256SUMS` («сумма  имя») — сумма файла рядом,
/// и байты программ, которые движок берёт из `fontmap::SYMBOLIC_FILES`, есть в списке.
#[test]
fn symbol_files_match_sums() {
    use sha2::{Digest, Sha256};
    let hex = |b: &[u8]| -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/symbol");
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let mut n = 0;
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (sum, name) = line.split_once(char::is_whitespace).expect("строка суммы");
        let name = name.trim().trim_start_matches('*');
        assert_eq!(
            hex(&std::fs::read(dir.join(name)).expect(name)),
            sum,
            "{name}"
        );
        n += 1;
    }
    assert_eq!(n, 6);
    for (name, bytes) in ifpdf_font::fontmap::SYMBOLIC_FILES {
        assert!(sums.contains(&format!("{}  {name}", hex(bytes))), "{name}");
    }
}
