//! A8 S1-21: пределы и бомбы слоёв и аннотаций. `#[ignore]`, release, по одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test r11_bombs -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Время — лучшее из трёх прогонов.

mod common;

use std::time::{Duration, Instant};

use common::*;
use ifpdf_content::{Interpreter, Options};
use ifpdf_model::ErrorKind;
use ifpdf_render::{Error, render};

fn best(mut f: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap()
}

/// Страница с `count` разными OCMD (`/OCGs [5 0 R]` — массив, у каждой своя память
/// видимости) и `BDC` с каждой; у OCG 5 `/Intent` из `names` имён (`Design`…, `View`).
fn ocmds(count: usize, names: usize) -> Vec<u8> {
    let mut intent = "/Design ".repeat(names.saturating_sub(1));
    intent.push_str("/View");
    let mut pdf = Pdf::new("0 0 100 100", "");
    pdf.catalog = " /OCProperties << /OCGs [5 0 R] /D << >> >>".into();
    pdf.objects
        .push(format!("<< /Type /OCG /Name (L) /Intent [{intent}] >>").into_bytes());
    let mut properties = String::new();
    let mut content = String::new();
    for index in 0..count {
        pdf.objects
            .push(b"<< /Type /OCMD /OCGs [5 0 R] /P /AnyOn >>".to_vec());
        properties.push_str(&format!("/m{index} {} 0 R ", 6 + index));
        content.push_str(&format!("/OC /m{index} BDC 0 0 1 1 re f EMC\n"));
    }
    pdf.resources = format!("/Properties << {properties}>>");
    pdf.content = content.into_bytes();
    pdf.bytes()
}

fn inks(bytes: &[u8]) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница").expect("страница");
    interpreter.inks(&page).expect("проход");
}

/// Ревью диффа части 1, п. 4: намерение OCG считается один раз — длина `/Intent` не
/// умножается на число OCMD. Отношение: 20 000 OCMD с `/Intent` на 10⁵ имён — не дольше
/// трёх сумм «20 000 OCMD с одним именем» и «одна OCMD с 10⁵ имён».
#[test]
#[ignore]
fn intent_is_read_once_per_group() {
    const COUNT: usize = 20_000;
    const NAMES: usize = 100_000;
    let big = ocmds(COUNT, NAMES);
    let small = ocmds(COUNT, 1);
    let one = ocmds(1, NAMES);
    let t_big = best(|| inks(&big));
    let t_small = best(|| inks(&small));
    let t_one = best(|| inks(&one));
    eprintln!(
        "OCMD × /Intent: {COUNT} × {NAMES} — {t_big:?}; {COUNT} × 1 — {t_small:?}; 1 × {NAMES} \
         — {t_one:?}"
    );
    assert!(
        t_big <= 3 * (t_small + t_one),
        "{t_big:?} > 3 × ({t_small:?} + {t_one:?})"
    );
}

/// Страница 200 × 100 с `count` печатными аннотациями `Square` одного вида (объект 5):
/// `/Annots` — массив-объект 7 из `count` ссылок на аннотацию 6. Прямыми словарями 10⁶
/// аннотаций не пройдут предел `value_items` модели (10⁶ элементов значения), разными
/// объектами — предел `entries` (10⁵ записей xref).
fn annotations(count: usize) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 200 100", "");
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
        b"0 1 0 0 k 0 0 1 1 re f",
    ));
    pdf.objects.push(
        b"<< /Type /Annot /Subtype /Square /F 4 /Rect [100 0 200 100] /AP << /N 5 0 R >> >>"
            .to_vec(),
    );
    pdf.objects
        .push(format!("[{}]", "6 0 R ".repeat(count)).into_bytes());
    pdf.page.push_str(" /Annots 7 0 R");
    pdf.bytes()
}

fn render_page(bytes: &[u8]) -> Result<(), Error> {
    let doc = open(bytes);
    let page = doc.page(1).expect("страница").expect("страница");
    render(&doc, &page, &ifpdf_render::Options::new(72)).map(|_| ())
}

/// A8: 10⁶ печатных аннотаций с одним видом — `Ok` или предел; время линейное: 3 · 10⁵
/// не дольше 4,5 × 10⁵. «10⁶» — 999 000: массив с самим собой не больше 10⁶ элементов.
#[test]
#[ignore]
fn million_annotations_are_linear() {
    let small = annotations(100_000);
    let mid = annotations(300_000);
    let t_small = best(|| render_page(&small).expect("10⁵ аннотаций"));
    let t_mid = best(|| render_page(&mid).expect("3 · 10⁵ аннотаций"));
    let big = annotations(999_000);
    let t = Instant::now();
    let outcome = render_page(&big);
    let t_big = t.elapsed();
    eprintln!(
        "аннотации: 10⁵ — {t_small:?}, 3 · 10⁵ — {t_mid:?}, 999 000 — {t_big:?}, {outcome:?}"
    );
    assert!(
        matches!(outcome, Ok(()) | Err(Error::Limit { .. })),
        "{outcome:?}"
    );
    assert!(
        t_mid.as_secs_f64() <= 4.5 * t_small.as_secs_f64(),
        "{t_mid:?} > 4,5 × {t_small:?}"
    );
}

/// A8: вид — форма, вложенная 1 025 раз: предел глубины, не переполнение стека. Отношение
/// (Н5 ревью диффа части 2): отказ — `Limit` при пределе `depth` по умолчанию, а с пределом
/// вдвое выше тот же вход рисуется.
#[test]
#[ignore]
fn deep_view_is_depth_limit() {
    const DEPTH: usize = 1_025;
    let mut pdf = Pdf::new("0 0 200 100", "");
    // Объект 5 — вид, 6…5 + DEPTH — вложенные формы; последняя пуста.
    for level in 0..=DEPTH {
        let id = 5 + level;
        let (resources, content) = if level < DEPTH {
            (
                format!("/Resources << /XObject << /F {} 0 R >> >>", id + 1),
                "/F Do",
            )
        } else {
            (String::new(), "0 0 1 1 re f")
        };
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {resources}"),
            content.as_bytes(),
        ));
    }
    pdf.page
        .push_str(" /Annots [<</Subtype/Square/F 4/Rect[100 0 200 100]/AP<</N 5 0 R>>>>]");
    let bytes = pdf.bytes();
    let outcome = render_page(&bytes);
    eprintln!("вид вложенностью {DEPTH}: {outcome:?}");
    match outcome {
        Err(Error::Pdf(e)) => assert_eq!(e.kind, ErrorKind::Limit, "{e}"),
        other => panic!("ждали предел глубины, вышло {other:?}"),
    }
    let mut options = ifpdf_render::Options::new(72);
    assert!(options.content.depth < DEPTH, "предел по умолчанию");
    options.content.depth = 2 * DEPTH;
    let doc = open(&bytes);
    let page = doc.page(1).expect("страница").expect("страница");
    let deeper = render(&doc, &page, &options).map(|_| ());
    assert!(deeper.is_ok(), "с пределом {}: {deeper:?}", 2 * DEPTH);
}

/// A8: `/Rect` 10⁹ pt и вырожденная `/Matrix` вида — без паники. Переполнение float32
/// (Н5 ревью диффа части 2): `/Matrix` 10⁻⁴⁰ gs читает как 0 (B′ вырожден только по
/// числам gs); `/Matrix` 10⁻³⁸ при `/Rect` 10⁹ даёт масштаб 10⁴⁵ — бесконечность во
/// float32; `/Rect` 10³⁹ (вещественное: такое целое модель не читает) — за пределом
/// чтения gs и float32.
#[test]
#[ignore]
fn huge_rect_and_flat_matrix_do_not_panic() {
    for (rect, matrix) in [
        ("0 0 1000000000 1000000000", ""),
        ("-1000000000 -1000000000 1000000000 1000000000", ""),
        ("100 0 200 100", "/Matrix [0 0 0 0 0 0]"),
        ("0 0 1000000000 1000000000", "/Matrix [0 0 0 0 0 0]"),
        (
            "0 0 1000000000 1000000000",
            "/Matrix [0.000000000000000000000000000001 0 0 0.000000000000000000000000000001 0 0]",
        ),
        (
            "100 0 200 100",
            "/Matrix [0.0000000000000000000000000000000000000001 0 0 0.0000000000000000000000000000000000000001 0 0]",
        ),
        (
            "0 0 1000000000 1000000000",
            "/Matrix [0.00000000000000000000000000000000000001 0 0 0.00000000000000000000000000000000000001 0 0]",
        ),
        ("0 0 1000000000000000000000000000000000000000.0 100", ""),
        (
            "-1000000000000000000000000000000000000000.0 0 1000000000000000000000000000000000000000.5 100",
            "",
        ),
    ] {
        let mut pdf = Pdf::new("0 0 200 100", "");
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {matrix}"),
            b"0 1 0 0 k 0 0 100 100 re f",
        ));
        pdf.page.push_str(&format!(
            " /Annots [<</Subtype/Square/F 4/Rect[{rect}]/AP<</N 5 0 R>>>>]"
        ));
        let outcome = render_page(&pdf.bytes());
        eprintln!(
            "/Rect [{rect}] {matrix}: {:?}",
            outcome.as_ref().map_err(Error::code)
        );
    }
}

/// Страница с `count` OCMD и `BDC` с каждой; у всех `/OCGs` — один массив-объект из
/// `groups` ссылок на OCG. `direct` — OCMD прямыми словарями в `/Properties`, иначе —
/// объектами.
fn shared_ocmds(count: usize, groups: usize, direct: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "");
    // Объект 5 — массив OCG, объекты 6 … 5 + groups — OCG.
    let refs: String = (0..groups).map(|g| format!("{} 0 R ", 6 + g)).collect();
    pdf.catalog = " /OCProperties << /OCGs 5 0 R /D << >> >>".into();
    pdf.objects.push(format!("[{refs}]").into_bytes());
    for _ in 0..groups {
        pdf.objects.push(b"<< /Type /OCG /Name (L) >>".to_vec());
    }
    let mut properties = String::new();
    let mut content = String::new();
    for index in 0..count {
        if direct {
            properties.push_str(&format!(
                "/m{index} << /Type /OCMD /OCGs 5 0 R /P /AllOn >> "
            ));
        } else {
            pdf.objects
                .push(b"<< /Type /OCMD /OCGs 5 0 R /P /AllOn >>".to_vec());
            properties.push_str(&format!("/m{index} {} 0 R ", 6 + groups + index));
        }
        content.push_str(&format!("/OC /m{index} BDC 0 0 1 1 re f EMC\n"));
    }
    pdf.resources = format!("/Properties << {properties}>>");
    pdf.content = content.into_bytes();
    pdf.bytes()
}

/// A8: 10⁵ OCMD по 10⁴ OCG. Объектами — предел модели до работы: записей xref больше
/// `Limits::entries` (10⁵), документ не открывается; эта половина проверяет только предел
/// записей xref, а не OCMD. Прямыми словарями в `/Properties` с общим `/OCGs` — проходят:
/// `Ok`, время линейное — 10⁵ OCMD не дольше 15 × 10⁴. Линейность и у объектов, и у прямых
/// словарей даёт память видимости по ссылке `/OCGs` (`ifpdf-content/src/memo.rs`, ключ
/// `Membership`); держит её вторая половина.
#[test]
#[ignore]
fn ocmd_bomb_is_refused_before_work_or_linear() {
    let objects = shared_ocmds(100_000, 10_000, false);
    let t = Instant::now();
    let opened = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(objects),
        &ifpdf_model::Limits::default(),
    );
    let t_open = t.elapsed();
    match opened {
        Err(error) => assert_eq!(error.kind, ErrorKind::Limit, "{error:?}"),
        Ok(_) => panic!("10⁵ OCMD объектами открылись"),
    }
    let small = shared_ocmds(10_000, 10_000, true);
    let big = shared_ocmds(100_000, 10_000, true);
    let t_small = best(|| render_page(&small).expect("10⁴ OCMD"));
    let t_big = best(|| render_page(&big).expect("10⁵ OCMD"));
    eprintln!(
        "OCMD × OCG: 10⁵ × 10⁴ объектами — Limit за {t_open:?}; прямыми: 10⁴ — {t_small:?}, \
         10⁵ — {t_big:?}"
    );
    assert!(
        t_big.as_secs_f64() <= 15.0 * t_small.as_secs_f64(),
        "{t_big:?} > 15 × {t_small:?}"
    );
}
