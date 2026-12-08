//! sfnt (TrueType, OpenType): the bounds before FreeType (brief S1-18, R5) and a bare CFF from
//! OpenType.
//!
//! FreeType opens a truncated TrueType (brief, Z7), so the table directory and the table records
//! that FreeType reads for this format are checked here. FreeType accepts `hmtx`/`vmtx` truncated
//! and skips extra records past the end (`src/sfnt/ttload.c`, `ttmtx.c`) — their bounds are not
//! checked.

use crate::bytes::{be, slice};
use crate::program::Fault;

const BAD_DIR: Fault = Fault::Broken("sfnt: table directory past the end of the program");

/// The tables FreeType reads when opening a face and loading a TrueType glyph (`src/sfnt/sfobjs.c`,
/// `src/truetype/ttobjs.c`, `ttgload.c`).
const READ_TT: [&[u8; 4]; 12] = [
    b"head", b"hhea", b"maxp", b"cmap", b"name", b"OS/2", b"post", b"loca", b"glyf", b"cvt ",
    b"fpgm", b"prep",
];

/// The start of the table directory: for `ttcf`, the first font of the collection.
fn directory(data: &[u8]) -> Result<usize, Fault> {
    match slice(data, 0, 4) {
        Some(b"ttcf") => be(data, 12, 4).ok_or(BAD_DIR),
        Some(_) => Ok(0),
        None => Err(BAD_DIR),
    }
}

/// Directory records: (tag, offset, length).
fn tables(data: &[u8]) -> Result<Vec<([u8; 4], usize, usize)>, Fault> {
    let dir = directory(data)?;
    let num = be(data, dir + 4, 2).ok_or(BAD_DIR)?;
    let end = dir + 12 + 16 * num;
    if end > data.len() {
        return Err(BAD_DIR);
    }
    let mut out = Vec::with_capacity(num);
    for i in 0..num {
        let rec = dir + 12 + 16 * i;
        let tag: [u8; 4] = slice(data, rec, rec + 4)
            .and_then(|t| t.try_into().ok())
            .ok_or(BAD_DIR)?;
        let off = be(data, rec + 8, 4).ok_or(BAD_DIR)?;
        let len = be(data, rec + 12, 4).ok_or(BAD_DIR)?;
        out.push((tag, off, len));
    }
    Ok(out)
}

/// A table by tag: (offset, length); the directory is checked.
pub(crate) fn table(data: &[u8], tag: &[u8; 4]) -> Result<Option<(usize, usize)>, Fault> {
    Ok(tables(data)?
        .into_iter()
        .find(|(t, _, _)| t == tag)
        .map(|(_, off, len)| (off, len)))
}

/// TrueType bounds: the directory and the tables FreeType reads, within the program.
pub(crate) fn check_truetype(data: &[u8]) -> Result<(), Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    for (tag, off, len) in tables(data)? {
        if READ_TT.contains(&&tag) && off.checked_add(len).is_none_or(|end| end > data.len()) {
            return Err(Fault::Broken("sfnt: table past the end of the program"));
        }
    }
    Ok(())
}

/// The program's `cmap` subtables: (platform, encoding) of the records in file order. `Some(empty)`
/// — no table; `None` — the header is unreadable (then the choice rules take the face's list as
/// is).
///
/// Needed to tell the file's subtables from the Unicode table FreeType synthesizes from `post`
/// names if the file has no Unicode of its own (`sfnt_load_face`, `src/sfnt/sfobjs.c` 2.15.0,
/// `FT_CONFIG_OPTION_POSTSCRIPT_NAMES`): gs does not see it (`measurements.md`, 'Families A5:
/// encoding rules').
pub(crate) fn cmap_records(data: &[u8]) -> Option<Vec<(u16, u16)>> {
    let Ok(found) = table(data, b"cmap") else {
        return None;
    };
    let Some((off, _)) = found else {
        return Some(Vec::new());
    };
    let count = be(data, off.checked_add(2)?, 2)?;
    let mut out = Vec::with_capacity(count.min(64));
    for i in 0..count {
        let rec = off.checked_add(4 + 8 * i)?;
        let platform = u16::try_from(be(data, rec, 2)?).ok()?;
        let encoding = u16::try_from(be(data, rec + 2, 2)?).ok()?;
        out.push((platform, encoding));
    }
    Some(out)
}

/// Whether there is a `glyf` table (an OpenType with `glyf` is like TrueType, R5).
pub(crate) fn has_glyf(data: &[u8]) -> Result<bool, Fault> {
    Ok(table(data, b"glyf")?.is_some())
}

/// A bare CFF from OpenType (`CFF `); `CFF2` — `Later`.
pub(crate) fn extract_cff(data: &[u8]) -> Result<Vec<u8>, Fault> {
    if table(data, b"CFF2")?.is_some() {
        return Err(Fault::Later("CFF2"));
    }
    let (off, len) = table(data, b"CFF ")?.ok_or(Fault::Broken("OpenType: no CFF table"))?;
    let end = off
        .checked_add(len)
        .ok_or(Fault::Broken("OpenType: CFF table past the end"))?;
    slice(data, off, end)
        .map(<[u8]>::to_vec)
        .ok_or(Fault::Broken("OpenType: CFF table past the end"))
}

/// The `name` table strings except ID 0, 7, 13, 14 (the Reserved Font Name test, R15): (ID, bytes
/// as is).
#[cfg(test)]
pub(crate) fn names(data: &[u8]) -> Result<Vec<(u16, Vec<u8>)>, Fault> {
    let Some((off, _)) = table(data, b"name")? else {
        return Ok(Vec::new());
    };
    let bad = Fault::Broken("sfnt: broken name table");
    let count = be(data, off + 2, 2).ok_or(bad)?;
    let strings = off + be(data, off + 4, 2).ok_or(bad)?;
    let mut out = Vec::new();
    for i in 0..count {
        let rec = off + 6 + 12 * i;
        let id = be(data, rec + 6, 2).ok_or(bad)? as u16;
        let len = be(data, rec + 8, 2).ok_or(bad)?;
        let at = strings + be(data, rec + 10, 2).ok_or(bad)?;
        if matches!(id, 0 | 7 | 13 | 14) {
            continue;
        }
        out.push((id, slice(data, at, at + len).ok_or(bad)?.to_vec()));
    }
    Ok(out)
}
