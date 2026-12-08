//! One profile stream for several output intents (row 15; parts 2/3 6.2.3-2, part 1 6.2.2-2; S1-60
//! design, P4b step 2): when the `DestOutputProfile` streams of the catalog `/OutputIntents` decode
//! to equal bytes, every intent gets the stream of the first one. The profile a reader uses is the
//! same, so nothing renders otherwise. Profiles with different bytes, a profile that does not
//! decode, or a list that cannot be read stay class `Cannot` (the `output_intent` field replaces
//! the PDF/A intent only).
use ifpdf_conform::{Error, Limits};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Put, Store};
use ifpdf_model::{Batch, Document};

/// Rule of part `number` this step fixes.
pub(crate) fn rule(number: u8) -> &'static str {
    if number == 1 { "6.2.2-2" } else { "6.2.3-2" }
}

/// Rule of part 1 this module also fixes: `/N` of an intent profile (6.2.3.2-2; T130).
pub(crate) const CHANNELS: &str = "6.2.3.2-2";

/// The `/N` to write on the profile stream `id`: the channels of the data colour space of
/// its header (ICC.1:2001-04, 6.1.5; ISO 32000-1, 8.6.5.5, Table 66). `Err` — `id` is
/// not the `DestOutputProfile` of an intent of the catalog (an `ICCBased` space is not
/// fixed: its `/N` decides how many operands the content gives), or the header cannot be
/// read, or its space is not GRAY, RGB or CMYK.
pub(crate) fn channels_for(
    doc: &Document,
    id: ObjId,
    limits: &Limits,
    work: &mut Work,
) -> Result<i64, String> {
    let store = doc.store();
    let intents = profiles(store, doc.catalog()).unwrap_or_default();
    if !intents.contains(&id) {
        return Err("not the profile of an output intent".into());
    }
    match bytes(store, id, limits, work)?.get(16..20) {
        Some(b"GRAY") => Ok(1),
        Some(b"RGB ") => Ok(3),
        Some(b"CMYK") => Ok(4),
        _ => Err(format!(
            "profile {} {}: no channel count for its data colour space",
            id.num, id.r#gen
        )),
    }
}

/// The value `object`, a reference resolved once through `store`.
fn resolved(store: &Store, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match &store.get(*id).ok()??.body {
            Body::Object(object) => Some(object.clone()),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

/// `DestOutputProfile` of every intent of the catalog, in order; an intent without one is
/// skipped. `Err` — the list cannot be read or a profile is not a reference.
fn profiles(store: &Store, catalog: &Dict) -> Result<Vec<ObjId>, String> {
    let list = catalog
        .get(b"OutputIntents")
        .and_then(|list| resolved(store, list));
    let Some(Object::Array(items)) = list else {
        return Err("/OutputIntents cannot be read".into());
    };
    let mut found = Vec::new();
    for item in &items {
        let Some(Object::Dict(intent)) = resolved(store, item) else {
            return Err("an output intent is not a dictionary".into());
        };
        match intent.get(b"DestOutputProfile") {
            None => {}
            Some(Object::Ref(id)) => found.push(*id),
            Some(_) => return Err("a DestOutputProfile is not a reference".into()),
        }
    }
    Ok(found)
}

/// Decoded bytes of the profile stream `id` within the budgets of `limits`.
pub(crate) fn bytes(
    store: &Store,
    id: ObjId,
    limits: &Limits,
    work: &mut Work,
) -> Result<Vec<u8>, String> {
    let parsed = store
        .get(id)
        .map_err(|error| error.message.clone())?
        .ok_or_else(|| format!("profile {} {} is absent", id.num, id.r#gen))?;
    let Body::Stream(stream) = &parsed.body else {
        return Err(format!("profile {} {} is not a stream", id.num, id.r#gen));
    };
    let mut data = Vec::new();
    let done = store
        .decode(stream, limits.content.decoded, work, |block| {
            data.extend_from_slice(block);
        })
        .map_err(|error| error.message.clone())?;
    if done.image.is_some() {
        return Err("a profile stream has an image filter".into());
    }
    Ok(data)
}

/// The profile every intent gets: the first one, when all decode to its bytes.
pub(crate) fn shared(doc: &Document, limits: &Limits) -> Result<ObjId, String> {
    let store = doc.store();
    let found = profiles(store, doc.catalog())?;
    let Some(&first) = found.first() else {
        return Err("no intent has a DestOutputProfile".into());
    };
    let mut work = super::lzw::work(limits);
    let model = bytes(store, first, limits, &mut work)?;
    for &id in found.iter().skip(1) {
        if id != first && bytes(store, id, limits, &mut work)? != model {
            return Err("the output intents have profiles with different bytes".into());
        }
    }
    Ok(first)
}

/// `DestOutputProfile` of `intent` set to `profile`; whether it changed.
fn point(intent: &mut Dict, profile: ObjId) -> bool {
    let target = Object::Ref(profile);
    match intent.get(b"DestOutputProfile") {
        Some(value) if *value != target => {
            intent.insert(Name::new("DestOutputProfile"), target);
            true
        }
        _ => false,
    }
}

/// Point every intent at `profile`; returns the number of objects changed.
pub(crate) fn run(batch: &mut Batch<'_>, profile: ObjId) -> Result<usize, Error> {
    let Some(root) = batch.store().root() else {
        return Ok(0);
    };
    let catalog = match batch.get(root)?.map(|parsed| parsed.body.clone()) {
        Some(Body::Object(Object::Dict(catalog))) => catalog,
        _ => return Ok(0),
    };
    // The holder of the list: the array object, else the catalog.
    let (holder, mut items) = match catalog.get(b"OutputIntents") {
        Some(Object::Ref(id)) => match batch.get(*id)?.map(|parsed| parsed.body.clone()) {
            Some(Body::Object(Object::Array(items))) => (*id, items),
            _ => return Ok(0),
        },
        Some(Object::Array(items)) => (root, items.clone()),
        _ => return Ok(0),
    };
    let mut changed = 0;
    let mut direct = false;
    for item in &mut items {
        match item {
            Object::Ref(id) => {
                let id = *id;
                let mut intent = match batch.get(id)?.map(|parsed| parsed.body.clone()) {
                    Some(Body::Object(Object::Dict(intent))) => intent,
                    _ => continue,
                };
                if point(&mut intent, profile) {
                    batch.put(id, Put::Object(Object::Dict(intent)))?;
                    changed += 1;
                }
            }
            Object::Dict(intent) => direct |= point(intent, profile),
            _ => {}
        }
    }
    if direct {
        let value = if holder == root {
            let mut catalog = catalog;
            catalog.insert(Name::new("OutputIntents"), Object::Array(items));
            Object::Dict(catalog)
        } else {
            Object::Array(items)
        };
        batch.put(holder, Put::Object(value))?;
        changed += 1;
    }
    Ok(changed)
}
