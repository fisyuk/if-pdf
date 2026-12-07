//! Правила П2б-1 (описания расширений XMP, строка 45) на синтетике (бриф S1-60 П2б-1,
//! проверки 1, 5, 7). Пакеты — без свойств схем XMP: только `pdfaid:*`,
//! `pdfaExtension:schemas` и описания своих схем, чтобы П2б-2 не менял итогов. Отношения:
//! - наш набор нарушенных правил П2б-1 = набору, ради которого случай построен (части 1–3);
//!   правила вне `DONE` скрипта таблицы не сравниваются (их находки механизм отбрасывает);
//! - «не проверено» по правилам П2б-1 — ровно у случаев с причиной, и по всем правилам;
//! - с veraPDF (`PDFE_VERAPDF`): наш вердикт по каждой паре «файл, правило П2б-1» = вердикту
//!   veraPDF, кроме пар Т-строк (`EXCEPTIONS`); «не проверено» не сравнивается. Итоги
//!   veraPDF по случаям-замерам печатаются (`--nocapture`) для `measurements.md`.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeSet;
use std::time::Instant;

use common::verapdf::verapdf_utc;
use common::{ID, metadata, packet, pdf};
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Cause, Level, Options, Part, Report, Status};
use ifpdf_model::Bytes;
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, check_bytes};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

/// Нарушенные правила частей 1, 2, 3 (хвосты id).
type Rules = [Vec<String>; 3];

/// Случай: имя, файл под каждую часть, нарушенные правила П2б-1 и причина «не проверено»
/// по частям.
struct Case {
    name: &'static str,
    files: [Vec<u8>; 3],
    rules: Rules,
    cause: [Option<Cause>; 3],
    /// «Не проверено» — только правила описаний (6.6.2.3.2, 6.6.2.3.3; ч.1 — 6.7.8): вид
    /// контейнера вне модели (откат 1), свойства решаются.
    descriptions_only: bool,
    /// «Не проверено» отдельных правил (хвост id, причина) по частям — сверх `cause`.
    unchecked: [Vec<(String, Cause)>; 3],
}

/// Правило описаний расширений (не правило свойств).
fn is_description(rule: &str) -> bool {
    let tail = tail(rule);
    ["6.6.2.3.2-", "6.6.2.3.3-", "6.7.8-"]
        .iter()
        .any(|clause| tail.starts_with(clause))
}

fn case(name: &'static str, build: impl Fn(u8) -> Vec<u8>, rules: Rules) -> Case {
    Case {
        name,
        files: [build(1), build(2), build(3)],
        rules,
        cause: [None; 3],
        descriptions_only: false,
        unchecked: [Vec::new(), Vec::new(), Vec::new()],
    }
}

/// «Не проверено» правил `rules` по причине `Engine` (откат 1 брифа).
fn engine(rules: Rules) -> [Vec<(String, Cause)>; 3] {
    rules.map(|part| part.into_iter().map(|rule| (rule, Cause::Engine)).collect())
}

fn none() -> Rules {
    [Vec::new(), Vec::new(), Vec::new()]
}

/// Правило поля с номером проверки `check` (ч.2/3 — 6.6.2.3.3; ч.1 — на 1 больше в 6.7.8).
fn field(check: u8) -> Rules {
    let two = vec![format!("6.6.2.3.3-{check}")];
    [vec![format!("6.7.8-{}", check + 1)], two.clone(), two]
}

/// Лишнее поле.
fn extra() -> Rules {
    let two = vec!["6.6.2.3.2-1".to_owned()];
    [vec!["6.7.8-1".to_owned()], two.clone(), two]
}

/// Контейнер.
fn container() -> Rules {
    let two = vec!["6.6.2.3.3-1".to_owned()];
    [vec!["6.7.8-2".to_owned()], two.clone(), two]
}

/// Объединение наборов правил.
fn join(sets: &[Rules]) -> Rules {
    let mut out = none();
    for set in sets {
        for (index, rules) in set.iter().enumerate() {
            out[index].extend(rules.iter().cloned());
        }
    }
    out
}

/// «Свойство описано»: 6.6.2.3.1-1 (ч.1 — 6.7.9-2).
fn described() -> Rules {
    let two = vec!["6.6.2.3.1-1".to_owned()];
    [vec!["6.7.9-2".to_owned()], two.clone(), two]
}

/// Пакет в UTF-8: 6.6.2.1-5 (ч.1 правила нет; Т38).
fn utf8() -> Rules {
    let two = vec!["6.6.2.1-5".to_owned()];
    [Vec::new(), two.clone(), two]
}

/// Правильность пакета (П2а): 6.6.2.1-4; ч.1 — 6.7.9-1.
fn shape_rule() -> Rules {
    let two = vec!["6.6.2.1-4".to_owned()];
    [vec!["6.7.9-1".to_owned()], two.clone(), two]
}

/// Тип значения: 6.6.2.3.1-2 (ч.1 — 6.7.9-3).
fn typed() -> Rules {
    let two = vec!["6.6.2.3.1-2".to_owned()];
    [vec!["6.7.9-3".to_owned()], two.clone(), two]
}

const RIGHTS: (&str, &str) = ("xmpRights", "http://ns.adobe.com/xap/1.0/rights/");
const TIFF: (&str, &str) = ("tiff", "http://ns.adobe.com/tiff/1.0/");
const XMP: (&str, &str) = ("xmp", "http://ns.adobe.com/xap/1.0/");
const MM: (&str, &str) = ("xmpMM", "http://ns.adobe.com/xap/1.0/mm/");
const TPG: (&str, &str) = ("xmpTPg", "http://ns.adobe.com/xap/1.0/t/pg/");
const EVENT: &str = "http://ns.adobe.com/xap/1.0/sType/ResourceEvent#";

/// `xmpTPg:MaxPageSize` (Dimensions) с пространством полей `uri`.
fn dimensions(uri: &str) -> String {
    format!(
        "<xmpTPg:MaxPageSize rdf:parseType=\"Resource\" xmlns:stDim=\"{uri}\">\
         <stDim:w>1</stDim:w><stDim:h>2</stDim:h><stDim:unit>inch</stDim:unit>\
         </xmpTPg:MaxPageSize>"
    )
}

/// `xmpTPg:Fonts` (Bag Font) с пространством полей `uri`.
fn fonts(uri: &str) -> String {
    format!(
        "<xmpTPg:Fonts xmlns:stFnt=\"{uri}\"><rdf:Bag><rdf:li rdf:parseType=\"Resource\">\
         <stFnt:fontName>F</stFnt:fontName><stFnt:composite>False</stFnt:composite>\
         </rdf:li></rdf:Bag></xmpTPg:Fonts>"
    )
}

/// Случай с предопределённым свойством `body` пространства `ns`: `wrong` — -2 во всех частях.
fn value_case(name: &'static str, ns: (&str, &str), body: &str, wrong: bool) -> Case {
    whole(name, props(ns, body), if wrong { typed() } else { none() })
}

/// Только ч.1.
fn only_one(rules: Rules) -> Rules {
    let [one, _, _] = rules;
    [one, Vec::new(), Vec::new()]
}

/// Пространство Dublin Core и описанное пространство `ex` годного описания.
const DC: (&str, &str) = ("dc", "http://purl.org/dc/elements/1.1/");
const EX: (&str, &str) = ("ex", "http://example.com/ns/ex/");

/// Свойство `ex:where` годного типа `Point` (поле `x` — `Text`).
const WHERE: &str = "<ex:where rdf:parseType=\"Resource\">\
    <point:x xmlns:point=\"http://example.com/ns/point#\">1</point:x></ex:where>";

/// `rdf:Description` со свойствами `body` пространства (префикс, URI).
fn props((prefix, uri): (&str, &str), body: &str) -> String {
    format!("<rdf:Description rdf:about=\"\" xmlns:{prefix}=\"{uri}\">{body}</rdf:Description>")
}

/// Только ч.2/3: описание вне пакета каталога (ч.1 — только пакет каталога, Т31).
fn pages(rules: Rules) -> Rules {
    let [_, two, three] = rules;
    [Vec::new(), two, three]
}

const NS: &str = "xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
    xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
    xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\" \
    xmlns:pdfaType=\"http://www.aiim.org/pdfa/ns/type#\" \
    xmlns:pdfaField=\"http://www.aiim.org/pdfa/ns/field#\"";

const FIELD: &str = "<rdf:li rdf:parseType=\"Resource\"><pdfaField:name>x</pdfaField:name>\
    <pdfaField:valueType>Text</pdfaField:valueType>\
    <pdfaField:description>Field x</pdfaField:description></rdf:li>";

const PROPERTY: &str = "<rdf:li rdf:parseType=\"Resource\">\
    <pdfaProperty:name>where</pdfaProperty:name>\
    <pdfaProperty:valueType>Point</pdfaProperty:valueType>\
    <pdfaProperty:category>external</pdfaProperty:category>\
    <pdfaProperty:description>Property where</pdfaProperty:description></rdf:li>";

/// Блок `pdfaType:field` типа `Point`.
fn type_fields() -> String {
    format!("<pdfaType:field><rdf:Seq>{FIELD}</rdf:Seq></pdfaType:field>")
}

/// Правка: свойство `where` описано типом `Dimensions` (предопределённым).
const DESCRIBED_DIMENSIONS: (&str, &str) = (
    "<pdfaProperty:valueType>Point</pdfaProperty:valueType>",
    "<pdfaProperty:valueType>Dimensions</pdfaProperty:valueType>",
);

/// Годное описание своего типа `Point`.
fn value_type() -> String {
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaType:type>Point</pdfaType:type>\
         <pdfaType:namespaceURI>http://example.com/ns/point#</pdfaType:namespaceURI>\
         <pdfaType:prefix>point</pdfaType:prefix>\
         <pdfaType:description>Type Point</pdfaType:description>\
         {}</rdf:li>",
        type_fields()
    )
}

/// Блок `pdfaSchema:property`.
fn property_block() -> String {
    format!("<pdfaSchema:property><rdf:Seq>{PROPERTY}</rdf:Seq></pdfaSchema:property>")
}

/// Блок `pdfaSchema:valueType`.
fn value_type_block() -> String {
    format!(
        "<pdfaSchema:valueType><rdf:Seq>{}</rdf:Seq></pdfaSchema:valueType>",
        value_type()
    )
}

/// Годное описание схемы `http://example.com/ns/ex/`.
fn schema() -> String {
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Example</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>\
         <pdfaSchema:prefix>ex</pdfaSchema:prefix>{}{}</rdf:li>",
        property_block(),
        value_type_block()
    )
}

/// `rdf:Description` с контейнером `pdfaExtension:schemas`, значение — `value`.
fn holder(value: &str) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" {NS}>\
         <pdfaExtension:schemas>{value}</pdfaExtension:schemas></rdf:Description>"
    )
}

/// Годный контейнер с одним описанием.
fn extension() -> String {
    holder(&format!("<rdf:Bag>{}</rdf:Bag>", schema()))
}

/// Случай: `pdfaProperty:valueType` свойства `where` — `written`.
fn property_type(name: &'static str, written: &str, rules: Rules) -> Case {
    ext(
        name,
        &[(
            "<pdfaProperty:valueType>Point</pdfaProperty:valueType>",
            &format!("<pdfaProperty:valueType>{written}</pdfaProperty:valueType>"),
        )],
        rules,
    )
}

/// Случай: `pdfaField:valueType` поля `x` типа `Point` — `written`.
fn field_type(name: &'static str, written: &str, rules: Rules) -> Case {
    ext(
        name,
        &[(
            "<pdfaField:valueType>Text</pdfaField:valueType>",
            &format!("<pdfaField:valueType>{written}</pdfaField:valueType>"),
        )],
        rules,
    )
}

/// Годное описание схемы `http://example.com/ns/other/` со своим типом `Other`.
fn other_schema() -> String {
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Other</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>http://example.com/ns/other/</pdfaSchema:namespaceURI>\
         <pdfaSchema:prefix>other</pdfaSchema:prefix>\
         <pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
         <pdfaProperty:name>p</pdfaProperty:name>\
         <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
         <pdfaProperty:category>external</pdfaProperty:category>\
         <pdfaProperty:description>Property p</pdfaProperty:description></rdf:li></rdf:Seq>\
         </pdfaSchema:property><pdfaSchema:valueType><rdf:Seq>{}</rdf:Seq>\
         </pdfaSchema:valueType></rdf:li>",
        value_type().replace("<pdfaType:type>Point<", "<pdfaType:type>Other<")
    )
}

/// Контейнер страницы: схема `ex` (или `page`, если `other`) со свойством типа `Point`, без
/// своих типов.
fn page_schema(other: bool) -> String {
    let mut schema = schema().replace(&value_type_block(), "");
    if other {
        schema = schema.replace("http://example.com/ns/ex/", "http://example.com/ns/page/");
    }
    format!("<rdf:Bag>{schema}</rdf:Bag>")
}

/// Годный контейнер с правками «подстрока → замена» (каждая подстрока — ровно один раз).
fn edited(edits: &[(&str, &str)]) -> String {
    let mut text = extension();
    for (from, to) in edits {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text = text.replacen(from, to, 1);
    }
    text
}

/// Заявка части `n` элементами, без `dc:format`.
fn claim(n: u8) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
         <pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>\
         </rdf:Description>"
    )
}

/// Пакет каталога части `n`: заявка и `body`.
fn catalog_packet(n: u8, body: &str) -> Vec<u8> {
    packet(&format!("{}\n{body}", claim(n)))
}

/// Каталог (1) с `/Metadata` 4 (поток `catalog`), `/Pages` (2), страница (3) с `/Metadata`
/// 5 (поток `page`, если есть).
fn build(catalog: Vec<u8>, page: Option<Vec<u8>>) -> Vec<u8> {
    let link = if page.is_some() {
        "/Metadata 5 0 R"
    } else {
        ""
    };
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] {link} >>").into_bytes(),
        catalog,
    ];
    objects.extend(page);
    pdf(&objects, ID)
}

/// Каталог (1) с `/Metadata` 4 (поток `catalog`), `/Pages` (2) с двумя страницами (3 и 6),
/// у страниц — `/Metadata` 5 (`first`) и 7 (`second`).
fn build_two(catalog: Vec<u8>, first: Vec<u8>, second: Vec<u8>) -> Vec<u8> {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata 5 0 R >>".to_vec(),
        catalog,
        first,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata 7 0 R >>".to_vec(),
        second,
    ];
    pdf(&objects, ID)
}

/// Файл части `n`: пакет каталога — заявка и `catalog`; пакет страницы — `page`.
fn file(n: u8, catalog: &str, page: Option<&str>) -> Vec<u8> {
    build(
        metadata(&catalog_packet(n, catalog)),
        page.map(|body| metadata(&packet(body))),
    )
}

/// Случай с правленым контейнером в пакете каталога.
fn ext(name: &'static str, edits: &[(&str, &str)], rules: Rules) -> Case {
    let body = edited(edits);
    case(name, move |n| file(n, &body, None), rules)
}

/// Случай с контейнером `body` в пакете каталога.
fn whole(name: &'static str, body: String, rules: Rules) -> Case {
    case(name, move |n| file(n, &body, None), rules)
}

/// Поток `/Metadata` с данными `data` и `/Filter /FlateDecode`, которые не распаковываются.
fn broken_flate() -> Vec<u8> {
    let data = b"not a zlib stream";
    let mut body = format!(
        "<< /Type /Metadata /Subtype /XML /Filter /FlateDecode /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// Преобразование байтов пакета UTF-8.
type Encode = fn(&[u8]) -> Vec<u8>;

/// Кодировки Т38 (распознавание без правила; вердикт veraPDF по 6.6.2.1-5 — замер для
/// П2б-2): имя и преобразование байтов пакета UTF-8.
fn encodings() -> Vec<(&'static str, Encode)> {
    fn utf16(bytes: &[u8], big: bool, mark: bool) -> Vec<u8> {
        let text = std::str::from_utf8(bytes).expect("UTF-8");
        let mut out = Vec::new();
        if mark {
            out.extend_from_slice(if big { &[0xFE, 0xFF] } else { &[0xFF, 0xFE] });
        }
        for unit in text.encode_utf16() {
            out.extend_from_slice(&if big {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }
        out
    }
    /// UCS-4 с порядком байтов `order` (индексы байтов big-endian; XML 1.0, прил. F.1).
    fn ucs4(bytes: &[u8], order: [usize; 4]) -> Vec<u8> {
        let text = std::str::from_utf8(bytes).expect("UTF-8");
        text.chars()
            .flat_map(|symbol| order.map(|at| u32::from(symbol).to_be_bytes()[at]))
            .collect()
    }
    fn declared(bytes: &[u8], name: &str) -> Vec<u8> {
        let mut out = format!("<?xml version=\"1.0\" encoding=\"{name}\"?>").into_bytes();
        out.extend_from_slice(bytes);
        out
    }
    vec![
        ("utf16be_mark", |b| utf16(b, true, true)),
        ("utf16le_mark", |b| utf16(b, false, true)),
        ("utf8_mark", |b| [&[0xEF, 0xBB, 0xBF][..], b].concat()),
        ("latin1_declared", |b| declared(b, "ISO-8859-1")),
        ("utf8_declared", |b| declared(b, "utf-8")),
        ("declared_after_xpacket", |b| {
            let text = std::str::from_utf8(b).expect("UTF-8");
            let (head, tail) = text.split_once("?>").expect("заголовок пакета");
            format!("{head}?><?xml version=\"1.0\" encoding=\"UTF-16\"?>{tail}").into_bytes()
        }),
        ("utf16be_bare", |b| utf16(b, true, false)),
        ("utf32be_bare", |b| {
            let text = std::str::from_utf8(b).expect("UTF-8");
            text.chars()
                .flat_map(|symbol| u32::from(symbol).to_be_bytes())
                .collect()
        }),
        ("ucs4_2143", |b| ucs4(b, [1, 0, 3, 2])),
        ("ucs4_3412", |b| ucs4(b, [2, 3, 0, 1])),
        ("latin1_bytes", |b| {
            let text = std::str::from_utf8(b).expect("UTF-8");
            let mut out = Vec::new();
            let marked = text.replacen("Type Point", "Type Point \u{e9}", 1);
            for symbol in marked.chars() {
                // Latin-1: U+00E9 — один байт E9; прочее в пакете — ASCII или U+FEFF
                // заголовка, который остаётся UTF-8.
                if symbol == '\u{e9}' {
                    out.push(0xE9);
                } else {
                    let mut buffer = [0; 4];
                    out.extend_from_slice(symbol.encode_utf8(&mut buffer).as_bytes());
                }
            }
            out
        }),
    ]
}

fn cases() -> Vec<Case> {
    let mut cases = vec![
        // Строка «описания, контейнер»: 6.6.2.3.2-1, 6.6.2.3.3-1; ч.1 — 6.7.8-1, -2.
        ext("good", &[], none()),
        ext(
            "container_prefix",
            &[
                (
                    "<pdfaExtension:schemas>",
                    "<pdfaext:schemas xmlns:pdfaext=\"http://www.aiim.org/pdfa/ns/extension/\">",
                ),
                ("</pdfaExtension:schemas>", "</pdfaext:schemas>"),
            ],
            container(),
        ),
        ext(
            "container_seq",
            &[
                (
                    "<pdfaExtension:schemas><rdf:Bag>",
                    "<pdfaExtension:schemas><rdf:Seq>",
                ),
                (
                    "</rdf:Bag></pdfaExtension:schemas>",
                    "</rdf:Seq></pdfaExtension:schemas>",
                ),
            ],
            container(),
        ),
        ext(
            "container_text_item",
            &[(
                "<pdfaExtension:schemas><rdf:Bag>",
                "<pdfaExtension:schemas><rdf:Bag><rdf:li>schema</rdf:li>",
            )],
            // Элемент не структура — контейнер и все поля таблицы схемы.
            join(&[container(), field(2), field(3), field(4), field(5)]),
        ),
        whole("container_simple", holder("schemas"), container()),
        ext(
            "extra_schema_field",
            &[(
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix>",
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:extra>e</pdfaSchema:extra>",
            )],
            extra(),
        ),
        ext(
            "extra_foreign_field",
            &[(
                "<pdfaProperty:description>Property where</pdfaProperty:description>",
                "<pdfaProperty:description>Property where</pdfaProperty:description>\
                 <ex:note xmlns:ex=\"http://example.com/ns/ex/\">n</ex:note>",
            )],
            extra(),
        ),
        ext(
            "extra_type_field",
            &[(
                "<pdfaType:prefix>point</pdfaType:prefix>",
                "<pdfaType:prefix>point</pdfaType:prefix><pdfaType:extra>e</pdfaType:extra>",
            )],
            extra(),
        ),
        ext(
            "extra_field_field",
            &[(
                "<pdfaField:description>Field x</pdfaField:description>",
                "<pdfaField:description>Field x</pdfaField:description>\
                 <pdfaField:extra>e</pdfaField:extra>",
            )],
            extra(),
        ),
        whole(
            "two_containers",
            format!("{}\n{}", extension(), extension()),
            none(),
        ),
        // Ч.1: описание по редакции ISO 19005-1 2005 года — `pdfaSchema` на верхнем уровне,
        // URI без `#`, без контейнера (Т39): не описание, правил П2б-1 нет; его свойства не
        // предопределены и не описаны — -1 (Т40) во всех частях.
        whole(
            "edition_2005",
            "<rdf:Description rdf:about=\"\" \
             xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema\" \
             xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property\">\
             <pdfaSchema:schema>Example</pdfaSchema:schema>\
             <pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>\
             <pdfaSchema:prefix>ex</pdfaSchema:prefix>\
             <pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
             <pdfaProperty:name>where</pdfaProperty:name>\
             <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
             <pdfaProperty:category>external</pdfaProperty:category>\
             <pdfaProperty:description>d</pdfaProperty:description></rdf:li></rdf:Seq>\
             </pdfaSchema:property></rdf:Description>"
                .to_owned(),
            described(),
        ),
        // «Свойство описано» (6.6.2.3.1-1; ч.1 — 6.7.9-2; Т40).
        whole(
            "property_dc_foo",
            props(DC, "<dc:foo>x</dc:foo>"),
            described(),
        ),
        whole(
            "property_unknown_namespace",
            props(("q", "http://example.com/ns/q/"), "<q:bar>x</q:bar>"),
            described(),
        ),
        whole(
            "property_described",
            format!("{}\n{}", extension(), props(EX, WHERE)),
            none(),
        ),
        case(
            "page_property_described_in_catalog",
            |n| file(n, &extension(), Some(&props(EX, WHERE))),
            none(),
        ),
        case(
            "page_property_other_namespace",
            |n| {
                file(
                    n,
                    &extension(),
                    Some(&props(
                        ("q", "http://example.com/ns/q/"),
                        "<q:where>x</q:where>",
                    )),
                )
            },
            pages(described()),
        ),
        // Тип значения (6.6.2.3.1-2; ч.1 — 6.7.9-3; Т41, A020).
        value_case(
            "value_boolean_lower",
            RIGHTS,
            "<xmpRights:Marked>true</xmpRights:Marked>",
            false,
        ),
        value_case(
            "value_integer_long",
            TIFF,
            &format!("<tiff:ImageWidth>{}</tiff:ImageWidth>", "1".repeat(40)),
            false,
        ),
        value_case(
            "value_date_no_tzd",
            XMP,
            "<xmp:CreateDate>2004-10-23T12:00:00</xmp:CreateDate>",
            false,
        ),
        value_case(
            "value_date_compact",
            XMP,
            "<xmp:CreateDate>20040101</xmp:CreateDate>",
            true,
        ),
        value_case(
            "value_rational_text",
            TIFF,
            "<tiff:XResolution>abc</tiff:XResolution>",
            false,
        ),
        value_case("value_mime_bare", DC, "<dc:format>pdf</dc:format>", true),
        value_case(
            "value_mime_params",
            DC,
            "<dc:format>application/pdf; x=y</dc:format>",
            false,
        ),
        value_case(
            "value_lang_alt_no_lang",
            DC,
            "<dc:title><rdf:Alt><rdf:li>x</rdf:li></rdf:Alt></dc:title>",
            true,
        ),
        value_case(
            "value_lang_alt_lang_on_alt",
            DC,
            "<dc:title><rdf:Alt xml:lang=\"x-default\"><rdf:li>x</rdf:li></rdf:Alt></dc:title>",
            true,
        ),
        // Квалифицированный массив: `bag Text` по `rdf:value` (ISO 16684-1, 7.8).
        value_case(
            "value_qualified_bag",
            DC,
            "<dc:subject rdf:parseType=\"Resource\">\
             <rdf:value><rdf:Bag><rdf:li>a</rdf:li></rdf:Bag></rdf:value>\
             <q:note xmlns:q=\"http://example.com/ns/q/\">n</q:note></dc:subject>",
            false,
        ),
        value_case(
            "value_qualified",
            DC,
            "<dc:format rdf:parseType=\"Resource\"><rdf:value>application/pdf</rdf:value>\
             <q:note xmlns:q=\"http://example.com/ns/q/\">n</q:note></dc:format>",
            false,
        ),
        // Свой тип `Point` — структура: простое значение и поле чужого пространства — -2.
        whole(
            "value_own_type_simple",
            format!("{}\n{}", extension(), props(EX, "<ex:where>1</ex:where>")),
            typed(),
        ),
        whole(
            "value_own_type_foreign_field",
            format!(
                "{}\n{}",
                extension(),
                props(
                    EX,
                    "<ex:where rdf:parseType=\"Resource\">\
                     <q:x xmlns:q=\"http://example.com/ns/q/\">1</q:x></ex:where>"
                )
            ),
            typed(),
        ),
        // Т41, откат 1: `xml:lang` только на элементе свойства — модель его не видит, -2 по
        // свойству «не проверено» (`Engine`).
        Case {
            unchecked: engine(typed()),
            ..value_case(
                "value_lang_alt_lang_on_property",
                DC,
                "<dc:title xml:lang=\"x-default\"><rdf:Alt><rdf:li>x</rdf:li></rdf:Alt>\
                 </dc:title>",
                false,
            )
        },
        // `stEvt:changed` — поле вне ResourceEvent (XMP 2004, с. 65; 2005, с. 79).
        value_case(
            "value_event_changed",
            MM,
            &format!(
                "<xmpMM:History xmlns:stEvt=\"{EVENT}\"><rdf:Seq>\
                 <rdf:li rdf:parseType=\"Resource\"><stEvt:action>saved</stEvt:action>\
                 <stEvt:changed>/</stEvt:changed></rdf:li></rdf:Seq></xmpMM:History>"
            ),
            true,
        ),
        // URI Dimensions (Т17): напечатанный `http:ns.` — ч.1 по тексту 2004 и TN 0008; ч.2/3
        // — только `http://`.
        whole(
            "value_dimensions_printed_uri",
            props(
                TPG,
                &dimensions("http:ns.adobe.com/xap/1.0/sType/Dimensions#"),
            ),
            pages(typed()),
        ),
        whole(
            "value_dimensions_uri",
            props(
                TPG,
                &dimensions("http://ns.adobe.com/xap/1.0/sType/Dimensions#"),
            ),
            none(),
        ),
        // URI Font (Т17, только 2005): оба написания; ч.1 — свойства `xmpTPg:Fonts` нет (-1).
        whole(
            "value_font_printed_uri",
            props(TPG, &fonts("http:ns.adobe.com/xap/1.0/sType/Font#")),
            only_one(described()),
        ),
        whole(
            "value_font_uri",
            props(TPG, &fonts("http://ns.adobe.com/xap/1.0/sType/Font#")),
            only_one(described()),
        ),
        // Поля Flash не в `exif`: ч.1 — пространство полей текст 2004 не называет (Т17).
        whole(
            "value_flash_foreign_field",
            props(
                ("exif", "http://ns.adobe.com/exif/1.0/"),
                "<exif:Flash rdf:parseType=\"Resource\" xmlns:q=\"http://example.com/ns/q/\">\
                 <q:Fired>True</q:Fired></exif:Flash>",
            ),
            pages(typed()),
        ),
        // Свой тип без полей — простое значение (Т41).
        whole(
            "value_own_type_no_fields_simple",
            format!(
                "{}\n{}",
                edited(&[(&type_fields(), "")]),
                props(EX, "<ex:where>1</ex:where>")
            ),
            none(),
        ),
        whole(
            "value_own_type_no_fields_struct",
            format!("{}\n{}", edited(&[(&type_fields(), "")]), props(EX, WHERE)),
            typed(),
        ),
        // Описанное свойство с предопределённым типом: тип — из текста (Dimensions).
        whole(
            "value_described_dimensions",
            format!(
                "{}\n{}",
                edited(&[DESCRIBED_DIMENSIONS]),
                props(
                    EX,
                    "<ex:where rdf:parseType=\"Resource\" \
                     xmlns:stDim=\"http://ns.adobe.com/xap/1.0/sType/Dimensions#\">\
                     <stDim:w>1</stDim:w></ex:where>"
                )
            ),
            none(),
        ),
        whole(
            "value_described_dimensions_wrong",
            format!("{}\n{}", edited(&[DESCRIBED_DIMENSIONS]), props(EX, WHERE)),
            typed(),
        ),
        // Цикл своих типов: поле `x` типа `Point` — типа `Point`; рекурсия — по значению.
        whole(
            "value_own_type_cycle",
            format!(
                "{}\n{}",
                edited(&[(
                    "<pdfaField:valueType>Text</pdfaField:valueType>",
                    "<pdfaField:valueType>Point</pdfaField:valueType>",
                )]),
                props(
                    EX,
                    "<ex:where rdf:parseType=\"Resource\">\
                     <point:x rdf:parseType=\"Resource\" xmlns:point=\"http://example.com/ns/point#\">\
                     <point:x>1</point:x></point:x></ex:where>"
                )
            ),
            typed(),
        ),
        // `rdf:datatype` у одного свойства (откат 1): по нему -2 «не проверено», соседнее
        // неверное — нарушение.
        Case {
            unchecked: engine(typed()),
            ..value_case(
                "value_datatype_and_wrong_neighbour",
                XMP,
                "<xmp:CreatorTool rdf:datatype=\"http://www.w3.org/2001/XMLSchema#string\">x\
                 </xmp:CreatorTool><xmp:CreateDate>abc</xmp:CreateDate>",
                true,
            )
        },
        // «Ложные друзья» TN 0008: `pdf:Trapped` нет ни в одном тексте; `xmp:Label` — только
        // 2005; `xmpMM:InstanceID` — ISO 19005 (ч.1 — Cor.2, 6.7.2) и 2005.
        whole(
            "property_pdf_trapped",
            props(
                ("pdf", "http://ns.adobe.com/pdf/1.3/"),
                "<pdf:Trapped>False</pdf:Trapped>",
            ),
            described(),
        ),
        whole(
            "property_xmp_label",
            props(
                ("xmp", "http://ns.adobe.com/xap/1.0/"),
                "<xmp:Label>x</xmp:Label>",
            ),
            only_one(described()),
        ),
        whole(
            "property_mm_instance",
            props(
                ("xmpMM", "http://ns.adobe.com/xap/1.0/mm/"),
                "<xmpMM:InstanceID>uuid:1</xmpMM:InstanceID>",
            ),
            none(),
        ),
        whole(
            "property_dm_album",
            props(
                ("xmpDM", "http://ns.adobe.com/xmp/1.0/DynamicMedia/"),
                "<xmpDM:album>x</xmpDM:album>",
            ),
            only_one(described()),
        ),
        // `exif:MakerNote` — в 2004 (с. 51), в 2005 его нет.
        whole(
            "property_exif_maker_note",
            props(
                ("exif", "http://ns.adobe.com/exif/1.0/"),
                "<exif:MakerNote>x</exif:MakerNote>",
            ),
            pages(described()),
        ),
        // Строка «поля pdfaSchema»: 6.6.2.3.3-2…-6; ч.1 — 6.7.8-3…-7.
        ext(
            "no_schema",
            &[("<pdfaSchema:schema>Example</pdfaSchema:schema>", "")],
            field(2),
        ),
        ext(
            "no_schema_namespace",
            &[(
                "<pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>",
                "",
            )],
            join(&[field(3), field(8)]),
        ),
        ext(
            "no_schema_prefix",
            &[("<pdfaSchema:prefix>ex</pdfaSchema:prefix>", "")],
            field(4),
        ),
        ext("no_schema_property", &[(&property_block(), "")], field(5)),
        // Нет `pdfaSchema:valueType` — не нарушение до П2б-2 (Т39).
        // Своих типов нет — `Point` свойства `where` не определён (-8).
        ext(
            "no_schema_value_type",
            &[(&value_type_block(), "")],
            field(8),
        ),
        ext(
            "schema_foreign_prefix",
            &[(
                "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                "<s:schema xmlns:s=\"http://www.aiim.org/pdfa/ns/schema#\">Example</s:schema>",
            )],
            field(2),
        ),
        // `rdf:resource` — простое значение (ISO 16684-1, 7.5; Т39).
        ext(
            "schema_resource",
            &[(
                "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                "<pdfaSchema:schema rdf:resource=\"http://example.com/schema\"/>",
            )],
            none(),
        ),
        // Квалифицированное простое значение — `rdf:value` (ISO 16684-1, 7.8).
        ext(
            "schema_qualified",
            &[(
                "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                "<pdfaSchema:schema rdf:parseType=\"Resource\"><rdf:value>Example</rdf:value>\
                 <q:note xmlns:q=\"http://example.com/ns/q/\">n</q:note></pdfaSchema:schema>",
            )],
            none(),
        ),
        ext(
            "schema_namespace_struct",
            &[(
                "<pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>",
                "<pdfaSchema:namespaceURI rdf:parseType=\"Resource\">\
                 <q:uri xmlns:q=\"http://example.com/ns/q/\">u</q:uri></pdfaSchema:namespaceURI>",
            )],
            join(&[field(3), field(8)]),
        ),
        ext(
            "schema_prefix_repeated",
            &[(
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix>",
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:prefix>ex</pdfaSchema:prefix>",
            )],
            field(4),
        ),
        ext(
            "property_bag",
            &[
                (
                    "<pdfaSchema:property><rdf:Seq>",
                    "<pdfaSchema:property><rdf:Bag>",
                ),
                (
                    "</rdf:Seq></pdfaSchema:property>",
                    "</rdf:Bag></pdfaSchema:property>",
                ),
            ],
            field(5),
        ),
        ext(
            "property_text_item",
            &[(
                "<pdfaSchema:property><rdf:Seq>",
                "<pdfaSchema:property><rdf:Seq><rdf:li>p</rdf:li>",
            )],
            join(&[field(5), field(7), field(8), field(9), field(10)]),
        ),
        ext(
            "value_type_bag",
            &[
                (
                    "<pdfaSchema:valueType><rdf:Seq>",
                    "<pdfaSchema:valueType><rdf:Bag>",
                ),
                (
                    "</rdf:Seq></pdfaSchema:valueType>",
                    "</rdf:Bag></pdfaSchema:valueType>",
                ),
            ],
            field(6),
        ),
        // Описания — из всех повторов `pdfaExtension:schemas` (Т39).
        whole(
            "second_container_no_schema",
            format!(
                "{}\n{}",
                extension(),
                edited(&[("<pdfaSchema:schema>Example</pdfaSchema:schema>", "")])
            ),
            field(2),
        ),
        // Строка «поля pdfaProperty»: 6.6.2.3.3-7, -9, -10; ч.1 — 6.7.8-8, -10, -11.
        ext(
            "no_property_name",
            &[("<pdfaProperty:name>where</pdfaProperty:name>", "")],
            field(7),
        ),
        ext(
            "property_name_prefix",
            &[(
                "<pdfaProperty:name>where</pdfaProperty:name>",
                "<pp:name xmlns:pp=\"http://www.aiim.org/pdfa/ns/property#\">where</pp:name>",
            )],
            field(7),
        ),
        ext(
            "no_category",
            &[(
                "<pdfaProperty:category>external</pdfaProperty:category>",
                "",
            )],
            field(9),
        ),
        ext(
            "category_capital",
            &[(
                "<pdfaProperty:category>external</pdfaProperty:category>",
                "<pdfaProperty:category>Internal</pdfaProperty:category>",
            )],
            field(9),
        ),
        ext(
            "category_other",
            &[(
                "<pdfaProperty:category>external</pdfaProperty:category>",
                "<pdfaProperty:category>both</pdfaProperty:category>",
            )],
            field(9),
        ),
        ext(
            "no_property_description",
            &[(
                "<pdfaProperty:description>Property where</pdfaProperty:description>",
                "",
            )],
            field(10),
        ),
        // Строка «поля pdfaType»: 6.6.2.3.3-11…-15; ч.1 — 6.7.8-12…-16.
        ext(
            "no_type",
            &[("<pdfaType:type>Point</pdfaType:type>", "")],
            join(&[field(11), field(8)]),
        ),
        ext(
            "no_type_namespace",
            &[(
                "<pdfaType:namespaceURI>http://example.com/ns/point#</pdfaType:namespaceURI>",
                "",
            )],
            field(12),
        ),
        ext(
            "no_type_prefix",
            &[("<pdfaType:prefix>point</pdfaType:prefix>", "")],
            field(13),
        ),
        ext(
            "no_type_description",
            &[(
                "<pdfaType:description>Type Point</pdfaType:description>",
                "",
            )],
            field(14),
        ),
        ext(
            "no_type_field",
            &[(
                &format!("<pdfaType:field><rdf:Seq>{FIELD}</rdf:Seq></pdfaType:field>"),
                "",
            )],
            // A029 (TN 0010; Т39): нет `pdfaType:field` — пустой массив, не нарушение.
            none(),
        ),
        // «`valueType` определён» (6.6.2.3.3-8, -17; ч.1 — 6.7.8-9, -18; Т39): запись
        // без учёта регистра, слова через один пробел, рекурсивно.
        property_type("property_type_bag_text", "bag Text", none()),
        property_type("property_type_bag_text_upper", "Bag Text", none()),
        property_type("property_type_two_spaces", "bag  Text", field(8)),
        property_type(
            "property_type_closed_choice",
            "closed choice of text",
            none(),
        ),
        property_type("property_type_bare_seq", "Seq", none()),
        // `String` — имя вида `undefined` текста 2005 (Т17), в 2004 его нет.
        property_type("property_type_string", "String", field(8)),
        // `Thumbnail` — структура и 2004, и 2005; `Colorant` — только 2005.
        property_type("property_type_thumbnail", "Thumbnail", none()),
        property_type(
            "property_type_colorant",
            "Colorant",
            [vec!["6.7.8-9".to_owned()], Vec::new(), Vec::new()],
        ),
        field_type("field_type_two_spaces", "bag  Text", field(17)),
        field_type("field_type_unknown", "Nonesuch", field(17)),
        field_type("field_type_own", "Point", none()),
        field_type("field_type_empty", "", field(17)),
        // Тип другой схемы (другого `pdfaSchema:namespaceURI`) — не определён.
        ext(
            "property_type_other_schema",
            &[
                (
                    "<pdfaProperty:valueType>Point</pdfaProperty:valueType>",
                    "<pdfaProperty:valueType>Other</pdfaProperty:valueType>",
                ),
                (
                    "</rdf:Bag></pdfaExtension:schemas>",
                    &format!("{}</rdf:Bag></pdfaExtension:schemas>", other_schema()),
                ),
            ],
            field(8),
        ),
        // Свой тип из каталожного описания той же схемы — для свойства страницы (ч.2/3).
        case(
            "page_type_from_catalog",
            |n| file(n, &extension(), Some(&holder(&page_schema(false)))),
            none(),
        ),
        case(
            "page_type_other_uri",
            |n| file(n, &extension(), Some(&holder(&page_schema(true)))),
            pages(field(8)),
        ),
        // A029: поля экземпляров ValueType и Field не пусты — нарушение правила поля.
        ext(
            "empty_type_namespace",
            &[(
                "<pdfaType:namespaceURI>http://example.com/ns/point#</pdfaType:namespaceURI>",
                "<pdfaType:namespaceURI></pdfaType:namespaceURI>",
            )],
            field(12),
        ),
        ext(
            "empty_type_prefix",
            &[(
                "<pdfaType:prefix>point</pdfaType:prefix>",
                "<pdfaType:prefix></pdfaType:prefix>",
            )],
            field(13),
        ),
        ext(
            "empty_type_description",
            &[(
                "<pdfaType:description>Type Point</pdfaType:description>",
                "<pdfaType:description/>",
            )],
            field(14),
        ),
        ext(
            "empty_field_name",
            &[(
                "<pdfaField:name>x</pdfaField:name>",
                "<pdfaField:name></pdfaField:name>",
            )],
            field(16),
        ),
        ext(
            "empty_field_description",
            &[(
                "<pdfaField:description>Field x</pdfaField:description>",
                "<pdfaField:description></pdfaField:description>",
            )],
            field(18),
        ),
        ext(
            "type_field_bag",
            &[
                ("<pdfaType:field><rdf:Seq>", "<pdfaType:field><rdf:Bag>"),
                ("</rdf:Seq></pdfaType:field>", "</rdf:Bag></pdfaType:field>"),
            ],
            field(15),
        ),
        // Строка «поля pdfaField»: 6.6.2.3.3-16, -18; ч.1 — 6.7.8-17, -19.
        ext(
            "no_field_name",
            &[("<pdfaField:name>x</pdfaField:name>", "")],
            field(16),
        ),
        ext(
            "field_name_struct",
            &[(
                "<pdfaField:name>x</pdfaField:name>",
                "<pdfaField:name rdf:parseType=\"Resource\">\
                 <q:n xmlns:q=\"http://example.com/ns/q/\">x</q:n></pdfaField:name>",
            )],
            field(16),
        ),
        ext(
            "no_field_description",
            &[("<pdfaField:description>Field x</pdfaField:description>", "")],
            field(18),
        ),
        ext(
            "field_description_prefix",
            &[(
                "<pdfaField:description>Field x</pdfaField:description>",
                "<fd:description xmlns:fd=\"http://www.aiim.org/pdfa/ns/field#\">Field x\
                 </fd:description>",
            )],
            field(18),
        ),
    ];
    // Место (Т31): ч.2/3 — каждый поток метаданных, ч.1 — только пакет каталога.
    let broken = edited(&[(
        "<pdfaSchema:prefix>ex</pdfaSchema:prefix>",
        "<pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:extra>e</pdfaSchema:extra>",
    )]);
    let good = extension();
    {
        let good = good.clone();
        cases.push(case(
            "page_only_good",
            move |n| file(n, "", Some(&good)),
            none(),
        ));
    }
    {
        let broken = broken.clone();
        cases.push(case(
            "page_only_broken",
            move |n| file(n, "", Some(&broken)),
            pages(extra()),
        ));
    }
    {
        let (good, broken) = (good.clone(), broken.clone());
        cases.push(case(
            "both_page_broken",
            move |n| file(n, &good, Some(&broken)),
            pages(extra()),
        ));
    }
    {
        let (good, broken) = (good.clone(), broken.clone());
        cases.push(case(
            "both_catalog_broken",
            move |n| file(n, &broken, Some(&good)),
            extra(),
        ));
    }
    {
        let broken = broken.clone();
        cases.push(Case {
            cause: [Some(Cause::File); 3],
            ..case(
                "catalog_filter_error_page_broken",
                move |_| build(broken_flate(), Some(metadata(&packet(&broken)))),
                pages(extra()),
            )
        });
    }
    // Т40: описание из другого потока страницы не действует — ч.2/3 -1; ч.1 — только пакет
    // каталога (Т31).
    {
        let good = good.clone();
        cases.push(case(
            "page_property_described_in_other_page",
            move |n| {
                build_two(
                    metadata(&catalog_packet(n, "")),
                    metadata(&packet(&good)),
                    metadata(&packet(&props(EX, WHERE))),
                )
            },
            pages(described()),
        ));
    }
    // Т40: пакет каталога не прочитан (ошибка фильтра) — свойство страницы без описания не
    // решается (`File`, как все правила П2б при битом каталоге).
    cases.push(Case {
        cause: [Some(Cause::File); 3],
        ..case(
            "catalog_filter_error_page_property",
            |_| build(broken_flate(), Some(metadata(&packet(&props(EX, WHERE))))),
            none(),
        )
    });
    // Т39, бриф п. 4: каталог не прочитан, своё описание страницы называет тип `Point`, которого
    // в пакете страницы нет — -8 не нарушено, «не проверено» (`File`): тип мог быть в каталоге.
    cases.push(Case {
        cause: [Some(Cause::File); 3],
        ..case(
            "catalog_filter_error_page_type",
            |_| {
                build(
                    broken_flate(),
                    Some(metadata(&packet(&holder(&page_schema(false))))),
                )
            },
            none(),
        )
    });
    // Откат 1 брифа: вид значения вне модели `ifpdf-xmp` — правила описаний «не проверено»;
    // признак — `parseType` не `Resource` или `datatype` (бриф, откат 1).
    for (name, attribute) in [
        ("unmodelled_literal", "rdf:parseType=\"Literal\""),
        (
            "unmodelled_datatype",
            "rdf:datatype=\"http://www.w3.org/2001/XMLSchema#string\"",
        ),
    ] {
        cases.push(Case {
            cause: [Some(Cause::Engine); 3],
            descriptions_only: true,
            ..ext(
                name,
                &[(
                    "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                    &format!("<pdfaSchema:schema {attribute}>Example</pdfaSchema:schema>"),
                )],
                none(),
            )
        });
    }
    // Т38: кодировка пакета (6.6.2.1-5, только ч.2/3) в потоке каталога и страницы. Пакет,
    // который `shape` не читает (UTF-16 и UTF-32 без метки), — прочие правила П2б «не
    // проверено» (`Engine`), -5 решается по байтам.
    for (name, encode) in encodings() {
        let unread = matches!(name, "utf16be_bare" | "utf32be_bare");
        let rules = match name {
            "utf16be_mark" | "utf16le_mark" | "latin1_declared" | "utf16be_bare"
            | "utf32be_bare" => utf8(),
            // `shape` читает их как UTF-8: ещё и -4 (правило П2а, здесь не сравнивается).
            "ucs4_2143" | "ucs4_3412" => join(&[utf8(), pages(shape_rule())]),
            _ => none(),
        };
        let engine_but_utf8 = || -> [Vec<(String, Cause)>; 3] {
            PARTS.map(|part| {
                p2b_rules(part)
                    .into_iter()
                    .map(tail)
                    .filter(|rule| *rule != "6.6.2.1-5")
                    .map(|rule| (rule.to_owned(), Cause::Engine))
                    .collect()
            })
        };
        let catalog_name: &'static str = Box::leak(format!("encoding_catalog_{name}").into());
        let page_name: &'static str = Box::leak(format!("encoding_page_{name}").into());
        let body = good.clone();
        let unchecked = if unread {
            engine_but_utf8()
        } else {
            [Vec::new(), Vec::new(), Vec::new()]
        };
        cases.push(Case {
            unchecked: unchecked.clone(),
            ..case(
                catalog_name,
                move |n| build(metadata(&encode(&catalog_packet(n, &body))), None),
                rules.clone(),
            )
        });
        let body = good.clone();
        let [_, two, three] = unchecked;
        cases.push(Case {
            unchecked: [Vec::new(), two, three],
            ..case(
                page_name,
                move |n| {
                    build(
                        metadata(&catalog_packet(n, "")),
                        Some(metadata(&encode(&packet(&body)))),
                    )
                },
                rules,
            )
        });
    }
    cases
}

/// Правила П2б-1 и П2б-2 части со статусом `Checked` (id в `DONE` скрипта таблицы).
fn p2b_rules(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| {
            matches!(entry.landing, "P2b-1" | "P2b-2") && entry.rule.status == Status::Checked
        })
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

/// Наши нарушенные правила П2б-1 (хвосты id).
fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = p2b_rules(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .map(|finding| tail(finding.rule).to_owned())
        .collect()
}

/// Объявленные правила случая среди проверяемых (`Checked`).
fn declared(case: &Case, index: usize) -> BTreeSet<String> {
    let rules: Vec<&str> = p2b_rules(PARTS[index]).into_iter().map(tail).collect();
    case.rules[index]
        .iter()
        .filter(|rule| rules.contains(&rule.as_str()))
        .cloned()
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let declared = declared(&case, index);
            let found = ours(&report, part);
            if found != declared {
                wrong.push(format!(
                    "{} по {}: {found:?} вместо {declared:?}",
                    case.name, part.name
                ));
            }
            let rules = p2b_rules(part);
            let unchecked: BTreeSet<(&str, Cause)> = report
                .unchecked
                .iter()
                .filter(|item| rules.contains(&item.rule))
                .map(|item| (item.rule, item.cause))
                .collect();
            let mut expected: BTreeSet<(&str, Cause)> = match case.cause[index] {
                Some(cause) => rules
                    .iter()
                    .filter(|rule| !case.descriptions_only || is_description(rule))
                    .map(|rule| (*rule, cause))
                    .collect(),
                None => BTreeSet::new(),
            };
            expected.extend(case.unchecked[index].iter().filter_map(|(item, cause)| {
                rules
                    .iter()
                    .find(|rule| tail(rule) == item)
                    .map(|rule| (*rule, *cause))
            }));
            if unchecked != expected {
                wrong.push(format!(
                    "{} по {}: не проверено {unchecked:?} вместо {expected:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Порядки UCS-4 2143 и 3412 (Т38): нарушены -5 и правильность пакета П2а (-4; ч.1 — 6.7.9-1
/// у пакета каталога) — все правила цели, не только П2б.
#[test]
fn ucs4_orders_violate_encoding_and_shape() {
    let cases = cases();
    let ucs4: Vec<&Case> = cases
        .iter()
        .filter(|case| case.name.contains("ucs4"))
        .collect();
    assert_eq!(ucs4.len(), 4);
    for case in ucs4 {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let found: BTreeSet<&str> = report
                .findings
                .iter()
                .filter(|finding| finding.level == Level::Error)
                .map(|finding| tail(finding.rule))
                .collect();
            for rule in &case.rules[index] {
                assert!(
                    found.contains(rule.as_str()),
                    "{} {}: нет {rule}",
                    case.name,
                    part.name
                );
            }
        }
    }
}

#[test]
fn every_p2b_rule_has_a_violating_case() {
    let cases = cases();
    for (index, part) in PARTS.into_iter().enumerate() {
        // 51 правило П2б-1 — по 17 на часть (`design.md`, «П2б-1 — без внешних текстов»);
        // П2б-2 — по мере `DONE`.
        let p2b1 = RULES
            .iter()
            .filter(|entry| entry.landing == "P2b-1" && entry.rule.clause(part).is_some())
            .count();
        assert_eq!(p2b1, 17, "{}", part.name);
        for rule in p2b_rules(part) {
            let covered = cases
                .iter()
                .any(|case| case.rules[index].iter().any(|item| item == tail(rule)));
            assert!(covered, "у {rule} нет случая");
        }
    }
}

/// Пары Т-строк «строже, по стандарту»: (случай, часть, правило, основание).
fn exceptions() -> Vec<(&'static str, u8, String, &'static str)> {
    let list: Vec<(&str, Rules, &str)> = vec![
        // Все поля таблиц обязательны: ISO 19005-2, 6.6.2.3.2; ч.1 — ISO 19005-1 Cor.2, 6.7.8
        // (вопреки «Optional» Cor.1, табл. 3, 5 — Т39), кроме `pdfaSchema:valueType` и
        // `pdfaType:field` (A029). veraPDF 1.30.4 не требует `pdfaSchema:property`.
        ("no_schema_property", field(5), "Т39, обязательность"),
        // Поля экземпляров ValueType и Field «present and not empty» (TN 0010, A029; Т39);
        // veraPDF 1.30.4 пустое значение не отвергает.
        ("empty_type_namespace", field(12), "Т39, A029 непустота"),
        ("empty_type_prefix", field(13), "Т39, A029 непустота"),
        ("empty_type_description", field(14), "Т39, A029 непустота"),
        ("empty_field_name", field(16), "Т39, A029 непустота"),
        ("empty_field_description", field(18), "Т39, A029 непустота"),
        // Пустой `pdfaField:valueType` — A029 и «тип не определён»; veraPDF 1.30.4 -17 не даёт.
        ("field_type_empty", field(17), "Т39, A029 непустота"),
        // «Та же схема» — по `pdfaSchema:namespaceURI` (Т39); он не простое значение — своих
        // типов у схемы нет, -8. veraPDF 1.30.4 -8 не даёт.
        (
            "schema_namespace_struct",
            field(8),
            "Т39, та же схема — по namespaceURI",
        ),
        // Тип без `pdfaType:namespaceURI` определён: дефект описания — своё правило (-12;
        // Т39, Т40). veraPDF 1.30.4 даёт ещё и -8 — «мягче, по стандарту».
        (
            "no_type_namespace",
            field(8),
            "Т39, тип с дефектом определён",
        ),
        // Т41: у непредопределённого и неописанного свойства -2 нет (только -1); veraPDF
        // 1.30.4 к каждому -1 даёт и -2.
        ("edition_2005", typed(), "Т41, -2 без типа"),
        ("property_dc_foo", typed(), "Т41, -2 без типа"),
        ("property_unknown_namespace", typed(), "Т41, -2 без типа"),
        ("property_pdf_trapped", typed(), "Т41, -2 без типа"),
        ("property_xmp_label", only_one(typed()), "Т41, -2 без типа"),
        ("property_dm_album", only_one(typed()), "Т41, -2 без типа"),
        (
            "page_property_other_namespace",
            pages(typed()),
            "Т41, -2 без типа",
        ),
        (
            "property_exif_maker_note",
            pages(typed()),
            "Т41, -2 без типа",
        ),
        (
            "page_property_described_in_other_page",
            pages(typed()),
            "Т41, -2 без типа",
        ),
        (
            "value_font_printed_uri",
            only_one(typed()),
            "Т41, -2 без типа",
        ),
        ("value_font_uri", only_one(typed()), "Т41, -2 без типа"),
        // Т17: ч.1 — напечатанный URI Dimensions (TN 0008) и поля EXIF без пространства;
        // ч.2/3 — оба написания URI Font. veraPDF 1.30.4 отвергает все три.
        (
            "value_dimensions_printed_uri",
            only_one(typed()),
            "Т17, URI Dimensions ч.1",
        ),
        (
            "value_flash_foreign_field",
            only_one(typed()),
            "Т17, поля EXIF ч.1",
        ),
        ("value_font_printed_uri", pages(typed()), "Т17, URI Font"),
        // Т38: объявленная `ISO-8859-1` при байтах ASCII — -5 у нас, не у veraPDF 1.30.4;
        // `<?xml … encoding="UTF-16"?>` после `<?xpacket` — не объявление, -5 только у veraPDF.
        (
            "encoding_catalog_latin1_declared",
            utf8(),
            "Т38, объявлена не UTF-8",
        ),
        (
            "encoding_page_latin1_declared",
            utf8(),
            "Т38, объявлена не UTF-8",
        ),
        (
            "encoding_catalog_declared_after_xpacket",
            utf8(),
            "Т38, объявление не с начала",
        ),
        (
            "encoding_page_declared_after_xpacket",
            utf8(),
            "Т38, объявление не с начала",
        ),
        // Т38: пакет в UTF-8, который veraPDF 1.30.4 не разбирает (повтор свойства или поля,
        // `rdf:parseType="Literal"`), он отвергает и по -5.
        ("two_containers", utf8(), "Т38, -5 по байтам"),
        ("schema_prefix_repeated", utf8(), "Т38, -5 по байтам"),
        ("second_container_no_schema", utf8(), "Т38, -5 по байтам"),
        ("unmodelled_literal", utf8(), "Т38, -5 по байтам"),
        // Т41: `Boolean` без учёта регистра (XMP: «should be spelled exactly»), хвост
        // `MIMEType` после `;` не проверяется (RFC 2046); veraPDF 1.30.4 отвергает оба.
        (
            "value_boolean_lower",
            typed(),
            "Т41, Boolean без учёта регистра",
        ),
        ("value_mime_params", typed(), "Т41, MIMEType с параметрами"),
        // Т41, «Date: месяц и день veraPDF 1.30.4 не проверяет»: и `20040101` проходит.
        ("value_date_compact", typed(), "Т41, запись Date"),
        (
            "container_text_item",
            join(&[container(), field(5)]),
            "Т39, контейнер и обязательность",
        ),
        // `Seq Property` — `rdf:Seq` из структур; veraPDF проверяет только вид массива.
        ("property_text_item", field(5), "Т39, Seq из структур"),
        // Повтор поля структуры — нарушение правила поля; veraPDF пакет с повтором не разбирает
        // (6.6.2.1-4, ч.1 — 6.7.9-1) и описаний не проверяет.
        ("schema_prefix_repeated", field(4), "Т39, повтор поля"),
        // Описания — из всех повторов контейнера; veraPDF такой пакет не разбирает (как выше).
        (
            "second_container_no_schema",
            field(2),
            "Т39, повтор контейнера",
        ),
    ];
    let mut out = Vec::new();
    for (name, rules, basis) in list {
        for (index, part) in rules.into_iter().enumerate() {
            for rule in part {
                out.push((name, u8::try_from(index + 1).unwrap(), rule, basis));
            }
        }
    }
    out
}

/// Пункты, итог veraPDF по которым печатается для `measurements.md`.
const MEASURED: [&str; 6] = [
    "6.6.2.1",
    "6.6.2.3.1",
    "6.6.2.3.2",
    "6.6.2.3.3",
    "6.7.8",
    "6.7.9",
];

#[test]
fn verapdf_agrees_on_p2b_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p2b-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let exceptions = exceptions();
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
            let measured: Vec<String> = match outcome {
                Outcome::Validated { rules, .. } => rules
                    .iter()
                    .filter(|rule| rule.status == "failed" && MEASURED.contains(&&*rule.clause))
                    .map(|rule| format!("{}-{}", rule.clause, rule.test))
                    .collect(),
                other => vec![format!("{other:?}")],
            };
            println!(
                "veraPDF {} {}: {}",
                part.name,
                case.name,
                measured.join(" ")
            );
            let report = report(&case.files[index], part);
            let mine_all = ours(&report, part);
            for rule in p2b_rules(part) {
                if report.unchecked.iter().any(|item| item.rule == rule) {
                    continue;
                }
                let tail = tail(rule);
                let (clause, test) = tail.rsplit_once('-').expect("пункт и номер");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(tail);
                pairs += 1;
                let n = u8::try_from(index + 1).unwrap();
                let excused = exceptions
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
        "П2б-1: пар «файл, правило» {pairs}, расхождений {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "расхождения с veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// Каталог (1) с `/Metadata` 3 (пакет `catalog`), `/Pages` (2), `count` страниц, у каждой —
/// свой поток `/Metadata` с годным описанием.
fn many_pages(catalog: &[u8], count: usize) -> Vec<u8> {
    let page = packet(&extension());
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", 4 + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
        metadata(catalog),
    ];
    for index in 0..count {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata {} 0 R >>",
                5 + 2 * index
            )
            .into_bytes(),
        );
        objects.push(metadata(&page));
    }
    pdf(&objects, ID)
}

/// Check 5: `PAGES` page streams under a catalog packet with descriptions at the packet
/// limits, against the same file with one description: the time of the page streams is at
/// most ×2 plus 1 s (the catalog index is built once, not per stream). The time of the
/// streams is the difference with the same catalog and one page: the parse of the catalog
/// packet at the limit is a one-off cost of ≈ 4 s in debug. Descriptions: one `=` each
/// (`rdf:parseType`), `XMP_EQ` less 64; bytes below `XMP_BUDGET`.
///
/// Size (S1-81-P5, audit B2): 100 pages, one sample per time (10⁴ pages, best of three
/// before). The rollback — the catalog index rebuilt per stream — costs ≈ 93 ms a page in
/// debug (93.5 s at 1 000 pages), 5.6 s measured at 100 pages, far above the margin; at 10
/// pages it would sit inside it (`docs/tasks/S1-81-P5/measurements.md`).
///
/// The time is the CPU time of the test thread (`cpu_time::per_run`, S1-81-P6), not the
/// wall clock: a run below `cpu_time::FLOOR` (the small catalog) repeats up to it, a run of
/// the big catalog is one run; the noise of the wall clock under load reached the margin
/// (`docs/tasks/S1-81-P6/measurements.md`).
#[test]
fn catalog_index_is_built_once() {
    const PAGES: usize = 100;
    let count = ifpdf_xmp::XMP_EQ - 64;
    let properties: String = (0..count)
        .map(|index| {
            format!(
                "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>p{index}</pdfaProperty:name>\
                 <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
                 <pdfaProperty:category>external</pdfaProperty:category>\
                 <pdfaProperty:description>d</pdfaProperty:description></rdf:li>"
            )
        })
        .collect();
    let big = catalog_packet(2, &edited(&[(PROPERTY, &properties)]));
    assert!(big.len() < ifpdf_xmp::XMP_BUDGET, "{}", big.len());
    let small = catalog_packet(2, &extension());
    let time = |catalog: &[u8], pages: usize| {
        let bytes = many_pages(catalog, pages);
        let rules = p2b_rules(&A2B);
        let (elapsed, report) = cpu_time::per_run(|| (), |()| report(&bytes, &A2B));
        assert_eq!(ours(&report, &A2B), BTreeSet::new());
        assert!(
            !report
                .unchecked
                .iter()
                .any(|item| rules.contains(&item.rule)),
            "{:?}",
            report.unchecked
        );
        elapsed
    };
    let (one, one_alone) = (time(&small, PAGES), time(&small, 1));
    let (many, many_alone) = (time(&big, PAGES), time(&big, 1));
    println!(
        "проверка 5: одно описание {one:?} (одна страница {one_alone:?}), {count} описаний \
         ({} байт) {many:?} (одна страница {many_alone:?})",
        big.len()
    );
    let (one, many) = (
        one.saturating_sub(one_alone),
        many.saturating_sub(many_alone),
    );
    assert!(
        many <= one * 2 + std::time::Duration::from_secs(1),
        "{one:?} → {many:?}"
    );
}

/// Невмешательство и детерминизм (проверка 7): две проверки одного файла — один отчёт.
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

/// Пакет каталога ч.2: `count` разных свойств `ex:p<i>` (`Text`), описана первая половина —
/// одно описание схемы `ex` со свойствами `p0`…`p<count/2 - 1>`.
fn half_described(count: usize) -> Vec<u8> {
    let items: String = (0..count / 2)
        .map(|index| {
            format!(
                "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>p{index}</pdfaProperty:name>\
                 <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
                 <pdfaProperty:category>external</pdfaProperty:category>\
                 <pdfaProperty:description>d</pdfaProperty:description></rdf:li>"
            )
        })
        .collect();
    let container = holder(&format!(
        "<rdf:Bag><rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Example</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>\
         <pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:property><rdf:Seq>{items}\
         </rdf:Seq></pdfaSchema:property></rdf:li></rdf:Bag>"
    ));
    let values: String = (0..count)
        .map(|index| format!("<ex:p{index}>x</ex:p{index}>"))
        .collect();
    catalog_packet(2, &format!("{container}\n{}", props(EX, &values)))
}

/// Проверка 5: пакет из N и 2N разных свойств, половина описана; 2N — у первого из пределов
/// `ifpdf-xmp` (`XMP_BUDGET`: на пару свойств ≈ 275 байт, `=` — одно на описание, узлов ≈ 7 —
/// `XMP_EQ` и `XMP_NODES` дальше). Оба пакета разобраны без `truncated`, -1 и -2 решены, у
/// каждого — ровно N/2 находок -1; время `check` 2N к N — не больше ×2,5 (лучшее из пяти;
/// замеры N и 2N чередуются, чтобы всплеск нагрузки задел оба): перебор описаний на свойство
/// или пересборка индекса дали бы ×4.
/// The time is the CPU time of the test thread (`cpu_time`), not the wall clock (brief
/// S1-81-P3); a sample repeats the check up to `cpu_time::FLOOR`, so a coarse clock cannot
/// read 0.
#[test]
fn properties_scale_linearly() {
    let base = half_described(2).len();
    let unit = (half_described(2_002).len() - base) / 1_000;
    // Пар свойств — до 90 % `XMP_BUDGET`; свойств — кратно 4 (N и N/2 чётны).
    let double = (ifpdf_xmp::XMP_BUDGET * 9 / 10 - base) / unit / 2 * 4;
    let run = |count: usize, bytes: &[u8]| {
        let (time, report) = cpu_time::per_run(|| (), |()| report(bytes, &A2B));
        let time = time.as_secs_f64();
        let unchecked: Vec<_> = report
            .unchecked
            .iter()
            .filter(|item| item.rule.starts_with("pdfa2:6.6.2"))
            .collect();
        assert!(unchecked.is_empty(), "{count}: {unchecked:?}");
        let described = report
            .findings
            .iter()
            .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-1")
            .count();
        assert_eq!(described, count / 2, "{count}");
        let typed = report
            .findings
            .iter()
            .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-2")
            .count();
        assert_eq!(typed, 0, "{count}");
        time
    };
    let half = build(metadata(&half_described(double / 2)), None);
    let full = build(metadata(&half_described(double)), None);
    let (mut short, mut long) = (f64::INFINITY, f64::INFINITY);
    for _ in 0..5 {
        short = short.min(run(double / 2, &half));
        long = long.min(run(double, &full));
    }
    println!(
        "свойства XMP: {} — {short:.3} с, {double} — {long:.3} с (байт {})",
        double / 2,
        half_described(double).len()
    );
    assert!(long <= short * 2.5, "{short} → {long}");
}

/// Проверка 5: потоки страниц с неописанными свойствами, пока не кончится потолок шагов: -1 и
/// -2 «не проверено» (`Engine`), находок -1 не больше списанных шагов.
#[test]
fn page_properties_stop_at_the_step_ceiling() {
    let values: String = (0..50)
        .map(|index| format!("<q:p{index}>x</q:p{index}>"))
        .collect();
    let page = packet(&props(("q", "http://example.com/ns/q/"), &values));
    let count = 200;
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", 4 + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
        metadata(&catalog_packet(2, "")),
    ];
    for index in 0..count {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata {} 0 R >>",
                5 + 2 * index
            )
            .into_bytes(),
        );
        objects.push(metadata(&page));
    }
    let bytes = pdf(&objects, ID);
    let items = 3_000;
    let mut options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    options.limits.ceiling.items = items;
    let report = check_bytes(Bytes::from(bytes.clone()), &options).expect("проверка");
    for rule in ["pdfa2:6.6.2.3.1-1", "pdfa2:6.6.2.3.1-2"] {
        assert!(
            report
                .unchecked
                .iter()
                .any(|item| item.rule == rule && item.cause == Cause::Engine),
            "{rule}: {:?}",
            report.unchecked
        );
    }
    let found = report
        .findings
        .iter()
        .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-1")
        .count();
    assert!(found as u64 <= items, "{found}");
    // Без потолка — все 10 000 свойств решены.
    let free = report_of(&bytes);
    let all = free
        .findings
        .iter()
        .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-1")
        .count();
    println!("потолок {items}: находок -1 {found}; без потолка {all}");
    assert_eq!(all, 50 * count);
}

/// Проверка 5: потолок шагов кончается на значении предопределённого свойства (`dc:subject` —
/// Bag из 400), за ним — неописанное `q:foo`. При каждом потолке, где -2 «не проверено»
/// (`Engine`), -1 тоже «не проверено» или нарушено: исчерпание не засчитывает -1 (Т41, бриф
/// п. 7). Потолков с -2 «не проверено» не меньше 400: шаг на каждый узел значения.
#[test]
fn value_exhaustion_leaves_both_rules_undecided() {
    let items: String = (0..400)
        .map(|index| format!("<rdf:li>s{index}</rdf:li>"))
        .collect();
    let body = format!(
        "{}\n{}",
        props(
            DC,
            &format!("<dc:subject><rdf:Bag>{items}</rdf:Bag></dc:subject>")
        ),
        props(("q", "http://example.com/ns/q/"), "<q:foo>x</q:foo>")
    );
    for (n, part, [described, typed]) in [
        (1, &A1B, ["pdfa1:6.7.9-2", "pdfa1:6.7.9-3"]),
        (2, &A2B, ["pdfa2:6.6.2.3.1-1", "pdfa2:6.6.2.3.1-2"]),
    ] {
        let bytes = file(n, &body, None);
        let free = report(&bytes, part);
        let count = |report: &Report, rule: &str| {
            report
                .findings
                .iter()
                .filter(|finding| finding.rule == rule)
                .count()
        };
        assert_eq!((count(&free, described), count(&free, typed)), (1, 0));
        let mut undecided = 0;
        for ceiling in 1.. {
            let mut options = Options {
                part: Some(part),
                ..Options::default()
            };
            options.limits.ceiling.items = ceiling;
            let report = check_bytes(Bytes::from(bytes.clone()), &options).expect("проверка");
            let engine = |rule: &str| {
                report
                    .unchecked
                    .iter()
                    .any(|item| item.rule == rule && item.cause == Cause::Engine)
            };
            if engine(typed) {
                undecided += 1;
                assert!(
                    engine(described) || count(&report, described) > 0,
                    "{}: потолок {ceiling} — -2 не проверено, -1 засчитано",
                    part.name
                );
            } else if !engine(described) {
                break;
            }
            assert!(ceiling < 100_000, "{}", part.name);
        }
        println!("{}: потолков с -2 «не проверено» {undecided}", part.name);
        assert!(undecided >= 400, "{}: {undecided}", part.name);
    }
}

fn report_of(bytes: &[u8]) -> Report {
    report(bytes, &A2B)
}

/// Проверка 5: значение своего типа с циклом (`Point.x` — `Point`) вложено у предела глубины
/// модели `XMP_DEPTH` и за ним — без паник и зависаний; -2 решено или «не проверено».
#[test]
fn own_type_cycle_at_depth_limit() {
    let cyclic = edited(&[(
        "<pdfaField:valueType>Text</pdfaField:valueType>",
        "<pdfaField:valueType>Point</pdfaField:valueType>",
    )]);
    for depth in [ifpdf_xmp::XMP_DEPTH - 16, ifpdf_xmp::XMP_DEPTH + 16] {
        let open = "<point:x rdf:parseType=\"Resource\">".repeat(depth);
        let close = "</point:x>".repeat(depth);
        let value = format!(
            "<ex:where rdf:parseType=\"Resource\" xmlns:point=\"http://example.com/ns/point#\">\
             {open}<point:x>1</point:x>{close}</ex:where>"
        );
        let bytes = file(2, &format!("{cyclic}\n{}", props(EX, &value)), None);
        let start = Instant::now();
        let report = report(&bytes, &A2B);
        let decided = report
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa2:6.6.2.3.1-2")
            || report
                .unchecked
                .iter()
                .any(|item| item.rule == "pdfa2:6.6.2.3.1-2");
        println!("цикл типов, глубина {depth}: {:?}", start.elapsed());
        assert!(decided, "{depth}");
    }
}
