//! Census sink (brief S1-9, R3, R5, R6): stack of regions, the visible drawing of a page — spaces,
//! painted inks, fonts, images.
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

/// Font key: the fields of the record except `contexts` and `pages` (R6). The field order is the
/// order of the list: name, object number, the rest.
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

/// Fields of an image record (R6), without contexts and pages.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageFields {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bits: Option<u32>,
    pub space: Option<SpaceData>,
    pub image_mask: bool,
}

/// Image of a page: roles, fields, contexts; masks of what is painted.
#[derive(Clone, Debug)]
pub struct ImageFacts {
    pub roles: BTreeSet<Role>,
    pub fields: ImageFields,
    /// Fields by the role `image` (from the interpreter's space) are already set.
    pub as_image: bool,
    pub contexts: BTreeSet<Context>,
    /// Objects `/SMask` and `/Mask` stream: the same contexts go to them.
    pub masks: Vec<ObjId>,
}

/// Page info from census events.
#[derive(Debug, Default)]
pub struct Facts {
    /// Family, components, context.
    pub spaces: BTreeSet<(&'static str, u32, Context)>,
    /// The profile object of an `ICCBased` entry of `spaces`, its components and context (brief
    /// S1-191, D3).
    pub profiles: BTreeSet<(ObjId, u32, Context)>,
    /// Kind and name bytes of a painted ink.
    pub painted: BTreeSet<(InkKind, Vec<u8>)>,
    pub fonts: BTreeMap<FontKey, BTreeSet<Context>>,
    pub images: BTreeMap<ObjId, ImageFacts>,
    /// Installed spaces of a page (brief S1-43, R2: the source of an ink definition): addresses of
    /// the spaces of `cs`/`CS`, images and shadings — the Separation of the first registration with
    /// such an address — is the installation itself, not an entry of `/Colorants`.
    pub set: Seen,
    /// Separation bases of installed Indexed and Pattern spaces and the spaces of inline images
    /// (their first registration is a copy, addresses do not match): by name, without repeats by
    /// address, at most [`BASES_PER_NAME`] per name. Comparison by value — by the signatures in
    /// `pages.rs` (security review: not quadratic).
    pub bases: BTreeMap<Name, Vec<ColorSpace>>,
    /// Addresses of bases already taken and the `Arc` of an installed space that keeps the address
    /// occupied (inline images give no addresses).
    pub base_addresses: Seen,
    /// Some name has more bases than [`BASES_PER_NAME`]: the extra ones are not taken.
    pub bases_limited: bool,
    /// The DeviceN and NChannel spaces with attributes installed on the page: the sources of the
    /// mixing hints (brief S1-213, D2).
    pub devicen: crate::mixing::PageSpaces,
}

/// Bases of one name per page — at most (security review S1-43).
pub const BASES_PER_NAME: usize = 256;

/// A space whose names are already in `painted` of the page: the address and the `Arc` that keeps
/// the address occupied (for `sh` — `None`: the space keeps the memory of the shadings of the run).
pub type Seen = BTreeMap<usize, Option<Arc<ColorSpace>>>;

/// Census sink of one page.
pub struct Census<'d> {
    pub reader: Reader<'d>,
    masks: usize,
    annotations: usize,
    hidden: usize,
    pub facts: Facts,
    seen: Seen,
    fonts: BTreeMap<usize, (Arc<Font>, FontKey)>,
    /// The screening of the call, lent for the page (brief S1-213, D4–D7).
    pub screen: Option<crate::screen::Screen>,
    /// The layer inks of the call, lent for the page (brief S1-259 P2, D5).
    pub layered: Option<crate::layered::Layered>,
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
            screen: None,
            layered: None,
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

    /// Colour of a fill or stroke by R5: a shading — its space, an uncoloured tiling pattern — the
    /// base, a coloured tiling pattern — nothing.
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

    /// Drawing space: the family (R5) and the painted inks (R3).
    fn space(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, context: Context) {
        self.family(space, context);
        self.painted(space, hold, context);
    }

    /// The entry of `spaces` and, for `ICCBased`, of `profiles`: the one place both are made, so
    /// the two lists agree (brief S1-191, D3).
    fn family(&mut self, space: &ColorSpace, context: Context) {
        if let Some((family, components)) = family(space) {
            self.facts.spaces.insert((family, components, context));
            if let Some(id) = profile(space) {
                self.facts.profiles.insert((id, components, context));
            }
        }
    }

    /// Ink names of a space into `painted`, once per space per page; in a soft mask group inks are
    /// not painted.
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

    /// Installed space (the source of an ink definition, R2 S1-43): the address — in `set`; the
    /// Separation base of Indexed and Pattern and Separation of an inline image — in `bases`
    /// without repeats by content.
    fn track(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, inline: bool) {
        self.facts.devicen.track(space);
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
            // Repeat — by address (the space is kept) and consecutively by content (inline images).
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
        // The address is kept only for Separation: `set` is read only by the first registrations of
        // Separation, while `/DeviceRGB cs` gives a new `Arc` for each operator (diff review of
        // part 1, S2).
        if !inline && matches!(space, ColorSpace::Separation { .. }) {
            let address = std::ptr::from_ref(space) as usize;
            self.facts
                .set
                .entry(address)
                .or_insert_with(|| hold.cloned());
        }
    }

    fn font(&mut self, font: &Arc<Font>, context: Context) {
        // The font of a `Tf` whose name is not found is no font of the document (S1-118 D1).
        if font.stands_in() {
            return;
        }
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
            // The object was already a mask: fields — by the role `image`.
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

    /// Mask object of a painted image.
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
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    /// `cs`/`CS`: an installed space (R2 S1-43) — in hidden content too.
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
            Scope::Pattern { .. } => {
                if let Some(screen) = self.screen.as_mut() {
                    screen.enter_cell();
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        match scope {
            Scope::SoftMask { .. } => self.masks = self.masks.saturating_sub(1),
            Scope::Annotation { .. } => self.annotations = self.annotations.saturating_sub(1),
            Scope::Glyph { render: 3 | 7, .. } => self.hidden = self.hidden.saturating_sub(1),
            Scope::Pattern { .. } => {
                if let Some(screen) = self.screen.as_mut() {
                    screen.leave_cell();
                }
            }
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
        // The layer inks count a paint whatever its print state, by the screening's rule (brief
        // S1-259 P2, D5): not in a soft mask, not hidden glyph content, not in a region whose
        // paints are off.
        if self.masks == 0
            && self.hidden == 0
            && let Some(layers) = paint.layers.filter(|layers| layers.drawn)
            && let Some(layered) = self.layered.as_mut()
        {
            layered.paint(paint, layers.groups);
        }
        if !paint.visible {
            return Flow::Continue;
        }
        // A counted event of the screening: not in a soft mask, not hidden glyph content (brief
        // S1-213, D5).
        if self.masks == 0
            && self.hidden == 0
            && let Some(screen) = self.screen.as_mut()
        {
            screen.paint(&mut self.reader, paint);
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
                    // The space of an inline image is parsed on every `BI`: its address is not kept
                    // (`Seen`), the names — anew.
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

/// Family and component count by R5: Indexed and Pattern — the base; Separation and DeviceN —
/// nothing (their names are inks).
pub fn family(space: &ColorSpace) -> Option<(&'static str, u32)> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => family(base),
        ColorSpace::Pattern { base: None }
        | ColorSpace::Separation { .. }
        | ColorSpace::DeviceN { .. } => None,
        other => Some((other.family(), other.components() as u32)),
    }
}

/// The profile object of an `ICCBased` space, Indexed and Pattern expanded to the base as by
/// [`family`]; the alternates are not walked (brief S1-191, D3). A profile with no object number
/// is skipped: a stream is always an indirect object (ISO 32000-2, 7.3.8.1).
fn profile(space: &ColorSpace) -> Option<ObjId> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            profile(base)
        }
        ColorSpace::IccBased {
            profile: Src::Value(value),
            ..
        } => value.id(),
        _ => None,
    }
}

/// The space has ink names: Separation, DeviceN — themselves or as a base.
fn named(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => true,
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => named(base),
        _ => false,
    }
}

/// Painted inks of a space by the plate rule of the interpreter (R3): process — `process` (a
/// `/Components` name of a CMYK `/Process` of an NChannel is the ink of its place, S1-50 C5b);
/// Separation `All` or DeviceN of a single `All` — `all`; prefixes `None` — not inks; the rest,
/// `All` among several names included, — `spot`.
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

/// Font fields (R6).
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

/// Kind of the program in the descriptor: `FontFile` — `Type1`, `FontFile2` — `TrueType`,
/// `FontFile3` — its `/Subtype`.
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

/// Painted image XObject: fields and masks (`/SMask`, `/Mask` stream) with roles.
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
                // `/Mask` as an array — a colour-key mask, it has no object of its own.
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

/// Image fields: sizes and bits — integers of the dictionary; the space — from the interpreter for
/// the role `image`, for a mask — by the dictionary.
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

/// Space of an image of the role `image` (R6).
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

/// Space of a mask by the dictionary: the name or the first element of the `/ColorSpace` array,
/// `/N` for ICCBased.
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
