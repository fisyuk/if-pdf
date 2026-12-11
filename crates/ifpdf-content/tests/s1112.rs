//! S1-112 P1: content gs reads on through. The inputs repeat the cases of the measures of
//! `docs/tasks/S1-112/method` (`s1112_hex`, `s1112_hexend`, `s1112_hexrest`, `s1112_hexmodel`,
//! `s1112_delim`, `s1112_levels`, `s1112_open`); the expectation of a row "as its twin" is the
//! gs outcome of those measures: the page is drawn as the content without the broken token.
mod common;

use common::*;
use ifpdf_content::{
    Feature, Flow, Interpreter, Operator, Options, Outcome, Paint, PaintKind, Scope, Sink,
};

const FONT: &[u8] = b"<< /Font << /H 5 0 R >> >>";
const HELV: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const TEXT: &str = "0 0 0 1 k BT /H 20 Tf 20 100 Td ";
const TAIL: &str = " (AB) Tj ET 1 1 0 0 k 110 110 50 50 re f ";

/// What a run did, without the byte offsets: the operators with their operands, the paints with
/// their glyphs, the entries into nested streams. Two contents that differ by a token the run
/// ignores give the same list.
#[derive(Default)]
struct Seen(Vec<String>);

impl Sink for Seen {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.0.push(format!(
            "operator {} {:?} visible {} compat {}",
            String::from_utf8_lossy(op.name),
            op.operands,
            op.visible,
            op.compat
        ));
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let kind = match &paint.kind {
            PaintKind::Path { .. } => "path".to_string(),
            PaintKind::Text { glyphs, .. } => format!(
                "text {:?}",
                glyphs
                    .iter()
                    .map(|glyph| (glyph.code, glyph.matrix.map(|m| m.exact)))
                    .collect::<Vec<_>>()
            ),
            PaintKind::Image(_) => "image".to_string(),
            PaintKind::Shading { .. } => "shading".to_string(),
        };
        self.0
            .push(format!("paint {kind} visible {}", paint.visible));
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let name = match scope {
            Scope::Page { .. } => "page",
            Scope::Form { .. } => "form",
            _ => "other",
        };
        self.0.push(format!("enter {name}"));
        Flow::Continue
    }
}

/// A page 200 × 200 with the font `/H`; several `parts` are the parts of `/Contents`.
fn page(parts: &[&str]) -> Vec<u8> {
    let parts: Vec<&[u8]> = parts.iter().map(|part| part.as_bytes()).collect();
    Page::parts(&parts, FONT).size(200).obj(5, HELV).bytes()
}

/// The page content `content` that draws the form XObject `/F` (object 9) with the content
/// `inner` wherever it says `/F Do`.
fn with_form(content: &str, inner: &str) -> Vec<u8> {
    Page::new(
        content.as_bytes(),
        b"<< /Font << /H 5 0 R >> /XObject << /F 9 0 R >> >>",
    )
    .size(200)
    .obj(5, HELV)
    .obj(9, &form(inner.as_bytes(), Some(FONT), b""))
    .bytes()
}

/// A run of page 1 with the gs reading `gs`.
fn go(pdf: &[u8], gs: bool) -> (Outcome, Vec<String>) {
    let doc = open(pdf);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("the interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("the page");
    let mut sink = Seen::default();
    let outcome = interpreter
        .run(&page, &mut sink)
        .expect("a run without a refusal");
    (outcome, sink.0)
}

/// Whether the outcome has a `pdf.gs_repair` note with `text`, drawn or refusing as `drawn` says.
fn noted(outcome: &Outcome, text: &str, drawn: bool) -> bool {
    outcome.repairs.iter().any(|note| {
        note.code == "pdf.gs_repair"
            && note.text.contains(text)
            && outcome.drawn.contains(&note.text) == drawn
    })
}

/// Whether the page keeps a refusing kind.
fn refusing(outcome: &Outcome) -> bool {
    outcome.features.contains(&Feature::GsRepair)
        || outcome
            .repairs
            .iter()
            .any(|note| !outcome.drawn.contains(&note.text))
}

/// The page has the drawn notes `texts` and no refusing kind.
fn drawn(outcome: &Outcome, texts: &[&str]) -> bool {
    texts.iter().all(|text| noted(outcome, text, true)) && !refusing(outcome)
}

/// The page has the refusing note `text`.
fn refused(outcome: &Outcome, text: &str) -> bool {
    noted(outcome, text, false) && outcome.features.contains(&Feature::GsRepair)
}

/// T4 (brief S1-112, D4): an operand fault of `Tj`, `TJ` and too few operands of `"` are a drawn
/// note (measure `s1112_hexend`, `f_*`: gs draws the page as without the operator), at page level
/// and in a form XObject; `'`, the type fault of `"` and any other operator keep the refusing
/// kind (`f_q_*`, `f_dq_name_first`: gs draws otherwise; `Td`: not measured). Outside a text
/// object the fault is drawn the same way and `'` and the type fault of `"` keep "outside a text
/// object" (the coordinator ruling on step 6; measure `s1112_nobt`, `nb_*`). Catches the list
/// widened, the page-level switch used for it, and the check outside a text object lost.
#[test]
fn operand_faults_of_text_showing_operators_are_drawn() {
    const FEW: &str = "too few operands for";
    const KIND: &str = "invalid operand type for";
    const ITEM: &str = "TJ with an element that is neither a string nor a number: skipped";
    let shown: [(&str, &str); 6] = [
        ("Tj", FEW),
        ("5 Tj", KIND),
        ("TJ", FEW),
        ("5 TJ", KIND),
        ("[/N (A)] TJ", ITEM),
        ("3 5 \"", FEW),
    ];
    let kept: [(&str, &str); 4] = [
        ("'", FEW),
        ("5 '", KIND),
        ("/N 5 (A) \"", KIND),
        ("5 Td", FEW),
    ];
    let mut wrong = Vec::new();
    for (case, text) in shown {
        let (outcome, _) = go(&page(&[&format!("{TEXT}{case}{TAIL}")]), false);
        if !drawn(&outcome, &[text]) {
            wrong.push(format!("{case}: {:?}", outcome.repairs));
        }
    }
    let inner = format!("{TEXT}5 Tj{TAIL}");
    let (outcome, _) = go(&with_form("/F Do ", &inner), false);
    if !drawn(&outcome, &[KIND]) {
        wrong.push(format!("5 Tj in a form: {:?}", outcome.repairs));
    }
    let outside = |case: &str| page(&[&format!("0 0 0 1 k /H 20 Tf {case} BT 20 100 Td{TAIL}")]);
    for (case, text) in [("5 Tj", KIND), ("[/N (A)] TJ", ITEM), ("3 5 \"", FEW)] {
        let (outcome, _) = go(&outside(case), false);
        if !drawn(&outcome, &[text]) {
            wrong.push(format!("{case} outside BT: {:?}", outcome.repairs));
        }
    }
    for case in ["5 '", "/N 5 (A) \""] {
        let (outcome, _) = go(&outside(case), false);
        if !refused(&outcome, "outside a text object: skipped") {
            wrong.push(format!("{case} outside BT: {:?}", outcome.repairs));
        }
    }
    for (case, text) in kept {
        let (outcome, _) = go(&page(&[&format!("{TEXT}{case}{TAIL}")]), false);
        if !refused(&outcome, text) {
            wrong.push(format!("{case}: {:?}", outcome.repairs));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The notes without those that hold one of `texts`: the code and the text, sorted.
fn others(outcome: &Outcome, texts: &[&str]) -> Vec<(&'static str, String)> {
    let mut notes: Vec<_> = outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|note| !texts.iter().any(|text| note.text.contains(text)))
        .map(|note| (note.code, note.text.clone()))
        .collect();
    notes.sort();
    notes
}

/// "As its twin": the run of `shape` does what the run of `twin`, the content without the broken
/// token, does (the operators with their operands, the paints, the features, the other notes),
/// and has the drawn notes `texts` and no refusing kind.
fn as_twin(shape: &[u8], twin: &[u8], gs: bool, texts: &[&str]) -> Result<(), String> {
    let (got, seen) = go(shape, gs);
    let (want, twin_seen) = go(twin, gs);
    if seen != twin_seen {
        return Err(format!("the run differs: {seen:#?} against {twin_seen:#?}"));
    }
    if !drawn(&got, texts) {
        return Err(format!("notes {:?} drawn {:?}", got.repairs, got.drawn));
    }
    if others(&got, texts) != others(&want, texts) || got.features != want.features {
        return Err(format!(
            "other notes or features differ: {:?} {:?} against {:?} {:?}",
            got.warnings, got.features, want.warnings, want.features
        ));
    }
    Ok(())
}

const CLOSER: &str = "without an opening one: ignored, as gs does";
const UNKNOWN_RC: &str = "unknown operator }: skipped";
const UNKNOWN_LC: &str = "unknown operator {: skipped";
const FEW_TJ: &str = "too few operands for Tj";

/// T3 (brief S1-112, D1 and D2). Under the gs reading a closing delimiter outside an operand is
/// ignored and the operands before it stay (measure `s1112_delim`: gs draws the page as without
/// the token), at page level, in a form XObject and inside `BX`…`EX`; `}` inside `BX`…`EX` is
/// skipped with its operands (ISO 32000-2 7.8.2, Table 33) and after a `{` anywhere in the run
/// refuses (`pair_*`, `br_rc*`: gs drops the operands between them); `{` is a drawn note in every
/// stream (`lc_*`). Without the gs reading `)` and `>` are drawn only with no operand before
/// them. Catches the operands dropped, D1 limited to a level or lost in the compatibility
/// branch, the `}` exceptions lost, the flag kept per frame, a repeat of the form skipped.
#[test]
fn closing_delimiters_outside_an_operand_are_ignored() {
    let rect = |token: &str| format!("0 1 1 0 k 20 20 {token} 60 60 re f ");
    let twin = rect("");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    for token in ["]", ">>", "}", ")", ">"] {
        let note = format!("closing delimiter {token} {CLOSER}");
        check(
            token,
            as_twin(&page(&[&rect(token)]), &page(&[&twin]), true, &[&note]),
        );
    }
    check(
        "] in a form",
        as_twin(
            &with_form("/F Do ", &rect("]")),
            &with_form("/F Do ", &twin),
            true,
            &[CLOSER],
        ),
    );
    check(
        "] in BX…EX",
        as_twin(
            &page(&[&format!("BX {} EX", rect("]"))]),
            &page(&[&format!("BX {twin} EX")]),
            true,
            &[CLOSER],
        ),
    );
    // The test by the standard: the operand of `Tj` goes with the `}`.
    let (outcome, _) = go(&page(&[&format!("{TEXT}BX (A) }} Tj EX{TAIL}")]), true);
    let right = has(
        &outcome,
        "pdf.content",
        "unknown operator } in BX…EX skipped",
    ) && drawn(&outcome, &[FEW_TJ])
        && !outcome
            .repairs
            .iter()
            .any(|note| note.text.contains(CLOSER));
    check(
        "} in BX…EX",
        right.then_some(()).ok_or(format!("{:?}", outcome.repairs)),
    );
    // `}` after a `{`: in one stream, across streams, and in a repeat of a form whose first run
    // came before the `{`.
    let inner = rect("}");
    let after: [(&str, Outcome); 3] = [
        ("{ … }", go(&page(&["{ 20 20 60 60 } re f "]), true).0),
        (
            "{ on the page, } in a form",
            go(&with_form("{ /F Do ", &inner), true).0,
        ),
        ("/F Do { /F Do in the census", {
            let pdf = with_form("/F Do { /F Do ", &inner);
            let doc = open(&pdf);
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("the interpreter")
                .value;
            interpreter.set_gs_reading(true);
            let page = doc.page(1).expect("page 1").expect("the page");
            interpreter
                .census(&page, &mut Seen::default())
                .expect("a census without a refusal")
        }),
    ];
    for (name, outcome) in after {
        check(
            name,
            refused(&outcome, UNKNOWN_RC)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    let open_brace = "0 1 1 0 k 20 20 60 60 re { f ";
    for (name, pdf) in [
        ("{ on the page", page(&[open_brace])),
        ("{ in a form", with_form("/F Do ", open_brace)),
    ] {
        let (outcome, _) = go(&pdf, true);
        check(
            name,
            drawn(&outcome, &[UNKNOWN_LC])
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    // Without the gs reading.
    let (outcome, _) = go(&page(&[") 0 1 1 0 k 20 20 60 60 re f "]), false);
    check(
        ") with no operand, the reading off",
        drawn(&outcome, &["unknown operator ): skipped"])
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    for (content, text) in [
        (
            "0 1 1 ) 0 k 20 20 60 60 re f ",
            "unknown operator ): skipped",
        ),
        (
            "0 1 1 > 0 k 20 20 60 60 re f ",
            "unknown operator >: skipped",
        ),
        (rect("]").as_str(), "unknown operator ]: skipped"),
    ] {
        let (outcome, _) = go(&page(&[content]), false);
        check(
            content,
            refused(&outcome, text)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const READ_ON: &str =
    "hexadecimal string with an invalid character: no operand, read on after its bad pair";
const NOT_PARSED: &str = "operand not parsed: invalid character in a hexadecimal string";
const TJ_SKIPPED: &str = "operator Tj skipped: operand not parsed";
const RECT: &str = "20 20 60 60 re f ";

/// T2 (brief S1-112, D3). Under the gs reading a hexadecimal string with an invalid character
/// that is itself an operand is no operand, and the content is read on after its bad pair
/// (measures `s1112_hex`, `s1112_hexrest`, `s1112_hexmodel`: gs draws the page as the twin), at
/// page level, in a form XObject and in a later part of `/Contents`; a shape the measures do not
/// cover keeps the refusing note: a string inside an array, a string cut by a boundary of the
/// parts, a step of the rest that runs past the `>` of the string (an array, an unclosed literal
/// string, an inline image, a comment, a nested bad string). Without the gs reading R3 of S1-109
/// stays, for a string the reading closes and no boundary cuts.
#[test]
fn bad_hexadecimal_string_is_read_on_through() {
    let text = |case: &str| format!("{TEXT}{case}{TAIL}");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    let twins: [(&str, String, String, &[&str]); 8] = [
        (
            "after an operand",
            text("(A) <48G5> Tj"),
            text("(A) Tj"),
            &[READ_ON],
        ),
        ("first", text("<48G5> (A) Tj"), text("(A) Tj"), &[READ_ON]),
        (
            "the only operand",
            text("<48G5> Tj"),
            text("Tj"),
            &[READ_ON, FEW_TJ],
        ),
        (
            "a number in the rest",
            text("(A) <G865> Tj"),
            text("(A) 865 > Tj"),
            &[READ_ON],
        ),
        (
            "white space before the >",
            text("(A) <G865 > Tj"),
            text("(A) 865 > Tj"),
            &[READ_ON],
        ),
        (
            "a literal string in the rest",
            text("<G(B)> Tj"),
            text("(B) > Tj"),
            &[READ_ON],
        ),
        (
            "an operator in the rest",
            format!("<48G5 0 1 1 0 k> {RECT}"),
            format!("0 1 1 0 k > {RECT}"),
            &[READ_ON],
        ),
        (
            "an operator in the rest, the last bytes",
            format!("{RECT}<48G5 0 1 1 0 k>"),
            format!("{RECT}0 1 1 0 k >"),
            &[READ_ON],
        ),
    ];
    for (name, shape, twin, notes) in &twins {
        check(name, as_twin(&page(&[shape]), &page(&[twin]), true, notes));
    }
    let (_, shape, twin, notes) = &twins[0];
    check(
        "in a form",
        as_twin(
            &with_form("/F Do ", shape),
            &with_form("/F Do ", twin),
            true,
            notes,
        ),
    );
    let tail = |case: &str| format!("{case}{TAIL}");
    check(
        "in the second part",
        as_twin(
            &page(&[TEXT, &tail("(A) <48G5> Tj")]),
            &page(&[TEXT, &tail("(A) Tj")]),
            true,
            notes,
        ),
    );
    // Not read on: the refusing note of the string.
    let image = format!("{RECT}<G BI /W 1 /H 1 /BPC 8 /CS /G ID > EI {RECT}");
    let kept: [(&str, Vec<u8>); 9] = [
        // S1-127: the array closes before the `>` of its string.
        ("inside an array", page(&[&text("[(A) <G]> (B)] TJ")])),
        (
            "cut by a boundary",
            page(&[&format!("{TEXT}<48"), &tail("G5> Tj")]),
        ),
        ("an array past >", page(&[&text("<G[(B> Tj)] TJ")])),
        (
            "an unclosed literal string past >",
            page(&[&format!("{TEXT}<G(B> Tj")]),
        ),
        ("an inline image past >", page(&[&image])),
        (
            "a comment past >",
            page(&[&text("(A) <48G5 %> Tj\n(B) Tj")]),
        ),
        (
            "a comment past > before an operator",
            page(&[&text("(A) <48G5 %> Tj\nTj")]),
        ),
        (
            "a comment past > before a delimiter",
            page(&[&text("(A) <48G5 %> Tj\n] Tj")]),
        ),
        (
            "a comment past > at the end of the stream",
            page(&[&format!("{RECT}(A) <48G5 %>")]),
        ),
    ];
    for (name, pdf) in &kept {
        let (outcome, _) = go(pdf, true);
        check(
            name,
            refused(&outcome, NOT_PARSED)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    let (outcome, _) = go(&page(&[&text("<G<G5> Tj")]), true);
    let read_on = outcome
        .repairs
        .iter()
        .filter(|note| note.text.contains(READ_ON))
        .count();
    check(
        "a nested bad string",
        (refused(&outcome, NOT_PARSED) && read_on == 1)
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    // Without the gs reading.
    let (outcome, _) = go(&page(&[&text("<48G5> Tj")]), false);
    check(
        "the reading off, the only operand of Tj",
        drawn(&outcome, &[NOT_PARSED, TJ_SKIPPED])
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    let off: [(&str, Vec<u8>); 3] = [
        ("<G(B)> Tj", page(&[&text("<G(B)> Tj")])),
        ("(A) <48G5> Tj", page(&[&text("(A) <48G5> Tj")])),
        (
            "<48 | G5> Tj",
            page(&[&format!("{TEXT}<48"), &tail("G5> Tj")]),
        ),
    ];
    for (name, pdf) in &off {
        let (outcome, _) = go(pdf, false);
        check(
            &format!("the reading off, {name}"),
            refused(&outcome, NOT_PARSED)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const HEX_ITEM: &str = "hexadecimal string with an invalid character inside an array or a dictionary: \
                        no item, read on after its bad pair, as gs does";
const CLOSED: &str = "operand not parsed: hexadecimal string with an invalid character closed by >> \
                      inside an array";

/// T2 (brief S1-127, D2). Under the gs reading a hexadecimal string with an invalid character
/// inside an array or a dictionary operand is read on by `ifpdf-cos` and the page is drawn as its
/// twin (measures `s1127_inner`, `s1127_levels`: gs draws page 1 as page 2), in a text object, a
/// form XObject and the dictionary of an inline image, the note at the string; `>>` at the `>` of
/// such a string inside the array that is the operand skips the operator (`t_gt_dbl`: gs draws the
/// content without the `TJ`). An operand that a boundary of the `/Contents` parts cuts, and a
/// composite read inside the rest of a string that is itself an operand, keep the refusal; the
/// reading off keeps it everywhere. Catches a page-level gate, the inline image site not switched,
/// its offset not mapped or its buffer without the white space, the cut check off at the run site,
/// the warning mapped before the S1-112 limit of the rest or passed to `Run::note`, and the `>>`
/// failure or its skip note refusing, or the frame not poisoned by it.
#[test]
fn bad_hexadecimal_string_inside_an_array_or_a_dictionary_is_read_on() {
    let text = |case: &str| format!("{TEXT}{case}{TAIL}");
    let tail = |case: &str| format!("{case}{TAIL}");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    let shape = text("[(A) <4Z> <G(B)> (C)] TJ");
    let twin = text("[(A) (B) (C)] TJ");
    check(
        "TJ in a text object",
        as_twin(&page(&[&shape]), &page(&[&twin]), true, &[HEX_ITEM]),
    );
    check(
        "TJ in a form",
        as_twin(
            &with_form("/F Do ", &shape),
            &with_form("/F Do ", &twin),
            true,
            &[HEX_ITEM],
        ),
    );
    let image = |dict: &str| format!("{RECT}BI /W 2 /H 2 /BPC 8 /CS /G {dict}ID abcd EI {RECT}");
    for (name, dict, string) in [
        ("an inline image, /D [<Z1> 0]", "/D [<Z1> 0] ", "<Z1>"),
        ("an inline image, /D <G[1 0]>ID", "/D <G[1 0]>", "<G["),
    ] {
        let content = image(dict);
        let twin = image("/D [1 0] ");
        let mut result = as_twin(&page(&[&content]), &page(&[&twin]), true, &[HEX_ITEM]);
        let (outcome, _) = go(&page(&[&content]), true);
        let offsets: Vec<_> = outcome
            .repairs
            .iter()
            .filter(|note| note.text.contains(HEX_ITEM))
            .map(|note| note.offset)
            .collect();
        if result.is_ok() && offsets != [content.find(string)] {
            result = Err(format!("the note at {offsets:?}"));
        }
        check(name, result);
    }
    check(
        "TJ with >> at the >",
        as_twin(
            &page(&[&text("[(A) <G(B)>> (C)] TJ")]),
            &page(&[&text("")]),
            true,
            &[CLOSED, CLOSER, "operator TJ skipped: operand not parsed"],
        ),
    );
    // Refused: the operand cut by a boundary of the parts.
    let cut: [(&str, Vec<u8>, &str); 2] = [
        (
            "[(A) <4 | Z> (B)] TJ",
            page(&[&format!("{TEXT}[(A) <4"), &tail("Z> (B)] TJ")]),
            NOT_PARSED,
        ),
        (
            "[(A) | <G(B)>> (C)] TJ",
            page(&[&format!("{TEXT}[(A)"), &tail(" <G(B)>> (C)] TJ")]),
            CLOSED,
        ),
    ];
    for (name, pdf, note) in &cut {
        let (outcome, _) = go(pdf, true);
        check(
            name,
            refused(&outcome, note)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    // Refused: an array unclosed at the end of the last part after a read-on (not measured; the
    // diff review of `P1`, item 1), not dropped as class 2.
    let (outcome, _) = go(&page(&[&format!("{RECT}[<4Z> 12")]), true);
    check(
        "RECT [<4Z> 12 at the end",
        refused(&outcome, NOT_PARSED)
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    // Refused: an array read inside the rest of a string that is itself the operand.
    let (outcome, _) = go(&page(&[&text("<G[<4Z>]> TJ")]), true);
    let item = outcome
        .repairs
        .iter()
        .any(|note| note.text.contains(HEX_ITEM));
    check(
        "<G[<4Z>]> TJ",
        (refused(&outcome, NOT_PARSED) && noted(&outcome, READ_ON, true) && !item)
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    // Without the gs reading.
    let off: [(&str, Vec<u8>, &str); 2] = [
        (
            "[(A) <G(B)> (C)] TJ",
            page(&[&text("[(A) <G(B)> (C)] TJ")]),
            NOT_PARSED,
        ),
        (
            "an inline image, /D [<Z1> 0]",
            page(&[&image("/D [<Z1> 0] ")]),
            "inline image dictionary not parsed",
        ),
    ];
    for (name, pdf, note) in &off {
        let (outcome, _) = go(pdf, false);
        check(
            &format!("the reading off, {name}"),
            refused(&outcome, note)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const UNPAIRED: &str = "dictionary whose items do not pair: dropped, as gs does";
const UNPAIRED_ITEM: &str =
    "dictionary whose items do not pair inside an array or a dictionary: no item, as gs does";
const UNPAIRED_IMAGE: &str =
    "inline image dictionary whose items do not pair: not drawn, as gs does";
const NO_BMC: &str = "EMC without BMC (class 2)";

/// T2 (brief S1-137, D1 to D4; measures `s1137_twin`, `s1137_skip`: gs draws page 1 as page 2).
/// Under the gs reading a dictionary whose items do not pair is dropped and the content read on
/// after its `>>`: as an operand it is no operand, `BDC` left with only its tag is skipped, the
/// operators beside it run with the operands they have; inside an array or a dictionary it is no
/// item; an inline image with such a dictionary is not drawn; at the end of the content it gets
/// the drop note, not class 2. `>>` at the `>` of a bad string in a nested array whose items do
/// not pair drops that array. Refused as before: another operator left without operands, `BDC`
/// with an empty stack at the drop, the inline image in a text object, the operand cut by a
/// boundary of the parts, an array held by a dictionary. Catches the frame poisoned by the drop,
/// the `BDC` flag reaching another operator, not reaching `BDC` or set with an empty stack, the
/// whole operand dropped for a nested drop, the inline site not switched or drawn in a text
/// object, the end branch before the drop, the cut check off, D2 not reaching the run.
#[test]
fn unpaired_dictionary_is_dropped() {
    let text = |case: &str| format!("{TEXT}{case}{TAIL}");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    let class2 = |pdf: &[u8], note: &str| {
        let (outcome, _) = go(pdf, true);
        outcome.warnings.iter().any(|warning| warning.text == note)
    };
    let image = |dict: &str| format!("BI /W 2 /H 2 /BPC 8 /CS /G {dict}ID abcd EI ");
    let twins: [(&str, String, String, &[&str]); 7] = [
        (
            "/P << /A >> BDC",
            format!("/P << /A >> BDC {RECT}EMC"),
            format!("{RECT}EMC"),
            &[UNPAIRED, "too few operands for BDC"],
        ),
        (
            "<< /A >> re",
            "<< /A >> 0 0 10 10 re f".into(),
            "0 0 10 10 re f".into(),
            &[UNPAIRED],
        ),
        (
            "<< /A >> beside re",
            "0 0 10 10 << /A >> re f".into(),
            "0 0 10 10 re f".into(),
            &[UNPAIRED],
        ),
        (
            "/P << /A [<< /B >>] >> BDC",
            format!("/P << /A [<< /B >>] >> BDC {RECT}EMC"),
            format!("/P << /A [] >> BDC {RECT}EMC"),
            &[UNPAIRED_ITEM],
        ),
        (
            "TJ in a text object",
            text("[(A) << /B >> (C)] TJ"),
            text("[(A) (C)] TJ"),
            &[UNPAIRED_ITEM],
        ),
        (
            "an inline image with /X",
            format!("{}{RECT}", image("/X ")),
            RECT.into(),
            &[UNPAIRED_IMAGE],
        ),
        (
            "[12 [<G6>> 3]] 0 d",
            "[12 [<G6>> 3]] 0 d 10 10 m 100 100 l S".into(),
            "[12 3] 0 d 10 10 m 100 100 l S".into(),
            &[HEX_ITEM, CLOSER],
        ),
    ];
    for (name, shape, twin, texts) in &twins {
        check(name, as_twin(&page(&[shape]), &page(&[twin]), true, texts));
    }
    let (bdc, nested) = (&twins[0].1, &twins[3].1);
    check(
        "/P << /A >> BDC: EMC without BMC",
        class2(&page(&[bdc]), NO_BMC)
            .then_some(())
            .ok_or_else(|| "no class 2 note".to_owned()),
    );
    check(
        "/P << /A [<< /B >>] >> BDC: no EMC without BMC",
        (!class2(&page(&[nested]), NO_BMC))
            .then_some(())
            .ok_or_else(|| "a class 2 note".to_owned()),
    );
    let end = format!("{RECT}<< /A >>");
    let mut result = as_twin(&page(&[&end]), &page(&[RECT]), true, &[UNPAIRED]);
    if result.is_ok() && class2(&page(&[&end]), "(class 2)") {
        result = Err("a class 2 note".to_owned());
    }
    check("<< /A >> at the end", result);
    // Refused as before.
    let refusals: [(&str, Vec<u8>, &str); 6] = [
        (
            "0 0 << /A >> 10 re f",
            page(&["0 0 << /A >> 10 re f"]),
            "too few operands for re",
        ),
        (
            "<< /A >> /P BDC",
            page(&[&format!("<< /A >> /P BDC {RECT}EMC")]),
            "too few operands for BDC",
        ),
        (
            "an inline image with /X in a text object",
            page(&[&format!("BT {}ET {RECT}", image("/X "))]),
            "inline image dictionary not parsed",
        ),
        (
            // A `>>` inside the region closes the dictionary before its end (diff review P1,
            // item 3): not measured, refused.
            "an inline image with /X >> inside its dictionary",
            page(&[&format!("{}{RECT}", image("/X >> /Y 1 "))]),
            "inline image dictionary not parsed",
        ),
        (
            "/P << /A | >> BDC",
            page(&["/P << /A", &format!(" >> BDC {RECT}EMC")]),
            "operand not parsed: dictionary whose items do not pair",
        ),
        (
            "/P << /A [<G1>> 2] >> BDC",
            page(&[&format!("/P << /A [<G1>> 2] >> BDC {RECT}EMC")]),
            NOT_PARSED,
        ),
    ];
    for (name, pdf, note) in &refusals {
        let (outcome, _) = go(pdf, true);
        check(
            name,
            refused(&outcome, note)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
