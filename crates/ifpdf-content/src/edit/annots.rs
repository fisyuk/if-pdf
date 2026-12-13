//! Document annotations: keep, flatten or remove by subtype (brief S1-57), as the gs 10.08.0
//! `pdfwrite` does with the keys `-dPreserveAnnots`, `-dShowAnnots`, `-dPrinted`,
//! `/PreserveAnnotTypes`, `/ShowAnnotTypes` (measurement `measurements.md` of S1-57 §1–§3).
//!
//! Selection (T1): a subtype in `keep` is kept; otherwise one in `stamp` and visible in `purpose`
//! (T4) is flattened; otherwise it is removed. A popup annotation whose parent goes away is lost by
//! `keep` (T9, §12.5.6.14: 'shall not appear alone'), and the `/Popup` key of a kept parent that
//! points to a popup that went away is removed; the links of a pair where both stayed are not
//! touched. `/AcroForm` is removed as a whole ⇔ `Widget` ∉ `keep` (T3). The operation is over all
//! pages (T2).
//!
//! Flattening (part 2, T5–T8): a visible candidate is judged by the shared placement function
//! [`ifpdf_model::Annotation::placement`]; the appearance is called as a form after the isolated
//! page content, in the order of `/Annots`: `q [/OC /pdfeM BDC] A cm /pdfeN Do [EMC] Q`. What
//! cannot be flattened correctly (T6) refuses the whole operation with a list; an invisible
//! candidate is removed.
//!
//! The verbs are as for [`super::Rewrite`]: [`prepare`] on `&Document` (the choice, all checks and
//! refusals), [`Prepared::commit`] in the caller's transaction without refusals except memory and
//! limits, [`apply`] both in one `edit_pages`. On an error the document is as before.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::write::content::{Operand, Ops};
use ifpdf_model::{
    Body, Bytes, Category, Dict, Document, EditOptions, Error, ErrorKind, Layers, LinkView, Name,
    ObjId, Object, Page, PageEdit, Place, Put, Real, StreamData, Warning,
};

use super::{LEAD, PREFIX, part, plan_pages, taken_names};
use crate::own_run::{Kept, KeptFont, Ready, ReadyKind};
use crate::{Feature, Interpreter, NoSink, Options, Outcome, Sink};

pub use ifpdf_model::Purpose;
pub use unlink::{Unlink, Unlinked, unlink};

mod unlink;

/// The subtypes: all, none or a list (`Name` without `/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Types {
    All,
    None,
    Only(BTreeSet<Name>),
}

impl Types {
    /// Whether the subtype is included.
    pub fn contains(&self, subtype: &Name) -> bool {
        match self {
            Types::All => true,
            Types::None => false,
            Types::Only(names) => names.contains(subtype),
        }
    }
}

/// What to do with the annotations of all pages of the document (T1, T2). There is no default
/// (decision 2026-12-02): the gs mode is [`Annotations::gs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotations {
    /// They stay annotations.
    pub keep: Types,
    /// Of the rest, those visible in `purpose` are flattened; the others are removed.
    pub stamp: Types,
    /// The visibility mode of the candidates for flattening (T4).
    pub purpose: Purpose,
}

/// The values of the gs keys; without a key, the gs default: `-dPreserveAnnots=true`,
/// `-dShowAnnots=true`, `-dPrinted=true`, without `/PreserveAnnotTypes` and `/ShowAnnotTypes` (the
/// gs documentation `VectorDevices.html`, `Use.html`; measurement §1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GsKeys {
    pub preserve: bool,
    pub show: bool,
    pub printed: bool,
    pub preserve_types: Option<Vec<Name>>,
    pub show_types: Option<Vec<Name>>,
}

impl Default for GsKeys {
    fn default() -> Self {
        GsKeys {
            preserve: true,
            show: true,
            printed: true,
            preserve_types: None,
            show_types: None,
        }
    }
}

/// Set D: the subtypes that the gs 10.08.0 `pdfwrite` keeps as annotations without
/// `/PreserveAnnotTypes` (measurement `measurements.md` of S1-57 §1 item 1).
pub const GS_KEPT: [&str; 18] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Ink",
    "FileAttachment",
    "Sound",
    "Popup",
    "Movie",
    "TrapNet",
];

impl Annotations {
    /// The gs mode (T12): `show = false` gives `keep: None, stamp: None`; otherwise `keep` is
    /// `preserve_types` without `Widget` (gs never preserves a widget, §1 item 7) or [`GS_KEPT`],
    /// and with `preserve = false` it is `None`; `stamp` is `show_types` or `All`; `purpose` is
    /// `Print` with `printed`, otherwise `View`.
    pub fn gs(keys: &GsKeys) -> Annotations {
        let purpose = if keys.printed {
            Purpose::Print
        } else {
            Purpose::View
        };
        if !keys.show {
            return Annotations {
                keep: Types::None,
                stamp: Types::None,
                purpose,
            };
        }
        let keep = if keys.preserve {
            Types::Only(match &keys.preserve_types {
                Some(names) => names
                    .iter()
                    .filter(|name| name.as_bytes() != b"Widget")
                    .cloned()
                    .collect(),
                None => GS_KEPT.iter().map(|name| Name::new(*name)).collect(),
            })
        } else {
            Types::None
        };
        let stamp = match &keys.show_types {
            Some(names) => Types::Only(names.iter().cloned().collect()),
            None => Types::All,
        };
        Annotations {
            keep,
            stamp,
            purpose,
        }
    }
}

/// The result of the operation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Kept as annotations, by subtype (by the elements of `/Annots`). With `keep: All` the
    /// operation is empty and does not count: the report is empty.
    pub kept: BTreeMap<Name, usize>,
    /// The appearance is flattened.
    pub stamped: BTreeMap<Name, usize>,
    /// Nothing to flatten: empty, or an appearance of zero area.
    pub stamped_empty: BTreeMap<Name, usize>,
    /// Removed without an appearance.
    pub dropped: BTreeMap<Name, usize>,
    /// `/AcroForm` is removed (T3).
    pub acroform_removed: bool,
    /// The pages with changed content (by flattening): `/LastModified` is set for them by
    /// [`Prepared::commit`] itself, and with [`Prepared::commit_untouched`] by the caller. An edit
    /// of `/Annots` alone does not change the content: the pages where the candidates were only
    /// removed or gave `stamped_empty` are not included.
    pub pages: Vec<usize>,
    /// At least one annotation was removed or flattened, or `/AcroForm` was removed: the caller
    /// does not write what is unreachable, `SaveOptions { strip_unreachable: true, .. }` (T11).
    pub content_removed: bool,
    /// The `annots.*` warnings.
    pub warnings: Vec<Warning>,
}

/// The prepared operation ([`prepare`]): written by [`Prepared::commit`] in the caller's
/// transaction.
#[derive(Debug, Default)]
pub struct Prepared {
    /// The new `/Annots` of the pages where it changes: the page number and the elements.
    annots: Vec<(usize, Vec<Object>)>,
    /// Kept indirect parents whose popup annotation went away: remove `/Popup` (T9).
    unlink: BTreeSet<ObjId>,
    /// The catalog, if `/AcroForm` is removed.
    acroform: Option<ObjId>,
    /// The pages with flattening, in order.
    stamps: Vec<PageStamps>,
    /// The appearance streams without `/Subtype` (T8).
    subtype: BTreeSet<ObjId>,
    report: Report,
}

/// Flattening of a page: the isolation plan, the taken names, the calls of appearances.
#[derive(Debug)]
struct PageStamps {
    number: usize,
    prefix: bool,
    tail: Vec<u8>,
    /// The taken `/XObject` names (the plan) and `/Properties` names (`taken_names`).
    avoid: BTreeSet<Name>,
    calls: Vec<Call>,
}

/// A flattened annotation in the page content, inside `q … Q` and its `/OC` marked-content
/// wrapper.
#[derive(Debug)]
struct Call {
    drawn: Drawn,
    /// The `/OC` of the annotation ([`ifpdf_model::Annotation::stamp_oc`]).
    oc: Option<Object>,
}

/// What a [`Call`] writes.
#[derive(Debug)]
enum Drawn {
    /// The appearance form with the matrix A (§12.5.5).
    Form { appearance: ObjId, matrix: [f64; 6] },
    /// The border of a `Link` without `/AP`, the twin operators inline
    /// ([`ifpdf_model::LinkBorder::content`]; brief S1-156, D6).
    Border(String),
    /// An own appearance the census run drew, a new form called with the identity matrix (brief
    /// S1-179 P2, D10).
    Own(Box<OwnForm>),
}

/// The new form of an own appearance (brief S1-179 P2, D10): the pieces in order, each in the
/// initial graphics state (`q … Q`), in the page's default user space as the run draws them.
#[derive(Debug)]
struct OwnForm {
    content: Vec<u8>,
    bbox: ifpdf_model::Rect,
    /// `/ExtGState`: the opacity of a piece (`/CA`, `/ca`), the Multiply compositing of a group.
    states: Vec<(Name, Dict)>,
    /// The transparency group forms of the grouped pieces: name, `/BBox`, content.
    groups: Vec<(Name, [f64; 4], Vec<u8>)>,
    /// `/Font`, one per text piece.
    fonts: Vec<(Name, OwnFont)>,
}

/// A font of an [`OwnForm`]'s `/Font`.
#[derive(Debug)]
enum OwnFont {
    /// A font dictionary of the document: a reference, or a direct dictionary as found.
    Found(Object),
    /// A new non-embedded simple font of a name ([`KeptFont::Named`]) and its font descriptor,
    /// written as a new object (ISO 32000-2 Table 109: an indirect reference).
    Named { font: Dict, descriptor: Dict },
}

/// The font descriptor values of a font of a name (brief S1-179 P2, D10; coordinator decision on
/// the named font): the published metrics of the font `/BaseFont` names (ISO 32000-2 §9.8), not
/// of a program a reader substitutes. From Adobe's Core 14 AFM files, version 002.000
/// (`Helvetica.afm`, `Times-Bold.afm`): `FontBBox`, `Ascender`, `Descender`, `CapHeight`,
/// `XHeight`, and `StdVW` as `/StemV`; `/ItalicAngle` 0. `/Flags` by Table 121: Nonsymbolic (32),
/// with Serif (2) for Times-Bold.
struct Metrics {
    name: &'static str,
    flags: i64,
    bbox: [i64; 4],
    ascent: i64,
    descent: i64,
    cap_height: i64,
    x_height: i64,
    stem_v: i64,
}

/// The fonts of a name an own appearance uses ([`crate::own_run::Source::Named`]).
const NAMED: [Metrics; 2] = [
    Metrics {
        name: "Helvetica",
        flags: 32,
        bbox: [-166, -225, 1000, 931],
        ascent: 718,
        descent: -207,
        cap_height: 718,
        x_height: 523,
        stem_v: 88,
    },
    Metrics {
        name: "Times-Bold",
        flags: 34,
        bbox: [-168, -218, 1000, 935],
        ascent: 683,
        descent: -217,
        cap_height: 676,
        x_height: 461,
        stem_v: 139,
    },
];

/// The descriptor values of the font of the name `name`.
fn metrics(name: &str) -> Option<&'static Metrics> {
    NAMED.iter().find(|metrics| metrics.name == name)
}

/// The non-embedded simple font of `metrics`' name as the run read it (brief S1-179 P2, D10): no
/// `/Encoding`, so its built-in one, as the run's synthetic dictionary of the name; `/FirstChar`,
/// `/LastChar` and `/Widths` of the widths the run used (0 for the codes between), and a
/// descriptor with Table 120's required keys.
fn named_font(metrics: &Metrics, widths: &BTreeMap<u8, f64>) -> OwnFont {
    let name = |text: &str| Object::Name(Name::new(text));
    let first = widths.keys().next().copied().unwrap_or(0);
    let last = widths.keys().next_back().copied().unwrap_or(first);
    let mut font = Dict::default();
    font.insert(Name::new("Type"), name("Font"));
    font.insert(Name::new("Subtype"), name("Type1"));
    font.insert(Name::new("BaseFont"), name(metrics.name));
    font.insert(Name::new("FirstChar"), Object::Int(i64::from(first)));
    font.insert(Name::new("LastChar"), Object::Int(i64::from(last)));
    font.insert(
        Name::new("Widths"),
        Object::Array(
            (first..=last)
                .map(|code| number(widths.get(&code).copied().unwrap_or(0.0)))
                .collect(),
        ),
    );
    let mut descriptor = Dict::default();
    descriptor.insert(Name::new("Type"), name("FontDescriptor"));
    descriptor.insert(Name::new("FontName"), name(metrics.name));
    descriptor.insert(Name::new("Flags"), Object::Int(metrics.flags));
    descriptor.insert(
        Name::new("FontBBox"),
        Object::Array(
            metrics
                .bbox
                .iter()
                .map(|value| Object::Int(*value))
                .collect(),
        ),
    );
    for (key, value) in [
        ("ItalicAngle", 0),
        ("Ascent", metrics.ascent),
        ("Descent", metrics.descent),
        ("CapHeight", metrics.cap_height),
        ("XHeight", metrics.x_height),
        ("StemV", metrics.stem_v),
    ] {
        descriptor.insert(Name::new(key), Object::Int(value));
    }
    OwnFont::Named { font, descriptor }
}

impl Prepared {
    /// Nothing to change.
    pub fn is_empty(&self) -> bool {
        self.annots.is_empty()
            && self.unlink.is_empty()
            && self.acroform.is_none()
            && self.stamps.is_empty()
            && self.subtype.is_empty()
    }

    /// The write in the caller's transaction: the objects are re-read from it and edited by the
    /// difference (the pages' `/Annots`, the parents' `/Popup`, the catalog's `/AcroForm`);
    /// `/LastModified` is one `touch_contents` of the pages [`Report::pages`].
    pub fn commit(self, edit: &mut PageEdit<'_>, options: &EditOptions) -> Result<Report, Error> {
        let mut report = self.write(edit)?;
        if !report.pages.is_empty() {
            let touched = edit.touch_contents(&report.pages, &[], options)?;
            report.warnings.extend(touched.warnings);
        }
        Ok(report)
    }

    /// The same without `/LastModified`: the pages are in [`Report::pages`], the caller sets the
    /// date (`run` of S1-52, one `touch_contents` for all steps).
    pub fn commit_untouched(self, edit: &mut PageEdit<'_>) -> Result<Report, Error> {
        self.write(edit)
    }

    fn write(self, edit: &mut PageEdit<'_>) -> Result<Report, Error> {
        if self.is_empty() {
            return Ok(self.report);
        }
        for (page, items) in self.annots {
            edit.set_annots(page, items)?;
        }
        for id in &self.unlink {
            edit.batch().edit(*id, |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.remove(b"Popup");
                }
                Ok(())
            })?;
        }
        if let Some(root) = self.acroform {
            edit.batch().edit(root, |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.remove(b"AcroForm");
                }
                Ok(())
            })?;
        }
        // T8: `Do` requires `/Subtype /Form` (§8.10.1, Table 93).
        for id in &self.subtype {
            edit.batch().edit(*id, |put| {
                if let Put::Stream { dict, .. } = put {
                    dict.insert(Name::new("Subtype"), Object::Name(Name::new("Form")));
                    if !dict.contains_key(b"Type") {
                        dict.insert(Name::new("Type"), Object::Name(Name::new("XObject")));
                    }
                }
                Ok(())
            })?;
        }
        let mut parts = BTreeMap::new();
        for page in &self.stamps {
            let mut list = Vec::new();
            if page.prefix {
                list.push(part(edit, &mut parts, PREFIX.to_vec())?);
            }
            list.extend(edit.contents(page.number)?);
            if !page.tail.is_empty() {
                let mut tail = LEAD.to_vec();
                tail.extend_from_slice(&page.tail);
                list.push(part(edit, &mut parts, tail)?);
            }
            // The new page resources accumulate in the order of the calls and are written by one
            // edit (`add_resources`: the same names as one by one, without quadratic growth). An
            // appearance and a layer by reference go by object number; a direct `/OC` dictionary by
            // linear search.
            let mut wanted: Vec<(Category, Object, Option<Name>)> = Vec::new();
            let mut forms: BTreeMap<ObjId, usize> = BTreeMap::new();
            let mut layers: BTreeMap<ObjId, usize> = BTreeMap::new();
            let mut direct: Vec<(Object, usize)> = Vec::new();
            let mut slots: Vec<(Option<usize>, Option<usize>)> =
                Vec::with_capacity(page.calls.len());
            for call in &page.calls {
                let form = match &call.drawn {
                    Drawn::Form { appearance, .. } => {
                        Some(*forms.entry(*appearance).or_insert_with(|| {
                            wanted.push((Category::XObject, Object::Ref(*appearance), None));
                            wanted.len() - 1
                        }))
                    }
                    Drawn::Border(_) => None,
                    Drawn::Own(own) => {
                        let id = add_own(edit, own)?;
                        wanted.push((Category::XObject, Object::Ref(id), None));
                        Some(wanted.len() - 1)
                    }
                };
                let layer = match &call.oc {
                    None => None,
                    Some(Object::Ref(id)) => Some(*layers.entry(*id).or_insert_with(|| {
                        wanted.push((Category::Properties, Object::Ref(*id), None));
                        wanted.len() - 1
                    })),
                    Some(other) => Some(match direct.iter().find(|(value, _)| value == other) {
                        Some((_, slot)) => *slot,
                        None => {
                            wanted.push((Category::Properties, other.clone(), None));
                            direct.push((other.clone(), wanted.len() - 1));
                            wanted.len() - 1
                        }
                    }),
                };
                slots.push((form, layer));
            }
            let names = edit.add_resources(page.number, wanted, &page.avoid)?;
            let named = |slot: usize| {
                // `add_resources` gives a name to every element: the branch is unreachable.
                names.get(slot).ok_or_else(|| {
                    Error::new(
                        ErrorKind::Unsupported,
                        format!("page {}: resource without a name", page.number),
                    )
                })
            };
            let mut bytes = LEAD.to_vec();
            for (call, (form, layer)) in page.calls.iter().zip(&slots) {
                let mut ops = Ops::new();
                ops.op(&[], "q")?;
                if let Some(layer) = layer {
                    let property = named(*layer)?;
                    ops.op(
                        &[Operand::Name(b"OC"), Operand::Name(property.as_bytes())],
                        "BDC",
                    )?;
                }
                match &call.drawn {
                    Drawn::Form { matrix, .. } => {
                        // A form call always has its slot: no slot is no name.
                        let name = named(form.unwrap_or(usize::MAX))?;
                        ops.op(&matrix.map(Operand::Num), "cm")?;
                        ops.op(&[Operand::Name(name.as_bytes())], "Do")?;
                        bytes.extend_from_slice(ops.as_bytes());
                    }
                    Drawn::Own(_) => {
                        let name = named(form.unwrap_or(usize::MAX))?;
                        ops.op(&[Operand::Name(name.as_bytes())], "Do")?;
                        bytes.extend_from_slice(ops.as_bytes());
                    }
                    // The twin operators in the page resources, as the render runs them.
                    Drawn::Border(text) => {
                        bytes.extend_from_slice(ops.as_bytes());
                        bytes.extend_from_slice(text.as_bytes());
                        bytes.push(b'\n');
                    }
                }
                let mut ops = Ops::new();
                if layer.is_some() {
                    ops.op(&[], "EMC")?;
                }
                ops.op(&[], "Q")?;
                bytes.extend_from_slice(ops.as_bytes());
            }
            list.push(part(edit, &mut parts, bytes)?);
            edit.set_contents(page.number, &list)?;
        }
        Ok(self.report)
    }
}

/// A number of a written dictionary: an integer as such.
fn number(value: f64) -> Object {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return Object::Int(value as i64);
    }
    match Real::new(value) {
        Ok(real) => Object::Real(real),
        Err(_) => Object::Int(0),
    }
}

/// A form XObject dictionary of `bbox` (§8.10.2, Table 93).
fn form_dict(bbox: [f64; 4]) -> Dict {
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), Object::Name(Name::new("XObject")));
    dict.insert(Name::new("Subtype"), Object::Name(Name::new("Form")));
    dict.insert(
        Name::new("BBox"),
        Object::Array(bbox.iter().map(|value| number(*value)).collect()),
    );
    dict
}

/// The objects of `own`: its group forms, then the form; the form's number.
fn add_own(edit: &mut PageEdit<'_>, own: &OwnForm) -> Result<ObjId, Error> {
    let mut resources = Dict::default();
    let mut xobjects = Dict::default();
    for (name, bbox, content) in &own.groups {
        // A non-isolated, non-knockout transparency group (§11.6.6, Table 94), its initial blend
        // mode Multiply as the run enters it (`own_run::enter`).
        let mut group = Dict::default();
        group.insert(Name::new("S"), Object::Name(Name::new("Transparency")));
        group.insert(Name::new("I"), Object::Bool(false));
        group.insert(Name::new("K"), Object::Bool(false));
        let mut multiply = Dict::default();
        multiply.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
        multiply.insert(Name::new("BM"), Object::Name(Name::new("Multiply")));
        let mut states = Dict::default();
        states.insert(Name::new("M"), Object::Dict(multiply));
        let mut inner = Dict::default();
        inner.insert(Name::new("ExtGState"), Object::Dict(states));
        let mut dict = form_dict(*bbox);
        dict.insert(Name::new("Group"), Object::Dict(group));
        dict.insert(Name::new("Resources"), Object::Dict(inner));
        let id = edit.batch().add(Put::Stream {
            dict,
            data: StreamData::Plain(Bytes::from(content.clone())),
        })?;
        xobjects.insert(name.clone(), Object::Ref(id));
    }
    let mut states = Dict::default();
    for (name, state) in &own.states {
        states.insert(name.clone(), Object::Dict(state.clone()));
    }
    let mut fonts = Dict::default();
    for (name, font) in &own.fonts {
        let font = match font {
            OwnFont::Found(font) => font.clone(),
            OwnFont::Named { font, descriptor } => {
                let id = edit
                    .batch()
                    .add(Put::Object(Object::Dict(descriptor.clone())))?;
                let mut font = font.clone();
                font.insert(Name::new("FontDescriptor"), Object::Ref(id));
                Object::Dict(font)
            }
        };
        fonts.insert(name.clone(), font);
    }
    for (key, value) in [
        ("ExtGState", states),
        ("XObject", xobjects),
        ("Font", fonts),
    ] {
        if !value.is_empty() {
            resources.insert(Name::new(key), Object::Dict(value));
        }
    }
    let bbox = &own.bbox;
    let mut dict = form_dict([bbox.left, bbox.bottom, bbox.right, bbox.top]);
    dict.insert(Name::new("Resources"), Object::Dict(resources));
    edit.batch().add(Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(own.content.clone())),
    })
}

/// The form of a kept drawing (brief S1-179 P2, D10): each piece in the initial graphics state; a
/// plain or text piece its content, its opacity by an `ExtGState`, a text piece's font and size by
/// `Tf` first (the run sets them in the initial state); a grouped piece a transparency group form,
/// composited by Multiply where the builder says so. Its `/BBox` is `media`: the run does not clip
/// an own drawing.
fn own_form(pieces: &[Ready], fonts: &[KeptFont], media: ifpdf_model::Rect) -> OwnForm {
    let mut form = OwnForm {
        content: Vec::new(),
        bbox: media,
        states: Vec::new(),
        groups: Vec::new(),
        fonts: Vec::new(),
    };
    let mut alphas: Vec<u64> = Vec::new();
    let mut fonts = fonts.iter();
    let mut state = |form: &mut OwnForm, alpha: Option<f64>| -> String {
        let Some(alpha) = alpha else {
            return String::new();
        };
        let index = match alphas.iter().position(|bits| *bits == alpha.to_bits()) {
            Some(index) => index,
            None => {
                let mut dict = Dict::default();
                dict.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
                dict.insert(Name::new("CA"), number(alpha));
                dict.insert(Name::new("ca"), number(alpha));
                form.states
                    .push((Name::new(format!("A{}", alphas.len())), dict));
                alphas.push(alpha.to_bits());
                alphas.len() - 1
            }
        };
        format!("/A{index} gs ")
    };
    for piece in pieces {
        let mut out = String::from("q ");
        match &piece.kind {
            ReadyKind::Plain => {
                out.push_str(&state(&mut form, piece.opacity));
                out.push_str(&piece.text);
            }
            ReadyKind::Text { size, widths, .. } => {
                out.push_str(&state(&mut form, piece.opacity));
                let name = format!("F{}", form.fonts.len());
                let font = match fonts.next() {
                    Some(KeptFont::Found(font)) => OwnFont::Found(font.clone()),
                    Some(KeptFont::Named(named)) => match metrics(named) {
                        Some(metrics) => named_font(metrics, widths),
                        // `choose` refuses a font of a name without metrics before this.
                        None => OwnFont::Found(Object::Null),
                    },
                    None => OwnFont::Found(Object::Null),
                };
                out.push_str(&format!("/{name} {} Tf ", crate::own_number(*size)));
                form.fonts.push((Name::new(name), font));
                out.push_str(&piece.text);
            }
            ReadyKind::Group { bbox, multiply } => {
                if *multiply {
                    let name = Name::new("Multiply");
                    if !form.states.iter().any(|(key, _)| *key == name) {
                        let mut dict = Dict::default();
                        dict.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
                        dict.insert(Name::new("BM"), Object::Name(Name::new("Multiply")));
                        form.states.push((name, dict));
                    }
                    out.push_str("/Multiply gs ");
                }
                let name = format!("G{}", form.groups.len());
                out.push_str(&format!("/{name} Do"));
                let content = format!("/M gs\n{}\n", piece.text).into_bytes();
                form.groups.push((Name::new(name), *bbox, content));
            }
        }
        out.push_str("\nQ\n");
        form.content.extend_from_slice(out.as_bytes());
    }
    form
}

/// The run's notes at the annotation `here`: its warnings, then its `pdf.gs_repair` notes.
fn at(run: &Outcome, here: ObjId) -> impl Iterator<Item = Warning> + '_ {
    run.warnings
        .iter()
        .chain(&run.repairs)
        .filter(move |note| note.object == Some(here))
        .cloned()
}

/// [`prepare`] and [`Prepared::commit`] in one `edit_pages`; an empty operation does not touch the
/// document.
pub fn apply(
    doc: &mut Document,
    plan: &Annotations,
    options: &EditOptions,
) -> Result<Report, Error> {
    let prepared = prepare(doc, plan, options)?;
    if prepared.is_empty() {
        return Ok(prepared.report);
    }
    doc.edit_pages(|edit| prepared.commit(edit, options))
}

/// An error with the operation code at the start of the text.
fn error(kind: ErrorKind, code: &str, object: Option<ObjId>, message: impl AsRef<str>) -> Error {
    Error {
        kind,
        message: format!("{code}: {}", message.as_ref()),
        object,
        offset: None,
    }
}

fn warning(code: &'static str, object: Option<ObjId>, text: String) -> Warning {
    Warning {
        code,
        text,
        object,
        offset: None,
    }
}

/// How many lines of the refusal list to show.
const LISTED: usize = 50;

/// An element of `/Annots`, read raw.
struct Item {
    /// The element as in the array.
    object: Object,
    /// The object number of the annotation (the element is a reference).
    id: Option<ObjId>,
    /// `None` is not an annotation dictionary: it stays as it was.
    entry: Option<Entry>,
}

/// An annotation dictionary: what the selection needs.
struct Entry {
    /// `None`: absent or not a name, under a plan where the type decides nothing.
    subtype: Option<Name>,
    /// `/Parent` is a reference to a dictionary.
    parent: Option<ObjId>,
    /// `/Popup` is a reference.
    popup: Option<ObjId>,
}

/// The fate of an element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fate {
    /// Not an annotation: it stays.
    Other,
    Keep,
    /// A candidate for flattening (visibility is by the page model).
    Candidate,
    /// The appearance is flattened.
    Stamp,
    /// Nothing to flatten (T6): it leaves `/Annots`.
    Empty,
    Drop,
}

/// A page: the elements of `/Annots` and their fates.
struct PageItems {
    number: usize,
    /// The object number of the page; `None` is a direct dictionary in `/Kids`.
    id: Option<ObjId>,
    items: Vec<Item>,
}

/// Everything before the transaction: the choice by T1 with T9, reading the model on the pages with
/// flattening candidates, refusals, `/AcroForm` (T3), warnings (T3, T10). The document does not
/// change; on an error there are no edits.
///
/// `options.modified` is handled by `touch_contents` in [`Prepared::commit`]; `/PieceInfo` and the
/// trailer `/Info` are checked here.
pub fn prepare(
    doc: &Document,
    plan: &Annotations,
    options: &EditOptions,
) -> Result<Prepared, Error> {
    prepare_gauged(doc, plan, options, None)
}

/// [`prepare`] with a glyph gauge (brief S1-179 P2, D10): the census lays out the text of own
/// appearances with `gauge` ([`crate::Sink::marked`], [`crate::Sink::width`] as the render device
/// answers them), so a drawing with text is flattened. Without one (`None`, and [`prepare`]) such
/// a drawing refuses with `annots.own_view`.
pub fn prepare_gauged(
    doc: &Document,
    plan: &Annotations,
    options: &EditOptions,
    gauge: Option<&mut dyn Sink>,
) -> Result<Prepared, Error> {
    let _ = options;
    if plan.keep == Types::All {
        // Everything stays, `Widget` ∈ keep: `/AcroForm` is not touched.
        return Ok(Prepared::default());
    }
    let popup = Name::new("Popup");
    // Pass 1: the raw elements of all pages; the annotation subtypes by number (the T9 parents).
    let mut pages = Vec::with_capacity(doc.page_count());
    let mut subtypes: BTreeMap<ObjId, Name> = BTreeMap::new();
    let mut occurrences: BTreeMap<ObjId, usize> = BTreeMap::new();
    let mut others = 0usize;
    // `/Subtype` decides nothing when no type is kept or flattened (S1-134 D6).
    let typeless = plan.keep == Types::None && plan.stamp == Types::None;
    for number in 1..=doc.page_count() {
        // The page dictionary without the page model: the operation needs only `/Annots` here
        // (S1-134 D5); a page with a flattening candidate is read by the model in `choose`.
        let (dict, id, holder) = page_dict_of(doc, number)?;
        if let Some(id) = id {
            *occurrences.entry(id).or_default() += 1;
        }
        let items = raw_items(doc, dict.get(b"Annots"), holder, number, typeless)?;
        for item in &items {
            match (&item.entry, item.id) {
                (Some(entry), Some(id)) => {
                    if let Some(subtype) = &entry.subtype {
                        subtypes.insert(id, subtype.clone());
                    }
                }
                (None, _) => others += 1,
                _ => {}
            }
        }
        pages.push(PageItems { number, id, items });
    }
    // Pass 2: the fates by T1 with T9; the candidates are by the model of their own page.
    let mut fates: Vec<Vec<Fate>> = Vec::with_capacity(pages.len());
    let mut refusals: Vec<(&'static str, String)> = Vec::new();
    let mut report = Report::default();
    let mut ctx = Context::new(doc);
    ctx.gauge = gauge;
    let mut stamping: Vec<(usize, Vec<Call>)> = Vec::new();
    for page in &pages {
        let mut by_popup: BTreeMap<ObjId, usize> = BTreeMap::new();
        for (index, item) in page.items.iter().enumerate() {
            if let Some(target) = item.entry.as_ref().and_then(|entry| entry.popup) {
                by_popup.entry(target).or_insert(index);
            }
        }
        let mut row = Vec::with_capacity(page.items.len());
        for item in &page.items {
            let Some(entry) = &item.entry else {
                row.push(Fate::Other);
                continue;
            };
            // No type: only under a plan that keeps and flattens none, so it leaves.
            let Some(subtype) = &entry.subtype else {
                row.push(Fate::Drop);
                continue;
            };
            let mut kept = plan.keep.contains(subtype);
            if kept && *subtype == popup {
                // The parent is by `/Parent`; without it, the page annotation whose `/Popup` points
                // at it; a parent outside `/Annots` does not leave by the operation.
                let parent = match entry.parent {
                    Some(parent) => subtypes.get(&parent),
                    None => item
                        .id
                        .and_then(|me| by_popup.get(&me))
                        .and_then(|at| page.items.get(*at))
                        .and_then(|other| other.entry.as_ref())
                        .and_then(|other| other.subtype.as_ref()),
                };
                if parent.is_some_and(|parent| !plan.keep.contains(parent)) {
                    kept = false;
                }
            }
            row.push(if kept {
                Fate::Keep
            } else if plan.stamp.contains(subtype) {
                Fate::Candidate
            } else {
                Fate::Drop
            });
        }
        if row.contains(&Fate::Candidate) {
            let calls = choose(doc, page, plan.purpose, &mut row, &mut ctx, &mut refusals)?;
            if !calls.is_empty() {
                stamping.push((page.number, calls));
            }
        }
        fates.push(row);
    }
    // The isolation plan and the taken names of the pages with flattening (T7).
    let mut stamps = Vec::with_capacity(stamping.len());
    for (number, calls) in stamping {
        let isolation = match plan_pages(doc, &[number], true, true) {
            Ok(mut plans) if plans.len() == 1 => plans.remove(0),
            Ok(plans) => {
                return Err(error(
                    ErrorKind::Unsupported,
                    "annots.internal",
                    None,
                    format!(
                        "page {number}: isolation plan: one plan expected, got {}",
                        plans.len()
                    ),
                ));
            }
            Err(failure) if failure.kind == ErrorKind::Unsupported => {
                refusals.push((
                    "annots.isolate",
                    format!("page {number}: isolation plan: {}", failure.message),
                ));
                continue;
            }
            Err(failure) => return Err(on_page(failure, number)),
        };
        let mut avoid = isolation.taken;
        avoid.extend(
            taken_names(doc, &[number])?
                .into_iter()
                .filter(|(category, _)| *category == Category::Properties)
                .map(|(_, name)| name),
        );
        report.warnings.extend(isolation.warnings);
        stamps.push(PageStamps {
            number,
            prefix: isolation.prefix,
            tail: isolation.tail,
            avoid,
            calls,
        });
    }
    if !refusals.is_empty() {
        let total = refusals.len();
        let code = refusals
            .first()
            .map_or("annots.unsupported", |(code, _)| *code);
        let mut text = format!(
            "annotations cannot be flattened correctly (brief S1-57, T6), the document is unchanged; refusals: {total}"
        );
        for (each, line) in refusals.iter().take(LISTED) {
            text.push('\n');
            text.push_str(each);
            text.push_str(": ");
            text.push_str(line);
        }
        if total > LISTED {
            text.push_str(&format!("\n… and {} more", total - LISTED));
        }
        return Err(error(ErrorKind::Unsupported, code, None, text));
    }
    if !stamps.is_empty() {
        touch_ready(doc, &stamps)?;
    }
    // The leaving and the kept numbers: the `/Popup` of a kept parent is removed if its popup
    // annotation left and stayed nowhere (T9).
    let mut leaving: BTreeSet<ObjId> = BTreeSet::new();
    let mut staying: BTreeSet<ObjId> = BTreeSet::new();
    for (page, row) in pages.iter().zip(&fates) {
        for (item, fate) in page.items.iter().zip(row) {
            if let Some(id) = item.id {
                match fate {
                    Fate::Keep => {
                        staying.insert(id);
                    }
                    Fate::Drop | Fate::Candidate | Fate::Stamp | Fate::Empty => {
                        leaving.insert(id);
                    }
                    Fate::Other => {}
                }
            }
        }
    }
    let gone = |target: ObjId| leaving.contains(&target) && !staying.contains(&target);
    let mut prepared = Prepared::default();
    // The dictionaries with no type that leave (S1-134 D6): counted under no subtype.
    let mut untyped = 0usize;
    for (page, row) in pages.into_iter().zip(fates) {
        let mut changed = false;
        let mut items = Vec::with_capacity(page.items.len());
        for (item, fate) in page.items.into_iter().zip(row) {
            let subtype = item.entry.as_ref().and_then(|entry| entry.subtype.clone());
            if item
                .entry
                .as_ref()
                .is_some_and(|entry| entry.subtype.is_none())
            {
                untyped += 1;
            }
            match fate {
                Fate::Other => items.push(item.object),
                Fate::Keep => {
                    if let Some(subtype) = subtype {
                        *report.kept.entry(subtype).or_default() += 1;
                    }
                    let unlink = item
                        .entry
                        .as_ref()
                        .and_then(|entry| entry.popup)
                        .is_some_and(gone);
                    match (unlink, item.id, item.object) {
                        (true, Some(id), object) => {
                            prepared.unlink.insert(id);
                            items.push(object);
                        }
                        (true, None, Object::Dict(mut dict)) => {
                            dict.remove(b"Popup");
                            changed = true;
                            items.push(Object::Dict(dict));
                        }
                        (_, _, object) => items.push(object),
                    }
                }
                Fate::Drop | Fate::Candidate | Fate::Stamp | Fate::Empty => {
                    if let Some(subtype) = subtype {
                        let counter = match fate {
                            Fate::Stamp => &mut report.stamped,
                            Fate::Empty => &mut report.stamped_empty,
                            _ => &mut report.dropped,
                        };
                        *counter.entry(subtype).or_default() += 1;
                    }
                    changed = true;
                }
            }
        }
        if changed {
            let repeated = page
                .id
                .is_none_or(|id| occurrences.get(&id).copied().unwrap_or(0) > 1);
            if repeated {
                return Err(error(
                    ErrorKind::Unsupported,
                    "annots.page",
                    page.id,
                    format!(
                        "page {}: direct dictionary in /Kids or appears in the tree more than once: /Annots is not edited",
                        page.number
                    ),
                ));
            }
            prepared.annots.push((page.number, items));
        }
    }
    // `/AcroForm` (T3): removed entirely ⇔ `Widget` ∉ keep.
    let catalog = doc.catalog();
    let acro = present(doc, catalog.get(b"AcroForm"))?;
    if let Some(acro) = acro
        && !plan.keep.contains(&Name::new("Widget"))
    {
        prepared.acroform = doc.store().root();
        report.acroform_removed = prepared.acroform.is_some();
        if let Object::Dict(acro) = &acro {
            let warnings = acroform_warnings(doc, acro, &report);
            report.warnings.extend(warnings);
        }
    }
    let removed: usize = untyped
        + report.dropped.values().sum::<usize>()
        + report.stamped.values().sum::<usize>()
        + report.stamped_empty.values().sum::<usize>();
    if others > 0 {
        report.warnings.push(warning(
            "annots.not_annotation",
            None,
            format!(
                "/Annots elements that are not an annotation dictionary (null, a reference to a missing object, not a dictionary): {others}; they stay as they were"
            ),
        ));
    }
    if removed > 0 && present(doc, catalog.get(b"StructTreeRoot"))?.is_some() {
        report.warnings.push(warning(
            "annots.structure",
            None,
            format!(
                "annotations removed or flattened: {removed}; references to them from the structure tree (OBJR, /StructParent) are not edited (ISO 32000-2 §14.7.5.3)"
            ),
        ));
    }
    report.warnings.extend(ctx.warnings());
    report.pages = stamps.iter().map(|page| page.number).collect();
    report.content_removed = removed > 0 || report.acroform_removed;
    prepared.stamps = stamps;
    prepared.subtype = std::mem::take(&mut ctx.subtype);
    prepared.report = report;
    Ok(prepared)
}

/// The warnings of removing `/AcroForm` (T3).
fn acroform_warnings(doc: &Document, acro: &Dict, report: &Report) -> Vec<Warning> {
    let mut out = removal_warnings(doc, acro);
    let widgets = report
        .stamped
        .get(&Name::new("Widget"))
        .copied()
        .unwrap_or(0);
    if widgets > 0
        && matches!(
            acro_value(doc, acro, b"NeedAppearances"),
            Some(Object::Bool(true))
        )
    {
        out.push(warning(
            "annots.need_appearances",
            None,
            format!(
                "/NeedAppearances true: widgets flattened: {widgets}; the appearances are taken as they are, not built from /V (Table 224: the key is deprecated in PDF 2.0)"
            ),
        ));
    }
    out
}

/// Value of `key` of `/AcroForm`, a reference resolved one level (a stream: `null`).
fn acro_value(doc: &Document, acro: &Dict, key: &[u8]) -> Option<Object> {
    match acro.get(key)? {
        Object::Ref(id) => match doc.get(*id).ok()??.body.clone() {
            Body::Object(object) => Some(object),
            Body::Stream(_) => Some(Object::Null),
        },
        other => Some(other.clone()),
    }
}

/// Warnings of a removed `/AcroForm` shared by the S1-57 edit (T3) and [`unlink`]:
/// `annots.signature`, `annots.xfa`.
fn removal_warnings(doc: &Document, acro: &Dict) -> Vec<Warning> {
    let mut out = Vec::new();
    if matches!(acro_value(doc, acro, b"SigFlags"), Some(Object::Int(flags)) if flags & 1 != 0) {
        out.push(warning(
            "annots.signature",
            None,
            String::from(
                "/AcroForm removed while /SigFlags says there are signatures (Table 225): the signatures are invalid after a full save anyway; /Perms is not edited",
            ),
        ));
    }
    if acro_value(doc, acro, b"XFA").is_some_and(|xfa| !matches!(xfa, Object::Null)) {
        out.push(warning(
            "annots.xfa",
            None,
            String::from("/AcroForm with /XFA removed: the XFA form is gone"),
        ));
    }
    out
}

/// The page `number` of the model; an error carries the page number.
fn page_of(doc: &Document, number: usize) -> Result<Page<'_>, Error> {
    match doc.page(number) {
        Some(Ok(page)) => Ok(page),
        Some(Err(failure)) => Err(on_page(failure, number)),
        None => Err(error(
            ErrorKind::Malformed,
            "annots.page",
            None,
            format!("no page {number}"),
        )),
    }
}

/// The dictionary, object number and holder of the page `number`, without the page model
/// ([`Document::page_dict`]); an error carries the page number.
fn page_dict_of(doc: &Document, number: usize) -> Result<ifpdf_model::PageDict, Error> {
    match doc.page_dict(number) {
        Some(Ok(page)) => Ok(page),
        Some(Err(failure)) => Err(on_page(failure, number)),
        None => Err(error(
            ErrorKind::Malformed,
            "annots.page",
            None,
            format!("no page {number}"),
        )),
    }
}

/// A model error of the same kind, with the page number.
fn on_page(failure: Error, number: usize) -> Error {
    Error {
        kind: failure.kind,
        message: format!("page {number}: {}", failure.message),
        object: failure.object,
        offset: failure.offset,
    }
}

/// A value: a reference is dereferenced one level; `null` and a reference to a missing object give
/// `None` (§7.3.10); a stream gives its dictionary.
fn present(doc: &Document, object: Option<&Object>) -> Result<Option<Object>, Error> {
    Ok(match object {
        None | Some(Object::Null) => None,
        Some(Object::Ref(id)) => match doc.get(*id)? {
            None => None,
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Null) => None,
                Body::Object(object) => Some(object.clone()),
                Body::Stream(stream) => Some(Object::Dict(stream.dict.clone())),
            },
        },
        Some(other) => Some(other.clone()),
    })
}

/// The `/Annots` elements of a page, raw: the subtype is a name (missing or not a name gives
/// `annots.subtype`, but with `typeless`, where the type decides nothing: no subtype); a
/// non-dictionary is an element without an entry. `/Annots` `null`, or a reference to a `null` or
/// undefined object, is no annotations (§7.3.7, §7.3.10; S1-134 D6); `/Annots` of another type
/// gives `annots.malformed`.
fn raw_items(
    doc: &Document,
    annots: Option<&Object>,
    holder: ObjId,
    number: usize,
    typeless: bool,
) -> Result<Vec<Item>, Error> {
    let bad = |what: &str| {
        error(
            ErrorKind::Malformed,
            "annots.malformed",
            Some(holder),
            format!("page {number}: {what}"),
        )
    };
    let items: Vec<Object> = match annots {
        None | Some(Object::Null) => return Ok(Vec::new()),
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(id)) => match doc.get(*id)? {
            None => return Ok(Vec::new()),
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Array(items)) => items.clone(),
                Body::Object(Object::Null) => return Ok(Vec::new()),
                _ => return Err(bad("/Annots is not an array")),
            },
        },
        Some(_) => return Err(bad("/Annots is not an array")),
    };
    let mut out = Vec::with_capacity(items.len());
    for object in items {
        let id = object.as_ref_id();
        let entry = match &object {
            Object::Ref(target) => match doc.get(*target)? {
                Some(parsed) => match &parsed.body {
                    Body::Object(Object::Dict(dict)) => {
                        Some(entry(doc, dict, Some(*target), number, typeless)?)
                    }
                    _ => None,
                },
                None => None,
            },
            Object::Dict(dict) => Some(entry(doc, dict, Some(holder), number, typeless)?),
            _ => None,
        };
        out.push(Item { object, id, entry });
    }
    Ok(out)
}

/// An entry of an annotation dictionary: `/Subtype`, `/Parent`, `/Popup`; with `typeless` a
/// `/Subtype` absent or not a name is no subtype.
fn entry(
    doc: &Document,
    dict: &Dict,
    place: Option<ObjId>,
    number: usize,
    typeless: bool,
) -> Result<Entry, Error> {
    let subtype = match present(doc, dict.get(b"Subtype"))? {
        Some(Object::Name(name)) => Some(name),
        _ if typeless => None,
        _ => {
            return Err(error(
                ErrorKind::Malformed,
                "annots.subtype",
                place,
                format!(
                    "page {number}: an annotation has no /Subtype or it is not a name (Table 166)"
                ),
            ));
        }
    };
    let parent = match dict.get(b"Parent") {
        Some(Object::Ref(parent)) => match doc.get(*parent)? {
            Some(parsed) if matches!(&parsed.body, Body::Object(Object::Dict(_))) => Some(*parent),
            _ => None,
        },
        _ => None,
    };
    let popup = dict.get(b"Popup").and_then(Object::as_ref_id);
    Ok(Entry {
        subtype,
        parent,
        popup,
    })
}

/// Common to the pages: the interpreter and the layers (on demand), the counters of the warnings
/// T7, T8, T10, appearances without `/Subtype`.
struct Context<'d, 'g> {
    doc: &'d Document,
    interpreter: Option<Interpreter<'d>>,
    layers: Option<Layers<'d>>,
    /// PDF 2.0 and above.
    v2: bool,
    opacity_1x: usize,
    order: usize,
    /// `annots.order` on at least one page: an upper estimate ([`Overlap`]).
    order_estimated: bool,
    redact: usize,
    trapnet: usize,
    subtype: BTreeSet<ObjId>,
    /// `/AcroForm /DR` (T5): `None` means not read.
    dr: Option<Option<Dict>>,
    /// Appearances already checked for names only from `/DR`: a shared appearance is parsed once.
    dr_seen: BTreeMap<ObjId, bool>,
    dr_count: usize,
    /// Appearances on a `/Rect` of zero width or height, stamped as the raster draws them.
    zero_rect: usize,
    /// The decompression budget of the call (`Limits::decoded`): the appearances read for T5 and
    /// the `Link` border texts written (brief S1-156, D6).
    budget: super::Budget,
    /// The notes of the `Link` border builder at their annotations (brief S1-156, D6), with the
    /// code and text the render gives; the run's notes at a flattened own appearance (brief
    /// S1-179 P2, D10).
    notes: Vec<Warning>,
    /// The glyph gauge the census lays own appearance text out with (brief S1-179 P2, D10);
    /// without one, a drawing with text is not written.
    gauge: Option<&'g mut dyn Sink>,
}

impl<'d> Context<'d, '_> {
    fn new(doc: &'d Document) -> Self {
        Context {
            doc,
            interpreter: None,
            layers: None,
            v2: doc.version().major >= 2,
            opacity_1x: 0,
            order: 0,
            order_estimated: false,
            redact: 0,
            trapnet: 0,
            subtype: BTreeSet::new(),
            dr: None,
            dr_seen: BTreeMap::new(),
            dr_count: 0,
            zero_rect: 0,
            budget: super::Budget::new(super::limits(doc).decoded),
            notes: Vec::new(),
            gauge: None,
        }
    }

    /// T5: an appearance refers to a resource name that is not in its `/Resources` but is in
    /// `/AcroForm /DR` (the render and gs do not take it from there, §1 item 9). Only for the
    /// warning: what cannot be read (a stream, `/DR`, `/Resources`, a subdictionary) does not count
    /// and does not abort the operation.
    fn dr_only(&mut self, appearance: ObjId) -> Result<bool, Error> {
        Ok(match self.dr_only_read(appearance) {
            Ok(found) => found,
            Err(_) => {
                self.dr_seen.insert(appearance, false);
                false
            }
        })
    }

    fn dr_only_read(&mut self, appearance: ObjId) -> Result<bool, Error> {
        if self.dr.is_none() {
            let acro = present(self.doc, self.doc.catalog().get(b"AcroForm")).unwrap_or(None);
            let dr = match &acro {
                Some(Object::Dict(acro)) => match present(self.doc, acro.get(b"DR")) {
                    Ok(Some(Object::Dict(dr))) => Some(dr),
                    _ => None,
                },
                _ => None,
            };
            self.dr = Some(dr);
        }
        let Some(Some(dr)) = &self.dr else {
            return Ok(false);
        };
        if let Some(seen) = self.dr_seen.get(&appearance) {
            return Ok(*seen);
        }
        let Some(parsed) = self.doc.get(appearance)? else {
            return Ok(false);
        };
        let Body::Stream(stream) = &parsed.body else {
            return Ok(false);
        };
        let own = match present(self.doc, stream.dict.get(b"Resources"))? {
            Some(Object::Dict(own)) => own,
            // Without `/Resources` the appearance takes the page's (§7.8.3, S1-134 D7), which
            // differ per page while this count is kept per appearance: not counted.
            None => {
                self.dr_seen.insert(appearance, false);
                return Ok(false);
            }
            _ => Dict::default(),
        };
        let Ok(bytes) = self.budget.decode(self.doc, stream, appearance) else {
            self.dr_seen.insert(appearance, false);
            return Ok(false);
        };
        let scan = super::scan_buffer(self.doc, &bytes, &own);
        let mut found = false;
        for use_ in &scan.names {
            if use_.category == Category::Properties {
                continue;
            }
            let key = super::category_key(use_.category);
            let has = |dict: &Dict| -> Result<bool, Error> {
                Ok(match present(self.doc, dict.get(key))? {
                    Some(Object::Dict(names)) => names.contains_key(use_.name.as_bytes()),
                    _ => false,
                })
            };
            if !has(&own)? && has(dr)? {
                found = true;
                break;
            }
        }
        self.dr_seen.insert(appearance, found);
        Ok(found)
    }

    /// A `census` run of the page (`annotations: true`): this is how the render learns its
    /// appearance (T6). With the viewer appearances on, as the render draws (brief S1-156, D6):
    /// the border of a `Link` without `/AP` is drawn, not `annotation_synth`; every other own
    /// appearance as the render answers it, the answer kept per annotation (brief S1-179 P2, D10).
    fn census(&mut self, page: &Page<'d>) -> Census {
        let interpreter = match self.interpreter.take() {
            Some(interpreter) => interpreter,
            None => {
                let mut interpreter = Interpreter::new(self.doc, Options::default())?.value;
                interpreter.set_viewer_appearances(true);
                interpreter
            }
        };
        let mut kept = Vec::new();
        let mut none = NoSink;
        let sink: &mut dyn Sink = match self.gauge.as_deref_mut() {
            Some(gauge) => gauge,
            None => &mut none,
        };
        let outcome = interpreter.census_kept(page, sink, &mut kept);
        self.interpreter = Some(interpreter);
        Ok((outcome?, kept))
    }

    /// Whether the `/OC` layer is off for printing, by the same path as in the interpreter.
    fn off(&mut self, oc: &Object) -> Result<bool, Error> {
        let layers = match self.layers.take() {
            Some(layers) => layers,
            None => self.doc.layers()?,
        };
        let visible = layers.visible(oc).map(|read| read.value);
        self.layers = Some(layers);
        Ok(!visible?)
    }

    fn warnings(&self) -> Vec<Warning> {
        let order = if self.order_estimated {
            "annotations flattened under the kept ones that came earlier in /Annots and overlap them; the kept ones are now above them, as gs does (brief S1-57, T7); on some pages there are too many pairs for an exact check, the number is an upper estimate"
        } else {
            "annotations flattened under the kept ones that came earlier in /Annots and overlap them; the kept ones are now above them, as gs does (brief S1-57, T7)"
        };
        let mut out = Vec::new();
        let mut add = |code: &'static str, n: usize, text: &str| {
            if n > 0 {
                out.push(warning(code, None, format!("{text}: {n}")));
            }
        };
        add(
            "annots.opacity_1x",
            self.opacity_1x,
            "annotations with /CA or /ca not 1 flattened in PDF 1.x: the appearance is opaque, as in gs and the renderer (Table 166 and §12.5.5 disagree; brief S1-57, T7)",
        );
        add("annots.order", self.order, order);
        add(
            "annots.dr",
            self.dr_count,
            "annotations flattened whose appearance takes a resource name only from /AcroForm /DR: the appearance is not completed, the name will not be found, as in the renderer and gs (brief S1-57, T5)",
        );
        add(
            "annots.redact",
            self.redact,
            "Redact marks flattened: the content under them is not removed",
        );
        add(
            "annots.appearance_subtype",
            self.subtype.len(),
            "appearances without /Subtype got /Subtype /Form and /Type /XObject (§8.10.1, Table 93)",
        );
        add(
            "pdf.gs_repair",
            self.zero_rect,
            "annotation /Rect of zero width or height: gs writes 'Annotation has a scale factor of zero and was ignored' and draws the appearance without scaling; flattened so, at the /Rect corner",
        );
        add(
            "annots.trapnet_stale",
            self.trapnet,
            "TrapNet kept on pages with changed content: the net describes the previous one (§14.11.6)",
        );
        out.extend(self.notes.iter().cloned());
        out
    }
}

/// The census run of a page and its answers to own appearances ([`Context::census`]).
type Census = Result<(Outcome, Vec<(ObjId, Kept)>), Error>;

/// The summary note `pdf.gs_repair`: the places of the other cases are lost (`memo.rs`).
fn summary(note: &Warning) -> bool {
    note.object.is_none() || note.text.contains("more such cases")
}

/// `/CA` or `/ca` is a number other than 1.
fn translucent(doc: &Document, dict: &Dict) -> Result<bool, Error> {
    for key in [&b"CA"[..], b"ca"] {
        let value = match present(doc, dict.get(key))? {
            Some(Object::Int(value)) => value as f64,
            Some(Object::Real(value)) => value.value(),
            _ => continue,
        };
        if value != 1.0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn intersects(a: &ifpdf_model::Rect, b: &ifpdf_model::Rect) -> bool {
    a.left < b.right && b.left < a.right && a.bottom < b.top && b.bottom < a.top
}

/// The work limit of [`Overlap`] per page: a constant part and a share per annotation, so the page
/// time is linear in the number of its annotations (diff review P2, R1).
const ORDER_WORK: usize = 1 << 20;
const ORDER_WORK_PER_ANNOT: usize = 64;

/// The largest number of cells of [`Overlap`] per page.
const ORDER_CELLS: usize = 1 << 18;

/// T7, `annots.order`: whether a flattened annotation intersects a kept one that was earlier in
/// `/Annots`. A grid over the enclosing rectangle of the page's `/Rect` values (the number of cells
/// is about the number of `/Rect` values, the columns to rows as the width to the height): for
/// intersecting `/Rect` values a common point lies in a cell of both (the cell number does not
/// decrease along the coordinate), so the count is exact, and pairs in different cells are not
/// enumerated. The work (cells and pairs) is bounded by the page limit: beyond it the flattened
/// annotation is checked against the enclosing rectangle of the kept ones: an intersection with a
/// kept one also gives an intersection with it, the number is an upper estimate (`estimated`).
struct Overlap {
    origin: (f64, f64),
    cell: (f64, f64),
    /// Columns and rows.
    size: (usize, usize),
    cells: Vec<Vec<usize>>,
    kept: Vec<ifpdf_model::Rect>,
    bound: Option<ifpdf_model::Rect>,
    work: usize,
    limit: usize,
    estimated: bool,
}

impl Overlap {
    /// `rects` are all `/Rect` values of the page (`normalized`): the grid bounds and the limit
    /// come from them.
    fn new(rects: impl Iterator<Item = ifpdf_model::Rect>) -> Self {
        let mut bound: Option<ifpdf_model::Rect> = None;
        let mut count = 0usize;
        for rect in rects {
            count += 1;
            bound = Some(join(bound, rect));
        }
        let total = count.clamp(1, ORDER_CELLS) as f64;
        let (origin, width, height) = match bound {
            Some(b) => ((b.left, b.bottom), b.right - b.left, b.top - b.bottom),
            None => ((0.0, 0.0), 0.0, 0.0),
        };
        let cols = if width > 0.0 && height > 0.0 {
            (total * width / height).sqrt().round()
        } else if width > 0.0 {
            total
        } else {
            1.0
        };
        let cols = cols.clamp(1.0, total) as usize;
        let rows = ((total / cols as f64).ceil() as usize).max(1);
        Overlap {
            origin,
            cell: (width / cols as f64, height / rows as f64),
            size: (cols, rows),
            cells: vec![Vec::new(); cols * rows],
            kept: Vec::new(),
            bound: None,
            work: 0,
            limit: ORDER_WORK.saturating_add(count.saturating_mul(ORDER_WORK_PER_ANNOT)),
            estimated: false,
        }
    }

    fn over(&self) -> bool {
        self.work > self.limit
    }

    /// The cell number along an axis of `count` cells: it does not decrease with `value`; a
    /// degenerate axis is one cell.
    fn index(value: f64, origin: f64, cell: f64, count: usize) -> usize {
        if cell.is_nan() || cell <= 0.0 {
            return 0;
        }
        let at = ((value - origin) / cell).floor();
        if at >= 0.0 {
            (at as usize).min(count - 1)
        } else {
            0
        }
    }

    /// The cells of `rect`: columns and rows, inclusive.
    fn span(&self, rect: &ifpdf_model::Rect) -> (usize, usize, usize, usize) {
        let (cols, rows) = self.size;
        (
            Self::index(rect.left, self.origin.0, self.cell.0, cols),
            Self::index(rect.right, self.origin.0, self.cell.0, cols),
            Self::index(rect.bottom, self.origin.1, self.cell.1, rows),
            Self::index(rect.top, self.origin.1, self.cell.1, rows),
        )
    }

    /// A kept one.
    fn keep(&mut self, rect: ifpdf_model::Rect) {
        self.bound = Some(join(self.bound, rect));
        if self.over() {
            return;
        }
        let (x0, x1, y0, y1) = self.span(&rect);
        let at = self.kept.len();
        self.kept.push(rect);
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.work += 1;
                if self.over() {
                    return;
                }
                if let Some(cell) = self.cells.get_mut(y * self.size.0 + x) {
                    cell.push(at);
                }
            }
        }
    }

    /// A flattened one: whether it intersects a kept one that was earlier.
    fn hits(&mut self, rect: &ifpdf_model::Rect) -> bool {
        if !self.over() {
            let (x0, x1, y0, y1) = self.span(rect);
            'scan: for y in y0..=y1 {
                for x in x0..=x1 {
                    self.work += 1;
                    if self.over() {
                        break 'scan;
                    }
                    for &at in self.cells.get(y * self.size.0 + x).into_iter().flatten() {
                        self.work += 1;
                        if self.kept.get(at).is_some_and(|each| intersects(each, rect)) {
                            return true;
                        }
                        if self.work > self.limit {
                            break 'scan;
                        }
                    }
                }
            }
            if !self.over() {
                return false;
            }
        }
        let hit = self.bound.is_some_and(|bound| intersects(&bound, rect));
        self.estimated |= hit;
        hit
    }
}

/// The enclosing rectangle.
fn join(bound: Option<ifpdf_model::Rect>, rect: ifpdf_model::Rect) -> ifpdf_model::Rect {
    match bound {
        None => rect,
        Some(b) => ifpdf_model::Rect {
            left: b.left.min(rect.left),
            bottom: b.bottom.min(rect.bottom),
            right: b.right.max(rect.right),
            top: b.top.max(rect.top),
        },
    }
}

/// The candidates of a page by the model in mode `purpose` (T4, T6): an invisible one is removed; a
/// visible one goes by the place of its appearance: flatten, nothing to flatten or a refusal (into
/// the list). A model error is an operation error of the same kind with the page number.
fn choose<'d>(
    doc: &'d Document,
    page: &PageItems,
    purpose: Purpose,
    row: &mut [Fate],
    ctx: &mut Context<'d, '_>,
    refusals: &mut Vec<(&'static str, String)>,
) -> Result<Vec<Call>, Error> {
    let model_page = page_of(doc, page.number)?;
    // The null and undefined items stay `Fate::Other` with `annots.not_annotation`; the model
    // reads the dictionaries (S1-134 D6).
    let model = model_page
        .annotations_without_nulls(purpose)
        .map_err(|failure| on_page(failure, page.number))?
        .value;
    let dicts: Vec<usize> = page
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.entry.is_some())
        .map(|(index, _)| index)
        .collect();
    if model.len() != dicts.len() {
        return Err(error(
            ErrorKind::Malformed,
            "annots.malformed",
            page.id,
            format!(
                "page {}: the model read {} annotations out of {} /Annots dictionaries",
                page.number,
                model.len(),
                dicts.len()
            ),
        ));
    }
    let mut calls = Vec::new();
    let mut outcome: Option<Census> = None;
    let mut overlap = Overlap::new(model.iter().filter_map(|annotation| annotation.rect));
    // The direct dictionaries of `/Annots` share one key in the census, their holder.
    let direct = model
        .iter()
        .filter(|annotation| annotation.id.is_none())
        .count();
    for (&index, annotation) in dicts.iter().zip(&model) {
        let Some(fate) = row.get_mut(index) else {
            continue;
        };
        if *fate == Fate::Keep {
            if let Some(rect) = annotation.rect {
                overlap.keep(rect);
            }
            continue;
        }
        if *fate != Fate::Candidate {
            continue;
        }
        if !annotation.shown() {
            *fate = Fate::Drop;
            continue;
        }
        // S1-162 D4 (measures `s1162_widget`, `s1162_wkeep`): a shown widget with no field gs
        // `pdfwrite` writes nothing of, with a warning: it leaves `/Annots`, with the raster's
        // note (S1-150 D1); a kept one stayed above, as copied.
        if annotation.no_field() {
            ctx.notes.push(Warning {
                code: "pdf.gs_repair",
                text: ifpdf_model::WIDGET_NO_FIELD.into(),
                object: Some(annotation.id.unwrap_or_else(|| annotation.value.holder())),
                offset: None,
            });
            *fate = Fate::Empty;
            continue;
        }
        let place = match page.items.get(index).and_then(|item| item.id) {
            Some(id) => format!("object {} {}", id.num, id.r#gen),
            None => format!("direct dictionary (element {} of /Annots)", index + 1),
        };
        let subtype = String::from_utf8_lossy(annotation.subtype.as_bytes()).into_owned();
        let number = page.number;
        let mut refuse = |code: &'static str, why: &str| {
            refusals.push((code, format!("page {number}, {place}, {subtype}: {why}")));
        };
        let place = annotation
            .placement_on_page(doc)
            .map_err(|failure| on_page(failure, number))?;
        // A `/Rect` of zero width or height is stamped as the raster draws it (S1-134 D7).
        let zero_rect = matches!(place, Place::ZeroRect { .. });
        match place {
            Place::Stamp {
                appearance,
                matrix,
                subtype_missing,
                oc,
                ..
            }
            | Place::ZeroRect {
                appearance,
                matrix,
                subtype_missing,
                oc,
                ..
            } => {
                if zero_rect {
                    ctx.zero_rect += 1;
                }
                if !ctx.v2 && translucent(doc, annotation.dict())? {
                    ctx.opacity_1x += 1;
                }
                if annotation.rect.is_some_and(|rect| overlap.hits(&rect)) {
                    ctx.order += 1;
                    ctx.order_estimated |= overlap.estimated;
                }
                if annotation.subtype.as_bytes() == b"Redact" {
                    ctx.redact += 1;
                }
                if subtype_missing {
                    ctx.subtype.insert(appearance);
                }
                if ctx
                    .dr_only(appearance)
                    .map_err(|failure| on_page(failure, number))?
                {
                    ctx.dr_count += 1;
                }
                calls.push(Call {
                    drawn: Drawn::Form { appearance, matrix },
                    oc,
                });
                *fate = Fate::Stamp;
            }
            Place::Empty | Place::FlatBBox => *fate = Fate::Empty,
            Place::Synth => refuse(
                "annots.own_view",
                "gs's own drawing over the appearance or instead of it (R11+)",
            ),
            Place::Refuse(why) => refuse("annots.unsupported", why),
            Place::Own => {
                let off = match annotation.oc() {
                    Some(oc) => ctx.off(oc).map_err(|failure| on_page(failure, number))?,
                    None => false,
                };
                if !annotation.printed() || off {
                    refuse(
                        "annots.own_view",
                        "without /AP, and the renderer does not execute it (not printable or switched off by a layer): its own appearance cannot be known",
                    );
                    continue;
                }
                // Diff review P2, DR1: the census keys its answers and notes by the annotation's
                // object, else by the holder; with two direct dictionaries one answer would be
                // written for both, so a direct own appearance among them is refused.
                if annotation.id.is_none() && direct > 1 && annotation.subtype.as_bytes() != b"Link"
                {
                    refuse(
                        "annots.own_view",
                        "without /AP, a direct dictionary next to another direct one in /Annots: the run's answers are not told apart here",
                    );
                    continue;
                }
                let here = annotation.id.unwrap_or_else(|| annotation.value.holder());
                let census: &Census = outcome.get_or_insert_with(|| ctx.census(&model_page));
                // Brief S1-179 P2, D10: the run's answer to this annotation's own appearance; a
                // `Link` keeps its own branch below.
                let answer = match census {
                    Ok((_, kept)) if annotation.subtype.as_bytes() != b"Link" => kept
                        .iter()
                        .find(|(id, _)| *id == here)
                        .map(|(_, answer)| answer),
                    _ => None,
                };
                let drawing = match answer {
                    Some(Kept::Drawing { pieces, fonts, .. }) => Some((pieces, fonts)),
                    _ => None,
                };
                // A drawing and an answer of nothing drawn keep the notes the render keeps: a
                // `pdf.gs_repair` note of a kind the render draws (the D6 stop texts, the circular
                // `/Parent`, the missing `/DA` font, a `Noted` one) is theirs, not a repair.
                let answered = drawing.is_some() || matches!(answer, Some(Kept::Nothing));
                match census {
                    Ok((run, _))
                        if drawing.is_none()
                            && run.features.contains(&Feature::AnnotationSynth) =>
                    {
                        refuse(
                            "annots.own_view",
                            "without /AP, the page has its own gs drawing (R11+; the feature has no number)",
                        )
                    }
                    // D4 of S1-145 (measure `s1145_polyline`, `gpwflat0`): a `PolyLine` without
                    // usable `/Vertices` is nothing drawn, not a repair of its own appearance; so
                    // is a `Link` of D4 of S1-156 (measure `s1156_pwbs`) and of D5 (b), (c) of
                    // S1-162 (measure `s1162_link`: gs `pdfwrite` writes nothing).
                    Ok((run, _))
                        if run.repairs.iter().any(|note| {
                            let base = note
                                .text
                                .strip_suffix(ifpdf_model::GS_STOP)
                                .unwrap_or(&note.text);
                            note.object == Some(here)
                                && ![
                                    crate::ANNOT_NO_VERTICES,
                                    // D2 of S1-179 (measure `s1179_p1`, `v_pg_vodd`).
                                    crate::ANNOT_NO_POLYGON_VERTICES,
                                    ifpdf_model::ANNOT_LINK_NO_STYLE,
                                    // D4 of S1-179 P2 (measure `s1179_p2`, `lk_rd_*`).
                                    ifpdf_model::ANNOT_LINK_RD_FORM,
                                    // D4 of S1-179 P2, the solid border of the own reading
                                    // (measure `s1179_p2b`, `lk_dash_num`, `lk_dash_name`:
                                    // gs `pdfwrite` writes it and exits 0).
                                    ifpdf_model::ANNOT_LINK_DASH_SCALAR,
                                    ifpdf_model::ANNOT_LINK_BORDER_SHORT,
                                ]
                                .contains(&base)
                                && !(answered && run.drawn.iter().any(|drawn| drawn == base))
                        }) =>
                    {
                        refuse(
                            "annots.own_view",
                            "without /AP, a gs repair of its own appearance",
                        )
                    }
                    Ok((run, _)) if run.repairs.iter().any(summary) => refuse(
                        "annots.own_view",
                        "without /AP, the page summary note pdf.gs_repair: the places are lost",
                    ),
                    // Brief S1-179 P2, D10: the drawing the census run drew is written at its
                    // place in the `/Annots` order, inside the wrapper of a stamp, as a new form;
                    // a `Halted` one up to its stop, its note kept below.
                    Ok((run, _)) if drawing.is_some() => {
                        let Some((pieces, fonts)) = drawing else {
                            continue;
                        };
                        if ctx.gauge.is_none() && pieces.iter().any(Ready::is_text) {
                            refuse(
                                "annots.own_view",
                                "without /AP, its own appearance has text, and no glyph gauge lays it out here",
                            );
                            continue;
                        }
                        if fonts.iter().any(
                            |font| matches!(font, KeptFont::Named(name) if metrics(name).is_none()),
                        ) {
                            refuse(
                                "annots.own_view",
                                "without /AP, its own appearance has text in a font of a name without published metrics here",
                            );
                            continue;
                        }
                        let form = own_form(pieces, fonts, model_page.media_box());
                        let written = form.content.len()
                            + form
                                .groups
                                .iter()
                                .map(|(_, _, content)| content.len())
                                .sum::<usize>();
                        ctx.budget
                            .charge(written, Some(here))
                            .map_err(|failure| on_page(failure, number))?;
                        ctx.notes.extend(at(run, here));
                        if annotation.rect.is_some_and(|rect| overlap.hits(&rect)) {
                            ctx.order += 1;
                            ctx.order_estimated |= overlap.estimated;
                        }
                        calls.push(Call {
                            drawn: Drawn::Own(Box::new(form)),
                            oc: annotation.stamp_oc(doc),
                        });
                        *fate = Fate::Stamp;
                    }
                    // Brief S1-156, D6: the border the census drew is written at its place in
                    // the `/Annots` order, inside the wrapper of a stamp; the D4 shapes leave with
                    // nothing written, as gs `pdfwrite` writes nothing (measure `s1156_pwbs`).
                    Ok(_) if annotation.subtype.as_bytes() == b"Link" => {
                        let note = |code: &'static str, text: &str| Warning {
                            code,
                            text: text.into(),
                            object: Some(here),
                            offset: None,
                        };
                        // Brief S1-179 P2, D4: the render's answer, `link_view`, then the own
                        // reading of S1-171 D4 (measure `s1179_p2b`: gs `pdfwrite` writes what
                        // `png16m` draws for each of its shapes and stops where it stops).
                        let (view, stop) = annotation
                            .link_view_text(&mut &*doc, true)
                            .map_err(|failure| on_page(failure, number))?;
                        match view {
                            LinkView::Border(border, builder) => {
                                // Many annotations may share one dash array: the written text
                                // grows as their product, so each is charged to the call budget.
                                let text = border.content();
                                ctx.budget
                                    .charge(text.len(), Some(here))
                                    .map_err(|failure| on_page(failure, number))?;
                                if let Some(builder) = builder {
                                    ctx.notes.push(note(builder.code, builder.text));
                                }
                                if annotation.rect.is_some_and(|rect| overlap.hits(&rect)) {
                                    ctx.order += 1;
                                    ctx.order_estimated |= overlap.estimated;
                                }
                                calls.push(Call {
                                    drawn: Drawn::Border(text),
                                    oc: annotation.stamp_oc(doc),
                                });
                                *fate = Fate::Stamp;
                            }
                            LinkView::Empty(builder) => {
                                if let Some(builder) = builder {
                                    ctx.notes.push(note(builder.code, builder.text));
                                }
                                *fate = Fate::Empty;
                            }
                            LinkView::Stop => {
                                ctx.notes.push(note("pdf.gs_repair", stop));
                                *fate = Fate::Empty;
                            }
                            LinkView::Other => refuse(
                                "annots.own_view",
                                "without /AP, the page has its own gs drawing (R11+; the feature has no number)",
                            ),
                        }
                    }
                    // Brief S1-179 P2, D10: nothing drawn, the run's notes at the annotation.
                    Ok((run, _)) => {
                        if answered {
                            ctx.notes.extend(at(run, here));
                        }
                        *fate = Fate::Empty;
                    }
                    Err(failure) => refuse(
                        "annots.own_view",
                        &format!("without /AP, the page run: {}", failure.message),
                    ),
                }
            }
        }
    }
    if !calls.is_empty() {
        ctx.trapnet += dicts
            .iter()
            .zip(&model)
            .filter(|(index, annotation)| {
                row.get(**index) == Some(&Fate::Keep) && annotation.subtype.as_bytes() == b"TrapNet"
            })
            .count();
    }
    Ok(calls)
}

/// `/PieceInfo` is fit for `touch_contents`: a direct dictionary, `null`, a reference to a
/// dictionary, to `null` or to a missing object; a stream and anything else is not (`dict_value` of
/// the model).
fn piece_ready(doc: &Document, piece: &Object) -> Result<bool, Error> {
    Ok(match piece {
        Object::Null | Object::Dict(_) => true,
        Object::Ref(id) => matches!(
            doc.get(*id)?.as_deref().map(|parsed| &parsed.body),
            None | Some(Body::Object(Object::Null | Object::Dict(_)))
        ),
        _ => false,
    })
}

/// The refusals of `touch_contents` (`handle.rs`) before the transaction: the `/PieceInfo` of a
/// page with flattening or of the catalog is not a dictionary (a stream too); with the catalog's
/// `/PieceInfo`, the trailer `/Info` is not a reference or a reference not to a dictionary (a
/// missing object and `null` too) (T14).
fn touch_ready(doc: &Document, stamps: &[PageStamps]) -> Result<(), Error> {
    let bad = |object: Option<ObjId>, what: String| {
        error(ErrorKind::Malformed, "annots.piece_info", object, what)
    };
    for page in stamps {
        let model = page_of(doc, page.number)?;
        if let Some(piece) = model.dict().get(b"PieceInfo")
            && !piece_ready(doc, piece)?
        {
            return Err(bad(
                model.id(),
                format!("page {}: /PieceInfo is not a dictionary", page.number),
            ));
        }
    }
    let catalog = doc.catalog();
    let Some(piece) = catalog.get(b"PieceInfo") else {
        return Ok(());
    };
    let root = doc.store().root();
    if !piece_ready(doc, piece)? {
        return Err(bad(
            root,
            String::from("catalog /PieceInfo is not a dictionary"),
        ));
    }
    match doc.store().trailer().get(b"Info") {
        None => Ok(()),
        Some(Object::Ref(id)) => match doc.get(*id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Dict(_))) => Ok(()),
            _ => Err(bad(
                root,
                String::from("trailer /Info is a reference to a non-dictionary"),
            )),
        },
        Some(_) => Err(bad(root, String::from("trailer /Info is not a reference"))),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Context, Drawn, Fate, PageItems, Purpose, choose, intersects, page_dict_of, raw_items,
    };
    use super::{Error, Overlap};
    use ifpdf_model::{Bytes, Document, ErrorKind, Limits, ObjId, Rect};

    /// The flattening of `-dPreserveAnnots=false` on page 1 with a call budget of `budget` bytes:
    /// the borders written, or the error.
    fn flattened(doc: &Document, budget: Option<usize>) -> Result<Vec<String>, Error> {
        let (dict, id, holder) = page_dict_of(doc, 1)?;
        let items = raw_items(doc, dict.get(b"Annots"), holder, 1, false)?;
        let page = PageItems {
            number: 1,
            id,
            items,
        };
        let mut row = vec![Fate::Candidate; page.items.len()];
        let mut ctx = Context::new(doc);
        if let Some(budget) = budget {
            ctx.budget = super::super::Budget::new(budget);
        }
        let calls = choose(
            doc,
            &page,
            Purpose::Print,
            &mut row,
            &mut ctx,
            &mut Vec::new(),
        )?;
        assert!(row.iter().all(|fate| *fate == Fate::Stamp), "{row:?}");
        Ok(calls
            .into_iter()
            .map(|call| match call.drawn {
                Drawn::Border(text) => text,
                other => panic!("{other:?}"),
            })
            .collect())
    }

    /// Security review before landing: the border text the flattening writes is charged to the
    /// call budget. 16 print `Link`s without `/AP` share one indirect dash array of 1 000 numbers:
    /// a budget of the bytes written passes, one byte less is `Limit` at the last `Link`. The
    /// fixed budget of the call (`Limits::decoded`, 256 MiB) has no option, so the call is run
    /// here with its budget set. `prepare` reads the document only: an error leaves it as it was.
    #[test]
    fn link_border_text_is_charged_to_the_call_budget() {
        const LINKS: u32 = 16;
        let dash = format!("[{}]", "7 ".repeat(1000));
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [{}] >>",
            (0..LINKS)
                .map(|k| format!("{} 0 R ", 10 + k))
                .collect::<String>()
        );
        let links: Vec<String> = (0..LINKS)
            .map(|k| {
                format!(
                    "<< /Type /Annot /Subtype /Link /Rect [10 {0} 190 {1}] /F 4 \
                     /BS << /S /D /D 5 0 R >> >>",
                    10 * k + 5,
                    10 * k + 12
                )
            })
            .collect();
        let mut objects: Vec<(u32, u16, &[u8])> = vec![
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, 0, page.as_bytes()),
            (4, 0, b"<< /Length 0 >>\nstream\n\nendstream"),
            (5, 0, dash.as_bytes()),
        ];
        objects.extend((0..LINKS).map(|k| (10 + k, 0, links[k as usize].as_bytes())));
        let bytes = ifpdf_cos::testing::flat("1.7", &objects);
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("the input opens");
        let written: usize = flattened(&doc, None)
            .expect("the default budget")
            .iter()
            .map(String::len)
            .sum();
        assert!(written > LINKS as usize * 2000, "{written}");
        let borders = flattened(&doc, Some(written)).expect("the budget of the bytes written");
        assert_eq!(borders.len(), LINKS as usize);
        let error = flattened(&doc, Some(written - 1)).expect_err("one byte less");
        assert_eq!(
            (error.kind, error.object),
            (ErrorKind::Limit, Some(ObjId::new(10 + LINKS - 1, 0))),
            "{error}"
        );
        assert!(error.message.ends_with("edit decompression limit exceeded"));
        assert!(doc.store().changed().next().is_none());
    }

    /// R1 of the diff review P2: the `annots.order` grid answers as the enumeration of all pairs
    /// with the kept ones earlier (within the work limit, without an estimate).
    #[test]
    fn overlap_equals_all_pairs() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as f64
        };
        for round in 0..300u64 {
            let count = 1 + round % 80;
            let wide = if round % 3 == 0 { 400 } else { 30 };
            let tall = if round % 5 == 0 { 1 } else { 30 };
            let rects: Vec<(bool, Rect)> = (0..count)
                .map(|_| {
                    let (x, y) = (next(500), next(if round % 7 == 0 { 2 } else { 500 }));
                    let (w, h) = (next(wide), next(tall));
                    let rect = Rect {
                        left: x,
                        bottom: y,
                        right: x + w,
                        top: y + h,
                    };
                    (next(2) == 0.0, rect)
                })
                .collect();
            let mut overlap = Overlap::new(rects.iter().map(|(_, rect)| *rect));
            let mut kept = Vec::new();
            for (keep, rect) in &rects {
                if *keep {
                    overlap.keep(*rect);
                    kept.push(*rect);
                } else {
                    let all = kept.iter().any(|each| intersects(each, rect));
                    assert_eq!(overlap.hits(rect), all, "round {round}, {rect:?}");
                }
            }
            assert!(!overlap.estimated, "round {round}");
        }
    }
}
