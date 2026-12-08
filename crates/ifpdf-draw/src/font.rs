//! The fonts of the registry (brief S1-27, R16, R20): sfnt reassembly, a Unicode `cmap`, widths by
//! FreeType (`NO_SCALE`), the embedding rights `OS/2.fsType`. A FreeType face is opened per call:
//! `Face<'l>` borrows the `Library` that `Draw` holds.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::ObjId;
use ifpdf_freetype::{Face, Format, Library, LoadFlags};
use sha2::{Digest, Sha256};

use crate::draw::Draw;
use crate::error::{Error, ErrorKind, limit, usage};
use crate::sfnt::{Outlines, Sfnt, input};

/// A registry font.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct FontId {
    pub(crate) draw: u64,
    pub(crate) index: u32,
}

/// How a font gets into the document (R20).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Embedding {
    /// A subset with a tag.
    Subset,
    /// The whole font (`fsType` 0x0100, 'no subsetting').
    Whole,
    /// Not embedded: the text goes as curves (a ban or 'bitmap only').
    Outlines,
}

/// Result of registering a font.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontInfo {
    pub id: FontId,
    pub embedding: Embedding,
}

/// The font objects in the document.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FontObjects {
    pub(crate) type0: ObjId,
    pub(crate) cid: ObjId,
    pub(crate) descriptor: ObjId,
    pub(crate) file: ObjId,
    pub(crate) to_unicode: ObjId,
}

/// The mutable font state: a snapshot is a copy (commit rollback, R23).
#[derive(Clone, Debug)]
pub(crate) struct FontLive {
    pub(crate) remapper: subsetter::GlyphRemapper,
    /// The used glyphs: original number → the smallest character (R18).
    pub(crate) used: BTreeMap<u16, char>,
    pub(crate) objects: Option<FontObjects>,
    /// Written: the number of used ones and the `ToUnicode` mapping (new number → character).
    pub(crate) written: Option<(usize, BTreeMap<u16, char>)>,
    /// The font program is written (`Whole` — once).
    pub(crate) program: bool,
    pub(crate) tag: Option<String>,
    /// The warning `draw.font_fstype` has not been issued yet.
    pub(crate) fstype_note: Option<String>,
}

/// The registry's font.
#[derive(Debug)]
pub(crate) struct FontEntry {
    pub(crate) sfnt: Sfnt,
    pub(crate) bytes: Arc<[u8]>,
    pub(crate) embedding: Embedding,
    pub(crate) units: u16,
    pub(crate) glyphs: u16,
    pub(crate) charmap: usize,
    pub(crate) name: String,
    /// The glyph width × 1000 / `unitsPerEm` (R16), as needed.
    pub(crate) widths: BTreeMap<u16, f64>,
    /// The expanded composite glyphs checked before loading FreeType: glyph → (E, d)
    /// (`Sfnt::check_expanded`).
    pub(crate) expanded: BTreeMap<u16, (u64, usize)>,
    pub(crate) live: FontLive,
}

/// The embedding right by `OS/2.fsType` (R20) and the note `draw.font_fstype`.
pub(crate) fn embedding_of(sfnt: &Sfnt) -> (Embedding, Option<String>) {
    let Some((version, fs)) = sfnt.fs_type() else {
        return (Embedding::Subset, None);
    };
    let field = fs & 0x000F;
    let rights = fs & 0x000E;
    let wide = version >= 2;
    if rights == 2 || (wide && fs & 0x0200 != 0) {
        return (Embedding::Outlines, None);
    }
    let note = (!matches!(field, 0 | 4 | 8))
        .then(|| format!("fsType permission subfield = {field} is outside 0, 2, 4, 8"));
    if wide && fs & 0x0100 != 0 {
        return (Embedding::Whole, note);
    }
    (Embedding::Subset, note)
}

/// A Unicode `cmap`: (3,10), then (3,1), then (0,x).
fn unicode_charmap(face: &Face<'_>) -> Option<usize> {
    let maps = face.charmaps();
    let find = |test: &dyn Fn(u16, u16) -> bool| {
        maps.iter()
            .position(|map| test(map.platform_id, map.encoding_id))
    };
    find(&|p, e| p == 3 && e == 10)
        .or_else(|| find(&|p, e| p == 3 && e == 1))
        .or_else(|| find(&|p, _| p == 0))
}

pub(crate) fn ft(error: ifpdf_freetype::Error) -> Error {
    match error.kind {
        ifpdf_freetype::ErrorKind::Limit => limit("draw.font_limit", error.to_string()),
        _ => Error::new(ErrorKind::Input, "draw.font", error.to_string()),
    }
}

impl Draw {
    /// The FreeType library: created at the first font (R16).
    pub(crate) fn library(&mut self) -> Result<&Library, Error> {
        if self.library.is_none() {
            let limits = ifpdf_freetype::Limits {
                program_bytes: self.limits.font_bytes,
                ..ifpdf_freetype::Limits::default()
            };
            self.library = Some(Library::new(&limits).map_err(ft)?);
        }
        self.library
            .as_ref()
            .ok_or_else(|| usage("draw.internal", "no FreeType library"))
    }

    /// Registers a font (R16, R20): an sfnt with `glyf` or `CFF `, a collection member by
    /// number. The same bytes and number give the same `FontId`.
    pub fn font(&mut self, bytes: Arc<[u8]>, index: u32) -> Result<FontInfo, Error> {
        let sfnt = Sfnt::rebuild(&bytes, index, &self.limits)?;
        // The key is the SHA-256 of the reassembled bytes (R4); a match is checked by bytes.
        let key: [u8; 32] = Sha256::digest(&sfnt.bytes).into();
        if let Some(&known) = self.font_keys.get(&key)
            && let Some(entry) = self.fonts.get(known as usize)
            && entry.bytes == sfnt.bytes
        {
            return Ok(FontInfo {
                id: FontId {
                    draw: self.id,
                    index: known,
                },
                embedding: entry.embedding,
            });
        }
        let rebuilt = sfnt.bytes.clone();
        let units = sfnt.units_per_em()?;
        let glyphs = sfnt.num_glyphs()?;
        if usize::from(glyphs) > self.limits.glyphs_per_font {
            return Err(limit(
                "draw.glyphs_per_font",
                format!("glyphs {glyphs}, limit {}", self.limits.glyphs_per_font),
            ));
        }
        let library = self.library()?;
        let face = Face::new(library, rebuilt.clone()).map_err(ft)?;
        let expected = match sfnt.outlines {
            Outlines::TrueType => Format::TrueType,
            Outlines::Cff => Format::Cff,
        };
        if face.format() != expected {
            return Err(input(format!(
                "FreeType reads the font as {:?}, expected {expected:?}",
                face.format()
            )));
        }
        let charmap = unicode_charmap(&face).ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                "draw.font_unsupported",
                "no Unicode cmap (3,1), (3,10) or (0,x)",
            )
        })?;
        drop(face);
        let (embedding, fstype_note) = embedding_of(&sfnt);
        let mut remapper = subsetter::GlyphRemapper::new();
        if embedding == Embedding::Whole {
            for gid in 0..glyphs {
                remapper.remap(gid);
            }
        }
        let index = u32::try_from(self.fonts.len())
            .map_err(|_| limit("draw.fonts", "font number is outside u32"))?;
        self.font_keys.insert(key, index);
        let name = sfnt.postscript_name();
        self.fonts.push(FontEntry {
            sfnt,
            bytes: rebuilt,
            embedding,
            units,
            glyphs,
            charmap,
            name,
            widths: BTreeMap::new(),
            expanded: BTreeMap::new(),
            live: FontLive {
                remapper,
                used: BTreeMap::new(),
                objects: None,
                written: None,
                program: false,
                tag: None,
                fstype_note,
            },
        });
        Ok(FontInfo {
            id: FontId {
                draw: self.id,
                index,
            },
            embedding,
        })
    }

    pub(crate) fn own_font(&self, id: FontId) -> Result<u32, Error> {
        if id.draw != self.id || id.index as usize >= self.fonts.len() {
            return Err(usage("draw.wrong_draw", "font of another registry"));
        }
        Ok(id.index)
    }

    pub(crate) fn font_entry(&self, index: u32) -> Result<&FontEntry, Error> {
        self.fonts
            .get(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "font of another registry"))
    }

    pub(crate) fn font_entry_mut(&mut self, index: u32) -> Result<&mut FontEntry, Error> {
        self.fonts
            .get_mut(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "font of another registry"))
    }

    /// Glyphs of the characters of a string (Unicode `cmap`) and their widths × 1000/`unitsPerEm`;
    /// a missing
    /// glyph gives `draw.glyph_missing` with a list of characters.
    pub(crate) fn glyphs(&mut self, index: u32, text: &str) -> Result<Vec<(u16, f64)>, Error> {
        let chars = text.chars().count();
        if chars > self.limits.text_chars {
            return Err(limit(
                "draw.text_chars",
                format!("characters {chars}, limit {}", self.limits.text_chars),
            ));
        }
        self.library()?;
        let limits = self.limits;
        // The registry fields separately: the face borrows the library, the glyph check — the font
        // record.
        let library = self
            .library
            .as_ref()
            .ok_or_else(|| usage("draw.internal", "no FreeType library"))?;
        let entry = self
            .fonts
            .get_mut(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "font of another registry"))?;
        let units = entry.units;
        let mut face = Face::new(library, entry.bytes.clone()).map_err(ft)?;
        face.select_charmap(entry.charmap).map_err(ft)?;
        let mut out = Vec::with_capacity(chars);
        let mut missing = BTreeSet::new();
        let mut fresh = BTreeMap::new();
        for ch in text.chars() {
            let gid = face.char_index(u32::from(ch)).map_err(ft)?;
            let Ok(gid) = u16::try_from(gid) else {
                return Err(input(format!("glyph number {gid} is outside u16")));
            };
            if gid == 0 {
                missing.insert(ch);
                continue;
            }
            let width = match entry.widths.get(&gid).or_else(|| fresh.get(&gid)) {
                Some(width) => *width,
                None => {
                    // Before loading: FreeType expands a composite glyph without remembering.
                    entry
                        .sfnt
                        .check_expanded(gid, &mut entry.expanded, &limits)?;
                    let loaded = face.load(u32::from(gid), LoadFlags::NO_SCALE).map_err(ft)?;
                    let width = loaded.metrics.hori_advance as f64 * 1000.0 / f64::from(units);
                    fresh.insert(gid, width);
                    width
                }
            };
            out.push((gid, width));
        }
        drop(face);
        if !missing.is_empty() {
            let list: String = missing.iter().collect();
            return Err(usage(
                "draw.glyph_missing",
                format!("the font has no glyphs for the characters '{list}'"),
            ));
        }
        entry.widths.extend(fresh);
        Ok(out)
    }

    /// Glyph `gid` of font `index` is expanded within limits (`Sfnt::check_expanded`)
    /// before the first FreeType load.
    pub(crate) fn check_glyph(&mut self, index: u32, gid: u16) -> Result<(), Error> {
        let limits = self.limits;
        let entry = self.font_entry_mut(index)?;
        entry.sfnt.check_expanded(gid, &mut entry.expanded, &limits)
    }

    /// Width of a string (R16): Σ (width × size/1000 + `char_spacing`), the same numbers as
    /// in `/W`.
    pub fn measure(
        &mut self,
        font: FontId,
        size: f64,
        text: &str,
        char_spacing: f64,
    ) -> Result<f64, Error> {
        let index = self.own_font(font)?;
        crate::error::finite(size, "font size")?;
        crate::error::finite(char_spacing, "character spacing")?;
        let glyphs = self.glyphs(index, text)?;
        Ok(glyphs
            .iter()
            .map(|(_, width)| width * size / 1000.0 + char_spacing)
            .sum())
    }
}
