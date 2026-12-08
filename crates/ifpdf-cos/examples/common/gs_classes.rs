//! Ghostscript classes (rules of the S1-10 stand, `gs_stand.rs`): the module shared by the stands
//! `gs_stand` and `save_stand` (brief S1-25, A5). Ghostscript is only an external program.
#![allow(dead_code)]
use std::collections::BTreeSet;
use std::process::Command;

/// Ghostscript output lines that say nothing about the file.
const SERVICE: [&str; 9] = [
    "GPL Ghostscript",
    "Copyright (C)",
    "This software is supplied",
    "see the file COPYING",
    "Processing pages",
    "Page ",
    "Loading ",
    "Querying ",
    "Can't find (or can't open) font",
];

/// Summary lines 'the file was repaired'.
const SUMMARY: [&str; 8] = [
    "The following errors were",
    "The following warnings were",
    "   **** This file had errors",
    "   **** The file was produced by",
    "   **** >>>>",
    "   **** Please notify",
    "   **** file that it does not conform",
    "   **** specification",
];

const VALUE: [&str; 4] = [
    "integer overflowed",
    "badly escaped name",
    "number uses illegal exponent form",
    "Invalid number format:",
];

/// Reasons outside the parse. The last one is unknown to the brief, its class is from the synthetic
/// file `xobject_no_subtype`: a well-formed file with an XObject without `/Subtype`.
///
/// `File has some garbage before %PDF-`: the bytes before `%PDF-` are allowed by §7.5.2, note 1
/// (brief S1-61, T2, M9).
const OUTSIDE: [&str; 6] = [
    "File has some garbage before %PDF-",
    "A FontDescriptor has a missing or bad /FontName",
    "error executing PDF token",
    "A Form XObject had a BBox with a width or height of 0",
    "stream inherited a resource",
    "object lacks a required Subtype",
];

const CIRCULAR: &str = "circular reference to indirect object";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Outside,
    Value,
    Structure,
}

/// Ghostscript result: the file class and the reasons.
pub fn ghostscript(gs: &str, path: &str) -> (String, Vec<String>) {
    ghostscript_with(path, |path, no_annots| run_gs(gs, path, no_annots))
}

/// The same with its own run `run(path, without annotations)` → exit code and reasons.
pub fn ghostscript_with(
    path: &str,
    run: impl Fn(&str, bool) -> Option<(i32, Vec<String>)>,
) -> (String, Vec<String>) {
    let Some((code, reasons)) = run(path, false) else {
        return ("сбой".into(), vec!["gs не запустился".into()]);
    };
    // `circular reference` is outside the structure if the message disappears without annotations.
    let circular_outside = reasons.iter().any(|reason| reason.contains(CIRCULAR))
        && run(path, true)
            .is_some_and(|(_, without)| !without.iter().any(|reason| reason.contains(CIRCULAR)));
    let class = reasons
        .iter()
        .map(|reason| {
            if VALUE.iter().any(|value| reason.contains(value)) {
                Class::Value
            } else if OUTSIDE.iter().any(|outside| reason.contains(outside))
                || (reason.contains(CIRCULAR) && circular_outside)
            {
                Class::Outside
            } else {
                Class::Structure
            }
        })
        .max();
    let name = match (code, class) {
        (code, _) if code != 0 => "сбой",
        (_, None) => "чисто",
        (_, Some(Class::Structure)) => "структура",
        (_, Some(Class::Value)) => "значение",
        (_, Some(Class::Outside)) => "вне структуры",
    };
    (name.into(), reasons)
}

/// Ghostscript arguments for a class: `-dSAFER -dBATCH -dNOPAUSE -sDEVICE=nullpage` without `-q`;
/// with `no_annots` also `-dShowAnnots=false`.
pub fn gs_args(no_annots: bool) -> Vec<&'static str> {
    let mut args = vec!["-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=nullpage"];
    if no_annots {
        args.push("-dShowAnnots=false");
    }
    args
}

/// Exit code and reasons from the stdout and stderr of Ghostscript.
pub fn run_gs(gs: &str, path: &str, no_annots: bool) -> Option<(i32, Vec<String>)> {
    let output = Command::new(gs)
        .args(gs_args(no_annots))
        .arg(path)
        .output()
        .ok()?;
    Some((
        output.status.code().unwrap_or(-1),
        reasons(&output.stdout, &output.stderr),
    ))
}

/// Reasons from the Ghostscript output: without service lines and the summary, line continuations
/// joined, repeats removed.
pub fn reasons(stdout: &[u8], stderr: &[u8]) -> Vec<String> {
    let mut reasons = Vec::new();
    for stream in [stdout, stderr] {
        let mut current: Option<String> = None;
        for line in String::from_utf8_lossy(stream).lines() {
            if line.trim().is_empty()
                || SERVICE.iter().any(|prefix| line.starts_with(prefix))
                || SUMMARY.iter().any(|prefix| line.starts_with(prefix))
            {
                continue;
            }
            // A line of white space and text without `****` continues the previous reason.
            if line.starts_with(' ')
                && !line.contains("****")
                && let Some(reason) = current.as_mut()
            {
                reason.push(' ');
                reason.push_str(line.trim());
                continue;
            }
            if let Some(reason) = current.replace(line.trim().replace('\t', " ")) {
                reasons.push(reason);
            }
        }
        reasons.extend(current);
    }
    let mut seen = BTreeSet::new();
    reasons.retain(|reason| seen.insert(reason.clone()));
    reasons
}
