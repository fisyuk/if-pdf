//! The model and the full write of a repaired input by a list of files (brief S1-61, P2, step 7;
//! check (d)).
//!
//! Run: `cargo run --release -p ifpdf-model --example s161_doc -- <set> <list>`. The set: `off` —
//! `Repair::off()`, `gs` — `Repair::gs()`, `safe` — the default kinds
//! (`RepairKind::by_default`, brief S1-95, R1). The list is lines 'path' or 'path<TAB>label'; the label is written instead of
//! the path. Per file — a JSON line on stdout in list order:
//!
//! - `file`; `open` — the result of `File::open_with` (`ok`, an error code, `io`, `panic`);
//!   `xref_zero` — the number of `pdf.xref_zero` warnings of the open;
//! - `model` — the result of `Document::open_with` with the same set, for a refusal —
//!   `model_message`;
//! - `save` — the result of `Store::from_file(file).save(&SaveOptions::default())`: `ok` and `sha`
//!   (the SHA-256 of the output bytes) or an error code and `save_message`;
//! - for a written one — a comparison of values: the output opens with `File::open` (`off()`); for
//!   every input number whose `get` gives a body, the output's `get` with the generation of the
//!   output entry (T10) gives the same value, for a stream — the same data and the dictionary
//!   without `/Length`. `checked` — compared, `unreadable` — input numbers with a `get` error, by
//!   entry kind (`direct`, `packed`, `zero`), `differ` and `missing` — numbers (at most ten),
//!   `missing_kinds` — the kind of the missing ones: `objstm`, `xref`, `lin` (the linearization
//!   parameter dictionary), `zero` (an entry with offset 0), `other`; `reopen` — a refusal to open
//!   the output.
//!
//! The JSON is assembled by hand: no new dependencies.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ifpdf_cos::{Body, Bytes, Entry, File, Limits, ObjId, Object, Repair, SaveOptions, Store};
use ifpdf_model::Document;
use sha2::{Digest, Sha256};

/// Numbers in the lists `differ` and `missing` — at most.
const SHOWN: usize = 10;

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let repair = match args.first().map(String::as_str) {
        Some("off") => Repair::off(),
        Some("gs") => Repair::gs(),
        Some("safe") => Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default())),
        _ => usage(),
    };
    let Some(list) = args.get(1) else { usage() };
    let text = match std::fs::read_to_string(list) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("{list}: {error}");
            std::process::exit(2);
        }
    };
    // A panic is the result line `panic`, not an abort of the run; its text in stderr is not
    // needed.
    std::panic::set_hook(Box::new(|_| {}));
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let (path, label) = line.split_once('\t').unwrap_or((line, line));
        let row = one(path, label, repair);
        if writeln!(out, "{row}").is_err() {
            return;
        }
    }
}

fn usage() -> ! {
    eprintln!("usage: s161_doc <off|gs|safe> <list>");
    std::process::exit(2);
}

/// A JSON line of one file.
fn one(path: &str, label: &str, repair: Repair) -> String {
    let mut row = String::from("{\"file\":");
    string(&mut row, label);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => Bytes::from(bytes),
        Err(_) => {
            row.push_str(",\"open\":\"io\"}");
            return row;
        }
    };
    let limits = Limits::default();
    let input = bytes.clone();
    let model = catch_unwind(AssertUnwindSafe(|| {
        Document::open_with(input, &limits, repair).map(|_| ())
    }));
    let opened = catch_unwind(AssertUnwindSafe(|| {
        File::open_with(bytes.clone(), &limits, repair)
    }));
    let file = match opened {
        Ok(Ok(file)) => file,
        Ok(Err(error)) => {
            row.push_str(",\"open\":");
            string(&mut row, error.code());
            push_model(&mut row, model);
            row.push('}');
            return row;
        }
        Err(_) => {
            row.push_str(",\"open\":\"panic\"");
            push_model(&mut row, model);
            row.push('}');
            return row;
        }
    };
    let zeros = file
        .warnings()
        .iter()
        .filter(|warning| warning.code == "pdf.xref_zero")
        .count();
    let _ = write!(row, ",\"open\":\"ok\",\"xref_zero\":{zeros}");
    push_model(&mut row, model);
    let saved = catch_unwind(AssertUnwindSafe(|| {
        let input = File::open_with(bytes.clone(), &limits, repair)?;
        Store::from_file(input).save(&SaveOptions::default())
    }));
    match saved {
        Ok(Ok(saved)) => {
            row.push_str(",\"save\":\"ok\",\"sha\":\"");
            row.push_str(&hex(&Sha256::digest(&saved.bytes[..])));
            row.push('"');
            match catch_unwind(AssertUnwindSafe(|| compare(&file, saved.bytes, &limits))) {
                Ok(Ok(report)) => report.push(&mut row),
                Ok(Err(error)) => {
                    row.push_str(",\"reopen\":");
                    string(&mut row, &format!("{}: {}", error.code(), error.message));
                }
                Err(_) => row.push_str(",\"reopen\":\"panic\""),
            }
        }
        Ok(Err(error)) => {
            row.push_str(",\"save\":");
            string(&mut row, error.code());
            row.push_str(",\"save_message\":");
            string(&mut row, &error.message);
        }
        Err(_) => row.push_str(",\"save\":\"panic\""),
    }
    row.push('}');
    row
}

/// The model result: `ok`, an error code with text, or `panic`.
fn push_model(row: &mut String, model: std::thread::Result<Result<(), ifpdf_cos::Error>>) {
    match model {
        Ok(Ok(())) => row.push_str(",\"model\":\"ok\""),
        Ok(Err(error)) => {
            row.push_str(",\"model\":");
            string(row, error.code());
            row.push_str(",\"model_message\":");
            string(row, &error.message);
        }
        Err(_) => row.push_str(",\"model\":\"panic\""),
    }
}

/// A comparison of the input and output values.
#[derive(Default)]
struct Report {
    checked: usize,
    unreadable: BTreeMap<&'static str, usize>,
    differ: Vec<u32>,
    missing: Vec<u32>,
    kinds: BTreeMap<&'static str, usize>,
}

impl Report {
    fn push(&self, row: &mut String) {
        let _ = write!(
            row,
            ",\"checked\":{},\"differ_count\":{},\"missing_count\":{}",
            self.checked,
            self.differ.len(),
            self.missing.len()
        );
        for (key, numbers) in [("differ", &self.differ), ("missing", &self.missing)] {
            let shown = numbers
                .iter()
                .take(SHOWN)
                .map(u32::to_string)
                .collect::<Vec<_>>();
            let _ = write!(row, ",\"{key}\":[{}]", shown.join(","));
        }
        counts(row, "missing_kinds", &self.kinds);
        counts(row, "unreadable", &self.unreadable);
    }
}

/// A JSON field `"key":{kind:number}`.
fn counts(row: &mut String, key: &str, map: &BTreeMap<&'static str, usize>) {
    let _ = write!(row, ",\"{key}\":{{");
    for (at, (kind, count)) in map.iter().enumerate() {
        if at > 0 {
            row.push(',');
        }
        string(row, kind);
        let _ = write!(row, ":{count}");
    }
    row.push('}');
}

/// The input numbers with a body against the output opened with `off()`.
fn compare(input: &File, output: Bytes, limits: &Limits) -> Result<Report, ifpdf_cos::Error> {
    let output = File::open(output, limits)?;
    let mut report = Report::default();
    for (&num, entry) in &input.index().entries {
        let r#gen = match entry {
            Entry::Direct { r#gen, .. } | Entry::ZeroOffset { r#gen } => *r#gen,
            Entry::Packed { .. } => 0,
            Entry::Free { .. } | Entry::Service { .. } => continue,
        };
        let before = match input.get(ObjId::new(num, r#gen)) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(_) => {
                let kind = match entry {
                    Entry::Packed { .. } => "packed",
                    Entry::ZeroOffset { .. } => "zero",
                    _ => "direct",
                };
                *report.unreadable.entry(kind).or_insert(0) += 1;
                continue;
            }
        };
        let out_gen = match output.index().entries.get(&num) {
            Some(Entry::Direct { r#gen, .. }) => Some(*r#gen),
            Some(Entry::Packed { .. }) => Some(0),
            _ => None,
        };
        let after = out_gen.and_then(|r#gen| output.get(ObjId::new(num, r#gen)).ok().flatten());
        let Some(after) = after else {
            report.missing.push(num);
            *report
                .kinds
                .entry(missing_kind(entry, &before.body))
                .or_insert(0) += 1;
            continue;
        };
        report.checked += 1;
        if !same(&before.body, &after.body) {
            report.differ.push(num);
        }
    }
    Ok(report)
}

/// The kind of a number missing in the output.
fn missing_kind(entry: &Entry, body: &Body) -> &'static str {
    if matches!(entry, Entry::ZeroOffset { .. }) {
        return "zero";
    }
    let dict = match body {
        Body::Stream(stream) => &stream.dict,
        Body::Object(Object::Dict(dict)) => dict,
        Body::Object(_) => return "other",
    };
    let is = |name: &[u8]| matches!(dict.get(b"Type"), Some(Object::Name(found)) if found.as_bytes() == name);
    if is(b"ObjStm") {
        "objstm"
    } else if is(b"XRef") {
        "xref"
    } else if dict.get(b"Linearized").is_some() {
        "lin"
    } else {
        "other"
    }
}

/// One value: an object — equality; a stream — data and the dictionary without `/Length`.
fn same(before: &Body, after: &Body) -> bool {
    match (before, after) {
        (Body::Object(left), Body::Object(right)) => left == right,
        (Body::Stream(left), Body::Stream(right)) => {
            let entries = |dict: &ifpdf_cos::Dict| {
                let mut entries = dict
                    .iter()
                    .filter(|(key, _)| key.as_bytes() != b"Length")
                    .map(|(key, value)| (key.as_bytes().to_vec(), value.clone()))
                    .collect::<Vec<_>>();
                entries.sort_by(|left, right| left.0.cmp(&right.0));
                entries
            };
            left.data[..] == right.data[..] && entries(&left.dict) == entries(&right.dict)
        }
        _ => false,
    }
}

fn hex(digest: &[u8]) -> String {
    digest.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// A JSON string (RFC 8259): the quote, the backslash and control characters are escaped.
fn string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ch if u32::from(ch) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(ch));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}
