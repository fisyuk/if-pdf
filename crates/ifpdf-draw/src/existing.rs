//! The colourants of an existing document (brief S1-27, R8; decision 5 of `review.md`).
//!
//! At the first commit into a document with an original the registry reads once the `/ColorSpace`
//! of the effective resources of all pages in order: the Separation spaces themselves and the
//! `/Colorants` members of DeviceN. The first definition of a name in page order is the one the own
//! colourant is compared with; another definition of the same name later is a sign of divergence.
//! Resources that cannot be read — the page is skipped with `draw.ink_scan`.
//!
//! An object by reference is parsed once per check (re-review of the edits of part 2, item 5, and
//! the question to it): a shared `/ColorSpace` subdictionary, a space, the DeviceN attributes,
//! `/Colorants` and their members, an alternate colour space, a Lab dictionary, a tint transform
//! and an ICC profile — by object number, an error too. The colourants of a shared object go into
//! the check once: a repeat adds no work and gives no false 'other definition'.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object, Warning};
use ifpdf_model::{Category, Document, Resources};

use crate::error::warning;
use crate::ink::{Alt, Def};
use crate::pdf::{number_of, numbers_of};

/// A found colourant definition.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    /// The definition; `None` — the space does not reduce to type 2 with `/N 1` and a known
    /// alternate colour space: such a colourant is always 'other'.
    pub(crate) def: Option<Def>,
    /// The space is an indirect object: a drawing resource may refer to it.
    pub(crate) id: Option<ObjId>,
    /// The document has another definition of the same name.
    pub(crate) conflict: bool,
}

/// The document colourants by name.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inks {
    by_name: BTreeMap<Vec<u8>, Found>,
}

impl Inks {
    pub(crate) fn get(&self, name: &[u8]) -> Option<&Found> {
        self.by_name.get(name)
    }

    fn add(&mut self, name: Vec<u8>, found: Found) {
        match self.by_name.get_mut(&name) {
            None => {
                self.by_name.insert(name, found);
            }
            Some(first) => {
                let same_object = first.id.is_some() && first.id == found.id;
                let same_def = match (&first.def, &found.def) {
                    (Some(a), Some(b)) => a.same(b),
                    _ => false,
                };
                if !same_object && !same_def {
                    first.conflict = true;
                }
            }
        }
    }
}

/// A space parse error: the code and the text.
struct Broken(String);

/// What is remembered during one `scan`.
///
/// ICCBased profiles of alternates (security review of part 2): the fingerprint is by stream
/// number, each stream is decompressed at most once; the decompression of all streams counts
/// against one `work` counter for the whole `scan` (the document limit `file_bytes`), of each — at
/// most `icc_bytes`. A failed decompression uses up the whole stream budget (re-review, item 2):
/// otherwise streams that hit `icc_bytes` get around the ceiling. A profile for which the rest of
/// the counter was not enough has no fingerprint: the colourant is 'other' (`None`), one warning
/// `draw.ink_scan` per `scan`.
///
/// Other objects by reference — by number (re-review, item 5, and the question to it): thousands of
/// places referring to one large object parse it once; a parse error is remembered the same way.
struct Memo {
    icc_bytes: usize,
    total: usize,
    work: Work,
    known: BTreeMap<ObjId, Option<[u8; 32]>>,
    exhausted: bool,
    alts: BTreeMap<ObjId, Result<Option<Alt>, String>>,
    labs: BTreeMap<ObjId, Result<Option<Alt>, String>>,
    tints: BTreeMap<ObjId, Result<Option<Ends>, String>>,
    units: BTreeMap<(Role, ObjId), Result<Pieces, String>>,
}

/// The colourants of a shared object.
type Pieces = Rc<[Piece]>;

/// What the object serves as in a space: the parse depends on it, so the key of remembering is the
/// role and the number.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Role {
    /// A value of the `/ColorSpace` subdictionary.
    Space,
    /// The DeviceN attributes — the fifth element of the array.
    Attributes,
    /// The `/Colorants` value of the attributes.
    Colorants,
    /// A member of `/Colorants`.
    Member,
}

/// The colourants of an object in order: its own, or a shared object by reference — its colourants
/// go into the check once (`commit`).
enum Piece {
    Ink(Vec<u8>, Found),
    Shared(Role, ObjId, Pieces),
}

/// Add the colourants `pieces` to `inks`; a shared object — only the first time per `scan`.
fn commit(inks: &mut Inks, added: &mut BTreeSet<(Role, ObjId)>, pieces: &[Piece]) {
    for piece in pieces {
        match piece {
            Piece::Ink(name, found) => inks.add(name.clone(), found.clone()),
            Piece::Shared(role, id, inner) => {
                if added.insert((*role, *id)) {
                    commit(inks, added, inner);
                }
            }
        }
    }
}

impl Memo {
    /// The value by the key `key` from the table `table` or read by `read` and remembered: one
    /// parse per `scan`, an error too.
    fn once<K: Ord, T: Clone>(
        &mut self,
        table: fn(&mut Memo) -> &mut BTreeMap<K, Result<T, String>>,
        key: K,
        read: impl FnOnce(&mut Memo) -> Result<T, Broken>,
    ) -> Result<T, Broken> {
        if let Some(known) = table(self).get(&key) {
            return known.clone().map_err(Broken);
        }
        let read = read(self);
        let kept = match &read {
            Ok(value) => Ok(value.clone()),
            Err(Broken(text)) => Err(text.clone()),
        };
        table(self).insert(key, kept);
        read
    }

    /// The colourants of `object` in the role `role` — into `pieces`: by reference — one parse per
    /// `scan`.
    fn piece(
        &mut self,
        doc: &Document,
        role: Role,
        object: &Object,
        pieces: &mut Vec<Piece>,
    ) -> Result<(), Broken> {
        let Object::Ref(id) = object else {
            pieces.extend(read(doc, role, object, self)?);
            return Ok(());
        };
        let id = *id;
        let found = self.once(
            |memo| &mut memo.units,
            (role, id),
            |memo| read(doc, role, object, memo).map(Rc::from),
        )?;
        pieces.push(Piece::Shared(role, id, found));
        Ok(())
    }

    fn digest(&mut self, doc: &Document, id: ObjId) -> Option<[u8; 32]> {
        if let Some(known) = self.known.get(&id) {
            return *known;
        }
        let digest = self.read(doc, id);
        self.known.insert(id, digest);
        digest
    }

    fn read(&mut self, doc: &Document, id: ObjId) -> Option<[u8; 32]> {
        let Ok(Some(parsed)) = doc.get(id) else {
            return None;
        };
        let Body::Stream(stream) = &parsed.body else {
            return None;
        };
        let budget = self.icc_bytes.min(self.work.left());
        let mut bytes = Vec::new();
        let decoded = doc.decode(stream, budget, &mut self.work, |block| {
            bytes.extend_from_slice(block)
        });
        match decoded {
            Ok(_) => Some(crate::image::icc_digest(&bytes)),
            Err(error) => {
                self.work = Work::new(self.work.left().saturating_sub(budget));
                // A limit, while the rest of the counter was less than `icc_bytes`: the profile did
                // not get enough of the shared counter (an unreadable stream is simply 'other').
                if error.kind == ErrorKind::Limit && budget < self.icc_bytes {
                    self.exhausted = true;
                }
                None
            }
        }
    }

    /// The alternate colour space `object` by number, if it is a reference.
    fn alt(&mut self, doc: &Document, object: &Object) -> Result<Option<Alt>, Broken> {
        let Object::Ref(id) = object else {
            return alt(doc, object, self);
        };
        self.once(|memo| &mut memo.alts, *id, |memo| alt(doc, object, memo))
    }

    /// The tint transform `object` by number, if it is a reference.
    fn tint(&mut self, doc: &Document, object: &Object) -> Result<Option<Ends>, Broken> {
        let Object::Ref(id) = object else {
            return tint(doc, object);
        };
        self.once(|memo| &mut memo.tints, *id, |_| tint(doc, object))
    }
}

/// Read the colourants of all pages of the document.
pub(crate) fn scan(doc: &Document, icc_bytes: usize) -> (Inks, Vec<Warning>) {
    let mut inks = Inks::default();
    let mut warnings = Vec::new();
    let total = doc.store().limits().file_bytes;
    let mut memo = Memo {
        icc_bytes,
        total,
        work: Work::new(total),
        known: BTreeMap::new(),
        exhausted: false,
        alts: BTreeMap::new(),
        labs: BTreeMap::new(),
        tints: BTreeMap::new(),
        units: BTreeMap::new(),
    };
    // A repeat of resources (re-review of the edits of part 2, item 1, and the security review):
    // the key is the holder of the `/Resources` dictionary and the place in it (`keyed`). A
    // dictionary by reference and the top-level `/Resources` value of an indirect page or node are
    // one per holder, read once. Another direct dictionary — the own one of a direct page or of a
    // direct intermediate node from `/Kids` (Table 29 requires indirect references) — shares the
    // holder with others: it is always read, and its spaces count against `direct` with the
    // `entries` ceiling of the document (a repeat of a node in the tree multiplies the reads);
    // beyond that — `draw.ink_scan`.
    let mut seen: BTreeSet<(ObjId, Place)> = BTreeSet::new();
    // A shared `/ColorSpace` subdictionary by reference — once per `scan`, as the holder.
    let mut categories: BTreeSet<ObjId> = BTreeSet::new();
    let mut added: BTreeSet<(Role, ObjId)> = BTreeSet::new();
    let ceiling = doc.store().limits().entries;
    let mut direct = 0usize;
    let mut capped = false;
    for number in 1..=doc.page_count() {
        let skip = |warnings: &mut Vec<Warning>, code: &str, text: String| {
            warnings.push(warning(
                "draw.ink_scan",
                format!("page {number}: colourants are not read ({code}): {text}"),
            ));
        };
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            Some(Err(error)) => {
                skip(&mut warnings, error.code(), error.message);
                continue;
            }
            None => break,
        };
        let resources = page.resources();
        let key = keyed(doc, resources);
        let own = key.is_none();
        if let Some(key) = key {
            if !seen.insert(key) {
                continue;
            }
        } else if capped {
            continue;
        }
        if let Some(Object::Ref(id)) = resources.dict().get(b"ColorSpace")
            && !categories.insert(*id)
        {
            continue;
        }
        let entries = match resources.entries(Category::ColorSpace) {
            Ok(read) => read.value,
            Err(error) => {
                skip(&mut warnings, error.code(), error.message);
                continue;
            }
        };
        if own {
            direct = direct.saturating_add(entries.len());
            if direct > ceiling {
                capped = true;
                warnings.push(warning(
                    "draw.ink_scan",
                    format!(
                        "page {number}: direct /Resources inside /Kids gave more than {ceiling} spaces — they are not read further"
                    ),
                ));
                continue;
            }
        }
        let mut pieces = Vec::new();
        let mut broken = None;
        for (_, value) in &entries {
            // The value by reference was already dereferenced by the subdictionary: its number is
            // `id()`.
            let read = match (value.id(), value.object()) {
                (Some(id), _) => memo.piece(doc, Role::Space, &Object::Ref(id), &mut pieces),
                (None, Some(object)) => memo.piece(doc, Role::Space, object, &mut pieces),
                (None, None) => Ok(()),
            };
            if let Err(Broken(text)) = read {
                broken = Some(text);
                break;
            }
        }
        if let Some(text) = broken {
            skip(&mut warnings, "pdf.malformed", text);
            continue;
        }
        commit(&mut inks, &mut added, &pieces);
    }
    if memo.exhausted {
        warnings.push(warning(
            "draw.ink_scan",
            format!(
                "decompression of the ICCBased profiles of alternates used up {} bytes: some colourants are not checked and are considered different",
                memo.total
            ),
        ));
    }
    (inks, warnings)
}

/// The place of the resource dictionary in the holder: the holder itself (came by reference) or the
/// top-level `/Resources` value.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Place {
    Whole,
    Top,
}

/// The key of a repeat of the page resources: the holder and the place, if the dictionary is the
/// holder itself or its top-level `/Resources`; otherwise (or no resources) — `None`. The
/// dictionary is compared by pointer, and with another parse of the holder (the file cache evicted
/// it or `cache_items: 0`) — by value: dictionaries of one holder equal by value give the same
/// colourants, so the skip is right then too.
fn keyed(doc: &Document, resources: &Resources<'_>) -> Option<(ObjId, Place)> {
    let holder = resources.holder()?;
    let parsed = doc.get(holder).ok()??;
    let Body::Object(Object::Dict(whole)) = &parsed.body else {
        return None;
    };
    let dict = resources.dict();
    let same = |other: &Dict| std::ptr::eq(other, dict) || other == dict;
    if same(whole) {
        return Some((holder, Place::Whole));
    }
    match whole.get(b"Resources") {
        Some(Object::Dict(top)) if same(top) => Some((holder, Place::Top)),
        _ => None,
    }
}

/// The value by reference or as is.
fn resolve(doc: &Document, object: &Object) -> Result<Resolved, Broken> {
    match object {
        Object::Ref(id) => match doc.get(*id) {
            Ok(Some(parsed)) => Ok(match &parsed.body {
                Body::Object(object) => Resolved::Object(object.clone(), Some(*id)),
                Body::Stream(_) => Resolved::Stream,
            }),
            Ok(None) => Err(Broken(format!(
                "reference to a missing object {} {}",
                id.num, id.r#gen
            ))),
            Err(error) => Err(Broken(error.to_string())),
        },
        other => Ok(Resolved::Object(other.clone(), None)),
    }
}

enum Resolved {
    Object(Object, Option<ObjId>),
    Stream,
}

/// The colourants of `object` (a reference or a value) in the role `role`. A space: Separation or
/// the `/Colorants` members of the DeviceN attributes (§8.6.6.5, Table 71); other spaces give no
/// colourants. The attributes, `/Colorants` and the members — by reference through `Memo::piece`.
fn read(
    doc: &Document,
    role: Role,
    object: &Object,
    memo: &mut Memo,
) -> Result<Vec<Piece>, Broken> {
    let (object, id) = match resolve(doc, object)? {
        Resolved::Object(object, id) => (Some(object), id),
        Resolved::Stream => (None, None),
    };
    let mut pieces = Vec::new();
    match (role, &object) {
        (Role::Space, Some(Object::Array(items))) => {
            match items.first().and_then(Object::as_name) {
                Some(b"Separation") => pieces.push(separation(doc, items, id, memo)?),
                Some(b"DeviceN") => {
                    if let Some(attributes) = items.get(4) {
                        memo.piece(doc, Role::Attributes, attributes, &mut pieces)?;
                    }
                }
                _ => {}
            }
        }
        (Role::Space, _) => {}
        (Role::Attributes, Some(Object::Dict(attributes))) => {
            if let Some(colorants) = attributes.get(b"Colorants") {
                memo.piece(doc, Role::Colorants, colorants, &mut pieces)?;
            }
        }
        (Role::Attributes, _) => {
            return Err(Broken("DeviceN attributes are not a dictionary".into()));
        }
        (Role::Colorants, Some(Object::Dict(colorants))) => {
            for (_, member) in colorants.iter() {
                memo.piece(doc, Role::Member, member, &mut pieces)?;
            }
        }
        (Role::Colorants, _) => return Err(Broken("/Colorants is not a dictionary".into())),
        (Role::Member, None) => return Err(Broken("/Colorants member is a stream".into())),
        (Role::Member, Some(Object::Array(items))) => {
            if items.first().and_then(Object::as_name) != Some(b"Separation") {
                return Err(Broken("/Colorants member is not a Separation".into()));
            }
            pieces.push(separation(doc, items, id, memo)?);
        }
        (Role::Member, Some(_)) => return Err(Broken("/Colorants member is not an array".into())),
    }
    Ok(pieces)
}

/// `[/Separation /name alt f]`.
fn separation(
    doc: &Document,
    items: &[Object],
    id: Option<ObjId>,
    memo: &mut Memo,
) -> Result<Piece, Broken> {
    let [_, colorant, alternate, function, ..] = items else {
        return Err(Broken("Separation is shorter than four items".into()));
    };
    let Some(colorant) = colorant.as_name() else {
        return Err(Broken("Separation colourant name is not a name".into()));
    };
    let alt = memo.alt(doc, alternate)?;
    let def = match (alt, memo.tint(doc, function)?) {
        (Some(alt), Some((c0, c1))) => Some(Def { alt, c0, c1 }),
        _ => None,
    };
    Ok(Piece::Ink(
        colorant.to_vec(),
        Found {
            def,
            id,
            conflict: false,
        },
    ))
}

/// An alternate colour space: a device name, Lab or ICCBased (the fingerprint of the decompressed
/// profile, at most `icc_bytes`, `Memo`); anything else and an unreadable profile — `None` (the
/// comparison gives 'other').
fn alt(doc: &Document, object: &Object, memo: &mut Memo) -> Result<Option<Alt>, Broken> {
    let object = match resolve(doc, object)? {
        Resolved::Object(object, _) => object,
        Resolved::Stream => return Ok(None),
    };
    match &object {
        Object::Name(name) => Ok(match name.as_bytes() {
            b"DeviceCMYK" => Some(Alt::Device("DeviceCMYK")),
            b"DeviceRGB" => Some(Alt::Device("DeviceRGB")),
            b"DeviceGray" => Some(Alt::Device("DeviceGray")),
            _ => None,
        }),
        Object::Array(items) if items.first().and_then(Object::as_name) == Some(b"Lab") => {
            let Some(params) = items.get(1) else {
                return Err(Broken("Lab without a dictionary".into()));
            };
            match params {
                Object::Ref(id) => memo.once(|memo| &mut memo.labs, *id, |_| lab(doc, params)),
                _ => lab(doc, params),
            }
        }
        Object::Array(items) if items.first().and_then(Object::as_name) == Some(b"ICCBased") => {
            let Some(Object::Ref(id)) = items.get(1) else {
                return Ok(None);
            };
            Ok(memo.digest(doc, *id).map(|digest| Alt::Icc { digest }))
        }
        _ => Ok(None),
    }
}

/// The alternate `[/Lab params]` from the dictionary `params` (a reference or a value).
fn lab(doc: &Document, params: &Object) -> Result<Option<Alt>, Broken> {
    let params = match resolve(doc, params)? {
        Resolved::Object(Object::Dict(dict), _) => dict,
        _ => return Err(Broken("Lab dictionary is not a dictionary".into())),
    };
    let Some(white) = params.get(b"WhitePoint").and_then(numbers_of) else {
        return Err(Broken("Lab has no /WhitePoint".into()));
    };
    // The default /Range is [-100 100 -100 100] (§8.6.5.4, Table 65).
    let range = params
        .get(b"Range")
        .and_then(numbers_of)
        .unwrap_or_else(|| vec![-100.0, 100.0, -100.0, 100.0]);
    Ok(Some(Alt::Lab { white, range }))
}

/// `C0` and `C1` of a type 2 function.
type Ends = (Vec<f64>, Vec<f64>);

/// A tint transform: type 2, `/N 1`, `/C0` and `/C1` (the defaults of Table 40); anything else —
/// `None`.
fn tint(doc: &Document, object: &Object) -> Result<Option<Ends>, Broken> {
    let dict = match resolve(doc, object)? {
        Resolved::Object(Object::Dict(dict), _) => dict,
        Resolved::Stream => return Ok(None),
        Resolved::Object(..) => return Ok(None),
    };
    if dict.get(b"FunctionType").and_then(number_of) != Some(2.0)
        || dict.get(b"N").and_then(number_of) != Some(1.0)
    {
        return Ok(None);
    }
    let c0 = match dict.get(b"C0") {
        None => vec![0.0],
        Some(object) => match numbers_of(object) {
            Some(values) => values,
            None => return Ok(None),
        },
    };
    let c1 = match dict.get(b"C1") {
        None => vec![1.0],
        Some(object) => match numbers_of(object) {
            Some(values) => values,
            None => return Ok(None),
        },
    };
    Ok(Some((c0, c1)))
}
