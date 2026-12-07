//! Обход объектов, достижимых со страницы или аннотации, и ключи прозрачности ISO 15930-4
//! §6.16 в них (бриф S1-59, П1а, шаг 3; Т2): у `ExtGState` — `/CA`, `/ca` не 1, `/BM` не
//! `Normal` и не `Compatible`, `/SMask` не `/None`; у изображения — `/SMask` не `/None`,
//! `SMaskInData` не 0; у формы — `/Group` с `/S /Transparency`; у словаря аннотации —
//! `/CA`, `/ca`, `/BM` (ISO 32000-2 табл. 166).
//!
//! Обход — ресурсы (`/ExtGState`, `/XObject`, `/Pattern`, `/Font`) вглубь: формы и их
//! ресурсы, узоры (плиточный — `/Resources`, узор-шейдинг — `/ExtGState`, табл. 75),
//! шрифты Type 3 (`/Resources`), шрифт `/Font` ExtGState, потоки `/AP` (`/N`, `/R`, `/D`,
//! все состояния). Мягкая маска (`/SMask` ExtGState, изображения) не обходится: её ключ
//! снимается. Тот же обход судит «по наличию» потоки вида, которые рендер не рисует (Т10):
//! поток прозрачен, если обход находит в нём хоть одну правку.
//!
//! Правка — место (держатель — косвенный объект, путь до прямого значения в нём), ключ и
//! новое значение; объект правится на месте, номер тот же. Без рекурсии: очередь работ,
//! каждое место с ролью — один раз; предел — элементов словарей (и пар словарей состояний
//! `/AP`) на документ. Суждения «по наличию» одного документа делят один предел и
//! пропускают места, уже пройденные чистым обходом ([`Walker::known`]): общее чистое
//! поддерево обходится один раз. Объект по ссылке не копируется: из него берётся только
//! нужное. Граница работы — 3 × `Limits::walk` (документация поля).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Parsed};

use crate::error::{Error, LIMIT, NOT_READY};

/// Шаг пути внутри косвенного объекта: ключ словаря (у потока — его словаря) или номер
/// элемента массива.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Step {
    Key(Vec<u8>),
    Index(usize),
}

/// Что лежит в месте обхода.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Role {
    Resources,
    ExtGState,
    /// Элемент `/XObject`: изображение или форма по `/Subtype`.
    XObject,
    Form,
    Pattern,
    Font,
    /// Словарь аннотации: `/CA`, `/ca`, `/BM` и потоки `/AP`.
    Annotation,
}

/// Правка ключа словаря в месте `path` держателя: `Some` — новое значение, `None` — ключ
/// снимается.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub(crate) path: Vec<Step>,
    pub(crate) key: &'static [u8],
    pub(crate) value: Option<Object>,
}

struct Item {
    role: Role,
    parsed: Arc<Parsed>,
    holder: ObjId,
    path: Vec<Step>,
}

/// Место обхода: держатель, путь в нём, роль.
pub(crate) type Place = (ObjId, Vec<Step>, Role);

/// Обход с правками.
pub(crate) struct Walker<'d> {
    doc: &'d Document,
    /// Места этого обхода.
    pub(crate) seen: BTreeSet<Place>,
    /// Места, чьё поддерево уже пройдено без правок (прежние чистые обходы): пропускаются.
    pub(crate) known: BTreeSet<Place>,
    queue: Vec<Item>,
    budget: usize,
    spent: usize,
    /// Предел `Limits::walk` — для текста отказа (у суждений «по наличию» `budget` — его
    /// остаток).
    pub(crate) limit: usize,
    /// Для суждения «по наличию»: обход кончается на первой правке.
    first_only: bool,
    /// Правки по держателям; внутри — в порядке находки.
    pub(crate) changes: BTreeMap<ObjId, Vec<Change>>,
}

/// Число равно 1 (целое или вещественное).
fn is_one(value: &Object) -> bool {
    match value {
        Object::Int(1) => true,
        Object::Real(real) => real.value() == 1.0,
        _ => false,
    }
}

fn is_name(value: &Object, name: &[u8]) -> bool {
    value.as_name() == Some(name)
}

/// Путь от тела объекта; `None` — пути нет. Поток: пустой путь — его словарь.
pub(crate) enum Target<'p> {
    Object(&'p Object),
    Stream(&'p Dict),
}

pub(crate) fn navigate<'p>(parsed: &'p Parsed, path: &[Step]) -> Option<Target<'p>> {
    let mut steps = path.iter();
    let mut current = match &parsed.body {
        Body::Object(object) => object,
        Body::Stream(stream) => match steps.next() {
            None => return Some(Target::Stream(&stream.dict)),
            Some(Step::Key(key)) => stream.dict.get(key)?,
            Some(Step::Index(_)) => return None,
        },
    };
    for step in steps {
        current = match (step, current) {
            (Step::Key(key), Object::Dict(dict)) => dict.get(key)?,
            (Step::Index(index), Object::Array(items)) => items.get(*index)?,
            _ => return None,
        };
    }
    Some(Target::Object(current))
}

impl<'p> Target<'p> {
    fn dict(&self) -> Option<&'p Dict> {
        match self {
            Target::Object(object) => object.as_dict(),
            Target::Stream(dict) => Some(dict),
        }
    }
}

impl<'d> Walker<'d> {
    pub(crate) fn new(doc: &'d Document, budget: usize, first_only: bool) -> Walker<'d> {
        Walker {
            doc,
            seen: BTreeSet::new(),
            known: BTreeSet::new(),
            queue: Vec::new(),
            budget,
            spent: 0,
            limit: budget,
            first_only,
            changes: BTreeMap::new(),
        }
    }

    /// Начало обхода: значение `role` в месте `path` объекта `holder`.
    pub(crate) fn root(&mut self, role: Role, holder: ObjId, path: Vec<Step>) -> Result<(), Error> {
        let Some(parsed) = self.doc.get(holder)? else {
            return Ok(());
        };
        let place = (holder, path, role);
        if !self.known.contains(&place) && self.seen.insert(place.clone()) {
            let (holder, path, role) = place;
            self.queue.push(Item {
                role,
                parsed,
                holder,
                path,
            });
        }
        Ok(())
    }

    /// Просмотрено элементов словарей.
    pub(crate) fn spent(&self) -> usize {
        self.spent
    }

    /// Нашлась ли правка.
    pub(crate) fn found(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Обойти всё, что в очереди.
    pub(crate) fn run(&mut self) -> Result<(), Error> {
        while let Some(item) = self.queue.pop() {
            if self.first_only && self.found() {
                self.queue.clear();
                break;
            }
            self.process(&item)?;
        }
        Ok(())
    }

    fn spend(&mut self, count: usize) -> Result<(), Error> {
        self.spent = self.spent.saturating_add(count);
        if self.spent > self.budget {
            return Err(Error::new(LIMIT, self.exhausted()));
        }
        Ok(())
    }

    /// Текст отказа по пределу: какой счёт исчерпан (ревью диффа П1а, М5).
    fn exhausted(&self) -> String {
        let what = if self.first_only {
            "'by presence' judgement of appearance streams"
        } else {
            "neutralisation walk"
        };
        format!(
            "{what}: more than {} dictionary items per document (Limits::walk)",
            self.limit
        )
    }

    /// Положить в очередь значение `value`, лежащее в `item` по шагу `step`: ссылка —
    /// объект целиком, прямое — путь в том же держателе. Отсутствующий объект — нет.
    fn push(&mut self, role: Role, value: &Object, item: &Item, step: Step) -> Result<(), Error> {
        match value {
            Object::Ref(id) => self.root(role, *id, Vec::new()),
            Object::Dict(_) | Object::Array(_) => {
                let mut path = item.path.clone();
                path.push(step);
                let place = (item.holder, path, role);
                if !self.known.contains(&place) && self.seen.insert(place.clone()) {
                    let (_, path, _) = place;
                    self.queue.push(Item {
                        role,
                        parsed: item.parsed.clone(),
                        holder: item.holder,
                        path,
                    });
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn change(&mut self, item: &Item, key: &'static [u8], value: Option<Object>) {
        self.changes.entry(item.holder).or_default().push(Change {
            path: item.path.clone(),
            key,
            value,
        });
    }

    /// Шрифт `/Font [шрифт размер]` состояния (табл. 57; массив прямой или по ссылке):
    /// первый элемент без копии массива (ревью диффа П1а, С1 (в)).
    fn font_of(&self, value: &Object) -> Result<Option<ObjId>, Error> {
        let first = |items: &[Object]| items.first().and_then(Object::as_ref_id);
        Ok(match value {
            Object::Array(items) => first(items),
            Object::Ref(id) => match self.doc.get(*id)?.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(Object::Array(items))) => first(items),
                _ => None,
            },
            _ => None,
        })
    }

    /// `/Group` формы с `/S /Transparency` (словарь прямой или по ссылке): только `/S`, без
    /// копии словаря (ревью диффа П1а, С1 (в)).
    fn transparency_group(&self, value: &Object) -> Result<bool, Error> {
        let of = |dict: &Dict| dict.get(b"S").and_then(Object::as_name) == Some(b"Transparency");
        Ok(match value {
            Object::Dict(dict) => of(dict),
            Object::Ref(id) => match self.doc.get(*id)?.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(Object::Dict(dict))) => of(dict),
                Some(Body::Stream(stream)) => of(&stream.dict),
                _ => false,
            },
            _ => false,
        })
    }

    fn process(&mut self, item: &Item) -> Result<(), Error> {
        let parsed = item.parsed.clone();
        let Some(target) = navigate(&parsed, &item.path) else {
            return Ok(());
        };
        let stream = matches!(target, Target::Stream(_));
        let Some(dict) = target.dict() else {
            return Ok(());
        };
        self.spend(dict.len().max(1))?;
        match item.role {
            Role::Resources => {
                for (key, role) in [
                    (&b"ExtGState"[..], Role::ExtGState),
                    (b"XObject", Role::XObject),
                    (b"Pattern", Role::Pattern),
                    (b"Font", Role::Font),
                ] {
                    if let Some(value) = dict.get(key) {
                        self.category(value, item, key, role)?;
                    }
                }
            }
            Role::ExtGState => {
                self.alpha_blend(dict, item);
                if let Some(mask) = dict.get(b"SMask")
                    && !is_name(mask, b"None")
                {
                    self.change(item, b"SMask", Some(Object::Name(Name::new("None"))));
                }
                // `/Font [шрифт размер]` (табл. 57): шрифт Type 3 несёт ресурсы.
                if let Some(font) = dict.get(b"Font")
                    && let Some(id) = self.font_of(font)?
                {
                    self.root(Role::Font, id, Vec::new())?;
                }
            }
            Role::XObject if stream => match dict.get(b"Subtype").and_then(Object::as_name) {
                Some(b"Image") => {
                    if let Some(mask) = dict.get(b"SMask")
                        && !is_name(mask, b"None")
                    {
                        self.change(item, b"SMask", None);
                    }
                    if let Some(flag) = dict.get(b"SMaskInData")
                        && *flag != Object::Int(0)
                    {
                        self.change(item, b"SMaskInData", Some(Object::Int(0)));
                    }
                }
                Some(b"Form") | None => self.form(dict, item)?,
                Some(_) => {}
            },
            Role::Form if stream => self.form(dict, item)?,
            Role::XObject | Role::Form => {}
            Role::Pattern => match dict.get(b"PatternType").and_then(Object::as_int) {
                Some(1) if stream => {
                    if let Some(resources) = dict.get(b"Resources") {
                        self.push(Role::Resources, resources, item, key(b"Resources"))?;
                    }
                }
                Some(2) => {
                    if let Some(state) = dict.get(b"ExtGState") {
                        self.push(Role::ExtGState, state, item, key(b"ExtGState"))?;
                    }
                }
                _ => {}
            },
            Role::Font => {
                if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Type3")
                    && let Some(resources) = dict.get(b"Resources")
                {
                    self.push(Role::Resources, resources, item, key(b"Resources"))?;
                }
            }
            Role::Annotation => {
                self.alpha_blend(dict, item);
                if let Some(ap) = dict.get(b"AP") {
                    let (streams, viewed) = appearance_streams(self.doc, ap)?;
                    self.spend(viewed)?;
                    for stream in streams {
                        self.root(Role::Form, stream, Vec::new())?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `/CA`, `/ca`, `/BM` словаря (ExtGState, аннотация).
    fn alpha_blend(&mut self, dict: &Dict, item: &Item) {
        const ALPHA: [&[u8]; 2] = [b"CA", b"ca"];
        for name in ALPHA {
            if let Some(value) = dict.get(name)
                && !is_one(value)
            {
                self.change(item, name, Some(Object::Int(1)));
            }
        }
        if let Some(blend) = dict.get(b"BM")
            && !is_name(blend, b"Normal")
            && !is_name(blend, b"Compatible")
        {
            self.change(item, b"BM", Some(Object::Name(Name::new("Normal"))));
        }
    }

    /// Форма: `/Group /S /Transparency` снимается, `/Resources` — в обход.
    fn form(&mut self, dict: &Dict, item: &Item) -> Result<(), Error> {
        if let Some(group) = dict.get(b"Group")
            && self.transparency_group(group)?
        {
            self.change(item, b"Group", None);
        }
        if let Some(resources) = dict.get(b"Resources") {
            self.push(Role::Resources, resources, item, key(b"Resources"))?;
        }
        Ok(())
    }

    /// Подсловарь категории ресурсов: каждое значение — в обход с ролью `role`.
    fn category(
        &mut self,
        value: &Object,
        item: &Item,
        name: &[u8],
        role: Role,
    ) -> Result<(), Error> {
        let (parsed, holder, path) = match value {
            Object::Ref(id) => match self.doc.get(*id)? {
                Some(parsed) => (parsed, *id, Vec::new()),
                None => return Ok(()),
            },
            Object::Dict(_) => {
                let mut path = item.path.clone();
                path.push(key(name));
                (item.parsed.clone(), item.holder, path)
            }
            _ => return Ok(()),
        };
        let Some(Target::Object(Object::Dict(entries))) = navigate(&parsed, &path) else {
            return Ok(());
        };
        self.spend(entries.len())?;
        let sub = Item {
            role,
            parsed: parsed.clone(),
            holder,
            path,
        };
        for (entry, value) in entries.iter() {
            self.push(role, value, &sub, Step::Key(entry.as_bytes().to_vec()))?;
        }
        Ok(())
    }
}

fn key(name: &[u8]) -> Step {
    Step::Key(name.to_vec())
}

/// Потоки `/AP` (`/N`, `/R`, `/D`; поток или словарь состояний) по порядку, без повторов,
/// и число просмотренных элементов (словарь `/AP` — 1, словарь состояний — его пары): оно
/// идёт в счёт предела вызывающего (ревью диффа П1а, С1 (б)). Словари не копируются.
pub(crate) fn appearance_streams(
    doc: &Document,
    ap: &Object,
) -> Result<(Vec<ObjId>, usize), Error> {
    let mut out: Vec<ObjId> = Vec::new();
    let mut known: BTreeSet<ObjId> = BTreeSet::new();
    let mut viewed = 0usize;
    with_dict(doc, ap, |dict| {
        viewed = viewed.saturating_add(1);
        for name in [&b"N"[..], b"R", b"D"] {
            let Some(value) = dict.get(name) else {
                continue;
            };
            if let Object::Ref(id) = value
                && is_stream(doc, *id)?
            {
                if known.insert(*id) {
                    out.push(*id);
                }
                continue;
            }
            with_dict(doc, value, |states| {
                viewed = viewed.saturating_add(states.len());
                for (_, state) in states.iter() {
                    if let Object::Ref(id) = state
                        && is_stream(doc, *id)?
                        && known.insert(*id)
                    {
                        out.push(*id);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    })?;
    Ok((out, viewed))
}

/// Словарь — прямой или по ссылке (не поток) — без копии: `f` получает его на время
/// вызова; не словарь — `None`.
fn with_dict<T>(
    doc: &Document,
    value: &Object,
    f: impl FnOnce(&Dict) -> Result<T, Error>,
) -> Result<Option<T>, Error> {
    match value {
        Object::Dict(dict) => f(dict).map(Some),
        Object::Ref(id) => match doc.get(*id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Dict(dict))) => f(dict).map(Some),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

fn is_stream(doc: &Document, id: ObjId) -> Result<bool, Error> {
    Ok(doc
        .get(id)?
        .is_some_and(|parsed| matches!(parsed.body, Body::Stream(_))))
}

/// Путь до прямого словаря `target` внутри объекта `holder` (поиск по равенству, первый
/// по порядку): место прямого словаря страницы или ресурсов, когда модель его не называет.
/// `left` — остаток элементов просмотра на документ (общий для всех поисков).
pub(crate) fn locate(
    doc: &Document,
    holder: ObjId,
    target: &Dict,
    left: &mut usize,
) -> Result<Vec<Step>, Error> {
    let not_found = || {
        Error::new(
            NOT_READY,
            format!(
                "place of a direct dictionary in object {} {} not found",
                holder.num, holder.r#gen
            ),
        )
    };
    let Some(parsed) = doc.get(holder)? else {
        return Err(not_found());
    };
    let mut stack: Vec<(Vec<Step>, &Object)> = Vec::new();
    match &parsed.body {
        Body::Object(object) => stack.push((Vec::new(), object)),
        Body::Stream(stream) => {
            for (name, value) in stream.dict.iter() {
                stack.push((vec![Step::Key(name.as_bytes().to_vec())], value));
            }
        }
    }
    while let Some((path, object)) = stack.pop() {
        *left = left.checked_sub(1).ok_or_else(|| {
            Error::new(
                LIMIT,
                "search for the place of a direct dictionary: items per document limit",
            )
        })?;
        match object {
            Object::Dict(dict) => {
                if dict == target {
                    return Ok(path);
                }
                for (name, value) in dict.iter().collect::<Vec<_>>().into_iter().rev() {
                    let mut next = path.clone();
                    next.push(Step::Key(name.as_bytes().to_vec()));
                    stack.push((next, value));
                }
            }
            Object::Array(items) => {
                for (index, value) in items.iter().enumerate().rev() {
                    let mut next = path.clone();
                    next.push(Step::Index(index));
                    stack.push((next, value));
                }
            }
            _ => {}
        }
    }
    Err(not_found())
}

/// Применить правки к значению держателя: прямые значения по пути правятся на месте, без
/// копии (порядок ключей сохраняется, `Dict::insert`).
pub(crate) fn apply(put: &mut ifpdf_model::Put, change: &Change) -> bool {
    match put {
        ifpdf_model::Put::Object(object) => apply_object(object, &change.path, change),
        ifpdf_model::Put::Stream { dict, .. } => apply_dict(dict, &change.path, change),
    }
}

fn apply_dict(dict: &mut Dict, path: &[Step], change: &Change) -> bool {
    match path.split_first() {
        None => {
            match &change.value {
                Some(value) => {
                    dict.insert(Name::new(change.key), value.clone());
                }
                None => {
                    dict.remove(change.key);
                }
            }
            true
        }
        Some((Step::Key(name), rest)) => {
            // Значение берётся без копии (на время правки на его месте — `null`) и
            // возвращается на то же место: копия промежуточного значения на каждую правку
            // стоила бы k × n (повторное ревью П1а, Н1).
            if !dict.contains_key(name) {
                return false;
            }
            let key = Name::new(name.clone());
            let Some(mut child) = dict.insert(key.clone(), Object::Null) else {
                return false;
            };
            let done = apply_object(&mut child, rest, change);
            dict.insert(key, child);
            done
        }
        Some((Step::Index(_), _)) => false,
    }
}

fn apply_object(object: &mut Object, path: &[Step], change: &Change) -> bool {
    match (object, path.split_first()) {
        (Object::Dict(dict), _) => apply_dict(dict, path, change),
        (Object::Array(items), Some((Step::Index(index), rest))) => match items.get_mut(*index) {
            Some(child) => apply_object(child, rest, change),
            None => false,
        },
        _ => false,
    }
}
