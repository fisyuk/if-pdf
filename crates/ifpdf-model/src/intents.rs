//! Output intents of the catalog (§14.11.5, Table 365).
use std::collections::BTreeMap;

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Error, Name, ObjId, Object};
use sha2::{Digest, Sha256};

use crate::Read;
use crate::document::Document;
use crate::read::{Copies, Got, Nulls, kind_of, malformed, null_items, number, warning};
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
    /// The place of the item in the `/OutputIntents` array, from 0. In a document with the gs
    /// reading a null item keeps its place and gives no intent, so the places may have gaps
    /// (S1-102 P2, I3); otherwise the place is the index in the list.
    pub place: usize,
}

/// The bytes an item copies from the file: the name `/S` and `/OutputConditionIdentifier`.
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
            // S1-95, R7: null is the absent key; a missing object — absent with a warning.
            Got::Found(array) if matches!(array.object(), Some(Object::Null)) => {
                return Ok(reader.finish(Vec::new()));
            }
            Got::Found(array) => array,
            Got::Absent => return Ok(reader.finish(Vec::new())),
            Got::Missing(target) => {
                reader.warn(warning(
                    file,
                    "pdf.output_intent",
                    Some(catalog.holder()),
                    format!(
                        "/OutputIntents refers to a missing object {}: null (§7.3.10), the key is absent",
                        number(target)
                    ),
                ));
                return Ok(reader.finish(Vec::new()));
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
        // A repeat of one indirect entry is a copy of the one already parsed: a shared object is
        // read once per call, even if the cache evicted it (diff review of S1-11, item 3).
        let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
        let mut copies = Copies::new(self.limits.file_bytes);
        // The null items under the gs reading: no intent at their places (S1-102 P2, I3).
        let mut nulls = Nulls::new("/OutputIntents");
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
                intents.push(OutputIntent {
                    place: index,
                    ..intent
                });
                continue;
            }
            let got = reader.item(&array, index)?;
            if let Some(item) = reader.null_item(&got, element.is_none()) {
                nulls.add(index, item);
                continue;
            }
            let value = match got {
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
            // `/S`, `/OutputConditionIdentifier`, `/DestOutputProfile`: null and a reference to a
            // missing object are the absent key (§7.3.7, §7.3.10; S1-95 P2, G1).
            let got = reader.key(&value, b"S")?;
            let subtype = match reader.absent(got, place, "/S of the output intent") {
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
            let got = reader.key(&value, b"OutputConditionIdentifier")?;
            let what = "/OutputConditionIdentifier of the output intent";
            let condition_identifier = match reader.absent(got, place, what) {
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
            let what = "/DestOutputProfile of the output intent";
            let profile = match raw {
                None => None,
                Some(_) => {
                    let got = reader.key(&value, b"DestOutputProfile")?;
                    match reader.absent(got, place, what) {
                        Got::Absent => None,
                        Got::Found(found) if found.stream().is_some() && raw != Some(None) => {
                            found.id()
                        }
                        other => return Err(refuse("DestOutputProfile", &other)),
                    }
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
                place: index,
            };
            // Own copies of `/S` and `/OutputConditionIdentifier` in each item: by a reference to a
            // shared string they repeat (diff review of S1-11, recheck).
            copies.spend(file, at, copied(&intent), "/OutputIntents items")?;
            intents.push(intent);
        }
        let text = |count: usize, first: usize| match count {
            1 => format!(
                "/OutputIntents: 1 null item, at index {first}: no output intent at its place, \
                 as gs reads it"
            ),
            count => format!(
                "/OutputIntents: {}, the first at index {first}: no output intent at their \
                 places, as gs reads them",
                null_items(count)
            ),
        };
        nulls.finish(&mut reader, Some(array.holder()), Some(&text));
        Ok(reader.finish(intents))
    }
}

/// Filter links to decompress in [`Document::profile_key`]: the work counter is `max` for each, the
/// intermediate links of the chain also deduct their output.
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
