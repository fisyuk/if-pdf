//! Type 1 — a function-based shading (`research/26` §9): one patch in the parameter space, the
//! colour — a function of two arguments, the division of §6.5 with `k_len` by `smoothness`.

use super::axial::straight;
use super::num::{self, Inverse, P};
use super::patch::Filler;

/// A parsed type 1 dictionary (§2).
pub(crate) struct Functional {
    /// `/Domain` — `[x0 x1 y0 y1]`, default `[0 1 0 1]`.
    pub(crate) domain: [f32; 4],
    /// `/Matrix` — parameters → the shading space, default identity.
    pub(crate) matrix: ifpdf_content::Matrix,
}

/// Drawing (§9): the parameter frame — the inverse image of `rect_user` through `/Matrix` (§1.2),
/// intersected with `/Domain`; a patch with straight edges, the corners — in `fixed` by the matrix
/// `/Matrix` × CTM (§1.1); the corner colour — the pair (x, y).
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    s: &Functional,
    ctm: &ifpdf_content::Matrix,
    rect_user: [f64; 4],
) {
    let full = s.matrix.then(ctm);
    let Some(inverse) = Inverse::of(&s.matrix.gs) else {
        return;
    };
    let [px0, py0, px1, py1] = inverse.rect(rect_user[0], rect_user[1], rect_user[2], rect_user[3]);
    let [d0, d1, d2, d3] = s.domain.map(f64::from);
    let (x0, x1) = (px0.max(d0), px1.min(d1));
    let (y0, y1) = (py0.max(d2), py1.min(d3));
    if !(x0 <= x1 && y0 <= y1) {
        return;
    }
    // Vertices 0…3 — the corners of §9 item 3 in their order: curve 0 (v) goes along x. The
    // monotonicity mask is not permuted here — input x gives 'by u' (§6.8); with the vertices (x0,
    // y0), (x0, y1), (x1, y1), (x1, y0) cases 74–79 diverge from gs by up to 5 levels, with these —
    // byte for byte (`measurements.md`, 'Part 3', type 1).
    let params = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let corners = params.map(|(x, y)| point(f, &full.gs, x, y));
    let cols = params.map(|(x, y)| f.colors.at2(x as f32, y as f32));
    if f.stopped() {
        return;
    }
    f.patch(&straight(corners, cols));
}

/// A point in `fixed` (§1.1); outside `fixed` — saturated and marked 'outside the gs reference'
/// (R13).
fn point(f: &mut Filler<'_, '_, '_>, m: &[f32; 6], x: f64, y: f64) -> P {
    match num::to_fixed(m, x, y) {
        Some(p) => p,
        None => {
            f.far = true;
            num::to_fixed_saturated(m, x, y)
        }
    }
}
