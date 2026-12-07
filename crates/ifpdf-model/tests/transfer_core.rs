//! Ядро переноса (бриф S1-33, A2): верность копии, общие объекты, номера, циклы, Р4,
//! другая цель, откат, освобождённая копия, пределы, внешний поток, версия цели.
//!
//! В каждом случае цель проверяется в памяти и после записи `Classic` и нового
//! открытия: `changed()` — ровно ожидаемое, нетронутые объекты цели — те же байты.
use std::collections::BTreeSet;

use ifpdf_cos::testing::flat;
use ifpdf_model::{
    Body, Bytes, Document, ErrorKind, Layout, Limits, ObjId, Object, SaveOptions, Transfer, Version,
};

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

/// Источник: каталог 1, дерево 2, страница 3 и тела `extra`.
fn source_with(version: &str, extra: &[(u32, &[u8])]) -> Document {
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (
            3,
            0,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>",
        ),
    ];
    objects.extend(extra.iter().map(|(number, body)| (*number, 0, *body)));
    open(&flat(version, &objects))
}

/// Цель: файл с каталогом 1, деревом 2, страницей 3 и словарями 4, 5 — у них
/// проверяется неизменность байтов.
fn target_file(version: &str) -> Document {
    open(&flat(
        version,
        &[
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (
                3,
                0,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>",
            ),
            (4, 0, b"<< /Keep 1.50 /Name /X >>"),
            (5, 0, b"[1 2 3]"),
        ],
    ))
}

fn classic() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    }
}

fn changed(doc: &Document) -> BTreeSet<ObjId> {
    doc.store().changed().collect()
}

/// Запись `Classic` и новое открытие: копии читаются так же, нетронутые объекты 1–5
/// цели (кроме тронутых) — те же байты.
fn check_saved(doc: &Document, copies: &[ObjId]) -> Document {
    let saved = doc.save(&classic()).unwrap();
    let reopened = open(&saved.bytes);
    for copy in copies {
        assert_eq!(
            seen(&reopened, *copy),
            seen(doc, *copy),
            "копия {copy:?} после записи"
        );
    }
    let touched: BTreeSet<u32> = doc.store().changed().map(|id| id.num).collect();
    if let Some(file) = doc.store().file() {
        for number in 1..=5 {
            if touched.contains(&number) || file.raw(id(number)).unwrap().is_none() {
                continue;
            }
            let before = file.raw(id(number)).unwrap().unwrap().to_vec();
            let after = reopened
                .store()
                .file()
                .unwrap()
                .raw(id(number))
                .unwrap()
                .unwrap()
                .to_vec();
            assert_eq!(before, after, "нетронутый объект {number}");
        }
    }
    reopened
}

/// Значение и байты данных потока.
fn seen(doc: &Document, at: ObjId) -> Option<(Object, Option<Vec<u8>>)> {
    Some(match doc.get(at).unwrap()?.body.clone() {
        Body::Object(object) => (object, None),
        Body::Stream(stream) => (Object::Dict(stream.dict), Some(stream.data.to_vec())),
    })
}

fn object(doc: &Document, at: ObjId) -> Object {
    match doc.get(at).unwrap().unwrap().body.clone() {
        Body::Object(object) => object,
        Body::Stream(stream) => Object::Dict(stream.dict),
    }
}

fn dict_of(doc: &Document, at: ObjId) -> ifpdf_model::Dict {
    match object(doc, at) {
        Object::Dict(dict) => dict,
        other => panic!("не словарь: {other:?}"),
    }
}

fn keys(dict: &ifpdf_model::Dict) -> Vec<String> {
    dict.iter()
        .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
        .collect()
}

/// Верность копии: порядок ключей, лексема `1.50`, `Int`, ссылки по карте; поток — те
/// же байты и фильтры, `/Length` на своём месте, ссылка `/Length` не обходится.
#[test]
fn copy_is_faithful() {
    let data = ifpdf_cos::testing::zlib(b"0 0 1 rg 0 0 10 10 re f");
    let stream = [
        b"<< /Filter /FlateDecode /Length 9 0 R /DecodeParms null /Z 7 0 R >>\nstream\n".to_vec(),
        data.clone(),
        b"\nendstream".to_vec(),
    ]
    .concat();
    let length = data.len().to_string();
    let source = source_with(
        "1.7",
        &[
            (
                6,
                b"<< /Zeta 1.50 /Alpha 7 /Ref 7 0 R /Arr [1.50 (s) 8 0 R] /S 8 0 R >>",
            ),
            (7, b"<< /Inner true >>"),
            (8, &stream),
            (9, length.as_bytes()),
        ],
    );
    let mut target = target_file("1.7");
    let mut transfer = Transfer::new(&source);
    let moved = transfer.objects(&mut target, &[id(6)]).unwrap();
    // Pre-order: 6, 7, 8 — объект длины 9 не скопирован.
    assert_eq!(moved.value, vec![id(6)]);
    assert_eq!(moved.report.copied, 3);
    assert_eq!(changed(&target), [id(6), id(7), id(8)].into());
    let root = dict_of(&target, id(6));
    assert_eq!(keys(&root), ["Zeta", "Alpha", "Ref", "Arr", "S"]);
    match root.get(b"Zeta") {
        Some(Object::Real(real)) => assert_eq!(real.lexeme(), b"1.50"),
        other => panic!("{other:?}"),
    }
    assert_eq!(root.get(b"Alpha"), Some(&Object::Int(7)));
    assert_eq!(root.get(b"Ref"), Some(&Object::Ref(id(7))));
    assert_eq!(root.get(b"S"), Some(&Object::Ref(id(8))));
    let Body::Stream(copy) = target.get(id(8)).unwrap().unwrap().body.clone() else {
        panic!("не поток");
    };
    assert_eq!(&copy.data[..], &data[..]);
    assert_eq!(keys(&copy.dict), ["Filter", "Length", "DecodeParms", "Z"]);
    assert_eq!(
        copy.dict.get(b"Length"),
        Some(&Object::Int(data.len() as i64))
    );
    assert_eq!(copy.dict.get(b"Z"), Some(&Object::Ref(id(7))));
    let reopened = check_saved(&target, &[id(6), id(7), id(8)]);
    let Body::Stream(saved) = reopened.get(id(8)).unwrap().unwrap().body.clone() else {
        panic!("не поток");
    };
    assert_eq!(&saved.data[..], &data[..]);
    assert!(
        reopened.get(id(9)).unwrap().is_none(),
        "объект длины не скопирован"
    );
}

/// Общие объекты: два «ресурса» с общим шрифтом и изображением — одна копия; повтор
/// вызова — 0 новых; три вызова с пересечением — объединение.
#[test]
fn shared_objects_are_copied_once() {
    let source = source_with(
        "1.7",
        &[
            (6, b"<< /Font << /F 8 0 R >> /XObject << /I 9 0 R >> >>"),
            (7, b"<< /Font << /F 8 0 R >> /XObject << /I 9 0 R >> /X 10 0 R >>"),
            (8, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
            (9, b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x80\nendstream"),
            (10, b"<< /Y 11 0 R >>"),
            (11, b"42"),
        ],
    );
    let mut target = target_file("1.7");
    let mut transfer = Transfer::new(&source);
    let first = transfer.objects(&mut target, &[id(6), id(7)]).unwrap();
    // 6, 8, 9, 7, 10, 11.
    assert_eq!(first.report.copied, 6);
    assert_eq!(first.value, vec![id(6), id(9)]);
    let after_first = changed(&target);
    let again = transfer.objects(&mut target, &[id(6), id(7)]).unwrap();
    assert_eq!(again.report.copied, 0);
    assert_eq!(again.report.reused, 2);
    assert_eq!(again.value, first.value);
    assert_eq!(changed(&target), after_first);
    let third = transfer.objects(&mut target, &[id(10), id(8)]).unwrap();
    assert_eq!(third.report.copied, 0);
    assert_eq!(third.value, vec![id(10), id(7)]);
    check_saved(&target, &first.value);
}

/// Номера: `base` + индекс pre-order; два свежих прогона — одни номера; `[a, b]` и
/// `[b, a]` — то же множество, номера по порядку корней.
#[test]
fn numbers_follow_preorder() {
    let source = source_with(
        "1.7",
        &[
            (6, b"<< /B 8 0 R /A 7 0 R >>"),
            (7, b"<< /C 9 0 R >>"),
            (8, b"[9 0 R]"),
            (9, b"(leaf)"),
        ],
    );
    let run = |roots: &[ObjId]| {
        let mut target = target_file("1.7");
        let mut transfer = Transfer::new(&source);
        let moved = transfer.objects(&mut target, roots).unwrap();
        let copies: Vec<(ObjId, Object)> = changed(&target)
            .into_iter()
            .map(|at| (at, object(&target, at)))
            .collect();
        (moved.value, copies)
    };
    let (value, copies) = run(&[id(6)]);
    assert_eq!(value, vec![id(6)]);
    // 6 → base 6; затем 8 (первый ключ /B), 9 (из 8), 7.
    assert_eq!(
        copies.iter().map(|(at, _)| at.num).collect::<Vec<_>>(),
        [6, 7, 8, 9]
    );
    assert_eq!(
        object(
            &{
                let mut target = target_file("1.7");
                Transfer::new(&source)
                    .objects(&mut target, &[id(6)])
                    .unwrap();
                target
            },
            id(7)
        ),
        Object::Array(vec![Object::Ref(id(8))])
    );
    assert_eq!(run(&[id(6)]), (value, copies), "два свежих прогона");
    let (ab, ab_copies) = run(&[id(7), id(8)]);
    let (ba, ba_copies) = run(&[id(8), id(7)]);
    // [7, 8]: 7 → 6, 9 → 7, 8 → 8; [8, 7]: 8 → 6, 9 → 7, 7 → 8.
    assert_eq!(ab, vec![id(6), id(8)]);
    assert_eq!(ba, vec![id(8), id(6)].into_iter().rev().collect::<Vec<_>>());
    assert_eq!(ab_copies.len(), ba_copies.len());
}

/// Циклы: форма ссылается на себя через `/Resources /XObject`; A ↔ B; `Popup` ↔
/// `/Parent`; цикл из 10⁵ форм. Итог — копия того же цикла.
#[test]
fn cycles_are_copied_as_cycles() {
    let source = source_with(
        "1.7",
        &[
            (6, b"<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /Me 6 0 R >> >> /Length 0 >>\nstream\n\nendstream"),
            (7, b"<< /Other 8 0 R >>"),
            (8, b"<< /Other 7 0 R >>"),
            (9, b"<< /Type /Annot /Subtype /Text /Rect [0 0 1 1] /Popup 10 0 R /P 3 0 R >>"),
            (10, b"<< /Type /Annot /Subtype /Popup /Rect [0 0 1 1] /Parent 9 0 R >>"),
        ],
    );
    let mut target = target_file("1.7");
    let mut transfer = Transfer::new(&source);
    let moved = transfer
        .objects(&mut target, &[id(6), id(7), id(9)])
        .unwrap();
    assert_eq!(moved.value, vec![id(6), id(7), id(9)]);
    let form = dict_of(&target, id(6));
    let Some(Object::Dict(resources)) = form.get(b"Resources") else {
        panic!("ресурсы");
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
        panic!("/XObject");
    };
    assert_eq!(xobjects.get(b"Me"), Some(&Object::Ref(id(6))));
    assert_eq!(
        dict_of(&target, id(7)).get(b"Other"),
        Some(&Object::Ref(id(8)))
    );
    assert_eq!(
        dict_of(&target, id(8)).get(b"Other"),
        Some(&Object::Ref(id(7)))
    );
    assert_eq!(
        dict_of(&target, id(9)).get(b"Popup"),
        Some(&Object::Ref(id(10)))
    );
    assert_eq!(
        dict_of(&target, id(10)).get(b"Parent"),
        Some(&Object::Ref(id(9)))
    );
    assert_eq!(dict_of(&target, id(9)).get(b"P"), Some(&Object::Null));
    assert_eq!(moved.report.page_refs, 1);
    check_saved(&target, &[id(6), id(7), id(8), id(9), id(10)]);
}

/// Цикл из 10⁵ форм: обход без рекурсии, копия — тот же цикл.
#[test]
fn long_cycle_of_forms() {
    const N: u32 = 100_000;
    let mut bodies: Vec<(u32, Vec<u8>)> = Vec::new();
    for k in 0..N {
        let next = 6 + (k + 1) % N;
        bodies.push((
            6 + k,
            format!("<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /N {next} 0 R >> >> /Length 0 >>\nstream\n\nendstream").into_bytes(),
        ));
    }
    let extra: Vec<(u32, &[u8])> = bodies.iter().map(|(n, b)| (*n, b.as_slice())).collect();
    let limits = Limits {
        entries: 200_000,
        ..Limits::default()
    };
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (
            3,
            0,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>",
        ),
    ];
    objects.extend(extra.iter().map(|(n, b)| (*n, 0, *b)));
    let source = Document::open(Bytes::from(flat("1.7", &objects)), &limits).unwrap();
    let mut target = Document::new(Version { major: 1, minor: 7 }, &limits).unwrap();
    let mut transfer = Transfer::new(&source);
    let moved = transfer.objects(&mut target, &[id(6)]).unwrap();
    assert_eq!(moved.report.copied, N as usize);
    // Новый документ: объекты 1 и 2, копии с 3 по порядку цикла.
    let last = dict_of(&target, id(3 + N - 1));
    let Some(Object::Dict(resources)) = last.get(b"Resources") else {
        panic!("ресурсы");
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
        panic!("/XObject");
    };
    assert_eq!(xobjects.get(b"N"), Some(&Object::Ref(id(3))));
}

/// Р4: ссылки на страницу, узел, каталог — `null`; массив-назначение — `null` целиком;
/// GoTo с `/D` на страницу — `/D null`; именованное назначение — как есть; ссылка на
/// отсутствующий — `null`; `/StructParent` снят у формы и изображения.
#[test]
fn references_outside_the_copy() {
    let source = source_with(
        "1.7",
        &[
            (6, b"<< /Page 3 0 R /Node 2 0 R /Catalog 1 0 R /Dest [3 0 R /Fit] /A << /S /GoTo /D [3 0 R /XYZ 0 0 0] >> /Named (chapter) /Gone 99 0 R /Keep [1 3 0 R] >>"),
            (7, b"<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /StructParent 4 /StructParents 5 /Length 0 >>\nstream\n\nendstream"),
            (8, b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /StructParent 2 /Length 1 >>\nstream\n\x80\nendstream"),
            (9, b"<< /Type /Annot /StructParent 3 >>"),
        ],
    );
    let mut target = target_file("1.7");
    let mut transfer = Transfer::new(&source);
    let moved = transfer
        .objects(&mut target, &[id(6), id(7), id(8), id(9)])
        .unwrap();
    let copy = dict_of(&target, moved.value[0]);
    assert_eq!(
        keys(&copy),
        [
            "Page", "Node", "Catalog", "Dest", "A", "Named", "Gone", "Keep"
        ]
    );
    for key in [&b"Page"[..], b"Node", b"Catalog", b"Dest", b"Gone"] {
        assert_eq!(copy.get(key), Some(&Object::Null), "{key:?}");
    }
    let Some(Object::Dict(action)) = copy.get(b"A") else {
        panic!("/A");
    };
    assert_eq!(action.get(b"D"), Some(&Object::Null));
    assert_eq!(copy.get(b"Named"), Some(&Object::Str(b"chapter".to_vec())));
    assert_eq!(
        copy.get(b"Keep"),
        Some(&Object::Array(vec![Object::Int(1), Object::Null]))
    );
    // Page, Node, Catalog, Dest, /A /D, Keep[1].
    assert_eq!(moved.report.page_refs, 6);
    assert_eq!(moved.report.missing_refs, 1);
    assert!(moved.warnings.iter().any(|w| w.code == "transfer.page_ref"));
    let form = dict_of(&target, moved.value[1]);
    assert!(!form.contains_key(b"StructParent") && !form.contains_key(b"StructParents"));
    let image = dict_of(&target, moved.value[2]);
    assert!(!image.contains_key(b"StructParent"));
    let annot = dict_of(&target, moved.value[3]);
    assert_eq!(
        annot.get(b"StructParent"),
        Some(&Object::Int(3)),
        "не форма и не изображение"
    );
    check_saved(&target, &moved.value);
}

/// Другая цель — `edit.argument`, обе цели и карта прежние.
#[test]
fn other_target_is_refused() {
    let source = source_with("1.7", &[(6, b"<< /A 7 0 R >>"), (7, b"1")]);
    let mut first = target_file("1.7");
    let mut second = target_file("1.7");
    let mut transfer = Transfer::new(&source);
    transfer.objects(&mut first, &[id(6)]).unwrap();
    let before = (changed(&first), changed(&second));
    let error = transfer.objects(&mut second, &[id(7)]).unwrap_err();
    assert_eq!(error.code(), "edit.argument");
    assert_eq!((changed(&first), changed(&second)), before);
    let again = transfer.objects(&mut first, &[id(7)]).unwrap();
    assert_eq!(again.report.copied, 0, "карта прежняя");
}

/// Откат: ошибка на третьем корне (поток с `/F`) — цель прежняя, следующий вызов даёт
/// номера свежего реестра.
#[test]
fn error_rolls_back_and_keeps_numbers() {
    let source = source_with(
        "1.7",
        &[
            (6, b"<< /A 1 >>"),
            (7, b"<< /B 6 0 R >>"),
            (8, b"<< /F (outside.bin) /Length 0 >>\nstream\n\nendstream"),
        ],
    );
    let mut target = target_file("1.7");
    let mut transfer = Transfer::new(&source);
    let error = transfer
        .objects(&mut target, &[id(6), id(7), id(8)])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(changed(&target).is_empty());
    let after = transfer.objects(&mut target, &[id(7)]).unwrap();
    let mut fresh_target = target_file("1.7");
    let fresh = Transfer::new(&source)
        .objects(&mut fresh_target, &[id(7)])
        .unwrap();
    assert_eq!(after.value, fresh.value);
    assert_eq!(changed(&target), changed(&fresh_target));
}

/// Освобождённая копия: следующий вызов, которому она нужна, — `edit.argument`, цель и
/// карта прежние.
#[test]
fn freed_copy_is_refused() {
    let source = source_with(
        "1.7",
        &[
            (6, b"<< /A 7 0 R >>"),
            (7, b"<< /X 1 >>"),
            (8, b"<< /B 7 0 R >>"),
        ],
    );
    let mut target = target_file("1.7");
    let mut transfer = Transfer::new(&source);
    let moved = transfer.objects(&mut target, &[id(6)]).unwrap();
    let copy7 = moved.value[0].num + 1;
    target.free(id(copy7)).unwrap();
    let before = changed(&target);
    let error = transfer.objects(&mut target, &[id(8)]).unwrap_err();
    assert_eq!(error.code(), "edit.argument");
    assert!(error.message.contains("freed"));
    assert_eq!(changed(&target), before);
}

/// Пределы: замыкание больше свободных `entries` — `Limit` до записи; срезы сверх
/// `file_bytes` — `Limit`; вложенность источника сверх `depth` — ошибка; цель прежняя.
#[test]
fn limits_refuse_before_writing() {
    // Объект 9 — поток в 2000 байт.
    let mut bytes_9 = b"<< /Length 2000 >>\nstream\n".to_vec();
    bytes_9.extend(std::iter::repeat_n(b'x', 2000));
    bytes_9.extend_from_slice(b"\nendstream");
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (
            3,
            0,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>",
        ),
        (6, 0, b"[7 0 R 8 0 R 9 0 R]"),
        (7, 0, b"1"),
        (8, 0, b"2"),
    ];
    objects.push((9, 0, &bytes_9));
    let source = open(&flat("1.7", &objects));
    // Живых у нового документа 2, новых 4: 6 > 5.
    let small = Limits {
        entries: 5,
        ..Limits::default()
    };
    let mut target = Document::new(Version { major: 1, minor: 7 }, &small).unwrap();
    let before = changed(&target);
    let error = Transfer::new(&source)
        .objects(&mut target, &[id(6)])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(changed(&target), before);

    let tight = Limits {
        file_bytes: 1500,
        ..Limits::default()
    };
    let mut target = Document::new(Version { major: 1, minor: 7 }, &tight).unwrap();
    let before = changed(&target);
    let error = Transfer::new(&source)
        .objects(&mut target, &[id(6)])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(changed(&target), before);

    let deep = format!("<< /D {}1{} >>", "[".repeat(70), "]".repeat(70));
    let shallow = Limits {
        depth: 64,
        ..Limits::default()
    };
    let deep_source = Document::open(
        Bytes::from(flat(
            "1.7",
            &[
                (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
                (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                (
                    3,
                    0,
                    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>",
                ),
                (6, 0, b"<< /X 7 0 R >>"),
                (7, 0, deep.as_bytes()),
            ],
        )),
        &shallow,
    )
    .unwrap();
    let mut target = target_file("1.7");
    let error = Transfer::new(&deep_source)
        .objects(&mut target, &[id(6)])
        .unwrap_err();
    assert!(matches!(
        error.kind,
        ErrorKind::Limit | ErrorKind::Malformed
    ));
    assert!(changed(&target).is_empty());
}

/// Внешний поток (`/F`) — `Unsupported`.
#[test]
fn external_stream_is_unsupported() {
    let source = source_with(
        "1.7",
        &[(6, b"<< /F (data.bin) /Length 0 >>\nstream\n\nendstream")],
    );
    let mut target = target_file("1.7");
    let error = Transfer::new(&source)
        .objects(&mut target, &[id(6)])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(changed(&target).is_empty());
}

/// Версия цели (Р3): источник 2.0 поднимает цель 1.7 до 2.0 (выход `%PDF-2.0` с
/// `/ID`); 1.4 её не меняет; ошибка вызова оставляет 1.7.
#[test]
fn target_version_follows_source() {
    let v17 = Version { major: 1, minor: 7 };
    let v20 = Version { major: 2, minor: 0 };
    let source = source_with(
        "2.0",
        &[
            (6, b"<< /A 1 >>"),
            (7, b"<< /F (x) /Length 0 >>\nstream\n\nendstream"),
        ],
    );
    let mut failed = target_file("1.7");
    Transfer::new(&source)
        .objects(&mut failed, &[id(6), id(7)])
        .unwrap_err();
    assert_eq!(failed.version(), v17);
    let mut target = target_file("1.7");
    Transfer::new(&source)
        .objects(&mut target, &[id(6)])
        .unwrap();
    assert_eq!(target.version(), v20);
    let saved = target.save(&classic()).unwrap();
    assert!(saved.bytes.starts_with(b"%PDF-2.0"));
    let reopened = open(&saved.bytes);
    assert!(reopened.store().trailer().contains_key(b"ID"));

    let old = source_with("1.4", &[(6, b"<< /A 1 >>")]);
    let mut target = target_file("1.7");
    Transfer::new(&old).objects(&mut target, &[id(6)]).unwrap();
    assert_eq!(target.version(), v17);

    // Заголовок вне списка версий: цель — наибольшая настоящая не выше, запись идёт.
    for (header, expected) in [("3.2", v20), ("1.9", v17)] {
        let odd = source_with(header, &[(6, b"<< /A 1 >>")]);
        let mut target = target_file("1.7");
        Transfer::new(&odd).objects(&mut target, &[id(6)]).unwrap();
        assert_eq!(target.version(), expected, "{header}");
        target.save(&classic()).unwrap();
    }
}

/// Детерминизм (A10): тот же вызов на свежих документах — одни байты `Classic`.
#[test]
fn same_call_same_bytes() {
    let source = source_with(
        "1.7",
        &[
            (6, b"<< /B 8 0 R /A 7 0 R >>"),
            (7, b"<< /C 8 0 R >>"),
            (8, b"[3 0 R 99 0 R]"),
        ],
    );
    let run = || {
        let mut target = target_file("1.7");
        Transfer::new(&source)
            .objects(&mut target, &[id(6)])
            .unwrap();
        let saved = target.save(&classic()).unwrap().bytes.to_vec();
        let again = open(&saved).save(&classic()).unwrap().bytes.to_vec();
        (saved, again)
    };
    let (first, reread) = run();
    assert_eq!(run().0, first);
    assert_eq!(reread, first, "save(open(save(x))) == save(x)");
}
