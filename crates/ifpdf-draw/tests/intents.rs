//! Output intents of the catalog (brief S1-45, A1–A9): the place of a new item, 'change nothing', a
//! repeat of the file's profile, version, errors, broken input, untouched byte for byte.
mod common;

use std::sync::Arc;

use common::{data, draw, reopen};
use ifpdf_cos::testing::compare;
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_cos::{Dict, File, Name, ObjId, Object};
use ifpdf_draw::{
    Draw, ErrorKind, IntentAction, IntentEdit, IntentFacts, OutputIntentSpec, ProfileUse,
};
use ifpdf_model::{Bytes, Document, Limits, SaveOptions, Version};

const ICC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/"
);
const PROFILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-color/profiles/");
const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/tests/fixtures/"
);

fn file(path: String) -> Arc<[u8]> {
    Arc::from(std::fs::read(path).unwrap())
}

/// PSO Uncoated ISO12647 (basICColor): `prtr`, CMYK, ICC 2.2.
fn pso() -> Arc<[u8]> {
    file(format!("{ICC}PSO_Uncoated_ISO12647_bas.ICC"))
}

/// ISO Coated v2 (basICColor, FOGRA39): `prtr`, CMYK, ICC 2.1.
fn fogra39() -> Arc<[u8]> {
    file(format!("{PROFILES}ISOcoated_v2_bas.ICC"))
}

/// sRGB: `mntr`, RGB, ICC 2.3.
fn srgb() -> Arc<[u8]> {
    file(format!("{PROFILES}sRGB.icc"))
}

/// sGrey: `mntr`, GRAY, ICC 4.2.
fn grey_v4() -> Arc<[u8]> {
    file(format!("{PROFILES}sGrey-v4.icc"))
}

/// CGATS001: `scnr`, CMYK, ICC 2.1.
fn cgats() -> Arc<[u8]> {
    file(format!("{FIXTURES}CGATS001Compat-v2-micro.icc"))
}

const PSO_INFO: &str = "PSO Uncoated ISO12647 (basICColor)";

/// A PDF: catalog 1 with the keys `extra`, pages 2, page 3, then `objects` from number 4.
fn pdf(version: &str, extra: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let mut builder = Builder::new(version);
    let mut bodies = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {extra}>>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> >>".to_vec(),
    ];
    bodies.extend(objects.iter().cloned());
    let mut rows = vec![(0, Row::Free(65535))];
    for (index, body) in bodies.iter().enumerate() {
        let number = index as u32 + 1;
        let at = builder.obj(number, 0, body);
        rows.push((number, Row::At(at, 0)));
    }
    let xref = builder.table(&rows, &format!("/Size {} /Root 1 0 R", bodies.len() + 1));
    builder.startxref(xref);
    builder.0
}

/// A stream `<< {dict} /Length n >>` with the data as is.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// An intent dictionary `/S {s}` with `(Custom)`, `/Info` and the profile `profile`.
fn intent(s: &str, info: &str, profile: u32) -> Vec<u8> {
    format!(
        "<< /Type /OutputIntent /S /{s} /OutputConditionIdentifier (Custom) /Info ({info}) \
         /DestOutputProfile {profile} 0 R >>"
    )
    .into_bytes()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

/// `Custom` with `/Info` and a profile.
fn custom(subtype: &str, info: &str, profile: ifpdf_draw::IccId) -> OutputIntentSpec {
    OutputIntentSpec {
        subtype: subtype.as_bytes().to_vec(),
        condition_identifier: "Custom".into(),
        condition: None,
        registry_name: None,
        info: Some(info.into()),
        profile: Some(profile),
    }
}

/// An edit with the profile `bytes` in its own registry.
fn replace(
    doc: &mut Document,
    subtype: &str,
    info: &str,
    bytes: Arc<[u8]>,
) -> ifpdf_draw::IntentsEdited {
    let mut draw = draw();
    let id = draw.icc(bytes).unwrap();
    let edit = IntentEdit::Replace(custom(subtype, info, id));
    let done = draw.apply_intent_edit(doc, &edit).unwrap();
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
    done.value
}

/// A full write, the 'untouched byte for byte' check against the input (R11, A9) and open.
fn checked(input: &[u8], doc: &Document) -> (Vec<u8>, Document) {
    let (bytes, back) = reopen(doc);
    let source = File::open(Bytes::from(input.to_vec()), &Limits::default()).unwrap();
    let output = File::open(Bytes::from(bytes.clone()), &Limits::default()).unwrap();
    compare::compare(doc.store(), &output, &compare::linearization(&source)).unwrap();
    (bytes, back)
}

fn intents_array(doc: &Document) -> Vec<Object> {
    match doc.catalog().get(b"OutputIntents") {
        Some(Object::Array(items)) => items.clone(),
        other => panic!("not a direct array: {other:?}"),
    }
}

fn keys(dict: &Dict) -> Vec<String> {
    dict.iter()
        .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
        .collect()
}

fn direct(object: &Object) -> &Dict {
    match object {
        Object::Dict(dict) => dict,
        other => panic!("not a direct dictionary: {other:?}"),
    }
}

fn profile_of(dict: &Dict) -> ObjId {
    dict.get(b"DestOutputProfile")
        .and_then(Object::as_ref_id)
        .unwrap()
}

fn s_of(doc: &Document) -> Vec<Vec<u8>> {
    doc.output_intents()
        .unwrap()
        .value
        .iter()
        .map(|intent| intent.subtype.as_ref().unwrap().as_bytes().to_vec())
        .collect()
}

fn header(bytes: &[u8]) -> &[u8] {
    &bytes[..8]
}

fn changed(doc: &Document) -> usize {
    doc.store().changed().count()
}

/// A1: a file without intents — a new `GTS_PDFX` as a direct dictionary in a direct array, the
/// stream `<< /N 4 >>` with the profile bytes.
#[test]
fn adds_an_intent_to_a_file_without_intents() {
    let input = pdf("1.7", "", &[]);
    let mut doc = open(&input);
    let profile = pso();
    let done = replace(&mut doc, "GTS_PDFX", PSO_INFO, Arc::clone(&profile));
    assert_eq!((done.action, done.removed), (IntentAction::Added, 0));
    assert!(matches!(done.profile, ProfileUse::New(_)));
    assert_eq!(
        done.facts,
        IntentFacts {
            had_intents: false,
            profiles_differ: false,
            class: Some(*b"prtr"),
            size_mismatch: false,
            version_low: None,
        }
    );
    let (_, back) = checked(&input, &doc);
    let items = intents_array(&back);
    assert_eq!(items.len(), 1);
    let element = direct(&items[0]);
    assert_eq!(
        keys(element),
        [
            "Type",
            "S",
            "OutputConditionIdentifier",
            "Info",
            "DestOutputProfile"
        ]
    );
    assert_eq!(element.get(b"Info"), Some(&Object::Str(PSO_INFO.into())));
    assert_eq!(
        element.get(b"OutputConditionIdentifier"),
        Some(&Object::Str(b"Custom".to_vec()))
    );
    let stream = profile_of(element);
    let dict = common::dict(&back, stream);
    assert_eq!(dict.get(b"N"), Some(&Object::Int(4)));
    assert!(dict.get(b"Alternate").is_none());
    assert_eq!(data(&back, stream), &profile[..]);
    let read = back.output_intents().unwrap().value;
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].profile, Some(stream));
}

/// Input `[X(4), A1(5)]` as indirect dictionaries; profiles 6 (PSO), 7 (sRGB).
fn two_intents() -> Vec<u8> {
    pdf(
        "1.7",
        "/OutputIntents [4 0 R 5 0 R] ",
        &[
            intent("GTS_PDFX", PSO_INFO, 6),
            intent("GTS_PDFA1", "sRGB", 7),
            stream("/N 4", &pso()),
            stream("/N 3", &srgb()),
        ],
    )
}

/// A2: order — replacement in place of the first item with the same `/S`; a new `GTS_PDFX` — to the
/// front, another `/S` — to the end.
#[test]
fn new_element_takes_its_place() {
    let input = two_intents();
    let a1 = Object::Ref(ObjId::new(5, 0));
    let x = Object::Ref(ObjId::new(4, 0));
    // `GTS_PDFX` is replaced in place: `[new X, A1]`, the reference to A1 is the same.
    let mut doc = open(&input);
    let done = replace(&mut doc, "GTS_PDFX", "ISO Coated v2", fogra39());
    assert_eq!((done.action, done.removed), (IntentAction::Replaced, 1));
    let (_, back) = checked(&input, &doc);
    let items = intents_array(&back);
    assert_eq!(items.len(), 2);
    assert_eq!(
        direct(&items[0]).get(b"S"),
        Some(&Object::Name(Name::new("GTS_PDFX")))
    );
    assert_eq!(items[1], a1);
    // `GTS_PDFA1` — in its own place: `[X, new A1]`.
    let mut doc = open(&input);
    let done = replace(&mut doc, "GTS_PDFA1", "sRGB IEC61966-2.1", srgb());
    assert_eq!(done.action, IntentAction::Replaced);
    let (_, back) = checked(&input, &doc);
    let items = intents_array(&back);
    assert_eq!(items[0], x);
    assert_eq!(
        direct(&items[1]).get(b"S"),
        Some(&Object::Name(Name::new("GTS_PDFA1")))
    );
    // Input `[A1]`: a new `GTS_PDFX` — to the front, the profiles are different.
    let only_a1 = pdf(
        "1.7",
        "/OutputIntents [4 0 R] ",
        &[intent("GTS_PDFA1", "sRGB", 5), stream("/N 3", &srgb())],
    );
    let mut doc = open(&only_a1);
    let done = replace(&mut doc, "GTS_PDFX", PSO_INFO, pso());
    assert_eq!(done.action, IntentAction::Added);
    assert!(done.facts.profiles_differ);
    let (_, back) = checked(&only_a1, &doc);
    assert_eq!(s_of(&back), [b"GTS_PDFX".to_vec(), b"GTS_PDFA1".to_vec()]);
    assert_eq!(intents_array(&back)[1], Object::Ref(ObjId::new(4, 0)));
    // Input `[X]`: `ISO_PDFE1` — to the end.
    let only_x = pdf(
        "1.7",
        "/OutputIntents [4 0 R] ",
        &[intent("GTS_PDFX", PSO_INFO, 5), stream("/N 4", &pso())],
    );
    let mut doc = open(&only_x);
    let done = replace(&mut doc, "ISO_PDFE1", PSO_INFO, pso());
    assert_eq!(done.action, IntentAction::Added);
    let (_, back) = checked(&only_x, &doc);
    assert_eq!(s_of(&back), [b"GTS_PDFX".to_vec(), b"ISO_PDFE1".to_vec()]);
    assert_eq!(intents_array(&back)[0], Object::Ref(ObjId::new(4, 0)));
}

/// A3: 'change nothing' — the document is not touched.
#[test]
fn equal_intent_is_kept_untouched() {
    // The same `Replace` on the output of the first run.
    let mut doc = open(&pdf("1.7", "", &[]));
    replace(&mut doc, "GTS_PDFX", PSO_INFO, pso());
    let (_, mut back) = reopen(&doc);
    let done = replace(&mut back, "GTS_PDFX", PSO_INFO, pso());
    assert_eq!(done.action, IntentAction::Kept);
    assert!(matches!(done.profile, ProfileUse::Existing(_)));
    assert_eq!(changed(&back), 0);
    // A dictionary with its own keys outside Table 365, the same strings and profile.
    let foreign = pdf(
        "1.6",
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier \
         (Custom) /Info (PSO Uncoated ISO12647 \\(basICColor\\)) /Own1 (x) /Own2 5 \
         /DestOutputProfile 4 0 R >>] ",
        &[stream("/N 4", &pso())],
    );
    let mut doc = open(&foreign);
    let done = replace(&mut doc, "GTS_PDFX", PSO_INFO, pso());
    assert_eq!(
        (done.action, done.profile),
        (IntentAction::Kept, ProfileUse::Existing(ObjId::new(4, 0)))
    );
    assert_eq!(changed(&doc), 0);
    // Another string — a replacement.
    let mut doc = open(&foreign);
    let done = replace(&mut doc, "GTS_PDFX", "PSO Uncoated", pso());
    assert_eq!(done.action, IntentAction::Replaced);
    assert_eq!(done.profile, ProfileUse::Existing(ObjId::new(4, 0)));
    // Two items with the same `/S`, the first equal to the edit: `Kept` only for a single one, here
    // both are replaced by one (R2).
    let twice = pdf(
        "1.7",
        "/OutputIntents [4 0 R 5 0 R] ",
        &[
            intent("GTS_PDFX", PSO_INFO, 6),
            intent("GTS_PDFX", "ISO Coated v2", 7),
            stream("/N 4", &pso()),
            stream("/N 4", &fogra39()),
        ],
    );
    let mut doc = open(&twice);
    let done = replace(&mut doc, "GTS_PDFX", PSO_INFO, pso());
    assert_eq!(
        (done.action, done.removed, done.profile),
        (
            IntentAction::Replaced,
            2,
            ProfileUse::Existing(ObjId::new(6, 0))
        )
    );
    let (_, back) = checked(&twice, &doc);
    assert_eq!(intents_array(&back).len(), 1);
    assert_eq!(
        profile_of(direct(&intents_array(&back)[0])),
        ObjId::new(6, 0)
    );
    // `IfMissing` with an existing `/S`, `Remove` without matches.
    let input = two_intents();
    let mut doc = open(&input);
    let mut draw = draw();
    let id = draw.icc(fogra39()).unwrap();
    let done = draw
        .apply_intent_edit(
            &mut doc,
            &IntentEdit::IfMissing(custom("GTS_PDFX", "x", id)),
        )
        .unwrap();
    assert_eq!(done.value.action, IntentAction::Kept);
    let done = draw
        .apply_intent_edit(&mut doc, &IntentEdit::Remove(Some(b"ISO_PDFE1".to_vec())))
        .unwrap();
    assert_eq!(done.value.action, IntentAction::NoMatch);
    // Without changes `profiles_differ` is about the input set (PSO and sRGB are different
    // streams).
    assert!(done.value.facts.profiles_differ);
    assert_eq!(changed(&doc), 0);
}

/// A4: `IfMissing` without `/S` — as `Replace`; `Remove` by `/S` and all.
#[test]
fn if_missing_and_remove() {
    let input = pdf(
        "1.7",
        "/OutputIntents [4 0 R] ",
        &[intent("GTS_PDFA1", "sRGB", 5), stream("/N 3", &srgb())],
    );
    let mut doc = open(&input);
    let mut draw = draw();
    let id = draw.icc(pso()).unwrap();
    let done = draw
        .apply_intent_edit(
            &mut doc,
            &IntentEdit::IfMissing(custom("GTS_PDFX", PSO_INFO, id)),
        )
        .unwrap();
    assert_eq!(done.value.action, IntentAction::Added);
    let (_, back) = checked(&input, &doc);
    assert_eq!(s_of(&back), [b"GTS_PDFX".to_vec(), b"GTS_PDFA1".to_vec()]);
    // `Remove(GTS_PDFX)` — A1 remains.
    let input = two_intents();
    let mut doc = open(&input);
    let done = common::draw()
        .apply_intent_edit(&mut doc, &IntentEdit::Remove(Some(b"GTS_PDFX".to_vec())))
        .unwrap();
    assert_eq!(
        (done.value.action, done.value.removed),
        (IntentAction::Removed, 1)
    );
    let (_, back) = checked(&input, &doc);
    assert_eq!(intents_array(&back), [Object::Ref(ObjId::new(5, 0))]);
    // `Remove(None)` with an indirect array: there is no key, the array remains an object of the
    // output.
    let indirect = pdf(
        "1.7",
        "/OutputIntents 8 0 R ",
        &[
            intent("GTS_PDFX", PSO_INFO, 6),
            intent("GTS_PDFA1", "sRGB", 7),
            stream("/N 4", &pso()),
            stream("/N 3", &srgb()),
            b"[4 0 R 5 0 R]".to_vec(),
        ],
    );
    let mut doc = open(&indirect);
    let done = common::draw()
        .apply_intent_edit(&mut doc, &IntentEdit::Remove(None))
        .unwrap();
    assert_eq!(
        (done.value.action, done.value.removed),
        (IntentAction::Removed, 2)
    );
    let (bytes, back) = checked(&indirect, &doc);
    assert!(back.catalog().get(b"OutputIntents").is_none());
    let output = File::open(Bytes::from(bytes), &Limits::default()).unwrap();
    assert!(output.get(ObjId::new(8, 0)).unwrap().is_some());
}

/// A5: an equal file stream — by reference, without a new object; otherwise — a new one.
#[test]
fn equal_profile_of_the_file_is_reused() {
    // The profile of the replaced item is the same stream, no new objects.
    let input = two_intents();
    let mut doc = open(&input);
    let next = doc.store().next_id();
    let done = replace(&mut doc, "GTS_PDFX", "PSO", pso());
    assert_eq!(
        (done.action, done.profile),
        (
            IntentAction::Replaced,
            ProfileUse::Existing(ObjId::new(6, 0))
        )
    );
    assert_eq!(doc.store().next_id(), next);
    checked(&input, &doc);
    // A compressed stream with a reference in `/Filter` — is decompressed and compared (rule
    // S1-33).
    let packed = pdf(
        "1.7",
        "/OutputIntents [4 0 R] ",
        &[
            intent("GTS_PDFA1", "sRGB", 5),
            stream("/N 3 /Filter 6 0 R", &deflate(&srgb())),
            b"/FlateDecode".to_vec(),
        ],
    );
    let mut doc = open(&packed);
    let done = replace(&mut doc, "GTS_PDFX", "sRGB", srgb());
    assert_eq!(done.profile, ProfileUse::Existing(ObjId::new(5, 0)));
    assert!(!done.facts.profiles_differ);
    // Two runs with one profile: `GTS_PDFX`, then `GTS_PDFA1` — one stream.
    let mut doc = open(&pdf("1.7", "", &[]));
    let first = replace(&mut doc, "GTS_PDFX", "sRGB", srgb());
    let second = replace(&mut doc, "GTS_PDFA1", "sRGB", srgb());
    let ProfileUse::New(stream_id) = first.profile else {
        panic!("{first:?}")
    };
    assert_eq!(second.profile, ProfileUse::Existing(stream_id));
    assert!(!second.facts.profiles_differ);
    // `/N 4` for an RGB profile (as in Acrobat files) and a stream with `/F` — are not reused.
    for dict in ["/N 4", "/N 3 /F (sRGB.icc)"] {
        let input = pdf(
            "1.7",
            "/OutputIntents [4 0 R] ",
            &[intent("GTS_PDFA1", "sRGB", 5), stream(dict, &srgb())],
        );
        let mut doc = open(&input);
        let done = replace(&mut doc, "GTS_PDFX", "sRGB", srgb());
        assert!(
            matches!(done.profile, ProfileUse::New(_)),
            "{dict}: {done:?}"
        );
        assert!(done.facts.profiles_differ);
    }
}

/// A set of `distinct` distinct profiles (`/N 3`, sRGB with another last byte), followed by a
/// profile equal to sRGB; all intents are `GTS_PDFA1`.
fn many_profiles(distinct: usize) -> Vec<u8> {
    let srgb = srgb();
    let count = distinct + 1;
    let mut objects = Vec::new();
    for index in 0..count {
        objects.push(intent("GTS_PDFA1", "x", (4 + count + index) as u32));
    }
    for index in 0..count {
        let mut bytes = srgb.to_vec();
        if index < distinct {
            let last = bytes.len() - 1;
            bytes[last] ^= (index + 1) as u8;
        }
        objects.push(stream("/N 3", &bytes));
    }
    let refs: Vec<String> = (0..count)
        .map(|index| format!("{} 0 R", 4 + index))
        .collect();
    pdf(
        "1.7",
        &format!("/OutputIntents [{}] ", refs.join(" ")),
        &objects,
    )
}

/// A5: the first 16 distinct streams are compared: the 17th, equal to the new one, is not compared.
#[test]
fn only_sixteen_profiles_are_compared() {
    let mut doc = open(&many_profiles(15));
    let done = replace(&mut doc, "GTS_PDFX", "sRGB", srgb());
    assert_eq!(
        done.profile,
        ProfileUse::Existing(ObjId::new(4 + 16 + 15, 0))
    );
    let mut doc = open(&many_profiles(16));
    let done = replace(&mut doc, "GTS_PDFX", "sRGB", srgb());
    assert!(matches!(done.profile, ProfileUse::New(_)), "{done:?}");
}

/// The input version, the catalog keys, objects, the profile, the expected `version_low`.
type Case = (
    &'static str,
    &'static str,
    Vec<Vec<u8>>,
    Arc<[u8]>,
    Option<Version>,
);

/// A6: the version is not raised; `version_low` — only if the input had no intents.
#[test]
fn version_is_not_raised() {
    let cases: [Case; 4] = [
        (
            "1.3",
            "",
            vec![],
            pso(),
            Some(Version { major: 1, minor: 4 }),
        ),
        (
            "1.3",
            "/OutputIntents [4 0 R] ",
            vec![intent("GTS_PDFX", PSO_INFO, 5), stream("/N 4", &pso())],
            fogra39(),
            None,
        ),
        (
            "1.4",
            "",
            vec![],
            grey_v4(),
            Some(Version { major: 1, minor: 7 }),
        ),
        ("1.6", "", vec![], fogra39(), None),
    ];
    for (version, extra, objects, profile, low) in cases {
        let input = pdf(version, extra, &objects);
        let control = open(&input).save(&SaveOptions::default()).unwrap();
        let mut doc = open(&input);
        let done = replace(&mut doc, "GTS_PDFX", "x", profile);
        assert_eq!(done.facts.version_low, low, "{version} {extra}");
        let (bytes, _) = checked(&input, &doc);
        assert_eq!(header(&bytes), header(&control.bytes), "{version}");
    }
}

fn error_of(doc: &mut Document, spec: OutputIntentSpec) -> (ErrorKind, &'static str) {
    let mut draw = draw();
    let error = draw
        .apply_intent_edit(doc, &IntentEdit::Replace(spec))
        .unwrap_err();
    assert_eq!(changed(doc), 0);
    (error.kind, error.code)
}

/// A7: call errors; the document does not change.
#[test]
fn spec_errors_leave_the_document() {
    let mut doc = open(&two_intents());
    let mut draw = Draw::new(ifpdf_draw::DrawLimits::default());
    let id = draw.icc(pso()).unwrap();
    let base = custom("GTS_PDFX", PSO_INFO, id);
    let mut run = |spec: OutputIntentSpec| {
        let error = draw
            .apply_intent_edit(&mut doc, &IntentEdit::Replace(spec))
            .unwrap_err();
        (error.kind, error.code)
    };
    let usage = |code| (ErrorKind::Usage, code);
    // Without a profile and without a registry; `Custom` with a registry — without a profile or
    // without `/Info`.
    let registry = Some("http://www.color.org".to_string());
    for spec in [
        OutputIntentSpec {
            condition_identifier: "FOGRA39".into(),
            profile: None,
            ..base.clone()
        },
        OutputIntentSpec {
            registry_name: registry.clone(),
            profile: None,
            ..base.clone()
        },
        OutputIntentSpec {
            registry_name: registry.clone(),
            info: None,
            ..base.clone()
        },
    ] {
        assert_eq!(run(spec), usage("draw.intent_profile"));
    }
    // `/S` empty, 128 bytes, with a space; an empty `/OutputConditionIdentifier`.
    for subtype in [Vec::new(), vec![b'A'; 128], b"GTS PDFX".to_vec()] {
        assert_eq!(
            run(OutputIntentSpec {
                subtype,
                ..base.clone()
            }),
            usage("draw.intent")
        );
    }
    assert_eq!(
        run(OutputIntentSpec {
            condition_identifier: String::new(),
            ..base.clone()
        }),
        usage("draw.intent")
    );
    // A string after encoding: 32,767 bytes — allowed, 32,768 — not (ASCII and UTF-16).
    for (text, ok) in [
        ("a".repeat(32_767), true),
        ("a".repeat(32_768), false),
        ("я".repeat(16_382), true),
        ("я".repeat(16_383), false),
    ] {
        let spec = OutputIntentSpec {
            condition: Some(text),
            ..base.clone()
        };
        if ok {
            let mut copy = open(&two_intents());
            let mut own = common::draw();
            let id = own.icc(pso()).unwrap();
            own.apply_intent_edit(
                &mut copy,
                &IntentEdit::Replace(OutputIntentSpec {
                    profile: Some(id),
                    ..spec
                }),
            )
            .unwrap();
        } else {
            assert_eq!(run(spec), usage("draw.intent"));
        }
    }
    assert_eq!(changed(&doc), 0);
    // A profile of another registry.
    let other = common::draw().icc(pso()).unwrap();
    assert_eq!(
        error_of(&mut doc, custom("GTS_PDFX", PSO_INFO, other)),
        (ErrorKind::Usage, "draw.wrong_draw")
    );
}

/// A7: a profile of class `abst` and beyond the limit — the refusal of `Draw::icc` (class `link`,
/// space `Lab `, truncated — `images.rs`, `icc_registry`); a size field not equal to the length in
/// a profile fit for lcms — `size_mismatch`.
#[test]
fn profile_checks() {
    let mut draw = draw();
    let mut abst = srgb().to_vec();
    abst[12..16].copy_from_slice(b"abst");
    let error = draw.icc(Arc::from(abst)).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Unsupported, "draw.icc_class")
    );
    let mut big = pso().to_vec();
    big.resize((16 << 20) + 1, 0);
    let size = (big.len() as u32).to_be_bytes();
    big[0..4].copy_from_slice(&size);
    let error = draw.icc(Arc::from(big)).unwrap_err();
    assert_eq!((error.kind, error.code), (ErrorKind::Limit, "draw.icc"));
    let mut longer = srgb().to_vec();
    longer.extend_from_slice(&[0; 4]);
    let mut doc = open(&pdf("1.7", "", &[]));
    let done = replace(&mut doc, "GTS_PDFX", "sRGB", Arc::from(longer));
    assert!(done.facts.size_mismatch);
    assert_eq!(done.facts.class, Some(*b"mntr"));
    let mut doc = open(&pdf("1.7", "", &[]));
    let done = replace(&mut doc, "GTS_PDFX", "CGATS", cgats());
    assert_eq!(
        (done.facts.size_mismatch, done.facts.class),
        (false, Some(*b"scnr"))
    );
}

/// A8: a broken set — `pdf.malformed`, as for `info`; an item without `/S` stays.
#[test]
fn malformed_set() {
    // `/OutputIntents` not an array — a refusal already at open (the model, as for `info`).
    let error = Document::open(
        Bytes::from(pdf("1.7", "/OutputIntents (x) ", &[])),
        &Limits::default(),
    )
    .unwrap_err();
    assert_eq!(error.code(), "pdf.malformed");
    for (extra, objects) in [
        ("/OutputIntents [5] ", vec![]),
        (
            "/OutputIntents [<< /S /GTS_PDFX /DestOutputProfile << /N 4 >> >>] ",
            vec![],
        ),
    ] {
        let mut doc = open(&pdf("1.7", extra, &objects));
        let mut draw = draw();
        let id = draw.icc(pso()).unwrap();
        let error = draw
            .apply_intent_edit(&mut doc, &IntentEdit::Replace(custom("GTS_PDFX", "x", id)))
            .unwrap_err();
        assert_eq!(error.code, "pdf.malformed", "{extra}");
        assert_eq!(changed(&doc), 0);
    }
    // `/DestOutputProfile` refers to a missing object: the key is absent (ISO 32000-2 §7.3.10;
    // S1-95 P2, G1), the item is read and replaced.
    let mut doc = open(&pdf(
        "1.7",
        "/OutputIntents [4 0 R] ",
        &[b"<< /S /GTS_PDFX /DestOutputProfile 9 0 R >>".to_vec()],
    ));
    let done = replace(&mut doc, "GTS_PDFX", PSO_INFO, pso());
    assert_eq!((done.action, done.removed), (IntentAction::Replaced, 1));
    let input = pdf(
        "1.7",
        "/OutputIntents [<< /OutputConditionIdentifier (Custom) /Info (x) >>] ",
        &[],
    );
    let mut doc = open(&input);
    let done = replace(&mut doc, "GTS_PDFX", PSO_INFO, pso());
    assert_eq!(done.action, IntentAction::Added);
    let (_, back) = checked(&input, &doc);
    let items = intents_array(&back);
    assert_eq!(items.len(), 2);
    assert!(direct(&items[1]).get(b"S").is_none());
}
