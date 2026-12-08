//! The shading numbers (`research/26` §1): a user point into `fixed` by truncation (§1.1) and the
//! inverse transform from the device by the gs steps (§1.2).

/// A device point in `fixed` 24.8 (1 pixel = 256), in 64 bits for counting.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct P {
    pub(crate) x: i64,
    pub(crate) y: i64,
}

impl P {
    pub(crate) const fn new(x: i64, y: i64) -> P {
        P { x, y }
    }
}

/// The `fixed` limit: |X| < 2³¹ (±2²³ pixels, §1.1).
pub(crate) const FIXED_MAX: i64 = (1 << 31) - 1;

/// The term `trunc(v·256)` in `fixed` (truncation toward zero); `None` — outside `fixed`. A
/// division part of §7.6 is converted the same way — v·256 with truncation toward zero (§7.6 item
/// 3), by its own conversion in `axial.rs`.
pub(crate) fn term(v: f64) -> Option<i64> {
    let t = (v * 256.0).trunc();
    if t.is_finite() && t.abs() <= FIXED_MAX as f64 {
        Some(t as i64)
    } else {
        None
    }
}

/// §1.1: the user point `(x, y)` by the matrix `m` (`[xx xy yx yy tx ty]`, `f32`) — into `fixed` by
/// truncation of each term: X = trunc(x·xx·256) [if xx ≠ 0] + trunc(y·yx·256) [if yx ≠ 0] +
/// trunc(tx·256), the products in `f64`; Y likewise. `None` — does not fit into `fixed` (gs
/// `limitcheck`).
pub(crate) fn to_fixed(m: &[f32; 6], x: f64, y: f64) -> Option<P> {
    let [xx, xy, yx, yy, tx, ty] = m.map(f64::from);
    let mut fx = term(tx)?;
    if xx != 0.0 {
        fx += term(x * xx)?;
    }
    if yx != 0.0 {
        fx += term(y * yx)?;
    }
    let mut fy = term(ty)?;
    if yy != 0.0 {
        fy += term(y * yy)?;
    }
    if xy != 0.0 {
        fy += term(x * xy)?;
    }
    if fx.abs() > FIXED_MAX || fy.abs() > FIXED_MAX {
        return None;
    }
    Some(P::new(fx, fy))
}

/// §1.1 with saturation: what does not fit — to the `fixed` limit (§8.2: the tube vertices).
pub(crate) fn to_fixed_saturated(m: &[f32; 6], x: f64, y: f64) -> P {
    let [xx, xy, yx, yy, tx, ty] = m.map(f64::from);
    let sat = |v: f64| -> i64 {
        let t = (v * 256.0).trunc();
        if t.is_nan() {
            0
        } else {
            t.clamp(-(FIXED_MAX as f64), FIXED_MAX as f64) as i64
        }
    };
    let mut fx = sat(tx);
    if xx != 0.0 {
        fx += sat(x * xx);
    }
    if yx != 0.0 {
        fx += sat(y * yx);
    }
    let mut fy = sat(ty);
    if yy != 0.0 {
        fy += sat(y * yy);
    }
    if xy != 0.0 {
        fy += sat(x * xy);
    }
    P::new(
        fx.clamp(-FIXED_MAX, FIXED_MAX),
        fy.clamp(-FIXED_MAX, FIXED_MAX),
    )
}

/// The inverse matrix by §1.2 for the general case: the elements — `f32`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Inverse {
    /// Without rotation: division by xx and yy.
    Scale([f64; 6]),
    /// Only a 90° rotation: x = (Y − ty)/xy, y = (X − tx)/yx.
    Swap([f64; 6]),
    /// The inversion in `f32`.
    General([f32; 6]),
}

impl Inverse {
    /// The inverse of `m` by §1.2; `None` — degenerate.
    pub(crate) fn of(m: &[f32; 6]) -> Option<Inverse> {
        let [xx, xy, yx, yy, tx, ty] = *m;
        if xy == 0.0 && yx == 0.0 {
            if xx == 0.0 || yy == 0.0 {
                return None;
            }
            return Some(Inverse::Scale(m.map(f64::from)));
        }
        if xx == 0.0 && yy == 0.0 {
            return Some(Inverse::Swap(m.map(f64::from)));
        }
        // §1.2 [2026-11-29], §18.5: in `f32`, the first product fused with the addition.
        let det = xx.mul_add(yy, -(xy * yx));
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let ixx = yy / det;
        let ixy = -xy / det;
        let iyx = -yx / det;
        let iyy = xx / det;
        let itx = ty.mul_add(yx, -(tx * yy)) / det;
        let ity = tx.mul_add(xy, -(ty * xx)) / det;
        Some(Inverse::General([ixx, ixy, iyx, iyy, itx, ity]))
    }

    /// A device point `(x, y)` (pixels, `f64`) into the matrix space.
    pub(crate) fn point(&self, x: f64, y: f64) -> (f64, f64) {
        match *self {
            Inverse::Scale([xx, _, _, yy, tx, ty]) => ((x - tx) / xx, (y - ty) / yy),
            Inverse::Swap([_, xy, yx, _, tx, ty]) => ((y - ty) / xy, (x - tx) / yx),
            Inverse::General([xx, xy, yx, yy, tx, ty]) => {
                // §1.2 [2026-11-29]: x' = f32(f32(X·xx') + tx') — the first sum in `f32`, then +
                // f32(Y·yx') in `f64`; y' likewise.
                let mut ux = f64::from((x * f64::from(xx)) as f32 + tx);
                if yx != 0.0 {
                    ux += f64::from((y * f64::from(yx)) as f32);
                }
                let mut uy = f64::from((y * f64::from(yy)) as f32 + ty);
                if xy != 0.0 {
                    uy += f64::from((x * f64::from(xy)) as f32);
                }
                (ux, uy)
            }
        }
    }

    /// The frame of the image of the rectangle `[x0, x1] × [y0, y1]`: min/max over the four
    /// corners.
    pub(crate) fn rect(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> [f64; 4] {
        let corners = [
            self.point(x0, y0),
            self.point(x1, y0),
            self.point(x1, y1),
            self.point(x0, y1),
        ];
        let mut out = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for (x, y) in corners {
            out[0] = out[0].min(x);
            out[1] = out[1].min(y);
            out[2] = out[2].max(x);
            out[3] = out[3].max(y);
        }
        out
    }
}

/// The midpoint of two `fixed` by §6.5: (a >> 1) + (b >> 1) + ((a | b) & 1).
pub(crate) fn mid(a: i64, b: i64) -> i64 {
    (a >> 1) + (b >> 1) + ((a | b) & 1)
}

pub(crate) fn mid_p(a: P, b: P) -> P {
    P::new(mid(a.x, b.x), mid(a.y, b.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §1.1: each term is truncated separately, toward zero; the rounding of `research/21` §1.5
    /// would give another number.
    #[test]
    fn truncates_each_term() {
        let m = [1.0, 0.0, 0.0, -1.0, 0.0, 200.0];
        // x = 10.003 → 2560.768 → 2560 (rounding would give 2561).
        let p = to_fixed(&m, 10.003, 0.0).unwrap();
        assert_eq!(p, P::new(2560, 51200));
        // Negative: −0.003·256 = −0.768 → 0 (toward zero), not −1.
        let p = to_fixed(&m, -0.003, 199.997).unwrap();
        assert_eq!(p.x, 0);
        // y·yy = −199,997 → −51199,232 → −51199; + 51200 = 1.
        assert_eq!(p.y, 1);
        assert!(to_fixed(&m, 9.0e6, 0.0).is_none());
    }

    /// §1.2: without rotation — division, in `f64`; with rotation — the inverse in `f32`.
    #[test]
    fn inverse_steps() {
        let m = [4.166_666_5, 0.0, 0.0, -4.166_666_5, 0.0, 833.0];
        let inv = Inverse::of(&m).unwrap();
        let (x, y) = inv.point(100.0, 400.0);
        assert_eq!(x, 100.0 / f64::from(4.166_666_5f32));
        assert_eq!(y, (400.0 - 833.0) / f64::from(-4.166_666_5f32));
        let r = [0.0f32, 1.0, -1.0, 0.0, 200.0, 0.0];
        let inv = Inverse::of(&r).unwrap();
        // X = −y + 200, Y = x: x = (Y − ty)/xy = 30, y = (X − tx)/yx = (150 − 200)/(−1).
        assert_eq!(inv.point(150.0, 30.0), (30.0, 50.0));
        let g = [2.0f32, 1.0, 0.5, 3.0, 7.0, -2.0];
        let Some(Inverse::General(i)) = Inverse::of(&g) else {
            panic!()
        };
        let det = f64::from(2.0f32 * 3.0) - f64::from(1.0f32 * 0.5);
        assert_eq!(i[0], (3.0 / det) as f32);
        assert_eq!(
            i[4],
            ((f64::from(-2.0f32 * 0.5) - f64::from(7.0f32 * 3.0)) / det) as f32
        );
    }

    #[test]
    fn midpoint_rounds_odd_up() {
        assert_eq!(mid(0, 3), 2);
        assert_eq!(mid(0, 1), 1);
        assert_eq!(mid(4, 8), 6);
        assert_eq!(mid(-3, 0), -1);
    }
}
