//! A5 прозрачности (бриф S1-20): пределы, бомбы, сверка памяти. `#[ignore]`, release, по
//! одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test transparency_bombs -- --ignored --test-threads=1
//! ```
//!
//! Счётный распределитель и формула пика — как `bombs.rs` (S1-14).
//!
//! 16 бит (бриф S1-30, A9) — тот же набор с `PDFE_BOMBS_BITS=16`: исход — по оценке ×2
//! (где она больше предела — `Limit` `memory` до выделения, иначе — как на 8 битах).
#![allow(unsafe_code)]

#[path = "text/bombfonts.rs"]
mod bombfonts;
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Spent, render_measured};

/// Прогон на 16 битах (`PDFE_BOMBS_BITS=16`, бриф S1-30, A9).
fn sixteen() -> bool {
    std::env::var("PDFE_BOMBS_BITS").is_ok_and(|v| v == "16")
}

/// Параметры рендера с разрядностью прогона.
fn opts(dpi: u32) -> Options {
    let mut o = Options::new(dpi);
    if sixteen() {
        o.bits = Bits::Sixteen;
    }
    o
}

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
    // К6 брифа S1-71: при `PDFE_BOMBS_DEVICES=1` тот же вход с теми же параметрами — на
    // устройствах RGB и серого, после замера пика; итог — `Ok` или `Err`, не паника.
    if std::env::var("PDFE_BOMBS_DEVICES").is_ok_and(|v| v == "1") {
        for process in [ifpdf_render::Process::Rgb, ifpdf_render::Process::Gray] {
            let o = common::robust::on_device(options, process);
            if let (Err(e), _, _) = render_measured(doc, &page, &o) {
                assert_ne!(e.code(), "render.options", "{process:?}: {e}");
            }
        }
    }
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

const A4: &str = "0 0 595 842";

/// Файл: страница `content` с ресурсами `resources` и объектами с номера 5.
fn file(media: &str, content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf.bytes()
}

fn form(dict: &str, content: &str) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form {dict}"),
        content.as_bytes(),
    )
}

fn pdf_limit(run: &Run) -> bool {
    matches!(&run.result, Err(Error::Pdf(e)) if e.kind == ifpdf_model::ErrorKind::Limit)
}

/// 1 025 вложенных форм с `/Group`, рамка 10 × 10 pt — `Limit` `depth` интерпретатора.
#[test]
#[ignore]
fn nested_groups_hit_depth() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 1025;
    let objects: Vec<Vec<u8>> = (0..n)
        .map(|i| {
            let next = if i + 1 < n {
                format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i)
            } else {
                String::new()
            };
            let content = if i + 1 < n {
                "0 0 0 1 k 0 0 10 10 re f /F Do"
            } else {
                ""
            };
            form(
                &format!("/BBox [0 0 10 10] /Group << /S /Transparency >> {next}"),
                content,
            )
        })
        .collect();
    let run = run(
        &file("0 0 10 10", "/F Do", "/XObject << /F 5 0 R >>", objects),
        &opts(72),
    );
    assert!(pdf_limit(&run), "{:?}", run.result.as_ref().err());
}

/// 200 вложенных групп на всю A4, заливка всей страницы на каждом уровне, 300 dpi,
/// 768 МиБ — `Limit` `memory` до выделения (около 13-го уровня).
#[test]
#[ignore]
fn nested_full_groups_hit_memory() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 200;
    let objects: Vec<Vec<u8>> = (0..n)
        .map(|i| {
            let next = if i + 1 < n {
                format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i)
            } else {
                String::new()
            };
            let content = if i + 1 < n {
                "0.1 0 0 0 k 0 0 595 842 re f /F Do"
            } else {
                "0.1 0 0 0 k 0 0 595 842 re f"
            };
            form(
                &format!("/BBox [0 0 595 842] /Group << /S /Transparency >> {next}"),
                content,
            )
        })
        .collect();
    let mut options = opts(300);
    options.limits.memory = 768 << 20;
    let run = run(
        &file(A4, "/F Do", "/XObject << /F 5 0 R >>", objects),
        &options,
    );
    let (what, need, limit) = limit(&run);
    assert_eq!(what, "memory");
    assert!(need > limit);
    check_peak("nested_full_groups_hit_memory", &run, true);
}

/// Форма с `/Group` на всю A4 и заливкой во всю рамку, `Do` × 10⁶, 72 dpi — `Limit`
/// `pixels`; работа одна в двух прогонах.
#[test]
#[ignore]
fn million_group_calls_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let objects = vec![form(
        "/BBox [0 0 595 842] /Group << /S /Transparency >>",
        "0 0 0 1 k 0 0 595 842 re f",
    )];
    let content = "/F Do\n".repeat(1_000_000);
    let bytes = file(A4, &content, "/XObject << /F 5 0 R >>", objects);
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak("million_group_calls_hit_pixels", &a, true);
}

/// `re B` на всю A4 с `ca` и `CA` 0,5 × 10⁶, 72 dpi (шаг 5в): у каждого — неявная
/// выбивающая группа §11.7.4.4 на рамке пути, у каждой второй — под маской; рамки и
/// обводка в счёт работы — `Limit` `pixels`; работа одна в двух прогонах.
#[test]
#[ignore]
fn million_fill_strokes_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let content =
        "/E gs 0 0 0 1 k 1 0 0 0 K 4 w 2 2 591 838 re B /N gs 2 2 591 838 re B\n".repeat(500_000);
    let bytes = file(
        A4,
        &content,
        "/ExtGState << /E << /ca 0.5 /CA 0.5 >> /N << /ca 0.5 /CA 0.3 /SMask << \
         /S /Luminosity /G 5 0 R >> >> >>",
        vec![mask_group()],
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak("million_fill_strokes_hit_pixels", &a, true);
}

/// 10⁵ обводок с `CA 0.5` пунктиром `[0.5 0.5]` поперёк A4, 300 dpi (шаг 5в): обводка —
/// объединение кусков (по 2 000 на обводку), память объединения в пределе заливки;
/// `Ok` или `Limit` после выделения плоскостей, пик в формуле, работа одна в двух
/// прогонах.
#[test]
#[ignore]
fn dashed_strokes_union_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/E gs 1 0 0 0 K 1 w [0.5 0.5] 0 d\n");
    for i in 0..100_000u32 {
        let y = 1.0 + f64::from(i % 8_400) * 0.1;
        content.push_str(&format!("0 {y:.1} m 595 {:.1} l S\n", 842.0 - y));
    }
    let bytes = file(A4, &content, "/ExtGState << /E << /CA 0.5 >> >>", vec![]);
    let a = run(&bytes, &opts(300));
    match &a.result {
        Ok(_) | Err(Error::Limit { .. }) => check_peak("dashed_strokes_union_bounded", &a, true),
        Err(e) => panic!("{e}"),
    }
    let b = run(&bytes, &opts(300));
    assert_eq!(a.spent, b.spent);
    eprintln!(
        "dashed_strokes_union_bounded: {:?}, work {}, pixels {}, обводок {}",
        a.result.as_ref().map(|_| ()).map_err(|e| e.to_string()),
        a.spent.work,
        a.spent.pixels,
        a.spent.strokes
    );
}

/// Один `S` из ~10⁷ штрихов пунктира с `CA 0.5`, 72 dpi, `limits.memory` 768 МиБ (ревью
/// диффа шага 5в, п. 3): под признаком куски копятся одним путём (`research/27` §17.3) —
/// его память в счёте `Spent::memory`, предел срабатывает на пути до заливки: `Limit`
/// `memory`, пик в формуле.
#[test]
#[ignore]
fn one_dashed_stroke_path_hits_memory() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/E gs 0 0 0 1 K 1 w 0 J [1 1] 0 d\n");
    // 297 штрихов на строку × 33 700 строк ≈ 10⁷.
    for i in 0..33_700u32 {
        let y = 1.0 + f64::from(i % 8_400) * 0.1;
        content.push_str(&format!("0 {y:.1} m 595 {y:.1} l\n"));
    }
    content.push_str("S\n");
    let bytes = file(A4, &content, "/ExtGState << /E << /CA 0.5 >> >>", vec![]);
    let mut options = opts(72);
    options.limits.memory = 768 << 20;
    let start = std::time::Instant::now();
    let run = run(&bytes, &options);
    eprintln!(
        "one_dashed_stroke_path_hits_memory: {:?}, {:.1} с, отрезков {}",
        limit(&run),
        start.elapsed().as_secs_f64(),
        run.spent.stroke_segments
    );
    assert_eq!(limit(&run).0, "memory");
    check_peak("one_dashed_stroke_path_hits_memory", &run, true);
    assert!(
        run.peak <= options.limits.memory + C,
        "пик {} > limits.memory {} + C",
        run.peak,
        options.limits.memory
    );
}

/// Изображение со своей `/SMask` на всю A4, `Do` × 10⁶, 72 dpi — `Limit` `pixels`
/// (ревью диффа шага 5а, п. 12): маска и группа изображения в счёт работы; работа одна
/// в двух прогонах.
#[test]
#[ignore]
fn million_smask_images_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /SMask 6 0 R",
        &[0, 0, 0, 255, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0],
    );
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[255, 128, 64, 0],
    );
    let content = "q 595 0 0 842 0 0 cm /Im Do Q\n".repeat(1_000_000);
    let bytes = file(A4, &content, "/XObject << /Im 5 0 R >>", vec![image, smask]);
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak("million_smask_images_hit_pixels", &a, true);
}

/// 10⁵ изображений со своей `/SMask` под маской состояния вперемешку с заливками под
/// другой маской (по 10 после каждого), 72 dpi (находка ревью безопасности по e1684d74): у каждого `gs` — свой
/// держатель маски; учёт масок под изображением со своей маской — без перебора, время
/// ограничено. `Ok`, работа одна в двух прогонах.
#[test]
#[ignore]
fn smask_images_between_masks_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /SMask 6 0 R",
        &[0, 0, 0, 255, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0],
    );
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[255, 128, 64, 0],
    );
    let group = |g: &str| {
        form(
            "/BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
            &format!("{g} g 0 0 10 10 re f"),
        )
    };
    let step = format!(
        "/M1 gs q 10 0 0 10 0 0 cm /Im Do Q /M2 gs 0 0 0 1 k\n{}",
        "0 0 3 3 re f\n".repeat(10)
    );
    let content = step.repeat(100_000);
    let resources = "/XObject << /Im 5 0 R >> /ExtGState << \
         /M1 << /SMask << /S /Luminosity /G 7 0 R >> >> \
         /M2 << /SMask << /S /Luminosity /G 8 0 R >> >> >>";
    let bytes = file(
        A4,
        &content,
        resources,
        vec![image, smask, group("0.5"), group("0.8")],
    );
    let start = std::time::Instant::now();
    let a = run(&bytes, &opts(72));
    let time = start.elapsed();
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    eprintln!(
        "smask_images_between_masks_bounded: {:.2} с",
        time.as_secs_f64()
    );
    // Без учёта по ключу (перебор масок на каждый объект) — 22 с, с ним — 3,9 с (M-серия,
    // release, `measurements.md`).
    assert!(time.as_secs() < 15, "{time:?}");
    check_peak("smask_images_between_masks_bounded", &a, true);
}

/// Глиф Type 3 с `d1` из 10⁶ заливок 1 × 1 под компоновщиком, 72 dpi (ревью диффа
/// шагов 5а и 5б, п. 3): заливки глифа с кэшем копятся до его конца — части сливаются
/// через каждые 256, память в формуле; `Ok`, работа одна в двух прогонах.
#[test]
#[ignore]
fn type3_glyph_million_fills() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut proc = String::from("1000 0 0 0 1000 1000 d1\n");
    for i in 0..1_000_000u32 {
        proc.push_str(&format!("{} {} 1 1 re f\n", (i * 7) % 990, (i * 13) % 990));
    }
    let glyph = stream("", proc.as_bytes());
    let font = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
          /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
          /Widths [1000] /Resources << >> >>"
        .to_vec();
    let content = "/H gs 0 0 0 1 k BT /T 200 Tf 50 300 Td (a) Tj ET\n";
    let bytes = file(
        A4,
        content,
        "/ExtGState << /H << /ca 0.5 >> >> /Font << /T 6 0 R >>",
        vec![glyph, font],
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    check_peak("type3_glyph_million_fills", &a, true);
}

/// Встроенный Liberation Sans: объекты 5 (программа), 6 (описатель), 7 (шрифт).
fn sans_objects() -> Vec<Vec<u8>> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");
    let program = std::fs::read(&path).expect("Liberation Sans");
    vec![
        stream(&format!("/Length1 {}", program.len()), &program),
        b"<< /Type /FontDescriptor /FontName /LiberationSans /Flags 32 \
          /FontBBox [-543 -303 1301 980] /ItalicAngle 0 /Ascent 905 /Descent -212 \
          /CapHeight 729 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans \
          /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
            .to_vec(),
    ]
}

/// Показ из 10⁵ глифов «I» режима 2 под компоновщиком (`ca CA 0.5`, `TK` false), A4 при
/// 600 dpi; строка повёрнута на 45°, `TJ` разносит глифы по всей диагонали страницы —
/// рамка показа размером со страницу (ревью безопасности 9bb13c1c: объединение показа
/// битмапом общей рамки через каждые 256 глифов — O(глифов × площадь)). Режим gs — путь
/// всего показа одним объектом; по стандарту — глиф за глифом со сверкой перекрытий. Оба
/// — `Ok`, пик в формуле, время — не больше 4 времён той же страницы без компоновщика
/// плюс 2 с (замер: 1,1 и 2,0 с против 0,85 с; объединение битмапом — 10,8 с).
#[test]
#[ignore]
fn text_show_scattered_glyphs() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // Глиф «I» — 278/1000 em (прямоугольник: путь показа — в пределе `edges`); кегль 6:
    // шаг вдоль строки — (278 − n) · 6 / 1000 pt.
    let mut tj = String::from("[");
    let mut x = 0i64;
    for i in 0..100_000i64 {
        let next = (i * 7919) % 1000;
        let n = 278 - (next - x) * 1000 / 6;
        tj.push_str(&format!("(I) {n} "));
        x = next;
    }
    tj.push_str("(I)] TJ");
    let page = |gstate: &str, resources: &str| {
        let content = format!(
            "{gstate}0 1 0 0 k 0 0 0 1 K 0.5 w BT /F 6 Tf 2 Tr \
             0.7071 0.7071 -0.7071 0.7071 30 20 Tm {tj} ET\n"
        );
        file(
            A4,
            &content,
            &format!("{resources}/Font << /F 7 0 R >>"),
            sans_objects(),
        )
    };
    let start = std::time::Instant::now();
    let plain = run(&page("", ""), &opts(600));
    let base = start.elapsed();
    assert!(plain.result.is_ok(), "{:?}", plain.result.as_ref().err());
    eprintln!("без компоновщика: {base:?}");
    let bytes = page(
        "/E gs ",
        "/ExtGState << /E << /ca 0.5 /CA 0.5 /TK false >> >> ",
    );
    for gs in [true, false] {
        let mut options = opts(600);
        options.gs_mode = gs;
        let start = std::time::Instant::now();
        let a = run(&bytes, &options);
        let spent = start.elapsed();
        eprintln!("режим gs {gs}: {spent:?}");
        assert!(
            a.result.is_ok(),
            "режим gs {gs}: {:?}",
            a.result.as_ref().err()
        );
        check_peak(
            &format!("text_show_scattered_glyphs, режим gs {gs}"),
            &a,
            true,
        );
        assert!(
            spent <= base * 4 + std::time::Duration::from_secs(2),
            "режим gs {gs}: {spent:?} против {base:?} без компоновщика"
        );
    }
}

/// Один `Tj` из глифов «@» режима 2 под компоновщиком в режиме gs (ревью безопасности
/// f2d1bce6): путь всего показа держится, пока его заливают и обводят, — его байты в памяти
/// страницы. Страница 100 × 100 pt, 72 dpi, плоскости малы. 2·10⁴ глифов под страницей:
/// растр отсекает их сразу, память — почти один путь (без его учёта пик выходит из
/// формулы); 2 000 глифов на странице — путь и растр. Оба — `Ok`, пик в формуле.
#[test]
#[ignore]
fn text_show_path_held() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (n, y) in [(20_000, -1000), (2_000, 40)] {
        let show = "@".repeat(n);
        let content = format!(
            "/E gs 0 1 0 0 k 0 0 0 1 K 0.2 w BT /F 4 Tf 2 Tr -2.4 Tc 1 0 0 1 10 {y} Tm ({show}) \
             Tj ET\n"
        );
        let bytes = file(
            "0 0 100 100",
            &content,
            "/ExtGState << /E << /ca 0.5 /CA 0.5 >> >> /Font << /F 7 0 R >>",
            sans_objects(),
        );
        let mut options = opts(72);
        options.gs_mode = true;
        let a = run(&bytes, &options);
        assert!(
            a.result.is_ok(),
            "{n} глифов: {:?}",
            a.result.as_ref().err()
        );
        check_peak(&format!("text_show_path_held, {n} глифов"), &a, true);
    }
}

/// TrueType из [`bombfonts::tiny_truetype`], у которого глиф 1 (код 65) — гребёнка из
/// `teeth` зубцов: прямоугольник шириной 2 единицы с шагом 6, высота 200 (`glyf`, `loca`,
/// `maxp` — спецификация OpenType, `https://learn.microsoft.com/typography/opentype/spec/`).
fn comb_truetype(teeth: u16) -> Vec<u8> {
    let be16 = |v: i32| (v as u16).to_be_bytes();
    let mut glyph = Vec::new();
    for v in [i32::from(teeth), 0, 0, 6 * i32::from(teeth), 200] {
        glyph.extend_from_slice(&be16(v)); // контуров, рамка
    }
    for i in 0..i32::from(teeth) {
        glyph.extend_from_slice(&be16(4 * i + 3)); // конец контура
    }
    glyph.extend_from_slice(&be16(0)); // инструкций
    glyph.extend(std::iter::repeat_n(1u8, 4 * usize::from(teeth))); // на кривой, int16
    // Точки зубца i: (6i, 0), (6i + 2, 0), (6i + 2, 200), (6i, 200) — приращения.
    let mut x = 0;
    for i in 0..i32::from(teeth) {
        for to in [6 * i, 6 * i + 2, 6 * i + 2, 6 * i] {
            glyph.extend_from_slice(&be16(to - x));
            x = to;
        }
    }
    let mut y = 0;
    for _ in 0..teeth {
        for to in [0, 0, 200, 200] {
            glyph.extend_from_slice(&be16(to - y));
            y = to;
        }
    }
    let tables: Vec<([u8; 4], Vec<u8>)> = bombfonts::tables(&bombfonts::tiny_truetype())
        .into_iter()
        .map(|(tag, mut data)| {
            match &tag {
                b"glyf" => data = glyph.clone(),
                b"loca" => {
                    data = [0u32, 0, glyph.len() as u32]
                        .iter()
                        .flat_map(|v| v.to_be_bytes())
                        .collect();
                }
                b"maxp" => {
                    data[6..8].copy_from_slice(&be16(4 * i32::from(teeth)));
                    data[8..10].copy_from_slice(&be16(i32::from(teeth)));
                }
                _ => {}
            }
            (tag, data)
        })
        .collect();
    bombfonts::assemble(&tables)
}

/// Сверка перекрытий глифов (ревью диффа шага 5г, п. 1): «гребёнка» из 800 зубцов (3 200
/// рёбер; зубец 1,7 px с шагом 5 px, 167 строк), 72 глифа друг на друге (`Tc` = −ширина),
/// режим 2, `ca CA 0.5`, `0.001 w`, 600 dpi, страница 500 × 40 pt.
/// - `TK` false, одна краска — перекрытие при втором глифе: запись, дальше сверки нет;
/// - `TK` true, заливка C и обводка K — заливка поверх обводки предыдущего накрыта своей
///   обводкой: записи нет, сверка с 64 последними глифами идёт до конца (их копии — сотни
///   МиБ): байты — в памяти страницы (пик в формуле), пересечения — в работе;
/// - то же при `limits.memory` 96 МиБ — `Limit` `memory` до выделения копии (замер: TK
///   false 5,8 с, пик 36 МиБ; TK true 14,7 с, пик 206 МиБ при оценке 219; 96 МиБ — пик
///   82 МиБ).
#[test]
#[ignore]
fn glyph_overlap_comb() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = comb_truetype(800);
    let page = |tk: bool, inks: &str| {
        let show = "A".repeat(72);
        let content = format!(
            "/E gs {inks} 0.001 w BT /F 1 Tf 2 Tr -1 Tc 100 0 0 100 10 10 Tm ({show}) Tj ET\n"
        );
        file(
            "0 0 500 40",
            &content,
            &format!("/ExtGState << /E << /ca 0.5 /CA 0.5 /TK {tk} >> >> /Font << /F 7 0 R >>"),
            vec![
                stream(&format!("/Length1 {}", program.len()), &program),
                b"<< /Type /FontDescriptor /FontName /PdfeComb /Flags 4 \
                  /FontBBox [0 0 4800 200] /ItalicAngle 0 /Ascent 800 /Descent -200 \
                  /CapHeight 200 /StemV 80 /FontFile2 5 0 R >>"
                    .to_vec(),
                b"<< /Type /Font /Subtype /TrueType /BaseFont /PdfeComb /FirstChar 65 \
                  /LastChar 65 /Widths [1000] /FontDescriptor 6 0 R >>"
                    .to_vec(),
            ],
        )
    };
    for (tk, inks) in [
        (false, "0 0 0 1 k 0 0 0 1 K"),
        (true, "1 0 0 0 k 0 0 0 1 K"),
    ] {
        let start = std::time::Instant::now();
        let a = run(&page(tk, inks), &opts(600));
        eprintln!("TK {tk}: {:?}, работа {}", start.elapsed(), a.spent.work);
        assert!(a.result.is_ok(), "TK {tk}: {:?}", a.result.as_ref().err());
        check_peak(&format!("glyph_overlap_comb, TK {tk}"), &a, true);
    }
    let mut options = opts(600);
    options.limits.memory = 96 << 20;
    let a = run(&page(true, "1 0 0 0 k 0 0 0 1 K"), &options);
    assert_eq!(limit(&a).0, "memory");
    // Отказ — на копии глифа: плоскости и прежние копии уже выделены, они в оценке.
    check_peak("glyph_overlap_comb, 96 МиБ", &a, true);
}

/// 10⁵ `sh` под `ca 0.5`, A4 при 72 dpi (шаг 5г, `research/27` §7.4): у каждого —
/// временная выбивающая группа на `R`. Мелкие (обтравка 10 × 10 pt) — `Ok`, пик в формуле,
/// время не больше 10 времён тех же `sh` без `ca` плюс 2 с. Во всю страницу группа и
/// нанесение — в счёте отсчётов компоновщика (`pixels`): при пределе 2³³ — `Limit`
/// после сотен `sh` (с пределом по умолчанию 2³⁸ — после ~3·10⁴, минуты), пик в
/// формуле, работа одна в двух прогонах.
#[test]
#[ignore]
fn shadings_under_alpha_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let shading = b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 595 0] \
          /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
          /C1 [1 0 0 1] /N 1 >> >>"
        .to_vec();
    let resources = "/ExtGState << /E << /ca 0.5 >> /On << /ca 0.999 >> >> /Shading << /S 5 0 R >>";
    let small = |gs: &str| {
        let mut content = String::new();
        for i in 0..100_000u32 {
            let (x, y) = ((i * 37) % 580, (i * 53) % 830);
            content.push_str(&format!("q {gs}{x} {y} 10 10 re W n /S sh Q\n"));
        }
        file(A4, &content, resources, vec![shading.clone()])
    };
    let start = std::time::Instant::now();
    let plain = run(&small(""), &opts(72));
    let base = start.elapsed();
    assert!(plain.result.is_ok(), "{:?}", plain.result.as_ref().err());
    let start = std::time::Instant::now();
    let a = run(&small("/E gs "), &opts(72));
    let spent = start.elapsed();
    eprintln!("мелкие: без ca {base:?}, с ca 0.5 {spent:?}");
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    check_peak("shadings_under_alpha_bounded, мелкие", &a, true);
    assert!(
        spent <= base * 10 + std::time::Duration::from_secs(2),
        "{spent:?} против {base:?}"
    );
    let whole = file(
        A4,
        &"/E gs /S sh\n".repeat(100_000),
        resources,
        vec![shading.clone()],
    );
    let mut options = opts(72);
    options.limits.pixels = 1 << 33;
    let start = std::time::Instant::now();
    let a = run(&whole, &options);
    eprintln!(
        "во всю страницу: {:?}, {:?}",
        start.elapsed(),
        a.result.as_ref().err()
    );
    let b = run(&whole, &options);
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak("shadings_under_alpha_bounded, во всю страницу", &a, true);
}

/// Цена вызова компоновщика на отрезок (ревью диффа шага 5г, п. 6): один `sh` во всю A4
/// с `ca 0.5` (группа шейдинга), осевой по x — полосы вертикальные, заливка столбцами по
/// пикселю (короткие отрезки); функция — табличная, 1 024 шумных отсчёта CMYK, 300 dpi.
/// Цена компоновщика (время с `ca 0.5` минус время без компоновщика) — против того же
/// `sh` с гладкой функцией (длинные отрезки) при том же счёте `pixels`: не больше чем в 4
/// раза плюс 0,2 с (иначе цена вызова не в счёте). Замер: без компоновщика 0,19 и 1,39 с,
/// с ним 0,32 и 1,63 с при 2,96·10⁸ отсчётов — 0,44 и 0,81 нс на отсчёт.
#[test]
#[ignore]
fn shading_noisy_columns_counted() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut noise = Vec::with_capacity(4096);
    let mut v: u32 = 12345;
    for _ in 0..4096 {
        v = v.wrapping_mul(1_103_515_245).wrapping_add(12345);
        noise.push((v >> 16) as u8);
    }
    let resources = "/ExtGState << /E << /ca 0.5 >> >> /Shading << /S 5 0 R >>";
    let page = |noisy: bool| {
        let function = if noisy {
            "<< /FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [1024] \
             /BitsPerSample 8 /Length 4096 >>"
                .to_string()
        } else {
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 1] /N 1 >>".into()
        };
        let shading = String::from(
            "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 595 0] /Extend [true true] \
             /Function 6 0 R >>",
        );
        let function_obj = if noisy {
            let mut obj = function.into_bytes();
            obj.extend_from_slice(b"\nstream\n");
            obj.extend_from_slice(&noise);
            obj.extend_from_slice(b"\nendstream");
            obj
        } else {
            function.into_bytes()
        };
        file(
            A4,
            "/E gs /S sh\n",
            resources,
            vec![shading.into_bytes(), function_obj],
        )
    };
    let mut plain_time = Vec::new();
    for noisy in [false, true] {
        let mut plain = page(noisy);
        let at = plain.windows(5).position(|w| w == b"/E gs").expect("/E gs");
        plain[at..at + 5].copy_from_slice(b"     ");
        let start = std::time::Instant::now();
        let a = run(&plain, &opts(300));
        let spent = start.elapsed();
        assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
        eprintln!("без компоновщика, шумная {noisy}: {spent:?}");
        plain_time.push(spent);
    }
    let mut cost = Vec::new();
    for (k, noisy) in [false, true].into_iter().enumerate() {
        let start = std::time::Instant::now();
        let a = run(&page(noisy), &opts(300));
        let spent = start.elapsed();
        assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
        let own = spent.saturating_sub(plain_time[k]);
        let ns = own.as_nanos() as f64 / a.spent.pixels.max(1) as f64;
        eprintln!(
            "шумная {noisy}: {spent:?}, отсчётов {}, компоновщик {ns:.2} нс на отсчёт",
            a.spent.pixels
        );
        check_peak(
            &format!("shading_noisy_columns_counted, шумная {noisy}"),
            &a,
            true,
        );
        cost.push(own);
    }
    assert!(
        cost[1] <= cost[0] * 4 + std::time::Duration::from_millis(200),
        "{:?} против {:?}",
        cost[1],
        cost[0]
    );
}

/// Объединение заливок глифа Type 3 с кэшем — в счёте работы (ревью безопасности
/// 9bb13c1c): глиф из 10⁶ заливок 1 × 1 под компоновщиком (части сливаются через каждые
/// 256 битмапом их общей рамки, ≥ 150 × 150 px при 200 pt и 72 dpi) против того же без
/// компоновщика (кэш, слияний нет): работа больше хотя бы на 3 906 рамок.
#[test]
#[ignore]
fn type3_glyph_union_counted() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut proc = String::from("1000 0 0 0 1000 1000 d1\n");
    for i in 0..1_000_000u32 {
        proc.push_str(&format!("{} {} 1 1 re f\n", (i * 7) % 990, (i * 13) % 990));
    }
    let glyph = stream("", proc.as_bytes());
    let font = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
          /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
          /Widths [1000] /Resources << >> >>"
        .to_vec();
    let page = |gstate: &str, resources: &str| {
        file(
            A4,
            &format!("{gstate}0 0 0 1 k BT /T 200 Tf 50 300 Td (a) Tj ET\n"),
            &format!("{resources}/Font << /T 6 0 R >>"),
            vec![glyph.clone(), font.clone()],
        )
    };
    let composed = run(
        &page("/H gs ", "/ExtGState << /H << /ca 0.5 >> >> "),
        &opts(72),
    );
    let plain = run(&page("", ""), &opts(72));
    assert!(
        composed.result.is_ok(),
        "{:?}",
        composed.result.as_ref().err()
    );
    assert!(plain.result.is_ok(), "{:?}", plain.result.as_ref().err());
    let merges = 1_000_000 / 256;
    eprintln!(
        "работа: с компоновщиком {}, без {}",
        composed.spent.work, plain.spent.work
    );
    assert!(
        composed.spent.work >= plain.spent.work + merges * 150 * 150,
        "слияния вне счёта: {} против {}",
        composed.spent.work,
        plain.spent.work
    );
}

/// 2·10⁵ пар «`gs` с маской — изображение со своей `/SMask`», 72 dpi (ревью диффа шагов
/// 5а и 5б, п. 4): у каждого `gs` свой держатель маски, прежний умирает — учёт масок
/// после своей `/SMask` их не держит; `Ok`, память в формуле.
#[test]
#[ignore]
fn smask_image_pairs_drop_dead_holders() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /SMask 6 0 R",
        &[0, 0, 0, 255, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0],
    );
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[255, 128, 64, 0],
    );
    let group = form(
        "/BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.5 g 0 0 10 10 re f",
    );
    let content = "/M gs q 10 0 0 10 0 0 cm /Im Do Q\n".repeat(200_000);
    let bytes = file(
        A4,
        &content,
        "/XObject << /Im 5 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G 7 0 R >> >> >>",
        vec![image, smask, group],
    );
    let a = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    check_peak("smask_image_pairs_drop_dead_holders", &a, true);
}

fn mask_resources(group: usize) -> String {
    format!("/ExtGState << /M << /SMask << /S /Luminosity /G {group} 0 R >> >> >>")
}

fn mask_group() -> Vec<u8> {
    form(
        "/BBox [0 0 595 842] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.5 g 0 0 595 842 re f",
    )
}

/// `gs` с маской на всю A4 и заливка всей страницы × 10⁶, 72 dpi — `Limit` `pixels`.
#[test]
#[ignore]
fn million_masked_fills_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let content = format!(
        "/M gs\n{}",
        "0 0 0 1 k 0 0 595 842 re f\n".repeat(1_000_000)
    );
    let run = run(
        &file(A4, &content, &mask_resources(5), vec![mask_group()]),
        &opts(72),
    );
    assert_eq!(limit(&run).0, "pixels");
    check_peak("million_masked_fills_hit_pixels", &run, true);
}

/// Маска в группе маски, 1 100 уровней, 10 × 10 pt — `Limit` `depth` интерпретатора.
#[test]
#[ignore]
fn nested_masks_hit_depth() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 1100;
    let objects: Vec<Vec<u8>> = (0..n)
        .map(|i| {
            let res = if i + 1 < n {
                format!(
                    "/Resources << /ExtGState << /M << /SMask << /S /Luminosity /G {} 0 R >> >> >> >>",
                    6 + i
                )
            } else {
                String::new()
            };
            let content = if i + 1 < n { "/M gs 1 g 0 0 10 10 re f" } else { "1 g 0 0 10 10 re f" };
            form(
                &format!("/BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >> {res}"),
                content,
            )
        })
        .collect();
    let content = "/M gs 0 0 0 1 k 0 0 10 10 re f";
    let run = run(
        &file("0 0 10 10", content, &mask_resources(5), objects),
        &opts(72),
    );
    assert!(pdf_limit(&run), "{:?}", run.result.as_ref().err());
}

/// 10⁶ мелких заливок под маской на всю A4, 72 dpi: работа по площади объектов.
#[test]
#[ignore]
fn million_small_masked_fills() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/M gs 0 0 0 1 k\n");
    for i in 0..1_000_000u32 {
        content.push_str(&format!("{} {} 0.5 0.5 re f\n", i % 590, (i / 590) % 840));
    }
    let run = run(
        &file(A4, &content, &mask_resources(5), vec![mask_group()]),
        &opts(72),
    );
    match &run.result {
        Ok(_) => check_peak("million_small_masked_fills", &run, true),
        Err(Error::Limit { what: "pixels", .. }) => {}
        Err(e) => panic!("{e}"),
    }
    eprintln!(
        "million_small_masked_fills: pixels {}, touched {}",
        run.spent.pixels, run.spent.touched
    );
}

/// Выбивающая группа на всю A4, внутри 10⁶ мелких объектов, 72 dpi: работа по тронутой
/// площади.
#[test]
#[ignore]
fn knockout_group_million_objects() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut inner = String::from("0 0 0 1 k\n");
    for i in 0..1_000_000u32 {
        inner.push_str(&format!("{} {} 0.5 0.5 re f\n", i % 590, (i / 590) % 840));
    }
    let objects = vec![form(
        "/BBox [0 0 595 842] /Group << /S /Transparency /K true >>",
        &inner,
    )];
    let run = run(
        &file(
            A4,
            "0.3 0 0 0 k 0 0 595 842 re f /F Do",
            "/XObject << /F 5 0 R >>",
            objects,
        ),
        &opts(72),
    );
    match &run.result {
        Ok(_) => check_peak("knockout_group_million_objects", &run, true),
        Err(Error::Limit { what: "pixels", .. }) => {}
        Err(e) => panic!("{e}"),
    }
    eprintln!(
        "knockout_group_million_objects: pixels {}, touched {}",
        run.spent.pixels, run.spent.touched
    );
}

/// Группа с `/BBox` 10⁹ pt; маска с `/Matrix [0 0 0 0 0 0]`, 72 dpi: рамка не больше
/// страницы, пустая рамка, без паники.
#[test]
#[ignore]
fn huge_bbox_and_zero_matrix() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let objects = vec![
        form(
            "/BBox [-1000000000 -1000000000 1000000000 1000000000] /Group << /S /Transparency >>",
            "0 0 0 1 k -1000000000 -1000000000 2000000000 2000000000 re f",
        ),
        form(
            "/BBox [0 0 595 842] /Matrix [0 0 0 0 0 0] /Group << /S /Transparency /CS /DeviceGray >>",
            "1 g 0 0 595 842 re f",
        ),
    ];
    let content = "/F Do /M gs 0 1 0 0 k 0 0 595 842 re f";
    let resources =
        "/XObject << /F 5 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    let run = run(&file(A4, content, resources, objects), &opts(72));
    let rendered = run.result.as_ref().expect("Ok");
    assert!(run.spent.touched <= 595 * 842 * 4, "{}", run.spent.touched);
    assert_eq!(rendered.plates.width, 595);
    check_peak("huge_bbox_and_zero_matrix", &run, true);
}

/// Шрифт Type 3 `/T` (FontMatrix 0,001): `a` — квадрат 700 с `d1`, ширина 400. Объекты
/// `glyph` (процедура) и `glyph + 1` (шрифт).
fn type3(glyph: usize) -> [Vec<u8>; 2] {
    [
        stream("", b"700 0 0 0 700 700 d1 0 0 700 700 re f"),
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
             /LastChar 97 /Widths [400] /Resources << >> >>"
        )
        .into_bytes(),
    ]
}

/// 10⁵ `BT … ET` с `ca 0.5`, `TK` true, глиф Type 3 (A5, шаг 5): у каждого `BT` — группа
/// `TK` (§10); работа по тронутой площади — `Ok`, работа одна в двух прогонах.
#[test]
#[ignore]
fn hundred_thousand_texts_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/H gs 0 0 0 1 k\n");
    for i in 0..100_000u32 {
        let (x, y) = (10 + (i * 7) % 570, 10 + (i * 13) % 820);
        content.push_str(&format!("BT /T 12 Tf {x} {y} Td (aa) Tj ET\n"));
    }
    let [glyph, font] = type3(5);
    let bytes = file(
        A4,
        &content,
        "/ExtGState << /H << /ca 0.5 >> >> /Font << /T 6 0 R >>",
        vec![glyph, font],
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    // По тронутой площади: группа `TK` — рамка показа, а не страница.
    assert!(
        a.spent.touched < 100_000 * 2_000,
        "тронуто {}",
        a.spent.touched
    );
    check_peak("hundred_thousand_texts_ok", &a, true);
}

/// Б5 брифа S1-73 П2: 10⁴ глифов `Tr` 1 с обводкой узором-шейдингом при `CA` 0,5 — под
/// компоновщиком по стандарту глиф объектом шейдинга (Т4), рамка раскладки `R` — отдельным
/// проходом по показу. `Ok`, работа одна в двух прогонах, пик в формуле.
#[test]
#[ignore]
fn ten_thousand_shaded_stroke_glyphs_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/H gs /Pattern CS /P SCN 0.5 w\n");
    for i in 0..100u32 {
        let y = 10 + (i * 8) % 820;
        content.push_str(&format!(
            "BT /F 6 Tf 1 Tr -1 Tc 10 {y} Td ({}) Tj ET\n",
            "H".repeat(100)
        ));
    }
    let mut objects = sans_objects();
    objects.push(
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
          /Coords [0 0 595 0] /Extend [true true] /Function << /FunctionType 2 \
          /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>"
            .to_vec(),
    );
    let bytes = file(
        A4,
        &content,
        "/ExtGState << /H << /CA 0.5 >> >> /Font << /F 7 0 R >> /Pattern << /P 8 0 R >>",
        objects,
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    check_peak("ten_thousand_shaded_stroke_glyphs_ok", &a, true);
}

fn spots_group_page(spots: usize, groups: usize) -> Vec<u8> {
    let names: Vec<String> = (0..spots).map(|i| format!("/S{i}")).collect();
    let mut resources = String::from("/ColorSpace << ");
    let mut use_spots = String::new();
    for (i, name) in names.iter().enumerate() {
        resources.push_str(&format!(
            "{name} [/Separation /Spot{i} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] "
        ));
        use_spots.push_str(&format!("{name} cs 0.5 scn {i} 0 1 1 re f\n"));
    }
    resources.push_str(">> /ExtGState << /H << /ca 0.5 >> >> /XObject << /F 5 0 R >>");
    // Шрифт Type 3 — после форм; текст `TK` с `ca` — во внутренней группе (шаг 5).
    let font_at = 5 + groups;
    let font = format!("/Font << /T {} 0 R >>", font_at + 1);
    let mut objects = Vec::new();
    for g in 0..groups {
        let next = if g + 1 < groups {
            format!(
                "/Resources << /ExtGState << /H << /ca 0.5 >> >> /XObject << /F {} 0 R >> >>",
                6 + g
            )
        } else {
            format!("/Resources << /ExtGState << /H << /ca 0.5 >> >> {font} >>")
        };
        let content = if g + 1 < groups {
            "/H gs 0 0 0 1 k 0 0 595 842 re f /F Do"
        } else {
            "/H gs 0 0 0 1 k 0 0 595 842 re f 1 0 0 0 k BT /T 400 Tf 20 100 Td (aa) Tj ET"
        };
        objects.push(form(
            &format!("/BBox [0 0 595 842] /Group << /S /Transparency >> {next}"),
            content,
        ));
    }
    objects.extend(type3(font_at));
    file(A4, &format!("{use_spots}/F Do"), &resources, objects)
}

/// A4, 600 dpi, 60 плашек, одна группа на всю страницу с заливкой — `Limit` `memory`.
/// Учёт по тронутой площади (Р12): строки выделяются по мере касания, предел срабатывает у
/// последних строк — пик RSS около `limits.memory`, а не ниже 1 ГБ (исключение В4, ревью
/// диффа шага 4); пик счётчика — не выше `limits.memory` + C.
#[test]
#[ignore]
fn sixty_spots_group_hits_memory() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = opts(600);
    let run = run(&spots_group_page(60, 1), &options);
    assert_eq!(limit(&run).0, "memory");
    check_peak("sixty_spots_group_hits_memory", &run, true);
    assert!(
        run.peak <= options.limits.memory + C,
        "пик {} > limits.memory {} + C",
        run.peak,
        options.limits.memory
    );
}

/// A4, 600 dpi, 20 плашек, две группы на всю страницу (заливка с `ca` в группе; во
/// внутренней — текст с `ca`, группа `TK`) — `Ok` при 4 ГиБ: пластины и буфер —
/// одна оценка. На 16 битах оценка ×2 (≈ 5,6 ГиБ) больше предела — `Limit` `memory`
/// (бриф S1-30, A9). Пластины (×2) в предел входят, а строки групп выделяются по мере
/// касания (Р12 S1-20), так что предел срабатывает на строках групп — пик около
/// `limits.memory`, как у `sixty_spots_group_hits_memory` на 8 битах (исключение В4).
#[test]
#[ignore]
fn twenty_spots_two_groups_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = opts(600);
    let run = run(&spots_group_page(20, 2), &options);
    if sixteen() {
        assert_eq!(limit(&run).0, "memory");
        check_peak("twenty_spots_two_groups_ok", &run, true);
        assert!(
            run.peak <= options.limits.memory + C,
            "пик {} > limits.memory {} + C",
            run.peak,
            options.limits.memory
        );
        return;
    }
    assert!(run.result.is_ok(), "{:?}", run.result.as_ref().err());
    check_peak("twenty_spots_two_groups_ok", &run, true);
}

/// Положительный случай 16 бит (бриф S1-30, A9): A4, 600 dpi, 10 плашек, две группы —
/// `Ok` при 4 ГиБ на обеих разрядностях; пик — в формуле.
#[test]
#[ignore]
fn ten_spots_two_groups_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = opts(600);
    let run = run(&spots_group_page(10, 2), &options);
    assert!(run.result.is_ok(), "{:?}", run.result.as_ref().err());
    eprintln!(
        "ten_spots_two_groups_ok: {:?}, оценка {} МиБ",
        options.bits,
        run.spent.memory >> 20
    );
    check_peak("ten_spots_two_groups_ok", &run, true);
}

/// 20 масок, у каждой `/TR` типа 4 из 10⁶ операторов, 72 dpi — `Limit` `function_ops`.
#[test]
#[ignore]
fn transfer_calculators_hit_function_ops() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = format!("{{ {} }}", "1 add 1 sub ".repeat(500_000));
    let mut objects = vec![mask_group()];
    objects.push(stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1]",
        program.as_bytes(),
    ));
    let mut gstates = String::new();
    let mut content = String::new();
    for i in 0..20 {
        gstates.push_str(&format!(
            "/M{i} << /SMask << /S /Luminosity /G 5 0 R /TR 6 0 R >> >> "
        ));
        content.push_str(&format!("/M{i} gs 0 0 0 1 k 0 0 10 10 re f\n"));
    }
    let run = run(
        &file(A4, &content, &format!("/ExtGState << {gstates}>>"), objects),
        &opts(72),
    );
    assert_eq!(limit(&run).0, "function_ops");
}

/// Режим gs (бриф S1-39, Р4, B7): высокая заливка A4 при 600 dpi с Multiply, у которой в
/// первой и в последней строке — 128 тонких подпутей в одном столбце (столбец 100,
/// x = 12 pt): ширина каждого — 1/256 пикселя, щель — 1/256, края — на четверти единицы
/// `fixed` от сетки. Пиксель столбца в этих строках задевают 128 отрезков — 127 лишних
/// нанесений на строку. Исход — `Ok` или `Limit`; пик — в оценке; список растра
/// (`ifpdf_raster::fill_twice`) на той же заливке — не больше числа записей.
#[test]
#[ignore]
fn gs_mode_split_column() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let unit = 72.0 / 600.0 / 256.0;
    let x = |k: f64| 12.0 + k * unit;
    let mut parts = Vec::new();
    for (y0, y1) in [(841.95, 841.99), (0.01, 0.05)] {
        for i in 0..128 {
            let (l, r) = (x(2.0 * f64::from(i) + 0.25), x(2.0 * f64::from(i) + 1.25));
            parts.push([(l, y0), (r, y0), (r, y1), (l, y1)]);
        }
    }
    parts.push([(1.0, 1.0), (594.0, 1.0), (594.0, 841.0), (1.0, 841.0)]);
    let bytes = split_file(A4, &parts);
    let mut options = opts(600);
    options.gs_mode = true;
    let run = run(&bytes, &options);
    match &run.result {
        Ok(_) => check_peak("gs_mode_split_column", &run, true),
        Err(Error::Limit { .. }) => check_peak("gs_mode_split_column", &run, false),
        Err(e) => panic!("ждали Ok или Limit, вышло {e}"),
    }
    let (work, twice) = raster_twice(&parts, (595.0, 842.0));
    eprintln!(
        "gs_mode_split_column: список {}, записей {}, double {}",
        twice.len(),
        work.records,
        work.double
    );
    assert!(twice.len() as u64 <= work.records);
    assert!(twice.iter().all(|&(_, c)| c == 100));
    assert!(twice.len() >= 2 * 127, "ждали ≥ 254 лишних нанесений");
}

/// Файл с одной заливкой `f` из четырёхугольников `parts` (pt): Multiply, K 0,6 — под
/// компоновщиком.
fn split_file(media: &str, parts: &[[(f64, f64); 4]]) -> Vec<u8> {
    let mut content = String::from("/GM gs 0 0 0 0.6 k\n");
    for p in parts {
        content.push_str(&format!(
            "{:.8} {:.8} m {:.8} {:.8} l {:.8} {:.8} l {:.8} {:.8} l h\n",
            p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1, p[3].0, p[3].1
        ));
    }
    content.push_str("f\n");
    file(
        media,
        &content,
        "/ExtGState << /GM << /BM /Multiply >> >>",
        Vec::new(),
    )
}

/// Заливка `parts` растром (`ifpdf_raster::fill_twice`): матрица страницы `size` (ширина и
/// высота, pt) при 600 dpi (ось y вниз), обтравка — вся страница, построчный вариант.
fn raster_twice(
    parts: &[[(f64, f64); 4]],
    size: (f64, f64),
) -> (ifpdf_raster::Work, ifpdf_raster::Twice) {
    let r = 600.0f32 / 72.0;
    let width = (size.0 * 600.0 / 72.0 + 0.5).floor() as u32;
    let height = (size.1 * 600.0 / 72.0 + 0.5).floor() as u32;
    let mut path = ifpdf_raster::Path::new([r, 0.0, 0.0, -r, 0.0, height as f32]);
    for p in parts {
        path.move_to(p[0].0, p[0].1);
        for &(px, py) in &p[1..] {
            path.line_to(px, py);
        }
        path.close();
    }
    let clip = ifpdf_raster::Area::Rect(ifpdf_raster::PixelRect {
        x0: 0,
        y0: 0,
        x1: width as i32,
        y1: height as i32,
    });
    let frame = ifpdf_raster::Frame::new(width, height).expect("рамка");
    let limits = ifpdf_raster::Limits::default();
    let fill = ifpdf_raster::Fill {
        rule: ifpdf_raster::Rule::NonZero,
        coverage: ifpdf_raster::Coverage::AnyPart,
        variant: ifpdf_raster::Variant::Transparent,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let (_, work, twice) = ifpdf_raster::fill_twice(&path, &fill).expect("растр");
    (work, twice)
}

/// Режим gs (ревью диффа посадки 2, Ж1): много разделённых пикселей в строке. Страница
/// 12 000 × 5 pt при 600 dpi (100 000 × 42 px), одна заливка с Multiply из `N` = 49 990
/// вертикальных полос: полоса i — x от 2i + 0,5 до 2i + 2,25 px, y от 0,5 до 4,5 pt;
/// соседние делят столбец 2i + 2 (щель — четверть пикселя внутри него). В каждой строке
/// заливки — N − 1 лишних нанесений, и каждое — свой отрезок обтравленного списка. Исход
/// — `Ok` или `Limit`, пик — в оценке. Время режима gs (`ifpdf_raster::fill_twice` и
/// повторные нанесения) — не больше двух времён режима стандарта на той же странице
/// (`ifpdf_raster::fill`, без списка) плюс 1 с: список строится за время, линейное по
/// записям. Список растра на той же заливке — ровно N − 1 записей в каждой строке.
#[test]
#[ignore]
fn gs_mode_split_row() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    const N: u32 = 49_990;
    let px = 72.0 / 600.0;
    let parts: Vec<_> = (0..N)
        .map(|i| {
            let (l, r) = (
                (2.0 * f64::from(i) + 0.5) * px,
                (2.0 * f64::from(i) + 2.25) * px,
            );
            [(l, 0.5), (r, 0.5), (r, 4.5), (l, 4.5)]
        })
        .collect();
    let bytes = split_file("0 0 12000 5", &parts);
    let mut times = Vec::new();
    for gs_mode in [false, true] {
        let mut options = opts(600);
        options.gs_mode = gs_mode;
        let start = std::time::Instant::now();
        let run = run(&bytes, &options);
        let spent = start.elapsed();
        let name = format!("gs_mode_split_row, режим gs {gs_mode}");
        eprintln!("{name}: {spent:?}");
        match &run.result {
            Ok(_) => check_peak(&name, &run, true),
            Err(Error::Limit { .. }) => check_peak(&name, &run, false),
            Err(e) => panic!("{name}: ждали Ok или Limit, вышло {e}"),
        }
        times.push(spent);
    }
    assert!(
        times[1] <= times[0] * 2 + std::time::Duration::from_secs(1),
        "режим gs {:?} против режима стандарта {:?}",
        times[1],
        times[0]
    );
    let (work, twice) = raster_twice(&parts, (12_000.0, 5.0));
    let rows: Vec<_> = twice.chunk_by(|a, b| a.0 == b.0).collect();
    eprintln!(
        "gs_mode_split_row: список {}, строк {}, записей {}",
        twice.len(),
        rows.len(),
        work.records
    );
    assert!(rows.len() >= 30, "строк со списком меньше 30");
    assert!(rows.iter().all(|row| row.len() == N as usize - 1));
}

/// Brief S1-85, check 6: 10 000 `B` with a tiling fill and a tiling stroke (solid-colour
/// cells) under `ca` = `CA` = 0.5 on A4 at 72 dpi: one implicit group per `B`, open across
/// its two cells (R3). `Ok`, the same work in two runs, peak in the formula.
#[test]
fn tiling_fill_strokes_one_group_each() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let cell = |paint: &str| {
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
             /YStep 10 /Resources << >>",
            format!("{paint} 0 0 10 10 re f").as_bytes(),
        )
    };
    let mut content = String::from("/H gs /Pattern cs /PC scn /Pattern CS /PK SCN 1 w\n");
    for i in 0..10_000u32 {
        let (x, y) = (10 + (i % 100) * 5, 10 + (i / 100) * 8);
        content.push_str(&format!("{x} {y} 4 6 re B\n"));
    }
    let bytes = file(
        A4,
        &content,
        "/Pattern << /PC 5 0 R /PK 6 0 R >> /ExtGState << /H << /ca 0.5 /CA 0.5 >> >>",
        vec![cell("1 0 0 0 k"), cell("0 0 0 1 k")],
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    check_peak("tiling_fill_strokes_one_group_each", &a, true);
}

/// Brief S1-85, check 6: 10 000 glyphs «I» `Tr` 2 with a shading fill (axial, CMYK) and a
/// solid stroke under `ca` = `CA` = 0.5, 100 lines of 100 on A4 at 72 dpi, in the standard
/// (a group per glyph) and in gs mode (a group per show). `Ok`, the same work in two runs,
/// peak in the formula.
#[test]
fn shaded_text_fill_strokes_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut objects = sans_objects();
    objects.push(
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
          /Coords [0 0 595 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] \
          /C1 [0 1 0 0] /N 1 >> >> >>"
            .to_vec(),
    );
    let line = format!("({}) '\n", "I".repeat(100));
    let content = format!(
        "/H gs /Pattern cs /Sh scn 0 0 0 1 K 0.5 w BT /F 6 Tf 2 Tr 8 TL 20 830 Td\n{}ET\n",
        line.repeat(100)
    );
    let bytes = file(
        A4,
        &content,
        "/Font << /F 7 0 R >> /Pattern << /Sh 8 0 R >> \
         /ExtGState << /H << /ca 0.5 /CA 0.5 >> >>",
        objects,
    );
    for gs in [false, true] {
        let mut options = opts(72);
        options.gs_mode = gs;
        let a = run(&bytes, &options);
        let b = run(&bytes, &options);
        assert!(
            a.result.is_ok(),
            "gs mode {gs}: {:?}",
            a.result.as_ref().err()
        );
        assert_eq!(a.spent, b.spent, "gs mode {gs}");
        check_peak(
            &format!("shaded_text_fill_strokes_bounded, gs mode {gs}"),
            &a,
            true,
        );
    }
}
