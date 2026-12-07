//! Враждебный вход при `open` (ревью диффа S1-10): время и память не растут
//! произведением размеров частей файла (принцип 7).
use std::time::{Duration, Instant};

use super::*;

/// Потоков на один косвенный `/Length` и пробельных в его теле. В `--release` замер
/// ревью — 20 000 потоков × 1 МиБ; здесь меньше, чтобы обычный `cargo test` не ждал.
const STREAMS: u32 = 4_000;
const PAD: usize = 256 * 1024;

/// `STREAMS` потоков с `/Length 3 0 R`; тело 3 — целое и `PAD` пробелов, прямое или
/// членом `/ObjStm` 4.
fn shared_length(packed: bool) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let catalog = file.obj(1, 0, CATALOG);
    let pages = file.obj(2, 0, b"<< /Type /Pages /Count 0 /Kids [] >>");
    let mut rows = vec![
        (0, Row::Free(65535)),
        (1, Row::At(catalog, 0)),
        (2, Row::At(pages, 0)),
    ];
    let length = [&b"3"[..], &vec![b' '; PAD]].concat();
    if packed {
        let container = file.obj(4, 0, &object_stream(&[(3, &length)]));
        rows.push((3, Row::Packed(4, 0)));
        rows.push((4, Row::At(container, 0)));
    } else {
        let body = file.obj(3, 0, &length);
        rows.push((3, Row::At(body, 0)));
    }
    for number in 5..5 + STREAMS {
        let at = file.obj(number, 0, b"<< /Length 3 0 R >>\nstream\nabc\nendstream");
        rows.push((number, Row::At(at, 0)));
    }
    let xref = 5 + STREAMS;
    let at = file.stream(
        xref,
        &rows,
        &format!("/Size {} /Root 1 0 R", xref + 1),
        true,
    );
    file.startxref(at);
    file.0
}

#[test]
fn indirect_length_shared_by_many_streams_is_parsed_once() {
    for packed in [false, true] {
        let pdf = shared_length(packed);
        let started = Instant::now();
        let file = open(&pdf).unwrap();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(1),
            "сжатая цель {packed}: {elapsed:?}"
        );
        assert!(file.warnings().is_empty(), "{:?}", file.warnings());
        for number in [5, 4 + STREAMS] {
            let Body::Stream(stream) = &get(&file, number, 0).body else {
                panic!("{number} не поток");
            };
            assert_eq!(&stream.data[..], b"abc");
        }
    }
}

/// `count` таблиц: таблица k+1 лежит внутри строки `/Pad (…)` трейлера таблицы k, на
/// неё ведёт `/Prev`. Возвращает файл и начала таблиц, от самой новой.
fn nested(count: usize) -> (Vec<u8>, Vec<usize>) {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let mut starts = Vec::new();
    for k in 0..count {
        starts.push(file.0.len());
        file.0.extend_from_slice(b"xref\n0 5\n");
        for (_, row) in &rows {
            let line = match *row {
                Row::At(offset, generation) => format!("{offset:010} {generation:05} n \n"),
                _ => String::from("0000000000 65535 f \n"),
            };
            file.0.extend_from_slice(line.as_bytes());
        }
        let prev = if k + 1 < count {
            "/Prev 9999999999 "
        } else {
            ""
        };
        file.0
            .extend_from_slice(format!("trailer\n<< /Size 5 /Root 1 0 R {prev}/Pad (").as_bytes());
    }
    for _ in 0..count {
        file.0.extend_from_slice(b") >>\n");
    }
    for start in starts.iter().skip(1) {
        file.patch(*start);
    }
    file.startxref(starts[0]);
    (file.0, starts)
}

#[test]
fn nested_sections_are_refused_at_the_first_nested_one() {
    // Секций больше предела `Limits::sections`: прежде разбор читал 256 вложенных секций
    // и упирался в предел; теперь отказ — на первой вложенной.
    let (pdf, starts) = nested(300);
    let error = refused(
        &pdf,
        ErrorKind::Malformed,
        "bodies and xref sections overlap",
    );
    assert_eq!(error.offset, Some(starts[1]));

    // Обратный порядок: самая новая таблица внутри трейлера более старой — отказ на
    // старой, когда её трейлер накрывает уже прочитанную.
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let older = file.0.len();
    let table = file.table(&rows, "/Size 5 /Root 1 0 R /Pad (");
    assert_eq!(table, older);
    file.0.truncate(file.0.len() - b" >>\n".len());
    let newer = file.0.len();
    file.0.extend_from_slice(
        format!("xref\n0 0\ntrailer\n<< /Size 5 /Root 1 0 R /Prev {older} >>\n) >>\n").as_bytes(),
    );
    file.startxref(newer);
    let error = refused(
        &file.0,
        ErrorKind::Malformed,
        "bodies and xref sections overlap",
    );
    assert_eq!(error.offset, Some(older));
}

/// Мусор и `count` заголовков `N 0 obj` между телами и таблицей.
fn orphans(count: u32) -> Vec<u8> {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    file.0.extend_from_slice(b"junk\n");
    for k in 0..count {
        file.0
            .extend_from_slice(format!("{} 0 obj\n", 100 + k).as_bytes());
    }
    let xref = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(xref);
    file.0
}

#[test]
fn bodies_outside_sections_are_limited_and_reported_once_per_gap() {
    let limits = Limits {
        entries: 1_000,
        ..Limits::default()
    };
    let open_with = |pdf: Vec<u8>| File::open(Bytes::from(pdf), &limits);
    for count in [1, 1_000] {
        let file = open_with(orphans(count)).unwrap();
        assert_eq!(codes(file.warnings()), ["pdf.gap"]);
        let text = &file.warnings()[0].text;
        assert!(text.contains(&format!("in them: {count},")), "{text}");
        assert_eq!(file.index().orphans.len(), count as usize);
    }
    let Err(error) = open_with(orphans(1_001)) else {
        panic!("принят файл сверх предела тел вне секций");
    };
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error
            .message
            .contains("too many bodies outside xref sections")
    );
}

#[test]
fn structural_warnings_carry_object_and_offset() {
    let case = synthetic()
        .into_iter()
        .find(|case| case.name == "xs_flate_truncated")
        .unwrap();
    let file = open(&case.bytes).unwrap();
    let revision = &file.index().revisions[0];
    let SectionKind::Stream(id) = revision.kind else {
        panic!("{:?}", revision.kind);
    };
    let warning = file
        .warnings()
        .iter()
        .find(|warning| warning.code == "pdf.flate_truncated")
        .unwrap();
    assert_eq!(warning.object, Some(id));
    // Смещение — начало данных потока xref: сразу за `stream` и EOL.
    let data = warning.offset.unwrap();
    assert!(data > revision.offset);
    let before = &case.bytes[..data];
    assert!(before.ends_with(b"stream\n") || before.ends_with(b"stream\r\n"));
}

#[test]
fn extreme_limits_do_not_overflow() {
    let limits = Limits {
        entries: usize::MAX,
        ..Limits::default()
    };
    let pdf = stream_document("1.7", &[CATALOG.to_vec(), PAGES.to_vec()]);
    assert!(File::open(Bytes::from(pdf), &limits).is_ok());
}

/// Значение `[[0 0 …×500 000] ×20]` (вход ревью S1-10, находка 4): каждый массив в
/// пределе `items`, но всё значение — 10 000 000 элементов. `get` — `Limit` с объектом и
/// смещением, кеш его не держит (S1-11, п. 12).
#[test]
fn a_value_of_many_large_arrays_is_a_limit() {
    let mut value = b"[".to_vec();
    for _ in 0..20 {
        value.push(b'[');
        value.extend(b"0 ".repeat(500_000));
        value.extend(b"] ");
    }
    value.push(b']');
    let pdf = flat(
        "1.7",
        &[
            (1, 0, CATALOG),
            (2, 0, PAGES),
            (3, 0, &page("4 0 R", "")),
            (4, 0, &paint(RED)),
            (5, 0, &value),
        ],
    );
    let file = open(&pdf).unwrap();
    let error = file.get(ObjId::new(5, 0)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error.message.contains("too many elements in a PDF value"),
        "{error}"
    );
    assert_eq!(error.object, Some(ObjId::new(5, 0)));
    let Some(Entry::Direct { span, .. }) = file.index().entries.get(&5) else {
        panic!("объект 5 не прямой");
    };
    assert!(error.offset.is_some_and(|at| span.contains(&at)), "{error}");
    assert_eq!(file.cached_items(), 1);
}

/// Трейлер с вложенными массивами на 2 000 000 элементов — `Limit` при `open`.
#[test]
fn a_trailer_beyond_value_items_is_a_limit() {
    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    let mut junk = String::from("/Junk [");
    for _ in 0..4 {
        junk.push('[');
        junk.push_str(&"0 ".repeat(500_000));
        junk.push_str("] ");
    }
    junk.push(']');
    let xref = file.table(&rows, &format!("/Size 5 /Root 1 0 R {junk}"));
    file.startxref(xref);
    let error = refused(
        &file.0,
        ErrorKind::Limit,
        "too many elements in a PDF value",
    );
    assert!(error.offset.is_some(), "{error}");
}

/// Счётчик открытия общий: два трейлера по 60 элементов в пределе 100 по отдельности
/// проходят, вместе — `Limit`.
#[test]
fn value_items_at_open_are_shared_by_all_trailers() {
    let limits = Limits {
        value_items: 100,
        ..Limits::default()
    };
    let junk = format!("/Junk [{}]", "0 ".repeat(55));
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, &format!("/Size 5 /Root 1 0 R {junk}"));
    let single = {
        let mut single = Builder(file.0.clone());
        single.startxref(first);
        single.0
    };
    File::open(Bytes::from(single), &limits).unwrap();
    let second = file.table(&rows, &format!("/Size 5 /Root 1 0 R /Prev {first} {junk}"));
    file.startxref(second);
    let error = File::open(Bytes::from(file.0), &limits).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error.message.contains("too many elements in a PDF value"),
        "{error}"
    );
}
