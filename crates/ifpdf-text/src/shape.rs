//! The matrices of a show: its size, direction and boxes (ISO 32000-2, 9.4.4, 9.3.4, 8.3.2.3).
use ifpdf_font::OutlineSegment;

use crate::Size;

/// How a run stands on the page, from the linear part of [Tfs·Th 0 0 Tfs] × Tm × CTM.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    /// The unit vectors along the baseline and across it, towards the top of the letters, in
    /// default user space.
    along: [f64; 2],
    across: [f64; 2],
    /// One unit of text space along and across the baseline, before `/UserUnit`.
    width: f64,
    height: f64,
    mirrored: bool,
    /// How far a point moves along the baseline per unit of its height, over `width`. What is
    /// only rounding is 0, so upright text at any angle shares the boxes of one slant.
    pub(crate) slant: f64,
}

const ROUNDING: f64 = 1e-9;

impl Shape {
    pub(crate) fn new(m: [f64; 4]) -> Shape {
        let [a, b, c, d] = m;
        let det = a * d - b * c;
        let width = libm::hypot(a, b);
        let (along, height) = if width > 0.0 {
            ([a / width, b / width], det.abs() / width)
        } else {
            ([1.0, 0.0], libm::hypot(c, d))
        };
        let side = if det < 0.0 { -1.0 } else { 1.0 };
        let slant = if width > 0.0 {
            (c * along[0] + d * along[1]) / width
        } else {
            0.0
        };
        Shape {
            along,
            across: [-along[1] * side, along[0] * side],
            width,
            height,
            mirrored: det < 0.0,
            slant: if slant.abs() < ROUNDING { 0.0 } else { slant },
        }
    }

    /// The letters have an area: without one there are no boxes and no heights.
    pub(crate) fn solid(&self) -> bool {
        self.width > 0.0 && self.height > 0.0
    }

    pub(crate) fn mirrored(&self) -> bool {
        self.mirrored
    }

    /// In points: `/UserUnit` (7.7.3.3) applied.
    pub(crate) fn size(&self, user_unit: f64) -> Size {
        Size {
            height: self.height * user_unit,
            width: self.width * user_unit,
        }
    }

    /// On the page turned clockwise by `rotate` degrees, in (-180, 180].
    pub(crate) fn angle(&self, rotate: u16) -> f64 {
        if self.width <= 0.0 {
            return 0.0;
        }
        let mut angle = libm::atan2(self.along[1], self.along[0]).to_degrees() - f64::from(rotate);
        while angle <= -180.0 {
            angle += 360.0;
        }
        angle
    }

    /// The corners on the page of `extent`, the box of an outline by [`Shape::upright`], at
    /// `origin`.
    pub(crate) fn quad(&self, extent: [f64; 4], origin: [f64; 2]) -> [[f64; 2]; 4] {
        let [x0, y0, x1, y1] = extent;
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|[x, y]| {
            let (x, y) = (x * self.width, y * self.height);
            [
                origin[0] + x * self.along[0] + y * self.across[0],
                origin[1] + x * self.along[1] + y * self.across[1],
            ]
        })
    }

    /// `matrix` (program units → text space) followed by `slant`: to the space whose axes are the
    /// baseline and its normal, in units of the size.
    pub(crate) fn upright(matrix: [f64; 6], slant: f64) -> [f64; 6] {
        then(matrix, [1.0, 0.0, slant, 1.0, 0.0, 0.0])
    }
}

/// The matrix `m` followed by `n`, row vectors as in the standard.
pub(crate) fn then(m: [f64; 6], n: [f64; 6]) -> [f64; 6] {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

/// The box `[x0, y0, x1, y1]` of an outline under `matrix`: the extrema of its curves, not their
/// control points. `None`: nothing is drawn.
pub(crate) fn extent(segments: &[OutlineSegment], matrix: [f64; 6]) -> Option<[f64; 4]> {
    let [a, b, c, d, e, f] = matrix;
    let at = |p: [f64; 2]| [p[0] * a + p[1] * c + e, p[0] * b + p[1] * d + f];
    let mut found: Option<[f64; 4]> = None;
    let mut current = [0.0; 2];
    for segment in segments {
        match *segment {
            // A move alone draws nothing; the point joins the box with the first segment.
            OutlineSegment::Move(p) => current = at(p),
            OutlineSegment::Line(p) => {
                let p = at(p);
                join(&mut found, current);
                join(&mut found, p);
                current = p;
            }
            OutlineSegment::Cubic(p1, p2, p3) => {
                let (p1, p2, p3) = (at(p1), at(p2), at(p3));
                join(&mut found, current);
                join(&mut found, p3);
                for t in turns(current[0], p1[0], p2[0], p3[0])
                    .into_iter()
                    .chain(turns(current[1], p1[1], p2[1], p3[1]))
                    .flatten()
                {
                    let axis = |i: usize| -> Option<f64> {
                        Some(cubic(
                            [*current.get(i)?, *p1.get(i)?, *p2.get(i)?, *p3.get(i)?],
                            t,
                        ))
                    };
                    if let (Some(x), Some(y)) = (axis(0), axis(1)) {
                        join(&mut found, [x, y]);
                    }
                }
                current = p3;
            }
            OutlineSegment::Close => {}
        }
    }
    found
}

fn join(found: &mut Option<[f64; 4]>, p: [f64; 2]) {
    let [x, y] = p;
    let [x0, y0, x1, y1] = found.unwrap_or([x, y, x, y]);
    *found = Some([x0.min(x), y0.min(y), x1.max(x), y1.max(y)]);
}

fn cubic(p: [f64; 4], t: f64) -> f64 {
    let [p0, p1, p2, p3] = p;
    let s = 1.0 - t;
    s * s * s * p0 + 3.0 * s * s * t * p1 + 3.0 * s * t * t * p2 + t * t * t * p3
}

/// The parameters inside (0, 1) where one coordinate of a cubic curve turns: the zeros of its
/// derivative. None while the control points stay between the ends: the curve does too.
fn turns(p0: f64, p1: f64, p2: f64, p3: f64) -> [Option<f64>; 2] {
    let (low, high) = (p0.min(p3), p0.max(p3));
    let between = |p: f64| p >= low && p <= high;
    if between(p1) && between(p2) {
        return [None, None];
    }
    // B'(t) / 3 = a t² + 2 b t + c.
    let a = p3 - p0 + 3.0 * (p1 - p2);
    let b = p0 - 2.0 * p1 + p2;
    let c = p1 - p0;
    let inside = |t: f64| (t > 0.0 && t < 1.0).then_some(t);
    let root = (b * b - a * c).sqrt();
    if root.is_nan() {
        return [None, None];
    }
    // The form without cancellation; a = 0 leaves the one root c / q.
    let q = -(b + root.copysign(b));
    [inside(q / a), inside(c / q)]
}
