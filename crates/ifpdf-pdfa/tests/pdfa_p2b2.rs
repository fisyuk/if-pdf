//! Правила П2б-2 (свойства XMP: «свойство описано», тип значения; бриф S1-60 П2б-2,
//! проверка 2) на файлах со всеми предопределёнными свойствами редакции текста XMP.
//!
//! Файлы строятся по `docs/tasks/S1-60/data/xmp-*.tsv` своим генератором значений по записи
//! типа — вторым путём, независимым от разбора записи в `ifpdf-pdfa` (`value_type`). На часть:
//! файл, где все свойства редакции записаны верно, и по файлу на свойство с одним неверным
//! значением (простое ↔ массив или структура; `Boolean` `Yes`, `Integer` `1.5`, `Real` `1e3`,
//! `Date` `2004-13-01`; Lang Alt — `rdf:Bag`; структура — простое значение). Файлы без
//! `/Info`.
//!
//! Отношение с veraPDF 1.30.4 (`PDFE_VERAPDF`): у верного файла нет -1 и -2 (ч.1 — 6.7.9-2,
//! -3), у неверного — -2 и нет -1; расхождения — только по Т-строкам (`verapdf_exception`).
mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::verapdf::verapdf_utc;
use common::{minimal, packet};
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Level, Options, Part};
use ifpdf_model::Bytes;
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, check_bytes};

/// Строки TSV `name` (без заголовка), столбцы по имени заголовка.
fn tsv(name: &str) -> Vec<BTreeMap<String, String>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/tasks/S1-60/data")
        .join(name);
    let text = std::fs::read_to_string(&path).expect("TSV перечня");
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().expect("заголовок").split('\t').collect();
    lines
        .map(|line| {
            head.iter()
                .zip(line.split('\t').chain(std::iter::repeat("")))
                .map(|(key, value)| ((*key).to_owned(), value.to_owned()))
                .collect()
        })
        .collect()
}

/// Свойство редакции: пространство, префикс, имя, тип дословно.
#[derive(Clone, Debug)]
struct Prop {
    uri: String,
    prefix: String,
    name: String,
    written: String,
}

/// Структура текста: пространство полей, префикс, поля (имя, тип дословно).
#[derive(Clone, Debug, Default)]
struct Shape {
    uri: String,
    prefix: String,
    fields: Vec<(String, String)>,
}

/// Перечни редакции `year`.
struct Edition {
    props: Vec<Prop>,
    structs: BTreeMap<String, Shape>,
}

/// Пространство полей структур EXIF 2004: текст 2004 его не называет (Т17); пишем как в 2005.
const EXIF: (&str, &str) = ("http://ns.adobe.com/exif/1.0/", "exif");

fn edition(year: u16) -> Edition {
    let props = tsv(&format!("xmp-predefined-{year}.tsv"))
        .into_iter()
        .map(|row| Prop {
            uri: row["namespace_uri"].clone(),
            prefix: row["preferred_prefix"].clone(),
            name: row["property"].clone(),
            written: row["value_type"].clone(),
        })
        .collect();
    let mut structs: BTreeMap<String, Shape> = BTreeMap::new();
    for row in tsv(&format!("xmp-types-{year}.tsv")) {
        if row["kind"] != "structure" {
            continue;
        }
        let shape = structs.entry(row["type"].clone()).or_default();
        if row["field"].is_empty() {
            let (uri, prefix) = if row["namespace_uri"].is_empty() {
                (EXIF.0.to_owned(), EXIF.1.to_owned())
            } else {
                (
                    row["namespace_uri"].clone(),
                    row["preferred_prefix"].clone(),
                )
            };
            shape.uri = uri;
            shape.prefix = prefix;
        } else {
            shape
                .fields
                .push((row["field"].clone(), row["field_type"].clone()));
        }
    }
    Edition { props, structs }
}

/// Вид записи типа для генератора: без учёта регистра, `Choice of` снимается.
enum Gen {
    Simple(&'static str),
    LangAlt,
    Array(&'static str, Box<Gen>),
    Struct(String),
}

fn kind_of(written: &str, ed: &Edition) -> Gen {
    let lower = written.to_ascii_lowercase();
    for prefix in ["open choice of ", "closed choice of ", "choice of "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return kind_of(&written[written.len() - rest.len()..], ed);
        }
    }
    match lower.as_str() {
        "lang alt" => return Gen::LangAlt,
        "seq of points (integer, integer)" => {
            return Gen::Array("rdf:Seq", Box::new(Gen::Simple("0, 0")));
        }
        "boolean" => return Gen::Simple("True"),
        "integer" => return Gen::Simple("1"),
        "real" => return Gen::Simple("1.5"),
        "date" => return Gen::Simple("2004-01-01T12:00:00Z"),
        "rational" => return Gen::Simple("1/1"),
        "mimetype" => return Gen::Simple("application/pdf"),
        "uri" | "url" => return Gen::Simple("http://example.com/"),
        "locale" => return Gen::Simple("en-US"),
        "gpscoordinate" => return Gen::Simple("10,20.50N"),
        _ => {}
    }
    for (word, array) in [
        ("alt ", "rdf:Alt"),
        ("bag ", "rdf:Bag"),
        ("seq ", "rdf:Seq"),
    ] {
        if let Some(rest) = lower.strip_prefix(word) {
            let inner = kind_of(&written[written.len() - rest.len()..], ed);
            return Gen::Array(array, Box::new(inner));
        }
    }
    if let Some(name) = ed
        .structs
        .keys()
        .find(|name| name.eq_ignore_ascii_case(written))
    {
        return Gen::Struct(name.clone());
    }
    Gen::Simple("x")
}

/// Значение типа `kind` содержимым элемента свойства или поля (с атрибутами элемента).
fn value(kind: &Gen, ed: &Edition) -> (String, String) {
    match kind {
        Gen::Simple(text) => (String::new(), (*text).to_owned()),
        Gen::LangAlt => (
            String::new(),
            "<rdf:Alt><rdf:li xml:lang=\"x-default\">x</rdf:li></rdf:Alt>".to_owned(),
        ),
        Gen::Array(array, item) => {
            let (attrs, body) = value(item, ed);
            (
                String::new(),
                format!("<{array}><rdf:li{attrs}>{body}</rdf:li></{array}>"),
            )
        }
        Gen::Struct(name) => {
            let shape = &ed.structs[name];
            let fields: String = shape
                .fields
                .iter()
                .map(|(field, written)| {
                    let (attrs, body) = value(&kind_of(written, ed), ed);
                    let tag = format!("{}:{field}", shape.prefix);
                    format!(
                        "<{tag} xmlns:{}=\"{}\"{attrs}>{body}</{tag}>",
                        shape.prefix, shape.uri
                    )
                })
                .collect();
            (" rdf:parseType=\"Resource\"".to_owned(), fields)
        }
    }
}

/// Неверное значение для типа `kind` (бриф, проверка 2).
fn wrong(kind: &Gen) -> (String, String) {
    match kind {
        Gen::Simple("True") => (String::new(), "Yes".to_owned()),
        Gen::Simple("1") => (String::new(), "1.5".to_owned()),
        Gen::Simple("1.5") => (String::new(), "1e3".to_owned()),
        Gen::Simple("2004-01-01T12:00:00Z") => (String::new(), "2004-13-01".to_owned()),
        Gen::Simple(_) => (
            String::new(),
            "<rdf:Bag><rdf:li>x</rdf:li></rdf:Bag>".to_owned(),
        ),
        Gen::LangAlt => (
            String::new(),
            "<rdf:Bag><rdf:li>x</rdf:li></rdf:Bag>".to_owned(),
        ),
        Gen::Array(..) | Gen::Struct(_) => (String::new(), "x".to_owned()),
    }
}

/// Элемент свойства `prop` со значением (атрибуты, содержимое).
fn element(prop: &Prop, (attrs, body): (String, String)) -> String {
    let tag = format!("{}:{}", prop.prefix, prop.name);
    format!("<{tag}{attrs}>{body}</{tag}>")
}

/// Файл части `part` с пакетом `packet_of`.
fn file(part: u8, ed: &Edition, bad: Option<usize>) -> Vec<u8> {
    minimal(Some(&packet_of(part, ed, bad)))
}

/// Пакет части `part`: заявка и свойства `props`, у свойства `bad` — неверное значение.
fn packet_of(part: u8, ed: &Edition, bad: Option<usize>) -> Vec<u8> {
    let mut by_uri: BTreeMap<(&str, &str), String> = BTreeMap::new();
    for (index, prop) in ed.props.iter().enumerate() {
        let kind = kind_of(&prop.written, ed);
        let shown = if bad == Some(index) {
            wrong(&kind)
        } else {
            value(&kind, ed)
        };
        by_uri
            .entry((&prop.uri, &prop.prefix))
            .or_default()
            .push_str(&element(prop, shown));
    }
    // Заявка без `dc:format`: свойство `dc` пишет перечень, повтор свойства veraPDF отвергает.
    let mut description = format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
         <pdfaid:part>{part}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>\
         </rdf:Description>"
    );
    for ((uri, prefix), body) in by_uri {
        description.push_str(&format!(
            "\n<rdf:Description rdf:about=\"\" xmlns:{prefix}=\"{uri}\">{body}</rdf:Description>"
        ));
    }
    packet(&description)
}

/// Правила П2б-2 о свойствах: (описано, тип) по части.
fn clauses(part: u8) -> (&'static str, [&'static str; 2]) {
    if part == 1 {
        ("6.7.9", ["2", "3"])
    } else {
        ("6.6.2.3.1", ["1", "2"])
    }
}

/// Свойства типа `Date` текста 2004 (ч.1) — неверный файл с `2004-13-01`.
const DATE_2004: &[&str] = &[
    "exif:DateTimeDigitized",
    "exif:DateTimeOriginal",
    "exif:GPSTimeStamp",
    "photoshop:DateCreated",
    "tiff:DateTime",
    "xmp:CreateDate",
    "xmp:MetadataDate",
    "xmp:ModifyDate",
];

/// Свойства типа `Date` текста 2005 сверх `DATE_2004` (ч.2/3).
const DATE_2005: &[&str] = &[
    "xmpDM:audioModDate",
    "xmpDM:metadataModDate",
    "xmpDM:releaseDate",
    "xmpDM:shotDate",
    "xmpDM:videoModDate",
];

/// Т-строки (`design.md`, Т41): veraPDF 1.30.4 не видит -2, мы видим, — «строже, по
/// стандарту». (часть, свойство `prefix:name` или `*` для верного файла, правило-хвост).
fn verapdf_exception(part: u8, label: &str, tail: &str) -> bool {
    // Т41, «Date: месяц и день veraPDF 1.30.4 не проверяет» (XMP 2004, с. 62; 2005, с. 75).
    let date = DATE_2004.contains(&label) || (part != 1 && DATE_2005.contains(&label));
    // Т41, «xmp:Rating: veraPDF 1.30.4 принимает Real» (XMP 2005, с. 41; в 2004 свойства нет).
    let rating = part != 1 && label == "xmp:Rating";
    let (clause, [_, typed]) = clauses(part);
    (date || rating) && tail == format!("{clause}-{typed}")
}

/// Наш вердикт (бриф, проверка 2, шаг 4): у верного файла нет -1 и -2 (ч.1 — 6.7.9-2, -3); у
/// неверного — ровно одна находка по правилам П2б: -2 с местом `whole` неверного свойства
/// (элемент от `<` до конца закрывающего тега в пакете).
#[test]
fn our_verdict_on_all_predefined_properties() {
    if closed_absent("docs/tasks/S1-60/data") {
        return;
    }
    let mut wrong_lines = Vec::new();
    let mut files = 0usize;
    for (part, rules) in [(1u8, &A1B), (2, &A2B), (3, &A3B)] {
        let part_rules: &'static Part = rules;
        let ed = edition(if part == 1 { 2004 } else { 2005 });
        let (clause, [described, typed]) = clauses(part);
        let (described, typed) = (format!("{clause}-{described}"), format!("{clause}-{typed}"));
        let p2b: Vec<&str> = RULES
            .iter()
            .filter(|entry| matches!(entry.landing, "P2b-1" | "P2b-2"))
            .filter(|entry| entry.rule.clause(part_rules).is_some())
            .map(|entry| entry.rule.id)
            .collect();
        let tail = |rule: &str| rule.split_once(':').map_or(rule, |(_, t)| t).to_owned();
        let options = Options {
            part: Some(part_rules),
            ..Options::default()
        };
        let check = |bytes: Vec<u8>| check_bytes(Bytes::from(bytes), &options).expect("проверка");
        let report = check(file(part, &ed, None));
        files += 1;
        for finding in &report.findings {
            let rule = tail(finding.rule);
            if finding.level == Level::Error && (rule == described || rule == typed) {
                wrong_lines.push(format!("ч.{part} верный файл: {rule} {}", finding.text));
            }
        }
        for (index, prop) in ed.props.iter().enumerate() {
            let label = format!("{}:{}", prop.prefix, prop.name);
            let packet = packet_of(part, &ed, Some(index));
            let shown = element(prop, wrong(&kind_of(&prop.written, &ed)));
            let text = String::from_utf8(packet.clone()).expect("UTF-8");
            assert_eq!(text.matches(&shown).count(), 1, "{label}");
            let start = text.find(&shown).expect("элемент");
            let whole = start..start + shown.len();
            let report = check(minimal(Some(&packet)));
            files += 1;
            let found: Vec<_> = report
                .findings
                .iter()
                .filter(|finding| finding.level == Level::Error && p2b.contains(&finding.rule))
                .collect();
            let fits = matches!(
                found.as_slice(),
                [one] if tail(one.rule) == typed && one.place.span.as_ref() == Some(&whole)
            );
            if !fits {
                let shown: Vec<String> = found
                    .iter()
                    .map(|finding| format!("{} {:?}", tail(finding.rule), finding.place.span))
                    .collect();
                wrong_lines.push(format!(
                    "ч.{part} {label} ({}): {shown:?}, ждём {typed} {whole:?}",
                    prop.written
                ));
            }
        }
    }
    println!(
        "файлов: {files}, расхождений с ожиданием: {}",
        wrong_lines.len()
    );
    assert!(wrong_lines.is_empty(), "{}", wrong_lines.join("\n"));
}

#[test]
fn verapdf_on_all_predefined_properties() {
    if closed_absent("docs/tasks/S1-60/data") {
        return;
    }
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p2b2-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let mut mismatches = Vec::new();
    for (part, flavour) in [(1u8, Flavour::A1b), (2, Flavour::A2b), (3, Flavour::A3b)] {
        let ed = edition(if part == 1 { 2004 } else { 2005 });
        let dir = root.join(format!("part{part}"));
        std::fs::create_dir_all(&dir).expect("папка");
        std::fs::write(dir.join("all.pdf"), file(part, &ed, None)).expect("файл");
        for index in 0..ed.props.len() {
            std::fs::write(
                dir.join(format!("{index}.pdf")),
                file(part, &ed, Some(index)),
            )
            .expect("файл");
        }
        let run = vera.validate(&dir, flavour);
        let (clause, [described, typed]) = clauses(part);
        let mut check = |name: &str, label: &str, note: &str, want: [bool; 2]| {
            let outcome = run.files.get(name).expect("итог файла");
            if !matches!(outcome, Outcome::Validated { .. }) {
                mismatches.push(format!("ч.{part} {label}: {outcome:?}"));
                return;
            }
            for (test, want) in [described, typed].into_iter().zip(want) {
                let theirs = outcome.failed(clause, test);
                let tail = format!("{clause}-{test}");
                let excused = verapdf_exception(part, label, &tail);
                if (theirs != want) != excused {
                    mismatches.push(format!(
                        "ч.{part} {label}{note} {tail}: ждём {want}, veraPDF {theirs}{}",
                        if excused {
                            " (исключение лишнее)"
                        } else {
                            ""
                        }
                    ));
                }
            }
        };
        check("all.pdf", "*", "", [false, false]);
        for (index, prop) in ed.props.iter().enumerate() {
            let label = format!("{}:{}", prop.prefix, prop.name);
            let note = format!(" ({})", prop.written);
            check(&format!("{index}.pdf"), &label, &note, [false, true]);
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!("расхождений с veraPDF: {}", mismatches.len());
    for line in &mismatches {
        println!("{line}");
    }
    assert!(mismatches.is_empty(), "расхождения с veraPDF");
}

/// Whether the closed directory `path` starts with (`docs/tasks/` or `docs/research/`) is
/// absent, as in the public tree; if so, prints the skip line.
fn closed_absent(path: &str) -> bool {
    let dir: String = path.split_inclusive('/').take(2).collect();
    let absent = !std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
        .is_dir();
    if absent {
        eprintln!("skipped: {path} is not in this tree");
    }
    absent
}
