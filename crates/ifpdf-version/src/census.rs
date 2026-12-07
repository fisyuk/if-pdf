//! The census of the features above a target version (T303): each with its class, its version
//! and its places. Read only; the document does not change.
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Document, ObjId, Object, Version};

use crate::error::{Error, LOWER};
use crate::{LOWEST, Limits, V14, V15, V20, dotted, layers};

const V16: Version = Version { major: 1, minor: 6 };

/// What the change does with a feature above the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// The change converts it (flattening, T306, the classic layout).
    Convert,
    /// The change refuses ([`crate::LOWER`]).
    Refuse,
    /// A reader of the target ignores it and prints the same page: kept (principle 1).
    Keep,
}

/// A feature introduced after the target version.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    /// The document itself is PDF 2.0.
    Pdf20,
    /// A stream filtered by `JBIG2Decode` (PDF 1.4).
    Jbig2,
    /// A stream filtered by `JPXDecode` (PDF 1.5).
    Jpx,
    /// An image with 16 bits per component (PDF 1.5).
    Image16,
    /// An OpenType font program, `/FontFile3 /Subtype /OpenType` (PDF 1.6).
    OpenType,
    /// A page `/UserUnit` other than 1 (PDF 1.6; ISO 32000-2, Table 31).
    UserUnit,
    /// Transparency (PDF 1.4) on the pages `ifpdf_flatten::detect` finds.
    Transparency,
    /// Optional content (PDF 1.5) that T306 rewrites.
    OptionalContent,
    /// Optional content T306 cannot rewrite; the text names why (rollback 1).
    HiddenContent(String),
    /// A cross-reference stream in the source (PDF 1.5): the full save writes the classic
    /// layout under the cap.
    XrefStream,
    /// An ICC profile newer than the target's row of ISO 32000-2, Table 66.
    IccProfile,
}

impl Feature {
    /// The name of the feature in messages.
    pub fn name(&self) -> String {
        match self {
            Feature::Pdf20 => "a PDF 2.0 document".into(),
            Feature::Jbig2 => "JBIG2Decode".into(),
            Feature::Jpx => "JPXDecode".into(),
            Feature::Image16 => "a 16-bit image".into(),
            Feature::OpenType => "an OpenType font program".into(),
            Feature::UserUnit => "a page /UserUnit other than 1".into(),
            Feature::Transparency => "transparency".into(),
            Feature::OptionalContent => "optional content".into(),
            Feature::HiddenContent(why) => why.clone(),
            Feature::XrefStream => "a cross-reference stream".into(),
            Feature::IccProfile => "an ICC profile".into(),
        }
    }
}

/// A place of a feature: a page (from 1), an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub page: Option<usize>,
    pub object: Option<ObjId>,
}

/// A feature with its class, the version it needs and its places in document order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub feature: Feature,
    pub class: Class,
    pub version: Version,
    pub places: Vec<Place>,
}

impl Found {
    /// The refusal of the lowering to `target` on this feature: its name, its version and the
    /// first place.
    pub fn refusal(&self, target: Version) -> Error {
        let place = self.places.first().copied().unwrap_or(Place {
            page: None,
            object: None,
        });
        Error {
            code: LOWER.into(),
            text: format!(
                "lowering to PDF {}: {} needs PDF {}",
                dotted(target),
                self.feature.name(),
                dotted(self.version)
            ),
            object: place.object,
            page: place.page,
        }
    }
}

/// The census of a document for a target version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Census {
    pub target: Version,
    pub features: Vec<Found>,
}

impl Census {
    fn add(&mut self, feature: Feature, class: Class, version: Version, place: Place) {
        if version <= self.target {
            return;
        }
        match self
            .features
            .iter_mut()
            .find(|found| found.feature == feature)
        {
            Some(found) => found.places.push(place),
            None => self.features.push(Found {
                feature,
                class,
                version,
                places: vec![place],
            }),
        }
    }
}

/// The features of `doc` above `target` (T303): every live object is read once (filters, image
/// depth, font programs, ICC profiles), every page for `/UserUnit` and, below 1.4, for transparency;
/// below 1.5 the optional content is analysed by T306.
pub fn census(doc: &Document, target: Version, limits: &Limits) -> Result<Census, Error> {
    let mut census = Census {
        target,
        features: Vec::new(),
    };
    let nowhere = Place {
        page: None,
        object: None,
    };
    if target < LOWEST {
        return Err(Error::new(
            LOWER,
            format!(
                "lowering to PDF {}: the lowest level is 1.3",
                dotted(target)
            ),
        ));
    }
    if doc.version() >= V20 {
        census.add(Feature::Pdf20, Class::Refuse, V20, nowhere);
    }
    objects(doc, limits, &mut census)?;
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page?;
        let unit = page.user_unit();
        if (unit - 1.0).abs() > f64::EPSILON {
            census.add(
                Feature::UserUnit,
                Class::Refuse,
                V16,
                Place {
                    page: Some(number),
                    object: page.id(),
                },
            );
        }
        if target < V14 {
            let detection = ifpdf_flatten::detect(doc, (number - 1) as u32, limits)?;
            let annotation = detection
                .annotations
                .iter()
                .any(|annotation| annotation.drawn && annotation.drawn_transparent);
            if !detection.content.is_empty() || annotation {
                census.add(
                    Feature::Transparency,
                    Class::Convert,
                    V14,
                    Place {
                        page: Some(number),
                        object: page.id(),
                    },
                );
            }
        }
    }
    if target < V15 {
        let plan = layers::plan(doc, limits)?;
        for (place, why) in plan.refusals() {
            census.add(
                Feature::HiddenContent(why.clone()),
                Class::Refuse,
                V15,
                *place,
            );
        }
        for place in plan.images16() {
            census.add(Feature::Image16, Class::Refuse, V15, *place);
        }
        if plan.present() {
            census.add(Feature::OptionalContent, Class::Convert, V15, nowhere);
        }
        let xref_stream = doc
            .store()
            .file()
            .and_then(|file| file.index().revisions.first())
            .is_some_and(|revision| matches!(revision.kind, ifpdf_cos::SectionKind::Stream(_)));
        if xref_stream {
            census.add(Feature::XrefStream, Class::Convert, V15, nowhere);
        }
    }
    Ok(census)
}

/// Every live object: filters, image depth, font programs, ICC profiles.
fn objects(doc: &Document, limits: &Limits, census: &mut Census) -> Result<(), Error> {
    let store = doc.store();
    let next = store.next_id().num;
    let mut profiles = Vec::new();
    for number in 1..next {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        if store.is_service(number) {
            continue;
        }
        let id = ObjId::new(number, r#gen);
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        let place = Place {
            page: None,
            object: Some(id),
        };
        let dict = match &parsed.body {
            Body::Stream(stream) => &stream.dict,
            Body::Object(Object::Dict(dict)) => dict,
            Body::Object(object) => {
                icc_refs(object, &mut profiles);
                continue;
            }
        };
        if let Body::Stream(stream) = &parsed.body {
            // `/Filter` and its items may be indirect (ISO 32000-2, 7.3.10).
            let items = match resolve(doc, stream.dict.get(b"Filter"))? {
                Some(Object::Array(items)) => items,
                Some(other) => vec![other],
                None => Vec::new(),
            };
            let mut filters: Vec<Object> = Vec::new();
            for item in &items {
                filters.extend(resolve(doc, Some(item))?);
            }
            let has = |name: &[u8]| filters.iter().any(|f| f.as_name() == Some(name));
            if has(b"JBIG2Decode") {
                census.add(Feature::Jbig2, Class::Refuse, V14, place);
            }
            if has(b"JPXDecode") {
                census.add(Feature::Jpx, Class::Refuse, V15, place);
            }
            let image = dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image");
            let depth = resolve(doc, dict.get(b"BitsPerComponent"))?;
            if image && depth.as_ref().and_then(Object::as_int) == Some(16) {
                census.add(Feature::Image16, Class::Refuse, V15, place);
            }
            if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"OpenType") {
                census.add(Feature::OpenType, Class::Refuse, V16, place);
            }
        }
        icc_refs(&Object::Dict(dict.clone()), &mut profiles);
    }
    profiles.sort();
    profiles.dedup();
    for id in profiles {
        if let Some(version) = icc_version(doc, id, limits.content.decoded)? {
            census.add(
                Feature::IccProfile,
                Class::Keep,
                version,
                Place {
                    page: None,
                    object: Some(id),
                },
            );
        }
    }
    Ok(())
}

/// The profiles an object names: the stream of `[/ICCBased …]` and `/DestOutputProfile`.
fn icc_refs(object: &Object, out: &mut Vec<ObjId>) {
    match object {
        Object::Array(items) => {
            if let [Object::Name(name), Object::Ref(id), ..] = items.as_slice()
                && name.as_bytes() == b"ICCBased"
            {
                out.push(*id);
            }
            for item in items {
                icc_refs(item, out);
            }
        }
        Object::Dict(dict) => {
            for (key, value) in dict.iter() {
                if key.as_bytes() == b"DestOutputProfile"
                    && let Object::Ref(id) = value
                {
                    out.push(*id);
                }
                icc_refs(value, out);
            }
        }
        _ => {}
    }
}

/// The PDF version of a profile by its header version (bytes 8 and the high nibble of 9) and
/// ISO 32000-2, Table 66 (8.6.5.5): up to 2.1 — 1.3; 2.2, 2.3 — 1.4; later 2.x, 3.x, 4.0 — 1.5;
/// 4.1 — 1.6; later — 1.7. An unreadable profile — `None` (its colour space rules judge it).
fn icc_version(doc: &Document, id: ObjId, budget: usize) -> Result<Option<Version>, Error> {
    let Some(parsed) = doc.get(id)? else {
        return Ok(None);
    };
    let Body::Stream(stream) = &parsed.body else {
        return Ok(None);
    };
    let mut head = Vec::new();
    let decoded = doc.decode(stream, budget, &mut Work::new(budget), |chunk| {
        if head.len() < 10 {
            head.extend(chunk.iter().take(10 - head.len()));
        }
    });
    if decoded.is_err() {
        return Ok(None);
    }
    let (Some(major), Some(minor)) = (head.get(8), head.get(9)) else {
        return Ok(None);
    };
    Ok(Some(of_icc(*major, minor >> 4)))
}

fn of_icc(major: u8, minor: u8) -> Version {
    let v = |minor| Version { major: 1, minor };
    match (major, minor) {
        (0..=1, _) | (2, 0..=1) => v(3),
        (2, 2..=3) => v(4),
        (2, _) | (3, _) | (4, 0) => v(5),
        (4, 1) => v(6),
        _ => v(7),
    }
}

/// `value` with a reference followed (`None` for a missing value or a dangling reference).
fn resolve(doc: &Document, value: Option<&Object>) -> Result<Option<Object>, Error> {
    match value {
        Some(Object::Ref(id)) => Ok(doc.value(*id)?.and_then(|v| v.object().cloned())),
        Some(other) => Ok(Some(other.clone())),
        None => Ok(None),
    }
}
