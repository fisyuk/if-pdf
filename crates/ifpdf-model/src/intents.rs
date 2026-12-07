//! Output intents каталога (§14.11.5, табл. 365).
use std::collections::BTreeMap;

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Error, Name, ObjId, Object};
use sha2::{Digest, Sha256};

use crate::Read;
use crate::document::Document;
use crate::read::{Copies, Got, kind_of, malformed, number, warning};
use crate::transfer;
use crate::value::Value;

/// An element of the catalog's `/OutputIntents`.
#[derive(Clone, Debug)]
pub struct OutputIntent {
    /// `None` — a direct dictionary in the array.
    pub id: Option<ObjId>,
    /// `/S`; missing — `pdf.output_intent`.
    pub subtype: Option<Name>,
    /// `/OutputConditionIdentifier` as in the file.
    pub condition_identifier: Option<Vec<u8>>,
    /// `/DestOutputProfile` — an ICC stream.
    pub profile: Option<ObjId>,
    /// The intent dictionary.
    pub value: Value,
}

/// Байты, которые элемент копирует из файла: имя `/S` и `/OutputConditionIdentifier`.
fn copied(intent: &OutputIntent) -> usize {
    intent
        .subtype
        .as_ref()
        .map_or(0, |name| name.as_bytes().len())
        + intent.condition_identifier.as_ref().map_or(0, Vec::len)
}

impl Document {
    /// The elements of the catalog's `/OutputIntents`; the array type is checked on opening.
    pub fn output_intents(&self) -> Result<Read<Vec<OutputIntent>>, Error> {
        let file = &self.store;
        let mut reader = self.reader();
        let catalog = self.catalog_value();
        let array = match reader.key(catalog, b"OutputIntents")? {
            Got::Found(array) => array,
            Got::Absent => return Ok(reader.finish(Vec::new())),
            Got::Missing(target) => {
                return Err(malformed(
                    file,
                    Some(catalog.holder()),
                    format!(
                        "/OutputIntents refers to a missing object {}",
                        number(target)
                    ),
                ));
            }
        };
        let len = match array.object() {
            Some(Object::Array(items)) => items.len(),
            other => {
                return Err(malformed(
                    file,
                    Some(array.holder()),
                    format!("/OutputIntents is not an array: {}", kind_of(other)),
                ));
            }
        };
        let mut intents: Vec<OutputIntent> = Vec::with_capacity(len);
        // Повтор одной косвенной записи — копия уже разобранной: общий объект читается
        // один раз за вызов, даже если кеш его вытеснил (ревью диффа S1-11, п. 3).
        let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
        let mut copies = Copies::new(self.limits.file_bytes);
        for index in 0..len {
            let at = Some(array.holder());
            let element = match array.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if let Some(seen) = element.and_then(|id| known.get(&id)).copied()
                && let Some(intent) = intents.get(seen).cloned()
            {
                copies.spend(file, at, copied(&intent), "/OutputIntents items")?;
                intents.push(intent);
                continue;
            }
            let value = match reader.item(&array, index)? {
                Got::Found(value) => value,
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        at,
                        format!(
                            "/OutputIntents item refers to a missing object {}",
                            number(target)
                        ),
                    ));
                }
                Got::Absent => return Err(malformed(file, at, "no /OutputIntents item")),
            };
            let place = Some(value.holder());
            if value.stream().is_some() || value.dict().is_none() {
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/OutputIntents item is not a dictionary: {}",
                        kind_of(value.object())
                    ),
                ));
            }
            let refuse = |key: &str, got: &Got| {
                let what = match got {
                    Got::Missing(target) => {
                        format!("refers to a missing object {}", number(*target))
                    }
                    Got::Found(found) => format!("has the wrong type: {}", kind_of(found.object())),
                    Got::Absent => String::from("is missing"),
                };
                malformed(file, place, format!("/{key} output intent {what}"))
            };
            let subtype = match reader.key(&value, b"S")? {
                Got::Absent => {
                    reader.warn(warning(
                        file,
                        "pdf.output_intent",
                        place,
                        "output intent has no /S (Table 365)",
                    ));
                    None
                }
                Got::Found(found) if matches!(found.object(), Some(Object::Name(_))) => {
                    found.object().and_then(Object::as_name).map(Name::new)
                }
                other => return Err(refuse("S", &other)),
            };
            let condition_identifier = match reader.key(&value, b"OutputConditionIdentifier")? {
                Got::Absent => None,
                Got::Found(found) if matches!(found.object(), Some(Object::Str(_))) => {
                    match found.object() {
                        Some(Object::Str(bytes)) => Some(bytes.clone()),
                        _ => None,
                    }
                }
                other => return Err(refuse("OutputConditionIdentifier", &other)),
            };
            let raw = value
                .dict()
                .and_then(|dict| dict.get(b"DestOutputProfile"))
                .map(Object::as_ref_id);
            let profile = match raw {
                None => None,
                Some(Some(_)) => match reader.key(&value, b"DestOutputProfile")? {
                    Got::Found(found) if found.stream().is_some() => found.id(),
                    other => return Err(refuse("DestOutputProfile", &other)),
                },
                Some(None) => {
                    let got = reader.key(&value, b"DestOutputProfile")?;
                    return Err(refuse("DestOutputProfile", &got));
                }
            };
            if let Some(id) = element {
                known.insert(id, intents.len());
            }
            let intent = OutputIntent {
                id: value.id(),
                subtype,
                condition_identifier,
                profile,
                value,
            };
            // Свои копии `/S` и `/OutputConditionIdentifier` у каждого элемента: по
            // ссылке на общую строку они повторяются (ревью диффа S1-11, перепроверка).
            copies.spend(file, at, copied(&intent), "/OutputIntents items")?;
            intents.push(intent);
        }
        Ok(reader.finish(intents))
    }
}

/// Звеньев фильтров на распаковку в [`Document::profile_key`]: счётчик работы — `max`
/// на каждое, промежуточные звенья цепочки тоже списывают выход.
const KEY_STAGES: usize = 4;

impl Document {
    /// The key of profile `id` by the 'same profile' rule of S1-33 (brief S1-45, R3): the length
    /// and SHA-256 of the decompressed bytes, decompression as a stream into the hash through
    /// [`Document::decode`] no further than `max` bytes; references in `/Filter` and `/DecodeParms`
    /// are resolved. `None` — 'not equal to any': a stream with external data (`/F`, `/FFilter`,
    /// `/FDecodeParms`) and any decompression error, `Limit` on `max` included. A missing object or
    /// a non-stream — `pdf.malformed`, as for the set of intents.
    pub fn profile_key(&self, id: ObjId, max: usize) -> Result<Option<(usize, [u8; 32])>, Error> {
        let parsed = self
            .get(id)?
            .ok_or_else(|| transfer::malformed(Some(id), "/DestOutputProfile is missing"))?;
        let Body::Stream(stream) = &parsed.body else {
            return Err(transfer::malformed(
                Some(id),
                "/DestOutputProfile is not a stream",
            ));
        };
        if transfer::external(&stream.dict) {
            return Ok(None);
        }
        let mut work = Work::new(max.saturating_mul(KEY_STAGES));
        let mut hasher = Sha256::new();
        let mut length = 0usize;
        let decoded = self.decode(stream, max, &mut work, |chunk| {
            hasher.update(chunk);
            length = length.saturating_add(chunk.len());
        });
        Ok(decoded.ok().map(|_| (length, hasher.finalize().into())))
    }
}
