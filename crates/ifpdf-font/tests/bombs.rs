//! Бомбы памяти и работы промежуточного ревью диффа S1-18 (пп. 1–2) и короткой
//! проверки правок (Н1), `#[ignore]`:
//! запуск — бинарь теста в release под `/usr/bin/time -l` (RSS), итог —
//! `docs/tasks/S1-18/measurements.md`. Печатают счёт `Fonts` и время.

mod common;

use std::time::Instant;

use common::{
    cid_descendant, double_run_length, open, page_fonts, pdf_fonts, shared_program, stream,
    type0_with,
};
use ifpdf_font::{Fonts, Library, Limits};

fn run(bytes: &[u8]) {
    let doc = open(bytes);
    let fonts_of_page = page_fonts(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let start = Instant::now();
    let mut refused = 0;
    let mut first = None;
    for font in &fonts_of_page {
        if let Err(e) = fonts.pick_glyph(font, 0x41) {
            refused += 1;
            first.get_or_insert(e);
        }
    }
    eprintln!(
        "PDF {} байт, шрифтов {}, отказов {refused} ({first:?}), {:?}, {:?}",
        bytes.len(),
        fonts_of_page.len(),
        start.elapsed(),
        fonts.spent()
    );
}

/// П. 1: 256 простых TrueType с общим `/Encoding` из 10⁵ имён.
#[test]
#[ignore]
fn differences_bomb() {
    let names: String = (0..100_000).map(|i| format!("/g{i}")).collect();
    let mut extra = shared_program();
    extra.push((
        9,
        format!("<</Type /Encoding /Differences [0 {names}]>>").into_bytes(),
    ));
    let fonts: Vec<String> = (0..256)
        .map(|_| {
            "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
             /LastChar 65 /Widths [600] /Encoding 9 0 R /FontDescriptor 6 0 R>>"
                .to_string()
        })
        .collect();
    run(&pdf_fonts(&fonts, "(A)", &extra));
}

/// П. 2: 64 Type0 (CIDFontType2) с общей картой `[/RunLengthDecode
/// /RunLengthDecode]`, промежуточное звено 16 МиБ.
#[test]
#[ignore]
fn cid_to_gid_bomb() {
    let mut extra = shared_program();
    extra.push((
        9,
        stream(
            "/Filter [/RunLengthDecode /RunLengthDecode]",
            &double_run_length(16 << 20),
        ),
    ));
    let mut fonts = Vec::new();
    for i in 0..64u32 {
        extra.push((100 + i, cid_descendant(Some(9))));
        fonts.push(type0_with(100 + i));
    }
    run(&pdf_fonts(&fonts, "<0041>", &extra));
}

/// Н1: 256 простых TrueType с общим `/Encoding 9 0 R`, `/BaseEncoding` — имя на 4 МиБ.
#[test]
#[ignore]
fn base_encoding_bomb() {
    let mut extra = shared_program();
    extra.push((
        9,
        format!("<</Type /Encoding /BaseEncoding /{}>>", "b".repeat(4 << 20)).into_bytes(),
    ));
    let fonts: Vec<String> = (0..256)
        .map(|_| {
            "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
             /LastChar 65 /Widths [600] /Encoding 9 0 R /FontDescriptor 6 0 R>>"
                .to_string()
        })
        .collect();
    run(&pdf_fonts(&fonts, "(A)", &extra));
}
