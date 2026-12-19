//! The corpus census by the features of S1-55 (step 0 of P1 and P2, the brief): without writing,
//! only counting. With P2 the glyphs are also counted by the true show mode (`tglyphs_*`): the `Tr`
//! mode of the show operator event, which arrives after all the drawings of the show (for `Tr` 2, 6
//! with a tiling pattern fill, drawings 0 and 1 of one glyph; 1 repeats 0 and is not counted). The
//! features 'not in P2' are the keys `p2_*`. With P3 (step 0.3) the Type 3 features, the keys
//! `t3_*`: a lexical pass over the `CharProcs` streams (once per font) and the glyph calls (`enter`
//! and `leave` of the region `Scope::Glyph`): the drawings inside are in glyph space (the drawing
//! CTM × (FontMatrix × Trm)⁻¹), the box is by the path anchor points (for a curve with the control
//! points). Run: `cargo run --release -p ifpdf-text-paths --example text_paths_census -- <list>
//! <output.tsv>`; the list is lines 'group<TAB>path' (`pub`, `web`, `prod`). One output line per
//! file: the group, the label (for `prod` the file name without path and extension, for the others
//! the path), then `key=number` pairs. Finished files are skipped on a restart. There are no font
//! names, colourants or `/Info` in the output.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write as _;
use std::sync::Arc;
use std::time::Instant;

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_content::{
    Flow, Font, FontKind, Interpreter, Lookup, Operator, Options, Paint, PaintKind, Scope, Segment,
    Sink,
};
use ifpdf_font::{Fonts, Format, Library, Limits as FontLimits, Refusal};
use ifpdf_model::{Body, Bytes, Category, Document, Limits, ObjId, Object};

type Counts = BTreeMap<String, u64>;
/// The outline box, its matrix, whether there are segments and points (`Outline::points`): by
/// (font, code).
type Boxes = HashMap<(usize, u32), Option<Shape>>;

#[derive(Clone, Copy)]
struct Shape {
    bbox: [f64; 4],
    matrix: [f64; 6],
    segments: bool,
    points: bool,
}

/// A glyph drawing: the code, det(M) = 0 with an invertible CTM, the outline points, the box
/// (device).
struct Glyph {
    code: u32,
    degenerate: bool,
    points: bool,
    bbox: Option<[f64; 4]>,
}

/// A show drawing before its operator (P2): the drawing mode, the colours, the transparency, the
/// CTM.
struct Drawn {
    kind: &'static str,
    mode: u8,
    visible: bool,
    type3: bool,
    stroke_tiled: bool,
    /// Non-trivial transparency of the fill and the stroke (by rule R12).
    alpha: [bool; 2],
    ctm: [f64; 6],
    /// The stroke box margin in x and y in device space (brief P2, item 5).
    pad: [f64; 2],
    glyphs: Vec<Glyph>,
}

/// The P2 text object: the mode, whether a glyph is shown (visible, not Type 3, as in the
/// interpreter), the clip glyphs, the CTM of the clip glyphs, the R12 boxes with a stroke.
#[derive(Default)]
struct Obj {
    mode: u8,
    shown: bool,
    clip: u64,
    clip_degenerate: u64,
    ctms: Vec<[f64; 6]>,
    stroke: bool,
    alpha: bool,
    boxes: Vec<[f64; 4]>,
}

fn bump(c: &mut Counts, key: &str, n: u64) {
    *c.entry(key.to_string()).or_default() += n;
}

struct Census<'d, 'l> {
    doc: &'d Document,
    fonts: Fonts<'d, 'l>,
    c: Counts,
    /// Font → kind (`T1`, `TT`, `CFF`, `CIDTT`, `CIDCFF`, `T3`, `ERR`).
    kinds: HashMap<usize, &'static str>,
    executed: BTreeSet<ObjId>,
    calls: HashMap<(ObjId, u64, usize), (u64, u8)>,
    /// The glyphs of the show before the current batch: the batches of one show (and Type 3 glyphs
    /// one by one) come in a row, the show operator after them.
    base: usize,
    context: BTreeSet<ObjId>,
    xobject: Option<ObjId>,
    extgstate: Option<ObjId>,
    /// The text object: TK at BT, the boxes of drawing glyphs with transparency.
    tk: bool,
    boxes: Vec<[f64; 4]>,
    many: bool,
    outlines: Boxes,
    scopes: Vec<(bool, Option<ObjId>)>,
    small: bool,
    type3: BTreeSet<ObjId>,
    /// The fonts of the file already counted (by dictionary number).
    seen: BTreeSet<ObjId>,
    unmapped: bool,
    other_refusal: bool,
    drawn: Vec<Drawn>,
    obj: Option<Obj>,
    /// The drawings and the text object of the caller (`enter` saves, `leave` restores).
    saved: Vec<(Vec<Drawn>, Option<Obj>)>,
    /// P3: the `CharProcs` streams of the file and the glyph calls.
    t3: T3,
    /// P3: the glyph CTM (FontMatrix × Trm) and the stream: from the Type 3 glyph of the show to
    /// `enter`.
    pending: Option<([f64; 6], Option<ObjId>)>,
    glyph_calls: Vec<Call>,
}

/// P3: the `CharProcs` streams of the file (by number): the `d1` box (normalized; `None`: not
/// `d1`); called, drawing, drawing outside the `d1` box.
#[derive(Default)]
struct T3 {
    procs: HashMap<ObjId, Option<[f64; 4]>>,
    called: BTreeSet<ObjId>,
    drew: BTreeSet<ObjId>,
    beyond: BTreeSet<ObjId>,
}

/// P3: a Type 3 glyph call: the inverse glyph CTM, the stream, the show mode, whether it drew, the
/// box of the drawings in glyph space.
struct Call {
    inv: Option<[f64; 6]>,
    proc_id: Option<ObjId>,
    render: u8,
    drew: bool,
    ext: Option<[f64; 4]>,
}

fn inv6(m: &[f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    Some([a, b, c, d, -(m[4] * a + m[5] * c), -(m[4] * b + m[5] * d)])
}

fn num(o: &Object) -> Option<f64> {
    match o {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

fn union(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// The dictionary of an object (for a stream its dictionary); a reference is dereferenced.
fn dict_of(doc: &Document, o: &Object) -> Option<ifpdf_model::Dict> {
    match o {
        Object::Dict(d) => Some(d.clone()),
        Object::Ref(r) => match &doc.get(*r).ok().flatten()?.body {
            Body::Object(Object::Dict(d)) => Some(d.clone()),
            Body::Stream(st) => Some(st.dict.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// The colour space of `cs`/`CS`, `/CS` or `/ColorSpace` in `BI`: a resource name (brief P3, item
/// 5): a name that is not `Device*`, `G`, `RGB`, `CMYK`, `Pattern`.
fn res_space(o: &Object) -> bool {
    o.as_name().is_some_and(|n| {
        !n.starts_with(b"Device") && !matches!(n, b"G" | b"RGB" | b"CMYK" | b"Pattern")
    })
}

/// The operators of item 7 of brief P3 that are not written into a `d1` form or are refused.
const D1_OPS: [&[u8]; 21] = [
    b"CS", b"cs", b"SC", b"SCN", b"sc", b"scn", b"G", b"g", b"RG", b"rg", b"K", b"k", b"ri", b"sh",
    b"gs", b"S", b"s", b"B", b"B*", b"b", b"b*",
];

fn kind_of(fonts: &mut Fonts<'_, '_>, font: &Arc<Font>) -> &'static str {
    if font.kind == FontKind::Type3 {
        return "T3";
    }
    match fonts.program(font) {
        Ok(p) => match (font.kind == FontKind::Type0, p.format) {
            (true, Format::TrueType) => "CIDTT",
            (true, _) => "CIDCFF",
            (false, Format::TrueType) => "TT",
            (false, Format::Type1) => "T1",
            (false, Format::Cff) => "CFF",
        },
        Err(_) => "ERR",
    }
}

fn mul(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn boxed(b: [f64; 4], m: &[f64; 6]) -> [f64; 4] {
    let pts = [[b[0], b[1]], [b[0], b[3]], [b[2], b[1]], [b[2], b[3]]]
        .map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    let xs = pts.map(|p| p[0]);
    let ys = pts.map(|p| p[1]);
    let lo = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
    let hi = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
    [lo(xs), lo(ys), hi(xs), hi(ys)]
}

fn shows_text(doc: &Document, id: ObjId) -> bool {
    operators(doc, OpTarget::Stream(id)).is_ok_and(|ops| {
        ops.iter()
            .any(|o| matches!(o.name.as_slice(), b"Tj" | b"TJ" | b"'" | b"\"" | b"Tf"))
    })
}

impl Census<'_, '_> {
    fn type3(&mut self, font: &Arc<Font>) {
        let Some(id) = font.value.id() else { return };
        if !self.type3.insert(id) {
            return;
        }
        let Some(dict) = font.value.dict() else {
            return;
        };
        if dict.get(b"Resources").is_none() {
            bump(&mut self.c, "t3_nores_fonts", 1);
        }
        let procs = match dict.get(b"CharProcs") {
            Some(Object::Ref(r)) => self.doc.get(*r).ok().flatten().and_then(|p| match &p.body {
                Body::Object(Object::Dict(d)) => Some(d.clone()),
                _ => None,
            }),
            Some(Object::Dict(d)) => Some(d.clone()),
            _ => None,
        };
        let res = dict.get(b"Resources").and_then(|r| dict_of(self.doc, r));
        let has_res = dict.get(b"Resources").is_some();
        let lookup = |cat: &[u8], name: &[u8]| {
            res.as_ref()
                .and_then(|r| r.get(cat))
                .and_then(|c| dict_of(self.doc, c))
                .and_then(|c| c.get(name).and_then(|o| dict_of(self.doc, o)))
        };
        if let Some(t) = font.type3.as_ref() {
            if t.degenerate {
                bump(&mut self.c, "t3_degenerate_matrix", 1);
            }
            let mut by: HashMap<ObjId, u64> = HashMap::new();
            for v in t.procs.values() {
                if let Some(id) = v.id() {
                    *by.entry(id).or_default() += 1;
                }
            }
            let shared = by.values().filter(|n| **n > 1).sum::<u64>();
            bump(&mut self.c, "t3_shared_codes", shared);
        }
        let mut nores_calls = false;
        for (_, v) in procs.iter().flat_map(|d| d.iter()) {
            let Some(r) = v.as_ref_id() else { continue };
            let Ok(ops) = operators(self.doc, OpTarget::Stream(r)) else {
                bump(&mut self.c, "t3_proc_error", 1);
                continue;
            };
            let first = ops.first();
            let name = first.map(|o| o.name.as_slice()).unwrap_or_default();
            let d1 = name == b"d1";
            let key = match name {
                b"d1" => "t3_d1",
                b"d0" => "t3_d0",
                _ => "t3_first_other",
            };
            bump(&mut self.c, key, 1);
            let bbox = first.filter(|_| d1).and_then(|o| {
                let v: Vec<f64> = o.operands.iter().filter_map(num).collect();
                (v.len() == 6).then(|| {
                    [
                        v[2].min(v[4]),
                        v[3].min(v[5]),
                        v[2].max(v[4]),
                        v[3].max(v[5]),
                    ]
                })
            });
            self.t3.procs.insert(r, bbox);
            let has = |names: &[&[u8]]| ops.iter().any(|o| names.contains(&o.name.as_slice()));
            if has(&[b"BT"]) {
                bump(&mut self.c, "t3_text_inside", 1);
            }
            let last_name = |o: &ifpdf_content::edit::OpRecord| {
                o.operands.last().is_some_and(|x| x.as_name().is_some())
            };
            let mut calls = false;
            let mut pattern = false;
            let mut bi_res = false;
            let mut seen_keys: BTreeSet<&'static str> = BTreeSet::new();
            let mut mark = |k: &'static str| {
                seen_keys.insert(k);
            };
            for o in &ops {
                let n = o.name.as_slice();
                match n {
                    b"Do" | b"gs" | b"sh" | b"Tf" => {
                        calls |= o.operands.iter().any(|x| x.as_name().is_some());
                    }
                    b"scn" | b"SCN" if last_name(o) => {
                        calls = true;
                        pattern = true;
                    }
                    b"BDC" | b"DP" => {
                        calls |= o.operands.get(1).is_some_and(|x| x.as_name().is_some());
                    }
                    b"cs" | b"CS" => {
                        let op = o.operands.first();
                        calls |= op.is_some_and(res_space);
                        pattern |= op.and_then(Object::as_name) == Some(b"Pattern");
                    }
                    b"BI" => {
                        let d = o.inline.as_ref().and_then(|i| i.dict.as_ref());
                        let space = d.and_then(|d| d.get(b"CS").or_else(|| d.get(b"ColorSpace")));
                        if space.is_some_and(res_space) {
                            calls = true;
                            bi_res = true;
                        }
                    }
                    _ => {}
                }
                if d1 {
                    if let Some(k) = D1_OPS.iter().find(|k| **k == n) {
                        let key: &'static str = match *k {
                            b"CS" => "t3_d1_op_CS",
                            b"cs" => "t3_d1_op_cs",
                            b"SC" => "t3_d1_op_SC",
                            b"SCN" => "t3_d1_op_SCN",
                            b"sc" => "t3_d1_op_sc",
                            b"scn" => "t3_d1_op_scn",
                            b"G" => "t3_d1_op_G",
                            b"g" => "t3_d1_op_g",
                            b"RG" => "t3_d1_op_RG",
                            b"rg" => "t3_d1_op_rg",
                            b"K" => "t3_d1_op_K",
                            b"k" => "t3_d1_op_k",
                            b"ri" => "t3_d1_op_ri",
                            b"sh" => "t3_d1_op_sh",
                            b"gs" => "t3_d1_op_gs",
                            b"S" => "t3_d1_op_S",
                            b"s" => "t3_d1_op_s_",
                            b"B" => "t3_d1_op_B",
                            b"B*" => "t3_d1_op_Bstar",
                            b"b" => "t3_d1_op_b_",
                            _ => "t3_d1_op_bstar_",
                        };
                        mark(key);
                    }
                    if n == b"BI" {
                        let d = o.inline.as_ref().and_then(|i| i.dict.as_ref());
                        let flag = |k: &[u8]| {
                            d.and_then(|d| d.get(k))
                                .is_some_and(|x| matches!(x, Object::Bool(true)))
                        };
                        mark(if flag(b"IM") {
                            "t3_d1_bi_im"
                        } else if flag(b"ImageMask") {
                            "t3_d1_bi_imagemask"
                        } else {
                            "t3_d1_bi_image"
                        });
                    }
                    if n == b"Do" {
                        let x = o
                            .operands
                            .first()
                            .and_then(Object::as_name)
                            .and_then(|x| lookup(b"XObject", x));
                        mark(match x {
                            None => "t3_d1_do_unresolved",
                            Some(x)
                                if x.get(b"Subtype").and_then(Object::as_name) == Some(b"Form") =>
                            {
                                "t3_d1_do_form"
                            }
                            Some(x) if matches!(x.get(b"ImageMask"), Some(Object::Bool(true))) => {
                                "t3_d1_do_mask"
                            }
                            Some(_) => "t3_d1_do_image",
                        });
                    }
                } else if n == b"sh" {
                    let sh = o
                        .operands
                        .first()
                        .and_then(Object::as_name)
                        .and_then(|x| lookup(b"Shading", x));
                    mark(match sh {
                        None => "t3_d0_sh_unresolved",
                        Some(d) if d.get(b"BBox").is_some() => "t3_d0_sh_bbox",
                        Some(_) => "t3_d0_sh_nobbox",
                    });
                }
            }
            for k in seen_keys {
                bump(&mut self.c, k, 1);
            }
            if bi_res {
                bump(&mut self.c, "t3_bi_resname", 1);
            }
            if pattern {
                let key = if has_res {
                    "t3_pattern_inside_res"
                } else {
                    "t3_pattern_inside_nores"
                };
                bump(&mut self.c, key, 1);
            }
            if calls && !has_res {
                bump(&mut self.c, "t3_nores_calls", 1);
                nores_calls = true;
            }
        }
        if nores_calls {
            bump(&mut self.c, "t3_nores_calls_fonts", 1);
        }
    }

    /// P3: drawing inside a Type 3 glyph: the 'draws' feature and the box in glyph space (a path by
    /// the anchor points with the stroke margin w/2·max(miter limit, √2); an image is the unit
    /// square; `sh` is the shading `/BBox`, without it no box).
    fn glyph_paint(&mut self, paint: &Paint<'_>) {
        let st = paint.state;
        let user = match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                if fill.is_none() && !*stroke {
                    return;
                }
                let mut b: Option<[f64; 4]> = None;
                for seg in &path.segments {
                    let pts: Vec<(f64, f64)> = match *seg {
                        Segment::Move(x, y) | Segment::Line(x, y) => vec![(x, y)],
                        Segment::Curve(a, b, c, d, e, f) => vec![(a, b), (c, d), (e, f)],
                        Segment::Rect(x, y, w, h) => vec![(x, y), (x + w, y + h)],
                        Segment::Close => vec![],
                    };
                    for (x, y) in pts {
                        b = Some(union(b, [x, y, x, y]));
                    }
                }
                let pad = if *stroke {
                    st.line.width / 2.0 * st.line.miter.max(std::f64::consts::SQRT_2)
                } else {
                    0.0
                };
                b.map(|b| [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad])
            }
            PaintKind::Image(_) => Some([0.0, 0.0, 1.0, 1.0]),
            PaintKind::Shading { shading, .. } => shading
                .dict()
                .and_then(|d| d.get(b"BBox").cloned())
                .and_then(|o| match o {
                    Object::Array(a) if a.len() == 4 => {
                        let v: Vec<f64> = a.iter().filter_map(num).collect();
                        (v.len() == 4).then(|| {
                            [
                                v[0].min(v[2]),
                                v[1].min(v[3]),
                                v[0].max(v[2]),
                                v[1].max(v[3]),
                            ]
                        })
                    }
                    _ => None,
                }),
            PaintKind::Text { .. } => None,
        };
        let Some(call) = self.glyph_calls.last_mut() else {
            return;
        };
        call.drew = true;
        if let (Some(u), Some(inv)) = (user, call.inv) {
            let e = boxed(u, &mul(&st.ctm.exact, &inv));
            call.ext = Some(union(call.ext, e));
        }
    }

    /// The clip of an object at `ET` (or an implicit `ET` at a `Tr` 4–7 → 0–3 change): T18 and
    /// CTM(ET) ≠ the CTM of the clip glyph.
    fn close_clip(&mut self, ctm: &[f64; 6]) {
        let Some(o) = self.obj.as_mut() else {
            return;
        };
        if o.clip > 0 {
            if o.clip_degenerate == o.clip {
                bump(&mut self.c, "p2_t18", 1);
            }
            if o.ctms.iter().any(|c| c != ctm) {
                bump(&mut self.c, "p2_clip_ctm", 1);
            }
        }
        if o.stroke && o.alpha {
            let n = o.boxes.len().min(64);
            let b = &o.boxes;
            if (0..n).any(|i| {
                (i + 1..n).any(|j| {
                    b[i][0] < b[j][2] && b[j][0] < b[i][2] && b[i][1] < b[j][3] && b[j][1] < b[i][3]
                })
            }) {
                bump(&mut self.c, "p2_r12_stroke", 1);
            }
        }
        let (mode, shown) = (o.mode, o.shown);
        *o = Obj {
            mode,
            shown,
            ..Obj::default()
        };
    }

    /// The drawings of a show by the true mode `mode` (the show operator event, P2).
    fn by_true_mode(&mut self, mode: u8) {
        let drawn = std::mem::take(&mut self.drawn);
        let pair = matches!(mode, 2 | 6)
            && drawn.iter().any(|d| d.mode == 0)
            && drawn.iter().any(|d| d.mode == 1);
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        let fill = matches!(mode, 0 | 2 | 4 | 6);
        let mut last_fill: Option<&Drawn> = None;
        for d in &drawn {
            let n = d.glyphs.len() as u64;
            if pair {
                // Drawing 1 repeats the previous drawing 0 (the codes in order).
                if d.mode == 0 {
                    last_fill = Some(d);
                    bump(&mut self.c, "p2_tr26_tiled", n);
                    continue;
                }
                let same = last_fill.is_some_and(|f| {
                    f.glyphs.len() == d.glyphs.len()
                        && f.glyphs
                            .iter()
                            .zip(&d.glyphs)
                            .all(|(a, b)| a.code == b.code)
                });
                if d.mode != 1 || !same {
                    bump(&mut self.c, "p2_pair_mismatch", n);
                }
            } else if d.mode != mode {
                bump(&mut self.c, "p2_mode_mismatch", n);
            }
            bump(&mut self.c, &format!("tglyphs_{}_{mode}", d.kind), n);
            if d.type3 {
                bump(&mut self.c, "p2_type3", n);
                continue;
            }
            if stroke && d.visible && d.stroke_tiled {
                bump(&mut self.c, "p2_stroke_tiled", n);
            }
            let alpha = (fill && d.alpha[0]) || (stroke && d.alpha[1]);
            for g in &d.glyphs {
                if stroke && g.degenerate {
                    bump(&mut self.c, "p2_stroke_degenerate", 1);
                }
                if stroke && g.points {
                    bump(&mut self.c, "p2_stroke_points", 1);
                    if matches!(mode, 2 | 6) && alpha {
                        bump(&mut self.c, "p2_points_alpha", 1);
                    }
                }
                let Some(o) = self.obj.as_mut() else {
                    continue;
                };
                if mode >= 4 {
                    o.clip += 1;
                    o.clip_degenerate += u64::from(g.degenerate);
                    if o.ctms.len() < 16 && !o.ctms.contains(&d.ctm) {
                        o.ctms.push(d.ctm);
                    }
                }
                if self.tk
                    && !matches!(mode, 3 | 7)
                    && let Some(b) = g.bbox
                {
                    let p = if stroke { d.pad } else { [0.0; 2] };
                    o.boxes
                        .push([b[0] - p[0], b[1] - p[1], b[2] + p[0], b[3] + p[1]]);
                    o.stroke |= stroke;
                    o.alpha |= alpha;
                }
            }
        }
    }

    fn close_object(&mut self) {
        if self.tk && self.many {
            bump(&mut self.c, "r12_upper", 1);
            let n = self.boxes.len().min(64);
            let overlap = (0..n).any(|i| {
                (i + 1..n).any(|j| {
                    let (a, b) = (self.boxes[i], self.boxes[j]);
                    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
                })
            });
            if overlap {
                bump(&mut self.c, "r12_overlap", 1);
            }
        }
        self.boxes.clear();
        self.many = false;
    }
}

impl Sink for Census<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn lookup(&mut self, l: &Lookup<'_>) {
        let found = l.found.and_then(|(v, _)| match v.object() {
            Some(Object::Ref(r)) => Some(*r),
            _ => v.id(),
        });
        match l.category {
            Category::XObject => self.xobject = found,
            Category::ExtGState => self.extgstate = found,
            _ => {}
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let own = |v: &ifpdf_model::Value| {
            v.id().map(|id| {
                let has = v.dict().is_some_and(|d| d.get(b"Resources").is_some());
                (has, Some(id))
            })
        };
        let entry = match scope {
            Scope::Form { form, .. } => own(form).unwrap_or((true, None)),
            Scope::Pattern { pattern, .. } => own(pattern).unwrap_or((true, None)),
            _ => (true, None),
        };
        self.scopes.push(entry);
        self.saved
            .push((std::mem::take(&mut self.drawn), self.obj.take()));
        if let Scope::Glyph { render, .. } = scope {
            let (ctm, proc_id) = self.pending.take().unwrap_or(([0.0; 6], None));
            if let Some(id) = proc_id {
                self.t3.called.insert(id);
            }
            bump(&mut self.c, "t3_calls", 1);
            self.glyph_calls.push(Call {
                inv: inv6(&ctm),
                proc_id,
                render: *render,
                drew: false,
                ext: None,
            });
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Glyph { .. })
            && let Some(call) = self.glyph_calls.pop()
        {
            if !call.drew {
                bump(&mut self.c, "t3_calls_empty", 1);
            } else if let Some(id) = call.proc_id {
                self.t3.drew.insert(id);
            }
            let bbox = call
                .proc_id
                .and_then(|id| self.t3.procs.get(&id).copied().flatten());
            let live = !matches!(call.render, 3 | 7);
            if let (Some(b), Some(e), true) = (bbox, call.ext, live) {
                let eps = 1e-6 * (1.0 + b.iter().fold(0.0f64, |m, v| m.max(v.abs())));
                if e[0] < b[0] - eps || e[1] < b[1] - eps || e[2] > b[2] + eps || e[3] > b[3] + eps
                {
                    bump(&mut self.c, "t3_calls_d1_beyond", 1);
                    if let Some(id) = call.proc_id {
                        self.t3.beyond.insert(id);
                    }
                }
            }
        }
        self.scopes.pop();
        if let Some((drawn, obj)) = self.saved.pop() {
            self.drawn = drawn;
            self.obj = obj;
        }
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.executed.insert(op.span.from.stream.id());
        self.base = 0;
        match op.name {
            b"BT" => {
                self.tk = op.state.text_knockout;
                bump(&mut self.c, "text_objects", 1);
                self.obj = Some(Obj {
                    mode: op.state.text.render,
                    ..Obj::default()
                });
            }
            b"ET" => {
                self.close_object();
                self.close_clip(&op.state.ctm.exact);
                self.obj = None;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => self.by_true_mode(op.state.text.render),
            b"Tr" => {
                let mode = op.state.text.render;
                let ctm = op.state.ctm.exact;
                if let Some(o) = self.obj.as_mut() {
                    let (was, shown) = (o.mode, o.shown);
                    o.mode = mode;
                    // T17: the implicit `ET` and `BT` of the interpreter; without a shown glyph a
                    // P2 refusal, with it a repair (`transform.text_repair`).
                    if was >= 4 && mode < 4 {
                        let key = if shown { "p2_t17_repair" } else { "p2_t17" };
                        bump(&mut self.c, key, 1);
                        self.close_clip(&ctm);
                        if let Some(o) = self.obj.as_mut() {
                            o.shown = false;
                        }
                    }
                }
            }
            b"Do" if !op.visible => {
                if let Some(id) = self.xobject
                    && shows_text(self.doc, id)
                {
                    bump(&mut self.c, "hidden_forms_text", 1);
                }
            }
            b"gs" => {
                if let Some(id) = self.extgstate
                    && let Ok(Some(p)) = self.doc.get(id)
                    && let Body::Object(Object::Dict(d)) = &p.body
                    && d.get(b"Font").is_some()
                {
                    bump(&mut self.c, "extg_font", 1);
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !self.glyph_calls.is_empty() {
            self.glyph_paint(paint);
        }
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        let st = paint.state;
        let mode = st.text.render;
        let fkey = Arc::as_ptr(font) as *const () as usize;
        let kind = match self.kinds.get(&fkey) {
            Some(k) => *k,
            None => {
                let k = kind_of(&mut self.fonts, font);
                let fresh = font.value.id().is_none_or(|id| self.seen.insert(id));
                if font.kind == FontKind::Type3 {
                    self.type3(font);
                } else {
                    let one = u64::from(fresh);
                    if !font.embedded {
                        bump(&mut self.c, "unembedded_fonts", one);
                    }
                    match self.fonts.program(font) {
                        Err(Refusal::Unmapped(_)) => {
                            bump(&mut self.c, "unmapped_fonts", one);
                            self.unmapped = true;
                        }
                        Err(_) => {
                            bump(&mut self.c, "refused_fonts", one);
                            self.other_refusal = true;
                        }
                        Ok(_) => {
                            if self.fonts.is_tricky(font).unwrap_or(false) {
                                bump(&mut self.c, "tricky_fonts", one);
                            }
                        }
                    }
                }
                self.kinds.insert(fkey, k);
                k
            }
        };
        let n = glyphs.len() as u64;
        bump(&mut self.c, "shows", 1);
        bump(&mut self.c, &format!("glyphs_{kind}_{mode}"), n);
        if !paint.visible {
            bump(&mut self.c, "hidden_glyphs", n);
            if font.kind == FontKind::Type3 {
                bump(&mut self.c, "t3_hidden_shows", 1);
            }
        }
        if st.fill.pattern.is_some() && matches!(mode, 0 | 2 | 4 | 6) {
            bump(&mut self.c, "pattern_glyphs", n);
        }
        if let Some((false, Some(_))) = self.scopes.last() {
            bump(&mut self.c, "shows_no_own_resources", 1);
        }
        let type3 = font.kind == FontKind::Type3;
        if type3 {
            if !paint.visible {
                bump(&mut self.c, "t3_hidden_glyphs", n);
            }
            if !matches!(mode, 3 | 7) && (st.fill.pattern.is_some() || st.stroke.pattern.is_some())
            {
                bump(&mut self.c, "t3_pattern_show_glyphs", n);
            }
            let blend = !matches!(st.blend.as_ref(), Object::Name(n) if n.as_bytes() == b"Normal" || n.as_bytes() == b"Compatible");
            let alpha =
                st.alpha.fill != 1.0 || st.alpha.stroke != 1.0 || st.soft_mask.is_some() || blend;
            if st.text_knockout && alpha {
                bump(&mut self.c, "t3_r12_glyphs", n);
            }
            if let Some((false, Some(_))) = self.scopes.last() {
                bump(&mut self.c, "t3_shows_no_own_resources", 1);
            }
            if let (Some(t), Some(g)) = (font.type3.as_ref(), glyphs.last())
                && let Some(trm) = g.matrix
            {
                let proc_id = t.procs.get(&g.code).and_then(|v| v.id());
                self.pending = Some((mul(&t.matrix, &trm.exact), proc_id));
            }
        }
        if let Some(o) = self.obj.as_mut() {
            o.shown |= paint.visible && !type3;
        }
        let blend = !matches!(st.blend.as_ref(), Object::Name(n) if n.as_bytes() == b"Normal" || n.as_bytes() == b"Compatible");
        let common = st.soft_mask.is_some() || blend;
        let c = st.ctm.exact;
        let r = st.line.width / 2.0
            * if st.line.join == 0 {
                st.line.miter.max(1.0)
            } else {
                1.0
            };
        let mut drawn = Drawn {
            kind,
            mode,
            visible: paint.visible,
            type3,
            stroke_tiled: st.stroke.pattern.as_ref().is_some_and(|p| p.tiling),
            alpha: [
                st.alpha.fill.clamp(0.0, 1.0) != 1.0 || common,
                st.alpha.stroke.clamp(0.0, 1.0) != 1.0 || common,
            ],
            ctm: c,
            pad: [r * c[0].hypot(c[2]), r * c[1].hypot(c[3])],
            glyphs: Vec::with_capacity(glyphs.len()),
        };
        let inv = st.ctm.inverse();
        let alpha = st.alpha.fill != 1.0
            || st.alpha.stroke != 1.0
            || st.soft_mask.is_some()
            || !matches!(st.blend.as_ref(), Object::Name(n) if n.as_bytes() == b"Normal" || n.as_bytes() == b"Compatible");
        for (i, g) in glyphs.iter().enumerate() {
            let Some(trm) = g.matrix else {
                bump(&mut self.c, "glyph_matrix_none", 1);
                continue;
            };
            let t = trm.exact;
            if libm_hypot(t[2], t[3]) < 10.0 {
                self.small = true;
            }
            if !type3 {
                let degenerate = inv.is_some_and(|inv| {
                    let m = mul(&t, &inv);
                    m[0] * m[3] - m[1] * m[2] == 0.0
                });
                let shape = if matches!(mode, 1 | 2 | 5 | 6) || self.tk {
                    *self.outlines.entry((fkey, g.code)).or_insert_with(|| {
                        self.fonts
                            .outline(font, g.code)
                            .ok()
                            .flatten()
                            .map(|o| Shape {
                                bbox: o.bbox,
                                matrix: o.matrix,
                                segments: !o.segments.is_empty(),
                                points: !o.points.is_empty(),
                            })
                    })
                } else {
                    None
                };
                drawn.glyphs.push(Glyph {
                    code: g.code,
                    degenerate,
                    points: shape.is_some_and(|s| s.points),
                    bbox: shape.map(|s| boxed(s.bbox, &mul(&s.matrix, &t))),
                });
            } else {
                drawn.glyphs.push(Glyph {
                    code: g.code,
                    degenerate: false,
                    points: false,
                    bbox: None,
                });
            }
            // Type 3 is P3: the glyph operators come between the glyphs of the show.
            if let (Some(inv), Some(span), false) =
                (inv, paint.spans.first(), font.kind == FontKind::Type3)
            {
                let m = mul(&t, &inv);
                let sig = m.iter().fold(u64::from(mode), |h, v| {
                    h.rotate_left(7) ^ ((v * 1e6).round() as i64 as u64)
                }) ^ fkey as u64;
                let place = (span.from.stream.id(), span.from.offset, self.base + i);
                match self.calls.get(&place) {
                    Some(&(s, _)) if s != sig => {
                        self.context.insert(place.0);
                    }
                    Some(_) => {}
                    None => {
                        self.calls.insert(place, (sig, mode));
                    }
                }
            }
            if self.tk && alpha && font.kind != FontKind::Type3 && mode != 3 && mode != 7 {
                if !self.boxes.is_empty() {
                    self.many = true;
                }
                let o = *self.outlines.entry((fkey, g.code)).or_insert_with(|| {
                    self.fonts
                        .outline(font, g.code)
                        .ok()
                        .flatten()
                        .map(|o| Shape {
                            bbox: o.bbox,
                            matrix: o.matrix,
                            segments: !o.segments.is_empty(),
                            points: !o.points.is_empty(),
                        })
                });
                // P1: boxes only for glyphs with segments (a glyph of points alone is empty).
                if let Some(s) = o.filter(|s| s.segments) {
                    self.boxes.push(boxed(s.bbox, &mul(&s.matrix, &t)));
                }
            }
        }
        self.base += glyphs.len();
        self.drawn.push(drawn);
        Flow::Continue
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, _: bool) -> Option<f64> {
        self.fonts.metrics(font, code).ok().map(|m| m.advance)
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let p = self.fonts.program(font).ok()?;
        match p.format {
            Format::Type1 | Format::Cff if !p.cid => Some([p.matrix[0] as f32, p.matrix[1] as f32]),
            _ => None,
        }
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }
}

fn libm_hypot(a: f64, b: f64) -> f64 {
    a.hypot(b)
}

/// The streams of the appearance kinds of the page annotations (the `/AP` of all keys and states).
fn appearance_streams(doc: &Document, page: &ifpdf_model::Page<'_>) -> Vec<ObjId> {
    let get = |o: &Object| -> Option<Object> {
        match o {
            Object::Ref(r) => match &doc.get(*r).ok()??.body {
                Body::Object(x) => Some(x.clone()),
                Body::Stream(_) => Some(Object::Ref(*r)),
            },
            x => Some(x.clone()),
        }
    };
    let mut out = Vec::new();
    let Some(Object::Array(annots)) = page.dict().get(b"Annots").and_then(get) else {
        return out;
    };
    for a in &annots {
        let Some(Object::Dict(a)) = get(a) else {
            continue;
        };
        let Some(Object::Dict(ap)) = a.get(b"AP").and_then(get) else {
            continue;
        };
        for (_, v) in ap.iter() {
            match get(v) {
                Some(Object::Ref(r)) => out.push(r),
                Some(Object::Dict(states)) => {
                    out.extend(states.iter().filter_map(|(_, s)| s.as_ref_id()))
                }
                _ => {}
            }
        }
    }
    out
}

fn census(doc: &Document, library: &Library, prod: bool) -> Counts {
    let mut total = Counts::new();
    let interp = match Interpreter::new(doc, Options::default()) {
        Ok(i) => i.value,
        Err(_) => {
            bump(&mut total, "open_error", 1);
            return total;
        }
    };
    if doc
        .catalog()
        .get(b"AcroForm")
        .is_some_and(|a| matches!(a, Object::Ref(_) | Object::Dict(_)))
    {
        bump(&mut total, "acroform", 1);
    }
    let mut res_refs: BTreeMap<ObjId, u64> = BTreeMap::new();
    let (mut seen, mut type3) = (BTreeSet::new(), BTreeSet::new());
    let mut t3 = T3::default();
    for n in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(n) else {
            bump(&mut total, "page_error", 1);
            continue;
        };
        bump(&mut total, "pages", 1);
        match page.dict().get(b"Resources") {
            Some(Object::Ref(r)) => *res_refs.entry(*r).or_default() += 1,
            None => bump(&mut total, "pages_inherited_resources", 1),
            _ => {}
        }
        let Ok(fonts) = Fonts::new(doc, library, &FontLimits::default()) else {
            continue;
        };
        let mut s = Census {
            doc,
            fonts,
            c: Counts::new(),
            kinds: HashMap::new(),
            executed: BTreeSet::new(),
            calls: HashMap::new(),
            context: BTreeSet::new(),
            xobject: None,
            extgstate: None,
            tk: false,
            boxes: Vec::new(),
            many: false,
            outlines: HashMap::new(),
            scopes: Vec::new(),
            small: false,
            type3: std::mem::take(&mut type3),
            seen: std::mem::take(&mut seen),
            base: 0,
            unmapped: false,
            other_refusal: false,
            drawn: Vec::new(),
            obj: None,
            saved: Vec::new(),
            t3: std::mem::take(&mut t3),
            pending: None,
            glyph_calls: Vec::new(),
        };
        let outcome = interp.run(&page, &mut s);
        let mut c = std::mem::take(&mut s.c);
        if let Ok(o) = &outcome {
            let inside = o
                .repairs
                .iter()
                .filter(|w| w.object.is_some_and(|id| s.t3.procs.contains_key(&id)))
                .count();
            bump(&mut c, "t3_repairs_inside", inside as u64);
        }
        let text = c.get("shows").copied().unwrap_or(0) > 0;
        match outcome {
            Err(_) => bump(&mut c, "run_error", 1),
            Ok(o) if text && !o.repairs.is_empty() => bump(&mut c, "pages_text_repairs", 1),
            Ok(_) => {}
        }
        if text {
            bump(&mut c, "pages_text", 1);
            if s.unmapped && !s.other_refusal {
                bump(&mut c, "pages_only_unmapped", 1);
            }
            if prod && s.small {
                bump(&mut c, "pages_small_glyphs", 1);
            }
            if c.contains_key("r12_overlap") {
                bump(&mut c, "pages_r12_overlap", 1);
            }
            if c.contains_key("r12_upper") {
                bump(&mut c, "pages_r12_upper", 1);
            }
        }
        bump(&mut c, "context_streams", s.context.len() as u64);
        seen = std::mem::take(&mut s.seen);
        type3 = std::mem::take(&mut s.type3);
        t3 = std::mem::take(&mut s.t3);
        for id in appearance_streams(doc, &page) {
            if !s.executed.contains(&id) && shows_text(doc, id) {
                bump(&mut c, "appearances_text_unexecuted", 1);
            }
        }
        for (k, v) in c {
            bump(&mut total, &k, v);
        }
    }
    bump(&mut total, "t3_procs_called", t3.called.len() as u64);
    bump(
        &mut total,
        "t3_procs_never_drew",
        t3.called.difference(&t3.drew).count() as u64,
    );
    bump(&mut total, "t3_procs_d1_beyond", t3.beyond.len() as u64);
    let shared = res_refs.values().filter(|n| **n > 1).sum::<u64>();
    bump(&mut total, "pages_shared_resources", shared);
    total
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (list, out) = (&args[1], &args[2]);
    let done: BTreeSet<String> = std::fs::read_to_string(out)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split('\t').nth(1).map(str::to_string))
        .collect();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .unwrap();
    let library = Library::new(&FontLimits::default().freetype).unwrap();
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let Some((group, path)) = line.split_once('\t') else {
            continue;
        };
        let label = if group == "prod" {
            std::path::Path::new(path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            path.to_string()
        };
        if done.contains(&label) {
            continue;
        }
        let start = Instant::now();
        let mut c = match std::fs::read(path)
            .ok()
            .and_then(|b| Document::open(Bytes::from(b), &Limits::default()).ok())
        {
            Some(doc) => census(&doc, &library, group == "prod"),
            None => {
                let mut c = Counts::new();
                bump(&mut c, "open_error", 1);
                c
            }
        };
        bump(&mut c, "ms", start.elapsed().as_millis() as u64);
        let pairs: Vec<String> = c.iter().map(|(k, v)| format!("{k}={v}")).collect();
        writeln!(file, "{group}\t{label}\t{}", pairs.join("\t")).unwrap();
    }
}
