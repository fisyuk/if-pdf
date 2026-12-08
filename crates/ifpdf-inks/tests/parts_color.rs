//! Edit of the colour of parts (brief S1-68, P2): the check of the rules (`parts.invalid`), then
//! the synthetics of Check 1.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, sep as sep_array};
use ifpdf_inks::Limits;
use ifpdf_inks::parts::{
    Change, ColorTest, Definition, Family, Layers, NewColor, PartsPlan, Rule, Select, Side, Tint,
    apply, check, plan,
};
use ifpdf_model::{EditOptions, ObjId, SaveOptions};
use support::{open, plates};

fn rule(sides: &[Side], color: Option<NewColor>) -> Rule {
    let select = Select::new(sides.iter().copied().collect(), Layers::All);
    let mut change = Change::default();
    change.color = color;
    Rule { select, change }
}

fn code(rules: &[Rule]) -> Option<String> {
    check(rules).err().map(|error| error.code.into_owned())
}

fn invalid(rules: &[Rule]) -> bool {
    code(rules).as_deref() == Some("parts.invalid")
}

fn sep(name: &str, definition: Definition, tint: Tint) -> NewColor {
    NewColor::Separation {
        name: name.to_string(),
        definition,
        tint,
    }
}

fn new(alternate: [f32; 4]) -> Definition {
    Definition::New { alternate }
}

// --- Check of the rules ------------------------------------------------------------------

#[test]
fn check_empty_change() {
    assert!(invalid(&[rule(&[Side::PathFill], None)]));
    assert_eq!(
        code(&[rule(&[Side::PathFill], Some(NewColor::Gray(0.5)))]),
        None
    );
}

#[test]
fn check_numbers() {
    let fill = |color| [rule(&[Side::PathFill], Some(color))];
    for v in [f32::NAN, -0.1, 1.5, f32::INFINITY] {
        assert!(invalid(&fill(NewColor::Gray(v))), "grey {v}");
        assert!(
            invalid(&fill(NewColor::Cmyk([0.0, 0.0, v, 0.0]))),
            "CMYK {v}"
        );
        assert!(
            invalid(&fill(sep("X", Definition::Existing, Tint::Value(v)))),
            "tone {v}"
        );
        assert!(
            invalid(&fill(sep("X", new([0.0, v, 0.0, 0.0]), Tint::Same))),
            "alternate {v}"
        );
    }
    for v in [-0.0, 0.0, 1.0, 0.0018984973] {
        assert_eq!(code(&fill(NewColor::Gray(v))), None, "grey {v}");
        assert_eq!(
            code(&fill(sep("X", new([v, 0.0, 0.0, 1.0]), Tint::Value(v)))),
            None
        );
    }
    assert_eq!(code(&fill(NewColor::CmykFromGray)), None);
}

#[test]
fn check_new_color_name() {
    let fill = |name: &str| {
        [rule(
            &[Side::PathFill],
            Some(sep(name, Definition::Existing, Tint::Same)),
        )]
    };
    assert!(invalid(&fill("")));
    assert!(invalid(&fill("X\0Y")));
    assert!(invalid(&fill(&"X".repeat(128))));
    assert_eq!(code(&fill(&"X".repeat(127))), None);
    assert_eq!(code(&fill("X Y")), None);
}

#[test]
fn check_color_on_images_and_shadings() {
    let gray = Some(NewColor::Gray(0.0));
    assert!(invalid(&[rule(
        &[Side::PathFill, Side::Image],
        gray.clone()
    )]));
    assert!(invalid(&[rule(&[Side::Shading], gray.clone())]));
    assert_eq!(
        code(&[rule(
            &[
                Side::PathFill,
                Side::PathStroke,
                Side::TextFill,
                Side::TextStroke,
                Side::Stencil
            ],
            gray
        )]),
        None
    );
    // Overprint of images is still edited.
    let mut overprint = rule(&[Side::Image, Side::Shading], None);
    overprint.change.overprint = Some(true);
    assert_eq!(code(&[overprint]), None);
}

#[test]
fn check_two_new_of_one_name() {
    let one = rule(
        &[Side::PathFill],
        Some(sep("X", new([0.0, 0.0, 0.0, 1.0]), Tint::Same)),
    );
    let same = rule(
        &[Side::PathStroke],
        Some(sep("X", new([0.0, 0.0, 0.0, 1.0]), Tint::Value(1.0))),
    );
    let zero = rule(
        &[Side::PathStroke],
        Some(sep("X", new([-0.0, 0.0, 0.0, 1.0]), Tint::Same)),
    );
    let other = rule(
        &[Side::PathStroke],
        Some(sep("X", new([0.0, 1.0, 0.0, 1.0]), Tint::Same)),
    );
    let named = rule(
        &[Side::PathStroke],
        Some(sep("Y", new([0.0, 1.0, 0.0, 1.0]), Tint::Same)),
    );
    assert_eq!(code(&[one.clone(), same, zero, named]), None);
    assert!(invalid(&[one, other]));
}

#[test]
fn new_color_json() {
    let text = r#"[
        {"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"color": {"gray": 0.5}}},
        {"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"color": {"cmyk": [0, 0, 0, 1]}}},
        {"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"color": "cmyk_from_gray"}},
        {"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"color":
            {"separation": {"name": "X", "definition": "existing", "tint": "same"}}}},
        {"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"overprint": true, "color":
            {"separation": {"name": "Y", "definition": {"new": {"alternate": [0, 1, 0, 0]}},
             "tint": {"value": 1}}}}}
    ]"#;
    let rules: Vec<Rule> = serde_json::from_str(text).expect("JSON");
    assert_eq!(rules[0].change.color, Some(NewColor::Gray(0.5)));
    assert_eq!(
        rules[1].change.color,
        Some(NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]))
    );
    assert_eq!(rules[2].change.color, Some(NewColor::CmykFromGray));
    assert_eq!(
        rules[3].change.color,
        Some(sep("X", Definition::Existing, Tint::Same))
    );
    assert_eq!(
        rules[4].change.color,
        Some(sep("Y", new([0.0, 1.0, 0.0, 0.0]), Tint::Value(1.0)))
    );
    assert_eq!(rules[4].change.overprint, Some(true));
    assert_eq!(code(&rules), None);
    let back: Vec<Rule> =
        serde_json::from_str(&serde_json::to_string(&rules).expect("entry")).expect("reading");
    assert_eq!(back, rules);
}

#[test]
fn new_color_json_unknown_field() {
    for text in [
        r#"{"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"colour": {"gray": 0.5}}}"#,
        r#"{"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"color":
            {"separation": {"name": "X", "definition": "existing", "tint": "same", "x": 1}}}}"#,
        r#"{"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"color":
            {"separation": {"name": "X", "definition": {"new": {"alternate": [0, 0, 0, 1], "n": 1}},
             "tint": "same"}}}}"#,
        r#"{"select": {"sides": ["path_fill"], "layers": "all"}, "change": {"color": {"grey": 0.5}}}"#,
    ] {
        assert!(serde_json::from_str::<Rule>(text).is_err(), "{text}");
    }
}

// --- Synthetics of Check 1 -------------------------------------------------------------

const FONT: &str = "/Font <</F1 <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>";

fn page_with(content: &str, resources: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(content.as_bytes(), resources).extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]);
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn page(content: &str, resources: &str) -> Vec<u8> {
    page_with(content, resources, &[])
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

fn colored(sides: &[Side], colors: Vec<ColorTest>, color: NewColor) -> Rule {
    let mut rule = rule(sides, Some(color));
    rule.select.colors = colors;
    rule
}

fn counts(plan: &PartsPlan, side: Side) -> (u64, u64, u64) {
    let c = plan.report().rules[0].sides[&side];
    (c.selected, c.edited, c.already)
}

/// A repeat of the rule on the output: zero edits, all parts 'already'.
fn settled(out: &[u8], rules: &[Rule], side: Side) {
    let again = planned(out, rules).expect("repeat");
    assert!(again.is_empty(), "a repeat without edits");
    let (selected, edited, already) = counts(&again, side);
    assert_eq!(
        (edited, already),
        (0, selected),
        "a repeat: all parts 'already'"
    );
    let mut doc = open(out);
    let applied = apply(&mut doc, &again, &EditOptions::default()).expect("edit");
    assert!(applied.objects.is_empty());
}

#[test]
fn gray_and_cmyk_wrap_fill_and_stroke() {
    let input = page(
        "0 0 0 1 k 0 0 50 50 re f 1 0 0 0 K 4 w 60 60 30 30 re S",
        "",
    );
    let rules = [colored(&[Side::PathFill], Vec::new(), NewColor::Gray(0.5))];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "0 0 0 1 k q 0.5 g\n0 0 50 50 re f\nQ 1 0 0 0 K 4 w 60 60 30 30 re S"
    );
    assert_eq!(counts(&plan, Side::PathFill), (1, 1, 0));
    assert_eq!(plan.report().new_states, 0);
    let twin = page(
        "0 0 0 1 k q 0.5 g 0 0 50 50 re f Q 1 0 0 0 K 4 w 60 60 30 30 re S",
        "",
    );
    assert_eq!(plates(&out), plates(&twin));
    settled(&out, &rules, Side::PathFill);

    let rules = [colored(
        &[Side::PathStroke],
        Vec::new(),
        NewColor::Cmyk([0.0, 1.0, 0.0, 0.0]),
    )];
    let (out, _) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "0 0 0 1 k 0 0 50 50 re f 1 0 0 0 K 4 w q 0 1 0 0 K\n60 60 30 30 re S\nQ"
    );
    settled(&out, &rules, Side::PathStroke);
    // A repeat of `Gray(0.0018984973)`: the operand of the record is read into the same bits.
    let rules = [colored(
        &[Side::PathFill],
        Vec::new(),
        NewColor::Gray(0.0018984973),
    )];
    let (out, _) = edited(&input, &rules);
    settled(&out, &rules, Side::PathFill);
}

#[test]
fn text_insert_restores_operands() {
    let cases = [
        ("0.123456789 g", "0.123456789 g", ""),
        ("/CS0 cs 0.5 scn", "/CS0 cs 0.5 scn", ""),
        ("/DeviceGray cs 0.5 sc", "/DeviceGray cs 0.5 sc", ""),
        ("", "0 g", ""),
    ];
    for (set, back, _) in cases {
        let resources = format!("<<{FONT} /ColorSpace <</CS0 {}>>>>", sep_array("X"));
        let input = page(
            &format!("BT /F1 12 Tf {set} 10 10 Td (a) Tj ET"),
            &resources,
        );
        let rules = [colored(
            &[Side::TextFill],
            Vec::new(),
            NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
        )];
        let (out, plan) = edited(&input, &rules);
        assert_eq!(
            data(&out, 4),
            format!("BT /F1 12 Tf {set} 10 10 Td 0 0 0 1 k\n(a) Tj\n{back} ET"),
            "{set}"
        );
        assert_eq!(counts(&plan, Side::TextFill), (1, 1, 0));
        settled(&out, &rules, Side::TextFill);
    }
}

#[test]
fn separation_existing_indirect_and_direct() {
    for direct in [false, true] {
        let def = match direct {
            true => sep_array("X"),
            false => "11 0 R".to_string(),
        };
        let resources = format!("<</ColorSpace <</CSX {def}>>>>");
        let input = page_with(
            "/CSX cs 0.5 scn 60 60 30 30 re f 0 0 0 1 k 0 0 50 50 re f",
            &resources,
            &[(11, sep_array("X").into_bytes())],
        );
        let rules = [colored(
            &[Side::PathFill],
            vec![ColorTest::Family(Family::DeviceCmyk)],
            sep("X", Definition::Existing, Tint::Value(1.0)),
        )];
        let (out, plan) = edited(&input, &rules);
        assert_eq!(
            data(&out, 4),
            "/CSX cs 0.5 scn 60 60 30 30 re f 0 0 0 1 k q /pdfe1 cs 1 scn\n0 0 50 50 re f\nQ",
            "direct {direct}"
        );
        assert_eq!(
            plan.report().new_spaces,
            usize::from(direct),
            "direct {direct}"
        );
        let twin = page(
            "/CSX cs 0.5 scn 60 60 30 30 re f 0 0 0 1 k q /CSX cs 1 scn 0 0 50 50 re f Q",
            &format!("<</ColorSpace <</CSX {}>>>>", sep_array("X")),
        );
        assert_eq!(plates(&out), plates(&twin));
        // A repeat: 'already', there is no second copy of the direct array.
        let repeat = [colored(
            &[Side::PathFill],
            vec![ColorTest::Colorant {
                name: "X".to_string(),
                range: Some([1.0, 1.0]),
                alone: true,
            }],
            sep("X", Definition::Existing, Tint::Value(1.0)),
        )];
        settled(&out, &repeat, Side::PathFill);
    }
}

#[test]
fn separation_new() {
    let input = page("0.25 g 0 0 50 50 re f", "");
    let color = sep("S168Y", new([0.3, 0.0, 0.0, 0.7]), Tint::Value(1.0));
    let rules = [colored(&[Side::PathFill], Vec::new(), color.clone())];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(plan.report().new_spaces, 1);
    assert_eq!(data(&out, 4), "0.25 g q /pdfe1 cs 1 scn\n0 0 50 50 re f\nQ");
    settled(&out, &rules, Side::PathFill);
    // An equal definition in the input (indirect; the numbers 1.0 and 0.0 — as 1 and 0) — it is the
    // one written.
    let equal = "[/Separation /S168Y /DeviceCMYK <</FunctionType 2 /Domain [0 1.0] \
                 /C0 [0 0 0 0.0] /C1 [0.3 0 0 0.7] /N 1>>]";
    let input = page_with(
        "/A cs 1 scn 60 60 30 30 re f 0.25 g 0 0 50 50 re f",
        "<</ColorSpace <</A 11 0 R>>>>",
        &[(11, equal.as_bytes().to_vec())],
    );
    let rules = [colored(
        &[Side::PathFill],
        vec![ColorTest::Family(Family::DeviceGray)],
        color.clone(),
    )];
    let (out, plan) = edited(&input, &rules);
    assert!(data(&out, 4).contains("q /pdfe1 cs 1 scn\n0 0 50 50 re f\nQ"));
    assert_eq!(plan.report().new_spaces, 0);
    // Another definition in the input — `parts.color`.
    let input = page(
        "/A cs 1 scn 60 60 30 30 re f 0.25 g 0 0 50 50 re f",
        &format!("<</ColorSpace <</A {}>>>>", sep_array("S168Y")),
    );
    assert_eq!(
        planned(&input, &rules).err().as_deref(),
        Some("parts.color")
    );
}

#[test]
fn cmyk_from_gray() {
    let input = page("0.25 g 0 0 50 50 re f", "");
    let rules = [colored(
        &[Side::PathFill],
        vec![ColorTest::Family(Family::DeviceGray)],
        NewColor::CmykFromGray,
    )];
    let (out, _) = edited(&input, &rules);
    assert_eq!(data(&out, 4), "0.25 g q 0 0 0 0.75 k\n0 0 50 50 re f\nQ");
    assert_eq!(plates(&out), plates(&input));
    let again = planned(&out, &rules).expect("repeat");
    assert!(again.is_empty());
    assert_eq!(again.warnings()[0].code, "parts.no_match");
}

#[test]
fn refusals() {
    let fill = |color| [colored(&[Side::PathFill], Vec::new(), color)];
    let sep_res = format!("<</ColorSpace <</CSX {}>>>>", sep_array("X"));
    let cases: [(&str, &str, NewColor, &str); 10] = [
        (
            "0 0 0 1 k 0 0 50 50 re f",
            "<</ColorSpace <</DefaultCMYK /DeviceGray>>>>",
            NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
            "parts.color",
        ),
        (
            "0.5 g 0 0 50 50 re f",
            "<</ColorSpace <</DefaultGray [/CalGray <</WhitePoint [1 1 1]>>]>>>>",
            NewColor::Gray(0.5),
            "parts.color",
        ),
        (
            "0.5 g 0 0 50 50 re f",
            "<</ColorSpace <</DefaultGray [/CalGray <</WhitePoint [1 1 1]>>]>>>>",
            NewColor::CmykFromGray,
            "parts.color",
        ),
        (
            "0 0 50 50 re 0.5 g f",
            "",
            NewColor::Gray(0.0),
            "parts.context",
        ),
        (
            "0.5 g 0 0 50 50 re f",
            "",
            sep("X", new([0.0, 0.0, 0.0, 1.0]), Tint::Same),
            "parts.color",
        ),
        (
            "0.5 g 0 0 50 50 re f",
            "",
            NewColor::Gray(1e-20),
            "parts.color",
        ),
        (
            "0.5 g 0 0 50 50 re f",
            "",
            NewColor::Gray(1.2345678e-9),
            "parts.color",
        ),
        (
            "/CSX cs 0.0000000012345678 scn 0 0 50 50 re f",
            &sep_res,
            sep("Y", new([0.0, 0.0, 0.0, 1.0]), Tint::Same),
            "parts.color",
        ),
        (
            "0 0 0 1 k 0 0 50 50 re f",
            "",
            NewColor::CmykFromGray,
            "parts.color",
        ),
        (
            "0 0 0 1 k 0 0 50 50 re f",
            "",
            sep("X", Definition::Existing, Tint::Value(1.0)),
            "parts.color",
        ),
    ];
    for (content, resources, color, code) in cases {
        let input = page(content, resources);
        assert_eq!(
            planned(&input, &fill(color.clone())).err().as_deref(),
            Some(code),
            "{content} {resources} {color:?}"
        );
    }
}

#[test]
fn color_and_overprint_in_one_change() {
    let input = page("0.5 g 0 0 50 50 re f", "");
    let mut rule = colored(&[Side::PathFill], Vec::new(), NewColor::Gray(0.0));
    rule.change.overprint = Some(true);
    let (out, plan) = edited(&input, &[rule]);
    assert_eq!(data(&out, 4), "0.5 g q /pdfe1 gs 0 g\n0 0 50 50 re f\nQ");
    assert_eq!(plan.report().new_states, 1);
}

/// Bombs in a Separation definition (principle 7): a DAG of references and a function of many
/// streams with a large unpacking — `pdf.limit` in time `within`, without a panic.
#[test]
fn definition_bombs() {
    // DAG: object n is an array of two references to n + 1.
    let mut extra: Vec<(u32, Vec<u8>)> = (20..60)
        .map(|n| (n, format!("[{0} 0 R {0} 0 R]", n + 1).into_bytes()))
        .collect();
    extra.push((60, b"0".to_vec()));
    extra.push((
        11,
        b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
           /C1 [0 0 0 1] /N 1 /Bomb 20 0 R>>]"
            .to_vec(),
    ));
    let dag = page_with(
        "/CSX cs 1 scn 0 0 50 50 re f",
        "<</ColorSpace <</CSX 11 0 R>>>>",
        &extra,
    );
    // A type 3 function of 40 streams of 4 MiB unpacking (RunLength).
    let zeros = vec![0u8; 4 << 20];
    let packed = ifpdf_cos::testing::run_length(&zeros);
    let mut extra: Vec<(u32, Vec<u8>)> = (20..60)
        .map(|n| {
            (
                n,
                common::stream(
                    "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] \
                     /BitsPerSample 8 /Filter /RunLengthDecode",
                    &packed,
                ),
            )
        })
        .collect();
    let refs: Vec<String> = (20..60).map(|n| format!("{n} 0 R")).collect();
    extra.push((
        11,
        format!(
            "[/Separation /X /DeviceCMYK <</FunctionType 3 /Domain [0 1] /Functions [{}] \
             /Bounds [] /Encode []>>]",
            refs.join(" ")
        )
        .into_bytes(),
    ));
    let streams = page_with(
        "/CSX cs 1 scn 0 0 50 50 re f",
        "<</ColorSpace <</CSX 11 0 R>>>>",
        &extra,
    );
    // The canon memory grows beyond the remainder of `edit_memory` before the unpacking budget
    // ends: 30,000 different small indirect arrays, then the bomb streams (the keys of the function
    // dictionary — in name order: `/Bomb` before `/Functions`).
    let memo: Vec<String> = (0..30_000).map(|i| format!("{} 0 R", 100 + i)).collect();
    let mut grown: Vec<(u32, Vec<u8>)> = (0..30_000u32)
        .map(|i| (100 + i, format!("[{i}]").into_bytes()))
        .collect();
    grown.extend(extra.iter().filter(|(n, _)| *n != 11).cloned());
    grown.push((
        11,
        format!(
            "[/Separation /X /DeviceCMYK <</FunctionType 3 /Domain [0 1] /Bomb [{}] \
             /Functions [{}] /Bounds [] /Encode []>>]",
            memo.join(" "),
            refs.join(" ")
        )
        .into_bytes(),
    ));
    let grown = page_with(
        "/CSX cs 1 scn 0 0 50 50 re f",
        "<</ColorSpace <</CSX 11 0 R>>>>",
        &grown,
    );
    let rules = [colored(&[Side::PathFill], Vec::new(), NewColor::Gray(0.0))];
    for input in [dag, streams.clone()] {
        let rules = rules.clone();
        let code = support::within(60, move || planned(&input, &rules).err());
        assert_eq!(code.as_deref(), Some("pdf.limit"));
    }
    let small = Limits {
        edit_memory: 1 << 20,
        ..Limits::default()
    };
    for input in [grown, streams] {
        let (rules, small) = (rules.clone(), small.clone());
        let error = support::within(60, move || plan(&open(&input), &rules, &small).err())
            .expect("pdf.limit");
        assert_eq!(error.code, "pdf.limit");
        assert!(error.text.contains("edit_memory"), "{}", error.text);
    }
    // Shared descendants in the canon — one node: a DAG of width 16 and depth 12 (16¹² paths) — a
    // plan without an error.
    let mut wide: Vec<(u32, Vec<u8>)> = (20..32)
        .map(|n| {
            let items = vec![format!("{} 0 R", n + 1); 16];
            (n, format!("[{}]", items.join(" ")).into_bytes())
        })
        .collect();
    wide.push((32, b"0".to_vec()));
    wide.push((
        11,
        b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
           /C1 [0 0 0 1] /N 1 /Wide 20 0 R>>]"
            .to_vec(),
    ));
    let wide = page_with(
        "/CSX cs 1 scn 0 0 50 50 re f",
        "<</ColorSpace <</CSX 11 0 R>>>>",
        &wide,
    );
    let planned = support::within(60, move || planned(&wide, &rules).map(|p| p.is_empty()));
    assert_eq!(planned, Ok(false));
}

/// Colour bomb (Check 5): a form with one path and 10⁶ calls, each with its own colour (`i g /Fm0
/// Do`), at a small `edit_memory` — `pdf.limit` in time `within`.
#[test]
fn bomb_colored_calls() {
    let mut content = String::with_capacity(20 << 20);
    for i in 0..1_000_000u32 {
        content.push_str(&format!("{:.6} g /Fm0 Do\n", f64::from(i) / 1e6));
    }
    let input = page_with(
        &content,
        "<</XObject <</Fm0 10 0 R>>>>",
        &[(10, common::form(b"0 0 1 1 re f", "", ""))],
    );
    let rules = [colored(&[Side::PathFill], Vec::new(), NewColor::Gray(0.0))];
    let small = Limits {
        edit_memory: 8 << 20,
        ..Limits::default()
    };
    let start = std::time::Instant::now();
    let error = support::within(60, move || plan(&open(&input), &rules, &small).err());
    eprintln!("bomb_colored_calls: {:?}", start.elapsed());
    assert_eq!(
        error.map(|e| e.code.into_owned()).as_deref(),
        Some("pdf.limit")
    );
}

/// Work of the colour rules — different colours of parts × rules (Check 5): 40,000 colours × 1,024
/// rules with `color` > 2²⁵ — `pdf.limit` in time `within`; the same rules on 1,000 colours — a
/// plan.
#[test]
fn bomb_colors_by_rules() {
    let content = |keys: usize| {
        let mut text = String::new();
        for i in 0..keys {
            text.push_str(&format!("{:.5} g 0 0 1 1 re f\n", i as f64 / 100_000.0));
        }
        page(&text, "")
    };
    let rules = vec![colored(&[Side::PathFill], Vec::new(), NewColor::Gray(0.0)); 1024];
    let small = content(1_000);
    let few = rules.clone();
    let plan = support::within(60, move || planned(&small, &few).map(|p| p.report().keys));
    assert_eq!(plan, Ok(1_000));
    let big = content(40_000);
    let result = support::within(60, move || planned(&big, &rules).err());
    assert_eq!(result.as_deref(), Some("pdf.limit"));
}

/// A Type 3 font — object `font`, the glyph `a` — `font + 1`, the font resources `res`.
fn type3(font: u32, glyph: &[u8], res: &str) -> Vec<(u32, Vec<u8>)> {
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
    vec![
        (font, dict.into_bytes()),
        (font + 1, common::stream("", glyph)),
    ]
}

/// Type 3 (Check 1): `d1` and `d0` with the colour of the show — an edit at the show, the glyph
/// stream does not change; a colour from a `d0` glyph (selected and not), a stroke in `d1` —
/// `parts.context`; `/DefaultCMYK` of the font at `Cmyk` — `parts.color`. A nested Type 3: the
/// place — the outer show; a colour from the outer glyph — `parts.context`.
#[test]
fn type3_color() {
    let show = "BT /T3 20 Tf 0.5 g 10 10 Td (a) Tj ET";
    let res = "<</Font <</T3 10 0 R>>>>";
    let sides = [Side::TextFill, Side::PathFill, Side::PathStroke];
    let gray = [colored(&sides, Vec::new(), NewColor::Gray(0.0))];
    let edited_show = "BT /T3 20 Tf 0.5 g 10 10 Td 0 g\n(a) Tj\n0.5 g ET";
    let nested_glyph = |outer: &[u8]| {
        let mut extra = type3(10, outer, "<</Font <</G 20 0 R>>>>");
        extra.extend(type3(20, b"1000 0 d0 0 0 1000 1000 re f", ""));
        page_with(show, res, &extra)
    };
    let edits: [(&str, Vec<u8>); 3] = [
        (
            "d1",
            page_with(
                show,
                res,
                &type3(10, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f", ""),
            ),
        ),
        (
            "d0",
            page_with(show, res, &type3(10, b"1000 0 d0 0 0 1000 1000 re f", "")),
        ),
        ("вложенный", nested_glyph(b"1000 0 d0 BT /G 1 Tf (a) Tj ET")),
    ];
    for (name, input) in edits {
        let (out, plan) = edited(&input, &gray);
        assert_eq!(data(&out, 4), edited_show, "{name}");
        assert_eq!(
            data(&out, 11),
            data(&input, 11),
            "{name}: the glyph does not change"
        );
        assert_eq!(counts(&plan, Side::TextFill), (1, 1, 0), "{name}");
        settled(&out, &gray, Side::TextFill);
    }
    let picked = [colored(
        &sides,
        vec![ColorTest::Components {
            family: Family::DeviceGray,
            ranges: vec![[0.4, 0.6]],
        }],
        NewColor::Gray(0.0),
    )];
    let refusals: [(&str, Vec<u8>, &[Rule], &str); 6] = [
        (
            "d0 1 sc",
            page_with(
                show,
                res,
                &type3(10, b"1000 0 d0 1 sc 0 0 1000 1000 re f", ""),
            ),
            &gray,
            "parts.context",
        ),
        (
            "d0 cs scn",
            page_with(
                show,
                res,
                &type3(10, b"1000 0 d0 /DeviceGray cs 1 scn 0 0 1000 1000 re f", ""),
            ),
            &gray,
            "parts.context",
        ),
        (
            "d0: the colour is not taken from the glyph",
            page_with(
                show,
                res,
                &type3(10, b"1000 0 d0 0 0 10 10 re f 1 sc 20 20 10 10 re f", ""),
            ),
            &picked,
            "parts.context",
        ),
        (
            "d1 with a stroke",
            page_with(
                show,
                res,
                &type3(10, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re S", ""),
            ),
            &gray,
            "parts.context",
        ),
        (
            "nested: the colour from the outer glyph",
            nested_glyph(b"1000 0 d0 1 g BT /G 1 Tf (a) Tj ET"),
            &gray,
            "parts.context",
        ),
        (
            "/DefaultCMYK шрифта",
            page_with(
                show,
                res,
                &type3(
                    10,
                    b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f",
                    "<</ColorSpace <</DefaultCMYK /DeviceGray>>>>",
                ),
            ),
            &[colored(
                &sides,
                Vec::new(),
                NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
            )],
            "parts.color",
        ),
    ];
    for (name, input, rules, code) in refusals {
        assert_eq!(
            planned(&input, rules).err().as_deref(),
            Some(code),
            "{name}"
        );
    }
}

/// A return of `k` under `/DefaultCMYK` of the place dictionary — by the same operator (Check 1).
#[test]
fn text_return_under_default_cmyk() {
    let resources = format!("<<{FONT} /ColorSpace <</DefaultCMYK [/ICCBased 30 0 R]>>>>");
    let profile = vec![(30, common::stream("/N 4 /Alternate /DeviceCMYK", b"xx"))];
    let input = page_with(
        "BT /F1 12 Tf 0 0 0 1 k 10 10 Td (a) Tj ET",
        &resources,
        &profile,
    );
    let rules = [colored(&[Side::TextFill], Vec::new(), NewColor::Gray(0.0))];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "BT /F1 12 Tf 0 0 0 1 k 10 10 Td 0 g\n(a) Tj\n0 0 0 1 k ET"
    );
    assert_eq!(counts(&plan, Side::TextFill), (1, 1, 0));
    settled(&out, &rules, Side::TextFill);
}

/// `B` and `Tr` 2 with an edit of one side: the other side does not change (Check 1).
#[test]
fn one_side_of_two() {
    let gray = |side| [colored(&[side], Vec::new(), NewColor::Gray(0.0))];
    let cases = [
        (
            page("0.5 g 0.2 G 0 0 50 50 re B", ""),
            Side::PathFill,
            "0.5 g 0.2 G q 0 g\n0 0 50 50 re B\nQ",
        ),
        (
            page(
                "BT /F1 12 Tf 2 Tr 0.5 g 0.2 G 10 10 Td (a) Tj ET",
                &format!("<<{FONT}>>"),
            ),
            Side::TextStroke,
            "BT /F1 12 Tf 2 Tr 0.5 g 0.2 G 10 10 Td 0 G\n(a) Tj\n0.2 G ET",
        ),
    ];
    for (input, side, text) in cases {
        let (out, plan) = edited(&input, &gray(side));
        assert_eq!(data(&out, 4), text);
        assert_eq!(counts(&plan, side), (1, 1, 0));
        settled(&out, &gray(side), side);
    }
}

/// A form with its own `/Resources` without `/ExtGState` and `/ColorSpace`: the colour and
/// overprint in one edit — both dictionaries in one resource dictionary, one name counter (Check
/// 1).
#[test]
fn form_color_and_overprint_one_resources() {
    let form = common::form(b"0.3 g 0 0 1 1 re f", "<</ProcSet [/PDF]>>", "");
    let input = page_with(
        "0.5 g /Fm0 Do",
        "<</XObject <</Fm0 10 0 R>>>>",
        &[(10, form)],
    );
    let mut rule = colored(
        &[Side::PathFill],
        Vec::new(),
        sep("X", new([0.0, 0.0, 0.0, 1.0]), Tint::Value(1.0)),
    );
    rule.change.overprint = Some(true);
    let rules = [rule];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(data(&out, 4), "0.5 g /Fm0 Do");
    assert_eq!(
        data(&out, 10),
        "0.3 g q /pdfe1 gs /pdfe2 cs 1 scn\n0 0 1 1 re f\nQ"
    );
    assert_eq!((plan.report().new_states, plan.report().new_spaces), (1, 1));
    let doc = open(&out);
    let form = doc
        .value(ObjId::new(10, 0))
        .expect("form")
        .expect("present");
    let resources = form.key(b"Resources").expect("/Resources");
    let has = |category: &[u8], name: &[u8]| {
        resources
            .key(category)
            .and_then(|c| c.dict().map(|d| d.get(name).is_some()))
            == Some(true)
    };
    assert!(has(b"ExtGState", b"pdfe1") && has(b"ColorSpace", b"pdfe2"));
    assert!(
        resources.key(b"ProcSet").is_some(),
        "the previous keys are in place"
    );
    settled(&out, &rules, Side::PathFill);
}

/// Names: `pdfe1` is taken in the input — the next one; an ink name with `#xx` — a choice by bytes,
/// the record by the same bytes (Check 1).
#[test]
fn names_taken_and_escaped() {
    let input = page(
        "/pdfe1 cs 1 scn 0 0 50 50 re f",
        &format!("<</ColorSpace <</pdfe1 {}>>>>", sep_array("Z")),
    );
    let rules = [colored(
        &[Side::PathFill],
        Vec::new(),
        sep("X", new([0.0, 0.0, 0.0, 1.0]), Tint::Same),
    )];
    let (out, _) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "/pdfe1 cs 1 scn q /pdfe2 cs 1 scn\n0 0 50 50 re f\nQ"
    );
    settled(&out, &rules, Side::PathFill);
    let array = "[/Separation /X#20Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>]";
    let input = page(
        "/CS0 cs 0.4 scn 0 0 50 50 re f",
        &format!("<</ColorSpace <</CS0 {array}>>>>"),
    );
    let rules = [colored(
        &[Side::PathFill],
        vec![ColorTest::Colorant {
            name: "X Y".into(),
            range: None,
            alone: false,
        }],
        sep("X Y", Definition::Existing, Tint::Value(1.0)),
    )];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "/CS0 cs 0.4 scn q /pdfe1 cs 1 scn\n0 0 50 50 re f\nQ"
    );
    assert_eq!(plan.report().new_spaces, 1, "a copy of the direct array");
    let written = String::from_utf8_lossy(&out);
    assert_eq!(written.matches("/Separation /X#20Y").count(), 2);
    settled(&out, &rules, Side::PathFill);
}

/// Refusals of a colour edit by the place dictionary, the space of the part and the definitions of
/// the name (Check 1), and a colour edit with a foreign `gs` with `/OP` inside the path.
#[test]
fn color_refusals_by_place_and_definitions() {
    let fill = |color| vec![colored(&[Side::PathFill], Vec::new(), color)];
    let black = || new([0.0, 0.0, 0.0, 1.0]);
    let devicen = |colorants: &str| {
        format!("[/DeviceN [/X /Y] /DeviceCMYK 30 0 R <</Colorants <<{colorants}>>>>]")
    };
    let calc = vec![(
        30,
        common::stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{pop pop 0 0 0 1}",
        ),
    )];
    let x_cyan = "/X [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                  /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>]";
    let with_n = |content: &str, colorants: &str| {
        page_with(
            content,
            &format!("<</ColorSpace <</CS0 {}>>>>", devicen(colorants)),
            &calc,
        )
    };
    let orphan = vec![(30, x_cyan.as_bytes()[3..].to_vec())];
    let icc1 = vec![(30, common::stream("/N 1 /Alternate /DeviceGray", b"xx"))];
    let bare_form = vec![(10, common::form(b"0 0 1 1 re f", "", ""))];
    let cases: Vec<(&str, Vec<u8>, Vec<Rule>, &str)> = vec![
        (
            "Same at a DeviceN of two names",
            with_n("/CS0 cs 0.5 0.5 scn 0 0 50 50 re f", ""),
            fill(sep("X", black(), Tint::Same)),
            "parts.color",
        ),
        (
            "CmykFromGray at CalGray",
            page(
                "/CS0 cs 0.5 sc 0 0 50 50 re f",
                "<</ColorSpace <</CS0 [/CalGray <</WhitePoint [1 1 1]>>]>>>>",
            ),
            fill(NewColor::CmykFromGray),
            "parts.color",
        ),
        (
            "CmykFromGray at ICCBased N = 1",
            page_with(
                "/CS0 cs 0.5 sc 0 0 50 50 re f",
                "<</ColorSpace <</CS0 [/ICCBased 30 0 R]>>>>",
                &icc1,
            ),
            fill(NewColor::CmykFromGray),
            "parts.color",
        ),
        (
            "Existing: the name only in an orphan",
            page_with("0.5 g 0 0 50 50 re f", "", &orphan),
            fill(sep("X", Definition::Existing, Tint::Value(1.0))),
            "parts.color",
        ),
        (
            "Existing: имя только в /Colorants",
            with_n(
                "/CS0 cs 0.5 0.5 scn 0 0 9 9 re f 0.5 g 0 0 50 50 re f",
                x_cyan,
            ),
            vec![colored(
                &[Side::PathFill],
                vec![ColorTest::Family(Family::DeviceGray)],
                sep("X", Definition::Existing, Tint::Value(1.0)),
            )],
            "parts.color",
        ),
        (
            "New: другое определение только в /Colorants",
            with_n(
                "/CS0 cs 0.5 0.5 scn 0 0 9 9 re f 0.5 g 0 0 50 50 re f",
                x_cyan,
            ),
            vec![colored(
                &[Side::PathFill],
                vec![ColorTest::Family(Family::DeviceGray)],
                sep("X", black(), Tint::Value(1.0)),
            )],
            "parts.color",
        ),
        (
            "форма без /Resources: Cmyk при /DefaultCMYK страницы",
            page_with(
                "0.5 g /Fm0 Do",
                "<</XObject <</Fm0 10 0 R>> /ColorSpace <</DefaultCMYK /DeviceGray>>>>",
                &bare_form,
            ),
            fill(NewColor::Cmyk([0.0, 0.0, 0.0, 1.0])),
            "parts.color",
        ),
    ];
    for (name, input, rules, code) in cases {
        assert_eq!(
            planned(&input, &rules).err().as_deref(),
            Some(code),
            "{name}"
        );
    }
    // Form without own `/Resources` (brief S1-73-P3, D4): the new Separation goes into the
    // page's `/ColorSpace` (ISO 32000-2 §7.8.3), the form stream is edited, its dictionary is
    // not.
    let input = page_with("0.5 g /Fm0 Do", "<</XObject <</Fm0 10 0 R>>>>", &bare_form);
    let rules = fill(sep("X", black(), Tint::Value(1.0)));
    let (out, plan) = edited(&input, &rules);
    assert_eq!(plan.report().new_spaces, 1);
    assert_eq!(data(&out, 10), "q /pdfe1 cs 1 scn\n0 0 1 1 re f\nQ");
    let page_value = open(&out)
        .value(ObjId::new(Doc::page_object(0), 0))
        .expect("page")
        .expect("page");
    let spaces = page_value
        .dict()
        .and_then(|d| d.get(b"Resources"))
        .and_then(|r| r.as_dict())
        .and_then(|r| r.get(b"ColorSpace"))
        .and_then(|c| c.as_dict())
        .map(|c| {
            c.iter()
                .map(|(k, _)| k.as_bytes().to_vec())
                .collect::<Vec<_>>()
        });
    assert_eq!(
        spaces,
        Some(vec![b"pdfe1".to_vec()]),
        "the name is in the page"
    );
    let form = open(&out)
        .value(ObjId::new(10, 0))
        .expect("form")
        .expect("form");
    assert!(
        form.dict().and_then(|d| d.get(b"Resources")).is_none(),
        "form dictionary unchanged"
    );
    settled(&out, &rules, Side::PathFill);
    // A foreign `gs` with `/OP` inside a path interferes only with the overprint edit.
    let input = page(
        "0.5 g 0 0 50 50 re /G0 gs f",
        "<</ExtGState <</G0 <</OP true>>>>>>",
    );
    let rules = fill(NewColor::Gray(0.0));
    let (out, plan) = edited(&input, &rules);
    assert_eq!(counts(&plan, Side::PathFill), (1, 1, 0));
    settled(&out, &rules, Side::PathFill);
}

/// A stencil `Do` and `BI` for each target (Check 1): the wrapper, the plates against the twin, a
/// repeat — all parts 'already' (`CmykFromGray` — `parts.no_match`); a repeat of
/// `Gray(0.0018984973)`.
#[test]
fn stencil_do_and_inline_each_target() {
    let x = sep_array("X");
    let s168y = "[/Separation /S168Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0.3 0 0 0.7] /N 1>>]";
    let used = "/CSX cs 0.5 scn 60 60 30 30 re f ";
    let mask = common::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
        b"\x00",
    );
    let gray = vec![ColorTest::Family(Family::DeviceGray)];
    #[allow(clippy::type_complexity)]
    let cases: Vec<(
        &str,
        &str,
        &str,
        Vec<ColorTest>,
        NewColor,
        &str,
        &str,
        usize,
    )> = vec![
        (
            "",
            "0.25 g",
            "11 0 R",
            Vec::new(),
            NewColor::Gray(0.5),
            "0.5 g",
            "",
            0,
        ),
        (
            "",
            "0.25 g",
            "11 0 R",
            Vec::new(),
            NewColor::Cmyk([0.0, 1.0, 0.0, 0.0]),
            "0 1 0 0 k",
            "",
            0,
        ),
        (
            "",
            "0.25 g",
            "11 0 R",
            gray.clone(),
            NewColor::CmykFromGray,
            "0 0 0 0.75 k",
            "",
            0,
        ),
        (
            used,
            "0.25 g",
            "11 0 R",
            Vec::new(),
            sep("X", Definition::Existing, Tint::Value(1.0)),
            "/pdfe1 cs 1 scn",
            &x,
            0,
        ),
        (
            used,
            "0.25 g",
            &x,
            Vec::new(),
            sep("X", Definition::Existing, Tint::Value(1.0)),
            "/pdfe1 cs 1 scn",
            &x,
            1,
        ),
        (
            "",
            "0.25 g",
            "11 0 R",
            Vec::new(),
            sep("S168Y", new([0.3, 0.0, 0.0, 0.7]), Tint::Value(1.0)),
            "/pdfe1 cs 1 scn",
            s168y,
            1,
        ),
        (
            "",
            "/CSX cs 0.4 scn",
            "11 0 R",
            Vec::new(),
            sep("S168Y", new([0.3, 0.0, 0.0, 0.7]), Tint::Same),
            "/pdfe1 cs 0.4 scn",
            s168y,
            1,
        ),
    ];
    let body = "q 50 0 0 50 0 0 cm /St Do Q BI /W 1 /H 1 /IM true /BPC 1 ID \x00 EI";
    for (pre, prefix, def, tests, color, set, written, spaces) in cases {
        let resources = format!("<</XObject <</St 10 0 R>> /ColorSpace <</CSX {def}>>>>");
        let extra = [(10, mask.clone()), (11, x.clone().into_bytes())];
        let input = page_with(&format!("{pre}{prefix} {body}"), &resources, &extra);
        let rules = [colored(&[Side::Stencil], tests.clone(), color.clone())];
        let (out, plan) = edited(&input, &rules);
        let expected = format!(
            "{pre}{prefix} q 50 0 0 50 0 0 cm q {set}\n/St Do\nQ Q q {set}\n\
             BI /W 1 /H 1 /IM true /BPC 1 ID \x00 EI\nQ"
        );
        assert_eq!(data(&out, 4), expected, "{color:?}");
        assert_eq!(counts(&plan, Side::Stencil), (2, 2, 0), "{color:?}");
        assert_eq!(plan.report().new_spaces, spaces, "{color:?}");
        let twin_resources = format!(
            "<</XObject <</St 10 0 R>> /ColorSpace <</CSX {x}{}>>>>",
            match written {
                "" => String::new(),
                array => format!(" /pdfe1 {array}"),
            }
        );
        let twin = page_with(
            &expected.replace('\n', " "),
            &twin_resources,
            &[(10, mask.clone())],
        );
        assert_eq!(plates(&out), plates(&twin), "{color:?}");
        if matches!(color, NewColor::CmykFromGray) {
            let again = planned(&out, &rules).expect("repeat");
            assert!(again.is_empty());
            assert_eq!(again.warnings()[0].code, "parts.no_match");
        } else {
            settled(&out, &rules, Side::Stencil);
        }
    }
    let input = page_with(
        &format!("0.25 g {body}"),
        "<</XObject <</St 10 0 R>>>>",
        &[(10, mask)],
    );
    let rules = [colored(
        &[Side::Stencil],
        Vec::new(),
        NewColor::Gray(0.0018984973),
    )];
    let (out, _) = edited(&input, &rules);
    settled(&out, &rules, Side::Stencil);
}

fn shading_pattern(extra: &str) -> Vec<u8> {
    format!(
        "<</PatternType 2 /Shading <</ShadingType 2 /ColorSpace /DeviceCMYK \
         /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [1 0 0 0] /N 1>>>>{extra}>>"
    )
    .into_bytes()
}

/// A pattern: `/Pattern cs /P0 scn` in the return of a show; a shading pattern with its own
/// `/ExtGState` — `parts.pattern`, without it — an edit (Check 1).
#[test]
fn pattern_return_and_own_state() {
    let cmyk = |side| {
        [colored(
            &[side],
            Vec::new(),
            NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
        )]
    };
    let input = page_with(
        "BT /F1 12 Tf /Pattern cs /P0 scn 10 10 Td (a) Tj ET",
        &format!("<<{FONT} /Pattern <</P0 11 0 R>>>>"),
        &[(11, shading_pattern(""))],
    );
    let (out, plan) = edited(&input, &cmyk(Side::TextFill));
    assert_eq!(
        data(&out, 4),
        "BT /F1 12 Tf /Pattern cs /P0 scn 10 10 Td 0 0 0 1 k\n(a) Tj\n/Pattern cs /P0 scn ET"
    );
    assert_eq!(counts(&plan, Side::TextFill), (1, 1, 0));
    settled(&out, &cmyk(Side::TextFill), Side::TextFill);
    let path = |extra: &str| {
        page_with(
            "/Pattern cs /P0 scn 0 0 100 100 re f",
            "<</Pattern <</P0 11 0 R>>>>",
            &[(11, shading_pattern(extra))],
        )
    };
    assert_eq!(
        planned(&path(" /ExtGState <</LW 1>>"), &cmyk(Side::PathFill))
            .err()
            .as_deref(),
        Some("parts.pattern")
    );
    let (out, _) = edited(&path(""), &cmyk(Side::PathFill));
    assert_eq!(
        data(&out, 4),
        "/Pattern cs /P0 scn q 0 0 0 1 k\n0 0 100 100 re f\nQ"
    );
}

/// Forms and a colour from the caller (Check 1).
#[test]
fn form_caller_color() {
    let x = sep_array("X");
    let show = b"BT /F1 12 Tf 10 10 Td (a) Tj ET";
    let cmyk = |side| {
        vec![colored(
            &[side],
            Vec::new(),
            NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
        )]
    };
    // A path with the caller's colour, two calls with one colour — one edit of the form.
    let input = page_with(
        "0.5 g /Fm0 Do /Fm0 Do",
        "<</XObject <</Fm0 10 0 R>>>>",
        &[(10, common::form(b"0 0 1 1 re f", "<</ProcSet [/PDF]>>", ""))],
    );
    let rules = [colored(&[Side::PathFill], Vec::new(), NewColor::Gray(0.0))];
    let (out, _) = edited(&input, &rules);
    assert_eq!(data(&out, 4), "0.5 g /Fm0 Do /Fm0 Do");
    assert_eq!(data(&out, 10), "q 0 g\n0 0 1 1 re f\nQ");
    settled(&out, &rules, Side::PathFill);
    // A show with the caller's colour: Device and a name with the same file value in the form (the
    // same object, `Src::same`) — a return.
    let returns = [
        ("0.5 g /Fm0 Do", format!("<<{FONT}>>"), "0.5 g"),
        (
            "/CS0 cs 0.5 scn /Fm0 Do",
            format!("<<{FONT} /ColorSpace <</CS0 11 0 R>>>>"),
            "/CS0 cs 0.5 scn",
        ),
    ];
    for (content, form_res, back) in returns {
        let input = page_with(
            content,
            "<</XObject <</Fm0 10 0 R>> /ColorSpace <</CS0 11 0 R>>>>",
            &[
                (10, common::form(show, &form_res, "")),
                (11, x.clone().into_bytes()),
            ],
        );
        let (out, _) = edited(&input, &cmyk(Side::TextFill));
        assert_eq!(
            data(&out, 10),
            format!("BT /F1 12 Tf 10 10 Td 0 0 0 1 k\n(a) Tj\n{back} ET"),
            "{content}"
        );
        settled(&out, &cmyk(Side::TextFill), Side::TextFill);
    }
    let y = sep_array("Y");
    let page_res = format!("<<{FONT} /XObject <</Fm0 10 0 R>> /ColorSpace <</CS0 {x}>>>>");
    let calgray = "/DefaultGray [/CalGray <</WhitePoint [1 1 1]>>]";
    let nested = |page_extra: &str, a_extra: &str, b_body: &[u8]| {
        page_with(
            "0.5 g /Fm0 Do",
            &format!("<<{FONT} /XObject <</Fm0 10 0 R>> {page_extra}>>"),
            &[
                (
                    10,
                    common::form(
                        b"/Fm1 Do",
                        &format!("<<{FONT} /XObject <</Fm1 12 0 R>> {a_extra}>>"),
                        "",
                    ),
                ),
                (12, common::form(b_body, "", "")),
            ],
        )
    };
    let cases: Vec<(&str, Vec<u8>, Vec<Rule>, &str)> = vec![
        (
            "a name with another value in the form",
            page_with(
                "/CS0 cs 0.5 scn /Fm0 Do",
                &page_res,
                &[(
                    10,
                    common::form(show, &format!("<<{FONT} /ColorSpace <</CS0 {y}>>>>"), ""),
                )],
            ),
            cmyk(Side::TextFill),
            "parts.context",
        ),
        (
            "Device без замены при /DefaultGray формы",
            page_with(
                "0.5 g /Fm0 Do",
                &page_res,
                &[(
                    10,
                    common::form(show, &format!("<<{FONT} /ColorSpace <<{calgray}>>>>"), ""),
                )],
            ),
            cmyk(Side::TextFill),
            "parts.context",
        ),
        (
            "возврат по имени в форме без /Resources",
            page_with(
                "/CS0 cs 0.5 scn /Fm0 Do",
                &page_res,
                &[(10, common::form(show, "", ""))],
            ),
            cmyk(Side::TextFill),
            "parts.context",
        ),
        (
            "возврат Device в форме без /Resources, /DefaultGray страницы",
            nested(&format!("/ColorSpace <<{calgray}>>"), "", show),
            cmyk(Side::TextFill),
            "parts.context",
        ),
        (
            "two calls with different colours, one is chosen",
            page_with(
                "0.5 g /Fm0 Do 0 0 0 1 k /Fm0 Do",
                &page_res,
                &[(10, common::form(b"0 0 1 1 re f", "<</ProcSet [/PDF]>>", ""))],
            ),
            vec![colored(
                &[Side::PathFill],
                vec![ColorTest::Family(Family::DeviceGray)],
                NewColor::Cmyk([0.0, 1.0, 0.0, 0.0]),
            )],
            "parts.context",
        ),
        (
            "Cmyk в обёртке формы без /Resources: /DefaultCMYK страницы, вызывающая форма \
             со своими /Resources без ключа",
            nested(
                "/ColorSpace <</DefaultCMYK /DeviceGray>>",
                "",
                b"0 0 1 1 re f",
            ),
            cmyk(Side::PathFill),
            "parts.color",
        ),
    ];
    for (name, input, rules, code) in cases {
        assert_eq!(
            planned(&input, &rules).err().as_deref(),
            Some(code),
            "{name}"
        );
    }
    // Cmyk in a form wrapper without /Resources at the calling form's /DefaultCMYK: Fm1 without
    // /Resources takes the page dictionary (ISO 32000-2 §7.8.3, §8.6.5.6; S1-50, Ts6, T3), the
    // /DefaultCMYK of Fm0 does not apply in it — a record, not a refusal.
    let input = nested(
        "",
        "/ColorSpace <</DefaultCMYK /DeviceGray>>",
        b"0 0 1 1 re f",
    );
    let (out, _) = edited(&input, &cmyk(Side::PathFill));
    assert_eq!(data(&out, 12), "q 0 0 0 1 k\n0 0 1 1 re f\nQ");
    // An unselected call is already in the target: the edit of the form suits both calls — not a
    // refusal.
    let input = page_with(
        "0.5 g /Fm0 Do 0 0 0 1 k /Fm0 Do",
        &page_res,
        &[(10, common::form(b"0 0 1 1 re f", "<</ProcSet [/PDF]>>", ""))],
    );
    let rules = [colored(
        &[Side::PathFill],
        vec![ColorTest::Family(Family::DeviceGray)],
        NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
    )];
    let (out, _) = edited(&input, &rules);
    assert_eq!(data(&out, 10), "q 0 0 0 1 k\n0 0 1 1 re f\nQ");
}

/// T19: two definitions of X — on p. 1 an object with a larger number, on p. 2 with a smaller one;
/// `Existing` takes the definition of p. 1 on both pages.
#[test]
fn existing_takes_first_parsed() {
    let def = |c1: &str| {
        format!(
            "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [{c1}] /N 1>>]"
        )
        .into_bytes()
    };
    let content = b"/A cs 1 scn 0 0 9 9 re f 0.5 g 0 0 50 50 re f";
    let doc = Doc::new(vec![
        Page::new(content, "<</ColorSpace <</A 40 0 R>>>>").extra(" /MediaBox [0 0 100 100]"),
        Page::new(content, "<</ColorSpace <</A 30 0 R>>>>").extra(" /MediaBox [0 0 100 100]"),
    ])
    .obj(40, &def("0 0 0 1"))
    .obj(30, &def("1 0 0 0"));
    let input = doc.bytes();
    let rules = [colored(
        &[Side::PathFill],
        vec![ColorTest::Family(Family::DeviceGray)],
        sep("X", Definition::Existing, Tint::Value(1.0)),
    )];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(counts(&plan, Side::PathFill), (2, 2, 0));
    assert_eq!(plan.report().new_spaces, 0);
    let written = String::from_utf8_lossy(&out);
    assert_eq!(written.matches("/pdfe1 40 0 R").count(), 2, "both pages");
    assert_eq!(written.matches("/pdfe1 30 0 R").count(), 0);
    // The same indirect array first in `/Colorants` of a DeviceN (not a selection), then by
    // selection — an `Indexed` base, a `Pattern` base, the space of an image and of a shading:
    // `Existing` takes it.
    let devn = "/DN [/DeviceN [/X] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 0 0 1] /N 1>> <</Colorants <</X 40 0 R>>>>]";
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace 40 0 R";
    let shading = b"<</ShadingType 2 /ColorSpace 40 0 R /Coords [0 0 1 0] /Function \
                    <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>";
    let mut wrong = Vec::new();
    for (then, extra) in [
        ("/I cs 0 sc 0 0 9 9 re f", ""),
        ("/P cs", ""),
        ("/Im0 Do", " /XObject <</Im0 41 0 R>>"),
        ("/Sh0 sh", " /Shading <</Sh0 42 0 R>>"),
    ] {
        let content = format!("/DN cs 1 scn 10 10 9 9 re f {then} 0.5 g 20 20 50 50 re f");
        let resources = format!(
            "<</ColorSpace <<{devn} /I [/Indexed 40 0 R 1 <00FF>] /P [/Pattern 40 0 R]>>{extra}>>"
        );
        let doc = Doc::new(vec![
            Page::new(content.as_bytes(), &resources).extra(" /MediaBox [0 0 100 100]"),
        ])
        .obj(40, &def("0 1 0 0"))
        .obj(41, &common::stream(image, b"\x80"))
        .obj(42, shading);
        let input = doc.bytes();
        match planned(&input, &rules) {
            Err(code) => wrong.push(format!("{then}: {code}")),
            Ok(plan) if plan.report().new_spaces != 0 => wrong.push(format!("{then}: new_spaces")),
            Ok(_) => {
                let (out, _) = edited(&input, &rules);
                if String::from_utf8_lossy(&out)
                    .matches("/pdfe1 40 0 R")
                    .count()
                    != 1
                {
                    wrong.push(format!("{then}: not 40 0 R"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Equality of definitions: a type 4 function in a compressed and an uncompressed stream — one
/// definition, the parts in both — 'already' at `Existing` with `Same`.
#[test]
fn existing_equal_through_compression() {
    let code: &[u8] = b"{0 0 0 4 -1 roll}";
    let dict = "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]";
    let packed = ifpdf_cos::testing::zlib(code);
    let mut compressed = format!(
        "<<{dict} /Filter /FlateDecode /Length {}>>\nstream\n",
        packed.len()
    )
    .into_bytes();
    compressed.extend(packed);
    compressed.extend(b"\nendstream");
    let input = page_with(
        "/A cs 1 scn 0 0 9 9 re f /B cs 0.5 scn 0 0 50 50 re f",
        "<</ColorSpace <</A [/Separation /X /DeviceCMYK 30 0 R] \
         /B [/Separation /X /DeviceCMYK 31 0 R]>>>>",
        &[(30, compressed), (31, common::stream(dict, code))],
    );
    let rules = [colored(
        &[Side::PathFill],
        Vec::new(),
        sep("X", Definition::Existing, Tint::Same),
    )];
    let plan = planned(&input, &rules).expect("plan");
    assert!(plan.is_empty());
    assert_eq!(counts(&plan, Side::PathFill), (2, 0, 2));
}

/// Colour and overprint in one `Change` at an insertion (show).
#[test]
fn color_and_overprint_insert() {
    let input = page(
        "BT /F1 12 Tf 0.5 g 10 10 Td (a) Tj ET",
        &format!("<<{FONT}>>"),
    );
    let mut rule = colored(&[Side::TextFill], Vec::new(), NewColor::Gray(0.0));
    rule.change.overprint = Some(true);
    let rules = [rule];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(
        data(&out, 4),
        "BT /F1 12 Tf 0.5 g 10 10 Td /pdfe1 gs 0 g\n(a) Tj\n0.5 g /pdfe2 gs ET"
    );
    assert_eq!(plan.report().new_states, 2);
    settled(&out, &rules, Side::TextFill);
}

/// A shared `OPM` by the space after the colour edit: `mode` 1 at the fill and `CmykFromGray` at
/// the stroke under overprint — `parts.shared_mode`; `Gray` at a stroke in CMYK — an edit.
#[test]
fn shared_mode_after_color() {
    let res = "<</ExtGState <</G <</OP true>>>>>>";
    let mut mode = rule(&[Side::PathFill], None);
    mode.change.mode = Some(1);
    let gray_stroke = page("/G gs 1 0 0 0 k 0.5 G 10 10 50 50 re B", res);
    let rules = [
        mode.clone(),
        colored(&[Side::PathStroke], Vec::new(), NewColor::CmykFromGray),
    ];
    assert_eq!(
        planned(&gray_stroke, &rules).err().as_deref(),
        Some("parts.shared_mode")
    );
    let cmyk_stroke = page("/G gs 1 0 0 0 k 0 1 0 0 K 10 10 50 50 re B", res);
    assert_eq!(
        planned(&cmyk_stroke, &[mode.clone()]).err().as_deref(),
        Some("parts.shared_mode"),
        "without an edit of the stroke colour"
    );
    let rules = [
        mode,
        colored(&[Side::PathStroke], Vec::new(), NewColor::Gray(0.0)),
    ];
    let (out, _) = edited(&cmyk_stroke, &rules);
    assert_eq!(
        data(&out, 4),
        "/G gs 1 0 0 0 k 0 1 0 0 K q /pdfe1 gs 0 G\n10 10 50 50 re B\nQ"
    );
}

/// Pairs for comparison with gs (`method/s168_twins.py`): with `S168_TWINS=<directory>` the input,
/// the mechanism's output and the twin with the colour written by hand are written.
fn dump(name: &str, input: &[u8], out: &[u8], twin: &[u8]) {
    let Some(dir) = std::env::var_os("S168_TWINS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    for (kind, bytes) in [("in", input), ("out", out), ("twin", twin)] {
        std::fs::write(dir.join(format!("{name}.{kind}.pdf")), bytes).expect("writing the pair");
    }
}

/// Colour twins (Check 1, comparison with gs): a `Cmyk` wrapper, a show with `Separation` and a
/// name return, `d1` with `Gray`, a stencil, `New`. The plates of our own renderer of the output
/// equal the twin and differ from the input.
#[test]
fn twins_color() {
    let x = sep_array("X");
    let y = sep_array("Y");
    let s168y = "[/Separation /S168Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0.3 0 0 0.7] /N 1>>]";
    let mask = common::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
        b"\x00",
    );
    let res = format!(
        "<</XObject <</St 10 0 R>> /ColorSpace <</X {x} /Y {y} /CS0 {x} /S {s168y}>> \
         /Font <</F1 <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>> /T3 20 0 R>>>>"
    );
    let mut extra = vec![(10, mask)];
    extra.extend(type3(20, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f", ""));
    let x_test = || {
        vec![ColorTest::Colorant {
            name: "X".into(),
            range: None,
            alone: false,
        }]
    };
    let bg = "/Y cs 1 scn 0 0 100 100 re f ";
    let cases: Vec<(&str, String, Vec<Rule>, String)> = vec![
        (
            "color_wrap_cmyk",
            format!("{bg}/X cs 1 scn 20 20 60 60 re f"),
            vec![colored(
                &[Side::PathFill],
                x_test(),
                NewColor::Cmyk([0.0, 1.0, 0.0, 0.0]),
            )],
            format!("{bg}/X cs 1 scn q 0 1 0 0 k 20 20 60 60 re f Q"),
        ),
        (
            "color_show_separation_return",
            format!("{bg}BT /F1 40 Tf /CS0 cs 0.6 scn 10 10 Td (ab) Tj ET 0 0 20 20 re f"),
            vec![colored(
                &[Side::TextFill],
                x_test(),
                sep("S168Y", new([0.3, 0.0, 0.0, 0.7]), Tint::Same),
            )],
            format!(
                "{bg}BT /F1 40 Tf /CS0 cs 0.6 scn 10 10 Td /S cs 0.6 scn (ab) Tj \
                 /CS0 cs 0.6 scn ET 0 0 20 20 re f"
            ),
        ),
        (
            "color_type3_d1_gray",
            format!("{bg}BT /T3 40 Tf /X cs 1 scn 10 10 Td (a) Tj ET"),
            vec![colored(
                &[Side::TextFill, Side::PathFill],
                x_test(),
                NewColor::Gray(0.3),
            )],
            format!("{bg}BT /T3 40 Tf /X cs 1 scn 10 10 Td 0.3 g (a) Tj /X cs 1 scn ET"),
        ),
        (
            "color_stencil",
            format!("{bg}/X cs 1 scn q 50 0 0 50 25 25 cm /St Do Q"),
            vec![colored(
                &[Side::Stencil],
                x_test(),
                NewColor::Cmyk([0.0, 0.0, 1.0, 0.0]),
            )],
            format!("{bg}/X cs 1 scn q 50 0 0 50 25 25 cm q 0 0 1 0 k /St Do Q Q"),
        ),
        (
            "color_new",
            format!("{bg}0.5 g 20 20 60 60 re f"),
            vec![colored(
                &[Side::PathFill],
                vec![ColorTest::Family(Family::DeviceGray)],
                sep("S168Y", new([0.3, 0.0, 0.0, 0.7]), Tint::Value(0.8)),
            )],
            format!("{bg}q /S cs 0.8 scn 20 20 60 60 re f Q"),
        ),
    ];
    for (name, content, rules, twin) in cases {
        let input = page_with(&content, &res, &extra);
        let (out, plan) = edited(&input, &rules);
        assert!(!plan.is_empty(), "{name}");
        let twin = page_with(&twin, &res, &extra);
        let got = plates(&out);
        assert_eq!(got, plates(&twin), "{name}");
        assert_ne!(got, plates(&input), "{name}: the edit is visible");
        dump(name, &input, &out, &twin);
    }
}

/// Resources and objects: a form `F` (11) without its own colour, a soft mask group (10) and the
/// cells of a coloured (12) and an uncoloured (13) tiling pattern call `F` with the content
/// `inner`; the pattern `Q` (14) — by its own cell without `F`.
fn mask_cell_doc(content: &str, inner: &str) -> Vec<u8> {
    let calls = "<</XObject <</F 11 0 R>>>>";
    let tiling = |paint: u8, body: &[u8], res: &str| {
        common::stream(
            &format!(
                "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 /Resources {res}"
            ),
            body,
        )
    };
    let res = format!(
        "<</XObject <</F 11 0 R>> /ExtGState <</M <</SMask <</S /Luminosity /G 10 0 R>>>>>> \
         /Pattern <</P 12 0 R /U 13 0 R /Q 14 0 R>> \
         /ColorSpace <</PG [/Pattern /DeviceGray] /CX {} /CY {}>>>>",
        sep_array("X"),
        sep_array("Y")
    );
    page_with(
        content,
        &res,
        &[
            (
                10,
                common::form(
                    inner.as_bytes(),
                    calls,
                    " /Group <</S /Transparency /CS /DeviceGray>>",
                ),
            ),
            (11, common::form(b"0 0 10 10 re f", "<<>>", "")),
            (12, tiling(1, inner.as_bytes(), calls)),
            (13, tiling(2, inner.as_bytes(), calls)),
            (14, tiling(1, b"0 0 0 1 k 0 0 5 5 re f", "<<>>")),
        ],
    )
}

/// A form place executed both from a page and in a soft mask group or a tiling pattern cell
/// (coloured and uncoloured), and a pattern fill — unselected executions by colour (`design.md` §5,
/// T7): a colour edit that diverges from them — `parts.context`; one equal to them — passes,
/// `masks` and `cells` — as before.
#[test]
fn color_place_also_in_mask_or_cell() {
    let gray = colored(
        &[Side::PathFill],
        vec![ColorTest::Family(Family::DeviceGray)],
        NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
    );
    for content in [
        "q /M gs Q 0.5 g /F Do",
        "/Pattern cs /P scn 0 0 100 100 re f 0.5 g /F Do",
        "/PG cs 0.5 /U scn 0 0 100 100 re f 0.5 g /F Do",
    ] {
        let input = mask_cell_doc(content, "/F Do");
        assert_eq!(
            planned(&input, std::slice::from_ref(&gray))
                .err()
                .as_deref(),
            Some("parts.context"),
            "{content}"
        );
    }
    // Two calls of a form: a pattern fill and the colour X; the tint Same X → Y — `parts.context`.
    let same = colored(
        &[Side::PathFill],
        vec![ColorTest::Colorant {
            name: "X".to_string(),
            range: None,
            alone: false,
        }],
        sep("Y", new([0.0, 0.0, 1.0, 0.0]), Tint::Same),
    );
    let both = mask_cell_doc("/Pattern cs /Q scn /F Do /CX cs 1 scn /F Do", "/F Do");
    assert_eq!(
        planned(&both, std::slice::from_ref(&same)).err().as_deref(),
        Some("parts.context")
    );
    let only = mask_cell_doc("/CX cs 1 scn /F Do", "/F Do");
    let (out, plan) = edited(&only, std::slice::from_ref(&same));
    assert_eq!(counts(&plan, Side::PathFill), (1, 1, 0));
    assert!(data(&out, 11).starts_with("q /pdfe1 cs 1 scn\n0 0 10 10 re f\nQ"));
    // An edit equal to the values in the mask and the cell passes.
    let cyan = colored(
        &[Side::PathFill],
        vec![ColorTest::Components {
            family: Family::DeviceCmyk,
            ranges: vec![[1.0, 1.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]],
        }],
        NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
    );
    let input = mask_cell_doc(
        "q /M gs Q /Pattern cs /P scn 0 0 100 100 re f 1 0 0 0 k /F Do",
        "0 0 0 1 k /F Do",
    );
    let (out, plan) = edited(&input, std::slice::from_ref(&cyan));
    assert_eq!(counts(&plan, Side::PathFill), (1, 1, 0));
    assert_eq!(
        (
            plan.report().masks,
            plan.report().cells,
            plan.report().parts
        ),
        (1, 2, 1)
    );
    assert_eq!(data(&out, 11), "q 0 0 0 1 k\n0 0 10 10 re f\nQ");
}
