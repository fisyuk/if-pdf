//! `File`: open, revision index, reading and decoding.
use super::*;
use crate::testing::*;

mod api;
mod chain;
mod hostile;
mod robust;
mod synthetic;

pub(super) fn open(bytes: &[u8]) -> Result<File, Error> {
    File::open(Bytes::from(bytes.to_vec()), &Limits::default())
}

pub(super) fn codes(warnings: &[Warning]) -> Vec<&'static str> {
    warnings.iter().map(|warning| warning.code).collect()
}

/// An open refusal with the kind `kind` and the substring `text`.
pub(super) fn refused(bytes: &[u8], kind: ErrorKind, text: &str) -> Error {
    let error = match open(bytes) {
        Ok(_) => panic!("a file was accepted where '{text}' was expected"),
        Err(error) => error,
    };
    assert_eq!(error.kind, kind, "{error}");
    assert!(error.message.contains(text), "{error}");
    error
}

/// The value of a live object without a place in the file: for a stream — the dictionary and the
/// data.
#[derive(Debug, PartialEq)]
pub(super) enum Snap {
    Object(Object),
    Stream(Dict, Vec<u8>),
}

/// Live entries and their bodies; object streams are not included — their compressed objects are
/// visible themselves.
pub(super) fn snapshot(file: &File) -> BTreeMap<ObjId, Snap> {
    let mut out = BTreeMap::new();
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let parsed = file.get(id).unwrap().unwrap();
        let snap = match &parsed.body {
            Body::Object(object) => Snap::Object(object.clone()),
            Body::Stream(stream) if direct_name(&stream.dict, b"Type", b"ObjStm") => continue,
            Body::Stream(stream) => Snap::Stream(stream.dict.clone(), stream.data.to_vec()),
        };
        out.insert(id, snap);
    }
    out
}

/// The live entries and bodies of `pdf` match the flat PDF `expected`.
pub(super) fn assert_latest(pdf: &[u8], expected: &[u8]) -> File {
    let file = open(pdf).unwrap();
    assert_eq!(snapshot(&file), snapshot(&open(expected).unwrap()));
    file
}

pub(super) fn get(file: &File, number: u32, generation: u16) -> Arc<Parsed> {
    file.get(ObjId::new(number, generation)).unwrap().unwrap()
}
