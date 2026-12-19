//! Rules without gs through the `ifpdf-font` API (brief S1-18, A3): the §12 glyph choice (lines
//! 128–152, 195–206 of the research/25 §19 table), the program and the map (R5), widths from the
//! program (§13), the §6.2 threshold on a real glyph (e3 lines).

mod common;

use std::sync::Arc;

use common::{
    Embed, FontSpec, cid_descendant, double_run_length, first_font, fixture, liberation, open,
    page_fonts, pdf, pdf_fonts, pdf_with, post3, shared_program, type0_with,
};
use ifpdf_content::{Feature, Flow, Interpreter, Options, Paint, Sink, Substitute};
use ifpdf_font::{Fonts, Format, GlyphImage, Library, Limits, Pick, Refusal, Seg, Spent};

/// What the code should give.
#[derive(Clone, Copy, Debug)]
enum Want {
    /// The glyph of a Unicode character in `pdfetest-sans.ttf` (the TrueType derivatives have the
    /// same GIDs).
    Char(char),
    /// The glyph with this name.
    Name(&'static str),
    /// Glyph 0, drawn (`.notdef`).
    Notdef,
    /// Nothing is drawn.
    Empty,
}

fn tt(file: &str, flags: u32, base: &str, encoding: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /{base} {encoding}"),
        flags,
        Some(Embed::new("FontFile2", "", fixture(file))),
    )
}

fn t1(flags: u32, base: &str, encoding: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /Type1 /BaseFont /{base} {encoding}"),
        flags,
        Some(Embed::new("FontFile", "", fixture("t1.pfb"))),
    )
}

/// Type 1 `t1-dagger.pfb`: the glyphs `A` and `dagger`, the built-in encoding 0x41 → A, 0xB2 →
/// dagger.
fn t1_dagger(encoding: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /Type1 /BaseFont /PdfeTestT1Dagger {encoding}"),
        32,
        Some(Embed::new("FontFile", "", fixture("t1-dagger.pfb"))),
    )
}

fn diff(d: &str) -> String {
    format!("/Encoding <</Type /Encoding /Differences [{d}]>>")
}

const WIN: &str = "/Encoding /WinAnsiEncoding";

fn expert(differences: &str) -> String {
    format!("/Encoding <</Type /Encoding /BaseEncoding /MacExpertEncoding{differences}>>")
}

const MAC: &str = "/Encoding <</Type /Encoding /BaseEncoding /MacRomanEncoding>>";

fn check(case: u32, spec: FontSpec, code: u8, want: Want) {
    let bytes = pdf(
        &spec,
        &format!("BT /F1 40 Tf 10 15 Td <{code:02x}> Tj ET"),
        200,
        100,
    );
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let pick = fonts
        .pick_glyph(&font, u32::from(code))
        .unwrap_or_else(|e| panic!("{case}: {e}"));
    match want {
        Want::Char(c) => {
            let base = pdfe_freetype_gid(c);
            assert_eq!((pick.gid, pick.draw), (base, true), "{case}: expected {c}");
        }
        Want::Name(n) => {
            assert!(pick.draw, "{case}");
            assert_eq!(
                fonts.glyph_name(&font, pick.gid).as_deref(),
                Some(n),
                "{case}"
            );
        }
        Want::Notdef => assert_eq!((pick.gid, pick.draw), (0, true), "{case}"),
        Want::Empty => assert!(!pick.draw, "{case}: expected empty, {pick:?}"),
    }
}

/// The GID of a character in `pdfetest-sans.ttf` through the §12 choice by (3,1) with flag 32
/// without `/Encoding`: another path to the same glyph — `uniXXXX` through AGL.
fn pdfe_freetype_gid(c: char) -> u32 {
    let spec = tt(
        "pdfetest-sans.ttf",
        32,
        "PdfeTestSans",
        &diff(&format!("1 /uni{:04X}", c as u32)),
    );
    let bytes = pdf(&spec, "BT /F1 40 Tf 10 15 Td <01> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let pick = fonts.pick_glyph(&font, 1).unwrap();
    assert!(pick.gid != 0, "{c} in the subset");
    pick.gid
}

#[test]
fn truetype_selection() {
    let ls = "pdfetest-sans.ttf";
    let cases: Vec<(u32, FontSpec, u8, Want)> = vec![
        (128, tt(ls, 32, "PdfeTestSans", WIN), 0x41, Want::Char('A')),
        (
            129,
            tt(ls, 32, "PdfeTestSans", &diff("65 /uni0416")),
            0x41,
            Want::Char('Ж'),
        ),
        (
            130,
            tt(ls, 32, "PdfeTestSans", &diff("65 /afii10023")),
            0x41,
            Want::Char('Ё'),
        ),
        (
            131,
            tt(ls, 32, "PdfeTestSans", &diff("68 /foobar")),
            0x44,
            Want::Char('D'),
        ),
        (
            132,
            tt(ls, 32, "PdfeTestSans", &diff("65 /foobar")),
            0x41,
            Want::Char('A'),
        ),
        (
            133,
            tt("libpost.ttf", 32, "PdfeTestSans", &diff("66 /myglyph")),
            0x42,
            Want::Char('A'),
        ),
        (134, tt(ls, 32, "PdfeTestSans", WIN), 0x80, Want::Char('€')),
        (135, tt(ls, 32, "PdfeTestSans", ""), 0x80, Want::Char('€')),
        (
            136,
            tt(ls, 32, "PdfeTestSans", "/Encoding /MacRomanEncoding"),
            0xDB,
            Want::Char('¤'),
        ),
        (
            137,
            tt("lib30.ttf", 4, "PdfeTestSans", ""),
            0x41,
            Want::Char('A'),
        ),
        (
            138,
            tt("lib30.ttf", 4, "PdfeTestSans", ""),
            0x42,
            Want::Char('Z'),
        ),
        (
            139,
            tt("lib30.ttf", 4, "PdfeTestSans", WIN),
            0x41,
            Want::Char('A'),
        ),
        (
            140,
            tt("lib30.ttf", 32, "PdfeTestSans", WIN),
            0x41,
            Want::Empty,
        ),
        (
            141,
            tt("lib30.ttf", 32, "PdfeTestSans", WIN),
            0x42,
            Want::Char('Z'),
        ),
        (
            142,
            tt("lib31.ttf", 4, "PdfeTestSans", &diff("65 /B")),
            0x41,
            Want::Char('A'),
        ),
        (
            143,
            tt("lib31.ttf", 4, "PdfeTestSans", ""),
            0x41,
            Want::Char('A'),
        ),
        (
            144,
            tt("lib31.ttf", 4, "PdfeTestSans", ""),
            0x80,
            Want::Notdef,
        ),
        (
            145,
            tt("lib31.ttf", 4, "PdfeTestSans", ""),
            0xC0,
            Want::Char('À'),
        ),
        (
            146,
            tt("lib10.ttf", 4, "PdfeTestSans", ""),
            0xDB,
            Want::Char('€'),
        ),
        (
            147,
            tt("lib10.ttf", 32, "PdfeTestSans", WIN),
            0x80,
            Want::Char('€'),
        ),
        (
            148,
            tt(ls, 36, "PdfeTestSans", &diff("65 /B")),
            0x41,
            Want::Char('B'),
        ),
        (
            149,
            tt("lib31.ttf", 4, "Symbol", &diff("65 /B")),
            0x41,
            Want::Char('A'),
        ),
        // 150, 151 — by ISO 32000-1 §9.6.6.4 (Ilya's decision 2026-11-29 'the standard beats gs'):
        // the Nonsymbolic flag — the name table, the `/BaseFont` name does not count (gs — A);
        // `.notdef` from `post` is drawn (gs — empty).
        (
            150,
            tt(ls, 32, "Symbol", &diff("65 /B")),
            0x41,
            Want::Char('B'),
        ),
        (
            151,
            tt(ls, 32, "PdfeTestSans", &diff("65 /.notdef")),
            0x41,
            Want::Notdef,
        ),
        // 151 without glyph names (`post` 3.0): `.notdef` is not found in `post` — the gs rule, the
        // code itself through the cmap (diff review of step 4, N7; measurement `K-notdef-post3`: gs
        // — 'A').
        (
            151,
            FontSpec::simple(
                &format!(
                    "/Subtype /TrueType /BaseFont /PdfeTestSans {}",
                    diff("65 /.notdef")
                ),
                32,
                Some(Embed::new("FontFile2", "", post3(&fixture(ls)))),
            ),
            0x41,
            Want::Char('A'),
        ),
        (
            152,
            tt("lib30.ttf", 4, "PdfeTestSans", ""),
            0x7F,
            Want::Notdef,
        ),
        // §9.6.6.4: an empty place of MacExpert (0xA8) — from StandardEncoding, `currency` (diff
        // review of step 4, N4; gs — empty, measurement `K-fill-expert-a8`). A broken
        // `/Differences` is input outside the standard, without filling (short re-review, N4): a
        // base without `/Differences`, the empty place — the code itself through cmap (3,1), '¨'.
        // gs rejects the font here and substitutes its own (measurement in `measurements.md`) —
        // queue.
        (
            153,
            tt(ls, 32, "PdfeTestSans", &expert("")),
            0xA8,
            Want::Char('¤'),
        ),
        (
            154,
            tt(ls, 32, "PdfeTestSans", &expert(" /Differences [1 (x)]")),
            0xA8,
            Want::Char('¨'),
        ),
    ];
    for (case, spec, code, want) in cases {
        check(case, spec, code, want);
    }
}

#[test]
fn type1_selection() {
    let cases: Vec<(u32, FontSpec, u8, Want)> = vec![
        (195, t1(32, "PdfeTestT1", ""), 0x41, Want::Name("B")),
        (196, t1(32, "PdfeTestT1", WIN), 0x41, Want::Name("A")),
        // 197, 200, 203, 204, 206 — by ISO 32000-1 (Ilya's decision 2026-11-29): a dictionary
        // without `/BaseEncoding` for an embedded font — differences from the built-in one (Table
        // 114; gs — StandardEncoding: 197 — B, 206 — A); an encoding name also acts for Symbol
        // (Table 111; gs — the built-in one, B); a name not in the program — `.notdef` (§9.6.6.2;
        // gs — `uni00c0`).
        (
            197,
            t1(32, "PdfeTestT1", &diff("65 /H")),
            0x42,
            Want::Name("C"),
        ),
        (
            198,
            t1(4, "PdfeTestT1", &diff("65 /H")),
            0x42,
            Want::Name("C"),
        ),
        (
            199,
            t1(4, "PdfeTestT1", &diff("65 /H")),
            0x41,
            Want::Name("H"),
        ),
        (200, t1(32, "Symbol", WIN), 0x41, Want::Name("A")),
        (
            201,
            t1(32, "PdfeTestT1", &diff("65 /Q")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            202,
            t1(32, "PdfeTestT1", &diff("65 /afii10024")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            203,
            t1(32, "PdfeTestT1", &diff("65 /uni00C0")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            204,
            t1(32, "PdfeTestT1", &diff("65 /Agrave")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            205,
            t1(32, "PdfeTestT1", &diff("65 (x) /H")),
            0x41,
            Want::Name("B"),
        ),
        (
            206,
            t1(32, "PdfeTestT1", &diff("-1 /H /H")),
            0x41,
            Want::Name("B"),
        ),
        // The StandardEncoding fill — only for TrueType (§9.6.6.4): for Type 1 the empty place
        // MacRoman 0xB2 is `.notdef` (short re-review, N4), although `dagger` is both in the
        // built-in encoding at 0xB2 and in StandardEncoding.
        (207, t1_dagger(""), 0xB2, Want::Name("dagger")),
        (207, t1_dagger(MAC), 0xB2, Want::Name(".notdef")),
    ];
    for (case, spec, code, want) in cases {
        check(case, spec, code, want);
    }
}

fn program_of(spec: FontSpec) -> Result<ifpdf_font::Program, Refusal> {
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.program(&font)
}

/// The census signs of the page of `spec`.
fn features_of(spec: &FontSpec) -> std::collections::BTreeSet<Feature> {
    struct Quiet;
    impl Sink for Quiet {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, _: &Paint<'_>) -> Flow {
            Flow::Continue
        }
    }
    let bytes = pdf(spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    interpreter.census(&page, &mut Quiet).unwrap().features
}

fn unembedded(base: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /Type1 /BaseFont /{base} {WIN}"),
        32,
        None,
    )
}

/// The map of non-embedded fonts and programs (R5; lines 172–187).
#[test]
fn programs_and_map() {
    let p = program_of(unembedded("Helvetica")).unwrap();
    assert_eq!(
        (p.format, p.substitute),
        (Format::TrueType, Some("LiberationSans-Regular.ttf"))
    );
    let p = program_of(unembedded("Arial,Bold")).unwrap();
    assert_eq!(p.substitute, Some("LiberationSans-Bold.ttf"));
    // Outside the map — a substitution by flags, as gs (brief S1-41, R6; grid 1.1), including with
    // a subset prefix and without a descriptor; the exact `Symbol`, `ZapfDingbats` — an own Type 1
    // font (brief S1-74, R5), `ABCDEF+ZapfDingbats` — by flags, like other prefixes.
    let mut nodesc = unembedded("FooBarNoFD");
    nodesc.flags = None;
    for spec in [
        unembedded("ABCDEF+Helvetica"),
        unembedded("ABCDEF+Times-Roman"),
        unembedded("ABCDEF+ZapfDingbats"),
        unembedded("Georgia"),
        unembedded("FooBar"),
        nodesc,
    ] {
        let p = program_of(spec).unwrap();
        assert_eq!(
            (p.substitute, p.how),
            (
                Some("LiberationSans-Regular.ttf"),
                Some(Substitute::Flags("LiberationSans-Regular.ttf"))
            )
        );
    }
    for (name, file) in [
        ("Symbol", "PDFESymbol-Regular.pfa"),
        ("ZapfDingbats", "PDFEDingbats-Regular.pfa"),
    ] {
        let p = program_of(unembedded(name)).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how),
            (Format::Type1, Some(file), Some(Substitute::Symbolic(file))),
            "{name}"
        );
    }
    let cid = FontSpec::type0(
        "Helvetica",
        "/Subtype /CIDFontType2 /BaseFont /Helvetica",
        None,
    );
    // A non-embedded CID — PDFE CJK Sans (brief S1-41, R7).
    let program = program_of(cid).expect("non-embedded CID");
    assert_eq!(
        (program.substitute, program.how),
        (Some(ifpdf_font::cjk::FILE), Some(Substitute::Cjk))
    );

    let ls = fixture("pdfetest-sans.ttf");
    let embed = |key: &'static str, data: Vec<u8>| {
        FontSpec::simple(
            &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
            32,
            Some(Embed::new(key, "", data)),
        )
    };
    assert!(
        matches!(
            program_of(embed("FontFile2", vec![b'x'; 4096])),
            Err(Refusal::Broken(_))
        ),
        "181"
    );
    // Brief S1-168, D1 (measure `s1168_bk`: `bk_tt_trunc`, `bk_empty`): a program cut at a third
    // and an empty one are read as the same font without a program, with the fault.
    let twin = program_of(FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        None,
    ))
    .unwrap();
    assert!(twin.substitute.is_some());
    for (case, data, fault) in [
        (
            182,
            ls[..ls.len() / 3].to_vec(),
            "sfnt: table past the end of the program",
        ),
        (183, Vec::new(), "empty font program"),
    ] {
        let p = program_of(embed("FontFile2", data)).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how, p.unread),
            (twin.format, twin.substitute, twin.how, Some(fault)),
            "{case}"
        );
    }
    let p = program_of(embed("FontFile", ls.clone())).unwrap();
    assert_eq!((p.format, p.mismatch), (Format::TrueType, true), "184");
    for file in ["nohmtx.ttf", "noloca.ttf"] {
        assert!(
            matches!(
                program_of(embed("FontFile2", fixture(file))),
                Err(Refusal::GsOnly(_))
            ),
            "{file}"
        );
    }
    // T3 of brief S1-168, D2 (measure `s1168_syn`, `mm_ne`): a non-embedded `/MMType1` is
    // substituted as the same dictionary under `/Type1`, and its census sign is `text_type1`.
    let mm = FontSpec::simple(&format!("/Subtype /MMType1 /BaseFont /X {WIN}"), 32, None);
    let t1 = FontSpec::simple(&format!("/Subtype /Type1 /BaseFont /X {WIN}"), 32, None);
    let features = features_of(&mm);
    let (mm, t1) = (program_of(mm).unwrap(), program_of(t1).unwrap());
    assert!(t1.substitute.is_some());
    assert_eq!(
        (mm.format, mm.substitute, mm.how),
        (t1.format, t1.substitute, t1.how)
    );
    assert!(features.contains(&Feature::TextType1), "{features:?}");
    assert!(!features.contains(&Feature::TextMMType1), "{features:?}");
    let p = program_of(FontSpec::simple(
        "/Subtype /Type1 /BaseFont /PdfeTestCFF",
        32,
        Some(Embed::new(
            "FontFile3",
            "/Subtype /Type1C",
            fixture("type1c-2048.cff"),
        )),
    ))
    .unwrap();
    assert_eq!((p.format, p.matrix[0]), (Format::Cff, 1.0 / 2048.0));
}

/// A substitute has no program name (brief S1-129, U2b): a non-embedded `/Symbol` is drawn with
/// the engine's own Type 1 file, yet `program_name` gives `None`, so `txtwrite` keeps BaseFont.
#[test]
fn substitute_has_no_program_name() {
    let bytes = pdf(
        &unembedded("Symbol"),
        "BT /F1 12 Tf 10 15 Td <41> Tj ET",
        200,
        100,
    );
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    assert_eq!(fonts.program_name(&font), None);
}

/// GID ≥ `num_glyphs` for a CIDFontType2 — the glyph of CID 0 and the 'by the standard' entry
/// (brief S1-41, R2; before part 3 — `GsOnly` before FreeType).
#[test]
fn gid_past_num_glyphs() {
    let spec = FontSpec::type0(
        "PdfeTestSans",
        "/Subtype /CIDFontType2 /BaseFont /PdfeTestSans /CIDToGIDMap /Identity",
        Some(Embed::new("FontFile2", "", fixture("pdfetest-sans.ttf"))),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <7000> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    // A CID without a glyph (brief S1-41, R2): no notdef entry — CID 0, GID 0; gs draws glyph 0 not
    // as its own CID 0 (measurement of step 3.5) — the 'by the standard' entry.
    assert_eq!(
        fonts.pick_glyph(&font, 0x7000).unwrap(),
        Pick { gid: 0, draw: true }
    );
    assert_eq!(fonts.by_standard().len(), 1);
    assert!(fonts.pick_glyph(&font, 36).is_ok());
}

/// Widths from the program (§13): a TrueType with upem 2048 and a Type1C with FontMatrix 1/2048
/// from the same outlines give the same width in 1/1000 em.
#[test]
fn widths_from_program() {
    let advance = |spec: FontSpec, code: u32| {
        let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        fonts.metrics(&font, code).unwrap()
    };
    let tt = advance(tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN), 0x41);
    let cff = advance(
        FontSpec::simple(
            &format!("/Subtype /Type1 /BaseFont /PdfeTestCFF {WIN}"),
            32,
            Some(Embed::new(
                "FontFile3",
                "/Subtype /Type1C",
                fixture("type1c-2048.cff"),
            )),
        ),
        0x41,
    );
    assert_eq!(tt.units, cff.units);
    assert_eq!(tt.advance, cff.advance);
    assert!(tt.advance > 600.0 && tt.advance < 700.0, "{tt:?}");
}

/// Substitution of Symbol and ZapfDingbats (brief S1-74, R4–R5): without `/Widths` the width is
/// from the Type 1 program in 1/1000 em — the WX of the code in the built-in encoding by the AFM
/// `fonts/symbol/` (the program's FontMatrix, as for an embedded Type 1, not an identity one).
/// ZapfDingbats 0x80 and 0x8D — AFM codes outside D.6 (S1-74 P3, R1): WX 390 (a89) and 334 (a96).
#[test]
fn symbolic_substitute_widths_from_afm() {
    let wx = |afm: &str, code: u32| -> f64 {
        let path = format!("{}/fonts/symbol/{afm}", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(path).unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with(&format!("C {code} ;")))
            .unwrap();
        line.split(';')
            .find_map(|f| f.trim().strip_prefix("WX "))
            .unwrap()
            .parse()
            .unwrap()
    };
    for (base, afm, code) in [
        ("Symbol", "Symbol.afm", 0x41),
        ("ZapfDingbats", "ZapfDingbats.afm", 0x6E),
        ("ZapfDingbats", "ZapfDingbats.afm", 0x80),
        ("ZapfDingbats", "ZapfDingbats.afm", 0x8D),
    ] {
        let spec = FontSpec::simple(&format!("/Subtype /Type1 /BaseFont /{base}"), 4, None);
        let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let m = fonts.metrics(&font, code).unwrap();
        assert_eq!(m.advance, wx(afm, code), "{base} {code:#x}: {m:?}");
    }
}

/// The §6.2 threshold on a Liberation Sans glyph (research/25 §6.2, e3): the last point size by
/// bitmap and the first by outline.
#[test]
fn threshold_on_real_glyphs() {
    let spec = FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /LiberationSans {WIN}"),
        32,
        Some(Embed::new(
            "FontFile2",
            "",
            liberation("LiberationSans-Regular"),
        )),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <6f4f67> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font: Arc<_> = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    for (ch, ppi, bitmap, outline) in [
        (b'o', 300, 162.25, 162.5),
        (b'O', 300, 112.25, 112.5),
        (b'g', 600, 68.0, 68.25),
        (b'o', 72, 679.75, 680.0),
    ] {
        let at = |pt: f64| (pt * 65536.0) as i32;
        let glyph = |fonts: &mut Fonts<'_, '_>, pt| {
            fonts
                .glyph_at(&font, u32::from(ch), [at(pt), 0, 0, at(pt)], ppi)
                .unwrap()
        };
        match glyph(&mut fonts, bitmap) {
            GlyphImage::Bitmap(b) => {
                if ch == b'o' && ppi == 300 {
                    // The §6.2 box is 319×371 (e3); the FreeType raster is inside it.
                    assert_eq!(b.width, 319, "e3");
                    assert!((370..=371).contains(&b.rows), "{}", b.rows);
                }
            }
            other => panic!("{} {bitmap} pt: {other:?}", ch as char),
        }
        assert!(
            matches!(glyph(&mut fonts, outline), GlyphImage::Outline(_)),
            "{} {outline} pt",
            ch as char
        );
    }
    let spent = fonts.spent();
    assert_eq!((spent.loads, spent.sizes), (8, 8));
}

/// R12 limits: `loads` and `sizes` — `Limit`; pixels do not depend on cache capacity (a 0-byte
/// cache and the default give the same glyphs).
#[test]
fn limits_and_cache_capacity() {
    let spec = tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN);
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (Hamgo) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let m = |pt: i32| [pt << 16, 0, 0, pt << 16];
    let render = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        let mut out = Vec::new();
        for pt in [9, 12, 24, 9] {
            for c in b"Hamgo" {
                out.push(fonts.glyph_at(&font, u32::from(*c), m(pt), 300));
            }
        }
        (out, fonts.spent())
    };
    let (full, spent) = render(&Limits::default());
    assert_eq!(
        (spent.loads, spent.sizes),
        (20, 4),
        "sizes — pair changes in page order"
    );
    let (tiny, tiny_spent) = render(&Limits {
        cache: 0,
        ..Limits::default()
    });
    assert_eq!(full, tiny, "pixels do not depend on the cache capacity");
    // A face in use is not evicted; there are no glyphs in the cache.
    assert!(tiny_spent.cache < spent.cache, "{tiny_spent:?} {spent:?}");
    let (limited, _) = render(&Limits {
        loads: 7,
        ..Limits::default()
    });
    assert!(limited[..7].iter().all(Result::is_ok));
    assert_eq!(
        limited[7],
        Err(Refusal::Limit {
            what: "loads",
            limit: 7
        })
    );
    let (sized, _) = render(&Limits {
        sizes: 2,
        ..Limits::default()
    });
    assert!(sized[..10].iter().all(Result::is_ok));
    assert_eq!(
        sized[10],
        Err(Refusal::Limit {
            what: "sizes",
            limit: 2
        })
    );
}

/// Assembling the glyph matrix (§4.1–§4.2) through the `research/21` §1.4 concatenation gives the
/// same 16.16 as the direct formula FontMatrix × fs × diag(1, −1) for straight text (two paths to
/// one answer); for a 90° rotation — a permutation.
#[test]
fn char_tm_assembly() {
    for ppi in [72u32, 300, 600] {
        let r = ppi as f32 / 72.0;
        let device = [r, 0.0, 0.0, -r, 0.0, 792.0 * r];
        for fs in [6.0f32, 9.0, 12.0, 24.0, 72.0, 162.25] {
            for fm in [
                [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                [0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
                [1.0 / 2048.0, 0.0, 0.0, 1.0 / 2048.0, 0.0, 0.0],
            ] {
                let trm = ifpdf_content::Matrix::new([
                    f64::from(fs),
                    0.0,
                    0.0,
                    f64::from(fs),
                    36.0,
                    72.0,
                ]);
                let show = trm
                    .then(&ifpdf_content::Matrix::start(device.map(f64::from)))
                    .gs;
                let got = ifpdf_font::char_tm(fm, show, ppi).unwrap();
                let v = (fm[0] * f64::from(fs) * 65536.0 + 0.5).trunc() as i32;
                if fs == 162.25 {
                    // The f32 chain (×ppi/72, ×72/ppi) loses the low digit: 10 633 215 at 300 ppi
                    // against 10 633 216 from the direct formula — the §4.1 rule.
                    assert!(
                        (got[0] - v).abs() <= 1 && got[0] == got[3],
                        "{fs} pt {ppi} ppi"
                    );
                } else {
                    assert_eq!(got, [v, 0, 0, v], "{fs} pt {ppi} ppi {fm:?}");
                }
            }
        }
        let rot = ifpdf_content::Matrix::new([0.0, 12.0, -12.0, 0.0, 36.0, 72.0]);
        let show = rot
            .then(&ifpdf_content::Matrix::start(device.map(f64::from)))
            .gs;
        let got = ifpdf_font::char_tm([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], show, ppi).unwrap();
        // Rotation by 90° counter-clockwise: in FreeType (y axis up) xx = cos = 0, xy = −sin, yx =
        // sin, yy = 0.
        assert_eq!(got, [0, -(12 << 16), 12 << 16, 0], "{ppi}: a 90° rotation");
    }
    let huge = [1e6f32, 0.0, 0.0, -1e6, 0.0, 0.0];
    assert_eq!(
        ifpdf_font::char_tm([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], huge, 72),
        None,
        "16.16 overflow"
    );
}

/// The `sizes` limit of `charpath` (security review): 10⁵ glyph paths alternating two point sizes
/// at `sizes` = 100 — `Limit` at the 101st pair change; `charpath` and `glyph_at` count with one
/// counter.
#[test]
fn charpath_counts_sizes() {
    let spec = tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN);
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let limits = Limits {
        sizes: 100,
        ..Limits::default()
    };
    let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
    let show = |pt: f32| [pt, 0.0, 0.0, -pt, 36.0, 36.0];
    let mut refused = None;
    for i in 0..100_000u32 {
        let pt = if i % 2 == 0 { 9.0 } else { 12.0 };
        if let Err(e) = fonts.charpath(&font, u32::from(b'H'), show(pt), 72, [0, 0]) {
            refused = Some((i, e));
            break;
        }
    }
    assert_eq!(
        refused,
        Some((
            100,
            Refusal::Limit {
                what: "sizes",
                limit: 100
            }
        ))
    );
    // The same counter for glyph_at: the next pair change is also a refusal.
    assert!(matches!(
        fonts.glyph_at(&font, u32::from(b'H'), [9 << 16, 0, 0, 9 << 16], 72),
        Err(Refusal::Limit { what: "sizes", .. })
    ));
}

/// Reopening a face after eviction counts into `programs` (security review): two fonts in turn with
/// a cache for one face — `Limit`; with a cache for both faces each program is decompressed once
/// per page, as with a single opening.
#[test]
fn reopened_faces_count_programs() {
    let data = fixture("pdfetest-sans.ttf");
    let size = data.len() as u64;
    let spec = FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        Some(Embed::new("FontFile2", "", data)),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    // Two runs — two different `Arc<Font>`: for `Fonts` these are two fonts.
    let fonts2 = [first_font(&doc), first_font(&doc)];
    assert!(!Arc::ptr_eq(&fonts2[0], &fonts2[1]));
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let cycle = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        for i in 0..10_000usize {
            let font = &fonts2[i % 2];
            if let Err(e) = fonts.glyph_at(font, u32::from(b'H'), [12 << 16, 0, 0, 12 << 16], 72) {
                return (Some((i, e)), fonts.spent());
            }
        }
        (None, fonts.spent())
    };
    let (refused, _) = cycle(&Limits {
        cache: 1,
        programs: 20 * size,
        ..Limits::default()
    });
    assert_eq!(
        refused,
        Some((
            20,
            Refusal::Limit {
                what: "programs",
                limit: 20 * size
            }
        )),
        "a cache for one face: every call opens the face anew"
    );
    let (refused, spent) = cycle(&Limits::default());
    assert_eq!(refused, None);
    assert_eq!(spent.programs, 2 * size, "one unpacking per font");
}

/// T1 of brief S1-168, D1: two fonts whose embedded programs are read as not embedded, drawn in
/// turn with a cache for one face, reopen their substitute after each eviction, with the fault
/// kept; a cache for both opens each once. Catches a reopen that refuses mid-page.
#[test]
fn unread_programs_reopen_their_substitute() {
    let data = fixture("pdfetest-sans.ttf");
    let spec = FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        Some(Embed::new("FontFile2", "", data[..data.len() / 3].to_vec())),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    let fonts2 = [first_font(&doc), first_font(&doc)];
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let cycle = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        for i in 0..8usize {
            let font = &fonts2[i % 2];
            let glyph = fonts.glyph_at(font, u32::from(b'H'), [12 << 16, 0, 0, 12 << 16], 72);
            assert!(glyph.is_ok(), "call {i}: {:?}", glyph.err());
            assert_eq!(
                fonts
                    .program(font)
                    .map(|p| (p.unread, p.substitute.is_some())),
                Ok((Some("sfnt: table past the end of the program"), true)),
                "call {i}"
            );
        }
        fonts.spent().programs
    };
    let once = cycle(&Limits::default());
    let reopened = cycle(&Limits {
        cache: 1,
        ..Limits::default()
    });
    assert!(reopened > once, "{reopened} > {once}");
}

/// A RunLengthDecode stream: `len` zero bytes, except `at` → `value` (ISO 32000-1, §7.4.5).
fn run_length_map(len: usize, at: usize, value: [u8; 2]) -> Vec<u8> {
    let mut out = Vec::new();
    let zeros = |mut n: usize, out: &mut Vec<u8>| {
        while n > 0 {
            let k = n.min(128);
            if k == 1 {
                out.extend_from_slice(&[0, 0]);
            } else {
                out.extend_from_slice(&[(257 - k) as u8, 0]);
            }
            n -= k;
        }
    };
    zeros(at, &mut out);
    out.extend_from_slice(&[1, value[0], value[1]]);
    zeros(len - at - 2, &mut out);
    out.push(128);
    out
}

/// A `CIDToGIDMap` is stored no longer than 2·65 536 bytes (security review): a map of 10⁸ bytes
/// gives the same glyph of CID 65 535 and the same memory as a map of exactly 131 072 bytes (gs
/// measurement: a map longer than 131 072 bytes and CID 65 535 — as with gs, `measurements.md`).
#[test]
fn cid_to_gid_map_prefix() {
    let gid = 43u16;
    let probe = |len: usize| {
        let map = run_length_map(len, 2 * 65_535, gid.to_be_bytes());
        let spec = FontSpec::type0(
            "PdfeTestSans",
            "/Subtype /CIDFontType2 /BaseFont /PdfeTestSans /CIDToGIDMap 9 0 R",
            Some(Embed::new("FontFile2", "", fixture("pdfetest-sans.ttf"))),
        );
        let bytes = pdf_with(
            &spec,
            "BT /F1 12 Tf 10 15 Td <FFFF> Tj ET",
            200,
            100,
            &[(9, common::stream("/Filter /RunLengthDecode", &map))],
        );
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let pick = fonts.pick_glyph(&font, 0xFFFF).unwrap();
        (pick.gid, fonts.spent().memory)
    };
    let exact = probe(2 * 65_536);
    assert_eq!(exact.0, u32::from(gid));
    assert_eq!(probe(100_000_000), exact);
}

/// A FreeType memory budget refusal during the glyph lookup by name — `Limit`, not 'no glyph' (diff
/// review S1-18, item 8): the name `/foo` is not from AGL, a TrueType (3, 1) looks for it in
/// `post`, and FreeType loads the names at the first lookup. The budget is between the peak of
/// opening the face and the memory after the lookup.
#[test]
fn name_lookup_reports_memory_limit() {
    let spec = FontSpec::simple(
        &format!(
            "/Subtype /TrueType /BaseFont /LiberationSans {}",
            diff("65 /foo")
        ),
        32,
        Some(Embed::new(
            "FontFile2",
            "",
            liberation("LiberationSans-Regular"),
        )),
    );
    let bytes = pdf(&spec, "BT /F1 40 Tf 10 15 Td (A) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.program(&font).unwrap();
    let opened = lib.peak();
    // The name `/foo` is not in the program: the glyph is by code 65 in cmap (3, 1).
    fonts.pick_glyph(&font, 65).unwrap();
    let named = lib.memory();
    assert!(
        named > opened,
        "post names load on lookup: {opened} → {named}"
    );
    drop(fonts);
    let limits = Limits {
        freetype: ifpdf_freetype::Limits {
            memory: (opened + named) / 2,
            ..ifpdf_freetype::Limits::default()
        },
        ..Limits::default()
    };
    let lib = Library::new(&limits.freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
    fonts.program(&font).unwrap();
    assert_eq!(
        fonts.pick_glyph(&font, 65),
        Err(Refusal::Limit {
            what: "freetype",
            limit: 0
        })
    );
}

/// The data bytes of `Fonts` (`Limits::held`): the count's memory without caches and FreeType.
fn held(fonts: &Fonts<'_, '_>, lib: &Library) -> usize {
    let spent = fonts.spent();
    spent.memory - spent.cache - lib.memory()
}

/// A page of fonts `dicts` and objects `extra`: fonts by first show, the glyph choice of code
/// `code` in each; the choice results and the count.
fn pick_all(
    dicts: &[String],
    show: &str,
    extra: &[(u32, Vec<u8>)],
    code: u32,
    limits: &Limits,
) -> (Vec<Result<(), Refusal>>, Spent, usize) {
    let bytes = pdf_fonts(dicts, show, extra);
    let doc = open(&bytes);
    let page = page_fonts(&doc);
    assert_eq!(page.len(), dicts.len());
    let lib = Library::new(&limits.freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
    let results = page
        .iter()
        .map(|font| fonts.pick_glyph(font, code).map(|_| ()))
        .collect();
    (results, fonts.spent(), held(&fonts, &lib))
}

/// `/Differences` (diff review S1-18, item 1): only codes 0…255 are stored — an array of 10⁴ names
/// holds as much as its first 256; a shared `/Encoding` of N fonts is parsed and counts into `held`
/// once — compared with N copies of the object; the choice rules (a table of 256 codes) count for
/// each font.
#[test]
fn differences_held_once_and_bounded() {
    let names = |n: usize| (0..n).map(|i| format!("/g{i}")).collect::<String>();
    let held_of = |k: usize, count: usize, shared: bool| {
        let encoding = format!("<</Type /Encoding /Differences [0 {}]>>", names(count));
        let mut extra = shared_program();
        let mut dicts = Vec::new();
        for i in 0..k as u32 {
            let object = if shared { 9 } else { 10 + i };
            if !shared || i == 0 {
                extra.push((object, encoding.clone().into_bytes()));
            }
            dicts.push(format!(
                "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
                 /LastChar 65 /Widths [600] /Encoding {object} 0 R /FontDescriptor 6 0 R>>"
            ));
        }
        let (results, _, held) = pick_all(&dicts, "(A)", &extra, 65, &Limits::default());
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        held
    };
    assert_eq!(
        held_of(1, 10_000, true),
        held_of(1, 256, true),
        "codes past 255 are not stored"
    );
    let one = held_of(2, 256, false) - held_of(2, 256, true);
    assert!(one > 0, "a shared /Encoding is one parse per page");
    assert_eq!(held_of(8, 256, false) - held_of(8, 256, true), 7 * one);
    let (_, _, plain) = pick_all(
        &[
            "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
           /LastChar 65 /Widths [600] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R>>"
                .to_string(),
        ],
        "(A)",
        &shared_program(),
        65,
        &Limits::default(),
    );
    assert!(
        plain >= 256 * std::mem::size_of::<Option<Vec<u8>>>(),
        "selection rules in the count: {plain}"
    );
}

/// The names of `/Encoding` and `/BaseEncoding` (short check S1-18, N1): with N fonts sharing an
/// `/Encoding`, each font has a copy of the name and counts it in `held`; the reviewer's bomb — 256
/// fonts, a name of 4 MiB — a `Limit` refusal at the default limits.
#[test]
fn encoding_names_held_per_font() {
    let font = "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
                /LastChar 65 /Widths [600] /Encoding 9 0 R /FontDescriptor 6 0 R>>";
    let run = |k: usize, encoding: String, limits: &Limits| {
        let mut extra = shared_program();
        extra.push((9, encoding.into_bytes()));
        pick_all(&vec![font.to_string(); k], "(A)", &extra, 65, limits)
    };
    let forms: [fn(&str) -> String; 2] = [
        |name| format!("/{name}"),
        |name| format!("<</Type /Encoding /BaseEncoding /{name}>>"),
    ];
    let long = "b".repeat(1000);
    for form in forms {
        let held_of = |name: &str| {
            let (results, _, held) = run(4, form(name), &Limits::default());
            assert!(results.iter().all(Result::is_ok), "{results:?}");
            held
        };
        assert_eq!(
            held_of(&long) - held_of("b"),
            4 * (long.len() - 1),
            "the name {} in the count for every font",
            form("…")
        );
        let limits = Limits::default();
        let (results, _, held) = run(256, form(&"b".repeat(4 << 20)), &limits);
        assert!(
            results.contains(&Err(Refusal::Limit {
                what: "held",
                limit: limits.held as u64
            })),
            "bomb {}: {:?}",
            form("…"),
            results.last()
        );
        assert!(held <= limits.held, "{held}");
    }
}

/// A `CIDToGIDMap` by object (diff review S1-18, item 2): a shared map of N fonts is decompressed
/// once per page; the work of both decompression attempts (the output of all filters in the chain)
/// counts in `programs`, the stored beginning in `held`.
#[test]
fn cid_to_gid_map_once_per_object() {
    let size = fixture("pdfetest-sans.ttf").len() as u64;
    let inner = 1 << 20;
    let run = |k: u32, inner: usize, limits: &Limits| {
        let mut extra = shared_program();
        extra.push((
            9,
            common::stream(
                "/Filter [/RunLengthDecode /RunLengthDecode]",
                &double_run_length(inner),
            ),
        ));
        let mut dicts = Vec::new();
        for i in 0..k {
            extra.push((100 + i, cid_descendant(Some(9))));
            dicts.push(type0_with(100 + i));
        }
        pick_all(&dicts, "<0041>", &extra, 0x41, limits)
    };
    let (results, one, held_one) = run(1, inner, &Limits::default());
    assert_eq!(results, vec![Ok(())]);
    assert!(
        one.programs > size + inner as u64,
        "the map unpacking work in the count: {}",
        one.programs
    );
    // A filter of 128 KiB: the first attempt (budget 2·MAP_BYTES) succeeds, and its work is in the
    // count (short check S1-18, N4).
    let small = 1 << 17;
    let (results, first, _) = run(1, small, &Limits::default());
    assert_eq!(results, vec![Ok(())]);
    assert!(
        first.programs > size + small as u64,
        "the first attempt's work in the count: {}",
        first.programs
    );
    let (results, four, held_four) = run(4, inner, &Limits::default());
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(
        four.programs - one.programs,
        3 * size,
        "a map is one unpacking"
    );
    assert!(
        held_one >= 2 * 65_536,
        "the start of a map in the held count: {held_one}"
    );
    assert!(
        held_four - held_one < 2 * 65_536,
        "a map in the held count once: {held_one} → {held_four}"
    );
    let (results, _, _) = run(
        1,
        inner,
        &Limits {
            held: 100_000,
            ..Limits::default()
        },
    );
    assert_eq!(
        results,
        vec![Err(Refusal::Limit {
            what: "held",
            limit: 100_000
        })]
    );
    let (results, _, _) = run(
        1,
        inner,
        &Limits {
            programs: size + 100_000,
            ..Limits::default()
        },
    );
    assert_eq!(
        results,
        vec![Err(Refusal::Limit {
            what: "programs",
            limit: size + 100_000
        })]
    );
}

/// The glyph choice memory counts in `held` (diff review S1-18, item 9): 1 000 different codes of a
/// CID font hold at least 1 000 entries, and a `held` limit below that — `Limit`.
#[test]
fn picks_count_in_held() {
    let spec = FontSpec::type0(
        "LiberationSans",
        "/Subtype /CIDFontType2 /BaseFont /LiberationSans",
        Some(Embed::new(
            "FontFile2",
            "",
            liberation("LiberationSans-Regular"),
        )),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <0024> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let picks = |limits: &Limits| {
        let lib = Library::new(&limits.freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        fonts.program(&font).unwrap();
        let before = held(&fonts, &lib);
        for code in 1..=1000 {
            if let Err(e) = fonts.pick_glyph(&font, code) {
                return (before, Err((code, e)));
            }
        }
        (before, Ok(held(&fonts, &lib)))
    };
    let (before, after) = picks(&Limits::default());
    let after = after.unwrap();
    let entry = std::mem::size_of::<(u32, Pick)>();
    assert!(after - before >= 1000 * entry, "{before} → {after}");
    let limit = before + 500 * entry;
    let (_, refused) = picks(&Limits {
        held: limit,
        ..Limits::default()
    });
    assert!(
        matches!(
            refused,
            Err((code, Refusal::Limit { what: "held", .. })) if code <= 1000
        ),
        "{refused:?}"
    );
}

/// An outline at a saturated origin (diff review S1-18, item 4; principle 7): the outline shift to
/// the origin `i64::MAX`, `i64::MIN` (`Tm` 10³⁵ in the interpreter) saturates rather than
/// overflows; at the origin (0, 0) — the same outline without a shift.
#[test]
fn charpath_at_saturated_origin() {
    let spec = tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN);
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let show = [12.0, 0.0, 0.0, -12.0, 36.0, 36.0];
    let plain = fonts
        .charpath(&font, u32::from(b'H'), show, 72, [0, 0])
        .unwrap();
    assert!(!plain.is_empty());
    let far = fonts
        .charpath(&font, u32::from(b'H'), show, 72, [i64::MAX, i64::MIN])
        .unwrap();
    let points = |segs: &[Seg]| -> Vec<[i64; 2]> {
        segs.iter()
            .flat_map(|s| match *s {
                Seg::Move(p) | Seg::Line(p) => vec![p],
                Seg::Cubic(a, b, c) => vec![a, b, c],
            })
            .collect()
    };
    let expected: Vec<[i64; 2]> = points(&plain)
        .into_iter()
        .map(|p| [p[0].saturating_add(i64::MAX), p[1].saturating_add(i64::MIN)])
        .collect();
    assert_eq!(points(&far), expected);
}

/// T5 (brief S1-109, D4), the half of `ifpdf-font`: `tt_unk` of the measure `s1109_font`, a
/// `/TrueType` font whose `/FontFile2` has the filter `/XXXDecode`, opens the substitute its twin
/// without a program opens, and the stream is never decoded. A filter after a known one and
/// another unknown name keep `pdf.unsupported`; a descendant of `/Type0` with the same stream
/// opens what its twin without the program opens (T2 of S1-155, D2). Catches `ifpdf-font` still
/// decoding the stream, the predicate applied beyond the measured shapes and the gate left for
/// simple fonts.
#[test]
fn undecodable_program_opens_the_substitute_of_the_twin() {
    let dict = format!("/Subtype /TrueType /BaseFont /BCDEEE+Unknown-Regular {WIN}");
    let program = |filter: &str| {
        Some(Embed::new(
            "FontFile2",
            &format!(" /Filter {filter}"),
            b"not a font program ".repeat(20),
        ))
    };
    let twin = program_of(FontSpec::simple(&dict, 32, None)).unwrap();
    let case = program_of(FontSpec::simple(&dict, 32, program("/XXXDecode"))).unwrap();
    assert!(twin.substitute.is_some());
    assert_eq!(
        (case.format, case.substitute, case.how),
        (twin.format, twin.substitute, twin.how)
    );
    let unsupported = |spec: FontSpec| match program_of(spec) {
        Err(Refusal::Pdf(error)) => error.kind == ifpdf_model::ErrorKind::Unsupported,
        _ => false,
    };
    assert!(unsupported(FontSpec::simple(
        &dict,
        32,
        program("[/FlateDecode /XXXDecode]")
    )));
    assert!(unsupported(FontSpec::simple(
        &dict,
        32,
        program("/YYYDecode")
    )));
    // T2 of S1-155 (D2, measures `s1155`, `s1155_cidf`): a `/CIDFontType2` descendant with the
    // same stream opens what its twin without the program opens.
    let cid = "/Subtype /CIDFontType2 /BaseFont /Unknown \
               /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
    let twin = program_of(FontSpec::type0("Unknown", cid, None)).unwrap();
    let case = program_of(FontSpec::type0("Unknown", cid, program("/XXXDecode"))).unwrap();
    assert_eq!(
        (case.format, case.substitute, case.how),
        (twin.format, twin.substitute, twin.how)
    );
}

/// A page of the first font of `spec` showing `<41>`, opened with the stop variant of the gs
/// reading (`-dPDFSTOPONERROR`).
fn doc_stop(spec: &FontSpec) -> ifpdf_model::Document {
    let bytes = pdf(spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
    ifpdf_model::Document::open_gs_reading_stop(
        ifpdf_model::Bytes::from(bytes),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .unwrap()
}

/// The program of the first font of `spec`, the document opened with the stop variant of the gs
/// reading (`-dPDFSTOPONERROR`).
fn program_of_stop(spec: FontSpec) -> Result<ifpdf_font::Program, Refusal> {
    let doc = doc_stop(&spec);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.program(&font)
}

/// T1 of brief S1-168, D1 (measures `s1168_bk`, `s1168_noopen`): the other measured shapes read as
/// the same font without a program, with the fault: class A — a `/FontFile` without `eexec`, a
/// `/Type1C` cut at a third, a `/CIDFontType2` and a `/CIDFontType0` cut at a third (the CJK
/// substitute), a `/FontFile3 /OpenType` cut at a third; class B — an empty `/FontFile3 /Type1C`
/// and `/FontFile`, and a broken zlib header under `/FontFile2`, `/FontFile` and
/// `/FontFile3 /Type1C`. With the stop variant of the gs reading class A keeps `Broken` and class
/// B opens the substitute. Another filter's decode error, and Flate data that fail after a valid
/// zlib header, keep the refusal. Catches a shape left refused, given another substitute or a
/// wider list, a wrong holder or key in a row, and D1 under the stop variant.
#[test]
fn broken_program_shapes_open_the_substitute_of_the_twin() {
    let ls = fixture("pdfetest-sans.ttf");
    let cff = fixture("type1c-2048.cff");
    let type1 = format!("/Subtype /Type1 /BaseFont /FooSans {WIN}");
    let truetype = format!("/Subtype /TrueType /BaseFont /FooSans {WIN}");
    let cid = "/Subtype /CIDFontType2 /BaseFont /FooSans \
               /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
    let mut no_eexec = b"%!PS-AdobeFont-1.0: FooSans 001.000\n".to_vec();
    no_eexec.extend((0..600u32).map(|i| (i * 37 + 11) as u8));
    let mut zlib = vec![0u8, 0];
    zlib.extend(b"not a zlib stream ".repeat(20));
    let hex: Vec<u8> = zlib
        .iter()
        .flat_map(|b| format!("{b:02X}").into_bytes())
        .chain(*b">")
        .collect();
    let otf = fixture("otf-cff.otf");
    let cid_cff = fixture("cid-fdarray.cff");
    let cid0 = "/Subtype /CIDFontType0 /BaseFont /FooSans \
                /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
    let simple = |dict: &str, embed| FontSpec::simple(dict, 32, embed);
    let cases: [(FontSpec, FontSpec, &str, bool); 10] = [
        (
            simple(
                &truetype,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /OpenType",
                    otf[..otf.len() / 3].to_vec(),
                )),
            ),
            simple(&truetype, None),
            "OpenType: CFF table past the end",
            true,
        ),
        (
            simple(&type1, Some(Embed::new("FontFile", "", no_eexec))),
            simple(&type1, None),
            "Type 1: no eexec",
            true,
        ),
        (
            simple(
                &type1,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /Type1C",
                    cff[..cff.len() / 3].to_vec(),
                )),
            ),
            simple(&type1, None),
            "CFF: INDEX past the end of the program",
            true,
        ),
        (
            FontSpec::type0(
                "FooSans",
                cid,
                Some(Embed::new("FontFile2", "", ls[..ls.len() / 3].to_vec())),
            ),
            FontSpec::type0("FooSans", cid, None),
            "sfnt: table past the end of the program",
            true,
        ),
        (
            FontSpec::type0(
                "FooSans",
                cid0,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /CIDFontType0C",
                    cid_cff[..cid_cff.len() / 3].to_vec(),
                )),
            ),
            FontSpec::type0("FooSans", cid0, None),
            "CFF: INDEX past the end of the program",
            true,
        ),
        (
            simple(
                &type1,
                Some(Embed::new("FontFile3", "/Subtype /Type1C", Vec::new())),
            ),
            simple(&type1, None),
            "empty font program",
            false,
        ),
        (
            simple(&type1, Some(Embed::new("FontFile", "", Vec::new()))),
            simple(&type1, None),
            "empty font program",
            false,
        ),
        (
            simple(
                &truetype,
                Some(Embed::new(
                    "FontFile2",
                    " /Filter /FlateDecode",
                    zlib.clone(),
                )),
            ),
            simple(&truetype, None),
            "the stream does not decode",
            false,
        ),
        (
            simple(
                &type1,
                Some(Embed::new(
                    "FontFile",
                    " /Filter /FlateDecode",
                    zlib.clone(),
                )),
            ),
            simple(&type1, None),
            "the stream does not decode",
            false,
        ),
        (
            simple(
                &type1,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /Type1C /Filter /FlateDecode",
                    zlib,
                )),
            ),
            simple(&type1, None),
            "the stream does not decode",
            false,
        ),
    ];
    for (case, twin, fault, class_a) in cases {
        let twin = program_of(twin).unwrap();
        assert!(twin.substitute.is_some(), "{fault}");
        let p = program_of(case.clone()).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how, p.unread),
            (twin.format, twin.substitute, twin.how, Some(fault)),
        );
        match program_of_stop(case) {
            Err(Refusal::Broken(why)) => assert!(class_a && why == fault, "{fault}: {why}"),
            Ok(p) => assert!(!class_a && p.unread == Some(fault), "{fault}"),
            other => panic!("{fault}: {other:?}"),
        }
    }
    // Class B is `/FlateDecode` alone with a broken zlib header (`bk_flate_bad`): data of another
    // filter that do not decode, Flate data under a chain (diff review P1, item 2), and a valid
    // header followed by a stored block (RFC 1951 §3.2.4) and a block of the reserved type 3
    // (§3.2.3), not measured (second diff review P1, item 1), keep the refusal.
    let part = &ls[..4096];
    let mut late = vec![0x78, 0x01, 0x00];
    late.extend((part.len() as u16).to_le_bytes());
    late.extend((!(part.len() as u16)).to_le_bytes());
    late.extend(part);
    late.push(0x07);
    for (filter, data) in [
        ("/ASCII85Decode", b"{{{{ not ASCII85 ~>".to_vec()),
        ("[/ASCIIHexDecode /FlateDecode]", hex),
        ("/FlateDecode", late),
    ] {
        let embed = Embed::new("FontFile2", &format!(" /Filter {filter}"), data);
        match program_of(simple(&truetype, Some(embed))) {
            Err(Refusal::Pdf(e)) => assert_eq!(e.kind, ifpdf_model::ErrorKind::Malformed),
            other => panic!("{filter}: {other:?}"),
        }
    }
}

/// `t1.pfb` with `block` inserted before `currentdict end` of its clear-text segment, the PFB
/// segment length fixed (brief S1-168, T4).
fn t1_with(block: &[u8]) -> Vec<u8> {
    let data = fixture("t1.pfb");
    let n = u32::from_le_bytes(data[2..6].try_into().unwrap()) as usize;
    let clear = &data[6..6 + n];
    let at = clear
        .windows(15)
        .position(|w| w == b"currentdict end")
        .unwrap();
    let mut out = data[..2].to_vec();
    out.extend(((n + block.len()) as u32).to_le_bytes());
    out.extend(&clear[..at]);
    out.extend(block);
    out.extend(&clear[at..]);
    out.extend(&data[6 + n..]);
    out
}

/// T4 of brief S1-168, D9 (measures `s1168_mm`, `s1168_mmy`): the blocks `wv` and `bo` of
/// `docs/tasks/S1-168/method/s1168_p2_gen.py` in an embedded Type 1 program. `/WeightVector`, under
/// `/Type1` and `/MMType1`, reads as the same font without a program; under the stop variant of the
/// gs reading, flags 32 and 34 take the substitute of an unknown name with flags 32, and another
/// value keeps a refusal. `/Blend` alone under `/MMType1` opens the program. Catches `/Blend` taken
/// as the trigger, the `/Type1` program still drawn, the stop variant drawing the font's own twin
/// or an unmeasured flags value, and an MMType1 `/Blend` program still refused.
#[test]
fn weight_vector_programs_open_the_substitute_of_the_twin() {
    let wv = t1_with(b"/WeightVector [0.5 0.5] def\n");
    let bo = t1_with(b"/Blend 3 dict dup begin /Private 1 dict def end readonly def\n");
    let spec = |sub: &str, base: &str, flags: u32, data: Option<&Vec<u8>>| {
        FontSpec::simple(
            &format!("/Subtype /{sub} /BaseFont /{base}"),
            flags,
            data.map(|d| Embed::new("FontFile", "", d.clone())),
        )
    };
    let unknown = program_of(spec("Type1", "FooMM", 32, None)).unwrap();
    let why = Some(ifpdf_font::WEIGHT_VECTOR);
    for sub in ["Type1", "MMType1"] {
        let twin = program_of(spec(sub, "Times-Bold", 34, None)).unwrap();
        assert_ne!(twin.substitute, unknown.substitute);
        let p = program_of(spec(sub, "Times-Bold", 34, Some(&wv))).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how, p.unread),
            (twin.format, twin.substitute, twin.how, why),
            "{sub}"
        );
        let stop = program_of_stop(spec(sub, "Times-Bold", 34, Some(&wv))).unwrap();
        assert_eq!(
            (stop.format, stop.substitute, stop.how, stop.unread),
            (unknown.format, unknown.substitute, unknown.how, why),
            "{sub}"
        );
        match program_of_stop(spec(sub, "Times-Bold", 4, Some(&wv))) {
            Err(Refusal::Later(text)) => assert!(text.contains("/Flags 4:"), "{text}"),
            other => panic!("{sub}: {other:?}"),
        }
    }
    let p = program_of(spec("MMType1", "FooMM", 32, Some(&bo))).unwrap();
    assert_eq!((p.format, p.masters, p.unread), (Format::Type1, true, None));
}

/// Diff review P2 of S1-168, remark 1 (D9 under the stop variant, measure `s1168_mmy`): two
/// `/WeightVector` programs (`/Times-Bold`, flags 34) drawn in turn with a cache for one face
/// reopen, after each eviction, the substitute of an unknown name with flags 32, as on their first
/// read. Catches a reopen that takes the font's own twin.
#[test]
fn weight_vector_programs_reopen_the_unknown_substitute() {
    let wv = t1_with(b"/WeightVector [0.5 0.5] def\n");
    let spec = |base: &str, flags: u32, data: Option<&Vec<u8>>| {
        FontSpec::simple(
            &format!("/Subtype /Type1 /BaseFont /{base}"),
            flags,
            data.map(|d| Embed::new("FontFile", "", d.clone())),
        )
    };
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let m = [24 << 16, 0, 0, 24 << 16];
    let glyph = |doc: &ifpdf_model::Document| {
        let mut fonts = Fonts::new(doc, &lib, &Limits::default()).unwrap();
        fonts.glyph_at(&first_font(doc), 0x41, m, 300)
    };
    let unknown = glyph(&doc_stop(&spec("FooMM", 32, None)));
    assert!(unknown.is_ok(), "{:?}", unknown.err());
    let twin = glyph(&doc_stop(&spec("Times-Bold", 34, None)));
    assert!(twin != unknown, "the twin draws another glyph");
    let doc = doc_stop(&spec("Times-Bold", 34, Some(&wv)));
    let fonts2 = [first_font(&doc), first_font(&doc)];
    let cycle = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        for i in 0..6usize {
            let g = fonts.glyph_at(&fonts2[i % 2], 0x41, m, 300);
            assert!(g == unknown, "call {i}: not the glyph of the unknown name");
        }
        fonts.spent().programs
    };
    let once = cycle(&Limits::default());
    let reopened = cycle(&Limits {
        cache: 1,
        ..Limits::default()
    });
    assert!(reopened > once, "{reopened} > {once}");
}
