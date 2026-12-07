//! К10 — `nullpage` против gs на синтетике шага 0 (коды и наличие ошибки) и дубль
//! ошибки в stdout (бриф S1-47, П1, Р10). gs — путём и манифестом `gsref`, только на
//! macOS; без gs — сверка с записанным ожиданием (`measurements.md`: П1 шаг 0, табл. A;
//! посадка П1, табл. E и G).

mod common;

use std::path::Path;

use common::{bin, call, dir, synth};

/// gs стендов: тот же путь, что у `gsref`.
const GS: &str = gsref::manifest::DEFAULT_GS;

/// gs проверяется только на macOS (путь и манифест `gsref`).
fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: пропуск — gs только на macOS");
    }
    skip
}

/// Случай: аргументы; gs — код и есть ли ошибка в stdout (замер); наш код и есть ли
/// ошибка (stderr и дубль в stdout).
struct Case {
    args: &'static [&'static str],
    gs: (i32, bool),
    ours: (i32, bool),
}

const N: &[&str] = &["-q", "-sDEVICE=nullpage", "-o", "/dev/null"];

fn cases() -> Vec<Case> {
    let with = |tail: &'static [&'static str], gs, ours| Case {
        args: tail,
        gs,
        ours,
    };
    vec![
        // Табл. A: `nullpage` — 0, ничего.
        with(&["two.pdf"], (0, false), (0, false)),
        // Битый файл: gs — 0 и `**** Error` в stdout; у нас — 1 (Р7).
        with(&["bad.pdf"], (0, true), (1, true)),
        // Битый xref: gs чинит молча, код 0; у нас — починка со строкой
        // `Warning: pdf.repair_xref`, код 0 (S1-61 П4).
        with(&["brokenxref.pdf"], (0, false), (0, false)),
        // Нет файла: 1 у обоих.
        with(&["nosuch.pdf"], (1, true), (1, true)),
        // Пустышка `-f` перед входом — без действия.
        with(&["-fsp.ps", "one.pdf"], (0, false), (0, false)),
        // Табл. E: второго входа нет — 1 у обоих.
        with(&["one.pdf", "nosuch.pdf"], (1, true), (1, true)),
        // Табл. E: `FirstPage > LastPage` — 0; у gs строка в stdout, у нас предупреждение.
        with(
            &["-dFirstPage=3", "-dLastPage=1", "three.pdf"],
            (0, false),
            (0, false),
        ),
        // Табл. E: ключи вида выхода на `nullpage` — без действия.
        with(
            &["-r72.5", "-dNoUserUnit", "one.pdf"],
            (0, false),
            (0, false),
        ),
        // Табл. G: профиля нет или он не ICC — gs 255 (`OutputICCProfile`) и 1
        // (`Default*Profile`); у нас 1 (Р10: кодов кроме 0 и 1 нет).
        with(
            &["-sOutputICCProfile=missing.icc", "one.pdf"],
            (255, true),
            (1, true),
        ),
        with(
            &["-sOutputICCProfile=junk.icc", "one.pdf"],
            (255, true),
            (1, true),
        ),
        with(
            &["-sDefaultCMYKProfile=missing.icc", "one.pdf"],
            (1, true),
            (1, true),
        ),
        with(
            &["-sDefaultRGBProfile=junk.icc", "one.pdf"],
            (1, true),
            (1, true),
        ),
        // Табл. G: `FirstPage` меньше 1 — все страницы, gs — `**** Error` в stdout и код
        // 0; у нас — предупреждение. `LastPage` меньше 1 — страниц нет, код 0.
        with(&["-dFirstPage=0", "three.pdf"], (0, true), (0, false)),
        with(&["-dLastPage=0", "three.pdf"], (0, false), (0, false)),
    ]
}

fn args(case: &Case) -> Vec<&'static str> {
    N.iter().chain(case.args).copied().collect()
}

/// Ошибка в stdout: `**** Error`, `Error:`, `Unrecoverable error` (регистр — любой).
fn has_error(o: &std::process::Output) -> bool {
    String::from_utf8_lossy(&o.stdout)
        .to_ascii_lowercase()
        .contains("error")
}

/// Наша сторона по записанному ожиданию: код; ошибка в stderr и её дубль в stdout.
#[test]
fn nullpage_ours() {
    let d = dir("k10-ours");
    synth(&d);
    for case in cases() {
        let a = args(&case);
        let o = call(&bin(), &a, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        let got = (o.status.code().unwrap_or(-1), err.contains("Error: "));
        assert_eq!(got, case.ours, "{a:?}: {err}");
        assert_eq!(has_error(&o), case.ours.1, "{a:?}: дубль в stdout");
    }
    // Без `-q` — заставка и строки хода в stdout.
    let o = call(&bin(), &["-sDEVICE=nullpage", "two.pdf"], &d);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!(
            "{}\nProcessing pages 1 through 2.\nPage 1\nPage 2\n",
            pdfe_engine_cli::banner()
        )
    );
    // `-dNODISPLAY` и `nullpage` без `-o` — 0 (табл. A).
    for a in [
        &["-q", "-dNODISPLAY", "two.pdf"][..],
        &["-q", "-sDEVICE=nullpage", "two.pdf"],
    ] {
        assert_eq!(call(&bin(), a, &d).status.code(), Some(0), "{a:?}");
    }
    // Пустой выбор страниц — предупреждение текстом брифа (Р5), без имени файла.
    let o = call(
        &bin(),
        &[
            "-q",
            "-sDEVICE=nullpage",
            "-dFirstPage=3",
            "-dLastPage=1",
            "three.pdf",
        ],
        &d,
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "Warning: pages.none: no pages selected\n"
    );
    // Профиль ICC движка — код 0 (положительный контроль табл. G).
    let icc = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pdfe-color/profiles/ISOcoated_v2_bas.ICC")
        .display()
        .to_string();
    let key = format!("-sOutputICCProfile={icc}");
    let o = call(&bin(), &["-q", "-sDEVICE=nullpage", &key, "one.pdf"], &d);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// gs по записанному ожиданию: если ожидание расходится с gs, записанное устарело.
#[test]
fn nullpage_gs() {
    if without_gs("nullpage_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    let d = dir("k10-gs");
    synth(&d);
    for case in cases() {
        let a = args(&case);
        let o = call(Path::new(GS), &a, &d);
        let got = (o.status.code().unwrap_or(-1), has_error(&o));
        assert_eq!(
            got,
            case.gs,
            "gs {a:?}: {}",
            String::from_utf8_lossy(&o.stdout)
        );
    }
}

/// Дубль ошибки (Р10): при `-o файл` строка есть в stdout; при `-o -` и при
/// `-sstdout=%stderr` её там нет.
#[test]
fn error_duplicate() {
    let d = dir("dub");
    synth(&d);
    let run = |a: &[&str]| call(&bin(), a, &d);
    let o = run(&["-q", "-sDEVICE=nullpage", "-o", "out", "bad.pdf"]);
    let line = String::from_utf8_lossy(&o.stderr)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned();
    assert!(line.starts_with("Error: pdf.malformed: bad.pdf"), "{line}");
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("**** {line}\n"));
    for a in [
        &["-q", "-sDEVICE=nullpage", "-o", "-", "bad.pdf"][..],
        &["-q", "-sDEVICE=nullpage", "-o-", "bad.pdf"],
        &[
            "-sstdout=%stderr",
            "-sDEVICE=nullpage",
            "-o",
            "out",
            "bad.pdf",
        ],
    ] {
        let o = run(a);
        assert_eq!(o.status.code(), Some(1), "{a:?}");
        assert!(
            o.stdout.is_empty(),
            "{a:?}: {}",
            String::from_utf8_lossy(&o.stdout)
        );
        assert!(String::from_utf8_lossy(&o.stderr).contains("Error: pdf.malformed"));
    }
    // `-sstdout=%stderr` без `-q`: заставка — в stderr.
    let o = run(&["-sstdout=%stderr", "-sDEVICE=nullpage", "two.pdf"]);
    assert!(o.stdout.is_empty());
    assert!(String::from_utf8_lossy(&o.stderr).starts_with(&pdfe_engine_cli::banner()));
}

/// Случай `@`-файла: файлы `@`-файлов, аргументы; gs и мы — код, заставка в stdout,
/// ошибка в stdout, stdout пуст (`measurements.md`, посадка П1, табл. G).
struct Streamed {
    args: &'static [&'static str],
    gs: (i32, bool, bool, bool),
    ours: (i32, bool, bool, bool),
}

/// `@`-файлы табл. G: `-q`; `-sstdout=%stderr`; вывод в stdout.
const ARGS_FILES: [(&str, &str); 3] = [
    ("q.txt", "-q -sDEVICE=nullpage\n"),
    ("e.txt", "-sstdout=%stderr -sDEVICE=nullpage\n"),
    ("o.txt", "-q -sDEVICE=inkcov -r72 -o -\n"),
];

fn streamed() -> Vec<Streamed> {
    let with = |args, gs, ours| Streamed { args, gs, ours };
    vec![
        // `-q` из `@`-файла: заставки нет.
        with(
            &["@q.txt", "two.pdf"],
            (0, false, false, false),
            (0, false, false, true),
        ),
        // `-q` из `@`-файла и ошибка: в stdout только ошибка (у нас — дубль, Р10).
        with(
            &["@q.txt", "bad.pdf"],
            (0, false, true, false),
            (1, false, true, false),
        ),
        // `-sstdout=%stderr` из `@`-файла: stdout пуст, заставка и ошибка — в stderr.
        with(
            &["@e.txt", "bad.pdf"],
            (0, false, false, true),
            (1, false, false, true),
        ),
        // `-o -` из `@`-файла: в stdout только данные — строка `inkcov` (П3), как у gs.
        with(
            &["@o.txt", "one.pdf"],
            (0, false, false, false),
            (0, false, false, false),
        ),
    ]
}

fn streams_dir(name: &str) -> std::path::PathBuf {
    let d = dir(name);
    synth(&d);
    for (file, text) in ARGS_FILES {
        std::fs::write(d.join(file), text).expect("@-файл");
    }
    d
}

fn look(o: &std::process::Output, banner: &str) -> (i32, bool, bool, bool) {
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).contains(banner),
        has_error(o),
        o.stdout.is_empty(),
    )
}

/// Ключи потоков из `@`-файла (ревью диффа П1, п. 2): наша сторона по записанному
/// ожиданию.
#[test]
fn args_file_streams_ours() {
    let d = streams_dir("streams-ours");
    for case in streamed() {
        let a = case.args;
        let o = call(&bin(), a, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(
            look(&o, &pdfe_engine_cli::banner()),
            case.ours,
            "{a:?}: {err}"
        );
    }
    // Без `-q` и с `-sstdout=%stderr` из `@`-файла заставка — в stderr.
    let o = call(&bin(), &["@e.txt", "bad.pdf"], &d);
    assert!(String::from_utf8_lossy(&o.stderr).starts_with(&pdfe_engine_cli::banner()));
}

/// gs по записанному ожиданию.
#[test]
fn args_file_streams_gs() {
    if without_gs("args_file_streams_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    let d = streams_dir("streams-gs");
    for case in streamed() {
        let o = call(Path::new(GS), case.args, &d);
        assert_eq!(
            look(&o, "Ghostscript"),
            case.gs,
            "gs {:?}: {}",
            case.args,
            String::from_utf8_lossy(&o.stdout)
        );
    }
}
