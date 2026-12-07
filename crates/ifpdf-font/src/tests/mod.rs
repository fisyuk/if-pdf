//! Правила без gs на внутренних функциях (бриф S1-18, A3, Р5, Р6, Р15):
//! программы и FontMatrix, карта, AGL, кодировки, порог и разложение.

mod programs;
mod snap;
mod tables;

use std::path::PathBuf;
use std::sync::Arc;

use ifpdf_freetype::{Face, Library, Limits};

pub(crate) fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub(crate) fn library() -> Library {
    Library::new(&Limits::default()).unwrap()
}

pub(crate) fn face<'l>(lib: &'l Library, bytes: &[u8]) -> Face<'l> {
    Face::new(lib, Arc::from(bytes)).unwrap()
}
