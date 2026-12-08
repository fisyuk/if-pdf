//! The model stand on the corpus (check A5 of brief S1-11).
//!
//! Run: `cargo run --release -p ifpdf-model --example model_stand -- <list> > result.csv`. The list
//! is lines 'path' or 'path<TAB>label'; the label is written to the CSV instead of the path.
//! External programs (`PDFINFO`, by default `pdfinfo`; `GS`, by default `gs`): `pdfinfo -box -f 1
//! -l N <file>` and `gs -dSAFER -dBATCH -dNOPAUSE -dNODISPLAY -dPDFINFO <file>`. From their output
//! only the number of pages and the lines of boxes and `rot` are taken; the rest (the `/Info`
//! information) is written nowhere.
//! The output is a CSV by RFC 4180 in input order; the time goes to stderr.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use ifpdf_model::{
    BoxKind, Bytes, Category, Document, Error, Limits, Name, ObjId, Object, Rect, Resources, Value,
};

/// MediaBox, the five effective boxes and the page rotation by the model.
type Geometry = (Rect, [Option<Rect>; 5], u16);

/// The boxes and rotation of one page by `pdfinfo`.
#[derive(Clone, Debug, Default)]
struct Reference {
    boxes: BTreeMap<BoxKind, [f64; 4]>,
    rot: Option<i64>,
}

/// The result for a file.
#[derive(Default)]
struct Row {
    opened: bool,
    open_code: String,
    open_text: String,
    pages: Option<usize>,
    pdfinfo_pages: Option<usize>,
    gs_pages: Option<usize>,
    page_errors: usize,
    box_errors: usize,
    group_errors: usize,
    contents_errors: usize,
    annots_errors: usize,
    lookup_errors: usize,
    entries_errors: usize,
    of_errors: usize,
    layers_error: String,
    intents_error: String,
    mismatched: usize,
    admissible: usize,
    threads: usize,
    codes: BTreeSet<&'static str>,
}

fn field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn number(value: Option<usize>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn error_text(error: &Error) -> String {
    format!("{}: {}", error.code(), error.message)
}

/// The number of pages and the boxes by `pdfinfo`: only the lines `Pages:`, `Page N <Box>:` and
/// `Page N rot:`.
fn pdfinfo(program: &str, path: &Path, pages: Option<usize>) -> (Option<usize>, Vec<Reference>) {
    let run = |extra: &[String]| {
        Command::new(program)
            .args(extra)
            .arg(path)
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default()
    };
    let count_of = |text: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix("Pages:"))
            .and_then(|rest| rest.trim().parse::<usize>().ok())
    };
    let pages = match pages {
        Some(pages) => Some(pages),
        None => count_of(&run(&[])),
    };
    let Some(last) = pages.filter(|pages| *pages > 0) else {
        return (pages, Vec::new());
    };
    let text = run(&[
        "-box".into(),
        "-f".into(),
        "1".into(),
        "-l".into(),
        last.to_string(),
    ]);
    let mut references = vec![Reference::default(); last];
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("Page ") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        let Some(index) = words.next().and_then(|word| word.parse::<usize>().ok()) else {
            continue;
        };
        let Some(reference) = index.checked_sub(1).and_then(|at| references.get_mut(at)) else {
            continue;
        };
        let key = words.next().unwrap_or_default();
        let values = words
            .filter_map(|word| word.parse::<f64>().ok())
            .collect::<Vec<_>>();
        let kind = match key {
            "MediaBox:" => Some(BoxKind::Media),
            "CropBox:" => Some(BoxKind::Crop),
            "BleedBox:" => Some(BoxKind::Bleed),
            "TrimBox:" => Some(BoxKind::Trim),
            "ArtBox:" => Some(BoxKind::Art),
            "rot:" => {
                reference.rot = values.first().map(|value| *value as i64);
                None
            }
            _ => None,
        };
        if let (Some(kind), [a, b, c, d]) = (kind, values.as_slice()) {
            reference.boxes.insert(kind, [*a, *b, *c, *d]);
        }
    }
    (Some(last), references)
}

/// The number of pages by `gs -dPDFINFO`: only the line `File has N page(s)`.
fn gs_pages(program: &str, path: &Path) -> Option<usize> {
    let output = Command::new(program)
        .args([
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dNODISPLAY",
            "-dPDFINFO",
        ])
        .arg(path)
        .output()
        .ok()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("File has ")?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

fn is_form(value: &Value) -> bool {
    value.stream().is_some()
        && value.dict().and_then(|dict| dict.get(b"Subtype"))
            == Some(&Object::Name(Name::new("Form")))
}

fn oc_of(value: &Value) -> Object {
    match value.id() {
        Some(id) => Object::Ref(id),
        None => value.object().cloned().unwrap_or(Object::Null),
    }
}

/// The resource categories of Table 33 in order.
const CATEGORIES: [Category; 7] = [
    Category::ExtGState,
    Category::ColorSpace,
    Category::Pattern,
    Category::Shading,
    Category::XObject,
    Category::Font,
    Category::Properties,
];

/// The boxes in order: Media, Crop, Bleed, Trim, Art.
const BOXES: [BoxKind; 5] = [
    BoxKind::Media,
    BoxKind::Crop,
    BoxKind::Bleed,
    BoxKind::Trim,
    BoxKind::Art,
];

/// A resource dictionary on the walk stack: the category and the entries the walk has reached.
struct Frame<'a> {
    resources: Resources<'a>,
    category: usize,
    entries: Vec<(Name, Value)>,
    next: usize,
}

/// The entries of the category `category` of the dictionary `resources`; an error goes to the line
/// and the counter.
fn entries_of(
    row: &mut Row,
    resources: &Resources<'_>,
    category: Category,
    out: &mut String,
) -> Vec<(Name, Value)> {
    match resources.entries(category) {
        Ok(read) => {
            row.codes.extend(read.warnings.iter().map(|w| w.code));
            let _ = write!(out, " {category:?} {:?}", read.warnings);
            read.value
        }
        Err(error) => {
            row.entries_errors += 1;
            let _ = write!(out, " {category:?} {error:?}");
            Vec::new()
        }
    }
}

/// Resources in depth, with an explicit stack: `entries` and `lookup` of each category,
/// `Resources::of` of each form XObject once per page. The nesting depth of form XObjects does not
/// grow the call stack (diff review of S1-11, item 8).
fn walk(
    row: &mut Row,
    document: &Document,
    resources: &Resources<'_>,
    forms: &mut BTreeSet<ObjId>,
    properties: &mut Vec<Object>,
    out: &mut String,
) {
    let first = entries_of(row, resources, CATEGORIES[0], out);
    let mut stack = vec![Frame {
        resources: resources.clone(),
        category: 0,
        entries: first,
        next: 0,
    }];
    while let Some(frame) = stack.last_mut() {
        let Some((name, value)) = frame.entries.get(frame.next).cloned() else {
            frame.category += 1;
            match CATEGORIES.get(frame.category) {
                Some(category) => {
                    frame.entries = entries_of(row, &frame.resources, *category, out);
                    frame.next = 0;
                }
                None => {
                    stack.pop();
                }
            }
            continue;
        };
        frame.next += 1;
        let category = CATEGORIES[frame.category];
        match frame.resources.lookup(category, name.as_bytes()) {
            Ok(read) => {
                row.codes.extend(read.warnings.iter().map(|w| w.code));
                let _ = write!(
                    out,
                    " lookup {:?} {:?}",
                    read.value.map(|value| value.id()),
                    read.warnings
                );
            }
            Err(error) => {
                row.lookup_errors += 1;
                let _ = write!(out, " lookup {error:?}");
            }
        }
        if category == Category::Properties {
            properties.push(oc_of(&value));
        }
        if category != Category::XObject || !is_form(&value) {
            continue;
        }
        let Some(id) = value.id() else { continue };
        if !forms.insert(id) {
            continue;
        }
        match Resources::of(document, &value) {
            Ok(read) => {
                row.codes.extend(read.warnings.iter().map(|w| w.code));
                let _ = write!(out, " of {id:?} {:?}", read.warnings);
                if let Some(inner) = read.value {
                    let entries = entries_of(row, &inner, CATEGORIES[0], out);
                    stack.push(Frame {
                        resources: inner,
                        category: 0,
                        entries,
                        next: 0,
                    });
                }
            }
            Err(error) => {
                row.of_errors += 1;
                let _ = write!(out, " of {error:?}");
            }
        }
    }
}

/// All calls of one page; the result line for comparing threads.
fn page(
    row: &mut Row,
    document: &Document,
    number: usize,
    properties: &mut Vec<Object>,
) -> (String, Option<Geometry>) {
    let mut out = String::new();
    let page = match document.page(number) {
        Some(Ok(page)) => page,
        Some(Err(error)) => {
            row.page_errors += 1;
            return (format!("{number}: {error:?}"), None);
        }
        None => return (format!("{number}: нет"), None),
    };
    row.codes.extend(page.warnings().iter().map(|w| w.code));
    let _ = write!(
        out,
        "{number}: {:?} {} {} {:?} {:?} {:?};",
        page.id(),
        page.rotate(),
        page.user_unit(),
        page.media_box(),
        page.crop_box(),
        page.warnings()
    );
    let mut effective = [None; 5];
    let mut box_error = false;
    for (slot, kind) in effective.iter_mut().zip(BOXES) {
        match (page.declared(kind), page.effective(kind)) {
            (Ok(declared), Ok(rect)) => {
                row.codes.extend(declared.warnings.iter().map(|w| w.code));
                row.codes.extend(rect.warnings.iter().map(|w| w.code));
                let _ = write!(out, " {kind:?} {:?} {:?}", declared.value, rect.value);
                *slot = Some(rect.value);
            }
            (declared, rect) => {
                box_error = true;
                let _ = write!(out, " {kind:?} {:?} {:?}", declared.err(), rect.err());
            }
        }
    }
    if box_error {
        row.box_errors += 1;
    }
    match page.group() {
        Ok(read) => {
            row.codes.extend(read.warnings.iter().map(|w| w.code));
            let _ = write!(out, " group {:?}", read.value.map(|value| value.id()));
        }
        Err(error) => {
            row.group_errors += 1;
            let _ = write!(out, " group {error:?}");
        }
    }
    match page.contents() {
        Ok(read) => {
            row.codes.extend(read.warnings.iter().map(|w| w.code));
            let ids = read.value.iter().map(Value::id).collect::<Vec<_>>();
            let _ = write!(out, " contents {ids:?} {:?}", read.warnings);
        }
        Err(error) => {
            row.contents_errors += 1;
            let _ = write!(out, " contents {error:?}");
        }
    }
    match page.annotations() {
        Ok(read) => {
            row.codes.extend(read.warnings.iter().map(|w| w.code));
            for annotation in &read.value {
                let _ = write!(
                    out,
                    " annot {:?} {:?} {} {:?} {:?} {}",
                    annotation.id,
                    annotation.subtype,
                    annotation.flags,
                    annotation.rect,
                    annotation.appearance.as_ref().map(Value::id),
                    annotation.printed()
                );
            }
            let _ = write!(out, " {:?}", read.warnings);
        }
        Err(error) => {
            row.annots_errors += 1;
            let _ = write!(out, " annots {error:?}");
        }
    }
    let mut forms = BTreeSet::new();
    walk(
        row,
        document,
        page.resources(),
        &mut forms,
        properties,
        &mut out,
    );
    (out, Some((page.media_box(), effective, page.rotate())))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 0.005 + 1e-9
}

/// The boxes and `rot` of a page equal `pdfinfo`.
fn matches(model: &Geometry, reference: &Reference) -> bool {
    let (_, boxes, rotate) = model;
    let boxes_equal =
        BOXES
            .iter()
            .zip(boxes)
            .all(|(kind, rect)| match (rect, reference.boxes.get(kind)) {
                (Some(rect), Some([a, b, c, d])) => {
                    close(rect.left, *a)
                        && close(rect.bottom, *b)
                        && close(rect.right, *c)
                        && close(rect.top, *d)
                }
                _ => false,
            });
    let rot_equal = reference
        .rot
        .is_some_and(|rot| rot.rem_euclid(360) == i64::from(*rotate));
    boxes_equal && rot_equal
}

/// An allowed class: `pdfinfo` reads differently from gs — a repeated box key or `/Rotate`, `null`
/// in CropBox or `/Rotate`, a real or non-multiple-of-90 `/Rotate`.
fn admissible(document: &Document, number: usize) -> bool {
    let Some(Ok(page)) = document.page(number) else {
        return false;
    };
    let keys = [
        "/MediaBox",
        "/CropBox",
        "/BleedBox",
        "/TrimBox",
        "/ArtBox",
        "/Rotate",
    ];
    let duplicate = document.warnings().iter().any(|warning| {
        warning.code == "pdf.duplicate_key" && keys.iter().any(|key| warning.text.contains(key))
    });
    duplicate
        || page
            .warnings()
            .iter()
            .any(|warning| matches!(warning.code, "pdf.gs_reading" | "pdf.rotate"))
}

fn run_file(path: &Path, gs: &str, pdfinfo_program: &str) -> (Row, Duration) {
    let mut row = Row::default();
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            row.open_code = String::from("io");
            row.open_text = error.kind().to_string();
            return (row, Duration::ZERO);
        }
    };
    let started = Instant::now();
    let opened = Document::open(Bytes::from(bytes), &Limits::default());
    let mut elapsed = started.elapsed();
    let document = match opened {
        Ok(document) => document,
        Err(error) => {
            row.open_code = error.code().to_string();
            row.open_text = error_text(&error);
            let (pages, _) = pdfinfo(pdfinfo_program, path, None);
            row.pdfinfo_pages = pages;
            row.gs_pages = gs_pages(gs, path);
            return (row, elapsed);
        }
    };
    row.opened = true;
    row.pages = Some(document.page_count());
    row.codes.extend(document.warnings().iter().map(|w| w.code));
    let started = Instant::now();
    let mut properties = Vec::new();
    let mut sequential = Vec::new();
    let mut models = Vec::new();
    for number in 1..=document.page_count() {
        let (text, model) = page(&mut row, &document, number, &mut properties);
        sequential.push(text);
        models.push(model);
    }
    match document.layers() {
        Ok(layers) => {
            row.codes.extend(layers.warnings().iter().map(|w| w.code));
            let mut oc = layers
                .groups()
                .iter()
                .map(|id| Object::Ref(*id))
                .collect::<Vec<_>>();
            oc.extend(properties.iter().cloned());
            for object in &oc {
                match layers.visible(object) {
                    Ok(read) => row.codes.extend(read.warnings.iter().map(|w| w.code)),
                    Err(error) => {
                        if row.layers_error.is_empty() {
                            row.layers_error = format!("visible: {}", error_text(&error));
                        }
                    }
                }
            }
        }
        Err(error) => row.layers_error = format!("layers: {}", error_text(&error)),
    }
    match document.output_intents() {
        Ok(read) => row.codes.extend(read.warnings.iter().map(|w| w.code)),
        Err(error) => row.intents_error = error_text(&error),
    }
    elapsed += started.elapsed();
    // The same page walk in 4 threads on a new document.
    let count = document.page_count();
    if let Ok(fresh) = Document::open(
        Bytes::from(std::fs::read(path).unwrap_or_default()),
        &Limits::default(),
    ) {
        let mut threaded = vec![String::new(); count];
        std::thread::scope(|scope| {
            let fresh = &fresh;
            let handles = (0..4)
                .map(|worker| {
                    scope.spawn(move || {
                        let mut scratch = Row::default();
                        let mut ignored = Vec::new();
                        (1..=count)
                            .rev()
                            .filter(|number| number % 4 == worker)
                            .map(|number| {
                                (number, page(&mut scratch, fresh, number, &mut ignored).0)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect::<Vec<_>>();
            for handle in handles {
                if let Ok(results) = handle.join() {
                    for (number, text) in results {
                        if let Some(slot) =
                            number.checked_sub(1).and_then(|at| threaded.get_mut(at))
                        {
                            *slot = text;
                        }
                    }
                }
            }
        });
        row.threads = threaded
            .iter()
            .zip(&sequential)
            .filter(|(a, b)| a != b)
            .count()
            + usize::from(fresh.warnings() != document.warnings());
    }
    let (pages, references) = pdfinfo(pdfinfo_program, path, Some(count));
    row.pdfinfo_pages = pages;
    row.gs_pages = gs_pages(gs, path);
    for (index, model) in models.iter().enumerate() {
        let Some(model) = model else { continue };
        let equal = references
            .get(index)
            .is_some_and(|reference| matches(model, reference));
        if !equal {
            row.mismatched += 1;
            if admissible(&document, index + 1) {
                row.admissible += 1;
            }
        }
    }
    (row, elapsed)
}

fn main() {
    let Some(list) = std::env::args().nth(1) else {
        eprintln!("usage: model_stand <list>");
        std::process::exit(2);
    };
    let gs = std::env::var("GS").unwrap_or_else(|_| "gs".into());
    let pdfinfo_program = std::env::var("PDFINFO").unwrap_or_else(|_| "pdfinfo".into());
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("{list}: {error}");
            std::process::exit(2);
        }
    };
    let mut csv = String::from(
        "файл,открыт,код ошибки open,текст ошибки open,страниц,страниц pdfinfo,страниц gs,\
         страниц с ошибкой page,страниц с ошибкой боксов,страниц с ошибкой group,\
         страниц с ошибкой contents,страниц с ошибкой annotations,ошибок lookup,\
         ошибок entries,ошибок Resources::of,ошибка layers или visible,\
         ошибка output_intents,страниц боксы или rot ≠ pdfinfo,из них допустимого класса,\
         расхождений 4 потока,предупреждения\n",
    );
    let mut total = Duration::ZERO;
    let mut slowest: (Duration, String) = (Duration::ZERO, String::new());
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let (path, label) = match line.split_once('\t') {
            Some((path, label)) => (path, label),
            None => (line, line),
        };
        let path = Path::new(path);
        let outcome = std::panic::catch_unwind(|| run_file(path, &gs, &pdfinfo_program));
        let (row, elapsed) = match outcome {
            Ok(result) => result,
            Err(_) => {
                let row = Row {
                    open_code: String::from("паника"),
                    ..Row::default()
                };
                (row, Duration::ZERO)
            }
        };
        total += elapsed;
        if elapsed > slowest.0 {
            slowest = (elapsed, label.to_string());
        }
        eprintln!("{label}: {:.3} s", elapsed.as_secs_f64());
        let fields = [
            field(label),
            String::from(if row.opened { "да" } else { "нет" }),
            row.open_code.clone(),
            field(&row.open_text),
            number(row.pages),
            number(row.pdfinfo_pages),
            number(row.gs_pages),
            row.page_errors.to_string(),
            row.box_errors.to_string(),
            row.group_errors.to_string(),
            row.contents_errors.to_string(),
            row.annots_errors.to_string(),
            row.lookup_errors.to_string(),
            row.entries_errors.to_string(),
            row.of_errors.to_string(),
            field(&row.layers_error),
            field(&row.intents_error),
            row.mismatched.to_string(),
            row.admissible.to_string(),
            row.threads.to_string(),
            row.codes.iter().copied().collect::<Vec<_>>().join(";"),
        ];
        csv.push_str(&fields.join(","));
        csv.push('\n');
    }
    print!("{csv}");
    eprintln!(
        "open and walk: total {:.3} s, slowest {} — {:.3} s",
        total.as_secs_f64(),
        slowest.1,
        slowest.0.as_secs_f64()
    );
}
