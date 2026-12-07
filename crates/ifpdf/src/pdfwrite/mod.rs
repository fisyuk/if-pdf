//! `pdfwrite` (brief S1-47, R8): the pipeline.
//!
//! 1. All inputs are opened and checked (R7, `gs::exec`).
//! 2. Each input has the pages by its input keys.
//! 3. The output document and the base keys: the first input — an edit of its document
//!    (`remove_pages`), the following — a transfer of pages (`Transfer::pages`); `-dUse<Box>Box`,
//!    `-dNoUserUnit` — an edit of the input pages before the assembly.
//! 4. `plan::apply` ('Junction with S1-52'; `plan::check` is earlier, when parsing the keys): the
//!    steps
//!    of the transformations, among them `-dNoOutputFonts` — text to outlines (S1-55); then
//!    `plan::embed` — font embedding, the last edit before the write (S1-58 P3).
//! 5. The edits of definition files (`gs::pdfmark`, brief S1-86, C5), in command-line
//!    order.
//! 6. A full write through the claim guard (`guard`, S1-53 P2v) → a file, a file per page
//!    (`%d`) or stdout. The guard starts on the document of the first part right after
//!    opening, before the base keys (step 3). With `-dPDFA` (S1-86, C4) `ifpdf_pdfa::convert`
//!    and `ifpdf_pdfa::write_with` write instead of the guard.
//!
//! Without keys — a copy of the selected pages (C-3). The unreachable is not written — path (A):
//! if the output has fewer pages than the input, or the output is a merge, the write is with
//! `strip_unreachable`, links to deleted pages are `null` (`links`). For the second and
//! following inputs of a merge the named destinations of the links are made explicit before the
//! transfer
//! (`dests`); their outline is not transferred (`Warning: pdfwrite.outline_dropped`).

mod dests;
pub mod guard;
pub mod keys;
mod links;
pub mod plan;

use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;

use ifpdf_model::{
    BoxKind, Bytes, Corners, Document, Layout, Limits, ObjId, Rect, SaveOptions, Transfer, Version,
    Warning,
};

use ifpdf_content::edit::annots::{Annotations, GsKeys, Types};

use crate::CliError;
use crate::gs::boxes;
use crate::gs::exec::{Opened, Report, repair_code, repair_set};
use crate::gs::output::Output;
use crate::gs::parse::Switch;
use crate::gs::pdfmark::{self, Definition};
use crate::gs::plan::{InputKeys, Plan};
use guard::{Starts, Watch};
use keys::State;

/// Часть выхода: вход, его ключи и выбранные страницы.
struct Piece<'a> {
    /// Номер входа в плане: строки починки (S1-61 П4).
    index: usize,
    label: &'a str,
    bytes: &'a Bytes,
    keys: &'a InputKeys,
    pages: Vec<u32>,
}

fn model(label: &str, e: ifpdf_model::Error) -> CliError {
    CliError::new(e.kind.code(), format!("{label}: {}", e.message))
}

/// Предупреждения в отчёт; коды починки — только строкой конца (`exec`, S1-61 П4).
fn warn<'w>(report: &mut Report, label: &str, warnings: impl IntoIterator<Item = &'w Warning>) {
    for w in warnings.into_iter().filter(|w| !repair_code(w.code)) {
        report
            .warnings
            .push(format!("Warning: {}: {label}: {}", w.code, w.text));
    }
}

/// Execute `pdfwrite` by the plan: the inputs are already opened and checked.
pub fn run(plan: &Plan, opened: &[Opened], report: &mut Report) -> Result<(), CliError> {
    let pieces: Vec<Piece<'_>> = plan
        .inputs
        .iter()
        .zip(opened)
        .enumerate()
        .filter(|(_, (_, o))| o.doc.is_some() && !o.pages.is_empty())
        .map(|(index, (source, o))| Piece {
            index,
            label: &o.label,
            bytes: &o.bytes,
            keys: &source.keys,
            pages: o.pages.clone(),
        })
        .collect();
    if pieces.is_empty() {
        return Err(CliError::new("pages.none", "no pages selected"));
    }
    // Строки хода — как gs (Р8): на вход.
    for piece in &pieces {
        let (first, last) = (piece.pages[0], piece.pages[piece.pages.len() - 1]);
        report
            .progress
            .push(format!("Processing pages {first} through {last}."));
        for p in &piece.pages {
            report.progress.push(format!("Page {p}"));
        }
    }
    let output = plan
        .output
        .as_ref()
        .ok_or_else(|| CliError::new("output.none", "pdfwrite needs an output file"))?;
    // T312: the two conversions disagree on the version and the definition file.
    let named = |name: &str| plan.switches.iter().any(|s| s.name == name);
    if named("PDFA") && named("PDFX") {
        return Err(CliError::new(
            "switch.unsupported",
            "-dPDFA and -dPDFX together: give one of -dPDFA, -dPDFX",
        ));
    }
    // C3: an unrecognised policy is named once per run.
    let warning = plan::pdfa_keys(&plan.switches)
        .and_then(|k| k.warning)
        .or_else(|| plan::pdfx_keys(&plan.switches).and_then(|k| k.warning));
    if let Some(warning) = warning {
        report.warnings.push(warning);
    }
    // Definition files by input number (C5): their edits go into every output document.
    let definitions: Vec<(usize, &Definition)> = opened
        .iter()
        .enumerate()
        .filter_map(|(index, o)| o.definition.as_ref().map(|run| (index, &run.definition)))
        .collect();
    let mut written = Vec::new();
    let result = emit(plan, output, &pieces, &definitions, report, &mut written);
    if result.is_err() {
        // Р10: файлы, записанные этим запуском, удаляются.
        for path in &written {
            let _ = std::fs::remove_file(path);
        }
    }
    result
}

/// Собрать и записать выход: один файл, файл на страницу или stdout.
fn emit(
    plan: &Plan,
    output: &Output,
    pieces: &[Piece<'_>],
    definitions: &[(usize, &Definition)],
    report: &mut Report,
    written: &mut Vec<PathBuf>,
) -> Result<(), CliError> {
    match output {
        Output::Stdout => {
            report.data = document(plan, pieces, definitions, report, &mut Starts::default())?;
        }
        Output::File(template) if template.number.is_none() => {
            let bytes = document(plan, pieces, definitions, report, &mut Starts::default())?;
            put(&template.name(1), &bytes, written)?;
        }
        Output::File(template) => {
            // `%d`: файл на страницу, номера сквозные по входам (замер П2, шаг 0). The guard
            // checks each input once (S1-53 diff review DD7).
            let mut starts = Starts::default();
            let mut n = 0u32;
            for piece in pieces {
                for &page in &piece.pages {
                    n += 1;
                    let one = Piece {
                        pages: vec![page],
                        ..*piece
                    };
                    let one = std::slice::from_ref(&one);
                    let bytes = document(plan, one, definitions, report, &mut starts)?;
                    put(&template.name(n), &bytes, written)?;
                }
            }
        }
    }
    Ok(())
}

/// Записать файл; созданный — в список записанных этим запуском.
fn put(path: &str, bytes: &[u8], written: &mut Vec<PathBuf>) -> Result<(), CliError> {
    let fail = |e: std::io::Error| CliError::new("output.write", format!("{path}: {e}"));
    let mut file = std::fs::File::create(path).map_err(fail)?;
    written.push(PathBuf::from(path));
    file.write_all(bytes).map_err(fail)?;
    Ok(())
}

/// Документ выхода из частей: сборка, версия, `plan::apply`, встраивание шрифтов, запись
/// (шаги 3–5).
fn document(
    plan: &Plan,
    pieces: &[Piece<'_>],
    definitions: &[(usize, &Definition)],
    report: &mut Report,
    starts: &mut Starts,
) -> Result<Vec<u8>, CliError> {
    let annotations = annotations(plan, pieces)?;
    // Перевод цвета (S1-72 П4): отказы ключей и пространство профилей — до сборки, на
    // отказе документ не правится.
    let colors = plan::colors(&plan.switches)?;
    // Р8: виджеты частей со второй перенос теряет, а gs их виды впечатывает.
    let stamping = annotations
        .as_ref()
        .filter(|(a, _)| a.stamp != Types::None)
        .map(|(_, raw)| *raw);
    let (mut doc, strip, watch) = build(pieces, stamping, colors.is_some(), report, starts)?;
    let label = pieces[0].label;
    let saved = save(
        plan,
        &mut doc,
        Edits {
            strip,
            watch,
            annotations: annotations.as_ref().map(|(a, _)| a),
            colors,
            definitions,
            first: pieces[0].index,
        },
        label,
    );
    // Документ выхода — документ первой части: его починка — после записи (S1-61 П4).
    report
        .repairs
        .push((pieces[0].index, doc.repair_warnings()));
    let (steps, saved, lines, dropped) = saved?;
    // Порядок строк: предупреждения шагов `plan::apply`, строки встраивания, предупреждения
    // записи, строки `conform.dropped`.
    report.warnings.extend(steps);
    // Строки встраивания (S1-58 П3, Р3): одна и та же — раз за запуск (`%d`).
    once(report, lines);
    warn(report, label, &saved.warnings);
    // Строки `conform.dropped` — последними, тоже раз за запуск (П2в, п. 6).
    once(report, dropped);
    Ok(saved.bytes.to_vec())
}

/// Строки в отчёт; одна и та же — раз за запуск.
fn once(report: &mut Report, lines: Vec<String>) {
    for line in lines {
        if !report.warnings.contains(&line) {
            report.warnings.push(line);
        }
    }
}

/// Итог `save`: предупреждения шагов `plan::apply`, запись, строки встраивания, строки
/// `conform.dropped`.
type Written = (Vec<String>, ifpdf_model::Saved, Vec<String>, Vec<String>);

/// What [`save`] does to the assembled document.
struct Edits<'a> {
    strip: bool,
    watch: Watch,
    annotations: Option<&'a Annotations>,
    colors: Option<ifpdf_transform::ColorTarget>,
    definitions: &'a [(usize, &'a Definition)],
    /// Input number of the first piece: its Info is the output's (C5, applying).
    first: usize,
}

/// The version, `plan::apply`, font embedding (S1-58 P3), the definition edits (S1-86,
/// C5) and the write of the output document through the guard or, with `-dPDFA`, by
/// `ifpdf_pdfa` (C4); the result is the warnings of the `plan::apply` steps, the write, the
/// embedding lines (with the PDF/A lines after them) and the `conform.dropped` lines.
fn save(
    plan: &Plan,
    doc: &mut Document,
    edits: Edits<'_>,
    label: &str,
) -> Result<Written, CliError> {
    let Edits {
        strip,
        watch,
        annotations,
        colors,
        definitions,
        first,
    } = edits;
    version(doc, &plan.switches)?;
    // The `-sColorConversionStrategy=CMYK` destination: the last flattening profile (D9).
    let strategy = colors
        .as_ref()
        .filter(|c| c.model == ifpdf_transform::Model::Cmyk)
        .map(|c| c.destination.clone());
    let steps = plan::apply(doc, &plan.switches, annotations, colors, label)?;
    let mut lines = plan::embed(doc, plan, label)?;
    // After `plan::apply`: colour conversion drops output intents (C4).
    for (index, definition) in definitions {
        pdfmark::apply(doc, definition, *index > first).map_err(|e| model(label, e))?;
    }
    if let Some(keys) = plan::pdfx_keys(&plan.switches) {
        let saved = pdfx(plan, doc, &keys, strategy, label, &mut lines)?;
        return Ok((steps.warnings, saved, lines, Vec::new()));
    }
    // `-dPDFX` off: a level below the document lowers it, under `-dPDFA` too.
    change_version(doc, plan, strategy, label, &mut lines)?;
    if let Some(keys) = plan::pdfa_keys(&plan.switches) {
        let saved = pdfa(plan, doc, &keys, label, &mut lines)?;
        return Ok((steps.warnings, saved, lines, Vec::new()));
    }
    let options = SaveOptions {
        layout: layout(&plan.switches),
        // Снятые и впечатанные аннотации, `/AcroForm` — недостижимое (S1-57 Т11, Р9).
        strip_unreachable: strip || steps.strip,
        ..SaveOptions::default()
    };
    // Сторож заявок (S1-53 П2в) видит документ после шага аннотаций (S1-57 Д7).
    let (saved, dropped) = guard::save(watch, doc, &options, label)?;
    Ok((steps.warnings, saved, lines, dropped))
}

/// Conversion to PDF/A and its write (brief S1-86, C4): the target by the switches, no
/// output intent or device defaults of its own (the definition file edits the catalog, as
/// gs), no date (principle 5). The warnings of `convert` go into `lines` as
/// `Warning: <code>: <label>: <text>`; a `pdfa.*` error is exit 1.
fn pdfa(
    plan: &Plan,
    doc: &mut Document,
    keys: &plan::PdfaKeys,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<ifpdf_model::Saved, CliError> {
    let part1 = keys.part.name.starts_with("PDF/A-1");
    let flatten = if part1 {
        plan::pdfa_flatten(doc, plan, label)?
    } else {
        None
    };
    let target = ifpdf_pdfa::PdfaTarget {
        part: keys.part,
        policy: keys.policy,
        output_intent: None,
        device_defaults: None,
        date: None,
        flatten,
        fonts: plan::pdfa_fonts(&plan.switches, keys.policy),
    };
    let fail = |e: ifpdf_conform::Error| CliError::new(e.code, format!("{label}: {}", e.message));
    let limits = ifpdf_conform::Limits::default();
    let converted = ifpdf_pdfa::convert(doc, &target, &limits).map_err(fail)?;
    for note in &converted.warnings {
        lines.push(format!("Warning: {}: {label}: {}", note.code, note.text));
    }
    let written = ifpdf_pdfa::write_with(doc, &converted, &limits, keys.layout).map_err(fail)?;
    Ok(written.saved)
}

/// An error of `ifpdf-version` as a CLI error with its code.
fn version_error(label: &str, error: ifpdf_version::Error) -> CliError {
    let code = if error.code == ifpdf_version::LAYERS {
        ifpdf_version::LAYERS
    } else {
        ifpdf_version::LOWER
    };
    let page = error
        .page
        .map(|p| format!(" (page {p})"))
        .unwrap_or_default();
    CliError::new(code, format!("{label}: {}{page}", error.text))
}

/// Conversion to PDF/X and its write (brief S1-88, C2): the mode and policy by the switches,
/// the output intent from the definition file, the date of the guard, if any (principle 5), the
/// title `Untitled` under `X4`, no `/Trapped` of the engine's own. Warnings go into `lines`;
/// a `pdfx.*` or `version.*` error is exit 1.
fn pdfx(
    plan: &Plan,
    doc: &mut Document,
    keys: &plan::PdfxKeys,
    strategy: Option<std::sync::Arc<[u8]>>,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<ifpdf_model::Saved, CliError> {
    let fail = |e: ifpdf_conform::Error| CliError::new(e.code, format!("{label}: {}", e.message));
    let x4 = keys.mode == ifpdf_pdfx::Mode::X4;
    let flatten = if x4 {
        None
    } else {
        plan::version_flatten(doc, plan, label, true, strategy)?
    };
    // No usable data date (`conform.date`): no edit date, as the guard then does not start
    // (principle 5); under `X4` R1 then withholds a claim that needs the dates.
    let date = match ifpdf_conform::date::after_data(doc) {
        Ok(date) => Some(date),
        Err(e) if e.code == ifpdf_conform::date::CODE => None,
        Err(e) => return Err(fail(e)),
    };
    let target = ifpdf_pdfx::PdfxTarget {
        mode: keys.mode,
        policy: keys.policy,
        output_intent: None,
        date,
        title: x4.then(|| "Untitled".to_owned()),
        trapped: None,
        fonts: plan::pdfx_fonts(&plan.switches, keys.policy),
        flatten,
    };
    let limits = ifpdf_conform::Limits::default();
    let converted = ifpdf_pdfx::convert(doc, &target, &limits).map_err(fail)?;
    if let Some(lowered) = &converted.lowered {
        for warning in &lowered.warnings {
            lines.push(format!(
                "Warning: {}: {label}: {}",
                warning.code, warning.text
            ));
        }
    }
    for note in &converted.warnings {
        lines.push(format!("Warning: {}: {label}: {}", note.code, note.text));
    }
    let written = ifpdf_pdfx::write(doc, &converted, &limits).map_err(fail)?;
    Ok(written.saved)
}

/// `-dCompatibilityLevel` without `-dPDFX` (brief S1-88, C2): below the document — the
/// lowering of `ifpdf_version` (flattening to the profile of [`plan::version_flatten`]);
/// `2.0` — the header only (`raise_to_2`).
fn change_version(
    doc: &mut Document,
    plan: &Plan,
    strategy: Option<std::sync::Arc<[u8]>>,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<(), CliError> {
    let wanted = match change(&plan.switches, doc.version().max(doc.header()))? {
        Change::Raise => {
            return ifpdf_version::raise_to_2(doc).map_err(|e| version_error(label, e));
        }
        Change::Lower(wanted) => wanted,
        Change::Keep | Change::Require(_) => return Ok(()),
    };
    let flatten = plan::version_flatten(doc, plan, label, false, strategy)?;
    let dpi = flatten.as_ref().map_or(720, |f| f.dpi);
    let order = ifpdf_version::Lower {
        version: wanted,
        flatten,
    };
    let lowered = ifpdf_version::lower(doc, &order, &ifpdf_version::Limits::for_dpi(dpi))
        .map_err(|e| version_error(label, e))?;
    for warning in &lowered.warnings {
        lines.push(format!(
            "Warning: {}: {label}: {}",
            warning.code, warning.text
        ));
    }
    Ok(())
}

/// The version of the last `-dCompatibilityLevel` (the `Version` rows).
fn level(switches: &[Switch]) -> Result<Option<Version>, CliError> {
    let Some(switch) = switches
        .iter()
        .rev()
        .find(|s| keys::state(s) == Some(State::Version))
    else {
        return Ok(None);
    };
    let (major, minor) = keys::level(&switch.value).ok_or_else(|| {
        CliError::new(
            "switch.value",
            format!("{}: a PDF version is expected", switch.raw),
        )
    })?;
    Ok(Some(Version { major, minor }))
}

/// Ключи аннотаций (S1-57 П3, Р5–Р7). Без них в строке — `None`: копия (С-3). Иначе —
/// режим gs по ключам входов частей и `raw` первого ключа аннотаций в строке. Ключ после
/// последнего входа значений не меняет, как у gs (S1-57 `measurements.md` §4 п. 1); у
/// `%d` часть одна — ключи её входа (§4 п. 4). Разные у частей значения — отказ: операция
/// — на весь документ.
fn annotations<'p>(
    plan: &'p Plan,
    pieces: &[Piece<'_>],
) -> Result<Option<(Annotations, &'p str)>, CliError> {
    let Some(first) = plan
        .switches
        .iter()
        .find(|s| ANNOT_KEYS.contains(&s.name.as_str()))
    else {
        return Ok(None);
    };
    let gs = |k: &InputKeys| GsKeys {
        preserve: !k.flatten_annots,
        show: !k.hide_annots,
        printed: !k.screen,
        preserve_types: None,
        show_types: None,
    };
    let keys = gs(pieces[0].keys);
    // Первый различный по порядку `PreserveAnnots`, `ShowAnnots`, `Printed` (Р7).
    let differ =
        |value: fn(&GsKeys) -> bool| pieces.iter().any(|p| value(&gs(p.keys)) != value(&keys));
    let name = if differ(|k| k.preserve) {
        Some("PreserveAnnots")
    } else if differ(|k| k.show) {
        Some("ShowAnnots")
    } else if differ(|k| k.printed) {
        Some("Printed")
    } else {
        None
    };
    if let Some(name) = name {
        return Err(CliError::new(
            "switch.unsupported",
            format!("-d{name}: annotation keys differ between inputs"),
        ));
    }
    Ok(Some((Annotations::gs(&keys), first.raw.as_str())))
}

/// Ключи аннотаций `pdfwrite` (Р5): любой включает операцию.
const ANNOT_KEYS: [&str; 4] = ["PreserveAnnots", "ShowAnnots", "Printed", "ShowAcroForm"];

/// Сборка (шаг 3): первая часть — её документ без прочих страниц, следующие — перенос
/// страниц в его конец. Итог — документ, нужна ли чистка недостижимого (путь (А)) и
/// сторож заявок первой части; следующие части не сторожатся: их каталог и XMP в выход
/// не идут. `stamping` — `raw` ключа аннотаций, если операция впечатывает (Р8);
/// `converting` — перевод цвета: заявки первой части снимаются до правок вместо сторожа
/// (`guard::converted`, S1-72 П4). `starts`: guard starts by input ([`Starts`]).
fn build(
    pieces: &[Piece<'_>],
    stamping: Option<&str>,
    converting: bool,
    report: &mut Report,
    starts: &mut Starts,
) -> Result<(Document, bool, Watch), CliError> {
    let mut target: Option<Document> = None;
    let mut watch = None;
    let mut strip = pieces.len() > 1;
    for piece in pieces {
        let at = |e| model(piece.label, e);
        let repair = repair_set(piece.keys.stop, piece.keys.repair);
        let mut doc =
            Document::open_with(piece.bytes.clone(), &Limits::default(), repair).map_err(at)?;
        if target.is_none() {
            // До правок (`base`, `remove_pages`): иначе `conform.guard`.
            watch = Some(if converting {
                guard::converted(&mut doc, piece.label)?
            } else {
                guard::start(&mut doc, &guard::SETS, piece.label, piece.index, starts)?
            });
        }
        base(&mut doc, piece)?;
        let numbers: Vec<usize> = piece.pages.iter().map(|&p| p as usize).collect();
        match target.as_mut() {
            None => {
                let keep: BTreeSet<usize> = numbers.iter().copied().collect();
                let gone: Vec<usize> = (1..=doc.page_count())
                    .filter(|p| !keep.contains(p))
                    .collect();
                if !gone.is_empty() {
                    strip = true;
                    let ids = page_ids(&doc, &gone).map_err(at)?;
                    let removed = doc.remove_pages(&gone).map_err(at)?;
                    // Ссылки на удалённые страницы снимаются ниже: их предупреждение
                    // заменяет своё.
                    warn(
                        report,
                        piece.label,
                        removed
                            .warnings
                            .iter()
                            .filter(|w| w.code != "edit.page_referenced"),
                    );
                    let count = links::drop_refs(&mut doc, &ids).map_err(at)?;
                    if count > 0 {
                        report.warnings.push(format!(
                            "Warning: pdfwrite.page_ref: {}: references to removed pages set to \
                             null (outlines, destinations, links): {count}",
                            piece.label
                        ));
                    }
                }
                target = Some(doc);
            }
            Some(target) => {
                // Деревья имён выхода — от первого входа: именованные назначения этого
                // входа — явными до переноса (ревью диффа П2, решение 2).
                let named = dests::expand(&mut doc, &piece.pages).map_err(at)?;
                if named.missing > 0 {
                    report.warnings.push(format!(
                        "Warning: pdfwrite.named_dest: {}: named destinations not found in \
                         the input removed from links: {}",
                        piece.label, named.missing
                    ));
                }
                // `Transfer::pages` оглавление не переносит (ревью диффа П2, решение 3).
                if dests::has_outline(&doc).map_err(at)? {
                    report.warnings.push(format!(
                        "Warning: pdfwrite.outline_dropped: {}: the outline of this input is \
                         not carried over; the output keeps the first input's outline",
                        piece.label
                    ));
                }
                let place = target.page_count() + 1;
                let moved = Transfer::new(&doc).pages(target, &numbers, place);
                report.repairs.push((piece.index, doc.repair_warnings()));
                let moved = moved.map_err(at)?;
                // Р8: виды виджетов этого входа gs впечатывает, перенос их теряет — без
                // отказа вид пропал бы молча. Невидимые счётчик не отличает: отказ на них
                // лишний, принят.
                if let Some(raw) = stamping
                    && moved.report.widgets_dropped > 0
                {
                    return Err(CliError::new(
                        "switch.unsupported",
                        format!(
                            "{raw}: {}: widgets of this input are not carried into a merged \
                             output; gs flattens them",
                            piece.label
                        ),
                    ));
                }
                // `transfer.named_dest` считает имена, оставшиеся после развёртывания выше
                // (вне `/Dest`, `/A`, `/AA` аннотаций и `/AA` страницы): в выходе они ведут
                // по деревьям имён первого входа (повторное ревью П2, решение 1).
                warn(
                    report,
                    piece.label,
                    moved
                        .warnings
                        .iter()
                        .filter(|w| w.code != "transfer.named_dest"),
                );
                if moved.report.named_dests > 0 {
                    report.warnings.push(format!(
                        "Warning: pdfwrite.named_dest: {}: named destinations left as is; they \
                         resolve by the first input's names: {}",
                        piece.label, moved.report.named_dests
                    ));
                }
            }
        }
    }
    match (target, watch) {
        (Some(doc), Some(watch)) => Ok((doc, strip, watch)),
        _ => Err(CliError::new("pages.none", "no pages selected")),
    }
}

/// Номера объектов страниц `numbers` (прямой словарь страницы ссылок не имеет).
fn page_ids(doc: &Document, numbers: &[usize]) -> Result<BTreeSet<ObjId>, ifpdf_model::Error> {
    let mut ids = BTreeSet::new();
    for &n in numbers {
        if let Some(page) = doc.page(n) {
            ids.extend(page?.id());
        }
    }
    Ok(ids)
}

/// Ключи основы на страницах части (Р8): `-dUse<Box>Box` (несколько — выбор на странице,
/// `crate::gs::boxes`), `-dNoUserUnit`.
fn base(doc: &mut Document, piece: &Piece<'_>) -> Result<(), CliError> {
    let at = |e| model(piece.label, e);
    if !piece.keys.boxes.is_empty() {
        let mut edits = Vec::new();
        for &number in &piece.pages {
            let n = number as usize;
            let page = doc
                .page(n)
                .ok_or_else(|| {
                    CliError::new("pages.not_found", format!("{}: page {n}", piece.label))
                })?
                .map_err(at)?;
            let media = page
                .declared(BoxKind::Media)
                .map_err(at)?
                .value
                .map_or_else(|| page.media_box(), |c| c.normalized());
            // Бокс — на каждой странице, как на растре (бриф П7, п. 1): ошибку чтения
            // выбранного даёт чтение ниже, как при одном ключе.
            let chosen = match boxes::select(&piece.keys.boxes, |k| boxes::declared(&page, k)) {
                Some((name, kind)) => page
                    .declared(kind)
                    .map_err(at)?
                    .value
                    .filter(|c| c.0[0] != c.0[2] && c.0[1] != c.0[3])
                    .map(|c| (name, c)),
                None => None,
            };
            match chosen {
                // Бокс есть: MediaBox — бокс, прижатый к MediaBox, как рендер и gs
                // (`ifpdf-render/src/geometry.rs`; замер П2, шаг 0, P2-D); прочие боксы
                // сняты.
                Some((name, corners)) => {
                    let rect = clip(corners, media);
                    if rect.left == rect.right || rect.bottom == rect.top {
                        return Err(CliError::new(
                            "switch.unsupported",
                            format!(
                                "-d{name}: {}: page {n}: the box has no area inside MediaBox",
                                piece.label
                            ),
                        ));
                    }
                    edits.push((n, BoxKind::Media, Some(rect)));
                    for k in [BoxKind::Crop, BoxKind::Bleed, BoxKind::Trim, BoxKind::Art] {
                        edits.push((n, k, None));
                    }
                }
                // Не выбран ни один (бокса нет или он нулевой площади): страница по
                // MediaBox; Bleed, Trim, Art сняты, как у gs. CropBox остаётся: gs переносит его в обрезку
                // содержимого, мы содержимое не меняем (принцип 1) — рендер выхода равен
                // рендеру входа, но видимый размер — CropBox, а у gs — MediaBox.
                None => {
                    for k in [BoxKind::Bleed, BoxKind::Trim, BoxKind::Art] {
                        edits.push((n, k, None));
                    }
                }
            }
        }
        doc.set_boxes(&edits).map_err(at)?;
    }
    if piece.keys.no_user_unit {
        let pages: Vec<usize> = piece.pages.iter().map(|&p| p as usize).collect();
        doc.remove_user_units(&pages).map_err(at)?;
    }
    Ok(())
}

/// Бокс, прижатый к MediaBox по каждой оси, — правило рендера и gs: углы в порядке
/// файла, lo = max(первый, низ MediaBox), hi = min(второй, верх MediaBox), бокс — от
/// меньшего к большему.
fn clip(corners: Corners, media: Rect) -> Rect {
    let [x1, y1, x2, y2] = corners.0;
    let (lx, hx) = (x1.max(media.left), x2.min(media.right));
    let (ly, hy) = (y1.max(media.bottom), y2.min(media.top));
    Rect {
        left: lx.min(hx),
        bottom: ly.min(hy),
        right: lx.max(hx),
        top: ly.max(hy),
    }
}

/// `-dCompatibilityLevel=N` (the `Version` rows): the output version is at least N; a level
/// below the document is lowered after the definition edits ([`change_version`]), `2.0` too;
/// under `-dPDFX` the mode sets the version ([`change`]).
fn version(doc: &mut Document, switches: &[Switch]) -> Result<(), CliError> {
    if let Change::Require(wanted) = change(switches, doc.version())? {
        doc.require_version(wanted);
    }
    Ok(())
}

/// What the switches do to the version of a document of version `document` (brief S1-88,
/// D1–D3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Change {
    /// The version stays.
    Keep,
    /// The output is at least this version (`require_version`).
    Require(Version),
    /// Lowered to this version: by the PDF/X conversion under `-dPDFX`, else by
    /// `ifpdf_version::lower`.
    Lower(Version),
    /// The header 2.0 (`raise_to_2`).
    Raise,
}

/// The [`Change`] of the switches: under `-dPDFX` the version of the mode, lowering only
/// (`-dCompatibilityLevel` does not count; a PDF 2.0 input is refused by the conversion);
/// else the last `-dCompatibilityLevel` against `document`.
fn change(switches: &[Switch], document: Version) -> Result<Change, CliError> {
    if let Some(keys) = plan::pdfx_keys(switches) {
        let goal = keys.mode.version();
        return Ok(if goal < document {
            Change::Lower(goal)
        } else {
            Change::Keep
        });
    }
    let Some(wanted) = level(switches)? else {
        return Ok(Change::Keep);
    };
    Ok(if wanted >= (Version { major: 2, minor: 0 }) {
        Change::Raise
    } else if wanted > document {
        Change::Require(wanted)
    } else if wanted < document {
        Change::Lower(wanted)
    } else {
        Change::Keep
    })
}

/// Раскладка записи: `-dWriteXRefStm=false` или `-dWriteObjStms=false` (последнее
/// значение ключа) — таблица xref без объектных потоков; иначе — как у входа.
fn layout(switches: &[Switch]) -> Layout {
    let classic = ["WriteXRefStm", "WriteObjStms"].iter().any(|name| {
        switches
            .iter()
            .rev()
            .find(|s| s.name == *name)
            .is_some_and(|s| keys::state(s) == Some(State::Classic))
    });
    if classic {
        Layout::Classic
    } else {
        Layout::Auto
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gs::parse::{Item, parse};

    fn switches(raw: &[&str]) -> Vec<Switch> {
        let args: Vec<String> = raw.iter().map(|s| (*s).to_owned()).collect();
        parse(&args, &mut |_| Err(String::new()))
            .expect("switches")
            .into_iter()
            .filter_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    fn change_of(raw: &[&str], document: Version) -> Change {
        change(&switches(raw), document).expect("a change")
    }

    /// E4: the target version from mode and level. `-dPDFX=3 -dCompatibilityLevel=1.4` → 1.3
    /// (lowered from 1.7, kept at 1.3); `-dCompatibilityLevel=1.3` on 1.7 → lowering; `=2.0`
    /// → raise. Catches the level winning over the mode.
    #[test]
    fn version_from_mode_and_level() {
        let v = |minor| Version { major: 1, minor };
        let x3 = ["-dPDFX=3", "-dCompatibilityLevel=1.4"];
        assert_eq!(change_of(&x3, v(7)), Change::Lower(v(3)));
        assert_eq!(change_of(&x3, v(3)), Change::Keep);
        assert_eq!(
            change_of(&["-dCompatibilityLevel=1.3"], v(7)),
            Change::Lower(v(3))
        );
        assert_eq!(
            change_of(&["-dCompatibilityLevel=2.0"], v(7)),
            Change::Raise
        );
    }
}
