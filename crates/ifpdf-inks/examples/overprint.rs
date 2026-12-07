//! Перепись наложения S1-43 (решения координатора по ревью диффа посадки 2, п. 10): проход
//! интерпретатора по файлу с переводом всех плашек (`convert.inks ["*"]`), по каждой единице
//! пространства с переводимой плашкой (запись функции оттенка Separation или DeviceN) —
//! классы закрасок вектором: заливка — `op`, обводка — `OP`, и `OPM`.
//!
//! `cargo run --release -p ifpdf-inks --example overprint -- <pdf>`
//!
//! Выход — JSON-строка без имён: `{"none": a, "opm1": b, "other": c, "mixed": d,
//! "wrapped": e, "sites": f, "risky": r}` — единиц без наложения, с наложением только при
//! `/OPM 1`, только при `/OPM` ≠ 1, при обоих; из двух последних — у узора или Indexed над
//! единицей; мест цвета под наложением без `/OPM 1`; `risky` — есть `ExtGState`, включающий
//! наложение без `/OPM 1` или ставящий `/OPM` ≠ 1 (иначе правка прохода не делает).
//! Без перевода — `{"units": 0}`; отказ — `{"error": "<код>"}`.
use std::process::ExitCode;

use ifpdf_inks::{Convert, Limits, Ticket, plan_with};
use ifpdf_model::{Bytes, Document};

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("overprint <pdf>");
        return ExitCode::FAILURE;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        println!("{{\"error\": \"read\"}}");
        return ExitCode::SUCCESS;
    };
    let doc = match Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()) {
        Ok(doc) => doc,
        Err(_) => {
            println!("{{\"error\": \"open\"}}");
            return ExitCode::SUCCESS;
        }
    };
    let ticket = Ticket {
        convert: Some(Convert {
            inks: vec!["*".into()],
            except: Vec::new(),
            ..Default::default()
        }),
        ..Ticket::default()
    };
    let census = Limits {
        overprint_census: true,
        ..Limits::default()
    };
    let risky = match plan_with(&doc, &ticket, &Limits::default()) {
        Ok(plan) => plan.overprint_census().is_some(),
        Err(error) => {
            println!("{{\"error\": \"{}\"}}", error.code);
            return ExitCode::SUCCESS;
        }
    };
    match plan_with(&doc, &ticket, &census) {
        Ok(plan) => match plan.overprint_census() {
            Some(c) => println!(
                "{{\"none\": {}, \"opm1\": {}, \"other\": {}, \"mixed\": {}, \"wrapped\": {}, \
                 \"sites\": {}, \"risky\": {risky}}}",
                c.none, c.opm1, c.other, c.mixed, c.wrapped, c.sites
            ),
            None => println!("{{\"units\": 0}}"),
        },
        Err(error) => println!("{{\"error\": \"{}\"}}", error.code),
    }
    ExitCode::SUCCESS
}
