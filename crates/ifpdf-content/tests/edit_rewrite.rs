//! Правка потоков по span (бриф S1-26, Р14, Р15, A4 «Правка по span», «/PieceInfo»).
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{build, stream};
use ifpdf_content::edit::{Rewrite, Scope};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_cos::testing::{ascii85, lzw_encode, zlib};
use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, ErrorKind, Limits, ObjId, Object, SaveOptions,
};

/// Страницы 10, 11, … под корнем 2 (MediaBox `[0 0 100 100]`); `pages[i]` — ключи
/// словаря страницы; `objects` — прочие тела.
fn file(pages: &[&str], objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 10 + i))
        .collect();
    all.insert(
        2,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} /MediaBox [0 0 100 100] >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes(),
    );
    for (i, page) in pages.iter().enumerate() {
        all.insert(
            10 + i as u32,
            format!("<< /Type /Page /Parent 2 0 R {page} >>").into_bytes(),
        );
    }
    for (number, body) in objects {
        all.insert(*number, body.clone());
    }
    build(&all, b"")
}

fn plain(data: &str) -> Vec<u8> {
    stream(b"", data.as_bytes())
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// Распакованные данные потока.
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

fn text(doc: &Document, number: u32) -> String {
    String::from_utf8(data(doc, number)).unwrap()
}

fn dict(doc: &Document, number: u32) -> Dict {
    match &doc.get(id(number)).unwrap().unwrap().body {
        Body::Stream(stream) => stream.dict.clone(),
        Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{other:?}"),
    }
}

/// Части `/Contents` страницы.
fn parts(doc: &Document, page: usize) -> Vec<u32> {
    doc.page(page)
        .unwrap()
        .unwrap()
        .contents()
        .unwrap()
        .value
        .iter()
        .map(|part| part.id().unwrap().num)
        .collect()
}

fn part(index: u32, number: u32, offset: u64) -> Pos {
    Pos {
        stream: StreamRef::Contents {
            part: index,
            id: id(number),
        },
        offset,
    }
}

fn object(number: u32, offset: u64) -> Pos {
    Pos {
        stream: StreamRef::Object(id(number)),
        offset,
    }
}

fn span(from: Pos, to: Pos) -> Span {
    Span { from, to }
}

/// Смещение подстроки `what` в данных `source`.
fn at(source: &str, what: &str) -> u64 {
    source.find(what).unwrap() as u64
}

fn apply(doc: &mut Document, rewrite: Rewrite) -> ifpdf_content::edit::Rewritten {
    rewrite.apply(doc, &EditOptions::default()).unwrap()
}

/// Набор правок случая.
type Build<'a> = dyn Fn(&mut Rewrite) + 'a;

/// Ошибка вызова без правки документа.
fn refused(bytes: &[u8], build: impl Fn(&mut Rewrite)) -> ErrorKind {
    let mut doc = open(bytes);
    let mut rewrite = Rewrite::new();
    build(&mut rewrite);
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    assert!(changed(&doc).is_empty(), "документ правлен: {error:?}");
    error.kind
}

const SOURCE: &str = "1 0 0 rg 0 0 10 10 re f 0 g 20 20 5 5 re f";

/// Замена, удаление, вставка; правки не по порядку; вне span — те же байты.
#[test]
fn replace_delete_insert_in_one_stream() {
    let bytes = file(&["/Contents 100 0 R"], &[(100, plain(SOURCE))]);
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    // Поданы не по порядку: вставка в конец, затем `f` → `n`, затем цвет.
    let end = SOURCE.len() as u64;
    rewrite.insert(Scope::Object, part(0, 100, end), b" 1 w".to_vec());
    let f = at(SOURCE, "f 0 g");
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, f), part(0, 100, f + 1)),
        b"n".to_vec(),
    );
    rewrite.replace(
        Scope::Page(1),
        span(part(0, 100, 0), part(0, 100, 8)),
        b"0 0 0 1 k".to_vec(),
    );
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    // Один поток с областями Object и Page — ошибка вызова.
    assert_eq!(error.kind, ErrorKind::Argument);
    let mut rewrite = Rewrite::new();
    rewrite.insert(Scope::Object, part(0, 100, end), b" 1 w".to_vec());
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, f), part(0, 100, f + 1)),
        b"n".to_vec(),
    );
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 0), part(0, 100, 8)),
        b"0 0 0 1 k".to_vec(),
    );
    let done = apply(&mut doc, rewrite);
    assert_eq!(
        text(&doc, 100),
        "0 0 0 1 k 0 0 10 10 re n 0 g 20 20 5 5 re f 1 w"
    );
    assert_eq!(done.streams, [(id(100), id(100))]);
    assert!(done.refiltered.is_empty());
    assert_eq!(changed(&doc), BTreeSet::from([100]));
    // Без фильтра — пишется без фильтра.
    assert!(!dict(&doc, 100).contains_key(b"Filter"));
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let again = open(&saved.bytes);
    assert_eq!(
        text(&again, 100),
        "0 0 0 1 k 0 0 10 10 re n 0 g 20 20 5 5 re f 1 w"
    );
    assert!(!dict(&again, 100).contains_key(b"Filter"));
}

/// Склейка (Р14): `/GS1 gs` сразу после `0 g`, замена `1 w` — пробел ставится.
#[test]
fn glued_tokens_get_a_space() {
    let source = "0 g/GS1 gs 0 0 1 1 re f";
    let bytes = file(&["/Contents 100 0 R"], &[(100, plain(source))]);
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    let from = at(source, "/GS1");
    let to = from + "/GS1 gs".len() as u64;
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, from), part(0, 100, to)),
        b"1 w".to_vec(),
    );
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 100), "0 g 1 w 0 0 1 1 re f");
}

/// Две части; span через границу частей (операнды в части 1, оператор в части 2).
#[test]
fn two_parts_and_a_span_across_them() {
    let bytes = file(
        &["/Contents [100 0 R 101 0 R]"],
        &[(100, plain("0 g 1 0 0")), (101, plain("rg 0 0 1 1 re f"))],
    );
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 4), part(1, 101, 2)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Page(1),
        span(part(0, 100, 0), part(0, 100, 3)),
        b"0.5 g".to_vec(),
    );
    // Одна часть с областями Object и Page — ошибка; та же правка областью Object.
    assert_eq!(
        rewrite
            .apply(&mut doc, &EditOptions::default())
            .unwrap_err()
            .kind,
        ErrorKind::Argument
    );
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 4), part(1, 101, 2)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 0), part(0, 100, 3)),
        b"0.5 g".to_vec(),
    );
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 100), "0.5 g 0 1 0 rg");
    assert_eq!(text(&doc, 101), " 0 0 1 1 re f");
    assert_eq!(parts(&doc, 1), [100, 101]);
}

/// Правка формы областью Object — видят все её пользователи; область страницы — только
/// форма одной страницы; общая форма — `Unsupported`; недостижимая — `edit.argument`.
#[test]
fn forms_and_scopes() {
    let form = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
        b"1 0 0 rg 0 0 5 5 re f",
    );
    let bytes = file(
        &[
            "/Contents 100 0 R /Resources << /XObject << /X 50 0 R /Y 51 0 R >> >>",
            "/Contents 101 0 R /Resources << /XObject << /X 50 0 R >> >>",
            "/Contents 102 0 R",
        ],
        &[
            (100, plain("/X Do /Y Do")),
            (101, plain("/X Do")),
            (102, plain("0 g")),
            (50, form.clone()),
            (51, form),
        ],
    );
    let edit = |number: u32| span(object(number, 0), object(number, 8));
    // Object: форма 50 общая у страниц 1 и 2 — правится одна на всех.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(Scope::Object, edit(50), b"0 1 0 rg".to_vec());
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 50), "0 1 0 rg 0 0 5 5 re f");
    assert_eq!(changed(&doc), BTreeSet::from([50]));
    // Page(1): форма 51 только у страницы 1 — на месте.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(Scope::Page(1), edit(51), b"0 1 0 rg".to_vec());
    apply(&mut doc, rewrite);
    assert_eq!(changed(&doc), BTreeSet::from([51]));
    // Page(1) на общей форме — Unsupported; Page(3) на форме чужой страницы — argument.
    let shared = refused(&bytes, |r| {
        r.replace(Scope::Page(1), edit(50), b"0 g".to_vec())
    });
    assert_eq!(shared, ErrorKind::Unsupported);
    let foreign = refused(&bytes, |r| {
        r.replace(Scope::Page(3), edit(51), b"0 g".to_vec())
    });
    assert_eq!(foreign, ErrorKind::Argument);
}

/// Общий поток двух страниц: `Scope::Page` копирует, вторая страница прежняя;
/// перекрывающиеся правки `Page(1)` и `Page(2)` — две копии; `Pos.part` — по `/Contents`
/// своей страницы.
#[test]
fn shared_stream_is_copied_per_page() {
    let bytes = file(
        &[
            "/Contents [100 0 R 101 0 R]",
            "/Contents [101 0 R]",
            "/Contents [102 0 R 102 0 R]",
        ],
        &[
            (100, plain("q")),
            (101, plain("1 0 0 rg 0 0 1 1 re f")),
            (102, plain("0 g")),
        ],
    );
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Page(1),
        span(part(1, 101, 0), part(1, 101, 8)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Page(2),
        span(part(0, 101, 2), part(0, 101, 8)),
        b"0 1 rg".to_vec(),
    );
    let done = apply(&mut doc, rewrite);
    assert_eq!(
        text(&doc, 101),
        "1 0 0 rg 0 0 1 1 re f",
        "исходный поток прежний"
    );
    let first = parts(&doc, 1);
    let second = parts(&doc, 2);
    assert_eq!(first[0], 100);
    assert!(first[1] != 101 && second[0] != 101 && first[1] != second[0]);
    assert_eq!(text(&doc, first[1]), "0 1 0 rg 0 0 1 1 re f");
    assert_eq!(text(&doc, second[0]), "1 0 1 rg 0 0 1 1 re f");
    assert_eq!(done.streams.len(), 2);
    assert!(
        done.streams
            .iter()
            .all(|(old, new)| old.num == 101 && *new != *old)
    );
    // Не та часть у страницы — argument; часть дважды у страницы: Page — Unsupported,
    // Object правит объект (оба вхождения).
    let wrong = refused(&bytes, |r| {
        r.replace(
            Scope::Page(2),
            span(part(1, 101, 0), part(1, 101, 1)),
            b"0".to_vec(),
        )
    });
    assert_eq!(wrong, ErrorKind::Argument);
    let twice = refused(&bytes, |r| {
        r.replace(
            Scope::Page(3),
            span(part(0, 102, 0), part(0, 102, 1)),
            b"1".to_vec(),
        )
    });
    assert_eq!(twice, ErrorKind::Unsupported);
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(1, 102, 0), part(1, 102, 1)),
        b"1".to_vec(),
    );
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 102), "1 g");
    assert_eq!(parts(&doc, 3), [102, 102]);
    // Span через границу, где часть стоит у другой страницы, — Unsupported.
    let across = refused(&bytes, |r| {
        r.replace(
            Scope::Page(1),
            span(part(0, 100, 0), part(1, 101, 8)),
            b"0 1 0 rg".to_vec(),
        )
    });
    assert_eq!(across, ErrorKind::Unsupported);
}

/// Ошибки вызова: перекрытие, место за концом, посреди лексемы, посреди данных
/// `BI … EI`, оборванная строка замены — документ прежний.
#[test]
fn argument_errors_leave_the_document() {
    let source = "0 g (abc) Tj BI /W 1 /H 1 /CS /G /BPC 8 ID x EI 1 w";
    let bytes = file(&["/Contents 100 0 R"], &[(100, plain(source))]);
    let s = |from: u64, to: u64| span(part(0, 100, from), part(0, 100, to));
    let cases: Vec<(&str, Box<Build<'_>>)> = vec![
        (
            "перекрытие",
            Box::new(|r: &mut Rewrite| {
                r.replace(Scope::Object, s(0, 3), b"1 g".to_vec());
                r.replace(Scope::Object, s(2, 4), b"g".to_vec());
            }),
        ),
        (
            "beyond the end",
            Box::new(|r: &mut Rewrite| r.insert(Scope::Object, part(0, 100, 999), b"q".to_vec())),
        ),
        (
            // Смещение u64::MAX — не «до конца данных» (ревью диффа посадки 2, п. 7).
            "конец u64::MAX",
            Box::new(|r: &mut Rewrite| r.replace(Scope::Object, s(4, u64::MAX), b"1 g".to_vec())),
        ),
        (
            "начало и конец u64::MAX",
            Box::new(|r: &mut Rewrite| {
                r.insert(Scope::Object, part(0, 100, u64::MAX), b"q".to_vec())
            }),
        ),
        (
            "посреди лексемы",
            Box::new(move |r: &mut Rewrite| {
                let inside = at(source, "abc") + 1;
                r.insert(Scope::Object, part(0, 100, inside), b"q".to_vec());
            }),
        ),
        (
            "посреди BI … EI",
            Box::new(move |r: &mut Rewrite| {
                let inside = at(source, "/CS");
                r.insert(Scope::Object, part(0, 100, inside), b"q".to_vec());
            }),
        ),
        (
            "оборванная строка",
            Box::new(|r: &mut Rewrite| r.replace(Scope::Object, s(0, 3), b"(abc".to_vec())),
        ),
    ];
    for (label, build) in cases {
        assert_eq!(refused(&bytes, build), ErrorKind::Argument, "{label}");
    }
    // Весь `BI … EI` — можно.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    let from = at(source, "BI");
    let to = at(source, " 1 w");
    rewrite.delete(Scope::Object, s(from, to));
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 100), "0 g (abc) Tj  1 w");
    // Правка без изменения данных — документ не тронут.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(Scope::Object, s(0, 3), b"0 g".to_vec());
    assert!(apply(&mut doc, rewrite).streams.is_empty());
    assert!(changed(&doc).is_empty());
}

/// Фильтры (Р14 «Запись потока»): Flate — `Plain`; LZW, `[/ASCII85Decode
/// /FlateDecode]`, Flate с предиктором — Flate и `refiltered`; `/DL` — новая длина.
#[test]
fn filters_and_dl() {
    let content = b"1 0 0 rg 0 0 1 1 re f";
    let mut predicted = vec![0u8];
    predicted.extend_from_slice(content);
    let encoded: Vec<(&str, Vec<u8>, bool)> = vec![
        ("/Filter /FlateDecode /DL 21", zlib(content), false),
        (
            "/Filter /LZWDecode",
            lzw_encode(content, true, 0).bytes,
            true,
        ),
        (
            "/Filter [/ASCII85Decode /FlateDecode]",
            ascii85(&zlib(content)),
            true,
        ),
        (
            "/Filter /FlateDecode /DecodeParms << /Predictor 10 /Columns 21 >>",
            zlib(&predicted),
            true,
        ),
    ];
    for (filter, data, refilter) in encoded {
        let bytes = file(
            &["/Contents 100 0 R"],
            &[(100, stream(filter.as_bytes(), &data))],
        );
        let mut doc = open(&bytes);
        assert_eq!(
            text(&doc, 100),
            String::from_utf8_lossy(content),
            "{filter}"
        );
        let mut rewrite = Rewrite::new();
        rewrite.replace(
            Scope::Object,
            span(part(0, 100, 0), part(0, 100, 8)),
            b"0 0 0 1 k".to_vec(),
        );
        let done = apply(&mut doc, rewrite);
        assert_eq!(done.refiltered.len(), usize::from(refilter), "{filter}");
        let saved = doc.save(&SaveOptions::default()).unwrap();
        let again = open(&saved.bytes);
        assert_eq!(text(&again, 100), "0 0 0 1 k 0 0 1 1 re f", "{filter}");
        let written = dict(&again, 100);
        assert_eq!(
            written.get(b"Filter"),
            Some(&Object::Name(ifpdf_model::Name::new("FlateDecode"))),
            "{filter}"
        );
        assert!(!written.contains_key(b"DecodeParms"), "{filter}");
        if filter.contains("/DL") {
            assert_eq!(written.get(b"DL"), Some(&Object::Int(22)));
        }
    }
}

/// `/PieceInfo` (Р15): правка части `/Contents` — `/LastModified` страницы = дате тикета;
/// `Scope::Object` на общем потоке двух страниц — обе; форма — её `/LastModified`.
#[test]
fn piece_info_after_rewrite() {
    let piece = "/PieceInfo << /App << /LastModified (D:20200101000000Z) >> >>";
    let form = stream(
        format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] {piece} \
             /LastModified (D:20200101000000Z)"
        )
        .as_bytes(),
        b"0 g",
    );
    let page_keys = format!("/Contents 100 0 R {piece} /Resources << /XObject << /X 50 0 R >> >>");
    let bytes = file(
        &[&page_keys, &page_keys, "/Contents 101 0 R"],
        &[
            (100, plain("1 0 0 rg /X Do")),
            (101, plain("0 g")),
            (50, form),
        ],
    );
    let options = EditOptions {
        modified: Some(b"D:20251130120000Z".to_vec()),
    };
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 0), part(0, 100, 8)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Object,
        span(object(50, 0), object(50, 1)),
        b"1".to_vec(),
    );
    let done = rewrite.apply(&mut doc, &options).unwrap();
    let stamp = Some(Object::Str(b"D:20251130120000Z".to_vec()));
    assert_eq!(dict(&doc, 10).get(b"LastModified").cloned(), stamp);
    assert_eq!(dict(&doc, 11).get(b"LastModified").cloned(), stamp);
    assert_eq!(dict(&doc, 50).get(b"LastModified").cloned(), stamp);
    assert!(!dict(&doc, 12).contains_key(b"LastModified"));
    let codes: Vec<&str> = done.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.piece_info"; 3]);
    assert_eq!(text(&doc, 50), "1 g");
}

/// Пространство `/CS0` встроенного изображения в форме со своими `/Resources`, где его
/// нет, — у вызывающих, от ближнего к странице, по первому пути индекса (решение
/// 2026-11-28; ревью диффа посадки 2, п. 3): лексемы потока — те же, что у
/// интерпретатора, и правка за изображением проходит. Поиск `EI` (или ресурсы страницы
/// раньше ближнего вызывающего) кончил бы данные иначе — оборванная строка, отказ.
#[test]
fn inline_space_of_a_form_from_callers() {
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    let direct = "BI /W 3 /H 1 /CS /CS0 /BPC 8 ID a EI (bcd EI 0 g";
    let nested = "BI /W 3 /H 1 /CS /CS0 /BPC 8 ID EI( EI 0 g";
    let own = Some(&b"<< /ProcSet [/PDF] >>"[..]);
    let bytes = file(
        &[&format!(
            "/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /A 20 0 R /D 22 0 R >> >> \
             /Contents 30 0 R"
        )],
        &[
            (
                20,
                common::form(
                    b"/B Do",
                    Some(
                        format!("<< /ColorSpace << /CS0 {gray} >> /XObject << /B 21 0 R >> >>")
                            .as_bytes(),
                    ),
                    b"",
                ),
            ),
            (21, common::form(nested.as_bytes(), own, b"")),
            (22, common::form(direct.as_bytes(), own, b"")),
            (30, plain("/A Do /D Do")),
        ],
    );
    for (number, source) in [(21, nested), (22, direct)] {
        let mut doc = open(&bytes);
        let mut rewrite = Rewrite::new();
        let from = at(source, "0 g");
        rewrite.replace(
            Scope::Object,
            span(object(number, from), object(number, from + 3)),
            b"1 g".to_vec(),
        );
        apply(&mut doc, rewrite);
        assert_eq!(text(&doc, number), source.replace("0 g", "1 g"));
    }
}

/// Пределы разбора правки — документа, с которыми он открыт (ревью диффа посадки 2,
/// п. 13), и новые данные всех потоков вызова — не больше его `file_bytes` (ревью
/// безопасности посадки 2, п. 1): два потока по 904 байта при пределе 1 500 — `Limit`
/// до транзакции, при подготовке новых данных (не памятью правок `Store` после того, как
/// все новые данные уже собраны); каждый по отдельности и оба при пределах по умолчанию —
/// правка проходит.
#[test]
fn limits_of_the_document() {
    let data = "0 g ".repeat(225);
    let flate = |text: &str| {
        let packed = zlib(text.as_bytes());
        stream(b"/Filter /FlateDecode", &packed)
    };
    let bytes = file(
        &["/Contents 30 0 R", "/Contents 31 0 R"],
        &[(30, flate(&data)), (31, flate(&data))],
    );
    let small = Limits {
        file_bytes: 1_500,
        ..Limits::default()
    };
    assert!(bytes.len() < small.file_bytes, "{}", bytes.len());
    let edits = |rewrite: &mut Rewrite, streams: &[u32]| {
        for number in streams {
            rewrite.insert(Scope::Object, part(0, *number, 0), b"q Q".to_vec());
        }
    };
    let run = |limits: &Limits, streams: &[u32]| {
        let mut doc = Document::open(Bytes::from(bytes.clone()), limits).unwrap();
        let mut rewrite = Rewrite::new();
        edits(&mut rewrite, streams);
        let result = rewrite.apply(&mut doc, &EditOptions::default());
        if result.is_err() {
            assert!(changed(&doc).is_empty());
        }
        result
            .map(|done| done.streams.len())
            .map_err(|e| (e.kind, e.message.contains("new data of the call")))
    };
    assert_eq!(run(&small, &[30, 31]), Err((ErrorKind::Limit, true)));
    assert_eq!(run(&small, &[30]), Ok(1));
    assert_eq!(run(&small, &[31]), Ok(1));
    assert_eq!(run(&Limits::default(), &[30, 31]), Ok(2));
}
