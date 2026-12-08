//! Colour of the sides for the colour edit (brief S1-68, P2; `design.md` §6a): records of colour
//! operators by span, the link of the space `Arc` with the selection operator, definitions of
//! Separation names parsed in the pass, the colour value of a side for equality and the bytes of
//! restoring the former colour.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{Color, ColorSpace, Lookup, Operator, Span};
use ifpdf_model::filter::Work;
use ifpdf_model::{Category, Document, ObjId, Object, Resources, Value};

use super::pass::NODE;
use super::plus_zero;
use crate::Error;

/// Bits of the `/Default*` keys of the place dictionary.
pub(crate) const DEFAULT_GRAY: u8 = 1;
pub(crate) const DEFAULT_RGB: u8 = 2;
pub(crate) const DEFAULT_CMYK: u8 = 4;

const DEFAULTS: [(&[u8], u8); 3] = [
    (b"DefaultGray", DEFAULT_GRAY),
    (b"DefaultRGB", DEFAULT_RGB),
    (b"DefaultCMYK", DEFAULT_CMYK),
];

/// Decompression of a function or profile stream when comparing definitions — not more than; the
/// canon of one definition — not longer than.
const DECODED: usize = 1 << 24;

/// Decompression of all definition streams of the plan — not more than (one budget per plan).
const DECODED_PLAN: usize = 1 << 27;

/// Canon: the common decompression budget of the plan, canon nodes by content and the canon of
/// indirect objects by number (a reference is expanded once). A compound object in the canon is a
/// node number: objects equal by content give one node, the bytes of the descendants are not
/// repeated. The canon memory is checked against the rest of `Limits::edit_memory` before every
/// insertion.
#[derive(Debug)]
pub(crate) struct Canon {
    work: Work,
    /// Indirect object → its canon: a scalar or a node number.
    memo: BTreeMap<ObjId, Box<[u8]>>,
    /// Node content (descendants by node numbers) → node number.
    nodes: BTreeMap<Box<[u8]>, u32>,
    /// Memory growth since the last count.
    grown: usize,
    /// Memory growth over the whole plan: accumulated where `grown` is, `start` does not reset it
    /// (brief S1-76 P2, item 3).
    total: usize,
    /// The rest of the pass memory limit for this count.
    room: usize,
}

impl Default for Canon {
    fn default() -> Canon {
        Canon {
            work: Work::new(DECODED_PLAN),
            memo: BTreeMap::new(),
            nodes: BTreeMap::new(),
            grown: 0,
            total: 0,
            room: usize::MAX,
        }
    }
}

impl Canon {
    /// A new memory count with the rest of the limit `room`.
    fn start(&mut self, room: usize) {
        self.room = room;
        self.grown = 0;
    }

    /// Growth by `bytes` fits into the rest of the limit — otherwise `pdf.limit` before the growth.
    fn fits(&self, bytes: usize) -> Result<(), Error> {
        if self.grown.saturating_add(bytes) > self.room {
            return Err(Error::new(
                "pdf.limit",
                format!(
                    "parts edit: the memory of colour definitions exceeds the remainder of the Limits::edit_memory limit ({} bytes)",
                    self.room
                ),
            ));
        }
        Ok(())
    }

    /// Account the growth by `bytes`: beyond the rest of the limit — `pdf.limit` before the growth.
    fn reserve(&mut self, bytes: usize) -> Result<(), Error> {
        self.fits(bytes)?;
        self.grown += bytes;
        self.total += bytes;
        Ok(())
    }

    /// The number of the node with content `content` — into `out`.
    fn node(&mut self, content: Vec<u8>, out: &mut Vec<u8>) -> Result<(), Error> {
        if content.len() > DECODED {
            return Err(too_long());
        }
        let id = match self.nodes.get(content.as_slice()) {
            Some(id) => *id,
            None => {
                self.reserve(content.len() + super::pass::entry::<Box<[u8]>, u32>())?;
                let id = u32::try_from(self.nodes.len()).map_err(|_| too_long())?;
                self.nodes.insert(content.into(), id);
                id
            }
        };
        out.push(b'N');
        out.extend_from_slice(&id.to_be_bytes());
        Ok(())
    }
}

fn too_long() -> Error {
    Error::new(
        "pdf.limit",
        format!(
            "Separation definition: the entry node for comparison is longer than {DECODED} bytes"
        ),
    )
}

/// Dereference depth when comparing definitions.
const DEPTH: usize = 32;

/// Records of a new definition in `Defs::ids`, `input` and `first` by the allocator (brief S1-76
/// P3, step 3; `docs/tasks/S1-76/measurements.md` §9).
const DEF_ENTRIES: usize = super::pass::entry::<(Vec<u8>, Vec<u8>), u32>()
    + super::pass::entry::<Vec<u8>, Vec<u32>>()
    + super::pass::entry::<Vec<u8>, u32>();

/// The colour value of a side for equality (`design.md` §6a): components — f32 bits after −0 → +0;
/// `Sep::def` — the definition number (the name and values of the alternate and of the function).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ColorVal {
    Gray(u32),
    Cmyk([u32; 4]),
    Sep {
        def: u32,
        tint: u32,
    },
    /// Other: it is never a target colour.
    Other,
}

/// Colour of a side in an execution of a place.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SideColor {
    pub val: ColorVal,
    /// Tint of a part for `Tint::Same`: Separation and DeviceN with one name.
    pub tone: Option<u32>,
    /// The space is DeviceGray without replacement: the grey for `CmykFromGray`.
    pub gray: Option<u32>,
    /// `/Default*` keys of the place dictionary (bits `DEFAULT_*`).
    pub defaults: u8,
    /// Bytes restoring the former colour, or the reason why it cannot be restored.
    pub restore: Result<Box<[u8]>, &'static str>,
    /// A fill with a shading pattern with its own `/ExtGState` (T18).
    pub pattern_gs: bool,
    /// Colour operator (`set_by`): by it a part of a `d0` glyph tells a colour from the glyph.
    pub set_by: Option<(ObjId, u64)>,
}

/// A colour operator of the file.
#[derive(Debug)]
pub(crate) struct ColorOp {
    name: Box<[u8]>,
    /// Operands as in the file, each with a space after.
    operands: Box<[u8]>,
    /// Numbers of the operands: a `Real` token — `parse::<f32>()`, an integer — its value.
    comps: Box<[u32]>,
    /// Name lookups before an operator: category, name, the found value.
    lookups: Vec<(Category, Box<[u8]>, Option<Value>)>,
    /// Choice of a Device family: the `/Default*` key and whether the space is replaced.
    device: Option<(&'static [u8], bool)>,
}

/// Source of a definition for a record.
#[derive(Clone, Debug)]
pub(crate) enum DefSrc {
    /// The whole indirect object — a reference to it.
    Whole(ObjId),
    /// A direct array — a new indirect object with a copy.
    Direct(Object),
    /// The new definition `New`.
    New(Object),
}

/// Separation definition.
#[derive(Clone, Debug)]
pub(crate) struct Def {
    /// Source of the first appearance (for a `New` without an equal in the input — a new array).
    pub src: DefSrc,
}

/// Name definitions: those parsed in the pass (`design.md` §6a) and the `New` of the rules.
#[derive(Debug, Default)]
pub(crate) struct Defs {
    pub list: Vec<Def>,
    ids: BTreeMap<(Vec<u8>, Vec<u8>), u32>,
    /// The first parsed definition of a name (`Existing`, T19).
    pub first: BTreeMap<Vec<u8>, u32>,
    /// Definitions of a name in the input, with `/Colorants` records, by first appearance.
    pub input: BTreeMap<Vec<u8>, Vec<u32>>,
    /// Canon of definition values.
    canon: Canon,
}

impl Defs {
    fn intern(&mut self, name: &[u8], key: Vec<u8>, src: DefSrc) -> (u32, bool) {
        let entry = (name.to_vec(), key);
        if let Some(id) = self.ids.get(&entry) {
            return (*id, false);
        }
        let id = self.list.len() as u32;
        self.list.push(Def { src });
        self.ids.insert(entry, id);
        (id, true)
    }

    /// Measurement T17 and T19 (brief P2, Check 5): the number of the parsed definition of the name
    /// `name` with the same value of the alternate and of the function, if there is one. The canon
    /// is the same as in the pass (node numbers are shared), memory is not limited: for the
    /// measurement only.
    pub(crate) fn parsed(
        &mut self,
        doc: &Document,
        name: &[u8],
        alternate: &Object,
        function: &Object,
    ) -> Result<Option<u32>, Error> {
        let mut key = Vec::new();
        self.canon.start(usize::MAX);
        canon(Some(doc), alternate, &mut key, 0, &mut self.canon)?;
        canon(Some(doc), function, &mut key, 0, &mut self.canon)?;
        self.canon.start(usize::MAX);
        Ok(self.ids.get(&(name.to_vec(), key)).copied())
    }

    /// Accounted through the canon over the whole plan (`Canon::total`).
    pub(crate) fn held(&self) -> usize {
        self.canon.total
    }

    /// Number of the definition `New`: an equal one in the input — its number. It also returns the
    /// memory growth: the canon of the new array and the record of the new definition (as in
    /// `def_of`).
    pub(crate) fn new_def(&mut self, name: &[u8], alternate: [f32; 4]) -> (Option<u32>, usize) {
        let Some(array) = new_array(name, alternate) else {
            return (None, 0);
        };
        let Object::Array(items) = &array else {
            return (None, 0);
        };
        let (Some(alternate), Some(function)) = (items.get(2), items.get(3)) else {
            return (None, 0);
        };
        let mut key = Vec::new();
        // A new array holds no references: a canon without a document; the memory is in the count
        // of `decide`.
        self.canon.start(usize::MAX);
        let parsed = canon(None, alternate, &mut key, 0, &mut self.canon).is_ok()
            && canon(None, function, &mut key, 0, &mut self.canon).is_ok();
        let grown = std::mem::take(&mut self.canon.grown);
        self.canon.start(usize::MAX);
        if !parsed {
            return (None, grown);
        }
        let cost = key.len() + 2 * name.len() + DEF_ENTRIES;
        let (id, new) = self.intern(name, key, DefSrc::New(array));
        (Some(id), grown + if new { cost } else { 0 })
    }
}

/// A record number: `function::number`, reading back (`parse::<f32>()`) gives the same bits.
pub(crate) fn number(v: u32) -> Option<String> {
    let value = f32::from_bits(v);
    let text = crate::function::number(value)?;
    let back = text.parse::<f32>().ok()?;
    (plus_zero(back).to_bits() == plus_zero(value).to_bits()).then_some(text)
}

/// A record number as a file number: an integer or a `Real`.
fn file_number(text: &str) -> Option<Object> {
    if text.contains('.') {
        Some(Object::Real(
            ifpdf_model::Real::new(text.parse::<f64>().ok()?).ok()?,
        ))
    } else {
        Some(Object::Int(text.parse().ok()?))
    }
}

/// `[/Separation /name /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [c m y k] /N
/// 1 >>]` (T17); a number that is not written exactly — `None`.
fn new_array(name: &[u8], alternate: [f32; 4]) -> Option<Object> {
    use ifpdf_model::{Dict, Name};
    let mut c1 = Vec::with_capacity(4);
    for v in alternate {
        c1.push(file_number(&number(plus_zero(v).to_bits())?)?);
    }
    let mut function = Dict::default();
    function.insert(Name::new("FunctionType"), Object::Int(2));
    function.insert(
        Name::new("Domain"),
        Object::Array(vec![Object::Int(0), Object::Int(1)]),
    );
    function.insert(Name::new("C0"), Object::Array(vec![Object::Int(0); 4]));
    function.insert(Name::new("C1"), Object::Array(c1));
    function.insert(Name::new("N"), Object::Int(1));
    Some(Object::Array(vec![
        Object::Name(Name::new("Separation")),
        Object::Name(Name::new(name.to_vec())),
        Object::Name(Name::new("DeviceCMYK")),
        Object::Dict(function),
    ]))
}

fn num(out: &mut Vec<u8>, v: f64) {
    let v = if v == 0.0 { 0.0 } else { v };
    out.push(b'n');
    out.extend_from_slice(&v.to_bits().to_be_bytes());
}

fn bytes(out: &mut Vec<u8>, tag: u8, data: &[u8]) {
    out.push(tag);
    out.extend_from_slice(&(data.len() as u64).to_be_bytes());
    out.extend_from_slice(data);
}

/// Canon of an object without references (a reference — its number; a new array has none).
fn canon_plain(object: &Object, out: &mut Vec<u8>, work: &mut usize) {
    *work += 1;
    match object {
        Object::Null => out.push(b'0'),
        Object::Bool(b) => out.extend_from_slice(if *b { b"t" } else { b"f" }),
        Object::Int(i) => num(out, *i as f64),
        Object::Real(r) => num(out, r.value()),
        Object::Str(s) => bytes(out, b's', s),
        Object::Name(n) => bytes(out, b'/', n.as_bytes()),
        Object::Array(items) => {
            out.push(b'[');
            items.iter().for_each(|i| canon_plain(i, out, work));
            out.push(b']');
        }
        Object::Dict(dict) => {
            let mut entries: Vec<_> = dict.iter().collect();
            entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            out.push(b'<');
            for (key, value) in entries {
                bytes(out, b'/', key.as_bytes());
                canon_plain(value, out, work);
            }
            out.push(b'>');
        }
        Object::Ref(id) => out.extend_from_slice(format!("R{} {}", id.num, id.r#gen).as_bytes()),
    }
}

/// Canon of a value after dereferencing (`design.md` §6a): PDF objects by content, direct or
/// indirect and stream compression are not told apart, numbers — by `f64`. Without a document (a
/// new array) there are no references.
fn canon(
    doc: Option<&Document>,
    object: &Object,
    out: &mut Vec<u8>,
    depth: usize,
    state: &mut Canon,
) -> Result<(), Error> {
    if depth > DEPTH {
        return Err(Error::new(
            "pdf.limit",
            format!("Separation definition: nesting deeper than {DEPTH}"),
        ));
    }
    match (object, doc) {
        (Object::Ref(id), Some(doc)) => {
            if let Some(known) = state.memo.get(id) {
                out.extend_from_slice(known);
                return Ok(());
            }
            let mut own = Vec::new();
            match doc.value(*id)? {
                None => own.push(b'0'),
                Some(value) => canon_value(doc, &value, &mut own, depth + 1, state)?,
            }
            state.reserve(own.len() + super::pass::entry::<ObjId, Box<[u8]>>())?;
            out.extend_from_slice(&own);
            state.memo.insert(*id, own.into());
        }
        (Object::Array(items), _) => {
            let mut own = vec![b'['];
            for item in items {
                canon(doc, item, &mut own, depth + 1, state)?;
            }
            own.push(b']');
            state.node(own, out)?;
        }
        (Object::Dict(dict), _) => {
            let mut own = Vec::new();
            canon_dict(doc, dict, &[], &mut own, depth, state)?;
            state.node(own, out)?;
        }
        (other, _) => canon_plain(other, out, &mut 0),
    }
    Ok(())
}

fn canon_dict(
    doc: Option<&Document>,
    dict: &ifpdf_model::Dict,
    skip: &[&[u8]],
    out: &mut Vec<u8>,
    depth: usize,
    state: &mut Canon,
) -> Result<(), Error> {
    let mut entries: Vec<_> = dict
        .iter()
        .filter(|(k, _)| !skip.contains(&k.as_bytes()))
        .collect();
    entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    out.push(b'<');
    for (key, value) in entries {
        bytes(out, b'/', key.as_bytes());
        canon(doc, value, out, depth + 1, state)?;
    }
    out.push(b'>');
    Ok(())
}

fn canon_value(
    doc: &Document,
    value: &Value,
    out: &mut Vec<u8>,
    depth: usize,
    state: &mut Canon,
) -> Result<(), Error> {
    if let Some(stream) = value.stream() {
        let mut own = Vec::new();
        canon_dict(
            Some(doc),
            &stream.dict,
            &[b"Length", b"Filter", b"DecodeParms", b"DL"],
            &mut own,
            depth,
            state,
        )?;
        // Decompression — not more than the rest of the memory limit: the copy in `own` is made
        // before `fits`.
        let limit = DECODED.min(state.room.saturating_sub(state.grown));
        let mut data = Vec::new();
        let decoded = doc.decode(stream, limit, &mut state.work, |block| {
            data.extend_from_slice(block)
        });
        if let Err(error) = decoded {
            // The stream hit the rest of the memory, not its own or the common decompression budget
            // — a refusal by `edit_memory`.
            if limit < DECODED && error.code() == "pdf.limit" && state.work.left() > 0 {
                state.fits(limit.saturating_add(1))?;
            }
            return Err(error.into());
        }
        if own.len() + data.len() > DECODED {
            return Err(too_long());
        }
        state.fits(own.len() + data.len())?;
        bytes(&mut own, b'd', &data);
        return state.node(own, out);
    }
    match value.object() {
        Some(object) => canon(Some(doc), object, out, depth, state),
        None => {
            out.push(b'0');
            Ok(())
        }
    }
}

fn same_value(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.holder() == b.holder() && a.id() == b.id() && a.object() == b.object()
        }
        _ => false,
    }
}

fn found(resources: &Resources<'_>, category: Category, name: &[u8]) -> Option<Value> {
    resources.lookup(category, name).ok().and_then(|r| r.value)
}

/// Operator for a side: `cs`/`CS`, `g`/`G`, etc.
fn cased(name: &[u8], stroke: bool) -> Vec<u8> {
    match stroke {
        true => name.to_ascii_uppercase(),
        false => name.to_ascii_lowercase(),
    }
}

fn span_key(span: &Span) -> (ObjId, u64) {
    (span.from.stream.id(), span.from.offset)
}

/// Space choice: the `Arc` (kept so that another one does not take the address), the first operator
/// that set it, the number of the Separation definition.
type Select = (Arc<ColorSpace>, Arc<ColorOp>, Option<u32>);

/// Colour accounting of the pass.
#[derive(Debug, Default)]
pub(crate) struct Colors {
    /// There is a rule with `color`: otherwise colour accounting is not kept.
    pub on: bool,
    ops: BTreeMap<(ObjId, u64), Arc<ColorOp>>,
    /// The space `Arc` (the address is only a key) → the first choice operator, the definition.
    selects: BTreeMap<usize, Select>,
    lookups: Vec<(Category, Box<[u8]>, Option<Value>)>,
    pub defs: Defs,
    /// Parsed space values → whether parsed as a choice (`existing`): a value met first only in
    /// `/Colorants` is parsed once more at a choice (`first`).
    seen: BTreeMap<(ObjId, Option<ObjId>, Vec<u8>), bool>,
    pub table: Vec<SideColor>,
    ids: BTreeMap<SideColor, u32>,
    own: BTreeMap<ObjId, bool>,
    /// Growth of `own` since the last `take_own` (brief S1-76 P1, item 3).
    own_grown: usize,
}

impl Colors {
    pub(crate) fn new(on: bool) -> Colors {
        Colors {
            on,
            ..Colors::default()
        }
    }

    /// New page: the `Arc` link — per run.
    pub(crate) fn page(&mut self) -> usize {
        let freed = self.selects.len() * (NODE + 32);
        self.selects.clear();
        self.lookups.clear();
        freed
    }

    /// Resource lookup: the names before an operator and the name definitions. It returns the
    /// memory growth; growth beyond the rest of the limit `room` — `pdf.limit` before the growth.
    pub(crate) fn lookup(
        &mut self,
        doc: &Document,
        lookup: &Lookup<'_>,
        room: usize,
    ) -> Result<usize, Error> {
        self.defs.canon.start(room);
        let value = lookup.found.map(|(value, _)| value);
        if matches!(lookup.category, Category::ColorSpace | Category::Pattern) {
            self.lookups
                .push((lookup.category, lookup.name.into(), value.cloned()));
        }
        let Some(value) = value else {
            return Ok(0);
        };
        match lookup.category {
            Category::ColorSpace => self.space_defs(doc, value, true, 0)?,
            Category::XObject | Category::Shading | Category::Pattern => {
                let Some(resolved) = deref(doc, value)? else {
                    return Ok(0);
                };
                let Some(dict) = resolved.dict() else {
                    return Ok(0);
                };
                let target = match lookup.category {
                    Category::Pattern => {
                        if !matches!(dict.get(b"PatternType"), Some(Object::Int(2))) {
                            return Ok(0);
                        }
                        let Some(shading) = resolved.key(b"Shading") else {
                            return Ok(0);
                        };
                        let Some(shading) = deref(doc, &shading)? else {
                            return Ok(0);
                        };
                        shading.key(b"ColorSpace")
                    }
                    Category::XObject => {
                        if dict.get(b"Subtype").and_then(Object::as_name)
                            != Some(b"Image".as_slice())
                        {
                            return Ok(0);
                        }
                        resolved.key(b"ColorSpace")
                    }
                    _ => resolved.key(b"ColorSpace"),
                };
                if let Some(space) = target {
                    self.space_defs(doc, &space, true, 0)?;
                }
            }
            _ => {}
        }
        Ok(std::mem::take(&mut self.defs.canon.grown))
    }

    /// Definitions in a space value: the array itself, the `Indexed` or `Pattern` base, the
    /// `/Colorants` records of a DeviceN (only for `New`). The memory growth — into the canon
    /// count.
    fn space_defs(
        &mut self,
        doc: &Document,
        value: &Value,
        existing: bool,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > 2 {
            return Ok(());
        }
        let seen = match value.object() {
            Some(Object::Ref(id)) => (*id, None, Vec::new()),
            Some(object) => {
                let mut key = Vec::new();
                canon_plain(object, &mut key, &mut 0);
                (value.holder(), value.id(), key)
            }
            None => (value.holder(), value.id(), Vec::new()),
        };
        match self.seen.get(&seen) {
            Some(&done) if done || !existing => return Ok(()),
            Some(_) => {}
            // The record — by the allocator, with the `Vec` capacity of the key (S1-76 P2, ruling
            // of 2026-12-06; measurement — `method/leaf.rs`).
            None => self.defs.canon.reserve(
                super::pass::entry::<(ObjId, Option<ObjId>, Vec<u8>), bool>() + seen.2.capacity(),
            )?,
        }
        self.seen.insert(seen, existing);
        let Some(array) = deref(doc, value)? else {
            return Ok(());
        };
        let Some(Object::Array(items)) = array.object() else {
            return Ok(());
        };
        let family = items.first().and_then(Object::as_name).map(<[u8]>::to_vec);
        match family.as_deref() {
            Some(b"Separation") => {
                let Some(name) = items.get(1).and_then(Object::as_name) else {
                    return Ok(());
                };
                let (Some(alternate), Some(function)) = (items.get(2), items.get(3)) else {
                    return Ok(());
                };
                let mut key = Vec::new();
                canon(Some(doc), alternate, &mut key, 0, &mut self.defs.canon)?;
                canon(Some(doc), function, &mut key, 0, &mut self.defs.canon)?;
                let src = match array.id() {
                    Some(id) => DefSrc::Whole(id),
                    None => DefSrc::Direct(Object::Array(items.clone())),
                };
                self.defs
                    .canon
                    .reserve(key.len() + 2 * name.len() + DEF_ENTRIES)?;
                let (id, _) = self.defs.intern(name, key, src);
                let list = self.defs.input.entry(name.to_vec()).or_default();
                if !list.contains(&id) {
                    list.push(id);
                }
                if existing {
                    self.defs.first.entry(name.to_vec()).or_insert(id);
                }
            }
            Some(b"Indexed") | Some(b"Pattern") => {
                if let Some(base) = array.item(1) {
                    self.space_defs(doc, &base, existing, depth + 1)?;
                }
            }
            Some(b"DeviceN") | Some(b"NChannel") => {
                let colorants = array
                    .item(4)
                    .map(|a| deref(doc, &a))
                    .transpose()?
                    .flatten()
                    .and_then(|a| a.key(b"Colorants"))
                    .map(|c| deref(doc, &c))
                    .transpose()?
                    .flatten();
                if let Some(colorants) = colorants {
                    let keys: Vec<Vec<u8>> = colorants
                        .dict()
                        .map(|d| d.iter().map(|(k, _)| k.as_bytes().to_vec()).collect())
                        .unwrap_or_default();
                    for key in keys {
                        if let Some(space) = colorants.key(&key) {
                            self.space_defs(doc, &space, false, depth + 1)?;
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Operator: the record of a colour operator and the link `Arc` → choice operator. It returns
    /// the memory growth; growth of the canon beyond the rest of the limit `room` — `pdf.limit`
    /// before the growth.
    pub(crate) fn operator(
        &mut self,
        doc: &Document,
        op: &Operator<'_>,
        room: usize,
    ) -> Result<usize, Error> {
        self.defs.canon.start(room);
        let lookups = std::mem::take(&mut self.lookups);
        let stroke = match op.name {
            b"g" | b"rg" | b"k" | b"cs" | b"sc" | b"scn" => false,
            b"G" | b"RG" | b"K" | b"CS" | b"SC" | b"SCN" => true,
            _ => return Ok(0),
        };
        let key = span_key(&op.span);
        let color = match stroke {
            true => &op.state.stroke,
            false => &op.state.fill,
        };
        let space = &color.space;
        let lower = op.name.to_ascii_lowercase();
        let family_name = match op.operands.first() {
            Some(Object::Name(n)) if lower == b"cs" => Some(n.as_bytes()),
            _ => None,
        };
        let device_key: Option<&'static [u8]> = match (lower.as_slice(), family_name) {
            (b"g", _) | (_, Some(b"DeviceGray")) => Some(b"DefaultGray"),
            (b"rg", _) | (_, Some(b"DeviceRGB")) => Some(b"DefaultRGB"),
            (b"k", _) | (_, Some(b"DeviceCMYK")) => Some(b"DefaultCMYK"),
            _ => None,
        };
        let plain = matches!(
            **space,
            ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
        );
        let mut grow = 0;
        let record = match self.ops.get(&key) {
            Some(record) => record.clone(),
            None => {
                let mut operands = Vec::new();
                let mut comps = Vec::new();
                for operand in op.operands {
                    ifpdf_cos::write::object(&mut operands, operand)
                        .map_err(|e| Error::new("pdf.malformed", e.message))?;
                    operands.push(b' ');
                    let value = match operand {
                        Object::Int(i) => Some(*i as f32),
                        Object::Real(r) => Some(
                            std::str::from_utf8(r.lexeme())
                                .ok()
                                .and_then(|t| t.parse::<f32>().ok())
                                .unwrap_or(r.value() as f32),
                        ),
                        _ => None,
                    };
                    comps.extend(value.map(|v| plus_zero(v).to_bits()));
                }
                let record = Arc::new(ColorOp {
                    name: op.name.into(),
                    operands: operands.into(),
                    comps: comps.into(),
                    lookups,
                    device: device_key.map(|k| (k, !plain)),
                });
                grow += super::pass::entry::<(ObjId, u64), Arc<ColorOp>>()
                    + 16
                    + std::mem::size_of::<ColorOp>()
                    + record.name.len()
                    + record.operands.len()
                    + 4 * record.comps.len()
                    + record.lookups.capacity()
                        * std::mem::size_of::<(Category, Box<[u8]>, Option<Value>)>()
                    + record.lookups.iter().map(|l| l.1.len() + 96).sum::<usize>();
                self.ops.insert(key, record.clone());
                record
            }
        };
        // Link with a choice: `cs`/`CS` with a resource name, a replaced Device family.
        let selects = match lower.as_slice() {
            b"cs" => {
                !matches!(
                    family_name,
                    Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern")
                ) || !plain && device_key.is_some()
            }
            b"g" | b"rg" | b"k" => !plain,
            _ => false,
        };
        let ptr = Arc::as_ptr(space) as *const u8 as usize;
        if selects && !self.selects.contains_key(&ptr) {
            let def = match (&**space, op.operands.first()) {
                (ColorSpace::Separation { .. }, Some(Object::Name(name))) => record
                    .lookups
                    .iter()
                    .find(|(c, n, _)| *c == Category::ColorSpace && **n == *name.as_bytes())
                    .and_then(|(_, _, v)| v.clone())
                    .map(|v| self.def_of(doc, &v))
                    .transpose()?
                    .flatten(),
                _ => None,
            };
            self.selects.insert(ptr, (space.clone(), record, def));
            grow += NODE + 32;
        }
        Ok(grow + std::mem::take(&mut self.defs.canon.grown))
    }

    /// Number of the definition of the Separation array of a value.
    fn def_of(&mut self, doc: &Document, value: &Value) -> Result<Option<u32>, Error> {
        let Some(array) = deref(doc, value)? else {
            return Ok(None);
        };
        let Some(Object::Array(items)) = array.object() else {
            return Ok(None);
        };
        if items.first().and_then(Object::as_name) != Some(b"Separation".as_slice()) {
            return Ok(None);
        }
        let (Some(name), Some(alternate), Some(function)) = (
            items.get(1).and_then(Object::as_name),
            items.get(2),
            items.get(3),
        ) else {
            return Ok(None);
        };
        let mut key = Vec::new();
        canon(Some(doc), alternate, &mut key, 0, &mut self.defs.canon)?;
        canon(Some(doc), function, &mut key, 0, &mut self.defs.canon)?;
        let src = match array.id() {
            Some(id) => DefSrc::Whole(id),
            None => DefSrc::Direct(Object::Array(items.clone())),
        };
        let cost = key.len() + 2 * name.len() + DEF_ENTRIES;
        self.defs.canon.fits(cost)?;
        let (id, new) = self.defs.intern(name, key, src);
        if new {
            self.defs.canon.grown += cost;
            self.defs.canon.total += cost;
        }
        Ok(Some(id))
    }

    /// Number of the Separation definition of an image space (`design.md` §6b): the same as for
    /// those parsed in the pass. It returns the memory growth; beyond the rest `room` —
    /// `pdf.limit`.
    pub(crate) fn image_def(
        &mut self,
        doc: &Document,
        value: &Value,
        room: usize,
    ) -> Result<(Option<u32>, usize), Error> {
        self.defs.canon.start(room);
        let def = self.def_of(doc, value)?;
        Ok((def, std::mem::take(&mut self.defs.canon.grown)))
    }

    /// A place stream with its own `/Resources` (a page — always).
    pub(crate) fn own(&mut self, doc: &Document, stream: Option<ObjId>) -> bool {
        let Some(id) = stream else { return true };
        if let Some(own) = self.own.get(&id) {
            return *own;
        }
        let own = doc
            .value(id)
            .ok()
            .flatten()
            .is_some_and(|v| v.dict().is_some_and(|d| d.get(b"Resources").is_some()));
        self.own.insert(id, own);
        self.own_grown += NODE + std::mem::size_of::<(ObjId, bool)>();
        own
    }

    /// Memory growth of `own` since the last call.
    pub(crate) fn take_own(&mut self) -> usize {
        std::mem::take(&mut self.own_grown)
    }

    /// `/Default*` keys of the dictionaries.
    pub(crate) fn defaults(dicts: &[&Resources<'_>]) -> u8 {
        let mut bits = 0;
        for (name, bit) in DEFAULTS {
            if dicts
                .iter()
                .any(|r| found(r, Category::ColorSpace, name).is_some())
            {
                bits |= bit;
            }
        }
        bits
    }

    /// Colour of a side in an execution: `place` — the place dictionary, `defaults` — the
    /// `/Default*` keys of the place dictionaries, `own` — the place stream has its own
    /// `/Resources`.
    pub(crate) fn side(
        &mut self,
        doc: &Document,
        color: &Color<'_>,
        stroke: bool,
        place: &Resources<'_>,
        defaults: u8,
        own: bool,
    ) -> SideColor {
        let op = color
            .set_by
            .as_ref()
            .and_then(|s| self.ops.get(&span_key(s)).cloned());
        let values = matches!(
            op.as_deref()
                .map(|o| o.name.to_ascii_lowercase())
                .as_deref(),
            Some(b"g" | b"rg" | b"k" | b"sc" | b"scn")
        );
        let comps: Vec<u32> = match (&op, values) {
            (Some(op), true) => op.comps.to_vec(),
            _ => color
                .components
                .iter()
                .map(|v| plus_zero(*v as f32).to_bits())
                .collect(),
        };
        let ptr = Arc::as_ptr(&color.space) as *const u8 as usize;
        let space = &*color.space;
        let val = match (space, comps.as_slice()) {
            (ColorSpace::DeviceGray, [g]) => ColorVal::Gray(*g),
            (ColorSpace::DeviceCMYK, [c, m, y, k]) => ColorVal::Cmyk([*c, *m, *y, *k]),
            (ColorSpace::Separation { .. }, [t]) => match self.selects.get(&ptr) {
                Some((_, _, Some(def))) => ColorVal::Sep {
                    def: *def,
                    tint: *t,
                },
                _ => ColorVal::Other,
            },
            _ => ColorVal::Other,
        };
        let tone = match (space, comps.as_slice()) {
            (ColorSpace::Separation { .. }, [t]) => Some(*t),
            (ColorSpace::DeviceN { names, .. }, [t]) if names.len() == 1 => Some(*t),
            _ => None,
        };
        let gray = match (space, comps.as_slice()) {
            (ColorSpace::DeviceGray, [g]) => Some(*g),
            _ => None,
        };
        let pattern_gs = color
            .pattern
            .as_ref()
            .is_some_and(|p| !p.tiling && p.pattern.key(b"ExtGState").is_some());
        let restore = match own {
            false => Err("stream of the place without its own /Resources"),
            true => self.restore(color, op.as_deref(), stroke, place, &comps),
        };
        let _ = doc;
        SideColor {
            val,
            tone,
            gray,
            defaults,
            restore,
            pattern_gs,
            set_by: color.set_by.as_ref().map(span_key),
        }
    }

    fn restore(
        &self,
        color: &Color<'_>,
        op: Option<&ColorOp>,
        stroke: bool,
        place: &Resources<'_>,
        comps: &[u32],
    ) -> Result<Box<[u8]>, &'static str> {
        let space = &*color.space;
        let device = |key: &'static [u8]| -> Result<(), &'static str> {
            match found(place, Category::ColorSpace, key) {
                None => Ok(()),
                Some(_) => Err(
                    "/Default* key in the dictionary of the place when choosing Device without replacement",
                ),
            }
        };
        let Some(op) = op else {
            if color.set_by.is_some() {
                return Err("the colour operator is not written");
            }
            // Initial colour.
            let (key, name): (&'static [u8], &[u8]) = match space {
                ColorSpace::DeviceGray => (b"DefaultGray", b"g"),
                ColorSpace::DeviceRGB => (b"DefaultRGB", b"rg"),
                ColorSpace::DeviceCMYK => (b"DefaultCMYK", b"k"),
                _ => return Err("the initial colour is not Device"),
            };
            device(key)?;
            let mut out = Vec::new();
            for v in comps {
                out.extend_from_slice(number(*v).ok_or("number of the initial colour")?.as_bytes());
                out.push(b' ');
            }
            out.extend(cased(name, stroke));
            return Ok(out.into());
        };
        let check = |op: &ColorOp| -> Result<(), &'static str> {
            for (category, name, original) in &op.lookups {
                if !same_value(found(place, *category, name).as_ref(), original.as_ref()) {
                    return Err("a name in the dictionary of the place gives another value");
                }
            }
            if let Some((key, replaced)) = op.device {
                match replaced {
                    false => device(key)?,
                    true => {
                        if !op.lookups.iter().any(|(c, n, v)| {
                            *c == Category::ColorSpace && **n == *key && v.is_some()
                        }) {
                            return Err("the /Default* replacement is not found");
                        }
                    }
                }
            }
            Ok(())
        };
        let lower = op.name.to_ascii_lowercase();
        let mut out = Vec::new();
        if matches!(lower.as_slice(), b"sc" | b"scn") {
            // Space choice: Device without replacement and `Pattern` without a base — by the family
            // name (Table 73), otherwise — the operator that set this `Arc`.
            let family: Option<&[u8]> = match space {
                ColorSpace::DeviceGray => {
                    device(b"DefaultGray")?;
                    Some(b"/DeviceGray ")
                }
                ColorSpace::DeviceRGB => {
                    device(b"DefaultRGB")?;
                    Some(b"/DeviceRGB ")
                }
                ColorSpace::DeviceCMYK => {
                    device(b"DefaultCMYK")?;
                    Some(b"/DeviceCMYK ")
                }
                ColorSpace::Pattern { base: None } => Some(b"/Pattern "),
                _ => None,
            };
            match family {
                Some(family) => {
                    out.extend_from_slice(family);
                    out.extend(cased(b"cs", stroke));
                }
                None => {
                    let ptr = Arc::as_ptr(&color.space) as *const u8 as usize;
                    let Some((_, select, _)) = self.selects.get(&ptr) else {
                        return Err("the space selection is not written");
                    };
                    check(select)?;
                    out.extend_from_slice(&select.operands);
                    out.extend(cased(&select.name, stroke));
                }
            }
            out.push(b' ');
        }
        check(op)?;
        out.extend_from_slice(&op.operands);
        out.extend_from_slice(&op.name);
        Ok(out.into())
    }

    /// Number of a side colour in the table. It returns the memory growth.
    pub(crate) fn intern(&mut self, color: SideColor) -> (u32, usize) {
        if let Some(id) = self.ids.get(&color) {
            return (*id, 0);
        }
        // The `ids` record — by the allocator (brief S1-76 P3, step 3); the `table` element — with
        // a reserve.
        let grow = super::pass::entry::<SideColor, u32>()
            + NODE
            + 2 * std::mem::size_of::<SideColor>()
            + 2 * color.restore.as_ref().map_or(0, |b| b.len());
        let id = self.table.len() as u32;
        self.table.push(color.clone());
        self.ids.insert(color, id);
        (id, grow)
    }
}

/// A value after dereferencing references (not deeper than 8).
fn deref(doc: &Document, value: &Value) -> Result<Option<Value>, Error> {
    let mut current = value.clone();
    for _ in 0..8 {
        match current.object() {
            Some(Object::Ref(id)) => match doc.value(*id)? {
                Some(next) => current = next,
                None => return Ok(None),
            },
            _ => return Ok(Some(current)),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_content::{Flow, Interpreter, Options, Sink};
    use ifpdf_model::Bytes;

    /// A page `contents` with `CS0` — a Separation in resources; the content is object 4.
    fn doc(contents: &str) -> Document {
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page(
                "4 0 R",
                "/Resources << /ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK \
                 << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> >>",
            ),
            ifpdf_cos::testing::stream_object(contents.as_bytes(), ""),
        ]);
        Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("document")
    }

    #[test]
    fn own_charged() {
        let doc = doc("0 0 1 1 re f");
        let mut colors = Colors::new(true);
        let id = ObjId::new(4, 0);
        colors.own(&doc, Some(id));
        assert!(colors.take_own() > 0, "a new entry — growth");
        colors.own(&doc, Some(id));
        assert_eq!(colors.take_own(), 0, "a repeat — no growth");
        colors.own(&doc, None);
        assert_eq!(colors.take_own(), 0, "page — no entry");
    }

    /// Passes lookups and operators, except those named in `skip`, to `Colors`; after each passed
    /// operator — the number of lookups.
    struct Feed<'a> {
        doc: &'a Document,
        colors: Colors,
        skip: &'a [&'a [u8]],
        after: Vec<(Vec<u8>, usize)>,
    }

    impl Sink for Feed<'_> {
        fn lookup(&mut self, lookup: &Lookup<'_>) {
            self.colors
                .lookup(self.doc, lookup, usize::MAX)
                .expect("lookup");
        }

        fn operator(&mut self, op: &Operator<'_>) -> Flow {
            if !self.skip.contains(&op.name) {
                self.colors
                    .operator(self.doc, op, usize::MAX)
                    .expect("operator");
                self.after
                    .push((op.name.to_vec(), self.colors.lookups.len()));
            }
            Flow::Continue
        }
    }

    fn feed<'a>(doc: &'a Document, skip: &'a [&'a [u8]]) -> Feed<'a> {
        let mut feed = Feed {
            doc,
            colors: Colors::new(true),
            skip,
            after: Vec::new(),
        };
        let interpreter = Interpreter::new(doc, Options::default())
            .expect("interpreter")
            .value;
        let page = doc.page(1).expect("page").expect("present");
        interpreter.run(&page, &mut feed).expect("run");
        feed
    }

    /// Lookups live until `operator()` of any operator or `page()` (brief S1-76 P1, item 4).
    #[test]
    fn lookups_one_operator() {
        // The `cs` event is not passed: the `CS0` lookup meets `operator()` of the non-colour `re`.
        let doc = doc("/CS0 cs 0 0 1 1 re f");
        let fed = feed(&doc, &[b"cs"]);
        assert_eq!(
            fed.after.first(),
            Some(&(b"re".to_vec(), 0)),
            "{:?}",
            fed.after
        );
        // Operators are not passed: the lookup stays until `page()`.
        let mut fed = feed(&doc, &[b"cs", b"re", b"f"]);
        assert!(!fed.colors.lookups.is_empty(), "lookups before `page()`");
        fed.colors.page();
        assert!(fed.colors.lookups.is_empty(), "`page()` clears the lookups");
    }

    /// Direct growth of `Canon` in `def_of` (brief S1-76 P3, T8): a definition that `lookup` did
    /// not meet (object 5 is not in resources) is created by `def_of` itself. `Defs::held` (the
    /// total that is taken off at the exit of `decide`) grows by the same growth as is given to the
    /// pass; a repeat — without growth. Object 6 is the same space with another name: the canon
    /// nodes already exist, so its whole growth is the definition records (diff review of P3,
    /// DP3-1).
    #[test]
    fn def_of_grows_total() {
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page("4 0 R", ""),
            ifpdf_cos::testing::stream_object(b"0 0 1 1 re f", ""),
            b"[/Separation /Other /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [1 0 0 0] /N 1 >>]"
                .to_vec(),
            b"[/Separation /Other2 /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [1 0 0 0] /N 1 >>]"
                .to_vec(),
        ]);
        let doc =
            Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("document");
        let value = doc
            .value(ObjId::new(5, 0))
            .expect("object")
            .expect("present");
        let mut colors = Colors::new(true);
        let before = colors.defs.held();
        let (def, grown) = colors
            .image_def(&doc, &value, usize::MAX)
            .expect("definition");
        assert!(def.is_some(), "Separation — a definition");
        assert!(grown > 0, "a new definition — growth");
        assert_eq!(
            colors.defs.held() - before,
            grown,
            "the total grows by the growth of the pass"
        );
        let held = colors.defs.held();
        let (again, grown) = colors.image_def(&doc, &value, usize::MAX).expect("repeat");
        assert_eq!(
            (again, grown),
            (def, 0),
            "a repeat — the same definition without growth"
        );
        assert_eq!(colors.defs.held(), held, "a repeat — the total is the same");
        let other = doc
            .value(ObjId::new(6, 0))
            .expect("object")
            .expect("present");
        let (_, grown) = colors.image_def(&doc, &other, usize::MAX).expect("second");
        assert!(
            grown >= DEF_ENTRIES,
            "the second definition — Defs entries: {grown}"
        );
        assert_eq!(
            colors.defs.held() - held,
            grown,
            "the total grows by the growth of the second"
        );
    }
}
