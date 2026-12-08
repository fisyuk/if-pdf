//! The document registry `Draw` (brief S1-27, R4, R23): colourants and their spaces, form XObjects;
//! a commit is one `Document::batch` transaction, an error rolls back both the document and the
//! registry bindings made by this commit.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_cos::{Bytes, Dict, Name, ObjId, Object, Put, StreamData, Version, Warning};
use ifpdf_model::{Batch, Document};

use ifpdf_cos::write::content::{Operand, Ops};

use crate::canvas::{Canvas, Drawing, Group, GroupSpace, GroupSpec, Kind, Res};
use crate::error::{Error, ErrorKind, limit, unsupported, usage, warning};
use crate::existing;
use crate::ink::{self, Alt, Alternate, IccAlt, Ink};
use crate::limits::DrawLimits;
use crate::pdf::{dict, name};
use crate::version::{self, Feature};

/// The process-wide registry counter: a `Drawing` remembers the number of its `Draw` (R4).
static DRAWS: AtomicU64 = AtomicU64::new(0);

/// A registry colourant.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct InkId {
    pub(crate) draw: u64,
    pub(crate) index: u32,
}

/// A registry colourant set (DeviceN or NChannel).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SetId {
    pub(crate) draw: u64,
    pub(crate) index: u32,
}

/// A registry form: one Form XObject object, repeated only by reference (R12).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct FormId {
    pub(crate) draw: u64,
    pub(crate) index: u32,
}

/// A registry layer (R11): the OCG is written at once on registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct LayerId {
    pub(crate) draw: u64,
    pub(crate) index: u32,
}

/// Drawing colour (R8): in the given space, without conversion.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// `g`/`G`, 0…1.
    Gray(f64),
    /// `rg`/`RG`, 0…1.
    Rgb([f64; 3]),
    /// `k`/`K`, 0…1.
    Cmyk([f64; 4]),
    /// Registry Lab (D50), `cs`/`scn`.
    Lab([f64; 3]),
    /// A colourant with tint 0…1, `cs`/`scn`.
    Ink(InkId, f64),
    /// A set with the tints of the members in order, `cs`/`scn`.
    Set(SetId, Vec<f64>),
    /// A registry ICC profile with values 0…1 per channel, `cs`/`scn` (R15).
    Icc(crate::image::IccId, Vec<f64>),
}

/// Result of a commit: the value and the `draw.*` warnings.
#[derive(Clone, Debug, PartialEq)]
pub struct Committed<T> {
    pub value: T,
    pub warnings: Vec<Warning>,
}

/// A drawing committed without a page (junction with S1-26, R2): the content and the resource
/// dictionary by categories with indirect references: the `Overlay` fields.
#[derive(Clone, Debug, PartialEq)]
pub struct Realized {
    pub content: Vec<u8>,
    pub resources: Dict,
}

#[derive(Clone, Debug)]
pub(crate) struct InkEntry {
    pub(crate) ink: Ink,
    /// A space in the document: its own or a foreign one of the same definition (R8).
    space: Option<ObjId>,
}

#[derive(Clone, Debug)]
pub(crate) struct SetEntry {
    pub(crate) members: Vec<u32>,
    space: Option<ObjId>,
}

/// The registry's ExtGState (R10): the dictionary, the features for the version and the object
/// after the commit.
#[derive(Clone, Debug)]
pub(crate) struct StateEntry {
    dict: Dict,
    features: Vec<Feature>,
    id: Option<ObjId>,
}

/// The registry's form XObject: the object and the transparency group (`Some(cs)` — a form XObject
/// with `/Group`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct FormEntry {
    pub(crate) id: ObjId,
    pub(crate) group: Option<Option<GroupSpace>>,
}

/// A binding 'value → object number' made by a commit: forgotten on an error; for a font, a
/// snapshot of the state before the commit (R17, R23).
#[derive(Clone, Debug)]
pub(crate) enum Bound {
    Ink(u32),
    Set(u32),
    Lab,
    State(u32),
    Font(u32, Box<crate::font::FontLive>),
    Icc(u32),
    Image(u32),
}

/// Registry of one document (R4). It does not hold the document: methods that write
/// objects take `&mut Document`; a call with another document gives `draw.wrong_document`.
#[derive(Debug)]
pub struct Draw {
    pub(crate) id: u64,
    pub(crate) limits: DrawLimits,
    /// Document instance number of the first entry.
    document: Option<u64>,
    pub(crate) inks: Vec<InkEntry>,
    ink_names: BTreeMap<String, u32>,
    pub(crate) sets: Vec<SetEntry>,
    set_keys: BTreeMap<Vec<u32>, u32>,
    lab: Option<ObjId>,
    pub(crate) forms: Vec<FormEntry>,
    states: Vec<StateEntry>,
    /// ExtGState dictionary bytes → entry number: an equal state is one object.
    state_keys: BTreeMap<Vec<u8>, u32>,
    /// OCG objects of the registry layers.
    pub(crate) layers: Vec<ObjId>,
    /// FreeType, at the first font (R16).
    pub(crate) library: Option<ifpdf_freetype::Library>,
    pub(crate) fonts: Vec<crate::font::FontEntry>,
    /// Rebuilt bytes → font number.
    pub(crate) font_keys: BTreeMap<[u8; 32], u32>,
    /// A substitute subset failure (tests).
    pub(crate) subset_fault: Option<(crate::embed::SubsetFault, u16)>,
    /// A substitute subset tag instead of the tag from the hash (tests of tag coincidence).
    pub(crate) tag_fault: Option<String>,
    /// FreeType glyph loads by text as curves (outline cache test).
    pub(crate) outline_loads: usize,
    /// Colourants of a document with a source: read at the first commit (R8).
    existing: Option<existing::Inks>,
    /// ICC profiles (R15) and byte fingerprint → number.
    pub(crate) iccs: Vec<crate::image::IccEntry>,
    pub(crate) icc_keys: BTreeMap<[u8; 32], u32>,
    /// Images (R13, R14) and entry fingerprint → number.
    pub(crate) images: Vec<crate::image::ImageEntry>,
    pub(crate) image_keys: BTreeMap<[u8; 32], u32>,
}

/// An open commit: the transaction handle, warnings, bindings and the version.
pub(crate) struct Commit<'c, 'b> {
    pub(crate) batch: &'c mut Batch<'b>,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) bound: Vec<Bound>,
    version: Option<Version>,
    /// The fonts touched by the commit.
    pub(crate) fonts: std::collections::BTreeSet<u32>,
    /// The fonts for whose embedding ban the commit has already warned.
    pub(crate) licensed: std::collections::BTreeSet<u32>,
}

impl Commit<'_, '_> {
    /// A feature is used: the version is not below its row of the R5 table.
    pub(crate) fn need(&mut self, feature: Feature) {
        self.need_version(version::of(feature));
    }

    /// The version is not below `version` (the ICC profile per Table 67, R5).
    pub(crate) fn need_version(&mut self, version: Version) {
        self.version = Some(self.version.map_or(version, |current| current.max(version)));
    }

    pub(crate) fn add(&mut self, value: Put) -> Result<ObjId, Error> {
        Ok(self.batch.add(value)?)
    }

    pub(crate) fn warn(&mut self, code: &'static str, text: impl Into<String>) {
        self.warnings.push(warning(code, text));
    }
}

impl Draw {
    /// An empty registry.
    pub fn new(limits: DrawLimits) -> Draw {
        Draw {
            id: DRAWS.fetch_add(1, Ordering::Relaxed) + 1,
            limits,
            document: None,
            inks: Vec::new(),
            ink_names: BTreeMap::new(),
            sets: Vec::new(),
            set_keys: BTreeMap::new(),
            lab: None,
            forms: Vec::new(),
            states: Vec::new(),
            state_keys: BTreeMap::new(),
            layers: Vec::new(),
            library: None,
            fonts: Vec::new(),
            font_keys: BTreeMap::new(),
            subset_fault: None,
            tag_fault: None,
            outline_loads: 0,
            existing: None,
            iccs: Vec::new(),
            icc_keys: BTreeMap::new(),
            images: Vec::new(),
            image_keys: BTreeMap::new(),
        }
    }

    pub fn limits(&self) -> &DrawLimits {
        &self.limits
    }

    /// A substitute subset failure on a set with glyph `gid` (A7 tests; the
    /// `testing` feature).
    #[cfg(feature = "testing")]
    pub fn fault_subset(&mut self, fault: Option<(crate::embed::SubsetFault, u16)>) {
        self.subset_fault = fault;
    }

    /// A substitute subset tag: every font first gets `tag` (tests of
    /// tag coincidence, §9.6.4; the `testing` feature).
    #[cfg(feature = "testing")]
    pub fn fault_tag(&mut self, tag: Option<String>) {
        self.tag_fault = tag;
    }

    /// FreeType glyph loads by text as curves since the registry was created (the `testing`
    /// feature).
    #[cfg(feature = "testing")]
    pub fn outline_loads(&self) -> usize {
        self.outline_loads
    }

    /// A canvas: accumulates operators and references to registry entries.
    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas::new(self)
    }

    /// Registers a colourant (R8). The same colourant gives the same `InkId`; the same name with
    /// another
    /// alternate or other values gives `draw.ink_conflict`.
    pub fn ink(&mut self, ink: Ink) -> Result<InkId, Error> {
        ink.check()?;
        if let Ink::Spot {
            alternate: Alternate::Icc(id, values),
            ..
        } = &ink
        {
            let index = self.own_icc(*id)?;
            let channels = self.icc_channels(index)?;
            if values.len() != usize::from(channels) {
                return Err(usage(
                    "draw.icc_channels",
                    format!(
                        "ICC alternate: {} values, the profile has {channels} channels",
                        values.len()
                    ),
                ));
            }
        }
        if let Some(&index) = self.ink_names.get(ink.name()) {
            if self.ink_entry(index)?.ink == ink {
                return Ok(InkId {
                    draw: self.id,
                    index,
                });
            }
            return Err(usage(
                "draw.ink_conflict",
                format!(
                    "colourant {} is already registered with another alternate",
                    ink.name()
                ),
            ));
        }
        if self.inks.len() >= self.limits.inks {
            return Err(limit(
                "draw.inks",
                format!("colourants exceed {}", self.limits.inks),
            ));
        }
        let index = u32::try_from(self.inks.len())
            .map_err(|_| limit("draw.inks", "colourant number is outside u32"))?;
        self.ink_names.insert(ink.name().to_string(), index);
        self.inks.push(InkEntry { ink, space: None });
        Ok(InkId {
            draw: self.id,
            index,
        })
    }

    /// A colourant set (R9): from 1 to 32 members (Annex C), without repeats, without `All` and
    /// `None`; a spot colourant member with a non-CMYK alternate gives `draw.inkset_alternate`.
    pub fn ink_set(&mut self, inks: &[InkId]) -> Result<SetId, Error> {
        if inks.is_empty() || inks.len() > 32 {
            return Err(usage(
                "draw.inkset",
                format!(
                    "the set has {} members: from 1 to 32 are allowed",
                    inks.len()
                ),
            ));
        }
        let mut members = Vec::with_capacity(inks.len());
        for id in inks {
            let index = self.own_ink(*id)?;
            if members.contains(&index) {
                return Err(usage("draw.inkset", "repeated colourant in the set"));
            }
            let ink = &self.ink_entry(index)?.ink;
            if matches!(ink, Ink::All | Ink::None) {
                return Err(usage(
                    "draw.inkset",
                    format!("{} is not allowed in the set (§8.6.6.5)", ink.name()),
                ));
            }
            if ink.cmyk().is_none() {
                return Err(unsupported(
                    "draw.inkset_alternate",
                    format!(
                        "spot colourant {} in a set with a non-CMYK alternate: mixing in another space is not done",
                        ink.name()
                    ),
                ));
            }
            members.push(index);
        }
        if let Some(&index) = self.set_keys.get(&members) {
            return Ok(SetId {
                draw: self.id,
                index,
            });
        }
        let index = u32::try_from(self.sets.len())
            .map_err(|_| limit("draw.inks", "set number is outside u32"))?;
        self.set_keys.insert(members.clone(), index);
        self.sets.push(SetEntry {
            members,
            space: None,
        });
        Ok(SetId {
            draw: self.id,
            index,
        })
    }

    pub(crate) fn ink_entry(&self, index: u32) -> Result<&InkEntry, Error> {
        self.inks
            .get(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "colourant of another registry"))
    }

    fn ink_entry_mut(&mut self, index: u32) -> Result<&mut InkEntry, Error> {
        self.inks
            .get_mut(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "colourant of another registry"))
    }

    pub(crate) fn set_entry(&self, index: u32) -> Result<&SetEntry, Error> {
        self.sets
            .get(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "set of another registry"))
    }

    fn set_entry_mut(&mut self, index: u32) -> Result<&mut SetEntry, Error> {
        self.sets
            .get_mut(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "set of another registry"))
    }

    /// Number of a colourant of this registry.
    pub(crate) fn own_ink(&self, id: InkId) -> Result<u32, Error> {
        if id.draw != self.id || id.index as usize >= self.inks.len() {
            return Err(usage("draw.wrong_draw", "colourant of another registry"));
        }
        Ok(id.index)
    }

    pub(crate) fn own_set(&self, id: SetId) -> Result<u32, Error> {
        if id.draw != self.id || id.index as usize >= self.sets.len() {
            return Err(usage("draw.wrong_draw", "set of another registry"));
        }
        Ok(id.index)
    }

    pub(crate) fn own_form(&self, id: FormId) -> Result<u32, Error> {
        if id.draw != self.id || id.index as usize >= self.forms.len() {
            return Err(usage("draw.wrong_draw", "form of another registry"));
        }
        Ok(id.index)
    }

    pub(crate) fn own_layer(&self, id: LayerId) -> Result<u32, Error> {
        if id.draw != self.id || id.index as usize >= self.layers.len() {
            return Err(usage("draw.wrong_draw", "layer of another registry"));
        }
        Ok(id.index)
    }

    /// An ExtGState by dictionary: the same dictionary is the same entry (R4); the object appears
    /// on commit.
    pub(crate) fn state(&mut self, dict: Dict, features: Vec<Feature>) -> Result<u32, Error> {
        let mut key = Ops::new();
        key.op(&[Operand::Object(&Object::Dict(dict.clone()))], "gs")?;
        let key = key.into_bytes();
        if let Some(&index) = self.state_keys.get(&key) {
            return Ok(index);
        }
        let index = u32::try_from(self.states.len())
            .map_err(|_| limit("draw.states", "ExtGState number is outside u32"))?;
        self.state_keys.insert(key, index);
        self.states.push(StateEntry {
            dict,
            features,
            id: None,
        });
        Ok(index)
    }

    /// A drawing of this registry.
    pub(crate) fn own(&self, drawing: &Drawing) -> Result<(), Error> {
        if drawing.draw != self.id {
            return Err(usage("draw.wrong_draw", "Drawing of another registry"));
        }
        Ok(())
    }

    /// Commit: `f` writes objects through [`Commit`] inside `Document::batch`. On an error the
    /// document is unchanged (the transaction rolls back), the bindings of this commit are
    /// forgotten; the colourants
    /// of an existing document (`scan`) are read before the transaction.
    pub(crate) fn run<T>(
        &mut self,
        doc: &mut Document,
        scan: bool,
        f: impl FnOnce(&mut Draw, &mut Commit<'_, '_>) -> Result<T, Error>,
    ) -> Result<Committed<T>, Error> {
        let instance = doc.instance();
        if self.document.is_some_and(|known| known != instance) {
            return Err(usage(
                "draw.wrong_document",
                "the registry already writes to another document",
            ));
        }
        let mut pending = Vec::new();
        let scanned = scan && doc.store().file().is_some() && self.existing.is_none();
        if scanned {
            let (inks, warnings) = existing::scan(doc, self.limits.icc_bytes);
            self.existing = Some(inks);
            pending = warnings;
        }
        let mut failure = None;
        let mut done = None;
        let mut forget = Vec::new();
        let result = doc.batch(|batch| {
            let mut commit = Commit {
                batch,
                warnings: pending,
                bound: Vec::new(),
                version: None,
                fonts: std::collections::BTreeSet::new(),
                licensed: std::collections::BTreeSet::new(),
            };
            let outcome = f(self, &mut commit).and_then(|value| {
                self.finish_fonts(&mut commit)?;
                Ok(value)
            });
            match outcome {
                Ok(value) => {
                    if let Some(version) = commit.version {
                        commit.batch.require_version(version);
                    }
                    forget = commit.bound;
                    done = Some((value, commit.warnings));
                    Ok(())
                }
                Err(error) => {
                    forget = commit.bound;
                    failure = Some(error);
                    Err(ifpdf_cos::Error::new(
                        ifpdf_cos::ErrorKind::Unsupported,
                        "commit was cancelled",
                    ))
                }
            }
        });
        match (result, done) {
            (Ok(()), Some((value, warnings))) => {
                self.document = Some(instance);
                Ok(Committed { value, warnings })
            }
            (result, _) => {
                self.forget(forget);
                if scanned {
                    self.existing = None;
                }
                Err(match (failure, result) {
                    (Some(error), _) => error,
                    (None, Err(error)) => error.into(),
                    (None, Ok(())) => Error::new(
                        ErrorKind::Pdf(ifpdf_cos::ErrorKind::Unsupported),
                        "draw.internal",
                        "commit without a result",
                    ),
                })
            }
        }
    }

    fn forget(&mut self, bound: Vec<Bound>) {
        for item in bound.into_iter().rev() {
            match item {
                Bound::Ink(index) => {
                    if let Some(entry) = self.inks.get_mut(index as usize) {
                        entry.space = None;
                    }
                }
                Bound::Set(index) => {
                    if let Some(entry) = self.sets.get_mut(index as usize) {
                        entry.space = None;
                    }
                }
                Bound::Lab => self.lab = None,
                Bound::State(index) => {
                    if let Some(entry) = self.states.get_mut(index as usize) {
                        entry.id = None;
                    }
                }
                Bound::Font(index, live) => {
                    if let Some(entry) = self.fonts.get_mut(index as usize) {
                        entry.live = *live;
                    }
                }
                Bound::Icc(index) => self.forget_icc(index),
                Bound::Image(index) => self.forget_image(index),
            }
        }
    }

    /// Resource objects of a drawing and its bytes: the resources are a direct dictionary by
    /// categories
    /// (Table 33), the categories hold indirect references, there are no empty categories (R4).
    pub(crate) fn materialize(
        &mut self,
        c: &mut Commit<'_, '_>,
        drawing: Drawing,
    ) -> Result<(Vec<u8>, Dict), Error> {
        if drawing.ops.len() > self.limits.drawing_bytes {
            return Err(limit(
                "draw.drawing_bytes",
                format!(
                    "the drawing has {} bytes of operators, limit {}",
                    drawing.ops.len(),
                    self.limits.drawing_bytes
                ),
            ));
        }
        c.warnings.extend(drawing.warnings);
        for index in drawing.licensed {
            if c.licensed.insert(index) {
                let name = self.font_entry(index)?.name.clone();
                c.warn(
                    "draw.font_license",
                    format!(
                        "font {name}: embedding is forbidden (fsType), the text is converted to outlines and cannot be extracted"
                    ),
                );
            }
        }
        let mut ops = drawing.ops;
        self.remap_sites(c, &mut ops, &drawing.sites)?;
        let mut groups = drawing.groups;
        let mut categories: BTreeMap<Kind, Vec<(Name, Object)>> = BTreeMap::new();
        for (kind, key, res) in &drawing.order {
            let id = self.object(c, *res, &mut groups)?;
            categories
                .entry(*kind)
                .or_default()
                .push((Name::new(key.clone()), Object::Ref(id)));
        }
        let mut pairs = Vec::new();
        for (kind, entries) in categories {
            pairs.push((
                Name::new(kind.key()),
                Object::Dict(Dict::from_pairs(entries)?),
            ));
        }
        Ok((ops, Dict::from_pairs(pairs)?))
    }

    /// A resource object: written earlier or new.
    fn object(
        &mut self,
        c: &mut Commit<'_, '_>,
        res: Res,
        groups: &mut [Option<Group>],
    ) -> Result<ObjId, Error> {
        match res {
            Res::Ink(index) => self.ink_space(c, index),
            Res::Set(index) => self.set_space(c, index),
            Res::Lab => self.lab(c),
            Res::Form(index) => self
                .forms
                .get(index as usize)
                .map(|form| form.id)
                .ok_or_else(|| usage("draw.wrong_draw", "form of another registry")),
            Res::Layer(index) => self
                .layers
                .get(index as usize)
                .copied()
                .ok_or_else(|| usage("draw.wrong_draw", "layer of another registry")),
            Res::State(index) => self.state_object(c, index),
            Res::Font(index) => self.font_object(c, index),
            Res::Icc(index) => self.icc_space(c, index),
            Res::Image(index) => self.image_object(c, index),
            Res::Group(index) => {
                let group = groups
                    .get_mut(index as usize)
                    .and_then(Option::take)
                    .ok_or_else(|| usage("draw.internal", "group is already written"))?;
                self.write_group(c, group)
            }
        }
    }

    /// An ExtGState object: written earlier or new.
    fn state_object(&mut self, c: &mut Commit<'_, '_>, index: u32) -> Result<ObjId, Error> {
        let entry = self
            .states
            .get(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "ExtGState of another registry"))?;
        c.need(Feature::ExtGState);
        for feature in &entry.features {
            c.need(*feature);
        }
        if let Some(id) = entry.id {
            return Ok(id);
        }
        let dict = entry.dict.clone();
        let id = c.add(Put::Object(Object::Dict(dict)))?;
        if let Some(entry) = self.states.get_mut(index as usize) {
            entry.id = Some(id);
        }
        c.bound.push(Bound::State(index));
        Ok(id)
    }

    /// The registry Lab space: one per document.
    pub(crate) fn lab(&mut self, c: &mut Commit<'_, '_>) -> Result<ObjId, Error> {
        c.need(Feature::Lab);
        c.need(Feature::ColorN);
        if let Some(id) = self.lab {
            return Ok(id);
        }
        let id = c.add(Put::Object(ink::lab_space()?))?;
        self.lab = Some(id);
        c.bound.push(Bound::Lab);
        Ok(id)
    }

    /// Colourant space (R8): its own `[/Separation /name alt f]` or another one of the same
    /// definition in a document with a source.
    pub(crate) fn ink_space(&mut self, c: &mut Commit<'_, '_>, index: u32) -> Result<ObjId, Error> {
        c.need(Feature::Separation);
        let entry = self.ink_entry(index)?;
        if let Some(id) = entry.space {
            return Ok(id);
        }
        let ink = entry.ink.clone();
        // The ICC alternate colour space: the registry's profile — its number of channels and the
        // fingerprint.
        let icc = match &ink {
            Ink::Spot {
                alternate: Alternate::Icc(id, _),
                ..
            } => {
                let index = self.own_icc(*id)?;
                Some((
                    index,
                    IccAlt {
                        channels: self.icc_channels(index)?,
                        digest: self.icc_digest(index)?,
                    },
                ))
            }
            _ => None,
        };
        let def = ink.def(icc.map(|(_, alt)| alt));
        let found = self
            .existing
            .as_ref()
            .and_then(|inks| inks.get(ink.name().as_bytes()))
            .cloned();
        if let Some(found) = found {
            if found.conflict {
                c.warn(
                    "draw.ink_existing",
                    format!(
                        "colourant {}: the document has several different definitions, the check is against the first in page order",
                        ink.name()
                    ),
                );
            }
            match &found.def {
                Some(theirs) if theirs.same(&def) => {
                    if let Some(id) = found.id {
                        self.ink_entry_mut(index)?.space = Some(id);
                        c.bound.push(Bound::Ink(index));
                        return Ok(id);
                    }
                }
                theirs => c.warn(
                    "draw.ink_existing",
                    format!(
                        "colourant {}: the document has another definition ({}), own is {}; its own space is written",
                        ink.name(),
                        theirs
                            .as_ref()
                            .map_or_else(|| "not type 2 with /N 1".to_string(), |d| d.describe()),
                        def.describe()
                    ),
                ),
            }
        }
        let alt = match (&def.alt, icc) {
            (Alt::Device(device), _) => name(*device),
            (Alt::Lab { .. }, _) => Object::Ref(self.lab(c)?),
            (Alt::Icc { .. }, Some((index, _))) => Object::Ref(self.icc_space(c, index)?),
            (Alt::Icc { .. }, None) => {
                return Err(usage("draw.internal", "ICC alternate without a profile"));
            }
        };
        let function = c.add(Put::Object(def.function()?))?;
        let space = c.add(Put::Object(Object::Array(vec![
            name("Separation"),
            name(ink.name()),
            alt,
            Object::Ref(function),
        ])))?;
        self.ink_entry_mut(index)?.space = Some(space);
        c.bound.push(Bound::Ink(index));
        Ok(space)
    }

    /// Colourant set space (R9): DeviceN with a type 4 function; with a process member it is
    /// NChannel. `/Colorants` are references to the spot colourant spaces.
    pub(crate) fn set_space(&mut self, c: &mut Commit<'_, '_>, index: u32) -> Result<ObjId, Error> {
        c.need(Feature::DeviceN);
        let entry = self.set_entry(index)?;
        let members = entry.members.clone();
        let mut process = false;
        for member in &members {
            process |= matches!(self.ink_entry(*member)?.ink, Ink::Process(_));
        }
        if process {
            c.need(Feature::NChannel);
        }
        if let Some(id) = entry.space {
            return Ok(id);
        }
        let mut names = Vec::new();
        let mut cmyk = Vec::new();
        let mut spots = Vec::new();
        for member in &members {
            let ink = self.ink_entry(*member)?.ink.clone();
            names.push(name(ink.name()));
            cmyk.push(ink.cmyk().ok_or_else(|| {
                unsupported(
                    "draw.inkset_alternate",
                    "set spot colourant with a non-CMYK alternate",
                )
            })?);
            if !matches!(ink, Ink::Process(_)) {
                let space = self.ink_space(c, *member)?;
                spots.push((Name::new(ink.name()), Object::Ref(space)));
            }
        }
        let program = ink::program(&cmyk)?;
        let function = c.add(Put::Stream {
            dict: dict(vec![
                ("FunctionType", Object::Int(4)),
                ("Domain", ink::unit_ranges(members.len())?),
                ("Range", ink::unit_ranges(4)?),
            ])?,
            data: StreamData::Plain(Bytes::from(program)),
        })?;
        let colorants = Object::Dict(Dict::from_pairs(spots)?);
        let attributes = if process {
            dict(vec![
                ("Subtype", name("NChannel")),
                ("Colorants", colorants),
                (
                    "Process",
                    Object::Dict(dict(vec![
                        ("ColorSpace", name("DeviceCMYK")),
                        (
                            "Components",
                            Object::Array(vec![
                                name("Cyan"),
                                name("Magenta"),
                                name("Yellow"),
                                name("Black"),
                            ]),
                        ),
                    ])?),
                ),
            ])?
        } else {
            dict(vec![("Colorants", colorants)])?
        };
        let space = c.add(Put::Object(Object::Array(vec![
            name("DeviceN"),
            Object::Array(names),
            name("DeviceCMYK"),
            Object::Ref(function),
            Object::Dict(attributes),
        ])))?;
        self.set_entry_mut(index)?.space = Some(space);
        c.bound.push(Bound::Set(index));
        Ok(space)
    }

    /// The `/Group` dictionary (Table 147): the `/CS` of a device is a name, of ICC a reference to
    /// the `[/ICCBased s]` of a registry profile (R10, R15).
    pub(crate) fn group_dict(
        &mut self,
        c: &mut Commit<'_, '_>,
        spec: &GroupSpec,
    ) -> Result<Dict, Error> {
        let cs = match spec.cs {
            None => None,
            Some(GroupSpace::Icc(id)) => {
                let index = self.own_icc(id)?;
                Some(Object::Ref(self.icc_space(c, index)?))
            }
            Some(space) => space.device().map(name),
        };
        spec.dict(cs)
    }

    /// Number of components of the group space (`/BC` of a mask, Table 144).
    pub(crate) fn group_components(&self, space: GroupSpace) -> Result<usize, Error> {
        Ok(match space {
            GroupSpace::Gray => 1,
            GroupSpace::Rgb => 3,
            GroupSpace::Cmyk => 4,
            GroupSpace::Icc(id) => usize::from(self.icc_channels(self.own_icc(id)?)?),
        })
    }

    /// The transparency group of a drawing is a form (R10).
    fn write_group(&mut self, c: &mut Commit<'_, '_>, group: Group) -> Result<ObjId, Error> {
        c.need(Feature::Form);
        c.need(Feature::Group);
        let (ops, resources) = self.materialize(c, group.drawing)?;
        let mut pairs = vec![
            ("Type", name("XObject")),
            ("Subtype", name("Form")),
            ("BBox", crate::pdf::nums(&group.spec.bbox.values())?),
            ("Resources", Object::Dict(resources)),
        ];
        pairs.push(("Group", Object::Dict(self.group_dict(c, &group.spec)?)));
        c.add(Put::Stream {
            dict: dict(pairs)?,
            data: StreamData::Plain(Bytes::from(ops)),
        })
    }

    /// Commits a drawing without a page (junction with S1-26, R2): resource objects, version;
    /// the content and resources are for the caller (`place` of S1-26).
    pub fn realize(
        &mut self,
        doc: &mut Document,
        drawing: Drawing,
    ) -> Result<Committed<Realized>, Error> {
        self.own(&drawing)?;
        let scan = drawing.inks;
        self.run(doc, scan, |draw, c| {
            let (content, resources) = draw.materialize(c, drawing)?;
            Ok(Realized { content, resources })
        })
    }
}
