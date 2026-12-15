//! The stand of the PDF/X guard (brief S1-53 P2b, step 5).
//!
//! ```text
//! guard_stand <root> <set folder> > guard_stand.jsonl
//! ```
//!
//! The set is all `*.pdf` of the folder, deep (by path bytes, relative to `<root>`); the files
//! taken are those with a claim by `identify` of the PDF/X set. Four edits per file, one JSONL row
//! per edit:
//!
//! - `a` — no edit; `b` — `put` of the `/Info` object with the same value; `c` — the first content
//!   stream of page 1 anew, with the decompressed bytes as `Plain`; `a`–`c` — `Refuse`;
//! - `d` — a breakage, `Drop`: among the claims there is X-4 or X-4p — `/Perms` with `/DocMDP`
//!   (`pdfx.perms`); otherwise, except X-5*, — `output_intents::edit` with `Remove(Some(GTS_PDFX))`
//!   (`pdfx.oi.count`); X-5* — `skip`;
//! - an inapplicable edit (no `/Info` by reference, no stream, no decompression; nothing to remove
//!   — no `GTS_PDFX` intents) — outcome `skip`.
//!
//! The maintenance date d is `date::after_data` of the input; its error — d₀ =
//! `2027-01-01T00:00:00Z`, the error code is in field `date`. A write without the guard is
//! `doc.save_options()` before `Guard::save`; then relations (1)/(1′)–(5)
//! (`tests/common/relations.rs`) and beyond them for `d`: the removed claims are exactly those
//! broken in the write without the guard (T34 by the pair of reports), the output claims are the
//! input claims outside the removed. Row fields: file, claims, edit, outcome (`ok`, error code,
//! `skip`, `panic`), broken pairs, removed claims, violated relations, SHA-256 of the output, `us`
//! — the time of `Guard::save` in microseconds. Two runs are compared without field `us`. The
//! totals go to stderr; exit code 1 — a panic, a violated relation or an outcome outside the
//! expected.
#![allow(clippy::print_stdout, clippy::print_stderr)]

#[path = "../tests/common/relations.rs"]
mod relations;

use std::collections::BTreeMap;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use ifpdf_conform::{Claim, Date, Edit, Guard, Limits, OnBreak, Preserve, RuleSet};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Dict, Document, Name, Object, Put, StreamData};
use ifpdf_pdfx::output_intents::{self, IntentEdit, IntentLimits};
use ifpdf_pdfx::{SET, X4, X4p, X5g, X5n, X5pg};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use relations::Run;

const EDITS: [&str; 4] = ["a", "b", "c", "d"];

/// All `*.pdf` of the folder, deep; links to folders are not followed, links to files are taken.
fn walk(dir: &Path, key: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        eprintln!("folder is not readable: {}", dir.display());
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let child = format!("{key}/{name}");
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(&path, &child, out);
        } else if name.to_lowercase().ends_with(".pdf") && path.is_file() {
            out.push((child, path));
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn names(claims: &[Claim]) -> Vec<&'static str> {
    claims.iter().map(|claim| claim.part.name).collect()
}

fn same_claim(a: &Claim, b: &Claim) -> bool {
    a.part == b.part && a.carrier == b.carrier
}

/// The caller's edit `edit`: the kind of edit for the relations and the behaviour on a breakage;
/// `Err` — the edit is inapplicable (the cause).
fn apply(
    edit: &str,
    doc: &mut Document,
    claims: &[Claim],
) -> Result<(Option<Edit>, OnBreak), String> {
    match edit {
        "a" => Ok((None, OnBreak::Refuse)),
        "b" => {
            let id = doc
                .store()
                .trailer()
                .get(b"Info")
                .and_then(Object::as_ref_id)
                .ok_or("нет /Info по ссылке")?;
            let info = doc.info().ok_or("/Info не словарь")?.clone();
            doc.put(id, Put::Object(Object::Dict(info)))
                .map_err(|error| format!("put /Info: {error}"))?;
            Ok((Some(Edit::MetadataOnly), OnBreak::Refuse))
        }
        "c" => {
            rewrite_contents(doc)?;
            Ok((Some(Edit::Content), OnBreak::Refuse))
        }
        _ => {
            let parts: Vec<_> = claims.iter().map(|claim| claim.part).collect();
            if parts.contains(&&X4) || parts.contains(&&X4p) {
                let mut docmdp = Dict::default();
                docmdp.insert(Name::new("DocMDP"), Object::Dict(Dict::default()));
                let root = doc.store().root().ok_or("нет каталога")?;
                doc.batch(|batch| {
                    batch.edit(root, |put| {
                        if let Put::Object(Object::Dict(catalog)) = put {
                            catalog.insert(Name::new("Perms"), Object::Dict(docmdp));
                        }
                        Ok(())
                    })
                })
                .map_err(|error| format!("/Perms: {error}"))?;
            } else if parts.iter().any(|part| [&X5g, &X5pg, &X5n].contains(part)) {
                return Err("X-5".to_string());
            } else {
                output_intents::edit(
                    doc,
                    &IntentEdit::Remove(Some(b"GTS_PDFX".to_vec())),
                    &IntentLimits::default(),
                )
                .map_err(|error| format!("output_intents::edit: {error}"))?;
                if doc.store().changed().next().is_none() {
                    return Err("нет намерений GTS_PDFX".to_string());
                }
            }
            Ok((Some(Edit::Content), OnBreak::Drop))
        }
    }
}

/// The first content stream of page 1 anew: the decompressed bytes as `Plain`, the dictionary
/// without encoding keys.
fn rewrite_contents(doc: &mut Document) -> Result<(), String> {
    let page = doc
        .page(1)
        .ok_or("нет стр. 1")?
        .map_err(|error| format!("стр. 1: {error}"))?;
    let contents = page
        .contents()
        .map_err(|error| format!("/Contents: {error}"))?
        .value;
    let first = contents.first().ok_or("нет потока содержимого")?;
    let id = first.id().ok_or("поток не косвенный")?;
    let stream = first.stream().ok_or("не поток")?;
    if stream.dict.get(b"F").is_some() {
        return Err("внешний поток".to_string());
    }
    let budget = usize::try_from(Limits::default().ceiling.decoded).unwrap_or(usize::MAX);
    let mut data = Vec::new();
    let mut work = Work::new(budget);
    let decoded = doc
        .decode(stream, budget, &mut work, |block| {
            data.extend_from_slice(block)
        })
        .map_err(|error| format!("распаковка: {}", error.code()))?;
    if decoded.image.is_some() {
        return Err("фильтр изображения".to_string());
    }
    let mut dict = stream.dict.clone();
    for key in [&b"Length"[..], b"Filter", b"DecodeParms", b"DL"] {
        dict.remove(key);
    }
    drop(page);
    doc.put(
        id,
        Put::Stream {
            dict,
            data: StreamData::Plain(Bytes::from(data)),
        },
    )
    .map_err(|error| format!("put потока: {error}"))
}

/// Beyond the relations for `d`: the output claims are the input claims outside the removed. 'The
/// removed are exactly the broken' is counted by `relations` ((1′) and (1)).
fn dropped_relations(
    claims: &[Claim],
    output: &[u8],
    dropped: &[Claim],
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let output = relations::open(output)?;
    let left = SET
        .identify(&output, &Limits::default())
        .map_err(|error| error.to_string())?
        .claims;
    for claim in &left {
        let known = claims.iter().any(|known| same_claim(known, claim));
        let gone = dropped.iter().any(|known| same_claim(known, claim));
        if !known || gone {
            out.push(format!(
                "(g) the claim of the output {} is outside the expectation",
                claim.part.name
            ));
        }
    }
    Ok(out)
}

/// One edit of a file: the JSONL row fields except the file and the claims.
fn one(input: &[u8], edit: &str, claims: &[Claim], date: &Date) -> Value {
    let mut doc = match relations::open(input) {
        Ok(doc) => doc,
        Err(error) => return json!({ "outcome": "open", "message": error }),
    };
    let guard = match Guard::begin(&doc, &[&SET], &Limits::default()) {
        Ok(guard) => guard,
        Err(error) => return json!({ "outcome": error.code, "message": error.message }),
    };
    let (kind, on_break) = match apply(edit, &mut doc, claims) {
        Ok(applied) => applied,
        Err(reason) => return json!({ "outcome": "skip", "skip": reason }),
    };
    let options = *doc.save_options();
    let reference = match doc.save(&options) {
        Ok(saved) => saved.bytes.to_vec(),
        Err(error) => return json!({ "outcome": "reference", "message": error.to_string() }),
    };
    let preserve = Preserve {
        date: *date,
        on_break,
    };
    let start = Instant::now();
    let result = guard.save(&mut doc, &preserve, &options);
    let us = start.elapsed().as_micros();
    match result {
        Ok(preserved) => {
            let output: &[u8] = &preserved.saved.bytes;
            let mut violated = relations::relations(&Run {
                input,
                reference: &reference,
                output,
                date,
                edit: kind,
                dropped: &preserved.dropped,
                warnings: &preserved.warnings,
            });
            if edit == "d" {
                match dropped_relations(claims, output, &preserved.dropped) {
                    Ok(found) => violated.extend(found),
                    Err(error) => violated.push(format!("(g) run: {error}")),
                }
            }
            json!({
                "outcome": "ok",
                "broken": [],
                "dropped": names(&preserved.dropped),
                "violated": violated,
                "sha256": hex(&Sha256::digest(output)),
                "us": us,
            })
        }
        Err(error) => json!({
            "outcome": error.code,
            "message": error.message,
            "broken": error.broken,
            "dropped": [],
            "violated": [],
            "sha256": null,
            "us": us,
        }),
    }
}

#[derive(Default)]
struct Tally {
    files: usize,
    unclaimed: usize,
    unopened: usize,
    panics: usize,
    outcomes: BTreeMap<String, usize>,
    skips: BTreeMap<String, usize>,
    dropped: BTreeMap<&'static str, usize>,
    dates: BTreeMap<String, usize>,
    violated: usize,
    maintain: usize,
    unexpected: usize,
    times: Vec<u128>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, set] = args.as_slice() else {
        eprintln!("guard_stand <root> <set folder>");
        return ExitCode::from(2);
    };
    let root = Path::new(root);
    let mut files = Vec::new();
    walk(&root.join(set), set, &mut files);
    files.sort();
    let mut tally = Tally::default();
    let mut stdout = std::io::stdout().lock();
    let d0 = Date::new(2027, 1, 1, 0, 0, 0, Some(0)).expect("d₀");
    for (key, path) in files {
        tally.files += 1;
        let Ok(bytes) = std::fs::read(&path) else {
            tally.unopened += 1;
            continue;
        };
        let Ok(doc) = relations::open(&bytes) else {
            tally.unopened += 1;
            continue;
        };
        let claims = match SET.identify(&doc, &Limits::default()) {
            Ok(identified) if !identified.claims.is_empty() => identified.claims,
            _ => {
                tally.unclaimed += 1;
                continue;
            }
        };
        let (date, date_error) = match ifpdf_conform::date::after_data(&doc) {
            Ok(date) => (date, None),
            Err(error) => (d0, Some(error.code)),
        };
        *tally
            .dates
            .entry(date_error.unwrap_or("after_data").to_string())
            .or_insert(0) += 1;
        drop(doc);
        for edit in EDITS {
            let result = catch_unwind(AssertUnwindSafe(|| one(&bytes, edit, &claims, &date)));
            let mut line = json!({
                "file": key,
                "claims": names(&claims),
                "edit": edit,
                "date": date_error,
            });
            let fields = result.unwrap_or_else(|_| json!({ "outcome": "panic" }));
            if let (Value::Object(line), Value::Object(fields)) = (&mut line, fields) {
                line.extend(fields);
            }
            let outcome = line["outcome"].as_str().unwrap_or("?").to_string();
            if outcome == "panic" {
                tally.panics += 1;
            }
            if let Some(skip) = line["skip"].as_str() {
                *tally.skips.entry(format!("{edit}: {skip}")).or_insert(0) += 1;
            }
            if let Some(us) = line["us"].as_u64() {
                tally.times.push(u128::from(us));
            }
            let violated = line["violated"].as_array().is_some_and(|v| !v.is_empty());
            tally.violated += usize::from(violated);
            if edit == "d" && outcome == "ok" {
                let empty = line["dropped"].as_array().is_none_or(Vec::is_empty);
                let label = if empty {
                    "пусто"
                } else {
                    "не пусто"
                };
                *tally.dropped.entry(label).or_insert(0) += 1;
            }
            // The brief, step 5: `Err(pdfx.maintain)` with a cause is the norm, it is compared with
            // the census.
            if outcome == "pdfx.maintain" {
                tally.maintain += 1;
            }
            if !matches!(outcome.as_str(), "ok" | "skip" | "pdfx.maintain") || violated {
                tally.unexpected += 1;
            }
            *tally
                .outcomes
                .entry(format!("{edit}: {outcome}"))
                .or_insert(0) += 1;
            if writeln!(stdout, "{line}").is_err() {
                return ExitCode::from(2);
            }
        }
    }
    tally.times.sort_unstable();
    eprintln!(
        "files {}, with a claim {}, without a claim {}, not opened {}, panics {}",
        tally.files,
        tally.files - tally.unclaimed - tally.unopened,
        tally.unclaimed,
        tally.unopened,
        tally.panics
    );
    eprintln!("date: {:?}", tally.dates);
    eprintln!("outcomes: {:?}", tally.outcomes);
    eprintln!("skip: {:?}", tally.skips);
    eprintln!("d, dropped: {:?}", tally.dropped);
    eprintln!(
        "Err(pdfx.maintain) {} (check against the census)",
        tally.maintain
    );
    eprintln!(
        "rows with a violated relation {}, outside the expectation {}",
        tally.violated, tally.unexpected
    );
    if let (Some(max), false) = (tally.times.last(), tally.times.is_empty()) {
        eprintln!(
            "Guard::save, us: median {}, maximum {max}",
            tally.times[tally.times.len() / 2]
        );
    }
    if tally.panics > 0 || tally.unexpected > 0 {
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
