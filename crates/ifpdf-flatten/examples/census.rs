//! Перепись корпуса S1-59, шаг 0 посадки 1а (бриф, «П1а», шаг 0): строка на страницу.
//!
//! `cargo run -p ifpdf-flatten --example census -- <список>` — список строк `метка\tпуть`
//! (списки переписи S1-49, `corpus-private/s149/{pub,web,prod}.tsv`); прогон по корпусу с
//! таймаутом и параллельно — `docs/tasks/S1-59/method/s159_census_run.py`, сводка —
//! `s159_census_agg.py`.
//!
//! Столбцы TSV: метка, страница (с 1), затем `ключ=значение` через табуляцию:
//! - `gs` — компоновщик gs включён (`ifpdf_render::compositor_enabled`, `research/27` §1):
//!   признак сведения у `pdfwrite` (`measurements.md` §2);
//! - `info` — `pages[].transparency` `ifpdf-info` (признаки переписи интерпретатора);
//! - `spots` — плашек страницы (`Inks::spots`), `dropped` — выпавших сверх ёмкости;
//! - `op` — исполнен ExtGState с наложением; `crop` — CropBox ≠ MediaBox; `rotate`;
//!   `uu` — `/UserUnit`;
//! - `annots` — аннотаций в `/Annots`, `widgets` — виджетов, `akeys` — аннотаций с `/CA`,
//!   `/ca` ≠ 1 или `/BM` не Normal и не Compatible в словаре, `highlight` — `/Highlight`;
//! - `layers` — на странице исполнялось содержимое слоёв (признаки `optional_content`,
//!   `xobject_oc`); `struct` — у страницы `/StructParents`; `group` — у страницы
//!   `/Group /S /Transparency`;
//! - `missing` — неготовое рендера до прохода (`ifpdf_render::missing` с признаком
//!   компоновщика), метки через `;`, `-` — готово;
//! - `q` — страница прозрачна по приложению Q ISO 32000-2 (`ifpdf_flatten::detect`: содержимое
//!   или нарисованная аннотация), `qkinds` — виды причин через запятую (`Reason::kind`,
//!   `annotation` — нарисованная аннотация), `adrawn` — аннотаций с прозрачным нарисованным
//!   видом, `aother` — с прочими потоками вида, прозрачными по наличию ключей; `qerror` —
//!   отказ обнаружения (код);
//! - `cause` — у страницы с признаком gs без признака Q — первая подходящая причина
//!   расхождения: `hidden` (прозрачность только в скрытом слое), `idle` (`gs` без
//!   рисования), `akeys` (`/CA`, `/ca`, `/BM` или `/Highlight` аннотации), `group` (группа
//!   страницы), `unused` (прочее — неиспользуемый ресурс); иначе `-`;
//! - `ifeat` — признаки прозрачности `ifpdf-info` страницы (имена признаков переписи с
//!   `group`, `mask`, `alpha`, `blend`, `opacity`) через `;`, `-` — нет;
//! - `error` — отказ открытия или прогона страницы (код).
use std::collections::BTreeSet;
use std::io::Write;
use std::process::ExitCode;

use ifpdf_content::{Feature, Interpreter, NoSink, Options};
use ifpdf_model::{Bytes, Document, Limits, Object, Page};

fn main() -> ExitCode {
    let Some(list) = std::env::args().nth(1) else {
        eprintln!("census <список метка\\tпуть>");
        return ExitCode::from(2);
    };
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

/// Строки страниц одного файла.
fn file(label: &str, path: &str) -> Vec<String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return vec![format!("{label}\t0\terror=io")],
    };
    let doc = match Document::open(Bytes::from(bytes), &Limits::default()) {
        Ok(doc) => doc,
        Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
    };
    let interpreter = match Interpreter::new(&doc, Options::default()) {
        Ok(read) => read.value,
        Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
    };
    let info = ifpdf_info::info(&doc, &ifpdf_info::Limits::default()).ok();
    let mut rows = Vec::new();
    for number in 1..=doc.page_count() {
        let mut fields = vec![label.to_string(), number.to_string()];
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            Some(Err(e)) => {
                fields.push(format!("error={}", e.kind.code()));
                rows.push(fields.join("\t"));
                continue;
            }
            None => continue,
        };
        let transparency = info
            .as_ref()
            .and_then(|report| report.data.pages.get(number - 1))
            .and_then(|data| data.transparency);
        // Признаки прозрачности `ifpdf-info` страницы — для разбора расхождений с Q.
        let ifeat = info
            .as_ref()
            .and_then(|report| report.data.pages.get(number - 1))
            .and_then(|data| data.features.as_ref())
            .map(|names| {
                names
                    .iter()
                    .filter(|name| {
                        let name = name.to_ascii_lowercase();
                        ["group", "mask", "alpha", "blend", "opacity"]
                            .iter()
                            .any(|part| name.contains(part))
                    })
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(";")
            })
            .filter(|names| !names.is_empty())
            .unwrap_or_else(|| "-".to_string());
        match columns(&doc, &interpreter, &page, number, transparency) {
            Ok(more) => {
                fields.extend(more);
                fields.push(format!("ifeat={ifeat}"));
            }
            Err(code) => fields.push(format!("error={code}")),
        }
        rows.push(fields.join("\t"));
    }
    rows
}

/// Столбцы страницы; `Err` — код отказа.
fn columns(
    doc: &Document,
    interpreter: &Interpreter<'_>,
    page: &Page<'_>,
    number: usize,
    transparency: Option<bool>,
) -> Result<Vec<String>, String> {
    let mut sink = NoSink;
    let outcome = interpreter
        .census(page, &mut sink)
        .map_err(|e| e.kind.code().to_string())?;
    let mut features: BTreeSet<Feature> = outcome.features.clone();
    let gs = ifpdf_render::compositor_enabled(doc, page, true, &features)
        .map_err(|e| e.code().to_string())?;
    if gs {
        features.insert(Feature::GsCompositor);
    }
    let missing = ifpdf_render::missing(&features);
    let missing = if missing.is_empty() {
        "-".to_string()
    } else {
        missing.iter().map(|m| m.task).collect::<Vec<_>>().join(";")
    };
    let dict = page.dict();
    let media = page.media_box();
    let crop = page.crop_box();
    let (annots, widgets, akeys, highlight) = annotations(page);
    let group = dict
        .get(b"Group")
        .and_then(|group| resolve(doc, group))
        .and_then(|group| group.as_dict().cloned())
        .and_then(|group| {
            group
                .get(b"S")
                .and_then(Object::as_name)
                .map(<[u8]>::to_vec)
        })
        .is_some_and(|s| s == b"Transparency");
    let layers =
        features.contains(&Feature::OptionalContent) || features.contains(&Feature::XObjectOc);
    let q = q_columns(doc, number, gs, group, akeys + highlight > 0);
    Ok(vec![
        format!("gs={}", u8::from(gs)),
        format!(
            "info={}",
            transparency.map_or("-".to_string(), |t| u8::from(t).to_string())
        ),
        format!("spots={}", outcome.inks.spots.len()),
        format!("dropped={}", outcome.inks.dropped.len()),
        format!("op={}", u8::from(features.contains(&Feature::Overprint))),
        format!("crop={}", u8::from(media != crop)),
        format!("rotate={}", page.rotate()),
        format!("uu={}", page.user_unit()),
        format!("annots={annots}"),
        format!("widgets={widgets}"),
        format!("akeys={akeys}"),
        format!("highlight={highlight}"),
        format!("layers={}", u8::from(layers)),
        format!("struct={}", u8::from(dict.contains_key(b"StructParents"))),
        format!("group={}", u8::from(group)),
        format!("missing={missing}"),
        // П2, Р4: неготовое рендера в аннотациях — признаки переписи с печатными аннотациями.
        format!(
            "ar11={}",
            [
                Feature::AnnotationSynth,
                Feature::AnnotationFixedPrint,
                Feature::AnnotationOpacity,
                Feature::AnnotationNoRotate,
                Feature::GsRepair,
            ]
            .iter()
            .filter(|feature| features.contains(feature))
            .map(|feature| feature.name())
            .collect::<Vec<_>>()
            .join(",")
        ),
    ]
    .into_iter()
    .chain(q)
    .collect())
}

/// Столбцы приложения Q: `q`, `qkinds`, `adrawn`, `aother`, `cause` (или `qerror`).
fn q_columns(doc: &Document, number: usize, gs: bool, group: bool, akeys: bool) -> Vec<String> {
    let limits = ifpdf_flatten::Limits {
        content: ifpdf_content::Limits::default(),
        walk: 1 << 24,
        bytes: u64::MAX,
        pixels: u64::MAX,
    };
    let page = u32::try_from(number.saturating_sub(1)).unwrap_or(u32::MAX);
    let detection = match ifpdf_flatten::detect(doc, page, &limits) {
        Ok(detection) => detection,
        Err(e) => return vec!["q=-".to_string(), format!("qerror={}", e.code)],
    };
    let q = detection.transparent();
    let mut kinds: BTreeSet<&str> = detection
        .content
        .iter()
        .map(ifpdf_flatten::Reason::kind)
        .collect();
    for annotation in detection.annotations.iter().filter(|a| a.drawn_transparent) {
        kinds.insert("annotation");
        if let Some(reason) = &annotation.reason {
            kinds.insert(reason.kind());
        }
    }
    let adrawn = detection
        .annotations
        .iter()
        .filter(|a| a.drawn_transparent)
        .count();
    let aother = detection
        .annotations
        .iter()
        .filter(|a| !a.other_transparent.is_empty())
        .count();
    let cause = if !gs || q {
        "-"
    } else if !detection.hidden.is_empty() {
        "hidden"
    } else if detection.idle {
        "idle"
    } else if akeys {
        "akeys"
    } else if group {
        "group"
    } else {
        "unused"
    };
    let kinds = if kinds.is_empty() {
        "-".to_string()
    } else {
        kinds.into_iter().collect::<Vec<_>>().join(",")
    };
    // П2, шаг 0: нарисованные виджеты; нарисованные всплывающие, на которые ссылается
    // `/Popup` ненарисованной аннотации; слои и структура исполненного (Р6, Р7: `c` —
    // содержимое, `a` — виды аннотаций).
    let annots = doc
        .page(number)
        .and_then(Result::ok)
        .and_then(|page| page.annotations().ok())
        .map(|read| read.value)
        .unwrap_or_default();
    let wdrawn = detection
        .annotations
        .iter()
        .filter(|a| a.drawn && a.subtype.as_bytes() == b"Widget")
        .count();
    let pdrawn = detection
        .annotations
        .iter()
        .filter(|a| a.drawn && a.subtype.as_bytes() == b"Popup")
        .filter(|a| {
            a.at.id.is_some_and(|id| {
                annots.iter().enumerate().any(|(k, other)| {
                    !detection.annotations.get(k).is_some_and(|d| d.drawn)
                        && other.dict().get(b"Popup").and_then(Object::as_ref_id) == Some(id)
                })
            })
        })
        .count();
    let touched = |t: ifpdf_flatten::Touched| match (t.content, t.annotations) {
        (false, false) => "-",
        (true, false) => "c",
        (false, true) => "a",
        (true, true) => "ca",
    };
    vec![
        format!("q={}", u8::from(q)),
        format!("qkinds={kinds}"),
        format!("adrawn={adrawn}"),
        format!("aother={aother}"),
        format!("cause={cause}"),
        format!(
            "rdrawn={}",
            detection.annotations.iter().filter(|a| a.drawn).count()
        ),
        format!("wdrawn={wdrawn}"),
        format!("pdrawn={pdrawn}"),
        format!("olayers={}", touched(detection.layers)),
        format!("ostruct={}", touched(detection.structure)),
    ]
}

/// Аннотации: всего, виджетов, с ключами прозрачности словаря, `/Highlight`.
fn annotations(page: &Page<'_>) -> (usize, usize, usize, usize) {
    let Ok(read) = page.annotations() else {
        return (0, 0, 0, 0);
    };
    let list = read.value;
    let widgets = list
        .iter()
        .filter(|a| a.subtype.as_bytes() == b"Widget")
        .count();
    let highlight = list
        .iter()
        .filter(|a| a.subtype.as_bytes() == b"Highlight")
        .count();
    let akeys = list
        .iter()
        .filter(|a| {
            let dict = a.dict();
            let alpha = [&b"CA"[..], b"ca"].iter().any(|key| {
                dict.get(key)
                    .and_then(number)
                    .is_some_and(|value| value != 1.0)
            });
            let blend = dict
                .get(b"BM")
                .is_some_and(|bm| !matches!(bm.as_name(), Some(b"Normal" | b"Compatible")));
            alpha || blend
        })
        .count();
    (list.len(), widgets, akeys, highlight)
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Значение по ссылке (без цепочек ссылок).
fn resolve(doc: &Document, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match doc.get(*id).ok()??.body.clone() {
            ifpdf_model::Body::Object(object) => Some(object),
            ifpdf_model::Body::Stream(stream) => Some(Object::Dict(stream.dict)),
        },
        other => Some(other.clone()),
    }
}
