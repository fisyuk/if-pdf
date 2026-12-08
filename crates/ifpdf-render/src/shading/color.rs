//! The shading colour (brief S1-19, R5; `research/26` §4.1, §6.2–6.3, §6.8–6.9): the function by
//! the parameter, the clamp to the space, the `ifpdf-color` conversion and the division checks.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::function::{Function, Tables};
use ifpdf_color::{Converter, Intent, Linearity, Painted, ShadeSpace};
use ifpdf_content::ColorSpace;

use super::Limits;
use crate::Error;

/// The shading function: one for all components or one per component; meshes 4–7 may have none —
/// the vertex colour is in the data (§4.1 item 1).
#[derive(Clone, Debug)]
pub(crate) enum Funcs {
    One(Arc<Function>),
    Many(Vec<Arc<Function>>),
    /// Without `/Function`: the components from the data, interpolation by components (§6.3).
    None,
}

impl Funcs {
    /// The lattice kind that is not ready (brief S1-28, R2): any cubic tabular one (after the
    /// `/Size` < 4 rule) — it needs the gs pole cache (`research/26` §22.1 item 8), which does not
    /// exist. The kind — in order: a non-default `/Encode`, a pattern, more than 8 outputs, the
    /// shading type `kind`. Ts9 (`Order 1`, more than 8 outputs) and F1 (two inputs `Order 1`) are
    /// ready.
    pub(crate) fn not_ready(&self, kind: u8, pattern: bool) -> Option<&'static str> {
        let list: &[Arc<Function>] = match self {
            Funcs::One(f) => std::slice::from_ref(f),
            Funcs::Many(list) => list,
            Funcs::None => &[],
        };
        let t = list
            .iter()
            .fold(Tables::default(), |acc, f| acc.join(f.tables()));
        if !t.cubic {
            return None;
        }
        Some(if t.cubic_encode {
            "Order 3 with Encode"
        } else if pattern {
            "pattern with Order 3"
        } else if t.wide {
            "Ts9-3"
        } else {
            match kind {
                1 => "F3",
                2 | 3 => "Os3",
                _ => "C3",
            }
        })
    }

    /// There is a function: initially 'monotonic' is cleared (§18.3: at the start of M — 'no
    /// function').
    pub(crate) fn some(&self) -> bool {
        !matches!(self, Funcs::None)
    }

    /// The domain of the first function by input 0 (§11.2: for meshes `t` is clamped into it).
    pub(crate) fn domain(&self) -> Option<(f32, f32)> {
        let f = match self {
            Funcs::One(f) => f,
            Funcs::Many(list) => list.first()?,
            Funcs::None => return None,
        };
        match f.domain() {
            [d0, d1, ..] => Some((*d0, *d1)),
            _ => None,
        }
    }
}

/// The colour of a patch point: the parameter `t` (for type 1 — the pair `t`, `s`, §9) and the
/// components after the clamp to the space. Without a function `t` and `s` do not apply.
#[derive(Clone, Debug)]
pub(crate) struct Col {
    pub(crate) t: f32,
    /// The second argument of a type 1 function; for others — 0.
    pub(crate) s: f32,
    pub(crate) c: Vec<f32>,
}

impl Col {
    /// A colour without a parameter: the components as is (without a function, `Background`).
    pub(crate) fn direct(c: Vec<f32>) -> Col {
        Col {
            t: f32::NAN,
            s: 0.0,
            c,
        }
    }
}

/// How many arguments a shading function has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Args {
    /// One `t` (types 2–7 with a function).
    One,
    /// The pair `(t, s)` — type 1 (§9).
    Two,
    /// No function (meshes 4–7): the components.
    None,
}

/// The limit of the device colour cache records by `t` (a record — several numbers per plate).
const CACHE: usize = 1 << 14;

/// The shading colour: the conversion, the checks, the device colour cache.
pub(crate) struct Colors<'a, 'd> {
    pub(crate) conv: &'a mut Converter<'d>,
    pub(crate) space: Arc<ColorSpace>,
    pub(crate) shade: ShadeSpace,
    pub(crate) funcs: Funcs,
    pub(crate) n: usize,
    /// The component domain after the clamp (§4.1 item 1, §22.2 item 1).
    pub(crate) ranges: Vec<(f32, f32)>,
    /// The domain by the standard (`Range` of the space): the Indexed table; a clamp narrower than
    /// it — `pdf.gs_limit` (brief S1-28 R4).
    pub(crate) standard: Vec<(f32, f32)>,
    /// The clamp diverged from the standard: the `pdf.gs_limit` text.
    pub(crate) limited: Option<&'static str>,
    /// The last clamp changed the value (the colour of a mesh vertex, `mesh::vertex_col`).
    pub(crate) changed: bool,
    /// gs does not clamp the function value at a mesh vertex: type 5 and a function array
    /// (`research/26` §22.2 item 1; measurement S1-28, `measurements.md` §9).
    pub(crate) free_vertices: bool,
    limit_text: &'static str,
    /// The width of the colour domain for normalization, no less than 1 (§6.2, §22.2 item 1).
    pub(crate) domain: Vec<f64>,
    /// S = max(smoothness, 1/255) (§6.2).
    pub(crate) s: f64,
    pub(crate) intent: Intent,
    /// The shift of the monotonicity mask: bit 0 — u, bit 1 — v (§6.6 item 2).
    pub(crate) mono_shift: u32,
    /// The largest level of a device plate: 255 or 65535 (§6.9, §18.4).
    pub(crate) full_level: f64,
    /// A function evaluation error (a kind for the refusal R8).
    pub(crate) fault: Option<&'static str>,
    /// The colour conversion refused (a gs complaint, a not-ready kind, 'nothing').
    pub(crate) painted: Option<Painted>,
    pub(crate) error: Option<Error>,
    /// The function arguments.
    pub(crate) args: Args,
    cache: BTreeMap<Vec<u32>, Vec<i64>>,
    out: Vec<u16>,
    work: Vec<f32>,
}

impl<'a, 'd> Colors<'a, 'd> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        conv: &'a mut Converter<'d>,
        space: Arc<ColorSpace>,
        shade: ShadeSpace,
        funcs: Funcs,
        limits: Limits,
        s: f64,
        intent: Intent,
        planes: usize,
        mono_shift: u32,
        full_level: f64,
    ) -> Colors<'a, 'd> {
        let n = limits.clamp.len();
        let args = match &funcs {
            Funcs::None => Args::None,
            Funcs::One(f) if f.inputs() == 2 => Args::Two,
            Funcs::Many(list) if list.first().is_some_and(|f| f.inputs() == 2) => Args::Two,
            _ => Args::One,
        };
        let domain = limits
            .norm
            .iter()
            .map(|&(lo, hi)| f64::from(hi - lo).max(1.0))
            .collect();
        Colors {
            conv,
            space,
            shade,
            funcs,
            n,
            ranges: limits.clamp,
            standard: limits.standard,
            limited: None,
            changed: false,
            free_vertices: false,
            limit_text: limits.text,
            domain,
            s,
            intent,
            mono_shift,
            full_level,
            fault: None,
            painted: None,
            error: None,
            args,
            cache: BTreeMap::new(),
            out: vec![0; planes],
            work: Vec::new(),
        }
    }

    /// Stop: an error, a function or conversion refusal.
    pub(crate) fn stopped(&self) -> bool {
        self.error.is_some() || self.fault.is_some() || self.painted.is_some()
    }

    /// The colour by the parameter `t` (§4.1 item 1): the function in `f32`, then the clamp.
    pub(crate) fn at(&mut self, t: f32) -> Col {
        self.at2(t, 0.0)
    }

    /// The colour by the pair `(t, s)` (type 1, §9) or by `t` (`s` does not apply).
    pub(crate) fn at2(&mut self, t: f32, s: f32) -> Col {
        let mut c = vec![0f32; self.n];
        if self.stopped() {
            return Col { t, s, c };
        }
        let pair = [t, s];
        let args: &[f32] = if self.args == Args::Two {
            &pair
        } else {
            &pair[..1]
        };
        let result = match &self.funcs {
            Funcs::None => Ok(Ok(())),
            Funcs::One(f) => {
                let f = Arc::clone(f);
                self.conv.shading_eval(&f, args, &mut c)
            }
            Funcs::Many(list) => {
                let list = list.clone();
                let mut result = Ok(Ok(()));
                for (k, f) in list.iter().enumerate() {
                    self.work.clear();
                    self.work.push(0.0);
                    let mut one = [0f32];
                    match self.conv.shading_eval(f, args, &mut one) {
                        Ok(Ok(())) => {
                            if let Some(slot) = c.get_mut(k) {
                                *slot = one[0];
                            }
                        }
                        other => {
                            result = other;
                            break;
                        }
                    }
                }
                result
            }
        };
        match result {
            Ok(Ok(())) => {}
            Ok(Err(fault)) => self.fault = Some(fault.name()),
            Err(error) => self.error = Some(error.into()),
        }
        self.restrict(&mut c);
        Col { t, s, c }
    }

    /// The clamp to the space (§4.1 item 1, §22.2 item 1): into the component domain. Where it is
    /// already the `Range` by the standard and the value noticed it — `pdf.gs_limit` (brief S1-28
    /// R4).
    pub(crate) fn restrict(&mut self, c: &mut [f32]) {
        let clamp = |x: f32, (lo, hi): (f32, f32)| {
            if x.is_nan() || x < lo {
                lo
            } else if x > hi {
                hi
            } else {
                x
            }
        };
        for ((v, &range), &standard) in c.iter_mut().zip(&self.ranges).zip(&self.standard) {
            let x = *v;
            *v = clamp(x, range);
            if x.is_nan() || *v != x {
                self.changed = true;
            }
            if self.limited.is_none() && !x.is_nan() && *v != clamp(x, standard) {
                self.limited = Some(self.limit_text);
            }
        }
    }

    /// The same parameter and colour (without a function — the same components).
    fn same(&self, a: &Col, b: &Col) -> bool {
        match self.args {
            Args::One => a.t.to_bits() == b.t.to_bits(),
            Args::Two => a.t.to_bits() == b.t.to_bits() && a.s.to_bits() == b.s.to_bits(),
            Args::None => {
                a.c.len() == b.c.len()
                    && a.c
                        .iter()
                        .zip(&b.c)
                        .all(|(x, y)| x.to_bits() == y.to_bits())
            }
        }
    }

    /// The colour at the middle of a segment (§6.3): t = f32(t_a·0.5 + 0.5·t_b) in `f64` (for type
    /// 1 — the second argument likewise); without a function — the components likewise in `f32`.
    pub(crate) fn mid(&mut self, a: &Col, b: &Col) -> Col {
        let half = |x: f32, y: f32| (f64::from(x) * 0.5 + 0.5 * f64::from(y)) as f32;
        match self.args {
            Args::None => {
                let c =
                    a.c.iter()
                        .zip(&b.c)
                        .map(|(&x, &y)| x * 0.5 + 0.5 * y)
                        .collect();
                Col { c, ..a.clone() }
            }
            args => {
                let t = half(a.t, b.t);
                let s = if args == Args::Two {
                    half(a.s, b.s)
                } else {
                    0.0
                };
                let mid = Col {
                    t,
                    s,
                    c: Vec::new(),
                };
                if self.same(&mid, a) {
                    return a.clone();
                }
                if self.same(&mid, b) {
                    return b.clone();
                }
                self.at2(t, s)
            }
        }
    }

    /// The colour spread (§6.2): max |a_k − b_k| / n_k.
    pub(crate) fn span(&self, a: &Col, b: &Col) -> f64 {
        a.c.iter()
            .zip(&b.c)
            .zip(&self.domain)
            .map(|((x, y), d)| f64::from((x - y).abs()) / d)
            .fold(0.0, f64::max)
    }

    /// The linearity of a function on a segment (§6.3): `Some(s)` — the largest deviation, if it is
    /// no greater than S; `None` — non-linear.
    pub(crate) fn func_linear(&mut self, a: &Col, b: &Col) -> Option<f64> {
        // Only with `Function` (§6.3).
        if self.args == Args::None || self.same(a, b) {
            return Some(0.0);
        }
        let mut worst = 0f64;
        for q in [0.3f32, 0.7f32] {
            let p = 1.0 - q;
            // §6.3 [2026-11-29]: the product with (1 − q) is fused with the addition (§18.5); for
            // type 1 the second argument likewise.
            let t = a.t.mul_add(p, b.t * q);
            let s = if self.args == Args::Two {
                a.s.mul_add(p, b.s * q)
            } else {
                0.0
            };
            let c = self.at2(t, s);
            for (((&x, &y), &z), &d) in a.c.iter().zip(&b.c).zip(&c.c).zip(&self.domain) {
                let v = x.mul_add(p, y * q);
                let s = f64::from((v - z).abs()) / d;
                if s > self.s {
                    return None;
                }
                worst = worst.max(s);
            }
        }
        Some(worst)
    }

    /// The linearity of a segment (§6.9): the function, then the space with the tolerance S − s.
    pub(crate) fn linear(&mut self, a: &Col, b: &Col) -> bool {
        let Some(s) = self.func_linear(a, b) else {
            return false;
        };
        self.space_linear(&[a, b], s)
    }

    /// The linearity of a triangle (§6.6 item 7, §6.9).
    pub(crate) fn linear3(&mut self, a: &Col, b: &Col, c: &Col) -> bool {
        let mut worst = 0f64;
        for (x, y) in [(a, b), (b, c), (c, a)] {
            match self.func_linear(x, y) {
                Some(s) => worst = worst.max(s),
                None => return false,
            }
        }
        self.space_linear(&[a, b, c], worst)
    }

    fn space_linear(&mut self, cols: &[&Col], s: f64) -> bool {
        if self.shade.linearity() == Linearity::Always {
            return true;
        }
        let colors: Vec<&[f32]> = cols.iter().map(|c| c.c.as_slice()).collect();
        match self.conv.shade_linear(
            &mut self.shade,
            &self.space,
            &colors,
            self.s - s,
            self.intent,
            self.full_level,
        ) {
            Ok(linear) => linear,
            Err(error) => {
                self.error = Some(error.into());
                true
            }
        }
    }

    /// The non-monotonicity mask on a segment (§6.8): bit 0 — u, bit 1 — v.
    pub(crate) fn monotonic(&mut self, a: &Col, b: &Col) -> u32 {
        // Without a function the colour is always monotonic (§6.8). A degenerate segment is decided
        // by the function: type 4 is non-monotonic on it too (§21.12 item 5), the others are
        // monotonic.
        if self.args == Args::None {
            return 0;
        }
        // Type 1 (§6.8): the ends are the `(t, s)` of the corners, not ordered by inputs (the
        // function orders them itself); input x — bit 0 (by u), y — bit 1 (by v), no shift.
        let (lo, hi) = if self.args == Args::Two {
            ([a.t, a.s], [b.t, b.s])
        } else if a.t <= b.t {
            ([a.t, 0.0], [b.t, 0.0])
        } else {
            ([b.t, 0.0], [a.t, 0.0])
        };
        let width = if self.args == Args::Two { 2 } else { 1 };
        let (lo, hi) = (
            lo.get(..width).unwrap_or_default(),
            hi.get(..width).unwrap_or_default(),
        );
        // The marking of tabular functions — under the page-wide limit of the colour conversion;
        // the work of a lattice with two inputs — in `function_ops` before the enumeration (S1-28,
        // R7). A function array (§6.8): in order, the answer — at the first non-monotonic or
        // erroneous one (for functions with one input this is the same as the OR of the masks; for
        // type 1 — not).
        let conv = &mut *self.conv;
        let list: &[Arc<Function>] = match &self.funcs {
            Funcs::None => &[],
            Funcs::One(f) => std::slice::from_ref(f),
            Funcs::Many(list) => list,
        };
        let mut mask = 0;
        for f in list {
            if let Err(error) = conv.monotonic_ops(f, lo, hi) {
                self.error = Some(error.into());
                return 3;
            }
            mask = conv.monotonic(f, lo, hi).unwrap_or(3);
            if mask != 0 {
                break;
            }
        }
        if self.args == Args::Two {
            mask & 3
        } else if mask & 1 != 0 {
            1 << self.mono_shift
        } else {
            0
        }
    }

    /// The device colour: c31 = c16 << 15 by plates (§4.1 item 4).
    pub(crate) fn device(&mut self, col: &Col) -> Vec<i64> {
        // The cache key is what defines the colour: the parameter (a pair for type 1) or the
        // components.
        let key: Vec<u32> = match self.args {
            Args::One if !col.t.is_nan() => vec![col.t.to_bits()],
            Args::Two if !col.t.is_nan() => vec![col.t.to_bits(), col.s.to_bits()],
            _ => std::iter::once(u32::MAX)
                .chain(col.c.iter().map(|v| v.to_bits()))
                .collect(),
        };
        if let Some(found) = self.cache.get(&key) {
            return found.clone();
        }
        let mut out = std::mem::take(&mut self.out);
        out.iter_mut().for_each(|v| *v = 0);
        if !self.stopped() {
            match self
                .conv
                .convert_shade(&self.space, &col.c, self.intent, &mut out)
            {
                Ok(Painted::Ink) => {}
                Ok(other) => self.painted = Some(other),
                Err(error) => self.error = Some(error.into()),
            }
        }
        let device: Vec<i64> = out.iter().map(|&v| i64::from(v) << 15).collect();
        self.out = out;
        if self.cache.len() >= CACHE {
            self.cache.clear();
        }
        self.cache.insert(key, device.clone());
        device
    }

    /// A solid device colour (16 bit): c16 by plates.
    pub(crate) fn solid(&mut self, col: &Col) -> Vec<u16> {
        self.device(col)
            .iter()
            .map(|&c| (c >> 15).clamp(0, 65535) as u16)
            .collect()
    }
}
