//! A PDF document model for reading on top of `ifpdf-cos`: the catalog, the page tree with
//! inheritance, boxes, resources, `/Contents`, annotations, layers and output intents.
//!
//! The defect rule is the 'four cases' (`docs/DECISIONS.md`, 2026-11-27): what the standard allows
//! and Ghostscript 10.08.0 reads silently is opened; what the standard violates while Ghostscript
//! reads silently is opened with a `pdf.*` warning and read the same way; what Ghostscript
//! complains about and what is not measured is refused at the step where the model reads it. Where
//! the Ghostscript result is not equal to the result of the standard — `pdf.gs_reading`; where
//! Ghostscript refuses only because of its own limit — reading by the standard and `pdf.gs_limit`.
//!
//! Steps: [`Document::open`] checks the catalog, `/Version`, the trailer `/Info`, the type of
//! `/OutputIntents` and the whole page tree, parsing each object, except the objects of leaf pages,
//! at most once, within the limit `Limits::open_items`; [`Document::page`] — MediaBox, CropBox,
//! `/Rotate`, `/UserUnit`, `/Resources`; the rest is read by its own call. Every lazy call returns
//! its own warnings and the `Parsed::warnings` of the objects it read, except those read on
//! opening.
//!
//! Editing (brief S1-25, part 4): the document reads objects through the change layer [`Store`];
//! `add`, `put`, `edit`, `free`, `set_trailer` and [`Document::batch`] edit it, the opening view is
//! rebuilt when an edit touches it; [`Document::save`] is the write with signature warnings.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! println!("{} pages", doc.page_count());
//! let saved = doc.save(&SaveOptions::default())?;
//! std::fs::write("output.pdf", &*saved.bytes)?;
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

mod annots;
mod document;
mod edit;
mod intents;
mod layers;
mod new;
mod page;
mod read;
mod resources;
pub mod sign;
mod transfer;
mod tree;
mod value;

pub use annots::{
    Annotation, Appearance, NO_AS as ANNOT_NO_AS, NO_N as ANNOT_NO_N, Pending, Place, Purpose,
    WIDGET_NO_FIELD,
};
pub use document::{Chain, Document};
pub use edit::{Batch, EditOptions, Edited, PageEdit, PageSpec, Removed};
pub use intents::OutputIntent;
pub use layers::Layers;
pub use page::{BoxKind, Corners, GsBox, Page, PageDict, Rect};
/// The tail of a refusal of the stop variant of the gs reading
/// ([`Document::open_gs_reading_stop`]): the model's and the content interpreter's (brief S1-121,
/// D5).
pub use read::STOP as GS_STOP;
pub use resources::{Category, ResourceCategory, Resources};
pub use transfer::steps as transfer_steps;
pub use transfer::{Form, FormBoxes, FormGroup, FormOptions, Moved, Report, Stamp, Transfer};
pub use value::Value;

pub use ifpdf_cos::{
    Body, Bytes, Decoded, Dict, Error, ErrorKind, Layout, Limits, Name, ObjId, Object, Parsed, Put,
    Real, Repair, RepairKind, SaveOptions, Saved, Store, Stream, StreamData, Version, Warning,
};

/// A re-export of `ifpdf_cos::filter`: the decompression work counter.
pub mod filter {
    pub use ifpdf_cos::filter::Work;
}

/// The result of a lazy call: a value and the warnings of the objects it read.
#[derive(Clone, Debug, PartialEq)]
pub struct Read<T> {
    pub value: T,
    pub warnings: Vec<Warning>,
}

/// `Document` is shared between threads, `Page` moves to another thread: a compile-time check.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    fn movable<T: Send>() {}
    shared::<Document>();
    movable::<Page<'_>>();
    movable::<Resources<'_>>();
    movable::<Annotation>();
    movable::<Layers<'_>>();
    shared::<Layers<'_>>();
    shared::<Value>();
};
