//! Запись проверяет свой выход (бриф S1-25, Р14): выход открывается своим разбором с
//! теми же пределами; индекс, `/Size`, `/Root` и смещения секций — те, что писали;
//! структурные предупреждения выхода по коду — подмножество предупреждений входа;
//! объекты, чьи байты составил писатель, читаются тем же значением, а данные
//! записанных потоков — той же длины. Расхождение — ошибка кода, а не файла клиента.
use std::collections::{BTreeMap, BTreeSet};

use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, limit};
use crate::file::{Entry, File};
use crate::object::{Body, Dict, ObjId};
use crate::store::Store;

use super::{Expected, internal};

/// The kind of the entry of an in-use number in the output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Direct,
    Packed,
}

/// What was written.
pub struct Expect {
    pub size: u32,
    pub root: ObjId,
    /// The in-use numbers of the output: generation and kind of entry.
    pub entries: BTreeMap<u32, (u16, Kind)>,
    /// Offsets of the output sections, from new to old.
    pub sections: Vec<usize>,
    /// Objects whose bytes the writer composed.
    pub composed: Vec<(ObjId, Expected)>,
    /// Incremental: the `/Prev` of the new section.
    pub previous: Option<usize>,
}

pub fn check(store: &Store, bytes: &Bytes, expect: &Expect) -> Result<(), Error> {
    // Свой выход открывается теми же пределами (Р13): предел — `Limit`, иное — ошибка
    // кода. Кеш значений проверке не нужен — каждый объект читается один раз; без него
    // пик памяти записи 10⁶ объектов меньше на ~0,5 ГБ (A8). Кеш на разбор не влияет.
    let limits = crate::error::Limits {
        cache_items: 0,
        ..store.limits
    };
    let file = File::open(bytes.clone(), &limits).map_err(|error| {
        if error.kind == ErrorKind::Limit {
            limit(format!(
                "output does not open with the same limits: {error}"
            ))
        } else {
            internal(format!("output does not open: {error}"))
        }
    })?;
    let index = file.index();
    if index.size != expect.size {
        return Err(internal(format!(
            "output /Size {} instead of {}",
            index.size, expect.size
        )));
    }
    if file.root() != expect.root {
        return Err(internal("wrong output /Root"));
    }
    let mut live = 0usize;
    for (number, entry) in &index.entries {
        let found = match entry {
            Entry::Direct { r#gen, .. } => Some((*r#gen, Kind::Direct)),
            Entry::Packed { .. } => Some((0, Kind::Packed)),
            _ => None,
        };
        let Some(found) = found else {
            continue;
        };
        live += 1;
        if expect.entries.get(number) != Some(&found) {
            return Err(internal(format!(
                "entry of object {number} in the output is {found:?}, written {:?}",
                expect.entries.get(number)
            )));
        }
    }
    if live != expect.entries.len() {
        return Err(internal(format!(
            "in-use entries in the output {live}, written {}",
            expect.entries.len()
        )));
    }
    let sections: Vec<usize> = index
        .revisions
        .iter()
        .map(|revision| revision.offset)
        .collect();
    if sections != expect.sections {
        return Err(internal(format!(
            "output section offsets {sections:?}, written {:?}",
            expect.sections
        )));
    }
    if let Some(previous) = expect.previous {
        let prev = index
            .revisions
            .first()
            .and_then(|revision| revision.trailer.get(b"Prev"))
            .and_then(crate::object::Object::as_int);
        if prev != i64::try_from(previous).ok() {
            return Err(internal(format!(
                "/Prev of the update {prev:?}, written {previous}"
            )));
        }
    }
    let allowed: BTreeSet<&str> = store
        .warnings()
        .iter()
        .map(|warning| warning.code)
        .collect();
    if let Some(warning) = file
        .warnings()
        .iter()
        .find(|warning| !allowed.contains(warning.code))
    {
        return Err(internal(format!("new warning in the output: {warning}")));
    }
    for (id, expected) in &expect.composed {
        let parsed = file
            .get(*id)
            .map_err(|error| {
                internal(format!(
                    "object {} {} is unreadable: {error}",
                    id.num, id.r#gen
                ))
            })?
            .ok_or_else(|| {
                internal(format!(
                    "object {} {} is absent from the output",
                    id.num, id.r#gen
                ))
            })?;
        let same = match (expected, &parsed.body) {
            (Expected::Object(value), Body::Object(object)) => {
                matches!(&value.body, Body::Object(written) if written == object)
            }
            (Expected::Stream { dict, length }, Body::Stream(stream)) => {
                same_without_length(dict, &stream.dict) && stream.data.len() == *length
            }
            _ => false,
        };
        if !same {
            return Err(internal(format!(
                "object {} {} reads with a value different from the one written",
                id.num, id.r#gen
            )));
        }
    }
    Ok(())
}

/// Словари равны без `/Length`.
pub fn same_without_length(left: &Dict, right: &Dict) -> bool {
    let mut left = left
        .pairs()
        .iter()
        .filter(|(key, _)| key.as_bytes() != b"Length");
    let mut right = right
        .pairs()
        .iter()
        .filter(|(key, _)| key.as_bytes() != b"Length");
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}
