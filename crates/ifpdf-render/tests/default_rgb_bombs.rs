//! A6 S1-34 (бриф): бомбы `/DefaultRGB`. `#[ignore]`, release, по одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test default_rgb_bombs -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Счётный распределитель и формула пика — как `shading_bombs.rs` (S1-28 A5): у `Ok` пик
//! не больше K × (`Spent::memory` + `content.memory` + `content.decoded`) + C, у отказа —
//! K × (`content.memory` + `content.decoded`) + C; пик меньше 1 ГиБ — заменитель RSS.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_model::{Bytes, Document, ErrorKind, Limits};
use ifpdf_render::{Error, Options, Rendered, Spent, render_measured};

/// Множитель и запас формулы пика (A5 S1-20, S1-28).
const K: u64 = 3;
const C: u64 = 16 << 20;
/// Заменитель RSS: пик счётного распределителя меньше 1 ГиБ (бриф S1-28 A5).
const GIB: u64 = 1 << 30;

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
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent, content) = render_measured(&doc, &page, options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    Run {
        result,
        spent,
        content,
        peak,
    }
}

/// Код итога: `Ok` или код ошибки.
fn outcome(run: &Run) -> String {
    match &run.result {
        Ok(_) => "Ok".into(),
        Err(e) => e.code().to_string(),
    }
}

/// Итог с текстом ошибки — для вывода.
fn told(run: &Run) -> String {
    match &run.result {
        Ok(_) => "Ok".into(),
        Err(e) => e.to_string(),
    }
}

/// Хеш пластин у `Ok`.
fn hash(run: &Run) -> Option<String> {
    run.result
        .as_ref()
        .ok()
        .map(|r| plates_hash(&to_gsref(&r.plates)))
}

/// Пик в формуле и меньше 1 ГиБ: с плоскостями — у `Ok`, без них — у отказа.
fn check_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = if run.result.is_ok() {
        K * (run.spent.memory + content) + C
    } else {
        K * content + C
    };
    eprintln!(
        "{name}: {}; пик {} КиБ, оценка рендера {} КиБ, интерпретатор {} КиБ, граница {} КиБ, \
         function_ops {}",
        told(run),
        run.peak >> 10,
        run.spent.memory >> 10,
        content >> 10,
        bound >> 10,
        run.spent.color.function_ops
    );
    assert!(run.peak <= bound, "{name}: пик {} > {bound}", run.peak);
    assert!(run.peak < GIB, "{name}: пик {} ≥ 1 ГиБ", run.peak);
}

/// Итог — `Ok` или предел (`render.limit` рендера или `Limit` модели и интерпретатора).
fn ok_or_limit(name: &str, run: &Run) {
    match &run.result {
        Ok(_) | Err(Error::Limit { .. }) => {}
        Err(Error::Pdf(e)) if e.kind == ErrorKind::Limit => {}
        Err(e) => panic!("{name}: ждали Ok или Limit, вышло {e}"),
    }
}

/// `n` заливок 1 × 1 pt разными цветами: `rg` (`twin` — `/X cs … scn`) на странице
/// 100 × 100 pt.
fn fills(n: usize, twin: bool) -> String {
    let mut out = String::new();
    for k in 0..n {
        let (r, g, b) = (
            (k % 101) as f64 / 100.0,
            ((k / 101) % 99) as f64 / 98.0,
            (k % 7) as f64 / 6.0,
        );
        let (x, y) = (k % 100, (k / 100) % 100);
        if twin {
            out.push_str(&format!(
                "/X cs {r:.4} {g:.4} {b:.4} scn {x} {y} 1 1 re f\n"
            ));
        } else {
            out.push_str(&format!("{r:.4} {g:.4} {b:.4} rg {x} {y} 1 1 re f\n"));
        }
    }
    out
}

/// Страница: `/DefaultRGB` (или `/X` у двойника) — объект 5, прочие объекты с 6.
fn page(content: &str, twin: bool, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", content);
    let key = if twin { "X" } else { "DefaultRGB" };
    pdf.resources = format!("/ColorSpace << /{key} 5 0 R >>");
    pdf.objects = objects;
    pdf.bytes()
}

/// A6, строка 1: `/DefaultRGB` = DeviceN на 3 краски с функцией типа 4 на 1 000
/// операций (`add add`, 497 × `dup pop`, `abs`, `dup dup dup`), 10 000 `rg` разными
/// цветами. Итог — `Ok` или `Limit`; пик в формуле; работа функции считается в
/// `function_ops` — столько же, сколько у двойника `/X cs … scn` с тем же DeviceN, и
/// рендер тот же.
#[test]
#[ignore]
fn device_n_calculator_default() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut program = String::from("{ add add ");
    program.push_str(&"dup pop ".repeat(497));
    program.push_str("abs dup dup dup }");
    let objects = || {
        vec![
            b"[/DeviceN [/DA /DB /DC] /DeviceCMYK 6 0 R]".to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                program.as_bytes(),
            ),
        ]
    };
    let options = Options::new(72);
    let start = std::time::Instant::now();
    let bomb = run(&page(&fills(10_000, false), false, objects()), &options);
    let t_bomb = start.elapsed();
    check_peak("DeviceN, тип 4 на 1 000 операций, 10 000 rg", &bomb);
    ok_or_limit("DeviceN, тип 4", &bomb);
    let twin = run(&page(&fills(10_000, true), true, objects()), &options);
    check_peak("двойник /X cs … scn", &twin);
    eprintln!("время: {t_bomb:?}");
    assert_eq!(outcome(&bomb), outcome(&twin));
    assert_eq!(hash(&bomb), hash(&twin), "рендер — как у двойника");
    assert_eq!(
        bomb.spent.color.function_ops, twin.spent.color.function_ops,
        "работа функции — как у двойника"
    );
}

/// A6, строка 2: `/DefaultRGB` = DeviceN на 3 краски с запасным DeviceRGB (функция —
/// тождество): внутри пространства по умолчанию замены нет — без рекурсии, итог по Р10
/// (как у двойника `/X cs … scn`). Ещё — запасное DeviceN ссылается на само
/// пространство (`5 0 R`): без переполнения стека, итог — любой, кроме паники.
#[test]
#[ignore]
fn device_n_with_rgb_alternate() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = Options::new(72);
    let objects = |alternate: &str| {
        vec![
            format!("[/DeviceN [/DA /DB /DC] {alternate} 6 0 R]").into_bytes(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
                b"{ }",
            ),
        ]
    };
    let bomb = run(
        &page(&fills(10_000, false), false, objects("/DeviceRGB")),
        &options,
    );
    check_peak("DeviceN с запасным DeviceRGB", &bomb);
    let twin = run(
        &page(&fills(10_000, true), true, objects("/DeviceRGB")),
        &options,
    );
    check_peak("двойник /X cs … scn", &twin);
    assert_eq!(outcome(&bomb), "Ok");
    assert_eq!(hash(&bomb), hash(&twin), "итог по Р10 — как у двойника");
    let cycle = run(&page(&fills(100, false), false, objects("5 0 R")), &options);
    check_peak("DeviceN с запасным — самим собой", &cycle);
}

/// Цепочка ссылок `/DefaultRGB 5 0 R` → `6 0 R` → … длиной `length`; в конце —
/// `/DeviceRGB`.
fn chain(length: usize) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = (0..length - 1)
        .map(|k| format!("{} 0 R", 6 + k).into_bytes())
        .collect();
    objects.push(b"/DeviceRGB".to_vec());
    page("1 0 0 rg 0 0 10 10 re f", false, objects)
}

/// A6, строка 3: `/DefaultRGB` по цепочке ссылок длиной 10⁵ — `Limit` или `Err`, без
/// переполнения стека. 10⁵ ссылок — больше предела записей xref (`Limits::entries`,
/// 10⁵): документ не открывается (`Limit`); цепочка из 99 990 ссылок открывается, итог
/// рендера — `Limit` или `Err`.
#[test]
#[ignore]
fn default_by_long_reference_chain() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let long = Document::open(Bytes::from(chain(100_000)), &Limits::default());
    match long {
        Err(e) => {
            eprintln!("цепочка 10⁵: открытие — {}", e.kind.code());
            assert!(
                e.kind == ErrorKind::Limit || e.kind == ErrorKind::Malformed,
                "{e:?}"
            );
        }
        Ok(doc) => {
            let page = doc.page(1).unwrap().unwrap();
            let (result, _, _) = render_measured(&doc, &page, &Options::new(72));
            eprintln!("цепочка 10⁵: {:?}", result.as_ref().map(|_| ()));
            assert!(result.is_err(), "цепочка 10⁵ нарисовалась");
        }
    }
    let r = run(&chain(99_990), &Options::new(72));
    check_peak("цепочка 99 990", &r);
    assert!(r.result.is_err(), "цепочка 99 990 нарисовалась");
}

/// Форма 5 вызывает себя; у каждого уровня свой `/DefaultRGB` (`own`) или нет.
fn recursive_form(own: bool) -> Vec<u8> {
    let default = if own {
        "/ColorSpace << /DefaultRGB 6 0 R >>"
    } else {
        ""
    };
    let mut pdf = Pdf::new("0 0 100 100", "/F Do");
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    pdf.objects = vec![
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << \
                 /F 5 0 R >> {default} >>"
            ),
            b"1 0 0 rg 0 0 10 10 re f /F Do",
        ),
        b"[/DeviceN [/DA /DB /DC] /DeviceCMYK 7 0 R]".to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop pop 0 0 0 1 }",
        ),
    ];
    pdf.bytes()
}

/// Цепочка из `depth` форм 5…; у формы k — свой `/DefaultRGB` (объект-массив
/// `[/ICCBased P]`, общий профиль sRGB) или нет; последняя рисует.
fn form_chain(depth: usize, own: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "/F Do");
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    let profile = 5 + 2 * depth;
    for level in 0..depth {
        let form = 5 + 2 * level;
        let default = if own {
            format!("/ColorSpace << /DefaultRGB {} 0 R >>", form + 1)
        } else {
            String::new()
        };
        let (xobject, content) = if level + 1 < depth {
            (
                format!("/XObject << /F {} 0 R >>", form + 2),
                "0.5 0 0 rg /F Do",
            )
        } else {
            (String::new(), "0.5 0 0 rg 0 0 10 10 re f")
        };
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {xobject} \
                 {default} >>"
            ),
            content.as_bytes(),
        ));
        pdf.objects
            .push(format!("[/ICCBased {profile} 0 R]").into_bytes());
    }
    pdf.objects.push(stream("/N 3", SRGB));
    pdf.bytes()
}

/// A6, строка 4: форма, рекурсивно вызывающая себя, со своим `/DefaultRGB` на каждом
/// уровне — прежнее правило, как у формы без `/DefaultRGB`: самовызов ловит не предел
/// вложенности, а распознавание цикла — без «черновика» отказ переписью («Илья:
/// gs_repair» — gs чинит рекурсию), в «черновике» цикл пропускается, `Ok`. Предел
/// вложенности — цепочка из 1 025 разных форм со своим `/DefaultRGB` (ICCBased) у каждой:
/// `Limit` при пределе `depth` по умолчанию, а с пределом вдвое выше — `Ok`, как у
/// цепочки без `/DefaultRGB`.
#[test]
#[ignore]
fn recursive_form_with_own_default() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = Options::new(72);
    let own = run(&recursive_form(true), &options);
    check_peak("форма вызывает себя, свой /DefaultRGB", &own);
    let plain = run(&recursive_form(false), &options);
    check_peak("форма вызывает себя, без /DefaultRGB", &plain);
    assert_eq!(told(&own), told(&plain), "отказ — как без /DefaultRGB");
    let mut draft = options.clone();
    draft.draft = true;
    let own = run(&recursive_form(true), &draft);
    check_peak("черновик: форма вызывает себя, свой /DefaultRGB", &own);
    let plain = run(&recursive_form(false), &draft);
    check_peak("черновик: форма вызывает себя, без /DefaultRGB", &plain);
    assert_eq!(told(&own), told(&plain), "черновик — как без /DefaultRGB");

    const DEPTH: usize = 1_025;
    assert!(options.content.depth < DEPTH, "предел по умолчанию");
    let deep = run(&form_chain(DEPTH, true), &options);
    check_peak("1 025 форм со своим /DefaultRGB", &deep);
    match &deep.result {
        Err(Error::Pdf(e)) => assert_eq!(e.kind, ErrorKind::Limit, "{e}"),
        Err(e) => panic!("ждали Limit, вышло {e}"),
        Ok(_) => panic!("ждали Limit, вышло Ok"),
    }
    let mut wide = options.clone();
    wide.content.depth = 2 * DEPTH;
    let deeper = run(&form_chain(DEPTH, true), &wide);
    check_peak("1 025 форм со своим /DefaultRGB, предел вдвое", &deeper);
    assert_eq!(outcome(&deeper), "Ok");
    let deeper_plain = run(&form_chain(DEPTH, false), &wide);
    assert_eq!(outcome(&deeper_plain), "Ok");
}

/// Цепочка из `depth` форм 7…: у каждой свои `/Resources` без `/DefaultRGB`; во
/// внутренней — `n` раз `0.5 0.5 0.5 rg` без рисования. `/DefaultRGB` страницы — DeviceN
/// (объект 5, функция 6) при `default`.
fn nested_rg(depth: usize, n: usize, default: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "/F Do");
    let key = if default {
        "/ColorSpace << /DefaultRGB 5 0 R >>"
    } else {
        ""
    };
    pdf.resources = format!("{key} /XObject << /F 7 0 R >>");
    pdf.objects = vec![
        b"[/DeviceN [/DA /DB /DC] /DeviceCMYK 6 0 R]".to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop pop 0 0 0 1 }",
        ),
    ];
    for level in 0..depth {
        let form = 7 + level;
        let (xobject, content) = if level + 1 < depth {
            (
                format!("/XObject << /F {} 0 R >>", form + 1),
                "/F Do".to_string(),
            )
        } else {
            (String::new(), "0.5 0.5 0.5 rg\n".repeat(n))
        };
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {xobject} >>"
            ),
            content.as_bytes(),
        ));
    }
    pdf.bytes()
}

/// Лучшее из трёх времён рендера.
fn best_time(bytes: &[u8], options: &Options) -> (std::time::Duration, Run) {
    let mut best = None;
    let mut last = None;
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let r = run(bytes, options);
        let t = start.elapsed();
        best = Some(best.map_or(t, |b: std::time::Duration| b.min(t)));
        last = Some(r);
    }
    (best.unwrap(), last.unwrap())
}

/// Ревью диффа S1-34, С2: выбор DeviceRGB не обходит цепочку потоков gs на каждом `rg` —
/// 1 000 вложенных форм и 10⁶ `rg` во внутренней рисуются не дольше двух времён той же
/// страницы с одной формой; без `/DefaultRGB` и с DeviceN-`/DefaultRGB` страницы (у gs —
/// на дне цепочки).
#[test]
#[ignore]
fn nested_forms_select_in_constant_time() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = Options::new(72);
    const N: usize = 1_000_000;
    for default in [false, true] {
        let (flat_t, flat) = best_time(&nested_rg(1, N, default), &options);
        check_peak("1 форма, 10⁶ rg", &flat);
        let (deep_t, deep) = best_time(&nested_rg(1_000, N, default), &options);
        check_peak("1 000 форм, 10⁶ rg", &deep);
        eprintln!("/DefaultRGB {default}: 1 форма {flat_t:?}, 1 000 форм {deep_t:?}");
        assert_eq!(outcome(&flat), "Ok", "{}", told(&flat));
        assert_eq!(outcome(&deep), "Ok", "{}", told(&deep));
        assert!(
            deep_t <= 2 * flat_t,
            "/DefaultRGB {default}: 1 000 форм {deep_t:?} > 2 × {flat_t:?}"
        );
    }
}
