//! S1-61 П4: CLI читает битый вход, как режим gs (бриф П4, проверки (а)–(г)). Случаи —
//! `pdfe_cos::testing::broken::cases::all()`; вызов — `pdfe_engine_cli::run` в процессе,
//! файлы — во временной папке теста.
mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use common::{dir, raw_pdf, stream, synth};
use pdfe_cos::testing::broken::cases;
use pdfe_engine_cli::GsEnv;
use pdfe_model::{Bytes, Document, Layout, Limits, Repair, RepairKind, SaveOptions};

/// Случаи без `%PDF-` в окне заголовка: `input.not_pdf` на любой строке `pdfwrite`.
const NOT_PDF: [&str; 5] = [
    "head_missing",
    "head_junk_2k_abs",
    "head_win_1024",
    "head_win_1025",
    "head_tok_1025",
];

/// Режим gs по умолчанию: все виды, кроме видов «Выбор».
fn safe() -> Repair {
    Repair::only(Repair::gs().kinds().filter(|kind| !kind.choice()))
}

/// `-dPDFSTOPONERROR`: виды столбца «STOP».
fn stop() -> Repair {
    Repair::only(Repair::gs().kinds().filter(|kind| kind.stop()))
}

struct Ran {
    code: i32,
    out: Vec<u8>,
    err: String,
}

fn run_env(args: &[&str], env: &GsEnv) -> Ran {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = pdfe_engine_cli::run(&args, env, &mut &b""[..], &mut out, &mut err);
    Ran {
        code,
        out,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn run(args: &[&str]) -> Ran {
    run_env(args, &GsEnv::default())
}

fn path(p: &Path) -> &str {
    p.to_str().expect("путь UTF-8")
}

/// Строки `Warning: pdf.repair_*` stderr.
fn repair_lines(err: &str) -> Vec<&str> {
    err.lines()
        .filter(|line| line.starts_with("Warning: pdf.repair_"))
        .collect()
}

/// Коды строк `Warning: pdf.repair_*` по порядку.
fn repair_codes(err: &str) -> Vec<&str> {
    repair_lines(err)
        .iter()
        .filter_map(|line| line.strip_prefix("Warning: ")?.split(": ").next())
        .collect()
}

/// Коды `repair_warnings()` документа: по одному, по порядку `RepairKind`.
fn kinds_of(doc: &Document) -> Vec<&'static str> {
    let warnings = doc.repair_warnings();
    RepairKind::ALL
        .iter()
        .map(|kind| kind.code())
        .filter(|code| warnings.iter().any(|w| w.code == *code))
        .collect()
}

/// Оракул (а): открыть набором, записать `Auto` без чистки. Итог — байты или код ошибки и
/// коды починки документа после записи (открытие не удалось — пусто).
fn oracle(data: &[u8], repair: Repair) -> (Result<Vec<u8>, &'static str>, Vec<&'static str>) {
    let doc = match Document::open_with(Bytes::from(data.to_vec()), &Limits::default(), repair) {
        Ok(doc) => doc,
        Err(e) => return (Err(e.kind.code()), Vec::new()),
    };
    let saved = doc.save(&SaveOptions {
        layout: Layout::Auto,
        strip_unreachable: false,
        ..SaveOptions::default()
    });
    let codes = kinds_of(&doc);
    (
        saved.map(|s| s.bytes.to_vec()).map_err(|e| e.kind.code()),
        codes,
    )
}

fn case(name: &str) -> Vec<u8> {
    cases::all()
        .into_iter()
        .find(|(case, _)| *case == name)
        .map(|(_, data)| data)
        .unwrap_or_else(|| panic!("нет случая {name}"))
}

/// Записать случаи в папку: `<имя>.pdf`.
fn write_cases(d: &Path, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| {
            let p = d.join(format!("{name}.pdf"));
            std::fs::write(&p, case(name)).expect("вход");
            p
        })
        .collect()
}

/// `pdfwrite` с ключами перед входом: код, stderr, файл выхода.
fn pdfwrite(keys: &[&str], input: &Path, out: &Path) -> (Ran, Option<Vec<u8>>) {
    let _ = std::fs::remove_file(out);
    let mut args = vec!["-q", "-sDEVICE=pdfwrite", "-o", path(out)];
    args.extend_from_slice(keys);
    args.push(path(input));
    let ran = run(&args);
    let file = std::fs::read(out).ok();
    (ran, file)
}

/// Проверка (а): каждый случай, четыре строки `pdfwrite` против оракула API.
#[test]
fn pdfwrite_against_api() {
    let d = dir("s161-a");
    let lines: [(&[&str], Repair); 4] = [
        (&[], safe()),
        (&["--repair"], Repair::gs()),
        (&["-dPDFSTOPONERROR"], stop()),
        (&["-dPDFSTOPONERROR", "--repair"], stop()),
    ];
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        let input = d.join("in.pdf");
        std::fs::write(&input, &data).expect("вход");
        for (keys, repair) in &lines {
            let (ran, file) = pdfwrite(keys, &input, &d.join("out.pdf"));
            let mut fail = |what: String| failures.push(format!("{name} {keys:?}: {what}"));
            if NOT_PDF.contains(&name) {
                if ran.code != 1 || file.is_some() || !ran.err.contains("Error: input.not_pdf: ") {
                    fail(format!("ждали input.not_pdf: {} {}", ran.code, ran.err));
                }
                continue;
            }
            let (expected, codes) = oracle(&data, *repair);
            match expected {
                Ok(bytes) => {
                    if ran.code != 0 || file.as_deref() != Some(&bytes[..]) {
                        fail(format!(
                            "ждали код 0 и байты оракула: {} {}",
                            ran.code, ran.err
                        ));
                    }
                }
                Err(code) => {
                    let line = format!("Error: {code}: ");
                    if ran.code != 1 || file.is_some() || !ran.err.contains(&line) {
                        fail(format!("ждали {line}: {} {}", ran.code, ran.err));
                    }
                }
            }
            if repair_codes(&ran.err) != codes {
                fail(format!(
                    "строки {:?}, оракул {codes:?}",
                    repair_codes(&ran.err)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Строки покрытия `inkcov` на stdout.
fn inkcov(input: &Path) -> Ran {
    run(&["-q", "-sDEVICE=inkcov", "-o", "-", path(input)])
}

/// Проверка (б): без ключей, `--repair`, STOP по входам (Г15, Г16), Г17, заголовок,
/// `nullpage`, два входа.
#[test]
fn named_cases() {
    let d = dir("s161-b");
    let names = [
        "ok",
        "len_short",
        "dup_broken",
        "head_junk_abs",
        "xref_entry19",
        "xref_obj0_n",
        "size_small",
        "stream_cr",
        "gen_mismatch",
        "gen_entry1_body0",
        "xref_one_bad",
        "no_endobj_dict_ok",
        "xref_zero_off",
    ];
    let files = write_cases(&d, &names);
    let file = |name: &str| &files[names.iter().position(|n| *n == name).expect("случай")];
    let out = d.join("out.pdf");

    // Без ключей.
    let (ran, written) = pdfwrite(&[], file("len_short"), &out);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(written.is_some());
    assert_eq!(repair_codes(&ran.err), ["pdf.repair_length"]);
    let (short, ok) = (inkcov(file("len_short")), inkcov(file("ok")));
    assert_eq!((short.code, ok.code), (0, 0), "{} {}", short.err, ok.err);
    assert_eq!(short.out, ok.out, "inkcov: len_short против ok");
    // Растр: строки починки — только строкой конца (ревью диффа П4, п. 1).
    assert_eq!(
        repair_codes(&short.err),
        ["pdf.repair_length"],
        "{}",
        short.err
    );

    let (ran, written) = pdfwrite(&[], file("dup_broken"), &out);
    assert_eq!(ran.code, 1);
    assert!(written.is_none());
    let error = ran
        .err
        .lines()
        .find(|l| l.starts_with("Error: "))
        .unwrap_or("");
    assert!(error.starts_with("Error: pdf.malformed: "), "{}", ran.err);
    assert!(error.contains("duplicate"), "{error}");
    // Таблица `dup_broken` сдвинута (причина 4 Р3): перестройка, затем выбор тела —
    // строки `xref` и `duplicate` (полное множество кодов — по правилам Р3, `design.md`).
    let (ran, _) = pdfwrite(&["--repair"], file("dup_broken"), &out);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(
        repair_codes(&ran.err),
        ["pdf.repair_xref", "pdf.repair_duplicate"]
    );

    // STOP. Отказ — с кодом ошибки оракула при наборе STOP (ревью диффа П4, п. 2).
    let stop_error = |name: &str| {
        let code = oracle(&case(name), stop()).0.expect_err("STOP: отказ");
        format!("Error: {code}: ")
    };
    let stop_ok = [
        "ok",
        "head_junk_abs",
        "xref_entry19",
        "xref_obj0_n",
        "size_small",
        "stream_cr",
        "gen_mismatch",
        "gen_entry1_body0",
    ];
    for name in stop_ok {
        let (ran, written) = pdfwrite(&["-dPDFSTOPONERROR"], file(name), &out);
        assert!(ran.code == 0 && written.is_some(), "{name}: {}", ran.err);
    }
    for name in [
        "len_short",
        "xref_one_bad",
        "no_endobj_dict_ok",
        "xref_zero_off",
    ] {
        let (ran, written) = pdfwrite(&["-dPDFSTOPONERROR"], file(name), &out);
        assert!(
            ran.code == 1 && written.is_none() && ran.err.contains(&stop_error(name)),
            "{name}: {}",
            ran.err
        );
    }

    // Г15: любое значение и форма `-s`.
    for key in [
        "-dPDFSTOPONERROR=false",
        "-dPDFSTOPONERROR=0",
        "-sPDFSTOPONERROR=x",
    ] {
        let (ran, written) = pdfwrite(&[key], file("len_short"), &out);
        assert!(
            ran.code == 1 && written.is_none() && ran.err.contains(&stop_error("len_short")),
            "{key}: {}",
            ran.err
        );
    }
    let (ran, written) = pdfwrite(&["-sPDFSTOPONERROR=x"], file("ok"), &out);
    assert!(ran.code == 0 && written.is_some(), "-s…=x ok: {}", ran.err);

    // Г16: ключ действует на входы после него.
    let w = ["-q", "-sDEVICE=pdfwrite", "-o", path(&out)];
    let two = |first: &Path, second: &Path| {
        let _ = std::fs::remove_file(&out);
        let mut args = w.to_vec();
        args.extend([path(first), "-dPDFSTOPONERROR", path(second)]);
        (run(&args), std::fs::read(&out).ok())
    };
    let (ran, written) = two(file("ok"), file("len_short"));
    assert!(
        ran.code == 1 && written.is_none() && ran.err.contains(&stop_error("len_short")),
        "{}",
        ran.err
    );
    let (ran, written) = two(file("len_short"), file("ok"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let pages = |bytes: Vec<u8>| {
        Document::open_with(Bytes::from(bytes), &Limits::default(), Repair::gs())
            .expect("открытие")
            .page_count()
    };
    assert_eq!(
        pages(written.expect("выход")),
        pages(case("len_short")) + pages(case("ok"))
    );
    let _ = std::fs::remove_file(&out);
    let env = GsEnv {
        options: Some("-dPDFSTOPONERROR".into()),
        device: None,
    };
    let mut args = w.to_vec();
    args.push(path(file("len_short")));
    let ran = run_env(&args, &env);
    assert!(
        ran.code == 1 && !out.exists() && ran.err.contains(&stop_error("len_short")),
        "GS_OPTIONS: {}",
        ran.err
    );
    let (ran, written) = two(file("len_short"), file("len_short"));
    assert!(
        ran.code == 1 && written.is_none() && ran.err.contains(&stop_error("len_short")),
        "{}",
        ran.err
    );
    let before: Vec<&str> = ran
        .err
        .lines()
        .take_while(|l| !l.starts_with("Error: "))
        .collect();
    let before = before.join("\n");
    assert_eq!(repair_codes(&before), ["pdf.repair_length"], "{}", ran.err);
    assert!(ran.err.contains("Error: "), "{}", ran.err);
    // Вход открыт, выбор страниц не удался: его строки — перед `Error:` (ревью диффа П4, п. 3).
    let _ = std::fs::remove_file(&out);
    let mut args = w.to_vec();
    args.extend(["-sPageList=9", path(file("len_short"))]);
    let ran = run(&args);
    assert!(ran.code == 1 && !out.exists(), "{}", ran.err);
    let (before, error) = ran
        .err
        .split_once("Error: ")
        .unwrap_or_else(|| panic!("нет Error: {}", ran.err));
    assert!(error.starts_with("pages."), "{}", ran.err);
    assert_eq!(repair_codes(before), ["pdf.repair_length"], "{}", ran.err);

    // Г17: нет ресурса у `Do` — ошибка содержимого, ключ её не ищет.
    let noxobj = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Resources << >> /Contents 4 0 R >>"
            .into(),
        stream("", "/X1 Do"),
    ]);
    let noxobj_path = d.join("noxobj.pdf");
    std::fs::write(&noxobj_path, noxobj).expect("вход");
    let (ran, written) = pdfwrite(&["-dPDFSTOPONERROR"], &noxobj_path, &out);
    assert!(ran.code == 0 && written.is_some(), "Г17: {}", ran.err);

    // Заголовок: `%PDF-` начинается в окне 1 024 байт.
    let head = |junk: usize| {
        let mut data = vec![b'x'; junk - 1];
        data.push(b'\n');
        data.extend(case("ok"));
        let p = d.join(format!("head{junk}.pdf"));
        std::fs::write(&p, data).expect("вход");
        pdfwrite(&[], &p, &out).0
    };
    let ran = head(1023);
    assert_eq!(ran.code, 0, "1023: {}", ran.err);
    let ran = head(1024);
    assert!(
        ran.code == 1 && ran.err.contains("Error: input.not_pdf: "),
        "1024: {}",
        ran.err
    );

    // `nullpage`.
    let null = |p: &Path| run(&["-q", "-sDEVICE=nullpage", path(p)]);
    let ran = null(file("xref_zero_off"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let label = path(file("xref_zero_off"));
    let lines = repair_lines(&ran.err);
    assert_eq!(lines.len(), 1, "{}", ran.err);
    assert!(
        lines[0].starts_with(&format!("Warning: pdf.repair_xref_zero: {label}: "))
            && !lines[0].contains("page"),
        "{}",
        lines[0]
    );
    // Растр: одна строка конца, без строк страниц (ревью диффа П4, п. 1).
    let ran = inkcov(file("xref_zero_off"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let lines = repair_lines(&ran.err);
    assert!(
        lines.len() == 1
            && lines[0].starts_with(&format!("Warning: pdf.repair_xref_zero: {label}: ")),
        "{}",
        ran.err
    );
    // Цветопроба (S1-47 П5а): те же строки починки, что у `nullpage`.
    let png = d.join("proof.png");
    let proof = run(&[
        "-q",
        "-sDEVICE=png16m",
        "-difPDFProof",
        "-o",
        path(&png),
        path(file("xref_zero_off")),
    ]);
    let ran_null = null(file("xref_zero_off"));
    assert_eq!(proof.code, 0, "{}", proof.err);
    assert_eq!(
        repair_lines(&proof.err),
        repair_lines(&ran_null.err),
        "{}",
        proof.err
    );
    synth(&d);
    let ran = null(&d.join("brokenxref.pdf"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(repair_codes(&ran.err), ["pdf.repair_xref"]);
    let ran = null(&d.join("bad.pdf"));
    assert_eq!(ran.code, 1);
    let bad = path(&d.join("bad.pdf")).to_owned();
    assert!(
        ran.err.contains(&format!("Error: pdf.malformed: {bad}")),
        "{}",
        ran.err
    );

    // Два входа на `pdfwrite`.
    let both = |first: &Path, second: &Path| {
        let _ = std::fs::remove_file(&out);
        let mut args = w.to_vec();
        args.extend([path(first), path(second)]);
        run(&args)
    };
    let ran = both(file("len_short"), file("len_short"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(repair_codes(&ran.err), ["pdf.repair_length"; 2]);
    let ran = both(file("ok"), file("xref_zero_off"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let lines = repair_lines(&ran.err);
    assert_eq!(lines.len(), 1, "{}", ran.err);
    assert!(
        lines[0].starts_with(&format!("Warning: pdf.repair_xref_zero: {label}: ")),
        "{}",
        lines[0]
    );

    // `--repair` где угодно и в `GS_OPTIONS`; не точное слово — `switch.unknown`.
    let mut args = w.to_vec();
    args.extend([path(file("dup_broken")), "--repair"]);
    assert_eq!(run(&args).code, 0);
    let env = GsEnv {
        options: Some("--repair".into()),
        device: None,
    };
    let mut args = w.to_vec();
    args.push(path(file("dup_broken")));
    assert_eq!(run_env(&args, &env).code, 0);
    for key in ["--repair=gs", "--repairs"] {
        let (ran, _) = pdfwrite(&[key], file("ok"), &out);
        assert!(
            ran.code == 1 && ran.err.contains("Error: switch.unknown: "),
            "{key}: {}",
            ran.err
        );
    }
}

/// `info` через API: код, JSON и заметки (п. 5 брифа).
fn info_api(data: &[u8], repair: Repair) -> (i32, String, String) {
    let doc = match Document::open_with(Bytes::from(data.to_vec()), &Limits::default(), repair) {
        Ok(doc) => doc,
        Err(e) => return (1, String::new(), e.kind.code().to_owned()),
    };
    match pdfe_info::info(&doc, &pdfe_info::Limits::default()) {
        Ok(report) => {
            let mut json = serde_json::to_string_pretty(&report.data).expect("JSON");
            json.push('\n');
            let notes: String = report
                .notes
                .iter()
                .map(|n| format!("Warning: {}: {}\n", n.code, n.text))
                .collect();
            (0, json, notes)
        }
        Err(e) => (1, String::new(), e.kind.code().to_owned()),
    }
}

fn file_repairs(out: &[u8]) -> Vec<String> {
    let json: serde_json::Value = serde_json::from_slice(out).expect("JSON");
    serde_json::from_value(json["file"]["repairs"].clone()).expect("file.repairs")
}

/// Проверка (в): `info` по каждому случаю против API; `--repair` до и после файла; разбор.
#[test]
fn info_against_api() {
    let d = dir("s161-v");
    let input = d.join("in.pdf");
    let f = path(&input);
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        std::fs::write(&input, &data).expect("вход");
        let lines: [(Vec<&str>, Repair); 3] = [
            (vec!["info", f], safe()),
            (vec!["info", "--repair", f], Repair::gs()),
            (vec!["info", f, "--repair"], Repair::gs()),
        ];
        for (args, repair) in lines {
            let ran = run(&args);
            let (code, json, notes) = info_api(&data, repair);
            let same = if code == 0 {
                ran.code == 0 && ran.out == json.as_bytes() && ran.err == notes
            } else {
                ran.code == 1 && ran.err.starts_with(&format!("Error: {notes}: "))
            };
            if !same {
                failures.push(format!("{name} {args:?}: {} {}", ran.code, ran.err));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let files = write_cases(&d, &["ok", "len_short", "xref_zero_off", "dup_broken"]);
    let repairs = |p: &Path| {
        let ran = run(&["info", path(p)]);
        assert_eq!(ran.code, 0, "{}", ran.err);
        (file_repairs(&ran.out), ran.err)
    };
    assert_eq!(repairs(&files[1]).0, ["pdf.repair_length"]);
    assert_eq!(repairs(&files[2]).0, ["pdf.repair_xref_zero"]);
    let (ok, err) = repairs(&files[0]);
    assert!(
        ok.is_empty() && !err.contains("pdf.repair_"),
        "{ok:?} {err}"
    );
    let ran = run(&["info", path(&files[3])]);
    assert!(
        ran.code == 1 && ran.err.starts_with("Error: pdf.malformed: "),
        "{}",
        ran.err
    );
    // Как в (б): перестройка и выбор тела; порядок — `file.repairs` `pdfe_info`.
    let ran = run(&["info", "--repair", path(&files[3])]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(
        file_repairs(&ran.out),
        ["pdf.repair_duplicate", "pdf.repair_xref"]
    );

    let ok = path(&files[0]);
    for args in [
        vec!["info", "--repair"],
        vec!["info", "--repair", "gs", ok],
        vec!["info", "--repair", "safe", ok],
        vec!["info", ok, "--repair", "gs"],
        vec!["info", "--repair", ok, "--repair"],
    ] {
        let ran = run(&args);
        assert!(
            ran.code == 1 && ran.err.starts_with("Error: cli.usage: "),
            "{args:?}: {}",
            ran.err
        );
    }
    for args in [vec!["info", "--repairs"], vec!["info", "--repair=gs"]] {
        let ran = run(&args);
        assert!(
            ran.code == 1 && ran.err.starts_with("Error: input.not_found: "),
            "{args:?}: {}",
            ran.err
        );
    }
}

/// Проверка (г): строка (а) без ключей и `info` дважды — те же код, stdout, stderr и байты.
#[test]
fn deterministic() {
    let d = dir("s161-g");
    let input = d.join("in.pdf");
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        std::fs::write(&input, &data).expect("вход");
        let once = || {
            let (ran, file) = pdfwrite(&[], &input, &d.join("out.pdf"));
            let info = run(&["info", path(&input)]);
            (
                ran.code, ran.out, ran.err, file, info.code, info.out, info.err,
            )
        };
        if once() != once() {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
