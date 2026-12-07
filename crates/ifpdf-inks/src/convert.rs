//! Замена плашки процессом, вектор (бриф S1-43, Р9, Р11, Р12; ответ Ильи (Б)): записи
//! `/ColorSpace` ресурсов с переводимой краской — на месте, тем же именем (DeviceCMYK
//! или само запасное); в потоках — начальный цвет после `cs`/`CS` и операнды
//! `sc`/`scn`/`SC`/`SCN` по лексемам (`ifpdf_content::edit::operators`); пространство,
//! унаследованное от вызывающего, — по событиям интерпретатора. Всё читается до
//! транзакции; правки потоков — один `Rewrite` (область `Object`).
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Limits as ColorLimits, Reading, blend_process};
use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{ColorSpace, Operator, Pos, Sink, Span, Src, process};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Category, Dict, Document, Name, ObjId, Object, ResourceCategory};

use crate::pattern::{Pattern, split};
use crate::walk::{Step, live};
use crate::{Convert, Error, OverprintZero, Warning};

mod image;
mod shading;
use image::{Translated, process_names, process_program};
pub(crate) use shading::ShadingEdit;
use shading::{ShadingKey, ShadingTr, direct_key};

/// Роды закрасок в счёте `inks.convert_overprint_zero`: вектор постоянным цветом (контур,
/// текст, Indexed), изображение, шейдинг, неокрашенный узор.
const VECTOR: usize = 0;
const IMAGE: usize = 1;
const SHADING: usize = 2;
const PATTERN: usize = 3;

/// Процессные имена по порядку компонент DeviceCMYK.
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];
/// Вложенность пространств (Indexed → Pattern → …), Р15.
const DEPTH: usize = 8;

/// Подготовленный перевод: записи ресурсов (держатель, путь, новое значение), правки
/// потоков, предупреждения.
#[derive(Clone, Debug, Default)]
pub(crate) struct Conversion {
    /// Записи `/ColorSpace`: держатель, путь, новое пространство (DeviceN из процессных —
    /// под наложением без `/OPM 1`, п. 10).
    pub(crate) entries: Vec<(ObjId, Vec<Step>, ImageSpace)>,
    /// Правки потоков (`Scope::Object`): отрезок и новые байты, по местам.
    pub(crate) streams: Vec<(Span, Vec<u8>)>,
    pub(crate) edits: usize,
    pub(crate) warnings: Vec<Warning>,
    /// Изображения и маски (Р13): ключи словаря и новые данные.
    pub(crate) images: Vec<ImageEdit>,
    /// Держатели NChannel, процессное пространство которого не на профиле выхода
    /// вызывающего (S1-52 П1г, ревью диффа): `None` — пространство без держателя.
    pub(crate) process_off: BTreeSet<Option<ObjId>>,
    /// Шейдинги (Р14).
    pub(crate) shadings: Vec<ShadingEdit>,
    /// Перепись п. 10, если был проход наложения ([`Census`]).
    pub(crate) census: Option<Census>,
}

/// Перепись наложения закрасок вектором по единицам ([`op_key`]): без наложения; наложение
/// только при `/OPM 1`; только при `/OPM` ≠ 1; при обоих; из двух последних — у узора или
/// Indexed над единицей; мест цвета под наложением без `/OPM 1`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub none: usize,
    pub opm1: usize,
    pub other: usize,
    pub mixed: usize,
    pub wrapped: usize,
    pub sites: usize,
}

impl Conversion {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && self.edits == 0
            && self.images.is_empty()
            && self.shadings.is_empty()
    }
}

/// Пространство изображения после перевода.
#[derive(Clone, Debug)]
pub(crate) enum ImageSpace {
    Object(Object),
    /// DeviceN из процессных маски (биты C, M, Y, K) над DeviceCMYK; функция типа 4 —
    /// новый объект, один на маску ([`process_program`]).
    Process(u8),
    /// Indexed или узор над DeviceN следа (ревью диффа посадки 2, ч. 7, решение 3): массив,
    /// второй элемент которого (база) заменяется пространством `Process(маска)`.
    Wrapped(u8, Object),
}

impl ImageSpace {
    /// Маска DeviceN из процессных, если есть.
    pub(crate) fn mask(&self) -> Option<u8> {
        match self {
            ImageSpace::Object(_) => None,
            ImageSpace::Process(mask) | ImageSpace::Wrapped(mask, _) => Some(*mask),
        }
    }

    /// Значение пространства с готовыми функциями масок; функции нет — `None`.
    pub(crate) fn resolve(&self, functions: &BTreeMap<u8, ObjId>) -> Option<Object> {
        match self {
            ImageSpace::Object(object) => Some(object.clone()),
            ImageSpace::Process(mask) => functions.get(mask).map(|f| process_space(*mask, *f)),
            ImageSpace::Wrapped(mask, Object::Array(items)) => {
                let base = process_space(*mask, *functions.get(mask)?);
                let mut items = items.clone();
                if let Some(slot) = items.get_mut(1) {
                    *slot = base;
                }
                Some(Object::Array(items))
            }
            ImageSpace::Wrapped(_, other) => Some(other.clone()),
        }
    }
}

/// Правка словаря изображения или маски: `/ColorSpace` (с Indexed — `hival` и таблица),
/// прочие ключи, новые данные (`StreamData::Plain`).
#[derive(Clone, Debug)]
pub(crate) struct ImageEdit {
    pub(crate) id: ObjId,
    pub(crate) space: Option<(ImageSpace, Option<Table>)>,
    pub(crate) keys: Vec<(Name, Option<Object>)>,
    pub(crate) data: Option<Vec<u8>>,
}

/// Indexed: `hival` и таблица.
pub(crate) type Table = (i64, Vec<u8>);

/// Функция типа 4 DeviceN из процессных маски: словарь и программа.
pub(crate) fn process_function(mask: u8) -> (Dict, Vec<u8>) {
    let n = mask.count_ones() as usize;
    let mut dict = Dict::default();
    dict.insert(Name::new("FunctionType"), Object::Int(4));
    let unit = |count: usize| {
        Object::Array(
            (0..count)
                .flat_map(|_| [Object::Int(0), Object::Int(1)])
                .collect(),
        )
    };
    dict.insert(Name::new("Domain"), unit(n));
    dict.insert(Name::new("Range"), unit(4));
    (dict, process_program(mask))
}

/// Пространство `ImageSpace::Process` с готовой ссылкой на функцию.
pub(crate) fn process_space(mask: u8, function: ObjId) -> Object {
    Object::Array(vec![
        Object::Name(Name::new("DeviceN")),
        Object::Array(process_names(mask)),
        Object::Name(Name::new("DeviceCMYK")),
        Object::Ref(function),
    ])
}

/// Process mask (bit k = plane k) of the names that sit at a place of the CMYK
/// `/Components` `cmyk` (S1-50 C5b).
fn by_place<'a>(cmyk: &[Vec<u8>], names: impl Iterator<Item = &'a [u8]>) -> u8 {
    names.fold(0, |mask, name| {
        match ifpdf_content::process_place(cmyk.iter().map(Vec::as_slice), name) {
            Some(k) => mask | (1 << k),
            None => mask,
        }
    })
}

fn real(value: f32) -> Object {
    match ifpdf_model::Real::new(f64::from(value)) {
        Ok(real) => Object::Real(real),
        Err(_) => Object::Int(0),
    }
}

/// Куда пишет перевод.
#[derive(Clone, Debug)]
struct Out {
    /// Новое пространство: `/DeviceCMYK`, `/DeviceGray`, `/DeviceRGB` или запасное как
    /// в файле.
    space: Object,
    /// Устройство: значения обрезаются по [0, 1].
    device: bool,
}

/// Как переводятся значения пространства.
enum Conv {
    /// Separation или DeviceN целиком: функция оттенка в запасное; `tint` — её запись
    /// в файле (вид функции для шейдингов, Р14).
    Tint {
        /// Устойчивый номер для кеша значений (ревью диффа посадки 2, А-С1): не адрес.
        id: u64,
        function: Box<Function>,
        out: Out,
        tint: Object,
        /// The caller's composed function the definition is mapped to (decision 5).
        g: Option<ObjId>,
    },
    /// NChannel из переводимых и процессных: DeviceCMYK со смешением Р9.
    Mix { id: u64, parts: Vec<Part> },
    /// Узор с переводимой базой: компоненты базы.
    Pattern(Rc<Conv>),
    /// Indexed над переводимой базой: таблица переведена, индексы прежние; маска — база
    /// стала DeviceN следа (таблица — в каналах маски; ч. 7, решение 3).
    Indexed(Option<u8>),
}

enum Part {
    Process(usize),
    Spot(Box<Function>, Object),
    Skip,
}

impl Conv {
    /// Ключ кеша значений: номер перевода, у узора — его базы; Indexed значения не
    /// меняет (тождество одно на все).
    fn key(&self) -> u64 {
        match self {
            Conv::Tint { id, .. } | Conv::Mix { id, .. } => *id,
            Conv::Pattern(base) => base.key(),
            Conv::Indexed(_) => 0,
        }
    }

    fn inputs(&self) -> usize {
        match self {
            Conv::Tint { function, .. } => function.inputs(),
            Conv::Mix { parts, .. } => parts.len(),
            Conv::Pattern(base) => base.inputs(),
            Conv::Indexed(_) => 1,
        }
    }

    /// Значения в новом пространстве.
    /// Каждое вычисление функции — из бюджета `ops` правки (`Limits::function_ops`, как у
    /// рендера; ревью безопасности шага 2.3): оценка [`Function::cost`] списывается до
    /// вычисления, не хватает — `pdf.limit`.
    fn translate(&self, inputs: &[f32], ops: &Cell<u64>) -> Result<Vec<f32>, Error> {
        let eval = |function: &Function, inputs: &[f32]| spend_eval(function, inputs, ops);
        match self {
            Conv::Tint { function, out, .. } => {
                let mut values = eval(function, inputs)?;
                for value in &mut values {
                    if !value.is_finite() {
                        *value = 0.0;
                    }
                    if out.device {
                        *value = value.clamp(0.0, 1.0);
                    }
                }
                Ok(values)
            }
            Conv::Mix { parts, .. } => {
                let mut cmyk = [0f32; 4];
                for (part, value) in parts.iter().zip(inputs) {
                    match part {
                        Part::Process(k) => {
                            if let Some(slot) = cmyk.get_mut(*k) {
                                *slot = blend_process(*slot, *value);
                            }
                        }
                        Part::Spot(function, _) => {
                            let values = eval(function, &[*value])?;
                            for (slot, add) in cmyk.iter_mut().zip(values) {
                                *slot = blend_process(*slot, add);
                            }
                        }
                        Part::Skip => {}
                    }
                }
                Ok(cmyk.iter().map(|v| v.clamp(0.0, 1.0)).collect())
            }
            Conv::Pattern(base) => base.translate(inputs, ops),
            Conv::Indexed(_) => Ok(inputs.to_vec()),
        }
    }

    /// Начальный цвет после `cs` (§8.6.6.4: тон 1,0) — только у Separation и DeviceN.
    fn initial(&self, values: &mut Values) -> Result<Option<Vec<f32>>, Error> {
        match self {
            Conv::Tint { .. } | Conv::Mix { .. } => {
                Ok(Some(values.get(self, &vec![1.0; self.inputs()])?))
            }
            _ => Ok(None),
        }
    }

    /// Новые значения операндов `sc`/`scn` и имя узора; `None` — правки нет.
    /// Операнды — числа по числу входов пространства, у узора — и последнее имя (ISO 32000-2
    /// §8.6.8, табл. 73); иначе — отказ битого содержимого у места `site` (поток, смещение;
    /// повторное ревью диффа посадки 2, В-Ж3 (а)): перевод «как получится» менял бы рисунок.
    fn operands(
        &self,
        operands: &[Object],
        values: &mut Values,
        site: (ObjId, u64),
    ) -> Result<Option<Operands>, Error> {
        if matches!(self, Conv::Indexed(_)) {
            return Ok(None);
        }
        let pattern = matches!(self, Conv::Pattern(_));
        let (numbers, name) = match operands.split_last() {
            Some((Object::Name(name), rest)) if pattern => (rest, Some(name.clone())),
            _ => (operands, None),
        };
        if pattern && numbers.is_empty() {
            return Ok(None);
        }
        let bad = |what: &str| {
            malformed(format!(
                "stream {}, offset {}: sc/scn operands: {what} (the space expects numbers: {}{})",
                site.0.num,
                site.1,
                self.inputs(),
                if pattern { " and a pattern name" } else { "" }
            ))
        };
        if numbers.len() != self.inputs() {
            return Err(bad(&format!("{} numbers", numbers.len())));
        }
        if pattern && name.is_none() {
            return Err(bad("no pattern name"));
        }
        if numbers
            .iter()
            .any(|operand| !matches!(operand, Object::Int(_) | Object::Real(_)))
        {
            return Err(bad("not a number"));
        }
        let inputs: Vec<f32> = numbers.iter().map(number).collect();
        Ok(Some((values.get(self, &inputs)?, name)))
    }
}

/// Новые значения операндов и имя узора.
type Operands = (Vec<f32>, Option<Name>);

/// Единица пространства ([`op_key`]) и вид ([`op_unit`]).
type Unit = (Vec<u8>, u8);

/// Операнды `sc`/`scn`: значения и имя узора, через пробел.
fn operand_bytes(values: &[f32], name: Option<&Name>) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for value in values {
        write_number(&mut out, *value);
        out.push(b' ');
    }
    if let Some(name) = name {
        ifpdf_cos::write::object(&mut out, &Object::Name(name.clone()))
            .map_err(|e| Error::new("inks.malformed", e.message))?;
        out.push(b' ');
    }
    Ok(out)
}

/// Классы исполнений закраски вектором по стороне (п. 10 решений координатора по ревью
/// диффа посадки 2): наложение стороны выключено; включено при `/OPM 1`; включено при
/// `/OPM` ≠ 1.
const NO_OP: u8 = 1;
const OP_OPM1: u8 = 2;
const OP_OTHER: u8 = 4;

/// Единица решения о наложении: запись функции оттенка Separation или DeviceN в файле
/// (ссылка или прямой словарь) — одна у разбора записей ресурсов и у интерпретатора.
fn op_key(tint: &Object) -> Result<Vec<u8>, Error> {
    let mut key = Vec::new();
    ifpdf_cos::write::object(&mut key, tint).map_err(|e| malformed(e.message))?;
    Ok(key)
}

/// Запись функции оттенка разобранного пространства (как у [`Converter::parsed`]).
pub(crate) fn tint_record(tint: &Src) -> Object {
    match tint {
        Src::Value(value) => value.id().map_or_else(
            || value.object().cloned().unwrap_or(Object::Null),
            Object::Ref,
        ),
        Src::Inline(object) => object.clone(),
    }
}

/// Единица пространства закраски и вид: 0 — Separation или DeviceN, 1 — Indexed над ним,
/// 2 — узор над ним.
fn op_unit(space: &ColorSpace, depth: usize) -> Option<Unit> {
    if depth > DEPTH {
        return None;
    }
    match space {
        ColorSpace::Separation { tint, .. } | ColorSpace::DeviceN { tint, .. } => {
            op_key(&tint_record(tint)).ok().map(|key| (key, 0))
        }
        ColorSpace::Indexed { base, .. } => op_unit(base, depth + 1).map(|(key, _)| (key, 1)),
        ColorSpace::Pattern { base: Some(base) } => {
            op_unit(base, depth + 1).map(|(key, _)| (key, 2))
        }
        _ => None,
    }
}

/// Вычисление функции из бюджета `ops` правки (`Limits::function_ops`, как у рендера;
/// ревью безопасности шага 2.3): оценка [`Function::cost`] списывается до вычисления, не
/// хватает — `pdf.limit`.
fn spend_eval(function: &Function, inputs: &[f32], ops: &Cell<u64>) -> Result<Vec<f32>, Error> {
    let cost = function.cost().max(1);
    let left = ops.get();
    if left < cost {
        return Err(Error::new(
            "pdf.limit",
            "spot ink replacement: tint function work exceeds the function_ops limit",
        ));
    }
    ops.set(left - cost);
    let mut outputs = vec![0f32; function.outputs()];
    function
        .eval(inputs, &mut outputs, Reading::Gs)
        .map_err(|fault| {
            Error::new(
                "inks.convert_unsupported",
                format!("the tint function cannot be evaluated: {}", fault.name()),
            )
        })?;
    Ok(outputs)
}

/// Бюджет вычислений и кеш переведённых значений по (пространство, входы): повторы
/// одного цвета считаются один раз (до 2^20 записей, сверх — без кеша; Р15).
pub(crate) struct Values {
    ops: Cell<u64>,
    cache: BTreeMap<(u64, Vec<u32>), Vec<f32>>,
    /// Следующий номер перевода (с 1; 0 — Indexed).
    next: u64,
}

const CACHE: usize = 1 << 20;

impl Values {
    fn new(ops: u64) -> Values {
        Values {
            ops: Cell::new(ops),
            cache: BTreeMap::new(),
            next: 0,
        }
    }

    fn get(&mut self, conv: &Conv, inputs: &[f32]) -> Result<Vec<f32>, Error> {
        let key = (
            conv.key(),
            inputs.iter().map(|v| v.to_bits()).collect::<Vec<u32>>(),
        );
        if let Some(found) = self.cache.get(&key) {
            return Ok(found.clone());
        }
        let found = conv.translate(inputs, &self.ops)?;
        if self.cache.len() < CACHE {
            self.cache.insert(key, found.clone());
        }
        Ok(found)
    }

    /// Номер нового перевода.
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Функция вне перевода пространства (f шейдинга при выборке, Р14) — тот же бюджет.
    fn eval(&self, function: &Function, inputs: &[f32]) -> Result<Vec<f32>, Error> {
        spend_eval(function, inputs, &self.ops)
    }
}

fn number(object: &Object) -> f32 {
    match object {
        Object::Int(value) => *value as f32,
        Object::Real(real) => real.value() as f32,
        _ => 0.0,
    }
}

/// Кратчайшая запись f32 (рендер выхода прочтёт то же f32; Р14 — не длиннее 16 знаков
/// у значений [0, 1] не бывает больше).
fn write_number(out: &mut Vec<u8>, value: f32) {
    if value.fract() == 0.0 && value.abs() < 2_147_483_648.0 {
        out.extend_from_slice((value as i64).to_string().as_bytes());
    } else {
        out.extend_from_slice(format!("{value}").as_bytes());
    }
}

/// Перевод: краски, документ, разобранные пространства.
pub(crate) struct Converter<'d> {
    doc: &'d Document,
    targets: BTreeSet<Vec<u8>>,
    memo: BTreeMap<ObjId, Option<(Rc<Conv>, Object)>>,
    /// Прямые определения — по записи значения: одно на значение (Р16).
    direct: BTreeMap<Vec<u8>, Option<(Rc<Conv>, Object)>>,
    /// Переводы разобранных пространств: по записи функции оттенка и устройству.
    parsed_memo: BTreeMap<(Vec<u8>, bool, Option<ObjId>), Rc<Conv>>,
    /// Разобранные функции по ссылке (Б-С2).
    functions: BTreeMap<ObjId, Rc<Function>>,
    /// Композиции шейдингов по (f, g, домен) и новые функции по ним и маске (Б-С1).
    composed: BTreeMap<shading::ComposeKey, Rc<shading::Composed>>,
    made: BTreeMap<(shading::ComposeKey, Option<u8>), shading::NewFunction>,
    work: Work,
    limits: ColorLimits,
    values: Values,
    devicen: BTreeSet<Vec<u8>>,
    nchannel: usize,
    not_cmyk: BTreeSet<ObjId>,
    not_cmyk_direct: usize,
    /// Новые данные изображений всего — не больше `file_bytes` документа (Р15).
    new_bytes: u64,
    file_bytes: u64,
    /// Изображения, ссылающиеся на маску; `/Matte′` по маске и число переведённых.
    smask_users: BTreeMap<ObjId, usize>,
    mattes: BTreeMap<ObjId, (Object, usize)>,
    /// Места `Do` и `BI … EI` потоков: (поток, начало) → отрезок записи.
    calls: BTreeMap<(ObjId, u64), Span>,
    /// Встроенные изображения, ждущие решения о наложении.
    inlines: Vec<Inline>,
    /// Встроенные изображения вне `/Contents` с именем `/CS` от вызывающего (А-С2):
    /// (поток, начало `BI`).
    inline_names: BTreeSet<(ObjId, u64)>,
    paints_nothing: usize,
    /// Вид функций шейдингов по объекту и число разобранных узлов (Р14, Р15).
    shapes: BTreeMap<ObjId, Rc<crate::function::Shape>>,
    shape_nodes: usize,
    /// Шейдингов выборкой и под наложением с каналом типа 4 (предупреждения Р14).
    sampled: usize,
    /// Единицы ([`op_key`]), закрашенные хоть раз под наложением без `/OPM 1` (п. 10):
    /// запись переводится в DeviceN из процессных, не равных нулю тождественно.
    overprint: BTreeSet<Vec<u8>>,
    /// Маски процессных красок переводов этих единиц: номер перевода → маска.
    masks: BTreeMap<u64, u8>,
    /// Места `cs`/`sc`/`scn`, цвет которых закрашен под наложением без `/OPM 1`.
    op_sites: BTreeSet<(ObjId, u64)>,
    /// Закраски под наложением с нулём в канале следа по родам ([`VECTOR`], [`IMAGE`],
    /// [`SHADING`], [`PATTERN`]) и первый объект (поток закраски, изображение, держатель
    /// шейдинга).
    op_zero: [usize; 4],
    op_zero_at: Option<ObjId>,
    /// Нуль следа под наложением (ревью диффа посадки 2, ч. 8, решение 2).
    pub(crate) mode: OverprintZero,
    /// Закраски единиц под наложением при `/OPM 1` (ревью диффа посадки 2, ч. 6).
    opm1: BTreeMap<Vec<u8>, Opm1>,
    /// Переводы, решение п. 10 по которым принято (разбор записи и интерпретатора).
    decided: BTreeSet<u64>,
    /// Переводы с нулём наблюдаемой компоненты под наложением при `/OPM 1`: запись —
    /// DeviceN и при всех четырёх (DeviceCMYK при `/OPM 1` нуль не красит).
    full: BTreeSet<u64>,
    /// Единицы, закраски которых при `/OPM 1` уже в счёте `op_zero`.
    zero_units: BTreeSet<Vec<u8>>,
    /// Держатель разбираемого пространства (ресурсы, шейдинг, изображение): объект отказа
    /// NChannel с негодной функцией оттенка, если пространство прямое (ревью диффа посадки
    /// 2, ч. 4, решение 3).
    holder: Option<ObjId>,
    /// В документе есть наложение (проход наложения шёл): следы переводов считаются.
    risky: bool,
    /// След перевода (номер → по разбору, по вычислению): объединение следов его красок
    /// по всем пространствам документа и названные процессные (ревью диффа посадки 2, ч. 7,
    /// решение 1).
    traces: BTreeMap<u64, (u8, u8)>,
    /// Краска → группа красок, связанных общими DeviceN, и следы групп
    /// (по разбору, по вычислению; без названных процессных).
    groups: BTreeMap<Vec<u8>, usize>,
    group_traces: Vec<(u8, u8)>,
    /// Обзор пространств документа до решений: краски пространства и его собственные следы.
    survey: Option<Vec<Surveyed>>,
    /// С каким профилем сравнивается запасное ICCBased N = 4 (S1-52 П1г).
    destination: crate::plan::Destination<'d>,
    /// См. [`Conversion::process_off`].
    process_off: BTreeSet<Option<ObjId>>,
    /// The caller's alternate map and scope (S1-52 decisions 5 and 6).
    compose: crate::plan::Compose<'d>,
}

/// Запись обзора: краски пространства, собственные следы по разбору и по вычислению.
type Surveyed = (Vec<Vec<u8>>, u8, u8);

/// Предел числа проб функции оттенка при поиске следа (ревью диффа посадки 2, ч. 7,
/// решение 4).
pub(crate) const PROBE_LIMIT: usize = 4096;

/// Сетка проб следа (ревью диффа посадки 2, ч. 7, решение 4): один вход — k/1024, k = 0..=1024
/// (1 025 точек с концами); несколько — углы (при 2^n не больше четверти предела, иначе два:
/// все 0 и все 1), диагональ (все входы j/256), оси (каждый вход j/64 при прочих 0, затем при
/// прочих 1, пока не исчерпан предел) и грубая сетка с шагом 1/s, где (s + 1)^n не больше
/// остатка предела; всего не больше [`PROBE_LIMIT`].
pub(crate) fn probe_grid(n: usize) -> Vec<Vec<f32>> {
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return (0..=1024u16).map(|k| vec![f32::from(k) / 1024.0]).collect();
    }
    let mut out: Vec<Vec<f32>> = Vec::new();
    if n < 64 && (1usize << n) <= PROBE_LIMIT / 4 {
        for bits in 0..(1usize << n) {
            out.push((0..n).map(|i| ((bits >> i) & 1) as f32).collect());
        }
    } else {
        out.push(vec![0.0; n]);
        out.push(vec![1.0; n]);
    }
    for j in 1..256u16 {
        out.push(vec![f32::from(j) / 256.0; n]);
    }
    for rest in [0.0f32, 1.0] {
        for i in 0..n {
            for j in 1..64u8 {
                if out.len() >= PROBE_LIMIT {
                    return out;
                }
                let mut probe = vec![rest; n];
                if let Some(slot) = probe.get_mut(i) {
                    *slot = f32::from(j) / 64.0;
                }
                out.push(probe);
            }
        }
    }
    let room = PROBE_LIMIT.saturating_sub(out.len());
    let mut steps = 1usize;
    while (steps + 2)
        .checked_pow(u32::try_from(n).unwrap_or(u32::MAX))
        .is_some_and(|count| count <= room)
    {
        steps += 1;
    }
    if steps >= 2 {
        let total = (steps + 1).pow(u32::try_from(n).unwrap_or(0));
        for index in 0..total {
            let mut rest = index;
            let mut probe = Vec::with_capacity(n);
            for _ in 0..n {
                probe.push((rest % (steps + 1)) as f32 / steps as f32);
                rest /= steps + 1;
            }
            out.push(probe);
        }
    }
    out
}

/// Встроенное изображение с переводом: запись, словарь без `/CS` и `/D`, перевод.
struct Inline {
    span: Span,
    dict: Dict,
    tail: Vec<u8>,
    translated: Translated,
}

/// Краски `convert` (Р4): шаблоны `inks` минус `except`; процессные, `All`, `None` явно —
/// `inks.reserved`, через `*` — пропуск.
pub(crate) fn targets(
    convert: &Convert,
    case_sensitive: bool,
    universe: &BTreeSet<Vec<u8>>,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let compile = |list: &[String]| -> Result<Vec<Pattern>, Error> {
        let mut out = Vec::new();
        for text in list {
            let pieces = split(text).map_err(|message| Error::new("ticket.invalid", message))?;
            let pattern = Pattern::new(pieces, case_sensitive);
            if let Some(literal) = pattern.literal()
                && (process(literal) || literal == b"All" || ifpdf_content::no_ink(literal))
            {
                return Err(Error::new(
                    "inks.reserved",
                    format!("ink {text} is not converted: process or reserved"),
                ));
            }
            out.push(pattern);
        }
        Ok(out)
    };
    let inks = compile(&convert.inks)?;
    let except = compile(&convert.except)?;
    Ok(universe
        .iter()
        .filter(|name| inks.iter().any(|p| p.captures(name).is_some()))
        .filter(|name| !except.iter().any(|p| p.captures(name).is_some()))
        .cloned()
        .collect())
}

fn malformed(error: impl std::fmt::Display) -> Error {
    Error::new("inks.malformed", error.to_string())
}

impl<'d> Converter<'d> {
    pub(crate) fn new(doc: &'d Document, targets: BTreeSet<Vec<u8>>) -> Converter<'d> {
        let limits = ColorLimits::default();
        Converter {
            doc,
            targets,
            memo: BTreeMap::new(),
            direct: BTreeMap::new(),
            parsed_memo: BTreeMap::new(),
            functions: BTreeMap::new(),
            composed: BTreeMap::new(),
            made: BTreeMap::new(),
            work: Work::new(limits.decoded),
            values: Values::new(limits.function_ops),
            limits,
            devicen: BTreeSet::new(),
            nchannel: 0,
            not_cmyk: BTreeSet::new(),
            not_cmyk_direct: 0,
            new_bytes: 0,
            file_bytes: doc.store().limits().file_bytes as u64,
            smask_users: BTreeMap::new(),
            mattes: BTreeMap::new(),
            calls: BTreeMap::new(),
            inlines: Vec::new(),
            inline_names: BTreeSet::new(),
            paints_nothing: 0,
            shapes: BTreeMap::new(),
            shape_nodes: 0,
            sampled: 0,
            overprint: BTreeSet::new(),
            masks: BTreeMap::new(),
            op_sites: BTreeSet::new(),
            op_zero: [0; 4],
            op_zero_at: None,
            mode: OverprintZero::default(),
            opm1: BTreeMap::new(),
            decided: BTreeSet::new(),
            full: BTreeSet::new(),
            zero_units: BTreeSet::new(),
            holder: None,
            risky: false,
            traces: BTreeMap::new(),
            groups: BTreeMap::new(),
            group_traces: Vec::new(),
            survey: None,
            destination: crate::plan::Destination::Render,
            process_off: BTreeSet::new(),
            compose: crate::plan::Compose::default(),
        }
    }

    /// Решение п. 10 для перевода `conv` записи с функцией оттенка `tint` (в файле) и
    /// запасным DeviceCMYK; `named` — названные в исходном DeviceN процессные (биты C, M, Y,
    /// K), `names` — краски пространства. След перевода — [`Self::trace_of`].
    /// Запись — DeviceN следа, если единица закрашена под наложением без `/OPM 1` или под
    /// наложением при `/OPM 1` с нулём компоненты следа (там DeviceCMYK нуль не красит;
    /// решение 2 ч. 6); иначе — DeviceCMYK, как прежде.
    fn decide(
        &mut self,
        tint: Option<&Object>,
        conv: &Rc<Conv>,
        cmyk: bool,
        named: u8,
        names: &[Vec<u8>],
    ) -> Result<(), Error> {
        if !cmyk || !self.risky {
            return Ok(());
        }
        let Some(tint) = tint else {
            return Ok(());
        };
        if !self.decided.insert(conv.key()) {
            return Ok(());
        }
        let key = op_key(tint)?;
        let (_, probed) = self.trace_of(conv, named, names, &key)?;
        if self.survey.is_some() {
            return Ok(());
        }
        let other = self.overprint.contains(&key);
        if !other && !self.opm1.contains_key(&key) {
            return Ok(());
        }
        // Наблюдаемые под `/OPM 1` компоненты (ч. 8, решение 2): `erase` и `erase_vector` —
        // весь след (объект переведённой плашки красит все каналы следа, нулём тоже; ч. 6,
        // решение 2); `keep` — только названные процессные (вход красит их явно; ч. 6,
        // решение 1). В счёт предупреждения — нули всего следа при любом значении.
        let watch = match self.mode {
            OverprintZero::Keep => named,
            OverprintZero::Erase => probed,
            OverprintZero::EraseVector => probed,
        };
        let mut zeros = 0usize;
        let mut counted = 0usize;
        let mut first = None;
        if let Some(found) = self.opm1.get(&key) {
            for (vector, (count, at)) in &found.values {
                if vector.len() != conv.inputs() {
                    continue;
                }
                let inputs: Vec<f32> = vector.iter().map(|bits| f32::from_bits(*bits)).collect();
                let out = self.values.get(conv, &inputs)?;
                let zero = |mask: u8| {
                    out.iter()
                        .enumerate()
                        .any(|(k, v)| mask & (1 << k) != 0 && *v == 0.0)
                };
                if zero(probed) {
                    counted = counted.saturating_add(*count);
                    first = first.or(*at);
                }
                if zero(watch) {
                    zeros = zeros.saturating_add(*count);
                }
            }
        }
        // Маска — след по вычислению (сетка проб) при любом `/OPM` (повторное ревью диффа
        // посадки 2, решение 1): по разбору вида функции (тип 4 — «неизвестно», тип 0 — «не
        // нуль») канал вне следа попал бы в DeviceCMYK и при `/OPM` ≠ 1 выбивал бы фон.
        // Значение вне сетки ловит [`Self::masked`] — отказом.
        let mask = probed;
        if (other || zeros > 0) && mask != 0 {
            self.masks.insert(conv.key(), mask);
        }
        if zeros > 0 && mask != 0 {
            self.full.insert(conv.key());
        }
        if counted > 0 && self.zero_units.insert(key) {
            self.op_zero[VECTOR] = self.op_zero[VECTOR].saturating_add(counted);
            self.op_zero_at = self.op_zero_at.or(first);
        }
        Ok(())
    }

    /// След перевода `conv` (биты C, M, Y, K): по разбору — процессные, не равные нулю
    /// тождественно (те же функции, что у шейдингов), по вычислению — из них не нулевые хоть
    /// в одной пробе (сетка [`probe_grid`] и значения закрасок единицы `key` под `/OPM 1`;
    /// ревью диффа посадки 2, ч. 6 и ч. 7, решение 4). След — по краске (ч. 7, решение 1):
    /// к собственному добавляются следы групп красок `names` по всем пространствам
    /// документа (обзор до решений) и названные процессные `named` (вход красит их явно,
    /// нулём тоже; ч. 6, решение 1). При обзоре собственный след записывается, группы ещё
    /// нет.
    fn trace_of(
        &mut self,
        conv: &Rc<Conv>,
        named: u8,
        names: &[Vec<u8>],
        key: &[u8],
    ) -> Result<(u8, u8), Error> {
        let named = match &**conv {
            Conv::Mix { parts, .. } => parts.iter().fold(named, |m, part| match part {
                Part::Process(k) if *k < 4 => m | (1 << k),
                _ => m,
            }),
            _ => named,
        };
        let g = self.g_spec(conv)?;
        let parse = (0..4)
            .filter(|&k| g.zero(k) != crate::function::Zero::Yes)
            .fold(0u8, |m, k| m | (1 << k));
        let n = conv.inputs();
        let mut probes = probe_grid(n);
        if let Some(found) = self.opm1.get(key) {
            probes.extend(
                found
                    .values
                    .keys()
                    .filter(|vector| vector.len() == n)
                    .map(|vector| vector.iter().map(|bits| f32::from_bits(*bits)).collect()),
            );
        }
        let mut seen = 0u8;
        for probe in &probes {
            let out = self.values.get(conv, probe)?;
            for (k, v) in out.iter().enumerate().take(4) {
                if *v != 0.0 {
                    seen |= 1 << k;
                }
            }
            if seen & parse == parse {
                break;
            }
        }
        let own = (parse, seen & parse);
        if let Some(survey) = self.survey.as_mut() {
            survey.push((names.to_vec(), own.0, own.1));
            return Ok((own.0 | named, own.1 | named));
        }
        let mut group = own;
        for name in names {
            if let Some((p, s)) = self
                .groups
                .get(name)
                .and_then(|g| self.group_traces.get(*g))
            {
                group.0 |= p;
                group.1 |= s;
            }
        }
        let trace = (group.0 | named, group.1 | named);
        self.traces.insert(conv.key(), trace);
        Ok(trace)
    }

    /// Перевод с маской п. 10; все четыре — DeviceCMYK как прежде, кроме нуля под
    /// наложением при `/OPM 1` (тогда DeviceN всех четырёх).
    fn process_mask(&self, conv: &Conv) -> Option<u8> {
        match conv {
            Conv::Tint { .. } | Conv::Mix { .. } => self
                .masks
                .get(&conv.key())
                .copied()
                .filter(|m| *m != 0xF || self.full.contains(&conv.key())),
            _ => None,
        }
    }

    /// Маска базы Indexed или узора, ставшей DeviceN следа (ч. 7, решение 3).
    fn wrap_mask(&self, conv: &Conv) -> Option<u8> {
        match conv {
            Conv::Indexed(mask) => *mask,
            Conv::Pattern(base) => self.process_mask(base),
            _ => None,
        }
    }

    /// Значения места `site` по маске п. 10: под наложением компонента маски с нулём —
    /// в счёт `inks.convert_overprint_zero`; маска не из всех четырёх — только её
    /// компоненты.
    fn masked(
        &mut self,
        conv: &Conv,
        values: Vec<f32>,
        site: (ObjId, u64),
    ) -> Result<Vec<f32>, Error> {
        let Some(mask) = self.masks.get(&conv.key()).copied() else {
            return Ok(values);
        };
        if !matches!(
            conv,
            Conv::Tint { .. } | Conv::Mix { .. } | Conv::Pattern(_)
        ) || values.len() != 4
        {
            return Ok(values);
        }
        // След по вычислению (ч. 6) мог не застать канал: значение вне маски потерялось бы —
        // отказ, не тихая порча.
        if values
            .iter()
            .enumerate()
            .any(|(k, v)| mask & (1 << k) == 0 && *v != 0.0)
        {
            return Err(Error::new(
                "inks.convert_unsupported",
                format!(
                    "stream {}: the spot ink conversion under overprint gives an ink outside the trace found by probing the tint function",
                    site.0.num
                ),
            )
            .at(site.0));
        }
        if self.op_sites.contains(&site)
            && values
                .iter()
                .enumerate()
                .any(|(k, v)| mask & (1 << k) != 0 && *v == 0.0)
        {
            let kind = if matches!(conv, Conv::Pattern(_)) {
                PATTERN
            } else {
                VECTOR
            };
            self.zero_paints(kind, 1, site.0);
        }
        if mask == 0xF {
            return Ok(values);
        }
        Ok(values
            .into_iter()
            .enumerate()
            .filter(|(k, _)| mask & (1 << k) != 0)
            .map(|(_, v)| v)
            .collect())
    }

    /// Названные процессные краски имён DeviceN (биты C, M, Y, K).
    fn named_process<'a>(&self, names: impl Iterator<Item = &'a [u8]>) -> u8 {
        names.fold(0, |m, name| match PROCESS.iter().position(|p| *p == name) {
            Some(k) => m | (1 << k),
            None => m,
        })
    }

    /// `/Components` names of a CMYK `/Process` of NChannel attributes `attributes`
    /// ([`crate::walk::cmyk_components`]); empty for DeviceN (S1-50 C5b).
    fn nchannel_cmyk(&self, attributes: Option<&Object>) -> Result<Vec<Vec<u8>>, Error> {
        let Some(attributes) = attributes else {
            return Ok(Vec::new());
        };
        let attributes = self.deref(attributes)?;
        let nchannel = match attributes.as_dict().and_then(|dict| dict.get(b"Subtype")) {
            Some(subtype) => {
                matches!(self.deref(subtype)?, Object::Name(name) if name.as_bytes() == b"NChannel")
            }
            None => false,
        };
        match nchannel {
            true => crate::walk::cmyk_components(self.doc, &attributes),
            false => Ok(Vec::new()),
        }
    }

    /// Краски пространства для следа по краске: без процессных, `All`, `None` (ревью диффа
    /// посадки 2, ч. 7, решение 1).
    fn inks_of<'a>(&self, names: impl Iterator<Item = &'a [u8]>) -> Vec<Vec<u8>> {
        names
            .filter(|name| !process(name) && *name != b"All" && !ifpdf_content::no_ink(name))
            .map(<[u8]>::to_vec)
            .collect()
    }

    fn deref(&self, object: &Object) -> Result<Object, Error> {
        let mut object = object.clone();
        for _ in 0..DEPTH {
            let Object::Ref(id) = object else {
                return Ok(object);
            };
            object = match self.doc.value(id)? {
                Some(value) => value.object().cloned().unwrap_or(Object::Ref(id)),
                None => Object::Null,
            };
            if object == Object::Ref(id) {
                return Ok(object);
            }
        }
        Ok(object)
    }

    /// The caller's alternate map entry of the definition with the file's records
    /// `alternate` and `tint` (decision 5): the map, the new alternate and g's number.
    pub(crate) fn mapped(
        &self,
        alternate: &Object,
        tint: &Object,
    ) -> Option<(&'d crate::plan::Alternates, Name, ObjId)> {
        let alternates = self.compose.alternates?;
        let key = crate::plan::definition_key(self.doc, alternate, tint)?;
        let (name, id) = alternates.map.get(&key)?;
        Some((alternates, name.clone(), *id))
    }

    /// [`Self::mapped`] of a definition parsed by the interpreter: the new alternate and g's
    /// number. The state's alternate may stand for a Device alternate of the file
    /// (`/Default*`): a definition not in the map by its parsed alternate, with another
    /// definition of its tint function in the map, is not told from that one and refused.
    fn mapped_parsed(
        &self,
        alternate: &ColorSpace,
        tint: &Object,
    ) -> Result<Option<(Name, ObjId)>, Error> {
        let Some(alternates) = self.compose.alternates else {
            return Ok(None);
        };
        let key = crate::plan::space_key(alternate, tint);
        if let Some((name, id)) = key.as_ref().and_then(|key| alternates.map.get(key)) {
            return Ok(Some((name.clone(), *id)));
        }
        let device = matches!(
            alternate,
            ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
        );
        let record = crate::plan::tint_key(tint);
        let shared = alternates
            .map
            .range((record.clone(), Vec::new())..)
            .next()
            .is_some_and(|((other, _), _)| *other == record);
        if shared && !device {
            return Err(Error::new(
                "inks.convert_context",
                "inherited ink color: the alternate of its definition is not known",
            ));
        }
        Ok(None)
    }

    /// The alternate as the conversion takes it, the mapped one, else the file's; and g's
    /// number of a mapped definition.
    fn alternate_of(&self, alternate: Object, tint: &Object) -> (Object, Option<ObjId>) {
        match self.mapped(&alternate, tint) {
            Some((_, name, g)) => (Object::Name(name), Some(g)),
            None => (alternate, None),
        }
    }

    /// g's number of a `/Colorants` Separation over DeviceCMYK with the tint function record
    /// `tint`, if the caller's map has this definition. The mix sums CMYK, so a definition
    /// mapped to another alternate (g of 1 or 3 outputs) is refused, not summed.
    pub(crate) fn mapped_colorant(&self, tint: &Object) -> Result<Option<ObjId>, Error> {
        let alternate = Object::Name(Name::new("DeviceCMYK"));
        match self.mapped(&alternate, tint) {
            Some((_, name, g)) if name.as_bytes() == b"DeviceCMYK" => Ok(Some(g)),
            Some(_) => Err(Error::new(
                "inks.convert_unsupported",
                "NChannel colorant mix: the mapped alternate of a colorant is not DeviceCMYK",
            )),
            None => Ok(None),
        }
    }

    /// The caller's scope admits a definition of this kind with this alternate (decision 6).
    fn admits(&self, device_n: bool, alternate: Option<&[u8]>) -> Result<bool, Error> {
        let scope = &self.compose.scope;
        let kind = if device_n {
            scope.device_n
        } else {
            scope.separation
        };
        Ok(kind
            && scope
                .alternate
                .as_ref()
                .is_none_or(|name| alternate == Some(name.as_bytes())))
    }

    /// Device name of an alternate object, after dereferencing.
    fn alternate_name(&self, alternate: Option<&Object>) -> Result<Option<Vec<u8>>, Error> {
        Ok(match alternate.map(|o| self.deref(o)).transpose()? {
            Some(Object::Name(name)) => Some(name.as_bytes().to_vec()),
            _ => None,
        })
    }

    fn function(&mut self, object: &Object, g: Option<ObjId>) -> Result<Function, Error> {
        // A mapped tint function is read as g from the caller's document (decision 5).
        let (doc, object) = match (self.compose.alternates, g) {
            (Some(alternates), Some(id)) => (&alternates.functions, Object::Ref(id)),
            _ => (self.doc, object.clone()),
        };
        let node = match &object {
            Object::Ref(id) => match doc.value(*id)? {
                Some(value) => Node::Value(value),
                None => return Err(Error::new("inks.malformed", "no tint function")),
            },
            other => Node::Object(other.clone()),
        };
        let mut reader = Reader {
            doc,
            limits: &self.limits,
            work: &mut self.work,
            reading: Reading::Gs,
        };
        match Function::parse(&mut reader, node).map_err(malformed)? {
            Ok(function) => Ok(function),
            Err(broken) => Err(Error::new(
                "inks.malformed",
                format!("tint function: {}", broken.0),
            )),
        }
    }

    /// Функция по ссылке — один разбор на объект (ревью диффа посадки 2, Б-С2: f общая у
    /// многих шейдингов); прямая — разбор на каждый вызов.
    fn shared_function(&mut self, object: &Object) -> Result<Rc<Function>, Error> {
        let Object::Ref(id) = object else {
            return Ok(Rc::new(self.function(object, None)?));
        };
        if let Some(found) = self.functions.get(id) {
            return Ok(Rc::clone(found));
        }
        let function = Rc::new(self.function(object, None)?);
        self.functions.insert(*id, Rc::clone(&function));
        Ok(function)
    }

    /// Профиль ICCBased N = 4 равен профилю выхода: по умолчанию — выходному профилю
    /// рендера, иначе — по правилу вызывающего ([`crate::plan::Destination`]).
    fn output_profile(&mut self, id: ObjId) -> Result<bool, Error> {
        let same: &dyn Fn(&[u8]) -> bool = match self.destination {
            crate::plan::Destination::Render => &ifpdf_color::is_output_profile,
            crate::plan::Destination::Bytes(same) => same,
            crate::plan::Destination::Known(answer) => return Ok(answer),
        };
        let Some(value) = self.doc.value(id)? else {
            return Ok(false);
        };
        let Some(stream) = value.stream() else {
            return Ok(false);
        };
        let mut data = Vec::new();
        self.doc
            .decode(stream, self.limits.decoded, &mut self.work, |block| {
                data.extend_from_slice(block)
            })
            .map_err(malformed)?;
        Ok(same(&data))
    }

    /// Процессное пространство NChannel (`/Process /ColorSpace`) на профиле выхода:
    /// DeviceCMYK или ICCBased N = 4 по правилу [`Self::output_profile`]; нет записи — нет.
    fn process_on_destination(&mut self, attributes: &Dict) -> Result<bool, Error> {
        let process = match attributes.get(b"Process") {
            Some(object) => self.deref(object)?.as_dict().cloned().unwrap_or_default(),
            None => return Ok(false),
        };
        let space = match process.get(b"ColorSpace") {
            Some(object) => self.deref(object)?,
            None => return Ok(false),
        };
        match &space {
            Object::Name(name) => Ok(name.as_bytes() == b"DeviceCMYK"),
            Object::Array(items) => match (items.first(), items.get(1)) {
                (Some(Object::Name(family)), Some(Object::Ref(id)))
                    if family.as_bytes() == b"ICCBased" =>
                {
                    let n = self
                        .doc
                        .value(*id)?
                        .and_then(|v| v.dict().and_then(|d| d.get(b"N").cloned()));
                    Ok(matches!(n, Some(Object::Int(4))) && self.output_profile(*id)?)
                }
                _ => Ok(false),
            },
            _ => Ok(false),
        }
    }

    /// Запасное пространство (Р11, ответ (Б)): DeviceCMYK и ICCBased N = 4, равный
    /// выходному, — `/DeviceCMYK`; прочие — само запасное.
    fn out(&mut self, alternate: &Object, holder: Option<ObjId>) -> Result<Out, Error> {
        let resolved = self.deref(alternate)?;
        let device = |name: &str, _cmyk: bool| Out {
            space: Object::Name(Name::new(name)),
            device: true,
        };
        let other = |cmyk: bool, this: &mut Self| {
            if !cmyk {
                match holder {
                    Some(id) => {
                        this.not_cmyk.insert(id);
                    }
                    None => this.not_cmyk_direct += 1,
                }
            }
            Out {
                space: alternate.clone(),
                device: false,
            }
        };
        match &resolved {
            Object::Name(name) => match name.as_bytes() {
                b"DeviceCMYK" => Ok(device("DeviceCMYK", true)),
                b"DeviceGray" => Ok({
                    let _ = other(false, self);
                    device("DeviceGray", false)
                }),
                b"DeviceRGB" => Ok({
                    let _ = other(false, self);
                    device("DeviceRGB", false)
                }),
                _ => Err(Error::new(
                    "inks.convert_unsupported",
                    "the alternate colour space of the ink is not supported",
                )),
            },
            Object::Array(items) => match items.first() {
                Some(Object::Name(family)) if family.as_bytes() == b"ICCBased" => {
                    let id = match items.get(1) {
                        Some(Object::Ref(id)) => Some(*id),
                        _ => None,
                    };
                    let n = match id {
                        Some(id) => self
                            .doc
                            .value(id)?
                            .and_then(|v| v.dict().and_then(|d| d.get(b"N").cloned())),
                        None => None,
                    };
                    let four = matches!(n, Some(Object::Int(4)));
                    if four
                        && let Some(id) = id
                        && self.output_profile(id)?
                    {
                        return Ok(device("DeviceCMYK", true));
                    }
                    Ok(other(four, self))
                }
                Some(Object::Name(family))
                    if matches!(family.as_bytes(), b"Lab" | b"CalRGB" | b"CalGray") =>
                {
                    Ok(other(false, self))
                }
                _ => Err(Error::new(
                    "inks.convert_unsupported",
                    "the alternate colour space of the ink is not supported",
                )),
            },
            _ => Err(Error::new(
                "inks.convert_unsupported",
                "the alternate colour space of the ink is not supported",
            )),
        }
    }

    /// Пространство записи ресурса: перевод и новое значение; не переводится — `None`.
    fn space(
        &mut self,
        object: &Object,
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        if depth > DEPTH {
            return Err(Error::new(
                "pdf.limit",
                format!("nesting of colour spaces exceeds {DEPTH}"),
            ));
        }
        if let Object::Ref(id) = object {
            if let Some(known) = self.memo.get(id) {
                return Ok(known.clone());
            }
            let resolved = self.deref(object)?;
            let found = self.space_of(&resolved, Some(*id), depth)?;
            self.memo.insert(*id, found.clone());
            return Ok(found);
        }
        if !matches!(object, Object::Array(_)) {
            return Ok(None);
        }
        let mut key = Vec::new();
        ifpdf_cos::write::object(&mut key, object).map_err(|e| malformed(e.message))?;
        if let Some(known) = self.direct.get(&key) {
            return Ok(known.clone());
        }
        let found = self.space_of(object, None, depth)?;
        self.direct.insert(key, found.clone());
        Ok(found)
    }

    fn space_of(
        &mut self,
        object: &Object,
        id: Option<ObjId>,
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        let Object::Array(items) = object else {
            return Ok(None);
        };
        let family = match items.first() {
            Some(Object::Name(name)) => name.as_bytes().to_vec(),
            _ => return Ok(None),
        };
        let found = self.family(&family, items, id, depth)?;
        // Решение п. 10 — по записи функции оттенка в файле.
        if matches!(family.as_slice(), b"Separation" | b"DeviceN")
            && let Some((conv, space)) = &found
        {
            let cmyk = matches!(space, Object::Name(n) if n.as_bytes() == b"DeviceCMYK");
            let listed: Vec<Vec<u8>> = match items.get(1).map(|o| self.deref(o)).transpose()? {
                Some(Object::Array(list)) if family.as_slice() == b"DeviceN" => list
                    .iter()
                    .filter_map(|o| o.as_name().map(<[u8]>::to_vec))
                    .collect(),
                Some(Object::Name(name)) => vec![name.as_bytes().to_vec()],
                _ => Vec::new(),
            };
            let (named, components) = if family.as_slice() == b"DeviceN" {
                let components = self.nchannel_cmyk(items.get(4))?;
                let named = self.named_process(listed.iter().map(Vec::as_slice))
                    | by_place(&components, listed.iter().map(Vec::as_slice));
                (named, components)
            } else {
                (0, Vec::new())
            };
            let names: Vec<Vec<u8>> = self
                .inks_of(listed.iter().map(Vec::as_slice))
                .into_iter()
                .filter(|name| !components.contains(name))
                .collect();
            self.decide(items.get(3), conv, cmyk, named, &names)?;
        }
        Ok(found)
    }

    /// Пространство записи по семейству.
    fn family(
        &mut self,
        family: &[u8],
        items: &[Object],
        id: Option<ObjId>,
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        match family {
            b"Separation" => {
                let name = match items.get(1).map(|o| self.deref(o)).transpose()? {
                    Some(Object::Name(name)) => name.as_bytes().to_vec(),
                    _ => return Ok(None),
                };
                if !self.targets.contains(&name) {
                    return Ok(None);
                }
                let (alternate, tint) = (
                    items.get(2).cloned().unwrap_or(Object::Null),
                    items.get(3).cloned().unwrap_or(Object::Null),
                );
                if !self.admits(false, self.alternate_name(Some(&alternate))?.as_deref())? {
                    return Ok(None);
                }
                let (alternate, g) = self.alternate_of(alternate, &tint);
                let out = self.out(&alternate, id)?;
                let function = Box::new(self.function(&tint, g)?);
                let space = out.space.clone();
                Ok(Some((
                    Rc::new(Conv::Tint {
                        id: self.values.id(),
                        function,
                        out,
                        tint,
                        g,
                    }),
                    space,
                )))
            }
            b"DeviceN" => self.devicen(items, id),
            b"Pattern" => {
                let Some(base) = items.get(1) else {
                    return Ok(None);
                };
                // База — DeviceN следа: `[/Pattern <база>]` с заменой базы при записи
                // ([`ImageSpace::Wrapped`], ч. 7, решение 3).
                match self.space(base, depth + 1)? {
                    Some((conv, space)) => Ok(Some((
                        Rc::new(Conv::Pattern(conv)),
                        Object::Array(vec![Object::Name(Name::new("Pattern")), space]),
                    ))),
                    None => Ok(None),
                }
            }
            b"Indexed" | b"I" => self.indexed(items, depth),
            _ => Ok(None),
        }
    }

    fn devicen(
        &mut self,
        items: &[Object],
        id: Option<ObjId>,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        if !self.admits(true, self.alternate_name(items.get(2))?.as_deref())? {
            return Ok(None);
        }
        let names: Vec<Vec<u8>> = match items.get(1).map(|o| self.deref(o)).transpose()? {
            Some(Object::Array(list)) => list
                .iter()
                .filter_map(|o| match o {
                    Object::Name(name) => Some(name.as_bytes().to_vec()),
                    _ => None,
                })
                .collect(),
            _ => return Ok(None),
        };
        if !names.iter().any(|name| self.targets.contains(name)) {
            return Ok(None);
        }
        let attributes = match items.get(4) {
            Some(object) => self.deref(object)?,
            None => Object::Null,
        };
        let attributes = attributes.as_dict().cloned().unwrap_or_default();
        let nchannel = matches!(
            attributes.get(b"Subtype").map(|o| self.deref(o)).transpose()?,
            Some(Object::Name(name)) if name.as_bytes() == b"NChannel"
        );
        // `/Components` names of a CMYK `/Process` are process components by place, never
        // converted (S1-50 C5b; ISO 32000-2 §8.6.6.5).
        let cmyk = match nchannel {
            true => crate::walk::cmyk_components(self.doc, &Object::Dict(attributes.clone()))?,
            false => Vec::new(),
        };
        if !names
            .iter()
            .any(|name| self.targets.contains(name) && !cmyk.contains(name))
        {
            return Ok(None);
        }
        let others: Vec<String> = names
            .iter()
            .filter(|name| {
                !self.targets.contains(*name)
                    && !process(name)
                    && !cmyk.contains(*name)
                    && !ifpdf_content::no_ink(name)
            })
            .map(|name| ifpdf_info::name(name))
            .collect();
        if nchannel {
            if !others.is_empty() {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    format!(
                        "NChannel with the ink to convert and other spot inks ({}): a new NChannel without it is needed",
                        others.join(", ")
                    ),
                ));
            }
            // Функция оттенка NChannel при смешении не вычисляется, но с негодной такое
            // пространство не рисуют ни рендер, ни gs: перевод его не «чинит» (ревью диффа
            // посадки 2, ч. 4, решение 3).
            let tint = items.get(3).cloned().unwrap_or(Object::Null);
            let g = self.mapped(items.get(2).unwrap_or(&Object::Null), &tint);
            if let Err(error) = self.function(&tint, g.map(|(_, _, g)| g)) {
                return Err(match id.or(self.holder) {
                    Some(object) => error.at(object),
                    None => error,
                });
            }
            let colorants = match attributes.get(b"Colorants") {
                Some(object) => self.deref(object)?.as_dict().cloned().unwrap_or_default(),
                None => Dict::default(),
            };
            let mut parts = Vec::with_capacity(names.len());
            let mut whole = false;
            for name in &names {
                if let Some(k) = ifpdf_content::process_place(cmyk.iter().map(Vec::as_slice), name)
                    .or_else(|| PROCESS.iter().position(|p| *p == name.as_slice()))
                {
                    parts.push(Part::Process(k));
                    continue;
                }
                if !self.targets.contains(name) {
                    parts.push(Part::Skip);
                    continue;
                }
                let entry = match colorants.get(name) {
                    Some(object) => self.deref(object)?,
                    None => Object::Null,
                };
                let separation = match &entry {
                    Object::Array(list) if matches!(list.first(), Some(Object::Name(n)) if n.as_bytes() == b"Separation") =>
                    {
                        let (alternate, tint) = (list.get(2).cloned(), list.get(3).cloned());
                        match alternate.map(|o| self.deref(&o)).transpose()? {
                            Some(Object::Name(n)) if n.as_bytes() == b"DeviceCMYK" => tint,
                            _ => None,
                        }
                    }
                    _ => None,
                };
                match separation {
                    Some(tint) => {
                        let g = self.mapped_colorant(&tint)?;
                        let function = Box::new(self.function(&tint, g)?);
                        parts.push(Part::Spot(function, tint));
                    }
                    None => {
                        whole = true;
                        break;
                    }
                }
            }
            // Процессные компоненты толкуются в `/Process /ColorSpace` (ISO 32000-2,
            // таблица 71): не на профиле выхода вызывающего — смешение в DeviceCMYK меняет
            // цвет; вызывающий отказывает (S1-52 П1г, ревью диффа). Путь S1-43 прежний.
            if !whole
                && !matches!(self.destination, crate::plan::Destination::Render)
                && parts.iter().any(|part| matches!(part, Part::Process(_)))
                && !self.process_on_destination(&attributes)?
            {
                self.process_off.insert(self.holder.or(id));
            }
            if !whole {
                return Ok(Some((
                    Rc::new(Conv::Mix {
                        id: self.values.id(),
                        parts,
                    }),
                    Object::Name(Name::new("DeviceCMYK")),
                )));
            }
            self.nchannel += 1;
        } else if !others.is_empty() {
            self.devicen
                .extend(others.into_iter().map(String::into_bytes));
        }
        let alternate = items.get(2).cloned().unwrap_or(Object::Null);
        let tint = items.get(3).cloned().unwrap_or(Object::Null);
        let (alternate, g) = self.alternate_of(alternate, &tint);
        let out = self.out(&alternate, id)?;
        let function = Box::new(self.function(&tint, g)?);
        let space = out.space.clone();
        Ok(Some((
            Rc::new(Conv::Tint {
                id: self.values.id(),
                function,
                out,
                tint,
                g,
            }),
            space,
        )))
    }

    /// Indexed над переводимой базой (Р12, Р13): таблица переведена, база — новая.
    fn indexed(
        &mut self,
        items: &[Object],
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        let Some(base) = items.get(1) else {
            return Ok(None);
        };
        let Some((conv, space)) = self.space(base, depth + 1)? else {
            return Ok(None);
        };
        // База — DeviceN следа (ч. 7, решение 3): таблица — переведённые значения в каналах
        // следа (ISO 32000-1 §8.6.6.3 базу DeviceN допускает), база заменяется при записи.
        let mask = self.process_mask(&conv);
        if !matches!(&*conv, Conv::Tint { .. } | Conv::Mix { .. }) {
            return Err(Error::new(
                "inks.convert_unsupported",
                "Indexed over a pattern or Indexed",
            ));
        }
        let base = self.base(&self.out_of(&conv))?;
        let hival = match self.deref(items.get(2).unwrap_or(&Object::Null))? {
            Object::Int(v) if (0..=255).contains(&v) => v as usize,
            _ => {
                return Err(Error::new(
                    "inks.malformed",
                    "Indexed: hival is outside 0..=255",
                ));
            }
        };
        let lookup = match items.get(3) {
            Some(Object::Ref(id)) => match self.doc.value(*id)? {
                Some(value) => match (value.object(), value.stream()) {
                    (Some(Object::Str(bytes)), _) => bytes.clone(),
                    (_, Some(stream)) => {
                        let mut data = Vec::new();
                        self.doc
                            .decode(stream, 1 << 20, &mut self.work, |b| {
                                data.extend_from_slice(b)
                            })
                            .map_err(malformed)?;
                        data
                    }
                    _ => Vec::new(),
                },
                None => Vec::new(),
            },
            Some(Object::Str(bytes)) => bytes.clone(),
            _ => Vec::new(),
        };
        let n = conv.inputs();
        let mut table = Vec::new();
        for i in 0..=hival {
            let inputs: Vec<f32> = (0..n)
                .map(|k| f32::from(lookup.get(i * n + k).copied().unwrap_or(0)) / 255.0)
                .collect();
            let values = self.values.get(&conv, &inputs)?;
            match mask {
                Some(mask) => {
                    if values
                        .iter()
                        .enumerate()
                        .any(|(k, v)| mask & (1 << k) == 0 && *v != 0.0)
                    {
                        let error = Error::new(
                            "inks.convert_unsupported",
                            "Indexed: the conversion of a table entry gives an ink outside the trace found by probing the tint function",
                        );
                        return Err(match self.holder {
                            Some(holder) => error.at(holder),
                            None => error,
                        });
                    }
                    for (k, v) in values.iter().enumerate().take(4) {
                        if mask & (1 << k) != 0 {
                            table.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
                        }
                    }
                }
                None => base.quantize(&values, &mut table),
            }
        }
        let _ = space;
        Ok(Some((
            Rc::new(Conv::Indexed(mask)),
            Object::Array(vec![
                Object::Name(Name::new("Indexed")),
                base.space,
                Object::Int(hival as i64),
                Object::Str(table),
            ]),
        )))
    }

    /// Закраски рода `kind` с нулём следа под наложением — в счёт предупреждения.
    pub(crate) fn zero_paints(&mut self, kind: usize, paints: usize, at: ObjId) {
        if let Some(slot) = self.op_zero.get_mut(kind) {
            *slot = slot.saturating_add(paints);
        }
        self.op_zero_at.get_or_insert(at);
    }

    /// Маска изображения под наложением (`paints` закрасок; ревью диффа посадки 2, ч. 7,
    /// решение 2; ч. 8, решение 2): `erase` — весь след, нулём тоже; `keep` и `erase_vector`
    /// — каналы, не нулевые хоть в одном отсчёте. Отсчёт вне следа — отказ при любом
    /// значении. Канал следа, нулевой во всех отсчётах, и записанный канал, нулевой хоть в
    /// одном отсчёте или записи таблицы, — закраски в счёт `inks.convert_overprint_zero`.
    fn image_mask(&mut self, found: &Translated, at: ObjId, paints: usize) -> Result<u8, Error> {
        let trace = found.overprint_mask(at)?;
        let nonzero = found.nonzero();
        let mask = match self.mode {
            OverprintZero::Erase => trace,
            OverprintZero::Keep | OverprintZero::EraseVector => nonzero,
        };
        // В счёт — и записанный канал с возможным нулевым отсчётом (М1): он стирает при
        // любом значении параметра.
        if trace & !nonzero != 0 || found.zero_in(mask) {
            self.zero_paints(IMAGE, paints, at);
        }
        Ok(mask)
    }

    /// Предупреждения о задетых красках и не-CMYK результате.
    pub(crate) fn warnings(&self) -> Vec<Warning> {
        let mut out = Vec::new();
        if !self.devicen.is_empty() {
            let names: Vec<String> = self.devicen.iter().map(|n| ifpdf_info::name(n)).collect();
            out.push(Warning {
                object: None,
                code: "inks.convert_devicen",
                text: format!(
                    "DeviceN with the ink to convert was converted as a whole: {} went to process colours too",
                    names.join(", ")
                ),
            });
        }
        if self.nchannel > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_nchannel",
                text: format!(
                    "NChannel without a /Colorants entry of Separation DeviceCMYK for the ink to convert was converted as a whole: {}",
                    self.nchannel
                ),
            });
        }
        let zero: usize = self.op_zero.iter().sum();
        if zero > 0 {
            let [vector, image, shading, pattern] = self.op_zero;
            let mode = match self.mode {
                OverprintZero::Keep => {
                    "keep: a zero of the trace paints nothing (a vector and a pattern at /OPM ≠ 1 erase)"
                }
                OverprintZero::Erase => "erase: a zero of the trace erases the channel for all",
                OverprintZero::EraseVector => {
                    "erase_vector: a zero of the trace erases the channel for a vector (and for a pattern at /OPM ≠ 1)"
                }
            };
            out.push(Warning {
                object: None,
                code: "inks.convert_overprint_zero",
                text: format!(
                    "paintings under overprint with a zero in a process ink of the conversion trace (in the input they erase the plate of their own ink): {zero}: vector {vector}, images with a possible zero {image}, shadings {shading}, patterns {pattern}; overprint_zero = {mode}; the first is in object {}",
                    self.op_zero_at.map_or(0, |id| id.num)
                ),
            });
        }
        if self.paints_nothing > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_paints_nothing",
                text: format!(
                    "images and shadings under overprint without painting channels removed: {}",
                    self.paints_nothing
                ),
            });
        }
        if self.sampled > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_sampled",
                text: format!(
                    "shadings whose function was converted by sampling (1024 samples per piece): {}",
                    self.sampled
                ),
            });
        }
        let not_cmyk = self.not_cmyk.len() + self.not_cmyk_direct;
        if not_cmyk > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_not_cmyk",
                text: format!("definitions converted to a space other than CMYK: {not_cmyk}"),
            });
        }
        out
    }
}

/// Цвет состояния в проходе по потоку.
#[derive(Clone)]
enum Cur {
    Known(Option<Rc<Conv>>),
    /// От вызывающего: решает интерпретатор.
    Inherited,
}

/// Место, которое решает интерпретатор: поток, начало оператора, заливка или обводка,
/// `cs` (вставка начального цвета) или `sc` (операнды).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Need {
    stream: ObjId,
    offset: u64,
    stroke: bool,
    set: bool,
}

/// Правки потоков без повторов: одно место — одна правка, разные — `inks.convert_context`.
/// В потоках, которые проходятся больше одного раза (общая часть `/Contents`, глиф в
/// двух шрифтах), записывается и решение «без правки» (ревью диффа посадки 2, А-С3):
/// место, которое один проход правит, а другой нет, — тоже `inks.convert_context` (Р12).
#[derive(Default)]
struct Edits {
    by_place: BTreeMap<(ObjId, u64, u64), (Span, Vec<u8>)>,
    /// Потоки, которые проходятся больше одного раза.
    shared: BTreeSet<ObjId>,
    /// Места общих потоков без правки.
    kept: BTreeSet<(ObjId, u64, u64)>,
    /// Оценка памяти правок, мест без правки и мест для интерпретатора, байт: не больше
    /// `cap` (`Limits::edit_memory`; ревью диффа посадки 2, А-С5), сверх — `pdf.limit`
    /// до роста. По умолчанию 256 МиБ — около 1,6·10⁶ правок `sc` (бомба A12 «10⁶ `scn`» —
    /// в пределе; поток 64 МиБ из `0.5 scn` — 8·10⁶ правок — нет).
    held: usize,
    cap: usize,
}

/// Бюджет повторной распаковки общих потоков на `prepare` (ревью диффа посадки 2, А-М4):
/// первый проход потока даром, каждый следующий списывает его распакованный размер
/// (размер — счётом распаковки без буфера при втором проходе, один раз на поток).
struct Repeats {
    left: usize,
    cap: usize,
    passed: BTreeMap<ObjId, Option<usize>>,
}

impl Repeats {
    fn new(cap: usize) -> Repeats {
        Repeats {
            left: cap,
            cap,
            passed: BTreeMap::new(),
        }
    }

    /// Проход потока `id`; общий (`Edits::shared`) и уже пройденный — списать размер.
    fn charge(&mut self, doc: &Document, id: ObjId, edits: &mut Edits) -> Result<(), Error> {
        if !edits.shared.contains(&id) {
            return Ok(());
        }
        let size = match self.passed.get(&id) {
            None => {
                edits.charge(NODE + size_of::<(ObjId, Option<usize>)>(), "shared streams")?;
                self.passed.insert(id, None);
                return Ok(());
            }
            Some(Some(size)) => *size,
            Some(None) => {
                let parsed = doc.get(id)?;
                let Some(Body::Stream(stream)) = parsed.as_deref().map(|p| &p.body) else {
                    return Ok(());
                };
                let cap = ifpdf_content::Limits::default().decoded;
                let mut size = 0usize;
                doc.decode(stream, cap, &mut Work::new(cap), |block| {
                    size += block.len()
                })
                .map_err(Error::from)?;
                self.passed.insert(id, Some(size));
                size
            }
        };
        self.left = self.left.checked_sub(size).ok_or_else(|| {
            Error::new(
                "pdf.limit",
                format!(
                    "spot ink replacement: repeated decompression of shared streams exceeds the Limits::repeat_decoded limit ({} bytes, {} MiB per document); exhausted: stream {} ({size} bytes decompressed)",
                    self.cap,
                    self.cap >> 20,
                    id.num
                ),
            )
            .at(id)
        })?;
        Ok(())
    }
}

/// Текст `pdf.limit` предела оценки памяти правок: предел и чем он исчерпан.
fn held_limit(cap: usize, held: usize, what: &str) -> Error {
    Error::new(
        "pdf.limit",
        format!(
            "spot ink replacement: the memory estimate of stream edits, {held} bytes, exceeds the Limits::edit_memory limit ({cap} bytes, {} MiB per document); exhausted: {what}",
            cap >> 20
        ),
    )
}

/// Оценка памяти записи `BTreeMap`/`BTreeSet` сверх ключа и значения: узел и выделение.
const NODE: usize = 48;

fn place_key(span: &Span) -> (ObjId, u64, u64) {
    (span.from.stream.id(), span.from.offset, span.to.offset)
}

fn conflict(id: ObjId) -> Error {
    Error::new(
        "inks.convert_context",
        format!(
            "the shared part of stream {} is converted differently on different pages",
            id.num
        ),
    )
    .at(id)
}

impl Edits {
    /// Оценка памяти новой записи — до вставки; `what` — род записи для текста предела.
    fn charge(&mut self, bytes: usize, what: &str) -> Result<(), Error> {
        self.held = self.held.saturating_add(bytes);
        if self.held > self.cap {
            return Err(held_limit(
                self.cap,
                self.held,
                &format!(
                    "{what} (colour edits {}, places without an edit {})",
                    self.by_place.len(),
                    self.kept.len()
                ),
            ));
        }
        Ok(())
    }

    fn put(&mut self, span: Span, bytes: Vec<u8>) -> Result<(), Error> {
        let key = place_key(&span);
        if self.kept.contains(&key) {
            return Err(conflict(key.0));
        }
        match self.by_place.get(&key) {
            Some((_, old)) if *old != bytes => Err(conflict(key.0)),
            Some(_) => Ok(()),
            None => {
                self.charge(
                    size_of::<((ObjId, u64, u64), (Span, Vec<u8>))>() + bytes.len() + NODE,
                    "colour edits",
                )?;
                self.by_place.insert(key, (span, bytes));
                Ok(())
            }
        }
    }

    /// Место для интерпретатора ([`Need`]): в той же оценке.
    fn need(&mut self, needs: &mut BTreeMap<Need, Vec<u8>>, need: Need) -> Result<(), Error> {
        if let std::collections::btree_map::Entry::Vacant(slot) = needs.entry(need) {
            self.charge(
                size_of::<(Need, Vec<u8>)>() + NODE,
                "places for the interpreter",
            )?;
            slot.insert(Vec::new());
        }
        Ok(())
    }

    /// Место без правки: в общем потоке запоминается; правка там же — конфликт.
    fn keep(&mut self, span: Span) -> Result<(), Error> {
        let key = place_key(&span);
        if !self.shared.contains(&key.0) {
            return Ok(());
        }
        if self.by_place.contains_key(&key) {
            return Err(conflict(key.0));
        }
        if !self.kept.contains(&key) {
            self.charge(
                size_of::<(ObjId, u64, u64)>() + NODE,
                "places without an edit",
            )?;
            self.kept.insert(key);
        }
        Ok(())
    }
}

fn op_bytes(values: &[f32], op: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        write_number(&mut out, *value);
        out.push(b' ');
    }
    out.extend_from_slice(op);
    out
}

/// Поток прохода: пространства `/ColorSpace` своих ресурсов; часть `/Contents` или нет.
struct Stream<'s> {
    spaces: Option<ResourceCategory<'s>>,
    page: bool,
    /// Вид аннотации (`/AP`): начинается с DeviceGray, как часть `/Contents` (бриф Р12;
    /// ревью диффа посадки 2, А-М1); имя вне своих ресурсов — как у формы.
    appearance: bool,
}

/// Цвет заливки и обводки в проходе и стек `q`.
struct PassState {
    fill: Cur,
    stroke: Cur,
    stack: Vec<(Cur, Cur)>,
}

impl Converter<'_> {
    fn lookup(
        &mut self,
        spaces: &Option<ResourceCategory<'_>>,
        name: &[u8],
    ) -> Result<Option<Object>, Error> {
        let Some(spaces) = spaces else {
            return Ok(None);
        };
        Ok(spaces.lookup(name)?.value.map(|value| match value.id() {
            Some(id) => Object::Ref(id),
            None => value.object().cloned().unwrap_or(Object::Null),
        }))
    }

    /// Проход по потоку `target` (Р12): записи по одной, без вектора (А-С5).
    fn pass(
        &mut self,
        target: OpTarget<'_, '_>,
        stream: &Stream,
        edits: &mut Edits,
        needs: &mut BTreeMap<Need, Vec<u8>>,
    ) -> Result<(), Error> {
        let start = if stream.page || stream.appearance {
            Cur::Known(None)
        } else {
            Cur::Inherited
        };
        let mut state = PassState {
            fill: start.clone(),
            stroke: start,
            stack: Vec::new(),
        };
        let mut failed = None;
        let doc = self.doc;
        each_operator(doc, target, &mut |record| match self
            .step(&record, stream, &mut state, edits, needs)
        {
            Ok(()) => true,
            Err(error) => {
                failed = Some(error);
                false
            }
        })?;
        match failed {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Одна запись прохода.
    fn step(
        &mut self,
        record: &OpRecord,
        stream: &Stream,
        state: &mut PassState,
        edits: &mut Edits,
        needs: &mut BTreeMap<Need, Vec<u8>>,
    ) -> Result<(), Error> {
        let PassState {
            fill,
            stroke,
            stack,
        } = state;
        let name = record.name.as_slice();
        match name {
            b"q" => stack.push((fill.clone(), stroke.clone())),
            b"Q" => {
                if let Some((f, s)) = stack.pop() {
                    *fill = f;
                    *stroke = s;
                }
            }
            b"g" | b"rg" | b"k" => *fill = Cur::Known(None),
            b"G" | b"RG" | b"K" => *stroke = Cur::Known(None),
            b"cs" | b"CS" => {
                let is_stroke = name == b"CS";
                let space = match record.operands.last() {
                    Some(Object::Name(space)) => space.as_bytes().to_vec(),
                    _ => return Ok(()),
                };
                let cur = if matches!(
                    space.as_slice(),
                    b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"
                ) {
                    Cur::Known(None)
                } else {
                    match self.lookup(&stream.spaces, &space)? {
                        Some(object) => Cur::Known(self.space(&object, 0)?.map(|(c, _)| c)),
                        // Имени нет в ресурсах страницы — рендер его не найдёт.
                        None if stream.page => Cur::Known(None),
                        None => {
                            edits.need(
                                needs,
                                Need {
                                    stream: record.span.from.stream.id(),
                                    offset: record.span.from.offset,
                                    stroke: is_stroke,
                                    set: true,
                                },
                            )?;
                            Cur::Inherited
                        }
                    }
                };
                let at = Span {
                    from: record.span.to,
                    to: record.span.to,
                };
                match &cur {
                    Cur::Known(Some(conv)) => match conv.initial(&mut self.values)? {
                        Some(values) => {
                            let site = (record.span.from.stream.id(), record.span.from.offset);
                            let values = self.masked(conv, values, site)?;
                            let op: &[u8] = if is_stroke { b"SC" } else { b"sc" };
                            edits.put(at, op_bytes(&values, op))?;
                        }
                        None => edits.keep(at)?,
                    },
                    Cur::Known(None) => edits.keep(at)?,
                    Cur::Inherited => {}
                }
                if is_stroke {
                    *stroke = cur;
                } else {
                    *fill = cur;
                }
            }
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                let is_stroke = name.first() == Some(&b'S');
                let cur = if is_stroke { &*stroke } else { &*fill };
                match cur {
                    Cur::Known(Some(conv)) => {
                        let site = (record.span.from.stream.id(), record.span.from.offset);
                        match conv.operands(&record.operands, &mut self.values, site)? {
                            Some((values, pattern)) => {
                                let values = self.masked(conv, values, site)?;
                                let mut bytes = operand_bytes(&values, pattern.as_ref())?;
                                bytes.extend_from_slice(name);
                                edits.put(record.span, bytes)?;
                            }
                            None => edits.keep(record.span)?,
                        }
                    }
                    Cur::Known(None) => edits.keep(record.span)?,
                    Cur::Inherited => {
                        edits.need(
                            needs,
                            Need {
                                stream: record.span.from.stream.id(),
                                offset: record.span.from.offset,
                                stroke: is_stroke,
                                set: false,
                            },
                        )?;
                    }
                }
            }
            b"BI" | b"Do" | b"sh" => {
                let key = (record.span.from.stream.id(), record.span.from.offset);
                // Место вызова — в оценке памяти правок до вставки (ревью безопасности А-С5).
                if let std::collections::btree_map::Entry::Vacant(slot) = self.calls.entry(key) {
                    edits.charge(
                        size_of::<((ObjId, u64), Span)>() + NODE,
                        "places of Do/sh/BI calls",
                    )?;
                    slot.insert(record.span);
                }
                if name == b"BI" {
                    let before = (self.inlines.len(), self.inline_names.len());
                    self.inline(stream, record)?;
                    if before == (self.inlines.len(), self.inline_names.len()) {
                        edits.keep(record.span)?;
                    }
                    // Ждущее решения о наложении изображение — в оценке памяти правок.
                    if self.inlines.len() > before.0
                        && let Some(inline) = self.inlines.last()
                    {
                        edits.charge(
                            size_of::<Inline>()
                                + inline.tail.len()
                                + inline.translated.values.len()
                                + NODE,
                            "inline images awaiting an overprint decision",
                        )?;
                    }
                    if self.inline_names.len() > before.1 {
                        edits.charge(
                            size_of::<(ObjId, u64)>() + NODE,
                            "inline images with a space name",
                        )?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Встроенное изображение (Р12): `/CS` переводимой Separation с запасным Device —
    /// `Indexed` в словаре `BI`, `/D` свёрнут в таблицу; прочие переводимые — отказ.
    /// Запись `BI` — после решения о наложении ([`Converter::finish_inline`]).
    fn inline(&mut self, stream: &Stream, record: &OpRecord) -> Result<(), Error> {
        let Some(inline) = &record.inline else {
            return Ok(());
        };
        let Some(dict) = &inline.dict else {
            return Ok(());
        };
        let key = |short: &[u8], long: &[u8]| dict.get(short).or_else(|| dict.get(long)).cloned();
        let Some(cs) = key(b"CS", b"ColorSpace") else {
            return Ok(());
        };
        let object = match &cs {
            Object::Name(name) if is_device(name.as_bytes()) => return Ok(()),
            Object::Name(name) => match self.lookup(&stream.spaces, name.as_bytes())? {
                Some(object) => object,
                // Имени нет в ресурсах страницы — рендер его не найдёт.
                None if stream.page => return Ok(()),
                // Вне `/Contents` имя берётся у вызывающего (ревью диффа посадки 2,
                // А-С2): пространство по исполнениям решает интерпретатор.
                None => {
                    self.inline_names
                        .insert((record.span.from.stream.id(), record.span.from.offset));
                    return Ok(());
                }
            },
            other => other.clone(),
        };
        let Some((conv, _)) = self.space(&object, 0)? else {
            return Ok(());
        };
        // Indexed над переводимой краской в ресурсах: запись ресурса переведена (таблица),
        // индексы `BI` прежние — правки нет (В6).
        if matches!(&*conv, Conv::Indexed(_)) && matches!(cs, Object::Name(_)) {
            return Ok(());
        }
        let refuse =
            |why: &str| Error::new("inks.convert_unsupported", format!("inline image: {why}"));
        let Conv::Tint { out, .. } = &*conv else {
            return Err(refuse("Indexed or a pattern over the ink to convert"));
        };
        let out = &out.clone();
        if !out.device || conv.inputs() != 1 {
            return Err(refuse("the alternate is not Device or DeviceN"));
        }
        let int = |o: Option<Object>| match o {
            Some(Object::Int(v)) => Some(v),
            _ => None,
        };
        let bpc = int(key(b"BPC", b"BitsPerComponent")).unwrap_or(8);
        if !matches!(bpc, 1 | 2 | 4 | 8) || key(b"IM", b"ImageMask") == Some(Object::Bool(true)) {
            return Err(refuse("depth is not 1, 2, 4, 8, or a stencil mask"));
        }
        let (d0, d1) = match key(b"D", b"Decode") {
            Some(Object::Array(list)) => (
                list.first().map_or(0.0, number),
                list.get(1).map_or(1.0, number),
            ),
            _ => (0.0, 1.0),
        };
        let hival = (1u32 << bpc) - 1;
        let base = self.base(out)?;
        let mut table = Vec::new();
        for i in 0..=hival {
            let t = d0 + i as f32 * (d1 - d0) / hival as f32;
            let values = self.values.get(&conv, &[t])?;
            base.quantize(&values, &mut table);
        }
        let mut new = Dict::default();
        for (name, value) in dict.iter() {
            if !matches!(name.as_bytes(), b"CS" | b"ColorSpace" | b"D" | b"Decode") {
                new.insert(name.clone(), value.clone());
            }
        }
        self.inlines.push(Inline {
            span: record.span,
            dict: new,
            tail: inline.tail.clone(),
            translated: Translated {
                base,
                hival: Some(i64::from(hival)),
                values: table,
                keys: Vec::new(),
                dct: None,
                trace: self.traces.get(&conv.key()).map(|t| t.1),
                process: None,
            },
        });
        Ok(())
    }

    /// Запись `BI` с пространством `space` (Indexed над ним с таблицей); под наложением
    /// без красящих каналов — `BI … EI` убирается.
    fn finish_inline(
        &mut self,
        inline: &Inline,
        op: Option<bool>,
        edits: &mut Edits,
    ) -> Result<(), Error> {
        let translated = Translated {
            base: inline.translated.base.clone(),
            hival: inline.translated.hival,
            values: inline.translated.values.clone(),
            keys: Vec::new(),
            dct: None,
            trace: inline.translated.trace,
            process: None,
        };
        let base = match &translated.base.space {
            Object::Name(n) if n.as_bytes() == b"DeviceCMYK" => Object::Name(Name::new("CMYK")),
            Object::Name(n) if n.as_bytes() == b"DeviceGray" => Object::Name(Name::new("G")),
            _ => Object::Name(Name::new("RGB")),
        };
        if translated.base.cmyk && op == Some(true) {
            let mask = self.image_mask(&translated, inline.span.from.stream.id(), 1)?;
            if mask == 0 {
                self.paints_nothing += 1;
                return edits.put(inline.span, Vec::new());
            }
            // Особое пространство прямо в `BI` стандарт не допускает (ISO 32000-1 §8.9.7,
            // ревью диффа посадки 2, Б-Ж1): DeviceN из процессных — только через имя
            // ресурса `/ColorSpace` (строка очереди).
            if mask != 0xF {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    format!(
                        "stream {}: an inline image under overprint needs a DeviceN of process inks, and a special space is not written in BI (§8.9.7)",
                        inline.span.from.stream.id().num
                    ),
                )
                .at(inline.span.from.stream.id()));
            }
        }
        let mut new = inline.dict.clone();
        new.insert(
            Name::new("CS"),
            Object::Array(vec![
                Object::Name(Name::new("I")),
                base,
                Object::Int(translated.hival.unwrap_or(0)),
                Object::Str(translated.values),
            ]),
        );
        let mut bytes = b"BI".to_vec();
        for (name, value) in new.iter() {
            bytes.push(b' ');
            ifpdf_cos::write::object(&mut bytes, &Object::Name(name.clone()))
                .map_err(|e| malformed(e.message))?;
            bytes.push(b' ');
            ifpdf_cos::write::object(&mut bytes, value).map_err(|e| malformed(e.message))?;
        }
        bytes.push(b'\n');
        bytes.extend_from_slice(&inline.tail);
        edits.put(inline.span, bytes)
    }
}

/// Имя пространства Device в словаре `BI` (§8.9.7, таблица 91): полное или сокращение;
/// в ресурсах его не ищут.
fn is_device(name: &[u8]) -> bool {
    matches!(
        name,
        b"G" | b"RGB" | b"CMYK" | b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"
    )
}

/// Изображение: XObject (номер, `None`) или встроенное (поток, начало `BI`).
type ImageKey = (ObjId, Option<u64>);

/// Сборщик событий интерпретатора для мест [`Need`]: пространство после оператора; для
/// изображений — места вызова и наложение заливки (`state.overprint.fill`, Р13).
struct Collect<'n> {
    wanted: &'n BTreeSet<(ObjId, u64)>,
    found: BTreeMap<(ObjId, u64), Site>,
    /// Пространство затрагивает переводимую краску ([`involves`]).
    involves: &'n dyn Fn(&ColorSpace) -> bool,
    /// Оценка памяти собранного — продолжение счёта правок (`Edits::cap`); сверх — `over`,
    /// прогон останавливается (ревью безопасности А-С5).
    held: usize,
    cap: usize,
    over: bool,
    images: &'n BTreeSet<ImageKey>,
    paints: BTreeMap<ImageKey, BTreeMap<(ObjId, u64), BTreeSet<bool>>>,
    /// DeviceN-изображения с DCT: первое событие рисования — для распаковки `ifpdf-image`.
    dct: &'n BTreeSet<ObjId>,
    dct_images: BTreeMap<ObjId, ifpdf_content::Image>,
    /// Шейдинги (Р14): место `sh` или `None` — закраска узором-шейдингом.
    shadings: &'n BTreeSet<ShadingKey>,
    shading_paints: BTreeMap<ShadingKey, Sites>,
    /// Встроенные изображения с именем `/CS` от вызывающего: затрагивает ли пространство
    /// переводимую краску хоть в одном исполнении (нет записи — не исполнялось).
    inline_names: &'n BTreeSet<(ObjId, u64)>,
    inline_spaces: BTreeMap<(ObjId, u64), bool>,
    /// Что рисует место `Do`/`sh` по исполнениям (повторное ревью диффа посадки 2, решение 6
    /// второй половины): `Some` — во всех одно изображение или шейдинг, `None` — разное,
    /// форма или ничего (глиф Type 3 без своих ресурсов, общий поток): такое место не убрать.
    draws: BTreeMap<(ObjId, u64), Option<Drawn>>,
    /// Последнее рисование изображения или шейдинга (место и что) — до события его `Do`/`sh`.
    last_draw: Option<((ObjId, u64), Drawn)>,
}

/// Что нарисовало место `Do`/`sh`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Drawn {
    Image(ImageKey),
    Shading(Option<ShadingKey>),
}

impl Drawn {
    /// Оценка памяти записи (ключ прямого шейдинга — его запись).
    fn held(&self) -> usize {
        match self {
            Drawn::Shading(Some(ShadingKey::Direct(bytes))) => bytes.len(),
            _ => 0,
        }
    }
}

/// Место с цветом от вызывающего по исполнениям: первое пространство и признак, что
/// встретилось другое, и одно из двух затрагивает переводимую краску (ревью диффа
/// посадки 2, А-Ж3: не вектор всех исполнений).
pub(crate) struct Site {
    first: Arc<ColorSpace>,
    first_involves: bool,
    mixed: bool,
}

/// Одно пространство по значению (повторное ревью диффа посадки 2, В-М1): как
/// [`ColorSpace::same`], но значения файла — без держателя (тот же косвенный объект или
/// равные прямые значения): одинаковые прямые определения в разных словарях ресурсов
/// переводятся одинаково (бриф, строка 235: отказ, только если переводы разные).
fn same_value(a: &ColorSpace, b: &ColorSpace, depth: usize) -> bool {
    use ColorSpace as S;
    if depth > DEPTH {
        return false;
    }
    let src = |a: &Src, b: &Src| match (a, b) {
        (Src::Value(a), Src::Value(b)) => a.id() == b.id() && a.object() == b.object(),
        (Src::Inline(a), Src::Inline(b)) => a == b,
        _ => false,
    };
    let boxed = |a: &Option<Box<ColorSpace>>, b: &Option<Box<ColorSpace>>| match (a, b) {
        (Some(a), Some(b)) => same_value(a, b, depth + 1),
        (None, None) => true,
        _ => false,
    };
    match (a, b) {
        (S::DeviceGray, S::DeviceGray)
        | (S::DeviceRGB, S::DeviceRGB)
        | (S::DeviceCMYK, S::DeviceCMYK) => true,
        (S::CalGray(a), S::CalGray(b))
        | (S::CalRGB(a), S::CalRGB(b))
        | (S::CalCMYK(a), S::CalCMYK(b))
        | (S::Lab(a), S::Lab(b)) => src(a, b),
        (
            S::IccBased {
                n,
                alternate,
                profile,
            },
            S::IccBased {
                n: n2,
                alternate: alternate2,
                profile: profile2,
            },
        ) => n == n2 && src(profile, profile2) && boxed(alternate, alternate2),
        (
            S::Indexed {
                base,
                hival,
                lookup,
            },
            S::Indexed {
                base: base2,
                hival: hival2,
                lookup: lookup2,
            },
        ) => hival == hival2 && src(lookup, lookup2) && same_value(base, base2, depth + 1),
        (S::Pattern { base }, S::Pattern { base: base2 }) => boxed(base, base2),
        (
            S::Separation {
                name,
                alternate,
                tint,
            },
            S::Separation {
                name: name2,
                alternate: alternate2,
                tint: tint2,
            },
        ) => name == name2 && src(tint, tint2) && same_value(alternate, alternate2, depth + 1),
        (
            S::DeviceN {
                names,
                alternate,
                tint,
                attributes,
                ..
            },
            S::DeviceN {
                names: names2,
                alternate: alternate2,
                tint: tint2,
                attributes: attributes2,
                ..
            },
        ) => {
            names == names2
                && src(tint, tint2)
                && same_value(alternate, alternate2, depth + 1)
                && match (attributes, attributes2) {
                    (Some(a), Some(b)) => src(a, b),
                    (None, None) => true,
                    _ => false,
                }
        }
        _ => false,
    }
}

/// Пространство затрагивает краску перевода: Separation, DeviceN, база Indexed и узора —
/// тот же разбор, что у [`Converter::parsed`] (`Some` или отказ).
fn involves(space: &ColorSpace, targets: &BTreeSet<Vec<u8>>, depth: usize) -> bool {
    if depth > DEPTH {
        return true;
    }
    let target = |name: &Name| targets.contains(name.as_bytes());
    match space {
        ColorSpace::Separation { name, .. } => target(name),
        ColorSpace::DeviceN { names, .. } => names.iter().any(target),
        ColorSpace::Pattern { base: Some(base) } => involves(base, targets, depth + 1),
        ColorSpace::Indexed { base, .. } => involves(base, targets, depth + 1),
        _ => false,
    }
}

impl Collect<'_> {
    /// Новая запись — в оценке до вставки; сверх предела — `false` (прогон остановить).
    fn charge(&mut self, bytes: usize) -> bool {
        self.held = self.held.saturating_add(bytes);
        if self.held > self.cap {
            self.over = true;
        }
        !self.over
    }

    fn shading(&mut self, key: Option<ShadingKey>, site: Option<(ObjId, u64)>, op: bool) -> bool {
        if let Some(key) = key
            && self.shadings.contains(&key)
        {
            let known = self
                .shading_paints
                .get(&key)
                .and_then(|sites| sites.get(&site))
                .is_some();
            if !known
                && !self.charge(size_of::<(Option<(ObjId, u64)>, BTreeSet<bool>)>() + 2 * NODE)
            {
                return false;
            }
            self.shading_paints
                .entry(key)
                .or_default()
                .entry(site)
                .or_default()
                .insert(op);
        }
        true
    }
}

/// Места рисования шейдинга (`None` — закраска узором) и наложение на них.
type Sites = BTreeMap<Option<(ObjId, u64)>, BTreeSet<bool>>;

/// Шейдинг узора цвета закраски.
fn pattern_key(color: &ifpdf_content::Color<'_>) -> Option<ShadingKey> {
    let pattern = color.pattern.as_ref()?;
    pattern.shading.as_ref()?;
    match pattern.pattern.dict()?.get(b"Shading")? {
        Object::Ref(id) => Some(ShadingKey::Id(*id)),
        other => direct_key(other),
    }
}

impl Sink for Collect<'_> {
    fn operator(&mut self, op: &Operator<'_>) -> ifpdf_content::Flow {
        let key = (op.span.from.stream.id(), op.span.from.offset);
        if op.name == b"Do" || op.name == b"sh" {
            // Изображение и шейдинг дают событие рисования до события своего оператора;
            // форма — нет.
            let drawn = self
                .last_draw
                .take()
                .filter(|(site, _)| *site == key)
                .map(|(_, drawn)| drawn);
            match self.draws.get_mut(&key) {
                Some(slot) => {
                    if slot.is_some() && *slot != drawn {
                        *slot = None;
                    }
                }
                None => {
                    let size = size_of::<((ObjId, u64), Option<Drawn>)>()
                        + NODE
                        + drawn.as_ref().map_or(0, Drawn::held);
                    if !self.charge(size) {
                        return ifpdf_content::Flow::Stop;
                    }
                    self.draws.insert(key, drawn);
                }
            }
        }
        if self.wanted.contains(&key) {
            let stroke = op.name.first().is_some_and(u8::is_ascii_uppercase);
            let space = if stroke {
                &op.state.stroke.space
            } else {
                &op.state.fill.space
            };
            match self.found.get_mut(&key) {
                Some(site) => {
                    if !site.mixed
                        && !Arc::ptr_eq(&site.first, space)
                        && !same_value(&site.first, space, 0)
                        && (site.first_involves || (self.involves)(space))
                    {
                        site.mixed = true;
                    }
                }
                None => {
                    if !self.charge(size_of::<((ObjId, u64), Site)>() + NODE) {
                        return ifpdf_content::Flow::Stop;
                    }
                    let first_involves = (self.involves)(space);
                    self.found.insert(
                        key,
                        Site {
                            first: space.clone(),
                            first_involves,
                            mixed: false,
                        },
                    );
                }
            }
        }
        ifpdf_content::Flow::Continue
    }

    fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> ifpdf_content::Flow {
        let state = paint.state;
        match &paint.kind {
            ifpdf_content::PaintKind::Shading { shading, .. } => {
                let site = paint
                    .spans
                    .first()
                    .map(|span| (span.from.stream.id(), span.from.offset));
                let key = match shading.id() {
                    Some(id) => Some(ShadingKey::Id(id)),
                    None => shading.object().and_then(direct_key),
                };
                if let Some(site) = site {
                    self.last_draw = Some((site, Drawn::Shading(key.clone())));
                }
                if site.is_some() && !self.shading(key, site, state.overprint.fill) {
                    return ifpdf_content::Flow::Stop;
                }
            }
            ifpdf_content::PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some()
                    && !self.shading(pattern_key(&state.fill), None, state.overprint.fill)
                {
                    return ifpdf_content::Flow::Stop;
                }
                if *stroke
                    && !self.shading(pattern_key(&state.stroke), None, state.overprint.stroke)
                {
                    return ifpdf_content::Flow::Stop;
                }
            }
            ifpdf_content::PaintKind::Text { .. } => {
                if !self.shading(pattern_key(&state.fill), None, state.overprint.fill)
                    || !self.shading(pattern_key(&state.stroke), None, state.overprint.stroke)
                {
                    return ifpdf_content::Flow::Stop;
                }
            }
            ifpdf_content::PaintKind::Image(_) => {}
        }
        if let ifpdf_content::PaintKind::Image(image) = &paint.kind
            && let Some(span) = paint.spans.first()
        {
            let site = (span.from.stream.id(), span.from.offset);
            let key = match &image.dict {
                Src::Value(value) => value.id().map(|id| (id, None)),
                Src::Inline(_) => Some((site.0, Some(site.1))),
            };
            self.last_draw = key.map(|key| (site, Drawn::Image(key)));
            if let Src::Inline(_) = &image.dict
                && self.inline_names.contains(&site)
            {
                let touches = image.space.as_ref().is_some_and(|s| (self.involves)(s));
                match self.inline_spaces.get_mut(&site) {
                    Some(any) => *any |= touches,
                    None => {
                        if !self.charge(size_of::<((ObjId, u64), bool)>() + NODE) {
                            return ifpdf_content::Flow::Stop;
                        }
                        self.inline_spaces.insert(site, touches);
                    }
                }
            }
            if let Some((id, None)) = key
                && self.dct.contains(&id)
            {
                self.dct_images
                    .entry(id)
                    .or_insert_with(|| (*image).clone());
            }
            if let Some(key) = key
                && self.images.contains(&key)
            {
                let known = self
                    .paints
                    .get(&key)
                    .and_then(|sites| sites.get(&site))
                    .is_some();
                if !known && !self.charge(size_of::<((ObjId, u64), BTreeSet<bool>)>() + 2 * NODE) {
                    return ifpdf_content::Flow::Stop;
                }
                self.paints
                    .entry(key)
                    .or_default()
                    .entry(site)
                    .or_default()
                    .insert(paint.state.overprint.fill);
            }
        }
        ifpdf_content::Flow::Continue
    }
}

/// Закраски единицы вектором Separation или DeviceN под наложением при `/OPM 1` (ревью
/// диффа посадки 2, ч. 6): значения входа функции оттенка (биты f32) → (закрасок, поток
/// первой). Indexed и узор под наложением — как при `/OPM` ≠ 1 (повторное ревью, решение 2).
#[derive(Default)]
struct Opm1 {
    values: BTreeMap<Vec<u32>, (usize, Option<ObjId>)>,
}

/// Проход наложения (п. 10): классы исполнений закрасок вектором по единицам.
struct Overprints<'n> {
    involves: &'n dyn Fn(&ColorSpace) -> bool,
    /// Единица → (классы исполнений, виды при `/OPM` ≠ 1).
    units: BTreeMap<Vec<u8>, (u8, u8)>,
    sites: BTreeSet<(ObjId, u64)>,
    opm1: BTreeMap<Vec<u8>, Opm1>,
    /// Последнее пространство стороны и его единица (пространство держится — адрес не
    /// переиспользуется).
    last: [Option<(Arc<ColorSpace>, Option<Unit>)>; 2],
    held: usize,
    cap: usize,
    over: bool,
}

impl Overprints<'_> {
    fn charge(&mut self, bytes: usize) -> bool {
        self.held = self.held.saturating_add(bytes);
        if self.held > self.cap {
            self.over = true;
        }
        !self.over
    }

    /// Закраска стороной (`side` 0 — заливка, 1 — обводка) цветом `color`.
    fn side(&mut self, side: usize, color: &ifpdf_content::Color<'_>, on: bool, mode: u8) -> bool {
        let unit = match self.last.get(side) {
            Some(Some((space, unit))) if Arc::ptr_eq(space, &color.space) => unit.clone(),
            _ => {
                let unit = if (self.involves)(&color.space) {
                    op_unit(&color.space, 0)
                } else {
                    None
                };
                if let Some(slot) = self.last.get_mut(side) {
                    *slot = Some((color.space.clone(), unit.clone()));
                }
                unit
            }
        };
        let Some((key, kind)) = unit else {
            return true;
        };
        // Indexed и узор (`kind` ≠ 0) — как при `/OPM` ≠ 1 при любом `/OPM` (повторное ревью
        // диффа посадки 2, решение 2): ненулевой режим наложения действует, только когда
        // текущее пространство — DeviceCMYK (ISO 32000-2 §8.6.7), а у них текущее — Indexed
        // или Pattern; запись — DeviceN следа, на правило `/OPM 1` перевод не опирается.
        let class = match (on, mode, kind) {
            (false, _, _) => NO_OP,
            (true, 1, 0) => OP_OPM1,
            _ => OP_OTHER,
        };
        let kinds = if class == OP_OTHER { 1u8 << kind } else { 0 };
        if class == OP_OPM1 && !self.opm1_paint(&key, color) {
            return false;
        }
        match self.units.get_mut(&key) {
            Some(found) => {
                found.0 |= class;
                found.1 |= kinds;
            }
            None => {
                if !self.charge(key.len() + size_of::<(Vec<u8>, (u8, u8))>() + NODE) {
                    return false;
                }
                self.units.insert(key, (class, kinds));
            }
        }
        if class == OP_OTHER
            && let Some(span) = color.set_by
        {
            let site = (span.from.stream.id(), span.from.offset);
            if !self.sites.contains(&site) {
                if !self.charge(size_of::<(ObjId, u64)>() + NODE) {
                    return false;
                }
                self.sites.insert(site);
            }
        }
        true
    }

    /// Закраска единицы `key` Separation или DeviceN под наложением при `/OPM 1`: значения
    /// входа функции оттенка — компоненты цвета.
    fn opm1_paint(&mut self, key: &[u8], color: &ifpdf_content::Color<'_>) -> bool {
        let at = color.set_by.map(|span| span.from.stream.id());
        let values: Vec<u32> = color
            .components
            .iter()
            .map(|v| (*v as f32).to_bits())
            .collect();
        if !self.opm1.contains_key(key) {
            if !self.charge(key.len() + size_of::<(Vec<u8>, Opm1)>() + NODE) {
                return false;
            }
            self.opm1.insert(key.to_vec(), Opm1::default());
        }
        let bytes = values.len() * 4;
        let Some(unit) = self.opm1.get_mut(key) else {
            return true;
        };
        match unit.values.get_mut(&values) {
            Some(found) => found.0 = found.0.saturating_add(1),
            None => {
                self.held = self
                    .held
                    .saturating_add(bytes + size_of::<(Vec<u32>, (usize, Option<ObjId>))>() + NODE);
                if self.held > self.cap {
                    self.over = true;
                    return false;
                }
                unit.values.insert(values, (1, at));
            }
        }
        true
    }

    fn census(&self) -> Census {
        let mut census = Census {
            sites: self.sites.len(),
            ..Census::default()
        };
        for (classes, kinds) in self.units.values() {
            match (classes & OP_OPM1 != 0, classes & OP_OTHER != 0) {
                (false, false) => census.none += 1,
                (true, false) => census.opm1 += 1,
                (false, true) => census.other += 1,
                (true, true) => census.mixed += 1,
            }
            if kinds & !1 != 0 {
                census.wrapped += 1;
            }
        }
        census
    }
}

impl Sink for Overprints<'_> {
    fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> ifpdf_content::Flow {
        let state = paint.state;
        let (fill, stroke) = match &paint.kind {
            ifpdf_content::PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            ifpdf_content::PaintKind::Text { .. } => {
                let mode = state.text.render;
                (matches!(mode, 0 | 2 | 4 | 6), matches!(mode, 1 | 2 | 5 | 6))
            }
            // Трафарет (`/ImageMask true`, `BI /IM true`) красит постоянным цветом заливки —
            // как контур (повторное ревью диффа посадки 2, С3, решение 3; ISO 32000-2
            // §8.9.6.2).
            ifpdf_content::PaintKind::Image(image) if image.masks.stencil => (true, false),
            _ => (false, false),
        };
        let mode = state.overprint.mode;
        if (fill && !self.side(0, &state.fill, state.overprint.fill, mode))
            || (stroke && !self.side(1, &state.stroke, state.overprint.stroke, mode))
        {
            return ifpdf_content::Flow::Stop;
        }
        ifpdf_content::Flow::Continue
    }
}

/// Пространства Separation и DeviceN с переводимой краской внутри прямого
/// значения `object` (ссылки не раскрываются; вложенность — до 32): записи ресурсов,
/// `/ColorSpace` изображений и шейдингов, базы Indexed и узоров, `/Colorants`.
fn spaces_in<'o>(
    object: &'o Object,
    converter: &Converter<'_>,
    depth: usize,
) -> Box<dyn Iterator<Item = &'o Object> + 'o> {
    if depth > 32 {
        return Box::new(std::iter::empty());
    }
    let wanted = |name: &Object| {
        name.as_name()
            .is_some_and(|n| converter.targets.contains(n))
    };
    let hit = match object {
        Object::Array(items) => match items.first().and_then(Object::as_name) {
            Some(b"Separation") => items.get(1).is_some_and(wanted),
            Some(b"DeviceN") => {
                matches!(items.get(1), Some(Object::Array(list)) if list.iter().any(wanted))
            }
            _ => false,
        },
        _ => false,
    };
    let inner: Vec<&'o Object> = match object {
        Object::Array(items) => items.iter().collect(),
        Object::Dict(dict) => dict.iter().map(|(_, value)| value).collect(),
        _ => Vec::new(),
    };
    let nested: Vec<&'o Object> = inner
        .into_iter()
        .flat_map(|o| spaces_in(o, converter, depth + 1).collect::<Vec<_>>())
        .collect();
    if hit {
        Box::new(std::iter::once(object).chain(nested))
    } else {
        Box::new(nested.into_iter())
    }
}

impl Converter<'_> {
    /// Обзор пространств документа (ревью диффа посадки 2, ч. 7, решение 1): собственные
    /// следы переводов — отдельным переводчиком (его решения и предупреждения не нужны);
    /// краски одного DeviceN — одна группа, след группы — объединение. Отказ обзора — отказ
    /// операции.
    fn survey_traces(&mut self, surveyed: &[(ObjId, Object)]) -> Result<(), Error> {
        let mut survey = Converter::new(self.doc, self.targets.clone());
        survey.destination = self.destination;
        survey.risky = true;
        survey.survey = Some(Vec::new());
        survey.opm1 = std::mem::take(&mut self.opm1);
        // Ошибка обзора — ошибка операции (повторное ревью диффа посадки 2, М3): иначе следы
        // остальных пространств молча вышли бы неполными (бюджет `function_ops` обзора).
        // Ошибка без объекта — с объектом, где лежит пространство.
        for (id, object) in surveyed {
            survey
                .space(object, 0)
                .map_err(|error| match error.object {
                    Some(_) => error,
                    None => error.at(*id),
                })?;
        }
        self.opm1 = std::mem::take(&mut survey.opm1);
        let records = survey.survey.take().unwrap_or_default();
        let mut parent: Vec<usize> = Vec::new();
        fn root(parent: &mut [usize], mut i: usize) -> usize {
            while let Some(&up) = parent.get(i) {
                if up == i {
                    break;
                }
                let grand = parent.get(up).copied().unwrap_or(up);
                if let Some(slot) = parent.get_mut(i) {
                    *slot = grand;
                }
                i = up;
            }
            i
        }
        for (names, _, _) in &records {
            let mut first = None;
            for name in names {
                let index = match self.groups.get(name) {
                    Some(index) => *index,
                    None => {
                        let index = parent.len();
                        parent.push(index);
                        self.groups.insert(name.clone(), index);
                        index
                    }
                };
                let here = root(&mut parent, index);
                match first {
                    None => first = Some(here),
                    Some(f) if f != here => {
                        if let Some(slot) = parent.get_mut(here) {
                            *slot = f;
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        let mut traces = vec![(0u8, 0u8); parent.len()];
        for (names, p, s) in &records {
            if let Some(index) = names.first().and_then(|n| self.groups.get(n)) {
                let r = root(&mut parent, *index);
                if let Some(slot) = traces.get_mut(r) {
                    slot.0 |= p;
                    slot.1 |= s;
                }
            }
        }
        let roots: BTreeMap<Vec<u8>, usize> = self
            .groups
            .iter()
            .map(|(name, index)| (name.clone(), root(&mut parent, *index)))
            .collect();
        self.groups = roots;
        self.group_traces = traces;
        Ok(())
    }
}

/// Словарь `ExtGState` включает наложение или ставит `/OPM` ≠ 1 (п. 10; при `/OPM 1` —
/// ревью диффа посадки 2, ч. 6: нуль следа под наложением). Нет таких в документе —
/// наложения нет, проход наложения не нужен.
fn op_risky(dict: &Dict, converter: &Converter) -> Result<bool, Error> {
    // Значение ссылкой (`/OP 12 0 R`, ISO 32000-2 §7.3.10) читается (ревью диффа посадки 2,
    // ч. 11, решение 1): объект, который не читается, — ошибка битого входа; ссылка на
    // отсутствующий объект — `null` (§7.3.10) и наложения не включает, как у интерпретатора.
    let value = |key: &[u8]| dict.get(key).map(|o| converter.deref(o)).transpose();
    let on = |key: &[u8]| Ok::<_, Error>(matches!(value(key)?, Some(Object::Bool(true))));
    let opm = value(b"OPM")?;
    let one = opm
        .as_ref()
        .is_some_and(|o| matches!(o, Object::Int(_) | Object::Real(_)) && number(o) == 1.0);
    Ok(on(b"OP")? || on(b"op")? || (opm.is_some() && !one))
}

impl Converter<'_> {
    /// Перевод разобранного интерпретатором пространства (только значения).
    fn parsed(&mut self, space: &ColorSpace, depth: usize) -> Result<Option<Rc<Conv>>, Error> {
        if depth > DEPTH {
            return Err(Error::new("pdf.limit", "nesting of colour spaces"));
        }
        let tint_object = |tint: &Src| match tint {
            Src::Value(value) => value.id().map_or_else(
                || value.object().cloned().unwrap_or(Object::Null),
                Object::Ref,
            ),
            Src::Inline(object) => object.clone(),
        };
        let device = |alternate: &ColorSpace| -> Option<&'static [u8]> {
            match alternate {
                ColorSpace::DeviceCMYK => Some(b"DeviceCMYK"),
                ColorSpace::DeviceGray => Some(b"DeviceGray"),
                ColorSpace::DeviceRGB => Some(b"DeviceRGB"),
                _ => None,
            }
        };
        // The mapped alternate (decision 5) replaces the file's.
        let out_of = |mapped: &Option<(Name, ObjId)>, alternate: &ColorSpace| {
            let mapped = mapped.as_ref().map(|(name, _)| name);
            match mapped.map(|n| n.as_bytes()).or(device(alternate)) {
                Some(b"DeviceCMYK") => Some(true),
                Some(_) => Some(false),
                None => None,
            }
        };
        match space {
            ColorSpace::Separation {
                name,
                alternate,
                tint,
            } => {
                if !self.targets.contains(name.as_bytes())
                    || !self.admits(false, device(alternate))?
                {
                    return Ok(None);
                }
                let record = tint_object(tint);
                let mapped = self.mapped_parsed(alternate, &record)?;
                let out = out_of(&mapped, alternate);
                let g = mapped.map(|(_, g)| g);
                let conv = self.parsed_tint(record.clone(), out.is_some(), g)?;
                let names = self.inks_of(std::iter::once(name.as_bytes()));
                self.decide(Some(&record), &conv, out == Some(true), 0, &names)?;
                Ok(Some(conv))
            }
            ColorSpace::DeviceN {
                names,
                alternate,
                tint,
                nchannel,
                ..
            } => {
                // A `/Components` name of a CMYK `/Process` is a process component, not a
                // target (S1-50 C5b).
                if !names.iter().enumerate().any(|(index, n)| {
                    self.targets.contains(n.as_bytes()) && space.process_plane(index).is_none()
                }) || !self.admits(true, device(alternate))?
                {
                    return Ok(None);
                }
                if *nchannel {
                    return Err(Error::new(
                        "inks.convert_context",
                        "NChannel with the ink to convert in an inherited colour",
                    ));
                }
                let record = tint_object(tint);
                let mapped = self.mapped_parsed(alternate, &record)?;
                let out = out_of(&mapped, alternate);
                let g = mapped.map(|(_, g)| g);
                let conv = self.parsed_tint(record.clone(), out.is_some(), g)?;
                let named = self.named_process(names.iter().map(|n| n.as_bytes()));
                let inks = self.inks_of(names.iter().map(|n| n.as_bytes()));
                self.decide(Some(&record), &conv, out == Some(true), named, &inks)?;
                Ok(Some(conv))
            }
            ColorSpace::Pattern { base: Some(base) } => Ok(self
                .parsed(base, depth + 1)?
                .map(|conv| Rc::new(Conv::Pattern(conv)))),
            ColorSpace::Indexed { base, .. } => {
                let found = self.parsed(base, depth + 1)?;
                Ok(found.map(|conv| Rc::new(Conv::Indexed(self.process_mask(&conv)))))
            }
            _ => Ok(None),
        }
    }

    /// Перевод функцией оттенка разобранного пространства — один на (функция, устройство)
    /// (ревью диффа посадки 2, А-С1): места с одним пространством делят перевод и кеш
    /// значений, функция разбирается один раз.
    fn parsed_tint(
        &mut self,
        tint: Object,
        device: bool,
        g: Option<ObjId>,
    ) -> Result<Rc<Conv>, Error> {
        let mut key = Vec::new();
        ifpdf_cos::write::object(&mut key, &tint)
            .map_err(|e| Error::new("inks.malformed", e.message))?;
        if let Some(found) = self.parsed_memo.get(&(key.clone(), device, g)) {
            return Ok(found.clone());
        }
        let function = Box::new(self.function(&tint, g)?);
        let conv = Rc::new(Conv::Tint {
            id: self.values.id(),
            function,
            out: Out {
                space: Object::Null,
                device,
            },
            tint,
            g,
        });
        self.parsed_memo.insert((key, device, g), conv.clone());
        Ok(conv)
    }
}

/// Перевод вектора документа (Р11, Р12): записи ресурсов и правки потоков.
pub(crate) fn prepare(
    doc: &Document,
    targets: BTreeSet<Vec<u8>>,
    limits: &crate::Limits,
    mode: OverprintZero,
    destination: crate::plan::Destination<'_>,
    compose: crate::plan::Compose<'_>,
) -> Result<Conversion, Error> {
    let edit_memory = limits.edit_memory;
    let mut conversion = Conversion::default();
    if targets.is_empty() {
        return Ok(conversion);
    }
    let mut converter = Converter::new(doc, targets);
    converter.mode = mode;
    converter.destination = destination;
    converter.compose = compose;
    let ids = live(doc)?;
    // Наложение без `/OPM 1` возможно (п. 10) — проход наложения до записей ресурсов.
    let mut risky = limits.overprint_census;
    // Записи `/ColorSpace` всех словарей ресурсов: держатель и путь.
    let mut places: BTreeSet<(ObjId, Vec<Step>)> = BTreeSet::new();
    let mut streams: Vec<ObjId> = Vec::new();
    // Глифы Type 3: поток, держатель шрифта и путь к нему (пустой — шрифт косвенный).
    let mut glyphs: Vec<(ObjId, ObjId, Vec<Step>)> = Vec::new();
    let mut direct_fonts: BTreeSet<(ObjId, Vec<Step>)> = BTreeSet::new();
    let mut pending: Vec<(ObjId, Vec<Step>, Object)> = Vec::new();
    let mut images: Vec<ObjId> = Vec::new();
    // XObject ресурсов (по ссылке): вид аннотации, который ещё и вызывается `Do` (А-М1).
    let mut xobjects: BTreeSet<ObjId> = BTreeSet::new();
    // Шейдинги (Р14): объекты со `/ShadingType` и прямые словари (узор типа 2, ресурсы).
    let mut shading_places: Vec<(ObjId, Vec<Step>, Dict, ShadingKey)> = Vec::new();
    let mut direct_places: BTreeMap<(ObjId, Vec<Step>), (Dict, ShadingKey)> = BTreeMap::new();
    let mut surveyed: Vec<(ObjId, Object)> = Vec::new();
    let mut survey_held = 0usize;
    for &id in &ids {
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        // Пространства с переводимой краской — для следа по краске (ч. 7, решение 1):
        // косвенный массив (пространство объектом) — по ссылке (ч. 8: прежде отсекался
        // выбором словаря выше и в обзор не попадал).
        if let Body::Object(object @ Object::Array(_)) = &parsed.body {
            if spaces_in(object, &converter, 0).next().is_some() {
                surveyed.push((id, Object::Ref(id)));
            }
            continue;
        }
        let dict = match &parsed.body {
            Body::Object(Object::Dict(dict)) => dict,
            Body::Stream(stream) => &stream.dict,
            _ => continue,
        };
        risky = risky || op_risky(dict, &converter)?;
        // Пространства внутри словарей — прямыми значениями.
        let object = Object::Dict(dict.clone());
        for found in spaces_in(&object, &converter, 0) {
            let mut bytes = Vec::new();
            ifpdf_cos::write::object(&mut bytes, found).map_err(|e| malformed(e.message))?;
            survey_held = survey_held.saturating_add(bytes.len() + NODE);
            if survey_held > edit_memory {
                return Err(held_limit(
                    edit_memory,
                    survey_held,
                    "spaces of the trace survey",
                ));
            }
            surveyed.push((id, found.clone()));
        }
        let name = |key: &[u8]| match dict.get(key) {
            Some(Object::Name(n)) => Some(n.as_bytes().to_vec()),
            _ => None,
        };
        if dict.get(b"ShadingType").is_some() {
            shading_places.push((id, Vec::new(), dict.clone(), ShadingKey::Id(id)));
        }
        if matches!(dict.get(b"PatternType"), Some(Object::Int(2)))
            && let Some(inner @ Object::Dict(shading)) = dict.get(b"Shading")
            && let Some(key) = direct_key(inner)
        {
            direct_places.insert(
                (id, vec![Step::Key(Name::new("Shading"))]),
                (shading.clone(), key),
            );
        }
        if let Body::Stream(_) = &parsed.body
            && name(b"Subtype").as_deref() == Some(b"Image")
        {
            images.push(id);
            if let Some(Object::Ref(mask)) = dict.get(b"SMask") {
                *converter.smask_users.entry(*mask).or_default() += 1;
            }
        }
        if let Body::Stream(_) = &parsed.body
            && (name(b"Subtype").as_deref() == Some(b"Form")
                || matches!(dict.get(b"PatternType"), Some(Object::Int(1))))
        {
            streams.push(id);
        }
        if name(b"Subtype").as_deref() == Some(b"Type3")
            && let Some(procs) = dict.get(b"CharProcs")
        {
            let procs = converter.deref(procs)?;
            if let Some(procs) = procs.as_dict() {
                for (_, value) in procs.iter() {
                    if let Object::Ref(glyph) = value {
                        glyphs.push((*glyph, id, Vec::new()));
                    }
                }
            }
        }
        let Some(resources) = dict.get(b"Resources") else {
            continue;
        };
        pending.push(match resources {
            Object::Ref(r) => (*r, Vec::new(), converter.deref(resources)?),
            other => (id, vec![Step::Key(Name::new("Resources"))], other.clone()),
        });
    }
    // Словари ресурсов: держатель, путь и значение; шрифт Type 3 прямым словарём в
    // `/Font` добавляет свои `/Resources` и глифы (ревью диффа посадки 2, А-М5).
    while let Some((holder, prefix, resources)) = pending.pop() {
        if let Some(entry) = resources.as_dict().and_then(|d| d.get(b"Font")).cloned() {
            let (owner, base) = match &entry {
                Object::Ref(r) => (*r, Vec::new()),
                _ => {
                    let mut path = prefix.clone();
                    path.push(Step::Key(Name::new("Font")));
                    (holder, path)
                }
            };
            if let Some(map) = converter.deref(&entry)?.as_dict() {
                for (name, value) in map.iter() {
                    let Object::Dict(font) = value else {
                        continue;
                    };
                    if !matches!(font.get(b"Subtype"), Some(Object::Name(n)) if n.as_bytes() == b"Type3")
                    {
                        continue;
                    }
                    let mut at = base.clone();
                    at.push(Step::Key(name.clone()));
                    if !direct_fonts.insert((owner, at.clone())) {
                        continue;
                    }
                    if let Some(procs) = font.get(b"CharProcs")
                        && let Some(procs) = converter.deref(procs)?.as_dict()
                    {
                        for (_, glyph) in procs.iter() {
                            if let Object::Ref(glyph) = glyph {
                                glyphs.push((*glyph, owner, at.clone()));
                            }
                        }
                    }
                    if let Some(inner) = font.get(b"Resources") {
                        pending.push(match inner {
                            Object::Ref(r) => (*r, Vec::new(), converter.deref(inner)?),
                            other => {
                                let mut path = at.clone();
                                path.push(Step::Key(Name::new("Resources")));
                                (owner, path, other.clone())
                            }
                        });
                    }
                }
            }
        }
        if let Some(entry) = resources.as_dict().and_then(|d| d.get(b"XObject"))
            && let Some(map) = converter.deref(entry)?.as_dict()
        {
            xobjects.extend(map.iter().filter_map(|(_, value)| match value {
                Object::Ref(id) => Some(*id),
                _ => None,
            }));
        }
        // Прямые словари `ExtGState` (ссылки — среди объектов выше).
        if !risky
            && let Some(states) = resources.as_dict().and_then(|d| d.get(b"ExtGState"))
            && let Some(states) = converter.deref(states)?.as_dict()
        {
            for (_, state) in states.iter() {
                if let Object::Dict(d) = state
                    && op_risky(d, &converter)?
                {
                    risky = true;
                    break;
                }
            }
        }
        for (category, pattern) in [("Shading", false), ("Pattern", true)] {
            let Some(entry) = resources
                .as_dict()
                .and_then(|d| d.get(category.as_bytes()))
                .cloned()
            else {
                continue;
            };
            let (owner, base) = match &entry {
                Object::Ref(r) => (*r, Vec::new()),
                _ => {
                    let mut path = prefix.clone();
                    path.push(Step::Key(Name::new(category)));
                    (holder, path)
                }
            };
            let Some(map) = converter.deref(&entry)?.as_dict().cloned() else {
                continue;
            };
            for (key, value) in map.iter() {
                let Object::Dict(inner) = value else {
                    continue;
                };
                let mut at = base.clone();
                at.push(Step::Key(key.clone()));
                let (shading, object) = if pattern {
                    match inner.get(b"Shading") {
                        Some(object @ Object::Dict(shading))
                            if matches!(inner.get(b"PatternType"), Some(Object::Int(2))) =>
                        {
                            at.push(Step::Key(Name::new("Shading")));
                            (shading, object)
                        }
                        _ => continue,
                    }
                } else {
                    (inner, value)
                };
                if let Some(key) = direct_key(object) {
                    direct_places.insert((owner, at), (shading.clone(), key));
                }
            }
        }
        let Some(spaces) = resources
            .as_dict()
            .and_then(|d| d.get(b"ColorSpace"))
            .cloned()
        else {
            continue;
        };
        let (holder, path) = match &spaces {
            Object::Ref(r) => (*r, Vec::new()),
            _ => {
                let mut path = prefix;
                path.push(Step::Key(Name::new("ColorSpace")));
                (holder, path)
            }
        };
        places.insert((holder, path));
    }
    let mut held = 0;
    if risky {
        let targets = converter.targets.clone();
        let touches = |space: &ColorSpace| involves(space, &targets, 0);
        let mut sink = Overprints {
            involves: &touches,
            units: BTreeMap::new(),
            sites: BTreeSet::new(),
            opm1: BTreeMap::new(),
            last: [None, None],
            held: 0,
            cap: edit_memory,
            over: false,
        };
        let interpreter = ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default())
            .map_err(Error::from)?
            .value;
        for number in 1..=doc.page_count() {
            if let Some(page) = doc.page(number).transpose()? {
                interpreter.run(&page, &mut sink).map_err(Error::from)?;
            }
            if sink.over {
                return Err(held_limit(
                    sink.cap,
                    sink.held,
                    "units and places of the colour of the overprint pass",
                ));
            }
        }
        conversion.census = Some(sink.census());
        converter.overprint = sink
            .units
            .iter()
            .filter(|(_, (classes, _))| classes & OP_OTHER != 0)
            .map(|(key, _)| key.clone())
            .collect();
        converter.op_sites = sink.sites;
        converter.opm1 = sink.opm1;
        held = sink.held;
        converter.risky = true;
        converter.survey_traces(&surveyed)?;
    }
    drop(surveyed);
    for (holder, path) in places {
        let Some(value) = doc.value(holder)? else {
            continue;
        };
        let mut object = match (value.object(), value.dict()) {
            (Some(object), _) => object.clone(),
            (None, Some(dict)) => Object::Dict(dict.clone()),
            _ => continue,
        };
        for step in &path {
            object = match (step, &object) {
                (Step::Key(key), Object::Dict(dict)) => {
                    dict.get(key.as_bytes()).cloned().unwrap_or(Object::Null)
                }
                _ => Object::Null,
            };
        }
        let Object::Dict(spaces) = object else {
            continue;
        };
        for (name, entry) in spaces.iter() {
            converter.holder = Some(holder);
            let found = converter.space(entry, 0);
            converter.holder = None;
            let found = found?;
            // `/DefaultCMYK` и др. (§8.6.5.6) с переводимой краской: замена задела бы
            // все цвета Device* страницы — отказ (В14).
            if found.is_some()
                && matches!(
                    name.as_bytes(),
                    b"DefaultCMYK" | b"DefaultRGB" | b"DefaultGray"
                )
            {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    format!(
                        "/{} with the ink to convert is not converted",
                        String::from_utf8_lossy(name.as_bytes())
                    ),
                )
                .at(holder));
            }
            if let Some((conv, new)) = found {
                let mut at = path.clone();
                at.push(Step::Key(name.clone()));
                let new = match (converter.process_mask(&conv), converter.wrap_mask(&conv)) {
                    (Some(mask), _) => ImageSpace::Process(mask),
                    (None, Some(mask)) => ImageSpace::Wrapped(mask, new),
                    (None, None) => ImageSpace::Object(new),
                };
                conversion.entries.push((holder, at, new));
            }
        }
    }
    // Потоки: страницы, формы и ячейки, глифы Type 3.
    let mut edits = Edits {
        cap: edit_memory,
        held,
        ..Edits::default()
    };
    // Виды аннотаций (А-М1): потоки `/AP` (`/N`, `/R`, `/D`, прямо или по состояниям)
    // аннотаций страниц. Поток, который ещё и XObject ресурсов (вызывается `Do`), идёт как
    // форма; цвет от вызывающего в нём — `inks.convert_context` (у вида начало — DeviceGray).
    let mut appearances: BTreeSet<ObjId> = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number).transpose()? else {
            continue;
        };
        let Some(annots) = page.dict().get(b"Annots") else {
            continue;
        };
        let Object::Array(annots) = converter.deref(annots)? else {
            continue;
        };
        for annot in &annots {
            let Object::Dict(annot) = converter.deref(annot)? else {
                continue;
            };
            let Some(Object::Dict(ap)) =
                annot.get(b"AP").map(|o| converter.deref(o)).transpose()?
            else {
                continue;
            };
            for key in [&b"N"[..], b"R", b"D"] {
                match ap.get(key) {
                    Some(Object::Ref(id)) => {
                        appearances.insert(*id);
                    }
                    Some(states) => {
                        if let Object::Dict(states) = converter.deref(states)? {
                            for (_, state) in states.iter() {
                                if let Object::Ref(id) = state {
                                    appearances.insert(*id);
                                }
                            }
                        }
                    }
                    None => {}
                }
            }
        }
    }
    edits.charge(
        appearances.len().saturating_mul(size_of::<ObjId>() + NODE),
        "annotation appearances",
    )?;
    let called: BTreeSet<ObjId> = appearances.intersection(&xobjects).copied().collect();
    let mut list: Vec<(ObjId, ObjId, Vec<Step>)> =
        streams.iter().map(|id| (*id, *id, Vec::new())).collect();
    // Вид без `/Subtype /Form` — тоже поток содержимого (§12.5.5).
    let known: BTreeSet<ObjId> = streams.iter().copied().collect();
    list.extend(
        appearances
            .iter()
            .filter(|id| {
                !known.contains(id)
                    && matches!(doc.get(**id), Ok(Some(p)) if matches!(p.body, Body::Stream(_)))
            })
            .map(|id| (*id, *id, Vec::new())),
    );
    list.extend(glyphs);
    // Потоки, которые проходятся больше одного раза (А-С3): часть `/Contents` нескольких
    // страниц или дважды в одной, глиф нескольких шрифтов, поток страницы и формы.
    let mut passes: BTreeMap<ObjId, usize> = BTreeMap::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number).transpose()? else {
            continue;
        };
        for part in page.contents()?.value {
            if let Some(id) = part.id() {
                *passes.entry(id).or_default() += 1;
            }
        }
    }
    for (id, _, _) in &list {
        *passes.entry(*id).or_default() += 1;
    }
    edits.shared = passes
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(id, _)| id)
        .collect();
    let mut needs: BTreeMap<Need, Vec<u8>> = BTreeMap::new();
    let mut repeats = Repeats::new(limits.repeat_decoded);
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number).transpose()? else {
            continue;
        };
        for part in page.contents()?.value {
            if let Some(id) = part.id() {
                repeats.charge(doc, id, &mut edits)?;
            }
        }
        let spaces = page.resources().category(Category::ColorSpace)?.value;
        converter.pass(
            OpTarget::Page(&page),
            &Stream {
                spaces,
                page: true,
                appearance: false,
            },
            &mut edits,
            &mut needs,
        )?;
    }
    let own = |holder: ObjId, path: &[Step]| -> Result<Option<ResourceCategory<'_>>, Error> {
        let Some(mut value) = doc.value(holder)? else {
            return Ok(None);
        };
        // Шрифт Type 3 прямым словарём (А-М5): путь от держателя.
        for step in path {
            let Step::Key(key) = step else {
                return Ok(None);
            };
            let Some(next) = value.key(key.as_bytes()) else {
                return Ok(None);
            };
            value = next;
        }
        Ok(match ifpdf_model::Resources::of(doc, &value)?.value {
            Some(resources) => resources.category(Category::ColorSpace)?.value,
            None => None,
        })
    };
    for (id, holder, path) in list {
        repeats.charge(doc, id, &mut edits)?;
        let spaces = own(holder, &path)?;
        let appearance = holder == id && appearances.contains(&id) && !called.contains(&id);
        converter.pass(
            OpTarget::Stream(id),
            &Stream {
                spaces,
                page: false,
                appearance,
            },
            &mut edits,
            &mut needs,
        )?;
        // Места потока — диапазоном ключей (повторное ревью диффа посадки 2, В-Ж1: перебор
        // всех мест на каждый поток — время O(потоков × мест)).
        let first = Need {
            stream: id,
            offset: 0,
            stroke: false,
            set: false,
        };
        if called.contains(&id)
            && needs
                .range(first..)
                .next()
                .is_some_and(|(need, _)| need.stream == id)
        {
            return Err(Error::new(
                "inks.convert_context",
                format!(
                    "stream {} is both an annotation appearance (starting with DeviceGray) and a form with the caller's colour",
                    id.num
                ),
            )
            .at(id));
        }
    }
    let mut translated = Vec::new();
    for id in images {
        if let Some(found) = converter.image(id)? {
            translated.push((id, found));
        }
    }
    for (mask, (value, count)) in std::mem::take(&mut converter.mattes) {
        if count < converter.smask_users.get(&mask).copied().unwrap_or(0) {
            return Err(Error::new(
                "inks.convert_unsupported",
                format!(
                    "mask {} with /Matte is shared with an image that is not converted",
                    mask.num
                ),
            )
            .at(mask));
        }
        conversion.images.push(ImageEdit {
            id: mask,
            space: None,
            keys: vec![(Name::new("Matte"), Some(value))],
            data: None,
        });
    }
    let mut shadings: Vec<ShadingTr> = Vec::new();
    let direct = direct_places
        .into_iter()
        .map(|((holder, path), (dict, key))| (holder, path, dict, key));
    for (holder, path, dict, key) in shading_places.into_iter().chain(direct) {
        if let Some(found) = converter.shading(holder, path, key, &dict)? {
            shadings.push(found);
        }
    }
    let shading_keys: BTreeSet<ShadingKey> = shadings
        .iter()
        .filter(|s| s.cmyk)
        .map(|s| s.key.clone())
        .collect();
    // Наложение решает интерпретатор: нужен, если есть изображения в CMYK.
    let keys: BTreeSet<ImageKey> = translated
        .iter()
        .filter(|(_, t)| t.base.cmyk)
        .map(|(id, _)| (*id, None))
        .chain(
            converter
                .inlines
                .iter()
                .filter(|i| i.translated.base.cmyk)
                .map(|i| (i.span.from.stream.id(), Some(i.span.from.offset))),
        )
        .collect();
    let wanted: BTreeSet<(ObjId, u64)> = needs.keys().map(|n| (n.stream, n.offset)).collect();
    let inline_names = std::mem::take(&mut converter.inline_names);
    let dct: BTreeSet<ObjId> = translated
        .iter()
        .filter(|(_, t)| t.dct.is_some())
        .map(|(id, _)| *id)
        .collect();
    // Копия мест для интерпретатора — в оценке памяти правок.
    edits.charge(
        wanted
            .len()
            .saturating_mul(size_of::<(ObjId, u64)>() + NODE),
        "places for the interpreter",
    )?;
    let targets = converter.targets.clone();
    let touches = |space: &ColorSpace| involves(space, &targets, 0);
    let mut collect = Collect {
        wanted: &wanted,
        found: BTreeMap::new(),
        involves: &touches,
        held: edits.held,
        cap: edits.cap,
        over: false,
        images: &keys,
        paints: BTreeMap::new(),
        dct: &dct,
        dct_images: BTreeMap::new(),
        shadings: &shading_keys,
        shading_paints: BTreeMap::new(),
        inline_names: &inline_names,
        inline_spaces: BTreeMap::new(),
        draws: BTreeMap::new(),
        last_draw: None,
    };
    if !wanted.is_empty()
        || !keys.is_empty()
        || !shading_keys.is_empty()
        || !dct.is_empty()
        || !inline_names.is_empty()
    {
        let interpreter = ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default())
            .map_err(Error::from)?
            .value;
        for number in 1..=doc.page_count() {
            if let Some(page) = doc.page(number).transpose()? {
                interpreter.run(&page, &mut collect).map_err(Error::from)?;
            }
            if collect.over {
                return Err(held_limit(
                    collect.cap,
                    collect.held,
                    "execution places collected by the interpreter",
                ));
            }
        }
    }
    edits.held = collect.held;
    if !needs.is_empty() {
        resolve(doc, &mut converter, &needs, &collect.found, &mut edits)?;
    }
    // `BI` с именем от вызывающего: перевод данных встроенного изображения по
    // унаследованному имени не делается — переводимое пространство или поток не
    // исполняется — `inks.convert_context` (иначе запись ресурса вызывающего
    // переведена, а данные `BI` — нет).
    for site in &inline_names {
        let convertible = collect.inline_spaces.get(site).is_none_or(|any| *any);
        if !convertible {
            if let Some(span) = converter.calls.get(site) {
                edits.keep(*span)?;
            }
            continue;
        }
        return Err(Error::new(
            "inks.convert_context",
            format!(
                "stream {}: an inline image with the caller's space by name is not converted, or the stream is not executed",
                site.0.num
            ),
        )
        .at(site.0));
    }
    let empty = BTreeMap::new();
    for (id, mut found) in translated {
        converter.dct(id, &mut found, collect.dct_images.get(&id))?;
        let sites = collect.paints.get(&(id, None)).unwrap_or(&empty);
        let mut space = match found.process {
            Some(mask) => ImageSpace::Process(mask),
            None => ImageSpace::Object(found.base.space.clone()),
        };
        let under_op = sites.values().filter(|s| s.contains(&true)).count();
        if found.base.cmyk && under_op > 0 {
            let mask = converter.image_mask(&found, id, under_op)?;
            if mask == 0 {
                converter.remove_under_op(id, sites, &collect.draws, &mut edits)?;
            } else if mask != 0xF {
                found.keep(mask);
                space = ImageSpace::Process(mask);
            }
        }
        let (table, data) = match found.hival {
            Some(hival) => (Some((hival, found.values)), None),
            None => (None, Some(found.values)),
        };
        conversion.images.push(ImageEdit {
            id,
            space: Some((space, table)),
            keys: found.keys,
            data,
        });
    }
    let no_sites = BTreeMap::new();
    for found in &shadings {
        let sites = collect.shading_paints.get(&found.key).unwrap_or(&no_sites);
        let under_op = sites.values().filter(|s| s.contains(&true)).count();
        let edit = match converter.finish_shading(found, under_op)? {
            Some(edit) => edit,
            None => {
                converter.remove_shading(&found.key, sites, &collect.draws, &mut edits)?;
                match converter.finish_shading(found, 0)? {
                    Some(edit) => edit,
                    None => continue,
                }
            }
        };
        conversion.shadings.push(edit);
    }
    for inline in std::mem::take(&mut converter.inlines) {
        let key = (inline.span.from.stream.id(), Some(inline.span.from.offset));
        let states: BTreeSet<bool> = collect
            .paints
            .get(&key)
            .map(|sites| sites.values().flatten().copied().collect())
            .unwrap_or_default();
        if states.len() > 1 {
            return Err(context_error(key.0));
        }
        converter.finish_inline(&inline, states.first().copied(), &mut edits)?;
    }
    conversion.edits = edits.by_place.len();
    conversion.streams = edits.by_place.into_values().collect();
    conversion.warnings = converter.warnings();
    conversion.process_off = std::mem::take(&mut converter.process_off);
    Ok(conversion)
}

fn context_error(stream: ObjId) -> Error {
    Error::new(
        "inks.convert_context",
        format!(
            "stream {}: an image without painting channels is drawn in one place both under overprint and without it",
            stream.num
        ),
    )
    .at(stream)
}

impl Converter<'_> {
    /// Изображение без красящих каналов под наложением (Р13): места вызова под
    /// наложением убираются; место то под наложением, то без — `inks.convert_context`.
    fn remove_under_op(
        &mut self,
        id: ObjId,
        sites: &BTreeMap<(ObjId, u64), BTreeSet<bool>>,
        draws: &BTreeMap<(ObjId, u64), Option<Drawn>>,
        edits: &mut Edits,
    ) -> Result<(), Error> {
        let drawn = Some(Drawn::Image((id, None)));
        for (site, states) in sites {
            if states.len() > 1 {
                return Err(context_error(site.0).at(id));
            }
            if states.contains(&true) {
                // Место рисует в других исполнениях другое (решение 6 второй половины
                // повторного ревью) — не убрать.
                if draws.get(site).is_some_and(|found| *found != drawn) {
                    return Err(context_error(site.0).at(id));
                }
                let Some(span) = self.calls.get(site).copied() else {
                    return Err(context_error(site.0).at(id));
                };
                edits.put(span, Vec::new())?;
                self.paints_nothing += 1;
            }
        }
        Ok(())
    }
}

impl Converter<'_> {
    /// Шейдинг без красящих каналов под наложением (Р14): места `sh` под наложением
    /// убираются; место то под наложением, то без — `inks.convert_context`; закраска
    /// узором-шейдингом под наложением — `inks.convert_unsupported` (убрать нечего).
    fn remove_shading(
        &mut self,
        key: &ShadingKey,
        sites: &Sites,
        draws: &BTreeMap<(ObjId, u64), Option<Drawn>>,
        edits: &mut Edits,
    ) -> Result<(), Error> {
        let drawn = Some(Drawn::Shading(Some(key.clone())));
        for (site, states) in sites {
            if !states.contains(&true) {
                continue;
            }
            let Some(site) = site else {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    "shading pattern under overprint without painting channels: the painting cannot be removed",
                ));
            };
            if states.len() > 1 || draws.get(site).is_some_and(|found| *found != drawn) {
                return Err(context_error(site.0));
            }
            let Some(span) = self.calls.get(site).copied() else {
                return Err(context_error(site.0));
            };
            edits.put(span, Vec::new())?;
            self.paints_nothing += 1;
        }
        Ok(())
    }
}

/// Места с цветом от вызывающего (Р12): интерпретатор по всем страницам; одно
/// пространство во всех вызовах — правка по нему; разные с переводом или вызовов нет —
/// `inks.convert_context`.
fn resolve(
    doc: &Document,
    converter: &mut Converter<'_>,
    needs: &BTreeMap<Need, Vec<u8>>,
    found: &BTreeMap<(ObjId, u64), Site>,
    edits: &mut Edits,
) -> Result<(), Error> {
    // Записи потоков нужны заново: операнды и места — только мест `needs` текущего потока
    // (места упорядочены по потоку; ревью диффа посадки 2, А-С5 и А-Ж2: без вектора всех
    // записей и без перебора).
    let mut current: Option<(ObjId, BTreeMap<u64, OpRecord>)> = None;
    for need in needs.keys() {
        let context = || {
            Error::new(
                "inks.convert_context",
                format!(
                    "stream {}: the caller's colour is converted differently, or the stream is not executed",
                    need.stream.num
                ),
            )
            .at(need.stream)
        };
        // Не исполнялось или разные пространства, одно с переводимой краской, — отказ.
        let Some(site) = found.get(&(need.stream, need.offset)) else {
            return Err(context());
        };
        if site.mixed {
            return Err(context());
        }
        let conv = converter.parsed(&site.first, 0)?;
        if conv.is_none() && !edits.shared.contains(&need.stream) {
            continue;
        }
        if current.as_ref().is_none_or(|(id, _)| *id != need.stream) {
            let from = Need {
                stream: need.stream,
                offset: 0,
                stroke: false,
                set: false,
            };
            let wanted: BTreeSet<u64> = needs
                .range(from..)
                .take_while(|(n, _)| n.stream == need.stream)
                .map(|(n, _)| n.offset)
                .collect();
            let mut list = BTreeMap::new();
            // Часть `/Contents` не поток объекта: места решены лексическим проходом.
            each_operator(doc, OpTarget::Stream(need.stream), &mut |record| {
                if wanted.contains(&record.span.from.offset) {
                    list.insert(record.span.from.offset, record);
                }
                true
            })
            .map_err(|_| context())?;
            current = Some((need.stream, list));
        }
        let Some(record) = current
            .as_ref()
            .and_then(|(_, list)| list.get(&need.offset))
        else {
            return Err(context());
        };
        let site = (need.stream, need.offset);
        if need.set {
            let at: Pos = record.span.to;
            let at = Span { from: at, to: at };
            match &conv {
                Some(c) => match c.initial(&mut converter.values)? {
                    Some(values) => {
                        let values = converter.masked(c, values, site)?;
                        let op: &[u8] = if need.stroke { b"SC" } else { b"sc" };
                        edits.put(at, op_bytes(&values, op))?;
                    }
                    None => edits.keep(at)?,
                },
                None => edits.keep(at)?,
            }
        } else {
            let operands = match &conv {
                Some(c) => c.operands(&record.operands, &mut converter.values, site)?,
                None => None,
            };
            match (operands, &conv) {
                (Some((values, pattern)), Some(c)) => {
                    let values = converter.masked(c, values, site)?;
                    let mut bytes = operand_bytes(&values, pattern.as_ref())?;
                    bytes.extend_from_slice(&record.name);
                    edits.put(record.span, bytes)?;
                }
                _ => edits.keep(record.span)?,
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PROBE_LIMIT, probe_grid};

    /// Сетка проб следа (ревью диффа посадки 2, ч. 7, решение 4): один вход — 1 025 точек
    /// k/1024 с концами; несколько — углы, оси, диагональ, грубая сетка; не больше предела.
    #[test]
    fn probe_grid_shape() {
        let one = probe_grid(1);
        assert_eq!(one.len(), 1025);
        assert_eq!(one.first(), Some(&vec![0.0]));
        assert_eq!(one.last(), Some(&vec![1.0]));
        assert!(
            one.windows(2)
                .all(|w| (w[1][0] - w[0][0] - 1.0 / 1024.0).abs() < 1e-6)
        );
        for n in [2usize, 3, 4, 8, 12, 32] {
            let grid = probe_grid(n);
            assert!(grid.len() <= PROBE_LIMIT, "{n}: {}", grid.len());
            assert!(grid.iter().all(|p| p.len() == n));
            assert!(grid.contains(&vec![0.0; n]) && grid.contains(&vec![1.0; n]));
            assert!(grid.contains(&vec![0.5; n]), "{n}: диагональ");
            for i in 0..n {
                let mut axis = vec![0.0; n];
                axis[i] = 0.25;
                assert!(grid.contains(&axis), "{n}: ось {i}");
            }
        }
        let two = probe_grid(2);
        for corner in [[0.0, 1.0], [1.0, 0.0]] {
            assert!(two.contains(&corner.to_vec()));
        }
        // Грубая сетка двух входов — шаг не крупнее 1/32: точек с обоими входами строго
        // внутри (0, 1) и не на диагонали — не меньше 31 · 30.
        let inner = two
            .iter()
            .filter(|p| p.iter().all(|v| *v > 0.0 && *v < 1.0) && p[0] != p[1])
            .count();
        assert!(inner >= 31 * 30, "{inner}");
    }
}
