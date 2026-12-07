//! Словари графики П3а-1б по итогу прохода (бриф П3а-1б, «Как», пп. 3–5; `design.md`,
//! Т12, Т44, Т50–Т53).
//!
//! Судится только используемое (Т50): `ExtGState` набора (с `/ExtGState` узора-заливки) и
//! его полутон — один уровень; изображения набора, их `/SMask` и поток `/Mask` — один
//! уровень; формы перечня (виды «форма», «`/G` мягкой маски», «вид аннотации»);
//! PostScript XObject набора; группа каждой страницы (ч.1). Встроенные изображения и
//! операнд `ri` — по фактам лексики. Каждый объект — раз; шаг бюджета — на объект, на имя
//! массива `/BM` и на составляющую полутона типа 5.
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Place};
use ifpdf_cos::{Dict, ObjId, Object};
use ifpdf_model::Category;

use super::content::{
    Halt, Hit, INTENTS, Key, Kinds, Pass, Skipped, Target, bits_allowed, describe, graphics_rules,
    place,
};
use super::{Ctx, Got};

/// Хвосты правил П3а-1б части; `None` — правила в части нет.
pub(crate) struct Tails {
    pub tr: &'static str,
    pub tr2: &'static str,
    pub htp: Option<&'static str>,
    pub ht_type: Option<&'static str>,
    pub ht_name: Option<&'static str>,
    pub ht_transfer: Option<&'static str>,
    pub intent: &'static str,
    pub alternates: &'static str,
    pub image_opi: &'static str,
    pub interpolate: &'static str,
    pub bits: &'static str,
    pub mask_bits: &'static str,
    pub form_opi: &'static str,
    pub form_ps: &'static str,
    pub reference: &'static str,
    pub ps_xobject: &'static str,
    pub bm: &'static str,
    pub smask_state: Option<&'static str>,
    pub smask_xobject: Option<&'static str>,
    pub group: Option<&'static str>,
    pub stroke_alpha: Option<&'static str>,
    pub fill_alpha: Option<&'static str>,
    pub jpx: Option<&'static str>,
}

/// Хвосты части `number` (таблица «Что» брифа П3а-1б).
pub(crate) fn tails(number: u8) -> Tails {
    if number == 1 {
        Tails {
            tr: "6.2.8-1",
            tr2: "6.2.8-2",
            htp: None,
            ht_type: None,
            ht_name: None,
            ht_transfer: None,
            intent: "6.2.9-1",
            alternates: "6.2.4-1",
            image_opi: "6.2.4-2",
            interpolate: "6.2.4-3",
            bits: "6.2.4-4",
            mask_bits: "6.2.4-5",
            form_opi: "6.2.4-2",
            form_ps: "6.2.5-1",
            reference: "6.2.6-1",
            ps_xobject: "6.2.7-1",
            bm: "6.4-4",
            smask_state: Some("6.4-1"),
            smask_xobject: Some("6.4-2"),
            group: Some("6.4-3"),
            stroke_alpha: Some("6.4-5"),
            fill_alpha: Some("6.4-6"),
            jpx: Some("5.1-1"),
        }
    } else {
        Tails {
            tr: "6.2.5-1",
            tr2: "6.2.5-2",
            htp: Some("6.2.5-3"),
            ht_type: Some("6.2.5-4"),
            ht_name: Some("6.2.5-5"),
            ht_transfer: Some("6.2.5-6"),
            intent: "6.2.6-1",
            alternates: "6.2.8-1",
            image_opi: "6.2.8-2",
            interpolate: "6.2.8-3",
            bits: "6.2.8-4",
            mask_bits: "6.2.8-5",
            form_opi: "6.2.9-1",
            form_ps: "6.2.9-1",
            reference: "6.2.9-2",
            ps_xobject: "6.2.9-3",
            bm: "6.2.10-1",
            smask_state: None,
            smask_xobject: None,
            group: None,
            stroke_alpha: None,
            fill_alpha: None,
            jpx: None,
        }
    }
}

/// Режимы смешения ISO 32000-1, табл. 136, 137 (Т51).
const BLEND: [&[u8]; 17] = [
    b"Normal",
    b"Compatible",
    b"Multiply",
    b"Screen",
    b"Overlay",
    b"Darken",
    b"Lighten",
    b"ColorDodge",
    b"ColorBurn",
    b"HardLight",
    b"SoftLight",
    b"Difference",
    b"Exclusion",
    b"Hue",
    b"Saturation",
    b"Color",
    b"Luminosity",
];

/// Первичные краски полутона (ISO 32000-1, 10.5.5.6; Т44).
const PRIMARY: [&[u8]; 8] = [
    b"Gray", b"Red", b"Green", b"Blue", b"Cyan", b"Magenta", b"Yellow", b"Black",
];

/// Ключи полутона типа 5, которые не составляющие (ISO 32000-1, табл. 134).
const NOT_COMPONENT: [&[u8]; 3] = [b"Type", b"HalftoneType", b"HalftoneName"];

/// Намерение — одно из четырёх имён (не имя — нарушение).
pub(crate) fn intent_ok(object: &Object) -> bool {
    object.as_name().is_some_and(|name| INTENTS.contains(&name))
}

/// `/Interpolate` — только `false`.
pub(crate) fn interpolate_ok(object: &Object) -> bool {
    matches!(object, Object::Bool(false))
}

/// `/TR2` — только имя `/Default`.
pub(crate) fn tr2_ok(object: &Object) -> bool {
    object.as_name() == Some(b"Default".as_slice())
}

/// Имя режима смешения части `number`: ч.1 — `Normal`, `Compatible` (6.4); ч.2/3 —
/// табл. 136, 137 ISO 32000-1 (Т51).
pub(crate) fn blend_ok(number: u8, name: &[u8]) -> bool {
    if number == 1 {
        name == b"Normal" || name == b"Compatible"
    } else {
        BLEND.contains(&name)
    }
}

/// `/CA`, `/ca` ч.1 — число, равное 1.
pub(crate) fn alpha_ok(object: &Object) -> bool {
    match object {
        Object::Int(value) => *value == 1,
        Object::Real(real) => real.value() == 1.0,
        _ => false,
    }
}

/// Употребление полутона требует `TransferFunction` (ISO 32000-1, табл. 130–134; Т44):
/// `colorant` — имя составляющей типа 5 (`None` — полутон вне типа 5), `nonprimary` — в этом
/// типе 5 есть непервичная составляющая. Нарушение 6.2.5-6 — функция есть там, где не
/// требуется, или её нет там, где требуется; судится каждое употребление, а не объект.
pub(crate) fn transfer_required(colorant: Option<&[u8]>, nonprimary: bool) -> bool {
    match colorant {
        None => false,
        Some(b"Default") => nonprimary,
        Some(colorant) => !PRIMARY.contains(&colorant),
    }
}

/// Тип полутона — 1 или 5.
pub(crate) fn halftone_type_ok(object: Option<&Object>) -> bool {
    matches!(object.and_then(Object::as_int), Some(1 | 5))
}

/// `/Filter` (у встроенного — `/F`) называет JPXDecode: имя или элемент массива (Т52).
pub(crate) fn names_jpx(object: &Object) -> bool {
    match object {
        Object::Array(items) => items
            .iter()
            .any(|item| item.as_name() == Some(b"JPXDecode".as_slice())),
        object => object.as_name() == Some(b"JPXDecode".as_slice()),
    }
}

/// Группа `/S /Transparency` (ч.1, 6.4-3).
fn transparency_group(cx: &mut Ctx<'_>, dict: &Dict, rules: &[&str]) -> bool {
    let Some(group) = cx.value(dict, b"Group", rules) else {
        return false;
    };
    let Some(group) = group.dict() else {
        return false;
    };
    let group = group.clone();
    cx.value(&group, b"S", rules)
        .is_some_and(|kind| kind.name() == Some(b"Transparency".as_slice()))
}

/// Состояние суда: правила части, их хвосты, суженный учёт «не проверено».
struct Judge<'p> {
    pass: &'p Pass,
    tails: Tails,
    rules: &'static [&'static str],
    skipped: Skipped,
    /// Объекты, уже судимые (полутона, изображения, формы): каждый — раз.
    seen: BTreeSet<ObjId>,
    /// Полутоны `/HT` вне типа 5: каждый — раз.
    top: BTreeSet<ObjId>,
    /// `TransferFunction` полутона судится по употреблению (Т44): объект и требуется ли
    /// функция — каждая пара раз.
    transfer: BTreeSet<(ObjId, bool)>,
    /// Объекты, оказавшиеся полутоном (словарь или поток): составляющая, судимая раньше,
    /// идёт в счёт непервичных без повторного чтения.
    halftones: BTreeSet<ObjId>,
    /// Бюджет кончился.
    out: bool,
}

impl Judge<'_> {
    /// Шаг бюджета; кончился — все правила `unchecked` (`Engine`) один раз.
    fn spend(&mut self, cx: &mut Ctx<'_>, steps: u64) -> bool {
        if self.out {
            return false;
        }
        if cx.spend(steps) {
            return true;
        }
        self.out = true;
        cx.exhausted(self.rules, "graphics dictionaries");
        false
    }

    fn fail(&self, cx: &mut Ctx<'_>, tail: Option<&str>, place: &Place, text: String) {
        if let Some(tail) = tail {
            cx.fail(tail, place.clone(), text);
        }
    }
}

/// Место объекта: косвенный — номер; прямое значение — держатель и имя.
fn at(key: &Key, page: usize) -> Place {
    let (object, key) = match key {
        Key::Object(id) => (Some(*id), None),
        Key::Direct(holder, name) => (
            Some(*holder),
            Some(String::from_utf8_lossy(name).into_owned()),
        ),
    };
    Place {
        page: u32::try_from(page).ok(),
        object,
        span: None,
        key,
    }
}

/// Правила П3а-1б по итогу прохода `pass`.
pub(crate) fn run(cx: &mut Ctx<'_>, pass: &Pass) {
    let number = cx.number;
    let rules = graphics_rules(number);
    let mut judge = Judge {
        pass,
        tails: tails(number),
        rules,
        skipped: Skipped::default(),
        seen: BTreeSet::new(),
        top: BTreeSet::new(),
        transfer: BTreeSet::new(),
        halftones: BTreeSet::new(),
        out: false,
    };
    refusals(&mut judge, pass);
    lexis(cx, &judge);
    for ((category, key), used) in &pass.used {
        if judge.out {
            break;
        }
        match category {
            Category::ExtGState => state(cx, &mut judge, key, used.page, &used.value),
            Category::XObject => xobject(cx, &mut judge, key, used.page, &used.value),
            _ => {}
        }
    }
    for (target, listed) in &pass.streams {
        if judge.out {
            break;
        }
        let Target::Object(id) = target else {
            continue;
        };
        if listed
            .kinds
            .any(Kinds::FORM | Kinds::MASK | Kinds::APPEARANCE)
        {
            form(cx, &mut judge, *id, listed.page);
        }
    }
    if number == 1 && !judge.out {
        pages(cx, &mut judge);
    }
    let Judge { skipped, .. } = judge;
    skipped.emit(cx);
}

/// Отказы прохода (бриф П3а-1б, «Как», п. 4): перепись страницы, остановка лексики
/// потока, отказ разрешения имён Т53 — все правила П3а-1б «не проверено».
fn refusals(judge: &mut Judge<'_>, pass: &Pass) {
    let rules = judge.rules;
    for (page, reason, cause) in &pass.cut {
        for rule in rules {
            judge
                .skipped
                .add(rule, || format!("{reason} (page {page})"), *cause);
        }
    }
    for (target, lexis) in &pass.lexis {
        let stop = match &lexis.halt {
            None => None,
            Some(Halt::Unpack(stop) | Halt::Failed(stop)) => {
                Some((stop.reason.clone(), stop.cause))
            }
            Some(Halt::Budget) => Some((
                "lexis of content streams: over the step cap".to_owned(),
                Cause::Engine,
            )),
            Some(Halt::Broken) => Some((
                format!(
                    "content stream {}: truncated token or operand",
                    describe(*target)
                ),
                Cause::File,
            )),
        };
        for (reason, cause) in stop.into_iter().chain(
            lexis
                .unresolved
                .iter()
                .map(|stop| (stop.reason.clone(), stop.cause)),
        ) {
            for rule in rules {
                judge.skipped.add(rule, || reason.clone(), cause);
            }
        }
    }
}

/// Факты лексики: одна находка на (правило, поток), первое место и число мест.
fn lexis(cx: &mut Ctx<'_>, judge: &Judge<'_>) {
    let doc = cx.doc;
    let tails = &judge.tails;
    for (target, lexis) in &judge.pass.lexis {
        let Some(listed) = judge.pass.streams.get(target) else {
            continue;
        };
        let facts: [(Option<&str>, Hit, &str); 5] = [
            (
                Some(tails.intent),
                lexis.intent,
                "intent outside the four names of Table 70 of ISO 32000-1",
            ),
            (
                Some(tails.interpolate),
                lexis.interpolate,
                "/I of an inline image is not false",
            ),
            (
                Some(tails.bits),
                lexis.bits,
                "/BPC of an inline image outside the allowed values",
            ),
            (
                Some(tails.mask_bits),
                lexis.mask_bits,
                "/BPC of an inline mask is not 1",
            ),
            (tails.jpx, lexis.jpx, "inline image with JPXDecode"),
        ];
        for (rule, hit, what) in facts {
            if let (Some(rule), Some(span)) = (rule, hit.first) {
                cx.fail(
                    rule,
                    place(doc, *target, listed.page, &lexis.bases, span),
                    format!("{what}; places in the stream: {}", hit.count),
                );
            }
        }
    }
}

/// `ExtGState` (Т50): `/TR`, `/TR2`, `/HTP`, `/RI`, `/BM`, ч.1 — `/SMask`, `/CA`, `/ca`;
/// полутон `/HT`.
fn state(
    cx: &mut Ctx<'_>,
    judge: &mut Judge<'_>,
    key: &Key,
    page: usize,
    value: &ifpdf_model::Value,
) {
    if !judge.spend(cx, 1) {
        return;
    }
    let Some(dict) = value.dict() else {
        return;
    };
    let place = at(key, page);
    let tails = &judge.tails;
    let (tr, tr2, htp, intent, bm) = (tails.tr, tails.tr2, tails.htp, tails.intent, tails.bm);
    let (smask, stroke, fill) = (tails.smask_state, tails.stroke_alpha, tails.fill_alpha);
    if cx.value(dict, b"TR", &[tr]).is_some() {
        cx.fail(tr, place.clone(), "ExtGState with /TR");
    }
    if let Some(got) = cx.value(dict, b"TR2", &[tr2])
        && !got.object().is_some_and(tr2_ok)
    {
        cx.fail(tr2, place.clone(), "ExtGState with /TR2 not /Default");
    }
    if let Some(htp) = htp
        && cx.value(dict, b"HTP", &[htp]).is_some()
    {
        cx.fail(htp, place.clone(), "ExtGState with /HTP");
    }
    if let Some(got) = cx.value(dict, b"RI", &[intent])
        && !got.object().is_some_and(intent_ok)
    {
        cx.fail(intent, place.clone(), "/RI outside the four intents");
    }
    blend(cx, judge, dict, &place, bm);
    if let Some(smask) = smask
        && let Some(got) = cx.value(dict, b"SMask", &[smask])
        && got.name() != Some(b"None".as_slice())
    {
        cx.fail(smask, place.clone(), "/SMask of ExtGState is not /None");
    }
    for (rule, name) in [(stroke, b"CA".as_slice()), (fill, b"ca")] {
        if let Some(rule) = rule
            && let Some(got) = cx.value(dict, name, &[rule])
            && !got.object().is_some_and(alpha_ok)
        {
            cx.fail(
                rule,
                place.clone(),
                format!("/{} is not 1", String::from_utf8_lossy(name)),
            );
        }
    }
    if judge.tails.ht_type.is_some()
        && let Some(object) = dict.get(b"HT")
    {
        halftone(cx, judge, object, &place);
    }
}

/// `/BM` (Т51): имя или массив имён; пустой массив — не нарушение; обход — до первого
/// нарушения, шаг на имя.
fn blend(cx: &mut Ctx<'_>, judge: &mut Judge<'_>, dict: &Dict, place: &Place, rule: &str) {
    let number = cx.number;
    let Some(got) = cx.value(dict, b"BM", &[rule]) else {
        return;
    };
    let bad = match got.object() {
        Some(Object::Name(_)) => !got.name().is_some_and(|name| blend_ok(number, name)),
        Some(Object::Array(items)) => {
            let mut bad = false;
            for item in items {
                if !judge.spend(cx, 1) {
                    return;
                }
                let name = match cx.read(item, &[rule]) {
                    Some(item) => item.name().map(<[u8]>::to_vec),
                    None => continue,
                };
                if !name.is_some_and(|name| blend_ok(number, &name)) {
                    bad = true;
                    break;
                }
            }
            bad
        }
        _ => true,
    };
    if bad {
        cx.fail(
            rule,
            place.clone(),
            "/BM mode outside the allowed ones of the part",
        );
    }
}

/// Полутон `/HT` (ч.2/3; Т44, Т50): тип, `HalftoneName`, `TransferFunction`; у типа 5 —
/// составляющие одного уровня, `Default` — последней (его функция зависит от прочих).
fn halftone(cx: &mut Ctx<'_>, judge: &mut Judge<'_>, object: &Object, owner: &Place) {
    let Some(rules) = halftone_rules(judge) else {
        return;
    };
    let (place, got, id) = match object {
        Object::Ref(id) => {
            if !judge.top.insert(*id) || !judge.spend(cx, 1) {
                return;
            }
            let Some(got) = cx.load(*id, &rules) else {
                return;
            };
            (
                Place {
                    object: Some(*id),
                    key: None,
                    ..owner.clone()
                },
                got,
                Some(*id),
            )
        }
        Object::Null => return,
        object => (
            Place {
                key: Some("HT".to_owned()),
                ..owner.clone()
            },
            Got::Direct(object),
            None,
        ),
    };
    // Имя `/Default` или иное имя вместо словаря — не полутон (ISO 32000-1, табл. 58).
    let Some(dict) = got.any_dict() else {
        return;
    };
    let dict = dict.clone();
    let whole = id.is_none_or(|id| judge.seen.insert(id));
    let transfer = id.is_none_or(|id| judge.transfer.insert((id, false)));
    if let Some(id) = id {
        judge.halftones.insert(id);
    }
    let required = transfer_required(None, false);
    let type5 = one_halftone(
        cx,
        judge,
        &dict,
        &place,
        whole,
        transfer.then_some(required),
    );
    if !type5 {
        return;
    }
    let mut nonprimary = false;
    let mut default = None;
    for (colorant, component) in dict.iter() {
        let colorant = colorant.as_bytes();
        if NOT_COMPONENT.contains(&colorant) {
            continue;
        }
        if colorant == b"Default" {
            default = Some(component);
            continue;
        }
        let required = transfer_required(Some(colorant), false);
        match component_use(cx, judge, component, colorant, required, &place) {
            Some(halftone) => nonprimary |= halftone && required,
            None => return,
        }
    }
    if let Some(component) = default {
        let required = transfer_required(Some(b"Default"), nonprimary);
        component_use(cx, judge, component, b"Default", required, &place);
    }
}

/// Правила полутона части: тип, `HalftoneName`, `TransferFunction` (у ч.1 их нет).
fn halftone_rules(judge: &Judge<'_>) -> Option<[&'static str; 3]> {
    Some([
        judge.tails.ht_type?,
        judge.tails.ht_name?,
        judge.tails.ht_transfer?,
    ])
}

/// Одно употребление составляющей `colorant` типа 5 (`required` — требуется ли функция).
/// Итог — составляющая есть полутон (словарь или поток); `None` — бюджет кончился.
fn component_use(
    cx: &mut Ctx<'_>,
    judge: &mut Judge<'_>,
    component: &Object,
    colorant: &[u8],
    required: bool,
    owner: &Place,
) -> Option<bool> {
    let rules = halftone_rules(judge)?;
    if !judge.spend(cx, 1) {
        return None;
    }
    let (place, got, whole, transfer) = match component {
        Object::Ref(id) => {
            let whole = judge.seen.insert(*id);
            let transfer = judge.transfer.insert((*id, required));
            if !whole && !transfer {
                return Some(judge.halftones.contains(id));
            }
            let Some(got) = cx.load(*id, &rules) else {
                return Some(false);
            };
            (
                Place {
                    object: Some(*id),
                    key: None,
                    ..owner.clone()
                },
                got,
                whole,
                transfer,
            )
        }
        Object::Null => return Some(false),
        object => (
            Place {
                key: Some(String::from_utf8_lossy(colorant).into_owned()),
                ..owner.clone()
            },
            Got::Direct(object),
            true,
            true,
        ),
    };
    let Some(dict) = got.any_dict() else {
        return Some(false);
    };
    let dict = dict.clone();
    if let Object::Ref(id) = component {
        judge.halftones.insert(*id);
    }
    one_halftone(
        cx,
        judge,
        &dict,
        &place,
        whole,
        transfer.then_some(required),
    );
    Some(true)
}

/// Один полутон: тип 1 или 5, без `HalftoneName` (`whole: false` — объект уже судим под
/// другим именем, только функция); `transfer` — требуется ли `TransferFunction` в этом
/// употреблении (Т44; `None` — употребление уже судимо). Итог — тип 5 (спуск в
/// составляющие — только у полутона вне типа 5).
fn one_halftone(
    cx: &mut Ctx<'_>,
    judge: &Judge<'_>,
    dict: &Dict,
    place: &Place,
    whole: bool,
    transfer: Option<bool>,
) -> bool {
    let Some([kind, name, transfer_rule]) = halftone_rules(judge) else {
        return false;
    };
    let halftone_type = cx.value(dict, b"HalftoneType", &[kind]);
    let type_object = halftone_type.as_ref().and_then(Got::object).cloned();
    if whole && !halftone_type_ok(type_object.as_ref()) {
        judge.fail(
            cx,
            Some(kind),
            place,
            "HalftoneType of a halftone is not 1 and not 5".to_owned(),
        );
    }
    if whole && cx.value(dict, b"HalftoneName", &[name]).is_some() {
        judge.fail(
            cx,
            Some(name),
            place,
            "halftone with HalftoneName".to_owned(),
        );
    }
    if let Some(required) = transfer {
        let present = cx
            .value(dict, b"TransferFunction", &[transfer_rule])
            .is_some();
        if present && !required {
            judge.fail(
                cx,
                Some(transfer_rule),
                place,
                "TransferFunction of a halftone outside the one required by ISO 32000-1".to_owned(),
            );
        } else if required && !present {
            judge.fail(
                cx,
                Some(transfer_rule),
                place,
                "no TransferFunction required by ISO 32000-1 (Tables 130–134)".to_owned(),
            );
        }
    }
    type_object.and_then(|object| object.as_int()) == Some(5)
}

/// XObject набора: изображение — с `/SMask` и потоком `/Mask` (один уровень);
/// PostScript XObject. Формы судит [`form`] по перечню.
fn xobject(
    cx: &mut Ctx<'_>,
    judge: &mut Judge<'_>,
    key: &Key,
    page: usize,
    value: &ifpdf_model::Value,
) {
    let Some(dict) = value.dict() else {
        return;
    };
    let place = at(key, page);
    let subtype = dict.get(b"Subtype").and_then(Object::as_name);
    match subtype {
        Some(b"Image") => {
            let dict = dict.clone();
            // Словарь изображения судится раз, маски — у каждого рисуемого: оно могло
            // попасть в `seen` раньше, маской изображения с меньшим номером.
            if value.id().is_none_or(|id| judge.seen.insert(id)) {
                if !judge.spend(cx, 1) {
                    return;
                }
                image(cx, judge, &dict, &place);
            }
            let rules = image_rules(&judge.tails);
            for name in [b"SMask".as_slice(), b"Mask"] {
                let Some(Object::Ref(id)) = dict.get(name) else {
                    continue;
                };
                if !judge.seen.insert(*id) || !judge.spend(cx, 1) {
                    continue;
                }
                let Some(got) = cx.load(*id, &rules) else {
                    continue;
                };
                let Some(stream) = got.stream() else {
                    continue;
                };
                let inner = stream.dict.clone();
                image(
                    cx,
                    judge,
                    &inner,
                    &Place {
                        object: Some(*id),
                        key: None,
                        ..place.clone()
                    },
                );
            }
        }
        Some(b"PS") => {
            if !judge.spend(cx, 1) {
                return;
            }
            cx.fail(judge.tails.ps_xobject, place.clone(), "PostScript XObject");
            if let Some(rule) = judge.tails.smask_xobject
                && cx.value(dict, b"SMask", &[rule]).is_some()
            {
                cx.fail(rule, place, "XObject with /SMask");
            }
        }
        _ => {}
    }
}

/// Правила словаря изображения ([`image`]): битый объект маски — «не проверено» им одним.
fn image_rules(tails: &Tails) -> Vec<&'static str> {
    let mut rules = vec![
        tails.alternates,
        tails.image_opi,
        tails.interpolate,
        tails.intent,
        tails.bits,
        tails.mask_bits,
    ];
    rules.extend(tails.smask_xobject);
    rules.extend(tails.jpx);
    rules.sort_unstable();
    rules.dedup();
    rules
}

/// Словарь изображения: `/Alternates`, `/OPI`, `/Interpolate`, `/Intent`, биты (маска —
/// `/ImageMask true`); ч.1 — `/SMask`, JPXDecode.
fn image(cx: &mut Ctx<'_>, judge: &Judge<'_>, dict: &Dict, place: &Place) {
    let number = cx.number;
    let tails = &judge.tails;
    if cx.value(dict, b"Alternates", &[tails.alternates]).is_some() {
        cx.fail(tails.alternates, place.clone(), "image with /Alternates");
    }
    if cx.value(dict, b"OPI", &[tails.image_opi]).is_some() {
        cx.fail(tails.image_opi, place.clone(), "image with /OPI");
    }
    if let Some(got) = cx.value(dict, b"Interpolate", &[tails.interpolate])
        && !got.object().is_some_and(interpolate_ok)
    {
        cx.fail(
            tails.interpolate,
            place.clone(),
            "/Interpolate is not false",
        );
    }
    if let Some(got) = cx.value(dict, b"Intent", &[tails.intent])
        && !got.object().is_some_and(intent_ok)
    {
        cx.fail(
            tails.intent,
            place.clone(),
            "/Intent outside the four intents",
        );
    }
    let mask = cx
        .value(dict, b"ImageMask", &[tails.mask_bits, tails.bits])
        .is_some_and(|got| matches!(got.object(), Some(Object::Bool(true))));
    let rule = if mask { tails.mask_bits } else { tails.bits };
    if let Some(got) = cx.value(dict, b"BitsPerComponent", &[rule]) {
        let bits = got.int();
        let ok = if mask {
            bits == Some(1)
        } else {
            bits.is_some_and(|bits| bits_allowed(number, bits))
        };
        if !ok {
            let what = if mask {
                "/BitsPerComponent of a mask is not 1"
            } else {
                "/BitsPerComponent outside the allowed values"
            };
            cx.fail(rule, place.clone(), what);
        }
    }
    if let Some(rule) = tails.smask_xobject
        && cx.value(dict, b"SMask", &[rule]).is_some()
    {
        cx.fail(rule, place.clone(), "XObject with /SMask");
    }
    if let Some(rule) = tails.jpx
        && let Some(got) = cx.value(dict, b"Filter", &[rule])
        && got.object().is_some_and(names_jpx)
    {
        cx.fail(rule, place.clone(), "image with JPXDecode");
    }
}

/// Форма перечня (форма XObject, `/G` мягкой маски, вид аннотации): `/OPI`, `/PS`,
/// `/Subtype2 /PS`, `/Ref`; ч.1 — `/SMask`, группа `/S /Transparency` (Т12).
fn form(cx: &mut Ctx<'_>, judge: &mut Judge<'_>, id: ObjId, page: usize) {
    if !judge.seen.insert(id) || !judge.spend(cx, 1) {
        return;
    }
    let tails = &judge.tails;
    let mut rules = vec![tails.form_opi, tails.form_ps, tails.reference];
    rules.extend(tails.smask_xobject);
    rules.extend(tails.group);
    let Some(got) = cx.load(id, &rules) else {
        return;
    };
    let Some(stream) = got.stream() else {
        return;
    };
    let dict = stream.dict.clone();
    let place = Place {
        page: u32::try_from(page).ok(),
        object: Some(id),
        span: None,
        key: None,
    };
    let tails = &judge.tails;
    if cx.value(&dict, b"OPI", &[tails.form_opi]).is_some() {
        cx.fail(tails.form_opi, place.clone(), "form XObject with /OPI");
    }
    if cx.value(&dict, b"PS", &[tails.form_ps]).is_some() {
        cx.fail(tails.form_ps, place.clone(), "form XObject with /PS");
    }
    if let Some(got) = cx.value(&dict, b"Subtype2", &[tails.form_ps])
        && got.name() == Some(b"PS".as_slice())
    {
        cx.fail(
            tails.form_ps,
            place.clone(),
            "form XObject with /Subtype2 /PS",
        );
    }
    if cx.value(&dict, b"Ref", &[tails.reference]).is_some() {
        cx.fail(tails.reference, place.clone(), "reference XObject (/Ref)");
    }
    if let Some(rule) = tails.smask_xobject
        && cx.value(&dict, b"SMask", &[rule]).is_some()
    {
        cx.fail(rule, place.clone(), "XObject with /SMask");
    }
    if let Some(rule) = tails.group
        && transparency_group(cx, &dict, &[rule])
    {
        cx.fail(rule, place, "group /S /Transparency of a form XObject");
    }
}

/// Ч.1: группа `/S /Transparency` у каждой страницы дерева (Т12, Т50).
fn pages(cx: &mut Ctx<'_>, judge: &mut Judge<'_>) {
    let Some(rule) = judge.tails.group else {
        return;
    };
    let doc = cx.doc;
    for number in 1..=doc.page_count() {
        if !judge.spend(cx, 1) {
            return;
        }
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let dict = page.dict().clone();
        if transparency_group(cx, &dict, &[rule]) {
            cx.fail(
                rule,
                Place {
                    page: u32::try_from(number).ok(),
                    object: page.id(),
                    span: None,
                    key: None,
                },
                "group /S /Transparency of a page",
            );
        }
    }
}
