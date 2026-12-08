//! Overprint census S1-43 (decisions of the coordinator on the diff review of part 2, item 10): a
//! pass of the interpreter over a file with all spot inks converted (`convert.inks ["*"]`), for
//! each unit of a space with a converted spot ink (a record of the tint transform of Separation or
//! DeviceN) — classes of vector painting: fill — `op`, stroke — `OP`, and `OPM`.
//!
//! `cargo run --release -p ifpdf-inks --example overprint -- <pdf>`
//!
//! The output is a JSON line without names: `{"none": a, "opm1": b, "other": c, "mixed": d,
//! "wrapped": e, "sites": f, "risky": r}` — units without overprint, with overprint only at `/OPM
//! 1`, only at `/OPM` ≠ 1, at both; of the last two — those with a pattern or Indexed over the
//! unit; colour places under overprint without `/OPM 1`; `risky` — there is an `ExtGState` that
//! turns overprint on without `/OPM 1` or sets `/OPM` ≠ 1 (otherwise the edit does not do a pass).
//! Without conversion — `{"units": 0}`; a refusal — `{"error": "<code>"}`.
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
