//! Measurement Z5 (brief S1-21): the time of one page preview at a given k; measurement M1 (brief
//! S1-181 P1, step 3): where the live bytes of the print-proof preview go.
//!
//! `cargo run --release -p ifpdf-preview --example preview_cost -- <pdf> <page> <dpi> <k>` — k: 4,
//! 2 (the memory limit a little below the estimate of k = 4) or 1 (no antialiasing). Prints `k`,
//! the size and the time of the preview, ms; the peak memory of the process is taken by
//! `/usr/bin/time -l` from outside (`docs/tasks/S1-21/method/z5.py`).
//!
//! `… --example preview_cost -- mem <pdf> <page> <dpi> <k> <rgb|rgba|gray> <a|b|c|d|e> [threads]` —
//! one mode of M1 with the command line's resources (`Resources::for_machine`; `threads`, when
//! given, replaces their render threads): (a) `render_rows` into a sink
//! that drops its rows, twice; (b) the same sink keeping what `compose` returns for its rows (the
//! preview's composite when the render takes one pass); (c) `preview_max_k`; (d) (c), then the
//! image phase as the command line's `pixels` (the `Preview` dropped after it), then `Image::png`;
//! (e) `proof_image_max_k`, then `Image::png`.
//!
//! Modes (f) and (h) of brief S1-181 P2, step 4, the rows path: (f) `proof_rows_max_k` into
//! `PngRows`, nothing else; (h) the check, not to be timed: (f)'s PNG against
//! `proof_image_max_k` at `pass_bytes` 0, printing `equal=true` when the PNG decodes to that
//! image's pixels.
//!
//! Brief S1-181 P4, step 2: after the mode, `pass_bytes=N` sets `render.pass_bytes` (modes f, g
//! and h; 0 when absent) and `memory=N` the render's `limits.memory` (mode g, in place of the
//! reserve's); a bare number is `threads`. (f) at `pass_bytes`; (h) (f) at `pass_bytes` against
//! `proof_image_max_k` at 0; (g) (a)'s `render_rows` once, into a sink that drops its rows,
//! printing the sink's calls, a 64-bit FNV-1a hash of the rows in order (row by row, so it does
//! not depend on the calls), the second and third values of `render_rows_measured` (`Debug`)
//! and the live peak.
//! Mode (r) of brief S1-181 P3, step 1: (a)'s render through a `KeptDocument` of the opened
//! document with limit `u64::MAX`, twice (the first call captures the page record, the second is
//! served); per call its wall, the store's `held`, `pages` and `page_hits` after it, a 64-bit
//! FNV-1a hash of its rows in order and its `spent` (`Debug`).
//! (a) and (b) give the render `limits.memory` less `own_memory`, as the preview does, so all modes
//! take the same passes. A counting global allocator gives the live bytes and their peak; every
//! figure is in bytes above the live bytes before the call (`base`): per phase its live bytes at
//! the end and its peak, the peak reset to the live bytes at the phase's start. The peak RSS of the
//! same run is taken by `/usr/bin/time -l` from outside.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ifpdf_model::{Bytes, Document, Limits, Page};
use ifpdf_preview::{
    Image, PngRows, PreviewOptions, Samples, compose, gray_from_composite, own_memory, preview,
    preview_max_k, proof_image_max_k, proof_rows_max_k,
};
use ifpdf_render::{
    Bits, KeptDocument, Options, Plates, geometry, render_rows, render_rows_measured,
};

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

/// The phase readings above `base`: the live bytes at the end and the peak since `start`.
struct Meter {
    base: usize,
    line: Vec<String>,
}

impl Meter {
    fn new() -> Meter {
        let base = CURRENT.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        Meter {
            base,
            line: vec![format!("base={base}")],
        }
    }

    /// The peak reset to the live bytes: a phase starts.
    fn start(&self) -> usize {
        let now = CURRENT.load(Ordering::Relaxed);
        PEAK.store(now, Ordering::Relaxed);
        now.saturating_sub(self.base)
    }

    /// A phase `name` ends: its start, live bytes and peak above `base`.
    fn end(&mut self, name: &str, start: usize) {
        let live = CURRENT.load(Ordering::Relaxed).saturating_sub(self.base);
        let peak = PEAK.load(Ordering::Relaxed).saturating_sub(self.base);
        self.line.push(format!(
            "{name}_start={start} {name}_live={live} {name}_peak={peak}"
        ));
    }

    fn note(&mut self, text: String) {
        self.line.push(text);
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("mem") {
        return memory(args.get(1..).unwrap_or_default());
    }
    let [path, page, dpi, k] = args.as_slice() else {
        eprintln!(
            "required: <pdf> <page> <dpi> <k>, or mem <pdf> <page> <dpi> <k> <samples> <mode>"
        );
        return ExitCode::from(2);
    };
    let (Ok(number), Ok(dpi), Ok(k)) =
        (page.parse::<usize>(), dpi.parse::<u32>(), k.parse::<u32>())
    else {
        eprintln!("page, dpi and k are numbers");
        return ExitCode::from(2);
    };
    let Some(doc) = open(path) else {
        return ExitCode::from(1);
    };
    let Some(Ok(page)) = doc.page(number) else {
        eprintln!("there is no such page");
        return ExitCode::from(1);
    };
    let mut render = Options::new(dpi);
    let base = geometry(&page, &render).map(|g| g.value);
    let four = {
        let mut o = render.clone();
        o.dpi = 4 * dpi;
        geometry(&page, &o).map(|g| g.value)
    };
    if k == 2
        && let (Ok(base), Ok(four)) = (&base, &four)
    {
        // A little below the estimate of k = 4: four planes at 4 × dpi and the preview memory.
        render.limits.memory = 4 * u64::from(four.width) * u64::from(four.height)
            + own_memory(base.width, base.height, false)
            - 1;
    }
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent: false,
    };
    let started = Instant::now();
    match preview(&doc, &page, &o) {
        Ok(p) => {
            println!(
                "k={} size={}x{} ms={}",
                p.k,
                p.width,
                p.height,
                started.elapsed().as_millis()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("error={} ms={}", e.code(), started.elapsed().as_millis());
            ExitCode::from(1)
        }
    }
}

fn open(path: &str) -> Option<Document> {
    let Ok(data) = std::fs::read(path) else {
        eprintln!("{path}: not readable");
        return None;
    };
    match Document::open(Bytes::from(data), &Limits::default()) {
        Ok(doc) => Some(doc),
        Err(_) => {
            eprintln!("the file did not open");
            None
        }
    }
}

/// M1: one mode on one page; prints one line of `key=value`.
fn memory(args: &[String]) -> ExitCode {
    let (path, page, dpi, k, samples, mode, rest) = match args {
        [path, page, dpi, k, samples, mode, rest @ ..] => (path, page, dpi, k, samples, mode, rest),
        _ => {
            eprintln!(
                "required: mem <pdf> <page> <dpi> <k> <rgb|rgba|gray> <a|b|c|d|e|f|g|h|r> \
                 [threads] [pass_bytes=N] [memory=N]"
            );
            return ExitCode::from(2);
        }
    };
    let (mut threads, mut pass_bytes, mut memory_limit) = (None, 0u64, None);
    for arg in rest {
        let parsed = match arg.split_once('=') {
            Some(("pass_bytes", n)) => n.parse().map(|n| pass_bytes = n),
            Some(("memory", n)) => n.parse().map(|n| memory_limit = Some(n)),
            _ => {
                threads = Some(arg);
                Ok(())
            }
        };
        if parsed.is_err() {
            eprintln!("pass_bytes and memory are numbers");
            return ExitCode::from(2);
        }
    }
    let threads = match threads.map(|t| t.parse::<usize>()) {
        None => None,
        Some(Ok(t)) if t > 0 => Some(t),
        Some(_) => {
            eprintln!("threads is a positive number");
            return ExitCode::from(2);
        }
    };
    let (Ok(number), Ok(dpi), Ok(k)) = (page.parse::<usize>(), dpi.parse::<u32>(), k.parse::<u8>())
    else {
        eprintln!("page, dpi and k are numbers");
        return ExitCode::from(2);
    };
    let samples = match samples.as_str() {
        "rgb" => Samples::Rgb,
        "rgba" => Samples::Rgba,
        "gray" => Samples::Gray,
        _ => {
            eprintln!("samples: rgb, rgba or gray");
            return ExitCode::from(2);
        }
    };
    let Some(doc) = open(path) else {
        return ExitCode::from(1);
    };
    let Some(Ok(page)) = doc.page(number) else {
        eprintln!("there is no such page");
        return ExitCode::from(1);
    };
    // The command line's resources (`crates/ifpdf/src/gs/raster.rs` `resources`).
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let (resources, _) = ifpdf_host::Resources::for_machine(cores, ifpdf_host::physical_memory());
    let mut render = Options::new(dpi);
    render.bpc = true;
    render.limits.memory = resources.memory;
    render.threads = threads.unwrap_or(resources.threads);
    render.pass_bytes = pass_bytes;
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent: samples == Samples::Rgba,
    };
    let started = Instant::now();
    let line = match mode.as_str() {
        "a" | "b" => rows(&doc, &page, &o, k, mode == "b"),
        "c" | "d" => proof(&doc, &page, &o, k, samples, mode == "d"),
        "e" => image(&doc, &page, &o, k, samples),
        "f" => rows_png(&doc, &page, &o, k, samples).map(|(line, _)| line),
        "g" => measured(&doc, &page, &o, k, memory_limit),
        "h" => check(&doc, &page, &o, k, samples),
        "r" => served(path, number, &o, k),
        _ => {
            eprintln!("mode: a, b, c, d, e, f, g, h or r");
            return ExitCode::from(2);
        }
    };
    match line {
        Ok(line) => {
            println!(
                "{line} threads={} ms={}",
                o.render.threads,
                started.elapsed().as_millis()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("error={e}");
            ExitCode::from(1)
        }
    }
}

/// Modes (a) and (b): the render as `preview_max_k` draws it at `k` (the options of its loop over
/// k), into a sink that drops its rows or keeps their composite; (a) runs twice.
fn rows(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    k: u8,
    keep: bool,
) -> Result<String, String> {
    let size = geometry(page, &o.render).map_err(|e| e.to_string())?.value;
    let (w, h) = (size.width, size.height);
    let options = rows_options(o, k, w, h);
    let mut meter = Meter::new();
    meter.note(format!(
        "w={w} h={h} own={}",
        own_memory(w, h, o.transparent)
    ));
    for run in 0..if keep { 1 } else { 2 } {
        let start = meter.start();
        let mut passes = 0u32;
        let mut kept = Vec::new();
        let mut sink = |_y0: u32, plates: Plates| {
            passes += 1;
            if keep {
                kept.push(compose(&plates, k, w, h, o.transparent));
            }
            Ok(())
        };
        let rendered = render_rows(doc, page, &options, &mut sink).map_err(|e| e.to_string())?;
        meter.end(&format!("render{run}"), start);
        meter.note(format!(
            "passes{run}={passes} spent{run}={}",
            rendered.spent.memory
        ));
        drop(kept);
    }
    Ok(meter.line.join(" "))
}

/// The options of (a)'s render: `preview_max_k`'s loop at `k`, the memory less `own_memory`.
fn rows_options(o: &PreviewOptions, k: u8, w: u32, h: u32) -> Options {
    let mut options = o.render.clone();
    options.bits = Bits::Eight;
    options.smooth_mask = false;
    if k > 1 {
        options.dpi = o.render.dpi * u32::from(k);
        options.limits = ifpdf_render::Limits {
            memory: o.render.limits.memory,
            ..ifpdf_render::Limits::for_dpi(options.dpi)
        };
    }
    options.limits.memory = o
        .render
        .limits
        .memory
        .saturating_sub(own_memory(w, h, o.transparent));
    options
}

/// Mode (g): (a)'s render once into a sink that drops its rows, `memory` in place of the
/// reserve's limit: the sink's calls, the hash of the rows, the second and third values.
fn measured(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    k: u8,
    memory: Option<u64>,
) -> Result<String, String> {
    let size = geometry(page, &o.render).map_err(|e| e.to_string())?.value;
    let mut options = rows_options(o, k, size.width, size.height);
    if let Some(memory) = memory {
        options.limits.memory = memory;
    }
    let mut meter = Meter::new();
    let start = meter.start();
    let (mut calls, mut hash) = (0u32, 0xcbf2_9ce4_8422_2325u64);
    let mut sink = |y0: u32, plates: Plates| {
        calls += 1;
        hash = rows_hash_by_row(hash, y0, &plates);
        Ok(())
    };
    let (result, spent, content) = render_rows_measured(doc, page, &options, &mut sink);
    meter.end("call", start);
    result.map_err(|e| e.to_string())?;
    meter.note(format!(
        "w={} h={} pass_bytes={} memory={} calls={calls} hash={hash:016x} spent={spent:?} \
         content={content:?}",
        size.width, size.height, options.pass_bytes, options.limits.memory
    ));
    Ok(meter.line.join(" "))
}

/// The hash of a sink call: its first row and its samples, plane by plane.
fn rows_hash(mut hash: u64, y0: u32, plates: &Plates) -> u64 {
    hash = fnv(hash, &y0.to_le_bytes());
    for plane in &plates.planes {
        match &plane.samples {
            ifpdf_render::Samples::U8(v) => hash = fnv(hash, v),
            ifpdf_render::Samples::U16(v) => {
                for s in v {
                    hash = fnv(hash, &s.to_le_bytes());
                }
            }
        }
    }
    hash
}

/// The hash of a sink call row by row (mode g): each row's index, then its samples plane by plane,
/// so that the hash does not depend on how the rows are split into calls.
fn rows_hash_by_row(mut hash: u64, y0: u32, plates: &Plates) -> u64 {
    let width = plates.width as usize;
    for row in 0..plates.height {
        hash = fnv(hash, &y0.saturating_add(row).to_le_bytes());
        let cols = row as usize * width..(row as usize + 1) * width;
        for plane in &plates.planes {
            match &plane.samples {
                ifpdf_render::Samples::U8(v) => hash = fnv(hash, v.get(cols.clone()).unwrap_or(v)),
                ifpdf_render::Samples::U16(v) => {
                    for s in v.get(cols.clone()).unwrap_or(v) {
                        hash = fnv(hash, &s.to_le_bytes());
                    }
                }
            }
        }
    }
    hash
}

/// 64-bit FNV-1a over `bytes`, continuing from `hash`.
fn fnv(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Mode (r): (a)'s render through a store of limit `u64::MAX`, twice: captured, then served.
fn served(path: &str, number: usize, o: &PreviewOptions, k: u8) -> Result<String, String> {
    let doc = Arc::new(open(path).ok_or("the file did not open")?);
    let page = match doc.page(number) {
        Some(Ok(page)) => page,
        _ => return Err("there is no such page".to_string()),
    };
    let size = geometry(&page, &o.render).map_err(|e| e.to_string())?.value;
    let mut options = rows_options(o, k, size.width, size.height);
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    options.kept = Some(kept.clone());
    let mut line = Vec::new();
    for call in 0..2 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut sink = |y0: u32, plates: Plates| {
            hash = rows_hash(hash, y0, &plates);
            Ok(())
        };
        let started = Instant::now();
        let rendered = render_rows(&doc, &page, &options, &mut sink).map_err(|e| e.to_string())?;
        let ms = started.elapsed().as_millis();
        let stats = kept.stats();
        line.push(format!(
            "ms{call}={ms} held{call}={} pages{call}={} page_hits{call}={} hash{call}={hash:016x} spent{call}={:?}",
            stats.held, stats.pages, stats.page_hits, rendered.spent
        ));
    }
    Ok(line.join(" "))
}

/// Modes (c) and (d): `preview_max_k`, then (d) the image phase and the encoder.
fn proof(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    k: u8,
    samples: Samples,
    image: bool,
) -> Result<String, String> {
    let mut meter = Meter::new();
    let start = meter.start();
    let preview = preview_max_k(doc, page, o, k).map_err(|e| e.to_string())?;
    meter.end("call", start);
    meter.note(format!(
        "w={} h={} k={} own={}",
        preview.width,
        preview.height,
        preview.k,
        own_memory(preview.width, preview.height, o.transparent)
    ));
    if !image {
        return Ok(meter.line.join(" "));
    }
    let start = meter.start();
    let picture = match samples {
        Samples::Gray => Image {
            width: preview.width,
            height: preview.height,
            samples,
            data: gray_from_composite(&preview.cmyk, &o.render.profiles)
                .map_err(|e| e.to_string())?,
        },
        Samples::Rgb | Samples::Rgba => preview.image(),
    };
    drop(preview);
    meter.end("image", start);
    let start = meter.start();
    let png = picture.png(o.render.dpi, None).map_err(|e| e.0)?;
    meter.end("encode", start);
    meter.note(format!("png={}", png.len()));
    Ok(meter.line.join(" "))
}

/// Mode (e): `proof_image_max_k`, then the encoder.
fn image(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    k: u8,
    samples: Samples,
) -> Result<String, String> {
    let mut meter = Meter::new();
    let start = meter.start();
    let proof = proof_image_max_k(doc, page, o, k, samples).map_err(|e| e.to_string())?;
    meter.end("call", start);
    meter.note(format!(
        "w={} h={} k={} own={}",
        proof.image.width,
        proof.image.height,
        proof.k,
        own_memory(proof.image.width, proof.image.height, o.transparent)
    ));
    let start = meter.start();
    let png = proof.image.png(o.render.dpi, None).map_err(|e| e.0)?;
    meter.end("encode", start);
    meter.note(format!("png={}", png.len()));
    Ok(meter.line.join(" "))
}

/// Mode (f): `proof_rows_max_k` into `PngRows`; the call holds the PNG at its end. Also the file,
/// for (h).
fn rows_png(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    k: u8,
    samples: Samples,
) -> Result<(String, Vec<u8>), String> {
    let size = geometry(page, &o.render).map_err(|e| e.to_string())?.value;
    let mut meter = Meter::new();
    let start = meter.start();
    let mut png = PngRows::new(o.render.dpi, None);
    let rows = proof_rows_max_k(doc, page, o, k, samples, &mut png).map_err(|e| e.to_string())?;
    let file = png.finish().map_err(|e| e.0)?;
    drop(png);
    meter.end("call", start);
    meter.note(format!(
        "w={} h={} k={} pass_bytes={} png={}",
        size.width,
        size.height,
        rows.k,
        o.render.pass_bytes,
        file.len()
    ));
    Ok((meter.line.join(" "), file))
}

/// Mode (h): (f)'s PNG against `proof_image_max_k` at `pass_bytes` 0, decoded.
fn check(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    k: u8,
    samples: Samples,
) -> Result<String, String> {
    let (line, file) = rows_png(doc, page, o, k, samples)?;
    let mut plan = o.clone();
    plan.render.pass_bytes = 0;
    let reference = proof_image_max_k(doc, page, &plan, k, samples).map_err(|e| e.to_string())?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(&file))
        .read_info()
        .map_err(|e| e.to_string())?;
    let mut decoded = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut decoded).map_err(|e| e.to_string())?;
    decoded.truncate(info.buffer_size());
    let equal = (info.width, info.height) == (reference.image.width, reference.image.height)
        && decoded == reference.image.data;
    Ok(format!("{line} plan_k={} equal={equal}", reference.k))
}
