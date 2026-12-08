//! Edit of parts by an explicit condition (brief S1-68, P1): the check of the rules
//! (`parts.invalid`), then the synthetics of Check 1.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use std::collections::BTreeSet;

use common::{Doc, Page, form, sep, stream};
use ifpdf_inks::Limits;
use ifpdf_inks::parts::{
    Change, ColorTest, Family, Layers, PartsPlan, Rule, Select, Side, apply, check, plan,
};
use ifpdf_model::{EditOptions, ObjId, SaveOptions};
use support::{open, plates, raws};

fn rule(sides: &[Side], colors: Vec<ColorTest>, overprint: Option<bool>, mode: Option<u8>) -> Rule {
    let mut select = Select::new(sides.iter().copied().collect(), Layers::All);
    select.colors = colors;
    let mut change = Change::default();
    change.overprint = overprint;
    change.mode = mode;
    Rule { select, change }
}

fn code(rules: &[Rule]) -> Option<String> {
    check(rules).err().map(|error| error.code.into_owned())
}

fn invalid(rules: &[Rule]) -> bool {
    code(rules).as_deref() == Some("parts.invalid")
}

fn fill(colors: Vec<ColorTest>) -> Rule {
    rule(&[Side::PathFill], colors, Some(true), None)
}

fn components(family: Family, ranges: &[[f32; 2]]) -> ColorTest {
    ColorTest::Components {
        family,
        ranges: ranges.to_vec(),
    }
}

fn colorant(name: &str, range: Option<[f32; 2]>) -> ColorTest {
    ColorTest::Colorant {
        name: name.to_string(),
        range,
        alone: false,
    }
}

#[test]
fn check_rules_count() {
    let one = fill(Vec::new());
    assert_eq!(code(&vec![one.clone(); 1024]), None);
    assert!(invalid(&vec![one; 1025]));
}

#[test]
fn check_sides_and_change() {
    assert_eq!(code(&[fill(Vec::new())]), None);
    assert!(invalid(&[rule(&[], Vec::new(), Some(true), None)]));
    assert!(invalid(&[rule(&[Side::Image], Vec::new(), None, None)]));
    assert_eq!(
        code(&[rule(&[Side::Image], Vec::new(), None, Some(1))]),
        None
    );
    assert_eq!(
        code(&[rule(&[Side::Image], Vec::new(), None, Some(0))]),
        None
    );
    assert!(invalid(&[rule(&[Side::Image], Vec::new(), None, Some(2))]));
}

#[test]
fn check_ranges() {
    let cmyk = |r: [f32; 2]| fill(vec![components(Family::DeviceCmyk, &[r, r, r, r])]);
    assert_eq!(code(&[cmyk([0.0, 1.0])]), None);
    assert_eq!(code(&[cmyk([0.5, 0.5])]), None);
    assert!(invalid(&[cmyk([f32::NAN, 1.0])]));
    assert!(invalid(&[cmyk([0.0, f32::NAN])]));
    assert!(invalid(&[cmyk([0.6, 0.5])]));
    assert!(invalid(&[cmyk([-0.1, 0.5])]));
    assert!(invalid(&[cmyk([0.0, 1.1])]));
    // Outside [0, 1] — only for families with components in [0, 1]: for Lab the same interval is
    // valid.
    let wide = [-100.0, 100.0];
    assert_eq!(
        code(&[fill(vec![components(Family::Lab, &[wide; 3])])]),
        None
    );
    assert!(invalid(&[fill(vec![components(
        Family::DeviceRgb,
        &[wide; 3]
    )])]));
    assert!(invalid(&[fill(vec![components(
        Family::Lab,
        &[[1.0, 0.0]; 3]
    )])]));
    assert!(invalid(&[fill(vec![colorant("X", Some([0.0, 2.0]))])]));
    assert!(invalid(&[fill(vec![colorant("X", Some([f32::NAN, 1.0]))])]));
    assert_eq!(code(&[fill(vec![colorant("X", Some([0.2, 0.2]))])]), None);
}

#[test]
fn check_component_count() {
    for (family, n) in [
        (Family::DeviceGray, 1),
        (Family::CalGray, 1),
        (Family::Separation, 1),
        (Family::DeviceRgb, 3),
        (Family::CalRgb, 3),
        (Family::Lab, 3),
        (Family::DeviceCmyk, 4),
    ] {
        for count in 0..=5 {
            let rules = [fill(vec![components(family, &vec![[0.0, 1.0]; count])])];
            assert_eq!(invalid(&rules), count != n, "{family:?}, {count}");
        }
    }
    // The number of components of ICCBased and DeviceN — by the part, not by the rule.
    for family in [
        Family::IccBased,
        Family::DeviceN,
        Family::Indexed,
        Family::Pattern,
    ] {
        for count in 0..=5 {
            let rules = [fill(vec![components(family, &vec![[0.0, 1.0]; count])])];
            assert_eq!(code(&rules), None, "{family:?}, {count}");
        }
    }
}

#[test]
fn check_colorant_name() {
    assert_eq!(code(&[fill(vec![colorant("X", None)])]), None);
    assert!(invalid(&[fill(vec![colorant("", None)])]));
    assert!(invalid(&[fill(vec![colorant("X\0Y", None)])]));
    assert_eq!(code(&[fill(vec![colorant(&"я".repeat(63), None)])]), None);
    assert_eq!(code(&[fill(vec![colorant(&"X".repeat(127), None)])]), None);
    assert!(invalid(&[fill(vec![colorant(&"X".repeat(128), None)])]));
    // Length — in UTF-8 bytes: 64 characters `\u{44f}` — 128 bytes.
    assert!(invalid(&[fill(vec![colorant(&"я".repeat(64), None)])]));
}

#[test]
fn rules_json() {
    let text = r#"[{"select": {"sides": ["path_fill", "text_stroke"],
                   "colors": [{"family": "Separation"},
                              {"components": {"family": "DeviceCMYK", "ranges": [[0,0],[0,0],[0,0],[1,1]]}},
                              {"colorant": {"name": "X", "alone": true}}],
                   "layers": "visible"},
                   "change": {"overprint": true, "mode": 1}}]"#;
    let rules: Vec<Rule> = serde_json::from_str(text).expect("the rules are read");
    let mut select = Select::new(
        BTreeSet::from([Side::PathFill, Side::TextStroke]),
        Layers::Visible,
    );
    select.colors = vec![
        ColorTest::Family(Family::Separation),
        components(
            Family::DeviceCmyk,
            &[[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [1.0, 1.0]],
        ),
        ColorTest::Colorant {
            name: "X".into(),
            range: None,
            alone: true,
        },
    ];
    let mut change = Change::default();
    change.overprint = Some(true);
    change.mode = Some(1);
    assert_eq!(rules, vec![Rule { select, change }]);
    // Write and read give the same.
    let again: Vec<Rule> =
        serde_json::from_str(&serde_json::to_string(&rules).expect("entry")).expect("reading");
    assert_eq!(again, rules);
}

#[test]
fn rules_json_unknown_field() {
    let good =
        r#"{"select": {"sides": ["image"], "layers": "all"}, "change": {"overprint": false}}"#;
    assert!(serde_json::from_str::<Rule>(good).is_ok());
    for bad in [
        r#"{"select": {"sides": ["image"], "layers": "all"}, "change": {"overprint": false}, "x": 1}"#,
        r#"{"select": {"sides": ["image"], "layers": "all", "x": 1}, "change": {"overprint": false}}"#,
        r#"{"select": {"sides": ["image"], "layers": "all"}, "change": {"overprint": false, "x": 1}}"#,
        r#"{"select": {"sides": ["image"], "layers": "all",
            "colors": [{"colorant": {"name": "X", "x": 1}}]}, "change": {"overprint": false}}"#,
        r#"{"select": {"sides": ["image"], "layers": "all",
            "colors": [{"components": {"family": "Lab", "ranges": [], "x": 1}}]},
            "change": {"overprint": false}}"#,
        // A layer without a default (T4).
        r#"{"select": {"sides": ["image"]}, "change": {"overprint": false}}"#,
    ] {
        assert!(serde_json::from_str::<Rule>(bad).is_err(), "{bad}");
    }
}

// --- Synthetics of Check 1 ------------------------------------------------------------

/// A 100 × 100 page: the content — object 4, the resources — direct.
fn page(content: &str, resources: &str) -> Vec<u8> {
    page_with(content, resources, &[])
}

fn page_with(content: &str, resources: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(content.as_bytes(), resources).extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]);
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn planned(bytes: &[u8], rules: &[Rule]) -> Result<PartsPlan, String> {
    plan(&open(bytes), rules, &Limits::default()).map_err(|e| e.code.into_owned())
}

/// Plan, edit and write; without edits — the input.
fn edited(bytes: &[u8], rules: &[Rule]) -> (Vec<u8>, PartsPlan) {
    let mut doc = open(bytes);
    let plan = plan(&doc, rules, &Limits::default()).expect("plan");
    let applied = apply(&mut doc, &plan, &EditOptions::default()).expect("edit");
    if plan.is_empty() {
        assert!(applied.objects.is_empty(), "an empty plan writes nothing");
        return (bytes.to_vec(), plan);
    }
    let saved = doc.save(&SaveOptions::default()).expect("entry");
    (saved.bytes.to_vec(), plan)
}

/// The unpacked stream of object `number`.
fn data(bytes: &[u8], number: u32) -> String {
    let doc = open(bytes);
    let value = doc
        .value(ObjId::new(number, 0))
        .expect("object")
        .expect("present");
    let stream = value.stream().expect("stream");
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 26);
    doc.decode(stream, 1 << 24, &mut work, |chunk| {
        out.extend_from_slice(chunk)
    })
    .expect("unpacking");
    String::from_utf8(out).expect("text")
}

fn cmyk(c: f32, m: f32) -> ColorTest {
    components(
        Family::DeviceCmyk,
        &[[c, c], [m, m], [0.0, 0.0], [0.0, 0.0]],
    )
}

/// A path fill under a rule: a wrapper with `/op`, the plates — as the twin with overprint written
/// by hand.
#[test]
fn path_fill_wrapped() {
    let input = page("0 1 0 0 k 0 0 100 100 re f 1 0 0 0 k 10 10 50 50 re f", "");
    let twin = page(
        "0 1 0 0 k 0 0 100 100 re f 1 0 0 0 k q /T gs 10 10 50 50 re f Q",
        "<</ExtGState <</T <</op true>>>>>>",
    );
    let rules = [rule(
        &[Side::PathFill],
        vec![cmyk(1.0, 0.0)],
        Some(true),
        None,
    )];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "0 1 0 0 k 0 0 100 100 re f 1 0 0 0 k q /pdfe1 gs\n10 10 50 50 re f\nQ"
    );
    let count = plan.report().rules[0].sides[&Side::PathFill];
    assert_eq!((count.selected, count.edited, count.already), (1, 1, 0));
    assert_eq!(plan.report().new_states, 1);
    assert_eq!(plates(&out), plates(&twin));
    // A repeat on the output — zero edits, the part is 'already'.
    let again = planned(&out, &rules).expect("plan");
    assert!(again.is_empty());
    assert_eq!(again.report().rules[0].sides[&Side::PathFill].already, 1);
}

/// A Type 3 glyph `d1`: its paintings come before the event of the show operator in the outer
/// stream, the place — the show whose span gives the show event before entering the glyph. A glyph
/// shared by two shows of different colours: an edit only at the show of the selected colour.
#[test]
fn type3_glyph_place_is_its_show() {
    let font = "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a 11 0 R>> \
                /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 \
                /LastChar 97 /Widths [1000]>>";
    let glyph = stream("", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f");
    let content = "BT /F 20 Tf 1 0 0 0 k 10 10 Td (a) Tj 0 1 0 0 k 40 0 Td (a) Tj ET";
    let input = page_with(
        content,
        "<</Font <</F 10 0 R>>>>",
        &[(10, font.as_bytes().to_vec()), (11, glyph)],
    );
    let first = [rule(
        &[Side::TextFill],
        vec![cmyk(1.0, 0.0)],
        Some(true),
        None,
    )];
    let (out, plan) = edited(&input, &first);
    assert_eq!(
        data(&out, 4),
        "BT /F 20 Tf 1 0 0 0 k 10 10 Td /pdfe1 gs\n(a) Tj\n/pdfe2 gs 0 1 0 0 k 40 0 Td (a) Tj ET"
    );
    assert_eq!(plan.report().rules[0].sides[&Side::TextFill].edited, 1);
    let second = [rule(
        &[Side::TextFill],
        vec![cmyk(0.0, 1.0)],
        Some(true),
        None,
    )];
    let (out, _) = edited(&input, &second);
    assert_eq!(
        data(&out, 4),
        "BT /F 20 Tf 1 0 0 0 k 10 10 Td (a) Tj 0 1 0 0 k 40 0 Td /pdfe1 gs\n(a) Tj\n/pdfe2 gs ET"
    );
}

/// A foreign `gs` with overprint and an unpaired `q`/`Q` inside a place — `parts.context`; a `gs`
/// without overprint keys — an edit by an insertion with a return.
#[test]
fn foreign_operators_inside_place() {
    let res = "<</ExtGState <</G <</OP false>> /N <</LW 2>>>>>>";
    let rules = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let refused = |content: &str| planned(&page(content, res), &rules).err();
    assert_eq!(
        refused("5 5 10 10 re /G gs f").as_deref(),
        Some("parts.context")
    );
    assert_eq!(
        refused("q 5 5 10 10 re Q f").as_deref(),
        Some("parts.context")
    );
    assert_eq!(
        refused("5 5 10 10 re q f Q").as_deref(),
        Some("parts.context")
    );
    let (out, _) = edited(&page("5 5 10 10 re /N gs f", res), &rules);
    assert_eq!(data(&out, 4), "/pdfe1 gs\n5 5 10 10 re /N gs f\n/pdfe2 gs");
}

/// A rule that selected nothing — the warning `parts.no_match`, no edits.
#[test]
fn no_match_warns() {
    let input = page("1 0 0 0 k 10 10 50 50 re f", "");
    let rules = [rule(&[Side::PathStroke], Vec::new(), Some(true), None)];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(out, input);
    let codes: Vec<_> = plan.warnings().iter().map(|w| w.code).collect();
    assert_eq!(codes, ["parts.no_match"]);
}

// --- Synthetics of Check 1: sides, forms, Type 3, resources ---------------------------

/// A rule with the layer `layers`.
fn rule_in(layers: Layers, sides: &[Side], colors: Vec<ColorTest>, overprint: bool) -> Rule {
    let mut rule = rule(sides, colors, Some(overprint), None);
    rule.select.layers = layers;
    rule
}

/// Inks X, Y and DeviceN [X Y] (the function — object 70, see `devicen`).
fn seps() -> String {
    format!(
        "/ColorSpace <</X {} /Y {} /N [/DeviceN [/X /Y] /DeviceCMYK 70 0 R]>>",
        sep("X"),
        sep("Y")
    )
}

fn devicen() -> (u32, Vec<u8>) {
    (
        70,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{pop pop 0 0 0 1}",
        ),
    )
}

/// A document of 100 × 100 pages and other objects (they replace the same-named ones).
fn doc_of(pages: &[(&str, &str)], extra: &[(u32, Vec<u8>)]) -> Doc {
    let pages = pages
        .iter()
        .map(|(content, res)| Page::new(content.as_bytes(), res).extra(" /MediaBox [0 0 100 100]"))
        .collect();
    let mut doc = Doc::new(pages);
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc
}

/// New `ExtGState` of the output: (`/OP`, `/op`, `/OPM`) by object numbers.
fn states(input: &[u8], out: &[u8]) -> Vec<(Option<bool>, Option<bool>, Option<i64>)> {
    let before = raws(input);
    let doc = open(out);
    let mut found = Vec::new();
    for number in raws(out).keys().filter(|n| !before.contains_key(n)) {
        let Some(value) = doc.value(ObjId::new(*number, 0)).expect("object") else {
            continue;
        };
        let Some(dict) = value.object().and_then(|o| o.as_dict()) else {
            continue;
        };
        if dict.get(b"Type").and_then(|t| t.as_name()) != Some(b"ExtGState".as_slice()) {
            continue;
        }
        let flag = |key: &[u8]| match dict.get(key) {
            Some(ifpdf_model::Object::Bool(v)) => Some(*v),
            _ => None,
        };
        let mode = match dict.get(b"OPM") {
            Some(ifpdf_model::Object::Int(v)) => Some(*v),
            _ => None,
        };
        found.push((flag(b"OP"), flag(b"op"), mode));
    }
    found
}

fn count(plan: &PartsPlan, rule: usize, side: Side) -> (u64, u64, u64) {
    let c = plan.report().rules[rule]
        .sides
        .get(&side)
        .copied()
        .unwrap_or_default();
    (c.selected, c.edited, c.already)
}

/// A repeat of the rule on the output — zero edits: the name is reachable from the stream of the
/// place and sets what was requested.
fn settled(out: &[u8], rules: &[Rule]) {
    let again = planned(out, rules).expect("repeat");
    assert!(again.is_empty(), "a repeat edits again");
}

/// `B` with one selected side: `/OP` is written together with the current `/op` value, otherwise
/// `/OP` without `/op` would set the fill too (Table 57); with two — both.
#[test]
fn fill_stroke_one_and_both_sides() {
    let res = format!("<<{}>>", seps());
    let head = "/Y cs 1 scn 0 0 100 100 re f /X cs /X CS 1 scn 1 SCN 8 w ";
    let input = page(&format!("{head}20 20 40 40 re B"), &res);
    let twin = |gs: &str| {
        page(
            &format!("{head}q /T gs 20 20 40 40 re B Q"),
            &format!("<<{} /ExtGState <</T <<{gs}>>>>>>", seps()),
        )
    };
    let stroke = [rule(&[Side::PathStroke], Vec::new(), Some(true), None)];
    let (out, plan) = edited(&input, &stroke);
    assert_eq!(
        data(&out, 4),
        format!("{head}q /pdfe1 gs\n20 20 40 40 re B\nQ")
    );
    assert_eq!(states(&input, &out), [(Some(true), Some(false), None)]);
    assert_eq!(count(&plan, 0, Side::PathStroke), (1, 1, 0));
    assert_eq!(plates(&out), plates(&twin("/OP true /op false")));
    assert_ne!(plates(&out), plates(&twin("/OP true")));
    settled(&out, &stroke);
    dump("b_stroke", &input, &out, &twin("/OP true /op false"));
    // The background is a fill too: the selection by the ink X.
    let both = [rule(
        &[Side::PathStroke, Side::PathFill],
        vec![colorant("X", None)],
        Some(true),
        None,
    )];
    let (out, _) = edited(&input, &both);
    assert_eq!(states(&input, &out), [(Some(true), Some(true), None)]);
    assert_eq!(plates(&out), plates(&twin("/OP true /op true")));
    settled(&out, &both);
    dump("b_both", &input, &out, &twin("/OP true /op true"));
}

/// Text in `BT` with `Tr` 2 and a path with `W` — an insertion with a return; for text `/OP` with
/// `/op`.
#[test]
fn text_and_clip_insert_with_restore() {
    let font = "<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>";
    let input = page("BT /F 20 Tf 2 Tr 10 10 Td (a) Tj ET", font);
    let rules = [rule(&[Side::TextStroke], Vec::new(), Some(true), None)];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "BT /F 20 Tf 2 Tr 10 10 Td /pdfe1 gs\n(a) Tj\n/pdfe2 gs ET"
    );
    assert_eq!(
        states(&input, &out),
        [
            (Some(true), Some(false), None),
            (Some(false), Some(false), None)
        ]
    );
    assert_eq!(count(&plan, 0, Side::TextStroke), (1, 1, 0));
    settled(&out, &rules);
    let input = page("1 0 0 0 k 10 10 50 50 re W f", "");
    let rules = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let (out, _) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "1 0 0 0 k /pdfe1 gs\n10 10 50 50 re W f\n/pdfe2 gs"
    );
    assert_eq!(
        states(&input, &out),
        [(None, Some(true), None), (None, Some(false), None)]
    );
    settled(&out, &rules);
}

/// `Do` of an image, a stencil, `BI` and `sh` — a wrapper; two wrappers back to back: the end of
/// the first is before the start of the second.
#[test]
fn images_stencil_inline_shading_wrapped() {
    let res = "<</XObject <</Im 10 0 R /St 11 0 R>> /Shading <</Sh 12 0 R>>>>";
    let extra = [
        (
            10,
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
                b"A",
            ),
        ),
        (
            11,
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true \
                 /BitsPerComponent 1",
                b"\x00",
            ),
        ),
        (
            12,
            b"<</ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function \
              <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>>>"
                .to_vec(),
        ),
    ];
    let content = "q 50 0 0 50 0 0 cm /Im Do Q 1 0 0 0 k q 50 0 0 50 50 0 cm /St Do Q \
                   BI /W 1 /H 1 /CS /G /BPC 8 ID A EI /Sh sh";
    let input = page_with(content, res, &extra);
    let rules = [rule(
        &[Side::Image, Side::Stencil, Side::Shading],
        Vec::new(),
        Some(true),
        None,
    )];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "q 50 0 0 50 0 0 cm q /pdfe1 gs\n/Im Do\nQ Q 1 0 0 0 k q 50 0 0 50 50 0 cm q /pdfe1 gs\n\
         /St Do\nQ Q q /pdfe1 gs\nBI /W 1 /H 1 /CS /G /BPC 8 ID A EI\nQ q /pdfe1 gs\n/Sh sh\nQ"
    );
    assert_eq!(count(&plan, 0, Side::Image), (2, 2, 0));
    assert_eq!(count(&plan, 0, Side::Stencil), (1, 1, 0));
    assert_eq!(count(&plan, 0, Side::Shading), (1, 1, 0));
    settled(&out, &rules);
    // Back to back: the order of insertions at one position.
    let input = page_with("/Im Do/Im Do", res, &extra);
    let (out, _) = edited(&input, &rules);
    let text = data(&out, 4);
    assert_eq!(
        text.split_whitespace().collect::<Vec<_>>(),
        [
            "q", "/pdfe1", "gs", "/Im", "Do", "Q", "q", "/pdfe1", "gs", "/Im", "Do", "Q"
        ],
        "{text:?}"
    );
    settled(&out, &rules);
}

/// A form: an edit in its stream over all executions (T9); the colour — from the caller.
#[test]
fn form_executions() {
    let extra = |res: &str| vec![(10, form(b"10 10 50 50 re f", res, ""))];
    let res = "<</XObject <</F 10 0 R>> /ExtGState <</G <</op true>>>>>>";
    let rules = [rule(
        &[Side::PathFill],
        vec![cmyk(1.0, 0.0)],
        Some(true),
        None,
    )];
    let wrapped = "q /pdfe1 gs\n10 10 50 50 re f\nQ";
    // Two calls in one state — one edit.
    let input = page_with("1 0 0 0 k /F Do /F Do", res, &extra("<<>>"));
    let (out, plan) = edited(&input, &rules);
    assert_eq!(data(&out, 10), wrapped);
    assert_eq!(data(&out, 4), "1 0 0 0 k /F Do /F Do");
    assert_eq!(count(&plan, 0, Side::PathFill), (2, 2, 0));
    assert_eq!(plan.report().streams, 1);
    settled(&out, &rules);
    // Different states, T is there: the second call is not selected, but already under overprint.
    let input = page_with("1 0 0 0 k /F Do /G gs 0 1 0 0 k /F Do", res, &extra("<<>>"));
    let (out, plan) = edited(&input, &rules);
    assert_eq!(data(&out, 10), wrapped);
    assert_eq!(count(&plan, 0, Side::PathFill), (1, 1, 0));
    // No T: the second call is not selected and without overprint.
    let input = page_with("1 0 0 0 k /F Do 0 1 0 0 k /F Do", res, &extra("<<>>"));
    assert_eq!(
        planned(&input, &rules).err().as_deref(),
        Some("parts.context")
    );
    // Form without own /Resources (brief S1-73-P3, D4): the name goes into the page's
    // /ExtGState (ISO 32000-2 §7.8.3); the form stream is edited, its dictionary is not.
    let input = page_with("1 0 0 0 k /F Do", res, &extra(""));
    let (out, _) = edited(&input, &rules);
    assert_eq!(data(&out, 10), wrapped);
    assert_eq!(gstates(&out, Doc::page_object(0)), ["G", "pdfe1"]);
    assert_eq!(form_keys(&out, 10), form_keys(&input, 10));
    checked(&out, &rules);
}

/// Names of the `/ExtGState` of object `number`'s `/Resources` (direct or by reference).
fn gstates(bytes: &[u8], number: u32) -> Vec<String> {
    let doc = open(bytes);
    let value = doc
        .value(ObjId::new(number, 0))
        .expect("object")
        .expect("exists");
    let resolve = |o: &ifpdf_model::Object| -> Option<ifpdf_model::Dict> {
        match o {
            ifpdf_model::Object::Ref(id) => doc.value(*id).ok()??.dict().cloned(),
            other => other.as_dict().cloned(),
        }
    };
    let names = value
        .dict()
        .and_then(|d| d.get(b"Resources"))
        .and_then(resolve)
        .and_then(|r| r.get(b"ExtGState").and_then(resolve));
    names.map_or_else(Vec::new, |d| {
        d.iter()
            .map(|(k, _)| String::from_utf8_lossy(k.as_bytes()).into_owned())
            .collect()
    })
}

/// Keys of the dictionary of stream `number` other than `/Length` and `/Filter`.
fn form_keys(bytes: &[u8], number: u32) -> Vec<String> {
    let doc = open(bytes);
    let value = doc
        .value(ObjId::new(number, 0))
        .expect("object")
        .expect("exists");
    let dict = value.dict().expect("dictionary");
    dict.iter()
        .map(|(k, _)| String::from_utf8_lossy(k.as_bytes()).into_owned())
        .filter(|k| !matches!(k.as_str(), "Length" | "Filter" | "DecodeParms"))
        .collect()
}

/// Every output of brief S1-73-P3 step 4: a second plan makes no edit; the standard run finds
/// for each name the same object as gs's caller chain (`form_resources_differs` 0); the gs
/// rule gives the same inks.
fn checked(out: &[u8], rules: &[Rule]) {
    settled(out, rules);
    let doc = open(out);
    for n in 1..=doc.page_count() {
        let page = doc.page(n).expect("page").expect("page reads");
        let standard = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("interpreter")
            .value;
        let outcome = standard.inks(&page).expect("inks");
        assert_eq!(outcome.form_resources_differs, 0, "page {n}");
        let mut gs = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("interpreter")
            .value;
        gs.set_form_resources_gs(true);
        assert_eq!(gs.inks(&page).expect("inks").inks, outcome.inks, "page {n}");
    }
}

/// Brief S1-73-P3, D4: a form without own `/Resources` reached by `Do` at any depth and an
/// annotation appearance get the new name in the page of the run; an appearance with own
/// `/Resources` calling such a form is a caller whose names are avoided. Paints in tiling pattern
/// cells and in a soft-mask group are never edited (S1-68 `design.md` §5, T7), so no
/// pattern-like or m-like edit exists.
#[test]
fn form_without_resources_names_in_page() {
    let rules = [rule(
        &[Side::PathFill],
        vec![cmyk(1.0, 0.0)],
        Some(true),
        None,
    )];
    let wrapped = "q /pdfe1 gs\n10 10 50 50 re f\nQ";
    let bare = (11, form(b"10 10 50 50 re f", "", ""));
    // One form on two pages: the same name in both page dictionaries, one stream edit.
    let res = "<</XObject <</F 11 0 R>>>>";
    let input = doc_of(
        &[("1 0 0 0 k /F Do", res), ("1 0 0 0 k /F Do", res)],
        std::slice::from_ref(&bare),
    )
    .bytes();
    let (out, plan) = edited(&input, &rules);
    assert_eq!(plan.report().streams, 1);
    assert_eq!(data(&out, 11), wrapped);
    for index in 0..2 {
        assert_eq!(gstates(&out, Doc::page_object(index)), ["pdfe1"]);
    }
    checked(&out, &rules);
    // n2-like: page -> F1 (own /Resources) -> F2 (none): the name in the page, F1 untouched.
    let f1 = |extra: &str| {
        (
            10,
            form(
                b"/F2 Do",
                &format!("<</XObject <</F2 11 0 R>>{extra}>>"),
                "",
            ),
        )
    };
    let input = page_with(
        "1 0 0 0 k /F1 Do",
        "<</XObject <</F1 10 0 R>>>>",
        &[f1(""), bare.clone()],
    );
    let (out, _) = edited(&input, &rules);
    assert_eq!(data(&out, 11), wrapped);
    assert_eq!(gstates(&out, Doc::page_object(0)), ["pdfe1"]);
    assert_eq!(raws(&out)[&10], raws(&input)[&10], "F1 untouched");
    checked(&out, &rules);
    // F1 already holds /pdfe1: the new name is another one.
    let input = page_with(
        "1 0 0 0 k /F1 Do",
        "<</XObject <</F1 10 0 R>>>>",
        &[f1(" /ExtGState <</pdfe1 <</CA 1>>>>"), bare.clone()],
    );
    let (out, _) = edited(&input, &rules);
    let names = gstates(&out, Doc::page_object(0));
    assert_eq!(names.len(), 1);
    assert_ne!(names[0], "pdfe1");
    assert!(data(&out, 11).starts_with(&format!("q /{} gs", names[0])));
    checked(&out, &rules);
    // a-like: annotation appearance without /Resources.
    let input = Doc::new(vec![
        Page::new(b"", "<<>>").extra(" /MediaBox [0 0 100 100] /Annots [20 0 R]"),
    ])
    .obj(
        20,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP <</N 11 0 R>>>>",
    )
    .obj(11, &form(b"1 0 0 0 k 10 10 50 50 re f", "", ""))
    .bytes();
    let (out, _) = edited(&input, &rules);
    assert!(data(&out, 11).contains(wrapped));
    assert_eq!(gstates(&out, Doc::page_object(0)), ["pdfe1"]);
    assert_eq!(form_keys(&out, 11), form_keys(&input, 11));
    checked(&out, &rules);
    // Appearance with own /Resources holding /pdfe1 calls F without /Resources: the appearance is a
    // caller, so the page's new name is another one; the appearance is untouched (diff review P3,
    // finding 1).
    let input = Doc::new(vec![
        Page::new(b"", "<<>>").extra(" /MediaBox [0 0 100 100] /Annots [20 0 R]"),
    ])
    .obj(
        20,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP <</N 12 0 R>>>>",
    )
    .obj(
        12,
        &form(
            b"1 0 0 0 k /F Do",
            "<</XObject <</F 11 0 R>> /ExtGState <</pdfe1 <</CA 1>>>>>>",
            "",
        ),
    )
    .obj(11, &form(b"10 10 50 50 re f", "", ""))
    .bytes();
    let (out, _) = edited(&input, &rules);
    let names = gstates(&out, Doc::page_object(0));
    assert_eq!(names.len(), 1);
    assert_ne!(names[0], "pdfe1");
    assert!(data(&out, 11).starts_with(&format!("q /{} gs", names[0])));
    assert_eq!(raws(&out)[&12], raws(&input)[&12], "appearance untouched");
    checked(&out, &rules);
}

/// Annotation appearance: the holder — its stream, the name — in its `/Resources`.
#[test]
fn annotation_appearance() {
    let body = b"/Y cs 1 scn 0 0 100 100 re f /X cs 1 scn 10 10 50 50 re f";
    let annot = |res: &str, body: &[u8]| {
        Doc::new(vec![
            Page::new(b"", "").extra(" /MediaBox [0 0 100 100] /Annots [20 0 R]"),
        ])
        .obj(
            20,
            b"<</Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP <</N 21 0 R>>>>",
        )
        .obj(21, &form(body, res, ""))
        .obj(devicen().0, &devicen().1)
        .bytes()
    };
    let input = annot(&format!("<<{}>>", seps()), body);
    let twin = annot(
        &format!("<<{} /ExtGState <</T <</op true>>>>>>", seps()),
        b"/Y cs 1 scn 0 0 100 100 re f /X cs 1 scn q /T gs 10 10 50 50 re f Q",
    );
    let rules = [rule(
        &[Side::PathFill],
        vec![colorant("X", None)],
        Some(true),
        None,
    )];
    let (out, _) = edited(&input, &rules);
    assert_eq!(
        data(&out, 21),
        "/Y cs 1 scn 0 0 100 100 re f /X cs 1 scn q /pdfe1 gs\n10 10 50 50 re f\nQ"
    );
    assert_eq!(plates(&out), plates(&twin));
    assert_ne!(plates(&out), plates(&input));
    settled(&out, &rules);
    dump("annotation", &input, &out, &twin);
}

/// A Type 3 font (object 10) with the glyph `a` — object 11, the font resources `res`.
fn type3(glyph: &[u8], res: &str) -> Vec<(u32, Vec<u8>)> {
    type3_at(10, glyph, res)
}

/// A Type 3 font — object `font`, the glyph — `font + 1`.
fn type3_at(font: u32, glyph: &[u8], res: &str) -> Vec<(u32, Vec<u8>)> {
    let res = if res.is_empty() {
        String::new()
    } else {
        format!(" /Resources {res}")
    };
    let dict = format!(
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a {} 0 R>> \
         /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 \
         /LastChar 97 /Widths [1000]{res}>>",
        font + 1
    );
    vec![(font, dict.into_bytes()), (font + 1, stream("", glyph))]
}

/// Type 3: `d0` with its own colour, `d1` with `gs` inside, refusals of `d0` with `/OP` and `d1`
/// with a stroke, `Tr` 3 and `Tr` 7.
#[test]
fn type3_cases() {
    let show = |render: u8, glyph: &[u8], res: &str| {
        page_with(
            &format!("BT /F 20 Tf {render} Tr 1 0 0 0 k 10 10 Td (a) Tj ET"),
            "<</Font <</F 10 0 R>>>>",
            &type3(glyph, res),
        )
    };
    let edited_show = |render: u8| {
        format!("BT /F 20 Tf {render} Tr 1 0 0 0 k 10 10 Td /pdfe1 gs\n(a) Tj\n/pdfe2 gs ET")
    };
    let yellow = components(
        Family::DeviceCmyk,
        &[[0.0, 0.0], [0.0, 0.0], [1.0, 1.0], [0.0, 0.0]],
    );
    let by = |color: ColorTest| [rule(&[Side::TextFill], vec![color], Some(true), None)];
    // d0 with its own colour: the part is of the glyph colours, not of the show.
    let d0 = show(0, b"1000 0 d0 0 0 1 0 k 0 0 1000 1000 re f", "");
    let (out, _) = edited(&d0, &by(yellow.clone()));
    assert_eq!(data(&out, 4), edited_show(0));
    assert!(planned(&d0, &by(cmyk(1.0, 0.0))).expect("plan").is_empty());
    // d1 with gs inside: the colour and op are of the show (T6), the gs of the glyph does not
    // interfere.
    let gs = "<</ExtGState <</G <</op false>>>>>>";
    let d1 = show(0, b"1000 0 0 0 1000 1000 d1 /G gs 0 0 1000 1000 re f", gs);
    let (out, _) = edited(&d1, &by(cmyk(1.0, 0.0)));
    assert_eq!(data(&out, 4), edited_show(0));
    // d0 with /OP in the glyph and a stroke in a d1 glyph — refusal.
    let op = "<</ExtGState <</G <</OP true>>>>>>";
    let d0_op = show(0, b"1000 0 d0 /G gs 0 0 1000 1000 re f", op);
    let any = [rule(&[Side::TextFill], Vec::new(), Some(true), None)];
    assert_eq!(
        planned(&d0_op, &any).err().as_deref(),
        Some("parts.context")
    );
    let d1_stroke = show(0, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re S", "");
    assert_eq!(
        planned(&d1_stroke, &any).err().as_deref(),
        Some("parts.context")
    );
    // Tr 3: the glyph is not painted — hidden; Tr 7 — parts.
    let glyph = b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f";
    let hidden = planned(&show(3, glyph, ""), &any).expect("plan");
    assert!(hidden.is_empty());
    assert_eq!((hidden.report().hidden, hidden.report().parts), (1, 0));
    let clip = show(7, glyph, "");
    let (out, _) = edited(&clip, &any);
    assert_eq!(data(&out, 4), edited_show(7));
}

/// A tiling cell — neither edits nor refusal (T7); a shading pattern with its own `/ExtGState` —
/// `parts.pattern`, without overprint keys — an edit.
#[test]
fn tiling_cell_and_shading_pattern() {
    let tiling = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
         /Resources <<>>",
        b"1 0 0 0 k 0 0 5 5 re f",
    );
    let shading = |gs: &str| {
        format!(
            "<</PatternType 2 /Shading <</ShadingType 2 /ColorSpace /DeviceCMYK \
             /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [1 0 0 0] /N 1>>>> /ExtGState <<{gs}>>>>"
        )
        .into_bytes()
    };
    let res = "<</Pattern <</P 10 0 R /S 11 0 R>>>>";
    let all = [rule(
        &[
            Side::PathFill,
            Side::PathStroke,
            Side::TextFill,
            Side::TextStroke,
            Side::Image,
            Side::Stencil,
            Side::Shading,
        ],
        Vec::new(),
        Some(true),
        None,
    )];
    let cell = page_with(
        "/Pattern cs /P scn 0 0 100 100 re f",
        res,
        &[(10, tiling.clone()), (11, shading(""))],
    );
    let plan = planned(&cell, &all).expect("plan");
    assert!(plan.is_empty());
    assert!(plan.report().cells >= 2, "{:?}", plan.report());
    assert_eq!(plan.report().parts, 0);
    let fill = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let own = page_with(
        "/Pattern cs /S scn 0 0 100 100 re f",
        res,
        &[(10, tiling.clone()), (11, shading("/op false"))],
    );
    assert_eq!(planned(&own, &fill).err().as_deref(), Some("parts.pattern"));
    let plain = page_with(
        "/Pattern cs /S scn 0 0 100 100 re f",
        res,
        &[(10, tiling), (11, shading("/LW 1"))],
    );
    let (out, _) = edited(&plain, &fill);
    assert_eq!(
        data(&out, 4),
        "/Pattern cs /S scn q /pdfe1 gs\n0 0 100 100 re f\nQ"
    );
}

/// Shared `OPM` of `B`: the other side in DeviceCMYK under overprint — refusal; in Separation — an
/// edit.
#[test]
fn shared_mode() {
    let res = format!("<<{} /ExtGState <</G <</OP true>>>>>>", seps());
    let mut mode = rule(&[Side::PathFill], Vec::new(), None, Some(1));
    mode.select.layers = Layers::All;
    let rules = [mode];
    let cmyk_stroke = page("/G gs 1 0 0 0 k 0 1 0 0 K 10 10 50 50 re B", &res);
    let extra = [devicen()];
    let cmyk_stroke = {
        let _ = cmyk_stroke;
        page_with("/G gs 1 0 0 0 k 0 1 0 0 K 10 10 50 50 re B", &res, &extra)
    };
    assert_eq!(
        planned(&cmyk_stroke, &rules).err().as_deref(),
        Some("parts.shared_mode")
    );
    let sep_stroke = page_with("/G gs 1 0 0 0 k /X CS 1 SCN 10 10 50 50 re B", &res, &extra);
    let (out, _) = edited(&sep_stroke, &rules);
    assert_eq!(
        data(&out, 4),
        "/G gs 1 0 0 0 k /X CS 1 SCN q /pdfe1 gs\n10 10 50 50 re B\nQ"
    );
    assert_eq!(states(&sep_stroke, &out), [(None, None, Some(1))]);
    settled(&out, &rules);
}

/// The input `ExtGState` with `/OP` without `/op` sets the fill too (T1): the fill is already under
/// overprint.
#[test]
fn input_op_without_fill_key() {
    let res = "<</ExtGState <</G <</OP true>>>>>>";
    let input = page("/G gs 1 0 0 0 k 10 10 50 50 re f", res);
    let on = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let plan = planned(&input, &on).expect("plan");
    assert!(plan.is_empty());
    assert_eq!(count(&plan, 0, Side::PathFill), (1, 0, 1));
    let off = [rule(&[Side::PathFill], Vec::new(), Some(false), None)];
    let (out, _) = edited(&input, &off);
    assert_eq!(
        data(&out, 4),
        "/G gs 1 0 0 0 k q /pdfe1 gs\n10 10 50 50 re f\nQ"
    );
    assert_eq!(states(&input, &out), [(None, Some(false), None)]);
    settled(&out, &off);
}

/// A hidden `BDC`: at `Visible` — to `hidden`, at `All` — selected (T4); a form under a disabled
/// `/OC` — `unreached`.
#[test]
fn hidden_content() {
    let ocg = b"<</Type /OCG /Name (L)>>".to_vec();
    let bytes = |content: &str| {
        doc_of(
            &[(
                content,
                "<</Properties <</L 40 0 R>> /XObject <</F 10 0 R>>>>",
            )],
            &[
                (40, ocg.clone()),
                (
                    10,
                    form(b"1 0 0 0 k 10 10 50 50 re f", "<<>>", " /OC 40 0 R"),
                ),
            ],
        )
        .catalog(" /OCProperties <</OCGs [40 0 R] /D <</OFF [40 0 R]>>>>")
        .bytes()
    };
    let marked = bytes("/OC /L BDC 1 0 0 0 k 10 10 50 50 re f EMC");
    let visible = [rule_in(
        Layers::Visible,
        &[Side::PathFill],
        Vec::new(),
        true,
    )];
    let plan = planned(&marked, &visible).expect("plan");
    assert!(plan.is_empty());
    assert_eq!(plan.report().hidden, 1);
    let all = [rule_in(Layers::All, &[Side::PathFill], Vec::new(), true)];
    let (out, _) = edited(&marked, &all);
    assert_eq!(
        data(&out, 4),
        "/OC /L BDC 1 0 0 0 k q /pdfe1 gs\n10 10 50 50 re f\nQ EMC"
    );
    let off = planned(&bytes("/F Do"), &all).expect("plan");
    assert!(off.is_empty());
    assert_eq!((off.report().unreached, off.report().parts), (1, 0));
}

/// Shared `/Contents` of two pages: one edit, the name — in both; a place across the boundary of
/// `/Contents` parts — an insertion with a return.
#[test]
fn shared_and_split_contents() {
    let rules = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let shared = doc_of(
        &[
            ("1 0 0 0 k 10 10 50 50 re f", ""),
            ("", "<</ExtGState <</G <</LW 1>>>>>>"),
        ],
        &[(
            5,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] \
              /Resources <</ExtGState <</G <</LW 1>>>>>> /Contents 4 0 R>>"
                .to_vec(),
        )],
    )
    .bytes();
    let (out, plan) = edited(&shared, &rules);
    assert_eq!(data(&out, 4), "1 0 0 0 k q /pdfe1 gs\n10 10 50 50 re f\nQ");
    assert_eq!(count(&plan, 0, Side::PathFill), (2, 2, 0));
    assert_eq!(plan.report().new_states, 1);
    settled(&out, &rules);
    let split = doc_of(
        &[("1 0 0 0 k 10 10 50 50 re", "")],
        &[
            (
                3,
                b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents [4 0 R 20 0 R]>>"
                    .to_vec(),
            ),
            (20, stream("", b"f")),
        ],
    )
    .bytes();
    let (out, _) = edited(&split, &rules);
    assert_eq!(data(&out, 4), "1 0 0 0 k /pdfe1 gs\n10 10 50 50 re");
    assert_eq!(data(&out, 20), "f\n/pdfe2 gs");
    settled(&out, &rules);
}

/// `/Resources` of a page: inherited, indirect shared by two pages (an edit in place, one name),
/// direct with an indirect `/ExtGState`; `pdfe1` in the input — the next name.
#[test]
fn page_resource_holders() {
    let rules = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let body = "1 0 0 0 k 10 10 50 50 re f";
    let wrapped = |n: u32| format!("1 0 0 0 k q /pdfe{n} gs\n10 10 50 50 re f\nQ");
    let has = |out: &[u8], number: u32, name: &str| {
        let raw = raws(out).remove(&number).expect("object");
        raw.windows(name.len()).any(|w| w == name.as_bytes())
    };
    // Inherited.
    let inherited = doc_of(&[(body, "")], &[])
        .pages_extra(" /Resources <</ExtGState <</G <</LW 1>>>>>>")
        .bytes();
    let (out, _) = edited(&inherited, &rules);
    assert_eq!(data(&out, 4), wrapped(1));
    settled(&out, &rules);
    // Indirect shared.
    let common = doc_of(
        &[(body, "50 0 R"), (body, "50 0 R")],
        &[(50, b"<</ExtGState <</G <</LW 1>>>>>>".to_vec())],
    )
    .bytes();
    let (out, plan) = edited(&common, &rules);
    assert_eq!((data(&out, 4), data(&out, 6)), (wrapped(1), wrapped(1)));
    assert!(has(&out, 50, "/pdfe1"));
    assert_eq!(plan.report().new_states, 1);
    settled(&out, &rules);
    // Direct with an indirect /ExtGState.
    let split = doc_of(
        &[(body, "<</ExtGState 52 0 R>>")],
        &[(52, b"<</G <</LW 1>>>>".to_vec())],
    )
    .bytes();
    let (out, _) = edited(&split, &rules);
    assert!(has(&out, 52, "/pdfe1"));
    settled(&out, &rules);
    // pdfe1 is already taken.
    let taken = page(body, "<</ExtGState <</pdfe1 <</LW 1>>>>>>");
    let (out, _) = edited(&taken, &rules);
    assert_eq!(data(&out, 4), wrapped(2));
    settled(&out, &rules);
}

/// `Family(DeviceCMYK)` does not select DeviceCMYK under `/DefaultCMYK` (T10).
#[test]
fn default_cmyk() {
    let icc = common::Icc::v4().bytes(&[]);
    let input = page_with(
        "1 0 0 0 k 10 10 50 50 re f",
        "<</ColorSpace <</DefaultCMYK [/ICCBased 60 0 R]>>>>",
        &[(60, stream("/N 4 /Alternate /DeviceCMYK", &icc))],
    );
    let by = |family: Family| [fill(vec![ColorTest::Family(family)])];
    assert!(
        planned(&input, &by(Family::DeviceCmyk))
            .expect("plan")
            .is_empty()
    );
    let plan = planned(&input, &by(Family::IccBased)).expect("plan");
    assert_eq!(count(&plan, 0, Side::PathFill), (1, 1, 0));
}

/// `Colorant`: Separation, DeviceN, `alone`, an image without an interval.
#[test]
fn colorant_tests() {
    let res = format!("<<{} /XObject <</Im 10 0 R>>>>", seps());
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {} \
             /BitsPerComponent 8",
            sep("X")
        ),
        b"A",
    );
    let input = page_with(
        "/X cs 0.5 scn 0 0 10 10 re f /N cs 0.5 0 scn 20 0 10 10 re f \
         /N cs 0.5 0.5 scn 40 0 10 10 re f q 10 0 0 10 60 0 cm /Im Do Q",
        &res,
        &[(10, image), devicen()],
    );
    let selected = |side: Side, name: &str, range: Option<[f32; 2]>, alone: bool| {
        let test = ColorTest::Colorant {
            name: name.into(),
            range,
            alone,
        };
        let plan = planned(&input, &[rule(&[side], vec![test], Some(true), None)]).expect("plan");
        count(&plan, 0, side).0
    };
    assert_eq!(selected(Side::PathFill, "X", Some([0.5, 0.5]), false), 3);
    assert_eq!(selected(Side::PathFill, "X", Some([0.5, 0.5]), true), 2);
    assert_eq!(selected(Side::PathFill, "X", Some([0.6, 1.0]), false), 0);
    assert_eq!(selected(Side::PathFill, "Y", None, false), 2);
    assert_eq!(selected(Side::PathFill, "Y", None, true), 0);
    assert_eq!(selected(Side::Image, "X", None, false), 1);
    assert_eq!(selected(Side::Image, "X", None, true), 1);
    assert_eq!(selected(Side::Image, "X", Some([0.0, 1.0]), false), 0);
}

/// Pairs for comparison with gs (`method/s168_twins.py`, E1, E2, E5, E6): with
/// `S168_TWINS=<directory>` the input, the mechanism's output and the twin with the overprint
/// written by hand are written.
fn dump(name: &str, input: &[u8], out: &[u8], twin: &[u8]) {
    let Some(dir) = std::env::var_os("S168_TWINS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    for (kind, bytes) in [("in", input), ("out", out), ("twin", twin)] {
        std::fs::write(dir.join(format!("{name}.{kind}.pdf")), bytes).expect("writing the pair");
    }
}

/// Twins on spot inks: background Y without overprint, object X; the rule selects X. The plates of
/// our own renderer of the output equal the twin and differ from the input (the overprint is
/// visible).
#[test]
fn twins_on_spots() {
    let res = format!(
        "<<{} /XObject <</Im 12 0 R /F 13 0 R>> /Font <</F3 10 0 R /F4 14 0 R>> \
         /ExtGState <</T <</op true>> /R <</op false>>>>>>",
        seps()
    );
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {} \
             /BitsPerComponent 8",
            sep("X")
        ),
        b"\xff",
    );
    let form_body = |body: &str| form(body.as_bytes(), &format!("<<{}>>", seps()), "");
    let mut extra = type3(
        b"1000 0 0 0 1000 1000 d1 /G gs 0 0 1000 1000 re f",
        "<</ExtGState <</G <</op false>>>>>>",
    );
    extra.extend(type3_at(
        14,
        b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f",
        "",
    ));
    extra.push((12, image));
    extra.push(devicen());
    let bg = "/Y cs 1 scn 0 0 100 100 re f ";
    let x = vec![colorant("X", None)];
    let cases: [(&str, &str, &str, &str, Side); 6] = [
        (
            "wrap_fill",
            "/X cs 1 scn 10 10 50 50 re f",
            "/X cs 1 scn q /T gs 10 10 50 50 re f Q",
            "/X cs 1 scn 10 10 50 50 re f",
            Side::PathFill,
        ),
        (
            "clip_insert",
            "/X cs 1 scn 10 10 50 50 re W f 1 0 0 0 k 20 20 10 10 re f",
            "/X cs 1 scn /T gs 10 10 50 50 re W f /R gs 1 0 0 0 k 20 20 10 10 re f",
            "",
            Side::PathFill,
        ),
        (
            "type3_d1",
            "BT /F4 30 Tf /X cs 1 scn 10 10 Td (a) Tj ET",
            "BT /F4 30 Tf /X cs 1 scn 10 10 Td /T gs (a) Tj /R gs ET",
            "",
            Side::TextFill,
        ),
        (
            "type3_d1_gs",
            "BT /F3 30 Tf /X cs 1 scn 10 10 Td (a) Tj ET",
            "BT /F3 30 Tf /X cs 1 scn 10 10 Td /T gs (a) Tj /R gs ET",
            "",
            Side::TextFill,
        ),
        (
            "image",
            "q 50 0 0 50 10 10 cm /Im Do Q",
            "q 50 0 0 50 10 10 cm q /T gs /Im Do Q Q",
            "",
            Side::Image,
        ),
        (
            "form",
            "/F Do",
            "/F Do",
            "/X cs 1 scn 10 10 50 50 re f",
            Side::PathFill,
        ),
    ];
    for (name, content, twin_content, body, side) in cases {
        let mut objects = extra.clone();
        let mut twin_objects = extra.clone();
        if name == "form" {
            objects.push((13, form_body(body)));
            twin_objects.push((
                13,
                form(
                    b"/X cs 1 scn q /T gs 10 10 50 50 re f Q",
                    &format!("<<{} /ExtGState <</T <</op true>>>>>>", seps()),
                    "",
                ),
            ));
        }
        let input = page_with(&format!("{bg}{content}"), &res, &objects);
        let twin = page_with(&format!("{bg}{twin_content}"), &res, &twin_objects);
        let rules = [rule(&[side], x.clone(), Some(true), None)];
        let (out, _) = edited(&input, &rules);
        assert!(plates(&out) == plates(&twin), "{name}: output and twin");
        // Our own renderer applies `gs` inside a `d1` glyph (gs — not, E6): the overprint of this
        // glyph is visible only with gs (`method/s168_twins.py`).
        if name != "type3_d1_gs" {
            assert!(
                plates(&out) != plates(&input),
                "{name}: the overprint is not visible"
            );
        }
        settled(&out, &rules);
        dump(name, &input, &out, &twin);
    }
}

// --- Bombs (Check 5) -----------------------------------------------------------------

/// Nested forms with repeats: each calls the next twice, 2⁴⁰ executions of the leaf — `pdf.limit`
/// (the interpreter limit — 2²⁸ operators with repeats) in time, without hanging. The leaf — one
/// painting and 4,000 cheap operators: up to the limit about 2¹⁶ executions of the leaf. The time
/// is the interpreter's (2²⁸ operators): in `--release` about 30 s, in a debug build longer than a
/// minute, so only `cargo test --release -p ifpdf-inks --test parts -- --ignored`
/// (`measurements.md`).
#[test]
#[ignore]
fn bomb_nested_forms() {
    let depth = 40u32;
    let leaf = format!("1 0 0 0 k 0 0 1 1 re f{}", " 1 w".repeat(4000));
    let mut extra = Vec::new();
    for level in 0..depth {
        let number = 10 + level;
        let (body, res) = if level + 1 == depth {
            (leaf.clone(), "<<>>".to_string())
        } else {
            (
                "/A Do /A Do".to_string(),
                format!("<</XObject <</A {} 0 R>>>>", number + 1),
            )
        };
        extra.push((number, form(body.as_bytes(), &res, "")));
    }
    let input = page_with("/A Do", "<</XObject <</A 10 0 R>>>>", &extra);
    let rules = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let start = std::time::Instant::now();
    let result = support::within(60, move || planned(&input, &rules).err());
    eprintln!("bomb_nested_forms: {:?}", start.elapsed());
    assert_eq!(result.as_deref(), Some("pdf.limit"));
}

/// Work of the rules — different keys × rules: 40,000 keys × 1,024 rules > 2²⁵ — `pdf.limit`; the
/// same rules on 1,000 keys — a plan.
#[test]
fn bomb_keys_by_rules() {
    let content = |keys: usize| {
        let mut text = String::new();
        for i in 0..keys {
            text.push_str(&format!("{:.5} g 0 0 1 1 re f\n", i as f64 / 100_000.0));
        }
        page(&text, "")
    };
    let rules = vec![rule(&[Side::PathFill], Vec::new(), Some(true), None); 1024];
    let small = content(1_000);
    let few = rules.clone();
    let plan = support::within(60, move || planned(&small, &few).map(|p| p.report().keys));
    assert_eq!(plan, Ok(1_000));
    let big = content(40_000);
    let result = support::within(60, move || planned(&big, &rules).err());
    assert_eq!(result.as_deref(), Some("pdf.limit"));
}

/// 1,025 rules — `parts.invalid` at the plan, before the pass.
#[test]
fn too_many_rules_in_plan() {
    let rules = vec![rule(&[Side::PathFill], Vec::new(), Some(true), None); 1025];
    let input = page("1 0 0 0 k 0 0 1 1 re f", "");
    assert_eq!(
        planned(&input, &rules).err().as_deref(),
        Some("parts.invalid")
    );
}

// --- Diff review of P1: rules of the brief that the mutation did not break -------------

/// All sides.
const ALL_SIDES: [Side; 7] = [
    Side::PathFill,
    Side::PathStroke,
    Side::TextFill,
    Side::TextStroke,
    Side::Image,
    Side::Stencil,
    Side::Shading,
];

/// An insertion with a return at a stroke with `W`: `/OP` is written together with the `/op` of the
/// former value (Table 57: `/OP` without `/op` sets `op` too, and the return resets it). A
/// neighbouring fill after the edit of the stroke — under the same overprint as in the input.
#[test]
fn insert_writes_op_with_fill_key() {
    let input = page(
        "/A gs 1 0 0 0 K 0 1 0 0 k 5 5 10 10 re W S 20 20 10 10 re f",
        "<</ExtGState <</A <</op true>>>>>>",
    );
    let fills = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let before = planned(&input, &fills).expect("input plan");
    assert!(
        before.is_empty(),
        "the input fill is already under overprint"
    );
    let stroke = [rule(&[Side::PathStroke], Vec::new(), Some(true), None)];
    let (out, plan) = edited(&input, &stroke);
    assert_eq!(count(&plan, 0, Side::PathStroke), (1, 1, 0));
    // Insertion: `OP true` with the former `op true`; return: the former `OP false`, `op true`.
    let mut written = states(&input, &out);
    written.sort();
    assert_eq!(
        written,
        [
            (Some(false), Some(true), None),
            (Some(true), Some(true), None)
        ]
    );
    settled(&out, &stroke);
    let after = planned(&out, &fills).expect("output plan");
    assert!(after.is_empty(), "the fill lost the input op");
    assert_eq!(
        count(&after, 0, Side::PathFill),
        count(&before, 0, Side::PathFill)
    );
}

/// Paintings of a soft mask group are not parts (`masks`): a rule for all sides does not select
/// them.
#[test]
fn soft_mask_paints_not_parts() {
    let input = page_with(
        "/M gs",
        "<</ExtGState <</M <</SMask <</S /Luminosity /G 10 0 R>>>>>>>>",
        &[(
            10,
            form(
                b"1 g 0 0 100 100 re f",
                "<<>>",
                " /Group <</S /Transparency /CS /DeviceGray>>",
            ),
        )],
    );
    let all = [rule(&ALL_SIDES, Vec::new(), Some(true), None)];
    let plan = planned(&input, &all).expect("plan");
    assert!(plan.is_empty());
    assert!(plan.report().masks >= 1);
    assert_eq!(plan.report().parts, 0);
}

/// A place with a common start and different ends in different executions — `parts.context`:
/// `/Contents [A B]` and `[A C]`, a path started in A and painted in B or C. With the same ends
/// (`[A B]` in both) — an edit.
#[test]
fn place_ends_differ() {
    let page_at = |contents: &str| {
        format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents [{contents}]>>")
            .into_bytes()
    };
    let doc = |second: &str| {
        doc_of(
            &[("1 0 0 0 k 10 10 50 50 re", ""), ("", "")],
            &[
                (3, page_at("4 0 R 20 0 R")),
                (5, page_at(second)),
                (20, stream("", b"f")),
                (21, stream("", b"f")),
            ],
        )
        .bytes()
    };
    let rules = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    let same = planned(&doc("4 0 R 20 0 R"), &rules).expect("plan");
    assert!(!same.is_empty());
    assert_eq!(
        planned(&doc("4 0 R 21 0 R"), &rules).err().as_deref(),
        Some("parts.context")
    );
}

/// A Type 3 show under a disabled `BDC` (`visible == false`): its glyphs are not executed in
/// printing — `unreached`, no parts, no refusal even at `Layers::All`. The same show without `BDC`
/// — one part.
#[test]
fn hidden_type3_show_unreached() {
    let mut extra = type3(b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f", "");
    extra.push((40, b"<</Type /OCG /Name (L)>>".to_vec()));
    let show = "BT /F 20 Tf 1 0 0 0 k 10 10 Td (a) Tj ET";
    let bytes = |content: &str| {
        doc_of(
            &[(content, "<</Font <</F 10 0 R>> /Properties <</L 40 0 R>>>>")],
            &extra,
        )
        .catalog(" /OCProperties <</OCGs [40 0 R] /D <</OFF [40 0 R]>>>>")
        .bytes()
    };
    let all = [rule_in(Layers::All, &[Side::TextFill], Vec::new(), true)];
    let open = planned(&bytes(show), &all).expect("plan");
    assert_eq!((open.report().unreached, open.report().parts), (0, 1));
    let hidden = planned(&bytes(&format!("/OC /L BDC {show} EMC")), &all).expect("plan");
    assert!(hidden.is_empty());
    assert_eq!((hidden.report().unreached, hidden.report().parts), (1, 0));
}

/// A form on a page and in a soft mask group (`/SMask` of a `gs` dictionary), in a cell of a
/// coloured and an uncoloured tiling pattern: the executions of its place in the mask and the cell
/// are unselected, an overprint edit — `parts.context` (`design.md` §5, T7); `masks` and `cells` —
/// as before.
#[test]
fn place_also_in_mask_or_cell() {
    let f = form(b"0 0 10 10 re f", "<<>>", "");
    let calls = "<</XObject <</F 11 0 R>>>>";
    let tiling = |paint: u8| {
        stream(
            &format!(
                "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 /Resources {calls}"
            ),
            b"/F Do",
        )
    };
    let res = "<</XObject <</F 11 0 R>> /ExtGState <</M <</SMask <</S /Luminosity /G 10 0 R>>>>>> \
               /Pattern <</P 12 0 R /U 13 0 R>> /ColorSpace <</PG [/Pattern /DeviceGray]>>>>";
    let extra = [
        (
            10,
            form(
                b"/F Do",
                calls,
                " /Group <</S /Transparency /CS /DeviceGray>>",
            ),
        ),
        (11, f),
        (12, tiling(1)),
        (13, tiling(2)),
    ];
    let fill = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    // (content, masks, cells): painting of the form in a mask or cell and the side of a pattern
    // fill.
    let cases = [
        ("q /M gs Q /F Do", 1, 0),
        ("q /Pattern cs /P scn 0 0 100 100 re f Q /F Do", 0, 2),
        ("q /PG cs 0.5 /U scn 0 0 100 100 re f Q /F Do", 0, 2),
    ];
    for (content, masks, cells) in cases {
        let input = page_with(content, res, &extra);
        assert_eq!(
            planned(&input, &fill).err().as_deref(),
            Some("parts.context"),
            "{content}"
        );
        // Without an edit of the place of the form — the same numbers of the mask and the cell.
        let keep = [rule(&[Side::PathFill], Vec::new(), Some(false), None)];
        let plan = planned(&input, &keep).expect("plan");
        assert!(plan.is_empty(), "{content}");
        assert_eq!(
            (
                plan.report().masks,
                plan.report().cells,
                plan.report().parts
            ),
            (masks, cells, 1),
            "{content}"
        );
    }
}

/// `unreached` — by the next event after the `Do` of a form (`design.md` §7): an executed form (`q
/// /F Do Q`, two calls) — 0; a form with a zero `/BBox` (the interpreter does not paint it) — 1.
#[test]
fn executed_form_not_unreached() {
    let res = "<</XObject <</F 10 0 R /Z 11 0 R>>>>";
    let extra = [
        (10, form(b"0 0 10 10 re f", "<<>>", "")),
        (
            11,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 0 100] /Resources <<>>",
                b"0 0 10 10 re f",
            ),
        ),
    ];
    let fill = [rule(&[Side::PathFill], Vec::new(), Some(true), None)];
    for (content, unreached, parts) in [
        ("q /F Do Q", 0, 1),
        ("/F Do /F Do", 0, 2),
        ("q /F Do Q 0 0 5 5 re f", 0, 2),
        ("/Z Do", 1, 0),
        ("q /Z Do Q /F Do", 1, 1),
    ] {
        let plan = planned(&page_with(content, res, &extra), &fill).expect("plan");
        assert_eq!(
            (plan.report().unreached, plan.report().parts),
            (unreached, parts),
            "{content}"
        );
    }
}
