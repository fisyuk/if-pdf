//! T4 (brief S1-181 P4, D2): the live peak of a budget render. A counting global allocator, as in
//! `bombs.rs` (`realloc` counted as `alloc(new)`, then `dealloc(old)`); the tests run one at a time,
//! the peak counter is shared.
//!
//! A page of 1500 × 1500 px with 4 plates and a record of a few hundred commands, far below the
//! raster: with `pass_bytes` about an eighth of the one-pass buffers the budget render's live peak
//! is at most half the memory plan's (`pass_bytes` 0, one pass). The pixels are the same either
//! way (T3, `bands.rs`); this catches planes, bands or the compositor page buffer allocated for
//! the whole page in the budget mode, and the record cloned per pass. The served memory plan
//! (B = `u64::MAX`, `limits.memory` for four passes of today's plan) holds at most today's peak
//! at that memory, with 5 % and 1 MiB of margin.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::Options;

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(size: usize) {
    let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: each call is passed to the system allocator as is; the counters are atomic.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was allocated by this same allocator with this `layout`.
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` and `layout` are from this allocator; the new size is not 0.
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

/// One at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

/// The page side in pixels at 72 ppi.
const SIDE: u64 = 1500;

/// A few hundred commands over the page: rectangles in four inks and a stroked diagonal.
fn content() -> String {
    let mut content = String::from("0 0 1 0 k 0 0 1500 1500 re f ");
    for i in 0..300u64 {
        let ink = ["1 0 0 0", "0 1 0 0", "0 0 0 1", "0.2 0.5 0 0.1"][(i % 4) as usize];
        content.push_str(&format!(
            "{ink} k {} {} 40 30 re f ",
            (i * 37) % 1450,
            (i * 53) % 1460
        ));
    }
    content.push_str("1 0 0 0 K 6 w 10 10 m 1490 1490 l S");
    content
}

/// The live peak of a streaming render into a sink that drops its rows, above the live bytes
/// before it, and the sink calls.
fn peak(doc: &ifpdf_model::Document, options: &Options) -> (usize, u32) {
    let page = doc.page(1).expect("page 1").expect("page");
    let mut calls = 0u32;
    let mut drop_rows = |_: u32, _: ifpdf_render::Plates| {
        calls += 1;
        Ok(())
    };
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let result = ifpdf_render::render_rows(doc, &page, options, &mut drop_rows);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    result.expect("rows");
    (peak, calls)
}

/// The budget render's live peak against the memory plan's; `row` — the bytes of a pass row by
/// the plan (the plates twice and the compositor page buffer).
fn half_of_plan(doc: &ifpdf_model::Document, row: u64) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut options = Options::new(72);
    options.threads = 2;
    let (plan, one) = peak(doc, &options);
    options.pass_bytes = SIDE * row / 8;
    let (budget, passes) = peak(doc, &options);
    assert!(one == 1 && passes >= 8, "passes {one}, {passes}");
    assert!(
        budget * 2 <= plan,
        "the budget render's peak {budget} > half the memory plan's {plan}"
    );
}

/// Fills and a stroke without transparency: a row is the 4 plates twice.
#[test]
fn budget_peak_fills() {
    let pdf = Pdf::new("0 0 1500 1500", &content());
    half_of_plan(&open(&pdf.bytes()), SIDE * 4 * 2);
}

/// The same under a transparency group at `/ca 0.5` over half the page: a row adds the
/// compositor page buffer (4 process channels and an alpha, a byte each).
#[test]
fn budget_peak_group() {
    let mut pdf = Pdf::new("0 0 1500 1500", "0 0 1 0 k 0 0 1500 1500 re f /G gs /Fm Do");
    pdf.resources = "/ExtGState << /G << /ca 0.5 >> >> /XObject << /Fm 5 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1500 750] /Group << /S /Transparency >>",
        content().as_bytes(),
    ));
    half_of_plan(&open(&pdf.bytes()), SIDE * (4 * 2 + 5));
}

/// Phase A's memory need by the plan: the sum of the caches' and codecs' ceilings.
fn a_memory(o: &Options) -> u64 {
    [
        o.limits.clip_cache,
        o.fonts.cache as u64,
        o.fonts.memory as u64,
        o.limits.image_cache,
        o.color.cache as u64,
        o.limits.image_bytes,
        o.limits.codec_memory,
    ]
    .iter()
    .fold(0u64, |a, b| a.saturating_add(*b))
}

/// The served memory plan: fills and a stroke with `limits.memory` for four passes of 375 rows
/// by today's plan; with B = `u64::MAX` the live peak stays within today's at that memory.
#[test]
fn memory_plan_peak() {
    let doc = open(&Pdf::new("0 0 1500 1500", &content()).bytes());
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut options = Options::new(72);
    options.threads = 2;
    options.limits.memory = a_memory(&options) + 375 * SIDE * 4 * 2;
    let (plan, passes) = peak(&doc, &options);
    options.pass_bytes = u64::MAX;
    let (served, calls) = peak(&doc, &options);
    assert!(passes == 4 && calls > passes, "passes {passes}, {calls}");
    assert!(
        served as u64 <= plan as u64 * 105 / 100 + (1 << 20),
        "the served memory plan's peak {served} > today's {plan}"
    );
}
