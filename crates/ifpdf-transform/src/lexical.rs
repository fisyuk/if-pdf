//! Потоки без вызовов (Т9): виды непечатных аннотаций, `/D`, `/R`, невыбранные `/AS`,
//! неиспользуемые формы, формы под выключенным `/OC`. Обход лексический
//! (`edit::each_operator`) со своим учётом `q`/`Q`, `ri`, `gs`, `cs`/`CS` и вложенных
//! форм; начальное состояние — §8.4.1 (RelativeColorimetric), у скрытой формы и
//! вложенной формы — намерение, пространства и наложение вызывающего ([`Caller`]).
//!
//! П1а переводит здесь DeviceRGB без `/DefaultRGB` в области (S1-72: Device-пространства,
//! которые переводит модель цели — DeviceRGB у CMYK и серого, DeviceCMYK у серого и RGB);
//! `/Default*` области,
//! прочие переводимые пространства по имени ресурса, изображения и `sh` в переводимом
//! пространстве, узоры, шрифты Type 3 и `sc` в переводимом пространстве вызывающего —
//! `transform.not_ready` с местом (п. 10 брифа: отказ, а не половина).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_content::edit::{OpTarget, each_operator, resolve, resolve_dict};
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object};

use crate::Limits;
use crate::code;
use crate::pass::{Collected, Colors, Kind, Place, place_of, rule, zero_tone};
use crate::plan::{Model, Overprint};

/// Пространство лексического учёта.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Space {
    /// DeviceRGB: `sc`/`scn` переводятся.
    Rgb,
    /// DeviceCMYK при цели серого и RGB: `sc`/`scn` переводятся.
    Cmyk,
    /// Непереводимое (или отказанное у своего `cs`).
    #[default]
    Other,
    /// Переводимое пространство вызывающего, кроме DeviceRGB: `sc`/`scn` до своего `cs` —
    /// `transform.not_ready` (§8.6.8: число операндов — по текущему пространству).
    Translated,
}

/// Состояние вызывающего, которое наследует поток без вызовов (Т9): пространства заливки
/// и обводки и наложение (`OP`/`op`, `OPM 1`; Т5, §8.6.7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Caller {
    pub fill: Space,
    pub stroke: Space,
    pub op_fill: bool,
    pub op_stroke: bool,
    pub opm: bool,
}

#[derive(Clone)]
struct State {
    intent: Name,
    g: Caller,
}

/// Обходы потоков без вызовов, общие на все корни: поток с тем же намерением, теми же
/// `/Default*` и тем же состоянием вызывающего второй раз не обходится.
pub(crate) type Seen = BTreeSet<(ObjId, Name, bool, Caller, Option<bool>)>;

/// Обход потока `id` с намерением `intent` и состоянием вызывающего `caller`;
/// `page_defaults` — `/Default*` страниц, с которых поток достижим. Работа считается в
/// `out.work`: сверх `limits.work` обход кончается отказом `pdf.limit` с местом — потоком,
/// где предел превышен. `chain` — ближайшая действующая CIE-группа модели обхода:
/// `Some(профиль P)` (Т6 (а), бриф П1в, п. 3).
#[allow(clippy::too_many_arguments)]
pub(crate) fn walk(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    id: ObjId,
    intent: Name,
    caller: Caller,
    chain: Option<bool>,
    page_defaults: bool,
    depth: usize,
    limits: &Limits,
    seen: &mut Seen,
) {
    if out.work > limits.work {
        return;
    }
    if depth > limits.depth {
        out.refuse(
            code::LIMIT,
            "form nesting",
            format!("obj {} {}", id.num, id.r#gen),
        );
        return;
    }
    if !seen.insert((id, intent.clone(), page_defaults, caller, chain)) {
        return;
    }
    let resources = stream_resources(doc, id).unwrap_or_default();
    let sub = |category: &[u8]| {
        resources
            .get(category)
            .and_then(|v| resolve_dict(doc, v).ok().flatten())
            .unwrap_or_default()
    };
    let spaces = sub(b"ColorSpace");
    let xobjects = sub(b"XObject");
    let own_defaults = [&b"DefaultRGB"[..], b"DefaultGray", b"DefaultCMYK"]
        .iter()
        .any(|k| spaces.get(k).is_some());
    let defaults = own_defaults || page_defaults;
    let Some(chain) = group(doc, colors, out, id, caller, chain, defaults, limits.depth) else {
        return;
    };
    let keep_blend = colors.target.blend == Some(crate::Blend::Keep);
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let cmyk = Arc::new(ColorSpace::DeviceCMYK);
    let model = colors.target.model;
    let rgb_translated = model != Model::Rgb;
    let cmyk_translated = model != Model::Cmyk;
    let mut stack: Vec<State> = Vec::new();
    let mut state = State { intent, g: caller };
    let mut nested: Vec<(ObjId, Name, Caller)> = Vec::new();
    let result = each_operator(doc, OpTarget::Stream(id), &mut |record| {
        out.work += 1;
        if out.work > limits.work {
            out.refuse(
                code::LIMIT,
                "work limit exceeded",
                format!("obj {} {}", id.num, id.r#gen),
            );
            return false;
        }
        let name = record.name.as_slice();
        let fill = matches!(name, b"rg" | b"g" | b"k" | b"cs" | b"sc" | b"scn");
        let numbers: Vec<f64> = record.operands.iter().filter_map(number).collect();
        let place = place_of(&record.span);
        let refuse = |out: &mut Collected, kind: &str| {
            out.refuse(code::NOT_READY, kind, place.clone());
        };
        let edit_place = |out: &mut Collected,
                          colors: &mut Colors<'_>,
                          st: &State,
                          space: &Arc<ColorSpace>,
                          comps: &[f64]| {
            if defaults {
                refuse(out, "uncalled stream under /Default*");
                return;
            }
            if keep_blend && chain == Some(false) {
                out.refuse(
                    code::GROUP_SPACE,
                    "Keep: CIE group /CS ≠ destination",
                    place.clone(),
                );
                return;
            }
            let intent = colors.intent(&st.intent);
            match rule(
                colors,
                name,
                &record.operands,
                space,
                comps,
                Kind::Translate,
                intent,
            ) {
                Ok(edit) => {
                    let flag = if fill { st.g.op_fill } else { st.g.op_stroke };
                    if model == Model::Cmyk
                        && flag
                        && st.g.opm
                        && zero_tone(&edit, comps, Kind::Translate)
                    {
                        match colors.target.overprint {
                            Overprint::Visible => {
                                refuse(out, "overprint mode 1 with zero tone (DeviceN)")
                            }
                            Overprint::Gs => out.opm_zero += 1,
                        }
                    }
                    let entry = out.places.entry(record.span).or_insert_with(|| Place {
                        name: name.to_vec(),
                        operands: record.operands.clone(),
                        painted: BTreeSet::new(),
                        unpainted: BTreeSet::new(),
                    });
                    entry.painted.insert(edit);
                }
                Err(message) => refuse(out, &message),
            }
        };
        let operand = record.operands.first().and_then(Object::as_name);
        match name {
            b"q" => stack.push(state.clone()),
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    state = saved;
                }
            }
            b"ri" => {
                if let Some(n) = operand {
                    state.intent = Name::new(n);
                }
            }
            b"gs" => {
                if let Some(d) = operand.and_then(|n| res_dict(doc, &resources, b"ExtGState", n)) {
                    if let Some(ri) = d.get(b"RI").and_then(Object::as_name) {
                        state.intent = Name::new(ri);
                    }
                    let value =
                        |key: &[u8]| d.get(key).and_then(|v| resolve(doc, v).ok().flatten());
                    let flag = |key: &[u8]| match value(key) {
                        Some(Object::Bool(b)) => Some(b),
                        _ => None,
                    };
                    // Табл. 57: `OP` — обводка и, без `op`, заливка.
                    if let Some(op) = flag(b"OP") {
                        state.g.op_stroke = op;
                        if d.get(b"op").is_none() {
                            state.g.op_fill = op;
                        }
                    }
                    if let Some(op) = flag(b"op") {
                        state.g.op_fill = op;
                    }
                    if let Some(mode) = value(b"OPM").as_ref().and_then(Object::as_int) {
                        state.g.opm = mode == 1;
                    }
                }
            }
            b"rg" | b"RG" if rgb_translated => {
                edit_place(out, colors, &state, &rgb, &numbers);
                if fill {
                    state.g.fill = Space::Rgb;
                } else {
                    state.g.stroke = Space::Rgb;
                }
            }
            b"k" | b"K" if cmyk_translated => {
                edit_place(out, colors, &state, &cmyk, &numbers);
                if fill {
                    state.g.fill = Space::Cmyk;
                } else {
                    state.g.stroke = Space::Cmyk;
                }
            }
            b"g" | b"G" | b"k" | b"K" | b"rg" | b"RG" => {
                if defaults {
                    refuse(out, "uncalled stream under /Default*");
                }
                if fill {
                    state.g.fill = Space::Other;
                } else {
                    state.g.stroke = Space::Other;
                }
            }
            b"cs" | b"CS" => {
                let space = match operand {
                    Some(b"DeviceRGB") if rgb_translated => {
                        edit_place(out, colors, &state, &rgb, &[0.0, 0.0, 0.0]);
                        Space::Rgb
                    }
                    Some(b"DeviceCMYK") if cmyk_translated => {
                        edit_place(out, colors, &state, &cmyk, &[0.0, 0.0, 0.0, 1.0]);
                        Space::Cmyk
                    }
                    Some(b"DeviceGray") | Some(b"DeviceCMYK") | Some(b"DeviceRGB") => {
                        if defaults {
                            refuse(out, "uncalled stream under /Default*");
                        }
                        Space::Other
                    }
                    Some(b"Pattern") | None => Space::Other,
                    Some(other) => {
                        // Плашки (S1-52 П1г, п. 4): запись, которую заменяет шаг плашек, —
                        // без правил цвета; любой `/Default*` области — отказ (осторожно).
                        let replaced = res_entry(doc, id, other).and_then(|entry| {
                            colors
                                .inks
                                .as_mut()
                                .and_then(|inks| inks.output(doc, &entry))
                        });
                        if replaced.is_some() {
                            if defaults {
                                refuse(out, "inks under /Default*");
                            }
                        } else if let Some(value) = entry(doc, &resources, b"ColorSpace", other)
                            && translatable(doc, colors, &value, 0)
                        {
                            refuse(out, "uncalled stream: named color space");
                        }
                        Space::Other
                    }
                };
                if fill {
                    state.g.fill = space;
                } else {
                    state.g.stroke = space;
                }
            }
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                let current = if fill { state.g.fill } else { state.g.stroke };
                if record.operands.last().and_then(Object::as_name).is_some() {
                    // Узор: ячейки и шейдинги узоров — П1б/П3.
                    refuse(out, "uncalled stream: pattern");
                } else {
                    match current {
                        Space::Rgb => edit_place(out, colors, &state, &rgb, &numbers),
                        Space::Cmyk => edit_place(out, colors, &state, &cmyk, &numbers),
                        Space::Translated => refuse(out, "uncalled stream: caller's color space"),
                        Space::Other => {}
                    }
                }
            }
            b"sh" => {
                let space = operand
                    .and_then(|n| res_dict(doc, &resources, b"Shading", n))
                    .and_then(|d| d.get(b"ColorSpace").cloned());
                if defaults || space.is_none_or(|s| translatable(doc, colors, &s, 0)) {
                    refuse(out, "uncalled stream: shading");
                }
            }
            b"BI" => {
                let dict = record.inline.as_ref().and_then(|i| i.dict.as_ref());
                let get = |a: &[u8], b: &[u8]| dict.and_then(|d| d.get(a).or_else(|| d.get(b)));
                let mask = get(b"IM", b"ImageMask") == Some(&Object::Bool(true));
                let space = get(b"CS", b"ColorSpace").cloned();
                let translated = space.is_some_and(|cs| match &cs {
                    Object::Name(n) => match n.as_bytes() {
                        b"G" | b"DeviceGray" => false,
                        b"CMYK" | b"DeviceCMYK" => cmyk_translated,
                        b"RGB" | b"DeviceRGB" => rgb_translated,
                        other => entry(doc, &resources, b"ColorSpace", other)
                            .is_none_or(|v| translatable(doc, colors, &v, 0)),
                    },
                    other => translatable(doc, colors, other, 0),
                });
                if !mask && (defaults || translated) {
                    refuse(out, "image");
                }
            }
            b"Do" => {
                if let Some(n) = operand
                    && let Some(xid) = xobjects.get(n).and_then(Object::as_ref_id)
                {
                    if is_form(doc, xid) {
                        nested.push((xid, state.intent.clone(), state.g));
                    } else if let Some(d) = stream_dict(doc, xid)
                        && d.get(b"Subtype")
                            .and_then(Object::as_name)
                            .is_some_and(|s| s == b"Image")
                    {
                        // Трафарет рисуется текущей заливкой: её установка переводится
                        // или отказывает сама.
                        let mask = d
                            .get(b"ImageMask")
                            .and_then(|v| resolve(doc, v).ok().flatten())
                            == Some(Object::Bool(true));
                        let space = d.get(b"ColorSpace").cloned();
                        if !mask
                            && (defaults || space.is_none_or(|s| translatable(doc, colors, &s, 0)))
                        {
                            refuse(out, "uncalled stream: image");
                        }
                    }
                }
            }
            b"Tf" => {
                let type3 = operand
                    .and_then(|n| res_dict(doc, &resources, b"Font", n))
                    .and_then(|d| {
                        d.get(b"Subtype")
                            .and_then(Object::as_name)
                            .map(|s| s == b"Type3")
                    })
                    .unwrap_or(false);
                if type3 {
                    refuse(out, "uncalled stream: Type 3 font");
                }
            }
            _ => {}
        }
        true
    });
    if let Err(e) = result {
        out.refuse(
            code::NOT_READY,
            &format!("unreadable uncalled stream ({})", e.kind.code()),
            format!("obj {} {}", id.num, id.r#gen),
        );
    }
    let called: BTreeSet<ObjId> = nested.iter().map(|(form, ..)| *form).collect();
    for (form, intent, caller) in nested {
        walk(
            doc,
            colors,
            out,
            form,
            intent,
            caller,
            chain,
            defaults,
            depth + 1,
            limits,
            seen,
        );
    }
    // Формы ресурсов потока, которые он не вызывает и проход не исполнял, — тоже без
    // вызовов (неиспользуемые, §8.4.1).
    let relative = Name::new(&b"RelativeColorimetric"[..]);
    for form in resource_forms(doc, id) {
        if !called.contains(&form) && !out.entered.contains(&form) {
            walk(
                doc,
                colors,
                out,
                form,
                relative.clone(),
                Caller::default(),
                None,
                defaults,
                depth + 1,
                limits,
                seen,
            );
        }
    }
}

/// `/Group` потока `id` без вызовов (бриф П1в, п. 3) — по значению `blend` и изоляции, как у
/// прохода: `None` — отказ у действующей группы ≠ цели; `Replace` — правка `/CS`; `Keep` —
/// цепочка Т6 (а); `KeepContent` — поток и формы его ресурсов не переводятся (`None` — не
/// обходить). `defaults` — `/Default*` в области (свои или страниц): Device-группа под ними и
/// записанное `Replace` — отказ, как правило `/Default*` у прохода (здесь — по наличию: перевод
/// в такой области и так отказ). Наследование цвета вызывающего областью — по пространствам
/// вызывающего (без разбора покрасок). Возвращает цепочку Т6 (а) для потока.
#[allow(clippy::too_many_arguments)]
fn group(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    id: ObjId,
    caller: Caller,
    chain: Option<bool>,
    defaults: bool,
    depth: usize,
) -> Option<Option<bool>> {
    let Some(raw) = stream_dict(doc, id).and_then(|d| d.get(b"Group").cloned()) else {
        return Some(chain);
    };
    let Some(dict) = resolve_dict(doc, &raw).ok().flatten() else {
        return Some(chain);
    };
    let key: &[u8] = if dict.get(b"CS").is_some() {
        b"CS"
    } else {
        b"ColorSpace"
    };
    let Some(cs) = dict.get(key).and_then(|v| resolve(doc, v).ok().flatten()) else {
        return Some(chain);
    };
    let isolated = dict
        .get(b"I")
        .and_then(|v| resolve(doc, v).ok().flatten())
        .is_some_and(|v| matches!(v, Object::Bool(true)));
    let model = colors.target.model;
    let n = model.components();
    let family = match cs.as_name() {
        Some(b"DeviceGray") => Some(1),
        Some(b"DeviceRGB") => Some(3),
        Some(b"DeviceCMYK") => Some(4),
        _ => None,
    };
    let device = family == Some(n);
    let cie = match &cs {
        Object::Array(items) => match items.first().and_then(Object::as_name) {
            Some(b"ICCBased") => items
                .get(1)
                .and_then(Object::as_ref_id)
                .and_then(|profile| {
                    let m = stream_dict(doc, profile)
                        .and_then(|d| d.get(b"N").and_then(Object::as_int))
                        .and_then(|m| usize::try_from(m).ok());
                    (m == Some(n)).then(|| colors.icc_is_p(profile))
                }),
            Some(b"CalGray") if n == 1 => Some(false),
            Some(b"CalRGB" | b"Lab") if n == 3 => Some(false),
            _ => None,
        },
        _ => None,
    };
    let place = format!("obj {} {}", id.num, id.r#gen);
    let at = match raw.as_ref_id() {
        Some(group) => (group, true),
        None => (id, false),
    };
    let blend = colors.target.blend;
    let replace = blend == Some(crate::Blend::Replace);
    if replace && !device {
        out.group_edits.insert(at, place.clone());
    }
    if !isolated {
        return Some(chain);
    }
    if defaults && (family.is_some() || (replace && !device)) {
        out.refuse(code::NOT_READY, "group /CS under /Default*", place.clone());
    }
    if !device && cie != Some(true) {
        match blend {
            None => out.refuse(
                code::GROUP_SPACE,
                "group /CS other than destination",
                place.clone(),
            ),
            Some(crate::Blend::Keep) => {
                out.groups_kept.insert(at);
            }
            Some(crate::Blend::Replace) => {}
            Some(crate::Blend::KeepContent) => {
                out.groups_regions.insert(at);
                if caller.fill != Space::Other || caller.stroke != Space::Other {
                    out.refuse(
                        code::NOT_READY,
                        "KeepContent group inherits caller's color",
                        place,
                    );
                }
                keep_area(doc, out, id, depth);
                return None;
            }
        }
    }
    Some(cie.or(chain))
}

/// Область `KeepContent` без вызовов: поток, словарь его ресурсов и формы ресурсов
/// (вложенные — до `depth`) — в наборы области (бриф П1в, п. 2).
fn keep_area(doc: &Document, out: &mut Collected, id: ObjId, depth: usize) {
    let mut todo = vec![(id, 0usize)];
    while let Some((id, level)) = todo.pop() {
        if !out.keep_streams.insert(id) {
            continue;
        }
        if let Some(dict) = stream_dict(doc, id)
            && let Some(resources) = dict.get(b"Resources")
        {
            let dict = match resources.as_ref_id() {
                Some(holder) => crate::pass::ResDict {
                    holder,
                    indirect: true,
                },
                None => crate::pass::ResDict {
                    holder: id,
                    indirect: false,
                },
            };
            out.keep_dicts.insert(dict);
        }
        if level < depth {
            todo.extend(resource_forms(doc, id).into_iter().map(|f| (f, level + 1)));
        }
    }
}

/// Формы `/XObject` ресурсов потока `id`.
pub(crate) fn resource_forms(doc: &Document, id: ObjId) -> Vec<ObjId> {
    stream_resources(doc, id)
        .and_then(|r| {
            r.get(b"XObject")
                .and_then(|v| resolve_dict(doc, v).ok().flatten())
        })
        .map(|x| {
            x.iter()
                .filter_map(|(_, v)| v.as_ref_id())
                .filter(|f| is_form(doc, *f))
                .collect()
        })
        .unwrap_or_default()
}

/// Словарь объекта `id`: словарь потока или сам словарь.
fn stream_dict(doc: &Document, id: ObjId) -> Option<Dict> {
    let parsed = doc.get(id).ok()??;
    match &parsed.body {
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(object) => resolve_dict(doc, object).ok().flatten(),
    }
}

/// Запись `/ColorSpace` `name` словаря ресурсов потока `id`, как у прохода: держатель —
/// поток (прямой `/Resources`) или словарь ресурсов (ссылка).
fn res_entry(doc: &Document, id: ObjId, name: &[u8]) -> Option<crate::pass::ResEntry> {
    let dict = stream_dict(doc, id)?;
    let holder = match dict.get(b"Resources")? {
        Object::Ref(resources) => crate::pass::ResDict {
            holder: *resources,
            indirect: true,
        },
        Object::Dict(_) => crate::pass::ResDict {
            holder: id,
            indirect: false,
        },
        _ => return None,
    };
    Some((holder, Name::new(name)))
}

/// Словарь ресурса `name` категории `category` (поток — его словарь).
fn res_dict(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> Option<Dict> {
    let sub = resources
        .get(category)
        .and_then(|v| resolve_dict(doc, v).ok().flatten())?;
    let value = sub.get(name)?;
    match value.as_ref_id() {
        Some(id) => stream_dict(doc, id),
        None => resolve_dict(doc, value).ok().flatten(),
    }
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// `/Resources` потока `id` (прямой или по ссылке).
fn stream_resources(doc: &Document, id: ObjId) -> Option<Dict> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let value = stream.dict.get(b"Resources")?;
    resolve_dict(doc, value).ok().flatten()
}

fn entry(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> Option<Object> {
    let sub = resources
        .get(category)
        .and_then(|v| resolve_dict(doc, v).ok().flatten())?;
    let value = sub.get(name)?.clone();
    resolve(doc, &value).ok().flatten()
}

pub(crate) fn is_form(doc: &Document, id: ObjId) -> bool {
    let Some(parsed) = doc.get(id).ok().flatten() else {
        return false;
    };
    let Body::Stream(stream) = &parsed.body else {
        return false;
    };
    stream
        .dict
        .get(b"Subtype")
        .and_then(Object::as_name)
        .is_some_and(|n| n == b"Form")
}

/// Пространство по значению ресурса переводимо (или содержит переводимое).
fn translatable(doc: &Document, colors: &mut Colors<'_>, value: &Object, depth: usize) -> bool {
    if depth > 8 {
        return true;
    }
    let value = resolve(doc, value).ok().flatten().unwrap_or(Object::Null);
    match &value {
        Object::Name(n) => match n.as_bytes() {
            b"DeviceRGB" | b"RGB" => colors.target.model != Model::Rgb,
            b"DeviceCMYK" | b"CMYK" => colors.target.model != Model::Cmyk,
            _ => false,
        },
        Object::Array(items) => {
            let family = items.first().and_then(Object::as_name);
            match family {
                Some(b"ICCBased") => !items
                    .get(1)
                    .and_then(Object::as_ref_id)
                    .is_some_and(|id| colors.icc_is_p(id)),
                Some(b"CalRGB") | Some(b"CalGray") | Some(b"Lab") => true,
                Some(b"CalCMYK") => colors.target.model != Model::Cmyk,
                Some(b"Indexed") | Some(b"I") | Some(b"Pattern") => items
                    .get(1)
                    .is_some_and(|base| translatable(doc, colors, base, depth + 1)),
                Some(b"Separation") | Some(b"DeviceN") => items
                    .get(2)
                    .is_some_and(|base| translatable(doc, colors, base, depth + 1)),
                _ => false,
            }
        }
        _ => false,
    }
}
