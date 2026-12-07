//! Стенд аннотаций (бриф S1-57). Запуск — release, один процесс:
//! `cargo run --release -p ifpdf-render --example annots_stand -- <вид> …`.
//!
//! - `--census <pub|web|prod>` — перепись (П1, шаг 0): по сырым `/F`, `/Subtype`,
//!   `/Open`, `/Popup`, `/Parent` словарей и нынешней модели печати
//!   (`Page::annotations`), без кода операции. Итог — сводка в stdout; из корпуса
//!   выносятся только числа (нестандартные подтипы — одной строкой).
//! - `--census --snapshot <pub|web> <файл>` — снимок `Page::annotations()` (поля и
//!   предупреждения, ошибки) каждой страницы: путь печати до и после посадки сверяется
//!   побайтным равенством двух снимков («Проверки П1», «Модель»). Снимок зовёт только
//!   `annotations()`; на базе (`origin/main`) собирается копия стенда шага 0 (421c4958e) —
//!   нынешний стенд зовёт операцию посадки.
//! - `--placement <pub|web|prod>` — перепись П2 (шаги 2–3): кандидаты во впечатывание при
//!   `-dPreserveAnnots=false` (и с `-dPrinted=false`) по исходам `Annotation::placement`,
//!   свой вид — по прогону `census`, `/CA`/`/ca` в PDF 1.x, имена вида только в `/DR`,
//!   порядок Т7 (режим gs без ключей), отказы плана изоляции.
//! - `--apply <pub|web|prod>` — операция `ifpdf_content::edit::annots::apply` в режиме gs
//!   (без ключей, `-dPreserveAnnots=false`, `-dShowAnnots=false`) на каждом файле: исходы
//!   (итог, пусто, отказ по коду, паника), время операции — медиана и максимум, запись
//!   выхода с `strip_unreachable` (общие проверки брифа).
//!
//! - `--compare <pub|web|prod>` — сверка П2 (шаг 6), часть (а): операция в режиме gs
//!   `-dPreserveAnnots=false` (и с `-dPrinted=false`), выход записан и прочитан заново;
//!   по каждой странице с впечатыванием — свой рендер входа и выхода с аннотациями
//!   (36 dpi) и признак компоновщика сторон. Классы: равно; компоновщик (признак сторон
//!   разный); вход не рисуется (`NotReady`); ошибка рендера; расхождение — с ключом
//!   файла и номером страницы. Часть (в) — gs `tiffsep -r36` входа и выхода тех же
//!   страниц в том же режиме `-dPrinted` (папка — `ANNOTS_STAND_TMP`, else
//!   `<system temp>/annots_stand-<pid>`, S1-82; `ANNOTS_STAND_JOBS` процессов gs, по
//!   умолчанию 8). Классы (в): равно;
//!   край (все отличия ≤ 1 px от края `/Rect` аннотации); иначе отличия вне края
//!   объясняются признаками аннотаций, в чьём `/Rect` они лежат: по стандарту `/OC`,
//!   по стандарту `Popup`, компоновщик (вид из словаря состояний с прозрачностью,
//!   `Highlight`, `/CA`, `/ca`, `/BM`; признак компоновщика сторон разный — вся
//!   страница), gs подставляет шрифт (имя вида только в `/DR`); не объяснены —
//!   расхождение.
//!
//! Наборы — как у S1-52 (S1-49 `measurements.md`, «Наборы»): `pub` —
//! `corpus-private/s112/stand_list.txt` без файлов `prod/` плюс `corpus-private/pdf/**`,
//! без повторов по sha256; `web` — `corpus-private/web-triage/list.txt`, все страницы;
//! `prod` — `prod/*.pdf`, `prod/b2`, `b3`, `b4`. Ключи файлов — `pub-N`, `web-N`,
//! `prod-N`, `bK-N`. The corpus is `corpus-private` of the main checkout (S1-82): run
//! from inside a checkout of the repository.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_model::{
    Annotation, Appearance, Body, Bytes, Dict, Document, Limits, ObjId, Object, Page, Read,
};

/// Corpus (S1-82): `corpus-private` of the main checkout.
fn corpus() -> PathBuf {
    match gsref::cli::main_checkout() {
        Ok(main) => main.join("corpus-private"),
        Err(error) => {
            eprintln!("main checkout: {error}");
            std::process::exit(2);
        }
    }
}

/// Набор D: подтипы, которые `pdfwrite` без ключей оставляет аннотациями
/// (`measurements.md` S1-57 §1 п. 1).
const D: [&str; 18] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Ink",
    "FileAttachment",
    "Sound",
    "Popup",
    "Movie",
    "TrapNet",
];

/// Подтипы табл. 171 ISO 32000-2 (и `3D`, `Projection`, `RichMedia`).
const STANDARD: [&str; 28] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "Polygon",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Caret",
    "Ink",
    "Popup",
    "FileAttachment",
    "Sound",
    "Movie",
    "Widget",
    "Screen",
    "PrinterMark",
    "TrapNet",
    "Watermark",
    "3D",
    "Redact",
    "Projection",
    "RichMedia",
];

const INVISIBLE: i64 = 1;
const HIDDEN: i64 = 1 << 1;
const PRINT: i64 = 1 << 2;
const NO_ROTATE: i64 = 1 << 4;
const NO_VIEW: i64 = 1 << 5;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["--census", "--snapshot", set, out] => snapshot(set, Path::new(out)),
        ["--census", set] => census(set),
        ["--apply", set] => apply(set),
        ["--placement", set] => placement(set),
        ["--compare", set] => compare(set),
        _ => {
            eprintln!(
                "annots_stand --census <pub|web|prod> | --census --snapshot <pub|web> <файл> \
                 | --apply <pub|web|prod> | --placement <pub|web|prod> | --compare <pub|web|prod>"
            );
            ExitCode::from(2)
        }
    }
}

// ---------------------------------------------------------------- наборы

fn pdfs(dir: &Path, deep: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if deep {
                    stack.push(path);
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Первый столбец строк списка (путь).
fn listed(list: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let base = list.parent().unwrap_or(Path::new("/"));
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split('\t').next())
        .map(|path| base.join(path))
        .collect()
}

/// Файлы набора с ключами, по порядку.
fn files(set: &str) -> Vec<(String, PathBuf)> {
    let root = corpus();
    match set {
        "pub" => {
            let mut paths: Vec<PathBuf> = listed(&root.join("s112/stand_list.txt"))
                .into_iter()
                .filter(|path| !path.starts_with(root.join("prod")))
                .collect();
            paths.extend(pdfs(&root.join("pdf"), true));
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for path in paths {
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                if seen.insert(gsref::sha256(&bytes)) {
                    out.push(path);
                }
            }
            out.into_iter()
                .enumerate()
                .map(|(k, path)| (format!("pub-{}", k + 1), path))
                .collect()
        }
        "web" => listed(&root.join("web-triage/list.txt"))
            .into_iter()
            .enumerate()
            .map(|(k, path)| (format!("web-{}", k + 1), path))
            .collect(),
        "prod" => {
            let mut out: Vec<(String, PathBuf)> = pdfs(&root.join("prod"), false)
                .into_iter()
                .enumerate()
                .map(|(k, path)| (format!("prod-{}", k + 1), path))
                .collect();
            for batch in ["b2", "b3", "b4"] {
                out.extend(
                    pdfs(&root.join("prod").join(batch), false)
                        .into_iter()
                        .enumerate()
                        .map(|(k, path)| (format!("{batch}-{}", k + 1), path)),
                );
            }
            out
        }
        _ => Vec::new(),
    }
}

fn open(path: &Path) -> Result<Document, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {e}"))?;
    Document::open(Bytes::from(bytes), &Limits::default()).map_err(|e| e.code().to_string())
}

// ---------------------------------------------------------------- сырое чтение

/// Значение по ссылке (один уровень) или как есть.
enum Raw {
    Absent,
    Null,
    Missing,
    Broken,
    Dict(Dict),
    Stream,
    Other(Object),
}

fn raw(doc: &Document, object: Option<&Object>) -> Raw {
    match object {
        None => Raw::Absent,
        Some(Object::Null) => Raw::Null,
        Some(Object::Ref(id)) => match doc.get(*id) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => Raw::Dict(dict.clone()),
                Body::Object(Object::Null) => Raw::Null,
                Body::Object(other) => Raw::Other(other.clone()),
                Body::Stream(_) => Raw::Stream,
            },
            Ok(None) => Raw::Missing,
            Err(_) => Raw::Broken,
        },
        Some(Object::Dict(dict)) => Raw::Dict(dict.clone()),
        Some(other) => Raw::Other(other.clone()),
    }
}

/// Значение ключа, разыменованное на один уровень (не поток).
fn key(doc: &Document, dict: &Dict, name: &[u8]) -> Option<Object> {
    match raw(doc, dict.get(name)) {
        Raw::Dict(dict) => Some(Object::Dict(dict)),
        Raw::Other(other) => Some(other),
        _ => None,
    }
}

fn number(object: Option<&Object>) -> Option<f64> {
    match object {
        Some(Object::Int(value)) => Some(*value as f64),
        Some(Object::Real(value)) => Some(value.value()),
        _ => None,
    }
}

/// Элемент `/Annots`.
struct Element {
    id: Option<ObjId>,
    /// `None` — не словарь аннотации (`kind` — что это).
    dict: Option<Dict>,
    kind: &'static str,
    subtype: Option<String>,
}

/// Элементы `/Annots` страницы; `Err` — `/Annots` битый.
fn elements(doc: &Document, page: &Page<'_>) -> Result<Vec<Element>, &'static str> {
    let items = match raw(doc, page.dict().get(b"Annots")) {
        Raw::Absent => return Ok(Vec::new()),
        Raw::Other(Object::Array(items)) => items,
        Raw::Null => return Err("/Annots null"),
        Raw::Missing => return Err("/Annots — ссылка на отсутствующий"),
        Raw::Broken => return Err("/Annots не читается"),
        _ => return Err("/Annots не массив"),
    };
    let mut out = Vec::with_capacity(items.len());
    for item in &items {
        let id = item.as_ref_id();
        let (dict, kind) = match raw(doc, Some(item)) {
            Raw::Dict(dict) => (Some(dict), "dict"),
            Raw::Null | Raw::Absent => (None, "null"),
            Raw::Missing => (None, "missing"),
            Raw::Broken => (None, "broken"),
            Raw::Stream => (None, "stream"),
            Raw::Other(_) => (None, "other"),
        };
        let subtype = dict.as_ref().and_then(|dict| {
            key(doc, dict, b"Subtype").and_then(|name| {
                name.as_name()
                    .map(|n| String::from_utf8_lossy(n).into_owned())
            })
        });
        out.push(Element {
            id,
            dict,
            kind,
            subtype,
        });
    }
    Ok(out)
}

fn flags(doc: &Document, dict: &Dict) -> Option<i64> {
    key(doc, dict, b"F").and_then(|f| f.as_int())
}

fn open_popup(doc: &Document, dict: &Dict) -> bool {
    matches!(key(doc, dict, b"Open"), Some(Object::Bool(true)))
}

/// Видима ли при печати по сырым битам (правило gs, `measurements.md` §1 п. 3).
fn print_visible(doc: &Document, dict: &Dict, subtype: &str) -> bool {
    let f = flags(doc, dict).unwrap_or(0);
    f & PRINT != 0 && f & HIDDEN == 0 && (subtype != "Popup" || open_popup(doc, dict))
}

/// Видима ли на экране (§1 п. 4).
fn view_visible(doc: &Document, dict: &Dict, subtype: &str) -> bool {
    let f = flags(doc, dict).unwrap_or(0);
    f & HIDDEN == 0 && f & NO_VIEW == 0 && (subtype != "Popup" || open_popup(doc, dict))
}

fn bucket(subtype: &str) -> String {
    if STANDARD.contains(&subtype) {
        subtype.to_string()
    } else {
        String::from("(нестандартный)")
    }
}

// ---------------------------------------------------------------- перепись

#[derive(Default)]
struct Kind {
    total: usize,
    print: usize,
    view: usize,
    ap: usize,
    stream: usize,
    own: usize,
    empty: usize,
    synth: usize,
    fixed: usize,
    opacity: usize,
    no_rotate: usize,
    repair: usize,
    oc: usize,
    states: usize,
    bm: usize,
    ca: usize,
    ca_1x: usize,
    norot_rotated: usize,
}

#[derive(Default)]
struct Census {
    files: usize,
    open_errors: BTreeMap<String, usize>,
    pages: usize,
    page_errors: usize,
    annot_pages: usize,
    kinds: BTreeMap<String, Kind>,
    /// Документы с признаком.
    docs: BTreeMap<&'static str, usize>,
    /// Прочие числа.
    counts: BTreeMap<String, usize>,
    /// Режим gs: что впечатал бы / снял бы — по подтипам; страницы и документы.
    gs: BTreeMap<&'static str, BTreeMap<String, usize>>,
    gs_pages: BTreeMap<&'static str, usize>,
    gs_docs: BTreeMap<&'static str, usize>,
    model_errors: BTreeMap<String, usize>,
}

impl Census {
    fn count(&mut self, what: &str, n: usize) {
        *self.counts.entry(what.to_string()).or_default() += n;
    }
}

fn census(set: &str) -> ExitCode {
    let list = files(set);
    if list.is_empty() {
        eprintln!("набор {set} пуст");
        return ExitCode::from(2);
    }
    let mut c = Census::default();
    for (_, path) in &list {
        c.files += 1;
        let doc = match open(path) {
            Ok(doc) => doc,
            Err(code) => {
                *c.open_errors.entry(code).or_default() += 1;
                continue;
            }
        };
        census_doc(&doc, &mut c);
    }
    print_census(set, &c);
    ExitCode::SUCCESS
}

fn census_doc(doc: &Document, c: &mut Census) {
    let catalog = doc.catalog().clone();
    let v1 = doc.version().major < 2;
    let mut doc_flags: BTreeSet<&'static str> = BTreeSet::new();
    let mut gs_doc: BTreeSet<&'static str> = BTreeSet::new();
    let acro = match raw(doc, catalog.get(b"AcroForm")) {
        Raw::Dict(dict) => Some(dict),
        Raw::Absent | Raw::Null | Raw::Missing => None,
        _ => {
            doc_flags.insert("acroform_not_dict");
            None
        }
    };
    if acro.is_some() {
        doc_flags.insert("acroform");
    }
    if let Some(acro) = &acro {
        if matches!(key(doc, acro, b"NeedAppearances"), Some(Object::Bool(true))) {
            doc_flags.insert("need_appearances");
        }
        if !matches!(raw(doc, acro.get(b"XFA")), Raw::Absent | Raw::Null) {
            doc_flags.insert("xfa");
        }
        if key(doc, acro, b"SigFlags")
            .and_then(|f| f.as_int())
            .is_some_and(|f| f & 1 != 0)
        {
            doc_flags.insert("sigflags_1");
        }
    }
    if !matches!(
        raw(doc, catalog.get(b"StructTreeRoot")),
        Raw::Absent | Raw::Null
    ) {
        doc_flags.insert("struct_tree_root");
    }
    let mut all_ids: BTreeSet<ObjId> = BTreeSet::new();
    for number in 1..=doc.page_count() {
        c.pages += 1;
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            _ => {
                c.page_errors += 1;
                continue;
            }
        };
        let elements = match elements(doc, &page) {
            Ok(elements) => elements,
            Err(reason) => {
                c.count(&format!("страниц: {reason}"), 1);
                continue;
            }
        };
        if elements.is_empty() {
            continue;
        }
        c.annot_pages += 1;
        census_page(doc, &page, &elements, v1, c, &mut doc_flags, &mut gs_doc);
        all_ids.extend(
            elements
                .iter()
                .filter(|e| e.dict.is_some())
                .filter_map(|e| e.id),
        );
    }
    // Поля без виджетов в `/Annots` (сироты): виджеты дерева `/Fields` вне всех `/Annots`.
    if let Some(acro) = &acro {
        let orphans = orphan_widgets(doc, acro, &all_ids);
        if orphans > 0 {
            doc_flags.insert("orphan_fields");
            c.count("виджетов-сирот (в /Fields, не в /Annots)", orphans);
        }
    }
    for flag in doc_flags {
        *c.docs.entry(flag).or_default() += 1;
    }
    for flag in gs_doc {
        *c.gs_docs.entry(flag).or_default() += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn census_page(
    doc: &Document,
    page: &Page<'_>,
    elements: &[Element],
    v1: bool,
    c: &mut Census,
    doc_flags: &mut BTreeSet<&'static str>,
    gs_doc: &mut BTreeSet<&'static str>,
) {
    let rotated = page.rotate() != 0;
    let ids: BTreeSet<ObjId> = elements.iter().filter_map(|e| e.id).collect();
    let mut gs_page: BTreeSet<&'static str> = BTreeSet::new();
    for element in elements {
        let Some(dict) = &element.dict else {
            c.count(
                &format!("элементов /Annots не словарь: {}", element.kind),
                1,
            );
            continue;
        };
        let Some(subtype) = &element.subtype else {
            c.count("аннотаций без /Subtype (или не имя)", 1);
            continue;
        };
        let print = print_visible(doc, dict, subtype);
        let view = view_visible(doc, dict, subtype);
        let f = flags(doc, dict).unwrap_or(0);
        let kind = c.kinds.entry(bucket(subtype)).or_default();
        kind.total += 1;
        kind.print += usize::from(print);
        kind.view += usize::from(view);
        let ap = raw(doc, dict.get(b"AP"));
        if !matches!(ap, Raw::Absent | Raw::Null) {
            kind.ap += 1;
        }
        if let Raw::Dict(ap) = &ap
            && let Raw::Dict(_) = raw(doc, ap.get(b"N"))
        {
            kind.states += 1;
        }
        if !matches!(raw(doc, dict.get(b"OC")), Raw::Absent | Raw::Null) {
            kind.oc += 1;
        }
        if let Some(mode) = key(doc, dict, b"BM")
            && mode.as_name() != Some(b"Normal")
        {
            kind.bm += 1;
        }
        let opaque = |name: &[u8]| {
            key(doc, dict, name).is_none_or(|value| number(Some(&value)) == Some(1.0))
        };
        if !opaque(b"CA") || !opaque(b"ca") {
            kind.ca += 1;
            if v1 {
                kind.ca_1x += 1;
            }
        }
        if f & NO_ROTATE != 0 && rotated {
            kind.norot_rotated += 1;
        }
        if subtype == "Widget" {
            doc_flags.insert("widgets");
        }
        if !STANDARD.contains(&subtype.as_str()) && f & INVISIBLE != 0 && print {
            c.count("нестандартных с Invisible, видимых при печати", 1);
        }
        // Режим gs без ключей: D — остаются; прочие — впечатать (видимые) или снять.
        let in_d = D.contains(&subtype.as_str());
        let mut mark = |what: &'static str, c: &mut Census| {
            *c.gs
                .entry(what)
                .or_default()
                .entry(bucket(subtype))
                .or_default() += 1;
            gs_page.insert(what);
            gs_doc.insert(what);
        };
        if !in_d {
            mark(if print { "keys_stamp" } else { "keys_drop" }, c);
        }
        mark(if print { "flat_stamp" } else { "flat_drop" }, c);
        if view {
            mark("flat_screen_stamp", c);
        }
        // Всплывающие и связи (Т9).
        if subtype == "Popup" {
            let parent = match raw(doc, dict.get(b"Parent")) {
                Raw::Dict(parent) => Some(parent),
                _ => None,
            };
            let parent_subtype = match &parent {
                Some(parent) => {
                    if let Some(Object::Ref(pid)) = dict.get(b"Parent")
                        && !ids.contains(pid)
                    {
                        c.count("всплывающих: /Parent не в /Annots страницы", 1);
                    }
                    key(doc, parent, b"Subtype")
                        .and_then(|n| n.as_name().map(|n| String::from_utf8_lossy(n).into_owned()))
                }
                None => {
                    // Без `/Parent` — аннотация страницы, чей `/Popup` на неё указывает.
                    let by_popup = element.id.and_then(|me| {
                        elements.iter().find(|other| {
                            other
                                .dict
                                .as_ref()
                                .and_then(|d| d.get(b"Popup"))
                                .and_then(Object::as_ref_id)
                                == Some(me)
                        })
                    });
                    match by_popup {
                        Some(other) => {
                            c.count("всплывающих без /Parent, родитель по /Popup", 1);
                            other.subtype.clone()
                        }
                        None => {
                            c.count("всплывающих без родителя", 1);
                            doc_flags.insert("popup_without_parent");
                            None
                        }
                    }
                }
            };
            if let Some(parent_subtype) = parent_subtype {
                c.count("всплывающих с родителем", 1);
                if !D.contains(&parent_subtype.as_str()) {
                    c.count("пар «родитель вне D — всплывающая»", 1);
                    doc_flags.insert("pair_parent_outside_d");
                }
                if print {
                    c.count("всплывающих с родителем, открытых при печати", 1);
                }
            }
        } else if let Some(Object::Ref(popup)) = dict.get(b"Popup") {
            c.count("родителей с /Popup", 1);
            if !ids.contains(popup) {
                c.count("родителей, чья всплывающая не в /Annots", 1);
                doc_flags.insert("parent_popup_not_listed");
            }
        }
    }
    for what in gs_page {
        *c.gs_pages.entry(what).or_default() += 1;
    }
    // Модель печати: вид, неготовое, починки; ошибка — по причине.
    match page.annotations() {
        Ok(Read { value, .. }) => {
            for annotation in &value {
                model_kind(annotation, c);
            }
        }
        Err(error) => {
            let reason: String = error
                .message
                .chars()
                .map(|ch| if ch.is_ascii_digit() { '#' } else { ch })
                .collect();
            *c.model_errors
                .entry(format!("{}: {reason}", error.code()))
                .or_default() += 1;
        }
    }
}

fn model_kind(annotation: &Annotation, c: &mut Census) {
    let kind = c
        .kinds
        .entry(bucket(&String::from_utf8_lossy(
            annotation.subtype.as_bytes(),
        )))
        .or_default();
    match annotation.appearance() {
        Appearance::Stream(_) => kind.stream += 1,
        Appearance::Own => kind.own += 1,
        Appearance::Empty => kind.empty += 1,
    }
    if annotation.printed() {
        let pending = annotation.pending();
        kind.synth += usize::from(pending.synth);
        kind.fixed += usize::from(pending.fixed_print);
        kind.opacity += usize::from(pending.opacity);
        kind.no_rotate += usize::from(pending.no_rotate);
        kind.repair += usize::from(annotation.repair().is_some());
    }
}

/// Виджеты дерева `/Fields` (с `/Subtype /Widget`), которых нет ни в одном `/Annots`.
fn orphan_widgets(doc: &Document, acro: &Dict, listed: &BTreeSet<ObjId>) -> usize {
    let mut stack: Vec<(Object, usize)> = match key(doc, acro, b"Fields") {
        Some(Object::Array(items)) => items.into_iter().map(|item| (item, 0)).collect(),
        _ => return 0,
    };
    let mut seen = BTreeSet::new();
    let mut orphans = 0;
    while let Some((item, depth)) = stack.pop() {
        if depth > 64 || seen.len() > 1_000_000 {
            break;
        }
        let id = item.as_ref_id();
        if let Some(id) = id
            && !seen.insert(id)
        {
            continue;
        }
        let Raw::Dict(dict) = raw(doc, Some(&item)) else {
            continue;
        };
        let widget = key(doc, &dict, b"Subtype").and_then(|n| n.as_name().map(<[u8]>::to_vec))
            == Some(b"Widget".to_vec());
        if widget && id.is_none_or(|id| !listed.contains(&id)) {
            orphans += 1;
        }
        if let Some(Object::Array(kids)) = key(doc, &dict, b"Kids") {
            stack.extend(kids.into_iter().map(|kid| (kid, depth + 1)));
        }
    }
    orphans
}

fn print_census(set: &str, c: &Census) {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "## {set}: файлов {}, не открылись {:?}; страниц {} (не читаются {}), с /Annots {}",
        c.files, c.open_errors, c.pages, c.page_errors, c.annot_pages
    );
    let _ = writeln!(
        out,
        "\n| Подтип | всего | печать | экран | /AP | поток | Own | Empty | synth | fixed | \
         opacity | no_rotate | repair | /OC | состояния | /BM≠Normal | /CA,/ca≠1 | то же 1.x | \
         NoRotate на повёрнутой |"
    );
    let _ = writeln!(out, "|---{}|", "|---:".repeat(18));
    let mut total = Kind::default();
    for (name, k) in &c.kinds {
        let row = [
            k.total,
            k.print,
            k.view,
            k.ap,
            k.stream,
            k.own,
            k.empty,
            k.synth,
            k.fixed,
            k.opacity,
            k.no_rotate,
            k.repair,
            k.oc,
            k.states,
            k.bm,
            k.ca,
            k.ca_1x,
            k.norot_rotated,
        ];
        let _ = writeln!(
            out,
            "| `{name}` | {} |",
            row.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" | ")
        );
        total.total += k.total;
        total.print += k.print;
        total.view += k.view;
    }
    let _ = writeln!(
        out,
        "\nВсего аннотаций {}, видимых при печати {}, на экране {}.",
        total.total, total.print, total.view
    );
    let _ = writeln!(out, "\nДокументы: {:?}", c.docs);
    let _ = writeln!(out, "\nЧисла:");
    for (what, n) in &c.counts {
        let _ = writeln!(out, "- {what}: {n}");
    }
    let _ = writeln!(out, "\nРежим gs (страниц / документов; по подтипам):");
    for what in [
        "keys_stamp",
        "keys_drop",
        "flat_stamp",
        "flat_drop",
        "flat_screen_stamp",
    ] {
        let _ = writeln!(
            out,
            "- {what}: страниц {}, документов {}; {:?}",
            c.gs_pages.get(what).copied().unwrap_or(0),
            c.gs_docs.get(what).copied().unwrap_or(0),
            c.gs.get(what).cloned().unwrap_or_default()
        );
    }
    let _ = writeln!(out, "\nОшибки модели (страниц по причинам):");
    for (reason, n) in &c.model_errors {
        let _ = writeln!(out, "- {reason}: {n}");
    }
    print!("{out}");
}

// ---------------------------------------------------------------- снимок

fn snapshot(set: &str, out: &Path) -> ExitCode {
    let list = files(set);
    if list.is_empty() {
        eprintln!("набор {set} пуст");
        return ExitCode::from(2);
    }
    let Ok(mut file) = std::fs::File::create(out) else {
        eprintln!("не создать {}", out.display());
        return ExitCode::from(2);
    };
    let mut lines = 0usize;
    for (key, path) in &list {
        let doc = match open(path) {
            Ok(doc) => doc,
            Err(code) => {
                let _ = writeln!(file, "{key}\tOPEN\t{code}");
                continue;
            }
        };
        for number in 1..=doc.page_count() {
            let page = match doc.page(number) {
                Some(Ok(page)) => page,
                Some(Err(error)) => {
                    let _ = writeln!(file, "{key}\t{number}\tPAGE\t{}", error.code());
                    continue;
                }
                None => continue,
            };
            let mut text = String::new();
            match page.annotations() {
                Ok(read) => {
                    for (index, annotation) in read.value.iter().enumerate() {
                        let _ = writeln!(
                            text,
                            "{key}\t{number}\tA\t{index}\t{}",
                            describe(annotation)
                        );
                    }
                    for warning in &read.warnings {
                        let _ = writeln!(
                            text,
                            "{key}\t{number}\tW\t{}\t{:?}\t{:?}\t{}",
                            warning.code, warning.object, warning.offset, warning.text
                        );
                    }
                }
                Err(error) => {
                    let _ = writeln!(
                        text,
                        "{key}\t{number}\tERR\t{:?}\t{:?}\t{:?}\t{}",
                        error.kind, error.object, error.offset, error.message
                    );
                }
            }
            lines += text.lines().count();
            let _ = file.write_all(text.as_bytes());
        }
    }
    eprintln!("{set}: файлов {}, строк {lines}", list.len());
    ExitCode::SUCCESS
}

/// Поля аннотации модели печати.
fn describe(a: &Annotation) -> String {
    let appearance = match a.appearance() {
        Appearance::Stream(value) => format!("stream {:?} {:?}", value.holder(), value.id()),
        Appearance::Own => String::from("own"),
        Appearance::Empty => String::from("empty"),
    };
    let stream = a
        .appearance
        .as_ref()
        .map(|value| format!("{:?} {:?}", value.holder(), value.id()));
    format!(
        "{:?}\t{}\t{}\t{:?}\t{appearance}\t{stream:?}\t{}\t{:?}\t{:?}\t{:?}\t{:?}",
        a.id,
        String::from_utf8_lossy(a.subtype.as_bytes()),
        a.flags,
        a.rect,
        a.printed(),
        a.repair(),
        a.pending(),
        a.value.holder(),
        a.oc()
    )
}

// ---------------------------------------------------------------- операция

/// Исходы операции одного режима gs на наборе.
#[derive(Default)]
struct Applied {
    files: usize,
    open_errors: BTreeMap<String, usize>,
    /// Итог с правкой / пустая операция.
    changed: usize,
    empty: usize,
    /// Отказ по коду (`annots.not_ready`, `pdf.malformed`, …).
    refused: BTreeMap<String, usize>,
    panics: Vec<String>,
    /// Ошибка записи выхода по коду.
    save_errors: BTreeMap<String, usize>,
    acroform_removed: usize,
    kept: BTreeMap<String, usize>,
    dropped: BTreeMap<String, usize>,
    warnings: BTreeMap<String, usize>,
    /// Время операции, мс, и ключ файла.
    times: Vec<(f64, String)>,
    /// Время операции, мс, на файлах, которые она изменила (ревью диффа П2, Р4).
    times_changed: Vec<f64>,
}

fn apply(set: &str) -> ExitCode {
    use ifpdf_content::edit::annots::{self, Annotations, GsKeys};
    let list = files(set);
    if list.is_empty() {
        eprintln!("набор {set} пуст");
        return ExitCode::from(2);
    }
    let modes: [(&str, GsKeys); 3] = [
        ("без ключей", GsKeys::default()),
        (
            "-dPreserveAnnots=false",
            GsKeys {
                preserve: false,
                ..GsKeys::default()
            },
        ),
        (
            "-dShowAnnots=false",
            GsKeys {
                show: false,
                ..GsKeys::default()
            },
        ),
    ];
    let mut results: Vec<Applied> = modes.iter().map(|_| Applied::default()).collect();
    for (key, path) in &list {
        for ((_, keys), r) in modes.iter().zip(results.iter_mut()) {
            r.files += 1;
            let mut doc = match open(path) {
                Ok(doc) => doc,
                Err(code) => {
                    *r.open_errors.entry(code).or_default() += 1;
                    continue;
                }
            };
            let plan = Annotations::gs(keys);
            let start = std::time::Instant::now();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                annots::apply(&mut doc, &plan, &ifpdf_model::EditOptions::default())
            }));
            let spent = start.elapsed().as_secs_f64() * 1000.0;
            r.times.push((spent, key.clone()));
            let report = match outcome {
                Err(_) => {
                    r.panics.push(key.clone());
                    continue;
                }
                Ok(Err(error)) => {
                    let code = error
                        .message
                        .split(':')
                        .next()
                        .filter(|code| code.starts_with("annots."))
                        .map(str::to_string)
                        .unwrap_or_else(|| error.code().to_string());
                    *r.refused.entry(code).or_default() += 1;
                    continue;
                }
                Ok(Ok(report)) => report,
            };
            if doc.store().changed().next().is_some() {
                r.times_changed.push(spent);
            }
            if doc.store().changed().next().is_some() {
                r.changed += 1;
            } else {
                r.empty += 1;
            }
            r.acroform_removed += usize::from(report.acroform_removed);
            for (name, count) in &report.kept {
                *r.kept.entry(text(name)).or_default() += count;
            }
            for (name, count) in &report.dropped {
                *r.dropped.entry(text(name)).or_default() += count;
            }
            for warning in &report.warnings {
                *r.warnings.entry(warning.code.to_string()).or_default() += 1;
            }
            let options = ifpdf_model::SaveOptions {
                strip_unreachable: report.content_removed,
                ..ifpdf_model::SaveOptions::default()
            };
            if let Err(error) = doc.save(&options) {
                *r.save_errors.entry(error.code().to_string()).or_default() += 1;
            }
        }
    }
    for ((name, _), r) in modes.iter().zip(results.iter_mut()) {
        println!("== {set}, режим gs {name}");
        println!(
            "файлов {}, не открылись {:?}; итог с правкой {}, пусто {}, отказ {:?}, паник {} {:?}, \
             ошибок записи {:?}",
            r.files,
            r.open_errors,
            r.changed,
            r.empty,
            r.refused,
            r.panics.len(),
            r.panics,
            r.save_errors
        );
        println!(
            "/AcroForm снят: {}; оставлено {:?}; снято {:?}; предупреждения {:?}",
            r.acroform_removed, r.kept, r.dropped, r.warnings
        );
        r.times.sort_by(|a, b| a.0.total_cmp(&b.0));
        if let (Some(median), Some(max)) = (r.times.get(r.times.len() / 2), r.times.last()) {
            println!(
                "время операции, мс: медиана {:.3}, максимум {:.3} ({})",
                median.0, max.0, max.1
            );
        }
        r.times_changed.sort_by(f64::total_cmp);
        if let (Some(median), Some(max)) = (
            r.times_changed.get(r.times_changed.len() / 2),
            r.times_changed.last(),
        ) {
            println!(
                "время на изменённых файлах, мс: медиана {median:.3}, максимум {max:.3}, файлов {}",
                r.times_changed.len()
            );
        }
    }
    ExitCode::SUCCESS
}

fn text(name: &ifpdf_model::Name) -> String {
    String::from_utf8_lossy(name.as_bytes()).into_owned()
}

// ---------------------------------------------------------------- перепись П2

/// Подсловарь `key` (ссылка разыменовывается).
fn sub(doc: &Document, dict: &Dict, name: &[u8]) -> Option<Dict> {
    match key(doc, dict, name) {
        Some(Object::Dict(dict)) => Some(dict),
        _ => None,
    }
}

/// Распакованный поток объекта `id`.
fn decoded(doc: &Document, id: ObjId) -> Option<Vec<u8>> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 28);
    doc.decode(stream, 1 << 28, &mut work, |chunk| {
        out.extend_from_slice(chunk)
    })
    .ok()?;
    Some(out)
}

/// Перепись П2 (бриф S1-57, П2 шаги 2–3).
fn placement(set: &str) -> ExitCode {
    use ifpdf_content::{Feature, Interpreter, NoSink, Options};
    use ifpdf_model::{Place, Purpose};
    let list = files(set);
    if list.is_empty() {
        eprintln!("набор {set} пуст");
        return ExitCode::from(2);
    }
    let categories: [&[u8]; 6] = [
        b"Font",
        b"XObject",
        b"ExtGState",
        b"ColorSpace",
        b"Pattern",
        b"Shading",
    ];
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let add = |counts: &mut BTreeMap<String, usize>, what: String| {
        *counts.entry(what).or_default() += 1;
    };
    for (_key, path) in &list {
        let doc = match open(path) {
            Ok(doc) => doc,
            Err(_) => {
                add(&mut counts, "файлы: не открылся".into());
                continue;
            }
        };
        add(&mut counts, "файлы: всего".into());
        let v2 = doc.version().major >= 2;
        let dr = sub(&doc, doc.catalog(), b"AcroForm").and_then(|acro| sub(&doc, &acro, b"DR"));
        let layers = doc.layers().ok();
        let interp = Interpreter::new(&doc, Options::default())
            .ok()
            .map(|r| r.value);
        for (mode, purpose) in [("печать", Purpose::Print), ("экран", Purpose::View)] {
            let mut candidates = false;
            let mut refused = false;
            for at in 1..=doc.page_count() {
                let Some(Ok(page)) = doc.page(at) else {
                    continue;
                };
                let model = match page.annotations_for(purpose) {
                    Ok(read) => read.value,
                    Err(_) => {
                        if page.dict().get(b"Annots").is_some() {
                            add(&mut counts, format!("{mode}: страницы: ошибка модели"));
                        }
                        continue;
                    }
                };
                let mut stamped = false;
                let mut outcome_cache: Option<Option<ifpdf_content::Outcome>> = None;
                let mut kept_rects: Vec<ifpdf_model::Rect> = Vec::new();
                let mut ordered = false;
                for annotation in &model {
                    let subtype = text(&annotation.subtype);
                    let in_d = D.contains(&subtype.as_str());
                    if purpose == Purpose::Print
                        && in_d
                        && let Some(rect) = annotation.rect
                    {
                        kept_rects.push(rect);
                    }
                    if !annotation.shown() {
                        continue;
                    }
                    candidates = true;
                    let here = annotation.id.unwrap_or(annotation.value.holder());
                    let (outcome, refusal) = match annotation.placement(&doc) {
                        Err(_) => ("ошибка placement".to_string(), true),
                        Ok(Place::Stamp { appearance, .. }) => {
                            stamped = true;
                            let dict = annotation.dict();
                            let opaque = |k: &[u8]| number(dict.get(k)).is_none_or(|v| v == 1.0);
                            if !v2 && !(opaque(b"CA") && opaque(b"ca")) {
                                add(
                                    &mut counts,
                                    format!("{mode}: Stamp: /CA или /ca ≠ 1 в PDF 1.x"),
                                );
                            }
                            if purpose == Purpose::Print
                                && !in_d
                                && let Some(rect) = annotation.rect
                                && kept_rects.iter().any(|k| {
                                    k.left < rect.right
                                        && rect.left < k.right
                                        && k.bottom < rect.top
                                        && rect.bottom < k.top
                                })
                            {
                                ordered = true;
                            }
                            if let (Some(dr), Some(bytes)) = (&dr, decoded(&doc, appearance)) {
                                let own = annotation
                                    .appearance
                                    .as_ref()
                                    .and_then(|v| v.dict())
                                    .and_then(|d| sub(&doc, d, b"Resources"))
                                    .unwrap_or_default();
                                let scan = ifpdf_content::edit::scan_buffer(&doc, &bytes, &own);
                                let only_dr = scan.names.iter().any(|use_| {
                                    let cat = ifpdf_content::edit::category_key(use_.category);
                                    categories.contains(&cat)
                                        && !sub(&doc, &own, cat)
                                            .is_some_and(|d| d.contains_key(use_.name.as_bytes()))
                                        && sub(&doc, dr, cat)
                                            .is_some_and(|d| d.contains_key(use_.name.as_bytes()))
                                });
                                if only_dr {
                                    add(
                                        &mut counts,
                                        format!("{mode}: Stamp: имя вида только в /DR"),
                                    );
                                }
                            }
                            (
                                if subtype == "TrapNet" {
                                    "Stamp (TrapNet)".into()
                                } else {
                                    "Stamp".into()
                                },
                                false,
                            )
                        }
                        Ok(Place::Empty) => ("Empty".into(), false),
                        Ok(Place::FlatBBox) => ("FlatBBox".into(), false),
                        Ok(Place::ZeroRect) => ("ZeroRect".into(), true),
                        Ok(Place::Synth) => ("Synth".into(), true),
                        Ok(Place::Refuse(why)) => (format!("Refuse: {why}"), true),
                        Ok(Place::Own) => {
                            let off = match (annotation.oc(), &layers) {
                                (Some(oc), Some(layers)) => {
                                    layers.visible(oc).map(|r| !r.value).unwrap_or(false)
                                }
                                _ => false,
                            };
                            if !annotation.printed() {
                                ("Own: census не исполняет (не печатная)".into(), true)
                            } else if off {
                                ("Own: census не исполняет (выключена слоем)".into(), true)
                            } else {
                                let outcome = outcome_cache.get_or_insert_with(|| {
                                    interp
                                        .as_ref()
                                        .and_then(|i| i.census(&page, &mut NoSink).ok())
                                });
                                match outcome {
                                    None => ("Own: прогон census — ошибка".into(), true),
                                    Some(o) if o.features.contains(&Feature::AnnotationSynth) => {
                                        ("Own: AnnotationSynth страницы".into(), true)
                                    }
                                    Some(o) if o.repairs.iter().any(|w| w.object == Some(here)) => {
                                        ("Own: GsRepair с местом кандидата".into(), true)
                                    }
                                    Some(o)
                                        if o.repairs.iter().any(|w| {
                                            w.object.is_none() || w.text.contains("more such cases")
                                        }) =>
                                    {
                                        ("Own: сводная GsRepair".into(), true)
                                    }
                                    Some(o) if !o.repairs.is_empty() => {
                                        ("Own: GsRepair только в прочем".into(), false)
                                    }
                                    Some(_) => ("Own: пусто".into(), false),
                                }
                            }
                        }
                    };
                    refused |= refusal;
                    add(&mut counts, format!("{mode}: исход: {outcome}"));
                    add(&mut counts, format!("{mode}: исход: {outcome} | {subtype}"));
                }
                if ordered {
                    add(
                        &mut counts,
                        "печать, режим gs без ключей: страницы с порядком Т7".into(),
                    );
                }
                if stamped {
                    add(&mut counts, format!("{mode}: страницы с впечатыванием"));
                    if let Err(error) = ifpdf_content::edit::plan_pages(&doc, &[at], true, true) {
                        refused = true;
                        let code = error.message.split(':').next().unwrap_or("").to_string();
                        add(
                            &mut counts,
                            format!("{mode}: план изоляции: отказ ({:?}, {code})", error.kind),
                        );
                    }
                }
            }
            if candidates {
                add(&mut counts, format!("{mode}: файлы с кандидатами"));
            }
            if refused {
                add(&mut counts, format!("{mode}: файлы с отказом"));
            }
        }
    }
    for (what, n) in &counts {
        println!("{n:>7}  {what}");
    }
    ExitCode::SUCCESS
}

// ---------------------------------------------------------------- сверка П2, часть (а)

/// Свой рендер страницы с аннотациями при 36 dpi и признак компоновщика; ошибка — класс.
fn drawn(doc: &Document, number: usize) -> Result<(ifpdf_render::Plates, bool), String> {
    let page = doc
        .page(number)
        .ok_or_else(|| String::from("нет страницы"))?
        .map_err(|e| format!("страница: {}", e.code()))?;
    let mut options = ifpdf_render::Options::new(36);
    options.annotations = true;
    let plates = match ifpdf_render::render(doc, &page, &options) {
        Ok(rendered) => rendered.plates,
        Err(error) if format!("{error:?}").starts_with("NotReady") => {
            return Err(String::from("NotReady"));
        }
        Err(error) => return Err(format!("рендер: {error:?}").chars().take(60).collect()),
    };
    let composes = ifpdf_render::Composes::new(doc, true)
        .and_then(|c| c.page(&page))
        .map_err(|e| format!("компоновщик: {}", e.code()))?;
    Ok((plates, composes))
}

/// `/Annots` страницы: ссылка разыменована на уровень; страницы нет — `None`.
fn annots_value(doc: &Document, number: usize) -> Option<ifpdf_model::Object> {
    let page = doc.page(number)?.ok()?;
    match page.dict().get(b"Annots")? {
        ifpdf_model::Object::Ref(id) => match &doc.get(*id).ok().flatten()?.body {
            ifpdf_model::Body::Object(object) => Some(object.clone()),
            ifpdf_model::Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

/// Сверка П2, часть (а) (бриф S1-57, П2 шаг 6).
fn compare(set: &str) -> ExitCode {
    use ifpdf_content::edit::annots::{self, Annotations, GsKeys, Purpose};
    let list = files(set);
    if list.is_empty() {
        eprintln!("набор {set} пуст");
        return ExitCode::from(2);
    }
    let modes = [
        ("-dPreserveAnnots=false", Purpose::Print),
        ("-dPreserveAnnots=false -dPrinted=false", Purpose::View),
    ];
    for (mode, purpose) in modes {
        let mut classes: BTreeMap<String, usize> = BTreeMap::new();
        let mut outcomes: BTreeMap<String, usize> = BTreeMap::new();
        let mut differ: Vec<String> = Vec::new();
        let mut panics: Vec<String> = Vec::new();
        let mut files_with = 0usize;
        let mut jobs: Vec<Job> = Vec::new();
        let mut times: Vec<(f64, String)> = Vec::new();
        // Время на файлах со сверкой (ревью диффа П2, Р4).
        let mut times_with: Vec<f64> = Vec::new();
        for (key, path) in &list {
            let Ok(source) = open(path) else {
                *outcomes.entry(String::from("не открылся")).or_default() += 1;
                continue;
            };
            let Ok(mut doc) = open(path) else {
                continue;
            };
            let mut plan = Annotations::gs(&GsKeys {
                preserve: false,
                ..GsKeys::default()
            });
            plan.purpose = purpose;
            let start = std::time::Instant::now();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                annots::apply(&mut doc, &plan, &ifpdf_model::EditOptions::default())
            }));
            times.push((start.elapsed().as_secs_f64() * 1000.0, key.clone()));
            let report = match outcome {
                Err(_) => {
                    panics.push(key.clone());
                    continue;
                }
                Ok(Err(error)) => {
                    let code = error.message.split(':').next().unwrap_or("").to_string();
                    *outcomes.entry(format!("отказ {code}")).or_default() += 1;
                    continue;
                }
                Ok(Ok(report)) => report,
            };
            // Страницы сверки: с впечатыванием и с изменённым `/Annots` — там кандидаты
            // сняты или дали `stamped_empty` (ревью диффа П2, Д1).
            let mut pages: BTreeSet<usize> = report.pages.iter().copied().collect();
            for number in 1..=source.page_count() {
                if annots_value(&source, number) != annots_value(&doc, number) {
                    pages.insert(number);
                }
            }
            if pages.is_empty() {
                *outcomes
                    .entry(String::from("без изменений страниц"))
                    .or_default() += 1;
                continue;
            }
            files_with += 1;
            times_with.extend(times.last().map(|(spent, _)| *spent));
            let kind = if report.pages.is_empty() {
                "без впечатывания, /Annots изменён"
            } else {
                "с впечатыванием"
            };
            *outcomes.entry(String::from(kind)).or_default() += 1;
            let options = ifpdf_model::SaveOptions {
                strip_unreachable: report.content_removed,
                ..ifpdf_model::SaveOptions::default()
            };
            let saved = match doc.save(&options) {
                Ok(saved) => saved.bytes.to_vec(),
                Err(error) => {
                    *classes
                        .entry(format!("запись: {}", error.code()))
                        .or_default() += 1;
                    continue;
                }
            };
            let Ok(out) = Document::open(Bytes::from(saved.clone()), &Limits::default()) else {
                *classes
                    .entry(String::from("выход не открылся"))
                    .or_default() += 1;
                continue;
            };
            let Ok(input) = std::fs::read(path) else {
                *classes.entry(String::from("вход не читается")).or_default() += 1;
                continue;
            };
            let input = Arc::new(input);
            let output = Arc::new(saved);
            let dr = sub(&source, source.catalog(), b"AcroForm")
                .and_then(|acro| sub(&source, &acro, b"DR"));
            for number in &pages {
                jobs.push(Job {
                    key: key.clone(),
                    number: *number,
                    input: Arc::clone(&input),
                    output: Arc::clone(&output),
                    marks: marks(&source, *number, purpose, dr.as_ref()),
                    composes: composes(&source, *number) != composes(&out, *number),
                });
            }
            for number in &pages {
                let class = match (drawn(&source, *number), drawn(&out, *number)) {
                    (Err(why), _) if why == "NotReady" => String::from("вход не рисуется"),
                    (Err(why), _) => format!("вход: {why}"),
                    (Ok(_), Err(why)) => {
                        differ.push(format!("{key}:{number} выход: {why}"));
                        String::from("расхождение")
                    }
                    (Ok((_, ca)), Ok((_, cb))) if ca != cb => {
                        format!("компоновщик (вход {ca}, выход {cb})")
                    }
                    (Ok((a, _)), Ok((b, _))) if a == b => String::from("равно"),
                    (Ok(_), Ok(_)) => {
                        differ.push(format!("{key}:{number}"));
                        String::from("расхождение")
                    }
                };
                *classes.entry(class).or_default() += 1;
            }
        }
        println!("== {set}, режим gs {mode}");
        println!(
            "файлов {}: {outcomes:?}; паник {} {panics:?}",
            list.len(),
            panics.len()
        );
        println!(
            "файлов со сверкой {files_with}; страницы (а) {}, по классам: {classes:?}",
            classes.values().sum::<usize>()
        );
        times.sort_by(|a, b| a.0.total_cmp(&b.0));
        if let (Some(median), Some(max)) = (times.get(times.len() / 2), times.last()) {
            println!(
                "время операции, мс: медиана {:.3}, максимум {:.3} ({}), файлов {}",
                median.0,
                max.0,
                max.1,
                times.len()
            );
        }
        times_with.sort_by(f64::total_cmp);
        if let (Some(median), Some(max)) = (times_with.get(times_with.len() / 2), times_with.last())
        {
            println!(
                "время на файлах со сверкой, мс: медиана {median:.3}, максимум {max:.3}, файлов {}",
                times_with.len()
            );
        }
        for line in differ.iter().take(100) {
            println!("  расхождение {line}");
        }
        if differ.len() > 100 {
            println!("  … и ещё {}", differ.len() - 100);
        }
        let printed = purpose == Purpose::Print;
        let started = std::time::Instant::now();
        let results = run_gs(&jobs, printed);
        let mut by_class: BTreeMap<String, usize> = BTreeMap::new();
        let mut lines: Vec<String> = Vec::new();
        let mut blind: Vec<String> = Vec::new();
        for (job, (class, detail, control)) in jobs.iter().zip(&results) {
            *by_class.entry(class.clone()).or_default() += 1;
            if !control {
                let kinds: BTreeSet<&str> = job
                    .marks
                    .iter()
                    .filter_map(|m| m.stamped.as_deref())
                    .collect();
                blind.push(format!("{}:{} {kinds:?}", job.key, job.number));
            }
            if class != "равно" {
                lines.push(format!("{}:{} {class}: {detail}", job.key, job.number));
            }
        }
        println!(
            "страниц (в) {}, gs {:.1} с; по классам (в): {by_class:?}",
            jobs.len(),
            started.elapsed().as_secs_f64()
        );
        println!(
            "контроль (в): вход без аннотаций (-dShowAnnots=false -dShowAcroForm=false) равен выходу на {} стр. {blind:?}",
            blind.len()
        );
        for line in &lines {
            println!("  (в) {line}");
        }
    }
    ExitCode::SUCCESS
}

// ---------------------------------------------------------------- сверка П2, часть (в)

const GS: &str = "/opt/homebrew/bin/gs";
const DPI: u32 = 36;

/// Страница части (в): входной и выходной файл, места аннотаций входа, признак
/// компоновщика сторон разный.
struct Job {
    key: String,
    number: usize,
    input: Arc<Vec<u8>>,
    output: Arc<Vec<u8>>,
    marks: Vec<Mark>,
    composes: bool,
}

/// Аннотация входа на растре: `/Rect` в пикселях (x0, y0, x1, y1; y вниз) и признаки,
/// которыми объясняется отличие внутри него.
struct Mark {
    rect: [f64; 4],
    tags: BTreeSet<&'static str>,
    /// Подтип впечатанной аннотации; `None` — не впечатана.
    stamped: Option<String>,
}

/// Пластины gs: размер и отсчёты по имени краски.
struct Raster {
    width: u32,
    height: u32,
    planes: BTreeMap<Vec<u8>, Vec<u32>>,
}

/// Признак компоновщика страницы с аннотациями (как в части (а)); ошибка — `None`.
fn composes(doc: &Document, number: usize) -> Option<bool> {
    let page = doc.page(number)?.ok()?;
    ifpdf_render::Composes::new(doc, true)
        .and_then(|c| c.page(&page))
        .ok()
}

/// Прозрачность в ресурсах или группе потока вида (табл. 57, 128, §11.6.6).
fn transparent(doc: &Document, appearance: &Dict) -> bool {
    if appearance.contains_key(b"Group") {
        return true;
    }
    let Some(states) = sub(doc, appearance, b"Resources").and_then(|r| sub(doc, &r, b"ExtGState"))
    else {
        return false;
    };
    states.iter().any(|(_, value)| {
        let Raw::Dict(state) = raw(doc, Some(value)) else {
            return false;
        };
        let alpha = |k: &[u8]| number(key(doc, &state, k).as_ref()).is_some_and(|v| v != 1.0);
        let blend = key(doc, &state, b"BM").is_some_and(|bm| {
            bm.as_name()
                .is_none_or(|n| n != b"Normal" && n != b"Compatible")
        });
        let mask = key(doc, &state, b"SMask").is_some_and(|m| m.as_name() != Some(b"None"));
        alpha(b"CA") || alpha(b"ca") || blend || mask
    })
}

/// Аннотации страницы `number` входа в режиме `purpose`: место на растре gs (`MediaBox`,
/// `/Rotate`, 36 dpi) и признаки классов (в).
fn marks(doc: &Document, at: usize, purpose: ifpdf_model::Purpose, dr: Option<&Dict>) -> Vec<Mark> {
    use ifpdf_model::Place;
    let categories: [&[u8]; 6] = [
        b"Font",
        b"XObject",
        b"ExtGState",
        b"ColorSpace",
        b"Pattern",
        b"Shading",
    ];
    let Some(Ok(page)) = doc.page(at) else {
        return Vec::new();
    };
    let Ok(ifpdf_model::Read { value: model, .. }) = page.annotations_for(purpose) else {
        return Vec::new();
    };
    let media = page.media_box();
    let (w, h) = (media.right - media.left, media.top - media.bottom);
    let scale = f64::from(DPI) / 72.0;
    let rotate = page.rotate();
    let device = |x: f64, y: f64| {
        let (u, v) = (x - media.left, y - media.bottom);
        let (px, py) = match rotate {
            90 => (v, u),
            180 => (w - u, v),
            270 => (h - v, w - u),
            _ => (u, h - v),
        };
        (px * scale, py * scale)
    };
    let mut out = Vec::new();
    for annotation in &model {
        let Some(rect) = annotation.rect else {
            continue;
        };
        let (ax, ay) = device(rect.left, rect.bottom);
        let (bx, by) = device(rect.right, rect.top);
        let mut tags = BTreeSet::new();
        let subtype = text(&annotation.subtype);
        if subtype == "Popup" {
            tags.insert("по стандарту: Popup");
        }
        let dict = annotation.dict();
        let mut stamped = None;
        if annotation.shown()
            && let Ok(Place::Stamp { appearance, .. }) = annotation.placement(doc)
        {
            stamped = Some(subtype.clone());
            if annotation.oc().is_some() {
                tags.insert("по стандарту: /OC");
            }
            let alpha = |k: &[u8]| number(dict.get(k)).is_some_and(|v| v != 1.0);
            let states = sub(doc, dict, b"AP")
                .is_some_and(|ap| matches!(raw(doc, ap.get(b"N")), Raw::Dict(_)));
            let own = annotation.appearance.as_ref().and_then(|v| v.dict());
            if subtype == "Highlight"
                || alpha(b"CA")
                || alpha(b"ca")
                || dict.contains_key(b"BM")
                || (states && own.is_some_and(|d| transparent(doc, d)))
            {
                tags.insert("компоновщик");
            }
            if let (Some(dr), Some(bytes)) = (dr, decoded(doc, appearance)) {
                let own = own
                    .and_then(|d| sub(doc, d, b"Resources"))
                    .unwrap_or_default();
                let scan = ifpdf_content::edit::scan_buffer(doc, &bytes, &own);
                let only_dr = scan.names.iter().any(|use_| {
                    let cat = ifpdf_content::edit::category_key(use_.category);
                    categories.contains(&cat)
                        && !sub(doc, &own, cat)
                            .is_some_and(|d| d.contains_key(use_.name.as_bytes()))
                        && sub(doc, dr, cat).is_some_and(|d| d.contains_key(use_.name.as_bytes()))
                });
                if only_dr {
                    tags.insert("gs подставляет шрифт");
                }
            }
        }
        out.push(Mark {
            rect: [ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)],
            tags,
            stamped,
        });
    }
    out
}

/// gs `tiffsep -r36` страницы `page` в папке `dir`: `printed` — `-dPrinted`, иначе
/// `-dPrinted=false` (как `transfer_stand.rs`); `show` — без него `-dShowAnnots=false -dShowAcroForm=false`.
fn gs_raster(
    dir: &Path,
    bytes: &[u8],
    page: usize,
    printed: bool,
    show: bool,
) -> Result<Raster, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("папка: {e}"))?;
    let input = dir.join("in.pdf");
    std::fs::write(&input, bytes).map_err(|e| format!("запись: {e}"))?;
    let mut command = std::process::Command::new(GS);
    command.args([
        "-q",
        "-dNOPAUSE",
        "-dBATCH",
        "-dSAFER",
        if printed {
            "-dPrinted"
        } else {
            "-dPrinted=false"
        },
        // По умолчанию tiffsep держит 10 плашек (FACTS, замер S1-13); 60 — наибольшее.
        "-dMaxSpots=60",
        "-sDEVICE=tiffsep",
        "-sCompression=none",
    ]);
    if !show {
        command.args(["-dShowAnnots=false", "-dShowAcroForm=false"]);
    }
    command
        .arg(format!("-r{DPI}"))
        .arg(format!("-dFirstPage={page}"))
        .arg(format!("-dLastPage={page}"))
        .arg(format!("-sOutputFile={}", dir.join("p.tif").display()))
        .arg(&input);
    let status = command.output().map_err(|e| format!("gs: {e}"))?;
    if !status.status.success() {
        return Err(format!("gs: код {:?}", status.status.code()));
    }
    let mut planes = BTreeMap::new();
    let (mut width, mut height) = (0, 0);
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Some(name) = file
            .strip_prefix("p(")
            .and_then(|rest| rest.strip_suffix(").tif"))
        else {
            continue;
        };
        let data = std::fs::read(entry.path()).map_err(|e| e.to_string())?;
        let gray = gsref::read::tiff(&data, 1 << 28).map_err(|e| format!("tiff: {e:?}"))?;
        width = gray.width;
        height = gray.height;
        let samples = match gray.ink {
            gsref::Samples::U8(v) => v.into_iter().map(u32::from).collect(),
            gsref::Samples::U16(v) => v.into_iter().map(u32::from).collect(),
        };
        planes.insert(name.as_bytes().to_vec(), samples);
    }
    let _ = std::fs::remove_dir_all(dir);
    if planes.is_empty() {
        return Err(String::from("gs: пластин нет"));
    }
    Ok(Raster {
        width,
        height,
        planes,
    })
}

/// Отличающиеся пиксели (по всем краскам; краски нет с одной стороны — нули) и
/// наибольшее отличие отсчёта.
fn diff_pixels(a: &Raster, b: &Raster) -> (BTreeSet<(u32, u32)>, u32) {
    let names: BTreeSet<&Vec<u8>> = a.planes.keys().chain(b.planes.keys()).collect();
    let (mut pixels, mut most) = (BTreeSet::new(), 0);
    for name in names {
        let (va, vb) = (a.planes.get(name), b.planes.get(name));
        for at in 0..(a.width as usize * a.height as usize) {
            let x = va.and_then(|v| v.get(at)).copied().unwrap_or(0);
            let y = vb.and_then(|v| v.get(at)).copied().unwrap_or(0);
            if x != y {
                most = most.max(x.abs_diff(y));
                pixels.insert((
                    (at % a.width as usize) as u32,
                    (at / a.width as usize) as u32,
                ));
            }
        }
    }
    (pixels, most)
}

/// Расстояние от центра пикселя до границы прямоугольника.
fn to_edge(rect: &[f64; 4], col: u32, row: u32) -> f64 {
    let (x, y) = (f64::from(col) + 0.5, f64::from(row) + 0.5);
    let [x0, y0, x1, y1] = *rect;
    if (x0..=x1).contains(&x) && (y0..=y1).contains(&y) {
        (x - x0).min(x1 - x).min(y - y0).min(y1 - y)
    } else {
        let dx = (x0 - x).max(x - x1).max(0.0);
        let dy = (y0 - y).max(y - y1).max(0.0);
        dx.hypot(dy)
    }
}

/// Класс (в) страницы и подробность.
fn classify(job: &Job, a: &Raster, b: &Raster) -> (String, String) {
    if (a.width, a.height) != (b.width, b.height) {
        return (
            String::from("расхождение"),
            format!("размер {}×{} и {}×{}", a.width, a.height, b.width, b.height),
        );
    }
    let (pixels, most) = diff_pixels(a, b);
    if pixels.is_empty() {
        return (String::from("равно"), String::new());
    }
    let detail = format!("пикселей {}, наибольшее {most}", pixels.len());
    let inner: Vec<&(u32, u32)> = pixels
        .iter()
        .filter(|(c, r)| !job.marks.iter().any(|m| to_edge(&m.rect, *c, *r) <= 1.5))
        .collect();
    if inner.is_empty() {
        return (String::from("край"), detail);
    }
    let mut tags: BTreeSet<&str> = BTreeSet::new();
    let mut unexplained = 0usize;
    for (col, row) in &inner {
        let (x, y) = (f64::from(*col) + 0.5, f64::from(*row) + 0.5);
        let here: Vec<&Mark> = job
            .marks
            .iter()
            .filter(|m| {
                !m.tags.is_empty()
                    && (m.rect[0] - 1.5..=m.rect[2] + 1.5).contains(&x)
                    && (m.rect[1] - 1.5..=m.rect[3] + 1.5).contains(&y)
            })
            .collect();
        if here.is_empty() {
            unexplained += 1;
        }
        for mark in here {
            tags.extend(mark.tags.iter().copied());
        }
    }
    let outside = inner
        .iter()
        .filter(|(col, row)| {
            let (x, y) = (f64::from(*col) + 0.5, f64::from(*row) + 0.5);
            !job.marks.iter().any(|m| {
                (m.rect[0] - 1.5..=m.rect[2] + 1.5).contains(&x)
                    && (m.rect[1] - 1.5..=m.rect[3] + 1.5).contains(&y)
            })
        })
        .count();
    if unexplained > 0 {
        if job.composes {
            tags.insert("компоновщик");
        } else {
            return (
                String::from("расхождение"),
                format!(
                    "{detail}; вне края {}, не объяснено {unexplained}, вне всех /Rect {outside}",
                    inner.len()
                ),
            );
        }
    }
    let class: Vec<&str> = tags.into_iter().collect();
    (
        class.join(" + "),
        format!("{detail}; вне края {}", inner.len()),
    )
}

/// Часть (в): gs входа и выхода каждой страницы, `ANNOTS_STAND_JOBS` процессов.
/// Третье — контроль: gs входа без аннотаций и виджетов отличается от выхода (впечатанное
/// видно на растре, равенство (в) не пустое).
fn run_gs(jobs: &[Job], printed: bool) -> Vec<(String, String, bool)> {
    let root = std::env::var_os("ANNOTS_STAND_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("annots_stand-{}", std::process::id()))
        });
    let workers = std::env::var("ANNOTS_STAND_JOBS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(8)
        .max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: std::sync::Mutex<Vec<Option<(String, String, bool)>>> =
        std::sync::Mutex::new(vec![None; jobs.len()]);
    std::thread::scope(|scope| {
        for worker in 0..workers {
            let (root, next, results) = (&root, &next, &results);
            scope.spawn(move || {
                let dir = root.join(format!("w{worker}"));
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = jobs.get(at) else {
                        break;
                    };
                    let a = gs_raster(&dir, &job.input, job.number, printed, true);
                    let b = gs_raster(&dir, &job.output, job.number, printed, true);
                    let bare = gs_raster(&dir, &job.input, job.number, printed, false);
                    let control = match (&bare, &b) {
                        (Ok(bare), Ok(b)) => {
                            (bare.width, bare.height) != (b.width, b.height)
                                || !diff_pixels(bare, b).0.is_empty()
                        }
                        _ => false,
                    };
                    // Проверка самой классификации: вход без аннотаций против выхода —
                    // отличия обязаны лечь в `/Rect` впечатанных («вне всех /Rect» 0).
                    let a = if std::env::var_os("ANNOTS_STAND_NEGATIVE").is_some() {
                        bare
                    } else {
                        a
                    };
                    let (class, detail) = match (a, b) {
                        (Err(why), _) => (String::from("gs: вход не рисуется"), why),
                        (Ok(_), Err(why)) => (String::from("расхождение"), format!("выход: {why}")),
                        (Ok(a), Ok(b)) => classify(job, &a, &b),
                    };
                    let result = (class, detail, control);
                    if let Ok(mut all) = results.lock() {
                        all[at] = Some(result);
                    }
                }
            });
        }
    });
    results
        .into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.unwrap_or_else(|| (String::from("нет итога"), String::new(), false)))
        .collect()
}
