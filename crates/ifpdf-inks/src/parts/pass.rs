//! Проход частей (бриф S1-68, шаг 2; `design.md` §2, §3, §5): один прогон интерпретатора
//! на страницу, приёмник копит исполнения частей по местам. Правила считаются по
//! различному ключу части «сторона, цвет, `visible`» через кеш; работа — через `Budget`,
//! память — против `Limits::edit_memory`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Color, ColorSpace, Flow, Lookup, Operator, Overprint, Paint, PaintKind, Pos, Scope, Sink, Span,
    StreamRef,
};
use ifpdf_model::{Category, Document, ObjId, Object, Value};

use super::color::{Colors, SideColor};
use super::{ColorTest, Family, Layers, NewColor, Rule, Side};
use crate::Error;
use crate::plan::Budget;

/// Оценка памяти записи сверх ключа и значения там, где она не ниже `entry` (элементы
/// `Vec`, записи с запасом; `docs/tasks/S1-76/measurements.md` §9). Одна на план частей:
/// `color.rs` и `meter.rs` берут её отсюда.
pub(crate) const NODE: usize = 48;

/// Лист `BTreeMap<K, V>` (11 мест) по распределителю: `12 + 11·(K + V)`, округлённое до 8.
/// Первая запись вложенной карты стоит целого листа. Замер —
/// `docs/tasks/S1-76/measurements.md` §1.
pub(crate) const fn leaf<K, V>() -> usize {
    (12 + 11 * (std::mem::size_of::<K>() + std::mem::size_of::<V>())).next_multiple_of(8)
}

/// Запись карты по распределителю при худшем порядке ключей (бриф S1-76 П3, Т5): порядок
/// задаёт вход. Узел, кроме корня, после вставок держит не меньше 5 ключей; внутренний
/// узел — лист и 12 рёбер по 8 Б. Наибольшее из `⌈(2·лист + 96) / 11⌉` (12-я запись: второй
/// лист и корень) и `⌈(6·лист + 96) / 30⌉` (все узлы по 5 ключей). Замер —
/// `method/leaf.rs` в трёх порядках, `docs/tasks/S1-76/measurements.md` §9.
pub(crate) const fn entry<K, V>() -> usize {
    let leaf = leaf::<K, V>();
    let second = (2 * leaf + 96).div_ceil(11);
    let fives = (6 * leaf + 96).div_ceil(30);
    if second > fives { second } else { fives }
}

/// Пространство части, как его видят условия цвета (`design.md` §3).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SpaceDesc {
    /// `None` — семейство неизвестно (изображение без `/ColorSpace`): проходит только
    /// пустой список условий.
    pub family: Option<Family>,
    /// Имя Separation или имена DeviceN.
    pub names: Vec<Vec<u8>>,
    /// Пространство, где `OPM` может действовать (`design.md` §6): DeviceCMYK, CalCMYK,
    /// ICCBased N = 4, Indexed над ними.
    pub cmyk: bool,
}

/// Ключ части для кеша правил.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PartKey {
    side: Side,
    /// Ключ стороны без правил: исполнение места в маске, ячейке или заливка плиточным
    /// узором — невыбранное по всем полям, частью не считается (`design.md` §5).
    neutral: bool,
    visible: bool,
    space: u32,
    /// Компоненты (биты f32); `None` — значений нет (изображение, шейдинг, узор).
    comps: Option<Box<[u32]>>,
}

/// Итог правил по ключу.
#[derive(Clone, Debug)]
pub(crate) struct KeyInfo {
    pub side: Side,
    pub space: u32,
    /// Правила, выбравшие ключ, по порядку.
    pub rules: Box<[u16]>,
    /// Итоговые поля: последнее правило, где поле `Some`.
    pub overprint: Option<bool>,
    pub mode: Option<u8>,
    pub color: Option<NewColor>,
    /// Не взят из-за `Layers::Visible`.
    pub hidden: bool,
    /// Исполнений с этим ключом.
    pub count: u64,
    /// Ключ стороны без правил (маска, ячейка, заливка плиточным узором).
    pub neutral: bool,
}

/// Держатель ресурсов потока места (`design.md` §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Holder {
    /// Страница по номеру (1…): поток — часть её `/Contents`.
    Page(usize),
    /// Поток со своими `/Resources`: форма, вид аннотации.
    Stream(ObjId),
    /// A calling form with own `/Resources` of a place held by the page (brief S1-73-P3,
    /// D4): nothing is written there, its names are avoided, so gs's caller chain cannot
    /// find another object under the new name.
    Caller(ObjId),
}

/// Значения `/ExtGState` узора-шейдинга, если он ставит наложение (табл. 75).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PatternGs {
    pub stroke: Option<bool>,
    pub fill: Option<bool>,
    pub mode: Option<u8>,
}

/// Исполнение операции у места: ключи её сторон (заливочной и обводочной) и текущее
/// наложение.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Record {
    /// Сторона с флагом `op` (заливка, текст-заливка, изображение, трафарет, `sh`).
    pub fill: Option<u32>,
    /// Сторона с флагом `OP`.
    pub stroke: Option<u32>,
    /// Объект изображения стороны `Image` (П3): правка его словаря — правка части.
    pub image: Option<ObjId>,
    pub op: bool,
    pub big_op: bool,
    pub mode: u8,
    /// `/ExtGState` узора-шейдинга заливочной стороны.
    pub pattern: Option<PatternGs>,
    /// `/ExtGState` узора-шейдинга обводочной стороны.
    pub stroke_pattern: Option<PatternGs>,
    /// Цвет заливочной стороны (номер в `Colors::table`; П2).
    pub fill_color: Option<u32>,
    /// Цвет обводочной стороны.
    pub stroke_color: Option<u32>,
}

/// Причины отказа места, найденные проходом (`design.md` §6, §7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hazards {
    /// Чужой `gs` с `OP`/`op`/`OPM` внутри места.
    pub foreign_gs: bool,
    /// Непарный `q`/`Q` внутри места.
    pub unpaired: bool,
    /// Глиф `d0` показа сам ставит `OP`/`op`/`OPM`.
    pub glyph_gs: bool,
    /// Обводка в глифе `d1` показа.
    pub d1_stroke: bool,
    /// Концы места разные в разных исполнениях.
    pub ends: bool,
    /// Оператор цвета заливки внутри места (П2).
    pub color_fill: bool,
    /// Оператор цвета обводки внутри места.
    pub color_stroke: bool,
    /// Часть глифа `d0` заливки с цветом из глифа (Т15).
    pub glyph_fill: bool,
    /// Часть глифа `d0` обводки с цветом из глифа.
    pub glyph_stroke: bool,
}

/// Место частей: span первого исполнения, держатели, исполнения.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    /// Порядок первого появления места в проходе.
    pub first: usize,
    pub spans: Vec<Span>,
    /// Обёртка `q … Q` допустима во всех исполнениях.
    pub wrap: bool,
    pub holders: BTreeSet<Holder>,
    pub records: BTreeMap<Record, u64>,
    pub hazards: Hazards,
}

/// Ключ места: объект потока и смещение начала первого span; `None` — рисование без span.
pub(crate) type PlaceKey = Option<(ObjId, u64)>;

/// Числа отчёта, которые считает проход.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Counts {
    pub parts: u64,
    pub hidden: u64,
    pub masks: u64,
    pub cells: u64,
    pub unreached: u64,
}

/// Вид действующего пространства рисования изображения (`design.md` §6б, Т10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Eff {
    /// Пространства нет (JPX без `/ColorSpace`).
    Absent,
    Gray,
    IndexedGray,
    /// Separation или DeviceN из одного имени.
    One,
    /// Indexed над Separation или DeviceN из одного имени.
    IndexedOne,
    /// DeviceN из нескольких имён (и базой Indexed).
    Many,
    Other,
}

fn eff(space: Option<&ColorSpace>) -> Eff {
    match space {
        None => Eff::Absent,
        Some(ColorSpace::DeviceGray) => Eff::Gray,
        Some(ColorSpace::Separation { .. }) => Eff::One,
        Some(ColorSpace::DeviceN { names, .. }) if names.len() == 1 => Eff::One,
        Some(ColorSpace::DeviceN { .. }) => Eff::Many,
        Some(ColorSpace::Indexed { base, .. }) => match eff(Some(base)) {
            Eff::Gray => Eff::IndexedGray,
            Eff::One => Eff::IndexedOne,
            Eff::Many => Eff::Many,
            _ => Eff::Other,
        },
        Some(_) => Eff::Other,
    }
}

/// Рисование объекта изображения: ключ стороны `Image`, вид действующего пространства,
/// ключи `/Default*` словаря места, рисуется ли не тот объект, что назван `Do`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ImageUse {
    pub key: u32,
    pub eff: Eff,
    pub defaults: u8,
    pub alternate: bool,
}

/// `/Decode` словаря изображения.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decode {
    Absent,
    /// [0 1].
    Unit,
    /// [1 0].
    Inverted,
    Other,
}

/// Словарь объекта изображения: разбор при первом рисовании (`design.md` §6б).
#[derive(Clone, Debug)]
pub(crate) struct ImageInfo {
    /// Ключ `/ColorSpace` есть.
    pub has_space: bool,
    pub bits: Option<i64>,
    pub jpx: bool,
    pub decode: Decode,
    /// `/Matte` в словаре `/SMask` (Т23).
    pub matte: bool,
    /// Номер определения Separation: объявленное пространство или база Indexed.
    pub def: Option<u32>,
    /// Объявленное — DeviceN (не Separation).
    pub device_n: bool,
    /// Indexed: hival и таблица как в файле (`Object::Ref` потока или `Object::Str`).
    pub indexed: Option<(u8, Object)>,
}

/// Объект изображения-XObject; ключ `None` — все встроенные.
#[derive(Clone, Debug)]
pub(crate) struct ImageObj {
    pub first: usize,
    pub uses: BTreeMap<ImageUse, u64>,
    pub info: Option<ImageInfo>,
    /// Страницы (номера с 1), чьё содержимое рисует объект, по возрастанию, без повторов:
    /// им `/LastModified` при правке объекта (решение координатора 2 второй остановки П3).
    pub pages: Vec<usize>,
    /// Формы XObject, которые рисуют объект сами или через вложенную форму: им
    /// `/LastModified` при `/PieceInfo` (постановление координатора о формах, П3).
    pub forms: BTreeSet<ObjId>,
}

/// Итог прохода.
pub(crate) struct Collected {
    pub spaces: Vec<SpaceDesc>,
    pub keys: Vec<KeyInfo>,
    pub places: BTreeMap<PlaceKey, Place>,
    pub counts: Counts,
    pub colors: Colors,
    /// Рисования изображений по объекту (П3; при учёте цвета).
    pub images: BTreeMap<Option<ObjId>, ImageObj>,
    /// Объекты, названные в `/SMask` нарисованных изображений.
    pub smasks: BTreeSet<ObjId>,
    /// Пик оценки памяти прохода (`held`; замер S1-76).
    pub peak: usize,
    /// Оценка памяти прохода в его конце.
    pub held: usize,
    /// Начислено под «потоки мест» (`Colors::own`).
    pub own_held: usize,
    /// Начислено через канон определений (`Canon::total`): `Defs` уходит в `write`, его
    /// оценка не снимается при выходе из `decide` (бриф S1-76 П2, п. 3).
    pub defs_held: usize,
}

/// Снимок цвета стороны.
#[derive(Clone, Debug)]
struct Snap {
    space: u32,
    comps: Option<Box<[u32]>>,
    tiling: bool,
    pattern: Option<PatternGs>,
}

/// Кадр глифа рисования: `d1` ли и показы (место, свой).
type GlyphAt = (bool, Option<(Arc<ShowAt>, Arc<ShowAt>)>);

/// Показ Type 3, у которого место частей глифа.
#[derive(Clone, Debug)]
struct ShowAt {
    spans: Vec<Span>,
    holder: Option<Holder>,
    over: Overprint,
    fill: Snap,
    /// Цвета заливки и обводки показа (П2).
    fill_color: Option<SideColor>,
    stroke_color: Option<SideColor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Page,
    Form,
    Cell,
    Glyph { render: u8 },
    Mask,
    Annotation,
}

/// Операторы кадра после его последнего рисования: событие рисования приходит до события
/// своего оператора, поэтому что исполнено внутри места, видно по смещениям (span
/// рисования пути начинается с построения).
#[derive(Clone, Debug, Default)]
struct Since {
    /// `gs` со словарём, где есть `OP`/`op`/`OPM` (0), `q` (+1), `Q` (−1), оператор цвета
    /// заливки (2) и обводки (3).
    marks: Vec<(Pos, i8)>,
    /// Последний оператор.
    last: Option<Pos>,
}

/// Что исполнено внутри места `[from, …)` до рисования.
#[derive(Clone, Copy, Debug, Default)]
struct Inside {
    foreign: bool,
    foreign_gs: bool,
    unpaired: bool,
    color_fill: bool,
    color_stroke: bool,
}

impl Since {
    fn inside(&self, from: Pos) -> Inside {
        let mut inside = Inside {
            foreign: self.last.is_some_and(|last| last >= from),
            ..Inside::default()
        };
        let (mut depth, mut min) = (0i64, 0i64);
        for (pos, mark) in &self.marks {
            if *pos < from {
                continue;
            }
            match mark {
                0 => inside.foreign_gs = true,
                2 => inside.color_fill = true,
                3 => inside.color_stroke = true,
                m => {
                    depth += i64::from(*m);
                    min = min.min(depth);
                }
            }
        }
        inside.unpaired = min < 0 || depth != 0;
        inside
    }
}

#[derive(Clone, Debug)]
struct Frame {
    kind: Kind,
    /// Глиф: `Some(true)` — `d1`, `Some(false)` — `d0`.
    d1: Option<bool>,
    /// Глиф: показ, у которого место (у вложенного — внешний), и показ этого глифа.
    show: Option<(Arc<ShowAt>, Arc<ShowAt>)>,
    text: bool,
    since: Since,
    /// Форма XObject (`Scope::Form`): её объект, если косвенный.
    form: Option<ObjId>,
}

pub(crate) struct Pass<'a> {
    doc: &'a Document,
    rules: &'a [Rule],
    page: usize,
    stack: Vec<Frame>,
    pending: Option<Arc<ShowAt>>,
    space_ids: BTreeMap<SpaceDesc, u32>,
    spaces: Vec<SpaceDesc>,
    last_space: Option<(Arc<ColorSpace>, u32)>,
    key_ids: BTreeMap<PartKey, u32>,
    keys: Vec<KeyInfo>,
    places: BTreeMap<PlaceKey, Place>,
    counts: Counts,
    /// Последний поиск `ExtGState` нашёл словарь с `OP`/`op`/`OPM`.
    gs_sets: bool,
    /// Последний поиск `XObject`: форма ли.
    xobject_form: Option<bool>,
    /// Событие `Do` формы было, `enter` формы ещё нет: событие `Do` идёт до `enter`, а
    /// неисполненная форма (выключенный `/OC`, нулевой `/BBox`) `enter` не даёт —
    /// решается по следующему событию (`design.md` §7).
    form_pending: bool,
    /// Объект, названный последним поиском `XObject` (до подмены `/Alternates`).
    named: Option<ObjId>,
    images: BTreeMap<Option<ObjId>, ImageObj>,
    smasks: BTreeSet<ObjId>,
    held: usize,
    /// Пик `held`.
    peak: usize,
    /// Начислено под «потоки мест».
    own_held: usize,
    cap: usize,
    budget: Budget,
    error: Option<Error>,
    colors: Colors,
    /// Ключи `/Default*` словаря страницы.
    page_defaults: u8,
}

/// Значение с разыменованием ссылок (не глубже 8).
fn resolve(doc: &Document, value: &Value) -> Option<Value> {
    let mut current = value.clone();
    for _ in 0..8 {
        match current.object() {
            Some(Object::Ref(id)) => current = doc.value(*id).ok()??,
            _ => return Some(current),
        }
    }
    None
}

/// Значения наложения словаря `ExtGState` (ключи как в файле: `op` без `OP` не
/// дополняется — это делает чтение интерпретатора).
fn overprint_keys(doc: &Document, value: &Value) -> Option<PatternGs> {
    let value = resolve(doc, value)?;
    let dict = value.dict()?;
    let flag = |key: &[u8]| match dict.get(key) {
        Some(Object::Bool(b)) => Some(*b),
        Some(Object::Ref(id)) => match doc.value(*id).ok()?.as_ref()?.object() {
            Some(Object::Bool(b)) => Some(*b),
            _ => None,
        },
        _ => None,
    };
    let stroke = flag(b"OP");
    let fill = flag(b"op");
    let mode = match dict.get(b"OPM") {
        Some(Object::Int(m)) => u8::try_from(*m).ok(),
        _ => None,
    };
    let present =
        dict.get(b"OP").is_some() || dict.get(b"op").is_some() || dict.get(b"OPM").is_some();
    present.then_some(PatternGs { stroke, fill, mode })
}

/// Семейство и признаки пространства.
pub(crate) fn describe(space: &ColorSpace) -> SpaceDesc {
    let (family, names) = match space {
        ColorSpace::DeviceGray => (Family::DeviceGray, Vec::new()),
        ColorSpace::DeviceRGB => (Family::DeviceRgb, Vec::new()),
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => (Family::DeviceCmyk, Vec::new()),
        ColorSpace::CalGray(_) => (Family::CalGray, Vec::new()),
        ColorSpace::CalRGB(_) => (Family::CalRgb, Vec::new()),
        ColorSpace::Lab(_) => (Family::Lab, Vec::new()),
        ColorSpace::IccBased { .. } => (Family::IccBased, Vec::new()),
        ColorSpace::Indexed { .. } => (Family::Indexed, Vec::new()),
        ColorSpace::Pattern { .. } => (Family::Pattern, Vec::new()),
        ColorSpace::Separation { name, .. } => (Family::Separation, vec![name.as_bytes().to_vec()]),
        ColorSpace::DeviceN { names, .. } => (
            Family::DeviceN,
            names.iter().map(|n| n.as_bytes().to_vec()).collect(),
        ),
    };
    SpaceDesc {
        family: Some(family),
        names,
        cmyk: cmyk(space),
    }
}

fn cmyk(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => true,
        ColorSpace::IccBased { n, .. } => *n == 4,
        ColorSpace::Indexed { base, .. } => cmyk(base),
        _ => false,
    }
}

fn within(v: f32, [lo, hi]: [f32; 2]) -> bool {
    lo <= v && v <= hi
}

/// Условие цвета на пространстве и компонентах (`design.md` §3).
fn test(test: &ColorTest, space: &SpaceDesc, comps: Option<&[f32]>) -> bool {
    match test {
        ColorTest::Family(f) => space.family == Some(*f),
        ColorTest::Components { family, ranges } => {
            space.family == Some(*family)
                && !matches!(family, Family::Indexed | Family::Pattern)
                && comps.is_some_and(|c| {
                    c.len() == ranges.len() && c.iter().zip(ranges).all(|(v, r)| within(*v, *r))
                })
        }
        ColorTest::Colorant { name, range, alone } => {
            if !matches!(space.family, Some(Family::Separation | Family::DeviceN)) {
                return false;
            }
            let Some(index) = space.names.iter().position(|n| n == name.as_bytes()) else {
                return false;
            };
            match comps {
                Some(c) => {
                    if c.len() != space.names.len() {
                        return false;
                    }
                    let tone = range.is_none_or(|r| c.get(index).is_some_and(|v| within(*v, r)));
                    let only =
                        !*alone || c.iter().enumerate().all(|(i, v)| i == index || *v == 0.0);
                    tone && only
                }
                None => range.is_none() && (!*alone || space.names.len() == 1),
            }
        }
    }
}

impl<'a> Pass<'a> {
    pub(crate) fn new(doc: &'a Document, rules: &'a [Rule], cap: usize) -> Pass<'a> {
        Pass {
            doc,
            rules,
            page: 0,
            stack: Vec::new(),
            pending: None,
            space_ids: BTreeMap::new(),
            spaces: Vec::new(),
            last_space: None,
            key_ids: BTreeMap::new(),
            keys: Vec::new(),
            places: BTreeMap::new(),
            counts: Counts::default(),
            gs_sets: false,
            xobject_form: None,
            form_pending: false,
            named: None,
            images: BTreeMap::new(),
            smasks: BTreeSet::new(),
            held: 0,
            peak: 0,
            own_held: 0,
            cap,
            budget: Budget::default(),
            error: None,
            colors: Colors::new(rules.iter().any(|r| r.change.color.is_some())),
            page_defaults: 0,
        }
    }

    /// Прогон всех страниц.
    pub(crate) fn run(mut self) -> Result<Collected, Error> {
        let interpreter =
            ifpdf_content::Interpreter::new(self.doc, ifpdf_content::Options::default())
                .map_err(Error::from)?
                .value;
        for number in 1..=self.doc.page_count() {
            self.page = number;
            // Кадры, оставшиеся от прерванного прогона: их метки — из оценки (охрана).
            let marks: usize = self.stack.iter().map(|f| f.since.marks.len()).sum();
            self.held = self.held.saturating_sub(NODE * marks);
            self.stack.clear();
            self.pending = None;
            let freed = self.colors.page();
            self.held = self.held.saturating_sub(freed);
            if let Some(page) = self.doc.page(number).transpose()? {
                if self.colors.on {
                    self.page_defaults = Colors::defaults(&[page.resources()]);
                }
                interpreter.run(&page, &mut self).map_err(Error::from)?;
            }
            self.settle_form();
            if let Some(error) = self.error.take() {
                return Err(error);
            }
        }
        let defs_held = self.colors.defs.held();
        Ok(Collected {
            spaces: self.spaces,
            keys: self.keys,
            places: self.places,
            counts: self.counts,
            colors: self.colors,
            images: self.images,
            smasks: self.smasks,
            peak: self.peak,
            held: self.held,
            own_held: self.own_held,
            defs_held,
        })
    }

    fn charge(&mut self, bytes: usize, what: &str) -> Result<(), Error> {
        self.held = self.held.saturating_add(bytes);
        self.peak = self.peak.max(self.held);
        if self.held > self.cap {
            return Err(Error::new(
                "pdf.limit",
                format!(
                    "parts edit: the pass memory estimate of {} bytes exceeds the Limits::edit_memory limit ({} bytes); exhausted: {what} ({} places, {} keys)",
                    self.held,
                    self.cap,
                    self.places.len(),
                    self.keys.len()
                ),
            ));
        }
        Ok(())
    }

    /// Рост `Colors::own` — в оценку (бриф S1-76 П1, п. 3).
    fn take_own(&mut self) -> Result<(), Error> {
        let grown = self.colors.take_own();
        if grown == 0 {
            return Ok(());
        }
        self.own_held += grown;
        self.charge(grown, "streams of places")
    }

    fn space_id(&mut self, space: &Arc<ColorSpace>) -> Result<u32, Error> {
        if let Some((last, id)) = &self.last_space
            && Arc::ptr_eq(last, space)
        {
            return Ok(*id);
        }
        let id = self.intern(describe(space))?;
        self.last_space = Some((space.clone(), id));
        Ok(id)
    }

    fn intern(&mut self, desc: SpaceDesc) -> Result<u32, Error> {
        if let Some(id) = self.space_ids.get(&desc) {
            return Ok(*id);
        }
        let bytes = 2 * (NODE + 64) + desc.names.iter().map(|n| n.len() + 24).sum::<usize>() * 2;
        self.charge(bytes, "spaces of parts")?;
        let id = self.spaces.len() as u32;
        self.spaces.push(desc.clone());
        self.space_ids.insert(desc, id);
        Ok(id)
    }

    fn snap(&mut self, color: &Color<'_>) -> Result<Snap, Error> {
        let space = self.space_id(&color.space)?;
        let (tiling, pattern) = match &color.pattern {
            Some(pattern) if pattern.tiling => (true, None),
            Some(pattern) => (
                false,
                pattern
                    .pattern
                    .key(b"ExtGState")
                    .and_then(|gs| overprint_keys(self.doc, &gs)),
            ),
            None => (false, None),
        };
        let comps = match &*color.space {
            ColorSpace::Pattern { .. } => None,
            _ => Some(
                color
                    .components
                    .iter()
                    .map(|v| (*v as f32).to_bits())
                    .collect::<Box<[u32]>>(),
            ),
        };
        Ok(Snap {
            space,
            comps,
            tiling,
            pattern,
        })
    }

    fn snap_space(&mut self, space: Option<&ColorSpace>) -> Result<Snap, Error> {
        let desc = match space {
            Some(space) => describe(space),
            None => SpaceDesc {
                family: None,
                names: Vec::new(),
                cmyk: false,
            },
        };
        Ok(Snap {
            space: self.intern(desc)?,
            comps: None,
            tiling: false,
            pattern: None,
        })
    }

    /// Ключ части: новый — правила по нему, работа через `Budget`. `neutral` — ключ стороны
    /// без правил (маска, ячейка, заливка плиточным узором): правила не считаются.
    fn key(&mut self, side: Side, visible: bool, snap: &Snap, neutral: bool) -> Result<u32, Error> {
        let key = PartKey {
            side,
            neutral,
            visible,
            space: snap.space,
            comps: snap.comps.clone(),
        };
        if let Some(id) = self.key_ids.get(&key) {
            let id = *id;
            if let Some(info) = self.keys.get_mut(id as usize) {
                info.count += 1;
            }
            return Ok(id);
        }
        if !neutral {
            self.budget.spend(self.rules.len().max(1))?;
        }
        let comps: Option<Vec<f32>> = snap
            .comps
            .as_ref()
            .map(|c| c.iter().map(|b| f32::from_bits(*b)).collect());
        let space = self
            .spaces
            .get(snap.space as usize)
            .cloned()
            .unwrap_or(SpaceDesc {
                family: None,
                names: Vec::new(),
                cmyk: false,
            });
        let mut rules = Vec::new();
        let mut overprint = None;
        let mut mode = None;
        let mut new_color: Option<NewColor> = None;
        let mut layered = false;
        for (index, rule) in self.rules.iter().enumerate() {
            let select = &rule.select;
            if neutral || !select.sides.contains(&side) {
                continue;
            }
            let color = select.colors.is_empty()
                || select
                    .colors
                    .iter()
                    .any(|t| test(t, &space, comps.as_deref()));
            if !color {
                continue;
            }
            if !visible && select.layers == Layers::Visible {
                layered = true;
                continue;
            }
            rules.push(index as u16);
            overprint = rule.change.overprint.or(overprint);
            mode = rule.change.mode.or(mode);
            if let Some(new) = &rule.change.color {
                new_color = Some(new.clone());
            }
        }
        let bytes = 2 * NODE
            + std::mem::size_of::<PartKey>()
            + std::mem::size_of::<KeyInfo>()
            + snap.comps.as_ref().map_or(0, |c| 8 * c.len())
            + 2 * rules.len()
            + new_color.as_ref().map_or(0, |_| 64);
        self.charge(bytes, "keys of parts")?;
        let id = self.keys.len() as u32;
        self.keys.push(KeyInfo {
            side,
            space: snap.space,
            hidden: layered && rules.is_empty(),
            rules: rules.into_boxed_slice(),
            overprint,
            mode,
            color: new_color,
            count: 1,
            neutral,
        });
        self.key_ids.insert(key, id);
        Ok(id)
    }

    fn holder(&self, span: &Span) -> Holder {
        match span.from.stream {
            StreamRef::Contents { .. } => Holder::Page(self.page),
            StreamRef::Object(id) if self.page_holds(id) => Holder::Page(self.page),
            StreamRef::Object(id) => Holder::Stream(id),
        }
    }

    /// A form XObject stream without its own `/Resources` (a form reached by `Do` at any
    /// depth, an annotation appearance, a soft-mask group form) takes its names from the page
    /// of the run (ISO 32000-2 §7.8.3; brief S1-73-P3, D4): a new name goes into that page's
    /// `/Resources` and the form dictionary is not changed. Tiling pattern cells (table 74
    /// requires their `/Resources`) and Type 3 glyphs keep their holder.
    ///
    /// Only the `Kind::Form` alternative is reached by an edited paint: an annotation
    /// appearance's paints sit in the `Kind::Form` frame of its stream. The `Kind::Annotation`
    /// and `Kind::Mask` alternatives and the `/PatternType` check are defensive and untested:
    /// paints in soft-mask groups and pattern cells are never edited (S1-68 `design.md` §5, T7).
    fn page_holds(&self, id: ObjId) -> bool {
        let form = self
            .stack
            .last()
            .is_some_and(|f| matches!(f.kind, Kind::Form | Kind::Annotation | Kind::Mask));
        if !form {
            return false;
        }
        let Ok(Some(value)) = self.doc.value(id) else {
            return false;
        };
        value.dict().is_some_and(|dict| {
            dict.get(b"PatternType").is_none()
                && !matches!(
                    dict.get(b"Resources"),
                    Some(Object::Ref(_) | Object::Dict(_))
                )
        })
    }

    /// Ближайший кадр глифа: его `d1` и показ.
    fn glyph(&self) -> Option<&Frame> {
        self.stack
            .iter()
            .rev()
            .find(|frame| matches!(frame.kind, Kind::Glyph { .. }))
    }

    fn paint_inner(&mut self, paint: &Paint<'_>) -> Result<(), Error> {
        // Рисования в группе мягкой маски и в ячейке плиточного узора — не части (`masks`,
        // `cells`), но их места — невыбранные исполнения (`design.md` §5, Т7).
        let neutral = if self.stack.iter().any(|f| f.kind == Kind::Mask) {
            self.counts.masks += 1;
            true
        } else if self.stack.iter().any(|f| f.kind == Kind::Cell) {
            self.counts.cells += 1;
            true
        } else {
            false
        };
        let glyph_hidden = self
            .stack
            .iter()
            .any(|f| f.kind == (Kind::Glyph { render: 3 }));
        let state = paint.state;
        if let PaintKind::Text { font, .. } = &paint.kind
            && font.type3.is_some()
        {
            // Показ Type 3 сам частью не считается: его span и состояние — место и цвет
            // рисований глифа, которые идут следом (вход в глиф — после этого события,
            // событие оператора показа — после глифа).
            if glyph_hidden {
                return Ok(());
            }
            if !paint.visible {
                if !neutral {
                    self.counts.unreached += 1;
                }
                return Ok(());
            }
            let fill = self.snap(&state.fill)?;
            let spans = paint.spans.to_vec();
            let holder = spans.first().map(|s| self.holder(s));
            let (fill_color, stroke_color) = match self.colors.on {
                true => {
                    let stream = spans.first().map(|s| s.from.stream);
                    (
                        Some(self.side_color(&state.fill, false, paint, stream)),
                        Some(self.side_color(&state.stroke, true, paint, stream)),
                    )
                }
                false => (None, None),
            };
            self.take_own()?;
            self.pending = Some(Arc::new(ShowAt {
                spans,
                holder,
                over: state.overprint,
                fill,
                fill_color,
                stroke_color,
            }));
            return Ok(());
        }
        // Стороны рисования.
        let glyph = self.glyph().map(|f| (f.d1 == Some(true), f.show.clone()));
        let mut d1_stroke = false;
        let mut sides: Vec<(Side, Snap)> = Vec::with_capacity(2);
        match (&paint.kind, &glyph) {
            (_, Some((true, Some((_, own))))) => {
                d1_stroke = matches!(paint.kind, PaintKind::Path { stroke: true, .. });
                sides.push((Side::TextFill, own.fill.clone()));
            }
            (PaintKind::Path { fill, stroke, .. }, _) => {
                let in_glyph = glyph.is_some();
                if fill.is_some() {
                    let side = if in_glyph {
                        Side::TextFill
                    } else {
                        Side::PathFill
                    };
                    sides.push((side, self.snap(&state.fill)?));
                }
                if *stroke {
                    let side = if in_glyph {
                        Side::TextStroke
                    } else {
                        Side::PathStroke
                    };
                    sides.push((side, self.snap(&state.stroke)?));
                }
            }
            (PaintKind::Text { .. }, _) => {
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    sides.push((Side::TextFill, self.snap(&state.fill)?));
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    sides.push((Side::TextStroke, self.snap(&state.stroke)?));
                }
            }
            (PaintKind::Image(image), _) if image.masks.stencil => {
                sides.push((Side::Stencil, self.snap(&state.fill)?));
            }
            (PaintKind::Image(image), _) => {
                let snap = self.snap_space(image.space.as_deref())?;
                sides.push((Side::Image, snap));
            }
            (PaintKind::Shading { space, .. }, _) => {
                let snap = self.snap_space(Some(space))?;
                sides.push((Side::Shading, snap));
            }
        }
        // Рисования глифа при `Tr` 3 ничего не рисуют: не пишутся вовсе.
        if glyph_hidden {
            if !neutral {
                self.counts.hidden += sides.len() as u64;
            }
            return Ok(());
        }
        // Заливка плиточным узором — не часть (Т7), но её место — невыбранное исполнение.
        let tiled = sides.iter().filter(|(_, snap)| snap.tiling).count();
        if !neutral {
            self.counts.cells += tiled as u64;
            self.counts.parts += (sides.len() - tiled) as u64;
        }
        let mut record = Record {
            fill: None,
            stroke: None,
            image: None,
            op: state.overprint.fill,
            big_op: state.overprint.stroke,
            mode: state.overprint.mode,
            pattern: None,
            stroke_pattern: None,
            fill_color: None,
            stroke_color: None,
        };
        let mut glyph_color = (false, false);
        for (side, snap) in &sides {
            let id = self.key(*side, paint.visible, snap, neutral || snap.tiling)?;
            let color = match self.colors.on && !matches!(side, Side::Image | Side::Shading) {
                true => {
                    let (color, from_glyph) = self.part_color(*side, paint, &glyph);
                    self.take_own()?;
                    if from_glyph {
                        match side.stroke() {
                            true => glyph_color.1 = true,
                            false => glyph_color.0 = true,
                        }
                    }
                    let (cid, grow) = self.colors.intern(color);
                    self.charge(grow, "colours of parts")?;
                    Some(cid)
                }
                false => None,
            };
            if side.stroke() {
                record.stroke = Some(id);
                record.stroke_pattern = snap.pattern;
                record.stroke_color = color;
            } else {
                record.fill = Some(id);
                record.pattern = snap.pattern;
                record.fill_color = color;
            }
        }
        // Изображение-XObject: рисование по объекту (П3).
        if let (PaintKind::Image(image), Some(key), true) =
            (&paint.kind, record.fill, self.colors.on)
            && !image.masks.stencil
            && self
                .keys
                .get(key as usize)
                .is_some_and(|k| k.side == Side::Image)
        {
            record.image = self.image_use(image, key, paint)?;
            self.take_own()?;
        }
        // Место.
        let (spans, holder, wrap, hazards) = match &glyph {
            Some((_, Some((outer, _)))) => {
                record.op = outer.over.fill;
                record.big_op = outer.over.stroke;
                record.mode = outer.over.mode;
                let hazards = Hazards {
                    d1_stroke,
                    glyph_fill: glyph_color.0,
                    glyph_stroke: glyph_color.1,
                    ..Hazards::default()
                };
                (outer.spans.clone(), outer.holder, false, hazards)
            }
            _ => {
                let spans = paint.spans.to_vec();
                let (text, inside) = match (self.stack.last(), spans.first()) {
                    (Some(top), Some(first)) => (top.text, top.since.inside(first.from)),
                    (Some(top), None) => (top.text, Inside::default()),
                    _ => (false, Inside::default()),
                };
                let same_part = match (spans.first(), spans.last()) {
                    (Some(first), Some(last)) => first.from.stream == last.to.stream,
                    _ => false,
                };
                let wrap = !text
                    && same_part
                    && !inside.foreign
                    && match &paint.kind {
                        PaintKind::Path { clip, .. } => clip.is_none(),
                        PaintKind::Image(_) | PaintKind::Shading { .. } => true,
                        PaintKind::Text { .. } => false,
                    };
                let hazards = Hazards {
                    foreign_gs: inside.foreign_gs,
                    unpaired: inside.unpaired,
                    color_fill: inside.color_fill,
                    color_stroke: inside.color_stroke,
                    ..Hazards::default()
                };
                let holder = spans.first().map(|s| self.holder(s));
                (spans, holder, wrap, hazards)
            }
        };
        self.place(spans, holder, wrap, hazards, record)
    }

    /// Рисование изображения по объекту (`design.md` §5, §6б): отдаёт объект рисования.
    fn image_use(
        &mut self,
        image: &ifpdf_content::Image,
        key: u32,
        paint: &Paint<'_>,
    ) -> Result<Option<ObjId>, Error> {
        let drawn = match &image.dict {
            ifpdf_content::Src::Value(value) if image.data.is_none() => value.id(),
            _ => None,
        };
        let stream = paint.spans.first().map(|s| s.from.stream);
        let own = match stream {
            Some(StreamRef::Object(id)) => self.colors.own(self.doc, Some(id)),
            _ => true,
        };
        let mut defaults = Colors::defaults(&[paint.resources]);
        if !own {
            defaults |= self.page_defaults;
        }
        let named = self.named.take();
        let used = ImageUse {
            key,
            eff: eff(image.space.as_deref()),
            defaults,
            alternate: drawn.is_some() && named.is_some() && named != drawn,
        };
        if !self.images.contains_key(&drawn) {
            let info = match (&image.dict, drawn) {
                (ifpdf_content::Src::Value(value), Some(_)) => Some(self.image_info(image, value)?),
                _ => None,
            };
            // Запись карты, растущей по возрастанию ключа, — по распределителю (бриф S1-76
            // П2, п. 5; постановление 2026-12-06).
            self.charge(entry::<Option<ObjId>, ImageObj>(), "images")?;
            let first = self.images.len();
            self.images.insert(
                drawn,
                ImageObj {
                    first,
                    uses: BTreeMap::new(),
                    info,
                    pages: Vec::new(),
                    forms: BTreeSet::new(),
                },
            );
        }
        let mut grow = 0;
        let page = self.page;
        if let Some(obj) = self.images.get_mut(&drawn) {
            match obj.uses.get_mut(&used) {
                Some(count) => *count += 1,
                None => {
                    // Первая запись вложенной карты — целый лист (бриф S1-76 П2, п. 5).
                    grow = match obj.uses.is_empty() {
                        true => leaf::<ImageUse, u64>(),
                        false => NODE + std::mem::size_of::<ImageUse>() + 8,
                    };
                    obj.uses.insert(used, 1);
                }
            }
            // Страницы идут по возрастанию: повтор — только подряд.
            if obj.pages.last() != Some(&page) {
                // Первый `push` — ёмкость 4 (бриф S1-76 П2, п. 5).
                grow += match obj.pages.is_empty() {
                    true => 4 * std::mem::size_of::<usize>(),
                    false => std::mem::size_of::<usize>(),
                };
                obj.pages.push(page);
            }
            for form in self.stack.iter().filter_map(|f| f.form) {
                // Первая запись вложенного множества — целый лист (бриф S1-76 П3, п. 1).
                let first = obj.forms.is_empty();
                if obj.forms.insert(form) {
                    grow += match first {
                        true => leaf::<ObjId, ()>(),
                        false => NODE + std::mem::size_of::<ObjId>(),
                    };
                }
            }
        }
        if grow > 0 {
            self.charge(grow, "drawings of images")?;
        }
        Ok(drawn)
    }

    /// Разбор словаря объекта изображения.
    fn image_info(
        &mut self,
        image: &ifpdf_content::Image,
        value: &Value,
    ) -> Result<ImageInfo, Error> {
        let doc = self.doc;
        let space = value.key(b"ColorSpace");
        let decode = match value.key(b"Decode").and_then(|d| resolve(doc, &d)) {
            None => Decode::Absent,
            Some(d) => {
                let number = |o: &Object| match o {
                    Object::Int(i) => Some(*i as f64),
                    Object::Real(r) => Some(r.value()),
                    _ => None,
                };
                match d.object() {
                    Some(Object::Array(items)) => match items.as_slice() {
                        [a, b] => match (number(a), number(b)) {
                            (Some(a), Some(b)) if a == 0.0 && b == 1.0 => Decode::Unit,
                            (Some(a), Some(b)) if a == 1.0 && b == 0.0 => Decode::Inverted,
                            _ => Decode::Other,
                        },
                        _ => Decode::Other,
                    },
                    _ => Decode::Other,
                }
            }
        };
        let smask = value.key(b"SMask");
        if let Some(Object::Ref(id)) = smask.as_ref().and_then(|v| v.object())
            && self.smasks.insert(*id)
        {
            self.charge(NODE + 8, "image masks")?;
        }
        let matte = smask
            .and_then(|m| resolve(doc, &m))
            .is_some_and(|m| m.dict().is_some_and(|d| d.get(b"Matte").is_some()));
        let mut info = ImageInfo {
            has_space: space.is_some(),
            bits: image.bits,
            jpx: image.filters.iter().any(|f| f.as_bytes() == b"JPXDecode"),
            decode,
            matte,
            def: None,
            device_n: false,
            indexed: None,
        };
        let Some(space) = space.and_then(|s| resolve(doc, &s)) else {
            return Ok(info);
        };
        let family = |v: &Value| match v.object() {
            Some(Object::Array(items)) => {
                items.first().and_then(Object::as_name).map(<[u8]>::to_vec)
            }
            _ => None,
        };
        let mut base = space.clone();
        if family(&space).as_deref() == Some(b"Indexed".as_slice()) {
            let hival = space
                .item(2)
                .and_then(|h| resolve(doc, &h))
                .and_then(|h| h.object().and_then(Object::as_int))
                .and_then(|h| u8::try_from(h).ok());
            let table = match space.item(3).as_ref().and_then(|t| t.object()) {
                Some(Object::Ref(id)) => match doc.value(*id)? {
                    Some(t) if t.stream().is_some() => Some(Object::Ref(*id)),
                    Some(t) => match t.object() {
                        Some(Object::Str(bytes)) => Some(Object::Str(bytes.clone())),
                        _ => None,
                    },
                    None => None,
                },
                Some(Object::Str(bytes)) => Some(Object::Str(bytes.clone())),
                _ => None,
            };
            if let (Some(hival), Some(table)) = (hival, table) {
                self.charge(
                    match &table {
                        Object::Str(b) => b.len() + NODE,
                        _ => NODE,
                    },
                    "image tables",
                )?;
                info.indexed = Some((hival, table));
            }
            match space.item(1).and_then(|b| resolve(doc, &b)) {
                Some(b) => base = b,
                None => return Ok(info),
            }
        }
        match family(&base).as_deref() {
            Some(b"Separation") => {
                let room = self.cap.saturating_sub(self.held);
                let (def, grown) = self.colors.image_def(doc, &base, room)?;
                self.charge(grown, "image definitions")?;
                info.def = def;
            }
            Some(b"DeviceN") | Some(b"NChannel") => info.device_n = true,
            _ => {}
        }
        Ok(info)
    }

    /// Цвет стороны рисования вне глифа или показа Type 3: словарь места —
    /// `Paint::resources`; у потока без своих `/Resources` — и ключи страницы (§7.8.3).
    fn side_color(
        &mut self,
        color: &Color<'_>,
        stroke: bool,
        paint: &Paint<'_>,
        stream: Option<StreamRef>,
    ) -> SideColor {
        let id = match stream {
            Some(StreamRef::Object(id)) => Some(id),
            _ => None,
        };
        let own = self.colors.own(self.doc, id);
        let mut defaults = Colors::defaults(&[paint.resources]);
        if !own {
            defaults |= self.page_defaults;
        }
        self.colors
            .side(self.doc, color, stroke, paint.resources, defaults, own)
    }

    /// Цвет стороны части: у глифа Type 3 — цвет показа с ключами `/Default*` словаря
    /// шрифта; `true` — часть глифа `d0` с цветом из глифа (Т15).
    fn part_color(
        &mut self,
        side: Side,
        paint: &Paint<'_>,
        glyph: &Option<GlyphAt>,
    ) -> (SideColor, bool) {
        let stroke = side.stroke();
        let own_color = |show: &ShowAt| match stroke {
            true => show.stroke_color.clone(),
            false => show.fill_color.clone(),
        };
        match glyph {
            Some((d1, Some((outer, own)))) => {
                let Some(mut color) = own_color(own) else {
                    return (self.plain_color(side, paint), false);
                };
                // Вложенный показ: место — внешний показ (`design.md` §3), цвет внешнего
                // показа с его словарём места; цвет из внешнего глифа — цвет из глифа.
                let outer_color = match Arc::ptr_eq(outer, own) {
                    true => None,
                    false => own_color(outer),
                };
                let nested = !Arc::ptr_eq(outer, own)
                    && outer_color.as_ref().map(|c| c.set_by) != Some(color.set_by);
                if let (false, Some(outer_color)) = (nested, outer_color) {
                    color = outer_color;
                }
                let font = Colors::defaults(&[paint.resources]);
                color.defaults |= font;
                let state = match stroke {
                    true => &paint.state.stroke,
                    false => &paint.state.fill,
                };
                let by = state
                    .set_by
                    .as_ref()
                    .map(|s| (s.from.stream.id(), s.from.offset));
                // `d1` — цвет показа; вложенный показ с цветом из внешнего глифа — тоже
                // цвет из глифа для места внешнего показа.
                let from_glyph = match d1 {
                    true => nested,
                    false => by != color.set_by || nested,
                };
                (color, from_glyph)
            }
            _ => (self.plain_color(side, paint), false),
        }
    }

    fn plain_color(&mut self, side: Side, paint: &Paint<'_>) -> SideColor {
        let stroke = side.stroke();
        let color = match stroke {
            true => &paint.state.stroke,
            false => &paint.state.fill,
        };
        let stream = paint.spans.first().map(|s| s.from.stream);
        self.side_color(color, stroke, paint, stream)
    }

    fn place(
        &mut self,
        spans: Vec<Span>,
        holder: Option<Holder>,
        wrap: bool,
        hazards: Hazards,
        record: Record,
    ) -> Result<(), Error> {
        let key: PlaceKey = spans.first().map(|s| (s.from.stream.id(), s.from.offset));
        let ends = |spans: &[Span]| spans.last().map(|s| (s.to.stream.id(), s.to.offset));
        let callers: Vec<Holder> = match (holder, spans.first().map(|s| s.from.stream)) {
            (Some(Holder::Page(_)), Some(StreamRef::Object(id))) => self
                .stack
                .iter()
                .filter_map(|f| f.form)
                .filter(|form| *form != id)
                .map(Holder::Caller)
                .collect(),
            _ => Vec::new(),
        };
        if !self.places.contains_key(&key) {
            // Запись — по распределителю (S1-76 П2, постановление 2026-12-06).
            let bytes = entry::<PlaceKey, Place>() + spans.len() * std::mem::size_of::<Span>();
            self.charge(bytes, "places of parts")?;
            let first = self.places.len();
            self.places.insert(
                key,
                Place {
                    first,
                    spans: spans.clone(),
                    wrap,
                    holders: BTreeSet::new(),
                    records: BTreeMap::new(),
                    hazards: Hazards::default(),
                },
            );
        }
        let mut grow = 0;
        if let Some(place) = self.places.get_mut(&key) {
            place.wrap &= wrap;
            place.hazards.foreign_gs |= hazards.foreign_gs;
            place.hazards.unpaired |= hazards.unpaired;
            place.hazards.d1_stroke |= hazards.d1_stroke;
            place.hazards.color_fill |= hazards.color_fill;
            place.hazards.color_stroke |= hazards.color_stroke;
            place.hazards.glyph_fill |= hazards.glyph_fill;
            place.hazards.glyph_stroke |= hazards.glyph_stroke;
            if ends(&place.spans) != ends(&spans) {
                place.hazards.ends = true;
            }
            for holder in holder.into_iter().chain(callers) {
                let first = place.holders.is_empty();
                if place.holders.insert(holder) {
                    grow += match first {
                        true => leaf::<Holder, ()>(),
                        false => NODE + std::mem::size_of::<Holder>(),
                    };
                }
            }
            match place.records.get_mut(&record) {
                Some(count) => *count += 1,
                None => {
                    grow += match place.records.is_empty() {
                        true => leaf::<Record, u64>(),
                        // Порядок исполнений задаёт вход (бриф S1-76 П3, Т5).
                        false => entry::<Record, u64>(),
                    };
                    place.records.insert(record, 1);
                }
            }
        }
        if grow > 0 {
            self.charge(grow, "executions of parts")?;
        }
        Ok(())
    }

    /// Глиф `d0` показа сам ставит наложение: отметка у места показа.
    fn glyph_sets(&mut self) {
        let Some(frame) = self.glyph() else {
            return;
        };
        if frame.d1 == Some(true) {
            return;
        }
        let Some((outer, _)) = &frame.show else {
            return;
        };
        let key: PlaceKey = outer
            .spans
            .first()
            .map(|s| (s.from.stream.id(), s.from.offset));
        let spans = outer.spans.clone();
        let holder = outer.holder;
        match self.places.get_mut(&key) {
            Some(place) => place.hazards.glyph_gs = true,
            None => {
                // Место появится с первой частью глифа; отметка — заранее. Начисление —
                // как у нового места в `place` (бриф S1-76 П3, п. 1): запись, копия спанов
                // и лист держателей.
                let bytes = entry::<PlaceKey, Place>()
                    + spans.len() * std::mem::size_of::<Span>()
                    + holder.map_or(0, |_| leaf::<Holder, ()>());
                if let Err(error) = self.charge(bytes, "places of parts") {
                    self.error.get_or_insert(error);
                    return;
                }
                let first = self.places.len();
                self.places.insert(
                    key,
                    Place {
                        first,
                        spans,
                        wrap: false,
                        holders: holder.into_iter().collect(),
                        records: BTreeMap::new(),
                        hazards: Hazards {
                            glyph_gs: true,
                            ..Hazards::default()
                        },
                    },
                );
            }
        }
    }

    fn fail(&mut self, error: Error) -> Flow {
        self.error.get_or_insert(error);
        Flow::Stop
    }

    /// Событие после `Do` формы — не её `enter`: форма не исполнена (`unreached`).
    fn settle_form(&mut self) {
        if std::mem::take(&mut self.form_pending) {
            self.counts.unreached += 1;
        }
    }
}

impl Sink for Pass<'_> {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.settle_form();
        let gs_sets = std::mem::take(&mut self.gs_sets);
        let xobject_form = self.xobject_form.take();
        if op.name == b"gs" && gs_sets {
            self.glyph_sets();
        }
        let mut grow = 0;
        if let Some(top) = self.stack.last_mut() {
            match op.name {
                b"d0" => top.d1 = Some(false),
                b"d1" => top.d1 = Some(true),
                b"BT" => top.text = true,
                b"ET" => top.text = false,
                _ => {}
            }
            let mark = match op.name {
                b"gs" if gs_sets => Some(0),
                b"q" => Some(1),
                b"Q" => Some(-1),
                b"g" | b"rg" | b"k" | b"cs" | b"sc" | b"scn" if self.colors.on => Some(2),
                b"G" | b"RG" | b"K" | b"CS" | b"SC" | b"SCN" if self.colors.on => Some(3),
                _ => None,
            };
            if let Some(mark) = mark {
                top.since.marks.push((op.span.from, mark));
                grow = NODE;
            }
            // Построение пути и обтравка — сами части места.
            if !matches!(
                op.name,
                b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*"
            ) {
                top.since.last = Some(op.span.from);
            }
        }
        if op.name == b"Do" && xobject_form == Some(true) {
            self.form_pending = true;
        }
        if self.colors.on {
            let room = self.cap.saturating_sub(self.held);
            match self.colors.operator(self.doc, op, room) {
                Ok(bytes) => grow += bytes,
                Err(error) => return self.fail(error),
            }
        }
        if grow > 0
            && let Err(error) = self.charge(grow, "operators between drawings")
        {
            return self.fail(error);
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.settle_form();
        let result = self.paint_inner(paint);
        // Операторы до рисования внутри мест кадра больше не нужны.
        if let Some(top) = self.stack.last_mut() {
            let since = std::mem::take(&mut top.since);
            self.held = self.held.saturating_sub(NODE * since.marks.len());
        }
        match result {
            Ok(()) => Flow::Continue,
            Err(error) => self.fail(error),
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let (kind, show) = match scope {
            Scope::Page { .. } => (Kind::Page, None),
            Scope::Form { .. } => (Kind::Form, None),
            Scope::Pattern { .. } => (Kind::Cell, None),
            Scope::SoftMask { .. } => (Kind::Mask, None),
            Scope::Annotation { .. } => (Kind::Annotation, None),
            Scope::Glyph { render, .. } => {
                let own = self.pending.take();
                let outer = self
                    .glyph()
                    .and_then(|f| f.show.as_ref().map(|(outer, _)| outer.clone()));
                let show = own.map(|own| (outer.unwrap_or_else(|| own.clone()), own));
                (Kind::Glyph { render: *render }, show)
            }
        };
        match kind {
            Kind::Form => self.form_pending = false,
            _ => self.settle_form(),
        }
        let form = match scope {
            Scope::Form { form, .. } => form.id(),
            _ => None,
        };
        self.stack.push(Frame {
            kind,
            d1: None,
            show,
            text: false,
            since: Since::default(),
            form,
        });
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.settle_form();
        // Метки кадра, покинутого после последнего рисования, уходят с ним (бриф S1-76 П1,
        // п. 2).
        if let Some(frame) = self.stack.pop() {
            self.held = self.held.saturating_sub(NODE * frame.since.marks.len());
        }
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        if self.colors.on {
            let room = self.cap.saturating_sub(self.held);
            let grown = self.colors.lookup(self.doc, lookup, room);
            match grown.and_then(|bytes| self.charge(bytes, "colour definitions and lookups")) {
                Ok(()) => {}
                Err(error) => {
                    self.error.get_or_insert(error);
                }
            }
        }
        match (lookup.category, lookup.found) {
            (Category::ExtGState, Some((value, _))) => {
                self.gs_sets = overprint_keys(self.doc, value).is_some();
            }
            (Category::XObject, Some((value, _))) => {
                let mut named = value.id();
                let mut current = (*value).clone();
                for _ in 0..8 {
                    match current.object() {
                        Some(Object::Ref(id)) => {
                            named = Some(*id);
                            match self.doc.value(*id).ok().flatten() {
                                Some(next) => current = next,
                                None => break,
                            }
                        }
                        _ => break,
                    }
                }
                self.named = named;
                let form = resolve(self.doc, value).is_some_and(|v| {
                    v.dict()
                        .and_then(|d| d.get(b"Subtype"))
                        .and_then(Object::as_name)
                        == Some(b"Form".as_slice())
                });
                self.xobject_form = Some(form);
            }
            _ => {}
        }
    }
}
