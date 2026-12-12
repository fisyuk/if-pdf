//! Editing the page tree and the attributes of a leaf (brief S1-26, R3, R5–R8, R16, R17).
//!
//! Each method is one [`Document::batch`]: one full rebuild of the open view per call, an error
//! rolls back the whole call. Only the touched objects change: `/Kids` and `/Count` of the nodes on
//! the path, `/Parent` and the inheritable attributes of the moved pages, the keys of the edited
//! pages. Objects are not freed (decisions 2026-11-27, 2026-11-30).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{
    Body, Dict, Error, ErrorKind, Name, ObjId, Object, Put, Real, Store, Version, Warning,
};

use super::Batch;
use crate::document::Document;
use crate::page::{BoxKind, Page, Rect};
use crate::read::number;
use crate::tree::{ATTRIBUTES, CROP, MEDIA, Pass, RESOURCES, ROTATE, Raw, Tree, pass};
use crate::value::{Target, navigate};

/// A new empty page (R5): boxes, rotation. The engine does not set `/UserUnit` (S1-63: as in gs,
/// setting it is a product step), it only removes it ([`Document::remove_user_units`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSpec {
    pub media: Rect,
    pub crop: Option<Rect>,
    pub bleed: Option<Rect>,
    pub trim: Option<Rect>,
    pub art: Option<Rect>,
    /// A multiple of 90; written as `rem_euclid(360)`, 0 — without the key.
    pub rotate: i64,
}

impl PageSpec {
    /// A page with a single MediaBox.
    pub fn new(media: Rect) -> PageSpec {
        PageSpec {
            media,
            crop: None,
            bleed: None,
            trim: None,
            art: None,
            rotate: 0,
        }
    }
}

/// The result of removing pages or an annotation: `edit.*` warnings (R6, R13).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Removed {
    pub warnings: Vec<Warning>,
}

/// The result of an edit: `edit.*` warnings (R16).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edited {
    pub warnings: Vec<Warning>,
}

/// Content edit parameters (R15).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditOptions {
    /// The edit date by §7.9.4 (`D:YYYYMMDDHHmmSSOHH'mm`) from the operation ticket.
    pub modified: Option<Vec<u8>>,
}

/// An edit call error (R16).
pub(crate) fn argument(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Argument, message)
}

pub(super) fn unsupported(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Unsupported,
        message: message.into(),
        object,
        offset: None,
    }
}

pub(super) fn malformed(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: message.into(),
        object,
        offset: None,
    }
}

pub(crate) fn edit_warning(code: &'static str, object: Option<ObjId>, text: String) -> Warning {
    Warning {
        code,
        text,
        object,
        offset: None,
    }
}

/// A box number or `/UserUnit` (R17): an integer in `i32` — `Int`, otherwise the shortest `Real`.
pub(crate) fn number_object(value: f64) -> Result<Object, Error> {
    if value.fract() == 0.0 && value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX) {
        Ok(Object::Int(value as i64))
    } else {
        Real::new(value).map(Object::Real)
    }
}

/// A rectangle `[left bottom right top]`, normalized.
pub(crate) fn rect_object(rect: &Rect) -> Result<Object, Error> {
    let rect = normalized(rect);
    Ok(Object::Array(vec![
        number_object(rect.left)?,
        number_object(rect.bottom)?,
        number_object(rect.right)?,
        number_object(rect.top)?,
    ]))
}

fn normalized(rect: &Rect) -> Rect {
    Rect {
        left: rect.left.min(rect.right),
        bottom: rect.bottom.min(rect.top),
        right: rect.left.max(rect.right),
        top: rect.bottom.max(rect.top),
    }
}

fn finite(rect: &Rect) -> bool {
    [rect.left, rect.bottom, rect.right, rect.top]
        .iter()
        .all(|value| value.is_finite())
}

fn empty_area(rect: &Rect) -> bool {
    rect.left == rect.right || rect.bottom == rect.top
}

/// A box goes beyond the MediaBox (§14.11.2.1).
fn outside(rect: &Rect, media: &Rect) -> bool {
    let rect = normalized(rect);
    rect.left < media.left
        || rect.bottom < media.bottom
        || rect.right > media.right
        || rect.top > media.top
}

const V13: Version = Version { major: 1, minor: 3 };

/// The tree shape for editing: parents, repeats, the leaves of nodes.
pub(crate) struct Shape<'t> {
    tree: &'t Tree,
    /// The first node whose `/Kids` holds the entry.
    parent: Vec<Option<usize>>,
    /// The place of an entry in the `/Kids` of the first node (diff review of part 1, item 3: the
    /// search for a place for each page was quadratic).
    place: Vec<Option<usize>>,
    /// How many times a page stands among the pages of the document.
    occurrences: Vec<u32>,
    /// Leaves with repeats under an entry (a page — 1).
    leaves: Vec<usize>,
}

impl<'t> Shape<'t> {
    pub(crate) fn new(tree: &'t Tree) -> Shape<'t> {
        let n = tree.records.len();
        let mut parent = vec![None; n];
        let mut place = vec![None; n];
        for (node, kids) in tree.kids.iter().enumerate() {
            for (index, &kid) in kids.iter().flatten().enumerate() {
                if let Some(slot) = parent.get_mut(kid)
                    && slot.is_none()
                {
                    *slot = Some(node);
                    if let Some(at) = place.get_mut(kid) {
                        *at = Some(index);
                    }
                }
            }
        }
        let mut occurrences = vec![0u32; n];
        for page in &tree.pages {
            if let Some(slot) = occurrences.get_mut(page.record) {
                *slot = slot.saturating_add(1);
            }
        }
        // Leaves: a depth-first walk without recursion, a node closes after its children. There are
        // no cycles — open does not let them pass.
        let mut leaves = vec![0usize; n];
        let mut done = vec![false; n];
        let mut stack = vec![(0usize, false)];
        while let Some((record, closing)) = stack.pop() {
            if done.get(record).copied().unwrap_or(true) {
                continue;
            }
            match tree.kids.get(record) {
                Some(Some(kids)) if !closing => {
                    stack.push((record, true));
                    stack.extend(
                        kids.iter()
                            .filter(|kid| !done.get(**kid).copied().unwrap_or(true))
                            .map(|kid| (*kid, false)),
                    );
                }
                Some(Some(kids)) => {
                    let sum = kids
                        .iter()
                        .map(|kid| leaves.get(*kid).copied().unwrap_or(0))
                        .fold(0usize, usize::saturating_add);
                    if let Some(slot) = leaves.get_mut(record) {
                        *slot = sum;
                    }
                    if let Some(slot) = done.get_mut(record) {
                        *slot = true;
                    }
                }
                _ => {
                    if let Some(slot) = leaves.get_mut(record) {
                        *slot = 1;
                    }
                    if let Some(slot) = done.get_mut(record) {
                        *slot = true;
                    }
                }
            }
        }
        Shape {
            tree,
            parent,
            place,
            occurrences,
            leaves,
        }
    }

    /// The entry of page `number` and its object number: a page standing in the tree more than
    /// once, and a page dictionary directly in `/Kids` — `Unsupported` (R5).
    pub(crate) fn page(&self, number: usize) -> Result<(usize, ObjId), Error> {
        let entry = number
            .checked_sub(1)
            .and_then(|index| self.tree.pages.get(index))
            .ok_or_else(|| {
                argument(format!(
                    "page number {number} is outside 1..={}",
                    self.tree.pages.len()
                ))
            })?;
        let record = self
            .tree
            .records
            .get(entry.record)
            .ok_or_else(|| malformed(None, "no page entry"))?;
        let Some(id) = record.id() else {
            return Err(unsupported(
                Some(record.holder),
                format!(
                    "dictionary of page {number} is direct in /Kids: the edit is not supported"
                ),
            ));
        };
        if self.occurrences.get(entry.record).copied().unwrap_or(0) > 1 {
            return Err(unsupported(
                Some(id),
                format!(
                    "page {number} stands in the tree more than once: the edit is not supported"
                ),
            ));
        }
        Ok((entry.record, id))
    }

    /// The entry, object number and own slot of page `number`, an occurrence of a page object that
    /// stands in the tree more than once with equal values (S1-143 D3): `None` for any other page,
    /// for an object whose values differ on its paths (S1-119 D1), and for an occurrence whose
    /// slot is shared ([`Slot::shared`]).
    fn equal_repeat(&self, number: usize, slots: &[Slot]) -> Option<(usize, ObjId, Slot)> {
        let index = number.checked_sub(1)?;
        let record = self.tree.pages.get(index)?.record;
        let id = self.tree.records.get(record)?.id()?;
        let slot = *slots.get(index)?;
        let repeated = self.occurrences.get(record).is_some_and(|count| *count > 1);
        (repeated && !self.tree.repeats.contains_key(&record) && !slot.shared)
            .then_some((record, id, slot))
    }

    /// The page's node.
    pub(crate) fn parent_of(&self, record: usize) -> Result<usize, Error> {
        self.parent
            .get(record)
            .copied()
            .flatten()
            .ok_or_else(|| malformed(None, "the page has no node in the tree"))
    }

    /// The place of the entry in the `/Kids` of its node ([`Shape::parent_of`]).
    fn place_of(&self, record: usize) -> Result<usize, Error> {
        self.place
            .get(record)
            .copied()
            .flatten()
            .ok_or_else(|| malformed(None, "no entry in /Kids of its node"))
    }

    /// The object number of a node: a node that is a direct dictionary (the root in the catalog or
    /// a dictionary in `/Kids`) — `Unsupported`.
    fn node_id(&self, node: usize) -> Result<ObjId, Error> {
        let record = self
            .tree
            .records
            .get(node)
            .ok_or_else(|| malformed(None, "no node entry"))?;
        record.id().ok_or_else(|| {
            unsupported(
                Some(record.holder),
                "page tree node is a direct dictionary: editing the tree is not supported",
            )
        })
    }

    /// A node and its ancestors up to the root.
    fn chain(&self, node: usize) -> Vec<usize> {
        let mut chain = vec![node];
        let mut current = node;
        while let Some(parent) = self.parent.get(current).copied().flatten() {
            if chain.len() > self.tree.records.len() {
                break;
            }
            chain.push(parent);
            current = parent;
        }
        chain
    }

    /// The nearest entry of the chain `node` that holds the key `key` with a value that is not
    /// passed (Table 30, §7.7.3.4; S1-103 P1, P4): the entry a page under `node` takes, as
    /// [`Page`] does. `store` judges a reference outside the objects read at open (`/Resources`).
    pub(crate) fn source(&self, node: usize, key: usize, store: &Store) -> Option<usize> {
        self.chain(node)
            .into_iter()
            .find(|record| self.holds(*record, key, store))
    }

    /// Whether the chain `node` gives the attribute: [`Shape::source`] finds an entry.
    pub(crate) fn gives(&self, node: usize, key: usize, store: &Store) -> bool {
        self.source(node, key, store).is_some()
    }

    /// Whether the entry `record` holds the key `key` with a value that is not passed.
    fn holds(&self, record: usize, key: usize, store: &Store) -> bool {
        self.raw(record, key)
            .is_some_and(|raw| pass(raw, &self.tree.derefs, store) == Pass::Holds)
    }

    fn raw(&self, record: usize, key: usize) -> Option<&Raw> {
        self.tree.records.get(record)?.attrs.get(key)
    }

    fn leaves(&self, record: usize) -> usize {
        self.leaves.get(record).copied().unwrap_or(0)
    }

    fn kids(&self, node: usize) -> &[usize] {
        self.tree
            .kids
            .get(node)
            .and_then(Option::as_deref)
            .unwrap_or(&[])
    }
}

/// One occurrence of a page in the tree (S1-143 D3): the node whose `/Kids` holds it, its place
/// there, and whether that node or an ancestor on its path stands in the tree more than once, so
/// that its slot is shared by other pages.
#[derive(Clone, Copy, Debug)]
struct Slot {
    node: usize,
    index: usize,
    shared: bool,
}

/// The [`Slot`] of each page in walk order: the walk of the tree view's `/Kids` with repeats, as
/// the page list is made, so slot `i` is page `i + 1`.
fn slots(tree: &Tree) -> Vec<Slot> {
    let mut stands = vec![0u32; tree.records.len()];
    for kid in tree.kids.iter().flatten().flatten() {
        if let Some(count) = stands.get_mut(*kid) {
            *count = count.saturating_add(1);
        }
    }
    let twice = |record: usize| stands.get(record).is_some_and(|count| *count > 1);
    let mut slots = Vec::with_capacity(tree.pages.len());
    let mut stack = vec![(0usize, 0usize, false)];
    while let Some(top) = stack.last_mut() {
        let (node, index, shared) = *top;
        let kids = tree
            .kids
            .get(node)
            .and_then(Option::as_deref)
            .unwrap_or(&[]);
        let Some(&kid) = kids.get(index) else {
            stack.pop();
            continue;
        };
        top.1 += 1;
        match tree.kids.get(kid) {
            Some(Some(_)) => stack.push((kid, 0, shared || twice(kid))),
            _ => slots.push(Slot {
                node,
                index,
                shared,
            }),
        }
    }
    slots
}

/// The dictionary of object `id`.
pub(super) fn dict_of(doc: &Document, id: ObjId) -> Result<Dict, Error> {
    match doc.store.get(id)?.as_deref().map(|parsed| &parsed.body) {
        Some(Body::Object(Object::Dict(dict))) => Ok(dict.clone()),
        _ => Err(malformed(
            Some(id),
            format!("object {} is not a dictionary", number(id)),
        )),
    }
}

/// The refusal of a page tree edit that rewrites `/Kids` or `/Count` of a tree holding skipped
/// `/Kids` items (S1-157 D1 (b)): the view's slots do not match the raw arrays there.
pub(crate) fn null_kids_refusal(doc: &Document) -> Result<(), Error> {
    match doc.null_kids().first() {
        Some(&(node, count)) => Err(unsupported(
            Some(node),
            format!(
                "page tree: node {} holds {count} null /Kids items: drop them first \
                 (Document::drop_null_kids)",
                number(node)
            ),
        )),
        None => Ok(()),
    }
}

/// The object at the end of the reference chain of `id` (S1-131 D1); a loop refuses (D4).
fn chain_end(doc: &Document, id: ObjId) -> Result<ObjId, Error> {
    match doc.follow(id)? {
        crate::document::Chain::End(end) => Ok(end),
        crate::document::Chain::Loop(at) => Err(malformed(
            Some(id),
            format!(
                "/Kids refers to a reference chain that loops at object {}",
                number(at)
            ),
        )),
    }
}

/// The `/Kids` items of a node (a direct array or by reference).
pub(super) fn kids_of(doc: &Document, id: ObjId, dict: &Dict) -> Result<Vec<Object>, Error> {
    match dict.get(b"Kids") {
        Some(Object::Array(items)) => Ok(items.clone()),
        // Past a reference chain (S1-131 D1).
        Some(Object::Ref(target)) => match doc
            .store
            .get(chain_end(doc, *target)?)?
            .as_deref()
            .map(|p| &p.body)
        {
            Some(Body::Object(Object::Array(items))) => Ok(items.clone()),
            _ => Err(malformed(Some(id), "/Kids of the node is not an array")),
        },
        None => Ok(Vec::new()),
        Some(_) => Err(malformed(Some(id), "/Kids of the node is not an array")),
    }
}

/// The value of a tree entry's key as it lies in the file (a reference as a reference).
pub(crate) fn record_value(
    doc: &Document,
    record: usize,
    key: &[u8],
) -> Result<Option<Object>, Error> {
    let Some(record) = doc.tree.records.get(record) else {
        return Ok(None);
    };
    let Some(parsed) = doc.store.get(record.holder)? else {
        return Ok(None);
    };
    let dict = match navigate(&parsed, &record.path) {
        Some(Target::Object(Object::Dict(dict))) => dict,
        _ => return Ok(None),
    };
    Ok(dict.get(key).cloned())
}

fn page_of(doc: &Document, number: usize) -> Result<Page<'_>, Error> {
    doc.page(number).ok_or_else(|| {
        argument(format!(
            "page number {number} is outside 1..={}",
            doc.page_count()
        ))
    })?
}

fn check_range(number: usize, count: usize) -> Result<(), Error> {
    if number == 0 || number > count {
        return Err(argument(format!(
            "page number {number} is outside 1..={count}"
        )));
    }
    Ok(())
}

/// Numbers without repeats and in range.
fn distinct(numbers: &[usize], count: usize) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for &number in numbers {
        check_range(number, count)?;
        if !seen.insert(number) {
            return Err(argument(format!("page {number} is in the list twice")));
        }
    }
    Ok(())
}

/// The former effective value of the page attribute `key`, if along the chain `node` it is
/// different (R5): the key and the value for the page dictionary.
fn keep_attribute(
    doc: &Document,
    shape: &Shape<'_>,
    page: &Page<'_>,
    record: usize,
    node: usize,
    key: usize,
) -> Result<Option<(Name, Object)>, Error> {
    // The page's own entry holds the value only when it is not passed: over a passed one the
    // inherited value is written (S1-103 P4).
    let store = &doc.store;
    if shape.holds(record, key, store) {
        return Ok(None);
    }
    let old_node = shape.parent_of(record)?;
    let old = shape.source(old_node, key, store);
    let new = shape.source(node, key, store);
    if old == new {
        return Ok(None);
    }
    if let (Some(a), Some(b)) = (old, new)
        && let (Some(Raw::Value(x)), Some(Raw::Value(y))) = (shape.raw(a, key), shape.raw(b, key))
        && x == y
    {
        return Ok(None);
    }
    let name = ATTRIBUTES.get(key).copied().unwrap_or_default();
    let value = match key {
        ROTATE => Object::Int(i64::from(page.rotate())),
        CROP if old.is_none() => rect_object(&page.media_box())?,
        RESOURCES if old.is_none() => Object::Dict(Dict::default()),
        _ => {
            let source = old.ok_or_else(|| malformed(page.id(), format!("no /{name}")))?;
            record_value(doc, source, name.as_bytes())?
                .ok_or_else(|| malformed(page.id(), format!("no /{name} in the source")))?
        }
    };
    Ok(Some((Name::new(name), value)))
}

/// Editing page dictionaries in one `batch`: (page, new dictionary); one equal to the former is not
/// written.
fn put_dicts(
    doc: &mut Document,
    dicts: Vec<(ObjId, Dict)>,
    versions: &[Version],
) -> Result<(), Error> {
    doc.batch(|batch| {
        for version in versions {
            batch.require_version(*version);
        }
        for (id, dict) in dicts {
            batch.put(id, Put::Object(Object::Dict(dict)))?;
        }
        Ok(())
    })
}

impl Document {
    /// Page boxes in one call (R7): `Some` — an array into the page dictionary, `None` — the key is
    /// removed (for CropBox with an ancestor's CropBox the effective MediaBox is written; for
    /// MediaBox — `edit.argument`). A (page, box) pair twice, a non-finite number, a MediaBox of
    /// zero area — `edit.argument`; a box outside the MediaBox or of zero area —
    /// `edit.box_outside_media`. One view rebuild per call.
    pub fn set_boxes(&mut self, edits: &[(usize, BoxKind, Option<Rect>)]) -> Result<Edited, Error> {
        let count = self.page_count();
        let mut seen = BTreeSet::new();
        let mut grouped: BTreeMap<usize, Vec<(BoxKind, Option<Rect>)>> = BTreeMap::new();
        for (page, kind, value) in edits {
            check_range(*page, count)?;
            if !seen.insert((*page, *kind)) {
                return Err(argument(format!(
                    "/{} of page {page} is in the list twice",
                    kind.key()
                )));
            }
            match value {
                Some(rect) if !finite(rect) => {
                    return Err(argument(format!(
                        "/{} of page {page}: the number is not finite",
                        kind.key()
                    )));
                }
                Some(rect) if *kind == BoxKind::Media && empty_area(rect) => {
                    return Err(argument(format!("/MediaBox of page {page} has zero area")));
                }
                None if *kind == BoxKind::Media => {
                    return Err(argument(format!(
                        "/MediaBox of page {page} is required: it cannot be removed"
                    )));
                }
                _ => {}
            }
            grouped.entry(*page).or_default().push((*kind, *value));
        }
        let shape = Shape::new(&self.tree);
        let mut dicts = Vec::new();
        let mut warnings = Vec::new();
        let mut versions = Vec::new();
        for (number, list) in grouped {
            let (record, id) = shape.page(number)?;
            let page = page_of(self, number)?;
            let media = list
                .iter()
                .find_map(|(kind, value)| (*kind == BoxKind::Media).then_some(*value).flatten())
                .map_or_else(|| page.media_box(), |rect| normalized(&rect));
            let before = dict_of(self, id)?;
            let mut dict = before.clone();
            let mut version = None;
            for (kind, value) in list {
                let key = kind.key();
                match value {
                    Some(rect) => {
                        dict.insert(Name::new(key), rect_object(&rect)?);
                        if matches!(kind, BoxKind::Bleed | BoxKind::Trim | BoxKind::Art) {
                            version = Some(V13);
                        }
                        if kind != BoxKind::Media && (outside(&rect, &media) || empty_area(&rect)) {
                            warnings.push(edit_warning(
                                "edit.box_outside_media",
                                Some(id),
                                format!(
                                    "/{key} of page {number} goes beyond MediaBox or has zero area: the intersection with MediaBox applies (ISO 32000-1 §14.11.2.1)"
                                ),
                            ));
                        }
                    }
                    // CropBox with an ancestor's CropBox — replaced in place (R17), otherwise the
                    // key is removed (diff review of part 1, item 5).
                    None if kind == BoxKind::Crop
                        && shape.gives(shape.parent_of(record)?, CROP, &self.store) =>
                    {
                        dict.insert(Name::new(key), rect_object(&media)?);
                    }
                    None => {
                        dict.remove(key.as_bytes());
                    }
                }
            }
            // The version grows only together with a dictionary edit (diff review of part 1, item
            // 6).
            if dict != before {
                versions.extend(version);
                dicts.push((id, dict));
            }
        }
        put_dicts(self, dicts, &versions)?;
        Ok(Edited { warnings })
    }

    /// One box with one value on a list of pages ([`Document::set_boxes`]).
    pub fn set_box(
        &mut self,
        pages: &[usize],
        kind: BoxKind,
        value: Option<Rect>,
    ) -> Result<Edited, Error> {
        let edits: Vec<_> = pages.iter().map(|page| (*page, kind, value)).collect();
        self.set_boxes(&edits)
    }

    /// Remove `/UserUnit` from pages (R7; `-dNoUserUnit` of gs): a page without the key — no edit;
    /// a repeated page — `edit.argument`. Setting `/UserUnit` is not the engine's (S1-63).
    pub fn remove_user_units(&mut self, pages: &[usize]) -> Result<Edited, Error> {
        let count = self.page_count();
        distinct(pages, count)?;
        let shape = Shape::new(&self.tree);
        let mut dicts = Vec::new();
        for number in pages {
            let (_, id) = shape.page(*number)?;
            let mut dict = dict_of(self, id)?;
            if dict.remove(b"UserUnit").is_some() {
                dicts.push((id, dict));
            }
        }
        put_dicts(self, dicts, &[])?;
        Ok(Edited::default())
    }

    /// The `/Rotate` of pages (R8): a multiple of 90, written as `rem_euclid(360)`; 0 with no
    /// `/Rotate` in the ancestors — the key is removed, with an ancestor's `/Rotate` — 0 is
    /// written. Only the flag is turned: content, boxes and annotations are not touched.
    pub fn set_rotations(&mut self, edits: &[(usize, i64)]) -> Result<Edited, Error> {
        let count = self.page_count();
        let numbers: Vec<usize> = edits.iter().map(|(page, _)| *page).collect();
        distinct(&numbers, count)?;
        for (page, degrees) in edits {
            if degrees % 90 != 0 {
                return Err(argument(format!(
                    "/Rotate of page {page}: {degrees} is not a multiple of 90"
                )));
            }
        }
        let shape = Shape::new(&self.tree);
        let mut dicts = Vec::new();
        for (number, degrees) in edits {
            let (record, id) = shape.page(*number)?;
            let degrees = degrees.rem_euclid(360);
            let before = dict_of(self, id)?;
            let mut dict = before.clone();
            if degrees == 0 && !shape.gives(shape.parent_of(record)?, ROTATE, &self.store) {
                dict.remove(b"Rotate");
            } else {
                dict.insert(Name::new("Rotate"), Object::Int(degrees));
            }
            if dict != before {
                dicts.push((id, dict));
            }
        }
        put_dicts(self, dicts, &[])?;
        Ok(Edited::default())
    }

    /// One angle on a list of pages ([`Document::set_rotations`]).
    pub fn set_rotate(&mut self, pages: &[usize], degrees: i64) -> Result<Edited, Error> {
        let edits: Vec<_> = pages.iter().map(|page| (*page, degrees)).collect();
        self.set_rotations(&edits)
    }

    /// Turn pages clockwise by `quarter_turns` quarters from the effective rotation
    /// ([`Page::rotate`], the gs rule): the new `/Rotate` is the previous one plus 90° per quarter,
    /// modulo 360 (R8; the basis is the product log).
    pub fn rotate(&mut self, pages: &[usize], quarter_turns: i32) -> Result<Edited, Error> {
        distinct(pages, self.page_count())?;
        let mut edits = Vec::with_capacity(pages.len());
        for &number in pages {
            let current = page_of(self, number)?.rotate();
            let degrees = (i64::from(current) + 90 * i64::from(quarter_turns)).rem_euclid(360);
            edits.push((number, degrees));
        }
        self.set_rotations(&edits)
    }

    /// Insert empty pages with numbers `at…at+n−1` (R5): before page `at` into its node, with `at =
    /// page_count()+1` — after the last one into its node. The numbers of the new objects are the
    /// page dictionaries in the order of `specs`.
    pub fn insert_pages(&mut self, at: usize, specs: &[PageSpec]) -> Result<Vec<ObjId>, Error> {
        let count = self.page_count();
        if at == 0 || at > count + 1 {
            return Err(argument(format!(
                "insertion place {at} is outside 1..={}",
                count + 1
            )));
        }
        let mut versions = Vec::new();
        for (index, spec) in specs.iter().enumerate() {
            let boxes = [Some(spec.media), spec.crop, spec.bleed, spec.trim, spec.art];
            if boxes.iter().flatten().any(|rect| !finite(rect)) {
                return Err(argument(format!(
                    "new page {}: box number is not finite",
                    index + 1
                )));
            }
            if empty_area(&spec.media) {
                return Err(argument(format!(
                    "new page {}: MediaBox has zero area",
                    index + 1
                )));
            }
            if spec.rotate % 90 != 0 {
                return Err(argument(format!(
                    "new page {}: /Rotate {} is not a multiple of 90",
                    index + 1,
                    spec.rotate
                )));
            }
            if spec.bleed.is_some() || spec.trim.is_some() || spec.art.is_some() {
                versions.push(V13);
            }
        }
        if specs.is_empty() {
            return Ok(Vec::new());
        }
        let plan = plan_insert(self, at)?;
        let mut pages = Vec::with_capacity(specs.len());
        for spec in specs {
            pages.push(new_page(spec, plan.node, plan.crop, plan.rotate)?);
        }
        self.batch(|batch| {
            for version in &versions {
                batch.require_version(*version);
            }
            let mut ids = Vec::with_capacity(pages.len());
            for page in pages {
                ids.push(batch.add(Put::Object(Object::Dict(page)))?);
            }
            write_nodes(batch, plan, &ids)?;
            Ok(ids)
        })
    }

    /// Delete pages (R5, R6): the page leaves the `/Kids` of its node, an emptied node leaves the
    /// `/Kids` of its own node (the root stays); objects are not freed. Delete all — `Unsupported`;
    /// a repeated number — `edit.argument`. The warnings: references to deleted pages, widgets,
    /// `/PageLabels`. A removed page is read by its dictionary alone ([`Document::page_dict`]): no
    /// box of it is read (S1-143 D1).
    ///
    /// An occurrence of a page object that stands in the tree more than once with equal values
    /// leaves its own slot of `/Kids`, and `/Count` drops along its own path (S1-143 D3). The
    /// object counts as removed only once no occurrence of it stays; one that stays keeps its
    /// `/Parent` while that node still holds an occurrence of it, otherwise takes the node of its
    /// first remaining occurrence. Still `Unsupported`: an occurrence of an object whose values
    /// differ on its paths ([`Document::split_repeated_pages`] first), and one whose node or an
    /// ancestor on its path stands in the tree more than once.
    pub fn remove_pages(&mut self, numbers: &[usize]) -> Result<Removed, Error> {
        let count = self.page_count();
        distinct(numbers, count)?;
        if numbers.is_empty() {
            return Ok(Removed::default());
        }
        if numbers.len() >= count {
            return Err(unsupported(
                None,
                "all pages cannot be removed: a document without pages is not written",
            ));
        }
        null_kids_refusal(self)?;
        let shape = Shape::new(&self.tree);
        // A page → its number before removal; a node → the numbers of the children that leave.
        let mut removed: BTreeMap<ObjId, usize> = BTreeMap::new();
        let mut lost: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let mut delta: BTreeMap<usize, usize> = BTreeMap::new();
        // An occurrence of an equal repeat leaves its own slot (S1-143 D3): the page object's
        // entry → its object number and the numbers of its occurrences that leave.
        let mut slots: Option<Vec<Slot>> = None;
        let mut repeats: BTreeMap<usize, (ObjId, BTreeSet<usize>)> = BTreeMap::new();
        for &number in numbers {
            let (node, index) = match shape.page(number) {
                Ok((record, id)) => {
                    removed.insert(id, number);
                    (shape.parent_of(record)?, shape.place_of(record)?)
                }
                Err(refusal) => {
                    let slots = slots.get_or_insert_with(|| self::slots(&self.tree));
                    let Some((record, id, slot)) = shape.equal_repeat(number, slots) else {
                        return Err(refusal);
                    };
                    repeats
                        .entry(record)
                        .or_insert((id, BTreeSet::new()))
                        .1
                        .insert(number);
                    (slot.node, slot.index)
                }
            };
            lost.entry(node).or_default().insert(index);
            for ancestor in shape.chain(node) {
                *delta.entry(ancestor).or_default() += 1;
            }
        }
        // Emptied nodes leave their nodes, until we reach the root.
        let mut gone: BTreeSet<usize> = BTreeSet::new();
        let mut queue: Vec<usize> = lost.keys().copied().collect();
        while let Some(node) = queue.pop() {
            if node == 0 || gone.contains(&node) {
                continue;
            }
            let kids = shape.kids(node).len();
            if lost.get(&node).map_or(0, BTreeSet::len) < kids {
                continue;
            }
            gone.insert(node);
            let parent = shape.parent_of(node)?;
            let index = shape.place_of(node)?;
            lost.entry(parent).or_default().insert(index);
            queue.push(parent);
        }
        let mut puts = Vec::new();
        // A page object of an equal repeat counts as removed once no occurrence of it stays (S1-143
        // D3). One that stays keeps its `/Parent` while that node still holds an occurrence of it;
        // otherwise it takes the node of its first remaining occurrence in page order (Table 31:
        // the immediate parent).
        let mut stays: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (record, (id, leaving)) in &repeats {
            let count = shape.occurrences.get(*record).copied().unwrap_or(0);
            match leaving.first() {
                Some(first) if leaving.len() >= count as usize => {
                    removed.insert(*id, *first);
                }
                _ => {
                    stays.insert(*record, Vec::new());
                }
            }
        }
        if let Some(slots) = slots.as_deref()
            && !stays.is_empty()
        {
            for (index, (page, slot)) in self.tree.pages.iter().zip(slots).enumerate() {
                if let Some(nodes) = stays.get_mut(&page.record)
                    && !repeats
                        .get(&page.record)
                        .is_some_and(|(_, leaving)| leaving.contains(&(index + 1)))
                {
                    nodes.push(slot.node);
                }
            }
        }
        for (record, nodes) in stays {
            let Some((id, _)) = repeats.get(&record) else {
                continue;
            };
            let mut dict = dict_of(self, *id)?;
            let parent = dict.get(b"Parent").and_then(Object::as_ref_id);
            let holds = nodes
                .iter()
                .any(|node| shape.node_id(*node).ok() == parent && parent.is_some());
            if let (false, Some(first)) = (holds, nodes.first()) {
                dict.insert(Name::new("Parent"), Object::Ref(shape.node_id(*first)?));
                puts.push((*id, dict));
            }
        }
        // The former indirect `/Kids` arrays of rewritten and departed nodes stay as objects in use
        // with references to the removed pages: the R6 pass does not count them (diff review of
        // part 1, item 1).
        let mut old_kids: BTreeSet<u32> = BTreeSet::new();
        for node in &gone {
            let id = shape.node_id(*node)?;
            if let Some(Object::Ref(kids)) = dict_of(self, id)?.get(b"Kids") {
                old_kids.insert(kids.num);
            }
        }
        for (node, removed_leaves) in &delta {
            if gone.contains(node) {
                continue;
            }
            let id = shape.node_id(*node)?;
            let mut dict = dict_of(self, id)?;
            if let Some(indices) = lost.get(node) {
                if let Some(Object::Ref(kids)) = dict.get(b"Kids") {
                    old_kids.insert(kids.num);
                }
                let items = kids_of(self, id, &dict)?
                    .into_iter()
                    .enumerate()
                    .filter(|(index, _)| !indices.contains(index))
                    .map(|(_, item)| item)
                    .collect();
                dict.insert(Name::new("Kids"), Object::Array(items));
            }
            let total = i64::try_from(shape.leaves(*node).saturating_sub(*removed_leaves))
                .map_err(|_| argument("too many pages"))?;
            dict.insert(Name::new("Count"), Object::Int(total));
            puts.push((id, dict));
        }
        // Nodes that left whole — the own subgraph of the removed pages.
        let mut skip: BTreeSet<u32> = gone
            .iter()
            .filter_map(|node| shape.node_id(*node).ok().map(|id| id.num))
            .collect();
        skip.extend(old_kids);
        let mut widgets = BTreeSet::new();
        for (&id, &number) in &removed {
            skip.insert(id.num);
            // The dictionary alone, not the page model: a removed page's boxes are not read
            // (S1-143 D1).
            let (page, _, _) = self.page_dict(number).ok_or_else(|| {
                argument(format!("page number {number} is outside 1..={count}"))
            })??;
            for annot in own_annotations(self, &page, &mut skip)? {
                if is_widget(self, annot) {
                    widgets.insert(number);
                }
            }
        }
        put_dicts(self, puts, &[])?;
        let mut warnings = references(self, &removed, &skip);
        for number in widgets {
            warnings.push(edit_warning(
                "edit.page_widgets",
                None,
                format!("widgets of removed page {number} stay /AcroForm fields"),
            ));
        }
        warnings.extend(page_labels(self));
        Ok(Removed { warnings })
    }

    /// Reorder pages (R5): page `order[i]` becomes the `i+1`-th. The shape of the tree does not
    /// change — the pages stand in the new order into the same slots in traversal order; a page
    /// that changed node keeps its effective inheritable attributes.
    pub fn reorder_pages(&mut self, order: &[usize]) -> Result<Edited, Error> {
        let count = self.page_count();
        if order.len() != count {
            return Err(argument(format!(
                "permutation of {} numbers, but {count} pages",
                order.len()
            )));
        }
        distinct(order, count)?;
        if order
            .iter()
            .enumerate()
            .all(|(index, page)| *page == index + 1)
        {
            return Ok(Edited::default());
        }
        null_kids_refusal(self)?;
        let shape = Shape::new(&self.tree);
        // Slots: (node, place in its `/Kids`) of the pages in walk order.
        let mut slots: Vec<(usize, usize)> = Vec::with_capacity(count);
        let mut stack = vec![(0usize, 0usize)];
        while let Some((node, next)) = stack.pop() {
            let kids = shape.kids(node);
            let Some(kid) = kids.get(next).copied() else {
                continue;
            };
            stack.push((node, next + 1));
            match self.tree.kids.get(kid) {
                Some(Some(_)) => stack.push((kid, 0)),
                _ => slots.push((node, next)),
            }
        }
        if slots.len() != count {
            return Err(malformed(None, "page slots are not as many as pages"));
        }
        let mut kids_edits: BTreeMap<usize, Vec<(usize, ObjId)>> = BTreeMap::new();
        let mut page_edits: Vec<(ObjId, Dict)> = Vec::new();
        for (slot, &number) in order.iter().enumerate() {
            if number == slot + 1 {
                continue;
            }
            let Some(&(node, index)) = slots.get(slot) else {
                continue;
            };
            shape.page(slot + 1)?;
            let (record, id) = shape.page(number)?;
            kids_edits.entry(node).or_default().push((index, id));
            let old_node = shape.parent_of(record)?;
            if old_node == node {
                continue;
            }
            let node_id = shape.node_id(node)?;
            let page = page_of(self, number)?;
            let before = dict_of(self, id)?;
            let mut dict = before.clone();
            dict.insert(Name::new("Parent"), Object::Ref(node_id));
            for key in [RESOURCES, MEDIA, CROP, ROTATE] {
                if let Some((name, value)) = keep_attribute(self, &shape, &page, record, node, key)?
                {
                    dict.insert(name, value);
                }
            }
            if dict != before {
                page_edits.push((id, dict));
            }
        }
        for (node, edits) in kids_edits {
            let id = shape.node_id(node)?;
            let mut dict = dict_of(self, id)?;
            let mut items = kids_of(self, id, &dict)?;
            for (index, page) in edits {
                if let Some(slot) = items.get_mut(index) {
                    *slot = Object::Ref(page);
                }
            }
            dict.insert(Name::new("Kids"), Object::Array(items));
            page_edits.push((id, dict));
        }
        put_dicts(self, page_edits, &[])?;
        Ok(Edited {
            warnings: page_labels(self).into_iter().collect(),
        })
    }

    /// Drop the skipped `/Kids` items (S1-157 D1 (c)): in one transaction each node of
    /// [`Document::null_kids`] gets `/Kids` without them (the other items in order; a direct array
    /// stays direct, an array by reference is replaced by a direct one), and `/Count` of that node
    /// and of every ancestor becomes the number of page leaves the open view finds below it;
    /// nothing else changes. One warning `pdf.page_tree` per node. A tree without such items:
    /// `Edited` with no change. A node that is a direct dictionary — `Unsupported`.
    pub fn drop_null_kids(&mut self) -> Result<Edited, Error> {
        if self.tree.null_kids.is_empty() {
            return Ok(Edited::default());
        }
        self.editable()?;
        let shape = Shape::new(&self.tree);
        // Every parent of each entry (a node may stand in the tree more than once).
        let mut parents: Vec<Vec<usize>> = vec![Vec::new(); self.tree.records.len()];
        for (node, kids) in self.tree.kids.iter().enumerate() {
            for &kid in kids.iter().flatten() {
                if let Some(list) = parents.get_mut(kid)
                    && !list.contains(&node)
                {
                    list.push(node);
                }
            }
        }
        let mut dicts: BTreeMap<usize, (ObjId, Dict, Dict)> = BTreeMap::new();
        let mut warnings = Vec::new();
        for (record, skipped) in &self.tree.null_kids {
            let id = shape.node_id(*record)?;
            let before = dict_of(self, id)?;
            let mut dict = before.clone();
            let items: Vec<Object> = kids_of(self, id, &dict)?
                .into_iter()
                .enumerate()
                .filter(|(index, _)| !skipped.contains(index))
                .map(|(_, item)| item)
                .collect();
            dict.insert(Name::new("Kids"), Object::Array(items));
            let count = shape.leaves(*record);
            warnings.push(edit_warning(
                "pdf.page_tree",
                Some(id),
                format!(
                    "page tree: node {}: {} null /Kids items dropped, /Count {count}",
                    number(id),
                    skipped.len()
                ),
            ));
            dicts.insert(*record, (id, before, dict));
        }
        // The nodes and their ancestors: `/Count` as the leaves found.
        let mut stack: Vec<usize> = self.tree.null_kids.iter().map(|(r, _)| *r).collect();
        let mut seen: BTreeSet<usize> = BTreeSet::new();
        while let Some(record) = stack.pop() {
            if !seen.insert(record) {
                continue;
            }
            if let Some(list) = parents.get(record) {
                stack.extend(list.iter().copied());
            }
            if let std::collections::btree_map::Entry::Vacant(slot) = dicts.entry(record) {
                let id = shape.node_id(record)?;
                let before = dict_of(self, id)?;
                slot.insert((id, before.clone(), before));
            }
            if let Some((_, _, dict)) = dicts.get_mut(&record) {
                let count = i64::try_from(shape.leaves(record))
                    .map_err(|_| malformed(None, "too many pages"))?;
                dict.insert(Name::new("Count"), Object::Int(count));
            }
        }
        let puts: Vec<(ObjId, Dict)> = dicts
            .into_values()
            .filter(|(_, before, dict)| before != dict)
            .map(|(id, _, dict)| (id, dict))
            .collect();
        put_dicts(self, puts, &[])?;
        Ok(Edited { warnings })
    }

    /// Move page `from` to the place `to` ([`Document::reorder_pages`]).
    pub fn move_page(&mut self, from: usize, to: usize) -> Result<Edited, Error> {
        let count = self.page_count();
        check_range(from, count)?;
        check_range(to, count)?;
        let mut order: Vec<usize> = (1..=count).collect();
        let page = order.remove(from - 1);
        order.insert(to - 1, page);
        self.reorder_pages(&order)
    }
}

/// The insertion place plan (brief S1-35, R2): the node, the position in its `/Kids`, the chain of
/// nodes with the number of leaves, whether the chain gives `/CropBox` and `/Rotate`. Read before
/// the transaction.
pub(crate) struct InsertPlan {
    node: ObjId,
    position: usize,
    nodes: Vec<(ObjId, Dict, usize)>,
    kids: Vec<Object>,
    crop: bool,
    rotate: bool,
}

impl InsertPlan {
    /// The node whose `/Kids` the new pages go into.
    pub(crate) fn node(&self) -> ObjId {
        self.node
    }

    /// Whether the node's chain gives `/CropBox` and `/Rotate`.
    pub(crate) fn gives(&self) -> (bool, bool) {
        (self.crop, self.rotate)
    }
}

/// The insertion place plan before the page `at` (`at` in `1..=page_count()+1` is checked by the
/// caller): step 1 of `insert_pages`.
pub(crate) fn plan_insert(doc: &Document, at: usize) -> Result<InsertPlan, Error> {
    null_kids_refusal(doc)?;
    let count = doc.page_count();
    let shape = Shape::new(&doc.tree);
    let (node, position) = if count == 0 {
        (0, shape.kids(0).len())
    } else {
        let anchor = at.min(count);
        let (record, _) = shape.page(anchor)?;
        let node = shape.parent_of(record)?;
        let index = shape.place_of(record)?;
        (node, if at > count { index + 1 } else { index })
    };
    let chain = shape.chain(node);
    let mut nodes = Vec::with_capacity(chain.len());
    for record in &chain {
        let id = shape.node_id(*record)?;
        nodes.push((id, dict_of(doc, id)?, shape.leaves(*record)));
    }
    let node_id = shape.node_id(node)?;
    let kids = match nodes.first() {
        Some((id, dict, _)) => kids_of(doc, *id, dict)?,
        None => Vec::new(),
    };
    Ok(InsertPlan {
        node: node_id,
        position,
        nodes,
        kids,
        crop: shape.gives(node, CROP, &doc.store),
        rotate: shape.gives(node, ROTATE, &doc.store),
    })
}

/// The node write (step 2 of `insert_pages`): `/Kids` with the new pages `ids` in place, `/Count`
/// along the chain.
pub(crate) fn write_nodes(
    batch: &mut Batch<'_>,
    plan: InsertPlan,
    ids: &[ObjId],
) -> Result<(), Error> {
    let added = ids.len();
    for (index, (id, mut dict, leaves)) in plan.nodes.into_iter().enumerate() {
        if index == 0 {
            let mut items = plan.kids.clone();
            let at = plan.position.min(items.len());
            items.splice(at..at, ids.iter().map(|id| Object::Ref(*id)));
            dict.insert(Name::new("Kids"), Object::Array(items));
        }
        let total =
            i64::try_from(leaves.saturating_add(added)).map_err(|_| argument("too many pages"))?;
        dict.insert(Name::new("Count"), Object::Int(total));
        batch.put(id, Put::Object(Object::Dict(dict)))?;
    }
    Ok(())
}

/// The dictionary of a new page (R5).
fn new_page(spec: &PageSpec, parent: ObjId, crop: bool, rotate: bool) -> Result<Dict, Error> {
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), Object::Name(Name::new("Page")));
    dict.insert(Name::new("Parent"), Object::Ref(parent));
    dict.insert(Name::new("MediaBox"), rect_object(&spec.media)?);
    dict.insert(Name::new("Resources"), Object::Dict(Dict::default()));
    match spec.crop {
        Some(rect) => {
            dict.insert(Name::new("CropBox"), rect_object(&rect)?);
        }
        None if crop => {
            dict.insert(Name::new("CropBox"), rect_object(&spec.media)?);
        }
        None => {}
    }
    for (key, value) in [
        ("BleedBox", spec.bleed),
        ("TrimBox", spec.trim),
        ("ArtBox", spec.art),
    ] {
        if let Some(rect) = value {
            dict.insert(Name::new(key), rect_object(&rect)?);
        }
    }
    let degrees = spec.rotate.rem_euclid(360);
    if degrees != 0 || rotate {
        dict.insert(Name::new("Rotate"), Object::Int(degrees));
    }
    Ok(dict)
}

/// The page's annotations by the `/Annots` references; the numbers of the array and the annotations
/// go to `skip`.
fn own_annotations(
    doc: &Document,
    page: &Dict,
    skip: &mut BTreeSet<u32>,
) -> Result<Vec<ObjId>, Error> {
    let items = match page.get(b"Annots") {
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(id)) => {
            skip.insert(id.num);
            match doc
                .store
                .get(*id)
                .ok()
                .flatten()
                .as_deref()
                .map(|p| &p.body)
            {
                Some(Body::Object(Object::Array(items))) => items.clone(),
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    let annots: Vec<ObjId> = items.iter().filter_map(Object::as_ref_id).collect();
    skip.extend(annots.iter().map(|id| id.num));
    Ok(annots)
}

fn is_widget(doc: &Document, id: ObjId) -> bool {
    matches!(
        doc.store.get(id).ok().flatten().as_deref().map(|p| &p.body),
        Some(Body::Object(Object::Dict(dict)))
            if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Widget")
    )
}

/// `edit.page_labels`, if the catalog has `/PageLabels` (R6).
fn page_labels(doc: &Document) -> Option<Warning> {
    doc.catalog().contains_key(b"PageLabels").then(|| {
        edit_warning(
            "edit.page_labels",
            None,
            "/PageLabels sets labels by page numbers — after removal or reordering the labels shifted"
                .to_string(),
        )
    })
}

/// How many numbers of referring objects to name in the text.
const NAMED: usize = 10;

/// References to removed pages from objects in use outside their subgraph `skip` (R6): one
/// `edit.page_referenced` warning per page; an object that is not read — a skip and a count.
fn references(
    doc: &Document,
    removed: &BTreeMap<ObjId, usize>,
    skip: &BTreeSet<u32>,
) -> Vec<Warning> {
    let store = &doc.store;
    let mut ids: BTreeMap<u32, ObjId> = BTreeMap::new();
    if let Some(file) = store.file() {
        for (&num, entry) in &file.index().entries {
            match entry {
                ifpdf_cos::Entry::Direct { r#gen, .. } => {
                    ids.insert(num, ObjId::new(num, *r#gen));
                }
                ifpdf_cos::Entry::Packed { .. } => {
                    ids.insert(num, ObjId::new(num, 0));
                }
                _ => {}
            }
        }
    }
    for id in store.changed() {
        ids.insert(id.num, id);
    }
    let mut referrers: BTreeMap<ObjId, Vec<u32>> = BTreeMap::new();
    let mut unread = 0usize;
    for (num, id) in ids {
        if skip.contains(&num) {
            continue;
        }
        let parsed = match store.get(id) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(_) => {
                unread += 1;
                continue;
            }
        };
        let mut found: BTreeSet<ObjId> = BTreeSet::new();
        let mut stack: Vec<&Object> = Vec::new();
        match &parsed.body {
            Body::Object(object) => stack.push(object),
            Body::Stream(stream) => stack.extend(stream.dict.iter().map(|(_, value)| value)),
        }
        while let Some(object) = stack.pop() {
            match object {
                Object::Ref(target) if removed.contains_key(target) => {
                    found.insert(*target);
                }
                Object::Array(items) => stack.extend(items.iter()),
                Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
                _ => {}
            }
        }
        for target in found {
            referrers.entry(target).or_default().push(num);
        }
    }
    let unread_text = if unread > 0 {
        format!("; objects not read: {unread}")
    } else {
        String::new()
    };
    let mut warnings = Vec::new();
    for (id, number) in removed {
        let Some(list) = referrers.get(id) else {
            continue;
        };
        let named: Vec<String> = list.iter().take(NAMED).map(|num| num.to_string()).collect();
        let more = if list.len() > NAMED { ", …" } else { "" };
        warnings.push(edit_warning(
            "edit.page_referenced",
            Some(*id),
            format!(
                "objects refer to removed page {number}: {}{more} (total {}); the page content stays in the file even after strip_unreachable{unread_text}",
                named.join(", "),
                list.len()
            ),
        ));
    }
    if warnings.is_empty() && unread > 0 {
        warnings.push(edit_warning(
            "edit.page_referenced",
            None,
            format!(
                "references to removed pages are not checked in objects that are not read: objects not read: {unread}"
            ),
        ));
    }
    warnings
}
