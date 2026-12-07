//! Факты цвета прохода П3а-2 (бриф П3а-2, «Как», п. 2; `design.md`, Т60–Т63, Т66).
//!
//! - Device-цвет потока (Т60 (а), (б)): Device-операторы лексики и пространство при
//!   рисовании переписи, объявленное до подмены `/Default*`; в факт идут только семейства
//!   без независимого `/Default*` в ресурсах потока (Т61), иначе запись `/Default*`
//!   употреблена.
//! - Употребление объекта цвета (пространство, шейдинг, изображение, узор) в потоке: на
//!   объект копятся семейства без независимого `/Default*` потоков, где он употреблён, и
//!   первый такой поток на семейство; пар «объект × поток» нет.
//! - `/CS` групп прозрачности (Т60 (в)), OPM (6.2.4.2), прозрачность страниц (Т66).
//!
//! Судьи — после прохода (`checks/color.rs`).

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::{Color, ColorSpace, GState, Group, Image, Paint, PaintKind, Span, StreamRef};
use ifpdf_cos::{ObjId, Object};
use ifpdf_model::{Category, Document, Resources, Value};

use super::{Hit, Key, Target, Used};

/// Семейство Device.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Family {
    Gray,
    Rgb,
    Cmyk,
}

/// Все три семейства — маска.
const ALL: u8 = 7;

impl Family {
    pub const ALL: [Family; 3] = [Family::Gray, Family::Rgb, Family::Cmyk];

    /// Бит маски семейств.
    pub fn bit(self) -> u8 {
        match self {
            Family::Gray => 1,
            Family::Rgb => 2,
            Family::Cmyk => 4,
        }
    }

    /// Запись `/Default*` семейства.
    pub fn default_name(self) -> &'static [u8] {
        match self {
            Family::Gray => b"DefaultGray",
            Family::Rgb => b"DefaultRGB",
            Family::Cmyk => b"DefaultCMYK",
        }
    }

    /// Число компонент.
    fn components(self) -> usize {
        match self {
            Family::Gray => 1,
            Family::Rgb => 3,
            Family::Cmyk => 4,
        }
    }

    /// Семейство по числу компонент (замена `/Default*` — того же числа, 8.6.5.6).
    fn of_components(components: usize) -> Option<Family> {
        Family::ALL
            .into_iter()
            .find(|family| family.components() == components)
    }
}

/// Значения по семействам Device.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Families<T> {
    pub gray: T,
    pub rgb: T,
    pub cmyk: T,
}

impl<T> Families<T> {
    pub fn get(&self, family: Family) -> &T {
        match family {
            Family::Gray => &self.gray,
            Family::Rgb => &self.rgb,
            Family::Cmyk => &self.cmyk,
        }
    }

    pub fn get_mut(&mut self, family: Family) -> &mut T {
        match family {
            Family::Gray => &mut self.gray,
            Family::Rgb => &mut self.rgb,
            Family::Cmyk => &mut self.cmyk,
        }
    }
}

/// Имена записей `/Default*` — поиск при подмене не считается употреблением (Т61).
pub(crate) const DEFAULTS: [&[u8]; 3] = [b"DefaultGray", b"DefaultRGB", b"DefaultCMYK"];

/// Семейство Device по имени: полные имена; у встроенного изображения (`inline`) — и
/// сокращения табл. 94 ISO 32000-1.
pub(crate) fn device_family(name: &[u8], inline: bool) -> Option<Family> {
    match name {
        b"DeviceGray" => Some(Family::Gray),
        b"DeviceRGB" => Some(Family::Rgb),
        b"DeviceCMYK" => Some(Family::Cmyk),
        b"G" if inline => Some(Family::Gray),
        b"RGB" if inline => Some(Family::Rgb),
        b"CMYK" if inline => Some(Family::Cmyk),
        _ => None,
    }
}

/// Ключ словаря ресурсов: держатель и номер (`Resources::holder`, `Resources::id`).
pub(crate) type ResKey = (Option<ObjId>, Option<ObjId>);

fn res_key(resources: &Resources<'_>) -> ResKey {
    (resources.holder(), resources.id())
}

/// Поток перечня по месту оператора: части `/Contents` — один поток страницы.
pub(crate) fn target_of(stream: StreamRef, page: usize) -> Target {
    match stream {
        StreamRef::Contents { .. } => Target::Contents(page),
        StreamRef::Object(id) => Target::Object(id),
    }
}

/// `/Default*` словаря ресурсов (Т61): записи по семействам — ключ употреблённого и
/// значение со снятой ссылкой — и маска семейств с независимой записью.
#[derive(Clone, Debug, Default)]
pub(crate) struct Defaults {
    pub entries: Families<Option<(Key, Value)>>,
    pub independent: u8,
}

/// Употребление объекта цвета: семейства без независимого `/Default*` хоть в одном
/// потоке употребления и первый такой поток на семейство.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Spread {
    pub mask: u8,
    pub first: Families<Option<Target>>,
    /// Словари ресурсов потоков употребления с независимым `/Default*`: запись семейства,
    /// чьё Device-пространство есть внутри объекта, подменяет его и употреблена (8.6.5.6:
    /// база Indexed, запасное, пространство узора; Т61). Раз на словарь.
    pub covered: BTreeSet<ResKey>,
}

/// Факты цвета прохода.
#[derive(Debug, Default)]
pub(crate) struct Colors {
    /// `/Default*` словарей ресурсов — раз на словарь.
    pub defaults: BTreeMap<ResKey, Defaults>,
    /// Разборов `/Default*` (модульный тест проверки 6 брифа П3а-2).
    pub default_reads: u64,
    /// Device-цвет потока семейств без независимого `/Default*`: первое место и число
    /// мест по семейству (у `/CS` группы места нет).
    pub device: BTreeMap<Target, Families<Hit>>,
    /// Употребления объектов цвета (категория и ключ набора используемого).
    pub spread: BTreeMap<(Category, Key), Spread>,
    /// OPM 1 при наложении и рисовании ICCBased с 4 компонентами (6.2.4.2-2).
    pub opm: BTreeMap<Target, Hit>,
    /// Страницы с прозрачностью (Т66).
    pub transparent: BTreeSet<usize>,
}

impl Colors {
    /// `/Default*` словаря `resources`: разбор — раз на словарь.
    pub(crate) fn defaults_of(
        &mut self,
        doc: &Document,
        number: u8,
        resources: &Resources<'_>,
    ) -> &Defaults {
        let key = res_key(resources);
        let reads = &mut self.default_reads;
        self.defaults.entry(key).or_insert_with(|| {
            *reads += 1;
            read_defaults(doc, number, resources)
        })
    }

    /// Device-цвет семейства `family` в потоке `target` с ресурсами `resources` (Т61):
    /// при независимом `/Default*` употреблена запись, иначе — факт потока.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn device_color(
        &mut self,
        doc: &Document,
        number: u8,
        used: &mut BTreeMap<(Category, Key), Used>,
        page: usize,
        target: Target,
        resources: &Resources<'_>,
        family: Family,
        hit: Hit,
    ) {
        self.defaults_of(doc, number, resources);
        self.device_in(used, page, target, res_key(resources), family, hit);
    }

    /// Восстановленный Device-цвет (бриф П3а-2, «Как», п. 2): словарь ресурсов потока
    /// рисования уже разобран.
    pub(crate) fn restored(
        &mut self,
        used: &mut BTreeMap<(Category, Key), Used>,
        page: usize,
        target: Target,
        resources: ResKey,
        family: Family,
        hit: Hit,
    ) {
        self.device_in(used, page, target, resources, family, hit);
    }

    /// [`Colors::device_color`] по ключу уже разобранного словаря.
    fn device_in(
        &mut self,
        used: &mut BTreeMap<(Category, Key), Used>,
        page: usize,
        target: Target,
        resources: ResKey,
        family: Family,
        hit: Hit,
    ) {
        let Some(defaults) = self.defaults.get(&resources) else {
            return;
        };
        if defaults.independent & family.bit() == 0 {
            merge(self.device.entry(target).or_default().get_mut(family), hit);
            return;
        }
        let open = ALL & !defaults.independent;
        if let Some((key, value)) = defaults.entries.get(family).clone() {
            let key = (Category::ColorSpace, key);
            used.entry(key.clone()).or_insert(Used { value, page });
            self.spread(key, open, target);
        }
    }

    /// Объект цвета `key` употреблён в потоке `target` с ресурсами `resources`: семейства
    /// без независимого `/Default*` — в [`Spread::mask`], словарь с независимым — в
    /// [`Spread::covered`].
    pub(crate) fn use_object(
        &mut self,
        doc: &Document,
        number: u8,
        resources: &Resources<'_>,
        key: (Category, Key),
        target: Target,
    ) {
        let independent = self.defaults_of(doc, number, resources).independent;
        self.spread(key.clone(), ALL & !independent, target);
        if independent != 0
            && let Some(spread) = self.spread.get_mut(&key)
        {
            spread.covered.insert(res_key(resources));
        }
    }

    /// Объект `key` употреблён в потоке, где семейства `open` без независимого
    /// `/Default*`.
    pub(crate) fn spread(&mut self, key: (Category, Key), open: u8, target: Target) {
        let spread = self.spread.entry(key).or_default();
        let fresh = open & !spread.mask;
        for family in Family::ALL {
            if fresh & family.bit() != 0 {
                *spread.first.get_mut(family) = Some(target);
            }
        }
        spread.mask |= open;
    }
}

/// Слить место `other` в `hit`: первое место — прежнее, если было.
pub(crate) fn merge(hit: &mut Hit, other: Hit) {
    if hit.first.is_none() {
        hit.first = other.first;
    }
    hit.count = hit.count.saturating_add(other.count);
}

/// Одно место.
pub(crate) fn one(span: Option<Span>) -> Hit {
    Hit {
        first: span,
        count: 1,
    }
}

/// Значение со снятой ссылкой.
fn resolved(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(Object::Ref(id)) => doc.value(*id).ok().flatten(),
        _ => Some(value),
    }
}

/// Имя семейства массива пространства (первый элемент).
fn family_name(value: &Value) -> Option<Vec<u8>> {
    value
        .item(0)?
        .object()
        .and_then(Object::as_name)
        .map(<[u8]>::to_vec)
}

fn read_defaults(doc: &Document, number: u8, resources: &Resources<'_>) -> Defaults {
    let mut out = Defaults::default();
    for family in Family::ALL {
        let name = family.default_name();
        let Ok(read) = resources.lookup(Category::ColorSpace, name) else {
            continue;
        };
        let Some(value) = read.value.and_then(|value| resolved(doc, value)) else {
            continue;
        };
        let key = match value.id() {
            Some(id) => Key::Object(id),
            None => Key::Direct(value.holder(), name.to_vec()),
        };
        if independent(doc, number, &value, family) {
            out.independent |= family.bit();
        }
        *out.entries.get_mut(family) = Some((key, value));
    }
    out
}

/// Независимый `/Default*` семейства `family` (Т61): ICCBased с тем же числом компонент,
/// CalGray вместо DeviceGray, CalRGB вместо DeviceRGB; ч.2/3 — DeviceN на 4 краски вместо
/// DeviceCMYK (NOTE 2 к 6.2.4.3). Битое значение — не независимое.
fn independent(doc: &Document, number: u8, value: &Value, family: Family) -> bool {
    let Some(name) = family_name(value) else {
        return false;
    };
    let second = || value.item(1).and_then(|item| resolved(doc, item));
    match (name.as_slice(), family) {
        (b"ICCBased", _) => second().is_some_and(|profile| {
            profile.stream().is_some()
                && profile
                    .key(b"N")
                    .and_then(|n| resolved(doc, n))
                    .and_then(|n| n.object().and_then(Object::as_int))
                    == i64::try_from(family.components()).ok()
        }),
        (b"CalGray", Family::Gray) | (b"CalRGB", Family::Rgb) => {
            second().is_some_and(|dict| dict.dict().is_some())
        }
        (b"DeviceN", Family::Cmyk) if number != 1 => second().is_some_and(
            |names| matches!(names.object(), Some(Object::Array(items)) if items.len() == 4),
        ),
        _ => false,
    }
}

/// Узел места Device-пространства дерева (как подмена `/Default*` в `ifpdf-content`):
/// само пространство, база Indexed и узора, запасное Separation и DeviceN.
fn slot(space: &ColorSpace) -> Option<&ColorSpace> {
    match space {
        ColorSpace::Indexed { base, .. }
        | ColorSpace::Pattern {
            base: Some(base), ..
        } => slot(base),
        ColorSpace::Pattern { base: None } => None,
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            Some(alternate)
        }
        other => Some(other),
    }
}

/// Семейство Device-узла.
fn device_of(space: &ColorSpace) -> Option<Family> {
    match space {
        ColorSpace::DeviceGray => Some(Family::Gray),
        ColorSpace::DeviceRGB => Some(Family::Rgb),
        ColorSpace::DeviceCMYK => Some(Family::Cmyk),
        _ => None,
    }
}

/// Равен ли узел записи `/Default*` `entry` (`Src::same` источника): ICC — профиль,
/// Cal*/Lab — словарь, Separation и DeviceN — `tintTransform`; семейство — то же.
pub(crate) fn same_as(space: &ColorSpace, entry: &Value) -> bool {
    let (name, index, src): (&[u8], usize, _) = match space {
        ColorSpace::IccBased { profile, .. } => (b"ICCBased", 1, profile),
        ColorSpace::CalGray(src) => (b"CalGray", 1, src),
        ColorSpace::CalRGB(src) => (b"CalRGB", 1, src),
        ColorSpace::CalCMYK(src) => (b"CalCMYK", 1, src),
        ColorSpace::Lab(src) => (b"Lab", 1, src),
        ColorSpace::Separation { tint, .. } => (b"Separation", 3, tint),
        ColorSpace::DeviceN { tint, .. } => (b"DeviceN", 3, tint),
        _ => return false,
    };
    if family_name(entry).as_deref() != Some(name) {
        return false;
    }
    let (Some(element), Some(src)) = (entry.item(index), src.value()) else {
        return false;
    };
    match element.object() {
        Some(Object::Ref(id)) => src.id() == Some(*id),
        Some(object) => {
            src.id().is_none() && src.holder() == element.holder() && src.object() == Some(object)
        }
        None => false,
    }
}

/// Цвет выбран в другом потоке (`set_by`): восстанавливается после лексики страницы, если
/// в лексике того потока есть Device-оператор семейства и узел равен записи `/Default*`
/// потока рисования или потока выбора (бриф П3а-2, «Как», п. 2).
#[derive(Clone, Debug)]
pub(crate) struct Pending {
    pub target: Target,
    pub resources: ResKey,
    pub chosen: Target,
    pub family: Family,
    pub space: std::sync::Arc<ColorSpace>,
    pub hit: Hit,
}

/// Приёмник фактов цвета одной страницы — часть `Collect`.
pub(crate) struct Painter<'s> {
    pub doc: &'s Document,
    pub number: u8,
    pub page: usize,
    pub page_resources: &'s Resources<'s>,
    pub colors: &'s mut Colors,
    pub pending: Vec<Pending>,
    /// Device colour painted after a setter in the painting stream, by stream, resource
    /// dictionary and family (Т60 (б), Т85): judged after the page lexis.
    pub unselected: BTreeMap<(Target, ResKey, Family), Hit>,
    /// Глубина групп мягкой маски: внутри них прозрачность страницы не ищется (маска
    /// считается у рисования, к которому применена).
    pub mask_depth: usize,
}

impl Painter<'_> {
    /// Рисование (Т60 (б), Т66, 6.2.4.2-2). Скрытое не рисуется — пропуск.
    pub(crate) fn paint(&mut self, paint: &Paint<'_>, used: &mut BTreeMap<(Category, Key), Used>) {
        if !paint.visible {
            return;
        }
        let Some(span) = paint.spans.first().copied() else {
            return;
        };
        let target = target_of(span.from.stream, self.page);
        let state = paint.state;
        if self.mask_depth == 0
            && !self.colors.transparent.contains(&self.page)
            && transparent(self.doc, state, &paint.kind)
        {
            self.colors.transparent.insert(self.page);
        }
        let (fill, stroke, own) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke, None),
            PaintKind::Text { .. } => {
                let render = state.text.render;
                (
                    matches!(render, 0 | 2 | 4 | 6),
                    matches!(render, 1 | 2 | 5 | 6),
                    None,
                )
            }
            PaintKind::Image(image) if image.masks.stencil => (true, false, None),
            PaintKind::Image(image) => (false, false, image.space.as_deref()),
            PaintKind::Shading { space, .. } => (false, false, Some(*space)),
        };
        let overprint = state.overprint;
        if overprint.mode == 1 && (overprint.fill || overprint.stroke) {
            let icc = |space: &ColorSpace| matches!(space, ColorSpace::IccBased { n: 4, .. });
            if (fill && icc(&state.fill.space))
                || (stroke && icc(&state.stroke.space))
                || own.is_some_and(icc)
            {
                self.colors.opm.entry(target).or_default().add(span);
            }
        }
        // Пространство изображения и шейдинга — употребление объекта (лексика, Т60 (а)).
        if fill {
            self.color(&state.fill, target, span, paint.resources, used);
        }
        if stroke {
            self.color(&state.stroke, target, span, paint.resources, used);
        }
    }

    /// Объявленное пространство места цвета `color` (бриф П3а-2, «Как», п. 2).
    fn color(
        &mut self,
        color: &Color<'_>,
        target: Target,
        span: Span,
        resources: &Resources<'_>,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let (doc, number, page) = (self.doc, self.number, self.page);
        let Some(set_by) = color.set_by else {
            // Начальный цвет — DeviceGray (ISO 32000-1, табл. 52).
            self.colors.device_color(
                doc,
                number,
                used,
                page,
                target,
                resources,
                Family::Gray,
                one(Some(span)),
            );
            return;
        };
        let chosen = target_of(set_by.from.stream, page);
        if chosen == target {
            // A selection in the painting stream is judged by the lexis. `SC`, `sc`,
            // `SCN`, `scn` select no space (Т85): a Device space they set came from the initial DeviceGray or
            // another stream unless the lexis of this stream has a Device operator of the
            // family; that is decided after the lexis, so no place is counted twice.
            if let Some(family) = device_of(&color.space) {
                self.colors.defaults_of(doc, number, resources);
                let key = (target, res_key(resources), family);
                merge(self.unselected.entry(key).or_default(), one(Some(span)));
            }
            return;
        }
        let Some(node) = slot(&color.space) else {
            return;
        };
        if let Some(family) = device_of(node) {
            self.colors.device_color(
                doc,
                number,
                used,
                page,
                target,
                resources,
                family,
                one(Some(span)),
            );
            return;
        }
        let Some(family) = Family::of_components(node.components()) else {
            return;
        };
        self.colors.defaults_of(doc, number, resources);
        self.pending.push(Pending {
            target,
            resources: res_key(resources),
            chosen,
            family,
            space: std::sync::Arc::new(node.clone()),
            hit: one(Some(span)),
        });
    }

    /// `/CS` группы прозрачности (Т60 (в)): Device-имя — Device-цвет потока группы,
    /// иначе пространство употреблено; ресурсы — потока группы (Т61).
    pub(crate) fn group(
        &mut self,
        group: &Value,
        target: Target,
        resources: &Resources<'_>,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let transparency = group
            .key(b"S")
            .and_then(|s| resolved(self.doc, s))
            .is_some_and(|s| s.object().and_then(Object::as_name) == Some(b"Transparency"));
        if !transparency {
            return;
        }
        let Some(space) = group.key(b"CS") else {
            return;
        };
        let (doc, number, page) = (self.doc, self.number, self.page);
        let (key, value) = match space.object() {
            Some(Object::Name(name)) => {
                if let Some(family) = device_family(name.as_bytes(), false) {
                    self.colors.device_color(
                        doc,
                        number,
                        used,
                        page,
                        target,
                        resources,
                        family,
                        one(None),
                    );
                }
                return;
            }
            Some(Object::Ref(id)) => match doc.value(*id) {
                Ok(Some(value)) => (Key::Object(*id), value),
                _ => return,
            },
            Some(Object::Array(_)) => (Key::Direct(space.holder(), b"CS".to_vec()), space),
            _ => return,
        };
        let key = (Category::ColorSpace, key);
        used.entry(key.clone()).or_insert(Used { value, page });
        self.colors.use_object(doc, number, resources, key, target);
    }

    /// Группа формы: прозрачность страницы (Т66, A.3) и `/CS` группы.
    pub(crate) fn form(
        &mut self,
        form: &Value,
        group: Option<&Group>,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let Some(group) = group else {
            return;
        };
        if group.transparency && self.mask_depth == 0 {
            self.colors.transparent.insert(self.page);
        }
        self.form_group(form, &group.value, used);
    }

    /// `/CS` группы формы или `/G` мягкой маски в ресурсах формы (без своих — страницы).
    pub(crate) fn form_group(
        &mut self,
        form: &Value,
        group: &Value,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let Some(id) = form.id() else {
            return;
        };
        let own = Resources::of(self.doc, form)
            .ok()
            .and_then(|read| read.value);
        let page_resources = self.page_resources;
        let resources = own.as_ref().unwrap_or(page_resources);
        self.group(group, Target::Object(id), resources, used);
    }
}

/// Прозрачность рисуемого элемента (Т66): мягкая маска, `ca` или `CA` < 1, `/BM` не
/// `Normal`, изображение с `/SMask`-потоком или `/SMaskInData` > 0.
fn transparent(doc: &Document, state: &GState<'_>, kind: &PaintKind<'_>) -> bool {
    let normal = match &*state.blend {
        Object::Name(name) => name.as_bytes() == b"Normal",
        Object::Array(items) => items
            .first()
            .and_then(Object::as_name)
            .is_none_or(|name| name == b"Normal"),
        _ => true,
    };
    state.soft_mask.is_some()
        || state.alpha.fill < 1.0
        || state.alpha.stroke < 1.0
        || !normal
        || matches!(kind, PaintKind::Image(image) if soft_image(doc, image))
}

/// Изображение с `/SMask`-потоком или `/SMaskInData` > 0 (A.4).
fn soft_image(doc: &Document, image: &Image) -> bool {
    if !image.masks.soft {
        return false;
    }
    let Some(dict) = image.dict.value() else {
        return false;
    };
    let smask = dict
        .key(b"SMask")
        .and_then(|value| resolved(doc, value))
        .is_some_and(|value| value.stream().is_some());
    let in_data = dict
        .key(b"SMaskInData")
        .and_then(|value| resolved(doc, value))
        .and_then(|value| value.object().and_then(Object::as_int))
        .is_some_and(|flag| flag > 0);
    smask || in_data
}
