//! Index and open warnings for a list of files (brief S1-61, P1, step 9; M6).
//!
//! Run: `cargo run --release -p ifpdf-cos --example s161_index -- <set> <list> [--time]`. Set:
//! `off` — `Repair::off()`, `gs` — `Repair::gs()`, `safe` — the default kinds
//! (`RepairKind::by_default`, brief S1-95, R1). The list is lines 'path' or 'path<TAB>label'; the label is written instead
//! of the path. One JSON line per file on stdout in list order: `{"file":…,"result":"ok"|error
//! code|"io"|"panic","index":SHA-256,"warnings":{code:count}}`; a refusal has `"message"` (the
//! error text), `"object"`, `"offset"` instead of `index` and `warnings`. `index` is the SHA-256 of
//! the canonical form of the index: a line per number — number, generation, entry kind (`n`, `p`,
//! `f`, `s`, `z`), offset (for a compressed object — the stream number and the index). With
//! `--time`, `"ms"` is added — the time of `File::open_with` without reading the file from disk,
//! the minimum of three opens. The JSON is built by hand: no new dependencies.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::time::Instant;

use ifpdf_cos::{Bytes, Entry, File, Limits, Repair};
use sha2::{Digest, Sha256};

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let time = args.iter().any(|arg| arg == "--time");
    let rest = args
        .iter()
        .filter(|arg| *arg != "--time")
        .collect::<Vec<_>>();
    let repair = match rest.first().map(|set| set.as_str()) {
        Some("off") => Repair::off(),
        Some("gs") => Repair::gs(),
        Some("safe") => Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default())),
        _ => usage(),
    };
    let Some(list) = rest.get(1) else { usage() };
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
        let row = one(path, label, repair, time);
        if writeln!(out, "{row}").is_err() {
            return;
        }
    }
}

fn usage() -> ! {
    eprintln!("usage: s161_index <off|gs|safe> <list> [--time]");
    std::process::exit(2);
}

/// A JSON line of one file.
fn one(path: &str, label: &str, repair: Repair, time: bool) -> String {
    let mut row = String::from("{\"file\":");
    string(&mut row, label);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => Bytes::from(bytes),
        Err(_) => {
            row.push_str(",\"result\":\"io\"}");
            return row;
        }
    };
    let limits = Limits::default();
    let runs = if time { 3 } else { 1 };
    let mut best = None;
    let mut opened = None;
    for _ in 0..runs {
        let input = bytes.clone();
        let start = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            File::open_with(input, &limits, repair)
        }));
        let spent = start.elapsed();
        best = Some(best.map_or(spent, |best: std::time::Duration| best.min(spent)));
        opened = Some(result);
    }
    match opened {
        Some(Ok(Ok(file))) => {
            row.push_str(",\"result\":\"ok\",\"index\":\"");
            row.push_str(&index_hash(&file));
            row.push_str("\",\"warnings\":{");
            let mut codes = BTreeMap::new();
            for warning in file.warnings() {
                *codes.entry(warning.code).or_insert(0usize) += 1;
            }
            for (at, (code, count)) in codes.into_iter().enumerate() {
                if at > 0 {
                    row.push(',');
                }
                string(&mut row, code);
                let _ = write!(row, ":{count}");
            }
            row.push('}');
        }
        Some(Ok(Err(error))) => {
            row.push_str(",\"result\":");
            string(&mut row, error.code());
            row.push_str(",\"message\":");
            string(&mut row, &error.message);
            if let Some(id) = error.object {
                let _ = write!(row, ",\"object\":\"{} {}\"", id.num, id.r#gen);
            }
            if let Some(offset) = error.offset {
                let _ = write!(row, ",\"offset\":{offset}");
            }
        }
        Some(Err(_)) | None => row.push_str(",\"result\":\"panic\""),
    }
    if let (true, Some(best)) = (time, best) {
        let _ = write!(row, ",\"ms\":{:.3}", best.as_secs_f64() * 1000.0);
    }
    row.push('}');
    row
}

/// SHA-256 of the canonical form of the index: number, generation, entry kind, offset.
fn index_hash(file: &File) -> String {
    let mut text = String::new();
    for (num, entry) in &file.index().entries {
        let _ = match entry {
            Entry::Direct { r#gen, span } => writeln!(text, "{num} {gen} n {}", span.start),
            Entry::Packed { stream, index } => writeln!(text, "{num} 0 p {stream} {index}"),
            Entry::Free { r#gen } => writeln!(text, "{num} {gen} f"),
            Entry::Service { r#gen } => writeln!(text, "{num} {gen} s"),
            Entry::ZeroOffset { r#gen } => writeln!(text, "{num} {gen} z"),
        };
    }
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut hex, byte| {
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
