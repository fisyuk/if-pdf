//! A page run: its own stack of regions instead of Rust recursion, tokens, the operand stack,
//! inline images, entering and leaving regions.
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_cos::lexer::{DICT_UNPAIRED, DICT_UNPAIRED_ITEM, Lexer, Token, TokenKind};
use ifpdf_model::{Annotation, Error, ErrorKind, ObjId, Object, Page, Rect, Value, Warning};

use crate::census::Feature;
use crate::color::ColorSpace;
use crate::content::Content;
use crate::events::{Caller, Flow, Operator, Paint, PaintKind, Scope, Sink, Span};
use crate::font::{Font, Glyph};
use crate::force::Dropped;
use crate::inks::Registrar;
use crate::matrix::Matrix;
use crate::memo::{Memo, limit};
use crate::state::{Clip, FillRule, GState, Group, Path, Segment, SoftMask};
use crate::{Inks, Interpreter, Outcome, Spent};

/// The largest number of operands on the stack: enough for `scn` with 64 colourants and a name.
pub(crate) const OPERANDS: usize = 128;

/// The nesting of forms at which gs refuses (P1): 511 draws, 512 does not.
const GS_FORMS: usize = 512;

/// A byte segment of the frame's stream.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At {
    pub(crate) from: usize,
    pub(crate) to: usize,
}

/// The region level.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Level {
    Page,
    Form,
    Pattern,
    Glyph,
    Mask,
    Annotation,
}

/// The execution mode, inherited by nested regions.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Mode {
    /// Inside a soft mask group: spot colourants are not registered (§11.6.5.2).
    pub(crate) mask: bool,
    /// A `d1` glyph: the colour does not apply (§9.6.5).
    pub(crate) d1: bool,
    /// A cell of an uncoloured pattern: the colour does not apply (§8.6.8).
    pub(crate) uncolored: bool,
    /// There is no drawing (G: SG9).
    pub(crate) paint_off: bool,
}

/// The region data for `enter` and `leave`.
pub(crate) enum ScopeData<'d> {
    Page {
        group: Option<Group>,
    },
    Form {
        form: Value,
        matrix: Matrix,
        bbox: Rect,
        group: Option<Group>,
        caller: Box<Caller>,
    },
    Pattern {
        pattern: Value,
        matrix: Matrix,
        tile: Option<crate::events::TileAt>,
    },
    Glyph {
        font: Value,
        code: u32,
        render: u8,
    },
    SoftMask {
        mask: Arc<SoftMask>,
        matrix: Matrix,
        bbox: Rect,
        clip: Arc<Clip>,
        group: Option<Group>,
    },
    Annotation {
        annotation: Box<Annotation>,
        matrix: Matrix,
        _page: std::marker::PhantomData<&'d ()>,
    },
}

impl ScopeData<'_> {
    fn view(&self) -> Scope<'_> {
        match self {
            ScopeData::Page { group } => Scope::Page {
                group: group.as_ref(),
            },
            ScopeData::Form {
                form,
                matrix,
                bbox,
                group,
                caller,
            } => Scope::Form {
                form,
                matrix: *matrix,
                bbox: *bbox,
                group: group.as_ref(),
                caller,
            },
            ScopeData::Pattern {
                pattern,
                matrix,
                tile,
            } => Scope::Pattern {
                pattern,
                matrix: *matrix,
                tile: *tile,
            },
            ScopeData::Glyph { font, code, render } => Scope::Glyph {
                font,
                code: *code,
                render: *render,
            },
            ScopeData::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => Scope::SoftMask {
                mask,
                matrix: *matrix,
                bbox: *bbox,
                clip,
                group: group.as_ref(),
            },
            ScopeData::Annotation {
                annotation, matrix, ..
            } => Scope::Annotation {
                annotation,
                matrix: *matrix,
            },
        }
    }
}

/// The current path: the operand numbers, the spans of its own operators (decision 5).
#[derive(Default)]
pub(crate) struct PathBuild {
    pub(crate) path: Path,
    pub(crate) current: Option<(f64, f64)>,
    pub(crate) start: Option<(f64, f64)>,
    pub(crate) clip: Option<FillRule>,
    pub(crate) spans: Vec<Span>,
    /// The repeats of `W`/`W*` in this path: each is a segment, otherwise the spans grow without a
    /// limit (diff review of S1-12, item 6).
    pub(crate) repeats: usize,
}

impl PathBuild {
    /// Whether a construction is going on: there are segments or a clip is waiting.
    pub(crate) fn open(&self) -> bool {
        !self.path.segments.is_empty() || self.clip.is_some()
    }
}

/// The glyphs of a text clip up to `ET`: in pieces of at most `CHUNK`, without doubling the whole
/// list; the `Clip::Text` node is assembled from the pieces without a second full copy (bombs A6:
/// 2^22 glyphs is 470 MB, the peak is not twice that). A piece grows by an ordinary `push`: a
/// preallocated capacity cost about 7 MB per text object with a clip glyph (final re-check of the
/// diff review, B2).
#[derive(Default)]
pub(crate) struct ClipGlyphs {
    chunks: Vec<Vec<(Arc<Font>, Glyph)>>,
    len: usize,
}

/// Glyphs in a piece.
const CHUNK: usize = 65_536;

impl ClipGlyphs {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn push(&mut self, entry: (Arc<Font>, Glyph)) {
        match self.chunks.last_mut() {
            Some(chunk) if chunk.len() < CHUNK => chunk.push(entry),
            _ => self.chunks.push(vec![entry]),
        }
        self.len += 1;
    }

    /// The clip node: an `Arc` of the needed length is filled one element at a time, and the pieces
    /// already read are released on the way (an exact-length iterator).
    pub(crate) fn into_arc(self) -> Arc<[(Arc<Font>, Glyph)]> {
        let len = self.len;
        let mut source = self.chunks.into_iter().flatten();
        let filler = source.next();
        let Some(first) = filler else {
            return Arc::from(Vec::new());
        };
        let spare = first.clone();
        let mut first = Some(first);
        (0..len)
            .map(|_| {
                first
                    .take()
                    .or_else(|| source.next())
                    .unwrap_or_else(|| spare.clone())
            })
            .collect()
    }
}

/// A text object `BT … ET`.
#[derive(Default)]
pub(crate) struct TextObject {
    /// The glyphs of a text clip up to `ET`.
    pub(crate) clip: ClipGlyphs,
    /// Whether a clip mode `Tr` 4–7 was set in this object.
    pub(crate) clipping: bool,
    /// A visible glyph of a font that is not Type 3 was shown: a change `Tr` 4–7 → 0–3 after it is
    /// a gs complaint (Z2 of brief S1-18).
    pub(crate) shown: bool,
    /// The items of the standard by which the text position departed from the gs position since the
    /// last setting of Tm from Tlm: the next visible glyph stands not where it does in gs (brief
    /// S1-18, step 5; all items, not the last: diff review of step 5, item 3).
    pub(crate) moved: crate::text::Clauses,
}

/// The continuation after a nested region.
pub(crate) enum Cont<'d> {
    /// A text show: the elements, the position, the operator for the event at the end.
    Show(Box<crate::text::Show>),
    /// The pattern cells after drawing.
    Cells(Vec<crate::ops::Cell<'d>>),
    /// The stroke `B`, `b` after the tiles of a fill with a tiling pattern.
    Late(Box<crate::ops::LateStroke>),
    /// The printable annotations after the page content.
    Annotations(usize),
}

/// The key of skipping a repeat in `inks` (decision 9). It is opened opaque: the event sink builds
/// it with [`ScopeKey::call`]; the print pass of `ifpdf-inks` takes the same key as the census
/// (repeated review of the edits of part 1a of S1-44, Zh1).
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ScopeKey {
    pub(crate) level: Level,
    pub(crate) object: ObjId,
    pub(crate) code: u32,
    /// A frame without its own `/Resources`: the context of the frame and the gs context if it is
    /// not the page (part Ts6 of S1-50): F2 from F1 and from F1′ with different resources are
    /// different keys, otherwise the skip would carry away the Ts6 count and the finds at the
    /// callers.
    pub(crate) inherited: Option<(usize, Option<usize>)>,
    pub(crate) visible: bool,
    pub(crate) mode: Mode,
    pub(crate) fill: Option<(Option<ObjId>, usize)>,
    pub(crate) stroke: Option<(Option<ObjId>, usize)>,
    pub(crate) font: Option<usize>,
    pub(crate) size: bool,
    pub(crate) scale: bool,
    /// `Tc` or `Tw` is not 0: a show at size 0 or `Tz 0` then moves the position, and its
    /// `pdf.by_standard` note depends on it (D5 of S1-118).
    pub(crate) spacing: bool,
    /// Beyond decision 9, what the features and the warnings of a repeat depend on: the colour
    /// families, the `Tr` mode, the degeneracy of the CTM.
    pub(crate) spaces: (&'static str, &'static str),
    pub(crate) render: u8,
    pub(crate) singular: bool,
    /// Only for the census ([`Repeats::Census`]; brief S1-9, R2): what else the facts of the repeat
    /// events depend on. For `inks` and `run` it is `None`: the `inks` key by content stays as
    /// before. On the heap: for `inks` and `separate` the field takes one pointer (diff review
    /// S1-9, item 3).
    pub(crate) census: Option<Box<CensusKey>>,
    /// The starts of the patterns of the fill and stroke colour, recursively ([`starts`]): the cell
    /// of such a colour is built from the start of the pattern, not from the drawing state (brief
    /// S1-73 P1, T5). `None` means there are no patterns with a start in the colour.
    pub(crate) starts: Option<Box<[StartKey]>>,
}

/// The repeat key fields that [`ScopeKey::of`] reads from the state, for the start of a colour
/// pattern (brief S1-73 P1, T5): the number and context of the patterns, the space families, the
/// font address, `size`, `scale`, `spacing`, `Tr`, the degeneracy of the CTM. There are no colour
/// values, as in [`ScopeKey`].
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct StartKey {
    fill: Option<(Option<ObjId>, usize)>,
    stroke: Option<(Option<ObjId>, usize)>,
    font: Option<usize>,
    size: bool,
    scale: bool,
    spacing: bool,
    spaces: (&'static str, &'static str),
    render: u8,
    singular: bool,
}

/// The repeat key field `spacing` (D5 of S1-118): `Tc` or `Tw` is not 0.
fn spacing(state: &GState<'_>) -> bool {
    state.text.char_spacing != 0.0 || state.text.word_spacing != 0.0
}

/// The number and context of a colour pattern: a repeat key field.
fn pattern_field(color: &crate::color::Color<'_>) -> Option<(Option<ObjId>, usize)> {
    color
        .pattern
        .as_ref()
        .map(|pattern| (pattern.id, pattern.context))
}

impl StartKey {
    fn of(state: &GState<'_>) -> StartKey {
        StartKey {
            fill: pattern_field(&state.fill),
            stroke: pattern_field(&state.stroke),
            font: state
                .text
                .font
                .as_ref()
                .map(|font| Arc::as_ptr(font) as usize),
            size: state.text.size != 0.0,
            scale: state.text.scale != 0.0,
            spacing: spacing(state),
            spaces: (state.fill.space.family(), state.stroke.space.family()),
            render: state.text.render,
            singular: state.ctm.singular(),
        }
    }
}

/// The starts of the fill and stroke colour patterns of `state` and, recursively, of the colour
/// patterns in those starts, without repeats by address, in walk order (brief S1-73 P1, T5). A
/// pattern start is the start of a frame that is still on the run stack: there are at most as many
/// as the run depth.
pub(crate) fn starts<'a, 'd>(state: &'a GState<'d>) -> Vec<&'a GState<'d>> {
    let mut out: Vec<&'a GState<'d>> = Vec::new();
    // The common case is a colour without a pattern: no allocation (diff review of P1, finding 6).
    if state.fill.pattern.is_none() && state.stroke.pattern.is_none() {
        return out;
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec![state];
    while let Some(current) = stack.pop() {
        for color in [&current.fill, &current.stroke] {
            if let Some(pattern) = &color.pattern {
                let start: &'a GState<'d> = &pattern.start;
                if seen.insert(std::ptr::from_ref(start) as usize) {
                    out.push(start);
                    stack.push(start);
                }
            }
        }
    }
    out
}

impl ScopeKey {
    /// The fields of the key by the state `state` of the calling frame (decision 9 and beyond it),
    /// without the census field: one place for the key of the run ([`Run::key_for`], a mask group)
    /// and the key of the sink ([`ScopeKey::call`]).
    pub(crate) fn of(
        level: Level,
        object: ObjId,
        code: u32,
        inherited: Option<usize>,
        visible: bool,
        mode: Mode,
        state: &GState<'_>,
    ) -> ScopeKey {
        let pattern = pattern_field;
        let starts = starts(state);
        ScopeKey {
            level,
            object,
            code,
            inherited: inherited.map(|context| (context, None)),
            visible,
            mode,
            fill: pattern(&state.fill),
            stroke: pattern(&state.stroke),
            font: state
                .text
                .font
                .as_ref()
                .map(|font| Arc::as_ptr(font) as usize),
            size: state.text.size != 0.0,
            scale: state.text.scale != 0.0,
            spacing: spacing(state),
            spaces: (state.fill.space.family(), state.stroke.space.family()),
            render: state.text.render,
            singular: state.ctm.singular(),
            census: None,
            starts: (!starts.is_empty()).then(|| starts.into_iter().map(StartKey::of).collect()),
        }
    }

    /// The key of the repeat of a form for the event sink by the `Do` operator: `state` and
    /// `visible` of the event, `mask` is a call inside a soft mask group (`Mode::mask`). The fields
    /// are the same as in the key of the run of the form ([`ScopeKey::of`]); the form object and
    /// the chain of the caller are not yet known at `Do`: the sink holds them (here object 0, no
    /// chain). The numbers of the colour patterns and the address of the font are within the run of
    /// one page.
    pub fn call(state: &GState<'_>, visible: bool, mask: bool) -> ScopeKey {
        let mode = Mode {
            mask,
            ..Mode::default()
        };
        ScopeKey::of(Level::Form, ObjId::new(0, 0), 0, None, visible, mode, state)
    }

    /// An estimate of the bytes of the key in `never` and `done` for `held`: the entry of the set
    /// (`3 × ENTRY`), but not less than the key itself and its [`CensusKey`] on the heap (diff
    /// review S1-9, item 3). For `inks` the key is smaller than the entry, the estimate is as
    /// before.
    fn held(&self) -> usize {
        let census = self.census.as_ref().map_or(0, |census| {
            std::mem::size_of::<CensusKey>()
                + census.starts.len() * std::mem::size_of::<(Signature, Signature)>()
        });
        let starts = self
            .starts
            .as_ref()
            .map_or(0, |starts| starts.len() * std::mem::size_of::<StartKey>());
        (std::mem::size_of::<ScopeKey>() + census + starts).max(3 * crate::memo::ENTRY)
    }
}

/// The repeat skip mode of a run (brief S1-9, R2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Repeats {
    /// A full run: the repeats are executed.
    Run,
    /// Colourants: a skip by the key of decision 9.
    Inks,
    /// Census: a skip by the key of decision 9 and [`CensusKey`].
    Census,
}

/// The census key fields (brief S1-9, R2): the signature of the fill and stroke space, the root of
/// the region, 'inside a Type 3 glyph shown in `Tr 3`/`Tr 7`'.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct CensusKey {
    pub(crate) fill: Signature,
    pub(crate) stroke: Signature,
    /// The region root is an annotation, not a page.
    pub(crate) annotation: bool,
    /// The calling frame is inside a Type 3 glyph shown in `Tr 3`/`Tr 7`.
    pub(crate) glyph_hidden: bool,
    /// The space signatures of the fill and stroke of the colour pattern starts, in the order of
    /// [`starts`] (brief S1-73 P1, T5).
    pub(crate) starts: Vec<(Signature, Signature)>,
}

/// The colour space signature for the census key: the comparison is O(1), without a walk over names
/// (repeated review of brief S1-9, item 2).
#[derive(Clone, Debug)]
pub(crate) enum Signature {
    /// A space without colourant names: the family and the number of components (`/N` of ICCBased),
    /// for Indexed and Pattern also the family and the number of components of the final base.
    Fields {
        family: &'static str,
        components: usize,
        base: Option<(&'static str, usize)>,
    },
    /// Separation, DeviceN and Indexed or Pattern with such a base: the address of the space's
    /// `Arc`: the memory by place gives one `Arc` per object per run, and the key holds the `Arc`,
    /// so the address is not reused.
    Named(Arc<ColorSpace>),
}

impl Signature {
    pub(crate) fn of(space: &Arc<ColorSpace>) -> Signature {
        let mut leaf: &ColorSpace = space;
        loop {
            match leaf {
                ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => {
                    return Signature::Named(space.clone());
                }
                ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                    leaf = base;
                }
                _ => break,
            }
        }
        let base = (!std::ptr::eq(leaf, &**space)).then(|| (leaf.family(), leaf.components()));
        Signature::Fields {
            family: space.family(),
            components: space.components(),
            base,
        }
    }

    fn rank(&self) -> Rank {
        match self {
            Signature::Fields {
                family,
                components,
                base,
            } => (0, family, *components, *base, 0),
            Signature::Named(space) => (1, "", 0, None, Arc::as_ptr(space) as usize),
        }
    }
}

/// The signature order: the kind, the fields, the `Arc` address.
type Rank = (
    u8,
    &'static str,
    usize,
    Option<(&'static str, usize)>,
    usize,
);

impl PartialEq for Signature {
    fn eq(&self, other: &Signature) -> bool {
        self.rank() == other.rank()
    }
}

impl Eq for Signature {}

impl PartialOrd for Signature {
    fn partial_cmp(&self, other: &Signature) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Signature {
    fn cmp(&self, other: &Signature) -> std::cmp::Ordering {
        self.rank().cmp(&other.rank())
    }
}

/// The execution frame of one stream.
pub(crate) struct Frame<'d> {
    pub(crate) scope: ScopeData<'d>,
    pub(crate) level: Level,
    pub(crate) content: Arc<Content>,
    pub(crate) pos: usize,
    pub(crate) context: usize,
    /// The context by the gs rule (part Ts6 of S1-50): its own dictionary; for a form without its
    /// own `/Resources`, the gs context of the calling frame; for a bound frame without its own,
    /// the page. It is read by the gs model (the `/Default*` chain) and the Ts6 count.
    pub(crate) gs_context: usize,
    /// The resources are inherited: `Some(true)` means from the page.
    pub(crate) inherited: Option<bool>,
    /// The own `/Resources` is null or refers to an undefined object (brief S1-117, D2): the
    /// context is the page's, and the search ends after the own step, which a form under the gs
    /// rule and a pattern cell do not take; the frame is no Ts6 frame (its gs context is its
    /// context).
    pub(crate) void: bool,
    pub(crate) state: GState<'d>,
    pub(crate) saved: Vec<GState<'d>>,
    pub(crate) path: PathBuild,
    pub(crate) text: Option<TextObject>,
    pub(crate) operands: Vec<Object>,
    pub(crate) first: Option<usize>,
    pub(crate) dropped: bool,
    pub(crate) poisoned: bool,
    /// D2 of S1-127 (measure `s1127_gt`, `t_gt_dbl`, `g_dash`): the frame is poisoned by `>>` at
    /// the `>` of a hexadecimal string with an invalid character inside an array that is itself
    /// the operand, which gs reports and skips the operator for: the operator's skip note is
    /// drawn. Cleared with `poisoned`.
    pub(crate) gs_skip: bool,
    /// D3 of S1-137 (measure `s1137_skip`, `p_oc`, `o_shift`): a dictionary whose items do not
    /// pair was dropped with an operand on the stack since the last operator: `BDC` or `DP` left
    /// without its property list is skipped by a drawn note. Cleared at every operator and at
    /// `BI`.
    pub(crate) unpaired: bool,
    /// Every operand that poisoned the frame since the last operator is a hexadecimal string
    /// with an invalid character the gs reading refuses at once (brief S1-130, D4, table row 6).
    pub(crate) poisoned_hex: bool,
    /// R3 of S1-109: the note of an operand that was not parsed, held until the next operator
    /// names its kind (`Run::operator`); at most one, only in a page content stream and only
    /// without the gs reading.
    pub(crate) held: Option<(String, usize)>,
    /// D3 of S1-112: the run reads the rest of a hexadecimal string with an invalid character
    /// that the reading does not close: the position of the `>` of the string and the place of
    /// its note. Forgotten when a token starts at the `>` or a step runs past it
    /// ([`Run::past`]).
    pub(crate) rest: Option<(usize, usize)>,
    pub(crate) compat: usize,
    pub(crate) mode: Mode,
    pub(crate) cont: Option<Cont<'d>>,
    pub(crate) object: Option<ObjId>,
    pub(crate) key: Option<ScopeKey>,
    pub(crate) marks_at: (usize, u64),
    /// The operators in the frame: `d0`/`d1` first in a glyph.
    pub(crate) executed: u64,
    /// The frame number in the run: the step recognizes its frame after execution by it.
    pub(crate) id: u64,
    /// The segments and nodes of the clip chain with which the frame began: its own are beyond them
    /// (the run's segment accounting, diff review of S1-12, item 8).
    pub(crate) clip_base: (usize, usize),
    /// The weight of the operands on the stack (`items` of `ifpdf-cos` values): beyond
    /// `operands.value_items` and 128 the senior ones are discarded (diff review of S1-12, item 5;
    /// re-check, N8).
    pub(crate) weight: usize,
    /// An estimate of the bytes of the operands on the stack (`Spent::memory`).
    pub(crate) bytes: usize,
    /// Operands beyond the weight were discarded.
    pub(crate) heavy: bool,
    /// The frame start state: the first `q` copy is compared with it; a pattern set as a colour in
    /// this frame takes it too ([`crate::PatternRef::start`]; brief S1-73 P1, T1).
    pub(crate) origin: Arc<GState<'d>>,
    /// The own parts of the calling frame's state at the entry into this one (`GState::own`: the
    /// dash numbers and bytes): while this frame is executing, they are in `Run::saved_dash` and
    /// `Run::below_state`.
    pub(crate) caller_state: (usize, usize),
    /// The start of the operator being executed (the first operand): the place of its warnings.
    pub(crate) current: usize,
    /// The spaces `cs`/`CS` in a cell of an uncoloured pattern: the colour does not apply, but
    /// `scn` of a shading pattern registers its space, as gs does (R: V1).
    pub(crate) shadow: [Option<Arc<crate::color::ColorSpace>>; 2],
    /// 'Took from the callers' (S1-22, fix 4): the name lookup of this frame or of a frame above it
    /// went to the calling streams: the result of the frame depends on the callers, and `ScopeKey`
    /// does not know them. On leaving, the frame key goes to `Run::never`, the feature to the
    /// calling frame, if it is not a page: one step per leave, without a walk over the frames at
    /// every lookup. Also set where the frame ignored a `}` (D1 of S1-112, `Run::closer`): that
    /// outcome depends on whether a `{` was met earlier in the run ([`Run::brace`]), which
    /// `ScopeKey` does not know either, so a repeat of the frame is run and judged again.
    pub(crate) borrowed: bool,
    /// The frame is a Type 3 glyph shown in `Tr 3`/`Tr 7`, or inside one (brief S1-9, R2): set in
    /// [`Run::enter`], inherited downwards; a census key field.
    pub(crate) glyph_hidden: bool,
    /// `/Default*` by the gs chain for this frame, by key (`DefaultKey::index`; brief S1-34, R10;
    /// diff review S2): `None` means not read yet; it is computed at the first choice of a Device
    /// space in the frame or above it and held until leaving (`Run::gs_default`).
    pub(crate) gs_default: [Option<crate::space::GsDefault>; 3],
}

impl Frame<'_> {
    /// The segments that the frame holds beyond the start: the open path, the `W` repeats, the
    /// glyphs of a text clip and its own part of the clip chain.
    fn segments(&self) -> usize {
        let text = self.text.as_ref().map_or(0, |text| text.clip.len());
        self.path.path.segments.len()
            + self.path.repeats
            + text
            + self.state.clip_segments.saturating_sub(self.clip_base.0)
    }

    /// The nodes of its own part of the clip chain.
    fn nodes(&self) -> usize {
        self.state.clip_nodes.saturating_sub(self.clip_base.1)
    }

    /// Clear the operand stack.
    pub(crate) fn clear_operands(&mut self) {
        self.operands.clear();
        self.weight = 0;
        self.bytes = 0;
        self.first = None;
    }

    /// The dash and the colour components of the frame start: the first `q` copy is compared with
    /// them.
    pub(crate) fn origin(&self) -> &GState<'_> {
        self.saved.last().unwrap_or(&*self.origin)
    }
}

/// An entry of the marked content stack.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub(crate) hides: bool,
    pub(crate) serial: u64,
}

/// A new frame.
pub(crate) struct NewFrame<'d> {
    pub(crate) scope: ScopeData<'d>,
    pub(crate) level: Level,
    pub(crate) content: Arc<Content>,
    pub(crate) context: usize,
    pub(crate) inherited: Option<bool>,
    /// [`Frame::void`].
    pub(crate) void: bool,
    pub(crate) state: GState<'d>,
    pub(crate) mode: Mode,
    pub(crate) object: Option<ObjId>,
    pub(crate) key: Option<ScopeKey>,
}

pub(crate) struct Run<'i, 'd> {
    pub(crate) it: &'i Interpreter<'d>,
    pub(crate) page: &'i Page<'d>,
    pub(crate) sink: &'i mut dyn Sink,
    /// The executions of cells by the sink's tiles on a page (the limit `tiles`).
    pub(crate) tiles: u64,
    pub(crate) skip_repeats: bool,
    /// The forced painting rules of this run ([`crate::Force`]); the counting passes
    /// drop nothing.
    pub(crate) force: crate::Force,
    /// Census: the repeat key with [`CensusKey`] (brief S1-9, R2).
    pub(crate) census: bool,
    pub(crate) memo: Memo<'d>,
    pub(crate) inks: Registrar,
    pub(crate) frames: Vec<Frame<'d>>,
    pub(crate) marks: Vec<Mark>,
    /// The capacity of the level marks in gs (`research/29` §2.4; measurement Z1 `nest_*`, `bmc*`):
    /// 100, grows by 100 when a hidden `BDC` goes deeper; an `EMC` deeper than it is a gs
    /// complaint, a hidden `BDC` deeper, even after growth, makes gs crash. A gs implementation
    /// limit: we draw by the standard with `pdf.gs_limit` (decision 2026-11-27 on the gs limits).
    pub(crate) gs_marks: usize,
    pub(crate) serial: u64,
    pub(crate) hidden: usize,
    pub(crate) saves: usize,
    pub(crate) stopped: bool,
    pub(crate) forms: usize,
    pub(crate) done: BTreeSet<ScopeKey>,
    pub(crate) never: BTreeSet<ScopeKey>,
    /// A `{` token was met in the run, in any frame; never cleared (D1 of S1-112: a `}` after it
    /// is not ignored, gs drops the operands between the two: measures `s1112_delim`, `pair_*`;
    /// `s1112_open`, `br_rc*`; the two in different streams are not measured).
    pub(crate) brace: bool,
    pub(crate) page_context: usize,
    pub(crate) cache: crate::ops::Caches<'d>,
    /// How many frames were created in the run.
    pub(crate) made: u64,
    /// The segments of the frames below the top one: the segment limit is per run, not per frame
    /// (diff review of S1-12, item 8). A frame below the top one does not change until it becomes
    /// the top one.
    pub(crate) below: usize,
    /// The clip nodes of the frames below the top one (`Spent::memory`).
    pub(crate) below_nodes: usize,
    /// The weight and the byte estimate of the operands of the deferred shows (`Cont::Show`) of the
    /// frames below the top one: within the limit of one operand stack (re-check of the diff
    /// review, N3).
    pub(crate) deferred: (usize, usize),
    /// The dash numbers and the byte estimate of the copies in the `q` stacks of all frames: the
    /// dashes are within the limit of one operand stack (re-check of the diff review, N7).
    pub(crate) saved_dash: usize,
    pub(crate) saved_bytes: usize,
    /// The bytes of joining the `/Contents` parts (`Spent::memory`).
    pub(crate) joined: usize,
    /// The temporary memory of the last refused operand parse (an estimate [`crate::read::bound`]);
    /// it enters one memory check and is zeroed.
    pub(crate) transient: usize,
    /// The own parts of the current states of the frames below the top one (a memory estimate).
    pub(crate) below_state: usize,
    /// The `pdf.by_standard` items of text reading that have already been said on the page.
    pub(crate) said: crate::text::Clauses,
    /// The D2 notes of brief S1-117 already said on the page, by text: a form XObject's (an
    /// annotation appearance and a soft mask group included) and a Type 3 font's.
    pub(crate) void_said: [bool; 2],
    /// The shape of the entry that made the last name search miss and whether a stream below
    /// holds the name, read by `Run::missing` (brief S1-121, D5).
    pub(crate) miss: (crate::ops::search::Miss, bool),
    /// The object above `/Size` that a reference on the search path of the last name search
    /// points to, if that search missed (S1-133 D1): read by `Run::missing`, with and without the
    /// stop variant.
    pub(crate) above: Option<ObjId>,
    /// An empty operand buffer with the capacity from the previous operator: the frame's operand
    /// stack is not allocated anew for every operator (brief S1-37, R8). It is not in the memory
    /// estimate, as before: that counts the operands, not the capacity.
    pub(crate) spare: Vec<Object>,
    /// The paintings where the space by `/Default*` in gs is different (brief S1-34, R10; brief
    /// S1-49, part 2).
    pub(crate) default_gs_differs: u64,
    /// The pattern cells inside a cell of the same object with a different start
    /// ([`Outcome::pattern_nested`]).
    pub(crate) pattern_nested: u64,
    /// `gs` inside a text object whose `TK` differs from the current value and is ignored
    /// ([`crate::Outcome::tk_in_text`]).
    pub(crate) tk_in_text: u64,
    /// The Ts6 count (part Ts6 of S1-50): the lookups in a form without its own `/Resources` or in
    /// a stream above it where the gs chain gives not what the standard gives
    /// ([`crate::Outcome::form_resources_differs`]).
    pub(crate) form_resources_differs: u64,
    /// The frames in the stack whose gs context is not their own context: the Ts6 probe runs only
    /// if there are more than zero of them (diff review of Ts6, item 1).
    pub(crate) gs_split: usize,
    /// The replaced `/DefaultGray` and `/DefaultCMYK` with a profile (ICCBased, CalGray), once per
    /// space: the note `render.default_applied` (brief S1-49, part 2).
    pub(crate) default_applied: Vec<(crate::space::DefaultKey, Arc<ColorSpace>)>,
    /// The ICCBased check of the census ([`crate::Interpreter::inks_measured_icc`]): `true` —
    /// the profile is not processed, its `/Alternate` registers plates (S1-50 C7).
    pub(crate) icc: Option<&'i mut dyn FnMut(&ColorSpace) -> bool>,
    /// The page group colour space ([`crate::Outcome::page_cs`]).
    pub(crate) page_cs: Option<Arc<ColorSpace>>,
    /// The one annotation of the run ([`crate::Interpreter::annotation_inks`]; brief S1-130,
    /// D3): no page content.
    pub(crate) pick: Option<usize>,
    /// The annotation of [`Run::pick`] stays an annotation in the output; `false` — it is
    /// flattened.
    pub(crate) kept_form: bool,
    /// The page annotations of [`Run::pick`], read by the caller ([`Memo::given_annotations`]).
    pub(crate) given: Option<Arc<Vec<ifpdf_model::Annotation>>>,
    /// A `}` in `BX`…`EX` dropped operands since the last operator (brief S1-130, D4, table row
    /// 4: gs keeps them).
    pub(crate) bx_dropped: bool,
    /// [`Run::bx_dropped`] as the operator now executing found it.
    pub(crate) bx_args: bool,
    /// [`Frame::unpaired`] as the operator now executing found it.
    pub(crate) unpaired_args: bool,
    /// The work of the page this run shares with its other runs ([`crate::PageWork`]): taken at
    /// the start, given back at the end.
    pub(crate) work: Option<&'i mut crate::PageWork<'d>>,
}

/// The text of `pdf.by_standard` for `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` (brief S1-34,
/// R10; brief S1-49, part 2). The name is as before: the S1-34 tests rely on it.
pub const DEFAULT_RGB_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.6: /DefaultGray, /DefaultRGB, /DefaultCMYK are taken from the resources of the current stream; in a soft mask group /DefaultGray and /DefaultCMYK do not replace), gs differs: it looks for them along the chain of streams up to the page, skipping a Device space, an unfit one and the resources of a Type 3 glyph";

/// The bytes of a name for texts: up to 64 bytes.
pub(crate) fn quoted(bytes: &[u8]) -> String {
    ifpdf_cos::quote(bytes)
}

impl<'i, 'd> Run<'i, 'd> {
    pub(crate) fn new(
        it: &'i Interpreter<'d>,
        page: &'i Page<'d>,
        sink: &'i mut dyn Sink,
        repeats: Repeats,
    ) -> Self {
        Run {
            it,
            page,
            sink,
            tiles: 0,
            // The gs mode: the `/Default*` of a form depends on the callers (the gs chain, brief
            // S1-34, R10; brief S1-49, part 2): a repeat is not skipped.
            skip_repeats: repeats != Repeats::Run && !it.gs_mode,
            force: if repeats == Repeats::Run {
                it.force
            } else {
                it.force.counting()
            },
            census: repeats == Repeats::Census,
            memo: Memo::new(it.doc, it.options.limits),
            inks: Registrar::default(),
            frames: Vec::new(),
            marks: Vec::new(),
            gs_marks: 100,
            serial: 0,
            hidden: 0,
            saves: 0,
            stopped: false,
            forms: 0,
            done: BTreeSet::new(),
            never: BTreeSet::new(),
            brace: false,
            page_context: 0,
            cache: crate::ops::Caches::default(),
            made: 0,
            below: 0,
            below_nodes: 0,
            deferred: (0, 0),
            saved_dash: 0,
            saved_bytes: 0,
            joined: 0,
            transient: 0,
            below_state: 0,
            said: crate::text::Clauses::default(),
            void_said: [false; 2],
            miss: Default::default(),
            above: None,
            spare: Vec::new(),
            default_gs_differs: 0,
            pattern_nested: 0,
            tk_in_text: 0,
            form_resources_differs: 0,
            gs_split: 0,
            default_applied: Vec::new(),
            icc: None,
            page_cs: None,
            pick: None,
            kept_form: false,
            given: None,
            bx_dropped: false,
            bx_args: false,
            unpaired_args: false,
            work: None,
        }
    }

    /// The run of a page that shares `work` with its other runs ([`crate::PageWork`]): the memory
    /// of the objects read and the work spent go on from the runs before it; the run caches and
    /// the repeat skip keys go on from those of the same kind (kept, or not). Call it after
    /// [`Run::with_pick`].
    pub(crate) fn with_work(mut self, work: &'i mut crate::PageWork<'d>) -> Self {
        if let Some(mut memo) = work.memo.take() {
            memo.notes = crate::memo::Notes::new(self.it.options.limits.warnings);
            memo.features = BTreeSet::new();
            self.memo = memo;
        }
        let kind = work.kind(self.kept());
        self.cache = std::mem::take(&mut kind.cache);
        self.done = std::mem::take(&mut kind.done);
        self.never = std::mem::take(&mut kind.never);
        self.tiles = work.tiles;
        self.work = Some(work);
        self
    }

    /// Give the shared page work back ([`Run::with_work`]): the notes, features and work stay with
    /// this run's outcome.
    fn give_back(&mut self) {
        let Some(work) = self.work.take() else {
            return;
        };
        let fresh = Memo::new(self.it.doc, self.it.options.limits);
        let mut memo = std::mem::replace(&mut self.memo, fresh);
        self.memo.notes = std::mem::replace(
            &mut memo.notes,
            crate::memo::Notes::new(self.it.options.limits.warnings),
        );
        self.memo.features = std::mem::take(&mut memo.features);
        self.memo.spent = memo.spent;
        work.memo = Some(memo);
        let kind = work.kind(self.kept());
        kind.cache = std::mem::take(&mut self.cache);
        kind.done = std::mem::take(&mut self.done);
        kind.never = std::mem::take(&mut self.never);
        work.tiles = self.tiles;
    }

    /// The run of the annotation `index` of `list` alone ([`Run::pick`]), kept if `kept`
    /// ([`Run::kept_form`]).
    pub(crate) fn with_pick(
        mut self,
        index: usize,
        list: Arc<Vec<ifpdf_model::Annotation>>,
        kept: bool,
    ) -> Self {
        self.pick = Some(index);
        self.given = Some(list);
        self.kept_form = kept;
        self
    }

    /// Whether the run is the appearance of a kept annotation ([`Run::kept_form`]).
    pub(crate) fn kept(&self) -> bool {
        self.pick.is_some() && self.kept_form
    }

    /// The ICCBased check of the census ([`Run::icc`]).
    pub(crate) fn with_icc(mut self, icc: &'i mut dyn FnMut(&ColorSpace) -> bool) -> Self {
        self.icc = Some(icc);
        self
    }

    /// The dash numbers that a saved state holds (a `q` copy or the state of the calling stream)
    /// are within the limit `operands.value_items` and 128 per run: otherwise `[N numbers] 0 d q` ×
    /// K holds K dashes (re-check of the diff review, N7).
    pub(crate) fn hold_dash(&mut self, dash: usize, place: Option<ObjId>) -> Result<(), Error> {
        self.saved_dash += dash;
        let cap = self.it.options.limits.operands.value_items + OPERANDS;
        if self.saved_dash > cap {
            return Err(limit(
                format!(
                    "page limit on dashes in saved states exceeded (q stacks and calling streams): more than {cap} numbers"
                ),
                place,
            ));
        }
        Ok(())
    }

    /// The run and the work, also on a refusal.
    pub(crate) fn execute(mut self) -> (Result<Outcome, Error>, Spent) {
        let result = self.drive();
        self.measure();
        self.give_back();
        let spent = self.memo.spent;
        match result {
            Ok(()) => (Ok(self.outcome()), spent),
            Err(error) => (Err(error), spent),
        }
    }

    fn drive(&mut self) -> Result<(), Error> {
        self.start()?;
        while !self.stopped && !self.frames.is_empty() {
            self.step()?;
        }
        Ok(())
    }

    /// The run memory estimate now: what is held, the objects read, the join and the live
    /// structures; the largest is in `Spent::memory`.
    pub(crate) fn measure(&mut self) {
        let segment = 2 * (std::mem::size_of::<Segment>() + std::mem::size_of::<Span>());
        let node =
            2 * crate::memo::ENTRY + std::mem::size_of::<Clip>() + std::mem::size_of::<Path>();
        let frame = std::mem::size_of::<Frame<'_>>() + 2 * crate::memo::ENTRY;
        let (segments, nodes, operands, state) = match self.frames.last() {
            Some(top) => (
                top.segments(),
                top.nodes(),
                top.bytes,
                top.state.own(top.origin()).1,
            ),
            None => (0, 0, 0, 0),
        };
        let live = (self.below + segments) * segment
            + (self.below_nodes + nodes) * node
            + self.frames.len() * frame
            + self.marks.len() * std::mem::size_of::<Mark>()
            + self.saved_bytes
            + self.deferred.1
            + operands
            + self.joined
            + state
            + self.below_state
            + std::mem::take(&mut self.transient);
        let memory = self.memo.spent.held + self.memo.objects + live;
        if memory > self.memo.spent.memory {
            self.memo.spent.memory = memory;
        }
    }

    fn outcome(self) -> Outcome {
        let mut memo = self.memo;
        if self.default_gs_differs > 0 {
            // Once per page (brief S1-34, R10): by the standard `/Default*` comes from the
            // resources of the current stream; gs looks it up along the chain of streams to the
            // page (measurement Sh0.6).
            memo.notes.push(Warning {
                code: crate::BY_STANDARD,
                text: DEFAULT_RGB_BY_STANDARD.into(),
                object: self.page.id(),
                offset: None,
            });
        }
        memo.notes.finish();
        Outcome {
            warnings: memo.notes.warnings,
            repairs: memo.notes.repairs,
            // A text also written by a refused shape names that refusal's kind (diff review of
            // S1-96 P1, item 2).
            drawn: memo
                .notes
                .drawn
                .into_iter()
                .filter(|t| !memo.notes.refused.contains(t))
                .collect(),
            refused: memo.notes.refused.clone(),
            // A text also written by a refusal that is not one of these keeps that refusal.
            lenient: memo
                .notes
                .lenient
                .into_iter()
                .filter(|t| !memo.notes.strict.contains(t))
                .collect(),
            features: memo.features,
            spent: memo.spent,
            default_gs_differs: self.default_gs_differs,
            pattern_nested: self.pattern_nested,
            tk_in_text: self.tk_in_text,
            form_resources_differs: self.form_resources_differs,
            default_applied: self.default_applied,
            page_cs: self.page_cs,
            inks: Inks {
                spots: self.inks.spots,
                dropped: self.inks.dropped,
                all: self.inks.all,
                capacity: self.inks.capacity,
                first: self.inks.first,
            },
        }
    }

    /// The page frame: the `/Contents` parts as one stream.
    fn start(&mut self) -> Result<(), Error> {
        let page = self.page;
        // The run of one annotation takes the page object as measured by the page's own run
        // before it ([`Memo::page_measured`]).
        if self.given.is_some() {
            self.memo.page_measured(page)?;
        }
        self.memo.page(page)?;
        for warning in page.warnings() {
            self.memo.notes.push(warning.clone());
        }
        self.page_context = self.memo.page_context(page)?;
        // The run of one annotation takes the list its caller read once per page (diff review
        // of S1-130 P1, item 1: a read per annotation grew as the square of their number).
        if let (Some(list), Some(index)) = (self.given.take(), self.pick) {
            self.memo.given_annotations(list, index)?;
        }
        // The run of one annotation reads no page content.
        let parts = match self.pick {
            Some(_) => Vec::new(),
            None => {
                let read = page.contents()?;
                self.memo.absorb(read)
            }
        };
        let page_id = page.id().unwrap_or(ObjId::new(0, 0));
        let mut decoded = Vec::with_capacity(parts.len());
        // The join of the parts is a copy: repeats of one part in `/Contents` do not spend the
        // unpacking memory, but the join grows (security review of S1-12, item 1). Its length with
        // the repeats is within `decoded`.
        let mut joined = 0usize;
        for (index, part) in parts.iter().enumerate() {
            let bytes = self.memo.decode(part)?;
            if parts.len() > 1 {
                joined = joined.saturating_add(bytes.len()).saturating_add(1);
                if joined > self.it.options.limits.decoded {
                    return Err(limit(
                        "decompression limit exceeded: joining the /Contents parts with repeats",
                        page.id(),
                    ));
                }
            }
            let id = part.id().unwrap_or_else(|| part.holder());
            decoded.push((
                bytes,
                crate::events::StreamRef::Contents {
                    part: index as u32,
                    id,
                },
            ));
        }
        if parts.len() > 1 {
            self.joined = joined;
        }
        let content = Arc::new(Content::joined(
            decoded,
            crate::events::StreamRef::Object(page_id),
        ));
        let read = page.group()?;
        let mut inks = None;
        // `Force::opaque`: the page group is not announced.
        let group = match self.memo.absorb(read) {
            Some(value) if !self.force.opaque => {
                self.memo.hold(&value)?;
                let mut group = self.group(&value)?;
                if let Some(group) = &mut group {
                    inks = self.group_select(group, true, 0)?;
                }
                if let Some(group) = &group
                    && group.transparency
                {
                    self.memo.feature(Feature::PageGroup);
                    self.group_features(group, true);
                    self.page_cs = group.space.clone().or_else(|| group.color_space.clone());
                }
                group
            }
            _ => None,
        };
        let start = Matrix::start(self.it.options.device);
        let frame = NewFrame {
            scope: ScopeData::Page { group },
            level: Level::Page,
            content,
            context: self.page_context,
            inherited: None,
            void: false,
            state: GState::new(start),
            mode: Mode::default(),
            object: None,
            key: None,
        };
        self.enter(frame)?;
        if let Some(inks) = inks {
            self.register(&inks, 0)?;
        }
        Ok(())
    }

    /// The `/Group` dictionary (R3 item 1 of brief S1-20): a group for any dictionary, the `/S
    /// /Transparency` feature and the spaces from `/CS` and `/ColorSpace` separately. The census
    /// features are set by the caller ([`Run::group_features`]).
    pub(crate) fn group(&mut self, value: &Value) -> Result<Option<Group>, Error> {
        if value.dict().is_none() {
            return Ok(None);
        }
        let get = |memo: &mut Memo<'d>, key: &[u8]| -> Result<Option<Value>, Error> {
            match value.key(key) {
                Some(child) => crate::read::resolve(memo, child),
                None => Ok(None),
            }
        };
        let subtype = get(&mut self.memo, b"S")?;
        let transparency = subtype
            .as_ref()
            .and_then(Value::object)
            .and_then(Object::as_name)
            == Some(b"Transparency".as_slice());
        let flag = |found: Option<Value>| {
            found
                .as_ref()
                .and_then(Value::object)
                .is_some_and(|object| matches!(object, Object::Bool(true)))
        };
        let isolated = flag(get(&mut self.memo, b"I")?);
        let knockout = flag(get(&mut self.memo, b"K")?);
        let space = match get(&mut self.memo, b"CS")? {
            Some(found) => self.space_of(found)?.ok(),
            None => None,
        };
        let color_space = match get(&mut self.memo, b"ColorSpace")? {
            Some(found) => self.space_of(found)?.ok(),
            None => None,
        };
        Ok(Some(Group {
            value: value.clone(),
            transparency,
            isolated,
            knockout,
            space,
            color_space,
        }))
    }

    /// The features of the transparency group of a page or form: `/I`, `/K`, and for an isolated
    /// one (a page group is always isolated, §11.4.7) a space without a model (`group_space`, the
    /// coordinator's decision of S1-20: CalRGB, CalGray, Lab, DeviceN and others except DeviceGray,
    /// DeviceRGB, DeviceCMYK and ICCBased).
    pub(crate) fn group_features(&mut self, group: &Group, page: bool) {
        if group.isolated {
            self.memo.feature(Feature::GroupIsolated);
        }
        if group.knockout {
            self.memo.feature(Feature::GroupKnockout);
        }
        if page || group.isolated {
            let modeled = |space: &Option<Arc<ColorSpace>>| {
                space.as_deref().is_none_or(|space| {
                    matches!(
                        space,
                        ColorSpace::DeviceGray
                            | ColorSpace::DeviceRGB
                            | ColorSpace::DeviceCMYK
                            | ColorSpace::IccBased { .. }
                    )
                })
            };
            if !modeled(&group.space) || !modeled(&group.color_space) {
                self.memo.feature(Feature::GroupSpace);
            }
        }
    }

    pub(crate) fn frame(&self) -> Option<&Frame<'d>> {
        self.frames.last()
    }

    pub(crate) fn frame_mut(&mut self) -> Option<&mut Frame<'d>> {
        self.frames.last_mut()
    }

    /// Whether it is visible now: the marked content stack without hiding entries.
    pub(crate) fn visible(&self) -> bool {
        self.hidden == 0
    }

    /// Enter a region. A repeat skip in `inks` and the sink reply `Skip`: the region is not
    /// executed, `leave` comes at once. `Ok(true)`: the frame is pushed.
    pub(crate) fn enter(&mut self, new: NewFrame<'d>) -> Result<bool, Error> {
        if new.level != Level::Page && self.frames.len() > self.it.options.limits.depth {
            return Err(limit("page region nesting limit exceeded", new.object));
        }
        // `inks` executes mask groups as forms, with repeat skipping: their features are in the
        // census (R3 item 7 of brief S1-20); they give no spot colourants (`Mode::mask`).
        let internal_skip = self.skip_repeats
            && new
                .key
                .as_ref()
                .is_some_and(|key| self.done.contains(key) && !self.never.contains(key));
        if internal_skip {
            return Ok(false);
        }

        match self.sink.enter(&new.scope.view()) {
            Flow::Continue => {}
            Flow::Skip => {
                self.sink.leave(&new.scope.view());
                return Ok(false);
            }
            Flow::Stop => {
                self.stopped = true;
                return Ok(false);
            }
        }
        // Neither the annotation region nor its appearance counts as a form nesting level in gs: an
        // appearance with a chain of 511 forms is drawn, with 512 it is not, like a chain in the
        // page content (N4 of the diff review of S1-21, part 2; `z2_forms.py`).
        if new.level == Level::Form {
            self.forms += 1;
            if self.forms >= GS_FORMS {
                let at = self.place_of(new.object);
                self.memo.notes.push(Warning {
                    code: "pdf.gs_limit",
                    text: format!(
                        "no gs reference: form nesting of {GS_FORMS} and more: Ghostscript does not draw the page (P1); executed by the standard"
                    ),
                    object: at.0,
                    offset: at.1,
                });
            }
        }
        let top = self.marks.last().map_or(0, |mark| mark.serial);
        // Its own part of the clip chain is on top of the part shared with the calling frame; a
        // frame with a new state (a soft mask group, a cell) has no shared part except the initial
        // one.
        let (clip_base, caller_state) = match self.frames.last() {
            Some(parent) => {
                self.below += parent.segments();
                self.below_nodes += parent.nodes();
                (
                    (
                        new.state.clip_segments.min(parent.state.clip_segments),
                        new.state.clip_nodes.min(parent.state.clip_nodes),
                    ),
                    parent.state.own(parent.origin()),
                )
            }
            None => ((0, 0), (0, 0)),
        };
        // The state of the calling frame waits for the return, as a copy of `q` does: its dash is
        // within the same limit (re-check of the diff review, N7).
        self.below_state += caller_state.1;
        let place = self.place_of(new.object).0;
        self.hold_dash(caller_state.0, place)?;
        let glyph_hidden = self.frames.last().is_some_and(|parent| parent.glyph_hidden)
            || matches!(new.scope, ScopeData::Glyph { render: 3 | 7, .. });
        let origin = Arc::new(new.state.clone());
        // `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` of the stream are parsed on entry, as gs
        // does (brief S1-34, R10; measurement Sh0.9; S1-49 §5): not for a Type 3 glyph and a
        // pattern cell.
        let entered = (!matches!(new.level, Level::Glyph | Level::Pattern)).then_some(new.context);
        // The gs context (part Ts6 of S1-50): a form without its own `/Resources` has the gs
        // context of the caller, the others have the context of their own frame; so does a form
        // whose `/Resources` is null or refers to an undefined object (brief S1-117, D2).
        let gs_context = if new.level == Level::Form && new.inherited.is_some() && !new.void {
            self.caller_gs_context()
        } else {
            new.context
        };
        if gs_context != new.context {
            self.gs_split += 1;
        }
        self.frames.push(Frame {
            scope: new.scope,
            level: new.level,
            content: new.content,
            pos: 0,
            context: new.context,
            gs_context,
            inherited: new.inherited,
            void: new.void,
            state: new.state,
            saved: Vec::new(),
            path: PathBuild::default(),
            text: None,
            operands: Vec::new(),
            first: None,
            dropped: false,
            poisoned: false,
            gs_skip: false,
            unpaired: false,
            poisoned_hex: false,
            held: None,
            compat: 0,
            mode: new.mode,
            cont: None,
            object: new.object,
            key: new.key,
            marks_at: (self.marks.len(), top),
            executed: 0,
            id: self.made,
            clip_base,
            caller_state,
            weight: 0,
            bytes: 0,
            heavy: false,
            origin,
            current: 0,
            shadow: [None, None],
            borrowed: false,
            rest: None,
            glyph_hidden,
            gs_default: [None, None, None],
        });
        self.made += 1;
        self.measure();
        if let Some(context) = entered {
            self.entered_defaults(context)?;
        }
        Ok(true)
    }

    /// The fields of the census key by the `state` of the new region; the caller is the top frame.
    /// The root is the annotation if an annotation frame lies above the page frame: it is always
    /// second from the bottom (`Cont::Annotations`).
    pub(crate) fn census_key(&self, state: &GState<'d>) -> Option<Box<CensusKey>> {
        self.census.then(|| {
            Box::new(CensusKey {
                fill: Signature::of(&state.fill.space),
                stroke: Signature::of(&state.stroke.space),
                annotation: self
                    .frames
                    .get(1)
                    .is_some_and(|frame| frame.level == Level::Annotation),
                glyph_hidden: self.frame().is_some_and(|frame| frame.glyph_hidden),
                starts: starts(state)
                    .into_iter()
                    .map(|start| {
                        (
                            Signature::of(&start.fill.space),
                            Signature::of(&start.stroke.space),
                        )
                    })
                    .collect(),
            })
        })
    }

    fn place_of(&self, object: Option<ObjId>) -> (Option<ObjId>, Option<usize>) {
        match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(frame.current);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (object, None),
        }
    }

    /// A warning at the place `at` of the current frame.
    pub(crate) fn note(&mut self, code: &'static str, text: impl Into<String>, at: usize) {
        self.flush_held();
        let text = text.into();
        if code == "pdf.gs_repair" {
            self.memo.feature(Feature::GsRepair);
            self.memo.notes.refused(&text);
            self.memo.notes.strict(&text);
        }
        self.push_note(code, text, at);
    }

    /// Class G that gs `pdfwrite` never stops on under `-dPDFSTOPONERROR` (brief S1-130, D4, the
    /// rows 2 to 8 of its table): [`Run::repair`], the page refuses as before, and the text goes
    /// to [`Outcome::lenient`](crate::Outcome::lenient), which only the `pdfwrite` check reads.
    pub(crate) fn lenient_repair(&mut self, text: impl Into<String>, at: usize) {
        self.flush_held();
        let text = text.into();
        self.memo.feature(Feature::GsRepair);
        self.memo.notes.refused(&text);
        self.memo.notes.lenient(&text);
        self.push_note("pdf.gs_repair", text, at);
    }

    /// The entry of [`Run::note`] without the census flag.
    fn push_note(&mut self, code: &'static str, text: String, at: usize) {
        let (object, offset) = match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(at);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (self.page.id(), None),
        };
        self.memo.notes.push(Warning {
            code,
            text,
            object,
            offset,
        });
    }

    /// Class 2 and A: `pdf.content`.
    pub(crate) fn content(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.content", text, at);
    }

    /// Class G: `pdf.gs_repair`, the operator is skipped.
    pub(crate) fn repair(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.gs_repair", text, at);
    }

    /// Class G drawn (DECISIONS 2026-12-09, "S1-96, R2" and "gs repairs, general rule"): a gs
    /// repair kind measured equal to gs on synthetics is drawn as gs draws it, by default. The note
    /// `pdf.gs_repair` goes to [`Outcome::repairs`](crate::Outcome::repairs) as for
    /// [`Run::repair`], without the census flag `gs_repair` (the page does not refuse for it); its
    /// base text goes to [`Outcome::drawn`](crate::Outcome::drawn). Only the kinds of the S1-96
    /// and S1-102 tables, each under its narrowing; any other kind stays [`Run::repair`].
    pub(crate) fn drawn_repair(&mut self, text: impl Into<String>, at: usize) {
        self.flush_held();
        let text = text.into();
        self.memo.notes.drawn(&text);
        self.push_note("pdf.gs_repair", text, at);
    }

    /// A drawn gs repair kind that gs stops on under `-dPDFSTOPONERROR` (brief S1-121, D5; measures
    /// `s1121_stop`, `s1121_stop2`): [`Run::drawn_repair`], but with the stop variant of the
    /// document ([`Run::stops_here`]) the note refuses, with [`ifpdf_model::GS_STOP`] after the
    /// text. [`Run::drawn_repair`] is the class gs never stops on.
    pub(crate) fn stop_repair(&mut self, text: impl Into<String>, at: usize) {
        if self.stops_here() {
            self.repair(format!("{}{}", text.into(), ifpdf_model::GS_STOP), at);
        } else {
            self.drawn_repair(text, at);
        }
    }

    /// A drawn gs repair kind that gs stops on under `-dPDFSTOPONERROR` in every stream kind (brief
    /// S1-127, D2; measures `s1127_stop`, `s1127_levels`, `s1127_gt`): inside a text object, a
    /// Type 3 glyph procedure and a soft mask group gs keeps exit code 0 there and draws the page
    /// cut, which the engine does not draw. With the stop variant of the document the note
    /// refuses, with [`ifpdf_model::GS_STOP`] after the text; otherwise [`Run::drawn_repair`].
    /// Not [`Run::stop_repair`]: its glyph and mask exception does not hold for these kinds.
    pub(crate) fn stop_repair_everywhere(&mut self, text: impl Into<String>, at: usize) {
        if self.it.gs_stop {
            self.repair(format!("{}{}", text.into(), ifpdf_model::GS_STOP), at);
        } else {
            self.drawn_repair(text, at);
        }
    }

    /// [`Run::stop_repair_everywhere`] for the read-on note of a hexadecimal string with an
    /// invalid character inside an array or a dictionary operand: inside a text object of the
    /// current frame the stop note gets the never-stops mark of [`Run::lenient_repair`] (brief
    /// S1-130 P1, D4 table row 6, `h112-tj_in`: gs `pdfwrite` exits 0 there, measure `s1130_pw`;
    /// the coordinator's ruling in the catch-up with S1-127). The page refuses as before.
    pub(crate) fn read_on_repair(&mut self, text: impl Into<String>, at: usize) {
        let in_text = self.frame().is_some_and(|frame| frame.text.is_some());
        if self.it.gs_stop && in_text {
            self.lenient_repair(format!("{}{}", text.into(), ifpdf_model::GS_STOP), at);
        } else {
            self.stop_repair_everywhere(text, at);
        }
    }

    /// D5 of S1-137 (measures `s1137_twin`, `s1137_skip`): the note of a dictionary whose items
    /// do not pair, dropped as an operand, inside an operand or as the dictionary of an inline
    /// image. Without the stop variant [`Run::drawn_repair`]. With it the note refuses, with
    /// [`ifpdf_model::GS_STOP`] after the text: inside a text object of the current frame or with
    /// a Type 3 glyph procedure or a soft mask group anywhere in the stack (the stack test of
    /// [`Run::stops_here`]) gs keeps exit code 0 and draws the page cut, and gs `pdfwrite` exits
    /// 0, so the note gets the never-stops mark of [`Run::lenient_repair`]; elsewhere
    /// [`Run::repair`]. The appearance of a kept annotation never stops, as in
    /// [`Run::stops_here`] (`l_p_annot`, `l_i_annot`: gs `pdfwrite` exits 0).
    pub(crate) fn unpaired_repair(&mut self, text: impl Into<String>, at: usize) {
        if !self.it.gs_stop || self.kept() {
            self.drawn_repair(text, at);
            return;
        }
        let text = format!("{}{}", text.into(), ifpdf_model::GS_STOP);
        let in_text = self.frame().is_some_and(|frame| frame.text.is_some());
        let cut = self
            .frames
            .iter()
            .any(|frame| matches!(frame.level, Level::Glyph | Level::Mask));
        if in_text || cut {
            self.lenient_repair(text, at);
        } else {
            self.repair(text, at);
        }
    }

    /// Whether a kind gs stops on refuses here: the stop variant of the document, no Type 3 glyph
    /// procedure or soft mask group anywhere in the stack (measure `s1121_stop2`: gs does not stop
    /// inside them, nor in a form they call), and not while the top frame reads the rest of a
    /// hexadecimal string with an invalid character ([`Frame::rest`]; measure `s1121_stop`,
    /// `s109-rp_hex_only`: gs does not stop on `<GG> Tj`, whose read-on gives `G` without its
    /// operand).
    /// The appearance of a kept annotation never stops here (brief S1-130, D1; [`Run::kept`]).
    pub(crate) fn stops_here(&self) -> bool {
        self.it.gs_stop
            && !self.kept()
            && self.frame().is_none_or(|frame| frame.rest.is_none())
            && !self
                .frames
                .iter()
                .any(|frame| matches!(frame.level, Level::Glyph | Level::Mask))
    }

    /// Whether the top frame is a content stream of the page (`/Contents`), not a form XObject, a
    /// pattern, a Type 3 glyph procedure, a soft mask group or an annotation appearance.
    pub(crate) fn page_level(&self) -> bool {
        self.frame().is_some_and(|frame| frame.level == Level::Page)
    }

    /// The held note of the top frame raised as refusing, in its place before any later note.
    fn flush_held(&mut self) {
        if let Some((text, at)) = self.frames.last_mut().and_then(|frame| frame.held.take()) {
            self.repair(text, at);
        }
    }

    /// Class 1≠: `pdf.gs_reading`.
    pub(crate) fn reading(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.gs_reading", text, at);
    }

    /// One step: a continuation or a token of the top frame.
    ///
    /// The bytes that the step passed through the lexer (spaces, comments, the token, the operand
    /// value, the data of an inline image) go to `spent.bytes`: a repeat of a form costs in
    /// proportion to its size (security review of S1-12, item 3).
    fn step(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        if let Some(cont) = frame.cont.take() {
            return self.resume(cont);
        }
        let (id, from, len) = (frame.id, frame.pos, frame.content.len());
        let index = self.frames.len() - 1;
        self.token()?;
        // The step frame is taken off only at the end of its stream; new ones go on top.
        let to = match self.frames.get(index) {
            Some(frame) if frame.id == id => frame.pos,
            _ => len,
        };
        self.lexed(to.saturating_sub(from))
    }

    /// The lexer byte count.
    pub(crate) fn lexed(&mut self, bytes: usize) -> Result<(), Error> {
        let spent = &mut self.memo.spent;
        spent.bytes = spent.bytes.saturating_add(bytes as u64);
        if spent.bytes > self.it.options.limits.bytes {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(frame.pos).stream.id());
            return Err(limit("page lexer byte limit exceeded", place));
        }
        Ok(())
    }

    /// The count of a shown glyph.
    pub(crate) fn glyph(&mut self) -> Result<(), Error> {
        let spent = &mut self.memo.spent;
        spent.glyphs += 1;
        if spent.glyphs > self.it.options.limits.glyphs {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(frame.pos).stream.id());
            return Err(limit("page glyph limit exceeded", place));
        }
        Ok(())
    }

    /// A token of the top frame.
    fn token(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let content = frame.content.clone();
        let bytes: &[u8] = &content.bytes;
        // The start of the step: the white space and the comments before the token are its part.
        let step = frame.pos;
        let mut lexer = Lexer::new(bytes, frame.pos);
        let token = match lexer.next() {
            Ok(Some(token)) => token,
            Ok(None) => {
                frame.pos = bytes.len();
                self.past(step, bytes.len());
                return self.finish();
            }
            Err(error) => {
                // An unclosed string: up to the end of the stream.
                let at = error.offset.unwrap_or(frame.pos);
                frame.pos = bytes.len();
                frame.clear_operands();
                self.past(step, bytes.len());
                if content.in_last_part(at) {
                    self.content(
                        "unclosed string at the end of the stream dropped (class 2)",
                        at,
                    );
                } else {
                    self.repair("string cut by a boundary of the /Contents parts", at);
                }
                return Ok(());
            }
        };
        if frame
            .rest
            .is_some_and(|(close, _)| close == token.span.start)
        {
            frame.rest = None;
        }
        match token.kind {
            TokenKind::Word => {
                let word = token.bytes(bytes);
                match word {
                    b"true" | b"false" | b"null" => self.operand(&content, lexer, token, step),
                    _ if self.gs_number(word, &lexer, &token) => {
                        self.operand(&content, lexer, token, step)
                    }
                    b"BI" => {
                        self.flush_held();
                        if let Some(frame) = self.frames.last_mut() {
                            frame.pos = token.span.end;
                            frame.current = token.span.start;
                        }
                        self.inline_image(&content, token.span.start, step)
                    }
                    _ if self.past_token(step, token.span.end) => Ok(()),
                    b")" | b">" if self.it.gs_reading => {
                        self.closer(word, token.span.start, token.span.end);
                        Ok(())
                    }
                    _ => {
                        if let Some(frame) = self.frames.last_mut() {
                            frame.pos = token.span.end;
                        }
                        self.operator(word, token.span.start, token.span.end)
                    }
                }
            }
            TokenKind::Number
            | TokenKind::Name
            | TokenKind::LiteralString
            | TokenKind::HexString
            | TokenKind::ArrayOpen
            | TokenKind::DictOpen => self.operand(&content, lexer, token, step),
            TokenKind::ArrayClose
            | TokenKind::DictClose
            | TokenKind::BraceOpen
            | TokenKind::BraceClose => {
                if self.past_token(step, token.span.end) {
                    return Ok(());
                }
                let name = token.bytes(bytes);
                // D1 of S1-112: `}` is ignored only outside `BX`…`EX` (ISO 32000-2 7.8.2,
                // Table 33: an unrecognised operator there is skipped with its operands) and
                // with no `{` met before it in the run (gs then drops the operands between them).
                let ignored = self.it.gs_reading
                    && match token.kind {
                        TokenKind::ArrayClose | TokenKind::DictClose => true,
                        TokenKind::BraceClose => {
                            !self.brace && self.frame().is_some_and(|frame| frame.compat == 0)
                        }
                        _ => false,
                    };
                if token.kind == TokenKind::BraceOpen {
                    self.brace = true;
                }
                if ignored {
                    self.closer(name, token.span.start, token.span.end);
                    return Ok(());
                }
                if let Some(frame) = self.frames.last_mut() {
                    frame.pos = token.span.end;
                }
                self.operator(name, token.span.start, token.span.end)
            }
        }
    }

    /// D1 of S1-112 (measures `s1112_delim`, `s1112_levels`, `s1112_open`; ISO 32000-2 7.2.3): a
    /// closing delimiter (`]`, `>>`, `}`, `)`, `>`) with nothing open is neither an operand nor an
    /// operator; under the gs reading it is ignored as gs ignores it, in every stream kind: the
    /// operands before it, the place of the first one, the poisoned state and the operator count
    /// stay.
    fn closer(&mut self, token: &[u8], from: usize, to: usize) {
        let mut in_text = false;
        if let Some(frame) = self.frames.last_mut() {
            frame.pos = to;
            if token == b"}" {
                frame.borrowed = true;
            }
            in_text = frame.text.is_some();
        }
        let text = format!(
            "closing delimiter {} without an opening one: ignored, as gs does",
            quoted(token)
        );
        // S1-121 D5 (measure `s1121_stop`, `d112`): gs stops on `]`, `>>`, `)`, `>` outside a
        // text object, not on `}` nor inside one.
        if token == b"}" || in_text {
            self.drawn_repair(text, from);
        } else {
            self.stop_repair(text, from);
        }
    }

    /// D3 of S1-112, the limit of the reading: while the run reads the rest of a hexadecimal
    /// string with an invalid character ([`Frame::rest`]), a step (one token, with the white
    /// space and the comments before it and everything it reads) that starts before the `>` of
    /// the string shall end at or before it; only such rests are measured (`s1112_hexmodel`,
    /// `s1112_hexrest`). Whether the step `start..end` ran past the `>`: then the string gets the
    /// refusing note it has outside the reading, the frame is poisoned and the `>` forgotten;
    /// the caller drops the step (no operand pushed, no operator executed) and goes on at `end`.
    pub(crate) fn past(&mut self, start: usize, end: usize) -> bool {
        let Some(frame) = self.frames.last_mut() else {
            return false;
        };
        let Some((close, at)) = frame.rest else {
            return false;
        };
        if start >= close || end <= close {
            return false;
        }
        frame.rest = None;
        frame.poisoned = true;
        frame.poisoned_hex = false;
        self.repair(format!("operand not parsed: {HEX_CHARACTER}"), at);
        true
    }

    /// [`Run::past`] for a token that reads nothing after itself (an operator, a delimiter): a
    /// comment before it swallowed the `>`. The token is dropped.
    fn past_token(&mut self, step: usize, end: usize) -> bool {
        let past = self.past(step, end);
        if past && let Some(frame) = self.frames.last_mut() {
            frame.pos = end;
        }
        past
    }

    /// K5 (DECISIONS 2026-12-09, "gs repairs, general rule"; measure `s1102_kinds`, `exp_*`): under
    /// the gs reading a word in exponent form is an operand, read by the gs operand read of
    /// `ifpdf-cos` (the word is its oracle: `5e` and radix numbers stay operators, as before). Only
    /// a word that starts with a digit, a sign or a dot is tried; no operator does.
    fn gs_number(&self, word: &[u8], lexer: &Lexer<'_>, token: &Token) -> bool {
        self.it.gs_reading
            && word
                .first()
                .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'))
            && ifpdf_cos::Object::operand_gs(
                &mut lexer.clone(),
                token.clone(),
                &self.it.options.limits.operands,
            )
            .is_ok()
    }

    /// An operand onto the stack: the value rules of `ifpdf-cos`, the last 128; under the gs reading
    /// a number in exponent form is read as its value (K5).
    fn operand(
        &mut self,
        content: &Arc<Content>,
        mut lexer: Lexer<'_>,
        token: Token,
        step: usize,
    ) -> Result<(), Error> {
        let start = token.span.start;
        let string = matches!(token.kind, TokenKind::LiteralString | TokenKind::HexString);
        let hex = token.kind == TokenKind::HexString;
        let token_end = token.span.end;
        let limits = self.it.options.limits.operands;
        let result = if self.it.gs_reading {
            ifpdf_cos::Object::operand_gs(&mut lexer, token, &limits)
        } else {
            ifpdf_cos::operand(&mut lexer, token, &limits)
        };
        let end = lexer.position();
        if result.is_err() {
            // A failed parse managed to build part of the value: the elements are not more than the
            // limit and not more than the bytes read.
            let items = limits.value_items.min(end.saturating_sub(start) + 1);
            self.transient = self.transient.max(crate::read::bound(items));
        }
        // D3 of S1-112: the end of what the step read, not of its token (an array ends after
        // its `[`); for a hexadecimal string that is its token end, so a bad string inside the
        // rest of another is never read on.
        let hard = matches!(&result, Err(error) if error.kind == ErrorKind::Limit);
        if !hard && self.past(step, end.max(token_end)) {
            if let Some(frame) = self.frames.last_mut() {
                frame.pos = end.max(token_end);
            }
            return Ok(());
        }
        match result {
            Ok((object, warnings)) => {
                // D2 of S1-127: a hexadecimal string with an invalid character inside an array
                // or a dictionary read on by `ifpdf-cos` (its D1). A boundary of the `/Contents`
                // parts inside the operand is not measured (for one inside the string ISO
                // 32000-2 7.7.3.3, Table 31, `/Contents`: the parts split only between lexical
                // tokens): the refusal of the string, nothing pushed. D3 of S1-137: a dictionary
                // whose items do not pair dropped inside the operand likewise (not measured).
                let unpaired = |warning: &Warning| warning.text == DICT_UNPAIRED_ITEM;
                let first = |dict: bool| {
                    warnings
                        .iter()
                        .find(|warning| warning.code == GS_REPAIR && unpaired(warning) == dict)
                        .map(|warning| warning.offset.unwrap_or(start))
                };
                let read_on = first(false)
                    .map(|at| (HEX_CHARACTER, at))
                    .or_else(|| first(true).map(|at| (DICT_UNPAIRED, at)));
                if let Some((message, at)) = read_on
                    && content.crosses(start, end)
                {
                    // The value was built: its bytes go to the memory check as a parsed one.
                    self.transient = self.transient.max(crate::read::measure(&object).1);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pos = end;
                    }
                    self.repair(format!("operand not parsed: {message}"), at);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned = true;
                        frame.poisoned_hex = false;
                    }
                    return Ok(());
                }
                for warning in warnings {
                    let at = warning.offset.unwrap_or(start);
                    if warning.code == ifpdf_cos::RepairKind::Number.code() {
                        // K5 (DECISIONS 2026-12-09, "gs repairs, general rule"; measure
                        // `s1102_kinds`, `exp_content`, `exp_forms`): only under the gs reading;
                        // the object-level warning is dropped.
                        self.drawn_repair(EXPONENT, at);
                    } else if warning.code == GS_REPAIR && unpaired(&warning) {
                        // D3 of S1-137 (measures `s1137_twin`, `s1137_skip`): no item, drawn.
                        self.unpaired_repair(warning.text, at);
                    } else if warning.code == GS_REPAIR {
                        // D2 of S1-127 (measures `s1127_inner`, `s1127_levels`): drawn in every
                        // stream kind; gs stops on it under `-dPDFSTOPONERROR`. Inside a text
                        // object gs `pdfwrite` does not (S1-130 P1, `Run::read_on_repair`).
                        self.read_on_repair(warning.text, at);
                    } else {
                        self.note(warning.code, warning.text, at);
                    }
                }
                if string && content.crosses(start, token_end) {
                    self.repair("string cut by a boundary of the /Contents parts", start);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned = true;
                        frame.poisoned_hex = false;
                    }
                }
                let Some(frame) = self.frames.last_mut() else {
                    return Ok(());
                };
                frame.pos = end;
                if frame.first.is_none() {
                    frame.first = Some(start);
                }
                // The new operand is parsed while the old ones are still on the stack: the largest
                // one before discarding goes to the memory check, even if the operator will not see
                // what was discarded.
                let (items, bytes) = crate::read::measure(&object);
                let peak = frame.bytes + bytes;
                if frame.operands.len() >= OPERANDS {
                    let old = frame.operands.remove(0);
                    let (items, bytes) = crate::read::measure(&old);
                    frame.weight = frame.weight.saturating_sub(items);
                    frame.bytes = frame.bytes.saturating_sub(bytes);
                    frame.dropped = true;
                }
                // The stack weight is within one operand and 128 scalars: K operands by
                // `value_items` would otherwise hold K × the limit (diff review of S1-12, item 5),
                // and an operand after the largest allowed array does not reset it (re-check, N8).
                frame.weight += items;
                frame.bytes += bytes;
                frame.operands.push(object);
                while frame.weight > limits.value_items + OPERANDS && frame.operands.len() > 1 {
                    let old = frame.operands.remove(0);
                    let (items, bytes) = crate::read::measure(&old);
                    frame.weight = frame.weight.saturating_sub(items);
                    frame.bytes = frame.bytes.saturating_sub(bytes);
                    frame.heavy = true;
                }
                self.transient = self.transient.max(peak);
                Ok(())
            }
            Err(error) if error.kind == ErrorKind::Limit => {
                let pos = content.pos(error.offset.unwrap_or(start));
                Err(Error {
                    object: Some(pos.stream.id()),
                    offset: Some(pos.offset as usize),
                    ..error
                })
            }
            Err(error) => {
                let at = error.offset.unwrap_or(start);
                let at_end = end >= content.len();
                // The hexadecimal string that is itself the operand has an invalid character.
                let bad = hex && error.message == HEX_CHARACTER;
                // ISO 32000-2 7.7.3.3, Table 31, `/Contents`: the parts split only between
                // lexical tokens; a bad string cut by a boundary is not measured.
                let cut = content.crosses(start, token_end);
                let go_on = bad
                    .then(|| content.bytes.get(start + 1..token_end.saturating_sub(1)))
                    .flatten()
                    .and_then(ifpdf_cos::lexer::hex_go_on);
                // D3 of S1-112 (measures `s1112_hex`, `s1112_hexend`, `s1112_hexrest`,
                // `s1112_hexmodel`, `s1112_hexlong`, `s1112_levels`): under the gs reading the
                // string is no operand and the content is read on after its bad pair, in every
                // stream kind; nothing is pushed and the frame is not poisoned.
                if self.it.gs_reading && bad && !cut {
                    if let Some(frame) = self.frames.last_mut() {
                        match go_on {
                            None => frame.pos = token_end,
                            Some(offset) => {
                                frame.pos = start + 1 + offset;
                                frame.rest = Some((token_end.saturating_sub(1), at));
                            }
                        }
                    }
                    self.drawn_repair(HEX_READ_ON, start);
                    return Ok(());
                }
                // D2 of S1-127 (measure `s1127_gt`, `t_gt_dbl`, `g_dash`): `>>` at the `>` of a
                // bad string inside an array that is itself the operand; gs reports an error and
                // skips the operator, in a text object and outside it. Nothing is pushed, the
                // reading goes on after the `>>`, the operator is skipped by a drawn note. An
                // operand that a boundary of the `/Contents` parts cuts is not measured.
                if self.it.gs_reading
                    && error.message == ifpdf_cos::lexer::HEX_CLOSED_BY_DICT_CLOSE
                    && !content.crosses(start, end)
                {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pos = end;
                        frame.poisoned = true;
                        frame.poisoned_hex = false;
                        frame.gs_skip = true;
                    }
                    // S1-137 D6 (measure `s1137_skip`, `t_gt_dbl`): inside a text object gs
                    // `pdfwrite` does not stop on it.
                    self.read_on_repair(
                        format!(
                            "operand not parsed: {}: the operator is skipped, as gs does",
                            error.message
                        ),
                        at,
                    );
                    return Ok(());
                }
                // D3 of S1-137 (measures `s1137_twin`, `s1137_skip`): a dictionary whose items do
                // not pair is no operand; gs reads on after its `>>`, also when no operator
                // follows (`e_twin`, `e_hex`). Nothing pushed, the frame not poisoned; with an
                // operand on the stack `BDC` and `DP` left without their property list are
                // skipped ([`Frame::unpaired`]). An operand that a boundary of the `/Contents`
                // parts cuts is not measured.
                if self.it.gs_reading
                    && error.message == DICT_UNPAIRED
                    && !content.crosses(start, end)
                {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pos = end;
                        frame.unpaired |= !frame.operands.is_empty();
                    }
                    self.unpaired_repair(UNPAIRED_DROPPED, start);
                    return Ok(());
                }
                if let Some(frame) = self.frames.last_mut() {
                    frame.pos = end.max(token_end);
                }
                if at_end && content.in_last_part(start) {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.clear_operands();
                    }
                    self.content(
                        "unclosed array or dictionary at the end of the stream dropped (class 2)",
                        start,
                    );
                } else {
                    let text = format!("operand not parsed: {}", error.message);
                    // R3 of S1-109 (measures `s1109_kinds`, `s1109_shapes`, `rp_hex*`): the first
                    // such note of an operator, for a hexadecimal string that is itself the
                    // operand, in a page content stream, waits for the operator, which draws
                    // it only as the only operand of `Tj`. Any other note, a second one included,
                    // raises it as refusing first. S1-112, D3: not under the gs reading (the
                    // string is read on above, or refuses at once), and only for a string the
                    // reading closes (`w_only_lit`: gs shows a literal string of the rest) that
                    // no boundary of the `/Contents` parts cuts (not measured).
                    let hold = !self.it.gs_reading
                        && bad
                        && go_on.is_none()
                        && !cut
                        && self.page_level()
                        && self
                            .frame()
                            .is_some_and(|frame| !frame.poisoned && frame.held.is_none());
                    // S1-130 D4, table row 6 (`h112-tj_in`): gs `pdfwrite` never stops on a
                    // hexadecimal string with an invalid character, nor on the operator skipped
                    // for it.
                    let hex_kind = error.message == HEX_CHARACTER;
                    if hold {
                        if let Some(frame) = self.frames.last_mut() {
                            frame.held = Some((text, at));
                        }
                    } else if hex_kind {
                        self.lenient_repair(text, at);
                    } else {
                        self.repair(text, at);
                    }
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned_hex = hex_kind && (!frame.poisoned || frame.poisoned_hex);
                        frame.poisoned = true;
                    }
                }
                Ok(())
            }
        }
    }

    /// An operator: the count, the operands, the execution.
    fn operator(&mut self, name: &[u8], from: usize, to: usize) -> Result<(), Error> {
        let limits = self.it.options.limits;
        self.memo.spent.operators += 1;
        if self.memo.spent.operators > limits.operators {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(from).stream.id());
            return Err(limit("page operator limit exceeded", place));
        }
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let mut operands = std::mem::replace(&mut frame.operands, std::mem::take(&mut self.spare));
        let operand_bytes = frame.bytes;
        frame.weight = 0;
        frame.bytes = 0;
        let first = frame.first.take().unwrap_or(from);
        let dropped = std::mem::replace(&mut frame.dropped, false);
        let heavy = std::mem::replace(&mut frame.heavy, false);
        let poisoned = std::mem::replace(&mut frame.poisoned, false);
        let gs_skip = std::mem::replace(&mut frame.gs_skip, false);
        self.unpaired_args = std::mem::replace(&mut frame.unpaired, false);
        let poisoned_hex = std::mem::replace(&mut frame.poisoned_hex, false);
        let held = frame.held.take();
        frame.executed += 1;
        frame.current = first;
        let at = At { from: first, to };
        if poisoned {
            let text = format!("operator {} skipped: operand not parsed", quoted(name));
            match held {
                // R3 of S1-109: gs shows nothing for a `Tj` whose hexadecimal string has an
                // invalid character and goes on, as the engine does; both notes are drawn ones.
                // Only when the string is the only operand: every operand parsed before or after
                // it is on the stack here, and with another string gs differs (measure
                // `s1109_review`, `hx_str_before`, `hx_str_after`).
                Some((first, first_at)) if name == b"Tj" && operands.is_empty() => {
                    self.drawn_repair(first, first_at);
                    self.drawn_repair(text, from);
                }
                Some((first, first_at)) => {
                    self.repair(first, first_at);
                    self.repair(text, from);
                }
                // D2 of S1-127: gs skips the operator; any other poisoning of the frame comes
                // with a refusing note of its own.
                None if gs_skip => self.drawn_repair(text, from),
                None if poisoned_hex => self.lenient_repair(text, from),
                None => self.repair(text, from),
            }
            return Ok(());
        }
        if dropped {
            self.content(
                format!(
                    "more than {OPERANDS} operands before {}: the earliest dropped (class 2)",
                    quoted(name)
                ),
                from,
            );
        }
        if heavy {
            self.content(
                format!(
                    "operands before {} exceed {} elements together: the earliest dropped (class 2)",
                    quoted(name),
                    self.it.options.limits.operands.value_items + OPERANDS
                ),
                from,
            );
        }
        // The operands live while the operator executes: the check after it sees them.
        self.transient = self.transient.max(operand_bytes);
        let result = self.dispatch(name, &mut operands, at);
        operands.clear();
        self.spare = operands;
        self.measure();
        result
    }

    /// An operator event with the state of the top frame.
    pub(crate) fn emit(&mut self, name: &[u8], operands: &[Object], at: At) {
        let visible = self.visible();
        let Some(frame) = self.frames.last() else {
            return;
        };
        let span = frame.content.span(at.from, at.to);
        let flow = self.sink.operator(&Operator {
            name,
            operands,
            span,
            state: &frame.state,
            visible,
            compat: frame.compat > 0,
        });
        if flow == Flow::Stop {
            self.stopped = true;
        }
    }

    /// Whether the drop rules of [`crate::Force`] take the operator `what` of the top
    /// frame. Inside a tiling pattern cell nothing is dropped.
    pub(crate) fn drops(&self, what: Dropped) -> bool {
        let force = self.force;
        if !(force.drop_vector || force.drop_image || force.drop_text) {
            return false;
        }
        if self
            .frames
            .iter()
            .any(|frame| frame.level == Level::Pattern)
        {
            return false;
        }
        match what {
            Dropped::Vector => force.drop_vector,
            Dropped::Image => force.drop_image,
            Dropped::TextClip => force.drop_text,
            Dropped::Text { type3 } => {
                force.drop_text
                    || (force.drop_vector
                        && !type3
                        && self
                            .frame()
                            .is_some_and(|frame| matches!(frame.state.text.render, 1 | 2 | 5 | 6)))
            }
        }
    }

    /// A drawing event. `false`: the operator is dropped by [`crate::Force`]: it
    /// paints nothing and no tiling cell runs for it; a dropped path with a clip still
    /// reaches the sink, as a path that paints nothing.
    pub(crate) fn paint(&mut self, kind: PaintKind<'_>, spans: &[Span]) -> bool {
        let (kind, painted) = match kind {
            PaintKind::Path {
                path,
                fill,
                stroke,
                clip,
            } if (fill.is_some() || stroke) && self.drops(Dropped::Vector) => {
                if clip.is_none() {
                    return false;
                }
                let kept = PaintKind::Path {
                    path,
                    fill: None,
                    stroke: false,
                    clip,
                };
                (kept, false)
            }
            PaintKind::Shading { .. } if self.drops(Dropped::Vector) => return false,
            PaintKind::Image(_) if self.drops(Dropped::Image) => return false,
            PaintKind::Text { font, .. }
                if self.drops(Dropped::Text {
                    type3: font.type3.is_some(),
                }) =>
            {
                return false;
            }
            kind => (kind, true),
        };
        let visible = self.visible() && !self.frame().is_some_and(|frame| frame.mode.paint_off);
        let Some(frame) = self.frames.last() else {
            return painted;
        };
        let Some(resources) = self.memo.resources(frame.context) else {
            return painted;
        };
        let flow = self.sink.paint(&Paint {
            kind,
            state: &frame.state,
            visible,
            spans,
            resources,
        });
        if flow == Flow::Stop {
            self.stopped = true;
        }
        painted
    }

    /// The span of a segment of the top frame.
    pub(crate) fn span(&self, at: At) -> Option<Span> {
        self.frame().map(|frame| frame.content.span(at.from, at.to))
    }

    /// The end of the stream of the top frame.
    fn finish(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let end = frame.content.len();
        let level = frame.level;
        let page = level == Level::Page;
        let held = frame.held.take();
        let open_path = frame.path.open();
        let open_text = frame.text.is_some();
        let unbalanced = !frame.saved.is_empty();
        let leftover = !frame.operands.is_empty();
        frame.clear_operands();
        let compat = frame.compat;
        let open_marks = self.marks.len() > frame.marks_at.0;
        if let Some((text, at)) = held {
            self.repair(text, at);
        }
        if leftover {
            self.content(
                "operands without an operator at the end of the stream (class 2)",
                end,
            );
        }
        if open_path {
            self.content(
                "unclosed path at the end of the stream is not drawn (class 2)",
                end,
            );
        }
        if compat > 0 {
            self.content("BX without EX (class 2)", end);
        }
        if open_marks && cached(level, frame_d1(&self.frames)) {
            self.repair(
                "BMC/BDC without EMC in a pattern cell, a d1 glyph or a soft mask group: in gs the result depends on the cache (measurement Z1 item 14; diff review of part 1, item 2; as the decision of 2026-11-28 on search below the frame)",
                end,
            );
        }
        if open_marks {
            if page {
                self.content(
                    "BMC/BDC without EMC at the end of the page content: in effect to the end of the page, and on annotations (§14.6, class 2)",
                    end,
                );
            } else {
                self.content(
                    "BMC/BDC without EMC at the end of the region stream: in effect further in the calling stream (§14.6, class 2)",
                    end,
                );
            }
        }
        if open_text {
            if page {
                self.content(
                    "BT without ET at the end of the page content (class A): as with ET",
                    end,
                );
            } else {
                self.repair("BT without ET at the end of the region stream", end);
            }
            crate::text::close_text(self, end)?;
        }
        if unbalanced {
            if page {
                self.content(
                    "q without Q at the end of the page content (class A): the picture does not depend on the repair",
                    end,
                );
            } else {
                self.repair("q without Q at the end of the region stream", end);
            }
        }
        if page && (self.it.options.annotations || self.pick.is_some()) {
            // The printed annotations come after the page content, in the same frame; the run of
            // one annotation starts at it.
            let first = self.pick.unwrap_or(0);
            if let Some(frame) = self.frames.last_mut()
                && frame.level == Level::Page
                && !matches!(frame.cont, Some(Cont::Annotations(_)))
            {
                frame.cont = Some(Cont::Annotations(first));
                frame.path = PathBuild::default();
                frame.text = None;
                return Ok(());
            }
        }
        self.leave()
    }

    /// Leave the top region.
    pub(crate) fn leave(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.pop() else {
            return Ok(());
        };
        if let Some(top) = self.frames.last() {
            self.below = self.below.saturating_sub(top.segments());
            self.below_nodes = self.below_nodes.saturating_sub(top.nodes());
        }
        self.saved_dash = self.saved_dash.saturating_sub(frame.caller_state.0);
        self.below_state = self.below_state.saturating_sub(frame.caller_state.1);
        for state in &frame.saved {
            self.saved_dash = self.saved_dash.saturating_sub(state.saved_dash);
            self.saved_bytes = self.saved_bytes.saturating_sub(state.saved_bytes);
        }
        self.saves = self.saves.saturating_sub(frame.saved.len());
        if frame.level == Level::Form {
            self.forms = self.forms.saturating_sub(1);
        }
        if frame.gs_context != frame.context {
            self.gs_split = self.gs_split.saturating_sub(1);
        }
        let top = self.marks.last().map_or(0, |mark| mark.serial);
        self.sink.leave(&frame.scope.view());
        // The frame outcome depends on the callers, and so does the outcome of the calling frame
        // (S1-22, change 4).
        if frame.borrowed
            && let Some(caller) = self.frames.last_mut()
            && caller.level != Level::Page
        {
            caller.borrowed = true;
        }
        // The repeat skip keys count into what is held: there are as many as there are different
        // entries into regions, and that is limited only by the operators.
        if let Some(key) = frame.key {
            let marks = (self.marks.len(), top) != frame.marks_at;
            let held = key.held();
            if (marks || frame.borrowed) && self.never.insert(key.clone()) {
                self.memo.retain(held, frame.object)?;
            }
            if self.done.insert(key) {
                self.memo.retain(held, frame.object)?;
            }
        }
        Ok(())
    }

    /// The continuation of the top frame.
    fn resume(&mut self, cont: Cont<'d>) -> Result<(), Error> {
        match cont {
            Cont::Show(show) => {
                let (items, bytes) = show.weight();
                self.deferred.0 = self.deferred.0.saturating_sub(items);
                self.deferred.1 = self.deferred.1.saturating_sub(bytes);
                crate::text::resume(self, *show)
            }
            Cont::Cells(cells) => crate::ops::cells(self, cells),
            Cont::Late(late) => crate::ops::late_stroke(self, *late),
            Cont::Annotations(next) => self.annotation(next),
        }
    }

    /// The annotation `next` and the continuation with the next one.
    fn annotation(&mut self, next: usize) -> Result<(), Error> {
        let list = self.memo.annotations(self.page)?;
        let past = self.pick.is_some_and(|index| next != index);
        let Some(annotation) = list.get(next).filter(|_| !past) else {
            return self.leave();
        };
        if let Some(frame) = self.frames.last_mut() {
            frame.cont = Some(Cont::Annotations(next + 1));
        }
        crate::ops::annotation(self, annotation.clone(), next)
    }

    /// An inline image `BI … ID … EI` (§8.9.7).
    fn inline_image(
        &mut self,
        content: &Arc<Content>,
        bi: usize,
        step: usize,
    ) -> Result<(), Error> {
        crate::ops::inline_image(self, content, bi, step)
    }

    /// The segment count: the path, the clip chain and the glyphs of a text clip.
    pub(crate) fn segments(&mut self) -> Result<(), Error> {
        self.segments_with(0)
    }

    /// The segment count with `extra` not yet added: all frames of the run together.
    pub(crate) fn segments_with(&mut self, extra: usize) -> Result<(), Error> {
        let Some(frame) = self.frames.last() else {
            return Ok(());
        };
        let count = self
            .below
            .saturating_add(frame.segments())
            .saturating_add(extra);
        if count > self.memo.spent.segments {
            self.memo.spent.segments = count;
        }
        if count > self.it.options.limits.segments {
            let place = frame.content.pos(frame.pos).stream.id();
            return Err(limit("page segment limit exceeded", Some(place)));
        }
        Ok(())
    }

    /// Add a clip node to the state of the top frame.
    pub(crate) fn push_clip(&mut self, clip: Clip, segments: usize) -> Result<(), Error> {
        let mut nodes = 0;
        let mut place = None;
        if let Some(frame) = self.frames.last_mut() {
            frame.state.clip = Arc::new(clip);
            frame.state.clip_segments += segments;
            frame.state.clip_nodes += 1;
            nodes = frame.nodes();
            place = Some(frame.content.pos(frame.pos).stream.id());
        }
        self.memo.feature(Feature::ClipPath);
        // A node without segments (a text clip without glyphs) does not hold the segment limit: `BT
        // 7 Tr ET` × N makes N nodes. The nodes of all frames are within the same limit, as a
        // separate count (re-check of the diff review, to N5).
        if self.below_nodes.saturating_add(nodes) > self.it.options.limits.segments {
            return Err(limit("page clip node limit exceeded", place));
        }
        self.segments()
    }

    /// The BBox rectangle as a path.
    pub(crate) fn rect_path(rect: &Rect) -> Path {
        Path {
            segments: vec![Segment::Rect(
                rect.left,
                rect.bottom,
                rect.right - rect.left,
                rect.top - rect.bottom,
            )],
        }
    }
}

/// A frame whose content gs does not execute in place: a pattern cell and a `d1` glyph are taken
/// from the cache on a repeat (`research/29` §2.6; measurement Z1 item 14, `pattern_leak`,
/// `type3_leak_d1`), a soft mask group is executed at `gs` (diff review of part 1, item 2: in gs
/// the first drawing after `gs` is visible). A marked content leak from it is a gs repair.
pub(crate) fn cached(level: Level, d1: bool) -> bool {
    matches!(level, Level::Pattern | Level::Mask) || (level == Level::Glyph && d1)
}

/// A `d1` glyph in the top frame.
pub(crate) fn frame_d1(frames: &[Frame<'_>]) -> bool {
    frames.last().is_some_and(|frame| frame.mode.d1)
}

/// The K5 note (brief S1-102, D1).
/// The message of `ifpdf-cos` for a hexadecimal string with a byte that is not a digit (R3 of
/// S1-109).
const HEX_CHARACTER: &str = "invalid character in a hexadecimal string";
const EXPONENT: &str = "number in exponent form: read as its value, as gs does";
/// The code of the gs repairs; the reader gives it only for a hexadecimal string with an invalid
/// character inside an array or a dictionary (brief S1-127, D1).
const GS_REPAIR: &str = "pdf.gs_repair";

/// The note of a dictionary whose items do not pair dropped as an operand (brief S1-137, D3).
const UNPAIRED_DROPPED: &str = "dictionary whose items do not pair: dropped, as gs does";
const HEX_READ_ON: &str = "hexadecimal string with an invalid character: no operand, read on after its bad pair, as gs does";
