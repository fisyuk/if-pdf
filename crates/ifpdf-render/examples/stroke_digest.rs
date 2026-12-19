//! A digest of the strokes of the corpus (brief S1-24, R16): for each page of the corpus with a
//! visible stroke — a synthetic page with the same boxes, `/Rotate`, `/UserUnit` and strokes (`S`,
//! `s`, `B`, `B*`, `b`, `b*` with their path), CTM (`cm`), line parameters, `/FL`, `/SA` (unset —
//! an explicit `false`, the initial one by ISO 32000-1) and the clip path. The colour — `0 G`, `0
//! g`; a text clip, patterns, Type 3 glyphs, soft masks and transparency are dropped. Without
//! `/Info`.
//!
//! ```sh
//! cargo run --release -p ifpdf-render --example stroke_digest -- digest <pages.tsv> <folder>
//! cargo run --release -p ifpdf-render --example stroke_digest -- gradient <census.err>
//! ```
//!
//! `digest`: the input — the `pages.tsv` of the census (`examples/census.rs`), the lines with the
//! tag `stroke`; the output — `<folder>/<sha256 of the file, 12>-p<N>.pdf`, the stand lists
//! `list72.txt` (all) and `list300.txt` (with `/SA true` or with lines thin by §4.1 at 300 ppi), in
//! stderr — a summary. The label in the lists is the name of the digest (the file hash and the
//! page).
//!
//! `gradient`: the input — the stderr of the census; on the ready pages with stroke and
//! transparency in the resources (the lines `prozrachnost`; the marker word is Cyrillic,
//! `census.rs` writes it as `\u{...}` escapes) — a render at 72 and 300 ppi and the counter
//! `Spent::gradient_after` (brief R8): the firings of the recognizer by the memory that the gs
//! compositor would have erased.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_content::{
    Clip, FillRule, GState, Interpreter, Options, Paint, PaintKind, Scope, Segment, Sink,
};
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("digest") if args.len() == 4 => digest(Path::new(&args[2]), Path::new(&args[3])),
        Some("gradient") if args.len() == 3 => gradient(Path::new(&args[2])),
        _ => {
            eprintln!("stroke_digest digest <pages.tsv> <folder> | gradient <census.err>");
            ExitCode::from(2)
        }
    }
}

/// A number as both sides will read it: the shortest `f32` notation without an exponent.
fn num(v: f64) -> String {
    let s = format!("{}", v as f32);
    if s == "-0" { "0".into() } else { s }
}

fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// A path with its points moved by the matrix `m` (for a clip) or as is (`m` = `None`).
fn path(out: &mut String, segments: &[Segment], m: Option<&[f64; 6]>) {
    let p = |x: f64, y: f64| {
        let (x, y) = m.map_or((x, y), |m| apply(m, x, y));
        format!("{} {}", num(x), num(y))
    };
    for segment in segments {
        match *segment {
            Segment::Move(x, y) => {
                let _ = write!(out, "{} m ", p(x, y));
            }
            Segment::Line(x, y) => {
                let _ = write!(out, "{} l ", p(x, y));
            }
            Segment::Curve(a, b, c, d, e, f) => {
                let _ = write!(out, "{} {} {} c ", p(a, b), p(c, d), p(e, f));
            }
            Segment::Rect(x, y, w, h) if m.is_none() => {
                let _ = write!(out, "{} {} {} {} re ", num(x), num(y), num(w), num(h));
            }
            Segment::Rect(x, y, w, h) => {
                let _ = write!(
                    out,
                    "{} m {} l {} l {} l h ",
                    p(x, y),
                    p(x + w, y),
                    p(x + w, y + h),
                    p(x, y + h)
                );
            }
            Segment::Close => out.push_str("h "),
        }
    }
}

/// The largest stretch of the 2 × 2 part of a matrix (the singular value).
fn stretch(m: &[f32; 6]) -> f64 {
    let [a, b, c, d] = [m[0], m[1], m[2], m[3]].map(f64::from);
    let s = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    ((s + (s * s - 4.0 * det * det).max(0.0).sqrt()) / 2.0).sqrt()
}

#[derive(Default)]
struct Collect {
    /// The open regions: `true` — dropped (a pattern, a Type 3 glyph, a soft mask).
    scopes: Vec<bool>,
    /// The groups of strokes with one clip: the clip node and the text of the strokes.
    groups: Vec<(Arc<Clip>, String)>,
    /// `/G<k>`: (`/FL` in `f32`, `/SA`).
    gstates: HashMap<(u32, Option<bool>), usize>,
    strokes: usize,
    skipped: usize,
    adjust: bool,
    thin300: bool,
    /// The page's `/UserUnit`: the interpreter's gs chain here — without the device matrix.
    unit: f64,
}

impl Collect {
    fn gstate(&mut self, flatness: f64, adjust: Option<bool>) -> usize {
        let n = self.gstates.len();
        *self
            .gstates
            .entry(((flatness as f32).to_bits(), adjust))
            .or_insert(n)
    }

    fn stroke(&mut self, segments: &[Segment], fill: Option<FillRule>, state: &GState<'_>) {
        let cm = state.ctm.exact;
        if !cm.iter().all(|v| v.is_finite()) {
            self.skipped += 1;
            return;
        }
        self.strokes += 1;
        let line = &state.line;
        let hw = line.width / 2.0;
        self.adjust |= state.stroke_adjust == Some(true);
        self.thin300 |= hw == 0.0 || hw * stretch(&state.ctm.gs) * self.unit * 300.0 / 72.0 < 0.5;
        let g = self.gstate(state.flatness, state.stroke_adjust);
        let mut s = String::from("q ");
        let _ = write!(
            s,
            "{} cm /G{g} gs {} w {} J {} j {} M [",
            cm.map(num).join(" "),
            num(line.width),
            line.cap,
            line.join,
            num(line.miter)
        );
        let dash: Vec<String> = line.dash.array.iter().map(|&v| num(v)).collect();
        let _ = write!(s, "{}] {} d ", dash.join(" "), num(line.dash.phase));
        path(&mut s, segments, None);
        s.push_str(match fill {
            None => "S",
            Some(FillRule::NonZero) => "B",
            Some(FillRule::EvenOdd) => "B*",
        });
        s.push_str(" Q\n");
        match self.groups.last_mut() {
            Some((clip, text)) if Arc::ptr_eq(clip, &state.clip) => text.push_str(&s),
            _ => self.groups.push((Arc::clone(&state.clip), s)),
        }
    }

    /// A clip by a path from the root to a leaf; text nodes are dropped.
    fn clip(&mut self, clip: &Arc<Clip>) -> String {
        let mut chain = Vec::new();
        let mut node = Some(clip);
        while let Some(n) = node {
            chain.push(Arc::clone(n));
            node = n.parent();
        }
        let mut out = String::new();
        for n in chain.iter().rev() {
            if let Clip::Path {
                path: p,
                ctm,
                rule,
                flatness,
                ..
            } = &**n
            {
                if !ctm.exact.iter().all(|v| v.is_finite()) {
                    continue;
                }
                let g = self.gstate(*flatness, None);
                let _ = write!(out, "/G{g} gs ");
                path(&mut out, &p.segments, Some(&ctm.exact));
                out.push_str(match rule {
                    FillRule::NonZero => "W n\n",
                    FillRule::EvenOdd => "W* n\n",
                });
            }
        }
        out
    }
}

impl Sink for Collect {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn enter(&mut self, scope: &Scope<'_>) -> ifpdf_content::Flow {
        let skip = matches!(
            scope,
            Scope::Pattern { .. } | Scope::Glyph { .. } | Scope::SoftMask { .. }
        );
        self.scopes.push(skip);
        ifpdf_content::Flow::Continue
    }

    fn leave(&mut self, _: &Scope<'_>) {
        self.scopes.pop();
    }

    fn paint(&mut self, paint: &Paint<'_>) -> ifpdf_content::Flow {
        if paint.visible
            && !self.scopes.iter().any(|&s| s)
            && let PaintKind::Path {
                path, fill, stroke, ..
            } = &paint.kind
            && *stroke
        {
            self.stroke(&path.segments, *fill, paint.state);
        }
        ifpdf_content::Flow::Continue
    }
}

fn rect(r: &ifpdf_model::Rect) -> String {
    format!("[{} {} {} {}]", r.left, r.bottom, r.right, r.top)
}

/// The PDF of one page without `/Info`.
fn pdf(page: &str, resources: &str, content: &[u8]) -> Vec<u8> {
    let objects: [Vec<u8>; 4] = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R {page} /Resources << {resources} >> /Contents 4 0 R >>"
        )
        .into_bytes(),
        [
            format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
            content,
            b"\nendstream",
        ]
        .concat(),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

struct Row {
    path: PathBuf,
    page: usize,
    sha: String,
}

fn digest(pages: &Path, dir: &Path) -> ExitCode {
    let text = match std::fs::read_to_string(pages) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{}: {e}", pages.display());
            return ExitCode::from(2);
        }
    };
    let rows: Vec<Row> = text
        .lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [path, _label, page, tags, sha] = cols[..] else {
                return None;
            };
            if !tags.split(',').any(|t| t == "stroke") {
                return None;
            }
            Some(Row {
                path: PathBuf::from(path),
                page: page.parse().ok()?,
                sha: sha.to_string(),
            })
        })
        .collect();
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("{}: {e}", dir.display());
        return ExitCode::from(2);
    }
    // The census lines go by files: only the current document is held.
    let mut current: Option<(PathBuf, Option<Document>)> = None;
    let (mut list72, mut list300) = (String::new(), String::new());
    let (mut written, mut failed, mut strokes, mut skipped) = (0usize, 0usize, 0usize, 0usize);
    for row in &rows {
        if current.as_ref().is_none_or(|(p, _)| *p != row.path) {
            let doc = std::fs::read(&row.path)
                .ok()
                .and_then(|bytes| Document::open(Bytes::from(bytes), &Limits::default()).ok());
            current = Some((row.path.clone(), doc));
        }
        let Some((_, Some(doc))) = current.as_ref() else {
            failed += 1;
            continue;
        };
        let Ok(interpreter) = Interpreter::new(doc, Options::default()) else {
            failed += 1;
            continue;
        };
        let Some(Ok(page)) = doc.page(row.page) else {
            failed += 1;
            continue;
        };
        let mut collect = Collect {
            unit: page.user_unit(),
            ..Collect::default()
        };
        if interpreter.value.run(&page, &mut collect).is_err() || collect.strokes == 0 {
            failed += 1;
            continue;
        }
        let mut content = String::from("0 G 0 g\n");
        let groups = std::mem::take(&mut collect.groups);
        for (clip, text) in &groups {
            content.push_str("q\n");
            let c = collect.clip(clip);
            content.push_str(&c);
            content.push_str(text);
            content.push_str("Q\n");
        }
        let mut gstates: Vec<(&(u32, Option<bool>), &usize)> = collect.gstates.iter().collect();
        gstates.sort_by_key(|(_, k)| **k);
        let mut resources = String::from("/ExtGState << ");
        for ((flat, adjust), k) in gstates {
            let _ = write!(
                resources,
                "/G{k} << /FL {}",
                num(f64::from(f32::from_bits(*flat)))
            );
            // Without `/SA` — an explicit `/SA false`: the initial value by ISO 32000-1 (Table 52),
            // gs below 150 ppi turns on the fit by itself (the coordinator's answer S1-24
            // 2026-11-29); so the digest is an equivalent gs input.
            let _ = write!(resources, " /SA {}", adjust.unwrap_or(false));
            resources.push_str(" >> ");
        }
        resources.push_str(">>");
        let mut keys = format!(
            "/MediaBox {} /CropBox {} /Rotate {}",
            rect(&page.media_box()),
            rect(&page.crop_box()),
            page.rotate()
        );
        if page.user_unit() != 1.0 {
            let _ = write!(keys, " /UserUnit {}", page.user_unit());
        }
        let name = format!("{}-p{}.pdf", &row.sha[..12.min(row.sha.len())], row.page);
        let out = dir.join(&name);
        if let Err(e) = std::fs::write(&out, pdf(&keys, &resources, content.as_bytes())) {
            eprintln!("{}: {e}", out.display());
            return ExitCode::from(2);
        }
        // The label is the name of the digest (the file hash and the page): the name of the corpus
        // file does not go into the report.
        let line = format!("{name}\t{}\n", name.trim_end_matches(".pdf"));
        list72.push_str(&line);
        if collect.adjust || collect.thin300 {
            list300.push_str(&line);
        }
        written += 1;
        strokes += collect.strokes;
        skipped += collect.skipped;
    }
    for (file, text) in [("list72.txt", &list72), ("list300.txt", &list300)] {
        if let Err(e) = std::fs::write(dir.join(file), text) {
            eprintln!("{file}: {e}");
            return ExitCode::from(2);
        }
    }
    eprintln!(
        "pages with a stroke {}, digests {written}, failed {failed}; strokes {strokes}, \
         skipped (CTM with ∞ or NaN) {skipped}; at 300 ppi — {}",
        rows.len(),
        list300.lines().count()
    );
    ExitCode::SUCCESS
}

fn gradient(census: &Path) -> ExitCode {
    let text = match std::fs::read_to_string(census) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{}: {e}", census.display());
            return ExitCode::from(2);
        }
    };
    let (mut pages, mut fired) = (0usize, 0usize);
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let ["прозрачность", path, page, "ready"] = cols[..] else {
            continue;
        };
        let Ok(number) = page.parse::<usize>() else {
            continue;
        };
        let Some(doc) = std::fs::read(path)
            .ok()
            .and_then(|b| Document::open(Bytes::from(b), &Limits::default()).ok())
        else {
            continue;
        };
        let Some(Ok(p)) = doc.page(number) else {
            continue;
        };
        pages += 1;
        for ppi in [72, 300] {
            let (result, spent, _) =
                ifpdf_render::render_measured(&doc, &p, &ifpdf_render::Options::new(ppi));
            let state = match result {
                Ok(_) => "Ok".to_string(),
                Err(e) => e.code().to_string(),
            };
            fired += usize::from(spent.gradient_after > 0);
            println!("{path}\t{number}\t{ppi}\t{state}\t{}", spent.gradient_after);
        }
    }
    eprintln!(
        "ready pages with a stroke and transparency {pages}; runs with a counter > 0 — {fired}"
    );
    ExitCode::SUCCESS
}
