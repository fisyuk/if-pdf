//! Обходы правил по видам (бриф S1-60, Принцип (г), Т3). Правило подаёт находку через
//! [`Collector`]: находки правил, которые в этой проверке не идут, механизм отбрасывает.
//!
//! - [`file`] — устройство файла и тела из всех секций xref (байтовые правила и пределы
//!   объектов, строки 1–5, 8, 10 `requirements.md`);
//! - [`objects`] — словарные правила по достижимому от каталога и трейлера (строки 6, 7,
//!   9, 12, 15, 36–43, 49–51); его обход `reachable()` собирает и потоки метаданных,
//!   словари с `/EF` и массивы `/AF` для [`xmp`] и [`embedded`] (второго обхода нет);
//! - [`xmp`] — потоки метаданных, пакет каталога, `/Info` ↔ XMP, `pdfaid` (строки 44, 46,
//!   47; П2а);
//! - [`embedded`] — вложенные файлы (строка 48; П2а);
//! - [`schemas`] — описания расширений XMP и их индексы (строка 45; П2б-1);
//! - [`encoding`] — кодировка пакета по байтам (Т38; правило — П2б-2);
//! - [`content`] — проход содержимого: набор используемого, перечень потоков и их лексика
//!   (Т3, Т27, Т43, Т45–Т47; П3а-1а);
//! - [`graphics`] — словари графики по итогу прохода (Т44, Т50–Т53; П3а-1б).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_conform::{Cause, Collector, Error, Level, Limits, Part, Place, Scope};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object, Parsed, Stream};
use ifpdf_model::Document;

use crate::parts::Conformance;

mod color;
mod content;
mod embedded;
mod encoding;
mod file;
pub(crate) mod fonts;
mod graphics;
mod lex;
mod marked;
mod nested;
pub(crate) mod objects;
mod properties;
mod schemas;
mod structure;
mod unicode;
mod xmp;

pub use content::{ContentTimes, PageTime, times};
pub(crate) use nested::Nest;

/// Обходы части `part` по видам `scopes`.
pub(crate) fn run(
    doc: &Document,
    part: &'static Part,
    scopes: &[Scope],
    limits: &Limits,
    out: &mut Collector,
) -> Result<(), Error> {
    run_at(doc, part, scopes, limits, out, Nest::outer(limits))
}

/// [`run`] for a document at the place `nest` among nested checks (`checks/nested.rs`).
fn run_at(
    doc: &Document,
    part: &'static Part,
    scopes: &[Scope],
    limits: &Limits,
    out: &mut Collector,
    nest: Nest,
) -> Result<(), Error> {
    let Some(number) = crate::parts::number(part) else {
        return Ok(());
    };
    // The outer document spends the limits of the call; a nested one takes the budget of
    // the nested checks and returns the rest (`checks/nested.rs`, T137).
    let (budget, decoded) = if nest.depth == 0 {
        (
            limits.ceiling.items,
            usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX),
        )
    } else {
        nest.take()
    };
    let mut cx = Ctx {
        doc,
        number,
        level: crate::parts::conformance(part),
        out,
        budget,
        work: Work::new(decoded),
        catalog: None,
        found: Found::default(),
        shape: Shape::default(),
        intent: None,
        nest,
    };
    if scopes.contains(&Scope::Bytes) || scopes.contains(&Scope::Objects) {
        file::run(&mut cx, limits);
    }
    if scopes.contains(&Scope::Objects) {
        objects::run(&mut cx);
        xmp::objects(&mut cx);
        embedded::run(&mut cx);
        if cx.level == Conformance::A {
            structure::run(&mut cx);
        }
    }
    if scopes.contains(&Scope::Document) {
        xmp::document(&mut cx);
    }
    if scopes.contains(&Scope::Content) {
        content::run(&mut cx, limits);
    }
    xmp::shape_note(&mut cx);
    if cx.nest.depth > 0 {
        cx.nest.put(cx.budget, cx.work.left());
    }
    Ok(())
}

/// Что собрал обход достижимого (`objects::reachable`) для правил П2а.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// Обход оборван или объект в нём не разобран: причина и вид для `unchecked`.
    pub cut: Option<(String, Cause)>,
    /// Потоки-значения `/Metadata` достижимых словарей (номер объекта).
    pub metadata: BTreeSet<ObjId>,
    /// Словари с `/EF`: владелец (косвенный объект, где лежит словарь), номер самого
    /// словаря (если он косвенный), копия словаря и признак «элемент массива `/AF`».
    pub specs: Vec<Spec>,
    /// Номера объектов — элементы массивов `/AF`.
    pub associated: BTreeSet<ObjId>,
    /// Массивы `/AF` по ссылке: разбираются после обхода.
    pub af_arrays: BTreeSet<ObjId>,
    /// Номера объектов на месте спецификации файла (Т33): значения дерева
    /// `/EmbeddedFiles`, `/FS` аннотаций `FileAttachment`.
    pub placed: BTreeSet<ObjId>,
    /// `/FS` по ссылке у словарей с `/Subtype` по ссылке: номер `/Subtype` и номер `/FS` —
    /// тип разыменовывается после обхода (Т33). Прямой словарь `/FS` — `Spec::placed_if`.
    pub fs_by_ref: Vec<(ObjId, ObjId)>,
}

/// Словарь спецификации файла с `/EF`.
#[derive(Debug)]
pub(crate) struct Spec {
    pub owner: ObjId,
    pub id: Option<ObjId>,
    pub dict: Dict,
    /// Прямой словарь — элемент прямого массива `/AF`.
    pub direct_af: bool,
    /// Прямой словарь на месте спецификации (Т33): значение дерева `/EmbeddedFiles` или
    /// `/FS` аннотации `FileAttachment`.
    pub placed: bool,
    /// Прямой словарь — `/FS` словаря с `/Subtype` по ссылке (номер `/Subtype`): на месте,
    /// если ссылка ведёт на имя `FileAttachment`; разбирается после обхода.
    pub placed_if: Option<ObjId>,
}

/// Правильность пакета (6.6.2.1-4; ч.1 — 6.7.9-1) — для заметки `pdfa.rdf_shape`.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    pub checked: bool,
    pub violated: bool,
}

/// Распаковка не удалась: причина и вид для `unchecked`.
#[derive(Debug)]
pub(crate) struct Stop {
    pub reason: String,
    pub cause: Cause,
}

/// Приёмник находок обходов: сборщик проверки [`Collector`] или [`Silent`] замера
/// времени (бриф П3а-1б, проверка 5) — сборщика вне `ifpdf-conform` не построить.
pub(crate) trait Out {
    /// Идёт ли правило `rule` в этой проверке.
    fn wants(&self, rule: &str) -> bool;
    fn finding(&mut self, rule: &'static str, level: Level, place: Place, text: String);
    fn unchecked(&mut self, rule: &'static str, reason: String, cause: Cause);
    fn note(&mut self, code: &'static str, text: String);
}

impl Out for Collector {
    fn wants(&self, rule: &str) -> bool {
        Collector::wants(self, rule)
    }

    fn finding(&mut self, rule: &'static str, level: Level, place: Place, text: String) {
        Collector::finding(self, rule, level, place, text);
    }

    fn unchecked(&mut self, rule: &'static str, reason: String, cause: Cause) {
        Collector::unchecked(self, rule, reason, cause);
    }

    fn note(&mut self, code: &'static str, text: String) {
        Collector::note(self, code, text);
    }
}

/// Глушитель замера времени: все правила идут, находки и «не проверено» отбрасываются.
pub(crate) struct Silent;

impl Out for Silent {
    fn wants(&self, _rule: &str) -> bool {
        true
    }

    fn finding(&mut self, _rule: &'static str, _level: Level, _place: Place, _text: String) {}

    fn unchecked(&mut self, _rule: &'static str, _reason: String, _cause: Cause) {}

    fn note(&mut self, _code: &'static str, _text: String) {}
}

/// Состояние проверки: документ, номер части и приёмник находок.
pub(crate) struct Ctx<'a> {
    pub doc: &'a Document,
    /// Номер части 1–3 (префикс id `pdfa<n>:`).
    pub number: u8,
    /// Conformance level of the part (S1-86, D2).
    pub level: Conformance,
    pub out: &'a mut dyn Out,
    /// Остаток общего бюджета шагов словарного прохода (`Limits::ceiling.items`).
    pub budget: u64,
    /// Общий бюджет распаковки проверки (`Limits::ceiling.decoded`): профили ICC,
    /// потоки метаданных, вложенные файлы.
    pub work: Work,
    /// Пакет каталога: разбирается один раз на проверку (строки 44, 46, 47).
    pub catalog: Option<Arc<xmp::Catalog>>,
    pub found: Found,
    pub shape: Shape,
    /// PDF/A OutputIntent для правил цвета (Т62): разбор `intents()` этапа объектов или,
    /// без него, тот же разбор без находок П1 (`color`).
    pub intent: Option<Intent>,
    /// Place among nested checks (6.8-5): depth, opened nested files, the outer limits.
    pub nest: Nest,
}

/// PDF/A OutputIntent (Т62): запись `/OutputIntents` с `/S /GTS_PDFA1` и
/// `DestOutputProfile`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Intent {
    /// Нет.
    Absent,
    /// Модель — поле пространства заголовка профиля.
    Model([u8; 4]),
    /// Есть, профиль не читается: причина и вид.
    Unreadable(String, Cause),
}

/// Значение после разыменования ссылки: прямое — по заимствованию, косвенное — разобранный
/// объект хранилища. Копии нет: объект, общий для N владельцев, N раз не клонируется.
#[derive(Clone, Debug)]
pub(crate) enum Got<'a> {
    Direct(&'a Object),
    Held(Arc<Parsed>),
}

impl Got<'_> {
    /// Значение; у потока — `None`.
    pub fn object(&self) -> Option<&Object> {
        match self {
            Got::Direct(object) => Some(object),
            Got::Held(parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
        }
    }

    pub fn stream(&self) -> Option<&Stream> {
        match self {
            Got::Held(parsed) => match &parsed.body {
                Body::Stream(stream) => Some(stream),
                Body::Object(_) => None,
            },
            Got::Direct(_) => None,
        }
    }

    /// Словарь-значение (не словарь потока).
    pub fn dict(&self) -> Option<&Dict> {
        self.object().and_then(Object::as_dict)
    }

    /// Словарь-значение или словарь потока.
    pub fn any_dict(&self) -> Option<&Dict> {
        self.dict()
            .or_else(|| self.stream().map(|stream| &stream.dict))
    }

    pub fn array(&self) -> Option<&[Object]> {
        match self.object() {
            Some(Object::Array(items)) => Some(items),
            _ => None,
        }
    }

    pub fn name(&self) -> Option<&[u8]> {
        self.object().and_then(Object::as_name)
    }

    pub fn string(&self) -> Option<&[u8]> {
        match self.object() {
            Some(Object::Str(bytes)) => Some(bytes),
            _ => None,
        }
    }

    pub fn int(&self) -> Option<i64> {
        self.object().and_then(Object::as_int)
    }

    pub fn number(&self) -> Option<f64> {
        match self.object() {
            Some(Object::Int(value)) => Some(*value as f64),
            Some(Object::Real(real)) => Some(real.value()),
            _ => None,
        }
    }

    /// Вес значения за ссылкой — цена его полного прохода или копии: байты строки и
    /// имени, элементы массива и словаря. У прямого значения — 0: его проход уже оплачен
    /// проходом владельца.
    pub fn weight(&self) -> u64 {
        match self {
            Got::Direct(_) => 0,
            Got::Held(parsed) => match &parsed.body {
                Body::Object(Object::Str(bytes)) => bytes.len().max(1) as u64,
                Body::Object(Object::Name(name)) => name.as_bytes().len().max(1) as u64,
                _ => parsed.items.max(1) as u64,
            },
        }
    }
}

/// Предел длины «короткого массива» ([`Ctx::numbers`]): бокс, `/Rect`, `/ByteRange`.
const SHORT: usize = 8;

impl Ctx<'_> {
    /// id правила `pdfa<n>:<tail>` этой части; правила нет в таблице — `None`.
    pub fn id(&self, tail: &str) -> Option<&'static str> {
        crate::entry(&format!("pdfa{}:{tail}", self.number)).map(|entry| entry.rule.id)
    }

    /// Списать `steps` шагов с общего бюджета; не хватило — `false` (бюджет обнулён).
    pub fn spend(&mut self, steps: u64) -> bool {
        match self.budget.checked_sub(steps) {
            Some(left) => {
                self.budget = left;
                true
            }
            None => {
                self.budget = 0;
                false
            }
        }
    }

    /// Бюджет кончился: правила `rules` — «не проверено» (`Engine`).
    pub fn exhausted(&mut self, rules: &[&str], what: &str) {
        for rule in rules {
            self.unchecked(rule, format!("{what}: over the step cap"), Cause::Engine);
        }
    }

    /// Нарушение правила `tail`.
    pub fn fail(&mut self, tail: &str, place: Place, text: impl Into<String>) {
        if let Some(id) = self.id(tail) {
            self.out.finding(id, Level::Error, place, text.into());
        }
    }

    /// Правило `tail` на этом файле не решилось.
    pub fn unchecked(&mut self, tail: &str, reason: impl Into<String>, cause: Cause) {
        if let Some(id) = self.id(tail) {
            self.out.unchecked(id, reason.into(), cause);
        }
    }

    /// Разыменовать `object` (не ссылку — как есть). Объекта нет — `None`; битый объект —
    /// `unchecked` (`File`) по правилам `rules` с кодом чтения, итог `None`.
    pub fn read<'o>(&mut self, object: &'o Object, rules: &[&str]) -> Option<Got<'o>> {
        let Object::Ref(id) = object else {
            return Some(Got::Direct(object));
        };
        self.load(*id, rules)
    }

    /// Косвенный объект `id`; нет — `None`, битый — `unchecked` по `rules`.
    pub fn load<'o>(&mut self, id: ObjId, rules: &[&str]) -> Option<Got<'o>> {
        match self.doc.get(id) {
            Ok(Some(parsed)) => Some(Got::Held(parsed)),
            Ok(None) => None,
            Err(error) => {
                let reason = format!(
                    "object {} {}: {} ({error})",
                    id.num,
                    id.r#gen,
                    error.kind.code()
                );
                for rule in rules {
                    self.unchecked(rule, reason.clone(), Cause::File);
                }
                None
            }
        }
    }

    /// Значение ключа `key` со снятой ссылкой — единый путь чтения скаляров и коротких
    /// массивов: `/F 5 0 R` читается как `/F 2`. Ключа нет, ссылка на отсутствующий
    /// объект или `null` — `None` (ISO 32000-1, 7.3.9: `null` равен отсутствию ключа;
    /// 7.3.10: ссылка на отсутствующий объект — `null`). Битый объект — `unchecked` по
    /// `rules`.
    pub fn value<'d>(&mut self, dict: &'d Dict, key: &[u8], rules: &[&str]) -> Option<Got<'d>> {
        let got = self.read(dict.get(key)?, rules)?;
        match got.object() {
            Some(Object::Null) => None,
            _ => Some(got),
        }
    }

    /// Числа короткого массива ключа `key` (бокс, `/Rect`, `/ByteRange`): массив и его
    /// элементы — со снятой ссылкой, нечисловые элементы пропущены. Ключа нет или значение
    /// не массив — `None`; массив длиннее [`SHORT`] — пустой список (не четвёрка чисел).
    pub fn numbers(&mut self, dict: &Dict, key: &[u8], rules: &[&str]) -> Option<Vec<Object>> {
        let got = self.value(dict, key, rules)?;
        let items = got.array()?;
        if items.len() > SHORT {
            return Some(Vec::new());
        }
        let mut numbers = Vec::with_capacity(items.len());
        for item in items {
            if let Some(item) = self.read(item, rules)
                && let Some(number @ (Object::Int(_) | Object::Real(_))) = item.object()
            {
                numbers.push(number.clone());
            }
        }
        Some(numbers)
    }

    /// Распаковать поток `stream` (объект `id`) в счёт общего бюджета, не больше `cap`
    /// байт. Бюджет или предел — `Engine`; ошибка фильтра и фильтр изображения — `File`.
    /// Один раз на объект в каждой роли: потоки метаданных и вложенные файлы собраны
    /// множествами `Found`; поток в двух ролях (`/Metadata` и `/EF`) распаковывается в
    /// каждой — в счёт того же бюджета `work`.
    pub fn unpack(&mut self, id: ObjId, stream: &Stream, cap: usize) -> Result<Vec<u8>, Stop> {
        unpack(self.doc, &mut self.work, id, stream, cap)
    }

    /// Списать вес значения за ссылкой перед его полным проходом или копией; бюджет
    /// кончился — правила `rules` «не проверено», итог `false`.
    pub fn charge(&mut self, got: &Got<'_>, rules: &[&str], what: &str) -> bool {
        if self.spend(got.weight()) {
            return true;
        }
        self.exhausted(rules, what);
        false
    }
}

/// [`Ctx::unpack`] без контекста: в счёт бюджета `work` (проход содержимого ведёт свой
/// учёт и в модульных тестах живёт без сборщика находок).
pub(crate) fn unpack(
    doc: &Document,
    work: &mut Work,
    id: ObjId,
    stream: &Stream,
    cap: usize,
) -> Result<Vec<u8>, Stop> {
    let budget = cap.min(work.left());
    let mut bytes = Vec::new();
    let decoded = doc.decode(stream, budget, work, |block| {
        bytes.extend_from_slice(block);
    });
    let place = format!("stream {} {}", id.num, id.r#gen);
    match decoded {
        Ok(decoded) if decoded.image.is_some() => Err(Stop {
            reason: format!("{place}: image filter"),
            cause: Cause::File,
        }),
        Ok(_) => Ok(bytes),
        Err(error) if error.kind == ErrorKind::Limit => Err(Stop {
            reason: format!(
                "{place}: over the decompression budget ({})",
                error.kind.code()
            ),
            cause: Cause::Engine,
        }),
        Err(error) => Err(Stop {
            reason: format!("{place}: cannot be decompressed ({})", error.kind.code()),
            cause: Cause::File,
        }),
    }
}

/// Место находки: объект.
pub(crate) fn at(object: Option<ObjId>) -> Place {
    Place {
        object,
        ..Place::default()
    }
}

/// Место находки: объект и ключ.
pub(crate) fn at_key(object: Option<ObjId>, key: &str) -> Place {
    Place {
        object,
        key: Some(key.to_owned()),
        ..Place::default()
    }
}
