//! К7 — вход (бриф S1-47, П4): командная строка gs без подкоманды, имя файла бинарника
//! на поведение не влияет, своя версия, окружение gs читается всегда; подкоманда `info`.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{bin, call, dir, pdf};
use pdfe_engine_cli::gs::{TRADEMARK, help};
use pdfe_engine_cli::{BIN, GS_COMPAT, NAME, VERSION, banner};

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Папка теста с двухстраничным `two.pdf`.
fn two(name: &str) -> PathBuf {
    let d = dir(name);
    std::fs::write(d.join("two.pdf"), pdf(&["0 0 0 1 k 10 10 20 20 re f", ""])).unwrap();
    d
}

/// Запуск с одной переменной окружения gs: обе сняты, затем задана `var`
/// (`common::call` их снимает и своей не даёт).
fn call_env(program: &Path, args: &[&str], cwd: &Path, var: (&str, &str)) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env_remove("GS_OPTIONS")
        .env_remove("GS_DEVICE")
        .env(var.0, var.1)
        .output()
        .expect("запуск бинарника")
}

/// `[[bin]] name` манифеста равен константе `BIN`.
#[test]
fn bin_name_is_constant() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("манифест");
    let section = manifest.split("[[bin]]").nth(1).expect("[[bin]]");
    let name = section
        .lines()
        .find_map(|l| l.trim().strip_prefix("name = "))
        .expect("name");
    assert_eq!(name.trim_matches('"'), BIN);
    assert_eq!(bin().file_stem().and_then(|s| s.to_str()), Some(BIN));
}

/// К7 (а): командная строка gs — без подкоманды; без `-q` в stdout заставка и строки хода.
#[test]
fn gs_line_without_subcommand() {
    let d = two("k7-line");
    let o = call(&bin(), &["-q", "-sDEVICE=nullpage", "two.pdf"], &d);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
    let o = call(&bin(), &["-sDEVICE=nullpage", "two.pdf"], &d);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        format!(
            "{}\nProcessing pages 1 through 2.\nPage 1\nPage 2\n",
            banner()
        )
    );
}

/// К7 (б): символьная ссылка с именем `gs` и сам бинарник отвечают одинаково.
#[cfg(unix)]
#[test]
fn file_name_does_not_matter() {
    let d = two("k7-link");
    let links = d.join("link");
    std::fs::create_dir_all(&links).expect("папка ссылки");
    let gs = links.join("gs");
    std::os::unix::fs::symlink(bin(), &gs).expect("ссылка gs");
    let same = |a: &Output, b: &Output, what: &str| {
        assert_eq!(
            (a.status.code(), stdout(a), stderr(a)),
            (b.status.code(), stdout(b), stderr(b)),
            "{what}"
        );
    };
    for args in [
        &["--version"][..],
        &["-v"],
        &["-h"],
        &["-q", "-sDEVICE=nullpage", "two.pdf"],
    ] {
        same(
            &call(&bin(), args, &d),
            &call(&gs, args, &d),
            &format!("{args:?}"),
        );
    }
    let args = ["-q", "two.pdf"];
    let var = ("GS_DEVICE", "nullpage");
    let ours = call_env(&bin(), &args, &d, var);
    assert_eq!(ours.status.code(), Some(0), "{}", stderr(&ours));
    same(&ours, &call_env(&gs, &args, &d, var), "GS_DEVICE");
}

/// К7 (в): `--version` — своя версия строкой `BIN VERSION`; `-v` и заставка — `NAME
/// VERSION`; номера gs и слова «Ghostscript» в них нет.
#[test]
fn own_version() {
    let d = two("k7-version");
    let mut seen = Vec::new();
    for args in [&["--version"][..], &["-q", "--version"]] {
        let o = call(&bin(), args, &d);
        assert_eq!(o.status.code(), Some(0), "{args:?}");
        assert_eq!(stdout(&o), format!("{BIN} {VERSION}\n"), "{args:?}");
        seen.push(stdout(&o));
    }
    let o = call(&bin(), &["-v"], &d);
    assert_eq!(stdout(&o), format!("{NAME} {VERSION}\n"));
    seen.push(stdout(&o));
    let o = call(&bin(), &["-sDEVICE=nullpage", "two.pdf"], &d);
    let first = stdout(&o).lines().next().unwrap_or("").to_owned();
    assert_eq!(first, banner());
    seen.push(first);
    for text in seen {
        assert!(
            !text.contains(GS_COMPAT) && !text.contains("Ghostscript"),
            "{text}"
        );
    }
}

/// Ширина первого изображения PAM `o.pam` в папке `d` после запуска `o`.
fn pam_width(d: &Path, o: &Output) -> String {
    assert_eq!(o.status.code(), Some(0), "{}", stderr(o));
    let pam = std::fs::read(d.join("o.pam")).expect("o.pam");
    std::fs::remove_file(d.join("o.pam")).expect("удалить o.pam");
    String::from_utf8_lossy(&pam)
        .lines()
        .find_map(|l| l.strip_prefix("WIDTH ").map(str::to_owned))
        .expect("WIDTH")
}

/// К7 (г): окружение gs читается при любом имени и входе: `GS_DEVICE` — устройство;
/// `GS_OPTIONS=-r300` действует как `-r300` в строке; двойная кавычка в нём — `env.quote`.
#[test]
fn environment_is_read() {
    let d = two("k7-env");
    let o = call_env(&bin(), &["-q", "two.pdf"], &d, ("GS_DEVICE", "nullpage"));
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let line = ["-q", "-sDEVICE=pamcmyk32", "-o", "o.pam", "two.pdf"];
    let from_env = pam_width(&d, &call_env(&bin(), &line, &d, ("GS_OPTIONS", "-r300")));
    let mut with_r = vec!["-r300"];
    with_r.extend(line);
    let in_line = pam_width(&d, &call(&bin(), &with_r, &d));
    let without = pam_width(&d, &call(&bin(), &line, &d));
    assert_eq!(from_env, in_line);
    assert_ne!(from_env, without);
    let o = call_env(&bin(), &line, &d, ("GS_OPTIONS", "-dFirstPage=\"1\""));
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).starts_with("Error: env.quote: "),
        "{}",
        stderr(&o)
    );
}

/// К7 (д): вход один. Без аргументов — справка; `info` — подкоманда, её аргументы — имена
/// файлов; `gs` и `help` — имена входов, `-V` — незнакомый ключ.
#[test]
fn single_entry() {
    let d = two("k7-single");
    assert!(!d.join("gs").exists());
    let o = call(&bin(), &[], &d);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stdout(&o), help());
    // `info two.pdf` — JSON, как раньше: `info_prints_json`.
    for a in ["-h", "--version"] {
        let o = call(&bin(), &["info", a], &d);
        assert_eq!(o.status.code(), Some(1), "info {a}");
        let e = stderr(&o);
        assert!(
            e.starts_with(&format!("Error: input.not_found: {a}")),
            "{e}"
        );
    }
    // Старая форма с подкомандой `gs`: `gs` — первый вход, устройство после него не
    // применяется (Р2), а устройство проверяется раньше входов (Р10).
    let o = call(&bin(), &["gs", "-q", "-sDEVICE=nullpage", "two.pdf"], &d);
    assert_eq!(o.status.code(), Some(1));
    let e = stderr(&o);
    assert!(
        e.starts_with(
            "Error: device.none: no device given (-sDEVICE after the first input is not applied)"
        ),
        "{e}"
    );
    let o = call(&bin(), &["-q", "-sDEVICE=nullpage", "gs"], &d);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).starts_with("Error: input.not_found: gs"),
        "{}",
        stderr(&o)
    );
    let o = call(&bin(), &["-V", "-q", "-sDEVICE=nullpage", "two.pdf"], &d);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("Warning: switch.ignored: -V"),
        "{}",
        stderr(&o)
    );
    let o = call(&bin(), &["help"], &d);
    assert_eq!(o.status.code(), Some(1));
    assert!(!stdout(&o).contains(TRADEMARK), "{}", stdout(&o));
}

/// Товарный знак — в справке, в заставке его нет; `-?` и `--help` печатают ту же справку,
/// что `-h` (бриф, п. 5).
#[test]
fn trademark_only_in_help() {
    let d = dir("k7-help");
    let o = call(&bin(), &["-h"], &d);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains(TRADEMARK));
    for args in [&["-?"][..], &["--help"]] {
        let same = call(&bin(), args, &d);
        assert_eq!(
            (same.status.code(), stdout(&same)),
            (o.status.code(), stdout(&o)),
            "{args:?}"
        );
    }
    let o = call(&bin(), &["-v"], &d);
    assert!(!stdout(&o).contains("Artifex"));
}

/// `info` — паспорт `pdfe_info::info` в JSON; нет файла — код 1.
#[test]
fn info_prints_json() {
    let d = dir("info");
    std::fs::write(d.join("two.pdf"), pdf(&["0 0 0 1 k 10 10 20 20 re f", ""])).unwrap();
    let o = call(&bin(), &["info", "two.pdf"], &d);
    assert!(o.status.success(), "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(v["page_count"], 2);
    let o = call(&bin(), &["info", "nosuch.pdf"], &d);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).starts_with("Error: input.not_found: "));
}
