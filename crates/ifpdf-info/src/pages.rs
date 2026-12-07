//! Страницы и списки документа (бриф S1-9, Р3–Р8, Р11–Р13): запись страницы, перепись,
//! группы страниц, предел вызова.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Feature, First, Interpreter, Outcome, Src};
use ifpdf_model::{BoxKind, Document, Error, ErrorKind, Name, ObjId, Object, Page, Value};
use sha2::{Digest, Sha256};

use crate::data::{
    AnnotationCount, BoxName, Boxes, ColorSpaceData, Context, DeclaredBoxes, DefSource, FontData,
    ImageData, InkData, InkDefData, InkKind, PageData, PageError, Pages, Role,
};
use crate::notes::Notes;
use crate::read::{Reader, VALUE};
use crate::sink::{Census, Facts, FontKey, ImageFields};
use crate::{Equivalent, Limits, Work, text};

/// Код предела вызова.
pub const LIMIT: &str = "info.limit";

/// Признаки прозрачности страницы (Р7); группа страницы сама не в счёт.
const TRANSPARENCY: [Feature; 8] = [
    Feature::FormGroup,
    Feature::SoftMaskLuminosity,
    Feature::SoftMaskAlpha,
    Feature::ImageSoftMask,
    Feature::ImageSmaskInMask,
    Feature::ConstantAlpha,
    Feature::BlendMode,
    Feature::AnnotationOpacity,
];

/// Добавить страницу к группе: страницы идут по возрастанию.
pub fn push(pages: &mut Pages, number: u32) {
    match pages.last_mut() {
        Some([_, last]) if *last == number => {}
        Some([_, last]) if last.checked_add(1) == Some(number) => *last = number,
        _ => pages.push([number, number]),
    }
}

#[derive(Default)]
struct InkAcc {
    plates: Option<Pages>,
    painted: Option<Pages>,
    dropped: Option<Pages>,
    /// Определения по порядку первой регистрации: ключ значения и запись.
    definitions: Vec<(Key, InkDefData)>,
    /// Ключ значения → номер в `definitions` (ревью диффа S1-43 посадки 1, М2a: без
    /// прохода по списку на каждую страницу).
    positions: BTreeMap<Key, usize>,
}

/// Ключ определения по значению: SHA-256 канонической записи.
type Key = [u8; 32];

/// Определение краски первой регистрации на странице (бриф S1-43, Р2): ключ по значению
/// и запись без страниц.
pub type Def = (Key, InkDefData);

fn mark(pages: &mut Option<Pages>, number: u32) {
    push(pages.get_or_insert_with(Vec::new), number);
}

struct ImageAcc {
    roles: BTreeSet<Role>,
    fields: ImageFields,
    as_image: bool,
    contexts: BTreeSet<Context>,
    pages: Pages,
}

/// Списки документа и записи страниц.
#[derive(Default)]
pub struct Book {
    pages: Vec<PageData>,
    /// `Debug` записи страницы без номеров → её место в `pages`: `Debug` чисел — та же
    /// кратчайшая обратимая запись, что пишет `serde_json`.
    index: BTreeMap<String, usize>,
    inks: BTreeMap<(InkKind, Vec<u8>), InkAcc>,
    /// Плашки по первой регистрации документа: страница за страницей (Р2 S1-43).
    registered: Vec<Vec<u8>>,
    registered_set: BTreeSet<Vec<u8>>,
    spaces: BTreeMap<(&'static str, u32), (BTreeSet<Context>, Pages)>,
    fonts: BTreeMap<FontKey, (BTreeSet<Context>, Pages)>,
    images: BTreeMap<ObjId, ImageAcc>,
}

/// Списки документа по порядку Р13.
pub struct Lists {
    pub pages: Vec<PageData>,
    /// Номера страниц с `error`: их сведений нет в списках.
    pub unread: Pages,
    pub inks: Vec<InkData>,
    pub color_spaces: Vec<ColorSpaceData>,
    pub fonts: Vec<FontData>,
    pub images: Vec<ImageData>,
}

impl Book {
    fn page(&mut self, number: u32, data: PageData) {
        let key = format!("{data:?}");
        match self.index.get(&key) {
            Some(&at) => {
                if let Some(found) = self.pages.get_mut(at) {
                    push(&mut found.numbers, number);
                }
            }
            None => {
                self.index.insert(key, self.pages.len());
                let mut data = data;
                data.numbers = vec![[number, number]];
                self.pages.push(data);
            }
        }
    }

    /// Сведения прочитанной страницы — в списки документа; `defs` — определения первых
    /// регистраций по порядку `outcome.inks.spots`.
    fn facts(&mut self, number: u32, outcome: &Outcome, facts: Facts, defs: Vec<Option<Def>>) {
        let mut defs = defs.into_iter();
        for name in &outcome.inks.spots {
            let bytes = name.as_bytes().to_vec();
            if self.registered_set.insert(bytes.clone()) {
                self.registered.push(bytes.clone());
            }
            let acc = self.inks.entry((InkKind::Spot, bytes)).or_default();
            mark(&mut acc.plates, number);
            if let Some(Some((key, data))) = defs.next() {
                match acc
                    .positions
                    .get(&key)
                    .and_then(|&index| acc.definitions.get_mut(index))
                {
                    Some((_, known)) => push(&mut known.pages, number),
                    None => {
                        let mut data = data;
                        data.pages = vec![[number, number]];
                        acc.positions.insert(key, acc.definitions.len());
                        acc.definitions.push((key, data));
                    }
                }
            }
        }
        if outcome.inks.all {
            let acc = self
                .inks
                .entry((InkKind::All, b"All".to_vec()))
                .or_default();
            mark(&mut acc.plates, number);
        }
        for name in &outcome.inks.dropped {
            let acc = self
                .inks
                .entry((InkKind::Spot, name.as_bytes().to_vec()))
                .or_default();
            mark(&mut acc.dropped, number);
        }
        for key in facts.painted {
            mark(&mut self.inks.entry(key).or_default().painted, number);
        }
        for (family, components, context) in facts.spaces {
            let entry = self.spaces.entry((family, components)).or_default();
            entry.0.insert(context);
            push(&mut entry.1, number);
        }
        for (key, contexts) in facts.fonts {
            let entry = self.fonts.entry(key).or_default();
            entry.0.extend(contexts);
            push(&mut entry.1, number);
        }
        for (id, image) in facts.images {
            let entry = self.images.entry(id).or_insert_with(|| ImageAcc {
                roles: BTreeSet::new(),
                fields: image.fields.clone(),
                as_image: image.as_image,
                contexts: BTreeSet::new(),
                pages: Vec::new(),
            });
            if image.as_image && !entry.as_image {
                entry.fields = image.fields;
                entry.as_image = true;
            }
            entry.roles.extend(image.roles);
            entry.contexts.extend(image.contexts);
            push(&mut entry.pages, number);
        }
    }

    pub fn finish(self, unread: Pages) -> Lists {
        let order = order(&self.registered, self.inks.keys());
        let inks = self
            .inks
            .into_iter()
            .map(|((kind, name), acc)| InkData {
                order: order
                    .get(&(kind, name.clone()))
                    .copied()
                    .unwrap_or(u32::MAX),
                name: text::name(&name),
                kind,
                plates: acc.plates,
                painted: acc.painted,
                dropped: acc.dropped,
                definitions: acc.definitions.into_iter().map(|(_, data)| data).collect(),
            })
            .collect();
        let color_spaces = self
            .spaces
            .into_iter()
            .map(|((family, components), (contexts, pages))| ColorSpaceData {
                family: family.to_string(),
                components,
                contexts: contexts.into_iter().collect(),
                pages,
            })
            .collect();
        let fonts = self
            .fonts
            .into_iter()
            .map(|(key, (contexts, pages))| FontData {
                object: key
                    .object
                    .map(|(num, generation)| format!("{num} {generation}")),
                name: key.name,
                subtype: key.subtype,
                descendant: key.descendant,
                cmap: key.cmap,
                program: key.program,
                embedded: key.embedded,
                subset: key.subset,
                substitute: key.substitute,
                contexts: contexts.into_iter().collect(),
                pages,
            })
            .collect();
        let images = self
            .images
            .into_iter()
            .map(|(id, acc)| ImageData {
                object: crate::read::object(id),
                roles: acc.roles.into_iter().collect(),
                width: acc.fields.width,
                height: acc.fields.height,
                bits: acc.fields.bits,
                space: acc.fields.space,
                image_mask: acc.fields.image_mask,
                contexts: acc.contexts.into_iter().collect(),
                pages: acc.pages,
            })
            .collect();
        Lists {
            pages: self.pages,
            unread,
            inks,
            color_spaces,
            fonts,
            images,
        }
    }
}

/// Порядок пластин документа (Р2 S1-43): `Cyan` 1, `Magenta` 2, `Yellow` 3, `Black` 4;
/// плашки по первой регистрации с 5; плашки без регистрации — по байтам имени; `All` —
/// последней.
fn order<'k>(
    registered: &[Vec<u8>],
    keys: impl Iterator<Item = &'k (InkKind, Vec<u8>)>,
) -> BTreeMap<(InkKind, Vec<u8>), u32> {
    let mut order = BTreeMap::new();
    for (name, number) in [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"]
        .into_iter()
        .zip(1u32..)
    {
        order.insert((InkKind::Process, name.to_vec()), number);
    }
    let mut next = 5u32;
    for name in registered {
        order.insert((InkKind::Spot, name.clone()), next);
        next = next.saturating_add(1);
    }
    let mut all = false;
    for key in keys {
        match key.0 {
            InkKind::Spot if !order.contains_key(key) => {
                order.insert(key.clone(), next);
                next = next.saturating_add(1);
            }
            InkKind::All => all = true,
            _ => {}
        }
    }
    if all {
        order.insert((InkKind::All, b"All".to_vec()), next);
    }
    order
}

/// Определения первых регистраций страницы по порядку `outcome.inks.spots` (Р2 S1-43).
fn definitions(
    doc: &Document,
    page: u32,
    outcome: &Outcome,
    facts: &Facts,
    hook: Option<Equivalent>,
    sigs: &mut Sigs,
) -> Vec<Option<Def>> {
    // Подписи баз по имени — один раз на страницу (ревью безопасности: множество по
    // подписи вместо попарного сравнения).
    let mut bases: BTreeMap<&Name, BTreeSet<Vec<u8>>> = BTreeMap::new();
    for (name, list) in &facts.bases {
        let set = list
            .iter()
            .filter_map(|base| separation_sig(doc, base, sigs))
            .collect();
        bases.insert(name, set);
    }
    outcome
        .inks
        .first
        .iter()
        .enumerate()
        .map(|(index, first)| {
            first
                .as_ref()
                .and_then(|first| definition(doc, first, (page, index), facts, &bases, hook, sigs))
        })
        .collect()
}

/// Подпись Separation по значению: запасное и функция.
fn separation_sig(doc: &Document, space: &ColorSpace, sigs: &mut Sigs) -> Option<Vec<u8>> {
    let ColorSpace::Separation {
        alternate, tint, ..
    } = space
    else {
        return None;
    };
    let mut out = sigs.space(doc, alternate);
    out.push(b' ');
    out.extend(sigs.src(doc, tint));
    Some(out)
}

/// Определение одной первой регистрации: источник, запасное, функция, эквивалент, ключ.
fn definition(
    doc: &Document,
    first: &First,
    at: (u32, usize),
    facts: &Facts,
    bases: &BTreeMap<&Name, BTreeSet<Vec<u8>>>,
    hook: Option<Equivalent>,
    sigs: &mut Sigs,
) -> Option<Def> {
    let (source, alternate, tint, names) = match &*first.space {
        ColorSpace::Separation {
            name,
            alternate,
            tint,
        } => {
            let address = Arc::as_ptr(&first.space) as usize;
            let set = facts.set.contains_key(&address)
                || bases.get(name).is_some_and(|set| {
                    separation_sig(doc, &first.space, sigs).is_some_and(|sig| set.contains(&sig))
                });
            let source = match set {
                true => DefSource::Separation,
                false => DefSource::Colorants,
            };
            (source, alternate, tint, 1)
        }
        ColorSpace::DeviceN {
            names,
            alternate,
            tint,
            ..
        } => (DefSource::Devicen, alternate, tint, names.len()),
        _ => return None,
    };
    // Значение определения: число компонент, компонента, запасное, функция; ключ записи —
    // ещё и вид источника.
    // Неизвестная часть подписи (предел глубины, бюджета, ошибка чтения) — эквивалент
    // не берётся из кеша и не кладётся в него (ревью диффа посадки 1, Ж3).
    sigs.unknown = false;
    sigs.direct = false;
    let mut hasher = Sha256::new();
    hasher.update(format!("{} {} ", names, first.component));
    hasher.update(sigs.space(doc, alternate));
    hasher.update(b" ");
    hasher.update(sigs.src(doc, tint));
    let value: Key = hasher.finalize().into();
    let certain = !sigs.unknown;
    let mut hasher = Sha256::new();
    hasher.update(match source {
        DefSource::Devicen => &b"devicen "[..],
        _ => b"separation ",
    });
    hasher.update(value);
    // Неизвестная часть подписи прямого значения (глубже предела, значение без объекта):
    // ключ — свой у регистрации (страница, номер), такие определения не сливаются
    // (повторное ревью правок, М2).
    if sigs.direct {
        hasher.update(format!(" ?{} {}", at.0, at.1));
    }
    let key: Key = hasher.finalize().into();
    let equivalent = hook
        .and_then(|hook| sigs.equivalent(doc, hook, &first.space, first.component, value, certain))
        .map(|values| values.map(|value| (value * 10_000.0).round() / 10_000.0));
    Some((
        key,
        InkDefData {
            source,
            alternate: alternate.family().to_string(),
            components: u32::try_from(alternate.components()).unwrap_or(u32::MAX),
            function: function_type(doc, tint),
            equivalent,
            pages: Vec::new(),
        },
    ))
}

/// `/FunctionType` функции оттенка: 0, 2, 3, 4; иначе `None`.
fn function_type(doc: &Document, tint: &Src) -> Option<u32> {
    let kind = match tint {
        Src::Inline(object) => object.as_dict()?.get(b"FunctionType")?.as_int()?,
        Src::Value(value) => {
            let value = match value.object() {
                Some(Object::Ref(id)) => doc.value(*id).ok()??,
                _ => value.clone(),
            };
            value.dict()?.get(b"FunctionType")?.as_int()?
        }
    };
    matches!(kind, 0 | 2 | 3 | 4).then_some(kind as u32)
}

/// Глубина канонической записи внутри значения и глубина вложенных ссылок (как `sig`
/// в `census.py`).
const SIG_DEPTH: usize = 12;

/// Общий бюджет распаковки потоков на все подписи вызова (бомба «много потоков»).
const SIG_DECODED: usize = 256 << 20;

/// Общий бюджет байтов канонической записи на все подписи вызова.
const SIG_BYTES: usize = 64 << 20;

/// Общий бюджет распаковки крючка эквивалента на весь сбор (ревью безопасности).
const EQUIVALENT_DECODED: usize = 256 << 20;

/// Подпись ссылки, замкнутой в цикл.
const SIG_CYCLE: &[u8] = b"@";

/// Подпись неизвестной части (сверх глубины или бюджета, ошибка чтения) у объекта `id`:
/// своя у каждого объекта, чтобы разные объекты не совпали (ревью диффа посадки 1, Ж3).
fn unknown_sig(id: ObjId) -> Vec<u8> {
    format!("?{} {}", id.num, id.r#gen).into_bytes()
}

/// Каноническая запись значений по значению (Р2 S1-43): словари — по ключам, потоки —
/// словарь без ключей кодирования и SHA-256 распакованных данных; ссылка — SHA-256
/// записи объекта (фиксированный размер: DAG ссылок не раздувает запись), записи
/// объектов — в кеше вызова. Распаковка и запись — в общих бюджетах вызова, сверх — `?`.
pub struct Sigs {
    /// Подпись объекта и признак неизвестной части в ней.
    objects: BTreeMap<ObjId, (Vec<u8>, bool)>,
    /// В подписи с последнего сброса есть неизвестная часть.
    pub(crate) unknown: bool,
    /// Неизвестная часть — в прямом значении, вне ссылок (у ссылки она своя у объекта):
    /// ключ определения — свой у регистрации (повторное ревью правок, М2).
    pub(crate) direct: bool,
    /// Предел подписей: бюджет записи или распаковки кончился, глубина больше
    /// `SIG_DEPTH` (заметка `info.limit`).
    pub(crate) limited: bool,
    /// Ссылок в работе (глубина вложенности ссылок).
    active: usize,
    /// Байтов записи всего.
    written: usize,
    work: ifpdf_model::filter::Work,
    /// Ответы крючка эквивалента по значению определения (компоненты, запасное, функция).
    equivalents: BTreeMap<Key, Option<[f64; 4]>>,
    /// Бюджет распаковки крючка на весь сбор.
    hook_work: ifpdf_model::filter::Work,
    /// Бюджет крючка кончился: эквиваленты дальше — `None`.
    pub(crate) hook_limited: bool,
}

impl Default for Sigs {
    fn default() -> Self {
        Self {
            objects: BTreeMap::new(),
            unknown: false,
            direct: false,
            limited: false,
            active: 0,
            written: 0,
            work: ifpdf_model::filter::Work::new(SIG_DECODED),
            equivalents: BTreeMap::new(),
            hook_work: ifpdf_model::filter::Work::new(EQUIVALENT_DECODED),
            hook_limited: false,
        }
    }
}

/// Подпись объекта по его записи: SHA-256, 32 байта.
fn digest(out: Vec<u8>) -> Vec<u8> {
    Sha256::digest(&out).to_vec()
}

impl Sigs {
    /// Эквивалент через крючок: один вызов на значение определения, общий бюджет; бюджет
    /// кончился — `None` без записи в кеш и отметка о пределе. Подпись значения с
    /// неизвестной частью (`certain` ложно) — мимо кеша.
    fn equivalent(
        &mut self,
        doc: &Document,
        hook: Equivalent,
        space: &ColorSpace,
        component: usize,
        key: Key,
        certain: bool,
    ) -> Option<[f64; 4]> {
        if certain && let Some(known) = self.equivalents.get(&key) {
            return *known;
        }
        if self.hook_work.left() == 0 {
            self.hook_limited = true;
            return None;
        }
        let found = hook(doc, space, component, &mut self.hook_work);
        if found.is_none() && self.hook_work.left() == 0 {
            self.hook_limited = true;
            return None;
        }
        if certain {
            self.equivalents.insert(key, found);
        }
        found
    }

    /// Запасное пространство: семейство, компоненты и значение файла.
    fn space(&mut self, doc: &Document, space: &ColorSpace) -> Vec<u8> {
        let mut out = format!("{} {} ", space.family(), space.components()).into_bytes();
        match space {
            ColorSpace::CalGray(src)
            | ColorSpace::CalRGB(src)
            | ColorSpace::CalCMYK(src)
            | ColorSpace::Lab(src) => out.extend(self.src(doc, src)),
            ColorSpace::IccBased { profile, .. } => out.extend(self.src(doc, profile)),
            _ => {}
        }
        out
    }

    fn src(&mut self, doc: &Document, src: &Src) -> Vec<u8> {
        match src {
            Src::Inline(object) => {
                let mut out = Vec::new();
                self.object(doc, object, 0, &mut out);
                out
            }
            Src::Value(value) => match value.id() {
                Some(id) => self.reference(doc, id),
                None => {
                    let mut out = Vec::new();
                    self.value(doc, value, 0, &mut out);
                    out
                }
            },
        }
    }

    fn reference(&mut self, doc: &Document, id: ObjId) -> Vec<u8> {
        if let Some((known, uncertain)) = self.objects.get(&id) {
            self.unknown |= *uncertain;
            return known.clone();
        }
        if self.active >= SIG_DEPTH || self.written > SIG_BYTES {
            self.limited = true;
            self.unknown = true;
            return unknown_sig(id);
        }
        // Метка на время записи: цикл ссылок даёт её, а не рекурсию без конца.
        self.objects.insert(id, (SIG_CYCLE.to_vec(), false));
        self.active += 1;
        let outer = std::mem::replace(&mut self.unknown, false);
        let mut out = Vec::new();
        match doc.value(id) {
            Ok(Some(value)) => self.value(doc, &value, 0, &mut out),
            Ok(None) => out.extend(b"null"),
            Err(_) => self.unknown = true,
        }
        self.active -= 1;
        // Неизвестная часть — подпись своя у объекта.
        let uncertain = self.unknown;
        if uncertain {
            out.extend(unknown_sig(id));
        }
        self.unknown = outer || uncertain;
        self.written = self.written.saturating_add(out.len());
        let sig = digest(out);
        self.objects.insert(id, (sig.clone(), uncertain));
        sig
    }

    fn value(&mut self, doc: &Document, value: &Value, depth: usize, out: &mut Vec<u8>) {
        if let Some(stream) = value.stream() {
            out.extend(b"stream");
            self.dict(doc, &stream.dict, depth, out);
            let mut hasher = Sha256::new();
            let budget = self.work.left();
            match doc.decode(stream, budget, &mut self.work, |chunk| hasher.update(chunk)) {
                Ok(decoded) => {
                    let hash: Key = hasher.finalize().into();
                    out.push(b'#');
                    out.extend(hash);
                    // Распаковка с предупреждением — данные, возможно, не все.
                    self.unknown |= !decoded.warnings.is_empty();
                }
                Err(error) => {
                    out.extend(b"#?");
                    self.unknown = true;
                    self.limited |= error.kind == ErrorKind::Limit || self.work.left() == 0;
                }
            }
            return;
        }
        match value.object() {
            Some(object) => self.object(doc, object, depth, out),
            None => {
                out.extend(b"?");
                self.unknown = true;
                self.direct |= self.active == 0;
            }
        }
    }

    fn dict(&mut self, doc: &Document, dict: &ifpdf_model::Dict, depth: usize, out: &mut Vec<u8>) {
        let mut pairs: Vec<_> = dict
            .iter()
            .filter(|(key, _)| {
                !matches!(
                    key.as_bytes(),
                    b"Length" | b"Filter" | b"DecodeParms" | b"DL"
                )
            })
            .collect();
        pairs.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        out.extend(b"<<");
        for (key, value) in pairs {
            out.push(b'/');
            out.extend(key.as_bytes());
            out.push(b' ');
            self.object(doc, value, depth + 1, out);
            out.push(b' ');
        }
        out.extend(b">>");
    }

    fn object(&mut self, doc: &Document, object: &Object, depth: usize, out: &mut Vec<u8>) {
        if depth > SIG_DEPTH {
            out.extend(b"?");
            self.unknown = true;
            self.direct |= self.active == 0;
            self.limited = true;
            return;
        }
        match object {
            Object::Null => out.extend(b"null"),
            Object::Bool(value) => out.extend(if *value { &b"true"[..] } else { b"false" }),
            Object::Int(value) => out.extend(value.to_string().into_bytes()),
            Object::Real(value) => {
                let rounded = (value.value() * 10_000.0).round() / 10_000.0;
                match rounded.fract() == 0.0 && rounded.abs() < 1e15 {
                    true => out.extend((rounded as i64).to_string().into_bytes()),
                    false => out.extend(rounded.to_string().into_bytes()),
                }
            }
            Object::Str(bytes) => {
                out.push(b'(');
                out.extend(bytes.len().to_string().into_bytes());
                out.push(b':');
                out.extend(bytes);
                out.push(b')');
            }
            Object::Name(name) => name_sig(name, out),
            Object::Array(items) => {
                out.push(b'[');
                for item in items {
                    self.object(doc, item, depth + 1, out);
                    out.push(b' ');
                }
                out.push(b']');
            }
            Object::Dict(dict) => self.dict(doc, dict, depth, out),
            Object::Ref(id) => {
                out.push(b'&');
                let sig = self.reference(doc, *id);
                out.extend(sig);
            }
        }
    }
}

fn name_sig(name: &Name, out: &mut Vec<u8>) {
    out.push(b'/');
    out.extend(name.as_bytes().len().to_string().into_bytes());
    out.push(b':');
    out.extend(name.as_bytes());
}

fn empty() -> PageData {
    PageData {
        numbers: Vec::new(),
        size: None,
        rotate: None,
        user_unit: None,
        boxes: None,
        declared: None,
        declared_boxes: None,
        annotations: None,
        transparency: None,
        overprint: None,
        features: None,
        error: None,
    }
}

/// Ошибка страницы: запись и заметка с тем же кодом.
fn fail(data: &mut PageData, error: &Error, notes: &mut Vec<(&'static str, String)>) {
    data.error = Some(PageError {
        code: error.code().to_string(),
        text: error.to_string(),
    });
    notes.push((error.code(), error.to_string()));
}

const KINDS: [(BoxKind, BoxName); 5] = [
    (BoxKind::Media, BoxName::MediaBox),
    (BoxKind::Crop, BoxName::CropBox),
    (BoxKind::Bleed, BoxName::BleedBox),
    (BoxKind::Trim, BoxName::TrimBox),
    (BoxKind::Art, BoxName::ArtBox),
];

/// Боксы, заданные и заданные как в файле (Р8; S1-42 Р5 — углы `Page::declared` того же
/// чтения, по возрастанию, без прижатия); предупреждения модели — в `warnings`.
fn boxes(
    page: &Page<'_>,
    notes: &mut Vec<(&'static str, String)>,
) -> Result<(Boxes, Vec<BoxName>, DeclaredBoxes), Error> {
    let mut rects = [[0.0; 4]; 5];
    let mut own_rects = [None; 5];
    let mut declared = Vec::new();
    for ((slot, own_slot), (kind, name)) in rects.iter_mut().zip(&mut own_rects).zip(KINDS) {
        let read = page.effective(kind)?;
        notes.extend(read.warnings.iter().map(|w| (w.code, w.text.clone())));
        let rect = read.value;
        *slot = [rect.left, rect.bottom, rect.right, rect.top];
        let own = page.declared(kind)?;
        notes.extend(own.warnings.iter().map(|w| (w.code, w.text.clone())));
        if let Some(corners) = own.value {
            declared.push(name);
            let rect = corners.normalized();
            *own_slot = Some([rect.left, rect.bottom, rect.right, rect.top]);
        }
    }
    let [media, crop, bleed, trim, art] = rects;
    let [_, own_crop, own_bleed, own_trim, own_art] = own_rects;
    Ok((
        Boxes {
            media,
            crop,
            bleed,
            trim,
            art,
        },
        declared,
        DeclaredBoxes {
            crop: own_crop,
            bleed: own_bleed,
            trim: own_trim,
            art: own_art,
        },
    ))
}

/// Чтение страницы: запись, сведения переписи; ошибка — в `error`, прочитанное остаётся.
fn read(
    doc: &Document,
    interpreter: &Interpreter<'_>,
    number: usize,
    notes: &mut Vec<(&'static str, String)>,
    spent: &mut Work,
) -> (PageData, Option<(Outcome, Facts)>) {
    let mut data = empty();
    let page = match doc.page(number) {
        Some(Ok(page)) => page,
        Some(Err(error)) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
        // Номер из `1..=page_count()`: страница есть всегда, но пустой записи без
        // `error` быть не должно (ревью диффа S1-9, п. 6).
        None => {
            let error = Error::new(
                ErrorKind::Malformed,
                format!("page {number} is not in the page tree"),
            );
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    data.rotate = Some(page.rotate());
    data.user_unit = Some(page.user_unit());
    let (boxes, declared, declared_boxes) = match boxes(&page, notes) {
        Ok(found) => found,
        Err(error) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    let crop = boxes.crop;
    let unit = page.user_unit();
    let (mut width, mut height) = ((crop[2] - crop[0]) * unit, (crop[3] - crop[1]) * unit);
    if matches!(page.rotate(), 90 | 270) {
        std::mem::swap(&mut width, &mut height);
    }
    if width.is_finite() && height.is_finite() {
        data.size = Some([width, height]);
    } else {
        notes.push((
            VALUE,
            "page size (CropBox × /UserUnit) is not finite".to_string(),
        ));
    }
    data.boxes = Some(boxes);
    data.declared = Some(declared);
    data.declared_boxes = Some(declared_boxes);
    let annotations = match page.annotations() {
        Ok(read) => {
            notes.extend(read.warnings.iter().map(|w| (w.code, w.text.clone())));
            read.value
        }
        Err(error) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    let mut counts: BTreeMap<String, AnnotationCount> = BTreeMap::new();
    for annotation in &annotations {
        let entry = counts
            .entry(text::name(annotation.subtype.as_bytes()))
            .or_insert(AnnotationCount {
                count: 0,
                printed: 0,
            });
        entry.count = entry.count.saturating_add(1);
        if annotation.printed() {
            entry.printed = entry.printed.saturating_add(1);
        }
    }
    data.annotations = Some(counts);
    let mut census = Census::new(Reader::new(doc));
    let (result, work) = interpreter.census_measured(&page, &mut census);
    *spent = spent.plus(Work::of(&work));
    notes.append(&mut census.reader.notes);
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    for warning in outcome.warnings.iter().chain(&outcome.repairs) {
        notes.push((warning.code, warning.text.clone()));
    }
    let features = &outcome.features;
    data.transparency = Some(TRANSPARENCY.iter().any(|f| features.contains(f)));
    data.overprint = Some(features.contains(&Feature::Overprint));
    data.features = Some(features.iter().map(|f| f.name().to_string()).collect());
    let facts = std::mem::take(&mut census.facts);
    (data, Some((outcome, facts)))
}

/// Все страницы: предел вызова сверяется перед каждой (Р12). `hook` — вычислитель
/// эквивалента определений красок (Р2 S1-43).
pub fn collect(
    doc: &Document,
    interpreter: &Interpreter<'_>,
    limits: &Limits,
    notes: &mut Notes,
    hook: Option<Equivalent>,
) -> Lists {
    let mut book = Book::default();
    let mut sigs = Sigs::default();
    let mut spent = Work::ZERO;
    let count = doc.page_count();
    let mut limited = false;
    let mut unread = Pages::new();
    for index in 1..=count {
        let number = u32::try_from(index).unwrap_or(u32::MAX);
        if !limited && let Some((what, sum, limit)) = spent.over(&limits.ceiling) {
            limited = true;
            notes.add(
                Some(number),
                LIMIT,
                &format!(
                    "call work limit: {what} is {sum}, more than {limit}; pages {number}–{count} were not read"
                ),
            );
        }
        if limited {
            let mut data = empty();
            data.error = Some(PageError {
                code: LIMIT.to_string(),
                text: "call work limit: the page was not read".to_string(),
            });
            push(&mut unread, number);
            book.page(number, data);
            continue;
        }
        let mut raw = Vec::new();
        let (data, read) = read(doc, interpreter, index, &mut raw, &mut spent);
        for (code, text) in raw {
            notes.add(Some(number), code, &text);
        }
        notes.next_page();
        if let Some((outcome, facts)) = read
            && data.error.is_none()
        {
            let defs = definitions(doc, number, &outcome, &facts, hook, &mut sigs);
            if facts.bases_limited {
                notes.add(
                    Some(number),
                    LIMIT,
                    &format!(
                        "Separation bases of one name (Indexed, Pattern, inline images) exceed {}: the definition source is taken from the first ones",
                        crate::sink::BASES_PER_NAME
                    ),
                );
            }
            book.facts(number, &outcome, facts, defs);
        }
        if data.error.is_some() {
            push(&mut unread, number);
        }
        book.page(number, data);
    }
    if sigs.limited {
        notes.add(
            None,
            LIMIT,
            &format!(
                "ink definition signatures: the limit of depth ({SIG_DEPTH}), writing ({} MB) or decompression ({} MB) per call; beyond it the definitions with an unknown part of the signature are told apart by objects and registrations, equivalents are not taken from the cache",
                SIG_BYTES >> 20,
                SIG_DECODED >> 20
            ),
        );
    }
    if sigs.hook_limited {
        notes.add(
            None,
            LIMIT,
            &format!(
                "ink equivalents: the limit of function decompression per call ({} MB); beyond it null",
                EQUIVALENT_DECODED >> 20
            ),
        );
    }
    book.finish(unread)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Файл из тел объектов: каталог 1, дерево 2 с пустой страницей 3, классическая таблица.
    fn file(objects: &[(u32, Vec<u8>)]) -> Document {
        file_with_page(
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10]>>",
            objects,
        )
    }

    /// То же со словарём страницы 3 `page`.
    fn file_with_page(page: &[u8], objects: &[(u32, Vec<u8>)]) -> Document {
        let mut all = vec![
            (1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec()),
            (2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec()),
            (3, page.to_vec()),
        ];
        all.extend(objects.iter().cloned());
        let size = all.iter().map(|(number, _)| number + 1).max().unwrap_or(1);
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = BTreeMap::new();
        for (number, body) in &all {
            offsets.insert(*number, out.len());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for number in 1..size {
            match offsets.get(&number) {
                Some(at) => out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes()),
                None => out.extend_from_slice(b"0000000000 65535 f \n"),
            }
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(
            ifpdf_model::Bytes::from(out),
            &ifpdf_model::Limits::default(),
        )
        .expect("файл")
    }

    /// С2 ревью диффа посадки 1: `count` раз `/DeviceRGB cs` (новое пространство на
    /// каждый оператор) и один `/S cs` — в установленных пространствах страницы одно
    /// Separation: адреса пространств устройства не держатся.
    #[test]
    fn device_cs_does_not_grow_set() {
        let count = 1_000_000;
        let mut content = "/DeviceRGB cs\n".repeat(count);
        content.push_str("/S cs 1 scn 0 0 1 1 re f\n");
        let mut contents = format!("<</Length {}>>\nstream\n", content.len()).into_bytes();
        contents.extend_from_slice(content.as_bytes());
        contents.extend_from_slice(b"\nendstream");
        let doc = file_with_page(
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
              /Resources <</ColorSpace <</S [/Separation /S /DeviceGray \
              <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]>>>>>>",
            &[(4, contents)],
        );
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("интерпретатор")
            .value;
        let (mut notes, mut spent) = (Vec::new(), Work::ZERO);
        let (data, read) = read(&doc, &interpreter, 1, &mut notes, &mut spent);
        assert!(data.error.is_none(), "{:?}", data.error);
        let (_, facts) = read.expect("перепись");
        assert_eq!(facts.set.len(), 1);
    }

    /// Ж3 ревью диффа посадки 1: бюджет записи подписей кончился — подписи двух разных
    /// функций различаются (неизвестная часть — своя у объекта), отметка о пределе есть.
    #[test]
    fn unknown_signature_is_per_object() {
        let doc = file(&[
            (
                10,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>".to_vec(),
            ),
            (
                11,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>".to_vec(),
            ),
        ]);
        let mut sigs = Sigs {
            written: SIG_BYTES + 1,
            ..Sigs::default()
        };
        let first = sigs.reference(&doc, ObjId::new(10, 0));
        let second = sigs.reference(&doc, ObjId::new(11, 0));
        assert_ne!(first, second);
        assert!(sigs.limited && sigs.unknown);
    }

    /// Ж3: распаковка потока сверх общего бюджета подписей — отметка о пределе (не только
    /// при нулевом остатке бюджета) и подпись своя у объекта.
    #[test]
    fn decode_limit_is_noted() {
        let zeros = ifpdf_cos::testing::zlib(&[0u8; 4096]);
        let mut stream =
            format!("<</Filter /FlateDecode /Length {}>>\nstream\n", zeros.len()).into_bytes();
        stream.extend_from_slice(&zeros);
        stream.extend_from_slice(b"\nendstream");
        let doc = file(&[(10, stream)]);
        let mut sigs = Sigs {
            work: ifpdf_model::filter::Work::new(1000),
            ..Sigs::default()
        };
        let sig = sigs.reference(&doc, ObjId::new(10, 0));
        assert!(sigs.limited && sigs.unknown, "предел не отмечен");
        assert_ne!(sig, Sigs::default().reference(&doc, ObjId::new(10, 0)));
    }

    fn cyan(
        _: &Document,
        _: &ColorSpace,
        _: usize,
        _: &mut ifpdf_model::filter::Work,
    ) -> Option<[f64; 4]> {
        Some([1.0, 0.0, 0.0, 0.0])
    }

    /// Ж3: эквивалент значения с неизвестной частью подписи не кладётся в кеш (и не
    /// берётся из него); известной — кладётся.
    #[test]
    fn uncertain_equivalent_is_not_cached() {
        let doc = file(&[]);
        let mut sigs = Sigs::default();
        let space = ColorSpace::DeviceGray;
        assert!(
            sigs.equivalent(&doc, cyan, &space, 0, [1; 32], false)
                .is_some()
        );
        assert!(sigs.equivalents.is_empty());
        assert!(
            sigs.equivalent(&doc, cyan, &space, 0, [2; 32], true)
                .is_some()
        );
        assert_eq!(sigs.equivalents.len(), 1);
    }

    /// М2a ревью диффа S1-43 посадки 1: 4·10⁴ страниц, у каждой своё определение краски
    /// X — определение страницы находится по карте ключей, не проходом по списку
    /// (проходом — 8·10⁸ сверок ключей). Порог времени — с запасом ×20.
    #[test]
    fn book_definitions_by_map() {
        let count = 40_000u32;
        let mut book = Book::default();
        let outcome = Outcome {
            inks: ifpdf_content::Inks {
                spots: vec![Name::new("X")],
                ..ifpdf_content::Inks::default()
            },
            ..Outcome::default()
        };
        let started = std::time::Instant::now();
        for number in 1..=count {
            let mut key = [0u8; 32];
            key[..4].copy_from_slice(&number.to_be_bytes());
            let data = InkDefData {
                source: DefSource::Separation,
                alternate: "DeviceGray".to_string(),
                components: 1,
                function: Some(2),
                equivalent: None,
                pages: Vec::new(),
            };
            book.facts(number, &outcome, Facts::default(), vec![Some((key, data))]);
        }
        let seconds = started.elapsed().as_secs_f64();
        let acc = book.inks.get(&(InkKind::Spot, b"X".to_vec())).expect("X");
        assert_eq!(acc.definitions.len(), count as usize);
        assert!(seconds < 2.0, "{seconds:.2} с");
    }

    /// DAG «каждый объект дважды ссылается на следующий», лист — строка 1 КБ.
    fn dag(leaf: u8) -> Document {
        let mut objects: Vec<(u32, Vec<u8>)> = (10..20)
            .map(|k| (k, format!("[{} 0 R {} 0 R]", k + 1, k + 1).into_bytes()))
            .collect();
        let mut string = b"(".to_vec();
        string.extend(std::iter::repeat_n(leaf, 1024));
        string.push(b')');
        objects.push((20, string));
        file(&objects)
    }

    /// Бомба DAG (ревью безопасности посадки 1): подпись ссылки фиксированного размера,
    /// запись всего — линейна по числу объектов, а не 2^глубины копий листа; подпись
    /// по-прежнему различает значения и повторяется на том же входе.
    #[test]
    fn bomb_signature_dag_is_linear() {
        let doc = dag(b'a');
        let mut sigs = Sigs::default();
        let sig = sigs.reference(&doc, ObjId::new(10, 0));
        assert_eq!(sig.len(), 32);
        assert!(sigs.written <= 4096, "записано {} байт", sigs.written);
        assert_eq!(Sigs::default().reference(&doc, ObjId::new(10, 0)), sig);
        assert_ne!(
            Sigs::default().reference(&dag(b'b'), ObjId::new(10, 0)),
            sig
        );
    }
}
