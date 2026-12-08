//! Editing the fixture fonts for tests (brief S1-27, A7, A12): sfnt tables by tag, assembly with a
//! directory in a given order, `OS/2.fsType`, format 12 `cmap`, synthetic `glyf`/`loca`. The format
//! is the OpenType spec (Microsoft): table directory, `OS/2`, `cmap`, `glyf`, `loca`, `head`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

pub type Tag = [u8; 4];

fn be16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// The fixture font `crates/ifpdf-font/tests/fixtures/<name>` or Liberation (`liberation/<name>`).
pub fn fixture(name: &str) -> Arc<[u8]> {
    let path = match name.strip_prefix("liberation/") {
        Some(file) => format!(
            "{}/../ifpdf-font/fonts/liberation-2.1.5/{file}",
            env!("CARGO_MANIFEST_DIR")
        ),
        None => format!(
            "{}/../ifpdf-font/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ),
    };
    Arc::from(std::fs::read(path).unwrap())
}

/// The tables in directory order.
pub fn tables(font: &[u8]) -> Vec<(Tag, Vec<u8>)> {
    let count = usize::from(be16(font, 4));
    (0..count)
        .map(|i| {
            let at = 12 + 16 * i;
            let tag: Tag = font[at..at + 4].try_into().unwrap();
            let offset = be32(font, at + 8) as usize;
            let length = be32(font, at + 12) as usize;
            (tag, font[offset..offset + length].to_vec())
        })
        .collect()
}

pub fn table(font: &[u8], tag: &Tag) -> Vec<u8> {
    tables(font)
        .into_iter()
        .find(|(known, _)| known == tag)
        .map(|(_, data)| data)
        .unwrap_or_else(|| panic!("no table {}", String::from_utf8_lossy(tag)))
}

/// A font from tables: the directory and data in the given order, alignment to 4, search fields by
/// the number of tables; checksums are 0 (neither FreeType nor `subsetter` checks them).
pub fn build(version: u32, tables: &[(Tag, Vec<u8>)]) -> Vec<u8> {
    let count = tables.len();
    let selector = usize::BITS - 1 - count.max(1).leading_zeros();
    let search = 16usize << selector;
    let mut out = version.to_be_bytes().to_vec();
    for value in [count, search, selector as usize, count * 16 - search] {
        out.extend_from_slice(&(value as u16).to_be_bytes());
    }
    let mut offset = 12 + 16 * count;
    for (tag, data) in tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += data.len().div_ceil(4) * 4;
    }
    for (_, data) in tables {
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    out
}

/// Replace (or remove at `None`) a table; the others as they were, by tag.
pub fn replace(font: &[u8], tag: &Tag, data: Option<Vec<u8>>) -> Vec<u8> {
    let version = be32(font, 0);
    let mut list: Vec<(Tag, Vec<u8>)> = tables(font)
        .into_iter()
        .filter(|(known, _)| known != tag)
        .collect();
    if let Some(data) = data {
        list.push((*tag, data));
    }
    list.sort_by_key(|(known, _)| *known);
    build(version, &list)
}

/// The directory entries in the order `order` (the entry numbers of the original); the data in
/// place.
pub fn permute_directory(font: &[u8], order: &[usize]) -> Vec<u8> {
    let mut out = font.to_vec();
    for (slot, from) in order.iter().enumerate() {
        let src = 12 + 16 * from;
        let dst = 12 + 16 * slot;
        out[dst..dst + 16].copy_from_slice(&font[src..src + 16]);
    }
    out
}

/// The number of directory entries.
pub fn directory_len(font: &[u8]) -> usize {
    usize::from(be16(font, 4))
}

/// `OS/2.fsType` (offset 8) and, if given, the table version (offset 0).
pub fn with_fs_type(font: &[u8], fs_type: u16, version: Option<u16>) -> Vec<u8> {
    let mut os2 = table(font, b"OS/2");
    os2[8..10].copy_from_slice(&fs_type.to_be_bytes());
    if let Some(version) = version {
        os2[0..2].copy_from_slice(&version.to_be_bytes());
    }
    replace(font, b"OS/2", Some(os2))
}

/// A `cmap` with one format 12 (3,10) subtable: a group per character.
pub fn cmap12(map: &BTreeMap<u32, u16>) -> Vec<u8> {
    let mut sub = Vec::new();
    sub.extend_from_slice(&12u16.to_be_bytes());
    sub.extend_from_slice(&0u16.to_be_bytes());
    sub.extend_from_slice(&((16 + 12 * map.len()) as u32).to_be_bytes());
    sub.extend_from_slice(&0u32.to_be_bytes());
    sub.extend_from_slice(&(map.len() as u32).to_be_bytes());
    for (code, gid) in map {
        sub.extend_from_slice(&code.to_be_bytes());
        sub.extend_from_slice(&code.to_be_bytes());
        sub.extend_from_slice(&u32::from(*gid).to_be_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&10u16.to_be_bytes());
    out.extend_from_slice(&12u32.to_be_bytes());
    out.extend(sub);
    out
}

/// `maxp.numGlyphs`.
pub fn num_glyphs(font: &[u8]) -> u16 {
    be16(&table(font, b"maxp"), 4)
}

/// A composite glyph: components with offset 0 (the flags ARGS_ARE_XY_VALUES and MORE_COMPONENTS,
/// arguments as bytes).
pub fn composite(components: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(-1i16).to_be_bytes());
    out.extend_from_slice(&[0u8; 8]);
    for (i, gid) in components.iter().enumerate() {
        let more = if i + 1 < components.len() { 0x0020 } else { 0 };
        out.extend_from_slice(&(0x0002u16 | more).to_be_bytes());
        out.extend_from_slice(&gid.to_be_bytes());
        out.extend_from_slice(&[0, 0]);
    }
    out
}

/// A font with new glyphs: `glyf` and a long `loca` (`head.indexToLocFormat` = 1); the number of
/// glyphs as it was (`glyphs.len()` = `numGlyphs`).
pub fn with_glyphs(font: &[u8], glyphs: &[Vec<u8>]) -> Vec<u8> {
    assert_eq!(glyphs.len(), usize::from(num_glyphs(font)));
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for glyph in glyphs {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        glyf.extend_from_slice(glyph);
        while !glyf.len().is_multiple_of(4) {
            glyf.push(0);
        }
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    let mut head = table(font, b"head");
    head[50..52].copy_from_slice(&1u16.to_be_bytes());
    let font = replace(font, b"head", Some(head));
    let font = replace(&font, b"loca", Some(loca));
    replace(&font, b"glyf", Some(glyf))
}

/// A subset: the number of glyphs of the TrueType program (`maxp`).
pub fn program_glyphs(program: &[u8]) -> u16 {
    num_glyphs(program)
}
