//! `gsref` — стенд сверки с Ghostscript (бриф S1-13); разбор и прогон — `gsref::cli`.
//!
//! Коды выхода `run` — по худшему итогу, проверка по порядку: 1 — есть «расхождение» или
//! «отказ стороны»; иначе 7 — «разбор»; 3 — «нет эталона»; 4 — «не умеем»; 5 — «gs
//! полосами»; 9 — «по решению»; 6 — «по стандарту»; 8 — «сверено с полосами gs»; иначе 0;
//! 2 — прогон невозможен. `ref`: 0, 3, 2.
#![deny(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(gsref::cli::main(&args, &[]))
}
