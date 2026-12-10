//! `-dPDFSTOPONERROR` before an input of `pdfwrite` (brief S1-130): gs `pdfwrite` interprets every
//! page it writes and stops where its raster devices stop, but for the annotations it keeps
//! (measures `s1130_pw`, `s1130_pw2`, `s1130_pw125`). gs writes its file all the same; the engine
//! refuses the run before it writes (D2).
//!
//! The check (D3) reads a second document from the same bytes, of the stop variant of the gs
//! reading, with the pages and sizes of the raster route (`gs::exec::gs_selection`), and runs the
//! content interpreter on each written page once, no drawing: the page content alone, then each
//! annotation by the fate the `pdfwrite` plan gives it (D1). The document `build` writes is not
//! this one; this one is only read and dropped.
//!
//! Which outcome stops (D4): a note or error whose text ends with [`GS_STOP`], but a note with the
//! never-stops mark ([`Outcome::lenient`]); any other model
//! error, and any refusing `pdf.gs_repair` note but those gs `pdfwrite` writes the file on
//! ([`Outcome::lenient`]) and the absent `/Parent` chain of a widget ([`Annotation::no_field`]); a
//! flattened annotation the engine would draw its own appearance for, but where ISO 32000-2
//! §12.5.2, Table 166, needs none. A kept annotation stops only on its own entries read in the
//! kept form ([`Page::annotations_kept`]) and on a name its appearance misses with the category
//! null ([`Interpreter::annotation_inks`]).

use ifpdf_content::edit::annots::{Annotations, GsKeys, Types};
use ifpdf_content::{Feature, Interpreter, Options, Outcome, PageWork};
use ifpdf_model::{Annotation, Document, Error, ErrorKind, GS_STOP, Limits, Name, Page, Warning};

use crate::CliError;
use crate::gs::exec::{Opened, canvas, gs_selection, repair_set};
use crate::gs::plan::{InputKeys, Plan};

/// The subtypes whose own appearance ISO 32000-2 §12.5.2, Table 166 (`AP`) does not require.
const NO_APPEARANCE: [&[u8]; 3] = [b"Popup", b"Projection", b"Link"];

/// The check of every input with `-dPDFSTOPONERROR` before it (D3): the first refusal in the
/// order of the inputs and their written pages (D1 "Pages", D2).
pub(super) fn check(plan: &Plan, inputs: &[(usize, &InputKeys, &Opened)]) -> Result<(), CliError> {
    for (_, keys, o) in inputs {
        if keys.stop {
            input(plan, keys, o)?;
        }
    }
    Ok(())
}

/// The annotation plan of an input: the gs mode by its keys, their gs defaults without a key, as
/// `pdfwrite` takes them (`super::annotations`).
fn fates(keys: &InputKeys) -> Annotations {
    Annotations::gs(&GsKeys {
        preserve: !keys.flatten_annots,
        show: !keys.hide_annots,
        printed: !keys.screen,
        preserve_types: None,
        show_types: None,
    })
}

/// One input: its written pages, each once, in the order `pdfwrite` writes them.
fn input(plan: &Plan, keys: &InputKeys, o: &Opened) -> Result<(), CliError> {
    let label = o.label.as_str();
    let model = |e: Error| CliError::new(e.kind.code(), format!("{label}: {}", e.message));
    let mut doc = Document::open_gs_reading_stop(
        o.bytes.clone(),
        &Limits::default(),
        repair_set(keys.stop, keys.repair),
    )
    .map_err(model)?;
    let mut pages = o.pages.clone();
    gs_selection(&mut doc, keys, &mut pages, canvas(plan));
    let mut seen = std::collections::BTreeSet::new();
    pages.retain(|&page| seen.insert(page));
    let interpreter = Interpreter::new(
        &doc,
        Options {
            annotations: false,
            ..Options::default()
        },
    )
    .map_err(model)?;
    let mut interpreter = interpreter.value;
    // The four settings of the raster route (`gs::raster`, `ifpdf-render`), as it builds them
    // for a `pdfwrite` command line: no gs mode and no colour rollback set (`gs_mode`,
    // `form_resources_gs` off), the gs reading, and the viewer's appearances, off there only under
    // the draft black step `pdfwrite` has not. `set_force` stays at its default: `pdfwrite`
    // refuses the keys it comes from (D3 item 2).
    interpreter.set_gs_mode(false);
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    interpreter.set_form_resources_gs(false);
    let fates = fates(keys);
    for number in pages {
        let at = |e: Error| {
            CliError::new(
                e.kind.code(),
                format!("{label}: page {number}: {}", e.message),
            )
        };
        let Some(page) = doc.page(number as usize) else {
            continue;
        };
        let page = page.map_err(at)?;
        // The page content and its annotations' runs share one budget, as the raster route's one
        // run of them (the coordinator's ruling before landing).
        let mut work = PageWork::default();
        let outcome = interpreter.inks_shared(&page, &mut work).map_err(at)?;
        if let Some(text) = refusal(&outcome) {
            return Err(note(label, number, &text));
        }
        annotations(&interpreter, &page, &fates, label, number, &mut work)?;
    }
    Ok(())
}

/// The annotations of a page by their fates (D1, D3 item 3).
fn annotations<'d>(
    interpreter: &Interpreter<'d>,
    page: &Page<'d>,
    fates: &Annotations,
    label: &str,
    number: u32,
    work: &mut PageWork<'d>,
) -> Result<(), CliError> {
    // `-dShowAnnots=false`: every annotation is removed, nothing of them is read.
    if fates.keep == Types::None && fates.stamp == Types::None {
        return Ok(());
    }
    let at = |e: Error| {
        CliError::new(
            e.kind.code(),
            format!("{label}: page {number}: {}", e.message),
        )
    };
    let kept = |subtype: &Name| fates.keep.contains(subtype);
    // One read of the list per page, in the kept form and the reading mode of the plan, for every
    // annotation of it (diff review P1, items 1 to 3).
    let read = page.annotations_kept(fates.purpose, &kept).map_err(at)?;
    let list = std::sync::Arc::new(read.value);
    for (index, annotation) in list.iter().enumerate() {
        // D4, table row 11: the absent chain never stops; the widget alone is skipped.
        if annotation.no_field() {
            continue;
        }
        if kept(&annotation.subtype) {
            if let Some(text) = annotation.repair().filter(|text| text.ends_with(GS_STOP)) {
                return Err(note(label, number, text));
            }
            // Its own repair note stops as on the raster device, but where D4 marks it; nothing
            // of its appearance stops but a name missing with the category null, its errors
            // included (D1); but the page's limits, spent by all its runs together, refuse as on
            // the raster route.
            match interpreter.annotation_inks(page, &list, index, true, work) {
                Ok(outcome) => {
                    let own = annotation.repair().filter(|text| {
                        known(&outcome.refused, text) && !known(&outcome.lenient, text)
                    });
                    if let Some(text) = stopped(&outcome).or(own.map(str::to_owned)) {
                        return Err(note(label, number, &text));
                    }
                }
                Err(e) if e.kind == ErrorKind::Limit => return Err(at(e)),
                Err(_) => {}
            }
        } else if fates.stamp.contains(&annotation.subtype) && annotation.shown() {
            let outcome = interpreter
                .annotation_inks(page, &list, index, false, work)
                .map_err(at)?;
            if let Some(text) = refusal(&outcome) {
                return Err(note(label, number, &text));
            }
            if outcome.features.contains(&Feature::AnnotationSynth) && needs_appearance(annotation)
            {
                let text = format!(
                    "annotation /{} has no appearance stream to flatten (ISO 32000-2 §12.5.2, Table 166)",
                    String::from_utf8_lossy(annotation.subtype.as_bytes())
                );
                return Err(note(label, number, &text));
            }
        }
    }
    Ok(())
}

/// Whether ISO 32000-2 §12.5.2, Table 166 (`AP`) requires an appearance of the annotation: all
/// but a `/Rect` whose width and height are both zero and [`NO_APPEARANCE`] (D4).
fn needs_appearance(annotation: &Annotation) -> bool {
    let empty = annotation
        .rect
        .is_some_and(|r| r.right == r.left && r.top == r.bottom);
    !empty && !NO_APPEARANCE.contains(&annotation.subtype.as_bytes())
}

/// An interpreter note that stops: `pdf.malformed` with the note's text (D2).
fn note(label: &str, number: u32, text: &str) -> CliError {
    CliError::new("pdf.malformed", format!("{label}: page {number}: {text}"))
}

/// The text of a note without the summary of its repeats (`… (more such cases: N)`).
fn base(warning: &Warning) -> &str {
    warning
        .text
        .rsplit_once(" (more such cases: ")
        .map_or(warning.text.as_str(), |(base, _)| base)
}

/// The first note of the outcome that ends with [`GS_STOP`] (D4 (a)) and has no never-stops mark
/// ([`Outcome::lenient`]: the read-on note of a hexadecimal string inside an array or a dictionary
/// operand in a text object, by the coordinator's ruling in the catch-up of P1 with S1-127).
fn stopped(outcome: &Outcome) -> Option<String> {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .map(base)
        .find(|text| text.ends_with(GS_STOP) && !known(&outcome.lenient, text))
        .map(str::to_owned)
}

/// Whether `text` is in `list`.
fn known(list: &[String], text: &str) -> bool {
    list.iter().any(|t| t == text)
}

/// The first note of the outcome that stops `pdfwrite` (D4 (a), (b)): one that ends with
/// [`GS_STOP`], or a refused gs repair kind that is not lenient.
fn refusal(outcome: &Outcome) -> Option<String> {
    stopped(outcome).or_else(|| {
        outcome
            .refused
            .iter()
            .find(|text| !known(&outcome.lenient, text))
            .cloned()
    })
}
