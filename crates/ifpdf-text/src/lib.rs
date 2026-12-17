//! The text of a page as a list: fonts, effective sizes in points, the place and box of each glyph
//! (ISO 32000-2, 9.4.4). The page is interpreted as a render interprets it, but nothing is drawn.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_text::{Options, page_text};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let page = doc.page(1).ok_or("no page 1")??;
//! let list = page_text(&doc, &page, &Options::default())?;
//! for run in &list.runs {
//!     let font = &list.fonts[run.font];
//!     println!("{}, {:.1} pt: {}", font.plain_name, run.size.height, run.text);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

mod heights;
mod place;
mod shape;
mod walk;

use std::fmt;

use ifpdf_content::{Feature, Interpreter, Outcome};
use ifpdf_model::{Document, LayerChoiceError, Page, Warning};

pub use ifpdf_content::FontKind;
pub use ifpdf_model::LayerChoice;
pub use place::{Nesting, Place};

use walk::{Used, Walk, resolve};

/// What [`page_text`] lists.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Text of the annotation appearances, as `ifpdf_render::Options::annotations`. `true`.
    pub annotations: bool,
    /// Which states of optional content the list follows, as `ifpdf_render::Options::layers`.
    pub layers: LayerChoice,
    pub limits: Limits,
    /// The cancel flag: once set, the call returns [`Error::Cancelled`], whatever else happened.
    pub cancel: ifpdf_host::Cancel,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            annotations: true,
            layers: LayerChoice::default(),
            limits: Limits::default(),
            cancel: ifpdf_host::Cancel::new(),
        }
    }
}

/// The limits of [`page_text`], inclusive.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// The limits of the content interpreter, as `ifpdf_render::Options::content`.
    pub content: ifpdf_content::Limits,
    /// The glyphs of the list, 2^22; a glyph with several characters of Unicode text counts once
    /// for each. At the limit the list takes about half a gigabyte in long shows and 1.3 GB when
    /// every show holds one glyph.
    pub glyphs: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            content: ifpdf_content::Limits::default(),
            glyphs: 1 << 22,
        }
    }
}

/// The text of a page ([`page_text`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct PageText {
    /// In drawing order, which is the order of [`Run::place`]. The runs of a pattern cell follow
    /// the run or the object the cell paints.
    pub runs: Vec<Run>,
    /// The fonts of the runs, each once, in order of first use.
    pub fonts: Vec<Font>,
    /// The warnings of the page content and of this call (`text.*`).
    pub warnings: Vec<Warning>,
}

/// The glyphs of one text show (`Tj`, `TJ`, `'`, `"`): one font, size, matrix and rendering mode.
/// Neighbouring shows are not joined, even when they continue one word.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub place: Place,
    /// Index in [`PageText::fonts`].
    pub font: usize,
    pub size: Size,
    /// The direction of the baseline on the page as it is shown, `/Rotate` applied: degrees
    /// counter-clockwise from the left-to-right direction, in (-180, 180].
    pub angle: f64,
    /// The letters are mirror images.
    pub mirrored: bool,
    /// Vertical writing: the letters stand on their baselines (`angle`), the line runs down, at
    /// `angle` - 90 degrees.
    pub vertical: bool,
    /// The text rendering mode, 0 to 7 (ISO 32000-2, Table 104).
    pub mode: u8,
    /// Set for text inside a tiling pattern cell: the run is one copy, at the place of the cell
    /// itself, and repeats at every whole multiple of these steps inside the area the pattern
    /// paints.
    pub pattern: Option<Tiling>,
    /// The height of a lower case letter and of a capital at this size, points on the page. `None`
    /// for Type 3 and where neither a letter nor the descriptor gives one; a composite font
    /// without `/ToUnicode` is never measured.
    pub x_height: Option<Height>,
    pub cap_height: Option<Height>,
    /// The Unicode text of the run: what the file gives, glyph after glyph.
    pub text: String,
    pub glyphs: Vec<Glyph>,
}

impl Run {
    /// Rendering mode 3: neither filled nor stroked (ISO 32000-2, 9.3.6).
    pub fn invisible(&self) -> bool {
        self.mode == 3
    }

    /// The part of `text` that glyph `index` stands for; `None` when the file does not tell.
    pub fn unicode(&self, index: usize) -> Option<&str> {
        let (from, to) = self.glyphs.get(index)?.text;
        self.text
            .get(from as usize..to as usize)
            .filter(|part| !part.is_empty())
    }
}

/// The effective text size in points (1/72 inch) on the page: the text size times the text matrix,
/// every matrix around it and `/UserUnit`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    /// Across the baseline: the size of the letters, what "8 pt" names. A slant does not change it.
    pub height: f64,
    /// Along the baseline, horizontal scaling (`Tz`) included; equal to `height` for undistorted
    /// text.
    pub width: f64,
}

/// The steps of a tiling pattern, vectors in the page's default user space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tiling {
    pub x: [f64; 2],
    pub y: [f64; 2],
}

/// The height of a letter at the size of a run.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Height {
    /// The top of the letter above the baseline at the run's size, points on the page.
    pub points: f64,
    pub from: HeightFrom,
}

/// Where a height comes from.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeightFrom {
    /// Measured on the outline of this letter, in the font the engine draws with: `x` or `H`, or
    /// another letter with a flat top where the font lacks them.
    Outline(char),
    /// `/XHeight` or `/CapHeight` of the font descriptor: what the file claims, not measured. A
    /// value of 0 or below counts as absent.
    Descriptor,
}

/// A glyph of a run.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    /// The character code; for a Type 0 font the code the string holds, before its CMap.
    pub code: u32,
    /// The glyph origin in the page's default user space: the space of `/MediaBox`, before
    /// `/UserUnit` and `/Rotate`. `ifpdf_render::geometry` gives the matrix from this space to
    /// the pixels of a render. `None`: the place is unknown (a font without widths whose program
    /// cannot be read stands before it on the line).
    pub origin: Option<[f64; 2]>,
    /// The box of the outline the engine draws, in the same space: the corners left-bottom,
    /// right-bottom, right-top, left-top as the letter reads, the sides along and across the
    /// baseline. It is exact: the extrema of the unhinted curves, not their control points, so a
    /// height can be measured by it. The line width of a stroked mode is not counted. `None` for a
    /// glyph that draws nothing (a space), for Type 3 and where the outline or the place is
    /// unknown.
    pub quad: Option<[[f64; 2]; 4]>,
    /// The range in [`Run::text`].
    text: (u32, u32),
}

/// A font of [`PageText::fonts`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    /// The font dictionary, as `[num, gen]`; `None` for a direct one.
    pub object: Option<[u32; 2]>,
    /// `/BaseFont` (Type 3: `/Name`) as in the file, subset prefix included; empty when absent.
    pub name: String,
    /// `name` without the subset prefix (`ABCDEF+`); equal to `name` when there is none.
    pub plain_name: String,
    /// [`FontKind::Type3`]: glyphs are drawings, the size of a run says little about their height.
    pub kind: FontKind,
    /// The file embeds a program for the font.
    pub embedded: bool,
    /// The font file the engine draws with instead: the font is not embedded, or its program
    /// cannot be read. Boxes and measured heights are the substitute's, not the named font's.
    pub substitute: Option<String>,
}

/// Why [`page_text`] gives no list.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// `text.cancelled`.
    Cancelled,
    /// `text.limit`: no part of the list is returned.
    Limit { what: String, need: u64, limit: u64 },
    /// `text.options`: a layer of [`LayerChoice::States`] is not in the catalog `/OCGs`.
    Options(String),
    /// The code of the document model (`pdf.*`).
    Pdf(ifpdf_model::Error),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Cancelled => "text.cancelled",
            Error::Limit { .. } => "text.limit",
            Error::Options(_) => "text.options",
            Error::Pdf(error) => error.kind.code(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cancelled => f.write_str("the text list is cancelled"),
            Error::Limit { what, need, limit } => {
                write!(f, "{what}: {need} needed, the limit is {limit}")
            }
            Error::Options(text) => f.write_str(text),
            Error::Pdf(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Error {
        Error::Pdf(error)
    }
}

/// A limit of the fonts, which does not tell the need.
fn limit_error(what: &str, limit: u64) -> Error {
    Error::Limit {
        what: format!("fonts: {what}"),
        need: limit.saturating_add(1),
        limit,
    }
}

/// The text of `page`: every text show a render of the page executes, in drawing order.
///
/// Counted: text in form XObjects, in tiling pattern cells (once per cell, not per tile) and in the
/// annotation appearances a print shows, those the engine builds itself for an annotation without
/// `/AP` included (a form field's value, a `FreeText`). Not counted: text in content hidden by
/// `options.layers`, in the group of a soft mask and inside the glyph procedures of a Type 3 font.
/// Text outside the page boxes, clipped away or painted over is listed: the call does not look at
/// what stays visible.
///
/// A font that cannot be read spoils its own runs: they stay in the list without boxes and
/// heights, with one `text.font` warning. Broken content for which a render refuses the page gives
/// a `text.content` warning at its place, not an error: the operator or the annotation was skipped,
/// so text may be missing, or stand under the font set before. `text.annotation`: the appearance of
/// an annotation is left out, because the engine does not draw it or its place cannot be told from
/// the page alone.
///
/// Runs on the calling thread; the cost is close to one pass over the page content.
pub fn page_text(doc: &Document, page: &Page<'_>, options: &Options) -> Result<PageText, Error> {
    let found = list(doc, page, options);
    // Cancel wins: the interpreter reports it as an error of its own, and late in a page it may
    // not see the flag at all.
    if options.cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    found
}

fn list(doc: &Document, page: &Page<'_>, options: &Options) -> Result<PageText, Error> {
    let (layers, mut warnings) = doc.chosen_layers(&options.layers).map_err(|e| match e {
        LayerChoiceError::Pdf(error) => Error::Pdf(error),
        unknown => Error::Options(unknown.to_string()),
    })?;
    let limits = ifpdf_font::Limits::default();
    let unready = |error: &dyn fmt::Display| {
        Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            format!("page fonts: {error}"),
        ))
    };
    let library = ifpdf_font::Library::new(&limits.freetype).map_err(|e| unready(&e))?;
    let fonts = ifpdf_font::Fonts::new(doc, &library, &limits).map_err(|e| unready(&e))?;
    let mut interpreter = Interpreter::with_layers(
        doc,
        layers,
        ifpdf_content::Options {
            limits: options.limits.content,
            annotations: options.annotations,
            ..ifpdf_content::Options::default()
        },
    );
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    interpreter.set_cancel(options.cancel.clone());
    let mut walk = Walk::new(fonts, options.limits, page.rotate(), page.user_unit());
    let outcome = interpreter.run(page, &mut walk);
    if let Some(error) = walk.error.take() {
        return Err(error);
    }
    let outcome = outcome?;
    content_warnings(&outcome, &mut warnings);
    // Before the heights: those ask codes that are not on the page.
    warnings.extend(walk.fonts.text_warnings());
    if outcome.features.contains(&Feature::AnnotationFixedPrint) {
        let mut at = 0;
        let mut fixed = walk.fixed.iter().copied().peekable();
        walk.runs.retain(|_| {
            let drop = fixed.next_if_eq(&at).is_some();
            at += 1;
            !drop
        });
    }
    // The cells of a show run before the show is over.
    if !walk.runs.is_sorted_by(|a, b| a.place <= b.place) {
        walk.runs.sort_by(|a, b| a.place.cmp(&b.place));
    }
    let fonts = finish(doc, &mut walk, &mut warnings)?;
    Ok(PageText {
        runs: walk.runs,
        fonts,
        warnings,
    })
}

/// The warnings of the page content. A repair for which a render refuses the page becomes
/// `text.content`: the render's own rule, all but the drawn kinds.
fn content_warnings(outcome: &Outcome, warnings: &mut Vec<Warning>) {
    let refuses = outcome.features.contains(&Feature::GsRepair);
    let drawn = |text: &str| {
        outcome.drawn.iter().any(|base| {
            text.strip_prefix(base.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(" (more such cases"))
        })
    };
    for repair in &outcome.repairs {
        let mut warning = repair.clone();
        if refuses && warning.code == "pdf.gs_repair" && !drawn(&warning.text) {
            warning.code = "text.content";
        }
        warnings.push(warning);
    }
    warnings.extend_from_slice(&outcome.warnings);
    for (feature, text) in [
        (
            Feature::AnnotationFixedPrint,
            "Watermark with /FixedPrint: its text is left out, its place depends on the sheet of a print (ISO 32000-2 12.5.6.22)",
        ),
        (
            Feature::AnnotationNoRotate,
            "annotation with the NoRotate flag on a page with /Rotate: its text is left out, the engine does not place it (ISO 32000-2 12.5.3)",
        ),
        (
            Feature::AnnotationSynth,
            "annotation whose appearance the engine does not draw: its text is left out (ISO 32000-2 12.5.5)",
        ),
    ] {
        if outcome.features.contains(&feature) {
            warnings.push(Warning {
                code: "text.annotation",
                text: text.to_owned(),
                object: None,
                offset: None,
            });
        }
    }
}

/// The fonts of the runs in order of first use, and the heights of the runs.
fn finish(
    doc: &Document,
    walk: &mut Walk<'_, '_>,
    warnings: &mut Vec<Warning>,
) -> Result<Vec<Font>, Error> {
    let mut fonts = Vec::new();
    let mut known: Vec<Option<(usize, heights::Heights)>> = vec![None; walk.used.len()];
    for run in &mut walk.runs {
        let (Some(slot), Some(used)) = (known.get_mut(run.font), walk.used.get(run.font)) else {
            continue;
        };
        let (at, heights) = match *slot {
            Some(found) => found,
            None => {
                let heights = heights::heights(doc, &mut walk.fonts, used)?;
                let font = font(doc, &mut walk.fonts, used);
                if let Some(why) = &used.broken {
                    warnings.push(Warning {
                        code: "text.font",
                        text: format!(
                            "font {}: {why}: what cannot be read has no boxes",
                            font.name
                        ),
                        object: used.font.object(),
                        offset: None,
                    });
                }
                let found = (fonts.len(), heights);
                fonts.push(font);
                *slot = Some(found);
                found
            }
        };
        run.font = at;
        // Without an area there is no height: `Size::width` is 0 where the baseline has no length.
        if run.size.height > 0.0 && run.size.width > 0.0 {
            let [x_height, cap_height] = heights.map(|height| {
                height.map(|(points, from)| Height {
                    points: points * run.size.height,
                    from,
                })
            });
            run.x_height = x_height;
            run.cap_height = cap_height;
        }
    }
    Ok(fonts)
}

fn font(doc: &Document, fonts: &mut ifpdf_font::Fonts<'_, '_>, used: &Used) -> Font {
    let font = &used.font;
    let key: &[u8] = if font.kind == FontKind::Type3 {
        b"Name"
    } else {
        b"BaseFont"
    };
    // The stand-in for a font name that is not found has a dictionary of the engine's own.
    let value = (!font.stands_in()).then_some(&font.value);
    let name = value
        .and_then(|value| value.key(key))
        .and_then(|value| resolve(doc, value))
        .and_then(|value| Some(value.object()?.as_name()?.to_vec()))
        .map(|name| String::from_utf8_lossy(&name).into_owned())
        .unwrap_or_default();
    // ISO 32000-2, 9.9.2: six upper case letters and a plus sign.
    let plain_name = match name.split_once('+') {
        Some((prefix, rest))
            if prefix.len() == 6 && prefix.bytes().all(|b| b.is_ascii_uppercase()) =>
        {
            rest.to_owned()
        }
        _ => name.clone(),
    };
    Font {
        object: font.object().map(|id| [id.num, u32::from(id.r#gen)]),
        name,
        plain_name,
        kind: font.kind,
        embedded: fonts.embeds_program(font),
        substitute: used.substitute.map(str::to_owned),
    }
}
