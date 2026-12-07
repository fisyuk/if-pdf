//! Разбор пространства цвета (§8.6, табл. 62) из значения файла или из словаря
//! встроенного изображения. Неверное пространство — отказ оператора (класс Г).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_model::{Category, Error, Name, Object, Value};

use crate::census::Feature;
use crate::color::{ColorSpace, Derived, Src, cmyk_process_space};
use crate::font::Refusal;
use crate::read::{Reads, number, resolve};
use crate::run::{Level, Run};
use crate::state::Group;

/// Наибольшая вложенность пространств: база, запасное.
const DEPTH: usize = 8;

/// Узел пространства: значение файла (разыменованное) или объект встроенного.
#[derive(Clone, Debug)]
pub(crate) enum Node {
    File(Value),
    Inline(Object),
}

impl Node {
    fn object(&self) -> Option<&Object> {
        match self {
            Node::File(value) => value.object(),
            Node::Inline(object) => Some(object),
        }
    }

    fn inline(&self) -> bool {
        matches!(self, Node::Inline(_))
    }

    /// Элемент массива после разыменования.
    fn item(&self, reads: &mut dyn Reads, index: usize) -> Result<Option<Node>, Error> {
        match self {
            Node::File(value) => match value.item(index) {
                Some(child) => Ok(resolve(reads, child)?.map(Node::File)),
                None => Ok(None),
            },
            Node::Inline(Object::Array(items)) => Ok(items.get(index).cloned().map(Node::Inline)),
            Node::Inline(_) => Ok(None),
        }
    }

    fn len(&self) -> usize {
        match self.object() {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        }
    }

    fn name(&self) -> Option<Name> {
        match self.object() {
            Some(Object::Name(name)) => Some(name.clone()),
            _ => None,
        }
    }

    fn src(self) -> Src {
        match self {
            Node::File(value) => Src::Value(value),
            Node::Inline(object) => Src::Inline(object),
        }
    }
}

/// Семейство по имени без ресурсов: `DeviceGray`, `DeviceRGB`, `DeviceCMYK`,
/// `Pattern`; у встроенного — и сокращения `G`, `RGB`, `CMYK` (табл. 93).
pub(crate) fn device(name: &[u8], inline: bool) -> Option<ColorSpace> {
    Some(match name {
        b"DeviceGray" => ColorSpace::DeviceGray,
        b"DeviceRGB" => ColorSpace::DeviceRGB,
        b"DeviceCMYK" => ColorSpace::DeviceCMYK,
        b"Pattern" => ColorSpace::Pattern { base: None },
        b"G" if inline => ColorSpace::DeviceGray,
        b"RGB" if inline => ColorSpace::DeviceRGB,
        b"CMYK" if inline => ColorSpace::DeviceCMYK,
        _ => return None,
    })
}

/// Разобрать пространство: имя семейства или массив.
pub(crate) fn parse(
    reads: &mut dyn Reads,
    node: Node,
    depth: usize,
) -> Result<Result<ColorSpace, Refusal>, Error> {
    if depth > DEPTH {
        return Ok(Err("colour space is nested too deeply".into()));
    }
    let inline = node.inline();
    if let Some(name) = node.name() {
        return Ok(device(name.as_bytes(), inline).ok_or_else(|| {
            format!(
                "unknown colour space /{}",
                ifpdf_cos::quote(name.as_bytes())
            )
        }));
    }
    if !matches!(node.object(), Some(Object::Array(_))) {
        return Ok(Err("colour space is neither a name nor an array".into()));
    }
    let Some(family) = node.item(reads, 0)?.and_then(|item| item.name()) else {
        return Ok(Err("colour space family is not a name".into()));
    };
    let len = node.len();
    let item = |reads: &mut dyn Reads, index: usize| node.item(reads, index);
    let space = match family.as_bytes() {
        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"G" | b"RGB" | b"CMYK" if len == 1 => {
            match device(family.as_bytes(), inline) {
                Some(space) => space,
                None => return Ok(Err("unknown colour space".into())),
            }
        }
        b"Pattern" => match item(reads, 1)? {
            None => ColorSpace::Pattern { base: None },
            Some(base) => match parse(reads, base, depth + 1)? {
                Ok(base) => ColorSpace::Pattern {
                    base: Some(Box::new(base)),
                },
                Err(refusal) => return Ok(Err(refusal)),
            },
        },
        b"CalGray" | b"CalRGB" | b"CalCMYK" | b"Lab" => {
            let Some(dict) =
                item(reads, 1)?.filter(|dict| matches!(dict.object(), Some(Object::Dict(_))))
            else {
                return Ok(Err("CIE space has no dictionary".into()));
            };
            let src = dict.src();
            match family.as_bytes() {
                b"CalGray" => ColorSpace::CalGray(src),
                b"CalRGB" => ColorSpace::CalRGB(src),
                b"CalCMYK" => ColorSpace::CalCMYK(src),
                _ => ColorSpace::Lab(src),
            }
        }
        b"ICCBased" => {
            let Some(Node::File(profile)) = item(reads, 1)? else {
                return Ok(Err("ICCBased has no profile stream".into()));
            };
            if profile.stream().is_none() {
                return Ok(Err("ICCBased has no profile stream".into()));
            }
            let n = match profile.key(b"N") {
                Some(child) => {
                    resolve(reads, child)?.and_then(|found| found.object().and_then(number))
                }
                None => None,
            };
            let n = match n {
                Some(n) if n == 1.0 || n == 3.0 || n == 4.0 => n as u8,
                _ => return Ok(Err("/N of the ICCBased profile is not 1, 3 or 4".into())),
            };
            let alternate = match profile.key(b"Alternate") {
                // The `/Alternate` chain ends at the depth limit: Device by `/N` there (S1-50
                // C7; ISO 32000-2 Table 65).
                Some(_) if depth >= DEPTH => None,
                Some(child) => match resolve(reads, child)? {
                    Some(found) => match parse(reads, Node::File(found), depth + 1)? {
                        Ok(space) => Some(Box::new(space)),
                        Err(refusal) => return Ok(Err(refusal)),
                    },
                    None => None,
                },
                None => None,
            };
            ColorSpace::IccBased {
                n,
                alternate,
                profile: Src::Value(profile),
            }
        }
        b"Indexed" | b"I" if family.as_bytes() == b"Indexed" || inline => {
            let Some(base) = item(reads, 1)? else {
                return Ok(Err("Indexed has no base".into()));
            };
            let base = match parse(reads, base, depth + 1)? {
                Ok(base) => base,
                Err(refusal) => return Ok(Err(refusal)),
            };
            if matches!(
                base,
                ColorSpace::Pattern { .. } | ColorSpace::Indexed { .. }
            ) {
                return Ok(Err("Indexed base is Pattern or Indexed".into()));
            }
            let hival = item(reads, 2)?.and_then(|hival| hival.object().and_then(number));
            let hival = match hival {
                Some(value) if (0.0..=255.0).contains(&value) && value.fract() == 0.0 => {
                    value as u8
                }
                _ => return Ok(Err("Indexed hival is not an integer 0…255".into())),
            };
            let Some(lookup) = item(reads, 3)? else {
                return Ok(Err("Indexed has no table".into()));
            };
            let string = matches!(lookup.object(), Some(Object::Str(_)));
            let stream = matches!(&lookup, Node::File(value) if value.stream().is_some());
            if !string && !stream {
                return Ok(Err("Indexed table is neither a string nor a stream".into()));
            }
            ColorSpace::Indexed {
                base: Box::new(base),
                hival,
                lookup: lookup.src(),
            }
        }
        b"Separation" => {
            let Some(name) = item(reads, 1)?.and_then(|name| name.name()) else {
                return Ok(Err("Separation colourant name is not a name".into()));
            };
            let (alternate, tint) = match alternate_and_tint(reads, &node, 2, depth)? {
                Ok(found) => found,
                Err(refusal) => return Ok(Err(refusal)),
            };
            ColorSpace::Separation {
                name,
                alternate,
                tint,
            }
        }
        b"DeviceN" => {
            let Some(names) = item(reads, 1)? else {
                return Ok(Err("DeviceN has no names".into()));
            };
            let count = names.len();
            if count == 0 || !matches!(names.object(), Some(Object::Array(_))) {
                return Ok(Err("DeviceN names are not a non-empty array".into()));
            }
            let mut list = Vec::with_capacity(count);
            for index in 0..count {
                match names.item(reads, index)?.and_then(|name| name.name()) {
                    Some(name) => list.push(name),
                    None => return Ok(Err("DeviceN colourant name is not a name".into())),
                }
            }
            let (alternate, tint) = match alternate_and_tint(reads, &node, 2, depth)? {
                Ok(found) => found,
                Err(refusal) => return Ok(Err(refusal)),
            };
            let attributes = item(reads, 4)?;
            let (colorants, nchannel, process, cmyk) = match &attributes {
                Some(attributes) => self::attributes(reads, attributes)?,
                None => (Vec::new(), false, Vec::new(), false),
            };
            let derived = Derived::new(&list, &colorants, &process, nchannel, cmyk);
            ColorSpace::DeviceN {
                names: list,
                alternate,
                tint,
                attributes: attributes.map(Node::src),
                colorants,
                nchannel,
                process,
                derived,
            }
        }
        _ => {
            return Ok(Err(format!(
                "unknown colour space family /{}",
                ifpdf_cos::quote(family.as_bytes())
            )));
        }
    };
    Ok(Ok(space))
}

#[allow(clippy::type_complexity)]
fn alternate_and_tint(
    reads: &mut dyn Reads,
    node: &Node,
    at: usize,
    depth: usize,
) -> Result<Result<(Box<ColorSpace>, Src), Refusal>, Error> {
    let Some(alternate) = node.item(reads, at)? else {
        return Ok(Err("no alternate colour space".into()));
    };
    let alternate = match parse(reads, alternate, depth + 1)? {
        Ok(space) => space,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if matches!(
        alternate,
        ColorSpace::Pattern { .. }
            | ColorSpace::Indexed { .. }
            | ColorSpace::Separation { .. }
            | ColorSpace::DeviceN { .. }
    ) {
        return Ok(Err(
            "alternate colour space is neither device nor CIE".into()
        ));
    }
    let Some(tint) = node.item(reads, at + 1)? else {
        return Ok(Err("no tint function".into()));
    };
    Ok(Ok((Box::new(alternate), tint.src())))
}

/// Атрибуты DeviceN (табл. 71): ключи `/Colorants` в порядке словаря, NChannel ли,
/// имена `/Process /Components`, CMYK ли `/Process /ColorSpace` ([`cmyk_process_space`]).
#[allow(clippy::type_complexity)]
fn attributes(
    reads: &mut dyn Reads,
    node: &Node,
) -> Result<(Vec<Name>, bool, Vec<Name>, bool), Error> {
    let get = |reads: &mut dyn Reads, node: &Node, key: &[u8]| -> Result<Option<Node>, Error> {
        match node {
            Node::File(value) => match value.key(key) {
                Some(child) => Ok(resolve(reads, child)?.map(Node::File)),
                None => Ok(None),
            },
            Node::Inline(object) => Ok(object
                .as_dict()
                .and_then(|dict| dict.get(key))
                .cloned()
                .map(Node::Inline)),
        }
    };
    let nchannel = get(reads, node, b"Subtype")?
        .and_then(|subtype| subtype.name())
        .is_some_and(|name| name.as_bytes() == b"NChannel");
    let colorants = match get(reads, node, b"Colorants")? {
        Some(found) => match found.object() {
            Some(Object::Dict(dict)) => dict.iter().map(|(name, _)| name.clone()).collect(),
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    let mut process = Vec::new();
    let mut cmyk = false;
    if let Some(found) = get(reads, node, b"Process")? {
        if let Some(space) = get(reads, &found, b"ColorSpace")? {
            cmyk = match space.name() {
                Some(family) => cmyk_process_space(family.as_bytes(), None),
                None => {
                    let family = space.item(reads, 0)?.and_then(|family| family.name());
                    let n = match space.item(reads, 1)? {
                        Some(Node::File(profile)) => match profile.key(b"N") {
                            Some(child) => resolve(reads, child)?
                                .and_then(|found| found.object().and_then(number)),
                            None => None,
                        },
                        _ => None,
                    };
                    family.is_some_and(|family| cmyk_process_space(family.as_bytes(), n))
                }
            };
        }
        if let Some(components) = get(reads, &found, b"Components")? {
            for index in 0..components.len() {
                if let Some(name) = components.item(reads, index)?.and_then(|name| name.name()) {
                    process.push(name);
                }
            }
        }
    }
    Ok((colorants, nchannel, process, cmyk))
}

/// Имена плашек, которые находит просмотр ёмкости (Е1, «Вывод»): Separation, имена
/// DeviceN, базы Indexed и Pattern — без ключей `/Colorants`.
pub(crate) fn declared(space: &ColorSpace, out: &mut BTreeSet<Name>) {
    match space {
        ColorSpace::Separation { name, .. } => {
            if crate::color::counted(name.as_bytes()) {
                out.insert(name.clone());
            }
        }
        ColorSpace::DeviceN { names, .. } => {
            for name in names {
                if crate::color::counted(name.as_bytes()) {
                    out.insert(name.clone());
                }
            }
        }
        ColorSpace::Indexed { base, .. } => declared(base, out),
        ColorSpace::Pattern { base: Some(base) } => declared(base, out),
        _ => {}
    }
}

/// The key of a default space (ISO 32000-2 §8.6.5.6): `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK`
/// (brief S1-34, R10; brief S1-49, part 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum DefaultKey {
    Gray,
    Rgb,
    Cmyk,
}

impl DefaultKey {
    pub(crate) const ALL: [DefaultKey; 3] = [DefaultKey::Gray, DefaultKey::Rgb, DefaultKey::Cmyk];

    /// The name of the key in the `/ColorSpace` of the resources.
    pub fn name(self) -> &'static str {
        match self {
            DefaultKey::Gray => "DefaultGray",
            DefaultKey::Rgb => "DefaultRGB",
            DefaultKey::Cmyk => "DefaultCMYK",
        }
    }

    /// The name of the Device space that is replaced.
    fn device_name(self) -> &'static str {
        match self {
            DefaultKey::Gray => "DeviceGray",
            DefaultKey::Rgb => "DeviceRGB",
            DefaultKey::Cmyk => "DeviceCMYK",
        }
    }

    /// The number of components of the default space: the same as in the Device space that is
    /// replaced.
    fn components(self) -> usize {
        match self {
            DefaultKey::Gray => 1,
            DefaultKey::Rgb => 3,
            DefaultKey::Cmyk => 4,
        }
    }

    /// The number of the key in the arrays by keys (frame, cache).
    pub(crate) fn index(self) -> usize {
        match self {
            DefaultKey::Gray => 0,
            DefaultKey::Rgb => 1,
            DefaultKey::Cmyk => 2,
        }
    }

    /// The key that replaces the Device space `space`.
    fn of_device(space: &ColorSpace) -> Option<DefaultKey> {
        match space {
            ColorSpace::DeviceGray => Some(DefaultKey::Gray),
            ColorSpace::DeviceRGB => Some(DefaultKey::Rgb),
            ColorSpace::DeviceCMYK => Some(DefaultKey::Cmyk),
            _ => None,
        }
    }

    /// The census feature of the key.
    fn feature(self) -> Feature {
        match self {
            DefaultKey::Rgb => Feature::DefaultRgb,
            DefaultKey::Gray | DefaultKey::Cmyk => Feature::DefaultSpace,
        }
    }

    /// Whether the key replaces in a soft mask group: `/DefaultRGB` does (brief S1-34, R10),
    /// `/DefaultGray` and `/DefaultCMYK` do not (brief S1-49, part 2: as the `/CS` of the mask
    /// group and by the decision of 2026-12-01 'a luminosity mask is without colour management').
    fn in_mask(self) -> bool {
        self == DefaultKey::Rgb
    }
}

/// `/Default*` ресурсов одного потока (ISO 32000-2 §8.6.5.6; бриф S1-34, Р10).
#[derive(Clone, Debug)]
pub(crate) enum DefaultValue {
    /// Ключа нет.
    Absent,
    /// То же Device-пространство (`/DefaultRGB /DeviceRGB` и т. п.): допустимо (§8.6.5.6:
    /// любое, кроме Lab, Indexed, Pattern), замена ничего не меняет.
    Device,
    /// Годное пространство с числом компонент ключа.
    Space(Arc<ColorSpace>),
    /// Негодное значение (Lab, Indexed, Pattern, не то число компонент, не пространство):
    /// gs рисует как без него и жалуется (замер Ш0.9 S1-34; §5 и шаг 0 посадки 2
    /// S1-49) — неготово «Илья» при входе в поток ([`Run::entered_defaults`]); в глифе
    /// Type 3, чьи ресурсы gs не смотрит, — как без него, с `pdf.content`. Separation и
    /// DeviceN gs регистрирует — `inks`. `space` — значение разобрано как пространство
    /// (замер: на такое значение `/Default*` gs выдаёт предупреждение); нет — не
    /// пространство вовсе: реакция gs
    /// по видам разная (`[/Separation /SpotA]` — молчит и рисует как без него; ревью диффа
    /// посадки 2, М5).
    Broken {
        what: String,
        inks: Option<Arc<ColorSpace>>,
        space: bool,
    },
}

/// Что сказано о `/Default*` контекста (ревью диффа S1-34, С1): жалоба (или `pdf.content`
/// у Device-пространства) при входе в поток и `pdf.content` у глифа Type 3 или ячейки
/// узора — раздельно, раз на контекст и ключ каждое: одно другого не гасит.
#[derive(Clone, Copy, Default)]
pub(crate) struct Said {
    pub(crate) entered: bool,
    pub(crate) inside: bool,
}

/// `/Default*` по цепочке gs у кадра (ревью диффа S1-34, С2): пространство и его
/// контекст; `None` — нет годного (или в группе маски — без замены).
pub(crate) type GsDefault = Option<(Arc<ColorSpace>, usize)>;

impl DefaultValue {
    pub(crate) fn space(&self) -> Option<&Arc<ColorSpace>> {
        match self {
            DefaultValue::Space(space) => Some(space),
            _ => None,
        }
    }

    /// Разобранное значение `/Default*` ключа `key`.
    fn of(space: &Arc<ColorSpace>, key: DefaultKey) -> DefaultValue {
        let n = key.components();
        let broken = |inks: Option<Arc<ColorSpace>>| DefaultValue::Broken {
            what: format!("{} with {} components", space.family(), space.components()),
            inks,
            space: true,
        };
        if DefaultKey::of_device(space) == Some(key) {
            return DefaultValue::Device;
        }
        match &**space {
            ColorSpace::Lab(_) | ColorSpace::Indexed { .. } | ColorSpace::Pattern { .. } => {
                broken(None)
            }
            ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
                if space.components() != n =>
            {
                broken(Some(space.clone()))
            }
            _ if space.components() != n => broken(None),
            _ => DefaultValue::Space(space.clone()),
        }
    }
}

/// Пространство при выборе (бриф S1-34, Р10).
pub(crate) struct Selected {
    pub(crate) space: Arc<ColorSpace>,
    /// Пространство по модели gs (замер Ш0.6) не то, что по стандарту: покраска идёт в
    /// счёт `Outcome::default_gs_differs`. В режиме gs — всегда нет.
    pub(crate) differs: bool,
    /// Чем заменено Device-пространство (ключ и пространство по умолчанию); `None` —
    /// замены нет.
    pub(crate) applied: Option<(DefaultKey, Arc<ColorSpace>)>,
}

/// Место Device-пространства в дереве, которое заменяет `/Default*` (§8.6.5.6): само,
/// база Indexed, запасное Separation и DeviceN, нижнее пространство Pattern (бесцветный
/// узор; бриф S1-49, посадка 3, М3: gs заменяет так же — сцена `pt2_gray_default`) — и
/// ключ замены. `/Alternate` ICCBased — нет: оно не выбрано в PDF.
pub(crate) fn slot(space: &ColorSpace) -> Option<DefaultKey> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => slot(base),
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            DefaultKey::of_device(alternate)
        }
        other => DefaultKey::of_device(other),
    }
}

/// Место Device-пространства — запасное Separation или DeviceN (и у базы Indexed).
fn special_slot(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            special_slot(base)
        }
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            DefaultKey::of_device(alternate).is_some()
        }
        _ => false,
    }
}

/// Дерево с местом Device-пространства ключа `key`, заменённым на `default`. Внутри
/// `default` замены нет: его запасное и база второй раз не подменяются (Р10; бриф S1-49,
/// посадка 2: «замена действует один раз»).
fn substitute(space: &ColorSpace, key: DefaultKey, default: &ColorSpace) -> ColorSpace {
    match space {
        ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } => ColorSpace::Indexed {
            base: Box::new(substitute(base, key, default)),
            hival: *hival,
            lookup: lookup.clone(),
        },
        ColorSpace::Pattern { base: Some(base) } => ColorSpace::Pattern {
            base: Some(Box::new(substitute(base, key, default))),
        },
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => {
            let mut out = space.clone();
            if let ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } =
                &mut out
                && DefaultKey::of_device(alternate) == Some(key)
            {
                **alternate = default.clone();
            }
            out
        }
        other if DefaultKey::of_device(other) == Some(key) => default.clone(),
        other => other.clone(),
    }
}

/// Пространство по умолчанию не годится как пространство смешения группы (§11.3.4,
/// табл. 147): Separation и DeviceN.
pub(crate) fn not_blending(space: &ColorSpace) -> bool {
    matches!(
        space,
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
    )
}

/// Пространство по умолчанию переводит цвет через свой профиль: ICCBased и CalGray
/// (заметка `render.default_applied`, решение Ильи 2026-12-03; у CMYK рендер ещё сверяет
/// профиль с выходным).
fn profiled(space: &ColorSpace) -> bool {
    matches!(space, ColorSpace::IccBased { .. } | ColorSpace::CalGray(_))
}

impl Run<'_, '_> {
    /// `/Default*` ключа `key` ресурсов контекста `context` кадра `frame`: разбор — один на
    /// контекст и ключ за прогон. Ищется только в словаре контекста, у вызывающих — нет
    /// (Р10). Событие поиска — при каждом обращении, и из кеша (четвёртое ревью правок
    /// посадки 1a S1-44, С2): это единственное место события `/Default*` пространств (трёх
    /// ключей) — ключ здесь, остальное — [`Run::resolve_in`] и [`Run::report`].
    pub(crate) fn default_of(
        &mut self,
        context: usize,
        frame: usize,
        key: DefaultKey,
    ) -> Result<DefaultValue, Error> {
        let name = key.name().as_bytes();
        if let Some((found, _, value)) = self.cache.defaults.get(&(context, key)) {
            let (found, value) = (found.clone(), value.clone());
            let value = value.as_ref().map(|value| (value, context));
            self.report(Category::ColorSpace, name, value, frame);
            return Ok(found);
        }
        let lookup = self.resolve_in(context, frame, Category::ColorSpace, name)?;
        let value = lookup.as_ref().map(|(value, _)| value.clone());
        let found = match lookup {
            None => DefaultValue::Absent,
            Some((value, place)) => match self.space_at(place, value)? {
                Ok(space) => DefaultValue::of(&space, key),
                Err(refusal) => DefaultValue::Broken {
                    what: refusal,
                    inks: None,
                    space: false,
                },
            },
        };
        self.memo.retain(crate::memo::ENTRY, None)?;
        self.cache
            .defaults
            .insert((context, key), (found.clone(), Said::default(), value));
        Ok(found)
    }

    /// `/Default*` ключа `key` контекста для цепочки gs ([`Run::gs_default`]): разобранный —
    /// из кеша без события (его значение сообщено при входе в поток или подмене в нём, на
    /// стороне этого потока; цепочка вне режима gs рисованием не правит — только счёт
    /// переписи; S1-44, решения координатора о проверке правок четвёртого ревью, п. 3), не
    /// разобранный — [`Run::default_of`] с событием.
    fn default_known(
        &mut self,
        context: usize,
        frame: usize,
        key: DefaultKey,
    ) -> Result<DefaultValue, Error> {
        match self.cache.defaults.get(&(context, key)) {
            Some((found, _, _)) => Ok(found.clone()),
            None => self.default_of(context, frame, key),
        }
    }

    /// Отметить сказанное о `/Default*` контекста (`pick` — какое из двух); `true` —
    /// уже было сказано.
    fn said(&mut self, context: usize, key: DefaultKey, pick: fn(&mut Said) -> &mut bool) -> bool {
        self.cache
            .defaults
            .get_mut(&(context, key))
            .is_some_and(|(_, said, _)| std::mem::replace(pick(said), true))
    }

    /// Сказано ли о `/Default*` контекста при входе в поток.
    fn said_on_entry(&self, context: usize, key: DefaultKey) -> bool {
        self.cache
            .defaults
            .get(&(context, key))
            .is_some_and(|(_, said, _)| said.entered)
    }

    /// Вход в поток со своими ресурсами (страница, форма, вид аннотации, группа мягкой
    /// маски; бриф S1-34, Р10; замер Ш0.9; S1-49 §5): gs разбирает `/Default*` ресурсов
    /// потока при входе, а не при выборе Device-пространства. Краски Separation и DeviceN
    /// регистрируются и без покраски (пустые пластины; в группе маски — нет, как у любой
    /// плашки); на негодное значение gs сообщает, что пространство по умолчанию
    /// неверно и пропущено, — неготово «Илья» по правилу четырёх случаев
    /// (п. 3), раз на контекст и ключ. На `/DefaultRGB /DeviceRGB` и `/DefaultCMYK
    /// /DeviceCMYK` gs жалуется так же, но рисует, как велит стандарт, — `pdf.content` раз
    /// на контекст (толкование 2026-11-27 о «вне структуры»; ревью диффа М1); на
    /// `/DefaultGray /DeviceGray` gs молчит (S1-49 §5). Глиф Type 3 сюда не идёт: его
    /// ресурсы gs не смотрит.
    pub(crate) fn entered_defaults(&mut self, context: usize) -> Result<(), Error> {
        let top = self.frames.len().saturating_sub(1);
        if !self.frame().is_some_and(|frame| frame.mode.mask) {
            self.cache.default_outside_mask.insert(context);
        }
        for key in DefaultKey::ALL {
            self.entered_default(context, top, key)?;
        }
        Ok(())
    }

    fn entered_default(
        &mut self,
        context: usize,
        frame: usize,
        key: DefaultKey,
    ) -> Result<(), Error> {
        let found = self.default_of(context, frame, key)?;
        let name = key.name();
        match &found {
            DefaultValue::Space(space)
                if matches!(
                    **space,
                    ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
                ) =>
            {
                self.register(space, 0)?;
            }
            DefaultValue::Device if key != DefaultKey::Gray => {
                if !self.said(context, key, |said| &mut said.entered) {
                    let device = key.device_name();
                    self.content(
                        format!(
                            "/{name} /{device}: allowed by the standard and changes nothing (ISO 32000-2 §8.6.5.6); gs reports that the default space is invalid and skipped, and draws the same (measurement Sh0.9 S1-34)"
                        ),
                        0,
                    );
                }
            }
            DefaultValue::Broken { what, inks, space } => {
                if !self.said(context, key, |said| &mut said.entered) {
                    let n = key.components();
                    let text = if *space {
                        format!(
                            "default_space (/{name} {what}): not a default space (ISO 32000-2 §8.6.5.6: {n} components, not Lab, Indexed, Pattern); gs reports that the default space is invalid and skipped: Ilya's decision"
                        )
                    } else {
                        format!(
                            "default_space (/{name} {what}): not a colour space (ISO 32000-2 §8.6.5.6); the reaction of gs differs by kind: on [/Separation /SpotA] it is silent and draws as without it: Ilya's decision"
                        )
                    };
                    self.repair(text, 0);
                }
                if let Some(inks) = inks {
                    self.register(inks, 0)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `/Default*` по модели gs (замер Ш0.6 S1-34; S1-49 §5, §8.3, шаг 0 посадки 2):
    /// цепочка потоков от кадра `top` к странице, как имена у вызывающих; глиф Type 3 своих
    /// ресурсов в цепочку не добавляет; Device-пространство и негодное значение
    /// пропускаются. В группе мягкой маски `/DefaultGray` и `/DefaultCMYK` своего кадра —
    /// без замены, кроме Separation и DeviceN (шаг 0: свой ICCBased маски gs не применяет,
    /// свой Separation — применяет). Итог кадра держится в нём до выхода
    /// (`Frame::gs_default`; ревью диффа С2): у кадра с годным своим — свой, иначе — итог
    /// кадра под ним, на дне — страничный. Кадры считаются сверху вниз до первого готового
    /// или годного своего (тот же порядок разбора, что без запоминания), каждый — раз за
    /// жизнь: выбор стоит O(1) в среднем.
    fn gs_default(&mut self, top: Option<usize>, key: DefaultKey) -> Result<GsDefault, Error> {
        let page = self.page_context;
        let page_default = |run: &mut Self| -> Result<GsDefault, Error> {
            Ok(run
                .default_known(page, 0, key)?
                .space()
                .cloned()
                .map(|s| (s, page)))
        };
        let Some(top) = top.filter(|&top| top < self.frames.len()) else {
            return page_default(self);
        };
        let at = key.index();
        // `low` — нижний кадр без итога: от него до `top` итог — `value`.
        let mut low = top + 1;
        let value = loop {
            let Some(below) = low.checked_sub(1) else {
                break page_default(self)?;
            };
            let Some(frame) = self.frames.get(below) else {
                break page_default(self)?;
            };
            if let Some(known) = frame.gs_default.get(at).and_then(Option::as_ref) {
                break known.clone();
            }
            // Модель gs — контекст gs кадра (посадка Ц6 S1-50).
            let (level, context, mask) = (frame.level, frame.gs_context, frame.mode.mask);
            low = below;
            if level != Level::Glyph
                && let DefaultValue::Space(space) = self.default_known(context, below, key)?
            {
                // Свои ресурсы кадра маски — контекст не тот, что у кадра под ним (без
                // `/Resources` форма живёт в словаре вызывающего).
                let own = match below.checked_sub(1) {
                    Some(under) => self.frames.get(under).map(|f| f.gs_context) != Some(context),
                    None => context != page,
                };
                if mask && own && !key.in_mask() && !not_blending(&space) {
                    break None;
                }
                break Some((space, context));
            }
        };
        for frame in self.frames.iter_mut().take(top + 1).skip(low) {
            if let Some(slot) = frame.gs_default.get_mut(at) {
                *slot = Some(value.clone());
            }
        }
        Ok(value)
    }

    /// Верхний кадр и его контекст (у страницы до входа — контекст страницы).
    pub(crate) fn top_context(&self) -> (usize, Option<usize>) {
        let top = self.frames.len().checked_sub(1);
        let context = top
            .and_then(|top| self.frames.get(top))
            .map_or(self.page_context, |frame| frame.context);
        (context, top)
    }

    /// Выбор пространства (§8.6.5.6; бриф S1-34, Р10; бриф S1-49, посадка 2): места
    /// DeviceGray, DeviceRGB, DeviceCMYK — `/Default*` ресурсов верхнего кадра; в режиме gs
    /// — по его цепочке. Заменённое ICCBased или CalGray у Gray и CMYK запоминается для
    /// заметки `render.default_applied`. `shared` — `space` общий `Arc` прогона: замена
    /// запоминается.
    pub(crate) fn select(
        &mut self,
        space: &Arc<ColorSpace>,
        shared: bool,
        at: usize,
    ) -> Result<Selected, Error> {
        let (context, top) = self.top_context();
        let selected = self.select_in(space, shared, at, context, top)?;
        // Запасное Separation и DeviceN при выборе не выбрано: краска есть (§8.6.5.6:
        // замена — «only if the alternate colour space is actually selected»); заметки нет
        // (ревью диффа посадки 2, М1).
        if !special_slot(space)
            && let Some((key, default)) = &selected.applied
        {
            self.note_applied(*key, default)?;
        }
        Ok(selected)
    }

    /// Запомнить заменённое `/DefaultGray` или `/DefaultCMYK` с профилем (раз на
    /// пространство).
    pub(crate) fn note_applied(
        &mut self,
        key: DefaultKey,
        default: &Arc<ColorSpace>,
    ) -> Result<(), Error> {
        if key == DefaultKey::Rgb || !profiled(default) {
            return Ok(());
        }
        let known = self
            .default_applied
            .iter()
            .any(|(k, s)| *k == key && Arc::ptr_eq(s, default));
        if !known {
            self.memo.retain(crate::memo::ENTRY, None)?;
            self.default_applied.push((key, default.clone()));
        }
        Ok(())
    }

    /// Выбор в потоке `context` с цепочкой gs от кадра `top`. Негодный `/Default*` — как
    /// без него (неготово «Илья» и краски — при входе в поток, `entered_defaults`; у глифа
    /// Type 3 и ячейки узора, куда входа нет, — `pdf.content`, красок нет: ревью диффа С1,
    /// Ж1). В группе мягкой маски `/DefaultGray` и `/DefaultCMYK` не заменяют; где gs
    /// заменяет, — счёт `differs`.
    pub(crate) fn select_in(
        &mut self,
        space: &Arc<ColorSpace>,
        shared: bool,
        at: usize,
        context: usize,
        top: Option<usize>,
    ) -> Result<Selected, Error> {
        let unchanged = |differs| Selected {
            space: space.clone(),
            differs,
            applied: None,
        };
        let Some(key) = slot(space) else {
            return Ok(unchanged(false));
        };
        let name = key.name();
        let own = self.default_of(context, top.unwrap_or(0), key)?;
        if !matches!(own, DefaultValue::Absent) {
            self.memo.feature(key.feature());
        }
        // Поток, в который был вход, сказал при входе (`entered_defaults`); здесь —
        // верхний кадр без входа: глиф Type 3 (его ресурсы gs не смотрит и не жалуется,
        // красок не регистрирует, замер Ш0.9) или ячейка узора (не замерено). Группа
        // страницы (`top` — нет кадра) — до входа в страницу: молча.
        let top_frame = top.and_then(|top| self.frames.get(top));
        let masked = top_frame.is_some_and(|frame| frame.mode.mask);
        let unentered = top_frame
            .map(|frame| frame.level)
            .filter(|level| matches!(level, Level::Glyph | Level::Pattern));
        if let DefaultValue::Broken { what, .. } = &own
            && let Some(level) = unentered
            && !self.said_on_entry(context, key)
            && !self.said(context, key, |said| &mut said.inside)
        {
            let whose = if level == Level::Glyph {
                "a Type 3 glyph"
            } else {
                "a pattern cell"
            };
            let gs = if level == Level::Glyph {
                "gs does not look at the glyph resources"
            } else {
                "gs is not measured"
            };
            let n = key.components();
            self.content(
                format!(
                    "/{name} ({what}) in the resources of {whose} is not a default space (ISO 32000-2 §8.6.5.6: {n} components, not Lab, Indexed, Pattern): drawn as without it; {gs} (class 2)"
                ),
                at,
            );
        }
        let gs = self.gs_default(top, key)?;
        let gs_mode = self.it.gs_mode;
        // В группе мягкой маски по стандарту `/DefaultGray` и `/DefaultCMYK` не заменяют
        // (бриф S1-49, посадка 2; решение координатора 6 по повторному ревью).
        let standard = if masked && !key.in_mask() {
            None
        } else {
            own.space().cloned()
        };
        // Запасное Separation и DeviceN не выбрано (краска есть, §8.6.5.6): замена его не
        // видна ни по стандарту, ни у gs — счёта нет (ревью диффа посадки 2, М1). Видно одно:
        // `/Default*` цепочки gs — Separation или DeviceN, и gs отказывает оператору с
        // жалобой «error executing PDF token» (шаг 0, двойник DeviceN; замер
        // `s149p2f_spotdn_form_dn`: плашка формы у gs не нарисована), а по стандарту
        // плашка рисуется.
        let inks = |space: Option<&Arc<ColorSpace>>| space.is_some_and(|s| not_blending(s));
        let differs = !gs_mode
            && if special_slot(space) {
                inks(gs.as_ref().map(|(space, _)| space)) && !inks(standard.as_ref())
            } else {
                match (standard.as_ref(), &gs) {
                    (Some(a), Some((b, _))) => !(Arc::ptr_eq(a, b) || a.same(b)),
                    (None, None) => false,
                    _ => true,
                }
            };
        // В режиме gs подменяет цепочка: событие — и по словарю, давшему значение (С2).
        if gs_mode
            && let Some((_, from)) = &gs
            && *from != context
        {
            let from = *from;
            let frame = self
                .frames
                .iter()
                .rposition(|frame| frame.gs_context == from)
                .unwrap_or(0);
            self.default_of(from, frame, key)?;
        }
        let chosen = if gs_mode {
            gs
        } else {
            standard.map(|space| (space, context))
        };
        let Some((default, from)) = chosen else {
            return Ok(unchanged(differs));
        };
        // Separation или DeviceN потока, разобранного вне группы мягкой маски, в самой
        // группе: яркость у gs не та, что у того же пространства, заданного в группе явно
        // (замер Ш0.9, `dr-smask-nores`; S1-49 шаг 0 посадки 2, `m_g_sep_page`), правила
        // нет — неготово «Илья».
        if not_blending(&default) && masked && self.cache.default_outside_mask.contains(&from) {
            self.repair(
                format!(
                    "default_space (/{name} Separation or DeviceN of the calling stream in a soft mask group: the luminosity in gs differs from that of the same space given explicitly; measurement Sh0.9): Ilya's decision"
                ),
                at,
            );
            return Ok(unchanged(differs));
        }
        // Separation или DeviceN запасным Separation и DeviceN: §8.6.6.4 не допускает, gs
        // отказывает оператору с жалобой (замер Ш0.9, `dr-spot-alt-rgb`; S1-49 шаг 0
        // посадки 2, двойник DeviceN) — неготово «Илья».
        if not_blending(&default) && special_slot(space) {
            self.repair(
                format!(
                    "default_space (/{name} Separation or DeviceN as an alternate Separation or DeviceN: ISO 32000-2 §8.6.6.4 does not allow it; gs complains 'error executing PDF token'): Ilya's decision"
                ),
                at,
            );
            return Ok(unchanged(differs));
        }
        Ok(Selected {
            space: self.substituted(space, key, &default, shared)?,
            differs,
            applied: Some((key, default)),
        })
    }

    /// `/CS` и `/ColorSpace` группы в Device-пространстве (табл. 147; бриф S1-34, Р10;
    /// замер Ш0.6; S1-49 шаг 0 посадки 2): у группы страницы (`page`, кадров ещё нет) —
    /// `/Default*` страницы, у группы формы и вида — вызывающего потока (верхний кадр), как
    /// gs; в режиме gs — цепочка от него. Группа мягкой маски сюда не идёт: итог gs от её
    /// `/CS` не зависит. Separation и DeviceN не пространство смешения (§11.3.4): у страницы
    /// — смешение в Device-пространстве, краски регистрируются (как gs, Ш0.6) — их
    /// возвращает вызов, кадр для регистрации ещё не открыт; у формы — замена, неготовая
    /// признаком `group_space`.
    pub(crate) fn group_select(
        &mut self,
        group: &mut Group,
        page: bool,
        at: usize,
    ) -> Result<Option<Arc<ColorSpace>>, Error> {
        let mut inks = None;
        for slot in [&mut group.space, &mut group.color_space] {
            let Some(space) = slot.as_ref() else {
                continue;
            };
            let Some(key) = DefaultKey::of_device(space) else {
                continue;
            };
            let (context, top) = if page {
                (self.page_context, None)
            } else {
                self.top_context()
            };
            let selected = self.select_in(space, true, at, context, top)?;
            if selected.differs {
                self.default_gs_differs += 1;
            }
            if page && not_blending(&selected.space) {
                let name = key.name();
                self.content(
                    format!(
                        "/{name} Separation or DeviceN for the /CS of the page group is not a blending space (ISO 32000-2 §11.3.4): blending in a Device space, the colourants are registered, as gs does (class 2)"
                    ),
                    at,
                );
                inks = Some(selected.space);
                continue;
            }
            // Замена `/CS` группы — применение `/Default*` файла (ISO 32000-2, табл. 145,
            // `CS`): смешение идёт в его профиле, чистый K может стать составным — заметка,
            // как при выборе (ревью диффа посадки 2, Ж1).
            if let Some((key, default)) = &selected.applied {
                self.note_applied(*key, default)?;
            }
            *slot = Some(selected.space);
        }
        Ok(inks)
    }

    /// Дерево с заменой; общее (`shared`) — одна замена на пару (пространство,
    /// `/Default*`) за прогон: копия DeviceN на N имён не делается на каждом `cs`.
    /// Замена не входит в кеш разбора (`space_at`): Indexed по ссылке, общий для двух
    /// потоков с разными `/Default*`, получает у каждого свою базу (Р10).
    fn substituted(
        &mut self,
        space: &Arc<ColorSpace>,
        key: DefaultKey,
        default: &Arc<ColorSpace>,
        shared: bool,
    ) -> Result<Arc<ColorSpace>, Error> {
        if DefaultKey::of_device(space) == Some(key) {
            return Ok(default.clone());
        }
        let ptr = (Arc::as_ptr(space) as usize, Arc::as_ptr(default) as usize);
        if shared && let Some((_, found)) = self.cache.substituted.get(&ptr) {
            return Ok(found.clone());
        }
        let made = Arc::new(substitute(space, key, default));
        self.memo.retain(crate::memo::ENTRY + made.weight(), None)?;
        if shared {
            // Держим и исходное: его адрес — ключ, он не освободится за прогон.
            self.cache
                .substituted
                .insert(ptr, (space.clone(), made.clone()));
        }
        Ok(made)
    }
}
