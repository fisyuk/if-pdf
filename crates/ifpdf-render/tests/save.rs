//! A6 (бриф S1-25, часть 4): модель видит правки. Документ, правленный в памяти (новый
//! поток `/Contents` страницы и новый MediaBox), рисуется так же, как он же после записи
//! и нового открытия: `render(doc) == render(open(save(doc)))` побайтно, при полной записи.
//! Дописывание — у продукта (бриф S1-51, Т1): `pdfe-incremental/tests/render_save.rs`.
mod common;

use common::{Pdf, open, stream};
use ifpdf_model::{
    Bytes, Dict, Document, Layout, Name, ObjId, Object, Put, SaveOptions, StreamData,
};
use ifpdf_render::{Options, Plates, render};

fn plates(doc: &Document) -> Plates {
    let page = doc.page(1).unwrap().unwrap();
    render(doc, &page, &Options::new(72)).unwrap().plates
}

/// Записи: полная `Auto`, `Compact`.
fn options() -> [SaveOptions; 2] {
    [
        SaveOptions::default(),
        SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        },
    ]
}

/// Правка в памяти: новое содержимое и новый MediaBox страницы 3.
fn edited() -> Document {
    let mut doc = open(&Pdf::new("0 0 60 40", "0 0 0 1 k 5 5 20 10 re f").bytes());
    let contents = doc
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(
                b"1 0 0 0 k 10 10 50 30 re f 0 1 0 0 k 40 5 30 20 re f".to_vec(),
            )),
        })
        .unwrap();
    doc.edit(ObjId::new(3, 0), |put| {
        if let Put::Object(Object::Dict(dict)) = put {
            dict.insert(Name::new("Contents"), Object::Ref(contents));
            dict.insert(
                Name::new("MediaBox"),
                Object::Array([0, 0, 80, 50].into_iter().map(Object::Int).collect()),
            );
        }
        Ok(())
    })
    .unwrap();
    doc
}

#[test]
fn render_sees_edits_as_the_saved_file() {
    let original = plates(&open(
        &Pdf::new("0 0 60 40", "0 0 0 1 k 5 5 20 10 re f").bytes(),
    ));
    let doc = edited();
    let before = plates(&doc);
    // Правка видна: другой размер и другие пластины, чем у исходника.
    assert_eq!((before.width, before.height), (80, 50));
    assert_ne!(before, original);
    for options in options() {
        let saved = doc.save(&options).unwrap();
        let after = plates(&open(saved.bytes.as_ref()));
        assert_eq!(after, before, "{options:?}");
    }
}

/// Итог рендера страницы 1: пластины или ошибка без смещения — место ошибки в файле
/// после полной записи другое.
fn outcome(doc: &Document) -> Result<Plates, String> {
    let page = doc.page(1).unwrap().unwrap();
    render(doc, &page, &Options::new(72))
        .map(|rendered| rendered.plates)
        .map_err(|error| match error {
            ifpdf_render::Error::Pdf(error) => {
                format!("{:?} {} {:?}", error.kind, error.message, error.object)
            }
            other => format!("{other:?}"),
        })
}

/// Второй вид правки (ревью диффа части 4, п. 8): словарь потока формы `/X1` правится
/// без смены данных (данные `Encoded` — ASCIIHex исходника как есть; новая `/Matrix`),
/// форма `/X2` освобождена (`free`). Рендер в памяти равен рендеру после записи и нового
/// открытия: пластины побайтно, когда содержимое рисует только `/X1`; та же ошибка
/// (ресурс ссылается на отсутствующий объект), когда рисует и `/X2`.
#[test]
fn render_sees_stream_dict_edits_and_freed_resources_as_the_saved_file() {
    let hex: String = b"1 0 0 0 k 0 0 20 10 re f"
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    for content in ["/X1 Do", "/X1 Do /X2 Do"] {
        let mut pdf = Pdf::new("0 0 80 50", content);
        pdf.resources = "/XObject << /X1 5 0 R /X2 6 0 R >>".into();
        pdf.objects = vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 80 50] /Filter /ASCIIHexDecode",
                format!("{hex}>").as_bytes(),
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 80 50]",
                b"0 1 0 0 k 40 20 30 20 re f",
            ),
        ];
        let bytes = pdf.bytes();
        let original = outcome(&open(&bytes));
        let mut doc = open(&bytes);
        doc.edit(ObjId::new(5, 0), |put| {
            let Put::Stream { dict, data } = put else {
                panic!("не поток");
            };
            assert!(matches!(data, StreamData::Encoded(_)));
            dict.insert(
                Name::new("Matrix"),
                Object::Array([1, 0, 0, 1, 30, 20].into_iter().map(Object::Int).collect()),
            );
            Ok(())
        })
        .unwrap();
        doc.free(ObjId::new(6, 0)).unwrap();
        let before = outcome(&doc);
        // Правка видна: итог другой, чем у исходника.
        assert!(original.is_ok(), "{content}");
        assert_ne!(before, original, "{content}");
        if content.contains("X2") {
            let error = before.as_ref().unwrap_err();
            assert!(error.contains("missing object 6 0"), "{error}");
        }
        for options in options() {
            let saved = doc.save(&options).unwrap();
            let reopened = open(saved.bytes.as_ref());
            assert!(
                reopened.get(ObjId::new(6, 0)).unwrap().is_none(),
                "{options:?}"
            );
            assert_eq!(outcome(&reopened), before, "{content}, {options:?}");
        }
    }
}
