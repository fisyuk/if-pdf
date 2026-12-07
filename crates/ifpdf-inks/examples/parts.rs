//! Правка частей по явному условию (бриф S1-68, шаг 5): `parts <rules.json> <вход> <выход>`.
//! Печатает JSON отчёта (без имён; с П2 — и `new_spaces`, с П3 — и `images`, новые объекты пространств
//! Separation), число записанных объектов `objects` (`Applied::objects`)
//! и время плана, правки и записи в мс (`ms`); при отказе — `{"error": "<код>"}` и код
//! выхода 1. Правок нет — выход равен входу байт в байт.
use std::process::ExitCode;

use ifpdf_inks::Limits;
use ifpdf_inks::parts::{Rule, apply, plan};
use ifpdf_model::{Bytes, Document, EditOptions, SaveOptions};

fn refuse(code: &str) -> ExitCode {
    println!("{}", serde_json::json!({ "error": code }));
    ExitCode::from(1)
}

/// `parts --defs <rules.json> <вход>`: замер Т17 и Т19 (бриф П2, Проверка 5) — числа
/// `definitions_probe`, без имён.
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
        eprintln!("parts <rules.json> <вход> <выход>");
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
