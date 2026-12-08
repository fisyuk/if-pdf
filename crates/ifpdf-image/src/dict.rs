//! Reading an image dictionary: an XObject (with references) or an inline one (with abbreviations;
//! `research/24` §8).

use ifpdf_content::Src;
use ifpdf_model::{Dict, Document, Object, Value};

use crate::Error;

/// A key's value: a direct object or an indirect one (a stream is visible only for the latter).
#[derive(Clone, Debug)]
pub(crate) enum Item {
    Object(Object),
    Value(Value),
}

impl Item {
    pub fn object(&self) -> Option<&Object> {
        match self {
            Item::Object(object) => Some(object),
            Item::Value(value) => value.object(),
        }
    }

    pub fn stream(&self) -> Option<&ifpdf_model::Stream> {
        match self {
            Item::Object(_) => None,
            Item::Value(value) => value.stream(),
        }
    }

    pub fn dict(&self) -> Option<&Dict> {
        match self {
            Item::Object(object) => object.as_dict(),
            Item::Value(value) => value.dict(),
        }
    }
}

/// Dereference an object: a reference — an indirect object of the document.
pub(crate) fn resolve(doc: &Document, object: &Object) -> Result<Option<Item>, Error> {
    match object {
        Object::Ref(id) => Ok(doc.value(*id)?.map(Item::Value)),
        other => Ok(Some(Item::Object(other.clone()))),
    }
}

/// A key of the dictionary `dict`; none — the abbreviation (for inline and XObject, E13).
pub(crate) fn get(
    doc: &Document,
    dict: &Dict,
    long: &[u8],
    short: &[u8],
) -> Result<Option<Item>, Error> {
    match dict.get(long).or_else(|| dict.get(short)) {
        Some(object) => resolve(doc, object),
        None => Ok(None),
    }
}

/// The event's image dictionary.
pub(crate) fn of(src: &Src) -> Option<&Dict> {
    match src {
        Src::Value(value) => value.dict(),
        Src::Inline(object) => object.as_dict(),
    }
}

/// Array numbers by elements (`None` — not a number); not an array — `None`.
pub(crate) fn numbers(doc: &Document, item: &Item) -> Result<Option<Vec<Option<f64>>>, Error> {
    let Some(Object::Array(items)) = item.object() else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(items.len().min(1024));
    for object in items {
        let resolved = resolve(doc, object)?;
        out.push(resolved.as_ref().and_then(Item::object).and_then(number));
    }
    Ok(Some(out))
}

pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// An integer value of a parameter dictionary key (a fractional notation of an integer too).
pub(crate) fn int(doc: &Document, dict: &Dict, key: &[u8]) -> Result<Option<i64>, Error> {
    let Some(object) = dict.get(key) else {
        return Ok(None);
    };
    let item = resolve(doc, object)?;
    Ok(item
        .as_ref()
        .and_then(Item::object)
        .and_then(number)
        .filter(|v| v.fract() == 0.0 && v.abs() < 9.0e15)
        .map(|v| v as i64))
}

/// A boolean value of a parameter dictionary key.
pub(crate) fn boolean(doc: &Document, dict: &Dict, key: &[u8]) -> Result<Option<bool>, Error> {
    let Some(object) = dict.get(key) else {
        return Ok(None);
    };
    Ok(
        match resolve(doc, object)?.as_ref().and_then(Item::object) {
            Some(Object::Bool(value)) => Some(*value),
            _ => None,
        },
    )
}
