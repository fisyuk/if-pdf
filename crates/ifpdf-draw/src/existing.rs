//! Краски существующего документа (бриф S1-27, Р8; решение 5 `review.md`).
//!
//! При первой фиксации в документ с исходником реестр один раз читает `/ColorSpace`
//! действующих ресурсов всех страниц по порядку: Separation сами и члены `/Colorants`
//! у DeviceN. Первое определение имени по порядку страниц — то, с которым сверяется
//! своя краска; другое определение того же имени дальше — признак расхождения.
//! Ресурсы, которые не читаются, — страница пропускается с `draw.ink_scan`.
//!
//! Объект по ссылке разбирается один раз за сверку (повторное ревью правок посадки 2,
//! п. 5, и вопрос к нему): общий подсловарь `/ColorSpace`, пространство, атрибуты
//! DeviceN, `/Colorants` и их члены, альтернатива, словарь Lab, функция оттенка и
//! профиль ICC — по номеру объекта, ошибка тоже. Краски общего объекта идут в сверку
//! один раз: повтор не добавляет работы и не даёт ложного «другого определения».
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object, Warning};
use ifpdf_model::{Category, Document, Resources};

use crate::error::warning;
use crate::ink::{Alt, Def};
use crate::pdf::{number_of, numbers_of};

/// Найденное определение краски.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    /// Определение; `None` — пространство не сводится к типу 2 с `/N 1` и известной
    /// альтернативе: такая краска всегда «другая».
    pub(crate) def: Option<Def>,
    /// Пространство — косвенный объект: на него может сослаться ресурс чертежа.
    pub(crate) id: Option<ObjId>,
    /// В документе есть другое определение того же имени.
    pub(crate) conflict: bool,
}

/// Краски документа по имени.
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

/// Ошибка разбора пространства: код и текст.
struct Broken(String);

/// Запомненное за один `scan`.
///
/// Профили ICCBased альтернатив (ревью безопасности посадки 2): отпечаток — по номеру
/// потока, каждый поток распаковывается не больше одного раза; распаковка всех потоков
/// — в счёт одного счётчика `work` на весь `scan` (предел документа `file_bytes`),
/// каждого — не больше `icc_bytes`. Неудачная распаковка списывает весь бюджет потока
/// (повторное ревью, п. 2): иначе потоки, упёртые в `icc_bytes`, обходят потолок.
/// Профиль, которому не хватило остатка счётчика, — без отпечатка: краска «другая»
/// (`None`), одно предупреждение `draw.ink_scan` на `scan`.
///
/// Прочие объекты по ссылке — по номеру (повторное ревью, п. 5, и вопрос к нему):
/// тысячи мест, ссылающихся на один большой объект, разбирают его один раз; ошибка
/// разбора запоминается так же.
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

/// Краски общего объекта.
type Pieces = Rc<[Piece]>;

/// Чем служит объект в пространстве: от этого зависит разбор, поэтому ключ запоминания
/// — роль и номер.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Role {
    /// Значение подсловаря `/ColorSpace`.
    Space,
    /// Атрибуты DeviceN — пятый элемент массива.
    Attributes,
    /// Значение `/Colorants` атрибутов.
    Colorants,
    /// Член `/Colorants`.
    Member,
}

/// Краски объекта по порядку: своя или общий объект по ссылке — его краски идут в
/// сверку один раз (`commit`).
enum Piece {
    Ink(Vec<u8>, Found),
    Shared(Role, ObjId, Pieces),
}

/// Добавить краски `pieces` в `inks`; общий объект — только первый раз за `scan`.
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
    /// Значение по ключу `key` из таблицы `table` или прочитанное `read` и запомненное:
    /// один разбор за `scan`, ошибка тоже.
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

    /// Краски `object` в роли `role` — в `pieces`: по ссылке — один разбор за `scan`.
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
                // Предел, а остаток счётчика был меньше `icc_bytes`: профилю не хватило
                // общего счётчика (нечитаемый поток — просто «другая»).
                if error.kind == ErrorKind::Limit && budget < self.icc_bytes {
                    self.exhausted = true;
                }
                None
            }
        }
    }

    /// Альтернатива `object` по номеру, если это ссылка.
    fn alt(&mut self, doc: &Document, object: &Object) -> Result<Option<Alt>, Broken> {
        let Object::Ref(id) = object else {
            return alt(doc, object, self);
        };
        self.once(|memo| &mut memo.alts, *id, |memo| alt(doc, object, memo))
    }

    /// Функция оттенка `object` по номеру, если это ссылка.
    fn tint(&mut self, doc: &Document, object: &Object) -> Result<Option<Ends>, Broken> {
        let Object::Ref(id) = object else {
            return tint(doc, object);
        };
        self.once(|memo| &mut memo.tints, *id, |_| tint(doc, object))
    }
}

/// Прочитать краски всех страниц документа.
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
    // Повтор ресурсов (повторное ревью правок посадки 2, п. 1, и ревью безопасности):
    // ключ — держатель словаря `/Resources` и место в нём (`keyed`). Словарь по ссылке
    // и значение `/Resources` верхнего уровня косвенной страницы или узла — одно на
    // держатель, читаются один раз. Иной прямой словарь — собственный у прямой
    // страницы или прямого промежуточного узла из `/Kids` (табл. 29 велит косвенные
    // ссылки) — делит держатель с другими: читается всегда, а его пространства — в счёт
    // `direct` с потолком `entries` документа (повтор узла в дереве умножает чтения);
    // сверх — `draw.ink_scan`.
    let mut seen: BTreeSet<(ObjId, Place)> = BTreeSet::new();
    // Общий подсловарь `/ColorSpace` по ссылке — один раз за `scan`, как держатель.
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
            // Значение по ссылке подсловарь уже разыменовал: его номер — `id()`.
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

/// Место словаря ресурсов в держателе: сам держатель (пришёл по ссылке) или значение
/// `/Resources` верхнего уровня.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Place {
    Whole,
    Top,
}

/// Ключ повтора ресурсов страницы: держатель и место, если словарь — сам держатель или
/// его `/Resources` верхнего уровня; иначе (или ресурсов нет) — `None`. Словарь
/// сверяется по указателю, а при другом разборе держателя (кеш файла вытеснил его или
/// `cache_items: 0`) — по значению: равные по значению словари одного держателя дают
/// одни и те же краски, так что пропуск верен и тогда.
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

/// Значение по ссылке или как есть.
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

/// Краски объекта `object` (ссылка или значение) в роли `role`. Пространство:
/// Separation или члены `/Colorants` атрибутов DeviceN (§8.6.6.5, табл. 71); прочие
/// пространства красок не дают. Атрибуты, `/Colorants` и члены — по ссылке через
/// `Memo::piece`.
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

/// `[/Separation /имя alt f]`.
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

/// Альтернатива: имя устройства, Lab или ICCBased (отпечаток распакованного профиля, не
/// больше `icc_bytes`, `Memo`); иное и нечитаемый профиль — `None` (сравнение даст
/// «другая»).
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

/// Альтернатива `[/Lab params]` по словарю `params` (ссылка или значение).
fn lab(doc: &Document, params: &Object) -> Result<Option<Alt>, Broken> {
    let params = match resolve(doc, params)? {
        Resolved::Object(Object::Dict(dict), _) => dict,
        _ => return Err(Broken("Lab dictionary is not a dictionary".into())),
    };
    let Some(white) = params.get(b"WhitePoint").and_then(numbers_of) else {
        return Err(Broken("Lab has no /WhitePoint".into()));
    };
    // Умолчание /Range — [-100 100 -100 100] (§8.6.5.4, табл. 65).
    let range = params
        .get(b"Range")
        .and_then(numbers_of)
        .unwrap_or_else(|| vec![-100.0, 100.0, -100.0, 100.0]);
    Ok(Some(Alt::Lab { white, range }))
}

/// `C0` и `C1` функции типа 2.
type Ends = (Vec<f64>, Vec<f64>);

/// Функция оттенка: тип 2, `/N 1`, `/C0` и `/C1` (умолчания табл. 40); иное — `None`.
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
