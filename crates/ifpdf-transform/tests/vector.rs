//! S1-52 P1a: vector operators, the initial colour, identity ICC = P, non-interference,
//! context (T9), streams without calls, masks (T6), overprint (T5), output intent (T10).
use std::sync::Arc;

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{ColorTarget, Limits, OutputIntentRule, Overprint, Plan, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn p() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

fn plan() -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        p(),
    );
    let mut plan = Plan::default();
    plan.colors = Some(ColorTarget::new(p(), sources));
    plan
}

fn with(f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let mut plan = plan();
    if let Some(target) = plan.colors.as_mut() {
        f(target);
    }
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

/// A document of objects 1…n: 1 — catalog (`catalog` — extra keys), 2 — pages,
/// 3 — page (`page` — extra keys), 4 — content, then `rest`.
fn doc(catalog: &str, page: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// The operators of page 1 or of the stream `id` — as rows 'operands operator'.
fn ops(doc: &Document, id: Option<u32>) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    let target = match id {
        Some(num) => OpTarget::Stream(ObjId { num, r#gen: 0 }),
        None => OpTarget::Page(&page),
    };
    operators(doc, target)
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

fn icc(bytes: &[u8], n: u8) -> Vec<u8> {
    [
        format!("<< /Length {} /N {n} >>\nstream\n", bytes.len()).as_bytes(),
        bytes,
        b"\nendstream",
    ]
    .concat()
}

/// The operand numbers in [0, 1], four components.
fn cmyk_operands(line: &str, op: &str) -> bool {
    let parts: Vec<&str> = line.split(' ').collect();
    parts.len() == 5
        && parts.last() == Some(&op)
        && parts[..4]
            .iter()
            .all(|t| t.parse::<f64>().is_ok_and(|v| (0.0..=1.0).contains(&v)))
}

#[test]
fn rgb_operators_become_cmyk() {
    let mut doc = doc(
        "",
        "",
        b"1 0 0 rg 0 0 5 5 re f 0 0 1 RG 0 0 5 5 re S",
        vec![],
    );
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    let lines = ops(&doc, None);
    assert!(cmyk_operands(&lines[0], "k"), "{lines:?}");
    assert!(cmyk_operands(&lines[3], "K"), "{lines:?}");
    assert_eq!(report.operators, 2);
}

/// The initial colour (§8.6.8): after `/DeviceRGB cs` — `/DeviceCMYK cs` and the converted
/// black `sc`; an `sc` with three operands does not remain.
#[test]
fn device_rgb_cs_gets_initial_color() {
    let mut doc = doc(
        "",
        "",
        b"/DeviceRGB cs 0 0 5 5 re f /DeviceRGB CS 0.2 0.4 0.6 SC 0 0 5 5 re S",
        vec![],
    );
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    let lines = ops(&doc, None);
    assert_eq!(lines[0], "/DeviceCMYK cs", "{lines:?}");
    assert!(cmyk_operands(&lines[1], "sc"), "{lines:?}");
    assert_ne!(lines[1], "0 0 0 1 sc");
    assert_eq!(lines[4], "/DeviceCMYK CS", "{lines:?}");
    assert!(cmyk_operands(&lines[5], "SC"), "{lines:?}");
    assert!(cmyk_operands(&lines[6], "SC"), "{lines:?}");
    assert_eq!(report.initial_colors, 2);
    assert_eq!(report.operators, 1);
}

/// T3: ICCBased = P → `/DeviceCMYK` with the same numbers; the initial `0 0 0 0` is inserted.
#[test]
fn icc_equal_to_destination_is_identity() {
    let mut doc = doc(
        "",
        "/Resources << /ColorSpace << /CS0 [/ICCBased 5 0 R] >> >>",
        b"/CS0 cs 0 0 5 5 re f 0.1 0.2 0.3 0.4 sc 0 0 5 5 re f",
        vec![icc(&p(), 4)],
    );
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    let lines = ops(&doc, None);
    assert_eq!(
        &lines[..2],
        &["/CS0 cs".to_string(), "0 0 0 0 sc".to_string()],
        "{lines:?}"
    );
    assert!(
        lines.contains(&"0.1 0.2 0.3 0.4 sc".to_string()),
        "{lines:?}"
    );
    let page = doc.page(1).expect("page").expect("page");
    let entries = page
        .resources()
        .entries(ifpdf_model::Category::ColorSpace)
        .expect("entries")
        .value;
    let cs0 = entries
        .iter()
        .find(|(n, _)| n.as_bytes() == b"CS0")
        .expect("CS0");
    assert_eq!(
        cs0.1.object().and_then(Object::as_name),
        Some(&b"DeviceCMYK"[..])
    );
    assert_eq!((report.resources, report.removed_refs), (1, 1));
}

/// Non-interference: DeviceGray and DeviceCMYK without `/Default*` — byte for byte.
#[test]
fn gray_and_cmyk_without_defaults_untouched() {
    let mut doc = doc("", "", b"0.5 g 0 0 5 5 re f 0 0 1 0 K 0 0 5 5 re S", vec![]);
    let before = saved(&doc);
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    assert_eq!(report.operators, 0);
    assert_eq!(saved(&doc), before);
}

fn form_doc(page_content: &[u8]) -> Document {
    doc(
        "",
        "/Resources << /XObject << /Fm0 5 0 R >> >>",
        page_content,
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
            b"1 0 0 rg 0 0 5 5 re f",
        )],
    )
}

/// T9: a form in two calls with different `ri` — `transform.context`, the document is the old one;
/// with the same — one edit of the form.
#[test]
fn form_context_by_intent() {
    let mut doc = form_doc(b"/Perceptual ri /Fm0 Do /RelativeColorimetric ri /Fm0 Do");
    let before = saved(&doc);
    let error = run(&mut doc, &plan(), &Limits::default()).expect_err("context");
    assert_eq!(error.code, code::CONTEXT, "{error}");
    assert_eq!(saved(&doc), before);

    let mut doc = form_doc(b"/Perceptual ri /Fm0 Do q /Fm0 Do Q");
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    assert_eq!(report.operators, 1);
    assert!(cmyk_operands(&ops(&doc, Some(5))[0], "k"));
}

/// An unselected `/AS` state — converted lexically with the initial state.
#[test]
fn unselected_appearance_state_converted() {
    let mut doc = doc(
        "",
        "/Annots [5 0 R]",
        b"",
        vec![
            b"<< /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /Rect [0 0 5 5] /F 4 /AS /Off /AP << /N << /On 6 0 R /Off 7 0 R >> >> >>".to_vec(),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 5 5]", b"1 0 0 rg 0 0 5 5 re f"),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 5 5]", b"0 g 0 0 5 5 re f"),
        ],
    );
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    assert_eq!(report.uncalled.unselected, 1);
    assert!(
        cmyk_operands(&ops(&doc, Some(6))[0], "k"),
        "{:?}",
        ops(&doc, Some(6))
    );
}

/// T6: the content of a soft mask is not converted; a stream shared with the mask is copied for
/// the page (P1d, decision 3); a `/CS0` of the page's own resources that a mask without
/// `/Resources` inherits is a shared region root: `transform.context`.
#[test]
fn soft_mask_content_untouched() {
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
        b"1 0 0 rg 0 0 5 5 re f",
    );
    let mut alone = doc(
        "",
        "/Resources << /ExtGState << /GS0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        b"/GS0 gs 0 1 0 rg 0 0 5 5 re f",
        vec![mask],
    );
    run(&mut alone, &plan(), &Limits::default()).expect("run");
    assert_eq!(ops(&alone, Some(5))[0], "1 0 0 rg");
    assert!(cmyk_operands(&ops(&alone, None)[1], "k"));

    let shared = b"/Fm0 Do /GS0 gs 0 0 5 5 re f";
    let mut doc = doc(
        "",
        "/Resources << /XObject << /Fm0 5 0 R >> /ExtGState << /GS0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        shared,
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
            b"1 0 0 rg 0 0 5 5 re f",
        )],
    );
    let report = run(&mut doc, &plan(), &Limits::default()).expect("shared");
    assert_eq!(ops(&doc, Some(5))[0], "1 0 0 rg", "mask keeps 5");
    assert!(cmyk_operands(&ops(&doc, Some(6))[0], "k"), "page copy 6");
    assert_eq!(report.copies, 1);

    // `cs /CS0` from the page's shared dictionary in a mask and outside it.
    let mut shared_dict = crate::doc(
        "",
        "/Resources << /ColorSpace << /CS0 [/ICCBased 6 0 R] >> /ExtGState << /GS0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        b"/GS0 gs /CS0 cs 0.2 0.3 0.4 sc 0 0 5 5 re f",
        vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
                b"/CS0 cs 0.9 0.9 0.9 sc 0 0 5 5 re f",
            ),
            icc(&profile(WIDE), 3),
        ],
    );
    let before = saved(&shared_dict);
    let error = run(&mut shared_dict, &plan(), &Limits::default()).expect_err("shared dict");
    assert_eq!(error.code, code::CONTEXT, "{error}");
    assert!(error.message.contains("shared region root"), "{error}");
    assert_eq!(saved(&shared_dict), before);
}

/// T5: `OP`/`op` + `OPM 1` and a zero tint after conversion: `Visible` — a DeviceN of the process
/// colourants at the setting place (P1v, item 4), `Gs` — DeviceCMYK and `transform.opm_zero`.
#[test]
fn overprint_mode_zero_tone() {
    let make = || {
        doc(
            "",
            "/Resources << /ExtGState << /GS0 << /OP true /op true /OPM 1 >> >> >>",
            b"/GS0 gs 1 0 0 rg 0 0 5 5 re f",
            vec![],
        )
    };
    let mut visible = make();
    let report = run(&mut visible, &plan(), &Limits::default()).expect("visible");
    assert_eq!(report.devicen_settings, 1, "{report}");
    let mut gs = make();
    let report = run(
        &mut gs,
        &with(|t| t.overprint = Overprint::Gs),
        &Limits::default(),
    )
    .expect("gs");
    assert!(
        report.warnings.iter().any(|w| w.code == code::OPM_ZERO),
        "{report}"
    );
}

fn intent_doc(extra: &str, rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![icc(
        &profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
        4,
    )];
    objects.extend(rest);
    doc(
        &format!(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x) /DestOutputProfile 5 0 R >>] {extra}"
        ),
        "",
        b"1 0 0 rg 0 0 5 5 re f",
        objects,
    )
}

/// T10: `None` and ≠ P — `transform.intent_mismatch`; `Keep` — a warning; `Drop` — removed, removed
/// references > 0; `Drop` with PDF/A in XMP under a foreign prefix — a refusal; `Replace` — a
/// refusal.
#[test]
fn output_intent_rules() {
    let mut doc = intent_doc("", vec![]);
    let error = run(&mut doc, &plan(), &Limits::default()).expect_err("none");
    assert_eq!(error.code, code::INTENT_MISMATCH, "{error}");

    let mut doc = intent_doc("", vec![]);
    let keep = with(|t| t.output_intent = Some(OutputIntentRule::Keep));
    let report = run(&mut doc, &keep, &Limits::default()).expect("keep");
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == code::OUTPUT_INTENT)
    );

    let mut doc = intent_doc("", vec![]);
    let drop = with(|t| t.output_intent = Some(OutputIntentRule::Drop));
    let report = run(&mut doc, &drop, &Limits::default()).expect("drop");
    assert!(report.removed_refs > 0);
    assert!(doc.catalog().get(b"OutputIntents").is_none());

    let xmp = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:zz='http://www.aiim.org/pdfa/ns/id/' zz:part='1'/></rdf:RDF></x:xmpmeta>";
    let mut doc = intent_doc(
        "/Metadata 6 0 R",
        vec![stream("/Type /Metadata /Subtype /XML", xmp)],
    );
    let before = saved(&doc);
    let error = run(&mut doc, &drop, &Limits::default()).expect_err("pdfa");
    assert_eq!(error.code, code::CLAIM, "{error}");
    assert_eq!(error.places, ["XMP pdfaid:part"], "{error}");
    assert_eq!(saved(&doc), before);

    let xmp = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:q='http://www.npes.org/pdfx/ns/id/' q:GTS_PDFXVersion='PDF/X-4'/></rdf:RDF></x:xmpmeta>";
    let mut doc = intent_doc(
        "/Metadata 6 0 R",
        vec![stream("/Type /Metadata /Subtype /XML", xmp)],
    );
    let before = saved(&doc);
    let error = run(&mut doc, &drop, &Limits::default()).expect_err("pdfx");
    assert_eq!(error.code, code::CLAIM, "{error}");
    assert_eq!(error.places, ["PDF/X-4 XMP"], "{error}");
    assert!(error.message.contains("PDF/X"), "{error}");
    assert_eq!(saved(&doc), before);

    let mut doc = intent_doc("", vec![]);
    let replace = with(|t| {
        t.output_intent = Some(OutputIntentRule::Replace {
            identifier: b"x".to_vec(),
        })
    });
    // `Replace` (P1d, decision 4): the intent gets P as a new stream in place of 5.
    run(&mut doc, &replace, &Limits::default()).expect("replace");
    let intent = intents(&doc, None).remove(0);
    assert_ne!(
        intent.get(b"DestOutputProfile"),
        Some(&Object::Ref(ObjId { num: 5, r#gen: 0 }))
    );
}

/// Output intent dictionaries of the catalog (`page: None`) or of a page, resolved.
fn intents(doc: &Document, page: Option<usize>) -> Vec<ifpdf_model::Dict> {
    let holder = match page {
        None => doc.catalog().clone(),
        Some(n) => doc.page(n).expect("page").expect("page").dict().clone(),
    };
    let list = holder
        .get(b"OutputIntents")
        .cloned()
        .unwrap_or(Object::Null);
    let Some(Object::Array(items)) = ifpdf_content::edit::resolve(doc, &list).expect("list") else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| ifpdf_content::edit::resolve_dict(doc, item).expect("intent"))
        .collect()
}

/// Output intent `Replace` (P1d, decision 4; T10): catalog and page intents get exactly `/Type`,
/// `/S`, `/DestOutputProfile` = P (an intent profile equal to P by reference, else a new stream of
/// P's bytes), `/OutputConditionIdentifier` of the rule and `/Info` = P's description; the old
/// profile is a removed reference; DeviceCMYK paints left at the CMYK target are counted in
/// `transform.output_intent`; at Gray, P of the model and no such warning; P's class off the `/S`
/// rule (an RGB P under `GTS_PDFX`) is warned.
#[test]
fn output_intent_replace() {
    let replace = |model: ifpdf_transform::Model, destination: Arc<[u8]>| {
        with(|t| {
            t.model = model;
            t.destination = destination;
            t.output_intent = Some(OutputIntentRule::Replace {
                identifier: b"FOGRA39L".to_vec(),
            });
        })
    };
    let keys = |dict: &ifpdf_model::Dict| -> Vec<Vec<u8>> {
        dict.iter().map(|(k, _)| k.as_bytes().to_vec()).collect()
    };
    let expected_keys = |info: bool| {
        let mut keys: Vec<Vec<u8>> = [
            &b"DestOutputProfile"[..],
            b"OutputConditionIdentifier",
            b"S",
            b"Type",
        ]
        .iter()
        .map(|k| k.to_vec())
        .collect();
        if info {
            keys.push(b"Info".to_vec());
        }
        keys.sort();
        keys
    };
    let description = |bytes: &[u8]| ifpdf_info::icc_header(bytes).description.expect("desc");
    let pso = profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    let input = "/OutputIntents [6 0 R]";
    let intent6 = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (old) \
                   /OutputCondition (c) /RegistryName (http://r) /Info (i) /DestOutputProfile 5 0 R \
                   /DestOutputProfileRef << /URLs [] >> /Private 1 >>";
    // CMYK: the page intent's profile 7 equals P and is taken by reference.
    let mut d = doc(
        input,
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /DestOutputProfile 7 0 R >>]",
        b"1 0 0 rg 0 0 5 5 re f 0 0 0 1 k 0 0 5 5 re f",
        vec![icc(&pso, 4), intent6.as_bytes().to_vec(), icc(&p(), 4)],
    );
    let report = run(
        &mut d,
        &replace(ifpdf_transform::Model::Cmyk, p()),
        &Limits::default(),
    )
    .expect("cmyk");
    for (place, intent) in [
        ("catalog", intents(&d, None)),
        ("page", intents(&d, Some(1))),
    ] {
        let mut got = keys(&intent[0]);
        got.sort();
        assert_eq!(got, expected_keys(true), "{place}");
        assert_eq!(
            intent[0].get(b"DestOutputProfile"),
            Some(&Object::Ref(ObjId { num: 7, r#gen: 0 })),
            "{place}"
        );
        assert_eq!(
            intent[0].get(b"OutputConditionIdentifier"),
            Some(&Object::Str(b"FOGRA39L".to_vec())),
            "{place}"
        );
        assert_eq!(
            intent[0].get(b"Info"),
            Some(&Object::Str(description(&p()).into_bytes())),
            "{place}"
        );
        assert_eq!(
            intent[0].get(b"S"),
            Some(&Object::Name(ifpdf_model::Name::new(&b"GTS_PDFX"[..])))
        );
    }
    assert_eq!(report.removed_refs, 1, "old profile 5");
    let cmyk: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == code::OUTPUT_INTENT)
        .map(|w| w.message.clone())
        .collect();
    assert_eq!(cmyk.len(), 1, "{cmyk:?}");
    assert!(cmyk[0].starts_with("1 DeviceCMYK"), "{cmyk:?}");
    // Gray: no profile equal to the gray P, so a new stream of its bytes; `GTS_PDFA1` takes
    // a `mntr` profile; DeviceCMYK converts, so no warning.
    let grey = profile("ifpdf-color/profiles/sGrey-v4.icc");
    let mut d = doc(
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile 5 0 R >>]",
        "",
        b"1 0 0 rg 0 0 5 5 re f 0 0 0 1 k 0 0 5 5 re f",
        vec![icc(&pso, 4)],
    );
    let report = run(
        &mut d,
        &replace(ifpdf_transform::Model::Gray, grey.clone()),
        &Limits::default(),
    )
    .expect("gray");
    let intent = intents(&d, None).remove(0);
    let Some(Object::Ref(id)) = intent.get(b"DestOutputProfile").cloned() else {
        panic!("profile");
    };
    assert!(id.num > 5, "new stream");
    let parsed = d.get(id).expect("get").expect("profile");
    let ifpdf_model::Body::Stream(stream) = &parsed.body else {
        panic!("stream");
    };
    assert_eq!(stream.dict.get(b"N"), Some(&Object::Int(1)));
    let mut data = Vec::new();
    d.decode(
        stream,
        usize::MAX,
        &mut ifpdf_model::filter::Work::new(usize::MAX),
        |c| data.extend_from_slice(c),
    )
    .expect("decode");
    assert_eq!(&data[..], &grey[..]);
    assert!(
        report
            .warnings
            .iter()
            .all(|w| w.code != code::OUTPUT_INTENT),
        "{:?}",
        report.warnings
    );
    // RGB under `GTS_PDFX`: the class warning names the place.
    let mut d = doc(
        input,
        "",
        b"0 0 5 5 re f",
        vec![icc(&pso, 4), intent6.as_bytes().to_vec()],
    );
    let report = run(
        &mut d,
        &replace(
            ifpdf_transform::Model::Rgb,
            profile("ifpdf-color/profiles/sRGB.icc"),
        ),
        &Limits::default(),
    )
    .expect("rgb");
    let class: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == code::OUTPUT_INTENT && w.message.contains("class"))
        .collect();
    assert_eq!(class.len(), 1, "{:?}", report.warnings);
    assert_eq!(class[0].places, ["Catalog"]);
}

/// `bytes` (a v4 profile) with the first character of its `mluc` description replaced by
/// U+00E9 (ICC.1:2022 §10.15: the text is UTF-16BE, its offset counts from the tag start).
fn accented(bytes: &[u8]) -> Arc<[u8]> {
    let at = |at: usize| {
        let four: [u8; 4] = bytes[at..at + 4].try_into().expect("4 bytes");
        u32::from_be_bytes(four) as usize
    };
    let entry = (0..at(128))
        .map(|i| 132 + 12 * i)
        .find(|&entry| &bytes[entry..entry + 4] == b"desc")
        .expect("desc tag");
    let tag = at(entry + 4);
    assert_eq!(&bytes[tag..tag + 4], b"mluc");
    let text = tag + at(tag + 24);
    let mut out = bytes.to_vec();
    out[text..text + 2].copy_from_slice(&[0x00, 0xe9]);
    out.into()
}

/// Diff review P1d–P3, G1 (decision 4: `/Info` as S1-45 writes it; ISO 32000-2 §7.9.2.2,
/// Table 401): for a profile whose description has a character outside ASCII, `Replace`
/// writes the `/Info` string `ifpdf-output-intent` writes for the same profile.
#[test]
fn output_intent_replace_info_as_s1_45() {
    use ifpdf_output_intent::{Change, Info, Intent, Options, edit};
    let grey = accented(&profile("ifpdf-color/profiles/sGrey-v4.icc"));
    let description = ifpdf_info::icc_header(&grey).description.expect("desc");
    assert!(!description.is_ascii(), "{description}");
    let make = || {
        doc(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier \
             (old) >>]",
            "",
            b"0 0 5 5 re f",
            vec![],
        )
    };
    let mut ours = make();
    let replace = with(|t| {
        t.model = ifpdf_transform::Model::Gray;
        t.destination = grey.clone();
        t.output_intent = Some(OutputIntentRule::Replace {
            identifier: b"FOGRA39L".to_vec(),
        });
    });
    run(&mut ours, &replace, &Limits::default()).expect("replace");
    let options = Options {
        change: Change::Replace(Intent {
            subtype: b"GTS_PDFA1".to_vec(),
            profile: Some(&grey),
            condition_identifier: "FOGRA39L".to_string(),
            condition: None,
            registry_name: None,
            info: Info::Description,
        }),
    };
    let theirs = edit(saved(&make()), &options).expect("S1-45");
    let theirs = intents(&theirs.doc, None).remove(0);
    assert!(theirs.get(b"Info").is_some());
    assert_eq!(
        intents(&ours, None).remove(0).get(b"Info"),
        theirs.get(b"Info")
    );
}

/// The plates of page 1: the render on P with the `sources` profiles (T2: DeviceCMYK on P with no
/// link).
fn plates(doc: &Document, plan: &Plan, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let target = plan.colors.as_ref().expect("colors");
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.bpc = target.bpc;
    options.profiles = ifpdf_render::Profiles::new(
        target.sources.gray.clone(),
        target.sources.rgb.clone(),
        target.destination.clone(),
        target.destination.clone(),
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

/// Equality of plates ('Principle' (a)): the render of the source and of the conversion, ±1 at 8
/// and 16 bits.
fn same_plates(name: &str, make: &dyn Fn() -> Document, plan: &Plan) {
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let source = make();
        let mut converted = make();
        run(&mut converted, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let a = plates(&source, plan, bits);
        let b = plates(&converted, plan, bits);
        assert_eq!(a.len(), b.len(), "{name}");
        for (plane, (x, y)) in a.iter().zip(&b).enumerate() {
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                assert!(
                    u.abs_diff(*v) <= 1,
                    "{name} {bits:?} plane {plane} sample {i}: {u} vs {v}"
                );
            }
        }
        let lines = ops(&converted, None);
        for line in &lines {
            assert!(
                !line.ends_with(" rg") && !line.ends_with(" RG") && line != "/DeviceRGB cs",
                "{name}: {line}"
            );
        }
        operand_counts(name, &lines);
    }
}

/// The operand count of `sc`/`SC`/`scn`/`SCN` (except patterns) equals the component count of the
/// current space, where it is known from the stream (§8.6.8).
fn operand_counts(name: &str, lines: &[String]) {
    let mut current: (Option<usize>, Option<usize>) = (Some(1), Some(1));
    let mut stack = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.split(' ').collect();
        let (op, operands) = parts.split_last().expect("operator");
        let known = |space: &str| match space {
            "/DeviceGray" => Some(1),
            "/DeviceRGB" => Some(3),
            "/DeviceCMYK" => Some(4),
            _ => None,
        };
        match *op {
            "q" => stack.push(current),
            "Q" => current = stack.pop().unwrap_or(current),
            "cs" => current.0 = operands.first().and_then(|s| known(s)),
            "CS" => current.1 = operands.first().and_then(|s| known(s)),
            "g" | "rg" | "k" => current.0 = Some(operands.len()),
            "G" | "RG" | "K" => current.1 = Some(operands.len()),
            "sc" | "scn" | "SC" | "SCN" => {
                let n = if op.starts_with('s') {
                    current.0
                } else {
                    current.1
                };
                let pattern = operands.last().is_some_and(|s| s.starts_with('/'));
                if let Some(n) = n
                    && !pattern
                {
                    assert_eq!(operands.len(), n, "{name}: {line}");
                }
            }
            _ => {}
        }
    }
}

const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";
const UNCOATED: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

/// An equality case: the name, the page keys, the content, objects 5…
type Case<'a> = (&'a str, &'a str, &'a [u8], Vec<Vec<u8>>);

#[test]
fn plates_equal_after_conversion() {
    let cases: Vec<Case> = vec![
        (
            "rg",
            "",
            b"0.2 0.5 0.9 rg 0 0 6 6 re f 0.9 0.1 0.3 RG 2 w 1 1 8 8 re S",
            vec![],
        ),
        (
            "rgb cs initial",
            "",
            b"/DeviceRGB cs 0 0 6 6 re f /DeviceRGB cs 0.3 0.6 0.1 sc 5 5 5 5 re f",
            vec![],
        ),
        (
            "icc rgb",
            "/Resources << /ColorSpace << /CS0 [/ICCBased 5 0 R] >> >>",
            b"/CS0 cs 0 0 6 6 re f 0.7 0.2 0.4 scn 5 5 5 5 re f",
            vec![icc(&profile(WIDE), 3)],
        ),
        (
            "icc p",
            "/Resources << /ColorSpace << /CS0 [/ICCBased 5 0 R] >> >>",
            b"/CS0 cs 0 0 6 6 re f 0.1 0.2 0.3 0.4 sc 5 5 5 5 re f",
            vec![icc(&p(), 4)],
        ),
        (
            "default rgb",
            "/Resources << /ColorSpace << /DefaultRGB [/ICCBased 5 0 R] >> >>",
            b"0.2 0.5 0.9 rg 0 0 6 6 re f",
            vec![icc(&profile(WIDE), 3)],
        ),
        (
            "default cmyk",
            "/Resources << /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >> >>",
            b"0.2 0.5 0.1 0.3 k 0 0 6 6 re f /DeviceCMYK cs 5 5 5 5 re f",
            vec![icc(&profile(UNCOATED), 4)],
        ),
        (
            "default gray",
            "/Resources << /ColorSpace << /DefaultGray [/ICCBased 5 0 R] >> >>",
            b"0.4 g 0 0 6 6 re f",
            vec![icc(&profile("ifpdf-color/profiles/sGrey-v4.icc"), 1)],
        ),
        (
            "lab",
            "/Resources << /ColorSpace << /L0 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>] >> >>",
            b"/L0 cs 50 20 -30 sc 0 0 6 6 re f",
            vec![],
        ),
        (
            "calrgb",
            "/Resources << /ColorSpace << /C0 [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>] >> >>",
            b"/C0 cs 0.3 0.6 0.2 sc 0 0 6 6 re f",
            vec![],
        ),
        (
            "perceptual",
            "",
            b"/Perceptual ri 0.2 0.5 0.9 rg 0 0 6 6 re f",
            vec![],
        ),
    ];
    for (name, page, content, rest) in cases {
        let make = || doc("", page, content, rest.clone());
        same_plates(name, &make, &plan());
    }
    let make = || doc("", "", b"0.2 0.5 0.9 rg 0 0 6 6 re f", vec![]);
    same_plates("bpc", &make, &with(|t| t.bpc = true));
}

/// Security review 2026-12-06 (engine principle 7), output intent `Replace`: an indirect
/// `/OutputIntents` array met through the catalog and the page is collected once, and the
/// collected intents count against `Limits::work`. With a work limit between 2 000 and
/// 4 000 units over the page's own work: the shared array of 2 000 intents passes (as one
/// of 2 000, not two), every item replaced; an array of 4 000 is `pdf.limit`, the document
/// bytes unchanged.
#[test]
fn output_intent_replace_shared_array_charged() {
    let replace = with(|t| {
        t.output_intent = Some(OutputIntentRule::Replace {
            identifier: b"FOGRA39L".to_vec(),
        });
    });
    let make = |count: usize, page: &str| {
        let items = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (old) >> "
            .repeat(count);
        doc(
            "/OutputIntents 5 0 R",
            page,
            b"0 0 0 1 k 0 0 5 5 re f",
            vec![format!("[{items}]").into_bytes()],
        )
    };
    let mut limits = Limits::default();
    limits.work = 3_000;
    let mut shared = make(2_000, "/OutputIntents 5 0 R");
    run(&mut shared, &replace, &limits).expect("shared array");
    let list = intents(&shared, Some(1));
    assert_eq!(list.len(), 2_000);
    assert_eq!(list, intents(&shared, None));
    for intent in &list {
        assert_eq!(
            intent.get(b"OutputConditionIdentifier"),
            Some(&Object::Str(b"FOGRA39L".to_vec()))
        );
    }
    let mut long = make(4_000, "");
    let before = saved(&long);
    let error = run(&mut long, &replace, &limits).expect_err("4 000 intents");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&long), before);
}

/// The least value of a limit (written by `set`) `make()` runs at; `run` passes at every
/// larger one.
fn least(make: &dyn Fn() -> Document, plan: &Plan, set: &dyn Fn(&mut Limits, u64)) -> u64 {
    let (mut low, mut high) = (0u64, 1u64 << 30);
    while low < high {
        let middle = low + (high - low) / 2;
        let mut limits = Limits::default();
        set(&mut limits, middle);
        if run(&mut make(), plan, &limits).is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

const MASK_GS: &str = "/ExtGState << /GS0 << /SMask << /S /Luminosity /G 5 0 R >> >> >>";

fn mask_form(content: &[u8]) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
        content,
    )
}

/// Security review 2026-12-06 (principle 7), copy on write: the walk over the region's
/// holders counts against `Limits::work`. Form 5 is the mask's group and drawn by the page,
/// so it is copied; `refs` more references in the page dictionary (a holder of the walk)
/// take at least `refs` more work.
#[test]
fn copy_walk_is_charged() {
    let make = |refs: usize| {
        move || {
            doc(
                "",
                &format!(
                    "/Resources << /XObject << /Fm0 5 0 R >> {MASK_GS} >> /Other [{}]",
                    "2 0 R ".repeat(refs)
                ),
                b"/Fm0 Do /GS0 gs 0 0 5 5 re f",
                vec![mask_form(b"1 0 0 rg 0 0 5 5 re f")],
            )
        }
    };
    let work = |make: &dyn Fn() -> Document| least(make, &plan(), &|l, v| l.work = v);
    let mut shared = make(5_000)();
    let report = run(&mut shared, &plan(), &Limits::default()).expect("shared");
    assert_eq!(report.copies, 1);
    let (few, many) = (work(&make(0)), work(&make(5_000)));
    assert!(many >= few + 5_000, "copy walk: {few} and {many}");
}

/// Security review 2026-12-06 (principle 7), copy on write: the new data of a copied stream
/// counts against `Limits::memory` together with the other new bytes of the run, not apart
/// from them. A page that converts an RGB shading needs `a` bytes (the form is the mask's
/// group only: no copy), a page whose form (4 000 bytes of content) is also drawn by the
/// page and so copied needs `b`; a page doing both needs `a + b`.
#[test]
fn copied_stream_counts_with_other_new_bytes() {
    let mut content = b"1 0 0 rg 0 0 5 5 re f".to_vec();
    content.resize(4_000, b' ');
    let make = |xobject: &'static str, page: &'static [u8]| {
        let content = content.clone();
        move || {
            doc(
                "",
                &format!("/Resources << {xobject} /Shading << /Sh0 6 0 R >> {MASK_GS} >>"),
                page,
                vec![
                    mask_form(&content),
                    b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 0] /Function \
                      << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
                        .to_vec(),
                ],
            )
        }
    };
    let memory = |make: &dyn Fn() -> Document| {
        least(make, &plan(), &|l, v| {
            l.memory = usize::try_from(v).expect("usize");
        })
    };
    let form = "/XObject << /Fm0 5 0 R >>";
    let shading = memory(&make("", b"/Sh0 sh /GS0 gs 0 0 5 5 re f"));
    let copy = memory(&make(form, b"/Fm0 Do /GS0 gs 0 0 5 5 re f"));
    let both = memory(&make(form, b"/Sh0 sh /Fm0 Do /GS0 gs 0 0 5 5 re f"));
    assert!(shading > 0 && copy >= 4_000, "{shading} and {copy}");
    assert_eq!(both, shading + copy);
}

/// Security review 2026-12-06 (principle 7), output intent `Replace`: the new profile
/// stream and the new intent dictionaries count against `Limits::memory`. A limit one byte
/// under P's size refuses the one new profile stream; a limit 100 000 bytes over it passes
/// one intent and refuses 2 000 (each new dictionary holds the identifier): `pdf.limit`,
/// the document bytes unchanged.
#[test]
fn output_intent_replace_bytes_charged() {
    let replace = with(|t| {
        t.output_intent = Some(OutputIntentRule::Replace {
            identifier: b"FOGRA39L".to_vec(),
        });
    });
    let make = |count: usize| {
        let items = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (old) >> "
            .repeat(count);
        doc(
            &format!("/OutputIntents [{items}]"),
            "",
            b"0 0 0 1 k 0 0 5 5 re f",
            vec![],
        )
    };
    let refused = |label: &str, count: usize, memory: usize| {
        let mut limits = Limits::default();
        limits.memory = memory;
        let mut d = make(count);
        let before = saved(&d);
        let error = run(&mut d, &replace, &limits).expect_err(label);
        assert_eq!(error.code, code::LIMIT, "{label}: {error}");
        assert_eq!(saved(&d), before, "{label}");
    };
    refused("profile stream", 1, p().len() - 1);
    let mut limits = Limits::default();
    limits.memory = p().len() + 100_000;
    let mut one = make(1);
    run(&mut one, &replace, &limits).expect("one intent");
    assert_eq!(intents(&one, None).len(), 1);
    refused("2 000 intents", 2_000, limits.memory);
}
