//! A7 брифа S1-9: бомбы. Тяжёлые — `#[ignore]`, release, по одному под
//! `/usr/bin/time -l`: `cargo test --release -p ifpdf-info --test bombs -- --ignored
//! --exact <имя>`. Пик RSS и время — в `result.md`.
//!
//! Распределитель этого бинарника считает байты только в потоке, где включён счёт
//! (`allocated_peak`), — прочие тесты бинарника ему не мешают.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::time::Instant;

use ifpdf_content::{Interpreter, Options};
use ifpdf_info::{Limits, Report, info};
use ifpdf_model::{Bytes, Document};

// ---------- счёт выделенных байтов ----------

struct Counting;

thread_local! {
    /// Сальдо и наибольшее сальдо выделенных байтов потока, пока идёт счёт (`Some`).
    static LIVE: Cell<Option<(i64, i64)>> = const { Cell::new(None) };
}

fn live(delta: i64) {
    let _ = LIVE.try_with(|cell| {
        if let Some((now, peak)) = cell.get() {
            let now = now + delta;
            cell.set(Some((now, peak.max(now))));
        }
    });
}

// SAFETY: каждый вызов передаётся системному распределителю как есть; счёт — в
// `Cell` потока без деструктора (доступ не выделяет памяти).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: тот же `layout`, что у вызывающего.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            live(layout.size() as i64);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: тот же `layout`, что у вызывающего.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            live(layout.size() as i64);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` выделен этим же распределителем с этим `layout`.
        unsafe { System.dealloc(pointer, layout) };
        live(-(layout.size() as i64));
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: `pointer` и `layout` — от этого распределителя; новый размер не 0.
        let moved = unsafe { System.realloc(pointer, layout, size) };
        if !moved.is_null() {
            live(size as i64 - layout.size() as i64);
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Наибольший прирост выделенных потоком байтов за время `f`.
fn allocated_peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    LIVE.with(|cell| cell.set(Some((0, 0))));
    let value = f();
    let (_, peak) = LIVE.with(|cell| cell.replace(None)).unwrap_or_default();
    (value, peak as usize)
}

thread_local! {
    /// Пик выделенного за последний вызов `info` в [`timed_with`] этого потока, байт.
    static INFO_PEAK: Cell<usize> = const { Cell::new(0) };
}

/// Файл из тел: каталог 1, классическая таблица.
fn build(objects: &BTreeMap<u32, Vec<u8>>, trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let size = objects.keys().max().map_or(1, |max| max + 1);
    let mut offsets = BTreeMap::new();
    for (number, body) in objects {
        offsets.insert(*number, out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for number in 1..size {
        match offsets.get(&number) {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size} /Root 1 0 R {trailer}>>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// `count` страниц (объекты с 1000) с общим содержимым 4 и ресурсами у `/Pages`.
fn shared_pages(count: u32, resources: &str, content: Vec<u8>) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", 1000 + index))
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count {count} /Resources {resources}>>")
            .into_bytes(),
    );
    objects.insert(4, content);
    for index in 0..count {
        objects.insert(
            1000 + index,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>".to_vec(),
        );
    }
    objects
}

/// Пределы разбора файла: 100 000 страниц — больше 100 000 записей xref по умолчанию.
/// `Document::open` зовёт вызывающий, а не `info` (Р11).
fn file_limits() -> ifpdf_model::Limits {
    ifpdf_model::Limits {
        entries: 400_000,
        ..ifpdf_model::Limits::default()
    }
}

fn timed(label: &str, bytes: &[u8]) -> (Report, f64) {
    timed_with(label, bytes, &file_limits())
}

/// FNV-1a 64 от `Debug` данных: по свёртке сверяются два прогона бомбы (A9 брифа S1-31).
fn digest(report: &Report) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in format!("{:?}", report.data).bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Как [`timed`], с пределами разбора `limits`; время открытия тоже печатается.
fn timed_with(label: &str, bytes: &[u8], limits: &ifpdf_model::Limits) -> (Report, f64) {
    let started = Instant::now();
    let doc = Document::open(Bytes::from(bytes.to_vec()), limits).expect("файл открывается");
    let opened = started.elapsed().as_secs_f64();
    let started = Instant::now();
    let (report, peak) = allocated_peak(|| info(&doc, &Limits::default()));
    let report = report.expect("info");
    let seconds = started.elapsed().as_secs_f64();
    INFO_PEAK.with(|cell| cell.set(peak));
    eprintln!(
        "{label}: открытие {opened:.2} с, info {seconds:.2} с, выделено на пике {:.1} МиБ, data {:016x}",
        peak as f64 / MIB as f64,
        digest(&report)
    );
    common::schema::check(&report.data);
    (report, seconds)
}

fn numbers(report: &Report) -> Vec<(Vec<[u32; 2]>, Option<String>)> {
    report
        .data
        .pages
        .iter()
        .map(|page| {
            (
                page.numbers.clone(),
                page.error.as_ref().map(|error| error.code.clone()),
            )
        })
        .collect()
}

/// 100 000 одинаковых страниц со своими `/Resources`: одна запись. До S1-31 ресурсы у
/// `/Pages` здесь не годились: прогон списывал каждой странице весь узел `/Pages` с
/// `/Kids` на 100 000 ссылок. Теперь унаследованный прямой `/Resources` стоит своего
/// поддерева (бриф S1-31, Р1), это держит [`hundred_thousand_pages_inherited_resources`];
/// тест остаётся как есть.
#[test]
#[ignore]
fn hundred_thousand_equal_pages() {
    let mut objects = shared_pages(100_000, "<<>>", stream("", b"0 0 10 10 re f"));
    for index in 0..100_000 {
        objects.insert(
            1000 + index,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <<>>>>"
                .to_vec(),
        );
    }
    let (report, _) = timed("100 000 страниц", &build(&objects, ""));
    assert_eq!(numbers(&report), [(vec![[1, 100_000]], None)]);
}

/// Элементы страниц 1 и `last`: перепись, затем `inks`. Сравниваются с числом по
/// расчёту брифа S1-31 (Р7), а не выводятся из замера.
fn page_items(bytes: &[u8], limits: &ifpdf_model::Limits, last: usize) -> [u64; 4] {
    let doc = Document::open(Bytes::from(bytes.to_vec()), limits).expect("файл");
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("слои")
        .value;
    let mut items = [0; 4];
    for (index, number) in [1, last].into_iter().enumerate() {
        let page = doc.page(number).expect("страница").expect("страница");
        let (_, census) = interpreter.census_measured(&page, &mut ifpdf_content::NoSink);
        let (_, inks) = interpreter.inks_measured(&page);
        items[index] = census.items as u64;
        items[2 + index] = inks.items as u64;
    }
    items
}

/// Элементов страницы с `/Resources <<>>` у `/Pages` (бриф S1-31, Р7): словарь страницы
/// `<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>` — 4 пары и 4
/// элемента, 8; словарь потока `<</Length …>>` — 1; поддерево `<<>>` — 1 (не меньше 1).
/// Узел `/Pages` с `/Kids` прогон не списывает (было 100 013).
const INHERITED_ITEMS: u64 = 8 + 1 + 1;

/// 100 000 равных страниц с ресурсами у `/Pages`: 100 000 × 10 = 10⁶ элементов ≤
/// потолка 16 × 4 000 000 — все страницы одной записью. Итог — секунды `info`.
fn inherited_resources(label: &str, limits: &ifpdf_model::Limits) -> f64 {
    let objects = shared_pages(100_000, "<<>>", stream("", b"0 0 10 10 re f"));
    let bytes = build(&objects, "");
    assert_eq!(
        page_items(&bytes, limits, 100_000),
        [INHERITED_ITEMS; 4],
        "перепись и inks страниц 1 и 100 000"
    );
    let (report, seconds) = timed_with(label, &bytes, limits);
    assert_eq!(numbers(&report), [(vec![[1, 100_000]], None)]);
    seconds
}

#[test]
#[ignore]
fn hundred_thousand_pages_inherited_resources() {
    inherited_resources("100 000 страниц, ресурсы у /Pages", &file_limits());
}

/// То же без кеша объектов (`cache_items: 0`): работа прогона та же. Узел `/Pages`
/// с унаследованным прямым `/Resources` закреплён при открытии, `Page::read` его не
/// разбирает заново (бриф S1-32, Р3; до S1-32 — 681,6 с, почти всё `doc.page`). Порог
/// 30 с — грубый сторож бомбы, как у [`shared_separations`]; ожидается время рядом с
/// вариантом с кешем.
#[test]
#[ignore]
fn hundred_thousand_pages_inherited_resources_uncached() {
    let limits = ifpdf_model::Limits {
        cache_items: 0,
        ..file_limits()
    };
    let seconds = inherited_resources("100 000 страниц, ресурсы у /Pages, без кеша", &limits);
    assert!(seconds <= 30.0, "{seconds}");
}

/// Элементов страницы с общими 10 000 Separation (бриф S1-31, Р7): страница 8, словарь
/// потока 1, поддерево `<< /ColorSpace 3 0 R >>` 1 и объект 3 целиком, 140 000. В объекте
/// 3 на каждое из 10 000 пространств: пара, 4 элемента массива, 5 пар функции, `/Domain`
/// 2, `/C0` 1 и `/C1` 1 — 14. Было 240 014: узел `/Pages` с `/Kids` на 100 000 ссылок.
const SEPARATION_ITEMS: u64 = 8 + 1 + 1 + 10_000 * (1 + 4 + 5 + 2 + 1 + 1);

/// `method/revision/shared_seps.py`: 100 000 страниц, общие ресурсы из 10 000
/// Separation, `cs` на каждой; предел — элементы (16 × P). Сумма перед страницей k —
/// (k − 1) × 140 010: 457 × 140 010 = 63 984 570 ≤ 64 000 000 < 458 × 140 010 =
/// 64 124 580, поэтому `info.limit` — с 459-й.
#[test]
#[ignore]
fn shared_separations() {
    let spaces: String = (0..10_000)
        .map(|index| {
            format!("/CS{index} [/Separation /S{index} /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>]\n")
        })
        .collect();
    let mut objects = shared_pages(
        100_000,
        "<< /ColorSpace 3 0 R >>",
        stream("", b"/CS0 cs 1 sc 0 0 10 10 re f\n"),
    );
    objects.insert(3, format!("<< {spaces}>>").into_bytes());
    let bytes = build(&objects, "");
    assert_eq!(
        page_items(&bytes, &file_limits(), 100_000),
        [SEPARATION_ITEMS; 4],
        "перепись и inks страниц 1 и 100 000"
    );
    let (report, seconds) = timed("общие 10 000 Separation", &bytes);
    let found = numbers(&report);
    eprintln!("страницы: {found:?}");
    assert_eq!(
        found,
        [
            (vec![[1, 458]], None),
            (vec![[459, 100_000]], Some("info.limit".to_string()))
        ]
    );
    let limit = report
        .notes
        .iter()
        .filter(|note| note.code == "info.limit")
        .collect::<Vec<_>>();
    assert_eq!(limit.len(), 1);
    assert!(limit[0].text.contains("object items"), "{}", limit[0].text);
    assert!(seconds <= 30.0, "{seconds}");
}

/// Элементов прямой страницы в `/Kids` со своим `/Resources <<>>` (бриф S1-31, Р7):
/// поддерево словаря страницы — 5 пар и 4 элемента `/MediaBox`, 9 (`<<>>` внутри пуст);
/// словарь потока — 1. Узел с 10 000 словарей страниц прогон не списывает (было 100 004).
const DIRECT_ITEMS: u64 = 9 + 1;

/// 10 000 прямых словарей страниц в `/Kids` узла 2 (табл. 29 требует ссылки, модель
/// принимает с `pdf.page_tree`): все страницы одной записью.
#[test]
#[ignore]
fn ten_thousand_direct_pages() {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    let kids: String = (0..10_000)
        .map(|_| {
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <<>>>> "
        })
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count 10000>>").into_bytes(),
    );
    objects.insert(4, stream("", b"0 0 10 10 re f"));
    let bytes = build(&objects, "");
    assert_eq!(
        page_items(&bytes, &file_limits(), 10_000),
        [DIRECT_ITEMS; 4],
        "перепись и inks страниц 1 и 10 000"
    );
    let (report, _) = timed("10 000 прямых страниц в /Kids", &bytes);
    assert_eq!(numbers(&report), [(vec![[1, 10_000]], None)]);
}

/// Повторное ревью, п. 2: DeviceN на 100 000 имён, `/D cs`, затем `/F Do` × 10⁶ — подпись
/// по адресу `Arc`, а не по байтам имён: `census` не дольше 2 × `inks`.
#[test]
#[ignore]
fn devicen_names_repeated_form() {
    let names: String = (0..100_000).map(|index| format!("/S{index:07} ")).collect();
    let mut content = b"/D cs ".to_vec();
    content.extend_from_slice("/F Do ".repeat(1_000_000).as_bytes());
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <</ColorSpace <</D 7 0 R>> /XObject <</F 5 0 R>>>>>>".to_vec(),
    );
    objects.insert(4, stream("", &content));
    objects.insert(
        5,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
            b"0 0 1 1 re f",
        ),
    );
    objects.insert(
        7,
        format!("[/DeviceN [{names}] /DeviceCMYK 8 0 R]").into_bytes(),
    );
    objects.insert(
        8,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>".to_vec(),
    );
    let bytes = build(&objects, "");
    let doc =
        Document::open(Bytes::from(bytes.clone()), &ifpdf_model::Limits::default()).expect("файл");
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("слои")
        .value;
    let page = doc.page(1).expect("страница").expect("страница");
    let started = Instant::now();
    let inks = interpreter.inks(&page).expect("inks");
    let inks_seconds = started.elapsed().as_secs_f64();
    eprintln!(
        "inks: {inks_seconds:.2} с, плашек {}",
        inks.inks.spots.len()
    );
    let (report, seconds) = timed("DeviceN 100 000 имён, Do × 10⁶", &bytes);
    assert_eq!(report.data.inks.len(), 100_000);
    assert!(report.data.pages[0].error.is_none());
    assert!(
        seconds <= 2.0 * inks_seconds,
        "{seconds} > 2 × {inks_seconds}"
    );
}

/// `method/revision/numbers_bomb.py`: форма из 10⁷ чисел, 72 разных ключа повтора на
/// странице, 16 таких страниц; предел — байты лексера (1 × P): с 13-й страницы.
#[test]
#[ignore]
fn numbers_form_sixteen_pages() {
    let mut form = "1 ".repeat(10_000_000).into_bytes();
    form.extend_from_slice(b"0 0 1 1 re f\n");
    let mut calls = Vec::new();
    for tr in 0..8 {
        for fill in ["0 g", "0 0 0 rg", "0 0 0 0 k"] {
            for stroke in ["0 G", "0 0 0 RG", "0 0 0 0 K"] {
                calls.push(format!("q {tr} Tr {fill} {stroke} /F Do Q"));
            }
        }
    }
    let mut objects = shared_pages(
        16,
        "<</XObject <</F 5 0 R>>>>",
        stream("", calls.join("\n").as_bytes()),
    );
    objects.insert(
        5,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
            &form,
        ),
    );
    let (report, seconds) = timed("10⁷ чисел × 72 × 16", &build(&objects, ""));
    eprintln!("время {seconds:.1} с; страницы {:?}", numbers(&report));
    assert_eq!(
        numbers(&report),
        [
            (vec![[1, 12]], None),
            (vec![[13, 16]], Some("info.limit".to_string()))
        ]
    );
    let limit = report
        .notes
        .iter()
        .find(|note| note.code == "info.limit")
        .expect("заметка");
    assert!(limit.text.contains("lexer bytes"), "{}", limit.text);
}

#[test]
#[ignore]
fn ten_thousand_fonts() {
    let mut objects = BTreeMap::new();
    let fonts: String = (0..10_000)
        .map(|index| format!("/F{index} {} 0 R ", 10_000 + index))
        .collect();
    let mut content = b"BT ".to_vec();
    for index in 0..10_000 {
        content.extend_from_slice(format!("/F{index} 1 Tf (a) Tj ").as_bytes());
        objects.insert(
            10_000 + index,
            b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>".to_vec(),
        );
    }
    content.extend_from_slice(b"ET");
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <</Font <<{fonts}>>>>>>").into_bytes(),
    );
    objects.insert(4, stream("", &content));
    let (report, _) = timed("10 000 шрифтов", &build(&objects, ""));
    match &report.data.pages[0].error {
        None => assert_eq!(report.data.fonts.len(), 10_000),
        Some(error) => assert_eq!(error.code, "pdf.limit"),
    }
}

#[test]
#[ignore]
fn info_hundred_thousand_keys() {
    let keys: String = (0..100_000)
        .map(|index| format!("/K{index} (v) "))
        .collect();
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>".to_vec(),
    );
    objects.insert(4, stream("", b""));
    objects.insert(5, format!("<<{keys}>>").into_bytes());
    let bytes = build(&objects, "/Info 5 0 R");
    match Document::open(Bytes::from(bytes.clone()), &ifpdf_model::Limits::default()) {
        Ok(_) => {
            let (report, _) = timed("/Info на 100 000 ключей", &bytes);
            assert_eq!(report.data.document_info.len(), 100_000);
        }
        Err(error) => assert_eq!(error.code(), "pdf.limit"),
    }
}

/// Глубина форм сверх предела интерпретатора (1 024) — запись страницы `pdf.limit`.
#[test]
fn forms_deeper_than_limit() {
    let depth = 1100;
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <</XObject <</N 100 0 R>>>>>>".to_vec(),
    );
    objects.insert(4, stream("", b"/N Do"));
    for level in 0..depth {
        let number = 100 + level;
        let body: &[u8] = if level + 1 == depth {
            b"0 0 1 1 re f"
        } else {
            b"/N Do"
        };
        objects.insert(
            number,
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <</XObject <</N {} 0 R>>>>",
                    number + 1
                ),
                body,
            ),
        );
    }
    let doc = Document::open(
        Bytes::from(build(&objects, "")),
        &ifpdf_model::Limits::default(),
    )
    .expect("файл");
    let report = info(&doc, &Limits::default()).expect("info");
    let error = report.data.pages[0]
        .error
        .as_ref()
        .expect("ошибка страницы");
    assert_eq!(error.code, "pdf.limit");
}

// ---- S1-42, В: XMP и профили output intent ----

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const MIB: usize = 1 << 20;

/// Файл: одна страница, `/Metadata` — поток 5 (`dict`, `data`), output intents — объекты
/// `intents` (номера с 100) и прочие `objects`.
fn pdfx_file(
    metadata: Option<(&str, &[u8])>,
    intents: &[Vec<u8>],
    objects: BTreeMap<u32, Vec<u8>>,
) -> Vec<u8> {
    let mut all = objects;
    let refs: String = (0..intents.len())
        .map(|index| format!("{} 0 R ", 100 + index))
        .collect();
    let meta = if metadata.is_some() {
        " /Metadata 5 0 R"
    } else {
        ""
    };
    all.insert(
        1,
        format!("<</Type /Catalog /Pages 2 0 R{meta} /OutputIntents [{refs}]>>").into_bytes(),
    );
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    all.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>".to_vec(),
    );
    all.insert(4, stream("", b"0 g 0 0 10 10 re f"));
    if let Some((dict, data)) = metadata {
        all.insert(5, stream(dict, data));
    }
    for (index, body) in intents.iter().enumerate() {
        all.insert(100 + index as u32, body.clone());
    }
    build(&all, "")
}

/// Пакет XMP: `before` — внутри `x:xmpmeta` до `rdf:RDF`; у `rdf:Description` — атрибуты
/// `attrs`, `GTS_PDFXVersion` и дочерние `body`.
fn xmp_packet(before: &str, attrs: &str, body: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">{before}<rdf:RDF xmlns:rdf="{RDF_NS}"><rdf:Description rdf:about="" xmlns:pdfxid="http://www.npes.org/pdfx/ns/id/"{attrs}><pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>{body}</rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

/// Бомба XMP: поток Flate (или без фильтра) с пакетом `text`; `(read, коды заметок XMP)`.
fn xmp_bomb(label: &str, text: &[u8], flate: bool, seconds: f64) -> (Report, Vec<String>) {
    let (dict, data) = if flate {
        (
            "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
            ifpdf_cos::testing::zlib(text),
        )
    } else {
        ("/Type /Metadata /Subtype /XML", text.to_vec())
    };
    eprintln!(
        "{label}: пакет {} байт, поток {} байт",
        text.len(),
        data.len()
    );
    let (report, spent) = timed(label, &pdfx_file(Some((dict, &data)), &[], BTreeMap::new()));
    assert!(spent < seconds, "{label}: {spent:.2} с ≥ {seconds} с");
    let codes = report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("XMP"))
        .map(|note| note.code.to_string())
        .collect();
    (report, codes)
}

/// Предпроверка или предел узлов: `info.limit`, пакет не прочитан.
fn limited(label: &str, text: &[u8], flate: bool) {
    let (report, codes) = xmp_bomb(label, text, flate, 1.0);
    assert!(!report.data.metadata.read, "{label}");
    assert_eq!(codes, ["info.limit"], "{label}");
}

#[test]
#[ignore]
fn xmp_over_budget() {
    let packet = xmp_packet("", "", "<t>FILL</t>");
    let text = packet.replace("FILL", &"x".repeat(16 * MIB + 1 - (packet.len() - 4)));
    assert_eq!(text.len(), 16 * MIB + 1);
    let (report, codes) = xmp_bomb("xmp_over_budget", text.as_bytes(), true, 1.0);
    assert!(!report.data.metadata.read);
    assert_eq!(codes, ["pdf.limit"], "код ядра бюджета");
}

#[test]
#[ignore]
fn xmp_million_attributes() {
    let attrs: String = (0..1_000_000).map(|i| format!(" a{i}=\"\"")).collect();
    limited(
        "xmp_million_attributes",
        xmp_packet("", &attrs, "").as_bytes(),
        false,
    );
}

#[test]
#[ignore]
fn xmp_million_attributes_behind_comment() {
    let attrs: String = (0..1_000_000).map(|i| format!(" a{i}=\"\"")).collect();
    let text = xmp_packet(r#"<!-- > <a " -->"#, &attrs, "");
    limited(
        "xmp_million_attributes_behind_comment",
        text.as_bytes(),
        false,
    );
}

#[test]
#[ignore]
fn xmp_long_namespace_uri() {
    let attrs = format!(r#" xmlns:p="{}""#, "u".repeat(8 * MIB));
    let element: String = (0..256).map(|i| format!(" p:a{i}=\"\"")).collect();
    let body = format!("<e{element}/>").repeat(3000);
    limited(
        "xmp_long_namespace_uri",
        xmp_packet("", &attrs, &body).as_bytes(),
        true,
    );
}

/// Предпроверка `info.limit` с текстом заметки `part`.
fn limited_by(label: &str, text: &[u8], flate: bool, part: &str) {
    let (report, codes) = xmp_bomb(label, text, flate, 1.0);
    assert!(!report.data.metadata.read, "{label}");
    assert_eq!(codes, ["info.limit"], "{label}");
    assert!(
        report.notes.iter().any(|note| note.text.contains(part)),
        "{label}: {:?}",
        report.notes
    );
}

/// Сканер тега без опоры на `XMP_EQ`: 65 000 атрибутов (`=` в пределе) за комментарием
/// `<!-- > <a " -->`; без пропуска комментария до `-->` — квадратичная проверка повторов.
#[test]
#[ignore]
fn xmp_attributes_behind_comment_within_eq() {
    let attrs: String = (0..65_000).map(|i| format!(" a{i}=\"\"")).collect();
    let text = xmp_packet(r#"<!-- > <a " -->"#, &attrs, "");
    limited_by(
        "xmp_attributes_behind_comment_within_eq",
        text.as_bytes(),
        false,
        "в начальном теге",
    );
}

/// `XMP_NS_LEN` без опоры на `XMP_EQ`: URI 8 МиБ и 250 × 256 префиксных атрибутов.
#[test]
#[ignore]
fn xmp_long_namespace_uri_within_eq() {
    let attrs = format!(r#" xmlns:p="{}""#, "u".repeat(8 * MIB));
    let element: String = (0..256).map(|i| format!(" p:a{i}=\"\"")).collect();
    let body = format!("<e{element}/>").repeat(250);
    limited_by(
        "xmp_long_namespace_uri_within_eq",
        xmp_packet("", &attrs, &body).as_bytes(),
        true,
        "объявление",
    );
}

#[test]
#[ignore]
fn xmp_namespace_inheritance() {
    let attrs: String = (0..5000).map(|i| format!(r#" xmlns:p{i}="u""#)).collect();
    let body = r#"<e xmlns:z="u"/>"#.repeat(900_000);
    let text = xmp_packet("", &attrs, &body);
    assert!(text.len() < 16 * MIB);
    limited("xmp_namespace_inheritance", text.as_bytes(), true);
}

#[test]
#[ignore]
fn xmp_equals_in_text() {
    let body = format!("<t>{}</t>", "=".repeat(16 * MIB - 1024));
    let text = xmp_packet("", "", &body);
    assert!(text.len() <= 16 * MIB);
    limited("xmp_equals_in_text", text.as_bytes(), true);
}

#[test]
#[ignore]
fn xmp_two_million_elements() {
    let text = xmp_packet("", "", &"<a/>".repeat(2_000_000));
    limited("xmp_two_million_elements", text.as_bytes(), true);
}

#[test]
#[ignore]
fn xmp_nodes_limit() {
    let text = xmp_packet("", "", &"<a/>x".repeat(600_000));
    limited("xmp_nodes_limit", text.as_bytes(), true);
}

/// На пределах предпроверки: 250 вложенных элементов со своим объявлением (URI — у
/// `XMP_NS_LEN`), внутри — 255 элементов по 256 префиксных атрибутов и `<b></b>`, пока
/// `<` не у предела.
#[test]
#[ignore]
fn xmp_at_limits() {
    let (mut open, mut close) = (String::new(), String::new());
    for level in 0..250 {
        let digits = level.to_string().len();
        let uri = "u".repeat(1024 - 10 - digits);
        open.push_str(&format!(r#"<q{level}:n xmlns:q{level}="{uri}">"#));
        close.insert_str(0, &format!("</q{level}:n>"));
    }
    let attrs: String = (0..256).map(|i| format!(" q249:a{i}=\"\"")).collect();
    let elements = format!("<q249:e{attrs}/>").repeat(255);
    let body = format!("{open}{elements}{}{close}", "<b></b>".repeat(520_000));
    let text = xmp_packet("", "", &body);
    let count = |byte: u8| text.bytes().filter(|&b| b == byte).count();
    eprintln!(
        "xmp_at_limits: < {}, = {}, xmlns {}",
        count(b'<'),
        count(b'='),
        text.matches("xmlns").count()
    );
    let (report, codes) = xmp_bomb("xmp_at_limits", text.as_bytes(), true, 2.0);
    assert_eq!(codes, Vec::<String>::new());
    assert!(report.data.metadata.read);
    assert_eq!(
        report.data.metadata.gts_pdfx_version.as_deref(),
        Some("PDF/X-4")
    );
}

/// Поиск префикса в `roxmltree` — проход по пространствам в области видимости на каждый
/// элемент (ревью диффа S1-42, М2): 250 объявлений на `rdf:Description` и 1 048 512
/// элементов с префиксом, который ищется последним; `<` и `xmlns` — у пределов.
#[test]
#[ignore]
fn xmp_prefix_lookup_at_limits() {
    let attrs: String = (0..250).map(|i| format!(r#" xmlns:p{i:03}="u""#)).collect();
    let text = xmp_packet("", &attrs, &"<p249:e/>".repeat((1 << 20) - 64));
    eprintln!(
        "xmp_prefix_lookup_at_limits: < {}, xmlns {}",
        text.bytes().filter(|&b| b == b'<').count(),
        text.matches("xmlns").count()
    );
    let (report, codes) = xmp_bomb("xmp_prefix_lookup_at_limits", text.as_bytes(), true, 2.0);
    assert_eq!(codes, Vec::<String>::new());
    assert!(report.data.metadata.read);
    assert_eq!(
        report.data.metadata.gts_pdfx_version.as_deref(),
        Some("PDF/X-4")
    );
}

#[test]
#[ignore]
fn xmp_deep_nesting() {
    let body = format!("{}{}", "<a>".repeat(500_000), "</a>".repeat(500_000));
    let (report, codes) = xmp_bomb(
        "xmp_deep_nesting",
        xmp_packet("", "", &body).as_bytes(),
        true,
        1.0,
    );
    assert_eq!(codes, Vec::<String>::new());
    assert!(report.data.metadata.read);
}

#[test]
#[ignore]
fn xmp_billion_laughs() {
    let mut dtd = String::from(r#"<!ENTITY l0 "lol">"#);
    for level in 1..10 {
        let refs = format!("&l{};", level - 1).repeat(10);
        dtd.push_str(&format!(r#"<!ENTITY l{level} "{refs}">"#));
    }
    let text = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE x:xmpmeta [{dtd}]>{}",
        xmp_packet("", "", "<t>&l9;</t>")
    );
    let (report, codes) = xmp_bomb("xmp_billion_laughs", text.as_bytes(), false, 1.0);
    assert!(!report.data.metadata.read);
    assert_eq!(codes, ["info.value"]);
}

/// Поток zlib из `1 + 258 · matches` нулей: литерал 0 и повторы длины 258 на расстоянии 1
/// фиксированными кодами Хаффмана (RFC 1951, §3.2.6), adler32 (RFC 1950).
fn zlib_zeros(matches: usize) -> (Vec<u8>, u64) {
    struct Bits {
        out: Vec<u8>,
        acc: u64,
        count: u32,
    }
    impl Bits {
        fn put(&mut self, value: u64, width: u32) {
            self.acc |= value << self.count;
            self.count += width;
            while self.count >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.count -= 8;
            }
        }
        /// Код Хаффмана — старшим битом вперёд.
        fn code(&mut self, code: u64, width: u32) {
            let mut reversed = 0;
            for bit in 0..width {
                reversed |= ((code >> bit) & 1) << (width - 1 - bit);
            }
            self.put(reversed, width);
        }
    }
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        count: 0,
    };
    bits.put(1, 1);
    bits.put(1, 2);
    bits.code(0x30, 8);
    for _ in 0..matches {
        bits.code(0xC5, 8);
        bits.code(0, 5);
    }
    bits.code(0, 7);
    if bits.count > 0 {
        bits.put(0, 8 - bits.count);
    }
    let total = 1 + 258 * matches as u64;
    let adler = ((total % 65_521) << 16) | 1;
    bits.out.extend_from_slice(&(adler as u32).to_be_bytes());
    (bits.out, total)
}

/// Output intent с профилем-объектом `profile`.
fn oi(profile: u32) -> Vec<u8> {
    format!(
        "<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Custom) /DestOutputProfile {profile} 0 R>>"
    )
    .into_bytes()
}

/// Бомба профилей: `count` intent, у каждого свой объект с 1000 с потоком `/N 4` и `data`.
fn profiles_bomb(label: &str, count: usize, filter: &str, data: &[u8], seconds: f64) -> Report {
    let intents: Vec<Vec<u8>> = (0..count).map(|index| oi(1000 + index as u32)).collect();
    let objects = (0..count)
        .map(|index| (1000 + index as u32, stream(&format!("/N 4{filter}"), data)))
        .collect();
    let bytes = pdfx_file(None, &intents, objects);
    eprintln!("{label}: файл {} байт", bytes.len());
    let (report, spent) = timed(label, &bytes);
    assert!(spent < seconds, "{label}: {spent:.2} с ≥ {seconds} с");
    report
}

fn intent_codes(report: &Report) -> Vec<String> {
    report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("output intent"))
        .map(|note| note.code.to_string())
        .collect()
}

#[test]
#[ignore]
fn profile_gibibyte_of_zeros() {
    let (data, total) = zlib_zeros(4_161_790);
    assert!(total >= (1 << 30) - 258);
    let report = profiles_bomb(
        "profile_gibibyte_of_zeros",
        1,
        " /Filter /FlateDecode",
        &data,
        2.0,
    );
    assert_eq!(report.data.output_intents[0].profile, None);
    assert_eq!(intent_codes(&report), ["pdf.limit"]);
}

#[test]
#[ignore]
fn sixteen_whole_profiles() {
    let mut profile =
        common::Icc::v4().bytes(&[(b"desc", common::mluc_tag(&[(b"en", b"US", "Bomb v4")]))]);
    profile.resize(64 * MIB, 0);
    profile[0..4].copy_from_slice(&(64 * MIB as u32).to_be_bytes());
    let data = ifpdf_cos::testing::zlib(&profile);
    let report = profiles_bomb(
        "sixteen_whole_profiles",
        16,
        " /Filter /FlateDecode",
        &data,
        10.0,
    );
    for intent in &report.data.output_intents {
        let found = intent.profile.as_ref().expect("профиль");
        assert_eq!(found.bytes, 64 * MIB as u64);
        assert_eq!(found.version.as_deref(), Some("4.4.0"));
        assert_eq!(found.description.as_deref(), Some("Bomb v4"));
    }
    assert_eq!(intent_codes(&report), Vec::<String>::new());
}

/// Профиль 64 МиБ, у которого строка описания — весь профиль: v2 `desc` из байтов 0xFF и
/// v4 `mluc` из непарных суррогатов 0xD800 (каждый — U+FFFD, 3 байта UTF-8). Описание
/// собирается не длиннее `TEXT + 1` знаков (ревью диффа S1-42, Ж1): пик выделенного за
/// `info` — один профиль и постоянная C = 16 МиБ (A7 брифа S1-16), а не строка втрое
/// длиннее профиля.
#[test]
#[ignore]
fn profile_description_whole_profile() {
    let size = 64 * MIB;
    // Тег описания — с байта 144 до конца; длина записи таблицы тегов — байты 140–143.
    let whole = |mut profile: Vec<u8>, tag: usize| {
        profile[0..4].copy_from_slice(&(size as u32).to_be_bytes());
        profile[140..144].copy_from_slice(&((size - tag) as u32).to_be_bytes());
        ifpdf_cos::testing::zlib(&profile)
    };
    let v2 = {
        let mut profile = common::Icc::v2().bytes(&[(b"desc", b"desc\0\0\0\0\0\0\0\0".to_vec())]);
        let tag = profile.len() - 12;
        profile.resize(size, 0xFF);
        profile[tag + 8..tag + 12].copy_from_slice(&((size - tag - 12) as u32).to_be_bytes());
        whole(profile, tag)
    };
    let v4 = {
        let mut record = b"mluc\0\0\0\0".to_vec();
        record.extend_from_slice(&1u32.to_be_bytes());
        record.extend_from_slice(&12u32.to_be_bytes());
        record.extend_from_slice(b"enUS");
        record.extend_from_slice(&[0; 8]);
        let mut profile = common::Icc::v4().bytes(&[(b"desc", record)]);
        let tag = profile.len() - 28;
        let units = (size - profile.len()) / 2;
        profile.reserve_exact(size - profile.len());
        profile.extend(std::iter::repeat_n([0xD8, 0x00], units).flatten());
        profile[tag + 20..tag + 24].copy_from_slice(&(2 * units as u32).to_be_bytes());
        profile[tag + 24..tag + 28].copy_from_slice(&28u32.to_be_bytes());
        whole(profile, tag)
    };
    let label = "profile_description_whole_profile";
    let objects = BTreeMap::from([
        (1000, stream("/N 3 /Filter /FlateDecode", &v2)),
        (1001, stream("/N 4 /Filter /FlateDecode", &v4)),
    ]);
    let bytes = pdfx_file(None, &[oi(1000), oi(1001)], objects);
    eprintln!("{label}: файл {} байт", bytes.len());
    let (report, spent) = timed(label, &bytes);
    assert!(spent < 2.0, "{label}: {spent:.2} с ≥ 2 с");
    let cut = "\u{FFFD}".repeat(1024);
    for intent in &report.data.output_intents {
        let found = intent.profile.as_ref().expect("профиль");
        assert_eq!(found.bytes, size as u64);
        assert_eq!(found.description.as_deref(), Some(cut.as_str()));
    }
    assert_eq!(intent_codes(&report), ["info.value", "info.value"]);
    let peak = INFO_PEAK.with(Cell::get);
    assert!(
        peak <= size + 16 * MIB,
        "{label}: выделено на пике {peak} байт > профиль + 16 МиБ"
    );
}

#[test]
#[ignore]
fn hundred_profile_bombs() {
    let data = ifpdf_cos::testing::zlib(&vec![0; 64 * MIB + 1]);
    let report = profiles_bomb(
        "hundred_profile_bombs",
        100,
        " /Filter /FlateDecode",
        &data,
        10.0,
    );
    let codes = intent_codes(&report);
    assert_eq!(codes.len(), 17, "{codes:?}");
    assert!(codes[..16].iter().all(|code| code == "pdf.limit"));
    assert_eq!(codes[16], "info.limit");
    assert!(
        report
            .data
            .output_intents
            .iter()
            .all(|intent| intent.profile.is_none())
    );
}

#[test]
#[ignore]
fn profile_tag_count_max() {
    let mut profile = common::Icc::v4().bytes(&[]);
    profile[128..132].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(profile.len(), 132);
    let report = profiles_bomb("profile_tag_count_max", 1, "", &profile, 1.0);
    let found = report.data.output_intents[0]
        .profile
        .as_ref()
        .expect("профиль");
    assert_eq!(found.description, None);
    assert_eq!(intent_codes(&report), ["info.value"]);
}

#[test]
#[ignore]
fn mluc_record_count_max() {
    let mut tag = common::mluc_tag(&[(b"en", b"US", "first")]);
    tag[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    let profile = common::Icc::v4().bytes(&[(b"desc", tag)]);
    let report = profiles_bomb("mluc_record_count_max", 1, "", &profile, 1.0);
    let found = report.data.output_intents[0]
        .profile
        .as_ref()
        .expect("профиль");
    assert_eq!(found.description.as_deref(), Some("first"));
}

/// Бомба подписей определений (ревью безопасности S1-43, посадка 1): функция Separation
/// ссылается на цепочку из 20 массивов, в каждом 1 000 ссылок на следующий; лист —
/// строка 64 КБ. Подпись ссылки — 32 байта: запись линейна по объектам, а не 1000^глубины.
#[test]
#[ignore]
fn definition_signature_dag() {
    let mut objects = shared_pages(
        1,
        "<< /ColorSpace << /CS0 [/Separation /S /DeviceGray 5 0 R] >> >>",
        stream("", b"/CS0 cs 1 sc 0 0 10 10 re f\n"),
    );
    objects.insert(
        5,
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 /Extra 10 0 R >>".to_vec(),
    );
    for k in 10..30u32 {
        objects.insert(
            k,
            format!("[{}]", format!("{} 0 R ", k + 1).repeat(1000)).into_bytes(),
        );
    }
    objects.insert(30, format!("({})", "a".repeat(64 << 10)).into_bytes());
    let bytes = build(&objects, "");
    let (report, seconds) = timed("DAG подписей определения", &bytes);
    let ink = report
        .data
        .inks
        .iter()
        .find(|ink| ink.name == "S")
        .expect("краска S");
    assert_eq!(ink.definitions.len(), 1);
    assert!(seconds <= 5.0, "{seconds}");
}

/// Ревью диффа S1-43 посадки 1, С2 (тяжёлая, release): 15·10⁶ раз `/DeviceRGB cs` на
/// странице, Flate (до правки — 5,44 ГБ пика: каждое пространство держалось в `set`).
#[test]
#[ignore]
fn device_cs_15m() {
    let content = "/DeviceRGB cs\n".repeat(15_000_000);
    let data = ifpdf_cos::testing::zlib(content.as_bytes());
    let objects = shared_pages(1, "<<>>", stream("/Filter /FlateDecode", &data));
    let bytes = build(&objects, "");
    let (report, _) = timed("15·10⁶ /DeviceRGB cs", &bytes);
    assert!(report.data.pages[0].error.is_none());
}
