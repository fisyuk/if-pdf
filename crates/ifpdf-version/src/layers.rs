//! Optional content below PDF 1.5 (T306): resolved by the default configuration
//! (`ifpdf_model::Layers::visible`). Every content stream is a carrier (ISO 32000-2, 8.11.3.2):
//! page, form, tiling pattern, soft mask group, Type 3 glyph, annotation appearance. In a hidden
//! `/OC` span only the painting goes (8.11.3.1: graphics state operations still apply): path
//! painting becomes `n`, `sh`, `Do`, inline images and text showing are removed, `'` becomes `T*`,
//! `"` becomes `Tw Tc T*`. The `BDC`/`EMC` pair of every `/OC` span goes, and so does an `/OC`
//! `DP`. An XObject with hidden `/OC` is not painted (its `Do` removed); both lose `/OC`;
//! an annotation with hidden `/OC`, or whose shown appearance has hidden `/OC`, is removed (a
//! hidden `/OC` on another appearance refuses); a visible `/OC` goes; `/OCProperties` goes. The
//! walk also finds 16-bit inline images that stay (PDF 1.5).
//!
//! Refused (rollback 1): an `/OC` span that does not close in the same stream; hidden text showing
//! in a text object that continues after the span (it moves the text position); hidden text
//! showing under text rendering mode 4–7 (its glyphs join the clip at `ET`, 9.3.6). The mode is
//! the one in the stream where it is set; else the modes the interpreter met at that showing (a
//! form starts with the mode where it is invoked).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::edit::{OpRecord, OpTarget, Prepared, Rewrite, Scope, operators, resolve};
use ifpdf_content::{Flow, Operator, Options, Sink, Span};
use ifpdf_model::{
    Category, Document, EditOptions, Layers, ObjId, Object, PageEdit, Put, Resources, Value,
};

use crate::census::Place;
use crate::error::Error;
use crate::{LayersReport, Limits, dict_of};

/// The kind of a carrier: where its text rendering mode starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Page content and annotation appearances start with mode 0.
    Fresh,
    /// Forms, patterns, soft mask groups, Type 3 glyphs start with the caller's mode.
    Inherited,
}

/// A content stream to analyse.
struct Carrier<'d> {
    /// `None` — the page content (its `/Contents` parts joined).
    id: Option<ObjId>,
    page: usize,
    kind: Kind,
    resources: Option<Resources<'d>>,
}

/// The carriers of a document and the annotations of its pages, in document order.
struct Walk<'d> {
    carriers: Vec<Carrier<'d>>,
    /// Page (from 1), the page object, the annotation.
    annotations: Vec<(usize, ObjId, ObjId)>,
    /// Every appearance stream of every annotation, one entry per link.
    appearances: Vec<Appearance>,
}

/// An appearance stream and the annotation that names it.
struct Appearance {
    stream: ObjId,
    /// The appearance the annotation shows: `/N` itself, or the `/N` state `/AS` names.
    shown: bool,
    page: usize,
    /// The page object holding `/Annots`.
    holder: Option<ObjId>,
    annot: ObjId,
}

/// Every resource dictionary reachable from a page; `visit` returning `false` stops the walk.
pub(crate) fn each_resources(
    doc: &Document,
    visit: &mut dyn FnMut(&Resources<'_>) -> Result<bool, ifpdf_model::Error>,
) -> Result<(), Error> {
    let walk = walk(doc)?;
    for carrier in &walk.carriers {
        if let Some(resources) = &carrier.resources
            && !visit(resources)?
        {
            break;
        }
    }
    Ok(())
}

fn walk(doc: &Document) -> Result<Walk<'_>, Error> {
    let mut out = Walk {
        carriers: Vec::new(),
        annotations: Vec::new(),
        appearances: Vec::new(),
    };
    let mut seen = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page?;
        let fallback = page.resources().clone();
        let mut queue: Vec<(ObjId, Kind)> = Vec::new();
        discover(doc, &fallback, &mut queue)?;
        out.carriers.push(Carrier {
            id: None,
            page: number,
            kind: Kind::Fresh,
            resources: Some(fallback.clone()),
        });
        if let Some(annots) = page.dict().get(b"Annots") {
            let list = match resolve(doc, annots)? {
                Some(Object::Array(items)) => items,
                _ => Vec::new(),
            };
            for item in list {
                let Object::Ref(annot) = item else {
                    continue;
                };
                if let Some(holder) = page.id() {
                    out.annotations.push((number, holder, annot));
                }
                let Some(Object::Dict(dict)) = resolve(doc, &Object::Ref(annot))? else {
                    continue;
                };
                let Some(ap) = dict.get(b"AP") else {
                    continue;
                };
                let Some(Object::Dict(ap)) = resolve(doc, ap)? else {
                    continue;
                };
                let state = dict.get(b"AS").and_then(Object::as_name);
                for key in [&b"N"[..], b"R", b"D"] {
                    let normal = key == b"N";
                    let mut found: Vec<(ObjId, bool)> = Vec::new();
                    match ap.get(key) {
                        Some(Object::Ref(id)) => match doc.value(*id)? {
                            Some(value) if value.stream().is_some() => found.push((*id, normal)),
                            Some(value) => {
                                if let Some(states) = value.dict() {
                                    for (name, entry) in states.iter() {
                                        if let Object::Ref(id) = entry {
                                            let shown = normal && Some(name.as_bytes()) == state;
                                            found.push((*id, shown));
                                        }
                                    }
                                }
                            }
                            None => {}
                        },
                        Some(Object::Dict(states)) => {
                            for (name, entry) in states.iter() {
                                if let Object::Ref(id) = entry {
                                    found.push((*id, normal && Some(name.as_bytes()) == state));
                                }
                            }
                        }
                        _ => {}
                    }
                    for (id, shown) in found {
                        queue.push((id, Kind::Fresh));
                        out.appearances.push(Appearance {
                            stream: id,
                            shown,
                            page: number,
                            holder: page.id(),
                            annot,
                        });
                    }
                }
            }
        }
        let mut at = 0;
        while let Some((id, kind)) = queue.get(at).copied() {
            at += 1;
            if !seen.insert(id) {
                continue;
            }
            let Some(value) = doc.value(id)? else {
                continue;
            };
            if value.stream().is_none() {
                continue;
            }
            let own = own_resources(doc, &value)?;
            let resources = own.or_else(|| Some(fallback.clone()));
            if let Some(resources) = &resources {
                discover(doc, resources, &mut queue)?;
            }
            out.carriers.push(Carrier {
                id: Some(id),
                page: number,
                kind,
                resources,
            });
        }
    }
    Ok(out)
}

fn own_resources<'d>(doc: &'d Document, value: &Value) -> Result<Option<Resources<'d>>, Error> {
    Ok(Resources::of(doc, value)?.value)
}

/// The carriers a resource dictionary names: form XObjects, tiling patterns, soft mask groups of
/// `ExtGState`, Type 3 glyph procedures.
fn discover(
    doc: &Document,
    resources: &Resources<'_>,
    queue: &mut Vec<(ObjId, Kind)>,
) -> Result<(), Error> {
    for (_, value) in resources.entries(Category::XObject)?.value {
        if let (Some(id), Some(stream)) = (value.id(), value.stream())
            && stream.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Form")
        {
            queue.push((id, Kind::Inherited));
        }
    }
    for (_, value) in resources.entries(Category::Pattern)?.value {
        if let (Some(id), Some(stream)) = (value.id(), value.stream())
            && stream.dict.get(b"PatternType").and_then(Object::as_int) == Some(1)
        {
            queue.push((id, Kind::Inherited));
        }
    }
    for (_, value) in resources.entries(Category::ExtGState)?.value {
        let Some(dict) = value.dict() else {
            continue;
        };
        let Some(mask) = dict.get(b"SMask") else {
            continue;
        };
        if let Some(Object::Dict(mask)) = resolve(doc, mask)?
            && let Some(Object::Ref(group)) = mask.get(b"G")
        {
            queue.push((*group, Kind::Inherited));
        }
    }
    for (_, value) in resources.entries(Category::Font)?.value {
        let Some(dict) = value.dict() else {
            continue;
        };
        if dict.get(b"Subtype").and_then(Object::as_name) != Some(b"Type3") {
            continue;
        }
        let Some(procs) = dict.get(b"CharProcs") else {
            continue;
        };
        if let Some(Object::Dict(procs)) = resolve(doc, procs)? {
            for (_, glyph) in procs.iter() {
                if let Object::Ref(id) = glyph {
                    queue.push((*id, Kind::Inherited));
                }
            }
        }
    }
    Ok(())
}

/// An edit of a carrier: the span and its new bytes (a space for a removal).
type Edit = (Span, Vec<u8>);

/// The analysis of a document's optional content.
pub(crate) struct Plan {
    /// The catalog has `/OCProperties`.
    properties: bool,
    edits: Vec<Edit>,
    /// Objects losing `/OC` (visible XObjects and annotations, appearance streams).
    keys: BTreeSet<ObjId>,
    /// Annotations removed for a hidden `/OC`: page (from 1), the page object, the annotation.
    removed: Vec<(usize, ObjId, ObjId)>,
    refusals: Vec<(Place, String)>,
    /// Carriers with a 16-bit inline image outside hidden content.
    images16: Vec<Place>,
    report: LayersReport,
}

impl Plan {
    pub(crate) fn images16(&self) -> &[Place] {
        &self.images16
    }

    pub(crate) fn refusals(&self) -> &[(Place, String)] {
        &self.refusals
    }

    /// The document has optional content to resolve.
    pub(crate) fn present(&self) -> bool {
        self.properties || !self.edits.is_empty() || !self.keys.is_empty()
    }

    pub(crate) fn is_empty(&self) -> bool {
        !self.present() && self.removed.is_empty()
    }

    /// The stream edits, prepared on `doc` before the transaction; the content of the `flattened`
    /// pages (from 1) is replaced by the flattening and is not edited.
    pub(crate) fn rewrite(&self, doc: &Document, flattened: &[usize]) -> Result<Prepared, Error> {
        let mut skip = BTreeSet::new();
        for number in flattened {
            if let Some(page) = doc.page(*number) {
                for part in page?.contents()?.value {
                    if let Some(id) = part.id() {
                        skip.insert(id);
                    }
                }
            }
        }
        let mut rewrite = Rewrite::new();
        for (span, bytes) in &self.edits {
            if skip.contains(&span.from.stream.id()) {
                continue;
            }
            rewrite.replace(Scope::Object, *span, bytes.clone());
        }
        Ok(rewrite.prepare(doc)?)
    }

    /// The edits in the caller's transaction: `/OC` keys, hidden annotations, `/OCProperties`,
    /// then the streams. The annotations of the `flattened` pages are left to the flattening.
    pub(crate) fn commit(
        &self,
        edit: &mut PageEdit<'_>,
        rewrite: Prepared,
        flattened: &[usize],
    ) -> Result<LayersReport, ifpdf_model::Error> {
        let mut report = self.report.clone();
        for id in &self.keys {
            edit.batch().edit(*id, |put| {
                if let Some(dict) = dict_of(put) {
                    dict.remove(b"OC");
                }
                Ok(())
            })?;
        }
        let mut by_page: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        for (number, page, annot) in &self.removed {
            if !flattened.contains(number) {
                by_page.entry(*page).or_default().push(*annot);
            }
        }
        for (page, gone) in by_page {
            remove_annotations(edit, page, &gone)?;
            report.annotations += gone.len();
        }
        if self.properties
            && let Some(root) = edit.batch().store().root()
        {
            edit.batch().edit(root, |put| {
                if let Some(dict) = dict_of(put) {
                    dict.remove(b"OCProperties");
                }
                Ok(())
            })?;
        }
        rewrite.commit(edit, &EditOptions::default(), &[], &[])?;
        Ok(report)
    }
}

/// Takes the annotations `gone` out of the `/Annots` of the page object `page` (its holder: the
/// page or the array object).
fn remove_annotations(
    edit: &mut PageEdit<'_>,
    page: ObjId,
    gone: &[ObjId],
) -> Result<(), ifpdf_model::Error> {
    let annots = match edit.batch().get(page)?.as_deref() {
        Some(ifpdf_model::Parsed {
            body: ifpdf_model::Body::Object(Object::Dict(dict)),
            ..
        }) => dict.get(b"Annots").cloned(),
        _ => None,
    };
    let keep = |items: &mut Vec<Object>| {
        items.retain(|item| !matches!(item, Object::Ref(id) if gone.contains(id)));
    };
    match annots {
        Some(Object::Ref(array)) => edit.batch().edit(array, |put| {
            if let Put::Object(Object::Array(items)) = put {
                keep(items);
            }
            Ok(())
        }),
        Some(Object::Array(_)) => edit.batch().edit(page, |put| {
            if let Some(dict) = dict_of(put)
                && let Some(Object::Array(mut items)) = dict.remove(b"Annots")
            {
                keep(&mut items);
                dict.insert(ifpdf_model::Name::new(&b"Annots"[..]), Object::Array(items));
            }
            Ok(())
        }),
        _ => Ok(()),
    }
}

/// The analysis (T306) of every carrier: the edits, the keys, the annotations and the refusals.
pub(crate) fn plan(doc: &Document, limits: &Limits) -> Result<Plan, Error> {
    let layers = doc.layers()?;
    let mut plan = Plan {
        properties: doc.catalog().contains_key(b"OCProperties"),
        edits: Vec::new(),
        keys: BTreeSet::new(),
        removed: Vec::new(),
        refusals: Vec::new(),
        images16: Vec::new(),
        report: LayersReport::default(),
    };
    let walk = walk(doc)?;
    let mut verdicts: BTreeMap<ObjId, bool> = BTreeMap::new();
    let mut inherited: Vec<(Place, Span)> = Vec::new();
    let mut done: BTreeSet<Span> = BTreeSet::new();
    for carrier in &walk.carriers {
        let records = match carrier.id {
            Some(id) => operators(doc, OpTarget::Stream(id))?,
            None => match doc.page(carrier.page) {
                Some(page) => operators(doc, OpTarget::Page(&page?))?,
                None => continue,
            },
        };
        let place = Place {
            page: Some(carrier.page),
            object: carrier.id,
        };
        let mut stream = Stream {
            layers: &layers,
            resources: carrier.resources.as_ref(),
            verdicts: &mut verdicts,
            plan: &mut plan,
            place,
            kind: carrier.kind,
            inherited: &mut inherited,
            done: &mut done,
        };
        stream.run(&records)?;
    }
    for (number, page, annot) in &walk.annotations {
        let Some(Object::Dict(dict)) = resolve(doc, &Object::Ref(*annot))? else {
            continue;
        };
        let Some(oc) = dict.get(b"OC") else {
            continue;
        };
        if visible(&layers, oc)? {
            plan.keys.insert(*annot);
        } else {
            plan.removed.push((*number, *page, *annot));
        }
    }
    // An appearance's own `/OC` (8.11.3.3): visible — the key goes; hidden on the shown
    // appearance — the annotation goes; hidden on another — refused (the annotation stays).
    for appearance in &walk.appearances {
        let oc = doc
            .value(appearance.stream)?
            .as_ref()
            .and_then(Value::stream)
            .and_then(|stream| stream.dict.get(b"OC").cloned());
        let Some(oc) = oc else {
            continue;
        };
        if visible(&layers, &oc)? {
            plan.keys.insert(appearance.stream);
            continue;
        }
        match appearance.holder {
            Some(holder) if appearance.shown => {
                let entry = (appearance.page, holder, appearance.annot);
                if !plan.removed.contains(&entry) {
                    plan.removed.push(entry);
                }
            }
            _ => plan.refusals.push((
                Place {
                    page: Some(appearance.page),
                    object: Some(appearance.stream),
                },
                "hidden optional content on an annotation appearance other than the one shown"
                    .into(),
            )),
        }
    }
    plan.report.keys = plan.keys.len();
    if !inherited.is_empty() {
        let modes = modes(doc, limits)?;
        for (place, span) in inherited {
            let mode = modes.get(&span).copied().unwrap_or(0);
            if mode & 0xF0 != 0 {
                plan.refusals.push((
                    place,
                    "hidden text showing under text rendering mode 4-7 (its glyphs would join the clip, ISO 32000-2, 9.3.6)".into(),
                ));
            }
        }
    }
    Ok(plan)
}

fn visible(layers: &Layers<'_>, oc: &Object) -> Result<bool, Error> {
    match oc {
        Object::Ref(_) | Object::Dict(_) => Ok(layers.visible(oc)?.value),
        _ => Ok(true),
    }
}

/// A marked-content entry of a stream.
struct Mark {
    oc: bool,
    hidden: bool,
}

struct Stream<'a, 'd> {
    layers: &'a Layers<'d>,
    resources: Option<&'a Resources<'d>>,
    verdicts: &'a mut BTreeMap<ObjId, bool>,
    plan: &'a mut Plan,
    place: Place,
    kind: Kind,
    inherited: &'a mut Vec<(Place, Span)>,
    done: &'a mut BTreeSet<Span>,
}

impl Stream<'_, '_> {
    fn refuse(&mut self, why: &str) {
        self.plan.refusals.push((self.place, why.into()));
    }

    fn edit(&mut self, span: Span, bytes: &[u8]) {
        if self.done.insert(span) {
            self.plan.edits.push((span, bytes.to_vec()));
        }
    }

    /// The verdict of an XObject's `/OC` for `Do`: `true` — painted. An XObject with `/OC` loses
    /// the key: a hidden one is not invoked any more, a visible one is painted.
    fn xobject(&mut self, name: &[u8]) -> Result<bool, Error> {
        let Some(resources) = self.resources else {
            return Ok(true);
        };
        let Some(value) = resources.lookup(Category::XObject, name)?.value else {
            return Ok(true);
        };
        let (Some(id), Some(stream)) = (value.id(), value.stream()) else {
            return Ok(true);
        };
        if let Some(known) = self.verdicts.get(&id) {
            return Ok(*known);
        }
        let shown = match stream.dict.get(b"OC") {
            Some(oc) => {
                self.plan.keys.insert(id);
                visible(self.layers, oc)?
            }
            None => true,
        };
        self.verdicts.insert(id, shown);
        Ok(shown)
    }

    /// The visibility of a `BDC /OC` properties operand: a name in `/Properties` or a dictionary.
    fn marked(&mut self, operand: Option<&Object>) -> Result<bool, Error> {
        match operand {
            Some(Object::Name(name)) => {
                let Some(resources) = self.resources else {
                    return Ok(true);
                };
                let Some(value) = resources
                    .lookup(Category::Properties, name.as_bytes())?
                    .value
                else {
                    return Ok(true);
                };
                let object = match value.id() {
                    Some(id) => Object::Ref(id),
                    None => value.object().cloned().unwrap_or(Object::Null),
                };
                visible(self.layers, &object)
            }
            Some(object @ Object::Dict(_)) => visible(self.layers, object),
            _ => Ok(true),
        }
    }

    fn run(&mut self, records: &[OpRecord]) -> Result<(), Error> {
        let mut marks: Vec<Mark> = Vec::new();
        let mut hidden = 0usize;
        let mut text = false;
        let mut dirty = false;
        let mut mode: Option<i64> = match self.kind {
            Kind::Fresh => Some(0),
            Kind::Inherited => None,
        };
        let mut saved: Vec<Option<i64>> = Vec::new();
        for record in records {
            let name = record.name.as_slice();
            let tag = record.operands.first().and_then(Object::as_name);
            if hidden == 0
                && let Some(dict) = record.inline.as_ref().and_then(|i| i.dict.as_ref())
                && [&b"BPC"[..], b"BitsPerComponent"]
                    .iter()
                    .any(|key| dict.get(key).and_then(Object::as_int) == Some(16))
            {
                self.plan.images16.push(self.place);
            }
            match name {
                b"BMC" => marks.push(Mark {
                    oc: false,
                    hidden: false,
                }),
                b"BDC" => {
                    let oc = tag == Some(b"OC");
                    let mut shut = false;
                    if oc {
                        shut = !self.marked(record.operands.get(1))?;
                        self.edit(record.span, b" ");
                        self.plan.report.spans += 1;
                        if shut {
                            self.plan.report.hidden += 1;
                            hidden += 1;
                        }
                    }
                    marks.push(Mark { oc, hidden: shut });
                }
                b"EMC" => {
                    if let Some(mark) = marks.pop() {
                        if mark.oc {
                            self.edit(record.span, b" ");
                        }
                        if mark.hidden {
                            hidden -= 1;
                            if hidden == 0 && text && dirty {
                                self.refuse("hidden text showing in a text object that continues after EMC (it moves the text position)");
                            }
                        }
                    }
                }
                b"DP" if tag == Some(b"OC") => self.edit(record.span, b" "),
                b"BT" => {
                    text = true;
                    dirty = false;
                }
                b"ET" => {
                    text = false;
                    dirty = false;
                }
                b"Td" | b"TD" | b"T*" | b"Tm" => dirty = false,
                b"q" => saved.push(mode),
                b"Q" => {
                    if let Some(previous) = saved.pop() {
                        mode = previous;
                    }
                }
                b"Tr" => mode = record.operands.first().and_then(Object::as_int),
                b"Tj" | b"TJ" | b"'" | b"\"" if hidden > 0 => {
                    match mode {
                        Some(4..=7) => self.refuse("hidden text showing under text rendering mode 4-7 (its glyphs would join the clip, ISO 32000-2, 9.3.6)"),
                        Some(_) => {}
                        None => self.inherited.push((self.place, record.span)),
                    }
                    let bytes = match name {
                        b"'" => b" T* ".to_vec(),
                        b"\"" => {
                            let mut out = b" ".to_vec();
                            for (operand, op) in record.operands.iter().zip([&b"Tw"[..], b"Tc"]) {
                                out.extend(number(operand));
                                out.push(b' ');
                                out.extend(op);
                                out.push(b' ');
                            }
                            out.extend(b"T* ");
                            out
                        }
                        _ => b" ".to_vec(),
                    };
                    self.edit(record.span, &bytes);
                    self.plan.report.operators += 1;
                    if text {
                        dirty = true;
                    }
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" if hidden > 0 => {
                    self.edit(record.span, b" n ");
                    self.plan.report.operators += 1;
                }
                b"sh" | b"BI" if hidden > 0 => {
                    self.edit(record.span, b" ");
                    self.plan.report.operators += 1;
                }
                b"Do" => {
                    let shown = match tag {
                        Some(xobject) => self.xobject(xobject)?,
                        None => true,
                    };
                    if hidden > 0 || !shown {
                        self.edit(record.span, b" ");
                        self.plan.report.operators += 1;
                    }
                }
                _ => {}
            }
        }
        if marks.iter().any(|mark| mark.oc) {
            self.refuse("an optional content span that does not close in the same stream");
        }
        Ok(())
    }
}

/// The lexeme of a numeric operand.
fn number(object: &Object) -> Vec<u8> {
    match object {
        Object::Int(value) => value.to_string().into_bytes(),
        Object::Real(real) => real.lexeme().to_vec(),
        _ => b"0".to_vec(),
    }
}

/// The text rendering modes the interpreter met at each text showing (a bit per mode), over every
/// page and its printable annotations.
fn modes(doc: &Document, limits: &Limits) -> Result<BTreeMap<Span, u8>, Error> {
    struct Modes(BTreeMap<Span, u8>);
    impl Sink for Modes {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn operator(&mut self, op: &Operator<'_>) -> Flow {
            if matches!(op.name, b"Tj" | b"TJ" | b"'" | b"\"") {
                let bit = 1u8 << (op.state.text.render & 7);
                *self.0.entry(op.span).or_default() |= bit;
            }
            Flow::Continue
        }
    }
    let options = Options {
        limits: limits.content,
        ..Options::default()
    };
    let interpreter = ifpdf_content::Interpreter::new(doc, options)?.value;
    let mut sink = Modes(BTreeMap::new());
    for number in 1..=doc.page_count() {
        if let Some(page) = doc.page(number) {
            interpreter.run(&page?, &mut sink)?;
        }
    }
    Ok(sink.0)
}
