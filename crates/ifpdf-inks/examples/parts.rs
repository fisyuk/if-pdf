//! Edit of parts by an explicit condition (brief S1-68, step 5): `parts <rules.json> <input>
//! <output>`.
//! Prints the JSON of the report (without names; with P2 — also `new_spaces`, with P3 — also
//! `images`, new objects of Separation spaces), the number of written objects `objects`
//! (`Applied::objects`) and the time of the plan, the edit and the write in ms (`ms`); on a refusal
//! — `{"error": "<code>"}` and exit code 1. No edits — the output equals the input byte for byte.
use std::process::ExitCode;

use ifpdf_inks::Limits;
use ifpdf_inks::parts::{Rule, apply, plan};
use ifpdf_model::{Bytes, Document, EditOptions, SaveOptions};

fn refuse(code: &str) -> ExitCode {
    println!("{}", serde_json::json!({ "error": code }));
    ExitCode::from(1)
}

/// `parts --defs <rules.json> <input>`: measurement T17 and T19 (brief P2, Check 5) — the numbers
/// of `definitions_probe`, without names.
fn defs(rules: &str, input: &str) -> ExitCode {
    let Ok(text) = std::fs::read(rules) else {
        return refuse("io");
    };
    let rules: Vec<Rule> = match serde_json::from_slice(&text) {
        Ok(rules) => rules,
        Err(_) => return refuse("parts.invalid"),
    };
    let Ok(bytes) = std::fs::read(input) else {
        return refuse("io");
    };
    let doc = match Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()) {
        Ok(doc) => doc,
        Err(error) => return refuse(error.kind.code()),
    };
    match ifpdf_inks::parts::definitions_probe(&doc, &rules, &Limits::default()) {
        Ok(probe) => {
            println!("{}", serde_json::json!({ "defs": probe }));
            ExitCode::SUCCESS
        }
        Err(error) => refuse(&error.code),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, rules, input] = args.as_slice()
        && flag == "--defs"
    {
        return defs(rules, input);
    }
    let [rules, input, output] = args.as_slice() else {
        eprintln!("parts <rules.json> <input> <output>");
        return ExitCode::from(2);
    };
    let Ok(text) = std::fs::read(rules) else {
        return refuse("io");
    };
    let rules: Vec<Rule> = match serde_json::from_slice(&text) {
        Ok(rules) => rules,
        Err(_) => return refuse("parts.invalid"),
    };
    let Ok(bytes) = std::fs::read(input) else {
        return refuse("io");
    };
    let mut doc = match Document::open(Bytes::from(bytes.clone()), &ifpdf_model::Limits::default())
    {
        Ok(doc) => doc,
        Err(error) => return refuse(error.kind.code()),
    };
    let start = std::time::Instant::now();
    let plan = match plan(&doc, &rules, &Limits::default()) {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("{}", error.text);
            return refuse(&error.code);
        }
    };
    let planned = start.elapsed();
    let applied = match apply(&mut doc, &plan, &EditOptions::default()) {
        Ok(applied) => applied,
        Err(error) => return refuse(&error.code),
    };
    let edited = start.elapsed();
    let out = match plan.is_empty() {
        true => bytes,
        false => match doc.save(&SaveOptions::default()) {
            Ok(saved) => saved.bytes.to_vec(),
            Err(error) => return refuse(error.kind.code()),
        },
    };
    let saved = start.elapsed();
    if std::fs::write(output, out).is_err() {
        return refuse("io");
    }
    let warnings: Vec<&str> = plan.warnings().iter().map(|w| w.code).collect();
    println!(
        "{}",
        serde_json::json!({
            "report": plan.report(),
            "warnings": warnings,
            "objects": applied.objects.len(),
            "ms": {
                "plan": planned.as_millis() as u64,
                "apply": (edited - planned).as_millis() as u64,
                "save": (saved - edited).as_millis() as u64,
            },
        })
    );
    ExitCode::SUCCESS
}
