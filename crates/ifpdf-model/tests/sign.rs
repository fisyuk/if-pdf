//! Подписи при записи (бриф S1-25, Р11): когда документ подписан и какие предупреждения
//! `pdf.signature` даёт `Document::save` (полная запись). Дописывание и его правила
//! подписей — у продукта (бриф S1-51, Т1): `pdfe-incremental/tests/sign.rs`.
mod common;

use common::{MARK, build, objects, stream};
use ifpdf_model::{Bytes, Dict, Document, Limits, Name, ObjId, Object, Put, SaveOptions};

const FULL: &str = "full save makes digital signatures invalid";
const UNCHECKED: &str = "signature fields are not checked: ";
const FINAL: &str = "certifying signature forbids any edit (DocMDP P = 1, ISO 32000-1 Table 254)";

/// Страница 3 и каталог с ключами `catalog`; `extra` — прочие тела.
fn file(catalog: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let mut list = objects(&[
        (1, catalog.as_str()),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>",
        ),
    ]);
    list.push((4, stream("", MARK)));
    list.extend(objects(extra));
    build("1.7", &list, "", &[])
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

/// Тексты `pdf.signature` записи.
fn signature(doc: &Document, options: &SaveOptions) -> Vec<String> {
    doc.save(options)
        .unwrap()
        .warnings
        .into_iter()
        .filter(|warning| warning.code == "pdf.signature")
        .map(|warning| warning.text)
        .collect()
}

fn full(catalog: &str, extra: &[(u32, &str)]) -> Vec<String> {
    signature(&open(&file(catalog, extra)), &SaveOptions::default())
}

/// Правка: ключ в словаре страницы.
fn touch(doc: &mut Document) {
    doc.edit(ObjId::new(3, 0), |put| {
        if let ifpdf_model::Put::Object(Object::Dict(dict)) = put {
            dict.insert(Name::new("Rotate"), Object::Int(90));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn unsigned_document_has_no_warning() {
    assert!(full("", &[]).is_empty());
    assert!(full("/AcroForm << /Fields [] >>", &[]).is_empty());
}

#[test]
fn perms_means_signed() {
    assert_eq!(full("/Perms << /DocMDP 5 0 R >>", &[(5, "<< >>")]), [FULL]);
}

#[test]
fn append_only_flag_means_signed() {
    assert_eq!(full("/AcroForm << /Fields [] /SigFlags 3 >>", &[]), [FULL]);
    assert_eq!(
        full(
            "/AcroForm 5 0 R",
            &[(5, "<< /Fields [] /SigFlags 6 0 R >>"), (6, "2")]
        ),
        [FULL]
    );
    // Бит 1 SignaturesExist — пустое поле подписи, не подпись.
    assert!(full("/AcroForm << /Fields [] /SigFlags 1 >>", &[]).is_empty());
}

#[test]
fn signature_field_with_value_means_signed() {
    let form = "/AcroForm << /Fields [5 0 R] >>";
    assert_eq!(
        full(
            form,
            &[
                (5, "<< /FT /Sig /T (s) /V 6 0 R >>"),
                (6, "<< /Type /Sig >>")
            ]
        ),
        [FULL]
    );
    // Поле подписи без /V — пустое.
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) >>")]).is_empty());
    // /V не словарь (ссылка на отсутствующий, строка, массив по ссылке) — не подпись.
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) /V 9 0 R >>")]).is_empty());
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) /V (v) >>")]).is_empty());
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) /V 6 0 R >>"), (6, "[1 2]")]).is_empty());
    // Иное поле со словарём /V — не подпись.
    assert!(full(form, &[(5, "<< /FT /Tx /T (s) /V << >> >>")]).is_empty());
}

#[test]
fn field_type_and_value_are_inherited() {
    let form = "/AcroForm << /Fields [5 0 R] >>";
    // /FT у родителя, /V у ребёнка.
    assert_eq!(
        full(
            form,
            &[
                (5, "<< /FT /Sig /T (p) /Kids [6 0 R] >>"),
                (6, "<< /Parent 5 0 R /T (k) /V << /Type /Sig >> >>"),
            ]
        ),
        [FULL]
    );
    // /V у родителя, /FT у ребёнка (табл. 220: /V тоже наследуется).
    assert_eq!(
        full(
            form,
            &[
                (5, "<< /T (p) /V << /Type /Sig >> /Kids [6 0 R] >>"),
                (6, "<< /Parent 5 0 R /T (k) /FT /Sig >>"),
            ]
        ),
        [FULL]
    );
}

#[test]
fn repeated_field_is_walked_once() {
    // Цикл в /Kids: обход кончается, подписи нет.
    assert!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[
                (5, "<< /T (a) /Kids [6 0 R] >>"),
                (6, "<< /T (b) /Kids [5 0 R] >>"),
            ]
        )
        .is_empty()
    );
}

#[test]
fn unreadable_fields_are_a_warning() {
    let unchecked = |warnings: Vec<String>| {
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with(UNCHECKED), "{warnings:?}");
    };
    unchecked(full("/AcroForm 5 0 R", &[(5, "7")]));
    unchecked(full("/AcroForm << /Fields 5 0 R >>", &[(5, "<< >>")]));
    // Ошибка чтения поля (словарь с нечётным числом элементов).
    unchecked(full("/AcroForm << /Fields [5 0 R] >>", &[(5, "<< /FT >>")]));
    // Вложенность /Kids больше предела.
    let mut extra = Vec::new();
    let depth = Limits::default().depth as u32 + 2;
    for number in 0..depth {
        extra.push((
            10 + number,
            format!("<< /T (f) /Kids [{} 0 R] >>", 11 + number),
        ));
    }
    extra.push((10 + depth, "<< /T (f) >>".to_string()));
    let extra: Vec<(u32, &str)> = extra
        .iter()
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    unchecked(full("/AcroForm << /Fields [10 0 R] >>", &extra));
}

/// Полная запись с правками подписанного документа — то же предупреждение, что без правок:
/// при `/Perms` и при одной подписи одобрения (её сохраняет только дописывание продукта).
#[test]
fn full_write_warns_about_signatures_with_edits() {
    let signed = file(
        "/Perms << /DocMDP 5 0 R /UR3 5 0 R >> /AcroForm << /Fields [6 0 R] /SigFlags 3 >>",
        &[(5, "<< >>"), (6, "<< /FT /Sig /T (s) /V << >> >>")],
    );
    let mut doc = open(&signed);
    touch(&mut doc);
    assert_eq!(signature(&doc, &SaveOptions::default()), [FULL]);
    let approval = file(
        "/AcroForm << /Fields [6 0 R] /SigFlags 3 >>",
        &[(6, "<< /FT /Sig /T (s) /V << >> >>")],
    );
    let mut doc = open(&approval);
    touch(&mut doc);
    assert_eq!(signature(&doc, &SaveOptions::default()), [FULL]);
}

/// Сертифицирующая подпись: `/Perms /DocMDP 5 0 R`, словарь подписи 5 с `/Reference`
/// `references`; `extra` — прочие тела.
fn certified(references: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let signature = format!("<< /Type /Sig /Reference {references} >>");
    let mut bodies = vec![(5, signature.as_str())];
    bodies.extend_from_slice(extra);
    file("/Perms << /DocMDP 5 0 R >>", &bodies)
}

/// Ссылка DocMDP с параметрами `params`.
fn docmdp(params: &str) -> String {
    format!("[<< /Type /SigRef /TransformMethod /DocMDP {params} >>]")
}

/// DocMDP P = 1 (ISO 32000-1 табл. 254: «No changes to the document shall be permitted»):
/// полная запись — прежнее предупреждение и текст про P = 1. Отказ дописывания —
/// у продукта.
#[test]
fn docmdp_p1_is_named_in_the_full_write_warning() {
    let bytes = certified(
        &docmdp("/TransformParams << /Type /TransformParams /P 1 /V /1.2 >>"),
        &[],
    );
    assert_eq!(
        signature(&open(&bytes), &SaveOptions::default()),
        [format!("{FULL}; {FINAL}")]
    );
}

/// `null` — то же, что нет ключа (ISO 32000-1 §7.3.7), и ссылка на объект `null` или на
/// отсутствующий — тоже (§7.3.10): `/Perms null` не подпись (ревью диффа части 4, п. 6).
#[test]
fn null_is_an_absent_key() {
    assert!(full("/Perms null", &[]).is_empty());
    assert!(full("/Perms 5 0 R", &[(5, "null")]).is_empty());
    assert!(full("/Perms 9 0 R", &[]).is_empty());
    assert!(full("/AcroForm null", &[]).is_empty());
    assert!(full("/AcroForm << /Fields null /SigFlags null >>", &[]).is_empty());
    assert!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[(5, "<< /T (a) /Kids null >>")]
        )
        .is_empty()
    );
    assert!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[(5, "<< /T (a) /Kids 6 0 R >>"), (6, "null")]
        )
        .is_empty()
    );
    // /FT null у ребёнка — /FT /Sig родителя наследуется.
    assert_eq!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[
                (5, "<< /FT /Sig /T (p) /Kids [6 0 R] >>"),
                (6, "<< /Parent 5 0 R /FT null /T (k) /V << >> >>"),
            ]
        ),
        [FULL]
    );
}

fn name(text: &str) -> Object {
    Object::Name(Name::new(text))
}

fn dict(pairs: Vec<(&str, Object)>) -> Object {
    Object::Dict(
        Dict::from_pairs(
            pairs
                .into_iter()
                .map(|(key, value)| (Name::new(key), value))
                .collect(),
        )
        .unwrap(),
    )
}

/// Правило подписей читает исходную ревизию (находка ревью безопасности части 4): правка,
/// убравшая `/Perms`, поменявшая P или подменившая каталог, текста P = 1 полной записи не
/// снимает; признак «подписан» — тоже по исходнику, и правка, добавившая `/Perms`, подписи
/// не создаёт. Запрет дописывания при тех же правках — у продукта.
#[test]
fn signatures_are_read_from_the_source() {
    let bytes = certified(&docmdp("/TransformParams << /P 1 >>"), &[]);
    let refused = |doc: &Document| {
        assert_eq!(
            signature(doc, &SaveOptions::default()),
            [format!("{FULL}; {FINAL}")]
        );
    };
    // /Perms убран из каталога.
    let mut doc = open(&bytes);
    doc.edit(ObjId::new(1, 0), |put| {
        if let Put::Object(Object::Dict(catalog)) = put {
            catalog.remove(b"Perms");
        }
        Ok(())
    })
    .unwrap();
    assert!(doc.catalog().get(b"Perms").is_none());
    refused(&doc);
    // P = 2 вместо 1.
    let mut doc = open(&bytes);
    let reference = dict(vec![
        ("TransformMethod", name("DocMDP")),
        ("TransformParams", dict(vec![("P", Object::Int(2))])),
    ]);
    doc.put(
        ObjId::new(5, 0),
        Put::Object(dict(vec![("Reference", Object::Array(vec![reference]))])),
    )
    .unwrap();
    refused(&doc);
    // Новый каталог без /Perms.
    let mut doc = open(&bytes);
    let catalog = doc
        .add(Put::Object(dict(vec![
            ("Type", name("Catalog")),
            ("Pages", Object::Ref(ObjId::new(2, 0))),
        ])))
        .unwrap();
    doc.set_trailer(Name::new("Root"), Some(Object::Ref(catalog)))
        .unwrap();
    assert!(doc.catalog().get(b"Perms").is_none());
    refused(&doc);
    // Неподписанный исходник: /Perms из правки — не подпись.
    let mut doc = open(&file("", &[]));
    doc.edit(ObjId::new(1, 0), |put| {
        if let Put::Object(Object::Dict(catalog)) = put {
            catalog.insert(Name::new("Perms"), dict(vec![("DocMDP", dict(vec![]))]));
        }
        Ok(())
    })
    .unwrap();
    assert!(signature(&doc, &SaveOptions::default()).is_empty());
}

/// Права, которые не прочитать (битые `/TransformParams`, `/Reference`, `/Perms`,
/// словарь подписи): полная запись — прежнее предупреждение. Отказ дописывания с правками —
/// у продукта.
#[test]
fn unreadable_docmdp_keeps_the_full_write_warning() {
    let cases = [
        certified(&docmdp("/TransformParams 7"), &[]),
        certified(&docmdp("/TransformParams << /P (1) >>"), &[]),
        certified(&docmdp("/TransformParams << /P 0 >>"), &[]),
        certified(&docmdp("/TransformParams << /P 7 >>"), &[]),
        certified("5", &[]),
        certified("[7]", &[]),
        file("/Perms 5 0 R", &[(5, "7")]),
        file("/Perms << /DocMDP 5 0 R >>", &[(5, "(sig)")]),
        file("/Perms << /DocMDP 5 0 R >>", &[(5, "<< /Type >>")]),
    ];
    for bytes in cases {
        assert_eq!(signature(&open(&bytes), &SaveOptions::default()), [FULL]);
    }
}
