//! Shadings of shading patterns under a `/Default*` space (T132; coordinator ruling of
//! 2026-12-06 on the stop at `1e84b804`, cause 3). ISO 32000-1, 8.6.5.6 remaps a device
//! space selected for painting through the `/Default*` entry of the current resource
//! dictionary, the shading dictionary's space included; the check takes the `/Default*`
//! of the resources that name the pattern for the shading of a shading pattern (S1-60
//! Т61), veraPDF 1.30.4 does not. So the shading gets that `/Default*` space as its own
//! `/ColorSpace`: the colour a conforming reader paints is the same.
//!
//! Runs on every converted file, after the fields: a shading pattern (`/PatternType 2`)
//! named in the `/Pattern` resources of a resource dictionary whose `/ColorSpace` holds
//! the `/Default*` of the family of the shading's device `/ColorSpace`. The shading is
//! edited in place when every use of the pattern is under equal `/Default*` values and
//! the shading has no other use; a shared shading dictionary is copied (copy on write)
//! and the pattern names the copy. Anything else (a pattern also used without that
//! `/Default*` or under another one, a shared shading stream, a direct pattern, a device
//! space inside an `Indexed`, `Separation` or `DeviceN` space of the shading) keeps the
//! claim back: the device colour rule of the family, class `Cannot`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Error;
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Put, Store};
use ifpdf_model::{Batch, Document};

use super::plan::Item;

/// Device family names and their `/Default*` keys (ISO 32000-1, 8.6.5.6).
const FAMILIES: [(&[u8], &[u8]); 3] = [
    (b"DeviceGray", b"DefaultGray"),
    (b"DeviceRGB", b"DefaultRGB"),
    (b"DeviceCMYK", b"DefaultCMYK"),
];

/// Device colour rules of part `number` by family (Gray, RGB, CMYK), full ids.
fn rule(number: u8, family: usize) -> &'static str {
    let local = if number == 1 {
        ["6.2.3.3-3", "6.2.3.3-1", "6.2.3.3-2"]
    } else {
        ["6.2.4.3-4", "6.2.4.3-2", "6.2.4.3-3"]
    };
    let id = format!("pdfa{number}:{}", local.get(family).unwrap_or(&""));
    crate::RULES
        .iter()
        .find(|entry| entry.rule.id == id)
        .map_or("pdfa", |entry| entry.rule.id)
}

/// The dictionary `object` names (a stream's dictionary for a stream), one reference
/// resolved.
fn dict_at(store: &Store, object: &Object) -> Option<Dict> {
    match object {
        Object::Dict(dict) => Some(dict.clone()),
        Object::Ref(id) => match &store.get(*id).ok()??.body {
            Body::Object(Object::Dict(dict)) => Some(dict.clone()),
            Body::Stream(stream) => Some(stream.dict.clone()),
            Body::Object(_) => None,
        },
        _ => None,
    }
}

/// `object` with one reference resolved (a stream gives `None`).
fn resolved(store: &Store, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match &store.get(*id).ok()??.body {
            Body::Object(object) => Some(object.clone()),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

/// Family index of a device family name.
fn family_of(name: &[u8]) -> Option<usize> {
    FAMILIES.iter().position(|(device, _)| *device == name)
}

/// Families named inside the array space `items` (one reference level per item).
fn inner_families(store: &Store, items: &[Object]) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    for item in items {
        match resolved(store, item) {
            Some(Object::Name(name)) => found.extend(family_of(name.as_bytes())),
            Some(Object::Array(inner)) => {
                for value in &inner {
                    if let Some(Object::Name(name)) = resolved(store, value) {
                        found.extend(family_of(name.as_bytes()));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

/// One use of a shading pattern: the `/Default*` value of the shading's family in the
/// resources naming it (`None` — those resources have none).
struct Uses {
    family: usize,
    defaults: Vec<Option<Object>>,
}

/// References to each of `ids` from the live objects of `store`.
fn references(store: &Store, ids: &BTreeSet<ObjId>) -> BTreeMap<ObjId, usize> {
    fn walk(object: &Object, ids: &BTreeSet<ObjId>, counts: &mut BTreeMap<ObjId, usize>) {
        match object {
            Object::Ref(id) if ids.contains(id) => *counts.entry(*id).or_default() += 1,
            Object::Array(items) => items.iter().for_each(|item| walk(item, ids, counts)),
            Object::Dict(dict) => dict.iter().for_each(|(_, value)| walk(value, ids, counts)),
            _ => {}
        }
    }
    let mut counts = BTreeMap::new();
    if ids.is_empty() {
        return counts;
    }
    for number in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        let Ok(Some(parsed)) = store.get(ObjId { num: number, r#gen }) else {
            continue;
        };
        match &parsed.body {
            Body::Object(object) => walk(object, ids, &mut counts),
            Body::Stream(stream) => {
                for (_, value) in stream.dict.iter() {
                    walk(value, ids, &mut counts);
                }
            }
        }
    }
    counts
}

/// Fix the shadings of `doc` for part `number`; returns the number of objects changed
/// and the items that keep the claim back.
pub(crate) fn run(doc: &mut Document, number: u8) -> Result<(usize, Vec<Item>), Error> {
    let store = doc.store();
    let mut blocked = Vec::new();
    let mut uses: BTreeMap<ObjId, Uses> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for num in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(num) else {
            continue;
        };
        let holder = ObjId { num, r#gen };
        let Some(dict) = dict_at(store, &Object::Ref(holder)) else {
            continue;
        };
        let Some(value) = dict.get(b"Resources") else {
            continue;
        };
        let key = value.as_ref_id().unwrap_or(holder);
        if !seen.insert(key) {
            continue;
        }
        let Some(resources) = dict_at(store, value) else {
            continue;
        };
        let Some(patterns) = resources.get(b"Pattern").and_then(|p| dict_at(store, p)) else {
            continue;
        };
        let colour = resources
            .get(b"ColorSpace")
            .and_then(|c| dict_at(store, c))
            .unwrap_or_default();
        let defaulted = |family: usize| {
            FAMILIES
                .get(family)
                .and_then(|(_, key)| colour.get(key).cloned())
        };
        for (_, entry) in patterns.iter() {
            let Some(pattern) = dict_at(store, entry) else {
                continue;
            };
            if pattern.get(b"PatternType").and_then(Object::as_int) != Some(2) {
                continue;
            }
            let Some(shading) = pattern.get(b"Shading").and_then(|s| dict_at(store, s)) else {
                continue;
            };
            let space = shading
                .get(b"ColorSpace")
                .and_then(|space| resolved(store, space));
            let object = entry.as_ref_id();
            match (space, object) {
                (Some(Object::Name(name)), Some(id)) => {
                    let Some(family) = family_of(name.as_bytes()) else {
                        continue;
                    };
                    uses.entry(id)
                        .or_insert_with(|| Uses {
                            family,
                            defaults: Vec::new(),
                        })
                        .defaults
                        .push(defaulted(family));
                }
                (Some(Object::Name(name)), None) => {
                    if let Some(family) = family_of(name.as_bytes())
                        && defaulted(family).is_some()
                    {
                        blocked.push(Item {
                            rule: rule(number, family),
                            object: Some(key),
                            reason: "a direct shading pattern with a device space under /Default*"
                                .into(),
                        });
                    }
                }
                (Some(Object::Array(items)), _) => {
                    for family in inner_families(store, &items) {
                        if defaulted(family).is_some() {
                            blocked.push(Item {
                                rule: rule(number, family),
                                object: object.or(Some(key)),
                                reason: "a device space inside the shading space of a pattern \
                                         under /Default*"
                                    .into(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // Patterns every use of which is under one `/Default*` value.
    let mut fixes: Vec<(ObjId, Object)> = Vec::new();
    let patterns: BTreeSet<ObjId> = uses.keys().copied().collect();
    let counts = references(store, &patterns);
    for (&id, found) in &uses {
        if found.defaults.iter().all(Option::is_none) {
            continue;
        }
        let first = found.defaults.first().cloned().flatten();
        let one = found.defaults.iter().all(|value| *value == first);
        match first {
            Some(value) if one && counts.get(&id) == Some(&found.defaults.len()) => {
                fixes.push((id, value));
            }
            _ => blocked.push(Item {
                rule: rule(number, found.family),
                object: Some(id),
                reason: "a shading pattern used under different /Default* spaces or elsewhere"
                    .into(),
            }),
        }
    }
    // Shadings by reference: edited in place when the fixed patterns are all their uses.
    let mut by_shading: BTreeMap<ObjId, Vec<(ObjId, Object)>> = BTreeMap::new();
    let mut direct = Vec::new();
    for (pattern, value) in fixes {
        match dict_at(store, &Object::Ref(pattern)).and_then(|p| p.get(b"Shading").cloned()) {
            Some(Object::Ref(shading)) => {
                by_shading
                    .entry(shading)
                    .or_default()
                    .push((pattern, value));
            }
            _ => direct.push((pattern, value)),
        }
    }
    let shadings: BTreeSet<ObjId> = by_shading.keys().copied().collect();
    let shading_counts = references(store, &shadings);
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    let mut copies: Vec<(ObjId, Dict)> = Vec::new();
    for (shading, users) in by_shading {
        let Some(value) = users.first().map(|(_, value)| value.clone()) else {
            continue;
        };
        let one = users.iter().all(|(_, other)| *other == value);
        if one && shading_counts.get(&shading) == Some(&users.len()) {
            edits.push((shading, value));
            continue;
        }
        match store.get(shading).ok().flatten().map(|p| p.body.clone()) {
            Some(Body::Object(Object::Dict(dict))) => {
                for (pattern, value) in users {
                    let mut copy = dict.clone();
                    copy.insert(Name::new("ColorSpace"), value);
                    copies.push((pattern, copy));
                }
            }
            _ => {
                for (pattern, _) in users {
                    blocked.push(Item {
                        rule: rule(number, uses.get(&pattern).map_or(1, |u| u.family)),
                        object: Some(pattern),
                        reason: "a shared shading stream of a pattern under /Default*".into(),
                    });
                }
            }
        }
    }
    if edits.is_empty() && copies.is_empty() && direct.is_empty() {
        return Ok((0, blocked));
    }
    let changed = super::batch(doc, |batch: &mut Batch<'_>| {
        let mut changed = 0;
        let set = |dict: &mut Dict, value: &Object| {
            dict.insert(Name::new("ColorSpace"), value.clone());
        };
        for (shading, value) in &edits {
            edit_dict(batch, *shading, |dict| set(dict, value))?;
            changed += 1;
        }
        for (pattern, copy) in copies {
            let id = batch.add(Put::Object(Object::Dict(copy)))?;
            edit_dict(batch, pattern, |dict| {
                dict.insert(Name::new("Shading"), Object::Ref(id));
            })?;
            changed += 2;
        }
        for (pattern, value) in &direct {
            edit_dict(batch, *pattern, |dict| {
                if let Some(Object::Dict(shading)) = dict.get(b"Shading") {
                    let mut shading = shading.clone();
                    set(&mut shading, value);
                    dict.insert(Name::new("Shading"), Object::Dict(shading));
                }
            })?;
            changed += 1;
        }
        Ok(changed)
    })?;
    Ok((changed, blocked))
}

/// Edit the dictionary of object `id` (a stream's dictionary for a stream).
fn edit_dict(batch: &mut Batch<'_>, id: ObjId, edit: impl FnOnce(&mut Dict)) -> Result<(), Error> {
    batch.edit(id, |put| {
        match put {
            Put::Object(Object::Dict(dict)) | Put::Stream { dict, .. } => edit(dict),
            Put::Object(_) => {}
        }
        Ok(())
    })?;
    Ok(())
}
