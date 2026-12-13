//! A page as a form XObject (R6–R10): the box and matrix, the content, the group by the caller's
//! decision, the page data, the flattened printable annotations.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::write::content::{Operand, Ops};
use ifpdf_cos::{
    Body, Bytes, Dict, Error, ErrorKind, Name, ObjId, Object, Put, Slice, Stream, StreamData,
    Warning,
};

use super::walk::{Rewriter, Session, refuse_external};
use super::{
    Budget, Form, FormBoxes, FormGroup, FormOptions, Stamp, malformed, unsupported, warning,
};
use crate::annots::geometry::{IDENTITY, framed, present, resolve};
use crate::annots::{Appearance, LinkView, Place};
use crate::document::{Chain, Document};
use crate::edit::{Batch, free_pdfe, largest_pdfe, number_object, rect_object};
use crate::page::{BoxKind, Page, Rect};

/// A modified copy of an appearance: `/Type` and `/Subtype` are added (R9).
pub(crate) const SUBTYPE_ADDED: u8 = 1;
/// A modified copy of an appearance: `/Group` is removed (R9).
pub(crate) const GROUP_DROPPED: u8 = 2;

/// A form XObject refusal at the source level (R20): portfolio and XFA — as the old transfer.
pub(crate) fn source_check(source: &Document) -> Result<(), Error> {
    let catalog = source.catalog();
    if catalog
        .get(b"Collection")
        .is_some_and(|value| !matches!(value, Object::Null))
    {
        return Err(unsupported(
            source.store.root(),
            "/Collection in the catalog (a portfolio or a wrapper of a protected document): pages are not transferred",
        ));
    }
    if resolve(source, catalog.get(b"NeedsRendering"))? == Some(Object::Bool(true)) {
        return Err(unsupported(
            source.store.root(),
            "/NeedsRendering true: the content is built by XFA, pages are not transferred",
        ));
    }
    Ok(())
}

/// A dictionary by reference or direct; none — `None`; not a dictionary — a refusal.
fn dict_at(source: &Document, object: Option<&Object>, what: &str) -> Result<Option<Dict>, Error> {
    match resolve(source, object)? {
        None => Ok(None),
        Some(Object::Dict(dict)) => Ok(Some(dict)),
        Some(_) => Err(malformed(None, format!("{what} is not a dictionary"))),
    }
}

/// The form XObject `/Matrix` (R6) by `/UserUnit` u, the box and the rotation r.
fn page_matrix(u: f64, bbox: &Rect, rotate: u16) -> [f64; 6] {
    let (x0, y0, x1, y1) = (bbox.left, bbox.bottom, bbox.right, bbox.top);
    match rotate {
        90 => [0.0, -u, u, 0.0, -u * y0, u * x1],
        180 => [-u, 0.0, 0.0, -u, u * x1, u * y1],
        270 => [0.0, u, -u, 0.0, u * y1, -u * x0],
        _ => [u, 0.0, 0.0, u, -u * x0, -u * y0],
    }
}

/// The page resources in the form XObject (R7).
#[derive(Clone)]
enum Resources {
    /// An indirect dictionary: a reference to the copy.
    Ref(ObjId),
    /// Direct or inherited direct: a direct copy.
    Direct(Dict),
    /// None: `<< >>`.
    Empty,
}

/// The form XObject data (R7).
#[derive(Clone)]
enum Content {
    /// A raw slice of one stream and its codec keys.
    Raw {
        keys: Vec<(Name, Object)>,
        data: Slice,
    },
    /// A join of parts by LF (an empty one — no `/Contents`).
    Plain(Vec<u8>),
}

/// The form XObject group (R8).
#[derive(Clone)]
enum Group {
    None,
    /// A direct dictionary in source terms.
    Direct(Dict),
    /// An indirect `/Group` of the source (`AsIs`).
    Ref(ObjId),
}

/// What `/Ai` refers to: a copy of the appearance through the map, a modified copy of the call or
/// of the registry.
#[derive(Clone, Copy)]
enum Target {
    Source(ObjId),
    Slot(u32),
    Fixed(ObjId),
}

/// An annotation being flattened, inside `q … Q` and its `/OC` marked-content wrapper.
struct Stamped {
    drawn: Drawn,
    oc: Option<Object>,
}

/// What a [`Stamped`] writes.
enum Drawn {
    /// The appearance form, modified by `edits`, with the matrix A (§12.5.5).
    Form {
        appearance: ObjId,
        edits: u8,
        matrix: [f64; 6],
    },
    /// The border of a `Link` without `/AP`, the twin operators inline
    /// ([`crate::LinkBorder::content`]; brief S1-156, D7).
    Border(String),
}

impl Stamped {
    /// The appearance form, `edits` and the matrix of a stamp; `None` for a border.
    fn form(&self) -> Option<(ObjId, u8, [f64; 6])> {
        match self.drawn {
            Drawn::Form {
                appearance,
                edits,
                matrix,
            } => Some((appearance, edits, matrix)),
            Drawn::Border(_) => None,
        }
    }
}

/// Reading a page for the form XObject.
struct PagePlan {
    bbox: Rect,
    matrix: Option<[f64; 6]>,
    resources: Resources,
    /// The page resource dictionary (for the resources of an outer form XObject).
    resource_dict: Dict,
    content: Content,
    group: Group,
    page_data: Vec<(Name, Object)>,
    stamps: Vec<Stamped>,
}

/// The decompression of one `forms` call: the `/Contents` parts of all pages and the `Link` border
/// texts stamped inline (brief S1-156, D7) — one `file_bytes` budget of the target; the group
/// profiles — one `file_bytes` budget of the source (the input and output of the
/// [`profile_header`] reads). The header of each profile is read once per registry: `known` — read
/// by earlier calls, `headers` — by this one.
struct Decoding<'t> {
    content: Budget,
    profiles: Budget,
    known: &'t BTreeMap<ObjId, Vec<u8>>,
    headers: BTreeMap<ObjId, Vec<u8>>,
}

/// The reasons of the annotations not transferred by the call.

#[derive(Default)]
struct Dropped {
    reasons: BTreeSet<&'static str>,
    page_intents: usize,
}

/// The form XObjects of the pages `pages` (R6–R10): the places of the outer form XObjects — in list
/// order, then for each new page `/C`, the modified copies of appearances and the closure (R3).
pub(crate) fn plan(
    session: &mut Session<'_, '_>,
    batch: &Batch<'_>,
    pages: &[usize],
    options: &FormOptions,
) -> Result<Vec<Form>, Error> {
    let tr = session.tr;
    let source = tr.source;
    let mut decoding = Decoding {
        content: Budget::new(batch.store().limits().file_bytes),
        profiles: Budget::new(source.limits.file_bytes),
        known: &tr.headers,
        headers: BTreeMap::new(),
    };
    let mut forms = Vec::with_capacity(pages.len());
    let mut plans = Vec::new();
    let mut dropped = Dropped::default();
    for &number in pages {
        let key = (number, options.clone());
        if let Some(form) = session.tr.forms.get(&key) {
            session.alive(batch, form.id)?;
            forms.push(form.clone());
            continue;
        }
        if let Some(form) = session.forms.get(&key) {
            forms.push(form.clone());
            continue;
        }
        let page = source
            .page(number)
            .ok_or_else(|| super::argument(format!("no page {number}")))??;
        let (plan, form) = read(session, &page, options, &mut decoding, &mut dropped)?;
        let outer = session.reserve()?;
        let form = Form {
            id: session.id_of(outer)?,
            ..form
        };
        session.forms.insert(key, form.clone());
        forms.push(form);
        plans.push((outer, plan));
    }
    session.headers = decoding.headers;
    for (outer, plan) in plans {
        place(session, batch, outer, plan)?;
    }
    finish_warnings(session, &dropped);
    Ok(forms)
}

/// The call warnings about what was not transferred.
fn finish_warnings(session: &mut Session<'_, '_>, dropped: &Dropped) {
    let report = &session.report;
    if !report.dropped.is_empty() {
        let total: usize = report.dropped.values().sum();
        let list = report
            .dropped
            .iter()
            .map(|(name, count)| format!("{} {count}", String::from_utf8_lossy(name.as_bytes())))
            .collect::<Vec<_>>()
            .join(", ");
        let reasons = dropped
            .reasons
            .iter()
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        session.warnings.push(warning(
            "transfer.annotations",
            format!("annotations not transferred: {total} ({list}); reasons: {reasons}"),
        ));
    }
    if dropped.page_intents > 0 {
        session.warnings.push(warning(
            "transfer.page_output_intent",
            format!(
                "/OutputIntents of the page is not transferred into the form (Table 95): pages {}",
                dropped.page_intents
            ),
        ));
    }
}

/// Read a page: box, matrix, resources, content, group, data, annotations.
fn read(
    session: &mut Session<'_, '_>,
    page: &Page<'_>,
    options: &FormOptions,
    decoding: &mut Decoding<'_>,
    dropped: &mut Dropped,
) -> Result<(PagePlan, Form), Error> {
    let source = session.tr.source;
    let bbox = match options.clip {
        BoxKind::Crop => page.crop_box(),
        kind => page.effective(kind)?.value,
    };
    let u = page.user_unit();
    let rotate = page.rotate();
    let m = page_matrix(u, &bbox, rotate);
    let matrix = (m != IDENTITY).then_some(m);
    let (w, h) = (bbox.right - bbox.left, bbox.top - bbox.bottom);
    let size = if rotate == 90 || rotate == 270 {
        (u * h, u * w)
    } else {
        (u * w, u * h)
    };
    let boxes = FormBoxes {
        media: framed(&page.effective(BoxKind::Media)?.value, &m),
        crop: framed(&page.effective(BoxKind::Crop)?.value, &m),
        bleed: framed(&page.effective(BoxKind::Bleed)?.value, &m),
        trim: framed(&page.effective(BoxKind::Trim)?.value, &m),
        art: framed(&page.effective(BoxKind::Art)?.value, &m),
    };
    let held = page.resources();
    let resources = match (held.id(), held.holder()) {
        (Some(id), _) => Resources::Ref(id),
        (None, Some(_)) => Resources::Direct(held.dict().clone()),
        (None, None) => Resources::Empty,
    };
    let resource_dict = held.dict().clone();
    let content = content(source, page, &mut decoding.content)?;
    let (group, isolated) = group(session, page, options.group, decoding)?;
    let dict = page.dict();
    let mut page_data = Vec::new();
    let mut has_data = false;
    for key in ["Metadata", "PieceInfo", "LastModified"] {
        let value = dict.get(key.as_bytes());
        if let Some(value) = value
            && present(source, Some(value))
        {
            has_data = true;
            if options.page_data {
                page_data.push((Name::new(key), value.clone()));
            }
        }
    }
    if has_data && !options.page_data {
        session.report.page_data_left += 1;
    }
    if present(source, dict.get(b"OutputIntents")) {
        dropped.page_intents += 1;
    }
    let stamps = stamps(session, page, options, &mut decoding.content, dropped)?;
    let form = Form {
        id: ObjId::new(0, 0),
        size,
        boxes,
        isolated,
    };
    Ok((
        PagePlan {
            bbox,
            matrix,
            resources,
            resource_dict,
            content,
            group,
            page_data,
            stamps,
        },
        form,
    ))
}

/// The content (R7): one stream — a raw slice; two or more parts — a join by LF.
fn content(source: &Document, page: &Page<'_>, budget: &mut Budget) -> Result<Content, Error> {
    let parts = page.contents()?.value;
    let streams: Vec<(&Stream, ObjId)> = parts
        .iter()
        .filter_map(|part| part.stream().map(|stream| (stream, part.holder())))
        .collect();
    if let [(stream, id)] = streams.as_slice() {
        refuse_external(&stream.dict, *id, "content stream")?;
        let keys = ["Filter", "DecodeParms", "DL"]
            .iter()
            .filter_map(|key| {
                stream
                    .dict
                    .get(key.as_bytes())
                    .map(|value| (Name::new(*key), value.clone()))
            })
            .collect();
        return Ok(Content::Raw {
            keys,
            data: stream.data.clone(),
        });
    }
    let mut joined = Vec::new();
    for (index, (stream, _)) in streams.iter().enumerate() {
        if index > 0 {
            joined.push(b'\n');
        }
        budget.decode(source, stream, |chunk| {
            joined.extend_from_slice(chunk);
        })?;
    }
    Ok(Content::Plain(joined))
}

/// The form XObject group (R8) and `Form::isolated`.
fn group(
    session: &mut Session<'_, '_>,
    page: &Page<'_>,
    choice: FormGroup,
    decoding: &mut Decoding<'_>,
) -> Result<(Group, Option<bool>), Error> {
    let source = session.tr.source;
    let value = page.group()?.value;
    let dict = value.as_ref().and_then(|value| value.dict().cloned());
    let transparency = match &dict {
        Some(dict) => {
            resolve(source, dict.get(b"S"))?
                .as_ref()
                .and_then(Object::as_name)
                == Some(b"Transparency")
        }
        None => false,
    };
    let fresh = || {
        Dict::from_pairs(vec![
            (Name::new("S"), Object::Name(Name::new("Transparency"))),
            (Name::new("I"), Object::Bool(true)),
        ])
    };
    Ok(match choice {
        FormGroup::Isolate => match (&dict, transparency) {
            (Some(dict), true) => {
                if let Some(space) = dict.get(b"CS") {
                    group_space(source, space, page.holder(), decoding)?;
                }
                let mut copy = dict.clone();
                copy.insert(Name::new("I"), Object::Bool(true));
                (Group::Direct(copy), Some(true))
            }
            _ => (Group::Direct(fresh()?), Some(true)),
        },
        FormGroup::Drop => {
            if value.is_some() {
                session.report.groups_dropped += 1;
            }
            (Group::None, None)
        }
        FormGroup::AsIs => match (&value, &dict) {
            (Some(value), Some(dict)) => {
                let isolated = transparency.then(|| {
                    matches!(
                        resolve(source, dict.get(b"I")).ok().flatten(),
                        Some(Object::Bool(true))
                    )
                });
                match value.id() {
                    Some(id) => (Group::Ref(id), isolated),
                    None => (Group::Direct(dict.clone()), isolated),
                }
            }
            _ => {
                if value.is_some() {
                    session.report.groups_dropped += 1;
                }
                (Group::None, None)
            }
        },
    })
}

/// `/CS` of an isolated group (R8): Lab, Pattern, Indexed, Separation, DeviceN and
/// luminance-chrominance ICCBased — `Unsupported` (Table 147, §11.3.4).
fn group_space(
    source: &Document,
    space: &Object,
    place: ObjId,
    decoding: &mut Decoding<'_>,
) -> Result<(), Error> {
    let refused = |what: &str| {
        unsupported(
            Some(place),
            format!(
                "page group /CS is {what}: such a space is forbidden for an isolated group (ISO 32000-1 Table 147, §11.3.4)"
            ),
        )
    };
    let resolved = resolve(source, Some(space))?;
    let (family, profile) = match &resolved {
        Some(Object::Name(name)) => (name.as_bytes().to_vec(), None),
        Some(Object::Array(items)) => {
            let family = resolve(source, items.first())?;
            let Some(Object::Name(name)) = family else {
                return Err(refused("array without a family name"));
            };
            (name.as_bytes().to_vec(), items.get(1).cloned())
        }
        _ => return Err(refused("neither a name nor an array")),
    };
    match family.as_slice() {
        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"CalGray" | b"CalRGB" => Ok(()),
        b"ICCBased" => {
            let header = profile_header(source, profile.as_ref(), place, decoding)?;
            match header.get(16..20) {
                Some(b"Lab " | b"Luv " | b"YCbr" | b"Yxy " | b"HSV " | b"HLS ") => {
                    Err(refused(&format!(
                        "ICCBased with a luminance-chrominance profile ({})",
                        String::from_utf8_lossy(header.get(16..20).unwrap_or_default())
                    )))
                }
                _ => Ok(()),
            }
        }
        other => Err(refused(&String::from_utf8_lossy(other))),
    }
}

/// The smallest limit of the fast read of a group profile header: the output of the decompression
/// links.
const HEAD: usize = 64 * 1024;

#[cfg(test)]
thread_local! {
    /// The reads of group profile streams (a test of the header cache in the registry).
    pub(crate) static PROFILE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The first 20 bytes of a decompressed ICC profile (ICC.1, header; R8), once per profile and
/// registry:
/// - data in an external file — `Unsupported`, as for other streams;
/// - a stream without filters — the first 20 raw bytes;
/// - otherwise decompression with a link output limit not less than [`HEAD`] and the raw bytes of
///   the stream (chains `ASCII85Decode`/`ASCIIHexDecode` before Flate fit); `Limit` with 20
///   collected — success;
/// - not collected (a predictor row or a chain link larger than the limit) — decompression in full.
///
/// Each decompression charges the profile budget of the call (the source's `file_bytes`) for both
/// the input — the raw bytes of the stream — and the output of the links: a stream that gives
/// output only after a long time, and streams with shared bytes do not get around the limit by the
/// sum of the profiles.
///
/// Does not decompress or is shorter — `Malformed`.
fn profile_header(
    source: &Document,
    profile: Option<&Object>,
    place: ObjId,
    decoding: &mut Decoding<'_>,
) -> Result<Vec<u8>, Error> {
    let bad = |text: String| malformed(Some(place), format!("page group ICCBased profile: {text}"));
    let Some(Object::Ref(id)) = profile else {
        return Err(bad("not a reference to a stream".into()));
    };
    if let Some(header) = decoding.known.get(id).or_else(|| decoding.headers.get(id)) {
        return Ok(header.clone());
    }
    // A reference chain to its end (§7.3.10; S1-180 D3).
    let end = match source.follow(*id)? {
        Chain::End(end) => end,
        Chain::Loop(at) => {
            let what = "page group ICCBased profile";
            return Err(crate::read::looped(&source.store, Some(place), what, at));
        }
    };
    let parsed = source
        .get(end)?
        .ok_or_else(|| bad("reference to a missing object".into()))?;
    let Body::Stream(stream) = &parsed.body else {
        return Err(bad("not a stream".into()));
    };
    refuse_external(&stream.dict, *id, "page group ICCBased profile")?;
    #[cfg(test)]
    PROFILE_READS.with(|reads| reads.set(reads.get() + 1));
    let take = |header: &mut Vec<u8>, chunk: &[u8]| {
        let room = 20usize.saturating_sub(header.len());
        header.extend_from_slice(chunk.get(..room.min(chunk.len())).unwrap_or_default());
    };
    let mut header = Vec::with_capacity(20);
    let unfiltered = match stream.dict.get(b"Filter") {
        None => true,
        Some(Object::Array(items)) => items.is_empty(),
        Some(_) => false,
    };
    let quick = if unfiltered {
        take(&mut header, stream.data.get(..20).unwrap_or(&stream.data));
        Ok(())
    } else {
        decoding.profiles.charge(stream.data.len())?;
        let cap = HEAD.max(stream.data.len()).min(decoding.profiles.left());
        let mut budget = Budget::new(cap);
        let result = budget
            .decode(source, stream, |chunk| take(&mut header, chunk))
            .map(|_| ());
        // A refusal by the limit — the output of some link reached `cap`: all of it is charged.
        let spent = match &result {
            Err(error) if error.kind == ErrorKind::Limit => cap,
            _ => cap.saturating_sub(budget.left()),
        };
        decoding.profiles.charge(spent)?;
        result
    };
    match quick {
        Err(error) if error.kind != ErrorKind::Limit => {
            return Err(bad(format!("does not decompress: {}", error.message)));
        }
        Err(_) if header.len() < 20 => {
            header.clear();
            decoding.profiles.charge(stream.data.len())?;
            decoding
                .profiles
                .decode(source, stream, |chunk| take(&mut header, chunk))
                .map_err(|error| match error.kind {
                    ErrorKind::Limit => error,
                    _ => bad(format!("does not decompress: {}", error.message)),
                })?;
        }
        _ => {}
    }
    if header.len() < 20 {
        return Err(bad(format!("shorter than 20 bytes ({})", header.len())));
    }
    decoding.headers.insert(*id, header.clone());
    Ok(header)
}

/// The page annotations (R9): what is flattened, what is not transferred, what is a refusal. The
/// `Link` border texts are charged to `budget`, the content budget of the call.
fn stamps(
    session: &mut Session<'_, '_>,
    page: &Page<'_>,
    options: &FormOptions,
    budget: &mut Budget,
    dropped: &mut Dropped,
) -> Result<Vec<Stamped>, Error> {
    let source = session.tr.source;
    let annotations = page.annotations()?.value;
    let mut stamps = Vec::new();
    for annotation in &annotations {
        let subtype = annotation.subtype.clone();
        let place = annotation.id.or(Some(annotation.value.holder()));
        let mut drop = |reason: &'static str, session: &mut Session<'_, '_>| {
            *session.report.dropped.entry(subtype.clone()).or_default() += 1;
            dropped.reasons.insert(reason);
        };
        if options.annotations == Stamp::None {
            drop("stamping is off", session);
            continue;
        }
        if !annotation.printed() {
            drop("non-printing", session);
            continue;
        }
        let refuse = |what: &str| {
            unsupported(
                place,
                format!(
                    "printable annotation {}: {what} — it cannot be stamped correctly",
                    String::from_utf8_lossy(subtype.as_bytes())
                ),
            )
        };
        // The selection is a shared place function (brief S1-57, P2 step 1); `TrapNet` is a
        // transfer refusal by its own check, after the appearance and `Synth`, as before.
        let placed = annotation.placement(source)?;
        match placed {
            // Brief S1-156, D7: the border of a `Link` the render draws is stamped inline, as
            // `-dPreserveAnnots=false` writes it into the page content (D6); the D4 shapes gs
            // draws nothing of are dropped.
            Place::Own if subtype.as_bytes() == b"Link" => {
                let mut reads = source;
                let note = |note: crate::BorderNote| Warning {
                    code: note.code,
                    text: note.text.into(),
                    object: place,
                    offset: None,
                };
                match annotation.link_view(&mut reads)? {
                    LinkView::Border(border, builder) => {
                        // Many annotations may share one dash array: the stamped text grows as
                        // their product, so each is charged to the content budget of the call.
                        let text = border.content();
                        budget.charge(text.len()).map_err(|error| Error {
                            message: "transfer decompression budget exceeded (Link border)".into(),
                            object: place,
                            ..error
                        })?;
                        session.warnings.extend(builder.map(note));
                        *session.report.stamped.entry(subtype.clone()).or_default() += 1;
                        stamps.push(Stamped {
                            drawn: Drawn::Border(text),
                            oc: annotation.stamp_oc(source),
                        });
                    }
                    LinkView::Stop => drop("nothing drawn, as gs", session),
                    LinkView::Empty(builder) => {
                        session.warnings.extend(builder.map(note));
                        drop("no appearance (gs own appearance)", session);
                    }
                    LinkView::Other => drop("no appearance (gs own appearance)", session),
                }
                continue;
            }
            Place::Own => {
                drop("no appearance (gs own appearance)", session);
                continue;
            }
            Place::Empty => {
                drop("empty appearance", session);
                continue;
            }
            Place::Synth => {
                drop("gs own drawing (Link border, Popup window)", session);
                continue;
            }
            _ => {}
        }
        if subtype.as_bytes() == b"TrapNet" {
            return Err(refuse("TrapNet"));
        }
        let (app_id, matrix, missing, oc) = match placed {
            Place::Stamp {
                appearance,
                matrix,
                type_missing,
                subtype_missing,
                oc,
            } => (appearance, matrix, type_missing || subtype_missing, oc),
            // The reason from `repair()` — with the former S1-33 refusal prefix.
            Place::Refuse(what) if annotation.repair() == Some(what) => {
                return Err(refuse(&format!("gs repair ({what})")));
            }
            Place::Refuse(what) => return Err(refuse(what)),
            Place::ZeroRect { .. } | Place::FlatBBox | Place::Own | Place::Empty | Place::Synth => {
                drop("zero area", session);
                continue;
            }
        };
        let mut edits = 0;
        if missing {
            edits |= SUBTYPE_ADDED;
        }
        let grouped = match annotation.appearance() {
            Appearance::Stream(value) => value.dict().is_some_and(|app| app.contains_key(b"Group")),
            _ => false,
        };
        if options.group == FormGroup::Drop && grouped {
            edits |= GROUP_DROPPED;
        }
        *session.report.stamped.entry(subtype.clone()).or_default() += 1;
        stamps.push(Stamped {
            drawn: Drawn::Form {
                appearance: app_id,
                edits,
                matrix,
            },
            oc,
        });
    }
    Ok(stamps)
}

/// A modified copy of an appearance (R9): the source dictionary with an edit.
fn edited_dict(dict: &Dict, edits: u8) -> Result<Dict, Error> {
    let mut pairs = Vec::with_capacity(dict.len() + 2);
    if edits & SUBTYPE_ADDED != 0 {
        pairs.push((Name::new("Type"), Object::Name(Name::new("XObject"))));
        pairs.push((Name::new("Subtype"), Object::Name(Name::new("Form"))));
    }
    for (key, value) in dict.iter() {
        let skip = (edits & SUBTYPE_ADDED != 0 && matches!(key.as_bytes(), b"Type" | b"Subtype"))
            || (edits & GROUP_DROPPED != 0 && key.as_bytes() == b"Group");
        if !skip {
            pairs.push((key.clone(), value.clone()));
        }
    }
    Dict::from_pairs(pairs)
}

/// A resource category subdictionary in source terms.
fn category(source: &Document, resources: &Dict, key: &[u8]) -> Result<Dict, Error> {
    Ok(dict_at(source, resources.get(key), "resource subdictionary")?.unwrap_or_default())
}

/// The names `pdfeN` in a row from the greatest used + 1 (R9).
fn names(taken: &BTreeSet<Name>, count: usize) -> Result<Vec<Name>, Error> {
    let largest = largest_pdfe(taken.iter());
    let mut out = Vec::with_capacity(count);
    let mut avoid = taken.clone();
    for k in 0..count {
        let name = largest
            .checked_add(k as u64 + 1)
            .map(|n| Name::new(format!("pdfe{n}")))
            .filter(|name| !avoid.contains(name));
        let name = match name {
            Some(name) => name,
            None => free_pdfe(&Dict::default(), &avoid)
                .ok_or_else(|| unsupported(None, "no free name pdfeN for the form"))?,
        };
        avoid.insert(name.clone());
        out.push(name);
    }
    Ok(out)
}

/// The places and walk of one page (R3) and the values of its objects (R6–R10).
fn place(
    session: &mut Session<'_, '_>,
    batch: &Batch<'_>,
    outer: u32,
    plan: PagePlan,
) -> Result<(), Error> {
    let source = session.tr.source;
    let inner = if plan.stamps.is_empty() {
        None
    } else {
        Some(session.reserve()?)
    };
    // Modified copies of appearances: of the registry, of the call or a new place. One target per
    // appearance form, in the order of the stamps; a border has none.
    let mut targets = Vec::with_capacity(plan.stamps.len());
    let mut fresh: BTreeMap<u32, (ObjId, u8)> = BTreeMap::new();
    for (appearance, edits, _) in plan.stamps.iter().filter_map(Stamped::form) {
        if edits == 0 {
            targets.push(Target::Source(appearance));
            continue;
        }
        let key = (appearance, edits);
        if let Some(copy) = session.tr.changed.get(&key) {
            session.alive(batch, *copy)?;
            targets.push(Target::Fixed(*copy));
        } else if let Some(index) = session.changed.get(&key) {
            targets.push(Target::Slot(*index));
        } else {
            let index = session.reserve()?;
            session.changed.insert(key, index);
            fresh.insert(index, (appearance, edits));
            targets.push(Target::Slot(index));
        }
        if edits & SUBTYPE_ADDED != 0 {
            session.report.appearance_subtypes_added += 1;
        }
        if edits & GROUP_DROPPED != 0 {
            session.report.appearance_groups_dropped += 1;
        }
    }
    // The closure: resources, codec keys, group, page data, appearances, `/OC`. In the closure of
    // resources and flattened appearances a form XObject without its own `/Resources` is a refusal
    // (part Ts6 of S1-50, T5).
    session.refuse_bare_forms = true;
    match &plan.resources {
        Resources::Ref(id) => session.walk(batch, vec![*id])?,
        Resources::Direct(dict) => session.walk_value(batch, &Object::Dict(dict.clone()))?,
        Resources::Empty => {}
    }
    session.refuse_bare_forms = false;
    if let Content::Raw { keys, .. } = &plan.content {
        for (_, value) in keys {
            session.walk_value(batch, value)?;
        }
    }
    match &plan.group {
        Group::Ref(id) => session.walk(batch, vec![*id])?,
        Group::Direct(dict) => session.walk_value(batch, &Object::Dict(dict.clone()))?,
        Group::None => {}
    }
    for (_, value) in &plan.page_data {
        session.walk_value(batch, value)?;
    }
    let mut edited = BTreeMap::new();
    let mut walked = targets.iter();
    for stamp in &plan.stamps {
        let target = match stamp.drawn {
            Drawn::Form { .. } => walked.next(),
            Drawn::Border(_) => None,
        };
        session.refuse_bare_forms = true;
        match target {
            None => {}
            Some(target) => match target {
                Target::Source(id) => session.walk(batch, vec![*id])?,
                Target::Slot(index) => {
                    if let Some((app, edits)) = fresh.remove(index) {
                        let parsed = source.get(app)?.ok_or_else(|| {
                            malformed(Some(app), "annotation appearance is missing")
                        })?;
                        let Body::Stream(stream) = &parsed.body else {
                            return Err(malformed(
                                Some(app),
                                "annotation appearance is not a stream",
                            ));
                        };
                        refuse_external(&stream.dict, app, "annotation appearance")?;
                        let dict = edited_dict(&stream.dict, edits)?;
                        let mut without_length = dict.clone();
                        without_length.remove(b"Length");
                        session.walk_value(batch, &Object::Dict(without_length))?;
                        edited.insert(*index, (dict, stream.data.clone()));
                    }
                }
                Target::Fixed(_) => {}
            },
        }
        session.refuse_bare_forms = false;
        if let Some(oc) = &stamp.oc {
            session.walk_value(batch, oc)?;
        }
    }
    for (index, (dict, data)) in edited {
        session.fill(
            index,
            Box::new(move |rw: &mut Rewriter<'_>| {
                Ok(Put::Stream {
                    dict: rw.copy_dict(&dict)?,
                    data: StreamData::Encoded(data),
                })
            }),
        );
    }
    let ids = |session: &Session<'_, '_>, target: &Target| -> Result<Option<ObjId>, Error> {
        Ok(match target {
            Target::Source(_) => None,
            Target::Slot(index) => Some(session.id_of(*index)?),
            Target::Fixed(id) => Some(*id),
        })
    };
    let resolved_targets = targets
        .iter()
        .map(|target| Ok((*target, ids(session, target)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    match inner {
        None => {
            let plan_resources = plan.resources.clone();
            session.fill(
                outer,
                Box::new(move |rw: &mut Rewriter<'_>| {
                    let mut pairs = head(&plan.bbox, plan.matrix.as_ref())?;
                    pairs.push((
                        Name::new("Resources"),
                        resources_object(rw, &plan_resources)?,
                    ));
                    group_pairs(rw, &plan.group, &mut pairs)?;
                    for (key, value) in &plan.page_data {
                        pairs.push((key.clone(), rw.object(value)?));
                    }
                    stream_put(rw, pairs, &plan.content)
                }),
            );
        }
        Some(inner) => {
            let inner_id = session.id_of(inner)?;
            // The resources of an outer form XObject: the page resources and the own names `pdfeN`.
            let xobjects = category(source, &plan.resource_dict, b"XObject")?;
            let properties = category(source, &plan.resource_dict, b"Properties")?;
            let mut taken_x: BTreeSet<Name> = xobjects.iter().map(|(k, _)| k.clone()).collect();
            let mut taken_p: BTreeSet<Name> = properties.iter().map(|(k, _)| k.clone()).collect();
            for (appearance, _, _) in plan.stamps.iter().filter_map(Stamped::form) {
                let parsed = source.get(appearance)?;
                if let Some(Body::Stream(stream)) = parsed.as_deref().map(|p| &p.body) {
                    let own = dict_at(
                        source,
                        stream.dict.get(b"Resources"),
                        "appearance /Resources",
                    )?
                    .unwrap_or_default();
                    taken_x.extend(
                        category(source, &own, b"XObject")?
                            .iter()
                            .map(|(k, _)| k.clone()),
                    );
                    taken_p.extend(
                        category(source, &own, b"Properties")?
                            .iter()
                            .map(|(k, _)| k.clone()),
                    );
                }
            }
            let x_names = names(&taken_x, targets.len() + 1)?;
            let oc_count = plan
                .stamps
                .iter()
                .filter(|stamp| stamp.oc.is_some())
                .count();
            let p_names = names(&taken_p, oc_count)?;
            let mut ops = Ops::new();
            let mut operand_names = x_names.iter();
            let inner_name = operand_names
                .next()
                .cloned()
                .unwrap_or_else(|| Name::new("pdfe1"));
            ops.op(&[], "q")?;
            ops.op(&[Operand::Name(inner_name.as_bytes())], "Do")?;
            ops.op(&[], "Q")?;
            let mut data = ops.into_bytes();
            let mut own_x = vec![(inner_name.clone(), Own::Fixed(inner_id))];
            let mut own_p = Vec::new();
            let mut p_iter = p_names.iter();
            let mut forms = resolved_targets.iter().zip(operand_names);
            for stamp in &plan.stamps {
                let mut ops = Ops::new();
                ops.op(&[], "q")?;
                let marked = match &stamp.oc {
                    Some(oc) => {
                        let property = p_iter.next().cloned().unwrap_or_else(|| Name::new("pdfe1"));
                        ops.op(
                            &[Operand::Name(b"OC"), Operand::Name(property.as_bytes())],
                            "BDC",
                        )?;
                        own_p.push((property, oc.clone()));
                        true
                    }
                    None => false,
                };
                match &stamp.drawn {
                    Drawn::Form { matrix, .. } => {
                        // One target and one name per appearance form, in order.
                        let Some(((target, fixed), name)) = forms.next() else {
                            return Err(unsupported(None, "no name pdfeN for an appearance"));
                        };
                        ops.op(&matrix.map(Operand::Num), "cm")?;
                        ops.op(&[Operand::Name(name.as_bytes())], "Do")?;
                        own_x.push((
                            name.clone(),
                            match (target, fixed) {
                                (Target::Source(id), _) => Own::Source(*id),
                                (_, Some(id)) => Own::Fixed(*id),
                                (_, None) => Own::Fixed(ObjId::new(0, 0)),
                            },
                        ));
                        data.extend_from_slice(ops.as_bytes());
                    }
                    // The twin operators in the resources of the outer form, the page's.
                    Drawn::Border(text) => {
                        data.extend_from_slice(ops.as_bytes());
                        data.extend_from_slice(text.as_bytes());
                        data.push(b'\n');
                    }
                }
                let mut ops = Ops::new();
                if marked {
                    ops.op(&[], "EMC")?;
                }
                ops.op(&[], "Q")?;
                data.extend_from_slice(ops.as_bytes());
            }
            let outer_plan = OuterPlan {
                resource_dict: plan.resource_dict.clone(),
                xobjects,
                properties,
                own_x,
                own_p,
            };
            let inner_resources = plan.resources.clone();
            let bbox = plan.bbox;
            let content = plan.content.clone();
            session.fill(
                inner,
                Box::new(move |rw: &mut Rewriter<'_>| {
                    let mut pairs = head(&bbox, None)?;
                    pairs.push((
                        Name::new("Resources"),
                        resources_object(rw, &inner_resources)?,
                    ));
                    stream_put(rw, pairs, &content)
                }),
            );
            session.fill(
                outer,
                Box::new(move |rw: &mut Rewriter<'_>| {
                    let mut pairs = head(&plan.bbox, plan.matrix.as_ref())?;
                    pairs.push((Name::new("Resources"), outer_plan.build(rw)?));
                    group_pairs(rw, &plan.group, &mut pairs)?;
                    for (key, value) in &plan.page_data {
                        pairs.push((key.clone(), rw.object(value)?));
                    }
                    stream_put(rw, pairs, &Content::Plain(data))
                }),
            );
        }
    }
    Ok(())
}

/// The own resource entry of an outer form XObject: a copy of the source object or a target number.
#[derive(Clone)]
enum Own {
    Source(ObjId),
    Fixed(ObjId),
}

/// The resources of an outer form XObject (R9) in source terms.
struct OuterPlan {
    resource_dict: Dict,
    xobjects: Dict,
    properties: Dict,
    own_x: Vec<(Name, Own)>,
    own_p: Vec<(Name, Object)>,
}

impl OuterPlan {
    fn build(&self, rw: &mut Rewriter<'_>) -> Result<Object, Error> {
        let merged =
            |rw: &mut Rewriter<'_>, page: &Dict, own: &[(Name, Object)], ids: &[(Name, Own)]| {
                let mut pairs = Vec::new();
                for (key, value) in page.iter() {
                    pairs.push((key.clone(), rw.object(value)?));
                }
                for (key, value) in ids {
                    pairs.push((
                        key.clone(),
                        match value {
                            Own::Source(id) => rw.object(&Object::Ref(*id))?,
                            Own::Fixed(id) => Object::Ref(*id),
                        },
                    ));
                }
                for (key, value) in own {
                    pairs.push((key.clone(), rw.object(value)?));
                }
                Dict::from_pairs(pairs).map(Object::Dict)
            };
        let mut pairs = Vec::new();
        let (mut x_done, mut p_done) = (false, false);
        for (key, value) in self.resource_dict.iter() {
            match key.as_bytes() {
                b"XObject" => {
                    x_done = true;
                    pairs.push((key.clone(), merged(rw, &self.xobjects, &[], &self.own_x)?));
                }
                b"Properties" if !self.own_p.is_empty() => {
                    p_done = true;
                    pairs.push((key.clone(), merged(rw, &self.properties, &self.own_p, &[])?));
                }
                _ => pairs.push((key.clone(), rw.object(value)?)),
            }
        }
        if !x_done {
            pairs.push((
                Name::new("XObject"),
                merged(rw, &Dict::default(), &[], &self.own_x)?,
            ));
        }
        if !p_done && !self.own_p.is_empty() {
            pairs.push((
                Name::new("Properties"),
                merged(rw, &Dict::default(), &self.own_p, &[])?,
            ));
        }
        Dict::from_pairs(pairs).map(Object::Dict)
    }
}

/// `/Type /XObject /Subtype /Form /BBox [/Matrix]`.
fn head(bbox: &Rect, matrix: Option<&[f64; 6]>) -> Result<Vec<(Name, Object)>, Error> {
    let mut pairs = vec![
        (Name::new("Type"), Object::Name(Name::new("XObject"))),
        (Name::new("Subtype"), Object::Name(Name::new("Form"))),
        (Name::new("BBox"), rect_object(bbox)?),
    ];
    if let Some(m) = matrix {
        pairs.push((
            Name::new("Matrix"),
            Object::Array(
                m.iter()
                    .map(|v| number_object(*v))
                    .collect::<Result<_, _>>()?,
            ),
        ));
    }
    Ok(pairs)
}

fn resources_object(rw: &mut Rewriter<'_>, resources: &Resources) -> Result<Object, Error> {
    Ok(match resources {
        Resources::Ref(id) => rw.object(&Object::Ref(*id))?,
        Resources::Direct(dict) => Object::Dict(rw.dict(dict)?),
        Resources::Empty => Object::Dict(Dict::default()),
    })
}

fn group_pairs(
    rw: &mut Rewriter<'_>,
    group: &Group,
    pairs: &mut Vec<(Name, Object)>,
) -> Result<(), Error> {
    match group {
        Group::None => {}
        Group::Direct(dict) => pairs.push((Name::new("Group"), Object::Dict(rw.dict(dict)?))),
        Group::Ref(id) => pairs.push((Name::new("Group"), rw.object(&Object::Ref(*id))?)),
    }
    Ok(())
}

/// The form XObject stream: codec keys and data (R7).
fn stream_put(
    rw: &mut Rewriter<'_>,
    mut pairs: Vec<(Name, Object)>,
    content: &Content,
) -> Result<Put, Error> {
    Ok(match content {
        Content::Raw { keys, data } => {
            for (key, value) in keys {
                pairs.push((key.clone(), rw.object(value)?));
            }
            Put::Stream {
                dict: Dict::from_pairs(pairs)?,
                data: StreamData::Encoded(data.clone()),
            }
        }
        Content::Plain(bytes) => Put::Stream {
            dict: Dict::from_pairs(pairs)?,
            data: StreamData::Plain(Bytes::from(bytes.clone())),
        },
    })
}
