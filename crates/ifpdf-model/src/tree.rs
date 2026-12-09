//! The page tree (§7.7.3) — everything at open, a depth-first walk in `/Kids` order, without
//! recursion.
//!
//! Stricter than Ghostscript (an interpretation for the tree, `docs/DECISIONS.md`, 2026-11-27): the
//! whole tree is checked at open; a repeat of a page or node with different inheritable attributes
//! on the paths, a cycle in `/Kids` and a `/Count` of a node that is not equal to the number of its
//! leaves — a refusal, although Ghostscript is silent on some such files.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use ifpdf_cos::{Body, Error, Limits, ObjId, Object, Parsed};

use crate::read::{ABSENT, Got, Reader, kind_of, limit, malformed, number, warning};
use crate::value::{Step, Value};

/// The inheritable attributes (Table 30) and their numbers in an entry.
pub(crate) const RESOURCES: usize = 0;
pub(crate) const MEDIA: usize = 1;
pub(crate) const CROP: usize = 2;
pub(crate) const ROTATE: usize = 3;
pub(crate) const ATTRIBUTES: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

/// The raw value of an attribute in a node or page entry. A copy only for a number, name, `null`, a
/// reference and an array of at most 4 items (another item — `null`: for boxes that is 'not a
/// number'); dictionaries are not copied.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Raw {
    Absent,
    Value(Object),
    /// `/Resources` — a direct dictionary in the entry itself.
    Holder,
    /// Other: the type and length for the refusal text.
    Bad {
        kind: &'static str,
        len: usize,
    },
}

impl Raw {
    fn of(object: Option<&Object>, resources: bool) -> Raw {
        let scalar = |object: &Object| {
            matches!(
                object,
                Object::Null | Object::Int(_) | Object::Real(_) | Object::Name(_) | Object::Ref(_)
            )
        };
        match object {
            None => Raw::Absent,
            Some(object) if scalar(object) => Raw::Value(object.clone()),
            Some(Object::Array(items)) if !resources && items.len() <= 4 => {
                Raw::Value(Object::Array(
                    items
                        .iter()
                        .map(|item| {
                            if scalar(item) {
                                item.clone()
                            } else {
                                Object::Null
                            }
                        })
                        .collect(),
                ))
            }
            Some(Object::Dict(_)) if resources => Raw::Holder,
            Some(object) => Raw::Bad {
                kind: kind_of(Some(object)),
                len: match object {
                    Object::Array(items) => items.len(),
                    Object::Dict(dict) => dict.len(),
                    Object::Str(bytes) => bytes.len(),
                    _ => 0,
                },
            },
        }
    }

    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Raw::Value(Object::Null))
    }
}

/// A tree node or page: the place of the dictionary and its own raw inheritable attributes.
#[derive(Clone, Debug)]
pub(crate) struct Record {
    /// The indirect object where the dictionary lies: the node itself or the containing object.
    pub(crate) holder: ObjId,
    pub(crate) path: Vec<Step>,
    pub(crate) attrs: [Raw; 4],
    /// Its own `/UserUnit`: not inherited (Table 30), read only on a page.
    pub(crate) user_unit: Raw,
    /// A holder pinned at open (brief S1-32, R3): the entry's dictionary lies in a foreign object
    /// (the path is not empty) or the entry is a node with its own direct `/Resources`.
    /// `Page::read` takes it rather than parsing the holder anew.
    pub(crate) pinned: Option<Pinned>,
}

/// The `Arc` of an entry's holder from the open view build memory: the same one for all entries of
/// one holder. `Debug` prints the weight, not the body.
#[derive(Clone)]
pub(crate) struct Pinned(pub(crate) Arc<Parsed>);

impl fmt::Debug for Pinned {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Pinned({} items)", self.0.items)
    }
}

/// An object by reference from the attribute MediaBox, CropBox, `/Rotate`, `/UserUnit` or from an
/// item of such a rectangle, read once per object at open (diff review of S1-11, item 4). A refusal
/// on it is still at the `page` step.
#[derive(Clone, Debug)]
pub(crate) enum Deref {
    /// A reference to a missing or free object.
    Missing,
    /// A `File::get` error.
    Failed(Error),
    Stream,
    /// A value in the same form as the raw value of an entry.
    Object(Raw),
}

impl Record {
    pub(crate) fn id(&self) -> Option<ObjId> {
        self.path.is_empty().then_some(self.holder)
    }
}

/// The source of a page attribute: the entry of the nearest ancestor along the `/Kids` path with
/// this key and whether there was a non-`null` value above it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Source {
    pub(crate) record: Option<usize>,
    pub(crate) above: bool,
}

/// A page: its entry and the sources of four attributes on its path.
#[derive(Clone, Debug)]
pub(crate) struct PageEntry {
    pub(crate) record: usize,
    pub(crate) sources: [Source; 4],
    /// The nearest entry along the `/Kids` path that holds `/Resources`, as an index into
    /// [`Tree::links`]: the page takes the first holder whose value is neither null nor a
    /// reference to an undefined object (§7.3.7, §7.3.10, §7.7.3.4; S1-95 P2, N5 A2).
    pub(crate) resources: Option<usize>,
}

/// One entry of a `/Resources` chain: the entry that holds the key and the next holder above it.
/// The chains of all pages share their links: one link per node visit, not per page and depth.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub(crate) record: usize,
    pub(crate) up: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tree {
    pub(crate) records: Vec<Record>,
    pub(crate) pages: Vec<PageEntry>,
    /// The references from the MediaBox, CropBox, `/Rotate` and `/UserUnit` of the entries.
    pub(crate) derefs: BTreeMap<ObjId, Deref>,
    /// The links of the `/Resources` chains of [`PageEntry::resources`].
    pub(crate) links: Vec<Link>,
    /// The children of an entry in `/Kids` order (entry numbers, with repeats): for a node —
    /// `Some`, for a page — `None`. Needed by tree editing (brief S1-26, R5); the root is entry 0.
    pub(crate) kids: Vec<Option<Vec<usize>>>,
}

/// The `/Count` of a node as in the file.
#[derive(Clone, Copy, Debug)]
enum Count {
    Int(i64),
    Real(f64),
}

#[derive(Clone, Debug)]
enum Kind {
    Leaf,
    Node {
        kids: Vec<usize>,
        count: Count,
        /// Open — stands on the path from the root.
        open: bool,
        leaves: usize,
    },
}

/// A node on the walk path.
struct Frame {
    record: usize,
    /// The `/Kids` array; `None` — the node has no `/Kids`.
    kids: Option<Value>,
    len: usize,
    next: usize,
}

struct Builder<'r, 'd> {
    reader: &'r mut Reader<'d>,
    limits: Limits,
    records: Vec<Record>,
    kinds: Vec<Kind>,
    by_id: BTreeMap<ObjId, usize>,
    /// `/Kids` items with repeats: at most `limits.entries`.
    references: usize,
    /// A tree without pages is allowed (brief S1-27, R5).
    allow_empty: bool,
}

/// Read the page tree of the catalog. A tree without pages is a refusal (the gs rule), except
/// `allow_empty`: a document without an original, `Document::new` (brief S1-27, R5).
pub(crate) fn read(
    reader: &mut Reader<'_>,
    catalog: &Value,
    limits: &Limits,
    allow_empty: bool,
) -> Result<Tree, Error> {
    let mut builder = Builder {
        reader,
        limits: *limits,
        records: Vec::new(),
        kinds: Vec::new(),
        by_id: BTreeMap::new(),
        references: 0,
        allow_empty,
    };
    let (root, value) = builder.root(catalog)?;
    builder.walk(root, &value)?;
    let (pages, links) = builder.expand(root)?;
    builder.repeats(&pages)?;
    let derefs = derefs(builder.reader, &builder.records)?;
    let kids = builder
        .kinds
        .into_iter()
        .map(|kind| match kind {
            Kind::Leaf => None,
            Kind::Node { kids, .. } => Some(kids),
        })
        .collect();
    Ok(Tree {
        records: builder.records,
        pages,
        derefs,
        links,
        kids,
    })
}

/// The references from the MediaBox, CropBox, `/Rotate` and `/UserUnit` of all entries and from the
/// items of these rectangles — one `get` per object. A heavy object by reference from many pages is
/// not re-read on each, even if the cache evicted it.
fn derefs(reader: &mut Reader<'_>, records: &[Record]) -> Result<BTreeMap<ObjId, Deref>, Error> {
    let mut derefs = BTreeMap::new();
    let elements = |raw: &Raw| -> Vec<ObjId> {
        match raw {
            Raw::Value(Object::Array(items)) => {
                items.iter().filter_map(Object::as_ref_id).collect()
            }
            _ => Vec::new(),
        }
    };
    // Only the numbers of the items of a rectangle by reference, without a copy of the value: a
    // huge name by reference from many entries is not copied for each (diff review of S1-11,
    // recheck, item 2).
    let mut ensure = |reader: &mut Reader<'_>, id: ObjId| -> Vec<ObjId> {
        let deref = derefs.entry(id).or_insert_with(|| match reader.get(id) {
            Err(error) => Deref::Failed(error),
            Ok(None) => Deref::Missing,
            Ok(Some(parsed)) => match &parsed.body {
                Body::Stream(_) => Deref::Stream,
                Body::Object(object) => Deref::Object(Raw::of(Some(object), false)),
            },
        });
        match deref {
            Deref::Object(inner) => elements(inner),
            _ => Vec::new(),
        }
    };
    for record in records {
        let raws = [
            record.attrs.get(MEDIA),
            record.attrs.get(CROP),
            record.attrs.get(ROTATE),
            Some(&record.user_unit),
        ];
        for raw in raws.into_iter().flatten() {
            // A rectangle by reference: its items too, one level.
            let ids = match raw {
                Raw::Value(Object::Ref(id)) => ensure(reader, *id),
                _ => elements(raw),
            };
            for id in ids {
                ensure(reader, id);
            }
        }
    }
    Ok(derefs)
}

impl Builder<'_, '_> {
    fn refuse(&self, object: Option<ObjId>, message: impl Into<String>) -> Error {
        malformed(self.reader.file(), object, message)
    }

    fn note(&mut self, object: Option<ObjId>, text: impl Into<String>) {
        let warning = warning(self.reader.file(), "pdf.page_tree", object, text);
        self.reader.warn(warning);
    }

    /// The root is the value of the catalog's `/Pages`: a reference or a direct dictionary (Table
    /// 28).
    fn root(&mut self, catalog: &Value) -> Result<(usize, Value), Error> {
        let at = Some(catalog.holder());
        let root = match self.reader.key(catalog, b"Pages")? {
            Got::Absent => return Err(self.refuse(at, "no /Pages in the catalog")),
            Got::Missing(target) => {
                return Err(self.refuse(
                    at,
                    format!("/Pages refers to a missing object {}", number(target)),
                ));
            }
            Got::Found(value) => value,
        };
        let place = Some(root.holder());
        if root.stream().is_some() {
            return Err(self.refuse(place, "page tree root is a stream"));
        }
        if root.dict().is_none() {
            return Err(self.refuse(
                place,
                format!(
                    "page tree root is not a dictionary: {}",
                    kind_of(root.object())
                ),
            ));
        }
        if root.id().is_none() {
            self.note(
                place,
                "catalog /Pages is a direct dictionary, not an indirect reference (Table 28)",
            );
        }
        // The root is always a node (Table 29).
        match self.type_of(&root)? {
            Some(TypeName::Pages) => {}
            None => self.note(place, "page tree root has no /Type"),
            Some(TypeName::Page) => self.note(place, "page tree root with /Type /Page"),
            Some(TypeName::Other) => {
                return Err(self.refuse(place, "page tree root /Type is not /Pages"));
            }
        }
        if root.dict().is_some_and(|dict| dict.contains_key(b"Parent")) {
            self.note(place, "page tree root has /Parent (Table 29)");
        }
        let record = self.record(&root, true);
        Ok((record, root))
    }

    fn type_of(&mut self, value: &Value) -> Result<Option<TypeName>, Error> {
        match self.reader.key(value, b"Type")? {
            Got::Absent => Ok(None),
            Got::Missing(target) => Err(self.refuse(
                Some(value.holder()),
                format!("/Type refers to a missing object {}", number(target)),
            )),
            Got::Found(found) => Ok(Some(match found.object().and_then(Object::as_name) {
                Some(b"Pages") => TypeName::Pages,
                Some(b"Page") => TypeName::Page,
                _ => TypeName::Other,
            })),
        }
    }

    /// A tree dictionary entry with its own raw attributes; `node` — a node (the root or `/Type
    /// /Pages`). The holder is pinned by the `Arc` of the value: this is an `Arc` of the build
    /// memory, because the holder here is a node, a `/Kids` array by reference or the catalog, not
    /// a leaf object (brief S1-32, R3).
    fn record(&mut self, value: &Value, node: bool) -> usize {
        let dict = value.dict();
        let raw = |key: usize| {
            let name = ATTRIBUTES.get(key).copied().unwrap_or_default();
            Raw::of(
                dict.and_then(|dict| dict.get(name.as_bytes())),
                key == RESOURCES,
            )
        };
        let attrs = [raw(RESOURCES), raw(MEDIA), raw(CROP), raw(ROTATE)];
        let foreign = !value.path().is_empty();
        let own_resources = node && matches!(attrs.first(), Some(Raw::Holder));
        let record = Record {
            holder: value.holder(),
            path: value.path().to_vec(),
            attrs,
            user_unit: Raw::of(dict.and_then(|dict| dict.get(b"UserUnit")), false),
            pinned: (foreign || own_resources).then(|| Pinned(value.parsed().clone())),
        };
        let index = self.records.len();
        if let Some(id) = value.id() {
            self.by_id.insert(id, index);
        }
        self.records.push(record);
        index
    }

    fn id(&self, record: usize) -> Option<ObjId> {
        self.records.get(record).and_then(Record::id)
    }

    fn holder(&self, record: usize) -> Option<ObjId> {
        self.records.get(record).map(|record| record.holder)
    }

    /// A node: `/Count` and `/Kids`. A root without `/Kids` — a refusal; another node without
    /// `/Kids`, with `null` or a reference to a missing object there (§7.3.7, §7.3.10; S1-95 P2,
    /// C1) — `pdf.page_tree` and 0 leaves.
    fn node(&mut self, record: usize, value: &Value, root: bool) -> Result<Frame, Error> {
        let place = self.holder(record);
        let count = match self.reader.key(value, b"Count")? {
            Got::Absent => return Err(self.refuse(place, "page tree node has no /Count")),
            Got::Missing(target) => {
                return Err(self.refuse(
                    place,
                    format!("/Count refers to a missing object {}", number(target)),
                ));
            }
            Got::Found(found) => match found.object() {
                Some(Object::Int(count)) => Count::Int(*count),
                Some(Object::Real(count)) => Count::Real(count.value()),
                other => {
                    return Err(self.refuse(
                        place,
                        format!("node /Count is not a number: {}", kind_of(other)),
                    ));
                }
            },
        };
        if let Some(Kind::Node { count: slot, .. }) = self.kinds.get_mut(record) {
            *slot = count;
        }
        let kids = match self.reader.key(value, b"Kids")? {
            Got::Absent if root => {
                return Err(self.refuse(place, "page tree root has no /Kids"));
            }
            Got::Missing(target) if root => {
                return Err(self.refuse(
                    place,
                    format!("/Kids refers to a missing object {}", number(target)),
                ));
            }
            Got::Absent => {
                self.note(place, "/Pages node has no /Kids (Table 29)");
                None
            }
            Got::Missing(target) => {
                self.reader.missing(place, "/Kids", target, ABSENT);
                self.note(place, "/Pages node has no /Kids (Table 29)");
                None
            }
            Got::Found(found) if !root && matches!(found.object(), Some(Object::Null)) => {
                self.note(place, "/Pages node has no /Kids (Table 29)");
                None
            }
            Got::Found(found) => match found.object() {
                Some(Object::Array(_)) => Some(found),
                other => {
                    return Err(
                        self.refuse(place, format!("/Kids is not an array: {}", kind_of(other)))
                    );
                }
            },
        };
        let len = match kids.as_ref().and_then(Value::object) {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        };
        if let Some(Kind::Node { open, .. }) = self.kinds.get_mut(record) {
            *open = true;
        }
        Ok(Frame {
            record,
            kids,
            len,
            next: 0,
        })
    }

    /// A depth-first walk in `/Kids` order: entries, kinds, node leaves and `/Count`.
    fn walk(&mut self, root: usize, value: &Value) -> Result<(), Error> {
        self.kinds.push(Kind::Node {
            kids: Vec::new(),
            count: Count::Int(0),
            open: false,
            leaves: 0,
        });
        let frame = self.node(root, value, true)?;
        let mut stack = vec![frame];
        while let Some(frame) = stack.last_mut() {
            if frame.next >= frame.len {
                let record = frame.record;
                stack.pop();
                self.close(record)?;
                continue;
            }
            let index = frame.next;
            frame.next += 1;
            let parent = frame.record;
            let Some(kids) = frame.kids.clone() else {
                continue;
            };
            if let Some(child) = self.kid(parent, &kids, index)? {
                stack.push(child);
            }
        }
        let leaves = self.leaves(root);
        if leaves == 0 && !self.allow_empty {
            return Err(self.refuse(self.holder(root), "no pages in the page tree"));
        }
        Ok(())
    }

    /// The item `index` of the `/Kids` array of the node `parent`. A new node is a frame for the
    /// walk.
    fn kid(&mut self, parent: usize, kids: &Value, index: usize) -> Result<Option<Frame>, Error> {
        let at = self.holder(parent);
        // Repeated references are counted equally with the first ones: without repeats, there are
        // no more `/Kids` items than tree dictionaries.
        self.references += 1;
        if self.references > self.limits.entries {
            return Err(limit(
                self.reader.file(),
                at,
                "too many /Kids items in the page tree with repeats",
            ));
        }
        // A repeat is recognized by number before reading (brief S1-32, R1, place 1): a node on the
        // path is a cycle, otherwise the same pages again.
        let raw = match kids.object() {
            Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
            _ => None,
        };
        if let Some(id) = raw
            && let Some(&known) = self.by_id.get(&id)
        {
            if matches!(self.kinds.get(known), Some(Kind::Node { open: true, .. })) {
                return Err(self.refuse(
                    at,
                    format!("cycle in /Kids: node {} stands on its own path", number(id)),
                ));
            }
            self.note(
                Some(id),
                format!(
                    "object {} stands in the page tree more than once",
                    number(id)
                ),
            );
            self.push_kid(parent, known);
            return Ok(None);
        }
        // An object by reference is charged to the build budget after `type_of`, and only for a
        // node: the build parses a leaf object once and does not hold it (brief S1-32, R2).
        let value = match self.reader.item_unsettled(kids, index)? {
            Got::Found(value) => value,
            Got::Missing(target) => {
                return Err(self.refuse(
                    at,
                    format!("/Kids item refers to a missing object {}", number(target)),
                ));
            }
            Got::Absent => return Err(self.refuse(at, "no /Kids item")),
        };
        let place = Some(value.holder());
        if value.stream().is_some() {
            return Err(self.refuse(place, "/Kids item is a stream, not a dictionary"));
        }
        if value.dict().is_none() {
            return Err(self.refuse(
                at,
                format!(
                    "/Kids item is not a dictionary: {}",
                    kind_of(value.object())
                ),
            ));
        }
        if value.id().is_none() {
            self.note(
                place,
                "direct dictionary in /Kids instead of an indirect reference (Table 29)",
            );
        }
        let kind = self.type_of(&value)?;
        if let (Some(id), Some(TypeName::Pages)) = (value.id(), kind) {
            self.reader.settle(id, value.parsed())?;
        }
        self.parent(&value, self.id(parent));
        let record = self.record(&value, kind == Some(TypeName::Pages));
        self.push_kid(parent, record);
        match kind {
            Some(TypeName::Page) => {
                self.kinds.push(Kind::Leaf);
                Ok(None)
            }
            Some(TypeName::Pages) => {
                self.kinds.push(Kind::Node {
                    kids: Vec::new(),
                    count: Count::Int(0),
                    open: false,
                    leaves: 0,
                });
                let frame = self.node(record, &value, false)?;
                Ok(Some(frame))
            }
            None => Err(self.refuse(place, "/Kids item has no /Type")),
            Some(TypeName::Other) => {
                Err(self.refuse(place, "/Kids item /Type is neither /Page nor /Pages"))
            }
        }
    }

    /// A child's `/Parent` is a reference to the parent by `/Kids` (Tables 29, 30); otherwise
    /// `pdf.page_tree`. Inheritance does not read `/Parent`.
    fn parent(&mut self, value: &Value, parent: Option<ObjId>) {
        let Some(parent) = parent else {
            return;
        };
        let place = Some(value.holder());
        match value.dict().and_then(|dict| dict.get(b"Parent")) {
            Some(Object::Ref(id)) if *id == parent => {}
            None => self.note(place, "page tree item has no /Parent"),
            Some(_) => self.note(
                place,
                format!(
                    "page tree item /Parent does not point to its node {}",
                    number(parent)
                ),
            ),
        }
    }

    fn push_kid(&mut self, parent: usize, kid: usize) {
        if let Some(Kind::Node { kids, .. }) = self.kinds.get_mut(parent) {
            kids.push(kid);
        }
    }

    fn leaves(&self, record: usize) -> usize {
        match self.kinds.get(record) {
            Some(Kind::Leaf) => 1,
            Some(Kind::Node { leaves, .. }) => *leaves,
            None => 0,
        }
    }

    /// The node is passed: the number of leaves with repeats and the comparison with `/Count`
    /// (Table 29).
    fn close(&mut self, record: usize) -> Result<(), Error> {
        let place = self.holder(record);
        let (kids, count) = match self.kinds.get(record) {
            Some(Kind::Node { kids, count, .. }) => (kids.clone(), *count),
            _ => return Ok(()),
        };
        let mut leaves = 0usize;
        for kid in kids {
            leaves = leaves.saturating_add(self.leaves(kid));
            if leaves > self.limits.entries {
                return Err(limit(
                    self.reader.file(),
                    place,
                    "too many pages in the tree with repeats",
                ));
            }
        }
        if let Some(Kind::Node {
            open, leaves: slot, ..
        }) = self.kinds.get_mut(record)
        {
            *open = false;
            *slot = leaves;
        }
        match count {
            Count::Int(count) if i64::try_from(leaves).is_ok_and(|leaves| leaves == count) => {
                Ok(())
            }
            Count::Real(count) if count == leaves as f64 => {
                self.note(place, "node /Count is real, not integer (Table 29)");
                Ok(())
            }
            Count::Int(count) => Err(self.refuse(
                place,
                format!("node /Count {count} is not equal to the number of its leaves {leaves}"),
            )),
            Count::Real(_) => Err(self.refuse(
                place,
                format!("real node /Count is not equal to the number of its leaves {leaves}"),
            )),
        }
    }

    /// The attributes of `record` over the inherited ones of `parent`.
    fn apply(&self, parent: &[Source; 4], record: usize) -> [Source; 4] {
        let mut sources = *parent;
        let Some(own) = self.records.get(record) else {
            return sources;
        };
        for (key, source) in sources.iter_mut().enumerate() {
            if matches!(own.attrs.get(key), None | Some(Raw::Absent)) {
                continue;
            }
            let inherited = parent.get(key).copied().unwrap_or_default();
            let value_above = inherited.record.is_some_and(|above| {
                self.records
                    .get(above)
                    .and_then(|above| above.attrs.get(key))
                    .is_some_and(|raw| !raw.is_null())
            });
            *source = Source {
                record: Some(record),
                above: value_above || inherited.above,
            };
        }
        sources
    }

    /// The link of `record` over the chain `up`: a new link if the entry holds `/Resources`,
    /// otherwise `up`.
    fn link(&self, links: &mut Vec<Link>, up: Option<usize>, record: usize) -> Option<usize> {
        let holds = self
            .records
            .get(record)
            .and_then(|own| own.attrs.get(RESOURCES))
            .is_some_and(|raw| !matches!(raw, Raw::Absent));
        if !holds {
            return up;
        }
        links.push(Link { record, up });
        Some(links.len() - 1)
    }

    /// The pages in walk order with repeats and the sources of their attributes along the `/Kids`
    /// path (§7.7.3.4), with the links of their `/Resources` chains. Nodes with repeats — at most
    /// `limits.entries`.
    fn expand(&self, root: usize) -> Result<(Vec<PageEntry>, Vec<Link>), Error> {
        let mut pages = Vec::new();
        let mut links = Vec::new();
        let start = self.apply(&[Source::default(); 4], root);
        let chain = self.link(&mut links, None, root);
        let mut stack = vec![(root, 0usize, start, chain)];
        let mut visits = 1usize;
        while let Some((record, next, sources, chain)) = stack.last_mut() {
            let kid = match self.kinds.get(*record) {
                Some(Kind::Node { kids, .. }) => kids.get(*next).copied(),
                _ => None,
            };
            let Some(kid) = kid else {
                stack.pop();
                continue;
            };
            *next += 1;
            let inherited = self.apply(sources, kid);
            let up = *chain;
            match self.kinds.get(kid) {
                Some(Kind::Leaf) => {
                    let resources = self.link(&mut links, up, kid);
                    pages.push(PageEntry {
                        record: kid,
                        sources: inherited,
                        resources,
                    });
                }
                Some(Kind::Node { .. }) => {
                    visits += 1;
                    if visits > self.limits.entries {
                        return Err(limit(
                            self.reader.file(),
                            self.holder(kid),
                            "too many page tree nodes with repeats",
                        ));
                    }
                    let chain = self.link(&mut links, up, kid);
                    stack.push((kid, 0, inherited, chain));
                }
                None => {}
            }
        }
        Ok((pages, links))
    }

    /// A page repeat: the inheritable attributes on all its paths are equal — one source or equal
    /// raw values; otherwise a refusal (the tree interpretation, deviation (a)).
    fn repeats(&self, pages: &[PageEntry]) -> Result<(), Error> {
        let mut first: BTreeMap<usize, &PageEntry> = BTreeMap::new();
        // Pairs of entries whose attribute was already compared and is equal: a huge value is not
        // compared anew on each repeat (diff review of S1-11, recheck).
        let mut equal: BTreeSet<(usize, usize, usize)> = BTreeSet::new();
        for page in pages {
            let Some(known) = first.get(&page.record) else {
                first.insert(page.record, page);
                continue;
            };
            for (key, name) in ATTRIBUTES.iter().enumerate() {
                let (Some(a), Some(b)) = (known.sources.get(key), page.sources.get(key)) else {
                    continue;
                };
                let pair = match (a.record, b.record) {
                    (Some(x), Some(y)) => Some((key, x.min(y), x.max(y))),
                    _ => None,
                };
                if pair.is_some_and(|pair| equal.contains(&pair)) {
                    continue;
                }
                if !self.same(key, a.record, b.record) {
                    return Err(self.refuse(
                        self.holder(page.record),
                        format!(
                            "page stands in the tree more than once, and /{name} differs on its paths"
                        ),
                    ));
                }
                if let Some(pair) = pair {
                    equal.insert(pair);
                }
            }
        }
        Ok(())
    }

    fn same(&self, key: usize, a: Option<usize>, b: Option<usize>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) if a == b => true,
            (Some(a), Some(b)) => {
                let raw = |record: usize| self.records.get(record).and_then(|r| r.attrs.get(key));
                matches!((raw(a), raw(b)), (Some(Raw::Value(x)), Some(Raw::Value(y))) if x == y)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TypeName {
    Pages,
    Page,
    Other,
}

#[cfg(test)]
mod tests;
