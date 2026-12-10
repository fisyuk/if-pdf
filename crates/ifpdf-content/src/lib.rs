//! An interpreter of PDF page content on the document model (`ifpdf-model`): the graphics state with
//! `OP`/`OPM`, the drawing events with the source colour, the regions (forms, pattern cells, Type 3
//! glyphs, soft masks, annotations), the operator spans and the page colourants, the plates of
//! Ghostscript 10.08.0 `tiffsep`.
//!
//! One pass over a page: the content, then the printable annotations. The events go to the sink
//! [`Sink`]; at the entry into a region it may answer 'skip'.
//!
//! The defect rule is 'four cases' and the reading of 'outside the structure' (`docs/DECISIONS.md`,
//! 2026-11-27; brief S1-12, item 8): 1 is executed; 1≠ is as gs, `pdf.gs_reading`; 2 is as gs,
//! `pdf.content`; A is as the standard, `pdf.content`; G is `pdf.gs_repair` in
//! [`Outcome::repairs`], the operator is skipped; P is `pdf.gs_limit`, by the standard; C is a
//! valid input where gs contradicts the standard: by the standard, [`BY_STANDARD`]
//! (`pdf.by_standard`; Ilya's decision of 2026-11-29 'the standard outranks gs'). A gs repair kind
//! measured on synthetics is drawn as gs draws it (DECISIONS 2026-12-09, "gs repairs, general
//! rule"): `pdf.gs_repair` in [`Outcome::repairs`], its text in [`Outcome::drawn`], the page does
//! not refuse; among them a name that is not in the form resources, taken from the calling streams
//! (decision 2026-11-28; [`caller_resources`]). A page refusal (`Err`) is only object-reading
//! errors, decompression errors and the [`Limits`] limits.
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

mod census;
#[doc(hidden)]
pub mod cmap;
mod color;
pub mod compositor;
mod content;
pub mod edit;
mod events;
mod font;
mod force;
mod image;
mod inks;
mod matrix;
mod memo;
mod ops;
mod read;
mod run;
mod space;
mod state;
pub mod substitute;
mod text;

use std::collections::BTreeSet;

use ifpdf_model::{Document, Error, Layers, Name, Page, Read, Warning};

/// The code of class C 'by the standard, gs differs' (Ilya's decision of 2026-11-29 'the standard
/// outranks gs'; the code is the coordinator's decision, `docs/tasks/S1-15/review.md`): on
/// a valid input the engine does what ISO 32000 says, and gs 10.08.0 does otherwise. The text is
/// 'by the standard (ISO 32000-1 §…), gs differs: …'. `pdf.gs_limit` is only for the limits and
/// refusals of gs itself.
pub const BY_STANDARD: &str = "pdf.by_standard";

pub use census::Feature;
pub use color::{
    Color, ColorSpace, Derived, PROCESS_NAMES, PatternRef, Src, cmyk_process_space, colorant_key,
    ink_name, no_ink, none_prefix, process, process_place, spot,
};
pub use events::{
    Caller, CellTransparency, Flow, Lookup, NoSink, Operator, Paint, PaintKind, Pos, Scope, Sink,
    Span, StreamRef, Tile, TileAt, Tiling,
};
pub use font::{
    CMapKind, Font, FontKind, Glyph, GlyphGs, Type3, encoding_names, undrawn_font_filter,
};
pub use force::Force;
pub use image::{Image, Masks};
pub use inks::First;
pub use matrix::Matrix;
pub use run::{DEFAULT_RGB_BY_STANDARD, ScopeKey};
pub use space::DefaultKey;
pub use state::{
    Alpha, BlackPoint, Clip, Dash, DeviceParams, FillRule, GState, Group, Line, Overprint, Path,
    Segment, SoftMask, TextGs, TextState,
};
pub use substitute::Substitute;
pub use text::{CLIP_NO_GLYPHS, CMAP_CODE_TEXT, cid_gx};

/// The limits of a page run (brief S1-12, item 9). All are inclusive: the limit value is `Ok`, one
/// more is `ErrorKind::Limit`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Executed operators, including form repeats: 2^28.
    pub operators: u64,
    /// The items read: `Parsed::items` of each object that the run read in full, the subtree of a
    /// direct page value in a foreign holder (the dictionary of a direct page in `/Kids`, an
    /// inherited direct `/Resources`; brief S1-31, R1) and the `/OCGs` weights at `visible` memory
    /// misses: 4 000 000.
    pub items: usize,
    /// The bytes of decompressed streams, each once: 256 MiB.
    pub decoded: usize,
    /// The segments in open paths, clip chains and text clip glyphs of all regions of the run
    /// together (diff review of S1-12, item 8): 2^20. A repeated `W`/`W*` in one path is a segment
    /// (item 6). It was 2^22: a clip node costs about 400 bytes, and 2^22 nodes are 1.6 GB
    /// (re-check of the diff review, N5); the corpus has up to 13 803, a margin of 76×. The nodes
    /// of the clip chains of all frames are in the same limit as a separate count: a text clip node
    /// without glyphs carries no segments.
    pub segments: usize,
    /// The nesting of regions: 1 024.
    pub depth: usize,
    /// The depth of `q` of all streams together: 100 000.
    pub saves: usize,
    /// The depth of `BMC`/`BDC`: 100 000.
    pub marks: usize,
    /// The limits of operand values: `items`, `value_items`, `depth` of `ifpdf-cos`.
    pub operands: ifpdf_model::Limits,
    /// The bytes that passed through the lexer, including the repeats of forms, cells, glyphs and
    /// annotations and the data of inline images: a region repeat costs in proportion to its size
    /// (security review of S1-12, item 3). 2^34: the corpus has up to 7.3 MB (`prod-1`), a margin
    /// of 2 300×, as for the operators.
    pub bytes: u64,
    /// The glyphs shown, including hidden ones and those in repeats: 2^28; the corpus has up to 102
    /// 034, a margin of 2 600×.
    pub glyphs: u64,
    /// The distinct entries in [`Outcome::warnings`] and [`Outcome::repairs`] together; beyond
    /// that, only a count by code, one entry per code (security review of S1-12, item 2): 4 096;
    /// the corpus has up to 38.
    pub warnings: usize,
    /// The bytes (an estimate) that the run holds in its own structures by file data: the memory of
    /// the contexts and found resources, the caches of what was parsed (spaces, ExtGState, fonts,
    /// patterns, shadings, forms, images), the `visible` and repeat-skip keys, the registration of
    /// colourants (diff review of S1-12, the coordinator's decision). The parsed objects (`items`),
    /// decompressed streams (`decoded`), segments and stacks are not included: they have their own
    /// limits. 256 MiB.
    pub held: usize,
    /// The executions of tiling pattern cells per page (brief S1-49, part 3, rule 8): 2^24. The
    /// number of fill tiles is counted before they are executed.
    pub tiles: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            operators: 1 << 28,
            items: 4_000_000,
            decoded: 256 * 1024 * 1024,
            segments: 1 << 20,
            depth: 1024,
            saves: 100_000,
            marks: 100_000,
            operands: ifpdf_model::Limits::default(),
            bytes: 1 << 34,
            glyphs: 1 << 28,
            tiles: 1 << 24,
            warnings: 4096,
            held: 256 * 1024 * 1024,
        }
    }
}

/// The run parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub limits: Limits,
    /// Run the printable annotations.
    pub annotations: bool,
    /// The initial device matrix of the gs chain: 72 dpi without a flip, the identity.
    pub device: [f64; 6],
}

impl Default for Options {
    fn default() -> Self {
        Options {
            limits: Limits::default(),
            annotations: true,
            device: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }
}

/// The work of a page run; it does not depend on the cache, the call order or the threads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Spent {
    pub operators: u64,
    /// The items read, see [`Limits::items`]. A foreign holder, the nearest indirect object with
    /// the direct page value, a `/Pages` node or an indirect `/Kids` array, is not charged by the
    /// run unless it came to it by a reference: its parse is the work of the model, so the count is
    /// a function of one page, not of the layout of the tree (brief S1-31, R1–R2).
    pub items: usize,
    pub decoded: usize,
    /// The largest number of segments per run.
    pub segments: usize,
    /// The bytes through the lexer, with repeats.
    pub bytes: u64,
    /// The glyphs shown, with repeats.
    pub glyphs: u64,
    /// The bytes held (an estimate), see [`Limits::held`].
    pub held: usize,
    /// The largest estimate of the run memory per run, in bytes: the held (`held`), the objects
    /// read (for a direct page value in a foreign holder, an estimate of its subtree, brief S1-31,
    /// R4), the `/Contents` join and the live structures: the operand stack, deferred showings,
    /// saved states, frames, paths, clips, text clip glyphs. Without decompressed streams
    /// (`decoded`). It is compared with what was really allocated in the A6 bombs (re-check of the
    /// diff review of S1-12).
    pub memory: usize,
}

/// The page colourants: the `tiffsep` plates (brief S1-12, item 7).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Inks {
    /// The spot colourants in order of the first registration.
    pub spots: Vec<Name>,
    /// Beyond the capacity N: gs loses them (class G).
    pub dropped: Vec<Name>,
    /// A Separation `/All` was set.
    pub all: bool,
    /// The capacity N; `None` means there were no registrations.
    pub capacity: Option<usize>,
    /// The first registration of each spot colourant of `spots`, in the same order (brief S1-15,
    /// R10 item 11): the space, the component, the intent. `None` is a `/Colorants` entry that did
    /// not parse as a Separation.
    pub first: Vec<Option<First>>,
}

/// The result of a run.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// `pdf.content`, `pdf.gs_reading`, `pdf.gs_limit`, `pdf.oc` and the warnings of the objects
    /// read, without repeats, in order of appearance.
    pub warnings: Vec<Warning>,
    /// Only `pdf.gs_repair`.
    pub repairs: Vec<Warning>,
    /// The base texts of the drawn gs repair kinds met on the page, without repeats (DECISIONS
    /// 2026-12-09, "S1-96, R2"): a kind measured equal to gs on synthetics is drawn as gs draws it,
    /// by default; its note stays in [`Outcome::repairs`] (with the summary `… (more such cases:
    /// N)` beyond the first ones), without the census flag `gs_repair`. A text that a refused
    /// shape of the same kind also wrote on the page is left out, so the refusal keeps its kind.
    /// A note of [`Outcome::repairs`] whose text is not one of these is a kind that fails the page
    /// without the draft option.
    pub drawn: Vec<String>,
    pub features: BTreeSet<Feature>,
    pub spent: Spent,
    /// The paint operations where the space by `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the
    /// standard (the resources of the current stream, ISO 32000-2 §8.6.5.6; Gray and CMYK in a soft
    /// mask group do not replace) is not the same as in gs (the stream chain, measurement Sh0.6 of
    /// brief S1-34; step 0 of part 2 of S1-49): their pixels may differ from the gs reference. For
    /// JPX without `/ColorSpace` it is an upper estimate. In gs mode ([`Interpreter::set_gs_mode`])
    /// it is 0.
    pub default_gs_differs: u64,
    /// The executions of a pattern cell inside a cell of the same object (a pattern colour at the
    /// start of the cell, ISO 32000-2 §8.7.3.1 b; brief S1-73 P1, T6): there is no cycle, the
    /// pattern is set above its cell, and by the standard the cell is painted; gs leaves it empty
    /// (measurement t6s, `docs/tasks/S1-73/method/s173_syn.py`). In gs mode
    /// ([`Interpreter::set_gs_mode`]) it is 0: the cell is empty, as in gs.
    pub pattern_nested: u64,
    /// `gs` operators executed inside the current stream's open text object whose `TK`
    /// differs from the current value: by ISO 32000-2 §9.3.8 that `TK` "shall be ignored
    /// between the BT and ET operators", so the value stays; gs applies it at once
    /// (measurement t5, `docs/tasks/S1-73/method/s173_syn.py`; brief S1-73-P3, D1). Other keys
    /// of the same `ExtGState` apply. In gs mode ([`Interpreter::set_gs_mode`]) the value is
    /// applied at once and the count is 0.
    pub tk_in_text: u64,
    /// The searches of a resource by name in a form without its own `/Resources` or in a stream
    /// above it, where by the standard (a form without its own `/Resources` takes the page
    /// dictionary, ISO 32000-2 §7.8.3; decision 2026-12-05) something other is found than by the gs
    /// rule (the dictionary of the calling stream, measurement S1-22): the objects differ, only one
    /// search missed, or the search by the gs rule ends with a read error (part Ts6 of S1-50; diff
    /// review of Ts6). With the gs rule ([`Interpreter::set_form_resources_gs`]) it is 0. A form
    /// whose `/Resources` is null or refers to an undefined object is not counted: its difference
    /// is its own `pdf.by_standard` (brief S1-117, D2).
    pub form_resources_differs: u64,
    /// The replaced `/DefaultGray` and `/DefaultCMYK` with a profile (ICCBased, CalGray): the key
    /// and the default space, once per space, in order of the first replacement (brief S1-49, part
    /// 2; Ilya's decision of 2026-12-03): the renderer writes the note `render.default_applied` by
    /// them, after comparing the CMYK profile with the output one. JPX without `/ColorSpace` is not
    /// included (`colr` is known to the renderer, `Image::default_cmyk`).
    pub default_applied: Vec<(DefaultKey, std::sync::Arc<ColorSpace>)>,
    /// The colour space of the page group (`/Group` with `/S /Transparency`): `/CS`, else the
    /// non-standard `/ColorSpace` gs reads, as read; `None` — no such group or key, or a space
    /// that does not parse. The render decides by it whether the page group acts without
    /// transparency in the resources (S1-50 C9, ISO 32000-2 §11.4.7, Table 145).
    pub page_cs: Option<std::sync::Arc<ColorSpace>>,
    pub inks: Inks,
}

/// Whether `warning` is one of the two notes of a name taken from the resources of the calling
/// stream (decision 2026-11-28; DECISIONS 2026-12-09, "One warning code for gs repairs"; brief
/// S1-102, K15): a nested stream without `/Resources` that takes the caller's, and a name missing
/// from a form's resources found in a calling stream. A drawn `pdf.gs_repair`; the search that went
/// below the frame of a cell, glyph or mask is not one of them. The rule changes what no program
/// accepts, so a converter that refuses a repair inside a text object may let these pass.
pub fn caller_resources(warning: &Warning) -> bool {
    warning.code == "pdf.gs_repair" && warning.text.contains(ops::search::CALLER)
}

/// The document interpreter. Page runs are independent; `Send + Sync`.
#[derive(Debug)]
pub struct Interpreter<'d> {
    doc: &'d Document,
    layers: Layers<'d>,
    options: Options,
    /// The gs mode (brief S1-34, R10; brief S1-49, part 2): `/DefaultGray`, `/DefaultRGB`,
    /// `/DefaultCMYK` by the gs chain.
    pub(crate) gs_mode: bool,
    /// The gs rule for a form without its own `/Resources` (part Ts6 of S1-50): the dictionary of
    /// the calling stream instead of the page.
    pub(crate) form_resources_gs: bool,
    /// The gs reading of what gs draws ([`Interpreter::set_gs_reading`]).
    pub(crate) gs_reading: bool,
    /// The stop variant of the document ([`Document::gs_stop`]): a content kind gs stops on under
    /// `-dPDFSTOPONERROR` refuses ([`crate::run::Run::stop_repair`]; brief S1-121, D5).
    pub(crate) gs_stop: bool,
    /// The appearances a viewer makes ([`Interpreter::set_viewer_appearances`]).
    pub(crate) viewer_appearances: bool,
    /// Forced painting rules ([`Interpreter::set_force`]); the default changes nothing.
    pub(crate) force: Force,
}

/// `Interpreter` is shared between threads: a compile-time check.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Interpreter<'_>>();
    shared::<Outcome>();
};

impl<'d> Interpreter<'d> {
    /// The layers for printing are read once.
    pub fn new(doc: &'d Document, options: Options) -> Result<Read<Interpreter<'d>>, Error> {
        let layers = doc.layers()?;
        let warnings = layers.warnings().to_vec();
        Ok(Read {
            value: Interpreter {
                doc,
                layers,
                options,
                gs_mode: false,
                form_resources_gs: false,
                gs_reading: false,
                gs_stop: doc.gs_stop(),
                viewer_appearances: false,
                force: Force::default(),
            },
            warnings,
        })
    }

    /// The gs mode is only for comparison with the reference (the test stand, tests; brief S1-34,
    /// R10; brief S1-49, part 2): where `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the
    /// standard differ from gs ([`Outcome::default_gs_differs`]), the gs rule (the stream chain up
    /// to the page) applies, the count is 0. Form repeats are not skipped.
    #[doc(hidden)]
    pub fn set_gs_mode(&mut self, on: bool) {
        self.gs_mode = on;
    }

    /// The gs rule for a form without its own `/Resources` is only for comparison with the
    /// reference (the test stand, tests; part Ts6 of S1-50): the form takes the dictionary of the
    /// calling stream (as gs, measurement S1-22), a find at a caller with resources is a drawn
    /// `pdf.gs_repair` ([`caller_resources`]); the count [`Outcome::form_resources_differs`] is 0.
    /// A form whose `/Resources` is null or refers to an undefined object takes no resources under
    /// this rule, not the caller's: its names are undefined (brief S1-117, D2). By default the
    /// standard applies: the page dictionary (ISO 32000-2 §7.8.3).
    #[doc(hidden)]
    pub fn set_form_resources_gs(&mut self, on: bool) {
        self.form_resources_gs = on;
    }

    /// The gs reading of the content kinds that gs draws and the standard does not define
    /// (DECISIONS 2026-12-09, "gs repairs, general rule"; brief S1-102, D4), off by default: a
    /// number in exponent form in content is read as its value (K5), and a form XObject whose
    /// first filter is `/XXXDecode`, `/BCPDecode`, `/TBCPDecode`, `/ReusableStreamDecode`,
    /// `/PixelDifferenceDecode` or `/NullEncode` is skipped (K6), each with a `pdf.gs_repair` note
    /// in [`Outcome::repairs`] whose text is in [`Outcome::drawn`]. Off, the operand is not parsed
    /// (a refusing `pdf.gs_repair`) and the form fails the page (`pdf.unsupported`), as before.
    /// The renderer, `info` and the gs command-line devices that draw or read the page set it;
    /// editing, conversion and checks keep the default.
    pub fn set_gs_reading(&mut self, on: bool) {
        self.gs_reading = on;
    }

    /// The appearance a viewer makes for a print annotation without `/AP`, where ISO 32000-2
    /// defines it and gs 10.08 draws the same (brief S1-109 P2), off by default: the border of a
    /// `Link` (ISO 32000-2 §12.5.4, Tables 166 and 168; the shapes of measure `s1109_link`). It
    /// is executed after the page content as operators whose spans point to the annotation
    /// dictionary, which is not a stream. So only a consumer that draws the page turns it on,
    /// never one that checks, converts or edits by span: off, such an annotation stays
    /// [`Feature::AnnotationSynth`] and no operator of it reaches the sink, as before.
    pub fn set_viewer_appearances(&mut self, on: bool) {
        self.viewer_appearances = on;
    }

    /// Forced painting rules of every later run of this interpreter: explicit printer's
    /// options, off by default (see [`Force`]). `inks` and `census` ignore the `drop_*`
    /// fields.
    pub fn set_force(&mut self, force: Force) {
        self.force = force;
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    /// A page run: the events go to `sink`.
    pub fn run(&self, page: &Page<'d>, sink: &mut dyn Sink) -> Result<Outcome, Error> {
        self.run_measured(page, sink).0
    }

    /// The page colourants: a run where the repeats of regions with the same input are skipped
    /// (decision 9). `inks` equal `run`; `warnings` and `features` too, except the repeats of soft
    /// mask groups (`inks` runs them once per input, R3 item 7 of brief S1-20).
    pub fn inks(&self, page: &Page<'d>) -> Result<Outcome, Error> {
        self.inks_measured(page).0
    }

    /// The census of a page with a sink (brief S1-9, R2): the repeats of regions are skipped, as
    /// with [`Interpreter::inks`], but the repeat key also knows the signature of the fill and
    /// stroke space, the root of the region (a page or an annotation) and 'inside a Type 3 glyph
    /// shown in `Tr 3`/`Tr 7`'. The set of event facts (the context, the kind of painting, the
    /// visibility, the colours, the images, the fonts) equals that of [`Interpreter::run`]; the
    /// `inks` equal those of `inks`; `features`, `warnings` and `repairs` as sets lie between those
    /// of `inks` and `run`.
    pub fn census(&self, page: &Page<'d>, sink: &mut dyn Sink) -> Result<Outcome, Error> {
        self.census_measured(page, sink).0
    }

    /// As [`Interpreter::run`], and the run work, also on a refusal.
    pub fn run_measured(
        &self,
        page: &Page<'d>,
        sink: &mut dyn Sink,
    ) -> (Result<Outcome, Error>, Spent) {
        run::Run::new(self, page, sink, run::Repeats::Run).execute()
    }

    /// As [`Interpreter::inks`], and the run work, also on a refusal.
    pub fn inks_measured(&self, page: &Page<'d>) -> (Result<Outcome, Error>, Spent) {
        let mut sink = NoSink;
        run::Run::new(self, page, &mut sink, run::Repeats::Inks).execute()
    }

    /// As [`Interpreter::inks_measured`], with the ICCBased check `icc` (S1-50 C7, ISO
    /// 32000-2 §8.6.5.5, Table 65): an ICCBased that registers no plates itself, whose
    /// `/Alternate` chain (≤ 8 deep, the alternate with `/N` components, not Pattern) ends in a
    /// space with plates, asks `icc` at the capacity scan and once per space set; `true` —
    /// its profile is not processed, the alternate paints and its plates count and register.
    /// Without the check (the other runs) such an ICCBased registers none.
    pub fn inks_measured_icc(
        &self,
        page: &Page<'d>,
        icc: &mut dyn FnMut(&ColorSpace) -> bool,
    ) -> (Result<Outcome, Error>, Spent) {
        let mut sink = NoSink;
        run::Run::new(self, page, &mut sink, run::Repeats::Inks)
            .with_icc(icc)
            .execute()
    }

    /// As [`Interpreter::census`], and the run work, also on a refusal.
    pub fn census_measured(
        &self,
        page: &Page<'d>,
        sink: &mut dyn Sink,
    ) -> (Result<Outcome, Error>, Spent) {
        run::Run::new(self, page, sink, run::Repeats::Census).execute()
    }
}
