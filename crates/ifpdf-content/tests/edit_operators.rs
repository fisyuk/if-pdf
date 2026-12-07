//! Записи операторов и правка в чужой транзакции (бриф S1-43, Р12: `operators`,
//! `Rewrite::prepare` / `Prepared::commit`).
mod common;

use std::collections::BTreeMap;

use common::{build, stream};
use ifpdf_content::edit::{OpTarget, Rewrite, Scope, operators};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_cos::testing::zlib;
use ifpdf_model::{Body, Bytes, Document, EditOptions, Limits, Name, ObjId, Object, SaveOptions};

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// Страница 10 под корнем 2 с ключами `page`; `objects` — прочие тела.
fn file(page: &str, objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    all.insert(
        2,
        b"<< /Type /Pages /Kids [10 0 R] /Count 1 /MediaBox [0 0 100 100] >>".to_vec(),
    );
    all.insert(
        10,
        format!("<< /Type /Page /Parent 2 0 R {page} >>").into_bytes(),
    );
    for (number, body) in objects {
        all.insert(*number, body.clone());
    }
    build(&all, b"")
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn data(doc: &Document, number: u32) -> Vec<u8> {
    let parsed = doc.get(id(number)).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("не поток {number}")
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 24);
    doc.decode(stream, 1 << 24, &mut work, |block| {
        out.extend_from_slice(block)
    })
    .unwrap();
    out
}

/// Байты места в одном потоке.
fn bytes_at(doc: &Document, span: Span) -> Vec<u8> {
    assert_eq!(span.from.stream, span.to.stream);
    let all = data(doc, span.from.stream.id().num);
    all[span.from.offset as usize..span.to.offset as usize].to_vec()
}

/// Записи страницы из двух частей: каждая — операнды и имя по месту в потоке, порядок
/// — как в потоке; встроенное изображение — одна запись от `BI` до `EI`, хвост — от `ID`.
#[test]
fn page_records_match_stream_bytes() {
    let part1 = "q /CS0 cs 0.5 scn 0 0 10 10 re f";
    let part2 = "BI /W 2 /H 1 /CS /G /BPC 8 ID \u{1}\u{2} EI [1 2] 0 d Q";
    let bytes = file(
        "/Contents [20 0 R 21 0 R] /Resources << /ColorSpace << /CS0 /DeviceGray >> >>",
        &[
            (20, stream(b"", part1.as_bytes())),
            (21, stream(b"/Filter /FlateDecode", &zlib(part2.as_bytes()))),
        ],
    );
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    let records = operators(&doc, OpTarget::Page(&page)).unwrap();
    let names: Vec<&[u8]> = records.iter().map(|r| r.name.as_slice()).collect();
    assert_eq!(
        names,
        [&b"q"[..], b"cs", b"scn", b"re", b"f", b"BI", b"d", b"Q"]
    );
    for record in &records {
        let at = bytes_at(&doc, record.span);
        // Место — от первого операнда (или имени) до конца оператора.
        assert!(
            at.ends_with(b"EI") || at.ends_with(&record.name),
            "{record:?}"
        );
        assert!(!at[0].is_ascii_whitespace(), "{record:?}");
        if record.operands.is_empty() && record.name != b"BI" {
            assert_eq!(at, record.name, "{record:?}");
        }
    }
    let cs = &records[1];
    assert_eq!(cs.operands, [Object::Name(Name::new("CS0"))]);
    assert_eq!(bytes_at(&doc, cs.span), b"/CS0 cs");
    assert_eq!(
        cs.span.from.stream,
        StreamRef::Contents {
            part: 0,
            id: id(20)
        }
    );
    let bi = &records[5];
    assert!(bi.operands.is_empty());
    assert_eq!(
        bi.span.from.stream,
        StreamRef::Contents {
            part: 1,
            id: id(21)
        }
    );
    let whole = bytes_at(&doc, bi.span);
    assert!(whole.starts_with(b"BI /W 2"));
    let inline = bi.inline.as_ref().unwrap();
    assert!(whole.ends_with(&inline.tail));
    assert_eq!(inline.tail, b"ID \x01\x02 EI");
    let dict = inline.dict.as_ref().unwrap();
    assert_eq!(dict.get(b"CS"), Some(&Object::Name(Name::new("G"))));
    let d = &records[6];
    assert_eq!(bytes_at(&doc, d.span), b"[1 2] 0 d");
}

/// Поток объекта: длина данных встроенного изображения с именованным пространством — по
/// его собственным ресурсам (Separation — одна компонента): `EI` внутри данных не
/// конец, запись та же, что у сканера.
#[test]
fn form_inline_image_length_by_own_resources() {
    let form = b"BI /W 3 /H 1 /CS /X /BPC 8 ID EI  EI 0 g";
    let bytes = file(
        "/Contents 20 0 R /Resources << /XObject << /F 30 0 R >> >>",
        &[
            (20, stream(b"", b"/F Do")),
            (
                30,
                stream(
                    b"/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                      /Resources << /ColorSpace << /X [/Separation /X /DeviceGray \
                      << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >> >>",
                    form,
                ),
            ),
        ],
    );
    let doc = open(&bytes);
    let records = operators(&doc, OpTarget::Stream(id(30))).unwrap();
    let names: Vec<&[u8]> = records.iter().map(|r| r.name.as_slice()).collect();
    assert_eq!(names, [&b"BI"[..], b"g"]);
    assert_eq!(
        bytes_at(&doc, records[0].span),
        b"BI /W 3 /H 1 /CS /X /BPC 8 ID EI  EI"
    );
    assert_eq!(records[0].span.from.stream, StreamRef::Object(id(30)));
}

/// Оборванный поток — ошибка, а не неполный список.
#[test]
fn broken_stream_is_refused() {
    let bytes = file("/Contents 20 0 R", &[(20, stream(b"", b"0 g (open"))]);
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    assert!(operators(&doc, OpTarget::Page(&page)).is_err());
}

fn form_file() -> Vec<u8> {
    file(
        "/Contents 20 0 R /Resources << /XObject << /F 30 0 R >> >>",
        &[
            (20, stream(b"", b"/F Do")),
            (
                30,
                stream(
                    b"/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Filter /FlateDecode \
                      /Resources << /ColorSpace << /CS0 /DeviceGray >> >>",
                    &zlib(b"/CS0 cs 0.5 sc 0 0 5 5 re f"),
                ),
            ),
        ],
    )
}

fn form_edit() -> Rewrite {
    let at = |offset| Pos {
        stream: StreamRef::Object(id(30)),
        offset,
    };
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        Span {
            from: at(8),
            to: at(14),
        },
        b"0.25 sc".to_vec(),
    );
    rewrite
}

/// Два пути к одному ответу: `apply` и `prepare` + `commit` в своём `edit_pages` дают
/// одинаковые байты выхода.
#[test]
fn prepare_commit_equals_apply() {
    let options = EditOptions {
        modified: Some(b"D:20261202000000Z".to_vec()),
    };
    let mut one = open(&form_file());
    form_edit().apply(&mut one, &options).unwrap();
    let mut two = open(&form_file());
    let prepared = form_edit().prepare(&two).unwrap();
    assert!(!prepared.is_empty());
    two.edit_pages(|edit| prepared.commit(edit, &options, &[], &[]))
        .unwrap();
    let a = one.save(&SaveOptions::default()).unwrap().bytes;
    let b = two.save(&SaveOptions::default()).unwrap().bytes;
    assert_eq!(a, b);
    assert_eq!(data(&two, 30), b"/CS0 cs 0.25 sc 0 0 5 5 re f");
}

/// Запись потока в транзакции меняет данные **текущего** значения: правка словаря
/// формы (прямые `/Resources`) раньше в той же транзакции сохраняется (повторное
/// ревью С2).
#[test]
fn commit_keeps_dictionary_edited_in_transaction() {
    let mut doc = open(&form_file());
    let prepared = form_edit().prepare(&doc).unwrap();
    doc.edit_pages(|edit| {
        edit.batch().edit(id(30), |put| {
            let ifpdf_model::Put::Stream { dict, .. } = put else {
                panic!("не поток")
            };
            let Some(Object::Dict(mut resources)) = dict.get(b"Resources").cloned() else {
                panic!("нет ресурсов")
            };
            let Some(Object::Dict(mut spaces)) = resources.get(b"ColorSpace").cloned() else {
                panic!("нет /ColorSpace")
            };
            spaces.insert(Name::new("CS0"), Object::Name(Name::new("DeviceCMYK")));
            resources.insert(Name::new("ColorSpace"), Object::Dict(spaces));
            dict.insert(Name::new("Resources"), Object::Dict(resources));
            Ok(())
        })?;
        prepared.commit(edit, &EditOptions::default(), &[], &[])
    })
    .unwrap();
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let again = open(&saved.bytes);
    assert_eq!(data(&again, 30), b"/CS0 cs 0.25 sc 0 0 5 5 re f");
    let parsed = again.get(id(30)).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("не поток")
    };
    let Some(Object::Dict(resources)) = stream.dict.get(b"Resources") else {
        panic!("нет ресурсов")
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("нет /ColorSpace")
    };
    assert_eq!(
        spaces.get(b"CS0"),
        Some(&Object::Name(Name::new("DeviceCMYK")))
    );
}

/// Пустая правка с чужими страницами: `commit` ставит `/LastModified` им (один
/// `touch_contents` на всё).
#[test]
fn commit_touches_extra_pages() {
    let bytes = file(
        "/Contents 20 0 R /PieceInfo << /App << /LastModified (D:20000101000000Z) \
         /Private 1 >> >> /LastModified (D:20000101000000Z)",
        &[(20, stream(b"", b"0 g"))],
    );
    let mut doc = open(&bytes);
    let prepared = Rewrite::new().prepare(&doc).unwrap();
    assert!(prepared.is_empty());
    let options = EditOptions {
        modified: Some(b"D:20261202000000Z".to_vec()),
    };
    doc.edit_pages(|edit| prepared.commit(edit, &options, &[1], &[]))
        .unwrap();
    let Body::Object(Object::Dict(page)) = &doc.get(id(10)).unwrap().unwrap().body else {
        panic!("не словарь")
    };
    assert_eq!(
        page.get(b"LastModified"),
        Some(&Object::Str(b"D:20261202000000Z".to_vec()))
    );
}
