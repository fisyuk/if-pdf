//! S1-57 P3, step 1: the annotation step of `run` (`Plan::annotations`) — written last in the same
//! transaction, one `/LastModified`, atomicity, the report (brief S1-57 P3, Pr1–Pr6).
#[path = "../../ifpdf-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::edit::annots::{self, Annotations, GsKeys, Purpose, Types};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{
    Bytes, Document, EditOptions, Limits as OpenLimits, Name, ObjId, Object, SaveOptions,
};
use ifpdf_transform::{ColorTarget, Limits, Plan, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn p() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

fn srgb() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/sRGB.icc")
}

fn sources() -> Sources {
    Sources::new(profile("ifpdf-color/profiles/sGrey-v4.icc"), srgb(), p())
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

fn changed(doc: &Document) -> BTreeSet<ObjId> {
    doc.store().changed().collect()
}

/// The gs mode: `-dPreserveAnnots`, `-dPrinted`.
fn gs(preserve: bool, printed: bool) -> Annotations {
    Annotations::gs(&GsKeys {
        preserve,
        printed,
        ..GsKeys::default()
    })
}

fn plan(colors: Option<ColorTarget>, annotations: Option<Annotations>) -> Plan {
    let mut plan = Plan::default();
    plan.colors = colors;
    plan.annotations = annotations;
    plan
}

fn colors() -> ColorTarget {
    ColorTarget::new(p(), sources())
}

/// A page with `/CS0` (ICCBased RGB, object 5) and the content `content`; in `/Annots` — `Polygon`
/// (object 6, outside D) with flags `flags` and an appearance (object 7) `view` in `/CS0` and
/// `Square` as a direct dictionary with `/C`, `/IC` and an appearance (object 8) — the gs mode
/// leaves it (the guard of S1-72 P2).
fn polygon_doc(page_extra: &str, content: &str, flags: u32, view: &str) -> Vec<u8> {
    let cs = "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>";
    inputs::pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << {cs} >> \
                 /Contents 4 0 R /Annots [6 0 R << /Type /Annot /Subtype /Square \
                 /Rect [10 120 50 160] /F 4 /C [1 0 0] /IC [0 0 1] /AP << /N 8 0 R >> >>] {page_extra} >>"
            )
            .into_bytes(),
            inputs::stream("", content.as_bytes()),
            inputs::stream("/N 3", &srgb()),
            format!(
                "<< /Type /Annot /Subtype /Polygon /Rect [100 100 160 160] \
                 /Vertices [100 100 160 100 130 160] /F {flags} /AP << /N 7 0 R >> >>"
            )
            .into_bytes(),
            inputs::stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Resources << {cs} >>"),
                view.as_bytes(),
            ),
            inputs::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << >>",
                b"0 0 1 rg 0 0 40 40 re f",
            ),
        ],
        "1.7",
    )
}

/// Input Pr1: conversion of the page colour and the appearance, `Polygon` is stamped, `Square`
/// stays.
fn pr1() -> Vec<u8> {
    polygon_doc(
        "",
        "/CS0 cs 1 0 0 sc 0 0 100 100 re f",
        4,
        "/CS0 cs 0 1 0 sc 0 0 60 60 re f",
    )
}

/// An input with the page's `/PieceInfo`: a convertible colour operator and a stampable annotation.
fn piece() -> Vec<u8> {
    polygon_doc(
        "/PieceInfo << /App << /LastModified (D:20200101000000Z) >> >> \
         /LastModified (D:20200101000000Z)",
        "1 0 0 rg 0 0 100 100 re f",
        4,
        "0 0 1 rg 0 0 60 60 re f",
    )
}

/// The plates of page 1 on P with the `sources` profiles.
fn plates(doc: &Document, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.profiles = ifpdf_render::Profiles::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        srgb(),
        p(),
        p(),
    );
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.iter().map(|v| u16::from(*v)).collect(),
            ifpdf_render::Samples::U16(s) => s.clone(),
        })
        .collect()
}

/// Pr1. 'Together = in sequence': `run(colors + annotations)` gives the same bytes as
/// `run(colors)` and then `annots::apply`; the render equals 'annotations, then colour'.
#[test]
fn together_equals_colors_then_annotations() {
    let input = pr1();
    let annotations = gs(true, true);

    let mut together = open(&input);
    let report = run(
        &mut together,
        &plan(Some(colors()), Some(annotations.clone())),
        &Limits::default(),
    )
    .expect("together");

    let mut sequence = open(&input);
    let first = run(
        &mut sequence,
        &plan(Some(colors()), None),
        &Limits::default(),
    )
    .expect("colors");
    assert_eq!(first.annotations, None, "plan without annotations");
    let second =
        annots::apply(&mut sequence, &annotations, &EditOptions::default()).expect("annots");
    assert_eq!(saved(&together), saved(&sequence));
    assert_eq!(report.annotations.as_ref(), Some(&second));
    assert!(report.operators > 0, "{report}");

    let mut reverse = open(&input);
    annots::apply(&mut reverse, &annotations, &EditOptions::default()).expect("annots first");
    run(
        &mut reverse,
        &plan(Some(colors()), None),
        &Limits::default(),
    )
    .expect("then colors");
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let a = plates(&together, bits);
        let b = plates(&reverse, bits);
        assert_eq!(a.len(), b.len());
        for (plane, (x, y)) in a.iter().zip(&b).enumerate() {
            assert_eq!(x.len(), y.len());
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                assert!(
                    u.abs_diff(*v) <= 1,
                    "{bits:?} plane {plane} sample {i}: {u} vs {v}"
                );
            }
        }
    }
}

fn last_modified(doc: &Document) -> Option<Object> {
    let page = doc.page(1).expect("page").expect("page");
    page.dict().get(b"LastModified").cloned()
}

/// Pr2. `/LastModified` of a page that both steps edit — once: the date is the same as
/// after one step (old + 1 s), not + 2 s.
#[test]
fn one_last_modified_for_both_steps() {
    let input = piece();
    let before = last_modified(&open(&input));

    let mut both = open(&input);
    let report = run(
        &mut both,
        &plan(Some(colors()), Some(gs(true, true))),
        &Limits::default(),
    )
    .expect("both");
    let stamped = report.annotations.as_ref().expect("annotations");
    assert_eq!(stamped.pages, [1]);

    let mut colors_only = open(&input);
    run(
        &mut colors_only,
        &plan(Some(colors()), None),
        &Limits::default(),
    )
    .expect("colors");
    let mut annots_only = open(&input);
    annots::apply(&mut annots_only, &gs(true, true), &EditOptions::default()).expect("annots");

    let date = last_modified(&both);
    assert_ne!(date, before);
    assert_eq!(date, last_modified(&colors_only));
    assert_eq!(date, last_modified(&annots_only));
}

/// Pr3. Atomicity: an annotation refusal with `colors` and a colour refusal with `annotations` —
/// the document is the old one; a refusal with an object has a place (R2). The annotation refusal:
/// `flags` with `/BS << /S /U >>` on its `Link` without an appearance, an own appearance the
/// engine does not draw (since S1-156 the plain border is flattened).
#[test]
fn refusal_of_either_step_leaves_document() {
    let flags = inputs::flags_unstyled();
    let mut doc = open(&flags.bytes);
    let before = saved(&doc);
    let error = run(
        &mut doc,
        &plan(Some(colors()), Some(gs(false, true))),
        &Limits::default(),
    )
    .expect_err("own view");
    assert_eq!(error.code, "annots.own_view", "{error}");
    assert!(!error.message.starts_with("annots."), "{error}");
    assert!(changed(&doc).is_empty());
    assert_eq!(saved(&doc), before);

    // A refusal with an object: the place `obj N G` (R2) — an annotation without `/Subtype`, object
    // 4.
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".to_vec(),
        b"<< /Type /Annot /Rect [0 0 20 20] /F 4 >>".to_vec(),
    ];
    let annot = objects.len();
    let mut doc = open(&inputs::pdf(&objects, "1.7"));
    let before = saved(&doc);
    let error = run(
        &mut doc,
        &plan(Some(colors()), Some(gs(false, true))),
        &Limits::default(),
    )
    .expect_err("subtype");
    assert_eq!(error.code, "annots.subtype", "{error}");
    assert_eq!(error.places, [format!("obj {annot} 0")], "{error}");
    assert!(changed(&doc).is_empty());
    assert_eq!(saved(&doc), before);

    let types = inputs::types();
    let mut doc = open(&types.bytes);
    let before = saved(&doc);
    let error = run(
        &mut doc,
        &plan(
            Some(ColorTarget::new(srgb(), sources())),
            Some(gs(false, true)),
        ),
        &Limits::default(),
    )
    .expect_err("destination");
    assert_eq!(error.code, code::DESTINATION, "{error}");
    assert!(changed(&doc).is_empty());
    assert_eq!(saved(&doc), before);
}

/// Pr4. Screen and colour: a non-printing `Polygon` with an `rg` appearance at `purpose: View` is
/// stamped, its appearance is converted lexically (`uncalled.non_printing`).
#[test]
fn view_purpose_stamps_converted_appearance() {
    let input = polygon_doc("", "0 g 0 0 10 10 re f", 0, "1 0 0 rg 0 0 60 60 re f");
    let annotations = gs(false, false);
    assert_eq!(annotations.purpose, Purpose::View);
    let mut doc = open(&input);
    let report = run(
        &mut doc,
        &plan(Some(colors()), Some(annotations)),
        &Limits::default(),
    )
    .expect("run");
    let a = report.annotations.as_ref().expect("annotations");
    assert_eq!(a.stamped.get(&Name::new("Polygon")), Some(&1), "{report}");
    assert_eq!(report.uncalled.non_printing, 1, "{report}");
    let names: Vec<String> = operators(&doc, OpTarget::Stream(ObjId { num: 7, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.name).into_owned())
        .collect();
    assert!(names.iter().any(|n| n == "k"), "{names:?}");
    assert!(!names.iter().any(|n| n == "rg"), "{names:?}");
    let page = doc.page(1).expect("page").expect("page");
    let calls: Vec<String> = operators(&doc, OpTarget::Page(&page))
        .expect("page operators")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.name).into_owned())
        .collect();
    assert!(calls.iter().any(|n| n == "Do"), "{calls:?}");
}

/// Pr5. The report: counts by subtype and the line `Display`, `strip_unreachable()`, the warning
/// lines; without the field — `annotations: None`.
#[test]
fn report_of_annotation_step() {
    let mut doc = open(&pr1());
    let report = run(
        &mut doc,
        &plan(None, Some(gs(true, true))),
        &Limits::default(),
    )
    .expect("run");
    assert_eq!(report.removed_refs, 0);
    assert!(report.strip_unreachable());
    let text = report.to_string();
    assert!(
        text.contains(
            "annotations kept=Square=1 stamped=Polygon=1 stamped_empty= dropped= \
             acroform_removed=false pages=1\n"
        ),
        "{text}"
    );

    let mut doc = open(&pr1());
    let report = run(&mut doc, &Plan::default(), &Limits::default()).expect("empty");
    assert_eq!(report.annotations, None);
    assert!(!report.strip_unreachable());
    assert!(!report.to_string().contains("annotations"));

    let needapp = inputs::needapp();
    let mut doc = open(&needapp.bytes);
    let report = run(
        &mut doc,
        &plan(None, Some(gs(false, true))),
        &Limits::default(),
    )
    .expect("needapp");
    let a = report.annotations.as_ref().expect("annotations");
    assert!(
        a.warnings
            .iter()
            .any(|w| w.code == "annots.need_appearances"),
        "{report}"
    );
    let text = report.to_string();
    for w in &a.warnings {
        let line = match w.object {
            Some(id) => format!(
                "Warning: {}: {} [obj {} {}]\n",
                w.code, w.text, id.num, id.r#gen
            ),
            None => format!("Warning: {}: {}\n", w.code, w.text),
        };
        assert!(text.contains(&line), "{line:?} not in {text}");
    }
}

/// Pr6. Annotations only: `run` = `annots::apply` — bytes, `Store::changed`, the report (with
/// `/PieceInfo` warnings); an empty operation does not touch the document.
#[test]
fn annotations_alone_equal_apply() {
    let cases = [
        ("types", inputs::types().bytes, gs(false, true)),
        ("piece", piece(), gs(true, true)),
        (
            "keep all",
            inputs::types().bytes,
            Annotations {
                keep: Types::All,
                stamp: Types::All,
                purpose: Purpose::Print,
            },
        ),
    ];
    for (name, input, annotations) in cases {
        let mut by_run = open(&input);
        let report = run(
            &mut by_run,
            &plan(None, Some(annotations.clone())),
            &Limits::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut by_apply = open(&input);
        let expected = annots::apply(&mut by_apply, &annotations, &EditOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(report.annotations.as_ref(), Some(&expected), "{name}");
        assert_eq!(changed(&by_run), changed(&by_apply), "{name}");
        assert_eq!(saved(&by_run), saved(&by_apply), "{name}");
        if name == "piece" {
            assert!(
                expected
                    .warnings
                    .iter()
                    .any(|w| w.code == "edit.piece_info"),
                "{name}: {expected:?}"
            );
        }
        if name == "keep all" {
            assert!(changed(&by_run).is_empty(), "{name}");
        } else {
            assert!(!changed(&by_run).is_empty(), "{name}");
        }
    }
}
