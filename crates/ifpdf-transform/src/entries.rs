//! The colour of annotation, field and form entries (brief S1-72 P2, items 2–7; design R9): `/C`,
//! `/IC`, `/MK /BC`, `/MK /BG` — arrays of 1, 3, 4 numbers, `/DA` — a string of operators
//! (§12.7.4.3). [`prepare`] — on the source document: the traversal of holders, the mapping 'entry
//! value → new', the refusals of item 4. [`Prepared::commit`] — in the `run` transaction after the
//! streams and the annotations step: the holders are traversed anew by its current state, the
//! unreachable is neither written nor counted. [`appearances_refused`] — the refusal of
//! `/NeedAppearances true` (item 6).
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_cos::lexer::{Lexer, TokenKind};
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, PageEdit, Put, Real};

use crate::error::{Error, code};
use crate::numbers;
use crate::pass::{Collected, Colors, Kind};
use crate::plan::Model;
use crate::report::{AnnotationEntries, Warning};

/// A path step from the body of an indirect object to a direct dictionary in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Key(&'static [u8]),
    Index(usize),
}

/// A dictionary's place: the nearest indirect object above it and the path in its body.
type At = (ObjId, Vec<Step>);

fn child(at: &At, step: Step) -> At {
    let mut path = at.1.clone();
    path.push(step);
    (at.0, path)
}

/// A place for refusals and warnings: `obj N G`, the path, the key.
fn place(at: &At, key: &[u8]) -> String {
    let mut text = format!("obj {} {}", at.0.num, at.0.r#gen);
    for step in &at.1 {
        match step {
            Step::Key(name) => {
                text.push_str(" /");
                text.push_str(&String::from_utf8_lossy(name));
            }
            Step::Index(i) => text.push_str(&format!("[{i}]")),
        }
    }
    if !key.is_empty() {
        text.push_str(" /");
        text.push_str(&String::from_utf8_lossy(key));
    }
    text
}

/// The role of a holder dictionary (item 2).
#[derive(Clone, Copy, Debug, Default)]
struct Role {
    /// An annotation: an element of `/Annots` or a field tree dictionary with `/Subtype`.
    annotation: bool,
    /// A node of the `/AcroForm /Fields` tree.
    field: bool,
    /// The `/AcroForm` dictionary.
    form: bool,
    /// The `/MK` dictionary.
    mk: bool,
    /// A widget (`/Subtype /Widget` or a field tree node): `/MK` under the `/Default*` from `/DR`.
    widget: bool,
}

struct Holder {
    dict: Dict,
    role: Role,
}

/// Reading an object: a body object; a stream, a free or a broken one — `None` (item 2: a reference
/// that does not resolve is `malformed`).
type Get<'g> = dyn Fn(ObjId) -> Option<Object> + 'g;

/// The work of the holder traversal and the write goes into the `limits.work` count after the
/// streams (principle 7): an array element, a holder, an entry, a `/DA` token, a path step, a
/// `/Parent` ancestor.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Work {
    pub(crate) used: u64,
    pub(crate) limit: u64,
}

impl Work {
    /// Count `n` units; `false` — the limit is exceeded.
    fn tick(&mut self, n: u64) -> bool {
        self.used = self.used.saturating_add(n);
        self.used <= self.limit
    }

    fn check(&mut self, n: u64) -> Result<(), Error> {
        if self.tick(n) {
            Ok(())
        } else {
            Err(Error::new(
                code::LIMIT,
                "annotation entries: work limit exceeded",
            ))
        }
    }
}

fn body(parsed: Result<Option<Arc<ifpdf_model::Parsed>>, ifpdf_model::Error>) -> Option<Object> {
    match parsed.ok()??.body.clone() {
        Body::Object(object) => Some(object),
        Body::Stream(_) => None,
    }
}

fn resolve(get: &Get<'_>, value: &Object) -> Option<Object> {
    match value {
        Object::Ref(id) => get(*id),
        other => Some(other.clone()),
    }
}

fn subtype_is(dict: &Dict, name: &[u8]) -> bool {
    dict.get(b"Subtype").and_then(Object::as_name) == Some(name)
}

/// The holder traversal of item 2: the pages' `/Annots`, `/AcroForm`, the `/Fields` → `/Kids` tree,
/// the `/MK` dictionaries. A repeated place is one holder with a merged role.
struct Walk<'g> {
    get: &'g Get<'g>,
    depth: usize,
    holders: BTreeMap<At, Holder>,
    malformed: usize,
    /// Visited nodes of the field tree (a repeat is not traversed).
    fields: BTreeSet<ObjId>,
    /// The field tree depth beyond the limit: a place.
    too_deep: Option<String>,
    work: Work,
    /// The work limit is exceeded: the traversal stopped.
    over: bool,
}

impl<'g> Walk<'g> {
    fn new(get: &'g Get<'g>, depth: usize, work: Work) -> Walk<'g> {
        Walk {
            get,
            depth,
            holders: BTreeMap::new(),
            malformed: 0,
            fields: BTreeSet::new(),
            too_deep: None,
            work,
            over: false,
        }
    }

    /// A unit of work; `false` — the limit is exceeded, the traversal stops.
    fn tick(&mut self) -> bool {
        if !self.over && !self.work.tick(1) {
            self.over = true;
        }
        !self.over
    }

    /// The dictionary of the value `value` lying at `at`: a direct one — there itself, by reference
    /// — the object.
    fn dict_at(&self, value: &Object, at: &At) -> Option<(At, Dict)> {
        match value {
            Object::Dict(dict) => Some((at.clone(), dict.clone())),
            Object::Ref(id) => match (self.get)(*id)? {
                Object::Dict(dict) => Some(((*id, Vec::new()), dict)),
                _ => None,
            },
            _ => None,
        }
    }

    fn array_at(&self, value: &Object, at: &At) -> Option<(At, Vec<Object>)> {
        match value {
            Object::Array(items) => Some((at.clone(), items.clone())),
            Object::Ref(id) => match (self.get)(*id)? {
                Object::Array(items) => Some(((*id, Vec::new()), items)),
                _ => None,
            },
            _ => None,
        }
    }

    fn add(&mut self, at: At, dict: Dict, role: Role) {
        if !self.tick() {
            return;
        }
        let first = !self.holders.contains_key(&at);
        let holder = self.holders.entry(at.clone()).or_insert_with(|| Holder {
            dict: dict.clone(),
            role: Role::default(),
        });
        holder.role.annotation |= role.annotation;
        holder.role.field |= role.field;
        holder.role.form |= role.form;
        holder.role.mk |= role.mk;
        holder.role.widget |= role.widget;
        if !(role.annotation || role.field) {
            return;
        }
        // The `/MK` dictionary is its own holder; a repeated place merges the widget flag.
        if let Some(mk) = dict.get(b"MK") {
            match self.dict_at(mk, &child(&at, Step::Key(b"MK"))) {
                Some((mk_at, mk)) => self.add(
                    mk_at,
                    mk,
                    Role {
                        mk: true,
                        widget: role.widget,
                        ..Role::default()
                    },
                ),
                None => self.malformed += usize::from(first),
            }
        }
    }

    /// The `/Annots` of the page `id` with the dictionary `dict`.
    fn page(&mut self, id: ObjId, dict: &Dict) {
        let Some(annots) = dict.get(b"Annots") else {
            return;
        };
        let Some((at, items)) = self.array_at(annots, &(id, vec![Step::Key(b"Annots")])) else {
            self.malformed += 1;
            return;
        };
        for (i, item) in items.iter().enumerate() {
            if !self.tick() {
                return;
            }
            match self.dict_at(item, &child(&at, Step::Index(i))) {
                Some((at, dict)) => {
                    let widget = subtype_is(&dict, b"Widget");
                    self.add(
                        at,
                        dict,
                        Role {
                            annotation: true,
                            widget,
                            ..Role::default()
                        },
                    );
                }
                None => self.malformed += 1,
            }
        }
    }

    /// The `/AcroForm` of the catalog `root` and the field tree; the form dictionary, if any.
    fn form(&mut self, root: ObjId, catalog: &Dict) -> Option<Dict> {
        let value = catalog.get(b"AcroForm")?;
        let Some((at, form)) = self.dict_at(value, &(root, vec![Step::Key(b"AcroForm")])) else {
            self.malformed += 1;
            return None;
        };
        self.add(
            at.clone(),
            form.clone(),
            Role {
                form: true,
                ..Role::default()
            },
        );
        if let Some(fields) = form.get(b"Fields") {
            match self.array_at(fields, &child(&at, Step::Key(b"Fields"))) {
                Some((at, items)) => {
                    for (i, item) in items.iter().enumerate() {
                        if !self.tick() {
                            break;
                        }
                        self.field(item, child(&at, Step::Index(i)), 0);
                    }
                }
                None => self.malformed += 1,
            }
        }
        Some(form)
    }

    fn field(&mut self, value: &Object, at: At, depth: usize) {
        if self.too_deep.is_some() || self.over {
            return;
        }
        if depth > self.depth {
            self.too_deep = Some(place(&at, b""));
            return;
        }
        if let Object::Ref(id) = value
            && !self.fields.insert(*id)
        {
            return;
        }
        let Some((at, dict)) = self.dict_at(value, &at) else {
            self.malformed += 1;
            return;
        };
        self.add(
            at.clone(),
            dict.clone(),
            Role {
                annotation: dict.contains_key(b"Subtype"),
                field: true,
                widget: true,
                ..Role::default()
            },
        );
        if let Some(kids) = dict.get(b"Kids") {
            match self.array_at(kids, &child(&at, Step::Key(b"Kids"))) {
                Some((at, items)) => {
                    for (i, item) in items.iter().enumerate() {
                        if !self.tick() {
                            return;
                        }
                        self.field(item, child(&at, Step::Index(i)), depth + 1);
                    }
                }
                None => self.malformed += 1,
            }
        }
    }
}

/// The document traversal from the pages `pages` and the catalog: the holders and the form
/// dictionary; the work goes into `work`, an excess — `over`.
fn walk<'g>(
    get: &'g Get<'g>,
    pages: &[ObjId],
    root: Option<ObjId>,
    depth: usize,
    work: Work,
) -> (Walk<'g>, Option<Dict>) {
    let mut walk = Walk::new(get, depth, work);
    for id in pages {
        if !walk.tick() {
            return (walk, None);
        }
        if let Some(Object::Dict(dict)) = get(*id) {
            walk.page(*id, &dict);
        }
    }
    let form = match root.and_then(|root| Some((root, get(root)?))) {
        Some((root, Object::Dict(catalog))) => walk.form(root, &catalog),
        _ => None,
    };
    (walk, form)
}

/// The kind of an entry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Array,
    Da,
}

/// The convertible entries of a dictionary with the role `role` (item 2): `/IC` of a Redact is not
/// touched, an annotation's `/DA` only for FreeText, Redact and Widget (Tables 177, 195).
fn entries(role: Role, dict: &Dict) -> Vec<(&'static [u8], Shape)> {
    if role.mk {
        return vec![(b"BC", Shape::Array), (b"BG", Shape::Array)];
    }
    let mut list = Vec::new();
    if role.annotation {
        list.push((&b"C"[..], Shape::Array));
        if !subtype_is(dict, b"Redact") {
            list.push((&b"IC"[..], Shape::Array));
        }
    }
    let da_subtype = [&b"FreeText"[..], b"Redact", b"Widget"]
        .iter()
        .any(|name| subtype_is(dict, name));
    if (role.annotation && da_subtype) || role.field || role.form {
        list.push((&b"DA"[..], Shape::Da));
    }
    list
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// The Device space of an array or an operator of `n` numbers (Table 166; §8.6.4).
fn device(n: usize) -> Option<ColorSpace> {
    match n {
        1 => Some(ColorSpace::DeviceGray),
        3 => Some(ColorSpace::DeviceRGB),
        4 => Some(ColorSpace::DeviceCMYK),
        _ => None,
    }
}

/// The components of a colour array: 0, 1, 3 or 4 numbers; anything else — `None` (`malformed`).
fn array_components(value: &Object) -> Option<Vec<f64>> {
    let Object::Array(items) = value else {
        return None;
    };
    let components: Vec<f64> = items.iter().map(number).collect::<Option<_>>()?;
    matches!(components.len(), 0 | 1 | 3 | 4).then_some(components)
}

/// A Device space of `n` components is converted (the rows of R2 'without `/Default*`').
fn translates(colors: &mut Colors<'_>, n: usize) -> bool {
    device(n).is_some_and(|space| matches!(colors.kind(&space), Kind::Translate))
}

/// The conversion of the `components` of a space of `n` numbers: the R5 write, separated by blanks.
fn convert(colors: &mut Colors<'_>, n: usize, components: &[f64]) -> Result<String, Error> {
    let space = device(n).ok_or_else(|| Error::new(code::NOT_READY, "color entry length"))?;
    let intent = colors.intent(&Name::new(&b"RelativeColorimetric"[..]));
    let plates = colors
        .plates(&Arc::new(space), components, intent)
        .map_err(|e| Error::new(code::NOT_READY, format!("color conversion failed: {e}")))?;
    Ok(numbers::values(colors.target.model, &plates))
}

/// R5 write numbers → array objects: `0` and `1` are integers, the rest — a `Real` of the number.
fn objects(text: &str) -> Result<Vec<Object>, Error> {
    text.split_ascii_whitespace()
        .map(|t| match t {
            "0" => Ok(Object::Int(0)),
            "1" => Ok(Object::Int(1)),
            _ => t
                .parse::<f64>()
                .ok()
                .and_then(|v| Real::new(v).ok())
                .map(Object::Real)
                .ok_or_else(|| Error::new(code::NOT_READY, "color entry number")),
        })
        .collect()
}

/// The result of converting a value: the new one (if it changes) and the number of `malformed` in
/// it.
#[derive(Clone, Debug)]
struct Translated {
    new: Option<Object>,
    malformed: usize,
}

fn translate_array(colors: &mut Colors<'_>, value: &Object) -> Result<Translated, Error> {
    let Some(components) = array_components(value) else {
        return Ok(Translated {
            new: None,
            malformed: 1,
        });
    };
    let n = components.len();
    let new = if n > 0 && translates(colors, n) {
        Some(Object::Array(objects(&convert(colors, n, &components)?)?))
    } else {
        None
    };
    Ok(Translated { new, malformed: 0 })
}

/// A `/DA` colour operator of the six (`g`, `G`, `rg`, `RG`, `k`, `K`).
struct DaOp {
    /// The number of the operator's components: 1, 3, 4.
    family: usize,
    /// The operands are numbers of the needed count; otherwise `None` (`malformed`).
    components: Option<Vec<f64>>,
    /// From the first operand to the end of the operator.
    span: Range<usize>,
    fill: bool,
}

/// Parsing `/DA` into the tokens of §7.2.
#[derive(Default)]
struct Da {
    ops: Vec<DaOp>,
    malformed: usize,
    /// The first operator under which the refusal of item 4 applies: `cs`, `CS`, `sc`, `scn`, `SC`,
    /// `SCN`, `ri`, `gs`.
    refused: Option<String>,
    /// A truncated token.
    broken: bool,
    /// Tokens parsed (work).
    tokens: u64,
}

fn parse_da(bytes: &[u8]) -> Da {
    let limits = ifpdf_cos::Limits::default();
    let mut lexer = Lexer::new(bytes, 0);
    let mut stack: Vec<(Object, usize)> = Vec::new();
    let mut da = Da::default();
    loop {
        let token = match lexer.next() {
            Ok(Some(token)) => token,
            Ok(None) => break,
            Err(_) => {
                da.broken = true;
                break;
            }
        };
        da.tokens += 1;
        let word = token.bytes(bytes);
        if token.kind == TokenKind::Word && !matches!(word, b"true" | b"false" | b"null") {
            let family = match word {
                b"g" | b"G" => Some(1),
                b"rg" | b"RG" => Some(3),
                b"k" | b"K" => Some(4),
                _ => None,
            };
            if let Some(family) = family {
                let components = (stack.len() == family)
                    .then(|| {
                        stack
                            .iter()
                            .map(|(o, _)| number(o))
                            .collect::<Option<Vec<_>>>()
                    })
                    .flatten();
                da.malformed += usize::from(components.is_none());
                let start = stack.first().map_or(token.span.start, |(_, at)| *at);
                da.ops.push(DaOp {
                    family,
                    components,
                    span: start..token.span.end,
                    fill: word.first().is_some_and(u8::is_ascii_lowercase),
                });
            } else if matches!(
                word,
                b"cs" | b"CS" | b"sc" | b"scn" | b"SC" | b"SCN" | b"ri" | b"gs"
            ) && da.refused.is_none()
            {
                da.refused = Some(String::from_utf8_lossy(word).into_owned());
            }
            stack.clear();
            continue;
        }
        let start = token.span.start;
        match ifpdf_cos::operand(&mut lexer, token, &limits) {
            Ok((object, _)) => stack.push((object, start)),
            Err(_) => {
                da.broken = true;
                break;
            }
        }
    }
    da
}

/// Converting `/DA`: only the places of the converted operators are edited, the other bytes stay as
/// before.
fn translate_da(colors: &mut Colors<'_>, bytes: &[u8], da: &Da) -> Result<Translated, Error> {
    let model = colors.target.model;
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut last = 0;
    let mut changed = false;
    for op in &da.ops {
        let Some(components) = &op.components else {
            continue;
        };
        if !translates(colors, op.family) {
            continue;
        }
        let text = convert(colors, op.family, components)?;
        out.extend_from_slice(bytes.get(last..op.span.start).unwrap_or_default());
        out.extend_from_slice(format!("{text} {}", model.set_op(op.fill)).as_bytes());
        last = op.span.end;
        changed = true;
    }
    out.extend_from_slice(bytes.get(last..).unwrap_or_default());
    Ok(Translated {
        new: changed.then_some(Object::Str(out)),
        malformed: da.malformed,
    })
}

/// The `/Default*` families of the resource dictionary `resources` (1 — Gray, 3 — RGB, 4 — CMYK).
fn defaults_of(get: &Get<'_>, resources: Option<&Object>) -> BTreeSet<usize> {
    let mut families = BTreeSet::new();
    let Some(Object::Dict(resources)) = resources.and_then(|r| resolve(get, r)) else {
        return families;
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace").and_then(|c| resolve(get, c))
    else {
        return families;
    };
    for (name, family) in [
        (&b"DefaultGray"[..], 1),
        (&b"DefaultRGB"[..], 3),
        (&b"DefaultCMYK"[..], 4),
    ] {
        if spaces.contains_key(name) {
            families.insert(family);
        }
    }
    families
}

/// The families of a value under `/Default*` (item 4): the operators of the six in `/DA` and, if
/// anything is converted, the family of the target's model.
fn da_families(colors: &mut Colors<'_>, da: &Da) -> BTreeSet<usize> {
    let mut families: BTreeSet<usize> = da.ops.iter().map(|op| op.family).collect();
    let translated = da
        .ops
        .iter()
        .any(|op| op.components.is_some() && translates(colors, op.family));
    if translated {
        families.insert(colors.target.model.components());
    }
    families
}

fn array_families(colors: &mut Colors<'_>, value: &Object) -> BTreeSet<usize> {
    let mut families = BTreeSet::new();
    if let Some(components) = array_components(value)
        && !components.is_empty()
    {
        families.insert(components.len());
        if translates(colors, components.len()) {
            families.insert(colors.target.model.components());
        }
    }
    families
}

/// The mapping key: the kind and the value after resolving the reference.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Array(String),
    Da(Vec<u8>),
}

fn key(shape: Shape, value: &Object) -> Option<Key> {
    match (shape, value) {
        (Shape::Array, value) => Some(Key::Array(format!("{value:?}"))),
        (Shape::Da, Object::Str(bytes)) => Some(Key::Da(bytes.clone())),
        _ => None,
    }
}

/// The prepared conversion of entries: the mapping 'value → new', the pages of the traversal.
pub(crate) struct Prepared {
    map: BTreeMap<Key, Translated>,
    /// The holder and path of each entry with the mapping key — for the cross-check with the spot
    /// colourants step (S1-52 P1g, item 5).
    paths: Vec<(ObjId, Vec<ifpdf_inks::walk::Step>)>,
    pages: Vec<ObjId>,
    depth: usize,
    model: Model,
    /// The work after the preparation: the write continues the count.
    work: Work,
}

fn page_ids(doc: &Document) -> Result<Vec<ObjId>, Error> {
    let mut pages = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        if let Some(id) = page?.id()
            && !pages.contains(&id)
        {
            pages.push(id);
        }
    }
    Ok(pages)
}

/// Preparation (item 5): the traversal of the holders of the source document, the conversion of
/// values, the refusals of item 4 into `out`. A field tree depth beyond `depth`, work beyond
/// `work.limit` — `pdf.limit`.
pub(crate) fn prepare(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    depth: usize,
    work: &mut Work,
) -> Result<Prepared, Error> {
    let get = |id: ObjId| body(doc.get(id));
    let pages = page_ids(doc)?;
    let (walk, form) = walk(&get, &pages, doc.store().root(), depth, *work);
    *work = walk.work;
    if walk.over {
        work.check(0)?;
    }
    if let Some(place) = walk.too_deep {
        return Err(Error::new(code::LIMIT, "field tree depth exceeds limit").with_places([place]));
    }
    let dr = defaults_of(&get, form.as_ref().and_then(|f| f.get(b"DR")));
    let mut map: BTreeMap<Key, Translated> = BTreeMap::new();
    let mut paths = Vec::new();
    for (at, holder) in &walk.holders {
        for (name, shape) in entries(holder.role, &holder.dict) {
            work.check(1)?;
            let Some(value) = holder.dict.get(name).and_then(|v| resolve(&get, v)) else {
                continue;
            };
            let Some(key) = key(shape, &value) else {
                continue;
            };
            let here = place(at, name);
            paths.push((at.0, inks_path(&at.1, name)));
            let families = match shape {
                Shape::Array => {
                    if let std::collections::btree_map::Entry::Vacant(slot) = map.entry(key) {
                        slot.insert(translate_array(colors, &value)?);
                    }
                    if holder.role.mk && holder.role.widget {
                        array_families(colors, &value)
                    } else {
                        BTreeSet::new()
                    }
                }
                Shape::Da => {
                    let Object::Str(bytes) = &value else {
                        continue;
                    };
                    let da = parse_da(bytes);
                    work.check(da.tokens)?;
                    if da.broken {
                        out.refuse(code::NOT_READY, "/DA broken token", here.clone());
                    }
                    if let Some(op) = &da.refused {
                        out.refuse(code::NOT_READY, &format!("/DA operator {op}"), here.clone());
                    }
                    if let std::collections::btree_map::Entry::Vacant(slot) = map.entry(key) {
                        slot.insert(translate_da(colors, bytes, &da)?);
                    }
                    da_families(colors, &da)
                }
            };
            if families.iter().any(|f| dr.contains(f)) {
                out.refuse(code::NOT_READY, "color entry under /Default* of /DR", here);
            }
        }
    }
    Ok(Prepared {
        map,
        paths,
        pages,
        depth,
        model: colors.target.model,
        work: *work,
    })
}

/// The path of the entry `key` of the dictionary at the path `path` — in steps of `ifpdf-inks`.
fn inks_path(path: &[Step], key: &[u8]) -> Vec<ifpdf_inks::walk::Step> {
    let step = |step: &Step| match step {
        Step::Key(name) => ifpdf_inks::walk::Step::Key(Name::new(*name)),
        Step::Index(index) => ifpdf_inks::walk::Step::Index(*index),
    };
    let mut steps: Vec<_> = path.iter().map(step).collect();
    steps.push(ifpdf_inks::walk::Step::Key(Name::new(key)));
    steps
}

/// Editing a direct dictionary at the path `path` in the body of `object` in place: the key's value
/// is taken out by a swap (`Dict::insert` returns the previous one) and put back, without a copy.
fn update(object: &mut Object, path: &[Step], f: &mut dyn FnMut(&mut Dict)) {
    let Some((first, rest)) = path.split_first() else {
        if let Object::Dict(dict) = object {
            f(dict);
        }
        return;
    };
    match (first, object) {
        (Step::Key(name), Object::Dict(dict)) => {
            if !dict.contains_key(name) {
                return;
            }
            let Some(mut value) = dict.insert(Name::new(*name), Object::Null) else {
                return;
            };
            update(&mut value, rest, f);
            dict.insert(Name::new(*name), value);
        }
        (Step::Index(i), Object::Array(items)) => {
            if let Some(item) = items.get_mut(*i) {
                update(item, rest, f);
            }
        }
        _ => {}
    }
}

impl Prepared {
    /// Holders and entry paths (S1-52 P1g, item 5).
    pub(crate) fn paths(&self) -> &[(ObjId, Vec<ifpdf_inks::walk::Step>)] {
        &self.paths
    }

    /// The write (item 5) in the `run` transaction after the streams and the annotations step: the
    /// holders are a traversal of the current state, the write is a `put` of the nearest indirect
    /// object; the numbers of `Report` (item 7) — only what is reachable.
    pub(crate) fn commit(
        &self,
        edit: &mut PageEdit<'_>,
    ) -> Result<(AnnotationEntries, Vec<Warning>), ifpdf_model::Error> {
        let over = || {
            ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Limit,
                "annotation entries write: work limit exceeded",
            )
        };
        let mut report = AnnotationEntries::default();
        let mut redact: Vec<String> = Vec::new();
        let mut puts: Vec<(ObjId, Object)> = Vec::new();
        {
            let batch: &ifpdf_model::Batch<'_> = edit.batch();
            let get = |id: ObjId| body(batch.get(id));
            let (walk, _) = walk(
                &get,
                &self.pages,
                batch.store().root(),
                self.depth,
                self.work,
            );
            if walk.over {
                return Err(over());
            }
            let mut work = walk.work;
            report.malformed += walk.malformed;
            let mut by: BTreeMap<ObjId, Vec<(&[Step], &Holder)>> = BTreeMap::new();
            for ((id, path), holder) in &walk.holders {
                by.entry(*id).or_default().push((path, holder));
            }
            for (id, list) in by {
                let Some(original) = get(id) else {
                    continue;
                };
                let mut object = original.clone();
                for (path, holder) in list {
                    if !work.tick(1 + path.len() as u64) {
                        return Err(over());
                    }
                    let role = holder.role;
                    let at: At = (id, path.to_vec());
                    let mut mk_written = false;
                    let mut exceeded = false;
                    update(&mut object, path, &mut |dict| {
                        if role.annotation || role.field {
                            for name in [&b"DS"[..], b"RC", b"RV"] {
                                report.rich += usize::from(dict.contains_key(name));
                            }
                        }
                        if role.annotation
                            && subtype_is(dict, b"Redact")
                            && dict.contains_key(b"IC")
                            && self.model != Model::Rgb
                        {
                            report.redact_ic += 1;
                            redact.push(place(&at, b"IC"));
                        }
                        for (name, shape) in entries(role, dict) {
                            if !work.tick(1) {
                                exceeded = true;
                                return;
                            }
                            let Some(current) = dict.get(name) else {
                                continue;
                            };
                            let Some(value) = resolve(&get, current) else {
                                report.malformed += 1;
                                continue;
                            };
                            let Some(translated) =
                                key(shape, &value).and_then(|k| self.map.get(&k))
                            else {
                                continue;
                            };
                            report.malformed += translated.malformed;
                            let Some(new) = &translated.new else {
                                continue;
                            };
                            if *new == value {
                                continue;
                            }
                            dict.insert(Name::new(name), new.clone());
                            match name {
                                b"DA" => report.written_da += 1,
                                b"C" => report.written_c += 1,
                                b"IC" => report.written_ic += 1,
                                _ => mk_written = true,
                            }
                        }
                    });
                    if exceeded {
                        return Err(over());
                    }
                    report.written_mk += usize::from(mk_written);
                }
                if object != original {
                    puts.push((id, object));
                }
            }
        }
        for (id, object) in puts {
            edit.batch().put(id, Put::Object(object))?;
        }
        let mut warnings = Vec::new();
        if !redact.is_empty() {
            warnings.push(Warning {
                code: code::REDACT_IC.to_string(),
                message: format!(
                    "{} Redact /IC left in DeviceRGB (ISO 32000-2 table 195)",
                    redact.len()
                ),
                places: redact,
            });
        }
        Ok((report, warnings))
    }
}

/// The dictionary of the stream `id`.
fn stream_dict(doc: &Document, value: &Object) -> Option<Dict> {
    let id = value.as_ref_id()?;
    match &doc.get(id).ok()??.body {
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(_) => None,
    }
}

/// The `/Resources` of the widget's current `/AP /N` appearance: a stream or the `/AS` state.
fn appearance_resources(doc: &Document, get: &Get<'_>, widget: &Dict) -> Option<Object> {
    let Some(Object::Dict(ap)) = widget.get(b"AP").and_then(|ap| resolve(get, ap)) else {
        return None;
    };
    let normal = ap.get(b"N")?;
    let stream = match stream_dict(doc, normal) {
        Some(dict) => dict,
        None => {
            let Some(Object::Dict(states)) = resolve(get, normal) else {
                return None;
            };
            let state = widget.get(b"AS").and_then(Object::as_name)?;
            stream_dict(doc, states.get(state)?)?
        }
    };
    stream.get(b"Resources").cloned()
}

/// The refusal of `/NeedAppearances true` (item 6): for some widget an appearance rebuilt by the
/// reader would give a colour outside the model. `translate` — `annotation_colors`. A climb by
/// `/Parent` deeper than `depth` and work beyond `work.limit` — `pdf.limit`.
pub(crate) fn appearances_refused(
    doc: &Document,
    colors: &mut Colors<'_>,
    translate: bool,
    depth: usize,
    work: &mut Work,
) -> Result<bool, Error> {
    let get = |id: ObjId| body(doc.get(id));
    let pages = page_ids(doc)?;
    let (walk, form) = walk(&get, &pages, doc.store().root(), depth, *work);
    *work = walk.work;
    if walk.over {
        work.check(0)?;
    }
    if let Some(place) = walk.too_deep {
        return Err(Error::new(code::LIMIT, "field tree depth exceeds limit").with_places([place]));
    }
    let form_da = form.as_ref().and_then(|f| f.get(b"DA")).cloned();
    let dr = defaults_of(&get, form.as_ref().and_then(|f| f.get(b"DR")));
    for (at, holder) in &walk.holders {
        let widget = &holder.dict;
        work.check(1)?;
        if !subtype_is(widget, b"Widget") {
            continue;
        }
        // The chain: the widget, then its ancestors by `/Parent` (a repeat ends the climb).
        let mut chain: Vec<Dict> = vec![widget.clone()];
        // The link is not a `/DA` holder: its `/DA` is not written even at `true` (an ancestor by
        // `/Parent` outside the `/Fields` tree).
        let mut unwritten: Vec<bool> = vec![false];
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        if at.1.is_empty() {
            seen.insert(at.0);
        }
        let mut current = widget.clone();
        while let Some(parent) = current.get(b"Parent") {
            if let Object::Ref(id) = parent
                && !seen.insert(*id)
            {
                break;
            }
            if chain.len() > depth {
                return Err(Error::new(code::LIMIT, "field /Parent depth exceeds limit")
                    .with_places([place(at, b"Parent")]));
            }
            work.check(1)?;
            let Some(Object::Dict(dict)) = resolve(&get, parent) else {
                break;
            };
            let held = match parent {
                Object::Ref(id) => walk.holders.get(&(*id, Vec::new())).is_some_and(|h| {
                    entries(h.role, &h.dict)
                        .iter()
                        .any(|(name, _)| *name == b"DA")
                }),
                _ => false,
            };
            unwritten.push(!held);
            chain.push(dict.clone());
            current = dict;
        }
        let inherited = |name: &[u8]| chain.iter().find_map(|d| d.get(name)).cloned();
        let da_unwritten = chain
            .iter()
            .zip(&unwritten)
            .find(|(d, _)| d.contains_key(b"DA"))
            .is_some_and(|(_, unwritten)| *unwritten);
        let da = inherited(b"DA")
            .or_else(|| form_da.clone())
            .and_then(|v| resolve(&get, &v));
        let ff = inherited(b"Ff")
            .and_then(|v| resolve(&get, &v))
            .and_then(|v| v.as_int())
            .unwrap_or(0);
        // Bit 26 (RichText) of `/Ff` (Table 231); `/DS`, `/RV` (Table 228).
        if ff & (1 << 25) != 0 || widget.contains_key(b"DS") || widget.contains_key(b"RV") {
            return Ok(true);
        }
        // `/AA /F` of the widget or an ancestor (Table 199; §12.6.3).
        let format = chain.iter().any(|d| {
            matches!(
                d.get(b"AA").and_then(|aa| resolve(&get, aa)),
                Some(Object::Dict(aa)) if aa.contains_key(b"F")
            )
        });
        if format {
            return Ok(true);
        }
        let mut defaults = dr.clone();
        defaults.extend(defaults_of(
            &get,
            appearance_resources(doc, &get, widget).as_ref(),
        ));
        let mut families: BTreeSet<usize> = BTreeSet::new();
        let mut translated = false;
        if let Some(Object::Str(bytes)) = &da {
            let parsed = parse_da(bytes);
            work.check(parsed.tokens)?;
            if parsed.broken || parsed.refused.is_some() {
                return Ok(true);
            }
            let da_translated = parsed
                .ops
                .iter()
                .any(|op| op.components.is_some() && translates(colors, op.family));
            if da_unwritten && da_translated {
                return Ok(true);
            }
            translated |= da_translated;
            families.extend(da_families(colors, &parsed));
        }
        if let Some(Object::Dict(mk)) = widget.get(b"MK").and_then(|mk| resolve(&get, mk)) {
            // `/I`, `/RI`, `/IX` — icons (Table 192).
            if [&b"I"[..], b"RI", b"IX"].iter().any(|k| mk.contains_key(k)) {
                return Ok(true);
            }
            for name in [&b"BC"[..], b"BG"] {
                if let Some(value) = mk.get(name).and_then(|v| resolve(&get, v)) {
                    if let Some(components) = array_components(&value) {
                        translated |=
                            !components.is_empty() && translates(colors, components.len());
                    }
                    families.extend(array_families(colors, &value));
                }
            }
        }
        if !translate && translated {
            return Ok(true);
        }
        if families.iter().any(|f| defaults.contains(f)) {
            return Ok(true);
        }
    }
    Ok(false)
}
