//! S1-52 P1a: refusals of items 2, 5, 9, 10 (own code and place, the document after a failed `run`
//! — the old one), bombs (`pdf.limit`, no panic or hang) and determinism: two processes give the
//! same bytes and the same text of `Report` and `Error` with ≥ 8 places (principle 5).
use std::sync::Arc;

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId, SaveOptions};
use ifpdf_transform::{ColorTarget, Error, Limits, OutputIntentRule, Plan, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

fn plan() -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(P),
    );
    let mut target = ColorTarget::new(profile(P), sources);
    target.output_intent = Some(OutputIntentRule::Drop);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// The document: 1 — catalog (`catalog` — extra keys), 2 — pages, then a 'page,
/// content' pair per element of `pages` (`(extra keys, content)`), then `rest` —
/// from number `3 + 2·pages.len()`.
fn document(catalog: &str, pages: &[(String, Vec<u8>)], rest: Vec<Vec<u8>>) -> Document {
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 2 * i))
        .collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            kids.join(" ")
        )
        .into_bytes(),
    ];
    for (i, (extra, content)) in pages.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents {} 0 R {extra} >>",
                4 + 2 * i
            )
            .into_bytes(),
        );
        objects.push(stream("", content));
    }
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// One page; `rest` — from object 5.
fn one(catalog: &str, page: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    document(catalog, &[(page.to_string(), content.to_vec())], rest)
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// `run` refuses with the code `code` with the word `kind` in the text and a place with the word
/// `place`; the document is the old one.
fn refused(name: &str, mut doc: Document, plan: &Plan, code: &str, kind: &str, place: &str) {
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error}");
    assert!(error.message.contains(kind), "{name}: {error}");
    assert!(
        error.places.iter().any(|p| p.contains(place)),
        "{name}: {error}"
    );
    assert_eq!(saved(&doc), before, "{name}: the document is changed");
}

const FILL: &[u8] = b"0 0 1 1 re f";
const RGB_FN: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>";

fn with_space(space: &str, set: &str) -> Document {
    one(
        "",
        &format!("/Resources << /ColorSpace << /CS0 {space} >> >>"),
        format!("/CS0 cs {set} sc {}", String::from_utf8_lossy(FILL)).as_bytes(),
        vec![],
    )
}

#[test]
fn based_spaces_refused() {
    let plan = plan();
    // Indexed, `[/Pattern base]`, Separation and DeviceN are converted by P1b (`tests/spaces.rs`);
    // a short table, a function not by the alternate and DeviceN with more than 20 components — a
    // refusal (brief P1b, items 2, 4).
    let names: Vec<String> = (0..21).map(|i| format!("/S{i}")).collect();
    let ones = vec!["1"; 21].join(" ");
    let cases = [
        (
            "short Indexed table",
            "[/Indexed /DeviceRGB 1 <FF0000>]".to_string(),
            "0".to_string(),
        ),
        (
            "tint function inputs or outputs",
            "[/Separation /Spot /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1] \
             /C1 [1 0] /N 1 >>]"
                .to_string(),
            "1".to_string(),
        ),
        (
            "DeviceN with more than 20 components",
            format!(
                "[/DeviceN [{}] /DeviceRGB << /FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1] \
                 /Length 0 >> ]",
                names.join(" "),
                vec!["0 1"; 21].join(" ")
            ),
            ones,
        ),
    ];
    for (kind, space, set) in &cases {
        refused(
            kind,
            with_space(space, set),
            &plan,
            code::NOT_READY,
            kind,
            "offset",
        );
    }
}

#[test]
fn images_shadings_groups_refused() {
    let plan = plan();
    let image = one(
        "",
        "/Resources << /XObject << /Im0 5 0 R >> >>",
        b"q 1 0 0 1 0 0 cm /Im0 Do Q",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8",
            b"\xff\x00\x00",
        )],
    );
    // P2: an image converts with `image_encode`; without it, `transform.image_encode`.
    refused("image", image, &plan, code::IMAGE_ENCODE, "image", "");
    let inline = one(
        "",
        "",
        b"BI /W 1 /H 1 /CS /RGB /BPC 8 ID \xff\x00\x00 EI",
        vec![],
    );
    // P2 step 1.2: an inline image converts as an XObject does.
    refused("inline", inline, &plan, code::IMAGE_ENCODE, "image", "");
    let shading = one(
        "",
        &format!(
            "/Resources << /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB \
             /Coords [0 0 1 0] /Function {RGB_FN} >> >> >>"
        ),
        b"/Sh0 sh",
        vec![],
    );
    // P3 step 2.1: a shading written in a `/Shading` entry converts through that entry.
    let mut shading = shading;
    let report = run(&mut shading, &plan, &Limits::default()).expect("shading");
    assert_eq!(report.shadings, 1, "{report}");
    let group = one(
        "",
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        b"0.1 0.2 0.3 rg 0 0 1 1 re f",
        vec![],
    );
    // `blend: None` (brief P1v, item 2).
    refused(
        "group",
        group,
        &plan,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
}

#[test]
fn black_point_and_need_appearances_refused() {
    let plan = plan();
    let ubpc = one(
        "",
        "/Resources << /ExtGState << /GS0 << /UseBlackPtComp /ON >> >> >>",
        b"/GS0 gs 1 0 0 rg 0 0 1 1 re f",
        vec![],
    );
    refused(
        "ubpc",
        ubpc,
        &plan,
        code::NOT_READY,
        "/UseBlackPtComp",
        "GS0",
    );
    let acro = one(
        "/AcroForm << /Fields [5 0 R] /NeedAppearances true >>",
        "/Annots [5 0 R]",
        b"1 0 0 rg 0 0 1 1 re f",
        vec![
            b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (t) /Rect [0 0 5 5] /P 3 0 R \
              /DA (/Helv 0 Tf 1 0 0 rg) >>"
                .to_vec(),
        ],
    );
    refused(
        "acro",
        acro,
        &plan,
        code::NOT_READY,
        "/NeedAppearances",
        "AcroForm",
    );
}

/// A bomb: 10⁵ `cs` resources at a work limit below the number of operators — `pdf.limit`.
#[test]
fn many_color_space_resources_hit_limit() {
    let n = 100_000;
    let mut resources = String::from("/Resources << /ColorSpace <<");
    let mut content = String::new();
    for i in 0..n {
        resources.push_str(&format!(" /C{i} /DeviceRGB"));
        content.push_str(&format!("/C{i} cs 1 0 0 sc "));
    }
    resources.push_str(" >> >>");
    let mut doc = one("", &resources, content.as_bytes(), vec![]);
    let before = saved(&doc);
    let mut limits = Limits::default();
    limits.work = 50_000;
    let error = run(&mut doc, &plan(), &limits).expect_err("limit");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&doc), before);
}

/// A soft mask group inherits the caller's colour at the moment of `gs` (`ifpdf-content`: the state
/// of the mask is the state of the caller): painting in a mask with an inherited DeviceRGB — a
/// refusal with a place in the mask, the document is the old one; the mask's own colour setting
/// (`g`) — conversion goes.
#[test]
fn soft_mask_inheriting_translated_color_refused() {
    let masked = |mask: &[u8]| {
        one(
            "",
            "/Resources << /ExtGState << /E1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
            b"/DeviceRGB cs 0.2 0.5 0.9 sc /E1 gs 0 0 6 6 re f",
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
                mask,
            )],
        )
    };
    refused(
        "унаследованный цвет",
        masked(b"0 0 9 9 re f"),
        &plan(),
        code::NOT_READY,
        "soft mask inherits",
        "obj 5 0",
    );
    let mut own = masked(b"q 1 0 0 1 0 0 cm Q 0.5 g 0 0 9 9 re f");
    run(&mut own, &plan(), &Limits::default()).expect("own colour setting");
}

/// A bomb document: `roots` unused forms of the page (objects 6…), each — `/X Do` of one
/// shared form 5 of `ops` operators with no colour.
fn shared_form_bomb(roots: usize, ops: usize) -> Document {
    let mut resources = String::from("/Resources << /XObject <<");
    for i in 0..roots {
        resources.push_str(&format!(" /U{i} {} 0 R", 6 + i));
    }
    resources.push_str(" >> >>");
    let mut rest = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
        "0 0 1 1 re f ".repeat(ops / 2).as_bytes(),
    )];
    for _ in 0..roots {
        rest.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /X 5 0 R >> >>",
            b"/X Do",
        ));
    }
    one("", &resources, FILL, rest)
}

/// A bomb: a shared form of 1 000 streams without calls is walked once — the result under a work
/// limit `roots + ops` with a margin (not `roots · ops`) is the same as without a limit; a limit
/// below one form — the walk ends with `pdf.limit` with a place in that form, the document is the
/// old one.
#[test]
fn shared_form_of_uncalled_streams_walked_once() {
    let (roots, ops) = (1_000, 10_000);
    let mut doc = shared_form_bomb(roots, ops);
    let free = run(&mut doc, &plan(), &Limits::default()).expect("without a limit");
    assert_eq!(free.uncalled.unused_forms, roots, "{free}");
    let mut limits = Limits::default();
    limits.work = 10 * (roots + ops) as u64;
    assert!(limits.work < (roots * ops) as u64);
    let mut doc = shared_form_bomb(roots, ops);
    let bounded = run(&mut doc, &plan(), &limits).expect("under the limit");
    assert_eq!(bounded, free);

    let mut doc = shared_form_bomb(roots, ops);
    let before = saved(&doc);
    limits.work = (ops / 2) as u64;
    let error = run(&mut doc, &plan(), &limits).expect_err("limit");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert!(error.places.iter().any(|p| p == "obj 5 0"), "{error}");
    assert_eq!(saved(&doc), before);
}

/// A bomb: forms in forms deeper than the limit — `pdf.limit`; a form that calls itself — an end
/// with no panic.
#[test]
fn nested_forms_end_with_error() {
    // Deeper than the nesting limit of the interpreter's regions (1 024,
    // `ifpdf_content::Limits::depth`).
    let depth = 1100;
    let mut rest = Vec::new();
    for i in 0..depth {
        let next = if i + 1 < depth {
            format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i)
        } else {
            String::new()
        };
        let data = if i + 1 < depth {
            b"1 0 0 rg /F Do".to_vec()
        } else {
            b"1 0 0 rg 0 0 1 1 re f".to_vec()
        };
        rest.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {next}"),
            &data,
        ));
    }
    let mut doc = one(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        b"/F Do",
        rest,
    );
    let before = saved(&doc);
    let error = run(&mut doc, &plan(), &Limits::default()).expect_err("depth");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&doc), before);

    let looped = one(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        b"/F Do",
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /F 5 0 R >> >>",
            b"1 0 0 rg 0 0 1 1 re f /F Do",
        )],
    );
    // A cycle of forms is cut by the interpreter: the conversion ends — with a result or a `pdf.*`
    // error with the old document.
    let mut looped = looped;
    let before = saved(&looped);
    match run(&mut looped, &plan(), &Limits::default()) {
        Ok(report) => assert_eq!(report.operators, 1, "{report}"),
        Err(error) => {
            assert!(error.code.starts_with("pdf."), "{error}");
            assert_eq!(saved(&looped), before);
        }
    }
}

/// A successful conversion that drops 9 output intents and a refusal with 9 places.
fn outcome() -> String {
    let pages: Vec<(String, Vec<u8>)> = (0..9)
        .map(|i| {
            (
                String::new(),
                format!("0.{i} 0.2 0.3 rg 0 0 1 1 re f").into_bytes(),
            )
        })
        .collect();
    let first = 3 + 2 * pages.len();
    let intents: Vec<String> = (0..9)
        .map(|i| {
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (C{i}) \
                 /DestOutputProfile {} 0 R >>",
                first + i
            )
        })
        .collect();
    let pso = profile(PSO);
    let profiles: Vec<Vec<u8>> = (0..9)
        .map(|_| {
            [
                format!("<< /Length {} /N 4 >>\nstream\n", pso.len()).as_bytes(),
                &pso[..],
                b"\nendstream",
            ]
            .concat()
        })
        .collect();
    let mut doc = document(
        &format!("/OutputIntents [{}]", intents.join(" ")),
        &pages,
        profiles,
    );
    // The intents go by `Drop`: the bytes and the report text are compared (S1-211: the
    // `transform.output_intent` warning of `Keep` is gone with that rule).
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    let bytes = saved(&doc);

    let refused: Vec<(String, Vec<u8>)> = (0..9)
        .map(|i| {
            (
                format!(
                    "/Resources << /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB \
                     /Coords [0 0 1 0] /Function {RGB_FN} >> >> >>"
                ),
                // One shading under two intents: `transform.context` (P3, T7).
                format!("{} /Sh0 sh /Perceptual ri /Sh0 sh", " ".repeat(i)).into_bytes(),
            )
        })
        .collect();
    let mut bad = document("", &refused, vec![]);
    let error: Error = run(&mut bad, &plan(), &Limits::default()).expect_err("refusal");
    assert!(error.places.len() >= 8, "{error}");
    format!(
        "{report}\n{error}\n{:?}\nbytes {} {:016x}",
        error.places,
        bytes.len(),
        fnv(&bytes)
    )
}

/// FNV-1a 64: a fingerprint of the bytes for comparing processes.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn deterministic_child() {
    if std::env::var_os("S152_TRANSFORM_CHILD").is_some() {
        println!("ИТОГ<<{}>>ИТОГ", outcome());
    }
}

/// The same input and plan — the same bytes and text of `Report`/`Error` in two processes.
#[test]
fn deterministic_in_two_processes() {
    let exe = std::env::current_exe().expect("test");
    let out = std::process::Command::new(exe)
        .args([
            "deterministic_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("S152_TRANSFORM_CHILD", "1")
        .output()
        .expect("the second process");
    let text = String::from_utf8_lossy(&out.stdout);
    let theirs = text
        .split("ИТОГ<<")
        .nth(1)
        .and_then(|t| t.split(">>ИТОГ").next())
        .expect("the result of the second process");
    assert_eq!(theirs, outcome());
}

/// The operators of the stream `num` — as rows 'operands operator'.
fn stream_ops(doc: &Document, num: u32) -> Vec<String> {
    operators(doc, OpTarget::Stream(ObjId { num, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|r| format!("{:?} {}", r.operands, String::from_utf8_lossy(&r.name)))
        .collect()
}

fn form(resources: &str, content: &[u8]) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {resources} >>"),
        content,
    )
}

/// A case of a stream without calls: the name, the form's content, its resources, object 6, the
/// kind of the refusal.
type UncalledCase<'a> = (&'a str, &'a [u8], String, Vec<u8>, &'a str);

/// Diff review P1a, P1: an unused form (object 5) with an image, `sh`, a pattern, a Type 3 font or
/// `BI` with a named ICC-RGB — `transform.not_ready` with a place in the form, the document is the
/// old one (item 10 of the brief); P1c: a form in the resources of a called form, itself not
/// called, is converted as unused.
#[test]
fn uncalled_streams_refuse_what_they_cannot_translate() {
    let srgb = stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc"));
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
        b"\xff\x00\x00",
    );
    let pattern = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >>",
        b"1 0 0 rg 0 0 1 1 re f",
    );
    let type3 = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /CharProcs << >> /FirstChar 97 /LastChar 97 /Widths [1] /Resources << >> >>".to_vec();
    let cases: Vec<UncalledCase> = vec![
        (
            "изображение",
            b"0 0 1 rg /Im0 Do",
            "/XObject << /Im0 6 0 R >>".into(),
            image,
            "image",
        ),
        (
            "шейдинг",
            b"/Sh0 sh",
            format!(
                "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 0] /Function {RGB_FN} >> >>"
            ),
            b"null".to_vec(),
            "shading",
        ),
        (
            "узор",
            b"/Pattern cs /P0 scn 0 0 1 1 re f",
            "/Pattern << /P0 6 0 R >>".into(),
            pattern,
            "pattern",
        ),
        (
            "Type 3",
            b"BT /F0 1 Tf (a) Tj ET",
            "/Font << /F0 6 0 R >>".into(),
            type3,
            "Type 3",
        ),
        (
            "BI с именованным ICC",
            b"BI /W 1 /H 1 /CS /CS0 /BPC 8 ID \xff\x00\x00\nEI",
            "/ColorSpace << /CS0 [/ICCBased 6 0 R] >>".into(),
            srgb,
            "image",
        ),
    ];
    for (name, content, resources, extra, kind) in cases {
        let doc = one(
            "",
            "/Resources << /XObject << /Fm0 5 0 R >> >>",
            FILL,
            vec![form(&resources, content), extra],
        );
        refused(name, doc, &plan(), code::NOT_READY, kind, "obj 5 0");
    }
    let mut nested = one(
        "",
        "/Resources << /XObject << /Fm0 5 0 R >> >>",
        b"/Fm0 Do",
        vec![
            form("/XObject << /Fm1 6 0 R >>", FILL),
            form("", b"1 0 0 rg 0 0 1 1 re f"),
        ],
    );
    run(&mut nested, &plan(), &Limits::default()).expect("P1c");
    let lines = stream_ops(&nested, 6);
    assert!(lines.iter().any(|l| l.ends_with(" k")), "P1c: {lines:?}");
    assert!(!lines.iter().any(|l| l.ends_with(" rg")), "P1c: {lines:?}");
}

/// P3: a form under a disabled `/OC` inherits the caller's space (T9, §8.6.8): DeviceRGB — its `sc`
/// is converted into four operands; the caller's ICC-RGB — the form's `sc` before its own `cs` —
/// `transform.not_ready` with a place in the form.
#[test]
fn hidden_form_inherits_caller_space() {
    let hidden = |set: &str, extra: Vec<Vec<u8>>| {
        let mut rest = vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /OC 6 0 R",
                b"0.1 0.2 0.3 sc 0 0 3 3 re f",
            ),
            b"<< /Type /OCG /Name (L) >>".to_vec(),
        ];
        rest.extend(extra);
        one(
            "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>",
            "/Resources << /XObject << /Fm0 5 0 R >> /ColorSpace << /CS0 [/ICCBased 7 0 R] >> >>",
            format!("{set} 0.5 0.5 0.5 sc /Fm0 Do 0 0 1 1 re f").as_bytes(),
            rest,
        )
    };
    let mut rgb = hidden("/DeviceRGB cs", vec![]);
    run(&mut rgb, &plan(), &Limits::default()).expect("P3");
    let lines = stream_ops(&rgb, 5);
    let sc = lines.iter().find(|l| l.ends_with(" sc")).expect("sc");
    assert_eq!(
        sc.matches("Real(Real").count() + sc.matches("Int(").count(),
        4,
        "P3: {lines:?}"
    );
    let srgb = stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc"));
    refused(
        "ICC вызывающего",
        hidden("/CS0 cs", vec![srgb]),
        &plan(),
        code::NOT_READY,
        "caller's color space",
        "obj 5 0",
    );
}

/// A mask that inherits the colour: P4 — `sc` in an inherited DeviceRGB with no fill — a refusal
/// with a place in the mask (§8.6.8); P2 — in a mask only `sh` of its own space — conversion goes,
/// the mask byte for byte (T6).
#[test]
fn soft_mask_color_operators_and_shadings() {
    let masked = |page: &[u8], resources: &str, mask: &[u8]| {
        one(
            "",
            "/Resources << /ExtGState << /E1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
            page,
            vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >> /Resources << {resources} >>"
                ),
                mask,
            )],
        )
    };
    refused(
        "P4",
        masked(
            b"/DeviceRGB cs 1 0 0 sc /E1 gs 0 0 6 6 re f",
            "",
            b"0.5 0.5 0.5 sc 1 G 0 0 5 5 re S",
        ),
        &plan(),
        code::NOT_READY,
        "soft mask inherits",
        "obj 5 0",
    );
    let gray = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>";
    let mut shaded = masked(b"1 0 0 rg /E1 gs 0 0 6 6 re f", gray, b"/Sh0 sh");
    let before = stream_ops(&shaded, 5);
    run(&mut shaded, &plan(), &Limits::default()).expect("P2");
    assert_eq!(stream_ops(&shaded, 5), before, "P2: the mask is changed");
}

/// P5: DeviceCMYK under `/DefaultCMYK` = P (Identity) with `OPM 1` and a zero — the entry does not
/// change, rule T5 does not fire (`Visible`); a page intent with a profile ≠ P at `output_intent:
/// None` — `transform.intent_mismatch` with a place on the page (item 8).
#[test]
fn identity_default_cmyk_and_page_intents() {
    let mut doc = one(
        "",
        "/Resources << /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >> /ExtGState << /GS0 << /op true /OP true /OPM 1 >> >> >>",
        b"/GS0 gs 0 1 0 0 k 0 0 1 1 re f",
        vec![stream("/N 4", &profile(P))],
    );
    run(&mut doc, &plan(), &Limits::default()).expect("P5");
    let mut none = plan();
    if let Some(target) = none.colors.as_mut() {
        target.output_intent = None;
    }
    refused(
        "намерение страницы",
        one(
            "",
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x) /DestOutputProfile 5 0 R >>]",
            FILL,
            vec![stream("/N 4", &profile(PSO))],
        ),
        &none,
        code::INTENT_MISMATCH,
        "output intent profile differs",
        "page 1",
    );
}
