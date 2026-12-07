//! Правка API `edit` (бриф S1-45, А1, А7, А8, А10–А15; S1-46, Р3 — поля явные): `/Info`
//! из описания профиля, ошибки профиля и входа, выход, предупреждения, детерминизм.
mod common;

use common::run as go;
use common::{
    PSO_INFO, cgats, data, described, edited, error, fogra39, intent, pdf, pdf_with, pso, remove,
    replace, srgb, stream, titled, warnings,
};
use ifpdf_cos::{Entry, File};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_output_intent::{Info, Intent};
use serde_json::Value;

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

/// А10: условие из реестра без профиля.
#[test]
fn registered_condition_without_profile() {
    let input = pdf("", &[]);
    let run = go(
        replace(Intent {
            subtype: b"GTS_PDFX".to_vec(),
            profile: None,
            condition_identifier: "FOGRA51".to_string(),
            condition: None,
            registry_name: Some("http://www.color.org".to_string()),
            info: Info::Text(None),
        }),
        &input,
    );
    let data = data(&run);
    assert_eq!(data["profile"], "none");
    let intent = &data["output_intents"][0];
    assert_eq!(intent["condition_identifier"], "FOGRA51");
    assert_eq!(intent["profile"], Value::Null);
    assert_eq!(intent["profile_components"], Value::Null);
    let doc = open(&edited(&run));
    let read = doc.output_intents().unwrap().value;
    assert_eq!(read[0].profile, None);
}

/// sRGB с тегом `desc` типа `textDescriptionType` (ICC.1:2001-04, табл. 68) — строка
/// `text` как есть: запись таблицы тегов указывает на новый тег в конце профиля.
fn with_description(text: &[u8]) -> Vec<u8> {
    let mut bytes = srgb();
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
    let offset = bytes.len() as u32;
    let mut tag = b"desc\0\0\0\0".to_vec();
    tag.extend_from_slice(&(text.len() as u32 + 1).to_be_bytes());
    tag.extend_from_slice(text);
    tag.push(0);
    tag.extend_from_slice(&[0; 8 + 3 + 67]);
    let count = u32::from_be_bytes(bytes[128..132].try_into().unwrap()) as usize;
    let entry = (0..count)
        .map(|index| 132 + 12 * index)
        .find(|&at| &bytes[at..at + 4] == b"desc")
        .unwrap();
    bytes[entry + 4..entry + 8].copy_from_slice(&offset.to_be_bytes());
    bytes[entry + 8..entry + 12].copy_from_slice(&(tag.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&tag);
    let size = bytes.len() as u32;
    bytes[0..4].copy_from_slice(&size.to_be_bytes());
    bytes
}

/// Ревью диффа М6: пустое описание — как отсутствующее; заметки разбора описания —
/// предупреждениями, когда `/Info` взят из него.
#[test]
fn profile_description_for_info() {
    let input = pdf("", &[]);
    let empty = with_description(b"  ");
    assert_eq!(
        error(&go(replace(described(&empty)), &input)),
        "ticket.invalid"
    );
    let run = go(replace(titled(&empty, "sRGB")), &input);
    assert_eq!(data(&run)["action"], "added");
    let long = with_description(&[b'a'; 1100]);
    let run = go(replace(described(&long)), &input);
    assert!(warnings(&run).contains(&"intents.profile_header".to_string()));
    let info = data(&run)["output_intents"][0]["info"].clone();
    assert_eq!(info.as_str().unwrap().len(), 1024);
    let run = go(replace(titled(&long, "x")), &input);
    assert!(!warnings(&run).contains(&"intents.profile_header".to_string()));
    let foreign = with_description(b"caf\xe9");
    let run = go(replace(described(&foreign)), &input);
    assert_eq!(data(&run)["output_intents"][0]["info"], "caf\u{FFFD}");
    assert!(warnings(&run).contains(&"intents.profile_header".to_string()));
}

/// А7: ошибка профиля — код ядра (выхода нет: отказ — `Err`).
#[test]
fn profile_errors_are_reported() {
    let input = pdf("", &[]);
    let mut link = srgb();
    link[12..16].copy_from_slice(b"link");
    let mut lab = srgb();
    lab[16..20].copy_from_slice(b"Lab ");
    for (profile, code) in [
        (link, "draw.icc_class"),
        (lab, "draw.icc_space"),
        (srgb()[..100].to_vec(), "draw.icc"),
    ] {
        let run = go(replace(described(&profile)), &input);
        assert_eq!(error(&run), code);
    }
}

/// Р3 (S1-46): предел профиля проверяет API до копии байтов — на байт больше
/// `profile_limit()` — `draw.icc` своим текстом, не текстом разбора `Draw::icc` (ревью
/// диффа П0б, мелкое 3).
#[test]
fn profile_over_the_limit() {
    let input = pdf("", &[]);
    let limit = ifpdf_output_intent::profile_limit();
    let profile = vec![0; limit + 1];
    let Err(error) = go(replace(described(&profile)), &input) else {
        panic!("нет отказа");
    };
    assert_eq!(error.code, "draw.icc");
    assert!(error.text.starts_with("ICC profile is"), "{}", error.text);
    assert!(
        error.text.contains(&(limit + 1).to_string()),
        "{}",
        error.text
    );
}

/// А8: битый набор — `pdf.malformed`; элемент без `/S` — предупреждение модели.
#[test]
fn malformed_input() {
    let input = pdf("/OutputIntents [5] ", &[]);
    let run = go(replace(described(&pso())), &input);
    assert_eq!(error(&run), "pdf.malformed");
    let input = pdf(
        "/OutputIntents [<< /OutputConditionIdentifier (Custom) /Info (x) >>] ",
        &[],
    );
    let run = go(replace(described(&pso())), &input);
    assert!(warnings(&run).contains(&"pdf.output_intent".to_string()));
    assert_eq!(data(&run)["output_intents"].as_array().unwrap().len(), 2);
}

/// А11: «ничего не изменилось» — байты входа; правка — полная запись.
#[test]
fn output_bytes() {
    // Вход собран не нашей записью: полная запись его байты не повторила бы.
    let input = pdf("", &[]);
    let custom = pdf(
        "/OutputIntents [4 0 R] ",
        &[intent("GTS_PDFX", PSO_INFO, 5), stream("/N 4", &pso())],
    );
    let profile = pso();
    let again = go(replace(described(&profile)), &custom);
    assert_eq!(data(&again)["action"], "kept");
    assert_eq!(edited(&again), custom);
    let none = go(remove(Some("GTS_PDFA1")), &custom);
    assert_eq!(data(&none)["action"], "no_match");
    assert_eq!(warnings(&none), ["intents.no_match"]);
    assert_eq!(edited(&none), custom);
    // Правка — полная запись: вход не префикс, набор читается (дописывание — продукт, тест
    // крейта `pdfe-engine-ops`; бриф S1-51, Т1).
    let written = edited(&go(replace(described(&profile)), &input));
    assert!(!written.starts_with(&input));
    let doc = open(&written);
    let read = doc.output_intents().unwrap().value;
    assert_eq!(read.len(), 1);
    assert!(read[0].profile.is_some());
}

/// XMP с `pdfxid:GTS_PDFXVersion` в `rdf:Description` или схема расширения PDF/A.
fn packet(inner: &str) -> String {
    format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfxid="http://www.npes.org/pdfx/ns/id/">{inner}</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#
    )
}

/// Файл `[X]` с XMP `xmp` (объект 6).
fn with_xmp(xmp: &[u8]) -> Vec<u8> {
    pdf(
        "/OutputIntents [4 0 R] /Metadata 6 0 R ",
        &[
            intent("GTS_PDFX", PSO_INFO, 5),
            stream("/N 4", &pso()),
            stream("/Type /Metadata /Subtype /XML", xmp),
        ],
    )
}

/// А12: заявка PDF/X — по `/Info` и разбору XMP, не поиском байтов.
#[test]
fn pdfx_claim_without_pdfx_intent() {
    let profile = pso();
    let claim = "intents.pdfx_claim".to_string();
    let info = pdf_with(
        "1.7",
        "/OutputIntents [4 0 R] ",
        "",
        &[
            intent("GTS_PDFX", PSO_INFO, 5),
            stream("/N 4", &pso()),
            b"<< /GTS_PDFXVersion (PDF/X-3:2002) >>".to_vec(),
        ],
        "/Info 6 0 R",
    );
    assert!(warnings(&go(remove(Some("GTS_PDFX")), &info)).contains(&claim));
    assert!(!warnings(&go(replace(described(&profile)), &info)).contains(&claim));
    let version = packet("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>");
    assert!(
        warnings(&go(remove(Some("GTS_PDFX")), &with_xmp(version.as_bytes()))).contains(&claim)
    );
    let mut utf16 = vec![0xFE, 0xFF];
    utf16.extend(version.encode_utf16().flat_map(u16::to_be_bytes));
    assert!(warnings(&go(remove(Some("GTS_PDFX")), &with_xmp(&utf16))).contains(&claim));
    let extension = packet(
        r#"<pdfaExtension:schemas xmlns:pdfaExtension="http://www.aiim.org/pdfa/ns/extension/" xmlns:pdfaSchema="http://www.aiim.org/pdfa/ns/schema#" xmlns:pdfaProperty="http://www.aiim.org/pdfa/ns/property#"><rdf:Bag><rdf:li rdf:parseType="Resource"><pdfaSchema:namespaceURI>http://www.npes.org/pdfx/ns/id/</pdfaSchema:namespaceURI><pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType="Resource"><pdfaProperty:name>GTS_PDFXVersion</pdfaProperty:name></rdf:li></rdf:Seq></pdfaSchema:property></rdf:li></rdf:Bag></pdfaExtension:schemas>"#,
    );
    assert!(
        !warnings(&go(
            remove(Some("GTS_PDFX")),
            &with_xmp(extension.as_bytes())
        ))
        .contains(&claim)
    );
}

/// А13: намерения страницы (PDF 2.0) — предупреждение, словарь страницы — те же байты.
#[test]
fn page_level_intents_are_left() {
    let input = pdf_with(
        "2.0",
        "",
        "/OutputIntents [4 0 R] ",
        &[intent("GTS_PDFX", PSO_INFO, 5), stream("/N 4", &pso())],
        "",
    );
    let run = go(replace(fogra39()), &input);
    assert_eq!(warnings(&run), ["intents.page_level"]);
    assert_eq!(raw(&input, 3), raw(&edited(&run), 3));
}

/// Байты тела объекта `number` в файле.
fn raw(bytes: &[u8], number: u32) -> Vec<u8> {
    let file = File::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap();
    match file.index().entries.get(&number) {
        Some(Entry::Direct { span, .. }) => file.bytes()[span.clone()].to_vec(),
        other => panic!("{number}: {other:?}"),
    }
}

/// А14: класс профиля и разные профили.
#[test]
fn class_and_profiles_warnings() {
    let input = pdf("", &[]);
    let class = "intents.class".to_string();
    let (srgb, cgats) = (srgb(), cgats());
    assert!(warnings(&go(replace(described(&srgb)), &input)).contains(&class));
    let pdfa = |profile| {
        replace(Intent {
            subtype: b"GTS_PDFA1".to_vec(),
            ..described(profile)
        })
    };
    assert!(!warnings(&go(pdfa(&srgb), &input)).contains(&class));
    assert!(warnings(&go(pdfa(&cgats), &input)).contains(&class));
    let a1 = pdf(
        "/OutputIntents [4 0 R] ",
        &[intent("GTS_PDFA1", "sRGB", 5), stream("/N 3", &srgb)],
    );
    let run = go(replace(described(&pso())), &a1);
    assert_eq!(warnings(&run), ["intents.profiles_differ"]);
    let subtype = run_subtype("GTS_PDFX2");
    assert!(subtype.contains(&"intents.subtype".to_string()));
}

fn run_subtype(subtype: &str) -> Vec<String> {
    let profile = pso();
    warnings(&go(
        replace(Intent {
            subtype: subtype.as_bytes().to_vec(),
            ..described(&profile)
        }),
        &pdf("", &[]),
    ))
}

/// А6 у правки: файл 1.3 без намерений — `intents.version`.
#[test]
fn old_header_is_reported() {
    let input = pdf_with("1.3", "", "", &[], "");
    let run = go(replace(described(&pso())), &input);
    assert_eq!(warnings(&run), ["intents.version"]);
}

/// А15: два вызова — равные байты выхода, данные и предупреждения.
#[test]
fn runs_are_deterministic() {
    let input = pdf(
        "/OutputIntents [4 0 R] ",
        &[intent("GTS_PDFA1", "sRGB", 5), stream("/N 3", &srgb())],
    );
    let first = go(replace(fogra39()), &input);
    let second = go(replace(fogra39()), &input);
    assert_eq!(edited(&first), edited(&second));
    let report = |run: &common::Run| {
        let edited = run.as_ref().unwrap();
        (
            serde_json::to_vec(&edited.data).unwrap(),
            edited.warnings.clone(),
        )
    };
    assert_eq!(report(&first), report(&second));
}
