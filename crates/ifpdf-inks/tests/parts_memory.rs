//! Счёт памяти плана частей (бриф S1-76, П1–П3): наклоны оценки и настоящей памяти по
//! стадиям (`design.md` §2, Т1), фантом меток, рост `Colors::own` в счёте, счёт `decide`
//! и `write`.
//!
//! Счётный распределитель — по образцу `ifpdf-content/tests/bombs.rs`; тесты этого
//! бинарника идут по одному (`serial`): счётчик общий на процесс.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use common::{Doc, Page, form, sep, stream};
use ifpdf_inks::Limits;
use ifpdf_inks::parts::{
    Change, Layers, MemProbe, NewColor, Rule, Select, Side, memory_probe, plan,
};
use support::open;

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

fn rule(sides: &[Side], change: Change) -> Rule {
    Rule {
        select: Select::new(sides.iter().copied().collect(), Layers::All),
        change,
    }
}

/// `PathFill` → `Gray(0)`.
fn gray() -> Vec<Rule> {
    let mut change = Change::default();
    change.color = Some(NewColor::Gray(0.0));
    vec![rule(&[Side::PathFill], change)]
}

/// `PathFill` → только наложение (учёт цвета выключен).
fn overprint() -> Vec<Rule> {
    let mut change = Change::default();
    change.overprint = Some(true);
    vec![rule(&[Side::PathFill], change)]
}

fn one_page(content: &str, resources: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let page = Page::new(content.as_bytes(), resources).extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]);
    for (number, body) in extra {
        doc = doc.obj(number, &body);
    }
    doc.bytes()
}

/// Б1: страница `i/N g /Fm0 Do` × N, `Fm0` = `0 0 1 1 re f`.
fn b1(n: usize) -> Vec<u8> {
    let mut content = String::with_capacity(n * 24);
    for i in 0..n {
        content.push_str(&format!("{:.6} g /Fm0 Do\n", i as f64 / n as f64));
    }
    one_page(
        &content,
        "<</XObject <</Fm0 10 0 R>>>>",
        vec![(10, form(b"0 0 1 1 re f", "", ""))],
    )
}

/// Б2 и Б2о: страница `0.5 g 0 0 1 1 re f` × N.
fn b2(n: usize) -> Vec<u8> {
    one_page(&"0.5 g 0 0 1 1 re f\n".repeat(n), "", Vec::new())
}

/// Б3: N форм `0.5 g 0 0 1 1 re f`, страница `/F<i> Do` × N.
fn b3(n: usize) -> Vec<u8> {
    let mut content = String::new();
    let mut names = String::new();
    let mut extra = Vec::with_capacity(n);
    for i in 0..n {
        content.push_str(&format!("/F{i} Do\n"));
        names.push_str(&format!("/F{i} {} 0 R ", 100 + i));
        extra.push((100 + i as u32, form(b"0.5 g 0 0 1 1 re f", "", "")));
    }
    one_page(&content, &format!("<</XObject <<{names}>>>>"), extra)
}

/// Б4: `Fm0` = `0 0 1 1 re f q Q`, страница `/Fm0 Do` × N.
fn b4(n: usize) -> Vec<u8> {
    one_page(
        &"/Fm0 Do\n".repeat(n),
        "<</XObject <</Fm0 10 0 R>>>>",
        vec![(10, form(b"0 0 1 1 re f q Q", "", ""))],
    )
}

/// Б5: страница `/CS0 cs 0.5 scn 0 0 1 1 re f` × N, `CS0` — Separation.
fn b5(n: usize) -> Vec<u8> {
    one_page(
        &"/CS0 cs 0.5 scn 0 0 1 1 re f\n".repeat(n),
        &format!("<</ColorSpace <</CS0 {}>>>>", sep("Spot")),
        Vec::new(),
    )
}

/// Изображение 1×1 `DeviceGray` 8 бит.
fn gray_image() -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0x80],
    )
}

/// Изображения `k` из `keys`: объект `100 + k`, ресурс `/I<k>`; рисование `/I<k> Do` в
/// порядке `keys` и словарь `/XObject`.
fn images(keys: &[usize]) -> (String, String, Vec<(u32, Vec<u8>)>) {
    let mut content = String::with_capacity(keys.len() * 10);
    let mut names = String::with_capacity(keys.len() * 16);
    let mut extra = Vec::with_capacity(keys.len());
    for k in keys {
        content.push_str(&format!("/I{k} Do\n"));
        names.push_str(&format!("/I{k} {} 0 R ", 100 + k));
        extra.push((100 + *k as u32, gray_image()));
    }
    (content, format!("<</XObject <<{names}>>>>"), extra)
}

/// Б6: страница `/I<i> Do` × N, N изображений 1×1 `DeviceGray` 8 бит.
fn b6(n: usize) -> Vec<u8> {
    let (content, resources, extra) = images(&(0..n).collect::<Vec<_>>());
    one_page(&content, &resources, extra)
}

/// Худший порядок ключей (бриф П3, Т5): 0, 2, …, 20, затем 11; дальше циклом при
/// L = 20, 30, 40, …: L+2, L+4, L+6, L+8, L+10, L+1. Первые `n` членов.
fn worst_order(n: usize) -> Vec<usize> {
    let mut keys: Vec<usize> = (0..=10).map(|i| 2 * i).collect();
    keys.push(11);
    let mut l = 20;
    while keys.len() < n {
        keys.extend([l + 2, l + 4, l + 6, l + 8, l + 10, l + 1]);
        l += 10;
    }
    keys.truncate(n);
    keys
}

/// Б6х: Б6 в худшем порядке (Т5) — номера объектов, имена и порядок рисования.
fn b6x(n: usize) -> Vec<u8> {
    let (content, resources, extra) = images(&worst_order(n));
    one_page(&content, &resources, extra)
}

/// Б7: форма `F0` рисует `/I0 Do … /I<N−1> Do` (изображения Б6), страница — `/F0 Do`.
fn b7(n: usize) -> Vec<u8> {
    let (content, resources, mut extra) = images(&(0..n).collect::<Vec<_>>());
    extra.push((10, form(content.as_bytes(), &resources, "")));
    one_page("/F0 Do\n", "<</XObject <</F0 10 0 R>>>>", extra)
}

/// Шрифт Type 3 с глифом `a` (`glyph`) и `/GS0` = `<</OP true>>` в `/Resources` шрифта;
/// страница `BT /F 12 Tf (a) Tj ET` × N.
fn type3_page(n: usize, glyph: &[u8]) -> Vec<u8> {
    let extra = vec![
        (
            10,
            b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
              /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a 11 0 R>> \
              /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 \
              /LastChar 97 /Widths [1000] /Resources <</ExtGState <</GS0 12 0 R>>>>>>"
                .to_vec(),
        ),
        (11, stream("", glyph)),
        (12, b"<</OP true>>".to_vec()),
    ];
    one_page(
        &"BT /F 12 Tf (a) Tj ET\n".repeat(n),
        "<</Font <</F 10 0 R>>>>",
        extra,
    )
}

/// Б8: глиф `d0` ставит наложение `gs` до первой части — место показа заводит
/// `glyph_sets`.
fn b8(n: usize) -> Vec<u8> {
    type3_page(n, b"1000 0 d0 /GS0 gs 0 0 1 1 re f")
}

/// Б8б: Б8 без `/GS0 gs` — место показа заводит первая часть глифа.
fn b8b(n: usize) -> Vec<u8> {
    type3_page(n, b"1000 0 d0 0 0 1 1 re f")
}

/// Б9: одна часть и 4·N неиспользуемых имён `/ExtGState` `/G<i>a` … `/G<i>d` на один
/// объект `<<>>` (блок имён входа, бриф П3, Т6).
fn b9(n: usize) -> Vec<u8> {
    let mut names = String::with_capacity(n * 48);
    for i in 0..n {
        for c in ["a", "b", "c", "d"] {
            names.push_str(&format!("/G{i}{c} 10 0 R "));
        }
    }
    one_page(
        "0.5 g 0 0 1 1 re f\n",
        &format!("<</ExtGState <<{names}>>>>"),
        vec![(10, b"<<>>".to_vec())],
    )
}

/// `Image` → `CmykFromGray` (как `bomb_many_images`).
fn cmyk_images() -> Vec<Rule> {
    let mut change = Change::default();
    change.color = Some(NewColor::CmykFromGray);
    vec![rule(&[Side::Image], change)]
}

/// N форм, у каждой `/Im0 Do` (общее изображение 1×1 `DeviceGray` в её `/Resources`),
/// страница `/F<i> Do` × N.
fn images_in_forms(n: usize) -> Vec<u8> {
    let mut content = String::new();
    let mut names = String::new();
    let mut extra = Vec::with_capacity(n + 1);
    extra.push((
        10,
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[0x80],
        ),
    ));
    for i in 0..n {
        content.push_str(&format!("/F{i} Do\n"));
        names.push_str(&format!("/F{i} {} 0 R ", 100 + i));
        extra.push((
            100 + i as u32,
            form(b"/Im0 Do", "<</XObject <</Im0 10 0 R>>>>", ""),
        ));
    }
    one_page(&content, &format!("<</XObject <<{names}>>>>"), extra)
}

/// N форм, у каждой показ `(a) Tj` шрифтом Type 3 (общий шрифт в её `/Resources`),
/// страница `/F<i> Do` × N. Глиф `a` — `1000 0 d0` без рисований: рост `own` от показа
/// забирает только `take_own` показа, рисования глифа его не подбирают.
fn type3_in_forms(n: usize) -> Vec<u8> {
    let mut content = String::new();
    let mut names = String::new();
    let mut extra = Vec::with_capacity(n + 2);
    extra.push((
        10,
        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a 11 0 R>> \
          /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 \
          /LastChar 97 /Widths [1000]>>"
            .to_vec(),
    ));
    extra.push((11, stream("", b"1000 0 d0")));
    for i in 0..n {
        content.push_str(&format!("/F{i} Do\n"));
        names.push_str(&format!("/F{i} {} 0 R ", 100 + i));
        extra.push((
            100 + i as u32,
            form(b"BT /F 12 Tf (a) Tj ET", "<</Font <</F 10 0 R>>>>", ""),
        ));
    }
    one_page(&content, &format!("<</XObject <<{names}>>>>"), extra)
}

/// Замер одного документа (Т1): оценки и настоящая память по стадиям.
#[derive(Clone, Copy, Debug)]
struct Measured {
    probe: MemProbe,
    real_p: isize,
    real_d: isize,
    /// Наибольший из пиков `write` до вызова `taken_names` и после него (Т1).
    real_w: isize,
    /// Пик вызова `taken_names` (Т4): печатается, не утверждается.
    call_w: isize,
    /// Настоящая память, которую держит итог прохода (`CURRENT` в `between`).
    kept_p: isize,
}

/// Прогон `Interpreter` с `NoSink` по всем страницам свежего документа: пик и остаток
/// после отпущенного интерпретатора (кэш документа), от `CURRENT` перед прогоном.
fn nosink(bytes: &[u8]) -> (usize, usize) {
    let doc = open(bytes);
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    {
        let interpreter = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("интерпретатор")
            .value;
        for number in 1..=doc.page_count() {
            let page = doc.page(number).expect("страница").expect("есть");
            interpreter
                .run(&page, &mut ifpdf_content::NoSink)
                .expect("прогон");
        }
    }
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    let rest = CURRENT.load(Ordering::Relaxed).saturating_sub(base);
    drop(doc);
    (peak, rest)
}

fn measure(bytes: &[u8], rules: &[Rule]) -> Measured {
    let (nosink_peak, nosink_rest) = nosink(bytes);
    let doc = open(bytes);
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    // Пики отрезков между вызовами `between`: проход, `decide`, `write` до вызова
    // `taken_names`, сам вызов; последний отрезок — после цикла.
    let mut peaks = [0usize; 4];
    let mut calls = 0;
    let mut kept = 0;
    let mut between = || {
        if let Some(slot) = peaks.get_mut(calls) {
            *slot = PEAK.load(Ordering::Relaxed).saturating_sub(base);
        }
        if calls == 0 {
            kept = CURRENT.load(Ordering::Relaxed).saturating_sub(base);
        }
        calls += 1;
        PEAK.store(CURRENT.load(Ordering::Relaxed), Ordering::Relaxed);
    };
    let probe = memory_probe(&doc, rules, &Limits::default(), &mut between).expect("замер");
    let tail = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    assert_eq!(calls, 4, "between — четыре раза");
    drop(doc);
    let rest = nosink_rest as isize;
    Measured {
        probe,
        real_p: peaks[0] as isize - nosink_peak as isize,
        real_d: peaks[1] as isize - rest,
        real_w: peaks[2].max(tail) as isize - rest,
        call_w: peaks[3] as isize - rest,
        kept_p: kept as isize - rest,
    }
}

/// Семейство: имя, документ по N, правила.
type Family = (&'static str, fn(usize) -> Vec<u8>, Vec<Rule>);

const N1: usize = 15_360;
const N2: usize = 30_720;

/// Наклон на единицу N.
fn slope(a: isize, b: isize) -> f64 {
    (b - a) as f64 / (N2 - N1) as f64
}

/// Строка таблицы: семейство и наклоны по стадиям.
struct Slopes {
    family: &'static str,
    at: [Measured; 2],
    /// Наклоны оценки и настоящей памяти: P, D, W.
    est: [f64; 3],
    real: [f64; 3],
    call_w: f64,
    kept_p: f64,
    /// Приращения без утверждения: `decide_peak − pass_end`, `real_D − kept_P`.
    est_dp: f64,
    real_dp: f64,
}

fn slopes_of(family: &'static str, doc: fn(usize) -> Vec<u8>, rules: &[Rule]) -> Slopes {
    let a = measure(&doc(N1), rules);
    let b = measure(&doc(N2), rules);
    let by = |f: fn(&Measured) -> isize| slope(f(&a), f(&b));
    Slopes {
        family,
        at: [a, b],
        est: [
            by(|m| m.probe.pass_peak as isize),
            by(|m| m.probe.decide_peak as isize),
            by(|m| m.probe.write_peak as isize),
        ],
        real: [by(|m| m.real_p), by(|m| m.real_d), by(|m| m.real_w)],
        call_w: by(|m| m.call_w),
        kept_p: by(|m| m.kept_p),
        est_dp: by(|m| m.probe.decide_peak as isize - m.probe.pass_end as isize),
        real_dp: by(|m| m.real_d - m.kept_p),
    }
}

/// Стадии коридора: P, D и W утверждаются для всех семейств, кроме `PAIR_ONLY` (бриф П3,
/// шаг 1).
const STAGES: [&str; 3] = ["P", "D", "W"];

/// Семейства только для пары, без коридора (бриф П3, Т7).
const PAIR_ONLY: [&str; 1] = ["Б8б"];

/// Пары (бриф П3, Т7): документы различаются на единицу N одной структурой;
/// Δs_est_P ≥ Δs_real_P − 16 Б.
const PAIRS: [(&str, &str); 2] = [("Б7", "Б6"), ("Б8", "Б8б")];

/// Наклоны оценки и настоящей памяти по стадиям (`design.md` §2): таблица печатается
/// после всех замеров.
#[test]
fn slopes() {
    let _serial = serial();
    let families: [Family; 12] = [
        ("Б1", b1, gray()),
        ("Б2", b2, gray()),
        ("Б2о", b2, overprint()),
        ("Б3", b3, gray()),
        ("Б4", b4, gray()),
        ("Б5", b5, gray()),
        ("Б6", b6, cmyk_images()),
        ("Б6х", b6x, cmyk_images()),
        ("Б7", b7, cmyk_images()),
        ("Б8", b8, gray()),
        ("Б8б", b8b, gray()),
        ("Б9", b9, gray()),
    ];
    let rows: Vec<Slopes> = families
        .iter()
        .map(|(family, doc, rules)| slopes_of(family, *doc, rules))
        .collect();
    println!("| | N | est_P | real_P | est_D | real_D | est_W | real_W | call_W |");
    println!("|---|---|---|---|---|---|---|---|---|");
    for row in &rows {
        for (n, m) in [N1, N2].iter().zip(row.at.iter()) {
            println!(
                "| {} | {n} | {} | {} | {} | {} | {} | {} | {} |",
                row.family,
                m.probe.pass_peak,
                m.real_p,
                m.probe.decide_peak,
                m.real_d,
                m.probe.write_peak,
                m.real_w,
                m.call_w
            );
        }
    }
    println!();
    println!(
        "| | s_est_P | s_real_P | s_est_D | s_real_D | s_est_W | s_real_W | s_call_W | \
         s_kept_P | s(decide_peak − pass_end) | s(real_D − kept_P) |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for row in &rows {
        println!(
            "| {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
            row.family,
            row.est[0],
            row.real[0],
            row.est[1],
            row.real[1],
            row.est[2],
            row.real[2],
            row.call_w,
            row.kept_p,
            row.est_dp,
            row.real_dp
        );
    }
    // Пары (Т7): разность наклонов P.
    let row = |name: &str| {
        rows.iter()
            .find(|r| r.family == name)
            .expect("семейство пары")
    };
    let mut failures = Vec::new();
    println!();
    println!("| Пара | Δs_est_P | Δs_real_P | Δs_est_D | Δs_real_D | Δs_est_W | Δs_real_W |");
    println!("|---|---|---|---|---|---|---|");
    for (a, b) in PAIRS {
        let (a, b) = (row(a), row(b));
        let est: Vec<f64> = (0..3).map(|i| a.est[i] - b.est[i]).collect();
        let real: Vec<f64> = (0..3).map(|i| a.real[i] - b.real[i]).collect();
        println!(
            "| {}, {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
            a.family, b.family, est[0], real[0], est[1], real[1], est[2], real[2]
        );
        if est[0] < real[0] - 16.0 {
            failures.push(format!(
                "пара ({}, {}): Δs_est_P {:.1} ниже Δs_real_P {:.1} − 16",
                a.family, b.family, est[0], real[0]
            ));
        }
    }
    // Коридор (`design.md` §2): оценка не ниже настоящей, ложный отказ не раньше чем вдвое.
    for row in rows.iter().filter(|r| !PAIR_ONLY.contains(&r.family)) {
        for ((stage, est), real) in STAGES.iter().zip(row.est).zip(row.real) {
            if !(est >= real - 16.0 && est <= 2.0 * real + 64.0) {
                failures.push(format!(
                    "{}: s_est_{stage} {est:.1} вне коридора s_real_{stage} {real:.1}",
                    row.family
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn limited(memory: usize) -> Limits {
    Limits {
        edit_memory: memory,
        ..Limits::default()
    }
}

/// Код отказа плана или `None` — план есть.
fn refused(bytes: Vec<u8>, rules: Vec<Rule>, limits: Limits) -> Option<String> {
    support::within(60, move || {
        plan(&open(&bytes), &rules, &limits)
            .err()
            .map(|e| format!("{}: {}", e.code, e.text))
    })
}

/// Фантом (бриф П1, п. 2): метки кадра, покинутого после последнего рисования, выходят
/// из оценки вместе с кадром.
#[test]
fn tail_marks_released() {
    let _serial = serial();
    // (а) Форма `… f q Q` × 10⁵: настоящая память не растёт.
    let bytes = one_page(
        &"/Fm0 Do\n".repeat(100_000),
        "<</XObject <</Fm0 10 0 R>>>>",
        vec![(10, form(b"0 0 1 1 re f q Q", "", ""))],
    );
    assert_eq!(refused(bytes, gray(), limited(4 << 20)), None, "(а)");
    // (б) 8 страниц: метки страницы — настоящая память (4·10⁴ × 48 Б = 1,92 МБ), но
    // с концом страницы выходят из оценки.
    let content = format!("0 0 1 1 re f\n{}", "q Q\n".repeat(20_000));
    let page = Page::new(content.as_bytes(), "").extra(" /MediaBox [0 0 100 100]");
    let bytes = Doc::new(vec![page; 8]).bytes();
    assert_eq!(refused(bytes, gray(), limited(4 << 20)), None, "(б)");
}

/// `own_held` прохода на N = 1 000: не меньше N·48 и не больше (N + 2)·60 (60 Б —
/// начисление одной записи `Colors::own`: 48 + `size_of::<(ObjId, bool)>()`).
fn own_held(bytes: &[u8], rules: &[Rule]) -> usize {
    let doc = open(bytes);
    memory_probe(&doc, rules, &Limits::default(), &mut || {})
        .expect("замер")
        .own_held
}

/// Рост `Colors::own` забирается после `side_color` у рисования (а), после `image_use` (б)
/// и после `side_color` у показа Type 3 (в).
#[test]
fn own_taken() {
    let _serial = serial();
    const N: usize = 1_000;
    let check = |held: usize, what: &str| {
        assert!(
            (N * 48..=(N + 2) * 60).contains(&held),
            "{what}: own_held {held}"
        );
    };
    check(own_held(&b3(N), &gray()), "(а)");
    let mut change = Change::default();
    change.color = Some(NewColor::CmykFromGray);
    let images = vec![rule(&[Side::Image], change)];
    check(own_held(&images_in_forms(N), &images), "(б)");
    let mut change = Change::default();
    change.color = Some(NewColor::Gray(0.0));
    let text = vec![rule(&[Side::TextFill], change)];
    check(own_held(&type3_in_forms(N), &text), "(в)");
}

/// Счёт `decide` и `write` (бриф П2, шаг 6): предел между пиком прохода и пиком
/// `decide` даёт `pdf.limit` стадии «решение»; предел не ниже пиков `decide` и `write` —
/// план.
#[test]
fn dw_limit() {
    let _serial = serial();
    support::within(60, || {
        let bytes = b2(10_000);
        let probe =
            memory_probe(&open(&bytes), &gray(), &Limits::default(), &mut || {}).expect("замер");
        assert!(
            probe.decide_peak > probe.pass_peak,
            "decide_peak {} не выше pass_peak {}",
            probe.decide_peak,
            probe.pass_peak
        );
        let between = probe.pass_peak + (probe.decide_peak - probe.pass_peak) / 2;
        let Err(err) = plan(&open(&bytes), &gray(), &limited(between)) else {
            panic!("предел между пиками прохода и decide — отказ");
        };
        assert_eq!(err.code, "pdf.limit", "{}", err.text);
        for part in ["plan memory estimate", "exhausted: ", "(decision)"] {
            assert!(err.text.contains(part), "нет «{part}»: {}", err.text);
        }
        let enough = probe.decide_peak.max(probe.write_peak);
        plan(&open(&bytes), &gray(), &limited(enough)).expect("предел не ниже пиков — план");
    });
}

/// Снятие итога прохода в конце `decide` (бриф П2, п. 3): `released` — итог прохода без
/// начисленного через канон определений; определение пространства изображения входит в
/// `defs_held`.
#[test]
fn released() {
    let _serial = serial();
    const N: usize = 1_000;
    let content = "/CS0 cs 0.5 scn 0 0 1 1 re f\n".repeat(N);
    let probe_of = |bytes: &[u8]| {
        memory_probe(&open(bytes), &gray(), &Limits::default(), &mut || {}).expect("замер")
    };
    // Б5: рост канона — только `reserve`.
    let b5 = probe_of(&b5(N));
    assert!(b5.defs_held > 0, "Б5: defs_held 0");
    assert!(
        b5.defs_held <= b5.pass_end,
        "Б5: defs_held {} больше pass_end {}",
        b5.defs_held,
        b5.pass_end
    );
    assert_eq!(b5.released, b5.pass_end - b5.defs_held, "Б5: released");
    // Б5 и `/Im0 Do`: изображение 1×1, `/ColorSpace` — Separation с другим именем, тем же
    // запасным и той же функцией: канон не растёт, новое определение — цена `intern`. Его
    // заводит `space_defs` поиска `XObject` (`reserve`); `def_of` пути `image_def` встречает
    // его готовым, прямого роста нет (`measurements.md` §8, откат rb5b).
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {} \
             /BitsPerComponent 8",
            sep("Other")
        ),
        &[0x80],
    );
    let with_image = probe_of(&one_page(
        &format!("{content}/Im0 Do\n"),
        &format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</Im0 10 0 R>>>>",
            sep("Spot")
        ),
        vec![(10, image)],
    ));
    assert_eq!(
        with_image.released,
        with_image.pass_end - with_image.defs_held,
        "с изображением: released"
    );
    assert!(
        with_image.defs_held >= b5.defs_held + 3 * 48,
        "с изображением: defs_held {} против Б5 {}",
        with_image.defs_held,
        b5.defs_held
    );
}
