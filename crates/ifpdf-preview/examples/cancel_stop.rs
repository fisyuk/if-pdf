//! The cancel probe of brief S1-188 (step 1): how long a library preview takes to return after
//! its cancel flag is set; with the flags of brief S1-206 (step 1), the probe of the preview's
//! memory with a kept store.
//!
//! ```text
//! cancel_stop <pdf> --name <name> --page N (--dpi D --window x,y,w,h | --fit WxH) --max-k K
//!     [--kept] [--kept-mib N] [--one-store] [--view] [--put x,y,w,h] --runs N [--at f1,f2,…]
//!     [--load L] [--sample <file>]
//! ```
//!
//! The options are those of ifPDF View's request: `Options::new(ppi)` with the CropBox, the
//! window, `threads` = the available parallelism, and the defaults of `PreviewOptions`; with
//! `--kept` a fresh `KeptDocument` of 512 MiB per call. `--kept-mib N` makes the store N MiB and
//! implies `--kept`; `--one-store` keeps one store for all calls of the process (View's pattern).
//! `--fit WxH` replaces `--dpi` and `--window`: the whole page at `round(72 · min(W / w, H / h))`
//! ppi, w × h the CropBox in pt as displayed (swapped for `/Rotate` 90 or 270), View's fit. Per
//! case: `runs` control calls of `preview_max_k` with no cancel, then for each fraction f of
//! `--at`, `runs` calls in which another thread sets the flag at f × the control median.
//!
//! One TSV row per call on stdout: `name ppi window max_k kept run fraction load1 ms cpu_ms
//! stop_ms code k codes hash`. `window` is `whole` with `--fit`; `fraction` is empty on a control
//! run; `stop_ms` is the time from the set flag to the return (empty when the call returned
//! first); `cpu_ms` is the user + system time of the process over the call; `hash` is the 64-bit
//! FNV-1a of `rgb` on control runs. With a store, one stderr line after each call:
//! `<name>: kept held H items I hits H misses M evicted E`, the store's counters after the call.
//!
//! With `--view` (brief S1-232, step 4) the document is opened as ifPDF View opens it
//! ([`Document::open_gs_reading`] with the default limits and no repair) and each call is a
//! [`preview_plates_max_k`] call (View's interval is of that call; `hash` is then of the plates'
//! samples). `--put x,y,w,h` (with `--kept` or `--kept-mib`, refused with `--one-store`) makes,
//! before each call, an uncancelled, untimed call of that window through the call's fresh store,
//! so the measured call is served by the prepared page, as View's pans are.
//!
//! `--load L` waits, before the first call, in 10 s sleeps until the one-minute load average is at
//! most L. `--sample <file>` runs `/usr/bin/sample <own pid> 1 -file <file>` at the first set flag
//! and waits for it before the next call and before the exit.
#![allow(unsafe_code)]

use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use ifpdf_model::{BoxKind, Bytes, Document, Limits, Repair};
use ifpdf_preview::{PreviewOptions, preview_max_k, preview_plates_max_k};
use ifpdf_render::{KeptDocument, Options, Plates, Samples, Window};

/// The store capacity of View's cold rows, MiB.
const KEPT_MIB: u64 = 512;

struct Args {
    pdf: String,
    name: String,
    page: usize,
    /// Given by `--dpi`, or by `--fit` once the page is read.
    ppi: u32,
    /// `None`: the whole page (`--fit`).
    window: Option<Window>,
    /// `--fit WxH`.
    fit: Option<(f64, f64)>,
    max_k: u8,
    /// The store's limit, bytes; `None`: no store.
    kept: Option<u64>,
    one_store: bool,
    /// `--view`: View's opening and its plates call.
    view: bool,
    /// `--put x,y,w,h`: the window put through the call's store before it.
    put: Option<Window>,
    runs: usize,
    at: Vec<f64>,
    load: Option<f64>,
    sample: Option<String>,
}

/// One call's outcome.
struct Call {
    load1: Option<f64>,
    ms: f64,
    cpu_ms: Option<f64>,
    stop_ms: Option<f64>,
    code: String,
    k: Option<u8>,
    codes: String,
    hash: Option<u64>,
}

fn main() -> ExitCode {
    let mut args = match parse(std::env::args().skip(1).collect()) {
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
    let doc = match std::fs::read(&args.pdf) {
        Ok(data) => match if args.view {
            Document::open_gs_reading(Bytes::from(data), &Limits::default(), Repair::off())
        } else {
            Document::open(Bytes::from(data), &Limits::default())
        } {
            Ok(doc) => Arc::new(doc),
            Err(_) => {
                eprintln!("{}: the file did not open", args.name);
                return ExitCode::from(1);
            }
        },
        Err(_) => {
            eprintln!("{}: not readable", args.name);
            return ExitCode::from(1);
        }
    };
    if let Some(fit) = args.fit {
        let Some(Ok(page)) = doc.page(args.page) else {
            eprintln!("{}: there is no page {}", args.name, args.page);
            return ExitCode::from(1);
        };
        args.ppi = fit_ppi(&page, fit);
    }
    // One store for all calls (`--one-store`), else a fresh one per call.
    let store = args
        .kept
        .filter(|_| args.one_store)
        .map(|limit| KeptDocument::new(doc.clone(), limit));
    if let Some(limit) = args.load {
        wait_load(limit);
    }
    println!(
        "name\tppi\twindow\tmax_k\tkept\trun\tfraction\tload1\tms\tcpu_ms\tstop_ms\tcode\tk\tcodes\thash"
    );
    let mut control = Vec::new();
    for run in 1..=args.runs {
        let Some(call) = one(&doc, &args, store.as_ref(), None, &mut None) else {
            return ExitCode::from(1);
        };
        control.push(call.ms);
        row(&args, run, None, &call);
    }
    control.sort_by(f64::total_cmp);
    let median = control.get(control.len() / 2).copied().unwrap_or(0.0);
    eprintln!("{}: control median {median:.0} ms", args.name);
    let mut sample = args.sample.clone();
    for &fraction in &args.at {
        let delay = Duration::from_secs_f64(fraction * median / 1000.0);
        for run in 1..=args.runs {
            let Some(call) = one(&doc, &args, store.as_ref(), Some(delay), &mut sample) else {
                return ExitCode::from(1);
            };
            row(&args, run, Some(fraction), &call);
        }
    }
    ExitCode::SUCCESS
}

/// The ppi of View's fit of the page to `fit` (W, H): `round(72 · min(W / w, H / h))`, w × h the
/// CropBox in pt as displayed.
fn fit_ppi(page: &ifpdf_model::Page<'_>, fit: (f64, f64)) -> u32 {
    let crop = page.crop_box();
    let (w, h) = (crop.right - crop.left, crop.top - crop.bottom);
    let (w, h) = match page.rotate() {
        90 | 270 => (h, w),
        _ => (w, h),
    };
    let ppi = (72.0 * (fit.0 / w).min(fit.1 / h)).round();
    if ppi.is_finite() && ppi >= 1.0 {
        ppi.min(f64::from(u32::MAX)) as u32
    } else {
        1
    }
}

/// One call of `preview_max_k` through `store`, else through a fresh store of `args.kept`; with
/// `delay` another thread sets the flag after it. The `sample` file is taken by the first set flag.
fn one(
    doc: &Arc<Document>,
    args: &Args,
    store: Option<&KeptDocument>,
    delay: Option<Duration>,
    sample: &mut Option<String>,
) -> Option<Call> {
    let kept = match store {
        Some(store) => Some(store.clone()),
        None => args.kept.map(|limit| KeptDocument::new(doc.clone(), limit)),
    };
    let source: &Document = kept.as_ref().map_or(&**doc, |k| &**k.document());
    let Some(Ok(page)) = source.page(args.page) else {
        eprintln!("{}: there is no page {}", args.name, args.page);
        return None;
    };
    let options = |window: Option<Window>| {
        let mut render = Options::new(args.ppi);
        render.page_box = BoxKind::Crop;
        render.window = window;
        render.threads = thread::available_parallelism().map_or(1, |n| n.get());
        render.kept = kept.clone();
        PreviewOptions {
            render,
            ..PreviewOptions::default()
        }
    };
    // `--put`: the window that puts the prepared page, uncancelled and untimed.
    if let Some(put) = args.put {
        let o = options(Some(put));
        let done = if args.view {
            preview_plates_max_k(source, &page, &o, args.max_k).is_ok()
        } else {
            preview_max_k(source, &page, &o, args.max_k).is_ok()
        };
        if !done {
            eprintln!("{}: the put call failed", args.name);
        }
    }
    let o = options(args.window);
    let (done, wait) = mpsc::channel::<()>();
    let setter = delay.map(|delay| {
        let cancel = o.render.cancel.clone();
        let file = sample.take();
        thread::spawn(move || match wait.recv_timeout(delay) {
            Err(RecvTimeoutError::Timeout) => {
                let set = Instant::now();
                cancel.cancel();
                let child = file.and_then(|file| spawn_sample(&file));
                Some((set, child))
            }
            _ => None,
        })
    });
    let load1 = load1();
    let cpu = cpu_time();
    let start = Instant::now();
    let result = if args.view {
        preview_plates_max_k(source, &page, &o, args.max_k)
            .map(|p| (p.k, p.warnings, Hashed::Plates(p.plates)))
    } else {
        preview_max_k(source, &page, &o, args.max_k).map(|p| (p.k, p.warnings, Hashed::Rgb(p.rgb)))
    };
    let end = Instant::now();
    let cpu_ms = cpu_time()
        .zip(cpu)
        .map(|(after, before)| (after - before).as_secs_f64() * 1000.0);
    // The setter may have gone back to sleep only when the call returned first.
    let _ = done.send(());
    let set = setter.and_then(|handle| handle.join().ok().flatten());
    let stop_ms = set
        .as_ref()
        .map(|(at, _)| end.saturating_duration_since(*at).as_secs_f64() * 1000.0);
    if let Some((_, Some(mut child))) = set {
        let _ = child.wait();
    }
    let (code, k, codes, hash) = match &result {
        Ok((k, warnings, out)) => {
            let mut codes: Vec<&str> = warnings.iter().map(|w| w.code).collect();
            codes.sort_unstable();
            (
                "ok".to_string(),
                Some(*k),
                codes.join(","),
                delay.is_none().then(|| out.hash()),
            )
        }
        Err(error) => (error.code().to_string(), None, String::new(), None),
    };
    drop(result);
    if let Some(kept) = &kept {
        let s = kept.stats();
        eprintln!(
            "{}: kept held {} items {} hits {} misses {} evicted {}",
            args.name, s.held, s.items, s.hits, s.misses, s.evicted
        );
    }
    Some(Call {
        load1,
        ms: (end - start).as_secs_f64() * 1000.0,
        cpu_ms,
        stop_ms,
        code,
        k,
        codes,
        hash,
    })
}

fn row(args: &Args, run: usize, fraction: Option<f64>, call: &Call) {
    let window = args.window.map_or("whole".to_string(), |w| {
        format!("{},{},{},{}", w.x, w.y, w.width, w.height)
    });
    let opt = |v: Option<f64>, digits: usize| v.map_or(String::new(), |v| format!("{v:.digits$}"));
    println!(
        "{}\t{}\t{window}\t{}\t{}\t{run}\t{}\t{}\t{:.1}\t{}\t{}\t{}\t{}\t{}\t{}",
        args.name,
        args.ppi,
        args.max_k,
        u8::from(args.kept.is_some()),
        fraction.map_or(String::new(), |f| f.to_string()),
        opt(call.load1, 2),
        call.ms,
        opt(call.cpu_ms, 1),
        opt(call.stop_ms, 1),
        call.code,
        call.k.map_or(String::new(), |k| k.to_string()),
        call.codes,
        call.hash.map_or(String::new(), |h| format!("{h:016x}")),
    );
}

/// The 64-bit FNV-1a hash.
/// What a call's hash is of: the preview's `rgb`, or the plates' samples with `--view`.
enum Hashed {
    Rgb(Vec<u8>),
    Plates(Plates),
}

impl Hashed {
    /// The 64-bit FNV-1a of the `rgb`, or of the samples of every plane in order.
    fn hash(&self) -> u64 {
        match self {
            Hashed::Rgb(rgb) => fnv1a(rgb),
            Hashed::Plates(plates) => plates.planes.iter().fold(FNV_START, |h, plane| match &plane
                .samples
            {
                Samples::U8(v) => fnv_more(h, v),
                Samples::U16(v) => v.iter().fold(h, |h, s| fnv_more(h, &s.to_le_bytes())),
            }),
        }
    }
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

/// The 64-bit FNV-1a of `bytes` continued from `hash`.
fn fnv_more(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn fnv1a(bytes: &[u8]) -> u64 {
    fnv_more(FNV_START, bytes)
}

fn spawn_sample(file: &str) -> Option<Child> {
    Command::new("/usr/bin/sample")
        .args([&std::process::id().to_string(), "1", "-file", file])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| eprintln!("sample: {e}"))
        .ok()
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

fn parse(list: Vec<String>) -> Result<Args, String> {
    const USAGE: &str = "required: <pdf> --name <name> --page N (--dpi D --window x,y,w,h | \
                         --fit WxH) --max-k K [--kept] [--kept-mib N] [--one-store] [--view] \
                         [--put x,y,w,h] --runs N [--at f1,f2,…] [--load L] [--sample <file>]";
    let mut list = list.into_iter();
    let pdf = list.next().ok_or(USAGE)?;
    let (mut name, mut page, mut ppi, mut window, mut max_k) = (None, None, None, None, None);
    let (mut kept, mut runs, mut at, mut load, mut sample) = (None, None, None, None, None);
    let (mut fit, mut one_store, mut view, mut put) = (None, false, false, None);
    while let Some(key) = list.next() {
        match key.as_str() {
            "--kept" => {
                kept = kept.or(Some(KEPT_MIB));
                continue;
            }
            "--one-store" => {
                one_store = true;
                continue;
            }
            "--view" => {
                view = true;
                continue;
            }
            _ => {}
        }
        let value = list.next().ok_or(USAGE)?;
        let bad = || format!("{key} {value}: not a valid value");
        match key.as_str() {
            "--name" => name = Some(value),
            "--page" => page = Some(value.parse::<usize>().map_err(|_| bad())?),
            "--dpi" => ppi = Some(value.parse::<u32>().map_err(|_| bad())?),
            "--max-k" => max_k = Some(value.parse::<u8>().map_err(|_| bad())?),
            "--runs" => runs = Some(value.parse::<usize>().map_err(|_| bad())?),
            "--load" => load = Some(value.parse::<f64>().map_err(|_| bad())?),
            "--sample" => sample = Some(value),
            "--kept-mib" => kept = Some(value.parse::<u64>().map_err(|_| bad())?),
            "--fit" => {
                let Some((w, h)) = value.split_once('x') else {
                    return Err(bad());
                };
                let (w, h) = (w.parse::<u32>(), h.parse::<u32>());
                let (Ok(w @ 1..), Ok(h @ 1..)) = (w, h) else {
                    return Err(bad());
                };
                fit = Some((f64::from(w), f64::from(h)));
            }
            "--at" => {
                let list: Result<Vec<f64>, _> = value.split(',').map(str::parse::<f64>).collect();
                at = Some(list.map_err(|_| bad())?);
            }
            "--window" | "--put" => {
                let parts: Vec<&str> = value.split(',').collect();
                let [x, y, w, h] = parts.as_slice() else {
                    return Err(bad());
                };
                let at = Window {
                    x: x.parse().map_err(|_| bad())?,
                    y: y.parse().map_err(|_| bad())?,
                    width: w.parse().map_err(|_| bad())?,
                    height: h.parse().map_err(|_| bad())?,
                };
                match key.as_str() {
                    "--window" => window = Some(at),
                    _ => put = Some(at),
                }
            }
            _ => return Err(format!("{key}: unknown; {USAGE}")),
        }
    }
    // `--fit` is the whole page at View's fit: with `--dpi` or `--window` it is a usage error.
    let (ppi, window) = match (fit, ppi, window) {
        (Some(_), None, None) => (0, None),
        (None, Some(ppi), Some(window)) => (ppi, Some(window)),
        _ => return Err(USAGE.to_string()),
    };
    if one_store && kept.is_none() {
        return Err(format!("--one-store needs --kept or --kept-mib; {USAGE}"));
    }
    // With one store the repeated window would be a page hit, not a replay.
    if put.is_some() && (kept.is_none() || one_store) {
        return Err(format!(
            "--put needs --kept or --kept-mib and no --one-store; {USAGE}"
        ));
    }
    let kept = match kept {
        Some(mib) => Some(mib.checked_mul(1 << 20).ok_or(USAGE)?),
        None => None,
    };
    match (name, page, max_k, runs) {
        (Some(name), Some(page), Some(max_k), Some(runs)) => Ok(Args {
            pdf,
            name,
            page,
            ppi,
            window,
            fit,
            max_k,
            kept,
            one_store,
            view,
            put,
            runs,
            at: at.unwrap_or_default(),
            load,
            sample,
        }),
        _ => Err(USAGE.to_string()),
    }
}
