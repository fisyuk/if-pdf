//! Ручка правки страниц, контейнеры, ресурсы, аннотации и даты (бриф S1-26, часть 3а,
//! A4): синтетика на `ifpdf_cos::testing::Builder`.
mod common;

use std::collections::BTreeSet;

use common::{build, objects, stream};
use ifpdf_model::{
    Body, Bytes, Category, Dict, Document, EditOptions, ErrorKind, Limits, Name, ObjId, Object,
    Put, SaveOptions, StreamData,
};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

fn set(numbers: &[u32]) -> BTreeSet<u32> {
    numbers.iter().copied().collect()
}

fn name(text: &str) -> Name {
    Name::new(text)
}

fn dict_of(doc: &Document, number: u32) -> Dict {
    match &doc.get(id(number)).unwrap().unwrap().body {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        Body::Stream(stream) => stream.dict.clone(),
        other => panic!("не словарь: {other:?}"),
    }
}

fn pairs(list: &[(&str, Object)]) -> Dict {
    Dict::from_pairs(list.iter().map(|(k, v)| (name(k), v.clone())).collect()).unwrap()
}

/// Две страницы 3 и 4 под корнем 2 с общими косвенными контейнерами: `/Contents` 10
/// (массив [11 12]), `/Annots` 20 (массив [21]), `/Resources` 30 с `/Font` 31 по ссылке.
fn shared() -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 10 0 R /Annots 20 0 R /Resources 30 0 R >>",
        ),
        (
            4,
            "<< /Type /Page /Parent 2 0 R /Contents 10 0 R /Annots 20 0 R /Resources 30 0 R >>",
        ),
        (10, "[11 0 R 12 0 R]"),
        (20, "[21 0 R]"),
        (21, "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] >>"),
        (30, "<< /Font 31 0 R /ProcSet [/PDF] >>"),
        (31, "<< /F1 32 0 R >>"),
        (32, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ]);
    list.push((11, stream("", "0 g")));
    list.push((12, stream("", "0 0 10 10 re f")));
    build("1.7", &list, "", &[])
}

// --- Ручка (Р2) --------------------------------------------------------------------------

#[test]
fn handle_reads_its_own_edits_and_rolls_back() {
    let mut doc = open(&shared());
    let font = Object::Ref(id(32));
    let error = doc
        .edit_pages(|edit| {
            let first = edit.add_resource(
                1,
                Category::Font,
                Object::Ref(id(99)),
                None,
                &BTreeSet::new(),
            )?;
            assert_eq!(first, name("pdfe1"));
            // Чтение внутри видит свою правку.
            let resources = edit.resources(1)?;
            let fonts = resources.get(b"Font").unwrap().as_dict().unwrap().clone();
            assert!(fonts.contains_key(b"pdfe1"));
            assert!(
                edit.page_dict(1)?
                    .get(b"Resources")
                    .unwrap()
                    .as_dict()
                    .is_some()
            );
            // Равное значение — прежнее имя.
            let same =
                edit.add_resource(1, Category::Font, font.clone(), None, &BTreeSet::new())?;
            assert_eq!(same, name("F1"));
            edit.set_contents(2, &[id(12)])?;
            edit.add_annotation(1, Dict::default()).map(drop)
        })
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    assert!(changed(&doc).is_empty());
    assert_eq!(
        dict_of(&doc, 3).get(b"Resources"),
        Some(&Object::Ref(id(30)))
    );
    // Паника в замыкании — тот же откат.
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = doc.edit_pages(|edit| -> Result<(), ifpdf_model::Error> {
            edit.set_contents(1, &[])?;
            panic!("проба");
        });
    }));
    assert!(panicked.is_err());
    assert!(changed(&doc).is_empty());
    assert!(dict_of(&doc, 3).contains_key(b"Contents"));
    // Удачная правка — видна после выхода.
    doc.edit_pages(|edit| edit.set_contents(1, &[id(12), id(11)]))
        .unwrap();
    assert_eq!(changed(&doc), set(&[3]));
    let contents: Vec<u32> = doc
        .page(1)
        .unwrap()
        .unwrap()
        .contents()
        .unwrap()
        .value
        .iter()
        .map(|value| value.id().unwrap().num)
        .collect();
    assert_eq!(contents, [12, 11]);
}

// --- Контейнеры (Р9) ---------------------------------------------------------------------

#[test]
fn container_edits_copy_into_the_page() {
    let source = shared();
    // /Resources и /Font по ссылке, общие у двух страниц.
    let mut doc = open(&source);
    let added = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(99)),
            Some(name("F1")),
            &BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(added, name("pdfe1"));
    assert_eq!(changed(&doc), set(&[3]));
    let resources = dict_of(&doc, 3)
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    assert_eq!(resources.get(b"ProcSet"), dict_of(&doc, 30).get(b"ProcSet"));
    let fonts = resources.get(b"Font").unwrap().as_dict().unwrap().clone();
    assert_eq!(fonts.get(b"F1"), Some(&Object::Ref(id(32))));
    assert_eq!(fonts.get(b"pdfe1"), Some(&Object::Ref(id(99))));
    assert_eq!(
        dict_of(&doc, 4).get(b"Resources"),
        Some(&Object::Ref(id(30)))
    );
    // /Annots по ссылке: новая аннотация — в копию массива у страницы.
    let mut doc = open(&source);
    let annot = doc
        .add_annotation(
            1,
            pairs(&[
                ("Subtype", Object::Name(name("Square"))),
                ("Rect", Object::Array(vec![Object::Int(1); 4])),
            ]),
        )
        .unwrap();
    assert_eq!(changed(&doc), set(&[3, annot.num]));
    assert_eq!(
        dict_of(&doc, 3).get(b"Annots"),
        Some(&Object::Array(vec![
            Object::Ref(id(21)),
            Object::Ref(annot)
        ]))
    );
    assert_eq!(
        dict_of(&doc, annot.num).get(b"P"),
        Some(&Object::Ref(id(3)))
    );
    assert_eq!(dict_of(&doc, 4).get(b"Annots"), Some(&Object::Ref(id(20))));
    // /Contents по ссылке на массив; пустой список — ключа нет.
    let mut doc = open(&source);
    doc.edit_pages(|edit| {
        assert_eq!(edit.contents(1)?, [id(11), id(12)]);
        edit.set_contents(1, &[])
    })
    .unwrap();
    assert_eq!(changed(&doc), set(&[3]));
    assert!(!dict_of(&doc, 3).contains_key(b"Contents"));
    assert_eq!(
        dict_of(&doc, 4).get(b"Contents"),
        Some(&Object::Ref(id(10)))
    );
    // Выход открывается, страницы те же.
    let out = open(&doc.save(&SaveOptions::default()).unwrap().bytes);
    assert!(
        out.page(1)
            .unwrap()
            .unwrap()
            .contents()
            .unwrap()
            .value
            .is_empty()
    );
}

#[test]
fn inherited_resources_are_copied_into_the_page() {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] \
             /Resources << /XObject << /X1 9 0 R >> >> >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>"),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    list.push((
        9,
        stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", ""),
    ));
    let mut doc = open(&build("1.7", &list, "", &[]));
    let name = doc
        .add_resource(
            2,
            Category::XObject,
            Object::Ref(id(9)),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    // Равное значение у унаследованного ресурса — без правки.
    assert_eq!(name, self::name("X1"));
    assert!(changed(&doc).is_empty());
    let avoid: BTreeSet<Name> = [self::name("X1")].into();
    let name = doc
        .add_resource(2, Category::XObject, Object::Ref(id(9)), None, &avoid)
        .unwrap();
    assert_eq!(name, self::name("pdfe1"));
    assert_eq!(changed(&doc), set(&[4]));
    let resources = dict_of(&doc, 4)
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let xobjects = resources
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    assert_eq!(xobjects.len(), 2);
    let page = doc.page(1).unwrap().unwrap();
    assert!(!page.dict().contains_key(b"Resources"));
}

// --- add_resource (Р12) ------------------------------------------------------------------

#[test]
fn resource_names() {
    let mut doc = open(&shared());
    let none = BTreeSet::new();
    // Занятое `hint` в категории — `pdfeN`; свободное — оно.
    let taken = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(98)),
            Some(name("F1")),
            &none,
        )
        .unwrap();
    assert_eq!(taken, name("pdfe1"));
    let free = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(97)),
            Some(name("Mark")),
            &none,
        )
        .unwrap();
    assert_eq!(free, name("Mark"));
    // Занятое `hint` в `avoid` — `pdfeN` от наибольшего занятого.
    let avoid: BTreeSet<Name> = [name("Free"), name("pdfe7")].into();
    let next = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(96)),
            Some(name("Free")),
            &avoid,
        )
        .unwrap();
    assert_eq!(next, name("pdfe8"));
    // Байт 0 — ошибка вызова; длиннее 127 байт — `pdfeN`.
    let error = doc
        .add_resource(
            1,
            Category::Font,
            Object::Int(1),
            Some(Name::new(vec![b'a', 0])),
            &none,
        )
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    let long = doc
        .add_resource(
            1,
            Category::Font,
            Object::Int(2),
            Some(Name::new(vec![b'a'; 128])),
            &none,
        )
        .unwrap();
    assert_eq!(long, name("pdfe9"));
}

/// `pdfeN` — от наибольшего занятого `pdfeN` + 1; имена не вида `pdfeN` не считаются.
#[test]
fn pdfe_names_follow_the_largest() {
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 10 10] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /pdfe3 1 /pdfe10 2 \
             /pdfeX 3 /pdfe 4 /pdfe99a 5 >> >> >>",
        ),
    ]);
    let mut doc = open(&build("1.7", &list, "", &[]));
    let first = doc
        .add_resource(
            1,
            Category::ExtGState,
            Object::Int(0),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(first, name("pdfe11"));
    let second = doc
        .add_resource(
            1,
            Category::ExtGState,
            Object::Int(-1),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(second, name("pdfe12"));
}

/// Вершина счётчика `pdfeN` (ревью безопасности): имя `/pdfe18446744073709551615` в
/// ресурсах или в `avoid` — новое имя свободно, прежний ресурс цел.
#[test]
fn pdfe_counter_at_the_top_never_overwrites() {
    let top = name("pdfe18446744073709551615");
    let page = |resources: &str| {
        let list = objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 10 10] >>",
            ),
            (
                3,
                &format!(
                    "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << {resources} >> >> >>"
                ),
            ),
        ]);
        open(&build("1.7", &list, "", &[]))
    };
    let states = |doc: &Document| -> Dict {
        let resources = dict_of(doc, 3)
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        resources
            .get(b"ExtGState")
            .unwrap()
            .as_dict()
            .unwrap()
            .clone()
    };
    // Вершина — в ресурсах страницы.
    let mut doc = page("/pdfe18446744073709551615 1");
    let added = doc
        .add_resource(
            1,
            Category::ExtGState,
            Object::Int(0),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    assert_ne!(added, top);
    let after = states(&doc);
    assert_eq!(after.get(top.as_bytes()), Some(&Object::Int(1)));
    assert_eq!(after.get(added.as_bytes()), Some(&Object::Int(0)));
    assert_eq!(after.len(), 2);
    // Вершина — в `avoid`, `pdfe1` занят в ресурсах.
    let mut doc = page("/pdfe1 1");
    let avoid: BTreeSet<Name> = [top.clone()].into();
    let added = doc
        .add_resource(1, Category::ExtGState, Object::Int(0), None, &avoid)
        .unwrap();
    assert!(!avoid.contains(&added));
    assert_ne!(added, name("pdfe1"));
    let after = states(&doc);
    assert_eq!(after.get(b"pdfe1"), Some(&Object::Int(1)));
    assert_eq!(after.get(added.as_bytes()), Some(&Object::Int(0)));
    assert_eq!(after.len(), 2);
}

// --- Аннотации (Р13) ---------------------------------------------------------------------

#[test]
fn annotation_arguments() {
    let mut doc = open(&shared());
    let square = |extra: &[(&str, Object)]| {
        let mut list = vec![
            ("Subtype", Object::Name(name("Square"))),
            ("Rect", Object::Array(vec![Object::Int(0); 4])),
        ];
        list.extend(extra.iter().cloned());
        let mut seen = BTreeSet::new();
        list.retain(|(key, _)| seen.insert(*key));
        pairs(&list)
    };
    for bad in [
        pairs(&[("Rect", Object::Array(vec![Object::Int(0); 4]))]),
        pairs(&[("Subtype", Object::Name(name("Square")))]),
        square(&[("P", Object::Ref(id(4)))]),
    ] {
        assert_eq!(
            doc.add_annotation(1, bad).unwrap_err().kind,
            ErrorKind::Argument
        );
    }
    let widget = pairs(&[
        ("Subtype", Object::Name(name("Widget"))),
        ("Rect", Object::Array(vec![Object::Int(0); 4])),
    ]);
    assert_eq!(
        doc.add_annotation(1, widget).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert!(changed(&doc).is_empty());
    // `/P` этой страницы — допустим.
    doc.add_annotation(1, square(&[("P", Object::Ref(id(3)))]))
        .unwrap();
}

#[test]
fn removing_annotations() {
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Annots [10 0 R 11 0 R 12 0 R 13 0 R 14 0 R] >>",
        ),
        (10, "<< /Subtype /Text /Rect [0 0 1 1] /Popup 11 0 R >>"),
        (11, "<< /Subtype /Popup /Rect [0 0 9 9] /Parent 10 0 R >>"),
        (12, "<< /Subtype /Widget /Rect [0 0 1 1] /FT /Tx >>"),
        (13, "<< /Subtype /Popup /Rect [0 0 9 9] /Parent 14 0 R >>"),
        (14, "<< /Subtype /Text /Rect [0 0 1 1] /Popup 13 0 R >>"),
    ]);
    let mut doc = open(&build("1.7", &list, "", &[]));
    let annots = |doc: &Document| -> Vec<u32> {
        match dict_of(doc, 3).get(b"Annots") {
            Some(Object::Array(items)) => {
                items.iter().map(|i| i.as_ref_id().unwrap().num).collect()
            }
            None => Vec::new(),
            other => panic!("{other:?}"),
        }
    };
    // Разметка уходит со своей всплывающей.
    let removed = doc.remove_annotation(1, id(10)).unwrap();
    assert!(removed.warnings.is_empty());
    assert_eq!(annots(&doc), [12, 13, 14]);
    // Всплывающая отдельно — предупреждение, родитель не правится.
    let removed = doc.remove_annotation(1, id(13)).unwrap();
    assert_eq!(removed.warnings[0].code, "edit.annot_popup");
    assert_eq!(annots(&doc), [12, 14]);
    assert!(!changed(&doc).contains(&14));
    // Виджет — поле остаётся.
    let removed = doc.remove_annotation(1, id(12)).unwrap();
    assert_eq!(removed.warnings[0].code, "edit.page_widgets");
    // Нет в /Annots — ошибка вызова.
    assert_eq!(
        doc.remove_annotation(1, id(10)).unwrap_err().kind,
        ErrorKind::Argument
    );
    // Последняя — ключа /Annots нет; объекты живы.
    doc.remove_annotation(1, id(14)).unwrap();
    assert!(!dict_of(&doc, 3).contains_key(b"Annots"));
    assert!(doc.get(id(14)).unwrap().is_some());
    assert_eq!(changed(&doc), set(&[3]));
}

// --- /PieceInfo и даты (Р15) -------------------------------------------------------------

/// Страница 3 с `/PieceInfo` из данных с датами `dates` и прежней `/LastModified`.
fn piece(
    dates: &[&str],
    previous: Option<&str>,
    catalog: &str,
    trailer: &str,
    extra: &[(u32, &str)],
) -> Vec<u8> {
    let data: Vec<String> = dates
        .iter()
        .enumerate()
        .map(|(i, date)| format!("/App{i} << /LastModified ({date}) /Private 7 >>"))
        .collect();
    let previous = previous.map_or(String::new(), |date| format!("/LastModified ({date})"));
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /PieceInfo << {} >> {previous} >>",
        data.join(" ")
    );
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let mut list = objects(&[
        (1, catalog.as_str()),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (3, page.as_str()),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    list.extend(objects(extra));
    build("1.7", &list, trailer, &[])
}

fn touch(
    bytes: &[u8],
    modified: Option<&str>,
) -> (Document, Result<ifpdf_model::Edited, ifpdf_model::Error>) {
    let mut doc = open(bytes);
    let options = EditOptions {
        modified: modified.map(|text| text.as_bytes().to_vec()),
    };
    let result = doc.edit_pages(|edit| edit.touch_contents(&[1, 2], &[], &options));
    (doc, result)
}

fn last_modified(doc: &Document, number: u32, key: &str) -> Option<String> {
    match dict_of(doc, number).get(key.as_bytes()) {
        Some(Object::Str(text)) => Some(String::from_utf8(text.clone()).unwrap()),
        _ => None,
    }
}

#[test]
fn last_modified_from_the_ticket_and_fallback() {
    // Дата тикета.
    let (doc, edited) = touch(
        &piece(&["D:20240101120000Z"], None, "", "", &[]),
        Some("D:20251130101500+01'00"),
    );
    let edited = edited.unwrap();
    assert_eq!(
        last_modified(&doc, 3, "LastModified").as_deref(),
        Some("D:20251130101500+01'00")
    );
    assert_eq!(edited.warnings.len(), 1);
    assert_eq!(edited.warnings[0].code, "edit.piece_info");
    assert!(edited.warnings[0].text.contains("of page 1"));
    // Страница без /PieceInfo не тронута.
    assert_eq!(changed(&doc), set(&[3]));
    // Запасной путь: наибольшая дата + 1 с, переносы по календарю, пояса.
    for (dates, previous, expected) in [
        (&["D:20231231235959Z"][..], None, "D:20240101000000Z"),
        (&["D:20240228235959"][..], None, "D:20240229000000Z"),
        (&["D:20230228235959Z"][..], None, "D:20230301000000Z"),
        (
            &["D:20240101003000+01'00", "D:20231231232959Z"][..],
            None,
            "D:20231231233001Z",
        ),
        (&["D:2024"][..], Some("D:20240615"), "D:20240615000001Z"),
        (&["junk"][..], Some("also junk"), "D:19700101000000Z"),
        // Год — четыре цифры (§7.9.4): после 9999-12-31T23:59:59Z и до 0000 — край.
        (&["D:99991231235959Z"][..], None, "D:99991231235959Z"),
        (&["D:99991231235959-23'59"][..], None, "D:99991231235959Z"),
        (&["D:00000101000000+14'00"][..], None, "D:00000101000000Z"),
    ] {
        let (doc, edited) = touch(&piece(dates, previous, "", "", &[]), None);
        edited.unwrap();
        assert_eq!(
            last_modified(&doc, 3, "LastModified").as_deref(),
            Some(expected),
            "{dates:?}"
        );
    }
    // Дата тикета равна дате данных — запасной путь и пометка.
    let (doc, edited) = touch(
        &piece(&["D:20240101120000Z"], None, "", "", &[]),
        Some("D:20240101130000+01'00"),
    );
    let edited = edited.unwrap();
    assert_eq!(
        last_modified(&doc, 3, "LastModified").as_deref(),
        Some("D:20240101120001Z")
    );
    assert!(edited.warnings[0].text.contains("matches"));
    // Неразборчивая дата тикета — ошибка вызова.
    let (doc, edited) = touch(&piece(&[], None, "", "", &[]), Some("вчера"));
    assert_eq!(edited.unwrap_err().kind, ErrorKind::Argument);
    assert!(changed(&doc).is_empty());
}

#[test]
fn piece_info_of_forms_and_catalog() {
    // Форма с /PieceInfo — её /LastModified.
    let mut list = objects(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /PieceInfo << /App << /LastModified (D:20240101000000Z) >> >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>"),
        (6, "<< /Producer (p) /ModDate (D:20200101000000Z) >>"),
    ]);
    list.push((
        5,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /PieceInfo << /App << /LastModified (D:20220101000000Z) >> >>",
            "",
        ),
    ));
    let bytes = build("1.7", &list, "/Info 6 0 R", &[]);
    let mut doc = open(&bytes);
    let edited = doc
        .edit_pages(|edit| edit.touch_contents(&[], &[id(5)], &EditOptions::default()))
        .unwrap();
    assert_eq!(
        last_modified(&doc, 5, "LastModified").as_deref(),
        Some("D:20220101000001Z")
    );
    // Каталог: /ModDate словаря /Info — тот же номер, наибольшая из дат + 1 с.
    assert_eq!(
        last_modified(&doc, 6, "ModDate").as_deref(),
        Some("D:20240101000001Z")
    );
    assert_eq!(
        dict_of(&doc, 6).get(b"Producer"),
        Some(&Object::Str(b"p".to_vec()))
    );
    assert_eq!(edited.warnings.len(), 2);
    assert_eq!(changed(&doc), set(&[5, 6]));
    // Без /Info — новый словарь /Info.
    let bytes = build("1.7", &list, "", &[]);
    let mut doc = open(&bytes);
    doc.edit_pages(|edit| edit.touch_contents(&[], &[id(5)], &EditOptions::default()))
        .unwrap();
    let info = doc.info().unwrap();
    assert_eq!(
        info.get(b"ModDate"),
        Some(&Object::Str(b"D:20240101000001Z".to_vec()))
    );
    // Прямой /Info трейлера модель не открывает (`Malformed` при `open`): случая нет.
    // Ничего не правили — ничего не тронуто.
    let mut doc = open(&bytes);
    doc.edit_pages(|edit| edit.touch_contents(&[], &[], &EditOptions::default()))
        .unwrap();
    assert!(changed(&doc).is_empty());
}

/// Сырые правки той же транзакции через `batch()`: новый поток и ссылка на него.
#[test]
fn raw_edits_through_the_handle() {
    let mut doc = open(&shared());
    let part = doc
        .edit_pages(|edit| {
            let part = edit.batch().add(Put::Stream {
                dict: Dict::default(),
                data: StreamData::Plain(Bytes::from(b"q Q".to_vec())),
            })?;
            let mut parts = edit.contents(1)?;
            parts.push(part);
            edit.set_contents(1, &parts)?;
            Ok(part)
        })
        .unwrap();
    assert_eq!(changed(&doc), set(&[3, part.num]));
    let count = doc
        .page(1)
        .unwrap()
        .unwrap()
        .contents()
        .unwrap()
        .value
        .len();
    assert_eq!(count, 3);
}
