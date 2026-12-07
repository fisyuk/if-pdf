//! Словарные правила П1 по достижимому от каталога и трейлера (бриф S1-60, Т3):
//! фильтры (6.1.7.2; ч.1 — 6.1.10), имена UTF-8 (6.1.8), `/Perms` (6.1.12), боксы
//! (6.1.13-11), output intent (6.2.3; ч.1 — 6.2.2), аннотации (6.3; ч.1 — 6.5), формы и
//! подпись (6.4; ч.1 — 6.6, 6.9), действия (6.5; ч.1 — 6.6; Т21, Т23), слои (6.9; ч.1 —
//! 6.1.13-1), `AlternatePresentations` (6.10), `Requirements` (6.11).
//!
//! Чтение значений — через [`Ctx::read`], [`Ctx::value`] и [`Ctx::numbers`]: ссылка
//! снимается, объект за ссылкой не копируется. Полный проход значения за ссылкой (массив,
//! общий для многих владельцев) оплачивается из общего бюджета — [`Ctx::charge`].
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Cause;
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object};

use super::{Ctx, Found, Got, Intent, Spec, at, at_key};

/// Потолок шагов обходов деревьев (поля, закладки, действия).
const STEPS: usize = 1_000_000;

/// Предел длины имени и строки в тексте находки, байт.
const TEXT: usize = 256;

fn text(bytes: &[u8]) -> String {
    let cut = bytes.get(..TEXT).unwrap_or(bytes);
    let mut text = String::from_utf8_lossy(cut).into_owned();
    if cut.len() < bytes.len() {
        text.push('…');
    }
    text
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Действия к проверке: значение и владелец.
type Actions = Vec<(Object, Option<ObjId>)>;

pub(super) fn run(cx: &mut Ctx<'_>) {
    let catalog = cx.doc.catalog().clone();
    let root = cx
        .doc
        .store()
        .file()
        .and_then(|file| file.trailer().get(b"Root"))
        .and_then(Object::as_ref_id);
    let mut actions: Actions = Vec::new();
    catalog_rules(cx, &catalog, root, &mut actions);
    let output = intents(cx, &catalog);
    let signatures = forms(cx, &catalog, &mut actions);
    if cx.number > 1
        && let Some(perms) = catalog.get(b"Perms")
    {
        permissions(cx, perms, root, &signatures);
    }
    pages(cx, output, &mut actions);
    outlines(cx, &catalog, &mut actions);
    run_actions(cx, actions);
    reachable(cx);
}

/// Каталог: `/AA`, `/NeedsRendering`, `/Requirements`, `/AlternatePresentations`,
/// `/OCProperties`, `/Perms`, `/OpenAction`.
fn catalog_rules(cx: &mut Ctx<'_>, catalog: &Dict, root: Option<ObjId>, actions: &mut Actions) {
    let one = cx.number == 1;
    if let Some(aa) = catalog.get(b"AA") {
        cx.fail(
            if one { "6.6.2-3" } else { "6.5.2-1" },
            at_key(root, "AA"),
            "/AA in the catalog",
        );
        additional(cx, aa, root, actions);
    }
    if let Some(open) = catalog.get(b"OpenAction") {
        actions.push((open.clone(), root));
    }
    if one {
        if catalog.contains_key(b"OCProperties") {
            cx.fail(
                "6.1.13-1",
                at_key(root, "OCProperties"),
                "/OCProperties in the catalog",
            );
        }
        return;
    }
    if catalog.contains_key(b"NeedsRendering") {
        cx.fail(
            "6.4.2-2",
            at_key(root, "NeedsRendering"),
            "/NeedsRendering in the catalog",
        );
    }
    if catalog.contains_key(b"Requirements") {
        cx.fail(
            "6.11-1",
            at_key(root, "Requirements"),
            "/Requirements in the catalog",
        );
    }
    if let Some(names) = catalog.get(b"Names")
        && let Some(names) = cx.read(names, &["6.10-1"])
        && names
            .any_dict()
            .is_some_and(|dict| dict.contains_key(b"AlternatePresentations"))
    {
        cx.fail(
            "6.10-1",
            at_key(root, "AlternatePresentations"),
            "/AlternatePresentations in /Names",
        );
    }
    if let Some(ocp) = catalog.get(b"OCProperties") {
        layers(cx, ocp);
    }
}

/// Значения словаря `/AA` — действия. Битый словарь — правила действий «не проверено».
fn additional(cx: &mut Ctx<'_>, aa: &Object, owner: Option<ObjId>, actions: &mut Actions) {
    let rules = action_rules(cx.number == 1);
    let Some(got) = cx.read(aa, &rules) else {
        return;
    };
    let Some(dict) = got.dict() else {
        return;
    };
    if !cx.charge(&got, &rules, "/AA") {
        return;
    }
    for (_, value) in dict.iter() {
        actions.push((value.clone(), owner));
    }
}

/// Слои ч.2/3: `/Name` у каждой конфигурации, без повторов; `/Order` содержит все OCG;
/// нет `/AS`. Конфигурация с одним ObjId читается один раз, итог сравнения с `/Order` по
/// ссылке запоминается по ObjId массива; все шаги — из общего бюджета, кончился — 6.9-x
/// «не проверено».
fn layers(cx: &mut Ctx<'_>, ocp: &Object) {
    const RULES: [&str; 4] = ["6.9-1", "6.9-2", "6.9-3", "6.9-4"];
    let Some(ocp) = cx.read(ocp, &RULES) else {
        return;
    };
    let Some(ocp) = ocp.dict() else {
        return;
    };
    // OCG файла — раз на вызов. Ссылка `/OCGs` на отсутствующий объект или на `null` — не
    // OCG (ISO 32000-1, 7.3.10): в `/Order` её не ждём.
    let mut ocgs: Groups = BTreeMap::new();
    let list = cx.value(ocp, b"OCGs", &RULES);
    for item in list.as_ref().and_then(Got::array).unwrap_or_default() {
        if !cx.spend(1) {
            cx.exhausted(&RULES, "/OCGs");
            return;
        }
        if let Some(id) = item.as_ref_id()
            && !is_null(cx, id)
        {
            ocgs.insert(id, ocg_name(cx, id));
        }
    }
    let configs_list = cx.value(ocp, b"Configs", &RULES);
    let mut entries: Vec<&Object> = ocp.get(b"D").into_iter().collect();
    if let Some(items) = configs_list.as_ref().and_then(Got::array) {
        entries.extend(items);
    }
    // Словари конфигураций — по одному на ObjId; вхождение — номер словаря и «первое ли».
    let mut slots: BTreeMap<ObjId, Option<usize>> = BTreeMap::new();
    let mut dicts: Vec<Got<'_>> = Vec::new();
    let mut configs: Vec<(Option<ObjId>, usize, bool)> = Vec::new();
    for entry in entries {
        if !cx.spend(1) {
            cx.exhausted(&RULES, "layer configurations");
            return;
        }
        let id = entry.as_ref_id();
        let (slot, first) = match id.and_then(|id| slots.get(&id).copied()) {
            Some(slot) => (slot, false),
            None => {
                let slot = cx
                    .read(entry, &RULES)
                    .filter(|got| got.dict().is_some())
                    .map(|got| {
                        dicts.push(got);
                        dicts.len() - 1
                    });
                if let Some(id) = id {
                    slots.insert(id, slot);
                }
                (slot, true)
            }
        };
        if let Some(slot) = slot {
            configs.push((id, slot, first));
        }
    }
    // `/Name` — со снятой ссылкой, раз на словарь; имена — по всем вхождениям (повтор одной
    // конфигурации — повтор имени), сравнение строк — раз на словарь.
    let mut names: Vec<Option<Got<'_>>> = Vec::with_capacity(dicts.len());
    for got in &dicts {
        let name = match got.dict() {
            Some(dict) => cx
                .value(dict, b"Name", &RULES)
                .filter(|name| name.string().is_some()),
            None => None,
        };
        if let Some(name) = &name
            && !cx.charge(name, &RULES, "layer configuration names")
        {
            return;
        }
        names.push(name);
    }
    let mut uses = vec![0usize; dicts.len()];
    for (_, slot, _) in &configs {
        if let Some(count) = uses.get_mut(*slot) {
            *count += 1;
        }
    }
    let name_of = |slot: usize| -> Option<&[u8]> {
        names
            .get(slot)
            .and_then(Option::as_ref)
            .and_then(Got::string)
    };
    let mut counts: BTreeMap<&[u8], usize> = BTreeMap::new();
    for (slot, count) in uses.iter().enumerate() {
        if let Some(name) = name_of(slot) {
            *counts.entry(name).or_default() += count;
        }
    }
    let repeated: Vec<bool> = (0..dicts.len())
        .map(|slot| {
            name_of(slot).is_some_and(|name| counts.get(name).is_some_and(|count| *count > 1))
        })
        .collect();
    // Итог сравнения `/OCGs` с `/Order` по ссылке: текст находки 6.9-3 или её нет.
    let mut orders: BTreeMap<ObjId, Option<String>> = BTreeMap::new();
    // Бюджет кончился на `/Order`: 6.9-3 уже «не проверено», сравнение `/Order` у прочих
    // конфигураций пропускается, а 6.9-1, -2, -4 бюджета не тратят и идут до конца.
    let mut order_out = false;
    for (id, slot, first) in &configs {
        let Some(config) = dicts.get(*slot).and_then(Got::dict) else {
            continue;
        };
        match name_of(*slot) {
            Some(name) if !name.is_empty() => {
                if repeated.get(*slot) == Some(&true) {
                    cx.fail(
                        "6.9-2",
                        at_key(*id, "Name"),
                        format!("repeated name '{}'", text(name)),
                    );
                }
            }
            _ => cx.fail(
                "6.9-1",
                at_key(*id, "Name"),
                "layer configuration has no /Name",
            ),
        }
        if !first {
            continue;
        }
        if config.contains_key(b"AS") {
            cx.fail("6.9-4", at_key(*id, "AS"), "/AS in the layer configuration");
        }
        if order_out {
            continue;
        }
        let Some(order) = config.get(b"Order") else {
            continue;
        };
        let known = order
            .as_ref_id()
            .and_then(|order_id| orders.get(&order_id).cloned());
        let gap = match known {
            Some(gap) => gap,
            None => {
                let Some(gap) = order_gap(cx, order, &ocgs) else {
                    order_out = true;
                    continue;
                };
                if let Some(order_id) = order.as_ref_id() {
                    orders.insert(order_id, gap.clone());
                }
                gap
            }
        };
        if let Some(gap) = gap {
            cx.fail("6.9-3", at_key(*id, "Order"), gap);
        }
    }
}

/// OCG из `/OCGs` и их имена ([`ocg_name`]).
type Groups = BTreeMap<ObjId, Option<Vec<u8>>>;

/// Сравнение `/OCGs` с `/Order`: текст находки 6.9-3, если в `/Order` есть не все OCG.
/// Цена сравнения — число OCG и членов `/Order` — из общего бюджета; кончился — `None` и
/// 6.9-3 «не проверено».
fn order_gap(cx: &mut Ctx<'_>, order: &Object, ocgs: &Groups) -> Option<Option<String>> {
    let listed = order_members(cx, order)?;
    if !cx.spend((ocgs.len() + listed.len()) as u64) {
        cx.exhausted(&["6.9-3"], "/Order");
        return None;
    }
    let missing: Vec<&Option<Vec<u8>>> = ocgs
        .iter()
        .filter(|(ocg, _)| !listed.contains(ocg))
        .map(|(_, name)| name)
        .collect();
    if missing.is_empty() {
        return Some(None);
    }
    // Для разбора: сколько пропущенных одноимённы OCG из `/Order` и сколько — не словари
    // OCG.
    let names: BTreeSet<Vec<u8>> = listed
        .iter()
        .filter_map(|member| match ocgs.get(member) {
            Some(name) => name.clone(),
            None => ocg_name(cx, *member),
        })
        .collect();
    let same = missing
        .iter()
        .filter(|name| name.as_ref().is_some_and(|name| names.contains(name)))
        .count();
    let alien = missing.iter().filter(|name| name.is_none()).count();
    // Толкование ISO 19005-2, 6.9 (бриф, Т29): «все OCG» — по объектам; veraPDF сравнивает
    // по `/Name` и одноимённый пропущенный OCG нарушением не считает.
    let note = if same == missing.len() {
        "; veraPDF 1.30.4 does not count it as a violation (compares by /Name)"
    } else {
        ""
    };
    Some(Some(format!(
        "{} OCG not in /Order: with the same name as an OCG from /Order {same}, not OCG with /Name {alien}{note}",
        missing.len()
    )))
}

/// Объекта `id` нет в файле, или это `null`. Битый объект — не `null`.
fn is_null(cx: &Ctx<'_>, id: ObjId) -> bool {
    match cx.doc.get(id) {
        Ok(None) => true,
        Ok(Some(parsed)) => matches!(&parsed.body, Body::Object(Object::Null)),
        Err(_) => false,
    }
}

/// `/Name` словаря OCG; не словарь `/Type /OCG` со строкой `/Name` — `None`.
fn ocg_name(cx: &Ctx<'_>, id: ObjId) -> Option<Vec<u8>> {
    let Ok(Some(parsed)) = cx.doc.get(id) else {
        return None;
    };
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        return None;
    };
    if !matches!(dict.get(b"Type"), Some(Object::Name(name)) if name.as_bytes() == b"OCG") {
        return None;
    }
    match dict.get(b"Name") {
        Some(Object::Str(name)) => Some(name.get(..TEXT).unwrap_or(name).to_vec()),
        _ => None,
    }
}

/// Ссылки на OCG в `/Order` (вложенные массивы); бюджет кончился — `None` и 6.9-3
/// «не проверено».
fn order_members(cx: &mut Ctx<'_>, order: &Object) -> Option<BTreeSet<ObjId>> {
    let mut members = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![order.clone()];
    while let Some(item) = stack.pop() {
        if !cx.spend(1) {
            cx.exhausted(&["6.9-3"], "/Order");
            return None;
        }
        match item {
            Object::Array(items) => stack.extend(items),
            Object::Ref(id) => {
                if !seen.insert(id) {
                    continue;
                }
                match cx.load(id, &["6.9-3"]) {
                    Some(got) if got.array().is_some() => {
                        stack.extend(got.array().unwrap_or_default().iter().cloned());
                    }
                    _ => {
                        members.insert(id);
                    }
                }
            }
            _ => {}
        }
    }
    Some(members)
}

/// `/Perms`: только `UR3` и `DocMDP` (6.1.12-1); при `DocMDP` в ссылках подписи нет
/// `Digest*` (6.1.12-2): подписи `/Perms` и полей подписи.
fn permissions(cx: &mut Ctx<'_>, perms: &Object, root: Option<ObjId>, fields: &Signatures) {
    let Some(perms) = cx.read(perms, &["6.1.12-1", "6.1.12-2"]) else {
        return;
    };
    let Some(perms) = perms.dict() else {
        return;
    };
    for (key, _) in perms.iter() {
        if key.as_bytes() != b"UR3" && key.as_bytes() != b"DocMDP" {
            cx.fail(
                "6.1.12-1",
                at_key(root, &text(key.as_bytes())),
                "key /Perms outside UR3, DocMDP",
            );
        }
    }
    let Some(docmdp) = perms.get(b"DocMDP") else {
        return;
    };
    let mut extra: Signatures = Vec::new();
    for signature in [Some(docmdp), perms.get(b"UR3")].into_iter().flatten() {
        let owner = signature.as_ref_id();
        if owner.is_some() && fields.iter().chain(&extra).any(|(id, _)| *id == owner) {
            continue;
        }
        if let Some(got) = cx.read(signature, &["6.1.12-2"])
            && let Some(dict) = got.dict()
        {
            extra.push((owner, dict.clone()));
        }
    }
    for (owner, signature) in fields.iter().chain(&extra) {
        let Some(references) = cx.value(signature, b"Reference", &["6.1.12-2"]) else {
            continue;
        };
        let Some(items) = references.array() else {
            continue;
        };
        if !cx.charge(&references, &["6.1.12-2"], "/Reference of the signature") {
            return;
        }
        for reference in items {
            let Some(reference) = cx.read(reference, &["6.1.12-2"]) else {
                continue;
            };
            let Some(reference) = reference.dict() else {
                continue;
            };
            for key in [&b"DigestLocation"[..], b"DigestMethod", b"DigestValue"] {
                if reference.contains_key(key) {
                    cx.fail(
                        "6.1.12-2",
                        at_key(*owner, &text(key)),
                        "Digest* in the signature reference with DocMDP",
                    );
                }
            }
        }
    }
}

/// Output intents: профиль GTS_PDFA1 (класс, пространство, версия), один косвенный поток
/// профиля у всех намерений, нет `DestOutputProfileRef` у GTS_PDFX. Итог — пространство
/// профиля GTS_PDFA1 (для ч.1, 6.5.3-3); намерение для правил цвета (Т62) — в `cx.intent`.
pub(super) fn intents(cx: &mut Ctx<'_>, catalog: &Dict) -> Option<[u8; 4]> {
    let mut unreadable = None;
    let output = intents_of(cx, catalog, &mut unreadable);
    cx.intent = Some(match (output, unreadable) {
        (Some(space), _) => Intent::Model(space),
        (None, Some((reason, cause))) => Intent::Unreadable(reason, cause),
        (None, None) => Intent::Absent,
    });
    output
}

/// [`intents`]; `unreadable` — профиль GTS_PDFA1, чьё пространство не прочитано.
fn intents_of(
    cx: &mut Ctx<'_>,
    catalog: &Dict,
    unreadable: &mut Option<(String, Cause)>,
) -> Option<[u8; 4]> {
    let one = cx.number == 1;
    let (header_rule, same_rule) = if one {
        ("6.2.2-1", "6.2.2-2")
    } else {
        ("6.2.3-1", "6.2.3-2")
    };
    let rules = [header_rule, same_rule, "6.2.3-3"];
    let list = cx.value(catalog, b"OutputIntents", &rules)?;
    let items = list.array()?;
    // Бюджет распаковки — общий бюджет проверки (`Ctx::work`); заголовок — раз на ObjId
    // профиля.
    let mut headers: BTreeSet<Option<ObjId>> = BTreeSet::new();
    let mut profiles = BTreeSet::new();
    // Profiles whose `/N` is judged (part 1, T130): once each.
    let mut channels = BTreeSet::new();
    let mut output = None;
    for item in items {
        if !cx.spend(1) {
            cx.exhausted(&rules, "output intents");
            unreadable.get_or_insert((
                "output intents: over the step cap".to_owned(),
                Cause::Engine,
            ));
            return output;
        }
        let owner = item.as_ref_id();
        let Some(intent) = cx.read(item, &rules) else {
            continue;
        };
        let Some(intent) = intent.dict() else {
            continue;
        };
        let subtype = cx.value(intent, b"S", &rules);
        let subtype = subtype.as_ref().and_then(Got::name);
        if !one && subtype == Some(b"GTS_PDFX") && intent.contains_key(b"DestOutputProfileRef") {
            cx.fail(
                "6.2.3-3",
                at_key(owner, "DestOutputProfileRef"),
                "DestOutputProfileRef in GTS_PDFX",
            );
        }
        let Some(profile) = intent.get(b"DestOutputProfile") else {
            continue;
        };
        profiles.insert(profile.as_ref_id());
        if subtype != Some(b"GTS_PDFA1") {
            // Part 1: `/N` of every intent profile (T130).
            if one && channels.insert(profile.as_ref_id()) {
                let stream = cx
                    .read(profile, &["6.2.3.2-2"])
                    .is_some_and(|got| got.stream().is_some());
                if stream && let Some(header) = icc_header(cx, profile, "6.2.3.2-2") {
                    intent_channels(cx, profile, &header);
                }
            }
            continue;
        }
        let key = profile.as_ref_id();
        if key.is_some() && !headers.insert(key) {
            continue;
        }
        let Some(header) = icc_header(cx, profile, header_rule) else {
            unreadable.get_or_insert((
                "PDF/A OutputIntent profile cannot be read".to_owned(),
                Cause::File,
            ));
            continue;
        };
        let class = header.get(12..16).unwrap_or_default();
        let space = header.get(16..20).unwrap_or_default();
        let major = header.get(8).copied().unwrap_or(0);
        let limit = if one { 3 } else { 5 };
        if !matches!(class, b"prtr" | b"mntr")
            || !matches!(space, b"RGB " | b"CMYK" | b"GRAY")
            || major >= limit
        {
            cx.fail(
                header_rule,
                at_key(profile.as_ref_id(), "DestOutputProfile"),
                format!(
                    "output intent profile: class '{}', colour space '{}', version {major}",
                    text(class),
                    text(space)
                ),
            );
        }
        if one && channels.insert(profile.as_ref_id()) {
            intent_channels(cx, profile, &header);
        }
        if output.is_none() {
            match <[u8; 4]>::try_from(space) {
                Ok(space) => output = Some(space),
                Err(_) => {
                    unreadable.get_or_insert((
                        "PDF/A OutputIntent profile shorter than 20 bytes".to_owned(),
                        Cause::File,
                    ));
                }
            }
        }
    }
    if profiles.len() > 1 {
        cx.fail(
            same_rule,
            at_key(None, "OutputIntents"),
            "the output intents have different profile streams",
        );
    }
    output
}

/// Part 1: `/N` of an intent's profile stream against the channels of its header
/// (6.2.3.2-2; T130). `DestOutputProfile` is an ICC profile stream (ISO 32000-1, 14.11.5,
/// Table 365), whose `/N` shall match the profile (8.6.5.5, Table 66); judged for every
/// intent, whatever its `/S`.
fn intent_channels(cx: &mut Ctx<'_>, profile: &Object, header: &[u8]) {
    const RULE: &str = "6.2.3.2-2";
    let Some(got) = cx.read(profile, &[RULE]) else {
        return;
    };
    let Some(stream) = got.stream() else {
        return;
    };
    let n = cx.value(&stream.dict, b"N", &[RULE]).and_then(|n| n.int());
    let channels = header.get(16..20).and_then(super::color::channels);
    if n.is_none() || n != channels {
        cx.fail(
            RULE,
            at_key(profile.as_ref_id(), "N"),
            format!(
                "/N {} of the output intent profile, {} channels in its header",
                n.map_or_else(|| "absent".to_owned(), |n| n.to_string()),
                channels.map_or_else(|| "unknown".to_owned(), |c| c.to_string())
            ),
        );
    }
}

/// Первые 128 байт профиля ICC: без фильтра — байты файла; с фильтром — распаковка из
/// общего бюджета проверки, `pdf.limit` при уже набранных 128 байтах — успех.
fn icc_header(cx: &mut Ctx<'_>, profile: &Object, rule: &str) -> Option<Vec<u8>> {
    let got = cx.read(profile, &[rule]);
    let Some(stream) = got.as_ref().and_then(Got::stream) else {
        cx.fail(
            rule,
            at_key(profile.as_ref_id(), "DestOutputProfile"),
            "profile is not a stream",
        );
        return None;
    };
    const HEADER: usize = 128;
    if !stream.dict.contains_key(b"Filter") {
        // Без фильтра — байты файла: распаковки нет, бюджет не тратится.
        let range = stream.data.range();
        let end = range.end.min(range.start.saturating_add(HEADER));
        let raw: &[u8] = stream.data.bytes();
        return Some(raw.get(range.start..end).unwrap_or_default().to_vec());
    }
    let mut header = Vec::new();
    // Бюджет вызова — остаток общего: распаковка `ifpdf-cos` может отказать раньше, чем
    // отдаст первые байты, если выход больше бюджета вызова (замер: поток 132 байта при
    // бюджете 128 — `pdf.limit` без байтов), поэтому меньше остатка его не задаём.
    let budget = cx.work.left();
    let doc = cx.doc;
    let decoded = doc.decode(stream, budget, &mut cx.work, |chunk| {
        if header.len() < HEADER {
            header.extend_from_slice(chunk);
        }
    });
    match decoded {
        Ok(_) => {}
        Err(error) if error.kind == ErrorKind::Limit && header.len() >= HEADER => {}
        Err(error) => {
            cx.unchecked(
                rule,
                format!(
                    "profile header cannot be decompressed: {}",
                    error.kind.code()
                ),
                Cause::File,
            );
            return None;
        }
    }
    header.truncate(HEADER);
    Some(header)
}

/// Подпись: значения полей `/FT /Sig`, по одному на ObjId словаря подписи.
type Signatures = Vec<(Option<ObjId>, Dict)>;

/// `/AcroForm`: `NeedAppearances`, `/XFA`, `/AA` полей, подписи (6.4.3-1). Битая форма
/// или поле — правила формы «не проверено».
fn forms(cx: &mut Ctx<'_>, catalog: &Dict, actions: &mut Actions) -> Signatures {
    let one = cx.number == 1;
    let Some(form) = catalog.get(b"AcroForm") else {
        return Vec::new();
    };
    let owner = form.as_ref_id();
    let need = if one { "6.9-1" } else { "6.4.1-3" };
    let field_aa = if one { "6.6.2-2" } else { "6.4.1-2" };
    // Правила полей: их /AA, действия и подписи (6.4.3-1, 6.1.12-2 ч.2/3).
    let mut field_rules = vec![field_aa];
    field_rules.extend(action_rules(one));
    if !one {
        field_rules.extend(["6.4.3-1", "6.1.12-2"]);
    }
    let mut form_rules = field_rules.clone();
    form_rules.push(need);
    if !one {
        form_rules.push("6.4.2-1");
    }
    let Some(form) = cx.read(form, &form_rules) else {
        return Vec::new();
    };
    let Some(form) = form.dict() else {
        return Vec::new();
    };
    let needs = cx.value(form, b"NeedAppearances", &[need]);
    if needs.as_ref().and_then(Got::object) == Some(&Object::Bool(true)) {
        cx.fail(
            need,
            at_key(owner, "NeedAppearances"),
            "NeedAppearances true",
        );
    }
    if !one && form.contains_key(b"XFA") {
        cx.fail("6.4.2-1", at_key(owner, "XFA"), "/XFA in /AcroForm");
    }
    let mut signatures: Signatures = Vec::new();
    let mut signed = BTreeSet::new();
    let mut stack: Vec<Object> = cx
        .value(form, b"Fields", &field_rules)
        .as_ref()
        .and_then(Got::array)
        .map(<[Object]>::to_vec)
        .unwrap_or_default();
    let mut seen = BTreeSet::new();
    let mut steps = 0;
    while let Some(field) = stack.pop() {
        steps += 1;
        if steps > STEPS {
            for rule in &field_rules {
                cx.unchecked(rule, "form fields over the step cap", Cause::Engine);
            }
            break;
        }
        let id = field.as_ref_id();
        if let Some(id) = id
            && !seen.insert(id)
        {
            continue;
        }
        let Some(got) = cx.read(&field, &field_rules) else {
            continue;
        };
        let Some(dict) = got.dict() else {
            continue;
        };
        if let Some(aa) = dict.get(b"AA") {
            cx.fail(field_aa, at_key(id, "AA"), "/AA of a form field");
            additional(cx, aa, id, actions);
        }
        // Подписи нужны правилам ч.2/3; `/FT` — с наследованием по `/Parent`. Потомок без
        // своих `/FT` и `/T` — виджет поля-родителя, а не поле (ISO 32000-1, 12.7.3.1,
        // табл. 220, `Kids`): его `/V` — не значение поля; так же читает veraPDF 1.30.4
        // (замер: `measurements.md`, «Ревью диффа»).
        if !one
            && let Some(value) = dict.get(b"V")
            && (dict.contains_key(b"FT") || dict.contains_key(b"T"))
            && field_is(cx, dict, b"Sig", &["6.4.3-1", "6.1.12-2"])
            && let Some(signature) = cx.read(value, &["6.4.3-1", "6.1.12-2"])
            && let Some(signature) = signature.dict()
        {
            let key = value.as_ref_id();
            if key.is_none_or(|key| signed.insert(key)) {
                signatures.push((key, signature.clone()));
            }
        }
        if let Some(kids) = cx.value(dict, b"Kids", &field_rules)
            && let Some(items) = kids.array()
        {
            if !cx.charge(&kids, &field_rules, "/Kids of form fields") {
                break;
            }
            stack.extend(items.iter().cloned());
        }
    }
    if !one {
        byte_ranges(cx, &signatures);
    }
    signatures
}

/// 6.4.3-1: `/ByteRange` покрывает весь файл, кроме строки `/Contents`.
fn byte_ranges(cx: &mut Ctx<'_>, signatures: &Signatures) {
    let Some(file) = cx.doc.store().file() else {
        return;
    };
    let bytes: &[u8] = file.bytes();
    for (id, signature) in signatures {
        let range: Vec<i64> = cx
            .numbers(signature, b"ByteRange", &["6.4.3-1"])
            .unwrap_or_default()
            .iter()
            .filter_map(Object::as_int)
            .collect();
        let covers = match range.as_slice() {
            [0, b, c, d] => {
                let (b, c, d) = (*b as usize, *c as usize, *d as usize);
                c.checked_add(d) == Some(bytes.len())
                    && b < c
                    && bytes.get(b) == Some(&b'<')
                    && c.checked_sub(1).and_then(|end| bytes.get(end)) == Some(&b'>')
            }
            _ => false,
        };
        if !covers {
            cx.fail(
                "6.4.3-1",
                at_key(*id, "ByteRange"),
                "/ByteRange does not cover the file without /Contents",
            );
        }
    }
}

/// Правила страниц и аннотаций (для «не проверено» при исчерпании бюджета); правила
/// действий — `action_rules`.
const PAGE_RULES: [&str; 21] = [
    "6.5.2-2",
    "6.10-2",
    "6.1.13-11",
    "6.3.1-1",
    "6.3.2-1",
    "6.3.2-2",
    "6.3.3-1",
    "6.3.3-2",
    "6.3.3-3",
    "6.3.3-4",
    "6.4.1-1",
    "6.5.2-1",
    "6.5.3-1",
    "6.5.3-2",
    "6.5.3-3",
    "6.5.3-4",
    "6.5.3-5",
    "6.5.3-6",
    "6.6.1-3",
    "6.6.2-1",
    "6.9-2",
];

/// Правила страниц, аннотаций и действий части — для «не проверено» при битом объекте.
fn page_rules(one: bool) -> Vec<&'static str> {
    let mut rules = PAGE_RULES.to_vec();
    rules.extend(action_rules(one));
    rules
}

/// Страницы: `/AA`, `/PresSteps`, боксы, аннотации. Массив `/Annots` и аннотация с одним
/// ObjId проверяются один раз; шаги — из общего бюджета, кончился — «не проверено».
fn pages(cx: &mut Ctx<'_>, output: Option<[u8; 4]>, actions: &mut Actions) {
    let one = cx.number == 1;
    let rules = page_rules(one);
    let mut arrays = BTreeSet::new();
    let mut annotations = BTreeSet::new();
    for number in 1..=cx.doc.page_count() {
        if !cx.spend(1) {
            cx.exhausted(&rules, "the page");
            return;
        }
        let id = match cx.doc.page(number) {
            Some(Ok(page)) => page.id(),
            Some(Err(error)) => {
                for rule in PAGE_RULES {
                    cx.unchecked(
                        rule,
                        format!("page {number}: {}", error.kind.code()),
                        Cause::File,
                    );
                }
                continue;
            }
            None => continue,
        };
        let Some(id) = id else {
            continue;
        };
        let Some(got) = cx.load(id, &rules) else {
            continue;
        };
        let Some(page) = got.dict() else {
            continue;
        };
        if let Some(aa) = page.get(b"AA") {
            if !one {
                cx.fail("6.5.2-2", at_key(Some(id), "AA"), "/AA of a page");
            }
            additional(cx, aa, Some(id), actions);
        }
        if !one {
            if page.contains_key(b"PresSteps") {
                cx.fail(
                    "6.10-2",
                    at_key(Some(id), "PresSteps"),
                    "/PresSteps of a page",
                );
            }
            boxes(cx, id, page);
        }
        let Some(list) = page.get(b"Annots") else {
            continue;
        };
        if let Some(list_id) = list.as_ref_id()
            && !arrays.insert(list_id)
        {
            continue;
        }
        let annots = cx.read(list, &rules);
        let Some(items) = annots.as_ref().and_then(Got::array) else {
            continue;
        };
        for annot in items {
            if !cx.spend(1) {
                cx.exhausted(&rules, "annotations");
                return;
            }
            let owner = annot.as_ref_id();
            if let Some(owner) = owner
                && !annotations.insert(owner)
            {
                continue;
            }
            if let Some(got) = cx.read(annot, &rules)
                && let Some(dict) = got.dict()
            {
                annotation(cx, owner, dict, output, actions);
            }
        }
    }
}

/// Первый ответ `find` у словаря `dict` или его предков по `/Parent` (до 64 уровней).
/// Словари предков не копируются: плоское дерево из N страниц с общим `/Pages` стоит N
/// шагов, а не N². Битый предок — правила `rules` «не проверено».
fn up<T>(
    cx: &mut Ctx<'_>,
    dict: &Dict,
    rules: &[&str],
    mut find: impl FnMut(&mut Ctx<'_>, &Dict) -> Option<T>,
) -> Option<T> {
    if let Some(found) = find(cx, dict) {
        return Some(found);
    }
    let mut parent = dict.get(b"Parent").and_then(Object::as_ref_id)?;
    let mut seen = BTreeSet::new();
    for _ in 0..64 {
        if !seen.insert(parent) {
            return None;
        }
        let got = cx.load(parent, rules)?;
        let next = got.dict()?;
        if let Some(found) = find(cx, next) {
            return Some(found);
        }
        parent = next.get(b"Parent").and_then(Object::as_ref_id)?;
    }
    None
}

/// 6.1.13-11: размер боксов страницы — от 3 до 14 400 по каждой оси (Т7).
fn boxes(cx: &mut Ctx<'_>, id: ObjId, page: &Dict) {
    const RULE: [&str; 1] = ["6.1.13-11"];
    for (key, inherit) in [
        (&b"MediaBox"[..], true),
        (b"CropBox", true),
        (b"BleedBox", false),
        (b"TrimBox", false),
        (b"ArtBox", false),
    ] {
        let value = if inherit {
            up(cx, page, &RULE, |cx, dict| cx.numbers(dict, key, &RULE))
        } else {
            cx.numbers(page, key, &RULE)
        };
        let Some(items) = value else {
            continue;
        };
        let corners: Vec<f64> = items.iter().filter_map(number).collect();
        let [x1, y1, x2, y2] = corners.as_slice() else {
            continue;
        };
        let (width, height) = ((x2 - x1).abs(), (y2 - y1).abs());
        let fits = |side: f64| (3.0..=14_400.0).contains(&side);
        if !fits(width) || !fits(height) {
            cx.fail(
                "6.1.13-11",
                at_key(Some(id), &text(key)),
                format!("box {width} × {height}"),
            );
        }
    }
}

/// Типы аннотаций ISO 32000-1 без 3D, Sound, Screen, Movie (ч.2/3, 6.3.1).
const ANNOTS_2: [&[u8]; 22] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Stamp",
    b"Caret",
    b"Ink",
    b"Popup",
    b"FileAttachment",
    b"Widget",
    b"PrinterMark",
    b"TrapNet",
    b"Watermark",
    b"Redact",
];

/// Типы аннотаций PDF Reference 1.4 без FileAttachment, Sound, Movie (ч.1, 6.5.2).
const ANNOTS_1: [&[u8]; 16] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Stamp",
    b"Ink",
    b"Popup",
    b"Widget",
    b"PrinterMark",
    b"TrapNet",
];

/// `/FT` поля — `kind`; с наследованием по `/Parent`, значение — со снятой ссылкой.
fn field_is(cx: &mut Ctx<'_>, dict: &Dict, kind: &[u8], rules: &[&str]) -> bool {
    up(cx, dict, rules, |cx, dict| {
        cx.value(dict, b"FT", rules)
            .map(|got| got.name() == Some(kind))
    })
    .unwrap_or(false)
}

/// Правила аннотации: тип, флаги, вид, `/CA`, `/C`, `/IC`, `/A`, `/AA` виджета.
fn annotation(
    cx: &mut Ctx<'_>,
    id: Option<ObjId>,
    dict: &Dict,
    output: Option<[u8; 4]>,
    actions: &mut Actions,
) {
    let one = cx.number == 1;
    // От типа зависят все правила аннотации: битый `/Subtype` — они «не проверено».
    let subtype = cx.value(dict, b"Subtype", &PAGE_RULES);
    let subtype: &[u8] = subtype.as_ref().and_then(Got::name).unwrap_or_default();
    let allowed: &[&[u8]] = if one { &ANNOTS_1 } else { &ANNOTS_2 };
    if !allowed.contains(&subtype) {
        cx.fail(
            if one { "6.5.2-1" } else { "6.3.1-1" },
            at_key(id, "Subtype"),
            format!("annotation type '{}'", text(subtype)),
        );
    }
    let popup = subtype == b"Popup";
    let widget = subtype == b"Widget";
    let flag_rules: &[&str] = if one {
        &["6.5.3-2"]
    } else {
        &["6.3.2-1", "6.3.2-2"]
    };
    let flags = cx.value(dict, b"F", flag_rules).as_ref().and_then(Got::int);
    if one {
        let ok = flags.is_some_and(|f| f & 4 == 4 && f & 1 == 0 && f & 2 == 0 && f & 32 == 0);
        if !ok {
            cx.fail(
                "6.5.3-2",
                at_key(id, "F"),
                format!("annotation flags {flags:?}"),
            );
        }
        if let Some(ca) = cx
            .value(dict, b"CA", &["6.5.3-1"])
            .as_ref()
            .and_then(Got::number)
            && ca != 1.0
        {
            cx.fail("6.5.3-1", at_key(id, "CA"), format!("/CA {ca}"));
        }
        if (dict.contains_key(b"C") || dict.contains_key(b"IC")) && output != Some(*b"RGB ") {
            cx.fail(
                "6.5.3-3",
                at_key(id, "C"),
                "/C or /IC without an RGB output intent",
            );
        }
    } else {
        if !popup && !dict.contains_key(b"F") {
            cx.fail("6.3.2-1", at_key(id, "F"), "annotation has no /F");
        }
        if let Some(f) = flags
            && !(f & 4 == 4 && f & 1 == 0 && f & 2 == 0 && f & 32 == 0 && f & 256 == 0)
        {
            cx.fail("6.3.2-2", at_key(id, "F"), format!("annotation flags {f}"));
        }
    }
    appearance(cx, id, dict, subtype, widget);
    if widget {
        if one {
            if dict.contains_key(b"A") {
                cx.fail("6.6.1-3", at_key(id, "A"), "/A of a widget");
            }
            if dict.contains_key(b"AA") {
                cx.fail("6.6.2-1", at_key(id, "AA"), "/AA of a widget");
            }
        } else if dict.contains_key(b"A") || dict.contains_key(b"AA") {
            cx.fail("6.4.1-1", at_key(id, "A"), "/A or /AA of a widget");
        }
    }
    if let Some(action) = dict.get(b"A") {
        actions.push((action.clone(), id));
    }
    if let Some(aa) = dict.get(b"AA") {
        additional(cx, aa, id, actions);
    }
}

/// Вид аннотации: есть (ч.2/3 — кроме Popup, Link, нулевого `/Rect`; ч.1 — у виджетов),
/// в `/AP` только `/N`; `/N` у виджета `Btn` — словарь видов, у прочих — поток.
fn appearance(cx: &mut Ctx<'_>, id: Option<ObjId>, dict: &Dict, subtype: &[u8], widget: bool) {
    let one = cx.number == 1;
    let (present, only_n, button, stream) = if one {
        ("6.9-2", "6.5.3-4", "6.5.3-5", "6.5.3-6")
    } else {
        ("6.3.3-1", "6.3.3-2", "6.3.3-3", "6.3.3-4")
    };
    let ap = dict
        .get(b"AP")
        .and_then(|ap| cx.read(ap, &[only_n, button, stream]));
    let Some(ap) = ap else {
        let required = if one {
            widget
        } else {
            let rect: Vec<f64> = cx
                .numbers(dict, b"Rect", &[present])
                .unwrap_or_default()
                .iter()
                .filter_map(number)
                .collect();
            let empty = matches!(rect.as_slice(), [x1, y1, x2, y2] if x1 == x2 && y1 == y2);
            !(empty || subtype == b"Popup" || subtype == b"Link")
        };
        if required {
            cx.fail(present, at_key(id, "AP"), "annotation has no /AP");
        }
        return;
    };
    // Не словарь — как пустой словарь: в нём не «только /N».
    let Some(ap) = ap
        .dict()
        .filter(|ap| ap.len() == 1 && ap.contains_key(b"N"))
    else {
        cx.fail(only_n, at_key(id, "AP"), "/AP has more than /N");
        return;
    };
    let is_button = widget && field_is(cx, dict, b"Btn", &[button, stream]);
    let normal = ap
        .get(b"N")
        .and_then(|normal| cx.read(normal, &[button, stream]));
    if is_button {
        let ok = normal
            .as_ref()
            .and_then(Got::dict)
            .is_some_and(|states| !states.is_empty());
        if !ok {
            cx.fail(
                button,
                at_key(id, "AP"),
                "/N of a Btn widget is not a dictionary of appearances",
            );
        }
    } else if !normal
        .as_ref()
        .is_some_and(|normal| normal.stream().is_some())
    {
        cx.fail(stream, at_key(id, "AP"), "/N is not a stream");
    }
}

/// Закладки: `/A` каждого пункта. Битый пункт — правила действий «не проверено».
fn outlines(cx: &mut Ctx<'_>, catalog: &Dict, actions: &mut Actions) {
    let rules = action_rules(cx.number == 1);
    let Some(root) = catalog.get(b"Outlines") else {
        return;
    };
    let Some(root) = cx.read(root, &rules) else {
        return;
    };
    let Some(root) = root.dict() else {
        return;
    };
    let mut stack: Vec<ObjId> = root
        .get(b"First")
        .and_then(Object::as_ref_id)
        .into_iter()
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > STEPS {
            // Действия непройденных закладок не собраны.
            for rule in rules {
                cx.unchecked(rule, "bookmarks over the step cap", Cause::Engine);
            }
            break;
        }
        let Some(item) = cx.load(id, &rules) else {
            continue;
        };
        let Some(item) = item.dict() else {
            continue;
        };
        if let Some(action) = item.get(b"A") {
            actions.push((action.clone(), Some(id)));
        }
        for key in [&b"First"[..], b"Next"] {
            if let Some(next) = item.get(key).and_then(Object::as_ref_id) {
                stack.push(next);
            }
        }
    }
}

/// Действия, запрещённые ISO (Т23): ч.2/3 — 6.5.1; ч.1 — 6.6.1 с поправкой 2 (Hide).
/// `SetState`, `NOP` — устаревшие «set-state» и «no-op».
pub(crate) const BANNED_2: [&[u8]; 13] = [
    b"Launch",
    b"Sound",
    b"Movie",
    b"ResetForm",
    b"ImportData",
    b"Hide",
    b"SetOCGState",
    b"Rendition",
    b"Trans",
    b"GoTo3DView",
    b"JavaScript",
    b"SetState",
    b"NOP",
];
pub(crate) const BANNED_1: [&[u8]; 9] = [
    b"Launch",
    b"Sound",
    b"Movie",
    b"ResetForm",
    b"ImportData",
    b"JavaScript",
    b"Hide",
    b"SetState",
    b"NOP",
];
pub(crate) const NAMED: [&[u8]; 4] = [b"NextPage", b"PrevPage", b"FirstPage", b"LastPage"];

/// Действия и их цепочки `/Next` (Т21: только в местах действия).
/// Правила действий части: тип и именованное действие.
fn action_rules(one: bool) -> [&'static str; 2] {
    if one {
        ["6.6.1-1", "6.6.1-2"]
    } else {
        ["6.5.1-1", "6.5.1-2"]
    }
}

fn run_actions(cx: &mut Ctx<'_>, mut stack: Actions) {
    let one = cx.number == 1;
    let rules = action_rules(one);
    let [type_rule, named_rule] = rules;
    let banned: &[&[u8]] = if one { &BANNED_1 } else { &BANNED_2 };
    let mut seen = BTreeSet::new();
    let mut steps = 0;
    while let Some((action, owner)) = stack.pop() {
        steps += 1;
        if steps > STEPS {
            for rule in rules {
                cx.unchecked(rule, "actions over the step cap", Cause::Engine);
            }
            break;
        }
        let owner = action.as_ref_id().or(owner);
        if let Some(id) = action.as_ref_id()
            && !seen.insert(id)
        {
            continue;
        }
        let Some(got) = cx.read(&action, &rules) else {
            continue;
        };
        let Some(dict) = got.dict() else {
            continue;
        };
        let kind = cx.value(dict, b"S", &rules);
        let kind: &[u8] = kind.as_ref().and_then(Got::name).unwrap_or_default();
        if banned.contains(&kind) {
            cx.fail(
                type_rule,
                at_key(owner, "S"),
                format!("action {}", text(kind)),
            );
        }
        if kind == b"Named" {
            let named = cx.value(dict, b"N", &[named_rule]);
            let named: &[u8] = named.as_ref().and_then(Got::name).unwrap_or_default();
            if !NAMED.contains(&named) {
                cx.fail(
                    named_rule,
                    at_key(owner, "N"),
                    format!("named action {}", text(named)),
                );
            }
        }
        // `/Next` — действие или массив действий; массив — и по ссылке.
        let Some(next) = dict.get(b"Next") else {
            continue;
        };
        match cx.read(next, &rules) {
            Some(list) if list.array().is_some() => {
                if !cx.charge(&list, &rules, "/Next") {
                    break;
                }
                let items = list.array().unwrap_or_default();
                stack.extend(items.iter().map(|item| (item.clone(), owner)));
            }
            Some(_) => stack.push((next.clone(), owner)),
            None => {}
        }
    }
}

/// Фильтры ч.2/3 (табл. 6 ISO 32000-1 без LZW; `Crypt` — только `Identity`).
const FILTERS: [&[u8]; 8] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"FlateDecode",
    b"RunLengthDecode",
    b"CCITTFaxDecode",
    b"JBIG2Decode",
    b"DCTDecode",
    b"JPXDecode",
];

/// Обход достижимого от трейлера: фильтры потоков и имена UTF-8; для правил П2а —
/// потоки `/Metadata`, словари с `/EF` и массивы `/AF` ([`Found`]).
fn reachable(cx: &mut Ctx<'_>) {
    let one = cx.number == 1;
    let filter_rule = if one { "6.1.10-1" } else { "6.1.7.2-1" };
    let rules = [filter_rule, "6.1.8-1"];
    let Some(file) = cx.doc.store().file() else {
        cx.found.cut = Some(("no file to walk".into(), Cause::Engine));
        return;
    };
    let mut queue: Vec<ObjId> = Vec::new();
    refs(&Object::Dict(file.trailer().clone()), &mut queue);
    let mut seen = BTreeSet::new();
    let mut found = std::mem::take(&mut cx.found);
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        let parsed = match cx.doc.get(id) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(error) => {
                let reason = format!("object {} {}: {}", id.num, id.r#gen, error.kind.code());
                for rule in rules {
                    cx.unchecked(rule, reason.clone(), Cause::File);
                }
                found.cut.get_or_insert((reason, Cause::File));
                continue;
            }
        };
        if !cx.spend(parsed.items as u64) {
            cx.exhausted(&rules, "reachable");
            found.cut = Some(("reachable: over the step cap".into(), Cause::Engine));
            cx.found = found;
            return;
        }
        let root = match &parsed.body {
            Body::Object(object) => object.clone(),
            Body::Stream(stream) => {
                filters(cx, id, &stream.dict);
                Object::Dict(stream.dict.clone())
            }
        };
        if !one {
            unicode_names(cx, id, &root);
        }
        scan(&root, id, &mut queue, &mut found);
    }
    cx.found = found;
    associate(cx);
    placed(cx);
}

/// Ссылки значения `root` объекта `id` и находки для П2а: потоки `/Metadata`, словари
/// с `/EF` (верхний словарь объекта — со своим номером), элементы массивов `/AF`.
fn scan(root: &Object, id: ObjId, queue: &mut Vec<ObjId>, found: &mut Found) {
    // Значение, верхнее ли оно, прямой элемент прямого массива `/AF`, прямое значение `/FS`
    // аннотации `FileAttachment`, прямое значение `/FS` словаря с `/Subtype` по ссылке —
    // номер `/Subtype` (Т33).
    let mut stack = vec![(root, true, false, false, None)];
    while let Some((item, top, in_af, placed, placed_if)) = stack.pop() {
        match item {
            Object::Ref(target) => queue.push(*target),
            Object::Array(items) => {
                stack.extend(items.iter().map(|item| (item, false, false, false, None)));
            }
            Object::Dict(dict) => {
                if let Some(Object::Ref(stream)) = dict.get(b"Metadata") {
                    found.metadata.insert(*stream);
                }
                if !matches!(dict.get(b"EF"), None | Some(Object::Null)) {
                    found.specs.push(Spec {
                        owner: id,
                        id: top.then_some(id),
                        dict: dict.clone(),
                        direct_af: in_af,
                        placed,
                        placed_if,
                    });
                }
                let attachment = dict.get(b"Subtype").and_then(Object::as_name)
                    == Some(b"FileAttachment".as_slice());
                // `/Subtype` по ссылке: тип узнаётся после обхода (`attachments`); копится
                // только номер, без копии значения.
                let by_ref = dict.get(b"Subtype").and_then(Object::as_ref_id);
                for (key, value) in dict.iter() {
                    match (key.as_bytes(), value) {
                        (b"FS", Object::Ref(spec)) if attachment => {
                            found.placed.insert(*spec);
                            queue.push(*spec);
                        }
                        (b"FS", Object::Dict(_)) if attachment => {
                            stack.push((value, false, false, true, None));
                        }
                        (b"FS", Object::Ref(spec)) if by_ref.is_some() => {
                            if let Some(subtype) = by_ref {
                                found.fs_by_ref.push((subtype, *spec));
                            }
                            queue.push(*spec);
                        }
                        (b"FS", Object::Dict(_)) if by_ref.is_some() => {
                            stack.push((value, false, false, false, by_ref));
                        }
                        (b"AF", Object::Ref(array)) => {
                            found.af_arrays.insert(*array);
                            queue.push(*array);
                        }
                        (b"AF", Object::Array(items)) => {
                            for element in items {
                                match element {
                                    Object::Ref(spec) => {
                                        found.associated.insert(*spec);
                                        queue.push(*spec);
                                    }
                                    Object::Dict(_) => {
                                        stack.push((element, false, true, false, None));
                                    }
                                    other => stack.push((other, false, false, false, None)),
                                }
                            }
                        }
                        _ => stack.push((value, false, false, false, None)),
                    }
                }
            }
            _ => {}
        }
    }
}

/// Ключ прямого словаря для сверки со спецификациями — его запись. Оценка длины записи
/// ([`size`]) — в счёт бюджета шагов до её построения (цена записи и сверки). Бюджет
/// кончился — `None`, записи нет.
fn keyed(cx: &mut Ctx<'_>, dict: &Dict) -> Option<String> {
    let mut steps = 1u64;
    for (key, value) in dict.iter() {
        steps = steps.saturating_add(key.as_bytes().len() as u64 + size(value));
    }
    cx.spend(steps).then(|| format!("{dict:?}"))
}

/// Оценка длины записи значения без её построения: байты строк и имён, по шагу на прочее
/// значение и на элемент; проход без выделения памяти.
fn size(object: &Object) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![object];
    while let Some(item) = stack.pop() {
        total = total.saturating_add(match item {
            Object::Str(bytes) => bytes.len() as u64 + 1,
            Object::Name(name) => name.as_bytes().len() as u64 + 1,
            Object::Array(items) => {
                stack.extend(items.iter());
                1
            }
            Object::Dict(dict) => {
                let mut keys = 1u64;
                for (key, value) in dict.iter() {
                    keys = keys.saturating_add(key.as_bytes().len() as u64);
                    stack.push(value);
                }
                keys
            }
            _ => 1,
        });
    }
    total
}

/// Массивы `/AF` по ссылке: их элементы-ссылки — связанные спецификации, прямые словари
/// с `/EF` в них — тоже.
fn associate(cx: &mut Ctx<'_>) {
    let arrays = std::mem::take(&mut cx.found.af_arrays);
    // Прямые словари — по ключу (массив, словарь): сверка со спецификациями линейна, а не
    // «каждая с каждой»; каждый ключ — в счёт бюджета шагов.
    let mut direct: BTreeSet<(ObjId, String)> = BTreeSet::new();
    let mut cut = false;
    'arrays: for array in &arrays {
        let Some(got) = cx.load(*array, &[]) else {
            continue;
        };
        for element in got.array().unwrap_or_default() {
            match element {
                Object::Ref(spec) => {
                    cx.found.associated.insert(*spec);
                }
                Object::Dict(dict) => {
                    let Some(key) = keyed(cx, dict) else {
                        cut = true;
                        break 'arrays;
                    };
                    direct.insert((*array, key));
                }
                _ => {}
            }
        }
    }
    if !cut && !direct.is_empty() {
        let owners: BTreeSet<ObjId> = direct.iter().map(|(owner, _)| *owner).collect();
        let mut specs = std::mem::take(&mut cx.found.specs);
        for spec in &mut specs {
            if spec.id.is_some() || !owners.contains(&spec.owner) {
                continue;
            }
            let Some(key) = keyed(cx, &spec.dict) else {
                cut = true;
                break;
            };
            if direct.contains(&(spec.owner, key)) {
                spec.direct_af = true;
            }
        }
        cx.found.specs = specs;
    }
    if cut {
        cx.found.cut = Some(("/AF arrays: over the step cap".into(), Cause::Engine));
    }
    cx.found.af_arrays = arrays;
}

/// Места спецификаций файла (Т33): `/FS` словарей с `/Subtype` по ссылке на
/// `FileAttachment` (прямое имя — в `scan`) и значения дерева `/EmbeddedFiles`. Косвенные —
/// в `Found::placed`, прямые словари — признак `Spec::placed`; значения дерева — по ключу
/// (владелец, словарь): сверка линейна, а не «каждая с каждой». Бюджет шагов кончился или
/// дерево глубже [`TREE_DEPTH`] — `Found::cut` (правила строки 48 «не проверено»).
fn placed(cx: &mut Ctx<'_>) {
    let mut direct: BTreeSet<(ObjId, String)> = BTreeSet::new();
    if !attachments(cx) || !embedded_tree(cx, &mut direct) || direct.is_empty() {
        return;
    }
    let owners: BTreeSet<ObjId> = direct.iter().map(|(owner, _)| *owner).collect();
    let mut specs = std::mem::take(&mut cx.found.specs);
    for spec in &mut specs {
        if spec.id.is_some() || !owners.contains(&spec.owner) {
            continue;
        }
        let Some(key) = keyed(cx, &spec.dict) else {
            cx.found.cut = Some((
                "specification places: over the step cap".into(),
                Cause::Engine,
            ));
            break;
        };
        if direct.contains(&(spec.owner, key)) {
            spec.placed = true;
        }
    }
    cx.found.specs = specs;
}

/// `/FS` словарей с `/Subtype` по ссылке (`Found::fs_by_ref`, `Spec::placed_if`): ссылка
/// ведёт на имя `FileAttachment` (ISO 32000-1, табл. 184) — `/FS` на месте спецификации.
/// Разыменование — в счёт бюджета шагов, итог по номеру `/Subtype` — один раз. Бюджет
/// кончился — `false` (`Found::cut`).
fn attachments(cx: &mut Ctx<'_>) -> bool {
    let mut kinds: BTreeMap<ObjId, bool> = BTreeMap::new();
    let mut attachment = |cx: &mut Ctx<'_>, subtype: ObjId| -> Option<bool> {
        if let Some(known) = kinds.get(&subtype) {
            return Some(*known);
        }
        let known = match cx.load(subtype, &[]) {
            Some(got) => {
                if !cx.spend(got.weight()) {
                    cx.found.cut = Some(("/Subtype: over the step cap".into(), Cause::Engine));
                    return None;
                }
                got.name() == Some(b"FileAttachment".as_slice())
            }
            None => false,
        };
        kinds.insert(subtype, known);
        Some(known)
    };
    let candidates = std::mem::take(&mut cx.found.fs_by_ref);
    for (subtype, spec) in candidates {
        match attachment(cx, subtype) {
            Some(true) => {
                cx.found.placed.insert(spec);
            }
            Some(false) => {}
            None => return false,
        }
    }
    let mut specs = std::mem::take(&mut cx.found.specs);
    let mut whole = true;
    for spec in &mut specs {
        let Some(subtype) = spec.placed_if else {
            continue;
        };
        match attachment(cx, subtype) {
            Some(known) => spec.placed |= known,
            None => {
                whole = false;
                break;
            }
        }
    }
    cx.found.specs = specs;
    whole
}

/// Глубина дерева имён `/EmbeddedFiles` — не больше: узел глубже — `Found::cut`.
const TREE_DEPTH: usize = 64;

/// Значения дерева имён `/EmbeddedFiles` каталога (ISO 32000-1, 7.9.6, табл. 31, 36) — места
/// спецификаций файла (Т33): косвенные — в `Found::placed`, прямые словари — ключом
/// (владелец, словарь) в `direct`. `/Kids` и `/Names` узла — прямые или по ссылке (7.3.10);
/// узел и массив по ссылке — один раз; обход в счёт бюджета шагов. Бюджет кончился или
/// узел глубже [`TREE_DEPTH`] — `false` (`Found::cut`).
fn embedded_tree(cx: &mut Ctx<'_>, direct: &mut BTreeSet<(ObjId, String)>) -> bool {
    let over = |cx: &mut Ctx<'_>| {
        cx.found.cut = Some((
            "/EmbeddedFiles tree: over the step cap".into(),
            Cause::Engine,
        ));
    };
    let Some(file) = cx.doc.store().file() else {
        return true;
    };
    let Some(root) = file.trailer().get(b"Root").and_then(Object::as_ref_id) else {
        return true;
    };
    let catalog = cx.doc.catalog().clone();
    let Some(names) = catalog.get(b"Names") else {
        return true;
    };
    // Владелец прямого значения — косвенный объект, где оно лежит.
    let (names, owner) = match names {
        Object::Ref(id) => match cx.load(*id, &[]) {
            Some(got) => match got.dict() {
                Some(dict) => (dict.clone(), *id),
                None => return true,
            },
            None => return true,
        },
        Object::Dict(dict) => (dict.clone(), root),
        _ => return true,
    };
    let Some(tree) = names.get(b"EmbeddedFiles").cloned() else {
        return true;
    };
    let mut seen = BTreeSet::new();
    let mut stack = vec![(tree, owner, 0usize)];
    while let Some((node, owner, depth)) = stack.pop() {
        if depth > TREE_DEPTH {
            cx.found.cut = Some((
                format!("/EmbeddedFiles tree: deeper than {TREE_DEPTH} levels"),
                Cause::Engine,
            ));
            return false;
        }
        let (node, owner) = match node {
            Object::Ref(id) => {
                if !seen.insert(id) {
                    continue;
                }
                let Some(got) = cx.load(id, &[]) else {
                    continue;
                };
                if !cx.spend(got.weight()) {
                    over(cx);
                    return false;
                }
                match got.dict() {
                    Some(dict) => (dict.clone(), id),
                    None => continue,
                }
            }
            Object::Dict(dict) => (dict, owner),
            _ => continue,
        };
        for key in [b"Kids".as_slice(), b"Names"] {
            // Владелец прямых элементов массива по ссылке — сам массив.
            let owner = match node.get(key) {
                Some(Object::Ref(id)) => {
                    if !seen.insert(*id) {
                        continue;
                    }
                    *id
                }
                _ => owner,
            };
            let Some(got) = cx.value(&node, key, &[]) else {
                continue;
            };
            if !cx.spend(got.weight()) {
                over(cx);
                return false;
            }
            let Some(items) = got.array() else {
                continue;
            };
            if key == b"Kids" {
                stack.extend(items.iter().map(|kid| (kid.clone(), owner, depth + 1)));
                continue;
            }
            for value in items.iter().skip(1).step_by(2) {
                match value {
                    Object::Ref(spec) => {
                        cx.found.placed.insert(*spec);
                    }
                    Object::Dict(dict) => {
                        let Some(key) = keyed(cx, dict) else {
                            over(cx);
                            return false;
                        };
                        direct.insert((owner, key));
                    }
                    _ => {}
                }
            }
        }
    }
    true
}

/// Ссылки значения.
fn refs(object: &Object, queue: &mut Vec<ObjId>) {
    let mut stack = vec![object];
    while let Some(item) = stack.pop() {
        match item {
            Object::Ref(id) => queue.push(*id),
            Object::Array(items) => stack.extend(items.iter()),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
}

/// Значение ключа или элемента как список: массив — его элементы, иное — одно значение.
fn listed<'a>(got: Option<&'a Got<'_>>) -> &'a [Object] {
    match got.and_then(Got::object) {
        Some(Object::Array(items)) => items,
        Some(single) => std::slice::from_ref(single),
        None => &[],
    }
}

/// `/Filter` потока: ч.2/3 — из табл. 6 без LZW, `Crypt` только `Identity`; ч.1 — не LZW.
/// `/Filter`, `/DecodeParms` и их элементы — со снятой ссылкой.
fn filters(cx: &mut Ctx<'_>, id: ObjId, dict: &Dict) {
    let one = cx.number == 1;
    let rule = if one { "6.1.10-1" } else { "6.1.7.2-1" };
    let Some(filter) = cx.value(dict, b"Filter", &[rule]) else {
        return;
    };
    if !cx.charge(&filter, &[rule], "/Filter") {
        return;
    }
    let parms = if one {
        None
    } else {
        cx.value(dict, b"DecodeParms", &[rule])
    };
    if let Some(parms) = &parms
        && !cx.charge(parms, &[rule], "/DecodeParms")
    {
        return;
    }
    let parms = listed(parms.as_ref());
    for (index, filter) in listed(Some(&filter)).iter().enumerate() {
        let Some(filter) = cx.read(filter, &[rule]) else {
            continue;
        };
        let Some(filter) = filter.name() else {
            continue;
        };
        if one {
            if filter == b"LZWDecode" {
                cx.fail("6.1.10-1", at_key(Some(id), "Filter"), "LZWDecode filter");
            }
            continue;
        }
        let ok = if filter == b"Crypt" {
            let parms = parms.get(index).and_then(|parms| cx.read(parms, &[rule]));
            let crypt = match parms.as_ref().and_then(Got::dict) {
                Some(parms) => cx.value(parms, b"Name", &[rule]),
                None => None,
            };
            crypt
                .as_ref()
                .and_then(Got::name)
                .is_none_or(|crypt| crypt == b"Identity")
        } else {
            FILTERS.contains(&filter)
        };
        if !ok {
            cx.fail(
                "6.1.7.2-1",
                at_key(Some(id), "Filter"),
                format!("filter {}", text(filter)),
            );
        }
    }
}

/// Имя `value` (со снятой ссылкой) — не UTF-8: его текст — в `bad`. Вес имени за ссылкой —
/// из бюджета; кончился — `false` и 6.1.8-1 «не проверено».
fn utf8(cx: &mut Ctx<'_>, value: &Object, bad: &mut Vec<String>) -> bool {
    let Some(got) = cx.read(value, &["6.1.8-1"]) else {
        return true;
    };
    let Some(name) = got.name() else {
        return true;
    };
    if !cx.charge(&got, &["6.1.8-1"], "names") {
        return false;
    }
    if std::str::from_utf8(name).is_err() {
        bad.push(text(name));
    }
    true
}

/// 6.1.8-1: имена шрифтов, красок Separation и DeviceN, типов структуры — UTF-8. Имена и
/// признаки (`/Type`, семейство пространства) — со снятой ссылкой.
fn unicode_names(cx: &mut Ctx<'_>, id: ObjId, root: &Object) {
    const RULE: [&str; 1] = ["6.1.8-1"];
    let mut bad: Vec<String> = Vec::new();
    let mut stack = vec![root];
    while let Some(item) = stack.pop() {
        match item {
            Object::Array(items) => {
                let family = items.first().and_then(|first| cx.read(first, &RULE));
                match (family.as_ref().and_then(Got::name), items.get(1)) {
                    (Some(b"Separation"), Some(colorant)) => {
                        if !utf8(cx, colorant, &mut bad) {
                            return;
                        }
                    }
                    (Some(b"DeviceN"), Some(colorants)) => {
                        let Some(colorants) = cx.read(colorants, &RULE) else {
                            continue;
                        };
                        if !cx.charge(&colorants, &RULE, "DeviceN colourants") {
                            return;
                        }
                        for colorant in colorants.array().unwrap_or_default() {
                            if !utf8(cx, colorant, &mut bad) {
                                return;
                            }
                        }
                    }
                    _ => {}
                }
                stack.extend(items.iter());
            }
            Object::Dict(dict) => {
                let kind = cx.value(dict, b"Type", &RULE);
                let key: Option<&[u8]> = match kind.as_ref().and_then(Got::name) {
                    Some(b"Font") => Some(b"BaseFont"),
                    Some(b"FontDescriptor") => Some(b"FontName"),
                    Some(b"StructElem") => Some(b"S"),
                    _ => None,
                };
                if let Some(value) = key.and_then(|key| dict.get(key))
                    && !utf8(cx, value, &mut bad)
                {
                    return;
                }
                stack.extend(dict.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    for value in bad {
        cx.fail(
            "6.1.8-1",
            at(Some(id)),
            format!("name '{value}' is not UTF-8"),
        );
    }
}
