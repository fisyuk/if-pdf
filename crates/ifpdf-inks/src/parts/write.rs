//! Writing of edits (brief S1-68, step 4; `design.md` §6): the method of a place, keys, new
//! `ExtGState`, names, resource holders, `Rewrite`; `apply` — one `edit_pages` transaction.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::Pos;
use ifpdf_content::edit::{Rewrite, Scope};
use ifpdf_model::{Category, Dict, Document, EditOptions, ErrorKind, Name, ObjId, Object, Put};

use super::color::{ColorVal, DefSrc, Defs, number};
use super::decide::{Edit, ImageEdit, ImageSpace, Method, Table, Vals};
use super::meter::{Meter, REWRITE_EDIT, grown, pushed, sort_scratch};
use super::pass::{Holder, entry, leaf};
use crate::{Applied, Error, Touched, Warning};

/// Where to write the names of a holder (`design.md` §6, 'Objects and names').
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Slot {
    /// The dictionary at path `path` (keys from the root of object `id`); `create` — the category
    /// subdictionary is not there, the key `create` is added.
    InPlace {
        id: ObjId,
        path: Vec<&'static [u8]>,
        create: Option<&'static [u8]>,
    },
    /// A direct or inherited page dictionary: `PageEdit::add_resource`.
    Page {
        number: usize,
        id: Option<ObjId>,
        spaces: bool,
    },
}

/// Record of a holder: a state or a space (number in `states` or `spaces`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Entry {
    State(usize),
    Space(usize),
}

/// Space object: a reference to the definition of the entry or a new object.
#[derive(Clone, Debug)]
pub(crate) enum SpaceObj {
    Existing(ObjId),
    Put(Object),
}

/// New `/ColorSpace` of an image: a Separation space object (number in `spaces`) or a new Indexed
/// array (number in `indexed`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum ImageTarget {
    Space(usize),
    Indexed(usize),
}

/// The written part of the plan.
#[derive(Clone, Debug, Default)]
pub(crate) struct Written {
    pub rewrite: Rewrite,
    /// New `ExtGState`: values and names, by first appearance.
    pub states: Vec<(Vals, Name)>,
    /// Separation spaces: object and name, by first appearance (P2); without a name — only for
    /// images (P3).
    pub spaces: Vec<(SpaceObj, Option<Name>)>,
    /// New Indexed arrays (P3): the base (`None` — DeviceCMYK, otherwise a number in `spaces`),
    /// hival, the table; by first appearance.
    pub indexed: Vec<(Option<usize>, u8, Table)>,
    /// Edits of image dictionaries: the object, the new `/ColorSpace`, whether to remove `/Decode`.
    pub images: Vec<(ObjId, ImageTarget, bool)>,
    /// Pages painting the edited images, ascending, without repeats: they get `/LastModified`, the
    /// document `/ModDate`, like the pages of rewritten streams (decision 2 of the coordinator at
    /// the second stop of P3; ISO 32000-2 §14.5).
    pub pages: Vec<usize>,
    /// Forms painting the edited images (themselves or through a nested form), ascending, without
    /// repeats: they get `/LastModified` with `/PieceInfo` (the coordinator's ruling on forms, P3;
    /// ISO 32000-2 Table 93).
    pub forms: Vec<ObjId>,
    /// Holders: where and which records.
    pub slots: Vec<(Slot, BTreeSet<Entry>)>,
    /// Names of the entry that are taken — `avoid` of `add_resource`.
    pub avoid: BTreeSet<Name>,
    /// New space objects.
    pub new_spaces: usize,
    /// Edited places.
    pub edits: usize,
}

fn resources_error(id: ObjId, text: &str) -> Error {
    Error::new("parts.resources", text.to_string()).at(id)
}

fn category_key(spaces: bool) -> &'static [u8] {
    match spaces {
        true => b"ColorSpace",
        false => b"ExtGState",
    }
}

/// Place of the category names in the resource dictionary `res` of object `id` (the `/Resources`
/// key is already passed by `path`).
fn in_resources(
    doc: &Document,
    res: &Dict,
    id: ObjId,
    path: Vec<&'static [u8]>,
    spaces: bool,
) -> Result<Slot, Error> {
    let key = category_key(spaces);
    Ok(match res.get(key) {
        Some(Object::Ref(g)) => {
            let value = doc.value(*g)?;
            if !value
                .as_ref()
                .is_some_and(|v| v.object().and_then(Object::as_dict).is_some())
            {
                return Err(resources_error(
                    *g,
                    &format!("/{} is not a dictionary", String::from_utf8_lossy(key)),
                ));
            }
            Slot::InPlace {
                id: *g,
                path: Vec::new(),
                create: None,
            }
        }
        Some(Object::Dict(_)) => {
            let mut path = path;
            path.push(key);
            Slot::InPlace {
                id,
                path,
                create: None,
            }
        }
        _ => Slot::InPlace {
            id,
            path,
            create: Some(key),
        },
    })
}

/// The indirect resource dictionary `r`.
fn indirect(doc: &Document, r: ObjId, spaces: bool) -> Result<Slot, Error> {
    let value = doc
        .value(r)?
        .ok_or_else(|| resources_error(r, "/Resources is a reference to a missing object"))?;
    let Some(res) = value.object().and_then(Object::as_dict) else {
        return Err(resources_error(r, "/Resources is not a dictionary"));
    };
    in_resources(doc, res, r, Vec::new(), spaces)
}

fn slot(doc: &Document, holder: Holder, spaces: bool) -> Result<Slot, Error> {
    match holder {
        Holder::Page(number) => {
            let page = doc
                .page(number)
                .transpose()?
                .ok_or_else(|| Error::new("parts.resources", format!("no page {number}")))?;
            let id = page.id();
            match page.dict().get(b"Resources") {
                Some(Object::Ref(r)) => indirect(doc, *r, spaces),
                Some(Object::Dict(res)) => match res.get(category_key(spaces)) {
                    Some(Object::Ref(_)) => {
                        in_resources(doc, res, ObjId::new(0, 0), Vec::new(), spaces)
                    }
                    _ => Ok(Slot::Page { number, id, spaces }),
                },
                _ => Ok(Slot::Page { number, id, spaces }),
            }
        }
        Holder::Caller(id) => Err(resources_error(id, "a caller holds no new name")),
        Holder::Stream(id) => {
            let value = doc
                .value(id)?
                .ok_or_else(|| resources_error(id, "the stream of the place is not found"))?;
            let Some(dict) = value.dict() else {
                return Err(resources_error(
                    id,
                    "the stream of the place has no dictionary",
                ));
            };
            match dict.get(b"Resources") {
                Some(Object::Ref(r)) => indirect(doc, *r, spaces),
                Some(Object::Dict(res)) => in_resources(doc, res, id, vec![b"Resources"], spaces),
                _ => Err(resources_error(
                    id,
                    &format!(
                        "the stream needs the name {}, it has no /Resources of its own",
                        String::from_utf8_lossy(category_key(spaces))
                    ),
                )),
            }
        }
    }
}

/// Keys of the category dictionary of the holder (to choose a free name).
fn slot_names(doc: &Document, slot: &Slot) -> Result<Vec<Name>, Error> {
    let Slot::InPlace { id, path, create } = slot else {
        return Ok(Vec::new());
    };
    if create.is_some() {
        return Ok(Vec::new());
    }
    let Some(value) = doc.value(*id)? else {
        return Ok(Vec::new());
    };
    let mut dict = value.dict();
    for key in path {
        dict = dict.and_then(|d| d.get(key)).and_then(Object::as_dict);
    }
    Ok(dict.map_or_else(Vec::new, |d| d.iter().map(|(k, _)| k.clone()).collect()))
}

/// Number of the name `pdfeN`.
fn pdfe_number(name: &[u8]) -> Option<u64> {
    let digits = name.strip_prefix(b"pdfe")?;
    if digits.is_empty() || digits.len() > 18 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

fn gs_bytes(name: &Name) -> Vec<u8> {
    let mut out = b"/".to_vec();
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(b" gs");
    out
}

fn malformed_number() -> Error {
    Error::new(
        "parts.color",
        "the number of the new colour does not read back to the same f32".to_string(),
    )
}

/// Number of the state `vals` by first appearance (`None` — empty) and memory growth: a map record
/// and the capacity of `states`.
fn intern(
    index: &mut BTreeMap<Vals, usize>,
    states: &mut Vec<Vals>,
    vals: Vals,
) -> (Option<usize>, usize) {
    if vals == Vals::default() {
        return (None, 0);
    }
    let (cap, len) = (states.capacity(), index.len());
    let i = *index.entry(vals).or_insert_with(|| {
        states.push(vals);
        states.len() - 1
    });
    let grow = (index.len() - len) * entry::<Vals, usize>()
        + grown(cap, states.capacity(), std::mem::size_of::<Vals>());
    (Some(i), grow)
}

/// Memory of the holder path (a `Vec` of keys).
fn slot_size(slot: &Slot) -> usize {
    match slot {
        Slot::InPlace { path, .. } => path.capacity() * std::mem::size_of::<&[u8]>(),
        Slot::Page { .. } => 0,
    }
}

/// Memory of a name: `Arc<[u8]>` with counters.
fn name_size(name: &Name) -> usize {
    (2 * std::mem::size_of::<usize>() + name.as_bytes().len()).next_multiple_of(8)
}

/// Memory of a value copy (`clone`: the capacity of a `Vec` equals its length; a name is a shared
/// `Arc`).
fn object_size(object: &Object) -> usize {
    match object {
        Object::Str(bytes) => bytes.len(),
        Object::Array(items) => {
            items.len() * std::mem::size_of::<Object>()
                + items.iter().map(object_size).sum::<usize>()
        }
        Object::Dict(dict) => dict
            .iter()
            .map(|(_, v)| {
                std::mem::size_of::<(Name, Object)>() + std::mem::size_of::<u32>() + object_size(v)
            })
            .sum(),
        _ => 0,
    }
}

/// A sorted set from an iterator without exact size: a `Vec` by `push`, the sort buffer (audit
/// measurement, §5).
fn set_temp(len: usize, size: usize) -> usize {
    pushed(len) * size + sort_scratch(len, size)
}

/// Bytes of the new colour of a side (`design.md` §6a).
fn color_bytes(
    color: &ColorVal,
    stroke: bool,
    space_names: &BTreeMap<u32, Name>,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let put = |bits: u32, out: &mut Vec<u8>| -> Result<(), Error> {
        out.extend_from_slice(number(bits).ok_or_else(malformed_number)?.as_bytes());
        out.push(b' ');
        Ok(())
    };
    let op: &[u8] = match color {
        ColorVal::Gray(g) => {
            put(*g, &mut out)?;
            b"g"
        }
        ColorVal::Cmyk(values) => {
            for v in values {
                put(*v, &mut out)?;
            }
            b"k"
        }
        ColorVal::Sep { def, tint } => {
            let name = space_names
                .get(def)
                .ok_or_else(|| Error::new("parts.color", "no space name".to_string()))?;
            ifpdf_cos::write::object(&mut out, &Object::Name(name.clone()))
                .map_err(|e| Error::new("parts.color", e.message))?;
            out.push(b' ');
            out.extend_from_slice(if stroke { b"CS " } else { b"cs " });
            put(*tint, &mut out)?;
            b"scn"
        }
        ColorVal::Other => {
            return Err(Error::new(
                "parts.color",
                "the target is not a colour".to_string(),
            ));
        }
    };
    match stroke {
        true => out.extend(op.to_ascii_uppercase()),
        false => out.extend_from_slice(op),
    }
    Ok(out)
}

/// Edits of streams, states, spaces, names and holders of the plan. `between` — before and after
/// the call of `taken_names` (S1-76 measurement, T1; for an empty plan — two calls in a row). The
/// memory count is in `meter` (brief S1-76 P2).
pub(crate) fn write(
    doc: &Document,
    edits: &[Edit],
    images: &[ImageEdit],
    defs: &Defs,
    meter: &mut Meter,
    between: &mut dyn FnMut(),
) -> Result<Written, Error> {
    if edits.is_empty() && images.is_empty() {
        between();
        between();
        return Ok(Written::default());
    }
    // States and spaces by first appearance.
    let mut index: BTreeMap<Vals, usize> = BTreeMap::new();
    let mut states: Vec<Vals> = Vec::new();
    let mut space_index: BTreeMap<u32, usize> = BTreeMap::new();
    let mut space_defs: Vec<u32> = Vec::new();
    let space_entry = entry::<u32, usize>();
    type Use = (Option<usize>, Option<usize>, Vec<usize>);
    meter.charge(edits.len() * std::mem::size_of::<Use>(), "states of places")?;
    let mut uses: Vec<Use> = Vec::with_capacity(edits.len());
    for edit in edits {
        let (set, a) = intern(&mut index, &mut states, edit.set);
        let (back, b) = match edit.restore {
            Some(vals) => intern(&mut index, &mut states, vals),
            None => (None, 0),
        };
        let mut grow = a + b;
        let mut used = Vec::new();
        for color in edit.colors.iter().flatten() {
            if let ColorVal::Sep { def, .. } = color {
                let (cap, len) = (space_defs.capacity(), space_index.len());
                let i = *space_index.entry(*def).or_insert_with(|| {
                    space_defs.push(*def);
                    space_defs.len() - 1
                });
                grow += (space_index.len() - len) * space_entry
                    + grown(cap, space_defs.capacity(), std::mem::size_of::<u32>());
                used.push(i);
            }
        }
        grow += used.capacity() * std::mem::size_of::<usize>();
        uses.push((set, back, used));
        meter.charge(grow, "states of places")?;
    }
    // Image spaces (P3): the Separation of the target is the same object as for vector parts; they
    // have no names.
    let named = space_defs.len();
    let mut indexed: Vec<(Option<usize>, u8, Table)> = Vec::new();
    let mut indexed_index: BTreeMap<(Option<usize>, u8, Table), usize> = BTreeMap::new();
    type Array = (Option<usize>, u8, Table);
    let array_entry = entry::<Array, usize>();
    meter.charge(
        images.len() * std::mem::size_of::<(ObjId, ImageTarget, bool)>(),
        "image edits",
    )?;
    let mut image_list = Vec::with_capacity(images.len());
    for image in images {
        let (cap, len) = (space_defs.capacity(), space_index.len());
        let (array_cap, arrays) = (indexed.capacity(), indexed_index.len());
        let mut space_of = |def: u32| {
            *space_index.entry(def).or_insert_with(|| {
                space_defs.push(def);
                space_defs.len() - 1
            })
        };
        let mut array = |key: (Option<usize>, u8, Table)| {
            *indexed_index.entry(key.clone()).or_insert_with(|| {
                indexed.push(key);
                indexed.len() - 1
            })
        };
        let target = match &image.space {
            ImageSpace::Sep { def } => ImageTarget::Space(space_of(*def)),
            ImageSpace::Cmyk { hival, table } => {
                ImageTarget::Indexed(array((None, *hival, Table::Str(table.clone()))))
            }
            ImageSpace::IndexedSep { def, hival, table } => {
                let base = space_of(*def);
                ImageTarget::Indexed(array((Some(base), *hival, table.clone())))
            }
        };
        // A new array: a map record and two copies of the key with the table (the map and
        // `indexed`).
        let mut grow = (space_index.len() - len) * space_entry
            + grown(cap, space_defs.capacity(), std::mem::size_of::<u32>())
            + grown(array_cap, indexed.capacity(), std::mem::size_of::<Array>());
        if indexed_index.len() > arrays
            && let Some((_, _, Table::Str(bytes))) = indexed.last()
        {
            grow += array_entry + 2 * bytes.len();
        } else if indexed_index.len() > arrays {
            grow += array_entry;
        }
        image_list.push((image.id, target, image.drop_decode));
        meter.charge(grow, "image spaces")?;
    }
    // Holders.
    let mut slots: BTreeMap<Slot, BTreeSet<Entry>> = BTreeMap::new();
    let mut slot_order: Vec<Slot> = Vec::new();
    let mut known: BTreeMap<(Holder, bool), Slot> = BTreeMap::new();
    // Map records at the worst key order (brief S1-76 P3, T5).
    let known_entry = entry::<(Holder, bool), Slot>();
    let slot_entry = entry::<Slot, BTreeSet<Entry>>();
    let entry_leaf = leaf::<Entry, ()>();
    let entry_next = entry::<Entry, ()>();
    // The map `slots` goes to `Written::slots` as a list; its records are before that.
    let mut slots_held = 0;
    let mut callers: BTreeSet<ObjId> = BTreeSet::new();
    for (edit, (set, back, used)) in edits.iter().zip(&uses) {
        for holder in &edit.holders {
            if let Holder::Caller(id) = holder {
                if callers.insert(*id) {
                    meter.charge(entry::<ObjId, ()>(), "caller forms")?;
                }
                continue;
            }
            let mut entries: Vec<(bool, Entry)> = Vec::new();
            entries.extend(set.map(|i| (false, Entry::State(i))));
            entries.extend(back.map(|i| (false, Entry::State(i))));
            entries.extend(used.iter().map(|i| (true, Entry::Space(*i))));
            for (spaces, entry) in entries {
                let mut grow = 0;
                let slot = match known.get(&(*holder, spaces)) {
                    Some(slot) => slot.clone(),
                    None => {
                        let slot = slot(doc, *holder, spaces)?;
                        known.insert((*holder, spaces), slot.clone());
                        grow += known_entry + slot_size(&slot);
                        slot
                    }
                };
                let (size, cap, len) = (slot_size(&slot), slot_order.capacity(), slots.len());
                let list = slots.entry(slot.clone()).or_insert_with(|| {
                    slot_order.push(slot);
                    BTreeSet::new()
                });
                let was = list.len();
                list.insert(entry);
                grow += match (was, list.len() > was) {
                    (_, false) => 0,
                    (0, true) => entry_leaf,
                    (_, true) => entry_next,
                };
                if slots.len() > len {
                    // Map key and a copy in `slot_order`.
                    slots_held += slot_entry + size;
                    grow += slot_entry
                        + 2 * size
                        + grown(cap, slot_order.capacity(), std::mem::size_of::<Slot>());
                }
                meter.charge(grow, "resource holders")?;
            }
        }
    }
    // Names: greater than the largest `pdfeN` among the taken names of the entry; one counter for
    // states and spaces.
    let pages: Vec<usize> = (1..=doc.page_count()).collect();
    meter.charge(
        pages.capacity() * std::mem::size_of::<usize>(),
        "pages of the document",
    )?;
    between();
    let taken = ifpdf_content::edit::taken_names(doc, &pages).map_err(Error::from)?;
    between();
    // Result of the call (T4): records and names; on moving to `avoid` the records are released,
    // the names move. The block of entry names is on the former charge (brief S1-76 P3, T6): it
    // holds the bytes of the shared `Arc` names and both sets at once.
    let taken_entry = leaf::<(Category, Name), ()>() / 6;
    let taken_names: usize = taken.iter().map(|(_, name)| name_size(name)).sum();
    let taken_held = taken.len() * taken_entry;
    meter.charge(taken_held + taken_names, "input names")?;
    let avoid_entry = leaf::<Name, ()>() / 6;
    let name_temp = 2 * taken.len() * std::mem::size_of::<Name>();
    meter.charge(taken.len() * avoid_entry + name_temp, "input names")?;
    let mut avoid: BTreeSet<Name> = taken.into_iter().map(|(_, name)| name).collect();
    meter.release(taken_held + name_temp);
    // Names of the callers of page-held places (brief S1-73-P3, D4), both categories.
    let caller_slots = callers.iter().flat_map(|id| {
        [false, true].map(|spaces| match slot(doc, Holder::Stream(*id), spaces) {
            Ok(slot) => slot,
            // No readable dictionary: no names to avoid.
            Err(_) => Slot::Page {
                number: 0,
                id: None,
                spaces,
            },
        })
    });
    for slot in slot_order.iter().cloned().chain(caller_slots) {
        let slot = &slot;
        let len = avoid.len();
        avoid.extend(slot_names(doc, slot)?);
        // Insertion one by one — by the general rule (brief S1-76 P3, T6).
        meter.charge((avoid.len() - len) * entry::<Name, ()>(), "input names")?;
    }
    let start = avoid
        .iter()
        .filter_map(|n| pdfe_number(n.as_bytes()))
        .max()
        .map_or(1, |n| n.saturating_add(1));
    let total = (states.len() + named) as u64;
    let mut names: Vec<Name> = (0..total)
        .map(|i| Name::new(format!("pdfe{}", start.saturating_add(i))))
        .collect();
    let name_bytes: usize = names.iter().map(name_size).sum();
    meter.charge(
        names.capacity() * std::mem::size_of::<Name>() + name_bytes,
        "new names",
    )?;
    let space_name_list = names.split_off(states.len());
    let space_names: BTreeMap<u32, Name> = space_defs
        .iter()
        .take(named)
        .copied()
        .zip(space_name_list.iter().cloned())
        .collect();
    meter.charge(
        space_name_list.capacity() * std::mem::size_of::<Name>()
            + space_names.len() * entry::<u32, Name>(),
        "new names",
    )?;
    // Streams: insertions by place, for one place — the end earlier than the start of the next.
    type Insert = (Pos, u8, usize, Vec<u8>);
    let mut inserts: Vec<Insert> = Vec::new();
    for (seq, (edit, (set, back, _))) in edits.iter().zip(&uses).enumerate() {
        let (Some(first), Some(last)) = (edit.spans.first(), edit.spans.last()) else {
            continue;
        };
        let mut head: Vec<Vec<u8>> = Vec::new();
        if let Some(name) = set.and_then(|i| names.get(i)) {
            head.push(gs_bytes(name));
        }
        for (i, color) in edit.colors.iter().enumerate() {
            if let Some(color) = color {
                head.push(color_bytes(color, i == 1, &space_names)?);
            }
        }
        let mut tail: Vec<Vec<u8>> = Vec::new();
        for back in edit.backs.iter().flatten() {
            tail.push(back.to_vec());
        }
        if let Some(name) = back.and_then(|i| names.get(i)) {
            tail.push(gs_bytes(name));
        }
        let (mut before, after) = match edit.method {
            Method::Wrap => (b"q ".to_vec(), b"\nQ".to_vec()),
            Method::Insert => {
                let mut after = b"\n".to_vec();
                after.extend(tail.join(&b' '));
                (Vec::new(), after)
            }
        };
        before.extend(head.join(&b' '));
        before.push(b'\n');
        let (cap, bytes) = (inserts.capacity(), before.capacity() + after.capacity());
        inserts.push((last.to, 0, seq, after));
        inserts.push((first.from, 1, seq, before));
        meter.charge(
            grown(cap, inserts.capacity(), std::mem::size_of::<Insert>()) + bytes,
            "insertions into streams",
        )?;
    }
    let scratch = sort_scratch(inserts.len(), std::mem::size_of::<Insert>());
    meter.charge(scratch, "insertions into streams")?;
    inserts.sort_by(|a, b| {
        (a.0.stream.id(), a.0.offset, a.1, a.2).cmp(&(b.0.stream.id(), b.0.offset, b.1, b.2))
    });
    meter.release(scratch);
    // The bytes of insertions move into `Rewrite` without a copy; its `Vec` of edits grows by
    // doubling, from 4 (audit measurement, §5); the `inserts` buffer is released after the loop.
    let inserts_held = inserts.capacity() * std::mem::size_of::<Insert>();
    let mut rewrite = Rewrite::new();
    let mut rewrite_cap = 0;
    for (k, (at, _, _, bytes)) in inserts.into_iter().enumerate() {
        rewrite.insert(Scope::Object, at, bytes);
        if k >= rewrite_cap {
            let cap = (2 * rewrite_cap).max(4);
            meter.charge(
                (cap - rewrite_cap) * REWRITE_EDIT,
                "insertions into streams",
            )?;
            rewrite_cap = cap;
        }
    }
    meter.release(inserts_held);
    // Space objects: a whole indirect object — a reference, a direct one and `New` — a new object.
    let mut new_spaces = 0;
    meter.charge(
        space_defs.len() * std::mem::size_of::<(SpaceObj, Option<Name>)>(),
        "space objects",
    )?;
    let mut spaces = Vec::with_capacity(space_defs.len());
    let space_name_list = space_name_list
        .into_iter()
        .map(Some)
        .chain(std::iter::repeat(None));
    for (def, name) in space_defs.iter().zip(space_name_list) {
        let src = defs
            .list
            .get(*def as usize)
            .ok_or_else(|| Error::new("parts.color", "no definition".to_string()))?;
        let obj = match &src.src {
            DefSrc::Whole(id) => SpaceObj::Existing(*id),
            DefSrc::Direct(object) | DefSrc::New(object) => {
                new_spaces += 1;
                meter.charge(object_size(object), "space objects")?;
                SpaceObj::Put(object.clone())
            }
        };
        spaces.push((obj, name));
    }
    // Result: the new `Vec` lists; the former buffers and the records of the `slots` map are
    // released.
    meter.charge(
        states.len() * std::mem::size_of::<(Vals, Name)>()
            + slot_order.len() * std::mem::size_of::<(Slot, BTreeSet<Entry>)>(),
        "result of the write",
    )?;
    let old = states.capacity() * std::mem::size_of::<Vals>()
        + names.capacity() * std::mem::size_of::<Name>()
        + slot_order.capacity() * std::mem::size_of::<Slot>()
        + slots_held;
    let states = states.into_iter().zip(names).collect();
    let slots = slot_order
        .into_iter()
        .map(|slot| {
            let list = slots.remove(&slot).unwrap_or_default();
            (slot, list)
        })
        .collect();
    meter.release(old);
    // Pages and forms of the edited images: the set — for the time of assembly.
    let page_count: usize = images.iter().map(|image| image.pages.len()).sum();
    let form_count: usize = images.iter().map(|image| image.forms.len()).sum();
    let temp = set_temp(page_count, std::mem::size_of::<usize>())
        + set_temp(form_count, std::mem::size_of::<ObjId>());
    meter.charge(temp, "pages and forms of images")?;
    let image_pages: Vec<usize> = images
        .iter()
        .flat_map(|image| image.pages.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let image_forms: Vec<ObjId> = images
        .iter()
        .flat_map(|image| image.forms.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    meter.release(temp);
    meter.charge(
        image_pages.capacity() * std::mem::size_of::<usize>()
            + image_forms.capacity() * std::mem::size_of::<ObjId>(),
        "pages and forms of images",
    )?;
    Ok(Written {
        rewrite,
        states,
        spaces,
        slots,
        avoid,
        new_spaces: new_spaces + indexed.len(),
        indexed,
        images: image_list,
        pages: image_pages,
        forms: image_forms,
        edits: edits.len() + images.len(),
    })
}

fn state_dict(vals: &Vals) -> Dict {
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
    if let Some(v) = vals.stroke {
        dict.insert(Name::new("OP"), Object::Bool(v));
    }
    if let Some(v) = vals.fill {
        dict.insert(Name::new("op"), Object::Bool(v));
    }
    if let Some(v) = vals.mode {
        dict.insert(Name::new("OPM"), Object::Int(i64::from(v)));
    }
    dict
}

fn malformed(text: &str) -> ifpdf_model::Error {
    ifpdf_model::Error::new(ErrorKind::Malformed, text.to_string())
}

/// Dictionary by key path inside `dict`: edit `f`.
fn in_dict(
    dict: &mut Dict,
    path: &[&[u8]],
    f: &mut dyn FnMut(&mut Dict),
) -> Result<(), ifpdf_model::Error> {
    let Some((key, rest)) = path.split_first() else {
        f(dict);
        return Ok(());
    };
    let name = Name::new(key.to_vec());
    let Some(mut child) = dict.insert(name.clone(), Object::Null) else {
        return Err(malformed(
            "the resource dictionary changed before the write",
        ));
    };
    let result = match &mut child {
        Object::Dict(inner) => in_dict(inner, rest, f),
        _ => Err(malformed(
            "the resource dictionary changed before the write",
        )),
    };
    dict.insert(name, child);
    result
}

/// Apply the write to the document in one transaction.
pub(crate) fn apply(
    doc: &mut Document,
    written: &Written,
    warnings: &[Warning],
    options: &EditOptions,
    touch: bool,
) -> Result<Applied, Error> {
    let mut warnings = warnings.to_vec();
    if written.edits == 0 {
        return Ok(Applied {
            warnings,
            objects: Vec::new(),
            touched: Touched::default(),
        });
    }
    let prepared = written.rewrite.clone().prepare(doc)?;
    let mut objects = Vec::new();
    let mut rewritten = (Vec::new(), Vec::new());
    let edited = doc.edit_pages(|edit| {
        let mut ids = Vec::with_capacity(written.states.len());
        for (vals, _) in &written.states {
            let id = edit
                .batch()
                .add(Put::Object(Object::Dict(state_dict(vals))))?;
            ids.push(id);
            objects.push(id);
        }
        let mut space_ids = Vec::with_capacity(written.spaces.len());
        for (obj, _) in &written.spaces {
            let id = match obj {
                SpaceObj::Existing(id) => *id,
                SpaceObj::Put(object) => {
                    let id = edit.batch().add(Put::Object(object.clone()))?;
                    objects.push(id);
                    id
                }
            };
            space_ids.push(id);
        }
        // Indexed arrays and image dictionaries (P3): the stream data is not touched.
        let mut indexed_ids = Vec::with_capacity(written.indexed.len());
        for (base, hival, table) in &written.indexed {
            let base = match base {
                None => Object::Name(Name::new("DeviceCMYK")),
                Some(i) => Object::Ref(
                    *space_ids
                        .get(*i)
                        .ok_or_else(|| malformed("no space of the Indexed base"))?,
                ),
            };
            let table = match table {
                Table::Ref(id) => Object::Ref(*id),
                Table::Str(bytes) => Object::Str(bytes.to_vec()),
            };
            let array = Object::Array(vec![
                Object::Name(Name::new("Indexed")),
                base,
                Object::Int(i64::from(*hival)),
                table,
            ]);
            let id = edit.batch().add(Put::Object(array))?;
            objects.push(id);
            indexed_ids.push(id);
        }
        for (id, target, drop_decode) in &written.images {
            let value = match target {
                ImageTarget::Space(i) => space_ids.get(*i),
                ImageTarget::Indexed(i) => indexed_ids.get(*i),
            }
            .copied()
            .ok_or_else(|| malformed("no new space of the image"))?;
            edit.batch().edit(*id, |put| match put {
                Put::Stream { dict, .. } => {
                    dict.insert(Name::new("ColorSpace"), Object::Ref(value));
                    if *drop_decode {
                        dict.remove(b"Decode");
                    }
                    Ok(())
                }
                Put::Object(_) => Err(malformed("the image is not a stream")),
            })?;
            objects.push(*id);
        }
        let entry = |e: &Entry| -> Option<(Name, Object, bool)> {
            match e {
                Entry::State(i) => {
                    let (_, name) = written.states.get(*i)?;
                    Some((name.clone(), Object::Ref(*ids.get(*i)?), false))
                }
                Entry::Space(i) => {
                    let (_, name) = written.spaces.get(*i)?;
                    Some((name.clone()?, Object::Ref(*space_ids.get(*i)?), true))
                }
            }
        };
        for (slot, list) in &written.slots {
            match slot {
                Slot::InPlace { id, path, create } => {
                    let entries: Vec<(Name, Object, bool)> =
                        list.iter().filter_map(entry).collect();
                    edit.batch().edit(*id, |put| {
                        let root: &mut Dict = match put {
                            Put::Object(Object::Dict(dict)) => dict,
                            Put::Stream { dict, .. } => dict,
                            Put::Object(_) => {
                                return Err(malformed("the resource holder is not a dictionary"));
                            }
                        };
                        let mut put_all = |dict: &mut Dict| {
                            if let Some(key) = create {
                                let mut sub = Dict::default();
                                for (name, value, _) in &entries {
                                    sub.insert(name.clone(), value.clone());
                                }
                                dict.insert(Name::new(key.to_vec()), Object::Dict(sub));
                                return;
                            }
                            for (name, value, _) in &entries {
                                dict.insert(name.clone(), value.clone());
                            }
                        };
                        in_dict(root, path, &mut put_all)
                    })?;
                    objects.push(*id);
                }
                Slot::Page { number, id, .. } => {
                    for (name, value, spaces) in list.iter().filter_map(entry) {
                        let category = match spaces {
                            true => Category::ColorSpace,
                            false => Category::ExtGState,
                        };
                        let got = edit.add_resource(
                            *number,
                            category,
                            value,
                            Some(name.clone()),
                            &written.avoid,
                        )?;
                        if got != name {
                            return Err(ifpdf_model::Error::new(
                                ErrorKind::Argument,
                                format!(
                                    "internal error: the name {} is taken on page {number}",
                                    String::from_utf8_lossy(name.as_bytes())
                                ),
                            ));
                        }
                    }
                    objects.extend(*id);
                }
            }
        }
        let out = match touch {
            true => prepared.commit(edit, options, &written.pages, &written.forms)?,
            false => prepared.commit_untouched(edit)?,
        };
        objects.extend(out.streams.iter().map(|(_, new)| *new));
        rewritten = (out.pages, out.forms);
        Ok(out.warnings)
    })?;
    for edited in edited {
        warnings.push(Warning {
            object: None,
            code: edited.code,
            text: edited.text,
        });
    }
    objects.sort_unstable();
    objects.dedup();
    let touched = match touch {
        true => Touched::default(),
        false => Touched {
            pages: rewritten
                .0
                .into_iter()
                .chain(written.pages.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            forms: rewritten
                .1
                .into_iter()
                .chain(written.forms.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        },
    };
    Ok(Applied {
        warnings,
        objects,
        touched,
    })
}
