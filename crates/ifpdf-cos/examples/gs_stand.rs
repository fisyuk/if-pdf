//! The 'Ghostscript against us' stand (check A5 of brief S1-10).
//!
//! Run: `cargo run --release -p ifpdf-cos --example gs_stand -- <list> > result.csv`. The list is
//! lines 'path' or 'path<TAB>label'; the label is written to the CSV instead of the path.
//! Ghostscript is an external process (`GS`, by default `/opt/homebrew/bin/gs`), the command `gs
//! -dSAFER -dBATCH -dNOPAUSE -sDEVICE=nullpage <file>` without `-q`. The output is a CSV by RFC
//! 4180 in input order; the summary of the `open` time goes to stderr. The columns 'otkryt' … are
//! the reading by `Repair::off()`; the column `Gs` is the result of `Repair::gs()` (S1-61):
//! 'prochitan', 'otkryt' or 'net', the error code and the `pdf.repair_*` codes of the open.
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Entry, ErrorKind, File, Limits, ObjId, Repair};

#[path = "common/gs_classes.rs"]
mod gs_classes;

use gs_classes::ghostscript;

/// Decompression budget of one stream.
const BUDGET: usize = 64 * 1024 * 1024;

fn main() {
    let Some(list) = std::env::args().nth(1) else {
        eprintln!("usage: gs_stand <list>");
        std::process::exit(2);
    };
    let gs = std::env::var("GS").unwrap_or_else(|_| "/opt/homebrew/bin/gs".into());
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("{list}: {error}");
            std::process::exit(2);
        }
    };
    let mut out = String::new();
    row(
        &mut out,
        &[
            "файл",
            "gs",
            "причины gs",
            "открыт",
            "прочитан",
            "код ошибки",
            "текст ошибки",
            "объект",
            "предупреждения open",
            "предупреждения get",
            "предупреждения decode",
            "decode: Limit и Unsupported",
            "Gs",
        ],
    );
    let mut total = Duration::ZERO;
    let mut slowest = (Duration::ZERO, String::new());
    for line in text.lines().filter(|line| !line.is_empty()) {
        let (path, label) = match line.split_once('\t') {
            Some((path, label)) => (path, label),
            None => (line, line),
        };
        let (class, reasons) = ghostscript(&gs, path);
        let (ours, gs_ours) = match std::fs::read(path) {
            Ok(bytes) => (
                ours(bytes.clone(), Repair::off()),
                ours(bytes, Repair::gs()),
            ),
            Err(error) => (
                Ours::failed(&error.to_string()),
                Ours::failed(&error.to_string()),
            ),
        };
        total += ours.time;
        if ours.time > slowest.0 {
            slowest = (ours.time, label.to_string());
        }
        row(
            &mut out,
            &[
                label,
                &class,
                &reasons.join(";"),
                yes(ours.opened),
                yes(ours.read),
                &ours.code,
                &ours.text,
                &ours.object,
                &join(&ours.open),
                &join(&ours.get),
                &join(&ours.decode),
                &join(&ours.other),
                &gs_ours.summary(),
            ],
        );
    }
    print!("{out}");
    eprintln!(
        "open: total {:.3} s, slowest {} — {:.3} s",
        total.as_secs_f64(),
        slowest.1,
        slowest.0.as_secs_f64()
    );
}

fn yes(value: bool) -> &'static str {
    if value { "да" } else { "нет" }
}

fn join(codes: &BTreeSet<String>) -> String {
    codes.iter().cloned().collect::<Vec<_>>().join(";")
}

/// A CSV row by RFC 4180: fields with a comma, `;`, a quote or a line break are in quotes, a quote
/// is doubled; the end of a record is CRLF.
fn row(out: &mut String, fields: &[&str]) {
    let quoted = fields
        .iter()
        .map(|field| {
            if field.contains([',', ';', '"', '\n', '\r']) {
                format!("\"{}\"", field.replace('"', "\"\""))
            } else {
                (*field).to_string()
            }
        })
        .collect::<Vec<_>>();
    let _ = write!(out, "{}\r\n", quoted.join(","));
}

struct Ours {
    opened: bool,
    read: bool,
    code: String,
    text: String,
    object: String,
    open: BTreeSet<String>,
    get: BTreeSet<String>,
    decode: BTreeSet<String>,
    other: BTreeSet<String>,
    time: Duration,
}

impl Ours {
    /// The result in one field: 'prochitan', 'otkryt' or 'net', the error code, the repair codes.
    fn summary(&self) -> String {
        let state = match (self.opened, self.read) {
            (_, true) => "прочитан",
            (true, false) => "открыт",
            (false, false) => "нет",
        };
        let repairs = self
            .open
            .iter()
            .filter(|code| code.starts_with("pdf.repair_"))
            .cloned()
            .collect::<Vec<_>>();
        [state.to_string(), self.code.clone(), repairs.join(";")]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn failed(text: &str) -> Self {
        Self {
            opened: false,
            read: false,
            code: "чтение файла".into(),
            text: text.into(),
            object: String::new(),
            open: BTreeSet::new(),
            get: BTreeSet::new(),
            decode: BTreeSet::new(),
            other: BTreeSet::new(),
            time: Duration::ZERO,
        }
    }
}

/// 'Otkryt' — `open` gave `Ok`; 'prochitan' — also `get` of every live entry is `Ok` and
/// `decode` of every stream is without `Malformed`. `Limit` and `Unsupported` from `decode` are
/// counted separately.
fn ours(bytes: Vec<u8>, repair: Repair) -> Ours {
    let started = Instant::now();
    let opened = File::open_with(Bytes::from(bytes), &Limits::default(), repair);
    let time = started.elapsed();
    let mut ours = Ours::failed("");
    ours.code.clear();
    ours.time = time;
    let file = match opened {
        Ok(file) => file,
        Err(error) => {
            ours.code = error.code().into();
            ours.text = error.message;
            ours.object = object(error.object);
            return ours;
        }
    };
    ours.opened = true;
    ours.open = file
        .warnings()
        .iter()
        .map(|warning| warning.code.to_string())
        .collect();
    let mut failure = None;
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let parsed = match file.get(id) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => {
                failure.get_or_insert(("get".into(), "живая запись без значения".into(), Some(id)));
                continue;
            }
            Err(error) => {
                failure.get_or_insert((error.code().to_string(), error.message, error.object));
                continue;
            }
        };
        ours.get.extend(
            parsed
                .warnings
                .iter()
                .map(|warning| warning.code.to_string()),
        );
        let Body::Stream(stream) = &parsed.body else {
            continue;
        };
        match file.decode(stream, BUDGET, &mut Work::new(usize::MAX), |_| {}) {
            Ok(decoded) => ours.decode.extend(
                decoded
                    .warnings
                    .iter()
                    .map(|warning| warning.code.to_string()),
            ),
            Err(error) if error.kind == ErrorKind::Malformed => {
                failure.get_or_insert((error.code().to_string(), error.message, error.object));
            }
            Err(error) => {
                ours.other
                    .insert(format!("{}: {}", error.code(), error.message));
            }
        }
    }
    match failure {
        None => ours.read = true,
        Some((code, text, id)) => {
            ours.code = code;
            ours.text = text;
            ours.object = object(id);
        }
    }
    ours
}

fn object(id: Option<ObjId>) -> String {
    id.map(|id| format!("{} {}", id.num, id.r#gen))
        .unwrap_or_default()
}
