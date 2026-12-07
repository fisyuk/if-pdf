//! Where the ink names live (brief S1-43, R3): a pass over all live objects of the document in the
//! order of numbers. It finds the container places of names: the Separation and DeviceN arrays, the
//! dictionary keys under `/Colorants`, `/MixingHints` (`/Solidities`, `/DotGain`,
//! `/PrintingOrder`), the `/Process /Components` of an NChannel, the halftones of type 5,
//! `/SeparationInfo /DeviceColorant`. The values under `/PieceInfo` and the objects reachable only
//! through them are not read (private application data).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::Entry;
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Parsed};

use crate::plan::Budget;
use crate::{Error, Warning};

/// A step of a path inside an object.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Key(Name),
    Index(usize),
}

/// Ключи полутона типа 5, которые не краски (ISO 32000-1 табл. 134).
pub(crate) const HALFTONE_KEYS: &[&[u8]] = &[b"Type", b"HalftoneType", b"HalftoneName", b"Default"];
/// Ключ `Default` `/Solidities` и `/DotGain` (табл. 73).
pub(crate) const DEFAULT_KEY: &[&[u8]] = &[b"Default"];

/// What lies in a container.
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    /// `[/Separation /A alt f]`: the name is element 1.
    Separation,
    /// The array of names of a DeviceN; for an NChannel, `nchannel`.
    Names { nchannel: bool },
    /// The dictionary keys are inks, except the listed ones.
    Keys(&'static [&'static [u8]]),
    /// `/PrintingOrder`: the elements are inks, a repeat after the replacement is removed.
    Order,
    /// `/Process /Components` of an NChannel: only the names `names` change (the spot inks of the
    /// array of names of the same NChannel), the process ones never. The set is a membership check
    /// without a pass over the list (item 16 of the diff review of part 1).
    Components { names: BTreeSet<Vec<u8>> },
    /// The `/SeparationInfo` dictionary: the value of `/DeviceColorant` is a name or a string.
    DeviceColorant,
}

/// A name place: the holder object, the path in it, the role, the names found (bytes).
#[derive(Clone, Debug)]
pub struct Container {
    pub id: ObjId,
    pub path: Vec<Step>,
    pub role: Role,
    pub names: Vec<Vec<u8>>,
    /// The order of the walk: the object number, then the order inside the object.
    pub order: (u32, usize),
    /// For a Separation, the alternate and the function (elements 2 and 3), as in the file: one
    /// shared value per definition, not a copy per ink (diff review of part 1, C1).
    pub definition: Option<Arc<(Object, Object)>>,
    /// For `/DeviceColorant` as a string, the UTF-16BE encoding.
    pub utf16: Option<bool>,
}

/// A form with `/PieceInfo` and its own `/Resources` (R7): a part of the result of the walk
/// [`Walk::piece_forms`].
#[derive(Clone, Debug)]
pub struct PieceForm {
    pub id: ObjId,
    pub resources: Object,
}

/// A DeviceN space (brief S1-44, R4): the holder of the array and the path to it; an array of names
/// by reference is its object. The elements are not copied (the memory of the walk, Zh4 S1-43): the
/// plan reads them at the holder, only for the spaces with names to remove.
#[derive(Clone, Debug)]
pub struct Space {
    pub id: ObjId,
    pub path: Vec<Step>,
    pub names: Option<ObjId>,
}

/// The result of the walk.
#[derive(Debug, Default)]
pub struct Walk {
    pub containers: Vec<Container>,
    /// The DeviceN spaces in the order of the walk (the removal of a plate, S1-44).
    pub spaces: Vec<Space>,
    /// `/SeparationInfo /ColorSpace` by reference: the removal of a plate does not change them
    /// (S1-44, R4, re-review M4).
    pub separation_spaces: BTreeSet<ObjId>,
    pub warnings: Vec<Warning>,
    /// The forms with `/PieceInfo`.
    pub piece_forms: Vec<PieceForm>,
    /// The objects reachable only through `/PieceInfo`.
    pub private: BTreeSet<ObjId>,
}

/// Живые объекты документа по номерам: записи исходника (прямые и члены `/ObjStm`) и
/// правки слоя изменений (новые, изменённые; освобождённые — долой).
pub(crate) fn live(doc: &Document) -> Result<Vec<ObjId>, Error> {
    let mut ids: BTreeMap<u32, ObjId> = BTreeMap::new();
    if let Some(file) = doc.store().file() {
        for (&number, entry) in &file.index().entries {
            match entry {
                Entry::Direct { r#gen, .. } => {
                    ids.insert(number, ObjId::new(number, *r#gen));
                }
                Entry::Packed { .. } => {
                    ids.insert(number, ObjId::new(number, 0));
                }
                _ => {}
            }
        }
    }
    for id in doc.store().changed().collect::<Vec<_>>() {
        match doc.get(id)? {
            Some(_) => {
                ids.insert(id.num, id);
            }
            None => {
                ids.remove(&id.num);
            }
        }
    }
    Ok(ids.into_values().collect())
}

/// Ссылки значения: вне значений `/PieceInfo` и внутри них.
fn references(object: &Object, inside: bool, out: &mut Vec<ObjId>, piece: &mut Vec<ObjId>) {
    match object {
        Object::Ref(id) => match inside {
            true => piece.push(*id),
            false => out.push(*id),
        },
        Object::Array(items) => {
            for item in items {
                references(item, inside, out, piece);
            }
        }
        Object::Dict(dict) => dict_references(dict, inside, out, piece),
        _ => {}
    }
}

fn dict_references(dict: &Dict, inside: bool, out: &mut Vec<ObjId>, piece: &mut Vec<ObjId>) {
    for (key, value) in dict.iter() {
        let inner = inside || key.as_bytes() == b"PieceInfo";
        references(value, inner, out, piece);
    }
}

/// Частные данные (как `piece_private` `census.py`): C — замыкание по всем ссылкам от
/// значений `/PieceInfo`; L — замыкание по ссылкам вне `/PieceInfo` от объектов не из
/// C и от `/Root` и `/Info` трейлера; частные — C − L. Нечитаемый объект — без ссылок
/// (предупреждение даёт обход).
fn private(doc: &Document, ids: &[ObjId]) -> Result<BTreeSet<ObjId>, Error> {
    let known: BTreeMap<u32, ObjId> = ids.iter().map(|id| (id.num, *id)).collect();
    let mut outside: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
    let mut all: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
    let mut start = Vec::new();
    for &id in ids {
        let Ok(Some(parsed)) = doc.get(id) else {
            continue;
        };
        let (mut out, mut piece) = (Vec::new(), Vec::new());
        match &parsed.body {
            Body::Object(object) => references(object, false, &mut out, &mut piece),
            Body::Stream(stream) => dict_references(&stream.dict, false, &mut out, &mut piece),
        }
        start.extend(piece.iter().copied());
        let mut every = out.clone();
        every.extend(piece);
        outside.insert(id, out);
        all.insert(id, every);
    }
    if start.is_empty() {
        return Ok(BTreeSet::new());
    }
    let live = |id: &ObjId| known.get(&id.num) == Some(id);
    let closure = |from: Vec<ObjId>, edges: &BTreeMap<ObjId, Vec<ObjId>>| {
        let mut seen = BTreeSet::new();
        let mut stack = from;
        while let Some(id) = stack.pop() {
            if !live(&id) || !seen.insert(id) {
                continue;
            }
            if let Some(next) = edges.get(&id) {
                stack.extend(next.iter().copied());
            }
        }
        seen
    };
    let reached = closure(start, &all);
    let mut roots: Vec<ObjId> = ids
        .iter()
        .copied()
        .filter(|id| !reached.contains(id))
        .collect();
    // `/Root` и `/Info` трейлера — публичные всегда: ссылка из `/PieceInfo` на каталог
    // не делает документ частным (ревью диффа посадки 1, М3).
    let trailer = doc.store().trailer();
    roots.extend(
        [&b"Root"[..], b"Info"]
            .iter()
            .filter_map(|key| trailer.get(key).and_then(Object::as_ref_id)),
    );
    let public = closure(roots, &outside);
    Ok(reached.difference(&public).copied().collect())
}

/// The walk: the name containers of all live objects, except the private ones. The reference
/// resolutions of the places (the attributes and the DeviceN names, `/Process /Components`,
/// `/MixingHints`, the objects by reference) go once per `ObjId`, the elements read go into the
/// shared work budget `budget` (diff review of part 1, C5).
pub fn walk(doc: &Document, budget: &mut Budget) -> Result<Walk, Error> {
    let ids = live(doc)?;
    let private = private(doc, &ids)?;
    let mut walker = Walker {
        doc,
        walk: Walk::default(),
        pending: Vec::new(),
        sequence: 0,
        malformed: BTreeSet::new(),
        budget,
        nchannel: BTreeMap::new(),
        names: BTreeMap::new(),
        located: BTreeMap::new(),
        components: BTreeMap::new(),
        spots: BTreeSet::new(),
        hints: BTreeSet::new(),
        process: BTreeMap::new(),
        cmyk: BTreeMap::new(),
    };
    for &id in &ids {
        if private.contains(&id) {
            continue;
        }
        // Нечитаемый объект — предупреждение, обход идёт дальше (Р3, правило четырёх
        // случаев; ревью диффа посадки 1, Ж5).
        let Some(parsed) = walker.fetch_live(id) else {
            continue;
        };
        walker.sequence = 0;
        let mut path = Vec::new();
        match &parsed.body {
            Body::Object(object) => walker.visit(id, &mut path, object)?,
            Body::Stream(stream) => {
                let dict = &stream.dict;
                if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Form")
                    && dict.contains_key(b"PieceInfo")
                    && let Some(resources) = dict.get(b"Resources")
                {
                    walker.walk.piece_forms.push(PieceForm {
                        id,
                        resources: resources.clone(),
                    });
                }
                walker.dict(id, &mut path, dict)?;
            }
        }
    }
    // Роли объектов по ссылке: массив имён, словарь `/Colorants` и пр.
    let pending = std::mem::take(&mut walker.pending);
    let mut done = BTreeSet::new();
    for (id, role) in pending {
        walker.budget.spend(1)?;
        if private.contains(&id) || !done.insert((id, format!("{role:?}"))) {
            continue;
        }
        let Some(parsed) = walker.fetch(id)? else {
            continue;
        };
        let Body::Object(object) = &parsed.body else {
            continue;
        };
        walker.sequence = 0;
        walker.place(id, Vec::new(), object, role);
    }
    // `/Components` names leave their containers: one pass over the containers, each looks
    // up its own place and its parent's (security review of `ef48b958`: no pass per entry).
    let process = std::mem::take(&mut walker.process);
    if !process.is_empty() {
        walker.budget.spend(walker.walk.containers.len())?;
    }
    let mut walk = walker.walk;
    if !process.is_empty() {
        walk.containers.retain_mut(|container| {
            let Some(places) = process.get(&container.id) else {
                return true;
            };
            if matches!(container.role, Role::Names { .. } | Role::Keys(_))
                && let Some(dropped) = places.get(container.path.as_slice())
            {
                container.names.retain(|name| !dropped.names.contains(name));
            }
            // The `/Colorants` entry of a component is ignored (§8.6.6.5): its Separation
            // is no place of an ink.
            let entry = match container.path.split_last() {
                Some((Step::Key(key), parent)) => places
                    .get(parent)
                    .is_some_and(|dropped| dropped.entries.contains(key.as_bytes())),
                _ => false,
            };
            !(container.role == Role::Separation && entry)
        });
    }
    // Одно место — один контейнер (место может найтись и обходом, и по ссылке, и в двух
    // ролях): правка по итоговой карте имён идёт один раз (ревью диффа посадки 1, Ж2).
    walk.containers
        .sort_by(|a, b| (a.id.num, &a.path, a.order).cmp(&(b.id.num, &b.path, b.order)));
    walk.containers = collapse(std::mem::take(&mut walk.containers));
    walk.containers.sort_by_key(|container| container.order);
    walk.private = private;
    Ok(walk)
}

/// Контейнеры одного места (объект и путь; на входе — подряд, по порядку обхода) — в
/// один: роль `Names` остаётся (у массива имён DeviceN правятся все имена; признак
/// NChannel — у любого из них), иначе — первый по порядку обхода.
fn collapse(containers: Vec<Container>) -> Vec<Container> {
    let mut out: Vec<Container> = Vec::with_capacity(containers.len());
    for container in containers {
        let Some(last) = out
            .last_mut()
            .filter(|last| last.id == container.id && last.path == container.path)
        else {
            out.push(container);
            continue;
        };
        match (&mut last.role, &container.role) {
            (Role::Names { nchannel }, Role::Names { nchannel: other }) => *nchannel |= *other,
            (Role::Names { .. }, _) => {}
            (_, Role::Names { .. }) => {
                let order = last.order;
                *last = container;
                last.order = order;
            }
            _ => {}
        }
    }
    out
}

/// Массив `/Process /Components` NChannel: держатель, путь в нём, имена массива.
#[derive(Debug)]
struct Located {
    holder: ObjId,
    at: Vec<Step>,
    set: BTreeSet<Vec<u8>>,
}

/// Ключи пути от атрибутов NChannel до массива процессных компонент.
const COMPONENTS: &[&[u8]] = &[b"Process", b"Components"];

/// Place of a container: holder object and path in it.
type Place = (ObjId, Vec<Step>);

/// `/Components` names to drop at one place (S1-50 C5b).
#[derive(Default)]
struct Dropped {
    /// Names leaving the names array or `/Colorants` container at the place.
    names: BTreeSet<Vec<u8>>,
    /// `/Colorants` entries (the place is a `/Colorants` dictionary) whose Separation is no
    /// place of an ink.
    entries: BTreeSet<Vec<u8>>,
}

/// Reader of an object by reference: [`Walker::fetch`] (charged) or [`Document::get`].
type Fetch<'f> = dyn FnMut(ObjId) -> Result<Option<Arc<Parsed>>, Error> + 'f;

/// A value read through references, borrowed: inline, or the body of a fetched object.
enum Held<'a> {
    Inline(&'a Object),
    Fetched(Arc<Parsed>),
}

impl Held<'_> {
    /// The value; a stream has none.
    fn object(&self) -> Option<&Object> {
        match self {
            Held::Inline(object) => Some(object),
            Held::Fetched(parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
        }
    }

    /// The dictionary of the value; of a stream, its dictionary.
    fn dict(&self) -> Option<&Dict> {
        match self {
            Held::Inline(object) => object.as_dict(),
            Held::Fetched(parsed) => match &parsed.body {
                Body::Object(object) => object.as_dict(),
                Body::Stream(stream) => Some(&stream.dict),
            },
        }
    }
}

/// `object` through at most 8 references, without a copy; `None` for a missing object or a
/// longer chain.
fn hold<'a>(fetch: &mut Fetch<'_>, object: &'a Object) -> Result<Option<Held<'a>>, Error> {
    let Object::Ref(first) = object else {
        return Ok(Some(Held::Inline(object)));
    };
    let mut id = *first;
    for _ in 0..8 {
        let Some(parsed) = fetch(id)? else {
            return Ok(None);
        };
        let next = match &parsed.body {
            Body::Object(Object::Ref(next)) => Some(*next),
            _ => None,
        };
        match next {
            Some(next) => id = next,
            None => return Ok(Some(Held::Fetched(parsed))),
        }
    }
    Ok(None)
}

struct Walker<'d, 'b> {
    doc: &'d Document,
    walk: Walk,
    /// Объекты по ссылке и их роль: разбираются после обхода.
    pending: Vec<(ObjId, Role)>,
    /// Порядок внутри объекта.
    sequence: usize,
    malformed: BTreeSet<ObjId>,
    /// Общий бюджет работы плана: элементы разрешённых объектов и попадания в кеш.
    budget: &'b mut Budget,
    /// Признак NChannel словаря атрибутов по `ObjId`.
    nchannel: BTreeMap<ObjId, bool>,
    /// Имена массива DeviceN по `ObjId` (читаются только у NChannel).
    names: BTreeMap<ObjId, Arc<BTreeSet<Vec<u8>>>>,
    /// Массив `/Process /Components` по (`ObjId`, число оставшихся ключей пути).
    located: BTreeMap<(ObjId, usize), Option<Arc<Located>>>,
    /// Контейнер `/Process /Components` по месту — номер в `walk.containers`: место,
    /// общее у нескольких NChannel, — один контейнер с объединением их плашек.
    components: BTreeMap<(ObjId, Vec<Step>), usize>,
    /// Учтённые пары (место `/Components`, массив имён по ссылке).
    spots: BTreeSet<(ObjId, Vec<Step>, ObjId)>,
    /// Places (names array, `/Colorants`) of NChannels with a CMYK `/Process` and the
    /// `/Components` names to drop from their containers (S1-50 C5b), by holder and path;
    /// several NChannels at one place merge.
    process: BTreeMap<ObjId, BTreeMap<Vec<Step>, Dropped>>,
    /// [`cmyk_components`] by reference: (`ObjId`, level), level 2 — the attributes, 1 —
    /// the `/Process` of inline attributes.
    cmyk: BTreeMap<(ObjId, u8), Arc<Vec<Vec<u8>>>>,
    /// `/MixingHints` по ссылке — уже разобраны.
    hints: BTreeSet<ObjId>,
}

fn name_of(object: &Object) -> Option<&[u8]> {
    object.as_name()
}

/// Словарь атрибутов DeviceN — NChannel.
fn is_nchannel(object: &Object) -> bool {
    object
        .as_dict()
        .and_then(|dict| dict.get(b"Subtype"))
        .and_then(Object::as_name)
        == Some(b"NChannel")
}

/// Имена-элементы массива.
/// First four `/Process /Components` names of DeviceN attributes whose `/Process
/// /ColorSpace` is CMYK ([`ifpdf_content::cmyk_process_space`]), in order; else empty. These
/// names are process components by place, never plan inks (S1-50 C5b; ISO 32000-2
/// §8.6.6.5).
pub(crate) fn cmyk_components(doc: &Document, attributes: &Object) -> Result<Vec<Vec<u8>>, Error> {
    let mut fetch = |id: ObjId| doc.get(id).map_err(Error::from);
    attributes_components(&mut fetch, attributes)
}

/// [`cmyk_components`] with the reader `fetch`.
fn attributes_components(
    fetch: &mut Fetch<'_>,
    attributes: &Object,
) -> Result<Vec<Vec<u8>>, Error> {
    let Some(attributes) = hold(fetch, attributes)? else {
        return Ok(Vec::new());
    };
    let Some(process) = attributes
        .object()
        .and_then(Object::as_dict)
        .and_then(|dict| dict.get(b"Process"))
    else {
        return Ok(Vec::new());
    };
    process_components(fetch, process)
}

/// First four `/Components` names of a `/Process` dictionary whose `/ColorSpace` is CMYK;
/// else empty.
fn process_components(fetch: &mut Fetch<'_>, process: &Object) -> Result<Vec<Vec<u8>>, Error> {
    let Some(process) = hold(fetch, process)? else {
        return Ok(Vec::new());
    };
    let Some(process) = process.object().and_then(Object::as_dict) else {
        return Ok(Vec::new());
    };
    let Some(space) = process.get(b"ColorSpace") else {
        return Ok(Vec::new());
    };
    let Some(space) = hold(fetch, space)? else {
        return Ok(Vec::new());
    };
    let cmyk = match space.object() {
        Some(Object::Name(family)) => ifpdf_content::cmyk_process_space(family.as_bytes(), None),
        Some(Object::Array(items)) => {
            let family = match items.first() {
                Some(family) => hold(fetch, family)?,
                None => None,
            };
            let n = match items.get(1) {
                Some(stream @ Object::Ref(_)) => match hold(fetch, stream)? {
                    Some(stream) => match stream.dict().and_then(|dict| dict.get(b"N")) {
                        // A number as parsing reads it (`ifpdf-content` `attributes`): Int
                        // or Real, so `/N 4.0` is CMYK.
                        Some(n) => hold(fetch, n)?.and_then(|n| match n.object() {
                            Some(Object::Int(n)) => Some(*n as f64),
                            Some(Object::Real(n)) => Some(n.value()),
                            _ => None,
                        }),
                        None => None,
                    },
                    None => None,
                },
                _ => None,
            };
            family
                .as_ref()
                .and_then(Held::object)
                .and_then(Object::as_name)
                .is_some_and(|family| ifpdf_content::cmyk_process_space(family, n))
        }
        _ => false,
    };
    if !cmyk {
        return Ok(Vec::new());
    }
    let Some(components) = process.get(b"Components") else {
        return Ok(Vec::new());
    };
    // As parsing reads them (`ifpdf-content` `attributes`, `process_place`): elements
    // resolved, non-names skipped, then the first four names.
    let mut names = Vec::new();
    if let Some(held) = hold(fetch, components)?
        && let Some(Object::Array(list)) = held.object()
    {
        for item in list {
            if names.len() == 4 {
                break;
            }
            if let Some(item) = hold(fetch, item)?
                && let Some(name) = item.object().and_then(name_of)
            {
                names.push(name.to_vec());
            }
        }
    }
    Ok(names)
}

fn names_in(list: &[Object]) -> Vec<Vec<u8>> {
    list.iter()
        .filter_map(name_of)
        .map(<[u8]>::to_vec)
        .collect()
}

impl Walker<'_, '_> {
    fn visit(&mut self, id: ObjId, path: &mut Vec<Step>, object: &Object) -> Result<(), Error> {
        match object {
            Object::Array(items) => {
                self.array(id, path, items)?;
                for (index, item) in items.iter().enumerate() {
                    path.push(Step::Index(index));
                    self.visit(id, path, item)?;
                    path.pop();
                }
            }
            Object::Dict(dict) => self.dict(id, path, dict)?,
            _ => {}
        }
        Ok(())
    }

    fn malformed(&mut self, id: ObjId, what: &str) {
        if self.malformed.insert(id) {
            self.walk.warnings.push(Warning {
                object: None,
                code: "inks.malformed",
                text: format!("object {} {}: {what} is not edited", id.num, id.r#gen),
            });
        }
    }

    fn next(&mut self) -> usize {
        self.sequence += 1;
        self.sequence
    }

    /// Объект по ссылке (без копии); элементы — в бюджет работы. Нечитаемый —
    /// предупреждение `inks.malformed` и `None` (ревью диффа посадки 1, Ж5).
    fn fetch(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        let parsed = match self.doc.get(id) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.unreadable(id, &error);
                return Ok(None);
            }
        };
        if let Some(parsed) = &parsed {
            self.budget.spend(parsed.items)?;
        }
        Ok(parsed)
    }

    /// Живой объект обхода (без бюджета: обход идёт по каждому один раз).
    fn fetch_live(&mut self, id: ObjId) -> Option<Arc<Parsed>> {
        match self.doc.get(id) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.unreadable(id, &error);
                None
            }
        }
    }

    fn unreadable(&mut self, id: ObjId, error: &ifpdf_model::Error) {
        self.malformed(id, &format!("object is unreadable ({})", error.code()));
    }

    /// Массив: Separation или DeviceN.
    fn array(&mut self, id: ObjId, path: &[Step], items: &[Object]) -> Result<(), Error> {
        match items.first().and_then(name_of) {
            Some(b"Separation") => match (items.len(), items.get(1).and_then(name_of)) {
                (4, Some(name)) => {
                    let order = (id.num, self.next());
                    let definition = match (items.get(2), items.get(3)) {
                        (Some(alt), Some(tint)) => Some(Arc::new((alt.clone(), tint.clone()))),
                        _ => None,
                    };
                    self.walk.containers.push(Container {
                        id,
                        path: path.to_vec(),
                        role: Role::Separation,
                        names: vec![name.to_vec()],
                        order,
                        definition,
                        utf16: None,
                    });
                }
                _ => self.malformed(id, "/Separation array is not of four elements with a name"),
            },
            Some(b"DeviceN") => {
                if !(4..=5).contains(&items.len()) {
                    self.malformed(id, "/DeviceN array is not of four to five elements");
                    return Ok(());
                }
                let nchannel = match items.get(4) {
                    Some(attributes) => self.nchannel(attributes)?,
                    None => false,
                };
                let Some(object) = items.get(1) else {
                    return Ok(());
                };
                self.walk.spaces.push(Space {
                    id,
                    path: path.to_vec(),
                    names: match object {
                        Object::Ref(target) => Some(*target),
                        _ => None,
                    },
                });
                let mut names_path = path.to_vec();
                names_path.push(Step::Index(1));
                self.assign(id, names_path.clone(), object, Role::Names { nchannel })?;
                // Имена и `/Process /Components` нужны только NChannel.
                if nchannel && let Some(attributes) = items.get(4) {
                    let mut at = path.to_vec();
                    at.push(Step::Index(4));
                    // Names at a `/Components` place of a CMYK `/Process` are process
                    // components, not inks: they leave the names array and `/Colorants`
                    // containers of this NChannel (S1-50 C5b; ISO 32000-2 §8.6.6.5).
                    self.budget.spend(1)?;
                    let cmyk = self.cmyk_components(attributes)?;
                    if !cmyk.is_empty() {
                        let names_at = match object {
                            Object::Ref(target) => (*target, Vec::new()),
                            _ => (id, names_path),
                        };
                        self.drop_components(names_at, &cmyk, false)?;
                        if let Some(colorants_at) = self.colorants_at(id, at.clone(), attributes)? {
                            self.drop_components(colorants_at, &cmyk, true)?;
                        }
                    }
                    if let Some(found) = self.locate(id, at, attributes, COMPONENTS)? {
                        self.components(&found, object, &cmyk)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Place of the `/Colorants` dictionary of DeviceN attributes `attributes` (at `at` in
    /// `holder`), as the walk records containers.
    fn colorants_at(
        &mut self,
        holder: ObjId,
        at: Vec<Step>,
        attributes: &Object,
    ) -> Result<Option<(ObjId, Vec<Step>)>, Error> {
        let (holder, mut at, attributes) = match attributes {
            Object::Ref(target) => match self.fetch(*target)? {
                Some(parsed) => match &parsed.body {
                    Body::Object(object) => (*target, Vec::new(), object.clone()),
                    Body::Stream(_) => return Ok(None),
                },
                None => return Ok(None),
            },
            other => (holder, at, other.clone()),
        };
        match attributes.as_dict().and_then(|dict| dict.get(b"Colorants")) {
            Some(Object::Ref(target)) => Ok(Some((*target, Vec::new()))),
            Some(_) => {
                at.push(Step::Key(Name::new(b"Colorants")));
                Ok(Some((holder, at)))
            }
            None => Ok(None),
        }
    }

    /// [`cmyk_components`] of DeviceN attributes through [`Walker::fetch`]; by reference —
    /// once per `ObjId` of the attributes, or of the `/Process` of inline attributes.
    fn cmyk_components(&mut self, attributes: &Object) -> Result<Arc<Vec<Vec<u8>>>, Error> {
        let key = match attributes {
            Object::Ref(id) => Some((*id, 2)),
            Object::Dict(dict) => match dict.get(b"Process") {
                Some(Object::Ref(id)) => Some((*id, 1)),
                _ => None,
            },
            _ => None,
        };
        if let Some(key) = key
            && let Some(known) = self.cmyk.get(&key)
        {
            self.budget.spend(1)?;
            return Ok(Arc::clone(known));
        }
        let mut fetch = |id: ObjId| self.fetch(id);
        let found = Arc::new(attributes_components(&mut fetch, attributes)?);
        if let Some(key) = key {
            self.cmyk.insert(key, Arc::clone(&found));
        }
        Ok(found)
    }

    /// Names `cmyk` leave the containers at `place` (`colorants`: a `/Colorants` place, its
    /// entries of these names too); several NChannels at one place merge.
    fn drop_components(
        &mut self,
        (id, path): Place,
        cmyk: &[Vec<u8>],
        colorants: bool,
    ) -> Result<(), Error> {
        self.budget.spend(cmyk.len())?;
        let dropped = self.process.entry(id).or_default().entry(path).or_default();
        dropped.names.extend(cmyk.iter().cloned());
        if colorants {
            dropped.entries.extend(cmyk.iter().cloned());
        }
        Ok(())
    }

    /// Признак NChannel атрибутов; по ссылке — один раз на `ObjId`.
    fn nchannel(&mut self, attributes: &Object) -> Result<bool, Error> {
        let Object::Ref(target) = attributes else {
            return Ok(is_nchannel(attributes));
        };
        if let Some(&known) = self.nchannel.get(target) {
            self.budget.spend(1)?;
            return Ok(known);
        }
        let found = match self.fetch(*target)? {
            Some(parsed) => matches!(&parsed.body, Body::Object(object) if is_nchannel(object)),
            None => false,
        };
        self.nchannel.insert(*target, found);
        Ok(found)
    }

    /// Имена массива DeviceN; по ссылке — один раз на `ObjId`.
    fn names(&mut self, object: &Object) -> Result<Arc<BTreeSet<Vec<u8>>>, Error> {
        let Object::Ref(target) = object else {
            let list = match object {
                Object::Array(list) => {
                    self.budget.spend(list.len())?;
                    names_in(list)
                }
                _ => Vec::new(),
            };
            return Ok(Arc::new(list.into_iter().collect()));
        };
        if let Some(known) = self.names.get(target) {
            self.budget.spend(1)?;
            return Ok(Arc::clone(known));
        }
        let found: BTreeSet<Vec<u8>> = match self.fetch(*target)? {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Array(list)) => names_in(list).into_iter().collect(),
                _ => BTreeSet::new(),
            },
            None => BTreeSet::new(),
        };
        let found = Arc::new(found);
        self.names.insert(*target, Arc::clone(&found));
        Ok(found)
    }

    /// Массив по пути ключей `keys` от значения `value` (держатель `holder`, путь `at`):
    /// ссылка меняет держателя; ответ по ссылке — один раз на (`ObjId`, остаток пути).
    fn locate(
        &mut self,
        holder: ObjId,
        at: Vec<Step>,
        value: &Object,
        keys: &[&[u8]],
    ) -> Result<Option<Arc<Located>>, Error> {
        let Object::Ref(target) = value else {
            return self.locate_in(holder, at, value, keys);
        };
        let key = (*target, keys.len());
        if let Some(known) = self.located.get(&key) {
            self.budget.spend(1)?;
            return Ok(known.clone());
        }
        let found = match self.fetch(*target)? {
            Some(parsed) => match &parsed.body {
                Body::Object(object) => self.locate_in(*target, Vec::new(), object, keys)?,
                Body::Stream(_) => None,
            },
            None => None,
        };
        self.located.insert(key, found.clone());
        Ok(found)
    }

    fn locate_in(
        &mut self,
        holder: ObjId,
        mut at: Vec<Step>,
        object: &Object,
        keys: &[&[u8]],
    ) -> Result<Option<Arc<Located>>, Error> {
        let Some((key, rest)) = keys.split_first() else {
            let Object::Array(list) = object else {
                return Ok(None);
            };
            self.budget.spend(list.len())?;
            return Ok(Some(Arc::new(Located {
                holder,
                at,
                set: names_in(list).into_iter().collect(),
            })));
        };
        let Some(child) = object.as_dict().and_then(|dict| dict.get(key)) else {
            return Ok(None);
        };
        match child {
            Object::Ref(_) => self.locate(holder, at, child, rest),
            _ => {
                at.push(Step::Key(Name::new(*key)));
                self.locate_in(holder, at, child, rest)
            }
        }
    }

    /// `/Process /Components` NChannel: меняются только плашки массива имён `names` этого
    /// NChannel. Место, общее у нескольких NChannel, — один контейнер с объединением.
    fn components(
        &mut self,
        found: &Located,
        names: &Object,
        cmyk: &[Vec<u8>],
    ) -> Result<(), Error> {
        let place = (found.holder, found.at.clone());
        if let Object::Ref(list) = names
            && !self.spots.insert((found.holder, found.at.clone(), *list))
        {
            self.budget.spend(1)?;
            return Ok(());
        }
        let names = self.names(names)?;
        // Пересечение — проходом по меньшему множеству.
        let (small, large) = match names.len() <= found.set.len() {
            true => (&*names, &found.set),
            false => (&found.set, &*names),
        };
        self.budget.spend(small.len())?;
        let spots: Vec<Vec<u8>> = small
            .iter()
            .filter(|name| {
                !ifpdf_content::process(name) && !cmyk.contains(*name) && large.contains(*name)
            })
            .cloned()
            .collect();
        if let Some(&index) = self.components.get(&place) {
            // Членство — по множеству роли, не проходом по списку (п. 16 ревью диффа).
            if let Some(Container {
                role: Role::Components { names: set },
                names: list,
                ..
            }) = self.walk.containers.get_mut(index)
            {
                for spot in spots {
                    if set.insert(spot.clone()) {
                        list.push(spot);
                    }
                }
            }
            return Ok(());
        }
        let order = (found.holder.num, self.next());
        self.components.insert(place, self.walk.containers.len());
        self.walk.containers.push(Container {
            id: found.holder,
            path: found.at.clone(),
            role: Role::Components {
                names: spots.iter().cloned().collect(),
            },
            names: spots,
            order,
            definition: None,
            utf16: None,
        });
        Ok(())
    }

    /// Словарь: ключи `/Colorants`, `/MixingHints`, `/SeparationInfo`, полутон типа 5;
    /// затем значения, кроме `/PieceInfo`.
    fn dict(&mut self, id: ObjId, path: &mut Vec<Step>, dict: &Dict) -> Result<(), Error> {
        if dict.get(b"HalftoneType").and_then(Object::as_int) == Some(5) {
            let names = keys_of(dict, HALFTONE_KEYS);
            self.push(id, path.clone(), Role::Keys(HALFTONE_KEYS), names, None);
        }
        for (key, value) in dict.iter() {
            let mut child = path.clone();
            child.push(Step::Key(key.clone()));
            match key.as_bytes() {
                b"Colorants" => self.assign(id, child.clone(), value, Role::Keys(&[]))?,
                b"SeparationInfo" => self.assign(id, child.clone(), value, Role::DeviceColorant)?,
                b"MixingHints" => self.hints(id, child.clone(), value)?,
                _ => {}
            }
        }
        for (key, value) in dict.iter() {
            if key.as_bytes() == b"PieceInfo" {
                continue;
            }
            path.push(Step::Key(key.clone()));
            self.visit(id, path, value)?;
            path.pop();
        }
        Ok(())
    }

    /// `/MixingHints`: `/Solidities` и `/DotGain` — ключи, `/PrintingOrder` — элементы.
    /// По ссылке — один раз на `ObjId` (места — от него).
    fn hints(&mut self, id: ObjId, path: Vec<Step>, value: &Object) -> Result<(), Error> {
        match value {
            Object::Ref(target) => {
                if !self.hints.insert(*target) {
                    self.budget.spend(1)?;
                    return Ok(());
                }
                let Some(parsed) = self.fetch(*target)? else {
                    return Ok(());
                };
                if let Body::Object(Object::Dict(hints)) = &parsed.body {
                    self.hint_places(*target, Vec::new(), hints)?;
                }
                Ok(())
            }
            Object::Dict(hints) => self.hint_places(id, path, hints),
            _ => Ok(()),
        }
    }

    fn hint_places(&mut self, holder: ObjId, at: Vec<Step>, hints: &Dict) -> Result<(), Error> {
        for (key, role) in [
            (&b"Solidities"[..], Role::Keys(DEFAULT_KEY)),
            (b"DotGain", Role::Keys(DEFAULT_KEY)),
            (b"PrintingOrder", Role::Order),
        ] {
            if let Some(child) = hints.get(key) {
                let mut child_path = at.clone();
                child_path.push(Step::Key(Name::new(key)));
                self.assign(holder, child_path, child, role)?;
            }
        }
        Ok(())
    }

    /// Роль значения: по ссылке — объекту (после обхода), прямое — сразу.
    fn assign(
        &mut self,
        id: ObjId,
        path: Vec<Step>,
        value: &Object,
        role: Role,
    ) -> Result<(), Error> {
        match value {
            Object::Ref(target) => self.pending.push((*target, role)),
            other => self.place(id, path, other, role),
        }
        Ok(())
    }

    /// Контейнер по роли, если значение подходящего вида.
    fn place(&mut self, id: ObjId, path: Vec<Step>, value: &Object, role: Role) {
        if let (Role::DeviceColorant, Object::Dict(dict)) = (&role, value)
            && let Some(Object::Ref(space)) = dict.get(b"ColorSpace")
        {
            self.walk.separation_spaces.insert(*space);
        }
        let mut utf16 = None;
        let names: Vec<Vec<u8>> = match (&role, value) {
            (Role::Names { .. } | Role::Order, Object::Array(list)) => names_in(list),
            (Role::Keys(protect), Object::Dict(dict)) => keys_of(dict, protect),
            (Role::DeviceColorant, Object::Dict(dict)) => match dict.get(b"DeviceColorant") {
                Some(Object::Name(name)) => vec![name.as_bytes().to_vec()],
                Some(Object::Str(bytes)) => {
                    utf16 = Some(bytes.starts_with(&[0xFE, 0xFF]));
                    let text = ifpdf_info::text(bytes);
                    match ifpdf_info::name_bytes(&text) {
                        Ok(name) if ifpdf_info::name(&name) == text => vec![name],
                        _ => return,
                    }
                }
                _ => return,
            },
            _ => return,
        };
        self.push(id, path, role, names, utf16);
    }

    fn push(
        &mut self,
        id: ObjId,
        path: Vec<Step>,
        role: Role,
        names: Vec<Vec<u8>>,
        utf16: Option<bool>,
    ) {
        let order = (id.num, self.next());
        self.walk.containers.push(Container {
            id,
            path,
            role,
            names,
            order,
            definition: None,
            utf16,
        });
    }
}

/// Ключи словаря, кроме `protect`.
fn keys_of(dict: &Dict, protect: &[&[u8]]) -> Vec<Vec<u8>> {
    dict.iter()
        .map(|(key, _)| key.as_bytes())
        .filter(|key| !protect.contains(key))
        .map(<[u8]>::to_vec)
        .collect()
}
