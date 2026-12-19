//! Census of the corpus shadings (brief S1-19, step 0; S1-28, R1 and R5: `Order 3` outside shadings
//! and the `/ExtGState` keys of a pattern; the report tables and `pattern_keys.tsv`).
//!
//! Run: `cargo run --release -p ifpdf-content --example shading_census -- <list> [<folder>]`. The
//! list holds lines 'path' or 'path<TAB>label'. Stdout gets only counts (no paths, names or
//! `/Info`); `<folder>` (outside git) gets `pages.tsv` (page: shadings, branches and kinds) and
//! `exceptions.tsv` (pages with R11 branches and R8 kinds: the exceptions for A4), where the input
//! is named by label or path.
//!
//! Read-only through the public API: a run of the interpreter over a page, `sh` events and fills
//! with a shading pattern, dictionaries as `ifpdf_model::Value`, mesh streams through
//! `Document::decode`. The rules of the kinds are the measurements of step 0
//! (`docs/tasks/S1-19/measurements.md`) and `research/26` §2, §6.8, §6.9, §11.1, §12.1.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Feature, Flow, Interpreter, Options, Paint, PaintKind, Sink, Src};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, Limits, ObjId, Object, Value};

/// At most this many decompressed bytes of one mesh stream.
const MESH_BUDGET: usize = 256 * 1024 * 1024;

/// Where the shading comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Via {
    Sh,
    Pattern,
}

/// One drawing of a shading.
struct Use {
    via: Via,
    shading: Value,
    space: Arc<ColorSpace>,
    /// `/SM` of the state for `sh`; for a pattern, the `/SM` of its `/ExtGState` (step 0
    /// measurement: the `/SM` of the state does not apply to a pattern).
    smoothness: Option<f64>,
    transfer: bool,
    /// The `/ExtGState` keys of a pattern with their values (S1-28, R5); empty for `sh`.
    ext: Vec<String>,
    /// Repeat key on the page.
    key: (Via, Option<ObjId>, Option<ObjId>),
}

struct Collector<'d> {
    doc: &'d Document,
    uses: Vec<Use>,
    seen: BTreeSet<(Via, Option<ObjId>, Option<ObjId>)>,
    repeats: usize,
}

/// Resolve a reference (at most 8 steps deep).
fn deref(doc: &Document, value: Value) -> Option<Value> {
    let mut value = value;
    for _ in 0..8 {
        match value.object() {
            Some(Object::Ref(id)) => value = doc.value(*id).ok()??,
            _ => return Some(value),
        }
    }
    None
}

fn key(doc: &Document, value: &Value, name: &[u8]) -> Option<Value> {
    deref(doc, value.key(name)?)
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(v) => Some(*v as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// Array of numbers (the elements may be references); `None` means not an array of numbers.
fn numbers(doc: &Document, value: &Value) -> Option<Vec<f64>> {
    let Some(Object::Array(items)) = value.object() else {
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    for k in 0..items.len() {
        let item = deref(doc, value.item(k)?)?;
        out.push(number(item.object()?)?);
    }
    Some(out)
}

fn int_key(doc: &Document, value: &Value, name: &[u8]) -> Option<i64> {
    match key(doc, value, name)?.object()? {
        Object::Int(v) => Some(*v),
        Object::Real(r) if r.value().fract() == 0.0 => Some(r.value() as i64),
        _ => None,
    }
}

impl Collector<'_> {
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        via: Via,
        shading: Value,
        space: Arc<ColorSpace>,
        smoothness: Option<f64>,
        transfer: bool,
        pattern: Option<ObjId>,
        ext: Vec<String>,
    ) {
        let key = (via, shading.id(), pattern);
        if (key.1.is_some() || key.2.is_some()) && !self.seen.insert(key) {
            self.repeats += 1;
            return;
        }
        self.uses.push(Use {
            via,
            shading,
            space,
            smoothness,
            transfer,
            ext,
            key,
        });
    }

    fn pattern_use(&mut self, color: &ifpdf_content::Color<'_>, transfer: bool) {
        let Some(pattern) = &color.pattern else {
            return;
        };
        let Some((space, _)) = &pattern.shading else {
            return;
        };
        let Some(shading) = key(self.doc, &pattern.pattern, b"Shading") else {
            return;
        };
        let ext = key(self.doc, &pattern.pattern, b"ExtGState");
        let smoothness = ext
            .as_ref()
            .and_then(|ext| key(self.doc, ext, b"SM"))
            .and_then(|sm| sm.object().and_then(number));
        let keys = ext
            .as_ref()
            .and_then(Value::dict)
            .map(|dict| {
                dict.iter()
                    .map(|(name, value)| {
                        format!(
                            "/{} {}",
                            String::from_utf8_lossy(name.as_bytes()),
                            short(self.doc, value)
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.record(
            Via::Pattern,
            shading,
            space.clone(),
            smoothness,
            transfer,
            pattern.id,
            keys,
        );
    }
}

impl Sink for Collector<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !paint.visible {
            return Flow::Continue;
        }
        let state = paint.state;
        // `/TR`, `/TR2` are not identity: the names `/Identity` and `/Default` are identity.
        let identity = |v: &Option<Value>| {
            v.as_ref().is_none_or(|v| matches!(v.object(), Some(Object::Name(n)) if matches!(n.as_bytes(), b"Identity" | b"Default")))
        };
        let transfer = !identity(&state.device.transfer) || !identity(&state.device.transfer2);
        match &paint.kind {
            PaintKind::Shading { shading, space } => {
                let space = Arc::new((*space).clone());
                self.record(
                    Via::Sh,
                    (*shading).clone(),
                    space,
                    state.smoothness,
                    transfer,
                    None,
                    Vec::new(),
                );
            }
            PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some() {
                    self.pattern_use(&state.fill, transfer);
                }
                if *stroke {
                    self.pattern_use(&state.stroke, transfer);
                }
            }
            PaintKind::Text { .. } => {
                let mode = state.text.render;
                if matches!(mode, 0 | 2 | 4 | 6) {
                    self.pattern_use(&state.fill, transfer);
                }
                if matches!(mode, 1 | 2 | 5 | 6) {
                    self.pattern_use(&state.stroke, transfer);
                }
            }
            PaintKind::Image(_) => {}
        }
        Flow::Continue
    }
}

/// A value of an `/ExtGState` key in short form: name, number, boolean; anything else is a kind
/// (without the string content).
fn short(doc: &Document, object: &Object) -> String {
    match object {
        Object::Null => "null".into(),
        Object::Bool(b) => b.to_string(),
        Object::Int(v) => v.to_string(),
        Object::Real(r) => r.value().to_string(),
        Object::Str(_) => "строка".into(),
        Object::Name(name) => format!("/{}", String::from_utf8_lossy(name.as_bytes())),
        Object::Array(items) if items.iter().all(|i| matches!(i, Object::Name(_))) => format!(
            "[{}]",
            items
                .iter()
                .map(|i| short(doc, i))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        Object::Array(_) => "массив".into(),
        Object::Dict(_) => "словарь".into(),
        Object::Ref(id) => match doc.value(*id) {
            Ok(Some(value)) if value.stream().is_some() => "поток".into(),
            Ok(Some(value)) => match value.object() {
                Some(Object::Ref(_)) | None => "ссылка".into(),
                Some(inner) => short(doc, inner),
            },
            _ => "нет объекта".into(),
        },
    }
}

// ---------- `Order 3` outside shadings (S1-28, R1) ----------

/// `/Order 3` table functions on the page: in shadings, outside them, outside them with `Decode`
/// wider than `Range` (by dictionary).
#[derive(Default)]
struct Order3 {
    inside: usize,
    outside: usize,
    outside_wide: usize,
}

/// At most this many walk nodes of the resources of one page.
const WALK_BUDGET: usize = 1 << 20;

/// Number, also through a reference.
fn direct_number(doc: &Document, object: &Object) -> Option<f64> {
    match object {
        Object::Ref(id) => doc.value(*id).ok()??.object().and_then(number),
        other => number(other),
    }
}

/// Array of numbers, also through a reference.
fn direct_numbers(doc: &Document, object: &Object) -> Option<Vec<f64>> {
    let items = match object {
        Object::Array(items) => items.clone(),
        Object::Ref(id) => match doc.value(*id).ok()??.object()? {
            Object::Array(items) => items.clone(),
            _ => return None,
        },
        _ => return None,
    };
    items.iter().map(|i| direct_number(doc, i)).collect()
}

struct Walk<'d> {
    doc: &'d Document,
    seen: BTreeSet<(ObjId, bool)>,
    budget: usize,
    out: Order3,
}

impl Walk<'_> {
    fn object(&mut self, object: &Object, shading: bool) {
        if self.budget == 0 {
            return;
        }
        self.budget -= 1;
        match object {
            Object::Ref(id) => {
                if !self.seen.insert((*id, shading)) {
                    return;
                }
                let Ok(Some(value)) = self.doc.value(*id) else {
                    return;
                };
                if value.stream().is_some() {
                    if let Some(dict) = value.dict() {
                        self.dict(dict, shading);
                    }
                } else if let Some(object) = value.object() {
                    self.object(object, shading);
                }
            }
            Object::Dict(dict) => self.dict(dict, shading),
            Object::Array(items) => {
                for item in items {
                    self.object(item, shading);
                }
            }
            _ => {}
        }
    }

    fn dict(&mut self, dict: &ifpdf_model::Dict, shading: bool) {
        let shading = shading || dict.contains_key(b"ShadingType");
        let get = |k: &[u8]| dict.get(k).and_then(|o| direct_number(self.doc, o));
        if get(b"FunctionType") == Some(0.0) && get(b"Order") == Some(3.0) {
            if shading {
                self.out.inside += 1;
            } else {
                self.out.outside += 1;
                let range = dict.get(b"Range").and_then(|o| direct_numbers(self.doc, o));
                let decode = dict
                    .get(b"Decode")
                    .and_then(|o| direct_numbers(self.doc, o));
                if let (Some(range), Some(decode)) = (range, decode) {
                    let wide = range.chunks(2).zip(decode.chunks(2)).any(|(r, d)| {
                        let (r0, r1) = (r[0].min(r[r.len() - 1]), r[0].max(r[r.len() - 1]));
                        let (d0, d1) = (d[0].min(d[d.len() - 1]), d[0].max(d[d.len() - 1]));
                        d0 < r0 || d1 > r1
                    });
                    if wide {
                        self.out.outside_wide += 1;
                    }
                }
            }
        }
        for (name, value) in dict.iter() {
            // Back and neighbour references of the page tree, annotations and structure.
            if matches!(
                name.as_bytes(),
                b"Parent" | b"P" | b"Dest" | b"Prev" | b"Next" | b"First" | b"Last" | b"Popup"
            ) {
                continue;
            }
            self.object(value, shading);
        }
    }
}

/// Walk of the page resources and of its annotations.
fn order3(doc: &Document, page: &ifpdf_model::Page<'_>) -> Order3 {
    let mut walk = Walk {
        doc,
        seen: BTreeSet::new(),
        budget: WALK_BUDGET,
        out: Order3::default(),
    };
    walk.dict(page.resources().dict(), false);
    if let Some(annots) = page.dict().get(b"Annots") {
        walk.object(annots, false);
    }
    walk.out
}

// ---------- parse of one shading ----------

/// What is visible from the dictionary and the stream.
#[derive(Default)]
struct Facts {
    kind: i64,
    space: String,
    functions: Vec<String>,
    extend: String,
    bbox: bool,
    background: bool,
    /// R11 branches: 'a' is Lab, ICC with `Range` outside [0, 1]; 'b' is a table `Order 3` with
    /// more than 1 input or more than 8 outputs; 'c' is `/TR`.
    branches: BTreeSet<&'static str>,
    /// R8 kinds (a gs complaint, by the step 0 measurement).
    complaints: BTreeSet<&'static str>,
    /// Silent oddities (gs says nothing, step 0 measurement).
    quirks: BTreeSet<&'static str>,
}

fn family(space: &ColorSpace) -> String {
    match space {
        ColorSpace::DeviceGray => "DeviceGray".into(),
        ColorSpace::DeviceRGB => "DeviceRGB".into(),
        ColorSpace::DeviceCMYK => "DeviceCMYK".into(),
        ColorSpace::CalGray(_) => "CalGray".into(),
        ColorSpace::CalRGB(_) => "CalRGB".into(),
        ColorSpace::CalCMYK(_) => "CalCMYK".into(),
        ColorSpace::Lab(_) => "Lab".into(),
        ColorSpace::IccBased { n, .. } => format!("ICCBased{n}"),
        ColorSpace::Indexed { base, .. } => format!("Indexed({})", family(base)),
        ColorSpace::Pattern { .. } => "Pattern".into(),
        ColorSpace::Separation { .. } => "Separation".into(),
        ColorSpace::DeviceN {
            names, nchannel, ..
        } => {
            format!(
                "{}{}",
                if *nchannel { "NChannel" } else { "DeviceN" },
                names.len()
            )
        }
    }
}

/// Branch (a): Lab or ICC with `Range` outside [0, 1] (for Indexed, by the base).
fn branch_a(doc: &Document, space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Lab(_) => true,
        ColorSpace::IccBased { profile, .. } => {
            let Src::Value(value) = profile else {
                return false;
            };
            let Some(stream) = deref(doc, value.clone()) else {
                return false;
            };
            key(doc, &stream, b"Range")
                .and_then(|range| numbers(doc, &range))
                .is_some_and(|range| range.iter().any(|&v| !(0.0..=1.0).contains(&v)))
        }
        ColorSpace::Indexed { base, .. } => branch_a(doc, base),
        _ => false,
    }
}

/// Function: (inputs, outputs); the description goes to `out`, branch (b) to `facts`.
fn function(
    doc: &Document,
    value: &Value,
    depth: usize,
    facts: &mut Facts,
) -> Option<(usize, usize)> {
    if depth > 8 {
        return None;
    }
    let kind = int_key(doc, value, b"FunctionType")?;
    let domain = key(doc, value, b"Domain").and_then(|d| numbers(doc, &d))?;
    let inputs = domain.len() / 2;
    let range_out = key(doc, value, b"Range")
        .and_then(|r| numbers(doc, &r))
        .map(|r| r.len() / 2);
    match kind {
        0 => {
            let order = int_key(doc, value, b"Order").unwrap_or(1);
            let outputs = range_out.unwrap_or(0);
            facts
                .functions
                .push(format!("0(in{inputs},order{order},out{outputs})"));
            if order == 3 || inputs > 1 || outputs > 8 {
                facts.branches.insert("b");
            }
            Some((inputs, outputs))
        }
        2 => {
            let c0 = key(doc, value, b"C0")
                .and_then(|c| numbers(doc, &c))
                .map_or(1, |c| c.len());
            facts.functions.push("2".into());
            Some((inputs, c0))
        }
        3 => {
            facts.functions.push("3".into());
            let list = key(doc, value, b"Functions")?;
            let Some(Object::Array(items)) = list.object() else {
                return None;
            };
            let encode = key(doc, value, b"Encode")
                .and_then(|e| numbers(doc, &e))
                .unwrap_or_default();
            let mut outputs = None;
            for k in 0..items.len() {
                let sub = deref(doc, list.item(k)?)?;
                let (_, out) = function(doc, &sub, depth + 1, facts)?;
                outputs = Some(out);
                // In a subfunction `Domain` covers its `Encode` pair (measurement: case 165).
                if let (Some(d), Some(pair)) = (
                    key(doc, &sub, b"Domain").and_then(|d| numbers(doc, &d)),
                    encode.get(2 * k..2 * k + 2),
                ) && let ([d0, d1, ..], [e0, e1]) = (d.as_slice(), pair)
                    && !(d0 <= e0 && d1 >= e1)
                {
                    facts.complaints.insert("domain_cover");
                }
            }
            Some((inputs, outputs.unwrap_or(0)))
        }
        4 => {
            facts.functions.push("4".into());
            Some((inputs, range_out.unwrap_or(0)))
        }
        _ => None,
    }
}

/// `Function` of a shading: one, or an array with one per component.
fn functions(
    doc: &Document,
    shading: &Value,
    inputs: usize,
    components: usize,
    facts: &mut Facts,
) -> Option<Vec<f64>> {
    let value = key(doc, shading, b"Function")?;
    let mut domains = Vec::new();
    match value.object() {
        Some(Object::Array(items)) => {
            if items.len() != components {
                facts.complaints.insert("function_arity");
            }
            for k in 0..items.len() {
                let Some(sub) = value.item(k).and_then(|v| deref(doc, v)) else {
                    facts.complaints.insert("function");
                    continue;
                };
                match function(doc, &sub, 0, facts) {
                    Some((i, o)) if i == inputs && o == 1 => {}
                    _ => {
                        facts.complaints.insert("function_arity");
                    }
                }
                if let Some(d) = key(doc, &sub, b"Domain").and_then(|d| numbers(doc, &d)) {
                    domains = d;
                }
            }
        }
        _ => {
            match function(doc, &value, 0, facts) {
                Some((i, o)) if i == inputs && o == components => {}
                _ => {
                    facts.complaints.insert("function_arity");
                }
            }
            domains = key(doc, &value, b"Domain")
                .and_then(|d| numbers(doc, &d))
                .unwrap_or_default();
        }
    }
    Some(domains)
}

fn facts(doc: &Document, item: &Use) -> Facts {
    let mut f = Facts::default();
    let shading = &item.shading;
    f.kind = int_key(doc, shading, b"ShadingType").unwrap_or(0);
    f.space = family(&item.space);
    f.bbox = shading.key(b"BBox").is_some();
    f.background = shading.key(b"Background").is_some();
    if branch_a(doc, &item.space) {
        f.branches.insert("a");
    }
    if item.transfer {
        f.branches.insert("c");
    }
    if let Some(bbox) = key(doc, shading, b"BBox").and_then(|b| numbers(doc, &b))
        && bbox.len() < 4
    {
        f.complaints.insert("bbox");
    }
    let components = if matches!(f.kind, 4..=7) && shading.key(b"Function").is_some() {
        1
    } else {
        item.space.components()
    };
    match f.kind {
        1..=3 => {
            let inputs = if f.kind == 1 { 2 } else { 1 };
            let domain_f = functions(doc, shading, inputs, item.space.components(), &mut f);
            if domain_f.is_none() {
                f.complaints.insert("no_function");
            }
            let domain_s = key(doc, shading, b"Domain").and_then(|d| numbers(doc, &d));
            if f.kind == 1 {
                let ds = domain_s.unwrap_or(vec![0.0, 1.0, 0.0, 1.0]);
                cover(&mut f, domain_f.as_deref(), &ds);
                return f;
            }
            match (f.kind, &domain_s) {
                (2, Some(d)) if d.len() != 2 => {
                    f.complaints.insert("domain");
                }
                (3, Some(d)) if d.len() > 4 || d.len() < 2 => {
                    f.complaints.insert("domain");
                }
                (3, Some(d)) if d.len() == 4 => {
                    f.quirks.insert("domain_4");
                }
                _ => {}
            }
            let ds = domain_s.unwrap_or(vec![0.0, 1.0]);
            if let [d0, d1, ..] = ds.as_slice() {
                if f.kind == 3 && d0 == d1 {
                    f.complaints.insert("domain_equal");
                }
                if f.kind == 2 && d0 == d1 {
                    f.quirks.insert("domain_equal");
                }
            }
            cover(&mut f, domain_f.as_deref(), &ds[..ds.len().min(2)]);
            let coords = key(doc, shading, b"Coords")
                .and_then(|c| numbers(doc, &c))
                .unwrap_or_default();
            let need = if f.kind == 2 { 4 } else { 6 };
            if coords.len() > need {
                f.complaints.insert("coords");
            } else if coords.len() < need {
                f.quirks.insert("coords_short");
            }
            if f.kind == 3
                && (coords.get(2).is_some_and(|&r| r < 0.0)
                    || coords.get(5).is_some_and(|&r| r < 0.0))
            {
                f.complaints.insert("radius");
            }
            let extend = key(doc, shading, b"Extend");
            f.extend = match extend.as_ref().and_then(|e| e.object()) {
                None => "ff".into(),
                Some(Object::Array(items)) if items.len() <= 2 => {
                    let mut text = String::new();
                    for k in 0..2 {
                        match items.get(k) {
                            None | Some(Object::Bool(false)) => text.push('f'),
                            Some(Object::Bool(true)) => text.push('t'),
                            Some(_) => {
                                f.complaints.insert("extend");
                                text.push('?');
                            }
                        }
                    }
                    text
                }
                Some(_) => {
                    f.complaints.insert("extend");
                    "?".into()
                }
            };
        }
        4..=7 => {
            if shading.key(b"Function").is_some() {
                let _ = functions(doc, shading, 1, item.space.components(), &mut f);
            }
            mesh(doc, shading, f.kind, components, &mut f);
        }
        _ => {
            f.complaints.insert("type");
        }
    }
    f
}

/// `Domain` of a function covers `Domain` of the shading (measurement: cases 164, 165).
fn cover(f: &mut Facts, domain_f: Option<&[f64]>, domain_s: &[f64]) {
    let Some(df) = domain_f else { return };
    for (pair_f, pair_s) in df.chunks(2).zip(domain_s.chunks(2)) {
        if let ([f0, f1], [s0, s1]) = (pair_f, pair_s)
            && !(f0 <= s0 && f1 >= s1)
        {
            f.complaints.insert("domain_cover");
        }
    }
}

/// Reading of the mesh stream: flags, truncations (`research/26` §11.1, §12.1; step 0 measurement).
fn mesh(doc: &Document, shading: &Value, kind: i64, components: usize, f: &mut Facts) {
    let bpc = int_key(doc, shading, b"BitsPerCoordinate").unwrap_or(-1);
    let bpcm = int_key(doc, shading, b"BitsPerComponent").unwrap_or(-1);
    let bpf = int_key(doc, shading, b"BitsPerFlag").unwrap_or(-1);
    if ![1, 2, 4, 8, 12, 16, 24, 32].contains(&bpc) || ![1, 2, 4, 8, 12, 16].contains(&bpcm) {
        f.complaints.insert("bits");
        return;
    }
    if kind != 5 && ![2, 4, 8].contains(&bpf) {
        f.complaints.insert("bits");
        return;
    }
    if kind == 5 && int_key(doc, shading, b"VerticesPerRow").unwrap_or(0) < 2 {
        f.complaints.insert("vertices_per_row");
        return;
    }
    let decode = key(doc, shading, b"Decode")
        .and_then(|d| numbers(doc, &d))
        .unwrap_or_default();
    let need = 4 + 2 * components;
    if decode.len() > need {
        f.complaints.insert("decode");
        return;
    }
    if decode.len() < need {
        f.quirks.insert("decode_short");
    }
    let Some(stream) = shading.stream() else {
        f.complaints.insert("stream");
        return;
    };
    let mut data = Vec::new();
    let mut work = Work::new(usize::MAX);
    if doc
        .decode(stream, MESH_BUDGET, &mut work, |block| {
            data.extend_from_slice(block)
        })
        .is_err()
    {
        f.complaints.insert("stream");
        return;
    }
    let (bpc, bpcm, bpf) = (bpc as usize, bpcm as usize, bpf.max(0) as usize);
    let vertex = 2 * bpc + components * bpcm;
    let bytes = |bits: usize| bits.div_ceil(8);
    let len = data.len();
    let mut at = 0usize;
    let flag_at = |at: usize| -> Option<u32> {
        let byte = *data.get(at)?;
        Some(u32::from(byte) >> (8 - bpf.min(8)))
    };
    match kind {
        4 => {
            let step = bytes(bpf + vertex);
            let mut first = true;
            while at < len {
                let Some(flag) = flag_at(at) else { break };
                if first && flag != 0 {
                    f.complaints.insert("first_flag");
                }
                first = false;
                match flag {
                    0 => {
                        if at + 3 * step > len {
                            f.complaints.insert("truncated");
                            break;
                        }
                        at += 3 * step;
                    }
                    1 | 2 => {
                        if at + step > len {
                            f.complaints.insert("truncated");
                            break;
                        }
                        at += step;
                    }
                    _ => {
                        f.complaints.insert("flag");
                        break;
                    }
                }
            }
        }
        5 => {
            let per_row = int_key(doc, shading, b"VerticesPerRow").unwrap_or(2).max(2) as usize;
            let step = bytes(vertex);
            let row = per_row.saturating_mul(step);
            if len % row != 0 {
                f.quirks.insert("partial_row");
            }
        }
        _ => {
            let points = if kind == 6 { 12 } else { 16 };
            let mut first = true;
            while at < len {
                let Some(flag) = flag_at(at) else { break };
                if first && flag != 0 {
                    f.complaints.insert("first_flag");
                    break;
                }
                first = false;
                let (p, c) = match flag {
                    0 => (points, 4),
                    1..=3 => (points - 4, 2),
                    _ => {
                        f.complaints.insert("flag");
                        break;
                    }
                };
                let size = bytes(bpf + p * 2 * bpc + c * components * bpcm);
                if at + size > len {
                    f.complaints.insert("truncated");
                    break;
                }
                at += size;
            }
        }
    }
}

// ---------- pages ----------

#[derive(Default)]
struct Totals {
    files: usize,
    open_errors: usize,
    pages: usize,
    page_errors: usize,
    pages_shading: usize,
    pages_no_r10: usize,
    pages_ready: usize,
    pages_branch: usize,
    pages_complaint: usize,
    pages_ready_clean: usize,
    files_shading: BTreeSet<usize>,
    uses: BTreeMap<String, usize>,
    unique: BTreeSet<(usize, ObjId)>,
    by: BTreeMap<String, BTreeMap<String, usize>>,
    blockers: BTreeMap<String, usize>,
    /// Pages without R10 that are still not ready: by task, the pages and the pages that wait only
    /// for it.
    tasks: BTreeMap<String, (usize, usize)>,
    repeats: usize,
    repairs: BTreeMap<String, usize>,
}

impl Totals {
    fn count(&mut self, table: &str, key: impl Into<String>) {
        *self
            .by
            .entry(table.to_string())
            .or_default()
            .entry(key.into())
            .or_default() += 1;
    }
}

/// A feature is ready as in `ifpdf_render::missing` after part 3
/// (`crates/ifpdf-render/src/census.rs`: tasks R4, R5, R7, R8, R11 (layers since part 1 of S1-21,
/// annotation appearance since part 2); of R9 all shading types 1–7 and the shading pattern;
/// stroking with a pattern).
/// Cross-check: the pages that are 'ready' here are the same as those tagged `ready` in the
/// `census` example (`measurements.md` §14).
fn ready_task(feature: Feature) -> bool {
    matches!(
        feature.task(),
        "R4" | "R5" | "R7" | "R8" | "R11" | "R11 layers"
    ) || matches!(
        feature,
        Feature::ShadingFunction
            | Feature::ShadingAxial
            | Feature::ShadingRadial
            | Feature::ShadingFreeForm
            | Feature::ShadingLattice
            | Feature::ShadingCoons
            | Feature::ShadingTensor
            | Feature::ShadingPattern
            | Feature::StrokePattern
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(list) = args.next() else {
        eprintln!("a list is needed: a path or path<TAB>label");
        std::process::exit(2);
    };
    let out_dir = args.next();
    let text = std::fs::read_to_string(&list).unwrap_or_else(|error| {
        eprintln!("{list}: {error}");
        std::process::exit(2);
    });
    let mut totals = Totals::default();
    let mut pages_tsv = String::from(
        "input\tpage\tuses\ttypes\tspaces\tfunctions\tbranches\tcomplaints\tquirks\tr10\tblockers\n",
    );
    let mut exceptions = String::from("input\tpage\tbranches\tcomplaints\n");
    let mut pattern_keys = String::from("input\tpage\tready\tkeys\n");
    let mut prod = Totals::default();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let (path, label) = match line.split_once('\t') {
            Some((path, label)) => (path, Some(label)),
            None => (line, None),
        };
        let name = label.unwrap_or(path).to_string();
        let is_prod = label.is_some_and(|l| l.starts_with("prod-"));
        totals.files += 1;
        if is_prod {
            prod.files += 1;
        }
        let Ok(bytes) = std::fs::read(path) else {
            totals.open_errors += 1;
            continue;
        };
        let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
            totals.open_errors += 1;
            continue;
        };
        let Ok(read) = Interpreter::new(&doc, Options::default()) else {
            totals.open_errors += 1;
            continue;
        };
        let interpreter = read.value;
        for number in 1..=doc.page_count() {
            totals.pages += 1;
            if is_prod {
                prod.pages += 1;
            }
            let Some(Ok(page)) = doc.page(number) else {
                totals.page_errors += 1;
                continue;
            };
            let mut collector = Collector {
                doc: &doc,
                uses: Vec::new(),
                seen: BTreeSet::new(),
                repeats: 0,
            };
            let Ok(outcome) = interpreter.run(&page, &mut collector) else {
                totals.page_errors += 1;
                continue;
            };
            let cubic = order3(&doc, &page);
            for t in std::iter::once(&mut totals).chain(is_prod.then_some(&mut prod)) {
                for (what, n) in [
                    ("в шейдингах", cubic.inside),
                    ("вне шейдингов", cubic.outside),
                    ("вне шейдингов, Decode шире Range", cubic.outside_wide),
                ] {
                    if n > 0 {
                        t.count("Order 3 — страниц", what);
                        for _ in 0..n {
                            t.count("Order 3 — функций (по странице)", what);
                        }
                    }
                }
            }
            let refused: Vec<String> = outcome
                .repairs
                .iter()
                .filter(|w| w.text.starts_with("sh:") || w.text.contains("shading"))
                .map(|w| w.text.split(':').next().unwrap_or("").to_string())
                .collect();
            if collector.uses.is_empty() && refused.is_empty() {
                continue;
            }
            let r10 = outcome.features.iter().any(|f| f.task() == "R10");
            let blockers: BTreeSet<&str> = outcome
                .features
                .iter()
                .filter(|f| !ready_task(**f) && f.task() != "R10")
                .map(|f| f.name())
                .collect();
            let tasks: BTreeSet<&str> = outcome
                .features
                .iter()
                .filter(|f| !ready_task(**f) && f.task() != "R10")
                .map(|f| f.task())
                .collect();
            let mut page_types = BTreeSet::new();
            let mut page_spaces = BTreeSet::new();
            let mut page_functions = BTreeSet::new();
            let mut page_branches = BTreeSet::new();
            let mut page_complaints: BTreeSet<&str> = BTreeSet::new();
            let mut page_quirks = BTreeSet::new();
            let page_ext: BTreeSet<String> = collector
                .uses
                .iter()
                .flat_map(|item| item.ext.iter().cloned())
                .collect();
            let ready = !r10 && blockers.is_empty();
            if !page_ext.is_empty() {
                let _ = writeln!(
                    pattern_keys,
                    "{name}\t{number}\t{}\t{}",
                    u8::from(ready),
                    page_ext.iter().cloned().collect::<Vec<_>>().join(",")
                );
            }
            if !refused.is_empty() {
                page_complaints.insert("interpreter_refused");
            }
            let mut per_page: Vec<(Facts, Via, Option<f64>, Option<ObjId>)> = Vec::new();
            for item in &collector.uses {
                let f = facts(&doc, item);
                per_page.push((f, item.via, item.smoothness, item.key.1.or(item.key.2)));
            }
            for (f, via, sm, id) in &per_page {
                page_types.insert(f.kind);
                page_spaces.insert(f.space.clone());
                for func in &f.functions {
                    page_functions.insert(func.clone());
                }
                page_branches.extend(f.branches.iter().copied());
                page_complaints.extend(f.complaints.iter().copied());
                page_quirks.extend(f.quirks.iter().copied());
                for t in std::iter::once(&mut totals).chain(is_prod.then_some(&mut prod)) {
                    *t.uses.entry(format!("{via:?}")).or_default() += 1;
                    if let Some(id) = id {
                        t.unique.insert((index, *id));
                    }
                    t.count("тип", f.kind.to_string());
                    t.count("пространство", f.space.clone());
                    t.count("тип и пространство", format!("{} {}", f.kind, f.space));
                    for func in &f.functions {
                        t.count("функция", func.clone());
                    }
                    if f.functions.is_empty() {
                        t.count("функция", "нет");
                    }
                    if matches!(f.kind, 2 | 3) {
                        t.count("Extend", f.extend.clone());
                    }
                    t.count("BBox", if f.bbox { "есть" } else { "нет" });
                    t.count("Background", if f.background { "есть" } else { "нет" });
                    let sm_text = match (via, sm) {
                        (Via::Sh, Some(v)) => format!("sh {v}"), // 0: not set, or 0
                        (Via::Pattern, Some(v)) => format!("паттерн {v}"),
                        (Via::Pattern, None) => "паттерн без /SM".into(),
                        (Via::Sh, None) => "sh ?".into(),
                    };
                    t.count("/SM", sm_text);
                    if matches!(f.kind, 1 | 4..=7) {
                        let sm_value = sm.unwrap_or(0.0);
                        t.count(
                            "/SM у 1, 4–7",
                            if sm_value > 0.02 {
                                format!("{sm_value} (> 0,02)")
                            } else {
                                format!("{sm_value}")
                            },
                        );
                    }
                    for b in &f.branches {
                        t.count("ветка Р11", *b);
                    }
                    for c in &f.complaints {
                        t.count("вид Р8", *c);
                    }
                    for q in &f.quirks {
                        t.count("молча", *q);
                    }
                }
            }
            for t in std::iter::once(&mut totals).chain(is_prod.then_some(&mut prod)) {
                t.pages_shading += 1;
                t.files_shading.insert(index);
                t.repeats += collector.repeats;
                for k in &page_ext {
                    t.count("ключ /ExtGState паттерна — страниц", k.clone());
                    if ready {
                        t.count("ключ /ExtGState паттерна — готовых страниц", k.clone());
                    }
                }
                for r in &refused {
                    *t.repairs.entry(r.clone()).or_default() += 1;
                }
                if !r10 {
                    t.pages_no_r10 += 1;
                    if blockers.is_empty() {
                        t.pages_ready += 1;
                        if page_branches.is_empty() && page_complaints.is_empty() {
                            t.pages_ready_clean += 1;
                        }
                    } else {
                        for b in &blockers {
                            *t.blockers.entry((*b).to_string()).or_default() += 1;
                        }
                        for task in &tasks {
                            let entry = t.tasks.entry((*task).to_string()).or_default();
                            entry.0 += 1;
                            if tasks.len() == 1 {
                                entry.1 += 1;
                            }
                        }
                    }
                }
                if !page_branches.is_empty() {
                    t.pages_branch += 1;
                }
                if !page_complaints.is_empty() {
                    t.pages_complaint += 1;
                }
            }
            let join = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join(",");
            let _ = writeln!(
                pages_tsv,
                "{name}\t{number}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                per_page.len(),
                page_types
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
                join(&page_spaces),
                join(&page_functions),
                page_branches.iter().copied().collect::<Vec<_>>().join(","),
                page_complaints
                    .iter()
                    .copied()
                    .collect::<Vec<_>>()
                    .join(","),
                page_quirks.iter().copied().collect::<Vec<_>>().join(","),
                u8::from(r10),
                blockers.iter().copied().collect::<Vec<_>>().join(","),
            );
            if !page_branches.is_empty() || !page_complaints.is_empty() {
                let _ = writeln!(
                    exceptions,
                    "{name}\t{number}\t{}\t{}",
                    page_branches.iter().copied().collect::<Vec<_>>().join(","),
                    page_complaints
                        .iter()
                        .copied()
                        .collect::<Vec<_>>()
                        .join(",")
                );
            }
        }
    }
    if let Some(dir) = out_dir {
        let dir = std::path::Path::new(&dir);
        if std::fs::create_dir_all(dir).is_err()
            || std::fs::write(dir.join("pages.tsv"), &pages_tsv).is_err()
            || std::fs::write(dir.join("exceptions.tsv"), &exceptions).is_err()
            || std::fs::write(dir.join("pattern_keys.tsv"), &pattern_keys).is_err()
        {
            eprintln!("{}: cannot write", dir.display());
            std::process::exit(2);
        }
    }
    print!("{}", report("Corpus (the whole list)", &totals));
    print!("{}", report("prod-1…3", &prod));
}

fn report(title: &str, t: &Totals) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## {title}\n");
    let _ = writeln!(
        out,
        "- Files: {}; not opened: {}; pages: {}; pages with a run refusal: {}.",
        t.files, t.open_errors, t.pages, t.page_errors
    );
    let _ = writeln!(
        out,
        "- Pages with shadings: {} (files: {}); without R10 features: {}; of them without the features of other not-ready tasks (R4, R5, R7, R8 are ready; of R9 types 1–7, pattern shading and stroke with a pattern): {}; of them without the R11 branches and R8 kinds: {}.",
        t.pages_shading,
        t.files_shading.len(),
        t.pages_no_r10,
        t.pages_ready,
        t.pages_ready_clean
    );
    let _ = writeln!(
        out,
        "- Pages with R11 branches: {}; with R8 kinds: {}.",
        t.pages_branch, t.pages_complaint
    );
    let _ = writeln!(
        out,
        "- Shading draws (without repeats on a page): {}; repeats on a page: {}; distinct shading and pattern objects: {}.",
        t.uses.values().sum::<usize>(),
        t.repeats,
        t.unique.len()
    );
    for (via, n) in &t.uses {
        let _ = writeln!(out, "  - {via}: {n}");
    }
    if !t.repairs.is_empty() {
        let _ = writeln!(
            out,
            "- Interpreter refusals on a shading (`pdf.gs_repair`): {:?}",
            t.repairs
        );
    }
    if !t.tasks.is_empty() {
        let _ = writeln!(
            out,
            "- What the pages without R10 but not ready are busy with (task — pages / waiting only for it): {}",
            t.tasks
                .iter()
                .map(|(k, (n, only))| format!("{k} {n} / {only}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !t.blockers.is_empty() {
        let _ = writeln!(
            out,
            "- What the pages without R10 but not ready are busy with (feature — pages): {}",
            t.blockers
                .iter()
                .map(|(k, v)| format!("{k} {v}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for (table, counts) in &t.by {
        let _ = writeln!(
            out,
            "- {table}: {}",
            counts
                .iter()
                .map(|(k, v)| format!("{k} — {v}"))
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    out.push('\n');
    out
}
