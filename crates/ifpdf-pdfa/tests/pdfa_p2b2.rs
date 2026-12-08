//! The P2b-2 rules (XMP properties: 'property described', value type; brief S1-60 P2b-2, check 2)
//! on files with all the predefined properties of an XMP text edition.
//!
//! The files are built from `docs/tasks/S1-60/data/xmp-*.tsv` by their own generator of values from
//! the type record — a second path, independent of the parsing of the record in `ifpdf-pdfa`
//! (`value_type`). Per part: a file where all properties of the edition are written correctly, and
//! a file per property with one wrong value (simple ↔ array or structure; `Boolean` `Yes`,
//! `Integer` `1.5`, `Real` `1e3`, `Date` `2004-13-01`; Lang Alt — `rdf:Bag`; structure — a simple
//! value). Files without `/Info`.
//!
//! The relation to veraPDF 1.30.4 (`PDFE_VERAPDF`): a correct file has no -1 and -2 (part 1 —
//! 6.7.9-2, -3), a wrong one has -2 and no -1; divergences only by T rows (`verapdf_exception`).
mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::verapdf::verapdf_utc;
use common::{minimal, packet};
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Level, Options, Part};
use ifpdf_model::Bytes;
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, check_bytes};

/// TSV rows `name` (without the header), columns by the header name.
fn tsv(name: &str) -> Vec<BTreeMap<String, String>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/tasks/S1-60/data")
        .join(name);
    let text = std::fs::read_to_string(&path).expect("TSV of the list");
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().expect("header").split('\t').collect();
    lines
        .map(|line| {
            head.iter()
                .zip(line.split('\t').chain(std::iter::repeat("")))
                .map(|(key, value)| ((*key).to_owned(), value.to_owned()))
                .collect()
        })
        .collect()
}

/// A property of the edition: namespace, prefix, name, type verbatim.
#[derive(Clone, Debug)]
struct Prop {
    uri: String,
    prefix: String,
    name: String,
    written: String,
}

/// A text structure: field namespace, prefix, fields (name, type verbatim).
#[derive(Clone, Debug, Default)]
struct Shape {
    uri: String,
    prefix: String,
    fields: Vec<(String, String)>,
}

/// The lists of edition `year`.
struct Edition {
    props: Vec<Prop>,
    structs: BTreeMap<String, Shape>,
}

/// The field namespace of the EXIF 2004 structures: the 2004 text does not name it (T17); we write
/// it as in 2005.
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

/// The kind of a type record for the generator: case-insensitive, `Choice of` is stripped.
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

/// A value of type `kind` as the content of a property or field element (with the element's
/// attributes).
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

/// A wrong value for type `kind` (brief, check 2).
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

/// A property element `prop` with a value (attributes, content).
fn element(prop: &Prop, (attrs, body): (String, String)) -> String {
    let tag = format!("{}:{}", prop.prefix, prop.name);
    format!("<{tag}{attrs}>{body}</{tag}>")
}

/// A file of part `part` with packet `packet_of`.
fn file(part: u8, ed: &Edition, bad: Option<usize>) -> Vec<u8> {
    minimal(Some(&packet_of(part, ed, bad)))
}

/// A packet of part `part`: the claim and properties `props`, property `bad` has a wrong value.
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
    // A claim without `dc:format`: property `dc` writes the list, veraPDF rejects a repeated
    // property.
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

/// P2b-2 rules on properties: (described, type) by part.
fn clauses(part: u8) -> (&'static str, [&'static str; 2]) {
    if part == 1 {
        ("6.7.9", ["2", "3"])
    } else {
        ("6.6.2.3.1", ["1", "2"])
    }
}

/// Properties of type `Date` of the 2004 text (part 1) — a wrong file with `2004-13-01`.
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

/// Properties of type `Date` of the 2005 text beyond `DATE_2004` (parts 2/3).
const DATE_2005: &[&str] = &[
    "xmpDM:audioModDate",
    "xmpDM:metadataModDate",
    "xmpDM:releaseDate",
    "xmpDM:shotDate",
    "xmpDM:videoModDate",
];

/// T rows (`design.md`, T41): veraPDF 1.30.4 does not see -2, we do — 'stricter, by the standard'.
/// (part, property `prefix:name` or `*` for a correct file, rule tail).
fn verapdf_exception(part: u8, label: &str, tail: &str) -> bool {
    // T41, 'Date: veraPDF 1.30.4 does not check month and day' (XMP 2004, p. 62; 2005, p. 75).
    let date = DATE_2004.contains(&label) || (part != 1 && DATE_2005.contains(&label));
    // T41, 'xmp:Rating: veraPDF 1.30.4 accepts Real' (XMP 2005, p. 41; the 2004 text has no such
    // property).
    let rating = part != 1 && label == "xmp:Rating";
    let (clause, [_, typed]) = clauses(part);
    (date || rating) && tail == format!("{clause}-{typed}")
}

/// Our verdict (brief, check 2, step 4): a correct file has no -1 and -2 (part 1 — 6.7.9-2, -3); a
/// wrong one has exactly one finding by the P2b rules: -2 with the place `whole` of the wrong
/// property (the element from `<` to the end of the closing tag in the packet).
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
        let check = |bytes: Vec<u8>| check_bytes(Bytes::from(bytes), &options).expect("check");
        let report = check(file(part, &ed, None));
        files += 1;
        for finding in &report.findings {
            let rule = tail(finding.rule);
            if finding.level == Level::Error && (rule == described || rule == typed) {
                wrong_lines.push(format!("part {part} correct file: {rule} {}", finding.text));
            }
        }
        for (index, prop) in ed.props.iter().enumerate() {
            let label = format!("{}:{}", prop.prefix, prop.name);
            let packet = packet_of(part, &ed, Some(index));
            let shown = element(prop, wrong(&kind_of(&prop.written, &ed)));
            let text = String::from_utf8(packet.clone()).expect("UTF-8");
            assert_eq!(text.matches(&shown).count(), 1, "{label}");
            let start = text.find(&shown).expect("element");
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
                    "part {part} {label} ({}): {shown:?}, expected {typed} {whole:?}",
                    prop.written
                ));
            }
        }
    }
    println!(
        "files: {files}, divergences from the expectation: {}",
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
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(dir.join("all.pdf"), file(part, &ed, None)).expect("file");
        for index in 0..ed.props.len() {
            std::fs::write(
                dir.join(format!("{index}.pdf")),
                file(part, &ed, Some(index)),
            )
            .expect("file");
        }
        let run = vera.validate(&dir, flavour);
        let (clause, [described, typed]) = clauses(part);
        let mut check = |name: &str, label: &str, note: &str, want: [bool; 2]| {
            let outcome = run.files.get(name).expect("outcome of the file");
            if !matches!(outcome, Outcome::Validated { .. }) {
                mismatches.push(format!("part {part} {label}: {outcome:?}"));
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
                            " (the exception is superfluous)"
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
    println!("divergences from veraPDF: {}", mismatches.len());
    for line in &mismatches {
        println!("{line}");
    }
    assert!(mismatches.is_empty(), "divergences from veraPDF");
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
