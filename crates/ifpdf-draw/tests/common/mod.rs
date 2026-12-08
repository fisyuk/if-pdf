//! The common part of the `ifpdf-draw` tests: a new document, write and open, reading objects.
#![allow(dead_code)]

pub mod required;
pub mod scenes;
pub mod sfnt;

use ifpdf_cos::{Body, Dict, ObjId, Object};
use ifpdf_draw::{Draw, DrawLimits, NewPage, Rect};
use ifpdf_model::{Bytes, Document, Limits, SaveOptions, Version};

pub const V14: Version = Version { major: 1, minor: 4 };

pub fn new_doc() -> Document {
    Document::new(V14, &Limits::default()).unwrap()
}

pub fn draw() -> Draw {
    Draw::new(DrawLimits::default())
}

/// A 200 × 100 page.
pub fn page() -> NewPage {
    NewPage::new(Rect::new(0.0, 0.0, 200.0, 100.0))
}

/// Write and open again; no open warnings.
pub fn reopen(doc: &Document) -> (Vec<u8>, Document) {
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let bytes = saved.bytes.to_vec();
    let back = Document::open(Bytes::from(bytes.clone()), &Limits::default()).unwrap();
    assert!(back.warnings().is_empty(), "{:?}", back.warnings());
    (bytes, back)
}

/// The value of an object.
pub fn object(doc: &Document, id: ObjId) -> Object {
    match &doc.get(id).unwrap().unwrap().body {
        Body::Object(object) => object.clone(),
        Body::Stream(stream) => Object::Dict(stream.dict.clone()),
    }
}

/// The dictionary of an object (or the dictionary of a stream).
pub fn dict(doc: &Document, id: ObjId) -> Dict {
    match object(doc, id) {
        Object::Dict(dict) => dict,
        other => panic!("not a dictionary: {other:?}"),
    }
}

/// The decompressed data of a stream.
pub fn data(doc: &Document, id: ObjId) -> Vec<u8> {
    let parsed = doc.get(id).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("not a stream");
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(usize::MAX);
    doc.decode(stream, usize::MAX, &mut work, |chunk| {
        out.extend_from_slice(chunk)
    })
    .unwrap();
    out
}

/// A reference by dictionary key.
pub fn reference(dict: &Dict, key: &[u8]) -> ObjId {
    dict.get(key)
        .and_then(Object::as_ref_id)
        .unwrap_or_else(|| panic!("no reference /{}", String::from_utf8_lossy(key)))
}

/// The numbers of an array.
pub fn numbers(object: &Object) -> Vec<f64> {
    match object {
        Object::Array(items) => items
            .iter()
            .map(|item| match item {
                Object::Int(value) => *value as f64,
                Object::Real(real) => real.value(),
                other => panic!("not a number: {other:?}"),
            })
            .collect(),
        other => panic!("not an array: {other:?}"),
    }
}

/// All objects in use of the document by number.
pub fn live(doc: &Document) -> Vec<(ObjId, Object)> {
    let mut out = Vec::new();
    let mut number = 1;
    let mut misses = 0;
    while misses < 64 {
        let id = ObjId::new(number, 0);
        match doc.get(id).unwrap() {
            Some(parsed) => {
                misses = 0;
                let object = match &parsed.body {
                    Body::Object(object) => object.clone(),
                    Body::Stream(stream) => Object::Dict(stream.dict.clone()),
                };
                out.push((id, object));
            }
            None => misses += 1,
        }
        number += 1;
    }
    out
}

/// The number of objects in use whose dictionary (or array) satisfies `test`.
pub fn count(doc: &Document, test: impl Fn(&Object) -> bool) -> usize {
    live(doc).iter().filter(|(_, object)| test(object)).count()
}

/// The object is an array, the first element is the name `head`.
pub fn array_head(object: &Object, head: &[u8]) -> bool {
    matches!(object, Object::Array(items) if items.first().and_then(Object::as_name) == Some(head))
}

/// The object is a dictionary with `/key /value`.
pub fn has_name(object: &Object, key: &[u8], value: &[u8]) -> bool {
    object
        .as_dict()
        .and_then(|dict| dict.get(key))
        .and_then(Object::as_name)
        == Some(value)
}
