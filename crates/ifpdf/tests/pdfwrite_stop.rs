//! T1 of S1-130: `pdfwrite` with `-dPDFSTOPONERROR` before the input stops where gs `pdfwrite`
//! stops (measures `s1130_pw`, `s1130_pw2`), with no output file; elsewhere it writes the file.
//! Each row half is one input and one command line; `9 0 R` refers to an object the file does not
//! define.

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{dir, raw_pdf, stream};
use ifpdf::GsEnv;
use ifpdf_model::GS_STOP;

const STOP: &str = "-dPDFSTOPONERROR";
const FLAT: &str = "-dPreserveAnnots=false";
const HIDE: &str = "-dShowAnnots=false";

/// The outcome of a run: the exit code, stderr and whether the output file exists.
struct Ran {
    code: i32,
    err: String,
    file: bool,
}

/// `gs -q -sDEVICE=pdfwrite -o <out> <keys> <input>` in process.
fn pdfwrite(d: &Path, name: &str, bytes: &[u8], keys: &[&str]) -> Ran {
    let input = d.join(format!("{name}.pdf"));
    std::fs::write(&input, bytes).expect("input");
    let out = d.join(format!("{name}-{}.out.pdf", keys.join("_")));
    let _ = std::fs::remove_file(&out);
    let mut args: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into(), "-o".into()];
    args.push(out.clone().into());
    args.extend(keys.iter().map(OsString::from));
    args.push(input.into());
    let (mut stdout, mut err) = (Vec::new(), Vec::new());
    let code = ifpdf::run(
        &args,
        &GsEnv::default(),
        &mut &b""[..],
        &mut stdout,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
        file: out.exists(),
    }
}

/// The exit code with `keys`, and with code 1 no file, with code 0 a file.
fn code(d: &Path, name: &str, bytes: &[u8], keys: &[&str]) -> i32 {
    let ran = pdfwrite(d, name, bytes, keys);
    assert_eq!(ran.file, ran.code == 0, "{name} {keys:?}: {}", ran.err);
    ran.code
}

/// One page 200 × 200 pt: the rest of the page dictionary, its content and objects from 5 on.
fn one(page: &str, content: &str, objects: &[&str]) -> Vec<u8> {
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R {page} >>"),
        stream("", content),
    ];
    objs.extend(objects.iter().map(|o| (*o).to_owned()));
    raw_pdf(&objs)
}

/// A form XObject 100 × 100 with the rest of its dictionary and its content.
fn form(extra: &str, content: &str) -> String {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {extra}"),
        content,
    )
}

/// An annotation dictionary of `subtype` with the other keys.
fn annot(subtype: &str, keys: &str) -> String {
    format!("<< /Type /Annot /Subtype /{subtype} /Rect [20 20 120 120] {keys} >>")
}

/// A page with the annotation object 5 and its appearance object 6, `form` (S1-121 D5 kinds in
/// it stop on a raster device).
fn annotated(annotation: &str, appearance: &str) -> Vec<u8> {
    one(
        "/Resources << >> /Annots [5 0 R]",
        "0 g",
        &[annotation, appearance],
    )
}

const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const BLUE: &str = "1 1 0 0 k 110 110 50 50 re f";

/// Rows 1 to 10 of T1, rows 10b and 10c of the diff review P1, row 10d of the catch-up with
/// S1-127.
#[test]
fn stops_where_gs_pdfwrite_stops() {
    let d = dir("s1130-t1");
    let mut wrong = Vec::new();
    let mut row = |name: &str, bytes: &[u8], keys: &[&str], expected: i32| {
        let got = code(&d, name, bytes, keys);
        if got != expected {
            wrong.push(format!("{name} {keys:?}: {got}, expected {expected}"));
        }
    };

    // 1. A `Do` without its resource (S1-61 G17): the check runs only with the switch.
    let noxobj = one("/Resources << >>", "/X1 Do", &[]);
    let ran = pdfwrite(&d, "r1", &noxobj, &[STOP]);
    assert!(
        ran.code == 1
            && !ran.file
            && ran
                .err
                .lines()
                .any(|line| line.contains("Error: pdf.malformed:") && line.ends_with(GS_STOP)),
        "row 1: {}",
        ran.err
    );
    row("r1", &noxobj, &[], 0);

    // 2. A content kind in the appearance: kept, it does not stop; flattened, it does.
    let stamp = annotated(
        &annot("Stamp", "/F 4 /AP << /N 6 0 R >>"),
        &form("/Resources << >>", "0.5 0.5 rg"),
    );
    row("r2", &stamp, &[STOP], 0);
    row("r2", &stamp, &[FLAT, STOP], 1);

    // 3. An undefined `/Annots` item stops, but where the annotations are removed.
    let item = one("/Resources << >> /Annots [9 0 R]", "0 g", &[]);
    row("r3", &item, &[STOP], 1);
    row("r3", &item, &[HIDE, STOP], 0);

    // 4. The kept reads: an undefined `/F` stops only kept; a null `/AS` of a kept one does not.
    let flags = annotated(
        &annot("Stamp", "/F 9 0 R /AP << /N 6 0 R >>"),
        &form("", "0 g"),
    );
    row("r4_f", &flags, &[STOP], 1);
    row("r4_f", &flags, &[FLAT, STOP], 0);
    let state = annotated(
        &annot("Stamp", "/F 4 /AP << /N << /On 6 0 R >> >> /AS null"),
        &form("", "0 g"),
    );
    row("r4_as", &state, &[STOP], 0);

    // 5. A kept appearance stops on a name whose category its resources hold null only.
    let category = |value: &str| {
        annotated(
            &annot("Stamp", "/F 4 /AP << /N 6 0 R >>"),
            &form(&format!("/Resources << /XObject {value} >>"), "/N0 Do"),
        )
    };
    row("r5_n", &category("null"), &[STOP], 1);
    row("r5_m", &category("9 0 R"), &[STOP], 0);

    // 6. A page not written is not read.
    let two = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Contents 4 0 R >>"
            .to_owned(),
        stream("", "0.5 0.5 rg"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Contents 6 0 R >>"
            .to_owned(),
        stream("", "0 g"),
    ]);
    row("r6", &two, &["-dFirstPage=2", STOP], 0);

    // 7. Table row 2: of the glued tokens only the measured six never stop.
    let font = "/Resources << /Font << /H 5 0 R >> >>";
    let etq = format!("q 0 0 0 1 k BT /H 20 Tf 20 100 Td (A) Tj ETQ {BLUE}");
    row("r7_etq", &one(font, &etq, &[HELVETICA]), &[STOP], 0);
    let res = format!("0 1 1 0 K 4 w 20 20 60 60 reS {BLUE}");
    row("r7_res", &one("/Resources << >>", &res, &[]), &[STOP], 1);

    // 8. Table row 4: operands a `}` in `BX`…`EX` dropped never stop; other faults of `re` do.
    let bx = format!("BX 0 1 1 0 k 20 20 }} 60 60 re f {BLUE} EX");
    row("r8_bx", &one("/Resources << >>", &bx, &[]), &[STOP], 0);
    let lc = format!("0 1 1 0 k 20 20 {{ 60 60 re f {BLUE}");
    row("r8_lc", &one("/Resources << >>", &lc, &[]), &[STOP], 1);

    // 9. Table row 9: an absent `/AP /N` never stops, an undefined one does.
    let normal = |ap: &str| {
        annotated(
            &annot("Square", &format!("/F 4 /AP {ap}")),
            &form("", "0 g"),
        )
    };
    row("r9_a", &normal("<< >>"), &[STOP], 0);
    row("r9_m", &normal("<< /N 9 0 R >>"), &[STOP], 1);

    // 10. Every other never-stops kind of the table on one input: the operand faults of `'`, a
    // hexadecimal string with an invalid character, an operator inside a text object, a form
    // `/OC` null, a `}` after a `{`, a kept `/N` state dictionary without `/AS`; on page 2 a widget
    // with no field.
    let content = format!(
        "0 0 0 1 k BT /H 20 Tf 14 TL 20 100 Td ' 5 ' [(A) <4Z> (B)] TJ (A) <48G (B) 5> Tj ET \
         /F0 Do {{ 0 1 1 0 k 20 20 60 60 re f }} {BLUE}"
    );
    let all = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 10 0 R] /Count 2 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
         /Resources << /Font << /H 5 0 R >> /XObject << /F0 7 0 R >> >> /Annots [8 0 R] >>"
            .to_owned(),
        stream("", &content),
        HELVETICA.to_owned(),
        form("", "0 g"),
        form("/OC null", "0 g"),
        annot("Square", "/F 4 /AP << /N << /On 6 0 R >> >>"),
        annot("Widget", "/F 4 /AP << /N 6 0 R >>"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 11 0 R \
         /Resources << >> /Annots [9 0 R] >>"
            .to_owned(),
        stream("", "0 g"),
    ]);
    row("r10", &all, &[STOP], 0);

    // 10b. A widget with no field never stops, and the annotation after it is still checked.
    let beside = one(
        "/Resources << >> /Annots [5 0 R 6 0 R]",
        "0 g",
        &[
            &annot("Widget", "/F 4 /AP << /N 7 0 R >>"),
            &annot("Square", "/F 4 /AP << /N 9 0 R >>"),
            &form("", "0 g"),
        ],
    );
    row("r10b", &beside, &[STOP], 1);

    // 10c. Under `-dPrinted=false` a flattened annotation without `Print` is checked as shown.
    let screen = annotated(
        &annot("Stamp", "/F 0 /AP << /N 6 0 R >>"),
        &form("/Resources << >>", "0.5 0.5 rg"),
    );
    row("r10c", &screen, &["-dPrinted=false", FLAT, STOP], 1);

    // 10d. The catch-up with S1-127 (the coordinator's ruling): a hexadecimal string with an
    // invalid character inside an array operand never stops in a text object (`h112-tj_in`, gs
    // `pdfwrite` 0, `s1130_pw`) and stops outside one (`s1127_inner` `d_drop`, gs 1, `s1127_stop`).
    let font = "/Resources << /Font << /H 5 0 R >> >>";
    let tj_in = "0 0 0 1 k BT /H 20 Tf 20 100 Td [(A) <4Z> (B)] TJ ET";
    row("r10d_text", &one(font, tj_in, &[HELVETICA]), &[STOP], 0);
    let dash = "0 0 0 1 K 6 w [<4Z> 12] 0 d 20 60 m 180 60 l S";
    row("r10d_dash", &one("/Resources << >>", dash, &[]), &[STOP], 1);

    assert!(wrong.is_empty(), "{wrong:#?}");
}
