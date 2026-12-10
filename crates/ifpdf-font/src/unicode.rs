//! The Unicode of a glyph for text extraction (brief S1-77, `design.md` §2; ISO 32000-2
//! §9.10.2, in this priority): U1 the font's `/ToUnicode`; U2 the glyph name of a simple font by
//! the Adobe Glyph List, or U3 the CID's value in a known collection for Type0; U4 the character
//! code, truncated to 16 bits. A lone surrogate (U1) or a surrogate code (U4) gives U+FFFD with a
//! `pdf.content` warning once per font and page (D3); the `pdf.gs_reading` warnings of a
//! `/ToUnicode` come once per stream and page, with the stream as their object (decision 14).
use std::sync::Arc;

use ifpdf_content::{Font, FontKind, Glyph, cmap::ToUnicode};
use ifpdf_model::{ObjId, Object, Value, Warning};

use crate::info::{self, EncodingSpec};
use crate::select::{Selector, Slot};
use crate::{Fonts, Refusal, agl, cidtable, key_of};

/// Which step of the chain gave the Unicode of a glyph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    /// U1: `/ToUnicode`.
    ToUnicode,
    /// U2: the glyph name.
    Name,
    /// U3: the CID's value in its collection.
    Collection,
    /// U4: the character code.
    Code,
}

/// The FontBBox of the program a font is drawn with (brief S1-77, decision 10): the box in
/// program units and the matrix to text space (the FontMatrix; TrueType 1/upem).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontBox {
    pub bbox: [f64; 4],
    pub matrix: [f64; 6],
}

/// The text state of a font on the page.
pub(crate) struct TextFont {
    /// Holds the `Arc` so that the address key does not go to another font.
    _font: Arc<Font>,
    tounicode: Option<Arc<ToUnicode>>,
    /// The D3 warning was given.
    replaced: bool,
}

const D3: &str = "Unicode of a glyph: a lone surrogate (a ToUnicode destination or a character \
    code without another source) is written as U+FFFD; a surrogate is not a Unicode scalar value \
    and no encoding form allows it alone (Unicode §3.9, RFC 3629 §3); Ghostscript 10.08 writes \
    the surrogate";

impl Fonts<'_, '_> {
    /// The Unicode scalars of `glyph` of `font`, appended to `out`, and the step that gave them.
    pub fn unicode(
        &mut self,
        font: &Arc<Font>,
        glyph: &Glyph,
        out: &mut Vec<char>,
    ) -> Result<Source, Refusal> {
        let key = key_of(font);
        if !self.text.contains_key(&key) {
            let tounicode = self.text_tounicode(font)?;
            self.text.insert(
                key,
                TextFont {
                    _font: font.clone(),
                    tounicode,
                    replaced: false,
                },
            );
        }
        let map = self.text.get(&key).and_then(|t| t.tounicode.clone());
        if let Some(map) = map
            && let Some(replaced) = map.text(usize::from(glyph.len), glyph.raw, out)
        {
            if replaced {
                self.replaced(font);
            }
            return Ok(Source::ToUnicode);
        }
        if font.kind == FontKind::Type0 {
            if let Some(c) = self.collection(font, glyph.code) {
                out.push(c);
                return Ok(Source::Collection);
            }
        } else if let Some(name) = self.text_name(font, glyph.code)?
            && let Some(values) = agl::text(&name)
        {
            out.extend(values);
            return Ok(Source::Name);
        }
        match char::from_u32((glyph.raw & 0xFFFF) as u32) {
            Some(c) => out.push(c),
            None => {
                out.push(char::REPLACEMENT_CHARACTER);
                self.replaced(font);
            }
        }
        Ok(Source::Code)
    }

    /// The warnings of the Unicode chain since the last call: the `pdf.gs_reading` warnings of
    /// each `/ToUnicode` once per page, the D3 warning once per font and page.
    pub fn text_warnings(&mut self) -> Vec<Warning> {
        std::mem::take(&mut self.text_notes)
    }

    /// The FontBBox of the program the font is drawn with: the substitute's for a non-embedded
    /// font, `/FontBBox` with `/FontMatrix` for Type 3; `None` if there is none.
    pub fn font_box(&mut self, font: &Arc<Font>) -> Option<FontBox> {
        if let Some(t3) = &font.type3 {
            let bbox = info::get(self.doc, &font.value, b"FontBBox").ok()??;
            let nums: Vec<f64> = (0..4)
                .filter_map(|i| {
                    let item = info::resolve(self.doc, bbox.item(i)?).ok()??;
                    match item.object()? {
                        Object::Int(n) => Some(*n as f64),
                        Object::Real(r) => Some(r.value()),
                        _ => None,
                    }
                })
                .collect();
            let [a, b, c, d] = nums.as_slice() else {
                return None;
            };
            return Some(FontBox {
                bbox: [*a, *b, *c, *d],
                matrix: t3.matrix,
            });
        }
        let program = self.program(font).ok()?;
        let key = key_of(font);
        self.face(key).ok()?;
        let face = &self.faces.get(&key)?.face;
        let [x0, y0, x1, y1] = face.bbox();
        let matrix = match program.format {
            crate::Format::TrueType => {
                let s = 1.0 / f64::from(face.units_per_em().max(1));
                [s, 0.0, 0.0, s, 0.0, 0.0]
            }
            _ => program.matrix,
        };
        Some(FontBox {
            bbox: [x0 as f64, y0 as f64, x1 as f64, y1 as f64],
            matrix,
        })
    }

    /// The name of the embedded program a simple font is drawn with (brief S1-129, D2): a Type 1
    /// by its `/FontName` literal, a bare or OpenType-wrapped CFF by its Name INDEX entry 0, as
    /// bytes. `None` for Type 0 and Type 3, for TrueType outlines, for a program with
    /// [`Program::substitute`](crate::Program::substitute) set and for a program without a
    /// readable name. Read once per font with the program.
    pub fn program_name(&mut self, font: &Arc<Font>) -> Option<Vec<u8>> {
        if font.kind == FontKind::Type0 {
            return None;
        }
        self.state(font);
        let state = self.states.get(&key_of(font))?;
        if state.outcome.as_ref().ok()?.substitute.is_some() {
            return None;
        }
        state.name.clone()
    }

    /// The `/ToUnicode` of any font kind for the text path: the memo and the meter of the render
    /// path; its warnings once per stream and page.
    fn text_tounicode(&mut self, font: &Arc<Font>) -> Result<Option<Arc<ToUnicode>>, Refusal> {
        let budget = self.limits.freetype.program_bytes;
        let map = info::tounicode(
            self.doc,
            &font.value,
            budget,
            &mut self.memo,
            &mut self.meter,
        )?;
        if let Some(map) = &map
            && let Some(id) = ref_id(font.value.key(b"ToUnicode"))
            && self.text_streams.insert(id)
        {
            for w in map.warnings() {
                let mut w = w.clone();
                w.object = Some(id);
                self.text_notes.push(w);
            }
        }
        Ok(map)
    }

    /// The D3 warning, once per font and page; its object is the font dictionary.
    fn replaced(&mut self, font: &Arc<Font>) {
        if let Some(t) = self.text.get_mut(&key_of(font))
            && !t.replaced
        {
            t.replaced = true;
            self.text_notes.push(Warning {
                code: "pdf.content",
                text: D3.to_string(),
                object: font.object(),
                offset: None,
            });
        }
    }

    /// U3: the first value of the CID's Unicode list in the descendant's collection.
    fn collection(&mut self, font: &Arc<Font>, cid: u32) -> Option<char> {
        self.state(font);
        let state = self.states.get(&key_of(font))?;
        let ordering = state.info.as_ref()?.cid.as_ref()?.ordering.as_deref()?;
        let lists = cidtable::lists(ordering)?;
        char::from_u32(*lists.get(cid)?.first()?)
    }

    /// U2: the glyph name of a code of a simple font, the one glyph selection uses (Type 3: its
    /// `/Encoding`).
    fn text_name(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Vec<u8>>, Refusal> {
        let at = usize::try_from(code).unwrap_or(usize::MAX);
        if font.type3.is_some() {
            let spec = info::encoding(self.doc, &font.value, &mut self.memo, &mut self.meter)?;
            return Ok(spec_name(&spec, at));
        }
        self.state(font);
        let Some(state) = self.states.get(&key_of(font)) else {
            return Ok(None);
        };
        Ok(match &state.selector {
            Some(Selector::Simple { slots, .. }) => match slots.get(at) {
                Some(Slot::Name(n)) => Some(n.clone()),
                _ => {
                    let gid = self.pick_glyph(font, code).ok().map(|p| p.gid);
                    gid.and_then(|g| self.glyph_name(font, g))
                        .map(String::into_bytes)
                }
            },
            Some(Selector::TrueType { names, .. }) => names.get(at).cloned().flatten(),
            _ => None,
        })
    }
}

/// The name of a code by an `/Encoding` (§9.6.5): `/Differences` over the base encoding, without
/// a base StandardEncoding.
fn spec_name(spec: &EncodingSpec, at: usize) -> Option<Vec<u8>> {
    let base = |name: &[u8]| {
        ifpdf_content::encoding_names(name)
            .and_then(|names| names.get(at).copied().flatten())
            .map(|n| n.as_bytes().to_vec())
    };
    match spec {
        EncodingSpec::None => base(b"StandardEncoding"),
        EncodingSpec::Name(n) => base(n),
        EncodingSpec::Dict {
            base: b,
            differences,
        } => differences
            .as_ref()
            .and_then(|d| d.iter().rev().find(|(c, _)| usize::from(*c) == at))
            .map(|(_, n)| n.clone())
            .or_else(|| base(b.as_deref().unwrap_or(b"StandardEncoding"))),
    }
}

fn ref_id(value: Option<Value>) -> Option<ObjId> {
    match value.as_ref().and_then(Value::object) {
        Some(Object::Ref(id)) => Some(*id),
        _ => None,
    }
}
