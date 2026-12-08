//! Memory count of `decide` and `write` (brief S1-76 P2, `design.md` §2, 'Rule'): the estimate
//! continues from the `held` of the end of the pass; beyond `Limits::edit_memory` — `pdf.limit`
//! with the name of what is exhausted and the stage.
use crate::Error;

/// The estimate of a write is one per plan of parts (brief S1-76 P3, item 3).
pub(crate) use super::pass::NODE;

/// A `Vec` element of `ifpdf_content::edit::Rewrite` edits by the allocator (audit measurement,
/// `docs/tasks/S1-76/measurements.md` §5): 88 B for 2¹⁴ and 2¹⁵ insertions. Repeat the measurement
/// with `docs/tasks/S1-76/method/audit.patch`.
pub(crate) const REWRITE_EDIT: usize = 88;

/// Estimate of the plan memory after the pass.
#[derive(Debug)]
pub(crate) struct Meter {
    /// Charged and not released.
    pub held: usize,
    /// Peak of `held` since the start of the stage.
    pub peak: usize,
    /// The limit `Limits::edit_memory`.
    pub cap: usize,
    /// The stage — into the refusal text.
    pub stage: &'static str,
    /// Released on exit from `decide`: the total of the pass without what was charged through the
    /// canon of definitions (brief P2, item 3). Other `release` calls do not change it.
    pub released: usize,
}

impl Meter {
    /// A count with `held` of the end of the pass and the limit `cap`.
    pub(crate) fn new(held: usize, cap: usize) -> Meter {
        Meter {
            held,
            peak: held,
            cap,
            stage: "",
            released: 0,
        }
    }

    /// Charge `bytes`: beyond the limit — `pdf.limit` with the name of what is exhausted, `what`.
    pub(crate) fn charge(&mut self, bytes: usize, what: &str) -> Result<(), Error> {
        self.held = self.held.saturating_add(bytes);
        self.peak = self.peak.max(self.held);
        if self.held > self.cap {
            return Err(Error::new(
                "pdf.limit",
                format!(
                    "parts edit: the plan memory estimate of {} bytes exceeds the Limits::edit_memory limit ({} bytes); exhausted: {what} ({})",
                    self.held, self.cap, self.stage
                ),
            ));
        }
        Ok(())
    }

    /// Release the freed amount (no more than was charged; `saturating_sub` is a guard).
    pub(crate) fn release(&mut self, bytes: usize) {
        self.held = self.held.saturating_sub(bytes);
    }

    /// A new stage: the peak is counted from its start.
    pub(crate) fn stage(&mut self, name: &'static str) {
        self.stage = name;
        self.peak = self.held;
    }

    /// Release of the total of the pass on exit from `decide`: the number is written to `released`.
    pub(crate) fn release_pass(&mut self, bytes: usize) {
        self.release(bytes);
        self.released = bytes;
    }
}

/// Growth of the capacity of a `Vec` from `before` to `after` elements of size `size` (a `Vec` is
/// counted by `capacity()`).
pub(crate) fn grown(before: usize, after: usize, size: usize) -> usize {
    after.saturating_sub(before) * size
}

/// Sort buffer of `len` elements of size `size`: `len · size` (audit measurement, §5).
pub(crate) fn sort_scratch(len: usize, size: usize) -> usize {
    len * size
}

/// Capacity of a `Vec` built by one `push` at a time from empty: doubling, from 4 (audit
/// measurement, §5).
pub(crate) fn pushed(len: usize) -> usize {
    match len {
        0 => 0,
        _ => len.next_power_of_two().max(4),
    }
}
