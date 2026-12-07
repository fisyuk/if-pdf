//! Бомбы output intents ядра (бриф S1-45, Г1–Г3). `#[ignore]`, release, по одному под
//! `/usr/bin/time -l`: `cargo test --release -p ifpdf-draw --test bombs -- --ignored
//! --exact <имя> --nocapture`. Время и пик RSS — в `measurements.md`.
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

/// PDF: каталог 1 с ключами `extra`, страницы 2, страница 3, затем `objects` с номера 4.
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

/// Г1: профиль ровно 16 МиБ (PSO Uncoated с CLUT, дополненный нулями, поле размера —
/// новая длина) годен для lcms и записывается; на байт больше — `Limit` (А7).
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
        "Г1: 16 МиБ — {:?}, выход {} байт",
        start.elapsed(),
        saved.bytes.len()
    );
}

/// Г2: прежний массив из 99 990 косвенных словарей с одним профилем (предел xref — 100 000
/// записей): `/S` иной — новый добавляется, тот же — все заменяются одним; линейно.
#[test]
#[ignore]
fn hundred_thousand_intents() {
    // Предел записей xref по умолчанию — 100 000 (`ifpdf_cos::Limits::entries`):
    // 99 990 намерений и 5 своих записей — наибольший вход, который модель открывает.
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
            "Г2: {COUNT} × /{subtype} — правка {edited:?}, с записью {:?}, выход {} байт",
            start.elapsed(),
            saved.bytes.len()
        );
    }
}

/// Г3: 16 Flate-бомб (распакованы — 64 МиБ нулей), затем профиль, равный новому:
/// распаковка обрывается на длине нового + 1 байт, 17-й не сравнивается — `New`.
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
            // Различные бомбы: свой первый байт.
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
    println!("Г3: вход {} байт", input.len());
    let mut doc = open(input);
    let start = Instant::now();
    let mut draw = Draw::new(DrawLimits::default());
    let id = draw.icc(srgb()).unwrap();
    let done = draw
        .apply_intent_edit(&mut doc, &IntentEdit::Replace(spec("GTS_PDFX", id)))
        .unwrap();
    assert!(matches!(done.value.profile, ProfileUse::New(_)));
    println!("Г3: правка {:?}", start.elapsed());
}
