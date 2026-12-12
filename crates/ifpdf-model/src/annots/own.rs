//! The own appearance gs draws for a print annotation without `/AP` (brief S1-171 P1, D1–D4):
//! pieces of content text that the render runs as it runs the border of a `Link`
//! ([`super::LinkBorder::content`]), each in the initial graphics state with the page resources.
//! The text of every subtype is the twin content of `docs/research/29` §1.6 that gs 10.08 draws
//! the annotation equal to (measure `s1171_twins`; its generator
//! `docs/tasks/S1-171/method/s1171_twins_gen.py` writes the same text). Numbers are written in
//! Rust `{}` form, with no exponent.
use std::fmt::Write as _;

use ifpdf_cos::{Error, Object};

use super::Annotation;
use super::border::{BorderNote, Dash, Key, LinkView, Resolve, dash_of, number, numbers_of, read};
use crate::value::Value;

/// The `pdf.gs_reading` notes of a drawn own appearance (brief S1-171, D2): ISO 32000-2 Table 166
/// requires `/AP` for the subtype (not for a `/Rect` of zero width and height); gs 10.08 draws its
/// own appearance, silently (measure `s1171_twins`).
pub const OWN_SQUARE: &str =
    "Square without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_CIRCLE: &str =
    "Circle without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_POLYGON: &str =
    "Polygon without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_POLYLINE: &str =
    "PolyLine without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_LINE: &str =
    "Line without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_INK: &str =
    "Ink without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_UNDERLINE: &str =
    "Underline without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_STRIKEOUT: &str =
    "StrikeOut without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_SQUIGGLY: &str =
    "Squiggly without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_TEXT: &str =
    "Text without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_WIDGET: &str =
    "Widget without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";
pub const OWN_FREETEXT: &str =
    "FreeText without /AP (ISO 32000-2 Table 166: required): drawn as Ghostscript draws it";

/// The `pdf.by_standard` note of a `Square` or `Circle` `/RD` whose top and bottom differ (brief
/// S1-171, D3): ISO 32000-2 Table 180 orders it left, top, right, bottom; gs 10.08 reads left,
/// bottom, right, top (measure `s1171_twins`, `sq_rd_asym`, `p0_ci_rd_asym`).
pub const OWN_RD_ORDER: &str = "/RD read as [left top right bottom] (ISO 32000-2 Table 180); Ghostscript reads it as [left bottom right top]";

/// The drawn `pdf.gs_repair` note of a `FreeText` whose `/DA` holds a token that is no content
/// operator (brief S1-171, D2 (d); measure `s1171_twins`, `ft_da_bad`, `ft_da_bad_c`,
/// `ft_da_bad_b1`: gs reports it and draws the rest).
pub const OWN_FREETEXT_DA: &str = "FreeText /DA: unknown operator, skipped as Ghostscript does";

/// The drawn `pdf.gs_repair` notes of a `/DA` font not found (brief S1-171, D2 (d), (e); measure
/// `s1171_twins`, `ft_da_ok_b0c`, `wd_tx_nov`, `p0_wd_ch`: gs reports it, draws the appearance and
/// does not stop under `-dPDFSTOPONERROR`).
pub const OWN_FREETEXT_FONT: &str =
    "FreeText without /AP: font of /DA not found, drawn as Ghostscript draws it";
pub const OWN_WIDGET_FONT: &str =
    "Widget without /AP: font of /DA not found, drawn as Ghostscript draws it";

/// The arm of the `Circle` ellipse (`docs/research/29` §1.6.4: 0.55228475 − 0.00045).
const CIRCLE_ARM: f64 = 0.551_834_75;
/// The arm of the `Circle` line ending (`docs/research/29` §1.6.5).
const ENDING_ARM: f64 = 0.552_284_7;
/// The teeth of every `Squiggly` quadrilateral of one annotation together: more is not drawn here,
/// so that a tiny height cannot make the text grow without bound.
const MAX_TEETH: f64 = 100_000.0;

/// One piece of an own appearance: a content text that starts with `q` and ends with `Q`, and
/// the opacity set on the initial graphics state for fill and stroke alike.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnPiece {
    pub text: String,
    pub opacity: Option<f64>,
}

/// The `/DA` font the drawing names, looked up by the caller as a widget's `/DA` font is
/// (`docs/research/29` §1.6.16); not found, the drawn `pdf.gs_repair` note `missing` replaces the
/// drawing's note.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnFont {
    /// The font of the annotation's own `/DA` (`FreeText`); `None`: the field `/DA` of a `Widget`
    /// `/Tx` or `/Ch`, its own, else `/AcroForm`'s, whose font the caller also takes; a field
    /// `/DA` without a font is *not drawn here*.
    pub name: Option<Vec<u8>>,
    pub missing: &'static str,
}

/// A drawn own appearance.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnDrawing {
    /// Run in order; the graphics state does not pass from one to the next. Empty only for a
    /// `FreeText` (D2 (d)).
    pub pieces: Vec<OwnPiece>,
    /// At most one note at the annotation.
    pub note: Option<BorderNote>,
    pub font: Option<OwnFont>,
}

/// The answer of [`Annotation::own_appearance`].
#[derive(Clone, Debug, PartialEq)]
pub enum OwnAppearance {
    Drawn(OwnDrawing),
    /// Nothing to draw, with an optional note (a `Link`, by [`Annotation::link_view`]).
    Empty(Option<BorderNote>),
    /// Nothing drawn, the `pdf.gs_repair` note [`super::LINK_NO_STYLE`], a stop under
    /// `-dPDFSTOPONERROR`, as [`LinkView::Stop`].
    Stop,
    /// Not drawn here: the caller's answer before brief S1-171.
    Other,
}

impl Annotation {
    /// The own appearance gs draws for this annotation without `/AP` (brief S1-171, D1–D4;
    /// `docs/research/29` §1.6). A `Link` is answered by [`Annotation::link_view`], and where it
    /// answers [`LinkView::Other`] by the shapes of D4. The other subtypes of D2 are drawn in the
    /// shapes measured equal to their twins; every other shape, a subtype outside D2, an
    /// annotation with `NoRotate` on a rotated page, or one with `/BE`, `/BM`, `/IT` or `/Path`,
    /// is [`OwnAppearance::Other`].
    pub fn own_appearance(&self, reads: &mut dyn Resolve) -> Result<OwnAppearance, Error> {
        let subtype = self.subtype.as_bytes();
        if subtype == b"Link" {
            let view = match self.link_view(reads)? {
                LinkView::Other => self.link_read(reads, true)?,
                view => view,
            };
            return Ok(match view {
                LinkView::Empty(note) => OwnAppearance::Empty(note),
                LinkView::Border(border, note) => OwnAppearance::Drawn(OwnDrawing {
                    pieces: vec![OwnPiece {
                        text: border.content(),
                        opacity: None,
                    }],
                    note,
                    font: None,
                }),
                LinkView::Stop => OwnAppearance::Stop,
                LinkView::Other => OwnAppearance::Other,
            });
        }
        let value = &self.value;
        let Some(rect) = self.rect else {
            return Ok(OwnAppearance::Other);
        };
        if self.pending.no_rotate
            || [b"BE".as_slice(), b"BM", b"IT", b"Path"]
                .iter()
                .any(|key| value.key(key).is_some())
        {
            return Ok(OwnAppearance::Other);
        }
        let reader = Reader {
            value,
            rect: [rect.left, rect.bottom, rect.right, rect.top],
        };
        let drawing = match subtype {
            b"Square" | b"Circle" => reader.shape(reads, subtype == b"Circle")?,
            b"Polygon" => reader.polygon(reads)?,
            b"PolyLine" | b"Line" => reader.line(reads, subtype == b"Line")?,
            b"Ink" => reader.ink(reads)?,
            b"Underline" | b"StrikeOut" | b"Squiggly" => reader.markup(reads, subtype)?,
            b"Text" => reader.text(reads)?,
            b"Widget" => reader.widget(reads)?,
            b"FreeText" => reader.free_text(reads)?,
            _ => None,
        };
        let Some(mut drawing) = drawing else {
            return Ok(OwnAppearance::Other);
        };
        if drawing.pieces.is_empty() && subtype != b"FreeText" {
            return Ok(OwnAppearance::Other);
        }
        // Table 166 does not require `/AP` for a `/Rect` of zero width and height.
        let zero = rect.left == rect.right && rect.bottom == rect.top;
        if drawing.note.is_none() && !zero {
            drawing.note = Some(BorderNote {
                code: "pdf.gs_reading",
                text: match subtype {
                    b"Square" => OWN_SQUARE,
                    b"Circle" => OWN_CIRCLE,
                    b"Polygon" => OWN_POLYGON,
                    b"PolyLine" => OWN_POLYLINE,
                    b"Line" => OWN_LINE,
                    b"Ink" => OWN_INK,
                    b"Underline" => OWN_UNDERLINE,
                    b"StrikeOut" => OWN_STRIKEOUT,
                    b"Squiggly" => OWN_SQUIGGLY,
                    b"Text" => OWN_TEXT,
                    b"Widget" => OWN_WIDGET,
                    _ => OWN_FREETEXT,
                },
            });
        }
        Ok(OwnAppearance::Drawn(drawing))
    }
}

/// A colour that may be absent.
type Color = Option<Vec<f64>>;

/// The inner rectangle `[l b r t]` and the note of its `/RD`.
type Inner = ([f64; 4], Option<BorderNote>);

/// A colour key read: `None` is not drawn here.
enum Paint {
    /// Absent or `[]`: that part is not drawn.
    Not,
    /// 1, 3 or 4 numbers.
    Set(Vec<f64>),
}

/// The reading of one annotation dictionary.
struct Reader<'v> {
    value: &'v Value,
    /// The normalised `/Rect` `[l b r t]`.
    rect: [f64; 4],
}

/// A content text under construction.
#[derive(Default)]
struct Text(String);

impl Text {
    fn nums(&mut self, values: &[f64]) -> &mut Self {
        for value in values {
            let _ = write!(self.0, "{value} ");
        }
        self
    }

    fn op(&mut self, op: &str) -> &mut Self {
        self.0.push_str(op);
        self.0.push(' ');
        self
    }

    /// The colour operator: `G`, `RG`, `K` for the stroke, else `g`, `rg`, `k`.
    fn color(&mut self, color: &[f64], stroke: bool) -> &mut Self {
        self.nums(color);
        self.op(match (color.len(), stroke) {
            (1, true) => "G",
            (3, true) => "RG",
            (_, true) => "K",
            (1, false) => "g",
            (3, false) => "rg",
            (_, false) => "k",
        })
    }

    /// `[d] 0 d` for a dash that is not solid.
    fn dash(&mut self, dash: &[f64]) -> &mut Self {
        if !dash.is_empty() {
            self.0.push('[');
            for (index, item) in dash.iter().enumerate() {
                let _ = write!(self.0, "{}{item}", if index == 0 { "" } else { " " });
            }
            self.0.push_str("] 0 d ");
        }
        self
    }

    /// The polyline through `points`: `m`, then `l`.
    fn path(&mut self, points: &[f64]) -> &mut Self {
        for (index, point) in points.as_chunks::<2>().0.iter().enumerate() {
            self.nums(point).op(if index == 0 { "m" } else { "l" });
        }
        self
    }

    /// The ellipse of `docs/research/29` §1.6.4: from (cx − a, cy) four curves through
    /// (cx, cy + b), (cx + a, cy), (cx, cy − b), (cx − a, cy), arms k·a and k·b, not closed.
    fn ellipse(&mut self, cx: f64, cy: f64, a: f64, b: f64, k: f64) -> &mut Self {
        let (ka, kb) = (k * a, k * b);
        self.nums(&[cx - a, cy]).op("m");
        self.nums(&[cx - a, cy + kb, cx - ka, cy + b, cx, cy + b])
            .op("c");
        self.nums(&[cx + ka, cy + b, cx + a, cy + kb, cx + a, cy])
            .op("c");
        self.nums(&[cx + a, cy - kb, cx + ka, cy - b, cx, cy - b])
            .op("c");
        self.nums(&[cx - ka, cy - b, cx - a, cy - kb, cx - a, cy])
            .op("c")
    }

    /// `1 0 0 1 x y cm cos sin −sin cos 0 0 cm` (`docs/research/29` §1.6.5).
    fn at(&mut self, x: f64, y: f64, degrees: f64) -> &mut Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        self.nums(&[1.0, 0.0, 0.0, 1.0, x, y]).op("cm");
        self.nums(&[cos, sin, -sin, cos, 0.0, 0.0]).op("cm")
    }

    /// The piece `q <text> Q`; `None` when nothing was written.
    fn piece(self, opacity: Option<f64>) -> Option<OwnPiece> {
        (!self.0.is_empty()).then(|| OwnPiece {
            text: format!("q {}Q", self.0),
            opacity,
        })
    }
}

/// A line ending of `docs/research/29` §1.6.5 at the origin, the x axis along the line; `fill` the
/// `/IC` colour.
fn ending(text: &mut Text, name: &[u8], w: f64, fill: Option<&[f64]>) {
    match name {
        b"OpenArrow" => {
            text.path(&[-6.0 * w, -4.0 * w, -w / 1.2, 0.0, -6.0 * w, 4.0 * w])
                .op("S");
        }
        b"ClosedArrow" => {
            text.path(&[-6.0 * w, -4.0 * w, -w / 1.2, 0.0, -6.0 * w, 4.0 * w])
                .op("h S");
            if let Some(fill) = fill {
                text.nums(&[1.0, 0.0, 0.0, 1.0, -1.3 * w, 0.0]).op("cm");
                text.color(fill, false)
                    .path(&[-4.2 * w, -2.95 * w, -w / 2.4, 0.0, -4.2 * w, 2.95 * w])
                    .op("h f");
            }
        }
        b"Square" => {
            if let Some(fill) = fill {
                text.color(fill, false)
                    .nums(&[-2.5 * w, -2.5 * w, 5.0 * w, 5.0 * w])
                    .op("re f");
            }
            text.nums(&[-3.0 * w, -3.0 * w, 6.0 * w, 6.0 * w])
                .op("re S");
        }
        b"Diamond" => {
            let diamond = |text: &mut Text, r: f64| {
                text.path(&[0.0, -r, r, 0.0, 0.0, r, -r, 0.0]).op("h");
            };
            if let Some(fill) = fill {
                text.color(fill, false);
                diamond(text, 2.5 * w);
                text.op("f");
            }
            diamond(text, 3.0 * w);
            text.op("S");
        }
        b"Circle" => {
            if let Some(fill) = fill {
                text.color(fill, false)
                    .ellipse(0.0, 0.0, 2.5 * w, 2.5 * w, ENDING_ARM)
                    .op("f");
            }
            text.ellipse(0.0, 0.0, 3.0 * w, 3.0 * w, ENDING_ARM).op("S");
        }
        b"Butt" => {
            text.path(&[0.0, -3.0 * w, 0.0, 3.0 * w]).op("S");
        }
        b"Slash" => {
            text.at(0.0, 0.0, 330.0)
                .path(&[0.0, -3.0 * w, 0.0, 3.0 * w])
                .op("S");
        }
        b"ROpenArrow" | b"RClosedArrow" => {
            text.at(0.0, 0.0, 180.0);
            ending(text, name.strip_prefix(b"R").unwrap_or_default(), w, fill);
        }
        // `None` and an unknown name: nothing.
        _ => {}
    }
}

/// The content operators of ISO 32000-2 Annex A, Table A.1.
const OPERATORS: [&[u8]; 73] = [
    b"b", b"B", b"b*", b"B*", b"BDC", b"BI", b"BMC", b"BT", b"BX", b"c", b"cm", b"CS", b"cs", b"d",
    b"d0", b"d1", b"Do", b"DP", b"EI", b"EMC", b"ET", b"EX", b"f", b"F", b"f*", b"G", b"g", b"gs",
    b"h", b"i", b"ID", b"j", b"J", b"K", b"k", b"l", b"m", b"M", b"MP", b"n", b"q", b"Q", b"re",
    b"RG", b"rg", b"ri", b"s", b"S", b"SC", b"sc", b"SCN", b"scn", b"sh", b"T*", b"Tc", b"Td",
    b"TD", b"Tf", b"Tj", b"TJ", b"TL", b"Tm", b"Tr", b"Ts", b"Tw", b"Tz", b"v", b"w", b"W", b"W*",
    b"y", b"'", b"\"",
];

/// The colour operators among them.
const COLOR_OPERATORS: [&[u8]; 12] = [
    b"G", b"g", b"RG", b"rg", b"K", b"k", b"CS", b"cs", b"SC", b"sc", b"SCN", b"scn",
];

/// What a `/DA` string holds (brief S1-171, D2 (d)).
struct Da {
    unknown: bool,
    color: bool,
    font: Option<Vec<u8>>,
}

/// A PDF number token: an optional sign, digits with at most one point, at least one digit.
fn is_number(token: &[u8]) -> bool {
    let digits = token
        .strip_prefix(b"+")
        .or_else(|| token.strip_prefix(b"-"))
        .unwrap_or(token);
    digits.iter().any(u8::is_ascii_digit)
        && digits.iter().filter(|byte| **byte == b'.').count() <= 1
        && digits
            .iter()
            .all(|byte| byte.is_ascii_digit() || *byte == b'.')
}

/// The tokens of a `/DA` string split at white space; `None` for a string, an array, a
/// dictionary or a comment in it (not measured).
fn da_scan(bytes: &[u8]) -> Option<Da> {
    let tokens: Vec<&[u8]> = bytes
        .split(|byte| matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' '))
        .filter(|token| !token.is_empty())
        .collect();
    let mut da = Da {
        unknown: false,
        color: false,
        font: None,
    };
    for (index, token) in tokens.iter().enumerate() {
        if token.iter().any(|byte| {
            matches!(
                byte,
                b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'%'
            )
        }) {
            return None;
        }
        if token.starts_with(b"/") || is_number(token) {
            continue;
        }
        if !OPERATORS.contains(token) {
            da.unknown = true;
            continue;
        }
        da.color |= COLOR_OPERATORS.contains(token);
        if *token == b"Tf"
            && let Some(name) = index
                .checked_sub(2)
                .and_then(|at| tokens.get(at))
                .and_then(|name| name.strip_prefix(b"/"))
        {
            da.font = Some(name.to_vec());
        }
    }
    Some(da)
}

impl Reader<'_> {
    fn key(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Key, Error> {
        read(reads, self.value, key)
    }

    /// A colour key (`docs/research/29` §1.6.2): absent or `[]` not drawn, 1, 3 or 4 numbers;
    /// any other value, null included, `None`.
    fn paint(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Option<Paint>, Error> {
        Ok(match self.key(reads, key)? {
            Key::Absent => Some(Paint::Not),
            Key::Null => None,
            Key::Found(found) => match numbers_of(reads, &found)? {
                Some(numbers) if numbers.is_empty() => Some(Paint::Not),
                Some(numbers) if matches!(numbers.len(), 1 | 3 | 4) => Some(Paint::Set(numbers)),
                _ => None,
            },
        })
    }

    /// A colour key that must be 1, 3 or 4 numbers.
    fn color(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Option<Vec<f64>>, Error> {
        Ok(match self.paint(reads, key)? {
            Some(Paint::Set(color)) => Some(color),
            _ => None,
        })
    }

    /// A colour key that is absent (`None` inside) or 1, 3 or 4 numbers.
    fn optional_color(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Option<Color>, Error> {
        Ok(match self.key(reads, key)? {
            Key::Absent => Some(None),
            _ => self.color(reads, key)?.map(Some),
        })
    }

    /// The width and dash of the border (`docs/research/29` §1.6.2, design "Common reading"):
    /// `/BS` a dictionary, `/W` (absent: 1), with `/S /D` the dash `/D` (absent: `[3]`), any other
    /// `/S` name solid; else `/Border [0 0 w dash]` of 3 or 4 items; neither: 1, solid. Any other
    /// shape, a null key, a width that is not a finite number or a dash that is not usable: `None`.
    fn style(&self, reads: &mut dyn Resolve) -> Result<Option<(f64, Vec<f64>)>, Error> {
        match self.key(reads, b"BS")? {
            Key::Null => return Ok(None),
            Key::Found(style) => {
                if style.stream().is_some() || style.dict().is_none() {
                    return Ok(None);
                }
                let width = match read(reads, &style, b"W")? {
                    Key::Absent => Some(1.0),
                    Key::Null => None,
                    Key::Found(width) => width.object().and_then(number),
                };
                let dash = match read(reads, &style, b"S")? {
                    Key::Absent => Some(Vec::new()),
                    Key::Null => None,
                    Key::Found(kind) => match kind.object() {
                        Some(Object::Name(name)) if name.as_bytes() == b"D" => {
                            match style.key(b"D") {
                                None => Some(vec![3.0]),
                                Some(dash) => match dash_of(reads, dash)? {
                                    Dash::Usable(dash) => Some(dash),
                                    _ => None,
                                },
                            }
                        }
                        Some(Object::Name(_)) if kind.stream().is_none() => Some(Vec::new()),
                        _ => None,
                    },
                };
                return Ok(width.filter(|width| width.is_finite()).zip(dash));
            }
            Key::Absent => {}
        }
        let border = match self.key(reads, b"Border")? {
            Key::Absent => return Ok(Some((1.0, Vec::new()))),
            Key::Null => return Ok(None),
            Key::Found(border) => border,
        };
        let count = match border.object() {
            Some(Object::Array(items)) if border.stream().is_none() => items.len(),
            _ => return Ok(None),
        };
        if !matches!(count, 3 | 4) {
            return Ok(None);
        }
        let mut items = [None; 3];
        for (index, slot) in items.iter_mut().enumerate() {
            if let Some(item) = border.item(index) {
                *slot = reads
                    .resolve(item)?
                    .and_then(|item| item.object().and_then(number));
            }
        }
        let [Some(h), Some(v), Some(width)] = items else {
            return Ok(None);
        };
        if h != 0.0 || v != 0.0 || !width.is_finite() {
            return Ok(None);
        }
        let dash = match border.item(3) {
            None => Vec::new(),
            Some(dash) => match dash_of(reads, dash)? {
                Dash::Usable(dash) => dash,
                _ => return Ok(None),
            },
        };
        Ok(Some((width, dash)))
    }

    /// `/CA`, else `/ca` (`docs/research/29` §1.6.3): a number in [0, 1]; neither: `Some(None)`;
    /// any other value: `None`.
    fn opacity(&self, reads: &mut dyn Resolve) -> Result<Option<Option<f64>>, Error> {
        for key in [b"CA".as_slice(), b"ca"] {
            match self.key(reads, key)? {
                Key::Absent => continue,
                Key::Null => return Ok(None),
                Key::Found(found) => {
                    return Ok(found
                        .object()
                        .and_then(number)
                        .filter(|alpha| (0.0..=1.0).contains(alpha))
                        .map(|alpha| (alpha < 1.0).then_some(alpha)));
                }
            }
        }
        Ok(Some(None))
    }

    /// Whether `/CA` or `/ca` is present.
    fn has_opacity(&self) -> bool {
        self.value.key(b"CA").is_some() || self.value.key(b"ca").is_some()
    }

    /// The numbers of the array `key`, an even count of at least 4.
    fn points(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Option<Vec<f64>>, Error> {
        let Key::Found(found) = self.key(reads, key)? else {
            return Ok(None);
        };
        Ok(numbers_of(reads, &found)?
            .filter(|points| points.len() >= 4 && points.len() % 2 == 0)
            .filter(|points| points.iter().all(|point| point.is_finite())))
    }

    /// `/Rect` reduced by `/RD` read as ISO 32000-2 Table 180 orders it, left, top, right, bottom
    /// (brief S1-171, D3), with the note when top and bottom differ; no `/RD`: `/Rect`. Values
    /// negative, or sums not below the side: `None`.
    fn inner(&self, reads: &mut dyn Resolve) -> Result<Option<Inner>, Error> {
        let [l, b, r, t] = self.rect;
        let found = match self.key(reads, b"RD")? {
            Key::Absent => return Ok(Some((self.rect, None))),
            Key::Null => return Ok(None),
            Key::Found(found) => found,
        };
        let Some([dl, dt, dr, db]) = numbers_of(reads, &found)?
            .and_then(|numbers| <[f64; 4]>::try_from(numbers).ok())
            .filter(|sides| sides.iter().all(|side| *side >= 0.0 && side.is_finite()))
            .filter(|[dl, dt, dr, db]| dl + dr < r - l && dt + db < t - b)
        else {
            return Ok(None);
        };
        let note = (dt != db).then_some(BorderNote {
            code: "pdf.by_standard",
            text: OWN_RD_ORDER,
        });
        Ok(Some(([l + dl, b + db, r - dr, t - dt], note)))
    }

    /// `Square` and `Circle` (`docs/research/29` §1.6.4, design "Content by subtype").
    fn shape(&self, reads: &mut dyn Resolve, circle: bool) -> Result<Option<OwnDrawing>, Error> {
        let (Some(fill), Some(stroke), Some((w, dash)), Some((inner, note)), Some(opacity)) = (
            self.paint(reads, b"IC")?,
            self.paint(reads, b"C")?,
            self.style(reads)?,
            self.inner(reads)?,
            self.opacity(reads)?,
        ) else {
            return Ok(None);
        };
        // `/IC []` is a key present and a fill not drawn: which border gs takes is not measured.
        if matches!(fill, Paint::Not) && self.value.key(b"IC").is_some() {
            return Ok(None);
        }
        let stroke = match stroke {
            Paint::Set(color) if w > 0.0 => Some(color),
            _ => None,
        };
        let [l, b, r, t] = inner;
        let mut pieces = Vec::new();
        if circle {
            let (cx, cy, a, bb) = ((l + r) / 2.0, (b + t) / 2.0, (r - l) / 2.0, (t - b) / 2.0);
            let mut first = Text::default();
            if let Paint::Set(fill) = &fill {
                first
                    .color(fill, false)
                    .ellipse(cx, cy, a, bb, CIRCLE_ARM)
                    .op("f");
            }
            // The opacity is on the fill only (§1.6.3, `ci_ca`): the border is its own piece.
            let mut second = Text::default();
            if let Some(color) = &stroke {
                let text = if opacity.is_some() {
                    &mut second
                } else {
                    &mut first
                };
                text.color(color, true)
                    .nums(&[w])
                    .op("w")
                    .dash(&dash)
                    .ellipse(cx, cy, a, bb, CIRCLE_ARM)
                    .op("S");
            }
            pieces.extend(first.piece(opacity));
            pieces.extend(second.piece(None));
        } else {
            let mut text = Text::default();
            let opacity = match &fill {
                Paint::Set(fill) => {
                    text.color(fill, false)
                        .nums(&[l, b, r - l, t - b])
                        .op("re f");
                    if let Some(color) = &stroke {
                        text.color(color, true)
                            .nums(&[w])
                            .op("w")
                            .dash(&dash)
                            .nums(&[l + w / 2.0, b + w / 2.0, r - l - w, t - b - w])
                            .op("re S");
                    }
                    opacity
                }
                // Without `/IC` the border is by contour and `/CA` is not read (`p0_sq_ca_noic`).
                Paint::Not => {
                    if let Some(color) = &stroke {
                        text.color(color, true)
                            .nums(&[w])
                            .op("w")
                            .dash(&dash)
                            .nums(&[l, b, r - l, t - b])
                            .op("re S");
                    }
                    None
                }
            };
            pieces.extend(text.piece(opacity));
        }
        Ok(Some(OwnDrawing {
            pieces,
            note,
            font: None,
        }))
    }

    /// `Polygon` (`docs/research/29` §1.6.4): the `/IC` fill, then the `/C` border of the closed
    /// path; `/CA` on both with `/IC`, unread without.
    fn polygon(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        let (Some(points), Some(fill), Some(stroke), Some((w, dash)), Some(opacity)) = (
            self.points(reads, b"Vertices")?,
            self.paint(reads, b"IC")?,
            self.paint(reads, b"C")?,
            self.style(reads)?,
            self.opacity(reads)?,
        ) else {
            return Ok(None);
        };
        if self.value.key(b"RD").is_some()
            || (matches!(fill, Paint::Not) && self.value.key(b"IC").is_some())
        {
            return Ok(None);
        }
        // gs clips the `/IC` fill to `/Rect` (§1.6.2): only the fill inside it is measured.
        let [l, b, r, t] = self.rect;
        if matches!(fill, Paint::Set(_))
            && points
                .as_chunks::<2>()
                .0
                .iter()
                .any(|&[x, y]| x < l || x > r || y < b || y > t)
        {
            return Ok(None);
        }
        let mut text = Text::default();
        if let Paint::Set(fill) = &fill {
            text.color(fill, false).path(&points).op("h f");
        }
        if let Paint::Set(color) = &stroke
            && w > 0.0
        {
            text.color(color, true)
                .nums(&[w])
                .op("w")
                .dash(&dash)
                .path(&points)
                .op("h S");
        }
        let opacity = match fill {
            Paint::Set(_) => opacity,
            Paint::Not => None,
        };
        Ok(Some(OwnDrawing {
            pieces: text.piece(opacity).into_iter().collect(),
            note: None,
            font: None,
        }))
    }

    /// `Line` and `PolyLine` (`docs/research/29` §1.6.5, §1.6.6): the `/C` colour (absent:
    /// black), the endings of a `Line` at both points, then the line. A `PolyLine` with `/LE` is
    /// not drawn here (measure `s1171_twins`, `p0_pl_le`: gs differs from the twin).
    fn line(&self, reads: &mut dyn Resolve, line: bool) -> Result<Option<OwnDrawing>, Error> {
        if self.has_opacity() || self.value.key(b"RD").is_some() {
            return Ok(None);
        }
        let (Some(color), Some((w, dash))) =
            (self.optional_color(reads, b"C")?, self.style(reads)?)
        else {
            return Ok(None);
        };
        if w <= 0.0 {
            return Ok(None);
        }
        let points = if line {
            match self.key(reads, b"L")? {
                // `[0 0 1 1]` (§1.6.6; `p0_li_nol`).
                Key::Absent => vec![0.0, 0.0, 1.0, 1.0],
                Key::Null => return Ok(None),
                Key::Found(found) => match numbers_of(reads, &found)? {
                    // float32, the order unchanged (§1.6.6).
                    Some(points) if points.len() == 4 && points.iter().all(|p| p.is_finite()) => {
                        points.iter().map(|p| f64::from(*p as f32)).collect()
                    }
                    _ => return Ok(None),
                },
            }
        } else {
            if self.value.key(b"LE").is_some() {
                return Ok(None);
            }
            match self.points(reads, b"Vertices")? {
                Some(points) => points,
                None => return Ok(None),
            }
        };
        let endings = match self.key(reads, b"LE")? {
            Key::Absent => None,
            Key::Null => return Ok(None),
            Key::Found(found) => {
                let names = match found.object() {
                    Some(Object::Array(items)) if items.len() == 2 => {
                        let mut names = Vec::new();
                        for index in 0..2 {
                            let name = match found.item(index) {
                                Some(item) => reads.resolve(item)?,
                                None => None,
                            };
                            match name.as_ref().and_then(|name| name.object()) {
                                Some(Object::Name(name)) => names.push(name.as_bytes().to_vec()),
                                _ => return Ok(None),
                            }
                        }
                        names
                    }
                    _ => return Ok(None),
                };
                let Some(fill) = self.optional_color(reads, b"IC")? else {
                    return Ok(None);
                };
                Some((names, fill))
            }
        };
        let mut text = Text::default();
        if let Some(color) = &color {
            text.color(color, true);
        }
        text.nums(&[w]).op("w").dash(&dash);
        if let Some((names, fill)) = &endings
            && let Some(&[x1, y1, x2, y2]) = points.first_chunk::<4>()
        {
            let theta = (y2 - y1).atan2(x2 - x1).to_degrees();
            for ((x, y, alpha), name) in [(x1, y1, theta + 180.0), (x2, y2, theta)]
                .into_iter()
                .zip(names)
            {
                text.op("q").at(x, y, alpha);
                ending(&mut text, name, w, fill.as_deref());
                text.op("Q");
            }
        }
        text.path(&points).op("S");
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note: None,
            font: None,
        }))
    }

    /// `Ink` (`docs/research/29` §1.6.7): width 1, round cap and join, each sub-array of
    /// `/InkList` a polyline stroked apart; `/BS`, `/Border`, `/CA` not read (`ink_two`,
    /// `p0_ink_ca`).
    fn ink(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        if self.value.key(b"RD").is_some() {
            return Ok(None);
        }
        let Some(color) = self.color(reads, b"C")? else {
            return Ok(None);
        };
        let Key::Found(list) = self.key(reads, b"InkList")? else {
            return Ok(None);
        };
        let count = match list.object() {
            Some(Object::Array(items)) if !items.is_empty() => items.len(),
            _ => return Ok(None),
        };
        let mut text = Text::default();
        text.color(&color, true).op("1 w 1 J 1 j");
        for index in 0..count {
            let stroke = match list.item(index) {
                Some(item) => reads.resolve(item)?,
                None => None,
            };
            let Some(points) = (match stroke {
                Some(stroke) => numbers_of(reads, &stroke)?,
                None => None,
            })
            .filter(|points| points.len() >= 4 && points.len() % 2 == 0)
            .filter(|points| points.iter().all(|point| point.is_finite())) else {
                return Ok(None);
            };
            text.path(&points).op("S");
        }
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note: None,
            font: None,
        }))
    }

    /// `Underline`, `StrikeOut`, `Squiggly` (`docs/research/29` §1.6.8, §1.6.10).
    fn markup(&self, reads: &mut dyn Resolve, subtype: &[u8]) -> Result<Option<OwnDrawing>, Error> {
        if self.has_opacity() || self.value.key(b"RD").is_some() {
            return Ok(None);
        }
        let Some(color) = self.color(reads, b"C")? else {
            return Ok(None);
        };
        let Key::Found(found) = self.key(reads, b"QuadPoints")? else {
            return Ok(None);
        };
        let Some(numbers) = numbers_of(reads, &found)?
            .filter(|numbers| numbers.len() >= 8 && numbers.iter().all(|n| n.is_finite()))
        else {
            return Ok(None);
        };
        let mut pieces = Vec::new();
        let mut text = Text::default();
        let mut teeth = 0.0;
        for &[x0, y0, x1, y1, x2, y2, x3, y3] in numbers.as_chunks::<8>().0 {
            let q = [[x0, y0], [x1, y1], [x2, y2], [x3, y3]];
            // V₀ the point of least y, the left of a tie; then the next three around.
            let first = q
                .iter()
                .enumerate()
                .fold((0, q[0]), |(best, at), (index, point)| {
                    if point[1] < at[1] || (point[1] == at[1] && point[0] < at[0]) {
                        (index, *point)
                    } else {
                        (best, at)
                    }
                })
                .0;
            let mut around = q;
            around.rotate_left(first);
            let [v0, mut v1, v2, v3] = around;
            if v3[1] < v1[1] {
                v1 = v3;
            }
            let d1 = [v1[0] - v0[0], v1[1] - v0[1]];
            let d2 = [v2[0] - v0[0], v2[1] - v0[1]];
            let (p1, p2) = (d1[0].hypot(d1[1]), d2[0].hypot(d2[1]));
            if subtype == b"Squiggly" {
                if p1 == 0.0 || p2 == 0.0 {
                    continue;
                }
                let n = (4.0 * p1 / p2 + 1.0).floor();
                teeth += n + 1.0;
                if teeth.is_nan() || teeth > MAX_TEETH {
                    return Ok(None);
                }
                let mut piece = Text::default();
                piece
                    .path(&[
                        q[3][0], q[3][1], q[2][0], q[2][1], q[0][0], q[0][1], q[1][0], q[1][1],
                    ])
                    .op("h W n")
                    .color(&color, true);
                let shift = 1.0 / 56.0 + 1.0 / 72.0;
                piece
                    .nums(&[
                        d1[0] * p2 / p1 / 40.0,
                        d1[1] * p2 / p1 / 40.0,
                        d2[0] / 72.0,
                        d2[1] / 72.0,
                        v0[0] + d2[0] * shift,
                        v0[1] + d2[1] * shift,
                    ])
                    .op("cm 1 w 1 J 1 j 0 0 m");
                for tooth in 0..=(n as u64) {
                    let x = 10.0 * tooth as f64;
                    piece
                        .nums(&[x + 5.0, 10.0])
                        .op("l")
                        .nums(&[x + 10.0, 0.0])
                        .op("l");
                }
                piece.op("S");
                pieces.extend(piece.piece(None));
                continue;
            }
            if p2 == 0.0 {
                return Ok(None);
            }
            let at = if subtype == b"Underline" {
                1.0 / 7.0
            } else {
                3.0 / 7.0
            };
            let start = [v0[0] + at * d2[0], v0[1] + at * d2[1]];
            text.color(&color, true)
                .nums(&[p2 / 16.0])
                .op("w")
                .path(&[start[0], start[1], start[0] + d1[0], start[1] + d1[1]])
                .op("S");
        }
        pieces.extend(text.piece(None));
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }

    /// `Text` (`docs/research/29` §1.6.11): the Note icon at the top-left corner of `/Rect`,
    /// whatever `/Name` and `/C` (brief S1-171, D2 (a)).
    fn text(&self, _reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        if self.has_opacity() || self.value.key(b"RD").is_some() {
            return Ok(None);
        }
        let [l, _, _, t] = self.rect;
        let mut text = Text::default();
        text.nums(&[1.0, 0.0, 0.0, 1.0, l + 0.5, t - 18.5]).op(
            "cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l \
             0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        );
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note: None,
            font: None,
        }))
    }

    /// `Widget` (brief S1-171, D2 (e); `docs/research/29` §1.6.16): the `/MK` border of a widget
    /// with its own `/T` and `/FT` `/Btn` or `/Sig`, or `/Tx` or `/Ch` without `/Parent` and own
    /// `/V` (the caller then takes the field `/DA` font); `/BS`, `/Border` not read.
    fn widget(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        if self.has_opacity() || self.value.key(b"RD").is_some() {
            return Ok(None);
        }
        let present = |reads: &mut dyn Resolve, key: &[u8]| -> Result<bool, Error> {
            Ok(matches!(read(reads, self.value, key)?, Key::Found(_)))
        };
        let Key::Found(ft) = self.key(reads, b"FT")? else {
            return Ok(None);
        };
        let field = match ft.object().and_then(Object::as_name) {
            Some(b"Btn" | b"Sig") => false,
            Some(b"Tx" | b"Ch") => true,
            _ => return Ok(None),
        };
        if !present(reads, b"T")?
            || (field && (self.value.key(b"Parent").is_some() || present(reads, b"V")?))
        {
            return Ok(None);
        }
        let Key::Found(mk) = self.key(reads, b"MK")? else {
            return Ok(None);
        };
        if mk.stream().is_some() || mk.dict().is_none() {
            return Ok(None);
        }
        match read(reads, &mk, b"R")? {
            Key::Absent => {}
            Key::Found(rotation) if rotation.object().and_then(number) == Some(0.0) => {}
            _ => return Ok(None),
        }
        let mk = Reader {
            value: &mk,
            rect: self.rect,
        };
        let (Some(background), Some(border)) = (mk.paint(reads, b"BG")?, mk.paint(reads, b"BC")?)
        else {
            return Ok(None);
        };
        let [l, b, r, t] = self.rect;
        let mut text = Text::default();
        if let Paint::Set(color) = &background {
            text.color(color, false)
                .nums(&[l, b, r - l, t - b])
                .op("re f");
        }
        if let Paint::Set(color) = &border {
            text.color(color, true)
                .op("1 w")
                .nums(&[l, b, r - l, t - b])
                .op("re S");
        }
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note: None,
            font: field.then_some(OwnFont {
                name: None,
                missing: OWN_WIDGET_FONT,
            }),
        }))
    }

    /// `FreeText` without `/Contents`, `/CL`, `/RD`, `/CA`, `/ca` (brief S1-171, D2 (d);
    /// `docs/research/29` §1.6.12): the `/C` background, then with a width > 0 the border by
    /// rectangle in the initial colour, where `/DA` sets none.
    fn free_text(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        if [b"Contents".as_slice(), b"CL", b"RD", b"CA", b"ca"]
            .iter()
            .any(|key| self.value.key(key).is_some())
        {
            return Ok(None);
        }
        let (Some(background), Some((w, dash))) = (self.paint(reads, b"C")?, self.style(reads)?)
        else {
            return Ok(None);
        };
        let da = match self.key(reads, b"DA")? {
            Key::Absent => Da {
                unknown: false,
                color: false,
                font: None,
            },
            Key::Null => return Ok(None),
            Key::Found(found) => match found.object() {
                Some(Object::Str(bytes)) => match da_scan(bytes) {
                    Some(da) => da,
                    None => return Ok(None),
                },
                _ => return Ok(None),
            },
        };
        // Which colour gs strokes the border in when `/DA` sets one: P2.
        if da.color && w > 0.0 {
            return Ok(None);
        }
        let [l, b, r, t] = self.rect;
        let mut text = Text::default();
        if let Paint::Set(color) = &background {
            text.color(color, false)
                .nums(&[l, b, r - l, t - b])
                .op("re f");
        }
        if w > 0.0 {
            text.dash(&dash)
                .nums(&[w])
                .op("w")
                .nums(&[l + w / 2.0, b + w / 2.0, r - l - w, t - b - w])
                .op("re S");
        }
        let (note, font) = if da.unknown {
            (
                Some(BorderNote {
                    code: "pdf.gs_repair",
                    text: OWN_FREETEXT_DA,
                }),
                None,
            )
        } else {
            (
                None,
                da.font.map(|name| OwnFont {
                    name: Some(name),
                    missing: OWN_FREETEXT_FONT,
                }),
            )
        };
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note,
            font,
        }))
    }
}

#[cfg(test)]
pub(super) mod tests;
