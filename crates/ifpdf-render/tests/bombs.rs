//! A5: пределы, бомбы, сверка памяти (бриф S1-14). `#[ignore]`, release, по одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test bombs -- --ignored --test-threads=1
//! ```
//!
//! Счётный распределитель — только в этом бинарнике: `realloc` считается как
//! `alloc(new)`, затем `dealloc(old)` (строка О1 финальной перепроверки S1-12). Каждый
//! рендер проверяет пик: у `Ok` — не больше K × (`Spent::memory` + `content.memory` +
//! `content.decoded`) + C; у отказа до выделения плоскостей — не больше K ×
//! (`content.memory` + `content.decoded`) + C, плоскостей не было (`pixels` = 0).
//!
//! Пик RSS — снаружи: `/usr/bin/time -l <бинарник> --ignored --exact <тест>`.
#![allow(unsafe_code)]

#[path = "text/bombfonts.rs"]
mod bombfonts;
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Spent, render_measured};

/// Множитель и запас формулы пика (бриф A5; начальные, как у S1-12).
const K: u64 = 3;
const C: u64 = 16 << 20;

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(size: usize) {
    let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: каждый вызов передаётся системному распределителю как есть; счётчики — атомарные.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: тот же `layout`, что у вызывающего.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: тот же `layout`, что у вызывающего.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` выделен этим же распределителем с этим `layout`.
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` и `layout` — от этого распределителя; новый размер не 0.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            grow(new_size);
            CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Бомбы — по одной: счётчик пика общий.
static SERIAL: Mutex<()> = Mutex::new(());

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    /// Пик сверх памяти до рендера, байт.
    peak: u64,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    run_doc(&open(bytes), options)
}

fn run_doc(doc: &ifpdf_model::Document, options: &Options) -> Run {
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent, content) = render_measured(doc, &page, options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    Run {
        result,
        spent,
        content,
        peak,
    }
}

/// Пик в формуле: с плоскостями — у `Ok`, без них — у отказа до выделения.
fn check_peak(name: &str, run: &Run, planes: bool) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = if planes {
        K * (run.spent.memory + content) + C
    } else {
        K * content + C
    };
    eprintln!(
        "{name}: пик {} МиБ, оценка рендера {} МиБ, интерпретатор {} МиБ, граница {} МиБ",
        run.peak >> 20,
        run.spent.memory >> 20,
        content >> 20,
        bound >> 20
    );
    assert!(run.peak <= bound, "{name}: пик {} > {bound}", run.peak);
}

fn limit(run: &Run) -> (&'static str, u64, u64) {
    match &run.result {
        Err(Error::Limit { what, need, limit }) => (what, *need, *limit),
        Err(e) => panic!("ждали render.limit, вышло {e}"),
        Ok(_) => panic!("ждали render.limit, вышло Ok"),
    }
}

/// Отказ до выделения: плоскостей не было.
fn before_planes(name: &str, run: &Run) {
    assert_eq!(run.spent.pixels, 0, "{name}");
    check_peak(name, run, false);
}

fn page(media: &str, content: &str) -> Vec<u8> {
    Pdf::new(media, content).bytes()
}

#[test]
#[ignore]
fn media_14400_at_600_is_memory_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 0 14400 14400", "0 g 0 0 14400 14400 re f"),
        &Options::new(600),
    );
    let (what, need, _) = limit(&r);
    assert_eq!(what, "memory");
    assert_eq!(need, 4 * 120_000 * 120_000);
    before_planes("14400 pt, 600 dpi", &r);
}

#[test]
#[ignore]
fn wide_page_beyond_gs_is_ok_with_warning() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 0 524293 10", "0 g 0 0 524293 10 re f"),
        &Options::new(72),
    );
    let rendered = r.result.as_ref().unwrap();
    assert_eq!(
        (rendered.plates.width, rendered.plates.height),
        (524_293, 10)
    );
    assert!(rendered.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
    check_peak("524 293 × 10 pt", &r, true);
}

#[test]
#[ignore]
fn page_wider_than_frame_is_size_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 0 1100000 10", "0 g 0 0 1100000 10 re f"),
        &Options::new(600),
    );
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "size");
    assert!(need > limit);
    before_planes("1 100 000 × 10 pt, 600 dpi", &r);
}

const A0: &str = "0 0 2383.94 3370.39";

fn a0_content() -> String {
    let mut s = String::from("0 0 0 1 k ");
    for i in 0..200 {
        let x = 10 + (i * 37) % 2300;
        let y = 10 + (i * 53) % 3300;
        s.push_str(&format!(
            "{x} {y} m {} {} l {} {} l h f ",
            x + 300,
            y + 40,
            x + 90,
            y + 500
        ));
    }
    s
}

#[test]
#[ignore]
fn a0_at_300_eight_bits_in_768_mib() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = Options::new(300);
    o.limits.memory = 768 << 20;
    let r = run(&page(A0, &a0_content()), &o);
    let rendered = r.result.as_ref().unwrap();
    assert_eq!(
        (rendered.plates.width, rendered.plates.height),
        (9933, 14043)
    );
    check_peak("A0, 300 dpi, 8 бит", &r, true);
}

#[test]
#[ignore]
fn a0_at_300_sixteen_bits_is_memory_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = Options::new(300);
    o.limits.memory = 768 << 20;
    o.bits = Bits::Sixteen;
    let r = run(&page(A0, &a0_content()), &o);
    assert_eq!(limit(&r).0, "memory");
    before_planes("A0, 300 dpi, 16 бит", &r);
}

const NARROW: &str = "0 0 10 3370.39";

#[test]
#[ignore]
fn curves_through_height_are_edge_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = String::from("/F gs 0 g 0 0 m ");
    for i in 0..1 << 16 {
        let y = if i % 2 == 0 { 3370 } else { 0 };
        s.push_str(&format!("10 {} 0 {} 10 {y} c ", 3370 - y, y));
    }
    s.push('f');
    let mut pdf = Pdf::new(NARROW, &s);
    pdf.resources = "/ExtGState << /F << /FL 0.2 >> >>".into();
    let r = run(&pdf.bytes(), &Options::new(600));
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "edges");
    assert!(need > limit);
    check_peak("2^16 кривых", &r, true);
}

#[test]
#[ignore]
fn polyline_through_height_is_record_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = String::from("0 g 0 0 m ");
    for i in 0..1 << 12 {
        let y = if i % 2 == 0 { 3370 } else { 0 };
        s.push_str(&format!("{} {y} l ", (i % 10) as f64 + 0.5));
    }
    s.push('f');
    let r = run(&page(NARROW, &s), &Options::new(600));
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "records");
    assert!(need > 100_000_000 && need > limit);
    check_peak("2^12 отрезков", &r, true);
}

#[test]
#[ignore]
fn many_clip_nodes_hit_pixel_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = String::from("0 g ");
    for i in 0..1 << 16 {
        let x = (i % 97) as f64 / 7.0;
        s.push_str(&format!(
            "q {x} {} 50 50 re W n 0 0 100 100 re f Q ",
            (i % 89) as f64 / 5.0
        ));
    }
    let mut o = Options::new(72);
    o.limits.pixels = 100_000_000;
    let r = run(&page("0 0 100 100", &s), &o);
    assert_eq!(limit(&r).0, "pixels");
    // Кеш обтравки в пределе: оценка — плоскости и не больше бюджета кеша.
    assert!(r.spent.memory < (100 << 20), "{}", r.spent.memory);
    check_peak("2^16 узлов обтравки", &r, true);
}

#[test]
#[ignore]
fn form_bbox_repeated_keeps_cache_small() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut pdf = Pdf::new("0 0 100 100", &"/F Do ".repeat(1_000_000));
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [10.5 10.5 40.25 60.75]",
        b"0 g 0 0 100 100 re f",
    )];
    let r = run(&pdf.bytes(), &Options::new(72));
    match &r.result {
        Ok(_) => {}
        Err(Error::Pdf(e)) if e.kind == ifpdf_model::ErrorKind::Limit => {}
        Err(e) => panic!("ждали Ok или предел операторов, вышло {e}"),
    }
    assert!(r.spent.memory < (100 << 20), "{}", r.spent.memory);
    check_peak("форма × 10^6", &r, r.result.is_ok());
}

#[test]
#[ignore]
fn million_fills_hit_pixel_limit_deterministically() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = page("0 0 100 100", &"0 0 100 100 re f ".repeat(1_000_000));
    let mut o = Options::new(72);
    o.limits.pixels = 100_000_000;
    let a = run(&bytes, &o);
    let b = run(&bytes, &o);
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent.pixels, b.spent.pixels);
    assert_eq!(limit(&a), limit(&b));
    check_peak("10^6 заливок", &a, true);
}

/// Огромная CTM — вся страница и `pdf.gs_limit` (Р4); вырожденная — по замеру
/// (`measurements.md`, раздел 4: zero1, zero3).
#[test]
#[ignore]
fn huge_and_zero_ctm() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let c = "1000000000 0 0 1000000000 0 0 cm ";
    let huge = format!("0 g {c}{c}{c}{c}-1 -1 m 1 -1 l 0 1 l h f");
    let r = run(&page("0 0 100 100", &huge), &Options::new(72));
    let rendered = r.result.as_ref().unwrap();
    assert_eq!(rendered.spent.pixels, 100 * 100);
    assert!(rendered.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
    check_peak("CTM 10^36", &r, true);
    let zero = run(
        &page("0 0 60 60", "0 g 0 0 0 0 0 0 cm 0 0 10 10 re f"),
        &Options::new(72),
    );
    assert_eq!(zero.result.unwrap().spent.pixels, 0);
    let point = run(
        &page("0 0 60 60", "0 g 0 0 0 0 30.5 30.5 cm 0 0 10 10 re f"),
        &Options::new(72),
    );
    let point = point.result.unwrap();
    assert_eq!(point.spent.pixels, 1);
    let ifpdf_render::Samples::U8(k) = &point.plates.planes[3].samples else {
        panic!("8 бит")
    };
    assert_eq!(k[29 * 60 + 30], 255);
}

/// Отказ `NotReady` на странице, чьи плоскости заняли бы ≈ 10 ГБ: отказ до выделения,
/// пик — в формуле без плоскостей (бриф A2, «Отказ `NotReady`»).
#[test]
#[ignore]
fn not_ready_before_planes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 0 6000 6000", "1 0 0 rg 0 0 10 10 re f 2 w 0 0 m 9 9 l S"),
        &Options::new(600),
    );
    let Err(Error::NotReady(missing)) = &r.result else {
        panic!("ждали NotReady")
    };
    assert!(!missing.is_empty());
    before_planes("NotReady, 6000 pt, 600 dpi", &r);
}

// ---------- S1-15: пределы перевода цвета (бриф A5, Р14) ----------

/// Пик в формуле с распакованным переводом цвета: у `Ok` — K × (`Spent::memory` (в нём
/// кеши цвета) + интерпретатор + распаковано цветом) + C; у отказа до плоскостей — без
/// `Spent::memory`.
fn check_color_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = K * (run.spent.memory + content + run.spent.color.decoded) + C;
    eprintln!(
        "{name}: пик {} МиБ, оценка рендера {} МиБ (кеши цвета {} КиБ), распаковано цветом {} \
         КиБ, граница {} МиБ",
        run.peak >> 20,
        run.spent.memory >> 20,
        run.spent.color.memory >> 10,
        run.spent.color.decoded >> 10,
        bound >> 20
    );
    assert!(run.peak <= bound, "{name}: пик {} > {bound}", run.peak);
}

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

/// Страница 10 × 10 pt с ресурсом `/X` = `space` и объектами с номера 5.
fn color_page(content: &str, space: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 10 10", content);
    pdf.resources = format!("/ColorSpace << /X {space} >>");
    pdf.objects = objects;
    pdf.bytes()
}

/// Заливки `/X` тонами (k + 1)/(n + 1), k = 0…n − 1: все тона разные.
fn tone_fills(n: usize) -> String {
    (0..n)
        .map(|k| format!("{:.7} scn 0 0 1 1 re f ", (k + 1) as f64 / (n + 1) as f64))
        .fold(String::from("/X cs "), |mut s, f| {
            s.push_str(&f);
            s
        })
}

/// 10⁵ разных ICCBased (свой байт в строке `desc` у sGrey-v4), рисования по кругу:
/// 129-я сборка связи — `Limit links` (Р14: связь файла — одна на байты профиля и
/// намерение); кеш цвета — в пределе `cache`.
#[test]
#[ignore]
fn distinct_profiles_hit_links() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let n = 100_000usize;
    let mut pdf = Pdf::new("0 0 10 10", "");
    let mut spaces = String::new();
    let mut content = String::new();
    for i in 1..=n {
        // Строка «sGry» тега `desc` (mluc, UTF-16BE) — с 220-го байта: старшие байты
        // трёх знаков — номер профиля.
        let mut profile = GREY.to_vec();
        profile[220] = (i >> 16) as u8;
        profile[222] = (i >> 8) as u8;
        profile[224] = i as u8;
        pdf.objects.push(stream("/N 1", &profile));
        spaces.push_str(&format!("/C{i} [/ICCBased {} 0 R] ", 4 + i));
        content.push_str(&format!("/C{i} cs 0.5 sc 0 0 1 1 re f "));
    }
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    pdf.content = content.into_bytes();
    // 10⁵ потоков больше предела записей xref по умолчанию (10⁵ с объектами 0…4).
    let limits = ifpdf_model::Limits {
        entries: 2 * n,
        ..Default::default()
    };
    let doc = ifpdf_model::Document::open(ifpdf_model::Bytes::from(pdf.bytes()), &limits)
        .expect("файл открывается");
    let r = run_doc(&doc, &Options::new(72));
    assert_eq!(limit(&r), ("links", 129, 128));
    assert_eq!(r.spent.color.links, 128);
    let cache = Options::default().color.cache as u64;
    assert!(r.spent.color.memory <= cache, "{}", r.spent.color.memory);
    check_color_peak("10⁵ ICCBased", &r);
    eprintln!("10⁵ ICCBased: {:?}", start.elapsed());
}

/// Профиль ICCBased ровно на `profile_bytes` (64 МиБ) — не предел (нули — битый
/// профиль: жалоба gs, отказ); на 64 МиБ + 1 байт — `Limit profile_bytes` до lcms.
#[test]
#[ignore]
fn profile_beyond_profile_bytes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let limit_bytes = Options::default().color.profile_bytes;
    for size in [limit_bytes, limit_bytes + 1] {
        let start = std::time::Instant::now();
        let bytes = color_page(
            "/X cs 0.5 sc 0 0 10 10 re f",
            "[/ICCBased 5 0 R]",
            vec![stream("/N 1", &vec![0u8; size])],
        );
        let r = run(&bytes, &Options::new(72));
        if size > limit_bytes {
            assert_eq!(
                limit(&r),
                ("profile_bytes", size as u64, limit_bytes as u64)
            );
        } else {
            let Err(Error::NotReady(missing)) = &r.result else {
                panic!(
                    "ждали отказ по жалобе gs, вышло {:?}",
                    r.result.as_ref().err()
                )
            };
            assert!(!missing.is_empty());
        }
        assert!(r.spent.color.decoded <= limit_bytes as u64 + 1);
        check_color_peak(&format!("профиль {size} байт"), &r);
        eprintln!("профиль {size} байт: {:?}", start.elapsed());
    }
}

/// ICCBased — Flate-бомба на 1 ГиБ нулей: `Limit`, распаковано не больше
/// `profile_bytes` + 1.
#[test]
#[ignore]
fn profile_flate_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let (data, total) = zlib_zeros(4_161_790);
    assert!(total >= (1 << 30) - 258);
    let bytes = color_page(
        "/X cs 0.5 sc 0 0 10 10 re f",
        "[/ICCBased 5 0 R]",
        vec![stream("/N 1 /Filter /FlateDecode", &data)],
    );
    let r = run(&bytes, &Options::new(72));
    let profile_bytes = Options::default().color.profile_bytes as u64;
    assert_eq!(limit(&r).0, "profile_bytes");
    assert!(r.spent.color.decoded <= profile_bytes + 1);
    check_color_peak("ICCBased, Flate 1 ГиБ", &r);
    eprintln!("ICCBased, Flate 1 ГиБ: {:?}", start.elapsed());
}

/// Тип 4 из 10⁶ операторов, 10⁵ рисований разными тонами (Separation `/Non` — через
/// запасное): `Limit function_ops` до вычисления — на первом рисовании, чья оценка не
/// входит в остаток.
#[test]
#[ignore]
fn calculator_million_operators() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let mut program = String::from("{ ");
    program.push_str(&"dup pop ".repeat(499_998));
    program.push_str("0 0 0 }");
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let bytes = color_page(
        &tone_fills(100_000),
        "[/Separation /Non /DeviceCMYK 5 0 R]",
        vec![function],
    );
    let r = run(&bytes, &means(72));
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "function_ops");
    // Оценка функции — число операторов: 2 · 499 998 + 3.
    let cost = 2 * 499_998 + 3;
    assert_eq!(need, (limit / cost + 1) * cost);
    assert_eq!(r.spent.color.function_ops, limit / cost * cost);
    check_color_peak("тип 4, 10⁶ операторов", &r);
    eprintln!(
        "тип 4, 10⁶ операторов: {:?}, рисований до предела {}",
        start.elapsed(),
        limit / cost
    );
}

/// Indexed с таблицей-потоком на 256 МиБ нулей (Flate): `Ok`, взято (hival + 1)·m =
/// 1 024 байт (Р8, замер В5: лишнее не действует), распаковано не больше их и запаса
/// бюджета (`DECODE_SLACK` у `ifpdf-color`, 64 КиБ: распаковка `ifpdf-cos` идёт порциями
/// до 8 КиБ и прерывается только ошибкой бюджета).
#[test]
#[ignore]
fn indexed_lookup_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let (data, total) = zlib_zeros(1_040_447);
    assert!(total >= (256 << 20) - 258);
    let bytes = color_page(
        "/X cs 7 sc 0 0 10 10 re f",
        "[/Indexed /DeviceCMYK 255 5 0 R]",
        vec![stream("/Filter /FlateDecode", &data)],
    );
    let r = run(&bytes, &Options::new(72));
    let rendered = r.result.as_ref().expect("Ok");
    let decoded = rendered.spent.color.decoded;
    assert!(
        (256 * 4..=256 * 4 + (64 << 10)).contains(&decoded),
        "{decoded}"
    );
    assert!(rendered.plates.planes.iter().all(|p| match &p.samples {
        ifpdf_render::Samples::U8(v) => v.iter().all(|&x| x == 0),
        ifpdf_render::Samples::U16(v) => v.iter().all(|&x| x == 0),
    }));
    check_color_peak("Indexed, таблица 256 МиБ", &r);
    eprintln!("Indexed, таблица 256 МиБ: {:?}", start.elapsed());
}

/// Функция, разобранная больше предела `cache` (1 МиБ): тип 0 на 1 МиБ отсчётов —
/// `Limit cache`, а не разбор на каждом рисовании.
#[test]
#[ignore]
fn function_beyond_cache() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (data, total) = zlib_zeros(4_065);
    assert!(total >= 1 << 20);
    let function = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [131072] \
         /BitsPerSample 16 /Filter /FlateDecode",
        &data,
    );
    let bytes = color_page(
        &tone_fills(3),
        "[/Separation /Non /DeviceCMYK 5 0 R]",
        vec![function],
    );
    let mut o = means(72);
    o.color.cache = 1 << 20;
    let r = run(&bytes, &o);
    let (what, need, limit) = limit(&r);
    assert_eq!((what, limit), ("cache", 1 << 20));
    assert!(need > 1 << 20);
    check_color_peak("функция больше cache", &r);
}

/// Страница A4 с `n` плашками Separation в ресурсах, `used` из них зарегистрированы
/// (`cs` и заливка); `all` — ещё и `All`.
fn spots_page(n: usize, used: usize, all: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 595.28 841.89", "");
    let mut spaces = String::new();
    let mut content = String::new();
    for i in 0..n {
        spaces.push_str(&format!("/S{i} [/Separation /Spot{i} /DeviceCMYK 5 0 R] "));
        if i < used {
            content.push_str(&format!("/S{i} cs 0.5 scn {} 10 20 20 re f ", 10 + 25 * i));
        }
    }
    if all {
        spaces.push_str("/SAll [/Separation /All /DeviceCMYK 5 0 R] ");
        content.push_str("/SAll cs 0.3 scn 300 300 100 100 re f ");
    }
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    pdf.content = content.into_bytes();
    pdf.objects =
        vec![b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>".to_vec()];
    pdf.bytes()
}

/// A4 при 600 dpi, 16 бит, 64 плашки: плоскости 4 + 64 по W·H·2 байт (≈ 4,7 ГБ) —
/// `Limit memory` до выделения.
#[test]
#[ignore]
fn a4_600_sixteen_bits_64_spots_is_memory_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = Options::new(600);
    o.bits = Bits::Sixteen;
    let r = run(&spots_page(64, 64, false), &o);
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "memory");
    assert!(need > limit && need % (2 * 68) == 0, "{need}");
    eprintln!("A4, 600 dpi, 16 бит, 64 плашки: нужно {need} байт");
    before_planes("A4, 600 dpi, 16 бит, 64 плашки", &r);
}

/// 65 плашек: `Limit spots` (64) до выделения плоскостей.
#[test]
#[ignore]
fn sixty_five_spots_is_spots_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(&spots_page(65, 65, false), &Options::new(72));
    assert_eq!(limit(&r), ("spots", 65, 64));
    before_planes("65 плашек", &r);
}

/// `All` и 60 имён в ресурсах при 5 зарегистрированных плашках, A4 при 600 dpi, 16 бит:
/// свободные места (55) — один общий буфер; `Ok` в пределе `memory`: плоскости 4 + 5 +
/// общий буфер.
#[test]
#[ignore]
fn all_with_sixty_names_shares_one_buffer() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let mut o = Options::new(600);
    o.bits = Bits::Sixteen;
    let r = run(&spots_page(60, 5, true), &o);
    let rendered = r.result.as_ref().expect("Ok");
    let plates = &rendered.plates;
    assert_eq!((plates.capacity, plates.free), (60, 55));
    assert_eq!(plates.planes.len(), 9);
    assert!(plates.shared.is_some());
    let pixels = u64::from(plates.width) * u64::from(plates.height);
    assert!(rendered.spent.memory >= pixels * 2 * 10);
    assert!(rendered.spent.memory <= o.limits.memory);
    check_color_peak("All и 60 имён, A4, 600 dpi, 16 бит", &r);
    eprintln!("All и 60 имён, A4, 600 dpi, 16 бит: {:?}", start.elapsed());
}

/// 10⁶ рисований разными DeviceRGB: кеш результата — последний цвет на пространство,
/// память кешей та же, что у 10³ рисований.
#[test]
#[ignore]
fn million_rgb_fills_keep_cache_small() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let fills = |n: usize| -> Vec<u8> {
        let mut s = String::new();
        for k in 0..n {
            let r = (k % 1000) as f64 / 1000.0;
            let g = (k / 1000 % 1000) as f64 / 1000.0;
            s.push_str(&format!("{r:.3} {g:.3} 0.5 rg 0 0 1 1 re f "));
        }
        page("0 0 10 10", &s)
    };
    let small = run(&fills(1_000), &Options::new(72));
    let start = std::time::Instant::now();
    let big = run(&fills(1_000_000), &Options::new(72));
    let elapsed = start.elapsed();
    let rendered = big.result.as_ref().expect("Ok");
    let small_memory = small.result.as_ref().expect("Ok").spent.color.memory;
    assert_eq!(rendered.spent.color.memory, small_memory);
    check_color_peak("10⁶ заливок RGB", &big);
    eprintln!("10⁶ заливок RGB: {elapsed:?}, кеши цвета {small_memory} байт");
}

/// Текстовая обтравка из 2^20 «H» (бриф A8, «`Tr 7` с 2^20 глифами»; ревью диффа шага 4,
/// Н1): путь обтравки копится до пределов `edges` и памяти рендера — `Limit` до растра
/// обтравки; пик распределителя — не больше 600 МиБ (короткое повторное ревью, Н1; пик
/// RSS — снаружи, `result.draft.md`).
#[test]
#[ignore]
fn text_clip_of_million_glyphs_is_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 2^20 − 8 глифов: с прямоугольником заливки — в пределе сегментов интерпретатора.
    let glyphs = "H".repeat((1 << 20) - 8);
    let content = format!("BT /F1 1 Tf 7 Tr ({glyphs}) Tj ET 0 0 595 842 re f");
    let mut pdf = Pdf::new("0 0 595 842", &content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    let r = run(&pdf.bytes(), &Options::new(72));
    eprintln!(
        "обтравка 2^20 «H»: {:?}, пик {} МиБ",
        r.result.as_ref().err(),
        r.peak >> 20
    );
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "edges");
    assert!(need > limit, "{need} ≤ {limit}");
    assert!(r.peak <= 600 << 20, "пик {} МиБ", r.peak >> 20);
}

/// Текстовая обтравка глифами из [`DOTS`] одноточечных контуров (короткое повторное
/// ревью, Н1): подпуть на каждый сегмент; больше 2^22 сегментов — `Limit` `edges` по ходу,
/// до растра, пик распределителя не больше 600 МиБ.
#[test]
#[ignore]
fn text_clip_of_dot_glyphs_is_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = (1 << 22) / DOTS + 1;
    let glyphs = "A".repeat(n as usize);
    let content = format!("BT /F1 100 Tf 7 Tr ({glyphs}) Tj ET 0 0 595 842 re f");
    let r = run(
        &dots_pdf("0 0 595 842", &content).bytes(),
        &Options::new(72),
    );
    eprintln!(
        "обтравка точками: {:?}, пик {} МиБ",
        r.result.as_ref().err(),
        r.peak >> 20
    );
    let (what, need, limit) = limit(&r);
    // Предел — по сегментам пути до растра: все n глифов по `DOTS` сегментов.
    assert_eq!((what, need, limit), ("edges", n * DOTS, 1 << 22));
    assert!(r.peak <= 600 << 20, "пик {} МиБ", r.peak >> 20);
}

/// Пустые текстовые обтравки (ревью безопасности шага 5 S1-18): 2 × 10⁶ объектов
/// `q BT 7 Tr ET … f Q` (без глифов — запись чтения) и `q BT … 7 Tr( )Tj ET … f Q` (глиф
/// без контура — запись рендера; область обтравки считается у заливки под ней). Обтравки нет (ISO 32000-1 §9.3.6), `pdf.by_standard` — одна
/// на страницу: пик в формуле, время — секунды. Откат «запись на каждую обтравку» —
/// пик выше формулы.
#[test]
#[ignore]
fn empty_text_clips_say_once() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 1_000_000;
    // Область обтравки считается у рисования под ней: в каждом `q … Q` — заливка.
    let content = "q BT 7 Tr ET 0 0 1 1 re f Q q BT/F1 9 Tf 7 Tr( )Tj ET 0 0 1 1 re f Q ".repeat(n)
        + "0 0 0 1 k 0 0 595 842 re f";
    let mut pdf = Pdf::new("0 0 595 842", &content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(72));
    let took = start.elapsed();
    eprintln!("пустые обтравки: {took:?}");
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.err())
    };
    let said: Vec<&str> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.as_str())
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("§9.3.6"), "{said:?}");
    check_peak("пустые обтравки", &r, true);
    assert!(took.as_secs() < 60, "{took:?}");
}

// ---- Текст: бомбы A8 S1-18 ----

/// Пик в формуле брифа S1-18 A8: K × (`Spent::memory` + память шрифтов + память и
/// распакованное интерпретатора) + C.
fn check_text_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let fonts = run.spent.fonts.memory;
    let bound = K * (run.spent.memory + fonts + content) + C;
    eprintln!(
        "{name}: пик {} МиБ, рендер {} МиБ, шрифты {} МиБ (кеши {} МиБ), интерпретатор {} \
         МиБ, граница {} МиБ",
        run.peak >> 20,
        run.spent.memory >> 20,
        fonts >> 20,
        run.spent.fonts.cache >> 20,
        content >> 20,
        bound >> 20
    );
    assert!(run.peak <= bound, "{name}: пик {} > {bound}", run.peak);
}

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Страница A4 со встроенным TrueType `/F1` (`/FontFile2` — `program`, объекты 5 и 6),
/// коды 32…126 шириной 500.
fn truetype_page(program: &[u8], content: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 595 842", content);
    pdf.resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestBomb \
         /FirstChar 32 /LastChar 126 /Widths [{}] /FontDescriptor 6 0 R >> >>",
        "500 ".repeat(95)
    );
    pdf.objects = vec![
        stream(&format!("/Length1 {}", program.len()), program),
        b"<< /Type /FontDescriptor /FontName /PdfeTestBomb /Flags 32 \
           /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
    ];
    pdf
}

/// Предел шрифтов рендера: вид и счёт.
fn font_limit(run: &Run) -> &'static str {
    let (what, need, limit) = limit(run);
    assert!(need > limit, "{what}: {need} ≤ {limit}");
    what
}

/// Бриф A8: TrueType, у которого `prep` и программа каждого глифа — по ≈ 9,3·10⁵
/// опкодов (дерево `CALL`, [`bombfonts::call_tree`]), и строка из 10⁵ разных кеглей:
/// каждая смена размера — `prep` и глиф, ≈ 1,86·10⁶ опкодов на вызов; на 538-м
/// размере — предел опкодов страницы 10⁹ (`Limit` `font_freetype`). Время одного
/// вызова — в stderr.
#[test]
#[ignore]
fn bytecode_sizes_hit_page_opcodes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::looping(&fixture("pdfetest-sans.ttf"), 9);
    let shows: String = (0..100_000)
        .map(|i| {
            format!(
                "/F1 {} Tf 1 0 0 1 100 400 Tm (A) Tj ",
                4.0 + f64::from(i) * 0.001
            )
        })
        .collect();
    let pdf = truetype_page(&program, &format!("BT {shows}ET"));
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(300));
    let took = start.elapsed();
    let f = r.spent.fonts;
    let call = bombfonts::call_tree_opcodes(9);
    eprintln!(
        "кегли с байткодом: {:?}, {took:?}, опкодов {}, прогонов {}, размеров {}, глифов {}; \
         на вызов (prep + глиф, {} опкодов) — {:.1} мс",
        r.result.as_ref().err(),
        f.opcodes,
        f.runs,
        f.sizes,
        f.loads,
        2 * call,
        took.as_secs_f64() * 1e3 / f.sizes.max(1) as f64
    );
    assert_eq!(font_limit(&r), "font_freetype");
    assert_eq!(f.opcodes, 1_000_000_000, "предел опкодов страницы");
    assert!(f.sizes < 1000, "{}", f.sizes);
    check_text_peak("кегли с байткодом", &r);
}

/// Бриф A8: составной глиф из 8 000 ссылок на глиф, чья программа — ≈ 9,3·10⁵ опкодов
/// (`FT_LOAD_PEDANTIC` здесь не ставится: часть до 10⁶ проходит, а FreeType хинтует
/// каждую часть, `ttgload.c`): на 11-й части — предел опкодов одного вызова 10⁷
/// (`Limit` `font_freetype`). Время худшего вызова — в stderr.
#[test]
#[ignore]
fn composite_parts_hit_call_opcodes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let sans = fixture("pdfetest-sans.ttf");
    let a = bombfonts::gid_of(&sans, u16::from(b'A'));
    let b = bombfonts::gid_of(&sans, u16::from(b'B'));
    let program = bombfonts::composite(&sans, 9, usize::from(b), a, 8_000);
    let pdf = truetype_page(&program, "BT /F1 12 Tf 100 400 Td (B) Tj ET");
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(300));
    let took = start.elapsed();
    let f = r.spent.fonts;
    eprintln!(
        "составной из 8 000: {:?}, {took:?}, опкодов {}, прогонов {}",
        r.result.as_ref().err(),
        f.opcodes,
        f.runs
    );
    assert_eq!(font_limit(&r), "font_freetype");
    assert_eq!(f.opcodes, 10_000_000, "предел опкодов вызова");
    assert!(f.runs <= 13, "prep и не больше 11 частей: {}", f.runs);
    check_text_peak("составной из 8 000", &r);
}

/// Бриф A8: `maxp` с 65 535 во всех полях — `Ok` или ошибка, память FreeType — в
/// бюджете, пик в формуле.
#[test]
#[ignore]
fn maxp_all_max() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::maxp_all_max(&fixture("pdfetest-sans.ttf"));
    let pdf = truetype_page(
        &program,
        "BT /F1 12 Tf 100 400 Td (AB) Tj /F1 200 Tf (A) Tj ET",
    );
    let r = run(&pdf.bytes(), &Options::new(300));
    eprintln!(
        "maxp 65 535: {:?}, шрифты {} байт",
        r.result.as_ref().err(),
        r.spent.fonts.memory
    );
    let budget = Options::new(300).fonts;
    assert!(
        r.spent.fonts.memory <= (budget.memory + budget.cache + budget.held) as u64,
        "{}",
        r.spent.fonts.memory
    );
    check_text_peak("maxp 65 535", &r);
}

/// Бриф A8: программа 100 МБ (бомба Flate в `/FontFile2`) — предел до FreeType:
/// бюджет FlateDecode модели или `font_program_bytes`.
#[test]
#[ignore]
fn program_flate_bomb_is_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (zlib, total) = zlib_zeros(100_000_000 / 258 + 1);
    assert!(total >= 100_000_000);
    let mut pdf = truetype_page(&[], "BT /F1 12 Tf 100 400 Td (A) Tj ET");
    pdf.objects[0] = stream(&format!("/Filter /FlateDecode /Length1 {total}"), &zlib);
    let r = run(&pdf.bytes(), &Options::new(72));
    eprintln!(
        "программа 100 МБ: {:?}, пик {} МиБ",
        r.result.as_ref().err(),
        r.peak >> 20
    );
    // Распаковку останавливает бюджет FlateDecode модели (предел потока) или предел
    // программы шрифта — оба до FreeType.
    match &r.result {
        Err(Error::Pdf(e)) => assert_eq!(e.kind, ifpdf_model::ErrorKind::Limit, "{e}"),
        _ => assert_eq!(font_limit(&r), "font_program_bytes"),
    }
    assert_eq!(r.spent.fonts.opcodes, 0);
    check_text_peak("программа 100 МБ", &r);
}

/// Страница с `n` шрифтами TrueType `/F<i>` (`/BaseFont /PdfeTest<i>`), у каждого своя
/// программа [`bombfonts::tiny_truetype`] под `/FontFile3 /Type1C` (тип не по ключу —
/// предупреждение класса 2 с именем шрифта) и показ «A».
fn many_fonts_page(n: usize) -> Vec<u8> {
    let program = bombfonts::tiny_truetype();
    let mut pdf = Pdf::new("0 0 595 842", "");
    let mut resources = String::from("/Font <<");
    let mut content = String::from("BT ");
    for i in 0..n {
        let font = 5 + 3 * i;
        resources.push_str(&format!(" /F{i} {font} 0 R"));
        content.push_str(&format!("/F{i} 12 Tf 1 0 0 1 100 400 Tm (A) Tj "));
        pdf.objects.push(
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTest{i} /FirstChar 65 \
                 /LastChar 65 /Widths [1000] /FontDescriptor {} 0 R >>",
                font + 1
            )
            .into_bytes(),
        );
        pdf.objects.push(
            format!(
                "<< /Type /FontDescriptor /FontName /PdfeTest{i} /Flags 4 \
                 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 \
                 /CapHeight 700 /StemV 80 /FontFile3 {} 0 R >>",
                font + 2
            )
            .into_bytes(),
        );
        pdf.objects.push(stream("/Subtype /Type1C", &program));
    }
    resources.push_str(" >>");
    content.push_str("ET");
    pdf.resources = resources;
    pdf.content = content.into_bytes();
    pdf.bytes()
}

/// Бриф A8: 10⁵ шрифтов со своими программами на странице — `Limit` `font_held` (или
/// `font_sizes`), кеш граней в ёмкости, пик в формуле. На 5 000 шрифтах — `Ok` и
/// предупреждений о шрифтах 100 разных и строка счёта (ревью диффа шага 5, п. 6).
#[test]
#[ignore]
fn hundred_thousand_programs() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 100_000;
    let bytes = many_fonts_page(n);
    // 3·10⁵ объектов: предел записей xref модели (10⁵ на раздел) поднят для бомбы.
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(bytes),
        &ifpdf_model::Limits {
            entries: 1 << 20,
            chain_entries: 1 << 20,
            ..ifpdf_model::Limits::default()
        },
    )
    .expect("файл открывается");
    eprintln!(
        "10⁵ шрифтов: до рендера (файл и модель) {} МиБ",
        CURRENT.load(Ordering::Relaxed) >> 20
    );
    let r = run_doc(&doc, &Options::new(72));
    eprintln!(
        "10⁵ шрифтов, предел по умолчанию: {:?}, шрифтов до предела {}, пик {} МиБ, шрифты {} МиБ, \
         интерпретатор {} МиБ",
        r.result.as_ref().err(),
        r.spent.fonts.loads,
        r.peak >> 20,
        r.spent.fonts.memory >> 20,
        (r.content.memory + r.content.decoded) >> 20
    );
    // Первым срабатывает предел сведений шрифтов (`held`, 128 МиБ) или смен размера.
    let what = font_limit(&r);
    assert!(what == "font_held" || what == "font_sizes", "{what}");
    assert!(r.spent.fonts.cache <= Options::new(72).fonts.cache as u64);
    check_text_peak("10⁵ шрифтов, предел", &r);
    drop(doc);
    // Счёт предупреждений — на 5 000 шрифтах: сведения шрифта ≈ 15 КиБ, предел `held`
    // (128 МиБ) — на ≈ 9 000-м (замер шага 6, строка очереди).
    let n = 5_000;
    let options = Options::new(72);
    let start = std::time::Instant::now();
    let r = run(&many_fonts_page(n), &options);
    let took = start.elapsed();
    let Ok(rendered) = &r.result else {
        panic!("{:?}, шрифтов {}", r.result.err(), r.spent.fonts.loads)
    };
    let notes: Vec<&str> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content")
        .map(|w| w.text.as_str())
        .collect();
    let typed = notes
        .iter()
        .filter(|t| t.contains("is not of the type"))
        .count();
    let more: Vec<&&str> = notes
        .iter()
        .filter(|t| t.contains(" more font warnings"))
        .collect();
    eprintln!(
        "5 000 шрифтов: {took:?}, предупреждений о типе {typed}, строка счёта {more:?}, \
         граней в кеше {} байт",
        rendered.spent.fonts.cache
    );
    assert_eq!(typed, 100);
    assert_eq!(more.len(), 1);
    assert!(more[0].contains(&format!("{}", n - 100)), "{more:?}");
    assert!(rendered.spent.fonts.cache <= options.fonts.cache as u64);
    assert_eq!(rendered.spent.fonts.loads, n as u64);
    check_text_peak("5 000 шрифтов", &r);
}

/// Бриф A8: 10⁶ глифов, у каждой строки из 1 000 глифов свой Tm (1 000 кеглей от 4 до
/// 54 pt) — `Ok`: `loads` 10⁶ в пределе 2^22, кеш глифов в ёмкости, пик в формуле.
#[test]
#[ignore]
fn million_glyphs_keep_glyph_cache() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let line: String = (0..1000u32)
        .map(|i| char::from(b'!' + (i % 93) as u8))
        .map(|c| match c {
            '(' | ')' | '\\' => format!("\\{c}"),
            c => c.to_string(),
        })
        .collect();
    let content: String = (0..1000u32)
        .map(|i| {
            let s = 4.0 + f64::from(i) * 0.05;
            format!("{s} 0 0 {s} 10 {} Tm ({line}) Tj ", 20 + (i * 7) % 800)
        })
        .collect();
    let mut pdf = Pdf::new("0 0 595 842", &format!("BT /F1 1 Tf {content}ET"));
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(300));
    let took = start.elapsed();
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.err())
    };
    let f = rendered.spent.fonts;
    eprintln!(
        "10⁶ глифов: {took:?}, глифов {}, размеров {}, кеш {} МиБ",
        f.loads,
        f.sizes,
        f.cache >> 20
    );
    // Без `/Widths` (невстроенный Helvetica): на глиф — запрос ширины (`metrics`) и
    // запрос глифа, оба в счёт `loads`.
    assert_eq!(f.loads, 2_000_000);
    assert!(f.cache <= Options::new(300).fonts.cache as u64);
    check_text_peak("10⁶ глифов", &r);
}

/// Страница A4 с Type0 `/F1` (CIDFontType0, `/FontFile3 /CIDFontType0C` — `program`,
/// `Identity-H`).
fn cid_page(program: &[u8], content: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 595 842", content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /PdfeTestCid \
                     /Encoding /Identity-H /DescendantFonts [7 0 R] >> >>"
        .into();
    pdf.objects = vec![
        stream("/Subtype /CIDFontType0C", program),
        b"<< /Type /FontDescriptor /FontName /PdfeTestCid /Flags 4 \
           /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile3 5 0 R >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /PdfeTestCid \
           /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
           /FontDescriptor 6 0 R /DW 1000 >>"
            .to_vec(),
    ];
    pdf
}

/// Бриф A8: бюджет FreeType 1 МиБ на крупной CID-программе (CID-keyed CFF из 65 535
/// глифов и по 65 535 локальных и глобальных подпрограмм) — `Limit` `font_freetype`,
/// без частичного итога; с бюджетом по умолчанию та же страница — `Ok`.
#[test]
#[ignore]
fn freetype_budget_on_big_cid() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::cid_cff(u16::MAX, 65_535, false);
    let bytes = cid_page(&program, "BT /F1 12 Tf 100 400 Td <0001fffe> Tj ET").bytes();
    let whole = run(&bytes, &Options::new(300));
    let Ok(rendered) = &whole.result else {
        panic!("{:?}", whole.result.err())
    };
    eprintln!(
        "CID 65 535, бюджет по умолчанию: шрифты {} МиБ",
        rendered.spent.fonts.memory >> 20
    );
    check_text_peak("CID 65 535", &whole);
    let mut options = Options::new(300);
    options.fonts.memory = 1 << 20;
    let r = run(&bytes, &options);
    eprintln!("CID 65 535, бюджет 1 МиБ: {:?}", r.result.as_ref().err());
    assert_eq!(font_limit(&r), "font_freetype");
    check_text_peak("CID 65 535, 1 МиБ", &r);
}

/// Бриф A8: текст 10⁵ pt (переполнение 16.16, контур) — `Ok` или `Limit` `edges`, без
/// паники.
#[test]
#[ignore]
fn huge_text_size() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut pdf = Pdf::new(
        "0 0 595 842",
        "BT /F1 100000 Tf -20000 -20000 Td (AW@) Tj ET",
    );
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    for dpi in [72, 300] {
        let r = run(&pdf.bytes(), &Options::new(dpi));
        eprintln!("10⁵ pt при {dpi} dpi: {:?}", r.result.as_ref().err());
        // Переполнение 16.16 матрицы символа — отказ R8+ шага 3 (контур с diag(256) не
        // замерен): «не умеем», а не паника (отклонение от ожидания A8 — `result.md`).
        match &r.result {
            Ok(_) => {}
            Err(Error::Limit { what, .. }) => assert_eq!(*what, "edges"),
            Err(Error::NotReady(missing)) => assert!(
                missing
                    .iter()
                    .all(|m| m.task == "R8+" && m.kinds.iter().all(|k| k.contains("16.16"))),
                "{missing:?}"
            ),
            Err(e) => panic!("{e}"),
        }
        check_text_peak("10⁵ pt", &r);
    }
}

/// Бриф A8: цепочка из 100 шрифтов Type 3 (Б2 S1-12: глиф каждого показывает глиф
/// следующего) и у последнего `d1` с рамкой 10⁹ — `Ok`, пик в формуле.
#[test]
#[ignore]
fn type3_chain_and_huge_d1() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let count = 100usize;
    let mut pdf = Pdf::new("0 0 595 842", "BT /T0 100 Tf 100 400 Td (a) Tj ET");
    let mut resources = String::from("/Font <<");
    for index in 0..count {
        let font = 5 + 2 * index;
        resources.push_str(&format!(" /T{index} {font} 0 R"));
        pdf.objects.push(
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R >> \
                 /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
                 /LastChar 97 /Widths [1000] /Resources << /Font << /T{} {} 0 R >> >> >>",
                font + 1,
                index + 1,
                font + 2
            )
            .into_bytes(),
        );
        let body = if index + 1 < count {
            format!(
                "1000 0 d0 BT /T{} 900 Tf (a) Tj ET 0 0 50 50 re f",
                index + 1
            )
        } else {
            "1000 0 -1000000000 -1000000000 1000000000 1000000000 d1 0 0 500 500 re f".to_string()
        };
        pdf.objects.push(stream("", body.as_bytes()));
    }
    resources.push_str(" >>");
    pdf.resources = resources;
    let r = run(&pdf.bytes(), &Options::new(300));
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.err())
    };
    eprintln!("цепочка Type 3: пикселей {}", rendered.spent.pixels);
    check_text_peak("цепочка Type 3", &r);
}

/// Бриф A8: CFF с INDEX `CharStrings` на 65 535 элементов и последним смещением за
/// концом — `Broken` до FreeType: страница «не умеем» «Илья: битая программа шрифта»,
/// FreeType не вызывалась (пик RSS — снаружи, < 64 МБ).
#[test]
#[ignore]
fn cff_index_beyond_end_is_broken() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::cid_cff(u16::MAX, 0, true);
    let bytes = cid_page(&program, "BT /F1 12 Tf 100 400 Td <0001> Tj ET").bytes();
    let r = run(&bytes, &Options::new(72));
    match &r.result {
        Err(Error::NotReady(missing)) => {
            assert!(
                missing
                    .iter()
                    .any(|m| m.task == "Ilya" && m.kinds.iter().any(|k| k.contains("broken"))),
                "{missing:?}"
            );
        }
        other => panic!("ждали NotReady «битая программа», вышло {other:?}"),
    }
    assert_eq!((r.spent.fonts.opcodes, r.spent.fonts.runs), (0, 0));
    eprintln!("CFF за концом: пик {} МиБ", r.peak >> 20);
    check_text_peak("CFF за концом", &r);
}

/// A9 (бриф S1-36, Р4): страница 200 × 200 in при 4000 dpi — пустая и с одной заливкой — отказ
/// `plate_samples` до прохода: 800 000² пикселей × 4 плоскости больше 2⁴⁰, без плоскостей,
/// быстрее секунды.
#[test]
fn plate_samples_refuses_huge_page_before_pass() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for content in ["", "0 g 0 0 14400 14400 re f"] {
        let start = std::time::Instant::now();
        let r = run(&page("0 0 14400 14400", content), &Options::new(4000));
        let elapsed = start.elapsed();
        let (what, need, limit) = limit(&r);
        assert_eq!(what, "plate_samples", "{content:?}");
        assert_eq!(need, 4 * 800_000 * 800_000);
        assert_eq!(limit, 1 << 40);
        before_planes("200 × 200 in, 4000 dpi", &r);
        assert!(elapsed.as_secs_f64() < 1.0, "{content:?}: {elapsed:?}");
    }
}

/// Р4: пределы работы по разрешению — до 600 dpi прежние, выше площадные как (dpi / 600)²,
/// строчные как dpi / 600, прочие прежние; `Options::new` берёт их.
#[test]
fn limits_grow_with_dpi() {
    let base = ifpdf_render::Limits::default();
    for dpi in [1, 72, 300, 600] {
        assert_eq!(ifpdf_render::Limits::for_dpi(dpi), base, "{dpi}");
    }
    let hi = ifpdf_render::Limits::for_dpi(1200);
    assert_eq!(hi.pixels, 4 * base.pixels);
    assert_eq!(hi.work, 2 * base.work);
    assert_eq!(hi.records, 2 * base.records);
    assert_eq!(hi.shade_pieces, 2 * base.shade_pieces);
    assert_eq!(hi.stroke_thin_pixels, 2 * base.stroke_thin_pixels);
    let same = ifpdf_render::Limits {
        pixels: base.pixels,
        work: base.work,
        records: base.records,
        shade_pieces: base.shade_pieces,
        stroke_thin_pixels: base.stroke_thin_pixels,
        ..hi
    };
    assert_eq!(same, base, "прочие пределы — прежние");
    let odd = ifpdf_render::Limits::for_dpi(2540);
    assert_eq!(
        u128::from(odd.pixels),
        u128::from(base.pixels) * 2540 * 2540 / 360_000
    );
    assert_eq!(u128::from(odd.work), u128::from(base.work) * 2540 / 600);
    assert_eq!(Options::new(2540).limits, odd);
    assert_eq!(Options::new(300).limits, base);
}

// ---------- бриф S1-36: A7 и A9 при полосах и проходах ----------

/// Потоковый рендер страницы 1 ([`ifpdf_render::render_rows_measured`]) с приёмником,
/// который строки отбрасывает: пик сверх памяти до рендера, проходов, время.
fn run_rows(doc: &ifpdf_model::Document, options: &Options) -> (Run, u32, f64) {
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let mut passes = 0u32;
    let (result, spent, content) = {
        let mut sink = |_: u32, _: ifpdf_render::Plates| {
            passes += 1;
            Ok(())
        };
        ifpdf_render::render_rows_measured(doc, &page, options, &mut sink)
    };
    let seconds = started.elapsed().as_secs_f64();
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    let run = Run {
        result,
        spent,
        content,
        peak,
    };
    (run, passes, seconds)
}

fn all_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

fn outcome(run: &Run) -> String {
    match &run.result {
        Ok(_) => "Ok".into(),
        Err(Error::Limit { what, need, limit }) => format!("render.limit {what} {need} > {limit}"),
        Err(e) => e.code().to_string(),
    }
}

/// Пределы с малой памятью фазы А (потолки кешей и буферов по 1 КиБ): план проходов
/// виден на странице в сотни МБ (как `tests/bands.rs`).
fn small_a(options: &mut Options) {
    options.limits.image_cache = 1 << 10;
    options.limits.image_bytes = 1 << 10;
    options.limits.codec_memory = 1 << 10;
    options.fonts.cache = 1 << 10;
    options.fonts.memory = 1 << 10;
    options.color.cache = 1 << 10;
    options.limits.clip_cache = 1 << 10;
}

/// A9 (бриф S1-36): 10⁵ заливок во всю высоту страницы 1000 × 1000 pt при 2540 dpi
/// (35 278² px, 4 плоскости — больше `memory` 4 ГиБ: проходы), все потоки — отказ или
/// итог, пик живых байт не больше `memory`.
#[test]
#[ignore]
fn hundred_thousand_fills_through_height_at_2540() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("0.5 0 0 0 k ");
    for k in 0..100_000u32 {
        content.push_str(&format!("{} 0 0.004 1000 re f ", f64::from(k) * 0.01));
    }
    let doc = open(&page("0 0 1000 1000", &content));
    let mut o = Options::new(2540);
    o.threads = all_threads();
    let (r, passes, seconds) = run_rows(&doc, &o);
    eprintln!(
        "10⁵ заливок, 2540 dpi: {}, проходов {passes}, {seconds:.1} с, пик {} МиБ, memory {} МиБ",
        outcome(&r),
        r.peak >> 20,
        o.limits.memory >> 20
    );
    assert!(r.result.is_ok() || matches!(r.result, Err(Error::Limit { .. })));
    assert!(r.peak <= o.limits.memory, "пик {} > memory", r.peak);
}

/// Вложенные формы с группой прозрачности: `depth` уровней, у каждого — заливка во всю
/// высоту страницы 100 × 100 pt.
fn nested_groups(depth: usize) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "/F0 Do");
    pdf.resources = "/XObject << /F0 5 0 R >>".into();
    for k in 0..depth {
        let next = if k + 1 < depth {
            format!(" /XObject << /N {} 0 R >>", k + 6)
        } else {
            String::new()
        };
        let body = format!(
            "/G gs {:.4} 0 0 0.01 k {} 0 2 100 re f{}",
            (k % 10) as f64 / 10.0,
            k % 98,
            if next.is_empty() { "" } else { " /N Do" }
        );
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                 /Transparency >> /Resources << /ExtGState << /G << /ca 0.9 /BM /Multiply >> \
                 >>{next} >>"
            ),
            body.as_bytes(),
        ));
    }
    pdf.bytes()
}

/// A9 (бриф S1-36): 1 000 вложенных групп, пересекающих все полосы, — A2 (полосы 1, 2, 3,
/// 7, 64 и случайная, 1 и 4 потока, 2–3 прохода — `common::render`) и пик по формуле.
#[test]
#[ignore]
fn thousand_nested_groups_cross_all_bands() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = open(&nested_groups(1000));
    let page1 = doc.page(1).unwrap().unwrap();
    let o = Options::new(600);
    let started = std::time::Instant::now();
    let a2 = common::render(&doc, &page1, &o);
    let a2_seconds = started.elapsed().as_secs_f64();
    let r = run_doc(&doc, &o);
    eprintln!(
        "1 000 вложенных групп, 600 dpi: {}, A2 {a2_seconds:.1} с, пик {} МиБ",
        outcome(&r),
        r.peak >> 20
    );
    assert_eq!(a2.is_ok(), r.result.is_ok());
    check_peak("1 000 групп", &r, r.result.is_ok());
}

/// A9 (бриф S1-36): изображение 16 384 × 16 383 CMYK 8 бит (1 ГиБ разжатого) на странице 100 ×
/// 100 pt при 300 dpi — разжато и обойдено один раз на страницу: `image_work` и прочая
/// работа при полосах по 7 строк и 4 потоках — те же, что одной полосой.
#[test]
#[ignore]
fn one_gib_image_is_decoded_once_per_page() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 16 384 × 16 383 × 4 = 1 ГиБ − 64 КиБ: при 16 384² — отказ `image_bytes`
    // 1 073 741 825 > 2³⁰ (замер).
    let (side, height) = (16_384u64, 16_383u64);
    let need = side * height * 4;
    let (data, total) = zlib_zeros(need.div_ceil(258) as usize);
    assert!(total >= need);
    let mut pdf = Pdf::new("0 0 100 100", "q 100 0 0 100 0 0 cm /Im Do Q");
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {height} /ColorSpace \
             /DeviceCMYK /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        &data,
    ));
    let doc = open(&pdf.bytes());
    let mut one = Options::new(300);
    one.band_rows = u32::MAX;
    let mut banded = one.clone();
    banded.band_rows = 7;
    banded.threads = 4;
    let started = std::time::Instant::now();
    let a = run_doc(&doc, &one);
    let one_seconds = started.elapsed().as_secs_f64();
    let started = std::time::Instant::now();
    let b = run_doc(&doc, &banded);
    let banded_seconds = started.elapsed().as_secs_f64();
    eprintln!(
        "изображение 1 ГиБ: одна полоса {} ({one_seconds:.1} с, image_work {}), полосы по 7 \
         строк, 4 потока {} ({banded_seconds:.1} с, image_work {}); пик {} МиБ",
        outcome(&a),
        a.spent.image_work,
        outcome(&b),
        b.spent.image_work,
        b.peak >> 20
    );
    assert!(a.result.is_ok(), "{}", outcome(&a));
    assert!(a.spent.image_work >= need, "{}", a.spent.image_work);
    let view = |r: &Run| {
        let mut s = r.spent;
        s.memory = 0;
        format!("{s:?} {:?}", r.content)
    };
    assert_eq!(view(&a), view(&b), "работа полосами ≠ одной полосой");
    check_peak("изображение 1 ГиБ", &b, true);
}

/// A9 (бриф S1-36): время до отказа пределом работы при 4000 dpi — 10⁶ заливок во всю
/// страницу 100 × 100 pt, все потоки.
#[test]
#[ignore]
fn work_limit_time_at_4000() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = open(&page("0 0 100 100", &"0 0 100 100 re f ".repeat(1_000_000)));
    let mut o = Options::new(4000);
    o.threads = all_threads();
    let (r, passes, seconds) = run_rows(&doc, &o);
    eprintln!(
        "10⁶ заливок, 4000 dpi: {} за {seconds:.2} с, проходов {passes}, пик {} МиБ",
        outcome(&r),
        r.peak >> 20
    );
    assert!(
        matches!(r.result, Err(Error::Limit { .. })),
        "{}",
        outcome(&r)
    );
    check_peak("10⁶ заливок, 4000 dpi", &r, true);
}

/// A7 (бриф S1-36, ревью-2 Ж1, Ж2): густой путь во всю высоту страницы 10 × 1000 pt при
/// 4000 dpi. Граница — память, которую называет отказ `memory` (запрос растеризатора до
/// выделения, а не фактический пик рендера в памяти; решение координатора, конец шага 13,
/// п. 1). Отказ называет память первой непрошедшей проверки, повтор с ней доходит до
/// следующей; последняя названная — граница. Ниже границы (от наименьшей памяти: память А и
/// две строки с запасом вдвое) — отказ `memory` до прохода, `need` — ближайшее звено цепочки
/// выше предела, при любом числе потоков; при пределе ≥ границы — рисуется, строки проходов —
/// как рендер в памяти; пик не больше предела. Пределы работы страницы, которую тратит
/// каждый проход (интерпретатор и `work`), здесь сняты: у границы проходов сотни, и при
/// умолчаниях страница упирается в них — это отказ работы, а не памяти (проверка в конце).
#[test]
#[ignore]
fn dense_path_through_height_at_4000() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("0 0 0 1 k 0.1 0.1 m ");
    for i in 0..20_000u32 {
        let x = if i % 2 == 0 { 9.9 } else { 0.1 };
        content.push_str(&format!("{x} {:.3} l ", 0.1 + f64::from(i) * 0.04995));
    }
    content.push_str("h f");
    let doc = open(&page("0 0 10 1000", &content));
    let pg = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(4000);
    small_a(&mut options);
    options.limits.memory = 64 << 30;
    let whole = ifpdf_render::render(&doc, &pg, &options).expect("в памяти");
    let (w, h) = (
        u64::from(whole.plates.width),
        u64::from(whole.plates.height),
    );
    let planes = whole.plates.planes.len() as u64;
    let page_bytes = w * h * planes;
    let live = whole.spent.memory.saturating_sub(page_bytes);
    let row = w * planes;
    let least = 7 * 1024 + 4 * row;
    let hash = |p: &ifpdf_render::Plates| {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        for plane in &p.planes {
            if let ifpdf_render::Samples::U8(v) = &plane.samples {
                v.hash(&mut s);
            }
        }
        s.finish()
    };
    let want = hash(&whole.plates);
    let defaults = options.clone();
    options.content.operators = u64::MAX;
    options.content.bytes = u64::MAX;
    options.content.decoded = usize::MAX;
    options.limits.work = u64::MAX;
    // Цепочка отказов от наименьшей памяти: каждый называет память своей проверки.
    let mut chain = Vec::new();
    let mut at = least;
    let border = loop {
        let mut probe = options.clone();
        probe.limits.memory = at;
        let (r, passes, _) = run_rows(&doc, &probe);
        if r.result.is_ok() {
            break at;
        }
        let (what, need, _) = limit(&r);
        assert_eq!((what, passes), ("memory", 0), "{at}");
        assert!(
            need > at && chain.len() < 8,
            "{at}: {need}, цепочка {chain:?}"
        );
        chain.push(need);
        at = need;
    };
    eprintln!(
        "густой путь, 4000 dpi: {w} × {h} px, записей {}, фактический пик заливки {live} Б, \
         наименьшая память {least} Б, отказы называют {chain:?}; граница − наименьшая − факт \
         = {} Б",
        whole.spent.records,
        i128::from(border) - i128::from(least) - i128::from(live)
    );
    let mut levels = vec![
        least - 1,
        least,
        least + 2 * row,
        least + (border - least) / 2,
    ];
    for &c in &chain {
        levels.extend([c - 1, c]);
    }
    levels.extend([border + 50 * row, page_bytes + live]);
    for memory in levels {
        for threads in [1, all_threads()] {
            let mut o = options.clone();
            o.limits.memory = memory;
            o.threads = threads;
            let (r, passes, seconds) = run_rows(&doc, &o);
            eprintln!(
                "  memory {memory}, потоков {threads}: {}, проходов {passes}, {seconds:.1} с, \
                 пик {} Б",
                outcome(&r),
                r.peak
            );
            if memory < least {
                assert_eq!((limit(&r).0, passes), ("memory", 0));
            } else if memory < border {
                let next = chain.iter().copied().find(|&c| c > memory);
                let (what, got, _) = limit(&r);
                assert_eq!((what, Some(got), passes), ("memory", next, 0), "{memory}");
            } else {
                assert!(r.result.is_ok(), "{memory}: {}", outcome(&r));
                let (got, _, _) = rows_measured(&doc, &pg, &o);
                assert_eq!(
                    hash(&got.unwrap().plates),
                    want,
                    "{memory}: строки ≠ в памяти"
                );
            }
            if let Err(Error::Limit { what, .. }) = &r.result {
                assert_eq!(*what, "memory", "{memory}");
            }
            // Сверх предела рендера — только интерпретатор (его память и распакованное, как
            // в формуле пика этого бинарника) и запас C.
            let content = r.content.memory as u64 + r.content.decoded as u64;
            let bound = memory + K * content + C;
            assert!(r.peak <= bound, "пик {} > {bound}", r.peak);
        }
    }
    // При умолчаниях работы на границе — не отказ памяти.
    let mut o = defaults;
    o.limits.memory = border;
    o.threads = all_threads();
    let (r, passes, seconds) = run_rows(&doc, &o);
    eprintln!(
        "  граница {border}, пределы работы по умолчанию: {}, проходов {passes}, {seconds:.1} с",
        outcome(&r)
    );
    assert!(
        !matches!(r.result, Err(Error::Limit { what: "memory", .. })),
        "{}",
        outcome(&r)
    );
}

/// A7 (бриф S1-36): предел меньше строки — широкая страница 14 400 × 10 pt при 4000 dpi
/// (800 000 px), `memory` 1 МиБ — отказ `memory` до прохода быстрее секунды, пик меньше
/// 100 МБ (RSS — снаружи, `/usr/bin/time -l … --exact`).
#[test]
#[ignore]
fn memory_below_one_row_refuses_fast() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = open(&page("0 0 14400 10", "0 0 0 1 k 0 0 14400 10 re f"));
    let mut o = Options::new(4000);
    o.limits.memory = 1 << 20;
    o.threads = all_threads();
    let (r, passes, seconds) = run_rows(&doc, &o);
    eprintln!(
        "memory 1 МиБ, строка 800 000 px: {}, {seconds:.3} с, пик {} Б",
        outcome(&r),
        r.peak
    );
    assert_eq!((limit(&r).0, passes), ("memory", 0));
    assert!(seconds < 1.0 && r.peak < 100_000_000);
}

/// Параметры рендера, где имена (а) S1-50 Ц5а (`/Non`) — средство пути запасного: краски
/// нет на устройстве (`unavailable`), функция запасного вычисляется, как прежде.
fn means(dpi: u32) -> Options {
    let mut options = Options::new(dpi);
    options.unavailable = common::names_means();
    options
}
