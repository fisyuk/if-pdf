//! The prepared page (brief S1-215 P4 (C), `design.md`, 'The prepared page (C)'): every call the
//! interpreter made to the device in a fresh render of a window at one level, in order, with its
//! arguments and answers as an owned copy, so that a later window of that level replays them
//! without the content walk. The calls depend on the resolution (the gs matrix chain, the glyph
//! chain, the tiles a cell runs for); everything the device derives is recomputed at replay.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::{Arc, Weak};

use ifpdf_content::{
    Clip, Color, ColorOwned, Flow, Font, GState, GStateOwned, Glyph, Lookup, Operator,
    OperatorOwned, Paint, PaintKindOwned, PaintOwned, Scope, ScopeOwned, Sink, SoftMask, Tile,
    Tiling, TilingOwned,
};
use ifpdf_model::{Object, Resources};

use crate::device::{Device, Site, site_bytes};
use crate::kept::Charge;

/// The bytes a recording asks its store for at a time.
const CHUNK: u64 = 1 << 20;

/// The replay polls the cancel flag once per this many calls, as the walk polls it once per 1024
/// counted operators.
const CANCEL_POLL: usize = 1024;

/// One call of the walk with its answer.
pub(crate) enum Call {
    Operator {
        op: OperatorOwned,
        state: Arc<GStateOwned>,
        flow: Flow,
    },
    Paint {
        paint: Box<PaintOwned>,
        state: Arc<GStateOwned>,
        flow: Flow,
        /// The drawing's path sites with their outside work (brief S1-215 P4 (C), the shortcut).
        sites: Option<Arc<[Site]>>,
    },
    Enter {
        scope: Box<ScopeOwned>,
        flow: Flow,
    },
    Leave {
        scope: Box<ScopeOwned>,
    },
    Width {
        font: Arc<Font>,
        code: u32,
        hidden: bool,
        answer: Option<f64>,
    },
    FontMatrix {
        font: Arc<Font>,
        answer: Option<[f32; 2]>,
    },
    SubstituteType1 {
        font: Arc<Font>,
        answer: Option<[f32; 2]>,
    },
    CidMatrix {
        font: Arc<Font>,
        code: u32,
        answer: Option<[f32; 4]>,
    },
    Tiles {
        tiling: Box<TilingOwned>,
        answer: Option<usize>,
    },
    TilesAgain {
        answer: Option<usize>,
    },
    Tile {
        index: usize,
        answer: Option<Tile>,
    },
    Marked {
        font: Arc<Font>,
        glyphs: Vec<Glyph>,
        answer: Option<[f64; 4]>,
    },
}

/// A shared node whose life the device watches, by the address of the record's copy.
#[derive(Clone, Copy)]
enum Dead {
    Clip(usize),
    Mask(usize),
}

/// The calls of one walk and the bytes they hold.
///
/// The device watches the life of clip nodes and soft masks (the clip cache's sweep,
/// `Device::bounds`, the compositor's mask records): what it holds and counts depends on whether
/// anybody else still holds them. The record therefore never holds the walk's own nodes: it holds
/// copies, and `deaths` the call before which each node of the walk was dropped; a replay hands the
/// device copies of its own and drops each before the same call.
pub(crate) struct Calls {
    pub(crate) calls: Vec<Call>,
    deaths: Vec<(usize, Dead)>,
    pub(crate) bytes: u64,
}

/// A sink between the interpreter and the device that forwards every call and keeps its owned
/// form. The recording is charged to the store in chunks; once a chunk is refused it drops what it
/// kept and only forwards.
pub(crate) struct Recorder<'a, 'r, 'd> {
    device: &'a mut Device<'d>,
    /// The page's resources: the device reads none of an event's (`design.md`, P4 audit (iv)),
    /// and the recording render binds its calls as a replay does.
    resources: &'a Resources<'r>,
    /// The nodes the device sees, as a replay's ([`Local`]), and the last state bound.
    local: Local,
    bound: Option<(*const GStateOwned, GState<'r>)>,
    calls: Vec<Call>,
    /// The heap bytes of the kept calls beside the list itself.
    heap: u64,
    charge: Option<Charge>,
    charged: u64,
    /// The last state kept: equal consecutive states share it.
    last: Option<Arc<GStateOwned>>,
    /// The walk's live clip nodes and soft masks by address: the node (weak, so that its address
    /// stays its own) and the record's copy.
    clips: HashMap<usize, (Weak<Clip>, Arc<Clip>)>,
    masks: HashMap<usize, (Weak<SoftMask>, Arc<SoftMask>)>,
    deaths: Vec<(usize, Dead)>,
}

/// The bytes a watched node costs the record beside its copy: its map entry and its death.
const WATCHED: u64 = 64;

fn address<T>(node: &Arc<T>) -> usize {
    Arc::as_ptr(node) as *const () as usize
}

impl<'a, 'r, 'd> Recorder<'a, 'r, 'd> {
    pub(crate) fn new(
        device: &'a mut Device<'d>,
        resources: &'a Resources<'r>,
        charge: Charge,
    ) -> Recorder<'a, 'r, 'd> {
        Recorder {
            device,
            resources,
            local: Local::default(),
            bound: None,
            calls: Vec::new(),
            heap: 0,
            charge: Some(charge),
            charged: 0,
            last: None,
            clips: HashMap::new(),
            masks: HashMap::new(),
            deaths: Vec::new(),
        }
    }

    /// The calls kept with their charge, `None` when a chunk was refused.
    pub(crate) fn finish(mut self) -> Option<(Calls, Charge)> {
        let charge = self.charge.take()?;
        // The nodes alive at the end die with the walk.
        let end = self.calls.len();
        for (_, (_, copy)) in self.clips.drain() {
            self.deaths.push((end, Dead::Clip(address(&copy))));
        }
        for (_, (_, copy)) in self.masks.drain() {
            self.deaths.push((end, Dead::Mask(address(&copy))));
        }
        self.calls.shrink_to_fit();
        self.deaths.shrink_to_fit();
        let bytes = self.held();
        Some((
            Calls {
                calls: self.calls,
                deaths: self.deaths,
                bytes,
            },
            charge,
        ))
    }

    /// The nodes of the walk dropped since the last call die before the next one.
    fn sweep(&mut self) {
        let next = self.calls.len();
        let mut dead = Vec::new();
        self.clips.retain(|_, (node, copy)| {
            let alive = node.strong_count() > 0;
            if !alive {
                dead.push(Dead::Clip(address(copy)));
            }
            alive
        });
        self.masks.retain(|_, (mask, copy)| {
            let alive = mask.strong_count() > 0;
            if !alive {
                dead.push(Dead::Mask(address(copy)));
            }
            alive
        });
        if dead.is_empty() {
            return;
        }
        self.bound = None;
        for node in dead {
            self.local.drop_node(node);
            if self.keeping() {
                self.deaths.push((next, node));
            }
        }
    }

    /// The state the device takes for the kept state `owned`: bound to the page's resources, with
    /// the nodes of [`Local`].
    fn bind(&mut self, owned: &Arc<GStateOwned>) -> GState<'r> {
        match &self.bound {
            Some((at, state)) if std::ptr::eq(*at, Arc::as_ptr(owned)) => state.clone(),
            _ => {
                let mut state = owned.bind(self.resources);
                self.local.state(&mut state, owned);
                self.bound = Some((Arc::as_ptr(owned), state.clone()));
                state
            }
        }
    }

    /// The record's copy of the walk's clip node `node`, its chain copied up to the first node
    /// copied already. Each copy charges its node, its path's segments or its text clip's glyphs:
    /// once the walk ends the record alone holds them (the diff review of S1-215 P4).
    fn clip(&mut self, node: &Arc<Clip>) -> Arc<Clip> {
        let mut chain = Vec::new();
        let mut current = Arc::clone(node);
        let mut top = loop {
            if let Some((_, copy)) = self.clips.get(&address(&current)) {
                break Some(Arc::clone(copy));
            }
            let parent = current.parent().cloned();
            chain.push(current);
            match parent {
                Some(parent) => current = parent,
                None => break None,
            }
        };
        while let Some(original) = chain.pop() {
            let copy = Arc::new(copy_clip(&original, top.take()));
            let held = match &*original {
                Clip::Page => 0,
                Clip::Path { path, .. } => std::mem::size_of_val(path.segments.as_slice()),
                Clip::Text { glyphs, .. } => std::mem::size_of_val(&**glyphs),
            };
            self.heap = self
                .heap
                .saturating_add(size_of::<Clip>() as u64 + WATCHED + held as u64);
            let entry = (Arc::downgrade(&original), Arc::clone(&copy));
            self.clips.insert(address(&original), entry);
            top = Some(copy);
        }
        top.unwrap_or_else(|| Arc::clone(node))
    }

    /// The record's copy of the walk's soft mask `mask`.
    fn mask(&mut self, mask: &Arc<SoftMask>) -> Arc<SoftMask> {
        if let Some((_, copy)) = self.masks.get(&address(mask)) {
            return Arc::clone(copy);
        }
        let copy = Arc::new((**mask).clone());
        self.heap = self
            .heap
            .saturating_add(size_of::<SoftMask>() as u64 + WATCHED);
        let entry = (Arc::downgrade(mask), Arc::clone(&copy));
        self.masks.insert(address(mask), entry);
        copy
    }

    /// The owned state with the record's copies in place of the walk's nodes, its patterns'
    /// start states too.
    fn copies(&mut self, owned: &mut GStateOwned, state: &GState<'_>) {
        owned.clip = self.clip(&state.clip);
        owned.soft_mask = state.soft_mask.as_ref().map(|mask| self.mask(mask));
        for (color, from) in [
            (&mut owned.fill, &state.fill),
            (&mut owned.stroke, &state.stroke),
        ] {
            if let (Some(pattern), Some(original)) = (color.pattern.as_mut(), from.pattern.as_ref())
            {
                let mut copy = (**pattern).clone();
                let mut start = (*copy.start).clone();
                self.copies(&mut start, &original.start);
                copy.start = Arc::new(start);
                *pattern = Arc::new(copy);
            }
        }
    }

    /// The owned region with the record's copies in place of the walk's nodes.
    fn scope(&mut self, scope: &Scope<'_>) -> ScopeOwned {
        let mut owned = scope.owned();
        match (&mut owned, scope) {
            (
                ScopeOwned::SoftMask { mask, clip, .. },
                Scope::SoftMask {
                    mask: from,
                    clip: from_clip,
                    ..
                },
            ) => {
                *mask = self.mask(from);
                *clip = self.clip(from_clip);
            }
            (ScopeOwned::Form { caller, .. }, Scope::Form { caller: from, .. }) => {
                caller.soft_mask = from.soft_mask.as_ref().map(|mask| self.mask(mask));
            }
            _ => {}
        }
        owned
    }

    fn held(&self) -> u64 {
        let list = (self.calls.capacity() as u64).saturating_mul(size_of::<Call>() as u64);
        self.heap.saturating_add(list)
    }

    fn keeping(&self) -> bool {
        self.charge.is_some()
    }

    fn keep(&mut self, call: Call, heap: u64) {
        if !self.keeping() {
            return;
        }
        self.calls.push(call);
        self.heap = self.heap.saturating_add(heap);
        let held = self.held();
        while self.charged < held {
            let granted = self
                .charge
                .as_mut()
                .is_some_and(|charge| charge.grow(CHUNK));
            if !granted {
                // The store cannot hold the page: nothing is kept; the charge drops with its bytes.
                self.charge = None;
                self.calls = Vec::new();
                self.last = None;
                self.heap = 0;
                return;
            }
            self.charged = self.charged.saturating_add(CHUNK);
        }
    }

    /// The kept state of a call: the last one when `state` equals it.
    fn state(&mut self, state: &GState<'_>) -> (Arc<GStateOwned>, u64) {
        if let Some(last) = &self.last
            && self.copied(&last.clip, &state.clip)
            && match (&last.soft_mask, &state.soft_mask) {
                (None, None) => true,
                (Some(copy), Some(mask)) => self
                    .masks
                    .get(&address(mask))
                    .is_some_and(|(_, held)| Arc::ptr_eq(held, copy)),
                _ => false,
            }
            && same_state(last, state)
        {
            return (Arc::clone(last), 0);
        }
        let mut owned = state.owned();
        self.copies(&mut owned, state);
        let owned = Arc::new(owned);
        let heap = state_bytes(&owned);
        self.last = Some(Arc::clone(&owned));
        (owned, heap)
    }
}

impl Recorder<'_, '_, '_> {
    /// `copy` is the record's copy of the walk's clip node `node`.
    fn copied(&self, copy: &Arc<Clip>, node: &Arc<Clip>) -> bool {
        (self.clips.get(&address(node))).is_some_and(|(_, held)| Arc::ptr_eq(held, copy))
    }
}

/// A copy of `node` under `parent`, the copy of its parent (the page clip for a node without one).
fn copy_clip(node: &Clip, parent: Option<Arc<Clip>>) -> Clip {
    let parent = || parent.unwrap_or_else(|| Arc::new(Clip::Page));
    match node {
        Clip::Page => Clip::Page,
        Clip::Path {
            path,
            ctm,
            rule,
            flatness,
            ..
        } => Clip::Path {
            parent: parent(),
            path: Arc::clone(path),
            ctm: *ctm,
            rule: *rule,
            flatness: *flatness,
        },
        Clip::Text {
            glyphs,
            flatness,
            implicit,
            ..
        } => Clip::Text {
            parent: parent(),
            glyphs: Arc::clone(glyphs),
            flatness: *flatness,
            implicit: *implicit,
        },
    }
}

impl<'r> Sink for Recorder<'_, 'r, '_> {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.sweep();
        let (state, heap) = self.state(op.state);
        let owned = op.owned();
        let bound = self.bind(&state);
        let flow = self.device.operator(&owned.operator(&bound));
        drop(bound);
        let heap =
            heap + owned.name.len() as u64 + owned.operands.iter().map(object_bytes).sum::<u64>();
        self.keep(
            Call::Operator {
                op: owned,
                state,
                flow,
            },
            heap,
        );
        flow
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.sweep();
        let (state, heap) = self.state(paint.state);
        let owned = paint.owned();
        let bound = self.bind(&state);
        if self.keeping() {
            self.device.log_sites();
        }
        let flow = self.device.paint(&owned.paint(&bound, self.resources));
        let sites = self.device.take_sites();
        drop(bound);
        let heap = heap
            + size_of::<PaintOwned>() as u64
            + paint_bytes(&owned)
            + sites.as_deref().map_or(0, site_bytes);
        self.keep(
            Call::Paint {
                paint: Box::new(owned),
                state,
                flow,
                sites,
            },
            heap,
        );
        flow
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.sweep();
        let scope = self.scope(scope);
        let device = &mut *self.device;
        let flow = self.local.with_scope(&scope, |scope| device.enter(scope));
        let heap = size_of::<ScopeOwned>() as u64;
        self.keep(
            Call::Enter {
                scope: Box::new(scope),
                flow,
            },
            heap,
        );
        flow
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.sweep();
        let scope = self.scope(scope);
        let device = &mut *self.device;
        self.local.with_scope(&scope, |scope| device.leave(scope));
        let heap = size_of::<ScopeOwned>() as u64;
        let scope = Box::new(scope);
        self.keep(Call::Leave { scope }, heap);
    }

    /// The device keeps the default: nothing to replay.
    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.device.lookup(lookup);
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        self.sweep();
        let answer = self.device.width(font, code, hidden);
        let call = Call::Width {
            font: Arc::clone(font),
            code,
            hidden,
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        self.sweep();
        let answer = self.device.font_matrix(font);
        let call = Call::FontMatrix {
            font: Arc::clone(font),
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn substitute_type1(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        self.sweep();
        let answer = self.device.substitute_type1(font);
        let call = Call::SubstituteType1 {
            font: Arc::clone(font),
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.sweep();
        let answer = self.device.cid_matrix(font, code);
        let call = Call::CidMatrix {
            font: Arc::clone(font),
            code,
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        self.sweep();
        let answer = self.device.tiles(tiling);
        if self.keeping() {
            let tiling = Box::new(tiling.owned());
            self.keep(
                Call::Tiles { tiling, answer },
                size_of::<TilingOwned>() as u64,
            );
        }
        answer
    }

    fn tile(&mut self, index: usize) -> Option<Tile> {
        self.sweep();
        let answer = self.device.tile(index);
        self.keep(Call::Tile { index, answer }, 0);
        answer
    }

    fn tiles_again(&mut self) -> Option<usize> {
        self.sweep();
        let answer = self.device.tiles_again();
        self.keep(Call::TilesAgain { answer }, 0);
        answer
    }

    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        self.sweep();
        let answer = self.device.marked(font, glyphs);
        if self.keeping() {
            let heap = std::mem::size_of_val(glyphs) as u64;
            let call = Call::Marked {
                font: Arc::clone(font),
                glyphs: glyphs.to_vec(),
                answer,
            };
            self.keep(call, heap);
        }
        answer
    }
}

/// How a replay ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Replayed {
    /// Every call went to the device, or the device stopped the run as it stops a walk.
    Done,
    /// The cancel flag was set.
    Cancelled,
}

/// Replay `calls` to `device` in order, each state and drawing bound to the page's `resources`
/// (the device reads none of an event's resources: `design.md`, P4 audit (iv)). The answers of
/// the queries are compared with the recorded ones in debug builds; the walk took the recorded
/// ones, and the replay follows the walk.
pub(crate) fn replay<'r>(
    calls: &'r Calls,
    device: &mut Device<'_>,
    resources: &Resources<'r>,
    cancel: &ifpdf_host::Cancel,
) -> Replayed {
    let mut local = Local::default();
    // The bound state of the last kept state, shared by the calls that share it; dropped with a
    // death, as it holds the replay's nodes.
    let mut bound: Option<(*const GStateOwned, GState<'r>)> = None;
    let mut deaths = calls.deaths.iter().peekable();
    let mut skip = 0usize;
    let mut ended = Replayed::Done;
    for (at, call) in calls.calls.iter().enumerate() {
        if at % CANCEL_POLL == CANCEL_POLL - 1 && cancel.is_cancelled() {
            ended = Replayed::Cancelled;
            break;
        }
        while let Some((_, dead)) = deaths.next_if(|(when, _)| *when <= at) {
            bound = None;
            local.drop_node(*dead);
        }
        // A region the device skips here while the walk ran it: its calls do not reach the
        // device, as the walk would not have made them.
        if skip > 0 {
            match call {
                Call::Enter { .. } => skip += 1,
                Call::Leave { scope } => {
                    skip -= 1;
                    if skip == 0 {
                        local.with_scope(scope, |scope| device.leave(scope));
                    }
                }
                _ => {}
            }
            continue;
        }
        let mut bind = |owned: &'r Arc<GStateOwned>, local: &mut Local| -> GState<'r> {
            match &bound {
                Some((at, state)) if std::ptr::eq(*at, Arc::as_ptr(owned)) => state.clone(),
                _ => {
                    let mut state = owned.bind(resources);
                    local.state(&mut state, owned);
                    bound = Some((Arc::as_ptr(owned), state.clone()));
                    state
                }
            }
        };
        let flow = match call {
            Call::Operator { op, state, flow } => {
                let state = bind(state, &mut local);
                let answer = device.operator(&op.operator(&state));
                debug_assert!(
                    answer == *flow || answer == Flow::Stop,
                    "operator {answer:?}"
                );
                answer
            }
            Call::Paint {
                paint,
                state,
                flow,
                sites,
            } => {
                let state = bind(state, &mut local);
                device.plan_sites(sites.as_ref());
                let answer = device.paint(&paint.paint(&state, resources));
                device.plan_sites(None);
                debug_assert!(answer == *flow || answer == Flow::Stop, "paint {answer:?}");
                answer
            }
            Call::Enter { scope, flow } => {
                let answer = local.with_scope(scope, |scope| device.enter(scope));
                debug_assert!(answer == *flow || answer == Flow::Stop, "enter {answer:?}");
                if answer == Flow::Skip && *flow != Flow::Skip {
                    skip = 1;
                }
                answer
            }
            Call::Leave { scope } => {
                local.with_scope(scope, |scope| device.leave(scope));
                Flow::Continue
            }
            Call::Width {
                font,
                code,
                hidden,
                answer,
            } => {
                let now = device.width(font, *code, *hidden);
                debug_assert_eq!(now.map(f64::to_bits), answer.map(f64::to_bits));
                Flow::Continue
            }
            Call::FontMatrix { font, answer } => {
                let now = device.font_matrix(font);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
            Call::SubstituteType1 { font, answer } => {
                let now = device.substitute_type1(font);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
            Call::CidMatrix { font, code, answer } => {
                let now = device.cid_matrix(font, *code);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
            Call::Tiles { tiling, answer } => {
                let now = device.tiles(&tiling.tiling());
                debug_assert_eq!(now, *answer);
                Flow::Continue
            }
            Call::TilesAgain { answer } => {
                let now = device.tiles_again();
                debug_assert_eq!(now, *answer);
                Flow::Continue
            }
            Call::Tile { index, answer } => {
                let now = device.tile(*index);
                debug_assert_eq!(now, *answer);
                Flow::Continue
            }
            Call::Marked {
                font,
                glyphs,
                answer,
            } => {
                let now = device.marked(font, glyphs);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
        };
        // The device stopped the run (an error): the walk would have ended here.
        if flow == Flow::Stop {
            break;
        }
    }
    // The nodes alive at the end die with the replay, as the walk's die with the walk.
    drop(bound);
    drop(local);
    ended
}

/// The replay's own clip nodes and soft masks, by the address of the record's copy: one holder
/// each until its death, as the walk's states held the walk's.
#[derive(Default)]
struct Local {
    clips: HashMap<usize, Arc<Clip>>,
    masks: HashMap<usize, Arc<SoftMask>>,
}

impl Local {
    fn drop_node(&mut self, dead: Dead) {
        match dead {
            Dead::Clip(at) => drop(self.clips.remove(&at)),
            Dead::Mask(at) => drop(self.masks.remove(&at)),
        }
    }

    /// The replay's node for the record's copy `copy`, its chain made up to the first node made
    /// already.
    fn clip(&mut self, copy: &Arc<Clip>) -> Arc<Clip> {
        let mut chain = Vec::new();
        let mut current = copy;
        let mut top = loop {
            if let Some(node) = self.clips.get(&address(current)) {
                break Some(Arc::clone(node));
            }
            chain.push(current);
            match current.parent() {
                Some(parent) => current = parent,
                None => break None,
            }
        };
        while let Some(copy) = chain.pop() {
            let node = Arc::new(copy_clip(copy, top.take()));
            self.clips.insert(address(copy), Arc::clone(&node));
            top = Some(node);
        }
        top.unwrap_or_else(|| Arc::new(Clip::Page))
    }

    fn mask(&mut self, copy: &Arc<SoftMask>) -> Arc<SoftMask> {
        Arc::clone(
            self.masks
                .entry(address(copy))
                .or_insert_with(|| Arc::new((**copy).clone())),
        )
    }

    /// The bound state with the replay's nodes in place of the record's copies.
    fn state(&mut self, state: &mut GState<'_>, owned: &GStateOwned) {
        state.clip = self.clip(&owned.clip);
        state.soft_mask = owned.soft_mask.as_ref().map(|mask| self.mask(mask));
        for (color, from) in [
            (&mut state.fill, &owned.fill),
            (&mut state.stroke, &owned.stroke),
        ] {
            if let (Some(pattern), Some(from)) = (color.pattern.as_mut(), from.pattern.as_ref())
                && let Some(pattern) = Arc::get_mut(pattern)
                && let Some(start) = Arc::get_mut(&mut pattern.start)
            {
                self.state(start, &from.start);
            }
        }
    }

    /// `f` on the region with the replay's nodes in place of the record's copies.
    fn with_scope<R>(&mut self, scope: &ScopeOwned, f: impl FnOnce(&Scope<'_>) -> R) -> R {
        match scope {
            ScopeOwned::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => {
                let mask = self.mask(mask);
                let clip = self.clip(clip);
                f(&Scope::SoftMask {
                    mask: &mask,
                    matrix: *matrix,
                    bbox: *bbox,
                    clip: &clip,
                    group: group.as_ref(),
                })
            }
            ScopeOwned::Form {
                form,
                matrix,
                bbox,
                group,
                caller,
            } => {
                let mut caller = caller.clone();
                caller.soft_mask = caller.soft_mask.as_ref().map(|mask| self.mask(mask));
                f(&Scope::Form {
                    form,
                    matrix: *matrix,
                    bbox: *bbox,
                    group: group.as_ref(),
                    caller: &caller,
                })
            }
            other => f(&other.scope()),
        }
    }
}

/// The bits of an answer of floats, for an exact comparison.
fn bits<T: Copy + IntoIterator>(answer: Option<T>) -> Option<Vec<u64>>
where
    T::Item: Into<f64>,
{
    answer.map(|values| {
        values
            .into_iter()
            .map(|value| value.into().to_bits())
            .collect()
    })
}

/// Two states the device cannot tell apart, but for their clip and soft mask (the record holds
/// copies of those; the caller compares them through its maps): every field it reads equal, the
/// shared parts the same `Arc`s. A colour with a pattern is never shared (its pattern is a new
/// `Arc` in each owned form).
fn same_state(owned: &GStateOwned, state: &GState<'_>) -> bool {
    owned.ctm == state.ctm
        && owned.base == state.base
        && same_color(&owned.fill, &state.fill)
        && same_color(&owned.stroke, &state.stroke)
        && owned.line.width.to_bits() == state.line.width.to_bits()
        && owned.line.cap == state.line.cap
        && owned.line.join == state.line.join
        && owned.line.miter.to_bits() == state.line.miter.to_bits()
        && Arc::ptr_eq(&owned.line.dash, &state.line.dash)
        && owned.intent == state.intent
        && owned.black_point == state.black_point
        && owned.flatness.to_bits() == state.flatness.to_bits()
        && owned.smoothness.map(f64::to_bits) == state.smoothness.map(f64::to_bits)
        && owned.stroke_adjust == state.stroke_adjust
        && owned.overprint == state.overprint
        && Arc::ptr_eq(&owned.blend, &state.blend)
        && owned.alpha == state.alpha
        && owned.text_knockout == state.text_knockout
        && Arc::ptr_eq(&owned.device, &state.device)
        && same_text(&owned.text, &state.text)
}

fn same_color(owned: &ColorOwned, color: &Color<'_>) -> bool {
    owned.pattern.is_none()
        && color.pattern.is_none()
        && Arc::ptr_eq(&owned.space, &color.space)
        && Arc::ptr_eq(&owned.components, &color.components)
        && owned.set_by == color.set_by
}

fn same_text(a: &ifpdf_content::TextState, b: &ifpdf_content::TextState) -> bool {
    let font = match (&a.font, &b.font) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    };
    font && a.size.to_bits() == b.size.to_bits()
        && a.char_spacing.to_bits() == b.char_spacing.to_bits()
        && a.word_spacing.to_bits() == b.word_spacing.to_bits()
        && a.scale.to_bits() == b.scale.to_bits()
        && a.leading.to_bits() == b.leading.to_bits()
        && a.rise.to_bits() == b.rise.to_bits()
        && a.render == b.render
        && a.matrix == b.matrix
        && a.line == b.line
        && a.known == b.known
        && a.gs == b.gs
}

/// The heap bytes of a kept state beyond its shared `Arc`s: the state itself and its patterns'
/// owned forms with their start states.
fn state_bytes(state: &GStateOwned) -> u64 {
    let pattern = |color: &ColorOwned| {
        color.pattern.as_ref().map_or(0, |pattern| {
            size_of::<ifpdf_content::PatternOwned>() as u64 + state_bytes(&pattern.start)
        })
    };
    size_of::<GStateOwned>() as u64 + pattern(&state.fill) + pattern(&state.stroke)
}

/// The heap bytes of an owned operand.
fn object_bytes(object: &Object) -> u64 {
    let inner = match object {
        Object::Str(bytes) => bytes.len() as u64,
        Object::Array(items) => items.iter().map(object_bytes).sum(),
        Object::Dict(dict) => dict
            .iter()
            .map(|(_, value)| size_of::<ifpdf_model::Name>() as u64 + 4 + object_bytes(value))
            .sum(),
        _ => 0,
    };
    size_of::<Object>() as u64 + inner
}

/// The heap bytes of an owned drawing beyond its shared `Arc`s.
fn paint_bytes(paint: &PaintOwned) -> u64 {
    let spans = std::mem::size_of_val(paint.spans.as_slice()) as u64;
    let kind = match &paint.kind {
        PaintKindOwned::Path { path, .. } => std::mem::size_of_val(path.segments.as_slice()) as u64,
        PaintKindOwned::Text { glyphs, .. } => std::mem::size_of_val(glyphs.as_slice()) as u64,
        PaintKindOwned::Image(image) => {
            let inline = match &image.dict {
                ifpdf_content::Src::Inline(object) => object_bytes(object),
                ifpdf_content::Src::Value(_) => 0,
            };
            size_of::<ifpdf_content::Image>() as u64 + inline
        }
        PaintKindOwned::Shading { .. } => size_of::<ifpdf_content::ColorSpace>() as u64,
    };
    spans + kind
}
