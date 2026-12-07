//! Приёмник переписи (бриф S1-9, Р3, Р5, Р6): стек областей, видимое рисование страницы —
//! пространства, нарисованные краски, шрифты, изображения.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Color, ColorSpace, Flow, Font, FontKind, Image, Operator, PROCESS_NAMES, Paint, PaintKind,
    Scope, Src, no_ink, process,
};
use ifpdf_model::{Name, ObjId, Object, Value};

use crate::data::{Context, InkKind, Role, SpaceData};
use crate::read::{Reader, VALUE};
use crate::text;

/// Ключ шрифта: поля записи, кроме `contexts` и `pages` (Р6). Порядок полей — порядок
/// списка: имя, номер объекта, прочее.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct FontKey {
    pub name: Option<String>,
    pub object: Option<(u32, u16)>,
    pub subtype: Option<String>,
    pub descendant: Option<String>,
    pub program: Option<String>,
    pub embedded: bool,
    pub subset: bool,
    pub substitute: Option<String>,
    pub cmap: Option<String>,
}

/// Поля записи изображения (Р6), без контекстов и страниц.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageFields {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bits: Option<u32>,
    pub space: Option<SpaceData>,
    pub image_mask: bool,
}

/// Изображение страницы: роли, поля, контексты; маски нарисованного.
#[derive(Clone, Debug)]
pub struct ImageFacts {
    pub roles: BTreeSet<Role>,
    pub fields: ImageFields,
    /// Поля по роли `image` (из пространства интерпретатора) уже стоят.
    pub as_image: bool,
    pub contexts: BTreeSet<Context>,
    /// Объекты `/SMask` и `/Mask`-потока: им — те же контексты.
    pub masks: Vec<ObjId>,
}

/// Сведения страницы из событий переписи.
#[derive(Debug, Default)]
pub struct Facts {
    /// Семейство, компоненты, контекст.
    pub spaces: BTreeSet<(&'static str, u32, Context)>,
    /// Вид и байты имени нарисованной краски.
    pub painted: BTreeSet<(InkKind, Vec<u8>)>,
    pub fonts: BTreeMap<FontKey, BTreeSet<Context>>,
    pub images: BTreeMap<ObjId, ImageFacts>,
    /// Установленные пространства страницы (бриф S1-43, Р2: источник определения краски):
    /// адреса пространств `cs`/`CS`, изображений и шейдингов — Separation первой
    /// регистрации с таким адресом — сама установка, а не запись `/Colorants`.
    pub set: Seen,
    /// Базы-Separation установленных Indexed и Pattern и пространства встроенных
    /// изображений (у них первая регистрация — копия, адреса не совпадают): по имени,
    /// без повторов по адресу, не больше [`BASES_PER_NAME`] на имя. Сравнение по
    /// значению — подписями в `pages.rs` (ревью безопасности: без квадрата).
    pub bases: BTreeMap<Name, Vec<ColorSpace>>,
    /// Адреса уже взятых баз и `Arc` установленного пространства, который держит адрес
    /// занятым (встроенные изображения адреса не дают).
    pub base_addresses: Seen,
    /// У какого-то имени баз больше [`BASES_PER_NAME`]: лишние не взяты.
    pub bases_limited: bool,
}

/// Баз одного имени на страницу — не больше (ревью безопасности S1-43).
pub const BASES_PER_NAME: usize = 256;

/// Пространство, чьи имена уже в `painted` страницы: адрес и `Arc`, который держит
/// адрес занятым (у `sh` — `None`: пространство держит память шейдингов прогона).
pub type Seen = BTreeMap<usize, Option<Arc<ColorSpace>>>;

/// Приёмник переписи одной страницы.
pub struct Census<'d> {
    pub reader: Reader<'d>,
    masks: usize,
    annotations: usize,
    hidden: usize,
    pub facts: Facts,
    seen: Seen,
    fonts: BTreeMap<usize, (Arc<Font>, FontKey)>,
}

impl<'d> Census<'d> {
    pub fn new(reader: Reader<'d>) -> Census<'d> {
        Census {
            reader,
            masks: 0,
            annotations: 0,
            hidden: 0,
            facts: Facts::default(),
            seen: Seen::new(),
            fonts: BTreeMap::new(),
        }
    }

    fn context(&self) -> Context {
        if self.masks > 0 {
            Context::Smask
        } else if self.annotations > 0 {
            Context::Annotation
        } else {
            Context::Page
        }
    }

    /// Цвет заливки или обводки по Р5: шейдинг — его пространство, неокрашенный
    /// плиточный — база, окрашенный плиточный — ничего.
    fn color(&mut self, color: &Color<'_>, context: Context) {
        match &color.pattern {
            Some(pattern) => match &pattern.shading {
                Some((space, _)) => self.space(space, Some(space), context),
                None if pattern.uncolored => {
                    if let ColorSpace::Pattern { base: Some(base) } = &*color.space {
                        self.family(base, context);
                        self.painted(&color.space, Some(&color.space), context);
                    }
                }
                None => {}
            },
            None => {
                if !matches!(*color.space, ColorSpace::Pattern { .. }) {
                    self.space(&color.space, Some(&color.space), context);
                }
            }
        }
    }

    /// Пространство рисования: семейство (Р5) и нарисованные краски (Р3).
    fn space(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, context: Context) {
        self.family(space, context);
        self.painted(space, hold, context);
    }

    fn family(&mut self, space: &ColorSpace, context: Context) {
        if let Some((family, components)) = family(space) {
            self.facts.spaces.insert((family, components, context));
        }
    }

    /// Имена красок пространства в `painted`, один раз на пространство за страницу; в
    /// группе мягкой маски краски не рисуются.
    fn painted(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, context: Context) {
        if context == Context::Smask || !named(space) {
            return;
        }
        let address = std::ptr::from_ref(space) as usize;
        if self.seen.contains_key(&address) {
            return;
        }
        self.seen.insert(address, hold.cloned());
        inks(space, &mut self.facts.painted);
    }

    /// Установленное пространство (источник определения краски, Р2 S1-43): адрес — в
    /// `set`; база-Separation Indexed и Pattern и Separation встроенного изображения —
    /// в `bases` без повторов по содержанию.
    fn track(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, inline: bool) {
        let base = match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                Some(&**base)
            }
            ColorSpace::Separation { .. } if inline => Some(space),
            _ => None,
        };
        if let Some(base @ ColorSpace::Separation { name, .. }) = base {
            let address = hold.map(|_| std::ptr::from_ref(base) as usize);
            let list = self.facts.bases.entry(name.clone()).or_default();
            // Повтор — по адресу (пространство держится) и подряд по содержанию
            // (встроенные изображения).
            let repeated = address
                .is_some_and(|address| self.facts.base_addresses.contains_key(&address))
                || list.last().is_some_and(|last| last.same(base));
            if !repeated {
                if list.len() >= BASES_PER_NAME {
                    self.facts.bases_limited = true;
                } else {
                    list.push(base.clone());
                    if let Some(address) = address {
                        self.facts.base_addresses.insert(address, hold.cloned());
                    }
                }
            }
        }
        // Адрес держится только у Separation: `set` читают лишь первые регистрации
        // Separation, а `/DeviceRGB cs` даёт новый `Arc` на каждый оператор (ревью диффа
        // посадки 1, С2).
        if !inline && matches!(space, ColorSpace::Separation { .. }) {
            let address = std::ptr::from_ref(space) as usize;
            self.facts
                .set
                .entry(address)
                .or_insert_with(|| hold.cloned());
        }
    }

    fn font(&mut self, font: &Arc<Font>, context: Context) {
        let address = Arc::as_ptr(font) as usize;
        let key = match self.fonts.get(&address) {
            Some((_, key)) => key.clone(),
            None => {
                let key = font_key(&mut self.reader, font);
                self.fonts.insert(address, (font.clone(), key.clone()));
                key
            }
        };
        self.facts.fonts.entry(key).or_default().insert(context);
    }

    fn image(&mut self, image: &Image, context: Context) {
        let Src::Value(value) = &image.dict else {
            return;
        };
        let Some(id) = value.id() else {
            return;
        };
        if !self.facts.images.contains_key(&id) {
            let (facts, masks) = image_facts(&mut self.reader, value, Some(image));
            self.facts.images.insert(id, facts);
            for (mask, role) in masks {
                self.mask(mask, role);
            }
        } else if let Some(found) = self.facts.images.get_mut(&id)
            && !found.as_image
        {
            // Объект уже был маской: поля — по роли `image`.
            found.fields = fields(&mut self.reader, value, Some(image));
            found.as_image = true;
        }
        let Some(found) = self.facts.images.get_mut(&id) else {
            return;
        };
        found.roles.insert(Role::Image);
        found.contexts.insert(context);
        let masks = found.masks.clone();
        for mask in masks {
            if let Some(entry) = self.facts.images.get_mut(&mask) {
                entry.contexts.insert(context);
            }
        }
    }

    /// Объект маски нарисованного изображения.
    fn mask(&mut self, id: ObjId, role: Role) {
        if !self.facts.images.contains_key(&id) {
            let fields = match self.reader.doc.value(id) {
                Ok(Some(value)) if value.stream().is_some() => {
                    fields(&mut self.reader, &value, None)
                }
                Ok(_) => {
                    self.reader.note(
                        VALUE,
                        format!("image mask {} {}: not a stream", id.num, id.r#gen),
                    );
                    empty_fields()
                }
                Err(error) => {
                    self.reader.note(
                        error.code(),
                        format!("image mask {} {}: {error}", id.num, id.r#gen),
                    );
                    empty_fields()
                }
            };
            self.facts.images.insert(
                id,
                ImageFacts {
                    roles: BTreeSet::new(),
                    fields,
                    as_image: false,
                    contexts: BTreeSet::new(),
                    masks: Vec::new(),
                },
            );
        }
        if let Some(entry) = self.facts.images.get_mut(&id) {
            entry.roles.insert(role);
        }
    }
}

impl ifpdf_content::Sink for Census<'_> {
    /// `cs`/`CS`: установленное пространство (Р2 S1-43) — и в скрытом содержимом.
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        match op.name {
            b"cs" => self.track(&op.state.fill.space, Some(&op.state.fill.space), false),
            b"CS" => self.track(&op.state.stroke.space, Some(&op.state.stroke.space), false),
            _ => {}
        }
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        match scope {
            Scope::SoftMask { .. } => self.masks += 1,
            Scope::Annotation { .. } => self.annotations += 1,
            Scope::Glyph { render: 3 | 7, .. } => self.hidden += 1,
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        match scope {
            Scope::SoftMask { .. } => self.masks = self.masks.saturating_sub(1),
            Scope::Annotation { .. } => self.annotations = self.annotations.saturating_sub(1),
            Scope::Glyph { render: 3 | 7, .. } => self.hidden = self.hidden.saturating_sub(1),
            _ => {}
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        match &paint.kind {
            PaintKind::Image(image) => {
                if let Some(space) = &image.space {
                    self.track(space, Some(space), image.inline());
                }
            }
            PaintKind::Shading { space, .. } => self.track(space, None, false),
            _ => {}
        }
        for color in [&paint.state.fill, &paint.state.stroke] {
            if let Some(pattern) = &color.pattern
                && let Some((space, _)) = &pattern.shading
            {
                self.track(space, Some(space), false);
            }
        }
        if !paint.visible {
            return Flow::Continue;
        }
        let context = self.context();
        let hidden = self.hidden > 0;
        let state = paint.state;
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                if hidden {
                    return Flow::Continue;
                }
                if fill.is_some() {
                    self.color(&state.fill, context);
                }
                if *stroke {
                    self.color(&state.stroke, context);
                }
            }
            PaintKind::Text { font, .. } => {
                self.font(font, context);
                if hidden || font.type3.is_some() {
                    return Flow::Continue;
                }
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    self.color(&state.fill, context);
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    self.color(&state.stroke, context);
                }
            }
            PaintKind::Image(image) => {
                if hidden {
                    return Flow::Continue;
                }
                if image.masks.stencil {
                    self.color(&state.fill, context);
                } else if let Some(space) = &image.space {
                    // Пространство встроенного разбирается на каждом `BI`: его адрес не
                    // держим (`Seen`), имена — заново.
                    if image.inline() {
                        self.family(space, context);
                        if context != Context::Smask {
                            inks(space, &mut self.facts.painted);
                        }
                    } else {
                        self.space(space, Some(space), context);
                    }
                }
                self.image(image, context);
            }
            PaintKind::Shading { space, .. } => {
                if hidden {
                    return Flow::Continue;
                }
                self.space(space, None, context);
            }
        }
        Flow::Continue
    }
}

/// Семейство и число компонент по Р5: Indexed и Pattern — база; Separation и DeviceN —
/// ничего (их имена — краски).
pub fn family(space: &ColorSpace) -> Option<(&'static str, u32)> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => family(base),
        ColorSpace::Pattern { base: None }
        | ColorSpace::Separation { .. }
        | ColorSpace::DeviceN { .. } => None,
        other => Some((other.family(), other.components() as u32)),
    }
}

/// В пространстве есть имена красок: Separation, DeviceN — сами или базой.
fn named(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => true,
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => named(base),
        _ => false,
    }
}

/// Нарисованные краски пространства по правилу пластин интерпретатора (Р3): процессные
/// — `process` (a `/Components` name of a CMYK `/Process` of an NChannel is the ink of its
/// place, S1-50 C5b); Separation `All` или DeviceN из одного `All` — `all`; префиксы `None` —
/// не краски; прочее, в том числе `All` среди нескольких имён, — `spot`.
pub fn inks(space: &ColorSpace, out: &mut BTreeSet<(InkKind, Vec<u8>)>) {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            inks(base, out);
        }
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } if space.is_all() => {
            out.insert((InkKind::All, b"All".to_vec()));
        }
        ColorSpace::Separation { name, .. } => ink(name.as_bytes(), out),
        ColorSpace::DeviceN { names, .. } => {
            for (index, name) in names.iter().enumerate() {
                // A `/Components` name of a CMYK `/Process` is the process ink of its
                // place (S1-50 C5b; ISO 32000-2 §8.6.6.5): one rule with render.
                match space.process_plane(index) {
                    Some(plane) => ink(PROCESS_NAMES.get(plane).copied().unwrap_or(b""), out),
                    None => ink(name.as_bytes(), out),
                }
            }
        }
        _ => {}
    }
}

fn ink(name: &[u8], out: &mut BTreeSet<(InkKind, Vec<u8>)>) {
    let kind = if process(name) {
        InkKind::Process
    } else if no_ink(name) {
        return;
    } else {
        InkKind::Spot
    };
    out.insert((kind, name.to_vec()));
}

/// Поля шрифта (Р6).
fn font_key(reader: &mut Reader<'_>, font: &Font) -> FontKey {
    let value = &font.value;
    let what = "font";
    let subtype = reader.name(value, b"Subtype", what);
    let name_key: &[u8] = if font.kind == FontKind::Type3 {
        b"Name"
    } else {
        b"BaseFont"
    };
    let name = reader.name(value, name_key, what).map(|n| text::name(&n));
    let (descendant, holder) = if font.kind == FontKind::Type0 {
        match reader.get(value, b"DescendantFonts", what) {
            Some(array) => match array.item(0).and_then(|first| reader.deref(first, what)) {
                Some(first) => (
                    reader
                        .name(&first, b"Subtype", "Type0 descendant")
                        .map(|n| text::name(&n)),
                    Some(first),
                ),
                None => (None, None),
            },
            None => (None, None),
        }
    } else {
        (None, Some(value.clone()))
    };
    let program = holder.and_then(|holder| program(reader, &holder));
    let subset = name.as_deref().is_some_and(text::subset);
    FontKey {
        object: value.id().map(|id| (id.num, id.r#gen)),
        name,
        subtype: subtype.map(|n| text::name(&n)),
        descendant,
        program,
        embedded: font.embedded,
        subset,
        substitute: font
            .substitute
            .and_then(ifpdf_content::Substitute::file)
            .map(str::to_string),
        cmap: font.cmap.as_ref().map(|cmap| match cmap {
            ifpdf_content::CMapKind::IdentityH => "Identity-H".to_string(),
            ifpdf_content::CMapKind::IdentityV => "Identity-V".to_string(),
            ifpdf_content::CMapKind::Predefined(name) => text::name(name.as_bytes()),
            ifpdf_content::CMapKind::Stream => "stream".to_string(),
        }),
    }
}

/// Вид программы в дескрипторе: `FontFile` — `Type1`, `FontFile2` — `TrueType`,
/// `FontFile3` — его `/Subtype`.
fn program(reader: &mut Reader<'_>, font: &Value) -> Option<String> {
    let what = "font descriptor";
    let descriptor = reader.get(font, b"FontDescriptor", what)?;
    if descriptor.dict().is_none() {
        reader.note(VALUE, format!("{what}: not a dictionary"));
        return None;
    }
    if reader.get(&descriptor, b"FontFile", what).is_some() {
        return Some("Type1".into());
    }
    if reader.get(&descriptor, b"FontFile2", what).is_some() {
        return Some("TrueType".into());
    }
    let file = reader.get(&descriptor, b"FontFile3", what)?;
    reader
        .name(&file, b"Subtype", "FontFile3")
        .map(|n| text::name(&n))
}

fn empty_fields() -> ImageFields {
    ImageFields {
        width: None,
        height: None,
        bits: None,
        space: None,
        image_mask: false,
    }
}

/// Нарисованное изображение-XObject: поля и маски (`/SMask`, `/Mask`-поток) с ролями.
fn image_facts(
    reader: &mut Reader<'_>,
    value: &Value,
    image: Option<&Image>,
) -> (ImageFacts, Vec<(ObjId, Role)>) {
    let fields = fields(reader, value, image);
    let mut masks = Vec::new();
    if image.is_some() {
        for (key, role) in [(b"SMask".as_slice(), Role::Smask), (b"Mask", Role::Mask)] {
            let Some(found) = value.key(key) else {
                continue;
            };
            match found.object() {
                Some(Object::Ref(id)) => masks.push((*id, role)),
                // `/Mask` массивом — маска по цвету, своего объекта нет.
                Some(Object::Array(_)) if role == Role::Mask => {}
                _ => reader.note(
                    VALUE,
                    format!(
                        "image /{} {}: not a reference to a stream",
                        String::from_utf8_lossy(key),
                        crate::read::object(value.holder())
                    ),
                ),
            }
        }
    }
    let facts = ImageFacts {
        roles: BTreeSet::new(),
        fields,
        as_image: image.is_some(),
        contexts: BTreeSet::new(),
        masks: masks.iter().map(|(id, _)| *id).collect(),
    };
    (facts, masks)
}

/// Поля изображения: размеры и биты — целые словаря; пространство — у роли `image` из
/// интерпретатора, у маски — по словарю.
fn fields(reader: &mut Reader<'_>, value: &Value, image: Option<&Image>) -> ImageFields {
    let what = "image";
    let whole = |reader: &mut Reader<'_>, key: &[u8]| {
        let found = reader.integer(value, key, what)?;
        match u32::try_from(found) {
            Ok(found) => Some(found),
            Err(_) => {
                reader.note(
                    VALUE,
                    format!(
                        "image /{} {}: outside u32",
                        String::from_utf8_lossy(key),
                        crate::read::object(value.holder())
                    ),
                );
                None
            }
        }
    };
    let width = whole(reader, b"Width");
    let height = whole(reader, b"Height");
    let bits = whole(reader, b"BitsPerComponent");
    let image_mask = matches!(
        reader
            .get(value, b"ImageMask", what)
            .as_ref()
            .and_then(Value::object),
        Some(Object::Bool(true))
    );
    let space = match image {
        Some(image) => image.space.as_deref().map(space_data),
        None => mask_space(reader, value),
    };
    ImageFields {
        width,
        height,
        bits,
        space,
        image_mask,
    }
}

/// Пространство изображения роли `image` (Р6).
fn space_data(space: &ColorSpace) -> SpaceData {
    let mut colorants = Vec::new();
    names(space, &mut colorants);
    SpaceData {
        family: space.family().to_string(),
        components: Some(space.components() as u32),
        colorants,
    }
}

fn names(space: &ColorSpace, out: &mut Vec<String>) {
    match space {
        ColorSpace::Indexed { base, .. } => names(base, out),
        ColorSpace::Separation { name, .. } => out.push(text::name(name.as_bytes())),
        ColorSpace::DeviceN { names, .. } => {
            out.extend(names.iter().map(|name| text::name(name.as_bytes())));
        }
        _ => {}
    }
}

/// Пространство маски по словарю: имя или первый элемент массива `/ColorSpace`, `/N` у
/// ICCBased.
fn mask_space(reader: &mut Reader<'_>, value: &Value) -> Option<SpaceData> {
    let what = "mask colour space";
    let found = reader.get(value, b"ColorSpace", what)?;
    let (family, rest) = match found.object() {
        Some(Object::Name(name)) => (name.as_bytes().to_vec(), None),
        Some(Object::Array(items)) => match items.first() {
            Some(Object::Name(name)) => (name.as_bytes().to_vec(), found.item(1)),
            _ => {
                reader.note(VALUE, format!("{what}: the first element is not a name"));
                return None;
            }
        },
        _ => {
            reader.note(VALUE, format!("{what}: neither a name nor an array"));
            return None;
        }
    };
    let components = match (family.as_slice(), rest) {
        (b"ICCBased", Some(profile)) => reader.deref(profile, what).and_then(|profile| {
            let n = reader.integer(&profile, b"N", what)?;
            u32::try_from(n).ok()
        }),
        _ => None,
    };
    Some(SpaceData {
        family: text::name(&family),
        components,
        colorants: Vec::new(),
    })
}
