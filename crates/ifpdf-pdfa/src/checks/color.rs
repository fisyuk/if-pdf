//! Правила цвета П3а-2 по итогу прохода (бриф П3а-2, «Как», пп. 3–5; `design.md`, Т9,
//! Т60–Т66).
//!
//! - Употреблённые объекты цвета — пространства, изображения, шейдинги, узоры-шейдинги —
//!   обходятся со вложенными (Т60): каждый косвенный объект и его маска семейств Device
//!   внутри — раз; употребление пересекает маску с маской потоков (`Spread`, Т61), пар
//!   «объект × поток» нет.
//! - Профиль ICC — первые 128 байт распакованного потока, раз на поток; бюджет вызова
//!   распаковки свой ([`ICC_BUDGET`]).
//! - Device-цвет потоков и объектов — по намерению (Т62); OPM (6.2.4.2-2); плашки (Т64);
//!   JPX (Т65); прозрачность страниц (Т66).
//!
//! Шаг бюджета — на узел пространства, имя DeviceN и запись `/Colorants`, узел сравнения
//! Т64 и коробку JPX; бюджет кончился — нерешённые правила «не проверено» (`Engine`).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Place};
use ifpdf_cos::{Dict, ErrorKind, ObjId, Object, Stream};
use ifpdf_model::Category;

use super::content::{
    Family, Halt, Key, Pass, Skipped, Spread, Target, Used, color_rules, describe, device_family,
    place,
};
use super::{Ctx, Got, Intent, Silent, Stop};

/// Бюджет распаковки заголовка профиля ICC на вызов: первый кусок распаковки `ifpdf-cos`
/// (замер шага 1 брифа П3а-2, `measurements.md`).
pub(crate) const ICC_BUDGET: usize = 8192;

/// Заголовок профиля ICC (ICC.1, 7.2).
const HEADER: usize = 128;

/// Nesting limit of colour spaces in one walk (base of Indexed and Pattern, alternate of
/// Separation and DeviceN, `/Process /ColorSpace`, `/Colorants`). A valid space nests a few
/// levels (ISO 32000-1, 8.6.6.3: the base of Indexed is neither Indexed nor Pattern).
const SPACE_DEPTH: usize = 32;

/// Nesting limit of objects compared by value (Т64, 6.2.4.4-2): past it the comparison is
/// not decided and the rule is "unchecked" (`File`).
const EQUAL_DEPTH: usize = 32;

/// Составляющие процесса DeviceN (ISO 32000-1, 8.6.6.4).
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// Хвосты правил П3а-2 части; `None` — правила в части нет.
struct Tails {
    icc: &'static str,
    icc_n: Option<&'static str>,
    opm: Option<&'static str>,
    /// Device-цвет: Gray, RGB, CMYK.
    device: [&'static str; 3],
    inks: &'static str,
    ink_limit: usize,
    colorants: Option<&'static str>,
    same: Option<&'static str>,
    /// JPX: каналы, APPROX, METH, CIEJab, глубина.
    jpx: Option<[&'static str; 5]>,
    group: Option<&'static str>,
}

fn tails(number: u8) -> Tails {
    if number == 1 {
        Tails {
            icc: "6.2.3.2-1",
            icc_n: Some("6.2.3.2-2"),
            opm: None,
            device: ["6.2.3.3-3", "6.2.3.3-1", "6.2.3.3-2"],
            inks: "6.1.12-9",
            ink_limit: 8,
            colorants: None,
            same: None,
            jpx: None,
            group: None,
        }
    } else {
        Tails {
            icc: "6.2.4.2-1",
            icc_n: None,
            opm: Some("6.2.4.2-2"),
            device: ["6.2.4.3-4", "6.2.4.3-2", "6.2.4.3-3"],
            inks: "6.1.13-9",
            ink_limit: 32,
            colorants: Some("6.2.4.4-1"),
            same: Some("6.2.4.4-2"),
            jpx: Some([
                "6.2.8.3-1",
                "6.2.8.3-2",
                "6.2.8.3-3",
                "6.2.8.3-4",
                "6.2.8.3-5",
            ]),
            group: Some("6.2.10-2"),
        }
    }
}

impl Tails {
    /// Правило Device-цвета семейства.
    fn device(&self, family: Family) -> &'static str {
        let [gray, rgb, cmyk] = self.device;
        match family {
            Family::Gray => gray,
            Family::Rgb => rgb,
            Family::Cmyk => cmyk,
        }
    }
}

/// Число big-endian из 2 байт с `at`.
fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

/// Число big-endian из 4 байт с `at`.
fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn family_name(family: Family) -> &'static str {
    match family {
        Family::Gray => "DeviceGray",
        Family::Rgb => "DeviceRGB",
        Family::Cmyk => "DeviceCMYK",
    }
}

/// Счётчики проверки 6 брифа П3а-2: масок посчитано, профилей прочитано, Separation
/// сравнено с представителем имени.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counts {
    pub masks: u64,
    pub profiles: u64,
    pub compares: u64,
}

/// Место употреблённого объекта: ключ набора и первая страница.
#[derive(Clone)]
struct At<'k> {
    key: &'k Key,
    page: usize,
}

impl At<'_> {
    /// Косвенный — номер; прямое значение — держатель и имя.
    fn place(&self) -> Place {
        let (object, key) = match self.key {
            Key::Object(id) => (Some(*id), None),
            Key::Direct(holder, name) => (
                Some(*holder),
                Some(String::from_utf8_lossy(name).into_owned()),
            ),
        };
        Place {
            page: u32::try_from(self.page).ok(),
            object,
            span: None,
            key,
        }
    }

    /// Место вложенного косвенного объекта `id`.
    fn object(&self, id: ObjId) -> Place {
        Place {
            page: u32::try_from(self.page).ok(),
            object: Some(id),
            span: None,
            key: None,
        }
    }
}

/// Состояние суда.
struct Judge {
    tails: Tails,
    rules: &'static [&'static str],
    skipped: Skipped,
    /// Бюджет кончился.
    out: bool,
    /// Маски семейств Device косвенных объектов цвета (Т60): раз на объект.
    masks: BTreeMap<ObjId, u8>,
    /// Объекты на пути обхода — цикл ссылок даёт пустую маску.
    path: BTreeSet<ObjId>,
    /// Nesting of [`Judge::space`] calls now; past [`SPACE_DEPTH`] the walk stops.
    depth: usize,
    /// Профили ICC, уже судимые.
    profiles: BTreeSet<ObjId>,
    /// Separation по имени: представитель — запасное и функция (Т64).
    separations: BTreeMap<Vec<u8>, (Object, Object)>,
    /// Записи `/Default*`, судимые как подменившие пространства внутри объектов.
    defaults: BTreeSet<Key>,
    counts: Counts,
}

impl Judge {
    /// Шаг бюджета; кончился — все правила `unchecked` (`Engine`) один раз.
    fn spend(&mut self, cx: &mut Ctx<'_>, steps: u64) -> bool {
        if self.out {
            return false;
        }
        if cx.spend(steps) {
            return true;
        }
        self.out = true;
        cx.exhausted(self.rules, "colour rules");
        false
    }

    fn fail(cx: &mut Ctx<'_>, tail: Option<&str>, place: Place, text: String) {
        if let Some(tail) = tail {
            cx.fail(tail, place, text);
        }
    }

    /// Маска семейств Device пространства `object` со вложенными; по пути — профили ICC,
    /// DeviceN и Separation.
    /// Spaces nested deeper than [`SPACE_DEPTH`] are not walked: the colour rules are
    /// "unchecked" (`File`), the stack stays bounded (principle 7).
    fn space(&mut self, cx: &mut Ctx<'_>, object: &Object, at: &At<'_>) -> u8 {
        if !self.spend(cx, 1) {
            return 0;
        }
        if self.depth >= SPACE_DEPTH {
            for &rule in self.rules {
                self.skipped.add(
                    rule,
                    || format!("colour spaces nested deeper than {SPACE_DEPTH}"),
                    Cause::File,
                );
            }
            return 0;
        }
        self.depth += 1;
        let mask = match object {
            Object::Ref(id) => self.space_ref(cx, *id, at),
            Object::Name(name) => device_family(name.as_bytes(), false).map_or(0, Family::bit),
            Object::Array(items) => self.array(cx, items, at),
            _ => 0,
        };
        self.depth -= 1;
        mask
    }

    fn space_ref(&mut self, cx: &mut Ctx<'_>, id: ObjId, at: &At<'_>) -> u8 {
        if let Some(mask) = self.masks.get(&id) {
            return *mask;
        }
        if !self.path.insert(id) {
            return 0;
        }
        let got = cx.load(id, self.rules);
        let mask = match got.as_ref().and_then(Got::object) {
            Some(Object::Array(items)) => self.array(cx, items, at),
            Some(Object::Name(name)) => {
                device_family(name.as_bytes(), false).map_or(0, Family::bit)
            }
            _ => 0,
        };
        self.path.remove(&id);
        self.masks.insert(id, mask);
        self.counts.masks += 1;
        mask
    }

    fn array(&mut self, cx: &mut Ctx<'_>, items: &[Object], at: &At<'_>) -> u8 {
        let Some(family) = items.first().and_then(Object::as_name) else {
            return 0;
        };
        match family {
            b"ICCBased" => {
                if let Some(Object::Ref(id)) = items.get(1) {
                    self.profile(cx, *id, at);
                }
                0
            }
            b"Indexed" | b"I" | b"Pattern" => {
                items.get(1).map_or(0, |base| self.space(cx, base, at))
            }
            b"Separation" => {
                let mask = items
                    .get(2)
                    .map_or(0, |alternate| self.space(cx, alternate, at));
                self.separation(cx, items, at);
                mask
            }
            b"DeviceN" => self.device_n(cx, items, at),
            name => device_family(name, false).map_or(0, Family::bit),
        }
    }

    /// Профиль ICC `id` (Т9; ч.1 — и `/N`, 6.2.3.2-2): раз на поток.
    fn profile(&mut self, cx: &mut Ctx<'_>, id: ObjId, at: &At<'_>) {
        if !self.profiles.insert(id) {
            return;
        }
        self.counts.profiles += 1;
        let tails = [Some(self.tails.icc), self.tails.icc_n];
        let rules: Vec<&str> = tails.iter().flatten().copied().collect();
        let place = at.object(id);
        let Some(got) = cx.load(id, &rules) else {
            return;
        };
        let Some(stream) = got.stream() else {
            Self::fail(
                cx,
                Some(self.tails.icc),
                place,
                "ICCBased profile is not a stream".to_owned(),
            );
            return;
        };
        let header = match icc_header(cx, id, stream) {
            Ok(header) => header,
            Err(stop) => {
                for rule in rules {
                    self.skipped.add(rule, || stop.reason.clone(), stop.cause);
                }
                return;
            }
        };
        let n = cx.value(&stream.dict, b"N", &rules).and_then(|n| n.int());
        self.judge_profile(cx, &header, Some(n), place);
    }

    /// Заголовок профиля `header`; `n` — `/N` потока (`None` — не судится: профиль в
    /// `colr` JPX).
    fn judge_profile(
        &mut self,
        cx: &mut Ctx<'_>,
        header: &[u8],
        n: Option<Option<i64>>,
        place: Place,
    ) {
        let full = header.len() >= HEADER;
        let class = header.get(12..16).unwrap_or_default();
        let space = header.get(16..20).unwrap_or_default();
        let major = header.get(8).copied().unwrap_or(0);
        let limit = if cx.number == 1 { 3 } else { 5 };
        if !full
            || !matches!(class, b"prtr" | b"mntr" | b"scnr" | b"spac")
            || !matches!(space, b"GRAY" | b"RGB " | b"CMYK" | b"Lab ")
            || major >= limit
        {
            Self::fail(
                cx,
                Some(self.tails.icc),
                place.clone(),
                format!(
                    "ICC profile: header bytes {}, class '{}', colour space '{}', version {major}",
                    header.len().min(HEADER),
                    String::from_utf8_lossy(class),
                    String::from_utf8_lossy(space)
                ),
            );
        }
        if let (Some(rule), Some(n)) = (self.tails.icc_n, n) {
            let channels = if full { channels(space) } else { None };
            if n.is_none() || channels.is_none() || n != channels {
                Self::fail(
                    cx,
                    Some(rule),
                    place,
                    format!(
                        "/N {} with {} profile channels",
                        n.map_or_else(|| "none".to_owned(), |n| n.to_string()),
                        channels.map_or_else(|| "unknown".to_owned(), |c| c.to_string())
                    ),
                );
            }
        }
    }

    /// Separation (Т64, 6.2.4.4-2): первый на имя — представитель, каждый следующий
    /// сравнивается с ним раз (косвенный объект обходится раз).
    fn separation(&mut self, cx: &mut Ctx<'_>, items: &[Object], at: &At<'_>) {
        let Some(rule) = self.tails.same else {
            return;
        };
        let (Some(name), Some(alternate), Some(tint)) = (
            items.get(1).and_then(Object::as_name),
            items.get(2),
            items.get(3),
        ) else {
            return;
        };
        let Some((first_alternate, first_tint)) = self.separations.get(name).cloned() else {
            self.separations
                .insert(name.to_vec(), (alternate.clone(), tint.clone()));
            return;
        };
        self.counts.compares += 1;
        let same = match self.equal(cx, &first_alternate, alternate, 0) {
            Some(true) => self.equal(cx, &first_tint, tint, 0),
            other => other,
        };
        if same == Some(false) {
            Self::fail(
                cx,
                Some(rule),
                at.place(),
                format!(
                    "Separation /{}: alternate or tintTransform not as in the first",
                    String::from_utf8_lossy(name)
                ),
            );
        }
    }

    /// Равенство по значению (Т64): ссылки сняты, прямота не важна; потоки — словарь без
    /// `/Length`, `/Filter`, `/DecodeParms`, `/DL` и распакованные данные (с теми же
    /// фильтрами и равными сырыми байтами — без распаковки). `None` — не решено.
    fn equal(&mut self, cx: &mut Ctx<'_>, a: &Object, b: &Object, depth: usize) -> Option<bool> {
        if !self.spend(cx, 1) {
            return None;
        }
        if depth > EQUAL_DEPTH {
            if let Some(rule) = self.tails.same {
                self.skipped.add(
                    rule,
                    || format!("objects compared by value nested deeper than {EQUAL_DEPTH}"),
                    Cause::File,
                );
            }
            return None;
        }
        if let (Object::Ref(x), Object::Ref(y)) = (a, b)
            && x == y
        {
            return Some(true);
        }
        let rules: Vec<&str> = self.tails.same.into_iter().collect();
        if matches!(a, Object::Ref(_)) || matches!(b, Object::Ref(_)) {
            let left = cx.read(a, &rules)?;
            let right = cx.read(b, &rules)?;
            return match (left.stream(), right.stream()) {
                (Some(x), Some(y)) => {
                    self.streams_equal(cx, (a.as_ref_id(), x), (b.as_ref_id(), y), depth)
                }
                (None, None) => match (left.object(), right.object()) {
                    (Some(x), Some(y)) => self.equal(cx, x, y, depth + 1),
                    _ => Some(false),
                },
                _ => Some(false),
            };
        }
        match (a, b) {
            (Object::Array(x), Object::Array(y)) => {
                if x.len() != y.len() {
                    return Some(false);
                }
                for (x, y) in x.iter().zip(y) {
                    if self.equal(cx, x, y, depth + 1)? {
                        continue;
                    }
                    return Some(false);
                }
                Some(true)
            }
            (Object::Dict(x), Object::Dict(y)) => self.dicts_equal(cx, x, y, &[], depth),
            (x, y) => Some(x == y),
        }
    }

    fn dicts_equal(
        &mut self,
        cx: &mut Ctx<'_>,
        x: &Dict,
        y: &Dict,
        skip: &[&[u8]],
        depth: usize,
    ) -> Option<bool> {
        let keys = |dict: &Dict| -> Vec<Vec<u8>> {
            dict.iter()
                .map(|(key, _)| key.as_bytes().to_vec())
                .filter(|key| !skip.contains(&key.as_slice()))
                .collect()
        };
        let (left, right) = (keys(x), keys(y));
        if left.len() != right.len() {
            return Some(false);
        }
        for key in left {
            let (Some(a), Some(b)) = (x.get(&key), y.get(&key)) else {
                return Some(false);
            };
            if !self.equal(cx, a, b, depth + 1)? {
                return Some(false);
            }
        }
        Some(true)
    }

    fn streams_equal(
        &mut self,
        cx: &mut Ctx<'_>,
        (a, x): (Option<ObjId>, &Stream),
        (b, y): (Option<ObjId>, &Stream),
        depth: usize,
    ) -> Option<bool> {
        const SKIP: [&[u8]; 4] = [b"Length", b"Filter", b"DecodeParms", b"DL"];
        if !self.dicts_equal(cx, &x.dict, &y.dict, &SKIP, depth)? {
            return Some(false);
        }
        if x.dict.get(b"Filter") == y.dict.get(b"Filter")
            && x.dict.get(b"DecodeParms") == y.dict.get(b"DecodeParms")
            && raw(x) == raw(y)
        {
            return Some(true);
        }
        let rule = self.tails.same?;
        let mut data = Vec::with_capacity(2);
        for (id, stream) in [(a, x), (b, y)] {
            let id = id.unwrap_or(ObjId::new(0, 0));
            let cap = cx.work.left();
            match cx.unpack(id, stream, cap) {
                Ok(bytes) => data.push(bytes),
                Err(stop) => {
                    self.skipped.add(rule, || stop.reason.clone(), stop.cause);
                    return None;
                }
            }
        }
        Some(data.first() == data.get(1))
    }

    /// DeviceN и NChannel (Т64): число красок (6.1.13-9), плашки в `/Colorants`
    /// (6.2.4.4-1); вложенные — запасное, `/Colorants`, `/Process /ColorSpace`.
    fn device_n(&mut self, cx: &mut Ctx<'_>, items: &[Object], at: &At<'_>) -> u8 {
        let rules = self.rules;
        let names_got = items.get(1).and_then(|names| cx.read(names, rules));
        let names: &[Object] = names_got.as_ref().and_then(Got::array).unwrap_or_default();
        if names.len() > self.tails.ink_limit {
            Self::fail(
                cx,
                Some(self.tails.inks),
                at.place(),
                format!(
                    "DeviceN: {} colourants, more than {}",
                    names.len(),
                    self.tails.ink_limit
                ),
            );
        }
        let mut mask = items
            .get(2)
            .map_or(0, |alternate| self.space(cx, alternate, at));
        let attrs_got = items.get(4).and_then(|attrs| cx.read(attrs, rules));
        let attrs = attrs_got.as_ref().and_then(Got::dict);
        let nchannel = attrs
            .and_then(|attrs| attrs.get(b"Subtype"))
            .and_then(Object::as_name)
            == Some(b"NChannel".as_slice());
        let colorants_got = attrs.and_then(|attrs| cx.value(attrs, b"Colorants", rules));
        let colorants = colorants_got.as_ref().and_then(Got::dict);
        let process_got = attrs.and_then(|attrs| cx.value(attrs, b"Process", rules));
        let process = process_got.as_ref().and_then(Got::dict);
        let components_got = process.and_then(|process| cx.value(process, b"Components", rules));
        let components: &[Object] = components_got
            .as_ref()
            .and_then(Got::array)
            .unwrap_or_default();
        if let Some(rule) = self.tails.colorants {
            let mut missing: Option<&[u8]> = None;
            for name in names {
                if !self.spend(cx, 1) {
                    return mask;
                }
                let Some(name) = name.as_name() else {
                    continue;
                };
                let process_name = if nchannel {
                    components.iter().any(|item| item.as_name() == Some(name))
                } else {
                    PROCESS.contains(&name)
                };
                if name == b"None"
                    || process_name
                    || colorants.is_some_and(|colorants| colorants.contains_key(name))
                {
                    continue;
                }
                missing.get_or_insert(name);
            }
            if let Some(name) = missing {
                Self::fail(
                    cx,
                    Some(rule),
                    at.place(),
                    format!(
                        "DeviceN spot colourant /{} is not in /Colorants",
                        String::from_utf8_lossy(name)
                    ),
                );
            }
        }
        if let Some(space) = process.and_then(|process| process.get(b"ColorSpace")) {
            mask |= self.space(cx, space, at);
        }
        if let Some(colorants) = colorants {
            for (_, value) in colorants.iter() {
                if !self.spend(cx, 1) {
                    break;
                }
                mask |= self.space(cx, value, at);
            }
        }
        mask
    }

    /// Изображение (Т63: маска-трафарет не употребляет цвет; `/SMask` и `/Mask` не
    /// обходятся): `/ColorSpace` и данные JPX (Т65).
    fn image(&mut self, cx: &mut Ctx<'_>, stream: &Stream, id: Option<ObjId>, at: &At<'_>) -> u8 {
        let dict = &stream.dict;
        let stencil = cx
            .value(dict, b"ImageMask", self.rules)
            .is_some_and(|mask| matches!(mask.object(), Some(Object::Bool(true))));
        if stencil {
            return 0;
        }
        let mut mask = 0;
        let space = dict
            .get(b"ColorSpace")
            .filter(|space| !matches!(space, Object::Null));
        if let Some(space) = space {
            mask = self.space(cx, space, at);
        }
        if last_filter(dict) == Some(b"JPXDecode".as_slice()) {
            mask |= self.jpx(cx, stream, id, space.is_some(), at);
        }
        mask
    }

    /// Шейдинг: `/ColorSpace`.
    fn shading(&mut self, cx: &mut Ctx<'_>, dict: &Dict, at: &At<'_>) -> u8 {
        dict.get(b"ColorSpace")
            .map_or(0, |space| self.space(cx, space, at))
    }

    /// Употреблённый объект набора: маска семейств Device внутри (раз на косвенный).
    fn used(&mut self, cx: &mut Ctx<'_>, category: &Category, key: &Key, used: &Used) -> u8 {
        let at = At {
            key,
            page: used.page,
        };
        let id = used.value.id();
        if let Some(id) = id
            && let Some(mask) = self.masks.get(&id)
        {
            return *mask;
        }
        let mask = match category {
            Category::ColorSpace => match id {
                Some(id) => return self.space(cx, &Object::Ref(id), &at),
                None => match used.value.object() {
                    Some(object) => self.space(cx, object, &at),
                    None => 0,
                },
            },
            Category::Shading => match used.value.dict() {
                Some(dict) => self.shading(cx, dict, &at),
                None => 0,
            },
            Category::XObject => match used.value.stream() {
                Some(stream)
                    if stream.dict.get(b"Subtype").and_then(Object::as_name)
                        == Some(b"Image".as_slice()) =>
                {
                    self.image(cx, stream, id, &at)
                }
                _ => 0,
            },
            Category::Pattern => self.pattern(cx, used, &at),
            _ => return 0,
        };
        if let Some(id) = id {
            self.masks.insert(id, mask);
            self.counts.masks += 1;
        }
        mask
    }

    /// Узор-шейдинг (`/PatternType 2`): `/ColorSpace` его шейдинга; ячейка узора — поток
    /// перечня, её цвет судит лексика.
    fn pattern(&mut self, cx: &mut Ctx<'_>, used: &Used, at: &At<'_>) -> u8 {
        let Some(dict) = used.value.dict() else {
            return 0;
        };
        let rules = self.rules;
        let kind = cx
            .value(dict, b"PatternType", rules)
            .and_then(|kind| kind.int());
        if kind != Some(2) {
            return 0;
        }
        let Some(shading) = cx.value(dict, b"Shading", rules) else {
            return 0;
        };
        match shading.any_dict() {
            Some(shading) => {
                let shading = shading.clone();
                self.shading(cx, &shading, at)
            }
            None => 0,
        }
    }

    /// JPX (Т65): коробки без разжатия; маска — EnumCS 12 без `/ColorSpace` (DeviceCMYK).
    fn jpx(
        &mut self,
        cx: &mut Ctx<'_>,
        stream: &Stream,
        id: Option<ObjId>,
        has_space: bool,
        at: &At<'_>,
    ) -> u8 {
        let data = match jpx_data(cx, stream, id) {
            Ok(data) => data,
            Err(stop) => {
                for rule in self.tails.jpx.iter().flatten() {
                    self.skipped.add(rule, || stop.reason.clone(), stop.cause);
                }
                return 0;
            }
        };
        let mut info = Jpx::default();
        if data.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
            info.siz(&data);
        } else if !self.boxes(cx, &data, &mut info, 0) {
            return 0;
        }
        let chosen = info.chosen();
        if let Some(colr) = chosen
            && colr.meth != 1
            && let Some(profile) = colr.profile.as_deref()
        {
            let header = profile.get(..profile.len().min(HEADER)).unwrap_or_default();
            let place = at.place();
            self.judge_profile(cx, header, None, place);
        }
        if let Some([channels, approx, meth, jab, depth]) = self.tails.jpx {
            let place = at.place();
            let colour = info.colour_channels();
            if colour.is_some_and(|count| !matches!(count, 1 | 3 | 4)) {
                cx.fail(
                    channels,
                    place.clone(),
                    format!("JPX: colour channels {}", colour.unwrap_or_default()),
                );
            }
            if info.colrs.len() > 1
                && info.colrs.iter().filter(|colr| colr.approx == 1).count() != 1
            {
                cx.fail(
                    approx,
                    place.clone(),
                    format!(
                        "JPX: colour specifications {}, APPROX 1 not in just one",
                        info.colrs.len()
                    ),
                );
            }
            if let Some(colr) = chosen
                && !matches!(colr.meth, 1..=3)
            {
                cx.fail(meth, place.clone(), format!("JPX: METH {}", colr.meth));
            }
            if info
                .colrs
                .iter()
                .any(|colr| colr.meth == 1 && colr.enum_cs == Some(19))
            {
                cx.fail(jab, place.clone(), "JPX: EnumCS 19 (CIEJab)");
            }
            if let Some(first) = info.depths.first()
                && (info.depths.iter().any(|value| value != first) || !(1..=38).contains(first))
            {
                cx.fail(
                    depth,
                    place,
                    format!("JPX: channel depths {:?}", info.depths),
                );
            }
        }
        match chosen {
            Some(colr) if !has_space && colr.meth == 1 && colr.enum_cs == Some(12) => {
                Family::Cmyk.bit()
            }
            _ => 0,
        }
    }

    /// Коробки JP2 (`depth` — вложенность суперкоробки `jp2h`). `false` — бюджет кончился.
    fn boxes(&mut self, cx: &mut Ctx<'_>, data: &[u8], info: &mut Jpx, depth: usize) -> bool {
        let mut pos = 0usize;
        while data.len().saturating_sub(pos) >= 8 {
            if !self.spend(cx, 1) {
                return false;
            }
            let length = be32(data, pos).unwrap_or_default();
            let kind = data.get(pos + 4..pos + 8).unwrap_or_default();
            let (head, total) = match length {
                0 => (8usize, data.len() - pos),
                1 => {
                    let Some(bytes) = data.get(pos + 8..pos + 16) else {
                        return true;
                    };
                    let mut long = [0u8; 8];
                    long.copy_from_slice(bytes);
                    (
                        16,
                        usize::try_from(u64::from_be_bytes(long)).unwrap_or(usize::MAX),
                    )
                }
                n => (8, n as usize),
            };
            if total < head {
                return true;
            }
            let end = pos.saturating_add(total).min(data.len());
            let body = data.get(pos + head..end).unwrap_or_default();
            match kind {
                b"jp2h" if depth == 0 => {
                    if !self.boxes(cx, body, info, depth + 1) {
                        return false;
                    }
                }
                b"ihdr" => info.ihdr(body),
                b"colr" => info.colr(body),
                b"bpcc" => info.bpcc = Some(body.iter().map(|value| (value & 0x7F) + 1).collect()),
                b"cdef" => info.cdef(body),
                b"jp2c" if depth == 0 && info.channels.is_none() => info.siz(body),
                _ => {}
            }
            if end >= data.len() {
                break;
            }
            pos = end;
        }
        info.finish();
        true
    }
}

/// Спецификация цвета `colr`.
#[derive(Clone, Debug, Default)]
struct Colr {
    meth: u8,
    approx: u8,
    enum_cs: Option<u32>,
    profile: Option<Vec<u8>>,
}

/// Сведения JPX (Т65).
#[derive(Debug, Default)]
struct Jpx {
    /// NC `ihdr` или `Csiz` маркера `SIZ`.
    channels: Option<u16>,
    /// Поле BPC `ihdr` (255 — глубины в `bpcc`).
    bpc: Option<u8>,
    bpcc: Option<Vec<u8>>,
    /// Типы каналов `cdef` (0 — цвет).
    cdef: Option<Vec<u16>>,
    colrs: Vec<Colr>,
    /// Глубины каналов.
    depths: Vec<u8>,
}

impl Jpx {
    fn ihdr(&mut self, body: &[u8]) {
        if body.len() >= 11 {
            self.channels = be16(body, 8);
            self.bpc = body.get(10).copied();
        }
    }

    fn colr(&mut self, body: &[u8]) {
        let (Some(&meth), Some(&approx)) = (body.first(), body.get(2)) else {
            return;
        };
        let mut colr = Colr {
            meth,
            approx,
            ..Colr::default()
        };
        if meth == 1 {
            colr.enum_cs = body.get(3..7).and_then(|bytes| be32(bytes, 0));
        } else if matches!(meth, 2 | 3) {
            colr.profile = body
                .get(3..)
                .map(|bytes| bytes.iter().take(HEADER).copied().collect());
        }
        self.colrs.push(colr);
    }

    fn cdef(&mut self, body: &[u8]) {
        let Some(count) = body.get(0..2).and_then(|bytes| be16(bytes, 0)) else {
            return;
        };
        let types = body
            .get(2..)
            .unwrap_or_default()
            .chunks(6)
            .take(usize::from(count))
            .filter_map(|entry| be16(entry, 2))
            .collect();
        self.cdef = Some(types);
    }

    /// Маркер `SIZ` кодового потока: число каналов и их глубины.
    fn siz(&mut self, data: &[u8]) {
        if !data.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
            return;
        }
        let Some(count) = data.get(40..42).and_then(|bytes| be16(bytes, 0)) else {
            return;
        };
        self.channels = Some(count);
        self.depths = data
            .get(42..)
            .unwrap_or_default()
            .chunks(3)
            .take(usize::from(count))
            .filter_map(|component| component.first().map(|ssiz| (ssiz & 0x7F) + 1))
            .collect();
        self.bpc = None;
    }

    /// Глубины из `ihdr` и `bpcc`.
    fn finish(&mut self) {
        match (self.bpc, &self.bpcc) {
            (Some(255), Some(bpcc)) => self.depths = bpcc.clone(),
            (Some(bpc), _) if bpc != 255 => {
                let count = usize::from(self.channels.unwrap_or(1)).min(16_384);
                self.depths = vec![(bpc & 0x7F) + 1; count.max(1)];
            }
            _ => {}
        }
    }

    /// Спецификация цвета, которой пользуются: при нескольких — с APPROX 1, иначе первая.
    fn chosen(&self) -> Option<&Colr> {
        if self.colrs.len() > 1
            && let Some(colr) = self.colrs.iter().find(|colr| colr.approx == 1)
        {
            return Some(colr);
        }
        self.colrs.first()
    }

    /// Каналов цвета: NC без альф по `cdef` (Т65).
    fn colour_channels(&self) -> Option<usize> {
        let channels = usize::from(self.channels?);
        Some(match &self.cdef {
            Some(types) => types.iter().filter(|kind| **kind == 0).count(),
            None => channels,
        })
    }
}

/// Каналов пространства данных профиля (ICC.1:2010, табл. 19).
pub(super) fn channels(space: &[u8]) -> Option<i64> {
    match space {
        b"XYZ " | b"Lab " | b"Luv " | b"YCbr" | b"Yxy " | b"RGB " | b"HSV " | b"HLS " | b"CMY " => {
            Some(3)
        }
        b"GRAY" => Some(1),
        b"CMYK" => Some(4),
        [digit, b'C', b'L', b'R'] => match digit {
            b'2'..=b'9' => Some(i64::from(digit - b'0')),
            b'A'..=b'F' => Some(i64::from(digit - b'A') + 10),
            _ => None,
        },
        _ => None,
    }
}

/// Сырые байты потока.
fn raw(stream: &Stream) -> &[u8] {
    let range = stream.data.range();
    stream.data.bytes().get(range).unwrap_or_default()
}

/// Последний фильтр потока.
fn last_filter(dict: &Dict) -> Option<&[u8]> {
    match dict.get(b"Filter")? {
        Object::Array(items) => items.last().and_then(Object::as_name),
        filter => filter.as_name(),
    }
}

/// Первые 128 байт профиля: без фильтра — байты файла; с фильтром — свой вызов
/// распаковки с бюджетом [`ICC_BUDGET`], `Limit` после 128 байт — успех.
fn icc_header(cx: &mut Ctx<'_>, id: ObjId, stream: &Stream) -> Result<Vec<u8>, Stop> {
    if !stream.dict.contains_key(b"Filter") {
        let bytes = raw(stream);
        return Ok(bytes.iter().take(HEADER).copied().collect());
    }
    let mut header = Vec::new();
    let doc = cx.doc;
    let decoded = doc.decode(stream, ICC_BUDGET, &mut cx.work, |chunk| {
        if header.len() < HEADER {
            header.extend_from_slice(chunk);
        }
    });
    let place = format!("ICC profile {} {}", id.num, id.r#gen);
    match decoded {
        Ok(decoded) if decoded.image.is_some() => Err(Stop {
            reason: format!("{place}: image filter"),
            cause: Cause::File,
        }),
        Ok(_) => {
            header.truncate(HEADER);
            Ok(header)
        }
        Err(error) if error.kind == ErrorKind::Limit && header.len() >= HEADER => {
            header.truncate(HEADER);
            Ok(header)
        }
        Err(error) if error.kind == ErrorKind::Limit => Err(Stop {
            reason: format!(
                "{place}: over the decompression budget ({})",
                error.kind.code()
            ),
            cause: Cause::Engine,
        }),
        Err(error) => Err(Stop {
            reason: format!("{place}: cannot be decompressed ({})", error.kind.code()),
            cause: Cause::File,
        }),
    }
}

/// Данные JPX: поток до фильтра `JPXDecode` (без других фильтров — байты файла).
fn jpx_data(cx: &mut Ctx<'_>, stream: &Stream, id: Option<ObjId>) -> Result<Vec<u8>, Stop> {
    if matches!(stream.dict.get(b"Filter"), Some(Object::Name(_)))
        || matches!(stream.dict.get(b"Filter"), Some(Object::Array(items)) if items.len() == 1)
    {
        return Ok(raw(stream).to_vec());
    }
    let mut bytes = Vec::new();
    let doc = cx.doc;
    let budget = cx.work.left();
    let decoded = doc.decode(stream, budget, &mut cx.work, |chunk| {
        bytes.extend_from_slice(chunk);
    });
    let place = id.map_or_else(
        || "JPX image".to_owned(),
        |id| format!("image {} {}", id.num, id.r#gen),
    );
    match decoded {
        Ok(_) => Ok(bytes),
        Err(error) if error.kind == ErrorKind::Limit => Err(Stop {
            reason: format!(
                "{place}: over the decompression budget ({})",
                error.kind.code()
            ),
            cause: Cause::Engine,
        }),
        Err(error) => Err(Stop {
            reason: format!("{place}: cannot be decompressed ({})", error.kind.code()),
            cause: Cause::File,
        }),
    }
}

/// Намерение (Т62): разбор этапа объектов или тот же разбор без находок П1.
fn intent(cx: &mut Ctx<'_>) -> Intent {
    if let Some(intent) = &cx.intent {
        return intent.clone();
    }
    let catalog = cx.doc.catalog().clone();
    // `Silent` — без размера: `Box::leak` не выделяет память.
    let silent: &'static mut Silent = Box::leak(Box::new(Silent));
    let saved = std::mem::replace(&mut cx.out, silent);
    super::objects::intents(cx, &catalog);
    cx.out = saved;
    cx.intent.clone().unwrap_or(Intent::Absent)
}

/// Разрешён ли Device-цвет семейства при намерении (Т62): `Err` — профиль не читается.
fn allowed(intent: &Intent, family: Family) -> Result<bool, (String, Cause)> {
    match intent {
        Intent::Absent => Ok(false),
        Intent::Model(space) => Ok(match family {
            Family::Gray => true,
            Family::Rgb => space == b"RGB ",
            Family::Cmyk => space == b"CMYK",
        }),
        Intent::Unreadable(reason, cause) => match family {
            Family::Gray => Ok(true),
            _ => Err((reason.clone(), *cause)),
        },
    }
}

/// Место потока `target` (первое место — `span`).
fn stream_place(
    cx: &Ctx<'_>,
    pass: &Pass,
    target: Target,
    span: Option<ifpdf_content::Span>,
) -> Place {
    let page = match (pass.streams.get(&target), target) {
        (Some(listed), _) => listed.page,
        (None, Target::Contents(page)) => page,
        (None, Target::Object(_)) => 0,
    };
    match span {
        Some(span) => {
            let bases = pass
                .lexis
                .get(&target)
                .map(|lexis| lexis.bases.as_slice())
                .unwrap_or_default();
            place(cx.doc, target, page, bases, span)
        }
        None => {
            let object = match target {
                Target::Contents(number) => cx
                    .doc
                    .page(number)
                    .and_then(Result::ok)
                    .and_then(|page| page.id()),
                Target::Object(id) => Some(id),
            };
            Place {
                page: u32::try_from(page).ok(),
                object,
                span: None,
                key: None,
            }
        }
    }
}

/// Правила П3а-2 по итогу прохода `pass`.
pub(crate) fn run(cx: &mut Ctx<'_>, pass: &Pass) -> Counts {
    let number = cx.number;
    let rules = color_rules(number);
    if !rules
        .iter()
        .any(|tail| cx.id(tail).is_some_and(|id| cx.out.wants(id)))
    {
        return Counts::default();
    }
    let mut judge = Judge {
        tails: tails(number),
        rules,
        skipped: Skipped::default(),
        out: false,
        masks: BTreeMap::new(),
        path: BTreeSet::new(),
        depth: 0,
        profiles: BTreeSet::new(),
        separations: BTreeMap::new(),
        defaults: BTreeSet::new(),
        counts: Counts::default(),
    };
    refusals(&mut judge, pass);
    let intent = intent(cx);
    for ((category, key), used) in &pass.used {
        if judge.out {
            break;
        }
        if !matches!(
            category,
            Category::ColorSpace | Category::Shading | Category::XObject | Category::Pattern
        ) {
            continue;
        }
        let mask = judge.used(cx, category, key, used);
        let Some(spread) = pass.colors.spread.get(&(*category, key.clone())) else {
            continue;
        };
        covering(cx, &mut judge, pass, spread, mask, used.page);
        for family in Family::ALL {
            if mask & spread.mask & family.bit() == 0 {
                continue;
            }
            let rule = judge.tails.device(family);
            match allowed(&intent, family) {
                Ok(true) => continue,
                Err((reason, cause)) => {
                    judge.skipped.add(rule, || reason, cause);
                    continue;
                }
                Ok(false) => {}
            }
            let Some(target) = *spread.first.get(family) else {
                continue;
            };
            let mut place = stream_place(cx, pass, target, None);
            place.key = Some(match key {
                Key::Object(id) => format!("{} {} R", id.num, id.r#gen),
                Key::Direct(holder, name) => format!(
                    "{} {} R /{}",
                    holder.num,
                    holder.r#gen,
                    String::from_utf8_lossy(name)
                ),
            });
            cx.fail(
                rule,
                place,
                format!(
                    "{} inside a used object, stream {} without an independent /Default*",
                    family_name(family),
                    describe(target)
                ),
            );
        }
    }
    if !judge.out {
        streams(cx, &mut judge, &intent, pass);
        pages(cx, &judge, &intent, pass);
    }
    let Judge {
        skipped, counts, ..
    } = judge;
    skipped.emit(cx);
    counts
}

/// Записи `/Default*`, подменившие Device-пространства внутри объекта с маской `mask`
/// в потоках с независимым `/Default*` (8.6.5.6, Т61): употреблены — судятся как
/// пространства (профиль ICC, плашки), каждая запись раз.
fn covering(
    cx: &mut Ctx<'_>,
    judge: &mut Judge,
    pass: &Pass,
    spread: &Spread,
    mask: u8,
    page: usize,
) {
    for resources in &spread.covered {
        let Some(defaults) = pass.colors.defaults.get(resources) else {
            continue;
        };
        for family in Family::ALL {
            if judge.out {
                return;
            }
            if mask & defaults.independent & family.bit() == 0 {
                continue;
            }
            let Some((key, value)) = defaults.entries.get(family) else {
                continue;
            };
            if !judge.defaults.insert(key.clone()) {
                continue;
            }
            let used = Used {
                value: value.clone(),
                page,
            };
            judge.used(cx, &Category::ColorSpace, key, &used);
        }
    }
}

/// Отказы прохода: перепись страницы, остановка лексики потока, отказ разрешения имён
/// Т53 — все правила П3а-2 «не проверено» (находки до остановки остаются).
fn refusals(judge: &mut Judge, pass: &Pass) {
    let rules = judge.rules;
    for (page, reason, cause) in &pass.cut {
        for rule in rules {
            judge
                .skipped
                .add(rule, || format!("{reason} (page {page})"), *cause);
        }
    }
    for (target, lexis) in &pass.lexis {
        let stop = match &lexis.halt {
            None => lexis
                .unresolved
                .as_ref()
                .map(|stop| (stop.reason.clone(), stop.cause)),
            Some(Halt::Unpack(stop) | Halt::Failed(stop)) => {
                Some((stop.reason.clone(), stop.cause))
            }
            Some(Halt::Budget) => Some((
                "lexis of content streams: over the step cap".to_owned(),
                Cause::Engine,
            )),
            Some(Halt::Broken) => Some((
                format!(
                    "content stream {}: truncated token or operand",
                    describe(*target)
                ),
                Cause::File,
            )),
        };
        if let Some((reason, cause)) = stop {
            for rule in rules {
                judge.skipped.add(rule, || reason.clone(), cause);
            }
        }
    }
}

/// Device-цвет потоков (Т60 (а), (б), Т61, Т62) и OPM (6.2.4.2-2): одна находка на
/// (правило, поток) — первое место и число мест.
fn streams(cx: &mut Ctx<'_>, judge: &mut Judge, intent: &Intent, pass: &Pass) {
    for (target, families) in &pass.colors.device {
        for family in Family::ALL {
            let hit = families.get(family);
            if hit.count == 0 {
                continue;
            }
            let rule = judge.tails.device(family);
            match allowed(intent, family) {
                Ok(true) => continue,
                Err((reason, cause)) => {
                    judge.skipped.add(rule, || reason, cause);
                    continue;
                }
                Ok(false) => {}
            }
            let place = stream_place(cx, pass, *target, hit.first);
            cx.fail(
                rule,
                place,
                format!(
                    "{} without an independent /Default* and a suitable PDF/A OutputIntent; places: {}",
                    family_name(family),
                    hit.count
                ),
            );
        }
    }
    if let Some(rule) = judge.tails.opm {
        for (target, hit) in &pass.colors.opm {
            let place = stream_place(cx, pass, *target, hit.first);
            cx.fail(
                rule,
                place,
                format!(
                    "OPM 1 with overprint and painting of ICCBased CMYK; places: {}",
                    hit.count
                ),
            );
        }
    }
}

/// 6.2.10-2 (Т66): страница с прозрачностью без PDF/A OutputIntent — `/Group` с `/CS`.
fn pages(cx: &mut Ctx<'_>, judge: &Judge, intent: &Intent, pass: &Pass) {
    let Some(rule) = judge.tails.group else {
        return;
    };
    if *intent != Intent::Absent {
        return;
    }
    for page in &pass.colors.transparent {
        let id = cx
            .doc
            .page(*page)
            .and_then(Result::ok)
            .and_then(|page| page.id());
        let Some(id) = id else {
            continue;
        };
        let rules = [rule];
        let Some(got) = cx.load(id, &rules) else {
            continue;
        };
        let Some(dict) = got.dict() else {
            continue;
        };
        let has_space = cx
            .value(dict, b"Group", &rules)
            .and_then(|group| group.dict().cloned())
            .is_some_and(|group| cx.value(&group, b"CS", &rules).is_some());
        if !has_space {
            cx.fail(
                rule,
                Place {
                    page: u32::try_from(*page).ok(),
                    object: Some(id),
                    span: None,
                    key: None,
                },
                "page with transparency, no PDF/A OutputIntent and no /CS of the group",
            );
        }
    }
}
