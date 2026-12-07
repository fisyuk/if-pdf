//! A5 S1-19 (часть 2: типы 2 и 3): пределы и бомбы шейдингов. `#[ignore]`, release, по
//! одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test shading_bombs -- --ignored --test-threads=1
//! ```
//!
//! Счётный распределитель и формула пика — как `tests/bombs.rs` (S1-14 A5): у `Ok` пик
//! не больше K × (`Spent::memory` + `content.memory` + `content.decoded`) + C. Строки
//! брифа A5 для сеток (типы 4–7) — часть 3, в конце файла.
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[allow(dead_code)]
#[path = "shading/meshes.rs"]
mod meshes;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Error, Options, Rendered, Spent, render_measured};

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

fn page(media: &str, content: &str, shading: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    cases::sh_page(media, content, shading, objects, "")
}

/// Функция типа 4 на 10^4 операторов, A0 при 300 dpi, `/SM 0` — `Limit` `function_ops`.
#[test]
#[ignore]
fn calculator_function_hits_ops_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut program = String::from("{ ");
    for _ in 0..5_000 {
        program.push_str("dup pop ");
    }
    program.push_str("0 0 0 }");
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let shading = cases::t2("/DeviceCMYK", "0 0 2384 3370", "true true", "6 0 R", "");
    let bytes = cases::sh_page(
        "0 0 2384 3370",
        "/GS0 gs /Sh0 sh",
        &shading,
        vec![function],
        " /ExtGState << /GS0 << /SM 0 >> >>",
    );
    let r = run(&bytes, &Options::new(300));
    assert_eq!(limit(&r).0, "function_ops");
}

/// Ось 10^9 pt (§7.6) и радиусы 10^9 с центром вне страницы — без паники, `Ok` или
/// `Limit`; у `Ok` пик в формуле.
#[test]
#[ignore]
fn huge_axis_and_radii() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let list = [
        cases::t2(
            "/DeviceCMYK",
            "-1000000000 0 1000000000 50",
            "true true",
            cases::FL,
            "",
        ),
        cases::t2(
            "/DeviceCMYK",
            "0 0 1000000000 0",
            "false false",
            cases::FL,
            "",
        ),
        cases::t3(
            "/DeviceCMYK",
            "-500 300 1000000000 -400 300 1000000000",
            "true true",
            cases::FL,
            "",
        ),
        cases::t3(
            "/DeviceCMYK",
            "1000000000 1000000000 0 -1000000000 5 1000000000",
            "true true",
            cases::FL,
            "",
        ),
    ];
    for (i, shading) in list.iter().enumerate() {
        for dpi in [72, 600] {
            let r = run(
                &page("0 0 595 842", "", shading, Vec::new()),
                &Options::new(dpi),
            );
            match &r.result {
                Ok(_) => check_peak(&format!("огромные {i} при {dpi}"), &r, true),
                Err(Error::Limit { .. }) => {}
                Err(e) => panic!("огромные {i} при {dpi}: {e}"),
            }
        }
    }
}

/// `/Sh0 sh` × 10^6 на странице 100 × 100 pt — `Limit` `pixels`, `spent` одинаков в двух
/// прогонах.
#[test]
#[ignore]
fn million_shadings_hit_pixel_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let shading = cases::t2("/DeviceCMYK", "0 0 100 0", "true true", cases::FL, "");
    let bytes = page(
        "0 0 100 100",
        &"/Sh0 sh ".repeat(1_000_000),
        &shading,
        Vec::new(),
    );
    let mut o = Options::new(72);
    o.limits.pixels = 100_000_000;
    let a = run(&bytes, &o);
    let b = run(&bytes, &o);
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent.pixels, b.spent.pixels);
    assert_eq!(limit(&a), limit(&b));
    check_peak("10^6 sh", &a, true);
}

/// 4·10⁵ мелких табличных функций (1 бит, 512 узлов, 64 байта данных; по шейдингу на
/// функцию, `sh` каждого; ревью дельты части 2, п. 2). Два прогона: «пила» с изломом в
/// каждом узле (разметка ~4 КиБ у функции, у всех вместе ~1,6 ГиБ) и монотонная ступень
/// (разметка пустая), остальное то же. Общий на страницу предел перевода цвета держит
/// разметку: пик первого прогона больше пика второго не больше чем на `cache` и запас `C`
/// формулы пика; память перевода цвета (кеш и разметка) — не больше двух `cache`.
#[test]
#[ignore]
fn many_small_marked_functions_bounded() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let count = 400_000usize;
    let mut o = Options::new(72);
    // Предел перевода цвета — 16 МиБ: разметки хватает на ~4·10³ функций.
    o.color.cache = 16 << 20;
    o.content.items = 32_000_000;
    let cache = o.color.cache as u64;
    let run_with = |data: &[u8]| {
        let mut pdf = Pdf::new(
            "0 0 1 1",
            &(0..count).map(|k| format!("/S{k} sh ")).collect::<String>(),
        );
        let names: String = (0..count)
            .map(|k| format!("/S{k} {} 0 R ", 5 + 2 * k))
            .collect();
        pdf.resources = format!("/Shading << {names}>>");
        for k in 0..count {
            pdf.objects.push(
                format!(
                    "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] \
                     /Extend [true true] /Function {} 0 R >>",
                    6 + 2 * k
                )
                .into_bytes(),
            );
            pdf.objects.push(stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [512] /BitsPerSample 1",
                data,
            ));
        }
        let limits = ifpdf_model::Limits {
            entries: 1_000_000,
            chain_entries: 1_000_000,
            ..ifpdf_model::Limits::default()
        };
        let doc =
            ifpdf_model::Document::open(ifpdf_model::Bytes::from(pdf.bytes()), &limits).unwrap();
        let start = std::time::Instant::now();
        let r = run_doc(&doc, &o);
        eprintln!("4·10⁵ функций: {:?}", start.elapsed());
        assert!(r.result.is_ok(), "{:?}", r.result.as_ref().err());
        assert!(
            r.spent.color.memory <= 2 * cache,
            "память перевода цвета {} > 2 × cache {cache}",
            r.spent.color.memory
        );
        check_peak("4·10⁵ функций", &r, true);
        r
    };
    let saw = run_with(&[0x55; 64]);
    let step: Vec<u8> = (0..64).map(|k| if k < 32 { 0 } else { 0xff }).collect();
    let flat = run_with(&step);
    eprintln!(
        "пик: «пила» {} МиБ, ступень {} МиБ",
        saw.peak >> 20,
        flat.peak >> 20
    );
    assert!(
        saw.peak <= flat.peak + cache + C,
        "пик «пилы» {} > ступень {} + cache {cache} + {C}",
        saw.peak,
        flat.peak
    );
}

/// Табличная функция на 64 МиБ отсчётов и `/Sh0 sh` × 10^3 на 100 × 100 pt (ревью диффа
/// части 2, п. 1; повторное ревью, п. 1): проверка монотонности на каждом уровне деления
/// не обходит отсчёты куска — разметка считается один раз, при первом запросе, запрос —
/// двоичным поиском (обход отсчётов — порядка 64·2^20 чтений на запрос каждого `sh`).
/// Четыре вида: `/Order 1` с одним выходом и 9 выходов («решётка», DeviceN) — 8 бит,
/// «пила» с периодом 2^20 узлов (немонотонна на кусках шире полупериода); `/Order 1` с
/// 1 битом на отсчёт (2^29 узлов, «меандр» с тем же периодом; ревью дельты, п. 6);
/// `/Order 3` («решётка») — 32 бита, строго растёт (обход не обрывается на «неизвестно»
/// у выброса кубики).
/// «Решётка» — в «черновике». Время каждого ограничено, `Ok` или `Limit`; у `Ok` пик в
/// формуле.
#[test]
#[ignore]
fn huge_sampled_function_time_bounded() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let half = 1usize << 19;
    let saw = |k: usize| {
        let phase = k % (2 * half);
        let rise = if phase < half {
            phase
        } else {
            2 * half - phase
        };
        (rise * 255 / half) as u8
    };
    let inks: Vec<String> = (0..9).map(|j| format!("/Ink{j}")).collect();
    let nine = format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", inks.join(" "));
    for (name, outputs, bits, space) in [
        ("Order 1", 1, 8, "/DeviceGray"),
        ("1 бит", 1, 1, "/DeviceGray"),
        ("Order 3", 1, 32, "/DeviceGray"),
        ("9 выходов", 9, 8, nine.as_str()),
    ] {
        let size = (64usize << 20) * 8 / outputs / bits;
        let data: Vec<u8> = match bits {
            32 => (0..size as u32)
                .flat_map(|k| (k * 255).to_be_bytes())
                .collect(),
            // Меандр: узлы k с (k / 2^19) нечётным — 1; байт — восемь узлов.
            1 => (0..size / 8)
                .map(|byte| if (byte * 8 / half) % 2 == 1 { 0xff } else { 0 })
                .collect(),
            _ => (0..size * outputs).map(|k| saw(k / outputs)).collect(),
        };
        let range = vec!["0 1"; outputs].join(" ");
        let extra = if bits == 32 { " /Order 3" } else { "" };
        let function = stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [{size}] /BitsPerSample {bits}{extra}"
            ),
            &data,
        );
        drop(data);
        // Запасная функция DeviceN: 9 входов → 4 выхода.
        let tint = stream(
            &format!(
                "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                ["0 1"; 9].join(" ")
            ),
            b"{ pop pop pop pop pop }",
        );
        let shading = cases::t2(space, "0 0 100 0", "true true", "6 0 R", "");
        let bytes = page(
            "0 0 100 100",
            &"/Sh0 sh ".repeat(1_000),
            &shading,
            vec![function, tint],
        );
        let mut o = Options::new(72);
        o.draft = outputs > 1 || bits == 32;
        let start = std::time::Instant::now();
        let r = run(&bytes, &o);
        let elapsed = start.elapsed();
        eprintln!("64 МиБ отсчётов, {name} × 10^3 sh: {elapsed:?}");
        match &r.result {
            Ok(_) => check_peak(name, &r, true),
            Err(Error::Limit { what, need, limit }) => {
                eprintln!("{name}: предел {what}, нужно {need}, предел {limit}");
            }
            Err(e) => panic!("{name}: {e}"),
        }
        assert!(
            elapsed < std::time::Duration::from_secs(60),
            "64 МиБ отсчётов, {name} × 10^3 sh: {elapsed:?}"
        );
    }
}

/// Табличная функция, 4 выхода, «пила» с изломом в каждом узле (ревью диффа части 2,
/// повторное, п. 2): разметка для монотонности считается только по запросу шейдинга и
/// не входит в оценку памяти функции. Тинт-функция Separation на странице без шейдинга —
/// `Ok` при пределе `cache`, который вмещает данные, но не вместил бы разметку; та же
/// функция у шейдинга DeviceCMYK — разметка не помещается в остаток общего предела
/// страницы (ревью дельты, п. 2), монотонность «неизвестно», тоже `Ok`.
#[test]
fn sampled_marks_lazy() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let size = 1usize << 16;
    let data: Vec<u8> = (0..size * 4)
        .map(|k| if (k / 4) % 2 == 0 { 0 } else { 255 })
        .collect();
    let function = stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [{size}] /BitsPerSample 8"
        ),
        &data,
    );
    // Данные — 256 КиБ; изломы — 4·(2^16 − 2) пар по 8 байт, 2 МиБ.
    let mut o = Options::new(72);
    o.color.cache = 1 << 20;
    let mut pdf = Pdf::new("0 0 100 100", "/CS0 cs 0.5 scn 10 10 80 80 re f");
    pdf.resources = "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK 5 0 R] >>".into();
    pdf.objects.push(function.clone());
    let fill = run(&pdf.bytes(), &o);
    assert!(fill.result.is_ok(), "без шейдинга: {:?}", fill.result.err());
    // Немонотонна везде — деление до пикселя: страница 4 × 4 pt.
    let shading = cases::t2("/DeviceCMYK", "0 0 4 0", "false false", "6 0 R", "");
    let bytes = page("0 0 4 4", "", &shading, vec![function]);
    let shaded = run(&bytes, &o);
    assert!(
        shaded.result.is_ok(),
        "с шейдингом: {:?}",
        shaded.result.err()
    );
}

/// Вложенность рекурсий шейдинга — один предел на все (ревью диффа части 2, п. 14), в
/// потоке со стеком 2 МБ — без переполнения стека, `Ok` или `Limit`: (1) запасной путь
/// §7.6 с осью ~10^27 пикселей (CTM 10^18, `Coords` ±10^9); (2) самый глубокий из
/// найденных входов — касание изнутри на A0, функция типа 4 (деление до пикселя), `/SM
/// 0`, 150 dpi: вложенность 24 из [`ifpdf_render::SHADE_DEPTH`] (`measurements.md` §17).
#[test]
#[ignore]
fn deep_nesting_in_2mb_stack() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let far = page(
        "0 0 595 842",
        "1000000000 0 0 1000000000 0 0 cm 1000000000 0 0 1000000000 0 0 cm /Sh0 sh",
        &cases::t2(
            "/DeviceCMYK",
            "-1000000000 0 1000000000 1",
            "true true",
            cases::FL,
            "",
        ),
        Vec::new(),
    );
    let calc = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup mul dup 0.5 mul 0 0 }",
    );
    let tangent = cases::sh_page(
        "0 0 2384 3370",
        "/GS0 gs /Sh0 sh",
        &cases::t3(
            "/DeviceCMYK",
            "1192 1685 1000 1192 2685 10",
            "true true",
            "6 0 R",
            "",
        ),
        vec![calc],
        " /ExtGState << /GS0 << /SM 0 >> >>",
    );
    for (name, bytes, dpi) in [
        ("§7.6, 72 dpi", far.clone(), 72),
        ("§7.6, 600 dpi", far, 600),
        ("касание на A0, 150 dpi", tangent, 150),
    ] {
        let outcome = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || match run(&bytes, &Options::new(dpi)).result {
                Ok(_) => "Ok".to_string(),
                Err(Error::Limit { what, .. }) => format!("Limit {what}"),
                Err(e) => format!("ошибка {e}"),
            })
            .unwrap()
            .join()
            .expect("поток со стеком 2 МБ");
        eprintln!("вложенность, {name}: {outcome}");
        assert!(
            outcome == "Ok" || outcome.starts_with("Limit"),
            "{name}: {outcome}"
        );
    }
}

// ---------- часть 3: сетки 4–7 (бриф A5) ----------

/// Данные и словарь (без `/Length`) потока, собранного [`meshes::Mesh::stream`].
fn split_stream(obj: &[u8]) -> (String, Vec<u8>) {
    let find = |needle: &[u8]| obj.windows(needle.len()).position(|w| w == needle);
    let start = find(b"stream\n").unwrap() + 7;
    let end = find(b"\nendstream").unwrap();
    let dict_end = find(b" /Length").unwrap();
    (
        String::from_utf8_lossy(&obj[3..dict_end]).into_owned(),
        obj[start..end].to_vec(),
    )
}

/// Страница `media` с шейдингом-потоком `dict` + `data` (объект 5) и содержимым `content`.
fn mesh_page(media: &str, content: &str, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(stream(dict, data));
    pdf.bytes()
}

/// Патч типа 6 на прямоугольник с четырьмя цветами.
fn rect_patch(x0: f64, y0: f64, x1: f64, y1: f64) -> meshes::Record {
    meshes::Record {
        flag: Some(0),
        points: meshes::rect_points(x0, y0, x1, y1),
        colors: vec![
            vec![0.2, 0.0, 0.0, 0.0],
            vec![0.8, 0.0, 0.0, 0.0],
            vec![0.0, 0.6, 0.0, 0.0],
            vec![0.0, 0.0, 0.5, 0.0],
        ],
    }
}

/// Тип 6: 10^6 патчей на всю A4 при 600 dpi — `Limit` `pixels` или `shade_pieces`; пик в
/// формуле. Предел `pixels` снижен до 2^33, чтобы прогон шёл секунды, а не минуты.
#[test]
#[ignore]
fn million_patches_hit_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        xy: (0.0, 1000.0),
        ..meshes::Mesh::cmyk(6)
    };
    let (dict, one) = split_stream(&m.stream(&[rect_patch(0.0, 0.0, 595.0, 842.0)]));
    let data = one.repeat(1_000_000);
    let bytes = mesh_page("0 0 595 842", "/Sh0 sh", &dict, &data);
    drop(data);
    let mut o = Options::new(600);
    o.limits.pixels = 1 << 33;
    let r = run(&bytes, &o);
    let (what, _, _) = limit(&r);
    assert!(what == "pixels" || what == "shade_pieces", "{what}");
    check_peak("10^6 патчей", &r, true);
}

/// Тип 4: треугольник со сторонами больше 2^21 `fixed` при 600 dpi (§11.3) — `Ok` или
/// `Limit` `shade_pieces`, без паники.
#[test]
#[ignore]
fn huge_triangle() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        bpc: 32,
        xy: (-200000.0, 200000.0),
        ..meshes::Mesh::cmyk(4)
    };
    let records = meshes::triangles(&[[
        ((-100000.0, -100000.0), vec![0.1, 0.0, 0.0, 0.0]),
        ((100000.0, -90000.0), vec![0.9, 0.3, 0.0, 0.0]),
        ((300.0, 100000.0), vec![0.0, 0.8, 0.2, 0.0]),
    ]]);
    let (dict, data) = split_stream(&m.stream(&records));
    let bytes = mesh_page("0 0 595 842", "/Sh0 sh", &dict, &data);
    let r = run(&bytes, &Options::new(600));
    match &r.result {
        Ok(_) => check_peak("треугольник 2^21", &r, true),
        Err(Error::Limit { what, .. }) => assert_eq!(*what, "shade_pieces"),
        Err(e) => panic!("треугольник 2^21: {e}"),
    }
}

/// Тип 5: `VerticesPerRow` 2 147 483 647 при 1 КБ данных — ошибка до выделения (жалоба,
/// как gs: данных меньше ряда, `measurements.md`, «Часть 3»); «черновик» — `Ok`, пусто.
#[test]
#[ignore]
fn huge_row_fails_before_allocation() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dict = "/ShadingType 5 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 \
                /BitsPerComponent 16 /Decode [0 100 0 100 0 1 0 1 0 1 0 1] \
                /VerticesPerRow 2147483647";
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", dict, &[0x5a; 1024]);
    let r = run(&bytes, &Options::new(72));
    match &r.result {
        Err(Error::NotReady(_)) => {}
        other => panic!("ждали отказ, вышло {:?}", other.as_ref().err()),
    }
    check_peak("VerticesPerRow 2^31", &r, false);
    let mut draft = Options::new(72);
    draft.draft = true;
    let r = run(&bytes, &draft);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    check_peak("VerticesPerRow 2^31, черновик", &r, true);
}

/// Сетка — Flate-бомба на 10^9 байт: `Limit` `shade_bytes`, распаковано не больше
/// предела + 1.
#[test]
#[ignore]
fn flate_mesh_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dict = "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 \
                /BitsPerComponent 16 /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1 0 1 0 1] \
                /Filter /FlateDecode";
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", dict, &zeros_zlib(1_000_000_000));
    let r = run(&bytes, &Options::new(72));
    let (what, _, limit_value) = limit(&r);
    assert_eq!(what, "shade_bytes");
    assert!(
        r.spent.shade_bytes <= limit_value + 1,
        "{}",
        r.spent.shade_bytes
    );
    check_peak("Flate-сетка", &r, true);
}

/// Паттерн-шейдинг типа 6 (сетка ~10 МБ) — заливка 10^5 путей: `Ok` или `Limit`
/// (`shade_bytes` считает с повторами, Р13); кеш сеток страницы — в пределе памяти.
#[test]
#[ignore]
fn pattern_mesh_many_fills() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        xy: (0.0, 1000.0),
        ..meshes::Mesh::cmyk(6)
    };
    let (dict, one) = split_stream(&m.stream(&[rect_patch(10.0, 10.0, 11.0, 11.0)]));
    let data = one.repeat(10_000_000 / one.len());
    let mut content = String::from("/Pattern cs /P0 scn");
    for i in 0..100_000 {
        let x = (i % 300) as f64 * 0.3;
        let y = (i / 300) as f64 * 0.3;
        content.push_str(&format!(" {x:.1} {y:.1} 5 5 re f"));
    }
    let mut pdf = Pdf::new("0 0 100 100", &content);
    pdf.resources = "/Pattern << /P0 5 0 R >>".into();
    pdf.objects
        .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
    pdf.objects.push(stream(&dict, &data));
    let bytes = pdf.bytes();
    drop(data);
    let r = run(&bytes, &Options::new(72));
    match &r.result {
        Ok(_) => check_peak("паттерн-сетка × 10^5", &r, true),
        Err(Error::Limit { what, .. }) => {
            eprintln!("паттерн-сетка × 10^5: Limit {what}");
            check_peak("паттерн-сетка × 10^5", &r, false);
        }
        Err(e) => panic!("паттерн-сетка × 10^5: {e}"),
    }
}

/// 10^5 сложенных и вырожденных патчей типа 7 — без паники.
#[test]
#[ignore]
fn folded_tensor_patches() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        xy: (0.0, 1000.0),
        ..meshes::Mesh::cmyk(7)
    };
    let mut rng = Lcg(0x5119_00a5);
    let mut records = Vec::new();
    for i in 0..100_000u32 {
        let mut points: Vec<(f64, f64)> = (0..16)
            .map(|_| (rng.unit() * 100.0, rng.unit() * 100.0))
            .collect();
        if i % 3 == 0 {
            // Вырожденный: все точки в одной.
            points = vec![(50.0, 50.0); 16];
        }
        records.push(meshes::Record {
            flag: Some(0),
            points,
            colors: (0..4)
                .map(|k| vec![0.25 * k as f64, 0.5, 0.0, 0.0])
                .collect(),
        });
    }
    let (dict, data) = split_stream(&m.stream(&records));
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", &dict, &data);
    for dpi in [72, 300] {
        let r = run(&bytes, &Options::new(dpi));
        match &r.result {
            Ok(_) => check_peak("10^5 сложенных патчей", &r, true),
            Err(Error::Limit { .. }) => {}
            Err(e) => panic!("10^5 сложенных патчей при {dpi}: {e}"),
        }
    }
}

/// Тип 5 (ревью диффа части 3, п. 1): Flate-сетка из 16 МиБ нулей, вершина — один байт
/// (`BitsPerCoordinate 1`, `BitsPerComponent 1`, `DeviceGray`), `VerticesPerRow` = N/2 —
/// два ряда по 2^23 вершин. Ряды рисования — точка устройства (16 байт) и компонента
/// (4 байта) на вершину, два ряда — в оценке памяти до чтения: `Ok` с пиком в формуле;
/// предел `memory` ниже оценки — `Limit memory` до выделения рядов.
#[test]
#[ignore]
fn lattice_long_rows_counted() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n: u64 = 16 << 20;
    let dict = format!(
        "/ShadingType 5 /ColorSpace /DeviceGray /BitsPerCoordinate 1 /BitsPerComponent 1 \
         /Decode [0 1 0 1 0 1] /VerticesPerRow {} /Filter /FlateDecode",
        n / 2
    );
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", &dict, &zeros_zlib(n));
    let rows = 2 * (n / 2) * (16 + 4);
    let r = run(&bytes, &Options::new(72));
    assert!(r.result.is_ok(), "{:?}", r.result.as_ref().err());
    assert!(
        r.spent.memory >= rows,
        "оценка {} < рядов {rows}",
        r.spent.memory
    );
    check_peak("решётка 2 × 2^23", &r, true);
    let mut o = Options::new(72);
    o.limits.memory = rows;
    let r = run(&bytes, &o);
    let (what, need, _) = limit(&r);
    assert_eq!(what, "memory");
    assert!(need > rows, "{need}");
    eprintln!(
        "решётка 2 × 2^23, предел memory {} МиБ: Limit memory, пик {} МиБ",
        rows >> 20,
        r.peak >> 20
    );
    assert!(r.peak < rows, "ряды выделены до отказа: пик {}", r.peak);
}

/// Поток zlib из `n` нулей (как `tests/image_bombs.rs`): фиксированный Хаффман, литерал
/// 0 и копии 258 байт на расстоянии 1 (RFC 1951, §3.2.6); adler32 нулей —
/// (n mod 65521) << 16 | 1.
fn zeros_zlib(n: u64) -> Vec<u8> {
    struct Bits(Vec<u8>, u64, u32);
    impl Bits {
        fn put(&mut self, value: u64, len: u32) {
            self.1 |= value << self.2;
            self.2 += len;
            while self.2 >= 8 {
                self.0.push(self.1 as u8);
                self.1 >>= 8;
                self.2 -= 8;
            }
        }
        fn code(&mut self, code: u32, len: u32) {
            let reversed = code.reverse_bits() >> (32 - len);
            self.put(u64::from(reversed), len);
        }
    }
    let mut bits = Bits(vec![0x78, 0x01], 0, 0);
    bits.put(1, 1);
    bits.put(1, 2);
    bits.code(0x30, 8);
    let mut left = n - 1;
    while left > 0 {
        let len = left.min(258);
        if len == 258 {
            bits.code(0xC5, 8);
            bits.code(0, 5);
        } else {
            for _ in 0..len {
                bits.code(0x30, 8);
            }
        }
        left -= len;
    }
    bits.code(0, 7);
    if bits.2 > 0 {
        bits.put(0, 8 - bits.2);
    }
    let mut out = bits.0;
    out.extend_from_slice(&((((n % 65521) as u32) << 16) | 1).to_be_bytes());
    out
}

// ---- A5 S1-28: решётка (Ф1, Ц9, Ф3) ----

/// RSS-заменитель: пик счётного распределителя меньше 1 ГиБ (бриф S1-28 A5).
const GIB: u64 = 1 << 30;

/// Табличная функция из `n` нулевых байт отсчётов в FlateDecode (`zeros_zlib`).
fn zero_table(domain: &str, range: &str, size: &str, bits: u32, extra: &str, n: u64) -> Vec<u8> {
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{size}] \
             /BitsPerSample {bits}{extra} /Filter /FlateDecode"
        ),
        &zeros_zlib(n),
    )
}

/// DeviceN на `n` красок `/Bn…` с запасным DeviceCMYK (объект 7: `n − 4` раз `pop`).
fn devicen(n: usize) -> (String, Vec<u8>) {
    let names: Vec<String> = (0..n).map(|j| format!("/Bn{j}")).collect();
    let tint = stream(
        &format!(
            "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
            vec!["0 1"; n].join(" ")
        ),
        format!("{{ {}}}", "pop ".repeat(n - 4)).as_bytes(),
    );
    (
        format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" ")),
        tint,
    )
}

/// Страница A4 с шейдингом `shading` при `/SM 0`.
fn a4(shading: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    cases::sh_page(
        "0 0 595 842",
        "/S0 gs",
        shading,
        objects,
        " /ExtGState << /S0 << /SM 0 >> >>",
    )
}

fn type1(space: &str) -> String {
    format!(
        "<< /ShadingType 1 /ColorSpace {space} /Domain [0 1 0 1] /Matrix [595 0 0 842 0 0] \
         /Function 6 0 R >>"
    )
}

/// `Limit` `function_ops` или `Ok` (пик в формуле); пик < 1 ГиБ.
fn ops_or_ok(name: &str, r: &Run) {
    match &r.result {
        Ok(_) => check_peak(name, r, true),
        Err(Error::Limit { what, need, limit }) => {
            assert_eq!(*what, "function_ops", "{name}");
            eprintln!("{name}: предел {what}, нужно {need}, предел {limit}");
        }
        Err(e) => panic!("{name}: {e}"),
    }
    assert!(r.peak < GIB, "{name}: пик {}", r.peak);
}

/// Ф1: тип 1, `Size [4096 4096]`, 8 бит; `Size [2 16777216]`, 1 бит (2²⁴ рядов); `Size
/// [256 256]`, n = 64, 1 бит (перебор выходов). A4 при 300 dpi, `/SM 0`.
#[test]
#[ignore]
fn f1_lattice_bombs() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let o = Options::new(300);
    let gray = zero_table("0 1 0 1", "0 1", "4096 4096", 8, "", 4096 * 4096);
    let r = run(&a4(&type1("/DeviceGray"), vec![gray]), &o);
    ops_or_ok("Ф1 4096 × 4096", &r);
    let rows = zero_table("0 1 0 1", "0 1", "2 16777216", 1, "", 2 * (1 << 24) / 8);
    let r = run(&a4(&type1("/DeviceGray"), vec![rows]), &o);
    ops_or_ok("Ф1 2 × 2²⁴", &r);
    let (space, tint) = devicen(64);
    let range = vec!["0 1"; 64].join(" ");
    let outputs = zero_table("0 1 0 1", &range, "256 256", 1, "", 256 * 256 * 64 / 8);
    let r = run(&a4(&type1(&space), vec![outputs, tint]), &o);
    match &r.result {
        // DeviceN шире 32 красок (ISO 32000-1 прил. C) — свой отказ до функции.
        Err(Error::NotReady(m)) => eprintln!("Ф1 n = 64: {m:?}"),
        _ => ops_or_ok("Ф1 n = 64", &r),
    }
    assert!(r.peak < GIB);
}

/// Ц9: тип 2, `Size [1048576]`, n = 32, 1 бит; A4 при 300 dpi, `/SM 0`.
#[test]
#[ignore]
fn c9_lattice_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (space, tint) = devicen(32);
    let range = vec!["0 1"; 32].join(" ");
    let f = zero_table("0 1", &range, "1048576", 1, "", (1 << 20) * 32 / 8);
    let shading = cases::t2(&space, "0 0 595 0", "true true", "6 0 R", "");
    let r = run(&a4(&shading, vec![f, tint]), &Options::new(300));
    ops_or_ok("Ц9 2²⁰ × 32", &r);
}

/// Ф3: `Size [4096 4096]`, n = 32, 1 бит, `Order 3` (кеш gs ≈ 38,6 ГБ — gs не
/// запускать): обычный режим — `NotReady` без вычисления функции; «черновик» — `Limit`
/// `function_ops` или `Ok`; пик < 1 ГиБ.
#[test]
#[ignore]
fn f3_lattice_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (space, tint) = devicen(32);
    let range = vec!["0 1"; 32].join(" ");
    let f = zero_table(
        "0 1 0 1",
        &range,
        "4096 4096",
        1,
        " /Order 3",
        4096 * 4096 * 32 / 8,
    );
    let bytes = a4(&type1(&space), vec![f, tint]);
    let mut o = Options::new(300);
    let r = run(&bytes, &o);
    match &r.result {
        Err(Error::NotReady(m)) => assert!(
            m.iter()
                // Вид — первый по порядку предиката: n > 8 — «Ц9-3», иначе «Ф3».
                .any(|m| m.task == "R9 approximate"
                    && m.kinds.iter().any(|k| k == "F3" || k == "Ts9-3")),
            "{m:?}"
        ),
        other => panic!(
            "ждали NotReady «R9 приближённо», вышло {:?}",
            other.as_ref().map(|_| ())
        ),
    }
    // Функция шейдинга не вычислялась: работа функций та же, что у страницы с крошечной
    // таблицей того же вида (считается только запасная функция DeviceN — маска пластин).
    let (space_small, tint_small) = devicen(32);
    let tiny = zero_table("0 1 0 1", &range, "4 4", 1, " /Order 3", 4 * 4 * 32 / 8);
    let small = run(&a4(&type1(&space_small), vec![tiny, tint_small]), &o);
    assert!(matches!(small.result, Err(Error::NotReady(_))));
    assert_eq!(
        r.spent.color.function_ops, small.spent.color.function_ops,
        "обычный режим вычислял функцию шейдинга"
    );
    assert!(r.peak < GIB, "пик {}", r.peak);
    o.draft = true;
    let r = run(&bytes, &o);
    ops_or_ok("Ф3 черновик", &r);
}

/// Ревью диффа S1-28, п. 5: Ф3 с `Decode` шире `Range` — `Order 3`, `Size [4096 4096]`,
/// n = 32, 1 бит, `Decode [0 2 …]`, `Range [0 1 …]`, нули (все узлы внутри — проверка
/// `ORDER3_DECODE` перебирает все 2²⁴·32 отсчёта). Обычный режим — `NotReady` без
/// вычисления функции и без проверки (работа функций — как у страницы с той же таблицей
/// при `Decode` = `Range`). «Черновик» на малой странице: работа проверки — в
/// `function_ops` до перебора, ровно 2²⁴ узлов × 32 выхода × 1 чтение больше, чем у той же
/// таблицы при `Decode` = `Range` (вычисления те же: узлы — нули).
#[test]
#[ignore]
fn f3_decode_scan_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (space, tint) = devicen(32);
    let range = vec!["0 1"; 32].join(" ");
    let table = |decode: &str| {
        zero_table(
            "0 1 0 1",
            &range,
            "4096 4096",
            1,
            &format!(" /Order 3 /Decode [{decode}]"),
            4096 * 4096 * 32 / 8,
        )
    };
    let wide = table(&vec!["0 2"; 32].join(" "));
    let plain = table(&range);
    let mut o = Options::new(300);
    let normal =
        |f: &[u8], o: &Options| run(&a4(&type1(&space), vec![f.to_vec(), tint.clone()]), o);
    let (a, b) = (normal(&wide, &o), normal(&plain, &o));
    for r in [&a, &b] {
        assert!(
            matches!(&r.result, Err(Error::NotReady(m)) if m.iter().any(|m| m.task == "R9 approximate")),
            "{:?}",
            r.result.as_ref().err()
        );
        assert!(r.peak < GIB, "пик {}", r.peak);
    }
    assert_eq!(
        a.spent.color.function_ops, b.spent.color.function_ops,
        "обычный режим проверял узлы"
    );
    // «Черновик»: страница 20 × 20 pt при 72 dpi — вычислений мало, итог `Ok`.
    o = Options::new(72);
    o.draft = true;
    let shading = |space: &str| {
        format!(
            "<< /ShadingType 1 /ColorSpace {space} /Domain [0 1 0 1] /Matrix [20 0 0 20 0 0] \
             /Function 6 0 R >>"
        )
    };
    let small = |f: &[u8]| {
        run(
            &page(
                "0 0 20 20",
                "",
                &shading(&space),
                vec![f.to_vec(), tint.clone()],
            ),
            &o,
        )
    };
    let (a, b) = (small(&wide), small(&plain));
    assert!(
        a.result.is_ok() && b.result.is_ok(),
        "{:?} {:?}",
        a.result.as_ref().err(),
        b.result.as_ref().err()
    );
    eprintln!(
        "Ф3 Decode шире, «черновик»: function_ops {} против {}",
        a.spent.color.function_ops, b.spent.color.function_ops
    );
    assert_eq!(
        a.spent.color.function_ops - b.spent.color.function_ops,
        (1u64 << 24) * 32,
        "работа проверки узлов не в function_ops"
    );
}

/// Находка ревью безопасности S1-28 (Р7): в работе вопроса Ф1 — 4 узла ячейки и чтения
/// отсчёта. Ф1 `Size [4096 8192]`, 12 бит (12 чтений на отсчёт — больше всех ширин), n = 1,
/// нули (монотонна — перебор без раннего выхода), пределы по умолчанию. Страница 2 × 2 pt
/// при 72 dpi: сторона не делится (§6.4: 2 px — одна часть), и первый вопрос — по всей
/// области: по x — ряды (8191) × ячейки (4095) × 2 направляющие, по y — то же; × 4 узла ×
/// 12 чтений ≈ 6,4·10⁹ > `function_ops` 2³² — `Limit` до перебора, `need` — потраченное до
/// вопроса + его работа. Счёт без множителя (≈ 1,3·10⁸) предел пропускал, и перебор шёл.
#[test]
#[ignore]
fn f1_reads_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h) = (4096u64, 8192u64);
    let f = zero_table(
        "0 1 0 1",
        "0 1",
        "4096 8192",
        12,
        "",
        (w * h * 12).div_ceil(8),
    );
    let shading = "<< /ShadingType 1 /ColorSpace /DeviceGray /Domain [0 1 0 1] \
                   /Matrix [2 0 0 2 0 0] /Function 6 0 R >>";
    let start = std::time::Instant::now();
    let r = run(&page("0 0 2 2", "", shading, vec![f]), &Options::new(72));
    let took = start.elapsed();
    let (what, need, cap) = limit(&r);
    assert_eq!(what, "function_ops");
    let spent = r.spent.color.function_ops;
    // Ряды × ячейки × направляющие по обоим входам.
    let rows = 2 * (w - 1) * (h - 1) * 2;
    let work = rows * 4 * 12;
    assert_eq!(need - spent, work, "работа вопроса не по формуле");
    assert!(
        spent + rows <= cap,
        "счёт без множителя тоже вышел за предел: {} > {cap}",
        spent + rows
    );
    assert!(r.peak < GIB, "пик {}", r.peak);
    eprintln!(
        "Ф1 12 бит 4096 × 8192: предел function_ops, нужно {need} (до вопроса {spent}), \
         предел {cap}; без множителя {}; {:.2} с, пик {} МиБ",
        spent + rows,
        took.as_secs_f64(),
        r.peak >> 20
    );
}

/// `/Sh0 sh` × 10 000 с функцией Ф1 `Size [64 64]` на странице 100 × 100 pt: итог (`Ok`
/// или предел страницы) и `spent` в двух прогонах одинаковы, пик при 10 000 `sh` — не
/// больше, чем при 100 (+1 МиБ).
#[test]
#[ignore]
fn many_f1_shadings_bounded() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let data: Vec<u8> = (0..64 * 64).map(|k| ((k * 37) % 251) as u8).collect();
    let f = stream(
        "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [64 64] /BitsPerSample 8",
        &data,
    );
    let shading = "<< /ShadingType 1 /ColorSpace /DeviceGray /Domain [0 1 0 1] \
                   /Matrix [100 0 0 100 0 0] /Function 6 0 R >>";
    let o = Options::new(72);
    let page_of = |n: usize| {
        page(
            "0 0 100 100",
            &"/Sh0 sh ".repeat(n),
            shading,
            vec![f.clone()],
        )
    };
    let small = run(&page_of(100), &o);
    let first = run(&page_of(10_000), &o);
    let second = run(&page_of(10_000), &o);
    assert!(small.result.is_ok(), "{:?}", small.result.as_ref().err());
    // 10 000 `sh`: `Ok` или предел страницы — одинаково в двух прогонах.
    for r in [&first, &second] {
        match &r.result {
            Ok(_) => {}
            Err(Error::Limit { what, need, limit }) => {
                eprintln!("10 000 sh: предел {what}, нужно {need}, предел {limit}")
            }
            Err(e) => panic!("10 000 sh: {e}"),
        }
    }
    let text = |r: &Run| r.result.as_ref().err().map(|e| e.to_string());
    assert_eq!(text(&first), text(&second));
    assert_eq!(first.spent, second.spent);
    eprintln!(
        "10 000 sh: пик {} КиБ, 100 sh: {} КиБ",
        first.peak >> 10,
        small.peak >> 10
    );
    assert!(
        first.peak <= small.peak + (1 << 20),
        "{} > {}",
        first.peak,
        small.peak
    );
}
