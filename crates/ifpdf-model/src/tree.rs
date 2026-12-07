//! Дерево страниц (§7.7.3) — всё при открытии, обход в глубину по порядку `/Kids`,
//! без рекурсии.
//!
//! Строже Ghostscript (толкование к дереву, `docs/DECISIONS.md`, 2026-11-27): всё
//! дерево проверяется при открытии; повтор страницы или узла с разными наследуемыми
//! атрибутами на путях, цикл в `/Kids` и `/Count` узла, не равный числу его листьев, —
//! отказ, хотя Ghostscript в части таких файлов молчит.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use ifpdf_cos::{Body, Error, Limits, ObjId, Object, Parsed};

use crate::read::{Got, Reader, kind_of, limit, malformed, number, warning};
use crate::value::{Step, Value};

/// Наследуемые атрибуты (табл. 30) и их номера в записи.
pub(crate) const RESOURCES: usize = 0;
pub(crate) const MEDIA: usize = 1;
pub(crate) const CROP: usize = 2;
pub(crate) const ROTATE: usize = 3;
pub(crate) const ATTRIBUTES: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

/// Сырое значение атрибута в записи узла или страницы. Копия — только у числа, имени,
/// `null`, ссылки и массива не длиннее 4 элементов (иной элемент — `null`: для боксов
/// это «не число»); словари не копируются.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Raw {
    Absent,
    Value(Object),
    /// `/Resources` — прямой словарь в самой записи.
    Holder,
    /// Иное: тип и длина для текста отказа.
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

/// Узел или страница дерева: место словаря и свои сырые наследуемые атрибуты.
#[derive(Clone, Debug)]
pub(crate) struct Record {
    /// Косвенный объект, где лежит словарь: сам узел или содержащий объект.
    pub(crate) holder: ObjId,
    pub(crate) path: Vec<Step>,
    pub(crate) attrs: [Raw; 4],
    /// Свой `/UserUnit`: не наследуется (табл. 30), читается только у страницы.
    pub(crate) user_unit: Raw,
    /// Держатель, закреплённый при открытии (бриф S1-32, Р3): словарь записи лежит в
    /// чужом объекте (путь не пуст) или запись — узел со своим прямым `/Resources`.
    /// `Page::read` берёт его, а не разбирает держателя заново.
    pub(crate) pinned: Option<Pinned>,
}

/// `Arc` держателя записи из памяти сборки вида: у всех записей одного держателя — один
/// и тот же. `Debug` печатает вес, а не тело.
#[derive(Clone)]
pub(crate) struct Pinned(pub(crate) Arc<Parsed>);

impl fmt::Debug for Pinned {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Pinned({} items)", self.0.items)
    }
}

/// Объект по ссылке из атрибута MediaBox, CropBox, `/Rotate`, `/UserUnit` или из
/// элемента такого прямоугольника, прочитанный при открытии один раз на объект (ревью
/// диффа S1-11, п. 4). Отказ по нему — по-прежнему на шаге `page`.
#[derive(Clone, Debug)]
pub(crate) enum Deref {
    /// Ссылка на отсутствующий или свободный объект.
    Missing,
    /// Ошибка `File::get`.
    Failed(Error),
    Stream,
    /// Значение в том же виде, что сырое значение записи.
    Object(Raw),
}

impl Record {
    pub(crate) fn id(&self) -> Option<ObjId> {
        self.path.is_empty().then_some(self.holder)
    }
}

/// Источник атрибута страницы: запись ближайшего предка по пути `/Kids` с этим
/// ключом и было ли выше неё значение не `null`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Source {
    pub(crate) record: Option<usize>,
    pub(crate) above: bool,
}

/// Страница: её запись и источники четырёх атрибутов на её пути.
#[derive(Clone, Debug)]
pub(crate) struct PageEntry {
    pub(crate) record: usize,
    pub(crate) sources: [Source; 4],
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tree {
    pub(crate) records: Vec<Record>,
    pub(crate) pages: Vec<PageEntry>,
    /// Ссылки из MediaBox, CropBox, `/Rotate` и `/UserUnit` записей.
    pub(crate) derefs: BTreeMap<ObjId, Deref>,
    /// Дети записи по порядку `/Kids` (номера записей, с повторами): у узла — `Some`, у
    /// страницы — `None`. Нужно правке дерева (бриф S1-26, Р5); корень — запись 0.
    pub(crate) kids: Vec<Option<Vec<usize>>>,
}

/// `/Count` узла как в файле.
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
        /// Открыт — стоит на пути от корня.
        open: bool,
        leaves: usize,
    },
}

/// Узел на пути обхода.
struct Frame {
    record: usize,
    /// Массив `/Kids`; `None` — у узла нет `/Kids`.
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
    /// Элементов `/Kids` с повторами: не больше `limits.entries`.
    references: usize,
    /// Дерево без страниц допустимо (бриф S1-27, Р5).
    allow_empty: bool,
}

/// Прочитать дерево страниц каталога. Дерево без страниц — отказ (правило gs), кроме
/// `allow_empty`: документ без исходника, `Document::new` (бриф S1-27, Р5).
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
    let pages = builder.expand(root)?;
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
        kids,
    })
}

/// Ссылки из MediaBox, CropBox, `/Rotate` и `/UserUnit` всех записей и из элементов
/// этих прямоугольников — один `get` на объект. Тяжёлый объект по ссылке из многих
/// страниц не перечитывается на каждой, даже если кеш его вытеснил.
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
    // Только номера элементов прямоугольника по ссылке, без копии значения: огромное
    // имя по ссылке из многих записей не копируется на каждую (ревью диффа S1-11,
    // перепроверка, п. 2).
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
            // Прямоугольник по ссылке: его элементы — тоже, на один уровень.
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

    /// Корень — значение `/Pages` каталога: ссылка или прямой словарь (табл. 28).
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
        // Корень — всегда узел (табл. 29).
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

    /// Запись словаря дерева со своими сырыми атрибутами; `node` — узел (корень или
    /// `/Type /Pages`). Держатель закрепляется `Arc` значения: это `Arc` памяти сборки,
    /// потому что держатель здесь — узел, массив `/Kids` по ссылке или каталог, а не
    /// объект листа (бриф S1-32, Р3).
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

    /// Узел: `/Count` и `/Kids`. Корень без `/Kids` — отказ; иной узел без `/Kids` —
    /// `pdf.page_tree` и 0 листьев.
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
            Got::Absent => {
                self.note(place, "/Pages node has no /Kids (Table 29)");
                None
            }
            Got::Missing(target) => {
                return Err(self.refuse(
                    place,
                    format!("/Kids refers to a missing object {}", number(target)),
                ));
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

    /// Обход в глубину по порядку `/Kids`: записи, виды, листья узлов и `/Count`.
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

    /// Элемент `index` массива `/Kids` узла `parent`. Новый узел — кадр для обхода.
    fn kid(&mut self, parent: usize, kids: &Value, index: usize) -> Result<Option<Frame>, Error> {
        let at = self.holder(parent);
        // Повторные ссылки считаются наравне с первыми: без повторов элементов `/Kids`
        // не больше, чем словарей дерева.
        self.references += 1;
        if self.references > self.limits.entries {
            return Err(limit(
                self.reader.file(),
                at,
                "too many /Kids items in the page tree with repeats",
            ));
        }
        // Повтор узнаётся по номеру до чтения (бриф S1-32, Р1, место 1): узел на пути —
        // цикл, иначе те же страницы ещё раз.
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
        // Объект по ссылке списывается из бюджета сборки после `type_of`, и только у
        // узла: объект листа сборка разбирает один раз и не держит (бриф S1-32, Р2).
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

    /// `/Parent` ребёнка — ссылка на родителя по `/Kids` (табл. 29, 30); иначе
    /// `pdf.page_tree`. Наследование `/Parent` не читает.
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

    /// Узел пройден: число листьев с повторами и сверка с `/Count` (табл. 29).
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

    /// Атрибуты `record` поверх унаследованных `parent`.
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

    /// Страницы по порядку обхода с повторами и источники их атрибутов по пути
    /// `/Kids` (§7.7.3.4). Узлов с повторами — не больше `limits.entries`.
    fn expand(&self, root: usize) -> Result<Vec<PageEntry>, Error> {
        let mut pages = Vec::new();
        let start = self.apply(&[Source::default(); 4], root);
        let mut stack = vec![(root, 0usize, start)];
        let mut visits = 1usize;
        while let Some((record, next, sources)) = stack.last_mut() {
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
            match self.kinds.get(kid) {
                Some(Kind::Leaf) => pages.push(PageEntry {
                    record: kid,
                    sources: inherited,
                }),
                Some(Kind::Node { .. }) => {
                    visits += 1;
                    if visits > self.limits.entries {
                        return Err(limit(
                            self.reader.file(),
                            self.holder(kid),
                            "too many page tree nodes with repeats",
                        ));
                    }
                    stack.push((kid, 0, inherited));
                }
                None => {}
            }
        }
        Ok(pages)
    }

    /// Повтор страницы: наследуемые атрибуты на всех её путях равны — один источник
    /// или равные сырые значения; иначе отказ (толкование к дереву, отступление (а)).
    fn repeats(&self, pages: &[PageEntry]) -> Result<(), Error> {
        let mut first: BTreeMap<usize, &PageEntry> = BTreeMap::new();
        // Пары записей, у которых атрибут уже сравнен и равен: огромное значение не
        // сравнивается заново на каждом повторе (ревью диффа S1-11, перепроверка).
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
