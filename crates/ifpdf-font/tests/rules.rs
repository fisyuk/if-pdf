//! Правила без gs через API `ifpdf-font` (бриф S1-18, A3): выбор глифа §12
//! (строки 128–152, 195–206 таблицы research/25 §19), программа и карта (Р5),
//! ширины из программы (§13), порог §6.2 на настоящем глифе (строки e3).

mod common;

use std::sync::Arc;

use common::{
    Embed, FontSpec, cid_descendant, double_run_length, first_font, fixture, liberation, open,
    page_fonts, pdf, pdf_fonts, pdf_with, post3, shared_program, type0_with,
};
use ifpdf_content::Substitute;
use ifpdf_font::{Fonts, Format, GlyphImage, Library, Limits, Pick, Refusal, Seg, Spent};

/// Что должен дать код.
#[derive(Clone, Copy, Debug)]
enum Want {
    /// Глиф символа Юникода в `pdfetest-sans.ttf` (у производных TrueType GID те же).
    Char(char),
    /// Глиф с этим именем.
    Name(&'static str),
    /// Глиф 0, рисуется (`.notdef`).
    Notdef,
    /// Ничего не рисуется.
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

/// Type 1 `t1-dagger.pfb`: глифы `A` и `dagger`, встроенная кодировка 0x41 → A, 0xB2 →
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
            assert_eq!((pick.gid, pick.draw), (base, true), "{case}: ждали {c}");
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
        Want::Empty => assert!(!pick.draw, "{case}: ждали пусто, {pick:?}"),
    }
}

/// GID символа в `pdfetest-sans.ttf` через выбор §12 по (3,1) с флагом 32 без
/// `/Encoding`: другой путь к тому же глифу — `uniXXXX` через AGL.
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
    assert!(pick.gid != 0, "{c} в подмножестве");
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
        // 150, 151 — по ISO 32000-1 §9.6.6.4 (решение Ильи 2026-11-29 «стандарт сильнее
        // gs»): флаг Nonsymbolic — таблица имён, имя `/BaseFont` не в счёт (gs — A);
        // `.notdef` из `post` рисуется (gs — пусто).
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
        // 151 без имён глифов (`post` 3.0): `.notdef` в `post` не найден — правило gs,
        // сам код через cmap (ревью диффа шага 4, Н7; замер `К-notdef-post3`: gs — «A»).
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
        // §9.6.6.4: пустое место MacExpert (0xA8) — из StandardEncoding, `currency`
        // (ревью диффа шага 4, Н4; gs — пусто, замер `К-fill-expert-a8`). Битый
        // `/Differences` — вход вне стандарта, без дополнения (короткое повторное ревью,
        // Н4): база без `/Differences`, пустое место — сам код через cmap (3,1), «¨».
        // gs здесь шрифт отвергает и подставляет свой (замер `measurements.md`) — очередь.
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
        // 197, 200, 203, 204, 206 — по ISO 32000-1 (решение Ильи 2026-11-29): словарь без
        // `/BaseEncoding` у встроенного — от встроенной (табл. 114; gs — StandardEncoding:
        // 197 — B, 206 — A); имя кодировки действует и у Symbol (табл. 111; gs —
        // встроенная, B); имени нет в программе — `.notdef` (§9.6.6.2; gs — `uni00c0`).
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
        // Дополнение StandardEncoding — только у TrueType (§9.6.6.4): у Type 1 пустое
        // место MacRoman 0xB2 — `.notdef` (короткое повторное ревью, Н4), хотя `dagger`
        // есть и во встроенной кодировке на 0xB2, и в StandardEncoding.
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

fn unembedded(base: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /Type1 /BaseFont /{base} {WIN}"),
        32,
        None,
    )
}

/// Карта невстроенных и программы (Р5; строки 172–187).
#[test]
fn programs_and_map() {
    let p = program_of(unembedded("Helvetica")).unwrap();
    assert_eq!(
        (p.format, p.substitute),
        (Format::TrueType, Some("LiberationSans-Regular.ttf"))
    );
    let p = program_of(unembedded("Arial,Bold")).unwrap();
    assert_eq!(p.substitute, Some("LiberationSans-Bold.ttf"));
    // Вне карты — подстановка по флагам, как gs (бриф S1-41, Р6; сетка 1.1), в том числе
    // с префиксом подмножества и без дескриптора; точные `Symbol`, `ZapfDingbats` — свой
    // шрифт Type 1 (бриф S1-74, Р5), `ABCDEF+ZapfDingbats` — по флагам, как прочие префиксы.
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
    // Невстроенный CID — PDFE CJK Sans (бриф S1-41, Р7).
    let program = program_of(cid).expect("невстроенный CID");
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
    for (case, data) in [
        (181, vec![b'x'; 4096]),
        (182, ls[..ls.len() / 3].to_vec()),
        (183, Vec::new()),
    ] {
        assert!(
            matches!(
                program_of(embed("FontFile2", data)),
                Err(Refusal::Broken(_))
            ),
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
    let mm = FontSpec::simple(&format!("/Subtype /MMType1 /BaseFont /X {WIN}"), 32, None);
    assert!(matches!(program_of(mm), Err(Refusal::Later(_))));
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

/// GID ≥ `num_glyphs` у CIDFontType2 — глиф CID 0 и запись «по стандарту» (бриф S1-41, Р2;
/// до посадки 3 — `GsOnly` до FreeType).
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
    // CID без глифа (бриф S1-41, Р2): notdef-записи нет — CID 0, GID 0; gs рисует глиф 0
    // не так, как свой CID 0 (замер шага 3.5) — запись «по стандарту».
    assert_eq!(
        fonts.pick_glyph(&font, 0x7000).unwrap(),
        Pick { gid: 0, draw: true }
    );
    assert_eq!(fonts.by_standard().len(), 1);
    assert!(fonts.pick_glyph(&font, 36).is_ok());
}

/// Ширины из программы (§13): TrueType с upem 2048 и Type1C с FontMatrix 1/2048
/// из тех же контуров дают ту же ширину в 1/1000 em.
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

/// Подстановка Symbol и ZapfDingbats (бриф S1-74, Р4–Р5): без `/Widths` ширина из
/// программы Type 1 в 1/1000 em — WX кода во встроенной кодировке по AFM `fonts/symbol/`
/// (FontMatrix программы, как у встроенного Type 1, а не единичная). ZapfDingbats 0x80 и
/// 0x8D — коды AFM вне D.6 (S1-74 П3, Р1): WX 390 (a89) и 334 (a96).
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

/// Порог §6.2 на глифе Liberation Sans (research/25 §6.2, e3): последний кегль
/// битмапом и первый контуром.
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
    for (ch, dpi, bitmap, outline) in [
        (b'o', 300, 162.25, 162.5),
        (b'O', 300, 112.25, 112.5),
        (b'g', 600, 68.0, 68.25),
        (b'o', 72, 679.75, 680.0),
    ] {
        let at = |pt: f64| (pt * 65536.0) as i32;
        let glyph = |fonts: &mut Fonts<'_, '_>, pt| {
            fonts
                .glyph_at(&font, u32::from(ch), [at(pt), 0, 0, at(pt)], dpi)
                .unwrap()
        };
        match glyph(&mut fonts, bitmap) {
            GlyphImage::Bitmap(b) => {
                if ch == b'o' && dpi == 300 {
                    // Рамка §6.2 — 319×371 (e3); растр FreeType внутри неё.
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

/// Пределы Р12: `loads` и `sizes` — `Limit`; пиксели от ёмкости кешей не
/// зависят (кеш 0 байт и по умолчанию дают те же глифы).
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
        "sizes — смены пары в порядке страницы"
    );
    let (tiny, tiny_spent) = render(&Limits {
        cache: 0,
        ..Limits::default()
    });
    assert_eq!(full, tiny, "пиксели не зависят от ёмкости кеша");
    // Грань в работе не вытесняется; глифов в кеше нет.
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

/// Сборка матрицы символа (§4.1–§4.2) через сцепление `research/21` §1.4 даёт
/// то же 16.16, что прямая формула FontMatrix × fs × diag(1, −1) у прямого
/// текста (два пути к одному ответу); у поворота на 90° — перестановка.
#[test]
fn char_tm_assembly() {
    for dpi in [72u32, 300, 600] {
        let r = dpi as f32 / 72.0;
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
                let got = ifpdf_font::char_tm(fm, show, dpi).unwrap();
                let v = (fm[0] * f64::from(fs) * 65536.0 + 0.5).trunc() as i32;
                if fs == 162.25 {
                    // Цепочка f32 (×dpi/72, ×72/dpi) теряет младший разряд: 10 633 215
                    // при 300 dpi против 10 633 216 прямой формулы — правило §4.1.
                    assert!(
                        (got[0] - v).abs() <= 1 && got[0] == got[3],
                        "{fs} pt {dpi} dpi"
                    );
                } else {
                    assert_eq!(got, [v, 0, 0, v], "{fs} pt {dpi} dpi {fm:?}");
                }
            }
        }
        let rot = ifpdf_content::Matrix::new([0.0, 12.0, -12.0, 0.0, 36.0, 72.0]);
        let show = rot
            .then(&ifpdf_content::Matrix::start(device.map(f64::from)))
            .gs;
        let got = ifpdf_font::char_tm([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], show, dpi).unwrap();
        // Поворот на 90° против часовой: у FreeType (ось y вверх) xx = cos = 0,
        // xy = −sin, yx = sin, yy = 0.
        assert_eq!(got, [0, -(12 << 16), 12 << 16, 0], "{dpi}: поворот на 90°");
    }
    let huge = [1e6f32, 0.0, 0.0, -1e6, 0.0, 0.0];
    assert_eq!(
        ifpdf_font::char_tm([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], huge, 72),
        None,
        "переполнение 16.16"
    );
}

/// Предел `sizes` у `charpath` (ревью безопасности): 10⁵ путей глифа с
/// чередованием двух кеглей при `sizes` = 100 — `Limit` на 101-й смене пары;
/// `charpath` и `glyph_at` считают одним счётчиком.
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
    // Тот же счётчик у glyph_at: следующая смена пары — тоже отказ.
    assert!(matches!(
        fonts.glyph_at(&font, u32::from(b'H'), [9 << 16, 0, 0, 9 << 16], 72),
        Err(Refusal::Limit { what: "sizes", .. })
    ));
}

/// Повторное открытие грани после вытеснения — в счёт `programs` (ревью
/// безопасности): два шрифта по кругу при кеше на одну грань — `Limit`; при кеше на
/// обе грани каждая программа распакована один раз за страницу, как при одном
/// открытии.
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
    // Два прогона — два разных `Arc<Font>`: для `Fonts` это два шрифта.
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
        "кеш на одну грань: каждый вызов открывает грань заново"
    );
    let (refused, spent) = cycle(&Limits::default());
    assert_eq!(refused, None);
    assert_eq!(spent.programs, 2 * size, "по одной распаковке на шрифт");
}

/// Поток RunLengthDecode: `len` нулевых байт, кроме `at` → `value` (ISO 32000-1,
/// §7.4.5).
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

/// `CIDToGIDMap` хранится не длиннее 2·65 536 байт (ревью безопасности): карта на
/// 10⁸ байт даёт тот же глиф CID 65 535 и ту же память, что карта ровно на
/// 131 072 байта (замер gs: карта длиннее 131 072 байт и CID 65 535 — как у gs,
/// `measurements.md`).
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

/// Отказ бюджета памяти FreeType при поиске глифа по имени — `Limit`, а не «нет
/// глифа» (ревью диффа S1-18, п. 8): имя `/foo` не из AGL, TrueType (3, 1) ищет его
/// в `post`, и FreeType грузит имена при первом поиске. Бюджет — между пиком
/// открытия грани и памятью после поиска.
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
    // Имени `/foo` в программе нет: глиф — по коду 65 в cmap (3, 1).
    fonts.pick_glyph(&font, 65).unwrap();
    let named = lib.memory();
    assert!(
        named > opened,
        "имена post грузятся при поиске: {opened} → {named}"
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

/// Байты сведений `Fonts` (`Limits::held`): память счёта без кешей и FreeType.
fn held(fonts: &Fonts<'_, '_>, lib: &Library) -> usize {
    let spent = fonts.spent();
    spent.memory - spent.cache - lib.memory()
}

/// Страница шрифтов `dicts` и объектов `extra`: шрифты по первому показу, выбор глифа
/// кода `code` у каждого; итоги выбора и счёт.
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

/// `/Differences` (ревью диффа S1-18, п. 1): хранятся только коды 0…255 — массив из
/// 10⁴ имён держит столько же, сколько его первые 256; общий `/Encoding` N шрифтов
/// разбирается и идёт в счёт `held` один раз — по сравнению с N копиями объекта;
/// правила выбора (таблица 256 кодов) — в счёте у каждого шрифта.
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
        "коды за 255 не хранятся"
    );
    let one = held_of(2, 256, false) - held_of(2, 256, true);
    assert!(one > 0, "общий /Encoding — один разбор на страницу");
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
        "правила выбора в счёте: {plain}"
    );
}

/// Имена `/Encoding` и `/BaseEncoding` (короткая проверка S1-18, Н1): у N шрифтов с
/// общим `/Encoding` копия имени есть у каждого шрифта и у каждого в счёте `held`;
/// бомба ревьюера — 256 шрифтов, имя на 4 МиБ — отказ `Limit` при пределах по умолчанию.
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
            "имя {} в счёте у каждого шрифта",
            form("…")
        );
        let limits = Limits::default();
        let (results, _, held) = run(256, form(&"b".repeat(4 << 20)), &limits);
        assert!(
            results.contains(&Err(Refusal::Limit {
                what: "held",
                limit: limits.held as u64
            })),
            "бомба {}: {:?}",
            form("…"),
            results.last()
        );
        assert!(held <= limits.held, "{held}");
    }
}

/// `CIDToGIDMap` по объекту (ревью диффа S1-18, п. 2): общая карта N шрифтов
/// распаковывается один раз за страницу; работа обеих попыток распаковки (выход всех
/// звеньев цепочки) — в счёте `programs`, хранимое начало — в счёте `held`.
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
        "работа распаковки карты в счёте: {}",
        one.programs
    );
    // Звено 128 КиБ: первая попытка (бюджет 2·MAP_BYTES) удаётся, и в счёте — её работа
    // (короткая проверка S1-18, Н4).
    let small = 1 << 17;
    let (results, first, _) = run(1, small, &Limits::default());
    assert_eq!(results, vec![Ok(())]);
    assert!(
        first.programs > size + small as u64,
        "работа первой попытки в счёте: {}",
        first.programs
    );
    let (results, four, held_four) = run(4, inner, &Limits::default());
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(
        four.programs - one.programs,
        3 * size,
        "карта — одна распаковка"
    );
    assert!(
        held_one >= 2 * 65_536,
        "начало карты в счёте held: {held_one}"
    );
    assert!(
        held_four - held_one < 2 * 65_536,
        "карта в счёте held один раз: {held_one} → {held_four}"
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

/// Память выбора глифа — в счёте `held` (ревью диффа S1-18, п. 9): 1 000 разных
/// кодов CID-шрифта держат не меньше 1 000 записей, и предел `held` ниже этого —
/// `Limit`.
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

/// Контур в насыщенном начале (ревью диффа S1-18, п. 4; принцип 7): сдвиг контура на
/// начало `i64::MAX`, `i64::MIN` (`Tm` 10³⁵ у интерпретатора) насыщается, а не
/// переполняется; при начале (0, 0) — тот же контур без сдвига.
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
