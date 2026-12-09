//! Information about a PDF without rendering (brief S1-9): pages and boxes, inks (plates and
//! visible drawing), drawing colour spaces, transparency and overprint, fonts, images, layers,
//! annotations, the version, `/ID`, `/Info`, XMP, output intents.
//!
//! The source of the information is the document model (`ifpdf-model`) and the interpreter census
//! (`ifpdf-content`, [`ifpdf_content::Interpreter::census`]) with an event sink; there is no resource
//! walk of its own (R1). A document the core does not read is a refusal; a page is an entry with an
//! error (R11). The same input gives byte-identical data (R13).
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())?;
//! println!("{}", serde_json::to_string_pretty(&report.data)?);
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

mod data;
mod doc;
mod icc;
mod notes;
mod pages;
mod read;
mod sink;
mod text;
mod xmp;

use std::borrow::Cow;

use ifpdf_content::{Interpreter, Options, Spent};
use ifpdf_model::{Document, Error};

pub use data::{
    AnnotationCount, BoxName, Boxes, ColorSpaceData, Context, Data, DeclaredBoxes, DefSource,
    FileData, FontData, ImageData, InkData, InkDefData, InkKind, IntentData, LayerData,
    MetadataData, PageData, PageError, Pages, ProfileData, Role, SCHEMA, SpaceData, State,
    ValueKind,
};
pub use icc::{Header as IccHeader, parse as icc_header};
pub use text::{name, name_bytes, text};

/// The evaluator of the equivalent of an ink definition (brief S1-43, R2): CMYK at tint 1 of the
/// space of the first registration (Separation or DeviceN) and the component number, for the
/// alternates DeviceCMYK and DeviceGray; otherwise `None`. The function evaluator lives outside
/// `ifpdf-info` (`ifpdf_inks::equivalent`): only a hook is here. The last argument is the shared
/// decompression budget for the whole `info` call (security review S1-43): the information
/// gathering holds it, the answers of the hook are cached by the value of the definition.
pub type Equivalent = fn(
    &Document,
    &ifpdf_content::ColorSpace,
    usize,
    &mut ifpdf_model::filter::Work,
) -> Option<[f64; 4]>;

/// The call limits (R12).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Limits {
    /// The limits of a page run.
    pub content: ifpdf_content::Limits,
    /// The work ceilings of the call: the sum of the census [`Spent`] over pages.
    pub ceiling: Work,
}

/// The interpreter work per call: the sum of the census [`Spent`] over pages for five quantities.
/// The ceiling of a quantity is K × P, where P is the default page limit of this quantity (R12):
/// the worst call by the known measurements is about 35 min.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Work {
    /// Operators, with repeats: 4 × 2^28 = 2^30.
    pub operators: u64,
    /// Bytes through the lexer, with repeats: 1 × 2^34 (about 20 MB/s on numbers).
    pub bytes: u64,
    /// Bytes of decompressed streams: 64 × 256 MiB = 16 GiB.
    pub decoded: u64,
    /// Elements of the objects read: 16 × 4 000 000.
    pub items: u64,
    /// Glyphs shown: 4 × 2^28 = 2^30.
    pub glyphs: u64,
}

impl Default for Work {
    /// The R12 ceilings from the default page limits.
    fn default() -> Self {
        Work::scaled(&ifpdf_content::Limits::default())
    }
}

impl Work {
    /// The R12 ceilings from the limits of page `page`: operators and glyphs 4 × P, lexer bytes 1 ×
    /// P, decompression 64 × P, elements 16 × P.
    pub fn scaled(page: &ifpdf_content::Limits) -> Work {
        Work {
            operators: page.operators.saturating_mul(4),
            bytes: page.bytes,
            decoded: (page.decoded as u64).saturating_mul(64),
            items: (page.items as u64).saturating_mul(16),
            glyphs: page.glyphs.saturating_mul(4),
        }
    }

    pub(crate) const ZERO: Work = Work {
        operators: 0,
        bytes: 0,
        decoded: 0,
        items: 0,
        glyphs: 0,
    };

    pub(crate) fn of(spent: &Spent) -> Work {
        Work {
            operators: spent.operators,
            bytes: spent.bytes,
            decoded: spent.decoded as u64,
            items: spent.items as u64,
            glyphs: spent.glyphs,
        }
    }

    pub(crate) fn plus(self, other: Work) -> Work {
        Work {
            operators: self.operators.saturating_add(other.operators),
            bytes: self.bytes.saturating_add(other.bytes),
            decoded: self.decoded.saturating_add(other.decoded),
            items: self.items.saturating_add(other.items),
            glyphs: self.glyphs.saturating_add(other.glyphs),
        }
    }

    /// The first quantity over the ceiling: the name, the sum, the ceiling.
    pub(crate) fn over(&self, ceiling: &Work) -> Option<(&'static str, u64, u64)> {
        [
            ("operators", self.operators, ceiling.operators),
            ("lexer bytes", self.bytes, ceiling.bytes),
            ("decompression bytes", self.decoded, ceiling.decoded),
            ("object items", self.items, ceiling.items),
            ("glyphs", self.glyphs, ceiling.glyphs),
        ]
        .into_iter()
        .find(|(_, sum, limit)| sum > limit)
    }
}

/// A report note: a model or census warning as is, or its own (`info.value`, `info.limit`,
/// `info.messages`); for a page, 'page N: …'.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Note {
    pub page: Option<u32>,
    pub code: Cow<'static, str>,
    pub text: String,
}

/// The outcome: the data and the notes.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub data: Data,
    pub notes: Vec<Note>,
}

/// The information about a document (R9, R11, R12). A refusal is the core code as is: an edited
/// document or a document without a file (`pdf.unsupported`), layers (`Interpreter::new`), output
/// intents. A page the core does not read and the pages beyond the call limit are entries with
/// `error`.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
/// let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())?;
/// for note in &report.notes {
///     eprintln!("Warning: {}: {}", note.code, note.text);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn info(doc: &Document, limits: &Limits) -> Result<Report, Error> {
    info_with(doc, limits, None)
}

/// [`info`] with an evaluator of the equivalents of ink definitions (brief S1-43, R2): without it
/// `definitions[].equivalent` is `null`.
pub fn info_with(
    doc: &Document,
    limits: &Limits,
    equivalent: Option<Equivalent>,
) -> Result<Report, Error> {
    let bytes = doc::unedited(doc)?;
    let mut notes = notes::Notes::default();
    for warning in doc.warnings() {
        notes.add(None, warning.code, &warning.text);
    }
    let read = Interpreter::new(
        doc,
        Options {
            limits: limits.content,
            ..Options::default()
        },
    )?;
    for warning in &read.warnings {
        notes.add(None, warning.code, &warning.text);
    }
    let mut interpreter = read.value;
    // The page report agrees with the render: the gs reading of what gs draws (brief S1-102, D4).
    interpreter.set_gs_reading(true);
    let intents = doc.output_intents()?;
    for warning in &intents.warnings {
        notes.add(None, warning.code, &warning.text);
    }
    let mut reader = read::Reader::new(doc);
    let mut file = doc::file(&mut reader, doc, bytes);
    let (document_info, document_info_kinds) = doc::document_info(&mut reader, doc);
    let (xmp, metadata) = doc::xmp(&mut reader, doc);
    let output_intents = doc::intents(&mut reader, &intents.value);
    let layers = doc::layers(&mut reader, doc)?;
    for (code, text) in reader.notes {
        notes.add(None, code, &text);
    }
    let lists = pages::collect(doc, &interpreter, limits, &mut notes, equivalent);
    // R6: `doc::file` is built before the pages are read — the repair codes come after them.
    file.repairs = notes.repairs();
    Ok(Report {
        data: Data {
            schema: SCHEMA,
            file,
            page_count: u32::try_from(doc.page_count()).unwrap_or(u32::MAX),
            unread: lists.unread,
            document_info,
            document_info_kinds,
            xmp,
            metadata,
            output_intents,
            layers,
            pages: lists.pages,
            inks: lists.inks,
            color_spaces: lists.color_spaces,
            fonts: lists.fonts,
            images: lists.images,
        },
        notes: notes.finish(),
    })
}

/// The inks of [`inks_with`] and the notes of their gathering.
#[derive(Clone, Debug, PartialEq)]
pub struct InkList {
    pub inks: Vec<InkData>,
    /// The gathering notes, as of [`info_with`] without the document-opening notes: the limit of
    /// the call, of the Separation bases, of the equivalents and of the signatures (`info.limit`),
    /// and others (diff review of S1-43 part 1, M4).
    pub notes: Vec<Note>,
}

/// Only the inks (`Data::inks`) by the same gathering as [`info_with`], but also for an edited
/// document in memory: without the 'document not edited' check and without the file information
/// (brief S1-43, R2, re-review C1). The gathering notes come with the inks.
pub fn inks_with(
    doc: &Document,
    limits: &Limits,
    equivalent: Option<Equivalent>,
) -> Result<InkList, Error> {
    let mut read = Interpreter::new(
        doc,
        Options {
            limits: limits.content,
            ..Options::default()
        },
    )?;
    // The gs reading of what gs draws (brief S1-102, D4).
    read.value.set_gs_reading(true);
    let mut notes = notes::Notes::default();
    let lists = pages::collect(doc, &read.value, limits, &mut notes, equivalent);
    Ok(InkList {
        inks: lists.inks,
        notes: notes.finish(),
    })
}

/// The output intents of the catalog, as [`info`] builds them (`Data::output_intents`, brief S1-42,
/// R4): the same parsing, cache and profile limit; an edited document is not refused (brief S1-45,
/// R9). The notes are the model warnings about the set and the parsing notes.
pub fn output_intents(doc: &Document) -> Result<(Vec<IntentData>, Vec<Note>), Error> {
    let intents = doc.output_intents()?;
    let mut notes = notes::Notes::default();
    for warning in &intents.warnings {
        notes.add(None, warning.code, &warning.text);
    }
    let mut reader = read::Reader::new(doc);
    let data = doc::intents(&mut reader, &intents.value);
    for (code, text) in reader.notes {
        notes.add(None, code, &text);
    }
    Ok((data, notes.finish()))
}

/// The parsing of the catalog XMP, as [`info`] builds it (`Data::metadata`, brief S1-42):
/// `gts_pdfx_version` is the PDF/X claim of the packet (brief S1-45, R9).
pub fn metadata(doc: &Document) -> Result<(MetadataData, Vec<Note>), Error> {
    let mut reader = read::Reader::new(doc);
    let (_, metadata) = doc::xmp(&mut reader, doc);
    let mut notes = notes::Notes::default();
    for (code, text) in reader.notes {
        notes.add(None, code, &text);
    }
    Ok((metadata, notes.finish()))
}
