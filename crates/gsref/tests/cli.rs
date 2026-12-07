//! A4: интеграционные тесты бинарника `gsref` (`CARGO_BIN_EXE_gsref`, окружение —
//! через `Command::env`).
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::*;
use gsref::{Device, Recipe, hex, sha256};

fn gsref(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gsref"));
    command.args(args).env_remove("PDFE_GSREF_CACHE");
    command
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Список из одного входа.
fn list(temp: &Temp, name: &str, pdf: &[u8]) -> PathBuf {
    let path = temp.path(&format!("src/{name}.pdf"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, pdf).unwrap();
    let list = temp.path(&format!("{name}.tsv"));
    fs::write(&list, format!("{}\t{name}\n", path.display())).unwrap();
    list
}

fn str(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn report(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(dir.join("report.json")).unwrap()).unwrap()
}

#[test]
fn bad_arguments_exit_two() {
    for args in [
        vec![],
        vec!["what"],
        vec!["ref"],
        vec!["ref", "--list", "x.tsv", "--bogus"],
        vec!["run", "--list", "x.tsv"],
        vec![
            "run", "--list", "x.tsv", "--side", "preview", "--dpi", "72,72",
        ],
        // П5а: `--pdfe` снят, `--engine` без файла — ошибка с подсказкой сборки.
        vec!["run", "--list", "x.tsv", "--side", "preview", "--pdfe", "x"],
        vec!["ref", "--list", "x.tsv", "--aa", "4"],
    ] {
        let output = gsref(&args).output().unwrap();
        assert_eq!(code(&output), 2, "{args:?}: {}", text(&output));
    }
    let help = gsref(&["--help"]).output().unwrap();
    assert_eq!(code(&help), 0);
    assert!(text(&help).contains("gsref run"));
}

/// `GS_OPTIONS=-dGraphicsAlphaBits=4` в окружении `gsref` эталон не меняет: на странице
/// с линией gs с этой переменной даёт другой растр (ревьюер М4), стенд — тот же.
#[test]
fn gs_options_in_environment_do_not_leak() {
    if !gs_ready("gs_options_in_environment_do_not_leak") {
        return;
    }
    let temp = Temp::new("gsopt");
    let pdf = pdf(&["0 0 0 1 K 2 w 10 10 m 60 60 l S\n"], 80, 80, &[]);
    let list = list(&temp, "line", &pdf);
    // Без стенда переменная меняет выход gs.
    let direct = |with: bool, out: &str| {
        let mut command = Command::new(GS);
        command.args([
            "-q",
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-sDEVICE=png16m",
            "-r72",
            &format!("-sOutputFile={}", temp.path(out).display()),
            str(&temp.path("src/line.pdf")),
        ]);
        if with {
            command.env("GS_OPTIONS", "-dGraphicsAlphaBits=4");
        } else {
            command.env_remove("GS_OPTIONS");
        }
        assert!(command.output().unwrap().status.success());
        fs::read(temp.path(out)).unwrap()
    };
    assert_ne!(direct(true, "with.png"), direct(false, "without.png"));
    let hashes = |name: &str, with: bool| {
        let mut command = gsref(&[
            "ref",
            "--list",
            str(&list),
            "--device",
            "png16m",
            "--dpi",
            "72",
            "--cache",
            str(&temp.path(&format!("cache-{name}"))),
            "--inputs",
            str(&temp.path("inputs")),
            "--out",
            str(&temp.path(&format!("out-{name}"))),
        ]);
        if with {
            command.env("GS_OPTIONS", "-dGraphicsAlphaBits=4");
        } else {
            command.env_remove("GS_OPTIONS");
        }
        let output = command.output().unwrap();
        assert_eq!(code(&output), 0, "{}", text(&output));
        report(&temp.path(&format!("out-{name}")))["pages"][0]["dpi"][0]["planes"].clone()
    };
    assert_eq!(hashes("with", true), hashes("without", false));
}

/// `--gs` — обёртка `exec /opt/homebrew/bin/gs "$@"`: путь и sha256 другие — код 2 и
/// шаги восстановления в выводе.
#[test]
fn wrapper_gs_is_refused() {
    if !gs_ready("wrapper_gs_is_refused") {
        return;
    }
    let temp = Temp::new("wrapper");
    let wrapper = temp.path("gs");
    fs::write(&wrapper, format!("#!/bin/sh\nexec {GS} \"$@\"\n")).unwrap();
    fs::set_permissions(&wrapper, fs::metadata(GS).unwrap().permissions()).unwrap();
    let list = list(
        &temp,
        "one",
        &pdf(&["0 0 0 1 k 0 0 5 5 re f\n"], 50, 50, &[]),
    );
    for args in [
        vec!["manifest", "--gs", str(&wrapper)],
        vec![
            "ref",
            "--list",
            str(&list),
            "--gs",
            str(&wrapper),
            "--cache",
            str(&temp.path("cache")),
            "--inputs",
            str(&temp.path("inputs")),
        ],
    ] {
        let output = gsref(&args).output().unwrap();
        assert_eq!(code(&output), 2, "{args:?}: {}", text(&output));
        let said = text(&output);
        assert!(said.contains("corpus-private/brew-kegs/"), "{said}");
        assert!(said.contains("tar -xpf"), "{said}");
        assert!(said.contains("PDFE_GSREF_SKIP=1"), "{said}");
    }
    assert!(!temp.path("cache").exists());
}

/// Пластины `tiffsep` 72 dpi входа `pdf` из кеша `ref` → файлы стороны `dir` под
/// sha256 входа `under` (Р6: `p(Cyan).tif` …).
fn side_from(temp: &Temp, name: &str, pdf: &[u8], under: &[u8], root: &Path) {
    let list = list(temp, name, pdf);
    let cache = temp.path("cache");
    let output = gsref(&[
        "ref",
        "--list",
        str(&list),
        "--dpi",
        "72",
        "--cache",
        str(&cache),
        "--inputs",
        str(&temp.path("inputs")),
        "--out",
        str(&temp.path(&format!("ref-{name}"))),
    ])
    .output()
    .unwrap();
    assert_eq!(code(&output), 0, "{}", text(&output));
    let key = Recipe::new(Device::Tiffsep, 72).key();
    let manifest = fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join(hex(&sha256(pdf))).is_dir())
        .unwrap();
    let entry = manifest.join(hex(&sha256(pdf))).join(&key).join("p1");
    let target = root.join(hex(&sha256(under))).join(format!("p1-{key}"));
    let _ = fs::remove_dir_all(&target);
    fs::create_dir_all(&target).unwrap();
    for process in ["Cyan", "Magenta", "Yellow", "Black"] {
        fs::copy(
            entry.join(format!("p1({process}).tif")),
            target.join(format!("p({process}).tif")),
        )
        .unwrap();
    }
}

/// Сторона `dir` на парах З7 при `--dpi 72`: равные — 0; линия 2 px против 1 px — 1;
/// сдвиг на 1 px — 0. Два `report.json` одних данных побайтно равны.
#[test]
fn dir_side_exit_codes() {
    if !gs_ready("dir_side_exit_codes") {
        return;
    }
    let temp = Temp::new("dir");
    let reference = pdf(&["0 0 0 1 k 20 10 1 50 re f\n"], 80, 80, &[]);
    let list = list(&temp, "reference", &reference);
    let root = temp.path("side");
    let run = |out: &str| {
        let output = gsref(&[
            "run",
            "--list",
            str(&list),
            "--dpi",
            "72",
            "--side",
            &format!("dir:{}", root.display()),
            "--cache",
            str(&temp.path("cache")),
            "--inputs",
            str(&temp.path("inputs")),
            "--out",
            str(&temp.path(out)),
        ])
        .output()
        .unwrap();
        (code(&output), text(&output))
    };
    let cases = [
        ("same", "0 0 0 1 k 20 10 1 50 re f\n", 0, "match"),
        ("wide", "0 0 0 1 k 20 10 2 50 re f\n", 1, "divergence"),
        ("moved", "0 0 0 1 k 21 10 1 50 re f\n", 0, "tolerance"),
    ];
    for (name, content, expected, verdict) in cases {
        side_from(
            &temp,
            name,
            &pdf(&[content], 80, 80, &[]),
            &reference,
            &root,
        );
        let (got, said) = run(&format!("out-{name}"));
        let detail =
            fs::read_to_string(temp.path(&format!("out-{name}/report.json"))).unwrap_or_default();
        assert_eq!(got, expected, "{name}: {said}\n{detail}");
        let page = &report(&temp.path(&format!("out-{name}")))["pages"][0];
        assert_eq!(page["verdict"], verdict, "{name}");
        assert_eq!(page["only_72dpi"], verdict == "tolerance");
    }
    // Тот же прогон ещё раз — `report.json` побайтно равен.
    let (again, _) = run("out-moved-2");
    assert_eq!(again, 0);
    assert_eq!(
        fs::read(temp.path("out-moved/report.json")).unwrap(),
        fs::read(temp.path("out-moved-2/report.json")).unwrap()
    );
    // Сторона без каталога страницы — отказ стороны, код 1.
    fs::remove_dir_all(&root).unwrap();
    let (missing, said) = run("out-missing");
    assert_eq!(missing, 1, "{said}");
    assert_eq!(
        report(&temp.path("out-missing"))["pages"][0]["dpi"][0]["code"],
        "side.missing"
    );
}

/// Файл `NOT_READY` в каталоге страницы стороны `dir` при `--dpi 72` — «не умеем», код 4.
#[test]
fn not_ready_exit_four() {
    if !gs_ready("not_ready_exit_four") {
        return;
    }
    let temp = Temp::new("notready");
    let reference = pdf(&["0 0 0 1 k 20 10 1 50 re f\n"], 80, 80, &[]);
    let list = list(&temp, "reference", &reference);
    let root = temp.path("side");
    let page = root
        .join(hex(&sha256(&reference)))
        .join(format!("p1-{}", Recipe::new(Device::Tiffsep, 72).key()));
    fs::create_dir_all(&page).unwrap();
    fs::write(page.join("NOT_READY"), "текст — R8\n").unwrap();
    let output = gsref(&[
        "run",
        "--list",
        str(&list),
        "--dpi",
        "72",
        "--side",
        &format!("dir:{}", root.display()),
        "--cache",
        str(&temp.path("cache")),
        "--inputs",
        str(&temp.path("inputs")),
        "--out",
        str(&temp.path("out")),
    ])
    .output()
    .unwrap();
    assert_eq!(code(&output), 4, "{}", text(&output));
    let dpi = &report(&temp.path("out"))["pages"][0]["dpi"][0];
    assert_eq!(dpi["status"], "not_ready");
    assert_eq!(dpi["code"], "текст — R8");
}

/// `broken_info.pdf`: эталон есть, `gs_complaint` — да; `Producer` нет ни в кеше, ни в
/// отчёте.
#[test]
fn complaint_reaches_report_without_text() {
    if !gs_ready("complaint_reaches_report_without_text") {
        return;
    }
    let temp = Temp::new("broken");
    let list = list(&temp, "broken", &broken_info_pdf());
    let output = gsref(&[
        "ref",
        "--list",
        str(&list),
        "--cache",
        str(&temp.path("cache")),
        "--inputs",
        str(&temp.path("inputs")),
        "--out",
        str(&temp.path("out")),
    ])
    .output()
    .unwrap();
    assert_eq!(code(&output), 0, "{}", text(&output));
    let page = &report(&temp.path("out"))["pages"][0];
    for dpi in 0..2 {
        assert_eq!(page["dpi"][dpi]["gs_complaint"], true);
    }
    for word in ["producer", "secret", "title", "****"] {
        assert_eq!(any_file_contains(&temp.path("out"), word), None, "{word}");
        assert_eq!(any_file_contains(&temp.path("cache"), word), None, "{word}");
    }
    assert!(!text(&output).to_ascii_lowercase().contains("producer"));
}

/// Пример ревьюера `e6` (ревью диффа, решение координатора 3): плашка `BLACK` рядом с
/// процессной `Black` — у стороны `dir` файлы `p(Black).tif` и `s1(BLACK).tif`, имена
/// законны, итог «совпал».
#[test]
fn dir_side_accepts_case_twins() {
    if !gs_ready("dir_side_accepts_case_twins") {
        return;
    }
    let temp = Temp::new("e6");
    let reference = pdf(&[&spot_rect(0, 1.0, 5, 5, 20, 20)], 40, 30, &[b"BLACK"]);
    let list = list(&temp, "black", &reference);
    let cache = temp.path("cache");
    let inputs = temp.path("inputs");
    let (ref_out, run_out) = (temp.path("ref"), temp.path("run"));
    let common = [
        "--dpi",
        "72",
        "--cache",
        str(&cache),
        "--inputs",
        str(&inputs),
    ];
    let mut args = vec!["ref", "--list", str(&list), "--out", str(&ref_out)];
    args.extend(common);
    let output = gsref(&args).output().unwrap();
    assert_eq!(code(&output), 0, "{}", text(&output));
    let key = Recipe::new(Device::Tiffsep, 72).key();
    let sha = hex(&sha256(&reference));
    let entry = fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join(&sha).is_dir())
        .unwrap()
        .join(&sha)
        .join(&key)
        .join("p1");
    let root = temp.path("side");
    let target = root.join(&sha).join(format!("p1-{key}"));
    fs::create_dir_all(&target).unwrap();
    for (from, to) in [
        ("p1(Cyan).tif", "p(Cyan).tif"),
        ("p1(Magenta).tif", "p(Magenta).tif"),
        ("p1(Yellow).tif", "p(Yellow).tif"),
        ("p1(Black).tif", "p(Black).tif"),
        ("p1(BLACK0).tif", "s1(BLACK).tif"),
    ] {
        fs::copy(entry.join(from), target.join(to)).unwrap();
    }
    let side = format!("dir:{}", root.display());
    let mut args = vec![
        "run",
        "--list",
        str(&list),
        "--side",
        &side,
        "--out",
        str(&run_out),
    ];
    args.extend(common);
    let output = gsref(&args).output().unwrap();
    assert_eq!(code(&output), 0, "{}", text(&output));
    assert_eq!(report(&run_out)["pages"][0]["verdict"], "match");
}

/// Вход без метки с длинным кириллическим путём: имя вырезки — 12 знаков sha256, а не
/// путь в `%XX` (иначе `File name too long`).
#[test]
fn crop_name_without_label() {
    if !gs_ready("crop_name_without_label") {
        return;
    }
    let temp = Temp::new("crop");
    let reference = pdf(&["0 0 0 1 k 20 10 1 50 re f\n"], 80, 80, &[]);
    let folder = temp.path(&"Заказ".repeat(20));
    fs::create_dir_all(&folder).unwrap();
    let source = folder.join(format!("{}.pdf", "Этикетка".repeat(10)));
    fs::write(&source, &reference).unwrap();
    let unlabeled = temp.path("unlabeled.tsv");
    fs::write(&unlabeled, format!("{}\n", source.display())).unwrap();
    let root = temp.path("side");
    side_from(&temp, "blank", &pdf(&[""], 80, 80, &[]), &reference, &root);
    let output = gsref(&[
        "run",
        "--list",
        str(&unlabeled),
        "--dpi",
        "72",
        "--side",
        &format!("dir:{}", root.display()),
        "--cache",
        str(&temp.path("cache")),
        "--inputs",
        str(&temp.path("inputs")),
        "--out",
        str(&temp.path("out")),
    ])
    .output()
    .unwrap();
    assert_eq!(code(&output), 1, "{}", text(&output));
    let short: String = hex(&sha256(&reference)).chars().take(12).collect();
    let crops: Vec<String> = fs::read_dir(temp.path("out/crops"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(crops, [format!("{short}-p1-r72-3-0.png")]);
}

/// П5а: `--side preview` без бинарника движка — код 2 и подсказка сборки.
/// `gsref run` считает эталон только на macOS: на других системах отказ `platform` раньше.
#[cfg(target_os = "macos")]
#[test]
fn preview_side_needs_engine_binary() {
    let temp = Temp::new("engine");
    let list = temp.path("x.tsv");
    fs::write(&list, "").unwrap();
    let missing = temp.path("no-engine");
    let output = gsref(&[
        "run",
        "--list",
        str(&list),
        "--side",
        "preview",
        "--engine",
        str(&missing),
    ])
    .output()
    .unwrap();
    assert_eq!(code(&output), 2, "{}", text(&output));
    assert!(
        text(&output).contains("cargo build --release -p pdfe-engine-cli"),
        "{}",
        text(&output)
    );
}

/// П5а, Р8: аргументы стороны `preview` по рецепту — бокс, аннотации, сглаживание.
#[test]
fn preview_side_arguments() {
    use gsref::recipe::{Annots, PageBox};
    use gsref::side::Preview;
    for page_box in [PageBox::Media, PageBox::Crop, PageBox::Trim] {
        for annots in [Annots::Print, Annots::None] {
            for aa in [1u8, 4] {
                let mut recipe = Recipe::new(Device::Png16m, 150);
                recipe.page_box = page_box;
                recipe.annots = annots;
                recipe.aa = aa;
                let args: Vec<String> = Preview::args(3, &recipe, Path::new("/in/a.pdf"))
                    .into_iter()
                    .map(|a| a.into_string().unwrap())
                    .collect();
                let mut expected: Vec<String> = [
                    "-q",
                    "-sDEVICE=png16m",
                    "-difPDFProof",
                    "-dFirstPage=3",
                    "-dLastPage=3",
                    "-r150",
                ]
                .map(String::from)
                .to_vec();
                match page_box {
                    PageBox::Crop => expected.push("-dUseCropBox".into()),
                    PageBox::Trim => expected.push("-dUseTrimBox".into()),
                    _ => {}
                }
                if annots == Annots::None {
                    expected.push("-dShowAnnots=false".into());
                }
                expected.push(format!("-dTextAlphaBits={aa}"));
                expected.push(format!("-dGraphicsAlphaBits={aa}"));
                expected.extend(["-o", "p.png", "/in/a.pdf"].map(String::from));
                assert_eq!(args, expected, "{page_box:?} {annots:?} {aa}");
            }
        }
    }
}

/// П5а, Р8: команда стороны — без `GS_OPTIONS`, `GS_DEVICE`; относительные вход и движок —
/// абсолютные; рабочая папка — папка вызова; отказ — по последней строке stderr.
#[test]
fn preview_side_command_and_refusal() {
    use gsref::side::{Preview, RefusalKind};
    let temp = Temp::new("command");
    let dir = temp.path("call");
    fs::create_dir_all(&dir).unwrap();
    let recipe = Recipe::new(Device::Png16m, 72);
    let command = Preview::command(
        Path::new("target/release/if-pdf-engine"),
        Path::new("corpus/a.pdf"),
        1,
        &recipe,
        &dir,
    )
    .unwrap();
    let envs: Vec<_> = command.get_envs().collect();
    for name in ["GS_OPTIONS", "GS_DEVICE"] {
        assert!(
            envs.iter().any(|(k, v)| *k == name && v.is_none()),
            "{name}: {envs:?}"
        );
    }
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(
        Path::new(command.get_program()),
        cwd.join("target/release/if-pdf-engine")
    );
    let last = command.get_args().last().unwrap();
    assert_eq!(Path::new(last), cwd.join("corpus/a.pdf"));
    assert_eq!(command.get_current_dir(), Some(dir.as_path()));
    // «Не умеем» — без префикса `<вход>: page N: ` вызова (ревью диффа П5а, п. 2).
    let a = Path::new("/c/a.pdf");
    let not_ready = Preview::refusal(
        "Processing pages 1 through 1.\nError: render.not_ready: /c/a.pdf: page 1: R11+ (1)\n",
        "exit status: 1",
        a,
        1,
    );
    assert_eq!(not_ready.kind, RefusalKind::NotReady);
    assert_eq!(not_ready.reason, "R11+ (1)");
    let limit = Preview::refusal(
        "Error: render.limit: /c/a.pdf: page 1: pixels: need 2, limit 1\n",
        "exit status: 1",
        a,
        1,
    );
    assert_eq!(
        (limit.kind, limit.reason.as_str()),
        (RefusalKind::Failed, "render.limit")
    );
    assert_eq!(Preview::refusal("", "signal: 9", a, 1).reason, "side.exit");
}
