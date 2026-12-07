//! Матрицы (§8.3.4): точная в `f64` и по правилу Ghostscript, где каждый элемент
//! записывается как `f32` (бриф S1-12, п. 3; замер О1, «Матрица»).
//!
//! Сцепления идут через [`Matrix::then`]: `cm`, `/Matrix` формы, паттерна и вида
//! аннотации, `FontMatrix`, `Tm`, `Trm`. Цепочка gs — по
//! `docs/research/21_gs_fill_rules.md` §1.4 (бриф S1-14, Р3): операнды во `f32`,
//! произведение в `f64`, каждый элемент результата — `f32`, у диагональной матрицы
//! операндов свой порядок. Перенос вида аннотации на `/Rect` (`research/29` §1.5;
//! бриф S1-21, Р4) — сдвигами [`translate32`] (`research/21` §1.3) и масштабом
//! [`scale32`].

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

/// `m × ctm` по правилу gs (`research/21` §1.4): произведение в `f64`, каждый элемент
/// записывается как `f32`. У `m` с b = c = 0 сдвиг считается раньше, а слагаемые с
/// нулевыми xy, yx старой матрицы не добавляются; xy и yx входят вторым округлением.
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

/// Сдвиг цепочки gs на (dx, dy) (`research/21` §1.3): dx·xx + dy·yx и dx·xy + dy·yy —
/// в `f64` без слагаемых с нулевым коэффициентом; tx = f32(f32(…) + tx), так же ty.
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

/// Масштаб цепочки gs на (sx, sy): xx, xy — на sx, yx, yy — на sy, произведения в
/// `f64` с `sx`, `sy` в `f64`, запись во `f32`; сдвиг не меняется. В `research/21` и
/// `research/29` правила нет (строка описателю); замер S1-21 (`z2_scale.py`, 600 dpi):
/// так — 5 случаев из 5, по правилу `cm` (сначала `f32(sx)`) — 0.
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

/// Точка `(x, y)` через матрицу `[a b c d e f]`.
pub fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    let [a, b, c, d, e, f] = *m;
    (a * x + c * y + e, b * x + d * y + f)
}
