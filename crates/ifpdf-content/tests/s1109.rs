//! S1-109 P1: pages gs draws and the engine refused. The inputs repeat the cases of the measures
//! `s1109_kinds` and `s1109_shapes` (`docs/tasks/S1-109/method`), the expectations are their gs
//! outcomes: gs draws nothing and prints nothing (the page is ready), or gs draws its own
//! appearance or prints a message (the page keeps its refusing kind).
mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{
    Feature, Flow, Font, Interpreter, Operator, Options, Outcome, Paint, PaintKind, Sink, StreamRef,
};
use ifpdf_model::ObjId;

/// One print annotation without `/AP` on a page 200 × 200, as `annot` of the generators.
fn annot(body: &str) -> Vec<u8> {
    Page::new(
        b"0.2 0 0 0 k 0 0 200 200 re f ",
        b"<< /Font << /Helv 6 0 R >> >>",
    )
    .size(200)
    .page_extra(b" /Annots [5 0 R]")
    .obj(
        5,
        format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>").as_bytes(),
    )
    .obj(6, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    .bytes()
}

/// T1 (brief S1-109, D1): the `an_` cases of the rows N1–N6 of both generators. `true`: gs draws
/// nothing, silently, and the page has no `annotation_synth`; `false`: a neighbour gs draws or
/// reports, the feature stays. Catches a shape made empty that gs draws and a measured shape left
/// refusing.
#[test]
fn own_view_is_empty_where_gs_draws_nothing() {
    let mut cases: Vec<(String, String, bool)> = Vec::new();
    let mut case = |name: String, body: String, empty: bool| cases.push((name, body, empty));
    // N1.
    for subtype in ["Movie", "Foo"] {
        case(
            format!("an_{}", subtype.to_lowercase()),
            format!("/Subtype /{subtype} /C [1 0 0] /Border [0 0 3]"),
            true,
        );
    }
    // N2.
    case(
        "an_stamp_noname".into(),
        "/Subtype /Stamp /C [1 0 0] /Border [0 0 3]".into(),
        true,
    );
    case(
        "an_stamp_noname_plain".into(),
        "/Subtype /Stamp".into(),
        true,
    );
    case(
        "an_stamp_draft".into(),
        "/Subtype /Stamp /Name /Draft /C [1 0 0]".into(),
        false,
    );
    // N3–N5: `(subtype, geometry, [_b0, _plain, _b0c, _c, _b3, _bs])`; `None`: no such case.
    let shapes: [(&str, &str, [Option<bool>; 6]); 6] = [
        ("Square", "", [Some(true); 6]),
        ("Circle", "", [Some(true); 6]),
        (
            "Polygon",
            " /Vertices [50 50 150 60 100 150]",
            [Some(true); 6],
        ),
        (
            "PolyLine",
            " /Vertices [50 50 150 60 100 150]",
            [Some(true), Some(false), Some(true), Some(false), None, None],
        ),
        (
            "Line",
            " /L [50 100 150 100]",
            [Some(true), Some(false), Some(true), Some(false), None, None],
        ),
        (
            "Ink",
            " /InkList [[50 50 100 150 150 50]]",
            [
                Some(true),
                Some(true),
                Some(false),
                Some(false),
                Some(true),
                Some(true),
            ],
        ),
    ];
    for (subtype, geometry, mut rows) in shapes {
        // `_c`: a colour and the default width 1 is drawn for every subtype of these rows.
        rows[3] = Some(false);
        let base = format!("/Subtype /{subtype}{geometry}");
        let low = subtype.to_lowercase();
        let tails = [
            ("b0", " /Border [0 0 0]"),
            ("plain", ""),
            ("b0c", " /Border [0 0 0] /C [1 0 0]"),
            ("c", " /C [1 0 0]"),
            ("b3", " /Border [0 0 3]"),
            ("bs", " /BS << /W 3 >>"),
        ];
        for ((tag, tail), empty) in tails.into_iter().zip(rows) {
            if let Some(empty) = empty {
                case(format!("an_{low}_{tag}"), format!("{base}{tail}"), empty);
            }
        }
        if matches!(subtype, "Square" | "Circle" | "Polygon") {
            case(
                format!("an_{low}_b0ic"),
                format!("{base} /Border [0 0 0] /IC [0 1 0]"),
                false,
            );
        }
    }
    for (name, body, empty) in [
        ("an_polygon_nogeo_plain", "/Subtype /Polygon", true),
        (
            "an_polygon_nogeo_b0c",
            "/Subtype /Polygon /Border [0 0 0] /C [1 0 0]",
            true,
        ),
        (
            "an_polyline_b0_le",
            "/Subtype /PolyLine /Vertices [50 50 150 60 100 150] /LE [/ClosedArrow /Circle] /Border [0 0 0]",
            true,
        ),
        (
            "an_line_b0_le",
            "/Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /Circle] /Border [0 0 0]",
            true,
        ),
        (
            "an_line_b0_le_ic",
            "/Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /Circle] /Border [0 0 0] /IC [0 1 0]",
            false,
        ),
        ("an_line_nogeo_b0", "/Subtype /Line /Border [0 0 0]", true),
        (
            "an_polyline_nogeo_b0",
            "/Subtype /PolyLine /Border [0 0 0]",
            false,
        ),
        ("an_ink_nogeo_plain", "/Subtype /Ink", true),
        ("an_highlight_nogeo", "/Subtype /Highlight", true),
    ] {
        case(name.into(), body.into(), empty);
    }
    // N6.
    for subtype in ["Highlight", "Underline", "StrikeOut", "Squiggly"] {
        let base = format!("/Subtype /{subtype} /QuadPoints [40 120 160 120 40 100 160 100]");
        let low = subtype.to_lowercase();
        for (tag, tail, empty) in [
            ("noc", " /Border [0 0 0]", true),
            ("plain", "", true),
            ("b3", " /Border [0 0 3]", true),
            ("bs", " /BS << /W 3 >>", true),
            ("c", " /C [1 0 0]", false),
        ] {
            case(format!("an_{low}_{tag}"), format!("{base}{tail}"), empty);
        }
    }
    // 2 of N1, 3 of N2, 35 by the tails, 9 named, 20 of N6.
    assert_eq!(cases.len(), 69);
    let mut wrong = Vec::new();
    for (name, body, empty) in &cases {
        let (outcome, _) = run(&annot(body));
        let synth = outcome.features.contains(&Feature::AnnotationSynth);
        if synth == *empty || (*empty && !outcome.repairs.is_empty()) {
            wrong.push(name.as_str());
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

const RED: &[u8] = b"0 1 1 0 k 20 20 60 60 re f ";
const BLUE: &[u8] = b"1 1 0 0 k 110 110 50 50 re f ";
const TEXT: &[u8] = b"0 0 0 1 k BT /H 20 Tf 20 100 Td ";
const HELV: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const FONT: &[u8] = b"<< /Font << /H 5 0 R >> >>";
const XOBJECT: &[u8] = b"<< /XObject << /X 5 0 R >> >>";
const STATE: &[u8] = b"<< /ExtGState << /G 5 0 R >> >>";
const DO: &[u8] = b"q 1 0 0 1 20 20 cm /X Do Q ";
const SQUARE: &[u8] = b"0 1 1 0 k 0 0 50 50 re f";
const IMAGE: &str = "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray";

/// A page 200 × 200 with the content, the resources and object 5, as `content` of the generators.
fn page(content: &[u8], resources: &[u8], five: &[u8]) -> Vec<u8> {
    Page::new(content, resources).size(200).obj(5, five).bytes()
}

/// The same content inside a form XObject (object 9) that the page calls.
fn nested(content: &[u8], resources: &[u8], five: &[u8]) -> Vec<u8> {
    Page::new(b"/F0 Do ", b"<< /XObject << /F0 9 0 R >> >>")
        .size(200)
        .obj(5, five)
        .obj(9, &form(content, Some(resources), b""))
        .bytes()
}

/// T4 (brief S1-109, D3): the repairs R1–R5. `true`: a case gs draws as the engine does (measures
/// `s1109_kinds`, `s1109_shapes`, `s1121_kinds`): the note stays, with today's text, and is a
/// drawn one. `false`: the same kind in a shape gs draws otherwise or that is not measured: the
/// page keeps the refusing kind. T1 of S1-121: the form rows of R1, R2 (both XObject sites), R4,
/// R5 are drawn. Catches the switch made too wide: a nested stream for R3, the `TJ` array, another
/// operator, another operand, a held note lost at the end of the stream, two held notes moved as
/// one, a token gs executes in parts, an image-like stream, the shared exit of the ExtGState keys.
#[test]
fn repairs_are_drawn_only_in_the_measured_shapes() {
    const Q: &str = "Q without q: skipped";
    const UNKNOWN: &str = "XObject of unknown /Subtype: skipped";
    const ABSENT: &str = "XObject without /Subtype: executed as a form";
    const HEX: &str = "operand not parsed: invalid character in a hexadecimal string";
    const TJ: &str = "operator Tj skipped: operand not parsed";
    const MODE: &str = "/BM /Custom: unknown mode (error executing PDF token)";
    let cat = |parts: &[&[u8]]| parts.concat();
    let xobject = |dict: &str, data: &[u8]| stream(dict.as_bytes(), data);
    let form_like = "/Type /XObject /BBox [0 0 50 50]";
    let blend: &[u8] = b"<< /Type /ExtGState /BM /Custom /CA 0.5 /ca 0.5 /LW 5 >>";
    let cases: Vec<(&str, Vec<u8>, &[&str], bool)> = vec![
        (
            "rp_q",
            page(&cat(&[b"Q ", RED, BLUE]), b"<<>>", b"null"),
            &[Q],
            true,
        ),
        (
            "rp_q_mid",
            page(
                &cat(&[
                    b"q 0.5 0 0 0.5 0 0 cm Q Q ",
                    RED,
                    b"q ",
                    BLUE,
                    b"Q Q ",
                    BLUE,
                ]),
                b"<<>>",
                b"null",
            ),
            &[Q],
            true,
        ),
        (
            "rp_xsub",
            page(
                &cat(&[DO, BLUE]),
                XOBJECT,
                &xobject(&format!("{form_like} /Subtype /Foo"), SQUARE),
            ),
            &[UNKNOWN],
            true,
        ),
        (
            "rp_xsub_none",
            page(&cat(&[DO, BLUE]), XOBJECT, &xobject(form_like, SQUARE)),
            &[ABSENT],
            true,
        ),
        (
            "rp_xsub_none_notype",
            page(
                &cat(&[DO, BLUE]),
                XOBJECT,
                &xobject("/BBox [0 0 50 50]", SQUARE),
            ),
            &[ABSENT],
            true,
        ),
        (
            "rp_hex",
            page(&cat(&[TEXT, b"<48G5> Tj (AB) Tj ET ", BLUE]), FONT, HELV),
            &[HEX, TJ],
            true,
        ),
        (
            "rp_hex_slash",
            page(&cat(&[TEXT, b"<48/5> Tj (AB) Tj ET ", BLUE]), FONT, HELV),
            &[HEX, TJ],
            true,
        ),
        (
            "rp_op",
            page(&cat(&[RED, b"UnknownOperator ", BLUE]), b"<<>>", b"null"),
            &["unknown operator UnknownOperator: skipped"],
            true,
        ),
        (
            "rp_op_args",
            page(&cat(&[RED, b"1 2 (x) /N Foo ", BLUE]), b"<<>>", b"null"),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "rp_op_path",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re Foo f ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "rp_op_text",
            page(&cat(&[TEXT, b"(A) Tj Foo (B) Tj ET ", BLUE]), FONT, HELV),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "rp_op_x",
            page(&cat(&[RED, b"x ", BLUE]), b"<<>>", b"null"),
            &["unknown operator x: skipped"],
            true,
        ),
        (
            "rp_op_pre_f",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re fX n ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator fX: skipped"],
            true,
        ),
        (
            "rp_bm",
            page(&cat(&[b"/G gs ", RED, BLUE]), STATE, blend),
            &[MODE],
            true,
        ),
        (
            "rp_bm_stroke",
            page(
                &cat(&[b"/G gs 0 1 1 0 K 20 20 60 60 re S ", BLUE]),
                STATE,
                b"<< /Type /ExtGState /LW 9 /BM /Custom /ca 0.5 >>",
            ),
            &[MODE],
            true,
        ),
        // The five kinds inside a form XObject: R1, R2, R4, R5 are drawn in every stream kind
        // (S1-121 D1, measure `s1121_kinds`); R3 keeps its page-level gate.
        (
            "form: R1",
            nested(&cat(&[b"Q ", RED]), b"<<>>", b"null"),
            &[Q],
            true,
        ),
        (
            "form: R2",
            nested(
                DO,
                XOBJECT,
                &xobject(&format!("{form_like} /Subtype /Foo"), SQUARE),
            ),
            &[UNKNOWN],
            true,
        ),
        (
            "form: R2 without /Subtype",
            nested(DO, XOBJECT, &xobject(form_like, SQUARE)),
            &[ABSENT],
            true,
        ),
        (
            "form: R3",
            nested(&cat(&[TEXT, b"<48G5> Tj ET"]), FONT, HELV),
            &[HEX, TJ],
            false,
        ),
        (
            "form: R4",
            nested(&cat(&[RED, b"Foo "]), b"<<>>", b"null"),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "form: R5",
            nested(&cat(&[b"/G gs ", RED]), STATE, blend),
            &[MODE],
            true,
        ),
        // R3: the string in a `TJ` array, before another operator, without an operator, two strings.
        (
            "rp_hex_tj",
            page(
                &cat(&[TEXT, b"[(A) <4Z> (B)] TJ (C) Tj ET ", BLUE]),
                FONT,
                HELV,
            ),
            &[HEX, "operator ] skipped: operand not parsed"],
            false,
        ),
        (
            "hex before '",
            page(&cat(&[TEXT, b"<48G5> ' ET ", BLUE]), FONT, HELV),
            &[HEX, "operator ' skipped: operand not parsed"],
            false,
        ),
        // A space follows: a token that ends the stream is the class 2 note of a cut stream.
        (
            "hex at the end",
            page(&cat(&[TEXT, b"<48G5> "]), FONT, HELV),
            &[HEX],
            false,
        ),
        (
            "two hex before Tj",
            page(&cat(&[TEXT, b"<4G> <4H> Tj ET ", BLUE]), FONT, HELV),
            &[HEX, TJ],
            false,
        ),
        // R3: another operand beside the bad string (gs differs: measure `s1109_review`).
        (
            "hx_str_before",
            page(
                &cat(&[TEXT, b"(A) <48G5> Tj (AB) Tj ET ", BLUE]),
                FONT,
                HELV,
            ),
            &[HEX, TJ],
            false,
        ),
        (
            "hx_str_after",
            page(
                &cat(&[TEXT, b"<48G5> (A) Tj (AB) Tj ET ", BLUE]),
                FONT,
                HELV,
            ),
            &[HEX, TJ],
            false,
        ),
        // R4: a name of several operators, a name that starts as a number.
        (
            "rp_op_glued_fq",
            page(
                &cat(&[b"q 0 1 1 0 k 20 20 60 60 re fQ ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator fQ: skipped"],
            false,
        ),
        (
            "rp_op_pre_fill",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re fill n ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator fill: skipped"],
            false,
        ),
        (
            "rp_op_num_f",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re 1f n ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator 1f: skipped"],
            false,
        ),
        // R2: a stream with image keys, a stream without `/BBox`.
        (
            "rp_xsub_unk_image",
            page(
                &cat(&[b"q 50 0 0 50 20 20 cm /X Do Q ", BLUE]),
                XOBJECT,
                &xobject(
                    &format!("/Type /XObject /Subtype /Foo {IMAGE}"),
                    b"\x00\x80\xff\x40",
                ),
            ),
            &[UNKNOWN],
            false,
        ),
        (
            "rp_xsub_none_bare",
            page(&cat(&[DO, BLUE]), XOBJECT, &xobject("", SQUARE)),
            &[ABSENT],
            false,
        ),
        // R5: another text of the shared exit.
        (
            "/CA 2",
            page(
                &cat(&[b"/G gs ", RED, BLUE]),
                STATE,
                b"<< /Type /ExtGState /CA 2 >>",
            ),
            &["/CA"],
            false,
        ),
    ];
    assert_eq!(cases.len(), 33);
    let mut wrong = Vec::new();
    for (name, pdf, texts, drawn) in &cases {
        let (outcome, _) = run(pdf);
        let noted = |text: &str, drawn: bool| {
            outcome.repairs.iter().any(|note| {
                note.code == "pdf.gs_repair"
                    && note.text.contains(text)
                    && outcome.drawn.contains(&note.text) == drawn
            })
        };
        let refusing = outcome.features.contains(&Feature::GsRepair);
        let other = outcome
            .repairs
            .iter()
            .any(|note| !outcome.drawn.contains(&note.text));
        let right =
            texts.iter().all(|text| noted(text, *drawn)) && refusing != *drawn && (other != *drawn);
        if !right {
            wrong.push(format!(
                "{name}: {:?} drawn {:?}",
                outcome.repairs, outcome.drawn
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The fonts of the text shows of a page run, in order.
#[derive(Default)]
struct Shown(Vec<Arc<Font>>);

impl Sink for Shown {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind {
            self.0.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// A page whose font `/F` (object 5) has the descriptor 6 with the font program 7 under `key`,
/// as `case` of the generator of the measure `s1109_font`; `filter` `None`: the twin, a descriptor
/// without a program. The font is set twice.
fn font_page(font: &str, base: &str, key: &str, inner: &str, filter: Option<&str>) -> Vec<u8> {
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /{base} /Flags 32 /ItalicAngle 0 /Ascent 800 \
         /Descent -200 /CapHeight 700 /StemV 80 /FontBBox [-100 -200 1000 900]{} >>",
        if filter.is_some() {
            format!(" /{key} 7 0 R")
        } else {
            String::new()
        }
    );
    let program = stream(
        format!(
            "{inner}/Filter {} /Length1 380",
            filter.unwrap_or("/XXXDecode")
        )
        .as_bytes(),
        &b"not a font program ".repeat(20),
    );
    Page::new(
        b"0 0 0 1 k BT /F 24 Tf 10 40 Td (Hamburg) Tj /F 12 Tf (Hamburg) Tj ET",
        b"<< /Font << /F 5 0 R >> >>",
    )
    .size(200)
    .obj(
        5,
        format!("<< /Type /Font {font} /FontDescriptor 6 0 R >>").as_bytes(),
    )
    .obj(6, descriptor.as_bytes())
    .obj(7, &program)
    .bytes()
}

fn shown(pdf: &[u8]) -> (Outcome, Vec<Arc<Font>>) {
    let doc = open(pdf);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("an interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let mut sink = Shown::default();
    let outcome = interpreter.run(&page, &mut sink).expect("a run");
    (outcome, sink.0)
}

/// T5 (brief S1-109, D4), the half of `ifpdf-content`: a simple font whose program has one of the
/// six filters gs cannot decode (measure `s1109_font`) is loaded as its twin without a program,
/// with one drawn `pdf.gs_repair` note for the two `Tf`. A filter after a known one and another
/// unknown name keep the font embedded, without the note. Catches the predicate applied to a
/// filter that is not the first or not measured, and the note repeated per `Tf`.
#[test]
fn font_program_with_an_undrawn_filter_is_read_as_not_embedded() {
    const NOTE: &str = "font program with filter /XXXDecode: read as not embedded, as gs does";
    let simple = |subtype: &str, base: &str| {
        format!("/Subtype /{subtype} /BaseFont /{base} /Encoding /WinAnsiEncoding")
    };
    let unknown = "BCDEEE+Unknown-Regular";
    let truetype = simple("TrueType", unknown);
    let cases: [(&str, &str, &str, &str, &str, &str, bool); 6] = [
        (
            "tt_unk",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "/XXXDecode",
            true,
        ),
        (
            "tt_chain",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "[/XXXDecode /FlateDecode]",
            true,
        ),
        (
            "t1_helv",
            &simple("Type1", "Helvetica"),
            "Helvetica",
            "FontFile",
            "",
            "/XXXDecode",
            true,
        ),
        (
            "t1c_unk",
            &simple("Type1", unknown),
            unknown,
            "FontFile3",
            "/Subtype /Type1C ",
            "/XXXDecode",
            true,
        ),
        (
            "after a known filter",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "[/FlateDecode /XXXDecode]",
            false,
        ),
        (
            "/YYYDecode",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "/YYYDecode",
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, font, base, key, inner, filter, moved) in cases {
        let (outcome, fonts) = shown(&font_page(font, base, key, inner, Some(filter)));
        let (twin, twin_fonts) = shown(&font_page(font, base, key, inner, None));
        let notes: Vec<_> = outcome
            .repairs
            .iter()
            .filter(|note| note.text.starts_with("font program with filter"))
            .collect();
        let first = fonts.first().expect("a text show");
        let twin_first = twin_fonts.first().expect("a text show");
        let right = if moved {
            notes.len() == 1
                && notes.iter().all(|note| note.text == NOTE)
                && outcome.drawn == [NOTE]
                && outcome.repairs.len() == twin.repairs.len() + 1
                && outcome.warnings == twin.warnings
                && outcome.features == twin.features
                && !first.embedded
                && first.substitute == twin_first.substitute
                && twin_first.substitute.is_some()
        } else {
            notes.is_empty() && first.embedded && first.substitute.is_none()
        };
        if !right {
            wrong.push(format!(
                "{name}: {:?} {:?} embedded {}",
                outcome.repairs, outcome.features, first.embedded
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // A `/Type0` font whose descendant has the same stream stays embedded.
    let type0 = Page::new(
        b"BT /F 24 Tf 10 40 Td <00410042> Tj ET",
        b"<< /Font << /F 5 0 R >> >>",
    )
    .size(200)
    .obj(
        5,
        b"<< /Type /Font /Subtype /Type0 /BaseFont /Unknown /Encoding /Identity-H \
          /DescendantFonts [8 0 R] >>",
    )
    .obj(
        6,
        b"<< /Type /FontDescriptor /FontName /Unknown /Flags 4 /FontFile2 7 0 R >>",
    )
    .obj(
        7,
        &stream(
            b"/Filter /XXXDecode /Length1 380",
            &b"not a font program ".repeat(20),
        ),
    )
    .obj(
        8,
        b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Unknown /FontDescriptor 6 0 R \
          /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>",
    )
    .bytes();
    let (outcome, fonts) = shown(&type0);
    assert!(fonts.first().expect("a text show").embedded);
    assert!(outcome.drawn.is_empty(), "{:?}", outcome.drawn);
}

/// The operators of a page run: the name and the stream of the span, in order.
#[derive(Default)]
struct Operators(Vec<(Vec<u8>, StreamRef)>);

impl Sink for Operators {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.0.push((op.name.to_vec(), op.span.from.stream));
        Flow::Continue
    }
}

/// T7 (brief S1-109 P2, E1, E3): a page with a background fill and a print `Link` without `/AP`,
/// `/BS`, `/Border`, `/C` (`ln_plain` of measure `s1109_link`), run twice. The default
/// interpreter, the one of every consumer that checks, converts or edits, keeps
/// `annotation_synth` and sees no operator of the annotation; with
/// `set_viewer_appearances(true)` the feature is gone and the border is the seven operators
/// whose spans point to the annotation dictionary. Catches the border reaching a consumer that
/// keeps the default, and the switch read wrongly.
#[test]
fn link_border_is_run_only_with_viewer_appearances() {
    let pdf = annot("/Subtype /Link");
    let doc = open(&pdf);
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let link = StreamRef::Object(ObjId::new(5, 0));
    let run = |on: Option<bool>| {
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("an interpreter")
            .value;
        if let Some(on) = on {
            interpreter.set_viewer_appearances(on);
        }
        let mut sink = Operators::default();
        let outcome = interpreter.run(&page, &mut sink).expect("a run");
        let border: Vec<Vec<u8>> = sink
            .0
            .iter()
            .filter(|(_, stream)| *stream == link)
            .map(|(name, _)| name.clone())
            .collect();
        (
            outcome.features.contains(&Feature::AnnotationSynth),
            border,
            sink.0.len(),
        )
    };
    let (synth, border, content) = run(None);
    assert!(synth, "the default keeps annotation_synth");
    assert!(border.is_empty(), "the default runs {border:?}");
    assert_eq!(run(Some(false)), (true, Vec::new(), content));
    let (synth, border, all) = run(Some(true));
    assert!(!synth, "the border is drawn: no annotation_synth");
    let names: Vec<&[u8]> = border.iter().map(Vec::as_slice).collect();
    assert_eq!(names, [&b"q"[..], b"G", b"w", b"d", b"re", b"S", b"Q"]);
    assert_eq!(all, content + 7, "the page content runs the same");
}
