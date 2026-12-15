//! The window cost probe of brief S1-207 P1 (step 1): the time of View's calls on one page, one
//! process, one optional store for all of them.
//!
//! `cargo run --release -p ifpdf-preview --example window_cost -- <pdf> --name N --page P
//! [--kept-mib M] [--render | --view] [--pause-before I] step…`
//!
//! A step is `ppi:k:page` (the whole page) or `ppi:k:x,y,w,h` (a window in page raster pixels).
//! Each step is a `preview_max_k` call with View's options: `Options::new(ppi)`, the CropBox,
//! `threads` the available parallelism, the other fields of `PreviewOptions` by default. With
//! `--render` it is a `render_measured` call with the same render options (k is not read). With
//! `M` > 0 one `KeptDocument` of M MiB serves every step. With `--view` (brief S1-215 P1, step 1)
//! the document is opened as ifPDF View opens it ([`Document::open_gs_reading`] with the default
//! limits and no repair) and each step is a [`preview_plates_max_k`] call with the same options.
//! `--pause-before I` prints `pause <pid>` to stderr and sleeps 2 s before step I (from 1), so
//! that a profiler attaches to that step.
//!
//! One TSV row per step on stdout: `name step ms cpu_ms k hash held items hits misses evicted
//! pages page_hits image_work pixels memory notes resumed prepared_hits`. `hash` is the 64-bit FNV-1a of the
//! preview's `rgb`, or of the plates' samples with `--render` or `--view`; the store's columns are
//! its counters after the call (`-` without a store), then three of `Spent`'s (`-` without
//! `--render`). `notes` (with `--view`, else `-`) is the 64-bit FNV-1a of the `{:?}` text of
//! every warning, then every skipped kind, in order; `resumed` the store's draws served from a
//! Flate restart index (S1-212 P1; `-` without a store); `prepared_hits` the renders the store
//! served from a prepared page (S1-215 P4 (C); `-` without a store).

use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ifpdf_model::{BoxKind, Bytes, Document, Limits, Repair};
use ifpdf_preview::{PreviewOptions, preview_max_k, preview_plates_max_k};
use ifpdf_render::{KeptDocument, Options, Plates, Samples, Window, render_measured};

/// One call of the probe.
struct Step {
    text: String,
    ppi: u32,
    k: u8,
    window: Option<Window>,
}

fn parse_step(text: &str) -> Option<Step> {
    let mut parts = text.splitn(3, ':');
    let ppi = parts.next()?.parse().ok()?;
    let k = parts.next()?.parse().ok()?;
    let area = parts.next()?;
    let window = if area == "page" {
        None
    } else {
        let v: Vec<&str> = area.split(',').collect();
        let [x, y, w, h] = v.as_slice() else {
            return None;
        };
        Some(Window {
            x: x.parse().ok()?,
            y: y.parse().ok()?,
            width: w.parse().ok()?,
            height: h.parse().ok()?,
        })
    };
    Some(Step {
        text: text.to_string(),
        ppi,
        k,
        window,
    })
}

/// The 64-bit FNV-1a of `bytes`, continued from `hash`.
fn fnv(mut hash: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

/// The 64-bit FNV-1a of the samples of every plane of `plates`, in order.
fn plates_hash(plates: &Plates) -> u64 {
    let mut hash = FNV_START;
    for plane in &plates.planes {
        hash = match &plane.samples {
            Samples::U8(v) => fnv(hash, v),
            Samples::U16(v) => v.iter().fold(hash, |h, s| fnv(h, &s.to_le_bytes())),
        };
    }
    hash
}

/// The user + system CPU time of the process.
#[cfg(unix)]
fn cpu_time() -> Option<Duration> {
    // SAFETY: `rusage` is plain data; `getrusage` fills it.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: a valid pointer to a `rusage`.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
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

struct Args {
    pdf: String,
    name: String,
    page: usize,
    kept_mib: u64,
    render: bool,
    view: bool,
    pause_before: Option<usize>,
    steps: Vec<Step>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let pdf = it.next().ok_or("no pdf")?;
    let (mut name, mut page, mut kept_mib, mut render, mut view, mut pause_before) =
        (String::from("-"), 1, 0, false, false, None);
    let mut steps = Vec::new();
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a}: no value"));
        match a.as_str() {
            "--name" => name = value()?,
            "--page" => page = value()?.parse().map_err(|_| "--page: a number")?,
            "--kept-mib" => kept_mib = value()?.parse().map_err(|_| "--kept-mib: a number")?,
            "--pause-before" => {
                pause_before = Some(value()?.parse().map_err(|_| "--pause-before: a number")?);
            }
            "--render" => render = true,
            "--view" => view = true,
            step => steps.push(parse_step(step).ok_or(format!("a bad step: {step}"))?),
        }
    }
    Ok(Args {
        pdf,
        name,
        page,
        kept_mib,
        render,
        view,
        pause_before,
        steps,
    })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(e) => {
            eprintln!("window_cost: {e}");
            return ExitCode::from(2);
        }
    };
    let data = match std::fs::read(&args.pdf) {
        Ok(data) => data,
        Err(e) => {
            eprintln!("window_cost: read: {e}");
            return ExitCode::from(2);
        }
    };
    let opened = if args.view {
        Document::open_gs_reading(Bytes::from(data), &Limits::default(), Repair::off())
    } else {
        Document::open(Bytes::from(data), &Limits::default())
    };
    let doc = match opened {
        Ok(doc) => Arc::new(doc),
        Err(e) => {
            eprintln!("window_cost: open: {e}");
            return ExitCode::from(2);
        }
    };
    let page = match doc.page(args.page) {
        Some(Ok(page)) => page,
        _ => {
            eprintln!("window_cost: no page {}", args.page);
            return ExitCode::from(2);
        }
    };
    let kept =
        (args.kept_mib > 0).then(|| KeptDocument::new(Arc::clone(&doc), args.kept_mib << 20));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    for (i, step) in args.steps.iter().enumerate() {
        if args.pause_before == Some(i + 1) {
            eprintln!("pause {}", std::process::id());
            std::thread::sleep(Duration::from_secs(2));
        }
        let mut options = Options::new(step.ppi);
        options.page_box = BoxKind::Crop;
        options.threads = threads;
        options.window = step.window;
        options.kept = kept.clone();
        let cpu0 = cpu_time();
        let t0 = Instant::now();
        let (k, hash, spent, notes) = if args.render {
            let (result, spent, _) = render_measured(&doc, &page, &options);
            match result {
                Ok(r) => (
                    1,
                    plates_hash(&r.plates),
                    format!("{}\t{}\t{}", spent.image_work, spent.pixels, spent.memory),
                    "-".to_string(),
                ),
                Err(e) => {
                    eprintln!("window_cost: step {}: {e}", step.text);
                    return ExitCode::FAILURE;
                }
            }
        } else if args.view {
            let o = PreviewOptions {
                render: options,
                ..PreviewOptions::default()
            };
            match preview_plates_max_k(&doc, &page, &o, step.k) {
                Ok(p) => {
                    let mut notes = FNV_START;
                    for warning in &p.warnings {
                        notes = fnv(notes, format!("{warning:?}").as_bytes());
                    }
                    for skipped in &p.skipped {
                        notes = fnv(notes, format!("{skipped:?}").as_bytes());
                    }
                    (
                        p.k,
                        plates_hash(&p.plates),
                        "-\t-\t-".to_string(),
                        format!("{notes:016x}"),
                    )
                }
                Err(e) => {
                    eprintln!("window_cost: step {}: {e}", step.text);
                    return ExitCode::FAILURE;
                }
            }
        } else {
            let o = PreviewOptions {
                render: options,
                ..PreviewOptions::default()
            };
            match preview_max_k(&doc, &page, &o, step.k) {
                Ok(p) => (
                    p.k,
                    fnv(FNV_START, &p.rgb),
                    "-\t-\t-".to_string(),
                    "-".to_string(),
                ),
                Err(e) => {
                    eprintln!("window_cost: step {}: {e}", step.text);
                    return ExitCode::FAILURE;
                }
            }
        };
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let cpu = match (cpu0, cpu_time()) {
            (Some(a), Some(b)) => format!("{:.0}", b.saturating_sub(a).as_secs_f64() * 1000.0),
            _ => "-".to_string(),
        };
        let store = kept.as_ref().map_or_else(
            || ["-"; 7].join("\t"),
            |kept| {
                let s = kept.stats();
                format!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    s.held, s.items, s.hits, s.misses, s.evicted, s.pages, s.page_hits
                )
            },
        );
        let resumed = kept
            .as_ref()
            .map_or_else(|| "-".to_string(), |kept| kept.stats().resumed.to_string());
        let prepared = kept.as_ref().map_or_else(
            || "-".to_string(),
            |kept| kept.stats().prepared_hits.to_string(),
        );
        println!(
            "{}\t{}\t{ms:.0}\t{cpu}\t{k}\t{hash:016x}\t{store}\t{spent}\t{notes}\t{resumed}\t{prepared}",
            args.name, step.text
        );
    }
    ExitCode::SUCCESS
}
