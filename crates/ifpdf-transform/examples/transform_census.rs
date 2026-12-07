//! Перепись корпуса S1-52, шаг 0 посадки П1а (бриф, «Шаги», 0): строка на страницу.
//!
//! `cargo run -p ifpdf-transform --example transform_census -- <список>` — список строк
//! `метка\tпуть` (переписи S1-49, `corpus-private/s149/{pub,web,prod}.tsv`); прогон с
//! таймаутом и параллельно — `docs/tasks/S1-52/method/s152_census_run.py`, сводка —
//! `s152_census_agg.py`.
//!
//! Проход — `Interpreter::run` с печатными аннотациями (все вызовы, повторы не
//! пропускаются); места в группах мягких масок не считаются (Т6). Пространство цвета — то,
//! что интерпретатор держит в состоянии после замены `/Default*` (§8.6.5.6).
//!
//! Столбцы TSV: метка, страница (с 1), затем `ключ=значение`:
//! - виды П1а (число покрасок вне масок): `rgb` (DeviceRGB), `icc1`, `icc3`, `icc4`
//!   (ICCBased с профилем ≠ P), `iccp` (ICCBased = P, Т3), `lab`, `cal` (CalGray, CalRGB);
//!   `rgbop` — исполненных `rg`/`RG`, `rgbcs` — `/DeviceRGB cs`/`CS` операндом;
//!   `default` — область с `/Default*`, заменившим Device-цвет (`Outcome::default_applied`);
//! - виды следующих посадок (п. 10 брифа): `indexed`, `patbase`, `sep`, `devn`, `nchan`
//!   (с переводимой базой или запасным), `groupcs` (группа с `/CS` ≠ цели вне масок),
//!   `image` (изображение в переводимом пространстве), `shading` (`sh` и узор типа 2); `opm` — покраска в
//!   переводимом пространстве или ICC = P под действующим флагом наложения и `OPM 1`
//!   (кандидат п. 7: нуль после перевода перепись не считает — верхняя граница);
//! - признаки отказов П1а: `mask` — поток с переводимым цветом, исполненный и в маске
//!   (п. 6), `maskres` — словарь ресурсов, в котором ищут пространство и в маске, и вне её
//!   (верхняя граница п. 6); `context` — место установки цвета (span), которое по всем
//!   вызовам документа видит разные намерения или разные источники Device-цвета (п. 3,
//!   верхняя граница: одинаковые записанные байты перепись не сравнивает); `ubpc` —
//!   `ExtGState` с ключом `/UseBlackPtComp` в ресурсах покраски (п. 5); `needapp` —
//!   `/NeedAppearances true` (п. 9, на весь документ);
//! - потоки без вызовов (п. 3; корни и обход — как `run.rs` и `lexical.rs`): `unp` — виды
//!   непечатных аннотаций, `down` — `/D`, `roll` — `/R`, `as` — невыбранные состояния `/N`,
//!   `unused` — формы ресурсов страницы и (по цепочке) вошедших форм, сами не вошедшие; у
//!   каждого `…rgb` — из них с переводимым цветом видов П1а (DeviceRGB, ICCBased, Lab, Cal —
//!   оператором или по имени ресурса) в самом потоке, вызванных им формах и не вошедших
//!   формах его ресурсов (лексически); `uncnext` — корни с видами следующих посадок там же
//!   (изображение и `sh` в переводимом пространстве, Indexed, Pattern, Separation, DeviceN
//!   с переводимой базой, узор, шрифт Type 3: лексический путь им отказывает);
//! - подробности видов П1б (бриф П1б, шаг 0; число покрасок): `idx.<база>`, `pat.<база>`,
//!   `sep.<запасное>`, `devn.<запасное>`, `nchan.<запасное>` — и с непереводимой базой или
//!   запасным (`dgray`, `dcmyk` — Device без `/Default*` потока, `dgrayd`, `dcmykd`, `rgbd` —
//!   с ним, `rgb`, `icc1`, `icc3`, `icc4`, `iccp` (= P), `icclab` (ICCBased с профилем Lab),
//!   `lab`, `cal`, `idx`, `sep`, `devn`, `pat`, `other`); `idxhi` — наибольшее hival + 1,
//!   `idxshort` — таблица короче (hival + 1)·m; `fn0`, `fn2`, `fn3`, `fn4`, `fnx` — тип функции
//!   запасного; `nmax` — наибольшее n DeviceN; `nsamp` — n от 7 до 20 (`transform.sampled`),
//!   `nbig` — n > 20; `proc.<вид>` — `/Process /ColorSpace` DeviceN (вид — как у запасного);
//!   `colorants` — записи `/Colorants` с переводимым запасным, `col.<запасное>` — по видам;
//!   признаки отказов П1б п. 4: `alab` — переводимое запасное или запись `/Colorants` с
//!   профилем Lab, `procbad` — `/Process` не DeviceCMYK и не P; `opm1b` — узор с переводимой
//!   базой под действующим флагом наложения и `OPM 1` (верхняя граница, бриф П1б,
//!   «Наложение»); `image1b`, `shading1b` — изображение и шейдинг в пространстве П1б с
//!   переводом (п. 7); `mask`, `maskres`, `context` считают и виды П1б;
//! - документ: `oi` — output intent с профилем ≠ P (число), `pdfx`, `pdfa` — заявления
//!   (`/GTS_PDFXVersion`; XMP — по URI пространств имён, Т10); аннотации страницы — `da`,
//!   `mk`, `c`, `ic` (записи `/DA`, `/MK`, `/C`, `/IC`);
//! - `error` — отказ открытия или прогона (код).
//!
//! Модель (S1-72 П1, бриф п. 12): `transform_census [--model cmyk|gray|rgb] [--p <профиль>]
//! <список>`; по умолчанию `cmyk` (вывод прежний байт в байт), P — встроенный CMYK, у `gray` —
//! `sGrey-v4.icc`, у `rgb` — `sRGB.icc` (`crates/ifpdf-color/profiles/`). Виды — по модели
//! (свои, не из крейта; S1-72 `design.md`, Р2): у `gray` и `rgb` ещё `cmyk` (DeviceCMYK),
//! `calcmyk` (CalCMYK), `cmykop` (`k`/`K`), `cmykcs` (`/DeviceCMYK cs`); у `rgb` DeviceRGB,
//! `rg` и `/DeviceRGB cs` не считаются; `iccp` — ICCBased с N модели и профилем P;
//! DeviceGray вне `/Default*` не переводится ни одной моделью. `opm` у `gray` и `rgb` — покраска
//! под действующим флагом наложения при любом `OPM` («наложение», бриф п. 12: такие страницы —
//! без ворот). Потоки без вызовов (`…rgb`) — переводимое по модели.
//!
//! Столбцы П1в (бриф П1в, шаг 0в; группа — `/Group` страницы, формы, вида аннотации вне
//! масок; пространство — `/CS`, без него `/ColorSpace`):
//! - `grp.<место>.<пространство>` — входы в группы с пространством: место `page`, `formi`
//!   (форма с `/I true`), `formn` (без него), `lex` (поток без вызовов, по потоку);
//!   пространство `dgray`, `drgb`, `dcmyk` (Device; с суффиксом `d` — под `/Default*` своего
//!   семейства в ресурсах содержимого группы, у формы без своих — вызывающего), `icc1`,
//!   `icc3`, `icc4` (≠ P), `icc1p`, `icc3p`, `icc4p` (N модели и профиль P), `cal`, `lab`,
//!   `other`; `grpcsonly` — пространство только из `/ColorSpace`; действующая группа —
//!   страницы (при любом `/I`) и изолированной формы (п. 1);
//! - признаки отказов П1в: `grpcie` — перевод (покраска, изображение, шейдинг), у которого
//!   ближайшая действующая группа CIE с N модели (Device-группы не прерывают) ≠ P (Т6 (а),
//!   `Keep`); `grpdef` — действующая группа с Device-пространством под `/Default*` его
//!   семейства или группа ≠ имени Device модели под `/Default*` модели (верхняя граница:
//!   переводимость `/Default*` не проверяется); `grpmask` — словарь группы или поток формы,
//!   которые `Replace` правит, достижимые из мягкой маски; `grpopm` — DeviceCMYK под флагом
//!   и `OPM 1` в ближайшей действующей группе, которую `Replace` делает DeviceCMYK (только
//!   `cmyk`); `grpdev` — покраска в Device-пространстве модели под ближайшей CIE-группой
//!   модели ≠ P; `keepshared` — потоки с переводом вне области `KeepContent` (группа ≠ цели и
//!   всё внутри) и словари ресурсов с переводимым пространством вне её, исполненные и в ней;
//!   `keepinh` — покраска в области переводимым цветом, установленным до входа в неё (Т6
//!   (г)); `maskinh` — то же в мягкой маске (`QUEUE.md` 2026-12-05);
//! - наложение (`cmyk`): `opm.path`, `opm.text`, `opm.do`, `opm.bi` — `opm` по видам
//!   (трафарет — `Do` или `BI`); `opmicc` — ICCBased = P под флагом и `OPM 1`; `opmidx` —
//!   Indexed с переводимой базой там же (верхняя граница: нуль элемента не проверяется);
//!   `opmsc` — места установки цвета под правилом `Visible`, где правка установки
//!   невозможна (после неё до установки пространства канала — `sc`/`scn` канала, форма или
//!   глиф Type 3; или та же установка красит и вне правила); `opmlex` — поток без вызовов с
//!   переводимым цветом и `gs` с `/OPM 1` (лексически); `grpmaskgwg` — группы в мягких
//!   масках с `/CS` ≠ DeviceCMYK (у `/G` маски Luminosity — и ≠ DeviceGray; GWG 2015 §4.25).
//!
//! Плашки через API (бриф П1г, шаг 2а): `--inks <шаблоны>` (через запятую; `all` —
//! `Convert { inks: ["*"] }`). У страниц с плашками (`sep`, `devn`, `nchan`) — страница-документ
//! (прочие страницы сняты, как у стенда), план `ifpdf_inks::plan_to` с правилом «ICC в файле =
//! P» (`ifpdf_transform::same_profile`, P переписи) и `run` с планом стенда (`cmyk`, `Keep`) и
//! `inks`, без рендера:
//! - `inkdef.<выход>` — заменяемые записи `/ColorSpace` по виду выхода (`cmyk`, `procn`,
//!   `gray`, `alt` — запасное как есть), `inkimg.<выход>`, `inksh.<выход>` — изображения и
//!   шейдинги; `inkcol` — заменяемые DeviceN с непустым `/Colorants` (верхняя граница
//!   записей П1б); `inkplanerr=<код>` — отказ плана;
//! - `inkrun=ok` или `inkrun=<код>`; при отказе `inkref.<вид>=1` — виды из текста отказа
//!   (без приставки «not supported yet: », через `; `, пробелы — `_`).
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::ExitCode;
use std::sync::OnceLock;

use ifpdf_content::edit::{OpTarget, each_operator, resolve, resolve_dict};
use ifpdf_content::{
    Color, ColorSpace, Flow, GState, Interpreter, Lookup, Operator, Options, Paint, PaintKind,
    Scope, Sink, Src,
};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Category, Dict, Document, Limits, ObjId, Object, Page};

/// Предел распаковки профиля и XMP переписи.
const DECODE: usize = 64 << 20;

/// Модель переписи (S1-72 П1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Model {
    Cmyk,
    Gray,
    Rgb,
}

impl Model {
    fn parse(text: &str) -> Option<Model> {
        match text {
            "cmyk" => Some(Model::Cmyk),
            "gray" => Some(Model::Gray),
            "rgb" => Some(Model::Rgb),
            _ => None,
        }
    }

    /// Число компонент Device-пространства модели.
    fn components(self) -> u8 {
        match self {
            Model::Cmyk => 4,
            Model::Gray => 1,
            Model::Rgb => 3,
        }
    }

    /// P по умолчанию: встроенный CMYK, `sGrey-v4`, `sRGB`.
    pub(crate) fn default_p(self) -> &'static [u8] {
        match self {
            Model::Cmyk => ifpdf_color::builtin_cmyk_profile(),
            Model::Gray => include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc"),
            Model::Rgb => include_bytes!("../../ifpdf-color/profiles/sRGB.icc"),
        }
    }
}

/// Модель и P прогона.
pub(crate) struct Target {
    pub(crate) model: Model,
    pub(crate) p: Vec<u8>,
}

static TARGET: OnceLock<Target> = OnceLock::new();

/// Шаблоны `--inks` (бриф П1г, шаг 2а); `None` — ключа нет.
static INKS: OnceLock<Option<Vec<String>>> = OnceLock::new();

/// `--run` (бриф П1д–П3, шаг 0.2): `run` стенда на каждой странице-документе.
static RUN: OnceLock<bool> = OnceLock::new();

/// Шаблоны `--inks`: `all` — `["*"]`, иначе через запятую.
pub(crate) fn inks() -> Option<&'static [String]> {
    INKS.get_or_init(|| None).as_deref()
}

/// Задать модель и P до первой переписи; повтор не действует.
pub(crate) fn set_target(model: Model, p: Option<Vec<u8>>) {
    let p = p.unwrap_or_else(|| model.default_p().to_vec());
    let _ = TARGET.set(Target { model, p });
}

pub(crate) fn target() -> &'static Target {
    TARGET.get_or_init(|| Target {
        model: Model::Cmyk,
        p: Model::Cmyk.default_p().to_vec(),
    })
}

/// Ключи `--model <модель>` и `--p <профиль>` и путь списка; `Err` — текст отказа.
pub(crate) fn args() -> Result<(Model, Option<Vec<u8>>, String), String> {
    let mut model = Model::Cmyk;
    let mut p = None;
    let mut list = None;
    let mut inks = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model" => {
                let value = args.next().unwrap_or_default();
                model = Model::parse(&value).ok_or(format!("--model {value}"))?;
            }
            "--p" => {
                let path = args.next().unwrap_or_default();
                p = Some(std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?);
            }
            "--inks" => {
                let value = args.next().unwrap_or_default();
                let patterns: Vec<String> = match value.as_str() {
                    "all" => vec!["*".to_string()],
                    _ => value.split(',').map(str::to_string).collect(),
                };
                if patterns.iter().any(String::is_empty) {
                    return Err(format!("--inks {value}"));
                }
                inks = Some(patterns);
            }
            "--run" => {
                let _ = RUN.set(true);
            }
            // Ключ стенда (`transform_stand`, П1в): перепись его значение не читает.
            "--blend" => {
                args.next();
            }
            _ if list.is_none() => list = Some(arg),
            _ => return Err(format!("лишний аргумент {arg}")),
        }
    }
    let _ = INKS.set(inks);
    Ok((model, p, list.ok_or("нет списка")?))
}

fn main() -> ExitCode {
    let (model, p, list) = match args() {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!(
                "transform_census [--model cmyk|gray|rgb] [--p <профиль>] [--inks <шаблоны>] \
                 <список метка\\tпуть>: {e}"
            );
            return ExitCode::from(2);
        }
    };
    set_target(model, p);
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("{list}: {e}");
            return ExitCode::from(2);
        }
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in text.lines() {
        let Some((label, path)) = line.split_once('\t') else {
            continue;
        };
        for row in file(label, path) {
            let _ = writeln!(out, "{row}");
        }
    }
    ExitCode::SUCCESS
}

/// Распакованные байты потока объекта `id`.
fn decoded(doc: &Document, id: ObjId) -> Option<Vec<u8>> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(DECODE);
    doc.decode(stream, DECODE, &mut work, |chunk| {
        bytes.extend_from_slice(chunk)
    })
    .ok()?;
    Some(bytes)
}

/// Сведения документа: столбцы на все страницы.
struct DocFacts {
    oi: usize,
    pdfx: bool,
    pdfa: bool,
    needapp: bool,
}

fn doc_facts(doc: &Document) -> DocFacts {
    let p = ifpdf_color::builtin_cmyk_profile();
    let mut oi = 0;
    if let Ok(read) = doc.output_intents() {
        for intent in &read.value {
            let same = intent
                .profile
                .and_then(|id| decoded(doc, id))
                .is_some_and(|bytes| bytes == p);
            if intent.profile.is_some() && !same {
                oi += 1;
            }
        }
    }
    let catalog = doc.catalog();
    let xmp = catalog
        .get(b"Metadata")
        .and_then(Object::as_ref_id)
        .and_then(|id| decoded(doc, id))
        .unwrap_or_default();
    let has = |needle: &[u8]| xmp.windows(needle.len()).any(|w| w == needle);
    let pdfx = doc
        .info()
        .is_some_and(|info| info.get(b"GTS_PDFXVersion").is_some())
        || has(b"http://www.npes.org/pdfx/ns/id/");
    let pdfa = has(b"http://www.aiim.org/pdfa/ns/id/");
    let needapp = catalog
        .get(b"AcroForm")
        .and_then(|form| resolve_dict(doc, form).ok().flatten())
        .and_then(|form| form.get(b"NeedAppearances").cloned())
        .and_then(|value| resolve(doc, &value).ok().flatten())
        .is_some_and(|value| value == Object::Bool(true));
    DocFacts {
        oi,
        pdfx,
        pdfa,
        needapp,
    }
}

/// Строки страниц одного файла.
fn file(label: &str, path: &str) -> Vec<String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return vec![format!("{label}\t0\terror=io")],
    };
    let bytes = Bytes::from(bytes);
    let doc = match Document::open(bytes.clone(), &Limits::default()) {
        Ok(doc) => doc,
        Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
    };
    let mut rows = rows(label, &doc);
    inks_columns(&doc, &mut rows);
    if let Some(patterns) = inks() {
        inks_api_columns(&bytes, doc.page_count(), patterns, &mut rows);
    }
    if RUN.get().copied().unwrap_or(false) {
        run_columns(&bytes, doc.page_count(), &mut rows);
    }
    rows
}

/// Отказы `run` стенда (`cmyk`, `Keep`, `Flate`, без `inks`) по страницам-документам (бриф
/// П1д–П3, шаг 0.2): `run=ok` или `run=<код>`, при отказе `ref.<вид>=1` — виды из текста.
fn run_columns(bytes: &Bytes, count: usize, rows: &mut [String]) {
    let mut plan = inks_plan(&ifpdf_inks::Convert::default());
    plan.inks = None;
    for row in rows.iter_mut().filter(|row| !row.contains("\terror=")) {
        let Some(number) = row.split('\t').nth(1).and_then(|n| n.parse::<usize>().ok()) else {
            continue;
        };
        let doc = Document::open(bytes.clone(), &Limits::default()).and_then(|mut doc| {
            let others: Vec<usize> = (1..=count).filter(|n| *n != number).collect();
            doc.remove_pages(&others).map(|_| doc)
        });
        let mut doc = match doc {
            Ok(doc) => doc,
            Err(e) => {
                row.push_str(&format!("\trun=open.{}", e.kind.code()));
                continue;
            }
        };
        match ifpdf_transform::run(&mut doc, &plan, &ifpdf_transform::Limits::default()) {
            Ok(_) => row.push_str("\trun=ok"),
            Err(e) => {
                row.push_str(&format!("\trun={}", e.code));
                let text = e
                    .message
                    .strip_prefix("not supported yet: ")
                    .unwrap_or(&e.message);
                let kinds: BTreeSet<String> = text
                    .split("; ")
                    .map(|kind| kind.split_whitespace().collect::<Vec<_>>().join("_"))
                    .collect();
                for kind in kinds {
                    row.push_str(&format!("\tref.{kind}=1"));
                }
            }
        }
    }
}

/// Строка страницы с плашками (`sep`, `devn`, `nchan`).
fn has_spots(row: &str) -> bool {
    row.split('\t').skip(2).any(|field| {
        ["sep.", "devn.", "nchan."]
            .iter()
            .any(|prefix| field.starts_with(prefix))
    })
}

/// План `run` стенда (`cmyk`, `Keep`, P переписи) с `inks`.
fn inks_plan(convert: &ifpdf_inks::Convert) -> ifpdf_transform::Plan {
    use std::sync::Arc;
    let sources = ifpdf_transform::Sources::new(
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
        Arc::from(ifpdf_color::builtin_cmyk_profile()),
    );
    let mut target = ifpdf_transform::ColorTarget::new(Arc::from(&target().p[..]), sources);
    target.output_intent = Some(ifpdf_transform::OutputIntentRule::Keep);
    target.blend = Some(ifpdf_transform::Blend::Keep);
    target.image_encode = Some(ifpdf_transform::ImageEncode::Flate);
    let mut plan = ifpdf_transform::Plan::default();
    plan.colors = Some(target);
    plan.inks = Some(convert.clone());
    plan
}

/// Столбцы плашек через API (шаг 2а) у строк страниц с плашками.
fn inks_api_columns(bytes: &Bytes, count: usize, patterns: &[String], rows: &mut [String]) {
    let convert = ifpdf_inks::Convert {
        inks: patterns.to_vec(),
        ..Default::default()
    };
    let plan = inks_plan(&convert);
    for row in rows.iter_mut().filter(|row| has_spots(row)) {
        let Some(number) = row.split('\t').nth(1).and_then(|n| n.parse::<usize>().ok()) else {
            continue;
        };
        let fields = inks_page(bytes, count, number, &convert, &plan);
        for field in fields {
            row.push('\t');
            row.push_str(&field);
        }
    }
}

/// Столбцы страницы `number`: план и `run` на странице-документе.
fn inks_page(
    bytes: &Bytes,
    count: usize,
    number: usize,
    convert: &ifpdf_inks::Convert,
    plan: &ifpdf_transform::Plan,
) -> Vec<String> {
    let open = || -> Result<Document, String> {
        let mut doc = Document::open(bytes.clone(), &Limits::default())
            .map_err(|e| e.kind.code().to_string())?;
        let others: Vec<usize> = (1..=count).filter(|n| *n != number).collect();
        doc.remove_pages(&others)
            .map_err(|e| e.kind.code().to_string())?;
        Ok(doc)
    };
    let mut doc = match open() {
        Ok(doc) => doc,
        Err(code) => return vec![format!("inkplanerr={code}")],
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let ticket = ifpdf_inks::Ticket {
        convert: Some(convert.clone()),
        ..Default::default()
    };
    let p = &target().p;
    let same = |profile: &[u8]| ifpdf_transform::same_profile(profile, p);
    match ifpdf_inks::plan_to(
        &doc,
        &ticket,
        &ifpdf_inks::Limits::default(),
        ifpdf_inks::Destination::Bytes(&same),
    ) {
        Ok(inks_plan) => {
            for replaced in inks_plan.replaced() {
                let out = match replaced.output {
                    Some(ifpdf_inks::Output::DeviceCmyk) => "cmyk",
                    Some(ifpdf_inks::Output::ProcessN) => "procn",
                    Some(ifpdf_inks::Output::DeviceGray) => "gray",
                    Some(ifpdf_inks::Output::Alternate) => "alt",
                    None => "matte",
                };
                let kind = match &replaced.place {
                    ifpdf_inks::Place::Entry { holder, path } => {
                        if colorants(&doc, *holder, path) {
                            *counts.entry("inkcol".to_string()).or_default() += 1;
                        }
                        "inkdef"
                    }
                    ifpdf_inks::Place::Image(_) => "inkimg",
                    ifpdf_inks::Place::Shading { .. } => "inksh",
                };
                *counts.entry(format!("{kind}.{out}")).or_default() += 1;
            }
        }
        Err(e) => {
            counts.insert(format!("inkplanerr={}", e.code), usize::MAX);
        }
    }
    let mut fields: Vec<String> = counts
        .into_iter()
        .map(|(key, n)| match n {
            usize::MAX => key,
            n => format!("{key}={n}"),
        })
        .collect();
    match ifpdf_transform::run(&mut doc, plan, &ifpdf_transform::Limits::default()) {
        Ok(_) => fields.push("inkrun=ok".to_string()),
        Err(e) => {
            fields.push(format!("inkrun={}", e.code));
            let text = e
                .message
                .strip_prefix("not supported yet: ")
                .unwrap_or(&e.message);
            let kinds: BTreeSet<String> = text
                .split("; ")
                .map(|kind| kind.split_whitespace().collect::<Vec<_>>().join("_"))
                .collect();
            fields.extend(kinds.into_iter().map(|kind| format!("inkref.{kind}=1")));
        }
    }
    fields
}

/// Значение записи `ifpdf-inks` (держатель и путь) — DeviceN с непустым `/Colorants`.
fn colorants(doc: &Document, holder: ObjId, path: &[ifpdf_inks::walk::Step]) -> bool {
    let mut at = doc.value(holder).ok().flatten();
    for step in path {
        at = at.and_then(|v| match step {
            ifpdf_inks::walk::Step::Key(name) => v.key(name.as_bytes()),
            ifpdf_inks::walk::Step::Index(index) => v.item(*index),
        });
    }
    let Some(value) = at.and_then(|v| v.object().cloned()) else {
        return false;
    };
    let Ok(Some(Object::Array(items))) = resolve(doc, &value) else {
        return false;
    };
    if items.first().and_then(Object::as_name) != Some(&b"DeviceN"[..]) {
        return false;
    }
    let Some(Ok(Some(Object::Dict(attributes)))) = items.get(4).map(|a| resolve(doc, a)) else {
        return false;
    };
    matches!(
        attributes.get(b"Colorants").map(|c| resolve(doc, c)),
        Some(Ok(Some(Object::Dict(c)))) if !c.is_empty()
    )
}

/// Столбцы П1г (бриф П1г, шаг 0а) у первой строки документа с плашками (страница с
/// `sep`, `devn` или `nchan`): перепись наложения S1-43 (`ifpdf_inks::Plan::overprint_census`
/// при `Convert { inks: ["*"] }`, правило профиля рендера — справочно) — `inkop.none`,
/// `inkop.opm1`, `inkop.other`, `inkop.mixed`, `inkop.wrapped`, `inkop.sites`; отказ плана —
/// `inkerr=<код>`.
fn inks_columns(doc: &Document, rows: &mut [String]) {
    let spots = |row: &String| {
        row.split('\t').skip(2).any(|field| {
            ["sep.", "devn.", "nchan."]
                .iter()
                .any(|prefix| field.starts_with(prefix))
        })
    };
    let Some(first) = rows.iter_mut().find(|row| spots(row)) else {
        return;
    };
    let ticket = ifpdf_inks::Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["*".to_string()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let limits = ifpdf_inks::Limits {
        overprint_census: true,
        ..Default::default()
    };
    match ifpdf_inks::plan_with(doc, &ticket, &limits) {
        Ok(plan) => {
            let c = plan.overprint_census().unwrap_or_default();
            for (key, n) in [
                ("none", c.none),
                ("opm1", c.opm1),
                ("other", c.other),
                ("mixed", c.mixed),
                ("wrapped", c.wrapped),
                ("sites", c.sites),
            ] {
                first.push_str(&format!("\tinkop.{key}={n}"));
            }
        }
        Err(e) => first.push_str(&format!("\tinkerr={}", e.code)),
    }
}

/// Строки переписи открытого документа (стенд зовёт её на выходе перевода: «осталось не
/// CMYK»).
pub(crate) fn rows(label: &str, doc: &Document) -> Vec<String> {
    let options = Options {
        annotations: true,
        ..Options::default()
    };
    let interpreter = match Interpreter::new(doc, options) {
        Ok(read) => read.value,
        Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
    };
    let facts = doc_facts(doc);
    let mut census = Census::new(doc);
    let mut pages: Vec<(usize, Result<Counts, String>)> = Vec::new();
    for number in 1..=doc.page_count() {
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            Some(Err(e)) => {
                pages.push((number, Err(e.kind.code().to_string())));
                continue;
            }
            None => continue,
        };
        let defaults = census.defaults_of(page.resources());
        census.start(number, defaults);
        let result = interpreter.run(&page, &mut census);
        let mut counts = std::mem::take(&mut census.counts);
        match result {
            Ok(outcome) => {
                counts.add("default", outcome.default_applied.len());
                uncalled(doc, &page, &census.entered, &mut counts);
                annotation_entries(&page, &mut counts);
                pages.push((number, Ok(counts)));
            }
            Err(e) => pages.push((number, Err(e.kind.code().to_string()))),
        }
    }
    let conflicted = census.conflicts();
    let (mask, maskres) = census.mask_pages();
    let [grpmask, keepshared, opmsc] = census.p1v_pages();
    let [imctx, shctx, formctx] = census.p2_contexts();
    pages
        .into_iter()
        .map(|(number, result)| {
            let mut fields = vec![label.to_string(), number.to_string()];
            match result {
                Ok(mut counts) => {
                    counts.add("context", conflicted.get(&number).copied().unwrap_or(0));
                    counts.add("mask", mask.get(&number).copied().unwrap_or(0));
                    counts.add("maskres", maskres.get(&number).copied().unwrap_or(0));
                    for (key, map) in [
                        ("grpmask", &grpmask),
                        ("keepshared", &keepshared),
                        ("opmsc", &opmsc),
                        ("imctx", &imctx),
                        ("shctx", &shctx),
                        ("formctx", &formctx),
                    ] {
                        let n = map.get(&number).copied().unwrap_or(0);
                        if n > 0 {
                            counts.add(key, n);
                        }
                    }
                    counts.add("oi", facts.oi);
                    counts.add("pdfx", usize::from(facts.pdfx));
                    counts.add("pdfa", usize::from(facts.pdfa));
                    counts.add("needapp", usize::from(facts.needapp));
                    fields.extend(counts.0.iter().map(|(k, v)| format!("{k}={v}")));
                }
                Err(code) => fields.push(format!("error={code}")),
            }
            fields.join("\t")
        })
        .collect()
}

/// Счётчики страницы по имени столбца (порядок — по имени).
#[derive(Default)]
struct Counts(BTreeMap<String, usize>);

impl Counts {
    fn add(&mut self, key: &str, n: usize) {
        *self.0.entry(key.to_string()).or_insert(0) += n;
    }

    fn max(&mut self, key: &str, n: usize) {
        let slot = self.0.entry(key.to_string()).or_insert(0);
        *slot = (*slot).max(n);
    }
}

/// Вид области прохода.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    Plain,
    Mask,
    /// Глиф `d1` или ячейка `PaintType 2`: цвет задаёт вызывающий.
    Uncolored,
}

/// Контексты места (намерение, источник) и страницы, где место исполнялось.
type Contexts = (BTreeSet<(Vec<u8>, String)>, BTreeSet<usize>);

/// Место оператора: поток и смещение.
type Place = (ObjId, u64);

/// Действующая группа уровня (п. 1 брифа П1в).
#[derive(Clone, Copy)]
struct Grp {
    /// Имя Device-пространства модели: `Replace` её не трогает.
    device: bool,
    /// CIE с N модели: `Some(профиль P)`.
    cie: Option<bool>,
}

/// Уровень прохода: вид области, объект и признаки П1в.
#[derive(Clone)]
struct Level {
    frame: Frame,
    group: Option<Grp>,
    /// `/Default*` ресурсов содержимого уровня (Gray, RGB, CMYK).
    defaults: [bool; 3],
    /// Отметка входа в область `KeepContent` (у неё и вложенных).
    region: Option<u64>,
    /// Отметка входа в мягкую маску.
    mask: Option<u64>,
    /// Места установки цвета (заливка, обводка) с последней установки пространства канала.
    open: [Vec<Place>; 2],
    saved: Vec<[Vec<Place>; 2]>,
}

struct Census<'d> {
    doc: &'d Document,
    page: usize,
    counts: Counts,
    frames: Vec<Level>,
    /// Отметка — число операторов прохода; у места установки цвета — последнее исполнение.
    tick: u64,
    set_tick: BTreeMap<Place, u64>,
    /// `/Default*` ресурсов страницы.
    page_defaults: [bool; 3],
    /// Группа страницы: виды аннотаций рисуются в её пространстве.
    page_group: (Option<Grp>, Option<u64>),
    /// Места установки под правилом `Visible`, с покраской вне правила, с правкой невозможной.
    rule_places: BTreeMap<Place, BTreeSet<usize>>,
    plain_places: BTreeSet<Place>,
    bad_places: BTreeSet<Place>,
    /// Что правит `Replace` (поток формы, косвенный словарь группы) и что достижимо из масок.
    edit_objs: BTreeMap<ObjId, BTreeSet<usize>>,
    mask_objs: BTreeSet<ObjId>,
    /// Потоки и ресурсы: в области `KeepContent` и с переводом вне её.
    kc_objs: BTreeSet<ObjId>,
    out_objs: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Формы, вошедшие в проход страницы.
    entered: BTreeSet<ObjId>,
    /// Профиль ICCBased равен P — по номеру объекта профиля.
    same_p: BTreeMap<ObjId, bool>,
    /// Профиль ICCBased — Lab, по номеру объекта профиля.
    lab: BTreeMap<ObjId, bool>,
    /// `/Default*` по словарю ресурсов (или его держателю).
    defaults: BTreeMap<ObjId, [bool; 3]>,
    /// `/UseBlackPtComp` в ресурсах — по объекту словаря ресурсов (или его держателю).
    ubpc: BTreeMap<ObjId, bool>,
    /// Место установки цвета → контексты (намерение, источник) и страницы.
    places: BTreeMap<(ObjId, u64), Contexts>,
    mask_streams: BTreeSet<ObjId>,
    free_streams: BTreeMap<ObjId, BTreeSet<usize>>,
    mask_res: BTreeSet<ObjId>,
    free_res: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Вызванных форм в стеке прохода (`formdepth`, бриф П1г, п. 6).
    forms: usize,
    /// Изображения-XObject и косвенные шейдинги в переводимом пространстве → контексты
    /// (намерение, источник) и страницы (бриф П1д–П3, шаг 0.2: `imctx`, `shctx`).
    image_ctx: BTreeMap<ObjId, Contexts>,
    shading_ctx: BTreeMap<ObjId, Contexts>,
}

impl<'d> Census<'d> {
    fn new(doc: &'d Document) -> Self {
        Census {
            doc,
            page: 0,
            counts: Counts::default(),
            frames: Vec::new(),
            tick: 0,
            set_tick: BTreeMap::new(),
            page_defaults: [false; 3],
            page_group: (None, None),
            rule_places: BTreeMap::new(),
            plain_places: BTreeSet::new(),
            bad_places: BTreeSet::new(),
            edit_objs: BTreeMap::new(),
            mask_objs: BTreeSet::new(),
            kc_objs: BTreeSet::new(),
            out_objs: BTreeMap::new(),
            entered: BTreeSet::new(),
            same_p: BTreeMap::new(),
            lab: BTreeMap::new(),
            defaults: BTreeMap::new(),
            ubpc: BTreeMap::new(),
            places: BTreeMap::new(),
            mask_streams: BTreeSet::new(),
            free_streams: BTreeMap::new(),
            mask_res: BTreeSet::new(),
            free_res: BTreeMap::new(),
            forms: 0,
            image_ctx: BTreeMap::new(),
            shading_ctx: BTreeMap::new(),
        }
    }

    fn start(&mut self, page: usize, defaults: [bool; 3]) {
        self.page = page;
        self.frames.clear();
        self.forms = 0;
        self.entered.clear();
        self.page_defaults = defaults;
        self.page_group = (None, None);
    }

    fn frame(&self) -> Frame {
        if self.frames.iter().any(|l| l.frame == Frame::Mask) {
            Frame::Mask
        } else {
            self.frames.last().map_or(Frame::Plain, |l| l.frame)
        }
    }

    /// Уровень, вложенный в верхний: `/Default*`, область и маска — его.
    fn child(&self, frame: Frame) -> Level {
        let top = self.frames.last();
        Level {
            frame,
            group: None,
            defaults: top.map_or(self.page_defaults, |l| l.defaults),
            region: top.and_then(|l| l.region),
            mask: top.and_then(|l| l.mask),
            open: [Vec::new(), Vec::new()],
            saved: Vec::new(),
        }
    }

    /// Ближайшая действующая группа CIE с N модели: `Some(= P)` (Т6 (а)).
    fn chain(&self) -> Option<bool> {
        self.frames
            .iter()
            .rev()
            .filter_map(|l| l.group)
            .find_map(|g| g.cie)
    }

    /// Ближайшая действующая группа (пространство смешения покраски).
    fn blend_group(&self) -> Option<Grp> {
        self.frames.iter().rev().find_map(|l| l.group)
    }

    fn is_p(&mut self, n: u8, profile: &Src) -> bool {
        let target = target();
        if target.model != Model::Cmyk && n != target.model.components() {
            return false;
        }
        let Some(id) = profile.value().and_then(|v| v.id()) else {
            return false;
        };
        if let Some(same) = self.same_p.get(&id) {
            return *same;
        }
        let same = decoded(self.doc, id).is_some_and(|b| b == target.p);
        self.same_p.insert(id, same);
        same
    }

    /// Вид пространства: `Some((столбец, П1а))`; `None` — не переводится.
    fn kind(&mut self, space: &ColorSpace) -> Option<(&'static str, bool)> {
        let model = target().model;
        Some(match space {
            ColorSpace::DeviceRGB if model == Model::Rgb => return None,
            ColorSpace::DeviceRGB => ("rgb", true),
            ColorSpace::DeviceCMYK if model != Model::Cmyk => ("cmyk", true),
            ColorSpace::CalCMYK(_) if model != Model::Cmyk => ("calcmyk", true),
            ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) => ("cal", true),
            ColorSpace::Lab(_) => ("lab", true),
            ColorSpace::IccBased { n, profile, .. } => {
                if self.is_p(*n, profile) {
                    ("iccp", true)
                } else {
                    match n {
                        1 => ("icc1", true),
                        3 => ("icc3", true),
                        _ => ("icc4", true),
                    }
                }
            }
            ColorSpace::Indexed { base, .. } => {
                self.kind(base)?;
                ("indexed", false)
            }
            ColorSpace::Pattern { base: Some(base) } => {
                self.kind(base)?;
                ("patbase", false)
            }
            ColorSpace::Separation { alternate, .. } => {
                self.kind(alternate)?;
                ("sep", false)
            }
            ColorSpace::DeviceN {
                alternate,
                nchannel,
                ..
            } => {
                self.kind(alternate)?;
                (if *nchannel { "nchan" } else { "devn" }, false)
            }
            _ => return None,
        })
    }

    /// Профиль ICCBased — Lab (заголовок ICC.1, байты 16–19 `Lab `).
    fn is_lab(&mut self, profile: &Src) -> bool {
        let Some(id) = profile.value().and_then(|v| v.id()) else {
            return false;
        };
        if let Some(lab) = self.lab.get(&id) {
            return *lab;
        }
        let lab = decoded(self.doc, id).is_some_and(|b| b.get(16..20) == Some(b"Lab "));
        self.lab.insert(id, lab);
        lab
    }

    /// `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` в ресурсах потока.
    fn defaults_of(&mut self, resources: &ifpdf_model::Resources<'_>) -> [bool; 3] {
        let key = resources
            .id()
            .or_else(|| resources.holder())
            .unwrap_or(ObjId { num: 0, r#gen: 0 });
        if let Some(found) = self.defaults.get(&key) {
            return *found;
        }
        let mut found = [false; 3];
        if let Ok(read) = resources.entries(Category::ColorSpace) {
            for (name, _) in read.value.iter() {
                match name.as_bytes() {
                    b"DefaultGray" => found[0] = true,
                    b"DefaultRGB" => found[1] = true,
                    b"DefaultCMYK" => found[2] = true,
                    _ => {}
                }
            }
        }
        self.defaults.insert(key, found);
        found
    }

    /// Вид базы или запасного пространства для столбцов П1б.
    fn alt(&mut self, space: &ColorSpace, defaults: [bool; 3]) -> &'static str {
        match space {
            ColorSpace::DeviceGray if defaults[0] => "dgrayd",
            ColorSpace::DeviceGray => "dgray",
            ColorSpace::DeviceRGB if defaults[1] => "rgbd",
            ColorSpace::DeviceRGB => "rgb",
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) if defaults[2] => "dcmykd",
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => "dcmyk",
            ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) => "cal",
            ColorSpace::Lab(_) => "lab",
            ColorSpace::IccBased { n, profile, .. } => {
                if self.is_p(*n, profile) {
                    "iccp"
                } else if self.is_lab(profile) {
                    "icclab"
                } else {
                    match n {
                        1 => "icc1",
                        3 => "icc3",
                        _ => "icc4",
                    }
                }
            }
            ColorSpace::Indexed { .. } => "idx",
            ColorSpace::Separation { .. } => "sep",
            ColorSpace::DeviceN { .. } => "devn",
            ColorSpace::Pattern { .. } => "pat",
        }
    }

    /// Запасное переводится (бриф П1б, п. 4, «Переводимое пространство»).
    fn alt_translates(key: &str) -> bool {
        !matches!(key, "dgray" | "dcmyk" | "iccp")
    }

    /// Подробности видов П1б (шапка, «подробности видов П1б»).
    fn detail(&mut self, space: &ColorSpace, resources: &ifpdf_model::Resources<'_>, depth: usize) {
        if depth > 4 {
            return;
        }
        let defaults = self.defaults_of(resources);
        match space {
            ColorSpace::Indexed {
                base,
                hival,
                lookup,
            } => {
                let key = self.alt(base, defaults);
                self.counts.add(&format!("idx.{key}"), 1);
                self.counts.max("idxhi", usize::from(*hival) + 1);
                let need = (usize::from(*hival) + 1) * base.components();
                if self.table_len(lookup).is_some_and(|len| len < need) {
                    self.counts.add("idxshort", 1);
                }
                self.detail(base, resources, depth + 1);
            }
            ColorSpace::Pattern { base: Some(base) } => {
                let key = self.alt(base, defaults);
                self.counts.add(&format!("pat.{key}"), 1);
                self.detail(base, resources, depth + 1);
            }
            ColorSpace::Separation {
                alternate, tint, ..
            } => {
                let key = self.alt(alternate, defaults);
                self.counts.add(&format!("sep.{key}"), 1);
                if key == "icclab" {
                    self.counts.add("alab", 1);
                }
                if Self::alt_translates(key) {
                    let kind = self.function_type(tint);
                    self.counts.add(kind, 1);
                }
            }
            ColorSpace::DeviceN {
                names,
                alternate,
                tint,
                attributes,
                nchannel,
                ..
            } => {
                let key = self.alt(alternate, defaults);
                let prefix = if *nchannel { "nchan" } else { "devn" };
                self.counts.add(&format!("{prefix}.{key}"), 1);
                if key == "icclab" {
                    self.counts.add("alab", 1);
                }
                let n = names.len();
                self.counts.max("nmax", n);
                if Self::alt_translates(key) {
                    let kind = self.function_type(tint);
                    self.counts.add(kind, 1);
                    if n > 20 {
                        self.counts.add("nbig", 1);
                    } else if n >= 7 {
                        self.counts.add("nsamp", 1);
                    }
                }
                if let Some(attributes) = attributes {
                    self.attributes(attributes, defaults);
                }
            }
            _ => {}
        }
    }

    /// Длина таблицы Indexed: строка или поток (распакованный).
    fn table_len(&self, lookup: &Src) -> Option<usize> {
        if let Some(id) = lookup.value().and_then(|v| v.id())
            && let Some(bytes) = decoded(self.doc, id)
        {
            return Some(bytes.len());
        }
        match lookup.object()? {
            Object::Str(bytes) => Some(bytes.len()),
            _ => None,
        }
    }

    /// Столбец типа функции запасного.
    fn function_type(&self, tint: &Src) -> &'static str {
        let dict = tint
            .value()
            .and_then(|v| v.id())
            .and_then(|id| stream_dict(self.doc, id))
            .or_else(|| tint.object().and_then(|o| dict_of(self.doc, o)));
        match dict
            .as_ref()
            .and_then(|d| d.get(b"FunctionType"))
            .and_then(Object::as_int)
        {
            Some(0) => "fn0",
            Some(2) => "fn2",
            Some(3) => "fn3",
            Some(4) => "fn4",
            _ => "fnx",
        }
    }

    /// `/Process` и `/Colorants` атрибутов DeviceN (табл. 70, 71).
    fn attributes(&mut self, attributes: &Src, defaults: [bool; 3]) {
        let Some(dict) = attributes.object().and_then(|o| dict_of(self.doc, o)) else {
            return;
        };
        if let Some(process) = dict.get(b"Process").and_then(|v| dict_of(self.doc, v))
            && let Some(space) = process.get(b"ColorSpace")
        {
            let key = self.space_key(space, defaults);
            self.counts.add(&format!("proc.{key}"), 1);
            if !matches!(key, "dcmyk" | "iccp") {
                self.counts.add("procbad", 1);
            }
        }
        if let Some(colorants) = dict.get(b"Colorants").and_then(|v| dict_of(self.doc, v)) {
            for (_, value) in colorants.iter() {
                let value = resolve(self.doc, value)
                    .ok()
                    .flatten()
                    .unwrap_or(Object::Null);
                let alternate = match &value {
                    Object::Array(items) => items.get(2).cloned(),
                    _ => None,
                };
                let Some(alternate) = alternate else {
                    continue;
                };
                let key = self.space_key(&alternate, defaults);
                self.counts.add(&format!("col.{key}"), 1);
                if key == "icclab" {
                    self.counts.add("alab", 1);
                }
                if Self::alt_translates(key) {
                    self.counts.add("colorants", 1);
                }
            }
        }
    }

    /// Вид пространства по значению файла (записи атрибутов): как [`Census::alt`].
    fn space_key(&mut self, value: &Object, defaults: [bool; 3]) -> &'static str {
        let value = resolve(self.doc, value)
            .ok()
            .flatten()
            .unwrap_or(Object::Null);
        let family = match &value {
            Object::Name(n) => Some(n.as_bytes().to_vec()),
            Object::Array(items) => items.first().and_then(Object::as_name).map(<[u8]>::to_vec),
            _ => None,
        };
        match family.as_deref() {
            Some(b"DeviceGray" | b"G") => {
                if defaults[0] {
                    "dgrayd"
                } else {
                    "dgray"
                }
            }
            Some(b"DeviceRGB" | b"RGB") => {
                if defaults[1] {
                    "rgbd"
                } else {
                    "rgb"
                }
            }
            Some(b"DeviceCMYK" | b"CMYK") => {
                if defaults[2] {
                    "dcmykd"
                } else {
                    "dcmyk"
                }
            }
            Some(b"CalGray" | b"CalRGB") => "cal",
            Some(b"Lab") => "lab",
            Some(b"ICCBased") => {
                let id = match &value {
                    Object::Array(items) => items.get(1).and_then(Object::as_ref_id),
                    _ => None,
                };
                let bytes = id.and_then(|id| decoded(self.doc, id));
                match bytes {
                    Some(b) if b == ifpdf_color::builtin_cmyk_profile() => "iccp",
                    Some(b) if b.get(16..20) == Some(b"Lab ") => "icclab",
                    Some(b) => match b.get(16..20) {
                        Some(b"GRAY") => "icc1",
                        Some(b"CMYK") => "icc4",
                        _ => "icc3",
                    },
                    None => "other",
                }
            }
            _ => "other",
        }
    }

    /// Подпись источника: вид и объект профиля (для `context`).
    fn source(space: &ColorSpace) -> String {
        let id = |src: &Src| src.value().and_then(|v| v.id()).map_or(0, |id| id.num);
        match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                Self::source(base)
            }
            ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
                Self::source(alternate)
            }
            ColorSpace::DeviceRGB => "rgb".into(),
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => "cmyk".into(),
            ColorSpace::CalGray(s) | ColorSpace::CalRGB(s) | ColorSpace::Lab(s) => {
                format!("cie{}", id(s))
            }
            ColorSpace::IccBased { profile, .. } => format!("icc{}", id(profile)),
            _ => "other".into(),
        }
    }

    /// Покраска цветом `color` (заливка или обводка) в состоянии `state`.
    #[allow(clippy::too_many_arguments)]
    fn used(
        &mut self,
        color: &Color<'_>,
        state: &GState<'_>,
        fill: bool,
        stream: Option<ObjId>,
        resources: &ifpdf_model::Resources<'_>,
        what: &str,
    ) {
        // Узор типа 2 (§8.7.4.2): шейдинг в переводимом пространстве — `shading`, как `sh`
        // (бриф П1б, п. 7; ревью диффа, рд6).
        if let Some(pattern) = color.pattern.as_ref()
            && let Some((space, _)) = pattern.shading.as_ref()
            && let Some((cls, own)) = self.kind(space)
        {
            if let Some(shading) = pattern.pattern.key(b"Shading") {
                self.p3_shading(&shading, space, cls, &state.intent);
            }
            self.counts.add("shading", 1);
            if !own {
                self.counts.add("shading1b", 1);
            }
        }
        self.detail(&color.space, resources, 0);
        let flag = if fill {
            state.overprint.fill
        } else {
            state.overprint.stroke
        };
        let model = target().model;
        let cmyk = model == Model::Cmyk;
        // У серого и RGB — «наложение»: любая покраска под флагом (бриф S1-72, п. 12).
        if !cmyk && flag {
            self.counts.add("opm", 1);
        }
        let rule = cmyk && flag && state.overprint.mode == 1;
        let device = matches!(
            (model, color.space.as_ref()),
            (Model::Cmyk, ColorSpace::DeviceCMYK)
                | (Model::Gray, ColorSpace::DeviceGray)
                | (Model::Rgb, ColorSpace::DeviceRGB)
        );
        if device {
            if self.chain() == Some(false) {
                self.counts.add("grpdev", 1);
            }
            if rule && self.blend_group().is_some_and(|g| !g.device) {
                self.counts.add("grpopm", 1);
            }
        }
        let Some((key, own)) = self.kind(&color.space) else {
            return;
        };
        self.counts.add(key, 1);
        if self.chain() == Some(false) {
            self.counts.add("grpcie", 1);
        }
        let place = color
            .set_by
            .map(|span| (span.from.stream.id(), span.from.offset));
        if rule {
            if own {
                self.counts.add("opm", 1);
                self.counts.add(&format!("opm.{what}"), 1);
                if key == "iccp" {
                    self.counts.add("opmicc", 1);
                }
                if let Some(place) = place {
                    self.rule_places.entry(place).or_default().insert(self.page);
                }
            } else if matches!(color.space.as_ref(), ColorSpace::Pattern { .. }) {
                self.counts.add("opm1b", 1);
            } else if key == "indexed" {
                self.counts.add("opmidx", 1);
            }
        } else if own && let Some(place) = place {
            self.plain_places.insert(place);
        }
        let region = self.frames.last().and_then(|l| l.region);
        if let Some(start) = region {
            if place
                .and_then(|p| self.set_tick.get(&p))
                .is_some_and(|t| *t < start)
            {
                self.counts.add("keepinh", 1);
            }
        } else {
            for id in stream.iter().chain(place.as_ref().map(|p| &p.0)) {
                self.out_objs.entry(*id).or_default().insert(self.page);
            }
        }
        if let Some(id) = stream {
            self.free_streams.entry(id).or_default().insert(self.page);
        }
        if let Some(span) = color.set_by {
            let place = (span.from.stream.id(), span.from.offset);
            let entry = self.places.entry(place).or_default();
            entry
                .0
                .insert((state.intent.as_bytes().to_vec(), Self::source(&color.space)));
            entry.1.insert(self.page);
            self.free_streams
                .entry(span.from.stream.id())
                .or_default()
                .insert(self.page);
        }
    }

    /// Страницы с местом, у которого больше одного контекста: число мест.
    fn conflicts(&self) -> BTreeMap<usize, usize> {
        let mut pages: BTreeMap<usize, usize> = BTreeMap::new();
        for (contexts, on) in self.places.values() {
            if contexts.len() > 1 {
                for page in on {
                    *pages.entry(*page).or_insert(0) += 1;
                }
            }
        }
        pages
    }

    fn ubpc_of(&mut self, resources: &ifpdf_model::Resources<'_>) -> bool {
        let key = resources
            .id()
            .or_else(|| resources.holder())
            .unwrap_or(ObjId { num: 0, r#gen: 0 });
        if let Some(found) = self.ubpc.get(&key) {
            return *found;
        }
        let found = resources
            .entries(Category::ExtGState)
            .map(|read| {
                read.value.iter().any(|(_, value)| {
                    value
                        .dict()
                        .is_some_and(|dict| dict.get(b"UseBlackPtComp").is_some())
                })
            })
            .unwrap_or(false);
        self.ubpc.insert(key, found);
        found
    }
}

impl Sink for Census<'_> {
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let mask = self.frame() == Frame::Mask;
        let level = match scope {
            Scope::SoftMask {
                mask: soft, group, ..
            } => {
                let mut level = self.child(Frame::Mask);
                level.mask = Some(self.tick);
                self.mask_objs.extend(soft.group.id());
                if let Some(group) = group {
                    self.mask_objs.extend(group.value.id());
                    let gray = soft.subtype.as_bytes() == b"Luminosity";
                    self.gwg(group, gray);
                }
                level
            }
            Scope::Form { form, group, .. } => {
                if let Some(id) = form.id() {
                    self.entered.insert(id);
                }
                self.forms += 1;
                self.counts.max("formdepth", self.forms);
                // Форма с вызовом — места установки вызывающего правке недоступны.
                self.close_open();
                let mut level = self.child(Frame::Plain);
                if let Some(found) = ifpdf_model::Resources::of(self.doc, form)
                    .ok()
                    .and_then(|read| read.value)
                {
                    level.defaults = self.defaults_of(&found);
                }
                if mask {
                    self.mask_objs.extend(form.id());
                    if let Some(group) = group {
                        self.mask_objs.extend(group.value.id());
                        self.gwg(group, false);
                    }
                } else if let Some(group) = group {
                    self.group(group);
                    let place = if group.isolated { "formi" } else { "formn" };
                    self.grp_enter(group, place, form.id(), group.isolated, &mut level);
                }
                level
            }
            Scope::Page { group } => {
                let mut level = self.child(Frame::Plain);
                if let Some(group) = group {
                    self.group(group);
                    self.grp_enter(group, "page", None, true, &mut level);
                    self.page_group = (level.group, level.region);
                }
                level
            }
            Scope::Pattern { pattern, .. } => {
                let uncolored = pattern
                    .dict()
                    .and_then(|d| d.get(b"PaintType"))
                    .and_then(Object::as_int)
                    == Some(2);
                let frame = if uncolored {
                    Frame::Uncolored
                } else {
                    Frame::Plain
                };
                self.child(frame)
            }
            Scope::Annotation { .. } => {
                // Вид рисуется в пространстве группы страницы (табл. 145).
                let mut level = self.child(Frame::Plain);
                if level.group.is_none() && !self.frames.iter().any(|l| l.group.is_some()) {
                    level.group = self.page_group.0;
                    level.region = level.region.or(self.page_group.1);
                }
                level
            }
            Scope::Glyph { .. } => {
                self.close_open();
                self.child(Frame::Plain)
            }
        };
        self.frames.push(level);
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Form { .. }) {
            self.forms = self.forms.saturating_sub(1);
        }
        self.frames.pop();
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let stream = op.span.from.stream.id();
        self.tick += 1;
        let place = (stream, op.span.from.offset);
        if matches!(
            op.name,
            b"cs"
                | b"CS"
                | b"sc"
                | b"SC"
                | b"scn"
                | b"SCN"
                | b"g"
                | b"G"
                | b"rg"
                | b"RG"
                | b"k"
                | b"K"
        ) {
            self.set_tick.insert(place, self.tick);
        }
        match self.frame() {
            Frame::Mask => {
                self.mask_streams.insert(stream);
                return Flow::Continue;
            }
            Frame::Uncolored => return Flow::Continue,
            Frame::Plain => {}
        }
        if self.frames.last().is_some_and(|l| l.region.is_some()) {
            self.kc_objs.insert(stream);
        }
        self.track(op.name, place);
        let model = target().model;
        match op.name {
            b"d1" => {
                if let Some(top) = self.frames.last_mut() {
                    top.frame = Frame::Uncolored;
                }
            }
            b"rg" | b"RG" if model != Model::Rgb => self.counts.add("rgbop", 1),
            b"k" | b"K" if model != Model::Cmyk => self.counts.add("cmykop", 1),
            b"cs" | b"CS" => match op.operands.first().and_then(Object::as_name) {
                Some(b"DeviceRGB") if model != Model::Rgb => self.counts.add("rgbcs", 1),
                Some(b"DeviceCMYK") if model != Model::Cmyk => self.counts.add("cmykcs", 1),
                _ => {}
            },
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        match self.frame() {
            Frame::Mask => {
                self.mask_inherited(paint);
                return Flow::Continue;
            }
            Frame::Uncolored => return Flow::Continue,
            Frame::Plain => {}
        }
        let stream = paint.spans.first().map(|s| s.from.stream.id());
        let state = paint.state;
        let mut colored = false;
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some() {
                    self.used(&state.fill, state, true, stream, paint.resources, "path");
                    colored = true;
                }
                if *stroke {
                    self.used(&state.stroke, state, false, stream, paint.resources, "path");
                    colored = true;
                }
            }
            PaintKind::Text { .. } => {
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    self.used(&state.fill, state, true, stream, paint.resources, "text");
                    colored = true;
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    self.used(&state.stroke, state, false, stream, paint.resources, "text");
                    colored = true;
                }
            }
            PaintKind::Image(image) => match &image.space {
                None => {
                    self.p2_jpx_own(image);
                    let what = match image.dict {
                        Src::Inline(_) => "bi",
                        Src::Value(_) => "do",
                    };
                    self.used(&state.fill, state, true, stream, paint.resources, what);
                    colored = true;
                }
                Some(space) => {
                    if let Some((cls, own)) = self.kind(space) {
                        self.p2_image(image, space, cls, state);
                        self.translated_object(stream);
                        self.counts.add("image", 1);
                        if !own {
                            self.counts.add("image1b", 1);
                        }
                    }
                }
            },
            PaintKind::Shading { shading, space } => {
                if let Some((cls, own)) = self.kind(space) {
                    self.p3_shading(shading, space, cls, &state.intent);
                    self.translated_object(stream);
                    self.counts.add("shading", 1);
                    if !own {
                        self.counts.add("shading1b", 1);
                    }
                }
            }
        }
        if colored && self.ubpc_of(paint.resources) {
            self.counts.add("ubpc", 1);
        }
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        if lookup.category != Category::ColorSpace {
            return;
        }
        let Some((value, resources)) = lookup.found else {
            return;
        };
        let Some(id) = resources.id().or_else(|| resources.holder()) else {
            return;
        };
        if self.frame() == Frame::Mask {
            self.mask_res.insert(id);
        } else {
            self.free_res.entry(id).or_default().insert(self.page);
            let translatable = value
                .object()
                .is_some_and(|v| class(self.doc, v, 0).translatable());
            if translatable {
                match self.frames.last().and_then(|l| l.region) {
                    Some(_) => {
                        self.kc_objs.insert(id);
                    }
                    None => {
                        self.out_objs.entry(id).or_default().insert(self.page);
                    }
                }
            }
        }
    }
}

impl Census<'_> {
    /// Вход в группу вне масок (п. 1 брифа П1в): столбцы `grp.*`, что правит `Replace`,
    /// действующая группа уровня, область `KeepContent`, `grpdef`.
    fn grp_enter(
        &mut self,
        group: &ifpdf_content::Group,
        place: &str,
        form: Option<ObjId>,
        effective: bool,
        level: &mut Level,
    ) {
        let Some(space) = group.space.as_ref().or(group.color_space.as_ref()) else {
            return;
        };
        if group.space.is_none() {
            self.counts.add("grpcsonly", 1);
        }
        let model = target().model;
        let n = model.components();
        let d = level.defaults;
        // Device-семейство — по имени в словаре группы: `ifpdf-content` читает его уже через
        // `/Default*` ресурсов (табл. 145), разобранное занижало `dgrayd`, `drgbd`, `dcmykd`.
        let name_key: &[u8] = if group.space.is_some() {
            b"CS"
        } else {
            b"ColorSpace"
        };
        let named = match group
            .value
            .dict()
            .and_then(|dict| dict.get(name_key))
            .and_then(ifpdf_model::Object::as_name)
        {
            Some(b"DeviceGray") => Some(0),
            Some(b"DeviceRGB") => Some(1),
            Some(b"DeviceCMYK") => Some(2),
            _ => None,
        };
        let (key, cie) = match (named, space.as_ref()) {
            (Some(0), _) | (None, ColorSpace::DeviceGray) => {
                (if d[0] { "dgrayd" } else { "dgray" }, None)
            }
            (Some(1), _) | (None, ColorSpace::DeviceRGB) => {
                (if d[1] { "drgbd" } else { "drgb" }, None)
            }
            (Some(_), _) | (None, ColorSpace::DeviceCMYK) => {
                (if d[2] { "dcmykd" } else { "dcmyk" }, None)
            }
            (None, ColorSpace::IccBased { n: m, profile, .. }) => {
                let p = *m == n && self.is_p(*m, profile);
                let key = match (*m, p) {
                    (1, true) => "icc1p",
                    (1, false) => "icc1",
                    (3, true) => "icc3p",
                    (3, false) => "icc3",
                    (_, true) => "icc4p",
                    _ => "icc4",
                };
                (key, (*m == n).then_some(p))
            }
            (None, ColorSpace::CalGray(_)) => ("cal", (n == 1).then_some(false)),
            (None, ColorSpace::CalRGB(_)) => ("cal", (n == 3).then_some(false)),
            (None, ColorSpace::Lab(_)) => ("lab", (n == 3).then_some(false)),
            _ => ("other", None),
        };
        self.counts.add(&format!("grp.{place}.{key}"), 1);
        let family = named.or(match space.as_ref() {
            ColorSpace::DeviceGray => Some(0),
            ColorSpace::DeviceRGB => Some(1),
            ColorSpace::DeviceCMYK => Some(2),
            _ => None,
        });
        let own_family = match model {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
        };
        let device = family == Some(own_family);
        if !device {
            for id in form.into_iter().chain(group.value.id()) {
                self.edit_objs.entry(id).or_default().insert(self.page);
            }
        }
        if !effective {
            return;
        }
        level.group = Some(Grp { device, cie });
        let own = device || cie == Some(true);
        if !own && level.region.is_none() {
            level.region = Some(self.tick);
        }
        if family.is_some_and(|f| d[f]) || (!device && d[own_family]) {
            self.counts.add("grpdef", 1);
        }
    }

    /// Группа в мягкой маске против GWG 2015 §4.25 (только `cmyk`): `/CS` DeviceCMYK, у
    /// `/G` маски Luminosity — и DeviceGray.
    fn gwg(&mut self, group: &ifpdf_content::Group, gray: bool) {
        if target().model != Model::Cmyk {
            return;
        }
        let Some(space) = group.space.as_ref() else {
            return;
        };
        let ok = matches!(space.as_ref(), ColorSpace::DeviceCMYK)
            || (gray && matches!(space.as_ref(), ColorSpace::DeviceGray));
        if !ok {
            self.counts.add("grpmaskgwg", 1);
        }
    }

    /// Вызов формы или глифа Type 3: места установки, действующие в нём, правке недоступны.
    fn close_open(&mut self) {
        let open: Vec<Place> = self
            .frames
            .iter()
            .flat_map(|l| l.open.iter().flatten().copied())
            .collect();
        self.bad_places.extend(open);
    }

    /// Места установки цвета канала с последней установки пространства (`opmsc`).
    fn track(&mut self, name: &[u8], place: Place) {
        let channel = match name {
            b"cs" | b"g" | b"rg" | b"k" | b"sc" | b"scn" => 0,
            b"CS" | b"G" | b"RG" | b"K" | b"SC" | b"SCN" => 1,
            b"q" => {
                if let Some(top) = self.frames.last_mut() {
                    let copy = top.open.clone();
                    top.saved.push(copy);
                }
                return;
            }
            b"Q" => {
                if let Some(top) = self.frames.last_mut()
                    && let Some(back) = top.saved.pop()
                {
                    top.open = back;
                }
                return;
            }
            _ => return,
        };
        if matches!(name, b"sc" | b"scn" | b"SC" | b"SCN") {
            // Цвет в прежнем пространстве: установки, действующие сейчас, правке недоступны.
            let open: Vec<Place> = self
                .frames
                .iter()
                .rev()
                .map(|l| &l.open[channel])
                .find(|o| !o.is_empty())
                .cloned()
                .unwrap_or_default();
            self.bad_places.extend(open);
            if let Some(top) = self.frames.last_mut() {
                top.open[channel].push(place);
            }
        } else if let Some(top) = self.frames.last_mut() {
            top.open[channel] = vec![place];
        }
    }

    /// Покраска в мягкой маске переводимым цветом, установленным до входа в неё.
    fn mask_inherited(&mut self, paint: &Paint<'_>) {
        let Some(start) = self.frames.iter().rev().find_map(|l| l.mask) else {
            return;
        };
        let state = paint.state;
        let render = state.text.render;
        let (fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => (
                matches!(render, 0 | 2 | 4 | 6),
                matches!(render, 1 | 2 | 5 | 6),
            ),
            PaintKind::Image(image) => (image.space.is_none(), false),
            PaintKind::Shading { .. } => (false, false),
        };
        for (used, color) in [(fill, &state.fill), (stroke, &state.stroke)] {
            if !used || self.kind(&color.space).is_none() {
                continue;
            }
            let place = color
                .set_by
                .map(|span| (span.from.stream.id(), span.from.offset));
            if place
                .and_then(|p| self.set_tick.get(&p))
                .is_some_and(|t| *t < start)
            {
                self.counts.add("maskinh", 1);
            }
        }
    }

    /// Изображение или шейдинг с переводом: Т6 (а) и объект вне области `KeepContent`.
    fn translated_object(&mut self, stream: Option<ObjId>) {
        if self.chain() == Some(false) {
            self.counts.add("grpcie", 1);
        }
        if self.frames.last().and_then(|l| l.region).is_none()
            && let Some(id) = stream
        {
            self.out_objs.entry(id).or_default().insert(self.page);
        }
    }

    /// Страницы с признаками П1в после прохода всех страниц: `grpmask`, `keepshared`,
    /// `opmsc` — число объектов или мест.
    fn p1v_pages(&self) -> [BTreeMap<usize, usize>; 3] {
        let mut out: [BTreeMap<usize, usize>; 3] = Default::default();
        let mut add = |slot: usize, pages: &BTreeSet<usize>| {
            for page in pages {
                *out[slot].entry(*page).or_insert(0) += 1;
            }
        };
        for (id, pages) in &self.edit_objs {
            if self.mask_objs.contains(id) {
                add(0, pages);
            }
        }
        for (id, pages) in &self.out_objs {
            if self.kc_objs.contains(id) {
                add(1, pages);
            }
        }
        for (place, pages) in &self.rule_places {
            if self.bad_places.contains(place) || self.plain_places.contains(place) {
                add(2, pages);
            }
        }
        out
    }

    fn group(&mut self, group: &ifpdf_content::Group) {
        if self.frame() == Frame::Mask {
            return;
        }
        let Some(space) = group.space.as_ref().or(group.color_space.as_ref()) else {
            return;
        };
        // Группа цели: Device-пространство модели или ICCBased с её N и профилем P.
        let model = target().model;
        let own = match (model, space.as_ref()) {
            (Model::Cmyk, ColorSpace::DeviceCMYK)
            | (Model::Gray, ColorSpace::DeviceGray)
            | (Model::Rgb, ColorSpace::DeviceRGB) => true,
            (_, ColorSpace::IccBased { n, profile, .. }) if *n == model.components() => {
                self.is_p(*n, profile)
            }
            _ => false,
        };
        if !own {
            self.counts.add("groupcs", 1);
        }
    }

    /// Признаки «общего с маской» страницы (п. 6) — после прохода всех страниц.
    fn mask_pages(&self) -> (BTreeMap<usize, usize>, BTreeMap<usize, usize>) {
        let mut streams = BTreeMap::new();
        for (id, pages) in &self.free_streams {
            if self.mask_streams.contains(id) {
                for page in pages {
                    *streams.entry(*page).or_insert(0) += 1;
                }
            }
        }
        let mut res = BTreeMap::new();
        for (id, pages) in &self.free_res {
            if self.mask_res.contains(id) {
                for page in pages {
                    *res.entry(*page).or_insert(0) += 1;
                }
            }
        }
        (streams, res)
    }

    /// Изображение в переводимом пространстве (бриф П1д–П3, шаг 0.2): `im.<вид>.<фильтр>.<бит>`,
    /// `im.bi` (встроенное), `im.key` / `im.keybi` (цветовой ключ), `im.matte` (`/SMask` с
    /// `/Matte`), `im.decode` (`/Decode`), `im.smid` (`/SMaskInData` ≠ 0); контекст
    /// изображения-XObject — намерение (`/Intent`, иначе текущее, Т7) и источник (Т9).
    fn p2_image(
        &mut self,
        image: &ifpdf_content::Image,
        space: &ColorSpace,
        cls: &str,
        state: &GState<'_>,
    ) {
        let bits = image.bits.map_or("x".to_string(), |b| b.to_string());
        self.counts.add(
            &format!("im.{cls}.{}.{bits}", filter_short(&image.filters)),
            1,
        );
        let inline = image.inline();
        if inline {
            self.counts.add("im.bi", 1);
        }
        if image.masks.color_key {
            self.counts
                .add(if inline { "im.keybi" } else { "im.key" }, 1);
        }
        if image.decode {
            self.counts.add("im.decode", 1);
        }
        let dict = match &image.dict {
            Src::Value(value) => value
                .stream()
                .map(|s| s.dict.clone())
                .or_else(|| value.dict().cloned()),
            Src::Inline(object) => resolve_dict(self.doc, object).ok().flatten(),
        };
        let Some(dict) = dict else {
            return;
        };
        if let Some(smask) = dict.get(b"SMask")
            && dict_of(self.doc, smask).is_some_and(|m| m.get(b"Matte").is_some())
        {
            self.counts.add("im.matte", 1);
        }
        if smask_in_data(&dict) {
            self.counts.add("im.smid", 1);
        }
        let intent = match dict.get(b"Intent") {
            Some(Object::Name(name)) => name.as_bytes().to_vec(),
            _ => state.intent.as_bytes().to_vec(),
        };
        if let Src::Value(value) = &image.dict
            && let Some(id) = value.id()
        {
            let entry = self.image_ctx.entry(id).or_default();
            entry.0.insert((intent, Self::source(space)));
            entry.1.insert(self.page);
        }
    }

    /// JPX без `/ColorSpace` и не трафарет: `im.jpxown`, с `/SMaskInData` ≠ 0 — и `im.smid`.
    fn p2_jpx_own(&mut self, image: &ifpdf_content::Image) {
        if image.masks.stencil || filter_short(&image.filters) != "jpx" {
            return;
        }
        self.counts.add("im.jpxown", 1);
        if let Src::Value(value) = &image.dict
            && value.stream().is_some_and(|s| smask_in_data(&s.dict))
        {
            self.counts.add("im.smid", 1);
        }
    }

    /// Шейдинг в переводимом пространстве (`sh` и узор типа 2): `sh.<тип>.<вид>.<функция>`
    /// (функция `0`, `2`, `3`, `4`, `arr` — массив, `none`, `x` — не прочитана), `sh.bg`
    /// (`/Background`), у сеток 4–7 — `meshcells` (наибольшая оценка числа ячеек сверху по
    /// длине данных); контекст косвенного шейдинга — как у изображения.
    fn p3_shading(
        &mut self,
        shading: &ifpdf_model::Value,
        space: &ColorSpace,
        cls: &str,
        intent: &ifpdf_model::Name,
    ) {
        let (dict, stream) = match shading.stream() {
            Some(stream) => (stream.dict.clone(), shading.id()),
            None => match shading.dict() {
                Some(dict) => (dict.clone(), None),
                None => return,
            },
        };
        let int = |key: &[u8]| match dict.get(key) {
            Some(Object::Int(n)) => Some(*n),
            _ => None,
        };
        let kind = int(b"ShadingType").unwrap_or(0);
        let function = match dict.get(b"Function") {
            None => "none".to_string(),
            Some(value) => match resolve(self.doc, value).ok().flatten() {
                Some(Object::Array(_)) => "arr".to_string(),
                _ => match dict_of(self.doc, value).and_then(|d| match d.get(b"FunctionType") {
                    Some(Object::Int(n)) => Some(*n),
                    _ => None,
                }) {
                    Some(n) => n.to_string(),
                    None => "x".to_string(),
                },
            },
        };
        self.counts.add(&format!("sh.{kind}.{cls}.{function}"), 1);
        if dict.get(b"Background").is_some() {
            self.counts.add("sh.bg", 1);
        }
        if (4..=7).contains(&kind)
            && let Some(id) = stream
            && let Some(data) = decoded(self.doc, id)
        {
            let n = if function == "none" {
                space.components() as i64
            } else {
                1
            };
            let (bc, bk, bf) = (
                int(b"BitsPerCoordinate").unwrap_or(0),
                int(b"BitsPerComponent").unwrap_or(0),
                int(b"BitsPerFlag").unwrap_or(0),
            );
            let bits = data.len() as i64 * 8;
            let cells = match kind {
                4 => bits / (bf + 2 * bc + n * bk).max(1),
                5 => {
                    let row = int(b"VerticesPerRow").unwrap_or(2).max(2);
                    let vertices = bits / (2 * bc + n * bk).max(1);
                    2 * (vertices / row - 1).max(0) * (row - 1)
                }
                6 => bits / (bf + 16 * bc + 2 * n * bk).max(1),
                _ => bits / (bf + 24 * bc + 2 * n * bk).max(1),
            };
            self.counts
                .max("meshcells", usize::try_from(cells).unwrap_or(0));
        }
        if let Some(id) = shading.id() {
            let entry = self.shading_ctx.entry(id).or_default();
            entry
                .0
                .insert((intent.as_bytes().to_vec(), Self::source(space)));
            entry.1.insert(self.page);
        }
    }

    /// Страницы с объектом в нескольких контекстах (бриф П1д–П3, шаг 0.2): изображения,
    /// шейдинги, формы с местом установки цвета в нескольких контекстах — число объектов.
    fn p2_contexts(&self) -> [BTreeMap<usize, usize>; 3] {
        let mut out: [BTreeMap<usize, usize>; 3] = Default::default();
        let mut add = |slot: usize, pages: &BTreeSet<usize>| {
            for page in pages {
                *out[slot].entry(*page).or_insert(0) += 1;
            }
        };
        for (contexts, pages) in self.image_ctx.values() {
            if contexts.len() > 1 {
                add(0, pages);
            }
        }
        for (contexts, pages) in self.shading_ctx.values() {
            if contexts.len() > 1 {
                add(1, pages);
            }
        }
        let mut forms: BTreeMap<ObjId, (bool, BTreeSet<usize>)> = BTreeMap::new();
        for ((stream, _), (contexts, pages)) in &self.places {
            if contexts.len() > 1 && is_form(self.doc, *stream) {
                let entry = forms.entry(*stream).or_default();
                entry.0 = true;
                entry.1.extend(pages);
            }
        }
        for (_, pages) in forms.values() {
            add(2, pages);
        }
        out
    }
}

/// Последний фильтр изображения коротким именем (бриф П1д–П3, шаг 0.2).
fn filter_short(filters: &[ifpdf_model::Name]) -> &'static str {
    match filters.last().map(|n| n.as_bytes()) {
        None => "none",
        Some(b"DCTDecode" | b"DCT") => "dct",
        Some(b"JPXDecode") => "jpx",
        Some(b"FlateDecode" | b"Fl") => "flate",
        Some(b"LZWDecode" | b"LZW") => "lzw",
        Some(b"CCITTFaxDecode" | b"CCF") => "ccitt",
        Some(b"JBIG2Decode") => "jbig2",
        Some(b"RunLengthDecode" | b"RL") => "rl",
        Some(b"ASCIIHexDecode" | b"AHx" | b"ASCII85Decode" | b"A85") => "ascii",
        Some(_) => "other",
    }
}

/// `/SMaskInData` ≠ 0 (§8.9.5, JPX).
fn smask_in_data(dict: &Dict) -> bool {
    matches!(dict.get(b"SMaskInData"), Some(Object::Int(n)) if *n != 0)
}

/// Что лексический путь (`src/lexical.rs`) видит в потоке без вызовов.
#[derive(Clone, Copy, Default)]
struct Found {
    /// Переводимый цвет видов П1а: `rg`/`RG`, `cs`/`CS` с DeviceRGB, ICCBased, Lab, CalGray,
    /// CalRGB — и именем, и по имени ресурса.
    own: bool,
    /// Виды следующих посадок (лексический путь им отказывает): изображение и `sh` в
    /// переводимом пространстве или без него, `cs`/`CS` с Indexed, Pattern, Separation,
    /// DeviceN с переводимой базой, узор (`scn`/`SCN` с именем), шрифт Type 3.
    next: bool,
    /// `gs` с `/OPM 1` (`opmlex`).
    opm: bool,
}

/// Класс пространства по значению ресурса (как `translatable` лексического пути).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    None,
    /// ICCBased с профилем P: лексический путь его не трогает.
    P,
    Own,
    Next,
}

impl Class {
    fn translatable(self) -> bool {
        matches!(self, Class::Own | Class::Next)
    }
}

fn class(doc: &Document, value: &Object, depth: usize) -> Class {
    if depth > 8 {
        return Class::Next;
    }
    let value = resolve(doc, value).ok().flatten().unwrap_or(Object::Null);
    let base = |index: usize, items: &[Object]| {
        if items
            .get(index)
            .is_some_and(|b| class(doc, b, depth + 1).translatable())
        {
            Class::Next
        } else {
            Class::None
        }
    };
    let model = target().model;
    match &value {
        Object::Name(n) if matches!(n.as_bytes(), b"DeviceRGB" | b"RGB") && model != Model::Rgb => {
            Class::Own
        }
        Object::Name(n)
            if matches!(n.as_bytes(), b"DeviceCMYK" | b"CMYK") && model != Model::Cmyk =>
        {
            Class::Own
        }
        Object::Array(items) => match items.first().and_then(Object::as_name) {
            Some(b"ICCBased") => {
                let p = items
                    .get(1)
                    .and_then(Object::as_ref_id)
                    .and_then(|id| decoded(doc, id))
                    .is_some_and(|b| b == target().p);
                if p { Class::P } else { Class::Own }
            }
            Some(b"CalRGB" | b"CalGray" | b"Lab") => Class::Own,
            Some(b"CalCMYK") if model != Model::Cmyk => Class::Own,
            Some(b"Indexed" | b"I" | b"Pattern") => base(1, items),
            Some(b"Separation" | b"DeviceN") => base(2, items),
            _ => Class::None,
        },
        _ => Class::None,
    }
}

/// Значение ресурса `name` категории `category` словаря ресурсов `resources`.
fn resource(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> Option<Object> {
    let sub = resources
        .get(category)
        .and_then(|v| resolve_dict(doc, v).ok().flatten())?;
    sub.get(name).cloned()
}

/// Словарь потока `id`.
fn stream_dict(doc: &Document, id: ObjId) -> Option<Dict> {
    let parsed = doc.get(id).ok().flatten()?;
    match &parsed.body {
        Body::Stream(stream) => Some(stream.dict.clone()),
        _ => None,
    }
}

/// Словарь потока по ссылке или словарь значения `value`.
fn dict_of(doc: &Document, value: &Object) -> Option<Dict> {
    value
        .as_ref_id()
        .and_then(|id| stream_dict(doc, id))
        .or_else(|| resolve_dict(doc, value).ok().flatten())
}

/// `/Resources` потока `id`.
fn stream_resources(doc: &Document, id: ObjId) -> Dict {
    let Some(parsed) = doc.get(id).ok().flatten() else {
        return Dict::default();
    };
    let Body::Stream(stream) = &parsed.body else {
        return Dict::default();
    };
    stream
        .dict
        .get(b"Resources")
        .and_then(|v| resolve_dict(doc, v).ok().flatten())
        .unwrap_or_default()
}

fn is_form(doc: &Document, id: ObjId) -> bool {
    doc.get(id).ok().flatten().is_some_and(|p| match &p.body {
        Body::Stream(s) => s.dict.get(b"Subtype").and_then(Object::as_name) == Some(&b"Form"[..]),
        _ => false,
    })
}

/// Формы `/XObject` ресурсов потока `id`.
fn resource_forms(doc: &Document, id: ObjId) -> Vec<ObjId> {
    stream_resources(doc, id)
        .get(b"XObject")
        .and_then(|v| resolve_dict(doc, v).ok().flatten())
        .map(|x| {
            x.iter()
                .filter_map(|(_, v)| v.as_ref_id())
                .filter(|f| is_form(doc, *f))
                .collect()
        })
        .unwrap_or_default()
}

/// Лексический обзор потока `id` без вызовов: что в нём самом и куда идёт обход дальше —
/// формы, которые он вызывает, и формы его ресурсов, не вошедшие в проход (как
/// `lexical::walk`).
fn scan(doc: &Document, id: ObjId, entered: &BTreeSet<ObjId>) -> (Found, Vec<ObjId>) {
    let resources = stream_resources(doc, id);
    let model = target().model;
    let mut found = Found::default();
    let mut called: BTreeSet<ObjId> = BTreeSet::new();
    let _ = each_operator(doc, OpTarget::Stream(id), &mut |record| {
        let operand = record.operands.first().and_then(Object::as_name);
        let named = |category: &[u8]| operand.and_then(|n| resource(doc, &resources, category, n));
        match record.name.as_slice() {
            b"rg" | b"RG" if model != Model::Rgb => found.own = true,
            b"k" | b"K" if model != Model::Cmyk => found.own = true,
            b"cs" | b"CS" => match operand {
                Some(b"DeviceRGB") if model != Model::Rgb => found.own = true,
                Some(b"DeviceCMYK") if model != Model::Cmyk => found.own = true,
                Some(b"DeviceGray" | b"DeviceCMYK" | b"DeviceRGB" | b"Pattern") | None => {}
                Some(_) => match named(b"ColorSpace").map(|v| class(doc, &v, 0)) {
                    Some(Class::Own) => found.own = true,
                    Some(Class::Next) => found.next = true,
                    _ => {}
                },
            },
            b"scn" | b"SCN" => {
                if record.operands.last().and_then(Object::as_name).is_some() {
                    found.next = true;
                }
            }
            b"gs" => {
                let opm1 = named(b"ExtGState")
                    .and_then(|v| dict_of(doc, &v))
                    .and_then(|d| d.get(b"OPM").and_then(Object::as_int))
                    == Some(1);
                found.opm |= opm1;
            }
            b"sh" => {
                let space = named(b"Shading")
                    .and_then(|v| dict_of(doc, &v))
                    .and_then(|d| d.get(b"ColorSpace").cloned());
                if space.is_none_or(|s| class(doc, &s, 0).translatable()) {
                    found.next = true;
                }
            }
            b"BI" => {
                let dict = record.inline.as_ref().and_then(|i| i.dict.as_ref());
                let get = |a: &[u8], b: &[u8]| dict.and_then(|d| d.get(a).or_else(|| d.get(b)));
                let mask = get(b"IM", b"ImageMask") == Some(&Object::Bool(true));
                let translated = get(b"CS", b"ColorSpace").is_some_and(|cs| match cs {
                    Object::Name(n) => match n.as_bytes() {
                        b"G" | b"DeviceGray" => false,
                        b"CMYK" | b"DeviceCMYK" => model != Model::Cmyk,
                        b"RGB" | b"DeviceRGB" => model != Model::Rgb,
                        other => resource(doc, &resources, b"ColorSpace", other)
                            .is_none_or(|v| class(doc, &v, 0).translatable()),
                    },
                    other => class(doc, other, 0).translatable(),
                });
                if !mask && translated {
                    found.next = true;
                }
            }
            b"Do" => {
                if let Some(xid) = named(b"XObject").as_ref().and_then(Object::as_ref_id) {
                    if is_form(doc, xid) {
                        called.insert(xid);
                    } else if let Some(d) = stream_dict(doc, xid)
                        && d.get(b"Subtype").and_then(Object::as_name) == Some(&b"Image"[..])
                    {
                        // Трафарет рисуется текущей заливкой (как `lexical::walk`).
                        let mask = d
                            .get(b"ImageMask")
                            .and_then(|v| resolve(doc, v).ok().flatten())
                            == Some(Object::Bool(true));
                        let space = d.get(b"ColorSpace").cloned();
                        if !mask && space.is_none_or(|s| class(doc, &s, 0).translatable()) {
                            found.next = true;
                        }
                    }
                }
            }
            b"Tf" => {
                let type3 = named(b"Font")
                    .and_then(|v| dict_of(doc, &v))
                    .and_then(|d| {
                        d.get(b"Subtype")
                            .and_then(Object::as_name)
                            .map(|s| s == b"Type3")
                    })
                    .unwrap_or(false);
                if type3 {
                    found.next = true;
                }
            }
            _ => {}
        }
        true
    });
    let mut next: Vec<ObjId> = called.iter().copied().collect();
    next.extend(
        resource_forms(doc, id)
            .into_iter()
            .filter(|f| !called.contains(f) && !entered.contains(f)),
    );
    (found, next)
}

/// Потоки без вызовов страницы (п. 3; корни — как `run.rs`): виды аннотаций, формы
/// ресурсов страницы и (по цепочке) вошедших в проход форм и выбранных видов, сами в проход
/// не вошедшие. У каждого корня обход идёт в формы, которые он вызывает, и формы его
/// ресурсов, не вошедшие в проход.
fn uncalled(doc: &Document, page: &Page<'_>, entered: &BTreeSet<ObjId>, counts: &mut Counts) {
    let mut found: Vec<(&'static str, ObjId)> = Vec::new();
    let mut views: Vec<ObjId> = Vec::new();
    if let Ok(read) = page.annotations() {
        for annotation in &read.value {
            let selected = match annotation.appearance() {
                ifpdf_model::Appearance::Stream(value) => value.id(),
                _ => None,
            };
            let printed = annotation.printed();
            let Some(ap) = annotation
                .dict()
                .get(b"AP")
                .and_then(|ap| resolve_dict(doc, ap).ok().flatten())
            else {
                continue;
            };
            for (key, kind) in [(&b"N"[..], "as"), (&b"D"[..], "down"), (&b"R"[..], "roll")] {
                for id in appearance_streams(doc, &ap, key) {
                    if printed && kind == "as" && Some(id) == selected {
                        views.push(id);
                        continue;
                    }
                    found.push((if printed { kind } else { "unp" }, id));
                }
            }
        }
    }
    let mut forms: Vec<ObjId> = Vec::new();
    if let Ok(read) = page.resources().entries(Category::XObject) {
        for (_, value) in &read.value {
            if let Some(id) = value.id()
                && is_form(doc, id)
            {
                forms.push(id);
            }
        }
    }
    forms.extend(views.into_iter().filter(|id| entered.contains(id)));
    let mut visited: BTreeSet<ObjId> = BTreeSet::new();
    while let Some(id) = forms.pop() {
        if !visited.insert(id) {
            continue;
        }
        if entered.contains(&id) {
            forms.extend(resource_forms(doc, id));
        } else {
            found.push(("unused", id));
        }
    }
    let mut scanned: BTreeMap<ObjId, (Found, Vec<ObjId>)> = BTreeMap::new();
    let mut lex: BTreeSet<ObjId> = BTreeSet::new();
    for (kind, root) in found {
        counts.add(kind, 1);
        let mut all = Found::default();
        let mut stack = vec![root];
        let mut walked: BTreeSet<ObjId> = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if !walked.insert(id) {
                continue;
            }
            let (own, next) = scanned.entry(id).or_insert_with(|| scan(doc, id, entered));
            all.own |= own.own;
            all.next |= own.next;
            all.opm |= own.opm;
            stack.extend(next.iter().copied());
        }
        lex.extend(walked);
        if all.own {
            counts.add(
                match kind {
                    "unp" => "unprgb",
                    "down" => "downrgb",
                    "roll" => "rollrgb",
                    "as" => "asrgb",
                    _ => "unusedrgb",
                },
                1,
            );
        }
        if all.next {
            counts.add("uncnext", 1);
        }
        if all.own && all.opm && target().model == Model::Cmyk {
            counts.add("opmlex", 1);
        }
    }
    for id in lex {
        if let Some(key) = lex_group(doc, id) {
            counts.add(&format!("grp.lex.{key}"), 1);
        }
    }
}

/// Пространство `/Group` потока без вызовов (`/CS`, без него `/ColorSpace`) — ключ столбца
/// `grp.lex.*`, как у прохода.
fn lex_group(doc: &Document, id: ObjId) -> Option<&'static str> {
    let dict = stream_dict(doc, id)?;
    let group = dict_of(doc, dict.get(b"Group")?)?;
    let space = group.get(b"CS").or_else(|| group.get(b"ColorSpace"))?;
    let space = resolve(doc, space).ok().flatten()?;
    let defaults = stream_resources(doc, id)
        .get(b"ColorSpace")
        .and_then(|v| resolve_dict(doc, v).ok().flatten())
        .map(|cs| {
            [b"DefaultGray".as_slice(), b"DefaultRGB", b"DefaultCMYK"].map(|k| cs.get(k).is_some())
        })
        .unwrap_or_default();
    let model = target().model;
    Some(match &space {
        Object::Name(n) => match n.as_bytes() {
            b"DeviceGray" | b"G" => {
                if defaults[0] {
                    "dgrayd"
                } else {
                    "dgray"
                }
            }
            b"DeviceRGB" | b"RGB" => {
                if defaults[1] {
                    "drgbd"
                } else {
                    "drgb"
                }
            }
            b"DeviceCMYK" | b"CMYK" => {
                if defaults[2] {
                    "dcmykd"
                } else {
                    "dcmyk"
                }
            }
            _ => "other",
        },
        Object::Array(items) => match items.first().and_then(Object::as_name) {
            Some(b"ICCBased") => {
                let profile = items.get(1).and_then(Object::as_ref_id);
                let n = profile
                    .and_then(|p| stream_dict(doc, p))
                    .and_then(|d| d.get(b"N").and_then(Object::as_int))
                    .unwrap_or(0);
                let p = n == i64::from(model.components())
                    && profile
                        .and_then(|p| decoded(doc, p))
                        .is_some_and(|b| b == target().p);
                match (n, p) {
                    (1, true) => "icc1p",
                    (1, false) => "icc1",
                    (3, true) => "icc3p",
                    (3, false) => "icc3",
                    (_, true) => "icc4p",
                    _ => "icc4",
                }
            }
            Some(b"CalGray" | b"CalRGB") => "cal",
            Some(b"Lab") => "lab",
            _ => "other",
        },
        _ => "other",
    })
}

/// Потоки записи `/AP` `key`: поток или словарь состояний.
fn appearance_streams(doc: &Document, ap: &Dict, key: &[u8]) -> Vec<ObjId> {
    let Some(entry) = ap.get(key) else {
        return Vec::new();
    };
    if let Some(id) = entry.as_ref_id()
        && doc
            .get(id)
            .ok()
            .flatten()
            .is_some_and(|p| matches!(p.body, Body::Stream(_)))
    {
        return vec![id];
    }
    let Some(states) = resolve_dict(doc, entry).ok().flatten() else {
        return Vec::new();
    };
    let mut ids: Vec<ObjId> = states.iter().filter_map(|(_, v)| v.as_ref_id()).collect();
    ids.sort();
    ids
}

/// Записи `/DA`, `/MK`, `/C`, `/IC` аннотаций страницы (п. 9).
fn annotation_entries(page: &Page<'_>, counts: &mut Counts) {
    let Ok(read) = page.annotations() else {
        return;
    };
    for annotation in &read.value {
        let dict = annotation.dict();
        for (key, column) in [
            (&b"DA"[..], "da"),
            (&b"MK"[..], "mk"),
            (&b"C"[..], "c"),
            (&b"IC"[..], "ic"),
        ] {
            if dict.get(key).is_some() {
                counts.add(column, 1);
            }
        }
    }
}
