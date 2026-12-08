//! K10 — `nullpage` against gs on the step 0 synthetics (codes and the presence of an error) and
//! the duplicate of the error in stdout (brief S1-47, P1, R10). gs — by the `gsref` path and
//! manifest, only on macOS; without gs — the check against the recorded expectation
//! (`measurements.md`: P1 step 0, Table A; part P1, Tables E and G).

mod common;

use std::path::Path;

use common::{bin, call, dir, synth};

/// gs of the stands: the same path as `gsref`.
const GS: &str = gsref::manifest::DEFAULT_GS;

/// gs is checked only on macOS (the `gsref` path and manifest).
fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: skipped — gs only on macOS");
    }
    skip
}

/// A case: arguments; gs — the code and whether there is an error in stdout (measurement); our code
/// and whether there is an error (stderr and the duplicate in stdout).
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
        // Table A: `nullpage` — 0, nothing.
        with(&["two.pdf"], (0, false), (0, false)),
        // A broken file: gs — 0 and `**** Error` in stdout; ours — 1 (R7).
        with(&["bad.pdf"], (0, true), (1, true)),
        // A broken xref: gs repairs silently, code 0; ours — a repair with the line
        // `Warning: pdf.repair_xref`, code 0 (S1-61 P4).
        with(&["brokenxref.pdf"], (0, false), (0, false)),
        // No file: 1 in both.
        with(&["nosuch.pdf"], (1, true), (1, true)),
        // A dummy `-f` before the input — no action.
        with(&["-fsp.ps", "one.pdf"], (0, false), (0, false)),
        // Table E: no second input — 1 in both.
        with(&["one.pdf", "nosuch.pdf"], (1, true), (1, true)),
        // Table E: `FirstPage > LastPage` — 0; gs has a line in stdout, we have a warning.
        with(
            &["-dFirstPage=3", "-dLastPage=1", "three.pdf"],
            (0, false),
            (0, false),
        ),
        // Table E: output kind keys on `nullpage` — no action.
        with(
            &["-r72.5", "-dNoUserUnit", "one.pdf"],
            (0, false),
            (0, false),
        ),
        // Table G: the profile is missing or is not ICC — gs 255 (`OutputICCProfile`) and 1
        // (`Default*Profile`); ours 1 (R10: there are no codes except 0 and 1).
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
        // Table G: `FirstPage` below 1 — all pages, gs — `**** Error` in stdout and code
        // 0; ours — a warning. `LastPage` below 1 — no pages, code 0.
        with(&["-dFirstPage=0", "three.pdf"], (0, true), (0, false)),
        with(&["-dLastPage=0", "three.pdf"], (0, false), (0, false)),
    ]
}

fn args(case: &Case) -> Vec<&'static str> {
    N.iter().chain(case.args).copied().collect()
}

/// An error in stdout: `**** Error`, `Error:`, `Unrecoverable error` (any case).
fn has_error(o: &std::process::Output) -> bool {
    String::from_utf8_lossy(&o.stdout)
        .to_ascii_lowercase()
        .contains("error")
}

/// Our side by the recorded expectation: the code; the error in stderr and its duplicate in stdout.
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
        assert_eq!(has_error(&o), case.ours.1, "{a:?}: duplicate in stdout");
    }
    // Without `-q` — the banner and progress lines in stdout.
    let o = call(&bin(), &["-sDEVICE=nullpage", "two.pdf"], &d);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!(
            "{}\nProcessing pages 1 through 2.\nPage 1\nPage 2\n",
            ifpdf::banner()
        )
    );
    // `-dNODISPLAY` and `nullpage` without `-o` — 0 (Table A).
    for a in [
        &["-q", "-dNODISPLAY", "two.pdf"][..],
        &["-q", "-sDEVICE=nullpage", "two.pdf"],
    ] {
        assert_eq!(call(&bin(), a, &d).status.code(), Some(0), "{a:?}");
    }
    // An empty page selection — a warning with the text of the brief (R5), without the file name.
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
    // The ICC profile of the engine — code 0 (a positive control of Table G).
    let icc = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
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

/// gs by the recorded expectation: if the expectation diverges from gs, the recorded one is stale.
#[test]
fn nullpage_gs() {
    if without_gs("nullpage_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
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

/// The error duplicate (R10): with `-o file` the line is in stdout; with `-o -` and with
/// `-sstdout=%stderr` it is not there.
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
    // `-sstdout=%stderr` without `-q`: the banner is in stderr.
    let o = run(&["-sstdout=%stderr", "-sDEVICE=nullpage", "two.pdf"]);
    assert!(o.stdout.is_empty());
    assert!(String::from_utf8_lossy(&o.stderr).starts_with(&ifpdf::banner()));
}

/// An `@`-file case: the files of the `@`-files, arguments; gs and ours — the code, the banner in
/// stdout, the error in stdout, stdout is empty (`measurements.md`, part P1, Table G).
struct Streamed {
    args: &'static [&'static str],
    gs: (i32, bool, bool, bool),
    ours: (i32, bool, bool, bool),
}

/// The `@`-files of Table G: `-q`; `-sstdout=%stderr`; output to stdout.
const ARGS_FILES: [(&str, &str); 3] = [
    ("q.txt", "-q -sDEVICE=nullpage\n"),
    ("e.txt", "-sstdout=%stderr -sDEVICE=nullpage\n"),
    ("o.txt", "-q -sDEVICE=inkcov -r72 -o -\n"),
];

fn streamed() -> Vec<Streamed> {
    let with = |args, gs, ours| Streamed { args, gs, ours };
    vec![
        // `-q` from an `@`-file: no banner.
        with(
            &["@q.txt", "two.pdf"],
            (0, false, false, false),
            (0, false, false, true),
        ),
        // `-q` from an `@`-file and an error: only the error in stdout (ours — a duplicate, R10).
        with(
            &["@q.txt", "bad.pdf"],
            (0, false, true, false),
            (1, false, true, false),
        ),
        // `-sstdout=%stderr` from an `@`-file: stdout is empty, the banner and the error are in
        // stderr.
        with(
            &["@e.txt", "bad.pdf"],
            (0, false, false, true),
            (1, false, false, true),
        ),
        // `-o -` from an `@`-file: only data in stdout — the `inkcov` line (P3), as in gs.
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
        std::fs::write(d.join(file), text).expect("@-file");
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

/// Stream keys from an `@`-file (diff review P1, item 2): our side by the recorded
/// expectation.
#[test]
fn args_file_streams_ours() {
    let d = streams_dir("streams-ours");
    for case in streamed() {
        let a = case.args;
        let o = call(&bin(), a, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(look(&o, &ifpdf::banner()), case.ours, "{a:?}: {err}");
    }
    // Without `-q` and with `-sstdout=%stderr` from an `@`-file the banner is in stderr.
    let o = call(&bin(), &["@e.txt", "bad.pdf"], &d);
    assert!(String::from_utf8_lossy(&o.stderr).starts_with(&ifpdf::banner()));
}

/// gs by the recorded expectation.
#[test]
fn args_file_streams_gs() {
    if without_gs("args_file_streams_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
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
