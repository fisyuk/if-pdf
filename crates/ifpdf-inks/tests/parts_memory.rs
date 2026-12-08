//! Memory count of the parts plan (brief S1-76, P1–P3): slopes of the estimate and of the real
//! memory by stages (`design.md` §2, T1), the phantom of marks, the growth of `Colors::own` in the
//! count, the count of `decide` and `write`.
//!
//! The counting allocator — after the model of `ifpdf-content/tests/bombs.rs`; the tests of this
//! binary go one at a time (`serial`): the counter is shared per process.
//!
//! Catches: an estimate of the parts plan that grows slower than the real memory (a structure
//! not charged), a phantom of released marks, a count of `decide`/`write` off the real one; axes:
//! the document family (the `families` of `slopes`) — the structure of pass P that grows with N;
//! the stage (P, D, W) — the meter of that stage.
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

/// An allocator that counts what is allocated now and the largest.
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

// SAFETY: all calls are passed to `System` unchanged; the counters only count.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the contract of `GlobalAlloc::alloc` is passed to `System` as is.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the block was allocated by this same allocator with the same `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: as for `dealloc` and `alloc`.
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

/// Tests of this binary — one at a time: the allocator counter is shared.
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

/// `PathFill` → overprint only (colour accounting is off).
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

/// B1: a page `i/N g /Fm0 Do` × N, `Fm0` = `0 0 1 1 re f`.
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

/// B2 and B2o: a page `0.5 g 0 0 1 1 re f` × N.
fn b2(n: usize) -> Vec<u8> {
    one_page(&"0.5 g 0 0 1 1 re f\n".repeat(n), "", Vec::new())
}

/// B3: N forms `0.5 g 0 0 1 1 re f`, a page `/F<i> Do` × N.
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

/// B4: `Fm0` = `0 0 1 1 re f q Q`, a page `/Fm0 Do` × N.
fn b4(n: usize) -> Vec<u8> {
    one_page(
        &"/Fm0 Do\n".repeat(n),
        "<</XObject <</Fm0 10 0 R>>>>",
        vec![(10, form(b"0 0 1 1 re f q Q", "", ""))],
    )
}

/// B5: a page `/CS0 cs 0.5 scn 0 0 1 1 re f` × N, `CS0` — Separation.
fn b5(n: usize) -> Vec<u8> {
    one_page(
        &"/CS0 cs 0.5 scn 0 0 1 1 re f\n".repeat(n),
        &format!("<</ColorSpace <</CS0 {}>>>>", sep("Spot")),
        Vec::new(),
    )
}

/// A 1×1 `DeviceGray` 8 bit image.
fn gray_image() -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0x80],
    )
}

/// Images `k` from `keys`: object `100 + k`, resource `/I<k>`; painting `/I<k> Do` in the order of
/// `keys` and the `/XObject` dictionary.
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

/// B6: a page `/I<i> Do` × N, N 1×1 `DeviceGray` 8 bit images.
fn b6(n: usize) -> Vec<u8> {
    let (content, resources, extra) = images(&(0..n).collect::<Vec<_>>());
    one_page(&content, &resources, extra)
}

/// The worst key order (brief P3, T5): 0, 2, …, 20, then 11; then in a cycle at L = 20, 30, 40, …:
/// L+2, L+4, L+6, L+8, L+10, L+1. The first `n` members.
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

/// B6kh: B6 in the worst order (T5) — object numbers, names and painting order.
fn b6x(n: usize) -> Vec<u8> {
    let (content, resources, extra) = images(&worst_order(n));
    one_page(&content, &resources, extra)
}

/// B7: a form `F0` paints `/I0 Do … /I<N−1> Do` (the images of B6), the page — `/F0 Do`.
fn b7(n: usize) -> Vec<u8> {
    let (content, resources, mut extra) = images(&(0..n).collect::<Vec<_>>());
    extra.push((10, form(content.as_bytes(), &resources, "")));
    one_page("/F0 Do\n", "<</XObject <</F0 10 0 R>>>>", extra)
}

/// A Type 3 font with the glyph `a` (`glyph`) and `/GS0` = `<</OP true>>` in the font `/Resources`;
/// a page `BT /F 12 Tf (a) Tj ET` × N.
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

/// B8: the `d0` glyph sets the overprint `gs` before the first part — the place of the show is
/// created by `glyph_sets`.
fn b8(n: usize) -> Vec<u8> {
    type3_page(n, b"1000 0 d0 /GS0 gs 0 0 1 1 re f")
}

/// B8b: B8 without `/GS0 gs` — the place of the show is created by the first part of the glyph.
fn b8b(n: usize) -> Vec<u8> {
    type3_page(n, b"1000 0 d0 0 0 1 1 re f")
}

/// B9: one part and 4·N unused `/ExtGState` names `/G<i>a` … `/G<i>d` on one `<<>>` object (the
/// block of the entry names, brief P3, T6).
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

/// `Image` → `CmykFromGray` (as `bomb_many_images`).
fn cmyk_images() -> Vec<Rule> {
    let mut change = Change::default();
    change.color = Some(NewColor::CmykFromGray);
    vec![rule(&[Side::Image], change)]
}

/// N forms, each with `/Im0 Do` (a shared 1×1 `DeviceGray` image in its `/Resources`), a page
/// `/F<i> Do` × N.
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

/// N forms, each with a show `(a) Tj` by a Type 3 font (a shared font in its `/Resources`), a page
/// `/F<i> Do` × N. The glyph `a` — `1000 0 d0` without paintings: the growth of `own` from the show
/// is taken only by the show's `take_own`, the glyph paintings do not pick it up.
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

/// Measurement of one document (T1): estimates and real memory by stages.
#[derive(Clone, Copy, Debug)]
struct Measured {
    probe: MemProbe,
    real_p: isize,
    real_d: isize,
    /// The largest of the `write` peaks before the call of `taken_names` and after it (T1).
    real_w: isize,
    /// The peak of the call `taken_names` (T4): printed, not asserted.
    call_w: isize,
    /// The real memory held by the total of the pass (`CURRENT` in `between`).
    kept_p: isize,
}

/// A run of `Interpreter` with `NoSink` over all pages of a fresh document: the peak and the
/// remainder after the released interpreter (the document cache), from `CURRENT` before the run.
fn nosink(bytes: &[u8]) -> (usize, usize) {
    let doc = open(bytes);
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    {
        let interpreter = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("interpreter")
            .value;
        for number in 1..=doc.page_count() {
            let page = doc.page(number).expect("page").expect("present");
            interpreter
                .run(&page, &mut ifpdf_content::NoSink)
                .expect("run");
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
    // Peaks of the segments between the `between` calls: the pass, `decide`, `write` up to the call
    // of `taken_names`, the call itself; the last segment — after the loop.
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
    let probe = memory_probe(&doc, rules, &Limits::default(), &mut between).expect("measurement");
    let tail = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    assert_eq!(calls, 4, "between — four times");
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

/// Family: name, document by N, rules.
type Family = (&'static str, fn(usize) -> Vec<u8>, Vec<Rule>);

/// The two sizes of every family (S1-81-P7, audit B3): 15·2ᵏ with `N2 = 2·N1`, so the `Vec`
/// capacities of both sizes keep the same ratio; 1,920/3,840 (before: 15,360/30,720, 15 times the
/// time). The pair corridor (16 B) is absolute: a smaller N weighs fixed noise more per unit.
const N1: usize = 1_920;
const N2: usize = 3_840;

/// Slope per unit of N.
fn slope(a: isize, b: isize) -> f64 {
    (b - a) as f64 / (N2 - N1) as f64
}

/// A table row: the family and the slopes by stages.
struct Slopes {
    family: &'static str,
    at: [Measured; 2],
    /// Slopes of the estimate and of the real memory: P, D, W.
    est: [f64; 3],
    real: [f64; 3],
    call_w: f64,
    kept_p: f64,
    /// Increments without assertion: `decide_peak − pass_end`, `real_D − kept_P`.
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

/// Stages of the corridor: P, D and W are asserted for all families except `PAIR_ONLY` (brief P3,
/// step 1).
const STAGES: [&str; 3] = ["P", "D", "W"];

/// Families for the pair only, without a corridor (brief P3, T7).
const PAIR_ONLY: [&str; 1] = ["Б8б"];

/// Pairs (brief P3, T7): the documents differ by a unit of N in one structure; Δs_est_P ≥ Δs_real_P
/// − 16 B.
const PAIRS: [(&str, &str); 2] = [("Б7", "Б6"), ("Б8", "Б8б")];

/// Slopes of the estimate and of the real memory by stages (`design.md` §2): the table is printed
/// after all measurements.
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
    // Pairs (T7): the difference of the P slopes.
    let row = |name: &str| {
        rows.iter()
            .find(|r| r.family == name)
            .expect("family of the pair")
    };
    let mut failures = Vec::new();
    println!();
    println!("| Pair | Δs_est_P | Δs_real_P | Δs_est_D | Δs_real_D | Δs_est_W | Δs_real_W |");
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
                "pair ({}, {}): Δs_est_P {:.1} below Δs_real_P {:.1} − 16",
                a.family, b.family, est[0], real[0]
            ));
        }
    }
    // The corridor (`design.md` §2): the estimate is not below the real one, a false refusal not
    // earlier than twice.
    for row in rows.iter().filter(|r| !PAIR_ONLY.contains(&r.family)) {
        for ((stage, est), real) in STAGES.iter().zip(row.est).zip(row.real) {
            if !(est >= real - 16.0 && est <= 2.0 * real + 64.0) {
                failures.push(format!(
                    "{}: s_est_{stage} {est:.1} outside the corridor s_real_{stage} {real:.1}",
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

/// The refusal code of the plan or `None` — there is a plan.
fn refused(bytes: Vec<u8>, rules: Vec<Rule>, limits: Limits) -> Option<String> {
    support::within(60, move || {
        plan(&open(&bytes), &rules, &limits)
            .err()
            .map(|e| format!("{}: {}", e.code, e.text))
    })
}

/// Phantom (brief P1, item 2): the marks of a frame left after the last painting go out of the
/// estimate together with the frame.
#[test]
fn tail_marks_released() {
    let _serial = serial();
    // (a) A form `… f q Q` × 10⁵: the real memory does not grow.
    let bytes = one_page(
        &"/Fm0 Do\n".repeat(100_000),
        "<</XObject <</Fm0 10 0 R>>>>",
        vec![(10, form(b"0 0 1 1 re f q Q", "", ""))],
    );
    assert_eq!(refused(bytes, gray(), limited(4 << 20)), None, "(a)");
    // (b) 8 pages: the page marks are real memory (4·10⁴ × 48 B = 1.92 MB), but with the end of the
    // page they go out of the estimate.
    let content = format!("0 0 1 1 re f\n{}", "q Q\n".repeat(20_000));
    let page = Page::new(content.as_bytes(), "").extra(" /MediaBox [0 0 100 100]");
    let bytes = Doc::new(vec![page; 8]).bytes();
    assert_eq!(refused(bytes, gray(), limited(4 << 20)), None, "(b)");
}

/// `own_held` of the pass at N = 1,000: not less than N·48 and not more than (N + 2)·60 (60 B — the
/// charge of one `Colors::own` record: 48 + `size_of::<(ObjId, bool)>()`).
fn own_held(bytes: &[u8], rules: &[Rule]) -> usize {
    let doc = open(bytes);
    memory_probe(&doc, rules, &Limits::default(), &mut || {})
        .expect("measurement")
        .own_held
}

/// The growth of `Colors::own` is taken after `side_color` at a painting (a), after `image_use` (b)
/// and after `side_color` at a Type 3 show (v).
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

/// The count of `decide` and `write` (brief P2, step 6): a limit between the peak of the pass and
/// the peak of `decide` gives `pdf.limit` of the stage 'decision'; a limit not below the peaks of
/// `decide` and `write` — a plan.
#[test]
fn dw_limit() {
    let _serial = serial();
    support::within(60, || {
        let bytes = b2(10_000);
        let probe = memory_probe(&open(&bytes), &gray(), &Limits::default(), &mut || {})
            .expect("measurement");
        assert!(
            probe.decide_peak > probe.pass_peak,
            "decide_peak {} not above pass_peak {}",
            probe.decide_peak,
            probe.pass_peak
        );
        let between = probe.pass_peak + (probe.decide_peak - probe.pass_peak) / 2;
        let Err(err) = plan(&open(&bytes), &gray(), &limited(between)) else {
            panic!("a limit between the pass and decide peaks — a refusal");
        };
        assert_eq!(err.code, "pdf.limit", "{}", err.text);
        for part in ["plan memory estimate", "exhausted: ", "(decision)"] {
            assert!(err.text.contains(part), "no '{part}': {}", err.text);
        }
        let enough = probe.decide_peak.max(probe.write_peak);
        plan(&open(&bytes), &gray(), &limited(enough))
            .expect("a limit not below the peaks — a plan");
    });
}

/// Release of the total of the pass at the end of `decide` (brief P2, item 3): `released` — the
/// total of the pass without what was charged through the canon of definitions; the definition of
/// an image space goes into `defs_held`.
#[test]
fn released() {
    let _serial = serial();
    const N: usize = 1_000;
    let content = "/CS0 cs 0.5 scn 0 0 1 1 re f\n".repeat(N);
    let probe_of = |bytes: &[u8]| {
        memory_probe(&open(bytes), &gray(), &Limits::default(), &mut || {}).expect("measurement")
    };
    // B5: the growth of the canon — `reserve` only.
    let b5 = probe_of(&b5(N));
    assert!(b5.defs_held > 0, "B5: defs_held 0");
    assert!(
        b5.defs_held <= b5.pass_end,
        "B5: defs_held {} above pass_end {}",
        b5.defs_held,
        b5.pass_end
    );
    assert_eq!(b5.released, b5.pass_end - b5.defs_held, "B5: released");
    // B5 and `/Im0 Do`: a 1×1 image, `/ColorSpace` — a Separation with another name, the same
    // alternate and the same function: the canon does not grow, the new definition is the price of
    // `intern`. It is created by `space_defs` of the `XObject` lookup (`reserve`); `def_of` of the
    // path `image_def` meets it ready, there is no direct growth (`measurements.md` §8, rollback
    // rb5b).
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
        "with an image: released"
    );
    assert!(
        with_image.defs_held >= b5.defs_held + 3 * 48,
        "with an image: defs_held {} against B5 {}",
        with_image.defs_held,
        b5.defs_held
    );
}
