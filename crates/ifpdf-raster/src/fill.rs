//! Fill (§4): the row range from the clip (§4.2), row records (§4.3), a zero-height path (§4.4),
//! sorting and the fill rule (§4.5), painting row by row or in chains with trapezoids (§4.6). The
//! coverage rule is 'any part of the pixel' by §4 or 'centre' (brief R6, R16).
//!
//! Everything that grows with the data is counted before allocation (brief R11): edges — at
//! flattening ([`crate::outline`]), row records — here, before they are built.

use crate::flatten::{self, FPoint};
use crate::guard::Frame;
use crate::limits::{Error, Limits, Need, Work, check, check_need, reserve};
#[cfg(test)]
use crate::outline::outline;
use crate::outline::{FBox, Method, Outline, Plan, Stored, plan, wide, write};
use crate::path::{Item, Path};
use crate::region::{Area, Builder, PixelRect, Runs};

/// The fill rule (§4.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rule {
    /// Non-zero: `f`, `W`.
    NonZero,
    /// Even-odd: `f*`, `W*`.
    EvenOdd,
}

/// The coverage rule (brief R6, R16).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Coverage {
    /// 'Any part of the pixel' — the gs fill in PDF by §4.
    AnyPart,
    /// The pixel centre — the gs fill with adjustment 0 (`research/25` §20): an outline glyph
    /// outside the cache and the text clip. Edge points are at row centres (§20.5); per row a pixel
    /// is painted when L < x_c ≤ R (§20.6), by trapezoids when X_L ≤ x_c < X_R (§20.7).
    Center,
}

/// A variant of painting an object (measurement S1-20, step 5v, `measurements.md` 'Coverage under
/// transparency'): gs paints an object in a transparent state differently from an opaque one. The
/// caller knows the state and chooses; without transparency — [`Variant::Opaque`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Variant {
    /// As without transparency: the area by §4.1 (trapezoids, except a path with curves at flatness
    /// < 1), a thin line by `research/22` §4.2.
    #[default]
    Opaque,
    /// Under transparency: the area per row (§4.6) for any path; a thin line without extra pixels
    /// at the ends, the body — pixel ⌈X⌉ − 1 (without the 1/256 shift).
    Transparent,
}

/// A path fill: rule, coverage, tolerance, clip, guard box, limits.
#[derive(Clone, Copy, Debug)]
pub struct Fill<'a> {
    pub rule: Rule,
    pub coverage: Coverage,
    /// The painting variant ([`Variant`]).
    pub variant: Variant,
    /// The flatness of the graphics state before the common clamp (§3.1).
    pub flatness: f64,
    /// The clip at the moment of painting together with the default clip (§1.6, §5.4).
    pub clip: &'a Area,
    pub frame: &'a Frame,
    pub limits: &'a Limits,
}

/// The pixels of a path fill inside the clip (§4, §5.4) and the work.
///
/// Path curves with up to 50 subpaths are flattened by exact sampling, with more than 50 by
/// bisection (§3.3). The painting variant is per row if the path has curves and the flatness after
/// the clamp is less than 1, or the object is under transparency ([`Variant::Transparent`]),
/// otherwise chains with trapezoids (§4.1).
pub fn fill(path: &Path, fill: &Fill<'_>) -> Result<(Runs, Work), Error> {
    fill_keep(path, fill, None, None, None).map(|(runs, work, _)| (runs, work))
}

/// A row window: the device rows [a, z) whose pixels a fill builds; `None`: every row (brief
/// S1-215 P2, `design.md`, 'The raster rule').
pub type Rows = Option<(i32, i32)>;

/// S1-238 (S): the window of a stroke: the device rows [y0, y1) and columns [x0, x1) it holds;
/// `None`: the whole stroke. A fill takes its rows alone ([`Rows`]).
pub type Held = Option<((i32, i32), (i32, i32))>;

/// What a row window left out of a fill or a stroke's fills ([`fill_rows`], brief S1-215 P2,
/// `design.md`, 'The raster rule', item 5), and what a window must reach to leave the same out of
/// a stroke (S1-238 (S)).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RowCut {
    /// A fill range held a row outside the window: only the rows it needs were built; or a piece
    /// or a thin segment of a stroke was left out, or a thin segment's list cut.
    pub cut: bool,
    /// The union of the uncut fill ranges [b, end) and of the rows of a stroke's thin segments,
    /// device rows; `None`: there was none.
    pub rows: Option<(i32, i32)>,
    /// The reach of a stroke's pieces and thin segments; `None`: there was none.
    pub reach: Option<Reach>,
}

/// S1-238 (S): the box of a stroke's piece or thin segment in device pixels, outside which it
/// paints nothing, or what stands for several boxes: the greatest first side and the least end on
/// each axis, so a window meets every one of them exactly where it meets this one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reach {
    /// The first row and the end.
    pub rows: (i32, i32),
    /// The first column and the end.
    pub cols: (i32, i32),
}

impl Reach {
    /// The box of the `fixed` box `[x0, y0, x1, y1]`, widened as [`reach_rows`] and [`reach_cols`]
    /// widen a path's.
    pub(crate) fn of(f: [i64; 4]) -> Reach {
        let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let pad = i64::from(WIDEN);
        let side = |a: i64, z: i64| (clamp((a >> 8) - pad), clamp((z >> 8) + pad + 1));
        let [x0, y0, x1, y1] = f;
        Reach {
            rows: side(y0, y1),
            cols: side(x0, x1),
        }
    }

    /// A window of the rows `rows` and the columns `cols` meets the box, or every one of those it
    /// stands for.
    pub fn met(&self, rows: (i32, i32), cols: (i32, i32)) -> bool {
        let meets = |a: (i32, i32), w: (i32, i32)| a.0 < w.1 && a.1 > w.0;
        meets(self.rows, rows) && meets(self.cols, cols)
    }

    /// What stands for the boxes of both.
    fn and(self, other: Reach) -> Reach {
        let both = |a: (i32, i32), b: (i32, i32)| (a.0.max(b.0), a.1.min(b.1));
        Reach {
            rows: both(self.rows, other.rows),
            cols: both(self.cols, other.cols),
        }
    }
}

/// What the choices of a fill read of a whole stroke where its common path holds the pieces that
/// meet the window alone (S1-238 (S)): each choice moves pixels of the pieces left.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Whole {
    /// The subpaths of every piece.
    pub(crate) subpaths: usize,
    /// The rows of their points in `fixed`, `None` without a point.
    pub(crate) rows: Option<(i64, i64)>,
}

impl Whole {
    /// With a piece of `subpaths` subpaths over the rows `rows`.
    pub(crate) fn add(&mut self, subpaths: usize, (y0, y1): (i64, i64)) {
        self.subpaths = self.subpaths.saturating_add(subpaths);
        self.rows = Some(self.rows.map_or((y0, y1), |(a, z)| (a.min(y0), z.max(y1))));
    }

    /// Every point lies on one row.
    fn flat(&self) -> bool {
        self.rows.is_none_or(|(a, z)| a == z)
    }
}

impl RowCut {
    /// The facts of one more fill.
    pub fn add(&mut self, other: RowCut) {
        self.cut |= other.cut;
        self.rows = match (self.rows, other.rows) {
            (Some((a, z)), Some((b, e))) => Some((a.min(b), z.max(e))),
            (a, b) => a.or(b),
        };
        self.reach = match (self.reach, other.reach) {
            (Some(a), Some(b)) => Some(a.and(b)),
            (a, b) => a.or(b),
        };
    }

    /// S1-215 P4 (A): the uncut runs' nonemptiness from the runs `runs` a row call built and its
    /// facts: `Some(true)` where they hold a span, `Some(false)` where no range was cut (they are
    /// the uncut runs), `None` where only a search tells ([`fill_search`]).
    pub fn nonempty(&self, runs: &Runs) -> Option<bool> {
        if !runs.is_empty() {
            Some(true)
        } else if self.cut {
            None
        } else {
            Some(false)
        }
    }

    /// The uncut range [b, end) against the window `rows`.
    pub(crate) fn of(b: i64, end: i64, rows: Rows) -> RowCut {
        if end <= b {
            return RowCut::default();
        }
        let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        RowCut {
            cut: rows.is_some_and(|(a, z)| b < i64::from(a) || end > i64::from(z)),
            rows: Some((clamp(b), clamp(end))),
            reach: None,
        }
    }
}

/// [`fill`] building only the rows of the window `rows`: each built row equals the uncut fill's
/// row (principle 5), rows outside it are empty; the range, the walker's rounding at its edges and
/// the chains' trapezoids keep their uncut inputs (brief S1-215 P2). Records, memory and the
/// limits follow the built rows.
pub fn fill_rows(path: &Path, fill: &Fill<'_>, rows: Rows) -> Result<(Runs, Work, RowCut), Error> {
    fill_keep(path, fill, None, rows, None)
}

/// [`fill_rows`] of the common path of a stroke under transparency: `path` holds the pieces that
/// meet the window, `whole` the facts of all of them.
pub(crate) fn fill_common(
    path: &Path,
    fill: &Fill<'_>,
    rows: Rows,
    whole: Whole,
) -> Result<(Runs, Work, RowCut), Error> {
    fill_keep(path, fill, None, rows, Some(whole))
}

/// The pixels a drawing may touch beyond its points on each side: rounding, snapping and stroke
/// adjustment ([`reach_rows`], [`Reach`]).
const WIDEN: i32 = 2;

/// S1-215 P4 (C): the device rows `[y0, y1)` outside which a drawing of `path` paints nothing
/// (the prepared page's box of a drawing): the rows of its points (a curve lies in the hull of its
/// control points) or of its lone point, widened on each side by `reach` pixels (a stroke's) and
/// by [`WIDEN`] more for rounding, snapping and stroke adjustment. `None` for a path with no point or
/// beyond the fixed range, or a `reach` not finite: such a drawing has no box.
pub fn reach_rows(path: &Path, reach: f64) -> Option<(i32, i32)> {
    reach_axis(path, reach, |p| p.1)
}

/// S1-232 (C): the device columns `[x0, x1)` outside which a drawing of `path` paints nothing:
/// [`reach_rows`] on the column side (the columns of its points or of its lone point, widened on
/// each side by `reach` and 2 pixels); `None` where [`reach_rows`] is.
pub fn reach_cols(path: &Path, reach: f64) -> Option<(i32, i32)> {
    reach_axis(path, reach, |p| p.0)
}

/// [`reach_rows`] and [`reach_cols`] on the axis `axis` of a point.
fn reach_axis(path: &Path, reach: f64, axis: fn((f64, f64)) -> f64) -> Option<(i32, i32)> {
    if path.beyond_fixed() || !reach.is_finite() || reach < 0.0 {
        return None;
    }
    let mut vs = path
        .subpaths
        .iter()
        .flat_map(|sub| {
            std::iter::once(axis(sub.start)).chain(sub.items.iter().flat_map(|item| match *item {
                Item::Line(p) => [axis(p), axis(p), axis(p)],
                Item::Curve(a, b, c) => [axis(a), axis(b), axis(c)],
            }))
        })
        .chain(path.lone_point().map(axis));
    let first = vs.next()?;
    let (lo, hi) = vs.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let pad = reach + f64::from(WIDEN);
    let (v0, v1) = ((lo - pad).floor(), (hi + pad).floor() + 1.0);
    (v0.is_finite() && v1.is_finite()).then_some((v0 as i32, v1 as i32))
}

/// S1-215 P4 (A): whether the uncut [`fill`] of `path` holds a span, for a fill whose row call
/// with the window `rows` ([`fill_rows`]) built none. The range rows outside the window are
/// searched from the range's top row down in rounds of 64 rows, doubled each round; each round is
/// built as a window of its rows (each row equals the uncut fill's row, through the clip), and the
/// search stops at the first round with a span. Its start does not depend on the window, so a
/// window that misses the range gives the same rounds and work. The work: the rounds' records
/// summed, edges and memory as maxima.
pub fn fill_search(path: &Path, fill: &Fill<'_>, rows: Rows) -> Result<(bool, Work), Error> {
    let method = if path.subpaths_len() <= 50 {
        Method::Exact
    } else {
        Method::Bisect
    };
    let plan = plan(path, method, fill.flatness, fill.frame, fill.limits);
    if !plan
        .source
        .is_some_and(|source| reaches(&source, fill.clip))
    {
        return Ok((false, Work::default()));
    }
    let need = plan_need(path, &plan, fill)?;
    let outline = write(path, &plan, method, fill.flatness, fill.frame)?;
    let rect = if fill.variant == Variant::Transparent {
        rectangle(&outline)
    } else {
        None
    };
    let paint = if fill.variant == Variant::Transparent
        || (path.is_curved() && flatten::clamped(fill.flatness) < 1.0)
    {
        Paint::Rows
    } else {
        Paint::Chains
    };
    let (found, mut work) = search_outline(&outline, rect.as_ref(), fill, paint, rows)?;
    // A search's need is unread today (no shortcut replays a search); kept so it never reads as
    // 0, below the least room.
    work.need = work.need.max(need);
    Ok((found, work))
}

/// The plan's comparisons with the limits of `fill` (the edges of [`Plan::check`], the points as
/// work, the plan's memory) and their need (brief S1-232, step 1).
fn plan_need(path: &Path, plan: &Plan, fill: &Fill<'_>) -> Result<Need, Error> {
    let mut need = Need::default();
    plan.check()?;
    check_need("work", plan.points, fill.limits.work, &mut need.work)?;
    check_need(
        "memory",
        plan.memory(path.subpaths_len()),
        fill.limits.memory,
        &mut need.memory,
    )?;
    Ok(need)
}

/// [`fill_search`] of the outline `o` (`rect`: its rectangle under transparency) painted by
/// `paint`.
pub(crate) fn search_outline(
    o: &Outline,
    rect: Option<&FBox>,
    fill: &Fill<'_>,
    paint: Paint,
    rows: Rows,
) -> Result<(bool, Work), Error> {
    let round = |window: (i32, i32)| match rect {
        Some(r) => rect_pixels(o, r, fill, Some(window)),
        None => pixels_keep(o, fill, paint, None, Some(window), true),
    };
    // An empty window builds no row and gives the range; its work is not counted, its
    // comparisons' need is.
    let (_, probe_work, probe) = round((i32::MIN, i32::MIN))?;
    let mut total = Work {
        need: probe_work.need,
        ..Work::default()
    };
    let Some((b, end)) = probe.rows else {
        return Ok((false, total));
    };
    let (b, end) = (i64::from(b), i64::from(end));
    let (s0, s1) = rows.map_or((b, b), |(a, z)| {
        (i64::from(a).max(b), i64::from(z).min(end))
    });
    let (mut lo, mut m) = (b, 64i64);
    while lo < end {
        if s0 < s1 && (s0..s1).contains(&lo) {
            lo = s1;
            continue;
        }
        let stop = if s0 < s1 && lo < s0 { s0 } else { end };
        let hi = lo.saturating_add(m).min(stop);
        let (runs, work, _) = round((lo as i32, hi as i32))?;
        total.edges = total.edges.max(work.edges);
        total.records = total.records.saturating_add(work.records);
        total.memory = total.memory.max(work.memory);
        total.need = total.need.max(work.need);
        if !runs.is_empty() {
            return Ok((true, total));
        }
        lo = hi;
        m = m.saturating_mul(2);
    }
    Ok((false, total))
}

/// The pixels of double painting ([`fill_twice`]): `(row, column)`.
pub type Twice = Vec<(i32, i32)>;

/// [`fill`] and the pixels that the per-row variant paints more than once (`research/27` §17.2 item
/// 3, §17.3; brief S1-39, R4 — for the gs mode): `(row, column)` once for each extra hit of a row
/// segment (a triple one — two entries), in ascending order, only inside the clip. Outside the
/// per-row variant the list is empty. The pixels and the work are as in [`fill`]; the list memory
/// is no more than the number of row segments.
pub fn fill_twice(path: &Path, fill: &Fill<'_>) -> Result<(Runs, Work, Twice), Error> {
    fill_twice_rows(path, fill, None).map(|(runs, work, twice, _)| (runs, work, twice))
}

/// [`fill_twice`] building only the rows of the window `rows` ([`fill_rows`]): the list holds
/// the pixels of the built rows.
pub fn fill_twice_rows(
    path: &Path,
    fill: &Fill<'_>,
    rows: Rows,
) -> Result<(Runs, Work, Twice, RowCut), Error> {
    let mut twice = Vec::new();
    let (runs, work, cut) = fill_keep(path, fill, Some(&mut twice), rows, None)?;
    Ok((runs, work, twice, cut))
}

/// [`fill`]; `keep` — where to hand the pixels of the double painting ([`fill_twice`]); `rows` —
/// the window ([`fill_rows`]); `whole` — the facts the choices read in place of the path's own
/// ([`fill_common`]).
fn fill_keep(
    path: &Path,
    fill: &Fill<'_>,
    keep: Option<&mut Vec<(i32, i32)>>,
    rows: Rows,
    whole: Option<Whole>,
) -> Result<(Runs, Work, RowCut), Error> {
    let subpaths = whole.map_or(path.subpaths_len(), |whole| whole.subpaths);
    let method = if subpaths <= 50 {
        Method::Exact
    } else {
        Method::Bisect
    };
    let plan = plan(path, method, fill.flatness, fill.frame, fill.limits);
    // §4.2 item 2 — before the edge limit, point recording and flattening: a path that does not
    // touch the clip is not worth the work and gives no refusal.
    if !plan
        .source
        .is_some_and(|source| reaches(&source, fill.clip))
    {
        return Ok((Runs::default(), Work::default(), RowCut::default()));
    }
    let need = plan_need(path, &plan, fill)?;
    let outline = write(path, &plan, method, fill.flatness, fill.frame)?;
    let with_plan = |(runs, mut work, cut): (Runs, Work, RowCut)| {
        work.need = work.need.max(need);
        (runs, work, cut)
    };
    if fill.variant == Variant::Transparent
        && whole.is_none_or(|whole| whole.subpaths == 1)
        && let Some(rect) = rectangle(&outline)
    {
        return rect_pixels(&outline, &rect, fill, rows).map(with_plan);
    }
    let paint = if fill.variant == Variant::Transparent
        || (path.is_curved() && flatten::clamped(fill.flatness) < 1.0)
    {
        Paint::Rows
    } else {
        Paint::Chains
    };
    let flat = whole.is_none_or(|whole| whole.flat());
    pixels_keep(&outline, fill, paint, keep, rows, flat).map(with_plan)
}

/// A path under transparency is a rectangle (`research/27` §17.2 item 1): one subpath of four
/// points with sides along the axes and a non-zero area (repeated points are skipped); its bounding
/// box in `fixed`.
fn rectangle(o: &Outline) -> Option<FBox> {
    if o.ends.len() != 1 {
        return None;
    }
    let mut pts: Vec<FPoint> = Vec::with_capacity(5);
    for &p in &o.points {
        let p = wide(p);
        if pts.last() != Some(&p) {
            if pts.len() == 5 {
                return None;
            }
            pts.push(p);
        }
    }
    if pts.len() == 5 && pts.first() == pts.last() {
        pts.pop();
    }
    let [a, b, c, d] = pts[..] else {
        return None;
    };
    // The sides alternate vertical and horizontal (or the reverse), with no zero ones.
    let side = |a: FPoint, b: FPoint| match (a.0 == b.0, a.1 == b.1) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        _ => None,
    };
    let first = side(a, b)?;
    for (i, (p, q)) in [(b, c), (c, d), (d, a)].into_iter().enumerate() {
        if side(p, q)? != (first + i + 1) % 2 {
            return None;
        }
    }
    let (xs, ys) = (pts.iter().map(|p| p.0), pts.iter().map(|p| p.1));
    Some(FBox {
        x0: xs.clone().min()?,
        y0: ys.clone().min()?,
        x1: xs.max()?,
        y1: ys.max()?,
    })
}

/// Pixels of a rectangle under transparency: 'any part' — [⌊x₀⌋, ⌈x₁⌉) × [⌊y₀⌋, ⌈y₁⌉); by centre —
/// the centre in [x₀, x₁) × [y₀, y₁) (`research/27` §17.2 item 1, §17.4 item 4). Rows are built
/// only inside the outer clip box and the window `rows`, memory — under the `memory` limit before
/// allocation.
fn rect_pixels(
    o: &Outline,
    r: &FBox,
    fill: &Fill<'_>,
    rows: Rows,
) -> Result<(Runs, Work, RowCut), Error> {
    let (x0, y0, x1, y1) = match fill.coverage {
        Coverage::AnyPart => (
            r.x0.div_euclid(256),
            r.y0.div_euclid(256),
            ceil256(r.x1),
            ceil256(r.y1),
        ),
        Coverage::Center => (
            ceil256(r.x0 - 128),
            ceil256(r.y0 - 128),
            ceil256(r.x1 - 128),
            ceil256(r.y1 - 128),
        ),
    };
    let outer = fill.clip.outer();
    let rect = PixelRect {
        x0: x0.max(i64::from(outer.x0)).min(i64::from(outer.x1)) as i32,
        y0: y0.max(i64::from(outer.y0)).min(i64::from(outer.y1)) as i32,
        x1: x1.min(i64::from(outer.x1)).max(i64::from(outer.x0)) as i32,
        y1: y1.min(i64::from(outer.y1)).max(i64::from(outer.y0)) as i32,
    };
    let mut work = Work {
        edges: o.edges(),
        records: 0,
        memory: o.memory(),
        double: 0,
        need: Need::default(),
    };
    if rect.is_empty() {
        return Ok((Runs::default(), work, RowCut::default()));
    }
    let cut = RowCut::of(i64::from(rect.y0), i64::from(rect.y1), rows);
    let rect = match rows {
        Some((a, z)) => PixelRect {
            y0: rect.y0.max(a),
            y1: rect.y1.min(z),
            ..rect
        },
        None => rect,
    };
    if rect.is_empty() {
        return Ok((Runs::default(), work, cut));
    }
    // A set row is a start (4 bytes) and a span (8 bytes).
    let rows = u64::from(rect.y1.abs_diff(rect.y0));
    let need = work
        .memory
        .saturating_add(rows.saturating_add(1).saturating_mul(12));
    check_need("memory", need, fill.limits.memory, &mut work.need.memory)?;
    let built = Runs::from_rect(&rect);
    let runs = fill.clip.cut(&built);
    work.memory = work
        .memory
        .saturating_add(built.memory())
        .saturating_add(runs.memory());
    Ok((runs, work, cut))
}

/// The painting variant (§4.1, §4.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Paint {
    /// Each row — with its own spans.
    Rows,
    /// Chains of rows, inner rows — as trapezoids.
    Chains,
}

/// Pixels of the flattened path inside the clip `fill.clip`.
pub(crate) fn pixels(o: &Outline, fill: &Fill<'_>, paint: Paint) -> Result<(Runs, Work), Error> {
    pixels_keep(o, fill, paint, None, None, true).map(|(runs, work, _)| (runs, work))
}

/// [`pixels`]; `keep` — pixels of the double painting ([`fill_twice`]); `rows` — the window
/// ([`fill_rows`]); `flat` — a path of zero height is drawn as one ([`Whole`]).
fn pixels_keep(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    keep: Option<&mut Vec<(i32, i32)>>,
    rows: Rows,
    flat: bool,
) -> Result<(Runs, Work, RowCut), Error> {
    let mut work = Work {
        edges: o.edges(),
        records: 0,
        memory: o.memory(),
        double: 0,
        need: Need::default(),
    };
    // An edge number is 32 bits; the limit lets through no more than 2³² − 1 edges.
    check("edges", o.edges() as u64, u64::from(u32::MAX))?;
    let mut cut = RowCut::default();
    let runs = match fill.coverage {
        Coverage::AnyPart => any_part(o, fill, paint, &mut work, keep, (rows, &mut cut), flat)?,
        Coverage::Center => center(o, fill, paint, &mut work, (rows, &mut cut))?,
    };
    let runs = fill.clip.cut(&runs);
    work.memory = work.memory.saturating_add(runs.memory());
    Ok((runs, work, cut))
}

/// The outer clip box in `fixed`.
fn fixed_box(rect: &PixelRect) -> FBox {
    FBox {
        x0: i64::from(rect.x0) * 256,
        y0: i64::from(rect.y0) * 256,
        x1: i64::from(rect.x1) * 256,
        y1: i64::from(rect.y1) * 256,
    }
}

/// §4.2 item 2: the box of the source path `source` intersects the outer clip box by at least
/// 'minus one pixel' (a half-pixel margin on each side); otherwise nothing is drawn. A box inside
/// the inner clip box always intersects it.
pub(crate) fn reaches(source: &FBox, clip: &Area) -> bool {
    let clip = fixed_box(&clip.outer());
    let (x0, x1) = (source.x0.max(clip.x0), source.x1.min(clip.x1));
    let (y0, y1) = (source.y0.max(clip.y0), source.y1.min(clip.y1));
    x0 - 128 < x1 + 128 && y0 - 128 < y1 + 128
}

/// ⌈v/256⌉.
fn ceil256(v: i64) -> i64 {
    -(-v).div_euclid(256)
}

/// A row span [L, R] in `fixed` paints the columns ⌊L/256⌋ … ⌈R/256⌉ − 1 (§4.6).
fn columns(l: i32, r: i32) -> (i64, i64) {
    (i64::from(l).div_euclid(256), ceil256(i64::from(r)))
}

/// The rows of the fill range [b, end) (§4.2).
#[derive(Clone, Copy, Debug)]
struct Range {
    b: i64,
    end: i64,
}

impl Range {
    fn contains(&self, row: i32) -> bool {
        (self.b..self.end).contains(&i64::from(row))
    }
}

/// A row record (§4.3): L ≤ R in `fixed`, the direction (+1 down, −1 up, 0 none), the numbers of
/// the edges that gave L and R.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rec {
    row: i32,
    l: i32,
    r: i32,
    nl: u32,
    nr: u32,
    dir: i8,
}

/// A row span after the fill rule and merging (§4.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Span {
    row: i32,
    l: i32,
    r: i32,
    nl: u32,
    nr: u32,
}

fn any_part(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    work: &mut Work,
    keep: Option<&mut Vec<(i32, i32)>>,
    (rows, cut): (Rows, &mut RowCut),
    flat: bool,
) -> Result<Runs, Error> {
    let (Some(bounds), Some(source)) = (o.bounds(), o.source) else {
        return Ok(Runs::default());
    };
    let clip = fixed_box(&fill.clip.outer());
    if flat && bounds.y0 == bounds.y1 {
        return zero_height(o, &bounds, &clip, work, (rows, cut));
    }
    // §4.2 item 2: the box of the source path inside the inner clip box — the clip does not affect
    // the range; otherwise the intersection with the outer box.
    let inner = fill.clip.inner().map(|rect| fixed_box(&rect));
    let inside = inner.is_some_and(|r| {
        source.x0 >= r.x0 && source.x1 <= r.x1 && source.y0 >= r.y0 && source.y1 <= r.y1
    });
    let (top, bottom) = if inside {
        (bounds.y0, bounds.y1)
    } else {
        if !reaches(&source, fill.clip) {
            return Ok(Runs::default());
        }
        (bounds.y0.max(clip.y0), bounds.y1.min(clip.y1))
    };
    // §4.2 item 3.
    let b = top.div_euclid(256);
    let n = bottom.div_euclid(256) + 1 - b;
    if n <= 0 {
        return Ok(Runs::default());
    }
    let range = Range { b, end: b + n };
    // S1-215 P2: the window W filters rows; the range stays uncut.
    *cut = RowCut::of(range.b, range.end, rows);
    let (w0, w1) = held(&range, rows);
    if w0 >= w1 {
        return Ok(Runs::default());
    }
    let mut spans = row_spans(o, fill, &range, (w0, w1), work)?;
    if paint == Paint::Chains {
        // The chains that W cuts are closed by rows above and below it ('The raster rule', item 3).
        let (mut n0, mut n1, mut m) = (w0, w1, 64i64);
        while n0 > range.b && chain_reaches(&spans, w0, n0) {
            let lo = grow(n0 - m, (n0, n1), &range).max(range.b);
            let mut more = row_spans(o, fill, &range, (lo, n0), work)?;
            more.append(&mut spans);
            spans = more;
            n0 = lo;
            m = m.saturating_mul(2);
        }
        m = 64;
        while n1 < range.end && chain_reaches(&spans, w1 - 1, n1 - 1) {
            let hi = grow(n1 + m, (n0, n1), &range).min(range.end);
            let more = row_spans(o, fill, &range, (n1, hi), work)?;
            spans.extend(more);
            n1 = hi;
            m = m.saturating_mul(2);
        }
    }
    let mut out = Builder::new(w0 as i32);
    match paint {
        Paint::Rows => {
            // The row spans after merging (§4.5) do not overlap: neighbours share at most one
            // column, so `twice` is no longer than the number of spans.
            let mut twice = Vec::new();
            paint_rows(&spans, &mut out, &mut twice);
            let cut = fill.clip.cut(&Runs::from_pixels(&mut twice));
            work.double = cut.count();
            // gs mode (brief S1-39, R4): `twice` is already ascending (`from_pixels`), with
            // repeats; the pixels inside the clip remain. The spans of the row `cut` are ascending
            // too: a merge pass, linear (diff review of part 2, Zh1).
            if let Some(keep) = keep {
                let (mut row, mut spans, mut j) = (None, &[][..], 0);
                for &(r, c) in &twice {
                    let (Ok(r), Ok(c)) = (i32::try_from(r), i32::try_from(c)) else {
                        continue;
                    };
                    if row != Some(r) {
                        (row, spans, j) = (Some(r), cut.row(r), 0);
                    }
                    while spans.get(j).is_some_and(|&[_, b]| b <= c) {
                        j += 1;
                    }
                    if spans.get(j).is_some_and(|&[a, _]| a <= c) {
                        keep.push((r, c));
                    }
                }
            }
        }
        Paint::Chains => paint_chains(&spans, &mut out, (w0, w1))?,
    }
    Ok(out.finish())
}

/// The rows of the range that the window `rows` holds, [w0, w1); the whole range without one.
fn held(range: &Range, rows: Rows) -> (i64, i64) {
    match rows {
        Some((a, z)) => (
            i64::from(a).max(range.b),
            i64::from(z).min(range.end).max(range.b),
        ),
        None => (range.b, range.end),
    }
}

/// A closure round's far row `to` for the need set [n0, n1): once N would pass half of the range,
/// the rest of that side in one step (`design.md`, 'The raster rule', item 3).
fn grow(to: i64, (n0, n1): (i64, i64), range: &Range) -> i64 {
    let width = n1.max(to) - n0.min(to);
    if width.saturating_mul(2) > range.end - range.b {
        if to < n0 { range.b } else { range.end }
    } else {
        to
    }
}

/// The spans of the rows [lo, hi) of the range (§4.3–§4.5): the walk of every edge writes records
/// only in these rows; records and memory are charged to `work` before allocation (R11).
fn row_spans(
    o: &Outline,
    fill: &Fill<'_>,
    range: &Range,
    (lo, hi): (i64, i64),
    work: &mut Work,
) -> Result<Vec<Span>, Error> {
    // R11: records — before building; a record is a 32-bit index.
    let need = count_records(o, (lo, hi));
    let total = work.records.saturating_add(need);
    work.records = total;
    check(
        "records",
        total,
        fill.limits.records.min(u64::from(u32::MAX)),
    )?;
    check_need("work", work.total(), fill.limits.work, &mut work.need.work)?;
    // Records, spans, chain rows and the result: the result has no more spans than records.
    let per_record = (size_of::<Rec>() + size_of::<Span>() + size_of::<&[Span]>()) as u64;
    let output = need
        .saturating_mul(8)
        .saturating_add(((hi - lo) as u64).saturating_mul(4));
    check_need(
        "memory",
        work.memory
            .saturating_add(need.saturating_mul(per_record))
            .saturating_add(output),
        fill.limits.memory,
        &mut work.need.memory,
    )?;
    let mut records = Vec::new();
    reserve(&mut records, need as usize)?;
    let mut spans = Vec::new();
    reserve(&mut spans, need as usize)?;
    work.memory = work.memory.saturating_add(need.saturating_mul(per_record));
    walk(o, range, (lo, hi), &mut records);
    order(&mut records, &mut spans, (lo, hi))?;
    apply_rule(&records, fill.rule, &mut spans);
    Ok(spans)
}

/// Puts the records in the order the fill rule reads them (§4.5): by row, then L, R, the number of
/// the edge of L with the direction, the number of the edge of R. The walk writes no record
/// without a direction, so records equal in the whole key are equal in every field, and any way
/// to the order gives one sequence.
fn order(records: &mut [Rec], spans: &mut Vec<Span>, rows: (i64, i64)) -> Result<(), Error> {
    if !by_rows(records, spans, rows)? {
        records.sort_unstable_by_key(|r| {
            (
                r.row,
                r.l,
                r.r,
                2 * u64::from(r.nl) + u64::from(r.dir < 0),
                r.nr,
            )
        });
    }
    Ok(())
}

/// [`by_rows`] takes a list of at least so many records: a shorter one is sorted in the time the
/// table of rows costs (the four thresholds are measured, `docs/tasks/S1-237/measurements.md`).
const BY_ROWS_RECORDS: usize = 48;
/// [`by_rows`] takes a list of at least so many rows: over two rows the distribution gains nothing.
const BY_ROWS_ROWS: usize = 3;
/// [`by_rows`] takes a list with at most so many rows a record: the table is read whole.
const BY_ROWS_SPARSE: usize = 2;
/// [`by_rows`] takes a list whose fullest row holds at most this part of the records: past it the
/// comparing in that row is nearly all there was.
const BY_ROWS_SHARE: usize = 2;

/// [`order`] by distribution: the records are counted by row in [lo, hi) and moved to the places
/// of their rows, so only the records of one row are compared. `false` — the list is untouched: by
/// its shape it gains nothing.
///
/// Nothing is charged for it (R11). The table takes 4 bytes a row: they are in the `output` of
/// [`row_spans`], and the result is not built yet. The records move through the room of `spans`,
/// reserved for `need` spans, no fewer than the records, and empty until the fill rule.
fn by_rows(
    records: &mut [Rec],
    spans: &mut Vec<Span>,
    (lo, hi): (i64, i64),
) -> Result<bool, Error> {
    let n = records.len();
    let rows = usize::try_from(hi - lo).unwrap_or(0);
    if n < BY_ROWS_RECORDS || rows < BY_ROWS_ROWS || rows > n.saturating_mul(BY_ROWS_SPARSE) {
        return Ok(false);
    }
    let at = |row: i32| (i64::from(row) - lo) as usize;
    // First the count of each row, then the place of its next record: at most `n`, which the
    // `records` limit keeps in 32 bits. Neighbours of one row are counted together, so that one
    // row with nearly all the records costs little here before the whole sort.
    let mut places: Vec<u32> = Vec::new();
    reserve(&mut places, rows)?;
    places.resize(rows, 0);
    for run in records.chunk_by(|a, b| a.row == b.row) {
        let Some(count) = run.first().and_then(|rec| places.get_mut(at(rec.row))) else {
            return Ok(false);
        };
        *count += run.len() as u32;
    }
    let most = places.iter().max().map_or(0, |&m| m as usize);
    if most > n / BY_ROWS_SHARE {
        return Ok(false);
    }
    let mut start = 0;
    for place in &mut places {
        let count = *place;
        *place = start;
        start += count;
    }
    // The place tells the row, so `row` carries the direction.
    let empty = Span {
        row: 0,
        l: 0,
        r: 0,
        nl: 0,
        nr: 0,
    };
    spans.resize(n, empty);
    for rec in records.iter() {
        if let Some(place) = places.get_mut(at(rec.row)) {
            if let Some(to) = spans.get_mut(*place as usize) {
                *to = Span {
                    row: i32::from(rec.dir),
                    l: rec.l,
                    r: rec.r,
                    nl: rec.nl,
                    nr: rec.nr,
                };
            }
            *place += 1;
        }
    }
    // Every place is now the end of its row's records.
    let mut from = 0;
    for (row, &end) in (lo..).zip(&places) {
        let end = end as usize;
        if let (Some(of_row), Some(moved)) = (records.get_mut(from..end), spans.get(from..end)) {
            for (rec, s) in of_row.iter_mut().zip(moved) {
                *rec = Rec {
                    row: row as i32,
                    l: s.l,
                    r: s.r,
                    nl: s.nl,
                    nr: s.nr,
                    dir: s.row as i8,
                };
            }
            of_row.sort_unstable_by_key(|r| {
                (r.l, r.r, 2 * u64::from(r.nl) + u64::from(r.dir < 0), r.nr)
            });
        }
        from = end;
    }
    spans.clear();
    Ok(true)
}

/// The spans of the row `row` in `spans` (sorted by rows).
fn row_of(spans: &[Span], row: i64) -> &[Span] {
    let a = spans.partition_point(|s| i64::from(s.row) < row);
    let z = spans.partition_point(|s| i64::from(s.row) <= row);
    spans.get(a..z).unwrap_or_default()
}

/// The chain of the row `w` (§4.6) runs without a break through every row up to the row `edge` of
/// the built rows: its end beyond `edge` is unknown.
fn chain_reaches(spans: &[Span], w: i64, edge: i64) -> bool {
    let head = row_of(spans, w);
    if head.is_empty() {
        return false;
    }
    let step = if edge < w { -1 } else { 1 };
    let mut r = w;
    while r != edge {
        r += step;
        let next = row_of(spans, r);
        if next.is_empty() || !same_chain(head, next) {
            return false;
        }
    }
    true
}

/// §4.4: the whole flattened path on one y — each subpath paints in the row ⌊y/256⌋ the span
/// [x_min, x_max] of its points, even if y is on a row boundary; nothing outside the window `rows`.
fn zero_height(
    o: &Outline,
    bounds: &FBox,
    clip: &FBox,
    work: &mut Work,
    (rows, cut): (Rows, &mut RowCut),
) -> Result<Runs, Error> {
    let y = bounds.y0;
    if y < clip.y0 || y > clip.y1 || bounds.x1 < clip.x0 || bounds.x0 > clip.x1 {
        return Ok(Runs::default());
    }
    let row = y.div_euclid(256);
    *cut = RowCut::of(row, row + 1, rows);
    if cut.cut {
        return Ok(Runs::default());
    }
    let row = row as i32;
    let mut spans = Vec::new();
    reserve(&mut spans, o.ends.len())?;
    work.records = o.ends.len() as u64;
    for sub in o.subpaths() {
        let lo = sub.iter().map(|p| i64::from(p.0)).min();
        let hi = sub.iter().map(|p| i64::from(p.0)).max();
        if let (Some(lo), Some(hi)) = (lo, hi) {
            spans.push((lo.div_euclid(256), ceil256(hi)));
        }
    }
    let mut out = Builder::new(row);
    out.row(row, &mut spans);
    Ok(out.finish())
}

/// The edges of a subpath: segments between neighbouring points and the implicit closing.
fn edges(sub: &[Stored]) -> impl Iterator<Item = (FPoint, FPoint)> + '_ {
    let close = match (sub.last(), sub.first()) {
        (Some(&last), Some(&first)) => Some((last, first)),
        _ => None,
    };
    sub.windows(2)
        .filter_map(|w| match *w {
            [a, b] => Some((a, b)),
            _ => None,
        })
        .chain(close)
        .map(|(a, b)| (wide(a), wide(b)))
}

/// There are no more records than edge pieces (one piece per row the edge touches in the range, and
/// per horizontal) plus two per subpath (§4.3, the end of the subpath); the pieces are counted in
/// the rows [lo, hi) the walk writes.
fn count_records(o: &Outline, (lo, hi): (i64, i64)) -> u64 {
    let mut total = 0u64;
    for sub in o.subpaths() {
        total = total.saturating_add(2);
        for (s, e) in edges(sub) {
            let rows = if s.1 == e.1 {
                1
            } else {
                let from = s.1.min(e.1).div_euclid(256).max(lo);
                let to = s.1.max(e.1).div_euclid(256).min(hi);
                (to - from + 1).max(0) as u64
            };
            total = total.saturating_add(rows);
        }
    }
    total
}

/// Row records of all subpaths (§4.3). The edge number runs from 1 through the path order; a
/// subpath of m points has m edges: m − 1 segments and the implicit closing. Only the records of
/// the rows `need` are written (brief S1-215 P2); the walk itself reads the range alone.
fn walk(o: &Outline, range: &Range, need: (i64, i64), out: &mut Vec<Rec>) {
    let mut number: u32 = 0;
    for sub in o.subpaths() {
        let Some(&first) = sub.first() else {
            continue;
        };
        let mut w = Walker::new(*range, need, out, wide(first), number.wrapping_add(1));
        for (s, e) in edges(sub) {
            number = number.wrapping_add(1);
            w.edge(s, e, number);
        }
        w.finish();
    }
}

/// Walking a subpath: one open record, holding the first (§4.3).
struct Walker<'a> {
    range: Range,
    /// The rows [lo, hi) whose records are written.
    need: (i64, i64),
    out: &'a mut Vec<Rec>,
    cur: Option<Rec>,
    held: Option<Rec>,
    hold_next: bool,
    /// The subpath closed at least one record with a direction.
    closed_any: bool,
}

/// The record {x} in the row of the point; on a row boundary — empty.
fn point_record(p: FPoint, number: u32) -> Option<Rec> {
    (p.1.rem_euclid(256) != 0).then_some(Rec {
        row: p.1.div_euclid(256) as i32,
        l: p.0 as i32,
        r: p.0 as i32,
        nl: number,
        nr: number,
        dir: 0,
    })
}

impl<'a> Walker<'a> {
    fn new(
        range: Range,
        need: (i64, i64),
        out: &'a mut Vec<Rec>,
        first: FPoint,
        number: u32,
    ) -> Walker<'a> {
        Walker {
            range,
            need,
            out,
            cur: point_record(first, number),
            held: None,
            hold_next: true,
            closed_any: false,
        }
    }

    /// A row record outside the range or the needed rows is not written.
    fn emit(&mut self, rec: Rec) {
        let row = i64::from(rec.row);
        if self.range.contains(rec.row) && self.need.0 <= row && row < self.need.1 {
            self.out.push(rec);
        }
    }

    /// Close the open record: without a direction it is not emitted; the first emitted one is
    /// deferred (outside the range — it is lost, the holding ends anyway).
    fn close(&mut self) {
        let Some(rec) = self.cur.take() else {
            return;
        };
        if rec.dir == 0 {
            return;
        }
        self.closed_any = true;
        if self.hold_next {
            self.hold_next = false;
            if self.range.contains(rec.row) {
                self.held = Some(rec);
            }
        } else {
            self.emit(rec);
        }
    }

    /// A piece of the edge in the row `row` from the entry `entry` to the exit `exit`.
    fn piece(&mut self, row: i64, entry: i64, exit: i64, dir: i8, number: u32) {
        let row = row as i32;
        let (lo, hi) = (entry.min(exit) as i32, entry.max(exit) as i32);
        if let Some(rec) = &mut self.cur
            && rec.row == row
            && (dir == 0 || rec.dir == 0 || rec.dir == dir)
        {
            if lo < rec.l {
                rec.l = lo;
                rec.nl = number;
            }
            if hi > rec.r {
                rec.r = hi;
                rec.nr = number;
            }
            if dir != 0 {
                rec.dir = dir;
            }
            return;
        }
        // Another row or a change of direction: a new record from the entry point.
        self.close();
        self.cur = Some(Rec {
            row,
            l: lo,
            r: hi,
            nl: number,
            nr: number,
            dir,
        });
    }

    /// Edge S → E: clipping by the range, then the pieces (§4.3).
    fn edge(&mut self, s: FPoint, e: FPoint, number: u32) {
        let ((sx, sy), (ex, ey)) = (s, e);
        if sy == ey {
            // Horizontal: on a row boundary — skipped, otherwise a piece without a direction.
            if sx != ex && sy.rem_euclid(256) != 0 {
                self.piece(sy.div_euclid(256), sx, ex, 0, number);
            }
            return;
        }
        let down = ey > sy;
        let (rs, re) = (sy.div_euclid(256), ey.div_euclid(256));
        let Range { b, end } = self.range;
        let outside = if down {
            re < b || rs >= end
        } else {
            rs < b || re >= end
        };
        if outside {
            // The walk moves to E; the holding of the first record is cancelled.
            self.cur = point_record(e, number);
            self.hold_next = false;
            return;
        }
        // The new x at the range edge: t = trunc₀(((ex − sx)·d + trunc₀(h/2)) / h), h = ey − sy of
        // the segment a → z. If both ends are clipped, first the one on the upper edge (down — the
        // start, up — the end), from the original S and E; the second — from the already clipped
        // first.
        let cut = |a: FPoint, z: FPoint, d: i64| -> i64 {
            let h = i128::from(z.1 - a.1);
            ((i128::from(z.0 - a.0) * i128::from(d) + h / 2) / h) as i64
        };
        let start_cut = (down && rs < b) || (!down && rs >= end);
        let end_cut = (down && re > end) || (!down && re < b);
        let cut_start = |z: FPoint| {
            let yk = if down { 256 * b } else { 256 * end };
            (sx + cut(s, z, yk - sy), yk)
        };
        let cut_end = |a: FPoint| {
            let yk = if down { 256 * end } else { 256 * b };
            (ex - cut(a, e, ey - yk), yk)
        };
        let (mut start, mut stop) = (s, e);
        if down {
            if start_cut {
                start = cut_start(e);
            }
            if end_cut {
                stop = cut_end(start);
            }
        } else {
            if end_cut {
                stop = cut_end(s);
            }
            if start_cut {
                start = cut_start(stop);
            }
        }
        if start_cut {
            self.cur = None;
        }
        self.pieces(start, stop, number);
        if end_cut {
            self.cur = point_record(e, number);
        }
    }

    /// The pieces of the edge by rows with the x of the boundary crossings by §4.3.
    fn pieces(&mut self, s: FPoint, e: FPoint, number: u32) {
        let ((sx, sy), (ex, ey)) = (s, e);
        if sy == ey {
            if ey.rem_euclid(256) == 0 {
                self.close();
            }
            return;
        }
        let down = ey > sy;
        let dir: i8 = if down { 1 } else { -1 };
        let sigma = (ex - sx).signum();
        let mut dx = (ex - sx).abs();
        let mut dy = (ey - sy).abs();
        let p1 = if down {
            (-sy).rem_euclid(256)
        } else {
            sy.rem_euclid(256)
        };
        let p3 = if down {
            ey.rem_euclid(256)
        } else {
            (-ey).rem_euclid(256)
        };
        // The row of a piece leaving the boundary y along the edge.
        let row_after = |y: i64| {
            if down {
                y.div_euclid(256)
            } else {
                y.div_euclid(256) - 1
            }
        };
        if p1 > dy {
            // No boundary at all: the piece is in the row of S.
            self.piece(sy.div_euclid(256), sx, ex, dir, number);
            return;
        }
        let first = if down { sy + p1 } else { sy - p1 };
        let mut x0 = sx;
        if p1 > 0 {
            let a1 = (dx * p1 + dy / 2) / dy;
            x0 = sx + sigma * a1;
            self.piece(sy.div_euclid(256), sx, x0, dir, number);
            dx -= a1;
            dy -= p1;
            if dy == 0 {
                self.close();
                return;
            }
        }
        let a3 = (dx * p3 + dy / 2) / dy;
        dx -= a3;
        let n = (dy - p3) / 256;
        let (q, rho, e0) = if n > 0 {
            (dx / n, dx % n, n / 2)
        } else {
            (0, 0, 0)
        };
        let step = if down { 256 } else { -256 };
        let (mut prev, mut y) = (x0, first);
        for j in 1..=n {
            let carry = if j * rho > e0 {
                (j * rho - e0 + n - 1) / n
            } else {
                0
            };
            let xj = x0 + sigma * (q * j + carry);
            self.piece(row_after(y), prev, xj, dir, number);
            prev = xj;
            y += step;
        }
        if p3 > 0 {
            self.piece(row_after(y), prev, ex, dir, number);
        } else {
            // The edge ended on a boundary: the record is closed and empty.
            self.close();
        }
    }

    /// The end of a subpath: the deferred record, the last open one, a subpath with no output
    /// (§4.3).
    fn finish(mut self) {
        let cur = self.cur.take();
        if !self.closed_any {
            if let Some(c) = cur {
                self.emit(Rec { dir: 1, ..c });
                self.emit(Rec {
                    l: c.r,
                    nl: c.nr,
                    dir: -1,
                    ..c
                });
            }
            return;
        }
        match (self.held.take(), cur) {
            (Some(h), Some(c))
                if c.row == h.row && c.dir != 0 && (h.dir == c.dir || h.dir == 0) =>
            {
                let (l, nl) = if h.l < c.l { (h.l, h.nl) } else { (c.l, c.nl) };
                let (r, nr) = if h.r > c.r { (h.r, h.nr) } else { (c.r, c.nr) };
                self.emit(Rec { l, r, nl, nr, ..c });
            }
            (held, cur) => {
                let last = cur.map_or(0, |c| c.dir);
                if let Some(c) = cur
                    && c.dir != 0
                {
                    self.emit(c);
                }
                if let Some(h) = held {
                    let dir = if h.dir == 0 { last } else { h.dir };
                    if dir != 0 {
                        self.emit(Rec { dir, ..h });
                    }
                }
            }
        }
    }
}

/// The fill rule and merging by rows (§4.5); the records are sorted.
fn apply_rule(records: &[Rec], rule: Rule, out: &mut Vec<Span>) {
    for row in records.chunk_by(|a, b| a.row == b.row) {
        let mut i = 0;
        while let Some(first) = row.get(i) {
            let mut span = Span {
                row: first.row,
                l: first.l,
                r: first.r,
                nl: first.nl,
                nr: first.nr,
            };
            i += 1;
            let mut take = |rec: &Rec| {
                if rec.r > span.r {
                    span.r = rec.r;
                    span.nr = rec.nr;
                }
            };
            match rule {
                Rule::NonZero => {
                    let mut w = i32::from(first.dir);
                    while w != 0 {
                        let Some(rec) = row.get(i) else {
                            break;
                        };
                        take(rec);
                        w += i32::from(rec.dir);
                        i += 1;
                    }
                }
                Rule::EvenOdd => {
                    if let Some(rec) = row.get(i) {
                        take(rec);
                        i += 1;
                    }
                }
            }
            match out.last_mut() {
                Some(prev) if prev.row == span.row => {
                    if span.r < prev.r {
                        continue;
                    }
                    if span.l <= prev.r {
                        prev.r = span.r;
                        prev.nr = span.nr;
                        continue;
                    }
                    out.push(span);
                }
                _ => out.push(span),
            }
        }
    }
}

/// The row-by-row variant: each row with its own spans (§4.6). The spans of a row are painted one
/// by one — a pixel touched by two spans (a notch narrower than a pixel) is painted twice: it is in
/// `twice` as `(row, column)` (measurement of S1-20, step 5v: gs composes it twice).
fn paint_rows(spans: &[Span], out: &mut Builder, twice: &mut Vec<(i64, i64)>) {
    let mut buf = Vec::new();
    for row in spans.chunk_by(|a, b| a.row == b.row) {
        let mut end = i64::MIN;
        for s in row {
            let (a, z) = columns(s.l, s.r);
            if a < z {
                for c in a..z.min(end) {
                    twice.push((i64::from(s.row), c));
                }
                end = end.max(z);
            }
        }
        paint_row(row, &mut buf, out);
    }
}

fn paint_row(row: &[Span], buf: &mut Vec<(i64, i64)>, out: &mut Builder) {
    let Some(first) = row.first() else {
        return;
    };
    buf.extend(row.iter().map(|s| columns(s.l, s.r)));
    out.row(first.row, buf);
}

/// The rows of one chain: the same number of spans and the same pairs (#L, #R) at the same places.
fn same_chain(a: &[Span], b: &[Span]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.nl == y.nl && x.nr == y.nr)
}

/// The trapezoid variant (§4.6): the first and last rows of the chain — as row spans, the inner
/// ones — a trapezoid at each place by the centre rule. Only the rows [w0, w1) of `held` are
/// written.
fn paint_chains(spans: &[Span], out: &mut Builder, held: (i64, i64)) -> Result<(), Error> {
    let mut rows: Vec<&[Span]> = Vec::new();
    reserve(&mut rows, spans.len())?;
    rows.extend(spans.chunk_by(|a, b| a.row == b.row));
    let mut buf = Vec::new();
    let mut g = 0;
    while let Some(&first) = rows.get(g) {
        let mut h = g + 1;
        while let (Some(&prev), Some(&next)) = (rows.get(h - 1), rows.get(h)) {
            let adjacent =
                matches!((prev.first(), next.first()), (Some(a), Some(b)) if b.row == a.row + 1);
            if !adjacent || !same_chain(first, next) {
                break;
            }
            h += 1;
        }
        let chain = rows.get(g..h).unwrap_or_default();
        paint_chain(chain, &mut buf, out, held);
        g = h;
    }
    Ok(())
}

fn paint_chain(
    chain: &[&[Span]],
    buf: &mut Vec<(i64, i64)>,
    out: &mut Builder,
    (w0, w1): (i64, i64),
) {
    let len = chain.len();
    let (Some(&first), Some(&last)) = (chain.first(), chain.last()) else {
        return;
    };
    let top = first.first().map_or(0, |s| i64::from(s.row));
    let inside = |k: usize| (w0..w1).contains(&(top + k as i64));
    if inside(0) {
        paint_row(first, buf, out);
    }
    if len >= 3 {
        let (Some(&second), Some(&before)) = (chain.get(1), chain.get(len - 2)) else {
            return;
        };
        // The rows of a chain are adjacent: the inner rows inside the window by index.
        let from = (w0 - top).clamp(1, len as i64 - 1) as usize;
        let to = (w1 - top).clamp(1, len as i64 - 1) as usize;
        for &row in chain.get(from..to.max(from)).unwrap_or_default() {
            let Some(span) = row.first() else {
                continue;
            };
            let y = 256 * i64::from(span.row) + 128;
            for k in 0..row.len() {
                let place = |s: &[Span]| s.get(k).copied();
                let (Some(a), Some(b), Some(c), Some(d)) =
                    (place(first), place(second), place(before), place(last))
                else {
                    continue;
                };
                let i = i64::from(a.row);
                let j = i64::from(d.row) + 1;
                let (l0, l1) = left_side(&a, &b, &c, &d, i, j);
                let (r0, r1) = right_side(&a, &b, &c, &d, i, j);
                let from = column_at(l0, l1, y);
                let to = column_at(r0, r1, y);
                buf.push((from, to));
            }
            out.row(span.row, buf);
        }
    }
    if len >= 2 && inside(len - 1) {
        paint_row(last, buf, out);
    }
}

/// The left side of a trapezoid (§4.6): rows i, i+1, j−2, j−1 — spans a, b, c, d.
fn left_side(a: &Span, b: &Span, c: &Span, d: &Span, i: i64, j: i64) -> (FPoint, FPoint) {
    let x = |s: &Span| i64::from(s.l) - 127;
    if a.l <= d.l {
        ((x(b), 256 * (i + 1) + 128), (x(d), 256 * (j - 1) + 128))
    } else {
        ((x(a), 256 * (i + 1) - 127), (x(c), 256 * (j - 1) - 127))
    }
}

/// The right side of a trapezoid (§4.6).
fn right_side(a: &Span, b: &Span, c: &Span, d: &Span, i: i64, j: i64) -> (FPoint, FPoint) {
    let x = |s: &Span| i64::from(s.r) + 128;
    if a.r <= d.r {
        ((x(a), 256 * (i + 1) - 127), (x(c), 256 * (j - 1) - 127))
    } else {
        ((x(b), 256 * (i + 1) + 128), (x(d), 256 * (j - 1) + 128))
    }
}

/// The first column c whose centre 256c + 128 is not left of the exact x of the line p→q at height
/// y: ⌈(X − 128)/256⌉. The left side gives the first painted column (X_L ≤ centre), the right side
/// — the first unpainted one (centre < X_R).
fn column_at(p: FPoint, q: FPoint, y: i64) -> i64 {
    let den = i128::from(q.1 - p.1);
    let (num, den) = {
        let num = i128::from(p.0) * den + i128::from(q.0 - p.0) * i128::from(y - p.1);
        if den < 0 { (-num, -den) } else { (num, den) }
    };
    if den == 0 {
        return p.0.div_euclid(256);
    }
    ceil_div(num - 128 * den, 256 * den) as i64
}

/// ⌈a/b⌉ for b > 0.
fn ceil_div(a: i128, b: i128) -> i128 {
    -(-a).div_euclid(b)
}

/// Edge points at the row centres (`research/25` §20.5): the first row, X per row (Bresenham), the
/// direction. `None` — the edge touches no row centre of the range [b, e).
fn center_edge(s: FPoint, e: FPoint, b: i64, end: i64) -> Option<(i64, i64, i64, i64, i8)> {
    let (dir, (x0, y0), (x1, y1)) = if s.1 > e.1 { (1i8, e, s) } else { (-1i8, s, e) };
    if y0 == y1 {
        return None;
    }
    let mut ya = 256 * (y0 + 127).div_euclid(256) + 128;
    let mut yb = 256 * (y1 - 129).div_euclid(256) + 128;
    if ya > yb {
        return None;
    }
    ya = ya.max(256 * b + 128);
    yb = yb.min(256 * (end - 1) + 128);
    if y1 <= ya || y0 > yb || ya > yb {
        return None;
    }
    // trunc₀((a + ⌊d/2⌋)/d), d > 0: the correction ⌊d/2⌋ — for any sign of a (§20.5 item 5).
    let step = |a: i128, d: i128| -> i64 { ((a + d / 2) / d) as i64 };
    let (dx, dy) = (i128::from(x1 - x0), i128::from(y1 - y0));
    let xa = if ya > y0 {
        x0 + step(dx * i128::from(ya - y0), dy)
    } else {
        x0
    };
    let xb = if yb < y1 {
        let (dx, dy) = (i128::from(x1 - xa), i128::from(y1 - ya));
        x1 - step(dx * i128::from(y1 - yb), dy)
    } else {
        x1
    };
    Some(((ya - 128).div_euclid(256), (yb - ya) / 256, xa, xb, dir))
}

/// The X of row j of the edge by Bresenham (§20.5 item 6): X_a + σ·⌈(j·D − ⌊N/2⌋)/N⌉.
fn bresenham(xa: i64, xb: i64, n: i64, j: i64) -> i64 {
    if n == 0 {
        return xa;
    }
    let d = i128::from((xb - xa).abs());
    let sigma = if xb >= xa { 1 } else { -1 };
    let n = i128::from(n);
    xa + sigma * ceil_div(i128::from(j) * d - n / 2, n) as i64
}

/// The 'centre' rule — a gs fill with expansion 0 (`research/25` §20): the row range §20.4, edge
/// points §20.5, the row-by-row variant §20.6 or trapezoids §20.7. Splitting into parts by a table
/// larger than 1 MiB (§20.8 item 1) is not repeated: not measured in gs, no such paths in the
/// synthetic A5.
fn center(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    work: &mut Work,
    (rows, cut): (Rows, &mut RowCut),
) -> Result<Runs, Error> {
    let clip = fixed_box(&fill.clip.outer());
    let (mut y_min, mut y_max) = (i64::MAX, i64::MIN);
    for sub in o.subpaths() {
        for &p in sub {
            let y = wide(p).1;
            y_min = y_min.min(y);
            y_max = y_max.max(y);
        }
    }
    if y_min > y_max {
        return Ok(Runs::default());
    }
    // §20.4 item 2: outside the inner clip rectangle — by the outer one; inside, the clamp changes
    // nothing.
    let (y_min, y_max) = (y_min.max(clip.y0), y_max.min(clip.y1));
    let (b, end) = ((y_min + 127).div_euclid(256), (y_max + 128).div_euclid(256));
    if end <= b {
        return Ok(Runs::default());
    }
    // S1-215 P2: the window filters the rows of the hits; the range [b, end) stays uncut.
    *cut = RowCut::of(b, end, rows);
    let range = Range { b, end };
    let (w0, w1) = held(&range, rows);
    if w0 >= w1 {
        return Ok(Runs::default());
    }
    let mut lines = center_rows(o, fill, paint, &range, (w0, w1), work)?;
    if paint == Paint::Chains {
        // §20.7: spans with R = L are dropped; a group is consecutive rows with the same list of
        // edge pairs. The groups that W cuts are closed as the chains of `any_part`.
        for (_, list) in &mut lines {
            list.retain(|s| s.1 != s.0);
        }
        let (mut n0, mut n1, mut m) = (w0, w1, 64i64);
        while n0 > b && group_reaches(&lines, w0, n0) {
            let lo = grow(n0 - m, (n0, n1), &range).max(b);
            let mut more = center_rows(o, fill, paint, &range, (lo, n0), work)?;
            for (_, list) in &mut more {
                list.retain(|s| s.1 != s.0);
            }
            more.append(&mut lines);
            lines = more;
            n0 = lo;
            m = m.saturating_mul(2);
        }
        m = 64;
        while n1 < end && group_reaches(&lines, w1 - 1, n1 - 1) {
            let hi = grow(n1 + m, (n0, n1), &range).min(end);
            let mut more = center_rows(o, fill, paint, &range, (n1, hi), work)?;
            for (_, list) in &mut more {
                list.retain(|s| s.1 != s.0);
            }
            lines.append(&mut more);
            n1 = hi;
            m = m.saturating_mul(2);
        }
    }
    // Row by row: L < x_c ≤ R — the columns ⌊(L − 128)/256⌋ + 1 … ⌊(R − 128)/256⌋.
    let row_cols = |l: i64, r: i64| ((l - 128).div_euclid(256) + 1, (r - 128).div_euclid(256) + 1);
    let mut out = Builder::new(w0 as i32);
    let mut buf = Vec::new();
    let inside = |r: i32| (w0..w1).contains(&i64::from(r));
    match paint {
        Paint::Rows => {
            for (r, list) in &lines {
                buf.extend(list.iter().map(|&(l, rr, ..)| row_cols(l, rr)));
                out.row(*r, &mut buf);
            }
        }
        Paint::Chains => {
            // §20.7: one row — row by row, more — trapezoids through the first and last row, the
            // sides up to Y_j + 1, X_L ≤ x_c < X_R. The edge pairs are compared without allocation.
            let mut groups: Vec<Vec<CenterRow>> = Vec::new();
            for (r, list) in lines {
                let joins = groups
                    .last()
                    .and_then(|g| g.first().zip(g.last()))
                    .is_some_and(|((_, head), (last, _))| r == last + 1 && same_pairs(head, &list));
                match groups.last_mut() {
                    Some(group) if joins => group.push((r, list)),
                    _ => groups.push(vec![(r, list)]),
                }
            }
            for group in &groups {
                let (Some((ri, first)), Some((rj, last))) = (group.first(), group.last()) else {
                    continue;
                };
                if ri == rj {
                    if inside(*ri) {
                        buf.extend(first.iter().map(|&(l, r, ..)| row_cols(l, r)));
                        out.row(*ri, &mut buf);
                    }
                    continue;
                }
                let den = 256 * i128::from(rj - ri) + 1;
                let col = |a: i64, z: i64, k: i128| -> i64 {
                    let num = i128::from(a) * den + i128::from(z - a) * 256 * k;
                    ceil_div(num - 128 * den, 256 * den) as i64
                };
                let from = i64::from(*ri).max(w0) as i32;
                let to = i64::from(*rj).min(w1 - 1) as i32;
                for r in from..=to {
                    let k = i128::from(r - ri);
                    for (s, t) in first.iter().zip(last) {
                        buf.push((col(s.0, t.0, k), col(s.1, t.1, k)));
                    }
                    out.row(r, &mut buf);
                }
            }
        }
    }
    Ok(out.finish())
}

/// A row span of the centre rule: (L, R, edge L, edge R).
type CenterSpan = (i64, i64, u32, u32);
/// A row of the centre rule with its own spans.
type CenterRow = (i32, Vec<CenterSpan>);

/// The same list of edge pairs (§20.7).
fn same_pairs(a: &[CenterSpan], z: &[CenterSpan]) -> bool {
    a.iter()
        .map(|s| (s.2, s.3))
        .eq(z.iter().map(|s| (s.2, s.3)))
}

/// The group of the row `w` (§20.7) runs without a break through every row up to the row `edge`
/// of the built rows `lines` (sorted, one per row).
fn group_reaches(lines: &[CenterRow], w: i64, edge: i64) -> bool {
    let find = |r: i64| {
        lines
            .binary_search_by_key(&r, |(row, _)| i64::from(*row))
            .ok()
            .and_then(|i| lines.get(i))
    };
    let Some((_, head)) = find(w) else {
        return false;
    };
    let step = if edge < w { -1 } else { 1 };
    let mut r = w;
    while r != edge {
        r += step;
        match find(r) {
            Some((_, next)) if same_pairs(head, next) => {}
            _ => return false,
        }
    }
    true
}

/// The rows [lo, hi) of the centre rule (§20.5, §20.6): the hits of every edge computed from the
/// uncut range (`center_edge`), only those in these rows; records and memory charged to `work`
/// before allocation.
fn center_rows(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    range: &Range,
    (lo, hi): (i64, i64),
    work: &mut Work,
) -> Result<Vec<CenterRow>, Error> {
    let (b, end) = (range.b, range.end);
    // The hits of the edge with the row `first` and `n` + 1 rows inside [lo, hi): j in [j0, j1].
    let within = |first: i64, n: i64| ((lo - first).max(0), (hi - 1 - first).min(n));
    let (mut need, mut crossing) = (0u64, 0u64);
    for sub in o.subpaths() {
        for (s, e) in edges(sub) {
            if let Some((first, n, ..)) = center_edge(s, e, b, end) {
                let (j0, j1) = within(first, n);
                need = need.saturating_add((j1 - j0 + 1).max(0) as u64);
                crossing += 1;
            }
        }
    }
    let total = work.records.saturating_add(need);
    work.records = total;
    check(
        "records",
        total,
        fill.limits.records.min(u64::from(u32::MAX)),
    )?;
    check_need("work", work.total(), fill.limits.work, &mut work.need.work)?;
    type Hit = (i32, i64, u32, i8);
    let output = need
        .saturating_mul(8)
        .saturating_add(((hi - lo) as u64).saturating_mul(4));
    // Rows, trapezoid groups and the row buffer (diff review of S1-18 step 4, N9) — by an upper
    // estimate before allocation: no more rows than the height and points; no more spans in a row
    // than half its points (the room for them is exact); the row and group lists have a growth
    // reserve ×2 and a smallest size of 4; the row buffer has no more spans than edges.
    let rows_max = need.min((hi - lo) as u64);
    let lists = rows_max.saturating_mul(2).saturating_add(4);
    let mut layout = lists
        .saturating_mul(size_of::<CenterRow>() as u64)
        .saturating_add((need / 2).saturating_mul(size_of::<CenterSpan>() as u64))
        .saturating_add(
            crossing
                .saturating_add(4)
                .saturating_mul(size_of::<(i64, i64)>() as u64),
        );
    if matches!(paint, Paint::Chains) {
        layout = layout.saturating_add(
            lists.saturating_mul((size_of::<Vec<CenterRow>>() + 3 * size_of::<CenterRow>()) as u64),
        );
    }
    let structures = need
        .saturating_mul(size_of::<Hit>() as u64)
        .saturating_add(layout);
    check_need(
        "memory",
        work.memory
            .saturating_add(structures)
            .saturating_add(output),
        fill.limits.memory,
        &mut work.need.memory,
    )?;
    let mut hits: Vec<Hit> = Vec::new();
    reserve(&mut hits, need as usize)?;
    work.memory = work.memory.saturating_add(structures);
    let mut id = 0u32;
    for sub in o.subpaths() {
        for (s, e) in edges(sub) {
            if s.1 == e.1 {
                continue;
            }
            id = id.wrapping_add(1);
            let Some((first, n, xa, xb, dir)) = center_edge(s, e, b, end) else {
                continue;
            };
            let (j0, j1) = within(first, n);
            for j in j0..=j1 {
                hits.push(((first + j) as i32, bresenham(xa, xb, n, j), id, dir));
            }
        }
    }
    hits.sort_unstable();
    let inside = |w: i32| match fill.rule {
        Rule::NonZero => w != 0,
        Rule::EvenOdd => w % 2 != 0,
    };
    // The row spans by the rule: (L, R, edge L, edge R).
    let spans = |row: &[Hit]| -> Vec<CenterSpan> {
        let mut out = Vec::with_capacity(row.len() / 2);
        let (mut w, mut from) = (0i32, (0i64, 0u32));
        for &(_, x, id, d) in row {
            let before = inside(w);
            w += i32::from(d);
            match (before, inside(w)) {
                (false, true) => from = (x, id),
                (true, false) => out.push((from.0, x, from.1, id)),
                _ => {}
            }
        }
        out
    };
    Ok(hits
        .chunk_by(|a, b| a.0 == b.0)
        .filter_map(|row| row.first().map(|h| (h.0, spans(row))))
        .collect())
}

#[cfg(test)]
mod tests;
