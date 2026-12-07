//! Для тестов (feature `testing`): обвязка veraPDF ([`verapdf`], бриф S1-53, Р7) и
//! игрушечный набор правил ([`toy`], П1а шаг 4) — их берут тесты `pdfe-conform`,
//! `pdfe-pdfx` и `pdfe-pdfa`.
#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing
)]

pub mod toy;
pub mod verapdf;
