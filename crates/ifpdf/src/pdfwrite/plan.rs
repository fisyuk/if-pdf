//! Step 4 of the `pdfwrite` pipeline (brief S1-47, 'Junction with S1-52'): the check of 'not ready'
//! keys
//! and the transformation steps over the output document: `ifpdf_transform::Plan` from the keys and
//! one
//! call of `ifpdf_transform::run` (the fields `black` — brief S1-54, the CLI part; `annotations` —
//! S1-57 P3, R9; `colors` — S1-72 P4, [`colors`]), then the steps of the neighbouring tasks — by
//! 'Junction with neighbouring tasks'. The order
//! of the steps (S1-47 `design.md`, 'The order in `plan::apply`'): `ifpdf_transform`, `images`, text
//! to outlines.

use std::sync::Arc;

use ifpdf_content::edit::annots::Annotations;
use ifpdf_font::embed::{self, Embed, Reason, Report, Unavailable};
use ifpdf_model::{Body, Document, ErrorKind, ObjId, Object, Version, Warning};
use ifpdf_text_paths::{Invisible, TextPaths, Unembedded};
// `Intent` поля `ColorTarget::intent` — тип `ifpdf_color` (в корне `ifpdf_transform` его нет).
use ifpdf_color::Intent;
use ifpdf_transform::{
    BlackPaint, Blend, ColorTarget, ImageEncode, KeepCmyk, Limits, Model, OutputIntentRule,
    Overprint, Sources, code,
};

use super::keys::{self, COLOUR_MANAGEMENT, COLOUR_QUEUE, PROFILES, QUEUE_WITH_CONVERSION, State};

#[path = "images.rs"]
pub mod images;
use crate::gs::exec;
use crate::gs::parse::{Switch, Value};
use crate::gs::plan::Plan;
use crate::gs::switches::Kind;
use crate::{CliError, PREFIX};

/// The first key 'not ready' in order — code 1 before the write, no file; the text is by the
/// owner of the row (item 6 of the 'Junction' of S1-52).
pub fn check(switches: &[Switch]) -> Result<(), CliError> {
    for switch in switches {
        if let keys::Found::Row(key) = keys::find(switch)
            && key.state == State::NotReady
        {
            return Err(CliError::new(
                "switch.not_ready",
                format!("{}: {}", switch.raw, key.hint),
            ));
        }
    }
    Ok(())
}

/// The result of the steps [`apply`].
#[derive(Debug, Default)]
pub struct Steps {
    /// The `Warning:` lines of the steps in order.
    pub warnings: Vec<String>,
    /// A step removed content: the unreachable is not written (S1-57 T11).
    pub strip: bool,
}

/// The transformation steps over the output document in the order of the module (S1-47 `design.md`,
/// 'The order in `plan::apply`'): one `ifpdf_transform::run` with the fields `black` (S1-54),
/// `annotations` (S1-57 P3, R9) and `colors` (the result of [`colors`], S1-72 P4) — only if the
/// plan has a step, without it the output is as before;
/// then `images`, text to outlines; keys with a `Plan` field that does not exist yet are 'not
/// ready'
/// ([`check`]). `label` is the label of the document in the warning and error lines (in a merged
/// one —
/// of the first input). A step error is code 1, no file (S1-47 R10).
pub fn apply(
    doc: &mut Document,
    switches: &[Switch],
    annotations: Option<&Annotations>,
    colors: Option<ColorTarget>,
    label: &str,
) -> Result<Steps, CliError> {
    let mut steps = Steps::default();
    // `Plan` — `#[non_exhaustive]`: поля по одному.
    let mut plan = ifpdf_transform::Plan::default();
    plan.black = black(switches, colors.is_some())?;
    plan.annotations = annotations.cloned();
    plan.colors = colors;
    if let Some(scope) = inks(switches, plan.colors.as_ref())? {
        plan.inks = Some(ifpdf_transform::InksConvert {
            inks: vec!["*".to_string()],
            ..Default::default()
        });
        plan.inks_scope = scope;
    }
    if plan.black.is_some() || plan.annotations.is_some() || plan.colors.is_some() {
        // `Report::black` не печатается, как у gs.
        let report = ifpdf_transform::run(doc, &plan, &Limits::default())
            .map_err(|e| transform_error(&e, label))?;
        steps.strip = report.strip_unreachable();
        if let Some(a) = &report.annotations {
            for w in &a.warnings {
                let place = w
                    .object
                    .map(|id| format!(" [obj {} {}]", id.num, id.r#gen))
                    .unwrap_or_default();
                steps.line(w.code, label, &format!("{}{place}", w.text));
            }
        }
        for w in &report.warnings {
            steps.line(
                &w.code,
                label,
                &format!("{}{}", w.message, places(&w.places)),
            );
        }
    }
    images::run(doc, switches)?;
    if outlines(switches) {
        for w in text_paths(doc, label)? {
            steps.line(w.code, label, &w.text);
        }
    }
    Ok(steps)
}

impl Steps {
    /// Строка `Warning: <код>: <метка>: <текст>`; коды починки — только строкой конца
    /// (`exec`, S1-61 П4).
    pub(crate) fn line(&mut self, code: &str, label: &str, text: &str) {
        if !exec::repair_code(code) {
            self.warnings
                .push(format!("Warning: {code}: {label}: {text}"));
        }
    }
}

/// Места строкой: ` [obj N G, …]`; без мест — пусто.
pub(crate) fn places(places: &[String]) -> String {
    if places.is_empty() {
        String::new()
    } else {
        format!(" [{}]", places.join(", "))
    }
}

/// Ошибка `run` (S1-57 П3, Р2, Р9) — код 1, файла нет, код как есть ([`static_code`]);
/// текст — `<метка>: <текст без кода> [места]`, как у [`text_paths`].
pub(crate) fn transform_error(e: &ifpdf_transform::Error, label: &str) -> CliError {
    CliError::new(
        static_code(&e.code),
        format!("{label}: {}{}", e.message, places(&e.places)),
    )
}

/// `-dNoOutputFonts` (бриф S1-55 П5): действует последнее значение ключа, как у прочих
/// ключей CLI; строка таблицы — через [`keys::find`].
fn outlines(switches: &[Switch]) -> bool {
    switches
        .iter()
        .rev()
        .find(|s| s.name == "NoOutputFonts")
        .is_some_and(|s| matches!(keys::find(s), keys::Found::Row(k) if k.state == State::Base))
}

/// Текст в кривые в режиме gs (`design.md` S1-55, §6): невидимый текст удаляется,
/// невстроенный шрифт — контуры подстановки рендера. Ошибка — код `ifpdf-text-paths`,
/// текст — `<метка>: <текст и места>`.
fn text_paths(doc: &mut Document, label: &str) -> Result<Vec<Warning>, CliError> {
    let plan = TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    };
    match ifpdf_text_paths::run(doc, &plan, &ifpdf_text_paths::Limits::default()) {
        Ok(report) => Ok(report.warnings),
        Err(e) => {
            // `Display` ошибки — `<код>: <текст и места>`: код в строке CLI — один.
            let full = e.to_string();
            let prefix = format!("{}: ", e.code);
            let rest = full.strip_prefix(&prefix).unwrap_or(&full);
            Err(CliError::new(e.code, format!("{label}: {rest}")))
        }
    }
}

/// Последний ключ с именем `name`: действует последнее значение в строке.
fn last<'s>(switches: &'s [Switch], name: &str) -> Option<&'s Switch> {
    switches.iter().rev().find(|s| s.name == name)
}

/// `-dBlackText`, `-dBlackVector` → [`BlackPaint`] (бриф S1-54, Т14): шаг есть, если
/// действующее значение хотя бы одного — `true`. Пороги — последние `-dBlackThresholdL`,
/// `-dBlackThresholdC`, без них 90 и 3 (`U`, замер §2); источники — [`profiles`], их
/// выходной профиль — P Т9. До шага — отказ ключей управления цветом и, без перевода
/// (`converting`), проверка пространства профилей: при переводе `-sDefault*Profile` проверил
/// [`colors`], P — `run` (`transform.destination`), а шаг с целью серого и RGB отказывает
/// `run` (`transform.not_ready`, бриф S1-72 П4, п. 3).
pub(crate) fn black(switches: &[Switch], converting: bool) -> Result<Option<BlackPaint>, CliError> {
    let on = |name: &str| last(switches, name).is_some_and(|s| s.value == Value::Bool(true));
    let (text, vector) = (on("BlackText"), on("BlackVector"));
    if !text && !vector {
        return Ok(None);
    }
    // `KPreserve` — только действующее (последнее) значение, как у плана.
    let kpreserve = last(switches, "KPreserve");
    for switch in switches
        .iter()
        .filter(|s| s.name != "KPreserve")
        .chain(kpreserve)
    {
        if refused_with_black(switch) {
            return Err(CliError::new(
                "switch.unsupported",
                format!(
                    "{}: with -dBlackText or -dBlackVector: not supported",
                    switch.raw
                ),
            ));
        }
    }
    // Файл и `acsp` проверяет `gs::exec::run` на любом устройстве, пространство на
    // `pdfwrite` — нет: чужое сделало бы объекты «вне класса» молча.
    for switch in switches
        .iter()
        .filter(|s| !converting && PROFILES.contains(&s.name.as_str()))
    {
        if let Some(path) = switch.value.text() {
            exec::profile(&switch.name, &switch.raw, path, Kind::Cmyk)?;
        }
    }
    let threshold = |name: &str, default: f64| {
        last(switches, name)
            .and_then(|s| number(&s.value))
            .unwrap_or(default)
    };
    Ok(Some(BlackPaint {
        text,
        vector,
        threshold_l: threshold("BlackThresholdL", 90.0),
        threshold_c: threshold("BlackThresholdC", 3.0),
        sources: profiles(switches)?,
    }))
}

/// Ключ, который при `-dBlackText`/`-dBlackVector` — отказ: общая строка «colour
/// management» без профилей, `-sICCProfilesDir` (gs ищет в ней имена профилей, мы — от
/// текущей папки), `-dKPreserve=1` и `=2`. Тихое отличие хуже отказа (S1-47 Р8).
fn refused_with_black(switch: &Switch) -> bool {
    let name = switch.name.as_str();
    COLOUR_MANAGEMENT.contains(&name)
        || name == "ICCProfilesDir"
        || (name == "KPreserve" && matches!(switch.value.int(), Some(1 | 2)))
}

/// Число порога: целое или дробное (иные значения таблица ключей не пропускает).
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Real(r) => Some(*r),
        _ => None,
    }
}

/// Байты файла последнего ключа профиля `name`; ключа нет — `None`. Путь — как в строке,
/// от текущей папки; ошибка чтения — `profile.read`.
fn read(switches: &[Switch], name: &str) -> Result<Option<Arc<[u8]>>, CliError> {
    let Some(switch) = last(switches, name) else {
        return Ok(None);
    };
    let Some(path) = switch.value.text() else {
        return Ok(None);
    };
    std::fs::read(path)
        .map(|b| Some(Arc::from(b)))
        .map_err(|e| CliError::new("profile.read", format!("{}: {e}", switch.raw)))
}

/// The Device colour profiles from the bytes of the last `-sDefaultGrayProfile`,
/// `-sDefaultRGBProfile`,
/// `-sDefaultCMYKProfile`, `-sOutputICCProfile`; the missing ones are the built-in bytes (as
/// `gs::raster::profiles`), without keys — `ifpdf_color::Profiles::builtin()`. The path is as in the
/// line, from the current directory.
pub fn profiles(switches: &[Switch]) -> Result<Arc<ifpdf_color::Profiles>, CliError> {
    let given = PROFILES.map(|name| read(switches, name));
    if given.iter().all(|g| matches!(g, Ok(None))) {
        return Ok(ifpdf_color::Profiles::builtin());
    }
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let [gray, rgb, cmyk, output] = given;
    Ok(Arc::new(ifpdf_color::Profiles::new(
        gray?.unwrap_or_else(|| Arc::from(b.gray)),
        rgb?.unwrap_or_else(|| Arc::from(b.rgb)),
        cmyk?.unwrap_or_else(|| Arc::from(b.cmyk)),
        output?.unwrap_or_else(|| Arc::from(b.output)),
    )))
}

/// `-dPreserveSeparation=false`, `-dPreserveDeviceN=false` (S1-52 «П1д–П3», decision 7;
/// ruling 5b; `measurements.md`, «Step 0.4»): with a conversion strategy the inks step
/// converts spots of the named kinds whose alternate is the Device space of the strategy,
/// as gs does; other spots stay. Without a strategy gs writes spots as DeviceRGB, which the
/// engine does not do: `switch.unsupported`. Values: the last of each key.
fn inks(
    switches: &[Switch],
    colors: Option<&ColorTarget>,
) -> Result<Option<ifpdf_transform::InksScope>, CliError> {
    let off = |name: &str| last(switches, name).filter(|s| s.value == Value::Bool(false));
    let (separation, device_n) = (off("PreserveSeparation"), off("PreserveDeviceN"));
    let Some(switch) = separation.or(device_n) else {
        return Ok(None);
    };
    if colors.is_none() {
        return Err(CliError::new(
            "switch.unsupported",
            format!(
                "{}: without -sColorConversionStrategy gs writes spots as DeviceRGB: not \
                 supported",
                switch.raw
            ),
        ));
    }
    let mut scope = ifpdf_transform::InksScope::default();
    scope.separation = separation.is_some();
    scope.device_n = device_n.is_some();
    scope.cmyk_alternate_only = true;
    Ok(Some(scope))
}

/// The colour conversion of the gs mode (brief S1-72 P4, items 2–3; 'Junction with S1-47' of S1-52,
/// item 8): the model is the last value of `-sColorConversionStrategy` (`CMYK`, `Gray`, `RGB`),
/// otherwise there is no conversion — `None`. Up to [`ColorTarget`] — the refusals of keys on
/// conversion (`switch.unsupported`, code 1) and the check of the space of `-sDefault*Profile`
/// (`profile.space`); the space of `-sOutputICCProfile` is checked by `run`
/// (`transform.destination`). The values are the last keys before the first input, as for
/// [`profiles`] and [`black`].
pub fn colors(switches: &[Switch]) -> Result<Option<ColorTarget>, CliError> {
    let (model, strategy) =
        match last(switches, "ColorConversionStrategy").and_then(|s| s.value.text()) {
            Some("CMYK") => (Model::Cmyk, "CMYK"),
            Some("Gray") => (Model::Gray, "Gray"),
            Some("RGB") => (Model::Rgb, "RGB"),
            _ => return Ok(None),
        };
    for switch in switches {
        if let Some(reason) = refused_with_conversion(switches, switch) {
            return Err(CliError::new(
                "switch.unsupported",
                format!(
                    "{}: with -sColorConversionStrategy={strategy}: {reason}",
                    switch.raw
                ),
            ));
        }
    }
    // Файл и `acsp` проверяет `gs::exec::run`, пространство на `pdfwrite` — нет: чужое
    // сделало бы источник другого N молча (как у [`black`]).
    for switch in switches
        .iter()
        .filter(|s| PROFILES[..3].contains(&s.name.as_str()))
    {
        if let Some(path) = switch.value.text() {
            exec::profile(&switch.name, &switch.raw, path, Kind::Cmyk)?;
        }
    }
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let or = |name: &str, bytes: &[u8]| -> Result<Arc<[u8]>, CliError> {
        Ok(read(switches, name)?.unwrap_or_else(|| Arc::from(bytes)))
    };
    let destination = or(
        "OutputICCProfile",
        match model {
            Model::Gray => b.gray,
            Model::Rgb => b.rgb,
            // `=CMYK` (S1-52 «П1д–П3», decision 7): the output profile, S1-47 Р5.
            Model::Cmyk => b.output,
        },
    )?;
    let sources = Sources::new(
        or("DefaultGrayProfile", b.gray)?,
        or("DefaultRGBProfile", b.rgb)?,
        or("DefaultCMYKProfile", b.cmyk)?,
    );
    let value = |name: &str| last(switches, name).map(|s| &s.value);
    let mut target = ColorTarget::new(destination, sources);
    target.model = model;
    target.override_embedded = value("OverrideICC") == Some(&Value::Bool(true));
    target.intent = match value("RenderIntent").and_then(Value::int) {
        Some(0) => Some(Intent::Perceptual),
        Some(1) => Some(Intent::RelativeColorimetric),
        Some(2) => Some(Intent::Saturation),
        Some(3) => Some(Intent::AbsoluteColorimetric),
        _ => None,
    };
    target.bpc = value("BlackPtComp").and_then(Value::int) != Some(0);
    // `-dKPreserve` (brief S1-54-Ch3b, decision 8): at `=CMYK` the last value 1 or 2 is the
    // lcms mode of every converted kind (gs `pdfwrite` keeps K in fills, images, shadings
    // and spot alternates alike, `docs/tasks/S1-54-Ch3b/measurements.md`, «measure
    // kp_pdfwrite»); 0, `=Gray` and `=RGB`: no action. The modes act at the perceptual,
    // relative colorimetric and saturation intents only (S1-54 T13), so with
    // `-dRenderIntent=3` the output is as without the key, as gs's.
    if model == Model::Cmyk {
        target.keep_black.cmyk = match value("KPreserve").and_then(Value::int) {
            Some(1) => KeepCmyk::LcmsKOnly,
            Some(2) => KeepCmyk::LcmsKPlane,
            _ => KeepCmyk::Off,
        };
    }
    target.blend = Some(
        if value("BlendConversionStrategy").and_then(Value::text) == Some("None") {
            Blend::Keep
        } else {
            Blend::Replace
        },
    );
    // Р7: при сером и RGB поле без действия.
    target.overprint = Overprint::Gs;
    target.output_intent = Some(OutputIntentRule::Drop);
    target.image_encode = Some(ImageEncode::Flate);
    // В2: записи аннотаций не трогаются, как gs 10.08.0.
    target.annotation_colors = false;
    // Р10: опознанные заявки CLI снимает до правок (`guard::converted`), неопознанные —
    // отказ `run`.
    target.claims_guarded = true;
    Ok(Some(target))
}

/// Причина отказа ключа `switch` при переводе (бриф S1-72 П4, п. 3; S1-52 «П1д–П3»,
/// decision 7: all three models, the caller names the strategy before the text); `None` —
/// ключ не отказ. `-dUseFastColor` — по последнему значению. `-dKPreserve` is not refused
/// here: at `=CMYK` [`colors`] maps it to the lcms modes (brief S1-54-Ch3b, decision 8).
fn refused_with_conversion(switches: &[Switch], switch: &Switch) -> Option<&'static str> {
    let name = switch.name.as_str();
    let is_last = || last(switches, name).is_some_and(|s| std::ptr::eq(s, switch));
    if name == "UseFastColor" && is_last() && switch.value == Value::Bool(true) {
        Some("conversion only through ICC profiles, not supported")
    } else if COLOUR_QUEUE.contains(&name) {
        Some(QUEUE_WITH_CONVERSION)
    } else if name == "ICCProfilesDir" {
        Some(
            "gs looks up profile names and defaults in this folder, the engine reads profile \
             paths from the current folder: not supported",
        )
    } else {
        None
    }
}

/// Код `ifpdf-transform` как `&'static str`: константа [`code`] при совпадении, иначе
/// утечка строки (процесс завершается после записи или ошибки).
fn static_code(c: &str) -> &'static str {
    const CODES: [&str; 10] = [
        code::NOT_READY,
        code::CONTEXT,
        code::DESTINATION,
        code::INTENT_MISMATCH,
        code::GROUP_SPACE,
        code::IMAGE_ENCODE,
        code::MATTE,
        code::COLOR_KEY,
        code::BLACK_THRESHOLD,
        code::LIMIT,
    ];
    CODES
        .iter()
        .copied()
        .find(|k| *k == c)
        .unwrap_or_else(|| Box::leak(c.to_owned().into_boxed_str()))
}

/// Font embedding (brief S1-58 P3, R1–R7) is the last edit before the write: after
/// `apply` and the steps of the neighbouring tasks. The result is the `Warning:` lines of the
/// document in the order of R6;
/// the equal lines of different documents of the run are merged by `document`.
///
/// It is turned on by `-dEmbedAllFonts` (any value) and `-dEmbedSubstituteFonts=true`; the last
/// `-dEmbedSubstituteFonts=false` cancels both in any order (R1, measurement §5). The gs mode
/// (R2): 14 standard fonts — `never`, a non-embeddable one stays non-embedded with a line.
pub fn embed(doc: &mut Document, plan: &Plan, label: &str) -> Result<Vec<String>, CliError> {
    let last = |name: &str| plan.switches.iter().rev().find(|s| s.name == name);
    let substitute = last("EmbedSubstituteFonts");
    let all = last("EmbedAllFonts");
    let on = match substitute.map(|s| &s.value) {
        Some(Value::Bool(false)) => false,
        Some(_) => true,
        None => all.is_some(),
    };
    if !on {
        return Ok(Vec::new());
    }
    let order = Embed::new(
        embed::STANDARD_14.iter().map(|n| n.to_vec()).collect(),
        Unavailable::Keep,
    );
    let prepared = embed::prepare(doc, &order, &embed::Limits::default())
        .map_err(|e| CliError::new(e.code, format!("{label}: {}", e.text)))?;
    let report = prepared.report();
    let mut lines = report_lines(doc, report, label);
    if report.embedded.is_empty() {
        return Ok(lines);
    }
    if all.is_some_and(|s| s.value == Value::Bool(false)) {
        lines.push(EMBED_ALL_FALSE.to_owned());
    }
    // `-dSubsetFonts=false` при встраивании — «не применяется» (Р4): пишется подмножество.
    if let Some(subset) = last("SubsetFonts").filter(|s| s.value == Value::Bool(false)) {
        let hint = match keys::find(subset) {
            keys::Found::Row(key) => key.hint,
            keys::Found::Value | keys::Found::Absent => "",
        };
        if plan.strict {
            return Err(CliError::new(
                "switch.ignored",
                format!("{}: not applied ({hint}; -d{PREFIX}Strict)", subset.raw),
            ));
        }
        lines.push(format!("Warning: switch.ignored: {}", subset.raw));
    }
    doc.batch(|b| prepared.apply(b)).map_err(|e| {
        let code = if e.kind == ErrorKind::Limit {
            embed::LIMIT
        } else {
            embed::PDF
        };
        CliError::new(code, format!("{label}: {e}"))
    })?;
    // `FontFile2` — PDF 1.1, `ToUnicode` — PDF 1.2 (ISO 32000-2, табл. 120, 109; Р5).
    doc.require_version(Version { major: 1, minor: 2 });
    Ok(lines)
}

/// Строка Р6 при последнем `-dEmbedAllFonts=false`.
const EMBED_ALL_FALSE: &str = "Warning: pdfwrite.embed_all_fonts: -dEmbedAllFonts=false: on PDF \
     input substitutes are embedded as with true, as gs does; -dEmbedSubstituteFonts=false \
     keeps them unembedded";

/// Строки отчёта встраивания (Р6) в порядке строк таблицы; имена встроенных — `/BaseFont`
/// до записи (после неё — с тегом подмножества).
fn report_lines(doc: &Document, report: &Report, label: &str) -> Vec<String> {
    let font = |id: ObjId| base_font(doc, id);
    let mut lines = Vec::new();
    for kept in report.kept.iter().filter(|k| k.reason != Reason::Never) {
        let name = if kept.name.is_empty() {
            "?"
        } else {
            kept.name.as_str()
        };
        let reason = match &kept.reason {
            Reason::Subset(text) | Reason::Refusal(text) => {
                format!("{}: {text}", kept.reason.code())
            }
            other => other.code().to_owned(),
        };
        lines.push(format!(
            "Warning: {}: {label}: font {name}: not embedded ({reason})",
            embed::UNAVAILABLE
        ));
    }
    for e in report.embedded.iter().filter(|e| e.symbolic) {
        lines.push(format!(
            "Warning: transform.embed_symbolic: {label}: font {}: symbolic font embedded with \
             a Latin substitute",
            font(e.font)
        ));
    }
    for &id in &report.acroform {
        lines.push(format!(
            "Warning: transform.embed_acroform: {label}: font {}: also used by /AcroForm /DR",
            font(id)
        ));
    }
    for (id, codes) in &report.notdef {
        let hex: String = codes.iter().map(|c| format!("{c:02X}")).collect();
        lines.push(format!(
            "Warning: transform.embed_notdef: {label}: font {}: codes drawn as .notdef: <{hex}>",
            font(*id)
        ));
    }
    lines
}

/// `/BaseFont` словаря шрифта для текста: печатные ASCII, кроме `#`, — как есть, прочие
/// байты — `#xx` (как `Kept::name`); нет имени — `?`.
fn base_font(doc: &Document, id: ObjId) -> String {
    let parsed = doc.get(id).ok().flatten();
    let dict = parsed.as_deref().and_then(|p| match &p.body {
        Body::Object(o) => o.as_dict(),
        Body::Stream(s) => Some(&s.dict),
    });
    let Some(name) = dict
        .and_then(|d| d.get(b"BaseFont"))
        .and_then(Object::as_name)
    else {
        return "?".to_owned();
    };
    name.iter()
        .map(|&b| {
            if b.is_ascii_graphic() && b != b'#' {
                char::from(b).to_string()
            } else {
                format!("#{b:02x}")
            }
        })
        .collect()
}

/// PDF/A switches of a run (brief S1-86, C1, C3, C4).
#[derive(Debug, PartialEq)]
pub struct PdfaKeys {
    /// Level b of the part `-dPDFA` names.
    pub part: &'static ifpdf_conform::Part,
    pub policy: ifpdf_pdfa::Policy,
    /// `Warning: pdfa.policy: …` for a policy other than 0, 1, 2.
    pub warning: Option<String>,
    /// The layout `ifpdf_pdfa::write_with` gets for parts 2 and 3.
    pub layout: ifpdf_model::Layout,
}

/// Code of the warning on an unrecognised `-dPDFACompatibilityPolicy`.
pub const PDFA_POLICY: &str = "pdfa.policy";

/// `-dPDFA` and `-dPDFACompatibilityPolicy` (the last value of each before the first
/// input): `None` — no PDF/A (no switch, or `-dPDFA=0`). C1: `-dPDFA`, `=true`, `=false`
/// and `=1` — part 1, `=2`, `=3` — parts 2 and 3, level b (C2); other values are refused
/// by the key table. C3: policy 0 or none — `Keep`, 1 — `Remove`, 2 — `Fail`, any other
/// integer — `Keep` with a warning, as gs.
pub fn pdfa_keys(switches: &[Switch]) -> Option<PdfaKeys> {
    let last = |name: &str| switches.iter().rev().find(|s| s.name == name);
    let part = match &last("PDFA")?.value {
        Value::Bool(_) | Value::Int(1) => &ifpdf_pdfa::A1B,
        Value::Int(2) => &ifpdf_pdfa::A2B,
        Value::Int(3) => &ifpdf_pdfa::A3B,
        _ => return None,
    };
    let (policy, warning) = policy(switches);
    Some(PdfaKeys {
        part,
        policy,
        warning,
        layout: super::layout(switches),
    })
}

/// The last `-dPDFACompatibilityPolicy` by C3: 0 or none — `Keep`, 1 — `Remove`, 2 — `Fail`,
/// any other integer — `Keep` with the `pdfa.policy` warning, as gs.
fn policy(switches: &[Switch]) -> (ifpdf_pdfa::Policy, Option<String>) {
    let last = switches
        .iter()
        .rev()
        .find(|s| s.name == "PDFACompatibilityPolicy");
    match last.and_then(|s| s.value.int()) {
        None | Some(0) => (ifpdf_pdfa::Policy::Keep, None),
        Some(1) => (ifpdf_pdfa::Policy::Remove, None),
        Some(2) => (ifpdf_pdfa::Policy::Fail, None),
        Some(n) => (
            ifpdf_pdfa::Policy::Keep,
            Some(format!(
                "Warning: {PDFA_POLICY}: unrecognised -dPDFACompatibilityPolicy={n}: policy 0"
            )),
        ),
    }
}

/// `-dPDFX` and its policy (brief S1-88, C1): `None` — no PDF/X (no switch, or
/// `-dPDFX=0`). Bare, `true`, `false`, `2`, `3` → `X3`; `1` → `X1`; `4` → `X4`; the policy
/// by the mapping of [`pdfa_keys`].
pub struct PdfxKeys {
    pub mode: ifpdf_pdfx::Mode,
    pub policy: ifpdf_pdfx::Policy,
    /// `Warning: pdfa.policy: …` for a policy other than 0, 1, 2 (C3).
    pub warning: Option<String>,
}

/// [`PdfxKeys`] of the switches (the last value of each).
pub fn pdfx_keys(switches: &[Switch]) -> Option<PdfxKeys> {
    let last = |name: &str| switches.iter().rev().find(|s| s.name == name);
    let mode = match &last("PDFX")?.value {
        Value::Bool(_) | Value::Int(2) | Value::Int(3) => ifpdf_pdfx::Mode::X3,
        Value::Int(1) => ifpdf_pdfx::Mode::X1,
        Value::Int(4) => ifpdf_pdfx::Mode::X4,
        _ => return None,
    };
    let (policy, warning) = policy(switches);
    let policy = match policy {
        ifpdf_pdfa::Policy::Keep => ifpdf_pdfx::Policy::Keep,
        ifpdf_pdfa::Policy::Remove => ifpdf_pdfx::Policy::Remove,
        ifpdf_pdfa::Policy::Fail => ifpdf_pdfx::Policy::Fail,
    };
    Some(PdfxKeys {
        mode,
        policy,
        warning,
    })
}

/// The `fonts` of the PDF/X target: as [`pdfa_fonts`] (S1-86 C4) by the policy.
pub fn pdfx_fonts(switches: &[Switch], policy: ifpdf_pdfx::Policy) -> Option<Embed> {
    let policy = match policy {
        ifpdf_pdfx::Policy::Keep => ifpdf_pdfa::Policy::Keep,
        ifpdf_pdfx::Policy::Remove => ifpdf_pdfa::Policy::Remove,
        ifpdf_pdfx::Policy::Fail => ifpdf_pdfa::Policy::Fail,
    };
    pdfa_fonts(switches, policy)
}

/// The `fonts` of the PDF/A target (C4): the order of [`embed`] for every font, the base
/// 14 included (PDF/A requires embedding, ISO 19005-2 6.2.11.4.1); an unavailable program
/// stays under `Keep` and refuses under `Remove` and `Fail`. `None` only when the last
/// `-dEmbedSubstituteFonts` is false, the rule of [`embed`].
pub fn pdfa_fonts(switches: &[Switch], policy: ifpdf_pdfa::Policy) -> Option<Embed> {
    let off = switches
        .iter()
        .rev()
        .find(|s| s.name == "EmbedSubstituteFonts")
        .is_some_and(|s| s.value == Value::Bool(false));
    if off {
        return None;
    }
    let unavailable = match policy {
        ifpdf_pdfa::Policy::Keep => Unavailable::Keep,
        ifpdf_pdfa::Policy::Remove | ifpdf_pdfa::Policy::Fail => Unavailable::Fail,
    };
    Some(Embed::new(Vec::new(), unavailable))
}

/// Decoding budget of an output intent profile, as `ifpdf-info` (64 MiB).
const PDFA_PROFILE_BUDGET: usize = 64 << 20;

const SGREY: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");
const SRGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");

/// The `flatten` of a part 1 target (C4): when the catalog has a `GTS_PDFA1` intent whose
/// profile is CMYK (ICC header bytes 16–19), flattening to that profile at `-r` or 720
/// dpi (ifpdf-flatten T3), the built-in sGrey and sRGB as sources; else `None`.
pub fn pdfa_flatten(
    doc: &Document,
    plan: &Plan,
    label: &str,
) -> Result<Option<ifpdf_flatten::Flatten>, CliError> {
    flatten_by(doc, plan, label, Some(b"GTS_PDFA1"), None)
}

/// The `flatten` of `-dPDFX` and of a lowering below PDF 1.4 (brief S1-88, D9): the CMYK
/// profile of the `GTS_PDFX` intent (`pdfx`), else of the first output intent with a CMYK
/// profile (no `-dPDFX`), else `strategy` (the `-sColorConversionStrategy=CMYK` destination);
/// none: `None`, and the lowering refuses where it must flatten.
pub fn version_flatten(
    doc: &Document,
    plan: &Plan,
    label: &str,
    pdfx: bool,
    strategy: Option<Arc<[u8]>>,
) -> Result<Option<ifpdf_flatten::Flatten>, CliError> {
    let subtype: Option<&[u8]> = if pdfx { Some(b"GTS_PDFX") } else { None };
    flatten_by(doc, plan, label, subtype, strategy)
}

/// Flattening to the CMYK profile of the first output intent with `subtype` (any subtype:
/// `None`) whose profile is CMYK, else to `fallback`.
fn flatten_by(
    doc: &Document,
    plan: &Plan,
    label: &str,
    subtype: Option<&[u8]>,
    fallback: Option<Arc<[u8]>>,
) -> Result<Option<ifpdf_flatten::Flatten>, CliError> {
    let at =
        |e: ifpdf_model::Error| CliError::new(e.kind.code(), format!("{label}: {}", e.message));
    let intents = doc.output_intents().map_err(at)?.value;
    let mut found = None;
    for intent in &intents {
        let wanted = subtype.is_none_or(|want| {
            intent
                .subtype
                .as_ref()
                .is_some_and(|s| s.as_bytes() == want)
        });
        let Some(id) = intent.profile.filter(|_| wanted) else {
            continue;
        };
        if let Some(bytes) = cmyk_profile(doc, id, label)? {
            found = Some(Arc::<[u8]>::from(bytes));
            break;
        }
    }
    let Some(output) = found.or(fallback) else {
        return Ok(None);
    };
    let dpi = plan.resolution.map_or(720, |[x, _]| {
        x.round().clamp(1.0, f64::from(u32::MAX)) as u32
    });
    Ok(Some(ifpdf_flatten::Flatten {
        dpi,
        color: ifpdf_flatten::Color {
            gray: Arc::from(SGREY),
            rgb: Arc::from(SRGB),
            output,
        },
        annotations: ifpdf_flatten::Annotations::Keep,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 8,
    }))
}

/// The bytes of the profile stream `id` when it is a CMYK profile.
fn cmyk_profile(doc: &Document, id: ObjId, label: &str) -> Result<Option<Vec<u8>>, CliError> {
    let at =
        |e: ifpdf_model::Error| CliError::new(e.kind.code(), format!("{label}: {}", e.message));
    let Some(value) = doc.value(id).map_err(at)? else {
        return Ok(None);
    };
    let Some(stream) = value.stream() else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(PDFA_PROFILE_BUDGET);
    doc.decode(stream, PDFA_PROFILE_BUDGET, &mut work, |block| {
        bytes.extend_from_slice(block)
    })
    .map_err(at)?;
    if bytes.get(16..20) != Some(b"CMYK".as_slice()) {
        return Ok(None);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gs::parse::{Item, parse};

    fn switches(line: &str) -> Vec<Switch> {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        parse(&args, &mut |_| Err(String::new()))
            .expect("switches")
            .into_iter()
            .filter_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    /// E7: `-dPDFA` forms → part or off; policy integers → `Policy` and the `pdfa.policy`
    /// warning for 3 and −1, the same under `-dPDFX`; `-dPDFA=2 -dWriteXRefStm=false` → the
    /// classic layout. Catches
    /// bare `-dPDFA` taken as an error or as part 2, policy 3 refused, the layout switch
    /// dropped under `-dPDFA`.
    #[test]
    fn pdfa_switch_mapping() {
        let part = |line: &str| pdfa_keys(&switches(line)).map(|k| k.part.name);
        assert_eq!(part("-dPDFA"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=true"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=false"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=1"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=2"), Some(ifpdf_pdfa::A2B.name));
        assert_eq!(part("-dPDFA=3"), Some(ifpdf_pdfa::A3B.name));
        assert_eq!(part("-dPDFA=0"), None);
        assert_eq!(part("-dPDFA=2 -dPDFA=0"), None);
        assert_eq!(part(""), None);
        let policy = |line: &str| {
            let keys = pdfa_keys(&switches(&format!("-dPDFA=2 {line}"))).expect("keys");
            (keys.policy, keys.warning)
        };
        use ifpdf_pdfa::Policy::{Fail, Keep, Remove};
        assert_eq!(policy(""), (Keep, None));
        assert_eq!(policy("-dPDFACompatibilityPolicy=0"), (Keep, None));
        assert_eq!(policy("-dPDFACompatibilityPolicy=1"), (Remove, None));
        assert_eq!(policy("-dPDFACompatibilityPolicy=2"), (Fail, None));
        for n in [3, -1] {
            assert_eq!(
                policy(&format!("-dPDFACompatibilityPolicy={n}")),
                (
                    Keep,
                    Some(format!(
                        "Warning: pdfa.policy: unrecognised -dPDFACompatibilityPolicy={n}: policy 0"
                    ))
                )
            );
        }
        // C1: `-dPDFX` takes the same mapping, the warning included.
        let pdfx = pdfx_keys(&switches("-dPDFX=4 -dPDFACompatibilityPolicy=7")).expect("keys");
        assert_eq!(
            (pdfx.policy, pdfx.warning),
            (
                ifpdf_pdfx::Policy::Keep,
                policy("-dPDFACompatibilityPolicy=7").1
            )
        );
        let layout = |line: &str| pdfa_keys(&switches(line)).map(|k| k.layout);
        assert_eq!(
            layout("-dPDFA=2 -dWriteXRefStm=false"),
            Some(ifpdf_model::Layout::Classic)
        );
        assert_eq!(layout("-dPDFA=2"), Some(ifpdf_model::Layout::Auto));
    }
}
