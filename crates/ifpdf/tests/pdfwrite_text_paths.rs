//! `pdfwrite -dNoOutputFonts` (бриф S1-55, П5): текст в кривые в режиме gs, последнее
//! значение ключа, ключ после входа, отказ перевода, предупреждения `Report`, `%d`.
//! Входы — синтетика `ifpdf-text-paths` (`cases.pdf`, страница случая — по `cases.txt`;
//! `unembedded.pdf`). Нетронутые объекты проверяет `ifpdf-text-paths` (`synthetic`).

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use common::{dir, open};
use ifpdf::{GsEnv, run};
use ifpdf_cos::Entry as XrefEntry;
use ifpdf_model::{Body, Document, ObjId, Object, Put, SaveOptions};
use ifpdf_text_paths::{Invisible, TextPaths, Unembedded};

/// Итог запуска в процессе.
struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite …` в процессе; `{d}` в аргументах — папка теста.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("путь UTF-8");
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(args.iter().map(|a| OsString::from(a.replace("{d}", dir))));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-text-paths/tests/fixtures")
        .join(name)
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Первая и последняя страницы случая `name` по порядку строк `cases.txt` (страницы —
/// подряд, как пишет скрипт фикстуры).
fn pages(name: &str) -> (usize, usize) {
    let text = std::fs::read_to_string(fixture("cases.txt")).expect("cases.txt");
    let mut first = 1;
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let mut parts = line.splitn(3, '|');
        let case = parts.next().expect("имя");
        let count: usize = parts.next().expect("страниц").parse().expect("число");
        if case == name {
            return (first, first + count - 1);
        }
        first += count;
    }
    panic!("нет случая {name}");
}

/// Ключи выбора страниц случая.
fn select(name: &str) -> [String; 2] {
    let (first, last) = pages(name);
    [format!("-dFirstPage={first}"), format!("-dLastPage={last}")]
}

/// `cases.pdf` без `/AcroForm` каталога — в `{d}/cases.pdf`. `/AcroForm` держит виджет
/// случая `annot-shared` (вид `/D` с текстом — неисполненный держатель, Р7): с ним шрифт
/// виджета остаётся достижимым в выходе любой страницы (как `only` тестов
/// `ifpdf-text-paths`).
fn cases(d: &Path) {
    let bytes = std::fs::read(fixture("cases.pdf")).expect("cases.pdf");
    let mut doc = open(&bytes);
    let root = doc
        .store()
        .trailer()
        .get(b"Root")
        .and_then(Object::as_ref_id)
        .expect("/Root");
    doc.batch(|batch| {
        batch.edit(root, |put| {
            if let Put::Object(Object::Dict(catalog)) = put {
                catalog.remove(b"AcroForm");
            }
            Ok(())
        })
    })
    .expect("правка каталога");
    let saved = doc.save(&SaveOptions::default()).expect("запись");
    std::fs::write(d.join("cases.pdf"), saved.bytes.as_ref()).expect("вход");
}

/// Словари шрифтов в значении (вглубь): `/Type /Font`, `/FontDescriptor`, `/FontFile*`.
fn walk(o: &Object, fonts: &mut usize) {
    match o {
        Object::Array(a) => a.iter().for_each(|v| walk(v, fonts)),
        Object::Dict(d) => {
            let font = matches!(
                d.get(b"Type").and_then(Object::as_name),
                Some(b"Font" | b"FontDescriptor")
            ) || d.iter().any(|(k, _)| k.as_bytes().starts_with(b"FontFile"));
            if font {
                *fonts += 1;
            }
            d.iter().for_each(|(_, v)| walk(v, fonts));
        }
        _ => {}
    }
}

/// Шрифты выхода по объектам `ifpdf_model`: словари `/Type /Font`, `/FontDescriptor`,
/// словари со ссылкой `/FontFile*` и потоки программ шрифтов (прямые словари — тоже).
fn fonts(bytes: &[u8]) -> usize {
    let doc = open(bytes);
    let file = doc.store().file().expect("файл");
    let mut count = 0;
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            XrefEntry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            XrefEntry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let Some(parsed) = doc.get(id).expect("объект") else {
            continue;
        };
        match &parsed.body {
            Body::Object(o) => walk(o, &mut count),
            Body::Stream(s) => {
                let program = s.dict.contains_key(b"Length1")
                    || matches!(
                        s.dict.get(b"Subtype").and_then(Object::as_name),
                        Some(b"Type1C" | b"CIDFontType0C" | b"OpenType")
                    );
                if program {
                    count += 1;
                }
                s.dict.iter().for_each(|(_, v)| walk(v, &mut count));
            }
        }
    }
    count
}

/// Выход `pdfwrite` страниц случая `case` с ключами `keys`: код 0, байты файла.
fn out(d: &Path, case: &str, keys: &[&str]) -> Vec<u8> {
    let [first, last] = select(case);
    let mut args: Vec<&str> = keys.to_vec();
    args.extend([
        first.as_str(),
        last.as_str(),
        "-o",
        "{d}/o.pdf",
        "{d}/cases.pdf",
    ]);
    let _ = std::fs::remove_file(d.join("o.pdf"));
    let r = pdfwrite(d, &args);
    assert_eq!(r.code, 0, "{case} {keys:?}: {}", r.err);
    read(d, "o.pdf")
}

/// Пластины `ifpdf-render` страницы 1 документа, 72 dpi.
fn plates_72(doc: &Document) -> ifpdf_render::Plates {
    let mut options = ifpdf_render::Options::default();
    options.dpi = 72;
    let page = doc.page(1).expect("страница").expect("читается");
    ifpdf_render::render(doc, &page, &options)
        .expect("рендер")
        .plates
}

/// `fill`: код 0, шрифтов нет; пластины выхода равны пластинам `ifpdf_text_paths::run` в
/// режиме gs на выходе без ключа той же страницы (два пути к одному ответу).
#[test]
fn fill() {
    let d = dir("s155-fill");
    cases(&d);
    let plain = out(&d, "fill", &[]);
    assert!(fonts(&plain) > 0, "без ключа шрифт остаётся");
    let outlined = out(&d, "fill", &["-dNoOutputFonts"]);
    assert_eq!(fonts(&outlined), 0, "шрифты в выходе");
    let mut doc = open(&plain);
    let plan = TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    };
    ifpdf_text_paths::run(&mut doc, &plan, &ifpdf_text_paths::Limits::default())
        .expect("перевод библиотекой");
    assert!(
        plates_72(&open(&outlined)) == plates_72(&doc),
        "пластины выхода CLI и run библиотеки расходятся"
    );
}

/// `invisible`: режим 3 удаляется (`Invisible::Drop`), код 0.
#[test]
fn invisible() {
    let d = dir("s155-invisible");
    cases(&d);
    let outlined = out(&d, "invisible", &["-dNoOutputFonts"]);
    assert_eq!(fonts(&outlined), 0, "шрифты в выходе");
}

/// `t3-hidden` (Т16): отказ перевода — код 1, один код в строке, файла нет.
#[test]
fn refused_t3_hidden() {
    let d = dir("s155-t3-hidden");
    cases(&d);
    let [first, last] = select("t3-hidden");
    let r = pdfwrite(
        &d,
        &[
            "-dNoOutputFonts",
            &first,
            &last,
            "-o",
            "{d}/o.pdf",
            "{d}/cases.pdf",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    // Раньше ошибки — только строки `Warning:` выбора страниц (`edit.page_widgets`).
    let line = r
        .err
        .lines()
        .find(|l| !l.starts_with("Warning: "))
        .expect("строка ошибки");
    assert!(
        line.starts_with("Error: transform.text_not_ready: "),
        "{}",
        r.err
    );
    assert_eq!(line.matches("transform.").count(), 1, "{line}");
    assert!(line.contains("/cases.pdf: "), "метка входа: {line}");
    assert!(!d.join("o.pdf").exists(), "файл записан");
}

/// Повтор ключа на `fill`: действует последнее значение (`measurements.md`, «Посадка 5»).
#[test]
fn last_value() {
    let d = dir("s155-last");
    cases(&d);
    let plain = out(&d, "fill", &[]);
    let outlined = out(&d, "fill", &["-dNoOutputFonts"]);
    assert_ne!(plain, outlined);
    for keys in [
        &["-dNoOutputFonts=false"][..],
        &["-dNoOutputFonts", "-dNoOutputFonts=false"],
        &["-dNoOutputFonts=true", "-dNoOutputFonts=false"],
    ] {
        assert!(out(&d, "fill", keys) == plain, "{keys:?}: не как без ключа");
    }
    for keys in [
        &["-dNoOutputFonts", "-dNoOutputFonts"][..],
        &["-dNoOutputFonts=false", "-dNoOutputFonts"],
        &["-dNoOutputFonts=false", "-dNoOutputFonts=true"],
    ] {
        assert!(
            out(&d, "fill", keys) == outlined,
            "{keys:?}: не как с ключом"
        );
    }
}

/// `-dNoOutputFonts` после первого входа не применяется (бриф П6б, п. 1 (а)): код 0,
/// `switch.ignored`, выход побайтно как без ключа.
#[test]
fn after_input() {
    let d = dir("s155-after");
    cases(&d);
    let [first, last] = select("fill");
    let base = [first.as_str(), &last, "-o", "{d}/o.pdf", "{d}/cases.pdf"];
    let r = pdfwrite(&d, &base);
    assert_eq!(r.code, 0, "{}", r.err);
    let want = read(&d, "o.pdf");
    std::fs::remove_file(d.join("o.pdf")).unwrap();
    let mut late = base.to_vec();
    late.push("-dNoOutputFonts");
    let r = pdfwrite(&d, &late);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err
            .starts_with("Warning: switch.ignored: -dNoOutputFonts\n"),
        "{}",
        r.err
    );
    assert_eq!(r.err.matches("switch.ignored").count(), 1, "{}", r.err);
    assert!(read(&d, "o.pdf") == want, "выход не как без ключа");
}

/// `unembedded.pdf`: код 0, предупреждение подстановки; два вызова `run` — одни байты.
#[test]
fn unembedded() {
    let d = dir("s155-unembedded");
    std::fs::copy(fixture("unembedded.pdf"), d.join("u.pdf")).expect("вход");
    let mut runs = Vec::new();
    for name in ["a.pdf", "b.pdf"] {
        let target = format!("{{d}}/{name}");
        let r = pdfwrite(&d, &["-dNoOutputFonts", "-o", &target, "{d}/u.pdf"]);
        assert_eq!(r.code, 0, "{}", r.err);
        assert!(
            r.err
                .lines()
                .any(|l| l.starts_with("Warning: transform.text_substituted: ")
                    && l.contains("/u.pdf: ")),
            "{}",
            r.err
        );
        runs.push(read(&d, name));
    }
    assert!(runs[0] == runs[1], "два вызова — разные байты");
    assert_eq!(fonts(&runs[0]), 0, "шрифты в выходе");
}

/// `shared-res` (две страницы, общий `/Resources`) с `%d`: `run` на документе каждого
/// файла — в обоих шрифтов нет.
#[test]
fn per_page() {
    let d = dir("s155-per-page");
    cases(&d);
    let [first, last] = select("shared-res");
    let r = pdfwrite(
        &d,
        &[
            "-dNoOutputFonts",
            &first,
            &last,
            "-o",
            "{d}/p%d.pdf",
            "{d}/cases.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    for name in ["p1.pdf", "p2.pdf"] {
        assert_eq!(fonts(&read(&d, name)), 0, "{name}: шрифты в выходе");
    }
    assert!(!d.join("p3.pdf").exists());
}
