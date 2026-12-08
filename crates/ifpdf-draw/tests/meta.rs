//! `/Info` and XMP (brief S1-27, R6; A3).
mod common;

use common::{data, dict, draw, new_doc, page, reference, reopen};
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_cos::{Dict, ObjId, Object};
use ifpdf_draw::{ErrorKind, Info, PdfDate, Trapped};
use ifpdf_model::{Bytes, Document, Limits};

fn keys(dict: &Dict) -> Vec<String> {
    dict.iter()
        .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
        .collect()
}

fn utf16(text: &str) -> Vec<u8> {
    let mut out = vec![0xfe, 0xff];
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_be_bytes());
    }
    out
}

fn date(offset_minutes: i16) -> PdfDate {
    PdfDate {
        year: 2026,
        month: 11,
        day: 30,
        hour: 12,
        minute: 0,
        second: 0,
        offset_minutes,
    }
}

fn info_of(doc: &Document) -> (ObjId, Dict) {
    let id = reference(doc.store().trailer(), b"Info");
    (id, dict(doc, id))
}

/// A page, so that the document can be written.
fn one_page(draw: &mut ifpdf_draw::Draw, doc: &mut Document) {
    let drawing = draw.canvas().finish();
    draw.page(doc, &page(), drawing).unwrap();
}

#[test]
fn info_strings_dates_and_order() {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = Info {
        title: Some("Sheet (1) \\ A4".into()),
        author: Some("Илья".into()),
        subject: Some("Ключ 𝄞".into()),
        keywords: Some(String::new()),
        creator: Some("pdfe".into()),
        producer: None,
        creation_date: Some(date(180)),
        mod_date: Some(date(0)),
        trapped: Some(Trapped::True),
        custom: vec![("Job".into(), "42".into())],
    };
    // Before the first page (A3).
    let committed = draw.set_info(&mut doc, &info).unwrap();
    assert!(committed.warnings.is_empty());
    one_page(&mut draw, &mut doc);
    let (bytes, back) = reopen(&doc);
    let (_, written) = info_of(&back);
    assert_eq!(
        keys(&written),
        [
            "Title",
            "Author",
            "Subject",
            "Creator",
            "CreationDate",
            "ModDate",
            "Trapped",
            "Job"
        ]
    );
    // Latin — a literal as is; Cyrillic and a character outside the BMP — UTF-16BE with a BOM, the
    // surrogate pair D834 DD1E.
    assert_eq!(
        written.get(b"Title"),
        Some(&Object::Str(b"Sheet (1) \\ A4".to_vec()))
    );
    assert_eq!(written.get(b"Author"), Some(&Object::Str(utf16("Илья"))));
    let subject = utf16("Ключ 𝄞");
    assert_eq!(&subject[subject.len() - 4..], [0xd8, 0x34, 0xdd, 0x1e]);
    assert_eq!(written.get(b"Subject"), Some(&Object::Str(subject)));
    // §7.9.4: without the trailing apostrophe; offset 0 — `Z`.
    assert_eq!(
        written.get(b"CreationDate"),
        Some(&Object::Str(b"D:20261130120000+03'00".to_vec()))
    );
    assert_eq!(
        written.get(b"ModDate"),
        Some(&Object::Str(b"D:20261130120000Z".to_vec()))
    );
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("(D:20261130120000+03'00)"));
    assert!(text.contains("/Trapped /True"));
    // A negative offset with minutes.
    let mut doc = new_doc();
    let mut later = date(-330);
    later.minute = 7;
    let info = Info {
        creation_date: Some(later),
        ..Info::default()
    };
    draw_fresh().set_info(&mut doc, &info).unwrap();
    let (_, written) = info_of(&doc);
    assert_eq!(
        written.get(b"CreationDate"),
        Some(&Object::Str(b"D:20261130120700-05'30".to_vec()))
    );
}

fn draw_fresh() -> ifpdf_draw::Draw {
    draw()
}

#[test]
fn info_refusals() {
    let mut doc = new_doc();
    let mut draw = draw();
    let mut february = date(0);
    february.month = 2;
    february.day = 29;
    let mut far = date(0);
    far.offset_minutes = 1440;
    for (info, code) in [
        (
            Info {
                creation_date: Some(february),
                ..Info::default()
            },
            "draw.date",
        ),
        (
            Info {
                mod_date: Some(far),
                ..Info::default()
            },
            "draw.date",
        ),
        (
            Info {
                custom: vec![("Title".into(), "x".into())],
                ..Info::default()
            },
            "draw.info",
        ),
        (
            Info {
                custom: vec![("A".into(), "x".into()), ("A".into(), "y".into())],
                ..Info::default()
            },
            "draw.info",
        ),
    ] {
        let error = draw.set_info(&mut doc, &info).unwrap_err();
        assert_eq!((error.kind, error.code), (ErrorKind::Usage, code));
    }
    assert!(doc.store().trailer().get(b"Info").is_none());
    // 2024 is a leap year.
    february.year = 2024;
    let info = Info {
        creation_date: Some(february),
        ..Info::default()
    };
    draw.set_info(&mut doc, &info).unwrap();
}

/// A document with `/Info` in the trailer: `info` — the body of object 4 or a direct dictionary.
fn with_info(info: &str, indirect: bool, metadata: bool) -> Document {
    let mut builder = Builder::new("1.7");
    let catalog = if metadata {
        "<< /Type /Catalog /Pages 2 0 R /Metadata 5 0 R >>"
    } else {
        "<< /Type /Catalog /Pages 2 0 R >>"
    };
    let mut rows = vec![(0, Row::Free(65535))];
    let mut bodies: Vec<(u32, Vec<u8>)> = vec![
        (1, catalog.as_bytes().to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> >>".to_vec(),
        ),
    ];
    if indirect {
        bodies.push((4, info.as_bytes().to_vec()));
    }
    if metadata {
        bodies.push((
            5,
            b"<< /Type /Metadata /Subtype /XML /Length 5 >>\nstream\n<x/>\n\nendstream".to_vec(),
        ));
    }
    for (number, body) in &bodies {
        let at = builder.obj(*number, 0, body);
        rows.push((*number, Row::At(at, 0)));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let reference = if indirect {
        "4 0 R".to_string()
    } else {
        info.to_string()
    };
    let xref = builder.table(
        &rows,
        &format!("/Size {size} /Root 1 0 R /Info {reference}"),
    );
    builder.startxref(xref);
    Document::open(Bytes::from(builder.0), &Limits::default()).unwrap()
}

#[test]
fn existing_info_is_edited_in_place() {
    let mut doc = with_info(
        "<< /Title (Old title) /Foreign (keep) /Producer (Old producer) >>",
        true,
        false,
    );
    let mut draw = draw();
    let info = Info {
        title: Some("New".into()),
        producer: Some(String::new()),
        ..Info::default()
    };
    let committed = draw.set_info(&mut doc, &info).unwrap();
    assert!(committed.warnings.is_empty());
    let (bytes, back) = reopen(&doc);
    let (id, written) = info_of(&back);
    assert_eq!(id, ObjId::new(4, 0));
    assert_eq!(keys(&written), ["Title", "Foreign"]);
    assert_eq!(
        written.get(b"Foreign"),
        Some(&Object::Str(b"keep".to_vec()))
    );
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("Old title") && !text.contains("Old producer"));
}

#[test]
fn metadata_present_warns_and_refuses_xmp() {
    let mut doc = with_info("<< /Title (T) >>", true, true);
    let mut draw = draw();
    let info = Info {
        title: Some("New".into()),
        ..Info::default()
    };
    let committed = draw.set_info(&mut doc, &info).unwrap();
    let codes: Vec<_> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.info_xmp"]);
    let error = draw.set_xmp(&mut doc, &info).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Unsupported, "draw.xmp_exists")
    );
}

fn full_info(trapped: Trapped) -> Info {
    Info {
        title: Some("Лист <1> & \"2\"".into()),
        author: Some("Ilya's".into()),
        subject: Some("Subject".into()),
        keywords: Some("a, b".into()),
        creator: Some("pdfe".into()),
        producer: Some("ifpdf-draw".into()),
        creation_date: Some(date(180)),
        mod_date: Some(date(0)),
        trapped: Some(trapped),
        custom: Vec::new(),
    }
}

/// The XMP packet of the document: a stream without `/Filter`.
fn packet(doc: &Document) -> String {
    let id = reference(doc.catalog(), b"Metadata");
    let stream = dict(doc, id);
    assert_eq!(keys(&stream)[..2], ["Type", "Subtype"]);
    assert!(stream.get(b"Filter").is_none());
    String::from_utf8(data(doc, id)).unwrap()
}

#[test]
fn xmp_packet_values() {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = full_info(Trapped::False);
    draw.set_info(&mut doc, &info).unwrap();
    draw.set_xmp(&mut doc, &info).unwrap();
    one_page(&mut draw, &mut doc);
    let (_, back) = reopen(&doc);
    let xmp = packet(&back);
    assert!(xmp.starts_with("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>"));
    assert!(xmp.ends_with("<?xpacket end=\"w\"?>"));
    for part in [
        "<dc:format>application/pdf</dc:format>",
        "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Лист &lt;1&gt; &amp; &quot;2&quot;</rdf:li></rdf:Alt></dc:title>",
        "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">Subject</rdf:li></rdf:Alt></dc:description>",
        "<dc:creator><rdf:Seq><rdf:li>Ilya&apos;s</rdf:li></rdf:Seq></dc:creator>",
        "<pdf:Keywords>a, b</pdf:Keywords>",
        "<pdf:Producer>ifpdf-draw</pdf:Producer>",
        "<pdf:Trapped>False</pdf:Trapped>",
        "<xmp:CreatorTool>pdfe</xmp:CreatorTool>",
        "<xmp:CreateDate>2026-11-30T12:00:00+03:00</xmp:CreateDate>",
        "<xmp:ModifyDate>2026-11-30T12:00:00Z</xmp:ModifyDate>",
    ] {
        assert!(xmp.contains(part), "no {part}");
    }
    assert!(!xmp.contains("xmpMM:"));
    // Metadata is PDF 1.4 (Table 28).
    assert!(back.version() >= ifpdf_cos::Version { major: 1, minor: 4 });
    let report = common::required::check(&back);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
    assert!(report.checked.contains_key("315") && report.checked.contains_key("317"));
    // `Unknown` — no `pdf:Trapped` pair.
    let mut doc = new_doc();
    draw_fresh()
        .set_xmp(&mut doc, &full_info(Trapped::Unknown))
        .unwrap();
    assert!(!packet(&doc).contains("pdf:Trapped"));
    // A character outside XML 1.0 — a refusal.
    let bad = Info {
        title: Some("a\u{1}b".into()),
        ..Info::default()
    };
    let mut doc = new_doc();
    let error = draw_fresh().set_xmp(&mut doc, &bad).unwrap_err();
    assert_eq!(error.code, "draw.xmp");
    assert!(doc.catalog().get(b"Metadata").is_none());
}

#[test]
fn core_error_code_not_repeated_in_message() {
    // An `/Info` key with the byte 0 — a core refusal: the code is in `code`, not in the text.
    let mut doc = common::new_doc();
    let mut draw = common::draw();
    let info = ifpdf_draw::Info {
        custom: vec![("a\u{0}b".into(), "x".into())],
        ..ifpdf_draw::Info::default()
    };
    let error = draw.set_info(&mut doc, &info).unwrap_err();
    assert!(error.code.starts_with("pdf."), "{error:?}");
    assert!(!error.message.contains(error.code), "{error:?}");
    assert_eq!(error.to_string().matches(error.code).count(), 1, "{error}");
}

#[test]
fn xmp_follows_merged_info() {
    // `set_xmp` without `set_info`: the same commit writes `/Info`, the values match.
    let mut doc = new_doc();
    let info = full_info(Trapped::True);
    let committed = draw_fresh().set_xmp(&mut doc, &info).unwrap();
    assert!(committed.warnings.is_empty(), "{:?}", committed.warnings);
    let mut with_info_first = new_doc();
    let mut draw = draw_fresh();
    draw.set_info(&mut with_info_first, &info).unwrap();
    draw.set_xmp(&mut with_info_first, &info).unwrap();
    one_page(&mut draw_fresh(), &mut doc);
    one_page(&mut draw_fresh(), &mut with_info_first);
    assert_eq!(reopen(&doc).0, reopen(&with_info_first).0);
    // A foreign `/Info` (PDFDocEncoding, §7.9.4 dates, an incomplete date, a non-string) and a call
    // with only `/Producer`: the packet is from the resulting `/Info`.
    let mut doc = with_info(
        "<< /Title (A\\200B\\240) /Author <FEFF041B> /CreationDate (D:20250102030405+01'30') \
         /ModDate (D:2025) /Subject 7 /Trapped /True >>",
        true,
        false,
    );
    let info = Info {
        producer: Some("pdfe".into()),
        ..Info::default()
    };
    let committed = draw_fresh().set_xmp(&mut doc, &info).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.xmp_value"], "/Subject is not a string");
    let (_, back) = reopen(&doc);
    let (_, written) = info_of(&back);
    assert_eq!(
        written.get(b"Producer"),
        Some(&Object::Str(b"pdfe".to_vec()))
    );
    assert!(written.get(b"Title").is_some());
    let xmp = packet(&back);
    for part in [
        "<rdf:li xml:lang=\"x-default\">A\u{2022}B\u{20ac}</rdf:li>",
        "<dc:creator><rdf:Seq><rdf:li>Л</rdf:li></rdf:Seq></dc:creator>",
        "<pdf:Producer>pdfe</pdf:Producer>",
        "<pdf:Trapped>True</pdf:Trapped>",
        "<xmp:CreateDate>2025-01-02T03:04:05+01:30</xmp:CreateDate>",
        "<xmp:ModifyDate>2025</xmp:ModifyDate>",
    ] {
        assert!(xmp.contains(part), "no {part}: {xmp}");
    }
    assert!(!xmp.contains("dc:description"));
}

#[test]
fn xmp_skips_values_outside_xml() {
    // Diff review of part 2, item 8: a control character in the resulting `/Info` — the value is
    // not carried into XMP (`draw.xmp_value`), the packet is written.
    let mut doc = new_doc();
    let mut draw = draw();
    one_page(&mut draw, &mut doc);
    let info = Info {
        title: Some("a\u{1}b".into()),
        author: Some("Илья".into()),
        ..Info::default()
    };
    draw.set_info(&mut doc, &info).unwrap();
    let committed = draw.set_xmp(&mut doc, &Info::default()).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.xmp_value"]);
    let text = packet(&doc);
    assert!(!text.contains("dc:title"), "{text}");
    assert!(text.contains("Илья"), "{text}");
}
