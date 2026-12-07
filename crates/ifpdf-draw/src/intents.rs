//! Output intents каталога: задать, заменить, убрать (бриф S1-45, Р2, Р3; ISO 32000-1,
//! §14.11.5, табл. 365). Ядро пишет только ключ `/OutputIntents` каталога и новый поток
//! профиля; ошибки — `draw.*`, предупреждений не пишет, а отдаёт [`IntentFacts`].
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{Body, Bytes, Dict, Name, ObjId, Object, Put, StreamData, Version};
use ifpdf_model::{Document, OutputIntent};
use sha2::{Digest, Sha256};

use crate::draw::{Commit, Committed, Draw};
use crate::error::{Error, usage};
use crate::image::IccId;
use crate::pdf::{decode_text, dict, name, text};
use crate::version;

/// Различных потоков профиля, сравниваемых с новым (Р3, Р7).
const REUSE: usize = 16;

/// Предел строки намерения после кодирования, байт: свой (стандарт строки вне потоков
/// содержимого не ограничивает, прил. C).
const MAX_TEXT: usize = 32_767;

/// Предел имени `/S`, байт (прил. C, табл. C.1).
const MAX_NAME: usize = 127;

/// `/OutputIntents` — PDF 1.4 (табл. 28).
const INTENTS_VERSION: Version = Version { major: 1, minor: 4 };

/// New intent (ISO 32000-1, Table 365).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputIntentSpec {
    /// `/S` is a name without the '/'.
    pub subtype: Vec<u8>,
    /// `/OutputConditionIdentifier`; not empty.
    pub condition_identifier: String,
    /// `/OutputCondition`.
    pub condition: Option<String>,
    /// `/RegistryName`.
    pub registry_name: Option<String>,
    /// `/Info`.
    pub info: Option<String>,
    /// `/DestOutputProfile` is a registry profile ([`Draw::icc`]).
    pub profile: Option<IccId>,
}

/// Edit of the set of catalog intents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IntentEdit {
    /// Intents with the same `/S` → the new one; if there are none, the new one is added.
    Replace(OutputIntentSpec),
    /// The new one only if there is no intent with the same `/S`.
    IfMissing(OutputIntentSpec),
    /// Remove the intents with this `/S`; `None` means all.
    Remove(Option<Vec<u8>>),
}

/// Outcome of the edit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntentAction {
    /// Elements with the same `/S` were replaced by the new one.
    Replaced,
    /// There was no element with the same `/S`: the new one was added.
    Added,
    /// Nothing changed: `IfMissing` with an existing `/S`, or `Replace` where the
    /// only element with the same `/S` is already equal to the new one.
    Kept,
    /// `Remove` removed elements.
    Removed,
    /// `Remove` found nothing.
    NoMatch,
}

/// Profile of the new element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileUse {
    /// A new stream was written.
    New(ObjId),
    /// A reference to an equal stream of the file (rule of S1-33, [`Document::profile_key`]); with
    /// `Kept`, the profile of the kept element.
    Existing(ObjId),
    /// No profile, nothing written, or `Remove`.
    None,
}

/// Information for the warnings of the operation (R4).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IntentFacts {
    /// The `/OutputIntents` key was in the catalog of the input.
    pub had_intents: bool,
    /// After the call ≥ 2 elements with `/DestOutputProfile`, and they are different objects
    /// (veraPDF 6.2.2-2, 6.2.3-2). The state of the set after the call, also without
    /// changes (`Kept`, `NoMatch`): then it is the set of the input.
    pub profiles_differ: bool,
    /// Class of the new profile (header bytes 12–15).
    pub class: Option<[u8; 4]>,
    /// The size field (bytes 0–3, u32 BE) is not equal to the length of the new profile.
    pub size_mismatch: bool,
    /// The version that the document lacks for the new intent (Table 28 and `of_icc`);
    /// only if the input had no `/OutputIntents`. The version is not raised (R3).
    pub version_low: Option<Version>,
}

/// Result of [`Draw::apply_intent_edit`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IntentsEdited {
    pub action: IntentAction,
    /// Elements of the former array removed.
    pub removed: usize,
    pub profile: ProfileUse,
    pub facts: IntentFacts,
}

/// Значение текстового ключа для сравнения: нет, текст, не строка.
#[derive(Debug, Eq, PartialEq)]
enum Text {
    Absent,
    Str(String),
    Other,
}

/// Новый профиль: байты, каналы, ключ «длина, SHA-256».
struct NewProfile {
    bytes: std::sync::Arc<[u8]>,
    channels: u8,
    key: (usize, [u8; 32]),
}

/// Ключи распакованных профилей файла одного вызова (каждый поток — не больше раза).
struct Keys<'d> {
    doc: &'d Document,
    max: usize,
    known: BTreeMap<ObjId, Option<(usize, [u8; 32])>>,
}

impl Keys<'_> {
    /// Поток `id` — тот же профиль, что новый: `/N` = числу каналов, равны длина и
    /// SHA-256 распакованных байтов (Р3).
    fn same(&mut self, id: ObjId, new: &NewProfile) -> Result<bool, Error> {
        if let Some(known) = self.known.get(&id) {
            return Ok(*known == Some(new.key));
        }
        let channels = match self.doc.get(id)? {
            Some(parsed) => match &parsed.body {
                Body::Stream(stream) => match stream.dict.get(b"N") {
                    Some(Object::Int(n)) => Some(*n),
                    _ => None,
                },
                _ => None,
            },
            None => None,
        };
        let key = if channels == Some(i64::from(new.channels)) {
            self.doc.profile_key(id, self.max)?
        } else {
            None
        };
        self.known.insert(id, key);
        Ok(key == Some(new.key))
    }
}

fn check_name(subtype: &[u8]) -> Result<(), Error> {
    if subtype.is_empty() || subtype.len() > MAX_NAME {
        return Err(usage(
            "draw.intent",
            format!("/S: {} bytes, need 1…{MAX_NAME}", subtype.len()),
        ));
    }
    if !subtype.iter().all(|byte| (0x21..=0x7e).contains(byte)) {
        return Err(usage("draw.intent", "/S: only bytes 0x21…0x7E"));
    }
    Ok(())
}

fn check_text(key: &str, value: &str) -> Result<(), Error> {
    let length = match text(value) {
        Object::Str(bytes) => bytes.len(),
        _ => 0,
    };
    if length > MAX_TEXT {
        return Err(usage(
            "draw.intent",
            format!("/{key}: {length} bytes after encoding, limit {MAX_TEXT}"),
        ));
    }
    Ok(())
}

/// Строки, `/S` и обязательность профиля и `/Info` (табл. 365, Р2).
fn check_spec(spec: &OutputIntentSpec) -> Result<(), Error> {
    check_name(&spec.subtype)?;
    if spec.condition_identifier.is_empty() {
        return Err(usage("draw.intent", "/OutputConditionIdentifier is empty"));
    }
    check_text("OutputConditionIdentifier", &spec.condition_identifier)?;
    for (key, value) in [
        ("OutputCondition", &spec.condition),
        ("RegistryName", &spec.registry_name),
        ("Info", &spec.info),
    ] {
        if let Some(value) = value {
            check_text(key, value)?;
        }
    }
    // `Custom` — по определению не стандартное условие; иначе признак стандартного —
    // указанный реестр (NPES PDF/X Application Notes v4 §2.16.4–2.16.5 по S1-42).
    let custom = spec.condition_identifier == "Custom";
    if (custom || spec.registry_name.is_none()) && (spec.profile.is_none() || spec.info.is_none()) {
        return Err(usage(
            "draw.intent_profile",
            "condition is not from the registry (or Custom): /DestOutputProfile and /Info are needed (Table 365)",
        ));
    }
    Ok(())
}

/// Текстовый ключ элемента: строка — декодированная, ссылка на строку — тоже.
fn text_of(doc: &Document, dict: &Dict, key: &[u8]) -> Result<Text, Error> {
    let object = match dict.get(key) {
        None => return Ok(Text::Absent),
        Some(Object::Ref(id)) => match doc.get(*id)? {
            Some(parsed) => match &parsed.body {
                Body::Object(object) => object.clone(),
                _ => return Ok(Text::Other),
            },
            None => return Ok(Text::Absent),
        },
        Some(object) => object.clone(),
    };
    Ok(match object {
        Object::Str(bytes) => Text::Str(decode_text(&bytes)),
        Object::Null => Text::Absent,
        _ => Text::Other,
    })
}

fn text_spec(value: Option<&String>) -> Text {
    value.map_or(Text::Absent, |value| Text::Str(value.clone()))
}

/// Элемент равен новому (Р3): тот же `/S`, равные декодированные строки четырёх
/// текстовых ключей табл. 365 (нет = нет), профиль — тот же поток или оба без
/// профиля. `/Type` и ключи вне табл. 365 не сравниваются.
fn equal(
    doc: &Document,
    intent: &OutputIntent,
    spec: &OutputIntentSpec,
    new: Option<&NewProfile>,
    keys: &mut Keys<'_>,
) -> Result<bool, Error> {
    let Some(dict) = intent.value.dict() else {
        return Ok(false);
    };
    for (key, want) in [
        (
            &b"OutputConditionIdentifier"[..],
            Text::Str(spec.condition_identifier.clone()),
        ),
        (b"OutputCondition", text_spec(spec.condition.as_ref())),
        (b"RegistryName", text_spec(spec.registry_name.as_ref())),
        (b"Info", text_spec(spec.info.as_ref())),
    ] {
        if text_of(doc, dict, key)? != want {
            return Ok(false);
        }
    }
    match (intent.profile, new) {
        (None, None) => Ok(true),
        (Some(id), Some(new)) => keys.same(id, new),
        _ => Ok(false),
    }
}

/// Элементы прежнего массива как в файле: ссылка — ссылкой, прямой словарь — значением.
fn raw_items(doc: &Document) -> Result<Vec<Object>, Error> {
    let items = match doc.catalog().get(b"OutputIntents") {
        None => return Ok(Vec::new()),
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(id)) => match doc.get(*id)? {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Array(items)) => items.clone(),
                _ => return Err(usage("draw.internal", "/OutputIntents is not an array")),
            },
            None => return Err(usage("draw.internal", "/OutputIntents is missing")),
        },
        Some(_) => return Err(usage("draw.internal", "/OutputIntents is not an array")),
    };
    Ok(items)
}

/// Новый элемент: прямой словарь, ключи в порядке табл. 365 (ISO 32000-1, §14.11.5).
fn element(spec: &OutputIntentSpec, profile: Option<ObjId>) -> Result<Object, Error> {
    let mut pairs = vec![
        ("Type", name("OutputIntent")),
        ("S", name(spec.subtype.clone())),
        (
            "OutputConditionIdentifier",
            text(&spec.condition_identifier),
        ),
    ];
    for (key, value) in [
        ("OutputCondition", &spec.condition),
        ("RegistryName", &spec.registry_name),
        ("Info", &spec.info),
    ] {
        if let Some(value) = value {
            pairs.push((key, text(value)));
        }
    }
    if let Some(id) = profile {
        pairs.push(("DestOutputProfile", Object::Ref(id)));
    }
    Ok(Object::Dict(dict(pairs)?))
}

/// Место в новом массиве: прежний элемент с номером или новый.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Slot {
    Old(usize),
    New,
}

/// Решение до фиксации.
struct Outcome {
    action: IntentAction,
    removed: usize,
    /// Новый массив; `None` — ничего не меняется.
    slots: Option<Vec<Slot>>,
    /// Равный поток файла для нового элемента или профиль оставленного (`Kept`).
    existing: Option<ObjId>,
}

/// Первый равный новому среди первых [`REUSE`] различных потоков `/DestOutputProfile`
/// набора по порядку массива (в том числе убираемых).
fn reuse(
    intents: &[OutputIntent],
    new: &NewProfile,
    keys: &mut Keys<'_>,
) -> Result<Option<ObjId>, Error> {
    let mut seen = BTreeSet::new();
    for id in intents.iter().filter_map(|intent| intent.profile) {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > REUSE {
            break;
        }
        if keys.same(id, new)? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// `/S` элемента; нет — `None`.
fn subtype_of(intent: &OutputIntent) -> Option<&[u8]> {
    intent.subtype.as_ref().map(Name::as_bytes)
}

fn decide(
    edit: &IntentEdit,
    intents: &[OutputIntent],
    new: Option<&NewProfile>,
    keys: &mut Keys<'_>,
) -> Result<Outcome, Error> {
    let unchanged = |action| Outcome {
        action,
        removed: 0,
        slots: None,
        existing: None,
    };
    let (spec, if_missing) = match edit {
        IntentEdit::Replace(spec) => (spec, false),
        IntentEdit::IfMissing(spec) => (spec, true),
        IntentEdit::Remove(target) => {
            let matches = |intent: &OutputIntent| {
                target
                    .as_deref()
                    .is_none_or(|target| subtype_of(intent) == Some(target))
            };
            let slots: Vec<Slot> = (0..intents.len())
                .filter(|&index| intents.get(index).is_some_and(|intent| !matches(intent)))
                .map(Slot::Old)
                .collect();
            let removed = intents.len() - slots.len();
            if removed == 0 {
                return Ok(unchanged(IntentAction::NoMatch));
            }
            return Ok(Outcome {
                action: IntentAction::Removed,
                removed,
                slots: Some(slots),
                existing: None,
            });
        }
    };
    // Элемент без `/S` тем же не считается.
    let same: Vec<usize> = (0..intents.len())
        .filter(|&index| {
            intents
                .get(index)
                .is_some_and(|intent| subtype_of(intent) == Some(&spec.subtype[..]))
        })
        .collect();
    if if_missing && !same.is_empty() {
        return Ok(unchanged(IntentAction::Kept));
    }
    let doc = keys.doc;
    if let [only] = same.as_slice()
        && let Some(intent) = intents.get(*only)
        && equal(doc, intent, spec, new, keys)?
    {
        return Ok(Outcome {
            existing: intent.profile,
            ..unchanged(IntentAction::Kept)
        });
    }
    let existing = match new {
        Some(new) => reuse(intents, new, keys)?,
        None => None,
    };
    let mut slots = Vec::with_capacity(intents.len() + 1);
    for index in 0..intents.len() {
        if same.first() == Some(&index) {
            slots.push(Slot::New);
        } else if same.binary_search(&index).is_err() {
            slots.push(Slot::Old(index));
        }
    }
    let action = if same.is_empty() {
        // Первое намерение берут gs (`-dUsePDFX3Profile`) и Mako: новый `GTS_PDFX` —
        // в начало, иной `/S` — в конец.
        if spec.subtype == b"GTS_PDFX" {
            slots.insert(0, Slot::New);
        } else {
            slots.push(Slot::New);
        }
        IntentAction::Added
    } else {
        IntentAction::Replaced
    };
    Ok(Outcome {
        action,
        removed: same.len(),
        slots: Some(slots),
        existing,
    })
}

/// Класс и поле размера нового профиля.
fn describe(facts: &mut IntentFacts, new: &NewProfile) {
    facts.class = new
        .bytes
        .get(12..16)
        .and_then(|class| <[u8; 4]>::try_from(class).ok());
    let size = new
        .bytes
        .get(0..4)
        .and_then(|size| <[u8; 4]>::try_from(size).ok())
        .map(u32::from_be_bytes);
    facts.size_mismatch =
        size.is_none_or(|size| usize::try_from(size).ok() != Some(new.bytes.len()));
}

/// Каталог — копия с новым `/OutputIntents` (прямой массив) или без ключа.
fn write_catalog(c: &mut Commit<'_, '_>, array: Vec<Object>) -> Result<(), Error> {
    let root = c
        .batch
        .store()
        .root()
        .ok_or_else(|| usage("draw.internal", "no catalog"))?;
    let Some(parsed) = c.batch.get(root)? else {
        return Err(usage("draw.internal", "no catalog"));
    };
    let Body::Object(Object::Dict(mut catalog)) = parsed.body.clone() else {
        return Err(usage("draw.internal", "catalog is not a dictionary"));
    };
    if array.is_empty() {
        catalog.remove(b"OutputIntents");
    } else {
        catalog.insert(Name::new("OutputIntents"), Object::Array(array));
    }
    c.batch.put(root, Put::Object(Object::Dict(catalog)))?;
    Ok(())
}

impl Draw {
    /// Sets, replaces or removes a catalog output intent (brief S1-45, R2).
    ///
    /// The set after the edit is the former elements in the former order (a reference stays a
    /// reference, a direct
    /// dictionary stays a value) plus the new one: `Replace` puts it in the place of the first
    /// element
    /// with the same `/S` (they are removed), and if there are none, `GTS_PDFX` goes to the start
    /// and another `/S` to the
    /// end; `IfMissing` with an existing `/S` gives `Kept`; `Remove` removes the elements with `/S`
    /// (or all), and if none is left the key is removed. The new element is a direct dictionary,
    /// the array is a new direct array of the catalog; the profile is an equal stream of the file
    /// (rule
    /// S1-33) or a new `<< /N n >>`. If nothing changes (`Kept`, `NoMatch`), the document
    /// is not touched. The version is not raised (R3).
    pub fn apply_intent_edit(
        &mut self,
        doc: &mut Document,
        edit: &IntentEdit,
    ) -> Result<Committed<IntentsEdited>, Error> {
        let spec = match edit {
            IntentEdit::Replace(spec) | IntentEdit::IfMissing(spec) => {
                check_spec(spec)?;
                Some(spec)
            }
            IntentEdit::Remove(Some(subtype)) => {
                check_name(subtype)?;
                None
            }
            IntentEdit::Remove(None) => None,
        };
        let new = match spec.and_then(|spec| spec.profile) {
            Some(id) => {
                let index = self.own_icc(id)?;
                let bytes = self.icc_bytes(index)?;
                let channels = self.icc_channels(index)?;
                let key = (bytes.len(), Sha256::digest(&bytes[..]).into());
                Some(NewProfile {
                    bytes,
                    channels,
                    key,
                })
            }
            None => None,
        };
        let intents = doc.output_intents()?.value;
        let raw = raw_items(doc)?;
        if raw.len() != intents.len() {
            return Err(usage("draw.internal", "/OutputIntents: item count"));
        }
        let had_intents = doc.catalog().get(b"OutputIntents").is_some();
        let mut keys = Keys {
            doc: &*doc,
            max: new.as_ref().map_or(0, |new| new.key.0.saturating_add(1)),
            known: BTreeMap::new(),
        };
        let outcome = decide(edit, &intents, new.as_ref(), &mut keys)?;
        let mut facts = IntentFacts {
            had_intents,
            ..IntentFacts::default()
        };
        let assigns =
            matches!(edit, IntentEdit::Replace(_)) || matches!(outcome.action, IntentAction::Added);
        if assigns && let Some(new) = &new {
            describe(&mut facts, new);
        }
        if outcome.action == IntentAction::Added && !had_intents {
            let mut need = INTENTS_VERSION;
            if let Some(new) = &new {
                let major = new.bytes.get(8).copied().unwrap_or(0);
                let minor = new.bytes.get(9).copied().unwrap_or(0) >> 4;
                need = need.max(version::of_icc(major, minor));
            }
            if doc.version() < need {
                facts.version_low = Some(need);
            }
        }
        // Профили набора после правки; `None` — новый поток.
        let mut profiles: BTreeSet<Option<ObjId>> = BTreeSet::new();
        let old = |index: usize| intents.get(index).and_then(|intent| intent.profile);
        match &outcome.slots {
            Some(slots) => {
                for slot in slots {
                    match slot {
                        Slot::Old(index) => profiles.extend(old(*index).map(Some)),
                        Slot::New if new.is_some() => {
                            profiles.insert(outcome.existing);
                        }
                        Slot::New => {}
                    }
                }
            }
            None => profiles.extend((0..intents.len()).filter_map(old).map(Some)),
        }
        facts.profiles_differ = profiles.len() >= 2;
        let Some(slots) = outcome.slots else {
            let profile = match (outcome.action, outcome.existing) {
                (IntentAction::Kept, Some(id)) => ProfileUse::Existing(id),
                _ => ProfileUse::None,
            };
            return Ok(Committed {
                value: IntentsEdited {
                    action: outcome.action,
                    removed: outcome.removed,
                    profile,
                    facts,
                },
                warnings: Vec::new(),
            });
        };
        let existing = outcome.existing;
        let committed = self.run(doc, false, |_, c| {
            let stream = match (&new, existing) {
                (None, _) => None,
                (Some(_), Some(id)) => Some(ProfileUse::Existing(id)),
                (Some(new), None) if slots.contains(&Slot::New) => {
                    let id = c.add(Put::Stream {
                        dict: dict(vec![("N", Object::Int(i64::from(new.channels)))])?,
                        data: StreamData::Plain(Bytes::from(new.bytes.clone())),
                    })?;
                    Some(ProfileUse::New(id))
                }
                (Some(_), None) => None,
            };
            let target = match stream {
                Some(ProfileUse::New(id) | ProfileUse::Existing(id)) => Some(id),
                _ => None,
            };
            let mut array = Vec::with_capacity(slots.len());
            for slot in &slots {
                array.push(match (slot, spec) {
                    (Slot::Old(index), _) => raw
                        .get(*index)
                        .cloned()
                        .ok_or_else(|| usage("draw.internal", "no item"))?,
                    (Slot::New, Some(spec)) => element(spec, target)?,
                    (Slot::New, None) => {
                        return Err(usage(
                            "draw.internal",
                            "place of the new one without an intent",
                        ));
                    }
                });
            }
            write_catalog(c, array)?;
            Ok(stream.unwrap_or(ProfileUse::None))
        })?;
        Ok(Committed {
            value: IntentsEdited {
                action: outcome.action,
                removed: outcome.removed,
                profile: committed.value,
                facts,
            },
            warnings: committed.warnings,
        })
    }
}
