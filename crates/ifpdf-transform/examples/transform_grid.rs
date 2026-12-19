//! S1-52 P1d–P3, step 0.3: the m × m grid of a type 1 shading (brief, decision 2).
//!
//! `transform_grid <list label\tpath> <output dir>`: every type 1 shading painted on a page (`sh`
//! and type 2 patterns, outside nothing: the whole pass) is probed at a K × K lattice of cell
//! centres (K = 200) over its `/Domain`. Per probe the exact value is the function
//! (`ifpdf_color::function`, as the renderer) converted to the plates of P
//! (`ifpdf_color::Converter`, the shading's intent, BPC off); the grid value for m = 64 … 1024 is
//! the bilinear interpolation of converted node values (a type 0 function of order 1, ISO 32000-2
//! §7.10.2), as a sampled replacement would render. A binary file per shading: `u32` probe count,
//! then the exact plates and the grid plates per m (`[u16; 4]` per probe, little-endian); a stdout
//! line per shading: label, page, index, space, function kind, file. ΔE00 (P → Lab, lcms) and the
//! T13 thresholds: `method/s152_grid_p2.py`.
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Converter, Intent, Profiles, Reading};
use ifpdf_content::{ColorSpace, Flow, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, Limits, Name, ObjId, Object, Value};

const K: usize = 200;
const GRIDS: [usize; 5] = [64, 128, 256, 512, 1024];

/// Type 1 shadings of a page: value, space, intent; repeats by object number skipped.
#[derive(Default)]
struct Found {
    seen: BTreeSet<ObjId>,
    list: Vec<(Value, Arc<ColorSpace>, Name)>,
}

impl Found {
    fn add(&mut self, value: Value, space: Arc<ColorSpace>, intent: &Name) {
        let dict = value
            .stream()
            .map(|s| s.dict.clone())
            .or_else(|| value.dict().cloned());
        if !matches!(
            dict.and_then(|d| d.get(b"ShadingType").cloned()),
            Some(Object::Int(1))
        ) {
            return;
        }
        if let Some(id) = value.id()
            && !self.seen.insert(id)
        {
            return;
        }
        self.list.push((value, space, intent.clone()));
    }
}

impl Sink for Found {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        match &paint.kind {
            PaintKind::Shading { shading, space } => {
                self.add(
                    (*shading).clone(),
                    Arc::new((*space).clone()),
                    &paint.state.intent,
                );
            }
            _ => {
                for color in [&paint.state.fill, &paint.state.stroke] {
                    if let Some(pattern) = &color.pattern
                        && let Some((space, _)) = &pattern.shading
                        && let Some(shading) = pattern.pattern.key(b"Shading")
                    {
                        self.add(shading, space.clone(), &paint.state.intent);
                    }
                }
            }
        }
        Flow::Continue
    }
}

/// The shading's function: one 2-in n-out function or n 2-in 1-out functions.
fn functions(doc: &Document, value: &Value) -> Result<(Vec<Function>, &'static str), String> {
    let function = value.key(b"Function").ok_or("no /Function")?;
    let limits = ifpdf_color::Limits::default();
    let mut work = Work::new(limits.decoded);
    let mut parse = |node: Node| -> Result<Function, String> {
        Function::parse(
            &mut Reader {
                doc,
                limits: &limits,
                work: &mut work,
                reading: Reading::Gs,
            },
            node,
        )
        .map_err(|e| format!("{e:?}"))?
        .map_err(|e| format!("{e:?}"))
    };
    let resolved = function.object().cloned();
    match resolved {
        Some(Object::Array(items)) => {
            let mut out = Vec::new();
            for index in 0..items.len() {
                let item = function.item(index).ok_or("array item")?;
                out.push(parse(Node::Value(item))?);
            }
            Ok((out, "arr"))
        }
        _ => Ok((vec![parse(Node::Value(function))?], "one")),
    }
}

fn eval(functions: &[Function], x: f32, y: f32, out: &mut Vec<f32>) -> Result<(), String> {
    out.clear();
    for function in functions {
        let mut values = vec![0f32; function.outputs()];
        function
            .eval(&[x, y], &mut values, Reading::Gs)
            .map_err(|e| format!("{e:?}"))?;
        out.extend(values);
    }
    Ok(())
}

fn numbers(value: &Value, key: &[u8], default: [f32; 4]) -> [f32; 4] {
    let mut out = default;
    if let Some(Object::Array(items)) = value.key(key).and_then(|v| v.object().cloned()) {
        for (slot, item) in out.iter_mut().zip(items.iter()) {
            match item {
                Object::Int(n) => *slot = *n as f32,
                Object::Real(r) => *slot = r.value() as f32,
                _ => {}
            }
        }
    }
    out
}

fn probe(
    converter: &mut Converter<'_>,
    space: &Arc<ColorSpace>,
    intent: Intent,
    functions: &[Function],
    x: f32,
    y: f32,
    scratch: &mut Vec<f32>,
) -> Result<[u16; 4], String> {
    eval(functions, x, y, scratch)?;
    let mut out = [0u16; 4];
    converter
        .convert(space, scratch, intent, &mut out)
        .map_err(|e| format!("{e:?}"))?;
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn measure(
    doc: &Document,
    converter: &mut Converter<'_>,
    value: &Value,
    space: &Arc<ColorSpace>,
    intent: Intent,
    path: &std::path::Path,
) -> Result<&'static str, String> {
    let (functions, kind) = functions(doc, value)?;
    let [x0, x1, y0, y1] = numbers(value, b"Domain", [0.0, 1.0, 0.0, 1.0]);
    let mut scratch = Vec::new();
    let mut file: Vec<u8> = Vec::new();
    file.extend_from_slice(&((K * K) as u32).to_le_bytes());
    let at = |a: usize| (a as f64 + 0.5) / K as f64;
    let lerp =
        |lo: f32, hi: f32, t: f64| (f64::from(lo) + (f64::from(hi) - f64::from(lo)) * t) as f32;
    for b in 0..K {
        for a in 0..K {
            let plates = probe(
                converter,
                space,
                intent,
                &functions,
                lerp(x0, x1, at(a)),
                lerp(y0, y1, at(b)),
                &mut scratch,
            )?;
            for v in plates {
                file.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    for m in GRIDS {
        let mut nodes: HashMap<(usize, usize), [u16; 4]> = HashMap::new();
        let step = (m - 1) as f64;
        for b in 0..K {
            for a in 0..K {
                let (u, v) = (at(a) * step, at(b) * step);
                let (i, j) = ((u as usize).min(m - 2), (v as usize).min(m - 2));
                let (s, t) = (u - i as f64, v - j as f64);
                let mut corner = [[0u16; 4]; 4];
                for (slot, (di, dj)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                    let key = (i + di, j + dj);
                    corner[slot] = match nodes.get(&key) {
                        Some(found) => *found,
                        None => {
                            let got = probe(
                                converter,
                                space,
                                intent,
                                &functions,
                                lerp(x0, x1, key.0 as f64 / step),
                                lerp(y0, y1, key.1 as f64 / step),
                                &mut scratch,
                            )?;
                            nodes.insert(key, got);
                            got
                        }
                    };
                }
                let [c0, c1, c2, c3] = corner;
                for (((a, b), c), d) in c0.iter().zip(&c1).zip(&c2).zip(&c3) {
                    let f = |v: &u16| f64::from(*v);
                    let value = (1.0 - t) * ((1.0 - s) * f(a) + s * f(b))
                        + t * ((1.0 - s) * f(c) + s * f(d));
                    file.extend_from_slice(&(value.round() as u16).to_le_bytes());
                }
            }
        }
    }
    std::fs::write(path, file).map_err(|e| e.to_string())?;
    Ok(kind)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [list, dir] = &args[..] else {
        eprintln!("transform_grid <list label\\tpath> <output dir>");
        return ExitCode::from(2);
    };
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let p: Arc<[u8]> = Arc::from(ifpdf_color::builtin_cmyk_profile());
    let profiles = Arc::new(Profiles::new(
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
        p.clone(),
        p,
    ));
    let options = ifpdf_color::Options {
        profiles,
        bpc: false,
        ..ifpdf_color::Options::default()
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in text.lines() {
        let Some((label, path)) = line.split_once('\t') else {
            continue;
        };
        let Ok(bytes) = std::fs::read(path) else {
            let _ = writeln!(out, "{label}\t0\terror=io");
            continue;
        };
        let doc = match Document::open(Bytes::from(bytes), &Limits::default()) {
            Ok(doc) => doc,
            Err(e) => {
                let _ = writeln!(out, "{label}\t0\terror={}", e.kind.code());
                continue;
            }
        };
        let Ok(read) = Interpreter::new(&doc, Options::default()) else {
            continue;
        };
        let interpreter = read.value;
        let planes = ifpdf_color::planes(&ifpdf_content::Inks::default(), &options.limits)
            .expect("process planes");
        let mut converter = Converter::new(&doc, &planes, &options).expect("converter");
        for number in 1..=doc.page_count() {
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            let mut found = Found::default();
            let _ = interpreter.run(&page, &mut found);
            for (index, (value, space, intent)) in found.list.iter().enumerate() {
                let file = std::path::Path::new(dir)
                    .join(format!("{}-{number}-{index}.bin", label.replace(':', "_")));
                let intent = ifpdf_color::intent_of(intent);
                let result = measure(&doc, &mut converter, value, space, intent, &file);
                let space = format!("{space:?}");
                let space: String = space.chars().take(24).collect();
                match result {
                    Ok(kind) => {
                        let _ = writeln!(
                            out,
                            "{label}\t{number}\t{index}\t{space}\t{kind}\t{}",
                            file.display()
                        );
                    }
                    Err(e) => {
                        let _ = writeln!(out, "{label}\t{number}\t{index}\t{space}\terror={e}");
                    }
                }
            }
        }
    }
    ExitCode::SUCCESS
}
