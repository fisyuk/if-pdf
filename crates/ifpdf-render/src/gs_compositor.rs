//! Whether the gs compositor is on (brief S1-20, R2; `research/27` §1): the walk over the page
//! resources lives in [`ifpdf_content::compositor`], shared with `ifpdf-transform` (S1-54 Ch3a,
//! ruling on D2-A). Here: the limit of the walk as the render's error.

use ifpdf_model::{Document, Page};

use crate::Error;

pub(crate) use ifpdf_content::compositor::Walked;

/// The transparency sign in the resources of the page `page` (§1).
pub(crate) fn enabled(
    doc: &Document,
    page: &Page<'_>,
    annotations: bool,
    array_sign: bool,
    opaque: bool,
    limits: &ifpdf_content::Limits,
) -> Result<Walked, Error> {
    // `opaque` (brief S1-78-P3, item 4): `/BM`, `/SMask`, `/CA`, `/ca` of ExtGState and of
    // annotations, form `/Group`, image `/SMask` and `/SMaskInData` are not applied, so none of
    // them is a sign; the resources are not walked.
    if opaque {
        return Ok(Walked::default());
    }
    ifpdf_content::compositor::signs(doc, page, annotations, array_sign, limits).map_err(|e| {
        Error::Limit {
            what: e.what,
            need: e.need,
            limit: e.limit,
        }
    })
}
