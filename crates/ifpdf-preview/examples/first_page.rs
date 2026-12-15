//! The first-page probe of brief S1-203 (step 1): ifPDF View's first job on a file in one process.
//!
//! ```text
//! first_page <pdf> --name <n> [--screen 1600x1000] [--threads T] [--no-kept] [--load L]
//! ```
//!
//! Timed: `std::fs::read` (`read_ms`) and `Document::open` (`open_ms`). Page 1 is fitted to the
//! screen as View fits it: `ppi = round(72 · min(W / w, H / h))`, at least 1, with w × h the
//! CropBox in points after `/Rotate`. The options are View's: `Options::new(ppi)` with the CropBox,
//! the window the whole raster of [`ifpdf_render::geometry`], `threads` = T or the available
//! parallelism, a fresh `KeptDocument` of 512 MiB unless `--no-kept`, and the defaults of
//! `PreviewOptions`. Then `preview_plates_max_k(…, 1)` (`first_ms`, `first_cpu_ms`) and
//! `preview_plates_max_k(…, 4)` on the same store (`settled_ms`).
//!
//! One TSV row on stdout, no header: `name ppi load width height read_ms open_ms first_ms
//! first_cpu_ms settled_ms k1 k4 hash1 hash4 rss_mb codes`. `load` is the one-minute load average
//! before the first call; a hash is the 64-bit FNV-1a over every plane's samples in plate order,
//! then the plate names; `rss_mb` is the peak resident size of the process at the end; `codes` are
//! the first call's warning codes (sorted) or its error code. No path is printed.
//!
//! `--load L` waits, before the first call, in 10 s sleeps until the one-minute load average is at
//! most L.
#![allow(unsafe_code)]

use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_preview::{PreviewOptions, PreviewPlates, preview_plates_max_k};
use ifpdf_render::{KeptDocument, Options, Samples, Window};

/// The store capacity of View's cold rows.
const KEPT: u64 = 512 << 20;

struct Args {
    pdf: String,
    name: String,
    screen: (f64, f64),
    threads: Option<usize>,
    kept: bool,
    load: Option<f64>,
}

/// One call's outcome.
struct Call {
    ms: f64,
    cpu_ms: Option<f64>,
    k: Option<u8>,
    hash: Option<u64>,
    codes: String,
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1).collect()) {
        Ok(args) => args,
        Err(text) => {
            eprintln!("{text}");
            return ExitCode::from(2);
        }
    };
    if args.load.is_some() && load1().is_none() {
        eprintln!("--load needs the load average, which this platform does not give");
        return ExitCode::from(2);
    }
    let start = Instant::now();
    let Ok(data) = std::fs::read(&args.pdf) else {
        eprintln!("{}: not readable", args.name);
        return ExitCode::from(1);
    };
    let read_ms = ms(start);
    let start = Instant::now();
    let Ok(doc) = Document::open(Bytes::from(data), &Limits::default()) else {
        eprintln!("{}: the file did not open", args.name);
        return ExitCode::from(1);
    };
    let open_ms = ms(start);
    let doc = Arc::new(doc);
    let kept = args.kept.then(|| KeptDocument::new(doc.clone(), KEPT));
    let source: &Document = kept.as_ref().map_or(&*doc, |k| &**k.document());
    let Some(Ok(page)) = source.page(1) else {
        eprintln!("{}: there is no page 1", args.name);
        return ExitCode::from(1);
    };
    let crop = page.crop_box();
    let (w, h) = (crop.right - crop.left, crop.top - crop.bottom);
    let (w, h) = if page.rotate() % 180 == 90 {
        (h, w)
    } else {
        (w, h)
    };
    let fit = 72.0 * (args.screen.0 / w).min(args.screen.1 / h);
    let ppi = if fit.is_finite() {
        (fit.round() as u32).max(1)
    } else {
        1
    };
    let mut render = Options::new(ppi);
    render.page_box = BoxKind::Crop;
    render.threads = args
        .threads
        .unwrap_or_else(|| thread::available_parallelism().map_or(1, |n| n.get()));
    let geometry = match ifpdf_render::geometry(&page, &render) {
        Ok(read) => read.value,
        Err(_) => {
            eprintln!("{}: no geometry at {ppi} ppi", args.name);
            return ExitCode::from(1);
        }
    };
    render.window = Some(Window {
        x: 0,
        y: 0,
        width: geometry.width,
        height: geometry.height,
    });
    render.kept = kept.clone();
    let o = PreviewOptions {
        render,
        ..PreviewOptions::default()
    };
    if let Some(limit) = args.load {
        wait_load(limit);
    }
    let load = load1();
    let first = one(source, &page, &o, 1);
    let settled = one(source, &page, &o, 4);
    let opt = |v: Option<f64>, digits: usize| v.map_or(String::new(), |v| format!("{v:.digits$}"));
    let k = |c: &Call| c.k.map_or(String::new(), |k| k.to_string());
    let hash = |c: &Call| c.hash.map_or(String::new(), |h| format!("{h:016x}"));
    println!(
        "{}\t{ppi}\t{}\t{}\t{}\t{read_ms:.1}\t{open_ms:.1}\t{:.1}\t{}\t{:.1}\t{}\t{}\t{}\t{}\t{}\t{}",
        args.name,
        opt(load, 2),
        geometry.width,
        geometry.height,
        first.ms,
        opt(first.cpu_ms, 1),
        settled.ms,
        k(&first),
        k(&settled),
        hash(&first),
        hash(&settled),
        opt(rss_mb(), 1),
        first.codes,
    );
    ExitCode::SUCCESS
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// One call of `preview_plates_max_k`, timed by the wall clock and the process CPU time.
fn one(doc: &Document, page: &ifpdf_model::Page<'_>, o: &PreviewOptions, max_k: u8) -> Call {
    let cpu = cpu_time();
    let start = Instant::now();
    let result = preview_plates_max_k(doc, page, o, max_k);
    let wall = ms(start);
    let cpu_ms = cpu_time()
        .zip(cpu)
        .map(|(after, before)| (after - before).as_secs_f64() * 1000.0);
    let (k, hash, codes) = match &result {
        Ok(p) => {
            let mut codes: Vec<&str> = p.warnings.iter().map(|w| w.code).collect();
            codes.sort_unstable();
            (Some(p.k), Some(plates_hash(p)), codes.join(","))
        }
        Err(error) => (None, None, error.code().to_string()),
    };
    drop(result);
    Call {
        ms: wall,
        cpu_ms,
        k,
        hash,
        codes,
    }
}

/// The 64-bit FNV-1a over every plane's samples in plate order (16-bit samples little-endian),
/// then the plate names.
fn plates_hash(p: &PreviewPlates) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for plane in &p.plates.planes {
        match &plane.samples {
            Samples::U8(values) => eat(values),
            Samples::U16(values) => {
                for v in values {
                    eat(&v.to_le_bytes());
                }
            }
        }
    }
    for plane in &p.plates.planes {
        eat(plane.name.as_bytes());
    }
    h
}

fn wait_load(limit: f64) {
    while let Some(load) = load1() {
        if load <= limit {
            return;
        }
        eprintln!("load {load:.2} > {limit}: waiting 10 s");
        thread::sleep(Duration::from_secs(10));
    }
}

/// The one-minute load average.
#[cfg(unix)]
fn load1() -> Option<f64> {
    let mut load = [0f64; 1];
    // SAFETY: the buffer holds the one element asked for.
    let n = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    (n == 1).then_some(load[0])
}

#[cfg(not(unix))]
fn load1() -> Option<f64> {
    None
}

#[cfg(unix)]
fn usage() -> Option<libc::rusage> {
    // SAFETY: `rusage` is plain data; `getrusage` fills it.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: a valid pointer to a `rusage`.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    Some(usage)
}

/// The user + system CPU time of the process.
#[cfg(unix)]
fn cpu_time() -> Option<Duration> {
    let usage = usage()?;
    let time = |t: libc::timeval| {
        Duration::from_secs(u64::try_from(t.tv_sec).ok()?)
            .checked_add(Duration::from_micros(u64::try_from(t.tv_usec).ok()?))
    };
    time(usage.ru_utime)?.checked_add(time(usage.ru_stime)?)
}

#[cfg(not(unix))]
fn cpu_time() -> Option<Duration> {
    None
}

/// The peak resident size in MiB: `ru_maxrss` is in bytes on macOS and in KiB on Linux.
#[cfg(unix)]
fn rss_mb() -> Option<f64> {
    let max = usage()?.ru_maxrss as f64;
    Some(if cfg!(target_os = "macos") {
        max / f64::from(1u32 << 20)
    } else {
        max / f64::from(1u32 << 10)
    })
}

#[cfg(not(unix))]
fn rss_mb() -> Option<f64> {
    None
}

fn parse(list: Vec<String>) -> Result<Args, String> {
    const USAGE: &str = "required: <pdf> --name <n> [--screen WxH] [--threads T] [--no-kept] \
                         [--load L]";
    let mut list = list.into_iter();
    let pdf = list.next().ok_or(USAGE)?;
    let mut args = Args {
        pdf,
        name: String::new(),
        screen: (1600.0, 1000.0),
        threads: None,
        kept: true,
        load: None,
    };
    let mut name = None;
    while let Some(key) = list.next() {
        if key == "--no-kept" {
            args.kept = false;
            continue;
        }
        let value = list.next().ok_or(USAGE)?;
        let bad = || format!("{key} {value}: not a valid value");
        match key.as_str() {
            "--name" => name = Some(value),
            "--threads" => args.threads = Some(value.parse::<usize>().map_err(|_| bad())?),
            "--load" => args.load = Some(value.parse::<f64>().map_err(|_| bad())?),
            "--screen" => {
                let (w, h) = value.split_once('x').ok_or_else(bad)?;
                let w = w.parse::<u32>().map_err(|_| bad())?;
                let h = h.parse::<u32>().map_err(|_| bad())?;
                args.screen = (f64::from(w), f64::from(h));
            }
            _ => return Err(format!("{key}: unknown; {USAGE}")),
        }
    }
    args.name = name.ok_or(USAGE)?;
    Ok(args)
}
