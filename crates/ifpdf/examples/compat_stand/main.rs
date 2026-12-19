//! Compatibility stand of the CLI with the gs command line (brief S1-47 P6a, items 2, 3, 5; P6b,
//! items 2, 4, 5): pairs 'row × sample file': a gs process and ours, each in its own empty folder;
//! the result is a JSON line in `compat.jsonl`; `--report` gives K6, K11, K4 and the classes of
//! divergences, from the records only (no rerun of the sides).
//!
//! ```text
//! cargo run --release -p ifpdf --example compat_stand -- --work <scratch> \
//!     --out <jsonl> [--engine <binary>] [--set web|prod] [--corpus <folder>] \
//!     [--step 10] [--limit N] [--rows own|callers|k4|all] [--jobs 4]
//! cargo run … --example compat_stand -- --report --out <jsonl> [--engine <binary>] \
//!     [--k4-engine <sha>]
//! ```
//!
//! `--out <jsonl>` is required (S1-82), `--report` reads it too: the stand has no default
//! output; without it or without its value — exit code 2, nothing written. The former
//! layout — `--out <main checkout>/corpus-private/s147/compat.jsonl`.

mod check;
mod k4;
mod rows;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use check::{K11, Kind, SPOTS, Set, Sheet};
use ifpdf::gs::devices::{DEVICES, Family};
use serde_json::{Value, json};

/// Record version: grows with a change of what is written and how it is parsed.
const REC: u32 = 2;
const LIMIT: Duration = Duration::from_secs(300);
const LOAD: f64 = 60.0;
const OWN: &str = "-difPDF";

fn main() {
    if let Err(e) = run() {
        eprintln!("compat_stand: {e}");
        std::process::exit(2);
    }
}

/// Usage line (S1-82: `--out` is required, also for `--report`).
const USAGE: &str = "usage: compat_stand --work <scratch> --out <jsonl> [options] | --report \
     --out <jsonl> [options]";

struct Opts {
    work: Option<PathBuf>,
    out: PathBuf,
    engine: PathBuf,
    set: Set,
    corpus: Option<PathBuf>,
    step: usize,
    limit: Option<usize>,
    rows: String,
    jobs: usize,
    report: bool,
    /// SHA of our K4 side in the report; without the key, the SHA of `--engine` (brief P6b, item
    /// 2).
    k4_engine: Option<String>,
}

/// Main copy: the worktree root without `.worktrees/<ID>`.
fn main_copy() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let here = here.canonicalize().unwrap_or(here);
    let s = here.display().to_string();
    match s.find("/.worktrees/") {
        Some(i) => PathBuf::from(&s[..i]),
        None => here,
    }
}

fn opts() -> Result<Opts, String> {
    let mut o = Opts {
        work: None,
        out: PathBuf::new(),
        engine: PathBuf::from("target/release/ifpdf"),
        set: Set::Web,
        corpus: None,
        step: 10,
        limit: None,
        rows: "all".into(),
        jobs: 4,
        report: false,
        k4_engine: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = || args.next().ok_or_else(|| format!("{a}: a value is needed"));
        match a.as_str() {
            "--work" => o.work = Some(PathBuf::from(val()?)),
            "--out" => o.out = PathBuf::from(val()?),
            "--engine" => o.engine = PathBuf::from(val()?),
            "--set" => {
                o.set = match val()?.as_str() {
                    "web" => Set::Web,
                    "prod" => Set::Prod,
                    v => return Err(format!("--set {v}: web or prod")),
                }
            }
            "--corpus" => o.corpus = Some(PathBuf::from(val()?)),
            "--step" => o.step = val()?.parse().map_err(|e| format!("--step: {e}"))?,
            "--limit" => o.limit = Some(val()?.parse().map_err(|e| format!("--limit: {e}"))?),
            "--rows" => {
                o.rows = val()?;
                if !["own", "callers", "k4", "all"].contains(&o.rows.as_str()) {
                    return Err(format!("--rows {}: own, callers, k4 or all", o.rows));
                }
            }
            "--k4-engine" => o.k4_engine = Some(val()?),
            "--jobs" => o.jobs = val()?.parse().map_err(|e| format!("--jobs: {e}"))?,
            "--report" => o.report = true,
            _ => return Err(format!("{a}: unknown key")),
        }
    }
    if o.out.as_os_str().is_empty() {
        return Err(USAGE.into());
    }
    Ok(o)
}

fn hex(h: [u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha_file(p: &Path) -> Result<String, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(hex(gsref::sha256(&bytes)))
}

/// Stand row: id, device, arguments with file places.
#[derive(Clone, Debug)]
struct Line {
    id: String,
    device: &'static str,
    args: Vec<String>,
    caller: bool,
}

fn line(id: String, device: &'static str, args: Vec<String>) -> Line {
    Line {
        id,
        device,
        args,
        caller: false,
    }
}

/// Base device row (item 3).
fn base(device: &'static str, proof: bool) -> Vec<String> {
    let (ext, kind) = check::device_kind(device).expect("the device is in the table");
    let mut a = vec!["-q".to_owned(), format!("-sDEVICE={device}")];
    if proof {
        a.push(format!("{OWN}Proof"));
    }
    if kind != Kind::Pdf {
        a.push("-r72".into());
    }
    a.extend(["-dFirstPage=1".into(), "-dLastPage=2".into()]);
    match kind {
        Kind::Null => {}
        Kind::Lines => a.extend(["-o".into(), "-".into()]),
        Kind::Pdf => a.extend(["-o".into(), "o.pdf".into()]),
        _ => a.extend(["-o".into(), format!("o%d.{ext}")]),
    }
    a.push("{in}".into());
    a
}

/// Own set (item 3): base rows, variants, the key after the input.
fn own_lines() -> Vec<Line> {
    let mut out = Vec::new();
    for d in DEVICES.iter() {
        let proofs: &[bool] = if matches!(d.family, Family::Rgb | Family::Gray) {
            &[false, true]
        } else {
            &[false]
        };
        for &p in proofs {
            let id = format!("base:{}{}", d.name, if p { "+proof" } else { "" });
            out.push(line(id, d.name, base(d.name, p)));
        }
    }
    for (device, proof) in [
        ("tiffsep", false),
        ("pamcmyk32", false),
        ("pdfwrite", false),
        ("png16m", true),
    ] {
        let b = base(device, proof);
        let tag = format!("var:{device}{}", if proof { "+proof" } else { "" });
        let swap = |from: &str, to: &[&str]| -> Vec<String> {
            let mut v = Vec::new();
            for a in &b {
                if a == from {
                    v.extend(to.iter().map(|s| (*s).to_owned()));
                } else {
                    v.push(a.clone());
                }
            }
            v
        };
        let mut vars: Vec<(&str, Vec<String>)> = vec![
            ("no-r", b.iter().filter(|a| *a != "-r72").cloned().collect()),
            (
                "r300",
                if b.iter().any(|a| a == "-r72") {
                    swap("-r72", &["-r300"])
                } else {
                    swap("-q", &["-q", "-r300"])
                },
            ),
            ("no-%d", b.iter().map(|a| a.replace("%d", "")).collect()),
            (
                "pagelist",
                swap("-dFirstPage=1", &["-sPageList=1,3"])
                    .into_iter()
                    .filter(|a| a != "-dLastPage=2")
                    .collect(),
            ),
            ("trimbox", swap("-q", &["-q", "-dUseTrimBox"])),
            ("two-inputs", swap("{in}", &["{in}", "{in}"])),
            ("no-q", b.iter().filter(|a| *a != "-q").cloned().collect()),
        ];
        vars.retain(|(_, v)| *v != b);
        for (name, v) in vars {
            out.push(line(format!("{tag}:{name}"), device, v));
        }
    }
    let mut jq = base("jpeg", true);
    jq.insert(jq.len() - 1, "-dJPEGQ=10".into());
    jq.push("-dJPEGQ=90".into());
    out.push(line("after:jpeg+proof:JPEGQ".into(), "jpeg", jq));
    let mut r = base("png16m", true);
    r.push("-r144".into());
    out.push(line("after:png16m+proof:r".into(), "png16m", r));
    out
}

fn caller_lines() -> Vec<Line> {
    rows::ROWS
        .iter()
        .map(|r| Line {
            id: format!("callers:{}", r.n),
            device: r.device,
            args: r.args.iter().map(|a| (*a).to_owned()).collect(),
            caller: true,
        })
        .collect()
}

/// K4 pair row (brief P6b, item 4): the `tiff32nc` composite.
const K4_PAIR: &str = "k4:pair";

/// K4 rows (brief P6b, item 4): `inkcov`, `ink_cov` — all pages, default resolution;
/// the composite `tiff32nc -r75` is only the pair record.
fn k4_lines() -> Vec<Line> {
    let args = |d: &str, tail: &[&str]| -> Vec<String> {
        let mut v = vec!["-q".to_owned(), format!("-sDEVICE={d}")];
        v.extend(tail.iter().map(|a| (*a).to_owned()));
        v.push("{in}".into());
        v
    };
    let mut out: Vec<Line> = k4::Dev::ALL
        .iter()
        .map(|d| {
            line(
                format!("k4:{}", d.name()),
                d.name(),
                args(d.name(), &["-o", "-"]),
            )
        })
        .collect();
    out.push(line(
        K4_PAIR.into(),
        "tiff32nc",
        args("tiff32nc", &["-r75", "-o", "k%d.tif"]),
    ));
    out
}

/// Composite frames of a side: `k<N>.tif` of the folder by N.
fn k4_files(work: &Path) -> Vec<PathBuf> {
    let mut v: Vec<(u64, PathBuf)> = std::fs::read_dir(work)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = name.strip_prefix('k')?.strip_suffix(".tif")?.parse().ok()?;
            Some((n, e.path()))
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

/// Side page: W × H from the header; pixels if the page is not larger than `k4::BIG` and the
/// composite reads (`gsref::read::tiff_composite`).
type K4Page = Option<(u32, u32, Option<Vec<u8>>)>;

fn k4_read(p: Option<&PathBuf>) -> K4Page {
    let bytes = std::fs::read(p?).ok()?;
    let (w, h) = *check::frames(Kind::Tiff, &bytes)?.first()?;
    let px = (u64::from(w) * u64::from(h) <= k4::BIG)
        .then(|| gsref::read::tiff_composite(&bytes, k4::BIG).ok())
        .flatten()
        .map(|r| r.2);
    Some((w, h, px))
}

/// K4 pair (brief P6b, item 4): both sides `tiff32nc`, per page W × H, per channel the number of
/// non-zero pixels and the sum, classes and `z`; only the pair record is written (the key is
/// SHA-256 of the keys of the sides); without it both sides run again.
fn pair_k4(ctx: &Ctx, job: &Job) -> Result<(), String> {
    let (gs_line, gs_key, our_key) = keys(ctx, job);
    let k = key(&[&gs_key, &our_key]);
    if !ctx.done.lock().expect("keys").insert(k.clone()) {
        return Ok(());
    }
    let n = {
        let mut s = ctx.serial.lock().expect("counter");
        *s += 1;
        *s
    };
    let dir = ctx.root.join(format!("p{n}"));
    let (mut runs, mut files) = (Vec::new(), Vec::new());
    for is_gs in [true, false] {
        let (program, args) = if is_gs {
            (&ctx.gs, subst(&gs_line, &job.abs, &ctx.root))
        } else {
            (&ctx.ours, subst(&job.line.args, &job.abs, &ctx.root))
        };
        let sub = dir.join(if is_gs { "gs" } else { "ours" });
        let v = side(ctx, program, &args, job.line.device, &sub, &job.abs)?;
        runs.push(
            json!({"code": v["code"], "time": v["time"], "ms": v["ms"], "error": v["error"]}),
        );
        files.push(k4_files(&sub.join("w")));
    }
    let side_json = |s: &K4Page| {
        s.as_ref().map(|(w, h, px)| {
            let st = px.as_deref().map(k4::stats);
            json!({"wh": [w, h], "n": st.map(|s| s.0), "s": st.map(|s| s.1)})
        })
    };
    let mut pages = Vec::new();
    for i in 0..files[0].len().max(files[1].len()) {
        let (g, o) = (k4_read(files[0].get(i)), k4_read(files[1].get(i)));
        let mut p = json!({"gs": side_json(&g), "ours": side_json(&o), "cls": null, "z": null});
        if let (Some((w, h, Some(a))), Some((w2, h2, Some(b)))) = (&g, &o)
            && (w, h) == (w2, h2)
        {
            p["cls"] = json!(k4::classes(*w, *h, b, a));
            p["z"] = json!(k4::zero_one(b, a));
        }
        pages.push(p);
    }
    let _ = std::fs::remove_dir_all(&dir);
    let v = json!({"rec": REC, "row": job.line.id, "set": format!("{:?}", ctx.set).to_lowercase(),
        "file": job.file, "device": job.line.device, "caller": false, "jobs": ctx.jobs,
        "side": "pair", "key": k, "engine": ctx.ours_sha, "gs_key": gs_key, "our_key": our_key,
        "gs": runs[0], "ours": runs[1], "pages": pages});
    ctx.tx
        .lock()
        .expect("channel")
        .send(v.to_string())
        .map_err(|e| e.to_string())
}

/// gs row: without own keys (R10).
fn gs_args(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|a| !a.starts_with(OWN))
        .cloned()
        .collect()
}

fn key(parts: &[&str]) -> String {
    hex(gsref::sha256(parts.join("\u{0}").as_bytes()))
}

/// Sample files by name, recursively (item 3).
fn walk(root: &Path, rel: &str, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(root.join(rel)) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(root, &r, out),
            Ok(t) if t.is_file() => out.push(r),
            _ => {}
        }
    }
}

/// Load over a minute (`sysctl -n vm.loadavg`).
fn load() -> f64 {
    Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .find_map(|w| w.parse().ok())
        })
        .unwrap_or(0.0)
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Recorded keys; an unreadable tail of the file is cut off.
fn recorded_keys(out: &Path) -> Result<HashSet<String>, String> {
    let Ok(bytes) = std::fs::read(out) else {
        return Ok(HashSet::new());
    };
    let end = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if end < bytes.len() {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(out)
            .map_err(|e| e.to_string())?;
        f.set_len(end as u64).map_err(|e| e.to_string())?;
        eprintln!("tail of {} bytes cut off", bytes.len() - end);
    }
    Ok(bytes[..end]
        .split(|&b| b == b'\n')
        .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
        .filter_map(|v| v["key"].as_str().map(str::to_owned))
        .collect())
}

struct Ctx {
    gs: PathBuf,
    gs_hash: String,
    ours: PathBuf,
    ours_sha: String,
    root: PathBuf,
    set: Set,
    jobs: usize,
    done: Mutex<HashSet<String>>,
    serial: Mutex<u64>,
    tx: Mutex<mpsc::Sender<String>>,
    /// A launch error in one thread stops all (item 2): nobody takes a new pair.
    stop: AtomicBool,
}

struct Job {
    line: Line,
    file: String,
    abs: PathBuf,
    sha: String,
}

/// Outcome of a side: the fields of the record (item 2).
fn side(
    ctx: &Ctx,
    program: &Path,
    args: &[String],
    device: &str,
    dir: &Path,
    input: &Path,
) -> Result<Value, String> {
    let work = dir.join("w");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let (out, err) = (dir.join("stdout"), dir.join("stderr"));
    let start = Instant::now();
    let mut child = Command::new(program)
        .args(args)
        .current_dir(&work)
        .env_remove("GS_OPTIONS")
        .env_remove("GS_DEVICE")
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out).map_err(|e| e.to_string())?)
        .stderr(std::fs::File::create(&err).map_err(|e| e.to_string())?)
        .spawn()
        .map_err(|e| format!("запуск {}: {e}", program.display()))?;
    let status = gsref::gs::wait(&mut child, start, LIMIT).map_err(|e| e.to_string())?;
    let ms = start.elapsed().as_millis() as u64;
    let (_, kind) =
        check::device_kind(device).ok_or_else(|| format!("{device}: not in the table"))?;
    let mut names: Vec<String> = std::fs::read_dir(&work)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut files = Vec::new();
    let (mut sheets, mut drawn) = (Vec::new(), Vec::new());
    for n in &names {
        let bytes = std::fs::read(work.join(n)).unwrap_or_default();
        if kind == Kind::Pdf {
            let s = check::sheets(&bytes);
            let d = check::drawing(&bytes);
            files.push(json!([n, s.as_ref().map(|s| s.len())]));
            for sh in s.unwrap_or_default() {
                sheets.push(json!([sh.boxes, sh.rotate, sh.unit]));
            }
            drawn.extend(d.unwrap_or_default());
        } else {
            files.push(json!([n, check::frames(kind, &bytes)]));
        }
    }
    let stdout = std::fs::read(&out).unwrap_or_default();
    let stderr = String::from_utf8_lossy(&std::fs::read(&err).unwrap_or_default()).into_owned();
    let text = format!("{}\n{stderr}", String::from_utf8_lossy(&stdout));
    let mut v = json!({
        "code": status.and_then(|s| s.code()),
        "time": status.is_none(),
        "ms": ms,
        "files": files,
        "sheets": sheets,
        "drawn": drawn,
        "lines": coverage_lines(&stdout),
    });
    if kind == Kind::Lines {
        v["cov"] = json!(check::cov(&String::from_utf8_lossy(&stdout)));
    }
    if program == ctx.gs {
        v["errors"] = json!(text.lines().filter(|l| l.contains("Error")).count());
        v["warnings"] = json!(text.lines().filter(|l| l.contains("Warning")).count());
    } else {
        let code = |l: &str| {
            l.strip_prefix("Warning: ")
                .and_then(|r| r.split_once(':'))
                .map(|(c, _)| c.to_owned())
        };
        v["error"] = json!(check::error_line(&stderr, &input.display().to_string()));
        v["warns"] = json!(stderr.lines().filter_map(code).collect::<Vec<_>>());
    }
    Ok(v)
}

fn coverage_lines(out: &[u8]) -> usize {
    String::from_utf8_lossy(out)
        .lines()
        .filter(|l| {
            let w: Vec<&str> = l.split_whitespace().take(4).collect();
            w.len() == 4 && w.iter().all(|x| x.parse::<f64>().is_ok())
        })
        .count()
}

fn subst(args: &[String], abs: &Path, root: &Path) -> Vec<String> {
    let f = abs.display().to_string();
    args.iter()
        .map(|a| {
            a.replace("{in2}", &f)
                .replace("{in3}", &f)
                .replace("{in}", &f)
                .replace("{ps}", &root.join("space.ps").display().to_string())
                .replace("{x3}", &root.join("x3def.ps").display().to_string())
        })
        .collect()
}

/// Keys of the sides of a pair: the gs row, the gs key, our key.
fn keys(ctx: &Ctx, job: &Job) -> (Vec<String>, String, String) {
    let gs_line = gs_args(&job.line.args);
    let gs_key = key(&[
        &gs_line.join("\u{1}"),
        &job.sha,
        &ctx.gs_hash,
        &REC.to_string(),
    ]);
    let our_key = key(&[
        &job.line.args.join("\u{1}"),
        &job.sha,
        &ctx.ours_sha,
        &REC.to_string(),
    ]);
    (gs_line, gs_key, our_key)
}

fn pair(ctx: &Ctx, job: &Job) -> Result<(), String> {
    let (gs_line, gs_key, our_key) = keys(ctx, job);
    let n = {
        let mut s = ctx.serial.lock().expect("counter");
        *s += 1;
        *s
    };
    let dir = ctx.root.join(format!("p{n}"));
    let common = json!({"rec": REC, "row": job.line.id, "set": format!("{:?}", ctx.set).to_lowercase(),
        "file": job.file, "device": job.line.device, "caller": job.line.caller, "jobs": ctx.jobs});
    for (is_gs, k) in [(true, &gs_key), (false, &our_key)] {
        if !ctx.done.lock().expect("keys").insert(k.clone()) {
            continue;
        }
        let (program, args) = if is_gs {
            (&ctx.gs, subst(&gs_line, &job.abs, &ctx.root))
        } else {
            (&ctx.ours, subst(&job.line.args, &job.abs, &ctx.root))
        };
        let sub = dir.join(if is_gs { "gs" } else { "ours" });
        let mut v = side(ctx, program, &args, job.line.device, &sub, &job.abs)?;
        for (k2, x) in common.as_object().expect("object") {
            v[k2] = x.clone();
        }
        v["side"] = json!(if is_gs { "gs" } else { "ours" });
        v["key"] = json!(k);
        if !is_gs {
            v["engine"] = json!(ctx.ours_sha);
            v["gs_key"] = json!(gs_key);
        }
        ctx.tx
            .lock()
            .expect("channel")
            .send(v.to_string())
            .map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Root of the sample: `--corpus` for `--set`, else `corpus-private/<sample>` of the main copy.
fn corpus_root(o: &Opts, set: Set) -> PathBuf {
    o.corpus
        .clone()
        .filter(|_| set == o.set)
        .unwrap_or_else(|| {
            main_copy().join(match set {
                Set::Web => "corpus-private/web",
                Set::Prod => "corpus-private/prod",
            })
        })
}

fn run() -> Result<(), String> {
    let o = opts()?;
    if o.report {
        return report(&o);
    }
    let work = o.work.clone().ok_or("--work <folder> is required")?;
    let gs = PathBuf::from(gsref::manifest::DEFAULT_GS);
    let (manifest, _) = gsref::manifest::verify(&gs).map_err(|e| format!("gs manifest: {e:?}"))?;
    let root = work.join(format!("run-{}", std::process::id()));
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    // Lock: the PID is alive — refusal; dead — its root is deleted.
    let lock = PathBuf::from(format!("{}.lock", o.out.display()));
    if let Ok(text) = std::fs::read_to_string(&lock) {
        let (pid, old) = text.split_once(' ').unwrap_or((text.as_str(), ""));
        if alive(pid.trim()) {
            return Err(format!(
                "{}: the stand {pid} is still running",
                lock.display()
            ));
        }
        if !old.trim().is_empty() {
            let _ = std::fs::remove_dir_all(old.trim());
        }
    }
    if let Some(p) = o.out.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(&lock, format!("{} {}", std::process::id(), root.display()))
        .map_err(|e| e.to_string())?;
    let engine = o
        .engine
        .canonicalize()
        .map_err(|e| format!("{}: {e}", o.engine.display()))?;
    let ours = root.join("ifpdf");
    std::fs::copy(&engine, &ours).map_err(|e| e.to_string())?;
    std::fs::write(root.join("space.ps"), " ").map_err(|e| e.to_string())?;
    std::fs::write(root.join("x3def.ps"), "%!PS\n").map_err(|e| e.to_string())?;
    let done = recorded_keys(&o.out)?;
    let corpus = corpus_root(&o, o.set);
    let mut all = Vec::new();
    walk(&corpus, "", &mut all);
    let mut files = check::select(o.set, &all, o.step);
    eprintln!("sample: {} of {}", files.len(), all.len());
    if let Some(n) = o.limit {
        files.truncate(n);
    }
    let mut lines = Vec::new();
    let want = |r: &str| o.rows == "all" || o.rows == r;
    if want("own") {
        lines.extend(own_lines());
    }
    if want("callers") {
        lines.extend(caller_lines());
    }
    // K4 only on the public corpus (brief P6b, item 3).
    if want("k4") && o.set == Set::Web {
        lines.extend(k4_lines());
    }
    let mut jobs = Vec::new();
    let mut long = 0;
    for f in &files {
        let abs = corpus.join(f);
        let bytes = std::fs::read(&abs).map_err(|e| format!("{}: {e}", abs.display()))?;
        let sha = hex(gsref::sha256(&bytes));
        let pages = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .map(|d| d.page_count())
        .unwrap_or(0);
        let name = match o.set {
            Set::Web => f.clone(),
            Set::Prod => f
                .rsplit('/')
                .next()
                .unwrap_or(f)
                .trim_end_matches(".pdf")
                .to_owned(),
        };
        for l in &lines {
            if l.caller && !(1..=5).contains(&pages) {
                long += 1;
                continue;
            }
            jobs.push(Job {
                line: l.clone(),
                file: name.clone(),
                abs: abs.clone(),
                sha: sha.clone(),
            });
        }
    }
    eprintln!(
        "pairs: {}; caller rows are not run (> 5 pages or unreadable): {long}",
        jobs.len()
    );
    let (tx, rx) = mpsc::channel::<String>();
    let out_path = o.out.clone();
    let writer = std::thread::spawn(move || -> Result<usize, String> {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&out_path)
            .map_err(|e| e.to_string())?;
        let mut n = 0;
        for l in rx {
            f.write_all(format!("{l}\n").as_bytes())
                .map_err(|e| e.to_string())?;
            n += 1;
        }
        Ok(n)
    });
    let ctx = Arc::new(Ctx {
        gs,
        gs_hash: hex(manifest.hash()),
        ours_sha: sha_file(&ours)?,
        ours,
        root: root.clone(),
        set: o.set,
        jobs: o.jobs,
        done: Mutex::new(done),
        serial: Mutex::new(0),
        tx: Mutex::new(tx),
        stop: AtomicBool::new(false),
    });
    let queue = Arc::new(Mutex::new(jobs.into_iter()));
    let started = Instant::now();
    let workers: Vec<_> = (0..o.jobs.max(1))
        .map(|_| {
            let (ctx, queue) = (ctx.clone(), queue.clone());
            std::thread::spawn(move || -> Result<(), String> {
                loop {
                    while load() > LOAD && !ctx.stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_secs(30));
                    }
                    if ctx.stop.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    let Some(job) = queue.lock().expect("queue").next() else {
                        return Ok(());
                    };
                    let done = if job.line.id == K4_PAIR {
                        pair_k4(&ctx, &job)
                    } else {
                        pair(&ctx, &job)
                    };
                    if let Err(e) = done {
                        ctx.stop.store(true, Ordering::SeqCst);
                        return Err(e);
                    }
                }
            })
        })
        .collect();
    let mut failed = None;
    for w in workers {
        if let Err(e) = w
            .join()
            .map_err(|_| "thread failed".to_owned())
            .and_then(|r| r)
        {
            failed.get_or_insert(e);
        }
    }
    drop(ctx);
    let written = writer.join().map_err(|_| "the writer failed")??;
    eprintln!(
        "records: {written}; wall {:.0} s",
        started.elapsed().as_secs_f64()
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(&lock);
    failed.map_or(Ok(()), Err)
}

/// Records of the current [`REC`] by key (the last).
fn load_records(out: &Path) -> Result<HashMap<String, Value>, String> {
    let f = std::fs::File::open(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut m = HashMap::new();
    for l in std::io::BufReader::new(f).lines() {
        let l = l.map_err(|e| e.to_string())?;
        if let Ok(v) = serde_json::from_str::<Value>(&l)
            && v["rec"] == json!(REC)
            && let Some(k) = v["key"].as_str()
        {
            m.insert(k.to_owned(), v);
        }
    }
    Ok(m)
}

fn gave_output(v: &Value) -> bool {
    v["code"] == json!(0)
        && match v["device"].as_str().unwrap_or("") {
            "inkcov" | "ink_cov" => v["lines"].as_u64().unwrap_or(0) > 0,
            "nullpage" => true,
            "pdfwrite" => v["drawn"]
                .as_array()
                .is_some_and(|d| d.iter().any(|x| x == true)),
            _ => v["files"].as_array().is_some_and(|f| !f.is_empty()),
        }
}

/// The K11 column 'render not ready / limit' (`check::render_gap`; coordinator decision,
/// `stop.md` P6a, the second): not 'a', not 'b' and not 'red'.
const GAP: &str = "не готово рендера / предел";

/// Output files of a side's record for `check::spots_over_ten`.
fn outs(v: &Value) -> Vec<check::Out> {
    v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            (
                f[0].as_str().unwrap_or("").to_owned(),
                serde_json::from_value(f[1].clone()).ok().flatten(),
            )
        })
        .collect()
}

/// Divergence class when both are code 0 (item 5) or `None`; `a` is our record, `b` is gs's.
fn diverge(a: &Value, b: &Value) -> Option<&'static str> {
    let names = |v: &Value| -> Vec<Value> {
        v["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| f[0].clone())
            .collect()
    };
    if names(a) != names(b) {
        if check::spots_over_ten(&outs(b), &outs(a)) {
            return Some(SPOTS);
        }
        return Some(if names(a).len() != names(b).len() {
            "число файлов"
        } else {
            "имена"
        });
    }
    for (x, y) in a["files"]
        .as_array()
        .into_iter()
        .flatten()
        .zip(b["files"].as_array().into_iter().flatten())
    {
        let (fx, fy) = (&x[1], &y[1]);
        // `pdfwrite`: the second field is the number of pages of the file.
        if fx.is_number() || fy.is_number() {
            if fx != fy {
                return Some("страницы");
            }
            continue;
        }
        if fx.as_array().map(Vec::len) != fy.as_array().map(Vec::len) {
            return Some("число кадров");
        }
        if fx != fy {
            return Some("размер");
        }
    }
    let sheets = |v: &Value| -> Vec<Sheet> {
        v["sheets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                Some(Sheet {
                    boxes: serde_json::from_value(s[0].clone()).ok()?,
                    rotate: s[1].as_u64()? as u16,
                    unit: s[2].as_f64()?,
                })
            })
            .collect()
    };
    let (sa, sb) = (sheets(a), sheets(b));
    if sa.len() != sb.len() {
        return Some("страницы");
    }
    if sa.iter().zip(&sb).any(|(x, y)| !x.near(y)) {
        let row = a["row"].as_str().unwrap_or("");
        return Some(check::rotation(&sa, &sb, explicit_rotate(row)).unwrap_or("боксы"));
    }
    (a["lines"] != b["lines"]).then_some("строки")
}

/// The `row` line has `-dAutoRotatePages` (coordinator decision 4: the class
/// `check::ROT_AUTO` only without the key).
fn explicit_rotate(row: &str) -> bool {
    static LINES: std::sync::OnceLock<Vec<Line>> = std::sync::OnceLock::new();
    LINES
        .get_or_init(|| {
            let mut l = own_lines();
            l.extend(caller_lines());
            l
        })
        .iter()
        .find(|l| l.id == row)
        .is_some_and(|l| l.args.iter().any(|a| a.contains("AutoRotatePages")))
}

/// Cause of our code 1 (K6).
fn reason(code: &str) -> &'static str {
    match code {
        c if c.contains("encrypt") => "шифрование",
        "render.not_ready" => "«не готово» рендера",
        "device.not_ready" => "RGB и серые без ключа",
        "device.unsupported" => "устройство не поддержано",
        c if c.ends_with("limit") || c.contains(".limit") => "предел",
        c if c.starts_with("switch.") || c.starts_with("postscript.") => "ключ",
        c if c.starts_with("output.") => "шаблон вывода",
        c if c.starts_with("pages.") => "страницы",
        c if c.starts_with("pdf.") || c.starts_with("input.") || c.starts_with("read.") => "чтение",
        _ => "прочее",
    }
}

/// Codes of the 'Expectation' column of a caller row (`rows::Row::codes`); empty: only (a).
fn column(row: &str) -> &'static [&'static str] {
    row.strip_prefix("callers:")
        .and_then(|n| rows::ROWS.iter().find(|r| r.n == n))
        .map_or(&[], |r| r.codes)
}

fn median(v: &mut [u64]) -> u64 {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

/// Code of the `error` record (`Error: <code>: …`); empty: no line.
fn err_code(v: &Value) -> &str {
    v["error"]
        .as_str()
        .and_then(|e| e.strip_prefix("Error: "))
        .and_then(|r| r.split_once(':'))
        .map_or("", |(c, _)| c)
}

/// Causes of the pair of the [`GAP`] column from the record (brief P6b, items 2, 8): for
/// `render.not_ready` the pairs [task, feature] (`check::not_ready_causes`), for other codes
/// `check::detail`.
fn gap_causes(code: &str, v: &Value) -> Vec<String> {
    let error = v["error"].as_str().unwrap_or("");
    if code == "render.not_ready" {
        return check::not_ready_causes(error).map_or_else(
            || vec!["не читается".to_owned()],
            // A group with kinds only prints them: its feature is "(<kinds>)".
            |c| c.iter().map(|(t, n)| format!("{t}: {n}")).collect(),
        );
    }
    vec![check::detail(error)]
}

/// K4 row (brief P6b, item 4): not part of K6 and K11.
fn is_k4(v: &Value) -> bool {
    v["row"].as_str().is_some_and(|r| r.starts_with("k4:"))
}

fn report(o: &Opts) -> Result<(), String> {
    let sha = sha_file(&o.engine)?;
    let k4_sha = o.k4_engine.clone().unwrap_or_else(|| sha.clone());
    let recs = load_records(&o.out)?;
    // Order is by record key: the examples and lists of the report do not depend on the hash table.
    let mut ours: Vec<(&String, &Value)> = recs
        .iter()
        .filter(|(_, v)| v["side"] == "ours" && v["engine"] == json!(sha) && !is_k4(v))
        .collect();
    ours.sort_by_key(|(k, _)| *k);
    println!(
        "Report of the P6b stand (REC {REC}): our SHA {sha}, records {} (ours of this SHA outside K4 {})",
        recs.len(),
        ours.len()
    );
    for set in ["web", "prod"] {
        let mut den = 0;
        let mut gaps: Vec<(&str, String, String, &Value)> = Vec::new();
        let mut reader: Vec<(&str, String, String, &Value)> = Vec::new();
        let mut crashes = Vec::new();
        let mut ones: BTreeMap<&str, (usize, BTreeMap<String, usize>)> = BTreeMap::new();
        let (mut crash, mut time, mut zero, mut gs_none) = (0, 0, 0, 0);
        let mut classes: BTreeMap<&str, (usize, String)> = BTreeMap::new();
        let mut k11: BTreeMap<&str, usize> = BTreeMap::new();
        let mut k11_none: BTreeMap<String, usize> = BTreeMap::new();
        let (mut all_crash, mut all_time) = (0, 0);
        let mut red = Vec::new();
        let mut times: BTreeMap<String, (Vec<u64>, Vec<u64>)> = BTreeMap::new();
        let mut pairs = 0;
        let mut jobs = std::collections::BTreeSet::new();
        for (_, v) in ours.iter().filter(|(_, v)| v["set"] == set) {
            let Some(g) = v["gs_key"].as_str().and_then(|k| recs.get(k)) else {
                continue;
            };
            pairs += 1;
            jobs.insert(v["jobs"].as_u64().unwrap_or(0));
            let gave = gave_output(g);
            let code = v["code"].as_i64();
            let err = err_code(v);
            let timed_out = v["time"] == true;
            let crashed = !matches!(code, Some(0 | 1)) && !timed_out;
            all_crash += usize::from(crashed);
            if crashed {
                crashes.push(format!(
                    "{} × {}",
                    v["row"].as_str().unwrap_or(""),
                    v["file"].as_str().unwrap_or("")
                ));
            }
            all_time += usize::from(timed_out);
            let label = format!(
                "{} × {}",
                v["row"].as_str().unwrap_or(""),
                v["file"].as_str().unwrap_or("")
            );
            let div = (code == Some(0) && g["code"] == json!(0))
                .then(|| diverge(v, g))
                .flatten();
            if let Some(c) = div {
                let e = classes.entry(c).or_insert((0, label.clone()));
                e.0 += 1;
            }
            if code == Some(0) && g["code"] == json!(0) {
                let t = times
                    .entry(v["device"].as_str().unwrap_or("").to_owned())
                    .or_default();
                t.0.push(v["ms"].as_u64().unwrap_or(0));
                t.1.push(g["ms"].as_u64().unwrap_or(0));
            }
            if v["caller"] == true {
                // The 'Expectation' column (brief item 6, A-6): code 1 only with a row code.
                let row = v["row"].as_str().unwrap_or("");
                let outcome = match check::outcome(gave, code, timed_out, err, column(row), div) {
                    K11::Same => "а",
                    K11::Refused => "б",
                    K11::GsNone => "в",
                    K11::Spots => SPOTS,
                    K11::Rotation => check::ROTATION,
                    K11::RotateInput => check::ROTATE_INPUT,
                    K11::Reader(c) => {
                        reader.push((
                            c,
                            row.to_owned(),
                            v["file"].as_str().unwrap_or("").to_owned(),
                            v,
                        ));
                        check::READER
                    }
                    K11::Gap(c) => {
                        gaps.push((
                            c,
                            row.to_owned(),
                            v["file"].as_str().unwrap_or("").to_owned(),
                            v,
                        ));
                        GAP
                    }
                    K11::Red => "красное",
                };
                if outcome == "в" {
                    let ours_out = match code {
                        Some(0) => "0".to_owned(),
                        Some(1) => format!("1 {err}"),
                        _ => "время".to_owned(),
                    };
                    *k11_none.entry(ours_out).or_default() += 1;
                }
                *k11.entry(outcome).or_default() += 1;
                if outcome == "красное" {
                    red.push(format!("{label}: код {code:?}, {err}, {div:?}"));
                }
            }
            if !gave {
                gs_none += 1;
                continue;
            }
            den += 1;
            match code {
                Some(0) => zero += 1,
                Some(1) => {
                    let e = ones.entry(reason(err)).or_default();
                    e.0 += 1;
                    *e.1.entry(err.to_owned()).or_default() += 1;
                }
                _ if v["time"] == true => time += 1,
                _ => crash += 1,
            }
        }
        if pairs == 0 {
            continue;
        }
        let one: usize = ones.values().map(|x| x.0).sum();
        println!("\n## {set}: pairs {pairs}; gs gave an output {den}, did not give {gs_none}");
        println!(
            "K6: our code 1 — {one} of {den} ({:.1} %); code 0 — {zero}; crashes — {crash}; time — {time}",
            100.0 * one as f64 / den.max(1) as f64
        );
        println!("All pairs: crashes — {all_crash}; time — {all_time}");
        for c in &crashes {
            println!("  crash: {c}");
        }
        for (r, (n, codes)) in &ones {
            let c: Vec<String> = codes.iter().map(|(k, v)| format!("{k} {v}")).collect();
            println!("  {r}: {n} ({})", c.join(", "));
        }
        println!("Both code 0, divergences by class:");
        for (c, (n, ex)) in &classes {
            println!("  {c}: {n}, example {ex}");
        }
        println!("K11 (callers): {k11:?}");
        println!("K11 (v), our outcome: {k11_none:?}");
        for r in &red {
            println!("  red: {r}");
        }
        for (graph, list) in [(GAP, &gaps), (check::READER, &reader)] {
            println!("K11, column '{graph}': {} pairs", list.len());
            let mut by: BTreeMap<(&str, String), BTreeMap<&str, Vec<&str>>> = BTreeMap::new();
            for (c, row, file, v) in list {
                for cause in gap_causes(c, v) {
                    by.entry((c, cause))
                        .or_default()
                        .entry(file)
                        .or_default()
                        .push(row.strip_prefix("callers:").unwrap_or(row));
                }
            }
            for ((c, cause), files) in &by {
                let n: usize = files.values().map(Vec::len).sum();
                println!("  {c}, {cause}: {n} pairs, {} files", files.len());
                for (f, rows) in files {
                    let mut rows = rows.clone();
                    rows.sort_by_key(|r| (r.parse::<u32>().unwrap_or(u32::MAX), *r));
                    println!("    {f} (lines {})", rows.join(", "));
                }
            }
        }
        println!("Time, median ms (ours / gs, --jobs {jobs:?}):");
        for (d, (a, b)) in &mut times {
            println!("  {d}: {} / {}", median(a), median(b));
        }
    }
    k4_report(&recs, &k4_sha);
    Ok(())
}

/// A number in 10⁻⁵ as a decimal string.
fn fx(v: i64) -> String {
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    format!("{sign}{}.{:05}", a / 100_000, a % 100_000)
}

/// Page side of the pair record.
fn k4_side(v: &Value) -> Option<k4::Side> {
    let arr = |x: &Value| -> Option<[u64; 4]> { serde_json::from_value(x.clone()).ok() };
    Some(k4::Side {
        w: u32::try_from(v["wh"][0].as_u64()?).ok()?,
        h: u32::try_from(v["wh"][1].as_u64()?).ok()?,
        stats: arr(&v["n"]).zip(arr(&v["s"])),
    })
}

/// The side gave code 0 without 'time'.
fn ran(v: &Value) -> bool {
    v["code"] == json!(0) && v["time"] != true
}

/// K4 totals of the set and the device.
#[derive(Default)]
struct K4Acc {
    pages: BTreeMap<&'static str, usize>,
    slack: usize,
    files_pages: usize,
    deltas: Vec<u64>,
    outside: Vec<String>,
    ours_off: Vec<String>,
    top: Vec<(u64, String)>,
    over: usize,
}

/// K4 (brief P6b, items 4–6): the pair records with SHA `sha` and the `inkcov`, `ink_cov` records
/// of the same (`set`, `file`, `engine`).
fn k4_report(recs: &HashMap<String, Value>, sha: &str) {
    let mut devs: HashMap<(&str, &str, &str), &Value> = HashMap::new();
    for v in recs
        .values()
        .filter(|v| v["side"] == "ours" && is_k4(v) && v["engine"] == json!(sha))
    {
        if let (Some(s), Some(f), Some(r)) =
            (v["set"].as_str(), v["file"].as_str(), v["row"].as_str())
        {
            devs.insert((s, f, r), v);
        }
    }
    let mut pairs: Vec<(&String, &Value)> = recs
        .iter()
        .filter(|(_, v)| v["side"] == "pair" && v["engine"] == json!(sha))
        .collect();
    pairs.sort_by_key(|(k, _)| *k);
    println!("\n## K4: SHA {sha}, pair records {}", pairs.len());
    let mut acc: BTreeMap<(String, k4::Dev), K4Acc> = BTreeMap::new();
    for (_, p) in &pairs {
        let set = p["set"].as_str().unwrap_or("");
        let file = p["file"].as_str().unwrap_or("");
        let pages = p["pages"].as_array().map_or(&[][..], Vec::as_slice);
        for dev in k4::Dev::ALL {
            let a = acc.entry((set.to_owned(), dev)).or_default();
            let row = format!("k4:{}", dev.name());
            let o = devs.get(&(set, file, row.as_str())).copied();
            let g = o
                .and_then(|o| o["gs_key"].as_str())
                .and_then(|k| recs.get(k));
            let (Some(o), Some(g)) = (o, g) else {
                *a.pages.entry("нет пары").or_default() += pages.len().max(1);
                continue;
            };
            if ![&p["gs"], &p["ours"], o, g].iter().all(|v| ran(v)) {
                *a.pages.entry("нет пары").or_default() += pages.len().max(1);
                continue;
            }
            let covs = |v: &Value| -> Vec<[i64; 4]> {
                serde_json::from_value(v["cov"].clone()).unwrap_or_default()
            };
            let (gc, oc) = (covs(g), covs(o));
            let gf = pages.iter().filter(|x| !x["gs"].is_null()).count();
            let of = pages.iter().filter(|x| !x["ours"].is_null()).count();
            if k4::pages_differ(gf, of, gc.len(), oc.len()) {
                a.files_pages += 1;
                continue;
            }
            let mut file_max = 0;
            for (i, pg) in pages.iter().enumerate() {
                let (Some(gs), Some(os)) = (k4_side(&pg["gs"]), k4_side(&pg["ours"])) else {
                    *a.pages.entry("нет пары").or_default() += 1;
                    continue;
                };
                let cls: Option<k4::Classes> = serde_json::from_value(pg["cls"].clone()).ok();
                let z: Option<[u64; 4]> = serde_json::from_value(pg["z"].clone()).ok();
                let out = k4::page(dev, &gs, &os, gc[i], oc[i], cls.as_ref(), z.as_ref());
                *a.pages.entry(out.label()).or_default() += 1;
                let d: [i64; 4] = std::array::from_fn(|c| oc[i][c] - gc[i][c]);
                let m = d.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
                let at = format!("{file} стр. {}", i + 1);
                let col = |j: usize| cls.map(|c| c.map(|x| x[j]));
                match out {
                    k4::Page::Within { slack } => a.slack += usize::from(slack),
                    k4::Page::Outside => a.outside.push(format!(
                        "{at}: Δ {}, k {:?}, real {:?}",
                        d.map(fx).join(" "),
                        col(1),
                        col(2)
                    )),
                    k4::Page::OurFormula => a.ours_off.push(at.clone()),
                    _ => {}
                }
                if matches!(out, k4::Page::Within { .. } | k4::Page::Outside) {
                    a.deltas.push(m);
                    file_max = file_max.max(m);
                    a.top
                        .push((m, format!("{at} ({}): real {:?}", out.label(), col(2))));
                }
            }
            let lim = match dev {
                k4::Dev::Share => 5_000,
                k4::Dev::Tone => 100_000,
            };
            a.over += usize::from(file_max > lim);
        }
    }
    for ((set, dev), a) in &mut acc {
        a.deltas.sort_unstable();
        let med = a.deltas.get(a.deltas.len() / 2).copied().unwrap_or(0);
        let max = a.deltas.last().copied().unwrap_or(0);
        let (slack, lim) = match dev {
            k4::Dev::Share => ("z", 5_000),
            k4::Dev::Tone => ("1/255", 100_000),
        };
        println!(
            "K4 {set} {}: pages {:?}; of 'within tolerance' only with {slack} — {}; 'pages' files — {}; |Δ| median {}, largest {}; files with |Δ| > {} — {}",
            dev.name(),
            a.pages,
            a.slack,
            a.files_pages,
            fx(med as i64),
            fx(max as i64),
            fx(lim),
            a.over
        );
        println!(
            "  formula check, mismatches on our side (gate): {}",
            a.ours_off.len()
        );
        for x in &a.ours_off {
            println!("    {x}");
        }
        for x in &a.outside {
            println!("  outside tolerance: {x}");
        }
        a.top
            .sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.1.cmp(&y.1)));
        for (m, x) in a.top.iter().take(10) {
            println!("  |Δ| {}: {x}", fx(*m as i64));
        }
    }
}
