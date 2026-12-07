//! Чтение словаря изображения: XObject (со ссылками) или встроенного (с сокращениями;
//! `research/24` §8).

use ifpdf_content::Src;
use ifpdf_model::{Dict, Document, Object, Value};

use crate::Error;

/// Значение ключа: прямой объект или косвенный (поток виден только у него).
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

/// Разыменовать объект: ссылка — косвенный объект документа.
pub(crate) fn resolve(doc: &Document, object: &Object) -> Result<Option<Item>, Error> {
    match object {
        Object::Ref(id) => Ok(doc.value(*id)?.map(Item::Value)),
        other => Ok(Some(Item::Object(other.clone()))),
    }
}

/// Ключ словаря `dict`; нет — сокращение (у встроенного и XObject, E13).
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

/// Словарь изображения события.
pub(crate) fn of(src: &Src) -> Option<&Dict> {
    match src {
        Src::Value(value) => value.dict(),
        Src::Inline(object) => object.as_dict(),
    }
}

/// Числа массива по элементам (`None` — не число); не массив — `None`.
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

/// Целое значение ключа словаря параметров (дробная запись целого — тоже).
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

/// Логическое значение ключа словаря параметров.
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
