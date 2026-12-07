//! Перепись корпуса (бриф S1-14, Р13): список стенда `gsref` на каждую страницу.
//!
//! `cargo run --release -p ifpdf-render --example census -- <список> > pages.tsv`
//!
//! Вход — список `путь[\tметка…]`; выход — TSV `путь\tметка\tстраница\tтеги\tsha256`,
//! строка на страницу. Теги — признаки переписи (`Interpreter::inks`, с печатными
//! аннотациями, как рецепт по умолчанию) и `ready`, если у страницы нет неготового
//! (`ifpdf_render::missing`, та же функция, что у рендера); отказ — тег `error.<код>`.
//! Строки с тегом `ready` — список стенда для `render_stand`. Тег `gs_compositor` —
//! компоновщик включён (`ifpdf_render::compositor_enabled`, бриф S1-20, Р2), и тогда же
//! `gs_compositor_idle`, если прозрачного не нарисовано (признаков R10 и R10+ нет, кроме
//! `page_group` и признаков группы страницы — `/I`, `/K`, `/S`, `/CS` — при отсутствии
//! групп форм). В stderr — сводка: неготовые страницы и файлы по задачам, страницы,
//! которые ждут только одну задачу, и счёт `gs_compositor_idle`.
//!
//! `PDFE_CENSUS_OC=1` (бриф S1-21, З1) — ещё теги слоёв по предупреждениям прохода
//! страницы и открытия документа: `oc.by_standard` и его вид (Р1), `oc.no_properties`
//! (`/OC` без `/OCProperties`), `oc.as_reading` (`/AS` при печати — как gs),
//! `oc.ocmd_array_as`, `oc.ve`, `oc.ocgs_none_base_off`, `oc.direct`, `oc.p`,
//! `oc.other` (прочие `pdf.oc`), `oc.bdc_not_named` (`BDC /OC` не именем ресурса или не
//! словарём), `oc.gs_limit` (вложенность за пределом gs), `oc.repair` (починки gs);
//! `annot.by_standard` — отбор аннотаций по стандарту (Р2: 3D без `Print`, `/OC`
//! аннотации, `Link` с `/BS`).
//!
//! `PDFE_CENSUS_ANNOTS=<файл>` (бриф S1-21, З2, З3) — строка на каждую печатную
//! аннотацию: путь, страница, номер в `/Annots`, подтип, `/F`, вид (`stream`, `own`,
//! `empty`), ключи словаря со строением значения (числа и имена — значениями, строки —
//! только «str», словари — ключами; у `/AP` — и словарь потока вида).
//!
//! Ещё в stderr (бриф S1-24, Р8) — страницы с обводкой и прозрачностью в ресурсах по
//! таблице `research/27` §1 (компоновщик gs включён — заливка, изображение и текст
//! стирают память распознавателя, а рендер до S1-20 их на неё не замыкает): строка
//! `прозрачность\t<путь>\t<страница>\t<ready или ->` и их число.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use ifpdf_content::{Feature, Interpreter, Options};
use ifpdf_model::{Bytes, Category, Document, Limits, ObjId, Object, Page, Read, Resources, Value};

fn main() -> ExitCode {
    let Some(list) = std::env::args().nth(1) else {
        eprintln!("census <список>");
        return ExitCode::from(2);
    };
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("{list}: {e}");
            return ExitCode::from(2);
        }
    };
    let base = Path::new(&list).parent().unwrap_or(Path::new("."));
    let rows = match gsref::inputs::parse_list(&text, base) {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    // Бриф S1-21, З1: `PDFE_CENSUS_OC=1` — теги слоёв по предупреждениям прохода.
    let oc_tags = std::env::var_os("PDFE_CENSUS_OC").is_some_and(|v| v == "1");
    // Бриф S1-21, З2, З3: печатные аннотации в отдельный файл.
    let mut annots_out = match std::env::var_os("PDFE_CENSUS_ANNOTS") {
        Some(file) => match std::fs::File::create(&file) {
            Ok(file) => Some(std::io::BufWriter::new(file)),
            Err(e) => {
                eprintln!("{}: {e}", Path::new(&file).display());
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    // Сводка в stderr: неготовые по задачам — страниц и файлов; страницы, которые ждут
    // только одну задачу.
    let mut by_task: BTreeMap<&'static str, (usize, BTreeSet<String>)> = BTreeMap::new();
    let mut only: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut pages, mut ready, mut errors) = (0usize, 0usize, 0usize);
    let mut idle = 0usize;
    let annotations = Options::default().annotations;
    // Р8 S1-24: страницы с обводкой и прозрачностью в ресурсах, из них готовые.
    let (mut transparent, mut transparent_ready) = (0usize, 0usize);
    for row in rows {
        let label = row.label.clone().unwrap_or_default();
        let path = row.path.display().to_string();
        let bytes = match std::fs::read(&row.path) {
            Ok(bytes) => bytes,
            Err(_) => {
                let _ = writeln!(out, "{path}\t{label}\t1\terror.io\t");
                errors += 1;
                continue;
            }
        };
        let sha = gsref::hex(&gsref::sha256(&bytes));
        let doc = match Document::open(Bytes::from(bytes), &Limits::default()) {
            Ok(doc) => doc,
            Err(e) => {
                let _ = writeln!(out, "{path}\t{label}\t1\terror.{}\t{sha}", e.kind.code());
                errors += 1;
                continue;
            }
        };
        let mut doc_tags = Vec::new();
        let interpreter = match Interpreter::new(&doc, Options::default()) {
            Ok(read) => {
                if oc_tags {
                    doc_tags = oc_signals(doc.warnings().iter().chain(&read.warnings));
                }
                read.value
            }
            Err(e) => {
                let _ = writeln!(out, "{path}\t{label}\t1\terror.{}\t{sha}", e.kind.code());
                errors += 1;
                continue;
            }
        };
        for number in 1..=doc.page_count() {
            let tags = match doc.page(number) {
                Some(Ok(page)) => match interpreter.inks(&page) {
                    Ok(outcome) if annots_out.is_some() => {
                        if let (Some(out), Ok(read)) = (annots_out.as_mut(), page.annotations()) {
                            for (index, annotation) in read.value.iter().enumerate() {
                                if annotation.printed() {
                                    let _ = writeln!(
                                        out,
                                        "{path}\t{number}\t{index}\t{}",
                                        describe(&doc, annotation)
                                    );
                                }
                            }
                        }
                        let _ = outcome;
                        String::from("annots")
                    }
                    Ok(outcome) => {
                        let mut features = outcome.features.clone();
                        let composing =
                            ifpdf_render::compositor_enabled(&doc, &page, annotations, &features);
                        let composing = match composing {
                            Ok(composing) => composing,
                            Err(e) => {
                                errors += 1;
                                pages += 1;
                                let _ = writeln!(
                                    out,
                                    "{path}\t{label}\t{number}\terror.{}\t{sha}",
                                    e.code()
                                );
                                continue;
                            }
                        };
                        if composing {
                            features.insert(Feature::GsCompositor);
                        }
                        let mut tags: Vec<&str> = features.iter().map(|f| f.name()).collect();
                        if oc_tags {
                            let mut oc =
                                oc_signals(outcome.warnings.iter().chain(&outcome.repairs));
                            oc.extend(&doc_tags);
                            oc.sort_unstable();
                            oc.dedup();
                            tags.extend(oc);
                        }
                        // Признаки группы страницы (`/I`, `/K`, `/S`, `/CS`) без групп форм —
                        // не нарисованное.
                        let forms = features.contains(&Feature::FormGroup);
                        let drawn = features.iter().any(|f| {
                            f.task().starts_with("R10")
                                && !matches!(f, Feature::PageGroup | Feature::GsCompositor)
                                && (forms
                                    || !matches!(
                                        f,
                                        Feature::GroupIsolated
                                            | Feature::GroupKnockout
                                            | Feature::GroupSpace
                                            | Feature::GroupSubtype
                                    ))
                        });
                        if composing && !drawn {
                            tags.push("gs_compositor_idle");
                            idle += 1;
                        }
                        let missing = ifpdf_render::missing(&features);
                        if missing.is_empty() {
                            tags.push("ready");
                            ready += 1;
                        }
                        if outcome.features.contains(&Feature::Stroke) && transparency(&doc, &page)
                        {
                            transparent += 1;
                            transparent_ready += usize::from(missing.is_empty());
                            let mark = if missing.is_empty() { "ready" } else { "-" };
                            eprintln!("прозрачность\t{path}\t{number}\t{mark}");
                        }
                        for m in &missing {
                            let entry = by_task.entry(m.task).or_default();
                            entry.0 += 1;
                            entry.1.insert(path.clone());
                        }
                        if let [m] = &missing[..] {
                            *only.entry(m.task).or_default() += 1;
                        }
                        tags.join(",")
                    }
                    Err(e) => {
                        errors += 1;
                        format!("error.{}", e.kind.code())
                    }
                },
                Some(Err(e)) => {
                    errors += 1;
                    format!("error.{}", e.kind.code())
                }
                None => {
                    errors += 1;
                    "error.page".into()
                }
            };
            pages += 1;
            let _ = writeln!(out, "{path}\t{label}\t{number}\t{tags}\t{sha}");
        }
    }
    eprintln!("страниц {pages}, готовых {ready}, ошибок {errors}");
    eprintln!("компоновщик включён, прозрачного не нарисовано: {idle}");
    eprintln!(
        "с обводкой и прозрачностью в ресурсах {transparent}, из них готовых {transparent_ready}"
    );
    eprintln!("задача\tстраниц\tфайлов\tждут только её");
    for (task, (count, files)) in &by_task {
        let alone = only.get(task).copied().unwrap_or(0);
        eprintln!("{task}\t{count}\t{}\t{alone}", files.len());
    }
    ExitCode::SUCCESS
}

/// Печатная аннотация одной строкой (бриф S1-21, З2, З3): подтип, `/F`, вид, ключи.
fn describe(doc: &Document, annotation: &ifpdf_model::Annotation) -> String {
    let view = match annotation.appearance() {
        ifpdf_model::Appearance::Stream(_) => "stream",
        ifpdf_model::Appearance::Own => "own",
        ifpdf_model::Appearance::Empty => "empty",
    };
    let mut keys: Vec<String> = annotation
        .dict()
        .iter()
        .map(|(key, value)| {
            // `/AP` глубже: числа `/BBox` и `/Matrix` потока вида (З2, Р4).
            let depth = if key.as_bytes() == b"AP" { 4 } else { 2 };
            format!(
                "{}={}",
                String::from_utf8_lossy(key.as_bytes()),
                shape(doc, value, depth)
            )
        })
        .collect();
    keys.sort();
    format!(
        "{}\t{}\t{view}\t{}",
        String::from_utf8_lossy(annotation.subtype.as_bytes()),
        annotation.flags,
        keys.join(" ")
    )
}

/// Строение значения: числа и имена — как есть, строки — «str», массивы — элементами
/// (не больше 8), словари — ключами; ссылка раскрывается на `depth` уровней.
fn shape(doc: &Document, value: &ifpdf_model::Object, depth: u32) -> String {
    use ifpdf_model::Object;
    match value {
        Object::Null => "null".into(),
        Object::Bool(b) => b.to_string(),
        Object::Int(n) => n.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(name) => format!("/{}", String::from_utf8_lossy(name.as_bytes())),
        Object::Str(_) => "str".into(),
        Object::Array(items) if depth > 0 => {
            let mut parts: Vec<String> = items
                .iter()
                .take(8)
                .map(|item| shape(doc, item, depth - 1))
                .collect();
            if items.len() > 8 {
                parts.push(format!("…{}", items.len()));
            }
            format!("[{}]", parts.join(","))
        }
        Object::Array(items) => format!("arr{}", items.len()),
        Object::Dict(dict) => {
            let mut keys: Vec<String> = dict
                .iter()
                .map(|(key, value)| {
                    let key = String::from_utf8_lossy(key.as_bytes()).into_owned();
                    // Значения — только у ключей без ссылок вверх (`/Parent`, `/P`, `/Kids`).
                    if depth > 0 && !matches!(key.as_str(), "Parent" | "P" | "Kids") {
                        format!("{key}={}", shape(doc, value, depth - 1))
                    } else {
                        key
                    }
                })
                .collect();
            keys.sort();
            format!("{{{}}}", keys.join(","))
        }
        Object::Ref(id) if depth > 0 => match doc.get(*id) {
            Ok(Some(parsed)) => match &parsed.body {
                ifpdf_model::Body::Object(object) => format!("@{}", shape(doc, object, depth - 1)),
                // Словарь потока — ключами со значениями (`/BBox`, `/Matrix` вида).
                ifpdf_model::Body::Stream(stream) => format!(
                    "@stream{}",
                    shape(doc, &Object::Dict(stream.dict.clone()), depth - 1)
                ),
            },
            Ok(None) => "@missing".into(),
            Err(_) => "@error".into(),
        },
        Object::Ref(_) => "ref".into(),
    }
}

/// Теги слоёв по предупреждениям прохода страницы или открытия документа (бриф S1-21,
/// З1); теги документа идут на каждую его страницу.
fn oc_signals<'w>(warnings: impl Iterator<Item = &'w ifpdf_model::Warning>) -> Vec<&'static str> {
    let mut tags = std::collections::BTreeSet::new();
    for w in warnings {
        let text = w.text.as_str();
        let tag = match w.code {
            "pdf.by_standard" if text.starts_with("layer:") => {
                if text.contains("§8.11.4.2") {
                    tags.insert("oc.by_standard.properties");
                }
                if text.contains("§8.11.2.3") {
                    tags.insert("oc.by_standard.intent");
                }
                if text.contains("§8.11.4.4") {
                    tags.insert("oc.by_standard.usage");
                }
                "oc.by_standard"
            }
            "pdf.by_standard" if text.starts_with("annotation:") => "annot.by_standard",
            "pdf.oc" if text.starts_with("no /OCProperties") => "oc.no_properties",
            "pdf.oc" if text.starts_with("OCMD without OCG with /BaseState /OFF") => {
                "oc.ocgs_none_base_off"
            }
            "pdf.oc" if text.contains("direct dictionary") => "oc.direct",
            "pdf.oc" if text.starts_with("/P of the OCMD dictionary") => "oc.p",
            "pdf.oc" => "oc.other",
            "pdf.gs_reading" if text.contains("/AS with /Event /Print") => "oc.as_reading",
            "pdf.gs_reading" if text.contains("OCMD with an /OCGs array") => "oc.ocmd_array_as",
            "pdf.gs_reading" if text.contains("/VE") => "oc.ve",
            "pdf.content" if text.starts_with("BDC /OC") => "oc.bdc_not_named",
            "pdf.gs_limit" if text.contains("BDC") || text.contains("EMC") => "oc.gs_limit",
            "pdf.gs_repair"
                if text.contains("/OC") || text.contains("BMC/BDC") || text.contains("EMC in") =>
            {
                "oc.repair"
            }
            _ => continue,
        };
        tags.insert(tag);
    }
    tags.into_iter().collect()
}

/// Прозрачность в ресурсах страницы по таблице `research/27` §1: обход всех записей
/// ресурсов страницы и рекурсивно форм, узоров, шрифтов Type 3, затем аннотаций; каждый
/// объект — один раз. Ошибка чтения — «нет» (оценка для счётчика риска, не правило
/// рендера).
fn transparency(doc: &Document, page: &Page<'_>) -> bool {
    let mut seen = BTreeSet::new();
    if resources(doc, page.resources(), &mut seen) {
        return true;
    }
    let Ok(annotations) = page.annotations() else {
        return false;
    };
    annotations
        .value
        .iter()
        .any(|a| a.subtype.as_bytes() == b"Highlight" || gstate(doc, &a.value))
}

fn deref(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(Object::Ref(id)) => doc.value(*id).ok().flatten(),
        _ => Some(value),
    }
}

fn number(doc: &Document, value: Option<Value>) -> Option<f64> {
    match deref(doc, value?)?.object()? {
        Object::Int(v) => Some(*v as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// Ключи прозрачности словаря `ExtGState` или аннотации: `/CA`, `/ca` ≠ 1; `/BM` — имя,
/// не `Normal` и не `Compatible` (массив — нет); `/SMask` — словарь или имя, кроме `None`.
fn gstate(doc: &Document, dict: &Value) -> bool {
    for key in [&b"CA"[..], b"ca"] {
        if number(doc, dict.key(key)).is_some_and(|v| v != 1.0) {
            return true;
        }
    }
    let name = |key: &[u8]| dict.key(key).and_then(|v| deref(doc, v));
    if let Some(bm) = name(b"BM")
        && let Some(Object::Name(n)) = bm.object()
        && !matches!(n.as_bytes(), b"Normal" | b"Compatible")
    {
        return true;
    }
    if let Some(mask) = name(b"SMask") {
        match mask.object() {
            Some(Object::Name(n)) if n.as_bytes() != b"None" => return true,
            Some(Object::Dict(_)) => return true,
            _ => {}
        }
    }
    false
}

fn resources(doc: &Document, res: &Resources<'_>, seen: &mut BTreeSet<ObjId>) -> bool {
    let entries = |category| {
        res.entries(category)
            .map(|read| read.value)
            .unwrap_or_default()
    };
    for (_, value) in entries(Category::ExtGState) {
        if gstate(doc, &value) {
            return true;
        }
    }
    let mut nested = Vec::new();
    for (_, value) in entries(Category::XObject) {
        if value.id().is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        let Some(dict) = value.dict() else { continue };
        match dict.get(b"Subtype").and_then(Object::as_name) {
            Some(b"Image") => {
                if dict.get(b"SMask").is_some()
                    || number(doc, value.key(b"SMaskInData")).is_some_and(|v| v != 0.0)
                {
                    return true;
                }
            }
            Some(b"Form") => {
                if value
                    .key(b"Group")
                    .and_then(|g| deref(doc, g))
                    .is_some_and(|g| g.dict().is_some())
                {
                    return true;
                }
                nested.push(value);
            }
            _ => {}
        }
    }
    for (_, value) in entries(Category::Pattern) {
        if value.id().is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        if let Some(g) = value.key(b"ExtGState").and_then(|g| deref(doc, g))
            && gstate(doc, &g)
        {
            return true;
        }
        nested.push(value);
    }
    for (_, value) in entries(Category::Font) {
        if value.id().is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        if value
            .dict()
            .and_then(|d| d.get(b"Subtype"))
            .and_then(Object::as_name)
            == Some(&b"Type3"[..])
        {
            nested.push(value);
        }
    }
    nested.iter().any(|holder| {
        matches!(Resources::of(doc, holder), Ok(Read { value: Some(inner), .. })
            if resources(doc, &inner, seen))
    })
}
