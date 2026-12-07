//! Классы Ghostscript (правила стенда S1-10, `gs_stand.rs`): общий модуль стендов
//! `gs_stand` и `save_stand` (бриф S1-25, A5). Ghostscript — только внешняя программа.
#![allow(dead_code)]
use std::collections::BTreeSet;
use std::process::Command;

/// Строки вывода Ghostscript, которые не говорят о файле.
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

/// Строки сводки «файл был починен».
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

/// Причины вне разбора. Последняя — незнакомая брифу, класс по синтетике
/// `xobject_no_subtype`: верно устроенный файл с XObject без `/Subtype`.
///
/// `File has some garbage before %PDF-`: байты перед `%PDF-` разрешены §7.5.2, прим. 1
/// (бриф S1-61, Т2, М9).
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

/// Итог Ghostscript: класс файла и причины.
pub fn ghostscript(gs: &str, path: &str) -> (String, Vec<String>) {
    ghostscript_with(path, |path, no_annots| run_gs(gs, path, no_annots))
}

/// То же с своим запуском `run(путь, без аннотаций)` → код выхода и причины.
pub fn ghostscript_with(
    path: &str,
    run: impl Fn(&str, bool) -> Option<(i32, Vec<String>)>,
) -> (String, Vec<String>) {
    let Some((code, reasons)) = run(path, false) else {
        return ("сбой".into(), vec!["gs не запустился".into()]);
    };
    // `circular reference` вне структуры, если без аннотаций сообщение пропадает.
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

/// Аргументы Ghostscript для класса: `-dSAFER -dBATCH -dNOPAUSE -sDEVICE=nullpage`
/// без `-q`; с `no_annots` — ещё `-dShowAnnots=false`.
pub fn gs_args(no_annots: bool) -> Vec<&'static str> {
    let mut args = vec!["-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=nullpage"];
    if no_annots {
        args.push("-dShowAnnots=false");
    }
    args
}

/// Код выхода и причины из stdout и stderr Ghostscript.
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

/// Причины из вывода Ghostscript: без служебных строк и сводки, продолжения строк
/// склеены, повторы сняты.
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
            // Строка из пробелов и текста без `****` продолжает предыдущую причину.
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
