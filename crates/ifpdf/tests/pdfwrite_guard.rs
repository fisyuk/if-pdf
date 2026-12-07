//! `pdfwrite` и сторож заявок PDF/X (бриф S1-53 П2в, «Проверки» 1–11): даты ведения,
//! снятие заявок, которые нельзя проверить или вести, `%d`, склейка, справка, политика и
//! вывод на игрушечном наборе. Синтетика — `common::raw_pdf` с `/Info` в трейлере.

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::time::Instant;

use common::{open, raw_pdf, raws, stream};
use ifpdf::pdfwrite::guard::{self, Watch};
use ifpdf::{GsEnv, run};
use ifpdf_conform::testing::toy::DONE;
use ifpdf_conform::{
    Claim, Collector, Date, Edit, Error, Identified, Limits, Part, Rule, RuleSet, Scope,
};
use ifpdf_model::filter::Work;
use ifpdf_model::{Batch, Body, Document, ErrorKind, Name, ObjId, Object, Put, SaveOptions};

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

/// Строки `conform.` в stderr.
fn conform_lines(err: &str) -> Vec<&str> {
    err.lines().filter(|l| l.contains("conform.")).collect()
}

/// Ровно одна строка `conform.`: `Warning: conform.dropped: <вход>: …` с `code`.
fn one_dropped(ran: &Ran, input: &str, code: &str) {
    let lines = conform_lines(&ran.err);
    assert_eq!(lines.len(), 1, "{}", ran.err);
    let prefix = format!("Warning: conform.dropped: {input}: ");
    assert!(lines[0].starts_with(&prefix), "{}", lines[0]);
    assert!(lines[0].contains(code), "{}", lines[0]);
}

// --- Синтетика ---

/// Пакет XMP: заявка `pdfxid` (если `claim`), даты `dates` (CreateDate, ModifyDate,
/// MetadataDate) и `xmpMM:DocumentID`.
fn packet(claim: bool, dates: Option<[&str; 3]>) -> String {
    let mut props = String::new();
    if claim {
        props.push_str("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>\n");
    }
    if let Some([create, modify, metadata]) = dates {
        props.push_str(&format!(
            "<xmp:CreateDate>{create}</xmp:CreateDate>\n<xmp:ModifyDate>{modify}</xmp:ModifyDate>\n\
             <xmp:MetadataDate>{metadata}</xmp:MetadataDate>\n"
        ));
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
         xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\" \
         xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\">\n{props}\
         <xmpMM:DocumentID>uuid:11111111-2222-3333-4444-555555555555</xmpMM:DocumentID>\n\
         </rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>"
    )
}

/// Даты базы X4: самая поздняя — 2020-01-02T10:00:00Z.
const DATES: [&str; 3] = [
    "2020-01-01T10:00:00Z",
    "2020-01-02T10:00:00Z",
    "2020-01-02T10:00:00Z",
];
const INFO_DATES: &str = "/CreationDate (D:20200101100000Z) /ModDate (D:20200102100000Z)";

/// Входы проверок: `/Info` (без `<< >>`), объект `/Metadata` (тело) или нет, намерение.
struct Input {
    info: String,
    metadata: Option<String>,
    intent: bool,
    pages: usize,
    header: &'static str,
    /// Rectangles painted per page (1 in the bases).
    ops: usize,
}

impl Input {
    /// База X4: две страницы с `TrimBox`, XMP с заявкой и датами, `/Info` с `Title` и
    /// датами, намерение `/S /GTS_PDFX`, один недостижимый объект.
    fn x4() -> Input {
        Input {
            info: format!("/Title (X4) {INFO_DATES}"),
            metadata: Some(stream(
                "/Type /Metadata /Subtype /XML",
                &packet(true, Some(DATES)),
            )),
            intent: true,
            pages: 2,
            header: "%PDF-1.7",
            ops: 1,
        }
    }

    /// X-1a:2003 в `/Info` (ISO 15930-4 §6.7), без XMP, даты `/Info` — как у X4.
    fn x1a() -> Input {
        Input {
            info: format!(
                "/Title (X1a) {INFO_DATES} /GTS_PDFXVersion (PDF/X-1a:2003) \
                 /GTS_PDFXConformance (PDF/X-1a:2003)"
            ),
            metadata: None,
            ..Input::x4()
        }
    }

    /// `plain.pdf`: одна страница с `TrimBox`, без XMP, без заявки и намерения.
    fn plain() -> Input {
        Input {
            info: "/ModDate (D:20190101000000Z)".to_string(),
            metadata: None,
            intent: false,
            pages: 1,
            header: "%PDF-1.7",
            ops: 1,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        // 1 каталог, 2 дерево, 3 /Info, 4 намерение, 5 /Metadata, 6 недостижимый, далее —
        // страницы и их содержимое.
        let mut objs = vec![
            String::new(),
            String::new(),
            format!("<< {} >>", self.info),
            "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) \
             /RegistryName (http://www.color.org) /Info (Offset) >>"
                .to_string(),
            self.metadata.clone().unwrap_or_else(|| "null".to_string()),
            "<< /Unreachable true >>".to_string(),
        ];
        let mut kids = Vec::new();
        for page in 0..self.pages {
            let n = objs.len() + 1;
            objs.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /TrimBox [10 10 190 190] \
                 /Contents {} 0 R /Resources << >> >>",
                n + 1
            ));
            objs.push(stream(
                "",
                &format!(
                    "0 0 0 1 k{}",
                    format!(" {} 10 50 50 re f", 10 + page).repeat(self.ops)
                ),
            ));
            kids.push(format!("{n} 0 R"));
        }
        let mut catalog = "<< /Type /Catalog /Pages 2 0 R".to_string();
        if self.metadata.is_some() {
            catalog.push_str(" /Metadata 5 0 R");
        }
        if self.intent {
            catalog.push_str(" /OutputIntents [4 0 R]");
        }
        objs[0] = catalog + " >>";
        objs[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            kids.len()
        );
        let mut pdf = raw_pdf(&objs);
        // `/Info` — в трейлер; заголовок — `header` той же длины: смещения не меняются.
        let at = find(&pdf, b"/Root 1 0 R >>").expect("трейлер");
        pdf.splice(at..at + 14, b"/Root 1 0 R /Info 3 0 R >>".iter().copied());
        assert_eq!(self.header.len(), 8);
        pdf.splice(0..8, self.header.bytes());
        pdf
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

// --- Чтение выхода ---

/// Дата ведения d = `after_data` базы X4 и её байты.
fn stamp() -> Date {
    Date::new(2020, 1, 2, 10, 0, 1, Some(0)).unwrap()
}

fn d_pdf() -> Option<Object> {
    Some(Object::Str(stamp().pdf().unwrap()))
}

fn info(bytes: &[u8], key: &str) -> Option<Object> {
    open(bytes)
        .info()
        .and_then(|i| i.get(key.as_bytes()).cloned())
}

/// Распакованный пакет XMP каталога; нет — `None`.
fn xmp_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let doc = open(bytes);
    let id = doc.catalog().get(b"Metadata")?.as_ref_id()?;
    let parsed = doc.get(id).unwrap()?;
    let Body::Stream(s) = &parsed.body else {
        return None;
    };
    let budget = ifpdf_xmp::XMP_BUDGET;
    let mut out = Vec::new();
    doc.decode(s, budget, &mut Work::new(budget), |b| {
        out.extend_from_slice(b)
    })
    .unwrap();
    Some(out)
}

/// Значения свойства `prefix:name` пакета (только простой текст).
fn xmp(bytes: &[u8], uri: &str, name: &str) -> Vec<String> {
    let Some(raw) = xmp_bytes(bytes) else {
        return Vec::new();
    };
    let Ok(packet) = ifpdf_xmp::parse(&raw) else {
        return Vec::new();
    };
    packet
        .properties()
        .iter()
        .filter(|p| p.uri == uri && p.name == name)
        .map(|p| match &p.value {
            ifpdf_xmp::Value::Text(t) => t.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";

/// Заявки PDF/X файла: имена частей.
fn claims(bytes: &[u8]) -> Vec<&'static str> {
    ifpdf_pdfx::SET
        .identify(&open(bytes), &Limits::default())
        .unwrap()
        .claims
        .iter()
        .map(|c| c.part.name)
        .collect()
}

/// «Заявок нет» (преамбула «Проверок»): `identify` пуст, ключей `/Info GTS_*` и свойства
/// `pdfxid:GTS_PDFXVersion` нет; намерение `/S /GTS_PDFX` на месте, если было на входе.
fn no_claims(out: &[u8], intent: bool) {
    assert!(claims(out).is_empty(), "{:?}", claims(out));
    assert_eq!(info(out, "GTS_PDFXVersion"), None);
    assert_eq!(info(out, "GTS_PDFXConformance"), None);
    assert!(xmp(out, PDFXID, "GTS_PDFXVersion").is_empty());
    if intent {
        let doc = open(out);
        let intents = doc.catalog().get(b"OutputIntents").cloned();
        let Some(Object::Array(items)) = intents else {
            panic!("намерения нет");
        };
        let id = items[0].as_ref_id().unwrap();
        let parsed = doc.get(id).unwrap().unwrap();
        let Body::Object(Object::Dict(dict)) = &parsed.body else {
            panic!("намерение — не словарь");
        };
        assert_eq!(dict.get(b"S"), Some(&Object::Name(Name::new("GTS_PDFX"))));
    }
}

/// Папка теста с входами.
fn setup(name: &str, inputs: &[(&str, Vec<u8>)]) -> std::path::PathBuf {
    let d = common::dir(&format!("p2v_{name}"));
    for (file, bytes) in inputs {
        write(&d, file, bytes);
    }
    d
}

// --- Проверки ---

/// Проверка 1: Копия X4 без ключей — байты `Document::open` + `save(default)`.
#[test]
fn copy_is_plain_save() {
    let input = Input::x4().bytes();
    let d = setup("copy", &[("x4.pdf", input.clone())]);
    let ran = pdfwrite(&d, &["-o", "{d}/out.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let expected = open(&input).save(&SaveOptions::default()).unwrap().bytes;
    assert!(read(&d, "out.pdf") == expected.as_ref());
}

/// Проверка 2: X4, выбор стр. 1: заявка на месте, `ModDate`, `xmp:ModifyDate`, `xmp:MetadataDate` =
/// d; `CreationDate`, `xmp:CreateDate`, `Title` — входа.
#[test]
fn selection_keeps_claim_and_dates() {
    let input = Input::x4().bytes();
    let d = setup("select", &[("x4.pdf", input.clone())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/out.pdf",
            "{d}/x4.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(open(&out).page_count(), 1);
    assert_eq!(claims(&out), ["PDF/X-4"]);
    assert_eq!(info(&out, "ModDate"), d_pdf());
    assert_eq!(xmp(&out, XMP, "ModifyDate"), [stamp().xmp().unwrap()]);
    assert_eq!(xmp(&out, XMP, "MetadataDate"), [stamp().xmp().unwrap()]);
    for key in ["CreationDate", "Title"] {
        assert_eq!(info(&out, key), info(&input, key), "{key}");
    }
    assert_eq!(xmp(&out, XMP, "CreateDate"), xmp(&input, XMP, "CreateDate"));
    assert!(conform_lines(&ran.err).is_empty(), "{}", ran.err);
}

/// Проверка 3: X-1a:2003 в `/Info`, выбор стр. 2 — `ModDate` = d, заявка на месте (Т31, старые
/// части).
#[test]
fn old_part_in_info() {
    let d = setup("x1a", &[("x1a.pdf", Input::x1a().bytes())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=2",
            "-dLastPage=2",
            "-o",
            "{d}/out.pdf",
            "{d}/x1a.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(info(&out, "ModDate"), d_pdf());
    assert_eq!(claims(&out), ["PDF/X-1a:2003"]);
}

/// Проверка 4: Без заявки, выбор стр. 1: `ModDate` и пакет XMP — входа.
#[test]
fn no_claim_no_dates() {
    let input = Input {
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(false, Some(DATES)),
        )),
        ..Input::x4()
    }
    .bytes();
    let d = setup("noclaim", &[("in.pdf", input.clone())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/out.pdf",
            "{d}/in.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(info(&out, "ModDate"), info(&input, "ModDate"));
    assert_eq!(xmp_bytes(&out), xmp_bytes(&input));
}

/// X4 без дат в `/Info` и XMP.
fn x4_undated() -> Input {
    Input {
        info: "/Title (X4)".to_string(),
        metadata: Some(stream("/Type /Metadata /Subtype /XML", &packet(true, None))),
        ..Input::x4()
    }
}

/// Проверка 5: `%d`: у каждого файла — дата своего входа; без дат — одна строка на запуск.
#[test]
fn per_page_files() {
    let later = Input {
        info: "/Title (X4) /CreationDate (D:20200102100000Z) /ModDate (D:20200103100000Z)"
            .to_string(),
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(
                true,
                Some([
                    "2020-01-02T10:00:00Z",
                    "2020-01-03T10:00:00Z",
                    "2020-01-03T10:00:00Z",
                ]),
            ),
        )),
        ..Input::x4()
    };
    let d = setup(
        "pages",
        &[
            ("x4.pdf", Input::x4().bytes()),
            ("x4b.pdf", later.bytes()),
            ("undated.pdf", x4_undated().bytes()),
        ],
    );
    let ran = pdfwrite(&d, &["-o", "{d}/a%d.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    for n in 1..=2 {
        assert_eq!(info(&read(&d, &format!("a{n}.pdf")), "ModDate"), d_pdf());
    }
    let ran = pdfwrite(&d, &["-o", "{d}/b%d.pdf", "{d}/x4.pdf", "{d}/x4b.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let b = Date::new(2020, 1, 3, 10, 0, 1, Some(0))
        .unwrap()
        .pdf()
        .unwrap();
    for (n, date) in [
        (1, d_pdf()),
        (2, d_pdf()),
        (3, Some(Object::Str(b.clone()))),
        (4, Some(Object::Str(b))),
    ] {
        assert_eq!(
            info(&read(&d, &format!("b{n}.pdf")), "ModDate"),
            date,
            "b{n}"
        );
    }
    let ran = pdfwrite(&d, &["-o", "{d}/c%d.pdf", "{d}/undated.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    for n in 1..=2 {
        no_claims(&read(&d, &format!("c{n}.pdf")), true);
    }
    one_dropped(
        &ran,
        &format!("{}/undated.pdf", d.display()),
        "conform.date",
    );
}

/// `%d` checks each input once (S1-53 diff review DD7, П4-DD7 DD7.1): a many-page X-4
/// against its twin without the claim. The guard adds one full check of the input and a
/// check of each one-page output, a cost per page like the write itself; a full check of
/// the input per page would add `PAGES` full checks, quadratic in pages. Measured ratio
/// (debug build, `measurements.md`, П4-DD7 diff review): 3.0 with one check per input, 80
/// with one per page; the bound 10 sits between. A time ratio, not seconds: it holds under
/// any load that slows both runs alike.
#[test]
fn per_page_guard_checks_each_input_once() {
    const PAGES: usize = 100;
    const OPS: usize = 500;
    let claimed = Input {
        pages: PAGES,
        ops: OPS,
        ..Input::x4()
    };
    let twin = Input {
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(false, Some(DATES)),
        )),
        pages: PAGES,
        ops: OPS,
        ..Input::x4()
    };
    let d = setup(
        "dd7",
        &[("x4.pdf", claimed.bytes()), ("twin.pdf", twin.bytes())],
    );
    let time = |input: &str, out: &str| {
        let at = Instant::now();
        let ran = pdfwrite(&d, &["-o", &format!("{{d}}/{out}%d.pdf"), input]);
        assert_eq!(ran.code, 0, "{}", ran.err);
        at.elapsed()
    };
    let plain = time("{d}/twin.pdf", "t");
    let guarded = time("{d}/x4.pdf", "g");
    assert_eq!(claims(&read(&d, &format!("g{PAGES}.pdf"))), ["PDF/X-4"]);
    no_claims(&read(&d, &format!("t{PAGES}.pdf")), true);
    assert!(
        guarded < plain * 10,
        "%d over {PAGES} pages: guarded {guarded:?}, without the claim {plain:?}"
    );
}

/// Проверка 6: Склейка: заявка и даты — от первой части.
#[test]
fn merge_follows_first_input() {
    let plain = Input::plain().bytes();
    let d = setup(
        "merge",
        &[
            ("x4.pdf", Input::x4().bytes()),
            ("plain.pdf", plain.clone()),
        ],
    );
    let ran = pdfwrite(&d, &["-o", "{d}/a.pdf", "{d}/x4.pdf", "{d}/plain.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "a.pdf");
    assert_eq!(open(&out).page_count(), 3);
    assert_eq!(claims(&out), ["PDF/X-4"]);
    assert_eq!(info(&out, "ModDate"), d_pdf());
    assert_eq!(xmp(&out, XMP, "ModifyDate"), [stamp().xmp().unwrap()]);
    let ran = pdfwrite(&d, &["-o", "{d}/b.pdf", "{d}/plain.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "b.pdf");
    no_claims(&out, false);
    assert_eq!(info(&out, "ModDate"), info(&plain, "ModDate"));
}

/// Проверки 7, 8: Дат нет или дата не разбирается: файл пишется без заявок, одна строка
/// `conform.dropped` с `conform.date`; без заявки — строк `conform.` нет.
#[test]
fn undated_claim_is_dropped() {
    let garbage = Input {
        info: "/Title (X4) /CreationDate (D:20200101100000Z) /ModDate (garbage)".to_string(),
        ..Input::x4()
    };
    let unclaimed = Input {
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(false, None),
        )),
        ..x4_undated()
    };
    let d = setup(
        "undated",
        &[
            ("undated.pdf", x4_undated().bytes()),
            ("garbage.pdf", garbage.bytes()),
            ("unclaimed.pdf", unclaimed.bytes()),
        ],
    );
    let runs: [(&str, &[&str]); 3] = [
        ("undated.pdf", &[]),
        ("undated.pdf", &["-dFirstPage=1", "-dLastPage=1"]),
        ("garbage.pdf", &["-dFirstPage=1", "-dLastPage=1"]),
    ];
    for (name, keys) in runs {
        let input = format!("{}/{name}", d.display());
        let mut args = keys.to_vec();
        args.extend(["-o", "{d}/out.pdf", &input]);
        let ran = pdfwrite(&d, &args);
        assert_eq!(ran.code, 0, "{name} {keys:?}: {}", ran.err);
        no_claims(&read(&d, "out.pdf"), true);
        one_dropped(&ran, &input, "conform.date");
    }
    for keys in [&[][..], &["-dFirstPage=1", "-dLastPage=1"][..]] {
        let mut args = keys.to_vec();
        args.extend(["-o", "{d}/out.pdf", "{d}/unclaimed.pdf"]);
        let ran = pdfwrite(&d, &args);
        assert_eq!(ran.code, 0, "{}", ran.err);
        assert!(conform_lines(&ran.err).is_empty(), "{}", ran.err);
    }
}

/// Проверки 8б, 8в: X-1a:2003 в `/Info`, `/Metadata` не читается: поток не XML (копия, `after_data`
/// — `conform.date`) и ссылка на словарь (выбор стр. 1, ведение — `pdfx.maintain`, (с′)).
/// Код 0, заявок нет, объект `/Metadata` — байты входа.
#[test]
fn unreadable_metadata_claim_is_dropped() {
    let cases: [(&str, String, &[&str], &str); 2] = [
        (
            "notxml.pdf",
            stream("/Type /Metadata /Subtype /XML", "not xml at all"),
            &[],
            "conform.date",
        ),
        (
            "dict.pdf",
            "<< /Type /Metadata /Subtype /XML >>".to_string(),
            &["-dFirstPage=1", "-dLastPage=1"],
            "pdfx.maintain",
        ),
    ];
    for (name, metadata, keys, code) in cases {
        let input = Input {
            metadata: Some(metadata),
            ..Input::x1a()
        }
        .bytes();
        let d = setup(&format!("unread_{name}"), &[(name, input.clone())]);
        let path = format!("{}/{name}", d.display());
        let mut args = keys.to_vec();
        args.extend(["-o", "{d}/out.pdf", &path]);
        let ran = pdfwrite(&d, &args);
        assert_eq!(ran.code, 0, "{name}: {}", ran.err);
        let out = read(&d, "out.pdf");
        no_claims(&out, true);
        assert_eq!(raws(&out).get(&5), raws(&input).get(&5), "{name}");
        one_dropped(&ran, &path, code);
    }
}

/// Проверка 9: Справка — строка о датах и заявках PDF/X.
#[test]
fn help_names_dates() {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let args: Vec<OsString> = vec!["-h".into()];
    run(
        &args,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    let text = String::from_utf8_lossy(&out);
    assert!(
        text.lines()
            .any(|l| l.contains("PDF/X") && l.contains("ModDate")),
        "{text}"
    );
}

// --- 10. Политика и вывод: игрушечный набор ---

/// Обёртка над `DONE`: `Err` у `identify` при `/FailId`, у `run` (код `pdf.*`) при
/// `/FailRun`, у `maintain` при `/FailKeep`; `drop_claim` при `/FailDrop` снимает только
/// флаг, заявку оставляет (повторный вызов снимет).
struct Faulty;

static FAULTY: Faulty = Faulty;

fn flag(doc: &Document, key: &str) -> bool {
    doc.info().is_some_and(|i| i.get(key.as_bytes()).is_some())
}

/// `/Info` в транзакции, если в нём есть `key`.
fn batch_flag(batch: &Batch<'_>, key: &str) -> Option<ObjId> {
    let id = batch
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id)?;
    match batch.get(id) {
        Ok(Some(parsed)) => matches!(
            &parsed.body,
            Body::Object(Object::Dict(dict)) if dict.get(key.as_bytes()).is_some()
        )
        .then_some(id),
        _ => None,
    }
}

impl RuleSet for Faulty {
    fn set(&self) -> &'static str {
        DONE.set()
    }
    fn parts(&self) -> &'static [&'static Part] {
        DONE.parts()
    }
    fn rules(&self) -> Vec<&'static Rule> {
        DONE.rules()
    }
    fn claims(&self, doc: &Document, limits: &Limits) -> Result<Vec<Claim>, Error> {
        DONE.claims(doc, limits)
    }
    fn identify(&self, doc: &Document, limits: &Limits) -> Result<Identified, Error> {
        if flag(doc, "FailId") {
            return Err(Error::new("toy.fail_id", "опознание не идёт"));
        }
        DONE.identify(doc, limits)
    }
    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        if flag(doc, "FailRun") {
            return Err(ifpdf_model::Error::new(ErrorKind::Malformed, "объект не читается").into());
        }
        DONE.run(doc, part, scopes, limits, out)
    }
    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error> {
        if batch_flag(batch, "FailKeep").is_some() {
            return Err(Error::new("toy.fail_keep", "ведение не идёт"));
        }
        DONE.maintain(batch, claim, edit, date)
    }
    fn drop_claim(&self, batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
        if let Some(id) = batch_flag(batch, "FailDrop") {
            return Ok(batch.edit(id, |put| {
                if let Put::Object(Object::Dict(info)) = put {
                    info.remove(b"FailDrop");
                }
                Ok(())
            })?);
        }
        DONE.drop_claim(batch, claim)
    }
}

/// Документ с `/Info` `info` (косвенный словарь).
fn toy_doc(info: &str) -> Document {
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [4 0 R] /Count 1 >>".to_string(),
        format!("<< {info} >>"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] >>".to_string(),
    ];
    let mut pdf = raw_pdf(&objs);
    let at = find(&pdf, b"/Root 1 0 R >>").unwrap();
    pdf.splice(at..at + 14, b"/Root 1 0 R /Info 3 0 R >>".iter().copied());
    open(&pdf)
}

/// Правка `/Info` после `begin`: `key` со значением `[1]`.
fn edit_info(doc: &mut Document, key: &str) {
    let id = doc
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id)
        .unwrap();
    doc.batch(|batch| {
        batch.edit(id, |put| {
            if let Put::Object(Object::Dict(info)) = put {
                info.insert(Name::new(key), Object::Array(vec![Object::Int(1)]));
            }
            Ok(())
        })
    })
    .unwrap();
}

/// Запись и строки; выход без `/ToyPart`, ровно одна строка `conform.dropped: in.pdf` с
/// `code`; итог — строка.
fn saved_dropped(watch: Watch, doc: &mut Document, code: &str) -> String {
    let (saved, lines) = guard::save(watch, doc, &SaveOptions::default(), "in.pdf").unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("Warning: conform.dropped: in.pdf: "),
        "{lines:?}"
    );
    assert!(lines[0].contains(code), "{lines:?}");
    assert!(find(&saved.bytes, b"/ToyPart").is_none());
    lines[0].clone()
}

/// Проверка 10: Политика `Drop` и вывод; снятие при каждом классе поломки сторожа; `Err`
/// `identify` и `conform.writer` у `Guard::save` — код 1.
#[test]
fn policy_and_output() {
    const DATED: &str = "/ToyPart (Toy-1) /CreationDate (D:20200101100000Z)";
    // Правка ломает заявку: снятие и одна строка с `toy.error`.
    let mut doc = toy_doc(DATED);
    let watch = guard::begin(&mut doc, &[&DONE], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Guarded(_)));
    edit_info(&mut doc, "ToyError");
    // Снял сам сторож по политике `Drop`, а не снятие CLI после отказа `conform.broken`.
    let line = saved_dropped(watch, &mut doc, "toy.error");
    assert!(!line.contains(ifpdf_conform::BROKEN), "{line}");
    // Дат нет: снятие при `begin`.
    let mut doc = toy_doc("/ToyPart (Toy-1)");
    let watch = guard::begin(&mut doc, &[&DONE], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Dropped(_)));
    let _ = saved_dropped(watch, &mut doc, "conform.date");
    // Полная проверка «до» не идёт: снятие при `begin`.
    let mut doc = toy_doc(&format!("{DATED} /FailRun true"));
    let watch = guard::begin(&mut doc, &[&FAULTY], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Dropped(_)));
    let code = ifpdf_model::Error::new(ErrorKind::Malformed, "").code();
    let _ = saved_dropped(watch, &mut doc, &format!("{code}: "));
    // Ведение не идёт: снятие при записи (с′).
    let mut doc = toy_doc(&format!("{DATED} /FailKeep true"));
    let watch = guard::begin(&mut doc, &[&FAULTY], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Guarded(_)));
    edit_info(&mut doc, "ToyNote");
    let _ = saved_dropped(watch, &mut doc, "toy.fail_keep");
    // Опознание не идёт: код 1 с исходным кодом.
    let mut doc = toy_doc(&format!("{DATED} /FailId true"));
    let Err(error) = guard::begin(&mut doc, &[&FAULTY], "in.pdf") else {
        panic!("begin при /FailId — Ok");
    };
    assert_eq!(error.code, "toy.fail_id");
    // Сторож не снял заявку (`conform.writer`): код 1, а не снятие CLI (с′) — повтор
    // `drop_claim` снял бы её.
    let mut doc = toy_doc(&format!("{DATED} /FailDrop true"));
    let watch = guard::begin(&mut doc, &[&FAULTY], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Guarded(_)));
    edit_info(&mut doc, "ToyError");
    let Err(error) = guard::save(watch, &mut doc, &SaveOptions::default(), "in.pdf") else {
        panic!("save при /FailDrop — Ok");
    };
    assert_eq!(error.code, ifpdf_conform::WRITER);
}

/// Check 11, keys without a break: raising the version is not an edit (input dates, claim kept).
/// `-dUseTrimBox` is an edit (dates = d) that breaks the X-4 claim: the output page has neither
/// TrimBox nor ArtBox (ISO 15930-7 §6.12), so the claim is dropped with `pdfx.boxes.trim_xor_art`.
#[test]
fn keys_without_break() {
    let v16 = Input {
        header: "%PDF-1.6",
        ..Input::x4()
    }
    .bytes();
    let d = setup(
        "keys",
        &[("v16.pdf", v16.clone()), ("x4.pdf", Input::x4().bytes())],
    );
    let ran = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.7", "-o", "{d}/a.pdf", "{d}/v16.pdf"],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "a.pdf");
    assert_eq!(claims(&out), ["PDF/X-4"]);
    assert_eq!(info(&out, "ModDate"), info(&v16, "ModDate"));
    assert_eq!(xmp(&out, XMP, "ModifyDate"), xmp(&v16, XMP, "ModifyDate"));
    assert_eq!(
        xmp(&out, XMP, "MetadataDate"),
        xmp(&v16, XMP, "MetadataDate")
    );
    let ran = pdfwrite(&d, &["-dUseTrimBox", "-o", "{d}/b.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "b.pdf");
    no_claims(&out, true);
    one_dropped(
        &ran,
        &format!("{}/x4.pdf", d.display()),
        "pdfx.boxes.trim_xor_art",
    );
    assert_eq!(info(&out, "ModDate"), d_pdf());
}

// --- PDF/A (S1-60 П3а-2, step 3 e) ---

/// A-2b on two pages: page content `0 0 0 1 k` / `1 0 0 0 k` (DeviceCMYK), a `GTS_PDFA1`
/// output intent with a CMYK profile, the claim and the dates of the X4 base in XMP, the
/// dates in `/Info`. Objects: 1 catalog, 2 pages, 3–4 pages, 5–6 contents, 7 intent,
/// 8 profile, 9 XMP, 10 `/Info`.
fn a2b_cmyk() -> Vec<u8> {
    let profile = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
    )
    .expect("CMYK profile");
    let binary = |dict: &str, data: &[u8]| -> Vec<u8> {
        [
            format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
            data,
            b"\nendstream",
        ]
        .concat()
    };
    let [create, modify, metadata] = DATES;
    let packet = format!(
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
         xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' \
         xmlns:pdfaid='{}' pdfaid:part='2' pdfaid:conformance='B' \
         xmlns:xmp='{XMP}' xmp:CreateDate='{create}' xmp:ModifyDate='{modify}' \
         xmp:MetadataDate='{metadata}'/></rdf:RDF></x:xmpmeta>",
        ifpdf_pdfa::PDFAID
    );
    let page = |contents: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents {contents} 0 R \
             /Resources << >> >>"
        )
        .into_bytes()
    };
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 9 0 R /OutputIntents [7 0 R] >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_vec(),
        page(5),
        page(6),
        binary("", b"0 0 0 1 k 0 0 10 10 re f"),
        binary("", b"1 0 0 0 k 0 0 5 5 re f"),
        b"<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (FOGRA39) \
          /DestOutputProfile 8 0 R >>"
            .to_vec(),
        binary("/N 4", &profile),
        binary("/Type /Metadata /Subtype /XML", packet.as_bytes()),
        format!("<< {INFO_DATES} >>").into_bytes(),
    ];
    let mut pdf = ifpdf_cos::testing::document(&objects);
    let at = find(&pdf, b"/Root 1 0 R >>").expect("trailer");
    pdf.splice(at..at + 14, b"/Root 1 0 R /Info 10 0 R >>".iter().copied());
    pdf
}

/// PDF/A claims of a file: part names.
fn pdfa_claims(bytes: &[u8]) -> Vec<&'static str> {
    ifpdf_pdfa::SET
        .identify(&open(bytes), &Limits::default())
        .unwrap()
        .claims
        .iter()
        .map(|c| c.part.name)
        .collect()
}

/// Rules with findings of `ifpdf_pdfa::check` (part of the claim).
fn pdfa_findings(bytes: &[u8]) -> std::collections::BTreeSet<&'static str> {
    ifpdf_pdfa::check(&open(bytes), &ifpdf_conform::Options::default())
        .unwrap()
        .findings
        .iter()
        .map(|f| f.rule)
        .collect()
}

/// Brief S1-60 П3а-2, step 3 e): `pdfwrite` guards PDF/A as well. A-2b with DeviceCMYK
/// under a CMYK intent (ISO 19005-2 §6.2.4.3), page 1 of 2: the claim stays, `ifpdf_pdfa::check`
/// finds no rule broken on the output that was kept on the input, no `conform.` lines.
#[test]
fn pdfa_claim_is_kept() {
    let input = a2b_cmyk();
    assert_eq!(pdfa_claims(&input), ["PDF/A-2b"]);
    // ISO 19005 leads no dates (`ifpdf_pdfa` `maintain`): the guard shows itself by `begin`.
    let watch = guard::begin(&mut open(&input), &guard::SETS, "a2b.pdf");
    assert!(matches!(watch, Ok(Watch::Guarded(_))), "not guarded");
    let d = setup("pdfa_kept", &[("a2b.pdf", input.clone())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/out.pdf",
            "{d}/a2b.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(conform_lines(&ran.err).is_empty(), "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(open(&out).page_count(), 1);
    assert_eq!(pdfa_claims(&out), ["PDF/A-2b"]);
    let before = pdfa_findings(&input);
    let after = pdfa_findings(&out);
    assert!(after.is_subset(&before), "{before:?} -> {after:?}");
}
