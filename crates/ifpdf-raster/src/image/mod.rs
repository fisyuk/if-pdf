//! Images (brief S1-17, R7, R9 (A); `docs/research/24_gs_image_rules.md`): which device pixel takes
//! which sample (§2), the `/Mask` mask (§5.2), the interpolation rectangle and the reduction flag
//! (§4.1–4.3), the `/Interpolate` filter exactly by §4.4 (Ilya's decision 2026-11-28, variant (A)).
//!
//! References `§` in this module are to the sections of `research/24`.
//!
//! The input is the event matrix (`ctm.gs`, the `f32` chain of S1-14 R3), the sizes, the §2.8
//! branch and the image kind. The output is pixel spans with a sample number
//! ([`Placement::row_spans`]) or the filter output by columns and rows of the rectangle
//! ([`Interpolation`], [`Filter`]). Colour and plates belong to the caller.

mod filter;
mod interp;
mod place;
#[cfg(test)]
mod tests;

pub use filter::{Axis, Depth, FRAC_ONE, Filter, FilterRules, FilterSpec, Taps, Target, blend};
pub use interp::{Interpolation, mask_upscale_on};
pub use place::{Branch, Context, Kind, Orientation, Placement, PortraitPlan, RowPlan, Rules};
