//! Память прогона и учёт работы (бриф S1-12, п. 9).
//!
//! Всё, что прогон прочёл, он держит до конца прогона: `Arc` разобранных объектов по
//! `ObjId`, категории ресурсов и найденные `lookup`, распакованные потоки, итоги
//! `visible`. Ни один объект не разбирается прогоном дважды. Элементы объекта,
//! прочитанного целиком, считаются при первом касании. Прямое значение страницы в
//! чужом держателе — словарь прямой страницы в `/Kids` или унаследованный прямой
//! `/Resources` — считается своим поддеревом. Держатель — ближайший косвенный объект,
//! где лежит значение: узел `/Pages` или косвенный массив `/Kids`. Прогон его не
//! списывает, пока не придёт к нему по ссылке: разбор держателя — работа модели (бриф
//! S1-31, Р1–Р2).
//!
//! Общее правило памяти (ревью диффа S1-12, решение координатора): всё, что прогон
//! держит по данным файла, либо делится по объекту (ключ — [`Place`] или `ObjId`, без
//! копии значения на вызов), либо идёт в общий на прогон счёт удержанного
//! (`Spent::held`, предел `Limits::held`, сверх — `Limit`).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_model::filter::Work;
use ifpdf_model::{
    Annotation, Category, Dict, Document, Error, ErrorKind, Layers, Name, ObjId, Object, Page,
    Parsed, Read, ResourceCategory, Resources, Value, Warning,
};

use crate::census::Feature;
use crate::read::Reads;
use crate::{Limits, Spent};

/// Наибольшее число предупреждений одного кода и текста; сверх — одно сводное.
const SAME: usize = 16;

/// Оценка байтов записи памяти: узел дерева, ключ и значение без своих данных.
pub(crate) const ENTRY: usize = 64;

/// Оценка байт на элемент временного списка целей `/OCGs` в модели при промахе
/// `visible` (`Layers::membership` в `ifpdf-model`): элемент списка с запасом на
/// удвоение при росте.
const TARGET: usize = 2 * std::mem::size_of::<Result<ObjId, &'static str>>();

/// Оценка байтов найденного ресурса в памяти контекста: запись, `Value` и место.
const LOOKUP: usize = 3 * ENTRY;

/// Оценка байтов контекста ресурсов: словарь ресурсов и его подсловари.
const CONTEXT: usize = 4 * ENTRY;

/// Предупреждения и починки прогона: без повторов, в порядке появления.
///
/// Разных записей в обоих списках — не больше `Limits::warnings`: текст несёт имена
/// из файла (через `ifpdf_cos::quote`, до 64 байт), и без общего предела N разных имён
/// дали бы N записей. Сверх предела — только счёт по коду, в конце — одна сводная
/// запись на код (ревью безопасности S1-12, п. 2).
#[derive(Default)]
pub(crate) struct Notes {
    pub(crate) warnings: Vec<Warning>,
    pub(crate) repairs: Vec<Warning>,
    cap: usize,
    exact: BTreeSet<(&'static str, String, Option<ObjId>, Option<usize>)>,
    /// Код и текст → сколько было и где сводное.
    kinds: BTreeMap<(&'static str, String), (usize, Option<usize>)>,
    /// Код → сколько записей не вошло сверх предела.
    over: BTreeMap<&'static str, u64>,
}

impl Notes {
    pub(crate) fn new(cap: usize) -> Notes {
        Notes {
            cap,
            ..Notes::default()
        }
    }

    fn full(&self) -> bool {
        self.warnings.len() + self.repairs.len() >= self.cap
    }

    pub(crate) fn push(&mut self, warning: Warning) {
        let exact = (
            warning.code,
            warning.text.clone(),
            warning.object,
            warning.offset,
        );
        if self.exact.contains(&exact) {
            return;
        }
        let key = (warning.code, warning.text.clone());
        let seen = self.kinds.get(&key).copied();
        let count = seen.map_or(0, |(count, _)| count) + 1;
        let summary = seen.and_then(|(_, summary)| summary);
        // Новая запись: первая своего вида, одна из первых SAME или первое сводное.
        let adds = count <= SAME || summary.is_none();
        if adds && self.full() {
            *self.over.entry(warning.code).or_insert(0) += 1;
            return;
        }
        let repair = warning.code == "pdf.gs_repair";
        let list = if repair {
            &mut self.repairs
        } else {
            &mut self.warnings
        };
        let kind = self.kinds.entry(key).or_insert((0, None));
        kind.0 = count;
        if count <= SAME {
            self.exact.insert(exact);
            list.push(warning);
            return;
        }
        let text = format!("{} (more such cases: {})", warning.text, count - SAME);
        match kind.1.and_then(|index| list.get_mut(index)) {
            Some(summary) => summary.text = text,
            None => {
                kind.1 = Some(list.len());
                list.push(Warning { text, ..warning });
            }
        }
    }

    /// Сводные записи сверх предела: по одной на код, в порядке кодов.
    pub(crate) fn finish(&mut self) {
        let cap = self.cap;
        for (code, count) in std::mem::take(&mut self.over) {
            let warning = Warning {
                code,
                text: format!(
                    "limit of {cap} distinct warnings of the run: more entries with this code: {count}"
                ),
                object: None,
                offset: None,
            };
            if code == "pdf.gs_repair" {
                self.repairs.push(warning);
            } else {
                self.warnings.push(warning);
            }
        }
    }
}

/// Место значения ресурса — ключ памяти разобранного (ревью диффа S1-12, п. 3): один
/// объект — одна запись, сколько бы контекстов и имён на него ни ссылалось. Имя входит
/// в ключ только у прямой записи, где от него зависит значение.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Place {
    /// Косвенный объект (в файле — ссылка).
    Object(ObjId),
    /// Прямая запись подсловаря категории, который сам косвенный объект.
    Entry(ObjId, Name),
    /// Прямая запись прямого подсловаря: контекст (один на словарь ресурсов),
    /// категория, имя.
    Local(usize, Category, Name),
    /// Прямой словарь шрифта в `/Font` ExtGState по месту ExtGState.
    ExtFont(Box<Place>),
}

impl Place {
    /// Место значения `value`, найденного по месту `parent`: свой номер или вложение.
    pub(crate) fn within(value: &Value, parent: &Place) -> Place {
        match value.id() {
            Some(id) => Place::Object(id),
            None => Place::ExtFont(Box::new(parent.clone())),
        }
    }
}

/// Простое значение ключа памяти без копии байтов: имя — клон `Arc`.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Atom {
    Name(Name),
    Ref(ObjId),
    Int(i64),
    Bool(bool),
    Other,
}

impl Atom {
    fn of(object: &Object) -> Atom {
        match object {
            Object::Name(name) => Atom::Name(name.clone()),
            Object::Ref(id) => Atom::Ref(*id),
            Object::Int(value) => Atom::Int(*value),
            Object::Bool(flag) => Atom::Bool(*flag),
            _ => Atom::Other,
        }
    }
}

/// Где записано `/OC`: объект, аннотация страницы по номеру в `/Annots` или запись
/// `/Properties` по месту.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum OcPlace {
    Object(ObjId),
    Annotation(usize),
    Resource(Place),
}

/// Ключ памяти `visible` (бриф S1-12, п. 9). Байты имён не копируются (ревью диффа
/// S1-12, п. 9).
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum VisibleKey {
    /// OCG по номеру.
    Group(ObjId),
    /// OCMD с `/OCGs` по ссылке: цель, `/P`, OCMD ли `/Type`, есть ли `/VE`.
    Membership {
        target: ObjId,
        policy: Option<Atom>,
        typed: Option<Atom>,
        ve: bool,
    },
    /// Прямой `/OCGs` или иное: место записи — объект или место `/OC`.
    Place(OcPlace),
}

/// Владелец словаря ресурсов: по нему контекст читается один раз.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Owner {
    Page,
    /// Поток формы, паттерна, `/AP` или шрифт Type 3 по номеру.
    Object(ObjId),
    /// Прямой словарь шрифта Type 3 по месту (ревью диффа S1-12, п. 10).
    Font(Place),
}

/// Словарь ресурсов, общий для владельцев: объект по ссылке `/Resources` или свой у
/// владельца. Один словарь — один контекст.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Shared {
    Object(ObjId),
    Owner(Owner),
}

/// Подсловарь категории и его номер, если он косвенный объект.
type Sub<'d> = Option<(ResourceCategory<'d>, Option<ObjId>)>;

/// Контекст ресурсов потока.
pub(crate) struct Context<'d> {
    pub(crate) resources: Resources<'d>,
    categories: BTreeMap<Category, Sub<'d>>,
    /// Только найденные имена: промах не запоминается (ревью диффа S1-12, п. 7).
    lookups: BTreeMap<(Category, Name), (Value, Place)>,
}

/// Память прогона.
pub(crate) struct Memo<'d> {
    pub(crate) doc: &'d Document,
    pub(crate) limits: Limits,
    pub(crate) notes: Notes,
    pub(crate) features: BTreeSet<Feature>,
    pub(crate) spent: Spent,
    /// Объекты, прочитанные целиком: списаны `Parsed::items`, `Arc` — до конца прогона.
    parsed: BTreeMap<ObjId, Arc<Parsed>>,
    /// Чужие держатели (бриф S1-31, Р1 (б)): из них прогон взял только прямые значения
    /// страницы и списал их поддеревья. Не больше двух записей, в `held` не идут (Р4).
    foreign: BTreeSet<ObjId>,
    values: BTreeMap<ObjId, Option<Value>>,
    decoded: BTreeMap<ObjId, Arc<[u8]>>,
    pub(crate) contexts: Vec<Context<'d>>,
    owners: BTreeMap<Owner, Option<usize>>,
    shared: BTreeMap<Shared, usize>,
    visible: BTreeMap<VisibleKey, bool>,
    weights: BTreeMap<ObjId, usize>,
    annotations: Option<Arc<Vec<Annotation>>>,
    /// Оценка памяти прочитанных объектов и их значений, байт (`Spent::memory`).
    pub(crate) objects: usize,
    /// Разбор `/Differences` общих кодировок Type 3 по номеру объекта.
    pub(crate) differences: BTreeMap<ObjId, crate::font::Differences>,
    /// Разобранные CMap-потоки по объекту потока (бриф S1-41, Р2): раз за прогон, вес — в
    /// `held` один раз; `Err` — текст отказа шрифта.
    pub(crate) cmaps: BTreeMap<ObjId, Result<Arc<crate::cmap::CMap>, String>>,
}

/// Отказ `Limit` в объекте `object`.
pub(crate) fn limit(message: impl Into<String>, object: Option<ObjId>) -> Error {
    Error {
        kind: ErrorKind::Limit,
        message: message.into(),
        object,
        offset: None,
    }
}

impl<'d> Memo<'d> {
    pub(crate) fn new(doc: &'d Document, limits: Limits) -> Memo<'d> {
        Memo {
            doc,
            limits,
            notes: Notes::new(limits.warnings),
            features: BTreeSet::new(),
            spent: Spent::default(),
            parsed: BTreeMap::new(),
            foreign: BTreeSet::new(),
            values: BTreeMap::new(),
            decoded: BTreeMap::new(),
            contexts: Vec::new(),
            owners: BTreeMap::new(),
            shared: BTreeMap::new(),
            visible: BTreeMap::new(),
            weights: BTreeMap::new(),
            annotations: None,
            objects: 0,
            differences: BTreeMap::new(),
            cmaps: BTreeMap::new(),
        }
    }

    pub(crate) fn feature(&mut self, feature: Feature) {
        self.features.insert(feature);
    }

    /// Предупреждения итога модели.
    pub(crate) fn absorb<T>(&mut self, read: Read<T>) -> T {
        for warning in read.warnings {
            self.notes.push(warning);
        }
        read.value
    }

    /// Прибавить к работе элементов `items`.
    pub(crate) fn charge(&mut self, items: usize, object: Option<ObjId>) -> Result<(), Error> {
        self.spent.items = self.spent.items.saturating_add(items);
        if self.spent.items > self.limits.items {
            return Err(limit(
                "page limit on the elements of read objects exceeded",
                object,
            ));
        }
        Ok(())
    }

    /// Прибавить к удержанному прогоном `bytes` (оценка): записи памяти, кеши,
    /// ключи пропуска повтора, регистрация красок. Сверх `Limits::held` — `Limit`.
    pub(crate) fn retain(&mut self, bytes: usize, object: Option<ObjId>) -> Result<(), Error> {
        self.spent.held = self.spent.held.saturating_add(bytes);
        if self.spent.held > self.limits.held {
            return Err(limit("run retained-memory limit exceeded", object));
        }
        Ok(())
    }

    /// Коснуться объекта: при первом касании за прогон его вес идёт в работу, а
    /// `Arc` остаётся в памяти до конца прогона. Приватный: держателя прямого значения
    /// снаружи касаются только через [`Memo::hold`] и [`Memo::page`] (бриф S1-31, Р5).
    fn touch(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        if let Some(parsed) = self.parsed.get(&id) {
            return Ok(Some(parsed.clone()));
        }
        let Some(parsed) = self.doc.get(id)? else {
            return Ok(None);
        };
        self.charge(parsed.items, Some(id))?;
        for warning in &parsed.warnings {
            self.notes.push(warning.clone());
        }
        self.objects += crate::read::parsed_bytes(&parsed) + ENTRY;
        self.parsed.insert(id, parsed.clone());
        Ok(Some(parsed))
    }

    /// Коснуться значения: косвенный объект — целиком, прямое — по правилу держателя
    /// ([`Memo::within`]).
    pub(crate) fn hold(&mut self, value: &Value) -> Result<(), Error> {
        match value.id() {
            Some(id) => self.touch(id).map(|_| ()),
            None => self.within(value.holder()),
        }
    }

    /// Начало прогона страницы (бриф S1-31, Р1, Р5): косвенная страница — свой объект
    /// целиком; прямая страница в `/Kids` — поддерево своего словаря в держателе
    /// [`Page::holder`]. Унаследованный прямой `/Resources` (своего ключа у словаря
    /// страницы нет, словарь не объект) — тоже поддеревом в своём держателе. Пустые
    /// ресурсы ничего не списывают. Значение словаря страницы — ссылка на чужой
    /// держатель — читает его целиком (Р1 (в)).
    pub(crate) fn page(&mut self, page: &Page<'d>) -> Result<(), Error> {
        match page.id() {
            Some(id) => {
                self.touch(id)?;
            }
            None => self.subtree(page.holder(), page.dict())?,
        }
        let resources = page.resources();
        // Наследование — по отсутствию своего ключа (ISO 32000-1, табл. 30): держатели
        // ресурсов и прямой страницы могут совпасть и без наследования (Р3).
        if !page.dict().contains_key(b"Resources")
            && resources.id().is_none()
            && let Some(holder) = resources.holder()
        {
            self.subtree(holder, resources.dict())?;
        }
        // Ссылку из словаря страницы на чужой держатель (`/Annots 7 0 R`, где 7 —
        // косвенный массив `/Kids` с этой страницей) модель разыменует сама и отдаст
        // прогону только прямые значения держателя, а их `within` не списывает. Поэтому
        // такой держатель читается целиком здесь, по любому ключу (ревью диффа S1-31,
        // С1). Кроме `/Parent`: через него прогон не читает ничего — наследование модель
        // разрешила при открытии, а унаследованное уже списано поддеревом выше.
        for (name, value) in page.dict().iter() {
            if let Object::Ref(id) = value
                && name.as_bytes() != b"Parent"
                && self.foreign.contains(id)
            {
                self.touch(*id)?;
            }
        }
        Ok(())
    }

    /// Поддерево прямого словаря `dict` страницы в чужом держателе `holder` (Р1 (б)):
    /// элементы и оценка памяти поддерева, держатель — в множество чужих. Два поддерева
    /// одного держателя не пересекаются и списываются оба.
    fn subtree(&mut self, holder: ObjId, dict: &Dict) -> Result<(), Error> {
        // Защитная: [`Memo::page`] — первый вызов прогона, и до этого места в `parsed`
        // может быть только сама косвенная страница, а держатель прямого значения
        // страницы — предок или массив `/Kids`, не она (ревью диффа S1-31, М2).
        debug_assert!(
            !self.parsed.contains_key(&holder),
            "foreign holder {holder:?} is already read in full"
        );
        let (items, bytes) = crate::read::subtree(dict);
        self.charge(items, Some(holder))?;
        self.objects = self.objects.saturating_add(bytes + ENTRY);
        self.foreign.insert(holder);
        Ok(())
    }

    /// Словарь ресурсов: объект по ссылке — целиком, прямой — по правилу держателя
    /// ([`Memo::within`]); пустые ресурсы — ничего.
    fn dict_of(&mut self, resources: &Resources<'d>) -> Result<(), Error> {
        match (resources.id(), resources.holder()) {
            (Some(id), _) => self.touch(id).map(|_| ()),
            (None, Some(holder)) => self.within(holder),
            (None, None) => Ok(()),
        }
    }

    /// Прямое значение в держателе `holder`: держатель, прочитанный целиком или чужой,
    /// ничего не списывает — значение уже в счёте; иначе он читается целиком, как
    /// раньше (форма, шрифт, массив `/Annots` по ссылке).
    fn within(&mut self, holder: ObjId) -> Result<(), Error> {
        if self.parsed.contains_key(&holder) || self.foreign.contains(&holder) {
            return Ok(());
        }
        self.touch(holder).map(|_| ())
    }

    /// Распакованный поток, один раз за прогон.
    pub(crate) fn decode(&mut self, value: &Value) -> Result<Arc<[u8]>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some(bytes) = self.decoded.get(&id) {
            return Ok(bytes.clone());
        }
        self.hold(value)?;
        let Some(stream) = value.stream() else {
            return Err(Error {
                kind: ErrorKind::Malformed,
                message: "content stream is not a stream".into(),
                object: Some(id),
                offset: None,
            });
        };
        let budget = self.limits.decoded.saturating_sub(self.spent.decoded);
        let mut work = Work::new(budget);
        let mut bytes = Vec::new();
        let decoded = match self.doc.decode(stream, budget, &mut work, |block| {
            bytes.extend_from_slice(block)
        }) {
            Ok(decoded) => decoded,
            Err(error) => {
                // Распакованное до отказа — тоже работа: при отказе прогон отдаёт `Spent`
                // (`Interpreter::run_measured`), и сверка памяти видит этот буфер.
                self.spent.decoded = self.spent.decoded.saturating_add(bytes.len());
                return Err(if error.kind == ErrorKind::Limit {
                    Error {
                        message: "page decompression limit exceeded".into(),
                        ..error
                    }
                } else {
                    error
                });
            }
        };
        if decoded.image.is_some() {
            return Err(Error {
                kind: ErrorKind::Unsupported,
                message: "image filter in a content stream".into(),
                object: Some(id),
                offset: None,
            });
        }
        for warning in decoded.warnings {
            self.notes.push(warning);
        }
        self.spent.decoded += bytes.len();
        self.objects += ENTRY;
        let bytes: Arc<[u8]> = bytes.into();
        self.decoded.insert(id, bytes.clone());
        Ok(bytes)
    }

    /// Контекст страницы — первый.
    pub(crate) fn page_context(&mut self, page: &Page<'d>) -> Result<usize, Error> {
        let resources = page.resources().clone();
        self.context(Owner::Page, Shared::Owner(Owner::Page), resources)
            .map(|index| index.unwrap_or(0))
    }

    fn context(
        &mut self,
        owner: Owner,
        shared: Shared,
        resources: Resources<'d>,
    ) -> Result<Option<usize>, Error> {
        self.dict_of(&resources)?;
        let index = self.contexts.len();
        self.retain(CONTEXT + 2 * ENTRY, resources.holder())?;
        self.contexts.push(Context {
            resources,
            categories: BTreeMap::new(),
            lookups: BTreeMap::new(),
        });
        self.owners.insert(owner, Some(index));
        self.shared.insert(shared, index);
        Ok(Some(index))
    }

    /// Свой `/Resources` держателя (`Resources::of`), один раз за прогон; нет —
    /// `None`. Владельцы с одним словарём `/Resources` по ссылке делят контекст.
    pub(crate) fn resources_of(
        &mut self,
        owner: Owner,
        holder: &Value,
    ) -> Result<Option<usize>, Error> {
        if let Some(found) = self.owners.get(&owner) {
            return Ok(*found);
        }
        let read = Resources::of(self.doc, holder)?;
        match self.absorb(read) {
            Some(resources) => {
                let shared = match holder.dict().and_then(|dict| dict.get(b"Resources")) {
                    Some(Object::Ref(id)) => Shared::Object(*id),
                    _ => Shared::Owner(owner.clone()),
                };
                if let Some(index) = self.shared.get(&shared).copied() {
                    self.retain(ENTRY, Some(holder.holder()))?;
                    self.owners.insert(owner, Some(index));
                    return Ok(Some(index));
                }
                self.context(owner, shared, resources)
            }
            None => {
                self.retain(ENTRY, Some(holder.holder()))?;
                self.owners.insert(owner, None);
                Ok(None)
            }
        }
    }

    /// Подсловарь категории контекста и его номер, если он косвенный.
    fn category(&mut self, context: usize, category: Category) -> Result<Sub<'d>, Error> {
        let Some(found) = self.contexts.get(context) else {
            return Ok(None);
        };
        if let Some(sub) = found.categories.get(&category) {
            return Ok(sub.clone());
        }
        let resources = found.resources.clone();
        // Держатель подсловаря: объект по ссылке или держатель словаря ресурсов.
        let key = category_key(category);
        let reference = match resources.dict().get(key) {
            Some(Object::Ref(id)) => {
                self.touch(*id)?;
                Some(*id)
            }
            Some(_) => {
                self.dict_of(&resources)?;
                None
            }
            None => None,
        };
        let read = resources.category(category)?;
        let sub = self.absorb(read).map(|sub| (sub, reference));
        self.retain(2 * ENTRY, resources.holder())?;
        if let Some(found) = self.contexts.get_mut(context) {
            found.categories.insert(category, sub.clone());
        }
        Ok(sub)
    }

    /// Место прямой записи `name` подсловаря `reference` (или прямого подсловаря
    /// контекста) либо номер самого значения.
    fn place(
        value: &Value,
        context: usize,
        category: Category,
        reference: Option<ObjId>,
        name: &Name,
    ) -> Place {
        match (value.id(), reference) {
            (Some(id), _) => Place::Object(id),
            (None, Some(sub)) => Place::Entry(sub, name.clone()),
            (None, None) => Place::Local(context, category, name.clone()),
        }
    }

    /// Ресурс по имени и его место; нет — `None`. Только для поиска с событием
    /// (`ops::search`, [`crate::ops::search::Probe`]). Найденное запоминается, промах — нет:
    /// N разных отсутствующих имён иначе растили бы память без предела (ревью диффа
    /// S1-12, п. 7).
    pub(crate) fn lookup(
        &mut self,
        _: crate::ops::search::Probe,
        context: usize,
        category: Category,
        name: &Name,
    ) -> Result<Option<(Value, Place)>, Error> {
        if let Some(found) = self
            .contexts
            .get(context)
            .and_then(|found| found.lookups.get(&(category, name.clone())))
        {
            return Ok(Some(found.clone()));
        }
        let Some((sub, reference)) = self.category(context, category)? else {
            return Ok(None);
        };
        let read = sub.lookup(name.as_bytes())?;
        let Some(value) = self.absorb(read) else {
            return Ok(None);
        };
        self.hold(&value)?;
        let place = Self::place(&value, context, category, reference, name);
        self.retain(LOOKUP, Some(value.holder()))?;
        if let Some(entry) = self.contexts.get_mut(context) {
            entry
                .lookups
                .insert((category, name.clone()), (value.clone(), place.clone()));
        }
        Ok(Some((value, place)))
    }

    /// Все ресурсы категории с местами (просмотр ёмкости).
    pub(crate) fn entries(
        &mut self,
        context: usize,
        category: Category,
    ) -> Result<Vec<(Name, Value, Place)>, Error> {
        let Some((sub, reference)) = self.category(context, category)? else {
            return Ok(Vec::new());
        };
        let read = sub.entries()?;
        let entries = self.absorb(read);
        let mut out = Vec::with_capacity(entries.len());
        for (name, value) in entries {
            self.hold(&value)?;
            let place = Self::place(&value, context, category, reference, &name);
            out.push((name, value, place));
        }
        Ok(out)
    }

    pub(crate) fn resources(&self, context: usize) -> Option<&Resources<'d>> {
        self.contexts.get(context).map(|found| &found.resources)
    }

    /// Вес объекта, который читает модель, а не прогон: `/OCGs` внутри `visible`.
    fn weight(&mut self, id: ObjId) -> Result<usize, Error> {
        if let Some(found) = self.weights.get(&id) {
            return Ok(*found);
        }
        let parsed = self.doc.get(id)?;
        let weight = parsed.as_ref().map_or(1, |parsed| parsed.items);
        // Разобранный объект живёт в кеше файла и в памяти прогона, как при `touch`.
        if let Some(parsed) = &parsed
            && !self.parsed.contains_key(&id)
        {
            self.objects += crate::read::parsed_bytes(parsed) + ENTRY;
        }
        self.retain(ENTRY, Some(id))?;
        self.weights.insert(id, weight);
        Ok(weight)
    }

    /// Аннотации страницы, один раз за прогон.
    pub(crate) fn annotations(&mut self, page: &Page<'d>) -> Result<Arc<Vec<Annotation>>, Error> {
        if let Some(found) = &self.annotations {
            return Ok(found.clone());
        }
        let read = page.annotations()?;
        let list = self.absorb(read);
        for annotation in &list {
            self.hold(&annotation.value)?;
            if let Some(appearance) = &annotation.appearance {
                self.hold(appearance)?;
            }
        }
        let list = Arc::new(list);
        self.annotations = Some(list.clone());
        Ok(list)
    }

    /// Видимость `/OC` при печати с памятью по ключу; при промахе вес `/OCGs` идёт в
    /// работу. `raw` — значение как в файле; `value` — разыменованное; `place` — где
    /// записано прямое `/OC`. Ключ строится без копии байтов файла (ревью диффа
    /// S1-12, п. 9).
    pub(crate) fn visible(
        &mut self,
        layers: &Layers<'d>,
        raw: &Object,
        value: Option<&Value>,
        place: OcPlace,
    ) -> Result<bool, Error> {
        let mut weight = 0usize;
        let at = |raw: &Object, place: OcPlace| match raw {
            Object::Ref(id) => VisibleKey::Place(OcPlace::Object(*id)),
            _ => VisibleKey::Place(place),
        };
        let key = match value.and_then(Value::dict) {
            Some(dict) => {
                let typed = dict.get(b"Type");
                let ocmd = typed.and_then(Object::as_name) == Some(b"OCMD".as_slice());
                match (raw, ocmd, dict.get(b"OCGs")) {
                    (Object::Ref(id), false, _) => VisibleKey::Group(*id),
                    (_, true, Some(Object::Ref(target))) => {
                        weight = self.weight(*target)?;
                        VisibleKey::Membership {
                            target: *target,
                            policy: dict.get(b"P").map(Atom::of),
                            typed: typed.map(Atom::of),
                            ve: dict.contains_key(b"VE"),
                        }
                    }
                    (_, _, ocgs) => {
                        if let Some(Object::Array(items)) = ocgs {
                            weight = items.len();
                        }
                        at(raw, place)
                    }
                }
            }
            None => at(raw, place),
        };
        if let Some(found) = self.visible.get(&key) {
            return Ok(*found);
        }
        if let Object::Ref(id) = raw {
            self.touch(*id)?;
        }
        self.charge(weight, None)?;
        // Модель при промахе строит временный список целей `/OCGs`: оценка `TARGET`
        // байт на элемент с запасом на рост списка.
        self.objects = self.objects.saturating_add(weight.saturating_mul(TARGET));
        let read = layers.visible(raw)?;
        let visible = self.absorb(read);
        self.retain(2 * ENTRY, None)?;
        self.visible.insert(key, visible);
        Ok(visible)
    }
}

impl Reads for Memo<'_> {
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        if let Some(found) = self.values.get(&id) {
            return Ok(found.clone());
        }
        let value = match self.touch(id)? {
            Some(_) => self.doc.value(id)?,
            None => None,
        };
        self.values.insert(id, value.clone());
        Ok(value)
    }
}

/// Ключ категории в словаре ресурсов (табл. 33).
pub(crate) fn category_key(category: Category) -> &'static [u8] {
    match category {
        Category::ExtGState => b"ExtGState",
        Category::ColorSpace => b"ColorSpace",
        Category::Pattern => b"Pattern",
        Category::Shading => b"Shading",
        Category::XObject => b"XObject",
        Category::Font => b"Font",
        Category::Properties => b"Properties",
    }
}
