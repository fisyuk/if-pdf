//! The edit stand on the corpus (brief S1-26, A6, A8). Run (release, one process):
//! `cargo run --release -p ifpdf-render --example edit_stand -- <list> <kind> --out <folder>`.
//!
//! `--out <folder>` is required (S1-82): the stand has no default output folder; without it or
//! without its value — the usage line and exit code 2, nothing written. The former layout — `--out
//! <main checkout>/corpus-private/s126`.
//!
//! - list — lines 'path'; the files from `corpus-private/prod/` are labelled `prod-N`: in the CSV
//!   they have only numbers and codes;
//! - kind `pages` (part 2) — edits of the tree and of the attributes, checked against the own model
//!   of the output: `reorder` (reverse order), `remove` (every second), `insert` (an empty page at
//!   the start and at the end with the MediaBox of the first), `rotate` (all by 1 in one call),
//!   `trim` (the TrimBox of all = CropBox, shrunk by 1 pt);
//! - the edited document is written by a full save `Auto` and opened with `Document::open` with
//!   `Limits::default()`; `changed()` — equal to the expected set; the untouched objects of the
//!   output — the same values (a stream — the same data bytes);
//! - a line per file and edit — in `<folder>/<kind>.csv` right after the file; the finished ones
//!   are skipped on restart, a torn last line is dropped;
//! - the lock `<folder>/stand.lock` with a pid: the stand is already running — exit.
//!
//! The kind 'above and below' (overprint) — the product stand
//! `pdfe-overlay/examples/place_stand.rs` (brief S1-62, P-D2).
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ifpdf_cos::Entry;
use ifpdf_model::{
    Body, BoxKind, Bytes, Dict, Document, Error, Limits, ObjId, Object, PageSpec, Rect,
    SaveOptions, Warning,
};

const HEADER: &str =
    "file,edit,status,pages,edit_ms,save_ms,size_in,size_out,changed,untouched,warnings";
const FIELDS: usize = 11;
const EDITS: [&str; 5] = ["reorder", "remove", "insert", "rotate", "trim"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: edit_stand <list> <view> --out <folder>";
    let (Some(list), Some(view)) = (args.first(), args.get(1)) else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let Some(out) = args
        .iter()
        .position(|arg| arg == "--out")
        .and_then(|at| args.get(at + 1))
        .map(PathBuf::from)
    else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&out).expect("output folder");
    let _lock = Lock::take(&out.join("stand.lock"));
    match view.as_str() {
        "pages" => pages_view(list, &out),
        "annots" => annots_view(list, &out),
        "span" => span_view(list, &out),
        other => {
            eprintln!("no kind {other}");
            std::process::exit(2);
        }
    }
}

/// The stand lock: a file with a pid; a live process — exit, a dead one — the lock is taken anew.
struct Lock(PathBuf);

impl Lock {
    fn take(path: &Path) -> Lock {
        if let Ok(text) = std::fs::read_to_string(path) {
            let pid = text.trim();
            let alive = !pid.is_empty()
                && std::process::Command::new("kill")
                    .args(["-0", pid])
                    .status()
                    .is_ok_and(|status| status.success());
            if alive {
                eprintln!("the stand is already running: pid {pid}");
                std::process::exit(3);
            }
        }
        std::fs::write(path, std::process::id().to_string()).expect("lock");
        Lock(path.to_path_buf())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn label(path: &str) -> String {
    if path.contains("/corpus-private/prod/") {
        return Path::new(path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    path.to_string()
}

/// The fields of a CSV line (a field in quotes — with commas).
fn fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut field)),
            c => field.push(c),
        }
    }
    out.push(field);
    out
}

fn quote(text: &str) -> String {
    if text.contains([',', '"', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// The finished pairs (file, edit); torn lines are dropped and the file is rewritten.
fn done(path: &Path) -> BTreeSet<(String, String)> {
    done_with(path, HEADER, FIELDS)
}

/// The same for a kind with its own header.
fn done_with(path: &Path, header: &str, width: usize) -> BTreeSet<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        std::fs::write(path, format!("{header}\n")).expect("csv");
        return BTreeSet::new();
    };
    let mut keep = vec![header.to_string()];
    let mut done = BTreeSet::new();
    for line in text.lines().skip(1) {
        let row = fields(line);
        if row.len() == width && text.contains(&format!("{line}\n")) {
            done.insert((row[0].clone(), row[1].clone()));
            keep.push(line.to_string());
        }
    }
    std::fs::write(path, keep.join("\n") + "\n").expect("csv");
    done
}

/// What the model reads of a page.
#[derive(Clone, Debug, PartialEq)]
struct Facts {
    id: ObjId,
    boxes: Vec<[f64; 4]>,
    rotate: u16,
    user_unit: f64,
    /// The effective resources: an equal dictionary (the holder may change after a transfer).
    resources: Dict,
    contents: Option<Object>,
    annots: Option<Object>,
}

const KINDS: [BoxKind; 5] = [
    BoxKind::Media,
    BoxKind::Crop,
    BoxKind::Bleed,
    BoxKind::Trim,
    BoxKind::Art,
];

fn facts(doc: &Document) -> Result<Vec<Facts>, Error> {
    let mut out = Vec::with_capacity(doc.page_count());
    for number in 1..=doc.page_count() {
        let page = doc.page(number).expect("number")?;
        let mut boxes = Vec::new();
        for kind in KINDS {
            let r = page.effective(kind)?.value;
            boxes.push([r.left, r.bottom, r.right, r.top]);
        }
        let id = page
            .id()
            .ok_or_else(|| Error::new(ifpdf_model::ErrorKind::Unsupported, "direct page"))?;
        out.push(Facts {
            id,
            boxes,
            rotate: page.rotate(),
            user_unit: page.user_unit(),
            resources: page.resources().dict().clone(),
            contents: page.dict().get(b"Contents").cloned(),
            annots: page.dict().get(b"Annots").cloned(),
        });
    }
    Ok(out)
}

/// The tree by the public dictionaries: the parent of a page and of a node, the children of a node.
struct Shape {
    parent: BTreeMap<ObjId, ObjId>,
    kids: BTreeMap<ObjId, Vec<ObjId>>,
    root: ObjId,
}

fn dict(doc: &Document, id: ObjId) -> Option<Dict> {
    match &doc.get(id).ok()??.body {
        Body::Object(Object::Dict(dict)) => Some(dict.clone()),
        _ => None,
    }
}

fn resolve(doc: &Document, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match &doc.get(*id).ok()??.body {
            Body::Object(object) => Some(object.clone()),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

/// The nodes and parents; `None` — a direct dictionary or a repeat (the edit refuses).
fn shape(doc: &Document) -> Option<Shape> {
    let root = doc.catalog().get(b"Pages")?.as_ref_id()?;
    let mut parent = BTreeMap::new();
    let mut kids = BTreeMap::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let node_dict = dict(doc, node)?;
        let is_node = node_dict.get(b"Type").and_then(Object::as_name) == Some(b"Pages");
        if !is_node {
            continue;
        }
        let items = match node_dict.get(b"Kids").map(|kids| resolve(doc, kids)) {
            Some(Some(Object::Array(items))) => items,
            _ => Vec::new(),
        };
        let mut list = Vec::new();
        for item in items {
            let id = item.as_ref_id()?;
            if parent.insert(id, node).is_some() {
                return None;
            }
            list.push(id);
            stack.push(id);
        }
        kids.insert(node, list);
    }
    Some(Shape { parent, kids, root })
}

impl Shape {
    fn chain(&self, node: ObjId) -> Vec<ObjId> {
        let mut out = vec![node];
        let mut current = node;
        while let Some(parent) = self.parent.get(&current) {
            out.push(*parent);
            current = *parent;
        }
        out
    }

    fn leaves(&self, node: ObjId) -> usize {
        match self.kids.get(&node) {
            Some(kids) => kids.iter().map(|kid| self.leaves(*kid)).sum(),
            None => 1,
        }
    }
}

struct Row {
    status: String,
    edit_ms: f64,
    save_ms: f64,
    size_out: usize,
    changed: String,
    untouched: String,
    warnings: String,
}

impl Row {
    fn status(status: impl Into<String>) -> Row {
        Row {
            status: status.into(),
            edit_ms: 0.0,
            save_ms: 0.0,
            size_out: 0,
            changed: String::new(),
            untouched: String::new(),
            warnings: String::new(),
        }
    }
}

fn warnings_text(warnings: &[Warning]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for warning in warnings {
        *counts.entry(warning.code).or_default() += 1;
    }
    counts
        .iter()
        .map(|(code, count)| format!("{code}:{count}"))
        .collect::<Vec<_>>()
        .join(";")
}

fn open(bytes: &[u8]) -> Result<Document, Error> {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default())
}

/// The in-use numbers of the source.
fn source_ids(doc: &Document) -> Vec<ObjId> {
    let Some(file) = doc.store().file() else {
        return Vec::new();
    };
    file.index()
        .entries
        .iter()
        .filter_map(|(num, entry)| match entry {
            Entry::Direct { r#gen, .. } => Some(ObjId::new(*num, *r#gen)),
            Entry::Packed { .. } => Some(ObjId::new(*num, 0)),
            _ => None,
        })
        .collect()
}

/// The same values; for a stream — the same dictionary and the same data bytes (the place in the
/// file is different).
fn same_body(a: &Body, b: &Body) -> bool {
    match (a, b) {
        (Body::Object(x), Body::Object(y)) => x == y,
        (Body::Stream(x), Body::Stream(y)) => x.dict == y.dict && *x.data == *y.data,
        _ => false,
    }
}

/// The untouched objects of the output — the same values as in the input. Except what a full save
/// drops by S1-25: linearization (`Summary::dropped`), the source `/ObjStm`s and the xref stream
/// sections.
fn untouched(
    input: &Document,
    output: &Document,
    changed: &BTreeSet<u32>,
    dropped: &[ObjId],
) -> String {
    let mut differ = 0usize;
    let mut checked = 0usize;
    let mut first = Vec::new();
    for id in source_ids(input) {
        if changed.contains(&id.num) {
            continue;
        }
        let Ok(Some(before)) = input.get(id) else {
            continue;
        };
        let service = matches!(&before.body, Body::Stream(stream)
            if matches!(stream.dict.get(b"Type").and_then(Object::as_name), Some(b"ObjStm" | b"XRef")));
        if service || dropped.contains(&id) {
            continue;
        }
        checked += 1;
        match output.get(id) {
            Ok(Some(after)) if same_body(&before.body, &after.body) => {}
            _ => {
                differ += 1;
                if first.len() < 5 {
                    first.push(id.num.to_string());
                }
            }
        }
    }
    if differ == 0 {
        format!("ok:{checked}")
    } else {
        format!("differ:{differ}/{checked}:{}", first.join(" "))
    }
}

fn pages_view(list: &str, out: &Path) {
    let csv = out.join("pages.csv");
    let done = done(&csv);
    let text = std::fs::read_to_string(list).expect("list");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&csv)
        .expect("csv");
    let mut totals: BTreeMap<String, (usize, f64, f64)> = BTreeMap::new();
    for path in text.lines().filter(|line| !line.is_empty()) {
        let name = label(path);
        if EDITS
            .iter()
            .all(|edit| done.contains(&(name.clone(), edit.to_string())))
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let rows = pages_file(&bytes);
        let mut lines = String::new();
        for (edit, row) in rows {
            let total = totals
                .entry(format!(
                    "{edit} {}",
                    row.status.split(':').next().unwrap_or("")
                ))
                .or_default();
            total.0 += 1;
            total.1 += row.edit_ms;
            total.2 += row.save_ms;
            // For `prod-*` — only codes: the text of an error could name the contents.
            let status = if name.starts_with("prod-") {
                row.status
                    .splitn(3, ':')
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(":")
            } else {
                row.status.clone()
            };
            lines.push_str(&format!(
                "{},{edit},{},{},{:.3},{:.3},{},{},{},{},{}\n",
                quote(&name),
                quote(&status),
                count_pages(&bytes),
                row.edit_ms,
                row.save_ms,
                bytes.len(),
                row.size_out,
                quote(&row.changed),
                quote(&row.untouched),
                quote(&row.warnings),
            ));
        }
        file.write_all(lines.as_bytes()).expect("csv");
        file.flush().expect("csv");
    }
    for (key, (count, edit, save)) in totals {
        eprintln!("{key}: {count} files, edit {edit:.1} ms, write {save:.1} ms");
    }
}

fn count_pages(bytes: &[u8]) -> usize {
    open(bytes).map_or(0, |doc| doc.page_count())
}

fn pages_file(bytes: &[u8]) -> Vec<(&'static str, Row)> {
    let input = match open(bytes) {
        Ok(doc) => doc,
        Err(error) => {
            return EDITS
                .iter()
                .map(|edit| (*edit, Row::status(format!("input:{}", error.code()))))
                .collect();
        }
    };
    let before = match facts(&input) {
        Ok(facts) => facts,
        Err(error) => {
            return EDITS
                .iter()
                .map(|edit| (*edit, Row::status(format!("input-page:{}", error.code()))))
                .collect();
        }
    };
    let shape = shape(&input);
    EDITS
        .iter()
        .map(|edit| {
            (
                *edit,
                pages_edit(bytes, &input, &before, shape.as_ref(), edit),
            )
        })
        .collect()
}

fn pages_edit(
    bytes: &[u8],
    input: &Document,
    before: &[Facts],
    shape: Option<&Shape>,
    edit: &str,
) -> Row {
    let n = before.len();
    if matches!(edit, "reorder" | "remove") && n < 2 {
        return Row::status("skip:one-page");
    }
    let Ok(mut doc) = open(bytes) else {
        return Row::status("input");
    };
    let parent = |id: ObjId| shape.and_then(|shape| shape.parent.get(&id).copied());
    let started = Instant::now();
    let mut expected: BTreeSet<ObjId> = BTreeSet::new();
    let result: Result<Vec<Warning>, Error> = match edit {
        "reorder" => {
            let order: Vec<usize> = (1..=n).rev().collect();
            for i in 0..n {
                let old = before[i].id;
                let new = before[n - 1 - i].id;
                if old != new {
                    expected.extend(parent(old));
                    if parent(new) != parent(old) {
                        expected.insert(new);
                    }
                }
            }
            doc.reorder_pages(&order).map(|edited| edited.warnings)
        }
        "remove" => {
            let numbers: Vec<usize> = (2..=n).step_by(2).collect();
            if let Some(shape) = shape {
                let mut removed: BTreeMap<ObjId, usize> = BTreeMap::new();
                for number in &numbers {
                    if let Some(node) = parent(before[number - 1].id) {
                        for ancestor in shape.chain(node) {
                            *removed.entry(ancestor).or_default() += 1;
                        }
                    }
                }
                for (node, count) in removed {
                    if node == shape.root || count < shape.leaves(node) {
                        expected.insert(node);
                    }
                }
            }
            doc.remove_pages(&numbers).map(|removed| removed.warnings)
        }
        "insert" => {
            let spec = PageSpec::new(rect_of(&before[0].boxes[0]));
            if let Some(shape) = shape {
                for id in [before[0].id, before[n - 1].id] {
                    if let Some(node) = parent(id) {
                        expected.extend(shape.chain(node));
                    }
                }
            }
            doc.insert_pages(1, &[spec])
                .and_then(|first| {
                    expected.extend(first);
                    doc.insert_pages(n + 2, &[spec])
                })
                .map(|last| {
                    expected.extend(last);
                    Vec::new()
                })
        }
        "rotate" => {
            expected.extend(before.iter().map(|facts| facts.id));
            let all: Vec<usize> = (1..=n).collect();
            doc.rotate(&all, 1).map(|edited| edited.warnings)
        }
        _ => {
            let mut edits = Vec::with_capacity(n);
            for (index, facts) in before.iter().enumerate() {
                let trim = shrink(&rect_of(&facts.boxes[1]));
                let value = trim_object(&trim);
                let own = input
                    .page(index + 1)
                    .and_then(Result::ok)
                    .and_then(|page| page.dict().get(b"TrimBox").cloned());
                if own != Some(value) {
                    expected.insert(facts.id);
                }
                edits.push(index + 1);
            }
            let values: Vec<_> = before
                .iter()
                .zip(edits)
                .map(|(facts, page)| (page, BoxKind::Trim, Some(shrink(&rect_of(&facts.boxes[1])))))
                .collect();
            doc.set_boxes(&values).map(|edited| edited.warnings)
        }
    };
    let edit_ms = started.elapsed().as_secs_f64() * 1000.0;
    let warnings = match result {
        Ok(warnings) => warnings,
        Err(error) => {
            let mut row = Row::status(format!("error:{}:{}", error.code(), error.message));
            row.edit_ms = edit_ms;
            if shape.is_none() && error.kind == ifpdf_model::ErrorKind::Unsupported {
                row.status = format!("unsupported:{}", error.message);
            }
            return row;
        }
    };
    let changed: BTreeSet<ObjId> = doc.store().changed().collect();
    let changed_text = if shape.is_some() && changed == expected {
        format!("ok:{}", changed.len())
    } else {
        format!("differ:{}/{}", changed.len(), expected.len())
    };
    let started = Instant::now();
    let saved = match doc.save(&SaveOptions::default()) {
        Ok(saved) => saved,
        Err(error) => return Row::status(format!("save:{}:{}", error.code(), error.message)),
    };
    let save_ms = started.elapsed().as_secs_f64() * 1000.0;
    let output = match open(&saved.bytes) {
        Ok(doc) => doc,
        Err(error) => return Row::status(format!("reopen:{}:{}", error.code(), error.message)),
    };
    let after = match facts(&output) {
        Ok(facts) => facts,
        Err(error) => return Row::status(format!("reopen-page:{}", error.code())),
    };
    let numbers: BTreeSet<u32> = changed.iter().map(|id| id.num).collect();
    let untouched = untouched(
        input,
        &output,
        &numbers,
        &saved.summary.dropped.linearization,
    );
    let check = check(edit, before, &after);
    let ok = check.is_none() && changed_text.starts_with("ok") && untouched.starts_with("ok");
    Row {
        status: match check {
            Some(what) => format!("mismatch:{what}"),
            None if ok => "ok".to_string(),
            None => "mismatch:changed-or-untouched".to_string(),
        },
        edit_ms,
        save_ms,
        size_out: saved.bytes.len(),
        changed: changed_text,
        untouched,
        warnings: warnings_text(&warnings),
    }
}

fn rect_of(values: &[f64; 4]) -> Rect {
    Rect {
        left: values[0],
        bottom: values[1],
        right: values[2],
        top: values[3],
    }
}

/// A box shrunk by 1 pt on each side where the side is longer than 2 pt.
fn shrink(rect: &Rect) -> Rect {
    let mut out = *rect;
    if rect.right - rect.left > 2.0 {
        out.left += 1.0;
        out.right -= 1.0;
    }
    if rect.top - rect.bottom > 2.0 {
        out.bottom += 1.0;
        out.top -= 1.0;
    }
    out
}

/// The array that an edit writes (R17).
fn trim_object(rect: &Rect) -> Object {
    let number = |value: f64| {
        if value.fract() == 0.0 && value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX) {
            Object::Int(value as i64)
        } else {
            ifpdf_model::Real::new(value).map_or(Object::Null, Object::Real)
        }
    };
    Object::Array(vec![
        number(rect.left),
        number(rect.bottom),
        number(rect.right),
        number(rect.top),
    ])
}

/// A check of the output by the own model; `None` — all as expected.
fn check(edit: &str, before: &[Facts], after: &[Facts]) -> Option<String> {
    let n = before.len();
    match edit {
        "reorder" => {
            if after.len() != n {
                return Some("count".into());
            }
            (0..n)
                .find(|i| after[*i] != before[n - 1 - i])
                .map(|i| format!("page{}", i + 1))
        }
        "remove" => {
            let kept: Vec<&Facts> = before
                .iter()
                .enumerate()
                .filter(|(index, _)| index % 2 == 0)
                .map(|(_, facts)| facts)
                .collect();
            if after.len() != kept.len() {
                return Some("count".into());
            }
            (0..kept.len())
                .find(|i| &after[*i] != kept[*i])
                .map(|i| format!("page{}", i + 1))
        }
        "insert" => {
            if after.len() != n + 2 {
                return Some("count".into());
            }
            let media = before[0].boxes[0];
            for new in [&after[0], &after[n + 1]] {
                if new.boxes.iter().any(|b| *b != media)
                    || new.rotate != 0
                    || new.contents.is_some()
                {
                    return Some("new-page".into());
                }
            }
            (0..n)
                .find(|i| after[i + 1] != before[*i])
                .map(|i| format!("page{}", i + 1))
        }
        "rotate" => {
            if after.len() != n {
                return Some("count".into());
            }
            (0..n)
                .find(|i| {
                    let mut expected = before[*i].clone();
                    expected.rotate = (expected.rotate + 90) % 360;
                    after[*i] != expected
                })
                .map(|i| format!("page{}", i + 1))
        }
        _ => {
            if after.len() != n {
                return Some("count".into());
            }
            (0..n)
                .find(|i| {
                    let mut expected = before[*i].clone();
                    let trim = shrink(&rect_of(&expected.boxes[1]));
                    expected.boxes[3] = [trim.left, trim.bottom, trim.right, trim.top];
                    after[*i] != expected
                })
                .map(|i| format!("page{}", i + 1))
        }
    }
}

// ---------- common to the kinds 'annotations' and 'span': own render and the gs raster ----------

const DPI: u32 = 36;
const GS: &str = "/opt/homebrew/bin/gs";

/// The plates of a page by name; a render refusal — the code.
type Planes = Result<Vec<(Vec<u8>, Vec<u8>)>, String>;

/// Own render of a page as a 'draft': the not-ready is skipped the same way for the input and the
/// output, a refusal — only limits and model errors.
fn own_planes(doc: &Document, number: usize) -> Planes {
    own_render(doc, number).0
}

/// The same, and whether the 'draft' was drawn (the not-ready skipped).
fn own_render(doc: &Document, number: usize) -> (Planes, bool) {
    let page = match doc.page(number) {
        Some(Ok(page)) => page,
        Some(Err(e)) => return (Err(e.code().to_string()), false),
        None => return (Err("номер".into()), false),
    };
    let mut options = ifpdf_render::Options::new(DPI);
    // The comparison with gs is in the gs set-up (brief S1-50, part 1, 'Infrastructure' (b)).
    options.bpc = true;
    options.draft = true;
    match ifpdf_render::render(doc, &page, &options) {
        Ok(rendered) => {
            let draft = !rendered.skipped.is_empty();
            (Ok(planes_of(&rendered.plates)), draft)
        }
        Err(e) => (Err(e.code().to_string()), false),
    }
}

fn planes_of(plates: &ifpdf_render::Plates) -> Vec<(Vec<u8>, Vec<u8>)> {
    plates
        .planes
        .iter()
        .map(|plane| {
            let samples = match &plane.samples {
                ifpdf_render::Samples::U8(v) => v.clone(),
                ifpdf_render::Samples::U16(v) => v.iter().map(|x| (x >> 8) as u8).collect(),
            };
            (plane.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// The count of a side's comparisons: ok (strict comparison), the same refusal for the input and
/// the output, comparison with the base (the strict one failed, [`compare_with_base`] passed),
/// other divergences (the first 3).
#[derive(Default)]
struct Tally {
    ok: usize,
    refused: usize,
    base: Vec<String>,
    mismatched: Vec<String>,
}

impl Tally {
    /// `result`: `Ok(None)` — strict comparison, `Ok(Some(why))` — by the base.
    fn add(
        &mut self,
        number: usize,
        result: Result<Option<String>, String>,
        input_refused: bool,
        kind: &dyn Fn() -> &'static str,
    ) {
        let at = |what: &str| match kind() {
            "" => format!("p{number}:{what}"),
            kind => format!("p{number}:{kind}:{what}"),
        };
        match result {
            Ok(None) if input_refused => self.refused += 1,
            Ok(None) => self.ok += 1,
            Ok(Some(why)) => self.base.push(at(&why)),
            Err(what) => self.mismatched.push(at(&what)),
        }
    }

    fn text(&self) -> String {
        let mut out = format!("ok:{};refused-same:{}", self.ok, self.refused);
        for (label, list) in [("base", &self.base), ("mismatch", &self.mismatched)] {
            if !list.is_empty() {
                let first: Vec<&str> = list.iter().take(3).map(String::as_str).collect();
                out.push_str(&format!(";{label}:{}:{}", list.len(), first.join(" ")));
            }
        }
        out
    }
}

/// The gs `tiffsep -r36` raster of a page (the `gsref` cache): plates by name.
struct Gs {
    cache: gsref::Cache,
    tmp: PathBuf,
}

impl Gs {
    fn open(out: &Path) -> Option<Gs> {
        if !Path::new(GS).exists() {
            return None;
        }
        let root = gsref::cli::cache_root(None).ok()?;
        let cache = gsref::Cache::open(&root, Path::new(GS), gsref::Options::default()).ok()?;
        let tmp = out.join("tmp");
        std::fs::create_dir_all(&tmp).ok()?;
        Some(Gs { cache, tmp })
    }

    fn input(&self, path: Option<&str>, bytes: &[u8]) -> gsref::Input {
        let sha256 = gsref::sha256(bytes);
        let path = match path {
            Some(path) => PathBuf::from(path),
            None => {
                let path = self.tmp.join(format!("{}.pdf", gsref::hex(&sha256)));
                if !path.exists() {
                    std::fs::write(&path, bytes).expect("gs file");
                }
                path
            }
        };
        gsref::Input {
            path,
            label: None,
            sha256,
            tags: Vec::new(),
        }
    }

    fn planes(&self, input: &gsref::Input, page: usize) -> Planes {
        let recipe = gsref::Recipe::new(gsref::Device::Tiffsep, DPI);
        let (rendered, _) = gsref::reference(&self.cache, input, page as u32, &recipe)
            .map_err(|e| format!("gs:{e:?}").chars().take(60).collect::<String>())?;
        Ok(rendered
            .plates
            .into_iter()
            .map(|plane| {
                let samples = match plane.ink {
                    gsref::Samples::U8(v) => v,
                    gsref::Samples::U16(v) => v.iter().map(|x| (x >> 8) as u8).collect(),
                };
                (plane.name, samples)
            })
            .collect())
    }

    fn clean(&self) {
        if let Ok(entries) = std::fs::read_dir(&self.tmp) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

// ---------- kind 'annotations' (part 3b, A6) ----------

const ANNOTS_HEADER: &str =
    "file,edit,status,pages,annotated,removed,edit_ms,changed,untouched,warnings,gs";
const ANNOTS_FIELDS: usize = 11;

/// RGB of the gs pages `png16m -r36 -dShowAcroForm=false` (and `-dShowAnnots=false`): a file
/// `p<N>.png` per page, one process per document.
fn gs_rgb(
    path: &Path,
    pages: usize,
    show_annots: bool,
    dir: &Path,
) -> Result<Vec<Vec<u8>>, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(GS);
    command.args([
        "-q",
        "-dSAFER",
        "-dBATCH",
        "-dNOPAUSE",
        "-r36",
        "-sDEVICE=png16m",
        "-dShowAcroForm=false",
    ]);
    if !show_annots {
        command.arg("-dShowAnnots=false");
    }
    command.arg(format!("-sOutputFile={}/p%d.png", dir.display()));
    command.arg(path);
    let status = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("gs:{status}"));
    }
    let mut out = Vec::with_capacity(pages);
    for k in 1..=pages {
        let data = std::fs::read(dir.join(format!("p{k}.png"))).map_err(|_| format!("p{k}"))?;
        let image = gsref::read::png(&data, 1 << 28).map_err(|e| format!("png:{e:?}"))?;
        let rendered = image.into_rgb().ok_or("gray")?;
        let mut pixels = Vec::new();
        for plane in rendered.rgb.unwrap_or_default() {
            if let gsref::Samples::U8(v) = plane.ink {
                pixels.extend(v);
            }
        }
        out.push(pixels);
    }
    Ok(out)
}

fn annots_view(list: &str, out: &Path) {
    let csv = out.join("annots.csv");
    let done = done_with(&csv, ANNOTS_HEADER, ANNOTS_FIELDS);
    let text = std::fs::read_to_string(list).expect("list");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&csv)
        .expect("csv");
    let tmp = out.join("tmp-annots");
    for path in text.lines().filter(|line| !line.is_empty()) {
        let name = label(path);
        if done.contains(&(name.clone(), "remove".to_string())) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let row = annots_file(path, &bytes, &tmp);
        let status = if name.starts_with("prod-") {
            row[0].splitn(3, ':').take(2).collect::<Vec<_>>().join(":")
        } else {
            row[0].clone()
        };
        let mut line = format!("{},remove,{}", quote(&name), quote(&status));
        for field in &row[1..] {
            line.push(',');
            line.push_str(&quote(field));
        }
        file.write_all(format!("{line}\n").as_bytes()).expect("csv");
        file.flush().expect("csv");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The fields of a line after `edit`: status, pages, annotated, removed, edit_ms, changed,
/// untouched, warnings, gs.
fn annots_file(path: &str, bytes: &[u8], tmp: &Path) -> Vec<String> {
    let row = |status: String| {
        let mut row = vec![status];
        row.extend(std::iter::repeat_n(String::new(), ANNOTS_FIELDS - 3));
        row
    };
    let input = match open(bytes) {
        Ok(doc) => doc,
        Err(error) => return row(format!("input:{}", error.code())),
    };
    let n = input.page_count();
    let annotated: Vec<usize> = (1..=n)
        .filter(|k| {
            input
                .page(*k)
                .and_then(Result::ok)
                .is_some_and(|page| page.dict().get(b"Annots").is_some())
        })
        .collect();
    if annotated.is_empty() {
        return row("skip:no-annots".into());
    }
    let Ok(mut doc) = open(bytes) else {
        return row("input".into());
    };
    let started = Instant::now();
    let result = doc.edit_pages(|edit| {
        let mut removed = 0usize;
        let mut warnings = Vec::new();
        let mut touched = Vec::new();
        for &page in &annotated {
            let before = removed;
            loop {
                let list = edit.annots(page)?;
                let Some(first) = list.first() else {
                    break;
                };
                let gone = edit.remove_annotation(page, *first)?;
                warnings.extend(gone.warnings);
                removed += 1;
            }
            if removed > before {
                touched.push(page);
            }
        }
        Ok((removed, warnings, touched))
    });
    let edit_ms = started.elapsed().as_secs_f64() * 1000.0;
    let (removed, warnings, touched) = match result {
        Ok(done) => done,
        Err(error) => return row(format!("error:{}:{}", error.code(), error.message)),
    };
    // The expected edits — the page dictionaries where something is removed (an empty `/Annots` is
    // not edited).
    let pages: BTreeSet<ObjId> = touched
        .iter()
        .filter_map(|k| input.page(*k).and_then(Result::ok).and_then(|p| p.id()))
        .collect();
    let changed: BTreeSet<ObjId> = doc.store().changed().collect();
    let changed_text = if changed == pages {
        format!("ok:{}", changed.len())
    } else {
        format!("differ:{}/{}", changed.len(), pages.len())
    };
    let saved = match doc.save(&SaveOptions::default()) {
        Ok(saved) => saved,
        Err(error) => return row(format!("save:{}:{}", error.code(), error.message)),
    };
    let output = match open(&saved.bytes) {
        Ok(doc) => doc,
        Err(error) => return row(format!("reopen:{}:{}", error.code(), error.message)),
    };
    let left = touched
        .iter()
        .filter(|k| {
            output
                .page(**k)
                .and_then(Result::ok)
                .is_some_and(|page| page.dict().get(b"Annots").is_some())
        })
        .count();
    let numbers: BTreeSet<u32> = changed.iter().map(|id| id.num).collect();
    let untouched = untouched(
        &input,
        &output,
        &numbers,
        &saved.summary.dropped.linearization,
    );
    // gs: the output with annotations = the input without annotations (the /AcroForm handling is
    // off in both).
    let gs = if Path::new(GS).exists() {
        let written = tmp.join("out.pdf");
        let _ = std::fs::create_dir_all(tmp);
        std::fs::write(&written, &saved.bytes[..]).expect("output");
        let before = gs_rgb(Path::new(path), n, false, &tmp.join("in"));
        let after = gs_rgb(&written, n, true, &tmp.join("out"));
        match (before, after) {
            (Ok(before), Ok(after)) => {
                let differ: Vec<String> = (0..n)
                    .filter(|k| before[*k] != after[*k])
                    .map(|k| format!("p{}", k + 1))
                    .collect();
                if differ.is_empty() {
                    format!("ok:{n}")
                } else {
                    format!(
                        "differ:{}:{}",
                        differ.len(),
                        differ[..differ.len().min(3)].join(" ")
                    )
                }
            }
            (Err(e), _) | (_, Err(e)) => format!("gs-error:{e}"),
        }
    } else {
        String::new()
    };
    let ok = changed_text.starts_with("ok")
        && untouched.starts_with("ok")
        && left == 0
        && (gs.is_empty() || gs.starts_with("ok"));
    vec![
        if ok { "ok".into() } else { "mismatch".into() },
        n.to_string(),
        annotated.len().to_string(),
        removed.to_string(),
        format!("{edit_ms:.3}"),
        changed_text,
        untouched,
        warnings_text(&warnings),
        gs,
    ]
}

// ---------- kind 'span' (part 4, A6) ----------

const SPAN_HEADER: &str = "file,edit,status,pages,run_pages,edit_ms,save_ms,size_in,size_out,\
                           streams,inserted,unsupported,changed,untouched,warnings,own,gs";
const SPAN_FIELDS: usize = 17;

/// The places of the operators with operands of a page (no repeats): `None` — the interpreter did
/// not run the page.
fn operator_starts(doc: &Document, number: usize) -> Option<Vec<ifpdf_content::Pos>> {
    struct Starts(BTreeSet<ifpdf_content::Pos>);
    impl ifpdf_content::Sink for Starts {
        fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> ifpdf_content::Flow {
            if !op.operands.is_empty() {
                self.0.insert(op.span.from);
            }
            ifpdf_content::Flow::Continue
        }
    }
    let page = doc.page(number)?.ok()?;
    let interpreter =
        ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default()).ok()?;
    let mut sink = Starts(BTreeSet::new());
    interpreter.value.run(&page, &mut sink).ok()?;
    Some(sink.0.into_iter().collect())
}

/// The decompressed data of a stream.
fn stream_data(doc: &Document, id: ObjId) -> Option<Vec<u8>> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 30);
    doc.decode(stream, 1 << 30, &mut work, |block| {
        out.extend_from_slice(block)
    })
    .ok()?;
    Some(out)
}

fn span_view(list: &str, out: &Path) {
    let csv = out.join("span.csv");
    let done = done_with(&csv, SPAN_HEADER, SPAN_FIELDS);
    let text = std::fs::read_to_string(list).expect("list");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&csv)
        .expect("csv");
    let gs = Gs::open(out);
    for (index, path) in text.lines().filter(|line| !line.is_empty()).enumerate() {
        let name = label(path);
        if done.contains(&(name.clone(), "object".to_string())) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let with_gs = gs
            .as_ref()
            .filter(|_| name.starts_with("prod-") || index % 10 == 0);
        let mut lines = String::new();
        for (edit, row) in span_file(path, &bytes, with_gs) {
            let status = if name.starts_with("prod-") {
                row[0].splitn(3, ':').take(2).collect::<Vec<_>>().join(":")
            } else {
                row[0].clone()
            };
            let mut line = format!("{},{edit},{}", quote(&name), quote(&status));
            for field in &row[1..] {
                line.push(',');
                line.push_str(&quote(field));
            }
            lines.push_str(&line);
            lines.push('\n');
        }
        file.write_all(lines.as_bytes()).expect("csv");
        file.flush().expect("csv");
        if let Some(gs) = &gs {
            gs.clean();
        }
    }
}

/// The lines of a file: `object` (all pages, `Scope::Object`) and, for a file with a shared
/// `/Contents` part, `page` (`Scope::Page` on the first such page).
fn span_file(path: &str, bytes: &[u8], gs: Option<&Gs>) -> Vec<(&'static str, Vec<String>)> {
    let fail = |status: String| {
        let mut row = vec![status];
        row.extend(std::iter::repeat_n(String::new(), SPAN_FIELDS - 3));
        vec![("object", row)]
    };
    let input = match open(bytes) {
        Ok(doc) => doc,
        Err(error) => return fail(format!("input:{}", error.code())),
    };
    let n = input.page_count();
    let starts: Vec<Option<Vec<ifpdf_content::Pos>>> =
        (1..=n).map(|k| operator_starts(&input, k)).collect();
    let run_pages = starts.iter().filter(|s| s.is_some()).count();
    let own_in: Vec<Planes> = (1..=n).map(|k| own_planes(&input, k)).collect();
    let gs_in: Option<(gsref::Input, Vec<Planes>)> = gs.map(|gs| {
        let source = gs.input(Some(path), bytes);
        let planes = (1..=n).map(|k| gs.planes(&source, k)).collect();
        (source, planes)
    });
    let mut rows = Vec::new();
    // The shared `/Contents` parts: the first page whose part is also on another page.
    let mut owners: BTreeMap<ObjId, BTreeSet<usize>> = BTreeMap::new();
    for k in 1..=n {
        if let Some(Ok(page)) = input.page(k)
            && let Ok(parts) = page.contents()
        {
            for part in parts.value.iter().filter_map(|part| part.id()) {
                owners.entry(part).or_default().insert(k);
            }
        }
    }
    let shared_page = (1..=n).find(|k| {
        owners
            .values()
            .any(|pages| pages.len() > 1 && pages.contains(k))
    });
    for (edit, only) in [("object", None), ("page", shared_page)] {
        if edit == "page" && only.is_none() {
            continue;
        }
        rows.push((
            edit,
            span_edit(
                bytes,
                &input,
                &starts,
                &own_in,
                gs.zip(gs_in.as_ref()),
                only,
                run_pages,
            ),
        ));
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn span_edit(
    bytes: &[u8],
    input: &Document,
    starts: &[Option<Vec<ifpdf_content::Pos>>],
    own_in: &[Planes],
    gs: Option<(&Gs, &(gsref::Input, Vec<Planes>))>,
    only: Option<usize>,
    run_pages: usize,
) -> Vec<String> {
    use ifpdf_content::edit::{Rewrite, Scope};
    let n = input.page_count();
    let mut row = vec![String::new(); SPAN_FIELDS - 2];
    row[1] = n.to_string();
    row[2] = run_pages.to_string();
    row[5] = bytes.len().to_string();
    let Ok(mut doc) = open(bytes) else {
        row[0] = "input".into();
        return row;
    };
    let started = Instant::now();
    let mut inserted = 0usize;
    let mut unsupported = 0usize;
    let mut warnings = Vec::new();
    // The expected data: per stream — the places of the insertions.
    let mut expected: BTreeMap<ObjId, BTreeSet<u64>> = BTreeMap::new();
    let mut failed = None;
    for (k, list) in starts.iter().enumerate() {
        let number = k + 1;
        if only.is_some_and(|page| page != number) {
            continue;
        }
        let Some(list) = list else {
            continue;
        };
        let mut rewrite = Rewrite::new();
        let mut count = 0usize;
        let mut places = Vec::new();
        for pos in list {
            let scope = match (only, pos.stream) {
                (None, _) => Scope::Object,
                (Some(page), ifpdf_content::StreamRef::Contents { .. }) => Scope::Page(page),
                (Some(_), _) => continue,
            };
            let id = pos.stream.id();
            // A form stream already edited by another page — the places are the same: do not
            // repeat.
            if only.is_none()
                && expected
                    .get(&id)
                    .is_some_and(|set| set.contains(&pos.offset))
            {
                continue;
            }
            rewrite.insert(scope, *pos, b" ".to_vec());
            places.push((id, pos.offset));
            count += 1;
        }
        if count == 0 {
            continue;
        }
        match rewrite.apply(&mut doc, &ifpdf_model::EditOptions::default()) {
            Ok(done) => {
                inserted += count;
                warnings.extend(done.warnings);
                for (id, offset) in places {
                    expected.entry(id).or_default().insert(offset);
                }
            }
            Err(error) if error.kind == ifpdf_model::ErrorKind::Unsupported => unsupported += 1,
            Err(error) => {
                failed = Some(format!("error:{}:{}", error.code(), error.message));
                break;
            }
        }
    }
    row[3] = format!("{:.3}", started.elapsed().as_secs_f64() * 1000.0);
    row[8] = inserted.to_string();
    row[9] = unsupported.to_string();
    row[12] = warnings_text(&warnings);
    if let Some(failed) = failed {
        row[0] = failed;
        return row;
    }
    let changed: BTreeSet<ObjId> = doc.store().changed().collect();
    let sources: BTreeSet<ObjId> = source_ids(input).into_iter().collect();
    let pages: BTreeSet<ObjId> = (1..=n)
        .filter_map(|k| input.page(k).and_then(Result::ok).and_then(|p| p.id()))
        .collect();
    let info = input
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id);
    let started = Instant::now();
    let saved = match doc.save(&SaveOptions::default()) {
        Ok(saved) => saved,
        Err(error) => {
            row[0] = format!("save:{}:{}", error.code(), error.message);
            return row;
        }
    };
    row[4] = format!("{:.3}", started.elapsed().as_secs_f64() * 1000.0);
    row[6] = saved.bytes.len().to_string();
    let output = match open(&saved.bytes) {
        Ok(doc) => doc,
        Err(error) => {
            row[0] = format!("reopen:{}:{}", error.code(), error.message);
            return row;
        }
    };
    // The output streams — the input with spaces at the expected places (the copy of `Scope::Page`
    // has a new number in the place of the page's part).
    let mut streams_ok = true;
    let mut copies = 0usize;
    for (id, places) in &expected {
        let Some(before) = stream_data(input, *id) else {
            streams_ok = false;
            continue;
        };
        let mut want = Vec::with_capacity(before.len() + places.len());
        let mut at = 0usize;
        for place in places {
            let place = *place as usize;
            want.extend_from_slice(before.get(at..place).unwrap_or_default());
            want.push(b' ');
            at = place;
        }
        want.extend_from_slice(before.get(at..).unwrap_or_default());
        let target = match only {
            Some(page) => {
                let before_parts: Vec<ObjId> = input
                    .page(page)
                    .and_then(Result::ok)
                    .and_then(|p| p.contents().ok())
                    .map(|c| c.value.iter().filter_map(|part| part.id()).collect())
                    .unwrap_or_default();
                let after_parts: Vec<ObjId> = output
                    .page(page)
                    .and_then(Result::ok)
                    .and_then(|p| p.contents().ok())
                    .map(|c| c.value.iter().filter_map(|part| part.id()).collect())
                    .unwrap_or_default();
                match before_parts.iter().position(|part| part == id) {
                    Some(at) => after_parts.get(at).copied(),
                    None => Some(*id),
                }
            }
            None => Some(*id),
        };
        if target.is_some_and(|target| target != *id) {
            copies += 1;
        }
        if target.and_then(|target| stream_data(&output, target)) != Some(want) {
            streams_ok = false;
        }
    }
    row[7] = format!(
        "{}{}",
        expected.len(),
        if copies > 0 {
            format!(";copies:{copies}")
        } else {
            String::new()
        }
    );
    let old: BTreeSet<ObjId> = changed.intersection(&sources).copied().collect();
    let changed_ok = old
        .iter()
        .all(|id| expected.contains_key(id) || pages.contains(id) || Some(*id) == info);
    row[10] = if changed_ok && streams_ok {
        format!("ok:{}", changed.len())
    } else {
        format!("differ:streams-{streams_ok}:changed-{changed_ok}")
    };
    let numbers: BTreeSet<u32> = changed.iter().map(|id| id.num).collect();
    row[11] = untouched(
        input,
        &output,
        &numbers,
        &saved.summary.dropped.linearization,
    );
    // Render: the same picture on all pages.
    let mut own = Tally::default();
    for k in 1..=n {
        let got = own_planes(&output, k);
        let result = match (&own_in[k - 1], &got) {
            (Err(a), Err(b)) if a == b => Ok(()),
            (Ok(a), Ok(b)) if a == b => Ok(()),
            _ => Err("render".to_string()),
        };
        own.add(k, result.map(|()| None), own_in[k - 1].is_err(), &|| "");
    }
    row[13] = own.text();
    let mut gs_ok = true;
    if let Some((gs, (_, planes))) = gs {
        let target = gs.input(None, &saved.bytes);
        let mut tally = Tally::default();
        for k in 1..=n {
            let got = gs.planes(&target, k);
            let result = match (&planes[k - 1], &got) {
                (Err(a), Err(b)) if a == b => Ok(()),
                (Ok(a), Ok(b)) if a == b => Ok(()),
                _ => Err("render".to_string()),
            };
            tally.add(k, result.map(|()| None), planes[k - 1].is_err(), &|| "");
        }
        gs_ok = tally.mismatched.is_empty();
        row[14] = tally.text();
    }
    let ok = row[10].starts_with("ok")
        && row[11].starts_with("ok")
        && own.mismatched.is_empty()
        && gs_ok;
    row[0] = if ok { "ok".into() } else { "mismatch".into() };
    row
}
