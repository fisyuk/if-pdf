//! Matrices (§8.3.4): exact in `f64` and by the Ghostscript rule, where each element is written as
//! `f32` (brief S1-12, item 3; measurement O1, 'Matrix').
//!
//! Concatenations go through [`Matrix::then`]: `cm`, `/Matrix` of a form, pattern and annotation
//! appearance, `FontMatrix`, `Tm`, `Trm`. The gs chain is by `docs/research/21_gs_fill_rules.md`
//! §1.4 (brief S1-14, R3): operands in `f32`, the product in `f64`, each element of the result is
//! `f32`, the operands of a diagonal matrix have their own order. The transfer of an annotation
//! appearance to `/Rect` (`research/29` §1.5; brief S1-21, R4) is by the shifts [`translate32`]
//! (`research/21` §1.3) and the scale [`scale32`].

/// A pair of matrices `[a b c d e f]`. `exact` is in the user coordinates of the page; `gs` is the
/// same chain in `f32`, started from the device matrix `Options::device`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub exact: [f64; 6],
    pub gs: [f32; 6],
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix {
        exact: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        gs: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    /// A matrix from the numbers of the file: the exact one as is, the gs one with the operands as
    /// `f32`.
    pub fn new(values: [f64; 6]) -> Matrix {
        Matrix {
            exact: values,
            gs: values.map(|value| value as f32),
        }
    }

    /// A matrix from the numbers of the file: the exact values and the values as gs reads them
    /// (`research/21` §1.1; brief S1-14, R15), which the gs chain takes as `f32`.
    pub fn read(exact: [f64; 6], gs: [f64; 6]) -> Matrix {
        Matrix {
            exact,
            gs: gs.map(|value| value as f32),
        }
    }

    /// The start of the page chain: the exact one is the identity, the gs one is the device matrix.
    pub fn start(device: [f64; 6]) -> Matrix {
        Matrix {
            exact: Matrix::IDENTITY.exact,
            gs: device.map(|value| value as f32),
        }
    }

    /// `self × next`: `self` first, then `next` (this is how `cm` sets `M × CTM`).
    pub fn then(&self, next: &Matrix) -> Matrix {
        Matrix {
            exact: product64(&self.exact, &next.exact),
            gs: product32(&self.gs, &next.gs),
        }
    }

    /// Whether the exact matrix is degenerate: the determinant is 0 or not finite.
    pub fn singular(&self) -> bool {
        let [a, b, c, d, ..] = self.exact;
        let det = a * d - b * c;
        det == 0.0 || !det.is_finite()
    }

    /// The exact matrix is finite.
    pub fn finite(&self) -> bool {
        self.exact.iter().all(|value| value.is_finite())
    }

    /// The inverse of the exact matrix; `None` for a degenerate one.
    pub fn inverse(&self) -> Option<[f64; 6]> {
        let [a, b, c, d, e, f] = self.exact;
        let det = a * d - b * c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        Some([
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ])
    }
}

fn product64(m: &[f64; 6], n: &[f64; 6]) -> [f64; 6] {
    let [ma, mb, mc, md, me, mf] = *m;
    let [na, nb, nc, nd, ne, nf] = *n;
    [
        ma * na + mb * nc,
        ma * nb + mb * nd,
        mc * na + md * nc,
        mc * nb + md * nd,
        me * na + mf * nc + ne,
        me * nb + mf * nd + nf,
    ]
}

/// `m × ctm` by the gs rule (`research/21` §1.4): the product in `f64`, each element is written as
/// `f32`. For an `m` with b = c = 0 the shift is computed earlier, and the terms with zero xy, yx
/// of the old matrix are not added; xy and yx enter by the second rounding.
fn product32(m: &[f32; 6], ctm: &[f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = m.map(f64::from);
    let [xx, xy, yx, yy, tx, ty] = ctm.map(f64::from);
    if b == 0.0 && c == 0.0 {
        let mut ntx = (e * xx + tx) as f32;
        let mut nty = (f * yy + ty) as f32;
        let mut nxy = 0.0;
        if xy != 0.0 {
            nxy = (a * xy) as f32;
            nty = (f64::from(nty) + e * xy) as f32;
        }
        let nxx = (a * xx) as f32;
        let mut nyx = 0.0;
        if yx != 0.0 {
            nyx = (d * yx) as f32;
            ntx = (f64::from(ntx) + f * yx) as f32;
        }
        let nyy = (d * yy) as f32;
        [nxx, nxy, nyx, nyy, ntx, nty]
    } else {
        [
            (a * xx + b * yx) as f32,
            (a * xy + b * yy) as f32,
            (c * xx + d * yx) as f32,
            (c * xy + d * yy) as f32,
            (e * xx + f * yx + tx) as f32,
            (e * xy + f * yy + ty) as f32,
        ]
    }
}

/// The shift of a gs chain by (dx, dy) (`research/21` §1.3): dx·xx + dy·yx and dx·xy + dy·yy in
/// `f64` without the terms with a zero coefficient; tx = f32(f32(…) + tx), likewise ty.
pub(crate) fn translate32(m: [f32; 6], dx: f64, dy: f64) -> [f32; 6] {
    let [xx, xy, yx, yy, tx, ty] = m.map(f64::from);
    let term = |d: f64, k: f64| if k == 0.0 { 0.0 } else { d * k };
    let first = term(dx, xx) + term(dy, yx);
    let second = term(dx, xy) + term(dy, yy);
    let mut out = m;
    out[4] = (f64::from(first as f32) + tx) as f32;
    out[5] = (f64::from(second as f32) + ty) as f32;
    out
}

/// The scale of a gs chain by (sx, sy): xx, xy by sx, yx, yy by sy, the products in `f64` with
/// `sx`, `sy` in `f64`, written to `f32`; the shift does not change. `research/21` and
/// `research/29` have no rule (a line for the describer); the S1-21 measurement (`z2_scale.py`, 600
/// dpi): so, 5 cases of 5, by the `cm` rule (`f32(sx)` first), 0.
pub(crate) fn scale32(m: [f32; 6], sx: f64, sy: f64) -> [f32; 6] {
    let [xx, xy, yx, yy, tx, ty] = m;
    let scale = |value: f32, k: f64| (f64::from(value) * k) as f32;
    [
        scale(xx, sx),
        scale(xy, sx),
        scale(yx, sy),
        scale(yy, sy),
        tx,
        ty,
    ]
}

/// The point `(x, y)` through the matrix `[a b c d e f]`.
pub fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    let [a, b, c, d, e, f] = *m;
    (a * x + c * y + e, b * x + d * y + f)
}
