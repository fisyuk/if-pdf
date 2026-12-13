//! The render's compositor decision for placing a page as a form (brief S1-33, R8), the same as in
//! [`crate::render`]: the gs sign by the page resources (and by every `/Annots` entry with
//! `annotations`), a `/BM` array in what is painted, or a page group colour space not equal to the
//! output (S1-50 C9): a page placed on a sheet keeps its `/Group` then.
use ifpdf_content::Interpreter;
use ifpdf_model::{Document, Page};

use crate::{Error, compositor_enabled_with};

/// One interpreter per document: the layers are read once (R8).
#[derive(Debug)]
pub struct Composes<'d> {
    doc: &'d Document,
    interpreter: Interpreter<'d>,
    annotations: bool,
}

impl<'d> Composes<'d> {
    /// The interpreter with `ifpdf_content::Options { annotations, ..Default::default() }`;
    /// an error of `doc.layers()` is an error of `new`.
    pub fn new(doc: &'d Document, annotations: bool) -> Result<Composes<'d>, Error> {
        let mut interpreter = Interpreter::new(
            doc,
            ifpdf_content::Options {
                annotations,
                ..Default::default()
            },
        )?
        .value;
        // The page is drawn: the gs reading of what gs draws (brief S1-102, D4).
        interpreter.set_gs_reading(true);
        // The page the render draws (brief S1-109 P2, E4), whatever the render's
        // `Options::viewer_appearances` (brief S1-156, D8): the border of a `Link`, and the
        // nothing of its D4 shapes, changes neither the page colour space nor the compositor
        // signs, so the answer is the same with the switch on or off. Nor do the own appearances
        // of brief S1-171 (D7): their `/CA` or `/ca` is already a sign of every `/Annots` entry,
        // drawn or not (`annotations` in `ifpdf_content::compositor`; `docs/research/29` §1.5),
        // and the page colour space is the page group's. A later viewer appearance that adds a
        // compositor sign or sets a page colour space must carry `Options::viewer_appearances`
        // here and in `compositor_enabled_with`.
        interpreter.set_viewer_appearances(true);
        Ok(Composes {
            doc,
            interpreter,
            annotations,
        })
    }

    /// Whether the compositor is on for the page by itself: the signs come from an
    /// `Interpreter::inks` run of this page, then [`crate::compositor_enabled`] (with the page
    /// group colour space of that run, S1-50 C9). An error of the run (interpreter limits, a
    /// model error) is an error of the call.
    pub fn page(&self, page: &Page<'d>) -> Result<bool, Error> {
        let outcome = self.interpreter.inks(page)?;
        compositor_enabled_with(
            self.doc,
            page,
            self.annotations,
            &outcome.features,
            Some(outcome.page_cs.as_deref()),
            &ifpdf_host::Cancel::new(),
        )
    }
}
