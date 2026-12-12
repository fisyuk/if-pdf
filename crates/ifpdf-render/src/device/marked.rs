//! The answer of the render device to [`ifpdf_content::Sink::marked`] (S1-171 P2,
//! `docs/tasks/S1-171/design.md` "Text piece: model → run", step 2): the box that glyph images
//! mark in the space of [`ifpdf_content::MARK_DPI`], drawn by the device's own glyph placement
//! (`Fonts::glyph`, a bitmap at an integer origin or an outline).
use std::sync::Arc;

use ifpdf_content::{Font, Glyph};
use ifpdf_font::{GlyphBitmap, GlyphImage, Seg};

/// The fonts of the marked-box query: its own font memory, made at the first query (a page
/// without the text of own appearances never makes it).
pub(crate) struct Marks<'d> {
    doc: &'d ifpdf_model::Document,
    library: Option<&'d ifpdf_font::Library>,
    limits: ifpdf_font::Limits,
    fonts: Option<ifpdf_font::Fonts<'d, 'd>>,
}

impl<'d> Marks<'d> {
    pub(crate) fn new(
        doc: &'d ifpdf_model::Document,
        library: Option<&'d ifpdf_font::Library>,
        limits: ifpdf_font::Limits,
    ) -> Marks<'d> {
        Marks {
            doc,
            library,
            limits,
            fonts: None,
        }
    }

    /// The union of the boxes the glyphs mark, `[x0, y0, x1, y1]` in pixels of the measuring
    /// space; `None`: no library, a font refusal, a glyph without a position, or nothing marked.
    pub(crate) fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        if self.fonts.is_none() {
            let library = self.library?;
            self.fonts = Some(ifpdf_font::Fonts::new(self.doc, library, &self.limits).ok()?);
        }
        let fonts = self.fonts.as_mut()?;
        let res = ifpdf_font::Resolution([ifpdf_content::MARK_DPI; 2]);
        let mut union: Option<[f64; 4]> = None;
        for glyph in glyphs {
            let gs = glyph.gs?;
            let image = fonts.glyph(font, glyph.code, gs.matrix, res).ok()?;
            let [ox, oy] = gs.origin.map(|c| c.saturating_add(128) >> 8);
            let found = match &image {
                GlyphImage::Empty => None,
                GlyphImage::Bitmap(b) => bitmap_box(b, ox, oy),
                GlyphImage::Outline(segments) => outline_box(segments, ox, oy),
            };
            if let Some([x0, y0, x1, y1]) = found {
                union = Some(match union {
                    None => [x0, y0, x1, y1],
                    Some(u) => [u[0].min(x0), u[1].min(y0), u[2].max(x1), u[3].max(y1)],
                });
            }
        }
        union
    }
}

/// The box of the set pixels of a bitmap at the integer origin (ox, oy), as the device places it
/// (`device/text.rs`: an uncached glyph shifts the edge n ≤ −1 by +1).
fn bitmap_box(b: &GlyphBitmap, ox: i64, oy: i64) -> Option<[f64; 4]> {
    let quirk = |n: i64| if !b.cached && n <= -1 { n + 1 } else { n };
    let left = quirk(ox + i64::from(b.x));
    let top = quirk(oy + i64::from(b.y));
    let (mut c0, mut r0, mut c1, mut r1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for row in 0..b.rows {
        let start = (row as usize).checked_mul(b.pitch as usize)?;
        let line = b.bits.get(start..start.checked_add(b.pitch as usize)?)?;
        for column in 0..b.width {
            let byte = line.get((column / 8) as usize)?;
            if byte & (0x80 >> (column % 8)) != 0 {
                c0 = c0.min(column);
                c1 = c1.max(column + 1);
                r0 = r0.min(row);
                r1 = r1.max(row + 1);
            }
        }
    }
    if c0 == u32::MAX {
        return None;
    }
    Some([
        (left + i64::from(c0)) as f64,
        (top + i64::from(r0)) as f64,
        (left + i64::from(c1)) as f64,
        (top + i64::from(r1)) as f64,
    ])
}

/// The box of an outline (24.8, relative to the integer origin (ox, oy)): its end points and the
/// extremes of its curves.
fn outline_box(segments: &[Seg], ox: i64, oy: i64) -> Option<[f64; 4]> {
    let mut union: Option<[f64; 4]> = None;
    let mut add = |x: f64, y: f64| {
        union = Some(match union {
            None => [x, y, x, y],
            Some(u) => [u[0].min(x), u[1].min(y), u[2].max(x), u[3].max(y)],
        });
    };
    let mut current = [0.0f64; 2];
    let point = |p: &[i64; 2]| [p[0] as f64, p[1] as f64];
    for segment in segments {
        match segment {
            Seg::Move(p) | Seg::Line(p) => {
                current = point(p);
                add(current[0], current[1]);
            }
            Seg::Cubic(a, b, c) => {
                let ([x1, y1], [x2, y2], [x3, y3]) = (point(a), point(b), point(c));
                let [x0, y0] = current;
                add(x3, y3);
                let xs = extremes(x0, x1, x2, x3);
                let ys = extremes(y0, y1, y2, y3);
                for t in xs.into_iter().chain(ys).flatten() {
                    add(cubic(x0, x1, x2, x3, t), cubic(y0, y1, y2, y3, t));
                }
                current = [x3, y3];
            }
        }
    }
    let [x0, y0, x1, y1] = union?;
    let at = |v: f64, o: i64| v / 256.0 + o as f64;
    Some([at(x0, ox), at(y0, oy), at(x1, ox), at(y1, oy)])
}

/// The value at `t` of the cubic with the coefficients p0…p3.
fn cubic(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

/// The parameters in (0, 1) where the cubic p0…p3 has a zero derivative.
fn extremes(p0: f64, p1: f64, p2: f64, p3: f64) -> [Option<f64>; 2] {
    // B'(t)/3 = a t² + b t + c.
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = 2.0 * (p0 - 2.0 * p1 + p2);
    let c = p1 - p0;
    let inside = |t: f64| (t > 0.0 && t < 1.0).then_some(t);
    if a.abs() < 1e-12 {
        return [(b.abs() > 1e-12).then(|| -c / b).and_then(inside), None];
    }
    let d = b * b - 4.0 * a * c;
    if d < 0.0 {
        return [None, None];
    }
    let r = d.sqrt();
    [inside((-b + r) / (2.0 * a)), inside((-b - r) / (2.0 * a))]
}
