//! sfnt by own code (brief S1-27, R16, R17): the table directory with checks, reassembly (entries
//! in ascending tag order, tables in a row with alignment to 4, search fields recomputed), a member
//! of a `ttcf` collection, the fields of `head`, `hhea`, `OS/2`, `post`, `name`, `maxp` and the
//! walk over composite `glyf` glyphs. The source of the formats is the OpenType spec (Microsoft,
//! https://learn.microsoft.com/en-us/typography/opentype/spec/).
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use crate::error::{Error, ErrorKind, limit};
use crate::limits::DrawLimits;

pub(crate) fn input(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Input, "draw.font", text)
}

fn unsupported(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, "draw.font_unsupported", text)
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([*bytes.first()?, *bytes.get(1)?]))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    let mut word = [0u8; 4];
    word.copy_from_slice(bytes);
    Some(u32::from_be_bytes(word))
}

fn i16_at(data: &[u8], at: usize) -> Option<i16> {
    be16(data, at).map(|value| value as i16)
}

/// The kind of outlines.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outlines {
    TrueType,
    Cff,
}

/// A reassembled font: bytes (one copy per registry font, diff review of part 2, item 11) and
/// tables by tag.
#[derive(Clone, Debug)]
pub(crate) struct Sfnt {
    pub(crate) bytes: Arc<[u8]>,
    tables: BTreeMap<[u8; 4], Range<usize>>,
    pub(crate) outlines: Outlines,
}

const TRUETYPE: u32 = 0x0001_0000;
const TRUE: u32 = u32::from_be_bytes(*b"true");
const OTTO: u32 = u32::from_be_bytes(*b"OTTO");
const TTCF: u32 = u32::from_be_bytes(*b"ttcf");

/// A directory entry: tag, checksum, data.
type Record = ([u8; 4], u32, Range<usize>);

/// The table directory of a font starting in `data` at `start`: tag → data range.
fn directory(data: &[u8], start: usize) -> Result<(u32, Vec<Record>), Error> {
    let version = be32(data, start).ok_or_else(|| input("no sfnt header"))?;
    match version {
        TRUETYPE | TRUE | OTTO => {}
        _ => {
            return Err(
                if data.starts_with(&[0x80, 0x01]) || data.starts_with(b"%!") {
                    unsupported("Type 1: not supported")
                } else if data.first() == Some(&1) && data.get(1) == Some(&0) {
                    unsupported("bare CFF: not supported")
                } else {
                    input("not sfnt: unknown version")
                },
            );
        }
    }
    let count = usize::from(be16(data, start + 4).ok_or_else(|| input("no table count"))?);
    let mut records = Vec::with_capacity(count);
    let mut seen = BTreeSet::new();
    for index in 0..count {
        let at = start + 12 + 16 * index;
        let mut tag = [0u8; 4];
        tag.copy_from_slice(
            data.get(at..at + 4)
                .ok_or_else(|| input("table directory goes past the end of the data"))?,
        );
        let checksum = be32(data, at + 4).ok_or_else(|| input("directory goes past the end"))?;
        let offset =
            be32(data, at + 8).ok_or_else(|| input("directory goes past the end"))? as usize;
        let length =
            be32(data, at + 12).ok_or_else(|| input("directory goes past the end"))? as usize;
        let end = offset
            .checked_add(length)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| {
                input(format!(
                    "table {} goes past the end of the data",
                    String::from_utf8_lossy(&tag)
                ))
            })?;
        if !seen.insert(tag) {
            return Err(input(format!(
                "tag {} twice in the directory",
                String::from_utf8_lossy(&tag)
            )));
        }
        records.push((tag, checksum, offset..end));
    }
    // Non-empty table ranges neither overlap nor repeat: otherwise the reassembly would copy the
    // same bytes many times (an amplification of the output over the input).
    let mut spans: Vec<&Range<usize>> = records
        .iter()
        .map(|(_, _, range)| range)
        .filter(|range| !range.is_empty())
        .collect();
    spans.sort_by_key(|range| (range.start, range.end));
    if spans
        .windows(2)
        .any(|pair| matches!(pair, [first, second] if second.start < first.end))
    {
        return Err(input("directory tables overlap or repeat"));
    }
    Ok((version, records))
}

impl Sfnt {
    /// The member `index` (a `ttcf` collection — by number, otherwise only 0), reassembled.
    pub(crate) fn rebuild(data: &[u8], index: u32, limits: &DrawLimits) -> Result<Sfnt, Error> {
        if data.len() > limits.font_bytes {
            return Err(limit(
                "draw.font_bytes",
                format!("font {} bytes, limit {}", data.len(), limits.font_bytes),
            ));
        }
        let start = if be32(data, 0) == Some(TTCF) {
            let members = be32(data, 8).ok_or_else(|| input("no collection member count"))?;
            if index >= members {
                return Err(input(format!(
                    "the collection has {members} fonts, no number {index}"
                )));
            }
            be32(data, 12 + 4 * index as usize).ok_or_else(|| input("no member offset"))? as usize
        } else if index != 0 {
            return Err(input(format!("not a collection: number {index}")));
        } else {
            0
        };
        let (version, mut records) = directory(data, start)?;
        let has = |tag: &[u8; 4]| records.iter().any(|(known, ..)| known == tag);
        let outlines = if has(b"glyf") && has(b"loca") {
            Outlines::TrueType
        } else if has(b"CFF ") {
            Outlines::Cff
        } else if has(b"CFF2") {
            return Err(unsupported("CFF2: not supported"));
        } else {
            return Err(unsupported("no glyf or CFF outlines"));
        };
        if !has(b"cmap") {
            return Err(unsupported("no cmap: no Unicode cmap"));
        }
        for tag in [b"head", b"maxp", b"hhea", b"hmtx"] {
            if !has(tag) {
                return Err(input(format!("no table {}", String::from_utf8_lossy(tag))));
            }
        }
        records.sort_by_key(|record| record.0);
        let count = records.len();
        // The output size before copying: the header, directory and tables with alignment to 4 — at
        // most `font_bytes`.
        let total = records
            .iter()
            .try_fold(12 + 16 * count, |sum, (_, _, range)| {
                range
                    .len()
                    .checked_next_multiple_of(4)
                    .and_then(|aligned| sum.checked_add(aligned))
            })
            .filter(|total| *total <= limits.font_bytes)
            .ok_or_else(|| {
                limit(
                    "draw.font_bytes",
                    format!("rebuilt font exceeds the limit {}", limits.font_bytes),
                )
            })?;
        let word = |value: usize| {
            u16::try_from(value)
                .map_err(|_| input(format!("tables {count}: search fields are outside u16")))
        };
        let selector = usize::BITS - 1 - count.max(1).leading_zeros();
        let search = 16usize << selector;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&version.to_be_bytes());
        for value in [
            count,
            search,
            selector as usize,
            count * 16 - search.min(count * 16),
        ] {
            out.extend_from_slice(&word(value)?.to_be_bytes());
        }
        let mut offset = 12 + 16 * count;
        let mut tables = BTreeMap::new();
        let long =
            |value: usize| u32::try_from(value).map_err(|_| input("table offset is outside u32"));
        for (tag, checksum, range) in &records {
            let length = range.len();
            out.extend_from_slice(tag);
            out.extend_from_slice(&checksum.to_be_bytes());
            out.extend_from_slice(&long(offset)?.to_be_bytes());
            out.extend_from_slice(&long(length)?.to_be_bytes());
            tables.insert(*tag, offset..offset + length);
            offset += length.div_ceil(4) * 4;
        }
        for (_, _, range) in &records {
            let body = data
                .get(range.clone())
                .ok_or_else(|| input("table goes past the end"))?;
            out.extend_from_slice(body);
            while !out.len().is_multiple_of(4) {
                out.push(0);
            }
        }
        Ok(Sfnt {
            bytes: Arc::from(out),
            tables,
            outlines,
        })
    }

    pub(crate) fn table(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        self.tables
            .get(tag)
            .and_then(|range| self.bytes.get(range.clone()))
    }

    fn need(&self, tag: &[u8; 4]) -> Result<&[u8], Error> {
        self.table(tag)
            .ok_or_else(|| input(format!("no table {}", String::from_utf8_lossy(tag))))
    }

    pub(crate) fn units_per_em(&self) -> Result<u16, Error> {
        be16(self.need(b"head")?, 18)
            .filter(|units| *units > 0)
            .ok_or_else(|| input("head: no unitsPerEm"))
    }

    pub(crate) fn bbox(&self) -> Result<[i16; 4], Error> {
        let head = self.need(b"head")?;
        let mut out = [0i16; 4];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = i16_at(head, 36 + 2 * i).ok_or_else(|| input("head: no bbox"))?;
        }
        Ok(out)
    }

    pub(crate) fn num_glyphs(&self) -> Result<u16, Error> {
        be16(self.need(b"maxp")?, 4).ok_or_else(|| input("maxp: no numGlyphs"))
    }

    /// `hhea` ascender, descender.
    pub(crate) fn hhea(&self) -> Result<(i16, i16), Error> {
        let hhea = self.need(b"hhea")?;
        Ok((
            i16_at(hhea, 4).ok_or_else(|| input("hhea is short"))?,
            i16_at(hhea, 6).ok_or_else(|| input("hhea is short"))?,
        ))
    }

    /// `OS/2.version` and `fsType` (offsets 0 and 8): 10 bytes are enough for them. A short `OS/2`
    /// of version 0 (68 bytes, up to `usLastCharIndex`, as in old Apple fonts) does carry the
    /// embedding rights (diff review of part 2, item 2); `None` — there is no table or it is
    /// shorter than 10 bytes.
    pub(crate) fn fs_type(&self) -> Option<(u16, u16)> {
        let os2 = self.table(b"OS/2")?;
        Some((be16(os2, 0)?, be16(os2, 8)?))
    }

    /// `OS/2`: usWeightClass, sTypoAscender, sTypoDescender, sCapHeight (version ≥ 2); `None` —
    /// there is no table or it is shorter than the fields.
    pub(crate) fn os2(&self) -> Option<Os2> {
        let os2 = self.table(b"OS/2")?;
        let version = be16(os2, 0)?;
        Some(Os2 {
            weight: be16(os2, 4)?,
            ascender: i16_at(os2, 68)?,
            descender: i16_at(os2, 70)?,
            cap_height: if version >= 2 { i16_at(os2, 88) } else { None },
        })
    }

    /// `post`: italicAngle (16.16 → number) and isFixedPitch.
    pub(crate) fn post(&self) -> (f64, bool) {
        let Some(post) = self.table(b"post") else {
            return (0.0, false);
        };
        let angle = be32(post, 4).map_or(0.0, |raw| f64::from(raw as i32) / 65536.0);
        let fixed = be32(post, 12).is_some_and(|value| value != 0);
        (angle, fixed)
    }

    /// The PostScript name (`name` ID 6): printable ASCII without spaces and delimiters; none —
    /// `PDFEFont`.
    pub(crate) fn postscript_name(&self) -> String {
        let found = self.table(b"name").and_then(|name| {
            let count = usize::from(be16(name, 2)?);
            let strings = usize::from(be16(name, 4)?);
            let mut best: Option<(u8, String)> = None;
            for index in 0..count {
                let at = 6 + 12 * index;
                let platform = be16(name, at)?;
                let id = be16(name, at + 6)?;
                if id != 6 {
                    continue;
                }
                let length = usize::from(be16(name, at + 8)?);
                let offset = usize::from(be16(name, at + 10)?);
                let start = strings + offset;
                let Some(bytes) = name.get(start..start + length) else {
                    continue;
                };
                let (rank, text) = match platform {
                    3 | 0 => (
                        0,
                        bytes
                            .chunks(2)
                            .filter_map(|pair| match pair {
                                [0, low] => Some(char::from(*low)),
                                _ => None,
                            })
                            .collect::<String>(),
                    ),
                    1 => (1, bytes.iter().map(|byte| char::from(*byte)).collect()),
                    _ => continue,
                };
                if best.as_ref().is_none_or(|(known, _)| rank < *known) {
                    best = Some((rank, text));
                }
            }
            best.map(|(_, text)| text)
        });
        let clean: String = found
            .unwrap_or_default()
            .chars()
            .filter(|ch| ch.is_ascii_graphic() && !"[](){}<>/%".contains(*ch))
            .take(63)
            .collect();
        if clean.is_empty() {
            "PDFEFont".to_string()
        } else {
            clean
        }
    }

    /// The data of the glyph `gid` from `glyf` by `loca`.
    fn glyph(&self, gid: u16, glyphs: u16) -> Result<&[u8], Error> {
        let head = self.need(b"head")?;
        let long = i16_at(head, 50).ok_or_else(|| input("head: no indexToLocFormat"))? != 0;
        let loca = self.need(b"loca")?;
        let glyf = self.need(b"glyf")?;
        if gid >= glyphs {
            return Err(input(format!("glyph {gid} ≥ numGlyphs {glyphs}")));
        }
        let index = usize::from(gid);
        let (start, end) = if long {
            (
                be32(loca, 4 * index).map(|v| v as usize),
                be32(loca, 4 * index + 4).map(|v| v as usize),
            )
        } else {
            (
                be16(loca, 2 * index).map(|v| usize::from(v) * 2),
                be16(loca, 2 * index + 2).map(|v| usize::from(v) * 2),
            )
        };
        let (Some(start), Some(end)) = (start, end) else {
            return Err(input("loca is shorter than numGlyphs"));
        };
        if end < start {
            return Err(input(format!("loca of glyph {gid}: end before start")));
        }
        glyf.get(start..end)
            .ok_or_else(|| input(format!("glyph {gid} goes past the end of glyf")))
    }

    /// The components of a composite glyph (empty for a simple one and for an empty one).
    fn components(&self, gid: u16, glyphs: u16) -> Result<Vec<u16>, Error> {
        let data = self.glyph(gid, glyphs)?;
        if data.is_empty() || i16_at(data, 0).is_none_or(|contours| contours >= 0) {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut at = 10;
        loop {
            let flags = be16(data, at).ok_or_else(|| input("composite glyph is truncated"))?;
            let component =
                be16(data, at + 2).ok_or_else(|| input("composite glyph is truncated"))?;
            out.push(component);
            at += 4 + if flags & 0x0001 != 0 { 4 } else { 2 };
            at += if flags & 0x0008 != 0 {
                2
            } else if flags & 0x0040 != 0 {
                4
            } else if flags & 0x0080 != 0 {
                8
            } else {
                0
            };
            if flags & 0x0020 == 0 {
                return Ok(out);
            }
        }
    }

    /// An expanded composite glyph (R21; diff review of part 2, item 1). FreeType loads a composite
    /// glyph expanding the component graph without remembering: the number of references the load
    /// will pass is E(g) = Σ (1 + E(c)) over the components c of the glyph g (0 for a simple one),
    /// the depth is d(g) = max (1 + d(c)) (0 for a simple one). Both numbers are computed with
    /// remembering in `memo` (glyph → (E, d)) before the first FreeType load of the glyph: E(g)
    /// above `composite_refs` — `Limit draw.composite_refs`, d(g) above `composite_depth` — `Limit
    /// draw.composite_depth`; a cycle and a component ≥ `numGlyphs` — `Input`.
    pub(crate) fn check_expanded(
        &self,
        gid: u16,
        memo: &mut BTreeMap<u16, (u64, usize)>,
        limits: &DrawLimits,
    ) -> Result<(), Error> {
        if self.outlines != Outlines::TrueType || memo.contains_key(&gid) {
            return Ok(());
        }
        let glyphs = self.num_glyphs()?;
        let most = u64::try_from(limits.composite_refs).unwrap_or(u64::MAX);
        let over_refs = || {
            limit(
                "draw.composite_refs",
                format!(
                    "loading glyph {gid} would expand more than {} component references",
                    limits.composite_refs
                ),
            )
        };
        let over_depth = || {
            limit(
                "draw.composite_depth",
                format!("composite glyph is deeper than {}", limits.composite_depth),
            )
        };
        // A path frame: the glyph, its components not yet passed, the accumulated E and d.
        let mut path: Vec<(u16, Vec<u16>, u64, usize)> =
            vec![(gid, self.components(gid, glyphs)?, 0, 0)];
        let mut on_path = BTreeSet::from([gid]);
        // Account for a finished component (E, d) at the top frame.
        let add = |path: &mut Vec<(u16, Vec<u16>, u64, usize)>, (refs, depth): (u64, usize)| {
            if let Some((_, _, total, deepest)) = path.last_mut() {
                *total = total.saturating_add(1).saturating_add(refs);
                *deepest = (*deepest).max(depth + 1);
                if *total > most {
                    return Err(over_refs());
                }
                if *deepest > limits.composite_depth {
                    return Err(over_depth());
                }
            }
            Ok(())
        };
        while let Some((_, pending, _, _)) = path.last_mut() {
            let Some(next) = pending.pop() else {
                if let Some((finished, _, refs, depth)) = path.pop() {
                    on_path.remove(&finished);
                    memo.insert(finished, (refs, depth));
                    add(&mut path, (refs, depth))?;
                }
                continue;
            };
            if next >= glyphs {
                return Err(input(format!("component {next} ≥ numGlyphs {glyphs}")));
            }
            if on_path.contains(&next) {
                return Err(input(format!("cycle of composite glyphs through {next}")));
            }
            if let Some(&known) = memo.get(&next) {
                add(&mut path, known)?;
                continue;
            }
            // The reference `next` lies at depth `path.len()`: deeper than the limit — an immediate
            // refusal.
            if path.len() > limits.composite_depth {
                return Err(over_depth());
            }
            let children = self.components(next, glyphs)?;
            on_path.insert(next);
            path.push((next, children, 0, 0));
        }
        Ok(())
    }

    /// The composite limit (R17, R21): depth ≤ `composite_depth`, references ≤ `composite_refs`, a
    /// cycle and a component ≥ `numGlyphs` — `Input`. The result is the number of distinct
    /// components outside `used` (`extra`).
    pub(crate) fn composite_extra(
        &self,
        used: &BTreeSet<u16>,
        limits: &DrawLimits,
    ) -> Result<usize, Error> {
        if self.outlines != Outlines::TrueType {
            return Ok(0);
        }
        let glyphs = self.num_glyphs()?;
        let mut refs = 0usize;
        let mut extra = BTreeSet::new();
        // The depth of the subtree of a glyph already passed: 0 for a simple one.
        let mut below: BTreeMap<u16, usize> = BTreeMap::new();
        for &root in used {
            if below.contains_key(&root) {
                continue;
            }
            // A path frame: the glyph, its components not yet passed, the depth of its subtree.
            let mut path: Vec<(u16, Vec<u16>, usize)> =
                vec![(root, self.components(root, glyphs)?, 0)];
            let mut on_path = BTreeSet::from([root]);
            while let Some((_, pending, _)) = path.last_mut() {
                let Some(next) = pending.pop() else {
                    if let Some((finished, _, depth)) = path.pop() {
                        on_path.remove(&finished);
                        below.insert(finished, depth);
                        if let Some((_, _, parent)) = path.last_mut() {
                            *parent = (*parent).max(depth + 1);
                        }
                    }
                    continue;
                };
                refs += 1;
                if refs > limits.composite_refs {
                    return Err(limit(
                        "draw.composite_refs",
                        format!("component references exceed {}", limits.composite_refs),
                    ));
                }
                if next >= glyphs {
                    return Err(input(format!("component {next} ≥ numGlyphs {glyphs}")));
                }
                if on_path.contains(&next) {
                    return Err(input(format!("cycle of composite glyphs through {next}")));
                }
                if !used.contains(&next) {
                    extra.insert(next);
                }
                // The depth of the reference `next` is the path length; the subtree of a passed one
                // — from memory.
                let known = below.get(&next).copied();
                if path.len() + known.unwrap_or(0) > limits.composite_depth {
                    return Err(limit(
                        "draw.composite_depth",
                        format!("composite glyph is deeper than {}", limits.composite_depth),
                    ));
                }
                if let Some(depth) = known {
                    if let Some((_, _, parent)) = path.last_mut() {
                        *parent = (*parent).max(depth + 1);
                    }
                    continue;
                }
                let children = self.components(next, glyphs)?;
                on_path.insert(next);
                path.push((next, children, 0));
            }
        }
        Ok(extra.len())
    }
}

/// The `OS/2` fields.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Os2 {
    pub(crate) weight: u16,
    pub(crate) ascender: i16,
    pub(crate) descender: i16,
    pub(crate) cap_height: Option<i16>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A skeleton font: a directory of `records` (tag, offset, length) and data of length `len`.
    fn font(records: &[([u8; 4], u32, u32)], len: usize) -> Vec<u8> {
        let mut data = vec![0u8; len.max(12 + 16 * records.len())];
        data[..4].copy_from_slice(&TRUETYPE.to_be_bytes());
        data[4..6].copy_from_slice(&(records.len() as u16).to_be_bytes());
        for (i, (tag, offset, length)) in records.iter().enumerate() {
            let at = 12 + 16 * i;
            data[at..at + 4].copy_from_slice(tag);
            data[at + 8..at + 12].copy_from_slice(&offset.to_be_bytes());
            data[at + 12..at + 16].copy_from_slice(&length.to_be_bytes());
        }
        data
    }

    const REQUIRED: [&[u8; 4]; 7] = [
        b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp",
    ];

    /// Distinct tags: the required tables, then `taaa`, `taab`… (up to 26³).
    fn tags(count: usize) -> Vec<[u8; 4]> {
        let mut out: Vec<[u8; 4]> = REQUIRED.iter().map(|tag| **tag).collect();
        let letter = |n: usize| b'a' + (n % 26) as u8;
        let mut n = 0;
        while out.len() < count {
            out.push([b't', letter(n / 676), letter(n / 26), letter(n)]);
            n += 1;
        }
        out
    }

    #[test]
    fn thousand_records_on_one_table_refused() {
        // 1,000 records on one table of 70,000 bytes: copying would give 70 MB from 86 KB.
        let directory = 12 + 16 * 1000;
        let table = 70_000u32;
        let records: Vec<_> = tags(1000)
            .into_iter()
            .map(|tag| (tag, directory as u32, table))
            .collect();
        let data = font(&records, directory + table as usize);
        let error = Sfnt::rebuild(&data, 0, &DrawLimits::default()).unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Input, "draw.font"),
            "{error}"
        );
        assert!(error.message.contains("overlap"), "{error}");
    }

    #[test]
    fn rebuilt_size_checked_against_font_bytes() {
        // Tables of 1 byte in a row: with alignment to 4 the output is longer than the input.
        let directory = 12 + 16 * REQUIRED.len();
        let records: Vec<_> = tags(REQUIRED.len())
            .into_iter()
            .enumerate()
            .map(|(i, tag)| (tag, (directory + i) as u32, 1))
            .collect();
        let data = font(&records, directory + REQUIRED.len());
        let limits = DrawLimits {
            font_bytes: data.len(),
            ..DrawLimits::default()
        };
        let error = Sfnt::rebuild(&data, 0, &limits).unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Limit, "draw.font_bytes"),
            "{error}"
        );
        let wide = DrawLimits {
            font_bytes: directory + 4 * REQUIRED.len(),
            ..limits
        };
        let sfnt = Sfnt::rebuild(&data, 0, &wide).unwrap();
        assert_eq!(sfnt.bytes.len(), wide.font_bytes);
    }

    #[test]
    fn search_fields_out_of_u16_refused() {
        // 4,096 tables: searchRange = 16 · 4,096 does not fit in u16.
        let count = 4096;
        let end = 12 + 16 * count;
        let records: Vec<_> = tags(count)
            .into_iter()
            .map(|tag| (tag, end as u32, 0))
            .collect();
        let data = font(&records, end);
        let error = Sfnt::rebuild(&data, 0, &DrawLimits::default()).unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Input, "draw.font"),
            "{error}"
        );
        assert!(error.message.contains("search"), "{error}");
        // One less — the fields are within limits.
        let end = 12 + 16 * (count - 1);
        let records: Vec<_> = tags(count - 1)
            .into_iter()
            .map(|tag| (tag, end as u32, 0))
            .collect();
        let data = font(&records, end);
        Sfnt::rebuild(&data, 0, &DrawLimits::default()).unwrap();
    }

    /// A synthetic TrueType: `glyf` and a long `loca` from `glyphs`, the other tables are stubs of
    /// the needed length.
    fn synthetic(glyphs: &[Vec<u8>]) -> Sfnt {
        let mut glyf = Vec::new();
        let mut loca = Vec::new();
        for glyph in glyphs {
            loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
            glyf.extend_from_slice(glyph);
        }
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        head[50..52].copy_from_slice(&1u16.to_be_bytes());
        let mut maxp = vec![0u8; 6];
        maxp[4..6].copy_from_slice(&(glyphs.len() as u16).to_be_bytes());
        let tables: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"cmap", vec![0; 4]),
            (*b"glyf", glyf),
            (*b"head", head),
            (*b"hhea", vec![0; 36]),
            (*b"hmtx", vec![0; 4]),
            (*b"loca", loca),
            (*b"maxp", maxp),
        ];
        let directory = 12 + 16 * tables.len();
        let mut offset = directory;
        let mut records = Vec::new();
        let mut body = Vec::new();
        for (tag, data) in &tables {
            records.push((*tag, offset as u32, data.len() as u32));
            body.extend_from_slice(data);
            while !body.len().is_multiple_of(4) {
                body.push(0);
            }
            offset = directory + body.len();
        }
        let mut data = font(&records, directory);
        data.extend(body);
        Sfnt::rebuild(&data, 0, &DrawLimits::default()).unwrap()
    }

    /// A composite glyph: components by byte offsets.
    fn composite(components: &[u16]) -> Vec<u8> {
        let mut out = (-1i16).to_be_bytes().to_vec();
        out.extend_from_slice(&[0; 8]);
        for (i, gid) in components.iter().enumerate() {
            let more = if i + 1 < components.len() {
                0x0020u16
            } else {
                0
            };
            out.extend_from_slice(&(0x0002 | more).to_be_bytes());
            out.extend_from_slice(&gid.to_be_bytes());
            out.extend_from_slice(&[0, 0]);
        }
        out
    }

    #[test]
    fn composite_extra_counts_components_outside_set() {
        // 1 = [2, 3], 2 = [3], 3 is simple (empty), 4 = [1, 3].
        let sfnt = synthetic(&[
            Vec::new(),
            composite(&[2, 3]),
            composite(&[3]),
            Vec::new(),
            composite(&[1, 3]),
        ]);
        let limits = DrawLimits::default();
        let extra = |used: &[u16]| sfnt.composite_extra(&used.iter().copied().collect(), &limits);
        assert_eq!(extra(&[0, 1]).unwrap(), 2);
        assert_eq!(extra(&[0, 1, 2]).unwrap(), 1);
        assert_eq!(extra(&[0, 4]).unwrap(), 3);
        assert_eq!(extra(&[0, 3]).unwrap(), 0);
    }

    #[test]
    fn composite_cycle_and_bad_component_are_input() {
        let cycle = synthetic(&[Vec::new(), composite(&[2]), composite(&[1])]);
        let used: BTreeSet<u16> = [0, 1].into();
        let error = cycle
            .composite_extra(&used, &DrawLimits::default())
            .unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Input, "draw.font"),
            "{error}"
        );
        assert!(error.message.contains("cycle"), "{error}");
        let beyond = synthetic(&[Vec::new(), composite(&[7])]);
        let error = beyond
            .composite_extra(&used, &DrawLimits::default())
            .unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Input, "draw.font"),
            "{error}"
        );
    }

    #[test]
    fn composite_depth_and_refs_limits() {
        // A chain 1 → 2 → … → 5: reference depth 4.
        let mut glyphs = vec![Vec::new()];
        for gid in 1..5u16 {
            glyphs.push(composite(&[gid + 1]));
        }
        glyphs.push(Vec::new());
        let chain = synthetic(&glyphs);
        let used: BTreeSet<u16> = [1].into();
        for (depth, ok) in [(4, true), (3, false)] {
            let limits = DrawLimits {
                composite_depth: depth,
                ..DrawLimits::default()
            };
            let result = chain.composite_extra(&used, &limits);
            assert_eq!(result.is_ok(), ok, "depth {depth}: {result:?}");
            if let Err(error) = result {
                assert_eq!(
                    (error.kind, error.code),
                    (ErrorKind::Limit, "draw.composite_depth")
                );
            }
        }
        // 1 = [2 × 5], 3 = [2 × 5]: 10 references.
        let wide = synthetic(&[
            Vec::new(),
            composite(&[2; 5]),
            Vec::new(),
            composite(&[2; 5]),
        ]);
        let used: BTreeSet<u16> = [1, 3].into();
        for (refs, ok) in [(10, true), (9, false)] {
            let limits = DrawLimits {
                composite_refs: refs,
                ..DrawLimits::default()
            };
            let result = wide.composite_extra(&used, &limits);
            assert_eq!(result.is_ok(), ok, "references {refs}: {result:?}");
            if let Err(error) = result {
                assert_eq!(
                    (error.kind, error.code),
                    (ErrorKind::Limit, "draw.composite_refs")
                );
            }
        }
    }
}
