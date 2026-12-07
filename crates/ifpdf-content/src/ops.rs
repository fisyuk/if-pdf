//! Операторы содержимого (табл. A.1) по правилу четырёх случаев (бриф S1-12, п. 8).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::lexer::{Lexer, TokenKind, whitespace};
use ifpdf_model::{Annotation, Appearance, Category, Error, Name, ObjId, Object, Rect, Value};

use crate::census::Feature;
use crate::color::{Color, ColorSpace, PatternRef, Src};
use crate::content::{Content, InlineEnd, inline_end};
use crate::events::{Caller, PaintKind, StreamRef};
use crate::font::{Font, Refusal};
use crate::image::{DictKeys, DictNote, Image, Masks, Shape, Skip, check_dict};
use crate::matrix::{Matrix, apply, scale32, translate32};
use crate::memo::{ENTRY, OcPlace, Owner, Place, limit};
use crate::read::{Reads, gs_number, number, resolve};
use crate::run::{At, Cont, Level, Mark, NewFrame, Run, ScopeData, ScopeKey, quoted};
use crate::space::{DefaultKey, DefaultValue, Node, device, parse};
use crate::state::{BlackPoint, Clip, Dash, FillRule, GState, Group, Segment, SoftMask};

/// Найденный ресурс: значение, место и контекст, где он найден.
type Found = (Value, Place, usize);

pub(crate) mod search;

/// Привязанный кадр (S1-22): ячейка паттерна, глиф Type 3, группа мягкой маски, вид
/// аннотации — gs ищет имя у страницы раньше вызывающих, а за таким кадром ниже T сразу
/// идут ресурсы страницы.
fn bound(level: Level) -> bool {
    matches!(
        level,
        Level::Pattern | Level::Glyph | Level::Mask | Level::Annotation
    )
}

/// Кадр, поиск ниже которого — класс Г (решение 2026-11-28; у gs — раздел errors):
/// ячейка паттерна, глиф Type 3 (`d0` и `d1`), группа мягкой маски.
fn cuts(level: Level) -> bool {
    matches!(level, Level::Pattern | Level::Glyph | Level::Mask)
}

/// Вид операнда.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Arg {
    Num,
    Name,
    Str,
    Array,
    /// Имя или словарь (свойство `BDC`/`DP`).
    Prop,
}

fn fits(object: &Object, arg: Arg) -> bool {
    match arg {
        Arg::Num => number(object).is_some(),
        Arg::Name => matches!(object, Object::Name(_)),
        Arg::Str => matches!(object, Object::Str(_)),
        Arg::Array => matches!(object, Object::Array(_)),
        Arg::Prop => matches!(object, Object::Name(_) | Object::Dict(_)),
    }
}

/// Число операнда (проверено `fits`).
pub(crate) fn num(object: &Object) -> f64 {
    number(object).unwrap_or(0.0)
}

/// Значение по чтению gs (`read::gs_number`) или точное — для чисел словаря.
fn gs_or_exact(object: &Object) -> Option<(f64, f64, bool)> {
    let exact = number(object)?;
    let (gs, beyond) = gs_number(object)?;
    Some((exact, gs, beyond))
}

/// Числа ключа-массива: точные, по чтению gs и был ли предел чтения gs.
pub(crate) struct Numbers {
    exact: Vec<f64>,
    gs: Vec<f64>,
    beyond: bool,
}

/// Прямоугольник из углов `[x1 y1 x2 y2]`, нормализован.
fn rect_from(corners: &[f64]) -> Option<Rect> {
    let [x1, y1, x2, y2] = <[f64; 4]>::try_from(corners).ok()?;
    Some(Rect {
        left: x1.min(x2),
        bottom: y1.min(y2),
        right: x1.max(x2),
        top: y1.max(y2),
    })
}

/// Имя операнда.
pub(crate) fn name_of(object: &Object) -> Name {
    match object {
        Object::Name(name) => name.clone(),
        _ => Name::new(Vec::new()),
    }
}

/// Плиточная ячейка после рисования.
pub(crate) struct Cell<'d> {
    pub(crate) pattern: Arc<PatternRef<'d>>,
    pub(crate) color: Color<'d>,
    /// Ячейка обводки, а не заливки.
    pub(crate) stroke: bool,
    /// Разобранная ячейка и плитки приёмника (бриф S1-49, посадка 3, правило 1) — после
    /// первого входа; `next` — номер следующей плитки.
    pub(crate) ready: Option<Arc<Ready<'d>>>,
    pub(crate) next: usize,
    /// После последней плитки — обводка `B`, `b` (заливка узором-плиткой) или остаток
    /// показа текста.
    pub(crate) then: Option<Then>,
}

/// Продолжение после плиток ячейки (бриф S1-49, посадка 3).
pub(crate) enum Then {
    /// Обводка `B`, `b` после плиток заливки.
    Late(Box<LateStroke>),
    /// Показ текста после плиток заливки пачки глифов.
    Show(Box<crate::text::Show>),
}

impl Then {
    fn cont<'d>(self) -> Cont<'d> {
        match self {
            Then::Late(late) => Cont::Late(late),
            Then::Show(show) => Cont::Show(show),
        }
    }
}

/// Обводка `B`, `b` после плиток заливки: путь, места, обтравка `W` того же оператора.
pub(crate) struct LateStroke {
    path: Arc<crate::state::Path>,
    spans: Vec<crate::events::Span>,
    clip: Option<FillRule>,
}

/// Цвет — плиточный узор.
fn tiling_color(color: &Color<'_>) -> bool {
    matches!(&*color.space, ColorSpace::Pattern { .. })
        && color.pattern.as_ref().is_some_and(|p| p.tiling)
}

/// Обводка `B`, `b` после плиток заливки (бриф S1-49, посадка 3): рисование обводки, её
/// ячейка узора-плитки, затем обтравка `W` оператора.
pub(crate) fn late_stroke(run: &mut Run<'_, '_>, late: LateStroke) -> Result<(), Error> {
    run.paint(
        PaintKind::Path {
            path: &late.path,
            fill: None,
            stroke: true,
            clip: None,
        },
        &late.spans,
    );
    if let Some(rule) = late.clip {
        let segments = late.path.segments.len();
        let Some((parent, ctm, flatness)) = run.frame().map(|frame| {
            (
                frame.state.clip.clone(),
                frame.state.ctm,
                frame.state.flatness,
            )
        }) else {
            return Ok(());
        };
        run.push_clip(
            Clip::Path {
                parent,
                path: late.path,
                ctm,
                rule,
                flatness,
            },
            segments,
        )?;
    }
    if let Some(cell) = stroke_cell(run)
        && let Some(frame) = run.frame_mut()
    {
        frame.cont = Some(Cont::Cells(vec![cell]));
    }
    Ok(())
}

/// Ячейка, разобранная один раз на рисование: исполняется на каждую плитку.
#[derive(Clone)]
pub(crate) struct Ready<'d> {
    value: Value,
    id: ObjId,
    bbox: Rect,
    ctm: Matrix,
    context: usize,
    inherited: Option<bool>,
    content: Arc<Content>,
    mode: crate::run::Mode,
    /// Начало ячейки (бриф S1-73 П1, Т2) с матрицей `ctm`, без обтравки `BBox` и альфы
    /// плитки: у неокрашенного узора (§8.7.3.3) заливка и обводка — цвет `scn`.
    start: GState<'d>,
    key: Option<ScopeKey>,
    /// Число плиток приёмника ([`crate::Sink::tiles`]); `None` — одно исполнение.
    tiles: Option<usize>,
}

/// Разобранный ExtGState (табл. 58): только заданные ключи.
#[derive(Clone, Debug, Default)]
pub(crate) struct ExtG {
    width: Option<f64>,
    cap: Option<u8>,
    join: Option<u8>,
    miter: Option<f64>,
    dash: Option<Arc<Dash>>,
    intent: Option<Name>,
    /// `/RI` с неизвестным именем: `intent` — `RelativeColorimetric` (решение
    /// 2026-11-28, п. 3; бриф S1-14, Р14).
    intent_unknown: bool,
    stroke_overprint: Option<bool>,
    fill_overprint: Option<bool>,
    /// Ключ `op` есть в словаре, с любым значением: тогда `OP` ставит только обводку,
    /// даже если `op` остановил разбор (`research/22` §16.1, замер `/OP true /op 5` =
    /// `/OP true /op false`; промежуточное ревью диффа S1-20, п. 2).
    fill_overprint_key: bool,
    /// Место первого ключа линии (`LW`, `ML`, `D`) с числом за пределом чтения gs
    /// (`pdf.gs_limit`; бриф S1-24, Р10): после остановки раньше него — не действует.
    line_beyond: Option<u8>,
    mode: Option<u8>,
    /// Шрифт и размер: точный и по чтению gs.
    font: Option<(Arc<Font>, f64, f32)>,
    device: [Option<Value>; 7],
    /// В действующем переносе (`/TR2`, без него `/TR`) после остановки разбора есть
    /// функция: признак `transfer` (бриф S1-15, Р10 п. 10, замер П1).
    transfer: bool,
    /// По чтению gs (Р15); `flatness_beyond` — за пределом чтения gs.
    flatness: Option<f64>,
    flatness_beyond: bool,
    smoothness: Option<f64>,
    adjust: Option<bool>,
    blend: Option<Arc<Object>>,
    mask: Option<Option<MaskSpec>>,
    stroke_alpha: Option<f64>,
    fill_alpha: Option<f64>,
    is_shape: Option<bool>,
    knockout: Option<bool>,
    /// `/UseBlackPtComp` (ISO 32000-2 §8.6.5.9): `ON`, `OFF` or `Default`; outside the gs key
    /// order (gs does not read it), so a stop of the gs parse does not cancel it.
    black_point: Option<BlackPoint>,
    /// `/UseBlackPtComp` with an unknown value: `Default` with a `pdf.content` note.
    black_point_unknown: bool,
    /// Что сказать при каждом `gs` с этим ExtGState, с местом ключа в порядке gs:
    /// замечания ключей после места остановки отбрасываются (gs до них не доходит).
    issues: Vec<(u8, Issue)>,
}

/// Замечание разбора ExtGState: класс Г (`pdf.gs_repair`) или 2 (`pdf.content`).
#[derive(Clone, Debug)]
enum Issue {
    Repair(String),
    Content(String),
}

/// Итог проверки параметра устройства (`research/22` §16.2).
enum Device {
    /// Значение ставится.
    Set,
    /// Жалоба gs без остановки разбора: ключ не ставится.
    Complain(&'static str),
    /// Остановка разбора на этом ключе.
    Stop(String),
}

/// Место ключа ExtGState в порядке разбора gs: на первом неверном ключе gs
/// останавливается, он и ключи после него не действуют, ключи до него — действуют;
/// порядок записи не важен. Порядок — `research/22` §16 (ветка описателя S1-24, коммит
/// 7fdb1d4, вводная координатора S1-20); места `BM`, `SMask`, `CA`, `ca` — и замер
/// S1-20 (`measurements.md`).
fn gs_rank(key: &[u8]) -> Option<u8> {
    const ORDER: [&[u8]; 26] = [
        b"LW", b"LC", b"LJ", b"ML", b"D", b"RI", b"OP", b"op", b"OPM", b"Font", b"BG", b"BG2",
        b"UCR", b"UCR2", b"TR", b"TR2", b"HT", b"FL", b"SM", b"SA", b"BM", b"SMask", b"CA", b"ca",
        b"AIS", b"TK",
    ];
    ORDER
        .iter()
        .position(|name| *name == key)
        .map(|place| place as u8)
}

/// Целое значения словаря по `research/22` §16.2: целое — младшие 32 бита как знаковое;
/// вещественное с целым значением (по чтению gs) — оно же и `true` (gs предупреждает);
/// дробное и не число — `None`.
fn dict_int(object: &Object) -> Option<(i64, bool)> {
    match object {
        Object::Int(value) => Some((i64::from(*value as i32), false)),
        Object::Real(_) => {
            let (value, _) = gs_number(object)?;
            (value.fract() == 0.0 && value.abs() < 2_147_483_648.0).then_some((value as i64, true))
        }
        _ => None,
    }
}

/// Массив пунктира по чтению gs (`research/22` §1, §16.2): элементы не меньше 0 и не все
/// нули; пустой — сплошная линия.
fn dash_valid(array: &[f64]) -> Result<(), &'static str> {
    if array.iter().any(|value| *value < 0.0 || !value.is_finite()) {
        return Err("has a negative element");
    }
    if !array.is_empty() && array.iter().all(|value| *value == 0.0) {
        return Err("is all zeros");
    }
    Ok(())
}

/// Режимы, которые gs принимает в `/BM` именем (табл. 136 ISO 32000-1; `Compatible` —
/// как Normal, `CompatibleOverprint` — замер S1-20, R2 и R8): иное имя — ошибка.
fn blend_known(name: &[u8]) -> bool {
    matches!(
        name,
        b"Normal"
            | b"Compatible"
            | b"Multiply"
            | b"Screen"
            | b"Overlay"
            | b"Darken"
            | b"Lighten"
            | b"ColorDodge"
            | b"ColorBurn"
            | b"HardLight"
            | b"SoftLight"
            | b"Difference"
            | b"Exclusion"
            | b"Hue"
            | b"Saturation"
            | b"Color"
            | b"Luminosity"
            | b"CompatibleOverprint"
    )
}

/// Действующий режим `/BM`: имя или первое известное имя массива, иначе Normal
/// (§11.3.5).
fn blend_effective(blend: &Object) -> &[u8] {
    match blend {
        Object::Name(name) => name.as_bytes(),
        Object::Array(items) => items
            .iter()
            .filter_map(Object::as_name)
            .find(|name| blend_known(name))
            .unwrap_or(b"Normal"),
        _ => b"Normal",
    }
}

impl ExtG {
    /// Остановка разбора на ключе места `rank`: он и ключи дальше по порядку gs не
    /// действуют.
    fn cut(&mut self, rank: u8) {
        let off = |key: &[u8]| gs_rank(key).is_some_and(|place| place >= rank);
        if off(b"LW") {
            self.width = None;
        }
        if off(b"LC") {
            self.cap = None;
        }
        if off(b"LJ") {
            self.join = None;
        }
        if off(b"ML") {
            self.miter = None;
        }
        if off(b"D") {
            self.dash = None;
        }
        if off(b"RI") {
            self.intent = None;
            self.intent_unknown = false;
        }
        if off(b"OP") {
            self.stroke_overprint = None;
        }
        if off(b"op") {
            self.fill_overprint = None;
        }
        if off(b"OPM") {
            self.mode = None;
        }
        if off(b"Font") {
            self.font = None;
        }
        // Слоты `device`: TR, TR2, BG, BG2, UCR, UCR2, HT.
        let keys: [&[u8]; 7] = [b"TR", b"TR2", b"BG", b"BG2", b"UCR", b"UCR2", b"HT"];
        for (slot, key) in self.device.iter_mut().zip(keys) {
            if off(key) {
                *slot = None;
            }
        }
        if off(b"FL") {
            self.flatness = None;
            self.flatness_beyond = false;
        }
        if off(b"SM") {
            self.smoothness = None;
        }
        if off(b"SA") {
            self.adjust = None;
        }
        if off(b"BM") {
            self.blend = None;
        }
        if off(b"SMask") {
            self.mask = None;
        }
        if off(b"CA") {
            self.stroke_alpha = None;
        }
        if off(b"ca") {
            self.fill_alpha = None;
        }
        if off(b"AIS") {
            self.is_shape = None;
        }
        if off(b"TK") {
            self.knockout = None;
        }
        if self.line_beyond.is_some_and(|place| place >= rank) {
            self.line_beyond = None;
        }
        // Ключи после места остановки gs не читает: их замечаний нет (промежуточное
        // ревью диффа S1-20, п. 5). Замечание самого ключа остановки остаётся.
        self.issues.retain(|(place, _)| *place <= rank);
    }

    /// Оценка байтов разобранного ExtGState для `Spent::held`: пунктир, копия `/BM`,
    /// значения функций и маски. Шрифт — общий `Arc` памяти шрифтов.
    fn weight(&self) -> usize {
        let dash = self.dash.as_ref().map_or(0, |dash| 8 * dash.array.len());
        let blend = self
            .blend
            .as_ref()
            .map_or(0, |blend| 32 * crate::read::items(blend));
        let device = self.device.iter().flatten().count() * ENTRY;
        let mask = self.mask.as_ref().map_or(0, |_| 4 * ENTRY);
        let issues: usize = self
            .issues
            .iter()
            .map(|(_, issue)| match issue {
                Issue::Repair(text) | Issue::Content(text) => ENTRY + text.len(),
            })
            .sum();
        4 * ENTRY + dash + blend + device + mask + issues
    }
}

#[derive(Clone, Debug)]
struct MaskSpec {
    subtype: Name,
    group: Value,
    backdrop: Option<Value>,
    transfer: Option<Value>,
}

/// `/BM /Normal` — один `Arc` на процесс: сброс режима в группе формы не выделяет.
fn normal_blend() -> Arc<Object> {
    static NORMAL: std::sync::OnceLock<Arc<Object>> = std::sync::OnceLock::new();
    NORMAL
        .get_or_init(|| Arc::new(Object::Name(Name::new(&b"Normal"[..]))))
        .clone()
}

/// Паттерн ресурса.
#[derive(Clone, Debug)]
pub(crate) struct PatternInfo {
    value: Value,
    tiling: bool,
    uncolored: bool,
    /// Пространство и тип шейдинга у PatternType 2.
    shading: Option<(Arc<ColorSpace>, u8)>,
}

/// Шейдинг ресурса или паттерна.
#[derive(Clone, Debug)]
struct ShadingInfo {
    value: Value,
    space: Arc<ColorSpace>,
    kind: u8,
}

/// Форма: BBox, `/Matrix`, группа. `*_gs` — числа по чтению gs для цепочки gs и
/// обтравки рендера (бриф S1-14, Р15); `beyond` — среди них было за пределом чтения gs.
#[derive(Clone, Debug)]
struct FormInfo {
    bbox: Rect,
    bbox_gs: Rect,
    matrix: [f64; 6],
    matrix_gs: [f64; 6],
    beyond: bool,
}

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Кеши прогона по месту значения или номеру объекта (ревью диффа S1-12, п. 3): общий
/// объект разбирается один раз, сколько бы контекстов и имён на него ни ссылалось.
/// Каждая запись — в `Spent::held`.
#[derive(Default)]
pub(crate) struct Caches<'d> {
    spaces: BTreeMap<Place, Result<Arc<ColorSpace>, Refusal>>,
    extgs: BTreeMap<Place, Result<Arc<ExtG>, Refusal>>,
    patterns: BTreeMap<Place, Result<Arc<PatternInfo>, Refusal>>,
    shadings: BTreeMap<Place, Result<Arc<ShadingInfo>, Refusal>>,
    pub(crate) fonts: BTreeMap<Place, Result<Arc<Font>, Refusal>>,
    forms: BTreeMap<ObjId, Result<Arc<FormInfo>, Refusal>>,
    /// Группа формы: разбор `/Group` и `/CS` — один раз на форму, а не на каждый `Do`.
    pub(crate) groups: BTreeMap<ObjId, Option<Group>>,
    /// Фильтры изображений и их признаки переписи по объекту `/Filter`, если он по
    /// ссылке.
    filters: BTreeMap<ObjId, Filters>,
    images: BTreeMap<ObjId, Result<Arc<Image>, Refusal>>,
    /// Выбор `/Alternates` (E10) по объекту изображения: обход массива — один раз на
    /// прогон, а не на каждый `Do` (ревью безопасности b667f98).
    alternates: BTreeMap<ObjId, Option<Value>>,
    /// `/Default*` контекста по ключу и что о нём сказано (бриф S1-34, Р10; ревью диффа
    /// С1; бриф S1-49, посадка 2): разбор, сказанное и найденное значение — для события
    /// поиска из кеша (четвёртое ревью правок посадки 1a S1-44, С2).
    pub(crate) defaults:
        BTreeMap<(usize, DefaultKey), (DefaultValue, crate::space::Said, Option<Value>)>,
    /// Замена мест Device-пространств общего пространства: (адрес пространства, адрес
    /// `/Default*`) → (пространство, замена).
    pub(crate) substituted: BTreeMap<(usize, usize), (Arc<ColorSpace>, Arc<ColorSpace>)>,
    /// Контексты, чьи `/Default*` разобраны при входе вне группы мягкой маски (бриф
    /// S1-34, Р10; замер Ш0.9).
    pub(crate) default_outside_mask: std::collections::BTreeSet<usize>,
    _life: std::marker::PhantomData<&'d ()>,
}

/// Вид XObject по `/Subtype`.
#[derive(Clone, Copy)]
enum XKind {
    Image,
    Form,
    Absent,
    Other,
}

/// Операторы построения пути.
fn construction(name: &[u8]) -> bool {
    matches!(name, b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re")
}

/// Операторы рисования пути.
fn painting(name: &[u8]) -> bool {
    matches!(
        name,
        b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n"
    )
}

/// Текстовые операторы, которым нужен `BT`.
fn needs_text(name: &[u8]) -> bool {
    matches!(
        name,
        b"Td" | b"TD" | b"Tm" | b"T*" | b"Tj" | b"TJ" | b"'" | b"\"" | b"ET"
    )
}

/// Все операторы табл. A.1.
fn known(name: &[u8]) -> bool {
    matches!(
        name,
        b"b" | b"B"
            | b"b*"
            | b"B*"
            | b"BDC"
            | b"BI"
            | b"BMC"
            | b"BT"
            | b"BX"
            | b"c"
            | b"cm"
            | b"CS"
            | b"cs"
            | b"d"
            | b"d0"
            | b"d1"
            | b"Do"
            | b"DP"
            | b"EMC"
            | b"ET"
            | b"EX"
            | b"f"
            | b"F"
            | b"f*"
            | b"G"
            | b"g"
            | b"gs"
            | b"h"
            | b"i"
            | b"j"
            | b"J"
            | b"K"
            | b"k"
            | b"l"
            | b"m"
            | b"M"
            | b"MP"
            | b"n"
            | b"q"
            | b"Q"
            | b"re"
            | b"RG"
            | b"rg"
            | b"ri"
            | b"s"
            | b"S"
            | b"SC"
            | b"sc"
            | b"SCN"
            | b"scn"
            | b"sh"
            | b"T*"
            | b"Tc"
            | b"Td"
            | b"TD"
            | b"Tf"
            | b"Tj"
            | b"TJ"
            | b"TL"
            | b"Tm"
            | b"Tr"
            | b"Ts"
            | b"Tw"
            | b"Tz"
            | b"v"
            | b"w"
            | b"W"
            | b"W*"
            | b"y"
            | b"'"
            | b"\""
    )
}

impl<'i, 'd> Run<'i, 'd> {
    /// Последние `kinds.len()` операндов нужных видов; мало или не тот вид — Г, лишние —
    /// класс 2.
    pub(crate) fn args<'o>(
        &mut self,
        name: &[u8],
        operands: &'o [Object],
        kinds: &[Arg],
        at: At,
    ) -> Option<&'o [Object]> {
        let need = kinds.len();
        if operands.len() < need {
            self.repair(
                format!("too few operands for {}: operator skipped", quoted(name)),
                at.from,
            );
            return None;
        }
        let tail = operands.get(operands.len() - need..)?;
        if tail
            .iter()
            .zip(kinds)
            .any(|(object, kind)| !fits(object, *kind))
        {
            self.repair(
                format!(
                    "invalid operand type for {}: operator skipped",
                    quoted(name)
                ),
                at.from,
            );
            return None;
        }
        if operands.len() > need {
            self.content(
                format!(
                    "extra operands for {}: the last {need} are taken (class 2)",
                    quoted(name)
                ),
                at.from,
            );
        }
        Some(tail)
    }

    /// Числа операндов по чтению gs (`research/21` §1.1; бриф S1-14, Р15) — для цепочки
    /// gs и рендера. Число за пределом чтения gs — точное, с `pdf.gs_limit`.
    pub(crate) fn gs_values(&mut self, name: &[u8], operands: &[Object], at: At) -> Vec<f64> {
        let mut beyond = false;
        let values = operands
            .iter()
            .map(|object| {
                let (value, over) = gs_number(object).unwrap_or((0.0, false));
                beyond |= over;
                value
            })
            .collect();
        if beyond {
            self.gs_limit_number(&quoted(name), at.from);
        }
        values
    }

    /// `pdf.gs_limit`: число за пределом чтения gs (`what` — где).
    fn gs_limit_number(&mut self, what: &str, at: usize) {
        self.note(
            "pdf.gs_limit",
            format!(
                "no gs reference: number in {what} is beyond the Ghostscript read limit (real: |integer part| ≥ 2^31, integer: above 2^32 − 1); the value is taken by the standard"
            ),
            at,
        );
    }

    /// Хватает ли операндов: проверка до списка видов, который у DeviceN на N имён
    /// стоил бы N на каждый `sc` (перепроверка ревью диффа, Н4). Мало — как у `args`.
    fn enough(&mut self, name: &[u8], operands: &[Object], need: usize, at: At) -> bool {
        if operands.len() < need {
            self.repair(
                format!("too few operands for {}: operator skipped", quoted(name)),
                at.from,
            );
            return false;
        }
        true
    }

    /// Исполнить оператор.
    /// Исполнение оператора. Операнды остаются в `ops` (буфер прогона переиспользуется);
    /// текстовым операторам они отдаются целиком.
    pub(crate) fn dispatch(
        &mut self,
        name: &[u8],
        ops: &mut Vec<Object>,
        at: At,
    ) -> Result<(), Error> {
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let compat = frame.compat > 0;
        let in_path = frame.path.open();
        let in_text = frame.text.is_some();
        if !known(name) {
            if compat {
                self.content(
                    format!(
                        "unknown operator {} in BX…EX skipped (§7.8.2, class A)",
                        quoted(name)
                    ),
                    at.from,
                );
            } else {
                self.repair(
                    format!("unknown operator {}: skipped", quoted(name)),
                    at.from,
                );
            }
            return Ok(());
        }
        if in_path && !construction(name) && !painting(name) && !matches!(name, b"W" | b"W*") {
            if matches!(name, b"Do" | b"sh") {
                self.repair(
                    format!("{} inside path construction: skipped", quoted(name)),
                    at.from,
                );
                return Ok(());
            }
            self.content(
                format!(
                    "{} inside path construction (Figure 9, class 2): the path stays",
                    quoted(name)
                ),
                at.from,
            );
        }
        if needs_text(name) && !in_text {
            self.repair(
                format!("{} outside a text object: skipped", quoted(name)),
                at.from,
            );
            return Ok(());
        }
        if in_text {
            if matches!(name, b"q" | b"Q") {
                self.content(
                    format!("{} inside BT (class 2): takes effect", quoted(name)),
                    at.from,
                );
            } else if construction(name)
                || painting(name)
                || matches!(name, b"cm" | b"W" | b"W*" | b"sh" | b"Do" | b"BT")
            {
                self.repair(
                    format!("{} inside a text object: executed", quoted(name)),
                    at.from,
                );
            }
        }
        match name {
            b"q" => self.save(ops, at),
            b"Q" => self.restore(ops, at),
            b"cm" => self.concat(ops, at),
            b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" => self.line_state(name, ops, at),
            b"gs" => self.ext_state(ops, at),
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => self.construct(name, ops, at),
            b"W" | b"W*" => self.clip(name, ops, at),
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                self.paint_path(name, ops, at)
            }
            b"CS" | b"cs" => self.set_space(name, ops, at),
            b"SC" | b"sc" | b"SCN" | b"scn" => self.set_color(name, ops, at),
            b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" => self.device_color(name, ops, at),
            b"sh" => self.shade(ops, at),
            b"Do" => self.invoke(ops, at),
            b"BMC" | b"BDC" | b"EMC" | b"MP" | b"DP" => self.marked(name, ops, at),
            b"BX" => {
                if let Some(frame) = self.frame_mut() {
                    frame.compat += 1;
                }
                self.args(name, ops, &[], at);
                self.emit(name, ops, at);
                Ok(())
            }
            b"EX" => {
                self.args(name, ops, &[], at);
                match self.frame_mut() {
                    Some(frame) if frame.compat > 0 => frame.compat -= 1,
                    _ => self.content("EX without BX (class 2)", at.from),
                }
                self.emit(name, ops, at);
                Ok(())
            }
            b"d0" | b"d1" => self.glyph_metrics(name, ops, at),
            b"BI" => {
                self.repair("BI without data", at.from);
                Ok(())
            }
            _ => crate::text::operator(self, name, std::mem::take(ops), at),
        }
    }

    fn save(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        self.args(b"q", ops, &[], at);
        self.saves += 1;
        if self.saves > self.it.options.limits.saves {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(at.from).stream.id());
            return Err(crate::memo::limit("page q depth limit exceeded", place));
        }
        // Копия держит сверх предыдущей то, что у неё своё: пунктир и компоненты
        // цвета. Пунктиров в стеках `q` — не больше одного стека операндов: иначе
        // `[N чисел] 0 d q` × K держит K пунктиров (перепроверка ревью диффа, Н7).
        let Some(frame) = self.frames.last() else {
            return Ok(());
        };
        let (dash, own) = frame.state.own(frame.origin());
        let place = frame.content.pos(at.from).stream.id();
        let bytes = std::mem::size_of::<GState<'_>>() + own;
        self.saved_bytes += bytes;
        self.hold_dash(dash, Some(place))?;
        if let Some(frame) = self.frame_mut() {
            let mut copy = frame.state.clone();
            copy.saved_dash = dash;
            copy.saved_bytes = bytes;
            frame.saved.push(copy);
        }
        self.emit(b"q", ops, at);
        Ok(())
    }

    fn restore(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        self.args(b"Q", ops, &[], at);
        let restored = match self.frames.last_mut() {
            Some(frame) => match frame.saved.pop() {
                Some(mut state) => {
                    self.saved_dash = self.saved_dash.saturating_sub(state.saved_dash);
                    self.saved_bytes = self.saved_bytes.saturating_sub(state.saved_bytes);
                    // Матрицы текста — состояние текстового объекта, а не графики.
                    state.text.matrix = frame.state.text.matrix;
                    state.text.line = frame.state.text.line;
                    state.text.known = frame.state.text.known;
                    frame.state = state;
                    true
                }
                None => false,
            },
            None => false,
        };
        if !restored {
            self.repair("Q without q: skipped", at.from);
            return Ok(());
        }
        self.saves = self.saves.saturating_sub(1);
        self.emit(b"Q", ops, at);
        Ok(())
    }

    fn concat(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"cm", ops, &[Arg::Num; 6], at) else {
            return Ok(());
        };
        let mut m = [0.0; 6];
        for (slot, value) in m.iter_mut().zip(args) {
            *slot = num(value);
        }
        let mut gs = [0.0; 6];
        for (slot, value) in gs.iter_mut().zip(self.gs_values(b"cm", args, at)) {
            *slot = value;
        }
        if let Some(frame) = self.frame_mut() {
            frame.state.ctm = Matrix::read(m, gs).then(&frame.state.ctm);
        }
        self.emit(b"cm", ops, at);
        Ok(())
    }

    /// Параметры линии (бриф S1-24, Р10): числа — по чтению gs (`research/22` §1;
    /// бриф S1-14, Р15), коды концов и стыков — с расширениями gs.
    fn line_state(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        match name {
            b"w" => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                let mut width = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(1.0);
                if width < 0.0 {
                    self.content(
                        "negative line width is read as |w| (§8.4.3.2, class 2)",
                        at.from,
                    );
                    width = width.abs();
                }
                if let Some(frame) = self.frame_mut() {
                    frame.state.line.width = width;
                }
            }
            b"J" | b"j" => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                // `research/22` §1: `J` 0…3 (3 — треугольный конец), `j` 0…4 (3 — «нет
                // стыка», 4 — треугольный); целое, записанное вещественным, — как целое с
                // предупреждением gs; дробное и вне диапазона — оператор пропущен (замер З3).
                let top = if name == b"J" { 3.0 } else { 4.0 };
                let object = args.first();
                let value = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                if !(0.0..=top).contains(&value) || value.fract() != 0.0 {
                    self.repair(
                        format!("{} outside 0…{top} or fractional: skipped", quoted(name)),
                        at.from,
                    );
                    return Ok(());
                }
                if matches!(object, Some(Object::Real(_))) {
                    self.content(
                        format!(
                            "{}: an integer written as a real, read as {value}, as gs does (class A)",
                            quoted(name)
                        ),
                        at.from,
                    );
                }
                if value == top || (name == b"j" && value == 3.0) {
                    self.content(
                        format!(
                            "{value} {} outside ISO 32000 (0…2): gs extension (class 2)",
                            quoted(name)
                        ),
                        at.from,
                    );
                }
                if let Some(frame) = self.frame_mut() {
                    if name == b"J" {
                        frame.state.line.cap = value as u8;
                    } else {
                        frame.state.line.join = value as u8;
                    }
                }
            }
            b"M" => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                let value = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(10.0);
                if value < 1.0 {
                    self.content("M less than 1 (class 2)", at.from);
                }
                if let Some(frame) = self.frame_mut() {
                    frame.state.line.miter = value;
                }
            }
            b"d" => {
                let Some(args) = self.args(name, ops, &[Arg::Array, Arg::Num], at) else {
                    return Ok(());
                };
                let (Some(Object::Array(items)), Some(phase)) = (args.first(), args.get(1)) else {
                    return Ok(());
                };
                // Числа по чтению gs; отрицательная фаза допустима (ISO 32000-2:2020
                // §8.4.3.6; `research/22` §10.1 п. 3) — класс 1.
                let mut beyond = false;
                let array: Option<Vec<f64>> = items
                    .iter()
                    .map(|item| {
                        gs_number(item).map(|(value, over)| {
                            beyond |= over;
                            value
                        })
                    })
                    .collect();
                let phase = gs_number(phase).map(|(value, over)| {
                    beyond |= over;
                    value
                });
                let (Some(array), Some(phase)) = (array, phase) else {
                    self.repair("dash is not made of numbers: skipped", at.from);
                    return Ok(());
                };
                if let Err(reason) = dash_valid(&array) {
                    self.repair(format!("dash {reason}: skipped"), at.from);
                    return Ok(());
                }
                if beyond {
                    self.gs_limit_number(&quoted(name), at.from);
                }
                if let Some(frame) = self.frame_mut() {
                    frame.state.line.dash = Arc::new(Dash { array, phase });
                }
            }
            b"ri" => {
                let Some(args) = self.args(name, ops, &[Arg::Name], at) else {
                    return Ok(());
                };
                let intent = args
                    .first()
                    .map(name_of)
                    .unwrap_or_else(|| Name::new(Vec::new()));
                // Неизвестное имя — `RelativeColorimetric`, как у gs и по §8.6.5.8
                // (решение 2026-11-28, п. 3; бриф S1-14, Р14): сброс, а не прежнее.
                let intent = if intent_known(intent.as_bytes()) {
                    intent
                } else {
                    self.content(
                        "unknown rendering intent ri: RelativeColorimetric, as gs does (§8.6.5.8, class A)",
                        at.from,
                    );
                    Name::new(&b"RelativeColorimetric"[..])
                };
                self.memo.feature(Feature::Intent);
                if let Some(frame) = self.frame_mut() {
                    frame.state.intent = intent;
                }
            }
            _ => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                let value = args.first().map_or(1.0, num);
                if !(0.0..=100.0).contains(&value) {
                    self.content("i outside 0…100 (class 2)", at.from);
                }
                // `i` больше 1 gs ставит 1 (`research/21` §3.1; бриф S1-14, Р14); общий
                // зажим 0,2…100 — у рендера.
                let flatness = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(1.0)
                    .min(1.0);
                if let Some(frame) = self.frame_mut() {
                    frame.state.flatness = flatness;
                }
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    // ---- пути ----

    fn construct(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let kinds: &[Arg] = match name {
            b"m" | b"l" => &[Arg::Num; 2],
            b"c" => &[Arg::Num; 6],
            b"v" | b"y" | b"re" => &[Arg::Num; 4],
            _ => &[],
        };
        let Some(args) = self.args(name, ops, kinds, at) else {
            return Ok(());
        };
        let n = self.gs_values(name, args, at);
        let value = |index: usize| n.get(index).copied().unwrap_or(0.0);
        let current = self.frame().and_then(|frame| frame.path.current);
        let needs_point = matches!(name, b"l" | b"c" | b"v" | b"y");
        if needs_point && current.is_none() {
            self.repair(
                format!("{} without a current point: skipped", quoted(name)),
                at.from,
            );
            return Ok(());
        }
        if name == b"h" && current.is_none() {
            self.content("h without a path: nothing (class 2)", at.from);
            self.emit(name, ops, at);
            return Ok(());
        }
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            let path = &mut frame.path;
            let (cx, cy) = current.unwrap_or((0.0, 0.0));
            let segment = match name {
                b"m" => {
                    path.current = Some((value(0), value(1)));
                    path.start = path.current;
                    Segment::Move(value(0), value(1))
                }
                b"l" => {
                    path.current = Some((value(0), value(1)));
                    Segment::Line(value(0), value(1))
                }
                b"c" => {
                    path.current = Some((value(4), value(5)));
                    Segment::Curve(value(0), value(1), value(2), value(3), value(4), value(5))
                }
                // табл. 59: у `v` первая опорная точка — текущая.
                b"v" => {
                    path.current = Some((value(2), value(3)));
                    Segment::Curve(cx, cy, value(0), value(1), value(2), value(3))
                }
                // у `y` вторая опорная точка — конечная.
                b"y" => {
                    path.current = Some((value(2), value(3)));
                    Segment::Curve(value(0), value(1), value(2), value(3), value(2), value(3))
                }
                b"re" => {
                    path.current = Some((value(0), value(1)));
                    path.start = path.current;
                    Segment::Rect(value(0), value(1), value(2), value(3))
                }
                _ => {
                    path.current = path.start;
                    Segment::Close
                }
            };
            path.path.segments.push(segment);
            if let Some(span) = span {
                path.spans.push(span);
            }
        }
        self.segments()?;
        self.emit(name, ops, at);
        Ok(())
    }

    fn clip(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        self.args(name, ops, &[], at);
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            if frame.path.clip.is_some() {
                frame.path.repeats += 1;
            }
            frame.path.clip = Some(if name == b"W" {
                FillRule::NonZero
            } else {
                FillRule::EvenOdd
            });
            if let Some(span) = span {
                frame.path.spans.push(span);
            }
        }
        self.segments()?;
        self.emit(name, ops, at);
        Ok(())
    }

    fn paint_path(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        self.args(name, ops, &[], at);
        let (fill, stroke, close) = match name {
            b"S" => (None, true, false),
            b"s" => (None, true, true),
            b"f" | b"F" => (Some(FillRule::NonZero), false, false),
            b"f*" => (Some(FillRule::EvenOdd), false, false),
            b"B" => (Some(FillRule::NonZero), true, false),
            b"B*" => (Some(FillRule::EvenOdd), true, false),
            b"b" => (Some(FillRule::NonZero), true, true),
            b"b*" => (Some(FillRule::EvenOdd), true, true),
            _ => (None, false, false),
        };
        let span = self.span(at);
        let Some(frame) = self.frame_mut() else {
            return Ok(());
        };
        let mut built = std::mem::take(&mut frame.path);
        if built.path.segments.is_empty() {
            self.content(
                format!("{} without a path: nothing (class 2)", quoted(name)),
                at.from,
            );
            self.emit(name, ops, at);
            return Ok(());
        }
        if close && built.current.is_some() {
            built.path.segments.push(Segment::Close);
        }
        if let Some(span) = span {
            built.spans.push(span);
        }
        let visible = self.visible() && !self.frame().is_some_and(|frame| frame.mode.paint_off);
        if visible && (fill.is_some() || stroke) {
            self.memo.feature(Feature::Path);
            if stroke {
                self.memo.feature(Feature::Stroke);
                // Р10 п. 8 брифа S1-24: обводка паттерном — до S1-19; обводка узором-
                // плиткой — без признака (бриф S1-49, посадка 3, ревью Ж4: готова и в
                // компоновщике; её узор даёт свой признак).
                if self.frame().is_some_and(|frame| {
                    matches!(*frame.state.stroke.space, ColorSpace::Pattern { .. })
                        && !tiling_color(&frame.state.stroke)
                }) {
                    self.memo.feature(Feature::StrokePattern);
                }
            }
            if let Some(frame) = self.frame() {
                let colors: Vec<_> = [
                    fill.map(|_| frame.state.fill.clone()),
                    stroke.then(|| frame.state.stroke.clone()),
                ]
                .into_iter()
                .flatten()
                .collect();
                for color in colors {
                    self.color_features(&color)?;
                }
            }
        }
        // `B`, `b` с заливкой узором-плиткой (бриф S1-49, посадка 3): плитки заливки рисуются
        // до обводки (заливка, затем обводка — ISO 32000-1 §8.5.3.1) — обводка, её ячейки и
        // обтравка `W` идут продолжением после плиток.
        let late = visible
            && stroke
            && fill.is_some()
            && self
                .frame()
                .is_some_and(|frame| tiling_color(&frame.state.fill));
        let painted = self.paint(
            PaintKind::Path {
                path: &built.path,
                fill,
                stroke: stroke && !late,
                clip: built.clip,
            },
            &built.spans,
        );
        if late && painted {
            self.emit(name, ops, at);
            let late = Box::new(LateStroke {
                path: Arc::new(built.path),
                spans: built.spans,
                clip: built.clip,
            });
            let cell = self.frame().and_then(|frame| {
                let color = &frame.state.fill;
                color.pattern.clone().map(|pattern| Cell {
                    pattern,
                    color: color.clone(),
                    stroke: false,
                    ready: None,
                    next: 0,
                    then: None,
                })
            });
            match cell {
                Some(mut cell) => {
                    cell.then = Some(Then::Late(late));
                    if let Some(frame) = self.frame_mut() {
                        frame.cont = Some(Cont::Cells(vec![cell]));
                    }
                }
                None => late_stroke(self, *late)?,
            }
            return Ok(());
        }
        if let Some(rule) = built.clip {
            let segments = built.path.segments.len();
            let (parent, ctm, flatness) = match self.frame() {
                Some(frame) => (
                    frame.state.clip.clone(),
                    frame.state.ctm,
                    frame.state.flatness,
                ),
                None => return Ok(()),
            };
            self.push_clip(
                Clip::Path {
                    parent,
                    path: Arc::new(built.path),
                    ctm,
                    rule,
                    flatness,
                },
                segments,
            )?;
        }
        self.emit(name, ops, at);
        // Ячейки плиточных паттернов исполняются при каждом рисовании (решение 2).
        if visible && painted {
            let mut cells = Vec::new();
            if let Some(frame) = self.frame() {
                let colors = [
                    fill.map(|_| (&frame.state.fill, false)),
                    stroke.then_some((&frame.state.stroke, true)),
                ];
                for (color, stroke) in colors.into_iter().flatten() {
                    if let Some(pattern) = &color.pattern
                        && pattern.tiling
                    {
                        cells.push(Cell {
                            pattern: pattern.clone(),
                            color: color.clone(),
                            stroke,
                            ready: None,
                            next: 0,
                            then: None,
                        });
                    }
                }
            }
            if !cells.is_empty()
                && let Some(frame) = self.frame_mut()
            {
                frame.cont = Some(Cont::Cells(cells));
            }
        }
        Ok(())
    }

    /// Признаки цвета рисования: пространство, у паттерна-шейдинга — его тип и
    /// пространство.
    pub(crate) fn color_features(&mut self, color: &Color<'d>) -> Result<(), Error> {
        if color.gs_differs {
            self.default_gs_differs += 1;
        }
        self.space_features(&color.space)?;
        if let Some(pattern) = &color.pattern
            && let Some((space, kind)) = &pattern.shading
        {
            self.memo.feature(Feature::ShadingPattern);
            self.shading_feature(*kind);
            self.space_features(space)?;
        }
        Ok(())
    }

    /// Признаки пространства рисования.
    pub(crate) fn space_features(&mut self, space: &ColorSpace) -> Result<(), Error> {
        // Бриф S1-29, Р5: CalRGB и CalGray в дереве пространства рисования мягкой маски (и
        // вложенных в неё групп) — у рендера цель маски, модели нет (`prepare`, «R5+»).
        if self.frame().is_some_and(|frame| frame.mode.mask) && cal_inside(space) {
            self.memo.feature(Feature::CalInSoftMask);
        }
        let feature = match space {
            ColorSpace::DeviceGray => Some(Feature::DeviceGray),
            ColorSpace::DeviceRGB => Some(Feature::DeviceRgb),
            ColorSpace::DeviceCMYK => Some(Feature::DeviceCmyk),
            ColorSpace::CalGray(_) => Some(Feature::CalGray),
            ColorSpace::CalRGB(_) => Some(Feature::CalRgb),
            ColorSpace::CalCMYK(_) => Some(Feature::CalCmyk),
            ColorSpace::Lab(_) => Some(Feature::Lab),
            ColorSpace::IccBased { .. } => Some(Feature::IccBased),
            ColorSpace::Indexed { base, .. } => {
                self.memo.feature(Feature::Indexed);
                return self.space_features(base);
            }
            ColorSpace::Pattern { base } => {
                if let Some(base) = base {
                    return self.space_features(base);
                }
                None
            }
            ColorSpace::Separation { name, .. } => Some(match name.as_bytes() {
                b"All" => Feature::SeparationAll,
                b"None" => Feature::SeparationNone,
                _ => Feature::Separation,
            }),
            ColorSpace::DeviceN { .. } => {
                if space.nchannel() {
                    self.memo.feature(Feature::NChannel);
                }
                Some(Feature::DeviceN)
            }
        };
        if let Some(feature) = feature {
            self.memo.feature(feature);
        }
        Ok(())
    }

    // ---- цвет ----

    /// Пространство ресурса или семейства по имени операнда.
    fn space_named(&mut self, name: &Name) -> Result<Result<Arc<ColorSpace>, Refusal>, Error> {
        if let Some(space) = device(name.as_bytes(), false) {
            return Ok(Ok(Arc::new(space)));
        }
        let Some((value, place, _)) = self.resolve(Category::ColorSpace, name)? else {
            return Ok(Err(format!(
                "resource /ColorSpace /{} not found",
                quoted(name.as_bytes())
            )));
        };
        self.space_at(place, value)
    }

    /// Пространство значения по месту: один разбор на место за прогон.
    pub(crate) fn space_at(
        &mut self,
        place: Place,
        value: Value,
    ) -> Result<Result<Arc<ColorSpace>, Refusal>, Error> {
        if let Some(found) = self.cache.spaces.get(&place) {
            return Ok(found.clone());
        }
        let holder = value.holder();
        let found = parse(&mut self.memo, Node::File(value), 0)?.map(Arc::new);
        let weight = match &found {
            Ok(space) => space.weight(),
            Err(refusal) => refusal.len(),
        };
        self.memo.retain(ENTRY + weight, Some(holder))?;
        self.cache.spaces.insert(place, found.clone());
        Ok(found)
    }

    /// Пространство вложенного значения (`/ColorSpace` шейдинга и изображения, `/CS`
    /// группы): по ссылке — один разбор на объект за прогон; прямое — разбор в счёт
    /// удержанного, его держит запись кеша владельца.
    pub(crate) fn space_of(
        &mut self,
        value: Value,
    ) -> Result<Result<Arc<ColorSpace>, Refusal>, Error> {
        if let Some(id) = value.id() {
            return self.space_at(Place::Object(id), value);
        }
        let holder = value.holder();
        let found = parse(&mut self.memo, Node::File(value), 0)?.map(Arc::new);
        if let Ok(space) = &found {
            self.memo.retain(space.weight(), Some(holder))?;
        }
        Ok(found)
    }

    /// Ресурс в ресурсах верхнего кадра; у унаследованных — класс А или Г.
    pub(crate) fn lookup(
        &mut self,
        category: Category,
        name: &Name,
    ) -> Result<Option<Value>, Error> {
        Ok(self.resolve(category, name)?.map(|(value, _, _)| value))
    }

    /// Шаг поиска сверх ресурсов верхнего кадра — оператор (ревью диффа S1-12, п. 11).
    fn walk(&mut self) -> Result<(), Error> {
        self.memo.spent.operators += 1;
        if self.memo.spent.operators > self.it.options.limits.operators {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(frame.pos).stream.id());
            return Err(limit(
                "page operator limit exceeded: probes of the page resources and of the calling streams",
                place,
            ));
        }
        Ok(())
    }

    /// ExtGState по имени ресурса.
    fn ext_named(&mut self, name: &Name) -> Result<Result<Arc<ExtG>, Refusal>, Error> {
        let Some((value, place, _)) = self.resolve(Category::ExtGState, name)? else {
            return Ok(Err(format!(
                "resource /ExtGState /{} not found",
                quoted(name.as_bytes())
            )));
        };
        if let Some(found) = self.cache.extgs.get(&place) {
            return Ok(found.clone());
        }
        let holder = value.holder();
        let found = self.ext_info(value, &place)?.map(Arc::new);
        let weight = match &found {
            Ok(ext) => ext.weight(),
            Err(refusal) => refusal.len(),
        };
        self.memo.retain(ENTRY + weight, Some(holder))?;
        self.cache.extgs.insert(place, found.clone());
        Ok(found)
    }

    fn set_space(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(name, ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        let space = match self.space_named(&resource)? {
            Ok(space) => space,
            Err(refusal) => {
                self.repair(format!("{}: {refusal}", quoted(name)), at.from);
                return Ok(());
            }
        };
        let mode = self.frame().map(|frame| frame.mode).unwrap_or_default();
        if mode.d1 {
            self.content(
                "colour in a d1 glyph has no effect (§9.6.5, class A)",
                at.from,
            );
            return Ok(());
        }
        // ISO 32000-2 §8.6.5.6: DeviceGray, DeviceRGB, DeviceCMYK (само, база Indexed,
        // запасное) — `/Default*` потока.
        let selected = self.select(&space, true, at.from)?;
        let space = selected.space;
        self.register(&space, at.from)?;
        if mode.uncolored {
            self.content(
                "colour in a cell of an uncoloured pattern has no effect (§8.6.8, class 2)",
                at.from,
            );
            if let Some(frame) = self.frame_mut() {
                let slot = usize::from(name != b"cs");
                if let Some(shadow) = frame.shadow.get_mut(slot) {
                    *shadow = Some(space);
                }
            }
            self.emit(name, ops, at);
            return Ok(());
        }
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            let mut color = Color::initial(space);
            color.set_by = span;
            color.gs_differs = selected.differs;
            if name == b"cs" {
                frame.state.fill = color;
            } else {
                frame.state.stroke = color;
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    fn set_color(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let fill = matches!(name, b"sc" | b"scn");
        let extended = matches!(name, b"SCN" | b"scn");
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let mode = frame.mode;
        let shadow = frame
            .shadow
            .get(usize::from(!fill))
            .cloned()
            .flatten()
            .filter(|_| mode.uncolored);
        let (space, mut gs_differs) = match shadow {
            Some(space) => (space, false),
            None if fill => (frame.state.fill.space.clone(), frame.state.fill.gs_differs),
            None => (
                frame.state.stroke.space.clone(),
                frame.state.stroke.gs_differs,
            ),
        };
        if mode.d1 {
            self.content(
                "colour in a d1 glyph has no effect (§9.6.5, class A)",
                at.from,
            );
            return Ok(());
        }
        let n = space.components();
        let mut pattern = None;
        let components: Vec<f64>;
        if let ColorSpace::Pattern { base } = &*space {
            if !extended {
                self.repair(
                    format!(
                        "{} in a Pattern space (not measured): skipped",
                        quoted(name)
                    ),
                    at.from,
                );
                return Ok(());
            }
            let need = base.as_ref().map_or(0, |base| base.components()) + 1;
            if !self.enough(name, ops, need, at) {
                return Ok(());
            }
            let mut kinds = vec![Arg::Num; need - 1];
            kinds.push(Arg::Name);
            let Some(args) = self.args(name, ops, &kinds, at) else {
                return Ok(());
            };
            let resource = args
                .last()
                .map(name_of)
                .unwrap_or_else(|| Name::new(Vec::new()));
            components = self.gs_values(
                name,
                args.get(..args.len().saturating_sub(1)).unwrap_or_default(),
                at,
            );
            match self.pattern_named(&resource)? {
                Ok(info) => {
                    let mut shading = info.shading.clone();
                    gs_differs = false;
                    if let Some((space, kind)) = &info.shading {
                        // Пространство шейдинга узора — `/Default*` потока, где ставится
                        // узор (ISO 32000-2 §8.6.5.6; бриф S1-34, Р10; бриф S1-49, посадка 2).
                        let selected = self.select(space, true, at.from)?;
                        gs_differs = selected.differs;
                        // Паттерн-шейдинг ставит пространство сразу, и в скрытом (Р: В1).
                        self.register(&selected.space, at.from)?;
                        shading = Some((selected.space, *kind));
                    }
                    let depth = self.frames.len();
                    let (context, base, start) = match self.frame() {
                        Some(frame) => (frame.context, frame.state.base, Arc::clone(&frame.origin)),
                        None => return Ok(()),
                    };
                    let Some(resources) = self.memo.resources(context).cloned() else {
                        return Ok(());
                    };
                    pattern = Some(Arc::new(PatternRef {
                        pattern: info.value.clone(),
                        resources,
                        base,
                        tiling: info.tiling,
                        uncolored: info.uncolored,
                        id: info.value.id(),
                        context,
                        shading,
                        start,
                        depth,
                    }));
                }
                Err(refusal) => {
                    self.repair(format!("{}: {refusal}", quoted(name)), at.from);
                    return Ok(());
                }
            }
        } else {
            if !self.enough(name, ops, n, at) {
                return Ok(());
            }
            let Some(args) = self.args(name, ops, &vec![Arg::Num; n], at) else {
                return Ok(());
            };
            components = self.gs_values(name, args, at);
            let table74 = matches!(
                &*space,
                ColorSpace::Separation { .. }
                    | ColorSpace::DeviceN { .. }
                    | ColorSpace::IccBased { .. }
            );
            if !extended && table74 {
                self.content(
                    format!(
                        "{} in space {} (Table 74 allows only SCN, class 2)",
                        quoted(name),
                        space.family()
                    ),
                    at.from,
                );
            }
        }
        if mode.uncolored {
            self.content(
                "colour in a cell of an uncoloured pattern has no effect (§8.6.8, class 2)",
                at.from,
            );
            self.emit(name, ops, at);
            return Ok(());
        }
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            let color = Color {
                space,
                components: components.into(),
                pattern,
                set_by: span,
                gs_differs,
            };
            if fill {
                frame.state.fill = color;
            } else {
                frame.state.stroke = color;
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    fn device_color(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let (space, n) = match name {
            b"G" | b"g" => (ColorSpace::DeviceGray, 1),
            b"RG" | b"rg" => (ColorSpace::DeviceRGB, 3),
            _ => (ColorSpace::DeviceCMYK, 4),
        };
        let Some(args) = self.args(name, ops, &vec![Arg::Num; n], at) else {
            return Ok(());
        };
        let components = self.gs_values(name, args, at);
        let mode = self.frame().map(|frame| frame.mode).unwrap_or_default();
        if mode.d1 {
            self.content(
                "colour in a d1 glyph has no effect (§9.6.5, class A)",
                at.from,
            );
            return Ok(());
        }
        if mode.uncolored {
            self.content(
                "colour in a cell of an uncoloured pattern has no effect (§8.6.8, class 2)",
                at.from,
            );
            self.emit(name, ops, at);
            return Ok(());
        }
        // ISO 32000-2 §8.6.5.6: `g`, `rg`, `k` (и `G`, `RG`, `K`) выбирают Device-пространство
        // — `/Default*` потока (бриф S1-34, Р10; бриф S1-49, посадка 2).
        let selected = self.select(&Arc::new(space), false, at.from)?;
        if !matches!(*selected.space, ColorSpace::DeviceRGB) {
            self.register(&selected.space, at.from)?;
        }
        let span = self.span(at);
        let fill = name.iter().all(u8::is_ascii_lowercase);
        if let Some(frame) = self.frame_mut() {
            let color = Color {
                space: selected.space,
                components: components.into(),
                pattern: None,
                set_by: span,
                gs_differs: selected.differs,
            };
            if fill {
                frame.state.fill = color;
            } else {
                frame.state.stroke = color;
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    /// Паттерн ресурса.
    fn pattern_named(&mut self, name: &Name) -> Result<Result<Arc<PatternInfo>, Refusal>, Error> {
        let Some((value, place, _)) = self.resolve(Category::Pattern, name)? else {
            return Ok(Err(format!(
                "resource /Pattern /{} not found",
                quoted(name.as_bytes())
            )));
        };
        if let Some(found) = self.cache.patterns.get(&place) {
            return Ok(found.clone());
        }
        let holder = value.holder();
        let found = self.pattern_info(value)?.map(Arc::new);
        self.memo.retain(4 * ENTRY, Some(holder))?;
        self.cache.patterns.insert(place, found.clone());
        Ok(found)
    }

    fn pattern_info(&mut self, value: Value) -> Result<Result<PatternInfo, Refusal>, Error> {
        let kind = self.int_key(&value, b"PatternType")?;
        match kind {
            Some(1) => {
                if value.stream().is_none() {
                    return Ok(Err("tiling pattern is not a stream".into()));
                }
                let paint = self.int_key(&value, b"PaintType")?;
                let uncolored = match paint {
                    Some(1) => false,
                    Some(2) => true,
                    _ => return Ok(Err("pattern /PaintType is neither 1 nor 2".into())),
                };
                Ok(Ok(PatternInfo {
                    value,
                    tiling: true,
                    uncolored,
                    shading: None,
                }))
            }
            Some(2) => {
                let Some(shading) = self.key(&value, b"Shading")? else {
                    return Ok(Err("shading pattern has no /Shading".into()));
                };
                match self.shading_info(shading)? {
                    Ok(info) => Ok(Ok(PatternInfo {
                        value,
                        tiling: false,
                        uncolored: false,
                        shading: Some((info.space.clone(), info.kind)),
                    })),
                    Err(refusal) => Ok(Err(refusal)),
                }
            }
            _ => Ok(Err("/PatternType is neither 1 nor 2".into())),
        }
    }

    /// Значение ключа после разыменования.
    pub(crate) fn key(&mut self, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
        match value.key(key) {
            Some(child) => resolve(&mut self.memo, child),
            None => Ok(None),
        }
    }

    /// Целое ключа; не целое — `None`.
    fn int_key(&mut self, value: &Value, key: &[u8]) -> Result<Option<i64>, Error> {
        Ok(self
            .key(value, key)?
            .and_then(|found| found.object().and_then(number))
            .filter(|number| number.fract() == 0.0)
            .map(|number| number as i64))
    }

    /// Массив из `n` чисел ключа: нет ключа — `Ok(None)`, не тот — `Err(())`.
    fn numbers_key(
        &mut self,
        value: &Value,
        key: &[u8],
        n: usize,
    ) -> Result<Result<Option<Numbers>, ()>, Error> {
        let Some(found) = self.key(value, key)? else {
            return Ok(Ok(None));
        };
        let Some(Object::Array(items)) = found.object() else {
            return Ok(Err(()));
        };
        if items.len() != n {
            return Ok(Err(()));
        }
        let mut out = Numbers {
            exact: Vec::with_capacity(n),
            gs: Vec::with_capacity(n),
            beyond: false,
        };
        for index in 0..n {
            let item = match found.item(index) {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            match item.and_then(|item| item.object().and_then(gs_or_exact)) {
                Some((exact, gs, beyond)) if exact.is_finite() => {
                    out.exact.push(exact);
                    out.gs.push(gs);
                    out.beyond |= beyond;
                }
                _ => return Ok(Err(())),
            }
        }
        Ok(Ok(Some(out)))
    }

    fn shading_info(&mut self, value: Value) -> Result<Result<ShadingInfo, Refusal>, Error> {
        if value.dict().is_none() {
            return Ok(Err("shading is neither a dictionary nor a stream".into()));
        }
        let kind = match self.int_key(&value, b"ShadingType")? {
            Some(kind @ 1..=7) => kind as u8,
            _ => return Ok(Err("/ShadingType is not 1…7".into())),
        };
        if kind >= 4 && value.stream().is_none() {
            return Ok(Err("shading of type 4–7 is not a stream".into()));
        }
        let Some(space) = self.key(&value, b"ColorSpace")? else {
            return Ok(Err("shading has no /ColorSpace".into()));
        };
        let space = match self.space_of(space)? {
            Ok(space) => space,
            Err(refusal) => return Ok(Err(refusal)),
        };
        if matches!(*space, ColorSpace::Pattern { .. }) {
            return Ok(Err("shading space is Pattern".into()));
        }
        Ok(Ok(ShadingInfo { value, space, kind }))
    }

    fn shading_named(&mut self, name: &Name) -> Result<Result<Arc<ShadingInfo>, Refusal>, Error> {
        let Some((value, place, _)) = self.resolve(Category::Shading, name)? else {
            return Ok(Err(format!(
                "resource /Shading /{} not found",
                quoted(name.as_bytes())
            )));
        };
        if let Some(found) = self.cache.shadings.get(&place) {
            return Ok(found.clone());
        }
        let holder = value.holder();
        let found = self.shading_info(value)?.map(Arc::new);
        self.memo.retain(3 * ENTRY, Some(holder))?;
        self.cache.shadings.insert(place, found.clone());
        Ok(found)
    }

    fn shading_feature(&mut self, kind: u8) {
        self.memo.feature(match kind {
            1 => Feature::ShadingFunction,
            2 => Feature::ShadingAxial,
            3 => Feature::ShadingRadial,
            4 => Feature::ShadingFreeForm,
            5 => Feature::ShadingLattice,
            6 => Feature::ShadingCoons,
            _ => Feature::ShadingTensor,
        });
    }

    fn shade(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"sh", ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        let info = match self.shading_named(&resource)? {
            Ok(info) => info,
            Err(refusal) => {
                self.repair(format!("sh: {refusal}"), at.from);
                return Ok(());
            }
        };
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let singular = frame.state.ctm.singular();
        let uncolored = frame.mode.uncolored;
        let visible = self.visible();
        if uncolored {
            self.content(
                "sh in a cell of an uncoloured pattern (§8.6.8, class 2)",
                at.from,
            );
        }
        // ISO 32000-2 §8.6.5.6: `/ColorSpace /Device*` шейдинга — `/Default*` потока, где
        // `sh` (бриф S1-34, Р10; бриф S1-49, посадка 2).
        let selected = self.select(&info.space, true, at.from)?;
        let space = selected.space;
        if visible {
            self.register(&space, at.from)?;
        }
        if singular {
            self.repair("sh with a degenerate CTM: nothing is drawn (SG6)", at.from);
            return Ok(());
        }
        if visible {
            self.shading_feature(info.kind);
            self.space_features(&space)?;
            if selected.differs {
                self.default_gs_differs += 1;
            }
        }
        let spans: Vec<_> = self.span(at).into_iter().collect();
        self.paint(
            PaintKind::Shading {
                shading: &info.value,
                space: &space,
            },
            &spans,
        );
        self.emit(b"sh", ops, at);
        Ok(())
    }

    // ---- ExtGState ----

    fn ext_state(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"gs", ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        let found = self.ext_named(&resource)?;
        let ext = match found {
            Ok(ext) => ext,
            Err(refusal) => {
                self.repair(format!("gs: {refusal}"), at.from);
                return Ok(());
            }
        };
        for (_, issue) in &ext.issues {
            match issue {
                Issue::Repair(text) => self.repair(format!("gs: {text}"), at.from),
                Issue::Content(text) => self.content(format!("gs: {text}"), at.from),
            }
        }
        // `AIS` и `TK` gs разбирает после `/SMask` (`research/27` §18.3 п. 6): в снимок
        // маски идут их значения до этого `ExtGState`.
        let held = self
            .frame()
            .map(|frame| (frame.state.alpha.is_shape, frame.state.text_knockout));
        self.apply_ext(&ext, at)?;
        self.emit(b"gs", ops, at);
        // `Force::opaque`: `/SMask` is not applied.
        if self.force.opaque {
            return Ok(());
        }
        if let (Some(Some(spec)), Some(held)) = (&ext.mask, held) {
            self.soft_mask(spec, held, at)?;
        }
        Ok(())
    }

    /// Разбор ExtGState по месту `place` без копии значений (ревью диффа S1-12, п. 3):
    /// копируются только пунктир (числа) и `/BM` (один `Arc` на ExtGState).
    fn ext_info(&mut self, value: Value, place: &Place) -> Result<Result<ExtG, Refusal>, Error> {
        let Some(dict) = value.dict() else {
            return Ok(Err("ExtGState is not a dictionary".into()));
        };
        let keys: Vec<Name> = dict.iter().map(|(name, _)| name.clone()).collect();
        let present = |key: &[u8]| keys.iter().any(|name| name.as_bytes() == key);
        let (has_bg2, has_ucr2) = (present(b"BG2"), present(b"UCR2"));
        let mut ext = ExtG::default();
        let mut stop: Option<u8> = None;
        // Шрифт `/Font` загружается после прохода, только если разбор gs до него
        // доходит (промежуточное ревью диффа S1-20, п. 5).
        let mut pending_font = None;
        for key in &keys {
            if key.as_bytes() == b"UseBlackPtComp" {
                let found = self.key(&value, key.as_bytes())?;
                let name = found.as_ref().and_then(|found| match found.object() {
                    Some(Object::Name(name)) => Some(name.as_bytes().to_vec()),
                    _ => None,
                });
                ext.black_point = Some(match name.as_deref() {
                    Some(b"ON") => BlackPoint::On,
                    Some(b"OFF") => BlackPoint::Off,
                    Some(b"Default") => BlackPoint::Default,
                    _ => {
                        ext.black_point_unknown = true;
                        BlackPoint::Default
                    }
                });
                continue;
            }
            // Ключи не из порядка gs не читаются (`research/22` §16.1).
            let Some(rank) = gs_rank(key.as_bytes()) else {
                continue;
            };
            // §16.1: при `BG2` ключ `BG` не читается, при `UCR2` — `UCR` (бриф S1-24,
            // Р10 п. 6).
            if (key.as_bytes() == b"BG" && has_bg2) || (key.as_bytes() == b"UCR" && has_ucr2) {
                continue;
            }
            let Some(found) = self.key(&value, key.as_bytes())? else {
                // Ссылка на отсутствующий объект — неверный тип: остановка (§16.2).
                stop = Some(stop.map_or(rank, |stop| stop.min(rank)));
                ext.issues.push((
                    rank,
                    Issue::Repair(format!(
                        "/{} ExtGState has an invalid type: gs stops parsing ExtGState at this key; it and the keys after it in gs order have no effect",
                        quoted(key.as_bytes())
                    )),
                ));
                continue;
            };
            let object = found.object();
            let numeric = object.and_then(number);
            let boolean = match object {
                Some(Object::Bool(flag)) => Some(*flag),
                _ => None,
            };
            let bad = |what: &str| format!("/{what} ExtGState has an invalid type");
            let wrong = |what: &str| format!("/{} ExtGState {what}", quoted(key.as_bytes()));
            // Причина остановки разбора gs на этом ключе.
            let failure: Option<String> = 'key: {
                match key.as_bytes() {
                    // Ключи линии — по `research/22` §16.2 (бриф S1-24, Р10 п. 6; замер З3):
                    // числа по чтению gs; `/LC` 0…3, `/LJ` 0…4 (расширения gs); `/ML`
                    // меньше 1 и пунктир с отрицательным элементом или из нулей —
                    // остановка; у `/D` лишние элементы после фазы не мешают.
                    b"LW" => match object.and_then(gs_number) {
                        Some((width, beyond)) => {
                            ext.width = Some(width.abs());
                            if beyond {
                                ext.line_beyond =
                                    Some(ext.line_beyond.map_or(rank, |r| r.min(rank)));
                            }
                        }
                        None => break 'key Some(bad("LW")),
                    },
                    b"LC" | b"LJ" => {
                        let name = if key.as_bytes() == b"LC" { "LC" } else { "LJ" };
                        let top = if key.as_bytes() == b"LC" { 3 } else { 4 };
                        let Some((code, real)) = object.and_then(dict_int) else {
                            break 'key Some(if numeric.is_some() {
                                wrong("is fractional")
                            } else {
                                bad(name)
                            });
                        };
                        if !(0..=top).contains(&code) {
                            break 'key Some(wrong(&format!("is outside 0…{top}")));
                        }
                        if real {
                            ext.issues.push((
                                rank,
                                Issue::Content(format!(
                                    "/{name} ExtGState: an integer written as a real, read as {code}, as gs does (class A)"
                                )),
                            ));
                        }
                        if code == top || (name == "LJ" && code == 3) {
                            ext.issues.push((
                                rank,
                                Issue::Content(format!(
                                    "/{name} {code} ExtGState is outside ISO 32000 (0…2): gs extension (class 2)"
                                )),
                            ));
                        }
                        if name == "LC" {
                            ext.cap = Some(code as u8);
                        } else {
                            ext.join = Some(code as u8);
                        }
                    }
                    b"ML" => match object.and_then(gs_number) {
                        Some((value, beyond)) if value >= 1.0 => {
                            ext.miter = Some(value);
                            if beyond {
                                ext.line_beyond =
                                    Some(ext.line_beyond.map_or(rank, |r| r.min(rank)));
                            }
                        }
                        Some(_) => break 'key Some(wrong("is less than 1")),
                        None => break 'key Some(bad("ML")),
                    },
                    b"D" => {
                        let Some(Object::Array(items)) = object else {
                            break 'key Some(bad("D"));
                        };
                        if items.len() < 2 {
                            break 'key Some(wrong("has fewer than two elements"));
                        }
                        let first = match found.item(0) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        let phase = match found.item(1) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        let Some(first) = first else {
                            break 'key Some(bad("D"));
                        };
                        let Some(Object::Array(elements)) = first.object() else {
                            break 'key Some(bad("D"));
                        };
                        let mut beyond = false;
                        let mut array = Vec::with_capacity(elements.len());
                        for index in 0..elements.len() {
                            let element = match first.item(index) {
                                Some(child) => resolve(&mut self.memo, child)?,
                                None => None,
                            };
                            let Some((value, over)) = element
                                .as_ref()
                                .and_then(|e| e.object().and_then(gs_number))
                            else {
                                break 'key Some(bad("D"));
                            };
                            beyond |= over;
                            array.push(value);
                        }
                        let Some((phase, over)) =
                            phase.as_ref().and_then(|p| p.object().and_then(gs_number))
                        else {
                            break 'key Some(bad("D"));
                        };
                        if let Err(reason) = dash_valid(&array) {
                            break 'key Some(wrong(reason));
                        }
                        if beyond || over {
                            ext.line_beyond = Some(ext.line_beyond.map_or(rank, |r| r.min(rank)));
                        }
                        ext.dash = Some(Arc::new(Dash { array, phase }));
                    }
                    b"RI" => match object {
                        Some(Object::Name(name)) if intent_known(name.as_bytes()) => {
                            ext.intent = Some(name.clone())
                        }
                        Some(Object::Name(_)) => {
                            ext.intent = Some(Name::new(&b"RelativeColorimetric"[..]));
                            ext.intent_unknown = true;
                        }
                        _ => break 'key Some(bad("RI")),
                    },
                    b"OP" => match boolean {
                        Some(flag) => ext.stroke_overprint = Some(flag),
                        None => break 'key Some(bad("OP")),
                    },
                    b"op" => {
                        ext.fill_overprint_key = true;
                        match boolean {
                            Some(flag) => ext.fill_overprint = Some(flag),
                            None => break 'key Some(bad("op")),
                        }
                    }
                    // Целое по правилу gs (`research/22` §16.2; бриф S1-15, Р10 п. 9 в
                    // замене координатора): младшие 32 бита как знаковое, `1.0` — с
                    // предупреждением (класс 2), дробное и не число — остановка.
                    b"OPM" => {
                        let (whole, real) = match object {
                            Some(Object::Int(value)) => (Some(*value), false),
                            Some(object @ Object::Real(_)) => match number(object) {
                                Some(value) if value.is_finite() && value.fract() == 0.0 => {
                                    (Some(value as i64), true)
                                }
                                _ => (None, false),
                            },
                            _ => (None, false),
                        };
                        match whole.map(|value| value as i32) {
                            Some(mode @ (0 | 1)) => {
                                ext.mode = Some(mode as u8);
                                if real {
                                    ext.issues.push((
                                        rank,
                                        Issue::Content(
                                            "/OPM is a real with an integer value: an integer, as gs does (gs expected an integer and met a real; class 2)"
                                                .into(),
                                        ),
                                    ));
                                }
                            }
                            Some(_) => break 'key Some("/OPM is neither 0 nor 1 (rangecheck)".into()),
                            None => {
                                break 'key Some("/OPM is neither 0 nor 1: not an integer (typecheck)".into());
                            }
                        }
                    }
                    b"Font" => {
                        let font = match found.item(0) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        // Размер — точный и по чтению gs (бриф S1-18, Р7).
                        let size = match found.item(1) {
                            Some(child) => resolve(&mut self.memo, child)?.and_then(|size| {
                                size.object().and_then(|object| {
                                    Some((number(object)?, gs_number(object)?.0 as f32))
                                })
                            }),
                            None => None,
                        };
                        let (Some(font), Some(size)) = (font, size) else {
                            break 'key Some(bad("Font"));
                        };
                        let at = Place::within(&font, place);
                        pending_font = Some((font, size, at));
                    }
                    // `research/22` §16.1, §16.2 и замер П1 (бриф S1-15, Р10 п. 10): `BG` при
                    // `BG2` и `UCR` при `UCR2` не читаются (пропуск — в начале цикла, до
                    // чтения значения); недопустимое имя — жалоба без остановки, ключ не
                    // ставится; неверный тип или форма — остановка.
                    b"TR" | b"TR2" | b"BG" | b"BG2" | b"UCR" | b"UCR2" | b"HT" => {
                        let key = key.as_bytes();
                        match self.device_check(key, &found)? {
                            Device::Set => {
                                let index = match key {
                                    b"TR" => 0,
                                    b"TR2" => 1,
                                    b"BG" => 2,
                                    b"BG2" => 3,
                                    b"UCR" => 4,
                                    b"UCR2" => 5,
                                    _ => 6,
                                };
                                if let Some(slot) = ext.device.get_mut(index) {
                                    *slot = Some(found);
                                }
                            }
                            Device::Complain(text) => {
                                ext.issues.push((rank, Issue::Repair(text.into())));
                            }
                            Device::Stop(reason) => break 'key Some(reason),
                        }
                    }
                    b"FL" => match object.and_then(gs_number) {
                        Some((value, beyond)) => {
                            ext.flatness = Some(value);
                            ext.flatness_beyond = beyond;
                        }
                        None => break 'key Some(bad("FL")),
                    },
                    // Бриф S1-19, Р6, Р7: чтение gs (Р15 S1-14), как есть; вне [0, 1] —
                    // стандарт нарушен (ISO 32000-1 §10.6.3), gs молчит: класс 2.
                    b"SM" => match object.and_then(gs_number) {
                        Some((value, _)) => {
                            ext.smoothness = Some(value);
                            if !(0.0..=1.0).contains(&value) {
                                ext.issues.push((
                                    rank,
                                    Issue::Content(
                                        "/SM outside [0, 1] (ISO 32000-1 §10.6.3): as gs does, the number as is; at least 1/255 takes effect"
                                            .into(),
                                    ),
                                ));
                            }
                        }
                        None => break 'key Some(bad("SM")),
                    },
                    b"SA" => match boolean {
                        Some(flag) => ext.adjust = Some(flag),
                        None => break 'key Some(bad("SA")),
                    },
                    // Р3 п. 5: имя — из известных, иначе gs с ошибкой останавливает разбор
                    // (замер S1-20); массив — как в файле, выбор — у рисовальщика.
                    b"BM" => match object {
                        Some(Object::Name(name)) if blend_known(name.as_bytes()) => {
                            ext.blend = Some(Arc::new(Object::Name(name.clone())))
                        }
                        Some(blend @ Object::Array(_)) => ext.blend = Some(Arc::new(blend.clone())),
                        Some(Object::Name(name)) => {
                            break 'key Some(format!(
                                "/BM /{}: unknown mode (error executing PDF token)",
                                quoted(name.as_bytes())
                            ));
                        }
                        _ => break 'key Some(bad("BM")),
                    },
                    // Р3 п. 6, `research/22` §16 и замер S1-20: имя найденного ресурса
                    // ExtGState и значение не имя и не словарь gs молча пропускает (класс 2),
                    // имя без ресурса — с предупреждением останавливает разбор (Г), словарь
                    // при разборе не проверяется (жалоба — при маске, Г).
                    b"SMask" => match object {
                        Some(Object::Name(name)) if name.as_bytes() == b"None" => {
                            ext.mask = Some(None)
                        }
                        Some(Object::Name(name)) => {
                            if self.resolve(Category::ExtGState, name)?.is_none() {
                                break 'key Some(format!(
                                    "/SMask /{}: no such resource (gs does not find a resource by name)",
                                    quoted(name.as_bytes())
                                ));
                            }
                            ext.issues.push((rank, Issue::Content(format!(
                            "/SMask /{} is the name of an ExtGState resource, not a mask: key skipped, the mask does not change (class 2)",
                            quoted(name.as_bytes())
                        ))));
                        }
                        Some(Object::Dict(_)) => {
                            let (spec, issue) = self.mask_spec(&found)?;
                            if let Some(text) = issue {
                                ext.issues.push((rank, Issue::Repair(text)));
                            }
                            ext.mask = Some(spec);
                        }
                        _ => ext.issues.push((
                            rank,
                            Issue::Content(
                                "/SMask is neither a name nor a dictionary: key skipped, the mask does not change (class 2)"
                                    .into(),
                            ),
                        )),
                    },
                    // Р3 п. 4: вне [0, 1] gs зажимает с предупреждением (Г), разбор идёт
                    // дальше (замер S1-20).
                    b"CA" => match numeric {
                        Some(value) => {
                            if !(0.0..=1.0).contains(&value) {
                                ext.issues.push((
                                    rank,
                                    Issue::Repair(format!(
                                        "/CA {value} outside [0, 1]: gs clamps with a warning"
                                    )),
                                ));
                            }
                            ext.stroke_alpha = Some(value.clamp(0.0, 1.0));
                        }
                        None => break 'key Some(bad("CA")),
                    },
                    b"ca" => match numeric {
                        Some(value) => {
                            if !(0.0..=1.0).contains(&value) {
                                ext.issues.push((
                                    rank,
                                    Issue::Repair(format!(
                                        "/ca {value} outside [0, 1]: gs clamps with a warning"
                                    )),
                                ));
                            }
                            ext.fill_alpha = Some(value.clamp(0.0, 1.0));
                        }
                        None => break 'key Some(bad("ca")),
                    },
                    b"AIS" => match boolean {
                        Some(flag) => ext.is_shape = Some(flag),
                        None => break 'key Some(bad("AIS")),
                    },
                    b"TK" => match boolean {
                        Some(flag) => ext.knockout = Some(flag),
                        None => break 'key Some(bad("TK")),
                    },
                    _ => {}
                }
                None
            };
            if let Some(reason) = failure {
                stop = Some(stop.map_or(rank, |stop| stop.min(rank)));
                ext.issues.push((
                    rank,
                    Issue::Repair(format!(
                        "{reason}: gs stops parsing ExtGState at this key; it and the keys after it in gs order have no effect"
                    )),
                ));
            }
        }
        // Шрифт — только если gs до `/Font` доходит; не загрузился — остановка на нём
        // (`research/22` §16.2: «`[0]` не шрифт или не загрузился»).
        if let Some((font, size, at)) = pending_font
            && let Some(rank) = gs_rank(b"Font")
            && stop.is_none_or(|stop| stop > rank)
        {
            match crate::text::font_of(self, font, at)? {
                Ok(font) => ext.font = Some((font, size.0, size.1)),
                Err(refusal) => {
                    stop = Some(rank);
                    ext.issues.push((
                        rank,
                        Issue::Repair(format!(
                            "/Font ExtGState: font not loaded ({refusal}); parsing of ExtGState stops at /Font, as in gs with an unloaded font: /Font and the keys after it in gs order have no effect"
                        )),
                    ));
                }
            }
        }
        if let Some(stop) = stop {
            ext.cut(stop);
        }
        // Действующий перенос — после остановки: ключи за ней gs не читает (`/LC 5 /TR
        // <функция>` переноса не даёт).
        let [tr, tr2, ..] = &ext.device;
        if let Some(transfer) = tr2.as_ref().or(tr.as_ref()) {
            ext.transfer = self.transfer_has_function(transfer)?;
        }
        Ok(Ok(ext))
    }

    /// Значение параметра устройства по таблице `research/22` §16.2 (и замеру П1 для
    /// `/TransferFunction` полутона).
    fn device_check(&mut self, key: &[u8], found: &Value) -> Result<Device, Error> {
        let label = String::from_utf8_lossy(key).into_owned();
        let name = found.object().and_then(Object::as_name);
        let function =
            found.stream().is_some() || found.object().is_some_and(|o| o.as_dict().is_some());
        Ok(match key {
            b"BG" | b"UCR" | b"BG2" | b"UCR2" => {
                let second = matches!(key, b"BG2" | b"UCR2");
                match name {
                    Some(name) if second && matches!(name, b"Identity" | b"Default") => Device::Set,
                    Some(_) => Device::Complain(if matches!(key, b"BG" | b"BG2") {
                        "/BG or /BG2 with an invalid name: gs complains (An ExtGState dictionary has a /BG key with a value which is a name, not a function), the key is not set"
                    } else {
                        "/UCR or /UCR2 with an invalid name: gs complains (An ExtGState dictionary has a /UCR key with a value which is a name, not a function), the key is not set"
                    }),
                    None if function => match self.function_shape(found, 0)? {
                        Some((_, 1)) => Device::Set,
                        _ => Device::Stop(format!(
                            "/{label}: function is not built or does not have 1 output (error executing PDF token)"
                        )),
                    },
                    None => Device::Stop(format!("/{label} ExtGState has an invalid type")),
                }
            }
            b"TR" | b"TR2" => match found.object() {
                Some(Object::Name(name)) => {
                    let allowed = name.as_bytes() == b"Identity"
                        || (key == b"TR2" && name.as_bytes() == b"Default");
                    if allowed {
                        Device::Set
                    } else {
                        Device::Complain(
                            "/TR or /TR2 with an invalid name: gs complains (An ExtGState dictionary has a /TR key with a value which is a name other than /Identity), the key is not set",
                        )
                    }
                }
                Some(Object::Array(items)) => {
                    let count = items.len();
                    let mut good = count == 4;
                    for index in 0..count {
                        if !good {
                            break;
                        }
                        let item = match found.item(index) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        good = match item {
                            Some(item) => match item.object().and_then(Object::as_name) {
                                Some(name) => matches!(name, b"Identity" | b"Default"),
                                None => self.transfer_function(&item)?,
                            },
                            None => false,
                        };
                    }
                    if good {
                        Device::Set
                    } else {
                        Device::Stop(format!(
                            "/{label} as an array: not 4 elements or an element is not /Identity, /Default or a 1 → 1 function (error executing PDF token)"
                        ))
                    }
                }
                _ if function => {
                    if self.transfer_function(found)? {
                        Device::Set
                    } else {
                        Device::Stop(format!(
                            "/{label}: function is not built or is not 1 → 1 (error executing PDF token)"
                        ))
                    }
                }
                _ => Device::Stop(format!("/{label} ExtGState has an invalid type")),
            },
            _ => match name {
                Some(b"Default") => Device::Set,
                Some(_) => Device::Stop(
                    "/HT as a name other than /Default (error executing PDF token)".to_string(),
                ),
                None if !function || self.key(found, b"HalftoneType")?.is_none() => {
                    Device::Complain(
                        "/HT is not a halftone: gs reports an error setting the halftone, the halftone stays",
                    )
                }
                None if self.halftone_transfer_dict(found)? => Device::Complain(
                    "/TransferFunction of the halftone is not a stream: gs complains (typecheck), the halftone stays",
                ),
                None => Device::Set,
            },
        })
    }

    /// Функция «1 вход → 1 выход» (перенос `/TR`, `/TR2`, `research/22` §16.2).
    fn transfer_function(&mut self, value: &Value) -> Result<bool, Error> {
        let function =
            value.stream().is_some() || value.object().is_some_and(|o| o.as_dict().is_some());
        Ok(function && self.function_shape(value, 0)? == Some((1, 1)))
    }

    /// В переносе есть функция: значение само функция или массив с функцией.
    fn transfer_has_function(&mut self, value: &Value) -> Result<bool, Error> {
        if let Some(Object::Array(items)) = value.object() {
            for index in 0..items.len() {
                let item = match value.item(index) {
                    Some(child) => resolve(&mut self.memo, child)?,
                    None => None,
                };
                if item.is_some_and(|item| item.object().and_then(Object::as_name).is_none()) {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        Ok(value.object().and_then(Object::as_name).is_none())
    }

    /// Число входов и выходов функции параметров устройства по форме словаря:
    /// `/FunctionType` 0 и 4 — поток с `/Domain` и `/Range`; 2 — словарь, выходов —
    /// длина `/C0` и `/C1` (без них 1, разные — не строится); 3 — словарь с
    /// `/Functions`, выходов — по `/Range` или по первой функции. Отсчёты и программа
    /// типа 4 не проверяются (строка очереди). `None` — не функция.
    fn function_shape(
        &mut self,
        value: &Value,
        depth: usize,
    ) -> Result<Option<(usize, usize)>, Error> {
        if depth > 8 {
            return Ok(None);
        }
        let pairs = |found: &Option<Value>| match found.as_ref().and_then(Value::object) {
            Some(Object::Array(items)) if !items.is_empty() && items.len() % 2 == 0 => {
                Some(items.len() / 2)
            }
            _ => None,
        };
        let length = |found: &Option<Value>| match found.as_ref().map(Value::object) {
            None => Some(1),
            Some(Some(Object::Array(items))) => Some(items.len()),
            Some(_) => None,
        };
        let Some(kind) = self.int_key(value, b"FunctionType")? else {
            return Ok(None);
        };
        let Some(inputs) = pairs(&self.key(value, b"Domain")?) else {
            return Ok(None);
        };
        let range = pairs(&self.key(value, b"Range")?);
        let stream = value.stream().is_some();
        let outputs = match kind {
            0 | 4 if stream => range,
            2 if !stream => {
                let c0 = length(&self.key(value, b"C0")?);
                let c1 = length(&self.key(value, b"C1")?);
                match (c0, c1) {
                    (Some(c0), Some(c1)) if c0 == c1 && c0 > 0 => Some(c0),
                    _ => None,
                }
            }
            3 if !stream => {
                let first = match self.key(value, b"Functions")? {
                    Some(functions) => match functions.item(0) {
                        Some(child) => resolve(&mut self.memo, child)?,
                        None => None,
                    },
                    None => None,
                };
                match (range, first) {
                    (Some(range), Some(_)) => Some(range),
                    (None, Some(first)) => {
                        self.function_shape(&first, depth + 1)?.map(|(_, out)| out)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        Ok(outputs.map(|outputs| (inputs, outputs)))
    }

    /// У полутона (`/HT`) или его составляющих типа 5 `/TransferFunction` — словарь, а
    /// не поток (замер П1: gs жалуется `typecheck`, пластины не меняются).
    fn halftone_transfer_dict(&mut self, halftone: &Value) -> Result<bool, Error> {
        let dict_function = |found: &Option<Value>| {
            found
                .as_ref()
                .is_some_and(|value| value.stream().is_none() && value.dict().is_some())
        };
        if dict_function(&self.key(halftone, b"TransferFunction")?) {
            return Ok(true);
        }
        let names: Vec<Name> = halftone
            .dict()
            .map(|dict| dict.iter().map(|(name, _)| name.clone()).collect())
            .unwrap_or_default();
        for name in names {
            if name.as_bytes() == b"TransferFunction" {
                continue;
            }
            if let Some(part) = self.key(halftone, name.as_bytes())?
                && part.dict().is_some()
                && dict_function(&self.key(&part, b"TransferFunction")?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Словарь `/SMask`: маска (нет — маски нет) и жалоба gs. Разбор ExtGState на нём
    /// не останавливается (`research/22` §16; замер S1-20: `/S` неизвестный — маска
    /// Luminosity, без `/G` — маски нет, прежняя тоже снята).
    fn mask_spec(&mut self, value: &Value) -> Result<(Option<MaskSpec>, Option<String>), Error> {
        let mut issue = None;
        let subtype = match self.key(value, b"S")?.as_ref().and_then(Value::object) {
            Some(Object::Name(name)) if matches!(name.as_bytes(), b"Luminosity" | b"Alpha") => {
                name.clone()
            }
            _ => {
                issue = Some(
                    "/S of the soft mask is neither Luminosity nor Alpha: gs warns and takes Luminosity"
                        .to_string(),
                );
                Name::new(&b"Luminosity"[..])
            }
        };
        let Some(group) = self.key(value, b"G")? else {
            return Ok((
                None,
                Some("soft mask has no /G: gs warns, there is no mask".into()),
            ));
        };
        if group.stream().is_none() {
            return Ok((
                None,
                Some("/G of the soft mask is not a form stream: gs warns, there is no mask".into()),
            ));
        }
        let backdrop = self.key(value, b"BC")?;
        let transfer = self.key(value, b"TR")?;
        Ok((
            Some(MaskSpec {
                subtype,
                group,
                backdrop,
                transfer,
            }),
            issue,
        ))
    }

    fn apply_ext(&mut self, ext: &ExtG, at: At) -> Result<(), Error> {
        let force = self.force;
        let mut features = Vec::new();
        if ext.intent.is_some() {
            features.push(Feature::Intent);
        }
        if ext.intent_unknown {
            self.content(
                "unknown rendering intent /RI: RelativeColorimetric, as gs does (§8.6.5.8, class A)",
                at.from,
            );
        }
        if ext.flatness_beyond {
            self.gs_limit_number("/FL", at.from);
        }
        if ext.black_point_unknown {
            self.content(
                "unknown /UseBlackPtComp value: Default (ISO 32000-2 §8.6.5.9, class 2)",
                at.from,
            );
        }
        if ext.line_beyond.is_some() {
            self.gs_limit_number("ExtGState line key", at.from);
        }
        if ext.transfer {
            features.push(Feature::Transfer);
        }
        let gs_mode = self.it.gs_mode;
        let mut tk_ignored = false;
        if let Some(frame) = self.frame_mut() {
            let in_text = frame.text.is_some();
            let state = &mut frame.state;
            if let Some(width) = ext.width {
                state.line.width = width;
            }
            if let Some(cap) = ext.cap {
                state.line.cap = cap;
            }
            if let Some(join) = ext.join {
                state.line.join = join;
            }
            if let Some(miter) = ext.miter {
                state.line.miter = miter;
            }
            if let Some(dash) = &ext.dash {
                state.line.dash = dash.clone();
            }
            if let Some(intent) = &ext.intent {
                state.intent = intent.clone();
            }
            // ISO 32000-2 §8.6.8: `UseBlackPtComp` is ignored in a `d1` glyph and in an
            // uncoloured pattern cell.
            if let Some(black_point) = ext.black_point
                && !frame.mode.d1
                && !frame.mode.uncolored
            {
                state.black_point = black_point;
            }
            // табл. 58, замер Г1: `/OP` без ключа `/op` задаёт и `op`; ключ `/op` с
            // любым значением, даже неверным, это отменяет (`research/22` §16.1).
            // `Force::overprint_off`: `/OP`, `/op`, `/OPM` are not applied.
            if !force.overprint_off {
                if let Some(stroke) = ext.stroke_overprint {
                    state.overprint.stroke = stroke;
                    if !ext.fill_overprint_key {
                        state.overprint.fill = stroke;
                    }
                }
                if let Some(fill) = ext.fill_overprint {
                    state.overprint.fill = fill;
                }
                if let Some(mode) = ext.mode {
                    state.overprint.mode = mode;
                }
                if ext.stroke_overprint == Some(true) || ext.fill_overprint == Some(true) {
                    features.push(Feature::Overprint);
                }
            }
            if let Some((font, size, size_gs)) = &ext.font {
                state.text.font = Some(font.clone());
                state.text.size = *size;
                state.text.gs.size = *size_gs;
            }
            if ext.device.iter().any(Option::is_some) {
                let mut device = (*state.device).clone();
                let slots = [
                    &mut device.transfer,
                    &mut device.transfer2,
                    &mut device.black_generation,
                    &mut device.black_generation2,
                    &mut device.undercolor,
                    &mut device.undercolor2,
                    &mut device.halftone,
                ];
                for (slot, value) in slots.into_iter().zip(&ext.device) {
                    if let Some(value) = value {
                        *slot = Some(value.clone());
                    }
                }
                state.device = Arc::new(device);
                features.push(Feature::DeviceParams);
            }
            if let Some(flatness) = ext.flatness {
                state.flatness = flatness;
            }
            if let Some(smoothness) = ext.smoothness {
                state.smoothness = Some(smoothness);
            }
            if let Some(adjust) = ext.adjust {
                state.stroke_adjust = Some(adjust);
            }
            // `Force::opaque`: `/BM`, `/CA`, `/ca`, `/SMask` are not applied.
            let (blend, stroke_alpha, fill_alpha, mask_off) = if force.opaque {
                (None, None, None, false)
            } else {
                (
                    ext.blend.as_ref(),
                    ext.stroke_alpha,
                    ext.fill_alpha,
                    matches!(&ext.mask, Some(None)),
                )
            };
            if let Some(blend) = blend {
                state.blend = blend.clone();
                let effective = blend_effective(blend);
                if !matches!(effective, b"Normal" | b"Compatible") {
                    features.push(Feature::BlendMode);
                }
                if effective == b"SoftLight" {
                    features.push(Feature::SoftLight);
                }
            }
            if let Some(alpha) = stroke_alpha {
                state.alpha.stroke = alpha;
                if alpha < 1.0 {
                    features.push(Feature::ConstantAlpha);
                }
            }
            if let Some(alpha) = fill_alpha {
                state.alpha.fill = alpha;
                if alpha < 1.0 {
                    features.push(Feature::ConstantAlpha);
                }
            }
            if let Some(shape) = ext.is_shape {
                state.alpha.is_shape = shape;
                if shape {
                    features.push(Feature::AlphaIsShape);
                }
            }
            if let Some(knockout) = ext.knockout {
                // ISO 32000-2 §9.3.8: `TK` set between `BT` and `ET` is ignored (brief
                // S1-73-P3, D1); gs mode applies it at once.
                if in_text && !gs_mode {
                    tk_ignored = knockout != state.text_knockout;
                } else {
                    state.text_knockout = knockout;
                }
                if !knockout {
                    features.push(Feature::TextKnockout);
                }
            }
            if mask_off {
                state.soft_mask = None;
            }
        }
        if tk_ignored {
            self.tk_in_text = self.tk_in_text.saturating_add(1);
        }
        for feature in features {
            self.memo.feature(feature);
        }
        if let Some((font, ..)) = &ext.font {
            crate::text::font_set(self, font, at.from);
        }
        Ok(())
    }

    /// Мягкая маска при `gs`: группа исполняется отдельной областью с CTM этого момента
    /// (§11.6.5.2); плашек не даёт.
    ///
    /// Состояние группы — копия состояния на момент `gs`, после ключей этого `ExtGState`
    /// до `/SMask` по порядку gs (цвет, линия, текст, обтравка, `/RI`, `/SM`, `/FL` и
    /// прочее): стандарт задаёт только CTM маски (ISO 32000-1 §11.6.5.2), gs рисует поток
    /// маски в снятой копии (`research/27` §18.3 п. 6; замер шага 6 — `measurements.md`,
    /// A3 `ШМ-6*`, страница корпуса с обтравкой при `gs`). `AIS` и `TK` gs разбирает после
    /// `/SMask`: `held` — их значения до этого `ExtGState` (A3 `ШМ-6-ais`, `ШМ-6-tk`).
    /// Сброс — по §11.6.6 для группы прозрачности: режим Normal, альфы 1, маски нет; к
    /// обтравке добавляется `/BBox` группы.
    fn soft_mask(&mut self, spec: &MaskSpec, held: (bool, bool), at: At) -> Result<(), Error> {
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let ctm = frame.state.ctm;
        let clip = frame.state.clip.clone();
        let parent_mode = frame.mode;
        let caller = frame.state.clone();
        let mask = Arc::new(SoftMask {
            subtype: spec.subtype.clone(),
            group: spec.group.clone(),
            backdrop: spec.backdrop.clone(),
            transfer: spec.transfer.clone(),
            ctm,
        });
        self.memo.feature(if spec.subtype.as_bytes() == b"Alpha" {
            Feature::SoftMaskAlpha
        } else {
            Feature::SoftMaskLuminosity
        });
        if let Some(frame) = self.frame_mut() {
            frame.state.soft_mask = Some(mask.clone());
        }
        let group = spec.group.clone();
        let Some(id) = group.id() else {
            return Ok(());
        };
        if self.active(id) {
            self.repair("loop: a soft mask group runs inside itself", at.from);
            return Ok(());
        }
        let info = match self.form_info(&group)? {
            Ok(info) => info,
            Err(refusal) => {
                self.repair(format!("soft mask group: {refusal}"), at.from);
                return Ok(());
            }
        };
        if info.beyond {
            self.gs_limit_number("/BBox or /Matrix of a soft mask group", at.from);
        }
        let matrix = Matrix::read(info.matrix, info.matrix_gs).then(&ctm);
        let form_group = self.form_group(id, &group)?;
        // Бриф S1-29, Р5: группа маски с `/CS` CIE — то же условие, что у `open_mask`
        // рендера: `/CS`, иначе `/ColorSpace`, при любом `/S` маски и словаря группы.
        if let Some(found) = &form_group
            && let Some(space) = found.space.as_ref().or(found.color_space.as_ref())
            && matches!(
                **space,
                ColorSpace::IccBased { .. }
                    | ColorSpace::CalGray(_)
                    | ColorSpace::CalRGB(_)
                    | ColorSpace::Lab(_)
            )
        {
            self.memo.feature(Feature::SoftMaskCie);
        }
        let (context, inherited) = self.bound_resources(Owner::Object(id), &group)?;
        let bytes = self.memo.decode(&group)?;
        // Маска, заданная в процедуре глифа Type 3, — у рендера `R10+` (gs рисует её не
        // снятым цветом, замер ревью диффа шага 6, С1): здесь — как вне глифа.
        let mut state = caller;
        state.ctm = matrix;
        state.base = matrix;
        state.blend = Arc::new(Object::Name(Name::new(&b"Normal"[..])));
        let (is_shape, text_knockout) = held;
        state.alpha = crate::state::Alpha {
            is_shape,
            ..crate::state::Alpha::default()
        };
        state.text_knockout = text_knockout;
        state.soft_mask = None;
        state.saved_dash = 0;
        state.saved_bytes = 0;
        self.bbox_clip(&mut state, &info.bbox_gs, matrix);
        let mode = crate::run::Mode {
            mask: true,
            ..parent_mode
        };
        // Ключ пропуска повтора в `inks` — по состоянию группы маски, снятому при `gs`
        // (Р3 п. 7; шаг 6): узоры цвета и шрифт — как у формы (`key_for`).
        let key = self.skip_repeats.then(|| {
            let mut key = ScopeKey::of(
                Level::Mask,
                id,
                0,
                inherited.map(|_| context),
                self.visible(),
                mode,
                &state,
            );
            key.census = self.census_key(&state);
            key
        });
        self.enter(NewFrame {
            scope: ScopeData::SoftMask {
                mask,
                matrix,
                bbox: info.bbox,
                clip,
                group: form_group,
            },
            level: Level::Mask,
            content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
            context,
            inherited,
            state,
            mode,
            object: Some(id),
            key,
        })?;
        Ok(())
    }

    /// Свой `/Resources` ячейки, глифа Type 3 или группы маски; нет — ресурсы страницы,
    /// как gs (S1-22, правка 2; вид аннотации — так же).
    pub(crate) fn bound_resources(
        &mut self,
        owner: Owner,
        holder: &Value,
    ) -> Result<(usize, Option<bool>), Error> {
        match self.memo.resources_of(owner, holder)? {
            Some(context) => Ok((context, None)),
            None => Ok((self.page_context, Some(true))),
        }
    }

    /// Свой `/Resources` формы; нет — ресурсы страницы, откуда бы её ни вызвали (ISO
    /// 32000-2 §7.8.3; решение 2026-12-05, посадка Ц6 S1-50). С правилом gs
    /// ([`crate::Interpreter::set_form_resources_gs`]) — контекст gs вызывающего кадра (замер
    /// S1-22; решение 2026-11-28).
    pub(crate) fn resources_for(
        &mut self,
        owner: Owner,
        holder: &Value,
    ) -> Result<(usize, Option<bool>), Error> {
        match self.memo.resources_of(owner, holder)? {
            Some(context) => Ok((context, None)),
            None => {
                let context = if self.it.form_resources_gs {
                    self.caller_gs_context()
                } else {
                    self.page_context
                };
                Ok((context, Some(context == self.page_context)))
            }
        }
    }

    /// Контекст gs верхнего кадра — вызывающего для нового кадра (у страницы до входа —
    /// страница).
    pub(crate) fn caller_gs_context(&self) -> usize {
        self.frame()
            .map_or(self.page_context, |frame| frame.gs_context)
    }

    /// Поле ключа повтора формы без своих `/Resources` (посадка Ц6 S1-50): контекст кадра
    /// и контекст gs вызывающего, если он не страница. У ячейки, глифа и маски без своих
    /// ресурсов контекст gs — страница: поле — один контекст ([`ScopeKey::of`]).
    pub(crate) fn inherit_key(
        &self,
        context: usize,
        inherited: Option<bool>,
    ) -> Option<(usize, Option<usize>)> {
        let gs = self.caller_gs_context();
        inherited.map(|_| (context, (gs != self.page_context).then_some(gs)))
    }

    /// Исполняется ли объект сейчас: цикл форм, паттернов, глифов.
    pub(crate) fn active(&self, id: ObjId) -> bool {
        self.frames.iter().any(|frame| frame.object == Some(id))
    }

    /// Обтравка по BBox области в её пространстве.
    pub(crate) fn bbox_clip(&self, state: &mut GState<'d>, bbox: &Rect, ctm: Matrix) {
        let parent = state.clip.clone();
        state.clip = Arc::new(Clip::Path {
            parent,
            path: Arc::new(Run::rect_path(bbox)),
            ctm,
            rule: FillRule::NonZero,
            flatness: state.flatness,
        });
        state.clip_segments += 1;
        state.clip_nodes += 1;
    }

    fn form_info(&mut self, value: &Value) -> Result<Result<Arc<FormInfo>, Refusal>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some(found) = self.cache.forms.get(&id) {
            return Ok(found.clone());
        }
        let found = self.form_info_uncached(value)?.map(Arc::new);
        self.memo.retain(3 * ENTRY, Some(id))?;
        self.cache.forms.insert(id, found.clone());
        Ok(found)
    }

    fn form_info_uncached(&mut self, value: &Value) -> Result<Result<FormInfo, Refusal>, Error> {
        let (bbox, bbox_gs, bbox_beyond) = match self.numbers_key(value, b"BBox", 4)? {
            Ok(Some(numbers)) => match (rect_from(&numbers.exact), rect_from(&numbers.gs)) {
                (Some(bbox), Some(gs)) => (bbox, gs, numbers.beyond),
                _ => return Ok(Err("form /BBox is not 4 numbers".into())),
            },
            Ok(None) => return Ok(Err("form has no /BBox".into())),
            Err(()) => return Ok(Err("form /BBox is not 4 numbers".into())),
        };
        let (matrix, matrix_gs, matrix_beyond) = match self.numbers_key(value, b"Matrix", 6)? {
            Ok(Some(numbers)) => match (
                <[f64; 6]>::try_from(numbers.exact),
                <[f64; 6]>::try_from(numbers.gs),
            ) {
                (Ok(matrix), Ok(gs)) => (matrix, gs, numbers.beyond),
                _ => return Ok(Err("form /Matrix is not 6 numbers".into())),
            },
            Ok(None) => (IDENTITY, IDENTITY, false),
            Err(()) => return Ok(Err("form /Matrix is not 6 numbers".into())),
        };
        Ok(Ok(FormInfo {
            bbox,
            bbox_gs,
            matrix,
            matrix_gs,
            beyond: bbox_beyond || matrix_beyond,
        }))
    }

    // ---- XObject ----

    fn invoke(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"Do", ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        let Some(value) = self.lookup(Category::XObject, &resource)? else {
            self.repair(
                format!(
                    "Do: resource /XObject /{} not found",
                    quoted(resource.as_bytes())
                ),
                at.from,
            );
            return Ok(());
        };
        if value.stream().is_none() {
            self.repair("Do: XObject is not a stream", at.from);
            return Ok(());
        }
        // Вид XObject — без копии имени: `/Subtype` может быть длинным, а `Do`
        // повторяться (ревью диффа S1-12, п. 9).
        let subtype = self.key(&value, b"Subtype")?;
        let kind = match subtype
            .as_ref()
            .map(|found| found.object().and_then(Object::as_name))
        {
            None => XKind::Absent,
            Some(Some(b"Image")) => XKind::Image,
            Some(Some(b"Form")) => XKind::Form,
            Some(_) => XKind::Other,
        };
        // /OC XObject: выключенный — не исполняется (§8.11.3.3). Значение не копируется:
        // прямой OCMD может нести `/OCGs` на миллион ссылок, а `Do` повторяться.
        let holder = value.clone();
        if let Some(raw) = holder.dict().and_then(|dict| dict.get(b"OC")) {
            self.memo.feature(Feature::XObjectOc);
            let resolved = self.key(&value, b"OC")?;
            // `/OC` не словарь: gs пишет «Optional content (/OC) did not reference a
            // dictionary object» и рисует — починка (бриф S1-21, Р1; замер З1 `do_oc_*`).
            let not_dict = resolved
                .as_ref()
                .is_some_and(|found| found.stream().is_some() || found.dict().is_none());
            if not_dict {
                self.repair(
                    "Do: /OC of the XObject is not a dictionary (§8.11.3.3): gs draws with a message",
                    at.from,
                );
            } else {
                let layers = &self.it.layers;
                let place = OcPlace::Object(value.holder());
                let visible = self.memo.visible(layers, raw, resolved.as_ref(), place)?;
                if !visible {
                    self.emit_hidden(b"Do", ops, at);
                    return Ok(());
                }
            }
        }
        match kind {
            XKind::Image => self.image_xobject(value, ops, at),
            XKind::Form => self.form(value, ops, at),
            XKind::Absent => {
                self.repair("XObject without /Subtype: executed as a form", at.from);
                self.form(value, ops, at)
            }
            XKind::Other => {
                self.repair("XObject of unknown /Subtype: skipped", at.from);
                Ok(())
            }
        }
    }

    /// Событие оператора, который не исполнил область: `visible: false`.
    fn emit_hidden(&mut self, name: &[u8], ops: &[Object], at: At) {
        let hidden = self.hidden;
        self.hidden += 1;
        self.emit(name, ops, at);
        self.hidden = hidden;
    }

    fn form(&mut self, value: Value, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(id) = value.id() else {
            self.repair("form without an object number", at.from);
            return Ok(());
        };
        let info = match self.form_info(&value)? {
            Ok(info) => info,
            Err(refusal) => {
                self.repair(format!("Do: {refusal}: form skipped"), at.from);
                return Ok(());
            }
        };
        if info.bbox.right - info.bbox.left == 0.0 || info.bbox.top - info.bbox.bottom == 0.0 {
            self.content(
                "form with a BBox of zero width or height is not drawn (class A)",
                at.from,
            );
            self.emit(b"Do", ops, at);
            return Ok(());
        }
        if self.active(id) {
            self.repair("form loop: repeated Do skipped", at.from);
            return Ok(());
        }
        let mut group = self.form_group(id, &value)?;
        if let Some(group) = &mut group {
            self.group_select(group, false, at.from)?;
        }
        if let Some(group) = &group {
            if group.transparency {
                self.group_features(group, false);
                if self.visible() {
                    self.memo.feature(Feature::FormGroup);
                }
            } else if self.visible() {
                // gs сбрасывает состояние и у такой группы (замер S1-20, R9), по
                // стандарту она не группа: по событиям не отличить (Р3 п. 2).
                self.memo.feature(Feature::GroupSubtype);
            }
        }
        let (context, inherited) = self.resources_for(Owner::Object(id), &value)?;
        let bytes = self.memo.decode(&value)?;
        self.emit(b"Do", ops, at);
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let matrix = Matrix::read(info.matrix, info.matrix_gs).then(&frame.state.ctm);
        let mut state = frame.state.clone();
        state.ctm = matrix;
        state.base = matrix;
        let caller = Box::new(Caller {
            alpha: state.alpha,
            blend: state.blend.clone(),
            soft_mask: state.soft_mask.clone(),
            overprint: state.overprint,
        });
        // §11.6.6: внутри группы прозрачности `ca`, `CA` — 1, режим Normal, маски нет;
        // `AIS` — как у вызывающего.
        if group.as_ref().is_some_and(|group| group.transparency) {
            state.alpha.fill = 1.0;
            state.alpha.stroke = 1.0;
            state.blend = normal_blend();
            state.soft_mask = None;
        }
        let mode = frame.mode;
        if info.beyond {
            self.gs_limit_number("/BBox or /Matrix of the form", at.from);
        }
        let mut key = self.key_for(Level::Form, id, 0, inherited.map(|_| context));
        if let Some(key) = key.as_mut() {
            key.inherited = self.inherit_key(context, inherited);
        }
        self.bbox_clip(&mut state, &info.bbox_gs, matrix);
        self.enter(NewFrame {
            scope: ScopeData::Form {
                form: value,
                matrix,
                bbox: info.bbox,
                group,
                caller,
            },
            level: Level::Form,
            content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
            context,
            inherited,
            state,
            mode,
            object: Some(id),
            key,
        })?;
        self.segments()?;
        Ok(())
    }

    /// Группа формы `id`: `/Group` и его `/CS` разбираются один раз за прогон (ревью
    /// диффа S1-12, п. 3); признаки группы ставит первый разбор.
    fn form_group(&mut self, id: ObjId, value: &Value) -> Result<Option<Group>, Error> {
        // `Force::opaque`: `/Group` of a form is not announced, the form is a plain form.
        if self.force.opaque {
            return Ok(None);
        }
        if let Some(found) = self.cache.groups.get(&id) {
            return Ok(found.clone());
        }
        let group = match self.key(value, b"Group")? {
            Some(group) => self.group(&group)?,
            None => None,
        };
        self.memo.retain(3 * ENTRY, Some(id))?;
        self.cache.groups.insert(id, group.clone());
        Ok(group)
    }

    /// Ключ пропуска повтора (решение 9) по состоянию верхнего кадра.
    pub(crate) fn key_for(
        &self,
        level: Level,
        object: ObjId,
        code: u32,
        inherited: Option<usize>,
    ) -> Option<ScopeKey> {
        let frame = self.frame()?;
        self.key_with(level, object, code, inherited, &frame.state)
    }

    /// Ключ пропуска повтора (решение 9) по состоянию `state`: у ячейки узора — её начало
    /// (бриф S1-73 П1, Т5); режим и видимость — верхнего кадра.
    pub(crate) fn key_with(
        &self,
        level: Level,
        object: ObjId,
        code: u32,
        inherited: Option<usize>,
        state: &GState<'d>,
    ) -> Option<ScopeKey> {
        if !self.skip_repeats {
            return None;
        }
        let frame = self.frame()?;
        let mut key = ScopeKey::of(
            level,
            object,
            code,
            inherited,
            self.visible(),
            frame.mode,
            state,
        );
        key.census = self.census_key(state);
        Some(key)
    }

    fn image_info(&mut self, value: &Value) -> Result<Result<Arc<Image>, Refusal>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some(found) = self.cache.images.get(&id) {
            return Ok(found.clone());
        }
        let found = self.image_uncached(value)?.map(Arc::new);
        self.memo.retain(4 * ENTRY, Some(id))?;
        self.cache.images.insert(id, found.clone());
        Ok(found)
    }

    fn image_uncached(&mut self, value: &Value) -> Result<Result<Image, Refusal>, Error> {
        let mut abbreviated = Vec::new();
        let width = self.image_key(value, b"Width", "W", &mut abbreviated)?;
        let height = self.image_key(value, b"Height", "H", &mut abbreviated)?;
        let number_of =
            |found: &Option<Value>| found.as_ref().and_then(|f| f.object().and_then(number));
        if number_of(&width).is_none() || number_of(&height).is_none() {
            return Ok(Err("image has no /Width or /Height".into()));
        }
        let image_mask = self
            .image_key(value, b"ImageMask", "IM", &mut abbreviated)?
            .is_some_and(|found| matches!(found.object(), Some(Object::Bool(true))));
        let bits = self.image_key(value, b"BitsPerComponent", "BPC", &mut abbreviated)?;
        let space_key = self.image_key(value, b"ColorSpace", "CS", &mut abbreviated)?;
        let decode = self.image_key(value, b"Decode", "D", &mut abbreviated)?;
        let interpolate = self.image_key(value, b"Interpolate", "I", &mut abbreviated)?;
        let intent = self.key(value, b"Intent")?;
        let mask = self.key(value, b"Mask")?;
        let (filters, filter_features) = self.filters(value)?;
        let jpx = filters
            .last()
            .is_some_and(|name| name.as_bytes() == b"JPXDecode");
        // E8, E9: `ImageMask` с `/ColorSpace` — маска при BPC 1 без `/Mask`, иначе
        // обычное изображение; у gs — сообщение в обоих случаях.
        let bpc_one = bits
            .as_ref()
            .is_none_or(|found| found.object().and_then(number) == Some(1.0));
        let both = image_mask && space_key.is_some();
        let stencil = image_mask && (!both || (bpc_one && mask.is_none()));
        let space = match &space_key {
            Some(found) if !stencil => match self.space_of(found.clone())? {
                Ok(space) => Some(space),
                Err(refusal) => return Ok(Err(refusal)),
            },
            _ => None,
        };
        let components = if stencil {
            Some(1)
        } else {
            space.as_ref().map(|space| space.components())
        };
        let decode_items = match &decode {
            Some(found) => Some(self.number_items(found)?),
            None => None,
        };
        let key_items = match &mask {
            Some(found) if matches!(found.object(), Some(Object::Array(_))) => {
                Some(self.number_items(found)?)
            }
            _ => None,
        };
        let keys = DictKeys {
            width: width.as_ref().and_then(Value::object),
            height: height.as_ref().and_then(Value::object),
            bits: bits.as_ref().and_then(Value::object),
            decode: decode_items,
            key: key_items,
            intent: intent.as_ref().and_then(Value::object),
            interpolate: interpolate.as_ref().and_then(Value::object),
            abbreviated,
        };
        let mut checked = check_dict(
            &keys,
            &Shape {
                stencil,
                components,
                jpx,
            },
        );
        if both {
            checked.notes.push(DictNote {
                repair: true,
                text: "ImageMask together with /ColorSpace (E8, E9)".into(),
            });
        }
        if !stencil && space.is_none() && !jpx {
            checked.notes.push(DictNote {
                repair: true,
                text: "image XObject without /ColorSpace: not drawn (E5)".into(),
            });
            checked.skip = Skip::All;
        }
        let masks = Masks {
            stencil,
            color_key: matches!(
                mask.as_ref().and_then(Value::object),
                Some(Object::Array(_))
            ),
            explicit: mask.as_ref().is_some_and(|mask| mask.stream().is_some()),
            // `Force::opaque`: `/SMask` and `/SMaskInData` are not read.
            soft: !self.force.opaque
                && (self.key(value, b"SMask")?.is_some()
                    || self
                        .int_key(value, b"SMaskInData")?
                        .is_some_and(|flag| flag != 0)),
        };
        let interpolate = interpolate
            .as_ref()
            .is_some_and(|found| matches!(found.object(), Some(Object::Bool(true))));
        Ok(Ok(Image {
            shared_space: true,
            dict: Src::Value(value.clone()),
            space,
            width: checked.width,
            height: checked.height,
            bits: checked.bits,
            masks,
            filters,
            filter_features,
            decode: decode.is_some(),
            interpolate,
            data: None,
            inline_bytes: None,
            notes: checked.notes.into(),
            skip: checked.skip,
            default_rgb: None,
            default_cmyk: None,
            declared_device: None,
        }))
    }

    /// Ключ словаря изображения; нет — сокращение встроенного (E13: gs его принимает с
    /// сообщением).
    fn image_key(
        &mut self,
        value: &Value,
        long: &[u8],
        short: &'static str,
        abbreviated: &mut Vec<&'static str>,
    ) -> Result<Option<Value>, Error> {
        if let Some(found) = self.key(value, long)? {
            return Ok(Some(found));
        }
        let found = self.key(value, short.as_bytes())?;
        if found.is_some() {
            abbreviated.push(short);
        }
        Ok(found)
    }

    /// Числа массива по элементам (`None` — не число); не массив — один `None`.
    fn number_items(&mut self, found: &Value) -> Result<Vec<Option<f64>>, Error> {
        let Some(Object::Array(items)) = found.object() else {
            return Ok(vec![None]);
        };
        let mut out = Vec::with_capacity(items.len().min(64));
        for index in 0..items.len() {
            let item = match found.item(index) {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            out.push(item.and_then(|item| item.object().and_then(number)));
        }
        // Копия чисел — в оценке памяти прогона, как список фильтров.
        self.memo.objects += 8 * out.len();
        Ok(out)
    }

    /// `/Alternates` (§8.9.5.4, E10): запись с `/DefaultForPrinting true` заменяет
    /// изображение, прочие не действуют. Выбор — один на объект изображения за прогон;
    /// обход массива списывается в работу элементов (`Spent::items`) по одному на
    /// элемент, так что длинный массив упирается в `Limits::items`, а повторные `Do`
    /// его не обходят (ревью безопасности b667f98, как Б1 и Н1 у `/Filter`).
    fn alternate(&mut self, value: &Value) -> Result<Option<Value>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some(found) = self.cache.alternates.get(&id) {
            return Ok(found.clone());
        }
        let found = self.alternate_uncached(value, id)?;
        self.memo.retain(2 * ENTRY, Some(id))?;
        self.cache.alternates.insert(id, found.clone());
        Ok(found)
    }

    fn alternate_uncached(&mut self, value: &Value, id: ObjId) -> Result<Option<Value>, Error> {
        let Some(list) = self.key(value, b"Alternates")? else {
            return Ok(None);
        };
        let Some(Object::Array(items)) = list.object() else {
            return Ok(None);
        };
        let count = items.len();
        self.memo.charge(count, Some(id))?;
        for index in 0..count {
            let Some(child) = list.item(index) else {
                continue;
            };
            let Some(entry) = resolve(&mut self.memo, child)? else {
                continue;
            };
            let printing = self
                .key(&entry, b"DefaultForPrinting")?
                .is_some_and(|found| matches!(found.object(), Some(Object::Bool(true))));
            if printing
                && let Some(image) = self.key(&entry, b"Image")?
                && image.stream().is_some()
            {
                return Ok(Some(image));
            }
        }
        Ok(None)
    }

    /// Имена `/Filter` по порядку.
    /// Фильтры изображения. `/Filter` по ссылке — один список на объект за прогон, а не
    /// копия на каждое изображение (перепроверка ревью диффа, Н1); прямой — у одного
    /// изображения, оно разбирается один раз.
    ///
    /// Признаки переписи по фильтрам считаются здесь же, один раз на список: обход
    /// общего `/Filter` на каждый `Do` стоил бы его длину на оператор мимо `Spent`
    /// (финальная перепроверка ревью диффа, Б1).
    fn filters(&mut self, value: &Value) -> Result<Filters, Error> {
        let shared = match value.dict().and_then(|dict| dict.get(b"Filter")) {
            Some(Object::Ref(id)) => Some(*id),
            _ => None,
        };
        if let Some(id) = shared
            && let Some(found) = self.cache.filters.get(&id)
        {
            return Ok(found.clone());
        }
        let Some(found) = self.key(value, b"Filter")? else {
            return Ok((Arc::from(Vec::new()), Arc::from(Vec::new())));
        };
        let list: Arc<[Name]> = match found.object() {
            Some(Object::Name(name)) => Arc::from(vec![name.clone()]),
            Some(Object::Array(items)) => {
                let mut out = Vec::new();
                for index in 0..items.len() {
                    if let Some(child) = found.item(index)
                        && let Some(item) = resolve(&mut self.memo, child)?
                        && let Some(Object::Name(name)) = item.object()
                    {
                        out.push(name.clone());
                    }
                }
                out.into()
            }
            _ => Arc::from(Vec::new()),
        };
        let features = filter_features(&list);
        // Копия имён и признаки — в оценке памяти прогона: у общего объекта — одни, у
        // прямого — на изображение, которое разбирается один раз.
        self.memo.objects += 2 * crate::memo::ENTRY + 16 * list.len();
        let filters = (list, features);
        if let Some(id) = shared {
            self.cache.filters.insert(id, filters.clone());
        }
        Ok(filters)
    }

    fn image_xobject(&mut self, value: Value, ops: &[Object], at: At) -> Result<(), Error> {
        let value = self.alternate(&value)?.unwrap_or(value);
        let image = match self.image_info(&value)? {
            Ok(image) => image,
            Err(refusal) => {
                self.repair(format!("Do: image: {refusal}"), at.from);
                return Ok(());
            }
        };
        self.draw_image(&image, at)?;
        self.emit(b"Do", ops, at);
        Ok(())
    }

    /// Рисование изображения: пространство регистрируется только в видимом.
    fn draw_image(&mut self, image: &Image, at: At) -> Result<(), Error> {
        for note in image.notes.iter() {
            if note.repair {
                self.repair(note.text.clone(), at.from);
            } else {
                self.content(note.text.clone(), at.from);
            }
        }
        if image.skip == Skip::All {
            return Ok(());
        }
        // ISO 32000-2 §8.6.5.6: Device-пространство изображения (само, база Indexed,
        // запасное) — `/Default*` потока, где `Do` или `BI`; JPX без `/ColorSpace` — замену
        // берёт рендер у `colr` 18 (`/DefaultRGB`, замер Ш0.6) и 12 (`/DefaultCMYK`, шаг 0
        // посадки 2 S1-49), счёт расхождения с gs — сверху (бриф S1-34, Р10).
        let owned;
        let mut differs = false;
        let image = if image.masks.stencil {
            differs = self
                .frame()
                .is_some_and(|frame| frame.state.fill.gs_differs);
            image
        } else if let Some(space) = &image.space {
            let selected = self.select(space, image.shared_space, at.from)?;
            differs = selected.differs;
            if Arc::ptr_eq(&selected.space, space) {
                image
            } else {
                let mut changed = image.clone();
                changed.space = Some(selected.space);
                changed.declared_device = matches!(
                    **space,
                    ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
                )
                .then(|| (**space).clone());
                owned = changed;
                &owned
            }
        } else if image.filters.iter().any(|f| f.as_bytes() == b"JPXDecode") {
            // `colr` 18 — `/DefaultRGB`, `colr` 12 — `/DefaultCMYK` (S1-49 шаг 0 посадки 2,
            // `jpx_k_*`); `colr` 17 и 16 gs не заменяет. Какой `colr`, знает рендер: он же
            // запоминает применённый `/DefaultCMYK` для заметки.
            let (context, top) = self.top_context();
            let rgb = Arc::new(ColorSpace::DeviceRGB);
            let rgb = self.select_in(&rgb, false, at.from, context, top)?;
            let cmyk = Arc::new(ColorSpace::DeviceCMYK);
            let cmyk = self.select_in(&cmyk, false, at.from, context, top)?;
            differs = rgb.differs || cmyk.differs;
            let default_rgb = rgb.applied.map(|(_, _)| rgb.space);
            let default_cmyk = cmyk.applied.map(|(_, _)| cmyk.space);
            if default_rgb.is_none() && default_cmyk.is_none() {
                image
            } else {
                let mut changed = image.clone();
                changed.default_rgb = default_rgb;
                changed.default_cmyk = default_cmyk;
                owned = changed;
                &owned
            }
        } else {
            image
        };
        let visible = self.visible();
        let uncolored = self.frame().is_some_and(|frame| frame.mode.uncolored);
        if uncolored && !image.masks.stencil {
            self.content(
                "image in a cell of an uncoloured pattern (§8.6.8, class 2)",
                at.from,
            );
        }
        if visible && let Some(space) = &image.space {
            // Пространство, разобранное из словаря встроенного на этом `BI`, не
            // запоминается: память держала бы каждое (перепроверка ревью диффа, Н2).
            self.register_as(space, at.from, image.shared_space)?;
        }
        if image.skip == Skip::Paint {
            return Ok(());
        }
        if image.width == 0.0 || image.height == 0.0 {
            self.repair(
                "image /Width 0 or /Height 0: nothing is drawn (SG8)",
                at.from,
            );
            return Ok(());
        }
        if visible {
            if differs {
                self.default_gs_differs += 1;
            }
            self.image_features(image)?;
            // Изображение с `/SMask` или `SMaskInData` при маске состояния: у gs
            // отклонение шире §8.6 (Р8 брифа S1-20); рисуется по стандарту (шаг 5а).
            if image.masks.soft
                && self
                    .frame()
                    .is_some_and(|frame| frame.state.soft_mask.is_some())
            {
                self.memo.feature(Feature::ImageSmaskInMask);
            }
        }
        let spans: Vec<_> = self.span(at).into_iter().collect();
        let painted = self.paint(PaintKind::Image(image), &spans);
        // Трафарет узором-плиткой: ячейки после рисования (бриф S1-49, посадка 3).
        if visible
            && painted
            && image.masks.stencil
            && let Some(cell) = fill_cell(self)
            && let Some(frame) = self.frame_mut()
        {
            frame.cont = Some(Cont::Cells(vec![cell]));
        }
        Ok(())
    }

    fn image_features(&mut self, image: &Image) -> Result<(), Error> {
        self.memo.feature(if image.inline() {
            Feature::InlineImage
        } else {
            Feature::Image
        });
        if image.filters.is_empty() {
            self.memo.feature(Feature::ImageRaw);
        }
        // Признаки фильтров посчитаны при разборе изображения (`filter_features`): на
        // `Do` — не больше девяти, а не обход списка (Б1).
        for feature in image.filter_features.iter() {
            self.memo.feature(*feature);
        }
        let bits = if image.masks.stencil {
            Some(1)
        } else {
            image.bits
        };
        match bits {
            Some(1) => self.memo.feature(Feature::ImageBits1),
            Some(2) => self.memo.feature(Feature::ImageBits2),
            Some(4) => self.memo.feature(Feature::ImageBits4),
            Some(8) => self.memo.feature(Feature::ImageBits8),
            Some(16) => self.memo.feature(Feature::ImageBits16),
            _ => {}
        }
        let masks = &image.masks;
        for (flag, feature) in [
            (masks.stencil, Feature::ImageStencil),
            (masks.color_key, Feature::ImageColorKey),
            (masks.explicit, Feature::ImageExplicitMask),
            (masks.soft, Feature::ImageSoftMask),
            (image.decode, Feature::ImageDecode),
            (image.interpolate, Feature::ImageInterpolate),
        ] {
            if flag {
                self.memo.feature(feature);
            }
        }
        if masks.stencil {
            let space = self.frame().map(|frame| frame.state.fill.space.clone());
            if let Some(space) = space {
                self.space_features(&space)?;
            }
        } else if let Some(space) = &image.space {
            self.space_features(space)?;
        }
        Ok(())
    }

    // ---- marked content ----

    fn marked(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        match name {
            b"EMC" => {
                self.args(name, ops, &[], at);
                if self.marks.len() > self.gs_marks {
                    self.note(
                        "pdf.gs_limit",
                        "no gs reference: EMC deeper than 100 levels of marked content; gs writes 'error executing PDF token' (an implementation limit); by the standard",
                        at.from,
                    );
                }
                let entry = self.frame().map_or(0, |frame| frame.marks_at.0);
                let outer = self.marks.len() <= entry;
                match self.marks.pop() {
                    Some(mark) => {
                        if mark.hides {
                            self.hidden = self.hidden.saturating_sub(1);
                        }
                        if outer {
                            let level = self.frame().map_or(Level::Page, |frame| frame.level);
                            if crate::run::cached(level, crate::run::frame_d1(&self.frames)) {
                                self.repair(
                                    "EMC in a pattern cell, a d1 glyph or a soft mask group closes the level of the caller: in gs the result depends on the cache (measurement Z1 item 14; diff review of part 1, item 2)",
                                    at.from,
                                );
                            }
                            self.content(
                                "EMC closes the BMC/BDC of the calling stream (§14.6: a pair lies in one stream, class 2)",
                                at.from,
                            );
                        }
                    }
                    None => self.content("EMC without BMC (class 2)", at.from),
                }
                self.emit(name, ops, at);
                Ok(())
            }
            b"MP" => {
                self.args(name, ops, &[Arg::Name], at);
                self.emit(name, ops, at);
                Ok(())
            }
            b"DP" => {
                self.args(name, ops, &[Arg::Name, Arg::Prop], at);
                self.emit(name, ops, at);
                Ok(())
            }
            b"BMC" => {
                if self.args(name, ops, &[Arg::Name], at).is_none() {
                    return Ok(());
                }
                self.push_mark(false, at)?;
                self.emit(name, ops, at);
                Ok(())
            }
            _ => {
                let Some(args) = self.args(name, ops, &[Arg::Name, Arg::Prop], at) else {
                    return Ok(());
                };
                let tag = args
                    .first()
                    .map(name_of)
                    .unwrap_or_else(|| Name::new(Vec::new()));
                let property = args.get(1).cloned().unwrap_or(Object::Null);
                let mut hides = false;
                if tag.as_bytes() == b"OC" {
                    self.memo.feature(Feature::OptionalContent);
                    match &property {
                        Object::Dict(_) => self.content(
                            "BDC /OC with a direct property dictionary: visible (class 2)",
                            at.from,
                        ),
                        Object::Name(resource) => {
                            match self.resolve(Category::Properties, resource)? {
                                None => self.repair(
                                    format!(
                                        "BDC /OC: property /{} not found: visible",
                                        quoted(resource.as_bytes())
                                    ),
                                    at.from,
                                ),
                                Some((value, _, _))
                                    if value.stream().is_some() || value.dict().is_none() =>
                                {
                                    // gs: видно, молча (`research/29` §2.3; замер З1
                                    // `bdc_prop_*`) — правило (2).
                                    self.content(
                                        format!(
                                            "BDC /OC: property /{} is not a dictionary (§14.6.2): visible, as gs does (class 2)",
                                            quoted(resource.as_bytes())
                                        ),
                                        at.from,
                                    );
                                }
                                Some((value, place, _)) => {
                                    // Без копии значения: прямая запись может быть большой,
                                    // а `BDC` — повторяться.
                                    let reference;
                                    let raw = match value.id() {
                                        Some(id) => {
                                            reference = Object::Ref(id);
                                            &reference
                                        }
                                        None => value.object().unwrap_or(&Object::Null),
                                    };
                                    let place = OcPlace::Resource(place);
                                    let layers = &self.it.layers;
                                    let visible =
                                        self.memo.visible(layers, raw, Some(&value), place)?;
                                    hides = !visible;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.push_mark(hides, at)?;
                self.emit(name, ops, at);
                Ok(())
            }
        }
    }

    fn push_mark(&mut self, hides: bool, at: At) -> Result<(), Error> {
        if self.marks.len() >= self.it.options.limits.marks {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(at.from).stream.id());
            return Err(crate::memo::limit(
                "page BMC/BDC depth limit exceeded",
                place,
            ));
        }
        self.serial += 1;
        self.marks.push(Mark {
            hides,
            serial: self.serial,
        });
        if hides {
            self.hidden += 1;
            if self.marks.len() > self.gs_marks {
                self.gs_marks += 100;
                if self.marks.len() > self.gs_marks {
                    self.note(
                        "pdf.gs_limit",
                        "no gs reference: a hidden BDC deeper than the gs marker capacity makes gs crash (Unrecoverable error); by the standard",
                        at.from,
                    );
                }
            }
        }
        Ok(())
    }

    // ---- Type 3 ----

    fn glyph_metrics(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        if frame.level != Level::Glyph {
            self.repair(
                format!("{} outside a glyph procedure: skipped", quoted(name)),
                at.from,
            );
            return Ok(());
        }
        let kinds: &[Arg] = if name == b"d0" {
            &[Arg::Num; 2]
        } else {
            &[Arg::Num; 6]
        };
        if self.args(name, ops, kinds, at).is_none() {
            return Ok(());
        }
        if name == b"d1"
            && let Some(frame) = self.frame_mut()
        {
            frame.mode.d1 = true;
        }
        self.emit(name, ops, at);
        Ok(())
    }
}

/// Намерения табл. 70.
fn intent_known(name: &[u8]) -> bool {
    matches!(
        name,
        b"AbsoluteColorimetric" | b"RelativeColorimetric" | b"Saturation" | b"Perceptual"
    )
}

/// Ячейки паттернов после рисования, по одной; у ячейки с плитками приёмника — по
/// плитке (бриф S1-49, посадка 3, правило 1).
pub(crate) fn cells<'d>(run: &mut Run<'_, 'd>, mut cells: Vec<Cell<'d>>) -> Result<(), Error> {
    if cells.is_empty() {
        return Ok(());
    }
    let mut cell = cells.remove(0);
    let mut ready = match cell.ready.clone() {
        Some(ready) => ready,
        None => match ready_cell(run, &cell)? {
            Some(ready) => Arc::new(ready),
            None => return cells_then(run, cells, cell.then.take()),
        },
    };
    let mut index = cell.next;
    // После последней плитки ответа — новый ответ приёмника ([`crate::Sink::tiles_again`]:
    // образец ускорения не подошёл — плитки по одной; бриф S1-49, посадка 3, правило 7).
    if let Some(count) = ready.tiles
        && index >= count
    {
        match run.sink.tiles_again() {
            Some(more) if more > 0 => {
                run.tiles = run.tiles.saturating_add(more as u64);
                if run.tiles > run.it.options.limits.tiles {
                    return Err(limit(
                        "page limit on the number of pattern tiles exceeded",
                        Some(ready.id),
                    ));
                }
                let mut again = (*ready).clone();
                again.tiles = Some(more);
                ready = Arc::new(again);
                index = 0;
            }
            _ => return cells_then(run, cells, cell.then.take()),
        }
    }
    let (ctm, bbox_clip, tile, alpha) = match ready.tiles {
        Some(count) => match (index < count).then(|| run.sink.tile(index)).flatten() {
            Some(t) => (
                t.ctm,
                t.bbox_clip,
                Some(crate::events::TileAt {
                    index,
                    count,
                    offset: t.offset,
                }),
                t.alpha,
            ),
            None => (ready.ctm, false, None, None),
        },
        None => (ready.ctm, true, None, None),
    };
    // У ячейки с плитками — и после последней: ответ [`crate::Sink::tiles_again`].
    let more = ready.tiles.is_some();
    let skip = ready.tiles.is_some() && tile.is_none();
    let then = if more {
        cell.ready = Some(Arc::clone(&ready));
        cell.next = index + 1;
        cells.insert(0, cell);
        None
    } else {
        cell.then.take()
    };
    if skip {
        return cells_then(run, cells, then);
    }
    if !cells.is_empty()
        && let Some(frame) = run.frame_mut()
    {
        frame.cont = Some(Cont::Cells(cells));
    } else if let Some(then) = then
        && let Some(frame) = run.frame_mut()
    {
        frame.cont = Some(then.cont());
    }
    let mut state = ready.start.clone();
    state.ctm = ctm;
    state.base = ctm;
    if let Some((fill, stroke)) = alpha {
        state.alpha.fill = fill;
        state.alpha.stroke = stroke;
    }
    if bbox_clip {
        run.bbox_clip(&mut state, &ready.bbox, ctm);
    }
    run.enter(NewFrame {
        scope: ScopeData::Pattern {
            pattern: ready.value.clone(),
            matrix: ctm,
            tile,
        },
        level: Level::Pattern,
        content: Arc::clone(&ready.content),
        context: ready.context,
        inherited: ready.inherited,
        state,
        mode: ready.mode,
        object: Some(ready.id),
        key: ready.key.clone(),
    })?;
    run.segments()?;
    Ok(())
}

/// Остаток ячеек — продолжением кадра; ячеек нет — обводка `then` сразу, показ текста —
/// продолжением.
fn cells_then<'d>(
    run: &mut Run<'_, 'd>,
    cells: Vec<Cell<'d>>,
    then: Option<Then>,
) -> Result<(), Error> {
    if !cells.is_empty() {
        if let Some(frame) = run.frame_mut() {
            frame.cont = Some(Cont::Cells(cells));
        }
        return Ok(());
    }
    match then {
        Some(Then::Late(late)) => late_stroke(run, *late),
        Some(Then::Show(show)) => {
            if let Some(frame) = run.frame_mut() {
                frame.cont = Some(Cont::Show(show));
            }
            Ok(())
        }
        None => Ok(()),
    }
}

/// Ячейка заливки узором-плиткой после рисования текста или трафарета (бриф S1-49,
/// посадка 3, правило 1): `None` — заливка не узор-плитка.
pub(crate) fn fill_cell<'d>(run: &Run<'_, 'd>) -> Option<Cell<'d>> {
    let frame = run.frame()?;
    let color = &frame.state.fill;
    if !tiling_color(color) {
        return None;
    }
    color.pattern.clone().map(|pattern| Cell {
        pattern,
        color: color.clone(),
        stroke: false,
        ready: None,
        next: 0,
        then: None,
    })
}

/// Ячейка обводки узором-плиткой после рисования обводки `B`, `b` или текста `Tr` 1, 2,
/// 5, 6 (бриф S1-73 П2, Т3): `None` — обводка не узор-плитка.
pub(crate) fn stroke_cell<'d>(run: &Run<'_, 'd>) -> Option<Cell<'d>> {
    let frame = run.frame()?;
    let color = &frame.state.stroke;
    if !tiling_color(color) {
        return None;
    }
    color.pattern.clone().map(|pattern| Cell {
        pattern,
        color: color.clone(),
        stroke: true,
        ready: None,
        next: 0,
        then: None,
    })
}

/// Разбор ячейки на рисование: шаги, `BBox`, матрица, ресурсы, поток, плитки приёмника и
/// их счёт в пределе `tiles`. `None` — ячейка не исполняется (жалоба уже записана).
fn ready_cell<'d>(run: &mut Run<'_, 'd>, cell: &Cell<'d>) -> Result<Option<Ready<'d>>, Error> {
    let pattern = &cell.pattern;
    let value = pattern.pattern.clone();
    let at = run.frame().map_or(0, |frame| frame.current);
    let Some(id) = value.id() else {
        run.repair("pattern without an object number", at);
        return Ok(None);
    };
    let xstep = run
        .key(&value, b"XStep")?
        .and_then(|found| found.object().and_then(number));
    let ystep = run
        .key(&value, b"YStep")?
        .and_then(|found| found.object().and_then(number));
    let (xstep, ystep) = match (xstep, ystep) {
        (Some(x), Some(y)) if x != 0.0 && y != 0.0 => (x, y),
        _ => {
            run.repair(
                "pattern with /XStep or /YStep 0: the cell is not executed",
                at,
            );
            return Ok(None);
        }
    };
    // Цикл (бриф S1-73 П1, Т6): ячейка того же объекта среди кадров, лежавших при `scn`
    // этого узора, — узор поставлен в своей же ячейке, прямо или через форму, глиф, другой
    // узор. Ячейка того же объекта только выше них — вложение с другим началом (цвет-узор
    // в начале ячейки, §8.7.3.1 b): конечно, по стандарту исполняется; gs оставляет такую
    // ячейку пустой без сообщения (замер t6s), в режиме gs — цикл по номеру объекта.
    let below = run.frames.get(..pattern.depth).unwrap_or(&run.frames);
    let cycle = below.iter().any(|frame| frame.object == Some(id));
    if cycle || (run.active(id) && run.it.gs_mode) {
        run.repair("pattern loop: the cell paints with its own pattern", at);
        return Ok(None);
    }
    if run.active(id) {
        run.pattern_nested += 1;
    }
    let (bbox, bbox_beyond) = match run.numbers_key(&value, b"BBox", 4)? {
        Ok(Some(numbers)) => match rect_from(&numbers.gs) {
            Some(bbox) => (bbox, numbers.beyond),
            None => {
                run.repair("pattern /BBox is not 4 numbers", at);
                return Ok(None);
            }
        },
        _ => {
            run.repair("pattern /BBox is not 4 numbers", at);
            return Ok(None);
        }
    };
    let (matrix, matrix_gs, matrix_beyond) = match run.numbers_key(&value, b"Matrix", 6)? {
        Ok(Some(numbers)) => (
            <[f64; 6]>::try_from(numbers.exact).unwrap_or(IDENTITY),
            <[f64; 6]>::try_from(numbers.gs).unwrap_or(IDENTITY),
            numbers.beyond,
        ),
        Ok(None) => (IDENTITY, IDENTITY, false),
        Err(()) => {
            run.repair("pattern /Matrix is not 6 numbers", at);
            return Ok(None);
        }
    };
    if bbox_beyond || matrix_beyond {
        run.gs_limit_number("/BBox or /Matrix of the pattern", at);
    }
    let tiling_type = match run
        .key(&value, b"TilingType")?
        .and_then(|found| found.object().and_then(number))
    {
        Some(2.0) => 2,
        Some(3.0) => 3,
        _ => 1,
    };
    let ctm = Matrix::read(matrix, matrix_gs).then(&pattern.base);
    let (context, inherited) = run.bound_resources(Owner::Object(id), &value)?;
    let bytes = run.memo.decode(&value)?;
    let Some(frame) = run.frame() else {
        return Ok(None);
    };
    let mut mode = frame.mode;
    let render = frame.state.text.render;
    let mut start = cell_start(&pattern.start, ctm);
    if pattern.uncolored {
        mode.uncolored = true;
        if let ColorSpace::Pattern { base: Some(base) } = &*cell.color.space {
            let base: Arc<ColorSpace> = Arc::new((**base).clone());
            let color = Color {
                space: base,
                components: cell.color.components.clone(),
                pattern: None,
                set_by: cell.color.set_by,
                gs_differs: false,
            };
            start.fill = color.clone();
            start.stroke = color;
        }
        run.memo.feature(Feature::TilingUncolored);
    } else {
        run.memo.feature(Feature::TilingColored);
    }
    let transparency = cell_transparency(run, context)?;
    let key = run.key_with(Level::Pattern, id, 0, inherited.map(|_| context), &start);
    let tiles = run.sink.tiles(&crate::events::Tiling {
        pattern: &value,
        matrix: ctm,
        bbox,
        xstep,
        ystep,
        tiling_type,
        uncolored: pattern.uncolored,
        stroke: cell.stroke,
        transparency,
        then_stroke: !cell.stroke
            && match &cell.then {
                Some(Then::Late(_)) => true,
                Some(Then::Show(_)) => matches!(render, 2 | 6),
                None => false,
            },
    });
    if let Some(count) = tiles {
        run.tiles = run.tiles.saturating_add(count as u64);
        if run.tiles > run.it.options.limits.tiles {
            return Err(limit(
                "page limit on the number of pattern tiles exceeded",
                Some(id),
            ));
        }
    }
    Ok(Some(Ready {
        value,
        id,
        bbox,
        ctm,
        context,
        inherited,
        content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
        mode,
        start,
        key,
        tiles,
    }))
}

/// Начало ячейки узора-плитки (ISO 32000-2 §8.7.3.1 b, §11.6.7; бриф S1-73 П1, Т2):
/// состояние начала родительского потока `parent` целиком, кроме CTM — матрица ячейки
/// `ctm`; прозрачности — `/BM` Normal, мягкой маски нет, `ca` и `CA` 1 (`AIS` — из начала);
/// обтравки — только страница (`BBox` кладёт [`cells`]); стек `q` — пуст (свой у кадра).
fn cell_start<'d>(parent: &GState<'d>, ctm: Matrix) -> GState<'d> {
    let initial = GState::new(ctm);
    let mut state = parent.clone();
    state.ctm = ctm;
    state.base = ctm;
    state.clip = initial.clip;
    state.clip_segments = initial.clip_segments;
    state.clip_nodes = initial.clip_nodes;
    state.blend = initial.blend;
    state.soft_mask = None;
    state.alpha.fill = initial.alpha.fill;
    state.alpha.stroke = initial.alpha.stroke;
    state.saved_dash = 0;
    state.saved_bytes = 0;
    state
}

/// Прозрачность в ресурсах узора `context` (бриф S1-49, посадка 3, шаг 0, п. 4): класс B —
/// ExtGState с `ca` или `CA` < 1 или `/SMask` не `/None`, изображение со `/SMask`, форма с
/// `/Group`; класс C — только `/BM` не `/Normal` (и не `/Compatible`). Битые записи не
/// считаются; предел — ошибка.
fn cell_transparency(
    run: &mut Run<'_, '_>,
    context: usize,
) -> Result<crate::events::CellTransparency, Error> {
    use crate::events::CellTransparency;
    fn tolerant(found: Result<Option<Value>, Error>) -> Result<Option<Value>, Error> {
        match found {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => Err(error),
            Err(_) => Ok(None),
        }
    }
    fn entries(
        run: &mut Run<'_, '_>,
        context: usize,
        category: Category,
    ) -> Result<Vec<(Name, Value, Place)>, Error> {
        match run.memo.entries(context, category) {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => Err(error),
            Err(_) => Ok(Vec::new()),
        }
    }
    // `Force::opaque`: nothing of the cell's resources makes it transparent.
    if run.force.opaque {
        return Ok(CellTransparency::None);
    }
    let mut blend = false;
    for (_, value, _) in entries(run, context, Category::ExtGState)? {
        for key in [b"ca".as_slice(), b"CA"] {
            let alpha =
                tolerant(run.key(&value, key))?.and_then(|found| found.object().and_then(number));
            if alpha.is_some_and(|alpha| alpha < 1.0) {
                return Ok(CellTransparency::Alpha);
            }
        }
        if let Some(mask) = tolerant(run.key(&value, b"SMask"))?
            && mask.object().and_then(Object::as_name) != Some(b"None".as_slice())
        {
            return Ok(CellTransparency::Alpha);
        }
        if let Some(mode) = tolerant(run.key(&value, b"BM"))? {
            let first = match mode.object() {
                Some(Object::Array(items)) => items.first().and_then(Object::as_name),
                other => other.and_then(Object::as_name),
            };
            blend |= !matches!(first, Some(b"Normal" | b"Compatible"));
        }
    }
    for (_, value, _) in entries(run, context, Category::XObject)? {
        let subtype = tolerant(run.key(&value, b"Subtype"))?;
        let key: &[u8] = match subtype
            .as_ref()
            .and_then(|found| found.object().and_then(Object::as_name))
        {
            Some(b"Image") => b"SMask",
            Some(b"Form") => b"Group",
            _ => continue,
        };
        if tolerant(run.key(&value, key))?.is_some() {
            return Ok(CellTransparency::Alpha);
        }
    }
    Ok(if blend {
        CellTransparency::Blend
    } else {
        CellTransparency::None
    })
}

/// Печатная аннотация (§12.5.5): вид исполняется с матрицей `AA = Matrix × A`.
/// Печатная аннотация номер `index` в `/Annots` страницы.
pub(crate) fn annotation(
    run: &mut Run<'_, '_>,
    annotation: Annotation,
    index: usize,
) -> Result<(), Error> {
    if !annotation.printed() {
        return Ok(());
    }
    let place = annotation.id.unwrap_or_else(|| annotation.value.holder());
    let note = |run: &mut Run<'_, '_>, code: &'static str, text: &str| {
        run.memo.notes.push(ifpdf_model::Warning {
            code,
            text: text.into(),
            object: Some(place),
            offset: None,
        });
    };
    // `/OC` аннотации — по §8.11.3.3 (бриф S1-21, Р2): выключенный слой прячет
    // аннотацию, как непечатную; gs `/OC` аннотаций не читает. Счёт плашек §1.11 — без
    // изменений (`inks.rs`).
    if let Some(raw) = annotation.oc() {
        let resolved = match annotation.value.key(b"OC") {
            Some(child) => resolve(&mut run.memo, child)?,
            None => None,
        };
        let layers = &run.it.layers;
        let visible =
            run.memo
                .visible(layers, raw, resolved.as_ref(), OcPlace::Annotation(index))?;
        if !visible {
            // Раз на страницу на вид (Р10): без номера объекта, повтор сливается. Пустой
            // вид и пустой свой вид (Р3) gs тоже не рисует — расхождения нет (ревью диффа
            // части 1, п. 7; части 2, Н1).
            let drawn = match annotation.appearance() {
                Appearance::Stream(_) => true,
                Appearance::Own => !matches!(
                    own_view(run, &annotation)?,
                    OwnView::Empty | OwnView::Warn(_)
                ),
                Appearance::Empty => false,
            };
            if drawn {
                run.memo.notes.push(ifpdf_model::Warning {
                    code: "pdf.by_standard",
                    text: "annotation: by the standard a switched-off layer /OC hides the annotation (§8.11.3.3); gs: /OC of annotations is not read, the annotation is printed"
                        .into(),
                    object: None,
                    offset: None,
                });
            }
            return Ok(());
        }
    }
    // Неготовое «R11+» и починки gs (бриф S1-21, Р2, Р9).
    let pending = annotation.pending();
    for (on, feature) in [
        (pending.synth, Feature::AnnotationSynth),
        (pending.fixed_print, Feature::AnnotationFixedPrint),
        // `Force::opaque`: `/CA`, `/ca`, `/BM` of the annotation are not applied.
        (
            pending.opacity && !run.force.opaque,
            Feature::AnnotationOpacity,
        ),
        (pending.no_rotate, Feature::AnnotationNoRotate),
    ] {
        if on {
            run.memo.feature(feature);
        }
    }
    if let Some(repair) = annotation.repair() {
        note(run, "pdf.gs_repair", repair);
        run.memo.feature(Feature::GsRepair);
    }
    let appearance = match annotation.appearance() {
        Appearance::Stream(stream) => stream.clone(),
        Appearance::Empty => return Ok(()),
        // Свой рисунок gs уже отмечен признаком `annotation_synth`.
        Appearance::Own if pending.synth => return Ok(()),
        // Свой вид gs не повторяется (Р3): готов только пустой по данным.
        Appearance::Own => {
            match own_view(run, &annotation)? {
                OwnView::Empty => {}
                OwnView::Warn(text) => note(run, "pdf.content", text),
                OwnView::Repair(text) => {
                    note(run, "pdf.gs_repair", text);
                    run.memo.feature(Feature::GsRepair);
                }
                OwnView::Synth => run.memo.feature(Feature::AnnotationSynth),
            }
            return Ok(());
        }
    };
    let Some(id) = appearance.id() else {
        note(
            run,
            "pdf.content",
            "annotation appearance without an object number is not executed",
        );
        return Ok(());
    };
    // `/OC` потока вида — как у формы (`research/29` §2.3, замер А38b): выключенный —
    // аннотация не рисуется; не словарь — починка gs, как у `Do` (З1 `do_oc_*`).
    // Без копии `/OC`: прямой OCMD может быть большим, а аннотаций — много.
    let holder = appearance.clone();
    if let Some(raw) = holder.dict().and_then(|dict| dict.get(b"OC")) {
        run.memo.feature(Feature::XObjectOc);
        let resolved = match appearance.key(b"OC") {
            Some(child) => resolve(&mut run.memo, child)?,
            None => None,
        };
        let not_dict = resolved
            .as_ref()
            .is_some_and(|found| found.stream().is_some() || found.dict().is_none());
        if not_dict {
            note(
                run,
                "pdf.gs_repair",
                "/OC of the annotation appearance is not a dictionary: gs draws with a message",
            );
            run.memo.feature(Feature::GsRepair);
        } else {
            let layers = &run.it.layers;
            let visible = run.memo.visible(
                layers,
                raw,
                resolved.as_ref(),
                OcPlace::Object(appearance.holder()),
            )?;
            if !visible {
                return Ok(());
            }
        }
    }
    // Р4, `research/29` §1.5. `/Rect`: нет — [0 0 1 1] (модель уже предупредила).
    let (rect, rect_gs, rect_beyond) = match run.numbers_key(&annotation.value, b"Rect", 4)? {
        Ok(Some(numbers)) => match (
            rect_from(&numbers.exact),
            rect_from(&f32s(&numbers.gs, numbers.beyond)),
        ) {
            (Some(rect), Some(gs)) => (rect, gs, numbers.beyond),
            _ => (UNIT, UNIT, false),
        },
        Ok(None) => (UNIT, UNIT, false),
        Err(()) => {
            // Модель такой `/Rect` не пропускает; на случай иного пути — как gs.
            note(
                run,
                "pdf.gs_repair",
                "annotation /Rect is not 4 numbers: gs gives an error, the annotation is not drawn",
            );
            run.memo.feature(Feature::GsRepair);
            return Ok(());
        }
    };
    // Вид: `/BBox` и `/Matrix`. Нет `/BBox` — сообщение gs и вид без масштаба с
    // отсечением [0 0 1 1] (замер А5b, З2 `no_bbox`).
    let (bbox, bbox_gs, matrix, matrix_gs, view_beyond, has_bbox) = match run
        .form_info(&appearance)?
    {
        Ok(info) => (
            info.bbox,
            info.bbox_gs,
            info.matrix,
            info.matrix_gs,
            info.beyond,
            true,
        ),
        Err(refusal) => {
            let missing = run.key(&appearance, b"BBox")?.is_none();
            let matrix = if missing {
                match run.numbers_key(&appearance, b"Matrix", 6)? {
                    Ok(Some(numbers)) => match (
                        <[f64; 6]>::try_from(numbers.exact),
                        <[f64; 6]>::try_from(numbers.gs),
                    ) {
                        (Ok(exact), Ok(gs)) => Some((exact, gs, numbers.beyond)),
                        _ => None,
                    },
                    Ok(None) => Some((IDENTITY, IDENTITY, false)),
                    Err(()) => None,
                }
            } else {
                None
            };
            let Some((exact, gs, matrix_beyond)) = matrix else {
                note(
                    run,
                    "pdf.gs_repair",
                    &format!("annotation appearance: {refusal}: gs gives an error, not drawn"),
                );
                run.memo.feature(Feature::GsRepair);
                return Ok(());
            };
            note(
                run,
                "pdf.gs_repair",
                "annotation appearance has no /BBox: gs reports that the form has no required /BBox and draws the appearance without scaling, clipped to [0 0 1 1]",
            );
            run.memo.feature(Feature::GsRepair);
            (UNIT, UNIT, exact, gs, matrix_beyond, false)
        }
    };
    // B′ — рамка углов `BBox` после `/Matrix`: точная и по числам gs во float32.
    let framed = |bbox: &Rect, m: &[f64; 6]| {
        let corners = [
            (bbox.left, bbox.bottom),
            (bbox.right, bbox.bottom),
            (bbox.left, bbox.top),
            (bbox.right, bbox.top),
        ]
        .map(|(x, y)| apply(m, x, y));
        let xs = corners.map(|p| p.0);
        let ys = corners.map(|p| p.1);
        Rect {
            left: xs.iter().copied().fold(f64::INFINITY, f64::min),
            bottom: ys.iter().copied().fold(f64::INFINITY, f64::min),
            right: xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            top: ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        }
    };
    let matrix_f32 = <[f64; 6]>::try_from(f32s(&matrix_gs, view_beyond)).unwrap_or(IDENTITY);
    let bbox_f32 = rect_from(&f32s(
        &[bbox_gs.left, bbox_gs.bottom, bbox_gs.right, bbox_gs.top],
        view_beyond,
    ))
    .unwrap_or(UNIT);
    let (b_exact, b_gs) = (framed(&bbox, &matrix), framed(&bbox_f32, &matrix_f32));
    let flat = |r: &Rect| {
        let (w, h) = (r.right - r.left, r.top - r.bottom);
        w == 0.0 || h == 0.0 || !w.is_finite() || !h.is_finite()
    };
    if has_bbox && (flat(&b_exact) || flat(&b_gs)) {
        note(
            run,
            "pdf.content",
            "annotation appearance with a BBox of zero width or height after /Matrix is not drawn (class A)",
        );
        return Ok(());
    }
    // `/Rect` нулевой ширины или высоты — сообщение gs, вид только переносом (А4).
    let zero = rect_gs.right == rect_gs.left || rect_gs.top == rect_gs.bottom;
    if has_bbox && zero {
        note(
            run,
            "pdf.gs_repair",
            "annotation /Rect of zero width or height: gs writes 'Annotation has a scale factor of zero and was ignored' and draws the appearance without scaling",
        );
        run.memo.feature(Feature::GsRepair);
    }
    if rect_beyond || view_beyond {
        note(
            run,
            "pdf.gs_limit",
            "no gs reference: a number of the annotation appearance /Rect, /BBox or /Matrix is beyond the Ghostscript read limit; the value is taken by the standard",
        );
    }
    // A = T(R₀) · S(sx, sy) · T(−B′₀) от начальной матрицы страницы: точная — от
    // единичной, цепочка gs — сдвиги по `research/21` §1.3 и правило масштаба
    // (`matrix::translate32`, `matrix::scale32`).
    let start = Matrix::start(run.it.options.device);
    let mut gs = translate32(start.gs, rect_gs.left, rect_gs.bottom);
    let mut exact = [1.0, 0.0, 0.0, 1.0, rect.left, rect.bottom];
    if has_bbox && !zero {
        let sx = (rect_gs.right - rect_gs.left) / (b_gs.right - b_gs.left);
        let sy = (rect_gs.top - rect_gs.bottom) / (b_gs.top - b_gs.bottom);
        gs = scale32(gs, sx, sy);
        gs = translate32(gs, -b_gs.left, -b_gs.bottom);
        let ex = (rect.right - rect.left) / (b_exact.right - b_exact.left);
        let ey = (rect.top - rect.bottom) / (b_exact.top - b_exact.bottom);
        exact = [
            ex,
            0.0,
            0.0,
            ey,
            rect.left - b_exact.left * ex,
            rect.bottom - b_exact.bottom * ey,
        ];
    }
    let placed = Matrix { exact, gs };
    // Вид исполняется как форма: `/Matrix` по правилу `cm`, отсечение `BBox`, группа
    // (`research/29` §1.5 п. 5); состояние — начальное состояние страницы (§1.1).
    let ctm = Matrix::read(matrix, matrix_gs).then(&placed);
    let (context, inherited) = match run.memo.resources_of(Owner::Object(id), &appearance)? {
        Some(context) => (context, None),
        None => (run.page_context, Some(true)),
    };
    let mut group = run.form_group(id, &appearance)?;
    if let Some(group) = &mut group {
        run.group_select(group, false, 0)?;
    }
    if let Some(group) = &group {
        if group.transparency {
            run.group_features(group, false);
            if run.visible() {
                run.memo.feature(Feature::FormGroup);
            }
        } else if run.visible() {
            run.memo.feature(Feature::GroupSubtype);
        }
    }
    let bytes = run.memo.decode(&appearance)?;
    let mode = run.frame().map(|frame| frame.mode).unwrap_or_default();
    let mut state = GState::new(ctm);
    run.bbox_clip(&mut state, &bbox_gs, ctm);
    let caller = Box::new(Caller {
        alpha: state.alpha,
        blend: state.blend.clone(),
        soft_mask: state.soft_mask.clone(),
        overprint: state.overprint,
    });
    if run.visible() {
        run.memo.feature(Feature::Annotation);
    }
    // Область аннотации без своего содержимого, в ней — вид как форма: так у gs вид
    // исполняется формой внутри `q … Q` аннотации, и группа вида — группа формы S1-20.
    let entered = run.enter(NewFrame {
        scope: ScopeData::Annotation {
            annotation: Box::new(annotation),
            matrix: placed,
            _page: std::marker::PhantomData,
        },
        level: Level::Annotation,
        content: Arc::new(Content::single(Arc::from(&b""[..]), StreamRef::Object(id))),
        context,
        inherited,
        state: GState::new(placed),
        mode,
        object: Some(id),
        key: None,
    })?;
    if !entered {
        return Ok(());
    }
    run.enter(NewFrame {
        scope: ScopeData::Form {
            form: appearance,
            matrix: ctm,
            bbox,
            group,
            caller,
        },
        level: Level::Annotation,
        content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
        context,
        inherited,
        state,
        mode,
        object: Some(id),
        key: None,
    })?;
    run.segments()?;
    Ok(())
}

/// [0 0 1 1]: `/Rect` и отсечение вида без `/BBox` у gs (`research/29` §1.5).
const UNIT: Rect = Rect {
    left: 0.0,
    bottom: 0.0,
    right: 1.0,
    top: 1.0,
};

/// Числа во float32 и обратно в double (`research/29` §1.5: числа `/Rect`, `/BBox`,
/// `/Matrix` аннотации). `beyond` — среди чисел было за пределом чтения gs: тогда
/// значения по стандарту, без float32 (как обещает `pdf.gs_limit`).
fn f32s(values: &[f64], beyond: bool) -> Vec<f64> {
    values
        .iter()
        .map(|&value| {
            if beyond {
                value
            } else {
                f64::from(value as f32)
            }
        })
        .collect()
}

/// Свой вид gs печатной аннотации без `/AP` (бриф S1-21, Р3; З3).
enum OwnView {
    /// Пуст по данным, gs молчит: страница готова.
    Empty,
    /// Пуст и по стандарту, и у gs, но gs пишет сообщение: не рисуется, `pdf.content`
    /// с текстом (класс «вне структуры», DECISIONS 2026-11-27; ревью диффа части 2, п. 6).
    Warn(&'static str),
    /// gs пишет сообщение — починка.
    Repair(&'static str),
    /// Свой вид gs — «R11+».
    Synth,
}

/// Сообщение gs у `Widget` без `/AP` со своим `/FT` `/Tx` или `/Ch`, `/Parent` и
/// найденным `/DA` (З3).
const CIRCULAR: &str = "Widget without /AP with its own /FT /Tx or /Ch, /Parent and /DA: gs writes 'circular reference to indirect object' (Z3)";

/// Ветви «пусто» — только нужные корпусу (З3): `Link` с толщиной рамки ≤ 0 и `Widget`
/// со своим `/FT /Tx`, `/MK` без `/BG` и `/BC`, без `/V`, со шрифтом `/DA`, найденным,
/// как у gs. С `/Parent` и найденным `/DA` gs пишет `circular reference to indirect
/// object`: такой вид пуст с предупреждением, если `/V` нет и по цепочке `/Parent`.
fn own_view(run: &mut Run<'_, '_>, annotation: &Annotation) -> Result<OwnView, Error> {
    match annotation.subtype.as_bytes() {
        b"Link" => Ok(match border_width(run, &annotation.value)? {
            Some(width) if width <= 0.0 => OwnView::Empty,
            _ => OwnView::Synth,
        }),
        b"Widget" => widget_view(run, annotation),
        _ => Ok(OwnView::Synth),
    }
}

/// Толщина рамки `Link` (`research/29` §1.6.2): при словаре `/BS` — `/BS /W` (нет —
/// 1), иначе третий элемент `/Border` (нет `/Border` — 1). `None` — не число или
/// `/Border` короче трёх.
fn border_width(run: &mut Run<'_, '_>, value: &Value) -> Result<Option<f64>, Error> {
    if let Some(style) = value.key(b"BS")
        && let Some(style) = resolve(&mut run.memo, style)?
        && style.stream().is_none()
        && style.dict().is_some()
    {
        return Ok(match style.key(b"W") {
            Some(width) => {
                resolve(&mut run.memo, width)?.and_then(|width| width.object().and_then(number))
            }
            None => Some(1.0),
        });
    }
    let Some(border) = value.key(b"Border") else {
        return Ok(Some(1.0));
    };
    let Some(border) = resolve(&mut run.memo, border)? else {
        return Ok(None);
    };
    match border.object() {
        Some(Object::Array(items)) if items.len() >= 3 => match border.item(2) {
            Some(width) => Ok(
                resolve(&mut run.memo, width)?.and_then(|width| width.object().and_then(number))
            ),
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

/// `Widget` без `/AP` (`research/29` §1.6.16; З3).
fn widget_view(run: &mut Run<'_, '_>, annotation: &Annotation) -> Result<OwnView, Error> {
    let value = &annotation.value;
    // `/FT` по `/Parent` здесь не ищется.
    let ft = match value.key(b"FT") {
        Some(ft) => resolve(&mut run.memo, ft)?,
        None => None,
    };
    let ft = ft
        .as_ref()
        .and_then(|ft| ft.object())
        .and_then(Object::as_name);
    // Бриф S1-34, Р5 (`research/29` §1.6.16; замер Ш0.4): свой `/FT /Sig` или `/Btn` без
    // цветов `/MK` gs не рисует, молча (с `/Parent` и `/V` тоже): рамки `/MK` нет, а текста
    // у кнопки и подписи нет. Цвета `/MK` — рамка, свой вид «R11+».
    if matches!(ft, Some(b"Sig" | b"Btn")) {
        return Ok(if plain_mk(run, value)? {
            OwnView::Empty
        } else {
            OwnView::Synth
        });
    }
    if !matches!(ft, Some(b"Tx" | b"Ch")) {
        return Ok(OwnView::Synth);
    }
    let text_field = ft == Some(b"Tx");
    let parent = present(run, value, b"Parent")?;
    let da = field_da(run, value)?;
    let own_v = present(run, value, b"V")?;
    if parent {
        let Some(da) = da else {
            return Ok(OwnView::Synth);
        };
        // Ревью диффа части 2, п. 6: `/V` только по цепочке — по стандарту значение поля
        // (табл. 220), gs его не рисует (З3 `w_parent_v_parent`) — свой вид, «R11+».
        if text_field && !own_v && parent_v(run, value)? {
            return Ok(OwnView::Synth);
        }
        // Пусто и по стандарту (§12.7.3.3: пустое значение, `/MK` без цветов), и у gs;
        // `/Ch`, `/V` у виджета, цвета `/MK`, шрифт не найден — починка («Илья»).
        let empty = text_field
            && !own_v
            && plain_mk(run, value)?
            && match da_font(&da) {
                Some(font) => widget_font(run, value, &font)?,
                None => false,
            };
        return Ok(if empty {
            OwnView::Warn(
                "Widget without /AP with its own /FT /Tx, /Parent and /DA, without /V and /MK colours: gs writes 'circular reference to indirect object' and does not draw the appearance; by the standard the appearance is empty (§12.7.3.3), not drawn (Z3)",
            )
        } else {
            OwnView::Repair(CIRCULAR)
        });
    }
    if !text_field || own_v || !plain_mk(run, value)? {
        return Ok(OwnView::Synth);
    }
    let Some(da) = da else {
        return Ok(OwnView::Synth);
    };
    let Some(font) = da_font(&da) else {
        return Ok(OwnView::Synth);
    };
    Ok(if widget_font(run, value, &font)? {
        OwnView::Empty
    } else {
        OwnView::Repair(
            "Widget without /AP: font of /DA not found, gs reports that it did not find the resource by name (Z3)",
        )
    })
}

/// `/MK` нет или словарь без `/BG` и `/BC`: рамки `/MK` у gs нет (§1.6.16).
fn plain_mk(run: &mut Run<'_, '_>, value: &Value) -> Result<bool, Error> {
    let Some(mk) = value.key(b"MK") else {
        return Ok(true);
    };
    let Some(mk) = resolve(&mut run.memo, mk)? else {
        return Ok(false);
    };
    if mk.stream().is_some() || mk.dict().is_none() {
        return Ok(false);
    }
    Ok(!present(run, &mk, b"BG")? && !present(run, &mk, b"BC")?)
}

/// Предки поля по `/Parent`: словари, без повторов, не глубже предела вложенности.
fn parents(run: &mut Run<'_, '_>, value: &Value) -> Result<Vec<Value>, Error> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<ObjId> = value.id().into_iter().collect();
    let depth = run.it.options.limits.depth;
    let mut node = value.clone();
    while out.len() < depth {
        let next = match node.key(b"Parent") {
            Some(parent) => resolve(&mut run.memo, parent)?
                .filter(|parent| parent.stream().is_none() && parent.dict().is_some()),
            None => None,
        };
        let Some(next) = next else {
            break;
        };
        if let Some(id) = next.id()
            && !seen.insert(id)
        {
            break;
        }
        out.push(next.clone());
        node = next;
    }
    Ok(out)
}

/// `/V` у кого-то из предков поля (табл. 220: значение наследуется).
fn parent_v(run: &mut Run<'_, '_>, value: &Value) -> Result<bool, Error> {
    for parent in parents(run, value)? {
        if present(run, &parent, b"V")? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Ключ есть и не `null` (ссылка — через память прогона).
fn present(run: &mut Run<'_, '_>, value: &Value, key: &[u8]) -> Result<bool, Error> {
    Ok(match value.key(key) {
        Some(child) => resolve(&mut run.memo, child)?
            .is_some_and(|found| !matches!(found.object(), Some(Object::Null))),
        None => false,
    })
}

/// `/DA` поля: у себя, по цепочке `/Parent`, затем в `/AcroForm` (`research/29`
/// §1.6.16). Строка; не строка — как нет.
fn field_da(run: &mut Run<'_, '_>, value: &Value) -> Result<Option<Vec<u8>>, Error> {
    let mut node = Some(value.clone());
    let mut seen = BTreeSet::new();
    let depth = run.it.options.limits.depth;
    while let Some(current) = node.take() {
        if let Some(id) = current.id()
            && !seen.insert(id)
        {
            break;
        }
        if seen.len() > depth {
            break;
        }
        if let Some(da) = current.key(b"DA")
            && let Some(da) = resolve(&mut run.memo, da)?
            && let Some(Object::Str(bytes)) = da.object()
        {
            return Ok(Some(bytes.clone()));
        }
        node = match current.key(b"Parent") {
            Some(parent) => resolve(&mut run.memo, parent)?
                .filter(|parent| parent.stream().is_none() && parent.dict().is_some()),
            None => None,
        };
    }
    let doc = run.it.doc;
    let mut keep = None;
    let Some(form) = dict_of(run, doc.catalog().get(b"AcroForm"), &mut keep)? else {
        return Ok(None);
    };
    Ok(match form.get(b"DA") {
        Some(Object::Str(bytes)) => Some(bytes.clone()),
        Some(Object::Ref(id)) => match run.memo.fetch(*id)?.as_ref().and_then(Value::object) {
            Some(Object::Str(bytes)) => Some(bytes.clone()),
            _ => None,
        },
        _ => None,
    })
}

/// Словарь значения `object`: прямой — он сам, ссылка — через память прогона (значение
/// держит `keep`).
fn dict_of<'a>(
    run: &mut Run<'_, '_>,
    object: Option<&'a Object>,
    keep: &'a mut Option<Value>,
) -> Result<Option<&'a ifpdf_model::Dict>, Error> {
    match object {
        Some(Object::Ref(id)) => {
            *keep = run.memo.fetch(*id)?;
            let keep: &'a Option<Value> = keep;
            Ok(keep.as_ref().and_then(Value::dict))
        }
        Some(other) => Ok(other.as_dict()),
        None => Ok(None),
    }
}

/// Имя шрифта `/DA`: строка делится только по пробелам, шрифт — лексема за две до
/// первой `Tf`, если она имя (`research/29` §1.6.16).
fn da_font(da: &[u8]) -> Option<Vec<u8>> {
    let tokens: Vec<&[u8]> = da.split(|&b| b == b' ').filter(|t| !t.is_empty()).collect();
    let at = tokens.iter().position(|t| *t == b"Tf")?;
    let name = tokens.get(at.checked_sub(2)?)?;
    name.strip_prefix(b"/").map(<[u8]>::to_vec)
}

/// Найден ли шрифт `/DA` у gs (`research/29` §1.6.16): у поля и дальше по цепочке
/// `/Parent` — `/Resources`, затем `/DR` хозяина (сам узел, а если у него нет `/DR` и
/// `/Parent`, — `/AcroForm`); затем ресурсы страницы. Ссылка на отсутствующий объект —
/// не найден (ревью диффа части 2, Н2).
fn widget_font(run: &mut Run<'_, '_>, value: &Value, font: &[u8]) -> Result<bool, Error> {
    let doc = run.it.doc;
    let mut nodes = vec![value.clone()];
    nodes.extend(parents(run, value)?);
    for node in &nodes {
        let own = node
            .dict()
            .is_some_and(|dict| dict.get(b"DR").is_some() || dict.get(b"Parent").is_some());
        let mut keep = None;
        let host = if own {
            node.dict()
        } else {
            dict_of(run, doc.catalog().get(b"AcroForm"), &mut keep)?
        };
        let Some(host) = host else {
            continue;
        };
        for key in [b"Resources".as_slice(), b"DR"] {
            let mut keep_resources = None;
            let Some(resources) = dict_of(run, host.get(key), &mut keep_resources)? else {
                continue;
            };
            let mut keep_fonts = None;
            let Some(fonts) = dict_of(run, resources.get(b"Font"), &mut keep_fonts)? else {
                continue;
            };
            let found = match fonts.get(font) {
                Some(Object::Ref(id)) => run
                    .memo
                    .fetch(*id)?
                    .is_some_and(|found| !matches!(found.object(), Some(Object::Null))),
                Some(found) => !matches!(found, Object::Null),
                None => false,
            };
            if found {
                return Ok(true);
            }
        }
    }
    let context = run.page_context;
    Ok(run.resolve_in(context, 0, Category::Font, font)?.is_some())
}

/// Ключ встроенного изображения: сокращение и полное имя (табл. 93).
fn inline_get<'o>(dict: &'o ifpdf_model::Dict, short: &[u8], long: &[u8]) -> Option<&'o Object> {
    dict.get(short).or_else(|| dict.get(long))
}

/// Встроенное изображение `BI … ID … EI` (§8.9.7).
pub(crate) fn inline_image(
    run: &mut Run<'_, '_>,
    content: &Arc<Content>,
    bi: usize,
) -> Result<(), Error> {
    let limits = run.it.options.limits;
    run.memo.spent.operators += 1;
    if run.memo.spent.operators > limits.operators {
        let place = content.pos(bi).stream.id();
        return Err(crate::memo::limit(
            "page operator limit exceeded",
            Some(place),
        ));
    }
    let bytes: &[u8] = &content.bytes;
    let Some(frame) = run.frame_mut() else {
        return Ok(());
    };
    let leftover = !frame.operands.is_empty();
    frame.clear_operands();
    frame.poisoned = false;
    let dict_start = frame.pos;
    let in_path = frame.path.open();
    let in_text = frame.text.is_some();
    if leftover {
        run.content("extra operands before BI (class 2)", bi);
    }
    // Словарь до `ID`.
    let mut lexer = Lexer::new(bytes, dict_start);
    let id_token = loop {
        match lexer.next() {
            Ok(Some(token)) if token.is_word(bytes, b"ID") => break Some(token),
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => break None,
        }
    };
    let Some(id_token) = id_token else {
        if let Some(frame) = run.frame_mut() {
            frame.pos = bytes.len();
        }
        run.repair("inline image without ID", bi);
        return Ok(());
    };
    let region = bytes
        .get(dict_start..id_token.span.start)
        .unwrap_or_default();
    let mut synthetic = Vec::with_capacity(region.len() + 4);
    synthetic.extend_from_slice(b"<<");
    synthetic.extend_from_slice(region);
    synthetic.extend_from_slice(b">>");
    let mut dict_lexer = Lexer::new(&synthetic, 0);
    let parsed = match dict_lexer.next() {
        Ok(Some(token)) if token.kind == TokenKind::DictOpen => {
            match ifpdf_cos::operand(&mut dict_lexer, token, &limits.operands) {
                Ok((object, warnings)) if dict_lexer.position() == synthetic.len() => {
                    for warning in warnings {
                        let at = warning.offset.unwrap_or(2) + dict_start - 2;
                        run.note(warning.code, warning.text, at);
                    }
                    Some(object)
                }
                Ok(_) => None,
                Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => {
                    let pos = content.pos(bi);
                    return Err(Error {
                        object: Some(pos.stream.id()),
                        offset: Some(pos.offset as usize),
                        ..error
                    });
                }
                Err(_) => None,
            }
        }
        _ => None,
    };
    let id_end = id_token.span.end;
    let data_start = if bytes.get(id_end).copied().is_some_and(whitespace) {
        id_end + 1
    } else {
        id_end
    };
    let Some(Object::Dict(dict)) = parsed else {
        let end = match inline_end(bytes, data_start, None) {
            InlineEnd::Found { next, .. } | InlineEnd::Mismatch { next, .. } => next,
            InlineEnd::Missing => bytes.len(),
        };
        if let Some(frame) = run.frame_mut() {
            frame.pos = end;
        }
        run.repair("inline image dictionary not parsed", bi);
        return Ok(());
    };
    let filtered = inline_get(&dict, b"F", b"Filter").is_some_and(|f| !matches!(f, Object::Null));
    let filters = match inline_get(&dict, b"F", b"Filter") {
        Some(Object::Name(name)) => vec![name.clone()],
        Some(Object::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Object::Name(name) => Some(name.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let jpx = filters
        .last()
        .is_some_and(|name| name.as_bytes() == b"JPXDecode");
    let image_mask = matches!(
        inline_get(&dict, b"IM", b"ImageMask"),
        Some(Object::Bool(true))
    );
    let width = inline_get(&dict, b"W", b"Width");
    let height = inline_get(&dict, b"H", b"Height");
    let bits = inline_get(&dict, b"BPC", b"BitsPerComponent");
    let mask = inline_get(&dict, b"Mask", b"Mask");
    // E8, E9 — как у XObject.
    let both = image_mask && inline_get(&dict, b"CS", b"ColorSpace").is_some();
    let bpc_one = bits.is_none_or(|found| number(found) == Some(1.0));
    let stencil = image_mask && (!both || (bpc_one && mask.is_none()));
    // Пространство: имя семейства, ресурс /ColorSpace или массив. Ресурс — общий `Arc`
    // памяти по месту, его регистрацию можно запомнить; семейство и массив
    // разбираются на каждый `BI` (перепроверка ревью диффа, Н2; ревью безопасности).
    let mut refusal: Option<String> = None;
    let mut shared_space = false;
    let mut space: Option<Arc<ColorSpace>> = match inline_get(&dict, b"CS", b"ColorSpace") {
        Some(_) if stencil => None,
        Some(Object::Name(name)) => match name.as_bytes() {
            b"I" | b"Indexed" => {
                refusal = Some("/CS /I without a base".into());
                None
            }
            other => match device(other, true) {
                Some(space) => Some(Arc::new(space)),
                None => match run.space_named_pub(name)? {
                    Ok(space) => {
                        shared_space = true;
                        Some(space)
                    }
                    Err(text) => {
                        refusal = Some(text);
                        None
                    }
                },
            },
        },
        Some(other) => match parse(&mut run.memo, Node::Inline(other.clone()), 0)? {
            Ok(space) => Some(Arc::new(space)),
            Err(text) => {
                refusal = Some(text);
                None
            }
        },
        None => None,
    };
    let mut extra = Vec::new();
    if both {
        extra.push(DictNote {
            repair: true,
            text: "ImageMask together with /ColorSpace (E8, E9)".into(),
        });
    }
    if !stencil && space.is_none() && refusal.is_none() && !jpx {
        // E12: встроенное без `/ColorSpace` gs рисует как DeviceRGB.
        space = device(b"DeviceRGB", false).map(Arc::new);
        extra.push(DictNote {
            repair: true,
            text: "inline image without /ColorSpace: DeviceRGB (E12)".into(),
        });
    }
    let components = if stencil {
        Some(1usize)
    } else {
        space.as_ref().map(|space| space.components())
    };
    let items = |object: &Object| -> Vec<Option<f64>> {
        match object {
            Object::Array(items) => items.iter().map(number).collect(),
            _ => vec![None],
        }
    };
    let keys = DictKeys {
        width,
        height,
        bits,
        decode: inline_get(&dict, b"D", b"Decode").map(items),
        key: mask.filter(|m| matches!(m, Object::Array(_))).map(items),
        intent: inline_get(&dict, b"Intent", b"Intent"),
        interpolate: inline_get(&dict, b"I", b"Interpolate"),
        abbreviated: Vec::new(),
    };
    let mut checked = check_dict(
        &keys,
        &Shape {
            stencil,
            components,
            jpx,
        },
    );
    checked.notes.extend(extra);
    let width = width.and_then(number).map(|_| checked.width);
    let height = height.and_then(number).map(|_| checked.height);
    let bpc = if stencil {
        Some(1.0)
    } else {
        checked.bits.map(|b| b as f64)
    };
    let components = components.map(|c| c as u128);
    let expected = match (filtered, width, height, bpc, components) {
        (false, Some(w), Some(h), Some(b), Some(c))
            if w >= 0.0 && h >= 0.0 && b > 0.0 && w < 1e15 && h < 1e15 =>
        {
            let row = (w as u128 * c * b as u128).div_ceil(8);
            Some(row * h as u128)
        }
        _ => None,
    };
    let end = inline_end(bytes, data_start, expected);
    let (data_end, next) = match end {
        InlineEnd::Found { data_end, next } => (data_end, next),
        InlineEnd::Mismatch { next, .. } => {
            if let Some(frame) = run.frame_mut() {
                frame.pos = next;
            }
            if content.crosses(bi, next) {
                run.repair(
                    "inline image is cut by a boundary of the /Contents parts",
                    bi,
                );
            } else {
                run.repair(
                    "length of the data of an inline image without a filter is not W·H",
                    bi,
                );
            }
            return Ok(());
        }
        InlineEnd::Missing => {
            run.content(
                "inline image without EI at the end of the stream (class 2)",
                bi,
            );
            let data_end = bytes.len();
            (data_end, bytes.len())
        }
    };
    if let Some(frame) = run.frame_mut() {
        frame.pos = next;
    }
    if content.crosses(bi, next) {
        run.repair(
            "inline image is cut by a boundary of the /Contents parts",
            bi,
        );
        return Ok(());
    }
    if let Some(text) = refusal {
        run.repair(format!("BI: {text}"), bi);
        return Ok(());
    }
    if in_path {
        run.repair("BI inside path construction: skipped", bi);
        return Ok(());
    }
    if in_text {
        run.repair("BI inside a text object: executed", bi);
    }
    let at = At { from: bi, to: next };
    let filters: Arc<[Name]> = filters.into();
    let filter_features = filter_features(&filters);
    let image = Image {
        dict: Src::Inline(Object::Dict(dict.clone())),
        space,
        width: width.unwrap_or(0.0),
        height: height.unwrap_or(0.0),
        bits: checked.bits,
        masks: Masks {
            stencil,
            color_key: matches!(mask, Some(Object::Array(_))),
            explicit: false,
            soft: false,
        },
        filters,
        filter_features,
        decode: inline_get(&dict, b"D", b"Decode").is_some(),
        interpolate: matches!(
            inline_get(&dict, b"I", b"Interpolate"),
            Some(Object::Bool(true))
        ),
        data: Some(content.span(data_start, data_end)),
        shared_space,
        inline_bytes: Some((content.bytes.clone(), data_start..data_end)),
        notes: checked.notes.into(),
        skip: checked.skip,
        default_rgb: None,
        default_cmyk: None,
        declared_device: None,
    };
    if !run.visible() {
        run.content("inline image in hidden content (class A): not drawn", bi);
        let spans: Vec<_> = run.span(at).into_iter().collect();
        run.paint(PaintKind::Image(&image), &spans);
    } else {
        run.draw_image(&image, at)?;
    }
    run.emit(b"BI", &[Object::Dict(dict)], at);
    Ok(())
}

impl Run<'_, '_> {
    /// Пространство ресурса по имени (для встроенного изображения).
    pub(crate) fn space_named_pub(
        &mut self,
        name: &Name,
    ) -> Result<Result<Arc<ColorSpace>, Refusal>, Error> {
        self.space_named(name)
    }
}

/// Фильтры изображения и признаки переписи по ним.
type Filters = (Arc<[Name]>, Arc<[Feature]>);

/// Признаки переписи по фильтрам изображения: без повторов, в порядке первого
/// появления; их не больше девяти.
fn filter_features(filters: &[Name]) -> Arc<[Feature]> {
    let mut out: Vec<Feature> = Vec::new();
    for filter in filters {
        let feature = match filter.as_bytes() {
            b"FlateDecode" | b"Fl" => Feature::ImageFlate,
            b"LZWDecode" | b"LZW" => Feature::ImageLzw,
            b"DCTDecode" | b"DCT" => Feature::ImageDct,
            b"JPXDecode" => Feature::ImageJpx,
            b"JBIG2Decode" => Feature::ImageJbig2,
            b"CCITTFaxDecode" | b"CCF" => Feature::ImageCcitt,
            b"RunLengthDecode" | b"RL" => Feature::ImageRunLength,
            b"ASCIIHexDecode" | b"AHx" | b"ASCII85Decode" | b"A85" => Feature::ImageAscii,
            _ => continue,
        };
        if !out.contains(&feature) {
            out.push(feature);
        }
    }
    out.into()
}

/// CalRGB или CalGray в пространстве, которое рендер готовит: само пространство и запасное
/// Separation и DeviceN (бриф S1-29, Р5). Базу Indexed и узора `space_features` обходит
/// сам.
fn cal_inside(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) => true,
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            cal_inside(alternate)
        }
        _ => false,
    }
}
