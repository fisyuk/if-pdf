//! `PageEdit::add_resources` (бриф S1-57, постановление по Д3 ревью диффа П2): пакет
//! ресурсов страницы одной правкой даёт те же имена и те же байты записи, что
//! `add_resource` на каждый элемент по порядку, — на ресурсах унаследованных и своих, с
//! косвенной категорией, `avoid`, подсказками имён, повторами и прямыми значениями.
//! Впечатывание аннотаций (`annots.rs`) пишет новые ресурсы страницы этим пакетом.
use std::collections::BTreeSet;

use ifpdf_model::{
    Bytes, Category, Dict, Document, Error, Layout, Limits, Name, ObjId, Object, SaveOptions,
};

/// PDF 1.7 из тел объектов 1…n по порядку (номер = место + 1).
fn file(bodies: &[&str]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::with_capacity(bodies.len());
    for (at, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", at + 1).as_bytes());
    }
    let xref = out.len();
    let size = bodies.len() + 1;
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// Страница 1 (объект 3) наследует `/Resources` 5 от дерева: `/XObject` с `pdfe3` → 9,
/// `Im1` → 10, `X` (в `avoid`) → 11, `pdfe007` → 12; `/Font` `F1` → 13; нет
/// `/ExtGState` и `/Properties`. Страница 2 (объект 4) — свои `/Resources`: `/XObject`
/// косвенный 6 (`pdfe2` → 9, `A` → 10), `/Properties` прямой (`MC0` — прямой словарь).
fn input() -> Vec<u8> {
    let mut bodies = vec![
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] \
         /Resources 5 0 R >>",
        "<< /Type /Page /Parent 2 0 R >>",
        "<< /Type /Page /Parent 2 0 R /Resources << /XObject 6 0 R \
         /Properties << /MC0 << /Type /OCG /Name (a) >> >> >> >>",
        "<< /XObject << /pdfe3 9 0 R /Im1 10 0 R /X 11 0 R /pdfe007 12 0 R >> \
         /Font << /F1 13 0 R >> >>",
        "<< /pdfe2 9 0 R /A 10 0 R >>",
        "<< /Type /OCG /Name (b) >>",
        "<< /Type /OCG /Name (c) >>",
    ];
    // 9…30 — словари-заглушки значений.
    bodies.extend(std::iter::repeat_n("<< /Type /XObject >>", 22));
    file(&bodies)
}

fn reference(number: u32) -> Object {
    Object::Ref(ObjId::new(number, 0))
}

fn name(text: &str) -> Name {
    Name::new(text)
}

fn avoid() -> BTreeSet<Name> {
    [name("X"), name("pdfe9"), name("Q")].into_iter().collect()
}

/// Прямой словарь `/OC` (не ссылка: равное ищется перебором).
fn layer(text: &str) -> Object {
    let mut dict = Dict::default();
    dict.insert(name("Type"), Object::Name(name("OCG")));
    dict.insert(name("Name"), Object::Str(text.as_bytes().to_vec()));
    Object::Dict(dict)
}

type Item = (Category, Object, Option<Name>);

/// Пакет страницы: найденное равное, равное под именем из `avoid`, повторы новых
/// значений (ссылка и прямой словарь), подсказки свободная, занятая, из `avoid`, `pdfeN`
/// выше наибольшего, длиннее 127 байт и ровно 127 байт; новая категория раньше другой
/// новой с меньшим порядком в перечне (`Properties` до `ExtGState`).
fn items() -> Vec<Item> {
    vec![
        (Category::XObject, reference(9), None),
        (Category::XObject, reference(11), None),
        (Category::XObject, reference(20), None),
        (Category::Properties, reference(7), None),
        (Category::XObject, reference(20), None),
        (Category::ExtGState, reference(21), None),
        (Category::XObject, reference(22), Some(name("Im1"))),
        (Category::XObject, reference(23), Some(name("Fm"))),
        (Category::XObject, reference(24), Some(name("Q"))),
        (Category::XObject, reference(25), Some(name("pdfe40"))),
        (Category::XObject, reference(26), None),
        (Category::Properties, layer("d"), None),
        (Category::Properties, reference(7), None),
        (Category::Properties, layer("d"), None),
        (Category::Properties, layer("a"), None),
        (Category::Font, reference(13), None),
        (Category::XObject, Object::Int(5), None),
        (Category::XObject, Object::Int(5), None),
        (
            Category::XObject,
            reference(27),
            Some(Name::new("H".repeat(128))),
        ),
        (
            Category::ExtGState,
            reference(28),
            Some(Name::new("G".repeat(127))),
        ),
        (Category::XObject, reference(10), Some(name("Fm"))),
        (Category::Properties, reference(8), Some(name("MC0"))),
    ]
}

fn open() -> Document {
    Document::open(Bytes::from(input()), &Limits::default()).expect("вход открывается")
}

fn classic() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        compress: false,
        ..SaveOptions::default()
    }
}

/// Имена и байты записи: пакетом или по одной.
fn run(batch: bool, items: &dyn Fn() -> Vec<Item>) -> (Result<Vec<Vec<Name>>, Error>, Vec<u8>) {
    let mut doc = open();
    let avoid = avoid();
    let names = doc.edit_pages(|edit| {
        let mut all = Vec::new();
        for page in 1..=2 {
            let list = items();
            all.push(if batch {
                edit.add_resources(page, list, &avoid)?
            } else {
                list.into_iter()
                    .map(|(category, value, hint)| {
                        edit.add_resource(page, category, value, hint, &avoid)
                    })
                    .collect::<Result<Vec<_>, _>>()?
            });
        }
        Ok(all)
    });
    let bytes = doc.save(&classic()).expect("запись").bytes.to_vec();
    (names, bytes)
}

#[test]
fn batch_equals_one_by_one() {
    let (batch, batch_bytes) = run(true, &items);
    let (single, single_bytes) = run(false, &items);
    let batch = batch.expect("пакет");
    assert_eq!(batch, single.expect("по одной"));
    assert_eq!(batch_bytes, single_bytes, "байты записи пакетом и по одной");
    // Случай не пустой: правка есть, повторы получили одно имя.
    let untouched = open()
        .save(&classic())
        .expect("запись входа")
        .bytes
        .to_vec();
    assert_ne!(batch_bytes, untouched);
    for names in &batch {
        assert_eq!(names[2], names[4]);
        assert_eq!(names[11], names[13]);
        assert_eq!(names[16], names[17]);
        assert_ne!(names[1], name("X"));
    }
}

/// Подсказка пустая или с байтом 0 в середине пакета: та же ошибка, что по одной, и
/// документ прежний (пакет проверяет подсказки до чтения страницы).
#[test]
fn bad_hint_same_error_document_unchanged() {
    let untouched = open()
        .save(&classic())
        .expect("запись входа")
        .bytes
        .to_vec();
    for bad in [name(""), Name::new(b"a\0b".to_vec())] {
        let list = move || {
            let mut list = items();
            list.insert(3, (Category::XObject, reference(29), Some(bad.clone())));
            list
        };
        let (batch, batch_bytes) = run(true, &list);
        let (single, single_bytes) = run(false, &list);
        let (batch, single) = (batch.expect_err("пакет"), single.expect_err("по одной"));
        assert_eq!((batch.kind, &batch.message), (single.kind, &single.message));
        assert_eq!(batch_bytes, untouched);
        assert_eq!(single_bytes, untouched);
    }
}
