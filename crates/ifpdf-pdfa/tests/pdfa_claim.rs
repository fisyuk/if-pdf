//! Заявка PDF/A: чтение и снятие (бриф S1-60, П1, проверка `drop_pdfaid`).
mod common;

use ifpdf_conform::{Date, Edit, Options, RuleSet, Verdict};
use ifpdf_cos::filter::Work;
use ifpdf_model::{Body, Bytes, Document, Limits, Object};
use ifpdf_pdfa::{A1B, A2B, PDFAID, SET, check};

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &Limits::default()).expect("синтетика открывается")
}

/// Распакованный пакет `/Metadata` каталога.
fn packet_of(doc: &Document) -> Vec<u8> {
    let Some(Object::Ref(id)) = doc.catalog().get(b"Metadata") else {
        panic!("нет /Metadata");
    };
    let parsed = doc.get(*id).expect("читается").expect("есть");
    let Body::Stream(stream) = &parsed.body else {
        panic!("/Metadata — не поток");
    };
    let mut bytes = Vec::new();
    doc.decode(stream, 1 << 20, &mut Work::new(1 << 20), |block| {
        bytes.extend_from_slice(block)
    })
    .expect("распаковывается");
    bytes
}

/// Пакет без байтов `whole` свойств `pdfaid` — по модели входа.
fn without_pdfaid(packet: &[u8]) -> Vec<u8> {
    let model = ifpdf_xmp::parse(packet).expect("пакет разбирается");
    let mut wholes: Vec<_> = model
        .properties()
        .iter()
        .filter(|property| property.uri == PDFAID)
        .map(|property| property.whole.clone())
        .collect();
    assert!(!wholes.is_empty(), "во входе есть pdfaid");
    wholes.sort_by_key(|whole| whole.start);
    let mut out = Vec::new();
    let mut at = 0;
    for whole in wholes {
        out.extend_from_slice(&packet[at..whole.start]);
        at = whole.end;
    }
    out.extend_from_slice(&packet[at..]);
    out
}

#[test]
fn drop_claim_removes_only_pdfaid_bytes_and_check_sees_no_claim() {
    for (description, part) in [
        (common::claim_elements("2", "B"), &A2B),
        (common::claim_attributes("1", "B"), &A1B),
    ] {
        let input = common::packet(&description);
        let mut doc = open(common::minimal(Some(&input)));
        let report = check(&doc, &Options::default()).expect("проверка");
        assert_eq!(report.part, Some(part), "заявка читается");
        let claim = report.claims.first().expect("заявка").clone();

        doc.batch(|batch| SET.drop_claim(batch, &claim).map_err(|e| panic!("{e}")))
            .expect("снятие");
        assert_eq!(packet_of(&doc), without_pdfaid(&input));
        let after = check(&doc, &Options::default()).expect("проверка");
        assert_eq!(after.verdict, Verdict::NotClaimed);
        assert!(after.claims.is_empty());
    }
}

#[test]
fn maintain_does_not_touch_document() {
    let input = common::packet(&common::claim_elements("2", "B"));
    let mut doc = open(common::minimal(Some(&input)));
    let claim = check(&doc, &Options::default()).expect("проверка").claims[0].clone();
    let date = Date::parse_pdf(b"D:20260101000000Z").expect("дата");
    for edit in [Edit::Content, Edit::MetadataOnly] {
        doc.batch(|batch| {
            SET.maintain(batch, &claim, edit, &date)
                .map_err(|e| panic!("{e}"))
        })
        .expect("ведение");
    }
    assert_eq!(
        doc.store().changed().count(),
        0,
        "ведение PDF/A документ не меняет"
    );
}
