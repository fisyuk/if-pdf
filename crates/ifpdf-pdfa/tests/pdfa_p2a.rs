//! Правила П2а на синтетике (бриф S1-60 П2а, проверки 1, 3, 7, 9): на каждое правило —
//! файл, который его нарушает; файлы прочих случаев его выполняют. Отношения:
//! - наш набор нарушенных правил П2а = набору, ради которого случай построен (части 1–3;
//!   файл строится под часть: заявка `pdfaid:part` — номер части);
//! - с veraPDF (`PDFE_VERAPDF`): наш вердикт по каждой паре «файл, правило П2а» = вердикту
//!   veraPDF, кроме пар Т-строк (`EXCEPTIONS`); «не проверено» не сравнивается;
//! - заметки: `pdfa.info_mismatch` (ч.2/3) — ровно при расхождении `/Info` ↔ XMP, в ч.1
//!   её нет; `pdfa.rdf_shape` — ровно при правильности пакета без нарушения.
mod common;

use std::collections::BTreeSet;
use std::time::Instant;

use common::verapdf::verapdf_utc;
use common::{ID, claim_elements, metadata, packet, pdf};
use ifpdf_conform::testing::verapdf::Flavour;
use ifpdf_conform::{Cause, Level, Options, Part, Report, Status};
use ifpdf_model::Bytes;
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, check_bytes};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

/// Случай: имя, файл под каждую часть, нарушенные правила П2а частей 1, 2, 3 и число
/// заметок `pdfa.info_mismatch` в ч.2/3.
struct Case {
    name: &'static str,
    files: [Vec<u8>; 3],
    rules: [&'static [&'static str]; 3],
    notes: usize,
}

fn case(
    name: &'static str,
    build: impl Fn(u8) -> Vec<u8>,
    rules: [&'static [&'static str]; 3],
) -> Case {
    Case {
        name,
        files: [build(1), build(2), build(3)],
        rules,
        notes: 0,
    }
}

/// Случай `/Info`: ч.1 — правило `one`, ч.2/3 — `notes` заметок.
fn info_case(
    name: &'static str,
    build: impl Fn(u8) -> Vec<u8>,
    one: &'static [&'static str],
    notes: usize,
) -> Case {
    Case {
        notes,
        ..case(name, build, [one, &[], &[]])
    }
}

/// Поток со словарём `dict` и данными `data`.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// Каталог (1), `/Pages` (2), страница (3), объект 4 — `meta` (нет — `null`, и в каталоге
/// нет `/Metadata`), объекты `extra` с номера 5, трейлер с `/ID` и `trailer`.
fn file(
    meta: Option<Vec<u8>>,
    catalog: &str,
    page: &str,
    extra: &[Vec<u8>],
    trailer: &str,
) -> Vec<u8> {
    let link = if meta.is_some() {
        "/Metadata 4 0 R"
    } else {
        ""
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {link} {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] {page} >>").into_bytes(),
        meta.unwrap_or_else(|| b"null".to_vec()),
    ];
    objects.extend(extra.iter().cloned());
    pdf(&objects, &format!("{ID} {trailer}"))
}

/// Пакет с заявкой части `n` и телом `more` (дополнительные `rdf:Description`).
fn claim(n: u8, more: &str) -> Vec<u8> {
    packet(&format!("{}\n{more}", claim_elements(&n.to_string(), "B")))
}

/// Годный файл части `n`.
fn base(n: u8) -> Vec<u8> {
    file(Some(metadata(&claim(n, ""))), "", "", &[], "")
}

/// Годный файл с пакетом `packet` в `/Metadata` каталога.
fn with_packet(packet: &[u8]) -> Vec<u8> {
    file(Some(metadata(packet)), "", "", &[], "")
}

/// Пакет с заголовком `header` вместо обычного.
fn headed(n: u8, header: &str) -> Vec<u8> {
    let text = String::from_utf8(claim(n, "")).unwrap();
    let body = text.split_once("?>").unwrap().1;
    format!("<?xpacket {header}?>{body}").into_bytes()
}

/// Пакет без `pdfaid` из `claim_elements`, с телом `rdf` внутри `rdf:RDF`.
fn raw(rdf: &str) -> Vec<u8> {
    packet(rdf)
}

/// `rdf:Description` с пространствами `dc`, `xmp`, `pdf` и телом `body`.
fn props(body: &str) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\
         {body}</rdf:Description>"
    )
}

/// Файл части `n` с `/Info` (объект 5) и свойствами `body` в пакете каталога.
fn info(n: u8, info: &str, body: &str) -> Vec<u8> {
    file(
        Some(metadata(&claim(n, &props(body)))),
        "",
        "",
        &[format!("<< {info} >>").into_bytes()],
        "/Info 5 0 R",
    )
}

/// Пакет `pdfaid` из элементов `body`.
fn pdfaid(body: &str) -> Vec<u8> {
    raw(&format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
         {body}</rdf:Description>"
    ))
}

/// Вложенный файл: каталог с `/Names` (если `names`), `/AF` (если `af`), спецификация
/// (5) со словарём `spec`, поток (6) со словарём `dict` и данными `data`.
fn embedded(n: u8, names: bool, af: bool, spec: &str, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut catalog = String::new();
    if names {
        catalog.push_str("/Names << /EmbeddedFiles << /Names [(a) 5 0 R] >> >> ");
    }
    if af {
        catalog.push_str("/AF [5 0 R]");
    }
    file(
        Some(metadata(&claim(n, ""))),
        &catalog,
        "",
        &[
            format!("<< /Type /Filespec {spec} /EF << /F 6 0 R >> >>").into_bytes(),
            stream(&format!("/Type /EmbeddedFile {dict}"), data),
        ],
        "",
    )
}

/// Годная спецификация ч.3.
const SPEC: &str = "/F (a.txt) /UF (a.txt) /AFRelationship /Data";
/// MIME потока.
const PLAIN: &str = "/Subtype /text#2Fplain";

/// Вложенный файл ч.1–3 с годной спецификацией и содержимым `data`.
fn attached(n: u8, data: &[u8]) -> Vec<u8> {
    embedded(n, true, true, SPEC, "/Subtype /application#2Fpdf", data)
}

/// Нарушения строки 48 у годного вложения не-PDF/A по частям.
const ATTACHED: [&[&str]; 3] = [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &[]];

/// Т33 (П2б-1): спецификация (5) со словарём `spec` и `/EF << ef >>`, поток (6) `text/plain`;
/// аннотация `FileAttachment` (7) с `/FS 5 0 R` на странице, если `annotation`.
fn spec_at(n: u8, catalog: &str, spec: &str, ef: &str, annotation: bool) -> Vec<u8> {
    let mut extra = vec![
        format!("<< {spec} /EF << {ef} >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
    ];
    let page = if annotation {
        extra.push(
            b"<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 10 10] /F 4 /FS 5 0 R >>"
                .to_vec(),
        );
        "/Annots [7 0 R]"
    } else {
        ""
    };
    file(Some(metadata(&claim(n, ""))), catalog, page, &extra, "")
}

/// Дерево `/EmbeddedFiles` со значением `value`.
fn names_with(value: &str) -> String {
    format!("/Names << /EmbeddedFiles << /Names [(a) {value}] >> >>")
}

/// Т33, массивы по ссылке (ISO 32000-1, 7.3.10): спецификация (5) с `/Type /Foo` на месте —
/// в дереве `/EmbeddedFiles`, где `/Kids` корня — массив 7 (лист 8), если `kids`, иначе
/// `/Names` корня — массив 7.
fn spec_in_tree(n: u8, kids: bool) -> Vec<u8> {
    let mut extra = vec![
        format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
    ];
    let node = if kids {
        extra.push(b"[8 0 R]".to_vec());
        extra.push(b"<< /Limits [(a) (a)] /Names [(a) 5 0 R] >>".to_vec());
        "/Kids 7 0 R"
    } else {
        extra.push(b"[(a) 5 0 R]".to_vec());
        "/Names 7 0 R"
    };
    let catalog = format!("/Names << /EmbeddedFiles << {node} >> >>");
    file(Some(metadata(&claim(n, ""))), &catalog, "", &extra, "")
}

/// Т33: аннотация (7) с `/Subtype` по ссылке на имя `FileAttachment` (8) и `/FS` — `fs`;
/// спецификация (5) с `/Type /Foo`.
fn fs_by_ref(n: u8, fs: &str) -> Vec<u8> {
    let extra = vec![
        format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
        format!("<< /Type /Annot /Subtype 8 0 R /Rect [0 0 10 10] /F 4 /FS {fs} >>").into_bytes(),
        b"/FileAttachment".to_vec(),
    ];
    file(
        Some(metadata(&claim(n, ""))),
        "/X 5 0 R",
        "/Annots [7 0 R]",
        &extra,
        "",
    )
}

/// Нарушения спецификации на месте, но не в `/AF`: ч.1 — 6.1.11-1, ч.2 — вложенный не PDF/A,
/// ч.3 — 6.8-4.
const PLACED: [&[&str]; 3] = [&["6.1.11-1"], &["6.8-5"], &["6.8-4"]];
/// То же в дереве `/EmbeddedFiles` (ч.1 — и 6.1.11-2).
const IN_NAMES: [&[&str]; 3] = [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-4"]];

fn cases() -> Vec<Case> {
    let none: [&[&str]; 3] = [&[], &[], &[]];
    let no_packet: [&[&str]; 3] = [
        &["6.7.2-1", "6.7.11-1"],
        &["6.6.2.1-1", "6.6.4-1"],
        &["6.6.2.1-1", "6.6.4-1"],
    ];
    let stream_dict: [&[&str]; 3] = [&["6.7.2-1"], &["6.6.2.1-1"], &["6.6.2.1-1"]];
    let shape: [&[&str]; 3] = [&["6.7.9-1"], &["6.6.2.1-4"], &["6.6.2.1-4"]];
    let part_rule: [&[&str]; 3] = [&["6.7.11-2"], &["6.6.4-2"], &["6.6.4-2"]];
    let level_rule: [&[&str]; 3] = [&["6.7.11-3"], &["6.6.4-3"], &["6.6.4-3"]];
    let part_prefix: [&[&str]; 3] = [&["6.7.11-4"], &["6.6.4-4"], &["6.6.4-4"]];
    let no_claim: [&[&str]; 3] = [&["6.7.11-1"], &["6.6.4-1"], &["6.6.4-1"]];
    let text = |value: &str| format!("<rdf:li xml:lang=\"x-default\">{value}</rdf:li>");
    let pdf_minimal = common::minimal(None);
    // Шифрованный PDF: `/Encrypt` в трейлере — `Document::open` отказывает (`pdf.encrypted`).
    let pdf_encrypted = pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
        ],
        &format!("{ID} /Encrypt << /Filter /Standard /V 1 /R 2 /P -4 >>"),
    );
    vec![
        case("base", base, none),
        // Строка 44: поток каталога и пакет.
        case("no_metadata", |_| file(None, "", "", &[], ""), no_packet),
        // Проверка 2: `full.pdf` (`full_input()`) — без пакета каталога, текстовый файл в
        // `/EmbeddedFiles` без MIME и `/AF`; набор — veraPDF (§3 `measurements.md`; 3b — замер
        // «Посадка P2a») и Т35.
        case(
            "full",
            |_| common::full(),
            [
                &["6.1.11-1", "6.1.11-2", "6.7.2-1", "6.7.11-1"],
                &["6.6.2.1-1", "6.6.4-1", "6.8-5"],
                &["6.6.2.1-1", "6.6.4-1", "6.8-1", "6.8-3", "6.8-4"],
            ],
        ),
        case(
            "metadata_without_type",
            |n| {
                let packet = claim(n, "");
                file(Some(stream("/Subtype /XML", &packet)), "", "", &[], "")
            },
            stream_dict,
        ),
        case(
            "metadata_other_subtype",
            |n| {
                let packet = claim(n, "");
                file(
                    Some(stream("/Type /Metadata /Subtype /Text", &packet)),
                    "",
                    "",
                    &[],
                    "",
                )
            },
            stream_dict,
        ),
        case(
            "metadata_not_stream",
            |_| {
                file(
                    Some(b"<< /Type /Metadata /Subtype /XML >>".to_vec()),
                    "",
                    "",
                    &[],
                    "",
                )
            },
            no_packet,
        ),
        case(
            "packet_not_xml",
            |_| with_packet(b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><a></x:xmpmeta>"),
            [
                &["6.7.9-1", "6.7.11-1"],
                &["6.6.2.1-4", "6.6.4-1"],
                &["6.6.2.1-4", "6.6.4-1"],
            ],
        ),
        case(
            "header_bytes",
            |n| {
                with_packet(&headed(
                    n,
                    "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"4096\"",
                ))
            },
            [&["6.7.5-1"], &["6.6.2.1-2"], &["6.6.2.1-2"]],
        ),
        case(
            "header_encoding",
            |n| {
                with_packet(&headed(
                    n,
                    "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" encoding=\"UTF-8\"",
                ))
            },
            [&["6.7.5-2"], &["6.6.2.1-3"], &["6.6.2.1-3"]],
        ),
        case(
            "page_packet_bytes",
            |n| {
                let page = headed(
                    n,
                    "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"4096\"",
                );
                file(
                    Some(metadata(&claim(n, ""))),
                    "",
                    "/Metadata 5 0 R",
                    &[metadata(&page)],
                    "",
                )
            },
            [&[], &["6.6.2.1-2"], &["6.6.2.1-2"]],
        ),
        case(
            "catalog_metadata_filter",
            |n| {
                let hex: String = claim(n, "")
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect();
                let dict = "/Type /Metadata /Subtype /XML /Filter /ASCIIHexDecode";
                file(
                    Some(stream(dict, format!("{hex}>").as_bytes())),
                    "",
                    "",
                    &[],
                    "",
                )
            },
            [&["6.7.2-2"], &[], &[]],
        ),
        case(
            "two_rdf",
            |n| {
                let text = String::from_utf8(claim(n, "")).unwrap();
                let extra = "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"/>";
                with_packet(
                    text.replace("</x:xmpmeta>", &format!("{extra}</x:xmpmeta>"))
                        .as_bytes(),
                )
            },
            shape,
        ),
        case(
            "typed_node",
            |n| with_packet(&claim(n, "<rdf:li>x</rdf:li>")),
            shape,
        ),
        case(
            "typed_node_element",
            |n| {
                with_packet(&claim(
                    n,
                    "<dc:Thing rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"/>",
                ))
            },
            shape,
        ),
        case(
            "about_mismatch",
            |n| {
                let text = String::from_utf8(claim(n, &props("<dc:format>x</dc:format>"))).unwrap();
                with_packet(text.replacen("rdf:about=\"\"", "rdf:about=\"uuid:1\"", 1)
                    .replacen("rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp", "rdf:about=\"uuid:2\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp", 1)
                    .as_bytes())
            },
            shape,
        ),
        case(
            "about_empty_and_set",
            |n| {
                let text = String::from_utf8(claim(n, "")).unwrap();
                with_packet(
                    text.replacen("rdf:about=\"\"", "rdf:about=\"uuid:1\"", 1)
                        .as_bytes(),
                )
            },
            none,
        ),
        // Строка 47: `pdfaid`.
        case(
            "part_space",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part> {n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            part_rule,
        ),
        case(
            "part_zero",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>0{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            none,
        ),
        case(
            "part_plus",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>+{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            none,
        ),
        case(
            "part_twice",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>{n}</pdfaid:part><pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            part_rule,
        ),
        case(
            "part_other",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>{}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>",
                    n % 3 + 1
                )))
            },
            part_rule,
        ),
        case(
            "level_lower",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>b</pdfaid:conformance>"
                )))
            },
            level_rule,
        ),
        case(
            "only_part",
            |n| with_packet(&pdfaid(&format!("<pdfaid:part>{n}</pdfaid:part>"))),
            level_rule,
        ),
        case(
            "only_level",
            |_| with_packet(&pdfaid("<pdfaid:conformance>B</pdfaid:conformance>")),
            part_rule,
        ),
        case(
            "part_prefix",
            |n| {
                with_packet(&raw(&format!(
                    "<rdf:Description rdf:about=\"\" xmlns:id=\"http://www.aiim.org/pdfa/ns/id/\" \
                 xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"><id:part>{n}</id:part>\
                 <pdfaid:conformance>B</pdfaid:conformance></rdf:Description>"
                )))
            },
            part_prefix,
        ),
        case(
            "prefixes_all",
            |n| {
                with_packet(&raw(&format!(
                    "<rdf:Description rdf:about=\"\" xmlns:id=\"http://www.aiim.org/pdfa/ns/id/\">\
                     <id:part>{n}</id:part><id:conformance>B</id:conformance><id:amd>1</id:amd>\
                     <id:corr>1</id:corr></rdf:Description>"
                )))
            },
            [
                &["6.7.11-4", "6.7.11-5", "6.7.11-6"],
                &["6.6.4-4", "6.6.4-5", "6.6.4-6", "6.6.4-7"],
                &["6.6.4-4", "6.6.4-5", "6.6.4-6", "6.6.4-7"],
            ],
        ),
        info_case(
            "info_others_differ",
            |n| {
                info(
                    n,
                    "/Subject (S) /Keywords (K) /Creator (C) /ModDate (D:20200101120000Z)",
                    "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">s</rdf:li></rdf:Alt>\
                     </dc:description><pdf:Keywords>k</pdf:Keywords><xmp:CreatorTool>c</xmp:CreatorTool>\
                     <xmp:ModifyDate>2021-01-01T12:00:00Z</xmp:ModifyDate>",
                )
            },
            &["6.7.3-4", "6.7.3-5", "6.7.3-6", "6.7.3-8"],
            4,
        ),
        case(
            "uri_without_slash",
            |n| {
                with_packet(&raw(&format!(
                    "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id\">\
                 <pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance></rdf:Description>"
                )))
            },
            no_claim,
        ),
        // Строка 46: `/Info` ↔ XMP.
        info_case(
            "info_equal",
            |n| {
                info(
                    n,
                    "/Title (T) /Author (A) /Producer (P)",
                    &format!(
                        "<dc:title><rdf:Alt>{}</rdf:Alt></dc:title><dc:creator><rdf:Seq><rdf:li>A</rdf:li></rdf:Seq></dc:creator><pdf:Producer>P</pdf:Producer>",
                        text("T")
                    ),
                )
            },
            &[],
            0,
        ),
        info_case(
            "title_no_default",
            |n| {
                info(
                    n,
                    "/Title (T)",
                    "<dc:title><rdf:Alt><rdf:li xml:lang=\"en\">T</rdf:li></rdf:Alt></dc:title>",
                )
            },
            &["6.7.3-2"],
            1,
        ),
        info_case(
            "creator_bag",
            |n| {
                info(
                    n,
                    "/Author (A)",
                    "<dc:creator><rdf:Bag><rdf:li>A</rdf:li></rdf:Bag></dc:creator>",
                )
            },
            &["6.7.3-3"],
            1,
        ),
        info_case(
            "creator_two",
            |n| {
                info(
                    n,
                    "/Author (A)",
                    "<dc:creator><rdf:Seq><rdf:li>A</rdf:li><rdf:li>B</rdf:li></rdf:Seq></dc:creator>",
                )
            },
            &["6.7.3-3"],
            0,
        ),
        info_case(
            "dates_both_zones",
            |n| {
                info(
                    n,
                    "/CreationDate (D:20200101120000+01'00')",
                    "<xmp:CreateDate>2020-01-01T11:00:00Z</xmp:CreateDate>",
                )
            },
            &[],
            0,
        ),
        info_case(
            "dates_one_zone",
            |n| {
                info(
                    n,
                    "/CreationDate (D:20200101120000)",
                    "<xmp:CreateDate>2020-01-01T12:00:00+01:00</xmp:CreateDate>",
                )
            },
            &[],
            1,
        ),
        info_case(
            "dates_no_zone",
            |n| {
                info(
                    n,
                    "/ModDate (D:20200101120000)",
                    "<xmp:ModifyDate>2020-01-01T12:00:00</xmp:ModifyDate>",
                )
            },
            &[],
            0,
        ),
        info_case(
            "date_without_xmp",
            |n| info(n, "/CreationDate (D:20200101120000Z)", ""),
            &["6.7.3-1"],
            1,
        ),
        info_case(
            "date_unparsed",
            |n| {
                info(
                    n,
                    "/CreationDate (yesterday)",
                    "<xmp:CreateDate>2020-01-01T12:00:00Z</xmp:CreateDate>",
                )
            },
            &["6.7.3-1"],
            1,
        ),
        info_case(
            "xmp_date_day_only",
            |n| {
                info(
                    n,
                    "/CreationDate (D:20200101)",
                    "<xmp:CreateDate>2020-01-01</xmp:CreateDate>",
                )
            },
            &[],
            0,
        ),
        info_case(
            "title_not_string",
            |n| {
                info(
                    n,
                    "/Title 5",
                    &format!("<dc:title><rdf:Alt>{}</rdf:Alt></dc:title>", text("5")),
                )
            },
            &["6.7.3-2"],
            1,
        ),
        info_case(
            "title_empty",
            |n| {
                info(
                    n,
                    "/Title ()",
                    &format!("<dc:title><rdf:Alt>{}</rdf:Alt></dc:title>", text("")),
                )
            },
            &[],
            0,
        ),
        info_case(
            "title_utf8_mark",
            |n| {
                info(
                    n,
                    "/Title <EFBBBF54>",
                    &format!("<dc:title><rdf:Alt>{}</rdf:Alt></dc:title>", text("T")),
                )
            },
            &["6.7.3-2"],
            1,
        ),
        Case {
            notes: 1,
            ..case(
                "info_without_packet",
                |_| {
                    file(
                        None,
                        "",
                        "",
                        &[b"null".to_vec(), b"<< /Producer (P) >>".to_vec()],
                        "/Info 6 0 R",
                    )
                },
                [
                    &["6.7.2-1", "6.7.11-1", "6.7.3-7"],
                    &["6.6.2.1-1", "6.6.4-1"],
                    &["6.6.2.1-1", "6.6.4-1"],
                ],
            )
        },
        // Строка 48: вложенные файлы.
        case(
            "attached_text",
            |n| embedded(n, true, true, SPEC, PLAIN, b"text"),
            ATTACHED,
        ),
        case(
            "attached_no_uf",
            |n| {
                embedded(
                    n,
                    true,
                    true,
                    "/F (a.txt) /AFRelationship /Data",
                    PLAIN,
                    b"text",
                )
            },
            [&["6.1.11-1", "6.1.11-2"], &["6.8-2", "6.8-5"], &["6.8-2"]],
        ),
        case(
            "attached_mime_rfc",
            |n| embedded(n, true, true, SPEC, "/Subtype /application#2Fx!y", b"text"),
            ATTACHED,
        ),
        case(
            "attached_mime_on_spec",
            |n| embedded(n, true, true, &format!("{SPEC} {PLAIN}"), "", b"text"),
            ATTACHED,
        ),
        case(
            "attached_no_mime",
            |n| embedded(n, true, true, SPEC, "", b"text"),
            [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-1"]],
        ),
        case(
            "attached_no_relationship",
            |n| embedded(n, true, true, "/F (a.txt) /UF (a.txt)", PLAIN, b"text"),
            [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-3"]],
        ),
        case(
            "attached_without_af",
            |n| embedded(n, true, false, SPEC, PLAIN, b"text"),
            [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-4"]],
        ),
        case(
            "attached_pdf_without_claim",
            move |n| attached(n, &pdf_minimal),
            ATTACHED,
        ),
        case(
            "attached_pdf_part3",
            |n| attached(n, &with_packet(&claim(3, ""))),
            ATTACHED,
        ),
        // Т19 (решение координатора 1 первой остановки): шифрование в PDF/A запрещено —
        // шифрованный вложенный PDF не PDF/A, 6.8-5 нарушено, а не «не проверено».
        case(
            "encrypted_attachment",
            move |n| attached(n, &pdf_encrypted),
            ATTACHED,
        ),
        case(
            "gotor_url_typed",
            |n| {
                file(Some(metadata(&claim(n, ""))), "", "/Annots [5 0 R]", &[b"<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /A << /S /GoToR /D [0 /Fit] /F << /Type /Filespec /FS /URL /F (http://example.org/a.pdf) >> >> >>".to_vec()], "")
            },
            none,
        ),
        // Т33 (П2б-1): место главнее типа; вне мест — по типу.
        case(
            "spec_untyped_stream",
            |n| spec_at(n, "/X 5 0 R", SPEC, "/F 6 0 R", false),
            PLACED,
        ),
        case(
            "spec_untyped_no_stream",
            |n| spec_at(n, "/X 5 0 R", SPEC, "/F 2 0 R", false),
            none,
        ),
        case(
            "spec_other_type_outside",
            |n| {
                spec_at(
                    n,
                    "/X 5 0 R",
                    &format!("/Type /Foo {SPEC}"),
                    "/F 6 0 R",
                    false,
                )
            },
            none,
        ),
        case(
            "spec_other_type_in_names",
            |n| {
                spec_at(
                    n,
                    &names_with("5 0 R"),
                    &format!("/Type /Foo {SPEC}"),
                    "/F 6 0 R",
                    false,
                )
            },
            IN_NAMES,
        ),
        case(
            "spec_direct_in_names",
            |n| {
                spec_at(
                    n,
                    &names_with(&format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>")),
                    SPEC,
                    "/F 6 0 R",
                    false,
                )
            },
            IN_NAMES,
        ),
        case(
            "spec_other_type_in_fs",
            |n| spec_at(n, "", &format!("/Type /Foo {SPEC}"), "/F 6 0 R", true),
            PLACED,
        ),
        case(
            "spec_other_type_in_af",
            |n| {
                spec_at(
                    n,
                    "/AF [5 0 R]",
                    &format!("/Type /Foo {SPEC}"),
                    "/F 6 0 R",
                    false,
                )
            },
            none,
        ),
        case(
            "spec_in_names_indirect_kids",
            |n| spec_in_tree(n, true),
            IN_NAMES,
        ),
        case(
            "spec_in_names_indirect_names",
            |n| spec_in_tree(n, false),
            IN_NAMES,
        ),
        case("fs_subtype_indirect", |n| fs_by_ref(n, "5 0 R"), PLACED),
        case(
            "fs_subtype_indirect_direct",
            |n| fs_by_ref(n, &format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>")),
            PLACED,
        ),
        case(
            "gotor_url_untyped",
            |n| {
                file(Some(metadata(&claim(n, ""))), "", "/Annots [5 0 R]", &[b"<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /A << /S /GoToR /D [0 /Fit] /F << /FS /URL /F (http://example.org/a.pdf) >> >> >>".to_vec()], "")
            },
            none,
        ),
    ]
}

/// Правила П2а части `part` со статусом `Checked`.
fn p2a_rules(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| entry.landing == "P2a" && entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| entry.rule.id)
        .collect()
}

fn report(bytes: &[u8], part: &'static Part) -> Report {
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("проверка")
}

fn tail(rule: &str) -> &str {
    rule.split_once(':').map_or(rule, |(_, tail)| tail)
}

/// Наши нарушенные правила П2а (хвосты id).
fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = p2a_rules(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .map(|finding| tail(finding.rule).to_owned())
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let declared: BTreeSet<String> = case.rules[index]
                .iter()
                .map(|tail| (*tail).to_owned())
                .collect();
            let found = ours(&report, part);
            if found != declared {
                wrong.push(format!(
                    "{} по {}: {found:?} вместо {declared:?}",
                    case.name, part.name
                ));
            }
            let unchecked: Vec<_> = report
                .unchecked
                .iter()
                .filter(|item| p2a_rules(part).contains(&item.rule))
                .map(|item| (item.rule, item.reason.clone()))
                .collect();
            let nested_claim = case.name.starts_with("attached_pdf") && index == 1;
            if !unchecked.is_empty() && !nested_claim {
                wrong.push(format!(
                    "{} по {}: не проверено {unchecked:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_p2a_rule_has_a_violating_case() {
    let cases = cases();
    for (index, part) in PARTS.into_iter().enumerate() {
        for rule in p2a_rules(part) {
            let covered = cases
                .iter()
                .any(|case| case.rules[index].contains(&tail(rule)));
            assert!(covered, "у {rule} нет случая");
        }
    }
}

#[test]
fn notes_follow_mismatches_and_shape() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let count = |code: &str| report.notes.iter().filter(|note| note.code == code).count();
            let expected = if index == 0 { 0 } else { case.notes };
            if count("pdfa.info_mismatch") != expected {
                wrong.push(format!(
                    "{} по {}: info_mismatch {} вместо {expected}",
                    case.name,
                    part.name,
                    count("pdfa.info_mismatch")
                ));
            }
            let shape_rule = if index == 0 { "6.7.9-1" } else { "6.6.2.1-4" };
            let violated = ours(&report, part).contains(shape_rule);
            let checked = !matches!(
                case.name,
                "no_metadata" | "metadata_not_stream" | "info_without_packet" | "full"
            );
            let shape_note = usize::from(checked && !violated);
            if count("pdfa.rdf_shape") != shape_note {
                wrong.push(format!(
                    "{} по {}: rdf_shape {} вместо {shape_note}",
                    case.name,
                    part.name,
                    count("pdfa.rdf_shape")
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Ограничения движка — «не проверено» (`Engine`), не нарушение: UTF-32 по метке, UTF-16
/// без метки, DTD,
/// вложенный PDF с заявкой части 2 (проверка вложенного — П3б).
#[test]
fn engine_limits_are_unchecked() {
    let text = String::from_utf8(claim(2, "")).unwrap();
    let mut utf32 = vec![0, 0, 0xFE, 0xFF];
    for symbol in text.chars() {
        utf32.extend_from_slice(&u32::from(symbol).to_be_bytes());
    }
    let utf16: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let dtd = format!("<!DOCTYPE x:xmpmeta>{}", text.split_once("?>").unwrap().1);
    // S1-60-P3b, step 5: a nested PDF/A is checked down to depth 3 (`pdfa_nested.rs`); a
    // file at depth 4 is the engine limit.
    let nested = (0..4).fold(base(2), |inner, _| attached(2, &inner));
    for (name, bytes, rules) in [
        (
            "utf32",
            with_packet(&utf32),
            &["pdfa2:6.6.2.1-4", "pdfa2:6.6.4-1"][..],
        ),
        (
            "utf16_unmarked",
            with_packet(&utf16),
            &["pdfa2:6.6.2.1-4", "pdfa2:6.6.4-1"][..],
        ),
        (
            "dtd",
            with_packet(dtd.as_bytes()),
            &["pdfa2:6.6.2.1-4", "pdfa2:6.6.4-1"][..],
        ),
        ("nested_depth4", nested, &["pdfa2:6.8-5"][..]),
    ] {
        let report = report(&bytes, &A2B);
        assert_eq!(ours(&report, &A2B), BTreeSet::new(), "{name}");
        for rule in rules {
            assert!(
                report
                    .unchecked
                    .iter()
                    .any(|item| item.rule == *rule && item.cause == Cause::Engine),
                "{name}: {rule} не «не проверено»: {:?}",
                report.unchecked
            );
        }
    }
}

/// Т-строки: пары «случай, часть, правило», где расхождение с veraPDF названо.
const EXCEPTIONS: &[(&str, u8, &str, &str)] = &[
    // Т33: `/Subtype` аннотации по ссылке на имя `FileAttachment` — значение ключа может быть
    // косвенным (ISO 32000-1, 7.3.10), `/FS` — место спецификации; veraPDF 1.30.4 такую
    // аннотацию местом не считает (замер) — «строже, по стандарту».
    ("fs_subtype_indirect", 1, "6.1.11-1", "Т33"),
    ("fs_subtype_indirect", 2, "6.8-5", "Т33"),
    ("fs_subtype_indirect", 3, "6.8-4", "Т33"),
    ("fs_subtype_indirect_direct", 1, "6.1.11-1", "Т33"),
    ("fs_subtype_indirect_direct", 2, "6.8-5", "Т33"),
    ("fs_subtype_indirect_direct", 3, "6.8-4", "Т33"),
    // Т35: без пакета каталога заявки нет — 6.6.4-1 (ч.1 — 6.7.11-1) нарушено; veraPDF без
    // пакета молчит — «строже, по стандарту».
    ("full", 1, "6.7.11-1", "Т35"),
    ("full", 2, "6.6.4-1", "Т35"),
    ("full", 3, "6.6.4-1", "Т35"),
    ("no_metadata", 1, "6.7.11-1", "Т35"),
    ("no_metadata", 2, "6.6.4-1", "Т35"),
    ("no_metadata", 3, "6.6.4-1", "Т35"),
    ("metadata_not_stream", 1, "6.7.11-1", "Т35"),
    ("metadata_not_stream", 2, "6.6.4-1", "Т35"),
    ("metadata_not_stream", 3, "6.6.4-1", "Т35"),
    ("info_without_packet", 1, "6.7.11-1", "Т35"),
    ("info_without_packet", 2, "6.6.4-1", "Т35"),
    ("info_without_packet", 3, "6.6.4-1", "Т35"),
    // Т32: два rdf:RDF — запрет XMP (ISO 16684-1, 7.4); veraPDF не ловит — «строже, по стандарту».
    ("two_rdf", 1, "6.7.9-1", "Т32"),
    ("two_rdf", 2, "6.6.2.1-4", "Т32"),
    ("two_rdf", 3, "6.6.2.1-4", "Т32"),
    // Т35, таблица «Пакет каталога»: при нарушении вида строка 47 — по пакету; veraPDF неверный
    // пакет не читает и даёт 6.6.4-1 — «мягче, по стандарту».
    ("typed_node", 1, "6.7.11-1", "Т35"),
    ("typed_node", 2, "6.6.4-1", "Т35"),
    ("typed_node", 3, "6.6.4-1", "Т35"),
    ("typed_node_element", 1, "6.7.11-1", "Т35"),
    ("typed_node_element", 2, "6.6.4-1", "Т35"),
    ("typed_node_element", 3, "6.6.4-1", "Т35"),
    ("about_mismatch", 1, "6.7.11-1", "Т35"),
    ("about_mismatch", 2, "6.6.4-1", "Т35"),
    ("about_mismatch", 3, "6.6.4-1", "Т35"),
    // Т35: повтор pdfaid:part — 6.6.4-2 (ISO 16684-1, 6.1: имена уникальны); veraPDF считает
    // повтор неверной сериализацией (6.6.2.1-4) и заявки не видит (6.6.4-1).
    ("part_twice", 1, "6.7.11-2", "Т35"),
    ("part_twice", 2, "6.6.4-2", "Т35"),
    ("part_twice", 3, "6.6.4-2", "Т35"),
    ("part_twice", 1, "6.7.9-1", "Т35"),
    ("part_twice", 2, "6.6.2.1-4", "Т35"),
    ("part_twice", 3, "6.6.2.1-4", "Т35"),
    ("part_twice", 1, "6.7.11-1", "Т35"),
    ("part_twice", 2, "6.6.4-1", "Т35"),
    ("part_twice", 3, "6.6.4-1", "Т35"),
    // Т34 (ч.1): x-default обязателен, значение — текстовая строка, EF BB BF — PDFDocEncoding:
    // «строже, по стандарту»; даты без пояса — компоненты (PDF Reference 1.4): «мягче, по стандарту».
    ("title_no_default", 1, "6.7.3-2", "Т34"),
    ("title_not_string", 1, "6.7.3-2", "Т34"),
    ("title_utf8_mark", 1, "6.7.3-2", "Т34"),
    // Пояс veraPDF — UTC (`verapdf_utc`): `dates_no_zone` и `xmp_date_day_only` совпадают.
    ("dates_one_zone", 1, "6.7.3-1", "Т34"),
    // Т33 (ч.3): MIME по RFC 2045, 5.1 и /Subtype спецификации при отсутствии у потока; 6.8-3,
    // 6.8-4 — только спецификации с /EF: «мягче, по стандарту».
    ("attached_mime_rfc", 3, "6.8-1", "Т33"),
    ("attached_mime_on_spec", 3, "6.8-1", "Т33"),
    ("gotor_url_typed", 3, "6.8-3", "Т33"),
    ("gotor_url_typed", 3, "6.8-4", "Т33"),
    // Т33 (П2б-1): спецификация без /Type с потоком в /EF вне мест и спецификация с иным
    // /Type в /FS аннотации FileAttachment — вложенные файлы; veraPDF их не видит —
    // «строже, по стандарту».
    ("spec_untyped_stream", 1, "6.1.11-1", "Т33"),
    ("spec_untyped_stream", 2, "6.8-5", "Т33"),
    ("spec_untyped_stream", 3, "6.8-4", "Т33"),
    ("spec_other_type_in_fs", 1, "6.1.11-1", "Т33"),
    ("spec_other_type_in_fs", 2, "6.8-5", "Т33"),
    ("spec_other_type_in_fs", 3, "6.8-4", "Т33"),
];

#[test]
fn verapdf_agrees_on_p2a_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p2a-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let mut mismatches = Vec::new();
    let mut pairs = 0usize;
    for (index, (flavour, part)) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = root.join(format!("part{}", index + 1));
        std::fs::create_dir_all(&dir).expect("папка");
        for (number, case) in cases.iter().enumerate() {
            std::fs::write(dir.join(format!("{number}.pdf")), &case.files[index]).expect("файл");
        }
        let run = vera.validate(&dir, flavour);
        for (number, case) in cases.iter().enumerate() {
            let outcome = run.files.get(&format!("{number}.pdf")).expect("итог файла");
            let report = report(&case.files[index], part);
            let mine_all = ours(&report, part);
            for rule in p2a_rules(part) {
                if report.unchecked.iter().any(|item| item.rule == rule) {
                    continue;
                }
                let tail = tail(rule);
                let (clause, test) = tail.rsplit_once('-').expect("пункт и номер");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(tail);
                pairs += 1;
                let n = u8::try_from(index + 1).unwrap();
                let excused = EXCEPTIONS
                    .iter()
                    .any(|(name, part, r, _)| *name == case.name && *part == n && *r == tail);
                if mine != theirs && !excused {
                    mismatches.push(format!(
                        "{} {} {tail}: мы {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {tail}: исключение не нужно",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!(
        "П2а: пар «файл, правило» {pairs}, расхождений {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "расхождения с veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// Пределы (проверка 7): много потоков метаданных и вложенных PDF — без паник, время
/// линейно, `unchecked` вместо `Err`.
#[test]
fn many_streams_stay_linear() {
    let build = |count: usize| {
        // Каждый поток с `bytes` в заголовке: его пакет действительно читается.
        let packet = headed(2, "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"1\"");
        let mut extra = Vec::new();
        let mut dicts = String::new();
        for index in 0..count {
            dicts.push_str(&format!("<< /Metadata {} 0 R >> ", 5 + index));
            extra.push(metadata(&packet));
        }
        file(
            Some(metadata(&claim(2, ""))),
            &format!("/X [{dicts}]"),
            "",
            &extra,
            "",
        )
    };
    let time = |count: usize| {
        let bytes = build(count);
        let start = Instant::now();
        let report = report(&bytes, &A2B);
        let found = report
            .findings
            .iter()
            .filter(|finding| finding.rule == "pdfa2:6.6.2.1-2")
            .count();
        assert_eq!(found, count);
        let rules = p2a_rules(&A2B);
        assert!(
            !report
                .unchecked
                .iter()
                .any(|item| rules.contains(&item.rule)),
            "{:?}",
            report.unchecked
        );
        start.elapsed()
    };
    let small = time(1_000);
    let large = time(10_000);
    assert!(
        large < small * 40 + std::time::Duration::from_secs(1),
        "{small:?} → {large:?}"
    );
}

/// Т33 (П2б-1), ревью безопасности: тысячи прямых спецификаций в одном узле дерева
/// `/EmbeddedFiles` и тысячи спецификаций без `/Type` с общим `/EF` — время линейно, без
/// паник; каждая спецификация опознана.
#[test]
fn many_specs_stay_linear() {
    let tree = |count: usize| {
        let mut names = String::new();
        for index in 0..count {
            names.push_str(&format!(
                "(a{index}) << /Type /Foo /F (a{index}) /UF (a{index}) /EF << /F 5 0 R >> >> "
            ));
        }
        file(
            Some(metadata(&claim(1, ""))),
            &format!("/Names << /EmbeddedFiles << /Names [{names}] >> >>"),
            "",
            &[stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text")],
            "",
        )
    };
    let shared = |count: usize| {
        let mut specs = String::new();
        for index in 0..count {
            specs.push_str(&format!("<< /F (a{index}) /UF (a{index}) /EF 6 0 R >> "));
        }
        // Общий `/EF` растёт вместе с числом спецификаций: перебор его на каждой — квадрат.
        let ef: String = (0..count / 5)
            .map(|index| format!("/K{index} 2 0 R "))
            .collect();
        file(
            Some(metadata(&claim(1, ""))),
            &format!("/X [{specs}]"),
            "",
            &[
                stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
                format!("<< {ef} /F 5 0 R >>").into_bytes(),
            ],
            "",
        )
    };
    for (name, build, small, large) in [
        ("tree", &tree as &dyn Fn(usize) -> Vec<u8>, 2_000, 40_000),
        (
            "shared",
            &shared as &dyn Fn(usize) -> Vec<u8>,
            1_000,
            10_000,
        ),
    ] {
        let time = |count: usize| {
            let bytes = build(count);
            let start = Instant::now();
            let report = report(&bytes, &A1B);
            let found = report
                .findings
                .iter()
                .filter(|finding| finding.rule == "pdfa1:6.1.11-1")
                .count();
            assert_eq!(found, count, "{name}: {:?}", report.unchecked);
            start.elapsed()
        };
        let (small, large) = (time(small), time(large));
        assert!(
            large < small * 40 + std::time::Duration::from_secs(1),
            "{name}: {small:?} → {large:?}"
        );
    }
}

/// Т33, ревью безопасности (решение 3 по остановке П2б-1): тысячи прямых спецификаций в
/// косвенном массиве `/AF` каталога (ч.3) — сверка с найденными спецификациями линейна, без
/// паник; каждая опознана местом (`/Type /Foo`) и связана с `/AF`.
#[test]
fn many_direct_af_specs_stay_linear() {
    let build = |count: usize| {
        let specs: String = (0..count)
            .map(|index| {
                format!("<< /Type /Foo /F (a{index}) /UF (a{index}) /EF << /F 5 0 R >> >> ")
            })
            .collect();
        file(
            Some(metadata(&claim(3, ""))),
            "/AF 6 0 R",
            "",
            &[
                stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
                format!("[{specs}]").into_bytes(),
            ],
            "",
        )
    };
    let time = |count: usize| {
        let bytes = build(count);
        let start = Instant::now();
        let report = report(&bytes, &A3B);
        let count_of = |rule: &str| {
            report
                .findings
                .iter()
                .filter(|finding| finding.rule == rule)
                .count()
        };
        // Нет `/AFRelationship` — у каждой; не элемент `/AF` — ни у одной.
        assert_eq!(count_of("pdfa3:6.8-3"), count, "{:?}", report.unchecked);
        assert_eq!(count_of("pdfa3:6.8-4"), 0);
        start.elapsed()
    };
    let (small, large) = (time(1_000), time(10_000));
    assert!(
        large < small * 40 + std::time::Duration::from_secs(1),
        "{small:?} → {large:?}"
    );
}

/// Невмешательство и детерминизм (проверка 9): две проверки одного файла — один отчёт.
#[test]
fn reports_are_deterministic() {
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let first = report(&case.files[index], part);
            let second = report(&case.files[index], part);
            assert_eq!(format!("{first:?}"), format!("{second:?}"), "{}", case.name);
        }
    }
}

/// Проверка с потолками шагов `items` и распаковки `decoded`.
fn limited(bytes: &[u8], part: &'static Part, items: u64, decoded: u64) -> Report {
    let mut options = Options {
        part: Some(part),
        ..Options::default()
    };
    options.limits.ceiling.items = items;
    options.limits.ceiling.decoded = decoded;
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("проверка")
}

/// Правила П2а части `part` с хвостом из `tails` или с началом из `prefixes`.
fn group(part: &'static Part, tails: &[&str], prefixes: &[&str]) -> Vec<&'static str> {
    p2a_rules(part)
        .into_iter()
        .filter(|rule| {
            let tail = tail(rule);
            tails.contains(&tail) || prefixes.iter().any(|prefix| tail.starts_with(prefix))
        })
        .collect()
}

/// Правила пакета строки 44 и правила строк 46, 47 по пакету каталога.
fn packet_and_claim(part: &'static Part) -> (Vec<&'static str>, Vec<&'static str>) {
    if std::ptr::eq(part, &A1B) {
        (
            group(part, &["6.7.5-1", "6.7.5-2", "6.7.9-1"], &[]),
            group(part, &[], &["6.7.3-", "6.7.11-"]),
        )
    } else {
        (
            group(part, &["6.6.2.1-2", "6.6.2.1-3", "6.6.2.1-4"], &[]),
            group(part, &[], &["6.6.4-"]),
        )
    }
}

/// Правила `rules` — все «не проверено» с причиной `cause`; иных `unchecked` П2а нет.
fn assert_unchecked(
    report: &Report,
    part: &'static Part,
    rules: &[&str],
    cause: Cause,
    what: &str,
) {
    for rule in rules {
        let causes: Vec<Cause> = report
            .unchecked
            .iter()
            .filter(|item| item.rule == *rule)
            .map(|item| item.cause)
            .collect();
        assert!(
            !causes.is_empty() && causes.iter().all(|found| *found == cause),
            "{what}: {rule} — {causes:?} вместо {cause:?}"
        );
    }
    let others: Vec<_> = report
        .unchecked
        .iter()
        .filter(|item| p2a_rules(part).contains(&item.rule) && !rules.contains(&item.rule))
        .map(|item| (item.rule, item.reason.clone()))
        .collect();
    assert!(
        others.is_empty(),
        "{what}: лишние «не проверено» {others:?}"
    );
}

/// Пакет с заявкой части `n` и свойством `ex:p` из `children` пустых элементов.
fn wide(n: u8, children: usize) -> Vec<u8> {
    let inner = "<ex:a/>".repeat(children);
    claim(
        n,
        &format!(
            "<rdf:Description rdf:about=\"\" xmlns:ex=\"http://example.org/ns/\">\
             <ex:p>{inner}</ex:p></rdf:Description>"
        ),
    )
}

/// Проверка 7: пакет у `XMP_NODES`. Знаков `<` на 64 меньше предела — пакет читается
/// (правила по пакету проверены); на один больше — предел движка: правила пакета и
/// заявки «не проверено» (`Engine`), нарушений нет.
#[test]
fn packet_at_node_limit() {
    let limit = ifpdf_xmp::XMP_NODES as usize;
    let fixed = wide(2, 0).iter().filter(|&&byte| byte == b'<').count();
    let under = with_packet(&wide(2, limit - 64 - fixed));
    let below = report(&under, &A2B);
    assert_eq!(ours(&below, &A2B), BTreeSet::new());
    assert_unchecked(&below, &A2B, &[], Cause::Engine, "под пределом");
    let over = with_packet(&wide(2, limit + 1 - fixed));
    let above = report(&over, &A2B);
    assert_eq!(ours(&above, &A2B), BTreeSet::new());
    let (packet, claim) = packet_and_claim(&A2B);
    let all: Vec<&str> = packet.into_iter().chain(claim).collect();
    assert_unchecked(&above, &A2B, &all, Cause::Engine, "сверх предела");
}

/// Пакет с заявкой части `n` и свойством `ex:p` вложенности `depth` (`rdf:parseType`).
fn deep(n: u8, depth: usize) -> Vec<u8> {
    let open = "<ex:p rdf:parseType=\"Resource\">".repeat(depth);
    let close = "</ex:p>".repeat(depth);
    claim(
        n,
        &format!(
            "<rdf:Description rdf:about=\"\" xmlns:ex=\"http://example.org/ns/\">\
             {open}{close}</rdf:Description>"
        ),
    )
}

/// Проверка 7: глубже `XMP_DEPTH` модель срезана — правила строк 46, 47 «не проверено»
/// (`Engine`), правила пакета строки 44 — по пакету (вид верен: заметка `pdfa.rdf_shape`);
/// на 10 уровней мельче предела «не проверено» нет.
#[test]
fn deep_packet_cuts_claim_rules() {
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let shallow = report(&with_packet(&deep(n, ifpdf_xmp::XMP_DEPTH - 10)), part);
        assert_eq!(ours(&shallow, part), BTreeSet::new(), "{}", part.name);
        assert_unchecked(&shallow, part, &[], Cause::Engine, "мельче предела");
        let cut = report(&with_packet(&deep(n, ifpdf_xmp::XMP_DEPTH + 10)), part);
        assert_eq!(ours(&cut, part), BTreeSet::new(), "{}", part.name);
        let (_, claim) = packet_and_claim(part);
        assert_unchecked(&cut, part, &claim, Cause::Engine, "глубже предела");
        let shape = cut
            .notes
            .iter()
            .filter(|note| note.code == "pdfa.rdf_shape")
            .count();
        assert_eq!(shape, 1, "{}: вид пакета проверен", part.name);
    }
}

/// Поток метаданных со сжатием Flate и пакетом `packet`.
fn flate_metadata(packet: &[u8]) -> Vec<u8> {
    stream(
        "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(packet),
    )
}

/// Проверка 7: бомба в потоке метаданных каталога — сверх `ceiling.decoded` правила пакета
/// и заявки «не проверено» (`Engine`), правила потока (по словарю) проверены.
#[test]
fn metadata_bomb_is_unchecked() {
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let bomb = claim(n, &" ".repeat(1 << 20));
        let bytes = file(Some(flate_metadata(&bomb)), "", "", &[], "");
        let report = limited(&bytes, part, u64::MAX, 64 << 10);
        // ч.1: у потока метаданных каталога `/Filter` — 6.7.2-2 (по словарю).
        let filtered: BTreeSet<String> = if n == 1 {
            BTreeSet::from(["6.7.2-2".to_owned()])
        } else {
            BTreeSet::new()
        };
        assert_eq!(ours(&report, part), filtered, "{}", part.name);
        let (packet, claim) = packet_and_claim(part);
        let all: Vec<&str> = packet.into_iter().chain(claim).collect();
        assert_unchecked(&report, part, &all, Cause::Engine, part.name);
        let free = limited(&bytes, part, u64::MAX, u64::MAX);
        assert_unchecked(&free, part, &[], Cause::Engine, "без потолка");
    }
}

/// Проверка 7: поток распаковывается один раз. Пакет каталога (4) и пакет потока 5 — по
/// `size` байт; оба потока упомянуты ещё раз. Потолок 2,5 × `size` — хватает (каждый поток
/// распакован раз); 1,5 × `size` — пакет потока 5 «не проверено».
#[test]
fn each_stream_is_unpacked_once() {
    let packet = claim(2, &" ".repeat(100_000));
    let size = packet.len() as u64;
    let bytes = file(
        Some(flate_metadata(&packet)),
        "/X [<< /Metadata 5 0 R >> << /Metadata 4 0 R >>]",
        "/Metadata 5 0 R",
        &[flate_metadata(&packet)],
        "",
    );
    let enough = limited(&bytes, &A2B, u64::MAX, size * 5 / 2);
    assert_eq!(ours(&enough, &A2B), BTreeSet::new());
    assert_unchecked(&enough, &A2B, &[], Cause::Engine, "2,5 × size");
    let short = limited(&bytes, &A2B, u64::MAX, size * 3 / 2);
    assert_eq!(ours(&short, &A2B), BTreeSet::new());
    let (packet_rules, _) = packet_and_claim(&A2B);
    assert_unchecked(&short, &A2B, &packet_rules, Cause::Engine, "1,5 × size");
}

/// Вложенный файл ч.2 (поток с `dict` и данными `data`) с номером объекта `6 + 2 × index`.
fn attachments(count: usize, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut names = String::new();
    let mut af = String::new();
    let mut extra = Vec::new();
    for index in 0..count {
        let spec = 5 + 2 * index;
        names.push_str(&format!("(a{index}) {spec} 0 R "));
        af.push_str(&format!("{spec} 0 R "));
        extra.push(
            format!("<< /Type /Filespec {SPEC} /EF << /F {} 0 R >> >>", spec + 1).into_bytes(),
        );
        extra.push(stream(&format!("/Type /EmbeddedFile {dict}"), data));
    }
    file(
        Some(metadata(&claim(2, ""))),
        &format!("/Names << /EmbeddedFiles << /Names [{names}] >> >> /AF [{af}]"),
        "",
        &extra,
        "",
    )
}

/// Проверка 7: бомба во вложенном файле ч.2 — сверх `ceiling.decoded` 6.8-5 «не проверено»
/// (`Engine`); без потолка тот же файл распакован и не PDF — нарушение.
#[test]
fn attachment_bomb_is_unchecked() {
    let data = ifpdf_cos::testing::zlib(&vec![b' '; 4 << 20]);
    let bytes = attachments(1, "/Subtype /application#2Fpdf /Filter /FlateDecode", &data);
    let report = limited(&bytes, &A2B, u64::MAX, 1 << 20);
    assert_eq!(ours(&report, &A2B), BTreeSet::new());
    assert_unchecked(&report, &A2B, &["pdfa2:6.8-5"], Cause::Engine, "бомба");
    let free = limited(&bytes, &A2B, u64::MAX, u64::MAX);
    assert_eq!(ours(&free, &A2B), BTreeSet::from(["6.8-5".to_owned()]));
}

/// Проверка 7: N вложенных PDF, у каждого в пакете бомба больше `XMP_BUDGET` с заявкой
/// части 3 (прочитанный пакет дал бы нарушение 6.8-5): общий бюджет распаковки кончается —
/// 6.8-5 «не проверено» (`Engine`), нарушений нет; время линейно по размеру файла (100
/// вложений — не больше 15 × время 10: распаковка не растёт с числом бомб).
#[test]
fn nested_packet_bombs_share_the_budget() {
    let bomb = claim(3, &" ".repeat(ifpdf_xmp::XMP_BUDGET + (1 << 20)));
    let nested = pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
            flate_metadata(&bomb),
        ],
        ID,
    );
    let ceiling = 2 * ifpdf_xmp::XMP_BUDGET as u64 + (8 << 20);
    let time = |count: usize| {
        let bytes = attachments(count, "/Subtype /application#2Fpdf", &nested);
        let start = Instant::now();
        let report = limited(&bytes, &A2B, u64::MAX, ceiling);
        let elapsed = start.elapsed();
        assert_eq!(ours(&report, &A2B), BTreeSet::new(), "{count}");
        assert_unchecked(
            &report,
            &A2B,
            &["pdfa2:6.8-5"],
            Cause::Engine,
            "бомбы пакетов",
        );
        elapsed
    };
    let few = time(10);
    let many = time(100);
    println!("бомбы пакетов вложенных PDF: 10 — {few:?}, 100 — {many:?}");
    assert!(
        many < few * 15 + std::time::Duration::from_secs(1),
        "{few:?} → {many:?}"
    );
}

/// Проверка 7: обход достижимого, оборванный потолком шагов (`Engine`) или битым объектом
/// (`File`), — правила П2а обхода «не проверено» с этой причиной, а не тихий пропуск.
#[test]
fn cut_walk_is_unchecked() {
    let dicts: String = (0..200)
        .map(|index| format!("{} 0 R ", 7 + index))
        .collect();
    let mut extra = vec![
        format!("<< /Type /Filespec {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream("/Type /EmbeddedFile /Subtype /text#2Fplain", b"hello"),
    ];
    extra.extend((0..200).map(|_| b"<< /A 1 >>".to_vec()));
    let names = "/Names << /EmbeddedFiles << /Names [(a) 5 0 R] >> >> /AF [5 0 R]";
    let walk = |part: &'static Part| -> Vec<&'static str> {
        let (packet, _) = packet_and_claim(part);
        let lines = group(part, &["6.8-1", "6.8-2", "6.8-3", "6.8-4", "6.8-5"], &[]);
        if std::ptr::eq(part, &A1B) {
            group(part, &["6.1.11-1"], &[])
        } else {
            packet.into_iter().chain(lines).collect()
        }
    };
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let wide = file(
            Some(metadata(&claim(n, ""))),
            &format!("{names} /X [{dicts}]"),
            "",
            &extra,
            "",
        );
        let free = limited(&wide, part, u64::MAX, u64::MAX);
        assert_unchecked(&free, part, &[], Cause::Engine, "без потолка");
        let cut = limited(&wide, part, 100, u64::MAX);
        assert_unchecked(&cut, part, &walk(part), Cause::Engine, "потолок шагов");
        // Ключ без значения: файл открывается, объект 7 не разбирается.
        let mut broken_extra = extra.clone();
        broken_extra[2] = b"<< /A >>".to_vec();
        let broken = file(
            Some(metadata(&claim(n, ""))),
            &format!("{names} /X [{dicts}]"),
            "",
            &broken_extra,
            "",
        );
        let report = limited(&broken, part, u64::MAX, u64::MAX);
        assert_unchecked(&report, part, &walk(part), Cause::File, "битый объект");
    }
}

/// Т33: дерево `/EmbeddedFiles` глубже предела обхода — обход оборван: правила строки 48
/// и пакета (как в `cut_walk_is_unchecked`) «не проверено» (`Engine`), а не тихий пропуск
/// узла (спецификация с `/Type /Foo` в листе иначе не видна).
#[test]
fn deep_names_tree_is_unchecked() {
    let depth = 70;
    let mut extra = vec![
        format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
    ];
    extra.extend((0..depth).map(|level| format!("<< /Kids [{} 0 R] >>", 8 + level).into_bytes()));
    extra.push(b"<< /Names [(a) 5 0 R] >>".to_vec());
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let bytes = file(
            Some(metadata(&claim(n, ""))),
            "/Names << /EmbeddedFiles 7 0 R >>",
            "",
            &extra,
            "",
        );
        let rules: Vec<&str> = if std::ptr::eq(part, &A1B) {
            group(part, &["6.1.11-1"], &[])
        } else {
            let (packet, _) = packet_and_claim(part);
            let lines = group(part, &["6.8-1", "6.8-2", "6.8-3", "6.8-4", "6.8-5"], &[]);
            packet.into_iter().chain(lines).collect()
        };
        let report = limited(&bytes, part, u64::MAX, u64::MAX);
        assert_unchecked(&report, part, &rules, Cause::Engine, "глубокое дерево");
    }
}
