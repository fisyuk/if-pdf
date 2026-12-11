//! A member of an object stream whose value is a single reference, under a page key (brief S1-134,
//! D4). ISO 32000-2 §7.5.7: "An object in an object stream shall not consist solely of an object
//! reference." gs reads such a member as the integer N under `/CropBox`, `/BleedBox`, `/TrimBox`,
//! `/ArtBox`, `/Rotate`, `/UserUnit` and a box item, and as no `/MediaBox` under `/MediaBox`,
//! where an integer also reads as no `/MediaBox` (S1-122, S1-125). So the member referred to only
//! from those page tree entries is written as the integer N, with a note; a reference from
//! anywhere else keeps the refusal of the read.
use std::collections::BTreeMap;

use ifpdf_model::{Body, Document, ObjId, Object, Put};

use super::model;
use crate::CliError;
use crate::gs::exec::Report;

/// The page tree entries a candidate member may stand at: the five boxes, `/Rotate`, `/UserUnit`.
const KEYS: [&[u8]; 7] = [
    b"MediaBox",
    b"CropBox",
    b"BleedBox",
    b"TrimBox",
    b"ArtBox",
    b"Rotate",
    b"UserUnit",
];

/// The box keys whose array items may be a candidate.
const BOXES: [&[u8]; 5] = [b"MediaBox", b"CropBox", b"BleedBox", b"TrimBox", b"ArtBox"];

/// Write each candidate member as the integer it refers to (D4): the members named by a direct
/// reference at [`KEYS`] or a box item of a page tree object of the open view, whatever the
/// selection. When there is one, one scan of every object of the document and its trailer: a
/// reference to a candidate elsewhere keeps the refusal of the read. Without a candidate nothing is
/// scanned. The notes go to the report once per run.
pub(super) fn integers(
    doc: &mut Document,
    label: &str,
    report: &mut Report,
) -> Result<(), CliError> {
    let tree = doc.page_tree_objects();
    let mut candidates: BTreeMap<ObjId, ObjId> = BTreeMap::new();
    let mut dicts = Vec::with_capacity(tree.len());
    for &id in &tree {
        let Ok(Some(parsed)) = doc.get(id) else {
            continue;
        };
        let Body::Object(Object::Dict(dict)) = &parsed.body else {
            continue;
        };
        for (key, value) in dict.iter() {
            if !KEYS.contains(&key.as_bytes()) {
                continue;
            }
            let items: &[Object] = match value {
                Object::Array(items) if BOXES.contains(&key.as_bytes()) => items,
                other => std::slice::from_ref(other),
            };
            for item in items {
                if let Object::Ref(member) = item
                    && let Some(to) = doc.store().single_reference(*member)
                {
                    candidates.insert(*member, to);
                }
            }
        }
        dicts.push(id);
    }
    if candidates.is_empty() {
        return Ok(());
    }
    // The scan: every in-use object but the candidates themselves, then the trailer.
    let store = doc.store();
    for number in 1..store.next_id().num {
        if store.is_service(number) {
            continue;
        }
        let Some(generation) = store.live_gen(number) else {
            continue;
        };
        let id = ObjId::new(number, generation);
        if candidates.contains_key(&id) {
            continue;
        }
        // An object that does not read is judged by the write, as before.
        let Ok(Some(parsed)) = store.get(id) else {
            continue;
        };
        let found = match &parsed.body {
            Body::Object(Object::Dict(dict)) if dicts.binary_search(&id).is_ok() => {
                dict.iter().find_map(|(key, value)| {
                    let key = key.as_bytes();
                    if !KEYS.contains(&key) {
                        return foreign(value, &candidates);
                    }
                    match value {
                        Object::Array(items) if BOXES.contains(&key) => {
                            items.iter().find_map(|item| match item {
                                Object::Ref(_) => None,
                                other => foreign(other, &candidates),
                            })
                        }
                        Object::Ref(_) => None,
                        other => foreign(other, &candidates),
                    }
                })
            }
            Body::Object(object) => foreign(object, &candidates),
            Body::Stream(stream) => stream
                .dict
                .iter()
                .find_map(|(_, value)| foreign(value, &candidates)),
        };
        if let Some(member) = found {
            return refuse(doc, member, label);
        }
    }
    if let Some(member) = store
        .trailer()
        .iter()
        .find_map(|(_, value)| foreign(value, &candidates))
    {
        return refuse(doc, member, label);
    }
    doc.batch(|batch| {
        for (member, to) in &candidates {
            batch.put(*member, Put::Object(Object::Int(i64::from(to.num))))?;
        }
        Ok(())
    })
    .map_err(|e| model(label, e))?;
    for (member, to) in &candidates {
        let line = format!(
            "Warning: pdf.gs_repair: {label}: object {} {} is a compressed object that is a single \
             reference to {} {}: written as the integer {}, as gs reads it",
            member.num, member.r#gen, to.num, to.r#gen, to.num
        );
        if !report.warnings.contains(&line) {
            report.warnings.push(line);
        }
    }
    Ok(())
}

/// The first candidate a reference anywhere in `object` names, depth first, without recursion.
fn foreign(object: &Object, candidates: &BTreeMap<ObjId, ObjId>) -> Option<ObjId> {
    let mut stack = vec![object];
    while let Some(object) = stack.pop() {
        match object {
            Object::Ref(id) if candidates.contains_key(id) => return Some(*id),
            Object::Array(items) => stack.extend(items.iter().rev()),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    None
}

/// The refusal of the read of `member`: the text of today's write.
fn refuse(doc: &Document, member: ObjId, label: &str) -> Result<(), CliError> {
    match doc.get(member) {
        Err(e) => Err(model(label, e)),
        Ok(_) => Err(CliError::new(
            "pdf.malformed",
            format!(
                "{label}: compressed object of /ObjStm is a single reference (object {} {})",
                member.num, member.r#gen
            ),
        )),
    }
}
