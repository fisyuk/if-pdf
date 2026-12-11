//! T3 of S1-121 (D5): the content kinds gs 10.08 stops on under `-dPDFSTOPONERROR` refuse in a
//! document opened with the stop variant of the gs reading, by the rows of measures `s1121_stop`
//! and `s1121_stop2` (`docs/tasks/S1-121/measurements.md`); the same document opened with the gs
//! reading draws them. No render: the refusal is decided in the interpreter's outcome.
mod common;

use common::*;
use ifpdf_content::{Feature, Interpreter, Options, Outcome, PageWork};
use ifpdf_model::{Bytes, Document, GS_STOP, Limits, Purpose, Repair};

/// The page `/XObject` entries that hold `/N0`, a form painting a square (object 9).
const HOLDS: &[u8] = b"/N0 9 0 R";

/// A page 100 x 100 that runs `content` in the stream kind `kind` (as `place` of
/// `docs/tasks/S1-112/method/s1112_doc.py`), the nested stream with the `/Resources` entry `own`
/// (absent if empty); the page resources hold `xobjects` in `/XObject` and the keys `extra`.
fn place_page(kind: &str, content: &[u8], own: &[u8], xobjects: &[u8], extra: &[u8]) -> Page {
    let cat = |parts: &[&[u8]]| parts.concat();
    let own = if own.is_empty() {
        Vec::new()
    } else {
        cat(&[b" /Resources ", own])
    };
    let (call, kind_x, kind_other): (&[u8], &[u8], &[u8]) = match kind {
        "page" => (content, b"", b""),
        "form" => (b"/X Do", b" /X 5 0 R", b""),
        "pattern" => (
            b"/Pattern cs /P scn 0 0 100 100 re f",
            b"",
            b" /Pattern << /P 5 0 R >>",
        ),
        "glyph" => (
            b"BT /T 1 Tf 0 0 Td (a) Tj ET",
            b"",
            b" /Font << /T 6 0 R >>",
        ),
        "mask" => (
            b"/G gs 0 0 0 1 k 0 0 100 100 re f",
            b"",
            b" /ExtGState << /G 6 0 R >>",
        ),
        _ => unreachable!("{kind}"),
    };
    let resources = cat(&[
        b"<< /XObject << ",
        xobjects,
        kind_x,
        b" >> ",
        extra,
        kind_other,
        b" >>",
    ]);
    let page = Page::new(call, &resources).obj(9, &form(b"0 0 0 1 k 10 10 20 20 re f", None, b""));
    let nested = |dict: &[u8]| stream(&cat(&[dict, &own]), content);
    match kind {
        "page" => page,
        "form" => page.obj(5, &nested(b"/Type /XObject /Subtype /Form /BBox [0 0 100 100]")),
        "pattern" => page.obj(
            5,
            &nested(
                b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 \
                  /YStep 100",
            ),
        ),
        "glyph" => page.obj(5, &stream(b"", &cat(&[b"100 0 d0 ", content]))).obj(
            6,
            &cat(&[
                b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [1 0 0 1 0 0] \
                  /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
                  /FirstChar 97 /LastChar 97 /Widths [100]",
                &own,
                b" >>",
            ]),
        ),
        _ => page
            .obj(
                5,
                &nested(
                    b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
                      /CS /DeviceGray >>",
                ),
            )
            .obj(6, b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >>"),
    }
}

/// [`place_page`] as bytes.
fn place(kind: &str, content: &[u8], own: &[u8], xobjects: &[u8], extra: &[u8]) -> Vec<u8> {
    place_page(kind, content, own, xobjects, extra).bytes()
}

/// The outcome of page 1 with the gs reading, under its stop variant if `stop`.
fn outcome(pdf: &[u8], stop: bool) -> Outcome {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    interpreter
        .run(&page, &mut Recorder::default())
        .expect("a run")
}

/// Whether the page refuses for a `pdf.gs_repair` note that contains `text` and ends with the stop
/// tail (`true`), or draws it as a drawn note with no refusing one (`false`).
fn stops(pdf: &[u8], stop: bool, text: &str) -> Option<bool> {
    class(&outcome(pdf, stop), text)
}

/// [`stops`] on an outcome.
fn class(outcome: &Outcome, text: &str) -> Option<bool> {
    let refused = outcome.features.contains(&Feature::GsRepair);
    let noted = |stopped: bool| {
        outcome.repairs.iter().any(|note| {
            note.code == "pdf.gs_repair"
                && note.text.contains(text)
                && note.text.ends_with(GS_STOP) == stopped
                && outcome.drawn.contains(&note.text) != stopped
        })
    };
    match (refused, noted(true), noted(false)) {
        (true, true, _) => Some(true),
        (false, false, true) => Some(false),
        _ => None,
    }
}

/// A stroked line after a `d` (measure `s1127_levels`).
const STROKE: &[u8] = b" 0 0 0 1 K 6 w 20 50 m 80 50 l S";
/// The note of a hexadecimal string with an invalid character inside an array or a dictionary
/// (brief S1-127, D1).
const HEX_ITEM: &str = "inside an array or a dictionary: no item";

/// T3. Each row: the input, the text of its note, whether gs stops on it (`s1121_stop`,
/// `s1121_stop2`); without the switch every row is drawn. Catches the flag not read from the
/// document, the glyph and mask exception lost or checked on the top frame only, a class wrong at
/// a site (the closer inside and outside a text object), the stop applied without the switch,
/// and the shape of the missing name lost at its three levels: the item (a form's `Do`, null
/// against undefined), the stream's `/Resources` (a pattern cell) and the category (`scn`).
#[test]
fn content_kinds_stop_where_gs_stops() {
    const MISSING: &str = "resource /XObject /N0";
    const PATTERN: &str = "resource /Pattern /Q";
    let do_n0 = b"/N0 Do".as_slice();
    let scn = b"/Pattern cs /Q scn 0 0 50 50 re f".as_slice();
    let rows: Vec<(&str, Vec<u8>, &str, bool)> = vec![
        (
            "page: Do missing",
            place("page", do_n0, b"", b"", b""),
            MISSING,
            true,
        ),
        (
            "glyph: Do missing",
            place("glyph", do_n0, b"<< >>", b"", b""),
            MISSING,
            false,
        ),
        (
            "mask: Do missing",
            place("mask", do_n0, b"<< >>", b"", b""),
            MISSING,
            false,
        ),
        (
            "form: Do missing",
            place("form", do_n0, b"<< >>", b"", b""),
            MISSING,
            true,
        ),
        // `mask_call_miss`: a form called from a mask group; the mask is below the top frame.
        (
            "mask: form: Do missing",
            place_page("mask", b"/F Do", b"<< /XObject << /F 7 0 R >> >>", b"", b"")
                .obj(7, &form(b"/N0 Do", Some(b"<< >>"), b""))
                .bytes(),
            MISSING,
            false,
        ),
        (
            "page: unknown operator",
            place("page", b"0 g Foo 10 10 20 20 re f", b"", b"", b""),
            "unknown operator Foo",
            false,
        ),
        // `s109-rp_hex_only`: `G` from the read-on of a bad hexadecimal string.
        (
            "page: G read on from <GG>",
            place("page", b"BT <GG> Tj ET", b"", b"", b""),
            "too few operands for G",
            false,
        ),
        (
            "page: ] in a text object",
            place("page", b"BT ] ET", b"", b"", b""),
            "closing delimiter ]",
            false,
        ),
        (
            "page: ] outside",
            place("page", b"] 0 g 10 10 20 20 re f", b"", b"", b""),
            "closing delimiter ]",
            true,
        ),
        // `form_item_m`, `form_item_n`, `form_item_m_x`.
        (
            "form: item undefined",
            place(
                "form",
                do_n0,
                b"<< /XObject << /N0 99 0 R >> >>",
                HOLDS,
                b"",
            ),
            MISSING,
            false,
        ),
        (
            "form: item null",
            place("form", do_n0, b"<< /XObject << /N0 null >> >>", HOLDS, b""),
            MISSING,
            true,
        ),
        (
            "form: item undefined, page without",
            place("form", do_n0, b"<< /XObject << /N0 99 0 R >> >>", b"", b""),
            MISSING,
            true,
        ),
        // `patc_res_m`, `patc_res_n_x`.
        (
            "pattern: /Resources undefined",
            place("pattern", do_n0, b"99 0 R", b"", b""),
            MISSING,
            true,
        ),
        (
            "pattern: /Resources null",
            place("pattern", do_n0, b"null", b"", b""),
            MISSING,
            false,
        ),
        // `pat_cat_n`, `pat_cat_m`: the page's own `/Pattern` category (the pattern `/P` of the
        // pattern kind is not used here).
        (
            "page: scn, /Pattern null",
            place("page", scn, b"", b"", b"/Pattern null"),
            PATTERN,
            true,
        ),
        (
            "page: scn, /Pattern undefined",
            place("page", scn, b"", b"", b"/Pattern 99 0 R"),
            PATTERN,
            false,
        ),
        // S1-127, D2 (measures `s1127_stop`, `s1127_levels`, `s1127_gt`): a hexadecimal string
        // with an invalid character inside an array or a dictionary operand, in every stream
        // kind; inside a text object, a glyph and a mask gs keeps exit code 0 and draws the page
        // cut, which the engine refuses too. `d_drop`, `i_d_rest` in a mask, `t_two_closed`,
        // `l_glyph`, `g_dash` in a mask.
        (
            "page: [<4Z> 12] 0 d",
            place("page", &[b"[<4Z> 12] 0 d", STROKE].concat(), b"", b"", b""),
            HEX_ITEM,
            true,
        ),
        (
            "mask: inline image /D [<Z1> 0]",
            place(
                "mask",
                b"BI /W 2 /H 2 /BPC 8 /CS /G /D [<Z1> 0] ID abcd EI",
                b"",
                b"",
                b"",
            ),
            HEX_ITEM,
            true,
        ),
        (
            "page: TJ in a text object",
            place_page(
                "page",
                b"BT /H 12 Tf 10 50 Td [(A) <4Z> <48G5> (B)] TJ ET",
                b"",
                b"",
                b"/Font << /H 7 0 R >>",
            )
            .obj(7, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
            .bytes(),
            HEX_ITEM,
            true,
        ),
        (
            "glyph: [12 <Z6>] 0 d",
            place("glyph", &[b"[12 <Z6>] 0 d", STROKE].concat(), b"", b"", b""),
            HEX_ITEM,
            true,
        ),
        (
            "mask: [<G6>> 3] 0 d",
            place("mask", &[b"[<G6>> 3] 0 d", STROKE].concat(), b"", b"", b""),
            "closed by >> inside an array",
            true,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, text, gs) in &rows {
        let without = stops(pdf, false, text);
        let with = stops(pdf, true, text);
        if without != Some(false) || with != Some(*gs) {
            wrong.push(format!("{name}: without {without:?}, with {with:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T3 of S1-137 (D5, D6; measures `s1137_twin`, `s1137_skip`): a dictionary whose items do not
/// pair refuses under the switch in every stream kind; inside a text object, a Type 3 glyph
/// procedure and a soft mask group gs keeps exit code 0 and draws the page cut, and gs `pdfwrite`
/// exits 0, so the note goes to `Outcome::lenient` too; on the page, in a form and for the inline
/// image it does not. The `>>` note of S1-127 is lenient inside a text object only (`t_gt_dbl`).
/// Without the switch every row is drawn. Catches `Run::stop_repair` as the class (its glyph and
/// mask exception draws there), `Run::drawn_repair` (never refuses), the mark at page level, the
/// mark inside a text object only, the `>>` note left on `Run::stop_repair_everywhere`, the stop
/// without the switch. The appearance of a kept annotation is drawn under the switch (`l_p_annot`,
/// `l_i_annot`: gs `pdfwrite` exits 0), flattened it refuses (diff review P1, item 1): catches
/// the kept check lost.
#[test]
fn unpaired_dictionary_stop_class() {
    const DROPPED: &str = "dictionary whose items do not pair: dropped";
    const IMAGE: &str = "inline image dictionary whose items do not pair";
    const CLOSED: &str = "closed by >> inside an array";
    let bdc = b"/P << /A >> BDC 0 0 0 1 k 10 10 20 20 re f EMC".as_slice();
    let font = |content: &[u8]| {
        place_page("page", content, b"", b"", b"/Font << /H 7 0 R >>")
            .obj(7, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
            .bytes()
    };
    // The input, the text of its note, whether the note is lenient under the switch.
    let rows: Vec<(&str, Vec<u8>, &str, bool)> = vec![
        (
            "page: BDC in a text object",
            place("page", b"BT /P << /A >> BDC EMC ET", b"", b"", b""),
            DROPPED,
            true,
        ),
        (
            "glyph: BDC",
            place("glyph", bdc, b"", b"", b""),
            DROPPED,
            true,
        ),
        (
            "mask: BDC",
            place("mask", bdc, b"", b"", b""),
            DROPPED,
            true,
        ),
        (
            "page: TJ with >> at the > in a text object",
            font(b"BT /H 12 Tf 10 50 Td [(A) <G(B)>> (C)] TJ ET"),
            CLOSED,
            true,
        ),
        (
            "page: BDC",
            place("page", bdc, b"", b"", b""),
            DROPPED,
            false,
        ),
        (
            "form: BDC",
            place("form", bdc, b"", b"", b""),
            DROPPED,
            false,
        ),
        (
            "page: inline image with /X",
            place(
                "page",
                b"BI /W 2 /H 2 /BPC 8 /CS /G /X ID abcd EI",
                b"",
                b"",
                b"",
            ),
            IMAGE,
            false,
        ),
        (
            "page: [<G6>> 3] 0 d",
            place("page", &[b"[<G6>> 3] 0 d", STROKE].concat(), b"", b"", b""),
            CLOSED,
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, text, lenient) in &rows {
        let without = stops(pdf, false, text);
        let with = stops(pdf, true, text);
        let marked = outcome(pdf, true)
            .lenient
            .iter()
            .any(|note| note.contains(text) && note.ends_with(GS_STOP));
        let unmarked = !outcome(pdf, false)
            .lenient
            .iter()
            .any(|note| note.contains(text));
        if without != Some(false) || with != Some(true) || marked != *lenient || !unmarked {
            wrong.push(format!(
                "{name}: without {without:?}, with {with:?}, lenient {marked}, without the \
                 switch {}",
                !unmarked
            ));
        }
    }
    // The annotation alone, as the `pdfwrite` check runs it: kept, then flattened.
    let annotated = Page::new(b"", b"<< >>")
        .page_extra(b"/Annots [8 0 R]")
        .obj(
            8,
            b"<< /Type /Annot /Subtype /Stamp /Rect [10 10 90 90] /F 4 /AP << /N 5 0 R >> >>",
        )
        .obj(5, &form(bdc, None, b""))
        .bytes();
    let doc =
        Document::open_gs_reading_stop(Bytes::from(annotated), &Limits::default(), Repair::off())
            .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    for (kept, expected) in [(true, Some(false)), (false, Some(true))] {
        let list = page
            .annotations_kept(Purpose::Print, &|_| kept)
            .expect("the annotations")
            .value;
        let got = interpreter
            .annotation_inks(
                &page,
                &std::sync::Arc::new(list),
                0,
                kept,
                &mut PageWork::default(),
            )
            .map(|outcome| class(&outcome, DROPPED));
        if !matches!(got, Ok(found) if found == expected) {
            wrong.push(format!("annotation kept {kept}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
