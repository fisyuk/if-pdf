//! Ревью диффа посадки 1 S1-43: работа и память правки — детерминированно, счётным
//! распределителем этого бинарника. Выделено за вызов (сумма, байты) и пик живого
//! выделенного растут с работой копий: квадрат копий виден числом, а не временем. Тесты
//! идут по одному (`serial`): счётчик общий на процесс.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use common::Doc;
use ifpdf_inks::plan;
use support::*;

/// Распределитель, который считает выделенное за всё время, сейчас и наибольшее.
struct Counting;

static TOTAL: AtomicUsize = AtomicUsize::new(0);
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(bytes: usize) {
    TOTAL.fetch_add(bytes, Ordering::Relaxed);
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

/// Выделено за вызов `f`: сумма байтов и пик живого сверх начала.
fn measured<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let total = TOTAL.load(Ordering::Relaxed);
    let value = f();
    let spent = TOTAL.load(Ordering::Relaxed) - total;
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    (value, spent, peak)
}

/// Ж4: 4 массива DeviceN по 25 000 разных имён (10⁵ имён); пик выделенного за план по
/// тикету `ticket` на имя.
fn plan_peak_per_name(ticket: &ifpdf_inks::Ticket) -> usize {
    let (arrays, names) = (4u32, 25_000u32);
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
    );
    for a in 0..arrays {
        let list: String = (0..names).map(|k| format!("/N{a}x{k} ")).collect();
        doc = doc.obj(
            10 + a,
            format!("[/DeviceN [{list}] /DeviceGray 100 0 R]").as_bytes(),
        );
    }
    let doc = open(&doc.bytes());
    let total = (arrays * names) as usize;
    let (planned, _, peak) = measured(|| plan(&doc, ticket));
    planned.expect("план");
    eprintln!(
        "Ж4: {total} имён, пик плана {peak} Б, {} Б на имя",
        peak / total
    );
    peak / total
}

/// Ж4: пустой тикет — план не строит индексов мест и текущих имён: пик — не больше
/// 230 Б на имя (замер 191 Б; с индексами — 264 Б).
#[test]
fn empty_ticket_plan_memory_per_name() {
    let _serial = serial();
    let per_name = plan_peak_per_name(&ifpdf_inks::Ticket::default());
    assert!(per_name <= 230, "{per_name} Б на имя");
}
