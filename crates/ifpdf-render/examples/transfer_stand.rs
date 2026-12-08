//! The transfer stand (brief S1-33, A7, A9–A11): the kinds 'form', 'repeat', 'sheet' on the corpus
//! and bombs. Only numbers leave the corpus; files go by keys: `gsref-inputs` — the hash name,
//! `prod` — `prod-N`, `b2` and `web` — the number.
//!
//! `transfer_stand <form|repeat|sheet> <gsref|web|prod>` (`prod` — the top level and `b2`) — lines
//! in `<folder>/s133/<kind>.csv`, the first field is the SHA of the code. The finished files of the
//! same SHA are skipped, a torn line is dropped, the lines of another SHA move the former CSV to
//! `<kind>.<sha>.csv`. The lock `stand.lock` — the pid and the start time.
//! `transfer_stand <kind> <set> sample` — only the files of the gs sample (A10, the second run);
//! the lines are written to `<kind>-sample.csv`. `transfer_stand bombs <1…14>` — the bomb A9.
//!
//! `--out <folder>` is required (S1-82) except for `bombs`, `dump` and `why`; it may stand anywhere
//! in the line. Without it or without its value — the usage line and exit code 2, nothing written.
//! S1-33 kinds write into `<folder>/s133`, S1-35 kinds into `<folder>/s135`; `stand.lock` and the
//! gs work folders lie inside them, as before. The corpus is `corpus-private` of the main checkout:
//! run from inside a checkout of the repository. The former layout — `--out <main
//! checkout>/corpus-private`.
//!
//! Part 2: `transfer_stand composes <set>` — the time of the `Composes` flag for page 1 (A11).
//!
//! S1-35 (A6): `transfer_stand <page|twice|merge> <gsref|web|pdf|prod>` — a transfer page by page;
//! the lines in `<folder>/s135/<kind>.csv` (`prod` — the top level, `b2`, `b3`, `b4`; `pdf` —
//! `pdf/qpdf` and `pdf/hayro`). `transfer_stand bombs <15|20>` — the bombs A7.
//!
//! S1-63 (P-TM): merging the output intents of the inputs and the form fields when pages are
//! transferred are product steps; their bombs (7, 10, 13, 16–19, 21, 22) are in the product's build
//! stand, the kind 'sheet' without merging, for the kinds `page`, `twice`, `merge` the field
//! columns are empty.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::OnceLock;
use std::time::Instant;

use ifpdf_cos::testing::{flat, zlib};
use ifpdf_model::{
    Body, BoxKind, Bytes, Category, Dict, Document, ErrorKind, Form, FormGroup, FormOptions,
    Limits, ObjId, Object, PageSpec, Put, Rect, Report, SaveOptions, StreamData, Transfer, Version,
    Warning,
};
use ifpdf_render::{Composes, Options, Plates, Samples};

/// Usage line (S1-82: `--out` is required except for `bombs`, `dump`, `why`).
const USAGE: &str = "usage: transfer_stand <form|repeat|sheet|page|twice|merge> \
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
const DPI: u32 = 36;
const V17: Version = Version { major: 1, minor: 7 };
const EMPTY: &str = ",,,,,,,,,,,,,,,";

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
    if view == "dump" {
        return dump(&args);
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
        "form" | "repeat" => {
            for (index, (key, file)) in files.iter().enumerate() {
                let sampled = gs_sample(set, index);
                if done.contains(key) || (sample_only && !sampled) {
                    continue;
                }
                let bytes = std::fs::read(file).unwrap_or_default();
                let rows = if view == "form" {
                    form_view(&bytes, sampled)
                } else {
                    vec![repeat_view(&bytes)]
                };
                let mut text = String::new();
                for row in rows {
                    let _ = writeln!(text, "{sha},{view},{set},{key},{row}");
                }
                out.write_all(text.as_bytes()).expect("CSV");
                out.flush().expect("CSV");
            }
        }
        "sheet" => sheet_view(set, &files, &sha, &done, sample_only, &mut out),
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

/// A breakdown (F5_gs): `transfer_stand dump <in.pdf> <page> <variant> <out.pdf>` — a sheet of the
/// kind 'form' without render. The variant — the form group `isolate`, `drop`, `asis`; the manual
/// variants `pagegroup` (the form `isolate`, the sheet has the page group of the source: a form
/// group without `/I`) and `pagegroup_drop` (the same, the form has no group).
fn dump(args: &[String]) -> ExitCode {
    let (Some(input), Some(number), Some(choice), Some(output)) = (
        args.get(1),
        args.get(2).and_then(|n| n.parse::<usize>().ok()),
        args.get(3),
        args.get(4),
    ) else {
        eprintln!("transfer_stand dump <in.pdf> <page> <variant> <out.pdf>");
        return ExitCode::from(2);
    };
    let (group, page_group, form_group) = match choice.as_str() {
        "isolate" => (FormGroup::Isolate, false, true),
        "drop" => (FormGroup::Drop, false, true),
        "asis" => (FormGroup::AsIs, false, true),
        "pagegroup" => (FormGroup::Isolate, true, true),
        "pagegroup_drop" => (FormGroup::Isolate, true, false),
        _ => return ExitCode::from(2),
    };
    let bytes = std::fs::read(input).unwrap_or_default();
    let written = open(&bytes).and_then(|source| {
        let mut target = Document::new(V17, &Limits::default())?;
        let moved =
            Transfer::new(&source).forms(&mut target, &[number], &FormOptions::new(group))?;
        let form = &moved.value[0];
        let sheet = sheet_doc(&[(form.id, 0.0, 0.0)], form.size, &mut target)?;
        if !page_group {
            return Ok(sheet);
        }
        let mut copied = None;
        target.edit(form.id, |put| {
            if let Put::Stream { dict, .. } = put {
                copied = if form_group {
                    dict.get(b"Group").cloned()
                } else {
                    dict.remove(b"Group")
                };
            }
            Ok(())
        })?;
        let Some(Object::Dict(mut group)) = copied else {
            return Ok(sheet);
        };
        group.remove(b"I");
        let page = target
            .page(1)
            .and_then(Result::ok)
            .and_then(|page| page.id())
            .ok_or_else(|| ifpdf_model::Error::new(ErrorKind::Malformed, "sheet without a page"))?;
        target.edit(page, |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.insert(ifpdf_model::Name::new("Group"), Object::Dict(group));
            }
            Ok(())
        })?;
        Ok(target.save(&SaveOptions::default())?.bytes.to_vec())
    });
    match written {
        Ok(sheet) if std::fs::write(output, &sheet).is_ok() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(1),
        Err(error) => {
            eprintln!("{}", error.code());
            ExitCode::from(1)
        }
    }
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

/// Own render of the page `page` at 36 dpi; an error — the code.
fn own(doc: &Document, page: usize, kind: BoxKind) -> Result<(Raster, Vec<Warning>), String> {
    let page = doc
        .page(page)
        .ok_or("нет страницы")?
        .map_err(|e| e.code().to_string())?;
    let mut options = Options::new(DPI);
    // The comparison with gs is in the gs set-up (brief S1-50, part 1, 'Infrastructure' (b)).
    options.bpc = true;
    options.page_box = kind;
    let rendered = ifpdf_render::render(doc, &page, &options).map_err(|e| e.code().to_string())?;
    Ok((own_raster(&rendered.plates), rendered.warnings))
}

/// gs `tiffsep -r36 -dPrinted` of the page `page` (`crop` — `-dUseCropBox`), one process each; the
/// folder — `s133/gs`.
fn gs(bytes: &[u8], page: usize, crop: bool) -> Option<Raster> {
    gs_with(&out133().join("gs"), bytes, page, crop, true)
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
    command.arg(format!("-r{DPI}"));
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

/// A sheet cell: the difference in the colourants of the page (its plates) and separately — the
/// samples in the colourants of the sheet only (the spot colourants of the neighbours; they are
/// painted by the cell's `/All`).
fn differ_cell(a: &Raster, b: &Raster, dx: u32, dy: u32) -> ((usize, u32, bool), usize) {
    let own: BTreeSet<&Vec<u8>> = a.planes.keys().collect();
    let others: BTreeSet<&Vec<u8>> = b
        .planes
        .keys()
        .filter(|n| !a.planes.contains_key(*n))
        .collect();
    (
        differ_in(a, b, dx, dy, &own),
        differ_in(a, b, dx, dy, &others).0,
    )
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

/// A sheet of forms: the cells are (form, x, y) in pt; the sheet size.
fn sheet_doc(
    cells: &[(ObjId, f64, f64)],
    size: (f64, f64),
    target: &mut Document,
) -> Result<Vec<u8>, ifpdf_model::Error> {
    target.insert_pages(
        1,
        &[PageSpec::new(Rect {
            left: 0.0,
            bottom: 0.0,
            right: size.0,
            top: size.1,
        })],
    )?;
    target.edit_pages(|edit| {
        let mut ops = String::new();
        for (form, x, y) in cells {
            let name = edit.add_resource(
                1,
                Category::XObject,
                Object::Ref(*form),
                None,
                &BTreeSet::new(),
            )?;
            let _ = writeln!(
                ops,
                "q 1 0 0 1 {x} {y} cm /{} Do Q",
                String::from_utf8_lossy(name.as_bytes())
            );
        }
        let part = edit.batch().add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(ops.into_bytes().into()),
        })?;
        edit.set_contents(1, &[part])
    })?;
    Ok(target.save(&SaveOptions::default())?.bytes.to_vec())
}

fn report_fields(r: &Report) -> String {
    format!(
        "{},{},{},{},{},{},{},{}",
        r.copied,
        r.groups_dropped,
        r.appearance_groups_dropped,
        r.appearance_subtypes_added,
        r.page_data_left,
        r.dropped.values().sum::<usize>(),
        r.stamped.values().sum::<usize>(),
        r.layers
    )
}

/// F6 and F9 by the interpreter's warnings of a page on its own.
fn tail_class(warnings: &[Warning]) -> &'static str {
    let has = |text: &str| {
        warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains(text))
    };
    if has("q without Q at the end of the page content")
        || has("BT without ET at the end of the page content")
    {
        "F6"
    } else if has("BMC/BDC without EMC at the end of the page content") {
        "F9"
    } else {
        ""
    }
}

/// A refusal of the source, as in the old transfer (F8), or a refusal of the transfer.
fn refusal(error: &ifpdf_model::Error) -> &'static str {
    let text = &error.message;
    if error.kind == ErrorKind::Limit
        || text.contains("/Collection")
        || text.contains("NeedsRendering")
        || text.contains("/F (")
    {
        "F8"
    } else {
        "refused"
    }
}

/// The kind 'form': page i → a sheet T3[i] of the form's size. A line per page:
/// `page,class,tail,report×8,codes,own_count,own_max,gs_count,gs_max,out_hash,ms,save_ms`.
fn form_view(bytes: &[u8], sampled: bool) -> Vec<String> {
    let t = Instant::now();
    let source = match open(bytes) {
        Ok(doc) => doc,
        Err(error) => return vec![format!("0,open_{}{EMPTY}", error.code())],
    };
    let save_ms = match source.save(&SaveOptions::default()) {
        Ok(_) => t.elapsed().as_millis().to_string(),
        Err(error) => error.code().to_string(),
    };
    let composes = Composes::new(&source, true);
    (1..=source.page_count())
        .map(|number| {
            let started = Instant::now();
            let (row, ms) = form_page(&source, number, composes.as_ref().ok(), sampled, bytes);
            let ms = ms.unwrap_or_else(|| started.elapsed().as_millis());
            // The last field of a `form_page` line — the form group; the time — before it.
            let (head, group) = row.rsplit_once(',').unwrap_or((row.as_str(), ""));
            format!("{number},{head},{ms},{save_ms},{group}")
        })
        .collect()
}

/// A page line and the transfer time with the save (without render).
fn form_page(
    source: &Document,
    number: usize,
    composes: Option<&Composes<'_>>,
    sampled: bool,
    src_bytes: &[u8],
) -> (String, Option<u128>) {
    let fail = |class: String| (format!("{class},,,,,,,,,,,,,,,,"), None);
    let Some(Ok(page)) = source.page(number) else {
        return fail("page_error".into());
    };
    let started = Instant::now();
    let group = match composes.map(|c| c.page(&page)) {
        Some(Ok(true)) => FormGroup::Isolate,
        Some(Ok(false)) => FormGroup::Drop,
        _ => {
            let class = match own(source, number, BoxKind::Crop) {
                Err(_) => "F5_composes",
                Ok(_) => "F5_composes_drawn",
            };
            return fail(class.into());
        }
    };
    let mut target = Document::new(V17, &Limits::default()).expect("document");
    let moved = match Transfer::new(source).forms(&mut target, &[number], &FormOptions::new(group))
    {
        Ok(moved) => moved,
        Err(error) => return fail(format!("{}_{}", refusal(&error), error.code())),
    };
    let codes: BTreeSet<&str> = moved.warnings.iter().map(|w| w.code).collect();
    let revived = codes.contains("transfer.oc_revived");
    let codes = codes.into_iter().collect::<Vec<_>>().join("+");
    let fields = report_fields(&moved.report);
    let form = &moved.value[0];
    let sheet = match sheet_doc(&[(form.id, 0.0, 0.0)], form.size, &mut target) {
        Ok(bytes) => bytes,
        Err(error) => return fail(format!("write_{}", error.code())),
    };
    let ms = started.elapsed().as_millis();
    let hash = digest(&sheet);
    let reopened = match open(&sheet) {
        Ok(doc) => doc,
        Err(error) => return fail(format!("reopen_{}", error.code())),
    };
    let src = own(source, number, BoxKind::Crop);
    let out = own(&reopened, 1, BoxKind::Media);
    let (mut oc, mut om) = (String::new(), String::new());
    let tail = match &src {
        Ok((_, warnings)) => tail_class(warnings),
        Err(_) => "",
    };
    let dropped = moved.report.dropped.values().sum::<usize>() > 0;
    let stamped = moved.report.stamped.values().sum::<usize>() > 0;
    let class: String = match (&src, &out) {
        (Ok((a, _)), Ok((b, _))) => {
            if (a.width, a.height) != (b.width, b.height) {
                "size".into()
            } else {
                let (count, most, edge) = differ(a, b, 0, 0);
                oc = count.to_string();
                om = most.to_string();
                if count == 0 {
                    "F0".into()
                } else if dropped {
                    "F3".into()
                } else if revived {
                    "F7".into()
                } else if edge {
                    "F4".into()
                } else if group == FormGroup::Isolate && most <= 1 {
                    "F1".into()
                } else if group == FormGroup::Isolate {
                    "F1_over".into()
                } else if stamped {
                    "F2_own".into()
                } else {
                    "other".into()
                }
            }
        }
        (Err(_), Err(_)) => "F5".into(),
        (Ok(_), Err(_)) if tail == "F6" => "F6".into(),
        (Ok(_), Err(code)) => format!("other_out_{code}"),
        (Err(code), Ok(_)) => format!("other_in_{code}"),
    };
    // F3: a page with untransferable printable annotations is not compared (its input may not draw
    // because of them).
    let class = if dropped { "F3".to_string() } else { class };
    let (mut gc, mut gm) = (String::new(), String::new());
    if sampled && let (Some(a), Some(b)) = (gs(src_bytes, number, true), gs(&sheet, 1, false)) {
        let (count, most) = if (a.width, a.height) == (b.width, b.height) {
            let (count, most, _) = differ(&a, &b, 0, 0);
            (count.to_string(), most.to_string())
        } else {
            ("size".into(), String::new())
        };
        gc = count;
        gm = most;
    }
    // Its own 'equal' (or both do not draw), while gs differs — a separate class for analysis (S3
    // of the diff review).
    let class = if (class == "F0" || class == "F5") && !gc.is_empty() && gc != "0" {
        format!("{class}_gs")
    } else {
        class
    };
    (
        format!(
            "{class},{tail},{fields},{codes},{oc},{om},{gc},{gm},{hash},{}",
            if group == FormGroup::Isolate {
                "isolate"
            } else {
                "drop"
            }
        ),
        Some(ms),
    )
}

/// The kind 'repeat': `forms` of all pages twice — the second call 0 new; the sheet size from 10
/// placements of the first page and from one: `pages,second_copied,size1,size10,ms`.
fn repeat_view(bytes: &[u8]) -> String {
    let started = Instant::now();
    let Ok(source) = open(bytes) else {
        return "open_error,,,,".into();
    };
    let pages: Vec<usize> = (1..=source.page_count()).collect();
    let mut target = Document::new(V17, &Limits::default()).expect("document");
    let mut transfer = Transfer::new(&source);
    let options = FormOptions::new(FormGroup::Drop);
    if let Err(error) = transfer.forms(&mut target, &pages, &options) {
        return format!("{},,,,", error.code());
    }
    let second = match transfer.forms(&mut target, &pages, &options) {
        Ok(moved) => moved.report.copied.to_string(),
        Err(error) => error.code().to_string(),
    };
    let size = |count: usize| -> Option<usize> {
        let mut target = Document::new(V17, &Limits::default()).ok()?;
        let form = Transfer::new(&source)
            .forms(&mut target, &[1], &options)
            .ok()?
            .value
            .remove(0);
        let cells: Vec<_> = (0..count).map(|k| (form.id, k as f64 * 2.0, 0.0)).collect();
        sheet_doc(&cells, (form.size.0 + 20.0, form.size.1), &mut target)
            .ok()
            .map(|b| b.len())
    };
    let (one, ten) = (size(1), size(10));
    format!(
        "{},{second},{},{},{}",
        pages.len(),
        one.map_or(String::new(), |v| v.to_string()),
        ten.map_or(String::new(), |v| v.to_string()),
        started.elapsed().as_millis()
    )
}

/// The kind 'sheet': tens of neighbouring files whose first page in the kind 'form' is drawn by the
/// own render (`form.csv` of this SHA: the class is not F5, F6, F9 and not a refusal). A line per
/// cell: `cell,key,class,own_count,own_max,gs_count,gs_max,intents,out_hash,own_others,gs_others` —
/// the differences in the colourants of the page and separately in the colourants of the sheet
/// only; `intents` is empty: merging the output intents of the inputs is a product step (S1-63).
fn sheet_view(
    set: &str,
    files: &[(String, PathBuf)],
    sha: &str,
    done: &BTreeSet<String>,
    sample_only: bool,
    out: &mut std::fs::File,
) {
    let form = std::fs::read_to_string(out133().join("form.csv")).unwrap_or_default();
    let drawable: BTreeSet<String> = form
        .lines()
        .filter(|line| line.starts_with(sha))
        .filter_map(|line| {
            let f: Vec<&str> = line.split(',').collect();
            let ok = f.get(2) == Some(&set)
                && f.get(4) == Some(&"1")
                && f.get(5).is_some_and(|c| {
                    [
                        "F0", "F1", "F1_over", "F2_own", "F3", "F4", "F7", "other", "size",
                    ]
                    .contains(c)
                })
                && f.get(6).is_some_and(|t| t.is_empty())
                // The output is drawn by the own render (for F3 the input and the output may not
                // draw).
                && f.get(16).is_some_and(|count| !count.is_empty());
            ok.then(|| f.get(3).map(|s| s.to_string())).flatten()
        })
        .collect();
    let chosen: Vec<&(String, PathBuf)> = files
        .iter()
        .filter(|(key, _)| drawable.contains(key))
        .collect();
    for (number, ten) in chosen.chunks(10).enumerate() {
        let sheet_key = format!("{set}-sheet{}", number + 1);
        let sampled = set == "prod" || number.is_multiple_of(10);
        if done.contains(&sheet_key) || (sample_only && !sampled) {
            continue;
        }
        let rows = one_sheet(ten, sampled);
        let mut text = String::new();
        for row in rows {
            let _ = writeln!(text, "{sha},sheet,{set},{sheet_key},{row}");
        }
        out.write_all(text.as_bytes()).expect("CSV");
        out.flush().expect("CSV");
    }
}

fn one_sheet(ten: &[&(String, PathBuf)], sampled: bool) -> Vec<String> {
    let sources: Vec<(String, Vec<u8>)> = ten
        .iter()
        .map(|(key, file)| (key.clone(), std::fs::read(file).unwrap_or_default()))
        .collect();
    let mut docs = Vec::new();
    for (key, bytes) in &sources {
        match open(bytes) {
            Ok(doc) => docs.push(doc),
            Err(error) => return vec![format!("0,{key},open_{},,,,,,", error.code())],
        }
    }
    let mut target = Document::new(V17, &Limits::default()).expect("document");
    let mut transfers: Vec<Transfer<'_>> = docs.iter().map(Transfer::new).collect();
    let mut cells: Vec<(Form, bool)> = Vec::new();
    for ((doc, transfer), (key, _)) in docs.iter().zip(transfers.iter_mut()).zip(&sources) {
        let Some(Ok(page)) = doc.page(1) else {
            return vec![format!("0,{key},page_error,,,,,,")];
        };
        let isolate = matches!(
            Composes::new(doc, true).and_then(|c| c.page(&page)),
            Ok(true)
        );
        let group = if isolate {
            FormGroup::Isolate
        } else {
            FormGroup::Drop
        };
        match transfer.forms(&mut target, &[1], &FormOptions::new(group)) {
            Ok(mut moved) => cells.push((moved.value.remove(0), isolate)),
            Err(error) => return vec![format!("0,{key},refused_{},,,,,,", error.code())],
        }
    }
    // Merging the output intents of the inputs is a product step (S1-63): the `intents` column is
    // empty.
    let intents = "";
    // A row from left to right, a gap of 10 pt, the starts are multiples of 2 pt; wider than 14 400
    // pt — a new row.
    let even = |v: f64| (v / 2.0).ceil() * 2.0;
    let (mut x, mut row_top, mut row_height) = (0.0f64, 0.0f64, 0.0f64);
    let mut placed = Vec::new();
    for (form, _) in &cells {
        let (w, h) = form.size;
        if x > 0.0 && x + w > 14_400.0 {
            row_top += even(row_height) + 10.0;
            x = 0.0;
            row_height = 0.0;
        }
        placed.push((x, row_top));
        x += even(w) + 10.0;
        row_height = row_height.max(h);
    }
    let width = placed
        .iter()
        .zip(&cells)
        .map(|((x, _), (f, _))| x + f.size.0)
        .fold(0.0, f64::max);
    let height = row_top + even(row_height);
    let at: Vec<(ObjId, f64, f64)> = placed
        .iter()
        .zip(&cells)
        .map(|((x, top), (f, _))| (f.id, *x, height - top - even(f.size.1)))
        .collect();
    let sheet = match sheet_doc(&at, (width, height), &mut target) {
        Ok(bytes) => bytes,
        Err(error) => return vec![format!("0,,write_{},,,,,,", error.code())],
    };
    let hash = digest(&sheet);
    let Ok(reopened) = open(&sheet) else {
        return vec!["0,,reopen_error,,,,,,".into()];
    };
    let whole = own(&reopened, 1, BoxKind::Media);
    let gs_whole = if sampled { gs(&sheet, 1, false) } else { None };
    let any_isolated = cells.iter().any(|(_, isolated)| *isolated);
    let mut rows = Vec::new();
    for (k, (((key, bytes), (x, _)), doc)) in sources.iter().zip(&placed).zip(&docs).enumerate() {
        // The raster is tied to the bottom of the page: the device matrix [s 0 0 −s 0 H], H is an
        // integer number of pixels. The bottom of a cell is at an even point of the sheet, so the
        // row r of the page on its own is the row r + H of the sheet − bottom/2 − H of the page.
        let bottom = at.get(k).map_or(0.0, |(_, _, y)| *y);
        let dx = (*x / 2.0) as u32;
        let dy = |a: &Raster, b: &Raster| {
            u32::try_from(i64::from(b.height) - (bottom / 2.0) as i64 - i64::from(a.height)).ok()
        };
        let (oc, om, edge, oo) = match (own(doc, 1, BoxKind::Crop), &whole) {
            (Ok((a, _)), Ok((b, _))) => match dy(&a, b) {
                Some(dy) => {
                    let ((count, most, edge), others) = differ_cell(&a, b, dx, dy);
                    (
                        count.to_string(),
                        most.to_string(),
                        edge,
                        others.to_string(),
                    )
                }
                None => ("window".into(), String::new(), false, String::new()),
            },
            _ => ("error".into(), String::new(), false, String::new()),
        };
        let (mut gc, mut gm, mut go) = (String::new(), String::new(), String::new());
        if let Some(b) = &gs_whole
            && let Some(a) = gs(bytes, 1, true)
            && let Some(dy) = dy(&a, b)
        {
            let ((count, most, _), others) = differ_cell(&a, b, dx, dy);
            gc = count.to_string();
            gm = most.to_string();
            go = others.to_string();
        }
        let isolated = cells.get(k).is_some_and(|(_, i)| *i);
        // S3 of the diff review: the sheet is not drawn by the own render — `not_drawn`; the own
        // 'equal' while gs differs — `F0_gs` (`L1?` — a special case). The bound F1 — not more than
        // the kind 'form' of the first page of the same file — is set by the summary
        // (`method/stand_agg.py`): here there is no kind 'form'.
        let class = if oc == "error" {
            "not_drawn"
        } else if oc == "0" {
            if !gc.is_empty() && gc != "0" && !isolated && any_isolated {
                "L1?"
            } else if !gc.is_empty() && gc != "0" {
                "F0_gs"
            } else {
                "F0"
            }
        } else if edge {
            "F4"
        } else if isolated {
            "F1"
        } else {
            "other"
        };
        rows.push(format!(
            "{},{key},{class},{oc},{om},{gc},{gm},{intents},{hash},{oo},{go}",
            k + 1
        ));
    }
    rows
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
        "1" => shared_million(),
        "2" => chains(),
        "3" => annotations(),
        "4" => layers(),
        "5" => composes(),
        "6" => many_pages(),
        // The bombs 7, 10, 13 (merging the output intents of the inputs) — the product's build
        // stand (S1-63).
        "7" | "10" | "13" => "product build stand (S1-63)".into(),
        "8" => contents_budget(),
        "9" => same_named_layers(),
        "11" => layers_by_calls(),
        "12" => slow_group_profiles(),
        "14" => interleaved_repeats(),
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

fn shared_million() -> String {
    let big = Limits {
        entries: 2_000_000,
        chain_entries: 4_000_000,
        ..Limits::default()
    };
    let refs: String = (0..1_000_000).map(|k| format!("{} 0 R ", 10 + k)).collect();
    let mut extra = vec![
        (3, format!("[{refs}]").into_bytes()),
        (4, b"<< /X << /A 3 0 R >> >>".to_vec()),
    ];
    extra.extend((0..1_000_000u32).map(|k| (10 + k, b"1".to_vec())));
    let source = page_doc(1000, "/Resources 4 0 R", extra, &big);
    if build_only() {
        return String::new();
    }
    let pages: Vec<usize> = (1..=1000).collect();
    let options = FormOptions::new(FormGroup::Drop);
    let t = Instant::now();
    let mut target = Document::new(V17, &big).expect("target");
    let moved = Transfer::new(&source)
        .forms(&mut target, &pages, &options)
        .expect("transfer");
    let ok = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let mut small = Document::new(V17, &Limits::default()).expect("target");
    let before = small.store().changed().count();
    let refused = Transfer::new(&source)
        .forms(&mut small, &pages, &options)
        .map(|_| ())
        .unwrap_err();
    format!(
        "10⁶ shared: {ok:.2} s, copies {}; target with default limits — {} in {:.2} s, \
         changes before {before}, after {}",
        moved.report.copied,
        refused.code(),
        t.elapsed().as_secs_f64(),
        small.store().changed().count()
    )
}

fn chains() -> String {
    let limits = Limits {
        entries: 300_000,
        chain_entries: 600_000,
        ..Limits::default()
    };
    let form = |next: u32| {
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /N \
             {next} 0 R >> >> /Length 0 >>\nstream\n\nendstream"
        )
        .into_bytes()
    };
    let n = 100_000u32;
    let mut extra: Vec<(u32, Vec<u8>)> = (0..n).map(|k| (10 + k, form(10 + (k + 1) % n))).collect();
    extra.extend((0..n - 1).map(|k| (200_000 + k, form(200_000 + k + 1))));
    extra.push((
        200_000 + n - 1,
        b"<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 0 >>\nstream\n\nendstream"
            .to_vec(),
    ));
    let source = page_doc(1, "", extra, &limits);
    let mut out = String::new();
    for (label, root) in [("цикл", 10u32), ("цепочка", 200_000)] {
        let t = Instant::now();
        let mut target = Document::new(V17, &limits).expect("target");
        let moved = Transfer::new(&source)
            .objects(&mut target, &[ObjId::new(root, 0)])
            .expect("transfer");
        let _ = write!(
            out,
            "{label} 10⁵: {} copies in {:.2} s; ",
            moved.report.copied,
            t.elapsed().as_secs_f64()
        );
    }
    out
}

fn annotations() -> String {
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
    let source = page_doc(1, &format!("/Annots [{annots}]"), extra, &Limits::default());
    let t = Instant::now();
    let mut target = Document::new(V17, &Limits::default()).expect("target");
    let moved = Transfer::new(&source)
        .forms(&mut target, &[1], &FormOptions::new(FormGroup::Drop))
        .expect("transfer");
    format!(
        "10⁴ annotations: stamped {} in {:.2} s",
        moved.report.stamped.values().sum::<usize>(),
        t.elapsed().as_secs_f64()
    )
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

fn layers() -> String {
    let mut extra = layer_extra(100_000, 10_000);
    extra.push((
        5,
        b"<< /Length 31 >>\nstream\n/OC /a BDC 0 g 0 0 1 1 re f EMC\nendstream".to_vec(),
    ));
    // An `/Order` nested to 10⁴ — deeper than the default `depth` limit (64).
    let limits = Limits {
        entries: 200_000,
        depth: 20_000,
        ..Limits::default()
    };
    let source = page_doc(
        1,
        "/Contents 5 0 R /Resources << /Properties << /a 100 0 R /b 101 0 R >> >>",
        extra,
        &limits,
    );
    if build_only() {
        return String::new();
    }
    let t = Instant::now();
    let read = source.layers().map(|l| l.declared());
    let layers_s = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let mut target = Document::new(V17, &limits).expect("target");
    let moved = Transfer::new(&source)
        .forms(&mut target, &[1], &FormOptions::new(FormGroup::Drop))
        .expect("transfer");
    format!(
        "10⁵ OCG, /Order вложенностью 10⁴: слоёв {} за {:.2} с (отдельно Document::layers \
         источника {layers_s:.2} с, {read:?})",
        moved.report.layers,
        t.elapsed().as_secs_f64()
    )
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

fn many_pages() -> String {
    let limits = Limits {
        entries: 200_000,
        chain_entries: 400_000,
        ..Limits::default()
    };
    let source = page_doc(
        10_000,
        "/Contents 3 0 R",
        vec![(
            3,
            b"<< /Length 17 >>\nstream\n0 g 0 0 5 5 re f\nendstream".to_vec(),
        )],
        &limits,
    );
    let pages: Vec<usize> = (1..=10_000).collect();
    let options = FormOptions::new(FormGroup::Drop);
    let t = Instant::now();
    let mut target = Document::new(V17, &limits).expect("target");
    let copied = Transfer::new(&source)
        .forms(&mut target, &pages, &options)
        .expect("transfer")
        .report
        .copied;
    let list = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let mut target = Document::new(V17, &limits).expect("target");
    let mut transfer = Transfer::new(&source);
    let mut single = 0;
    for page in 1..=1000 {
        single += transfer
            .forms(&mut target, &[page], &options)
            .expect("transfer")
            .report
            .copied;
    }
    format!(
        "10 000 pages in one call {list:.3} s, copies {copied}; 1 000 calls of one page each \
         {:.3} s, copies {single}",
        t.elapsed().as_secs_f64()
    )
}

/// `/Contents` of 10⁵ references to one uncompressed 1 MB part and of 300 different 1 MB parts.
fn contents_budget() -> String {
    const PART: usize = 1024 * 1024;
    let part = || {
        let mut out = format!("<< /Length {PART} >>\nstream\n").into_bytes();
        out.extend(std::iter::repeat_n(b' ', PART));
        out.extend_from_slice(b"\nendstream");
        out
    };
    let limits = Limits {
        file_bytes: 2 << 30,
        entries: 200_000,
        ..Limits::default()
    };
    let mut text = String::new();
    for (label, refs, distinct) in [
        ("10⁵ references to one part", 100_000u32, 1u32),
        ("300 different parts", 300, 300),
    ] {
        let contents: String = (0..refs)
            .map(|k| format!("{} 0 R ", 10 + k % distinct))
            .collect();
        let extra: Vec<(u32, Vec<u8>)> = (0..distinct).map(|k| (10 + k, part())).collect();
        let source = page_doc(1, &format!("/Contents [{contents}]"), extra, &limits);
        if build_only() {
            continue;
        }
        let t = Instant::now();
        let mut target = Document::new(V17, &Limits::default()).expect("target");
        let result =
            Transfer::new(&source).forms(&mut target, &[1], &FormOptions::new(FormGroup::Drop));
        let _ = write!(
            text,
            "{label}: {} in {:.2} s; ",
            match result {
                Ok(_) => "успех".to_string(),
                Err(error) => error.code().to_string(),
            },
            t.elapsed().as_secs_f64()
        );
    }
    text
}

/// Same-named layers (S2 of the diff review): the target has 10⁴ OCGs 'X', all in `/OFF`; the
/// source page calls 10⁴ of its own OCGs 'X', also switched off.
fn same_named_layers() -> String {
    const N: u32 = 10_000;
    let named = |first: u32| -> (String, Vec<(u32, Vec<u8>)>) {
        let refs: String = (0..N).map(|k| format!("{} 0 R ", first + k)).collect();
        let bodies = (0..N)
            .map(|k| (first + k, b"<< /Type /OCG /Name (X) >>".to_vec()))
            .collect();
        (refs, bodies)
    };
    let limits = Limits {
        entries: 200_000,
        ..Limits::default()
    };
    let (refs, mut extra) = named(100);
    extra.push((
        1,
        format!(
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{refs}] /D << /OFF \
             [{refs}] >> >> >>"
        )
        .into_bytes(),
    ));
    let mut target = page_doc(1, "", extra, &limits);
    let (refs, mut extra) = named(100);
    extra.push((
        1,
        format!(
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{refs}] /D << /OFF \
             [{refs}] >> >> >>"
        )
        .into_bytes(),
    ));
    let props: String = (0..N).map(|k| format!("/o{k} {} 0 R ", 100 + k)).collect();
    extra.push((
        5,
        b"<< /Length 32 >>\nstream\n/OC /o0 BDC 0 g 0 0 1 1 re f EMC\nendstream".to_vec(),
    ));
    let source = page_doc(
        1,
        &format!("/Contents 5 0 R /Resources << /Properties << {props}>> >>"),
        extra,
        &limits,
    );
    if build_only() {
        return String::new();
    }
    let t = Instant::now();
    let moved = Transfer::new(&source)
        .forms(&mut target, &[1], &FormOptions::new(FormGroup::Drop))
        .expect("transfer");
    format!(
        "10⁴ одноимённых OCG цели в /OFF, 10⁴ копий: слоёв {}, предупреждений {} за {:.2} с",
        moved.report.layers,
        moved.warnings.len(),
        t.elapsed().as_secs_f64()
    )
}

/// Layers by calls (Zh4 of the diff review): 10⁴ pages, each with its own OCG, all in `/Order` and
/// every other in `/OFF`; one call per page — the contribution of the source is replaced every
/// time.
fn layers_by_calls() -> String {
    const N: u32 = 10_000;
    let first = 1_100_000u32;
    let refs: String = (0..N).map(|k| format!("{} 0 R ", 100 + k)).collect();
    let off: String = (0..N)
        .step_by(2)
        .map(|k| format!("{} 0 R ", 100 + k))
        .collect();
    let kids: String = (0..N).map(|k| format!("{} 0 R ", first + k)).collect();
    let mut bodies: Vec<(u32, Vec<u8>)> = vec![
        (
            1,
            format!(
                "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{refs}] /D << /OFF \
                 [{off}] /Order [{refs}] >> >> >>"
            )
            .into_bytes(),
        ),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {N} >>").into_bytes(),
        ),
        (
            5,
            b"<< /Length 31 >>\nstream\n/OC /a BDC 0 g 0 0 1 1 re f EMC\nendstream".to_vec(),
        ),
    ];
    for k in 0..N {
        bodies.push((
            100 + k,
            format!("<< /Type /OCG /Name (L{k}) >>").into_bytes(),
        ));
        bodies.push((
            first + k,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 5 0 R \
                 /Resources << /Properties << /a {} 0 R >> >> >>",
                100 + k
            )
            .into_bytes(),
        ));
    }
    let objects: Vec<(u32, u16, &[u8])> =
        bodies.iter().map(|(n, b)| (*n, 0, b.as_slice())).collect();
    let limits = Limits {
        entries: 200_000,
        ..Limits::default()
    };
    let source = Document::open(Bytes::from(flat("1.7", &objects)), &limits).expect("bomb opens");
    if build_only() {
        return String::new();
    }
    let options = FormOptions::new(FormGroup::Drop);
    let t = Instant::now();
    let mut target = Document::new(V17, &limits).expect("target");
    let pages: Vec<usize> = (1..=N as usize).collect();
    Transfer::new(&source)
        .forms(&mut target, &pages, &options)
        .expect("transfer");
    let one = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let mut target = Document::new(V17, &limits).expect("target");
    let mut transfer = Transfer::new(&source);
    for page in 1..=N as usize {
        transfer
            .forms(&mut target, &[page], &options)
            .expect("transfer");
    }
    format!(
        "10⁴ pages with an OCG of their own: one call {one:.2} s, one call per page {:.2} s",
        t.elapsed().as_secs_f64()
    )
}

/// Group profiles that give no output for a long time (security review Zh1): 1 000 pages, each with
/// its own profile — 45 000 empty stored Flate blocks (225 KB without output), then 300 KB;
/// `file_bytes` by default (256 MiB). Fast header reads charge the input and the output against the
/// call budget — the refusal `pdf.limit`, the time — one pass over the file.
fn slow_group_profiles() -> String {
    const PAGES: u32 = 1000;
    let first = 1_100_000u32;
    let mut data = vec![0u8; 300_000];
    data[16..20].copy_from_slice(b"RGB ");
    let kids: String = (0..PAGES).map(|k| format!("{} 0 R ", first + k)).collect();
    let mut bodies: Vec<(u32, Vec<u8>)> = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>").into_bytes(),
        ),
    ];
    for k in 0..PAGES {
        data[299_996..].copy_from_slice(&k.to_be_bytes());
        let packed = zlib(&data);
        let mut flate = packed[..2].to_vec();
        for _ in 0..45_000 {
            flate.extend_from_slice(&[0, 0, 0, 0xFF, 0xFF]);
        }
        flate.extend_from_slice(&packed[2..]);
        let mut profile = format!(
            "<< /N 3 /Filter /FlateDecode /Length {} >>\nstream\n",
            flate.len()
        )
        .into_bytes();
        profile.extend_from_slice(&flate);
        profile.extend_from_slice(b"\nendstream");
        bodies.push((100 + k, profile));
        bodies.push((
            first + k,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Group << /S \
                 /Transparency /CS [/ICCBased {} 0 R] >> >>",
                100 + k
            )
            .into_bytes(),
        ));
    }
    let objects: Vec<(u32, u16, &[u8])> =
        bodies.iter().map(|(n, b)| (*n, 0, b.as_slice())).collect();
    let file = flat("1.7", &objects);
    let size = file.len();
    let source = Document::open(Bytes::from(file), &Limits::default()).expect("bomb opens");
    if build_only() {
        return String::new();
    }
    let pages: Vec<usize> = (1..=PAGES as usize).collect();
    let t = Instant::now();
    let mut target = Document::new(V17, &Limits::default()).expect("target");
    let result =
        Transfer::new(&source).forms(&mut target, &pages, &FormOptions::new(FormGroup::Isolate));
    format!(
        "1 000 group profiles of 225 KB of empty blocks, file {size} B: {} in {:.2} s",
        match result {
            Ok(_) => "успех".to_string(),
            Err(error) => format!("{} ({})", error.code(), error.message),
        },
        t.elapsed().as_secs_f64()
    )
}

/// Repeats in the contribution of the layers, two sources interleaved (S-1 of the repeated review
/// of the edits of part 1): each has 10 pages with its own OCG, in `/D` — `/Locked` of 10⁵ repeats
/// of the first page's OCG and an `/Order` of the same 10⁵ repeats and all the OCGs. The calls by
/// page: A1 B1 A2 B2 …, so that block A is not the last in the target's lists.
fn interleaved_repeats() -> String {
    const PAGES: u32 = 10;
    const REPEATS: usize = 100_000;
    let first = 1_100_000u32;
    let limits = Limits::default();
    let make = |tag: char| {
        let ocgs: String = (0..PAGES).map(|k| format!("{} 0 R ", 100 + k)).collect();
        let repeats = "100 0 R ".repeat(REPEATS);
        let kids: String = (0..PAGES).map(|k| format!("{} 0 R ", first + k)).collect();
        let mut bodies: Vec<(u32, Vec<u8>)> = vec![
            (
                1,
                format!(
                    "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{ocgs}] /D << \
                     /Order [{repeats}{ocgs}] /Locked [{repeats}] >> >> >>"
                )
                .into_bytes(),
            ),
            (
                2,
                format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>").into_bytes(),
            ),
            (
                5,
                b"<< /Length 31 >>\nstream\n/OC /a BDC 0 g 0 0 1 1 re f EMC\nendstream".to_vec(),
            ),
        ];
        for k in 0..PAGES {
            bodies.push((
                100 + k,
                format!("<< /Type /OCG /Name ({tag}{k}) >>").into_bytes(),
            ));
            bodies.push((
                first + k,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 5 0 R \
                     /Resources << /Properties << /a {} 0 R >> >> >>",
                    100 + k
                )
                .into_bytes(),
            ));
        }
        let objects: Vec<(u32, u16, &[u8])> =
            bodies.iter().map(|(n, b)| (*n, 0, b.as_slice())).collect();
        Document::open(Bytes::from(flat("1.7", &objects)), &limits).expect("bomb opens")
    };
    let (a, b) = (make('A'), make('B'));
    if build_only() {
        return String::new();
    }
    let options = FormOptions::new(FormGroup::Drop);
    let t = Instant::now();
    let mut target = Document::new(V17, &limits).expect("target");
    let (mut first_input, mut second_input) = (Transfer::new(&a), Transfer::new(&b));
    for page in 1..=PAGES as usize {
        for transfer in [&mut first_input, &mut second_input] {
            transfer
                .forms(&mut target, &[page], &options)
                .expect("transfer");
        }
    }
    let elapsed = t.elapsed().as_secs_f64();
    let deref = |object: Option<&Object>| -> Option<Object> {
        match object? {
            Object::Ref(id) => match &target.get(*id).ok()??.body {
                Body::Object(object) => Some(object.clone()),
                Body::Stream(_) => None,
            },
            other => Some(other.clone()),
        }
    };
    let length = |key: &[u8]| {
        let Some(Object::Dict(props)) = deref(target.catalog().get(b"OCProperties")) else {
            return 0;
        };
        let Some(Object::Dict(d)) = deref(props.get(b"D")) else {
            return 0;
        };
        match deref(d.get(key)) {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        }
    };
    format!(
        "2 источника по {PAGES} страниц, 10⁵ повторов в /Locked и /Order, вызовы вперемежку: \
         /Locked {}, /Order {} за {elapsed:.2} с",
        length(b"Locked"),
        length(b"Order")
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

/// Own render of a page at 36 dpi, MediaBox, printable annotations; a refusal — the code, for
/// `render.not_ready` — with the list of the not-ready (the class 'the same refusal').
fn own_detail(doc: &Document, number: usize) -> Result<Raster, String> {
    let page = doc
        .page(number)
        .ok_or("нет страницы")?
        .map_err(|e| e.code().to_string())?;
    match ifpdf_render::render(doc, &page, &Options::new(DPI)) {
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
