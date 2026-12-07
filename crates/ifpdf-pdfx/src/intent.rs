//! Правила output intent X-4/X-4p (15930-7 §6.4.1, 6.4.2.1, прил. A.1–A.2; Т5, Т6, Т18).
use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_model::{Dict, Object};

use crate::X4p;
use crate::facts::{Facts, Got, Intent, Intents, Profile, got, text_of};
use crate::registry::{listed, registry_date};

/// `RegistryName` реестра ICC (15930-7 §6.4.2.1).
const ICC_REGISTRY: &str = "http://www.color.org";

fn at(intent: &Intent, key: &str) -> Place {
    Place {
        object: intent.object,
        key: Some(key.to_string()),
        ..Place::default()
    }
}

fn string(facts: &Facts<'_>, dict: &Dict, key: &[u8]) -> Option<String> {
    match got(facts.doc, dict.get(key)).object()? {
        Object::Str(bytes) => Some(ifpdf_info::text(bytes)),
        _ => None,
    }
}

/// URI по RFC 3986 §6.2.2–6.2.3: схема и хост — строчными, порт по умолчанию и пустой
/// снят, пустой путь — `/`. Не похоже на `схема://` — как есть.
fn normalize(uri: &str) -> String {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return uri.to_string();
    };
    let scheme = scheme.to_ascii_lowercase();
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(cut);
    let mut authority = authority.to_ascii_lowercase();
    let default = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => "",
    };
    if authority.ends_with(':') {
        authority.pop();
    } else if !default.is_empty() && authority.ends_with(default) {
        authority.truncate(authority.len() - default.len());
    }
    let tail = if tail.starts_with('/') {
        tail.to_string()
    } else {
        format!("/{tail}")
    };
    format!("{scheme}://{authority}{tail}")
}

fn icc_registry(name: &str) -> bool {
    normalize(name) == normalize(ICC_REGISTRY)
}

/// Вид URL: схема по RFC 3986 §3.1 и непустой остаток.
fn url_like(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        && !rest.is_empty()
}

/// 6.4.2.1: ровно одно намерение `/S /GTS_PDFX`.
pub(crate) fn count(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.count";
    let (n, broken) = match &facts.intents {
        Intents::Absent => (0, 0),
        Intents::Broken(reason) => {
            out.unchecked(RULE, reason.clone(), Cause::File);
            return;
        }
        Intents::List(_, broken) => (facts.gts().len(), broken.len()),
    };
    if n == 1 && broken == 0 {
        return;
    }
    if n <= 1 && broken > 0 {
        out.unchecked(
            RULE,
            format!("/OutputIntents items not read: {broken}"),
            Cause::File,
        );
        return;
    }
    out.finding(
        RULE,
        Level::Error,
        Place {
            key: Some("OutputIntents".to_string()),
            ..Place::default()
        },
        format!("intents /S /GTS_PDFX: {n}, exactly one is needed"),
    );
}

/// 6.4.2.1: `OutputConditionIdentifier` есть, текстовая строка.
pub(crate) fn identifier(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if string(facts, &intent.dict, b"OutputConditionIdentifier").is_none() {
            out.finding(
                "pdfx.oi.identifier",
                Level::Error,
                at(intent, "OutputConditionIdentifier"),
                "no OutputConditionIdentifier as a text string",
            );
        }
    }
}

/// 6.4.2.1: идентификатор `Custom` (без учёта регистра) — не писать.
pub(crate) fn custom(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if let Some(oci) = string(facts, &intent.dict, b"OutputConditionIdentifier")
            && oci.eq_ignore_ascii_case("custom")
        {
            out.finding(
                "pdfx.oi.custom",
                Level::Warning,
                at(intent, "OutputConditionIdentifier"),
                format!("OutputConditionIdentifier {oci:?}"),
            );
        }
    }
}

/// `RegistryName` намерения: нет ключа — `None`; не строка — `Some(Err)`.
fn registry_of(facts: &Facts<'_>, intent: &Intent) -> Option<Result<String, ()>> {
    let found = got(facts.doc, intent.dict.get(b"RegistryName"));
    if found.missing() {
        return None;
    }
    Some(match found.object() {
        Some(Object::Str(bytes)) => Ok(ifpdf_info::text(bytes)),
        _ => Err(()),
    })
}

/// 6.4.2.1: `RegistryName` реестра ICC — `http://www.color.org`; запись снимка с иным
/// `RegistryName` — ошибка (Т5).
pub(crate) fn registry_name(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.registry_name";
    for intent in facts.gts() {
        let problem = match registry_of(facts, intent) {
            None => continue,
            Some(Err(())) => "RegistryName is not a string".to_string(),
            Some(Ok(name)) if icc_registry(&name) => continue,
            Some(Ok(name)) => match string(facts, &intent.dict, b"OutputConditionIdentifier") {
                Some(oci) if listed(&oci) => format!(
                    "condition {oci:?} is from the ICC registry, RegistryName is {name:?}, {ICC_REGISTRY:?} is needed"
                ),
                _ => continue,
            },
        };
        out.finding(RULE, Level::Error, at(intent, "RegistryName"), problem);
    }
}

/// `pdfx.oi.registry_required` (15930-1 §6.3.2, 15930-3 §6.2.2): an identifier that is an
/// entry of the ICC registry (by the snapshot, T5) needs `RegistryName`.
pub(crate) fn registry_required(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if let Some(oci) = string(facts, &intent.dict, b"OutputConditionIdentifier")
            && listed(&oci)
            && registry_of(facts, intent).is_none()
        {
            out.finding(
                "pdfx.oi.registry_required",
                Level::Error,
                at(intent, "RegistryName"),
                format!("condition {oci:?} is an ICC registry entry, and RegistryName is missing"),
            );
        }
    }
}

/// 6.4.2.1: при `RegistryName` ICC идентификатор — имя записи реестра; нет в снимке —
/// `warning` с датой снимка (Т5).
pub(crate) fn registry_entry(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        let Some(Ok(name)) = registry_of(facts, intent) else {
            continue;
        };
        if !icc_registry(&name) {
            continue;
        }
        if let Some(oci) = string(facts, &intent.dict, b"OutputConditionIdentifier")
            && !listed(&oci)
        {
            out.finding(
                "pdfx.oi.registry_entry",
                Level::Warning,
                at(intent, "OutputConditionIdentifier"),
                format!(
                    "OutputConditionIdentifier {oci:?} is not in the ICC registry snapshot of {}",
                    registry_date()
                ),
            );
        }
    }
}

/// 6.4.2.1: `RegistryName` не ICC — следует дать URL реестра.
pub(crate) fn registry_url(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if let Some(Ok(name)) = registry_of(facts, intent)
            && !icc_registry(&name)
            && !url_like(&name)
        {
            out.finding(
                "pdfx.oi.registry_url",
                Level::Warning,
                at(intent, "RegistryName"),
                format!("RegistryName {name:?} is not a URL"),
            );
        }
    }
}

/// 6.4.2.1: `DestOutputProfile` есть, `DestOutputProfileRef` нет (X-4).
pub(crate) fn profile_embedded(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_embedded";
    if crate::old(facts.part) {
        profile_embedded_old(facts, out);
        return;
    }
    for intent in facts.gts() {
        let embedded = got(facts.doc, intent.dict.get(b"DestOutputProfile"));
        match &embedded {
            Got::Missing => out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfile"),
                "no DestOutputProfile",
            ),
            Got::Broken(reason) => out.unchecked(RULE, reason.clone(), Cause::File),
            _ if embedded.stream().is_none() => out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfile"),
                "DestOutputProfile is not a stream",
            ),
            _ => {}
        }
        if !got(facts.doc, intent.dict.get(b"DestOutputProfileRef")).missing() {
            out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfileRef"),
                "DestOutputProfileRef in X-4",
            );
        }
    }
}

/// `pdfx.oi.profile_atob1` (15930-1 §6.3.2): the profile of the output intent has an
/// `A2B1` tag (ICC.1:2010 §9.2.2). A missing profile is `pdfx.oi.profile_embedded`.
pub(crate) fn profile_atob1(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_atob1";
    for intent in facts.gts() {
        let found = got(facts.doc, intent.dict.get(b"DestOutputProfile"));
        let Some(stream) = found.stream() else {
            continue;
        };
        let tags = facts.bytes(stream).and_then(|bytes| tag_signatures(&bytes));
        match tags {
            Err(reason) => out.unchecked(
                RULE,
                format!("output intent profile: {reason}"),
                Cause::File,
            ),
            Ok(tags) if tags.iter().any(|tag| tag == b"A2B1") => {}
            Ok(_) => out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfile"),
                "the output intent profile has no A2B1 tag",
            ),
        }
    }
}

/// Tag signatures of an ICC profile: the tag count at byte 128, then 12-byte entries whose
/// first 4 bytes are the signature (ICC.1:2010 §7.3, table 24).
fn tag_signatures(bytes: &[u8]) -> Result<Vec<[u8; 4]>, String> {
    let count = bytes
        .get(128..132)
        .and_then(|count| <[u8; 4]>::try_from(count).ok())
        .map(u32::from_be_bytes)
        .ok_or("shorter than its tag count (byte 128)")?;
    let end = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(12))
        .and_then(|size| size.checked_add(132))
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| format!("tag table of {count} entries beyond the profile"))?;
    Ok(bytes
        .get(132..end)
        .unwrap_or_default()
        .as_chunks::<12>()
        .0
        .iter()
        .map(|entry| {
            let [a, b, c, d, ..] = *entry;
            [a, b, c, d]
        })
        .collect())
}

/// `pdfx.oi.profile_embedded` of the old parts (brief П3в–П6, D1; T21). A present profile
/// must be a stream. Without one:
/// - X-1:2001, X-1a:2001 (15930-1 §6.3.2), X-3:2002 (15930-3 §6.2.2): the profile is
///   required for a condition outside the ICC registry; "outside" is by the registry
///   snapshot (T5), which may lag, so a `warning`. The X-3:2002 exemption "all colour in the
///   condition's model" is not read (`requirements.md`: partial);
/// - X-1a:2003, X-3:2003 (15930-4 and 15930-6 §6.2.2): required without `RegistryName`
///   `http://www.color.org`, an `error`. In X-3:2003 it is required also when printing
///   elements use colorimetric spaces; this rule reads no content stream (a `Document`
///   rule), so with the ICC `RegistryName` it gives `unchecked` `Engine`.
fn profile_embedded_old(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_embedded";
    let part = facts.part;
    for intent in facts.gts() {
        let embedded = got(facts.doc, intent.dict.get(b"DestOutputProfile"));
        match &embedded {
            Got::Missing => {}
            Got::Broken(reason) => {
                out.unchecked(RULE, reason.clone(), Cause::File);
                continue;
            }
            _ if embedded.stream().is_none() => {
                out.finding(
                    RULE,
                    Level::Error,
                    at(intent, "DestOutputProfile"),
                    "DestOutputProfile is not a stream",
                );
                continue;
            }
            _ => continue,
        }
        if *part == crate::X1a2003 || *part == crate::X3_2003 {
            match registry_of(facts, intent) {
                Some(Ok(name)) if icc_registry(&name) => {
                    if *part == crate::X3_2003 {
                        out.unchecked(
                            RULE,
                            "no DestOutputProfile: colorimetric spaces of printing elements \
                             (15930-6 §6.2.2) are not read by this rule",
                            Cause::Engine,
                        );
                    }
                }
                _ => out.finding(
                    RULE,
                    Level::Error,
                    at(intent, "DestOutputProfile"),
                    format!("no DestOutputProfile, and RegistryName is not {ICC_REGISTRY:?}"),
                ),
            }
            continue;
        }
        let oci = string(facts, &intent.dict, b"OutputConditionIdentifier");
        if !oci.as_deref().is_some_and(listed) {
            out.finding(
                RULE,
                Level::Warning,
                at(intent, "DestOutputProfile"),
                format!(
                    "no DestOutputProfile, and OutputConditionIdentifier {} is not in the ICC \
                     registry snapshot of {}",
                    oci.map_or("(none)".to_string(), |oci| format!("{oci:?}")),
                    registry_date()
                ),
            );
        }
    }
}

/// Заголовок профиля по намерениям `GTS_PDFX` для правила: X-4p — `unchecked` «набор»
/// (Т18); нет профиля — пропуск (`pdfx.oi.profile_embedded`); нечитаем — `unchecked`.
fn headers(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) -> Vec<(Place, Vec<u8>)> {
    if *facts.part == X4p {
        out.unchecked(
            rule,
            "set: the X-4p profile is an external file, the engine does not open it (T18)",
            Cause::File,
        );
        return Vec::new();
    }
    let mut list = Vec::new();
    for intent in facts.gts() {
        match facts.profile(intent) {
            Profile::Missing => {}
            Profile::Broken(reason) => out.unchecked(rule, reason, Cause::File),
            Profile::Header(bytes) => list.push((at(intent, "DestOutputProfile"), bytes)),
        }
    }
    list
}

/// 6.4.2.1: класс профиля — `prtr` (ICC.1:2022 §7.2.5: байты 12–15).
pub(crate) fn profile_class(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_class";
    for (place, bytes) in headers(facts, out, RULE) {
        let class = bytes.get(12..16);
        if class != Some(b"prtr".as_slice()) {
            out.finding(
                RULE,
                Level::Error,
                place,
                format!(
                    "profile class {:?}, prtr is needed",
                    class.map(String::from_utf8_lossy)
                ),
            );
        }
    }
}

/// 6.4.2.1, NOTE 5: версия профиля 2.x или 4.0–4.2 (Т6 а; ICC.1:2022 §7.2.4: байт 8 —
/// старшая, старшая тетрада байта 9 — минорная). The old parts name ICC.1:1998-09: any
/// 2.x, and 4.x is an error (T6 a).
pub(crate) fn profile_version(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_version";
    let old = crate::old(facts.part);
    for (place, bytes) in headers(facts, out, RULE) {
        let version = bytes
            .get(8)
            .zip(bytes.get(9))
            .map(|(&major, &minor)| (major, minor >> 4));
        let ok = matches!(version, Some((2, _))) || (!old && matches!(version, Some((4, 0..=2))));
        if !ok {
            out.finding(
                RULE,
                Level::Error,
                place,
                match version {
                    Some((major, minor)) if old => {
                        format!("profile version {major}.{minor}: the part needs 2.x (T6 a)")
                    }
                    Some((major, minor)) => {
                        format!("profile version {major}.{minor}: 2.x or 4.0–4.2 is needed")
                    }
                    None => "profile header is shorter than 10 bytes".to_string(),
                },
            );
        }
    }
}

/// 6.4.1: условие — 1, 3 или 4 канала: пространство профиля `GRAY`, `RGB `, `CMYK`
/// (ICC.1:2022 §7.2.6: байты 16–19). X-1a (15930-1 §6.3.2, 15930-4 §6.2.2): the data are
/// CMYK, grey and spots, so the condition is `CMYK` (T21).
pub(crate) fn channels(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.channels";
    let old = crate::old(facts.part);
    for (place, bytes) in headers(facts, out, RULE) {
        let space = bytes.get(16..20);
        if old && space != Some(b"CMYK".as_slice()) {
            out.finding(
                RULE,
                Level::Error,
                place,
                format!(
                    "profile colour space {:?}: the part needs CMYK (T21)",
                    space.map(String::from_utf8_lossy)
                ),
            );
        } else if !old && !matches!(space, Some(b"GRAY" | b"RGB " | b"CMYK")) {
            out.finding(
                RULE,
                Level::Error,
                place,
                format!(
                    "profile space {:?}: GRAY, RGB or CMYK is needed",
                    space.map(String::from_utf8_lossy)
                ),
            );
        }
    }
}

/// 6.4.2.1: `OutputCondition` следует давать. X-1 and X-1a:2001 (15930-1 §6.3.2): only when
/// the identifier is not a registry entry (by the snapshot, T5).
pub(crate) fn condition(facts: &Facts<'_>, out: &mut Collector) {
    let x1 = *facts.part == crate::X1_2001 || *facts.part == crate::X1a2001;
    for intent in facts.gts() {
        if x1
            && string(facts, &intent.dict, b"OutputConditionIdentifier")
                .is_some_and(|oci| listed(&oci))
        {
            continue;
        }
        if got(facts.doc, intent.dict.get(b"OutputCondition")).missing() {
            out.finding(
                "pdfx.oi.condition",
                Level::Warning,
                at(intent, "OutputCondition"),
                "no OutputCondition",
            );
        }
    }
}

/// 6.4.2.1 NOTE 7, PDF Reference 1.6 табл. 10.50: идентификатора нет в снимке реестра и
/// нет `Info` — `warning` с датой снимка (Т5).
pub(crate) fn info(facts: &Facts<'_>, out: &mut Collector) {
    // X-3:2002 (15930-3 §6.2.2): `Info` should be present whatever the identifier.
    if *facts.part == crate::X3_2002 {
        for intent in facts.gts() {
            if got(facts.doc, intent.dict.get(b"Info")).missing() {
                out.finding(
                    "pdfx.oi.info",
                    Level::Warning,
                    at(intent, "Info"),
                    "no Info in the output intent",
                );
            }
        }
        return;
    }
    for intent in facts.gts() {
        let Some(oci) = string(facts, &intent.dict, b"OutputConditionIdentifier") else {
            continue;
        };
        if !listed(&oci) && got(facts.doc, intent.dict.get(b"Info")).missing() {
            out.finding(
                "pdfx.oi.info",
                Level::Warning,
                at(intent, "Info"),
                format!(
                    "OutputConditionIdentifier {oci:?} is not in the ICC registry snapshot of {}, and there is no Info",
                    registry_date()
                ),
            );
        }
    }
}

/// A.1: набор «файл + внешний профиль» — внешний профиль не проверяется (Т18).
pub(crate) fn x4p_set(_facts: &Facts<'_>, out: &mut Collector) {
    out.unchecked(
        "pdfx.x4p.set",
        "set: the engine does not open an external profile by URLs (T18)",
        Cause::File,
    );
}

/// A.2: `DestOutputProfileRef` со всеми ключами, без `ColorantTable`; `DestOutputProfile`
/// нет.
pub(crate) fn x4p_profile_ref(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.x4p.profile_ref";
    for intent in facts.gts() {
        let mut problems = Vec::new();
        if !got(facts.doc, intent.dict.get(b"DestOutputProfile")).missing() {
            problems.push("DestOutputProfile in X-4p".to_string());
        }
        let reference = got(facts.doc, intent.dict.get(b"DestOutputProfileRef"));
        match (&reference, reference.dict()) {
            (Got::Broken(reason), _) => {
                out.unchecked(RULE, reason.clone(), Cause::File);
                continue;
            }
            (Got::Missing, _) => problems.push("no DestOutputProfileRef".to_string()),
            (_, None) => problems.push("DestOutputProfileRef is not a dictionary".to_string()),
            (_, Some(dict)) => profile_ref(facts, dict, &mut problems),
        }
        for problem in problems {
            out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfileRef"),
                problem,
            );
        }
    }
}

fn profile_ref(facts: &Facts<'_>, dict: &Dict, problems: &mut Vec<String>) {
    if string(facts, dict, b"ProfileName").is_none() {
        problems.push("ProfileName is not a text string".to_string());
    }
    let raw = |key: &[u8]| match got(facts.doc, dict.get(key)).object() {
        Some(Object::Str(bytes)) => Some(bytes.clone()),
        _ => None,
    };
    if raw(b"CheckSum").is_none_or(|sum| sum.len() != 16) {
        problems.push("CheckSum is not a string of 16 bytes".to_string());
    }
    match raw(b"ProfileCS") {
        Some(cs) if matches!(cs.as_slice(), b"GRAY" | b"CMYK" | b"RGB ") => {}
        _ => problems.push("ProfileCS is not GRAY, CMYK or 'RGB '".to_string()),
    }
    if raw(b"ICCVersion").is_none() {
        problems.push("ICCVersion is not a string".to_string());
    }
    if !got(facts.doc, dict.get(b"ColorantTable")).missing() {
        problems.push("ColorantTable in X-4p".to_string());
    }
    let urls = got(facts.doc, dict.get(b"URLs"));
    let items = match urls.object() {
        Some(Object::Array(items)) if !items.is_empty() => items.clone(),
        _ => {
            problems.push("URLs is not a non-empty array".to_string());
            return;
        }
    };
    for (index, item) in items.iter().enumerate() {
        let spec = got(facts.doc, Some(item));
        let Some(spec) = spec.dict() else {
            problems.push(format!(
                "URLs[{index}] is not a file specification dictionary"
            ));
            continue;
        };
        if spec.get(b"FS").and_then(Object::as_name) != Some(b"URL".as_slice()) {
            problems.push(format!(
                "URLs[{index}] is not a URL specification (/FS /URL)"
            ));
        }
        if text_of(spec.get(b"F")).is_none() {
            problems.push(format!("URLs[{index}] has no /F"));
        }
        for key in ["EF", "DOS", "Mac", "Unix"] {
            if spec.contains_key(key.as_bytes()) {
                problems.push(format!("URLs[{index}] has the key /{key}"));
            }
        }
    }
}
