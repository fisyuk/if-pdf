//! Clipping (§5) and the cache of regions by node (brief R7).
//!
//! A new clip is the intersection of the old one with the path at the moment of `n` or of a paint
//! operation (§5.1): rectangle to rectangle — by the 'any part' rule over the vertices (§5.2),
//! otherwise the set of pixels that a fill of the path by §4 with the rule `W`/`W*` would paint,
//! inside the old one (§5.3). Clip curves always use exact sampling (§3.3), painting uses chains
//! with trapezoids.

use std::sync::Arc;

use crate::fill::{Coverage, Fill, Paint, Rule, Variant, pixels, reaches};
use crate::fixed::to_fixed;
use crate::flatten::FPoint;
use crate::guard::Frame;
use crate::limits::{Error, Limits, Need, Work, check_need};
use crate::outline::{Method, Outline, Plan, plan, wide, write};
use crate::path::Path;
use crate::region::{Area, PixelRect, Runs};

/// Clip `old` by the path `path` with rule `rule` and the flatness of the graphics state.
///
/// `None` — neither a path nor a current point: the clip does not change (G10). A path of a single
/// `m` is an empty rectangle at the current point (G09).
///
/// The work's [`Work::need`] covers every comparison of the build (brief S1-233 P3A): under limits
/// of work and memory at least the need the build gives the same area and work.
pub fn clip(
    old: &Area,
    path: &Path,
    rule: Rule,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<Option<(Area, Work)>, Error> {
    clip_with(old, path, rule, Coverage::AnyPart, flatness, frame, limits)
}

/// S1-215 P4 (B): what [`clip`] of `path` (an 'any part' clip) reads beside its old area, without
/// building it, and the work of its counting (the plan's points as edges, as the build counts
/// them). `None` where the build is needed for an answer: a path without subpaths (the old area
/// stays, or a point's empty rectangle), or a plan over the `edges` limit (the build refuses
/// where its path touches the old area). Otherwise the pixels that the box of the source path
/// touches (§4.2 item 1, with the control points of curves), rounded outward by 'any part of a
/// pixel', a pixel touching the box at an edge included: the area the build makes lies in it.
pub fn clip_bound(
    path: &Path,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> (Option<PixelRect>, Work) {
    if path.is_empty() {
        return (None, Work::default());
    }
    let plan = plan(path, Method::Exact, flatness, frame, limits);
    let work = Work {
        edges: usize::try_from(plan.points).unwrap_or(usize::MAX),
        ..Work::default()
    };
    (plan_bound(&plan), work)
}

/// The box of [`clip_bound`] from the plan `plan`.
fn plan_bound(plan: &Plan) -> Option<PixelRect> {
    plan.check().ok()?;
    let source = plan.source?;
    let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    Some(PixelRect {
        x0: clamp(-(-source.x0).div_euclid(256) - 1),
        y0: clamp(-(-source.y0).div_euclid(256) - 1),
        x1: clamp(source.x1.div_euclid(256) + 1),
        y1: clamp(source.y1.div_euclid(256) + 1),
    })
}

/// As [`clip`], with the coverage rule `coverage`. [`Coverage::Center`] is the gs text clip (brief
/// S1-18, R9; `research/25` §11.1: fill adjustment 0): the set of §5.3 with 'centre' coverage,
/// without the rectangle of §5.2 — its rule is 'any part' by vertices.
pub fn clip_with(
    old: &Area,
    path: &Path,
    rule: Rule,
    coverage: Coverage,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<Option<(Area, Work)>, Error> {
    if path.is_empty() {
        let Some(point) = path.lone_point() else {
            return Ok(None);
        };
        let (x, y) = frame.clamp(point);
        let (x, y) = (
            i64::from(to_fixed(x)).div_euclid(256) as i32,
            i64::from(to_fixed(y)).div_euclid(256) as i32,
        );
        let empty = PixelRect {
            x0: x,
            y0: y,
            x1: x,
            y1: y,
        };
        return Ok(Some((Area::Rect(empty), Work::default())));
    }
    let plan = plan(path, Method::Exact, flatness, frame, limits);
    // The §5.3 set of a path that does not touch the old clip (§4.2 item 2) is empty — before the
    // edge limit, point recording and flattening. The §5.2 rectangle is computed even then: its
    // corners stand in place of the empty rectangle.
    let any_part = coverage == Coverage::AnyPart;
    let rect_case = any_part && matches!(old, Area::Rect(_)) && !path.is_curved();
    if !rect_case && !plan.source.is_some_and(|source| reaches(&source, old)) {
        return Ok(Some((Area::Runs(Runs::default()), Work::default())));
    }
    plan.check()?;
    let mut need = Need::default();
    check_need("work", plan.points, limits.work, &mut need.work)?;
    let points = plan.memory(path.subpaths_len());
    check_need("memory", points, limits.memory, &mut need.memory)?;
    let outline = write(path, &plan, Method::Exact, flatness, frame)?;
    if any_part
        && let Area::Rect(old_rect) = old
        && !path.is_curved()
        && let Some(rect) = rectangle(&outline)
    {
        let work = Work {
            edges: outline.edges(),
            memory: outline.memory(),
            need,
            ..Work::default()
        };
        return Ok(Some((Area::Rect(rect.intersect(old_rect)), work)));
    }
    let (runs, mut work) = general(&outline, old, rule, coverage, flatness, frame, limits)?;
    work.need = work.need.max(need);
    Ok(Some((normalize(runs), work)))
}

/// §5.3: the pixels of the path fill by §4, with the clip rule, inside the old clip.
fn general(
    outline: &Outline,
    old: &Area,
    rule: Rule,
    coverage: Coverage,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<(Runs, Work), Error> {
    let fill = Fill {
        rule,
        coverage,
        variant: Variant::Opaque,
        flatness,
        clip: old,
        frame,
        limits,
    };
    pixels(outline, &fill, Paint::Chains)
}

/// A rectangle set is stored as a rectangle: in gs a clip that got one rectangle stays rectangular
/// afterwards (§5.3, an exception by the code; it affects pixels only in degenerate cases, not
/// measured).
fn normalize(runs: Runs) -> Area {
    match runs.as_rect() {
        Some(rect) => Area::Rect(rect),
        None => Area::Runs(runs),
    }
}

/// A rectangle by §5.2: exactly one subpath of four distinct vertices (consecutive repeats do not
/// count, nor does closing back to the start), sides parallel to the axes in `fixed`. In pixels —
/// the 'any part' rule: ⌊x₀/256⌋, ⌊y₀/256⌋, ⌈x₁/256⌉, ⌈y₁/256⌉.
fn rectangle(o: &Outline) -> Option<PixelRect> {
    let mut subpaths = o.subpaths();
    let points = subpaths.next()?;
    if subpaths.next().is_some() {
        return None;
    }
    let mut v: Vec<FPoint> = Vec::with_capacity(5);
    for &p in points {
        let p = wide(p);
        if v.last() != Some(&p) {
            if v.len() == 5 {
                return None;
            }
            v.push(p);
        }
    }
    if v.len() > 1 && v.first() == v.last() {
        v.pop();
    }
    let [a, b, c, d] = <[FPoint; 4]>::try_from(v).ok()?;
    let distinct = a != c && b != d;
    let across = |p: FPoint, q: FPoint| p.1 == q.1;
    let along = |p: FPoint, q: FPoint| p.0 == q.0;
    let sides = (across(a, b) && along(b, c) && across(c, d) && along(d, a))
        || (along(a, b) && across(b, c) && along(c, d) && across(d, a));
    if !distinct || !sides {
        return None;
    }
    let (x0, x1) = (a.0.min(c.0), a.0.max(c.0));
    let (y0, y1) = (a.1.min(c.1), a.1.max(c.1));
    let ceil = |v: i64| -(-v).div_euclid(256);
    Some(PixelRect {
        x0: x0.div_euclid(256) as i32,
        y0: y0.div_euclid(256) as i32,
        x1: ceil(x1) as i32,
        y1: ceil(y1) as i32,
    })
}

/// A cache of clip regions by node (brief R7).
///
/// The key is the `Arc` of a node of the clip chain; an entry holds it, so the node address is not
/// reused while the entry lives. An entry is removed when the cache stays the only owner of the
/// node ([`ClipCache::sweep`], and before every insertion); beyond that, entries long unneeded are
/// evicted when the number of entries or bytes is exceeded. Lookup is by scanning addresses; the
/// eviction order is by an access counter, not by addresses, so it is deterministic.
#[derive(Debug)]
pub struct ClipCache<K> {
    entries: Vec<Entry<K>>,
    capacity: usize,
    budget: u64,
    tick: u64,
    memory: u64,
}

#[derive(Debug)]
struct Entry<K> {
    key: Arc<K>,
    area: Arc<Area>,
    used: u64,
    memory: u64,
}

impl<K> ClipCache<K> {
    /// A cache of no more than `capacity` entries and `budget` bytes of region estimate.
    pub fn new(capacity: usize, budget: u64) -> ClipCache<K> {
        ClipCache {
            entries: Vec::new(),
            capacity: capacity.max(1),
            budget,
            tick: 0,
            memory: 0,
        }
    }

    /// The region of a node, if it is in the cache.
    pub fn get(&mut self, key: &Arc<K>) -> Option<Arc<Area>> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.iter_mut().find(|e| Arc::ptr_eq(&e.key, key))?;
        entry.used = tick;
        Some(Arc::clone(&entry.area))
    }

    /// Remember the region of a node; the previous entry of the same node is replaced.
    pub fn insert(&mut self, key: Arc<K>, area: Arc<Area>) {
        self.tick += 1;
        if let Some(i) = self.entries.iter().position(|e| Arc::ptr_eq(&e.key, &key)) {
            let old = self.entries.swap_remove(i);
            self.memory -= old.memory;
        }
        self.sweep();
        let memory = area.memory();
        self.memory += memory;
        self.entries.push(Entry {
            key,
            area,
            used: self.tick,
            memory,
        });
        while self.entries.len() > self.capacity
            || (self.memory > self.budget && self.entries.len() > 1)
        {
            let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.used)
                .map(|(i, _)| i)
            else {
                break;
            };
            let old = self.entries.swap_remove(oldest);
            self.memory -= old.memory;
        }
    }

    /// Remove entries whose node nobody holds any more.
    pub fn sweep(&mut self) {
        let mut freed = 0;
        self.entries.retain(|e| {
            let keep = Arc::strong_count(&e.key) > 1;
            if !keep {
                freed += e.memory;
            }
            keep
        });
        self.memory -= freed;
    }

    /// The estimate of cache bytes: regions and entries.
    pub fn memory(&self) -> u64 {
        self.memory + (self.entries.capacity() * size_of::<Entry<K>>()) as u64
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests;
