//! For tests (feature `testing`): the veraPDF wrapper ([`verapdf`], brief S1-53, R7) and the toy
//! rule set ([`toy`], P1a step 4) — used by the tests of `ifpdf-conform`, `ifpdf-pdfx` and
//! `ifpdf-pdfa`.
#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing
)]

pub mod toy;
pub mod verapdf;
