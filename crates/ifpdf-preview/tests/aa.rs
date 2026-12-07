//! A5 брифа S1-21: простое сглаживание (Р6) — растр k × dpi и усреднение блоков k × k.
//!
//! - `block_average`: известные значения, края растра, сдвиг сеток d, k = 1, 2, 4.
//! - Выбор k при пределах: оценка до выделения, перепись плашек, `Error::Limit` посреди
//!   прогона, k = 1 с `render.aa`.
//! - Прозрачный фон при k > 1: цвет — композит по закрашенным подпикселям (С2).
//! - Семейство **СГ** (`sg_cases`) при 72 и 150 dpi: `sg_hashes` — везде, без gs: свой
//!   сглаженный композит против `tests/aa.tsv`, цвет прозрачного фона при α = 255 — цвет на
//!   бумаге; `sg_with_gs` — на macOS: точная проверка
//!   (свой композит и альфа = тот же путь от пластин `tiffsep` при k × dpi, «совпал») и
//!   класс «край сглаживания» против `tiffsep` и `png16m -dOverprint=/simulate` с
//!   `-dGraphicsAlphaBits=4 -dTextAlphaBits=4`: у векторных случаев — без «настоящих»,
//!   у прочих — счёт с причиной (Р6). У `png16m` свой настоящий пиксель принимается, если
//!   на том же месте настоящий и у gs против себя (М2); знаковый тест — счётом (М1).
//!   Эталоны — с картой невстроенных шрифтов движка. Пересчёт файла — только из эталонов
//!   gs: `PDFE_RENDER_REGEN=1`.
//!
//! Catches: an anti-aliased composite ≠ the block average of the own `tiffsep` plates at
//! k × dpi, or edge pixels gs does not have (СГ); axes: 72 and 150 dpi — the block grid at
//! k × dpi (S1-81-P6).

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex, OnceLock};

use common::*;
use ifpdf_model::Name;
use ifpdf_plates::{Equivalent, composite_row8};
use ifpdf_preview::{
    NO_AA, Preview, PreviewOptions, block_average, compose, preview, preview_max_k,
    srgb_from_composite,
};
use ifpdf_render::{Bits, Error, Limits, Plane, Plates, Samples};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/aa.tsv");
const HINT: &str = "пересчёт — PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-preview \
                    --test aa sg_with_gs";
const FULL: u16 = 32760;
const DPIS: [u32; 2] = [72, 150];

// ---------- block_average ----------

/// v = ⌊(Σ + k²/2) / k²⌋ на известных блоках; k = 1 — тождество.
#[test]
fn block_average_known() {
    // 4 × 2, k = 2 → 2 × 1: Σ = 2 → 1 (⌊4/4⌋), Σ = 1 → 0, Σ = 6 → 2, Σ = 1020 → 255.
    let plane = [1, 1, 255, 255, 0, 0, 255, 255];
    assert_eq!(block_average(&plane, 4, 2, 2, 2, 1), [1, 255]);
    let plane = [1, 0, 3, 3, 0, 0, 0, 0];
    assert_eq!(block_average(&plane, 4, 2, 2, 2, 1), [0, 2]);
    // k = 4: Σ = 8 → 1, Σ = 7 → 0, Σ = 24 → 2 (⌊32/16⌋), Σ = 23 → 1.
    let mut plane = [0u8; 16];
    plane[0] = 8;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [1]);
    plane[0] = 7;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [0]);
    plane[0] = 24;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [2]);
    plane[0] = 23;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [1]);
    // k = 4, 12 подпикселей из 16 закрашены: ⌊(12·255 + 8) / 16⌋ = 191.
    let mut plane = [255u8; 16];
    plane[..4].fill(0);
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [191]);
    // k = 1 — тождество.
    let plane: Vec<u8> = (0..12).map(|v| v * 20).collect();
    assert_eq!(block_average(&plane, 4, 3, 1, 4, 3), plane);
}

/// Сдвиг сеток d = h − k·out_h: строка i берёт строки k·i + d … k·i + d + k − 1, вне
/// растра — бумага.
#[test]
fn block_average_shift() {
    // Растр 4 × h: строка — четыре равных отсчёта; k = 4, выход 1 × 2.
    let rows = |values: &[u8]| -> Vec<u8> { values.iter().flat_map(|&v| [v; 4]).collect() };
    let h = |values: &[u8]| values.len() as u32;
    // d = 1: строка 0 растра выпадает.
    let v = [255, 0, 0, 0, 0, 16, 16, 16, 16];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [0, 16]);
    // d = 2: строки 2…5 и 6…9.
    let v = [255, 255, 40, 40, 40, 40, 80, 80, 80, 80];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [40, 80]);
    // d = −1: строка 0 выхода — бумага, 0, 1, 2: ⌊(12·255 + 8) / 16⌋ = 191; строка 1 — 3…6.
    let v = [255, 255, 255, 20, 20, 20, 20];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [191, 20]);
    // d = −2: бумага, бумага, 0, 1: ⌊(8·255 + 8) / 16⌋ = 128.
    let v = [255, 255, 60, 60, 60, 60];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [128, 60]);
    // k = 2, d = 1: строки 1, 2 и 3, 4.
    let v = [255, 10, 10, 30, 30];
    let plane: Vec<u8> = v.iter().flat_map(|&x| [x; 2]).collect();
    assert_eq!(block_average(&plane, 2, 5, 2, 1, 2), [10, 30]);
}

/// Столбцы вне растра — бумага, лишние справа отбрасываются; по горизонтали сдвига нет.
#[test]
fn block_average_edges() {
    // w = 3 < k·out_w = 4: столбец 3 — бумага.
    let plane = [255, 255, 255, 255, 255, 255];
    assert_eq!(block_average(&plane, 3, 2, 2, 2, 1), [255, 128]);
    // w = 5 > 4: столбец 4 отброшен.
    let plane = [0, 0, 0, 0, 255, 0, 0, 0, 0, 255];
    assert_eq!(block_average(&plane, 5, 2, 2, 2, 1), [0, 0]);
    // Отсчётов меньше w × h — недостающие 0.
    assert_eq!(block_average(&[255], 2, 2, 2, 1, 1), [64]);
}

// ---------- прозрачный фон при k > 1 (ревью диффа части 3, С2) ----------

/// Композит по закрашенным подпикселям: плоскость — ⌊(Σ + n/2) / n⌋ по n подпикселям, где
/// хоть одна плоскость (и общий буфер) > 0, при n = 0 — 0; композит на бумаге и альфа —
/// как прежде.
#[test]
fn transparent_ink_known() {
    // 6 × 2, k = 2 → 3 × 1. Блок 0: голубой 255 и 100 в двух подпикселях из четырёх;
    // блок 1 — то же и общий буфер 60 в третьем; блок 2 пуст.
    let cyan = vec![0, 255, 0, 255, 0, 0, 100, 0, 100, 0, 0, 0];
    let shared = vec![0, 0, 60, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut planes = vec![Plane {
        name: Name::new("Cyan"),
        samples: Samples::U8(cyan),
        equivalent: Some([FULL, 0, 0, 0]),
    }];
    for (name, e) in [
        ("Magenta", [0, FULL, 0, 0]),
        ("Yellow", [0, 0, FULL, 0]),
        ("Black", [0, 0, 0, FULL]),
    ] {
        planes.push(Plane {
            name: Name::new(name),
            samples: Samples::U8(vec![0; 12]),
            equivalent: Some(e),
        });
    }
    let plates = Plates {
        width: 6,
        height: 2,
        bits: Bits::Eight,
        planes,
        capacity: 1,
        free: 1,
        shared: Some(Samples::U8(shared)),
    };
    let out = compose(&plates, 2, 3, 1, true);
    let cyan_of = |cmyk: &[u8]| -> Vec<u8> { cmyk.chunks(4).map(|p| p[0]).collect() };
    // Σ = 355: на бумаге ⌊(355 + 2) / 4⌋ = 89; по краске ⌊(355 + 1) / 2⌋ = 178 (n = 2) и
    // ⌊(355 + 1) / 3⌋ = 118 (n = 3 с общим буфером).
    assert_eq!(cyan_of(&out.cmyk), [89, 89, 0]);
    assert_eq!(out.ink.as_deref().map(cyan_of), Some(vec![178, 118, 0]));
    assert_eq!(out.alpha.as_deref(), Some(&[128, 191, 0][..]));
    // Без прозрачного фона композита по краске нет.
    assert_eq!(compose(&plates, 2, 3, 1, false).ink, None);
}

/// K 100 % с дробными краями при k = 4 и прозрачном фоне: у каждого пикселя с α > 0 цвет
/// — sRGB K 100 %, без бумаги (PNG хранит альфу неассоциированной, W3C PNG §6.2); композит
/// на бумаге на краях светлее.
#[test]
fn transparent_k100_edges() {
    let pdf = page(
        "0 0 60 40",
        "0 0 0 1 k 10.3 5.4 30.35 20.2 re f 45.6 8.15 0.3 22.7 re f\n",
        "",
    );
    let mut o = aa_options(72);
    o.transparent = true;
    let p = run(&pdf, &o).unwrap();
    assert_eq!(p.k, 4);
    let black = srgb_from_composite(&[0, 0, 0, 255], &o.render.profiles).unwrap();
    let alpha = p.alpha.as_deref().unwrap();
    let mut partial = 0;
    for (i, &a) in alpha.iter().enumerate() {
        if a == 0 {
            continue;
        }
        assert_eq!(&p.rgb[3 * i..3 * i + 3], &black[..], "пиксель {i}, α {a}");
        if a < 255 {
            partial += 1;
            assert!(p.cmyk[4 * i + 3] < 255, "пиксель {i}: K на бумаге");
        }
    }
    assert!(partial > 50, "краёв {partial}");
}

// ---------- выбор k ----------

fn page(media: &str, content: &str, resources: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.to_string();
    pdf.bytes()
}

fn run(pdf: &[u8], o: &PreviewOptions) -> Result<Preview, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    preview(&doc, &page, o)
}

fn aa_options(dpi: u32) -> PreviewOptions {
    let mut render = common::gs_options(dpi);
    render.profiles = Set::Gsref.render();
    PreviewOptions {
        render,
        antialias: true,
        transparent: false,
    }
}

fn codes(p: &Preview) -> Vec<&'static str> {
    p.warnings.iter().map(|w| w.code).collect()
}

/// Текст `render.aa`: пределы, на которых остановились k = 4 и 2 (ревью диффа части 4, М2).
fn no_aa_text(p: &Preview) -> &str {
    let warning = p.warnings.iter().find(|w| w.code == NO_AA);
    &warning.expect("render.aa").text
}

/// Р6, Р11; бриф S1-36, Р3: k — из параметров (4 при сглаживании), не по памяти: оценка
/// «четыре плоскости при k × dpi + память превью» больше предела — отказ `memory` до
/// рендера при этом же k, без повтора с меньшим (иначе выход зависел бы от машины).
#[test]
fn k_is_not_chosen_by_memory() {
    let pdf = page("0 0 100 100", "0 0 0 1 k 10.3 10.3 50 50 re f\n", "");
    // 100 × 100 при 72 dpi: память превью 7·10⁴; k = 4 — 4·400² + 7·10⁴ = 710 000.
    let with = |memory: u64| {
        let mut o = aa_options(72);
        o.render.limits.memory = memory;
        run(&pdf, &o)
    };
    let p = with(1_000_000).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (4, false));
    for memory in [709_999, 229_999, 109_999] {
        match with(memory) {
            Err(Error::Limit {
                what: "memory",
                need: 710_000,
                limit,
            }) if limit == memory => {}
            other => panic!(
                "{memory}: ждали Limit memory, вышло {:?}",
                other.map(|p| p.k)
            ),
        }
    }
    // Без сглаживания — k = 1 без предупреждения; оценка k = 1 — 110 000 (рендер сверх
    // плоскостей просит ещё немного — предел с запасом).
    let mut o = aa_options(72);
    o.antialias = false;
    o.render.limits.memory = 200_000;
    let p = run(&pdf, &o).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (1, false));
    o.render.limits.memory = 109_999;
    assert!(matches!(
        run(&pdf, &o),
        Err(Error::Limit {
            what: "memory",
            need: 110_000,
            ..
        })
    ));
    // По умолчанию сглаживание включено (ответ координатора 3).
    assert!(PreviewOptions::default().antialias);
}

/// Р6, A8; бриф S1-36, Р3: плашки — оценка рендера по переписи (до выделения) при k = 4
/// больше предела — отказ `memory` с полной оценкой, без повтора с k = 2.
#[test]
fn census_memory_refusal_is_final() {
    let mut resources = String::from("/ColorSpace <<");
    let mut content = String::new();
    for s in 0..20 {
        resources.push_str(&format!(
            " /S{s} [/Separation /Spot{s} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]"
        ));
        content.push_str(&format!("/S{s} cs 1 scn {s} {s} 10 10 re f\n"));
    }
    resources.push_str(" >>");
    let pdf = page("0 0 100 100", &content, &resources);
    let mut o = aa_options(72);
    // 24 плоскости при k = 4 — 3 840 000 > 2 000 000 − 70 000; при k = 2 было бы 960 000.
    o.render.limits.memory = 2_000_000;
    match run(&pdf, &o) {
        Err(Error::Limit {
            what: "memory",
            need: 3_910_000,
            limit: 2_000_000,
        }) => {}
        other => panic!("ждали Limit memory, вышло {:?}", other.map(|p| p.k)),
    }
    o.render.limits.memory = 4_000_000;
    assert_eq!(run(&pdf, &o).unwrap().k, 4);
}

/// Р6, A8: `Error::Limit` посреди прогона при k > 1 — повтор с меньшим k; при k = 1 —
/// ошибка.
#[test]
fn k_after_limit_in_run() {
    // Заливка всей страницы пишет W_k·H_k отсчётов: 160 000 при k = 4, 40 000 при 2,
    // 10 000 при 1.
    let pdf = page("0 0 100 100", "0 0 0 1 k 0 0 100 100 re f\n", "");
    let with = |pixels: u64| {
        let mut o = aa_options(72);
        o.render.limits = Limits {
            pixels,
            ..Limits::default()
        };
        run(&pdf, &o)
    };
    assert_eq!(with(160_000).unwrap().k, 4);
    assert_eq!(with(159_999).unwrap().k, 2);
    let p = with(39_999).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (1, true));
    let text = no_aa_text(&p);
    for k in [4, 2] {
        assert!(text.contains(&format!("k = {k}: pixels: need ")), "{text}");
    }
    assert_eq!(text.matches("limit 39999").count(), 2, "{text}");
    match with(9_999) {
        Err(Error::Limit { what: "pixels", .. }) => {}
        other => panic!("ждали Limit pixels, вышло {:?}", other.map(|p| p.k)),
    }
}

/// Бриф S1-47, П5а, Р4: наибольшее k. 4 — то же, что [`preview`] со сглаживанием, 1 — без
/// него (поле `antialias` не читается); 2 — k = 2, при отказе по пределу, растущему с
/// разрешением, — 1 с `render.aa`; память — отказ при любом k.
#[test]
fn max_k_bounds_k() {
    let pdf = page(
        "0 0 100 100",
        "0 0 0 1 k 10.3 10.3 50 50 re 0.5 0 0 0 k 20 70 m 90 20 l 90 90 l f\n",
        "",
    );
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let same = |a: &Preview, b: &Preview| {
        (a.k, &a.rgb, &a.cmyk, codes(a)) == (b.k, &b.rgb, &b.cmyk, codes(b))
    };
    for antialias in [true, false] {
        let mut o = aa_options(72);
        o.antialias = antialias;
        let p = preview(&doc, &page, &o).unwrap();
        o.antialias = !antialias;
        let four = preview_max_k(&doc, &page, &o, 4).unwrap();
        let one = preview_max_k(&doc, &page, &o, 1).unwrap();
        assert!(
            same(&p, if antialias { &four } else { &one }),
            "{antialias}"
        );
        assert_eq!((four.k, one.k), (4, 1));
    }
    let o = aa_options(72);
    let two = preview_max_k(&doc, &page, &o, 2).unwrap();
    let four = preview_max_k(&doc, &page, &o, 4).unwrap();
    assert_eq!((two.k, codes(&two).contains(&NO_AA)), (2, false));
    assert_ne!(two.rgb, four.rgb);
    assert_eq!(preview_max_k(&doc, &page, &o, 3).unwrap().rgb, two.rgb);
    // Откат при k ≤ 2: заливка страницы — 40 000 отсчётов при k = 2, 10 000 при 1.
    let full = self::page("0 0 100 100", "0 0 0 1 k 0 0 100 100 re f\n", "");
    let doc = open(&full);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = aa_options(72);
    o.render.limits = Limits {
        pixels: 39_999,
        ..Limits::default()
    };
    let p = preview_max_k(&doc, &page, &o, 2).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (1, true));
    assert!(no_aa_text(&p).contains("k = 2: pixels: need "));
    assert!(!no_aa_text(&p).contains("k = 4"));
    let mut o = aa_options(72);
    o.render.limits.memory = 1_000;
    assert!(matches!(
        preview_max_k(&doc, &page, &o, 2),
        Err(Error::Limit { what: "memory", .. })
    ));
}

// ---------- семейство СГ ----------

const CIRCLE: &str = "60 20 m 82.09 20 100 37.91 100 60 c 100 82.09 82.09 100 60 100 c \
                      37.91 100 20 82.09 20 60 c 20 37.91 37.91 20 60 20 c";

fn sg(media: &str, content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.to_string();
    pdf.objects = objects;
    pdf.bytes()
}

const SPOT: &str = "/ColorSpace << /S0 [/Separation /Orange /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] >>";
const OP: &str = "/ExtGState << /OPon << /OP true /op true >> /Half << /ca 0.5 /CA 0.5 >> >>";
const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// Случай СГ: имя, вход, векторный ли (класс против gs — 100 %), причина иначе (Р6);
/// `waits` — метка задачи, пока страница неготова (`NotReady` у превью).
struct Sg {
    name: &'static str,
    pdf: Vec<u8>,
    reason: Option<&'static str>,
    waits: Option<&'static str>,
    /// Толщина обводки страницы, pt, при единичной матрице и без `/SA` — для признака
    /// тонкого пути ([`thin_path`]).
    stroke: Option<f64>,
}

fn vector(name: &'static str, pdf: Vec<u8>) -> Sg {
    Sg {
        name,
        pdf,
        reason: None,
        waits: None,
        stroke: None,
    }
}

fn other(name: &'static str, pdf: Vec<u8>, reason: &'static str) -> Sg {
    Sg {
        reason: Some(reason),
        ..vector(name, pdf)
    }
}

/// Обводка толщиной `width` pt: векторная, кроме разрешений, где она при k × dpi идёт
/// тонким путём ([`thin_path`]).
fn stroke(name: &'static str, pdf: Vec<u8>, width: f64) -> Sg {
    Sg {
        stroke: Some(width),
        ..vector(name, pdf)
    }
}

/// Признак пути (решение координатора 1 по `stop.md` 13fd6a30): обводка без `/SA` при
/// k × dpi идёт тонким путём — пиксель на шаг, — если её толщина нулевая (`0 w`, ISO
/// 32000-1 §10.6.4 по решению координатора: «1 device pixel wide»; движок — как gs,
/// FACTS «Тонкие линии»). Ненулевая
/// толщина меньше пикселя без `/SA` движок рисует по стандарту — каждый задетый пиксель
/// (FACTS там же), это не тонкий путь. gs AA4 ту же линию строит контуром на сетке
/// подпикселей (`research/29` §3.4, пп. 2, 4): у наклонной линии он задевает больше
/// подпикселей, чем пиксель на шаг при 4 × dpi.
fn thin_path(width: f64) -> bool {
    width == 0.0
}

/// Причина Р6 «тонкая линия» — только по признаку пути, не по числам расхождения.
const THIN: &str = "тонкая линия: при k × dpi — тонкий путь, пиксель на шаг (research/22 \
                    §4.1), у gs AA4 — контур на сетке подпикселей (research/29 §3.4)";

/// Причина случая: своя или, у обводки тонким путём, «тонкая линия».
fn reason_of(case: &Sg) -> Option<&'static str> {
    case.reason
        .or_else(|| case.stroke.is_some_and(thin_path).then_some(THIN))
}

/// Круг из четырёх кривых.
fn circle(cx: f64, cy: f64, r: f64) -> String {
    let k = 0.5523 * r;
    let p = |x: f64, y: f64| format!("{} {}", fmt(x), fmt(y));
    format!(
        "{} m {} {} {} c {} {} {} c {} {} {} c {} {} {} c",
        p(cx + r, cy),
        p(cx + r, cy + k),
        p(cx + k, cy + r),
        p(cx, cy + r),
        p(cx - k, cy + r),
        p(cx - r, cy + k),
        p(cx - r, cy),
        p(cx - r, cy - k),
        p(cx - k, cy - r),
        p(cx, cy - r),
        p(cx + k, cy - r),
        p(cx + r, cy - k),
        p(cx + r, cy),
    )
}

/// Страница высотой `h` pt (d ≠ 0 при 72 dpi: 80,45 — +2, 80,55 — −2, 80,3 — +1,
/// 80,7 — −1) с прямоугольником и кругом внутри страницы: край страницы не задет.
fn tall(h: &str) -> Vec<u8> {
    sg(
        &format!("0 0 120 {h}"),
        &format!(
            "0 0 0 1 k 10.3 5.4 40.4 30.2 re f 0.7 0.2 0 0 k {} f\n",
            circle(80.3, 45.6, 25.3)
        ),
        "",
        Vec::new(),
    )
}

/// Текст — причина Р6 (решение координатора М3 по ревью диффа части 3). gs AA4 заливает
/// контур глифа, построенный при dpi, простое сглаживание усредняет глифы, построенные
/// при k × dpi; свой композит побайтно равен пути от пластин gs (точная проверка), так что
/// разница — свойство метода. Три механизма: начало глифа — целый пиксель при dpi против
/// целого пикселя при k × dpi (`research/25` §3, `research/29` §3.5; |Δ| до 255 — сдвиг
/// строки); хинтинг TrueType при dpi против k × dpi (`research/25` §8 п. 1, §5.1);
/// округление P0 квадратичных кривых до целого пикселя при своём разрешении
/// (`research/25` §8 п. 4). Невстроенный `Helvetica` у движка и у эталона — TrueType
/// Liberation Sans (`crates/ifpdf-font/fonts/fontmap.txt`). Замер `СГ-text_px` (встроенный
/// Type 1, начала на целых пикселях, d = 0): при 72 dpi — «совпал с допуском», при 150 —
/// 25 настоящих до 72; остаток — контур при dpi по центру подпикселя (`research/29` §3.5)
/// против битмапа FreeType при k × dpi (`research/25` §6.2).
const TEXT: &str = "текст: начало глифа — целый пиксель при dpi и при k × dpi (research/25 §3), \
                    хинтинг TrueType и P0 квадратичных (research/25 §8 пп. 1, 4), контур при \
                    dpi против битмапа при k × dpi (research/25 §6)";

/// Край в 1/1024 пикселя до целого при 72 dpi (решение координатора М4): у gs AA4 путь при
/// dpi в фиксированной точке 1/256 пикселя, ⌊256·X + ½⌋ (`research/21` §1.5 п. 2), и
/// край ложится на целую границу подпикселя, которая слева и сверху соседний подпиксель
/// не задевает (`research/29` §3.3 п. 2); у растра 4 × dpi квант — 1/256 подпикселя, и
/// край задевает подпиксель 4n − 1. Замер `СГ-subpixel_edge`: левый и верхний края — у
/// своего на ряд подпикселей больше (|Δ| 64 на пиксель края, знак +59/−0), правый и
/// нижний равны; против `tiffsep` AA4 — 2 настоящих по 64 в углах, как у
/// `GenericBusinessIcon.pdf` корпуса.
const SUBPIXEL: &str = "граница подпикселя: квант пути gs AA4 — 1/256 пикселя при dpi, у \
                        растра k × dpi — 1/256 подпикселя (research/21 §1.5, research/29 §3.3)";

/// Простой Type 1 со встроенной программой `crates/ifpdf-font/tests/fixtures/t1.pfb`
/// (SIL OFL 1.1, `README.md` там же): объекты 5 (шрифт), 6 (дескриптор), 7 (программа).
fn type1_font() -> Vec<Vec<u8>> {
    let program = include_bytes!("../../ifpdf-font/tests/fixtures/t1.pfb");
    let widths = vec!["600"; 95].join(" ");
    vec![
        format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /PdfeTest /FirstChar 32 /LastChar 126 \
             /Widths [{widths}] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
        )
        .into_bytes(),
        b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 32 /FontBBox [-200 -300 1200 1000] \
          /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile 7 0 R >>"
            .to_vec(),
        stream("/Length1 0 /Length2 0 /Length3 0", program),
    ]
}

fn sg_cases() -> Vec<Sg> {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8",
        &[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255],
    );
    let shading = "/Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [10 0 110 0] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0 1 0.2] /N 1 \
                   >> /Extend [true true] >> >>";
    vec![
        vector(
            "СГ-rect_frac",
            sg(
                "0 0 120 80",
                "0 0 0 1 k 10.3 5.4 40.3 29.2 re f\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-rect_rot",
            sg(
                "0 0 120 80",
                "q 0.866 0.5 -0.5 0.866 50 5 cm 0.2 0.9 0 0 k 0 0 50.5 30.25 re f Q\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-triangle",
            sg(
                "0 0 120 80",
                "0.9 0.1 0.6 0 k 5.5 5.2 m 110.3 20.7 l 40.6 75.1 l h f\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-circle",
            sg(
                "0 0 120 120",
                &format!("0 0.8 0.8 0 k {CIRCLE} f\n"),
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-curves_eo",
            sg(
                "0 0 120 80",
                "0.5 0 0 0.5 k 10 10 m 40 90 70 -30 110 60 c 60 70 l 20 40 50 0 90 10 c h f*\n",
                "",
                Vec::new(),
            ),
        ),
        stroke(
            "СГ-stroke_w0",
            sg(
                "0 0 120 80",
                "0 0 0 1 K 0 w 5 10.5 m 115 12.7 l S 10 70.3 m 100 20.6 l S\n",
                "",
                Vec::new(),
            ),
            0.0,
        ),
        stroke(
            "СГ-stroke_w03",
            sg(
                "0 0 120 80",
                "0 0 0 1 K 0.3 w 5 10.5 m 115 12.7 l S 10 70.3 m 100 20.6 l S\n",
                "",
                Vec::new(),
            ),
            0.3,
        ),
        stroke(
            "СГ-stroke_w1",
            sg(
                "0 0 120 80",
                "0.8 0 0.2 0 K 1 w 5 10.25 m 115 40.75 l S 20 75 m 60.4 5 l S\n",
                "",
                Vec::new(),
            ),
            1.0,
        ),
        stroke(
            "СГ-stroke_round",
            sg(
                "0 0 120 80",
                "0 0.9 0.3 0 K 3.3 w 1 J 1 j 10 10 m 40 70 l 70 15 l 110 65 l S\n",
                "",
                Vec::new(),
            ),
            3.3,
        ),
        stroke(
            "СГ-dash",
            sg(
                "0 0 120 80",
                "0 0 0 0.8 K 1.5 w [6 3.5] 1.2 d 5 40.3 m 115 45.6 l S 60 5 m 62 75 l S\n",
                "",
                Vec::new(),
            ),
            1.5,
        ),
        other(
            "СГ-text",
            sg(
                "0 0 160 80",
                "0 0 0 1 k BT /F1 12 Tf 5.3 60.4 Td (Sglazhivanie 12) Tj /F1 40 Tf 0 -45 Td \
                 (AaWg) Tj ET\n",
                FONT,
                Vec::new(),
            ),
            TEXT,
        ),
        other(
            "СГ-text_small",
            sg(
                "0 0 120 40",
                "0.9 0.6 0 0 k BT /F1 6 Tf 3.7 20.2 Td (small text 6 pt, 0123456789) Tj ET\n",
                FONT,
                Vec::new(),
            ),
            TEXT,
        ),
        vector(
            "СГ-spot_edges",
            sg(
                "0 0 120 80",
                "0.3 0 0 0 k 5 5 100 60 re f /S0 cs 0.7 scn 20.4 10.6 60.3 40.2 re f \
                 /S0 cs 1 scn 70.15 30.35 40.5 40.5 re f\n",
                SPOT,
                Vec::new(),
            ),
        ),
        vector(
            "СГ-ca",
            sg(
                "0 0 120 80",
                "0 0 0 1 k 10.3 10.3 60 40 re f /Half gs 0.8 0.2 0 0 k 40.6 20.6 60 40 re f\n",
                OP,
                Vec::new(),
            ),
        ),
        other(
            "СГ-op",
            sg(
                "0 0 120 80",
                "0.6 0 0 0 k 10.3 10.3 60 40 re f /OPon gs /S0 cs 1 scn 40.6 20.6 60 40 re f\n",
                &format!("{OP} {SPOT}"),
                Vec::new(),
            ),
            "край оверпринта (Р6)",
        ),
        other(
            "СГ-image",
            sg(
                "0 0 120 80",
                "q 50.3 0 0 30.6 10.4 20.2 cm /Im0 Do Q\n",
                "/XObject << /Im0 5 0 R >>",
                vec![image],
            ),
            "изображение: gs не сглаживает (research/29 §3.2)",
        ),
        // Осевой шейдинг (тип 2, готов с части 2 S1-19) в обтравке с дробными краями. gs
        // AA4 не сглаживает ни `sh`, ни край обтравки (`research/29` §3.2, Г7, Г8b):
        // настоящие — на крайних столбцах и строках обтравки и, у `png16m` при 150 dpi,
        // один столбец внутри с |Δ| 3.
        other(
            "СГ-sh",
            sg(
                "0 0 120 80",
                "q 10.3 10.6 90.4 50.2 re W n /Sh sh Q\n",
                shading,
                Vec::new(),
            ),
            "sh и край обтравки: gs не сглаживает (research/29 §3.2)",
        ),
        // Содержимое за верхом страницы при d = −2: gs режет его обтравкой страницы в
        // целых пикселях и закрашивает верхнюю строку целиком, а у растра k × dpi над
        // строкой 0 — бумага.
        other(
            "СГ-page_edge",
            sg(
                "0 0 120 80.55",
                &format!("0.7 0.2 0 0 k {CIRCLE} f\n"),
                "",
                Vec::new(),
            ),
            "край обтравки страницы: gs режет в целых пикселях (research/29 §3.2)",
        ),
        other(
            "СГ-clip",
            sg(
                "0 0 120 120",
                &format!("q {CIRCLE} W n 0 0 0 1 k 0 0 120 120 re f Q\n"),
                "",
                Vec::new(),
            ),
            "край обтравки: gs не сглаживает (research/29 §3.2)",
        ),
        vector("СГ-h_plus2", tall("80.45")),
        vector("СГ-h_minus2", tall("80.55")),
        vector("СГ-h_plus1", tall("80.3")),
        vector("СГ-h_minus1", tall("80.7")),
        vector(
            "СГ-thin_fill",
            sg(
                "0 0 120 80",
                "0 0 0 1 k 10.4 5 0.3 70 re f 20.1 5 0.6 70 re f 5 40.35 110 0.2 re f\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-star_eo",
            sg(
                "0 0 120 120",
                "0.1 0.7 0 0 k 60 110.3 m 85.5 15.2 l 10.7 75.4 l 109.6 75.4 l 34.4 15.2 l h f*\n",
                "",
                Vec::new(),
            ),
        ),
        other(
            "СГ-text_rot",
            sg(
                "0 0 120 120",
                "0 0.9 0.9 0 k BT /F1 18 Tf 0.94 0.34 -0.34 0.94 20.3 15.7 Tm (Rotated 20) Tj \
                 ET\n",
                FONT,
                Vec::new(),
            ),
            TEXT,
        ),
        // Встроенный Type 1 (`t1.pfb` — контуры Liberation Sans, кубические, без
        // байткода): высота 84 pt даёт d = 0 при 72 и 150 dpi (84 и 175 строк, 4 × dpi — 336
        // и 700); начало каждого глифа и базовая линия — на целом пикселе при dpi и при
        // 4 × dpi (x кратно 24 pt, y 60 pt: 24 и 50 пикселей от верха). Ни начала глифа, ни
        // TrueType.
        other(
            "СГ-text_px",
            sg(
                "0 0 168 84",
                "0 0 0 1 k BT /T1 24 Tf 24 60 Td (H) Tj 24 0 Td (a) Tj 24 0 Td (m) Tj 24 0 Td \
                 (b) Tj 24 0 Td (g) Tj 24 0 Td (e) Tj ET\n",
                "/Font << /T1 5 0 R >>",
                type1_font(),
            ),
            TEXT,
        ),
        // Все четыре края — в 1/1024 пикселя до целого при 72 dpi: x 19,999… и 49,999…, y
        // устройства 60 − 50,000… = 39,999… и 60 − 20,000… = 69,999….
        other(
            "СГ-subpixel_edge",
            sg(
                "0 0 80 60",
                "0 0 0 1 k 19.9990234375 20.0009765625 30 30 re f\n",
                "",
                Vec::new(),
            ),
            SUBPIXEL,
        ),
        vector(
            "СГ-spot_tints",
            sg(
                "0 0 120 80",
                "/S0 cs 0.15 scn 5.5 5.5 50.3 50.3 re f /S0 cs 0.45 scn 30.25 20.75 50.3 40.1 re f \
                 /S0 cs 0.85 scn 60.6 30.6 50.2 40.2 re f\n",
                SPOT,
                Vec::new(),
            ),
        ),
        vector("СГ-rotate90", {
            let mut pdf = Pdf::new("0 0 80.45 120", "0 0 0 1 k 10.3 5.4 40.4 30.2 re f\n");
            pdf.page.push_str(" /Rotate 90");
            pdf.bytes()
        }),
    ]
}

fn sg_options(dpi: u32) -> PreviewOptions {
    let mut o = aa_options(dpi);
    o.transparent = true;
    o
}

/// Own preview of an input at a resolution (and the label it waits for), the outcome of [`own_once`].
type Own = Result<Option<Preview>, String>;

/// Превью случая: у ждущего — `NotReady` с его меткой (`None`); у готового — k = 4. One
/// preview per input and resolution for `sg_hashes` and `sg_with_gs` (S1-81-P6, pattern 1).
fn own(case: &Sg, dpi: u32) -> Own {
    type Cell = Arc<OnceLock<Own>>;
    type Key = (Vec<u8>, u32, Option<&'static str>);
    static MEMO: Mutex<BTreeMap<Key, Cell>> = Mutex::new(BTreeMap::new());
    let cell = MEMO
        .lock()
        .unwrap()
        .entry((case.pdf.clone(), dpi, case.waits))
        .or_default()
        .clone();
    cell.get_or_init(|| own_once(case, dpi)).clone()
}

/// [`own`] without the memo.
fn own_once(case: &Sg, dpi: u32) -> Own {
    match (run(&case.pdf, &sg_options(dpi)), case.waits) {
        (Err(Error::NotReady(missing)), Some(label)) if missing.iter().any(|m| m.task == label) => {
            Ok(None)
        }
        (Ok(p), None) if p.k == 4 => Ok(Some(p)),
        (Ok(p), None) => Err(format!("k = {} вместо 4", p.k)),
        (other, waits) => Err(format!(
            "ждали {}, вышло {:?}",
            waits.map_or("превью".into(), |w| format!("NotReady «{w}»")),
            other.map(|p| p.k)
        )),
    }
}

/// The memo of [`own`] gives what [`own_once`] gives: every fifth СГ case at every
/// resolution; the second call takes the memo (S1-81-P6, pattern 1).
#[test]
fn own_memo_equals_preview() {
    type Seen = (
        u32,
        u32,
        u8,
        Vec<u8>,
        Vec<u8>,
        Option<Vec<u8>>,
        Vec<&'static str>,
    );
    let seen = |o: Own| -> Result<Option<Seen>, String> {
        o.map(|p| {
            p.map(|p| {
                let codes = codes(&p);
                (p.width, p.height, p.k, p.cmyk, p.rgb, p.alpha, codes)
            })
        })
    };
    let mut checked = 0;
    for case in sg_cases().into_iter().step_by(5) {
        for dpi in DPIS {
            let direct = seen(own_once(&case, dpi));
            for _ in 0..2 {
                assert_eq!(seen(own(&case, dpi)), direct, "{} {dpi}", case.name);
            }
            checked += 1;
        }
    }
    eprintln!("preview memo: {checked} = preview without it");
}

fn composite_hash(w: u32, h: u32, cmyk: &[u8]) -> String {
    gsref::hex(&gsref::composite_hash(&gsref::Composite {
        width: w,
        height: h,
        cmyk: cmyk.to_vec(),
        colors: Vec::new(),
    }))
}

fn regen() -> bool {
    std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1")
}

type Row = (String, String, String, String);

fn read_file() -> BTreeMap<String, Row> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [name, dpi, sha, size, composite, alpha] = cols[..] else {
                panic!("строка {FILE}: {line}")
            };
            (
                format!("{name}\t{dpi}"),
                (
                    sha.to_string(),
                    size.to_string(),
                    composite.to_string(),
                    alpha.to_string(),
                ),
            )
        })
        .collect()
}

#[test]
fn sg_family_is_complete() {
    let cases = sg_cases();
    let ready = cases.iter().filter(|c| c.waits.is_none()).count();
    assert!(ready >= 20, "СГ — {ready} готовых случаев");
    let mut names: Vec<&str> = cases.iter().map(|c| c.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), cases.len(), "повтор имени");
}

/// Свой сглаженный композит и альфа СГ против файла (без gs).
#[test]
fn sg_hashes() {
    if regen() {
        eprintln!("sg_hashes: пропуск — идёт пересчёт файла");
        return;
    }
    let file = read_file();
    let profiles = Set::Gsref.render();
    let mut errors = Vec::new();
    for case in sg_cases() {
        for dpi in DPIS {
            let key = format!("{}\t{dpi}", case.name);
            let p = match own(&case, dpi) {
                Ok(Some(p)) => p,
                Ok(None) => continue,
                Err(e) => {
                    errors.push(format!("{key}: {e}"));
                    continue;
                }
            };
            // Прозрачный фон (С2): где все подпиксели закрашены, цвет — тот же, что на
            // бумаге.
            let opaque = srgb_from_composite(&p.cmyk, &profiles).unwrap();
            let alpha = p.alpha.as_deref().unwrap();
            let full = (0..alpha.len())
                .filter(|&i| alpha[i] == 255 && p.rgb[3 * i..3 * i + 3] != opaque[3 * i..3 * i + 3])
                .count();
            if full > 0 {
                errors.push(format!(
                    "{key}: при α = 255 цвет ≠ цвету на бумаге в {full}"
                ));
            }
            let sha = gsref::hex(&gsref::sha256(&case.pdf));
            let row = (
                sha,
                format!("{}x{}", p.width, p.height),
                composite_hash(p.width, p.height, &p.cmyk),
                gsref::hex(&gsref::sha256(alpha)),
            );
            match file.get(&key) {
                None => errors.push(format!("{key}: нет строки; {HINT}")),
                Some(r) if r.0 != row.0 => errors.push(format!("{key}: вход изменился; {HINT}")),
                Some(r) if *r != row => errors.push(format!("{key}: свой ≠ файл")),
                _ => {}
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Рецепт эталона превью: профили набора и карта невстроенных шрифтов движка у всех
/// устройств — у `png16m` по умолчанию её нет (база Hayro S1-13), а превью рисует
/// невстроенные шрифты по ней (`crates/ifpdf-font/fonts/fontmap.txt`).
fn recipe(device: gsref::Device, dpi: u32) -> gsref::Recipe {
    let mut r = gsref::Recipe::new(device, dpi);
    r.profiles = Some(Set::Gsref.recipe());
    r.fonts = true;
    r
}

fn u8_ink(plane: &gsref::Plane) -> &[u8] {
    match &plane.ink {
        gsref::Samples::U8(v) => v,
        gsref::Samples::U16(_) => panic!("16 бит"),
    }
}

/// Тот же путь от пластин `tiffsep` при k × dpi (Р6, проверка 1): усреднение каждой
/// пластины на сетку `w × h`, композит по эквивалентам `%%SeparationColor`; альфа — доля
/// подпикселей, где хоть одна пластина > 0.
fn from_plates(k_raster: &gsref::Rendered, w: u32, h: u32) -> (Vec<u8>, Vec<u8>) {
    let colors = &k_raster
        .composite
        .as_ref()
        .expect("композит tiffsep")
        .colors;
    let process = [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black"];
    let mut spots = colors.iter();
    let (kw, kh) = (k_raster.width, k_raster.height);
    let mut averaged = Vec::new();
    let mut mask = vec![0u8; (kw * kh) as usize];
    for plate in &k_raster.plates {
        let ink = u8_ink(plate);
        let e = match process.iter().position(|p| *p == plate.name.as_slice()) {
            Some(c) => {
                let mut e = [0; 4];
                e[c] = FULL;
                e
            }
            None => *spots.next().expect("эквивалент плашки"),
        };
        for (m, &v) in mask.iter_mut().zip(ink) {
            if v > 0 {
                *m = 255;
            }
        }
        averaged.push((block_average(ink, kw, kh, 4, w, h), Equivalent(e)));
    }
    let mut cmyk = vec![0u8; (4 * w * h) as usize];
    for (y, out) in cmyk.chunks_exact_mut((4 * w) as usize).enumerate() {
        let rows: Vec<(&[u8], Equivalent)> = averaged
            .iter()
            .map(|(p, e)| (&p[y * w as usize..(y + 1) * w as usize], *e))
            .collect();
        composite_row8(&rows, out);
    }
    (cmyk, block_average(&mask, kw, kh, 4, w, h))
}

/// RGB эталона по пикселям (плоскость `gsref` — 255 − v, `gsref::read::png`).
fn interleave(r: &gsref::Rendered) -> Vec<u8> {
    let planes = r.rgb.as_ref().expect("RGB эталона");
    let (a, b, c) = (u8_ink(&planes[0]), u8_ink(&planes[1]), u8_ink(&planes[2]));
    a.iter()
        .zip(b)
        .zip(c)
        .flat_map(|((r, g), b)| [255 - r, 255 - g, 255 - b])
        .collect()
}

/// Итог класса одной строкой.
fn class_line(r: &gsref::AaResult) -> String {
    format!(
        "{} (отличий {}, край {} до {}, внутри {}, настоящих {} до {}{}{})",
        r.verdict().russian(),
        r.diff,
        r.edge,
        r.edge_maxd,
        r.inside,
        r.real,
        r.real_maxd,
        if r.excused > 0 {
            format!(", принято по gs против себя (З4б) {}", r.excused)
        } else {
            String::new()
        },
        if r.real > 0 {
            format!(", первые (x, y, |Δ|) {:?}", r.first_real(4))
        } else {
            String::new()
        },
    )
}

/// Знаковый тест (`research/20` §7; решение координатора М1 — считается, не роняет).
fn sign_line(s: &gsref::SignTest) -> String {
    let first = s
        .first_failed
        .first()
        .map(|g| {
            format!(
                ", первая ({}, {})–({}, {}) +{}/−{}",
                g.x0, g.y0, g.x1, g.y1, g.plus, g.minus
            )
        })
        .unwrap_or_default();
    format!(
        "; знак: +{}/−{}{}, групп {}, провал {}{first}",
        s.plus,
        s.minus,
        if s.whole_fails {
            " (перекос)"
        } else {
            ""
        },
        s.groups,
        s.failed
    )
}

/// A5 с gs: точная проверка и класс «край сглаживания».
#[test]
fn sg_with_gs() {
    if !gs_ready("sg_with_gs") {
        assert!(!regen(), "пересчёт файла — только с gs на macOS");
        return;
    }
    let cache = cache();
    let inputs = Temp::new("s121-sg");
    let file = read_file();
    let thresholds = gsref::AaThresholds::default();
    let profiles = Set::Gsref.render();
    let mut errors = Vec::new();
    let mut lines = Vec::new();
    let mut report = Vec::new();
    let mut shifts = Vec::new();
    for case in sg_cases() {
        let input = input(&inputs.0, case.name, &case.pdf);
        for dpi in DPIS {
            let key = format!("{}\t{dpi}", case.name);
            let mut fail = |e: String| errors.push(format!("{key}: {e}"));
            let p = match own(&case, dpi) {
                Ok(Some(p)) => p,
                Ok(None) => continue,
                Err(e) => {
                    fail(e);
                    continue;
                }
            };
            let (w, h) = (p.width, p.height);
            let reference = |r: &gsref::Recipe| {
                let (rendered, complaint) =
                    gsref::reference_full(&cache, &input, 1, r).expect("эталон gs");
                (rendered, complaint)
            };
            // Точная проверка: тот же путь от пластин `tiffsep` при 4 × dpi.
            let (k_raster, complaint) = reference(&recipe(gsref::Device::Tiffsep, 4 * dpi));
            if complaint {
                fail("жалоба gs у tiffsep".into());
            }
            shifts.push(format!(
                "{key}: d = {}",
                ifpdf_preview::shift(k_raster.height, 4, h)
            ));
            let (cmyk, alpha) = from_plates(&k_raster, w, h);
            let diff = |a: &[u8], b: &[u8], n: usize| {
                a.chunks(n).zip(b.chunks(n)).filter(|(x, y)| x != y).count()
            };
            let d = diff(&p.cmyk, &cmyk, 4);
            if d > 0 {
                fail(format!(
                    "композит ≠ пути от tiffsep при k × dpi в {d} пикселях"
                ));
            }
            let d = diff(p.alpha.as_deref().unwrap(), &alpha, 1);
            if d > 0 {
                fail(format!(
                    "альфа ≠ пути от tiffsep при k × dpi в {d} пикселях"
                ));
            }
            // Класс «край сглаживания» против gs AA 4.
            let mut aa = recipe(gsref::Device::Tiffsep, dpi);
            aa.aa = 4;
            let (tiffsep_aa, _) = reference(&aa);
            let theirs = tiffsep_aa.composite.as_ref().expect("композит tiffsep AA");
            let on_plates = gsref::compare_aa(
                (&p.cmyk, w, h),
                (&theirs.cmyk, theirs.width, theirs.height),
                4,
                &thresholds,
            );
            let mut sim = recipe(gsref::Device::Png16m, dpi);
            sim.aa = 4;
            sim.simulate = true;
            let (png, _) = reference(&sim);
            let theirs_rgb = interleave(&png);
            // `png16m` — на белой бумаге: свой RGB — из композита на бумаге (у СГ фон
            // прозрачный, `p.rgb` — цвет краски, С2).
            let on_rgb = gsref::compare_aa(
                (&srgb_from_composite(&p.cmyk, &profiles).unwrap(), w, h),
                (&theirs_rgb, png.width, png.height),
                3,
                &thresholds,
            );
            // `png16m /simulate` сам расходится со своим композитом `tiffsep` (З4б): тот же
            // класс для gs — sRGB композита `tiffsep` AA 4 против `png16m` AA 4; свой
            // настоящий пиксель принимается, только если на том же месте настоящий и у gs
            // (решение координатора М2).
            let gs_self = gsref::compare_aa(
                (
                    &srgb_from_composite(&theirs.cmyk, &profiles).unwrap(),
                    theirs.width,
                    theirs.height,
                ),
                (&theirs_rgb, png.width, png.height),
                3,
                &thresholds,
            );
            let on_rgb = on_rgb.excuse(&gs_self);
            for (label, r) in [
                ("tiffsep AA4", &on_plates),
                ("png16m /simulate AA4", &on_rgb),
            ] {
                report.push(format!(
                    "{key}: {label} — {}{}{}",
                    class_line(r),
                    sign_line(&r.sign),
                    reason_of(&case)
                        .map(|c| format!("; причина: {c}"))
                        .unwrap_or_default()
                ));
                if reason_of(&case).is_none() && r.verdict() == gsref::Verdict::Divergence {
                    fail(format!(
                        "{label}: расхождение, настоящих {} до {}, первые {:?}",
                        r.real,
                        r.real_maxd,
                        r.first_real(8)
                    ));
                }
            }
            let sha = gsref::hex(&gsref::sha256(&case.pdf));
            let row = (
                sha.clone(),
                format!("{w}x{h}"),
                composite_hash(w, h, &cmyk),
                gsref::hex(&gsref::sha256(&alpha)),
            );
            if !regen() {
                match file.get(&key) {
                    None => fail(format!("нет строки; {HINT}")),
                    Some(r) if r.0 != row.0 => fail(format!("вход изменился; {HINT}")),
                    Some(r) if *r != row => fail(format!("эталон gs ≠ файл; {HINT}")),
                    _ => {}
                }
            }
            lines.push(format!("{key}\t{}\t{}\t{}\t{}", row.0, row.1, row.2, row.3));
        }
    }
    if regen() {
        let mut text = String::from(
            "# СГ (бриф S1-21, A5): имя\tdpi\tsha256 входа\tразмер\tхеш композита и sha256 \
             альфы пути от пластин tiffsep при 4 × dpi. Пересчёт — только из эталонов gs.\n",
        );
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("{FILE} пересчитан");
    }
    for line in shifts.iter().chain(&report) {
        eprintln!("{line}");
    }
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    assert!(errors.is_empty(), "СГ с gs{kept}:\n{}", errors.join("\n"));
    eprintln!("СГ с gs: {} из {}", lines.len(), lines.len());
}

// ---------- A8: пределы превью (release, по одному, `--ignored`) ----------

/// Страница `w × h` pt: заливка всей страницы K, затем `spots` плашек мелкими квадратами.
fn big(w: u32, h: u32, spots: usize) -> Vec<u8> {
    let mut resources = String::from("/ColorSpace <<");
    let mut content = format!("0 0 0 1 k 0 0 {w} {h} re f\n");
    for s in 0..spots {
        resources.push_str(&format!(
            " /S{s} [/Separation /Spot{s} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]"
        ));
        content.push_str(&format!(
            "/S{s} cs 1 scn {} {} 5 5 re f\n",
            10 + 6 * (s % 60),
            10 + 6 * (s / 60)
        ));
    }
    resources.push_str(" >>");
    page(&format!("0 0 {w} {h}"), &content, &resources)
}

/// A8: A3 при 600 dpi, 60 плашек, сглаживание — `render.limit` до выделения: не проходит
/// и при k = 1: 64 плоскости × 69,6 Мпкс = 4,46 ГБ и память превью 7 × 69,6 Мпкс = 0,49 ГБ
/// при пределе 4 ГиБ.
#[test]
#[ignore]
fn a8_a3_600_spots60() {
    let started = std::time::Instant::now();
    let r = run(&big(842, 1191, 60), &aa_options(600));
    match r {
        Err(Error::Limit {
            what: "memory",
            need,
            limit,
        }) => {
            assert!(need > limit);
            eprintln!(
                "A3 600 dpi, 60 плашек: Limit memory {need} > {limit}, {} мс",
                started.elapsed().as_millis()
            );
        }
        other => panic!("ждали Limit memory, вышло {:?}", other.map(|p| p.k)),
    }
}

/// A8: A4 при 300 dpi, 20 плашек, сглаживание; `Error::Limit` посреди прогона при k = 4
/// (предел отсчётов меньше заливки страницы при 1 200 dpi) — повтор с k = 2.
#[test]
#[ignore]
fn a8_a4_300_spots20_limit_in_run() {
    let mut o = aa_options(300);
    // Заливка страницы: 139 Мпкс при k = 4, 34,8 Мпкс при k = 2.
    o.render.limits.pixels = 50_000_000;
    let started = std::time::Instant::now();
    let p = run(&big(595, 842, 20), &o).unwrap();
    assert_eq!(p.k, 2);
    eprintln!(
        "A4 300 dpi, 20 плашек: k = {}, {} мс",
        p.k,
        started.elapsed().as_millis()
    );
}

/// A8: A4 при 300 dpi, сглаживание, предел памяти 1 ГиБ — k = 4.
#[test]
#[ignore]
fn a8_a4_300_k4_in_1gib() {
    let mut o = aa_options(300);
    o.render.limits.memory = 1 << 30;
    let started = std::time::Instant::now();
    let p = run(&big(595, 842, 0), &o).unwrap();
    assert_eq!(p.k, 4);
    eprintln!("A4 300 dpi: k = 4, {} мс", started.elapsed().as_millis());
}
