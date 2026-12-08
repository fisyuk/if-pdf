//! S1-72 P2: the colour of annotation entries, fields and the form (`annotation_colors`), the
//! refusal `/NeedAppearances true` by widgets, the seam with the S1-57 annotation step (brief P2,
//! T1–T8).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::edit::annots::{self, Annotations, GsKeys, Purpose, Types};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, Limits as OpenLimits, Name, ObjId, Object,
    SaveOptions,
};
use ifpdf_transform::{ColorTarget, Error, Limits, Model, Plan, Report, Sources, code, run};

const MODELS: [Model; 3] = [Model::Cmyk, Model::Gray, Model::Rgb];

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";

fn target(model: Model, annotation_colors: bool) -> ColorTarget {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
    let p = match model {
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
        Model::Cmyk => profile(ISO),
    };
    let mut target = ColorTarget::new(p, sources);
    target.model = model;
    // `false` — the default of `ColorTarget::new` (rollback 10: `new` sets `true` — T7 red).
    if annotation_colors {
        target.annotation_colors = true;
    }
    target
}

fn plan(model: Model, annotation_colors: bool) -> Plan {
    let mut plan = Plan::default();
    plan.colors = Some(target(model, annotation_colors));
    plan
}

/// An array of `n` numbers is converted by the model (rows of R2 'without `/Default*`').
fn translated(model: Model, n: usize) -> bool {
    match model {
        Model::Cmyk => n == 3,
        Model::Gray => n == 3 || n == 4,
        Model::Rgb => n == 4,
    }
}

fn stream(dict: &str, data: &[u8]) -> String {
    format!(
        "<< /Length {} {dict} >>\nstream\n{}\nendstream",
        data.len(),
        String::from_utf8_lossy(data)
    )
}

/// 1 — catalog (`catalog` — extra keys), 2 — pages, 3 — page (`page` — extra
/// keys), 4 — content, then `rest` from number 5.
fn pdf(catalog: &str, page: &str, content: &str, rest: &[String]) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream("", content.as_bytes()).into_bytes(),
    ];
    objects.extend(rest.iter().map(|o| o.clone().into_bytes()));
    ifpdf_cos::testing::document(&objects)
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn go(bytes: &[u8], plan: &Plan) -> (Document, Result<Report, Error>) {
    go_with(bytes, plan, &Limits::default())
}

fn go_with(bytes: &[u8], plan: &Plan, limits: &Limits) -> (Document, Result<Report, Error>) {
    let mut doc = open(bytes);
    let result = run(&mut doc, plan, limits);
    (doc, result)
}

fn id(num: u32) -> ObjId {
    ObjId { num, r#gen: 0 }
}

fn obj(doc: &Document, num: u32) -> Object {
    match &doc.get(id(num)).expect("get").expect("object").body {
        Body::Object(object) => object.clone(),
        Body::Stream(stream) => Object::Dict(stream.dict.clone()),
    }
}

fn dict(doc: &Document, num: u32) -> Dict {
    obj(doc, num).as_dict().cloned().expect("dict")
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// The number lexeme as in the file.
fn lexeme(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => String::from_utf8_lossy(r.lexeme()).into_owned(),
        other => format!("{other:?}"),
    }
}

/// The colour operators of page 1 after `run`: operands and name.
fn color_ops(doc: &Document) -> Vec<(Vec<Object>, String)> {
    let page = doc.page(1).expect("page").expect("page");
    operators(doc, OpTarget::Page(&page))
        .expect("operators")
        .into_iter()
        .filter(|r| matches!(&r.name[..], b"g" | b"G" | b"rg" | b"RG" | b"k" | b"K"))
        .map(|r| (r.operands, String::from_utf8_lossy(&r.name).into_owned()))
        .collect()
}

/// A `/DA` operator entry: the operand lexemes and the name separated by a blank.
fn op_text(op: &(Vec<Object>, String)) -> String {
    let mut parts: Vec<String> = op.0.iter().map(lexeme).collect();
    parts.push(op.1.clone());
    parts.join(" ")
}

fn square(extra: &str) -> String {
    format!("<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] {extra} >>")
}

fn refused(result: Result<Report, Error>, kind: &str, place: &str) -> Error {
    let error = result.expect_err("refusal");
    assert_eq!(error.code, code::NOT_READY, "{error:?}");
    assert!(error.message.contains(kind), "{error:?}");
    assert!(error.places.iter().any(|p| p.contains(place)), "{error:?}");
    error
}

/// T1. Arrays of length 0–5: one route with a stream operator (the `/C` lexemes equal the operands
/// of the converted operator, 0 and 1 are integers), other lengths do not change, `malformed`.
#[test]
fn t1_arrays_one_road() {
    let cases: [(&str, &str, usize); 5] = [
        ("0.2 0.4 0.6", "rg", 3),
        ("1 1 1", "rg", 3),
        ("0.1 0.2 0.3 0.4", "k", 4),
        ("0 0 0 0", "k", 4),
        ("0.5", "g", 1),
    ];
    for model in MODELS {
        for (values, op, n) in cases {
            let input = pdf(
                "",
                "/Annots [5 0 R]",
                &format!("{values} {op} 0 0 1 1 re f"),
                &[square(&format!("/C [{values}]"))],
            );
            let (doc, report) = go(&input, &plan(model, true));
            let report = report.expect("run");
            let ops = color_ops(&doc);
            let c = dict(&doc, 5).get(b"C").cloned().expect("C");
            let Object::Array(items) = &c else {
                panic!("{c:?}")
            };
            assert_eq!(items, &ops[0].0, "{model:?} {values}");
            let written = translated(model, n);
            assert_eq!(report.annotation_entries.written_c, usize::from(written));
            assert_eq!(changed(&doc).contains(&5), written, "{model:?} {values}");
            if written {
                assert_eq!(
                    items.len(),
                    match model {
                        Model::Cmyk => 4,
                        Model::Gray => 1,
                        Model::Rgb => 3,
                    }
                );
            }
        }
        let input = pdf(
            "",
            "/Annots [5 0 R 6 0 R]",
            "0 g",
            &[
                square("/C [] /IC [0.5 0.5]"),
                square("/C [0.1 0.2 0.3 0.4 0.5] /IC [/X 0 0]"),
            ],
        );
        let (doc, report) = go(&input, &plan(model, true));
        let report = report.expect("run");
        assert!(changed(&doc).is_empty(), "{model:?} {:?}", changed(&doc));
        assert_eq!(report.annotation_entries.malformed, 3, "{report}");
    }
}

fn str_of(object: Option<&Object>) -> Vec<u8> {
    match object {
        Some(Object::Str(bytes)) => bytes.clone(),
        other => panic!("{other:?}"),
    }
}

fn free_text(da: &str) -> String {
    format!("<< /Type /Annot /Subtype /FreeText /Rect [0 0 5 5] /DA {da} >>")
}

/// T2. `/DA`: an edit of the places of converted operators only (a name with `#20`, a string with
/// `\(`, CR between operators), hexadecimal, with nothing to convert, by reference, `malformed`.
#[test]
fn t2_default_appearance() {
    let content = "0.2 0.4 0.6 rg 0 0 1 1 re f 0 0 0 1 k 0 0 1 1 re f";
    for model in MODELS {
        let input = pdf(
            "",
            "/Annots [5 0 R 6 0 R]",
            content,
            &[
                free_text(r"(/F#20a 12 Tf \(\\\(x\) Tj\r0.2 0.4 0.6 rg\r0 0 0 1 k)"),
                free_text(&format!(
                    "<{}>",
                    b"/Helv 0 Tf 0.2 0.4 0.6 rg"
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<String>()
                )),
            ],
        );
        let (doc, report) = go(&input, &plan(model, true));
        let report = report.expect("run");
        let ops = color_ops(&doc);
        let mut want = br"/F#20a 12 Tf (\(x) Tj".to_vec();
        want.push(b'\r');
        want.extend_from_slice(op_text(&ops[0]).as_bytes());
        want.push(b'\r');
        want.extend_from_slice(op_text(&ops[1]).as_bytes());
        assert_eq!(
            String::from_utf8_lossy(&str_of(dict(&doc, 5).get(b"DA"))),
            String::from_utf8_lossy(&want),
            "{model:?}"
        );
        let hex = format!("/Helv 0 Tf {}", op_text(&ops[0]));
        assert_eq!(
            str_of(dict(&doc, 6).get(b"DA")),
            hex.as_bytes(),
            "{model:?}"
        );
        let rgb = usize::from(translated(model, 3));
        let any = usize::from(translated(model, 3) || translated(model, 4));
        assert_eq!(report.annotation_entries.written_da, any + rgb, "{report}");
    }
    // With nothing to convert — the object is the old one; by reference — a direct value, the
    // object is the old one.
    let input = pdf(
        "",
        "/Annots [5 0 R 6 0 R]",
        "0.2 0.4 0.6 rg 0 0 1 1 re f",
        &[
            free_text("(/Helv 0 Tf 0 g)"),
            free_text("7 0 R"),
            "(/Helv 0 Tf 0.2 0.4 0.6 rg)".to_string(),
        ],
    );
    let (doc, report) = go(&input, &plan(Model::Cmyk, true));
    report.expect("run");
    assert!(!changed(&doc).contains(&5));
    assert!(!changed(&doc).contains(&7));
    let ops = color_ops(&doc);
    assert_eq!(
        str_of(dict(&doc, 6).get(b"DA")),
        format!("/Helv 0 Tf {}", op_text(&ops[0])).as_bytes()
    );
    assert_eq!(
        obj(&doc, 7),
        Object::Str(b"/Helv 0 Tf 0.2 0.4 0.6 rg".to_vec())
    );
    // Wrong operands — not converted, `malformed`.
    let input = pdf(
        "",
        "/Annots [5 0 R]",
        "0 g",
        &[free_text("(/Helv 0 Tf 1 0 rg /X g)")],
    );
    let (doc, report) = go(&input, &plan(Model::Gray, true));
    let report = report.expect("run");
    assert!(changed(&doc).is_empty());
    assert_eq!(report.annotation_entries.malformed, 2, "{report}");
}

fn widget(extra: &str) -> String {
    format!("<< /Type /Annot /Subtype /Widget /Rect [0 0 5 5] {extra} >>")
}

/// T3. The field tree: an ancestor's `/DA`, a widget only in `/Kids`, cycles, depth.
#[test]
fn t3_field_tree() {
    for page in ["", "/Annots [6 0 R]"] {
        let input = pdf(
            "/AcroForm 7 0 R",
            page,
            "0 g",
            &[
                "<< /FT /Tx /T (a) /DA (/Helv 0 Tf 0.2 0.4 0.6 rg) /Kids [6 0 R] >>".to_string(),
                widget("/Parent 5 0 R /MK << /BG [0.2 0.4 0.6] /BC [0.5] >> /C [0.2 0.4 0.6]"),
                "<< /Fields [5 0 R] >>".to_string(),
            ],
        );
        let (doc, report) = go(&input, &plan(Model::Cmyk, true));
        let a = report.expect("run").annotation_entries;
        assert_eq!(
            (a.written_da, a.written_mk, a.written_c),
            (1, 1, 1),
            "{page} {a:?}"
        );
        assert_eq!(changed(&doc), BTreeSet::from([5, 6]), "{page}");
        let mk = dict(&doc, 6).get(b"MK").cloned().expect("MK");
        let bg = mk.as_dict().and_then(|d| d.get(b"BG")).cloned();
        assert!(matches!(bg, Some(Object::Array(items)) if items.len() == 4));
    }
    // A `/Kids` cycle and a `/Parent` cycle — the result without a hang.
    let input = pdf(
        "/AcroForm << /Fields [5 0 R] /NeedAppearances true >>",
        "/Annots [6 0 R]",
        "0 g",
        &[
            "<< /FT /Tx /T (a) /Parent 6 0 R /DA (/Helv 0 Tf 0.2 0.4 0.6 rg) /Kids [6 0 R] >>"
                .to_string(),
            widget("/Parent 5 0 R /Kids [5 0 R]"),
        ],
    );
    let (_, report) = go(&input, &plan(Model::Cmyk, true));
    assert_eq!(report.expect("run").annotation_entries.written_da, 1);
    // Depth beyond `depth` — `pdf.limit`.
    let mut rest: Vec<String> = (5..11)
        .map(|n| format!("<< /T (f{n}) /Kids [{} 0 R] >>", n + 1))
        .collect();
    rest.push(widget("/FT /Tx"));
    let input = pdf("/AcroForm << /Fields [5 0 R] >>", "", "0 g", &rest);
    let mut limits = Limits::default();
    limits.depth = 3;
    let (doc, report) = go_with(&input, &plan(Model::Cmyk, true), &limits);
    assert_eq!(report.expect_err("limit").code, code::LIMIT);
    assert!(changed(&doc).is_empty());
}

/// A form with widget 5 on the page: `form` — extra keys of `/AcroForm`, `extra` — of the widget.
fn form_doc(form: &str, extra: &str, rest: &[String]) -> Vec<u8> {
    let mut objects = vec![widget(&format!("/FT /Tx /T (a) {extra}"))];
    objects.extend(rest.iter().cloned());
    pdf(
        &format!("/AcroForm << /Fields [5 0 R] {form} >>"),
        "/Annots [5 0 R]",
        "0 g",
        &objects,
    )
}

/// T4. Refusals at `true` (`/Default*` from `/DR`, `cs` in `/DA`) and what is left: Redact
/// `/IC`, `/Opt`, `/MK /CA`, `/DS`, `/RC`.
#[test]
fn t4_refusals_and_left() {
    let rg = "/DA (/Helv 0 Tf 0.2 0.4 0.6 rg)";
    let dr = |name: &str| format!("/DR << /ColorSpace << /{name} /DeviceRGB >> >>");
    for (model, name, extra, place) in [
        (Model::Rgb, "DefaultRGB", rg, "obj 5 0 /DA"),
        (
            Model::Gray,
            "DefaultGray",
            "/DA (/Helv 0 Tf 0 g)",
            "obj 5 0 /DA",
        ),
        (Model::Gray, "DefaultGray", rg, "obj 5 0 /DA"),
        (
            Model::Cmyk,
            "DefaultRGB",
            "/MK << /BG [0.2 0.4 0.6] >>",
            "/MK /BG",
        ),
    ] {
        let input = form_doc(&dr(name), extra, &[]);
        let (doc, report) = go(&input, &plan(model, true));
        refused(report, "/Default*", place);
        assert_eq!(saved(&doc), saved(&open(&input)), "{model:?} {name}");
        // Without `/Default*` — a conversion or the old one, no refusal.
        let (_, report) = go(&form_doc("", extra, &[]), &plan(model, true));
        report.expect("no refusal");
    }
    let input = form_doc("", "/DA (/Helv 0 Tf /DeviceRGB cs 1 0 0 sc)", &[]);
    let (doc, report) = go(&input, &plan(Model::Cmyk, true));
    refused(report, "/DA operator cs", "obj 5 0 /DA");
    assert!(changed(&doc).is_empty());
    for model in MODELS {
        let input = pdf(
            "",
            "/Annots [5 0 R]",
            "0 g",
            &["<< /Type /Annot /Subtype /Redact /Rect [0 0 5 5] /IC [0.2 0.4 0.6] >>".to_string()],
        );
        let (doc, report) = go(&input, &plan(model, true));
        let report = report.expect("run");
        assert!(changed(&doc).is_empty(), "{model:?}");
        let warned = report.warnings.iter().find(|w| w.code == code::REDACT_IC);
        if model == Model::Rgb {
            assert!(warned.is_none(), "{report}");
            assert_eq!(report.annotation_entries.redact_ic, 0);
        } else {
            let warned = warned.expect("redact_ic");
            assert_eq!(warned.places, vec!["obj 5 0 /IC".to_string()]);
            assert_eq!(report.annotation_entries.redact_ic, 1);
        }
    }
    let input = form_doc(
        "",
        "/FT /Ch /Opt [[(a) (0.2 0.4 0.6 rg)]] /MK << /CA (0.2 0.4 0.6 rg) >> \
         /DS (color: #ff0000) /RC (<p>a</p>)",
        &[],
    );
    let (doc, report) = go(&input, &plan(Model::Cmyk, true));
    assert_eq!(report.expect("run").annotation_entries.rich, 2);
    assert!(changed(&doc).is_empty());
    // `/DA` — only for FreeText, Redact, Widget (item 2): for `Square` it is not converted and does
    // not refuse.
    for da in ["0.2 0.4 0.6 rg", "/DeviceRGB cs 1 0 0 sc"] {
        let input = pdf(
            "",
            "/Annots [5 0 R]",
            "0 g",
            &[square(&format!("/DA (/Helv 0 Tf {da})"))],
        );
        let (doc, report) = go(&input, &plan(Model::Gray, true));
        assert_eq!(report.expect(da).annotation_entries.written_da, 0);
        assert!(changed(&doc).is_empty(), "{da}");
    }
}

/// T5. Holders: a direct dictionary in a direct and an indirect `/Annots`, two identical direct
/// ones, a shared array by reference, a direct `/AcroForm`.
#[test]
fn t5_holders() {
    let c = square("/C [0.2 0.4 0.6]");
    let annots = |doc: &Document, num: u32| -> Vec<Object> {
        let page = dict(doc, num);
        match page.get(b"Annots") {
            Some(Object::Array(items)) => items.clone(),
            other => panic!("{other:?}"),
        }
    };
    let four = |items: &[Object]| {
        items.iter().all(|item| {
            matches!(item.as_dict().and_then(|d| d.get(b"C")), Some(Object::Array(c)) if c.len() == 4)
        })
    };
    let (doc, report) = go(
        &pdf("", &format!("/Annots [{c} {c}]"), "0 g", &[]),
        &plan(Model::Cmyk, true),
    );
    assert_eq!(report.expect("run").annotation_entries.written_c, 2);
    assert_eq!(changed(&doc), BTreeSet::from([3]));
    assert!(four(&annots(&doc, 3)));
    let (doc, _) = go(
        &pdf("", "/Annots 5 0 R", "0 g", &[format!("[{c}]")]),
        &plan(Model::Cmyk, true),
    );
    assert_eq!(changed(&doc), BTreeSet::from([5]));
    let Object::Array(items) = obj(&doc, 5) else {
        panic!()
    };
    assert!(four(&items));
    // A shared array by reference for `/C` of `Square` and `/IC` of Redact.
    let input = pdf(
        "",
        "/Annots [5 0 R 7 0 R]",
        "0 g",
        &[
            square("/C 6 0 R"),
            "[0.2 0.4 0.6]".to_string(),
            "<< /Type /Annot /Subtype /Redact /Rect [0 0 5 5] /IC 6 0 R >>".to_string(),
        ],
    );
    let (doc, _) = go(&input, &plan(Model::Cmyk, true));
    assert_eq!(changed(&doc), BTreeSet::from([5]));
    assert!(matches!(dict(&doc, 5).get(b"C"), Some(Object::Array(c)) if c.len() == 4));
    assert_eq!(dict(&doc, 7).get(b"IC"), Some(&Object::Ref(id(6))));
    // A direct `/AcroForm`.
    let (doc, report) = go(
        &pdf(
            "/AcroForm << /Fields [] /DA (/Helv 0 Tf 0.2 0.4 0.6 rg) >>",
            "",
            "0 g",
            &[],
        ),
        &plan(Model::Cmyk, true),
    );
    assert_eq!(report.expect("run").annotation_entries.written_da, 1);
    assert_eq!(changed(&doc), BTreeSet::from([1]));
}

/// T6. `/NeedAppearances true`: a refusal only for widgets whose appearance would give a colour
/// outside the model.
#[test]
fn t6_need_appearances() {
    let na = "/NeedAppearances true";
    let rg = "/DA (/Helv 0 Tf 0.2 0.4 0.6 rg)";
    let refuse = |input: Vec<u8>, plan: &Plan| {
        let (doc, report) = go(&input, plan);
        refused(report, "/NeedAppearances", "AcroForm");
        assert!(changed(&doc).is_empty());
    };
    refuse(form_doc(na, rg, &[]), &plan(Model::Gray, false));
    let (_, report) = go(
        &form_doc(na, "/DA (/Helv 0 Tf 0 g) /MK << /BC [0.5] >>", &[]),
        &plan(Model::Gray, false),
    );
    report.expect("gray only");
    // Inheritance: `/AcroForm /DA` and an ancestor's `/DA`.
    refuse(
        form_doc(&format!("{na} {rg}"), "", &[]),
        &plan(Model::Gray, false),
    );
    // Widget 5 under field 6 (`fields` — `/Fields` of the form) with entries `extra` and objects
    // `rest` from number 7.
    let parent = |fields: &str, extra: &str, rest: &[String]| {
        let mut objects = vec![
            widget("/Parent 6 0 R"),
            format!("<< /FT /Tx /T (p) {rg} {extra} /Kids [5 0 R] >>"),
        ];
        objects.extend(rest.iter().cloned());
        pdf(
            &format!("/AcroForm << /Fields {fields} {na} >>"),
            "/Annots [5 0 R]",
            "0 g",
            &objects,
        )
    };
    refuse(parent("[6 0 R]", "", &[]), &plan(Model::Gray, false));
    // `/MK /BG` without `/DA` and `0 g` under `/DR /DefaultGray` at `false`.
    refuse(
        form_doc(na, "/MK << /BG [0.2 0.4 0.6] >>", &[]),
        &plan(Model::Gray, false),
    );
    refuse(
        form_doc(
            &format!("{na} /DR << /ColorSpace << /DefaultGray /DeviceGray >> >>"),
            "/DA (/Helv 0 Tf 0 g)",
            &[],
        ),
        &plan(Model::Gray, false),
    );
    // `true`: `/Ff` RichText and `/AA /F` only on an ancestor; an ancestor's `/DA` outside the tree
    // `/Fields` is not written — a refusal.
    let action = vec!["<< /S /JavaScript /JS (x) >>".to_string()];
    for input in [
        parent("[6 0 R]", "/Ff 33554432", &[]),
        parent("[6 0 R]", "/AA << /F 7 0 R >>", &action),
        parent("[]", "", &[]),
    ] {
        refuse(input, &plan(Model::Gray, true));
    }
    let (doc, report) = go(&form_doc(na, rg, &[]), &plan(Model::Gray, true));
    assert_eq!(report.expect("translated").annotation_entries.written_da, 1);
    assert!(changed(&doc).contains(&5));
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 5 5]";
    for (extra, rest) in [
        (format!("{rg} /Ff 33554432"), vec![]),
        (format!("{rg} /DS (font: 12pt)"), vec![]),
        (format!("{rg} /RV (<p/>)"), vec![]),
        (format!("{rg} /MK << /I 6 0 R >>"), vec![stream(form, b"")]),
        (
            format!("{rg} /AA << /F 6 0 R >>"),
            vec!["<< /S /JavaScript /JS (x) >>".to_string()],
        ),
        (
            format!("{rg} /AP << /N 6 0 R >>"),
            vec![stream(
                &format!("{form} /Resources << /ColorSpace << /DefaultRGB /DeviceRGB >> >>"),
                b"",
            )],
        ),
    ] {
        refuse(form_doc(na, &extra, &rest), &plan(Model::Cmyk, true));
    }
    // `Widget` ∉ keep: `/AcroForm` is removed — no refusal.
    let mut plan = plan(Model::Gray, false);
    plan.annotations = Some(Annotations::gs(&GsKeys::default()));
    let (_, report) = go(&form_doc(na, rg, &[]), &plan);
    report.expect("acroform dropped");
}

/// T7. Non-interference: `false` — entries byte for byte, new numbers 0; `true` — only the
/// holders change; two `run`s — the same bytes.
#[test]
fn t7_untouched() {
    let input = pdf(
        "/AcroForm << /Fields [6 0 R] /DA (/Helv 0 Tf 0.2 0.4 0.6 rg) >>",
        "/Annots [5 0 R 6 0 R 7 0 R]",
        "0 g",
        &[
            square("/C [0.2 0.4 0.6] /IC [0.1 0.2 0.3 0.4]"),
            widget("/FT /Tx /T (a) /DA (/Helv 0 Tf 0.1 0.2 0.3 0.4 k) /MK << /BG [0.2 0.4 0.6] >>"),
            "<< /Type /Annot /Subtype /Redact /Rect [0 0 5 5] /IC [0.2 0.4 0.6] /DS (x) >>"
                .to_string(),
        ],
    );
    for model in MODELS {
        let (doc, report) = go(&input, &plan(model, false));
        let report = report.expect("run");
        assert!(changed(&doc).is_empty(), "{model:?}");
        let a = report.annotation_entries;
        assert_eq!(
            (
                a.written_da,
                a.written_mk,
                a.written_c,
                a.written_ic,
                a.redact_ic,
                a.rich,
                a.malformed
            ),
            (0, 0, 0, 0, 0, 0, 0)
        );
        assert!(report.warnings.iter().all(|w| w.code != code::REDACT_IC));
        let (doc, report) = go(&input, &plan(model, true));
        report.expect("run");
        // Holders: `Square` 5, widget 6, catalog 1 with a direct `/AcroForm` (`rg` at `Rgb`
        // is not converted).
        let holders: BTreeSet<u32> = match model {
            Model::Rgb => [5, 6].into(),
            Model::Cmyk | Model::Gray => [1, 5, 6].into(),
        };
        assert_eq!(changed(&doc), holders, "{model:?}");
        let (again, _) = go(&input, &plan(model, true));
        assert_eq!(saved(&doc), saved(&again), "{model:?}");
    }
}

/// Input Pr1 of S1-57: a page with `/Annots` `annots`, `Polygon` 5 (stamped) with appearance 6 and
/// entries `polygon`, `Square` as a direct dictionary with `/C`, `/IC` and appearance 7 — the gs
/// mode leaves it.
fn pr1(catalog: &str, annots: &str, polygon: &str, rest: &[String]) -> Vec<u8> {
    let mut objects = vec![format!(
        "<< /Type /Annot /Subtype /Polygon /Rect [1 1 6 6] /Vertices [1 1 6 1 3 6] /F 4 \
         {polygon} /AP << /N 6 0 R >> >>"
    )];
    objects.extend([
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Resources << >>",
            b"0 1 0 rg 0 0 5 5 re f",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 4 4] /Resources << >>",
            b"0 0 1 rg 0 0 4 4 re f",
        ),
    ]);
    objects.extend(rest.iter().cloned());
    pdf(
        catalog,
        &format!("/Annots {annots}"),
        "1 0 0 rg 0 0 9 9 re f",
        &objects,
    )
}

const SQUARE: &str = "<< /Type /Annot /Subtype /Square /Rect [2 2 8 8] /F 4 /C [1 0 0] \
                      /IC [0 0 1] /AP << /N 7 0 R >> >>";

fn with_annotations(model: Model, annotations: Annotations) -> Plan {
    let mut plan = plan(model, true);
    plan.annotations = Some(annotations);
    plan
}

/// `Square` in the current `/Annots` of page 1.
fn squares(doc: &Document) -> Vec<Dict> {
    let page = doc.page(1).expect("page").expect("page");
    let annots = page.dict().get(b"Annots").cloned().expect("Annots");
    let items = match annots {
        Object::Ref(n) => match &doc.get(n).expect("get").expect("obj").body {
            Body::Object(Object::Array(items)) => items.clone(),
            other => panic!("{other:?}"),
        },
        Object::Array(items) => items,
        other => panic!("{other:?}"),
    };
    items
        .iter()
        .filter_map(|item| match item {
            Object::Dict(d) => Some(d.clone()),
            Object::Ref(n) => match &doc.get(*n).ok()??.body {
                Body::Object(Object::Dict(d)) => Some(d.clone()),
                _ => None,
            },
            _ => None,
        })
        .filter(|d| d.get(b"Subtype").and_then(Object::as_name) == Some(&b"Square"[..]))
        .collect()
}

fn c_len(dict: &Dict) -> usize {
    match dict.get(b"C") {
        Some(Object::Array(items)) => items.len(),
        other => panic!("{other:?}"),
    }
}

/// T8. The seam with S1-57: an entry by the current state of the transaction after the annotation
/// step.
#[test]
fn t8_with_annotation_step() {
    let gs = Annotations::gs(&GsKeys::default());
    // Input Pr1: together = `run(colors)`, then `annots::apply`.
    let input = pr1("", &format!("[5 0 R {SQUARE}]"), "", &[]);
    let (together, report) = go(&input, &with_annotations(Model::Cmyk, gs.clone()));
    let report = report.expect("together");
    let (mut sequence, first) = go(&input, &plan(Model::Cmyk, true));
    first.expect("colors");
    annots::apply(&mut sequence, &gs, &EditOptions::default()).expect("annots");
    assert_eq!(saved(&together), saved(&sequence));
    let found = squares(&together);
    assert_eq!(found.len(), 1);
    assert_eq!(c_len(&found[0]), 4);
    let a = report.annotation_entries;
    assert_eq!((a.written_c, a.written_ic), (1, 1), "{report}");
    // An indirect `/Annots`, the neighbour is stamped.
    let input = pr1("", "8 0 R", "", &[format!("[5 0 R {SQUARE}]")]);
    let (doc, report) = go(&input, &with_annotations(Model::Cmyk, gs.clone()));
    assert_eq!(report.expect("run").annotation_entries.written_c, 1);
    assert_eq!(c_len(&squares(&doc)[0]), 4);
    // A direct parent with `/Popup`, `Popup` ∉ keep.
    let square = SQUARE.replace("/F 4", "/F 4 /Popup 8 0 R");
    let input = pr1(
        "",
        &format!("[5 0 R {square} 8 0 R]"),
        "",
        &["<< /Type /Annot /Subtype /Popup /Rect [0 0 1 1] >>".to_string()],
    );
    let keep = Annotations {
        keep: Types::Only(BTreeSet::from([Name::new(&b"Square"[..])])),
        stamp: Types::None,
        purpose: Purpose::Print,
    };
    let (doc, report) = go(&input, &with_annotations(Model::Cmyk, keep));
    report.expect("run");
    let found = squares(&doc);
    assert!(found[0].get(b"Popup").is_none());
    assert_eq!(c_len(&found[0]), 4);
    // A stamped `Polygon` with `/C`; `Widget` ∉ keep with an indirect `/AcroForm` with
    // `/DA … rg`: their entries are neither written nor counted.
    let input = pr1(
        "/AcroForm 8 0 R",
        &format!("[5 0 R {SQUARE} 9 0 R]"),
        "/C [0 1 0]",
        &[
            "<< /Fields [9 0 R] /DA (/Helv 0 Tf 0.2 0.4 0.6 rg) >>".to_string(),
            widget("/FT /Tx /T (a) /DA (/Helv 0 Tf 0.2 0.4 0.6 rg) /F 4 /AP << /N 7 0 R >>"),
        ],
    );
    let (doc, report) = go(&input, &with_annotations(Model::Cmyk, gs));
    let a = report.expect("run").annotation_entries;
    assert_eq!(
        (a.written_c, a.written_ic, a.written_da),
        (1, 1, 0),
        "{a:?}"
    );
    assert!(!changed(&doc).contains(&8));
    assert_eq!(
        dict(&doc, 5).get(b"C"),
        Some(&Object::Array(vec![
            Object::Int(0),
            Object::Int(1),
            Object::Int(0)
        ]))
    );
}

/// T9. The holders bomb (coordinator's ruling 2026-12-06): the holders walk and the write are
/// counted against `limits.work` after the streams, an edit along the path — in place. A wide
/// direct `/Annots`: all holders are written by one page edit; each holder costs at least one unit
/// of work — a limit of half their number gives `pdf.limit`, the document is the old one. A small
/// input by ascending limit: `pdf.limit` up to a threshold, then success; the last refusal — from
/// the write (its walk is counted too).
#[test]
fn t9_work_bomb() {
    let c = square("/C [0.2 0.4 0.6]");
    let wide = |n: usize| {
        let annots = vec![c.as_str(); n].join(" ");
        pdf("", &format!("/Annots [{annots}]"), "0 g", &[])
    };
    let n = 20_000;
    let input = wide(n);
    let (doc, report) = go(&input, &plan(Model::Cmyk, true));
    assert_eq!(report.expect("run").annotation_entries.written_c, n);
    assert_eq!(changed(&doc), BTreeSet::from([3]));
    let mut limits = Limits::default();
    limits.work = (n / 2) as u64;
    let (doc, report) = go_with(&input, &plan(Model::Cmyk, true), &limits);
    assert_eq!(report.expect_err("limit").code, code::LIMIT);
    assert!(changed(&doc).is_empty());
    let input = wide(3);
    let mut last: Option<Error> = None;
    let mut threshold = None;
    for work in 0..10_000u64 {
        limits.work = work;
        let (doc, report) = go_with(&input, &plan(Model::Cmyk, true), &limits);
        match report {
            Ok(report) => {
                assert_eq!(report.annotation_entries.written_c, 3);
                threshold = Some(work);
                break;
            }
            Err(error) => {
                assert_eq!(error.code, code::LIMIT, "{error:?}");
                assert!(changed(&doc).is_empty(), "{error:?}");
                last = Some(error);
            }
        }
    }
    let threshold = threshold.expect("threshold");
    limits.work = threshold + 1;
    let (_, report) = go_with(&input, &plan(Model::Cmyk, true), &limits);
    assert_eq!(report.expect("run").annotation_entries.written_c, 3);
    let last = last.expect("refusal below threshold");
    assert!(last.message.contains("write"), "{last:?}");
}

/// T10. The seam with the S1-59 P3 flatten (moved to S1-52 P1b, bundle 9): entries are written
/// after the `commit` of flatten, by the current `/Annots`. `Square` 6 stamped into the raster is
/// removed from the page — its `/C` is neither written nor counted; the hidden (`/F 2`) `Square` 8
/// is not drawn, stays and is converted. At `true` and `false` the same annotations stay, the
/// edited objects differ only by the holder 8.
#[test]
fn t10_with_flatten() {
    let input = pdf(
        "",
        "/Resources << /ExtGState << /G 5 0 R >> >> /Annots [6 0 R 8 0 R]",
        "0.2 0.4 0 0 k 0 0 10 10 re f /G gs 1 0 0 rg 2 2 5 5 re f",
        &[
            "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>".to_string(),
            square("/F 4 /C [1 0 0] /AP << /N 7 0 R >>"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Resources << >>",
                b"0 0 1 0 k 0 0 5 5 re f",
            ),
            square("/F 2 /C [0 1 0] /AP << /N 7 0 R >>"),
        ],
    );
    let flat = |annotation_colors: bool| {
        let mut target = target(Model::Cmyk, annotation_colors);
        // S1-59 P3, R4 (6): the flatten raster is built with BPC.
        target.bpc = true;
        let mut plan = Plan::default();
        plan.colors = Some(target);
        plan.flatten = Some(ifpdf_flatten::Flatten {
            dpi: 72,
            color: ifpdf_flatten::Color {
                gray: profile(SGREY),
                rgb: profile(SRGB),
                output: profile(ISO),
            },
            annotations: ifpdf_flatten::Annotations::Render,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        });
        go(&input, &plan)
    };
    let (left, report) = flat(false);
    let report = report.expect("false");
    let flattened = report.flatten.as_ref().expect("flatten");
    assert_eq!(flattened.pages.len(), 1, "{report}");
    let rendered: Vec<Option<ObjId>> = flattened.pages[0]
        .rendered_annotations
        .iter()
        .map(|at| at.id)
        .collect();
    assert_eq!(rendered, [Some(id(6))], "{report}");
    assert_eq!(report.annotation_entries.written_c, 0);
    let (doc, report) = flat(true);
    let report = report.expect("true");
    let found = squares(&doc);
    assert_eq!(found.len(), squares(&left).len());
    assert_eq!(found.len(), 1);
    assert_eq!(c_len(&found[0]), 4);
    assert_eq!(c_len(&squares(&left)[0]), 3);
    let a = report.annotation_entries;
    assert_eq!((a.written_c, a.written_ic), (found.len(), 0), "{a:?}");
    let extra: BTreeSet<u32> = changed(&doc).difference(&changed(&left)).copied().collect();
    assert_eq!(extra, BTreeSet::from([8]));
    assert_eq!(changed(&left).difference(&changed(&doc)).count(), 0);
}
