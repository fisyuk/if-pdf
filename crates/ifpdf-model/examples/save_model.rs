//! The model stand on write outputs (brief S1-25, A4 and A8 of part 4).
//!
//! Run: `cargo run --release -p ifpdf-model --example save_model -- <list> <kinds> --out <folder>`
//! or `-- --bombs <name>`.
//! - list — lines 'path'; files from `corpus-private/prod/` are signed `prod-N`: for them the CSV
//!   has only codes and numbers;
//! - kinds separated by commas: `classic`, `auto`, `compact`, `classic-all`, `compact-all`,
//!   `probe-auto` (as for `save_stand` of `ifpdf-cos`); the appending kinds `incremental`,
//!   `probe-incremental` — the product example `pdfe-incremental` `save_model_incremental` (brief
//!   S1-51, T1);
//! - the input is opened by `Document::open`, `page(n)` of all pages — the result of the input. The
//!   output of a kind is written through `Document` (edits — by one `Document::batch`), and if the
//!   model does not open the input — through `Store`. The output is opened by `Document::open`: the
//!   open and `page(n)` of all pages give the same successes and errors (code, text, object) as the
//!   input; for the successful pages — the same MediaBox, CropBox, `/Rotate` and `/UserUnit`;
//! - for the kinds with edits — also the in-memory document after the edit: the same pages as the
//!   input (the model sees the edits, the open view is rebuilt);
//! - a line per file and kind — into `<folder>/<kind>.csv` right after the file, finished files are
//!   skipped (the stand is resumable).
//!
//! `--bombs <name>` — the A8 measurement of part 4 (release): `add-100000`, `pages-contents`,
//! `pages-rotate-batch`, `pages-rotate-each` (10,000 pages). The summary goes to stderr.
//!
//! `--out <folder>` is required (S1-82): the stand has no default output folder; without it or
//! without its value — the usage line and exit code 2, nothing written. `--bombs` needs no `--out`.
//! The former layout — `--out <main checkout>/corpus-private/s125/model`.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_cos::{Entry, File};
use ifpdf_model::{
    Batch, Bytes, Dict, Document, Error, Layout, Limits, Name, ObjId, Object, Put, SaveOptions,
    Saved, Store, StreamData,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Classic,
    Auto,
    Compact,
    ClassicAll,
    CompactAll,
    ProbeAuto,
}

impl Kind {
    const ALL: [Kind; 6] = [
        Kind::Classic,
        Kind::Auto,
        Kind::Compact,
        Kind::ClassicAll,
        Kind::CompactAll,
        Kind::ProbeAuto,
    ];

    fn name(self) -> &'static str {
        match self {
            Kind::Classic => "classic",
            Kind::Auto => "auto",
            Kind::Compact => "compact",
            Kind::ClassicAll => "classic-all",
            Kind::CompactAll => "compact-all",
            Kind::ProbeAuto => "probe-auto",
        }
    }

    fn options(self) -> SaveOptions {
        let layout = match self {
            Kind::Classic | Kind::ClassicAll => Layout::Classic,
            Kind::Auto | Kind::ProbeAuto => Layout::Auto,
            Kind::Compact | Kind::CompactAll => Layout::Compact,
        };
        SaveOptions {
            layout,
            ..SaveOptions::default()
        }
    }

    fn edit(self) -> Edit {
        match self {
            Kind::ClassicAll | Kind::CompactAll => Edit::All,
            Kind::ProbeAuto => Edit::Probe,
            _ => Edit::None,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Edit {
    None,
    /// 'Rewrite everything': `edit` of every object in use without changes.
    All,
    /// The A4 trial edit: `/PDFEProbe` in the catalog with a reference to a new `Plain` stream.
    Probe,
}

const COLUMNS: [&str; 12] = [
    "file",
    "kind",
    "input",
    "pages",
    "memory",
    "write",
    "output",
    "open_same",
    "pages_same",
    "pages_diff",
    "signature",
    "ms",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, name] = args.as_slice()
        && flag == "--bombs"
    {
        bombs(name);
        return;
    }
    let (Some(list), Some(kinds)) = (args.first(), args.get(1)) else {
        usage();
    };
    let kinds: Vec<Kind> = kinds
        .split(',')
        .map(|name| {
            Kind::ALL
                .into_iter()
                .find(|kind| kind.name() == name)
                .unwrap_or_else(|| {
                    eprintln!("unknown kind {name}");
                    std::process::exit(2);
                })
        })
        .collect();
    let Some(out) = args
        .iter()
        .position(|arg| arg == "--out")
        .and_then(|at| args.get(at + 1))
        .map(PathBuf::from)
    else {
        usage();
    };
    if let Err(error) = std::fs::create_dir_all(&out) {
        eprintln!("{}: {error}", out.display());
        std::process::exit(2);
    }
    let text = std::fs::read_to_string(list).unwrap_or_else(|error| {
        eprintln!("{list}: {error}");
        std::process::exit(2);
    });
    let mut done: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
    for kind in &kinds {
        done.insert(kind.name(), labels_in(&csv_path(&out, *kind)));
    }
    let mut totals: BTreeMap<&'static str, Totals> = BTreeMap::new();
    for path in text.lines().filter(|line| !line.is_empty()) {
        let label = label(path);
        let pending: Vec<Kind> = kinds
            .iter()
            .copied()
            .filter(|kind| {
                !done
                    .get(kind.name())
                    .is_some_and(|set| set.contains(&label))
            })
            .collect();
        if pending.is_empty() {
            continue;
        }
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("{label}: {error}");
                continue;
            }
        };
        let input = Outcome::of(&bytes);
        for kind in pending {
            let row = run(kind, &bytes, &input);
            totals.entry(kind.name()).or_default().add(&row);
            append(&csv_path(&out, kind), &row.fields(&label, kind));
        }
    }
    for (kind, totals) in totals {
        eprintln!("{kind}: {totals}");
    }
}

/// Usage line and exit code 2.
fn usage() -> ! {
    eprintln!("usage: save_model <list> <kind>[,<kind>…] --out <folder> | --bombs <name>");
    std::process::exit(2);
}

fn csv_path(out: &Path, kind: Kind) -> PathBuf {
    out.join(format!("{}.csv", kind.name()))
}

fn label(path: &str) -> String {
    if path.contains("/corpus-private/prod/") {
        return Path::new(path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    path.to_string()
}

fn labels_in(path: &Path) -> BTreeSet<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeSet::new();
    };
    text.lines().skip(1).filter_map(first_field).collect()
}

/// The first field of a CSV line (the path may be in quotes).
fn first_field(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix('"') {
        let mut field = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    return Some(field);
                }
            } else {
                field.push(c);
            }
        }
        return None;
    }
    line.split(',').next().map(str::to_string)
}

fn append(path: &Path, fields: &[String]) {
    let mut text = String::new();
    if !path.exists() {
        csv_row(&mut text, &COLUMNS.map(String::from));
    }
    csv_row(&mut text, fields);
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_data()
        });
    if let Err(error) = written {
        eprintln!("{}: {error}", path.display());
        std::process::exit(1);
    }
}

fn csv_row(out: &mut String, fields: &[String]) {
    let quoted: Vec<String> = fields
        .iter()
        .map(|field| {
            if field.contains([',', ';', '"', '\n', '\r']) {
                format!("\"{}\"", field.replace('"', "\"\""))
            } else {
                field.clone()
            }
        })
        .collect();
    let _ = write!(out, "{}\r\n", quoted.join(","));
}

/// An error result for comparison: code, text, object (the offset differs in the output).
fn error_key(error: &Error) -> String {
    format!(
        "{} {} {:?}",
        error.kind.code(),
        error.message,
        error.object.map(|id| (id.num, id.r#gen))
    )
}

/// The opening and the pages of a document.
#[derive(Clone, Debug, PartialEq)]
struct Outcome {
    open: Result<(), String>,
    /// Per page: boxes, rotation and `/UserUnit` or an error.
    pages: Vec<Result<String, String>>,
}

impl Outcome {
    fn of(bytes: &[u8]) -> Outcome {
        match Document::open(Bytes::from(bytes.to_vec()), &Limits::default()) {
            Ok(doc) => Outcome::of_document(&doc),
            Err(error) => Outcome {
                open: Err(error_key(&error)),
                pages: Vec::new(),
            },
        }
    }

    fn of_document(doc: &Document) -> Outcome {
        let pages = (1..=doc.page_count())
            .map(|number| match doc.page(number) {
                Some(Ok(page)) => Ok(format!(
                    "{:?} {:?} {} {}",
                    page.media_box(),
                    page.crop_box(),
                    page.rotate(),
                    page.user_unit()
                )),
                Some(Err(error)) => Err(error_key(&error)),
                None => Err("нет страницы".to_string()),
            })
            .collect();
        Outcome {
            open: Ok(()),
            pages,
        }
    }

    /// Equal pages and different ones.
    fn compare(&self, other: &Outcome) -> (usize, usize) {
        let same = self
            .pages
            .iter()
            .zip(&other.pages)
            .filter(|(a, b)| a == b)
            .count();
        let total = self.pages.len().max(other.pages.len());
        (same, total - same)
    }
}

/// A CSV line.
#[derive(Default)]
struct Line {
    input: String,
    pages: usize,
    /// The in-memory document after the edit equals the input: `1`, `0` or `-` (no edit or the
    /// model does not open the input).
    memory: String,
    write: String,
    output: String,
    open_same: bool,
    pages_same: usize,
    pages_diff: usize,
    signature: usize,
    ms: u128,
}

impl Line {
    fn fields(&self, label: &str, kind: Kind) -> Vec<String> {
        vec![
            label.to_string(),
            kind.name().to_string(),
            self.input.clone(),
            self.pages.to_string(),
            self.memory.clone(),
            self.write.clone(),
            self.output.clone(),
            u8::from(self.open_same).to_string(),
            self.pages_same.to_string(),
            self.pages_diff.to_string(),
            self.signature.to_string(),
            self.ms.to_string(),
        ]
    }
}

fn code_of(result: &Result<(), String>) -> String {
    match result {
        Ok(()) => "ok".to_string(),
        Err(text) => text.split(' ').next().unwrap_or_default().to_string(),
    }
}

fn run(kind: Kind, bytes: &[u8], input: &Outcome) -> Line {
    let started = Instant::now();
    let mut line = Line {
        input: code_of(&input.open),
        pages: input.pages.len(),
        memory: "-".to_string(),
        ..Line::default()
    };
    let saved = match Document::open(Bytes::from(bytes.to_vec()), &Limits::default()) {
        Ok(mut doc) => {
            let edited = match kind.edit() {
                Edit::None => Ok(()),
                Edit::All => doc.batch(|batch| {
                    rewrite_all(batch);
                    Ok(())
                }),
                Edit::Probe => doc.batch(|batch| probe(batch)),
            };
            if kind.edit() != Edit::None {
                line.memory = match &edited {
                    Ok(()) => u8::from(Outcome::of_document(&doc) == *input).to_string(),
                    Err(error) => error.kind.code().to_string(),
                };
            }
            edited.and_then(|()| doc.save(&kind.options()))
        }
        Err(_) => through_store(kind, bytes),
    };
    match saved {
        Ok(saved) => {
            line.write = "ok".to_string();
            line.signature = saved
                .warnings
                .iter()
                .filter(|warning| warning.code == "pdf.signature")
                .count();
            let output = Outcome::of(saved.bytes.as_ref());
            line.output = code_of(&output.open);
            line.open_same = output.open == input.open;
            (line.pages_same, line.pages_diff) = input.compare(&output);
        }
        Err(error) => line.write = error.kind.code().to_string(),
    }
    line.ms = started.elapsed().as_millis();
    line
}

/// Writing through `Store` when the model does not open the input.
fn through_store(kind: Kind, bytes: &[u8]) -> Result<Saved, Error> {
    let file = File::open(Bytes::from(bytes.to_vec()), &Limits::default())?;
    let mut store = Store::from_file(file);
    match kind.edit() {
        Edit::None => {}
        Edit::All => rewrite_all(&mut store),
        Edit::Probe => probe(&mut store)?,
    }
    store.save(&kind.options())
}

/// Editing and reading are shared by `Store` (writing without the model) and the model's `Batch`
/// handle.
trait Edits {
    fn store(&self) -> &Store;
    fn add(&mut self, value: Put) -> Result<ObjId, Error>;
    fn edit(
        &mut self,
        id: ObjId,
        f: impl FnOnce(&mut Put) -> Result<(), Error>,
    ) -> Result<(), Error>;
}

impl Edits for Store {
    fn store(&self) -> &Store {
        self
    }

    fn add(&mut self, value: Put) -> Result<ObjId, Error> {
        Store::add(self, value)
    }

    fn edit(
        &mut self,
        id: ObjId,
        f: impl FnOnce(&mut Put) -> Result<(), Error>,
    ) -> Result<(), Error> {
        Store::edit(self, id, f)
    }
}

impl Edits for Batch<'_> {
    fn store(&self) -> &Store {
        Batch::store(self)
    }

    fn add(&mut self, value: Put) -> Result<ObjId, Error> {
        Batch::add(self, value)
    }

    fn edit(
        &mut self,
        id: ObjId,
        f: impl FnOnce(&mut Put) -> Result<(), Error>,
    ) -> Result<(), Error> {
        Batch::edit(self, id, f)
    }
}

/// `edit` of every object in use without changes; service streams and objects with a `get` error
/// are not accepted by `edit` — they stay as they are.
fn rewrite_all(edits: &mut impl Edits) {
    let live: Vec<ObjId> = edits
        .store()
        .file()
        .map(|file| {
            file.index()
                .entries
                .iter()
                .filter_map(|(&number, entry)| match entry {
                    Entry::Direct { r#gen, .. } => Some(ObjId::new(number, *r#gen)),
                    Entry::Packed { .. } => Some(ObjId::new(number, 0)),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    for id in live {
        let _ = edits.edit(id, |_| Ok(()));
    }
}

/// The A4 trial edit.
fn probe(edits: &mut impl Edits) -> Result<(), Error> {
    let root = edits
        .store()
        .root()
        .ok_or_else(|| Error::new(ifpdf_model::ErrorKind::Malformed, "нет /Root"))?;
    let stream = edits.add(Put::Stream {
        dict: Dict::default(),
        data: StreamData::Plain(Bytes::from(b"PDF-E probe".to_vec())),
    })?;
    edits.edit(root, |put| {
        if let Put::Object(Object::Dict(dict)) = put {
            dict.insert(Name::new("PDFEProbe"), Object::Ref(stream));
        }
        Ok(())
    })
}

#[derive(Default)]
struct Totals {
    files: usize,
    written: usize,
    refused: BTreeMap<String, usize>,
    open_same: usize,
    pages: usize,
    pages_same: usize,
    memory_same: usize,
    memory_diff: usize,
    signature: usize,
    ms: u128,
}

impl Totals {
    fn add(&mut self, line: &Line) {
        self.files += 1;
        if line.write == "ok" {
            self.written += 1;
        } else {
            *self.refused.entry(line.write.clone()).or_default() += 1;
        }
        self.open_same += usize::from(line.open_same);
        self.pages += line.pages_same + line.pages_diff;
        self.pages_same += line.pages_same;
        match line.memory.as_str() {
            "1" => self.memory_same += 1,
            "-" => {}
            _ => self.memory_diff += 1,
        }
        self.signature += usize::from(line.signature > 0);
        self.ms += line.ms;
    }
}

impl std::fmt::Display for Totals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "files {}, written {}, refusals {:?}, open the same {}, pages {} (equal {}), in memory equal {} / not {}, with pdf.signature {}, {:.1} s",
            self.files,
            self.written,
            self.refused,
            self.open_same,
            self.pages,
            self.pages_same,
            self.memory_same,
            self.memory_diff,
            self.signature,
            self.ms as f64 / 1000.0
        )
    }
}

/// The A8 measurements of part 4 (release).
fn bombs(name: &str) {
    let started = Instant::now();
    match name {
        "add-100000" => {
            let limits = Limits {
                entries: 200_000,
                ..Limits::default()
            };
            let mut doc = Document::open(Bytes::from(pages(1)), &limits).unwrap_or_else(fail);
            let started = Instant::now();
            for index in 0..100_000i64 {
                doc.add(Put::Object(Object::Int(index)))
                    .unwrap_or_else(fail);
            }
            eprintln!("{name}: 10⁵ add — {:.3} s", started.elapsed().as_secs_f64());
        }
        "pages-contents" | "pages-rotate-batch" | "pages-rotate-each" => {
            let mut doc =
                Document::open(Bytes::from(pages(10_000)), &Limits::default()).unwrap_or_else(fail);
            eprintln!("{name}: open — {:.3} s", started.elapsed().as_secs_f64());
            let ids: Vec<ObjId> = (1..=doc.page_count())
                .filter_map(|number| doc.page(number)?.ok()?.id())
                .collect();
            let started = Instant::now();
            match name {
                "pages-contents" => {
                    let contents = doc
                        .add(Put::Stream {
                            dict: Dict::default(),
                            data: StreamData::Plain(Bytes::from(b"0 g 0 0 5 5 re f".to_vec())),
                        })
                        .unwrap_or_else(fail);
                    for id in &ids {
                        doc.edit(*id, |put| set(put, "Contents", Object::Ref(contents)))
                            .unwrap_or_else(fail);
                    }
                }
                "pages-rotate-batch" => {
                    doc.batch(|batch| {
                        for id in &ids {
                            batch.edit(*id, |put| set(put, "Rotate", Object::Int(90)))?;
                        }
                        Ok(())
                    })
                    .unwrap_or_else(fail);
                }
                _ => {
                    for id in &ids {
                        doc.edit(*id, |put| set(put, "Rotate", Object::Int(90)))
                            .unwrap_or_else(fail);
                    }
                }
            }
            eprintln!(
                "{name}: {} edits — {:.3} s",
                ids.len(),
                started.elapsed().as_secs_f64()
            );
            let rotated = (1..=doc.page_count())
                .filter(|&number| {
                    doc.page(number)
                        .and_then(Result::ok)
                        .is_some_and(|page| page.rotate() == 90)
                })
                .count();
            eprintln!("{name}: pages with /Rotate 90 — {rotated}");
            let replaced = (1..=doc.page_count())
                .filter(|&number| {
                    doc.page(number)
                        .and_then(Result::ok)
                        .and_then(|page| page.contents().ok())
                        .is_some_and(|read| {
                            read.value.first().and_then(|value| value.id())
                                != Some(ObjId::new(3, 0))
                        })
                })
                .count();
            eprintln!("{name}: pages with a new /Contents — {replaced}");
        }
        _ => {
            eprintln!("unknown case {name}");
            std::process::exit(2);
        }
    }
}

fn fail<T>(error: Error) -> T {
    eprintln!("error: {error:?}");
    std::process::exit(1);
}

fn set(put: &mut Put, key: &str, value: Object) -> Result<(), Error> {
    if let Put::Object(Object::Dict(dict)) = put {
        dict.insert(Name::new(key), value);
    }
    Ok(())
}

/// A file of `count` pages under one root with a shared content stream.
fn pages(count: u32) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let at = builder.obj(1, 0, b"<< /Type /Catalog /Pages 2 0 R >>");
    rows.push((1, Row::At(at, 0)));
    let kids: Vec<String> = (0..count)
        .map(|index| format!("{} 0 R", 4 + index))
        .collect();
    let root = format!(
        "<< /Type /Pages /Count {count} /Kids [{}] /MediaBox [0 0 200 100] /Resources << >> >>",
        kids.join(" ")
    );
    let at = builder.obj(2, 0, root.as_bytes());
    rows.push((2, Row::At(at, 0)));
    let data = b"0 g 0 0 20 20 re f";
    let mut contents = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
    contents.extend_from_slice(data);
    contents.extend_from_slice(b"\nendstream");
    let at = builder.obj(3, 0, &contents);
    rows.push((3, Row::At(at, 0)));
    for index in 0..count {
        let body = b"<< /Type /Page /Parent 2 0 R /Contents 3 0 R >>";
        let at = builder.obj(4 + index, 0, body);
        rows.push((4 + index, Row::At(at, 0)));
    }
    let xref = builder.table(&rows, &format!("/Size {} /Root 1 0 R", 4 + count));
    builder.startxref(xref);
    builder.0
}
