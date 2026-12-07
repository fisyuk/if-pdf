//! The CLI of the engine `if-pdf-engine` (brief S1-47): a command line compatible with the
//! Ghostscript (`gs`) command line, and the `info` subcommand.
//!
//! Parse and execution are functions: the tests call [`run`] without a process. The binary only
//! passes the arguments after `argv[0]` and the gs environment; the file name of the binary does
//! not
//! affect the behaviour (brief P4).
#![deny(unsafe_code)]

use std::ffi::OsString;
use std::io::{Read, Write};

pub mod error;
pub mod gs;
mod info;
pub mod pdfwrite;

pub use error::CliError;

// The examples of the embedding guide compile as doctests of this crate; not in the binary.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/embedding.md")]
pub struct EmbeddingGuide;

/// The binary name; equal to `[[bin]] name` of the manifest (a test).
pub const BIN: &str = "if-pdf-engine";
/// The name in text: the banner, the help.
pub const NAME: &str = "ifPDF Engine";
/// The start of the own keys of the gs mode: `-d<PREFIX>Draft`, `-d<PREFIX>Strict`,
/// `-d<PREFIX>Proof`.
pub const PREFIX: &str = "ifPDF";
/// The gs version from which the tables and measurements were taken; named only in the help (brief
/// P4).
pub const GS_COMPAT: &str = "10.08.0";
/// The own version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The gs environment (`GS_OPTIONS`, `GS_DEVICE`); the binary always reads it (brief P4, T1).
#[derive(Clone, Debug, Default)]
pub struct GsEnv {
    pub options: Option<String>,
    pub device: Option<String>,
}

/// The banner of `-v` and of the progress lines: the own name and version, without a gs number
/// (brief P4).
pub fn banner() -> String {
    format!("{NAME} {VERSION}")
}

/// Execute the arguments after `argv[0]`; return the exit code. stdin, stdout and stderr are
/// the caller's streams. There is one entry (brief P4): no arguments — the help; the first argument
/// `info` — the `info` subcommand; everything else — a gs command line.
pub fn run(
    args: &[OsString],
    env: &GsEnv,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    match args.first() {
        None => {
            let _ = out.write_all(gs::help().as_bytes());
            0
        }
        Some(first) if first == "info" => match strings(&args[1..]) {
            Ok(rest) => info::run(&rest, out, err),
            Err(e) => fail(&e, err),
        },
        Some(_) => gs::run(args, env, stdin, out, err),
    }
}

/// Аргументы — UTF-8; иначе ошибка `cli.encoding`.
pub(crate) fn strings(args: &[OsString]) -> Result<Vec<String>, CliError> {
    args.iter()
        .map(|a| {
            a.to_str().map(str::to_owned).ok_or_else(|| {
                CliError::new("cli.encoding", format!("argument is not UTF-8: {a:?}"))
            })
        })
        .collect()
}

/// Ошибка в stderr, код 1.
pub(crate) fn fail(error: &CliError, err: &mut dyn Write) -> i32 {
    let _ = writeln!(err, "{error}");
    1
}
