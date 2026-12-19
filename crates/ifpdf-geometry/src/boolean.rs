//! The polygon boolean operation (brief S1-253, Decisions): the only module that reaches
//! `i_overlay`. Nothing comes here that D22 has not validated and cut: every point is finite and
//! within the working box, whose sides stay within [`RANGE`], far inside the library's range
//! (its `float` module: finite, at most 2^500 for `f64`). Its integer grid follows the extent of
//! the operands (about extent / 2^29 with the `i32` engine).
use i_overlay::core::fill_rule::FillRule as Rule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::FloatOverlay;

use ifpdf_content::FillRule;

use crate::cut::Area;

/// The largest coordinate a working box holds.
pub(crate) const RANGE: f64 = (1u64 << 60) as f64;

fn rule(rule: FillRule) -> Rule {
    match rule {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    }
}

/// Every point finite and within [`RANGE`]: the library's contract, checked once more.
fn valid<'a>(mut points: impl Iterator<Item = &'a [f64; 2]>) -> bool {
    points.all(|p| p.iter().all(|v| v.is_finite() && v.abs() <= RANGE))
}

/// The contours that bound an area (three points or more).
fn closed(contours: &[Vec<[f64; 2]>]) -> Vec<&[[f64; 2]]> {
    contours
        .iter()
        .filter(|c| c.len() >= 3)
        .map(Vec::as_slice)
        .collect()
}

/// The area the contours bound under `rule`, normalised: outer rings counter-clockwise, holes
/// clockwise, no two shapes overlapping.
pub(crate) fn normalize(contours: &[Vec<[f64; 2]>], fill: FillRule) -> Area {
    let contours = closed(contours);
    if contours.is_empty() || !valid(contours.iter().flat_map(|c| c.iter())) {
        return Area::new();
    }
    FloatOverlay::with_subj(&contours).overlay(OverlayRule::Subject, rule(fill))
}

/// The area the contours bound under `fill`, intersected with a normalised area.
pub(crate) fn intersect(contours: &[Vec<[f64; 2]>], fill: FillRule, area: &Area) -> Area {
    let contours = closed(contours);
    if contours.is_empty()
        || area.is_empty()
        || !valid(contours.iter().flat_map(|c| c.iter()))
        || !valid(area.iter().flatten().flatten())
    {
        return Area::new();
    }
    FloatOverlay::with_subj_and_clip(&contours, area).overlay(OverlayRule::Intersect, rule(fill))
}

/// The union of normalised areas.
pub(crate) fn union(areas: &[Area]) -> Area {
    let contours: Vec<&[[f64; 2]]> = areas
        .iter()
        .flatten()
        .flatten()
        .filter(|c| c.len() >= 3)
        .map(Vec::as_slice)
        .collect();
    if contours.is_empty() || !valid(contours.iter().flat_map(|c| c.iter())) {
        return Area::new();
    }
    // Normalised shapes wind +1 inside and 0 outside: under non-zero their sum is the union.
    FloatOverlay::with_subj(&contours).overlay(OverlayRule::Subject, Rule::NonZero)
}
