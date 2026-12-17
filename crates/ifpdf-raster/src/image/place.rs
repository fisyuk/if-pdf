//! Placement of samples on the device (§2.2–2.8, §5.2): the matrix M, `fixed`, the pose, the DDA of
//! the corners, the centre rule per branch, slant parallelograms, corrections for thin images.

use crate::limits::{Error, check};
use crate::region::PixelRect;

/// The gs branch (§2.8) — the boundary rule along the image row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Branch {
    /// 1 component up to 8 bits, `ImageMask`, the `/Mask` mask: [a, b).
    Mono,
    /// 2 or more components up to 8 bits: (a, b] in portrait and landscape.
    Color,
    /// 16 bits: (a, b] in portrait, [a, b) in landscape.
    Frac,
}

/// The image kind: the image matrix and the §2.7 adjustments.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// An image: ImageMatrix [w 0 0 −h 0 h] (§2.2).
    Image,
    /// An `ImageMask` of type 1: as an image, the grid fit is by [`Context`] (§2.7).
    Stencil,
    /// A `/Mask` stream mask of an image `width` × `height`: ImageMatrix §5.2, the 1-bit branch.
    Mask { width: u32, height: u32 },
}

/// Where the image is drawn: decides the grid fit (§2.7) and the interpolation on reduction. The
/// flags for R8–R10 are checked against gs there.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Context {
    /// A page: the fit only for an `ImageMask` of type 1.
    #[default]
    Page,
    /// A Type 3 glyph: no fit.
    Glyph,
    /// A pattern accumulator: fit of all orthogonal images except masks, on all sides (measurement
    /// S1-49, part 3: `docs/tasks/S1-49/method/s149_img.py`); on reduction — interpolation (§2.7,
    /// 'Where else there is a fit').
    Pattern,
    /// The fit of gs under a soft mask: an image and a `/Mask` stream — on all sides of an orthogonal
    /// placement, an `ImageMask` — only sides of 1 sample, as on a page. The engine takes it for an
    /// image with its own `/SMask`, for that mask and, in some tiling pattern cells, under a mask
    /// around the pattern; under a mask of the state it lays by [`Context::Page`] and
    /// [`Context::Glyph`], the pixel centres of ISO 32000-2, 10.7.4 (S1-247). Measurement S1-20,
    /// step 5a: an image in portrait — `docs/tasks/S1-20/method/m_img.py` (30 of 30); `/Mask` in a
    /// fractional `cm` and landscape, and an `ImageMask` — the A3 cases of an image under a soft mask
    /// in `crates/ifpdf-render/tests/transparency.tsv` (the case names are in Russian).
    SoftMask,
}

impl Context {
    /// Whether the kind `kind` is fitted to the grid (§2.7). Masks in a pattern — no; in a soft
    /// mask — all (the sides: `Placement::new`, measurement S1-20 step 5a).
    pub fn grid_fit(self, kind: Kind) -> bool {
        match (self, kind) {
            (Context::Page, Kind::Stencil) => true,
            (Context::Page | Context::Glyph, _) => false,
            (Context::Pattern, Kind::Image) => true,
            (Context::Pattern, _) => false,
            (Context::SoftMask, _) => true,
        }
    }
}

/// The orientation by rounded extents (§2.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Orientation {
    Portrait,
    Landscape,
    Skew,
}

/// The gs rules with a fallback (brief S1-17, A2): by default — as gs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rules {
    /// The §2.8 branches; fallback — [a, b) for all.
    pub branches: bool,
    /// The orientation by extents (§2.3); fallback — by the elements of M.
    pub orientation_by_extents: bool,
    /// DDA from the start of each row (§2.4); fallback — common rounding by i and j.
    pub row_dda: bool,
    /// The image shift by 1 sample (§2.7); fallback — none.
    pub shift: bool,
    /// The grid fit (§2.7); fallback — none.
    pub grid_fit: bool,
    /// The `/Mask` mask without a fit (§5.2); fallback — with a fit, as `ImageMask`.
    pub mask_unfitted: bool,
    /// The `/Mask` ImageMatrix by the float32 chain (§5.2); fallback — the exact [wm 0 0 −hm 0 hm].
    pub mask_f32: bool,
    /// The width of the interpolation rectangle from the extent (§4.2); fallback — from the edges.
    pub interp_by_extent: bool,
    /// A zero output on an axis (Wout = 0 or Hout = 0, an extent of no more than ½ pixel) — a
    /// drawing without interpolation, by §2 ([measurement] M11: 3 cases of 180 and the family of
    /// 'thin' ones; not described in §4.1); fallback — by the letter of §4.2: an empty rectangle.
    pub interp_zero_samples: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            branches: true,
            orientation_by_extents: true,
            row_dda: true,
            shift: true,
            grid_fit: true,
            mask_unfitted: true,
            mask_f32: true,
            interp_by_extent: true,
            interp_zero_samples: true,
        }
    }
}

/// The boundary rule: [a, b) or (a, b].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Edge {
    /// [a, b): a centre at a belongs to the sample.
    Low,
    /// (a, b]: a centre at b belongs to the sample.
    High,
}

pub(crate) fn floor_div(a: i128, b: i128) -> i128 {
    // Operands within `i64` take the 64-bit division (the 128-bit one is a library call); the pair
    // (`i64::MIN`, −1) overflows it and stays on the 128-bit path. Same quotient for every input.
    if let (Ok(x), Ok(y)) = (i64::try_from(a), i64::try_from(b))
        && !(x == i64::MIN && y == -1)
    {
        let q = x / y;
        return i128::from(if (x % y != 0) && ((x < 0) != (y < 0)) {
            q - 1
        } else {
            q
        });
    }
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

pub(crate) fn ceil_div(a: i128, b: i128) -> i128 {
    -floor_div(-a, b)
}

fn clamp64(v: i128) -> i64 {
    v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// ⌊n / den⌋ at n = `num` + k·`step`, k = 0, 1, …, and den > 0: the quotient and the remainder
/// advance by increments, the division happens only at creation (brief S1-37, R10). The remainder
/// is always in [0, den), so the carry per step is at most one, and the quotient is the same as
/// [`floor_div`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct FloorSteps {
    q: i128,
    r: i128,
    dq: i128,
    dr: i128,
    den: i128,
}

impl FloorSteps {
    pub(crate) fn new(num: i128, step: i128, den: i128) -> Self {
        let q = floor_div(num, den);
        let dq = floor_div(step, den);
        FloorSteps {
            q,
            r: num - q * den,
            dq,
            dr: step - dq * den,
            den,
        }
    }

    pub(crate) fn value(&self) -> i128 {
        self.q
    }

    pub(crate) fn advance(&mut self) {
        self.q += self.dq;
        self.r += self.dr;
        if self.r >= self.den {
            self.r -= self.den;
            self.q += 1;
        }
    }
}

/// The corners P(0, j), P(1, j), … of one row `j` — the same as [`Placement::corner`], without a
/// division per cell.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RowCorners {
    base: (i128, i128),
    x: FloorSteps,
    y: FloorSteps,
}

impl RowCorners {
    pub(crate) fn corner(&self) -> (i64, i64) {
        (
            clamp64(self.base.0 + self.x.value()),
            clamp64(self.base.1 + self.y.value()),
        )
    }

    /// To the next i.
    pub(crate) fn advance(&mut self) {
        self.x.advance();
        self.y.advance();
    }
}

/// The cells (pixels) with centre 256x + 128 in the interval from `lo` to `hi` (`fixed`) by the
/// rule `edge`: [x0, x1).
pub(crate) fn interval_cells(lo: i64, hi: i64, edge: Edge) -> (i64, i64) {
    let (lo, hi) = (i128::from(lo) - 128, i128::from(hi) - 128);
    match edge {
        Edge::Low => (clamp64(ceil_div(lo, 256)), clamp64(ceil_div(hi, 256))),
        Edge::High => (
            clamp64(floor_div(lo, 256) + 1),
            clamp64(floor_div(hi, 256) + 1),
        ),
    }
}

/// One-dimensional DDA (§2.4): p(k) = base + ⌊k·d/n⌋, k = 0…n. Step k occupies the interval between
/// p(k) and p(k + 1) — in increasing coordinate, for any sign of d.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Dda {
    pub base: i64,
    pub d: i64,
    pub n: i64,
}

impl Dda {
    pub fn at(&self, k: i64) -> i64 {
        clamp64(
            i128::from(self.base)
                + floor_div(i128::from(k) * i128::from(self.d), i128::from(self.n)),
        )
    }

    /// The cells of step k: [x0, x1), empty at x0 ≥ x1.
    pub fn cells(&self, k: i64, edge: Edge) -> (i64, i64) {
        let (a, b) = (self.at(k), self.at(k + 1));
        interval_cells(a.min(b), a.max(b), edge)
    }

    /// The cells of all steps: the intervals of the steps abut each other with no gaps.
    pub fn all(&self, edge: Edge) -> (i64, i64) {
        let (a, b) = (self.at(0), self.at(self.n));
        interval_cells(a.min(b), a.max(b), edge)
    }

    /// The step whose interval by the rule `edge` contains the centre of the cell `x`.
    pub fn step_at(&self, x: i64, edge: Edge) -> Option<i64> {
        let t = 256 * i128::from(x) + 128 - i128::from(self.base);
        let (n, d) = (i128::from(self.n), i128::from(self.d));
        let k = match (d > 0, edge) {
            _ if d == 0 => return None,
            // k is the largest with p(k) ≤ t; 0 ≤ t < d.
            (true, Edge::Low) if (0..d).contains(&t) => floor_div((t + 1) * n - 1, d),
            // k is the largest with p(k) < t; 0 < t ≤ d.
            (true, Edge::High) if t > 0 && t <= d => floor_div(t * n - 1, d),
            // p decreases, u = −t: the largest k with p(k) > t; 0 < u ≤ −d.
            (false, Edge::Low) if -t > 0 && -t <= -d => floor_div((-t - 1) * n, -d),
            // the largest k with p(k) ≥ t; 0 ≤ u < −d.
            (false, Edge::High) if -t >= 0 && -t < -d => floor_div(-t * n, -d),
            _ => return None,
        };
        (0..n).contains(&k).then_some(k as i64)
    }
}

/// The placement of one image (or mask) on the device.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    /// M = inv(ImageMatrix) × CTM after the grid fit (§2.2, §2.7), double.
    pub m: [f64; 6],
    /// The origin in `fixed` after the shift by 1 sample (§2.3, §2.7).
    pub origin: (i64, i64),
    /// The extent of row R and of column C (§2.3).
    pub row: (i64, i64),
    pub column: (i64, i64),
    pub orientation: Orientation,
    pub width: u32,
    pub height: u32,
    pub(crate) along: Edge,
    pub(crate) rules: Rules,
    pub(crate) context: Context,
}

/// The device rows of a `Landscape` placement inside a visible rectangle and the sample each one
/// takes (S1-87 P3): the same rows and samples as the paints of [`Placement::row_spans`], which
/// depend on y only, so one plan serves every image row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RowPlan {
    /// The first device row.
    pub y0: i32,
    /// The sample of device row `y0 + k`; `None` — the row takes no sample.
    pub samples: Vec<Option<u32>>,
}

/// The plan of a `Portrait` placement inside a visible rectangle (S1-215 P3): the spans of one
/// device row, which [`Placement::row_spans`] paints in the same order on every device row of an
/// image row ([`Placement::portrait_rows`]), so one plan serves every image row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortraitPlan {
    /// The spans `[x0, x1)` of a device row inside the columns of the visible rectangle with the
    /// sample each takes, in x order.
    pub spans: Vec<(i32, i32, u32)>,
}

impl PortraitPlan {
    /// The work [`Placement::row_spans`] charges for an image row over the device rows `[y0, y1)`:
    /// one per span and device row.
    pub fn work(&self, (y0, y1): (i32, i32)) -> u64 {
        (self.spans.len() as u64).saturating_mul(u64::from(y1.saturating_sub(y0).max(0) as u32))
    }
}

/// The range `(a, b)` cut to `[lo, hi)`.
fn clip_range((a, b): (i64, i64), lo: i32, hi: i32) -> (i64, i64) {
    (a.max(i64::from(lo)), b.min(i64::from(hi)))
}

/// The image's ImageMatrix (a, d, f) = [a 0 0 d 0 f] in float32; for a `/Mask` without the chain
/// (`chain` = false, rollback) — the exact [w 0 0 −h 0 h] by its own size.
fn image_matrix(kind: Kind, w: u32, h: u32, chain: bool) -> (f32, f32, f32) {
    match kind {
        Kind::Image | Kind::Stencil => (w as f32, -(h as f32), h as f32),
        Kind::Mask { .. } if !chain => (w as f32, -(h as f32), h as f32),
        // §5.2: invert the image's ImageMatrix, scale by w/wm and h/hm and invert again, all in
        // float32.
        Kind::Mask { width, height } => {
            let (iw, ih) = (f64::from(width), f64::from(height));
            let inv_w = (1.0 / iw) as f32;
            let scaled_x = (f64::from(inv_w) * (iw / f64::from(w))) as f32;
            let a = (1.0 / f64::from(scaled_x)) as f32;
            let inv_h = (1.0 / -ih) as f32;
            let scaled_y = (f64::from(inv_h) * (ih / f64::from(h))) as f32;
            let d = (1.0 / f64::from(scaled_y)) as f32;
            let ty = (-f64::from(inv_h) * ih) as f32;
            let f = (-f64::from(d) * f64::from(ty)) as f32;
            (a, d, f)
        }
    }
}

/// M = inv(ImageMatrix) × CTM (§2.2).
fn matrix(ctm: &[f32; 6], im: (f32, f32, f32)) -> [f64; 6] {
    let [xx, xy, yx, yy, tx, ty] = *ctm;
    let (a, d, f) = im;
    if a == xx && xy == 0.0 && yx == 0.0 && d == yy {
        return [
            1.0,
            0.0,
            0.0,
            1.0,
            f64::from(tx),
            f64::from(ty) - f64::from(f),
        ];
    }
    let [xx, xy, yx, yy, tx, ty] = ctm.map(f64::from);
    let ixx = 1.0 / f64::from(a);
    let iyy = 1.0 / f64::from(d);
    let itx = -(ixx * 0.0);
    let ity = -(iyy * f64::from(f));
    let mxy = if xy != 0.0 { ixx * xy } else { 0.0 };
    let myx = if yx != 0.0 { iyy * yx } else { 0.0 };
    let mut mtx = itx * xx + tx;
    if yx != 0.0 {
        mtx += ity * yx;
    }
    let mut mty = ity * yy + ty;
    if xy != 0.0 {
        mty += itx * xy;
    }
    [ixx * xx, mxy, myx, iyy * yy, mtx, mty]
}

/// T(v) — v·256 with the fractional part dropped towards zero (§2.7).
fn trunc256(v: f64) -> i128 {
    let t = (v * 256.0).trunc();
    if t.is_nan() {
        0
    } else {
        t.clamp(-1e30, 1e30) as i128
    }
}

/// Fitting one side to 1 sample (§2.7): the start t and the step s (pixels per sample), n — the
/// number of samples along the side.
fn fit_side(t: &mut f64, s: &mut f64, n: u32) {
    let n = f64::from(n);
    let start = trunc256(*t);
    let end = trunc256(*t + *s * n);
    let (left, right) = if *s > 0.0 {
        (floor_div(start, 256), ceil_div(end, 256))
    } else if *s < 0.0 {
        (ceil_div(start, 256), floor_div(end, 256))
    } else {
        return;
    };
    *t = left as f64;
    *s = (right - left) as f64 / n;
}

/// rnd(v) = ⌊v + 0.5⌋ in double, stored to float32, then to an integer with saturation to `int32`
/// (§2.3).
fn rnd(v: f64) -> i64 {
    i64::from(((v + 0.5).floor() as f32) as i32)
}

/// Floor of 256·v with saturation to `int32` (§2.3).
fn floor_fixed(v: f64) -> i64 {
    i64::from((v * 256.0).floor() as i32)
}

/// Shift to 1 sample (§2.7): the middle lies at the centre of the pixel it was in.
fn shift_origin(o: i64, a: i64, b: i64) -> i64 {
    let d = (a + b) >> 1;
    floor_div(i128::from(o + d), 256) as i64 * 256 + 128 - d
}

impl Placement {
    /// The placement of an image `width` × `height` with matrix `ctm` (the `f32` chain of S1-14):
    /// branch `branch`, kind `kind`, place `context`. A width or height of 0 gives an empty
    /// placement (the caller does not draw it).
    pub fn new(
        ctm: &[f32; 6],
        width: u32,
        height: u32,
        branch: Branch,
        kind: Kind,
        context: Context,
        rules: &Rules,
    ) -> Placement {
        let (w, h) = (width.max(1), height.max(1));
        let mut m = matrix(ctm, image_matrix(kind, w, h, rules.mask_f32));
        let fit = match kind {
            Kind::Mask { .. } if !rules.mask_unfitted => true,
            _ => context.grid_fit(kind),
        } && rules.grid_fit;
        // In a soft mask the image and `/Mask` are fitted on all sides (S1-20, step 5); in a
        // pattern — the image (S1-49, part 3: the measurement `method/s149_img.py`).
        let all = matches!(
            (context, kind),
            (Context::SoftMask, Kind::Image | Kind::Mask { .. }) | (Context::Pattern, Kind::Image)
        );
        if fit {
            if m[1] == 0.0 && m[2] == 0.0 {
                let [mxx, _, _, myy, mtx, mty] = &mut m;
                if w == 1 || all {
                    fit_side(mtx, mxx, w);
                }
                if h == 1 || all {
                    fit_side(mty, myy, h);
                }
            } else if m[0] == 0.0 && m[3] == 0.0 {
                let [_, mxy, myx, _, mtx, mty] = &mut m;
                if h == 1 || all {
                    fit_side(mtx, myx, h);
                }
                if w == 1 || all {
                    fit_side(mty, mxy, w);
                }
            }
        }
        let (wf, hf) = (f64::from(w), f64::from(h));
        let row = (
            rnd(256.0 * wf * m[0]),
            if m[1] == 0.0 {
                0
            } else {
                rnd(256.0 * wf * m[1])
            },
        );
        let column = (
            if m[2] == 0.0 {
                0
            } else {
                rnd(256.0 * hf * m[2])
            },
            rnd(256.0 * hf * m[3]),
        );
        let orientation = if rules.orientation_by_extents {
            if row.1 == 0 && column.0 == 0 {
                Orientation::Portrait
            } else if row.0 == 0 && column.1 == 0 {
                Orientation::Landscape
            } else {
                Orientation::Skew
            }
        } else if m[1] == 0.0 && m[2] == 0.0 {
            Orientation::Portrait
        } else if m[0] == 0.0 && m[3] == 0.0 {
            Orientation::Landscape
        } else {
            Orientation::Skew
        };
        let mut origin = (floor_fixed(m[4]), floor_fixed(m[5]));
        if rules.shift && orientation != Orientation::Skew {
            let portrait = orientation == Orientation::Portrait;
            let thin_x = if portrait { w == 1 } else { h == 1 };
            if thin_x && row.0.abs() + column.0.abs() < 256 {
                origin.0 = shift_origin(origin.0, row.0, column.0);
            }
            let thin_y = if portrait { h == 1 } else { w == 1 };
            if thin_y && row.1.abs() + column.1.abs() < 256 {
                origin.1 = shift_origin(origin.1, row.1, column.1);
            }
        }
        let branch = match kind {
            Kind::Mask { .. } => Branch::Mono,
            _ => branch,
        };
        let along = match (rules.branches, branch, orientation) {
            (false, _, _) | (_, Branch::Mono, _) | (_, Branch::Frac, Orientation::Landscape) => {
                Edge::Low
            }
            _ => Edge::High,
        };
        Placement {
            m,
            origin,
            row,
            column,
            orientation,
            width: if width == 0 || height == 0 { 0 } else { w },
            height: if width == 0 || height == 0 { 0 } else { h },
            along,
            rules: *rules,
            context,
        }
    }

    /// The same placement shifted by a whole number of pixels `(dx, dy)` (brief S1-49, part 3, rule
    /// 3, Zh2; pair [`crate::Path::with_offset`]): the origin in `fixed` by 256·d, the shift of M
    /// by d; rows, columns and samples are the same as without a shift, moved by `(dx, dy)`.
    pub fn with_offset(mut self, dx: i32, dy: i32) -> Placement {
        self.m[4] += f64::from(dx);
        self.m[5] += f64::from(dy);
        self.origin.0 += 256 * i64::from(dx);
        self.origin.1 += 256 * i64::from(dy);
        self
    }

    fn empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The DDA of a row (samples i along the row) and of a column (rows j) is by the device
    /// coordinate that they set: for portrait x and y, for landscape y and x.
    pub(crate) fn axes(&self) -> (Dda, Dda) {
        let (w, h) = (i64::from(self.width), i64::from(self.height));
        match self.orientation {
            Orientation::Landscape => (
                Dda {
                    base: self.origin.1,
                    d: self.row.1,
                    n: w,
                },
                Dda {
                    base: self.origin.0,
                    d: self.column.0,
                    n: h,
                },
            ),
            _ => (
                Dda {
                    base: self.origin.0,
                    d: self.row.0,
                    n: w,
                },
                Dda {
                    base: self.origin.1,
                    d: self.column.1,
                    n: h,
                },
            ),
        }
    }

    /// The corner P(i, j) in `fixed` (§2.4).
    pub fn corner(&self, i: u32, j: u32) -> (i64, i64) {
        let (i, j) = (i128::from(i), i128::from(j));
        let (w, h) = (
            i128::from(self.width.max(1)),
            i128::from(self.height.max(1)),
        );
        let (rx, ry) = (i128::from(self.row.0), i128::from(self.row.1));
        let (cx, cy) = (i128::from(self.column.0), i128::from(self.column.1));
        let (ox, oy) = (i128::from(self.origin.0), i128::from(self.origin.1));
        if self.rules.row_dda {
            (
                clamp64(ox + floor_div(j * cx, h) + floor_div(i * rx, w)),
                clamp64(oy + floor_div(j * cy, h) + floor_div(i * ry, w)),
            )
        } else {
            (
                clamp64(ox + floor_div(j * cx * w + i * rx * h, w * h)),
                clamp64(oy + floor_div(j * cy * w + i * ry * h, w * h)),
            )
        }
    }

    /// The corners of row `j` for i = 0, 1, …: with the row DDA — ⌊j·c/h⌋ once per row and ⌊i·r/w⌋
    /// as an increment, otherwise ⌊(j·c·w + i·r·h)/(w·h)⌋ as an increment (the same as
    /// [`Placement::corner`]).
    pub(crate) fn row_corners(&self, j: u32) -> RowCorners {
        let j = i128::from(j);
        let (w, h) = (
            i128::from(self.width.max(1)),
            i128::from(self.height.max(1)),
        );
        let (rx, ry) = (i128::from(self.row.0), i128::from(self.row.1));
        let (cx, cy) = (i128::from(self.column.0), i128::from(self.column.1));
        let (ox, oy) = (i128::from(self.origin.0), i128::from(self.origin.1));
        if self.rules.row_dda {
            RowCorners {
                base: (ox + floor_div(j * cx, h), oy + floor_div(j * cy, h)),
                x: FloorSteps::new(0, rx, w),
                y: FloorSteps::new(0, ry, w),
            }
        } else {
            RowCorners {
                base: (ox, oy),
                x: FloorSteps::new(j * cx * w, rx * h, w * h),
                y: FloorSteps::new(j * cy * w, ry * h, w * h),
            }
        }
    }

    /// The axes of a `Landscape` placement with something to paint in `visible`: `None` for another
    /// orientation, an empty image or an empty `visible`.
    fn landscape(&self, visible: &PixelRect) -> Option<(Dda, Dda)> {
        (self.orientation == Orientation::Landscape && !self.empty() && !visible.is_empty())
            .then(|| self.axes())
    }

    /// The device rows of a `Landscape` placement cut to `visible` (`along` from [`Self::axes`]).
    fn landscape_rows(&self, along: &Dda, visible: &PixelRect) -> (i64, i64) {
        clip_range(along.all(self.along), visible.y0, visible.y1)
    }

    /// The device columns of image row `j` of a `Landscape` placement cut to `visible` (`across`
    /// from [`Self::axes`]).
    fn landscape_columns(across: &Dda, j: u32, visible: &PixelRect) -> (i64, i64) {
        clip_range(
            across.cells(i64::from(j), Edge::Low),
            visible.x0,
            visible.x1,
        )
    }

    /// The spans `[x0, x1)` of one device row of a `Portrait` placement inside the columns of
    /// `visible` with the sample each takes, in x order (`along` from [`Self::axes`]): the spans
    /// [`Self::row_spans`] paints on every device row of an image row. `span` returns whether to go
    /// on.
    fn portrait_spans(
        &self,
        along: &Dda,
        visible: &PixelRect,
        mut span: impl FnMut(i32, i32, u32) -> bool,
    ) {
        let (xa, xb) = clip_range(along.all(self.along), visible.x0, visible.x1);
        let mut x = xa;
        while x < xb {
            let Some(i) = along.step_at(x, self.along) else {
                break;
            };
            let end = along.cells(i, self.along).1.min(xb);
            if end <= x || !span(x as i32, end as i32, i as u32) {
                break;
            }
            x = end;
        }
    }

    /// The distinct samples that [`Self::row_spans`] paints on every image row that paints in
    /// `visible`, in the order of their first paint (brief S1-215 P1, the values pass): the samples
    /// of one device row's spans for a `Portrait` placement (strictly monotone), the samples of the
    /// device rows of `visible` for a `Landscape` one (monotone in y). Found without walking device
    /// pixels. `None` for a `Skew` placement: its samples follow their parallelograms, row by row.
    pub fn row_samples(&self, visible: &PixelRect) -> Option<Vec<u32>> {
        let mut samples: Vec<u32> = Vec::new();
        if self.empty() || visible.is_empty() {
            return (self.orientation != Orientation::Skew).then_some(samples);
        }
        let (along, _) = self.axes();
        match self.orientation {
            Orientation::Portrait => self.portrait_spans(&along, visible, |_, _, i| {
                samples.push(i);
                true
            }),
            Orientation::Landscape => {
                let (ya, yb) = self.landscape_rows(&along, visible);
                for y in ya..yb {
                    if let Some(i) = along.step_at(y, self.along).map(|i| i as u32)
                        && samples.last() != Some(&i)
                    {
                        samples.push(i);
                    }
                }
            }
            Orientation::Skew => return None,
        }
        Some(samples)
    }

    /// The first sample of [`Self::row_samples`], found without the list (brief S1-238 P2, (F)).
    pub fn first_sample(&self, visible: &PixelRect) -> Option<u32> {
        if self.empty() || visible.is_empty() {
            return None;
        }
        let (along, _) = self.axes();
        match self.orientation {
            // The sample of the first span of `portrait_spans`.
            Orientation::Portrait => {
                let (xa, xb) = clip_range(along.all(self.along), visible.x0, visible.x1);
                let first = (xa < xb).then(|| along.step_at(xa, self.along)).flatten();
                first.map(|i| i as u32)
            }
            Orientation::Landscape => {
                let (ya, yb) = self.landscape_rows(&along, visible);
                (ya..yb).find_map(|y| along.step_at(y, self.along).map(|i| i as u32))
            }
            Orientation::Skew => None,
        }
    }

    /// Whether [`Self::row_spans`] of image row `j` in `visible` calls its `paint` at least once
    /// (brief S1-215 P1, the values pass), without walking device pixels for a `Portrait` or
    /// `Landscape` placement.
    pub fn row_paints(&self, j: u32, visible: &PixelRect) -> bool {
        if self.empty() || j >= self.height || visible.is_empty() {
            return false;
        }
        let (along, across) = self.axes();
        match self.orientation {
            Orientation::Portrait => {
                let (y0, y1) = clip_range(
                    across.cells(i64::from(j), Edge::Low),
                    visible.y0,
                    visible.y1,
                );
                let mut any = false;
                if y0 < y1 {
                    self.portrait_spans(&along, visible, |_, _, _| {
                        any = true;
                        false
                    });
                }
                any
            }
            Orientation::Landscape => {
                let (x0, x1) = Self::landscape_columns(&across, j, visible);
                let (ya, yb) = self.landscape_rows(&along, visible);
                x0 < x1 && (ya..yb).any(|y| along.step_at(y, self.along).is_some())
            }
            Orientation::Skew => {
                let mut any = false;
                let _ = self.row_spans(j, visible, u64::MAX, |_, _, _, _| any = true);
                any
            }
        }
    }

    /// The image rows `[j0, j1)` outside which [`Self::row_spans`] paints nothing in `visible`
    /// (brief S1-238 P2, (W)): for a `Portrait` or `Landscape` placement from the first to the last
    /// row whose device cells meet those of `visible`, found by halving, since the rows' cells abut
    /// in one direction; for a `Skew` one every row, whatever `visible` is: a draw whose window misses
    /// it still samples its first painting row over the uncut area.
    pub fn rows_meeting(&self, visible: &PixelRect) -> (u32, u32) {
        if self.empty() {
            return (0, 0);
        }
        let (lo, hi) = match self.orientation {
            Orientation::Skew => return (0, self.height),
            Orientation::Portrait => (visible.y0, visible.y1),
            Orientation::Landscape => (visible.x0, visible.x1),
        };
        if visible.is_empty() {
            return (0, 0);
        }
        let (_, across) = self.axes();
        let (lo, hi) = (i64::from(lo), i64::from(hi));
        // The number of leading rows for which `holds` does: those before `visible`, then those
        // not past it.
        let leading = |holds: &dyn Fn((i64, i64)) -> bool| {
            let (mut from, mut to) = (0, self.height);
            while from < to {
                let j = from + (to - from) / 2;
                match holds(across.cells(i64::from(j), Edge::Low)) {
                    true => from = j + 1,
                    false => to = j,
                }
            }
            from
        };
        let (j0, j1) = if across.d < 0 {
            (leading(&|(a, _)| a >= hi), leading(&|(_, b)| b > lo))
        } else {
            (leading(&|(_, b)| b <= lo), leading(&|(a, _)| a < hi))
        };
        (j0, j1.max(j0))
    }

    /// The plan of a `Landscape` placement in `visible` (S1-87 P3): for each device row y of the
    /// image cut to the rows of `visible`, the sample that [`Self::row_spans`] paints on it. `None`
    /// unless the placement is `Landscape`, the image is not empty and `visible` is not empty.
    pub fn row_plan(&self, visible: &PixelRect) -> Option<RowPlan> {
        let (along, _) = self.landscape(visible)?;
        let (ya, yb) = self.landscape_rows(&along, visible);
        if ya >= yb {
            return Some(RowPlan {
                y0: visible.y0,
                samples: Vec::new(),
            });
        }
        let samples = (ya..yb)
            .map(|y| along.step_at(y, self.along).map(|i| i as u32))
            .collect();
        Some(RowPlan {
            y0: ya as i32,
            samples,
        })
    }

    /// The device columns `[x0, x1)` that image row `j` of a `Landscape` placement paints in
    /// `visible` (S1-87 P3), the same as in [`Self::row_spans`]. `None` when they are empty, when `j`
    /// is not a row of the image, or when [`Self::row_plan`] is `None`.
    pub fn row_extent(&self, j: u32, visible: &PixelRect) -> Option<(i32, i32)> {
        let (_, across) = self.landscape(visible)?;
        if j >= self.height {
            return None;
        }
        let (x0, x1) = Self::landscape_columns(&across, j, visible);
        (x0 < x1).then_some((x0 as i32, x1 as i32))
    }

    /// The plan of a `Portrait` placement in `visible` (S1-215 P3): `None` unless the placement is
    /// `Portrait`, the image is not empty and `visible` is not empty.
    pub fn portrait_plan(&self, visible: &PixelRect) -> Option<PortraitPlan> {
        if self.orientation != Orientation::Portrait || self.empty() || visible.is_empty() {
            return None;
        }
        let (along, _) = self.axes();
        let mut spans = Vec::new();
        self.portrait_spans(&along, visible, |x0, x1, i| {
            spans.push((x0, x1, i));
            true
        });
        Some(PortraitPlan { spans })
    }

    /// The device rows `[y0, y1)` of image row `j` of a `Portrait` placement in `visible` (S1-215
    /// P3): the rows on which [`Self::row_spans`] paints the spans of [`Self::portrait_plan`].
    /// `None` when they are empty, when `j` is not a row of the image or when the plan is `None`.
    pub fn portrait_rows(&self, j: u32, visible: &PixelRect) -> Option<(i32, i32)> {
        if self.orientation != Orientation::Portrait
            || self.empty()
            || visible.is_empty()
            || j >= self.height
        {
            return None;
        }
        let (_, across) = self.axes();
        let (y0, y1) = clip_range(
            across.cells(i64::from(j), Edge::Low),
            visible.y0,
            visible.y1,
        );
        (y0 < y1).then_some((y0 as i32, y1 as i32))
    }

    /// Whether `other`, the same image placed by another rule, paints the same pixels of `visible`
    /// with the same samples (S1-247). The axes are compared one by one: O(w + h) of the painted box.
    pub fn paints_as(&self, other: &Placement, visible: &PixelRect) -> bool {
        let cut = self.bounds().intersect(visible);
        let theirs = other.bounds().intersect(visible);
        if cut.is_empty() || theirs.is_empty() {
            return cut.is_empty() == theirs.is_empty();
        }
        if cut != theirs || self.orientation != other.orientation {
            return false;
        }
        let (x, y) = ((cut.x0, cut.x1), (cut.y0, cut.y1));
        let (along, across) = match self.orientation {
            Orientation::Portrait => (x, y),
            Orientation::Landscape => (y, x),
            // No rule fits it, so only the corners can tell.
            Orientation::Skew => {
                return (self.origin, self.row, self.column)
                    == (other.origin, other.row, other.column);
            }
        };
        let same = |a: &Dda, b: &Dda, (lo, hi): (i32, i32), edge: Edge| {
            a == b
                || (i64::from(lo)..i64::from(hi)).all(|c| a.step_at(c, edge) == b.step_at(c, edge))
        };
        let (ours, others) = (self.axes(), other.axes());
        same(&ours.0, &others.0, along, self.along) && same(&ours.1, &others.1, across, Edge::Low)
    }

    /// The pixels that the image may paint (before cropping).
    pub fn bounds(&self) -> PixelRect {
        if self.empty() {
            return PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            };
        }
        let rect = |x: (i64, i64), y: (i64, i64)| PixelRect {
            x0: x.0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y0: y.0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            x1: x.1.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y1: y.1.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        };
        let (along, across) = self.axes();
        match self.orientation {
            Orientation::Portrait => rect(along.all(self.along), across.all(Edge::Low)),
            Orientation::Landscape => rect(across.all(Edge::Low), along.all(self.along)),
            Orientation::Skew => {
                let corners = [
                    self.corner(0, 0),
                    self.corner(self.width, 0),
                    self.corner(self.width, self.height),
                    self.corner(0, self.height),
                ];
                let (x0, x1) = corners
                    .iter()
                    .fold((i64::MAX, i64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
                let (y0, y1) = corners
                    .iter()
                    .fold((i64::MAX, i64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
                rect(
                    interval_cells(x0, x1, Edge::Low),
                    interval_cells(y0, y1, Edge::Low),
                )
            }
        }
    }

    /// The spans of image row `j` inside `visible`: `paint(y, x0, x1, i)` — the pixels [x0, x1) of
    /// device row y take sample i (§2.5, §2.6). The order is by y and x for portrait and landscape,
    /// by samples for a skew. The result is the work: the spans plus the samples and rows of the
    /// skew parallelograms examined.
    ///
    /// `left` is the remainder of the page work limit. A skew iterates over all `width` samples of
    /// a row, even invisible ones, so a `width` greater than the remainder gives `Limit work`
    /// before the walk; work beyond the remainder during the walk is also `Limit work`, at that
    /// place.
    pub fn row_spans(
        &self,
        j: u32,
        visible: &PixelRect,
        left: u64,
        mut paint: impl FnMut(i32, i32, i32, u32),
    ) -> Result<u64, Error> {
        if self.empty() || j >= self.height || visible.is_empty() {
            return Ok(0);
        }
        let charge = |work: &mut u64, n: u64| -> Result<(), Error> {
            *work = work.saturating_add(n);
            check("work", *work, left)
        };
        let clip =
            |(a, b): (i64, i64), lo: i32, hi: i32| (a.max(i64::from(lo)), b.min(i64::from(hi)));
        let (along, across) = self.axes();
        let mut work = 0u64;
        match self.orientation {
            Orientation::Portrait => {
                let (y0, y1) = clip(
                    across.cells(i64::from(j), Edge::Low),
                    visible.y0,
                    visible.y1,
                );
                if y0 >= y1 {
                    return Ok(0);
                }
                // The spans of a device row depend only on x: computed for the first row, painted
                // in the same order on every row, each paint charged as before.
                let mut spans = Vec::new();
                self.portrait_spans(&along, visible, |x0, x1, i| {
                    spans.push((x0, x1, i));
                    true
                });
                for y in y0..y1 {
                    for &(x0, x1, i) in &spans {
                        charge(&mut work, 1)?;
                        paint(y as i32, x0, x1, i);
                    }
                }
            }
            Orientation::Landscape => {
                // The ranges of `row_plan` and `row_extent` (S1-87 P3): the same helpers.
                let (x0, x1) = Self::landscape_columns(&across, j, visible);
                if x0 >= x1 {
                    return Ok(0);
                }
                let (ya, yb) = self.landscape_rows(&along, visible);
                for y in ya..yb {
                    if let Some(i) = along.step_at(y, self.along) {
                        charge(&mut work, 1)?;
                        paint(y as i32, x0 as i32, x1 as i32, i as u32);
                    }
                }
            }
            Orientation::Skew => {
                check("work", u64::from(self.width), left)?;
                // the corners of rows j and j + 1 by increment over i (R10 of S1-37), not by
                // division
                let (mut top, mut bottom) = (self.row_corners(j), self.row_corners(j + 1));
                let (mut a, mut d) = (top.corner(), bottom.corner());
                for i in 0..self.width {
                    charge(&mut work, 1)?;
                    top.advance();
                    bottom.advance();
                    let (b, c) = (top.corner(), bottom.corner());
                    let quad = [a, b, c, d];
                    let rows = parallelogram(&quad, visible, |y, x0, x1| paint(y, x0, x1, i));
                    charge(&mut work, rows)?;
                    (a, d) = (b, c);
                }
            }
        }
        Ok(work)
    }
}

/// The pixels of the parallelogram `quad` (corners in walk order) by the centre rule for trapezoids
/// (§2.6): a row if y_min ≤ yc < y_max; in it — X_l(yc) ≤ xc < X_r(yc), the intersections exact
/// (rational). The result is the number of rows.
pub(crate) fn parallelogram(
    quad: &[(i64, i64); 4],
    visible: &PixelRect,
    mut paint: impl FnMut(i32, i32, i32),
) -> u64 {
    let ymin = quad.iter().map(|p| p.1).min().unwrap_or(0);
    let ymax = quad.iter().map(|p| p.1).max().unwrap_or(0);
    let (ya, yb) = interval_cells(ymin, ymax, Edge::Low);
    let (ya, yb) = (ya.max(i64::from(visible.y0)), yb.min(i64::from(visible.y1)));
    let mut rows = 0;
    for y in ya..yb {
        rows += 1;
        let yc = 256 * i128::from(y) + 128;
        // Intersections with the sides: x = num/den, den > 0.
        let mut left: Option<(i128, i128)> = None;
        let mut right: Option<(i128, i128)> = None;
        for (k, &p) in quad.iter().enumerate() {
            let q = quad.get((k + 1) % 4).copied().unwrap_or(p);
            let (px, py, qx, qy) = (
                i128::from(p.0),
                i128::from(p.1),
                i128::from(q.0),
                i128::from(q.1),
            );
            if py == qy || yc < py.min(qy) || yc > py.max(qy) {
                continue;
            }
            let (mut num, mut den) = (px * (qy - py) + (yc - py) * (qx - px), qy - py);
            if den < 0 {
                num = -num;
                den = -den;
            }
            let less = |a: (i128, i128), b: (i128, i128)| a.0 * b.1 < b.0 * a.1;
            if left.is_none_or(|l| less((num, den), l)) {
                left = Some((num, den));
            }
            if right.is_none_or(|r| less(r, (num, den))) {
                right = Some((num, den));
            }
        }
        let (Some((ln, ld)), Some((rn, rd))) = (left, right) else {
            continue;
        };
        let x0 = ceil_div(ln - 128 * ld, 256 * ld).max(i128::from(visible.x0));
        let x1 = ceil_div(rn - 128 * rd, 256 * rd).min(i128::from(visible.x1));
        if x0 < x1 {
            paint(y as i32, x0 as i32, x1 as i32);
        }
    }
    rows
}
