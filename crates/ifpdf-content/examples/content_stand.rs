//! Interpreter stand on the corpus (check A5 of brief S1-12).
//!
//! Run: `cargo run --release -p ifpdf-content --example content_stand -- [--seps <jsonl>] <list> >
//! result.csv`. The list holds lines 'path' or 'path<TAB>label'; the label is written to the CSV
//! instead of the path. The stand does not run gs: `--seps` is the list of gs plates
//! (`docs/tasks/S1-12/method/corpus_gs.py`), one line per page.
//!
//! On every page: `run` with a counting sink that checks the invariants (every `enter` is closed by
//! `leave`; spans lie within the stream bounds; operator spans of one stream do not overlap and
//! ascend within one entry into a region), and `inks`: `Outcome::inks`, `warnings` and `features`
//! equal those of `run` (`inks` executes the soft mask groups, R3 item 7 of brief S1-20). Spot
//! colourant names and gs texts are not written to the CSV.
//! Time goes to stderr.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ifpdf_content::{
    Feature, Flow, Interpreter, Operator, Options, Outcome, Paint, Pos, Scope, Sink, Span,
    StreamRef,
};
use ifpdf_cos::filter::Work;
use ifpdf_model::{Bytes, Document, Limits, Name, ObjId};

/// More spot colourants than this: no gs reference (`-dMaxSpots`).
const MAX_SPOTS: usize = 60;

/// gs line of one page.
#[derive(Clone, Debug, Default)]
struct GsPage {
    code: i64,
    spots: Vec<Vec<u8>>,
    complains: bool,
}

/// Counting sink that checks the invariants.
struct Checker<'d> {
    doc: &'d Document,
    lengths: &'d mut BTreeMap<ObjId, Option<u64>>,
    /// The last end of an operator span per stream, for every entry into a region.
    stack: Vec<BTreeMap<StreamRef, Pos>>,
    violations: Vec<String>,
}

impl Checker<'_> {
    fn length(&mut self, id: ObjId) -> Option<u64> {
        if let Some(found) = self.lengths.get(&id) {
            return *found;
        }
        let length = (|| {
            let parsed = self.doc.get(id).ok()??;
            let ifpdf_model::Body::Stream(stream) = &parsed.body else {
                return None;
            };
            let mut total = 0u64;
            let mut work = Work::new(usize::MAX);
            self.doc
                .decode(stream, usize::MAX, &mut work, |block| {
                    total += block.len() as u64
                })
                .ok()?;
            Some(total)
        })();
        self.lengths.insert(id, length);
        length
    }

    fn bounds(&mut self, span: &Span) {
        for pos in [span.from, span.to] {
            if let Some(length) = self.length(pos.stream.id())
                && pos.offset > length
            {
                self.violations
                    .push("span beyond the stream boundary".into());
            }
        }
        if span.to < span.from {
            self.violations.push("span backwards".into());
        }
    }
}

impl Sink for Checker<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let span = op.span;
        self.bounds(&span);
        if let Some(last) = self.stack.last_mut() {
            let stream = span.from.stream;
            if let Some(previous) = last.get(&stream)
                && span.from < *previous
            {
                self.violations
                    .push("spans of the operators overlap or do not ascend".into());
            }
            last.insert(stream, span.to);
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        for span in paint.spans {
            self.bounds(span);
        }
        Flow::Continue
    }

    fn enter(&mut self, _: &Scope<'_>) -> Flow {
        self.stack.push(BTreeMap::new());
        Flow::Continue
    }

    fn leave(&mut self, _: &Scope<'_>) {
        if self.stack.pop().is_none() {
            self.violations.push("leave without enter".into());
        }
    }
}

/// Result for a file.
#[derive(Default)]
struct Row {
    opened: bool,
    open_error: String,
    pages: usize,
    errors: usize,
    error_code: String,
    error_text: String,
    repairs: usize,
    drops: usize,
    equal: usize,
    as_set: Vec<usize>,
    differ: Vec<usize>,
    outside: usize,
    complains: bool,
    violations: usize,
    inks_differ: Vec<usize>,
    operators: u64,
    items: usize,
    decoded: usize,
    segments: usize,
    bytes: u64,
    glyphs: u64,
    notes: usize,
    held: usize,
    features: BTreeSet<Feature>,
    codes: BTreeSet<&'static str>,
}

fn field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn pages(list: &[usize]) -> String {
    list.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(";")
}

/// The colourants, features and warnings of `inks` equal those of `run` on all pages: `inks`
/// executes the soft mask groups (R3 item 7 of brief S1-20; interim diff review of S1-20, item 6).
fn inks_match(run: &Outcome, inks: &Outcome) -> bool {
    run.inks == inks.inks && run.features == inks.features && run.warnings == inks.warnings
}

fn check_file(path: &str, gs: Option<&BTreeMap<usize, GsPage>>) -> Row {
    let mut row = Row::default();
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            row.open_error = format!("чтение: {error}");
            return row;
        }
    };
    let doc = match Document::open(Bytes::from(bytes), &Limits::default()) {
        Ok(doc) => doc,
        Err(error) => {
            row.open_error = format!("{}: {}", error.code(), error.message);
            return row;
        }
    };
    row.opened = true;
    row.pages = doc.page_count();
    let interpreter = match Interpreter::new(&doc, Options::default()) {
        Ok(read) => read.value,
        Err(error) => {
            row.errors = row.pages;
            row.error_code = error.code().into();
            row.error_text = error.message;
            return row;
        }
    };
    let mut lengths = BTreeMap::new();
    for number in 1..=row.pages {
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            _ => continue,
        };
        let mut checker = Checker {
            doc: &doc,
            lengths: &mut lengths,
            stack: Vec::new(),
            violations: Vec::new(),
        };
        let run = interpreter.run(&page, &mut checker);
        if !checker.stack.is_empty() {
            checker.violations.push("enter without leave".into());
        }
        if !checker.violations.is_empty() {
            row.violations += 1;
        }
        let outcome = match run {
            Ok(outcome) => outcome,
            Err(error) => {
                if row.errors == 0 {
                    row.error_code = error.code().into();
                    row.error_text = error.message.clone();
                }
                row.errors += 1;
                continue;
            }
        };
        match interpreter.inks(&page) {
            Ok(inks) if inks_match(&outcome, &inks) => {}
            _ => row.inks_differ.push(number),
        }
        if !outcome.repairs.is_empty() {
            row.repairs += 1;
        }
        if !outcome.inks.dropped.is_empty() {
            row.drops += 1;
        }
        row.operators = row.operators.max(outcome.spent.operators);
        row.items = row.items.max(outcome.spent.items);
        row.decoded = row.decoded.max(outcome.spent.decoded);
        row.segments = row.segments.max(outcome.spent.segments);
        row.bytes = row.bytes.max(outcome.spent.bytes);
        row.glyphs = row.glyphs.max(outcome.spent.glyphs);
        row.notes = row
            .notes
            .max(outcome.warnings.len() + outcome.repairs.len());
        row.held = row.held.max(outcome.spent.held);
        row.features.extend(outcome.features.iter().copied());
        for warning in outcome.warnings.iter().chain(&outcome.repairs) {
            row.codes.insert(warning.code);
        }
        if let Some(gs) = gs {
            let reference = gs.get(&number).cloned().unwrap_or(GsPage {
                code: -1,
                ..GsPage::default()
            });
            if reference.complains {
                row.complains = true;
            }
            if reference.code != 0 || reference.spots.len() > MAX_SPOTS {
                row.outside += 1;
                continue;
            }
            let ours: Vec<&[u8]> = outcome.inks.spots.iter().map(Name::as_bytes).collect();
            let theirs: Vec<&[u8]> = reference.spots.iter().map(Vec::as_slice).collect();
            if ours == theirs {
                row.equal += 1;
            } else {
                let mut a = ours.clone();
                let mut b = theirs.clone();
                a.sort_unstable();
                b.sort_unstable();
                if a == b {
                    row.as_set.push(number);
                } else {
                    row.differ.push(number);
                }
            }
        }
    }
    row
}

/// Parse of a gs jsonl line: `file`, `page`, `code`, `seps` (hex), `msgs`.
fn parse_line(line: &str) -> Option<(String, usize, GsPage)> {
    let value = json::parse(line)?;
    let file = value.get("file")?.as_str()?.to_string();
    let page = value.get("page")?.as_number()? as usize;
    let code = value.get("code")?.as_number()? as i64;
    let spots = value
        .get("seps")?
        .as_array()?
        .iter()
        .filter_map(|item| item.as_str().and_then(hex))
        .filter(|name| !matches!(name.as_slice(), b"Cyan" | b"Magenta" | b"Yellow" | b"Black"))
        .collect();
    let complains = value
        .get("msgs")?
        .as_array()?
        .iter()
        .filter_map(json::Value::as_str)
        .any(|line| !line.contains("skipping one or more colour separations"));
    Some((
        file,
        page,
        GsPage {
            code,
            spots,
            complains,
        },
    ))
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok())
        })
        .collect()
}

/// Small JSON parser for the lines of `corpus_gs.py`.
mod json {
    use std::collections::BTreeMap;

    #[derive(Debug)]
    pub enum Value {
        Null,
        Bool,
        Number(f64),
        Str(String),
        Array(Vec<Value>),
        Object(BTreeMap<String, Value>),
    }

    impl Value {
        pub fn get(&self, key: &str) -> Option<&Value> {
            match self {
                Value::Object(map) => map.get(key),
                _ => None,
            }
        }
        pub fn as_str(&self) -> Option<&str> {
            match self {
                Value::Str(text) => Some(text),
                _ => None,
            }
        }
        pub fn as_number(&self) -> Option<f64> {
            match self {
                Value::Number(value) => Some(*value),
                _ => None,
            }
        }
        pub fn as_array(&self) -> Option<&[Value]> {
            match self {
                Value::Array(items) => Some(items),
                _ => None,
            }
        }
    }

    pub fn parse(text: &str) -> Option<Value> {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let value = value(&chars, &mut at)?;
        Some(value)
    }

    fn skip(chars: &[char], at: &mut usize) {
        while chars.get(*at).is_some_and(|c| c.is_whitespace()) {
            *at += 1;
        }
    }

    fn value(chars: &[char], at: &mut usize) -> Option<Value> {
        skip(chars, at);
        match chars.get(*at)? {
            '{' => {
                *at += 1;
                let mut map = BTreeMap::new();
                loop {
                    skip(chars, at);
                    if chars.get(*at) == Some(&'}') {
                        *at += 1;
                        return Some(Value::Object(map));
                    }
                    let Value::Str(key) = value(chars, at)? else {
                        return None;
                    };
                    skip(chars, at);
                    if chars.get(*at) != Some(&':') {
                        return None;
                    }
                    *at += 1;
                    let item = value(chars, at)?;
                    map.insert(key, item);
                    skip(chars, at);
                    if chars.get(*at) == Some(&',') {
                        *at += 1;
                    }
                }
            }
            '[' => {
                *at += 1;
                let mut items = Vec::new();
                loop {
                    skip(chars, at);
                    if chars.get(*at) == Some(&']') {
                        *at += 1;
                        return Some(Value::Array(items));
                    }
                    items.push(value(chars, at)?);
                    skip(chars, at);
                    if chars.get(*at) == Some(&',') {
                        *at += 1;
                    }
                }
            }
            '"' => {
                *at += 1;
                let mut out = String::new();
                loop {
                    let c = *chars.get(*at)?;
                    *at += 1;
                    match c {
                        '"' => return Some(Value::Str(out)),
                        '\\' => {
                            let e = *chars.get(*at)?;
                            *at += 1;
                            match e {
                                'n' => out.push('\n'),
                                't' => out.push('\t'),
                                'r' => out.push('\r'),
                                'b' => out.push('\u{8}'),
                                'f' => out.push('\u{c}'),
                                'u' => {
                                    let digits: String = chars.get(*at..*at + 4)?.iter().collect();
                                    *at += 4;
                                    let code = u32::from_str_radix(&digits, 16).ok()?;
                                    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                                }
                                other => out.push(other),
                            }
                        }
                        other => out.push(other),
                    }
                }
            }
            't' => {
                *at += 4;
                Some(Value::Bool)
            }
            'f' => {
                *at += 5;
                Some(Value::Bool)
            }
            'n' => {
                *at += 4;
                Some(Value::Null)
            }
            _ => {
                let start = *at;
                while chars
                    .get(*at)
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
                {
                    *at += 1;
                }
                let text: String = chars.get(start..*at)?.iter().collect();
                text.parse().ok().map(Value::Number)
            }
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut seps: Option<String> = None;
    let mut list: Option<String> = None;
    while let Some(arg) = args.next() {
        if arg == "--seps" {
            seps = args.next();
        } else {
            list = Some(arg);
        }
    }
    let Some(list) = list else {
        eprintln!("usage: content_stand [--seps <jsonl>] <list>");
        std::process::exit(2);
    };
    let mut reference: BTreeMap<String, BTreeMap<usize, GsPage>> = BTreeMap::new();
    if let Some(seps) = &seps {
        let text = std::fs::read_to_string(seps).expect("the gs list is readable");
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let (file, page, gs) = parse_line(line).expect("the gs line is parsed");
            reference.entry(file).or_default().insert(page, gs);
        }
    }
    let text = std::fs::read_to_string(&list).expect("the list is readable");
    let mut out = String::from(
        "file,opened,pages,pages with Err,Err code,Err text,pages with repairs,pages with \
         drops,colourants = gs,= gs as a set,≠ gs,outside the reference,gs complains,invariant \
         violations,inks ≠ run,operators,items,decompression,segments,lexer bytes,glyphs,\
         warning records,bytes held,features,warning codes\n",
    );
    let mut total = Duration::ZERO;
    let mut slowest = (Duration::ZERO, String::new());
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let (path, label) = match line.split_once('\t') {
            Some((path, label)) => (path, label),
            None => (line, line),
        };
        let started = Instant::now();
        let gs = seps
            .as_ref()
            .map(|_| reference.get(path).cloned().unwrap_or_default());
        let row = check_file(path, gs.as_ref());
        let elapsed = started.elapsed();
        total += elapsed;
        if elapsed > slowest.0 {
            slowest = (elapsed, label.to_string());
        }
        eprintln!("{label}: {:.3} s", elapsed.as_secs_f64());
        let features = row
            .features
            .iter()
            .map(|feature| feature.name())
            .collect::<Vec<_>>()
            .join(";");
        let codes = row.codes.iter().copied().collect::<Vec<_>>().join(";");
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            field(label),
            if row.opened { "да" } else { "нет" },
            row.pages,
            row.errors,
            field(&row.error_code),
            field(if row.opened {
                &row.error_text
            } else {
                &row.open_error
            }),
            row.repairs,
            row.drops,
            if seps.is_some() {
                row.equal.to_string()
            } else {
                String::new()
            },
            field(&pages(&row.as_set)),
            field(&pages(&row.differ)),
            if seps.is_some() {
                row.outside.to_string()
            } else {
                String::new()
            },
            if seps.is_some() {
                if row.complains { "да" } else { "нет" }
            } else {
                ""
            },
            row.violations,
            field(&pages(&row.inks_differ)),
            row.operators,
            row.items,
            row.decoded,
            row.segments,
            row.bytes,
            row.glyphs,
            row.notes,
            row.held,
            field(&features),
            field(&codes),
        );
    }
    print!("{out}");
    eprintln!(
        "total {:.3} s, slowest {} — {:.3} s",
        total.as_secs_f64(),
        slowest.1,
        slowest.0.as_secs_f64()
    );
}
