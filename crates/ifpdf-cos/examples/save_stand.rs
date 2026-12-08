//! The write stand (brief S1-25, A4, A5, A8, A9). The kinds and measurements of appending
//! (`incremental`, `probe-incremental`, `million-incremental`, `big-200` by appending) are the
//! product example `pdfe-incremental` `incremental_stand` (brief S1-51, T1).
//!
//! Run: `cargo run --release -p ifpdf-cos --example save_stand -- <list> <kinds> --out <folder>
//! [--gs] [--classes <corpus.csv S1-10>]`.
//! - list — lines 'path'; files from `corpus-private/prod/` are signed `prod-N`: for them the CSV
//!   has only codes, classes, numbers and equality — no error texts, gs reasons or page text;
//! - kinds separated by commas (see [`Kind`]); a line per file and kind goes to
//!   `<folder>/<kind>.csv` right after the file, finished files are skipped (the stand is
//!   resumable);
//! - `--gs` — foreign readers (A5): the gs class of the output (rules of `gs_stand`), rendering
//!   `png16m` at 36 dpi per page and `pdftotext`; the results of inputs and outputs go to
//!   `<folder>/gs_in.csv` and `gs_out.csv` (outputs by the SHA-256 of the bytes). External programs
//!   run one process at a time, with a time limit;
//! - `--bombs <name>` — the A8 measurement of one case (time; memory peak — `/usr/bin/time -l`).
//!
//! The summary goes to stderr.
//!
//! `--out <folder>` is required (S1-82): the stand has no default output folder; without it or
//! without its value — the usage line and exit code 2, nothing written. `--bombs` needs no `--out`.
//! The former layout — `--out <main checkout>/corpus-private/s125`.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ifpdf_cos::testing::compare::{self, Report};
use ifpdf_cos::{
    Bytes, Dict, Entry, File, Layout, Limits, Name, ObjId, Object, Put, SaveOptions, SectionKind,
    Store, Version,
};
use sha2::{Digest, Sha256};

#[path = "common/gs_classes.rs"]
mod gs_classes;

const GS: &str = "/opt/homebrew/bin/gs";
const PDFTOTEXT: &str = "/opt/homebrew/bin/pdftotext";
/// Time limit of one gs or `pdftotext` process.
const TIMEOUT: Duration = Duration::from_secs(300);

/// Write kind of the stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    /// Full `Classic` without edits.
    Classic,
    /// 'Rewrite everything' (the coordinator's decision, item 7): `edit` of every live object, full
    /// `Classic`.
    ClassicAll,
    /// Full `Auto` without edits.
    Auto,
    /// Full `Compact` without edits.
    Compact,
    /// 'Rewrite everything', full `Compact`.
    CompactAll,
    /// Trial edit A4 (`/PDFEProbe` in the catalog and a new `Plain` stream), full `Auto`.
    ProbeAuto,
}

/// Edit before writing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Edit {
    None,
    All,
    Probe,
}

impl Kind {
    fn parse(name: &str) -> Option<Kind> {
        Some(match name {
            "classic" => Kind::Classic,
            "classic-all" => Kind::ClassicAll,
            "auto" => Kind::Auto,
            "compact" => Kind::Compact,
            "compact-all" => Kind::CompactAll,
            "probe-auto" => Kind::ProbeAuto,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Classic => "classic",
            Kind::ClassicAll => "classic-all",
            Kind::Auto => "auto",
            Kind::Compact => "compact",
            Kind::CompactAll => "compact-all",
            Kind::ProbeAuto => "probe-auto",
        }
    }

    fn options(self) -> SaveOptions {
        match self {
            Kind::Classic | Kind::ClassicAll => SaveOptions {
                layout: Layout::Classic,
                ..SaveOptions::default()
            },
            Kind::Auto | Kind::ProbeAuto => SaveOptions::default(),
            Kind::Compact | Kind::CompactAll => SaveOptions {
                layout: Layout::Compact,
                ..SaveOptions::default()
            },
        }
    }

    fn edit(self) -> Edit {
        match self {
            Kind::Classic | Kind::Auto | Kind::Compact => Edit::None,
            Kind::ClassicAll | Kind::CompactAll => Edit::All,
            Kind::ProbeAuto => Edit::Probe,
        }
    }
}

const COLUMNS: [&str; 28] = [
    "файл",
    "вид исходника",
    "секций",
    "запись",
    "ошибка",
    "вход байт",
    "выход байт",
    "/Size входа",
    "/Size выхода",
    "живых",
    "сырых",
    "переписано",
    "не правились",
    "отброшено: линеаризация",
    "pdf.linearization",
    "отброшено: /ObjStm",
    "отброшено: потоки xref",
    "отброшено: не живые",
    "исчезли предупреждения",
    "сверка",
    "одни байты",
    "идемпотентна",
    "/ID входа",
    "запись мкс",
    "open и get мкс",
    "gs вход и выход",
    "отрисовка",
    "текст",
];

struct Args {
    list: PathBuf,
    kinds: Vec<Kind>,
    gs: bool,
    classes: Option<PathBuf>,
    out: PathBuf,
    bombs: Option<String>,
}

fn parse_args() -> Option<Args> {
    let mut args = std::env::args().skip(1);
    let mut positional = Vec::new();
    let mut gs = false;
    let mut classes = None;
    let mut out = None;
    let mut bombs = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--gs" => gs = true,
            "--classes" => classes = Some(PathBuf::from(args.next()?)),
            "--out" => out = Some(PathBuf::from(args.next()?)),
            "--bombs" => bombs = Some(args.next()?),
            _ => positional.push(arg),
        }
    }
    if let Some(name) = bombs {
        return Some(Args {
            list: PathBuf::new(),
            kinds: Vec::new(),
            gs,
            classes,
            out: out.unwrap_or_default(),
            bombs: Some(name),
        });
    }
    let out = out?;
    let [list, kinds] = <[String; 2]>::try_from(positional).ok()?;
    let kinds = kinds
        .split(',')
        .map(Kind::parse)
        .collect::<Option<Vec<_>>>()?;
    Some(Args {
        list: PathBuf::from(list),
        kinds,
        gs,
        classes,
        out,
        bombs: None,
    })
}

fn main() {
    let Some(args) = parse_args() else {
        eprintln!(
            "usage: save_stand <list> <kind>[,<kind>…] --out <folder> [--gs] [--classes <csv>] | --bombs <name>"
        );
        std::process::exit(2);
    };
    if let Some(name) = &args.bombs {
        bombs(name);
        return;
    }
    if let Err(error) = std::fs::create_dir_all(args.out.join("tmp")) {
        eprintln!("{}: {error}", args.out.display());
        std::process::exit(2);
    }
    let text = std::fs::read_to_string(&args.list).unwrap_or_else(|error| {
        eprintln!("{}: {error}", args.list.display());
        std::process::exit(2);
    });
    let paths: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    let mut readers = args.gs.then(|| Readers::new(&args, &paths));
    let mut done: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
    for kind in &args.kinds {
        done.insert(
            kind.name(),
            labels_in(&args.out.join(format!("{}.csv", kind.name()))),
        );
    }
    let mut totals: BTreeMap<&'static str, Totals> = BTreeMap::new();
    for path in paths {
        let label = label(path);
        let pending: Vec<Kind> = args
            .kinds
            .iter()
            .copied()
            .filter(|kind| {
                !done
                    .get(kind.name())
                    .is_some_and(|labels| labels.contains(&label))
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
        let read_time = open_and_get(&bytes);
        for kind in pending {
            let mut row = run(kind, &bytes, &label, readers.as_mut(), &args.out);
            row.read_time = read_time;
            let totals = totals.entry(kind.name()).or_default();
            totals.add(&row);
            append(
                &args.out.join(format!("{}.csv", kind.name())),
                &row.fields(&label),
            );
        }
    }
    for (kind, totals) in totals {
        eprintln!("{kind}: {totals}");
    }
}

/// File signature: `prod-N` for production files, the path for the others.
fn label(path: &str) -> String {
    if path.contains("/corpus-private/prod/") {
        return Path::new(path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    path.to_string()
}

fn private(label: &str) -> bool {
    label.starts_with("prod-")
}

/// Signatures of files already written to the CSV of the kind.
fn labels_in(path: &Path) -> BTreeSet<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeSet::new();
    };
    text.lines()
        .skip(1)
        .filter_map(|line| parse_csv(line).into_iter().next())
        .collect()
}

/// Append a CSV row (with a header for a new file) and flush to disk.
fn append(path: &Path, fields: &[String]) {
    let fresh = !path.exists();
    let mut text = String::new();
    if fresh {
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

/// A CSV row by RFC 4180: fields with a comma, `;`, a quote or a line break are in quotes, a quote
/// is doubled; the end of a record is CRLF.
fn csv_row(out: &mut String, fields: &[String]) {
    let quoted = fields
        .iter()
        .map(|field| {
            if field.contains([',', ';', '"', '\n', '\r']) {
                format!("\"{}\"", field.replace('"', "\"\""))
            } else {
                field.clone()
            }
        })
        .collect::<Vec<_>>();
    let _ = write!(out, "{}\r\n", quoted.join(","));
}

/// Parse one CSV row (RFC 4180, no line breaks inside fields).
fn parse_csv(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.trim_end_matches(['\r', '\n']).chars().peekable();
    while let Some(char) = chars.next() {
        match (char, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', true) => quoted = false,
            ('"', false) if field.is_empty() => quoted = true,
            (',', false) => fields.push(std::mem::take(&mut field)),
            (char, _) => field.push(char),
        }
    }
    fields.push(field);
    fields
}

/// Result of a file and kind.
#[derive(Default)]
struct Row {
    source: String,
    sections: usize,
    status: &'static str,
    error: String,
    input_bytes: usize,
    output_bytes: usize,
    input_size: u32,
    output_size: u32,
    live: usize,
    raw: usize,
    rewritten: usize,
    unedited: usize,
    linearization: usize,
    linearization_warnings: usize,
    object_streams: usize,
    xref_streams: usize,
    not_live: usize,
    vanished: String,
    compared: String,
    deterministic: &'static str,
    idempotent: &'static str,
    /// The input has /ID — an array of two strings (direct or by reference).
    id: bool,
    save_time: Duration,
    read_time: Duration,
    gs: String,
    render: String,
    text: String,
}

impl Row {
    fn fields(&self, label: &str) -> Vec<String> {
        vec![
            label.to_string(),
            self.source.clone(),
            self.sections.to_string(),
            self.status.to_string(),
            self.error.clone(),
            self.input_bytes.to_string(),
            self.output_bytes.to_string(),
            self.input_size.to_string(),
            self.output_size.to_string(),
            self.live.to_string(),
            self.raw.to_string(),
            self.rewritten.to_string(),
            self.unedited.to_string(),
            self.linearization.to_string(),
            self.linearization_warnings.to_string(),
            self.object_streams.to_string(),
            self.xref_streams.to_string(),
            self.not_live.to_string(),
            self.vanished.clone(),
            self.compared.clone(),
            self.deterministic.to_string(),
            self.idempotent.to_string(),
            if self.id { "да" } else { "нет" }.to_string(),
            self.save_time.as_micros().to_string(),
            self.read_time.as_micros().to_string(),
            self.gs.clone(),
            self.render.clone(),
            self.text.clone(),
        ]
    }
}

/// Summary of the kind.
#[derive(Default)]
struct Totals {
    files: usize,
    written: usize,
    refused: usize,
    failed_checks: usize,
    input: u64,
    output: u64,
    save: Duration,
    read: Duration,
    slowest: (Duration, String),
    linearization: usize,
    warnings: usize,
}

impl Totals {
    fn add(&mut self, row: &Row) {
        self.files += 1;
        match row.status {
            "да" => self.written += 1,
            _ => self.refused += 1,
        }
        if row.status == "да" && row.compared != "да" {
            self.failed_checks += 1;
        }
        self.input += row.input_bytes as u64;
        self.output += row.output_bytes as u64;
        self.save += row.save_time;
        self.read += row.read_time;
        if row.save_time > self.slowest.0 {
            self.slowest = (row.save_time, row.error.clone());
        }
        self.linearization += usize::from(row.linearization > 0);
        self.warnings += row.linearization_warnings;
    }
}

impl std::fmt::Display for Totals {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "files {}, written {}, refusals {}, check failed {}, output/input {:.4}, write {:.3} s (longest {:.3} s), open+get {:.3} s, linearization dropped for {}, pdf.linearization {}",
            self.files,
            self.written,
            self.refused,
            self.failed_checks,
            self.output as f64 / self.input.max(1) as f64,
            self.save.as_secs_f64(),
            self.slowest.0.as_secs_f64(),
            self.read.as_secs_f64(),
            self.linearization,
            self.warnings,
        )
    }
}

/// Time of `open` and `get` of all live entries (A9: the ratio of writing to reading).
fn open_and_get(bytes: &[u8]) -> Duration {
    let started = Instant::now();
    let Ok(file) = File::open(Bytes::from(bytes.to_vec()), &Limits::default()) else {
        return started.elapsed();
    };
    for id in live(&file) {
        let _ = file.get(id);
    }
    started.elapsed()
}

fn live(file: &File) -> Vec<ObjId> {
    file.index()
        .entries
        .iter()
        .filter_map(|(&number, entry)| match entry {
            Entry::Direct { r#gen, .. } => Some(ObjId::new(number, *r#gen)),
            Entry::Packed { .. } => Some(ObjId::new(number, 0)),
            _ => None,
        })
        .collect()
}

/// Writing one file in one kind and the checks of A4 (and A5 with `--gs`).
fn run(kind: Kind, bytes: &[u8], label: &str, readers: Option<&mut Readers>, out: &Path) -> Row {
    let mut row = Row {
        input_bytes: bytes.len(),
        status: "нет",
        deterministic: "—",
        idempotent: "—",
        ..Row::default()
    };
    let error_text = |error: &ifpdf_cos::Error| {
        if private(label) {
            error.code().to_string()
        } else {
            error.to_string()
        }
    };
    let input = match File::open(Bytes::from(bytes.to_vec()), &Limits::default()) {
        Ok(file) => file,
        Err(error) => {
            row.error = format!("вход: {}", error_text(&error));
            return row;
        }
    };
    row.source = match input
        .index()
        .revisions
        .first()
        .map(|revision| revision.kind)
    {
        Some(SectionKind::Table) => "таблица",
        Some(SectionKind::Stream(_)) => "поток",
        Some(SectionKind::Hybrid { .. }) => "гибрид",
        Some(SectionKind::Rebuilt) => "перестроена",
        None => "",
    }
    .into();
    row.sections = input.index().revisions.len();
    row.input_size = input.index().size;
    row.live = live(&input).len();
    let missing = compare::linearization(&input);
    let input_id = first_id(&input);
    row.id = input_id.is_some();
    let mut store = Store::from_file(input);
    if kind.edit() == Edit::Probe
        && let Err(error) = compare::probe(&mut store)
    {
        row.status = "отказ";
        row.error = format!("пробная правка: {}", error_text(&error));
        return row;
    }
    if kind.edit() == Edit::All {
        let ids = store.file().map(live).unwrap_or_default();
        for id in ids {
            if store.edit(id, |_| Ok(())).is_err() {
                row.unedited += 1;
            }
        }
    }
    let options = kind.options();
    let started = Instant::now();
    let saved = store.save(&options);
    row.save_time = started.elapsed();
    let saved = match saved {
        Ok(saved) => saved,
        Err(error) => {
            row.status = "отказ";
            row.error = error_text(&error);
            return row;
        }
    };
    row.status = "да";
    row.output_bytes = saved.bytes.len();
    row.raw = saved.summary.raw;
    row.rewritten = saved.summary.rewritten;
    row.linearization = saved.summary.dropped.linearization.len();
    row.linearization_warnings = saved
        .warnings
        .iter()
        .filter(|warning| warning.code == "pdf.linearization")
        .count();
    row.object_streams = saved.summary.dropped.object_streams;
    row.xref_streams = saved.summary.dropped.xref_streams;
    row.not_live = saved.summary.dropped.not_live;
    let output = match File::open(saved.bytes.clone(), &Limits::default()) {
        Ok(output) => output,
        Err(error) => {
            row.compared = format!("выход не открывается: {}", error_text(&error));
            return row;
        }
    };
    row.output_size = output.index().size;
    // In 'rewrite everything' what is dropped is not checked: edited candidates are written.
    let checked = compare::compare(&store, &output, &missing).and_then(|report: Report| {
        // Classic without edits — /Size of the input; Compact — plus the containers and the xref
        // stream.
        let expected = match saved.summary.layout {
            Layout::Compact => row.input_size as usize + saved.summary.object_streams + 1,
            _ => row.input_size as usize,
        };
        if kind.edit() == Edit::None && output.index().size as usize != expected {
            return Err(format!(
                "/Size выхода {} вместо {expected}",
                output.index().size
            ));
        }
        // The first part of /ID is the original one, if there was one (R6).
        if let Some(first) = &input_id
            && first_id(&output).as_ref() != Some(first)
        {
            return Err(String::from("первая часть /ID не равна исходной"));
        }
        Ok(report)
    });
    match checked {
        Ok(report) => {
            row.compared = "да".into();
            row.vanished = report
                .vanished
                .iter()
                .map(|(code, count)| format!("{code}:{count}"))
                .collect::<Vec<_>>()
                .join(";");
        }
        Err(error) => {
            row.compared = if private(label) {
                String::from("нет")
            } else {
                error
            };
        }
    }
    // Determinism: the same writing gives the same bytes; Classic without edits is idempotent.
    row.deterministic = match store.save(&options) {
        Ok(again) if again.bytes == saved.bytes => "да",
        _ => "нет",
    };
    if kind.edit() == Edit::None && saved.summary.layout == Layout::Classic {
        let reopened = File::open(saved.bytes.clone(), &Limits::default())
            .map(Store::from_file)
            .and_then(|store| store.save(&options));
        row.idempotent = match reopened {
            Ok(again) if again.bytes == saved.bytes => "да",
            _ => "нет",
        };
    }
    if let Some(readers) = readers {
        readers.compare(label, bytes, &saved.bytes, out, &mut row);
    }
    row
}

/// The first `/ID` row of the trailer: an array of two strings, direct or by reference.
fn first_id(file: &File) -> Option<Vec<u8>> {
    let resolved = match file.trailer().get(b"ID")? {
        Object::Ref(id) => match file.get(*id).ok().flatten()?.body.clone() {
            ifpdf_cos::Body::Object(object) => object,
            ifpdf_cos::Body::Stream(_) => return None,
        },
        other => other.clone(),
    };
    match resolved {
        Object::Array(items) => match items.as_slice() {
            [Object::Str(first), Object::Str(_)] => Some(first.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Foreign readers (A5): gs and `pdftotext`, one process at a time.
struct Readers {
    /// The gs class of the input from `S1-10/corpus.csv`: signature → class.
    classes: BTreeMap<String, String>,
    inputs: Cache,
    outputs: Cache,
    /// Rendering device: `png16m` if the gs PNG is deterministic, otherwise `ppmraw`.
    device: &'static str,
}

/// Results of the foreign readers for one file: gs class, reasons, rendering, text.
#[derive(Clone, Default)]
struct Seen {
    class: String,
    reasons: String,
    render: String,
    text: String,
}

/// Cache of results in the CSV: key → results.
struct Cache {
    path: PathBuf,
    rows: BTreeMap<String, Seen>,
}

impl Cache {
    fn load(path: PathBuf) -> Self {
        let mut rows = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            for line in text.lines() {
                let fields = parse_csv(line);
                if let [key, class, reasons, render, text] = fields.as_slice() {
                    rows.insert(
                        key.clone(),
                        Seen {
                            class: class.clone(),
                            reasons: reasons.clone(),
                            render: render.clone(),
                            text: text.clone(),
                        },
                    );
                }
            }
        }
        Self { path, rows }
    }

    fn insert(&mut self, key: String, seen: Seen) {
        let mut text = String::new();
        csv_row(
            &mut text,
            &[
                key.clone(),
                seen.class.clone(),
                seen.reasons.clone(),
                seen.render.clone(),
                seen.text.clone(),
            ],
        );
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut file| file.write_all(text.as_bytes()));
        if let Err(error) = written {
            eprintln!("{}: {error}", self.path.display());
        }
        self.rows.insert(key, seen);
    }
}

impl Readers {
    fn new(args: &Args, paths: &[&str]) -> Self {
        let mut classes = BTreeMap::new();
        if let Some(path) = &args.classes
            && let Ok(text) = std::fs::read_to_string(path)
        {
            for line in text.lines().skip(1) {
                let fields = parse_csv(line);
                if let [file, class, ..] = fields.as_slice() {
                    classes.insert(file.clone(), class.clone());
                }
            }
        }
        let device = png_deterministic(&args.out, paths);
        eprintln!("render: {device}");
        Self {
            classes,
            inputs: Cache::load(args.out.join("gs_in.csv")),
            outputs: Cache::load(args.out.join("gs_out.csv")),
            device,
        }
    }

    /// Results of the foreign readers for the input and the output; the row gets classes and
    /// equality.
    fn compare(&mut self, label: &str, input: &[u8], output: &[u8], out: &Path, row: &mut Row) {
        let tmp = out.join("tmp");
        let seen_in = match self.inputs.rows.get(label) {
            Some(seen) => seen.clone(),
            None => {
                let path = tmp.join("in.pdf");
                let seen = if std::fs::write(&path, input).is_ok() {
                    observe(&path, &tmp, self.device)
                } else {
                    Seen::default()
                };
                self.inputs.insert(label.to_string(), seen.clone());
                seen
            }
        };
        let key = hex(&Sha256::digest(output));
        let seen_out = match self.outputs.rows.get(&key) {
            Some(seen) => seen.clone(),
            None => {
                let path = tmp.join("out.pdf");
                let seen = if std::fs::write(&path, output).is_ok() {
                    observe(&path, &tmp, self.device)
                } else {
                    Seen::default()
                };
                self.outputs.insert(key, seen.clone());
                seen
            }
        };
        let class_in = self
            .classes
            .get(label)
            .cloned()
            .unwrap_or_else(|| seen_in.class.clone());
        row.gs = format!("{class_in} → {}", seen_out.class);
        if !private(label) && seen_out.reasons != seen_in.reasons {
            let _ = write!(row.gs, " ({})", seen_out.reasons);
        }
        row.render = if seen_in.render == seen_out.render {
            "равно".into()
        } else {
            format!(
                "разное: вход {}, выход {}",
                short(&seen_in.render),
                short(&seen_out.render)
            )
        };
        row.text = if seen_in.text == seen_out.text {
            "равно".into()
        } else {
            "разное".into()
        };
    }
}

fn short(render: &str) -> String {
    let pages = render.split(' ').count().saturating_sub(1);
    let code = render.split(' ').next().unwrap_or_default();
    format!("код {code}, страниц {pages}")
}

/// The gs class, rendering and text of the file `path`.
fn observe(path: &Path, tmp: &Path, device: &'static str) -> Seen {
    let target = path.to_string_lossy().into_owned();
    let (class, reasons) = gs_classes::ghostscript_with(&target, |file, no_annots| {
        let (code, stdout, stderr) = run_limited(
            Command::new(GS)
                .args(gs_classes::gs_args(no_annots))
                .arg(file),
            tmp,
        )?;
        Some((code, gs_classes::reasons(&stdout, &stderr)))
    });
    Seen {
        class,
        reasons: reasons.join(";"),
        render: render(path, tmp, device),
        text: text(path, tmp),
    }
}

/// gs rendering at 36 dpi: exit code and SHA-256 of every page in order.
fn render(path: &Path, tmp: &Path, device: &'static str) -> String {
    let pages = tmp.join("pages");
    let _ = std::fs::remove_dir_all(&pages);
    if std::fs::create_dir_all(&pages).is_err() {
        return String::from("нет папки");
    }
    let extension = if device == "png16m" { "png" } else { "ppm" };
    let pattern = pages.join(format!("%d.{extension}"));
    let mut command = Command::new(GS);
    command
        .args(["-dSAFER", "-dBATCH", "-dNOPAUSE", "-q"])
        .arg(format!("-sDEVICE={device}"))
        .arg("-r36")
        .arg("-o")
        .arg(&pattern)
        .arg(path);
    let code = run_limited(&mut command, tmp).map_or(-2, |(code, _, _)| code);
    let mut numbered: Vec<(u32, PathBuf)> = std::fs::read_dir(&pages)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let number = path.file_stem()?.to_str()?.parse().ok()?;
            Some((number, path))
        })
        .collect();
    numbered.sort();
    let mut result = code.to_string();
    for (_, page) in numbered {
        let digest = std::fs::read(&page).map(|bytes| hex(&Sha256::digest(bytes)));
        let _ = write!(
            result,
            " {}",
            digest.unwrap_or_default().get(..16).unwrap_or_default()
        );
    }
    result
}

/// `pdftotext -enc UTF-8 <file> -`: exit code and SHA-256 of the text.
fn text(path: &Path, tmp: &Path) -> String {
    let mut command = Command::new(PDFTOTEXT);
    command.args(["-enc", "UTF-8"]).arg(path).arg("-");
    match run_limited(&mut command, tmp) {
        Some((code, stdout, _)) => format!("{code} {}", hex(&Sha256::digest(stdout))),
        None => String::from("сбой"),
    }
}

/// A run with a time limit; the output goes through files, with no risk of filling the pipe.
fn run_limited(command: &mut Command, tmp: &Path) -> Option<(i32, Vec<u8>, Vec<u8>)> {
    let stdout_path = tmp.join("stdout");
    let stderr_path = tmp.join("stderr");
    let stdout = std::fs::File::create(&stdout_path).ok()?;
    let stderr = std::fs::File::create(&stderr_path).ok()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .ok()?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Some((-1, Vec::new(), b"timeout".to_vec()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    };
    Some((
        status.code().unwrap_or(-1),
        std::fs::read(&stdout_path).unwrap_or_default(),
        std::fs::read(&stderr_path).unwrap_or_default(),
    ))
}

/// Determinism of the gs PNG: the first 5 files of the list are drawn twice (brief, A5).
fn png_deterministic(out: &Path, paths: &[&str]) -> &'static str {
    let tmp = out.join("tmp");
    for path in paths
        .iter()
        .filter(|path| !path.contains("/corpus-private/prod/"))
        .take(5)
    {
        let first = render(Path::new(path), &tmp, "png16m");
        let second = render(Path::new(path), &tmp, "png16m");
        if first != second {
            eprintln!("gs PNG is not deterministic: {path}");
            return "ppmraw";
        }
    }
    "png16m"
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// A8 measurements (release): the time of one case; the memory peak is measured outside
/// (`/usr/bin/time -l`).
fn bombs(name: &str) {
    let big = Limits {
        entries: 2_000_000,
        chain_entries: 8_000_000,
        value_items: 4_000_000,
        items: 2_000_000,
        ..Limits::default()
    };
    let version = Version { major: 1, minor: 7 };
    let started = Instant::now();
    let report = match name {
        // 10⁶ small objects: full Classic.
        "million-classic" => {
            let store = million(&big, version);
            let built = started.elapsed();
            // `PDFE_STAGE`: `store` — assembly only; `noverify` — writing without the R14 check.
            let stage = std::env::var("PDFE_STAGE").unwrap_or_default();
            if stage == "store" {
                return println!("{name}: collected in {:.3} s", built.as_secs_f64());
            }
            let saved = store.save(&SaveOptions {
                layout: Layout::Classic,
                verify: stage != "noverify" && stage != "dump",
                ..SaveOptions::default()
            });
            if stage == "dump"
                && let Ok(saved) = &saved
            {
                let path = std::env::var("PDFE_DUMP").unwrap_or_default();
                if let Err(error) = std::fs::write(&path, &saved.bytes[..]) {
                    eprintln!("{path}: {error}");
                }
            }
            format!(
                "собрано {:.3} с, запись {:.3} с, {} байт",
                built.as_secs_f64(),
                (started.elapsed() - built).as_secs_f64(),
                saved.map_or(0, |saved| saved.bytes.len())
            )
        }
        // A dictionary of 10⁶ pairs: put and write.
        "dict-million" => {
            let mut store = Store::new(version, &big);
            let pairs = (0..1_000_000)
                .map(|index| (Name::new(format!("K{index}")), Object::Int(index)))
                .collect();
            let dict = Dict::from_pairs(pairs).unwrap_or_default();
            let made = started.elapsed();
            let id = store.add(Put::Object(Object::Dict(dict)));
            let put = started.elapsed() - made;
            let root = store.add(Put::Object(Object::Dict(Dict::default())));
            if let Ok(root) = root {
                let _ = store.set_trailer(Name::new("Root"), Some(Object::Ref(root)));
            }
            let before = started.elapsed();
            let saved = store.save(&SaveOptions {
                layout: Layout::Classic,
                ..SaveOptions::default()
            });
            format!(
                "put {:.3} s ({}), write {:.3} s ({})",
                put.as_secs_f64(),
                id.is_ok(),
                (started.elapsed() - before).as_secs_f64(),
                saved.is_ok()
            )
        }
        // A chain of 10⁶ references: strip_unreachable without a stack overflow.
        "chain-million" => {
            let mut store = Store::new(version, &big);
            for number in 1..=1_000_000u32 {
                let next = if number < 1_000_000 {
                    Object::Array(vec![Object::Ref(ObjId::new(number + 1, 0))])
                } else {
                    Object::Null
                };
                let _ = store.add(Put::Object(next));
            }
            let _ = store.set_trailer(Name::new("Root"), Some(Object::Ref(ObjId::new(1, 0))));
            let before = started.elapsed();
            let saved = store.save(&SaveOptions {
                layout: Layout::Classic,
                strip_unreachable: true,
                ..SaveOptions::default()
            });
            format!(
                "strip and write {:.3} s ({})",
                (started.elapsed() - before).as_secs_f64(),
                saved.map(|saved| saved.summary.rewritten).unwrap_or(0)
            )
        }
        // Open the file `PDFE_LARGEST` with raised limits and read all live entries (`get`).
        "open-all" => {
            let path = std::env::var("PDFE_LARGEST").unwrap_or_default();
            let bytes = std::fs::read(&path).unwrap_or_default();
            let cache = std::env::var("PDFE_CACHE")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(big.cache_items);
            let limits = Limits {
                cache_items: cache,
                ..big
            };
            let opened = File::open(Bytes::from(bytes), &limits);
            let open = started.elapsed();
            let read = opened.as_ref().map(|file| {
                if std::env::var("PDFE_STAGE").unwrap_or_default() == "open" {
                    return 0;
                }
                live(file)
                    .into_iter()
                    .filter(|id| file.get(*id).is_ok())
                    .count()
            });
            format!(
                "open {:.3} s, get {:.3} s ({:?})",
                open.as_secs_f64(),
                (started.elapsed() - open).as_secs_f64(),
                read.map_err(|error| error.to_string())
            )
        }
        "largest" => {
            // The largest file of the corpus — the path is in `PDFE_LARGEST`.
            let path = std::env::var("PDFE_LARGEST").unwrap_or_default();
            let bytes = std::fs::read(&path).unwrap_or_default();
            let size = bytes.len();
            let opened = File::open(Bytes::from(bytes), &Limits::default());
            let before = started.elapsed();
            let saved = opened
                .map(Store::from_file)
                .and_then(|store| store.save(&SaveOptions::default()));
            format!(
                "input {size} bytes, write {:.3} s ({})",
                (started.elapsed() - before).as_secs_f64(),
                saved.map_or(0, |saved| saved.bytes.len())
            )
        }
        // 10⁶ objects: full Compact.
        "million-compact" => {
            let store = million(&big, version);
            let built = started.elapsed();
            let saved = store.save(&SaveOptions {
                layout: Layout::Compact,
                ..SaveOptions::default()
            });
            format!(
                "собрано {:.3} с, запись {:.3} с, {} байт",
                built.as_secs_f64(),
                (started.elapsed() - built).as_secs_f64(),
                saved.map_or(0, |saved| saved.bytes.len())
            )
        }
        // A 200 MiB synthetic: a 200 MiB content stream; a full write with an edit.
        "big-200" => {
            let data = vec![b' '; 200 << 20];
            let mut content = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
            content.extend_from_slice(&data);
            content.extend_from_slice(b"\nendstream");
            drop(data);
            let bytes = ifpdf_cos::testing::document(&[
                ifpdf_cos::testing::CATALOG.to_vec(),
                ifpdf_cos::testing::PAGES.to_vec(),
                ifpdf_cos::testing::page("4 0 R", ""),
                content,
            ]);
            let size = bytes.len();
            let options = SaveOptions::default();
            let before = started.elapsed();
            let result = File::open(Bytes::from(bytes), &Limits::default())
                .map(Store::from_file)
                .and_then(|mut store| {
                    ifpdf_cos::testing::compare::probe(&mut store)?;
                    store.save(&options)
                });
            format!(
                "input {size} bytes, write {:.3} s ({})",
                (started.elapsed() - before).as_secs_f64(),
                result.map_or_else(
                    |error| error.to_string(),
                    |saved| saved.bytes.len().to_string()
                )
            )
        }
        _ => format!("unknown measurement {name}"),
    };
    println!(
        "{name}: {report}; total {:.3} s",
        started.elapsed().as_secs_f64()
    );
}

/// 10⁶ small objects and a catalog.
fn million(limits: &Limits, version: Version) -> Store {
    let mut store = Store::new(version, limits);
    let catalog = Dict::from_pairs(vec![(
        Name::new("Type"),
        Object::Name(Name::new("Catalog")),
    )])
    .unwrap_or_default();
    if let Ok(root) = store.add(Put::Object(Object::Dict(catalog))) {
        let _ = store.set_trailer(Name::new("Root"), Some(Object::Ref(root)));
    }
    for index in 1..1_000_000i64 {
        let _ = store.add(Put::Object(Object::Array(vec![
            Object::Int(index),
            Object::Bool(true),
        ])));
    }
    store
}
