//! Правка документа (бриф S1-25, часть 4: Р2, Р3, Р12): ленивые чтения видят правки,
//! вид открытия пересобирается, когда правка его задевает, правка — всё или ничего,
//! записанный документ открывается с теми же правками. Дописывание — у продукта (бриф
//! S1-51, Т1): `pdfe-incremental/tests/edit.rs`.
//!
//! Ключи пересборки Р3 — по тесту на ключ (`*_key_rebuilds`): откат ключа из списка
//! роняет его тест (A7).
mod common;

use common::{MARK, build, objects, stream};
use ifpdf_model::{
    Body, Bytes, Dict, Document, ErrorKind, Layout, Limits, Name, ObjId, Object, Put, SaveOptions,
    StreamData, Version,
};

/// Две страницы 3 и 5 под корнем 2 (MediaBox и пустые `/Resources` — у корня),
/// содержимое 4 и 6, словарь ресурсов 7, трейлерный `/Info` 8. `extra` заменяет или
/// добавляет тела.
fn two_pages(extra: &[(u32, &str)]) -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>"),
        (5, "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
        (7, "<< /Font << >> >>"),
        (8, "<< /Producer (pdfe) >>"),
    ]);
    list.push((4, stream("", MARK)));
    list.push((6, stream("", MARK)));
    for (number, body) in extra {
        list.retain(|(known, _)| known != number);
        list.push((*number, (*body).to_string()));
    }
    build("1.7", &list, "/Info 8 0 R", &[])
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// Правка ключа словаря объекта `number`.
fn set(
    doc: &mut Document,
    number: u32,
    key: &str,
    value: Object,
) -> Result<(), ifpdf_model::Error> {
    doc.edit(id(number), |put| {
        match put {
            Put::Object(Object::Dict(dict)) | Put::Stream { dict, .. } => {
                dict.insert(Name::new(key), value);
            }
            Put::Object(_) => panic!("не словарь"),
        }
        Ok(())
    })
}

fn rect(values: [i64; 4]) -> Object {
    Object::Array(values.into_iter().map(Object::Int).collect())
}

fn dict_of(doc: &Document, number: u32) -> Dict {
    match &doc.get(id(number)).unwrap().unwrap().body {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("не словарь: {other:?}"),
    }
}

/// Правка ключа узла или страницы, после которой дерево не строится: ошибка, и
/// документ с `Store` прежние.
fn refused(doc: &mut Document, number: u32, key: &str, value: Object) {
    let before = dict_of(doc, number);
    let pages = doc.page_count();
    let error = set(doc, number, key, value).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{error:?}");
    assert_eq!(dict_of(doc, number), before);
    assert_eq!(doc.page_count(), pages);
    assert_eq!(doc.store().changed().count(), 0);
}

#[test]
fn type_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    refused(&mut doc, 3, "Type", Object::Name(Name::new("Foo")));
}

#[test]
fn kids_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    // /Kids без /Count: /Count узла не равен числу листьев.
    refused(&mut doc, 2, "Kids", Object::Array(vec![Object::Ref(id(3))]));
}

#[test]
fn count_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    refused(&mut doc, 2, "Count", Object::Int(3));
}

#[test]
fn parent_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    let tree = |doc: &Document| {
        doc.warnings()
            .iter()
            .filter(|warning| warning.code == "pdf.page_tree")
            .map(|warning| warning.object)
            .collect::<Vec<_>>()
    };
    assert!(tree(&doc).is_empty());
    set(&mut doc, 5, "Parent", Object::Ref(id(1))).unwrap();
    assert_eq!(tree(&doc), vec![Some(id(5))]);
    // Обратная правка — предупреждение пересборки уходит.
    set(&mut doc, 5, "Parent", Object::Ref(id(2))).unwrap();
    assert!(tree(&doc).is_empty());
}

#[test]
fn resources_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    assert_eq!(
        doc.page(1).unwrap().unwrap().resources().holder(),
        Some(id(2))
    );
    set(&mut doc, 3, "Resources", Object::Ref(id(7))).unwrap();
    assert_eq!(
        doc.page(1).unwrap().unwrap().resources().holder(),
        Some(id(7))
    );
    assert_eq!(
        doc.page(2).unwrap().unwrap().resources().holder(),
        Some(id(2))
    );
}

#[test]
fn media_box_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "MediaBox", rect([0, 0, 300, 400])).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert_eq!(
        (page.media_box().right, page.media_box().top),
        (300.0, 400.0)
    );
    let other = doc.page(2).unwrap().unwrap();
    assert_eq!(
        (other.media_box().right, other.media_box().top),
        (200.0, 100.0)
    );
}

#[test]
fn crop_box_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "CropBox", rect([10, 10, 100, 90])).unwrap();
    let crop = doc.page(1).unwrap().unwrap().crop_box();
    assert_eq!(
        (crop.left, crop.bottom, crop.right, crop.top),
        (10.0, 10.0, 100.0, 90.0)
    );
}

#[test]
fn rotate_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "Rotate", Object::Int(90)).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 90);
    assert_eq!(doc.page(2).unwrap().unwrap().rotate(), 0);
}

#[test]
fn user_unit_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "UserUnit", Object::Int(2)).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().user_unit(), 2.0);
}

/// Ленивые чтения видят правки сразу; исходный `File` прежний (копия при записи).
#[test]
fn lazy_reads_see_edits() {
    let mut doc = open(&two_pages(&[]));
    let data = b"0 g 0 0 50 50 re f".to_vec();
    let contents = doc
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(data.clone())),
        })
        .unwrap();
    set(&mut doc, 3, "Contents", Object::Ref(contents)).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let streams = page.contents().unwrap().value;
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].id(), Some(contents));
    let mut decoded = Vec::new();
    let stream = streams[0].stream().unwrap();
    doc.decode(
        stream,
        usize::MAX,
        &mut ifpdf_model::filter::Work::new(usize::MAX),
        |chunk| decoded.extend_from_slice(chunk),
    )
    .unwrap();
    assert_eq!(decoded, data);
    // Исходник не тронут.
    let file = doc.store().file().unwrap();
    let source = file.get(id(3)).unwrap().unwrap();
    match &source.body {
        Body::Object(Object::Dict(dict)) => {
            assert_eq!(dict.get(b"Contents"), Some(&Object::Ref(id(4))));
        }
        other => panic!("{other:?}"),
    }
}

/// Трейлер — любая правка: новый `/Info` виден `info()`.
#[test]
fn trailer_edit_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    let info = Dict::from_pairs(vec![(Name::new("Title"), Object::Str(b"t".to_vec()))]).unwrap();
    let new = doc.add(Put::Object(Object::Dict(info))).unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Producer"),
        Some(&Object::Str(b"pdfe".to_vec()))
    );
    doc.set_trailer(Name::new("Info"), Some(Object::Ref(new)))
        .unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Title"),
        Some(&Object::Str(b"t".to_vec()))
    );
    // Ссылка на не словарь: пересборка отказывает, трейлер прежний.
    let number = doc.add(Put::Object(Object::Int(1))).unwrap();
    let error = doc
        .set_trailer(Name::new("Info"), Some(Object::Ref(number)))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert_eq!(doc.store().trailer().get(b"Info"), Some(&Object::Ref(new)));
    assert_eq!(
        doc.info().unwrap().get(b"Title"),
        Some(&Object::Str(b"t".to_vec()))
    );
}

/// Место ошибки трейлерного `/Info` после правки (отклонение 19): без правки трейлера —
/// смещение секции трейлера исходника, как при открытии; трейлер правлен — смещения нет:
/// прежнее указало бы на трейлер исходника, а не на правленый.
#[test]
fn info_error_offset_is_the_source_trailer_only_without_trailer_edits() {
    let mut doc = open(&two_pages(&[]));
    let trailer = doc.store().file().unwrap().index().revisions[0].offset;
    // Правка самого /Info: трейлер не правлен.
    let error = doc.put(id(8), Put::Object(Object::Int(1))).unwrap_err();
    assert_eq!(
        (error.kind, error.object, error.offset),
        (ErrorKind::Malformed, Some(id(8)), Some(trailer))
    );
    // Та же правка вместе с правкой трейлера.
    let error = doc
        .batch(|batch| {
            batch.set_trailer(Name::new("Custom"), Some(Object::Int(1)))?;
            batch.put(id(8), Put::Object(Object::Int(1)))
        })
        .unwrap_err();
    assert_eq!(
        (error.kind, error.object, error.offset),
        (ErrorKind::Malformed, Some(id(8)), None)
    );
    // Открытие того же дефекта: место — тоже секция трейлера (`startxref`).
    let bad = two_pages(&[(8, "1")]);
    let opened = Document::open(Bytes::from(bad.clone()), &Limits::default()).unwrap_err();
    let tail = String::from_utf8_lossy(&bad[bad.len() - 32..]).into_owned();
    let startxref: usize = tail
        .split("startxref")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|number| number.parse().ok())
        .unwrap();
    assert_eq!(
        (opened.kind, opened.object, opened.offset),
        (ErrorKind::Malformed, Some(id(8)), Some(startxref))
    );
}

/// Каталог и `/Info` — любая правка.
#[test]
fn catalog_and_info_edits_rebuild() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 1, "Lang", Object::Str(b"ru".to_vec())).unwrap();
    assert_eq!(
        doc.catalog().get(b"Lang"),
        Some(&Object::Str(b"ru".to_vec()))
    );
    set(&mut doc, 8, "Creator", Object::Str(b"x".to_vec())).unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Creator"),
        Some(&Object::Str(b"x".to_vec()))
    );
    // /Version каталога: версия документа.
    set(&mut doc, 1, "Version", Object::Name(Name::new("2.0"))).unwrap();
    assert_eq!(doc.version(), Version { major: 2, minor: 0 });
}

/// Объект по ссылке из бокса (`derefs`) — любая правка.
#[test]
fn deref_edit_rebuilds() {
    let mut doc = open(&two_pages(&[
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R /Contents 4 0 R >>",
        ),
        (9, "[0 0 200 100]"),
    ]));
    doc.put(id(9), Put::Object(rect([0, 0, 500, 600]))).unwrap();
    let media = doc.page(1).unwrap().unwrap().media_box();
    assert_eq!((media.right, media.top), (500.0, 600.0));
}

/// `/Info` — любая правка, даже если это словарь страницы (правка не задевает ключей
/// дерева).
#[test]
fn info_that_is_a_page_rebuilds() {
    // Та же длина: смещения xref прежние.
    let mut bytes = two_pages(&[]);
    let at = bytes
        .windows(11)
        .position(|window| window == b"/Info 8 0 R")
        .unwrap();
    bytes[at + 6] = b'3';
    let mut doc = open(&bytes);
    set(&mut doc, 3, "Title", Object::Str(b"t".to_vec())).unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Title"),
        Some(&Object::Str(b"t".to_vec()))
    );
}

/// Ссылка бокса на отсутствующий объект: новый объект под этим номером (висячая ссылка,
/// Р2) пересобирает вид — страница читается с новым боксом.
#[test]
fn revived_box_reference_rebuilds() {
    let mut doc = open(&two_pages(&[(
        3,
        "<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R /Contents 4 0 R >>",
    )]));
    assert_eq!(doc.page(1).unwrap().unwrap_err().kind, ErrorKind::Malformed);
    let added = doc.add(Put::Object(rect([0, 0, 300, 200]))).unwrap();
    assert_eq!(added, id(9));
    let media = doc.page(1).unwrap().unwrap().media_box();
    assert_eq!((media.right, media.top), (300.0, 200.0));
}

/// Прочий объект, прочитанный открытием (`/Kids` по ссылке), — любая правка; правка
/// нескольких объектов — `batch` с одной пересборкой.
#[test]
fn opened_object_edit_rebuilds() {
    let bytes = two_pages(&[
        (
            2,
            "<< /Type /Pages /Count 2 /Kids 9 0 R /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (9, "[3 0 R 5 0 R]"),
    ]);
    let mut doc = open(&bytes);
    // Один массив без /Count — дерево неверно: отказ, документ прежний.
    let error = doc
        .put(id(9), Put::Object(Object::Array(vec![Object::Ref(id(3))])))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert_eq!(doc.page_count(), 2);
    assert_eq!(doc.store().changed().count(), 0);
    doc.batch(|batch| {
        batch.put(id(9), Put::Object(Object::Array(vec![Object::Ref(id(3))])))?;
        batch.edit(id(2), |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.insert(Name::new("Count"), Object::Int(1));
            }
            Ok(())
        })?;
        batch.free(id(5))
    })
    .unwrap();
    assert_eq!(doc.page_count(), 1);
    assert!(doc.get(id(5)).unwrap().is_none());
}

/// Запись дерева внутри другого объекта — любая правка держателя.
#[test]
fn record_inside_holder_rebuilds() {
    let bytes = two_pages(&[
        (
            2,
            "<< /Type /Pages /Count 1 /Kids 9 0 R /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (
            9,
            "[<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 60] /Contents 4 0 R >>]",
        ),
    ]);
    let mut doc = open(&bytes);
    let page = Object::Dict(
        Dict::from_pairs(vec![
            (Name::new("Type"), Object::Name(Name::new("Page"))),
            (Name::new("Parent"), Object::Ref(id(2))),
            (Name::new("MediaBox"), rect([0, 0, 70, 80])),
            (Name::new("Contents"), Object::Ref(id(4))),
        ])
        .unwrap(),
    );
    doc.put(id(9), Put::Object(Object::Array(vec![page])))
        .unwrap();
    let media = doc.page(1).unwrap().unwrap().media_box();
    assert_eq!((media.right, media.top), (70.0, 80.0));
}

/// `free` страницы, которая стоит в дереве, — пересборка и отказ.
#[test]
fn freeing_a_page_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    let error = doc.free(id(5)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(doc.get(id(5)).unwrap().is_some());
}

/// Ошибка замыкания `batch` — все правки откатываются, номера новых объектов тоже.
#[test]
fn batch_error_rolls_back() {
    let mut doc = open(&two_pages(&[]));
    let error = doc
        .batch(|batch| {
            batch.add(Put::Object(Object::Int(1)))?;
            batch.edit(id(3), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("Rotate"), Object::Int(90));
                }
                Ok(())
            })?;
            batch.require_version(Version { major: 2, minor: 0 });
            batch.set_trailer(Name::new("Size"), None)
        })
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(doc.store().changed().count(), 0);
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 0);
    assert_eq!(doc.version(), Version { major: 1, minor: 7 });
    assert_eq!(doc.add(Put::Object(Object::Null)).unwrap(), id(9));
    // Вложенной транзакции ручка не открывает: у `Batch` нет `begin` (отказ `Store` —
    // тест `ifpdf-cos`, `store/tests.rs`).
}

/// Ручка `batch` читает правки своей транзакции; `require_version` в ней действует после
/// успеха (ревью диффа части 4, п. 4).
#[test]
fn batch_reads_its_own_edits() {
    let mut doc = open(&two_pages(&[]));
    let added = doc
        .batch(|batch| {
            let added = batch.add(Put::Object(Object::Int(7)))?;
            assert_eq!(
                batch.get(added)?.map(|parsed| parsed.body.clone()),
                Some(Body::Object(Object::Int(7)))
            );
            batch.set_trailer(Name::new("Custom"), Some(Object::Ref(added)))?;
            assert_eq!(
                batch.store().trailer().get(b"Custom"),
                Some(&Object::Ref(added))
            );
            batch.require_version(Version { major: 2, minor: 0 });
            Ok(added)
        })
        .unwrap();
    assert_eq!(
        doc.store().trailer().get(b"Custom"),
        Some(&Object::Ref(added))
    );
    assert_eq!(doc.version(), Version { major: 2, minor: 0 });
}

/// Паника в замыкании `batch` откатывает правки (ревью диффа части 4, п. 3): документ
/// прежний, журнал закрыт, запись не видит половины `batch`: полная запись — как у
/// свежего открытия (дописывание без правок — вход: тест продукта).
#[test]
fn panic_in_batch_rolls_back() {
    let bytes = two_pages(&[]);
    let mut doc = open(&bytes);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        doc.batch::<()>(|batch| {
            batch.add(Put::Object(Object::Int(1)))?;
            batch.edit(id(3), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("Rotate"), Object::Int(90));
                }
                Ok(())
            })?;
            panic!("сбой посреди batch")
        })
    }));
    assert!(caught.is_err());
    assert_eq!(doc.store().changed().count(), 0);
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 0);
    assert_eq!(
        doc.save(&SaveOptions::default()).unwrap().bytes,
        open(&bytes).save(&SaveOptions::default()).unwrap().bytes
    );
    // Журнал закрыт: следующая правка идёт, номер нового объекта не потрачен.
    assert_eq!(doc.add(Put::Object(Object::Null)).unwrap(), id(9));
}

/// Р12: `require_version` поднимает версию документа и выхода, не понижает (дописывание —
/// тест продукта).
#[test]
fn require_version_raises_the_version() {
    let v20 = Version { major: 2, minor: 0 };
    let mut doc = open(&two_pages(&[]));
    doc.require_version(v20);
    doc.require_version(Version { major: 1, minor: 4 });
    assert_eq!(doc.version(), v20);
    assert_eq!(doc.header(), Version { major: 1, minor: 7 });
    let full = doc.save(&SaveOptions::default()).unwrap();
    assert!(full.bytes.as_ref().starts_with(b"%PDF-2.0\n"));
    assert_eq!(open(full.bytes.as_ref()).version(), v20);
}

/// S1-88 E1 (d): after `set_version` a later requirement above it is not a silent raise — the save
/// refuses naming both versions (an XMP write asks 1.4).
#[test]
fn set_version_caps_a_later_requirement() {
    let (v13, v14) = (
        Version { major: 1, minor: 3 },
        Version { major: 1, minor: 4 },
    );
    let mut doc = open(&two_pages(&[]));
    doc.set_version(v13).unwrap();
    doc.batch(|batch| {
        batch.require_version(v14);
        Ok(())
    })
    .unwrap();
    let error = doc.save(&SaveOptions::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    let text = error.to_string();
    assert!(text.contains("1.4") && text.contains("1.3"), "{text}");
}

/// S1-88 E1 (d): `set_version` replaces a requirement recorded before it, gives the new `version()`
/// at once although no object changed, and caps the layout floor: a source with an xref stream is
/// saved with a classic table, an explicit compact layout refuses naming 1.5 and the cap.
#[test]
fn set_version_replaces_requirements_and_caps_the_layout() {
    let (v14, v17) = (
        Version { major: 1, minor: 4 },
        Version { major: 1, minor: 7 },
    );
    let compact = SaveOptions {
        layout: Layout::Compact,
        ..SaveOptions::default()
    };
    let source = open(&two_pages(&[])).save(&compact).unwrap().bytes;
    let mut doc = open(source.as_ref());
    assert!(doc.catalog().get(b"Version").is_none());
    doc.require_version(v17);
    doc.set_version(v14).unwrap();
    assert_eq!(doc.version(), v14);
    let saved = doc.save(&SaveOptions::default()).unwrap().bytes;
    let bytes = saved.as_ref();
    assert!(bytes.starts_with(b"%PDF-1.4\n"));
    assert!(bytes.windows(5).any(|window| window == b"\nxref"));
    assert!(
        !bytes
            .windows(10)
            .any(|window| window == b"/Type/XRef" || window == b"/Type /XRe")
    );
    assert_eq!(open(bytes).version(), v14);
    let error = doc.save(&compact).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    let text = error.to_string();
    assert!(text.contains("1.5") && text.contains("1.4"), "{text}");
}

/// Записанный документ открывается с теми же правками (полная запись; дописывание — тест
/// продукта).
#[test]
fn saved_document_has_the_edits() {
    let mut doc = open(&two_pages(&[]));
    let contents = doc
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(b"0 g 1 1 5 5 re f".to_vec())),
        })
        .unwrap();
    doc.batch(|batch| {
        batch.edit(id(3), |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.insert(Name::new("Contents"), Object::Ref(contents));
                dict.insert(Name::new("MediaBox"), rect([0, 0, 300, 300]));
            }
            Ok(())
        })
    })
    .unwrap();
    for options in [
        SaveOptions::default(),
        SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        },
    ] {
        let saved = doc.save(&options).unwrap();
        let reopened = open(saved.bytes.as_ref());
        assert_eq!(reopened.page_count(), 2);
        let page = reopened.page(1).unwrap().unwrap();
        assert_eq!(page.media_box(), doc.page(1).unwrap().unwrap().media_box());
        assert_eq!(page.contents().unwrap().value[0].id(), Some(contents));
        assert_eq!(dict_of(&reopened, 3), dict_of(&doc, 3));
    }
}
