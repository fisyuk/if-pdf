//! The fill list (brief S1-36, R2, device II): phase A (the interpreter and the device, one thread,
//! content order) writes pixel-writing commands in windows; phase B repeats the window on row
//! bands, the 'window × band' tasks — on any free thread (window k of a band — after window k − 1
//! of the same band). A window is laid out by bands at recording (coordinator decision, part 3,
//! speed of phase B): row commands and sets — only to the bands whose rows they touch, the
//! structure of the compositor stack — to all; a band without commands in the window skips it. The
//! work of B — commands and touched bands, not commands × bands. A band is a pure function of the
//! commands and its own rows: recording a command — the same method [`Band`] or the same compositor
//! stack as in a one-band render, with the band row filter (R1); a command that touches no rows of
//! the band writes nothing there and does not refuse, so the layout does not change the output. The
//! counters and decisions — from A (R4); the additive limit of B — the compositor `pixels` — a
//! shared atomic.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use ifpdf_raster::image::Placement;
use ifpdf_raster::{Area, PixelRect, Runs};

use crate::band::Band;
use crate::device::compose::{BlendCmd, Replay};
use crate::{Bits, Error, Smooth};

/// Bytes of commands in a window: the window goes to the bands when it has gathered this much (an
/// estimate).
const WINDOW_BYTES: usize = 4 << 20;

/// Bytes of the band buffers (R4): the band height — from the width, the number of planes and the
/// bit depth, not from the number of threads; no less than one row.
pub(crate) const BAND_BYTES: u64 = 4 << 20;

/// Windows that a pipeline with a one-pass band ([`Pipeline::with_single`]) holds until the end of
/// phase A: a longer list — the page is not cheap, the windows go to the bands at once. The cheap
/// pages of the measurement — no more than two windows (`measurements.md`, 'Cheap pages').
const HOLD_WINDOWS: usize = 2;

/// The phase A work `pixels` no greater than which a page without a compositor with a short list is
/// cheap: a repeat by one band for the whole pass ([`Pipeline::settle`]). Measurement
/// (`measurements.md`, 'Cheap pages'): for the cheap ones — up to 4.2·10⁸, for pages with a gain
/// from bands without a compositor — from 1.8·10⁹; 2²⁹ ≈ 5.4·10⁸ — about a quarter of a second of
/// recording by one thread.
pub(crate) const CHEAP_PIXELS: u64 = 1 << 29;

/// The values and the drawn plane mask of a command (shared by neighbouring commands).
#[derive(PartialEq, Eq)]
pub(crate) struct Ink {
    values: Vec<u16>,
    mask: Vec<bool>,
}

/// A pixel-writing command.
pub(crate) enum Cmd {
    /// Fill, stroke, text ([`Band::put`]).
    Put { runs: Runs, ink: Arc<Ink> },
    /// An image run ([`Band::span`]).
    Span {
        y: i32,
        x: (usize, usize),
        ink: Arc<Ink>,
        source: Option<Smooth>,
    },
    /// The `ImageMask` coverage at a pixel ([`Band::cover`]).
    Cover {
        y: i32,
        x: usize,
        a: u8,
        ink: Arc<Ink>,
    },
    /// A solid shading segment ([`Band::solid`]).
    Solid {
        y: i32,
        x: (i32, i32),
        cv: Arc<[u16]>,
        drawn: Arc<[bool]>,
        smooth: Option<Option<Smooth>>,
    },
    /// A linear shading segment ([`Band::linear`]).
    Linear {
        y: i32,
        x: (i32, i32),
        l: (i32, i64),
        c: Box<[i64]>,
        drawn: Arc<[bool]>,
        smooth: Option<Option<Smooth>>,
    },
    /// A periodic fill with a tiling pattern ([`Band::periodic`]).
    Periodic(Arc<Periodic>),
    /// An action on the compositor stack.
    Blend(BlendCmd),
    /// The spans of an image row ([`crate::image::paint_rows`]).
    SourceRow(Box<SourceRow>),
    /// A test probe: a band panic.
    #[cfg(test)]
    Panic,
}

/// An image row painted in phase B (S1-87 P3): phase A evaluated its samples and charged its work
/// and pixels; a band paints the spans of [`Placement::row_spans`] on its rows with the palette
/// entries of their samples, through the clip.
pub(crate) struct SourceRow {
    pub(crate) draw: Arc<RowDraw>,
    /// The image row.
    pub(crate) j: u32,
    /// The device rows of the draw's plan, [start, end) (the routing to the bands).
    pub(crate) y: (i32, i32),
    /// The palette entry of each sample; `u32::MAX` — no paint.
    pub(crate) index: Box<[u32]>,
    /// The palette: `planes` values and drawn flags per entry.
    pub(crate) values: Box<[u16]>,
    pub(crate) mask: Box<[bool]>,
}

/// The draw of the image rows of [`SourceRow`] (one per draw).
pub(crate) struct RowDraw {
    pub(crate) placement: Placement,
    /// The visible pixels of the image.
    pub(crate) vis: PixelRect,
    /// The clip.
    pub(crate) area: Arc<Area>,
    pub(crate) planes: usize,
}

/// A periodic fill (brief S1-49, part 3, rule 7): the cell sample — sets and paints in the tile
/// frame [0, `x.clip`) × [0, `y.clip`) — on the tiles of an axis-aligned lattice, clipped by the
/// drawing region. The sample raster is built by a band ([`Band::periodic`]).
pub(crate) struct Periodic {
    pub(crate) cells: Vec<(Runs, Arc<Ink>)>,
    pub(crate) x: crate::tiling::Axis,
    pub(crate) y: crate::tiling::Axis,
    /// The shift of the pattern drawing frame, px: the origin of tile k — `frame` + `start` + the
    /// shift of k.
    pub(crate) frame: (i64, i64),
    pub(crate) region: Arc<ifpdf_raster::Area>,
    /// The distinct tile origins along the axes over the region (in the pattern drawing frame).
    pub(crate) starts: (crate::tiling::Starts, crate::tiling::Starts),
}

impl Periodic {
    /// The values and drawn planes of the paint of the sample set.
    pub(crate) fn ink(ink: &Ink) -> (&[u16], &[bool]) {
        (&ink.values, &ink.mask)
    }
}

/// A cell sample record (brief S1-49, part 3, rule 7): the sets [`Target::put`] in the tile frame
/// in order; any other pixel writing (an image, coverage, shading) — the sample does not fit
/// (`other`).
pub(crate) struct Record {
    pub(crate) cells: Vec<(Runs, Arc<Ink>)>,
    pub(crate) other: bool,
    planes: usize,
    bits: Bits,
}

impl Record {
    pub(crate) fn new(planes: usize, bits: Bits) -> Record {
        Record {
            cells: Vec::new(),
            other: false,
            planes,
            bits,
        }
    }
}

/// Where the device writes: a band for the whole page (writing at once) or a command list.
pub(crate) enum Target {
    Band(Band),
    List(Sink),
    /// The bands after a pass, in row order.
    Bands(Vec<Band>),
    /// A tiling pattern cell sample ([`Record`]).
    Record(Record),
}

impl Target {
    pub(crate) fn planes(&self) -> usize {
        match self {
            Target::Band(band) => band.planes(),
            Target::List(sink) => sink.planes,
            Target::Bands(bands) => bands.first().map_or(0, Band::planes),
            Target::Record(record) => record.planes,
        }
    }

    pub(crate) fn bits(&self) -> Bits {
        match self {
            Target::Band(band) => band.bits(),
            Target::List(sink) => sink.bits,
            Target::Bands(bands) => bands.first().map_or(Bits::Eight, Band::bits),
            Target::Record(record) => record.bits,
        }
    }

    /// [`Band::put`].
    pub(crate) fn put(&mut self, runs: &Runs, values: &[u16], mask: &[bool]) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.put(runs, values, mask),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                let bytes = runs.memory() as usize;
                sink.push(
                    Cmd::Put {
                        runs: runs.clone(),
                        ink,
                    },
                    bytes,
                );
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                let ink = Arc::new(Ink {
                    values: values.to_vec(),
                    mask: mask.to_vec(),
                });
                record.cells.push((runs.clone(), ink));
                Ok(())
            }
        }
    }

    /// [`Band::periodic`].
    pub(crate) fn periodic(&mut self, periodic: Periodic) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.periodic(&periodic),
            Target::List(sink) => {
                let bytes = periodic
                    .cells
                    .iter()
                    .map(|(runs, ink)| runs.memory() as usize + ink.values.len() * 3)
                    .sum::<usize>()
                    .saturating_add(
                        usize::try_from(
                            periodic
                                .starts
                                .0
                                .bytes()
                                .saturating_add(periodic.starts.1.bytes()),
                        )
                        .unwrap_or(usize::MAX),
                    );
                sink.push(Cmd::Periodic(Arc::new(periodic)), bytes);
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::span`].
    pub(crate) fn span(
        &mut self,
        y: i32,
        x: (usize, usize),
        values: &[u16],
        mask: &[bool],
        source: Option<Smooth>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.span(y, x.0, x.1, values, mask, source),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                sink.push(Cmd::Span { y, x, ink, source }, 0);
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::cover`].
    pub(crate) fn cover(
        &mut self,
        y: i32,
        x: usize,
        a: u8,
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.cover(y, x, a, values, mask),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                sink.push(Cmd::Cover { y, x, a, ink }, 0);
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::solid`].
    pub(crate) fn solid(
        &mut self,
        y: i32,
        x: (i32, i32),
        cv: &[u16],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.solid(y, x, cv, drawn, smooth),
            Target::List(sink) => {
                let (cv, drawn) = sink.shade(cv, drawn);
                let bytes = cv.len() * 2;
                sink.push(
                    Cmd::Solid {
                        y,
                        x,
                        cv,
                        drawn,
                        smooth,
                    },
                    bytes,
                );
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::linear`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linear(
        &mut self,
        y: i32,
        x: (i32, i32),
        l: (i32, i64),
        c0: &[i64],
        c1: &[i64],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.linear(y, x, l, c0, c1, drawn, smooth),
            Target::List(sink) => {
                let (_, drawn) = sink.shade(&[], drawn);
                let c: Box<[i64]> = c0.iter().chain(c1).copied().collect();
                let bytes = c.len() * 8;
                sink.push(
                    Cmd::Linear {
                        y,
                        x,
                        l,
                        c,
                        drawn,
                        smooth,
                    },
                    bytes,
                );
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }
}

/// The colour and drawn planes of a shading segment.
type Shade = (Arc<[u16]>, Arc<[bool]>);

/// A command window and its layout by bands.
#[derive(Default)]
pub(crate) struct Window {
    cmds: Vec<Cmd>,
    /// The commands of a window held by a page record (brief S1-178 P2, D9), instead of `cmds`:
    /// runs of a record's command chunks, in order (the chunk, its first command, the count).
    parts: Vec<(Arc<Vec<Cmd>>, usize, usize)>,
    /// The number of the first command of the window in the pass (the order of band errors,
    /// [`Pipeline::finish`]).
    base: u64,
    /// The command numbers of the window for all bands.
    all: Vec<u32>,
    /// The command numbers of the window by band: the commands that touch the rows of a band but
    /// not of all bands.
    own: Vec<Vec<u32>>,
    /// The bands with their own commands in the window (in order; counted before the pipeline
    /// lock).
    touched: Vec<usize>,
}

impl Window {
    /// The number of commands in the window.
    fn len(&self) -> usize {
        if self.parts.is_empty() {
            self.cmds.len()
        } else {
            self.parts.iter().map(|part| part.2).sum()
        }
    }

    /// The command `k` of the window.
    fn cmd(&self, k: usize) -> Option<&Cmd> {
        if self.parts.is_empty() {
            return self.cmds.get(k);
        }
        let mut k = k;
        for (chunk, from, count) in &self.parts {
            if k < *count {
                return chunk.get(from + k);
            }
            k -= count;
        }
        None
    }

    /// A band has no commands in the window.
    fn idle(&self, slot: usize) -> bool {
        self.all.is_empty() && self.own.get(slot).is_none_or(Vec::is_empty)
    }

    /// The window layout for one band for the whole pass: its commands — the commands of all bands
    /// and the band's own commands, in window order, each once; a command that touched no band does
    /// not touch it either.
    fn merge(&mut self) {
        if self.own.is_empty() {
            return;
        }
        let mut mark = vec![false; self.len()];
        for &k in self.all.iter().chain(self.own.iter().flatten()) {
            if let Some(m) = mark.get_mut(k as usize) {
                *m = true;
            }
        }
        self.all = (mark.iter().enumerate())
            .filter(|(_, m)| **m)
            .map(|(k, _)| u32::try_from(k).unwrap_or(u32::MAX))
            .collect();
        self.own = Vec::new();
        self.touched = Vec::new();
    }
}

/// The bytes of a command number in the window layout.
const INDEX_BYTES: usize = std::mem::size_of::<u32>();

/// Recording the commands of phase A: a window up to [`WINDOW_BYTES`], then — to the bands.
pub(crate) struct Sink {
    pipe: Arc<Pipeline>,
    /// A hand-over saw the cancel flag (brief S1-174, D4 item 2): A records nothing more, and
    /// every painting call answers [`Error::Cancelled`].
    cancelled: bool,
    window: Window,
    bytes: usize,
    last: Option<Arc<Ink>>,
    shade: Option<Shade>,
    planes: usize,
    bits: Bits,
    /// The capture of a page record (brief S1-178 P2, D9) and the number of this sink in it.
    capture: Option<(Arc<Mutex<Capture>>, u8)>,
}

/// The fill list as a page record keeps it (brief S1-178 P2, D9): the commands of phase A in
/// hand-over order, each with the data bytes the [`Sink`] counts, shared with the windows that
/// carried them, without a band layout and without the hand-over batches. A flush forced other
/// than by the byte count is a step of its own, repeated by a replay.
#[derive(Default)]
pub(crate) struct Capture {
    /// The commands of each sink (0: the device, 1: the compositor), in the chunks handed over.
    chunks: [Vec<Arc<Vec<Cmd>>>; 2],
    steps: Vec<Step>,
    /// The heap bytes (brief S1-178 P2, D12): the command vectors' capacity and the command data.
    bytes: u64,
    /// The store limit: past it the capture is dropped.
    limit: u64,
    dropped: bool,
}

#[derive(Clone, Copy)]
enum Step {
    /// A command of a sink with its data bytes.
    Push(u8, usize),
    /// A flush of a sink forced other than by the byte count.
    Flush(u8),
}

impl Capture {
    pub(crate) fn new(limit: u64) -> Capture {
        Capture {
            limit,
            ..Capture::default()
        }
    }

    /// The heap bytes of the capture; `None` once it was dropped.
    pub(crate) fn bytes(&self) -> Option<u64> {
        (!self.dropped).then_some(self.bytes)
    }

    fn charge(&mut self, bytes: usize) {
        self.bytes = self.bytes.saturating_add(bytes as u64);
        if self.bytes > self.limit {
            self.dropped = true;
            self.chunks = [Vec::new(), Vec::new()];
            self.steps = Vec::new();
        }
    }

    fn step(&mut self, step: Step, bytes: usize) {
        if self.dropped {
            return;
        }
        let grow = if self.steps.len() == self.steps.capacity() {
            self.steps.capacity().max(4) * std::mem::size_of::<Step>()
        } else {
            0
        };
        self.steps.push(step);
        self.charge(bytes + grow);
    }

    /// The commands of a sink's window, handed over: kept as a chunk the window shares.
    fn chunk(&mut self, sink: u8, chunk: &Arc<Vec<Cmd>>) {
        if self.dropped {
            return;
        }
        if let Some(chunks) = self.chunks.get_mut(usize::from(sink)) {
            chunks.push(Arc::clone(chunk));
        }
        self.charge(chunk.capacity() * std::mem::size_of::<Cmd>());
    }

    /// The capture pushed again through `sinks` (the device's and the compositor's), whose
    /// layouts are the replaying render's own: their hand-overs end where a fresh render's would.
    /// Stops at a cancel seen by a hand-over: `false`.
    pub(crate) fn replay(&self, sinks: &mut [Option<&mut Sink>; 2]) -> bool {
        let mut next = [(0usize, 0usize); 2];
        for step in &self.steps {
            match *step {
                Step::Push(id, bytes) => {
                    let i = usize::from(id);
                    let (Some(chunks), Some(at)) = (self.chunks.get(i), next.get_mut(i)) else {
                        continue;
                    };
                    while chunks.get(at.0).is_some_and(|chunk| at.1 >= chunk.len()) {
                        *at = (at.0 + 1, 0);
                    }
                    let (Some(chunk), Some(Some(sink))) = (chunks.get(at.0), sinks.get_mut(i))
                    else {
                        continue;
                    };
                    sink.push_kept(chunk, at.1, bytes);
                    at.1 += 1;
                    if sink.cancelled {
                        return false;
                    }
                }
                Step::Flush(id) => {
                    if let Some(Some(sink)) = sinks.get_mut(usize::from(id)) {
                        sink.flush();
                        if sink.cancelled {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

impl Sink {
    pub(crate) fn new(pipe: Arc<Pipeline>, planes: usize, bits: Bits) -> Sink {
        Sink {
            pipe,
            cancelled: false,
            window: Window::default(),
            bytes: 0,
            last: None,
            shade: None,
            planes,
            bits,
            capture: None,
        }
    }

    /// Capture the commands for a page record (brief S1-178 P2, D9) as sink `id` of `capture`.
    pub(crate) fn capture(&mut self, capture: &Arc<Mutex<Capture>>, id: u8) {
        self.capture = Some((Arc::clone(capture), id));
    }

    fn captured(&self, f: impl FnOnce(&mut Capture, u8)) {
        if let Some((capture, id)) = &self.capture {
            f(&mut capture.lock().unwrap_or_else(|e| e.into_inner()), *id);
        }
    }

    /// A command of a page record into the window, by this sink's own band layout (brief S1-178
    /// P2, D9): counted as [`Sink::push`] counts it.
    fn push_kept(&mut self, chunk: &Arc<Vec<Cmd>>, at: usize, bytes: usize) {
        if self.cancelled {
            return;
        }
        let Some(cmd) = chunk.get(at) else {
            return;
        };
        let index = u32::try_from(self.window.len()).unwrap_or(u32::MAX);
        let routed = self.route(cmd, index);
        match self.window.parts.last_mut() {
            Some((last, from, count)) if Arc::ptr_eq(last, chunk) && *from + *count == at => {
                *count += 1;
            }
            _ => self.window.parts.push((Arc::clone(chunk), at, 1)),
        }
        self.bytes += bytes + std::mem::size_of::<Cmd>() + routed;
        if self.bytes >= WINDOW_BYTES {
            self.hand_over();
        }
    }

    /// The command `index` of the window into its layout by bands: the routing index bytes.
    fn route(&mut self, cmd: &Cmd, index: u32) -> usize {
        let bands = self.pipe.rows.len();
        let touched = self.pipe.route(cmd);
        if touched.len() >= bands {
            self.window.all.push(index);
            INDEX_BYTES
        } else {
            if self.window.own.len() < bands {
                self.window.own.resize_with(bands, Vec::new);
            }
            for slot in touched.clone() {
                if let Some(own) = self.window.own.get_mut(slot) {
                    own.push(index);
                }
            }
            touched.len() * INDEX_BYTES
        }
    }

    /// A command into the window and into the window layout by bands; `bytes` — its data beyond the
    /// command itself (the layout — into the window count).
    pub(crate) fn push(&mut self, cmd: Cmd, bytes: usize) {
        if self.cancelled {
            return;
        }
        if self.window.cmds.capacity() == 0 {
            // A window is no larger than `WINDOW_BYTES` — it has no more commands than that:
            // without reallocations while recording.
            self.window
                .cmds
                .reserve_exact(WINDOW_BYTES / std::mem::size_of::<Cmd>() + 1);
        }
        let index = u32::try_from(self.window.cmds.len()).unwrap_or(u32::MAX);
        let routed = self.route(&cmd, index);
        self.window.cmds.push(cmd);
        self.captured(|capture, id| capture.step(Step::Push(id, bytes), bytes));
        self.bytes += bytes + std::mem::size_of::<Cmd>() + routed;
        if self.bytes >= WINDOW_BYTES {
            self.hand_over();
        }
    }

    /// The window — to the bands, forced (a page record repeats it, brief S1-178 P2, D9).
    pub(crate) fn flush(&mut self) {
        self.captured(|capture, id| capture.step(Step::Flush(id), 0));
        self.hand_over();
    }

    /// The window — to the bands. Once the cancel flag is set, the window is dropped, the bands
    /// stop, and nothing more is recorded (brief S1-174, D4 item 2).
    fn hand_over(&mut self) {
        if self.window.len() == 0 {
            return;
        }
        if self.pipe.cancelled() {
            self.cancelled = true;
            self.window = Window::default();
            self.bytes = 0;
            return;
        }
        let mut window = std::mem::take(&mut self.window);
        self.bytes = 0;
        if let Some((capture, id)) = &self.capture {
            let mut capture = capture.lock().unwrap_or_else(|e| e.into_inner());
            if !capture.dropped && !window.cmds.is_empty() {
                let mut cmds = std::mem::take(&mut window.cmds);
                cmds.shrink_to_fit();
                let chunk = Arc::new(cmds);
                capture.chunk(*id, &chunk);
                let count = chunk.len();
                window.parts = vec![(chunk, 0, count)];
            }
        }
        window.touched = (window.own.iter().enumerate())
            .filter(|(_, own)| !own.is_empty())
            .map(|(slot, _)| slot)
            .collect();
        self.pipe.send(window);
    }

    /// The paint of a command: the same `Arc` as the previous one if the values and the mask are
    /// the same.
    fn ink(&mut self, values: &[u16], mask: &[bool]) -> Arc<Ink> {
        if let Some(last) = &self.last
            && last.values == values
            && last.mask == mask
        {
            return Arc::clone(last);
        }
        let ink = Arc::new(Ink {
            values: values.to_vec(),
            mask: mask.to_vec(),
        });
        self.last = Some(Arc::clone(&ink));
        ink
    }

    /// The colour and drawn planes of a shading segment (shared by neighbouring ones).
    fn shade(&mut self, cv: &[u16], drawn: &[bool]) -> (Arc<[u16]>, Arc<[bool]>) {
        if let Some((c, d)) = &self.shade
            && &c[..] == cv
            && &d[..] == drawn
        {
            return (Arc::clone(c), Arc::clone(d));
        }
        let pair: (Arc<[u16]>, Arc<[bool]>) = (cv.into(), drawn.into());
        self.shade = Some((Arc::clone(&pair.0), Arc::clone(&pair.1)));
        pair
    }

    /// [`Error::Cancelled`] once a hand-over saw the cancel flag: a painting call stops its
    /// operator then, so one heavy operator is bounded by the window size.
    fn check(&self) -> Result<(), Error> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// The band pipeline.
    pub(crate) fn pipe(&self) -> &Arc<Pipeline> {
        &self.pipe
    }
}

/// A phase B band: buffers, the band compositor stack, the first error.
pub(crate) struct Job {
    pub(crate) band: Band,
    pub(crate) replay: Option<Replay>,
    /// The first error of a band: the command number and the error; after that the band does not
    /// write.
    error: Option<(u64, Error)>,
    /// The `pixels` work of the band compositor, already added to the shared counter.
    pixels: u64,
}

impl Job {
    pub(crate) fn new(band: Band, replay: Option<Replay>) -> Job {
        Job {
            band,
            replay,
            error: None,
            pixels: 0,
        }
    }

    /// A band and its compositor stack.
    pub(crate) fn into_parts(self) -> (Band, Option<Replay>) {
        (self.band, self.replay)
    }

    /// A repeat of the window on the band `slot`: its commands and the commands of all bands — in
    /// window order.
    fn run(&mut self, slot: usize, window: &Window, pipe: &Pipeline) {
        let own = window.own.get(slot).map_or(&[][..], Vec::as_slice);
        let (mut own, mut all) = (own.iter().peekable(), window.all.iter().peekable());
        let mut applied = 0u64;
        loop {
            let next = match (own.peek(), all.peek()) {
                (Some(a), Some(b)) if a < b => own.next(),
                (Some(_), None) => own.next(),
                _ => all.next(),
            };
            let Some(&k) = next else {
                break;
            };
            if self.error.is_some() || pipe.stop.load(Ordering::Relaxed) || pipe.cancelled() {
                break;
            }
            let Some(cmd) = window.cmd(k as usize) else {
                continue;
            };
            let index = window.base + u64::from(k);
            applied += 1;
            let result = self.apply(cmd);
            if let Some(replay) = &self.replay {
                let pixels = replay.pixels();
                let delta = pixels.saturating_sub(self.pixels);
                self.pixels = pixels;
                if delta > 0 && add(&pipe.pixels, delta) > pipe.pixels_limit {
                    pipe.stop.store(true, Ordering::Relaxed);
                    pipe.over.store(true, Ordering::Relaxed);
                }
                // Memory (R3, R4): the stacks of all bands live the whole pass — the sum of the
                // band peaks is the count, each growth charged to the shared budget before its
                // allocation (S1-94: on several threads the bands in flight no longer allocate past
                // it before the check). A refusal does not depend on the schedule (a band peak is a
                // function of its commands, the sum is over the limit or not), and the live memory
                // of the bands does not exceed the limit.
                if pipe.memory.used() > pipe.memory.limit() {
                    pipe.stop.store(true, Ordering::Relaxed);
                    pipe.over_memory.store(true, Ordering::Relaxed);
                }
            }
            if let Err(error) = result {
                self.error = Some((index, error));
            }
        }
        pipe.applied.fetch_add(applied, Ordering::Relaxed);
    }

    fn apply(&mut self, cmd: &Cmd) -> Result<(), Error> {
        let band = &mut self.band;
        match cmd {
            Cmd::Put { runs, ink } => band.put(runs, &ink.values, &ink.mask),
            Cmd::Span { y, x, ink, source } => {
                band.span(*y, x.0, x.1, &ink.values, &ink.mask, *source)
            }
            Cmd::Cover { y, x, a, ink } => band.cover(*y, *x, *a, &ink.values, &ink.mask),
            Cmd::Solid {
                y,
                x,
                cv,
                drawn,
                smooth,
            } => band.solid(*y, *x, cv, drawn, *smooth),
            Cmd::Linear {
                y,
                x,
                l,
                c,
                drawn,
                smooth,
            } => {
                let (c0, c1) = c.split_at(c.len() / 2);
                band.linear(*y, *x, *l, c0, c1, drawn, *smooth)
            }
            Cmd::Periodic(periodic) => band.periodic(periodic),
            Cmd::SourceRow(row) => crate::image::paint_rows(band, row),
            Cmd::Blend(cmd) => match self.replay.as_mut() {
                Some(replay) => replay.apply(cmd, band),
                None => Ok(()),
            },
            #[cfg(test)]
            Cmd::Panic => panic!("test probe: band panic"),
        }
    }
}

/// The bands of a pass and the command windows in progress.
pub(crate) struct Pipeline {
    state: Mutex<State>,
    /// To the fill threads: there is a task or the end.
    ready: Condvar,
    /// To phase A: a window is freed.
    space: Condvar,
    /// The band rows in order (the window layout, [`Pipeline::route`]).
    rows: Vec<(i64, i64)>,
    /// Bands in a row of equal height (the last one not higher): the first row and the height — the
    /// band number of a row by division, without search.
    step: Option<(i64, i64)>,
    /// Applications of 'command × band' (the measure of phase B work: commands and touched bands).
    applied: AtomicU64,
    /// No more windows in progress (the memory budget of the list).
    budget: usize,
    /// The fill threads.
    threads: usize,
    /// The `pixels` work of the compositor of all bands (the additive limit of B, R4).
    pixels: AtomicU64,
    pixels_limit: u64,
    /// The sum of the memory peaks of the band compositors and its limit (the budget of the page
    /// compositor), shared with the band stacks ([`ifpdf_blend::Work::shared`]).
    memory: Arc<ifpdf_blend::Shared>,
    /// The bands no longer write: the sum of `pixels` or of the memory peaks is above the limit, a
    /// panic.
    stop: AtomicBool,
    over: AtomicBool,
    over_memory: AtomicBool,
    panicked: AtomicBool,
    /// The cancel flag of the run ([`Pipeline::with_cancel`]; brief S1-174, D4 items 2, 3).
    cancel: ifpdf_host::Cancel,
}

struct State {
    /// The windows in progress and the number of bands that still need the window (bands with
    /// commands in it).
    windows: VecDeque<(Arc<Window>, usize)>,
    /// A band for the whole pass ([`Pipeline::with_single`]): while it exists, the windows of A are
    /// kept in `held` (no more than [`HOLD_WINDOWS`]); `None` — the windows go to the bands at
    /// once. On the heap: the pipeline state under the lock is small (all threads take the lock).
    single: Option<Box<Job>>,
    held: Vec<Window>,
    /// The bands are reduced to one ([`Pipeline::settle`]): the windows — by its layout.
    merged: bool,
    /// The number of the window `windows[0]`.
    first: usize,
    /// Commands in the handed-over windows.
    sent: u64,
    /// A has finished: there will be no new windows.
    closed: bool,
    slots: Vec<Slot>,
    /// Bands with a task: (window number, band), the oldest window first.
    queue: BinaryHeap<Reverse<(usize, usize)>>,
    /// Bands in progress on threads.
    busy: usize,
}

/// A pass band: in progress on a thread (`job` — `None`), in the task queue (the window `next` with
/// its commands) or waiting for a window with its commands (`waiting`).
struct Slot {
    job: Option<Job>,
    /// The window number of a band: in progress or the next one with its commands ([`skip`]).
    next: usize,
    /// There are no commands of the band in the windows in progress; `next` is stale.
    waiting: bool,
}

/// A task: a band, its window.
type Task = (usize, Job, Arc<Window>);

impl Pipeline {
    pub(crate) fn new(
        mut jobs: Vec<Job>,
        threads: usize,
        (pixels_limit, carry): (u64, u64),
        memory_limit: u64,
    ) -> Pipeline {
        let memory = Arc::new(ifpdf_blend::Shared::new(memory_limit));
        for replay in jobs.iter_mut().filter_map(|job| job.replay.as_mut()) {
            replay.work.shared = Some(Arc::clone(&memory));
        }
        let rows: Vec<(i64, i64)> = jobs
            .iter()
            .map(|job| {
                let rows = job.band.rows();
                (rows.start as i64, rows.end as i64)
            })
            .collect();
        let step = rows.first().and_then(|&(start, end)| {
            let height = end - start;
            let last = rows.len() - 1;
            let uniform = rows.iter().enumerate().all(|(i, &(a, b))| {
                a == start + i as i64 * height && (b - a == height || (i == last && b > a))
            });
            (height > 0 && uniform).then_some((start, height))
        });
        Pipeline {
            rows,
            step,
            applied: AtomicU64::new(0),
            state: Mutex::new(State {
                windows: VecDeque::new(),
                single: None,
                held: Vec::new(),
                merged: false,
                first: 0,
                sent: 0,
                closed: false,
                slots: jobs
                    .into_iter()
                    .map(|job| Slot {
                        job: Some(job),
                        next: 0,
                        waiting: true,
                    })
                    .collect(),
                queue: BinaryHeap::new(),
                busy: 0,
            }),
            ready: Condvar::new(),
            space: Condvar::new(),
            budget: 2 * threads.max(1) + 2,
            threads: threads.max(1),
            pixels: AtomicU64::new(carry),
            pixels_limit,
            memory,
            stop: AtomicBool::new(false),
            over: AtomicBool::new(false),
            over_memory: AtomicBool::new(false),
            panicked: AtomicBool::new(false),
            cancel: ifpdf_host::Cancel::new(),
        }
    }

    /// The cancel flag the pipeline polls: per command in phase B, at every hand-over and before
    /// waiting for window space in phase A.
    pub(crate) fn with_cancel(mut self, cancel: ifpdf_host::Cancel) -> Pipeline {
        self.cancel = cancel;
        self
    }

    /// A poll of the cancel flag: once it is set, the bands stop (`stop`), so no thread waits for
    /// them.
    fn cancelled(&self) -> bool {
        let cancelled = self.cancel.is_cancelled();
        if cancelled {
            self.stop.store(true, Ordering::Relaxed);
        }
        cancelled
    }

    /// A cheap page (coordinator decision, part 3, cheap pages): `job` — a band for all rows of the
    /// pass. The windows of A are held until [`Pipeline::settle`], while there are no more than
    /// [`HOLD_WINDOWS`] of them; a cheap page is repeated by this one band — without band buffers
    /// and their assembly, the output is the same (a band is a function of the commands and its own
    /// rows).
    pub(crate) fn with_single(self, job: Job) -> Pipeline {
        self.lock().single = Some(Box::new(job));
        self
    }

    /// The end of phase A recording: `cheap` — the page is cheap, the repeat — by a band for the
    /// whole pass (if the windows are still held); otherwise the held windows — to the bands.
    pub(crate) fn settle(&self, cheap: bool) {
        let mut state = self.lock();
        let Some(single) = state.single.take() else {
            return;
        };
        if cheap {
            state.slots = vec![Slot {
                job: Some(*single),
                next: 0,
                waiting: true,
            }];
            state.merged = true;
        }
        for window in std::mem::take(&mut state.held) {
            self.dispatch(&mut state, window);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The bands whose rows a command touches: row commands — the band of the row `y`, sets — the
    /// bands of the frame, the rest (the structure of the compositor stack) — all.
    fn route(&self, cmd: &Cmd) -> std::ops::Range<usize> {
        let rows = match cmd {
            Cmd::Periodic(periodic) => {
                let b = periodic.region.outer();
                if b.y0 >= b.y1 {
                    return 0..0;
                }
                (i64::from(b.y0), i64::from(b.y1))
            }
            Cmd::Put { runs, .. } | Cmd::Blend(BlendCmd::Runs { runs, .. }) => {
                match runs.bounds() {
                    Some(b) => (i64::from(b.y0), i64::from(b.y1)),
                    None => return 0..0,
                }
            }
            Cmd::Span { y, .. }
            | Cmd::Cover { y, .. }
            | Cmd::Solid { y, .. }
            | Cmd::Linear { y, .. } => (i64::from(*y), i64::from(*y) + 1),
            Cmd::Blend(BlendCmd::Mark { y, .. }) => (i64::from(*y), i64::from(*y) + 1),
            Cmd::SourceRow(row) => (i64::from(row.y.0), i64::from(row.y.1)),
            _ => return 0..self.rows.len(),
        };
        if let (Some((start, height)), Some(&(_, end))) = (self.step, self.rows.last()) {
            let (a, b) = (rows.0.max(start), rows.1.min(end));
            if a >= b {
                return 0..0;
            }
            let lo = ((a - start) / height) as usize;
            let hi = ((b - 1 - start) / height) as usize + 1;
            return lo..hi.min(self.rows.len());
        }
        let lo = self.rows.partition_point(|&(_, end)| end <= rows.0);
        let hi = self.rows.partition_point(|&(start, _)| start < rows.1);
        lo..hi.max(lo)
    }

    /// The rows of the pass bands: [start, end) of each.
    #[cfg(test)]
    pub(crate) fn band_spans(&self) -> Vec<(i64, i64)> {
        self.rows.clone()
    }

    /// Applications of 'command × band' per pass.
    #[cfg(test)]
    pub(crate) fn applied(&self) -> u64 {
        self.applied.load(Ordering::Relaxed)
    }

    /// A window from A. Windows in progress above the budget — A itself fills the oldest (with one
    /// thread otherwise — a deadlock; review A-12).
    fn send(&self, window: Window) {
        let mut state = self.lock();
        if state.single.is_some() {
            if state.held.len() < HOLD_WINDOWS {
                state.held.push(window);
                return;
            }
            // A longer list: the page is not cheap.
            state.single = None;
            for held in std::mem::take(&mut state.held) {
                self.dispatch(&mut state, held);
            }
        }
        while state.windows.len() >= self.budget {
            match take(&mut state) {
                Some(task) => {
                    drop(state);
                    let done = self.run(task);
                    state = self.lock();
                    self.put_back(&mut state, done);
                }
                None => {
                    if self.cancelled() {
                        // The window is dropped: the run is cancelled, and A stops at its next
                        // hand-over.
                        return;
                    }
                    state = self.space.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
        self.dispatch(&mut state, window);
    }

    /// The window — into work: to the bands with its commands.
    fn dispatch(&self, state: &mut State, mut window: Window) {
        if state.merged {
            window.merge();
        }
        window.base = state.sent;
        state.sent += window.len() as u64;
        // The bands with the commands of the window: all (shared commands) or their own.
        let targets: Vec<usize> = match window.all.is_empty() {
            true => std::mem::take(&mut window.touched),
            false => (0..state.slots.len()).collect(),
        };
        let index = state.first + state.windows.len();
        state.windows.push_back((Arc::new(window), targets.len()));
        // The waiting bands — into the queue.
        for slot in targets {
            if let Some(s) = state.slots.get_mut(slot)
                && s.waiting
            {
                s.waiting = false;
                s.next = index;
                state.queue.push(Reverse((index, slot)));
                self.ready.notify_one();
            }
        }
        self.release(state);
    }

    /// A task; a band panic — its error and the stop of all bands (no thread waits for a band that
    /// will not return; security review of part 3).
    fn run(&self, (slot, mut job, window): Task) -> (usize, Job) {
        if catch_unwind(AssertUnwindSafe(|| job.run(slot, &window, self))).is_err() {
            self.panicked.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
        }
        (slot, job)
    }

    /// A band filled the window: the window is no longer needed by it; the next window with its
    /// commands — into the queue; windows needed by no band are freed.
    fn put_back(&self, state: &mut State, (slot, job): (usize, Job)) {
        state.busy = state.busy.saturating_sub(1);
        let first = state.first;
        let Some(s) = state.slots.get_mut(slot) else {
            return;
        };
        s.job = Some(job);
        let done = s.next;
        s.next += 1;
        if let Some((_, pending)) = done
            .checked_sub(first)
            .and_then(|i| state.windows.get_mut(i))
        {
            *pending = pending.saturating_sub(1);
        }
        let end = state.first + state.windows.len();
        match skip(state, slot) {
            Some(next) if next < end => {
                state.queue.push(Reverse((next, slot)));
                self.ready.notify_one();
            }
            _ => {
                if let Some(s) = state.slots.get_mut(slot) {
                    s.waiting = true;
                }
            }
        }
        self.release(state);
        if state.closed && state.busy == 0 && state.queue.is_empty() {
            self.ready.notify_all();
        }
    }

    /// The windows at the start that no band needs are freed; A — room for a window.
    fn release(&self, state: &mut State) {
        let mut freed = false;
        while state
            .windows
            .front()
            .is_some_and(|(_, pending)| *pending == 0)
        {
            state.windows.pop_front();
            state.first += 1;
            freed = true;
        }
        if freed {
            self.space.notify_one();
        }
    }

    /// A fill thread: tasks while A has not finished and the windows are not filled.
    pub(crate) fn work(&self) {
        let mut state = self.lock();
        loop {
            // More tasks than threads — a batch (its share of the queue): fewer lock grabs on small
            // tasks (many bands, few commands in each).
            let share = state.queue.len().div_ceil(self.threads).max(1);
            let tasks: Vec<Task> = std::iter::from_fn(|| take(&mut state))
                .take(share)
                .collect();
            if !tasks.is_empty() {
                drop(state);
                let done: Vec<(usize, Job)> =
                    tasks.into_iter().map(|task| self.run(task)).collect();
                state = self.lock();
                for done in done {
                    self.put_back(&mut state, done);
                }
                continue;
            }
            if state.closed && state.busy == 0 {
                self.ready.notify_all();
                return;
            }
            state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// A has finished; the held windows — to the bands.
    pub(crate) fn close(&self) {
        self.settle(false);
        self.lock().closed = true;
        self.ready.notify_all();
    }

    /// The bands in row order (after [`Pipeline::close`] and [`Pipeline::work`]) and the error of
    /// B: a refusal of the additive limit — before the others; otherwise the first by command
    /// order, with an equal number — the band with the smaller y0.
    pub(crate) fn finish(&self) -> (Vec<Job>, Option<Error>) {
        let mut state = self.lock();
        let jobs: Vec<Job> = state.slots.drain(..).filter_map(|s| s.job).collect();
        if self.panicked.load(Ordering::Relaxed) {
            let error = Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                "band painting: panic".to_string(),
            ));
            return (jobs, Some(error));
        }
        if self.over_memory.load(Ordering::Relaxed) {
            let error = Error::Limit {
                what: "memory",
                need: self.memory.limit().saturating_add(1),
                limit: self.memory.limit(),
            };
            return (jobs, Some(error));
        }
        if self.over.load(Ordering::Relaxed) {
            let error = Error::Limit {
                what: "pixels",
                need: self.pixels_limit.saturating_add(1),
                limit: self.pixels_limit,
            };
            return (jobs, Some(error));
        }
        let mut first: Option<(u64, Error)> = None;
        for job in &jobs {
            if let Some((index, error)) = &job.error
                && first.as_ref().is_none_or(|(i, _)| index < i)
            {
                first = Some((*index, error.clone()));
            }
        }
        (jobs, first.map(|(_, error)| error))
    }
}

/// The end of phase A on any exit from it (a panic too): the B threads do not wait forever.
pub(crate) struct Close<'a>(pub(crate) &'a Pipeline);

impl Drop for Close<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Add to the shared counter; the result.
fn add(total: &AtomicU64, delta: u64) -> u64 {
    total
        .fetch_add(delta, Ordering::Relaxed)
        .saturating_add(delta)
}

/// The task with the smallest window number (the oldest window is freed first).
fn take(state: &mut State) -> Option<Task> {
    let Reverse((index, slot)) = state.queue.pop()?;
    let window = Arc::clone(&state.windows.get(index.checked_sub(state.first)?)?.0);
    let job = state.slots.get_mut(slot)?.job.take()?;
    state.busy += 1;
    Some((slot, job, window))
}

/// A band not in progress skips the windows where it has no commands; the result — its window (with
/// its commands or the end), `None` — the band is in progress.
fn skip(state: &mut State, slot: usize) -> Option<usize> {
    let State {
        windows,
        first,
        slots,
        ..
    } = state;
    let s = slots.get_mut(slot)?;
    s.job.as_ref()?;
    while s
        .next
        .checked_sub(*first)
        .and_then(|i| windows.get(i))
        .is_some_and(|(w, _)| w.idle(slot))
    {
        s.next += 1;
    }
    Some(s.next)
}

/// Rows in a band (R4): the band buffers are about [`BAND_BYTES`]; no less than one row.
pub(crate) fn band_rows(width: u32, planes: usize, bits: Bits, compose: bool) -> u32 {
    let sample = match bits {
        Bits::Eight => 1u64,
        Bits::Sixteen => 2,
    };
    // Compositor: the page buffer — channels and alpha.
    let planes = planes as u64 + u64::from(compose);
    let row = u64::from(width)
        .saturating_mul(planes.max(1))
        .saturating_mul(sample)
        .max(1);
    u32::try_from((BAND_BYTES / row).max(1)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use ifpdf_model::Name;
    use ifpdf_raster::PixelRect;

    use super::*;

    /// The result of `f` no later than `seconds` seconds; a hang is a test failure, not an endless
    /// run.
    fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(Duration::from_secs(seconds)) {
            Ok(value) => value,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("hang longer than {seconds} s"),
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("panic instead of a result"),
        }
    }

    /// A pass of 8 bands of 2 rows, 20 windows; in the window `bad` — a band panic.
    fn pass(threads: usize, bad: usize) -> Option<Error> {
        let jobs = (0..8)
            .map(|i| {
                let band = Band::new(
                    4,
                    16,
                    i * 2..i * 2 + 2,
                    Bits::Eight,
                    1 << 20,
                    [Name::new(b"Cyan")],
                    false,
                );
                Job::new(band, None)
            })
            .collect();
        let pipe = Arc::new(Pipeline::new(jobs, threads, (u64::MAX, 0), u64::MAX));
        let ink = Arc::new(Ink {
            values: vec![65535],
            mask: vec![true],
        });
        std::thread::scope(|scope| {
            let close = Close(&pipe);
            for _ in 1..threads {
                scope.spawn(|| pipe.work());
            }
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for k in 0..20 {
                let cmd = if k == bad {
                    Cmd::Panic
                } else {
                    let rect = PixelRect {
                        x0: 0,
                        y0: 0,
                        x1: 4,
                        y1: 16,
                    };
                    Cmd::Put {
                        runs: Runs::from_rect(&rect),
                        ink: Arc::clone(&ink),
                    }
                };
                sink.push(cmd, 0);
                sink.flush();
            }
            drop(close);
            pipe.work();
        });
        pipe.finish().1
    }

    /// A band of rows `rows` of a 64 × 600 page, one plane.
    fn strip(rows: std::ops::Range<u32>) -> Band {
        Band::new(
            64,
            600,
            rows,
            Bits::Eight,
            1 << 30,
            [Name::new(b"Cyan")],
            false,
        )
    }

    /// The plane of the bands in row order.
    fn joined(bands: Vec<Band>) -> Vec<u8> {
        let parts = bands
            .into_iter()
            .map(|band| band.part(false, &[]))
            .collect();
        match crate::band::join(parts, 4)
            .expect("build")
            .0
            .pop()
            .map(|plane| plane.samples)
        {
            Some(crate::Samples::U8(samples)) => samples,
            _ => Vec::new(),
        }
    }

    /// The commands of a 64 × 600 page and their rows: 3 600 row commands (runs, coverages, shading
    /// segments), 40 sets over several rows and one over the whole height.
    fn commands() -> Vec<(Cmd, std::ops::Range<i32>)> {
        let ink = |v: u16| {
            Arc::new(Ink {
                values: vec![v],
                mask: vec![true],
            })
        };
        let rect =
            |y0: i32, y1: i32, x0: i32, x1: i32| Runs::from_rect(&PixelRect { x0, y0, x1, y1 });
        let mut cmds: Vec<(Cmd, std::ops::Range<i32>)> = Vec::new();
        cmds.push((
            Cmd::Put {
                runs: rect(0, 600, 0, 64),
                ink: ink(1000),
            },
            0..600,
        ));
        for y in 0..600i32 {
            let x = (y as usize * 7) % 50;
            cmds.push((
                Cmd::Span {
                    y,
                    x: (x, x + 9),
                    ink: ink(3000 + y as u16),
                    source: None,
                },
                y..y + 1,
            ));
            cmds.push((
                Cmd::Cover {
                    y,
                    x: x + 3,
                    a: 128,
                    ink: ink(60000),
                },
                y..y + 1,
            ));
            for k in 0..4i32 {
                let x0 = (k * 13 + y) % 60;
                let drawn: Arc<[bool]> = Arc::from([true]);
                let cmd = match k % 2 {
                    0 => Cmd::Solid {
                        y,
                        x: (x0, x0 + 4),
                        cv: Arc::from([(y as u16) * 97]),
                        drawn,
                        smooth: None,
                    },
                    _ => Cmd::Linear {
                        y,
                        x: (x0, x0 + 4),
                        l: (x0, 4),
                        c: Box::new([0, 1 << 30]),
                        drawn,
                        smooth: None,
                    },
                };
                cmds.push((cmd, y..y + 1));
            }
            if y % 15 == 0 {
                let y1 = (y + 1 + (y % 23)).min(600);
                cmds.push((
                    Cmd::Put {
                        runs: rect(y, y1, 5, 40),
                        ink: ink(20000),
                    },
                    y..y1,
                ));
            }
        }
        cmds
    }

    /// The commands [`commands`] on the bands `bands` at 4 threads: the applications of 'command ×
    /// band', the bands touched by the rows of the commands (a count without layout), the plane.
    fn banded(bands: &[std::ops::Range<u32>]) -> (u64, u64, Vec<u8>) {
        let cmds = commands();
        let expected = cmds
            .iter()
            .map(|(_, rows)| {
                let touched = |b: &&std::ops::Range<u32>| {
                    (b.start as i32) < rows.end && rows.start < b.end as i32
                };
                bands.iter().filter(touched).count() as u64
            })
            .sum();
        // Windows of about 500 commands: the layout through many windows.
        let (_, applied, plane) = replayed(bands, 500, None);
        (applied, expected, plane)
    }

    /// The commands [`commands`] on the bands `bands` in windows of `window` commands, 4 threads;
    /// `cheap` — a pipeline with a band for the whole page ([`Pipeline::with_single`]) and the
    /// result [`Pipeline::settle`]. The result: the bands after phase B, the applications, the
    /// plane.
    fn replayed(
        bands: &[std::ops::Range<u32>],
        window: usize,
        cheap: Option<bool>,
    ) -> (usize, u64, Vec<u8>) {
        let cmds = commands();
        let jobs = bands
            .iter()
            .map(|rows| Job::new(strip(rows.clone()), None))
            .collect();
        let pipe = Pipeline::new(jobs, 4, (u64::MAX, 0), u64::MAX);
        let pipe = Arc::new(match cheap {
            Some(_) => pipe.with_single(Job::new(strip(0..600), None)),
            None => pipe,
        });
        let (jobs, error) = std::thread::scope(|scope| {
            let close = Close(&pipe);
            for _ in 1..4 {
                scope.spawn(|| pipe.work());
            }
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for (cmd, _) in cmds {
                sink.push(cmd, 0);
                if sink.window.cmds.len() >= window {
                    sink.flush();
                }
            }
            sink.flush();
            if let Some(cheap) = cheap {
                pipe.settle(cheap);
            }
            drop(close);
            pipe.work();
            pipe.finish()
        });
        assert!(error.is_none());
        let count = jobs.len();
        let bands = jobs.into_iter().map(|job| job.into_parts().0).collect();
        (count, pipe.applied(), joined(bands))
    }

    /// Coordinator decision (part 3, speed of phase B): the work of phase B — commands and touched
    /// bands, not commands × bands. The page [`commands`] on 300 bands of 2 rows (the band number —
    /// by division) and on 300 bands of 1 and 3 rows (by search): the applications of 'command ×
    /// band' — as many as the bands touched by the rows of the commands, and the plane — as for one
    /// band.
    #[test]
    fn band_work_is_linear_in_commands() {
        let mut whole = Job::new(strip(0..600), None);
        let cmds = commands();
        assert!(cmds.len() > 3600);
        for (cmd, _) in &cmds {
            whole.apply(cmd).expect("one band");
        }
        let plane = joined(vec![whole.band]);
        let even: Vec<_> = (0..300).map(|i| i * 2..i * 2 + 2).collect();
        let odd: Vec<_> = (0..150)
            .flat_map(|i| [i * 4..i * 4 + 1, i * 4 + 1..i * 4 + 4])
            .collect();
        for bands in [even, odd] {
            let (applied, expected, banded) = banded(&bands);
            assert_eq!(
                applied,
                expected,
                "commands {}, bands {}: applications {applied}, bands touched {expected}",
                cmds.len(),
                bands.len()
            );
            assert!(banded == plane, "plane of the bands ≠ one band");
        }
    }

    /// A cheap page (coordinator decision, part 3, cheap pages): a short list (no more than
    /// [`HOLD_WINDOWS`] windows) of a cheap page — by one band for the whole page, each command
    /// that touches the page — once; a non-cheap page or a long list — by bands. The plane — as for
    /// one band.
    #[test]
    fn cheap_page_is_one_band() {
        let cmds = commands();
        let mut whole = Job::new(strip(0..600), None);
        for (cmd, _) in &cmds {
            whole.apply(cmd).expect("one band");
        }
        let plane = joined(vec![whole.band]);
        let on_page = cmds
            .iter()
            .filter(|(_, rows)| rows.start < 600 && rows.end > 0)
            .count() as u64;
        let bands: Vec<_> = (0..300).map(|i| i * 2..i * 2 + 2).collect();
        for (window, cheap, one) in [
            (usize::MAX, true, true),
            (usize::MAX, false, false),
            (cmds.len() / HOLD_WINDOWS + 1, true, true),
            (cmds.len() / (HOLD_WINDOWS + 1), true, false),
        ] {
            let (count, applied, banded) = replayed(&bands, window, Some(cheap));
            let case = format!("windows of {window} commands, cheap {cheap}");
            match one {
                true => {
                    assert_eq!(count, 1, "{case}: bands {count}");
                    assert_eq!(applied, on_page, "{case}: applications {applied}");
                }
                false => assert_eq!(count, bands.len(), "{case}: bands {count}"),
            }
            assert!(banded == plane, "{case}: plane ≠ one band");
        }
    }

    /// Security review of part 3: a band panic in a fill thread or in the thread of A (with a full
    /// window budget it fills itself) — a pass error, not a hang, at 1 and 4 threads.
    #[test]
    fn band_panic_is_error_not_hang() {
        for threads in [1, 4] {
            for bad in [0, 7, 19] {
                let error = within(120, move || pass(threads, bad).map(|e| format!("{e:?}")));
                assert!(
                    error.as_deref().is_some_and(|e| e.contains("panic")),
                    "threads {threads}, window {bad}: {error:?}"
                );
            }
            assert!(within(120, move || pass(threads, usize::MAX).is_none()));
        }
    }

    /// Brief S1-174, D4 item 2 (diff review 2): the bands poll the flag per command, so windows
    /// already handed over are not replayed after a cancel. The page [`commands`] goes in 4
    /// windows (under the window budget, so A fills none itself) to a 4-thread pipeline; the flag
    /// is set after A's last hand-over, so no poll of A sees it; only then do the band threads
    /// start. No command is applied, and the pass returns.
    #[test]
    fn handed_windows_are_not_replayed_after_cancel() {
        let applied = within(120, || {
            let cancel = ifpdf_host::Cancel::new();
            let jobs = (0..8)
                .map(|i| Job::new(strip(i * 75..i * 75 + 75), None))
                .collect();
            let pipe = Arc::new(
                Pipeline::new(jobs, 4, (u64::MAX, 0), u64::MAX).with_cancel(cancel.clone()),
            );
            let cmds = commands();
            let window = cmds.len().div_ceil(4);
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for (cmd, _) in cmds {
                sink.push(cmd, 0);
                if sink.window.cmds.len() >= window {
                    sink.flush();
                }
            }
            sink.flush();
            cancel.cancel();
            std::thread::scope(|scope| {
                let close = Close(&pipe);
                for _ in 1..4 {
                    scope.spawn(|| pipe.work());
                }
                drop(close);
                pipe.work();
            });
            let _ = pipe.finish();
            pipe.applied()
        });
        assert_eq!(applied, 0);
    }
}
