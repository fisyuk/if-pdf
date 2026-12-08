//! Parts pass (brief S1-68, step 2; `design.md` §2, §3, §5): one run of the interpreter per page,
//! the receiver accumulates the executions of parts by places. Rules are counted by the distinct
//! part key 'side, colour, `visible`' through a cache; work — through `Budget`, memory — against
//! `Limits::edit_memory`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Color, ColorSpace, Flow, Lookup, Operator, Overprint, Paint, PaintKind, Pos, Scope, Sink, Span,
    StreamRef,
};
use ifpdf_model::{Category, Document, ObjId, Object, Value};

use super::color::{Colors, SideColor};
use super::{ColorTest, Family, Layers, NewColor, Rule, Side};
use crate::Error;
use crate::plan::Budget;

/// Estimate of the memory of a record beyond the key and value where it is not lower than `entry`
/// (`Vec` elements, records with a reserve; `docs/tasks/S1-76/measurements.md` §9). One per plan of
/// parts: `color.rs` and `meter.rs` take it from here.
pub(crate) const NODE: usize = 48;

/// Leaf of a `BTreeMap<K, V>` (11 places) by the allocator: `12 + 11·(K + V)`, rounded to 8. The
/// first record of a nested map costs a whole leaf. Measurement —
/// `docs/tasks/S1-76/measurements.md` §1.
pub(crate) const fn leaf<K, V>() -> usize {
    (12 + 11 * (std::mem::size_of::<K>() + std::mem::size_of::<V>())).next_multiple_of(8)
}

/// A map record by the allocator at the worst key order (brief S1-76 P3, T5): the order is set by
/// the input. A node, other than the root, holds not fewer than 5 keys after insertions; an
/// internal node — a leaf and 12 edges of 8 B. The larger of `⌈(2·leaf + 96) / 11⌉` (12th record:
/// the second leaf and the root) and `⌈(6·leaf + 96) / 30⌉` (all nodes with 5 keys). Measurement —
/// `method/leaf.rs` in three orders, `docs/tasks/S1-76/measurements.md` §9.
pub(crate) const fn entry<K, V>() -> usize {
    let leaf = leaf::<K, V>();
    let second = (2 * leaf + 96).div_ceil(11);
    let fives = (6 * leaf + 96).div_ceil(30);
    if second > fives { second } else { fives }
}

/// Space of a part as the colour conditions see it (`design.md` §3).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SpaceDesc {
    /// `None` — the family is unknown (an image without `/ColorSpace`): only an empty list of
    /// conditions passes.
    pub family: Option<Family>,
    /// A Separation name or DeviceN names.
    pub names: Vec<Vec<u8>>,
    /// A space where `OPM` can take effect (`design.md` §6): DeviceCMYK, CalCMYK, ICCBased N = 4,
    /// Indexed over them.
    pub cmyk: bool,
}

/// Part key for the rule cache.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PartKey {
    side: Side,
    /// Key of a side without rules: an execution of a place in a mask, a cell or a fill with a
    /// tiling pattern — unselected by all fields, not counted as a part (`design.md` §5).
    neutral: bool,
    visible: bool,
    space: u32,
    /// Components (bits of f32); `None` — no values (an image, shading, pattern).
    comps: Option<Box<[u32]>>,
}

/// Result of the rules by key.
#[derive(Clone, Debug)]
pub(crate) struct KeyInfo {
    pub side: Side,
    pub space: u32,
    /// Rules that selected the key, in order.
    pub rules: Box<[u16]>,
    /// Result fields: the last rule where the field is `Some`.
    pub overprint: Option<bool>,
    pub mode: Option<u8>,
    pub color: Option<NewColor>,
    /// Not taken because of `Layers::Visible`.
    pub hidden: bool,
    /// Executions with this key.
    pub count: u64,
    /// Key of a side without rules (mask, cell, fill with a tiling pattern).
    pub neutral: bool,
}

/// Holder of the resources of the stream of the place (`design.md` §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Holder {
    /// A page by number (1…): the stream is a part of its `/Contents`.
    Page(usize),
    /// A stream with its own `/Resources`: a form, an annotation appearance.
    Stream(ObjId),
    /// A calling form with own `/Resources` of a place held by the page (brief S1-73-P3,
    /// D4): nothing is written there, its names are avoided, so gs's caller chain cannot
    /// find another object under the new name.
    Caller(ObjId),
}

/// `/ExtGState` values of a shading pattern, if it sets overprint (Table 75).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PatternGs {
    pub stroke: Option<bool>,
    pub fill: Option<bool>,
    pub mode: Option<u8>,
}

/// Execution of an operation at a place: the keys of its sides (fill and stroke) and the current
/// overprint.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Record {
    /// A side with the `op` flag (fill, text fill, image, stencil, `sh`).
    pub fill: Option<u32>,
    /// A side with the `OP` flag.
    pub stroke: Option<u32>,
    /// Image object of the `Image` side (P3): an edit of its dictionary is an edit of the part.
    pub image: Option<ObjId>,
    pub op: bool,
    pub big_op: bool,
    pub mode: u8,
    /// `/ExtGState` of the shading pattern of the fill side.
    pub pattern: Option<PatternGs>,
    /// `/ExtGState` of the shading pattern of the stroke side.
    pub stroke_pattern: Option<PatternGs>,
    /// Colour of the fill side (number in `Colors::table`; P2).
    pub fill_color: Option<u32>,
    /// Colour of the stroke side.
    pub stroke_color: Option<u32>,
}

/// Reasons for the refusal of a place, found by the pass (`design.md` §6, §7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hazards {
    /// A foreign `gs` with `OP`/`op`/`OPM` inside the place.
    pub foreign_gs: bool,
    /// An unpaired `q`/`Q` inside the place.
    pub unpaired: bool,
    /// A `d0` glyph of a show sets `OP`/`op`/`OPM` itself.
    pub glyph_gs: bool,
    /// A stroke in a `d1` glyph of a show.
    pub d1_stroke: bool,
    /// The ends of the place differ in different executions.
    pub ends: bool,
    /// A fill colour operator inside the place (P2).
    pub color_fill: bool,
    /// A stroke colour operator inside the place.
    pub color_stroke: bool,
    /// A part of a `d0` fill glyph with a colour from the glyph (T15).
    pub glyph_fill: bool,
    /// A part of a `d0` stroke glyph with a colour from the glyph.
    pub glyph_stroke: bool,
}

/// Place of parts: the span of the first execution, the holders, the executions.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    /// Order of the first appearance of the place in the pass.
    pub first: usize,
    pub spans: Vec<Span>,
    /// A `q … Q` wrapper is allowed in all executions.
    pub wrap: bool,
    pub holders: BTreeSet<Holder>,
    pub records: BTreeMap<Record, u64>,
    pub hazards: Hazards,
}

/// Key of a place: the stream object and the offset of the start of the first span; `None` — a
/// painting without a span.
pub(crate) type PlaceKey = Option<(ObjId, u64)>;

/// Numbers of the report that the pass counts.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Counts {
    pub parts: u64,
    pub hidden: u64,
    pub masks: u64,
    pub cells: u64,
    pub unreached: u64,
}

/// Kind of the current painting space of an image (`design.md` §6b, T10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Eff {
    /// No space (JPX without `/ColorSpace`).
    Absent,
    Gray,
    IndexedGray,
    /// Separation or DeviceN of one name.
    One,
    /// Indexed over Separation or DeviceN of one name.
    IndexedOne,
    /// DeviceN of several names (and an Indexed base).
    Many,
    Other,
}

fn eff(space: Option<&ColorSpace>) -> Eff {
    match space {
        None => Eff::Absent,
        Some(ColorSpace::DeviceGray) => Eff::Gray,
        Some(ColorSpace::Separation { .. }) => Eff::One,
        Some(ColorSpace::DeviceN { names, .. }) if names.len() == 1 => Eff::One,
        Some(ColorSpace::DeviceN { .. }) => Eff::Many,
        Some(ColorSpace::Indexed { base, .. }) => match eff(Some(base)) {
            Eff::Gray => Eff::IndexedGray,
            Eff::One => Eff::IndexedOne,
            Eff::Many => Eff::Many,
            _ => Eff::Other,
        },
        Some(_) => Eff::Other,
    }
}

/// Painting of an image object: the key of the `Image` side, the kind of the current space, the
/// `/Default*` keys of the place dictionary, whether an object other than the one named by `Do` is
/// painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ImageUse {
    pub key: u32,
    pub eff: Eff,
    pub defaults: u8,
    pub alternate: bool,
}

/// `/Decode` of the image dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decode {
    Absent,
    /// [0 1].
    Unit,
    /// [1 0].
    Inverted,
    Other,
}

/// Dictionary of the image object: parsed at the first painting (`design.md` §6b).
#[derive(Clone, Debug)]
pub(crate) struct ImageInfo {
    /// The `/ColorSpace` key is present.
    pub has_space: bool,
    pub bits: Option<i64>,
    pub jpx: bool,
    pub decode: Decode,
    /// `/Matte` in the `/SMask` dictionary (T23).
    pub matte: bool,
    /// Number of the Separation definition: the declared space or the Indexed base.
    pub def: Option<u32>,
    /// The declared one is DeviceN (not Separation).
    pub device_n: bool,
    /// Indexed: hival and the table as in the file (`Object::Ref` of a stream or `Object::Str`).
    pub indexed: Option<(u8, Object)>,
}

/// Image XObject object; key `None` — all inline ones.
#[derive(Clone, Debug)]
pub(crate) struct ImageObj {
    pub first: usize,
    pub uses: BTreeMap<ImageUse, u64>,
    pub info: Option<ImageInfo>,
    /// Pages (numbers from 1) whose content paints the object, ascending, without repeats: they get
    /// `/LastModified` when the object is edited (decision 2 of the coordinator at the second stop
    /// of P3).
    pub pages: Vec<usize>,
    /// Form XObjects that paint the object themselves or through a nested form: they get
    /// `/LastModified` with `/PieceInfo` (the coordinator's ruling on forms, P3).
    pub forms: BTreeSet<ObjId>,
}

/// Result of the pass.
pub(crate) struct Collected {
    pub spaces: Vec<SpaceDesc>,
    pub keys: Vec<KeyInfo>,
    pub places: BTreeMap<PlaceKey, Place>,
    pub counts: Counts,
    pub colors: Colors,
    /// Image paintings by object (P3; with colour accounting).
    pub images: BTreeMap<Option<ObjId>, ImageObj>,
    /// Objects named in the `/SMask` of the painted images.
    pub smasks: BTreeSet<ObjId>,
    /// Peak of the memory estimate of the pass (`held`; S1-76 measurement).
    pub peak: usize,
    /// Memory estimate of the pass at its end.
    pub held: usize,
    /// Charged under 'streams of places' (`Colors::own`).
    pub own_held: usize,
    /// Charged through the canon of definitions (`Canon::total`): `Defs` goes to `write`, its
    /// estimate is not released on exit from `decide` (brief S1-76 P2, item 3).
    pub defs_held: usize,
}

/// Snapshot of the colour of a side.
#[derive(Clone, Debug)]
struct Snap {
    space: u32,
    comps: Option<Box<[u32]>>,
    tiling: bool,
    pattern: Option<PatternGs>,
}

/// Frame of a painting glyph: whether it is `d1`, and the shows (place, own).
type GlyphAt = (bool, Option<(Arc<ShowAt>, Arc<ShowAt>)>);

/// The Type 3 show that has the place of the glyph parts.
#[derive(Clone, Debug)]
struct ShowAt {
    spans: Vec<Span>,
    holder: Option<Holder>,
    over: Overprint,
    fill: Snap,
    /// Fill and stroke colours of the show (P2).
    fill_color: Option<SideColor>,
    stroke_color: Option<SideColor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Page,
    Form,
    Cell,
    Glyph { render: u8 },
    Mask,
    Annotation,
}

/// Operators of the frame after its last painting: a painting event comes before the event of its
/// own operator, so what is executed inside the place is seen by offsets (the span of a path
/// painting starts with the construction).
#[derive(Clone, Debug, Default)]
struct Since {
    /// `gs` with a dictionary holding `OP`/`op`/`OPM` (0), `q` (+1), `Q` (−1), a fill colour
    /// operator (2) and a stroke one (3).
    marks: Vec<(Pos, i8)>,
    /// The last operator.
    last: Option<Pos>,
}

/// What is executed inside the place `[from, …)` before the painting.
#[derive(Clone, Copy, Debug, Default)]
struct Inside {
    foreign: bool,
    foreign_gs: bool,
    unpaired: bool,
    color_fill: bool,
    color_stroke: bool,
}

impl Since {
    fn inside(&self, from: Pos) -> Inside {
        let mut inside = Inside {
            foreign: self.last.is_some_and(|last| last >= from),
            ..Inside::default()
        };
        let (mut depth, mut min) = (0i64, 0i64);
        for (pos, mark) in &self.marks {
            if *pos < from {
                continue;
            }
            match mark {
                0 => inside.foreign_gs = true,
                2 => inside.color_fill = true,
                3 => inside.color_stroke = true,
                m => {
                    depth += i64::from(*m);
                    min = min.min(depth);
                }
            }
        }
        inside.unpaired = min < 0 || depth != 0;
        inside
    }
}

#[derive(Clone, Debug)]
struct Frame {
    kind: Kind,
    /// Glyph: `Some(true)` — `d1`, `Some(false)` — `d0`.
    d1: Option<bool>,
    /// Glyph: the show that has the place (for a nested one — the outer), and the show of this
    /// glyph.
    show: Option<(Arc<ShowAt>, Arc<ShowAt>)>,
    text: bool,
    since: Since,
    /// Form XObject (`Scope::Form`): its object, if indirect.
    form: Option<ObjId>,
}

pub(crate) struct Pass<'a> {
    doc: &'a Document,
    rules: &'a [Rule],
    page: usize,
    stack: Vec<Frame>,
    pending: Option<Arc<ShowAt>>,
    space_ids: BTreeMap<SpaceDesc, u32>,
    spaces: Vec<SpaceDesc>,
    last_space: Option<(Arc<ColorSpace>, u32)>,
    key_ids: BTreeMap<PartKey, u32>,
    keys: Vec<KeyInfo>,
    places: BTreeMap<PlaceKey, Place>,
    counts: Counts,
    /// The last `ExtGState` lookup found a dictionary with `OP`/`op`/`OPM`.
    gs_sets: bool,
    /// The last `XObject` lookup: whether it is a form.
    xobject_form: Option<bool>,
    /// The `Do` event of a form was, the `enter` of the form not yet: the `Do` event comes before
    /// `enter`, and an unexecuted form (disabled `/OC`, zero `/BBox`) gives no `enter` — it is
    /// decided by the next event (`design.md` §7).
    form_pending: bool,
    /// The object named by the last `XObject` lookup (before the `/Alternates` substitution).
    named: Option<ObjId>,
    images: BTreeMap<Option<ObjId>, ImageObj>,
    smasks: BTreeSet<ObjId>,
    held: usize,
    /// Peak of `held`.
    peak: usize,
    /// Charged under 'streams of places'.
    own_held: usize,
    cap: usize,
    budget: Budget,
    error: Option<Error>,
    colors: Colors,
    /// `/Default*` keys of the page dictionary.
    page_defaults: u8,
}

/// Value with dereferencing of references (not deeper than 8).
fn resolve(doc: &Document, value: &Value) -> Option<Value> {
    let mut current = value.clone();
    for _ in 0..8 {
        match current.object() {
            Some(Object::Ref(id)) => current = doc.value(*id).ok()??,
            _ => return Some(current),
        }
    }
    None
}

/// Overprint values of an `ExtGState` dictionary (keys as in the file: `op` without `OP` is not
/// completed — the interpreter's reading does that).
fn overprint_keys(doc: &Document, value: &Value) -> Option<PatternGs> {
    let value = resolve(doc, value)?;
    let dict = value.dict()?;
    let flag = |key: &[u8]| match dict.get(key) {
        Some(Object::Bool(b)) => Some(*b),
        Some(Object::Ref(id)) => match doc.value(*id).ok()?.as_ref()?.object() {
            Some(Object::Bool(b)) => Some(*b),
            _ => None,
        },
        _ => None,
    };
    let stroke = flag(b"OP");
    let fill = flag(b"op");
    let mode = match dict.get(b"OPM") {
        Some(Object::Int(m)) => u8::try_from(*m).ok(),
        _ => None,
    };
    let present =
        dict.get(b"OP").is_some() || dict.get(b"op").is_some() || dict.get(b"OPM").is_some();
    present.then_some(PatternGs { stroke, fill, mode })
}

/// Family and features of the space.
pub(crate) fn describe(space: &ColorSpace) -> SpaceDesc {
    let (family, names) = match space {
        ColorSpace::DeviceGray => (Family::DeviceGray, Vec::new()),
        ColorSpace::DeviceRGB => (Family::DeviceRgb, Vec::new()),
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => (Family::DeviceCmyk, Vec::new()),
        ColorSpace::CalGray(_) => (Family::CalGray, Vec::new()),
        ColorSpace::CalRGB(_) => (Family::CalRgb, Vec::new()),
        ColorSpace::Lab(_) => (Family::Lab, Vec::new()),
        ColorSpace::IccBased { .. } => (Family::IccBased, Vec::new()),
        ColorSpace::Indexed { .. } => (Family::Indexed, Vec::new()),
        ColorSpace::Pattern { .. } => (Family::Pattern, Vec::new()),
        ColorSpace::Separation { name, .. } => (Family::Separation, vec![name.as_bytes().to_vec()]),
        ColorSpace::DeviceN { names, .. } => (
            Family::DeviceN,
            names.iter().map(|n| n.as_bytes().to_vec()).collect(),
        ),
    };
    SpaceDesc {
        family: Some(family),
        names,
        cmyk: cmyk(space),
    }
}

fn cmyk(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => true,
        ColorSpace::IccBased { n, .. } => *n == 4,
        ColorSpace::Indexed { base, .. } => cmyk(base),
        _ => false,
    }
}

fn within(v: f32, [lo, hi]: [f32; 2]) -> bool {
    lo <= v && v <= hi
}

/// Colour condition on the space and components (`design.md` §3).
fn test(test: &ColorTest, space: &SpaceDesc, comps: Option<&[f32]>) -> bool {
    match test {
        ColorTest::Family(f) => space.family == Some(*f),
        ColorTest::Components { family, ranges } => {
            space.family == Some(*family)
                && !matches!(family, Family::Indexed | Family::Pattern)
                && comps.is_some_and(|c| {
                    c.len() == ranges.len() && c.iter().zip(ranges).all(|(v, r)| within(*v, *r))
                })
        }
        ColorTest::Colorant { name, range, alone } => {
            if !matches!(space.family, Some(Family::Separation | Family::DeviceN)) {
                return false;
            }
            let Some(index) = space.names.iter().position(|n| n == name.as_bytes()) else {
                return false;
            };
            match comps {
                Some(c) => {
                    if c.len() != space.names.len() {
                        return false;
                    }
                    let tone = range.is_none_or(|r| c.get(index).is_some_and(|v| within(*v, r)));
                    let only =
                        !*alone || c.iter().enumerate().all(|(i, v)| i == index || *v == 0.0);
                    tone && only
                }
                None => range.is_none() && (!*alone || space.names.len() == 1),
            }
        }
    }
}

impl<'a> Pass<'a> {
    pub(crate) fn new(doc: &'a Document, rules: &'a [Rule], cap: usize) -> Pass<'a> {
        Pass {
            doc,
            rules,
            page: 0,
            stack: Vec::new(),
            pending: None,
            space_ids: BTreeMap::new(),
            spaces: Vec::new(),
            last_space: None,
            key_ids: BTreeMap::new(),
            keys: Vec::new(),
            places: BTreeMap::new(),
            counts: Counts::default(),
            gs_sets: false,
            xobject_form: None,
            form_pending: false,
            named: None,
            images: BTreeMap::new(),
            smasks: BTreeSet::new(),
            held: 0,
            peak: 0,
            own_held: 0,
            cap,
            budget: Budget::default(),
            error: None,
            colors: Colors::new(rules.iter().any(|r| r.change.color.is_some())),
            page_defaults: 0,
        }
    }

    /// Run of all pages.
    pub(crate) fn run(mut self) -> Result<Collected, Error> {
        let interpreter =
            ifpdf_content::Interpreter::new(self.doc, ifpdf_content::Options::default())
                .map_err(Error::from)?
                .value;
        for number in 1..=self.doc.page_count() {
            self.page = number;
            // Frames left from an interrupted run: their marks are from the estimate (a guard).
            let marks: usize = self.stack.iter().map(|f| f.since.marks.len()).sum();
            self.held = self.held.saturating_sub(NODE * marks);
            self.stack.clear();
            self.pending = None;
            let freed = self.colors.page();
            self.held = self.held.saturating_sub(freed);
            if let Some(page) = self.doc.page(number).transpose()? {
                if self.colors.on {
                    self.page_defaults = Colors::defaults(&[page.resources()]);
                }
                interpreter.run(&page, &mut self).map_err(Error::from)?;
            }
            self.settle_form();
            if let Some(error) = self.error.take() {
                return Err(error);
            }
        }
        let defs_held = self.colors.defs.held();
        Ok(Collected {
            spaces: self.spaces,
            keys: self.keys,
            places: self.places,
            counts: self.counts,
            colors: self.colors,
            images: self.images,
            smasks: self.smasks,
            peak: self.peak,
            held: self.held,
            own_held: self.own_held,
            defs_held,
        })
    }

    fn charge(&mut self, bytes: usize, what: &str) -> Result<(), Error> {
        self.held = self.held.saturating_add(bytes);
        self.peak = self.peak.max(self.held);
        if self.held > self.cap {
            return Err(Error::new(
                "pdf.limit",
                format!(
                    "parts edit: the pass memory estimate of {} bytes exceeds the Limits::edit_memory limit ({} bytes); exhausted: {what} ({} places, {} keys)",
                    self.held,
                    self.cap,
                    self.places.len(),
                    self.keys.len()
                ),
            ));
        }
        Ok(())
    }

    /// Growth of `Colors::own` — into the estimate (brief S1-76 P1, item 3).
    fn take_own(&mut self) -> Result<(), Error> {
        let grown = self.colors.take_own();
        if grown == 0 {
            return Ok(());
        }
        self.own_held += grown;
        self.charge(grown, "streams of places")
    }

    fn space_id(&mut self, space: &Arc<ColorSpace>) -> Result<u32, Error> {
        if let Some((last, id)) = &self.last_space
            && Arc::ptr_eq(last, space)
        {
            return Ok(*id);
        }
        let id = self.intern(describe(space))?;
        self.last_space = Some((space.clone(), id));
        Ok(id)
    }

    fn intern(&mut self, desc: SpaceDesc) -> Result<u32, Error> {
        if let Some(id) = self.space_ids.get(&desc) {
            return Ok(*id);
        }
        let bytes = 2 * (NODE + 64) + desc.names.iter().map(|n| n.len() + 24).sum::<usize>() * 2;
        self.charge(bytes, "spaces of parts")?;
        let id = self.spaces.len() as u32;
        self.spaces.push(desc.clone());
        self.space_ids.insert(desc, id);
        Ok(id)
    }

    fn snap(&mut self, color: &Color<'_>) -> Result<Snap, Error> {
        let space = self.space_id(&color.space)?;
        let (tiling, pattern) = match &color.pattern {
            Some(pattern) if pattern.tiling => (true, None),
            Some(pattern) => (
                false,
                pattern
                    .pattern
                    .key(b"ExtGState")
                    .and_then(|gs| overprint_keys(self.doc, &gs)),
            ),
            None => (false, None),
        };
        let comps = match &*color.space {
            ColorSpace::Pattern { .. } => None,
            _ => Some(
                color
                    .components
                    .iter()
                    .map(|v| (*v as f32).to_bits())
                    .collect::<Box<[u32]>>(),
            ),
        };
        Ok(Snap {
            space,
            comps,
            tiling,
            pattern,
        })
    }

    fn snap_space(&mut self, space: Option<&ColorSpace>) -> Result<Snap, Error> {
        let desc = match space {
            Some(space) => describe(space),
            None => SpaceDesc {
                family: None,
                names: Vec::new(),
                cmyk: false,
            },
        };
        Ok(Snap {
            space: self.intern(desc)?,
            comps: None,
            tiling: false,
            pattern: None,
        })
    }

    /// Part key: a new one — the rules by it, work through `Budget`. `neutral` — the key of a side
    /// without rules (mask, cell, fill with a tiling pattern): rules are not counted.
    fn key(&mut self, side: Side, visible: bool, snap: &Snap, neutral: bool) -> Result<u32, Error> {
        let key = PartKey {
            side,
            neutral,
            visible,
            space: snap.space,
            comps: snap.comps.clone(),
        };
        if let Some(id) = self.key_ids.get(&key) {
            let id = *id;
            if let Some(info) = self.keys.get_mut(id as usize) {
                info.count += 1;
            }
            return Ok(id);
        }
        if !neutral {
            self.budget.spend(self.rules.len().max(1))?;
        }
        let comps: Option<Vec<f32>> = snap
            .comps
            .as_ref()
            .map(|c| c.iter().map(|b| f32::from_bits(*b)).collect());
        let space = self
            .spaces
            .get(snap.space as usize)
            .cloned()
            .unwrap_or(SpaceDesc {
                family: None,
                names: Vec::new(),
                cmyk: false,
            });
        let mut rules = Vec::new();
        let mut overprint = None;
        let mut mode = None;
        let mut new_color: Option<NewColor> = None;
        let mut layered = false;
        for (index, rule) in self.rules.iter().enumerate() {
            let select = &rule.select;
            if neutral || !select.sides.contains(&side) {
                continue;
            }
            let color = select.colors.is_empty()
                || select
                    .colors
                    .iter()
                    .any(|t| test(t, &space, comps.as_deref()));
            if !color {
                continue;
            }
            if !visible && select.layers == Layers::Visible {
                layered = true;
                continue;
            }
            rules.push(index as u16);
            overprint = rule.change.overprint.or(overprint);
            mode = rule.change.mode.or(mode);
            if let Some(new) = &rule.change.color {
                new_color = Some(new.clone());
            }
        }
        let bytes = 2 * NODE
            + std::mem::size_of::<PartKey>()
            + std::mem::size_of::<KeyInfo>()
            + snap.comps.as_ref().map_or(0, |c| 8 * c.len())
            + 2 * rules.len()
            + new_color.as_ref().map_or(0, |_| 64);
        self.charge(bytes, "keys of parts")?;
        let id = self.keys.len() as u32;
        self.keys.push(KeyInfo {
            side,
            space: snap.space,
            hidden: layered && rules.is_empty(),
            rules: rules.into_boxed_slice(),
            overprint,
            mode,
            color: new_color,
            count: 1,
            neutral,
        });
        self.key_ids.insert(key, id);
        Ok(id)
    }

    fn holder(&self, span: &Span) -> Holder {
        match span.from.stream {
            StreamRef::Contents { .. } => Holder::Page(self.page),
            StreamRef::Object(id) if self.page_holds(id) => Holder::Page(self.page),
            StreamRef::Object(id) => Holder::Stream(id),
        }
    }

    /// A form XObject stream without its own `/Resources` (a form reached by `Do` at any
    /// depth, an annotation appearance, a soft-mask group form) takes its names from the page
    /// of the run (ISO 32000-2 §7.8.3; brief S1-73-P3, D4): a new name goes into that page's
    /// `/Resources` and the form dictionary is not changed. Tiling pattern cells (table 74
    /// requires their `/Resources`) and Type 3 glyphs keep their holder.
    ///
    /// Only the `Kind::Form` alternative is reached by an edited paint: an annotation
    /// appearance's paints sit in the `Kind::Form` frame of its stream. The `Kind::Annotation`
    /// and `Kind::Mask` alternatives and the `/PatternType` check are defensive and untested:
    /// paints in soft-mask groups and pattern cells are never edited (S1-68 `design.md` §5, T7).
    fn page_holds(&self, id: ObjId) -> bool {
        let form = self
            .stack
            .last()
            .is_some_and(|f| matches!(f.kind, Kind::Form | Kind::Annotation | Kind::Mask));
        if !form {
            return false;
        }
        let Ok(Some(value)) = self.doc.value(id) else {
            return false;
        };
        value.dict().is_some_and(|dict| {
            dict.get(b"PatternType").is_none()
                && !matches!(
                    dict.get(b"Resources"),
                    Some(Object::Ref(_) | Object::Dict(_))
                )
        })
    }

    /// The nearest glyph frame: its `d1` and show.
    fn glyph(&self) -> Option<&Frame> {
        self.stack
            .iter()
            .rev()
            .find(|frame| matches!(frame.kind, Kind::Glyph { .. }))
    }

    fn paint_inner(&mut self, paint: &Paint<'_>) -> Result<(), Error> {
        // Paintings in a soft mask group and in a cell of a tiling pattern are not parts (`masks`,
        // `cells`), but their places are unselected executions (`design.md` §5, T7).
        let neutral = if self.stack.iter().any(|f| f.kind == Kind::Mask) {
            self.counts.masks += 1;
            true
        } else if self.stack.iter().any(|f| f.kind == Kind::Cell) {
            self.counts.cells += 1;
            true
        } else {
            false
        };
        let glyph_hidden = self
            .stack
            .iter()
            .any(|f| f.kind == (Kind::Glyph { render: 3 }));
        let state = paint.state;
        if let PaintKind::Text { font, .. } = &paint.kind
            && font.type3.is_some()
        {
            // A Type 3 show is not counted as a part itself: its span and state are the place and
            // colour of the glyph paintings that follow (the entry into a glyph is after this
            // event, the event of the show operator after the glyph).
            if glyph_hidden {
                return Ok(());
            }
            if !paint.visible {
                if !neutral {
                    self.counts.unreached += 1;
                }
                return Ok(());
            }
            let fill = self.snap(&state.fill)?;
            let spans = paint.spans.to_vec();
            let holder = spans.first().map(|s| self.holder(s));
            let (fill_color, stroke_color) = match self.colors.on {
                true => {
                    let stream = spans.first().map(|s| s.from.stream);
                    (
                        Some(self.side_color(&state.fill, false, paint, stream)),
                        Some(self.side_color(&state.stroke, true, paint, stream)),
                    )
                }
                false => (None, None),
            };
            self.take_own()?;
            self.pending = Some(Arc::new(ShowAt {
                spans,
                holder,
                over: state.overprint,
                fill,
                fill_color,
                stroke_color,
            }));
            return Ok(());
        }
        // Sides of the painting.
        let glyph = self.glyph().map(|f| (f.d1 == Some(true), f.show.clone()));
        let mut d1_stroke = false;
        let mut sides: Vec<(Side, Snap)> = Vec::with_capacity(2);
        match (&paint.kind, &glyph) {
            (_, Some((true, Some((_, own))))) => {
                d1_stroke = matches!(paint.kind, PaintKind::Path { stroke: true, .. });
                sides.push((Side::TextFill, own.fill.clone()));
            }
            (PaintKind::Path { fill, stroke, .. }, _) => {
                let in_glyph = glyph.is_some();
                if fill.is_some() {
                    let side = if in_glyph {
                        Side::TextFill
                    } else {
                        Side::PathFill
                    };
                    sides.push((side, self.snap(&state.fill)?));
                }
                if *stroke {
                    let side = if in_glyph {
                        Side::TextStroke
                    } else {
                        Side::PathStroke
                    };
                    sides.push((side, self.snap(&state.stroke)?));
                }
            }
            (PaintKind::Text { .. }, _) => {
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    sides.push((Side::TextFill, self.snap(&state.fill)?));
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    sides.push((Side::TextStroke, self.snap(&state.stroke)?));
                }
            }
            (PaintKind::Image(image), _) if image.masks.stencil => {
                sides.push((Side::Stencil, self.snap(&state.fill)?));
            }
            (PaintKind::Image(image), _) => {
                let snap = self.snap_space(image.space.as_deref())?;
                sides.push((Side::Image, snap));
            }
            (PaintKind::Shading { space, .. }, _) => {
                let snap = self.snap_space(Some(space))?;
                sides.push((Side::Shading, snap));
            }
        }
        // Glyph paintings at `Tr` 3 paint nothing: they are not written at all.
        if glyph_hidden {
            if !neutral {
                self.counts.hidden += sides.len() as u64;
            }
            return Ok(());
        }
        // A fill with a tiling pattern is not a part (T7), but its place is an unselected
        // execution.
        let tiled = sides.iter().filter(|(_, snap)| snap.tiling).count();
        if !neutral {
            self.counts.cells += tiled as u64;
            self.counts.parts += (sides.len() - tiled) as u64;
        }
        let mut record = Record {
            fill: None,
            stroke: None,
            image: None,
            op: state.overprint.fill,
            big_op: state.overprint.stroke,
            mode: state.overprint.mode,
            pattern: None,
            stroke_pattern: None,
            fill_color: None,
            stroke_color: None,
        };
        let mut glyph_color = (false, false);
        for (side, snap) in &sides {
            let id = self.key(*side, paint.visible, snap, neutral || snap.tiling)?;
            let color = match self.colors.on && !matches!(side, Side::Image | Side::Shading) {
                true => {
                    let (color, from_glyph) = self.part_color(*side, paint, &glyph);
                    self.take_own()?;
                    if from_glyph {
                        match side.stroke() {
                            true => glyph_color.1 = true,
                            false => glyph_color.0 = true,
                        }
                    }
                    let (cid, grow) = self.colors.intern(color);
                    self.charge(grow, "colours of parts")?;
                    Some(cid)
                }
                false => None,
            };
            if side.stroke() {
                record.stroke = Some(id);
                record.stroke_pattern = snap.pattern;
                record.stroke_color = color;
            } else {
                record.fill = Some(id);
                record.pattern = snap.pattern;
                record.fill_color = color;
            }
        }
        // Image XObject: painting by object (P3).
        if let (PaintKind::Image(image), Some(key), true) =
            (&paint.kind, record.fill, self.colors.on)
            && !image.masks.stencil
            && self
                .keys
                .get(key as usize)
                .is_some_and(|k| k.side == Side::Image)
        {
            record.image = self.image_use(image, key, paint)?;
            self.take_own()?;
        }
        // Place.
        let (spans, holder, wrap, hazards) = match &glyph {
            Some((_, Some((outer, _)))) => {
                record.op = outer.over.fill;
                record.big_op = outer.over.stroke;
                record.mode = outer.over.mode;
                let hazards = Hazards {
                    d1_stroke,
                    glyph_fill: glyph_color.0,
                    glyph_stroke: glyph_color.1,
                    ..Hazards::default()
                };
                (outer.spans.clone(), outer.holder, false, hazards)
            }
            _ => {
                let spans = paint.spans.to_vec();
                let (text, inside) = match (self.stack.last(), spans.first()) {
                    (Some(top), Some(first)) => (top.text, top.since.inside(first.from)),
                    (Some(top), None) => (top.text, Inside::default()),
                    _ => (false, Inside::default()),
                };
                let same_part = match (spans.first(), spans.last()) {
                    (Some(first), Some(last)) => first.from.stream == last.to.stream,
                    _ => false,
                };
                let wrap = !text
                    && same_part
                    && !inside.foreign
                    && match &paint.kind {
                        PaintKind::Path { clip, .. } => clip.is_none(),
                        PaintKind::Image(_) | PaintKind::Shading { .. } => true,
                        PaintKind::Text { .. } => false,
                    };
                let hazards = Hazards {
                    foreign_gs: inside.foreign_gs,
                    unpaired: inside.unpaired,
                    color_fill: inside.color_fill,
                    color_stroke: inside.color_stroke,
                    ..Hazards::default()
                };
                let holder = spans.first().map(|s| self.holder(s));
                (spans, holder, wrap, hazards)
            }
        };
        self.place(spans, holder, wrap, hazards, record)
    }

    /// Painting of an image by object (`design.md` §5, §6b): yields the painting object.
    fn image_use(
        &mut self,
        image: &ifpdf_content::Image,
        key: u32,
        paint: &Paint<'_>,
    ) -> Result<Option<ObjId>, Error> {
        let drawn = match &image.dict {
            ifpdf_content::Src::Value(value) if image.data.is_none() => value.id(),
            _ => None,
        };
        let stream = paint.spans.first().map(|s| s.from.stream);
        let own = match stream {
            Some(StreamRef::Object(id)) => self.colors.own(self.doc, Some(id)),
            _ => true,
        };
        let mut defaults = Colors::defaults(&[paint.resources]);
        if !own {
            defaults |= self.page_defaults;
        }
        let named = self.named.take();
        let used = ImageUse {
            key,
            eff: eff(image.space.as_deref()),
            defaults,
            alternate: drawn.is_some() && named.is_some() && named != drawn,
        };
        if !self.images.contains_key(&drawn) {
            let info = match (&image.dict, drawn) {
                (ifpdf_content::Src::Value(value), Some(_)) => Some(self.image_info(image, value)?),
                _ => None,
            };
            // A record of a map growing by ascending key — by the allocator (brief S1-76 P2, item
            // 5; ruling of 2026-12-06).
            self.charge(entry::<Option<ObjId>, ImageObj>(), "images")?;
            let first = self.images.len();
            self.images.insert(
                drawn,
                ImageObj {
                    first,
                    uses: BTreeMap::new(),
                    info,
                    pages: Vec::new(),
                    forms: BTreeSet::new(),
                },
            );
        }
        let mut grow = 0;
        let page = self.page;
        if let Some(obj) = self.images.get_mut(&drawn) {
            match obj.uses.get_mut(&used) {
                Some(count) => *count += 1,
                None => {
                    // The first record of a nested map is a whole leaf (brief S1-76 P2, item 5).
                    grow = match obj.uses.is_empty() {
                        true => leaf::<ImageUse, u64>(),
                        false => NODE + std::mem::size_of::<ImageUse>() + 8,
                    };
                    obj.uses.insert(used, 1);
                }
            }
            // Pages come ascending: a repeat is only consecutive.
            if obj.pages.last() != Some(&page) {
                // The first `push` — capacity 4 (brief S1-76 P2, item 5).
                grow += match obj.pages.is_empty() {
                    true => 4 * std::mem::size_of::<usize>(),
                    false => std::mem::size_of::<usize>(),
                };
                obj.pages.push(page);
            }
            for form in self.stack.iter().filter_map(|f| f.form) {
                // The first record of a nested set is a whole leaf (brief S1-76 P3, item 1).
                let first = obj.forms.is_empty();
                if obj.forms.insert(form) {
                    grow += match first {
                        true => leaf::<ObjId, ()>(),
                        false => NODE + std::mem::size_of::<ObjId>(),
                    };
                }
            }
        }
        if grow > 0 {
            self.charge(grow, "drawings of images")?;
        }
        Ok(drawn)
    }

    /// Parsing of the dictionary of an image object.
    fn image_info(
        &mut self,
        image: &ifpdf_content::Image,
        value: &Value,
    ) -> Result<ImageInfo, Error> {
        let doc = self.doc;
        let space = value.key(b"ColorSpace");
        let decode = match value.key(b"Decode").and_then(|d| resolve(doc, &d)) {
            None => Decode::Absent,
            Some(d) => {
                let number = |o: &Object| match o {
                    Object::Int(i) => Some(*i as f64),
                    Object::Real(r) => Some(r.value()),
                    _ => None,
                };
                match d.object() {
                    Some(Object::Array(items)) => match items.as_slice() {
                        [a, b] => match (number(a), number(b)) {
                            (Some(a), Some(b)) if a == 0.0 && b == 1.0 => Decode::Unit,
                            (Some(a), Some(b)) if a == 1.0 && b == 0.0 => Decode::Inverted,
                            _ => Decode::Other,
                        },
                        _ => Decode::Other,
                    },
                    _ => Decode::Other,
                }
            }
        };
        let smask = value.key(b"SMask");
        if let Some(Object::Ref(id)) = smask.as_ref().and_then(|v| v.object())
            && self.smasks.insert(*id)
        {
            self.charge(NODE + 8, "image masks")?;
        }
        let matte = smask
            .and_then(|m| resolve(doc, &m))
            .is_some_and(|m| m.dict().is_some_and(|d| d.get(b"Matte").is_some()));
        let mut info = ImageInfo {
            has_space: space.is_some(),
            bits: image.bits,
            jpx: image.filters.iter().any(|f| f.as_bytes() == b"JPXDecode"),
            decode,
            matte,
            def: None,
            device_n: false,
            indexed: None,
        };
        let Some(space) = space.and_then(|s| resolve(doc, &s)) else {
            return Ok(info);
        };
        let family = |v: &Value| match v.object() {
            Some(Object::Array(items)) => {
                items.first().and_then(Object::as_name).map(<[u8]>::to_vec)
            }
            _ => None,
        };
        let mut base = space.clone();
        if family(&space).as_deref() == Some(b"Indexed".as_slice()) {
            let hival = space
                .item(2)
                .and_then(|h| resolve(doc, &h))
                .and_then(|h| h.object().and_then(Object::as_int))
                .and_then(|h| u8::try_from(h).ok());
            let table = match space.item(3).as_ref().and_then(|t| t.object()) {
                Some(Object::Ref(id)) => match doc.value(*id)? {
                    Some(t) if t.stream().is_some() => Some(Object::Ref(*id)),
                    Some(t) => match t.object() {
                        Some(Object::Str(bytes)) => Some(Object::Str(bytes.clone())),
                        _ => None,
                    },
                    None => None,
                },
                Some(Object::Str(bytes)) => Some(Object::Str(bytes.clone())),
                _ => None,
            };
            if let (Some(hival), Some(table)) = (hival, table) {
                self.charge(
                    match &table {
                        Object::Str(b) => b.len() + NODE,
                        _ => NODE,
                    },
                    "image tables",
                )?;
                info.indexed = Some((hival, table));
            }
            match space.item(1).and_then(|b| resolve(doc, &b)) {
                Some(b) => base = b,
                None => return Ok(info),
            }
        }
        match family(&base).as_deref() {
            Some(b"Separation") => {
                let room = self.cap.saturating_sub(self.held);
                let (def, grown) = self.colors.image_def(doc, &base, room)?;
                self.charge(grown, "image definitions")?;
                info.def = def;
            }
            Some(b"DeviceN") | Some(b"NChannel") => info.device_n = true,
            _ => {}
        }
        Ok(info)
    }

    /// Colour of the painting side outside a glyph or Type 3 show: the place dictionary —
    /// `Paint::resources`; for a stream without its own `/Resources` — also the page keys (§7.8.3).
    fn side_color(
        &mut self,
        color: &Color<'_>,
        stroke: bool,
        paint: &Paint<'_>,
        stream: Option<StreamRef>,
    ) -> SideColor {
        let id = match stream {
            Some(StreamRef::Object(id)) => Some(id),
            _ => None,
        };
        let own = self.colors.own(self.doc, id);
        let mut defaults = Colors::defaults(&[paint.resources]);
        if !own {
            defaults |= self.page_defaults;
        }
        self.colors
            .side(self.doc, color, stroke, paint.resources, defaults, own)
    }

    /// Colour of the side of a part: for a Type 3 glyph — the colour of the show with the
    /// `/Default*` keys of the font dictionary; `true` — a part of a `d0` glyph with a colour from
    /// the glyph (T15).
    fn part_color(
        &mut self,
        side: Side,
        paint: &Paint<'_>,
        glyph: &Option<GlyphAt>,
    ) -> (SideColor, bool) {
        let stroke = side.stroke();
        let own_color = |show: &ShowAt| match stroke {
            true => show.stroke_color.clone(),
            false => show.fill_color.clone(),
        };
        match glyph {
            Some((d1, Some((outer, own)))) => {
                let Some(mut color) = own_color(own) else {
                    return (self.plain_color(side, paint), false);
                };
                // A nested show: the place is the outer show (`design.md` §3), the colour of the
                // outer show with its place dictionary; a colour from the outer glyph is a colour
                // from the glyph.
                let outer_color = match Arc::ptr_eq(outer, own) {
                    true => None,
                    false => own_color(outer),
                };
                let nested = !Arc::ptr_eq(outer, own)
                    && outer_color.as_ref().map(|c| c.set_by) != Some(color.set_by);
                if let (false, Some(outer_color)) = (nested, outer_color) {
                    color = outer_color;
                }
                let font = Colors::defaults(&[paint.resources]);
                color.defaults |= font;
                let state = match stroke {
                    true => &paint.state.stroke,
                    false => &paint.state.fill,
                };
                let by = state
                    .set_by
                    .as_ref()
                    .map(|s| (s.from.stream.id(), s.from.offset));
                // `d1` — the colour of the show; a nested show with a colour from the outer glyph
                // is also a colour from the glyph for the place of the outer show.
                let from_glyph = match d1 {
                    true => nested,
                    false => by != color.set_by || nested,
                };
                (color, from_glyph)
            }
            _ => (self.plain_color(side, paint), false),
        }
    }

    fn plain_color(&mut self, side: Side, paint: &Paint<'_>) -> SideColor {
        let stroke = side.stroke();
        let color = match stroke {
            true => &paint.state.stroke,
            false => &paint.state.fill,
        };
        let stream = paint.spans.first().map(|s| s.from.stream);
        self.side_color(color, stroke, paint, stream)
    }

    fn place(
        &mut self,
        spans: Vec<Span>,
        holder: Option<Holder>,
        wrap: bool,
        hazards: Hazards,
        record: Record,
    ) -> Result<(), Error> {
        let key: PlaceKey = spans.first().map(|s| (s.from.stream.id(), s.from.offset));
        let ends = |spans: &[Span]| spans.last().map(|s| (s.to.stream.id(), s.to.offset));
        let callers: Vec<Holder> = match (holder, spans.first().map(|s| s.from.stream)) {
            (Some(Holder::Page(_)), Some(StreamRef::Object(id))) => self
                .stack
                .iter()
                .filter_map(|f| f.form)
                .filter(|form| *form != id)
                .map(Holder::Caller)
                .collect(),
            _ => Vec::new(),
        };
        if !self.places.contains_key(&key) {
            // A record — by the allocator (S1-76 P2, ruling of 2026-12-06).
            let bytes = entry::<PlaceKey, Place>() + spans.len() * std::mem::size_of::<Span>();
            self.charge(bytes, "places of parts")?;
            let first = self.places.len();
            self.places.insert(
                key,
                Place {
                    first,
                    spans: spans.clone(),
                    wrap,
                    holders: BTreeSet::new(),
                    records: BTreeMap::new(),
                    hazards: Hazards::default(),
                },
            );
        }
        let mut grow = 0;
        if let Some(place) = self.places.get_mut(&key) {
            place.wrap &= wrap;
            place.hazards.foreign_gs |= hazards.foreign_gs;
            place.hazards.unpaired |= hazards.unpaired;
            place.hazards.d1_stroke |= hazards.d1_stroke;
            place.hazards.color_fill |= hazards.color_fill;
            place.hazards.color_stroke |= hazards.color_stroke;
            place.hazards.glyph_fill |= hazards.glyph_fill;
            place.hazards.glyph_stroke |= hazards.glyph_stroke;
            if ends(&place.spans) != ends(&spans) {
                place.hazards.ends = true;
            }
            for holder in holder.into_iter().chain(callers) {
                let first = place.holders.is_empty();
                if place.holders.insert(holder) {
                    grow += match first {
                        true => leaf::<Holder, ()>(),
                        false => NODE + std::mem::size_of::<Holder>(),
                    };
                }
            }
            match place.records.get_mut(&record) {
                Some(count) => *count += 1,
                None => {
                    grow += match place.records.is_empty() {
                        true => leaf::<Record, u64>(),
                        // The order of executions is set by the input (brief S1-76 P3, T5).
                        false => entry::<Record, u64>(),
                    };
                    place.records.insert(record, 1);
                }
            }
        }
        if grow > 0 {
            self.charge(grow, "executions of parts")?;
        }
        Ok(())
    }

    /// A `d0` glyph of a show sets overprint itself: a mark at the place of the show.
    fn glyph_sets(&mut self) {
        let Some(frame) = self.glyph() else {
            return;
        };
        if frame.d1 == Some(true) {
            return;
        }
        let Some((outer, _)) = &frame.show else {
            return;
        };
        let key: PlaceKey = outer
            .spans
            .first()
            .map(|s| (s.from.stream.id(), s.from.offset));
        let spans = outer.spans.clone();
        let holder = outer.holder;
        match self.places.get_mut(&key) {
            Some(place) => place.hazards.glyph_gs = true,
            None => {
                // The place will appear with the first part of the glyph; the mark — beforehand.
                // The charge — as for a new place in `place` (brief S1-76 P3, item 1): the record,
                // the copy of the spans and the leaf of holders.
                let bytes = entry::<PlaceKey, Place>()
                    + spans.len() * std::mem::size_of::<Span>()
                    + holder.map_or(0, |_| leaf::<Holder, ()>());
                if let Err(error) = self.charge(bytes, "places of parts") {
                    self.error.get_or_insert(error);
                    return;
                }
                let first = self.places.len();
                self.places.insert(
                    key,
                    Place {
                        first,
                        spans,
                        wrap: false,
                        holders: holder.into_iter().collect(),
                        records: BTreeMap::new(),
                        hazards: Hazards {
                            glyph_gs: true,
                            ..Hazards::default()
                        },
                    },
                );
            }
        }
    }

    fn fail(&mut self, error: Error) -> Flow {
        self.error.get_or_insert(error);
        Flow::Stop
    }

    /// An event after the `Do` of a form that is not its `enter`: the form is not executed
    /// (`unreached`).
    fn settle_form(&mut self) {
        if std::mem::take(&mut self.form_pending) {
            self.counts.unreached += 1;
        }
    }
}

impl Sink for Pass<'_> {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.settle_form();
        let gs_sets = std::mem::take(&mut self.gs_sets);
        let xobject_form = self.xobject_form.take();
        if op.name == b"gs" && gs_sets {
            self.glyph_sets();
        }
        let mut grow = 0;
        if let Some(top) = self.stack.last_mut() {
            match op.name {
                b"d0" => top.d1 = Some(false),
                b"d1" => top.d1 = Some(true),
                b"BT" => top.text = true,
                b"ET" => top.text = false,
                _ => {}
            }
            let mark = match op.name {
                b"gs" if gs_sets => Some(0),
                b"q" => Some(1),
                b"Q" => Some(-1),
                b"g" | b"rg" | b"k" | b"cs" | b"sc" | b"scn" if self.colors.on => Some(2),
                b"G" | b"RG" | b"K" | b"CS" | b"SC" | b"SCN" if self.colors.on => Some(3),
                _ => None,
            };
            if let Some(mark) = mark {
                top.since.marks.push((op.span.from, mark));
                grow = NODE;
            }
            // Path construction and clipping are themselves parts of the place.
            if !matches!(
                op.name,
                b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*"
            ) {
                top.since.last = Some(op.span.from);
            }
        }
        if op.name == b"Do" && xobject_form == Some(true) {
            self.form_pending = true;
        }
        if self.colors.on {
            let room = self.cap.saturating_sub(self.held);
            match self.colors.operator(self.doc, op, room) {
                Ok(bytes) => grow += bytes,
                Err(error) => return self.fail(error),
            }
        }
        if grow > 0
            && let Err(error) = self.charge(grow, "operators between drawings")
        {
            return self.fail(error);
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.settle_form();
        let result = self.paint_inner(paint);
        // Operators before a painting inside the places of the frame are no longer needed.
        if let Some(top) = self.stack.last_mut() {
            let since = std::mem::take(&mut top.since);
            self.held = self.held.saturating_sub(NODE * since.marks.len());
        }
        match result {
            Ok(()) => Flow::Continue,
            Err(error) => self.fail(error),
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let (kind, show) = match scope {
            Scope::Page { .. } => (Kind::Page, None),
            Scope::Form { .. } => (Kind::Form, None),
            Scope::Pattern { .. } => (Kind::Cell, None),
            Scope::SoftMask { .. } => (Kind::Mask, None),
            Scope::Annotation { .. } => (Kind::Annotation, None),
            Scope::Glyph { render, .. } => {
                let own = self.pending.take();
                let outer = self
                    .glyph()
                    .and_then(|f| f.show.as_ref().map(|(outer, _)| outer.clone()));
                let show = own.map(|own| (outer.unwrap_or_else(|| own.clone()), own));
                (Kind::Glyph { render: *render }, show)
            }
        };
        match kind {
            Kind::Form => self.form_pending = false,
            _ => self.settle_form(),
        }
        let form = match scope {
            Scope::Form { form, .. } => form.id(),
            _ => None,
        };
        self.stack.push(Frame {
            kind,
            d1: None,
            show,
            text: false,
            since: Since::default(),
            form,
        });
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.settle_form();
        // Marks of a frame left after the last painting go with it (brief S1-76 P1, item 2).
        if let Some(frame) = self.stack.pop() {
            self.held = self.held.saturating_sub(NODE * frame.since.marks.len());
        }
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        if self.colors.on {
            let room = self.cap.saturating_sub(self.held);
            let grown = self.colors.lookup(self.doc, lookup, room);
            match grown.and_then(|bytes| self.charge(bytes, "colour definitions and lookups")) {
                Ok(()) => {}
                Err(error) => {
                    self.error.get_or_insert(error);
                }
            }
        }
        match (lookup.category, lookup.found) {
            (Category::ExtGState, Some((value, _))) => {
                self.gs_sets = overprint_keys(self.doc, value).is_some();
            }
            (Category::XObject, Some((value, _))) => {
                let mut named = value.id();
                let mut current = (*value).clone();
                for _ in 0..8 {
                    match current.object() {
                        Some(Object::Ref(id)) => {
                            named = Some(*id);
                            match self.doc.value(*id).ok().flatten() {
                                Some(next) => current = next,
                                None => break,
                            }
                        }
                        _ => break,
                    }
                }
                self.named = named;
                let form = resolve(self.doc, value).is_some_and(|v| {
                    v.dict()
                        .and_then(|d| d.get(b"Subtype"))
                        .and_then(Object::as_name)
                        == Some(b"Form".as_slice())
                });
                self.xobject_form = Some(form);
            }
            _ => {}
        }
    }
}
