//! `pdfwrite`, встраивание шрифтов (бриф S1-58 П3, «Проверки» К1–К8): ключи
//! `-dEmbedAllFonts`, `-dEmbedSubstituteFonts`, `-dSubsetFonts`, выбор страниц, строки
//! отчёта Р6, версия выхода, ошибка встраивания. Синтетику пишет тест; связь CLI с
//! библиотекой держит К1 (байты CLI = путь `pdfe_font::embed::run`).

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{bin, call, dir, page_pdf, raw_pdf, raws, stream};
use pdfe_engine_cli::gs::exec::repair_set;
use pdfe_engine_cli::{GsEnv, run};
use pdfe_font::embed::{self, Embed, Unavailable};
use pdfe_model::{Bytes, Document, Layout, Limits, SaveOptions, Version};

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

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("синтетика");
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn has(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// Строк stderr, начинающихся с `prefix`.
fn count(err: &str, prefix: &str) -> usize {
    err.lines().filter(|l| l.starts_with(prefix)).count()
}

/// Метка входа в строках CLI — путь, как в командной строке.
fn label(d: &Path, name: &str) -> String {
    format!("{}/{name}", d.to_str().expect("путь UTF-8"))
}

/// `/FirstChar 32 /LastChar 126 /Widths [w …]`.
fn widths(w: u32) -> String {
    let list: Vec<String> = (32..=126).map(|_| w.to_string()).collect();
    format!("/FirstChar 32 /LastChar 126 /Widths [{}]", list.join(" "))
}

fn desc(name: &str, flags: u32) -> String {
    format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [-200 -300 1200 1000] \
         /ItalicAngle 0 /Ascent 900 /Descent -250 /CapHeight 700 /StemV 80 >>"
    )
}

/// Наименьший CID `Adobe-Japan1`, в списке юникодов которого есть `u`.
fn cid_of(u: u32) -> u32 {
    let lists = pdfe_font::cidtable::lists(b"Japan1").expect("Japan1");
    (0..0x1_0000u32)
        .find(|&c| lists.get(c).is_some_and(|x| x.contains(&u)))
        .expect("CID")
}

/// `mix.pdf` (бриф П3, «Проверки»): стр. 1 — `/TrueType /Arial` без программы (WinAnsi,
/// `/Widths`), `/Type1 /Helvetica` без программы, Type0 `Identity-H` с невстроенным
/// потомком `Adobe-Japan1`; стр. 2 — `/TrueType /Georgia` без программы, только на ней.
fn mix() -> Vec<u8> {
    let codes: String = [cid_of(0x4E00), cid_of(0x65E5), cid_of(0x672C)]
        .iter()
        .map(|c| format!("{c:04X}"))
        .collect();
    let one = format!(
        "BT /F1 24 Tf 10 150 Td (Hamburgefonts) Tj ET \
         BT /F2 24 Tf 10 100 Td (Hamburgefonts) Tj ET \
         BT /F3 24 Tf 10 50 Td <{codes}> Tj ET"
    );
    let two = "BT /F4 24 Tf 10 100 Td (Hamburgefonts) Tj ET";
    let page = |fonts: &str, contents: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents {contents} 0 R \
             /Resources << /Font << {fonts} >> >> >>"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page("/F1 7 0 R /F2 8 0 R /F3 9 0 R", 5),
        page("/F4 12 0 R", 6),
        stream("", &one),
        stream("", two),
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding {} \
             /FontDescriptor 13 0 R >>",
            widths(600)
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding /Identity-H \
         /DescendantFonts [10 0 R] >>"
            .to_owned(),
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /TestMincho /CIDSystemInfo << \
         /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 11 0 R /DW 1000 >>"
            .to_owned(),
        "<< /Type /FontDescriptor /FontName /TestMincho /Flags 4 /FontBBox [0 -120 1000 880] \
         /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>"
            .to_owned(),
        // Ширины шире подстановки: подгонки (Т12) нет, шрифт встраивается.
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Georgia /Encoding /WinAnsiEncoding {} \
             /FontDescriptor 14 0 R >>",
            widths(1000)
        ),
        desc("Arial", 32),
        desc("Georgia", 34),
    ])
}

/// Одна страница со шрифтом `/F1` = объект 5.
fn one_font(font: &str, show: &str) -> Vec<u8> {
    page_pdf(
        &format!("BT /F1 12 Tf 2 2 Td {show} Tj ET"),
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[font.to_owned()],
    )
}

fn helv() -> Vec<u8> {
    one_font(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        "(Hi)",
    )
}

/// Путь библиотеки (К1): открытие, как у CLI без ключей починки, `embed::run` в режиме gs
/// (Р2), версия не ниже 1.2 (Р5), запись с параметрами копии без ключей.
fn library(input: &[u8]) -> Vec<u8> {
    let mut doc = Document::open_with(
        Bytes::from(input.to_vec()),
        &Limits::default(),
        repair_set(false, false),
    )
    .expect("открытие");
    let order = Embed::new(
        embed::STANDARD_14.iter().map(|n| n.to_vec()).collect(),
        Unavailable::Keep,
    );
    embed::run(&mut doc, &order, &embed::Limits::default()).expect("встраивание");
    doc.require_version(Version { major: 1, minor: 2 });
    let options = SaveOptions {
        layout: Layout::Auto,
        strip_unreachable: false,
        ..SaveOptions::default()
    };
    doc.save(&options).expect("запись").bytes.to_vec()
}

/// Шрифты выхода по `pdfe-info`: номер словаря шрифта и встроен ли. По номеру, а не по
/// имени: встроенный получает `/BaseFont` подстановки (Т5).
fn fonts(bytes: &[u8]) -> Vec<(u32, bool)> {
    let doc = common::open(bytes);
    let info = pdfe_info::info(&doc, &pdfe_info::Limits::default()).expect("info");
    info.data
        .fonts
        .iter()
        .filter_map(|f| {
            let num = f.object.as_deref()?.split(' ').next()?.parse().ok()?;
            Some((num, f.embedded))
        })
        .collect()
}

/// Встроен ли шрифт с номером `num` (`None` — шрифта в выходе нет).
fn embedded(bytes: &[u8], num: u32) -> Option<bool> {
    fonts(bytes)
        .into_iter()
        .find(|(n, _)| *n == num)
        .map(|(_, e)| e)
}

// Номера шрифтов `mix.pdf`.
const ARIAL: u32 = 7;
const HELVETICA: u32 = 8;
const TYPE0: u32 = 9;
const GEORGIA: u32 = 12;

/// Выход без ключей встраивания (копия, С-3).
fn plain(d: &Path, input: &str) -> Vec<u8> {
    let r = pdfwrite(d, &["-o", "{d}/plain.pdf", input]);
    assert_eq!(r.code, 0, "{}", r.err);
    read(d, "plain.pdf")
}

/// К1. `-dEmbedAllFonts=true` на `mix.pdf`: Arial, Georgia и Type0 встроены, Helvetica — нет;
/// байты — путь библиотеки; два процесса — одни байты. Откат «`never` пуст» — Helvetica
/// встроена.
#[test]
fn k1_embed_all_fonts() {
    let d = dir("pe-k1");
    let input = mix();
    write(&d, "mix.pdf", &input);
    let r = pdfwrite(
        &d,
        &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/mix.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = read(&d, "o.pdf");
    for num in [ARIAL, GEORGIA, TYPE0] {
        assert_eq!(embedded(&out, num), Some(true), "{num}: {:?}", fonts(&out));
    }
    assert_eq!(embedded(&out, HELVETICA), Some(false), "{:?}", fonts(&out));
    assert!(out == library(&input), "байты CLI ≠ путь библиотеки");
    // Два процесса — одни байты (принцип 5).
    let mut runs = Vec::new();
    for name in ["a.pdf", "b.pdf"] {
        let path = label(&d, name);
        let o = call(
            &bin(),
            &[
                "-q",
                "-sDEVICE=pdfwrite",
                "-dEmbedAllFonts=true",
                "-o",
                &path,
                &label(&d, "mix.pdf"),
            ],
            &d,
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        runs.push(read(&d, name));
    }
    assert!(
        runs[0] == runs[1] && runs[0] == out,
        "два процесса — разные байты"
    );
}

/// К2. `-dEmbedSubstituteFonts=true` и `-dEmbedAllFonts=false` — байты К1; строка
/// `pdfwrite.embed_all_fonts` — ровно одна у `=false`, у прочих нет; с `%d` — два файла,
/// строка одна (откат «одинаковые строки не сводятся»).
#[test]
fn k2_substitute_and_all_false() {
    let d = dir("pe-k2");
    let input = mix();
    write(&d, "mix.pdf", &input);
    let k1 = library(&input);
    const LINE: &str = "Warning: pdfwrite.embed_all_fonts: ";
    for (switch, lines) in [
        ("-dEmbedSubstituteFonts=true", 0),
        ("-dEmbedAllFonts=false", 1),
        ("-dEmbedAllFonts=true", 0),
    ] {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", "{d}/mix.pdf"]);
        assert_eq!(r.code, 0, "{switch}: {}", r.err);
        assert!(read(&d, "o.pdf") == k1, "{switch}: байты ≠ К1");
        assert_eq!(count(&r.err, LINE), lines, "{switch}: {}", r.err);
    }
    let r = pdfwrite(
        &d,
        &["-dEmbedAllFonts=false", "-o", "{d}/p%d.pdf", "{d}/mix.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(count(&r.err, LINE), 1, "{}", r.err);
    assert!(!d.join("p3.pdf").exists());
    let (p1, p2) = (read(&d, "p1.pdf"), read(&d, "p2.pdf"));
    assert_eq!(embedded(&p1, ARIAL), Some(true), "{:?}", fonts(&p1));
    assert_eq!(embedded(&p1, TYPE0), Some(true), "{:?}", fonts(&p1));
    assert_eq!(embedded(&p1, HELVETICA), Some(false), "{:?}", fonts(&p1));
    assert_eq!(embedded(&p1, GEORGIA), None, "{:?}", fonts(&p1));
    assert_eq!(fonts(&p2), vec![(GEORGIA, true)]);
}

/// К3. Отмена и порядок (§5): последний `-dEmbedSubstituteFonts=false` отменяет встраивание
/// в любом порядке с `-dEmbedAllFonts=true`; у `-dEmbedSubstituteFonts` действует последнее
/// значение.
#[test]
fn k3_cancel_and_order() {
    let d = dir("pe-k3");
    let input = mix();
    write(&d, "mix.pdf", &input);
    let copy = plain(&d, "{d}/mix.pdf");
    let k1 = library(&input);
    for (args, want) in [
        (
            ["-dEmbedAllFonts=true", "-dEmbedSubstituteFonts=false"],
            &copy,
        ),
        (
            ["-dEmbedSubstituteFonts=false", "-dEmbedAllFonts=true"],
            &copy,
        ),
        (
            [
                "-dEmbedSubstituteFonts=true",
                "-dEmbedSubstituteFonts=false",
            ],
            &copy,
        ),
        (
            [
                "-dEmbedSubstituteFonts=false",
                "-dEmbedSubstituteFonts=true",
            ],
            &k1,
        ),
    ] {
        let r = pdfwrite(&d, &[args[0], args[1], "-o", "{d}/o.pdf", "{d}/mix.pdf"]);
        assert_eq!(r.code, 0, "{args:?}: {}", r.err);
        assert!(read(&d, "o.pdf") == *want, "{args:?}");
    }
    // После первого входа gs `-dEmbedSubstituteFonts` не применяет и встраивает (замер —
    // `measurements.md`, «П3, ревью диффа»): отмена там не действует — код 0,
    // `switch.ignored`, выход как без неё (бриф П6б, п. 1 (а)).
    let base = ["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/mix.pdf"];
    let r = pdfwrite(&d, &base);
    assert_eq!(r.code, 0, "{}", r.err);
    let want = read(&d, "o.pdf");
    std::fs::remove_file(d.join("o.pdf")).unwrap();
    let mut late = base.to_vec();
    late.push("-dEmbedSubstituteFonts=false");
    let r = pdfwrite(&d, &late);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err
            .contains("Warning: switch.ignored: -dEmbedSubstituteFonts=false"),
        "{}",
        r.err
    );
    assert!(read(&d, "o.pdf") == want, "выход не как без ключа");
}

/// К4. Выбор страниц: шрифт только с невыбранной страницы не встраивается и не пишется
/// (Т8); программ шрифтов — 2.
#[test]
fn k4_selected_pages() {
    let d = dir("pe-k4");
    write(&d, "mix.pdf", &mix());
    let r = pdfwrite(
        &d,
        &[
            "-dLastPage=1",
            "-dEmbedAllFonts=true",
            "-o",
            "{d}/o.pdf",
            "{d}/mix.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = read(&d, "o.pdf");
    assert!(!has(&out, "Georgia"), "Georgia в выходе");
    assert_eq!(embedded(&out, ARIAL), Some(true), "{:?}", fonts(&out));
    assert_eq!(embedded(&out, TYPE0), Some(true), "{:?}", fonts(&out));
    // Поток программы — с `/Length1` (`Prepared::apply`); во входе таких нет.
    let programs = raws(&out)
        .values()
        .filter(|raw| has(raw, "/Length1"))
        .count();
    assert_eq!(programs, 2);
}

/// К5. `-dSubsetFonts=false` при встраивании — «не применяется» (Р4): строка
/// `switch.ignored` раз, байты К1; с `-difPDFStrict` — ошибка, файла нет; без встраивания
/// или без целей — действия нет.
#[test]
fn k5_subset_fonts_false() {
    let d = dir("pe-k5");
    let input = mix();
    write(&d, "mix.pdf", &input);
    write(&d, "helv.pdf", &helv());
    const LINE: &str = "Warning: switch.ignored: -dSubsetFonts=false";
    let r = pdfwrite(
        &d,
        &[
            "-dEmbedAllFonts=true",
            "-dSubsetFonts=false",
            "-o",
            "{d}/o.pdf",
            "{d}/mix.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(read(&d, "o.pdf") == library(&input), "байты ≠ К1");
    assert_eq!(r.err.lines().filter(|l| *l == LINE).count(), 1, "{}", r.err);
    assert_eq!(count(&r.err, "Warning: switch.ignored"), 1, "{}", r.err);
    // `-difPDFStrict` — ошибка до записи.
    let _ = std::fs::remove_file(d.join("o.pdf"));
    let r = pdfwrite(
        &d,
        &[
            "-difPDFStrict",
            "-dEmbedAllFonts=true",
            "-dSubsetFonts=false",
            "-o",
            "{d}/o.pdf",
            "{d}/mix.pdf",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err
            .starts_with("Error: switch.ignored: -dSubsetFonts=false: not applied"),
        "{}",
        r.err
    );
    assert!(!d.join("o.pdf").exists(), "файл записан");
    // Без целей (только Helvetica) и без встраивания — копия, строки нет.
    for (args, file) in [
        (
            vec!["-dEmbedAllFonts=true", "-dSubsetFonts=false"],
            "helv.pdf",
        ),
        (vec!["-dSubsetFonts=false"], "mix.pdf"),
    ] {
        let input = format!("{{d}}/{file}");
        let copy = plain(&d, &input);
        let mut all = args.clone();
        all.extend(["-o", "{d}/o.pdf", &input]);
        let r = pdfwrite(&d, &all);
        assert_eq!(r.code, 0, "{args:?} {file}: {}", r.err);
        assert!(read(&d, "o.pdf") == copy, "{args:?} {file}: не копия");
        assert_eq!(count(&r.err, "Warning:"), 0, "{args:?} {file}: {}", r.err);
    }
}

/// К6. Строки Р6 с `-dEmbedAllFonts=true`, каждый случай — на своём файле; код 0.
#[test]
fn k6_report_lines() {
    let d = dir("pe-k6");
    // Символьный TrueType без `/Encoding` (`wingdings_symbolic_truetype` П1); дескриптор —
    // объект 6 (`page_pdf` пишет объекты с номера 5).
    let wingdings = page_pdf(
        "BT /F1 12 Tf 2 2 Td (abg l\\341\\250) Tj ET",
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[
            "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings /FontDescriptor 6 0 R >>"
                .to_owned(),
            desc("Wingdings", 4),
        ],
    );
    let direct = page_pdf(
        "BT /F9 12 Tf 2 2 Td (Ham) Tj ET",
        "/Font << /F9 << /Type /Font /Subtype /Type1 /BaseFont /Arial >> >>",
        "",
        "",
        &[],
    );
    let acro = page_pdf(
        "BT /F1 12 Tf 2 2 Td (Ham) Tj ET",
        "/Font << /F1 5 0 R >>",
        "",
        "/AcroForm << /Fields [] /DR << /Font << /Arial 5 0 R >> >> >>",
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Arial >>".to_owned()],
    );
    let notdef = page_pdf(
        "BT /F1 12 Tf 2 2 Td (ab\\177c) Tj ET",
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings /FirstChar 0 \
                 /LastChar 255 /Widths [{}] /FontDescriptor 6 0 R >>",
                vec!["1000"; 256].join(" ")
            ),
            desc("Wingdings", 4),
        ],
    );
    let cases: [(&str, Vec<u8>, Option<String>); 5] = [
        (
            "wingdings.pdf",
            wingdings,
            Some(
                "Warning: transform.embed_symbolic: {l}: font Wingdings: symbolic font embedded \
                 with a Latin substitute"
                    .to_owned(),
            ),
        ),
        (
            "direct.pdf",
            direct,
            Some(
                "Warning: transform.embed_unavailable: {l}: font Arial: not embedded (direct)"
                    .to_owned(),
            ),
        ),
        (
            "acro.pdf",
            acro,
            Some(
                "Warning: transform.embed_acroform: {l}: font Arial: also used by /AcroForm /DR"
                    .to_owned(),
            ),
        ),
        (
            "notdef.pdf",
            notdef,
            Some(
                "Warning: transform.embed_notdef: {l}: font Wingdings: codes drawn as .notdef: \
                 <7F>"
                    .to_owned(),
            ),
        ),
        ("helv.pdf", helv(), None),
    ];
    for (name, bytes, line) in cases {
        write(&d, name, &bytes);
        let input = format!("{{d}}/{name}");
        let r = pdfwrite(&d, &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", &input]);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        match line {
            Some(line) => {
                let line = line.replace("{l}", &label(&d, name));
                assert!(r.err.lines().any(|l| l == line), "{name}: {}", r.err);
            }
            None => assert!(!r.err.contains("transform.embed"), "{name}: {}", r.err),
        }
    }
}

/// К7. Версия: встроено хоть что-то — не ниже 1.2 (Р5).
#[test]
fn k7_version() {
    let d = dir("pe-k7");
    let arial = one_font(
        &format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding {} >>",
            widths(600)
        ),
        "(Hi)",
    );
    for (have, want) in [("1.0", "%PDF-1.2"), ("1.7", "%PDF-1.7")] {
        let mut input = arial.clone();
        input[5..8].copy_from_slice(have.as_bytes());
        write(&d, "in.pdf", &input);
        let r = pdfwrite(
            &d,
            &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/in.pdf"],
        );
        assert_eq!(r.code, 0, "{have}: {}", r.err);
        let out = read(&d, "o.pdf");
        assert!(out.starts_with(want.as_bytes()), "{have}: {:?}", &out[..8]);
        assert_eq!(embedded(&out, 5), Some(true), "{have}: {:?}", fonts(&out));
    }
}

/// К8. Ошибка встраивания: словарь шрифта записан потоком — код 1, `Error:` с кодом один
/// раз, файла нет; без ключа — копия, код 0.
#[test]
fn k8_error() {
    let d = dir("pe-k8");
    write(
        &d,
        "bad.pdf",
        &one_font(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Length 0 >>\nstream\n\nendstream",
            "(Hi)",
        ),
    );
    let r = pdfwrite(
        &d,
        &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/bad.pdf"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    let head = format!("Error: transform.embed_pdf: {}: ", label(&d, "bad.pdf"));
    assert!(r.err.starts_with(&head), "{}", r.err);
    assert_eq!(r.err.matches("transform.embed_pdf").count(), 1, "{}", r.err);
    assert!(!d.join("o.pdf").exists(), "файл записан");
    let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/bad.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(d.join("o.pdf").exists());
}
