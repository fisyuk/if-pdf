//! Font embedding at commit (brief S1-27, R17, R18): glyph numbers by the order of the code places,
//! a `subsetter` subset with a check of the input and the output, the Type 0, CIDFont, descriptor,
//! program and `ToUnicode` objects — are created at the first commit and rewritten with the same
//! numbers when the set grows or `ToUnicode` changes.
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use ifpdf_cos::{Bytes, Dict, ObjId, Object, Put, StreamData};
use ifpdf_freetype::{Face, LoadFlags};
use sha2::{Digest, Sha256};

use crate::draw::{Bound, Commit, Draw};
use crate::error::{Error, ErrorKind, limit, usage};
use crate::font::{Embedding, FontObjects, ft};
use crate::pdf::{dict, name, num, nums};
use crate::sfnt::{Outlines, input};
use crate::text::{Site, code_at, read_code, write_code};
use crate::version::Feature;

/// A fake subset failure (tests A7): on a set with the glyph `gid`. Exposed outside only with the
/// `testing` flag (diff review of part 2, item 12).
#[cfg_attr(not(feature = "testing"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubsetFault {
    /// `subsetter` returned an error.
    Fail,
    /// The output is cut in half.
    Truncate,
    /// `subsetter` panics.
    Panic,
}

fn subset_error(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Input, "draw.font_subset", text)
}

/// Entries in a `beginbfchar` block (R18).
const BFCHAR_BLOCK: usize = 100;

/// A table `tag` of the sfnt without a check of the composition (the `subsetter` output).
fn table_of<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let count = usize::from(u16::from_be_bytes([*data.get(4)?, *data.get(5)?]));
    for index in 0..count {
        let at = 12 + 16 * index;
        if data.get(at..at + 4)? == tag {
            let word = |o: usize| -> Option<usize> {
                let b = data.get(o..o + 4)?;
                Some(u32::from_be_bytes([*b.first()?, *b.get(1)?, *b.get(2)?, *b.get(3)?]) as usize)
            };
            let offset = word(at + 8)?;
            let length = word(at + 12)?;
            return data.get(offset..offset.checked_add(length)?);
        }
    }
    None
}

/// An integer from a CFF INDEX/DICT.
fn be_n(data: &[u8], at: usize, size: usize) -> Option<usize> {
    let bytes = data.get(at..at + size)?;
    Some(
        bytes
            .iter()
            .fold(0usize, |acc, b| (acc << 8) | usize::from(*b)),
    )
}

/// A CFF INDEX at `at`: the element data and the end.
fn cff_index(data: &[u8], at: usize) -> Option<(Vec<&[u8]>, usize)> {
    let count = be_n(data, at, 2)?;
    if count == 0 {
        return Some((Vec::new(), at + 2));
    }
    let size = usize::from(*data.get(at + 2)?);
    let offsets: Vec<usize> = (0..=count)
        .map(|i| be_n(data, at + 3 + i * size, size))
        .collect::<Option<_>>()?;
    let base = at + 3 + (count + 1) * size - 1;
    let mut items = Vec::with_capacity(count);
    for pair in offsets.windows(2) {
        let (start, end) = (*pair.first()?, *pair.get(1)?);
        items.push(data.get(base + start..base + end)?);
    }
    Some((items, base + *offsets.last()?))
}

/// ROS of the CFF top dictionary: (Registry, Ordering, Supplement) as strings and a number.
fn cff_ros(cff: &[u8]) -> Option<(Vec<u8>, Vec<u8>, i64)> {
    let header = usize::from(*cff.get(2)?);
    let (_, after_names) = cff_index(cff, header)?;
    let (tops, after_tops) = cff_index(cff, after_names)?;
    let (strings, _) = cff_index(cff, after_tops)?;
    let top = *tops.first()?;
    let mut operands: Vec<i64> = Vec::new();
    let mut at = 0;
    while at < top.len() {
        let b0 = *top.get(at)?;
        match b0 {
            12 => {
                let b1 = *top.get(at + 1)?;
                if b1 == 30 {
                    let sid = |value: i64| -> Option<Vec<u8>> {
                        let index = usize::try_from(value).ok()?.checked_sub(391)?;
                        Some(strings.get(index)?.to_vec())
                    };
                    let registry = sid(*operands.first()?)?;
                    let ordering = sid(*operands.get(1)?)?;
                    return Some((registry, ordering, *operands.get(2)?));
                }
                operands.clear();
                at += 2;
            }
            0..=21 => {
                operands.clear();
                at += 1;
            }
            28 => {
                operands.push(i64::from(i16::from_be_bytes([
                    *top.get(at + 1)?,
                    *top.get(at + 2)?,
                ])));
                at += 3;
            }
            29 => {
                let word: [u8; 4] = top.get(at + 1..at + 5)?.try_into().ok()?;
                operands.push(i64::from(i32::from_be_bytes(word)));
                at += 5;
            }
            30 => {
                // A real: nibbles up to 0xf.
                at += 1;
                loop {
                    let byte = *top.get(at)?;
                    at += 1;
                    if byte & 0x0f == 0x0f || byte >> 4 == 0x0f {
                        break;
                    }
                }
                operands.push(0);
            }
            32..=246 => {
                operands.push(i64::from(b0) - 139);
                at += 1;
            }
            247..=250 => {
                operands.push((i64::from(b0) - 247) * 256 + i64::from(*top.get(at + 1)?) + 108);
                at += 2;
            }
            251..=254 => {
                operands.push(-(i64::from(b0) - 251) * 256 - i64::from(*top.get(at + 1)?) - 108);
                at += 2;
            }
            _ => return None,
        }
    }
    None
}

/// The subset tag: six letters `A`–`Z` from SHA-256 (§9.6.4).
fn tag_of(digest: &[u8]) -> String {
    digest
        .iter()
        .take(6)
        .map(|byte| char::from(b'A' + byte % 26))
        .collect()
}

fn utf16_hex(ch: char) -> String {
    let mut units = [0u16; 2];
    ch.encode_utf16(&mut units)
        .iter()
        .map(|unit| format!("{unit:04X}"))
        .collect()
}

/// The `ToUnicode` CMap (§9.10.3): CID → UTF-16BE, blocks by [`BFCHAR_BLOCK`].
pub(crate) fn to_unicode(map: &BTreeMap<u16, char>) -> Vec<u8> {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let entries: Vec<(&u16, &char)> = map.iter().collect();
    for block in entries.chunks(BFCHAR_BLOCK) {
        out.push_str(&format!("{} beginbfchar\n", block.len()));
        for (cid, ch) in block {
            out.push_str(&format!("<{cid:04X}> <{}>\n", utf16_hex(**ch)));
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out.into_bytes()
}

impl Draw {
    /// A snapshot of the font state before the first edit in this commit (R23).
    fn touch_font(&mut self, c: &mut Commit<'_, '_>, index: u32) -> Result<(), Error> {
        if c.fonts.insert(index) {
            let live = self.font_entry(index)?.live.clone();
            c.bound.push(Bound::Font(index, Box::new(live)));
        }
        Ok(())
    }

    /// The Type 0 object of a font: at first use — the numbers of all objects of the font.
    pub(crate) fn font_object(
        &mut self,
        c: &mut Commit<'_, '_>,
        index: u32,
    ) -> Result<ObjId, Error> {
        self.touch_font(c, index)?;
        if let Some(objects) = self.font_entry(index)?.live.objects {
            return Ok(objects.type0);
        }
        let mut ids = [ObjId::new(0, 0); 5];
        for slot in &mut ids {
            *slot = c.add(Put::Object(Object::Null))?;
        }
        let [type0, cid, descriptor, file, to_unicode] = ids;
        self.font_entry_mut(index)?.live.objects = Some(FontObjects {
            type0,
            cid,
            descriptor,
            file,
            to_unicode,
        });
        Ok(type0)
    }

    /// Glyph numbers by the order of places (R17): the original number → `remap`, to the same
    /// place.
    pub(crate) fn remap_sites(
        &mut self,
        c: &mut Commit<'_, '_>,
        ops: &mut [u8],
        sites: &[Site],
    ) -> Result<(), Error> {
        for site in sites {
            self.touch_font(c, site.font)?;
            let entry = self.font_entry_mut(site.font)?;
            let glyphs = entry.glyphs;
            let mut shared = false;
            for (i, ch) in site.chars.iter().enumerate() {
                let at = code_at(site.at, i);
                let gid = read_code(ops, at)?;
                if gid >= glyphs {
                    return Err(input(format!("glyph {gid} ≥ numGlyphs {glyphs}")));
                }
                let live = &mut entry.live;
                if live.remapper.get(gid).is_none() && live.remapper.num_gids() == u16::MAX {
                    return Err(limit(
                        "draw.glyphs_per_font",
                        "more than 65 535 subset glyphs",
                    ));
                }
                let new = live.remapper.remap(gid);
                write_code(ops, at, new)?;
                match live.used.get_mut(&gid) {
                    Some(known) if *known != *ch => {
                        shared = true;
                        *known = (*known).min(*ch);
                    }
                    Some(_) => {}
                    None => {
                        live.used.insert(gid, *ch);
                    }
                }
            }
            if shared {
                let name = entry.name.clone();
                c.warn(
                    "draw.tounicode_shared",
                    format!("font {name}: one glyph for different characters — the smallest goes to ToUnicode"),
                );
            }
        }
        Ok(())
    }

    /// The objects of the touched fonts at the end of the commit (R17).
    pub(crate) fn finish_fonts(&mut self, c: &mut Commit<'_, '_>) -> Result<(), Error> {
        let touched: Vec<u32> = c.fonts.iter().copied().collect();
        for index in touched {
            self.write_font(c, index)?;
        }
        Ok(())
    }

    fn write_font(&mut self, c: &mut Commit<'_, '_>, index: u32) -> Result<(), Error> {
        let (objects, embedding, outlines, map, grew, changed) = {
            let entry = self.font_entry(index)?;
            let live = &entry.live;
            let Some(objects) = live.objects else {
                return Ok(());
            };
            let map: BTreeMap<u16, char> = live
                .used
                .iter()
                .filter_map(|(gid, ch)| live.remapper.get(*gid).map(|cid| (cid, *ch)))
                .collect();
            let (grew, changed) = match &live.written {
                None => (true, true),
                Some((count, written)) => (live.used.len() > *count, *written != map),
            };
            (
                objects,
                entry.embedding,
                entry.sfnt.outlines,
                map,
                grew,
                changed,
            )
        };
        if let Some(note) = self.font_entry_mut(index)?.live.fstype_note.take() {
            c.warn("draw.font_fstype", note);
        }
        if !grew && !changed {
            return Ok(());
        }
        c.need(match outlines {
            Outlines::TrueType => Feature::CidFontType2,
            Outlines::Cff => Feature::CidFontType0C,
        });
        let program_due = match embedding {
            Embedding::Subset => grew,
            Embedding::Whole => !self.font_entry(index)?.live.program,
            Embedding::Outlines => false,
        };
        if program_due {
            let (program, tag) = self.program(index, embedding)?;
            let (dict, data) = match outlines {
                Outlines::TrueType => {
                    let length = i64::try_from(program.len())
                        .map_err(|_| subset_error("length is outside i64"))?;
                    (dict(vec![("Length1", Object::Int(length))])?, program)
                }
                Outlines::Cff => (dict(vec![("Subtype", name("CIDFontType0C"))])?, program),
            };
            c.batch.put(
                objects.file,
                Put::Stream {
                    dict,
                    data: StreamData::Plain(Bytes::from(data)),
                },
            )?;
            let live = &mut self.font_entry_mut(index)?.live;
            live.program = true;
            live.tag = tag;
            self.write_descriptor(c, index, objects)?;
            self.write_type0(c, index, objects)?;
        }
        if grew {
            self.write_cid_font(c, index, objects)?;
        }
        if changed {
            c.batch.put(
                objects.to_unicode,
                Put::Stream {
                    dict: Dict::default(),
                    data: StreamData::Plain(Bytes::from(to_unicode(&map))),
                },
            )?;
        }
        let live = &mut self.font_entry_mut(index)?.live;
        live.written = Some((live.used.len(), map));
        Ok(())
    }

    /// The font name: `TAG+Name` for a subset, otherwise the name.
    fn base_name(&self, index: u32) -> Result<String, Error> {
        let entry = self.font_entry(index)?;
        Ok(match &entry.live.tag {
            Some(tag) => format!("{tag}+{}", entry.name),
            None => entry.name.clone(),
        })
    }

    /// The font program (a subset with checks) and the tag (for `Subset`).
    fn program(
        &mut self,
        index: u32,
        embedding: Embedding,
    ) -> Result<(Vec<u8>, Option<String>), Error> {
        let fault = self.subset_fault;
        let limits = self.limits;
        // The output check loads each glyph of the subset: the expanded composites are within the
        // limits before `subsetter` (diff review of part 2, item 1).
        let set: Vec<u16> = self
            .font_entry(index)?
            .live
            .remapper
            .remapped_gids()
            .collect();
        for gid in set {
            self.check_glyph(index, gid)?;
        }
        let (bytes, remapper, outlines, extra) = {
            let entry = self.font_entry(index)?;
            let set: BTreeSet<u16> = entry.live.remapper.remapped_gids().collect();
            let extra = entry.sfnt.composite_extra(&set, &limits)?;
            (
                entry.bytes.clone(),
                entry.live.remapper.clone(),
                entry.sfnt.outlines,
                extra,
            )
        };
        let faulted = fault
            .filter(|(_, gid)| remapper.get(*gid).is_some())
            .map(|(kind, _)| kind);
        let result = catch_unwind(AssertUnwindSafe(|| {
            if faulted == Some(SubsetFault::Panic) {
                std::panic::resume_unwind(Box::new("subsetter substitute panic"));
            }
            if faulted == Some(SubsetFault::Fail) {
                return Err(subsetter::Error::SubsetError);
            }
            subsetter::subset(&bytes, 0, &remapper)
        }));
        let mut subset = match result {
            Err(_) => return Err(subset_error("subsetter panics")),
            Ok(Err(error)) => return Err(subset_error(format!("subsetter: {error}"))),
            Ok(Ok(subset)) => subset,
        };
        if faulted == Some(SubsetFault::Truncate) {
            subset.truncate(subset.len() / 2);
        }
        // The output check (R17).
        let expected = usize::from(remapper.num_gids())
            + if outlines == Outlines::TrueType {
                extra
            } else {
                0
            };
        let subset: Arc<[u8]> = Arc::from(subset);
        {
            let library = self.library()?;
            let mut face = Face::new(library, subset.clone())
                .map_err(|e| subset_error(format!("FreeType did not open the subset: {e}")))?;
            let glyphs = face.num_glyphs() as usize;
            if glyphs != expected {
                return Err(subset_error(format!(
                    "the subset has {glyphs} glyphs, expected {expected}"
                )));
            }
            for gid in 0..glyphs as u32 {
                face.load(gid, LoadFlags::NO_SCALE)
                    .map_err(|e| subset_error(format!("glyph {gid} of the subset: {e}")))?;
            }
        }
        let program = match outlines {
            Outlines::TrueType => subset.to_vec(),
            Outlines::Cff => {
                let cff = table_of(&subset, b"CFF ")
                    .ok_or_else(|| subset_error("no CFF in the subset"))?;
                match cff_ros(cff) {
                    Some((registry, ordering, 0))
                        if registry == b"Adobe" && ordering == b"Identity" => {}
                    other => {
                        return Err(subset_error(format!(
                            "ROS of the CFF subset is not Adobe/Identity/0: {other:?}"
                        )));
                    }
                }
                cff.to_vec()
            }
        };
        if embedding == Embedding::Whole {
            return Ok((program, None));
        }
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        for gid in remapper.remapped_gids() {
            hasher.update(gid.to_be_bytes());
        }
        let digest = hasher.finalize();
        let taken: BTreeSet<String> = self
            .fonts
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index as usize)
            .filter_map(|(_, entry)| entry.live.tag.clone())
            .collect();
        let mut tag = self.tag_fault.clone().unwrap_or_else(|| tag_of(&digest));
        let mut counter = 0u32;
        while taken.contains(&tag) {
            counter += 1;
            let mut again = Sha256::new();
            again.update(digest);
            again.update(counter.to_be_bytes());
            tag = tag_of(&again.finalize());
        }
        Ok((program, Some(tag)))
    }

    fn write_type0(
        &mut self,
        c: &mut Commit<'_, '_>,
        index: u32,
        objects: FontObjects,
    ) -> Result<(), Error> {
        let base = self.base_name(index)?;
        let outlines = self.font_entry(index)?.sfnt.outlines;
        let base = match outlines {
            Outlines::Cff => format!("{base}-Identity-H"),
            Outlines::TrueType => base,
        };
        let value = dict(vec![
            ("Type", name("Font")),
            ("Subtype", name("Type0")),
            ("BaseFont", name(base)),
            ("Encoding", name("Identity-H")),
            (
                "DescendantFonts",
                Object::Array(vec![Object::Ref(objects.cid)]),
            ),
            ("ToUnicode", Object::Ref(objects.to_unicode)),
        ])?;
        c.batch
            .put(objects.type0, Put::Object(Object::Dict(value)))?;
        Ok(())
    }

    fn write_cid_font(
        &mut self,
        c: &mut Commit<'_, '_>,
        index: u32,
        objects: FontObjects,
    ) -> Result<(), Error> {
        let base = self.base_name(index)?;
        let entry = self.font_entry(index)?;
        let mut widths: BTreeMap<u16, f64> = BTreeMap::new();
        for gid in entry.live.used.keys() {
            let cid = entry
                .live
                .remapper
                .get(*gid)
                .ok_or_else(|| usage("draw.internal", "glyph without a number"))?;
            let width = entry
                .widths
                .get(gid)
                .copied()
                .ok_or_else(|| usage("draw.internal", "glyph without a width"))?;
            widths.insert(cid, width);
        }
        // `/W`: consecutive CIDs in one array `c [w1 w2 …]`.
        let mut w = Vec::new();
        let mut run: Option<(u16, Vec<Object>)> = None;
        let mut last = None;
        for (cid, width) in &widths {
            let value = num(*width)?;
            match (&mut run, last) {
                (Some((_, items)), Some(previous)) if previous + 1 == *cid => items.push(value),
                _ => {
                    if let Some((start, items)) = run.take() {
                        w.push(Object::Int(i64::from(start)));
                        w.push(Object::Array(items));
                    }
                    run = Some((*cid, vec![value]));
                }
            }
            last = Some(*cid);
        }
        if let Some((start, items)) = run {
            w.push(Object::Int(i64::from(start)));
            w.push(Object::Array(items));
        }
        let truetype = entry.sfnt.outlines == Outlines::TrueType;
        let mut pairs = vec![
            ("Type", name("Font")),
            (
                "Subtype",
                name(if truetype {
                    "CIDFontType2"
                } else {
                    "CIDFontType0"
                }),
            ),
            ("BaseFont", name(base)),
            (
                "CIDSystemInfo",
                Object::Dict(dict(vec![
                    ("Registry", Object::Str(b"Adobe".to_vec())),
                    ("Ordering", Object::Str(b"Identity".to_vec())),
                    ("Supplement", Object::Int(0)),
                ])?),
            ),
            ("FontDescriptor", Object::Ref(objects.descriptor)),
            ("W", Object::Array(w)),
        ];
        if truetype {
            pairs.push(("CIDToGIDMap", name("Identity")));
        }
        c.batch
            .put(objects.cid, Put::Object(Object::Dict(dict(pairs)?)))?;
        Ok(())
    }

    fn write_descriptor(
        &mut self,
        c: &mut Commit<'_, '_>,
        index: u32,
        objects: FontObjects,
    ) -> Result<(), Error> {
        let base = self.base_name(index)?;
        let (bytes, charmap, units, sfnt_bbox, os2, hhea, post, outlines) = {
            let entry = self.font_entry(index)?;
            (
                entry.bytes.clone(),
                entry.charmap,
                entry.units,
                entry.sfnt.bbox()?,
                entry.sfnt.os2(),
                entry.sfnt.hhea()?,
                entry.sfnt.post(),
                entry.sfnt.outlines,
            )
        };
        let scale = 1000.0 / f64::from(units);
        let (latin, h) = {
            let library = self.library()?;
            let mut face = Face::new(library, bytes.clone()).map_err(ft)?;
            face.select_charmap(charmap).map_err(ft)?;
            let mut latin = true;
            for ch in 'A'..='Z' {
                if face.char_index(u32::from(ch)).map_err(ft)? == 0 {
                    latin = false;
                }
            }
            let h = face.char_index(u32::from('H')).map_err(ft)?;
            (latin, u16::try_from(h).ok().filter(|h| *h != 0))
        };
        // `CapHeight` by `H`: the glyph is checked before loading, as for the canvas.
        let cap_top = match h {
            Some(h) => {
                self.check_glyph(index, h)?;
                let library = self.library()?;
                let mut face = Face::new(library, bytes).map_err(ft)?;
                Some(
                    face.load(u32::from(h), LoadFlags::NO_SCALE)
                        .map_err(ft)?
                        .metrics
                        .hori_bearing_y,
                )
            }
            None => None,
        };
        let (angle, fixed) = post;
        let mut flags = 0i64;
        if fixed {
            flags |= 1;
        }
        flags |= if latin { 32 } else { 4 };
        if angle != 0.0 {
            flags |= 64;
        }
        let (ascent, descent) = match os2 {
            Some(os2) => (f64::from(os2.ascender), f64::from(os2.descender)),
            None => (f64::from(hhea.0), f64::from(hhea.1)),
        };
        let cap = match (os2.and_then(|os2| os2.cap_height), cap_top) {
            (Some(cap), _) => f64::from(cap),
            (None, Some(top)) => top as f64,
            (None, None) => ascent,
        };
        let stem = os2.map_or(80.0, |os2| 10.0 + 0.244 * (f64::from(os2.weight) - 50.0));
        let bbox: Vec<f64> = sfnt_bbox.iter().map(|v| f64::from(*v) * scale).collect();
        let value = dict(vec![
            ("Type", name("FontDescriptor")),
            ("FontName", name(base)),
            ("Flags", Object::Int(flags)),
            ("FontBBox", nums(&bbox)?),
            ("ItalicAngle", num(angle)?),
            ("Ascent", num(ascent * scale)?),
            ("Descent", num(descent * scale)?),
            ("CapHeight", num(cap * scale)?),
            ("StemV", num(stem)?),
            (
                match outlines {
                    Outlines::TrueType => "FontFile2",
                    Outlines::Cff => "FontFile3",
                },
                Object::Ref(objects.file),
            ),
        ])?;
        c.batch
            .put(objects.descriptor, Put::Object(Object::Dict(value)))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parsing its own CMap: CID → character, the sizes of `beginbfchar` blocks.
    fn parse(cmap: &[u8]) -> (BTreeMap<u16, char>, Vec<usize>) {
        let text = std::str::from_utf8(cmap).unwrap();
        let mut map = BTreeMap::new();
        let mut blocks = Vec::new();
        let mut inside = false;
        for line in text.lines() {
            if let Some(count) = line.strip_suffix(" beginbfchar") {
                blocks.push(count.parse().unwrap());
                inside = true;
                continue;
            }
            if line == "endbfchar" {
                inside = false;
            }
            if !inside {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if let [cid, uni] = parts.as_slice()
                && cid.len() == 6
                && cid.starts_with('<')
                && uni.starts_with('<')
            {
                let units: Vec<u16> = uni.as_bytes()[1..uni.len() - 1]
                    .chunks(4)
                    .map(|c| u16::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
                    .collect();
                let decoded = String::from_utf16(&units).unwrap();
                let mut chars = decoded.chars();
                let ch = chars.next().unwrap();
                assert!(chars.next().is_none());
                map.insert(u16::from_str_radix(&cid[1..5], 16).unwrap(), ch);
            }
        }
        (map, blocks)
    }

    #[test]
    fn to_unicode_round_trip_and_blocks() {
        let mut map = BTreeMap::new();
        for (i, ch) in ('A'..='Z').chain('а'..='я').cycle().take(250).enumerate() {
            map.insert(i as u16 + 1, ch);
        }
        map.insert(251, '\u{1F600}');
        map.insert(252, '\u{10FFFF}');
        let cmap = to_unicode(&map);
        let (back, blocks) = parse(&cmap);
        assert_eq!(back, map);
        assert_eq!(blocks, [100, 100, 52]);
        let text = String::from_utf8(cmap).unwrap();
        assert!(text.contains("<00FB> <D83DDE00>"), "{text}");
        assert!(text.contains("<00FC> <DBFFDFFF>"), "{text}");
    }
}
