//! Корпус S1-72 П2 (бриф, «Корпус»): `annotation_colors` `false` и `true` при трёх моделях.
//!
//! `cargo run --release -p ifpdf-transform --example annot_colors -- <список>` — список строк
//! `метка\tпуть`; строка на файл в stdout. Прогон с таймаутом, параллельно и с продолжением
//! (готовые метки журнала пропускаются; журнал вне git — путь аргументом) —
//! `docs/tasks/S1-52/method/s152_census_run.py` с этим бинарником.
//!
//! План — как стенд П1 (`transform_stand`): P — встроенный CMYK, `sGrey-v4.icc`, `sRGB.icc`;
//! `sources` — `sGrey-v4`, `sRGB`, встроенный CMYK; `output_intent: Some(Keep)`,
//! `blend: Some(Keep)`, `image_encode: Some(Flate)`. Каждый `run` — на свежем документе.
//!
//! Столбцы: метка, затем по модели `модель|итог false|итог true|числа false|числа true|
//! расхождения`:
//! - итог — `ok`, код отказа (`transform.not_ready[p4]` — среди видов отказа есть п. 4:
//!   `/DA`, `/Default*` из `/DR`) или `panic`; ошибка открытия — столбец `open=<код>`;
//! - числа — `AnnotationEntries` через запятую: `da,mk,c,ic,written_da,written_mk,
//!   written_c,written_ic,redact_ic,rich,malformed`;
//! - расхождения — объекты, чьи значения различны между `false` и `true` (оба `ok`), по
//!   виду `вид:N` через запятую: `annot` (словарь с `/Subtype`), `field` (`/FT`, `/Kids`
//!   или `/Parent`), `mk` (словарь с `/BC`, `/BG`, `/CA`), `catalog`, `acroform`
//!   (`/Fields`), `page`, `array` (массив, `/Annots`), иначе `other` — нарушение ворот.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_model::{Body, Bytes, Document, Limits, ObjId, Object};
use ifpdf_transform::{
    Blend, ColorTarget, Error, ImageEncode, Limits as RunLimits, Model, OutputIntentRule, Plan,
    Report, Sources, run,
};

const MODELS: [(Model, &str); 3] = [
    (Model::Cmyk, "cmyk"),
    (Model::Gray, "gray"),
    (Model::Rgb, "rgb"),
];

fn plan(model: Model, annotation_colors: bool) -> Plan {
    let gray: Arc<[u8]> = Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]);
    let rgb: Arc<[u8]> = Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]);
    let cmyk: Arc<[u8]> = Arc::from(ifpdf_color::builtin_cmyk_profile());
    let p = match model {
        Model::Cmyk => cmyk.clone(),
        Model::Gray => gray.clone(),
        Model::Rgb => rgb.clone(),
    };
    let mut target = ColorTarget::new(p, Sources::new(gray, rgb, cmyk));
    target.model = model;
    target.output_intent = Some(OutputIntentRule::Keep);
    target.blend = Some(Blend::Keep);
    target.image_encode = Some(ImageEncode::Flate);
    target.annotation_colors = annotation_colors;
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

/// Виды отказа п. 4 (текст отказа `transform.not_ready`).
const P4: [&str; 3] = ["/DA broken token", "/DA operator", "under /Default* of /DR"];

fn outcome(result: &std::thread::Result<Result<Report, Error>>) -> String {
    match result {
        Err(_) => "panic".to_string(),
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(e)) if P4.iter().any(|k| e.message.contains(k)) => format!("{}[p4]", e.code),
        Ok(Err(e)) => e.code.clone(),
    }
}

fn numbers(result: &std::thread::Result<Result<Report, Error>>) -> String {
    let Ok(Ok(report)) = result else {
        return "-".to_string();
    };
    let a = report.annotation_entries;
    [
        a.da,
        a.mk,
        a.c,
        a.ic,
        a.written_da,
        a.written_mk,
        a.written_c,
        a.written_ic,
        a.redact_ic,
        a.rich,
        a.malformed,
    ]
    .iter()
    .map(usize::to_string)
    .collect::<Vec<_>>()
    .join(",")
}

fn body(doc: &Document, id: ObjId) -> Option<Body> {
    doc.get(id).ok().flatten().map(|parsed| parsed.body.clone())
}

/// Вид объекта, чьи значения различны (ворота: только держатели).
fn kind(body: &Option<Body>) -> &'static str {
    match body {
        Some(Body::Object(Object::Array(_))) => "array",
        Some(Body::Object(Object::Dict(d))) => {
            let ty = d.get(b"Type").and_then(Object::as_name);
            if ty == Some(&b"Catalog"[..]) {
                "catalog"
            } else if ty == Some(&b"Page"[..]) {
                "page"
            } else if d.contains_key(b"Subtype") {
                "annot"
            } else if d.contains_key(b"FT") || d.contains_key(b"Kids") || d.contains_key(b"Parent")
            {
                "field"
            } else if d.contains_key(b"Fields") {
                "acroform"
            } else if d.contains_key(b"BC") || d.contains_key(b"BG") || d.contains_key(b"CA") {
                "mk"
            } else {
                "other"
            }
        }
        _ => "other",
    }
}

fn file(label: &str, path: &str) -> String {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => Bytes::from(bytes),
        Err(_) => return format!("{label}\topen=io"),
    };
    if let Err(e) = Document::open(bytes.clone(), &Limits::default()) {
        return format!("{label}\topen={}", e.kind.code());
    }
    let mut columns = vec![label.to_string()];
    for (model, name) in MODELS {
        let mut docs: Vec<Option<Document>> = Vec::new();
        let mut results = Vec::new();
        for flag in [false, true] {
            let plan = plan(model, flag);
            let mut doc = match Document::open(bytes.clone(), &Limits::default()) {
                Ok(doc) => doc,
                Err(e) => return format!("{label}\topen={}", e.kind.code()),
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(&mut doc, &plan, &RunLimits::default())
            }));
            docs.push(matches!(result, Ok(Ok(_))).then_some(doc));
            results.push(result);
        }
        let diff = match (&docs[0], &docs[1]) {
            (Some(off), Some(on)) => {
                let ids: BTreeSet<ObjId> =
                    off.store().changed().chain(on.store().changed()).collect();
                let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
                for id in ids {
                    let a = body(off, id);
                    let b = body(on, id);
                    if a != b {
                        *kinds.entry(kind(&b)).or_default() += 1;
                    }
                }
                kinds
                    .iter()
                    .map(|(k, n)| format!("{k}:{n}"))
                    .collect::<Vec<_>>()
                    .join(",")
            }
            _ => "-".to_string(),
        };
        columns.push(format!(
            "{name}|{}|{}|{}|{}|{}",
            outcome(&results[0]),
            outcome(&results[1]),
            numbers(&results[0]),
            numbers(&results[1]),
            if diff.is_empty() { "=" } else { &diff }
        ));
    }
    columns.join("\t")
}

fn main() -> ExitCode {
    let Some(list) = std::env::args().nth(1) else {
        eprintln!("annot_colors <список метка\\tпуть>");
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
        let Some((label, rest)) = line.split_once('\t') else {
            continue;
        };
        let path = rest.split('\t').next().unwrap_or(rest);
        if writeln!(out, "{}", file(label, path)).is_err() {
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}
