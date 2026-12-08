//! Text on the canvas and text as curves (brief S1-27, R17, R19). The text codes are the operand
//! `Operand::Codes`: at the place of a code is the original glyph number, the new number (CID) is
//! written by the commit at the same place (R17).
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use ifpdf_cos::write::content::{CODES_PER_LINE, Operand};
use ifpdf_freetype::{Face, LoadFlags, Segment as FtSegment};

use crate::canvas::{Canvas, Res};
use crate::draw::Paint;
use crate::error::{Error, finite, limit, usage};
use crate::font::{Embedding, FontId, ft};
use crate::geom::{Affine, FillRule, Line, Path};

/// Text rendering mode (`Tr`, §9.3.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Render {
    Fill,
    Stroke,
    FillStroke,
    Invisible,
    Clip,
}

impl Render {
    fn code(self) -> i64 {
        match self {
            Render::Fill => 0,
            Render::Stroke => 1,
            Render::FillStroke => 2,
            Render::Invisible => 3,
            Render::Clip => 7,
        }
    }
}

/// A text line: font and size, origin and matrix (`Tm` = the linear part of `matrix`,
/// the offset is `matrix` plus `origin`), characters, character spacing (`Tc`), mode and
/// colours (those the mode needs are mandatory).
#[derive(Clone, Debug, PartialEq)]
pub struct Text<'a> {
    pub font: FontId,
    pub size: f64,
    pub origin: (f64, f64),
    pub matrix: Affine,
    pub chars: &'a str,
    pub char_spacing: f64,
    pub render: Render,
    pub fill: Option<Paint>,
    pub stroke: Option<(Line, Paint)>,
}

/// The place of codes in a drawing: the font, the byte of the first code, the characters in code
/// order.
#[derive(Clone, Debug)]
pub(crate) struct Site {
    pub(crate) font: u32,
    pub(crate) at: usize,
    pub(crate) chars: Vec<char>,
}

/// Codes in one `Tj`: a content string ≤ 32,767 bytes (Annex C), two bytes per code.
const CODES_PER_SHOW: usize = 16_383;

impl Text<'_> {
    fn check(&self) -> Result<(), Error> {
        finite(self.size, "font size")?;
        finite(self.char_spacing, "character spacing")?;
        finite(self.origin.0, "text start")?;
        finite(self.origin.1, "text start")?;
        self.matrix.check("text matrix")?;
        let fill = matches!(self.render, Render::Fill | Render::FillStroke);
        let stroke = matches!(self.render, Render::Stroke | Render::FillStroke);
        if (fill && self.fill.is_none()) || (stroke && self.stroke.is_none()) {
            return Err(usage(
                "draw.text_render",
                format!("mode {:?} lacks a fill or stroke colour", self.render),
            ));
        }
        if let Some((line, _)) = &self.stroke {
            line.check()?;
        }
        Ok(())
    }

    /// The text matrix `Tm`.
    fn tm(&self) -> [f64; 6] {
        let m = self.matrix.0;
        [
            m[0],
            m[1],
            m[2],
            m[3],
            m[4] + self.origin.0,
            m[5] + self.origin.1,
        ]
    }
}

fn hex(value: u16) -> [u8; 4] {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let digit = |shift: u16| {
        DIGITS
            .get(usize::from((value >> shift) & 15))
            .copied()
            .unwrap_or(b'0')
    };
    [digit(12), digit(8), digit(4), digit(0)]
}

/// The byte of code `i` of a `Tj` string started at `at` (R17): `at + 1 + 4i + ⌊i/60⌋`.
pub(crate) fn code_at(at: usize, i: usize) -> usize {
    at + 1 + 4 * i + i / CODES_PER_LINE
}

pub(crate) fn write_code(ops: &mut [u8], at: usize, value: u16) -> Result<(), Error> {
    let slot = ops
        .get_mut(at..at + 4)
        .ok_or_else(|| usage("draw.internal", "code place is outside the drawing"))?;
    slot.copy_from_slice(&hex(value));
    Ok(())
}

pub(crate) fn read_code(ops: &[u8], at: usize) -> Result<u16, Error> {
    let slot = ops
        .get(at..at + 4)
        .ok_or_else(|| usage("draw.internal", "code place is outside the drawing"))?;
    let text = std::str::from_utf8(slot).map_err(|_| usage("draw.internal", "code is not hex"))?;
    u16::from_str_radix(text, 16).map_err(|_| usage("draw.internal", "code is not hex"))
}

impl Canvas<'_> {
    /// Text (R19): `BT /Fn size Tf Tc Tr Tm <codes> Tj ET`. A font with an embedding ban
    /// (R20) gives curves and `draw.font_license` (one per font in a commit).
    pub fn text(&mut self, text: &Text<'_>) -> Result<(), Error> {
        text.check()?;
        let index = self.draw.own_font(text.font)?;
        let embedding = self.draw.font_entry(index)?.embedding;
        if embedding == Embedding::Outlines {
            self.outlined(text, index)?;
            // The warning is at the commit, one per font (diff review of part 2, item 7).
            self.licensed.insert(index);
            return Ok(());
        }
        let glyphs = self.draw.glyphs(index, text.chars)?;
        let chars: Vec<char> = text.chars.chars().collect();
        if let Some(paint) = &text.fill {
            self.check_paint(paint)?;
        }
        if let Some((_, paint)) = &text.stroke {
            self.check_paint(paint)?;
        }
        if let Some(paint) = &text.fill {
            self.paint(paint, false)?;
        }
        if let Some((line, paint)) = &text.stroke {
            self.line(line)?;
            self.paint(paint, true)?;
        }
        let key = self.name(Res::Font(index));
        self.emit(&[], "BT")?;
        self.emit(&[Operand::Name(&key), Operand::Num(text.size)], "Tf")?;
        self.emit(&[Operand::Num(text.char_spacing)], "Tc")?;
        self.emit(&[Operand::Int(text.render.code())], "Tr")?;
        let tm: Vec<Operand<'_>> = text.tm().iter().map(|v| Operand::Num(*v)).collect();
        self.emit(&tm, "Tm")?;
        let codes: Vec<u16> = glyphs.iter().map(|(gid, _)| *gid).collect();
        for (codes, chars) in codes
            .chunks(CODES_PER_SHOW)
            .zip(chars.chunks(CODES_PER_SHOW))
        {
            let at = self.ops_len();
            self.emit(&[Operand::Codes(codes)], "Tj")?;
            self.sites.push(crate::text::Site {
                font: index,
                at,
                chars: chars.to_vec(),
            });
        }
        self.emit(&[], "ET")
    }

    /// Text as curves (R19): FreeType outlines (`NO_SCALE`), one path per call,
    /// nonzero rule; the font is not embedded in the document.
    pub fn text_outlined(&mut self, text: &Text<'_>) -> Result<(), Error> {
        text.check()?;
        let index = self.draw.own_font(text.font)?;
        self.outlined(text, index)
    }

    fn outlined(&mut self, text: &Text<'_>, index: u32) -> Result<(), Error> {
        let glyphs = self.draw.glyphs(index, text.chars)?;
        let (bytes, units) = {
            let entry = self.draw.font_entry(index)?;
            (entry.bytes.clone(), entry.units)
        };
        let budget = self.draw.limits.outline_segments;
        let scale = text.size / f64::from(units);
        let tm = Affine(text.tm());
        let mut path = Path::new();
        let mut segments = 0usize;
        let mut loads = 0usize;
        {
            let library = self.draw.library()?;
            let mut face = Face::new(library, bytes).map_err(ft)?;
            // The outline once per glyph per call (re-review of the edits of part 2, item 3): the
            // first load of a composite glyph at the reference limit takes up to a second.
            let mut outlines: BTreeMap<u16, Vec<FtSegment>> = BTreeMap::new();
            let mut pen = 0.0;
            for (gid, width) in &glyphs {
                let outline = match outlines.entry(*gid) {
                    Entry::Occupied(known) => known.into_mut(),
                    Entry::Vacant(slot) => {
                        face.load(u32::from(*gid), LoadFlags::NO_SCALE)
                            .map_err(ft)?;
                        loads += 1;
                        slot.insert(face.outline().unwrap_or_default())
                    }
                };
                segments += outline.len();
                if segments > budget {
                    return Err(limit(
                        "draw.outline_segments",
                        format!("contour segments exceed {budget}"),
                    ));
                }
                let at = |p: [i64; 2]| {
                    let (x, y) = (pen + p[0] as f64 * scale, p[1] as f64 * scale);
                    tm.apply(x, y)
                };
                let mut open = false;
                let mut current = (0.0, 0.0);
                for segment in outline.iter() {
                    match *segment {
                        FtSegment::Move(p) => {
                            if open {
                                path.close();
                            }
                            let (x, y) = at(p);
                            path.move_to(x, y);
                            current = (p[0] as f64, p[1] as f64);
                            open = true;
                        }
                        FtSegment::Line(p) => {
                            let (x, y) = at(p);
                            path.line_to(x, y);
                            current = (p[0] as f64, p[1] as f64);
                        }
                        FtSegment::Conic(q, p) => {
                            // Quadratic → cubic exactly: c₁ = p₀ + ⅔(q − p₀), c₂ = p₂ + ⅔(q − p₂).
                            let (qx, qy) = (q[0] as f64, q[1] as f64);
                            let (px, py) = (p[0] as f64, p[1] as f64);
                            let c1 = (
                                current.0 + 2.0 / 3.0 * (qx - current.0),
                                current.1 + 2.0 / 3.0 * (qy - current.1),
                            );
                            let c2 = (px + 2.0 / 3.0 * (qx - px), py + 2.0 / 3.0 * (qy - py));
                            let to = |(x, y): (f64, f64)| tm.apply(pen + x * scale, y * scale);
                            let (x1, y1) = to(c1);
                            let (x2, y2) = to(c2);
                            let (x3, y3) = to((px, py));
                            path.curve_to(x1, y1, x2, y2, x3, y3);
                            current = (px, py);
                        }
                        FtSegment::Cubic(a, b, p) => {
                            let (x1, y1) = at(a);
                            let (x2, y2) = at(b);
                            let (x3, y3) = at(p);
                            path.curve_to(x1, y1, x2, y2, x3, y3);
                            current = (p[0] as f64, p[1] as f64);
                        }
                    }
                }
                if open {
                    path.close();
                }
                pen += width * text.size / 1000.0 + text.char_spacing;
            }
        }
        self.draw.outline_loads += loads;
        if path.segments().is_empty() || text.render == Render::Invisible {
            return Ok(());
        }
        match text.render {
            Render::Fill => {
                let paint = text
                    .fill
                    .as_ref()
                    .ok_or_else(|| usage("draw.text_render", "no fill"))?;
                self.fill(&path, FillRule::NonZero, paint)
            }
            Render::Stroke => {
                let (line, paint) = text
                    .stroke
                    .as_ref()
                    .ok_or_else(|| usage("draw.text_render", "no stroke"))?;
                self.stroke(&path, line, paint)
            }
            Render::FillStroke => {
                let paint = text
                    .fill
                    .as_ref()
                    .ok_or_else(|| usage("draw.text_render", "no fill"))?;
                let (line, stroke) = text
                    .stroke
                    .as_ref()
                    .ok_or_else(|| usage("draw.text_render", "no stroke"))?;
                self.fill_stroke(&path, FillRule::NonZero, paint, line, stroke)
            }
            Render::Clip => self.clip(&path, FillRule::NonZero),
            Render::Invisible => Ok(()),
        }
    }
}
