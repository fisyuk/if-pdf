//! A6: пределы и бомбы (решения 10–12; ревью безопасности S1-12; ревью диффа и его
//! перепроверка). Тесты `#[ignore]`:
//! `cargo test --release -p ifpdf-content --test bombs -- --ignored`. Проверка — по
//! `spent` и `Limit`; пик RSS меряется на бинарнике теста под `/usr/bin/time -l`.
//!
//! Сверка оценки памяти с выделенным на деле (решение координатора по перепроверке):
//! счётный распределитель этого бинарника меряет пик выделенного за прогон страницы, и
//! каждый прогон проверяет `пик ≤ K × (Spent::memory + Spent::decoded + размер файла)
//! + C`. Бомба, которая держит память мимо оценки, падает сама. Тесты идут по одному
//! (`serial`): счётчик общий на процесс.
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use common::*;
use ifpdf_content::{Interpreter, NoSink, Options, Outcome, Spent};
use ifpdf_model::{Bytes, Category, Document, Error, ErrorKind, Limits, Page as DocPage};

/// Распределитель, который считает выделенное сейчас и наибольшее.
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(bytes: usize) {
    let now = CURRENT.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

fn shrink(bytes: usize) {
    CURRENT.fetch_sub(bytes, Ordering::Relaxed);
}

// SAFETY: все вызовы передаются `System` без изменений; счётчики только считают.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: контракт `GlobalAlloc::alloc` передаётся `System` как есть.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: как у `alloc`.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: блок выделен этим же распределителем с тем же `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: как у `dealloc` и `alloc`.
        let moved = unsafe { System.realloc(pointer, layout, size) };
        if !moved.is_null() {
            if size >= layout.size() {
                grow(size - layout.size());
            } else {
                shrink(layout.size() - size);
            }
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

static SERIAL: Mutex<()> = Mutex::new(());

/// Тесты этого бинарника — по одному: счётчик распределителя общий.
fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Множитель и запас сверки памяти: выбраны по замеру бомб и корпуса (`result.md`, A6).
const K: usize = 3;
const C: usize = 16 * 1024 * 1024;

/// Прогон страницы (`run` без приёмника или `inks`) со сверкой памяти.
fn measured(
    page: &DocPage<'_>,
    interpreter: &Interpreter<'_>,
    file: usize,
    inks: bool,
) -> Result<Outcome, Error> {
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent) = if inks {
        interpreter.inks_measured(page)
    } else {
        interpreter.run_measured(page, &mut NoSink)
    };
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    check_memory(peak, &spent, file);
    result
}

/// Пик выделенного не больше `K × (оценка памяти + распаковка + файл) + C`.
fn check_memory(peak: usize, spent: &Spent, file: usize) {
    let basis = spent.memory + spent.decoded + file;
    let budget = K * basis + C;
    eprintln!(
        "память: пик {peak}, оценка {}, распаковка {}, файл {file}, пик / основа {:.2}",
        spent.memory,
        spent.decoded,
        peak as f64 / basis.max(1) as f64
    );
    assert!(
        peak <= budget,
        "пик выделенного {peak} больше {K} × ({} + {} + {file}) + {C} = {budget}: память мимо \
         оценки",
        spent.memory,
        spent.decoded
    );
}

fn document(bytes: Vec<u8>, limits: Limits) -> Document {
    Document::open(Bytes::from(bytes), &limits).expect("файл открывается")
}

/// `run` (без приёмника) и `inks` первой страницы, каждый — со сверкой памяти.
fn both(bytes: &[u8], limits: Limits) -> (Result<Outcome, Error>, Result<Outcome, Error>) {
    let doc = document(bytes.to_vec(), limits);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    let run = measured(&page, &interpreter, bytes.len(), false);
    let inks = measured(&page, &interpreter, bytes.len(), true);
    (run, inks)
}

fn run_page(bytes: &[u8]) -> Result<Outcome, Error> {
    both_run(bytes, Limits::default())
}

fn both_run(bytes: &[u8], limits: Limits) -> Result<Outcome, Error> {
    let doc = document(bytes.to_vec(), limits);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    measured(&page, &interpreter, bytes.len(), false)
}

fn limit_kind(result: &Result<Outcome, Error>, text: &str) {
    match result {
        Err(error) => {
            assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
            assert!(error.message.contains(text), "{error:?}");
        }
        Ok(outcome) => panic!("ожидался Limit «{text}», итог Ok: {:?}", outcome.spent),
    }
}

fn repeat(piece: &str, times: usize) -> Vec<u8> {
    piece.repeat(times).into_bytes()
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

const HELVETICA: &[u8] = b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>";

// ---- элементы ----

/// Бомба координатора: держатель `/Resources` — свой объект, категории — общие объекты
/// по ~1 млн элементов; содержимое берёт по ресурсу из каждой.
fn coordinator(count: usize) -> Vec<u8> {
    let big = format!("[{}]", "0 ".repeat(999_000));
    let categories: [(&str, &str, &str); 5] = [
        ("ColorSpace", "/A /DeviceGray", "/A cs "),
        ("ExtGState", "/A <</LW 1>>", "/A gs "),
        (
            "Shading",
            "/A <</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>",
            "q 0 0 1 1 re W n /A sh Q ",
        ),
        ("XObject", "/A 40 0 R", "/A Do "),
        (
            "Font",
            "/A <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>",
            "BT /A 1 Tf ET ",
        ),
    ];
    let mut holder = String::from("<<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"30 0 R");
    for (index, (category, entry, use_it)) in categories.iter().take(count).enumerate() {
        let number = 31 + index as u32;
        holder.push_str(&format!("/{category} {number} 0 R "));
        content.push_str(use_it);
        page = page.obj(number, format!("<<{entry} /Z {big}>>").as_bytes());
    }
    holder.push_str(">>");
    page.content = vec![content.into_bytes()];
    page.obj(30, holder.as_bytes())
        .obj(40, &form(b"0 g", Some(b"<<>>"), b""))
        .bytes()
}

#[test]
#[ignore]
fn coordinator_bomb_five_objects() {
    let _serial = serial();
    let bytes = coordinator(5);
    limit_kind(&both_run(&bytes, Limits::default()), "элементов");
    let no_cache = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    limit_kind(&both_run(&bytes, no_cache), "элементов");
}

#[test]
#[ignore]
fn coordinator_bomb_three_objects() {
    let _serial = serial();
    let bytes = coordinator(3);
    let cached = both_run(&bytes, Limits::default()).expect("три объекта — Ok");
    let no_cache = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let uncached = both_run(&bytes, no_cache).expect("без кеша — Ok");
    assert_eq!(cached.spent.items, uncached.spent.items);
    assert!(cached.spent.items > 3 * 999_000, "{:?}", cached.spent);
}

// ---- операторы и вложенность ----

/// Форма из 1 000 операторов, `Do` × 1 000 000.
#[test]
#[ignore]
fn form_called_a_million_times() {
    let _serial = serial();
    let page = Page::new(&repeat("/F Do\n", 1_000_000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&repeat("0 g\n", 1000), Some(b"<<>>"), b""));
    let (run, inks) = both(&page.bytes(), Limits::default());
    limit_kind(&run, "операторов");
    assert_eq!(inks.expect("inks — Ok").spent.operators, 1_001_000);
}

/// Веер: форма зовёт следующую дважды, 40 уровней.
#[test]
#[ignore]
fn fan_of_forty_levels() {
    let _serial = serial();
    let mut page = Page::new(b"/F0 Do", b"<</XObject <</F0 100 0 R>>>>");
    for level in 0..40u32 {
        let body = if level + 1 < 40 {
            b"/N Do /N Do".to_vec()
        } else {
            b"0 g 0 0 1 1 re f".to_vec()
        };
        let resources = format!("<</XObject <</N {} 0 R>>>>", 101 + level).into_bytes();
        page = page.obj(100 + level, &form(&body, Some(&resources), b""));
    }
    let (run, inks) = both(&page.bytes(), Limits::default());
    limit_kind(&run, "операторов");
    let inks = inks.expect("inks — Ok");
    assert!(inks.spent.operators < 200, "{:?}", inks.spent);
}

fn chain(length: u32) -> Vec<u8> {
    let mut page = Page::new(b"/F Do", b"<</XObject <</F 100 0 R>>>>");
    for index in 0..length {
        let (body, resources) = if index + 1 < length {
            (
                b"/F Do".to_vec(),
                format!("<</XObject <</F {} 0 R>>>>", 101 + index).into_bytes(),
            )
        } else {
            (b"0 g 0 0 1 1 re f".to_vec(), b"<<>>".to_vec())
        };
        page = page.obj(100 + index, &form(&body, Some(&resources), b""));
    }
    page.bytes()
}

#[test]
#[ignore]
fn chains_of_600_and_1100_forms() {
    let _serial = serial();
    let outcome = run_page(&chain(600)).expect("600 — Ok");
    assert!(has(&outcome, "pdf.gs_limit", "form nesting"));
    limit_kind(&run_page(&chain(1100)), "вложенности");
}

#[test]
#[ignore]
fn saves_and_marks_200000() {
    let _serial = serial();
    limit_kind(
        &run_page(&Page::new(&repeat("q ", 200_000), b"<<>>").bytes()),
        "q",
    );
    limit_kind(
        &run_page(&Page::new(&repeat("/T <<>> BDC ", 200_000), b"<<>>").bytes()),
        "BMC/BDC",
    );
}

/// 10 000 000 чисел перед `re`: стек — последние 128, класс 2.
#[test]
#[ignore]
fn ten_million_numbers_before_re() {
    let _serial = serial();
    let content = cat(&[&repeat("1 ", 10_000_000), b"0 0 1 1 re f"]);
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    assert!(has(&outcome, "pdf.content", "больше 128 операндов"));
}

/// S1-73-P3, D1: `gs` operators in one text object, `/N` (`TK false`) and `/Y` (`TK true`)
/// alternating. `TK` keeps its `BT` value, true (ISO 32000-2 §9.3.8), so each `/N` is counted
/// and no `/Y` is; the warnings do not grow with the number of operators.
#[test]
#[ignore]
fn tk_gs_100000_in_one_text_object() {
    let _serial = serial();
    let page = |pairs: usize| {
        Page::new(
            &cat(&[b"BT ", &repeat("/N gs /Y gs ", pairs), b"ET"]),
            b"<</ExtGState <</N <</TK false>> /Y <</TK true>>>>>>",
        )
        .bytes()
    };
    let large = run_page(&page(50_000)).expect("100 000 gs: Ok");
    assert_eq!(large.tk_in_text, 50_000);
    let small = run_page(&page(50)).expect("100 gs: Ok");
    assert_eq!(small.tk_in_text, 50);
    assert_eq!(
        large.warnings.len(),
        small.warnings.len(),
        "warnings grow with the number of gs"
    );
}

// ---- распаковка ----

/// Поток zlib из `1 + 258 · matches` нулей: литерал 0 и повторы длины 258 на
/// расстоянии 1 фиксированными кодами Хаффмана (RFC 1951, §3.2.6), adler32 (RFC 1950).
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
    bits.put(1, 1); // BFINAL
    bits.put(1, 2); // BTYPE = 01, фиксированные коды
    bits.code(0x30, 8); // литерал 0
    for _ in 0..matches {
        bits.code(0xC5, 8); // длина 258 — символ 285
        bits.code(0, 5); // расстояние 1 — код 0
    }
    bits.code(0, 7); // конец блока — символ 256
    if bits.count > 0 {
        bits.put(0, 8 - bits.count);
    }
    let total = 1 + 258 * matches as u64;
    let adler = ((total % 65_521) << 16) | 1;
    bits.out.extend_from_slice(&(adler as u32).to_be_bytes());
    (bits.out, total)
}

#[test]
#[ignore]
fn flate_gibibyte_of_zeros() {
    let _serial = serial();
    let (data, total) = zlib_zeros(4_161_790);
    assert!(total >= (1 << 30) - 258);
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <<>> /Contents 4 0 R>>"
            .to_vec(),
    );
    objects.insert(4, stream(b"/Filter /FlateDecode", &data));
    limit_kind(&run_page(&build(&objects, b"")), "распаковки");
}

/// Одна часть 1 МиБ, в `/Contents` — 300 раз: склейка 300 МиБ сверх предела распаковки
/// (ревью безопасности S1-12, п. 1).
#[test]
#[ignore]
fn contents_part_repeated_300_times() {
    let _serial = serial();
    let mut part = b"%".to_vec();
    part.extend(std::iter::repeat_n(b'x', (1 << 20) - 2));
    part.push(b'\n');
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    let refs = vec!["5 0 R"; 300].join(" ");
    objects.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <<>> /Contents [{refs}]>>"
        )
        .into_bytes(),
    );
    objects.insert(5, stream(b"", &part));
    limit_kind(&run_page(&build(&objects, b"")), "склейка");
}

// ---- visible ----

const OCPROPS: &[u8] = b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>";

fn ocgs_array() -> Vec<u8> {
    format!("[{}]", "20 0 R ".repeat(999_000)).into_bytes()
}

/// OCMD с `/OCGs` на 999 000 ссылок, `BDC` с ним × 100 000: вес `/OCGs` — один раз.
#[test]
#[ignore]
fn ocmd_shared_by_reference() {
    let _serial = serial();
    let page = Page::new(
        &repeat("/OC /m BDC EMC ", 100_000),
        b"<</Properties <</m 21 0 R>>>>",
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .obj(21, b"<</Type /OCMD /OCGs 22 0 R /P /AnyOn>>")
    .obj(22, &ocgs_array())
    .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.items < 2 * 999_000, "{:?}", outcome.spent);
    assert!(outcome.spent.items > 999_000, "{:?}", outcome.spent);
}

/// 99 000 разных OCMD с общим `/OCGs`, `BDC` с каждым: вес `/OCGs` — один раз.
#[test]
#[ignore]
fn many_ocmds_share_one_ocgs() {
    let _serial = serial();
    let count = 99_000u32;
    let mut properties = String::from("<</Properties <<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"");
    for index in 0..count {
        properties.push_str(&format!("/m{index} {} 0 R ", 100 + index));
        content.push_str(&format!("/OC /m{index} BDC EMC "));
        page = page.obj(100 + index, b"<</Type /OCMD /OCGs 22 0 R /P /AnyOn>>");
    }
    properties.push_str(">>>>");
    page.content = vec![content.into_bytes()];
    page.resources = properties.into_bytes();
    let page = page
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .obj(22, &ocgs_array())
        .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.items < 2 * 999_000, "{:?}", outcome.spent);
}

/// Прямой OCMD в `/Properties` с прямым `/OCGs` на 999 000 ссылок, `BDC` × 100 000.
#[test]
#[ignore]
fn direct_ocmd_in_properties() {
    let _serial = serial();
    let properties = b"<</Properties 23 0 R>>";
    let holder = cat(&[
        b"<</m <</Type /OCMD /P /AnyOn /OCGs ",
        &ocgs_array(),
        b">>>>",
    ]);
    let page = Page::new(&repeat("/OC /m BDC EMC ", 100_000), properties)
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .obj(23, &holder)
        .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    // Вес держателя (касание) и вес `/OCGs` при промахе — по разу, а не × 100 000.
    assert!(outcome.spent.items < 3 * 999_000, "{:?}", outcome.spent);
}

/// Форма с прямым OCMD в `/OC` (`/OCGs` на 999 000 ссылок), `Do` × 100 000: значение
/// `/OC` не копируется на каждый `Do`.
#[test]
#[ignore]
fn form_with_direct_ocmd_called_many_times() {
    let _serial = serial();
    let extra = cat(&[b" /OC <</Type /OCMD /P /AnyOn /OCGs ", &ocgs_array(), b">>"]);
    let page = Page::new(&repeat("/F Do ", 100_000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(b"0 g 0 0 1 1 re f", Some(b"<<>>"), &extra))
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    // Вес формы (касание) и вес `/OCGs` при промахе — по разу.
    assert!(outcome.spent.items < 3 * 999_000, "{:?}", outcome.spent);
}

// ---- состояние ----

/// Пунктир на 999 999 чисел, затем `q` × 100 000: пунктир делится, а не копируется.
#[test]
#[ignore]
fn long_dash_then_saves() {
    let _serial = serial();
    let content = cat(&[
        b"[",
        &repeat("1 ", 999_999),
        b"] 0 d ",
        &repeat("q ", 100_000),
        &repeat("Q ", 100_000),
    ]);
    run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
}

/// `re W n` × 1 000 000, затем `q Q` × 1 000 000; то же с `q W n Q`.
#[test]
#[ignore]
fn million_clips_and_saves() {
    let _serial = serial();
    let content = cat(&[
        &repeat("0 0 1 1 re W n ", 1_000_000),
        &repeat("q Q ", 1_000_000),
    ]);
    run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    let content = repeat("q 0 0 1 1 re W n Q ", 1_000_000);
    run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
}

#[test]
#[ignore]
fn tj_with_two_million_elements() {
    let _serial = serial();
    let content = cat(&[b"BT /F 1 Tf [", &repeat("(A) ", 2_000_000), b"] TJ ET"]);
    let resources = cat(&[b"<</Font <</F ", HELVETICA, b">>>>"]);
    // Сжато Flate: файл мал, и сверка памяти видит временный разбор отказавшего
    // массива (перепроверка).
    limit_kind(&run_page(&flate_page(&content, &resources).bytes()), "");
}

/// Страница, содержимое которой сжато Flate.
fn flate_page(content: &[u8], resources: &[u8]) -> Page {
    Page::new(b"", resources).obj(
        4,
        &stream(b"/Filter /FlateDecode", &ifpdf_cos::testing::zlib(content)),
    )
}

#[test]
#[ignore]
fn path_of_two_to_the_23_segments() {
    let _serial = serial();
    let content = cat(&[b"0 0 m ", &repeat("1 1 l ", 1 << 23), b"f"]);
    limit_kind(
        &run_page(&Page::new(&content, b"<<>>").bytes()),
        "segment limit",
    );
}

/// `(` 100 МБ `) Tj` при `0 Tr` и `7 Tr`: `Ok` или `Limit`. Файл строится без лишних
/// копий: пик RSS — интерпретатора, а не построителя.
#[test]
#[ignore]
fn hundred_megabyte_string() {
    let _serial = serial();
    for mode in ["0", "7"] {
        let head = format!("BT /F 1 Tf {mode} Tr (");
        let tail = b") Tj ET";
        let length = head.len() + 100_000_000 + tail.len();
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        let objects: [&[u8]; 3] = [
            b"<</Type /Catalog /Pages 2 0 R>>",
            b"<</Type /Pages /Kids [3 0 R] /Count 1>>",
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>> /Contents 4 0 R>>",
        ];
        for (index, body) in objects.iter().enumerate() {
            offsets.push(file.len());
            file.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            file.extend_from_slice(body);
            file.extend_from_slice(b"\nendobj\n");
        }
        offsets.push(file.len());
        file.reserve(length + 200);
        file.extend_from_slice(format!("4 0 obj\n<</Length {length}>>stream\n{head}").as_bytes());
        file.resize(file.len() + 100_000_000, b'A');
        file.extend_from_slice(tail);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let xref = file.len();
        file.extend_from_slice(b"xref\n0 5\n0000000000 65535 f\r\n");
        for offset in offsets {
            file.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        file.extend_from_slice(
            format!("trailer\n<</Size 5 /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        let size = file.len();
        let doc = document(file, Limits::default());
        let interpreter = Interpreter::new(&doc, Options::default()).expect("и").value;
        let page = doc.page(1).expect("страница").expect("страница");
        match measured(&page, &interpreter, size, false) {
            Ok(outcome) => eprintln!("Tr {mode}: Ok, {:?}", outcome.spent),
            Err(error) => {
                assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
                eprintln!("Tr {mode}: Limit — {}", error.message);
            }
        }
    }
}

/// Текстовая обтравка ровно на предел сегментов (2^20 глифов, `Limits::segments` по
/// умолчанию после перепроверки, Н5), затем `ET`: узел обтравки собирается целиком.
#[test]
#[ignore]
fn text_clip_at_the_segment_limit() {
    let _serial = serial();
    let resources = cat(&[b"<</Font <</F ", HELVETICA, b">>>>"]);
    let mut content = b"BT /F 1 Tf 7 Tr (".to_vec();
    content.resize(
        content.len() + ifpdf_content::Limits::default().segments,
        b'A',
    );
    content.extend_from_slice(b") Tj ET");
    let outcome = run_page(&Page::new(&content, &resources).bytes()).expect("Ok");
    assert_eq!(
        outcome.spent.segments,
        ifpdf_content::Limits::default().segments
    );
}

/// Type0 с `/W` на 100 000 элементов, `Tj` × 10 000: вес `/W` — один раз.
#[test]
#[ignore]
fn type0_with_large_w() {
    let _serial = serial();
    let font = b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /DW 1000 /W 50 0 R>>]>>";
    let w = format!("[0 [{}]]", "500 ".repeat(99_996)).into_bytes();
    let content = cat(&[b"BT /F 1 Tf ", &repeat("<0001> Tj ", 10_000), b"ET"]);
    let page = Page::new(&content, b"<</Font <</F 14 0 R>>>>")
        .obj(14, font)
        .obj(50, &w);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.items < 2 * 100_000, "{:?}", outcome.spent);
    assert!(outcome.spent.items > 99_996, "{:?}", outcome.spent);
}

/// 20 000 страниц с общим словарём шрифтов, чьё имя — 5 МБ: имена итогов делят одну
/// копию; время прогона всех страниц — в stderr.
#[test]
#[ignore]
fn font_entries_on_twenty_thousand_pages() {
    let _serial = serial();
    let pages = 20_000u32;
    let name = "N".repeat(5_000_000);
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    let kids: Vec<String> = (0..pages)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{}] /Count {pages}>>", kids.join(" ")).into_bytes(),
    );
    objects.insert(5, stream(b"", b"/CSA cs 1 scn 0 0 1 1 re f"));
    objects.insert(6, format!("<</{name} 7 0 R>>").into_bytes());
    objects.insert(7, HELVETICA.to_vec());
    objects.insert(
        8,
        cat(&[
            b"<</Font 6 0 R /ColorSpace <</CSA ",
            &sep("SpotA", "0 1 0 0"),
            b">>>>",
        ]),
    );
    for index in 0..pages {
        objects.insert(
            100 + index,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Resources 8 0 R /Contents 5 0 R>>"
                .to_vec(),
        );
    }
    let file = build(&objects, b"");
    let size = file.len();
    let doc = document(file, Limits::default());
    let first = doc.page(1).expect("1").expect("1");
    let last = doc.page(pages as usize).expect("n").expect("n");
    let a = first
        .resources()
        .entries(Category::Font)
        .expect("entries")
        .value;
    let b = last
        .resources()
        .entries(Category::Font)
        .expect("entries")
        .value;
    assert!(a[0].0.shares(&b[0].0), "имена делят одну копию");
    let interpreter = Interpreter::new(&doc, Options::default()).expect("и").value;
    let started = std::time::Instant::now();
    for number in 1..=pages as usize {
        let page = doc.page(number).expect("страница").expect("страница");
        let outcome = measured(&page, &interpreter, size, true).expect("Ok");
        assert_eq!(outcome.inks.spots.len(), 1);
    }
    eprintln!(
        "font_entries_on_twenty_thousand_pages: {} страниц за {:.2} с",
        pages,
        started.elapsed().as_secs_f64()
    );
}

/// Паттерн, ячейка которого рисует им же; глиф Type 3, показывающий себя.
#[test]
#[ignore]
fn self_referencing_pattern_and_glyph() {
    let _serial = serial();
    let page = Page::new(
        b"/Pattern cs /P1 scn 0 0 10 10 re f",
        b"<</Pattern <</P1 12 0 R>>>>",
    )
    .obj(
        12,
        &stream(
            b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <</Pattern <</P1 12 0 R>>>>",
            b"/Pattern cs /P1 scn 0 0 5 5 re f",
        ),
    );
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(
        has(&outcome, "pdf.gs_repair", "glyph loop"),
        "{:?}",
        outcome.repairs
    );
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <</Font <</T 14 0 R>>>>>>";
    let page = Page::new(b"BT /T 10 Tf (A) Tj ET", b"<</Font <</T 14 0 R>>>>")
        .obj(14, font)
        .obj(15, &stream(b"", b"1000 0 d0 BT /T 10 Tf (A) Tj ET"));
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(
        has(&outcome, "pdf.gs_repair", "glyph loop"),
        "{:?}",
        outcome.repairs
    );
}

/// Встроенное без фильтра `W 1000000 H 1000000`: починка по длине, данные не выделяются.
#[test]
#[ignore]
fn inline_image_of_a_terapixel() {
    let _serial = serial();
    let content = b"q BI /W 1000000 /H 1000000 /BPC 8 /CS /G ID \x00\x80 EI Q";
    let outcome = run_page(&Page::new(content, b"<<>>").bytes()).expect("Ok");
    assert!(
        has(&outcome, "pdf.gs_repair", "W·H"),
        "{:?}",
        outcome.repairs
    );
}

// ---- ревью безопасности S1-12 ----

/// 1 000 000 разных неизвестных операторов: записей — не больше `Limits::warnings` и
/// одной сводной.
#[test]
#[ignore]
fn million_distinct_unknown_operators() {
    let _serial = serial();
    let mut content = Vec::new();
    for index in 0..1_000_000 {
        content.extend_from_slice(format!("x{index} ").as_bytes());
    }
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    assert_eq!(outcome.repairs.len(), 4096 + 1);
    assert!(
        outcome
            .repairs
            .last()
            .expect("сводная")
            .text
            .ends_with(": 995904")
    );
}

/// Форма с комментарием 10 МБ, `Do` × 100 000: повтор стоит по размеру — `Limit` байтов.
#[test]
#[ignore]
fn ten_megabyte_form_called_many_times() {
    let _serial = serial();
    let mut body = b"%".to_vec();
    body.extend(std::iter::repeat_n(b'x', 10_000_000));
    body.extend_from_slice(b"\n0 g");
    let page = Page::new(&repeat("/F Do ", 100_000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&body, Some(b"<<>>"), b""));
    let started = std::time::Instant::now();
    limit_kind(&run_page(&page.bytes()), "lexer byte limit");
    eprintln!(
        "ten_megabyte_form_called_many_times: {:.2} с",
        started.elapsed().as_secs_f64()
    );
}

/// Форма с `(` 1 МБ `) Tj` при `3 Tr`, `Do` × 1 000: `Limit` глифов.
#[test]
#[ignore]
fn megabyte_string_form_called_many_times() {
    let _serial = serial();
    let mut body = b"BT /F 1 Tf 3 Tr (".to_vec();
    body.extend(std::iter::repeat_n(b'A', 1_000_000));
    body.extend_from_slice(b") Tj ET");
    let form_resources = cat(&[b"<</Font <</F ", HELVETICA, b">>>>"]);
    let page = Page::new(&repeat("/F Do ", 1000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&body, Some(&form_resources), b""));
    limit_kind(&run_page(&page.bytes()), "глифов");
}

/// Цепочка 1 000 форм, во внутренней — 10 000 разных имён, которых нет нигде: пробы
/// вызывающих потоков считаются в операторы, итог конечен.
#[test]
#[ignore]
fn missing_names_under_a_deep_chain() {
    let _serial = serial();
    let depth = 1000u32;
    let mut inner = String::new();
    for index in 0..10_000 {
        inner.push_str(&format!("/X{index} cs "));
    }
    let mut page = Page::new(b"/F Do", b"<</XObject <</F 100 0 R>>>>");
    for index in 0..depth {
        let (body, resources) = if index + 1 < depth {
            (
                b"/F Do".to_vec(),
                format!("<</XObject <</F {} 0 R>>>>", 101 + index).into_bytes(),
            )
        } else {
            (inner.clone().into_bytes(), b"<<>>".to_vec())
        };
        page = page.obj(100 + index, &form(&body, Some(&resources), b""));
    }
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(
        outcome.spent.operators >= 10_000 * u64::from(depth - 1),
        "{:?}",
        outcome.spent
    );
}

// ---- ревью диффа S1-12: бомбы ревьюера (`review.md`, «Ревью диффа», находки 1–11) ----

/// Время прогона в секундах.
fn timed<T>(label: &str, work: impl FnOnce() -> T) -> (T, f64) {
    let started = std::time::Instant::now();
    let result = work();
    let seconds = started.elapsed().as_secs_f64();
    eprintln!("{label}: {seconds:.2} с");
    (result, seconds)
}

const MIB: usize = 1024 * 1024;

const TINT: &[u8] = b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>";

/// DeviceN из `names` (объект 7) с функцией оттенка (объект 8).
fn devn(names: &[u8], attributes: &[u8]) -> Vec<u8> {
    cat(&[
        b"[/DeviceN [",
        names,
        b"] /DeviceCMYK 8 0 R",
        attributes,
        b"]",
    ])
}

fn distinct(count: usize) -> Vec<u8> {
    (0..count)
        .map(|index| format!("/S{index:07} "))
        .collect::<String>()
        .into_bytes()
}

/// П. 1: `/BM` на 999 990 имён, затем `q` × 99 999, `q Q` × 100 000 и `Do` × 10 000:
/// массив — один `Arc` на ExtGState (до правки: `q` × 40 — 2,0 ГБ, `q Q` — 10 мс).
#[test]
#[ignore]
fn review_blend_array_with_saves_and_forms() {
    let _serial = serial();
    let blend = cat(&[b"<</BM [", &repeat("/Multiply ", 999_990), b"]>>"]);
    let content = cat(&[
        b"/G gs ",
        &repeat("q ", 99_999),
        &repeat("Q ", 99_999),
        &repeat("q Q ", 100_000),
        &repeat("/F Do ", 10_000),
    ]);
    let page = Page::new(
        &content,
        b"<</ExtGState <</G 7 0 R>> /XObject <</F 5 0 R>>>>",
    )
    .obj(7, &blend)
    .obj(5, &form(b"", Some(b"<<>>"), b""));
    let (outcome, seconds) = timed("review_blend", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    assert!(outcome.spent.held < 64 * MIB, "{:?}", outcome.spent);
    assert!(seconds < 10.0);
}

/// П. 4: DeviceN из 100 000 разных имён, `cs` × 5 000: плашки — при разборе, повтор
/// регистрации — по памяти (до правки: один `cs` — 6,45 с).
#[test]
#[ignore]
fn review_device_n_distinct_names() {
    let _serial = serial();
    let page = Page::new(&repeat("/CS0 cs ", 5000), b"<</ColorSpace <</CS0 7 0 R>>>>")
        .obj(7, &devn(&distinct(100_000), b""))
        .obj(8, TINT);
    let (outcome, seconds) = timed("review_device_n_distinct", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    assert_eq!(outcome.inks.spots.len(), 100_000);
    assert!(seconds < 3.0);
}

/// П. 4: DeviceN из 100 000 одинаковых имён, (`cs q`) × 2 000: начальный цвет — один
/// `Arc` на пространство (до правки: 1,55 ГБ).
#[test]
#[ignore]
fn review_device_n_initial_under_saves() {
    let _serial = serial();
    let page = Page::new(
        &repeat("/CS0 cs q ", 2000),
        b"<</ColorSpace <</CS0 7 0 R>>>>",
    )
    .obj(7, &devn(&repeat("/S ", 100_000), b""))
    .obj(8, TINT);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert_eq!(outcome.inks.spots.len(), 1);
    assert!(outcome.spent.held < 16 * MIB, "{:?}", outcome.spent);
}

/// `count` форм со своими `/Resources` и общим ExtGState 7 (`ext`), каждая делает
/// `/G gs`.
fn forms_sharing_extgstate(count: usize, ext: &[u8]) -> Vec<u8> {
    let mut xobjects = String::from("<</XObject <<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"").obj(7, ext);
    for index in 0..count {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        content.push_str(&format!("/F{index} Do "));
        page = page.obj(
            100 + index as u32,
            &form(b"/G gs", Some(b"<</ExtGState <</G 7 0 R>>>>"), b""),
        );
    }
    xobjects.push_str(">>>>");
    page.content = vec![content.into_bytes()];
    page.resources = xobjects.into_bytes();
    page.bytes()
}

/// П. 3: 200 форм с общим ExtGState `/D` на 999 990 чисел — один разбор (до правки:
/// 1,63 ГБ в `run` и в `inks`).
#[test]
#[ignore]
fn review_forms_share_extgstate_dash() {
    let _serial = serial();
    let dash = cat(&[b"<</D [[", &repeat("1 ", 999_990), b"] 0]>>"]);
    let (run, inks) = both(
        &forms_sharing_extgstate(200, &dash),
        ifpdf_model::Limits::default(),
    );
    for outcome in [run.expect("run — Ok"), inks.expect("inks — Ok")] {
        assert!(outcome.spent.held < 32 * MIB, "{:?}", outcome.spent);
    }
}

/// П. 3: 20 форм с общим ExtGState `/BM` на 999 990 имён (до правки: 1,05 ГБ).
#[test]
#[ignore]
fn review_forms_share_extgstate_blend() {
    let _serial = serial();
    let blend = cat(&[b"<</BM [", &repeat("/Multiply ", 999_990), b"]>>"]);
    let outcome = run_page(&forms_sharing_extgstate(20, &blend)).expect("Ok");
    assert!(outcome.spent.held < 64 * MIB, "{:?}", outcome.spent);
}

/// П. 3–4: DeviceN из 20 000 одинаковых имён под 2 000 именами `/ColorSpace`, `cs` на
/// каждое: один разбор, одна регистрация (до правки: 660 МБ и 3,8 с).
#[test]
#[ignore]
fn review_device_n_under_many_names() {
    let _serial = serial();
    let entries: String = (0..2000).map(|index| format!("/C{index} 7 0 R ")).collect();
    let content: String = (0..2000).map(|index| format!("/C{index} cs ")).collect();
    let page = Page::new(
        content.as_bytes(),
        format!("<</ColorSpace <<{entries}>>>>").as_bytes(),
    )
    .obj(7, &devn(&repeat("/S ", 20_000), b""))
    .obj(8, TINT);
    let (outcome, seconds) = timed("review_device_n_names", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    assert!(outcome.spent.held < 16 * MIB, "{:?}", outcome.spent);
    assert!(seconds < 1.0);
}

/// П. 2: Type0 с `/W` на 999 000 ширин под 200 именами `/Font`: индекс ширин — один на
/// шрифт (до правки: 1,58 ГБ).
#[test]
#[ignore]
fn review_font_under_many_names() {
    let _serial = serial();
    let fonts: String = (0..200).map(|index| format!("/F{index} 8 0 R ")).collect();
    let content: String = (0..200).map(|index| format!("/F{index} 1 Tf ")).collect();
    let page = Page::new(
        format!("BT {content}ET").as_bytes(),
        format!("<</Font <<{fonts}>>>>").as_bytes(),
    )
    .obj(
        8,
        b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [9 0 R]>>",
    )
    .obj(
        9,
        b"<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (A) /Ordering (B) /Supplement 0>> /W 10 0 R>>",
    )
    .obj(10, &cat(&[b"[0 [", &repeat("500 ", 999_000), b"]]"]));
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.held < 32 * MIB, "{:?}", outcome.spent);
}

/// П. 6: `W` × 20 000 000 без пути — `Limit` сегментов (до правки: 910 МБ, сегментов 0).
#[test]
#[ignore]
fn review_twenty_million_w() {
    let _serial = serial();
    let page = Page::new(&repeat("W\n", 20_000_000), b"<<>>");
    limit_kind(&run_page(&page.bytes()), "segment limit");
}

/// П. 7: 5 000 000 разных отсутствующих имён — промахи не запоминаются (до правки:
/// 1,61 ГБ).
#[test]
#[ignore]
fn review_five_million_missing_names() {
    let _serial = serial();
    let content: String = (0..5_000_000)
        .map(|index| format!("/N{index:07} cs\n"))
        .collect();
    let page = Page::new(content.as_bytes(), b"<<>>");
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.held < MIB, "{:?}", outcome.spent);
}

/// П. 5: 40 массивов по 999 990 чисел, затем `n`: вес стека — в пределе одного операнда,
/// старшие отброшены (до правки: 1,43 ГБ).
#[test]
#[ignore]
fn review_forty_heavy_operands() {
    let _serial = serial();
    let array = cat(&[b"[", &repeat("0 ", 999_990), b"]\n"]);
    let content = cat(&[&array.repeat(40), b"n"]);
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    assert!(has(&outcome, "pdf.content", "elements together"));
}

/// П. 9: OCG с `/Type` из 5 МБ под `BDC` × 50 000 и XObject с `/Subtype` из 5 МБ под
/// `Do` × 50 000: ключ `visible` и вид XObject — без копии имени (до правки: 0,26 мс на
/// оператор, 13 с).
#[test]
#[ignore]
fn review_long_names_under_repeats() {
    let _serial = serial();
    let big = repeat("T", 5_000_000);
    let page = Page::new(
        &repeat("/OC /P1 BDC EMC\n", 50_000),
        b"<</Properties <</P1 7 0 R>>>>",
    )
    .obj(7, &cat(&[b"<</Type /", &big, b" /Name (x)>>"]));
    let (outcome, seconds) = timed("review_long_oc_type", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 2.0);
    let page = Page::new(&repeat("/X Do\n", 50_000), b"<</XObject <</X 7 0 R>>>>")
        .obj(7, &stream(&cat(&[b"/Type /XObject /Subtype /", &big]), b""));
    let (outcome, seconds) = timed("review_long_subtype", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 2.0);
}

/// П. 11: цепочка 1 000 форм без `/Resources`, во внутренней 10 000 отсутствующих имён,
/// страница зовёт цепочку 40 раз: каждый пройденный кадр — оператор, `Limit`
/// операторов (до правки: кадры с одним контекстом не считались).
#[test]
#[ignore]
fn review_callers_chain_without_resources() {
    let _serial = serial();
    let depth = 1000usize;
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(&repeat("/F0 Do\n", 40), b"");
    for index in 0..depth {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = if index + 1 < depth {
            format!("/F{} Do", index + 1)
        } else {
            (0..10_000)
                .map(|name| format!("/M{name:07} cs\n"))
                .collect()
        };
        page = page.obj(100 + index as u32, &form(body.as_bytes(), None, b""));
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    let (outcome, _) = timed("review_callers", || run_page(&page.bytes()));
    limit_kind(&outcome, "операторов");
}

/// П. 11 с F0 со своими `/Resources` (тот же `/XObject`, что у страницы; посадка Ц6
/// S1-50): F1…F999 без `/Resources` по стандарту берут страницу, контекст gs — словарь F0;
/// 10 000 имён внутренней формы нет ни у страницы, ни у F0 — проба Ц6 идёт на каждом
/// поиске. Проход пробы по вызывающим — в том же пределе операторов, время не больше
/// 1,5 × п. 11 того же прогона.
#[test]
#[ignore]
fn review_callers_chain_with_caller_resources() {
    let _serial = serial();
    let depth = 1000usize;
    let build = |own: bool| {
        let mut xobjects = String::from("<</XObject <<");
        for index in 0..depth {
            xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        }
        xobjects.push_str(">>>>");
        let mut page = Page::new(&repeat("/F0 Do\n", 40), xobjects.as_bytes());
        for index in 0..depth {
            let body = if index + 1 < depth {
                format!("/F{} Do", index + 1)
            } else {
                (0..10_000)
                    .map(|name| format!("/M{name:07} cs\n"))
                    .collect()
            };
            let resources = (own && index == 0).then_some(xobjects.as_bytes());
            page = page.obj(100 + index as u32, &form(body.as_bytes(), resources, b""));
        }
        page.bytes()
    };
    let (outcome, base) = timed("review_callers", || run_page(&build(false)));
    limit_kind(&outcome, "операторов");
    let (outcome, probe) = timed("review_callers_f0_own", || run_page(&build(true)));
    limit_kind(&outcome, "операторов");
    assert!(
        probe <= 1.5 * base.max(0.05),
        "проба Ц6: {probe:.2} с против п. 11 {base:.2} с"
    );
}

/// П. 8: открытый путь почти на 2^22 сегментов и мягкая маска, в группе которой такой
/// же путь, 4 уровня: сегменты всех областей — в одном пределе (до правки: 1,09 ГБ).
#[test]
#[ignore]
fn review_nested_mask_paths() {
    let _serial = serial();
    let path = cat(&[b"0 0 m\n", &repeat("h\n", (1 << 22) - 8)]);
    let levels = 4u32;
    let mut extgstates = String::from("<</ExtGState <<");
    let mut page = Page::new(&cat(&[&path, b"/GS0 gs\n"]), b"");
    for level in 0..levels {
        extgstates.push_str(&format!("/GS{level} {} 0 R ", 200 + level));
        page = page.obj(
            200 + level,
            format!("<</SMask <</S /Luminosity /G {} 0 R>>>>", 300 + level).as_bytes(),
        );
        let tail = if level + 1 < levels {
            format!("/GS{} gs\n", level + 1).into_bytes()
        } else {
            Vec::new()
        };
        page = page.obj(
            300 + level,
            &form(&cat(&[&path, &tail]), None, b" /Group <</S /Transparency>>"),
        );
    }
    extgstates.push_str(">>>>");
    page.resources = extgstates.into_bytes();
    limit_kind(&run_page(&page.bytes()), "segment limit");
}

/// П. 3: ёмкость — DeviceN из 50 000 одинаковых имён под 5 000 именами `/ColorSpace`,
/// один `cs`: общее пространство просматривается один раз (до правки: 2 000 имён —
/// 4,4 с).
#[test]
#[ignore]
fn review_capacity_one_space_many_names() {
    let _serial = serial();
    let entries: String = (0..5000).map(|index| format!("/C{index} 7 0 R ")).collect();
    let page = Page::new(
        b"/C0 cs",
        format!("<</ColorSpace <<{entries}>>>>").as_bytes(),
    )
    .obj(7, &devn(&repeat("/S ", 50_000), b""))
    .obj(8, TINT);
    let (outcome, seconds) = timed("review_capacity", || run_page(&page.bytes()));
    assert_eq!(outcome.expect("Ok").inks.spots.len(), 1);
    assert!(seconds < 2.0);
}

/// П. 4: NChannel из 20 000 имён и 20 000 имён `/Process /Components`, `cs` × 20:
/// места `/Components` — при разборе (до правки: O(имён × /Process) на каждый `cs`). В
/// `/Process` из имён массива только последнее: поиск без раннего выхода.
#[test]
#[ignore]
fn review_nchannel_process_components() {
    let _serial = serial();
    let names = distinct(20_000);
    let process: String = (0..19_999)
        .map(|index| format!("/P{index:07} "))
        .chain(std::iter::once("/S0019999".to_string()))
        .collect();
    let attributes = cat(&[
        b" <</Subtype /NChannel /Process <</ColorSpace /DeviceCMYK /Components [",
        process.as_bytes(),
        b"]>>>>",
    ]);
    let page = Page::new(&repeat("/CS0 cs ", 20), b"<</ColorSpace <</CS0 7 0 R>>>>")
        .obj(7, &devn(&names, &attributes))
        .obj(8, TINT);
    let (outcome, seconds) = timed("review_nchannel", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    // S1-50 C5b: no `/Process` note; a CMYK `/Components` name is a process component.
    assert!(!has(&outcome, "pdf.gs_reading", "/Process"));
    assert!(seconds < 2.0);
}

/// П. 3: форма с `/Group /CS` — DeviceN на 100 000 имён, `Do` × 5 000: группа — один
/// разбор на форму (до правки: 4 мс на `Do`).
#[test]
#[ignore]
fn review_form_group_space_under_repeats() {
    let _serial = serial();
    let page = Page::new(&repeat("/F0 Do\n", 5000), b"<</XObject <</F0 5 0 R>>>>")
        .obj(
            5,
            &form(
                b"",
                Some(b"<<>>"),
                b" /Group <</S /Transparency /CS 7 0 R>>",
            ),
        )
        .obj(7, &devn(&repeat("/S ", 100_000), b""))
        .obj(8, TINT);
    let (outcome, seconds) = timed("review_group", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 2.0);
}

// ---- перепроверка ревью диффа: Н1–Н8 и ревью безопасности ----

/// Функция оттенка DeviceN прямым словарём.
const TINT_DIRECT: &str = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>";

/// Н1: 100 изображений с общим `/Filter` из 999 990 имён: список фильтров — один на
/// прогон (до правки: копия на изображение, 1,6 ГБ).
#[test]
#[ignore]
fn recheck_images_share_a_million_filters() {
    let _serial = serial();
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter 9 0 R",
        b"00>",
    );
    let mut xobjects = String::from("<</XObject <<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"").obj(9, &cat(&[b"[", &repeat("/AHx ", 999_990), b"]"]));
    for index in 0..100u32 {
        xobjects.push_str(&format!("/I{index} {} 0 R ", 100 + index));
        content.push_str(&format!("/I{index} Do "));
        page = page.obj(100 + index, &image);
    }
    xobjects.push_str(">>>>");
    page.content = vec![content.into_bytes()];
    page.resources = xobjects.into_bytes();
    let (run, inks) = both(&page.bytes(), Limits::default());
    run.expect("run — Ok");
    inks.expect("inks — Ok");
}

/// Форма со встроенным изображением, пространство которого — `space`; `Do` × `calls`.
/// `/ColorSpace` страницы — `/CS0` из объекта 7 (`extra` — его тело и объект 8).
fn inline_image_in_form(space: &str, components: usize, calls: usize, devn: &[u8]) -> Vec<u8> {
    let mut body = format!("BI /W 1 /H 1 /BPC 8 /CS {space} ID ").into_bytes();
    body.extend(std::iter::repeat_n(0u8, components));
    body.extend_from_slice(b" EI\n");
    Page::new(
        &repeat("/F Do\n", calls),
        b"<</XObject <</F 5 0 R>> /ColorSpace <</CS0 7 0 R>>>>",
    )
    .obj(5, &form(&body, None, b""))
    .obj(7, devn)
    .obj(8, TINT)
    .bytes()
}

/// Н2: форма со встроенным DeviceN из 1 000 разных имён в словаре `BI`, `Do` × 20 000:
/// пространство из словаря — новое на каждый `BI`, память регистрации его не держит
/// (до правки: 1,43 ГБ).
#[test]
#[ignore]
fn recheck_inline_device_n_in_a_form() {
    let _serial = serial();
    let names: String = (0..1000).map(|index| format!("/A{index} ")).collect();
    let space = format!("[/DeviceN [{names}] /DeviceCMYK {TINT_DIRECT}]");
    let bytes = inline_image_in_form(&space, 1000, 20_000, &devn(names.as_bytes(), b""));
    let (outcome, seconds) = timed("recheck_inline_device_n", || run_page(&bytes));
    let outcome = outcome.expect("Ok");
    assert_eq!(outcome.inks.spots.len(), 1000);
    assert!(outcome.spent.held < 16 * MIB, "{:?}", outcome.spent);
    assert!(seconds < 30.0);
}

/// Ревью безопасности перепроверки: то же, но `/CS` встроенного — имя ресурса DeviceN
/// из 100 000 разных имён. Пространство общее (память по месту), его регистрация
/// запоминается: повтор — без обхода плашек. Откат держит не память, а время
/// (O(плашек) на `BI`): ловит предел времени, не сверка памяти.
#[test]
#[ignore]
fn recheck_inline_space_from_resources() {
    let _serial = serial();
    let bytes = inline_image_in_form("/CS0", 100_000, 20_000, &devn(&distinct(100_000), b""));
    let (outcome, seconds) = timed("recheck_inline_space_from_resources", || run_page(&bytes));
    let outcome = outcome.expect("Ok");
    assert_eq!(outcome.inks.spots.len(), 100_000);
    assert!(seconds < 5.0);
}

/// Шрифт Type 3 с глифом `a` (процедура — объект `glyph`).
fn type3_font(glyph: u32) -> Vec<u8> {
    format!(
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a {glyph} 0 R>> /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [1000]>>"
    )
    .into_bytes()
}

/// Н3: цепочка из 30 шрифтов Type 3, глиф каждого показывает следующий через `TJ` из
/// 999 991 элемента: отложенные операнды — в пределе, второй уровень — `Limit` (до
/// правки: 30 × 40 МБ).
#[test]
#[ignore]
fn recheck_type3_show_chain() {
    let _serial = serial();
    let count = 30u32;
    let mut fonts = String::from("<</Font <<");
    let mut page = Page::new(b"BT /T0 10 Tf (a) Tj ET", b"");
    let zeros = repeat("0 ", 999_990);
    for index in 0..count {
        fonts.push_str(&format!("/T{index} {} 0 R ", 200 + index));
        page = page.obj(200 + index, &type3_font(300 + index));
        let body = if index + 1 < count {
            cat(&[
                format!("1000 0 d0 BT /T{} 1 Tf [(a) ", index + 1).as_bytes(),
                &zeros,
                b"] TJ ET",
            ])
        } else {
            b"1000 0 d0".to_vec()
        };
        page = page.obj(300 + index, &stream(b"", &body));
    }
    fonts.push_str(">>>>");
    page.resources = fonts.into_bytes();
    limit_kind(&run_page(&page.bytes()), "nested Type 3 glyph showing");
}

/// Н4: DeviceN из 999 990 имён, `1 sc` × 300 000: нехватка операндов видна до списка
/// видов на каждую компоненту (до правки: `vec![Arg; n]` на оператор).
#[test]
#[ignore]
fn recheck_sc_under_a_million_components() {
    let _serial = serial();
    let content = cat(&[b"/CS0 cs\n", &repeat("1 sc\n", 300_000)]);
    let page = Page::new(&content, b"<</ColorSpace <</CS0 7 0 R>>>>")
        .obj(7, &devn(&repeat("/S ", 999_990), b""))
        .obj(8, TINT);
    let (outcome, seconds) = timed("recheck_sc", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 5.0);
}

/// Н5: обтравка `re W n` × 4 194 000 упирается в предел сегментов; узлы обтравки — в
/// оценке памяти (до правки: узел — около четырёх сегментов мимо оценки).
#[test]
#[ignore]
fn recheck_clip_chain_at_the_segment_limit() {
    let _serial = serial();
    let content = repeat("0 0 1 1 re W n\n", 4_194_000);
    limit_kind(
        &run_page(&Page::new(&content, b"<<>>").bytes()),
        "segment limit",
    );
}

/// Н5, оценка узлов обтравки: `re W n` ровно на предел сегментов, содержимое сжато
/// Flate — память прогона почти вся в узлах обтравки, и сверка памяти видит, входят
/// ли они в оценку.
#[test]
#[ignore]
fn recheck_clip_nodes_in_the_estimate() {
    let _serial = serial();
    let limit = ifpdf_content::Limits::default().segments;
    let content = repeat("0 0 1 1 re W n\n", limit);
    let outcome = run_page(&flate_page(&content, b"<<>>").bytes()).expect("Ok");
    assert_eq!(outcome.spent.segments, limit);
}

/// К Н5: `BT 7 Tr ET` × (2^20 + 1), содержимое сжато Flate: узел пустой текстовой
/// обтравки сегментов не несёт, узлы — в пределе отдельным счётом (до правки: `Ok`,
/// 139 байт на узел, без предела до 24 млн узлов на 256 МиБ распакованного).
#[test]
#[ignore]
fn recheck_empty_text_clips() {
    let _serial = serial();
    let limit = ifpdf_content::Limits::default().segments;
    let content = repeat("BT 7 Tr ET\n", limit + 1);
    limit_kind(
        &run_page(&flate_page(&content, b"<<>>").bytes()),
        "clip node",
    );
}

/// Н6: 10 000 шрифтов Type 3 с общим `/Encoding` из 999 990 элементов `/Differences`
/// и 10 000 — с общим `/FontMatrix` из 999 990 чисел: каждый общий массив обходится
/// один раз (до правки: обход на шрифт, около 1 мс).
#[test]
#[ignore]
fn recheck_type3_shared_differences_and_matrix() {
    let _serial = serial();
    let count = 10_000u32;
    let mut fonts = String::from("<</Font <<");
    let mut content = String::from("BT\n");
    let mut page = Page::new(b"", b"")
        .obj(
            9,
            &cat(&[
                b"<</Type /Encoding /Differences [0 ",
                &repeat("/g ", 999_989),
                b"]>>",
            ]),
        )
        .obj(10, b"<<>>")
        .obj(11, &cat(&[b"[", &repeat("0.001 ", 999_990), b"]"]));
    for index in 0..count {
        fonts.push_str(&format!(
            "/T{index} {} 0 R /U{index} {} 0 R ",
            100 + index,
            20_000 + index
        ));
        content.push_str(&format!("/T{index} 1 Tf /U{index} 1 Tf\n"));
        page = page
            .obj(
                100 + index,
                b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs 10 0 R /Encoding 9 0 R>>",
            )
            .obj(
                20_000 + index,
                b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix 11 0 R /CharProcs 10 0 R /Encoding 9 0 R>>",
            );
    }
    fonts.push_str(">>>>");
    content.push_str("ET\n");
    page.content = vec![content.into_bytes()];
    page.resources = fonts.into_bytes();
    let (outcome, seconds) = timed("recheck_type3_shared", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 3.0);
}

/// Н7: (`[999 990 единиц] 0 d q`) × 120, содержимое сжато Flate: пунктиры в стеках `q`
/// — в пределе, второе сохранение — `Limit` (до правки: 120 копий по 8 МБ при
/// распакованном 240 МБ и файле в сотни килобайт; сверка памяти ловит откат).
#[test]
#[ignore]
fn recheck_dash_saves() {
    let _serial = serial();
    let save = cat(&[b"[", &repeat("1 ", 999_990), b"] 0 d q\n"]);
    let page = flate_page(&save.repeat(120), b"<<>>");
    limit_kind(&run_page(&page.bytes()), "пунктиров");
}

/// Н7, состояния вызывающих потоков: цепочка из 120 форм, каждая ставит пунктир из
/// 999 990 единиц и зовёт следующую, содержимое сжато Flate: пунктиры ждущих
/// возврата состояний — в том же пределе, второй вход — `Limit` (без предела: 8 МБ на
/// уровень мимо оценки).
#[test]
#[ignore]
fn recheck_dashes_of_caller_frames() {
    let _serial = serial();
    let dash = cat(&[b"[", &repeat("1 ", 999_990), b"] 0 d "]);
    let count = 120u32;
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(b"/F0 Do", b"");
    for index in 0..count {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = cat(&[&dash, format!("/F{} Do", index + 1).as_bytes()]);
        page = page.obj(
            100 + index,
            &stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Filter /FlateDecode",
                &ifpdf_cos::testing::zlib(&body),
            ),
        );
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    limit_kind(&run_page(&page.bytes()), "пунктиров");
}

/// Сверка памяти: массив из 999 999 чисел перед неизвестным оператором, содержимое
/// сжато Flate. Операнды живут, пока оператор исполняется, и входят в оценку, хотя
/// после оператора стека уже нет.
#[test]
#[ignore]
fn recheck_live_operands_of_one_operator() {
    let _serial = serial();
    let content = cat(&[b"[", &repeat("1 ", 999_999), b"] Xyz\n"]);
    let outcome = run_page(&flate_page(&content, b"<<>>").bytes()).expect("Ok");
    assert_eq!(outcome.spent.operators, 1);
}

/// Н8: операнд рядом с самым большим допустимым массивом или словарём не сбрасывает
/// его: `d` с массивом из 999 999 чисел и фазой, `BDC` с тегом и словарём из 999 999
/// пар исполняются без поправок (до правки: класс 2 «элементов вместе», затем Г).
#[test]
#[ignore]
fn recheck_largest_operands_survive_their_neighbours() {
    let _serial = serial();
    let content = cat(&[b"[", &repeat("1 ", 999_999), b"] 0 d 0 0 m 10 10 l S\n"]);
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("d — Ok");
    assert!(outcome.repairs.is_empty(), "{:?}", outcome.repairs);
    let pairs: String = (0..999_999).map(|index| format!("/k{index} 1 ")).collect();
    let content = format!("/Span <<{pairs}>> BDC EMC\n").into_bytes();
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("BDC — Ok");
    assert!(outcome.repairs.is_empty(), "{:?}", outcome.repairs);
}

// ---- финальная перепроверка ревью диффа: Б1, Б2 ----

/// Б1: одно изображение с `/Filter` из 999 990 имён, `Do` × 10 000 (`run` и `inks`), и
/// то же через форму (`Do` формы × 100, в форме `Do` изображения × 100): признаки
/// фильтров — один раз на список, а не обход на каждый `Do` (до правки: 20,2 с,
/// 2 мс на оператор; сверка памяти не ловит — откат держит время).
#[test]
#[ignore]
fn final_image_filters_per_do() {
    let _serial = serial();
    let filter = cat(&[b"[", &repeat("/AHx ", 999_990), b"]"]);
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter 9 0 R",
        b"00>",
    );
    let direct = Page::new(&repeat("/I Do\n", 10_000), b"<</XObject <</I 10 0 R>>>>")
        .obj(9, &filter)
        .obj(10, &image);
    let ((run, inks), seconds) = timed("final_image_filters_direct", || {
        both(&direct.bytes(), Limits::default())
    });
    run.expect("run — Ok");
    inks.expect("inks — Ok");
    assert!(seconds < 2.0);
    let through_form = Page::new(&repeat("/F Do\n", 100), b"<</XObject <</F 11 0 R>>>>")
        .obj(9, &filter)
        .obj(10, &image)
        .obj(
            11,
            &form(
                &repeat("/I Do\n", 100),
                Some(b"<</XObject <</I 10 0 R>>>>"),
                b"",
            ),
        );
    let (outcome, seconds) = timed("final_image_filters_form", || {
        run_page(&through_form.bytes())
    });
    outcome.expect("Ok");
    assert!(seconds < 2.0);
}

/// Б2: цепочка из 100 шрифтов Type 3, глиф каждого открывает текстовый объект с одним
/// глифом обтравки (`BT 7 Tr … Tj`) и показывает глиф следующего: кусок глифов
/// обтравки растёт обычным `push` (до правки: по 7 МБ ёмкости на уровень, 700 МБ при
/// оценке в мегабайты — ловит сверка памяти).
#[test]
#[ignore]
fn final_nested_clip_text_objects() {
    let _serial = serial();
    let count = 100u32;
    let mut fonts = String::from("<</Font <<");
    let mut page = Page::new(b"BT 7 Tr /T0 10 Tf (a) Tj ET", b"");
    for index in 0..count {
        fonts.push_str(&format!("/T{index} {} 0 R ", 2000 + index));
        page = page.obj(2000 + index, &type3_font(3000 + index));
        let body = if index + 1 < count {
            format!("1000 0 d0 BT 7 Tr /T{} 1 Tf (a) Tj ET", index + 1)
        } else {
            "1000 0 d0".to_string()
        };
        page = page.obj(3000 + index, &stream(b"", body.as_bytes()));
    }
    fonts.push_str(">>>>");
    page.resources = fonts.into_bytes();
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert_eq!(outcome.spent.glyphs, u64::from(count));
}

/// Сверка памяти на корпусе стенда (вне git): все страницы файлов списка, `run` и
/// `inks`. Имена файлов и итоги — только в stderr.
#[test]
#[ignore]
fn corpus_memory() {
    let _serial = serial();
    let list = main_checkout().join("corpus-private/s112/stand_list.txt");
    let Ok(text) = std::fs::read_to_string(&list) else {
        eprintln!("corpus_memory: нет {} — пропуск", list.display());
        return;
    };
    let mut pages = 0usize;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let path = line.split_once('\t').map_or(line, |(path, _)| path);
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let size = bytes.len();
        let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
            continue;
        };
        let Ok(read) = Interpreter::new(&doc, Options::default()) else {
            continue;
        };
        let interpreter = read.value;
        for number in 1..=doc.page_count() {
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            let _ = measured(&page, &interpreter, size, false);
            let _ = measured(&page, &interpreter, size, true);
            pages += 1;
        }
    }
    eprintln!("corpus_memory: страниц {pages}");
}

// ---- изображения (S1-17) ----

/// `/Alternates` по ссылке на 10^5 записей без `/DefaultForPrinting true` и `Do` × 10^4:
/// массив обходится один раз за прогон, а не на каждый `Do` (ревью безопасности
/// b667f98). Время 10^4 вызовов — того же порядка, что одного: обход на каждый `Do`
/// стоил бы 10^9 шагов. Работа обхода списана в `Spent::items` один раз.
#[test]
#[ignore]
fn shared_alternates_called_many_times() {
    let _serial = serial();
    let alternates = format!(
        "[{}]",
        "<</Image 12 0 R /DefaultForPrinting false>> ".repeat(100_000)
    );
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Alternates 13 0 R",
        b"\x80",
    );
    let other = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        b"\x00",
    );
    let page = |calls: usize| {
        Page::new(&repeat("/Im1 Do ", calls), b"<</XObject <</Im1 11 0 R>>>>")
            .obj(11, &image)
            .obj(12, &other)
            .obj(13, alternates.as_bytes())
            .bytes()
    };
    let timed = |bytes: &[u8]| {
        let start = std::time::Instant::now();
        let outcome = run_page(bytes).expect("Ok");
        (start.elapsed(), outcome)
    };
    let (one, single) = timed(&page(1));
    let (many, outcome) = timed(&page(10_000));
    assert!(
        many < one * 20 + std::time::Duration::from_secs(1),
        "1 Do — {one:?}, 10^4 Do — {many:?}"
    );
    // Обход — по разу: работа элементов почти не растёт с числом вызовов.
    assert!(
        outcome.spent.items < single.spent.items + 100_000,
        "{:?} против {:?}",
        outcome.spent,
        single.spent
    );
}

// ---- S1-73 П1: начало ячейки узора ----

/// Новая бомба 1 (бриф S1-73 П1, Б5): 10 000 вызовов одной формы с узором в своих
/// ресурсах, у каждого вызова свой цвет на `Do`. Ключ ячейки — по её началу, значений
/// цвета в нём нет: `inks` пропускает повторы.
#[test]
#[ignore]
fn form_with_pattern_called_with_10000_colors() {
    let _serial = serial();
    let calls: String = (0..10_000)
        .map(|i| format!("{} 0 0 0 k /F Do\n", i as f64 / 10_000.0))
        .collect();
    let page = Page::new(calls.as_bytes(), b"<</XObject <</F 10 0 R>>>>")
        .obj(
            10,
            &form(
                b"/Pattern cs /P scn 0 0 100 100 re f",
                Some(b"<</Pattern <</P 11 0 R>>>>"),
                b"",
            ),
        )
        .obj(
            11,
            &stream(
                b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
                b"0 0 10 10 re f",
            ),
        );
    // Время `run` и `inks` (пропуск повторов) — порознь (ревью диффа П1, находка 7).
    let bytes = page.bytes();
    let doc = document(bytes.clone(), Limits::default());
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    let started = std::time::Instant::now();
    let run = measured(&page, &interpreter, bytes.len(), false);
    let run_time = started.elapsed();
    let started = std::time::Instant::now();
    let inks = measured(&page, &interpreter, bytes.len(), true);
    eprintln!(
        "10 000 цветов: run {run_time:?}, inks (пропуск повторов) {:?}",
        started.elapsed()
    );
    let run = run.expect("run — Ok");
    let inks = inks.expect("inks — Ok");
    // Страница — 20 000 операторов; `inks` исполняет форму и ячейку один раз, `run` — каждый
    // раз.
    eprintln!(
        "операторы: run {}, inks {}",
        run.spent.operators, inks.spent.operators
    );
    assert!(
        inks.spent.operators < 20_100 && run.spent.operators > 20_000 + 10_000 * 5,
        "inks {:?}, run {:?}",
        inks.spent,
        run.spent
    );
}

/// Цепочка из `k` форм: форма `i` ставит свой узор и зовёт форму `i + 1`, ячейка узора
/// без своего цвета рисует унаследованным цветом-узором (бриф S1-73 П1, Т6). `cycle` —
/// ячейка ставит свой же узор через форму: починка, не предел.
fn pattern_chain(k: u32, cycle: bool) -> Vec<u8> {
    let mut page = Page::new(b"1 0 0 0 k /F Do", b"<</XObject <</F 1000 0 R>>>>");
    for i in 0..k {
        let next = if i + 1 < k {
            format!(" /XObject <</F {} 0 R /C 3000 0 R>>", 1001 + i)
        } else {
            String::new()
        };
        let body = if i + 1 < k {
            "/Pattern cs /P scn 0 0 100 100 re f /F Do"
        } else {
            "/Pattern cs /P scn 0 0 100 100 re f"
        };
        page = page.obj(
            1000 + i,
            &form(
                body.as_bytes(),
                Some(format!("<</Pattern <</P {} 0 R>>{next}>>", 2000 + i).as_bytes()),
                b"",
            ),
        );
        let cell: &[u8] = if cycle {
            b"0 0 5 5 re f /C Do"
        } else {
            b"0 0 5 5 re f"
        };
        let res = if cycle {
            format!(
                "<</Pattern <</P {} 0 R>> /XObject <</C 3000 0 R>>>>",
                2000 + i
            )
        } else {
            "<<>>".into()
        };
        page = page.obj(
            2000 + i,
            &stream(
                format!(
                    "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                     /YStep 10 /Resources {res}"
                )
                .as_bytes(),
                cell,
            ),
        );
    }
    // Форма C ставит узор первой формы (объект 2000): в его ячейке — цикл через форму.
    page = page.obj(
        3000,
        &form(
            b"/Pattern cs /P scn 0 0 5 5 re f",
            Some(b"<</Pattern <</P 2000 0 R>>>>"),
            b"",
        ),
    );
    page.bytes()
}

/// Новая бомба 2 (бриф S1-73 П1, Б5): цепочки 300 и 600 форм с унаследованным
/// цветом-узором; вариант с циклом через форму — 100 форм: работа `run` растёт как куб
/// длины (300 — около 20 с в release, `measurements.md`), её держит предел операторов.
/// `run` у 600 — предел вложенности; `inks` пропускает повторы ячеек и глубоко не уходит.
#[test]
#[ignore]
fn chains_of_inherited_pattern_colors() {
    let _serial = serial();
    for (k, cycle) in [(300, false), (100, true), (600, false)] {
        let started = std::time::Instant::now();
        let (run, inks) = both(&pattern_chain(k, cycle), Limits::default());
        eprintln!("цепочка {k}, цикл {cycle}: {:?}", started.elapsed());
        if k < 600 {
            assert!(run.is_ok(), "{run:?}");
        } else {
            limit_kind(&run, "вложенности");
        }
        assert!(inks.is_ok(), "{inks:?}");
        if cycle {
            let run = run.expect("цикл — Ok");
            assert!(run.repairs.iter().any(|w| w.text.contains("pattern loop")));
        }
    }
}

/// Main checkout: the parent of `git rev-parse --path-format=absolute --git-common-dir`
/// (S1-82: the corpus is read from `<main checkout>/corpus-private`).
fn main_checkout() -> std::path::PathBuf {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("git rev-parse");
    let common = std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    common
        .parent()
        .expect("git common dir has a parent")
        .to_path_buf()
}

/// Б5 брифа S1-73 П2: 10 000 глифов `Tr` 2 с обводкой узором-плиткой — по стандарту ячейка
/// обводки на глиф (Т3). `run` и `inks` — `Ok`, глифов 10 000 (`Sink::tiles` по умолчанию
/// `None`: ячейка — одно исполнение, предел плиток не срабатывает).
#[test]
fn ten_thousand_glyphs_with_tiling_stroke_cells() {
    let _serial = serial();
    let content = format!(
        "/Pattern CS /P SCN BT /F 10 Tf 2 Tr 10 10 Td ({}) Tj ET",
        "A".repeat(10_000)
    );
    let bytes = Page::new(
        content.as_bytes(),
        b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 65 \
          /LastChar 65 /Widths [500] /FontDescriptor 30 0 R>>>> /Pattern <</P 11 0 R>>>>",
    )
    .obj(
        30,
        b"<</Type /FontDescriptor /FontName /X /Flags 32 /FontBBox [0 0 1000 1000] \
          /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80>>",
    )
    .obj(
        11,
        &stream(
            b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
              /YStep 10 /Resources <<>>",
            b"0 0 5 5 re f",
        ),
    )
    .bytes();
    let (run, inks) = both(&bytes, Limits::default());
    for (name, outcome) in [("run", run), ("inks", inks)] {
        let outcome = outcome.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(outcome.spent.glyphs, 10_000, "{name}");
        if name == "run" {
            // `Tr` 2 with a tiling stroke: one stroke cell per glyph, each runs `re` and `f`.
            assert!(
                outcome.spent.operators >= 2 * 10_000,
                "run: {:?}",
                outcome.spent
            );
        }
    }
}
