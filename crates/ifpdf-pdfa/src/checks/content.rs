//! Проход содержимого П3а-1а (бриф П3а-1а, «Как», пп. 2, 3; `design.md`, Т3, Т27, Т43,
//! Т45–Т47).
//!
//! 1. Перепись каждой страницы дерева (`ifpdf_content::Interpreter::census_measured`,
//!    печатные аннотации) с приёмником: набор используемого — найденные имена категорий
//!    XObject, Pattern, Font, ExtGState (Т3) — и вошедшие аннотации.
//! 2. Перечень потоков лексики с владельцами (Т46, Т47): `/Contents` страницы; формы и
//!    ячейки узоров из набора; все `/CharProcs` используемого Type 3; форма `/G` мягкой
//!    маски используемого `ExtGState`; вид печатной аннотации (`/AP /N`, у кнопки — все
//!    состояния).
//! 3. Лексика — по разу на поток перечня: распаковка `unpack`, записи
//!    `ifpdf_content::edit::each_operator` (операторы, глубина `q`, имена ресурсов, фильтры
//!    встроенных изображений) и лексер Т27 по тем же байтам.
//!
//! 4. Т53 (П3а-1б): имена операндов `gs`, `Do`, `Tf`, `scn`/`SCN` из записей каждого
//!    потока перечня разрешаются в `/Resources` владельца (без ключа — страницы) и идут в
//!    набор и перечень, как найденное переписью; новые потоки лексируются в том же
//!    проходе, каждый — раз. Узор-заливка: его `/ExtGState` — в набор, `/G` мягкой маски
//!    того — в перечень (Т46, Т50).
//!
//! 5. Факты цвета П3а-2 (`facts`): Device-цвет потоков по лексике и рисованию,
//!    употребления объектов цвета с масками потоков, `/CS` групп, OPM, прозрачность
//!    страниц.
//!
//! 6. Font facts of П3б (`fonts`; S1-60-P3b, D1): shows of every font object, any
//!    visibility.
//!
//! Итог — [`Pass`]: его берут правила П3а-1а, П3а-1б и П3а-2.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

use ifpdf_conform::{Cause, Limits, Place};
use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{
    Flow, Interpreter, Lookup, NoSink, Options, Paint, PaintKind, Pos, Scope, Sink, Span, StreamRef,
};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object};
use ifpdf_model::{Category, Document, Page, Resources, Value};

use super::fonts::{First, FontFacts};
use super::marked::{Marked, Stack};
use super::{Ctx, Found, Shape, Silent, Stop, lex, unpack};
use crate::parts::Conformance;

mod facts;

pub(crate) use facts::{Colors, DEFAULTS, Defaults, Family, Spread, device_family};
use facts::{Families, Painter, Pending, ResKey, same_as, target_of};

/// Ключ ресурса набора используемого: косвенный объект; прямое значение — держатель и
/// имя.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Key {
    Object(ObjId),
    Direct(ObjId, Vec<u8>),
}

/// Владелец потока для Т47: страница (номер с 1); поток формы, ячейки или вида; словарь
/// шрифта Type 3 у `/CharProcs`.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Owner {
    Page(usize),
    Stream(ObjId),
    Font(Key),
}

/// Поток перечня: `/Contents` страницы (номер с 1) или поток объекта.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Target {
    Contents(usize),
    Object(ObjId),
}

/// Виды потока перечня — флаги (бриф П3а-1б, «Как», п. 2): по ним правила форм
/// отбирают формы (Т50).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Kinds(u8);

impl Kinds {
    /// `/Contents` страницы.
    pub const CONTENTS: Kinds = Kinds(1);
    /// Форма XObject.
    pub const FORM: Kinds = Kinds(2);
    /// Ячейка узора.
    pub const CELL: Kinds = Kinds(4);
    /// Глиф `/CharProcs` Type 3.
    pub const GLYPH: Kinds = Kinds(8);
    /// `/G` мягкой маски.
    pub const MASK: Kinds = Kinds(16);
    /// Вид аннотации.
    pub const APPEARANCE: Kinds = Kinds(32);

    /// Есть ли среди флагов хоть один из `other`.
    pub fn any(self, other: Kinds) -> bool {
        self.0 & other.0 != 0
    }

    fn insert(&mut self, other: Kinds) {
        self.0 |= other.0;
    }
}

impl std::ops::BitOr for Kinds {
    type Output = Kinds;

    fn bitor(self, other: Kinds) -> Kinds {
        Kinds(self.0 | other.0)
    }
}

/// Поток перечня: страница, где он встретился первым, владельцы — есть ли у каждого свой
/// ключ `/Resources`, — и виды.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Listed {
    pub page: usize,
    pub owners: BTreeMap<Owner, bool>,
    pub kinds: Kinds,
}

/// Ресурс набора используемого: значение и первая страница, где его нашли перепись или
/// лексика (Т53).
#[derive(Clone, Debug)]
pub(crate) struct Used {
    pub value: Value,
    pub page: usize,
}

/// Первое место и число мест одного факта лексики.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Hit {
    pub first: Option<Span>,
    pub count: u64,
}

impl Hit {
    fn add(&mut self, span: Span) {
        if self.first.is_none() {
            self.first = Some(span);
        }
        self.count += 1;
    }
}

/// Почему правила лексики потока не решились.
#[derive(Debug)]
pub(crate) enum Halt {
    /// Распаковка не удалась: все правила лексики потока.
    Unpack(Stop),
    /// Бюджет шагов кончился: все правила лексики потока (`Engine`).
    Budget,
    /// Оборванная лексема или ошибка разбора операнда (`Unsupported`): записи до неё
    /// проверены; правила, кроме Т27, — `File`.
    Broken,
    /// Прочие ошибки `each_operator`: `Limit` (и предел шагов поиска имени) — `Engine`,
    /// иначе — `File`; все правила лексики потока.
    Failed(Stop),
}

/// Итог лексики потока.
#[derive(Debug, Default)]
pub(crate) struct Lexis {
    /// Записей `each_operator`.
    pub records: u64,
    /// Оператор вне табл. A.1 ISO 32000-1 (`BX`/`EX` не освобождают).
    pub unknown: Hit,
    /// `q` глубже 28 (Т43).
    pub deep: Hit,
    /// Операнд-имя ресурса (Т47).
    pub refs: Hit,
    /// Фильтр встроенного изображения не из допустимых части (Т45).
    pub filters: Hit,
    /// Намерение — операнд `ri` или `/Intent` встроенного — вне четырёх имён.
    pub intent: Hit,
    /// `/I` (`/Interpolate`) встроенного не `false` (Т45).
    pub interpolate: Hit,
    /// `/BPC` встроенного не маски вне перечня части.
    pub bits: Hit,
    /// `/BPC` встроенной маски (`/IM true`) не 1.
    pub mask_bits: Hit,
    /// Ч.1: `/F` встроенного называет JPXDecode (Т52).
    pub jpx: Hit,
    /// П3а-2, Т60 (а): Device-операторы и `cs`/`CS`/`BI` с Device-именем — по семействам
    /// Gray, RGB, CMYK.
    pub device: Families<Hit>,
    /// Т53: имена ресурсов потока (категория, имя) — до разрешения; после него пусто.
    pub names: BTreeSet<(Category, Vec<u8>)>,
    /// Т53: разрешение имени отказало — правила словарей П3а-1б не решены.
    pub unresolved: Option<Stop>,
    /// Т27: итог лексера по склеенным байтам; начала частей `/Contents` в них.
    pub scan: lex::Scan,
    pub bases: Vec<usize>,
    pub halt: Option<Halt>,
}

/// Итог прохода.
#[derive(Debug, Default)]
pub(crate) struct Pass {
    /// Набор используемого (Т3, Т53): значение и первая страница.
    pub used: BTreeMap<(Category, Key), Used>,
    /// Перечень потоков лексики (Т46).
    pub streams: BTreeMap<Target, Listed>,
    /// Лексика потоков перечня.
    pub lexis: BTreeMap<Target, Lexis>,
    /// Отказ переписи страницы: номер, причина, вид.
    pub cut: Vec<(usize, String, Cause)>,
    /// Потоков, прошедших лексику.
    pub lexed: usize,
    /// Аннотации-объекты, чей вид уже в перечне: массив `/Annots` из N ссылок на одну
    /// аннотацию разбирается раз.
    annotations: BTreeSet<ObjId>,
    /// Факты цвета П3а-2.
    pub colors: Colors,
    /// Font facts of П3б.
    pub fonts: FontFacts,
    /// Marked content of a level A part (S1-86, D6, D7).
    pub marked: Marked,
}

/// Правила П3а-1а части `number` (без Т27).
pub(crate) fn own_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &["6.2.10-1", "6.1.12-8", "6.1.10-2"]
    } else {
        &["6.2.2-1", "6.1.13-8", "6.2.2-2", "6.1.10-1"]
    }
}

/// Правила Т27 части `number`: шестнадцатеричные строки и пределы лексем строки 10, кроме
/// числа объектов.
pub(crate) fn t27_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.1.6-1", "6.1.6-2", "6.1.12-1", "6.1.12-2", "6.1.12-3", "6.1.12-4", "6.1.12-5",
            "6.1.12-6",
        ]
    } else {
        &[
            "6.1.6-1", "6.1.6-2", "6.1.13-1", "6.1.13-2", "6.1.13-3", "6.1.13-4", "6.1.13-5",
        ]
    }
}

/// Правила П3а-1б части `number`: словари графики, намерения, ключи встроенного
/// изображения (бриф П3а-1б, «Что»).
pub(crate) fn graphics_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.2.8-1", "6.2.8-2", "6.2.9-1", "6.2.4-1", "6.2.4-2", "6.2.4-3", "6.2.4-4", "6.2.4-5",
            "6.2.5-1", "6.2.6-1", "6.2.7-1", "6.4-1", "6.4-2", "6.4-3", "6.4-4", "6.4-5", "6.4-6",
            "5.1-1",
        ]
    } else {
        &[
            "6.2.5-1", "6.2.5-2", "6.2.5-3", "6.2.5-4", "6.2.5-5", "6.2.5-6", "6.2.6-1", "6.2.8-1",
            "6.2.8-2", "6.2.8-3", "6.2.8-4", "6.2.8-5", "6.2.9-1", "6.2.9-2", "6.2.9-3",
            "6.2.10-1",
        ]
    }
}

/// Правила П3а-2 части `number`: цвет (бриф П3а-2, «Что»).
pub(crate) fn color_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.1.12-9",
            "6.2.3.2-1",
            "6.2.3.2-2",
            "6.2.3.3-1",
            "6.2.3.3-2",
            "6.2.3.3-3",
        ]
    } else {
        &[
            "6.1.13-9",
            "6.2.4.2-1",
            "6.2.4.2-2",
            "6.2.4.3-2",
            "6.2.4.3-3",
            "6.2.4.3-4",
            "6.2.4.4-1",
            "6.2.4.4-2",
            "6.2.8.3-1",
            "6.2.8.3-2",
            "6.2.8.3-3",
            "6.2.8.3-4",
            "6.2.8.3-5",
            "6.2.10-2",
        ]
    }
}

/// Ворота прохода: в проверке есть правило П3а-1а, П3а-1б или П3а-2 части `number`
/// (`wants` — по хвосту id; бриф П3а-1б, «Как», п. 2; бриф П3а-2, «Как», п. 2). Т27 проход
/// не запускает.
pub(crate) fn gated(number: u8, wants: impl Fn(&str) -> bool) -> bool {
    own_rules(number)
        .iter()
        .chain(graphics_rules(number))
        .chain(color_rules(number))
        .chain(super::fonts::rules(number))
        .any(|tail| wants(tail))
}

/// Проход по документу `cx` и правила П3а-1а по его итогу. Ни одно правило П3а-1а и
/// П3а-1б в этой проверке не идёт — прохода нет.
pub(crate) fn run(cx: &mut Ctx<'_>, limits: &Limits) {
    let wants = |cx: &Ctx<'_>, tail: &str| cx.id(tail).is_some_and(|id| cx.out.wants(id));
    if !gated(cx.number, |tail| wants(cx, tail))
        && !super::unicode::rules(cx.number, cx.level)
            .iter()
            .any(|tail| wants(cx, tail))
    {
        return;
    }
    let mut meter = Meter {
        budget: &mut cx.budget,
        work: &mut cx.work,
    };
    let pass = timed(cx.doc, cx.number, cx.level, limits, &mut meter, None);
    judge(cx, &pass, limits);
    super::graphics::run(cx, &pass);
    super::color::run(cx, &pass);
    super::fonts::run(cx, &pass);
    super::unicode::run(cx, &pass);
}

/// «Не проверено» прохода: одна запись на пару «правило, причина» — первая причина и
/// число отказов (ревью диффа П3а-1а, п. 7): отчёт не растёт с числом потоков.
#[derive(Default)]
pub(crate) struct Skipped(BTreeMap<(&'static str, Cause), (String, usize)>);

impl Skipped {
    pub(crate) fn add(
        &mut self,
        rule: &'static str,
        reason: impl FnOnce() -> String,
        cause: Cause,
    ) {
        self.0
            .entry((rule, cause))
            .or_insert_with(|| (reason(), 0))
            .1 += 1;
    }

    pub(crate) fn emit(self, cx: &mut Ctx<'_>) {
        for ((rule, cause), (reason, count)) in self.0 {
            let reason = if count > 1 {
                format!("{reason}; such refusals: {count}")
            } else {
                reason
            };
            cx.unchecked(rule, reason, cause);
        }
    }
}

/// Предел открытых массивов и словарей лексера Т27 в потоке содержимого: предел
/// вложенности операндов вызова, не больше умолчания, плюс один — не короче
/// `each_operator` (ревью диффа П3а-1а, п. 1).
fn content_depth(limits: &Limits) -> usize {
    limits
        .content
        .operands
        .depth
        .min(ifpdf_model::Limits::default().depth)
        .saturating_add(1)
}

/// Находки и «не проверено» по итогу прохода (бриф П3а-1а, «Как», пп. 2–5).
fn judge(cx: &mut Ctx<'_>, pass: &Pass, limits: &Limits) {
    let number = cx.number;
    let lexical: Vec<&str> = own_rules(number)
        .iter()
        .chain(t27_rules(number))
        .copied()
        .collect();
    let mut skipped = Skipped::default();
    for (page, reason, cause) in &pass.cut {
        for rule in &lexical {
            skipped.add(rule, || format!("{reason} (page {page})"), *cause);
        }
    }
    let doc = cx.doc;
    let one = number == 1;
    let (op_rule, q_rule, inline_rule) = if one {
        ("6.2.10-1", "6.1.12-8", "6.1.10-2")
    } else {
        ("6.2.2-1", "6.1.13-8", "6.1.10-1")
    };
    // Т47: владелец без своего `/Resources` — первый поток со ссылками.
    let mut owners: BTreeMap<&Owner, (Target, Span, usize)> = BTreeMap::new();
    for (target, lexis) in &pass.lexis {
        let Some(listed) = pass.streams.get(target) else {
            continue;
        };
        let at = |span: Span| place(doc, *target, listed.page, &lexis.bases, span);
        for (rule, hit, what) in [
            (
                op_rule,
                lexis.unknown,
                "operator outside Table A.1 of ISO 32000-1",
            ),
            (q_rule, lexis.deep, "q nested deeper than 28"),
            (
                inline_rule,
                lexis.filters,
                "inline image filter is not allowed",
            ),
        ] {
            if let Some(span) = hit.first {
                cx.fail(
                    rule,
                    at(span),
                    format!("{what}; places in the stream: {}", hit.count),
                );
            }
        }
        if let Some(span) = lexis.refs.first {
            for (owner, own) in &listed.owners {
                if !own {
                    owners.entry(owner).or_insert((*target, span, listed.page));
                }
            }
        }
        t27(cx, *target, listed.page, lexis);
        if let Some(at) = lexis.scan.deep {
            for rule in t27_rules(number) {
                skipped.add(
                    rule,
                    || {
                        format!(
                            "content stream {}: nesting of arrays and dictionaries over the limit {} (byte {at})",
                            describe(*target),
                            content_depth(limits)
                        )
                    },
                    Cause::Engine,
                );
            }
        }
        match &lexis.halt {
            None => {}
            Some(Halt::Unpack(stop) | Halt::Failed(stop)) => {
                for rule in &lexical {
                    skipped.add(rule, || stop.reason.clone(), stop.cause);
                }
            }
            Some(Halt::Budget) => {
                for rule in &lexical {
                    skipped.add(
                        rule,
                        || "lexis of content streams: over the step cap".to_owned(),
                        Cause::Engine,
                    );
                }
            }
            Some(Halt::Broken) => {
                for rule in own_rules(number) {
                    skipped.add(
                        rule,
                        || {
                            format!(
                                "content stream {}: truncated token or operand",
                                describe(*target)
                            )
                        },
                        Cause::File,
                    );
                }
            }
        }
    }
    skipped.emit(cx);
    if !one {
        for (owner, (target, span, page)) in owners {
            let bases = pass
                .lexis
                .get(&target)
                .map(|lexis| lexis.bases.as_slice())
                .unwrap_or_default();
            let what = match owner {
                Owner::Page(_) => "page",
                Owner::Stream(_) => "stream",
                Owner::Font(_) => "Type 3 font",
            };
            cx.fail(
                "6.2.2-2",
                place(doc, target, page, bases, span),
                format!("{what} has no /Resources of its own, but the stream refers to resources"),
            );
        }
    }
}

/// Место находки: страница; поток (`ObjId`, у `/Contents` — страница); `span` — смещения
/// в склеенных байтах потока (части `/Contents` — через LF).
pub(crate) fn place(
    doc: &Document,
    target: Target,
    page: usize,
    bases: &[usize],
    span: Span,
) -> Place {
    let object = match target {
        Target::Contents(number) => doc
            .page(number)
            .and_then(Result::ok)
            .and_then(|page| page.id()),
        Target::Object(id) => Some(id),
    };
    Place {
        page: u32::try_from(page).ok(),
        object,
        span: Some(flat(bases, span.from)..flat(bases, span.to)),
        key: None,
    }
}

pub(crate) fn describe(target: Target) -> String {
    match target {
        Target::Contents(page) => format!("/Contents of page {page}"),
        Target::Object(id) => format!("{} {} R", id.num, id.r#gen),
    }
}

/// Т27 по итогу лексера потока: одна находка на правило и поток, первое место и число
/// мест (`file::values` — те же пороги для тел объектов).
fn t27(cx: &mut Ctx<'_>, target: Target, page: usize, lexis: &Lexis) {
    let one = cx.number == 1;
    let scan = &lexis.scan;
    let (ints, reals, strings, names) = if one {
        ("6.1.12-1", "6.1.12-2", "6.1.12-3", "6.1.12-4")
    } else {
        ("6.1.13-1", "6.1.13-2", "6.1.13-3", "6.1.13-4")
    };
    let max_string = if one { 65_535 } else { 32_767 };
    let big = |value: f64| {
        if one {
            value.abs() > 32_767.0
        } else {
            value.abs() > 3.403e38
        }
    };
    let small = |value: f64| !one && value != 0.0 && value.abs() < 1.175e-38;
    let mut found: Vec<(&str, Vec<usize>, &str)> = vec![
        (
            "6.1.6-1",
            scan.hex_odd.clone(),
            "odd number of digits in a hexadecimal string",
        ),
        (
            "6.1.6-2",
            scan.hex_bad.clone(),
            "character outside 0–9, A–F in a hexadecimal string",
        ),
        (
            ints,
            scan.int_bad.clone(),
            "integer outside [-2³¹, 2³¹ − 1]",
        ),
        (
            reals,
            scan.reals
                .iter()
                .filter(|(_, value)| big(*value))
                .map(|(at, _)| *at)
                .collect(),
            "real outside the limit",
        ),
        (
            strings,
            scan.strings
                .iter()
                .filter(|(_, length)| *length > max_string)
                .map(|(at, _)| *at)
                .collect(),
            "string longer than the limit",
        ),
        (
            names,
            scan.names.iter().map(|(at, _)| *at).collect(),
            "name longer than 127 bytes",
        ),
    ];
    if one {
        found.push((
            "6.1.12-5",
            scan.arrays.iter().map(|(at, _)| *at).collect(),
            "array longer than 8 191 elements",
        ));
        found.push((
            "6.1.12-6",
            scan.dicts.iter().map(|(at, _)| *at).collect(),
            "dictionary larger than 4 095 pairs",
        ));
    } else {
        found.push((
            "6.1.13-5",
            scan.reals
                .iter()
                .filter(|(_, value)| small(*value))
                .map(|(at, _)| *at)
                .collect(),
            "real closer to 0 than 1.175·10⁻³⁸",
        ));
    }
    let object = match target {
        Target::Contents(number) => cx
            .doc
            .page(number)
            .and_then(Result::ok)
            .and_then(|page| page.id()),
        Target::Object(id) => Some(id),
    };
    for (rule, offsets, what) in found {
        let Some(&first) = offsets.first() else {
            continue;
        };
        cx.fail(
            rule,
            Place {
                page: u32::try_from(page).ok(),
                object,
                span: Some(first..first + 1),
                key: None,
            },
            format!(
                "{what} in content stream {}; places: {}",
                describe(target),
                offsets.len()
            ),
        );
    }
}

/// Учёт работы вызова: остаток шагов и бюджет распаковки (`Ctx::budget`, `Ctx::work`).
pub(crate) struct Meter<'m> {
    pub budget: &'m mut u64,
    pub work: &'m mut Work,
}

impl Meter<'_> {
    fn spend(&mut self, steps: u64) -> bool {
        match self.budget.checked_sub(steps) {
            Some(left) => {
                *self.budget = left;
                true
            }
            None => {
                *self.budget = 0;
                false
            }
        }
    }

    /// Списать `bytes` распакованного с бюджета.
    fn charge(&mut self, bytes: usize) {
        *self.work = Work::new(self.work.left().saturating_sub(bytes));
    }
}

/// Перепись страниц, перечень потоков и их лексика (части `number`).
#[cfg(test)]
pub(crate) fn pass(doc: &Document, number: u8, limits: &Limits, meter: &mut Meter<'_>) -> Pass {
    timed(doc, number, Conformance::B, limits, meter, None)
}

/// Время одной страницы (бриф П3а-1а, проверка 5): проход — перепись с приёмником,
/// пополнение перечня, распаковка, записи с фактами, лексер Т27; база — перепись без
/// приёмника и записи `each_operator` без фактов по тем же потокам.
#[derive(Clone, Copy, Debug, Default)]
pub struct PageTime {
    /// Номер страницы с 1.
    pub page: usize,
    /// Потоков, впервые вошедших в перечень на странице.
    pub streams: usize,
    pub census: Duration,
    pub list: Duration,
    pub unpack: Duration,
    pub lex: Duration,
    pub t27: Duration,
    /// Разрешение имён Т53.
    pub names: Duration,
    pub base_census: Duration,
    pub base_ops: Duration,
}

impl PageTime {
    /// Проход страницы.
    pub fn ours(&self) -> Duration {
        self.census + self.list + self.unpack + self.lex + self.t27 + self.names
    }

    /// База страницы.
    pub fn base(&self) -> Duration {
        self.base_census + self.base_ops
    }

    fn keep_min(&mut self, other: &PageTime) {
        for (mine, theirs) in [
            (&mut self.census, other.census),
            (&mut self.list, other.list),
            (&mut self.unpack, other.unpack),
            (&mut self.lex, other.lex),
            (&mut self.t27, other.t27),
            (&mut self.names, other.names),
            (&mut self.base_census, other.base_census),
            (&mut self.base_ops, other.base_ops),
        ] {
            *mine = (*mine).min(theirs);
        }
    }
}

/// Время прохода документа (бриф П3а-1б, проверка 5): страницы прохода и базы, правила
/// П3а-1б по итогу прохода.
#[derive(Clone, Debug, Default)]
pub struct ContentTimes {
    pub pages: Vec<PageTime>,
    /// Правила П3а-1б (`graphics`) по итогу прохода, на файл.
    pub graphics: Duration,
    /// Правила П3а-2 (`color`) по итогу прохода, на файл (бриф П3а-2, проверка 5).
    pub color: Duration,
    /// Font judges of П3б (`fonts`) after the pass, per file (S1-60-P3b, K5).
    pub fonts: Duration,
}

/// Pass time over the pages of a document of part `part` (its number and level: S1-86, K5),
/// of the base and of the rules of П3а-1б and П3а-2: the best of three for each share (briefs
/// П3а-1а, П3а-1б and П3а-2, check 5). Limits are the defaults, as in `check`; rule findings
/// are dropped ([`Silent`]).
pub fn times(doc: &Document, part: &ifpdf_conform::Part) -> ContentTimes {
    let number = crate::parts::number(part).unwrap_or(2);
    let level = crate::parts::conformance(part);
    let limits = Limits::default();
    let mut best = ContentTimes::default();
    for round in 0..3 {
        let mut silent = Silent;
        let mut cx = Ctx {
            doc,
            number,
            level,
            out: &mut silent,
            budget: limits.ceiling.items,
            work: Work::new(usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX)),
            catalog: None,
            found: Found::default(),
            shape: Shape::default(),
            intent: None,
            nest: crate::checks::Nest::outer(&limits),
        };
        let mut meter = Meter {
            budget: &mut cx.budget,
            work: &mut cx.work,
        };
        let mut pages = Vec::new();
        let pass = timed(doc, number, level, &limits, &mut meter, Some(&mut pages));
        base(doc, &limits, &mut pages);
        let start = Instant::now();
        super::graphics::run(&mut cx, &pass);
        let graphics = start.elapsed();
        let start = Instant::now();
        super::color::run(&mut cx, &pass);
        let color = start.elapsed();
        let start = Instant::now();
        super::fonts::run(&mut cx, &pass);
        let fonts = start.elapsed();
        if round == 0 {
            best.pages = pages.into_iter().map(|(time, _)| time).collect();
            best.graphics = graphics;
            best.color = color;
            best.fonts = fonts;
        } else {
            for (kept, (time, _)) in best.pages.iter_mut().zip(&pages) {
                kept.keep_min(time);
            }
            best.graphics = best.graphics.min(graphics);
            best.color = best.color.min(color);
            best.fonts = best.fonts.min(fonts);
        }
    }
    best
}

/// База сравнения: перепись без приёмника и записи без фактов по потокам страницы.
fn base(doc: &Document, limits: &Limits, pages: &mut [(PageTime, Vec<Target>)]) {
    let options = Options {
        limits: limits.content,
        annotations: true,
        ..Options::default()
    };
    let Ok(read) = Interpreter::new(doc, options) else {
        return;
    };
    let interpreter = read.value;
    for (time, targets) in pages.iter_mut() {
        let Some(Ok(page)) = doc.page(time.page) else {
            continue;
        };
        let start = Instant::now();
        let _census = interpreter.census_measured(&page, &mut NoSink);
        time.base_census = start.elapsed();
        let start = Instant::now();
        for target in targets.iter() {
            let op_target = match target {
                Target::Contents(_) => OpTarget::Page(&page),
                Target::Object(id) => OpTarget::Stream(*id),
            };
            let _records = each_operator(doc, op_target, &mut |_| true);
        }
        time.base_ops = start.elapsed();
    }
}

/// Проход; `times` — время страниц и их новые потоки (проверка 5).
fn timed(
    doc: &Document,
    number: u8,
    level: Conformance,
    limits: &Limits,
    meter: &mut Meter<'_>,
    mut times: Option<&mut Vec<(PageTime, Vec<Target>)>>,
) -> Pass {
    let mut pass = Pass::default();
    // Level facts (S1-86, D4, D6): a level B pass keeps none of them.
    pass.fonts.keep_raw = level != Conformance::B;
    pass.fonts.keep_bare = level == Conformance::A;
    pass.marked.on = level == Conformance::A;
    let mut interpreter: Option<Interpreter<'_>> = None;
    for page_number in 1..=doc.page_count() {
        let page = match doc.page(page_number) {
            Some(Ok(page)) => page,
            Some(Err(error)) => {
                pass.cut.push((
                    page_number,
                    format!("page {page_number}: {}", error.kind.code()),
                    Cause::File,
                ));
                continue;
            }
            None => break,
        };
        let options = Options {
            limits: ifpdf_content::Limits {
                items: limits
                    .content
                    .items
                    .min(usize::try_from(*meter.budget).unwrap_or(usize::MAX)),
                decoded: limits.content.decoded.min(meter.work.left()),
                ..limits.content
            },
            annotations: true,
            ..Options::default()
        };
        if interpreter
            .as_ref()
            .is_none_or(|current| *current.options() != options)
        {
            interpreter = match Interpreter::new(doc, options) {
                Ok(read) => Some(read.value),
                Err(error) => {
                    pass.cut.push((
                        page_number,
                        format!("document layers: {}", error.kind.code()),
                        Cause::File,
                    ));
                    None
                }
            };
        }
        pass.marked.allowance = *meter.budget;
        pass.marked.steps = 0;
        let marks = pass.marked.on.then(|| {
            let parents = page.dict().get(b"StructParents").and_then(Object::as_int);
            Stack::new(doc, number, page.resources(), parents, &mut pass.marked)
        });
        let mut sink = Collect {
            marks,
            used: &mut pass.used,
            page: page_number,
            fresh: Vec::new(),
            seen: &mut pass.annotations,
            annotations: Vec::new(),
            painter: Painter {
                doc,
                number,
                page: page_number,
                page_resources: page.resources(),
                colors: &mut pass.colors,
                pending: Vec::new(),
                unselected: BTreeMap::new(),
                mask_depth: 0,
            },
            fonts: &mut pass.fonts,
        };
        let mut time = PageTime {
            page: page_number,
            ..PageTime::default()
        };
        let start = Instant::now();
        if let Some(interpreter) = &interpreter {
            let (outcome, spent) = interpreter.census_measured(&page, &mut sink);
            let steps = spent
                .operators
                .saturating_add(u64::try_from(spent.items).unwrap_or(u64::MAX));
            let paid = meter.spend(steps);
            meter.charge(spent.decoded);
            let _ = meter.spend(sink.marks.as_ref().map_or(0, |marks| marks.facts.steps));
            if let Err(error) = outcome {
                let cause = if error.kind == ErrorKind::Limit {
                    Cause::Engine
                } else {
                    Cause::File
                };
                pass.cut.push((
                    page_number,
                    format!(
                        "census of page {page_number}: {} ({error})",
                        error.kind.code()
                    ),
                    cause,
                ));
            } else if !paid {
                pass.cut.push((
                    page_number,
                    format!("page {page_number}: over the step cap"),
                    Cause::Engine,
                ));
            }
        }
        time.census = start.elapsed();
        let start = Instant::now();
        let Collect {
            fresh,
            annotations,
            painter,
            ..
        } = sink;
        let pending = painter.pending;
        let unselected = painter.unselected;
        let mut list = List {
            doc,
            number,
            page: page_number,
            streams: &mut pass.streams,
            used: &mut pass.used,
            colors: &mut pass.colors,
            fresh: Vec::new(),
        };
        let own = has_resources(page.dict());
        list.add(
            Target::Contents(page_number),
            Owner::Page(page_number),
            own,
            Kinds::CONTENTS,
        );
        for (category, key, value) in fresh {
            list.resource(category, key, &value);
        }
        for annotation in annotations {
            list.annotation(&annotation);
        }
        time.list = start.elapsed();
        // Т53: имена потока пополняют набор и перечень; новые потоки — в очередь этой же
        // страницы, каждый поток — раз.
        let mut queue: VecDeque<Target> = list.fresh.drain(..).collect();
        let mut lexed = Vec::new();
        while let Some(target) = queue.pop_front() {
            let mut lexis = lex_stream(doc, number, &page, target, limits, meter, &mut time);
            let start = Instant::now();
            list.names(&page, target, &mut lexis, meter);
            list.devices(&page, target, &mut lexis);
            queue.extend(list.fresh.drain(..));
            time.names += start.elapsed();
            pass.lexed += 1;
            pass.lexis.insert(target, lexis);
            lexed.push(target);
        }
        list.restore(&page, pending, &pass.lexis);
        list.unselected(unselected, &pass.lexis);
        time.streams = lexed.len();
        if let Some(times) = times.as_deref_mut() {
            times.push((time, lexed));
        }
    }
    pass
}

/// Приёмник переписи: найденные имена категорий Т3 и вошедшие аннотации страницы.
struct Collect<'s> {
    used: &'s mut BTreeMap<(Category, Key), Used>,
    page: usize,
    /// Новые в наборе на этой странице: категория, ключ, значение.
    fresh: Vec<(Category, Key, Value)>,
    /// Аннотации-объекты, уже вошедшие на этой или прежних страницах.
    seen: &'s mut BTreeSet<ObjId>,
    annotations: Vec<Value>,
    /// Факты цвета П3а-2.
    painter: Painter<'s>,
    /// Font facts of П3б.
    fonts: &'s mut FontFacts,
    /// Marked-content stack of a level A part.
    marks: Option<Stack<'s>>,
}

impl Sink for Collect<'_> {
    fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> Flow {
        if let Some(marks) = &mut self.marks
            && matches!(op.name, b"BMC" | b"BDC" | b"DP" | b"EMC")
        {
            let first = First {
                page: self.page,
                target: target_of(op.span.from.stream, self.page),
                span: op.span,
            };
            marks.operator(op.name, op.operands, first);
        }
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        let Some((value, _)) = lookup.found else {
            return;
        };
        if !matches!(
            lookup.category,
            Category::XObject
                | Category::Pattern
                | Category::Font
                | Category::ExtGState
                | Category::ColorSpace
                | Category::Shading
        ) {
            return;
        }
        // Поиск `/Default*` при подмене — не употребление по имени (Т61): подменившая
        // запись употреблена, только если подменила Device-цвет (`facts`).
        if lookup.category == Category::ColorSpace && DEFAULTS.contains(&lookup.name) {
            return;
        }
        let key = match value.id() {
            Some(id) => Key::Object(id),
            None => Key::Direct(value.holder(), lookup.name.to_vec()),
        };
        if lookup.category == Category::Font {
            self.fonts.looked_up(value, &key);
        }
        if !self.used.contains_key(&(lookup.category, key.clone())) {
            self.used.insert(
                (lookup.category, key.clone()),
                Used {
                    value: value.clone(),
                    page: self.page,
                },
            );
            self.fresh.push((lookup.category, key, value.clone()));
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Some(marks) = &mut self.marks {
            match scope {
                Scope::Page { .. } => {}
                Scope::Form { form, .. } => marks.enter(Some(form)),
                Scope::Pattern { pattern, .. } => marks.enter(Some(pattern)),
                Scope::Glyph { font, .. } => marks.enter(Some(font)),
                Scope::SoftMask { mask, .. } => marks.enter(Some(&mask.group)),
                Scope::Annotation { .. } => marks.enter(None),
            }
        }
        match scope {
            Scope::Annotation { annotation, .. } => {
                if annotation.id.is_none_or(|id| self.seen.insert(id)) {
                    self.annotations.push(annotation.value.clone());
                }
            }
            Scope::Page { group: Some(group) } => {
                let resources = self.painter.page_resources;
                let target = Target::Contents(self.page);
                self.painter
                    .group(&group.value, target, resources, self.used);
            }
            Scope::Form { form, group, .. } => self.painter.form(form, *group, self.used),
            Scope::SoftMask { mask, .. } => {
                self.painter.mask_depth += 1;
                if let Some(group) = mask.group.key(b"Group") {
                    let group = match group.object() {
                        Some(Object::Ref(id)) => self.painter.doc.value(*id).ok().flatten(),
                        _ => Some(group),
                    };
                    if let Some(group) = group {
                        self.painter.form_group(&mask.group, &group, self.used);
                    }
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if let Some(marks) = &mut self.marks
            && !matches!(scope, Scope::Page { .. })
        {
            marks.leave();
        }
        if let Scope::SoftMask { .. } = scope {
            self.painter.mask_depth = self.painter.mask_depth.saturating_sub(1);
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, glyphs } = &paint.kind
            && let Some(span) = paint.spans.first().copied()
        {
            let first = First {
                page: self.page,
                target: target_of(span.from.stream, self.page),
                span,
            };
            let covered = self.marks.as_ref().is_some_and(Stack::covered);
            self.fonts
                .show(font, glyphs, paint.state.text.render, first, covered);
        }
        self.painter.paint(paint, self.used);
        Flow::Continue
    }
}

/// Пополнение перечня потоков одной страницы.
struct List<'l> {
    doc: &'l Document,
    number: u8,
    page: usize,
    streams: &'l mut BTreeMap<Target, Listed>,
    /// Набор используемого: Т53 и узор-заливка пополняют его.
    used: &'l mut BTreeMap<(Category, Key), Used>,
    /// Факты цвета П3а-2: употребления объектов по именам потока.
    colors: &'l mut Colors,
    /// Потоки, впервые попавшие в перечень на этой странице, по порядку.
    fresh: Vec<Target>,
}

impl<'l> List<'l> {
    fn add(&mut self, target: Target, owner: Owner, own: bool, kind: Kinds) {
        let page = self.page;
        let listed = self.streams.entry(target).or_insert_with(|| Listed {
            page,
            owners: BTreeMap::new(),
            kinds: Kinds::default(),
        });
        if listed.owners.is_empty() {
            self.fresh.push(target);
        }
        listed.owners.insert(owner, own);
        listed.kinds.insert(kind);
    }

    /// Ресурс `value` категории `category` под именем `name` найден (перепись — через
    /// `Collect`, здесь — Т53 и узор-заливка): впервые — в набор и в перечень.
    fn found(&mut self, category: Category, name: &[u8], value: Value) {
        let key = match value.id() {
            Some(id) => Key::Object(id),
            None => Key::Direct(value.holder(), name.to_vec()),
        };
        if self.used.contains_key(&(category, key.clone())) {
            return;
        }
        self.used.insert(
            (category, key.clone()),
            Used {
                value: value.clone(),
                page: self.page,
            },
        );
        self.resource(category, key, &value);
    }

    /// Т53: имена потока `target` — в `/Resources` каждого владельца со своим ключом, без
    /// ключа — страницы (ISO 32000-2, 7.8.3); шаг бюджета на имя. Бюджет кончился —
    /// `Halt::Budget`; отказ чтения ресурсов — `Lexis::unresolved`.
    fn names(&mut self, page: &Page<'_>, target: Target, lexis: &mut Lexis, meter: &mut Meter<'_>) {
        let names = std::mem::take(&mut lexis.names);
        if names.is_empty() {
            return;
        }
        let Some(listed) = self.streams.get(&target) else {
            return;
        };
        let owners: Vec<(Owner, bool)> = listed
            .owners
            .iter()
            .map(|(owner, own)| (owner.clone(), *own))
            .collect();
        let mut done = BTreeSet::new();
        for (owner, own) in owners {
            let holder = match (&owner, own) {
                (Owner::Stream(id), true) => self.doc.value(*id).ok().flatten(),
                (Owner::Font(key), true) => self
                    .used
                    .get(&(Category::Font, key.clone()))
                    .map(|used| used.value.clone()),
                _ => None,
            };
            let own_resources = match &holder {
                Some(holder) => match Resources::of(self.doc, holder) {
                    Ok(read) => read.value,
                    Err(error) => {
                        lexis.unresolved.get_or_insert(Stop {
                            reason: format!(
                                "resources of stream {}: {}",
                                describe(target),
                                error.kind.code()
                            ),
                            cause: Cause::File,
                        });
                        continue;
                    }
                },
                None => None,
            };
            // Одни и те же ресурсы у двух владельцев — раз.
            if !done.insert(own_resources.as_ref().and_then(Resources::holder)) {
                continue;
            }
            let resources = own_resources.as_ref().unwrap_or(page.resources());
            for (category, name) in &names {
                if !meter.spend(1) {
                    lexis.halt.get_or_insert(Halt::Budget);
                    return;
                }
                match resources.lookup(*category, name) {
                    Ok(read) => {
                        if let Some(value) = read.value {
                            if matches!(
                                category,
                                Category::ColorSpace
                                    | Category::Shading
                                    | Category::XObject
                                    | Category::Pattern
                            ) {
                                let key = match value.id() {
                                    Some(id) => Key::Object(id),
                                    None => Key::Direct(value.holder(), name.clone()),
                                };
                                self.colors.use_object(
                                    self.doc,
                                    self.number,
                                    resources,
                                    (*category, key),
                                    target,
                                );
                            }
                            self.found(*category, name, value);
                        }
                    }
                    Err(error) => {
                        lexis.unresolved.get_or_insert(Stop {
                            reason: format!(
                                "name /{} of stream {}: {}",
                                String::from_utf8_lossy(name),
                                describe(target),
                                error.kind.code()
                            ),
                            cause: if error.kind == ErrorKind::Limit {
                                Cause::Engine
                            } else {
                                Cause::File
                            },
                        });
                    }
                }
            }
        }
    }

    /// Словари ресурсов потока `target` (Т61, как имена Т53): свой `/Resources` каждого
    /// владельца, без ключа — страницы; одинаковые — раз. Отказ чтения — в
    /// `Lexis::unresolved`, если передана лексика.
    fn resources_of(
        &self,
        page: &Page<'l>,
        target: Target,
        mut lexis: Option<&mut Lexis>,
    ) -> Vec<Resources<'l>> {
        let Some(listed) = self.streams.get(&target) else {
            return Vec::new();
        };
        let mut out: Vec<Resources<'l>> = Vec::new();
        for (owner, own) in &listed.owners {
            let holder = match (owner, *own) {
                (Owner::Stream(id), true) => self.doc.value(*id).ok().flatten(),
                (Owner::Font(key), true) => self
                    .used
                    .get(&(Category::Font, key.clone()))
                    .map(|used| used.value.clone()),
                _ => None,
            };
            let resources = match &holder {
                Some(holder) => match Resources::of(self.doc, holder) {
                    Ok(read) => read.value.unwrap_or_else(|| page.resources().clone()),
                    Err(error) => {
                        if let Some(lexis) = lexis.as_deref_mut() {
                            lexis.unresolved.get_or_insert(Stop {
                                reason: format!(
                                    "resources of stream {}: {}",
                                    describe(target),
                                    error.kind.code()
                                ),
                                cause: Cause::File,
                            });
                        }
                        continue;
                    }
                },
                None => page.resources().clone(),
            };
            let key = (resources.holder(), resources.id());
            if !out.iter().any(|seen| (seen.holder(), seen.id()) == key) {
                out.push(resources);
            }
        }
        out
    }

    /// Т60 (а): Device-операторы лексики потока `target` — Device-цвет потока или
    /// употреблённая запись `/Default*` его ресурсов (Т61).
    fn devices(&mut self, page: &Page<'l>, target: Target, lexis: &mut Lexis) {
        let device = lexis.device;
        if Family::ALL
            .iter()
            .all(|family| device.get(*family).count == 0)
        {
            return;
        }
        for resources in self.resources_of(page, target, Some(lexis)) {
            for family in Family::ALL {
                let hit = device.get(family);
                if hit.count > 0 {
                    self.colors.device_color(
                        self.doc,
                        self.number,
                        self.used,
                        self.page,
                        target,
                        &resources,
                        family,
                        *hit,
                    );
                }
            }
        }
    }

    /// Восстановление цвета, выбранного в другом потоке (бриф П3а-2, «Как», п. 2): в
    /// лексике потока выбора есть Device-оператор семейства, и узел равен записи
    /// `/Default*` потока рисования или потока выбора.
    fn restore(&mut self, page: &Page<'l>, pending: Vec<Pending>, lexes: &BTreeMap<Target, Lexis>) {
        for item in pending {
            if !lexes
                .get(&item.chosen)
                .is_some_and(|lexis| lexis.device.get(item.family).count > 0)
            {
                continue;
            }
            let entry_matches = |defaults: Option<&Defaults>| {
                defaults
                    .and_then(|defaults| defaults.entries.get(item.family).as_ref())
                    .is_some_and(|(_, entry)| same_as(&item.space, entry))
            };
            let mut equal = entry_matches(self.colors.defaults.get(&item.resources));
            if !equal {
                for resources in self.resources_of(page, item.chosen, None) {
                    let defaults = self
                        .colors
                        .defaults_of(self.doc, self.number, &resources)
                        .clone();
                    if entry_matches(Some(&defaults)) {
                        equal = true;
                        break;
                    }
                }
            }
            if equal {
                self.colors.restored(
                    self.used,
                    self.page,
                    item.target,
                    item.resources,
                    item.family,
                    item.hit,
                );
            }
        }
    }

    /// Device colour set in the painting stream (`Painter::unselected`): a place of Т60 (б)
    /// unless the lexis of the stream has a Device operator of the family, which then
    /// counted the selection (Т60 (а), Т85).
    fn unselected(
        &mut self,
        unselected: BTreeMap<(Target, ResKey, Family), Hit>,
        lexes: &BTreeMap<Target, Lexis>,
    ) {
        for ((target, resources, family), hit) in unselected {
            if lexes
                .get(&target)
                .is_some_and(|lexis| lexis.device.get(family).count > 0)
            {
                continue;
            }
            self.colors
                .restored(self.used, self.page, target, resources, family, hit);
        }
    }

    /// Поток-объект `object` (ссылка на поток) вида `kind`, владелец — он сам.
    fn stream_ref(&mut self, object: Option<&Object>, kind: Kinds) {
        let Some(Object::Ref(id)) = object else {
            return;
        };
        let Ok(Some(parsed)) = self.doc.get(*id) else {
            return;
        };
        if let Body::Stream(stream) = &parsed.body {
            let own = has_resources(&stream.dict);
            self.add(Target::Object(*id), Owner::Stream(*id), own, kind);
        }
    }

    /// Узор-заливка (`/PatternType 2`, ISO 32000-1, табл. 76): его `/ExtGState` — в набор,
    /// `/G` мягкой маски того — в перечень (Т46, Т50).
    fn shading_pattern(&mut self, value: &Value) {
        let Some(dict) = value.dict() else {
            return;
        };
        if self.int(dict.get(b"PatternType")) != Some(2) {
            return;
        }
        let Some(state) = value.key(b"ExtGState") else {
            return;
        };
        let state = match state.object() {
            Some(Object::Ref(id)) => match self.doc.value(*id) {
                Ok(Some(state)) => state,
                _ => return,
            },
            Some(Object::Null) | None => return,
            Some(_) => state,
        };
        self.found(Category::ExtGState, b"ExtGState", state);
    }

    /// Ресурс из набора используемого: форма, ячейка узора, `/CharProcs` Type 3, `/G`
    /// мягкой маски `ExtGState`.
    fn resource(&mut self, category: Category, key: Key, value: &Value) {
        match category {
            Category::Pattern if value.stream().is_none() => self.shading_pattern(value),
            Category::XObject | Category::Pattern => {
                let (Some(id), Some(stream)) = (value.id(), value.stream()) else {
                    return;
                };
                let dict = &stream.dict;
                let kind = match category {
                    Category::XObject => (self.name(dict.get(b"Subtype")).as_deref()
                        == Some(b"Form".as_slice()))
                    .then_some(Kinds::FORM),
                    _ => (self.int(dict.get(b"PatternType")) == Some(1)).then_some(Kinds::CELL),
                };
                if let Some(kind) = kind {
                    self.add(
                        Target::Object(id),
                        Owner::Stream(id),
                        has_resources(dict),
                        kind,
                    );
                }
            }
            Category::Font => {
                let Some(dict) = value.dict() else {
                    return;
                };
                if self.name(dict.get(b"Subtype")).as_deref() != Some(b"Type3".as_slice()) {
                    return;
                }
                let own = has_resources(dict);
                let Some(procs) = self.dict(dict.get(b"CharProcs")) else {
                    return;
                };
                for (_, glyph) in procs.iter() {
                    let Object::Ref(id) = glyph else {
                        continue;
                    };
                    if let Ok(Some(parsed)) = self.doc.get(*id)
                        && matches!(parsed.body, Body::Stream(_))
                    {
                        self.add(
                            Target::Object(*id),
                            Owner::Font(key.clone()),
                            own,
                            Kinds::GLYPH,
                        );
                    }
                }
            }
            Category::ExtGState => {
                let Some(dict) = value.dict() else {
                    return;
                };
                let Some(mask) = self.dict(dict.get(b"SMask")) else {
                    return;
                };
                self.stream_ref(mask.get(b"G"), Kinds::MASK);
            }
            _ => {}
        }
    }

    /// Вид аннотации: `/AP /N` — поток или словарь состояний (все).
    fn annotation(&mut self, annotation: &Value) {
        let Some(dict) = annotation.dict() else {
            return;
        };
        let Some(ap) = self.dict(dict.get(b"AP")) else {
            return;
        };
        let normal = ap.get(b"N");
        match self.dict(normal) {
            Some(states) => {
                for (_, state) in states.iter() {
                    self.stream_ref(Some(state), Kinds::APPEARANCE);
                }
            }
            None => self.stream_ref(normal, Kinds::APPEARANCE),
        }
    }

    /// Значение со снятой ссылкой (не поток).
    fn resolve(&self, object: Option<&Object>) -> Option<Object> {
        match object? {
            Object::Ref(id) => match &self.doc.get(*id).ok()??.body {
                Body::Object(object) => Some(object.clone()),
                Body::Stream(_) => None,
            },
            object => Some(object.clone()),
        }
    }

    fn name(&self, object: Option<&Object>) -> Option<Vec<u8>> {
        self.resolve(object)?.as_name().map(<[u8]>::to_vec)
    }

    fn int(&self, object: Option<&Object>) -> Option<i64> {
        self.resolve(object)?.as_int()
    }

    fn dict(&self, object: Option<&Object>) -> Option<Dict> {
        match self.resolve(object)? {
            Object::Dict(dict) => Some(dict),
            _ => None,
        }
    }
}

/// Свой ключ `/Resources` (`null` — как нет, ISO 32000-1 §7.3.9).
fn has_resources(dict: &Dict) -> bool {
    dict.get(b"Resources")
        .is_some_and(|object| !matches!(object, Object::Null))
}

/// Операторы содержимого: ISO 32000-1, прил. A, табл. A.1 (73).
const OPERATORS: [&[u8]; 73] = [
    b"b", b"B", b"b*", b"B*", b"BDC", b"BI", b"BMC", b"BT", b"BX", b"c", b"cm", b"CS", b"cs", b"d",
    b"d0", b"d1", b"Do", b"DP", b"EI", b"EMC", b"ET", b"EX", b"f", b"F", b"f*", b"G", b"g", b"gs",
    b"h", b"i", b"ID", b"j", b"J", b"K", b"k", b"l", b"m", b"M", b"MP", b"n", b"q", b"Q", b"re",
    b"RG", b"rg", b"ri", b"s", b"S", b"SC", b"sc", b"SCN", b"scn", b"sh", b"T*", b"Tc", b"Td",
    b"TD", b"Tf", b"Tj", b"TJ", b"TL", b"Tm", b"Tr", b"Ts", b"Tw", b"Tz", b"v", b"w", b"W", b"W*",
    b"y", b"'", b"\"",
];

/// Вложенность `q` (ISO 32000-1, прил. C, табл. C.1; Т43).
const SAVES: u64 = 28;

/// Имена пространств, которые не ресурсы (Т47): Device-имена и `Pattern` у `cs`/`CS`.
const DEVICE: [&[u8]; 4] = [b"DeviceGray", b"DeviceRGB", b"DeviceCMYK", b"Pattern"];

/// Имена `/CS` встроенного изображения, которые не ресурсы: Device-имена и сокращения
/// табл. 94 ISO 32000-1 (Т45, Т47).
const INLINE_SPACES: [&[u8]; 8] = [
    b"DeviceGray",
    b"DeviceRGB",
    b"DeviceCMYK",
    b"Indexed",
    b"G",
    b"RGB",
    b"CMYK",
    b"I",
];

/// Фильтры табл. 6 ISO 32000-1 и сокращения табл. 94, допустимые во встроенном
/// изображении ч.2/3 (ISO 19005-2, 6.1.10; Т45): всё, кроме LZW и Crypt.
const INLINE_FILTERS: [&[u8]; 14] = [
    b"ASCIIHexDecode",
    b"AHx",
    b"ASCII85Decode",
    b"A85",
    b"FlateDecode",
    b"Fl",
    b"RunLengthDecode",
    b"RL",
    b"CCITTFaxDecode",
    b"CCF",
    b"DCTDecode",
    b"DCT",
    b"JBIG2Decode",
    b"JPXDecode",
];

/// Распаковка и лексика одного потока перечня.
fn lex_stream(
    doc: &Document,
    number: u8,
    page: &Page<'_>,
    target: Target,
    limits: &Limits,
    meter: &mut Meter<'_>,
    time: &mut PageTime,
) -> Lexis {
    let start = Instant::now();
    let mut lexis = Lexis::default();
    let ceiling = limits
        .content
        .decoded
        .min(ifpdf_content::Limits::default().decoded);
    let mut bytes = Vec::new();
    let mut decoded = 0usize;
    match target {
        Target::Contents(_) => {
            let parts = match page.contents() {
                Ok(read) => read.value,
                Err(error) => {
                    lexis.halt = Some(Halt::Failed(Stop {
                        reason: format!("/Contents: {}", error.kind.code()),
                        cause: Cause::File,
                    }));
                    return lexis;
                }
            };
            for (index, part) in parts.iter().enumerate() {
                let (Some(id), Some(stream)) = (part.id(), part.stream()) else {
                    continue;
                };
                if index > 0 {
                    bytes.push(b'\n');
                }
                lexis.bases.push(bytes.len());
                match unpack(doc, meter.work, id, stream, ceiling - decoded) {
                    Ok(data) => {
                        decoded += data.len();
                        bytes.extend_from_slice(&data);
                    }
                    Err(stop) => {
                        lexis.halt = Some(Halt::Unpack(stop));
                        return lexis;
                    }
                }
            }
        }
        Target::Object(id) => {
            let parsed = match doc.get(id) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => return lexis,
                Err(error) => {
                    lexis.halt = Some(Halt::Failed(Stop {
                        reason: format!("object {} {}: {}", id.num, id.r#gen, error.kind.code()),
                        cause: Cause::File,
                    }));
                    return lexis;
                }
            };
            let Body::Stream(stream) = &parsed.body else {
                return lexis;
            };
            lexis.bases.push(0);
            match unpack(doc, meter.work, id, stream, ceiling) {
                Ok(data) => {
                    decoded = data.len();
                    bytes = data;
                }
                Err(stop) => {
                    lexis.halt = Some(Halt::Unpack(stop));
                    return lexis;
                }
            }
        }
    }
    time.unpack += start.elapsed();
    let start = Instant::now();
    // Распаковка `each_operator` — тот же объём ещё раз; её бюджет свой, поэтому остаток
    // вызова проверяется до неё (ревью диффа П3а-1а, п. 4).
    if meter.work.left() < decoded {
        lexis.halt = Some(Halt::Unpack(Stop {
            reason: format!(
                "content stream {}: repeated decompression over the call budget",
                describe(target)
            ),
            cause: Cause::Engine,
        }));
        return lexis;
    }
    meter.charge(decoded);
    let op_target = match target {
        Target::Contents(_) => OpTarget::Page(page),
        Target::Object(id) => OpTarget::Stream(id),
    };
    let mut walk = Walk {
        number,
        depth: 0,
        skips: Vec::new(),
        last_end: 0,
        out_of_budget: false,
    };
    let result = each_operator(doc, op_target, &mut |record| {
        if !meter.spend(1) {
            walk.out_of_budget = true;
            return false;
        }
        walk.record(&mut lexis, &record);
        true
    });
    let mut bi_after = None;
    match result {
        Ok(()) if walk.out_of_budget => lexis.halt = Some(Halt::Budget),
        Ok(()) => {}
        Err(error) if error.kind == ErrorKind::Unsupported => {
            lexis.halt = Some(Halt::Broken);
            bi_after = Some(walk.last_end);
        }
        Err(error) => {
            let cause = if error.kind == ErrorKind::Limit {
                Cause::Engine
            } else {
                Cause::File
            };
            lexis.halt = Some(Halt::Failed(Stop {
                reason: format!("stream operators: {}", error.kind.code()),
                cause,
            }));
        }
    }
    time.lex += start.elapsed();
    if matches!(lexis.halt, None | Some(Halt::Broken)) {
        let start = Instant::now();
        lexis.scan = lex::content(&bytes, &walk.skips, bi_after, content_depth(limits));
        time.t27 += start.elapsed();
    }
    lexis
}

/// Состояние обхода записей одного потока.
struct Walk {
    number: u8,
    /// Глубина `q` (Т43): лишний `Q` ниже 0 не опускает.
    depth: u64,
    /// Хвосты `ID…EI` в склеенных байтах — для лексера Т27.
    skips: Vec<Range<usize>>,
    /// Конец последней записи в склеенных байтах.
    last_end: usize,
    out_of_budget: bool,
}

impl Walk {
    fn record(&mut self, lexis: &mut Lexis, record: &OpRecord) {
        lexis.records += 1;
        let span = record.span;
        let name = record.name.as_slice();
        let end = flat(&lexis.bases, span.to);
        self.last_end = end;
        if !OPERATORS.contains(&name) {
            lexis.unknown.add(span);
        }
        match name {
            b"q" => {
                self.depth += 1;
                if self.depth > SAVES {
                    lexis.deep.add(span);
                }
            }
            b"Q" => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        if references(name, &record.operands) {
            lexis.refs.add(span);
        }
        if let Some((category, resource)) = resource_name(name, &record.operands) {
            lexis.names.insert((category, resource.to_vec()));
        }
        if let Some(family) = device_operator(name, &record.operands) {
            lexis.device.get_mut(family).add(span);
        }
        if name == b"ri"
            && let Some(intent) = record.operands.first()
            && !intent.as_name().is_some_and(|name| INTENTS.contains(&name))
        {
            lexis.intent.add(span);
        }
        if let Some(inline) = &record.inline {
            self.skips.push(end.saturating_sub(inline.tail.len())..end);
            if let Some(dict) = &inline.dict {
                if inline_space(dict) {
                    lexis.refs.add(span);
                }
                if !filters_allowed(dict, self.number) {
                    lexis.filters.add(span);
                }
                inline_color(dict, lexis, span);
                inline_keys(dict, self.number, lexis, span);
            }
        }
    }
}

/// Смещение места в склеенных байтах потока.
fn flat(bases: &[usize], pos: Pos) -> usize {
    let offset = usize::try_from(pos.offset).unwrap_or(usize::MAX);
    match pos.stream {
        StreamRef::Contents { part, .. } => usize::try_from(part)
            .ok()
            .and_then(|part| bases.get(part))
            .copied()
            .unwrap_or(0)
            .saturating_add(offset),
        StreamRef::Object(_) => offset,
    }
}

/// Операнд-имя ресурса у оператора (Т47).
fn references(name: &[u8], operands: &[Object]) -> bool {
    let named = |index: usize| operands.get(index).and_then(Object::as_name);
    match name {
        b"Tf" | b"Do" | b"gs" | b"sh" => named(0).is_some(),
        b"cs" | b"CS" => named(0).is_some_and(|space| !DEVICE.contains(&space)),
        b"scn" | b"SCN" => operands.last().and_then(Object::as_name).is_some(),
        b"BDC" | b"DP" => named(1).is_some(),
        _ => false,
    }
}

/// Т53: категория и имя ресурса у оператора — `gs`, `Do`, `Tf` (первый операнд),
/// `scn`/`SCN` (последний операнд-имя — узор); П3а-2 — `cs`/`CS` с именем ресурса
/// `/ColorSpace`, `sh` (Т60 (а)).
fn resource_name<'o>(name: &[u8], operands: &'o [Object]) -> Option<(Category, &'o [u8])> {
    let (category, operand) = match name {
        b"gs" => (Category::ExtGState, operands.first()),
        b"Do" => (Category::XObject, operands.first()),
        b"Tf" => (Category::Font, operands.first()),
        b"scn" | b"SCN" => (Category::Pattern, operands.last()),
        b"sh" => (Category::Shading, operands.first()),
        b"cs" | b"CS" => {
            let space = operands.first()?.as_name()?;
            return (!DEVICE.contains(&space)).then_some((Category::ColorSpace, space));
        }
        _ => return None,
    };
    Some((category, operand?.as_name()?))
}

/// Т60 (а): семейство Device-оператора — `G`/`g`, `RG`/`rg`, `K`/`k`, `CS`/`cs` с
/// Device-именем.
fn device_operator(name: &[u8], operands: &[Object]) -> Option<Family> {
    match name {
        b"G" | b"g" => Some(Family::Gray),
        b"RG" | b"rg" => Some(Family::Rgb),
        b"K" | b"k" => Some(Family::Cmyk),
        b"CS" | b"cs" => device_family(operands.first()?.as_name()?, false),
        _ => None,
    }
}

/// Т60 (а): `/CS` встроенного изображения — Device-имя или сокращение (и база
/// встроенного Indexed) — Device-цвет потока; имя ресурса — в имена Т53.
fn inline_color(dict: &Dict, lexis: &mut Lexis, span: Span) {
    for space in inline_values(dict, b"CS", b"ColorSpace") {
        let name = match space {
            Object::Array(items)
                if items
                    .first()
                    .and_then(Object::as_name)
                    .is_some_and(|family| family == b"I" || family == b"Indexed") =>
            {
                items.get(1).and_then(Object::as_name)
            }
            space => space.as_name(),
        };
        let Some(name) = name else {
            continue;
        };
        match device_family(name, true) {
            Some(family) => lexis.device.get_mut(family).add(span),
            None if !INLINE_SPACES.contains(&name) => {
                lexis.names.insert((Category::ColorSpace, name.to_vec()));
            }
            None => {}
        }
    }
}

/// Намерения табл. 70 ISO 32000-1 (ISO 19005-2, 6.2.6; ч.1 — 6.2.9).
pub(crate) const INTENTS: [&[u8]; 4] = [
    b"RelativeColorimetric",
    b"AbsoluteColorimetric",
    b"Perceptual",
    b"Saturation",
];

/// Биты компоненты изображения части `number` (ISO 19005-2, 6.2.8; ч.1 — 6.2.4, без 16).
pub(crate) fn bits_allowed(number: u8, bits: i64) -> bool {
    matches!(bits, 1 | 2 | 4 | 8) || (number != 1 && bits == 16)
}

/// Значения ключа встроенного изображения: сокращение и полное имя (Т45), без `null`.
fn inline_values<'d>(dict: &'d Dict, short: &[u8], long: &[u8]) -> Vec<&'d Object> {
    [short, long]
        .into_iter()
        .filter_map(|key| dict.get(key))
        .filter(|object| !matches!(object, Object::Null))
        .collect()
}

/// Ключи встроенного изображения П3а-1б: `/Intent`, `/I`, `/BPC` при `/IM`, ч.1 — `/F`
/// с JPXDecode.
fn inline_keys(dict: &Dict, number: u8, lexis: &mut Lexis, span: Span) {
    if inline_values(dict, b"Intent", b"Intent")
        .into_iter()
        .any(|intent| !intent.as_name().is_some_and(|name| INTENTS.contains(&name)))
    {
        lexis.intent.add(span);
    }
    if inline_values(dict, b"I", b"Interpolate")
        .into_iter()
        .any(|value| !matches!(value, Object::Bool(false)))
    {
        lexis.interpolate.add(span);
    }
    let mask = inline_values(dict, b"IM", b"ImageMask")
        .into_iter()
        .any(|value| matches!(value, Object::Bool(true)));
    let bits = inline_values(dict, b"BPC", b"BitsPerComponent");
    if mask {
        if bits.into_iter().any(|value| value.as_int() != Some(1)) {
            lexis.mask_bits.add(span);
        }
    } else if bits.into_iter().any(|value| {
        !value
            .as_int()
            .is_some_and(|bits| bits_allowed(number, bits))
    }) {
        lexis.bits.add(span);
    }
    if number == 1
        && inline_values(dict, b"F", b"Filter")
            .into_iter()
            .any(|filter| match filter {
                Object::Array(items) => items
                    .iter()
                    .any(|item| item.as_name() == Some(b"JPXDecode")),
                filter => filter.as_name() == Some(b"JPXDecode"),
            })
    {
        lexis.jpx.add(span);
    }
}

/// `/CS` (`/ColorSpace`) встроенного изображения — имя ресурса (Т45, Т47).
fn inline_space(dict: &Dict) -> bool {
    [b"CS".as_slice(), b"ColorSpace"].iter().any(|key| {
        dict.get(key)
            .and_then(Object::as_name)
            .is_some_and(|space| !INLINE_SPACES.contains(&space))
    })
}

/// Фильтры встроенного изображения допустимы в части `number` (Т45): ч.1 — всё, кроме
/// LZW; ч.2/3 — только фильтры табл. 6 ISO 32000-1, кроме LZW и Crypt.
fn filters_allowed(dict: &Dict, number: u8) -> bool {
    let allowed = |name: &[u8]| {
        if number == 1 {
            name != b"LZW" && name != b"LZWDecode"
        } else {
            INLINE_FILTERS.contains(&name)
        }
    };
    let one = |object: &Object| match object {
        Object::Name(_) => object.as_name().is_some_and(allowed),
        _ => number == 1,
    };
    [b"F".as_slice(), b"Filter"]
        .iter()
        .all(|key| match dict.get(key) {
            None | Some(Object::Null) => true,
            Some(Object::Array(items)) => items.iter().all(one),
            Some(object) => one(object),
        })
}

#[cfg(test)]
mod tests;
