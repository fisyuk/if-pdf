//! Bombs of the core's output intents (brief S1-45, G1–G3). `#[ignore]`, release, one at a time
//! under `/usr/bin/time -l`: `cargo test --release -p ifpdf-draw --test bombs -- --ignored --exact
//! <name> --nocapture`. Time and peak RSS are in `measurements.md`.
use std::sync::Arc;
use std::time::Instant;

use ifpdf_cos::ObjId;
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_draw::{Draw, DrawLimits, IntentAction, IntentEdit, OutputIntentSpec, ProfileUse};
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};

const ICC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/"
);
const PROFILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-color/profiles/");

/// A PDF: catalog 1 with the keys `extra`, pages 2, page 3, then `objects` from number 4.
fn pdf(extra: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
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

fn srgb() -> Arc<[u8]> {
    Arc::from(std::fs::read(format!("{PROFILES}sRGB.icc")).unwrap())
}

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &Limits::default()).unwrap()
}

fn spec(subtype: &str, profile: ifpdf_draw::IccId) -> OutputIntentSpec {
    OutputIntentSpec {
        subtype: subtype.as_bytes().to_vec(),
        condition_identifier: "Custom".into(),
        condition: None,
        registry_name: None,
        info: Some("x".into()),
        profile: Some(profile),
    }
}

/// G1: a profile of exactly 16 MiB (PSO Uncoated with CLUT, padded with zeros, the size field — the
/// new length) is fit for lcms and is written; one byte more — `Limit` (A7).
#[test]
#[ignore]
fn profile_of_sixteen_mebibytes() {
    let mut bytes = std::fs::read(format!("{ICC}PSO_Uncoated_ISO12647_bas.ICC")).unwrap();
    bytes.resize(16 << 20, 0);
    let size = (bytes.len() as u32).to_be_bytes();
    bytes[0..4].copy_from_slice(&size);
    let start = Instant::now();
    let mut draw = Draw::new(DrawLimits::default());
    let id = draw.icc(Arc::from(bytes)).unwrap();
    let mut doc = open(pdf("", &[]));
    let done = draw
        .apply_intent_edit(&mut doc, &IntentEdit::Replace(spec("GTS_PDFX", id)))
        .unwrap();
    assert_eq!(done.value.action, IntentAction::Added);
    let saved = doc.save(&SaveOptions::default()).unwrap();
    println!(
        "G1: 16 MiB — {:?}, output {} bytes",
        start.elapsed(),
        saved.bytes.len()
    );
}

/// G2: a previous array of 99,990 indirect dictionaries with one profile (the xref limit is 100,000
/// entries): another `/S` — a new one is added, the same — all are replaced by one; linear.
#[test]
#[ignore]
fn hundred_thousand_intents() {
    // The default xref entries limit is 100,000 (`ifpdf_cos::Limits::entries`): 99,990 intents and
    // 5 own entries — the largest input the model opens.
    const COUNT: usize = 99_990;
    let profile = 4 + COUNT as u32;
    for (subtype, action, removed) in [
        ("GTS_PDFA1", IntentAction::Added, 0),
        ("GTS_PDFX", IntentAction::Replaced, COUNT),
    ] {
        let mut objects: Vec<Vec<u8>> = (0..COUNT)
            .map(|_| {
                format!(
                    "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier \
                     (Custom) /Info (x) /DestOutputProfile {profile} 0 R >>"
                )
                .into_bytes()
            })
            .collect();
        objects.push(stream("/N 3", &srgb()));
        let refs: Vec<String> = (0..COUNT)
            .map(|index| format!("{} 0 R", 4 + index))
            .collect();
        let input = pdf(&format!("/OutputIntents [{}] ", refs.join(" ")), &objects);
        let mut doc = open(input);
        let start = Instant::now();
        let mut draw = Draw::new(DrawLimits::default());
        let id = draw.icc(srgb()).unwrap();
        let done = draw
            .apply_intent_edit(&mut doc, &IntentEdit::Replace(spec("GTS_PDFX", id)))
            .unwrap();
        let edited = start.elapsed();
        assert_eq!(
            (done.value.action, done.value.removed, done.value.profile),
            (
                action,
                removed,
                ProfileUse::Existing(ObjId::new(profile, 0))
            )
        );
        let saved = doc.save(&SaveOptions::default()).unwrap();
        println!(
            "G2: {COUNT} × /{subtype} — edit {edited:?}, with the write {:?}, output {} bytes",
            start.elapsed(),
            saved.bytes.len()
        );
    }
}

/// G3: 16 Flate bombs (decompressed — 64 MiB of zeros), then a profile equal to the new one:
/// decompression is cut off at the length of the new one + 1 byte, the 17th is not compared —
/// `New`.
#[test]
#[ignore]
fn sixteen_flate_bombs() {
    let count = 17usize;
    let mut objects = Vec::new();
    for index in 0..count {
        objects.push(
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (Custom) \
                 /Info (x) /DestOutputProfile {} 0 R >>",
                4 + count + index
            )
            .into_bytes(),
        );
    }
    for index in 0..count {
        if index < 16 {
            // Distinct bombs: own first byte.
            let mut data = vec![index as u8];
            data.extend_from_slice(&vec![0u8; 64 << 20]);
            objects.push(stream("/N 3 /Filter /FlateDecode", &deflate(&data)));
        } else {
            objects.push(stream("/N 3", &srgb()));
        }
    }
    let refs: Vec<String> = (0..count)
        .map(|index| format!("{} 0 R", 4 + index))
        .collect();
    let input = pdf(&format!("/OutputIntents [{}] ", refs.join(" ")), &objects);
    println!("G3: input {} bytes", input.len());
    let mut doc = open(input);
    let start = Instant::now();
    let mut draw = Draw::new(DrawLimits::default());
    let id = draw.icc(srgb()).unwrap();
    let done = draw
        .apply_intent_edit(&mut doc, &IntentEdit::Replace(spec("GTS_PDFX", id)))
        .unwrap();
    assert!(matches!(done.value.profile, ProfileUse::New(_)));
    println!("G3: edit {:?}", start.elapsed());
}
