//! S1-52 P1a stand (brief, item 12; `design.md` T13): a line per page.
//!
//! `cargo run --release -p ifpdf-transform --example transform_stand -- <list>` — a list of lines
//! `label\tpath[\tfrom-to]` (as for `transform_census`; `from-to` — the pages of a part of the
//! file); a run with a timeout and in parallel — `docs/tasks/S1-52/method/s152_census_run.py` with
//! this binary, the summary with the gates — `s152_stand_agg.py`.
//!
//! A page is a separate document: the other pages are removed by `Document::remove_pages`, `run`
//! with a `Plan` — `ColorTarget::new(P, built-in)`, `output_intent: Some(Keep)`, `blend:
//! Some(Keep)`, `image_encode: Some(Flate)`; written with `strip_unreachable`, the output opened
//! anew. The source and the output are rendered at 8 bits, `DPI`, the profiles `sources` and P
//! ('Principle' (a): DeviceCMYK on P without a link).
//!
//! TSV columns: label, page (from 1), `class=`:
//! - `match` — the plates matched (±1 at 8 bits); `diff` — they did not: `max=` (the greatest
//!   difference), `n=` (samples with a difference > 1), `plane=` (the first such plate); for both —
//!   `left=` (not in CMYK on the output: the output census, columns `rgb`, `icc1`, `icc3`, `icc4`,
//!   `iccp`, `lab`, `cal` — paintings outside masks, without `d1` and `PaintType 2`; `unprgb`,
//!   `downrgb`, `rollrgb`, `asrgb`, `unusedrgb` — streams without calls with a convertible colour
//!   of the P1a kinds);
//! - `refused` — `run` refused: `code=`, `kind=` (the refusal text);
//! - `error` — an open, render or write refusal: `error=` (the code; render — `source.render.…`
//!   of the source, `output.render.…` of the output).
//!
//! Model (S1-72 P1, brief item 12): `transform_stand [--model cmyk|gray|rgb] [--p <profile>]
//! <list>` — the keys and P as for `transform_census`; `cmyk` by default, the former stand. For
//! `gray` and `rgb`: a `Plan` with the model and P (`sGrey-v4.icc`, `sRGB.icc`), `sources.cmyk` is
//! the built-in CMYK; to the page before rendering and `run`, in memory, are added the target's `/S
//! /Transparency /CS` group (a `/Group` without `/CS` — `/CS` is appended; with `/CS` ≠ the target
//! — a P1a refusal) and an unused form with a `/Group` in its resources (otherwise the render does
//! not apply the page group: S1-72 `measurements.md`, step 4). The render of both sides is
//! `Profiles` item 6: the model's slot is P, the output's is O (`sources.cmyk` with a zero byte at
//! the end), the plates of O are compared at 8 bits. `left=` — 'remained not <model>' (the output
//! census of the same model, `design.md` (v)); an edit error — `error=group.…`.
//!
//! Groups (S1-52 P1v, brief 'Steps', 3): `--blend keep|replace|keep-content` — `Plan::blend`
//! (`keep` by default). Columns after `left=` for the pages where `run` passed: `kept=`,
//! `replaced=`, `kc=`, `kcp=`, `grpopm=`, `grpdev=` (`Report::groups`), `dn=` (wrappers and edited
//! DeviceN settings); `grpleft=` — groups outside masks on the output with a space not DeviceCMYK
//! by name (the output census, `grp.*` without `dcmyk`, `dcmykd`; GWG R0030), `gwg=` — the output's
//! mask groups against GWG 2015 §4.25 (`grpmaskgwg`). For `kept` or `replaced` > 0: `gbox=` — boxes
//! of paintings in effective groups not DeviceCMYK by name (a page — at any `/I`, a form — with `/I
//! true`, outside masks), `gde=` — the composite file for `method/s152_de.py` (as `de=`, suffix
//! `g`): the 'ΔE' class of the group at `Keep` (T13), ΔE into the report at `Replace`.
//!
//! Spot colourants (S1-52 P1g, brief 'Steps', 3): `--inks <patterns>` — `Plan::inks` (`all` —
//! `["*"]`, as for census 2a). A page with the colourants of the census (`unavailable` of P1b) is
//! compared with the composite of the source (colourants without plates of their own), the column
//! `inks=` — `Report::inks`: definitions, stream edits, images, shadings, warnings. `bytes=` —
//! FNV-1a 64 of the write (the 'with and without `inks`' cross-check on pages without spot
//! colourants). Gate D3 (brief item 6): for `kept` > 0 `gobox=` — boxes of paintings of groups with
//! no `ca`/`CA` < 1, `/BM` ≠ Normal and soft mask on the painting or on the groups above it
//! (`Paint` and the caller's state at the `Do` of a form with a group), `gode=` — their composite
//! (suffix `o`); the judgement is `method/s152_d3_p1g.py`. Analysis of a 'divergence' with `inks`:
//! `S152_INKS_REF=1` — the column `s143=` — the output plates against the plates of the same page
//! after one S1-43 (`ifpdf_inks::plan_with` and `apply_untouched` with the same `Convert`, written
//! and opened anew): `match` (±1), `diff:<the greatest difference>:<samples > 1>` or an error code.
//!
//! Shadings (S1-52 P3): at `Report::shadings` > 0, `sbox=` — boxes of shading paints outside masks
//! (`sh` over its clip, a type 2 pattern paint over its own box), `sde=` — their composite file for
//! `method/s152_de.py` (suffix `s`): the 'ΔE' class of T13 on the shading field. Images with
//! `/Interpolate true` outside masks join these boxes (coordinator ruling 2026-12-06, question 1),
//! `ibox=` — their count. `ileft=` (after `gwg=`) — images and shadings of the output census still
//! in a translatable space (`image`, `shading`).
//!
//! Keep black (brief S1-54 Ch3a, step 7): `PDFE_STAND_KEEP_BLACK=<field>:<mode>` — the key of
//! `render_stand`, one of `cmyk:Pure`, `cmyk:KOnly`, `cmyk:LcmsKOnly`, `cmyk:LcmsKPlane`,
//! `gray:Pure`, `gray:KOnly`, `rgb:Pure`; without the key — `KeepBlack::OFF`. The value goes to
//! `ColorTarget::keep_black` and to stderr; the source is rendered in the mode, the output at `OFF`
//! (method (a): `render(transform(doc, X), OFF)` against `render(doc, X)`). `gray:KOnly` is refused
//! by `run` (part Ch3b): every page is `class=refused`.
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_content::edit::resolve_dict;
use ifpdf_model::{Bytes, Dict, Document, Limits, Name, Object, Put, SaveOptions, StreamData};
use ifpdf_transform::{
    Blend, ColorTarget, ImageEncode, KeepBlack, KeepCmyk, KeepGray, KeepRgb, Limits as RunLimits,
    Model, OutputIntentRule, Plan, Sources, run,
};

#[path = "transform_census.rs"]
#[allow(dead_code)]
mod census;

/// The stand resolution: the synthetic file of P1a (`tests/vector.rs`,
/// `plates_equal_after_conversion`) is rendered at it; its narrowest object — a 2 pt stroke — gives
/// 2 samples (`measurements.md`, 'Part P1a', the stand).
const DPI: u32 = 72;

/// Output census columns — the convertible spaces of P1a as the main space: paintings of the
/// printing content and streams without calls (`review-Ch2.md`, decision 4 of the diff review); P1b
/// kinds with an unconverted base or alternate (DeviceCMYK gives the census no kind), `/Process`
/// not DeviceCMYK and not P, `/Colorants` entries with a convertible alternate (diff review of P1b,
/// rd8).
const LEFT: [&str; 21] = [
    "rgb",
    "cmyk",
    "calcmyk",
    "icc1",
    "icc3",
    "icc4",
    "iccp",
    "lab",
    "cal",
    "unprgb",
    "downrgb",
    "rollrgb",
    "asrgb",
    "unusedrgb",
    "indexed",
    "patbase",
    "sep",
    "devn",
    "nchan",
    "procbad",
    "colorants",
];

fn main() -> ExitCode {
    let (model, p, list) = match census::args() {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!(
                "transform_stand [--model cmyk|gray|rgb] [--p <profile>] <list label\\tpath>: {e}"
            );
            return ExitCode::from(2);
        }
    };
    let blend = match blend_arg() {
        Ok(blend) => blend,
        Err(e) => {
            eprintln!("transform_stand --blend keep|replace|keep-content: {e}");
            return ExitCode::from(2);
        }
    };
    census::set_target(model, p.clone());
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("{list}: {e}");
            return ExitCode::from(2);
        }
    };
    // S1-54 Ch2, step 0: a census of objects of the `BlackPaint` class (the `black` module below).
    if std::env::var("PDFE_STAND_BLACK").as_deref() == Ok("census") {
        return black::census(&text);
    }
    // S1-54 Ch2, step 4: a `BlackPaint` run (the `black_run` module below).
    if std::env::var("PDFE_STAND_BLACK").as_deref() == Ok("run") {
        return black_run::stand(&text);
    }
    if std::env::var("PDFE_STAND_BLACK").as_deref() == Ok("compare") {
        return black_run::compare(&text);
    }
    let keep_black = match keep_black_arg() {
        Ok(keep_black) => keep_black,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "transform_stand: keep black (PDFE_STAND_KEEP_BLACK) — {}",
        KEEP_BLACK_MODES
            .iter()
            .find(|(_, mode)| *mode == keep_black)
            .map_or("off", |(name, _)| name)
    );
    let mut plan = plan(model, p, blend);
    if let Some(target) = &mut plan.colors {
        target.keep_black = keep_black;
    }
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in text.lines() {
        let Some((label, rest)) = line.split_once('\t') else {
            continue;
        };
        // The third column `from-to` (pages from 1, inclusive) is a part of a large file.
        let (path, range) = match rest.split_once('\t') {
            Some((path, range)) => (path, range.split_once('-')),
            None => (rest, None),
        };
        let range = range.and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
        for row in file(&plan, label, path, range) {
            let _ = writeln!(out, "{row}");
        }
    }
    ExitCode::SUCCESS
}

/// Modes of `PDFE_STAND_KEEP_BLACK` (brief S1-54 Ch3a, step 7): the values of `render_stand`.
const KEEP_BLACK_MODES: [(&str, KeepBlack); 7] = [
    ("cmyk:Pure", keep_cmyk(KeepCmyk::Pure)),
    ("cmyk:KOnly", keep_cmyk(KeepCmyk::KOnly)),
    ("cmyk:LcmsKOnly", keep_cmyk(KeepCmyk::LcmsKOnly)),
    ("cmyk:LcmsKPlane", keep_cmyk(KeepCmyk::LcmsKPlane)),
    (
        "gray:Pure",
        KeepBlack {
            gray: KeepGray::Pure,
            ..KeepBlack::OFF
        },
    ),
    (
        "gray:KOnly",
        KeepBlack {
            gray: KeepGray::KOnly,
            ..KeepBlack::OFF
        },
    ),
    (
        "rgb:Pure",
        KeepBlack {
            rgb: KeepRgb::Pure,
            ..KeepBlack::OFF
        },
    ),
];

const fn keep_cmyk(cmyk: KeepCmyk) -> KeepBlack {
    KeepBlack {
        cmyk,
        ..KeepBlack::OFF
    }
}

/// `PDFE_STAND_KEEP_BLACK`: no key — `KeepBlack::OFF`; an unknown value — an error.
fn keep_black_arg() -> Result<KeepBlack, String> {
    match std::env::var("PDFE_STAND_KEEP_BLACK") {
        Err(std::env::VarError::NotPresent) => Ok(KeepBlack::OFF),
        Err(std::env::VarError::NotUnicode(_)) => Err("PDFE_STAND_KEEP_BLACK: not UTF-8".into()),
        Ok(value) => KEEP_BLACK_MODES
            .iter()
            .find(|(name, _)| *name == value)
            .map(|(_, keep)| *keep)
            .ok_or_else(|| {
                format!(
                    "PDFE_STAND_KEEP_BLACK: \"{value}\" — expected one of: {}",
                    KEEP_BLACK_MODES.map(|(name, _)| name).join(", ")
                )
            }),
    }
}

/// `--blend` (P1v): `keep` (default), `replace`, `keep-content`.
fn blend_arg() -> Result<Blend, String> {
    let mut args = std::env::args().skip(1);
    let mut blend = Blend::Keep;
    while let Some(arg) = args.next() {
        if arg == "--blend" {
            let value = args.next().unwrap_or_default();
            blend = match value.as_str() {
                "keep" => Blend::Keep,
                "replace" => Blend::Replace,
                "keep-content" => Blend::KeepContent,
                _ => return Err(value),
            };
        }
    }
    Ok(blend)
}

fn plan(model: census::Model, p: Option<Vec<u8>>, blend: Blend) -> Plan {
    let p: Arc<[u8]> = p.map_or_else(|| Arc::from(model.default_p()), Arc::from);
    let sources = Sources::new(
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
        Arc::from(ifpdf_color::builtin_cmyk_profile()),
    );
    let mut target = ColorTarget::new(p, sources);
    target.model = match model {
        census::Model::Cmyk => Model::Cmyk,
        census::Model::Gray => Model::Gray,
        census::Model::Rgb => Model::Rgb,
    };
    target.output_intent = Some(OutputIntentRule::Keep);
    target.blend = Some(blend);
    target.image_encode = Some(ImageEncode::Flate);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    // P1g: `--inks <patterns>` of the census (`census::args`).
    plan.inks = census::inks().map(|patterns| ifpdf_inks::Convert {
        inks: patterns.to_vec(),
        ..Default::default()
    });
    plan
}

fn file(plan: &Plan, label: &str, path: &str, range: Option<(usize, usize)>) -> Vec<String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => Bytes::from(bytes),
        Err(_) => return vec![format!("{label}\t0\tclass=error\terror=io")],
    };
    let count = match Document::open(bytes.clone(), &Limits::default()) {
        Ok(doc) => doc.page_count(),
        Err(e) => return vec![format!("{label}\t0\tclass=error\terror={}", e.kind.code())],
    };
    let (from, to) = range.unwrap_or((1, count));
    (from.max(1)..=to.min(count))
        .map(|number| {
            let fields = page(plan, label, &bytes, count, number)
                .unwrap_or_else(|code| vec!["class=error".to_string(), format!("error={code}")]);
            format!("{label}\t{number}\t{}", fields.join("\t"))
        })
        .collect()
}

/// The class of the page `number` from `count`; `Err` — the code of an open, render or write
/// refusal.
fn page(
    plan: &Plan,
    label: &str,
    bytes: &Bytes,
    count: usize,
    number: usize,
) -> Result<Vec<String>, String> {
    let code = |e: ifpdf_model::Error| e.kind.code().to_string();
    let mut doc = Document::open(bytes.clone(), &Limits::default()).map_err(code)?;
    let others: Vec<usize> = (1..=count).filter(|n| *n != number).collect();
    doc.remove_pages(&others).map_err(code)?;
    // Landing 2, step 6: the page document is written without the objects of the removed
    // pages and reopened, so `run` (and the inks step, which plans over every object of the
    // document) sees the page's own objects only. The default since the coordinator ruling
    // of 2026-12-06; `S152_STRIP=0` keeps the removed pages' objects (the earlier runs).
    if std::env::var_os("S152_STRIP").is_none_or(|v| v != "0") {
        let stripped = doc
            .save(&SaveOptions {
                strip_unreachable: true,
                ..SaveOptions::default()
            })
            .map_err(code)?;
        doc = Document::open(
            ifpdf_model::Bytes::from(stripped.bytes.to_vec()),
            &Limits::default(),
        )
        .map_err(code)?;
    }
    with_group(&mut doc, plan)?;
    let source_full = source_plates(&doc, plan, &[]).map_err(|e| format!("source.{e}"))?;
    let source = &source_full.planes;
    // P1b (brief, item 10 (b)): spot colourants and boxes — by the source, before `run`; P1v — and
    // the group boxes.
    let tints = tints(&doc);
    // P1g: with `inks` the census colourants are converted — the composite of the source also for
    // pages without alternates' boxes (images, shadings in Separation).
    let inks = plan.inks.is_some() && tints.as_ref().is_ok_and(|t| !t.unavailable.is_empty());
    let composite_source = match &tints {
        Ok(t) if inks || !t.boxes.is_empty() || !t.groups.is_empty() => {
            Some(source_plates(&doc, plan, &t.unavailable))
        }
        _ => None,
    };
    let s143 = match (&plan.inks, std::env::var_os("S152_INKS_REF")) {
        (Some(convert), Some(_)) => Some(s143(bytes, &others, convert, plan)),
        _ => None,
    };
    let started = std::time::Instant::now();
    let report = match run(&mut doc, plan, &RunLimits::default()) {
        Ok(report) => report,
        Err(e) => {
            return Ok(vec![
                "class=refused".to_string(),
                format!("code={}", e.code),
                format!("kind={}", clean(&e.message)),
                // The first places of the refusal (landing 2, step 6: causes by place).
                format!(
                    "places={}",
                    clean(
                        &e.places
                            .iter()
                            .take(3)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("; ")
                    )
                ),
            ]);
        }
    };
    let options = SaveOptions {
        strip_unreachable: true,
        ..SaveOptions::default()
    };
    let run_ms = started.elapsed().as_millis();
    let started = std::time::Instant::now();
    let saved = doc.save(&options).map_err(code)?;
    let save_ms = started.elapsed().as_millis();
    let after_len = saved.bytes.len();
    let hash = saved.bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    // Debugging: `S152_DUMP=<file>` — write the output (of the last page of the list).
    if let Some(dump) = std::env::var_os("S152_DUMP") {
        let _ = std::fs::write(dump, &saved.bytes[..]);
    }
    let out = Document::open(saved.bytes, &Limits::default()).map_err(code)?;
    let out_full = plates(&out, plan, &[]).map_err(|e| format!("output.{e}"))?;
    let converted = &out_full.planes;
    let mut left = left(&out);
    // P1v: the numbers of groups and DeviceN from `Report`; the composite of groups at `Keep`.
    let g = &report.groups;
    left = format!(
        "{left}\tkept={}\treplaced={}\tkc={}\tkcp={}\tgrpopm={}\tgrpdev={}\tdn={}",
        g.kept,
        g.replaced,
        g.keep_content,
        g.keep_content_paints,
        g.opm_places.len(),
        g.dev_places.len(),
        report.devicen + report.devicen_settings,
    );
    if let Some(i) = &report.inks {
        left = format!(
            "{left}\tinks={},{},{},{},{}",
            i.definitions,
            i.streams,
            i.images,
            i.shadings,
            i.warnings.len()
        );
    }
    left = format!("{left}\tbytes={hash:016x}");
    if let Some(reference) = &s143 {
        let verdict = match reference {
            Err(e) => format!("error.{e}"),
            Ok(r) if r.planes.len() != converted.len() => "diff:count".to_string(),
            Ok(r) => {
                let (mut max, mut n) = (0u8, 0usize);
                for (a, b) in r.planes.iter().zip(converted) {
                    for (u, v) in a.iter().zip(b) {
                        let d = u.abs_diff(*v);
                        max = max.max(d);
                        n += usize::from(d > 1);
                    }
                }
                if n == 0 {
                    "match".to_string()
                } else {
                    format!("diff:{max}:{n}")
                }
            }
        };
        left = format!("{left}\ts143={verdict}");
    }
    let composite_out = match (&tints, &composite_source) {
        (Ok(t), Some(_)) => Some(plates(&out, plan, &t.unavailable)),
        _ => None,
    };
    if g.kept > 0 || g.replaced > 0 {
        let gde = match (&tints, &composite_source, &composite_out) {
            (Err(e), ..) => format!("error.census.{e}"),
            (Ok(t), _, _) if t.groups.is_empty() => "none".to_string(),
            (_, Some(Err(e)), _) => format!("error.source.{e}"),
            (_, _, Some(Err(e))) => format!("error.output.{e}"),
            (Ok(t), Some(Ok(a)), Some(Ok(b))) => dump(label, number, &t.groups, t, a, b, "g"),
            _ => "none".to_string(),
        };
        let gbox = tints.as_ref().map_or(0, |t| t.groups.len());
        left = format!("{left}\tgbox={gbox}\tgde={gde}");
        // Gate D3 (P1g, brief item 6): opaque Normal boxes without a soft mask.
        if g.kept > 0 {
            let gode = match (&tints, &composite_source, &composite_out) {
                (Ok(t), _, _) if t.opaque.is_empty() => "none".to_string(),
                (Ok(t), Some(Ok(a)), Some(Ok(b))) => dump(label, number, &t.opaque, t, a, b, "o"),
                _ => "error".to_string(),
            };
            let gobox = tints.as_ref().map_or(0, |t| t.opaque.len());
            left = format!("{left}\tgobox={gobox}\tgode={gode}");
        }
    }
    // P3 (stop.md item 2): converted shadings — `sbox=` (boxes of shading paints outside
    // masks), `sde=` (composite of both sides for `method/s152_de.py`, suffix `s`).
    let interpolated = tints.as_ref().map_or(0, |t| t.interpolated);
    if report.shadings > 0 || interpolated > 0 {
        let sde = match &tints {
            Err(e) => format!("error.census.{e}"),
            Ok(t) if t.shadings.is_empty() => "none".to_string(),
            Ok(t) => dump(label, number, &t.shadings, t, &source_full, &out_full, "s"),
        };
        let sbox = tints.as_ref().map_or(0, |t| t.shadings.len());
        left = format!("{left}\tsbox={sbox}\tsde={sde}\tibox={interpolated}");
    }
    // Converted alternates: the columns `tint=` (boxes), `nch=` (of them NChannel), `de=` (the
    // composite file for `method/s152_de.py` or a refusal code).
    if !report.functions.is_empty() || report.colorants > 0 {
        let de = match (&tints, &composite_source, &composite_out) {
            (Err(e), ..) => format!("error.census.{e}"),
            (Ok(t), _, _) if t.boxes.is_empty() => "none".to_string(),
            (_, Some(Err(e)), _) => format!("error.source.{e}"),
            (_, _, Some(Err(e))) => format!("error.output.{e}"),
            (Ok(t), Some(Ok(a)), Some(Ok(b))) => dump(label, number, &t.boxes, t, a, b, ""),
            _ => "none".to_string(),
        };
        let (boxes, nch) = tints
            .as_ref()
            .map_or((0, 0), |t| (t.boxes.len(), t.nchannel));
        // Rd4 of the diff review: the growth of the page write (the same write of the source) and
        // the time of `run` and the write — to measure the compression of the new functions.
        let before = Document::open(bytes.clone(), &Limits::default())
            .and_then(|mut d| {
                d.remove_pages(&others)?;
                d.save(&options)
            })
            .map_or(-1, |s| s.bytes.len() as i64);
        let grow = if before < 0 {
            "error".to_string()
        } else {
            (after_len as i64 - before).to_string()
        };
        let functions: usize = report.functions.values().sum();
        left = format!(
            "{left}\ttint={boxes}\tnch={nch}\tde={de}\tfunctions={functions}\tgrow={grow}\
             \trun_ms={run_ms}\tsave_ms={save_ms}"
        );
    }
    // P1g: the census colourants are converted — a comparison with the composite of the source.
    let source = match &composite_source {
        Some(Ok(c)) if inks => &c.planes,
        Some(Err(e)) if inks => return Err(format!("source.{e}")),
        _ => source,
    };
    if source.len() != converted.len() {
        return Ok(vec![
            "class=diff".to_string(),
            "plane=count".to_string(),
            format!("left={left}"),
        ]);
    }
    let mut max = 0u8;
    let mut n = 0usize;
    let mut first: Option<usize> = None;
    for (index, (a, b)) in source.iter().zip(converted).enumerate() {
        if a.len() != b.len() {
            return Ok(vec![
                "class=diff".to_string(),
                "plane=size".to_string(),
                format!("left={left}"),
            ]);
        }
        for (u, v) in a.iter().zip(b) {
            let d = u.abs_diff(*v);
            max = max.max(d);
            if d > 1 {
                n += 1;
                first.get_or_insert(index);
            }
        }
    }
    Ok(match first {
        None => vec!["class=match".to_string(), format!("left={left}")],
        Some(plane) => vec![
            "class=diff".to_string(),
            format!("max={max}"),
            format!("n={n}"),
            format!("plane={plane}"),
            format!("left={left}"),
        ],
    })
}

/// The plates of a page after one S1-43 (`plan_with`, `apply_untouched`) — the analysis of a
/// 'divergence'.
fn s143(
    bytes: &Bytes,
    others: &[usize],
    convert: &ifpdf_inks::Convert,
    plan: &Plan,
) -> Result<Planes, String> {
    let code = |e: ifpdf_model::Error| e.kind.code().to_string();
    let mut copy = Document::open(bytes.clone(), &Limits::default()).map_err(code)?;
    copy.remove_pages(others).map_err(code)?;
    with_group(&mut copy, plan)?;
    let ticket = ifpdf_inks::Ticket {
        convert: Some(convert.clone()),
        ..ifpdf_inks::Ticket::default()
    };
    let inks = ifpdf_inks::plan_with(&copy, &ticket, &ifpdf_inks::Limits::default())
        .map_err(|e| format!("plan.{}", e.code))?;
    ifpdf_inks::apply_untouched(&mut copy, &inks, &ifpdf_model::EditOptions::default())
        .map_err(|e| format!("apply.{}", e.code))?;
    let saved = copy.save(&SaveOptions::default()).map_err(code)?;
    let reopened = Document::open(saved.bytes, &Limits::default()).map_err(code)?;
    plates(&reopened, plan, &[])
}

/// The plates of page 1 (8 bits) with names and size.
struct Planes {
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
    planes: Vec<Vec<u8>>,
}

/// The plates of page 1 (8 bits): a render on P with the `sources` profiles; `unavailable` —
/// colourants without plates of their own (the P1b composite, brief, item 10 (b)). Keep black off:
/// the side of the output (S1-54 Ch3a, step 7).
fn plates(doc: &Document, plan: &Plan, unavailable: &[Vec<u8>]) -> Result<Planes, String> {
    plates_keep(doc, plan, unavailable, KeepBlack::OFF)
}

/// [`plates`] of the source: rendered in the mode of the plan (`ColorTarget::keep_black`,
/// S1-54 Ch3a, step 7).
fn source_plates(doc: &Document, plan: &Plan, unavailable: &[Vec<u8>]) -> Result<Planes, String> {
    let keep_black = plan.colors.as_ref().ok_or("plan")?.keep_black;
    plates_keep(doc, plan, unavailable, keep_black)
}

fn plates_keep(
    doc: &Document,
    plan: &Plan,
    unavailable: &[Vec<u8>],
    keep_black: KeepBlack,
) -> Result<Planes, String> {
    let target = plan.colors.as_ref().ok_or("plan")?;
    let mut options = ifpdf_render::Options::new(DPI);
    options.bits = ifpdf_render::Bits::Eight;
    options.bpc = target.bpc;
    options.keep_black = keep_black;
    options.unavailable = unavailable.to_vec();
    let s = &target.sources;
    let p = target.destination.clone();
    options.profiles = match target.model {
        Model::Cmyk => ifpdf_render::Profiles::new(s.gray.clone(), s.rgb.clone(), p.clone(), p),
        model => {
            let o: Arc<[u8]> = [&s.cmyk[..], &[0u8][..]].concat().into();
            let (gray, rgb) = if model == Model::Gray {
                (p, s.rgb.clone())
            } else {
                (s.gray.clone(), p)
            };
            ifpdf_render::Profiles::new(gray, rgb, s.cmyk.clone(), o)
        }
    };
    let page = match doc.page(1) {
        Some(Ok(page)) => page,
        Some(Err(e)) => return Err(e.kind.code().to_string()),
        None => return Err("page".to_string()),
    };
    let rendered = ifpdf_render::render(doc, &page, &options).map_err(|e| format!("render.{e}"))?;
    let plates = &rendered.plates;
    Ok(Planes {
        width: plates.width,
        height: plates.height,
        names: plates
            .planes
            .iter()
            .map(|p| p.name.as_bytes().to_vec())
            .collect(),
        planes: plates
            .planes
            .iter()
            .map(|plane| match &plane.samples {
                ifpdf_render::Samples::U8(s) => s.clone(),
                ifpdf_render::Samples::U16(s) => s.iter().map(|v| (v >> 8) as u8).collect(),
            })
            .collect(),
    })
}

/// Source objects painted with Separation or DeviceN (and the base of Indexed and of a pattern with
/// them) — boxes in page coordinates (brief P1b, item 10): a path is the bounding rectangle of the
/// points under the CTM (a stroke — plus half the line width), text is a 1 em square under the
/// `Trm` of each glyph (the pass does not give `/FontBBox`), a stencil is the unit square under the
/// CTM; intersected with the clip box. `unavailable` — the colourants of the page census, except
/// process ones, `/All`, `/None`.
#[derive(Default)]
struct Tints {
    boxes: Vec<[f64; 4]>,
    /// P1v: boxes of paintings in effective groups not DeviceCMYK by name, outside masks.
    groups: Vec<[f64; 4]>,
    /// P1g, gate D3: from `groups` — paintings without `ca`/`CA` < 1, `/BM` ≠ Normal and a soft
    /// mask, and likewise on the groups above them.
    opaque: Vec<[f64; 4]>,
    /// P3: boxes of shading paints outside masks: `sh` over its clip (the crop box without one), a
    /// path or text painted with a type 2 pattern over its own box and clip; and images with
    /// `/Interpolate true` over their unit square and clip (coordinator ruling 2026-12-06, question
    /// 1: interpolation before or after conversion are both valid, so these images are judged by
    /// T13 like shadings).
    shadings: Vec<[f64; 4]>,
    /// Of `shadings`: the `/Interpolate true` image boxes.
    interpolated: usize,
    /// Call scopes: (in such a group, in a mask, above the scope a group with `ca`/`CA` < 1, `/BM`
    /// ≠ Normal or a soft mask); `page` — on the page group (annotation appearances are drawn in
    /// its space).
    scopes: Vec<(bool, bool, bool)>,
    page: bool,
    nchannel: usize,
    unavailable: Vec<Vec<u8>>,
    /// The rendered page box, MediaBox (left, bottom, right, top), and the page's `/Rotate`.
    crop: (f64, f64, f64, f64),
    rotate: u16,
}

fn tints(doc: &Document) -> Result<Tints, String> {
    let options = ifpdf_content::Options {
        annotations: true,
        ..ifpdf_content::Options::default()
    };
    let interpreter = ifpdf_content::Interpreter::new(doc, options)
        .map_err(|e| e.kind.code().to_string())?
        .value;
    let page = match doc.page(1) {
        Some(Ok(page)) => page,
        _ => return Err("page".to_string()),
    };
    // The renderer's page box is the MediaBox (as gs by default), clipped by the CropBox:
    // boxes map by the MediaBox (S1-52 P3, pub:178: CropBox ≠ MediaBox shifted the boxes).
    let crop = page.media_box();
    let mut tints = Tints {
        crop: (crop.left, crop.bottom, crop.right, crop.top),
        rotate: page.rotate(),
        ..Tints::default()
    };
    let outcome = interpreter
        .run(&page, &mut tints)
        .map_err(|e| e.kind.code().to_string())?;
    tints.unavailable = outcome
        .inks
        .spots
        .iter()
        .map(|n| n.as_bytes().to_vec())
        .filter(|n| {
            !matches!(
                n.as_slice(),
                b"Cyan" | b"Magenta" | b"Yellow" | b"Black" | b"All" | b"None"
            )
        })
        .collect();
    Ok(tints)
}

/// A space with an alternate (Separation, DeviceN; the base of Indexed and of a pattern):
/// `Some(nchannel)`.
fn tint_kind(space: &ifpdf_content::ColorSpace) -> Option<bool> {
    use ifpdf_content::ColorSpace as Cs;
    match space {
        Cs::Separation { .. } => Some(false),
        Cs::DeviceN { nchannel, .. } => Some(*nchannel),
        Cs::Indexed { base, .. } => tint_kind(base),
        Cs::Pattern { base: Some(base) } => tint_kind(base),
        _ => None,
    }
}

fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn bound(points: impl IntoIterator<Item = (f64, f64)>) -> Option<[f64; 4]> {
    points.into_iter().fold(None, |acc, (x, y)| {
        let [a, b, c, d] = acc.unwrap_or([x, y, x, y]);
        Some([a.min(x), b.min(y), c.max(x), d.max(y)])
    })
}

fn path_points(path: &ifpdf_content::Path, m: &[f64; 6]) -> Vec<(f64, f64)> {
    use ifpdf_content::Segment as S;
    let mut out = Vec::new();
    for segment in &path.segments {
        match *segment {
            S::Move(x, y) | S::Line(x, y) => out.push(apply(m, x, y)),
            S::Curve(a, b, c, d, e, f) => {
                out.extend([apply(m, a, b), apply(m, c, d), apply(m, e, f)]);
            }
            S::Rect(x, y, w, h) => out.extend([
                apply(m, x, y),
                apply(m, x + w, y),
                apply(m, x, y + h),
                apply(m, x + w, y + h),
            ]),
            S::Close => {}
        }
    }
    out
}

fn meet(a: Option<[f64; 4]>, b: Option<[f64; 4]>) -> Option<[f64; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([
            a[0].max(b[0]),
            a[1].max(b[1]),
            a[2].min(b[2]),
            a[3].min(b[3]),
        ]),
        (a, None) => a,
        (None, b) => b,
    }
}

impl ifpdf_content::Sink for Tints {
    fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> ifpdf_content::Flow {
        use ifpdf_content::PaintKind as K;
        let state = paint.state;
        let ctm = &state.ctm.exact;
        let unit = |m: &[f64; 6]| {
            bound([(0., 0.), (1., 0.), (0., 1.), (1., 1.)].map(|(x, y)| apply(m, x, y)))
        };
        let (fill, stroke, area) = match &paint.kind {
            K::Path {
                path, fill, stroke, ..
            } => {
                let half = if *stroke {
                    state.line.width / 2.0 * (ctm[0] * ctm[3] - ctm[1] * ctm[2]).abs().sqrt()
                } else {
                    0.0
                };
                let area = bound(path_points(path, ctm))
                    .map(|[a, b, c, d]| [a - half, b - half, c + half, d + half]);
                (fill.is_some(), *stroke, area)
            }
            K::Text { glyphs, .. } => {
                let mode = state.text.render;
                // The glyph matrices are identical (the `Trm` of the show start) — the square is
                // stretched by the number of glyphs (em); different — a 1 em square under each.
                let same = glyphs.windows(2).all(|w| {
                    w[0].matrix.as_ref().map(|m| m.exact) == w[1].matrix.as_ref().map(|m| m.exact)
                });
                let n = if same {
                    glyphs.len().max(1) as f64
                } else {
                    1.0
                };
                let em = |m: &[f64; 6]| {
                    bound([(0., 0.), (n, 0.), (0., 1.), (n, 1.)].map(|(x, y)| apply(m, x, y)))
                };
                let area = glyphs
                    .iter()
                    .filter_map(|g| g.matrix.as_ref().and_then(|m| em(&m.exact)))
                    .reduce(|a, b| {
                        [
                            a[0].min(b[0]),
                            a[1].min(b[1]),
                            a[2].max(b[2]),
                            a[3].max(b[3]),
                        ]
                    });
                (
                    matches!(mode, 0 | 2 | 4 | 6),
                    matches!(mode, 1 | 2 | 5 | 6),
                    area,
                )
            }
            K::Image(image) if image.space.is_none() => (true, false, unit(ctm)),
            _ => (false, false, None),
        };
        let image = match &paint.kind {
            K::Image(_) => unit(ctm),
            _ => None,
        };
        let grouped = self.scopes.last().is_some_and(|s| s.0 && !s.1);
        let patterned =
            |c: &ifpdf_content::Color<'_>| c.pattern.as_ref().is_some_and(|p| p.shading.is_some());
        let shaded = match &paint.kind {
            K::Shading { .. } => true,
            K::Path { .. } | K::Text { .. } => {
                (fill && patterned(&state.fill)) || (stroke && patterned(&state.stroke))
            }
            K::Image(i) => i.interpolate,
        };
        let mut kinds = Vec::new();
        if fill {
            kinds.extend(tint_kind(&state.fill.space));
        }
        if stroke {
            kinds.extend(tint_kind(&state.stroke.space));
        }
        let in_mask = self.scopes.last().is_some_and(|s| s.1);
        if !paint.visible || (kinds.is_empty() && !grouped && !(shaded && !in_mask)) {
            return ifpdf_content::Flow::Continue;
        }
        let mut clip = None;
        let mut node: &ifpdf_content::Clip = &state.clip;
        while let ifpdf_content::Clip::Path {
            parent, path, ctm, ..
        } = node
        {
            clip = meet(clip, bound(path_points(path, &ctm.exact)));
            node = parent;
        }
        if shaded && !in_mask {
            let (l, b, r, t) = self.crop;
            let field = match &paint.kind {
                K::Shading { .. } => clip.or(Some([l, b, r, t])),
                K::Image(_) => image,
                _ => area,
            };
            if let Some(field) = meet(field, clip) {
                self.shadings.push(field);
                if matches!(paint.kind, K::Image(_)) {
                    self.interpolated += 1;
                }
            }
        }
        if grouped && let Some(area) = meet(area.or(image), clip) {
            self.groups.push(area);
            let a = &state.alpha;
            let alpha = if image.is_some() {
                a.fill < 1.0
            } else {
                (fill && a.fill < 1.0) || (stroke && a.stroke < 1.0)
            };
            let above = self.scopes.last().is_some_and(|s| s.2);
            if !(above || alpha || !normal(&state.blend) || state.soft_mask.is_some()) {
                self.opaque.push(area);
            }
        }
        if kinds.is_empty() {
            return ifpdf_content::Flow::Continue;
        }
        if let Some(area) = meet(area, clip) {
            self.boxes.push(area);
            if kinds.iter().all(|n| *n) {
                self.nchannel += 1;
            }
        }
        ifpdf_content::Flow::Continue
    }

    fn enter(&mut self, scope: &ifpdf_content::Scope<'_>) -> ifpdf_content::Flow {
        use ifpdf_content::Scope as S;
        let (inside, mask, above) = self.scopes.last().copied().unwrap_or_default();
        let next = match scope {
            S::SoftMask { .. } => (false, true, above),
            S::Page { group: Some(g) } => {
                self.page = foreign(g, true);
                (self.page, mask, above)
            }
            // A form's group is blended with the backdrop by the opacity, mode and mask at `Do`
            // (§11.6.6); without a group they are already in the state of the form's paintings.
            S::Form {
                group: Some(g),
                caller,
                ..
            } => {
                let c = caller;
                let see = c.alpha.fill < 1.0
                    || c.alpha.stroke < 1.0
                    || !normal(&c.blend)
                    || c.soft_mask.is_some();
                (inside || (!mask && foreign(g, false)), mask, above || see)
            }
            S::Annotation { .. } => (inside || self.page, mask, above),
            _ => (inside, mask, above),
        };
        self.scopes.push(next);
        ifpdf_content::Flow::Continue
    }

    fn leave(&mut self, _scope: &ifpdf_content::Scope<'_>) {
        self.scopes.pop();
    }
}

/// `/BM` is Normal: the name `/Normal` or `/Compatible` (ISO 32000-2 §11.3.5), for an array the
/// first name.
fn normal(blend: &Object) -> bool {
    let name = match blend {
        Object::Array(items) => items.first().and_then(Object::as_name),
        other => other.as_name(),
    };
    matches!(name, Some(b"Normal" | b"Compatible"))
}

/// An effective group (a page — at any `/I`, a form — with `/I true`; brief P1v, item 1) with a
/// space not DeviceCMYK by name in the dictionary (ICC = P too: an extra box on a matching page
/// passes the thresholds).
fn foreign(group: &ifpdf_content::Group, page: bool) -> bool {
    if !page && !group.isolated {
        return false;
    }
    let Some(space) = group.space.as_ref().or(group.color_space.as_ref()) else {
        return false;
    };
    let key: &[u8] = if group.space.is_some() {
        b"CS"
    } else {
        b"ColorSpace"
    };
    match group
        .value
        .dict()
        .and_then(|d| d.get(key))
        .and_then(Object::as_name)
    {
        Some(name) => name != b"DeviceCMYK",
        None => !matches!(space.as_ref(), ifpdf_content::ColorSpace::DeviceCMYK),
    }
}

/// The composite of both sides for `method/s152_de.py`: `S152_DE_DIR/<label>-<page>.de` — a line
/// `width height boxes`, box lines in pixels `x0 y0 x1 y1` (a margin of 1 pixel, intersected with
/// the page), then C, M, Y, K of the source and of the output by `width·height` bytes. Return the
/// file name; without `S152_DE_DIR` — `off`. `boxes` — the boxes (alternates or groups, P1v),
/// `suffix` — appended to the file name (`<label>-<page><suffix>.de`).
fn dump(
    label: &str,
    number: usize,
    boxes_in: &[[f64; 4]],
    tints: &Tints,
    a: &Planes,
    b: &Planes,
    suffix: &str,
) -> String {
    let Some(dir) = std::env::var_os("S152_DE_DIR") else {
        return "off".to_string();
    };
    let order: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];
    let cmyk = |p: &Planes| -> Option<Vec<u8>> {
        if p.names.len() != 4 {
            return None;
        }
        let mut out = Vec::new();
        for name in order {
            let i = p.names.iter().position(|n| n.as_slice() == name)?;
            out.extend_from_slice(&p.planes[i]);
        }
        Some(out)
    };
    let (Some(x), Some(y)) = (cmyk(a), cmyk(b)) else {
        return "error.planes".to_string();
    };
    if (a.width, a.height) != (b.width, b.height) {
        return "error.size".to_string();
    }
    let (w, h) = (f64::from(a.width), f64::from(a.height));
    let k = f64::from(DPI) / 72.0;
    let mut text = String::new();
    let mut boxes = Vec::new();
    for [x0, y0, x1, y1] in boxes_in {
        // Pixels — by the `/CropBox` and `/Rotate` of page 1 of the source (the render does the
        // same).
        let px = |x: f64, y: f64| -> (f64, f64) {
            let (l, bt, r, t) = tints.crop;
            match tints.rotate {
                90 => ((y - bt) * k, (x - l) * k),
                180 => ((r - x) * k, (y - bt) * k),
                270 => ((t - y) * k, (r - x) * k),
                _ => ((x - l) * k, (t - y) * k),
            }
        };
        let Some([u0, v0, u1, v1]) =
            bound([px(*x0, *y0), px(*x1, *y0), px(*x0, *y1), px(*x1, *y1)])
        else {
            continue;
        };
        let clamp = |v: f64, m: f64| v.clamp(0.0, m) as u32;
        let (u0, v0) = (clamp(u0.floor() - 1.0, w), clamp(v0.floor() - 1.0, h));
        let (u1, v1) = (clamp(u1.ceil() + 1.0, w), clamp(v1.ceil() + 1.0, h));
        if u1 > u0 && v1 > v0 {
            boxes.push(format!("{u0} {v0} {u1} {v1}\n"));
        }
    }
    text.push_str(&format!("{} {} {}\n", a.width, a.height, boxes.len()));
    text.extend(boxes);
    let safe: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let name = format!("{safe}-{number}{suffix}.de");
    let path = std::path::Path::new(&dir).join(&name);
    let bytes = [text.into_bytes(), x, y].concat();
    match std::fs::write(&path, bytes) {
        Ok(()) => name,
        Err(_) => "error.io".to_string(),
    }
}

/// The page group `/S /Transparency /CS` of the target and an unused form with a `/Group` in the
/// resources of page 1 — in memory (the models `Gray` and `Rgb`; for `Cmyk` the document is not
/// touched). A `/Group` with `/CS` stays as is: `/CS` ≠ the target — a P1a refusal of `run`.
fn with_group(doc: &mut Document, plan: &Plan) -> Result<(), String> {
    let code = |e: ifpdf_model::Error| format!("group.{}", e.kind.code());
    let space = match plan.colors.as_ref().map(|t| t.model) {
        Some(Model::Gray) => "DeviceGray",
        Some(Model::Rgb) => "DeviceRGB",
        _ => return Ok(()),
    };
    let name = |text: &str| Object::Name(Name::new(text.as_bytes()));
    let (id, mut dict, mut resources) = {
        let page = match doc.page(1) {
            Some(Ok(page)) => page,
            Some(Err(e)) => return Err(code(e)),
            None => return Err("group.page".to_string()),
        };
        let id = page.id().ok_or("group.direct")?;
        (id, page.dict().clone(), page.resources().dict().clone())
    };
    let mut group = dict
        .get(b"Group")
        .and_then(|g| resolve_dict(doc, g).ok().flatten())
        .unwrap_or_default();
    if group.get(b"S").is_none() {
        group.insert(Name::new(&b"S"[..]), name("Transparency"));
    }
    if group.get(b"CS").is_none() {
        group.insert(Name::new(&b"CS"[..]), name(space));
    }
    let mut form_group = Dict::default();
    form_group.insert(Name::new(&b"S"[..]), name("Transparency"));
    let mut form = Dict::default();
    form.insert(Name::new(&b"Type"[..]), name("XObject"));
    form.insert(Name::new(&b"Subtype"[..]), name("Form"));
    form.insert(
        Name::new(&b"BBox"[..]),
        Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(1),
            Object::Int(1),
        ]),
    );
    form.insert(Name::new(&b"Group"[..]), Object::Dict(form_group));
    let form = doc
        .add(Put::Stream {
            dict: form,
            data: StreamData::Plain(Bytes::from(Vec::new())),
        })
        .map_err(code)?;
    let mut xobjects = resources
        .get(b"XObject")
        .and_then(|x| resolve_dict(doc, x).ok().flatten())
        .unwrap_or_default();
    xobjects.insert(Name::new(&b"PdfeStandGroup"[..]), Object::Ref(form));
    resources.insert(Name::new(&b"XObject"[..]), Object::Dict(xobjects));
    dict.insert(Name::new(&b"Group"[..]), Object::Dict(group));
    dict.insert(Name::new(&b"Resources"[..]), Object::Dict(resources));
    doc.put(id, Put::Object(Object::Dict(dict))).map_err(code)
}

/// Paintings not in CMYK on the output — the output census; a census refusal — `err`.
fn left(doc: &Document) -> String {
    let rows = census::rows("out", doc);
    let mut total = 0usize;
    // P1v: groups outside masks not DeviceCMYK by name (GWG R0030) and mask groups against GWG 2015
    // §4.25 — the columns `grpleft=`, `gwg=`.
    let (mut groups, mut gwg) = (0usize, 0usize);
    // S1-52 P1d–P3: images and shadings still in a translatable space (`image`, `shading`
    // of the output census) — column `ileft=`.
    let mut painted = 0usize;
    for row in &rows {
        for field in row.split('\t').skip(2) {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            if key == "error" {
                return "err".to_string();
            }
            let value = value.parse::<usize>().unwrap_or(0);
            if LEFT.contains(&key) {
                total += value;
            }
            if key.starts_with("grp.") && !key.ends_with(".dcmyk") && !key.ends_with(".dcmykd") {
                groups += value;
            }
            if key == "grpmaskgwg" {
                gwg += value;
            }
            if key == "image" || key == "shading" {
                painted += value;
            }
        }
    }
    format!("{total}\tgrpleft={groups}\tgwg={gwg}\tileft={painted}")
}

/// A refusal text as one TSV line.
fn clean(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    flat.chars().take(300).collect()
}

/// S1-54 Ch2, step 0 (brief, 'Ch2', 'Steps', 0): a census of objects of the `BlackPaint` class —
/// `PDFE_STAND_BLACK=census transform_stand <list>`, a line per page.
///
/// The class (T7): text with a font that is not Type 3 in a `Tr` mode with painting, and a path
/// with a fill or stroke in DeviceGray, DeviceRGB, DeviceCMYK, ICCBased N = 1, 3, 4, CalGray,
/// CalRGB, CalCMYK, Lab (the space is after the `/Default*` replacement). The pass is
/// `Interpreter::run` with printing annotations. Columns (non-zero; numbers are paintings, places
/// are spans):
/// - `t_<kind>`, `v_<kind>` — text and paths of the class outside masks, Type 3 glyphs and
///   `PaintType 2` by the kind of space (`gray`, `rgb`, `cmyk`, `icc1`, `icc3`, `icc4`, `iccp` —
///   ICCBased = the built-in P, `cal`, `lab`); `t3` — text with a Type 3 font in a space of the
///   class; `tnon`, `vnon` — text and paths in other spaces; `tr` — text of the class in a `Tr`
///   mode 4–6;
/// - where: `inform`, `inannot`, `inpat` — paintings of the class in forms, annotation appearances,
///   cells of patterns with colour (by the innermost scope); `inglyph`, `inmask` — paintings that
///   would be of the class, in Type 3 glyphs and soft mask groups (not touched, T11);
/// - return of the colour (T10): `inh_dev`, `inh_named` — paintings of the class in a form, a cell
///   or an appearance with a colour set outside its stream (Device — synthesis, the rest — a
///   candidate of `transform.context`); `init` — a painting of the class with the initial colour of
///   the page;
/// - `ctx` — drawing places of the class that see different colours or
///   sources across the calls of the document (an upper bound of `transform.context`; the page of
///   the first call);
/// - T9: `dg`, `dc` — paintings of the class in a scope with `/DefaultGray`, `/DefaultCMYK`; `dgdc`
///   — with both, `/DefaultCMYK` ≠ the built-in P (a candidate of `transform.context`); `opm_cmyk`,
///   `opm_iccp`, `opm_other` — paintings of the class under an effective `op`/`OP` with OPM 1 in
///   DeviceCMYK, in ICCBased = P and in other spaces of the class; `dgop` — of `opm_other` those
///   under `/DefaultGray` (a candidate of `transform.context`, T9 item 2);
/// - streams without calls — the census columns of S1-52 (`unp`, `down`, `roll`, `as`, `unused`):
///   roots, an upper bound of the streams without calls with objects of the class;
/// - `error` — an open or pass refusal (the code).
mod black {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::Write;
    use std::process::ExitCode;

    use ifpdf_content::{
        Color, ColorSpace, Flow, GState, Interpreter, Options, Paint, PaintKind, Scope, Sink, Span,
        Src, StreamRef,
    };
    use ifpdf_model::filter::Work;
    use ifpdf_model::{Body, Bytes, Category, Document, Limits, ObjId, Object, Resources};

    const DECODE: usize = 64 << 20;
    /// Column → the number of paintings of the page.
    type Counts = BTreeMap<&'static str, usize>;
    const UNCALLED: [&str; 5] = ["unp", "down", "roll", "as", "unused"];

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Frame {
        Page,
        Form,
        Pattern,
        Annot,
        Glyph,
        Mask,
        Uncolored,
    }

    pub(super) fn census(text: &str) -> ExitCode {
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        for line in text.lines() {
            let Some((label, rest)) = line.split_once('\t') else {
                continue;
            };
            let path = rest.split('\t').next().unwrap_or(rest);
            for row in file(label, path) {
                let _ = writeln!(out, "{row}");
            }
        }
        ExitCode::SUCCESS
    }

    fn file(label: &str, path: &str) -> Vec<String> {
        let Ok(bytes) = std::fs::read(path) else {
            return vec![format!("{label}\t0\terror=io")];
        };
        let doc = match Document::open(Bytes::from(bytes), &Limits::default()) {
            Ok(doc) => doc,
            Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
        };
        let interpreter = match Interpreter::new(
            &doc,
            Options {
                annotations: true,
                ..Options::default()
            },
        ) {
            Ok(read) => read.value,
            Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
        };
        // Roots of streams without calls — from the S1-52 census (the same traversal rules).
        let mut uncalled: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for row in super::census::rows(label, &doc) {
            let mut fields = row.split('\t').skip(1);
            let Some(number) = fields.next().and_then(|n| n.parse::<usize>().ok()) else {
                continue;
            };
            let kept: Vec<String> = fields
                .filter(|f| {
                    f.split_once('=')
                        .is_some_and(|(k, _)| UNCALLED.contains(&k))
                })
                .map(str::to_string)
                .collect();
            uncalled.insert(number, kept);
        }
        let mut census = Census::new(&doc);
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
            census.page = number;
            census.frames.clear();
            match interpreter.run(&page, &mut census) {
                Ok(_) => pages.push((number, Ok(std::mem::take(&mut census.counts)))),
                Err(e) => {
                    census.counts.clear();
                    pages.push((number, Err(e.kind.code().to_string())));
                }
            }
        }
        let mut ctx: BTreeMap<usize, usize> = BTreeMap::new();
        for (signatures, page) in census.places.values() {
            if signatures.len() > 1 {
                *ctx.entry(*page).or_default() += 1;
            }
        }
        pages
            .into_iter()
            .map(|(number, result)| {
                let mut fields = vec![label.to_string(), number.to_string()];
                match result {
                    Ok(mut counts) => {
                        if let Some(n) = ctx.get(&number) {
                            counts.insert("ctx", *n);
                        }
                        fields.extend(
                            counts
                                .iter()
                                .filter(|(_, v)| **v > 0)
                                .map(|(k, v)| format!("{k}={v}")),
                        );
                        fields.extend(uncalled.remove(&number).unwrap_or_default());
                    }
                    Err(code) => fields.push(format!("error={code}")),
                }
                fields.join("\t")
            })
            .collect()
    }

    struct Census<'d> {
        doc: &'d Document,
        page: usize,
        frames: Vec<Frame>,
        same_p: BTreeMap<ObjId, bool>,
        counts: BTreeMap<&'static str, usize>,
        /// A drawing place of the class (span, fill) → colour signatures per call and the page
        /// of the first call.
        places: BTreeMap<(Span, bool), (BTreeSet<String>, usize)>,
    }

    impl<'d> Census<'d> {
        fn new(doc: &'d Document) -> Self {
            Census {
                doc,
                page: 0,
                frames: Vec::new(),
                same_p: BTreeMap::new(),
                counts: BTreeMap::new(),
                places: BTreeMap::new(),
            }
        }

        fn add(&mut self, key: &'static str) {
            *self.counts.entry(key).or_default() += 1;
        }

        fn decoded(&self, id: ObjId) -> Option<Vec<u8>> {
            let parsed = self.doc.get(id).ok()??;
            let Body::Stream(stream) = &parsed.body else {
                return None;
            };
            let mut bytes = Vec::new();
            let mut work = Work::new(DECODE);
            self.doc
                .decode(stream, DECODE, &mut work, |chunk| {
                    bytes.extend_from_slice(chunk)
                })
                .ok()?;
            Some(bytes)
        }

        fn is_p_id(&mut self, id: ObjId) -> bool {
            if let Some(same) = self.same_p.get(&id) {
                return *same;
            }
            let same = self
                .decoded(id)
                .is_some_and(|b| b == ifpdf_color::builtin_cmyk_profile());
            self.same_p.insert(id, same);
            same
        }

        fn is_p(&mut self, profile: &Src) -> bool {
            profile
                .value()
                .and_then(|v| v.id())
                .is_some_and(|id| self.is_p_id(id))
        }

        /// The space kind of the class (T7); `None` — not the class.
        fn kind(&mut self, space: &ColorSpace) -> Option<&'static str> {
            Some(match space {
                ColorSpace::DeviceGray => "gray",
                ColorSpace::DeviceRGB => "rgb",
                ColorSpace::DeviceCMYK => "cmyk",
                ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) | ColorSpace::CalCMYK(_) => "cal",
                ColorSpace::Lab(_) => "lab",
                ColorSpace::IccBased { n, profile, .. } => match n {
                    1 => "icc1",
                    3 => "icc3",
                    4 if self.is_p(profile) => "iccp",
                    4 => "icc4",
                    _ => return None,
                },
                _ => return None,
            })
        }

        /// `/DefaultGray` and `/DefaultCMYK` ≠ P in the painting resources.
        fn defaults(&mut self, resources: &Resources<'_>) -> (bool, bool, bool) {
            let found = |name: &[u8]| {
                resources
                    .lookup(Category::ColorSpace, name)
                    .ok()
                    .and_then(|read| read.value)
            };
            let gray = found(b"DefaultGray").is_some();
            let cmyk = found(b"DefaultCMYK");
            let other = cmyk.as_ref().is_some_and(|value| {
                let id = match value.object() {
                    Some(Object::Array(items)) => items.get(1).and_then(Object::as_ref_id),
                    _ => None,
                };
                !id.is_some_and(|id| self.is_p_id(id))
            });
            (gray, cmyk.is_some(), other)
        }

        fn frame(&self) -> Frame {
            if self.frames.contains(&Frame::Mask) {
                return Frame::Mask;
            }
            if self.frames.contains(&Frame::Glyph) {
                return Frame::Glyph;
            }
            self.frames.last().copied().unwrap_or(Frame::Page)
        }

        /// A painting with the colour `color`: text (`text`) or a path, fill (`fill`) or stroke.
        fn used(&mut self, paint: &Paint<'_>, color: &Color<'_>, text: bool, fill: bool) {
            let state: &GState<'_> = paint.state;
            let Some(kind) = self.kind(&color.space) else {
                self.add(if text { "tnon" } else { "vnon" });
                return;
            };
            match self.frame() {
                Frame::Mask => return self.add("inmask"),
                Frame::Glyph => return self.add("inglyph"),
                Frame::Uncolored => return,
                Frame::Form => self.add("inform"),
                Frame::Annot => self.add("inannot"),
                Frame::Pattern => self.add("inpat"),
                Frame::Page => {}
            }
            self.add(match (text, kind) {
                (true, "gray") => "t_gray",
                (true, "rgb") => "t_rgb",
                (true, "cmyk") => "t_cmyk",
                (true, "cal") => "t_cal",
                (true, "lab") => "t_lab",
                (true, "icc1") => "t_icc1",
                (true, "icc3") => "t_icc3",
                (true, "icc4") => "t_icc4",
                (true, _) => "t_iccp",
                (false, "gray") => "v_gray",
                (false, "rgb") => "v_rgb",
                (false, "cmyk") => "v_cmyk",
                (false, "cal") => "v_cal",
                (false, "lab") => "v_lab",
                (false, "icc1") => "v_icc1",
                (false, "icc3") => "v_icc3",
                (false, "icc4") => "v_icc4",
                (false, _) => "v_iccp",
            });
            if text && matches!(state.text.render, 4..=6) {
                self.add("tr");
            }
            let at = paint.spans.last().map(|span| span.from.stream);
            let device = matches!(
                color.space.as_ref(),
                ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
            );
            match (color.set_by, at) {
                (None, _) if self.frame() == Frame::Page => self.add("init"),
                (None, _) => self.add(if device { "inh_dev" } else { "inh_named" }),
                (Some(set), Some(here)) if !same_stream(set.from.stream, here) => {
                    self.add(if device { "inh_dev" } else { "inh_named" })
                }
                _ => {}
            }
            let (gray, cmyk, other) = self.defaults(paint.resources);
            if gray {
                self.add("dg");
            }
            if cmyk {
                self.add("dc");
            }
            if gray && other {
                self.add("dgdc");
            }
            let flag = if fill {
                state.overprint.fill
            } else {
                state.overprint.stroke
            };
            if flag && state.overprint.mode == 1 {
                match kind {
                    "cmyk" => self.add("opm_cmyk"),
                    "iccp" => self.add("opm_iccp"),
                    _ => {
                        self.add("opm_other");
                        if gray {
                            self.add("dgop");
                        }
                    }
                }
            }
            if let Some(span) = paint.spans.last() {
                let signature = format!(
                    "{:?}:{:?}:{:?}",
                    color.space, color.components, color.set_by
                );
                let page = self.page;
                self.places
                    .entry((*span, fill))
                    .or_insert_with(|| (BTreeSet::new(), page))
                    .0
                    .insert(signature);
            }
        }
    }

    /// The parts of `/Contents` are one stream (ISO 32000-2 §7.7.3.3, Table 31).
    fn same_stream(a: StreamRef, b: StreamRef) -> bool {
        matches!(
            (a, b),
            (StreamRef::Contents { .. }, StreamRef::Contents { .. })
        ) || a == b
    }

    impl Sink for Census<'_> {
        fn enter(&mut self, scope: &Scope<'_>) -> Flow {
            let frame = match scope {
                Scope::SoftMask { .. } => Frame::Mask,
                Scope::Form { .. } => Frame::Form,
                Scope::Glyph { .. } => Frame::Glyph,
                Scope::Annotation { .. } => Frame::Annot,
                Scope::Pattern { pattern, .. } => {
                    if pattern
                        .dict()
                        .and_then(|d| d.get(b"PaintType"))
                        .and_then(Object::as_int)
                        == Some(2)
                    {
                        Frame::Uncolored
                    } else {
                        Frame::Pattern
                    }
                }
                _ => Frame::Page,
            };
            self.frames.push(frame);
            Flow::Continue
        }

        fn leave(&mut self, _scope: &Scope<'_>) {
            self.frames.pop();
        }

        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            let state = paint.state;
            match &paint.kind {
                PaintKind::Path { fill, stroke, .. } => {
                    if fill.is_some() {
                        self.used(paint, &state.fill, false, true);
                    }
                    if *stroke {
                        self.used(paint, &state.stroke, false, false);
                    }
                }
                PaintKind::Text { font, .. } => {
                    let render = state.text.render;
                    if font.type3.is_some() {
                        if self.kind(&state.fill.space).is_some() && render != 3 && render != 7 {
                            self.add("t3");
                        }
                        return Flow::Continue;
                    }
                    if matches!(render, 0 | 2 | 4 | 6) {
                        self.used(paint, &state.fill, true, true);
                    }
                    if matches!(render, 1 | 2 | 5 | 6) {
                        self.used(paint, &state.stroke, true, false);
                    }
                }
                _ => {}
            }
            Flow::Continue
        }
    }
}

/// `PDFE_STAND_BLACK=run transform_stand <list>` (S1-54 Ch2, step 4): a line per file — label, `0`,
/// `class=` `ok` | `refused` (`code=`, `kind=`) | `error` (`error=`); for `ok` —
/// `text=black/white`, `vector=…`, `streams=`, `bytes=` (inserted), `same=` (a second run in
/// another document gave the same bytes: 1/0), `reparse=` (output pages that the interpreter did
/// not pass), `ms=` (the time of the first run: open, step, write), `hash=` (SipHash of the output
/// bytes with zero keys — a cross-check of two processes). The plan is `black: text, vector`, the
/// gs thresholds 90 and 3, the profiles built-in (`sources`, P is the built-in CMYK), without
/// conversion; `PDFE_STAND_BLACK_VECTOR=0` — without `vector`.
mod black_run {
    use std::io::Write;
    use std::process::ExitCode;
    use std::sync::Arc;

    use ifpdf_color::Profiles;
    use ifpdf_content::{Interpreter, NoSink, Options};
    use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
    use ifpdf_transform::{BlackPaint, Limits as RunLimits, Plan, run};

    pub(super) fn stand(text: &str) -> ExitCode {
        let p: Arc<[u8]> = Arc::from(ifpdf_color::builtin_cmyk_profile());
        let sources = Arc::new(Profiles::new(
            Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
            Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
            p.clone(),
            p,
        ));
        let mut plan = Plan::default();
        // `PDFE_STAND_BLACK_VECTOR=0` — the `-dBlackText` mode without `-dBlackVector`: paths
        // outside the class, return of the colour after text (diff review Ch2, 1).
        let vector = std::env::var("PDFE_STAND_BLACK_VECTOR").as_deref() != Ok("0");
        plan.black = Some(BlackPaint {
            text: true,
            vector,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources,
        });
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        for line in text.lines() {
            let Some((label, rest)) = line.split_once('\t') else {
                continue;
            };
            let path = rest.split('\t').next().unwrap_or(rest);
            let _ = writeln!(out, "{label}\t0\t{}", file(&plan, label, path).join("\t"));
        }
        ExitCode::SUCCESS
    }

    fn once(plan: &Plan, bytes: &Bytes) -> Result<(Vec<u8>, ifpdf_transform::Report), Vec<String>> {
        let code = |e: ifpdf_model::Error| {
            vec![
                "class=error".to_string(),
                format!("error={}", e.kind.code()),
            ]
        };
        let mut doc = Document::open(bytes.clone(), &Limits::default()).map_err(code)?;
        let report = run(&mut doc, plan, &RunLimits::default()).map_err(|e| {
            vec![
                "class=refused".to_string(),
                format!("code={}", e.code),
                format!("kind={}", e.message.replace('\t', " ")),
            ]
        })?;
        let saved = doc.save(&SaveOptions::default()).map_err(|e| {
            vec![
                "class=error".to_string(),
                format!("error=save.{}", e.kind.code()),
            ]
        })?;
        Ok((saved.bytes.to_vec(), report))
    }

    fn failing(bytes: &Bytes) -> Vec<usize> {
        let Ok(doc) = Document::open(bytes.clone(), &Limits::default()) else {
            return vec![0];
        };
        let Ok(read) = Interpreter::new(
            &doc,
            Options {
                annotations: true,
                ..Options::default()
            },
        ) else {
            return vec![0];
        };
        (1..=doc.page_count())
            .filter(|number| match doc.page(*number) {
                Some(Ok(page)) => read.value.run(&page, &mut NoSink).is_err(),
                _ => true,
            })
            .collect()
    }

    /// `PDFE_STAND_BLACK=compare transform_stand <list label\tours.pdf\tgs.pdf>` (a cross-check
    /// with gs, step 4, report): both are rendered by `ifpdf-render` (72 dpi, 8 bits, P is the
    /// built-in CMYK); the line — label, `diff=` pixels with a difference > 2 on at least one
    /// plate, `max=`, `box=x0,y0,x1,y1` of the divergence (or `-`).
    pub(super) fn compare(text: &str) -> ExitCode {
        let p: Arc<[u8]> = Arc::from(ifpdf_color::builtin_cmyk_profile());
        let mut options = ifpdf_render::Options::new(72);
        options.profiles = ifpdf_render::Profiles::new(
            Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
            Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
            p.clone(),
            p,
        );
        let planes = |path: &str| -> Option<(usize, Vec<Vec<u8>>)> {
            let doc =
                Document::open(Bytes::from(std::fs::read(path).ok()?), &Limits::default()).ok()?;
            let page = doc.page(1)?.ok()?;
            let r = ifpdf_render::render(&doc, &page, &options).ok()?;
            let width = r.plates.width as usize;
            let planes = r.plates.planes.iter().map(|p| match &p.samples {
                ifpdf_render::Samples::U8(s) => s.clone(),
                ifpdf_render::Samples::U16(s) => s.iter().map(|v| (v >> 8) as u8).collect(),
            });
            Some((width, planes.collect()))
        };
        for line in text.lines() {
            let mut cols = line.split('\t');
            let (Some(label), Some(a), Some(b)) = (cols.next(), cols.next(), cols.next()) else {
                continue;
            };
            let (Some((w, x)), Some((_, y))) = (planes(a), planes(b)) else {
                println!("{label}\tclass=error");
                continue;
            };
            let (mut diff, mut max) = (0usize, 0u8);
            let mut bx = (usize::MAX, usize::MAX, 0usize, 0usize);
            let n = x.first().map_or(0, Vec::len);
            for i in 0..n {
                let d = x
                    .iter()
                    .zip(&y)
                    .map(|(u, v)| {
                        u.get(i)
                            .copied()
                            .unwrap_or(0)
                            .abs_diff(v.get(i).copied().unwrap_or(0))
                    })
                    .max()
                    .unwrap_or(0);
                max = max.max(d);
                if d > 2 && w > 0 {
                    diff += 1;
                    let (px, py) = (i % w, i / w);
                    bx = (bx.0.min(px), bx.1.min(py), bx.2.max(px), bx.3.max(py));
                }
            }
            let planes_differ = if x.len() == y.len() {
                ""
            } else {
                "\tplanes=differ"
            };
            let b = if diff == 0 {
                "-".to_string()
            } else {
                format!("{},{},{},{}", bx.0, bx.1, bx.2, bx.3)
            };
            println!("{label}\tdiff={diff}\tmax={max}\tbox={b}{planes_differ}");
        }
        ExitCode::SUCCESS
    }

    fn file(plan: &Plan, label: &str, path: &str) -> Vec<String> {
        let Ok(bytes) = std::fs::read(path) else {
            return vec!["class=error".to_string(), "error=io".to_string()];
        };
        let bytes = Bytes::from(bytes);
        let started = std::time::Instant::now();
        let (first, report) = match once(plan, &bytes) {
            Ok(done) => done,
            Err(fields) => return fields,
        };
        let ms = started.elapsed().as_millis();
        if let Some(dir) = std::env::var_os("PDFE_STAND_BLACK_OUT") {
            let _ = std::fs::write(
                std::path::Path::new(&dir).join(format!("{label}.pdf")),
                &first,
            );
        }
        let hash = {
            use std::hash::{Hash, Hasher};
            #[allow(deprecated)]
            let mut h = std::hash::SipHasher::new();
            first.hash(&mut h);
            h.finish()
        };
        let same = once(plan, &bytes).is_ok_and(|(second, _)| second == first);
        // Pages that the interpreter passed in the input and did not pass in the output.
        let before = failing(&bytes);
        let after = failing(&Bytes::from(first));
        let reparse = after.iter().filter(|n| !before.contains(n)).count();
        let b = report.black;
        vec![
            "class=ok".to_string(),
            format!("text={}/{}", b.text.0, b.text.1),
            format!("vector={}/{}", b.vector.0, b.vector.1),
            format!("streams={}", b.streams),
            format!("bytes={}", b.inserted_bytes),
            format!("same={}", u8::from(same)),
            format!("reparse={reparse}"),
            format!("ms={ms}"),
            format!("hash={hash:016x}"),
        ]
    }
}
