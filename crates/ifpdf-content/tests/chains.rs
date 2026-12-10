//! S1-131 P1, T3: reference chains, loops and single-reference members as the content run reads
//! them: an XObject entry, the page's own `/Resources`, and a chain under a key the content run
//! reads itself (an ExtGState value, a form's `/Matrix`). The cases follow
//! `docs/tasks/S1-131/method/s1131_gen.py`: page 1 `[0 0 100 60]`, page 2 the subject; a chain is
//! 20 -> 21 -> end, a loop 20 -> 21 -> 20, a member is member 10 of the object stream 7. No render:
//! the run's outcome and paints say what is drawn.
mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use common::{Recorder, build, stream};
use ifpdf_content::{Feature, Interpreter, Options, Outcome, PaintKind};
use ifpdf_model::{Bytes, Document, Error, GS_STOP, Limits, Repair};

const BOX: &str = "/MediaBox [0 0 100 60]";
const CONTENT: &str =
    "0 0 0 0.2 k 0 0 2000 2000 re f 0 0 0 1 k 0 0 10 10 re f 0 0 0 0.5 k 30 20 10 10 re f";
const X0: &str = "<< /XObject << /X0 5 0 R >> >>";
const LOOP: [(u32, &str); 2] = [(20, "21 0 R"), (21, "20 0 R")];
const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 2000 2000]";

fn pg(own: &str, res: &str, contents: &str) -> Vec<u8> {
    format!("<< /Type /Page /Parent 2 0 R /Resources {res} /Contents {contents} {own} >>")
        .into_bytes()
}

/// The content 4, the form 5, the stream 6 (`/X0 Do`) and the stream 24 (`/X0 Do` and then the
/// content of 4).
fn base() -> BTreeMap<u32, Vec<u8>> {
    let after = format!("/X0 Do {CONTENT}");
    BTreeMap::from([
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (4, stream(b"", CONTENT.as_bytes())),
        (5, stream(FORM.as_bytes(), CONTENT.as_bytes())),
        (6, stream(b"", b"/X0 Do")),
        (24, stream(b"", after.as_bytes())),
    ])
}

fn with(mut bodies: BTreeMap<u32, Vec<u8>>, more: &[(u32, &str)]) -> BTreeMap<u32, Vec<u8>> {
    for (number, body) in more {
        bodies.insert(*number, body.as_bytes().to_vec());
    }
    bodies
}

/// `two` of `s1125_gen.py`: page 1 is 10, page 2 is 11.
fn two(res: &str, contents: &str, more: &[(u32, &str)]) -> Vec<u8> {
    let mut bodies = base();
    bodies.insert(
        2,
        b"<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 >>".to_vec(),
    );
    bodies.insert(10, pg(BOX, "<< >>", "4 0 R"));
    bodies.insert(11, pg(BOX, res, contents));
    build(&with(bodies, more), b"")
}

/// `two_os` of `s1125_gen.py`: page 1 is 3, page 2 is 12, the member 10 of the object stream 7 is
/// `member`; the cross-reference is a stream.
fn two_os(member: &str, res: &str, contents: &str, more: &[(u32, &str)]) -> Vec<u8> {
    let mut bodies = base();
    bodies.insert(
        2,
        b"<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 >>".to_vec(),
    );
    bodies.insert(3, pg(BOX, "<< >>", "4 0 R"));
    bodies.insert(12, pg(BOX, res, contents));
    let mut bodies = with(bodies, more);
    let header = "10 0 ";
    bodies.insert(
        7,
        format!(
            "<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{header}{member}\nendstream",
            header.len(),
            header.len() + member.len()
        )
        .into_bytes(),
    );
    let xref = bodies.keys().max().copied().unwrap_or(12) as usize + 1;
    // Rows of `/W [1 4 2]`: the type, the offset or the object stream, the generation or index.
    let row = |kind: u8, field: usize, last: u16| {
        let mut row = vec![kind];
        row.extend(u32::try_from(field).expect("small").to_be_bytes());
        row.extend(last.to_be_bytes());
        row
    };
    let mut rows = vec![row(0, 0, 0); xref + 1];
    rows[0] = row(0, 0, 65535);
    rows[10] = row(2, 7, 0);
    let mut out = b"%PDF-1.7\n".to_vec();
    for (number, body) in &bodies {
        rows[*number as usize] = row(1, out.len(), 0);
        out.extend(format!("{number} 0 obj\n").as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let at = out.len();
    rows[xref] = row(1, at, 0);
    let data = rows.concat();
    out.extend(
        format!(
            "{xref} 0 obj\n<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            xref + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend(&data);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Reading {
    Default,
    Gs,
    Stop,
}

/// The run of page 2 and its paints.
fn run(bytes: &[u8], reading: Reading) -> Result<(Outcome, u64), Error> {
    let mut sink = Recorder::default();
    let outcome = run_into(bytes, reading, &mut sink)?;
    Ok((outcome, sink.paints))
}

/// The run of page 2 into `sink`.
fn run_into(bytes: &[u8], reading: Reading, sink: &mut Recorder) -> Result<Outcome, Error> {
    let bytes = Bytes::from(bytes.to_vec());
    let limits = Limits::default();
    let doc = match reading {
        Reading::Default => Document::open(bytes, &limits),
        Reading::Gs => Document::open_gs_reading(bytes, &limits, Repair::off()),
        Reading::Stop => Document::open_gs_reading_stop(bytes, &limits, Repair::off()),
    }?;
    let mut interpreter = Interpreter::new(&doc, Options::default())?.value;
    interpreter.set_gs_reading(reading != Reading::Default);
    let page = doc.page(2).expect("page 2")?;
    interpreter.run(&page, sink)
}

/// The line width and the CTM of every path painted on page 2, and the notes of the run.
fn paths(bytes: &[u8], reading: Reading) -> (Vec<(f64, [f64; 6])>, Vec<String>) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let into = seen.clone();
    let mut sink = Recorder {
        check: Some(Box::new(move |paint| {
            if let PaintKind::Path { .. } = paint.kind {
                into.borrow_mut()
                    .push((paint.state.line.width, paint.state.ctm.exact));
            }
        })),
        ..Recorder::default()
    };
    let outcome = run_into(bytes, reading, &mut sink).expect("a run without a refusal");
    let notes = notes(&outcome).into_iter().map(str::to_owned).collect();
    (seen.take(), notes)
}

fn notes(outcome: &Outcome) -> Vec<&str> {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .map(|warning| warning.text.as_str())
        .collect()
}

/// An XObject entry by a chain runs the form at its end; the page's own `/Resources` by a chain
/// holds it.
#[test]
fn chained_entries_and_resources_draw_the_form() {
    let entry = two(
        "<< /XObject << /X0 20 0 R >> >>",
        "6 0 R",
        &[(20, "21 0 R"), (21, "5 0 R")],
    );
    let (outcome, paints) = run(&entry, Reading::Default).unwrap();
    assert_eq!(paints, 3);
    assert!(outcome.repairs.is_empty(), "{:?}", notes(&outcome));
    let resources = two(
        "20 0 R",
        "6 0 R",
        &[(20, "21 0 R"), (21, "22 0 R"), (22, X0)],
    );
    let (_, paints) = run(&resources, Reading::Gs).unwrap();
    assert_eq!(paints, 3);
}

/// D5 (c): the page's own `/Resources` as a member is read as no resources: `Do` is skipped with
/// the name note, the fills after it run.
#[test]
fn member_resources_skip_the_name_and_run_on() {
    let bytes = two_os("21 0 R", "10 0 R", "24 0 R", &[(21, X0)]);
    let (outcome, paints) = run(&bytes, Reading::Gs).unwrap();
    assert_eq!(paints, 3);
    let notes = notes(&outcome);
    assert!(
        notes
            .iter()
            .any(|text| text.contains("read as no resources")),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|text| text.starts_with("Do: ")),
        "{notes:?}"
    );
    assert!(!outcome.features.contains(&Feature::GsRepair), "{notes:?}");
    // A page-level Pattern name in the same resources (`memo.rs`, `null_of`): the name note, the
    // fills after it run.
    let pattern = String::from_utf8(stream(
        b"",
        format!("/Pattern cs /P0 scn {CONTENT}").as_bytes(),
    ))
    .unwrap();
    let bytes = two_os("21 0 R", "10 0 R", "25 0 R", &[(21, X0), (25, &pattern)]);
    let (outcome, paints) = run(&bytes, Reading::Gs).unwrap();
    assert_eq!(paints, 3);
    let named = crate::notes(&outcome);
    assert!(
        named.iter().any(|text| text.starts_with("scn: ")),
        "{named:?}"
    );
    assert!(!outcome.features.contains(&Feature::GsRepair), "{named:?}");
}

/// D5 (d): a member or a loop as the XObject entry of a page content stream skips `Do`, drawn
/// under the gs reading, refusing under its stop variant and in the default reading; in a form
/// it is not drawn.
#[test]
fn an_unusable_xobject_entry_skips_do_at_page_level_only() {
    let member = two_os("5 0 R", "<< /XObject << /X0 10 0 R >> >>", "24 0 R", &[]);
    let cycle = two("<< /XObject << /X0 20 0 R >> >>", "24 0 R", &LOOP);
    for (bytes, refusal) in [
        (
            &member,
            "compressed object of /ObjStm is a single reference",
        ),
        (&cycle, "loops at object 20 0"),
    ] {
        let (outcome, paints) = run(bytes, Reading::Gs).unwrap();
        assert_eq!(paints, 3);
        assert!(!outcome.features.contains(&Feature::GsRepair));
        assert!(
            outcome
                .drawn
                .iter()
                .any(|text| text.ends_with("Do /X0 is skipped, as gs does")),
            "{:?}",
            outcome.drawn
        );
        let (outcome, _) = run(bytes, Reading::Stop).unwrap();
        assert!(outcome.features.contains(&Feature::GsRepair));
        assert!(
            outcome
                .repairs
                .iter()
                .any(|note| note.text.ends_with(GS_STOP))
        );
        let error = run(bytes, Reading::Default).unwrap_err();
        assert!(error.message.contains(refusal), "{error}");
    }
    let calls = format!("{FORM} /Resources << /XObject << /X0 10 0 R >> >>");
    let form = String::from_utf8(stream(calls.as_bytes(), b"/X0 Do")).unwrap();
    let page = two_os(
        "5 0 R",
        "<< /XObject << /F0 30 0 R >> >>",
        "31 0 R",
        &[
            (30, &form),
            (31, "<< /Length 7 >>\nstream\n/F0 Do\nendstream"),
        ],
    );
    let (outcome, _) = run(&page, Reading::Gs).unwrap();
    assert!(
        outcome.features.contains(&Feature::GsRepair),
        "{:?}",
        notes(&outcome)
    );
}

/// D1 in the content run's own reads (`read::resolve`): an ExtGState `/LW` by a chain of two links
/// is the number at its end, by ISO 32000-2 §7.3.10, with no note, in the default and the gs
/// reading (gs is not measured on this key). Catches `read::resolve` one link.
#[test]
fn a_chained_ext_gstate_value_is_the_value_at_its_end() {
    let content = String::from_utf8(stream(b"", b"/G0 gs 0 0 10 10 re S")).unwrap();
    let bytes = two(
        "<< /ExtGState << /G0 << /LW 20 0 R >> >> >>",
        "30 0 R",
        &[(20, "21 0 R"), (21, "22 0 R"), (22, "7"), (30, &content)],
    );
    for reading in [Reading::Default, Reading::Gs] {
        let (paths, notes) = paths(&bytes, reading);
        let widths = paths.iter().map(|path| path.0).collect::<Vec<_>>();
        assert_eq!(widths, [7.0], "{notes:?}");
        assert!(notes.is_empty(), "{notes:?}");
    }
}

/// D1 in the content run's own reads (`Reads::follow` of the run memory): a form's `/Matrix` by a
/// chain of two links is the array at its end, by ISO 32000-2 §7.3.10: the form is drawn as its
/// twin with that array written in place, with no note, in the default and the gs reading (gs is
/// not measured on this key). Catches the run memory's `Reads::follow` one level.
#[test]
fn a_chained_form_matrix_is_the_matrix_at_its_end() {
    const MATRIX: &str = "[1 0 0 1 30 20]";
    let form = |matrix: &str| {
        let dict = format!("{FORM} /Matrix {matrix}");
        String::from_utf8(stream(dict.as_bytes(), b"0 0 10 10 re f")).unwrap()
    };
    let chained = two(
        X0,
        "6 0 R",
        &[
            (5, &form("20 0 R")),
            (20, "21 0 R"),
            (21, "22 0 R"),
            (22, MATRIX),
        ],
    );
    let direct = two(X0, "6 0 R", &[(5, &form(MATRIX))]);
    for reading in [Reading::Default, Reading::Gs] {
        let (twin, _) = paths(&direct, reading);
        assert_eq!(twin.len(), 1);
        let (paths, notes) = paths(&chained, reading);
        assert_eq!(paths, twin, "{notes:?}");
        assert!(notes.is_empty(), "{notes:?}");
    }
}
