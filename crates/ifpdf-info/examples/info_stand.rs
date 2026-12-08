//! Stand S1-9 (A5, A6, A10).
//!
//! - `info_stand --json <PDF>` — `data` in JSON for `docs/tasks/S1-9/check.py`; a refusal —
//!   `{"error": {"code", "text"}}`.
//! - `info_stand --list <list> --out <CSV>` — corpus: a line per file right after the file,
//!   resumable (labels already written to the CSV are skipped). A list line is 'path' or
//!   'path<TAB>label'; without a label — the line number. The CSV holds only numbers and codes:
//!   refusals, pages with an error by code, mode A2 (event sets of `census` and `run` per page,
//!   inks of `census` and `inks`), `painted` ⊆ `plates` ∪ `dropped`, two runs, time of `info` and
//!   `inks`.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::time::Instant;

use ifpdf_content::{
    Color, ColorSpace, Flow, Interpreter, Options, Paint, PaintKind, Scope, Sink, Src,
};
use ifpdf_info::{Data, InkKind, Limits, info};
use ifpdf_model::{Bytes, Document, Name, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--json", path] => json(path),
        ["--list", list, "--out", out] => stand(list, out),
        _ => {
            eprintln!("info_stand --json <PDF> | --list <list> --out <CSV>");
            std::process::exit(2);
        }
    }
}

fn open(path: &str) -> Result<Document, (String, String)> {
    let raw = std::fs::read(path).map_err(|error| ("read".to_string(), error.to_string()))?;
    Document::open(Bytes::from(raw), &ifpdf_model::Limits::default())
        .map_err(|error| (error.code().to_string(), error.to_string()))
}

fn json(path: &str) {
    let result = open(path).and_then(|doc| {
        info(&doc, &Limits::default())
            .map_err(|error| (error.code().to_string(), error.to_string()))
    });
    let value = match result {
        Ok(report) => serde_json::to_value(&report.data).unwrap_or_default(),
        Err((code, text)) => serde_json::json!({"error": {"code": code, "text": text}}),
    };
    println!("{value}");
}

// ---- mode A2: event set of a page ----

type Tuple = (
    &'static str,
    String,
    bool,
    bool,
    Vec<String>,
    Option<String>,
    Option<String>,
);

#[derive(Clone, Copy, PartialEq)]
enum Tag {
    Annotation,
    Mask,
    HiddenGlyph,
    Other,
}

#[derive(Default)]
struct Set {
    stack: Vec<Tag>,
    seen: BTreeSet<Tuple>,
}

fn name(name: &Name) -> String {
    ifpdf_info::name(name.as_bytes())
}

fn family(space: &ColorSpace) -> String {
    match space {
        ColorSpace::Indexed { base, .. } => format!("Indexed/{}", family(base)),
        ColorSpace::IccBased { n, .. } => format!("ICCBased {n}"),
        ColorSpace::Pattern { base } => {
            format!("Pattern/{}", base.as_deref().map_or("-".into(), family))
        }
        ColorSpace::Separation { name: n, .. } => format!("Separation {}", name(n)),
        ColorSpace::DeviceN { names, .. } => format!(
            "DeviceN [{}]",
            names.iter().map(name).collect::<Vec<_>>().join(" ")
        ),
        other => other.family().to_string(),
    }
}

fn color(color: &Color<'_>) -> Option<String> {
    match &color.pattern {
        Some(pattern) => match &pattern.shading {
            Some((space, _)) => Some(format!("shading {}", family(space))),
            None if pattern.uncolored => Some(family(&color.space)),
            None => None,
        },
        None => Some(family(&color.space)),
    }
}

fn place(value: &Value) -> String {
    format!("{:?}/{:?}", value.id(), value.holder())
}

impl Sink for Set {
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.stack.push(match scope {
            Scope::Annotation { .. } => Tag::Annotation,
            Scope::SoftMask { .. } => Tag::Mask,
            Scope::Glyph { render: 3 | 7, .. } => Tag::HiddenGlyph,
            _ => Tag::Other,
        });
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.stack.pop();
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let context = if self.stack.contains(&Tag::Mask) {
            "smask"
        } else if self.stack.contains(&Tag::Annotation) {
            "annotation"
        } else {
            "page"
        };
        let hidden = self.stack.contains(&Tag::HiddenGlyph);
        let state = paint.state;
        let mut colors = Vec::new();
        let mut image = None;
        let mut font_of = None;
        let kind = match &paint.kind {
            PaintKind::Path {
                fill, stroke, clip, ..
            } => {
                if fill.is_some() {
                    colors.extend(color(&state.fill));
                }
                if *stroke {
                    colors.extend(color(&state.stroke).map(|c| format!("stroke {c}")));
                }
                format!("path {} {} {}", fill.is_some(), stroke, clip.is_some())
            }
            PaintKind::Text { font, .. } => {
                let render = state.text.render;
                if font.type3.is_none() {
                    if matches!(render, 0 | 2 | 4 | 6) {
                        colors.extend(color(&state.fill));
                    }
                    if matches!(render, 1 | 2 | 5 | 6) {
                        colors.extend(color(&state.stroke).map(|c| format!("stroke {c}")));
                    }
                }
                font_of = Some(place(&font.value));
                format!("text {render} {}", font.type3.is_some())
            }
            PaintKind::Image(img) => {
                if img.masks.stencil {
                    colors.extend(color(&state.fill));
                } else if let Some(space) = &img.space {
                    colors.push(family(space));
                }
                image = Some(match &img.dict {
                    Src::Value(found) => place(found),
                    Src::Inline(_) => "inline".to_string(),
                });
                format!("image {}", img.masks.stencil)
            }
            PaintKind::Shading { space, .. } => {
                colors.push(family(space));
                "shading".to_string()
            }
        };
        self.seen
            .insert((context, kind, paint.visible, hidden, colors, image, font_of));
        Flow::Continue
    }
}

/// Mode A2 per page: (compared, sets differ, inks differ, `run` refused).
fn a2(doc: &Document, label: &str) -> (u64, u64, u64, u64, f64) {
    let mut out = (0, 0, 0, 0, 0.0);
    let Ok(read) = Interpreter::new(doc, Options::default()) else {
        return out;
    };
    let it = read.value;
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let started = Instant::now();
        let inks = it.inks(&page);
        out.4 += started.elapsed().as_secs_f64();
        let mut full = Set::default();
        if it.run(&page, &mut full).is_err() {
            out.3 += 1;
            continue;
        }
        let mut census = Set::default();
        let Ok(counted) = it.census(&page, &mut census) else {
            out.1 += 1;
            eprintln!("{label}: page {number}: census refused, run did not");
            continue;
        };
        out.0 += 1;
        if full.seen != census.seen {
            out.1 += 1;
            eprintln!("{label}: page {number}: the census and run sets differ");
        }
        if inks.map(|inks| inks.inks).ok() != Some(counted.inks) {
            out.2 += 1;
            eprintln!("{label}: page {number}: census inks ≠ inks");
        }
    }
    out
}

/// `painted` ⊆ `plates` ∪ `dropped` of `spot` and `all`, per page: the number of violations.
fn painted_violations(data: &Data) -> u64 {
    let contains = |groups: &Option<Vec<[u32; 2]>>, page: u32| {
        groups
            .as_ref()
            .is_some_and(|groups| groups.iter().any(|[a, b]| (*a..=*b).contains(&page)))
    };
    let mut violations = 0;
    for ink in &data.inks {
        if ink.kind == InkKind::Process {
            continue;
        }
        for [first, last] in ink.painted.iter().flatten() {
            for page in *first..=*last {
                if !contains(&ink.plates, page) && !contains(&ink.dropped, page) {
                    violations += 1;
                }
            }
        }
    }
    violations
}

fn stand(list: &str, out: &str) {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let done: BTreeSet<String> = std::fs::read_to_string(out)
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|line| line.split(',').next().map(str::to_string))
        .collect();
    let fresh = !std::path::Path::new(out).exists();
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
    else {
        eprintln!("the CSV does not open: {out}");
        std::process::exit(2);
    };
    if fresh {
        let _ = writeln!(
            file,
            "метка,итог,страниц,ошибки_страниц,предел_вызова,a2_сравнено,a2_наборы,a2_краски,a2_run_отказ,painted_вне,два_прогона,info_с,inks_с,заметок"
        );
    }
    for (index, line) in text.lines().enumerate() {
        let mut fields = line.split('\t');
        let path = fields.next().unwrap_or("").trim();
        if path.is_empty() {
            continue;
        }
        let label = fields
            .next()
            .map_or((index + 1).to_string(), str::to_string);
        if done.contains(&label) {
            continue;
        }
        let row = match open(path) {
            Err((code, _)) => format!("{label},open:{code},,,,,,,,,,,,"),
            Ok(doc) => {
                let started = Instant::now();
                let first = info(&doc, &Limits::default());
                let info_s = started.elapsed().as_secs_f64();
                match first {
                    Err(error) => format!(
                        "{label},info:{},{},,,,,,,,,{info_s:.4},,",
                        error.code(),
                        doc.page_count()
                    ),
                    Ok(report) => {
                        let second = info(&doc, &Limits::default());
                        let same = second.is_ok_and(|second| second.data == report.data);
                        let mut errors: BTreeMap<String, u64> = BTreeMap::new();
                        let mut limit = 0;
                        for page in &report.data.pages {
                            if let Some(error) = &page.error {
                                let count: u64 =
                                    page.numbers.iter().map(|[a, b]| u64::from(b - a + 1)).sum();
                                *errors.entry(error.code.clone()).or_default() += count;
                                if error.code == "info.limit" {
                                    limit += count;
                                }
                            }
                        }
                        let errors: Vec<String> = errors
                            .iter()
                            .map(|(code, n)| format!("{code}:{n}"))
                            .collect();
                        let (compared, sets, inks, refused, inks_s) = a2(&doc, &label);
                        format!(
                            "{label},ok,{},{},{limit},{compared},{sets},{inks},{refused},{},{},{info_s:.4},{inks_s:.4},{}",
                            doc.page_count(),
                            errors.join(";"),
                            painted_violations(&report.data),
                            u8::from(same),
                            report.notes.len()
                        )
                    }
                }
            }
        };
        let _ = writeln!(file, "{row}");
        let _ = file.flush();
    }
}
