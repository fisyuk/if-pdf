//! Правка словарей (бриф S1-58, П1, шаг 4; Т1, Т3, Т5–Т7): шрифт, дескриптор (на месте,
//! копия или новый по формулам S1-27), `ToUnicode`.

use std::collections::BTreeMap;

use ifpdf_model::{Dict, Name, Object, Real};

use super::sfnt::Facts;

fn name(text: &[u8]) -> Object {
    Object::Name(Name::new(text.to_vec()))
}

/// Число: целое — `Int`, иначе вещественное кратчайшей записью (`Real::new`, Т3).
pub(crate) fn number(v: f64) -> Object {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        Object::Int(v as i64)
    } else {
        Real::new(v).map_or(Object::Int(v.round() as i64), Object::Real)
    }
}

/// Словарь шрифта после встраивания (без `/FontDescriptor` и `/ToUnicode` — их ставит
/// запись): `TrueType`, `BaseFont`, без `/Encoding`, `/Widths` по Т3.
pub(crate) fn font(source: &Dict, base: &[u8], widths: Option<&[f64; 256]>) -> Dict {
    let mut d = source.clone();
    d.insert(Name::new(b"Subtype".to_vec()), name(b"TrueType"));
    d.insert(Name::new(b"BaseFont".to_vec()), name(base));
    d.remove(b"Encoding");
    if let Some(widths) = widths {
        d.insert(Name::new(b"FirstChar".to_vec()), Object::Int(0));
        d.insert(Name::new(b"LastChar".to_vec()), Object::Int(255));
        d.insert(
            Name::new(b"Widths".to_vec()),
            Object::Array(widths.iter().map(|w| number(*w)).collect()),
        );
    }
    d
}

/// Флаги дескриптора: Symbolic есть, Nonsymbolic нет, прочие биты как были (Т1).
pub(crate) fn flags(old: i64) -> i64 {
    (old | 4) & !32
}

/// Дескриптор: правка `source` (на месте или копия) или новый (`source` — `None`). `flags` —
/// прежние `/Flags` (значение по ссылке, целая часть дроби); нет — по имени файла подстановки
/// (Т7). `FontFile` и `FontFile3` снимаются, `FontFile2` ставит запись.
pub(crate) fn descriptor(
    source: Option<&Dict>,
    flags_in: Option<i64>,
    base: &[u8],
    facts: &Facts,
    file: &str,
) -> Dict {
    let scale = 1000.0 / f64::from(facts.upem);
    let mut d = source.cloned().unwrap_or_default();
    let put_missing = |d: &mut Dict, key: &[u8], value: Object| {
        if !d.contains_key(key) {
            d.insert(Name::new(key.to_vec()), value);
        }
    };
    put_missing(&mut d, b"Type", name(b"FontDescriptor"));
    // Программа — только `FontFile2` (ISO 32000-2 §9.8.1: не больше одного из трёх ключей).
    d.remove(b"FontFile");
    d.remove(b"FontFile3");
    let base_flags = flags_in.unwrap_or_else(|| {
        let mut f = 0;
        if file.contains("Mono") || facts.fixed {
            f |= 1;
        }
        if file.contains("Serif") {
            f |= 2;
        }
        if file.contains("Italic") || facts.italic != 0.0 {
            f |= 64;
        }
        f
    });
    d.insert(Name::new(b"Flags".to_vec()), Object::Int(flags(base_flags)));
    d.insert(Name::new(b"FontName".to_vec()), name(base));
    let bbox: Vec<Object> = facts
        .bbox
        .iter()
        .map(|v| number((f64::from(*v) * scale).round()))
        .collect();
    put_missing(&mut d, b"FontBBox", Object::Array(bbox));
    put_missing(&mut d, b"ItalicAngle", number(facts.italic));
    let ascent = f64::from(facts.ascent) * scale;
    put_missing(&mut d, b"Ascent", number(ascent.round()));
    put_missing(
        &mut d,
        b"Descent",
        number((f64::from(facts.descent) * scale).round()),
    );
    let cap = facts.cap.map_or(ascent, |c| f64::from(c) * scale);
    put_missing(&mut d, b"CapHeight", number(cap.round()));
    let stem = facts
        .weight
        .map_or(80.0, |w| 10.0 + 0.244 * (f64::from(w) - 50.0));
    put_missing(&mut d, b"StemV", number(stem.round()));
    d
}

/// CMap `ToUnicode` однобайтовых кодов (§9.10.3): код → UTF-16BE.
pub(crate) fn to_unicode(map: &BTreeMap<u8, u32>) -> Vec<u8> {
    let wide: BTreeMap<u64, u32> = map.iter().map(|(c, u)| (u64::from(*c), *u)).collect();
    to_unicode_n(1, &[], &wide)
}

/// CMap `ToUnicode` кодов длины `len` байт (§9.10.3; у CID — коды строки до CMap шрифта):
/// пространства кодов — `spaces` (пусто — все коды этой длины), код → UTF-16BE; коды вне
/// пространств не пишутся.
pub(crate) fn to_unicode_n(len: u8, spaces: &[(u64, u64)], map: &BTreeMap<u64, u32>) -> Vec<u8> {
    let width = 2 * usize::from(len);
    let full = [(0, u64::MAX >> (64 - 8 * u32::from(len.clamp(1, 8))))];
    let spaces = if spaces.is_empty() { &full[..] } else { spaces };
    let mut out = format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         {} begincodespacerange\n",
        spaces.len()
    );
    for (lo, hi) in spaces {
        out.push_str(&format!("<{lo:0width$X}> <{hi:0width$X}>\n"));
    }
    out.push_str("endcodespacerange\n");
    let entries: Vec<(&u64, char)> = map
        .iter()
        .filter(|(c, _)| spaces.iter().any(|(lo, hi)| (lo..=hi).contains(c)))
        .filter_map(|(c, u)| Some((c, char::from_u32(*u)?)))
        .collect();
    for block in entries.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", block.len()));
        for (code, ch) in block {
            let mut units = [0u16; 2];
            let hex: String = ch
                .encode_utf16(&mut units)
                .iter()
                .map(|u| format!("{u:04X}"))
                .collect();
            out.push_str(&format!("<{code:0width$X}> <{hex}>\n"));
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out.into_bytes()
}

/// Type0 после встраивания (Т13): `BaseFont` — тот же, что у потомка (§9.7.6); `/Encoding`
/// (CMap) — как был; `DescendantFonts` и `ToUnicode` ставит запись.
pub(crate) fn type0(source: &Dict, base: &[u8]) -> Dict {
    let mut d = source.clone();
    d.insert(Name::new(b"BaseFont".to_vec()), name(base));
    d
}

/// CIDFont после встраивания (Т13): `CIDFontType2`, `BaseFont`; `/W`, `/DW`, `/W2`, `/DW2`,
/// `CIDSystemInfo` — как были; `FontDescriptor` и `CIDToGIDMap` ставит запись.
pub(crate) fn cid_font(source: &Dict, base: &[u8]) -> Dict {
    let mut d = source.clone();
    d.insert(Name::new(b"Subtype".to_vec()), name(b"CIDFontType2"));
    d.insert(Name::new(b"BaseFont".to_vec()), name(base));
    d.remove(b"CIDToGIDMap");
    d
}

/// Наибольший CID, который пишется (`CIDToGIDMap` — 2 байта на CID, GID 16 бит, §9.7.4,
/// табл. 115; ISO 32000-2, прил. C.2: прежде рекомендованный предел значения CID — 65 535).
/// CID выше — шрифт не встраивается (`cid::glyphs`), так что потоки ниже не больше 128 КиБ.
pub(crate) const CID_MAX: u32 = 0xFFFF;

/// Наибольший CID карты; выше [`CID_MAX`] не бывает (`cid::glyphs`), но и тогда — не больше.
fn last_cid(map: &BTreeMap<u32, u16>) -> usize {
    map.keys()
        .next_back()
        .map_or(0, |c| (*c).min(CID_MAX) as usize)
}

/// Байт потоков `CIDToGIDMap` и `CIDSet` карты с наибольшим CID `last` — в счёт
/// `Limits::bytes`; `None` — переполнение.
pub(crate) fn cid_bytes(last: u32) -> Option<u64> {
    let n = u64::from(last).checked_add(1)?;
    n.checked_mul(2)?.checked_add(n.div_ceil(8))
}

/// Поток `CIDToGIDMap` (§9.7.4, табл. 115): 2 байта на CID 0…наибольший, глиф big-endian;
/// CID вне карты — 0.
pub(crate) fn gid_map(map: &BTreeMap<u32, u16>) -> Vec<u8> {
    let last = last_cid(map);
    let mut out = vec![0u8; 2 * (last + 1)];
    for (cid, gid) in map {
        let at = 2 * (*cid as usize);
        if let Some(pair) = out.get_mut(at..at + 2) {
            pair.copy_from_slice(&gid.to_be_bytes());
        }
    }
    out
}

/// Поток `CIDSet` (§9.8.2, табл. 122; старший бит первого байта — CID 0): все CID 0…N, N —
/// наибольший CID `CIDToGIDMap`. ISO 19005-2 §6.2.11.4.2: `CIDSet` перечисляет все CID,
/// присутствующие в программе; через `CIDToGIDMap` каждый CID 0…N ведёт на глиф
/// (неиспользованные — на GID 0). Замер veraPDF 1.30.4 — `measurements.md`, «Посадка 2,
/// `CIDSet` и veraPDF» (постановление координатора 2026-12-05, п. 2).
pub(crate) fn cid_set(map: &BTreeMap<u32, u16>) -> Vec<u8> {
    let last = last_cid(map);
    let mut out = vec![0xFFu8; last / 8 + 1];
    if let Some(byte) = out.last_mut() {
        *byte = 0xFF << (7 - last % 8);
    }
    out
}
