//! Память правила «центр» (ревью диффа S1-18 шага 4, Н9): пик выделений заливки не
//! больше её оценки `Work::memory` и итога с запасом роста ×2 — строки, группы трапеций
//! и ключи групп входят в оценку до выделения. Итог в проверке предела оценён 8 байтами
//! на точку, а точек не меньше двух на отрезок: не меньше двух итогов. Счётный распределитель — только в этом бинарнике;
//! `realloc` считается как `alloc(new)`, затем `dealloc(old)`.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_raster::{Area, Coverage, Fill, Frame, Limits, Path, PixelRect, Rule, fill};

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

/// `stripes` полос шириной 1 пиксель через `rows` строк: на каждой строке столько же
/// отрезков. С `curves` — у каждой полосы вырожденная кривая (вариант построчный при
/// flatness 0,5), без — только отрезки (трапеции).
fn stripes(stripes: u32, rows: u32, curves: bool) -> Path {
    let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let h = f64::from(rows);
    for k in 0..stripes {
        let x = f64::from(k) * 2.0 + 0.25;
        path.move_to(x, 0.0);
        path.line_to(x + 1.0, 0.0);
        path.line_to(x + 1.0, h);
        if curves {
            path.curve_to(x + 1.0, h, x, h, x, h);
        } else {
            path.line_to(x, h);
        }
        path.close();
    }
    path
}

#[test]
fn center_peak_within_estimate() {
    let (n, h) = (2_000u32, 1_000u32);
    let frame = Frame::new(2 * n + 8, h + 8).unwrap();
    let clip = Area::Rect(PixelRect {
        x0: 0,
        y0: 0,
        x1: (2 * n + 8) as i32,
        y1: (h + 8) as i32,
    });
    let limits = Limits::default();
    for (curves, flatness) in [(false, 1.0), (true, 0.5)] {
        let path = stripes(n, h, curves);
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::Center,
            variant: ifpdf_raster::Variant::Opaque,
            flatness,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        let base = CURRENT.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        let (runs, work) = fill(&path, &f).unwrap();
        let peak = (PEAK.load(Ordering::Relaxed) - base) as u64;
        let bound = work.memory + 2 * runs.memory();
        eprintln!(
            "кривые {curves}: пик {peak}, оценка {}, итог {}, отрезков {}",
            work.memory,
            runs.memory(),
            runs.spans()
        );
        assert_eq!(runs.spans(), (n * h) as usize, "кривые {curves}");
        assert!(peak <= bound, "кривые {curves}: пик {peak} > {bound}");
    }
}
