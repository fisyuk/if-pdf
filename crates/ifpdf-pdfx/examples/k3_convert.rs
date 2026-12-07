//! K3 (a) of brief S1-88: every file with a PDF/X claim of a census (JSON lines with
//! `claim`, `file`, `set`; records whose `claim` is not `-`) through `convert` `X4`, `Keep`
//! and `write`; where the PDF/X-4 claim is written, the written bytes are checked by X-4.
//!
//! ```text
//! k3_convert <root> <census.jsonl> > k3.tsv
//! ```
//!
//! One line per file: set, file, the census claim, the outcome (`written`, an error code or
//! `panic`), `claim` when the output carries the PDF/X-4 claim, the verdict of the output by
//! X-4, the parts of the dropped claims. The date is `date::after_data`, none without data
//! dates (as the CLI). Totals on stderr.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::collections::BTreeMap;
use std::path::Path;

use ifpdf_conform::{Limits, Options, RuleSet, Verdict};
use ifpdf_model::{Bytes, Document};
use ifpdf_pdfx::{Mode, PdfxTarget, Policy, SET, X4, check_bytes, convert, write};

/// The outcome of one file.
struct Outcome {
    code: String,
    claim: bool,
    verdict: Option<Verdict>,
    dropped: Vec<&'static str>,
}

impl Outcome {
    fn error(code: &str) -> Outcome {
        Outcome {
            code: code.to_owned(),
            claim: false,
            verdict: None,
            dropped: Vec::new(),
        }
    }
}

fn run(bytes: Vec<u8>) -> Outcome {
    let limits = Limits::default();
    let mut doc = match Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()) {
        Ok(doc) => doc,
        Err(e) => return Outcome::error(e.code()),
    };
    let date = match ifpdf_conform::date::after_data(&doc) {
        Ok(date) => Some(date),
        Err(e) if e.code == ifpdf_conform::date::CODE => None,
        Err(e) => return Outcome::error(e.code),
    };
    let target = PdfxTarget {
        mode: Mode::X4,
        policy: Policy::Keep,
        output_intent: None,
        date,
        title: Some("Untitled".to_owned()),
        trapped: None,
        fonts: None,
        flatten: None,
    };
    let converted = match convert(&mut doc, &target, &limits) {
        Ok(converted) => converted,
        Err(e) => return Outcome::error(e.code),
    };
    let dropped = converted.dropped.iter().map(|c| c.part.name).collect();
    let written = match write(&mut doc, &converted, &limits) {
        Ok(written) => written,
        Err(e) => return Outcome::error(e.code),
    };
    let bytes = written.saved.bytes;
    let claim = match Document::open(bytes.clone(), &ifpdf_model::Limits::default()) {
        Ok(out) => SET
            .claims(&out, &limits)
            .is_ok_and(|claims| claims.iter().any(|c| *c.part == X4)),
        Err(e) => return Outcome::error(e.code()),
    };
    let verdict = claim.then(|| {
        let options = Options {
            part: Some(&X4),
            limits: Limits::default(),
        };
        check_bytes(bytes, &options).map_or(Verdict::Fails, |report| report.verdict)
    });
    Outcome {
        code: "written".to_owned(),
        claim,
        verdict,
        dropped,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(root), Some(census)) = (args.get(1), args.get(2)) else {
        eprintln!("k3_convert <root> <census.jsonl>");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(census).expect("census");
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    let mut bad = 0;
    for line in text.lines() {
        let record: serde_json::Value = serde_json::from_str(line).expect("a JSON line");
        let claimed = record["claim"].as_str().unwrap_or("-");
        if claimed == "-" {
            continue;
        }
        let file = record["file"].as_str().unwrap_or_default();
        let set = record["set"].as_str().unwrap_or_default();
        let outcome = match std::fs::read(Path::new(root).join(file)) {
            Ok(bytes) => {
                std::panic::catch_unwind(|| run(bytes)).unwrap_or_else(|_| Outcome::error("panic"))
            }
            Err(_) => Outcome::error("read"),
        };
        if outcome.claim && outcome.verdict != Some(Verdict::Conforms) {
            bad += 1;
        }
        *totals.entry(format!("files {}", outcome.code)).or_default() += 1;
        if outcome.claim {
            *totals.entry("claims written".to_owned()).or_default() += 1;
        }
        for part in &outcome.dropped {
            *totals.entry(format!("dropped {part}")).or_default() += 1;
        }
        println!(
            "{set}\t{file}\t{claimed}\t{}\t{}\t{}\t{}",
            outcome.code,
            if outcome.claim { "claim" } else { "-" },
            outcome.verdict.map_or("-".to_owned(), |v| format!("{v:?}")),
            outcome.dropped.join(","),
        );
    }
    for (key, count) in &totals {
        eprintln!("{key}: {count}");
    }
    eprintln!("written claims whose check fails: {bad}");
}
