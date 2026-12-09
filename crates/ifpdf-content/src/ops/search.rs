//! The search of resources by name is the only path to the resource memory: [`Memo::lookup`] takes
//! a [`Probe`], and only this module builds it. Every outcome of a search is the event
//! [`crate::Sink::lookup`] (brief S1-44, the coordinator's decisions on the resource lookup; the
//! fourth review of the edits of part 1a, S2: `/DefaultRGB`, `/DefaultGray`, `/DefaultCMYK`, the
//! widget's `/DA` font are here too, [`Run::resolve_in`]).
//!
//! [`Memo::lookup`]: crate::memo::Memo::lookup

use std::collections::BTreeSet;

use ifpdf_model::{Category, Error, ErrorKind, Name, Value};

use super::{Found, bound, cuts};
use crate::events::Lookup;
use crate::memo::Place;
use crate::run::{Run, quoted};

/// The mark of the two K15 notes (brief S1-102, D3): a name taken from the resources of the calling
/// stream, drawn as gs draws it; [`crate::caller_resources`] keys on it.
pub(crate) const CALLER: &str =
    "it warns that the stream inherited a resource; DECISIONS 2026-12-09";

/// The right to access the resource memory ([`crate::memo::Memo::lookup`]): built only here, and a
/// search that bypasses the event cannot be assembled.
pub(crate) struct Probe(());

impl Run<'_, '_> {
    /// A resource, its place and the context where it was found, as in gs (S1-22 measurement,
    /// `docs/tasks/S1-22/method/measure.py`). For the top frame T:
    /// 1. the resources of T;
    /// 2. for a bound T (a cell, a Type 3 glyph, a mask group, an appearance), the page resources:
    ///    gs is silent, class 2;
    /// 3. the frames below T, from the nearest one towards the page; behind a bound frame at once
    ///    the page resources. A search that went below the frame of a cell, glyph or mask is class
    ///    G (in gs, the errors section); otherwise a drawn `pdf.gs_repair` (K15: decision
    ///    2026-11-28, DECISIONS 2026-12-09 "One warning code for gs repairs"; in gs, warnings),
    ///    told apart by [`crate::caller_resources`].
    ///
    /// Each step 2–3 is counted into operators, and with the context repeat: otherwise depth ×
    /// names (diff review of S1-12, item 11). A context repeat is skipped without a probe. The
    /// result of steps 2–3 is not remembered: misses do not grow the memory (item 7).
    ///
    /// A search that went beyond step 1, and for a bound T beyond step 2, sets on T the feature
    /// 'took from the callers' for any outcome, in O(1): the result of T depends on the callers,
    /// and `Run::leave` passes the feature down to the frame above the page (brief S1-22, fix 4).
    ///
    /// Every outcome of a search is the event [`crate::Sink::lookup`] (brief S1-44, the
    /// coordinator's decisions on the resource lookup): the category, the name, the found value and
    /// the resource dictionary of the context of the find, the frame number of the find.
    pub(crate) fn resolve(
        &mut self,
        category: Category,
        name: &Name,
    ) -> Result<Option<(Value, Place, usize)>, Error> {
        self.form_resources_probe(category, name)?;
        let (found, frame) = self.search(category, name)?;
        let resources = found
            .as_ref()
            .and_then(|(_, _, context)| self.memo.contexts.get(*context))
            .map(|context| &context.resources);
        let value = found.as_ref().map(|(value, _, _)| value);
        self.sink.lookup(&Lookup {
            category,
            name: name.as_bytes(),
            found: value.zip(resources),
            frame,
        });
        Ok(found)
    }

    /// Whether the resources of the top frame hold the dictionary of `category` (the K4 narrowing,
    /// `missing` in `ops.rs`): no frame, empty resources or no such key is `false`. The
    /// lookup before it has read the dictionary already, so its warnings are not repeated.
    pub(crate) fn holds_category(&mut self, category: Category) -> Result<bool, Error> {
        let Some(context) = self.frame().map(|frame| frame.context) else {
            return Ok(false);
        };
        let Some(resources) = self.memo.resources(context).cloned() else {
            return Ok(false);
        };
        Ok(resources.category(category)?.value.is_some())
    }

    /// The Ts6 count (part Ts6 of S1-50): if the stack has a frame whose gs context is not its own
    /// context (a form without its own `/Resources` called not from a page), the result of the gs
    /// chain (the search [`Run::search`] by the gs contexts of the frames, as with the gs rule) is
    /// compared with the result by the standard (the same search by the contexts of the frames).
    /// The event is: the find places differ or only one search missed; a read error of the gs
    /// chain, except `Limit`, is also an event: the standard does not read that dictionary (diff
    /// review of Ts6, item 2), and the error of the chain by the standard is the same as that of
    /// the search. Without the event [`crate::Sink::lookup`] and notes; the steps along the callers
    /// go into the operator count, as in the search; a probe that went to the callers sets the
    /// 'took from the callers' feature on the frame. With the gs rule, none.
    fn form_resources_probe(&mut self, category: Category, name: &Name) -> Result<(), Error> {
        if self.it.form_resources_gs || self.gs_split == 0 {
            return Ok(());
        }
        let by_gs = match self.probe_chain(true, category, name) {
            Err(error) if error.kind != ErrorKind::Limit => None,
            by_gs => Some(by_gs?),
        };
        let by_standard = self.probe_chain(false, category, name)?;
        if by_gs != Some(by_standard) {
            self.form_resources_differs += 1;
        }
        Ok(())
    }

    /// The Ts6 probe chain: the steps of [`Run::search`] by the gs contexts of the frames (`gs`) or
    /// by their contexts: the find place.
    fn probe_chain(
        &mut self,
        gs: bool,
        category: Category,
        name: &Name,
    ) -> Result<Option<Place>, Error> {
        let Some(frame) = self.frame() else {
            return Ok(None);
        };
        let first = if gs { frame.gs_context } else { frame.context };
        let level = frame.level;
        if let Some((_, place)) = self.memo.lookup(Probe(()), first, category, name)? {
            return Ok(Some(place));
        }
        let mut seen = BTreeSet::from([first]);
        if bound(level)
            && let Some((_, place, _)) = self.page_step(&mut seen, category, name)?
        {
            return Ok(Some(place));
        }
        if self.frames.len() > 1
            && let Some(frame) = self.frame_mut()
        {
            frame.borrowed = true;
        }
        Ok(self
            .callers(gs, &mut seen, category, name)?
            .map(|((_, place, _), _, _)| place))
    }

    /// The search [`Run::resolve`]: the found value and the frame number of the find (the page step
    /// and 'not found' are 0).
    fn search(&mut self, category: Category, name: &Name) -> Result<(Option<Found>, usize), Error> {
        let top = self.frames.len().saturating_sub(1);
        let Some(frame) = self.frame() else {
            return Ok((None, 0));
        };
        let context = frame.context;
        let inherited = frame.inherited;
        let level = frame.level;
        let at = frame.current;
        if let Some((found, place)) = self.memo.lookup(Probe(()), context, category, name)? {
            match inherited {
                Some(true) => self.content(
                    "stream without /Resources takes the page resources (§7.8.3, class A)",
                    at,
                ),
                Some(false) => self.drawn_repair(
                    format!(
                        "nested stream without /Resources takes the resources of the calling stream, as gs does ({CALLER}); the standard says the page"
                    ),
                    at,
                ),
                None => {}
            }
            return Ok((Some((found, place, context)), top));
        }
        let missing = || {
            format!(
                "resource /{} /{} is not in the stream resources",
                String::from_utf8_lossy(crate::memo::category_key(category)),
                quoted(name.as_bytes())
            )
        };
        let mut seen = BTreeSet::from([context]);
        if bound(level)
            && let Some(found) = self.page_step(&mut seen, category, name)?
        {
            self.content(
                format!(
                    "{}: taken from the page resources, as gs does; gs is silent (class 2)",
                    missing()
                ),
                at,
            );
            return Ok((Some(found), 0));
        }
        if self.frames.len() > 1
            && let Some(frame) = self.frame_mut()
        {
            frame.borrowed = true;
        }
        let Some((found, cut, index)) = self.callers(false, &mut seen, category, name)? else {
            return Ok((None, 0));
        };
        if cut {
            self.repair(
                format!(
                    "{}: taken from the calling stream, as gs does (it warns that the stream inherited a resource): the search went below the frame of a cell, glyph or mask",
                    missing()
                ),
                at,
            );
        } else {
            self.drawn_repair(
                format!(
                    "{}: taken from the calling stream, as gs does ({CALLER})",
                    missing()
                ),
                at,
            );
        }
        Ok((Some(found), index))
    }

    /// Step 3 of the search: the frames below the top one, from the nearest one towards the page;
    /// behind a bound frame the page step, its place is this frame. The result is the found value,
    /// the flag 'among the frames from the top one inclusive to the find place, not including it,
    /// there is a frame of a cell, a glyph or a mask group', and the frame number of the find (the
    /// page step is 0). `gs` is by the gs contexts of the frames (the gs chain of the Ts6 probe),
    /// otherwise by their contexts.
    fn callers(
        &mut self,
        gs: bool,
        seen: &mut BTreeSet<usize>,
        category: Category,
        name: &Name,
    ) -> Result<Option<(Found, bool, usize)>, Error> {
        let top = self.frames.len().saturating_sub(1);
        let mut cut = self.frame().is_some_and(|frame| cuts(frame.level));
        for index in (0..top).rev() {
            self.walk()?;
            let Some((context, level)) = self.frames.get(index).map(|frame| {
                let context = if gs { frame.gs_context } else { frame.context };
                (context, frame.level)
            }) else {
                continue;
            };
            if seen.insert(context)
                && let Some((found, place)) =
                    self.memo.lookup(Probe(()), context, category, name)?
            {
                return Ok(Some(((found, place, context), cut, index)));
            }
            if bound(level)
                && let Some(found) = self.page_step(seen, category, name)?
            {
                return Ok(Some((found, cut, 0)));
            }
            cut |= cuts(level);
        }
        Ok(None)
    }

    /// The page step of the search: an operator into the count, a context repeat without a probe.
    fn page_step(
        &mut self,
        seen: &mut BTreeSet<usize>,
        category: Category,
        name: &Name,
    ) -> Result<Option<Found>, Error> {
        self.walk()?;
        let page = self.page_context;
        if !seen.insert(page) {
            return Ok(None);
        }
        Ok(self
            .memo
            .lookup(Probe(()), page, category, name)?
            .map(|(found, place)| (found, place, page)))
    }

    /// A search in one resource dictionary: of the context `context` of the frame `frame` (the
    /// stream's `/DefaultRGB`, `/DefaultGray`, `/DefaultCMYK`; the widget's `/DA` font at the
    /// page): an event at every call, on every outcome, with the frame `frame`, and on a miss the
    /// result does not depend on the callers (the fourth review of the edits of part 1a, S2).
    pub(crate) fn resolve_in(
        &mut self,
        context: usize,
        frame: usize,
        category: Category,
        name: &[u8],
    ) -> Result<Option<(Value, Place)>, Error> {
        let found = self
            .memo
            .lookup(Probe(()), context, category, &Name::new(name))?;
        self.report(
            category,
            name,
            found.as_ref().map(|(value, _)| (value, context)),
            frame,
        );
        Ok(found)
    }

    /// A search event without a new access to the memory is the result of [`Run::resolve_in`] taken
    /// from the cache of the caller's parse: the parse is cached, the event is not (S2).
    pub(crate) fn report(
        &mut self,
        category: Category,
        name: &[u8],
        found: Option<(&Value, usize)>,
        frame: usize,
    ) {
        let resources = found
            .and_then(|(_, context)| self.memo.contexts.get(context))
            .map(|context| &context.resources);
        self.sink.lookup(&Lookup {
            category,
            name,
            found: found.map(|(value, _)| value).zip(resources),
            frame,
        });
    }
}
