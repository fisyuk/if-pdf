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

use ifpdf_cos::{Body, Error, Limits, ObjId, Object, Parsed, Store};

use crate::read::{ABSENT, Got, Nulls, Reader, kind_of, limit, malformed, number, warning};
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

/// A page: its entry and the chains of its four attributes on its path.
#[derive(Clone, Debug)]
pub(crate) struct PageEntry {
    pub(crate) record: usize,
    /// Per attribute (by its number), the nearest entry along the `/Kids` path that holds the key,
    /// as an index into [`Tree::links`]: the page takes the first holder whose value is not passed
    /// ([`pass`]; §7.3.7, §7.3.10, §7.7.3.4; S1-95 P2, N5 A2; S1-103 P1, P2).
    pub(crate) chains: [Option<usize>; 4],
}

/// One entry of an attribute chain: the entry that holds the key and the next holder above it. The
/// chains of all pages share their links: one link per node visit and key, not per page and depth.
///
/// For MediaBox, CropBox and `/Rotate` the entry is judged once, when its link is made (diff review
/// of S1-103 P1, item 1): `held`, `null`, `missing` and `missed` answer a page without a walk of
/// the chain. For `/Resources` the four are empty: its reference is not read at open, a reader
/// walks `up`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub(crate) record: usize,
    pub(crate) up: Option<usize>,
    /// The nearest link at or above this one whose entry holds ([`Pass::Holds`]).
    pub(crate) held: Option<usize>,
    /// Some entry from this link up to `held`, without it, is [`Pass::Null`].
    pub(crate) null: bool,
    /// The nearest link from this one up to `held`, without it, whose entry is [`Pass::Missing`].
    pub(crate) missing: Option<usize>,
    /// How many entries from this link up to `held`, without it, are [`Pass::Missing`]: the count of
    /// the link above plus this entry, so a page names the nearest one and counts the rest without
    /// a walk (coordinator ruling on the stop of S1-103 P1 at the page reads).
    pub(crate) missed: usize,
}

/// How an entry's value of an inheritable attribute counts on the `/Kids` path (S1-103 P1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pass {
    /// The entry has no such key.
    Absent,
    /// `null`, or a reference to a null object: the absent key (§7.3.7).
    Null,
    /// A reference to an undefined object (a free entry, beyond `/Size`, a member of a dropped
    /// object stream): null (§7.3.10), so the absent key.
    Missing(ObjId),
    /// Any other value: the page takes it (§7.7.3.4) and its reader judges it.
    Holds,
}

/// Whether an entry's raw value is passed (S1-103 P1): one predicate for the page reader, the tree
/// check, editing and transfer. A reference is judged by the objects read at open; one outside them
/// (`/Resources`) by `store`; a failed read holds, so its reader refuses it as before.
pub(crate) fn pass(raw: &Raw, derefs: &BTreeMap<ObjId, Deref>, store: &Store) -> Pass {
    judge(raw, derefs).unwrap_or_else(|| match raw {
        Raw::Value(Object::Ref(id)) => read_pass(*id, store.get(*id)),
        _ => Pass::Holds,
    })
}

/// [`pass`] without a read: `None` for a reference outside the objects read at open.
fn judge(raw: &Raw, derefs: &BTreeMap<ObjId, Deref>) -> Option<Pass> {
    Some(match raw {
        Raw::Absent => Pass::Absent,
        Raw::Value(Object::Null) => Pass::Null,
        Raw::Value(Object::Ref(id)) => match derefs.get(id)? {
            Deref::Missing => Pass::Missing(*id),
            Deref::Object(Raw::Value(Object::Null)) => Pass::Null,
            _ => Pass::Holds,
        },
        _ => Pass::Holds,
    })
}

/// How a reference to the object `id`, read as `got`, counts: a failed read holds.
fn read_pass(id: ObjId, got: Result<Option<Arc<Parsed>>, Error>) -> Pass {
    match got {
        Ok(None) => Pass::Missing(id),
        Ok(Some(parsed)) if matches!(parsed.body, Body::Object(Object::Null)) => Pass::Null,
        _ => Pass::Holds,
    }
}

/// The entry the chain `chain` gives for MediaBox, CropBox or `/Rotate`: by [`Link::held`], without
/// a walk.
fn held(links: &[Link], chain: Option<usize>) -> Option<usize> {
    let held = links.get(chain?)?.held?;
    Some(links.get(held)?.record)
}

/// Whether two chains give the same entry whatever their references hold: one link, or two links of
/// one entry under one link above (a page standing more than once in one node). `repeats` then
/// reads nothing for `/Resources` (second diff review of S1-103 P1, finding 2).
fn alike(links: &[Link], [a, b]: [Option<usize>; 2]) -> bool {
    if a == b {
        return true;
    }
    let link = |chain: Option<usize>| links.get(chain?);
    matches!((link(a), link(b)), (Some(x), Some(y)) if x.record == y.record && x.up == y.up)
}

/// The entry a page takes for the attribute `key` from its chain `chain`: the first holder whose
/// value is not passed (§7.7.3.4; S1-103 P1). A walk of the chain: for `/Resources`, whose links
/// are not judged at open.
fn taken(
    records: &[Record],
    links: &[Link],
    derefs: &BTreeMap<ObjId, Deref>,
    store: &Store,
    chain: Option<usize>,
    key: usize,
) -> Option<usize> {
    let mut at = chain;
    while let Some(Link { record, up, .. }) = at.and_then(|index| links.get(index)) {
        at = *up;
        let raw = records.get(*record).and_then(|own| own.attrs.get(key));
        if raw.is_some_and(|raw| pass(raw, derefs, store) == Pass::Holds) {
            return Some(*record);
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tree {
    pub(crate) records: Vec<Record>,
    pub(crate) pages: Vec<PageEntry>,
    /// The references from the MediaBox, CropBox, `/Rotate` and `/UserUnit` of the entries.
    pub(crate) derefs: BTreeMap<ObjId, Deref>,
    /// The links of the attribute chains of [`PageEntry::chains`].
    pub(crate) links: Vec<Link>,
    /// The children of an entry in `/Kids` order (entry numbers, with repeats): for a node —
    /// `Some`, for a page — `None`. Needed by tree editing (brief S1-26, R5); the root is entry 0.
    pub(crate) kids: Vec<Option<Vec<usize>>>,
}

impl Tree {
    /// The entry the page `entry` takes for the attribute `key`, past passed entries (S1-103 P1).
    pub(crate) fn taken(&self, entry: &PageEntry, key: usize, store: &Store) -> Option<usize> {
        let chain = entry.chains.get(key).copied().flatten();
        if key == RESOURCES {
            return taken(&self.records, &self.links, &self.derefs, store, chain, key);
        }
        held(&self.links, chain)
    }
}

/// What `repeats` already knows about `/Resources`: the entry each walked link gives and how each
/// reference read counts.
#[derive(Default)]
struct Given {
    links: BTreeMap<usize, Option<usize>>,
    read: BTreeMap<ObjId, Pass>,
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
        /// The page numbers the node spans in the Ghostscript numbering (S1-102 P2, D4.2): its
        /// leaves, or its `/Count` when a `/Kids` item is skipped in its subtree.
        span: usize,
        /// A null `/Kids` item is skipped in the node's subtree.
        skipped: bool,
    },
}

/// A node on the walk path.
struct Frame {
    record: usize,
    /// The `/Kids` array; `None` — the node has no `/Kids`.
    kids: Option<Value>,
    len: usize,
    next: usize,
    /// The null items of the array under the gs reading (S1-102 P2, I5).
    nulls: Nulls,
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
    /// A hole stands earlier in page order (S1-102 P2, D4.3): a closed node with a skipped
    /// `/Kids` item whose `/Count` is above the page numbers its items span.
    hole: bool,
    /// The node whose `/Kids` array holds null items (D4.4): one node per tree.
    null_node: Option<usize>,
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
        hole: false,
        null_node: None,
    };
    let (root, value) = builder.root(catalog)?;
    builder.walk(root, &value)?;
    // Before `expand` and `repeats`: they judge the passed entries by these objects (S1-103 P1).
    let derefs = derefs(builder.reader, &builder.records)?;
    let (pages, links) = builder.expand(root, &derefs)?;
    builder.repeats(&pages, &links, &derefs)?;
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
            nulls: Nulls::new("/Kids"),
        })
    }

    /// A depth-first walk in `/Kids` order: entries, kinds, node leaves and `/Count`.
    fn walk(&mut self, root: usize, value: &Value) -> Result<(), Error> {
        self.kinds.push(Kind::Node {
            kids: Vec::new(),
            count: Count::Int(0),
            open: false,
            leaves: 0,
            span: 0,
            skipped: false,
        });
        let frame = self.node(root, value, true)?;
        let mut stack = vec![frame];
        while let Some(frame) = stack.last_mut() {
            if frame.next >= frame.len {
                let Some(frame) = stack.pop() else {
                    break;
                };
                // The notes of the array read: one of each code per node (S1-102 P2, D2).
                let own = frame.nulls.first().is_some();
                frame
                    .nulls
                    .finish(self.reader, self.holder(frame.record), None);
                self.close(frame.record, own)?;
                continue;
            }
            let index = frame.next;
            frame.next += 1;
            let parent = frame.record;
            let Some(kids) = frame.kids.clone() else {
                continue;
            };
            let child = self.kid(parent, &kids, index, &mut frame.nulls)?;
            if let Some(child) = child {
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
    /// walk. `nulls` — the null items of the array met so far: under the gs reading a null item
    /// is skipped by the rules of S1-102 P2, D4, and every shape those rules do not read is a
    /// refusal raised here, when it is met.
    fn kid(
        &mut self,
        parent: usize,
        kids: &Value,
        index: usize,
        nulls: &mut Nulls,
    ) -> Result<Option<Frame>, Error> {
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
            self.after_null(at, nulls)?;
            if matches!(self.kinds.get(known), Some(Kind::Node { open: true, .. })) {
                return Err(self.refuse(
                    at,
                    format!("cycle in /Kids: node {} stands on its own path", number(id)),
                ));
            }
            // D4.4: a node with a skipped item again in the tree is not measured.
            if matches!(
                self.kinds.get(known),
                Some(Kind::Node { skipped: true, .. })
            ) {
                return Err(self.refuse(
                    at,
                    format!(
                        "page tree: node {} with a skipped /Kids item stands in the tree more \
                         than once: not supported",
                        number(id)
                    ),
                ));
            }
            if self.leaves(known) > 0 {
                self.after_hole(at)?;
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
        let got = self.reader.item_unsettled(kids, index)?;
        if let Some(item) = self.reader.null_item(&got, raw.is_none()) {
            // D4.4: null items in the arrays of two nodes are not measured.
            if let Some(other) = self.null_node.filter(|other| *other != parent) {
                let name = |record| self.holder(record).map(number).unwrap_or_default();
                return Err(self.refuse(
                    at,
                    format!(
                        "page tree: null /Kids items in more than one node ({} and {}): not \
                         supported",
                        name(other),
                        name(parent)
                    ),
                ));
            }
            self.null_node = Some(parent);
            nulls.add(index, item);
            return Ok(None);
        }
        self.after_null(at, nulls)?;
        let value = match got {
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
                self.after_hole(place)?;
                Ok(None)
            }
            Some(TypeName::Pages) => {
                self.kinds.push(Kind::Node {
                    kids: Vec::new(),
                    count: Count::Int(0),
                    open: false,
                    leaves: 0,
                    span: 0,
                    skipped: false,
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

    /// D4.1: a null item is skipped only as the tail of its array; gs finds no page at or after
    /// it there, so an item after one is a refusal, raised when that item is met.
    fn after_null(&self, at: Option<ObjId>, nulls: &Nulls) -> Result<(), Error> {
        match nulls.first() {
            None => Ok(()),
            Some((index, item)) => Err(self.refuse(
                at,
                format!(
                    "/Kids item {index} is a null item ({}) and an item follows it: not supported",
                    item.what()
                ),
            )),
        }
    }

    /// D4.3: a page after a hole has another number in gs, or is not drawn by it.
    fn after_hole(&self, at: Option<ObjId>) -> Result<(), Error> {
        if !self.hole {
            return Ok(());
        }
        Err(self.refuse(
            at,
            "page tree: a page follows a node whose /Count counts a skipped /Kids item: gs gives \
             it another page number or does not draw it; not supported",
        ))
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
    /// (Table 29). `own` — null items of the node's own `/Kids` array are skipped. At and above
    /// such a node `/Count` is judged against the page numbers the items span (S1-102 P2, D4.2):
    /// gs numbers pages by `/Count`, and the tree is read only where both give the same numbers.
    fn close(&mut self, record: usize, own: bool) -> Result<(), Error> {
        let place = self.holder(record);
        let (kids, count) = match self.kinds.get(record) {
            Some(Kind::Node { kids, count, .. }) => (kids.clone(), *count),
            _ => return Ok(()),
        };
        let mut leaves = 0usize;
        let mut reach = 0usize;
        let mut below = false;
        for kid in kids {
            match self.kinds.get(kid) {
                Some(Kind::Node { span, skipped, .. }) => {
                    reach = reach.saturating_add(*span);
                    below |= *skipped;
                }
                Some(Kind::Leaf) => reach = reach.saturating_add(1),
                None => {}
            }
            leaves = leaves.saturating_add(self.leaves(kid));
            if leaves > self.limits.entries {
                return Err(limit(
                    self.reader.file(),
                    place,
                    "too many pages in the tree with repeats",
                ));
            }
        }
        // The `/Count` as a whole number of pages; a real one with a fraction is none.
        let whole = match count {
            Count::Int(count) => usize::try_from(count).ok(),
            Count::Real(count) if count >= 0.0 && count.fract() == 0.0 => Some(count as usize),
            Count::Real(_) => None,
        };
        let skipped = own || below;
        if let Some(Kind::Node {
            open,
            leaves: slot,
            span,
            skipped: mark,
            ..
        }) = self.kinds.get_mut(record)
        {
            *open = false;
            *slot = leaves;
            *span = if skipped {
                whole.unwrap_or(reach)
            } else {
                leaves
            };
            *mark = skipped;
        }
        if skipped && !matches!(count, Count::Real(real) if real.fract() != 0.0) {
            let shown = match count {
                Count::Int(count) => count.to_string(),
                Count::Real(count) => count.to_string(),
            };
            if own {
                if !whole.is_some_and(|whole| whole >= reach) {
                    return Err(self.refuse(
                        place,
                        format!(
                            "node /Count {shown} is below the page numbers its /Kids span {reach}"
                        ),
                    ));
                }
                // The difference is a hole in the gs numbering.
                self.hole |= whole.is_some_and(|whole| whole > reach);
            } else if whole != Some(reach) {
                return Err(self.refuse(
                    place,
                    format!(
                        "node /Count {shown} is not equal to the page numbers its /Kids span \
                         {reach} (a node below skipped a /Kids item)"
                    ),
                ));
            }
            if matches!(count, Count::Real(_)) {
                self.note(place, "node /Count is real, not integer (Table 29)");
            }
            return Ok(());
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

    /// The chains of `record` over the chains `up`: a new link for each key the entry holds. The
    /// entry's MediaBox, CropBox and `/Rotate` are judged here, once per link (diff review of
    /// S1-103 P1, item 1): every reference of these keys is in `derefs`, nothing is read.
    fn link(
        &self,
        links: &mut Vec<Link>,
        derefs: &BTreeMap<ObjId, Deref>,
        up: [Option<usize>; 4],
        record: usize,
    ) -> [Option<usize>; 4] {
        let mut chains = up;
        let Some(own) = self.records.get(record) else {
            return chains;
        };
        for (key, chain) in chains.iter_mut().enumerate() {
            let raw = match own.attrs.get(key) {
                None | Some(Raw::Absent) => continue,
                Some(raw) => raw,
            };
            let index = links.len();
            let mut link = Link {
                record,
                up: *chain,
                held: None,
                null: false,
                missing: None,
                missed: 0,
            };
            if key != RESOURCES {
                let above = chain.and_then(|above| links.get(above)).copied();
                let (held, null, missing, missed) = above.map_or((None, false, None, 0), |above| {
                    (above.held, above.null, above.missing, above.missed)
                });
                match judge(raw, derefs) {
                    Some(Pass::Null) => {
                        link.held = held;
                        link.null = true;
                        link.missing = missing;
                        link.missed = missed;
                    }
                    Some(Pass::Missing(_)) => {
                        link.held = held;
                        link.null = null;
                        link.missing = Some(index);
                        link.missed = missed.saturating_add(1);
                    }
                    _ => link.held = Some(index),
                }
            }
            links.push(link);
            *chain = Some(index);
        }
        chains
    }

    /// The pages in walk order with repeats and the chains of their attributes along the `/Kids`
    /// path (§7.7.3.4), with their links. Nodes with repeats — at most `limits.entries`.
    fn expand(
        &self,
        root: usize,
        derefs: &BTreeMap<ObjId, Deref>,
    ) -> Result<(Vec<PageEntry>, Vec<Link>), Error> {
        let mut pages = Vec::new();
        let mut links = Vec::new();
        let chains = self.link(&mut links, derefs, [None; 4], root);
        let mut stack = vec![(root, 0usize, chains)];
        let mut visits = 1usize;
        while let Some((record, next, chains)) = stack.last_mut() {
            let kid = match self.kinds.get(*record) {
                Some(Kind::Node { kids, .. }) => kids.get(*next).copied(),
                _ => None,
            };
            let Some(kid) = kid else {
                stack.pop();
                continue;
            };
            *next += 1;
            let up = *chains;
            match self.kinds.get(kid) {
                Some(Kind::Leaf) => {
                    let chains = self.link(&mut links, derefs, up, kid);
                    pages.push(PageEntry {
                        record: kid,
                        chains,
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
                    let chains = self.link(&mut links, derefs, up, kid);
                    stack.push((kid, 0, chains));
                }
                None => {}
            }
        }
        Ok((pages, links))
    }

    /// A page repeat: the inheritable attributes on all its paths are equal — one taken entry or
    /// equal raw values; otherwise a refusal (the tree interpretation, deviation (a)). The entry a
    /// path gives is the one its page takes, past passed entries (S1-103 P1, P3).
    fn repeats(
        &mut self,
        pages: &[PageEntry],
        links: &[Link],
        derefs: &BTreeMap<ObjId, Deref>,
    ) -> Result<(), Error> {
        let mut given = Given::default();
        let mut first: BTreeMap<usize, &PageEntry> = BTreeMap::new();
        // Pairs of entries whose attribute was already compared and is equal: a huge value is not
        // compared anew on each repeat (diff review of S1-11, recheck).
        let mut equal: BTreeSet<(usize, usize, usize)> = BTreeSet::new();
        for page in pages {
            let Some(known) = first.get(&page.record).copied() else {
                first.insert(page.record, page);
                continue;
            };
            for (key, name) in ATTRIBUTES.iter().enumerate() {
                let chains = [known, page].map(|entry| entry.chains.get(key).copied().flatten());
                if key == RESOURCES && alike(links, chains) {
                    continue;
                }
                let [a, b] = if key == RESOURCES {
                    chains.map(|chain| self.resources(links, derefs, &mut given, chain))
                } else {
                    chains.map(|chain| held(links, chain))
                };
                let pair = match (a, b) {
                    (Some(x), Some(y)) => Some((key, x.min(y), x.max(y))),
                    _ => None,
                };
                if pair.is_some_and(|pair| equal.contains(&pair)) {
                    continue;
                }
                if !self.same(key, a, b) {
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

    /// The entry the chain `chain` gives for `/Resources`, past passed entries, for `repeats`. Each
    /// link is walked once and each reference is read once, by `Reader::get`: from the build memory
    /// and against its budget (diff review of S1-103 P1, item 1).
    fn resources(
        &mut self,
        links: &[Link],
        derefs: &BTreeMap<ObjId, Deref>,
        given: &mut Given,
        chain: Option<usize>,
    ) -> Option<usize> {
        let mut walked = Vec::new();
        let mut found = None;
        let mut at = chain;
        while let Some(index) = at {
            if let Some(known) = given.links.get(&index) {
                found = *known;
                break;
            }
            let Some(link) = links.get(index) else {
                break;
            };
            walked.push(index);
            let raw = self
                .records
                .get(link.record)
                .and_then(|own| own.attrs.get(RESOURCES));
            let pass = match raw {
                None => Pass::Absent,
                Some(raw) => match (judge(raw, derefs), raw) {
                    (Some(pass), _) => pass,
                    (None, Raw::Value(Object::Ref(id))) => *given
                        .read
                        .entry(*id)
                        .or_insert_with(|| read_pass(*id, self.reader.get(*id))),
                    (None, _) => Pass::Holds,
                },
            };
            if pass == Pass::Holds {
                found = Some(link.record);
                break;
            }
            at = link.up;
        }
        for index in walked {
            given.links.insert(index, found);
        }
        found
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
