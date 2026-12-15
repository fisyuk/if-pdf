//! The transfer stand (briefs S1-33, S1-35): the page transfer on the corpus and its bombs. Only
//! numbers leave the corpus; files go by keys: `gsref-inputs` — the hash name, `prod` — `prod-N`,
//! `b2` and `web` — the number. The kinds 'form', 'repeat', 'sheet' and their bombs drove the
//! transfer of pages as forms, which moved to ifPDF Edit (S1-211).
//!
//! Lines go to `<folder>/<s133|s135>/<kind>.csv`, the first field is the SHA of the code. The
//! finished files of the same SHA are skipped, a torn line is dropped, the lines of another SHA move
//! the former CSV to `<kind>.<sha>.csv`. The lock `stand.lock` — the pid and the start time.
//! `transfer_stand <kind> <set> sample` — only the files of the gs sample (A10, the second run);
//! the lines are written to `<kind>-sample.csv`.
//!
//! `--out <folder>` is required (S1-82) except for `bombs` and `why`; it may stand anywhere in the
//! line. Without it or without its value — the usage line and exit code 2, nothing written.
//! S1-33 kinds write into `<folder>/s133`, S1-35 kinds into `<folder>/s135`; `stand.lock` and the
//! gs work folders lie inside them, as before. The corpus is `corpus-private` of the main checkout:
//! run from inside a checkout of the repository. The former layout — `--out <main
//! checkout>/corpus-private`.
//!
//! S1-33 part 2: `transfer_stand composes <gsref|web|prod>` — the time of the `Composes` flag for
//! page 1 (A11); `transfer_stand bombs 5` — the same flag on 1000 pages.
//!
//! S1-35 (A6): `transfer_stand <page|twice|merge> <gsref|web|pdf|prod>` — a transfer page by page;
//! the lines in `<folder>/s135/<kind>.csv` (`prod` — the top level, `b2`, `b3`, `b4`; `pdf` —
//! `pdf/qpdf` and `pdf/hayro`). `transfer_stand bombs <15|20>` — the bombs A7.
//!
//! S1-63 (P-TM): merging the output intents of the inputs and the form fields when pages are
//! transferred are product steps; their bombs (7, 10, 13, 16–19, 21, 22) are in the product's build
//! stand; for the kinds `page`, `twice`, `merge` the field columns are empty.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::OnceLock;
use std::time::Instant;

use ifpdf_cos::testing::flat;
use ifpdf_model::{
    Body, Bytes, Dict, Document, Limits, ObjId, Object, Report, SaveOptions, Transfer, Version,
    Warning,
};
use ifpdf_render::{Composes, Options, Plates, Samples};

/// Usage line (S1-82: `--out` is required except for `bombs` and `why`).
const USAGE: &str = "usage: transfer_stand <page|twice|merge|composes> \
     <gsref|web|pdf|prod> [sample] --out <folder> | bombs <1…22>";
/// Output folder from `--out` (S1-82).
static OUT_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Corpus (S1-82): `corpus-private` of the main checkout.
fn corpus() -> PathBuf {
    match gsref::cli::main_checkout() {
        Ok(main) => main.join("corpus-private"),
        Err(error) => {
            eprintln!("main checkout: {error}");
            std::process::exit(2);
        }
    }
}

/// `<out>/s133`: S1-33 views, `stand.lock`, gs work folder.
fn out133() -> PathBuf {
    OUT_ROOT.get().expect("--out").join("s133")
}

/// `<out>/s135`: S1-35 views, their gs work folder.
fn out135() -> PathBuf {
    OUT_ROOT.get().expect("--out").join("s135")
}
const GS: &str = "/opt/homebrew/bin/gs";
const PPI: u32 = 36;
const V17: Version = Version { major: 1, minor: 7 };

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(at) = args.iter().position(|arg| arg == "--out") {
        let Some(folder) = args.get(at + 1).map(PathBuf::from) else {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        };
        args.drain(at..=at + 1);
        let _ = OUT_ROOT.set(folder);
    }
    let (Some(view), Some(set)) = (args.first(), args.get(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if view == "bombs" {
        // The third word `build` — only build the source: the base of the memory peak.
        BUILD_ONLY.with(|b| b.set(args.get(2).is_some_and(|a| a == "build")));
        return bomb(set);
    }
    if view == "why" {
        // A breakdown of the refusals of the kind 'page' (A6): `transfer_stand why <set> <key>…` —
        // the code and the text of the error of `pages` (object numbers, without the names and data
        // of the file).
        let files = list135(set);
        for pair in files.windows(2) {
            let key = format!("{}+{}", pair[0].0, pair[1].0);
            if !args[2..].contains(&key) {
                continue;
            }
            let (a, b) = (
                std::fs::read(&pair[0].1).unwrap_or_default(),
                std::fs::read(&pair[1].1).unwrap_or_default(),
            );
            let text = match (open(&a), open(&b)) {
                (Ok(sa), Ok(sb)) => {
                    let mut target = Document::new(V17, &Limits::default()).expect("document");
                    let all_a: Vec<usize> = (1..=sa.page_count()).collect();
                    let all_b: Vec<usize> = (1..=sb.page_count()).collect();
                    match Transfer::new(&sa)
                        .pages(&mut target, &all_a, 1)
                        .and_then(|_| {
                            Transfer::new(&sb).pages(&mut target, &all_b, all_a.len() + 1)
                        }) {
                        Ok(_) => "успех".to_string(),
                        Err(error) => format!("{}: {}", error.code(), error.message),
                    }
                }
                _ => "open".to_string(),
            };
            println!("{key}: {text}");
        }
        for (key, file) in files {
            if !args[2..].contains(&key) {
                continue;
            }
            let bytes = std::fs::read(&file).unwrap_or_default();
            let text = match open(&bytes) {
                Err(error) => format!("open {}", error.code()),
                Ok(source) => match pages_all(&source) {
                    Ok(_) => "успех".to_string(),
                    Err(error) => format!("{}: {}", error.code(), error.message),
                },
            };
            println!("{key}: {text}");
        }
        return ExitCode::SUCCESS;
    }
    if OUT_ROOT.get().is_none() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let sample_only = args.get(2).is_some_and(|a| a == "sample");
    let sha = match sha() {
        Ok(sha) => sha,
        Err(text) => {
            eprintln!("{text}");
            return ExitCode::from(2);
        }
    };
    let _lock = match Lock::take() {
        Ok(lock) => lock,
        Err(text) => {
            eprintln!("{text}");
            return ExitCode::from(1);
        }
    };
    // The S1-35 kinds — their own list of sets and their own folder (A6); the former ones — as in
    // S1-33 (A9).
    let pages_view = matches!(view.as_str(), "page" | "twice" | "merge");
    let files = if pages_view { list135(set) } else { list(set) };
    let name = if sample_only {
        format!("{view}-sample.csv")
    } else {
        format!("{view}.csv")
    };
    let dir = if pages_view { out135() } else { out133() };
    std::fs::create_dir_all(&dir).expect("stand folder");
    let path = dir.join(name);
    let done = resume(&path, &sha);
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("CSV");
    let started = Instant::now();
    match view.as_str() {
        "page" | "twice" => {
            for (index, (key, file)) in files.iter().enumerate() {
                let sampled = view == "page" && gs_sample(set, index);
                if done.contains(key) || (sample_only && !sampled) {
                    continue;
                }
                let bytes = std::fs::read(file).unwrap_or_default();
                let row = if view == "page" {
                    page_row(&bytes, sampled)
                } else {
                    twice_row(&bytes)
                };
                out.write_all(format!("{sha},{view},{set},{key},{row}\n").as_bytes())
                    .expect("CSV");
                out.flush().expect("CSV");
            }
        }
        "merge" => {
            for pair in files.windows(2) {
                let [(key_a, file_a), (key_b, file_b)] = pair else {
                    continue;
                };
                let key = format!("{key_a}+{key_b}");
                if done.contains(&key) || sample_only {
                    continue;
                }
                let a = std::fs::read(file_a).unwrap_or_default();
                let b = std::fs::read(file_b).unwrap_or_default();
                let row = merge_row(&a, &b);
                out.write_all(format!("{sha},{view},{set},{key},{row}\n").as_bytes())
                    .expect("CSV");
                out.flush().expect("CSV");
            }
        }
        "composes" => {
            for (key, file) in &files {
                if done.contains(key) {
                    continue;
                }
                let bytes = std::fs::read(file).unwrap_or_default();
                let row = composes_row(&bytes);
                out.write_all(format!("{sha},{view},{set},{key},{row}\n").as_bytes())
                    .expect("CSV");
                out.flush().expect("CSV");
            }
        }
        _ => {
            eprintln!("kind {view}?");
            return ExitCode::from(2);
        }
    }
    eprintln!("{view} {set}: {:.1} s", started.elapsed().as_secs_f64());
    ExitCode::SUCCESS
}

/// gs — `prod` and `b2` entirely, every 10th file of `gsref-inputs` and `web`.
fn gs_sample(set: &str, index: usize) -> bool {
    set == "prod" || index.is_multiple_of(10)
}

/// The SHA of the code; a working tree with edits — a refusal.
fn sha() -> Result<String, String> {
    let dirty = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .output()
        .map_err(|e| e.to_string())?;
    if !dirty.stdout.is_empty() {
        return Err("working tree with edits: the stand does not start".into());
    }
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_string())
}

/// The lock: the pid and the start time of the process.
struct Lock(PathBuf);

fn lstart(pid: &str) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "lstart=", "-p", pid])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

impl Lock {
    fn take() -> Result<Lock, String> {
        let out = out133();
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let path = out.join("stand.lock");
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Some((pid, start)) = text.trim().split_once(' ')
            && lstart(pid).as_deref() == Some(start)
        {
            return Err(format!("the stand is already running: {pid}"));
        }
        let pid = std::process::id().to_string();
        let start = lstart(&pid).unwrap_or_default();
        std::fs::write(&path, format!("{pid} {start}\n")).map_err(|e| e.to_string())?;
        Ok(Lock(path))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The finished keys of this SHA; the lines of another SHA — the former CSV under its own SHA.
fn resume(path: &Path, sha: &str) -> BTreeSet<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeSet::new();
    };
    let complete = text.rfind('\n').map_or("", |end| &text[..=end]);
    if let Some(first) = complete.lines().next()
        && !first.starts_with(sha)
    {
        let old = first.split(',').next().unwrap_or("old");
        let _ = std::fs::rename(path, path.with_extension(format!("{old}.csv")));
        return BTreeSet::new();
    }
    if complete.len() != text.len() {
        let _ = std::fs::write(path, complete);
    }
    complete
        .lines()
        .filter_map(|line| line.split(',').nth(3).map(str::to_string))
        .collect()
}

fn pdfs(dir: &Path, deep: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if deep {
                    stack.push(path);
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// The list of the set with keys.
fn list(set: &str) -> Vec<(String, PathBuf)> {
    let root = corpus();
    match set {
        "gsref" => pdfs(&root.join("gsref-inputs"), true)
            .into_iter()
            .map(|path| {
                let key = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (key, path)
            })
            .collect(),
        "web" => pdfs(&root.join("web"), true)
            .into_iter()
            .enumerate()
            .map(|(k, path)| (format!("web-{}", k + 1), path))
            .collect(),
        "prod" => {
            let mut files: Vec<(String, PathBuf)> = pdfs(&root.join("prod"), false)
                .into_iter()
                .enumerate()
                .map(|(k, path)| (format!("prod-{}", k + 1), path))
                .collect();
            files.extend(
                pdfs(&root.join("prod/b2"), false)
                    .into_iter()
                    .enumerate()
                    .map(|(k, path)| (format!("b2-{}", k + 1), path)),
            );
            files
        }
        _ => Vec::new(),
    }
}

fn open(bytes: &[u8]) -> Result<Document, ifpdf_model::Error> {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default())
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    hasher.write(bytes);
    format!("{:016x}", hasher.finish())
}

/// The plates: the size and the samples by colourant name.
struct Raster {
    width: u32,
    height: u32,
    planes: BTreeMap<Vec<u8>, Vec<u32>>,
}

fn own_raster(plates: &Plates) -> Raster {
    let planes = plates
        .planes
        .iter()
        .map(|plane| {
            let samples = match &plane.samples {
                Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
                Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
            };
            (plane.name.as_bytes().to_vec(), samples)
        })
        .collect();
    Raster {
        width: plates.width,
        height: plates.height,
        planes,
    }
}

/// gs `tiffsep -r36` in the folder `dir`: `printed` — `-dPrinted`, else `-dPrinted=false`.
fn gs_with(dir: &Path, bytes: &[u8], page: usize, crop: bool, printed: bool) -> Option<Raster> {
    let dir = dir.to_path_buf();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).ok()?;
    let input = dir.join("in.pdf");
    std::fs::write(&input, bytes).ok()?;
    let mut command = Command::new(GS);
    command.args([
        "-q",
        "-dNOPAUSE",
        "-dBATCH",
        "-dSAFER",
        if printed {
            "-dPrinted"
        } else {
            "-dPrinted=false"
        },
        // A sheet collects the spot colourants of ten files: by default tiffsep keeps 10 spot
        // colourants, the rest it moves to CMYK (FACTS, measurement S1-13); 60 is the largest.
        "-dMaxSpots=60",
        "-sDEVICE=tiffsep",
        "-sCompression=none",
    ]);
    command.arg(format!("-r{PPI}"));
    command
        .arg(format!("-dFirstPage={page}"))
        .arg(format!("-dLastPage={page}"));
    if crop {
        command.arg("-dUseCropBox");
    }
    command.arg(format!("-sOutputFile={}", dir.join("p.tif").display()));
    command.arg(&input);
    let status = command.output().ok()?;
    if !status.status.success() {
        return None;
    }
    let mut planes = BTreeMap::new();
    let (mut width, mut height) = (0, 0);
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Some(name) = file
            .strip_prefix("p(")
            .and_then(|rest| rest.strip_suffix(").tif"))
        else {
            continue;
        };
        let data = std::fs::read(entry.path()).ok()?;
        let gray = gsref::read::tiff(&data, 1 << 28).ok()?;
        width = gray.width;
        height = gray.height;
        let samples = match gray.ink {
            gsref::Samples::U8(v) => v.into_iter().map(u32::from).collect(),
            gsref::Samples::U16(v) => v.into_iter().map(u32::from).collect(),
        };
        planes.insert(name.as_bytes().to_vec(), samples);
    }
    let _ = std::fs::remove_dir_all(&dir);
    Some(Raster {
        width,
        height,
        planes,
    })
}

/// The difference of the window `b` (offset `dx`, `dy`) from `a`: the samples, the largest, whether
/// all are at the edge of `a`. A colourant that is missing on one side — zeros.
fn differ(a: &Raster, b: &Raster, dx: u32, dy: u32) -> (usize, u32, bool) {
    let names: BTreeSet<&Vec<u8>> = a.planes.keys().chain(b.planes.keys()).collect();
    differ_in(a, b, dx, dy, &names)
}

fn differ_in(
    a: &Raster,
    b: &Raster,
    dx: u32,
    dy: u32,
    names: &BTreeSet<&Vec<u8>>,
) -> (usize, u32, bool) {
    let (mut count, mut most, mut edge) = (0, 0, true);
    for name in names {
        let (va, vb) = (a.planes.get(*name), b.planes.get(*name));
        for row in 0..a.height {
            for col in 0..a.width {
                let x = va
                    .and_then(|v| v.get((row * a.width + col) as usize))
                    .copied()
                    .unwrap_or(0);
                let (bx, by) = (col + dx, row + dy);
                let y = if bx < b.width && by < b.height {
                    vb.and_then(|v| v.get((by * b.width + bx) as usize))
                        .copied()
                        .unwrap_or(0)
                } else {
                    0
                };
                if x != y {
                    count += 1;
                    most = most.max(x.abs_diff(y));
                    edge &= row == 0 || col == 0 || row + 1 == a.height || col + 1 == a.width;
                }
            }
        }
    }
    (count, most, edge)
}

thread_local! {
    static BUILD_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn build_only() -> bool {
    BUILD_ONLY.with(std::cell::Cell::get)
}

/// The bombs A9 (and two bombs of the decompression budget), the bombs S1-35 A7 — 15…20: the time
/// and numbers; the memory peak — `/usr/bin/time -l` from outside, the base — the same run with
/// `build`.
fn bomb(which: &str) -> ExitCode {
    let started = Instant::now();
    let text = match which {
        "5" => composes(),
        // The bombs 1–4, 6, 8, 9, 11, 12, 14 drove the transfer of pages as forms, which moved to
        // ifPDF Edit (S1-211).
        "1" | "2" | "3" | "4" | "6" | "8" | "9" | "11" | "12" | "14" => {
            "moved to ifPDF Edit with the forms transfer (S1-211)".into()
        }
        // The bombs 7, 10, 13 (merging the output intents of the inputs) — the product's build
        // stand (S1-63).
        "7" | "10" | "13" => "product build stand (S1-63)".into(),
        "15" => page_annotations(),
        // The field bombs 16–19, 21, 22 — the product's build stand (S1-63).
        "16" | "17" | "18" | "19" | "21" | "22" => "product build stand (S1-63)".into(),
        "20" => big_arrays(),
        _ => "bomb 1…22".into(),
    };
    println!(
        "bomb {which}: {text}; total {:.2} s",
        started.elapsed().as_secs_f64()
    );
    ExitCode::SUCCESS
}

/// A document: the catalog 1 (or its own in `extra`), the tree 2, the pages from 1 100 000.
fn page_doc(
    pages: usize,
    page_body: &str,
    extra: Vec<(u32, Vec<u8>)>,
    limits: &Limits,
) -> Document {
    let first = 1_100_000u32;
    let kids: String = (0..pages as u32)
        .map(|k| format!("{} 0 R ", first + k))
        .collect();
    let mut bodies: Vec<(u32, Vec<u8>)> = Vec::new();
    if !extra.iter().any(|(n, _)| *n == 1) {
        bodies.push((1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()));
    }
    bodies.push((
        2,
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>").into_bytes(),
    ));
    for k in 0..pages as u32 {
        bodies.push((
            first + k,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] {page_body} >>")
                .into_bytes(),
        ));
    }
    bodies.extend(extra);
    let objects: Vec<(u32, u16, &[u8])> =
        bodies.iter().map(|(n, b)| (*n, 0, b.as_slice())).collect();
    Document::open(Bytes::from(flat("1.7", &objects)), limits).expect("bomb opens")
}

/// A catalog with `n` OCGs (numbers from 100) and an `/Order` nested to the depth `depth`.
fn layer_extra(n: u32, depth: usize) -> Vec<(u32, Vec<u8>)> {
    let ocgs: String = (0..n).map(|k| format!("{} 0 R ", 100 + k)).collect();
    let order = format!("{}{}", "[100 0 R ".repeat(depth), "]".repeat(depth));
    let catalog = format!(
        "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{ocgs}] /D << /Order {order} \
         /OFF [101 0 R] >> >> >>"
    );
    let mut extra: Vec<(u32, Vec<u8>)> = (0..n)
        .map(|k| {
            (
                100 + k,
                format!("<< /Type /OCG /Name (L{k}) >>").into_bytes(),
            )
        })
        .collect();
    extra.push((1, catalog.into_bytes()));
    extra
}

fn composes() -> String {
    let limits = Limits {
        entries: 200_000,
        ..Limits::default()
    };
    let source = page_doc(1000, "", layer_extra(100_000, 1), &limits);
    let t = Instant::now();
    let shared = Composes::new(&source, true).expect("flag");
    for number in 1..=1000 {
        let page = source.page(number).expect("page").expect("page");
        shared.page(&page).expect("flag");
    }
    let one = t.elapsed().as_secs_f64();
    let t = Instant::now();
    for number in 1..=1000 {
        let page = source.page(number).expect("page").expect("page");
        Composes::new(&source, true)
            .expect("flag")
            .page(&page)
            .expect("flag");
    }
    format!(
        "Composes: one per document {one:.2} s, a new one for each page {:.2} s",
        t.elapsed().as_secs_f64()
    )
}

// ---------- S1-35, A6: kinds 'page', 'twice', 'merge' ----------

/// The sets of the S1-35 kinds: `prod` — with `b3` and `b4`, `pdf` — `pdf/qpdf` and `pdf/hayro`.
fn list135(set: &str) -> Vec<(String, PathBuf)> {
    let root = corpus();
    match set {
        "pdf" => pdfs(&root.join("pdf"), true)
            .into_iter()
            .enumerate()
            .map(|(k, path)| (format!("pdf-{}", k + 1), path))
            .collect(),
        "prod" => {
            let mut files = list("prod");
            for batch in ["b3", "b4"] {
                files.extend(
                    pdfs(&root.join("prod").join(batch), false)
                        .into_iter()
                        .enumerate()
                        .map(|(k, path)| (format!("{batch}-{}", k + 1), path)),
                );
            }
            files
        }
        _ => list(set),
    }
}

/// Own render of a page at 36 ppi, MediaBox, printable annotations; a refusal — the code, for
/// `render.not_ready` — with the list of the not-ready (the class 'the same refusal').
fn own_detail(doc: &Document, number: usize) -> Result<Raster, String> {
    let page = doc
        .page(number)
        .ok_or("нет страницы")?
        .map_err(|e| e.code().to_string())?;
    match ifpdf_render::render(doc, &page, &Options::new(PPI)) {
        Ok(rendered) => Ok(own_raster(&rendered.plates)),
        Err(ifpdf_render::Error::NotReady(missing)) => Err(format!("not_ready {missing:?}")),
        Err(error) => Err(error.code().to_string()),
    }
}

/// The comparison of pages: equal, the same refusal, other.
#[derive(Clone, Copy, PartialEq)]
enum Same {
    Equal,
    Refused,
    Differ,
}

fn same(a: &Result<Raster, String>, b: &Result<Raster, String>) -> Same {
    match (a, b) {
        (Ok(a), Ok(b))
            if (a.width, a.height) == (b.width, b.height) && differ(a, b, 0, 0).0 == 0 =>
        {
            Same::Equal
        }
        (Err(x), Err(y)) if x == y => Same::Refused,
        _ => Same::Differ,
    }
}

/// The count of comparisons: equal, the same refusal, other.
#[derive(Default)]
struct Tally(usize, usize, usize);

impl Tally {
    fn add(&mut self, result: Same) {
        match result {
            Same::Equal => self.0 += 1,
            Same::Refused => self.1 += 1,
            Same::Differ => self.2 += 1,
        }
    }
}

/// The dictionary of a value (by reference — dereferenced).
fn dict_value(doc: &Document, object: &Object) -> Option<Dict> {
    match object {
        Object::Dict(dict) => Some(dict.clone()),
        Object::Ref(id) => match object_of(doc, *id)? {
            Object::Dict(dict) => Some(dict),
            _ => None,
        },
        _ => None,
    }
}

/// The value by reference (one step).
fn value_of(doc: &Document, object: Option<&Object>) -> Option<Object> {
    match object? {
        Object::Ref(id) => object_of(doc, *id),
        other => Some(other.clone()),
    }
}

/// The annotations of a page as a multiset: subtype, `/Rect`, the hash of the full name of the
/// widget's field (the names are not written to the output of the stand).
fn page_annots(doc: &Document, number: usize) -> Vec<String> {
    let mut out: Vec<String> = annots_of(doc, number)
        .iter()
        .map(|item| {
            let Some(dict) = dict_value(doc, item) else {
                return format!("{item:?}");
            };
            let subtype = dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_default();
            let rect = value_of(doc, dict.get(b"Rect"));
            let name = if subtype == "Widget" {
                digest(&full_name(doc, &dict))
            } else {
                String::new()
            };
            format!("{subtype}|{rect:?}|{name}")
        })
        .collect();
    out.sort();
    out
}

/// The full name of a widget's field: `/T` along the `/Parent` chain (up to 64), joined by dots.
fn full_name(doc: &Document, widget: &Dict) -> Vec<u8> {
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut current = widget.clone();
    for _ in 0..64 {
        if let Some(Object::Str(t)) = current.get(b"T") {
            parts.push(t.to_vec());
        }
        let Some(next) = current
            .get(b"Parent")
            .and_then(|parent| dict_value(doc, parent))
        else {
            break;
        };
        current = next;
    }
    parts.reverse();
    parts.join(&b'.')
}

/// The top named nodes of the widgets' fields of all pages (R7): the node number (for a direct
/// widget — `None`, those are not counted) and `/T`.
fn top_names(doc: &Document) -> BTreeMap<ObjId, Vec<u8>> {
    let mut out = BTreeMap::new();
    for number in 1..=doc.page_count() {
        for item in annots_of(doc, number) {
            let Object::Ref(id) = item else {
                continue;
            };
            let Some(widget) = dict_value(doc, &item) else {
                continue;
            };
            if widget.get(b"Subtype").and_then(Object::as_name) != Some(b"Widget") {
                continue;
            }
            let mut top = None;
            let (mut current_id, mut current) = (id, widget);
            for _ in 0..=64 {
                if let Some(Object::Str(t)) = current.get(b"T") {
                    top = Some((current_id, t.to_vec()));
                }
                let Some(parent) = current.get(b"Parent").and_then(Object::as_ref_id) else {
                    break;
                };
                let Some(next) = dict_value(doc, &Object::Ref(parent)) else {
                    break;
                };
                (current_id, current) = (parent, next);
            }
            if let Some((id, t)) = top {
                out.insert(id, t);
            }
        }
    }
    out
}

/// The warning codes of a call, joined by `+`.
fn warning_codes(warnings: &[Warning]) -> String {
    let codes: BTreeSet<&str> = warnings.iter().map(|w| w.code).collect();
    codes.into_iter().collect::<Vec<_>>().join("+")
}

/// The `pages` report for a line: the fields R11 in order. The engine's page transfer does not
/// transfer the form fields (S1-63, as with gs): in the place of `fields` — `widgets_dropped`, the
/// other field columns (`fields_renamed`, `fields_orphan`, `widgets_without_field`,
/// `fields_without_widgets`, `widgets_repeated`, `field_resources`, `signatures`) are empty.
fn pages_report(r: &Report) -> String {
    format!(
        "{},{},,,,,,{},{},{},,,{},{}",
        r.carried.values().sum::<usize>(),
        r.widgets_dropped,
        r.annot_refs,
        r.page_refs,
        r.named_dests,
        r.beads,
        r.document_refs
    )
}

const PAGES_EMPTY: &str = ",,,,,,,,,,,,,,,,,,,,,,,,,,,";

/// A transfer of all the pages of `source` in one call into a new document: the target and the
/// result of the call.
fn pages_all(
    source: &Document,
) -> Result<(Document, ifpdf_model::Moved<Vec<ObjId>>, u128), ifpdf_model::Error> {
    let all: Vec<usize> = (1..=source.page_count()).collect();
    let mut target = Document::new(V17, &Limits::default())?;
    let t = Instant::now();
    let moved = Transfer::new(source).pages(&mut target, &all, 1)?;
    Ok((target, moved, t.elapsed().as_millis()))
}

/// The kind 'page' (A6):
/// `class,pages,annots_s,annots_t,annot_pages_differ,report×14,codes,own_equal,own_refused,own_differ,gs_pages,gs_print_differ,gs_view_differ,ms,save_ms`.
fn page_row(bytes: &[u8], sampled: bool) -> String {
    let source = match open(bytes) {
        Ok(doc) => doc,
        Err(error) => return format!("open_{}{PAGES_EMPTY}", error.code()),
    };
    let (mut target, moved, ms) = match pages_all(&source) {
        Ok(done) => done,
        Err(error) => return format!("refused_{}{PAGES_EMPTY}", error.code()),
    };
    let t = Instant::now();
    let saved = match target.save(&SaveOptions::default()) {
        Ok(saved) => saved.bytes.to_vec(),
        Err(error) => return format!("write_{}{PAGES_EMPTY}", error.code()),
    };
    let save_ms = t.elapsed().as_millis();
    target = match open(&saved) {
        Ok(doc) => doc,
        Err(error) => return format!("reopen_{}{PAGES_EMPTY}", error.code()),
    };
    let n = source.page_count();
    let (mut annots_s, mut annots_t, mut annots_differ) = (0, 0, 0);
    let mut tally = Tally::default();
    let (mut gs_pages, mut gs_print, mut gs_view) = (0, 0, 0);
    let dir = out135().join("gs");
    for i in 1..=n {
        let (a, b) = (page_annots(&source, i), page_annots(&target, i));
        annots_s += a.len();
        annots_t += b.len();
        annots_differ += usize::from(a != b);
        tally.add(same(&own_detail(&source, i), &own_detail(&target, i)));
        if sampled {
            gs_pages += 1;
            for printed in [true, false] {
                let differs = match (
                    gs_with(&dir, bytes, i, false, printed),
                    gs_with(&dir, &saved, i, false, printed),
                ) {
                    (Some(a), Some(b)) => {
                        (a.width, a.height) != (b.width, b.height) || differ(&a, &b, 0, 0).0 > 0
                    }
                    (None, None) => false,
                    _ => true,
                };
                if differs && printed {
                    gs_print += 1;
                } else if differs {
                    gs_view += 1;
                }
            }
        }
    }
    let r = &moved.report;
    let class = if r.pages != n {
        "other_pages"
    } else if tally.2 == 0 && annots_differ == 0 && gs_print + gs_view == 0 {
        if tally.1 > 0 { "refusal_same" } else { "equal" }
    } else if tally.2 == 0 && annots_differ == 0 {
        "other_gs"
    } else {
        "other"
    };
    format!(
        "{class},{n},{annots_s},{annots_t},{annots_differ},{},{},{},{},{},{gs_pages},{gs_print},{gs_view},{ms},{save_ms}",
        pages_report(r),
        warning_codes(&moved.warnings),
        tally.0,
        tally.1,
        tally.2
    )
}

/// The kind 'twice' (A6): all the pages by two calls of one registry. A line:
/// `class,pages,fields_1,fields_2,renamed_2,top_names,widgets_repeated,codes_2,own_equal,own_refused,own_differ,ms`.
/// The form fields are a product step (S1-63): `fields_1`, `fields_2` — `widgets_dropped` of the
/// calls, `renamed_2` and `widgets_repeated` are empty.
fn twice_row(bytes: &[u8]) -> String {
    const EMPTY_TWICE: &str = ",,,,,,,,,,,";
    let source = match open(bytes) {
        Ok(doc) => doc,
        Err(error) => return format!("open_{}{EMPTY_TWICE}", error.code()),
    };
    let n = source.page_count();
    let all: Vec<usize> = (1..=n).collect();
    let mut target = Document::new(V17, &Limits::default()).expect("document");
    let mut transfer = Transfer::new(&source);
    let t = Instant::now();
    let (first, second) = match transfer
        .pages(&mut target, &all, 1)
        .and_then(|first| Ok((first, transfer.pages(&mut target, &all, n + 1)?)))
    {
        Ok(done) => done,
        Err(error) => return format!("refused_{}{EMPTY_TWICE}", error.code()),
    };
    let ms = t.elapsed().as_millis();
    let saved = match target.save(&SaveOptions::default()) {
        Ok(saved) => saved.bytes.to_vec(),
        Err(error) => return format!("write_{}{EMPTY_TWICE}", error.code()),
    };
    let target = match open(&saved) {
        Ok(doc) => doc,
        Err(error) => return format!("reopen_{}{EMPTY_TWICE}", error.code()),
    };
    let tops = top_names(&source).len();
    let mut tally = Tally::default();
    for i in 1..=n {
        let s = own_detail(&source, i);
        tally.add(same(&s, &own_detail(&target, i)));
        tally.add(same(&s, &own_detail(&target, n + i)));
    }
    let (r1, r2) = (&first.report, &second.report);
    let class = if target.page_count() != 2 * n {
        "other_pages"
    } else if tally.2 == 0 && r2.widgets_dropped == r1.widgets_dropped {
        if tally.1 > 0 { "refusal_same" } else { "equal" }
    } else {
        "other"
    };
    format!(
        "{class},{n},{},{},,{tops},,{},{},{},{},{ms}",
        r1.widgets_dropped,
        r2.widgets_dropped,
        warning_codes(&second.warnings),
        tally.0,
        tally.1,
        tally.2
    )
}

/// The kind 'merge' (A6): the files `a` and `b` one after another into a new document, a registry
/// per source. A line:
/// `class,pages_a,pages_b,renamed_b,common_tops,field_resources_b,codes_b,own_equal,own_refused,own_differ,ms`.
/// The form fields are a product step (S1-63): `renamed_b` and `field_resources_b` are empty.
fn merge_row(a: &[u8], b: &[u8]) -> String {
    const EMPTY_MERGE: &str = ",,,,,,,,,,";
    let (sa, sb) = match (open(a), open(b)) {
        (Ok(sa), Ok(sb)) => (sa, sb),
        (Err(error), _) | (_, Err(error)) => {
            return format!("open_{}{EMPTY_MERGE}", error.code());
        }
    };
    let (na, nb) = (sa.page_count(), sb.page_count());
    let mut target = Document::new(V17, &Limits::default()).expect("document");
    let t = Instant::now();
    let all_a: Vec<usize> = (1..=na).collect();
    let all_b: Vec<usize> = (1..=nb).collect();
    let moved = Transfer::new(&sa)
        .pages(&mut target, &all_a, 1)
        .and_then(|_| Transfer::new(&sb).pages(&mut target, &all_b, na + 1));
    let moved = match moved {
        Ok(moved) => moved,
        Err(error) => return format!("refused_{}{EMPTY_MERGE}", error.code()),
    };
    let ms = t.elapsed().as_millis();
    let saved = match target.save(&SaveOptions::default()) {
        Ok(saved) => saved.bytes.to_vec(),
        Err(error) => return format!("write_{}{EMPTY_MERGE}", error.code()),
    };
    let target = match open(&saved) {
        Ok(doc) => doc,
        Err(error) => return format!("reopen_{}{EMPTY_MERGE}", error.code()),
    };
    // The expected renames (R7): the top names of `b` that are taken by the top names of `a` or by
    // earlier nodes of `b` (bytes; the encodings of the names are not expanded).
    let mut used: BTreeSet<Vec<u8>> = top_names(&sa).into_values().collect();
    let common = top_names(&sb)
        .into_values()
        .filter(|name| !used.insert(name.clone()))
        .count();
    let mut tally = Tally::default();
    for i in 1..=na {
        tally.add(same(&own_detail(&sa, i), &own_detail(&target, i)));
    }
    for j in 1..=nb {
        tally.add(same(&own_detail(&sb, j), &own_detail(&target, na + j)));
    }
    let class = if target.page_count() != na + nb {
        "other_pages"
    } else if tally.2 == 0 {
        if tally.1 > 0 { "refusal_same" } else { "equal" }
    } else {
        "other"
    };
    format!(
        "{class},{na},{nb},,{common},,{},{},{},{},{ms}",
        warning_codes(&moved.warnings),
        tally.0,
        tally.1,
        tally.2
    )
}

// ---------- S1-35, A7: bombs `pages` (15–20) ----------

/// The limits of the S1-35 bombs (decision 12): as in S1-33 A9.
fn big() -> Limits {
    Limits {
        entries: 2_000_000,
        chain_entries: 4_000_000,
        ..Limits::default()
    }
}

/// The value of a document object (a stream dictionary — as a dictionary).
fn object_of(doc: &Document, id: ObjId) -> Option<Object> {
    match &doc.get(id).ok()??.body {
        Body::Object(object) => Some(object.clone()),
        Body::Stream(stream) => Some(Object::Dict(stream.dict.clone())),
    }
}

/// The `/Annots` entries of the page `number` of the document.
fn annots_of(doc: &Document, number: usize) -> Vec<Object> {
    let Some(Ok(page)) = doc.page(number) else {
        return Vec::new();
    };
    match page.dict().get(b"Annots") {
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(id)) => match object_of(doc, *id) {
            Some(Object::Array(items)) => items,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// A7.1: a page with 10⁴ indirect annotations, `pages` twice.
fn page_annotations() -> String {
    let n = 10_000u32;
    let annots: String = (0..n).map(|k| format!("{} 0 R ", 100 + k)).collect();
    let mut extra: Vec<(u32, Vec<u8>)> = (0..n)
        .map(|k| {
            (
                100 + k,
                format!(
                    "<< /Type /Annot /Subtype /Square /Rect [{0} 0 {1} 10] /F 4 /AP << /N 5 0 R \
                     >> >>",
                    k % 40,
                    k % 40 + 5
                )
                .into_bytes(),
            )
        })
        .collect();
    extra.push((
        5,
        b"<< /Type /XObject /Subtype /Form /BBox [0 0 5 10] /Resources << >> /Length 17 >>\nstream\n0 g 0 0 5 10 re f\nendstream"
            .to_vec(),
    ));
    let source = page_doc(1, &format!("/Annots [{annots}]"), extra, &big());
    if build_only() {
        return String::new();
    }
    let mut target = Document::new(V17, &big()).expect("target");
    let mut transfer = Transfer::new(&source);
    let mut out = String::new();
    for call in 1..=2 {
        let t = Instant::now();
        let moved = transfer.pages(&mut target, &[1], call).expect("transfer");
        let _ = write!(
            out,
            "call {call}: annotations {}, objects {} in {:.2} s; ",
            moved.report.carried.values().sum::<usize>(),
            moved.report.copied,
            t.elapsed().as_secs_f64()
        );
    }
    let _ = write!(
        out,
        "/Annots копий: {} и {}",
        annots_of(&target, 1).len(),
        annots_of(&target, 2).len()
    );
    out
}

/// A7.6: `/QuadPoints` of 10⁶ − 10 numbers as an indirect array and `InkList` of 10⁴ arrays,
/// `pages` twice: the array is copied once.
fn big_arrays() -> String {
    let quad: String = (0..999_990u32).map(|k| format!("{} ", k % 50)).collect();
    let ink: String = (0..10_000u32)
        .map(|k| format!("[{} 0 {} 10] ", k % 50, k % 50))
        .collect();
    let extra = vec![
        (
            10,
            b"<< /Type /Annot /Subtype /Highlight /Rect [0 0 50 50] /F 4 /QuadPoints 12 0 R >>"
                .to_vec(),
        ),
        (
            11,
            format!("<< /Type /Annot /Subtype /Ink /Rect [0 0 50 50] /F 4 /InkList [{ink}] >>")
                .into_bytes(),
        ),
        (12, format!("[{quad}]").into_bytes()),
    ];
    let source = page_doc(1, "/Annots [10 0 R 11 0 R]", extra, &big());
    if build_only() {
        return String::new();
    }
    let mut target = Document::new(V17, &big()).expect("target");
    let mut transfer = Transfer::new(&source);
    let mut out = String::new();
    for call in 1..=2 {
        let t = Instant::now();
        let moved = transfer.pages(&mut target, &[1], call).expect("transfer");
        let _ = write!(
            out,
            "call {call}: objects {} in {:.2} s; ",
            moved.report.copied,
            t.elapsed().as_secs_f64()
        );
    }
    let quad_of = |number: usize| {
        annots_of(&target, number)
            .first()
            .and_then(Object::as_ref_id)
            .and_then(|id| object_of(&target, id))
            .and_then(|annot| match annot {
                Object::Dict(dict) => dict.get(b"QuadPoints").cloned(),
                _ => None,
            })
    };
    let (a, b) = (quad_of(1), quad_of(2));
    let _ = write!(
        out,
        "/QuadPoints копий — {}",
        if a.is_some() && a == b && a.as_ref().and_then(Object::as_ref_id).is_some() {
            "one object"
        } else {
            "РАЗНЫЕ"
        }
    );
    out
}

/// A11: the time of the `Composes` flag for page 1 — open, `Composes::new` (layers once), `page`
/// (an interpreter run), µs. A line: `open_us,new_us,page_us,result`.
fn composes_row(bytes: &[u8]) -> String {
    let started = Instant::now();
    let Ok(doc) = open(bytes) else {
        return ",,,open_error".into();
    };
    let opened = started.elapsed().as_micros();
    let started = Instant::now();
    let composes = Composes::new(&doc, true);
    let created = started.elapsed().as_micros();
    let Ok(composes) = composes else {
        return format!("{opened},{created},,new_error");
    };
    let Some(Ok(page)) = doc.page(1) else {
        return format!("{opened},{created},,page_error");
    };
    let started = Instant::now();
    let result = match composes.page(&page) {
        Ok(true) => "isolate",
        Ok(false) => "drop",
        Err(_) => "error",
    };
    format!(
        "{opened},{created},{},{result}",
        started.elapsed().as_micros()
    )
}
