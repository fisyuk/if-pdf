//! Слои (§8.11) — только для печати, по правилу Ghostscript 10.08.0 (замер S1-11,
//! таблица «Слои» брифа; `docs/research/29_gs_annot_oc_aa_rules.md` §2), а где gs на
//! допустимом входе противоречит стандарту, — по стандарту (бриф S1-21, Р1; решение
//! 2026-11-29 «стандарт сильнее gs»).
//!
//! Состояние OCG: `/BaseState /OFF` гасит все OCG, затем `/ON`; иначе все `ON`, а `/ON`
//! не читается; затем `/OFF`, и при `/BaseState /OFF` тоже; затем каждый `/AS` с
//! `/Event /Print` по `/Usage /Print /PrintState`. `/VE`, `/Category`, `/Configs`,
//! `/RBGroups` не действуют; где итог расходится со стандартом — `pdf.gs_reading`.
//!
//! По стандарту, с `pdf.by_standard` там, где gs рисует иначе: OCG с намерением без
//! `View` не влияет на видимость (§8.11.2.3), если `/Intent` в `/D` нет или он `/View`
//! (табл. 101; иначе — как gs, `pdf.oc`); без `/OCProperties` всё видно (§8.11.4.2);
//! OCMD с одной OCG словарём, которой нет в `/AS`, — по `/P` от состояния OCG, `/Usage`
//! без `/AS` не действует (§8.11.4.4). OCG из `/AS` у такой OCMD — как gs (`/Usage` поверх
//! `/P`, `pdf.gs_reading`). Прямой словарь OCG — «объект 0», как у gs (замер З1).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_cos::{Body, Dict, Error, ObjId, Object, Parsed, Warning};

use crate::Read;
use crate::document::Document;
use crate::read::{Got, Reader, kind_of, limit, malformed, number, warning};

/// Код «по стандарту, gs иначе» (решение 2026-11-29; `ifpdf_content::BY_STANDARD`).
const BY_STANDARD: &str = "pdf.by_standard";
use crate::value::Value;

/// Document layers for printing.
#[derive(Clone, Debug)]
pub struct Layers<'a> {
    doc: &'a Document,
    declared: bool,
    groups: Vec<ObjId>,
    listed: BTreeSet<ObjId>,
    /// `/BaseState /OFF` in `/D`.
    base_off: bool,
    on: BTreeSet<ObjId>,
    off: BTreeSet<ObjId>,
    /// `/AS` states with `/Event /Print` in order: the last one applies.
    print: BTreeMap<ObjId, bool>,
    /// The §8.11.2.3 rule applies: there is no `/Intent` in `/D` or it is exactly `/View` (Table
    /// 101; diff review part 1, item 6).
    intents: bool,
    /// OCG intents by number and `/Intent` values by reference — once per document: otherwise the
    /// time is the `/Intent` length × the number of OCMD (diff review part 1, item 4).
    intent_memo: Arc<Mutex<BTreeMap<IntentKey, Intent>>>,
    warnings: Vec<Warning>,
}

impl Document {
    /// Parse the catalog `/OCProperties`. No `/OCProperties` — all OCG are `ON`.
    pub fn layers(&self) -> Result<Layers<'_>, Error> {
        let mut reader = self.reader();
        let mut layers = Layers {
            doc: self,
            declared: false,
            groups: Vec::new(),
            listed: BTreeSet::new(),
            base_off: false,
            on: BTreeSet::new(),
            off: BTreeSet::new(),
            print: BTreeMap::new(),
            intents: true,
            intent_memo: Arc::default(),
            warnings: Vec::new(),
        };
        let file = reader.file();
        let catalog = self.catalog_value();
        let place = Some(catalog.holder());
        let properties = match reader.key(catalog, b"OCProperties")? {
            Got::Absent => return Ok(layers),
            Got::Missing(target) => {
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/OCProperties refers to a missing object {}",
                        number(target)
                    ),
                ));
            }
            Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
            Got::Found(found) => {
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/OCProperties is not a dictionary: {}",
                        kind_of(found.object())
                    ),
                ));
            }
        };
        layers.declared = true;
        layers.read_groups(&mut reader, &properties)?;
        // OCG, прочитанные шагом, — одно множество на весь вызов: `/ON`, `/OFF` и
        // `/OCGs` каждой записи `/AS` не читают их заново (бриф S1-32, Р1, места 7, 11).
        let mut read = layers.listed.clone();
        layers.configuration(&mut reader, &properties, &mut read)?;
        layers.differences(&mut reader);
        layers.warnings = reader.warnings;
        Ok(layers)
    }
}

/// Прямой словарь OCG: Ghostscript сравнивает OCG по номеру объекта, у прямого словаря
/// он 0 (`research/29` §2.1; замер З1 `off_direct_*`, `x_direct_ocg_*`).
pub(crate) const DIRECT: ObjId = ObjId { num: 0, r#gen: 0 };

/// Элементы массива `value` — ссылки на объекты. Отсутствующий — отказ, `null`
/// пропускается. Прямой словарь при `direct` — [`DIRECT`] с `pdf.oc` (табл. 100: OCG —
/// по косвенной ссылке; gs молчит, замер З1), иначе отказ; иное — отказ. `read` —
/// номера, которые шаг уже прочёл как объекты: повтор не читается, номер идёт в итог
/// (бриф S1-32, Р1, места 7, 11).
fn references(
    reader: &mut Reader<'_>,
    value: &Value,
    key: &str,
    direct: bool,
    read: &mut BTreeSet<ObjId>,
) -> Result<Vec<ObjId>, Error> {
    let file = reader.file();
    let place = Some(value.holder());
    let items = match value.object() {
        Some(Object::Array(items)) => items.as_slice(),
        _ => &[],
    };
    let mut ids = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if let Some(id) = item.as_ref_id()
            && read.contains(&id)
        {
            ids.push(id);
            continue;
        }
        match reader.item(value, index)? {
            Got::Found(found) => match found.id() {
                Some(id) => {
                    read.insert(id);
                    ids.push(id);
                }
                None if matches!(found.object(), Some(Object::Null)) => {}
                None if direct && matches!(found.object(), Some(Object::Dict(_))) => {
                    reader.warn(warning(
                        file,
                        "pdf.oc",
                        place,
                        format!(
                            "direct dictionary in {key} (Table 100: OCG is by indirect reference): as gs does, it is any direct OCG"
                        ),
                    ));
                    ids.push(DIRECT);
                }
                None => {
                    return Err(malformed(
                        file,
                        place,
                        format!("{key} item is not a reference: {}", kind_of(found.object())),
                    ));
                }
            },
            Got::Missing(target) => {
                return Err(malformed(
                    file,
                    place,
                    format!("{key} item refers to a missing object {}", number(target)),
                ));
            }
            Got::Absent => {}
        }
    }
    Ok(ids)
}

fn is_array(value: &Value) -> bool {
    matches!(value.object(), Some(Object::Array(_)))
}

impl<'a> Layers<'a> {
    fn note(&self, reader: &mut Reader<'_>, object: Option<ObjId>, text: impl Into<String>) {
        reader.warn(warning(reader.file(), "pdf.oc", object, text));
    }

    /// `/OCGs` (Table 100): a reference to a missing object is skipped.
    fn read_groups(&mut self, reader: &mut Reader<'_>, properties: &Value) -> Result<(), Error> {
        let file = reader.file();
        let place = Some(properties.holder());
        let array = match reader.key(properties, b"OCGs")? {
            Got::Absent => {
                self.note(reader, place, "no /OCGs in /OCProperties (Table 100)");
                return Ok(());
            }
            Got::Missing(target) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/OCGs refers to a missing object {}", number(target)),
                ));
            }
            Got::Found(found) if is_array(&found) => found,
            Got::Found(found) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/OCGs is not an array: {}", kind_of(found.object())),
                ));
            }
        };
        let len = match array.object() {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        };
        for index in 0..len {
            // Повтор в `/OCGs` узнаётся по номеру до чтения (бриф S1-32, Р1, место 6).
            let raw = match array.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if raw.is_some_and(|id| self.listed.contains(&id)) {
                continue;
            }
            match reader.item(&array, index)? {
                Got::Found(found) => match found.id() {
                    Some(id) => {
                        if self.listed.insert(id) {
                            self.groups.push(id);
                        }
                    }
                    None if matches!(found.object(), Some(Object::Null)) => {}
                    None => {
                        return Err(malformed(
                            file,
                            place,
                            format!("/OCGs item is not a reference: {}", kind_of(found.object())),
                        ));
                    }
                },
                // Ghostscript пропускает отсутствующий элемент молча (§7.3.10: null).
                Got::Missing(_) | Got::Absent => {}
            }
        }
        Ok(())
    }

    /// The default configuration `/D` (Table 101). `read` is as in [`references`].
    fn configuration(
        &mut self,
        reader: &mut Reader<'_>,
        properties: &Value,
        read: &mut BTreeSet<ObjId>,
    ) -> Result<(), Error> {
        let file = reader.file();
        let place = Some(properties.holder());
        let config = match reader.key(properties, b"D")? {
            Got::Absent => {
                self.note(
                    reader,
                    place,
                    "no /D in /OCProperties (Table 100): all OCGs are ON",
                );
                return Ok(());
            }
            Got::Missing(target) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/D refers to a missing object {}", number(target)),
                ));
            }
            Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
            Got::Found(found) => {
                self.note(
                    reader,
                    place,
                    format!(
                        "/D in /OCProperties is not a dictionary ({}): the key has no effect",
                        kind_of(found.object())
                    ),
                );
                return Ok(());
            }
        };
        let place = Some(config.holder());
        let missing = |key: &str, target: ObjId| {
            malformed(
                file,
                place,
                format!("/{key} in /D refers to a missing object {}", number(target)),
            )
        };
        match reader.key(&config, b"BaseState")? {
            Got::Absent => {}
            Got::Missing(target) => return Err(missing("BaseState", target)),
            Got::Found(found) => match found.object().and_then(Object::as_name) {
                Some(b"ON") => {}
                Some(b"OFF") => {
                    self.base_off = true;
                    self.note(
                        reader,
                        place,
                        "/BaseState /OFF in /D (Table 101: ON in /D): all OCGs are OFF, then /ON",
                    );
                }
                _ => self.note(
                    reader,
                    place,
                    "/BaseState in /D is not /ON (Table 101): read as ON, as gs does",
                ),
            },
        }
        match reader.key(&config, b"Intent")? {
            Got::Absent => {}
            Got::Missing(target) => return Err(missing("Intent", target)),
            Got::Found(found) if found.object().and_then(Object::as_name) == Some(b"View") => {}
            Got::Found(_) => {
                self.intents = false;
                self.note(
                    reader,
                    place,
                    "/Intent in /D is not /View (Table 101: 'The value shall be View for the document's default configuration'): OCG intents are not taken into account, as gs does",
                );
            }
        }
        // `/ON` при `/BaseState`, не равном `/OFF`, Ghostscript не читает вовсе.
        if self.base_off {
            match reader.key(&config, b"ON")? {
                Got::Absent => {}
                Got::Missing(target) => return Err(missing("ON", target)),
                Got::Found(found) if is_array(&found) => {
                    self.on = references(reader, &found, "/ON", true, read)?
                        .into_iter()
                        .collect();
                }
                Got::Found(found) => self.note(
                    reader,
                    place,
                    format!(
                        "/ON in /D is not an array ({}): the key has no effect",
                        kind_of(found.object())
                    ),
                ),
            }
        }
        match reader.key(&config, b"OFF")? {
            Got::Absent => {}
            Got::Missing(target) => return Err(missing("OFF", target)),
            Got::Found(found) if is_array(&found) => {
                self.off = references(reader, &found, "/OFF", true, read)?
                    .into_iter()
                    .collect();
            }
            Got::Found(found) => self.note(
                reader,
                place,
                format!(
                    "/OFF in /D is not an array ({}): the key has no effect",
                    kind_of(found.object())
                ),
            ),
        }
        self.usage(reader, &config, read)
    }

    /// `/AS` with `/Event /Print`: each OCG from `/OCGs` — by its `/Usage /Print /PrintState`; no
    /// state — `ON`. `/Category` is not read.
    ///
    /// The state of an OCG depends only on it, so the order of entries does not matter. A shared
    /// reference does not multiply the work: an indirect `/AS` entry and an indirect `/OCGs` array
    /// are walked once, the state of an OCG is read once; the (entry, OCG) pairs are no more than
    /// `Limits::items` (security review S1-11).
    fn usage(
        &mut self,
        reader: &mut Reader<'_>,
        config: &Value,
        read: &mut BTreeSet<ObjId>,
    ) -> Result<(), Error> {
        let file = reader.file();
        let place = Some(config.holder());
        let array = match reader.key(config, b"AS")? {
            Got::Absent => return Ok(()),
            Got::Found(found) if is_array(&found) => found,
            Got::Missing(target) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/AS in /D refers to a missing object {}", number(target)),
                ));
            }
            Got::Found(found) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/AS in /D is not an array: {}", kind_of(found.object())),
                ));
            }
        };
        let len = match array.object() {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        };
        let mut entries = BTreeSet::new();
        let mut arrays = BTreeSet::new();
        let mut states: BTreeMap<ObjId, bool> = BTreeMap::new();
        let mut pairs = 0usize;
        for index in 0..len {
            // Повтор записи узнаётся по номеру до чтения (бриф S1-32, Р1, место 8).
            let raw = match array.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if raw.is_some_and(|id| entries.contains(&id)) {
                continue;
            }
            let entry = match reader.item(&array, index)? {
                Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
                Got::Found(found) => {
                    return Err(malformed(
                        file,
                        place,
                        format!("/AS item is not a dictionary: {}", kind_of(found.object())),
                    ));
                }
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        place,
                        format!("/AS item refers to a missing object {}", number(target)),
                    ));
                }
                Got::Absent => continue,
            };
            if let Some(id) = entry.id()
                && !entries.insert(id)
            {
                continue;
            }
            let at = Some(entry.holder());
            // Имя `/Event` сравнивается без копии: по ссылке оно может быть общим и
            // огромным (ревью диффа S1-11, перепроверка, тот же класс).
            let print = match reader.key(&entry, b"Event")? {
                Got::Found(found) => found.object().and_then(Object::as_name) == Some(b"Print"),
                Got::Absent => false,
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        at,
                        format!(
                            "/Event in /AS refers to a missing object {}",
                            number(target)
                        ),
                    ));
                }
            };
            if !print {
                continue;
            }
            // Общий массив `/OCGs` по ссылке — по номеру до чтения (бриф S1-32, Р1,
            // место 12).
            let shared = entry
                .dict()
                .and_then(|dict| dict.get(b"OCGs"))
                .and_then(Object::as_ref_id);
            if shared.is_some_and(|id| arrays.contains(&id)) {
                continue;
            }
            let groups = match reader.key(&entry, b"OCGs")? {
                Got::Absent => continue,
                Got::Found(found) if is_array(&found) => found,
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        at,
                        format!("/OCGs in /AS refers to a missing object {}", number(target)),
                    ));
                }
                Got::Found(found) => {
                    return Err(malformed(
                        file,
                        at,
                        format!("/OCGs in /AS is not an array: {}", kind_of(found.object())),
                    ));
                }
            };
            if let Some(id) = groups.id()
                && !arrays.insert(id)
            {
                continue;
            }
            for id in references(reader, &groups, "/OCGs in /AS", false, read)? {
                pairs += 1;
                if pairs > self.doc.limits.items {
                    return Err(limit(file, at, "too many pairs 'entry of /AS, OCG' in /D"));
                }
                let state = match states.get(&id) {
                    Some(state) => *state,
                    None => {
                        let state = print_state(reader, id)?;
                        states.insert(id, state);
                        state
                    }
                };
                self.print.insert(id, state);
            }
        }
        Ok(())
    }

    /// `pdf.gs_reading` for each OCG whose Ghostscript state when printing is not equal to the
    /// state of `/D` by the standard.
    fn differences(&self, reader: &mut Reader<'_>) {
        let file = reader.file();
        let mut all = self.listed.clone();
        all.extend(self.on.iter().copied());
        all.extend(self.off.iter().copied());
        all.extend(self.print.keys().copied());
        all.remove(&DIRECT);
        for id in all {
            let printed = self.is_on(id);
            let standard = self.is_on_default(id);
            if printed == standard {
                continue;
            }
            let state = |on: bool| if on { "ON" } else { "OFF" };
            let text = if self.print.contains_key(&id) {
                format!(
                    "standard: a printing application does not apply /AS (§8.11.4.5), OCG {}; gs: /AS with /Event /Print is applied, OCG {}",
                    state(standard),
                    state(printed)
                )
            } else {
                format!(
                    "standard: with /BaseState /OFF only /ON is applied (§8.11.4.5 b), OCG {}; gs: /OFF is applied after /ON, OCG {}",
                    state(standard),
                    state(printed)
                )
            };
            reader.warn(warning(file, "pdf.gs_reading", Some(id), text));
        }
    }

    /// Whether there is `/OCProperties`.
    pub fn declared(&self) -> bool {
        self.declared
    }

    /// `/OCGs` in order, without missing ones.
    pub fn groups(&self) -> &[ObjId] {
        &self.groups
    }

    /// The OCG state when printing by the Ghostscript rule.
    pub fn is_on(&self, ocg: ObjId) -> bool {
        if !self.declared {
            return true;
        }
        let mut on = !self.base_off || self.on.contains(&ocg);
        if self.off.contains(&ocg) {
            on = false;
        }
        self.print.get(&ocg).copied().unwrap_or(on)
    }

    /// The OCG state by `/D` and the standard (§8.11.4.5 a–b), without `/AS`.
    pub fn is_on_default(&self, ocg: ObjId) -> bool {
        if !self.declared {
            return true;
        }
        if self.base_off {
            self.on.contains(&ocg)
        } else {
            !self.off.contains(&ocg)
        }
    }

    /// Warnings of the `layers` step.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// The OCG state by `/D` as Ghostscript reads it (`research/29` §2.1): without `/AS`. This is
    /// the state of an OCG inside an OCMD given as an array and before `/Usage` for an OCMD given
    /// as a dictionary.
    pub(crate) fn base(&self, ocg: ObjId) -> bool {
        if !self.declared {
            return true;
        }
        (!self.base_off || self.on.contains(&ocg)) && !self.off.contains(&ocg)
    }

    /// Visibility when printing: `oc` is the value of `/OC` or an entry of `/Properties` as in the
    /// file, a reference or a dictionary. Not a dictionary — a refusal: the caller decides earlier
    /// (`BDC` — visible, `Do` — a gs repair, brief S1-21, R1).
    ///
    /// The result is by the gs rule, and where gs on an admissible input contradicts the standard —
    /// by the standard with `pdf.by_standard` (R1, R10): once per kind, the text names the clauses
    /// of the standard.
    pub fn visible(&self, oc: &Object) -> Result<Read<bool>, Error> {
        let mut reader = self.doc.reader();
        let file = reader.file();
        let (id, holder): (Option<ObjId>, Holder<'_>) = match oc {
            Object::Ref(id) => match reader.get(*id)? {
                Some(parsed) => (Some(*id), Holder::Parsed(parsed)),
                None => {
                    return Err(malformed(
                        file,
                        None,
                        format!("/OC refers to a missing object {}", number(*id)),
                    ));
                }
            },
            Object::Dict(dict) => (None, Holder::Direct(dict)),
            other => {
                return Err(malformed(
                    file,
                    None,
                    format!("/OC is not a dictionary: {}", kind_of(Some(other))),
                ));
            }
        };
        let Some(dict) = holder.dict() else {
            return Err(malformed(file, id, "/OC is not a dictionary"));
        };
        let kind = name_of(
            &mut reader,
            dict.get(b"Type"),
            id,
            "/Type of the /OC dictionary",
            &[b"OCG", b"OCMD"],
        )?;
        let mut why = Why::default();
        let seen = match kind {
            Some(b"OCG") => {
                let group = match id {
                    Some(id) => id,
                    None => {
                        reader.warn(warning(
                            file,
                            "pdf.oc",
                            None,
                            "direct dictionary of OCG (Table 100: OCG is by indirect reference): as gs does, it is object 0",
                        ));
                        DIRECT
                    }
                };
                self.group(&mut reader, group, dict, &mut why)?
            }
            Some(b"OCMD") => self.membership(&mut reader, id, dict, &mut why)?,
            _ => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    id,
                    "/OC dictionary without /Type /OCG or /OCMD (Tables 98, 99): visible, as gs does",
                ));
                Seen::both(true)
            }
        };
        if seen.ours != seen.gs {
            let state = |on: bool| if on { "visible" } else { "hidden" };
            let clauses = why.text();
            debug_assert!(
                !clauses.is_empty(),
                "pdf.by_standard without a clause of the standard"
            );
            reader.warn(warning(
                file,
                BY_STANDARD,
                None,
                format!(
                    "layer: by the standard {} ({clauses}); gs: {}",
                    state(seen.ours),
                    state(seen.gs)
                ),
            ));
        }
        Ok(reader.finish(seen.ours))
    }

    /// OCG `id` (§8.11.2.1): the state when printing; outside `/OCGs` — `pdf.oc`. An intent without
    /// `View` — by the standard: the group does not affect visibility (§8.11.2.3), if the rule
    /// applies ([`Layers::intents`]); otherwise — as gs.
    fn group(
        &self,
        reader: &mut Reader<'_>,
        id: ObjId,
        dict: &Dict,
        why: &mut Why,
    ) -> Result<Seen, Error> {
        let file = reader.file();
        if !self.declared {
            reader.warn(warning(
                file,
                "pdf.oc",
                Some(id).filter(|id| *id != DIRECT),
                "no /OCProperties: optional content has no effect (§8.11.4.2); in gs the OCG is visible too",
            ));
            return Ok(Seen::both(true));
        }
        if !self.listed.contains(&id) {
            reader.warn(warning(
                file,
                "pdf.oc",
                Some(id).filter(|id| *id != DIRECT),
                "OCG is not from /OCGs (Table 100: 'Every optional content group shall be included')",
            ));
        }
        let gs = self.is_on(id);
        match self.intent(reader, id, dict)? {
            Intent::View => Ok(Seen::both(gs)),
            Intent::Other if self.intents => {
                why.intent = true;
                Ok(Seen { ours: true, gs })
            }
            Intent::Other => Ok(Seen::both(gs)),
            Intent::Invalid => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    Some(id).filter(|id| *id != DIRECT),
                    "/Intent of OCG is neither View nor Design (§8.11.2.3: 'shall not use a value other than Design or View'): not read, as gs does",
                ));
                Ok(Seen::both(gs))
            }
        }
    }

    /// OCMD (§8.11.2.2, Table 99): `/OCGs` as a dictionary or array, `/P`; `/VE` is not read —
    /// `pdf.gs_reading`. The gs rule is `research/29` §2.2; where the standard decides — [`Why`].
    fn membership(
        &self,
        reader: &mut Reader<'_>,
        id: Option<ObjId>,
        dict: &Dict,
        why: &mut Why,
    ) -> Result<Seen, Error> {
        let file = reader.file();
        if !self.declared {
            reader.warn(warning(
                file,
                "pdf.oc",
                id,
                "no /OCProperties: optional content has no effect (§8.11.4.2)",
            ));
        }
        let missing = |target: ObjId| {
            malformed(
                file,
                id,
                format!(
                    "/OCGs of the OCMD dictionary refers to a missing object {}",
                    number(target)
                ),
            )
        };
        // Без копии: OCG по номеру; прямой словарь — объект 0, как у gs (замер З1
        // `on_direct_base_off`). Элементы не словари (кроме `null`) и `/OCGs` не словарь,
        // не массив и не `null` gs пропускает молча и смотрит `/BaseState` (замер З1
        // `arr_*`, `ocgs_int_*`); модель, как до S1-21, отказывает: правило держит
        // `tests/hostile.rs` (строка очереди и вопрос координатору).
        let mut members: Vec<Member<'_>> = Vec::new();
        let mut shape = Shape::Absent;
        let ocgs_ref;
        let ocgs = match dict.get(b"OCGs") {
            Some(Object::Ref(target)) => {
                ocgs_ref = reader.get(*target)?.ok_or_else(|| missing(*target))?;
                match &ocgs_ref.body {
                    Body::Object(Object::Dict(_)) => {
                        shape = Shape::Single;
                        members.push(Member {
                            id: *target,
                            holder: Holder::Parsed(ocgs_ref.clone()),
                        });
                        None
                    }
                    Body::Object(object) => Some(object),
                    Body::Stream(_) => {
                        return Err(malformed(
                            file,
                            id,
                            "/OCGs of the OCMD dictionary is a stream",
                        ));
                    }
                }
            }
            other => other,
        };
        match ocgs {
            None => {}
            Some(Object::Dict(direct)) => {
                shape = Shape::Single;
                members.push(Member {
                    id: DIRECT,
                    holder: Holder::Direct(direct),
                });
            }
            Some(Object::Null) => shape = Shape::Null,
            Some(Object::Array(items)) => {
                shape = Shape::Array;
                // Член по ссылке — один раз (бриф S1-32, Р1, место 9): повтор `retain`
                // ниже всё равно убрал бы.
                let mut taken = BTreeSet::new();
                for item in items {
                    match item {
                        Object::Null => {}
                        Object::Dict(direct) => members.push(Member {
                            id: DIRECT,
                            holder: Holder::Direct(direct),
                        }),
                        Object::Ref(target) if taken.contains(target) => {}
                        Object::Ref(target) => {
                            taken.insert(*target);
                            let parsed = reader.get(*target)?.ok_or_else(|| missing(*target))?;
                            if !matches!(parsed.body, Body::Object(Object::Dict(_))) {
                                return Err(malformed(
                                    file,
                                    id,
                                    format!(
                                        "/OCGs item of the OCMD dictionary {} is not an OCG",
                                        number(*target)
                                    ),
                                ));
                            }
                            members.push(Member {
                                id: *target,
                                holder: Holder::Parsed(parsed),
                            });
                        }
                        other => {
                            return Err(malformed(
                                file,
                                id,
                                format!(
                                    "/OCGs item of the OCMD dictionary is not a reference: {}",
                                    kind_of(Some(other))
                                ),
                            ));
                        }
                    }
                }
            }
            Some(other) => {
                return Err(malformed(
                    file,
                    id,
                    format!("/OCGs of the OCMD dictionary: {}", kind_of(Some(other))),
                ));
            }
        }
        // Повтор OCG в `/OCGs` OCMD ничего не меняет: состояние считается один раз.
        let mut seen_ids = BTreeSet::new();
        members.retain(|member| seen_ids.insert(member.id));
        let mut groups = Vec::with_capacity(members.len());
        for member in &members {
            let Some(group) = member.holder.dict() else {
                continue;
            };
            let kind = name_of(
                reader,
                group.get(b"Type"),
                Some(member.id),
                "/Type OCG",
                &[b"OCG"],
            )?;
            if kind.is_none() {
                return Err(malformed(
                    file,
                    id,
                    format!(
                        "/OCGs item of the OCMD dictionary {} is not an OCG",
                        number(member.id)
                    ),
                ));
            }
            if !self.listed.contains(&member.id) && self.declared {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    Some(member.id).filter(|id| *id != DIRECT),
                    "OCG is not from /OCGs (Table 100: 'Every optional content group shall be included')",
                ));
            }
            let intent = match self.intent(reader, member.id, group)? {
                Intent::View => true,
                Intent::Other => !self.intents,
                Intent::Invalid => {
                    reader.warn(warning(
                        file,
                        "pdf.oc",
                        Some(member.id).filter(|id| *id != DIRECT),
                        "/Intent of OCG is neither View nor Design (§8.11.2.3): not read, as gs does",
                    ));
                    true
                }
            };
            // `/Usage /Print /PrintState` gs читает только у OCMD словарём.
            let usage = match shape {
                Shape::Single => usage_state(reader, member.id, group)?,
                _ => None,
            };
            groups.push((member.id, intent, usage));
        }
        if dict.contains_key(b"VE") {
            reader.warn(warning(
                file,
                "pdf.gs_reading",
                id,
                "standard: /VE is preferred if the reader supports it (§8.11.2.2, note 2); gs: /VE is not read, visibility is by /OCGs and /P",
            ));
        }
        let policy = match dict.get(b"P") {
            None => Policy::Known(b"AnyOn"),
            Some(object) => policy_of(reader, object, id)?,
        };
        let policy = match policy {
            Policy::Known(name) => name,
            Policy::Unknown => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    id,
                    "/P of the OCMD dictionary is not from Table 99: read as AnyOn, as gs does",
                ));
                b"AnyOn".as_slice()
            }
            Policy::NotName => {
                // Замер З1 (`p_not_name_*`, `dict_p_int_*`): gs видит такую OCMD всегда.
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    id,
                    "/P of the OCMD dictionary is not a name (Table 99): the OCMD is visible, as gs does",
                ));
                return Ok(Seen::both(true));
            }
        };
        let apply = |states: Vec<bool>| match policy {
            b"AllOn" => states.iter().all(|on| *on),
            b"AnyOff" => states.iter().any(|on| !on),
            b"AllOff" => states.iter().all(|on| !on),
            _ => states.iter().any(|on| *on),
        };
        // gs (`research/29` §2.2): нет `/OCGs` — видно; нет ни одного словаря — по
        // `/BaseState`; словарь — `/P` от base(G), затем `/Usage` поверх; массив — `/P`
        // от base(·) без `/AS`.
        let gs = match (shape, groups.as_slice()) {
            (Shape::Absent, _) => true,
            (_, []) => !self.base_off,
            (Shape::Single, [(group, _, usage)]) => {
                usage.unwrap_or_else(|| apply(vec![self.base(*group)]))
            }
            (_, all) => apply(all.iter().map(|(group, _, _)| self.base(*group)).collect()),
        };
        let ours = if !self.declared {
            why.properties = true;
            true
        } else {
            match (shape, groups.as_slice()) {
                (Shape::Absent, _) => true,
                (_, []) => {
                    if self.base_off {
                        reader.warn(warning(
                            file,
                            "pdf.oc",
                            id,
                            "OCMD without OCG with /BaseState /OFF (Table 101: ON in /D): hidden, as gs does",
                        ));
                    }
                    !self.base_off
                }
                (_, all) => {
                    let kept: Vec<ObjId> = all
                        .iter()
                        .filter(|(_, intent, _)| *intent)
                        .map(|(group, _, _)| *group)
                        .collect();
                    if kept.len() < all.len() {
                        why.intent = true;
                    }
                    if kept.is_empty() {
                        // Толкование брифа Р1: группы без `View` выпали все — OCMD видна.
                        true
                    } else if let (Shape::Single, [(group, _, usage)]) = (shape, all) {
                        if self.print.contains_key(group) {
                            // OCG из `/AS` с `/Event /Print` — как gs: `/Usage /Print
                            // /PrintState` поверх `/P` (решение координатора по ревью диффа
                            // части 1, п. 5). По стандарту `/P` — от состояния после `/AS`,
                            // а без `PrintState` состояние не меняется (§8.11.4.4).
                            let standard = apply(vec![usage.unwrap_or(self.base(*group))]);
                            if standard != gs {
                                reader.warn(warning(
                                    file,
                                    "pdf.gs_reading",
                                    id,
                                    "standard: OCMD by /P from the state of the OCG after /AS (§8.11.2.2, §8.11.4.4); gs: /Usage /Print /PrintState of the OCG over /P",
                                ));
                            }
                            gs
                        } else {
                            // Без `/AS` `/Usage` не действует (§8.11.4.4): `/P` от base(G).
                            if usage.is_some() {
                                why.usage = true;
                            }
                            apply(vec![self.base(*group)])
                        }
                    } else {
                        // Массив — как gs: base(·) без `/AS` (§8.11.4.5 допускает и это).
                        if kept
                            .iter()
                            .any(|group| self.is_on(*group) != self.base(*group))
                        {
                            reader.warn(warning(
                                file,
                                "pdf.gs_reading",
                                id,
                                "standard: a viewer applies /AS when printing (§8.11.4.5); gs: for an OCMD with an /OCGs array /AS is not read",
                            ));
                        }
                        apply(kept.iter().map(|group| self.base(*group)).collect())
                    }
                }
            }
        };
        Ok(Seen { ours, gs })
    }
}

/// Итог `/OC`: по правилу движка и по правилу gs.
#[derive(Clone, Copy, Debug)]
struct Seen {
    ours: bool,
    gs: bool,
}

impl Seen {
    fn both(visible: bool) -> Seen {
        Seen {
            ours: visible,
            gs: visible,
        }
    }
}

/// Почему движок рисует по стандарту (Р1): пункты для `pdf.by_standard`.
#[derive(Default)]
struct Why {
    properties: bool,
    intent: bool,
    usage: bool,
}

impl Why {
    fn text(&self) -> String {
        let mut parts = Vec::new();
        if self.properties {
            parts.push("without /OCProperties optional content has no effect, §8.11.4.2");
        }
        if self.intent {
            parts.push("OCG with an intent without View does not affect visibility, §8.11.2.3");
        }
        if self.usage {
            parts.push(
                "OCMD by /P from the state of the OCG, /Usage without /AS has no effect, §8.11.2.2 and §8.11.4.4; gs puts /Usage /Print over /P",
            );
        }
        parts.join("; ")
    }
}

/// Вид `/OCGs` OCMD.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shape {
    /// Нет ключа.
    Absent,
    /// Словарь (ссылкой или прямой).
    Single,
    /// Массив.
    Array,
    /// `null` (табл. 99 допускает): у gs — по `/BaseState`.
    Null,
}

/// OCG из `/OCGs` OCMD.
struct Member<'o> {
    id: ObjId,
    holder: Holder<'o>,
}

/// `/P` OCMD.
enum Policy {
    Known(&'static [u8]),
    /// Имя не из табл. 99.
    Unknown,
    /// Не имя.
    NotName,
}

/// `/P` прямо или по ссылке; ссылка на отсутствующий — отказ.
fn policy_of(
    reader: &mut Reader<'_>,
    object: &Object,
    place: Option<ObjId>,
) -> Result<Policy, Error> {
    const POLICIES: [&[u8]; 4] = [b"AllOn", b"AnyOn", b"AnyOff", b"AllOff"];
    let of = |name: &[u8]| match POLICIES.iter().copied().find(|known| *known == name) {
        Some(known) => Policy::Known(known),
        None => Policy::Unknown,
    };
    Ok(match object {
        Object::Name(name) => of(name.as_bytes()),
        Object::Ref(target) => match reader.get(*target)? {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Name(name)) => of(name.as_bytes()),
                _ => Policy::NotName,
            },
            None => {
                return Err(malformed(
                    reader.file(),
                    place,
                    format!(
                        "/P of the OCMD dictionary refers to a missing object {}",
                        number(*target)
                    ),
                ));
            }
        },
        _ => Policy::NotName,
    })
}

/// Намерение OCG (§8.11.2.3) против намерения конфигурации `/D` — `View` (табл. 101).
#[derive(Clone, Copy, Debug)]
enum Intent {
    /// Есть `View` (или ключа нет).
    View,
    /// Только допустимые имена без `View` (`Design`) или пустой массив: группа не влияет
    /// на видимость.
    Other,
    /// Не имя и не массив имён, или имя не `View`/`Design`: нарушение, как у gs.
    Invalid,
}

/// Ключ памяти намерений: OCG по номеру или значение `/Intent` по ссылке.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum IntentKey {
    Group(ObjId),
    Target(ObjId),
}

/// Намерение по значению `/Intent`.
fn intent_names(object: &Object) -> Intent {
    let names: Vec<&[u8]> = match object {
        Object::Name(name) => vec![name.as_bytes()],
        Object::Array(items) => {
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                match item.as_name() {
                    Some(name) => names.push(name),
                    None => return Intent::Invalid,
                }
            }
            names
        }
        _ => return Intent::Invalid,
    };
    if names
        .iter()
        .any(|name| *name != b"View" && *name != b"Design")
    {
        Intent::Invalid
    } else if names.contains(&b"View".as_slice()) {
        Intent::View
    } else {
        Intent::Other
    }
}

impl Layers<'_> {
    fn remembered(&self, key: IntentKey) -> Option<Intent> {
        let memo = self
            .intent_memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        memo.get(&key).copied()
    }

    fn remember(&self, key: IntentKey, intent: Intent) {
        let mut memo = self
            .intent_memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        memo.insert(key, intent);
    }

    /// Намерение OCG `id` со словарём `dict`; косвенная OCG и `/Intent` по ссылке
    /// считаются один раз (прямая OCG — объект 0 — каждый раз: её словарь свой).
    fn intent(&self, reader: &mut Reader<'_>, id: ObjId, dict: &Dict) -> Result<Intent, Error> {
        let group = (id != DIRECT).then_some(IntentKey::Group(id));
        if let Some(found) = group.and_then(|key| self.remembered(key)) {
            return Ok(found);
        }
        let intent = match dict.get(b"Intent") {
            None => Intent::View,
            Some(Object::Ref(target)) => match self.remembered(IntentKey::Target(*target)) {
                Some(found) => found,
                None => {
                    let found = match reader.get(*target)? {
                        Some(parsed) => match &parsed.body {
                            Body::Object(object) => intent_names(object),
                            Body::Stream(_) => Intent::Invalid,
                        },
                        None => {
                            return Err(malformed(
                                reader.file(),
                                group.map(|_| id),
                                format!(
                                    "/Intent of OCG refers to a missing object {}",
                                    number(*target)
                                ),
                            ));
                        }
                    };
                    self.remember(IntentKey::Target(*target), found);
                    found
                }
            },
            Some(object) => intent_names(object),
        };
        if let Some(key) = group {
            self.remember(key, intent);
        }
        Ok(intent)
    }
}

/// `/Usage /Print /PrintState` OCG словаря `dict`: `ON`, `OFF` или `None`, если ключа
/// нет. Иное значение — отказ: gs жалуется (`An object has an unexpected value`, замер
/// З1 `dict_usage_foo`).
fn usage_state(reader: &mut Reader<'_>, id: ObjId, dict: &Dict) -> Result<Option<bool>, Error> {
    let place = Some(id).filter(|id| *id != DIRECT);
    let Some(usage) = sub_dict(reader, dict.get(b"Usage"), place, "/Usage OCG")? else {
        return Ok(None);
    };
    let Some(usage) = usage.dict() else {
        return Ok(None);
    };
    let Some(print) = sub_dict(reader, usage.get(b"Print"), place, "/Usage /Print OCG")? else {
        return Ok(None);
    };
    let Some(print) = print.dict() else {
        return Ok(None);
    };
    match name_of(
        reader,
        print.get(b"PrintState"),
        place,
        "/PrintState OCG",
        &[b"ON", b"OFF"],
    )? {
        Some(b"ON") => Ok(Some(true)),
        Some(_) => Ok(Some(false)),
        None if print.get(b"PrintState").is_none() => Ok(None),
        None => Err(malformed(
            reader.file(),
            place,
            "/PrintState of OCG is neither ON nor OFF: gs complains (An object has an unexpected value)",
        )),
    }
}

/// Словарь прямо или по ссылке; нет ключа — `None`; иное — отказ.
fn sub_dict<'o>(
    reader: &mut Reader<'_>,
    object: Option<&'o Object>,
    place: Option<ObjId>,
    what: &str,
) -> Result<Option<Holder<'o>>, Error> {
    match object {
        None => Ok(None),
        Some(Object::Dict(dict)) => Ok(Some(Holder::Direct(dict))),
        Some(Object::Ref(target)) => match reader.get(*target)? {
            Some(parsed) if matches!(parsed.body, Body::Object(Object::Dict(_))) => {
                Ok(Some(Holder::Parsed(parsed)))
            }
            Some(parsed) => Err(malformed(
                reader.file(),
                place,
                format!("{what} has the wrong type: {}", body_kind(&parsed.body)),
            )),
            None => Err(malformed(
                reader.file(),
                place,
                format!("{what} refers to a missing object {}", number(*target)),
            )),
        },
        Some(other) => Err(malformed(
            reader.file(),
            place,
            format!("{what} has the wrong type: {}", kind_of(Some(other))),
        )),
    }
}

fn body_kind(body: &Body) -> &'static str {
    match body {
        Body::Object(object) => kind_of(Some(object)),
        Body::Stream(_) => "stream",
    }
}

/// Словарь `/OC`: прочитанный косвенный объект или прямой словарь вызывающего.
enum Holder<'o> {
    Parsed(Arc<Parsed>),
    Direct(&'o Dict),
}

impl Holder<'_> {
    fn dict(&self) -> Option<&Dict> {
        match self {
            Holder::Parsed(parsed) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => Some(dict),
                _ => None,
            },
            Holder::Direct(dict) => Some(dict),
        }
    }
}

/// Имя из списка `known` — прямое или по ссылке, как везде в модели (ревью диффа
/// S1-11, п. 7); иное имя или не имя — `None`. Имя сравнивается без копии: по ссылке
/// оно может быть общим и огромным. Ссылка на отсутствующий — отказ.
fn name_of(
    reader: &mut Reader<'_>,
    object: Option<&Object>,
    place: Option<ObjId>,
    what: &str,
    known: &[&'static [u8]],
) -> Result<Option<&'static [u8]>, Error> {
    let find = |name: &[u8]| known.iter().copied().find(|known| *known == name);
    Ok(match object {
        Some(Object::Ref(target)) => match reader.get(*target)? {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Name(name)) => find(name.as_bytes()),
                _ => None,
            },
            None => {
                return Err(malformed(
                    reader.file(),
                    place,
                    format!("{what} refers to a missing object {}", number(*target)),
                ));
            }
        },
        Some(Object::Name(name)) => find(name.as_bytes()),
        _ => None,
    })
}

/// Состояние OCG `id` при печати по её `/Usage /Print /PrintState`; нет — `ON`.
fn print_state(reader: &mut Reader<'_>, id: ObjId) -> Result<bool, Error> {
    let file = reader.file();
    let place = Some(id);
    let group = reader
        .value(id)?
        .ok_or_else(|| malformed(file, place, format!("OCG {} is missing", number(id))))?;
    let refuse = |key: &str, got: &Got| {
        let detail = match got {
            Got::Missing(target) => {
                format!("refers to a missing object {}", number(*target))
            }
            Got::Found(found) => format!("has the wrong type: {}", kind_of(found.object())),
            Got::Absent => String::from("is missing"),
        };
        malformed(file, place, format!("{key} OCG {detail}"))
    };
    if group.stream().is_some() || group.dict().is_none() {
        return Err(refuse("dictionary", &Got::Found(group)));
    }
    let usage = match reader.key(&group, b"Usage")? {
        Got::Absent => return Ok(true),
        Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
        other => return Err(refuse("/Usage", &other)),
    };
    let print = match reader.key(&usage, b"Print")? {
        Got::Absent => return Ok(true),
        Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
        other => return Err(refuse("/Usage /Print", &other)),
    };
    match reader.key(&print, b"PrintState")? {
        Got::Absent => Ok(true),
        Got::Found(found) => match found.object().and_then(Object::as_name) {
            Some(b"OFF") => Ok(false),
            Some(b"ON") => Ok(true),
            _ => Err(refuse("/PrintState", &Got::Found(found))),
        },
        other => Err(refuse("/PrintState", &other)),
    }
}
