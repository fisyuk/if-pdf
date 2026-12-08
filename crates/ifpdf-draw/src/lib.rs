//! Creation of a PDF for printing on the `ifpdf-cos` + `ifpdf-model` core (brief S1-27): a new
//! document and pages with boxes, a canvas (paths, fill, stroke, clipping, graphics
//! state), colourants as first-class objects (process, spot, `All`, `None`,
//! DeviceN and NChannel sets; principle 4), transparency groups, forms and repeats by reference
//! (principle 3).
//!
//! The registry [`Draw`] holds the entries of one document; objects appear in the document on
//! commit ([`Draw::page`], [`Draw::pages`], [`Draw::form`], [`Draw::realize`]):
//! one `Document::batch` transaction, an error rolls back both the document and the registry (R23).
//! Equal calls give equal bytes (principle 5): order by numbers and
//! `BTreeMap`, no clocks and no randomness.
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

// A `subsetter` panic is caught by `catch_unwind` and becomes `draw.font_subset` (R17, principle
// 7); with `panic = "abort"` there is no protection — the build refuses (diff review of part 2,
// item 16).
#[cfg(panic = "abort")]
compile_error!(
    "ifpdf-draw requires panic = \"unwind\": the subsetter panic is caught by catch_unwind"
);

mod canvas;
mod draw;
mod embed;
mod error;
mod existing;
mod font;
mod geom;
mod image;
mod ink;
mod intents;
mod layer;
mod limits;
mod meta;
mod page;
mod pdf;
mod sfnt;
mod state;
mod text;
mod version;

pub use canvas::{Canvas, Drawing, GroupSpace, GroupSpec};
pub use draw::{Committed, Draw, FormId, InkId, LayerId, Paint, Realized, SetId};
#[doc(hidden)]
#[cfg(feature = "testing")]
pub use embed::SubsetFault;
pub use error::{Error, ErrorKind, Warning};
pub use font::{Embedding, FontId, FontInfo};
pub use geom::{Affine, Cap, FillRule, Join, Line, Path, Rect, Segment};
pub use image::{
    IccChoice, IccId, ImageId, ImageInfo, ImageOptions, ImageSource, Inverted, RawImage, RawMask,
    RawSpace,
};
pub use ink::{Alternate, Ink, Process};
pub use intents::{
    IntentAction, IntentEdit, IntentFacts, IntentsEdited, OutputIntentSpec, ProfileUse,
};
pub use layer::{Intent, Layer};
pub use limits::DrawLimits;
pub use meta::{Info, PdfDate, Trapped};
pub use page::{FormSpec, NewPage};
pub use state::{Blend, GState, Mask, MaskKind};
pub use text::{Render, Text};

/// `Draw` moves to another thread: a compile-time check.
const _: fn() = || {
    fn movable<T: Send>() {}
    movable::<Draw>();
    movable::<Drawing>();
};
