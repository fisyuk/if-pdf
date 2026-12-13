//! The cancel probe of brief S1-188 (step 1): how long a library preview takes to return after
//! its cancel flag is set.
//!
//! ```text
//! cancel_stop <pdf> --name <name> --page N --dpi D --window x,y,w,h --max-k K [--kept]
//!     --runs N --at f1,f2,… [--load L] [--sample <file>]
//! ```
//!
//! The options are those of ifPDF View's request: `Options::new(dpi)` with the CropBox, the
//! window, `threads` = the available parallelism, and the defaults of `PreviewOptions`; with
//! `--kept` a fresh `KeptDocument` of 512 MiB per call. Per case: `runs` control calls of
//! `preview_max_k` with no cancel, then for each fraction f, `runs` calls in which another thread
//! sets the flag at f × the control median.
//!
//! One TSV row per call on stdout: `name dpi window max_k kept run fraction load1 ms cpu_ms
//! stop_ms code k codes hash`. `fraction` is empty on a control run; `stop_ms` is the time from
//! the set flag to the return (empty when the call returned first); `cpu_ms` is the user + system
//! time of the process over the call; `hash` is the 64-bit FNV-1a of `rgb` on control runs.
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

use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_preview::{PreviewOptions, preview_max_k};
use ifpdf_render::{KeptDocument, Options, Window};

/// The store capacity of View's cold rows.
const KEPT: u64 = 512 << 20;

struct Args {
    pdf: String,
    name: String,
    page: usize,
    dpi: u32,
    window: Window,
    max_k: u8,
    kept: bool,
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
    let doc = match std::fs::read(&args.pdf) {
        Ok(data) => match Document::open(Bytes::from(data), &Limits::default()) {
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
    if let Some(limit) = args.load {
        wait_load(limit);
    }
    println!(
        "name\tdpi\twindow\tmax_k\tkept\trun\tfraction\tload1\tms\tcpu_ms\tstop_ms\tcode\tk\tcodes\thash"
    );
    let mut control = Vec::new();
    for run in 1..=args.runs {
        let Some(call) = one(&doc, &args, None, &mut None) else {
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
            let Some(call) = one(&doc, &args, Some(delay), &mut sample) else {
                return ExitCode::from(1);
            };
            row(&args, run, Some(fraction), &call);
        }
    }
    ExitCode::SUCCESS
}

/// One call of `preview_max_k`; with `delay` another thread sets the flag after it. The `sample`
/// file is taken by the first set flag.
fn one(
    doc: &Arc<Document>,
    args: &Args,
    delay: Option<Duration>,
    sample: &mut Option<String>,
) -> Option<Call> {
    let kept = args.kept.then(|| KeptDocument::new(doc.clone(), KEPT));
    let source: &Document = kept.as_ref().map_or(&**doc, |k| &**k.document());
    let Some(Ok(page)) = source.page(args.page) else {
        eprintln!("{}: there is no page {}", args.name, args.page);
        return None;
    };
    let mut render = Options::new(args.dpi);
    render.page_box = BoxKind::Crop;
    render.window = Some(args.window);
    render.threads = thread::available_parallelism().map_or(1, |n| n.get());
    render.kept = kept.clone();
    let o = PreviewOptions {
        render,
        ..PreviewOptions::default()
    };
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
    let result = preview_max_k(source, &page, &o, args.max_k);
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
        Ok(p) => {
            let mut codes: Vec<&str> = p.warnings.iter().map(|w| w.code).collect();
            codes.sort_unstable();
            (
                "ok".to_string(),
                Some(p.k),
                codes.join(","),
                delay.is_none().then(|| fnv1a(&p.rgb)),
            )
        }
        Err(error) => (error.code().to_string(), None, String::new(), None),
    };
    drop(result);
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
    let w = args.window;
    let opt = |v: Option<f64>, digits: usize| v.map_or(String::new(), |v| format!("{v:.digits$}"));
    println!(
        "{}\t{}\t{},{},{},{}\t{}\t{}\t{run}\t{}\t{}\t{:.1}\t{}\t{}\t{}\t{}\t{}\t{}",
        args.name,
        args.dpi,
        w.x,
        w.y,
        w.width,
        w.height,
        args.max_k,
        u8::from(args.kept),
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
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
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
    const USAGE: &str = "required: <pdf> --name <name> --page N --dpi D --window x,y,w,h \
                         --max-k K [--kept] --runs N --at f1,f2,… [--load L] [--sample <file>]";
    let mut list = list.into_iter();
    let pdf = list.next().ok_or(USAGE)?;
    let (mut name, mut page, mut dpi, mut window, mut max_k) = (None, None, None, None, None);
    let (mut kept, mut runs, mut at, mut load, mut sample) = (false, None, None, None, None);
    while let Some(key) = list.next() {
        if key == "--kept" {
            kept = true;
            continue;
        }
        let value = list.next().ok_or(USAGE)?;
        let bad = || format!("{key} {value}: not a valid value");
        match key.as_str() {
            "--name" => name = Some(value),
            "--page" => page = Some(value.parse::<usize>().map_err(|_| bad())?),
            "--dpi" => dpi = Some(value.parse::<u32>().map_err(|_| bad())?),
            "--max-k" => max_k = Some(value.parse::<u8>().map_err(|_| bad())?),
            "--runs" => runs = Some(value.parse::<usize>().map_err(|_| bad())?),
            "--load" => load = Some(value.parse::<f64>().map_err(|_| bad())?),
            "--sample" => sample = Some(value),
            "--at" => {
                let list: Result<Vec<f64>, _> = value.split(',').map(str::parse::<f64>).collect();
                at = Some(list.map_err(|_| bad())?);
            }
            "--window" => {
                let parts: Vec<&str> = value.split(',').collect();
                let [x, y, w, h] = parts.as_slice() else {
                    return Err(bad());
                };
                window = Some(Window {
                    x: x.parse().map_err(|_| bad())?,
                    y: y.parse().map_err(|_| bad())?,
                    width: w.parse().map_err(|_| bad())?,
                    height: h.parse().map_err(|_| bad())?,
                });
            }
            _ => return Err(format!("{key}: unknown; {USAGE}")),
        }
    }
    match (name, page, dpi, window, max_k, runs, at) {
        (Some(name), Some(page), Some(dpi), Some(window), Some(max_k), Some(runs), Some(at)) => {
            Ok(Args {
                pdf,
                name,
                page,
                dpi,
                window,
                max_k,
                kept,
                runs,
                at,
                load,
                sample,
            })
        }
        _ => Err(USAGE.to_string()),
    }
}
