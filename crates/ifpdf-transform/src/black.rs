//! Чёрный текст и вектор (бриф S1-54, Ч2; Т7–Т12): `BlackPaint` — шаг `run` перед
//! переводом цвета. Класс — по событиям интерпретатора (Т7, замер §1), значение — Lab
//! цвета через профиль источника связью Relative с BPC (Т8), запись — по наложению и
//! `/Default*` области (Т9), правка — вставками перед рисованием и возвратом прежнего
//! цвета перед следующим оператором, которому он нужен (Т10). Поток не пересобирается:
//! только вставки по span, остальное — байт в байт (принцип 1).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_color::link::{Link, Space};
use ifpdf_color::{Intent, Profiles, quant, transform_api};
use ifpdf_content::edit::{OpTarget, each_operator, resolve_dict};
use ifpdf_content::{
    Color, ColorSpace, Flow, Lookup, Operator, Paint, PaintKind, Pos, Scope, Sink, Span, Src,
    StreamRef,
};
use ifpdf_model::{Body, Category, Dict, Document, ObjId, Object, Resources};

use crate::Limits;
use crate::error::{Error, code};
use crate::pass::{Edit, Pass, Place, decoded, place_of, same_profile};

/// Black text and vector (`-dBlackText`, `-dBlackVector`; T7–T9). Without `Default`:
/// the thresholds are mandatory fields, the gs values (90, 3) are set by the gs mode of the CLI
/// (T14).
#[derive(Clone, Debug)]
pub struct BlackPaint {
    /// Text (showing glyphs with a font that is not Type 3).
    pub text: bool,
    /// Paths: fill and stroke.
    pub vector: bool,
    /// Threshold L\*: a colour with L\* ≥ the threshold and max(|a\*|, |b\*|) ≤ `threshold_c` is
    /// white.
    pub threshold_l: f64,
    pub threshold_c: f64,
    /// Device colour profiles for the Lab thresholds; the output one is the P of the T9 entry, if
    /// `Plan` has no
    /// conversion.
    pub sources: Arc<Profiles>,
}

impl BlackPaint {
    /// Пороги — любое конечное число (§6; решение 6), иначе `transform.black_threshold`.
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.threshold_l.is_finite() && self.threshold_c.is_finite() {
            return Ok(());
        }
        Err(Error::new(
            code::BLACK_THRESHOLD,
            format!(
                "black thresholds must be finite numbers, got L {} C {}",
                self.threshold_l, self.threshold_c
            ),
        ))
    }
}

/// Result of the step (`Report::black`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlackReport {
    /// Text paint operations: (black, white).
    pub text: (usize, usize),
    /// Path paint operations: (black, white).
    pub vector: (usize, usize),
    /// Edited streams.
    pub streams: usize,
    /// Bytes inserted.
    pub inserted_bytes: usize,
}

/// Результат порога (Т8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shade {
    Black,
    White,
}

/// Т8: белый — L\* ≥ `l` и max(|a\*|, |b\*|) ≤ `c` (квадрат с центром в нейтрали CIELAB,
/// ISO 13655 §5.3.2), иначе чёрный.
pub(crate) fn shade(lab: [f64; 3], l: f64, c: f64) -> Shade {
    let [lightness, a, b] = lab;
    if lightness >= l && a.abs().max(b.abs()) <= c {
        Shade::White
    } else {
        Shade::Black
    }
}

/// Ключ связи в Lab.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LinkKey {
    Gray,
    Rgb,
    Cmyk,
    Icc(ObjId),
    Cal(Vec<u8>),
}

/// Связи источник → Lab D50, Relative, BPC (Т8); `None` — профиль не читается.
#[derive(Default)]
struct Labs {
    links: BTreeMap<LinkKey, Option<Link>>,
}

impl Labs {
    fn link(&mut self, key: LinkKey, bytes: impl FnOnce() -> Option<Vec<u8>>) -> Option<&Link> {
        self.links
            .entry(key)
            .or_insert_with(|| {
                let bytes: Arc<[u8]> = bytes()?.into();
                let space = Space::from_bytes(bytes).ok()?;
                Link::new(&space, &Space::lab(), Intent::RelativeColorimetric).ok()
            })
            .as_ref()
    }
}

/// Байты профиля источника — только при первой связи ключа.
type ProfileBytes<'a> = Box<dyn FnOnce() -> Option<Vec<u8>> + 'a>;

/// Lab D50 цвета (Т8): Device — профили `sources`, ICCBased — свой профиль, Cal — профиль
/// по параметрам, как у рендера, Lab — значения как есть. `None` — не класс или профиль
/// не читается (объект не трогается).
fn lab_of(
    doc: &Document,
    sources: &Profiles,
    labs: &mut Labs,
    space: &ColorSpace,
    components: &[f64],
) -> Option<[f64; 3]> {
    let (key, bytes): (LinkKey, ProfileBytes<'_>) = match space {
        ColorSpace::DeviceGray => (
            LinkKey::Gray,
            Box::new(|| Some(transform_api::gray(sources).to_vec())),
        ),
        ColorSpace::DeviceRGB => (
            LinkKey::Rgb,
            Box::new(|| Some(transform_api::rgb(sources).to_vec())),
        ),
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => (
            LinkKey::Cmyk,
            Box::new(|| Some(transform_api::cmyk(sources).to_vec())),
        ),
        ColorSpace::Lab(_) => {
            return match components {
                [l, a, b] => Some([*l, *a, *b]),
                _ => None,
            };
        }
        ColorSpace::CalGray(src) | ColorSpace::CalRGB(src) => {
            let rgb = matches!(space, ColorSpace::CalRGB(_));
            let bytes = cal_bytes(doc, src, rgb)?;
            (LinkKey::Cal(bytes.clone()), Box::new(move || Some(bytes)))
        }
        ColorSpace::IccBased {
            n: 1 | 3 | 4,
            profile,
            ..
        } => {
            let id = profile.value()?.id()?;
            (LinkKey::Icc(id), Box::new(move || decoded(doc, id)))
        }
        _ => return None,
    };
    let link = labs.link(key, bytes)?;
    if link.channels() != (components.len(), 3) {
        return None;
    }
    let input: Vec<u16> = components.iter().map(|c| quant::unit(*c as f32)).collect();
    let mut out = [0u16; 3];
    link.apply(&input, &mut out).ok()?;
    let [l, a, b] = out.map(f64::from);
    // Lab v4 16 бит (ICC.1:2022 §6.3.4.2, табл. 12): L\* = v·100/65535, a\*, b\* = v·255/65535 − 128.
    Some([
        l * 100.0 / 65535.0,
        a * 255.0 / 65535.0 - 128.0,
        b * 255.0 / 65535.0 - 128.0,
    ])
}

fn number(object: &Object) -> Option<f32> {
    match object {
        Object::Int(i) => Some(*i as f32),
        Object::Real(r) => Some(r.value() as f32),
        _ => None,
    }
}

/// Профиль CalGray или CalRGB по параметрам словаря, как у рендера (`transform_api`);
/// без `/WhitePoint` или с неверными массивами — `None` (рендер такие не рисует).
/// `src` у Cal — словарь параметров (второй элемент массива пространства), не массив, и на
/// вызываемом пути (`ifpdf-content`), и в потоках без вызовов (`space_of`).
fn cal_bytes(doc: &Document, src: &Src, rgb: bool) -> Option<Vec<u8>> {
    let dict = resolve_dict(doc, src.object()?).ok()??;
    let numbers = |key: &[u8]| -> Option<Option<Vec<f32>>> {
        let Some(value) = dict.get(key) else {
            return Some(None);
        };
        let value = ifpdf_content::edit::resolve(doc, value).ok()??;
        match value {
            Object::Array(items) => items.iter().map(number).collect::<Option<_>>().map(Some),
            other => number(&other).map(|n| Some(vec![n])),
        }
    };
    let three = |v: Vec<f32>| <[f32; 3]>::try_from(v).ok();
    let white = three(numbers(b"WhitePoint")??)?;
    let black = match numbers(b"BlackPoint")? {
        Some(v) => three(v)?,
        None => [0.0; 3],
    };
    let (gamma, matrix) = if rgb {
        let gamma = numbers(b"Gamma")?.unwrap_or_else(|| vec![1.0; 3]);
        if gamma.len() != 3 {
            return None;
        }
        let matrix = match numbers(b"Matrix")? {
            Some(m) => <[f32; 9]>::try_from(m).ok()?,
            None => [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        };
        (gamma, Some(matrix))
    } else {
        let gamma = numbers(b"Gamma")?.unwrap_or_else(|| vec![1.0]);
        (gamma.into_iter().take(1).collect(), None)
    };
    Some(transform_api::cal_profile_bytes(
        white, black, &gamma, matrix,
    ))
}

/// Пространство класса (Т7): Device, ICCBased N = 1, 3, 4, Cal, Lab (после подмены
/// `/Default*`). Indexed, Separation, DeviceN, Pattern — нет.
fn class_space(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceGray
        | ColorSpace::DeviceRGB
        | ColorSpace::DeviceCMYK
        | ColorSpace::CalGray(_)
        | ColorSpace::CalRGB(_)
        | ColorSpace::CalCMYK(_)
        | ColorSpace::Lab(_) => true,
        ColorSpace::IccBased { n, .. } => matches!(n, 1 | 3 | 4),
        _ => false,
    }
}

/// Возврат цвета (Т10): копии операторов потока или синтез Device-оператора для цвета
/// вызывающего; байты — после прохода (с переводом — его записи).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Restore {
    /// Span операторов (`cs`/`CS` и оператор значения) по порядку.
    Copy(Vec<Span>),
    /// Цвет вызывающего в Device-пространстве: операнды оператора `from` (или числа
    /// начального цвета) и оператор `g`/`rg`/`k` канала.
    Synth {
        from: Option<Span>,
        numbers: String,
        op: &'static str,
    },
}

/// Серия рисований класса с одним результатом без смены исходного цвета (Т10).
#[derive(Clone)]
struct Series {
    /// Уровень `q` кадра в начале серии: `Q` ниже него снимает и правку, и нужду в возврате.
    depth: usize,
    source: Option<Span>,
    components: Arc<[f64]>,
    space: Arc<ColorSpace>,
    bytes: Vec<u8>,
    stream: StreamRef,
    /// `cs`/`CS` действующего цвета в этом кадре (по состоянию с `q`/`Q`).
    cs: Option<Span>,
}

/// Кадр исполнения: поток (страница — все части `/Contents`), уровень `q`, серии по
/// каналам (0 — заливка, 1 — обводка), `cs`/`CS` кадра по пространству; на `q`
/// сохраняются и `cs`/`CS`, и серии: вставленный цвет серии после `Q` снова действует (Т10).
struct Frame {
    act: bool,
    depth: usize,
    series: [Option<Series>; 2],
    /// `cs`/`CS` действующего цвета по каналам (`None` — цвет задан `g`/`rg`/`k` или
    /// унаследован) и их копии по уровням `q`.
    cs: [Option<Span>; 2],
    saved: Vec<Saved>,
}

/// Состояние кадра на `q`: `cs`/`CS` и серии по каналам.
type Saved = ([Option<Span>; 2], [Option<Series>; 2]);

impl Frame {
    fn new(act: bool) -> Frame {
        Frame {
            act,
            depth: 0,
            series: [None, None],
            cs: [None, None],
            saved: Vec::new(),
        }
    }
}

/// Цвет рисования для шага: пространство, компоненты и оператор установки — из события
/// интерпретатора или из лексического учёта потока без вызовов.
#[derive(Clone, Copy)]
struct Ink<'a> {
    space: &'a Arc<ColorSpace>,
    components: &'a Arc<[f64]>,
    set_by: Option<Span>,
}

impl<'a> Ink<'a> {
    fn of(color: &'a Color<'_>) -> Ink<'a> {
        Ink {
            space: &color.space,
            components: &color.components,
            set_by: color.set_by,
        }
    }
}

/// Цвет лексического учёта (Т11): пространство вне класса — `Pattern` без основы.
#[derive(Clone)]
struct Owned {
    space: Arc<ColorSpace>,
    components: Arc<[f64]>,
    set_by: Option<Span>,
}

impl Owned {
    fn of(color: &Color<'_>) -> Owned {
        Owned {
            space: color.space.clone(),
            components: color.components.clone(),
            set_by: color.set_by,
        }
    }
}

/// Состояние лексического учёта потока без вызовов (Т11): цвета, наложение (`OP`/`op`,
/// `OPM 1`), `Tr` и шрифт Type 3. Начальное — §8.4.1: DeviceGray 0, наложения нет, `Tr` 0.
#[derive(Clone)]
struct Lex {
    fill: Owned,
    stroke: Owned,
    op_fill: bool,
    op_stroke: bool,
    opm: bool,
    tr: u8,
    type3: bool,
}

impl Lex {
    fn ink(&mut self, name: &[u8]) -> &mut Owned {
        if name.first().is_some_and(u8::is_ascii_uppercase) {
            &mut self.stroke
        } else {
            &mut self.fill
        }
    }
}

/// Форма под `Do`, в которую интерпретатор не вошёл (выключенный `/OC`, цикл, предел):
/// обходится лексически с состоянием вызывающего (Т11, как Т9 S1-52).
#[derive(Clone)]
struct Called {
    form: ObjId,
    page: usize,
    lex: Lex,
}

/// Ключ повторов скрытых форм: форма, страница, операторы цветов, компоненты, флаги.
type CalledKey = (
    ObjId,
    usize,
    [Option<Span>; 2],
    Vec<u64>,
    [bool; 3],
    u8,
    bool,
);

impl Called {
    fn key(&self) -> CalledKey {
        let l = &self.lex;
        let bits = l
            .fill
            .components
            .iter()
            .chain(l.stroke.components.iter())
            .map(|c| c.to_bits())
            .chain([
                u64::from(class_space(&l.fill.space)),
                u64::from(class_space(&l.stroke.space)),
            ])
            .collect();
        (
            self.form,
            self.page,
            [l.fill.set_by, l.stroke.set_by],
            bits,
            [l.op_fill, l.op_stroke, l.opm],
            l.tr,
            l.type3,
        )
    }
}

/// Слоты вставки в одном месте: возвраты раньше новых цветов.
const RESTORE: [u8; 2] = [0, 1];
const SET: [u8; 2] = [2, 3];

/// Собранное шагом: вставки по вызовам и отказы.
#[derive(Default)]
pub(crate) struct Collected {
    /// (место, слот) → вставки по вызовам; `None` — вызов, где рисование вне класса.
    sets: BTreeMap<(Pos, u8), BTreeSet<Option<Vec<u8>>>>,
    restores: BTreeMap<(Pos, u8), BTreeSet<Restore>>,
    /// Отказы `transform.context`: вид → места.
    pub refusals: BTreeMap<String, BTreeSet<String>>,
    pub report: BlackReport,
    pub work: u64,
}

impl Collected {
    fn refuse(&mut self, kind: &str, place: String) {
        self.refusals
            .entry(kind.to_string())
            .or_default()
            .insert(place);
    }
}

/// Приёмник шага `BlackPaint`.
pub(crate) struct Black<'d> {
    doc: &'d Document,
    options: &'d BlackPaint,
    /// P записи Т9.
    p: Arc<[u8]>,
    labs: Labs,
    same_p: BTreeMap<ObjId, bool>,
    frames: Vec<Frame>,
    /// Распакованные потоки страницы для имени оператора-источника возврата: без кеша
    /// каждый возврат распаковывал поток заново — время квадратично числу возвратов.
    decoded: BTreeMap<ObjId, Option<Vec<u8>>>,
    work_limit: u64,
    /// DeviceGray, DeviceRGB, DeviceCMYK и «вне класса» лексического учёта (один `Arc` на
    /// шаг: серии сравнивают пространство по указателю).
    device: [Arc<ColorSpace>; 4],
    /// Формы, в которые вошёл интерпретатор (не потоки без вызовов).
    entered: BTreeSet<ObjId>,
    /// Номер страницы прохода (по `start`).
    page: usize,
    /// Форма последнего поиска `XObject` в действующем кадре.
    pending_form: Option<ObjId>,
    /// Форма после `Do`: «не вошли» — если следующим событием не стал вход в неё.
    after_do: Option<Called>,
    hidden: Vec<Called>,
    hidden_keys: BTreeSet<CalledKey>,
    /// Обходы с начальным состоянием: поток и держатель ресурсов страницы.
    walked: BTreeSet<(ObjId, Option<ObjId>)>,
    pub stopped: bool,
    pub out: Collected,
}

impl<'d> Black<'d> {
    pub(crate) fn new(
        doc: &'d Document,
        options: &'d BlackPaint,
        p: Arc<[u8]>,
        work_limit: u64,
    ) -> Black<'d> {
        Black {
            doc,
            options,
            p,
            labs: Labs::default(),
            same_p: BTreeMap::new(),
            frames: Vec::new(),
            decoded: BTreeMap::new(),
            work_limit,
            device: [
                Arc::new(ColorSpace::DeviceGray),
                Arc::new(ColorSpace::DeviceRGB),
                Arc::new(ColorSpace::DeviceCMYK),
                Arc::new(ColorSpace::Pattern { base: None }),
            ],
            entered: BTreeSet::new(),
            page: 0,
            pending_form: None,
            after_do: None,
            hidden: Vec::new(),
            hidden_keys: BTreeSet::new(),
            walked: BTreeSet::new(),
            stopped: false,
            out: Collected::default(),
        }
    }

    /// Начало страницы.
    pub(crate) fn start(&mut self) {
        self.settle();
        self.page += 1;
        self.pending_form = None;
        self.frames.clear();
        self.decoded.clear();
        self.frames.push(Frame::new(true));
    }

    fn tick(&mut self) -> Flow {
        self.out.work += 1;
        if self.out.work > self.work_limit {
            self.stopped = true;
            return Flow::Stop;
        }
        Flow::Continue
    }

    fn icc_is_p(&mut self, profile: &Src) -> bool {
        let Some(id) = profile.value().and_then(|v| v.id()) else {
            return false;
        };
        if let Some(same) = self.same_p.get(&id) {
            return *same;
        }
        let same = decoded(self.doc, id).is_some_and(|bytes| same_profile(&bytes, &self.p));
        self.same_p.insert(id, same);
        same
    }

    /// `/DefaultCMYK` области — не P (Т9): DeviceCMYK там идёт через связь.
    fn default_cmyk_not_p(&mut self, resources: Option<&Resources<'_>>) -> bool {
        let Some(value) = resources.and_then(|r| lookup(r, b"DefaultCMYK")) else {
            return false;
        };
        let Some(object) = value
            .object()
            .and_then(|o| ifpdf_content::edit::resolve(self.doc, o).ok().flatten())
        else {
            return true;
        };
        let id = match &object {
            Object::Array(items)
                if items.first().and_then(Object::as_name) == Some(b"ICCBased") =>
            {
                items.get(1).and_then(Object::as_ref_id)
            }
            _ => None,
        };
        let Some(id) = id else {
            return true;
        };
        if let Some(same) = self.same_p.get(&id) {
            return !*same;
        }
        let same = decoded(self.doc, id).is_some_and(|bytes| same_profile(&bytes, &self.p));
        self.same_p.insert(id, same);
        !same
    }

    /// Запись чёрного или белого (Т9); `Err` — вид отказа `transform.context`.
    fn write(
        &mut self,
        shade: Shade,
        fill: bool,
        space: &ColorSpace,
        overprint: bool,
        resources: Option<&Resources<'_>>,
    ) -> Result<Vec<u8>, &'static str> {
        let device_cmyk = match space {
            ColorSpace::DeviceCMYK => true,
            ColorSpace::IccBased { n: 4, profile, .. } => self.icc_is_p(profile),
            _ => false,
        };
        let gray_default = resources.is_some_and(|r| lookup(r, b"DefaultGray").is_some());
        let cmyk = (overprint && device_cmyk) || gray_default;
        if !cmyk {
            return Ok(gray_bytes(shade, fill));
        }
        if self.default_cmyk_not_p(resources) {
            return Err("/DefaultCMYK other than destination where black is written as DeviceCMYK");
        }
        if !device_cmyk && overprint {
            return Err("/DefaultGray under overprint mode 1 with a source other than DeviceCMYK");
        }
        Ok(cmyk_bytes(shade, fill))
    }

    /// Рисование каналом `ch` (0 — заливка, 1 — обводка), вставка — в `at`; `overprint` —
    /// наложение канала при `OPM 1`. `true` — рисование класса (перевод его не видит).
    #[allow(clippy::too_many_arguments)]
    fn used(
        &mut self,
        ch: usize,
        text: bool,
        enabled: bool,
        color: Ink<'_>,
        overprint: bool,
        resources: Option<&Resources<'_>>,
        at: Span,
    ) -> bool {
        let fill = ch == 0;
        let lab = if enabled && class_space(color.space) {
            lab_of(
                self.doc,
                &self.options.sources,
                &mut self.labs,
                color.space,
                color.components,
            )
        } else {
            None
        };
        let Some(lab) = lab else {
            // Вне класса: нужен прежний цвет.
            self.close(ch, at.from);
            self.record_set(at.from, ch, None);
            return false;
        };
        let shade = shade(lab, self.options.threshold_l, self.options.threshold_c);
        let bytes = match self.write(shade, fill, color.space, overprint, resources) {
            Ok(bytes) => bytes,
            Err(kind) => {
                self.out.refuse(kind, place_of(&at));
                self.close(ch, at.from);
                self.record_set(at.from, ch, None);
                return false;
            }
        };
        let counts = if text {
            &mut self.out.report.text
        } else {
            &mut self.out.report.vector
        };
        match shade {
            Shade::Black => counts.0 += 1,
            Shade::White => counts.1 += 1,
        }
        let Some(frame) = self.frames.last_mut() else {
            return false;
        };
        let depth = frame.depth;
        let same = frame
            .series
            .get(ch)
            .and_then(Option::as_ref)
            .is_some_and(|s| {
                s.source == color.set_by
                    && s.components == *color.components
                    && Arc::ptr_eq(&s.space, color.space)
                    && s.bytes == bytes
            });
        if same {
            return true;
        }
        self.close(ch, at.from);
        self.record_set(at.from, ch, Some(bytes.clone()));
        if let Some(frame) = self.frames.last_mut() {
            let cs = frame.cs.get(ch).copied().flatten();
            let Some(slot) = frame.series.get_mut(ch) else {
                return true;
            };
            *slot = Some(Series {
                cs,
                depth,
                source: color.set_by,
                components: color.components.clone(),
                space: color.space.clone(),
                bytes,
                stream: at.from.stream,
            });
        }
        true
    }

    fn record_set(&mut self, at: Pos, ch: usize, bytes: Option<Vec<u8>>) {
        let Some(slot) = SET.get(ch) else {
            return;
        };
        self.out.sets.entry((at, *slot)).or_default().insert(bytes);
    }

    /// Серия канала кончается перед оператором, которому нужен прежний цвет: возврат в `at`.
    fn close(&mut self, ch: usize, at: Pos) {
        let Some(series) = self
            .frames
            .last_mut()
            .and_then(|frame| frame.series.get_mut(ch))
            .and_then(Option::take)
        else {
            return;
        };
        match self.restore(&series, ch) {
            Ok(restore) => {
                if let Some(slot) = RESTORE.get(ch) {
                    self.out
                        .restores
                        .entry((at, *slot))
                        .or_default()
                        .insert(restore);
                }
            }
            Err(kind) => {
                let place = series
                    .source
                    .map_or_else(|| format!("stream at {at:?}"), |s| place_of(&s));
                self.out.refuse(kind, place);
            }
        }
    }

    /// Чем вернуть цвет серии (Т10).
    fn restore(&mut self, series: &Series, ch: usize) -> Result<Restore, &'static str> {
        let fill = ch == 0;
        let device_op = |space: &ColorSpace| -> Option<&'static str> {
            Some(match (space, fill) {
                (ColorSpace::DeviceGray, true) => "g",
                (ColorSpace::DeviceGray, false) => "G",
                (ColorSpace::DeviceRGB, true) => "rg",
                (ColorSpace::DeviceRGB, false) => "RG",
                (ColorSpace::DeviceCMYK, true) => "k",
                (ColorSpace::DeviceCMYK, false) => "K",
                _ => return None,
            })
        };
        let Some(source) = series.source else {
            // Начальный цвет потока без установки: синтез по числам.
            let op = device_op(&series.space).ok_or("initial color in a named space")?;
            return Ok(Restore::Synth {
                from: None,
                numbers: numbers_text(&series.components),
                op,
            });
        };
        let here = same_stream(source.from.stream, series.stream)
            && source.from.stream == source.to.stream;
        let name = self.op_name(&source).ok_or("color operator not readable")?;
        if here {
            return match name.as_slice() {
                b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K" | b"cs" | b"CS" => {
                    Ok(Restore::Copy(vec![source]))
                }
                _ => {
                    if let Some(cs) = series.cs {
                        return Ok(Restore::Copy(vec![cs, source]));
                    }
                    // Пространство задано вызывающим: Device — синтез с числами `sc`.
                    let op = device_op(&series.space).ok_or("color space set in another stream")?;
                    Ok(Restore::Synth {
                        from: Some(source),
                        numbers: String::new(),
                        op,
                    })
                }
            };
        }
        // Цвет вызывающего (форма, ячейка, вид): Device — синтез, прочее — отказ.
        let op = device_op(&series.space).ok_or("inherited color in a named space")?;
        Ok(Restore::Synth {
            from: Some(source),
            numbers: if matches!(name.as_slice(), b"cs" | b"CS") {
                numbers_text(&series.components)
            } else {
                String::new()
            },
            op,
        })
    }

    /// Имя оператора в конце span.
    fn op_name(&mut self, span: &Span) -> Option<Vec<u8>> {
        let bytes = span_bytes(self.doc, span, &mut self.decoded)?;
        Some(last_token(&bytes).to_vec())
    }
}

/// Поиск записи `/ColorSpace` в словаре ресурсов области.
fn lookup(resources: &Resources<'_>, name: &[u8]) -> Option<ifpdf_model::Value> {
    resources
        .lookup(Category::ColorSpace, name)
        .ok()
        .and_then(|read| read.value)
}

/// Один поток для возврата: части `/Contents` — один поток (§7.7.3.3, табл. 31).
fn same_stream(a: StreamRef, b: StreamRef) -> bool {
    match (a, b) {
        (StreamRef::Contents { .. }, StreamRef::Contents { .. }) => true,
        _ => a == b,
    }
}

fn gray_bytes(shade: Shade, fill: bool) -> Vec<u8> {
    let value = if shade == Shade::Black { "0" } else { "1" };
    let op = if fill { "g" } else { "G" };
    format!(" {value} {op} ").into_bytes()
}

fn cmyk_bytes(shade: Shade, fill: bool) -> Vec<u8> {
    let k = if shade == Shade::Black { "1" } else { "0" };
    let op = if fill { "k" } else { "K" };
    format!(" 0 0 0 {k} {op} ").into_bytes()
}

fn numbers_text(components: &[f64]) -> String {
    components
        .iter()
        .map(|c| format!("{c}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Последняя лексема (имя оператора).
fn last_token(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(0, |i| i + 1);
    let head = bytes.get(..end).unwrap_or_default();
    let start = head
        .iter()
        .rposition(|b| b.is_ascii_whitespace() || b"()<>[]{}/%".contains(b))
        .map_or(0, |i| i + 1);
    head.get(start..).unwrap_or_default()
}

/// Байты span в одной части; кеш распакованных потоков.
fn span_bytes(
    doc: &Document,
    span: &Span,
    cache: &mut BTreeMap<ObjId, Option<Vec<u8>>>,
) -> Option<Vec<u8>> {
    if span.from.stream != span.to.stream {
        return None;
    }
    let id = span.from.stream.id();
    let data = cache
        .entry(id)
        .or_insert_with(|| decoded(doc, id))
        .as_ref()?;
    let from = usize::try_from(span.from.offset).ok()?;
    let to = usize::try_from(span.to.offset).ok()?;
    data.get(from..to).map(<[u8]>::to_vec)
}

impl Black<'_> {
    /// Покраска: `true` — все каналы покраски класса (перевод её не видит).
    fn on_paint(&mut self, paint: &Paint<'_>) -> bool {
        self.settle();
        let Some(first) = paint.spans.first().copied() else {
            return false;
        };
        if !self.frames.last().is_some_and(|f| f.act) {
            return false;
        }
        let state = paint.state;
        let overprint = |fill: bool| {
            (if fill {
                state.overprint.fill
            } else {
                state.overprint.stroke
            }) && state.overprint.mode == 1
        };
        let resources = Some(paint.resources);
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                let mut all = true;
                let mut any = false;
                if fill.is_some() {
                    any = true;
                    all &= self.used(
                        0,
                        false,
                        self.options.vector,
                        Ink::of(&state.fill),
                        overprint(true),
                        resources,
                        first,
                    );
                }
                if *stroke {
                    any = true;
                    all &= self.used(
                        1,
                        false,
                        self.options.vector,
                        Ink::of(&state.stroke),
                        overprint(false),
                        resources,
                        first,
                    );
                }
                any && all
            }
            PaintKind::Text { font, .. } => {
                let enabled = self.options.text && font.type3.is_none();
                let render = state.text.render;
                let mut all = true;
                let mut any = false;
                if matches!(render, 0 | 2 | 4 | 6) {
                    any = true;
                    all &= self.used(
                        0,
                        true,
                        enabled,
                        Ink::of(&state.fill),
                        overprint(true),
                        resources,
                        first,
                    );
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    any = true;
                    all &= self.used(
                        1,
                        true,
                        enabled,
                        Ink::of(&state.stroke),
                        overprint(false),
                        resources,
                        first,
                    );
                }
                any && all
            }
            PaintKind::Image(image) => {
                // Цветом заливки рисуется только маска-трафарет (Т10); другому изображению
                // прежний цвет не нужен.
                if image.masks.stencil {
                    self.close(0, first.from);
                }
                false
            }
            PaintKind::Shading { .. } => false,
        }
    }

    /// Учёт оператора в кадре: уровень `q`, `cs`/`CS` и конец серий (Т10).
    fn on_op(&mut self, name: &[u8], span: Span) {
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        if !frame.act {
            return;
        }
        match name {
            b"q" => {
                frame.depth += 1;
                frame.saved.push((frame.cs, frame.series.clone()));
            }
            b"Q" => {
                frame.depth = frame.depth.saturating_sub(1);
                if let Some((cs, series)) = frame.saved.pop() {
                    frame.cs = cs;
                    frame.series = series;
                }
                let depth = frame.depth;
                for series in &mut frame.series {
                    if series.as_ref().is_some_and(|s| s.depth > depth) {
                        *series = None;
                    }
                }
            }
            b"cs" | b"CS" => {
                let ch = usize::from(name == b"CS");
                if let Some(cs) = frame.cs.get_mut(ch) {
                    *cs = Some(span);
                }
                if let Some(series) = frame.series.get_mut(ch) {
                    *series = None;
                }
            }
            b"g" | b"rg" | b"k" => {
                frame.series[0] = None;
                frame.cs[0] = None;
            }
            b"G" | b"RG" | b"K" => {
                frame.series[1] = None;
                frame.cs[1] = None;
            }
            b"sc" | b"scn" => self.close(0, span.from),
            b"SC" | b"SCN" => self.close(1, span.from),
            b"Do" => {
                self.close(0, span.from);
                self.close(1, span.from);
            }
            _ => {}
        }
    }

    /// Оператор события: скрытая форма под `Do` (Т11) и учёт кадра.
    fn on_operator(&mut self, op: &Operator<'_>) {
        self.settle();
        if op.name == b"Do" && self.pending_form.is_none() {
            // `Do` изображения: прежний цвет нужен только трафарету — его серию кончает
            // `on_paint` (Т10). Лексический обход кончает серии на любом `Do` (`on_op`).
            return;
        }
        if op.name == b"Do"
            && let Some(form) = self.pending_form.take()
        {
            let state = op.state;
            self.after_do = Some(Called {
                form,
                page: self.page,
                lex: Lex {
                    fill: Owned::of(&state.fill),
                    stroke: Owned::of(&state.stroke),
                    op_fill: state.overprint.fill,
                    op_stroke: state.overprint.stroke,
                    opm: state.overprint.mode == 1,
                    tr: state.text.render,
                    type3: state.text.font.as_ref().is_some_and(|f| f.type3.is_some()),
                },
            });
        }
        self.on_op(op.name, op.span);
    }

    /// Поиск `XObject` в действующем кадре: форма для `Do`.
    fn on_lookup(&mut self, lookup: &Lookup<'_>) {
        if lookup.category != Category::XObject {
            return;
        }
        let act = self.frames.last().is_some_and(|f| f.act);
        self.pending_form = lookup
            .found
            .and_then(|(value, _)| value.id())
            .filter(|id| act && crate::lexical::is_form(self.doc, *id));
    }

    /// Форма последнего `Do` без входа в неё — в список скрытых.
    fn settle(&mut self) {
        if let Some(called) = self.after_do.take()
            && self.hidden_keys.insert(called.key())
        {
            self.hidden.push(called);
        }
    }

    fn on_enter(&mut self, scope: &Scope<'_>) {
        if let Scope::Form { form, .. } = scope
            && let Some(id) = form.id()
        {
            self.entered.insert(id);
            if self.after_do.as_ref().is_some_and(|c| c.form == id) {
                self.after_do = None;
            }
        }
        // Группа мягкой маски исполнена (вне класса, Т11): не поток без вызовов.
        if let Scope::SoftMask { mask, .. } = scope
            && let Some(id) = mask.group.id()
        {
            self.entered.insert(id);
        }
        self.settle();
        let outer = self.frames.last().is_none_or(|f| f.act);
        let act = outer
            && match scope {
                Scope::Glyph { .. } | Scope::SoftMask { .. } => false,
                Scope::Pattern { pattern, .. } => {
                    pattern
                        .dict()
                        .and_then(|d| d.get(b"PaintType"))
                        .and_then(Object::as_int)
                        != Some(2)
                }
                _ => true,
            };
        if matches!(scope, Scope::Page { .. }) {
            self.frames.clear();
        }
        self.frames.push(Frame::new(act));
    }

    fn on_leave(&mut self) {
        self.settle();
        self.frames.pop();
    }
}

impl Sink for Black<'_> {
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.on_enter(scope);
        self.tick()
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.on_leave();
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.on_operator(op);
        self.tick()
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.on_paint(paint);
        self.tick()
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.on_lookup(lookup);
    }
}

/// Приёмник прохода с переводом (Т12): покраски класса — шагу `BlackPaint`, прочее —
/// проходу перевода S1-52, чтобы объекты класса не попадали в перевод.
pub(crate) struct Both<'a, 'c, 'd> {
    pub black: &'a mut Black<'d>,
    pub pass: &'a mut Pass<'c, 'd>,
}

fn worst(a: Flow, b: Flow) -> Flow {
    if a == Flow::Stop || b == Flow::Stop {
        Flow::Stop
    } else if a == Flow::Skip || b == Flow::Skip {
        Flow::Skip
    } else {
        Flow::Continue
    }
}

impl Sink for Both<'_, '_, '_> {
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        worst(self.black.enter(scope), self.pass.enter(scope))
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.black.leave(scope);
        self.pass.leave(scope);
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        worst(self.black.operator(op), self.pass.operator(op))
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let class = self.black.on_paint(paint);
        let flow = self.black.tick();
        if class {
            return flow;
        }
        worst(flow, self.pass.paint(paint))
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.black.on_lookup(lookup);
        self.pass.lookup(lookup);
    }
}

/// Вставки шага по местам (Т10): возвраты — копии байтов (с переводом — его записи для
/// этого оператора) или синтез; разные вставки одного места по вызовам — `transform.context`.
pub(crate) fn inserts(
    doc: &Document,
    out: &mut Collected,
    places: Option<&BTreeMap<Span, Place>>,
) -> BTreeMap<Pos, Vec<u8>> {
    let mut cache: BTreeMap<ObjId, Option<Vec<u8>>> = BTreeMap::new();
    let mut by: BTreeMap<(Pos, u8), Vec<u8>> = BTreeMap::new();
    let mut conflicts: Vec<String> = Vec::new();
    for ((at, slot), sets) in &out.sets {
        let mut values = sets.iter();
        match (values.next(), values.next()) {
            (Some(Some(bytes)), None) => {
                by.insert((*at, *slot), bytes.clone());
            }
            (Some(_), Some(_)) => conflicts.push(format!("{at:?}")),
            _ => {}
        }
    }
    for ((at, slot), restores) in &out.restores {
        let mut written: BTreeSet<Option<Vec<u8>>> = BTreeSet::new();
        for restore in restores {
            written.insert(materialize(doc, restore, places, &mut cache));
        }
        let mut values = written.into_iter();
        match (values.next(), values.next()) {
            (Some(Some(bytes)), None) => {
                by.insert((*at, *slot), bytes);
            }
            (Some(None), None) => conflicts.push(format!("{at:?} (restore)")),
            _ => conflicts.push(format!("{at:?}")),
        }
    }
    for place in conflicts {
        out.refuse("different black edits across calls", place);
    }
    let mut merged: BTreeMap<Pos, Vec<u8>> = BTreeMap::new();
    for ((at, _), bytes) in by {
        merged.entry(at).or_default().extend_from_slice(&bytes);
    }
    let streams: BTreeSet<ObjId> = merged.keys().map(|p| p.stream.id()).collect();
    out.report.streams = streams.len();
    out.report.inserted_bytes = merged.values().map(Vec::len).sum();
    merged
}

/// Байты возврата; `None` — не читаются.
fn materialize(
    doc: &Document,
    restore: &Restore,
    places: Option<&BTreeMap<Span, Place>>,
    cache: &mut BTreeMap<ObjId, Option<Vec<u8>>>,
) -> Option<Vec<u8>> {
    let translated = |span: &Span, bytes: Vec<u8>| -> Option<Vec<u8>> {
        let Some(place) = places.and_then(|p| p.get(span)) else {
            return Some(bytes);
        };
        let mut results = place.results().iter();
        match (results.next(), results.next()) {
            (Some(Some(Edit::Replace(new))), None) => Some(new.clone()),
            (Some(Some(Edit::Insert(extra))), None) => Some([bytes, extra.clone()].concat()),
            (Some(None), None) | (None, _) => Some(bytes),
            _ => None,
        }
    };
    match restore {
        Restore::Copy(spans) => {
            let mut out = Vec::new();
            for span in spans {
                let bytes = span_bytes(doc, span, cache)?;
                out.push(b' ');
                out.extend(translated(span, bytes)?);
            }
            out.push(b' ');
            Some(out)
        }
        Restore::Synth { from, numbers, op } => {
            let numbers = match from {
                Some(span) if numbers.is_empty() => {
                    let bytes = span_bytes(doc, span, cache)?;
                    let name = last_token(&bytes);
                    let device = matches!(name, b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K");
                    if places.is_some_and(|p| p.contains_key(span)) {
                        // С переводом: оператор вызывающего, как его пишет перевод.
                        if !device {
                            return None;
                        }
                        let bytes = translated(span, bytes)?;
                        return Some([b" ".as_slice(), &bytes, b" "].concat());
                    }
                    let operands = bytes.get(..bytes.len().saturating_sub(name.len()))?;
                    String::from_utf8_lossy(operands).trim().to_string()
                }
                _ => numbers.clone(),
            };
            Some(format!(" {numbers} {op} ").into_bytes())
        }
    }
}

impl<'d> Black<'d> {
    /// Начальное состояние потока без вызовов (§8.4.1).
    fn initial(&self) -> Lex {
        let gray = Owned {
            space: self.device[0].clone(),
            components: Arc::from([0.0]),
            set_by: None,
        };
        Lex {
            fill: gray.clone(),
            stroke: gray,
            op_fill: false,
            op_stroke: false,
            opm: false,
            tr: 0,
            type3: false,
        }
    }

    /// Потоки без вызовов (Т11) после прохода страниц: виды непечатных аннотаций, `/D`,
    /// `/R`, невыбранные `/N`, неиспользуемые формы ресурсов — с начальным состоянием;
    /// скрытые формы — с состоянием вызывающего. Корни — как у перевода (Т9 S1-52).
    pub(crate) fn uncalled(&mut self, limits: &Limits) -> Result<(), Error> {
        self.settle();
        let doc = self.doc;
        let hidden = std::mem::take(&mut self.hidden);
        let mut index = 0;
        for number in 1..=doc.page_count() {
            let Some(page) = doc.page(number) else {
                continue;
            };
            let page = page?;
            index += 1;
            let resources = page.resources().clone();
            let mut roots: Vec<ObjId> = Vec::new();
            let mut views: Vec<ObjId> = Vec::new();
            if let Ok(read) = page.annotations() {
                for annotation in &read.value {
                    let selected = match annotation.appearance() {
                        ifpdf_model::Appearance::Stream(value) => value.id(),
                        _ => None,
                    };
                    let printed = annotation.printed();
                    let Some(ap) = annotation
                        .dict()
                        .get(b"AP")
                        .and_then(|ap| resolve_dict(doc, ap).ok().flatten())
                    else {
                        continue;
                    };
                    for key in [&b"N"[..], b"D", b"R"] {
                        for id in appearance_streams(doc, &ap, key) {
                            if printed && key == b"N" && Some(id) == selected {
                                views.push(id);
                            } else {
                                roots.push(id);
                            }
                        }
                    }
                }
            }
            // Формы ресурсов страницы и вошедших форм, которые сами не вошли и не скрыты.
            let mut forms: Vec<ObjId> = resources
                .entries(Category::XObject)
                .map(|read| {
                    read.value
                        .iter()
                        .filter_map(|(_, v)| v.id())
                        .filter(|id| crate::lexical::is_form(doc, *id))
                        .collect()
                })
                .unwrap_or_default();
            forms.extend(views.into_iter().filter(|id| self.entered.contains(id)));
            let mut visited: BTreeSet<ObjId> = BTreeSet::new();
            while let Some(id) = forms.pop() {
                if !visited.insert(id) {
                    continue;
                }
                if self.entered.contains(&id) {
                    forms.extend(crate::lexical::resource_forms(doc, id));
                } else if !hidden.iter().any(|c| c.form == id) {
                    roots.push(id);
                }
            }
            for id in roots {
                if !self.entered.contains(&id) {
                    self.root(id, Some(&resources), 0, limits)?;
                }
            }
            for called in hidden.iter().filter(|c| c.page == index) {
                self.walk(called.form, called.lex.clone(), Some(&resources), 0, limits)?;
            }
        }
        Ok(())
    }

    /// Обход с начальным состоянием, один раз на поток и ресурсы страницы.
    fn root(
        &mut self,
        id: ObjId,
        fallback: Option<&Resources<'d>>,
        depth: usize,
        limits: &Limits,
    ) -> Result<(), Error> {
        if !self
            .walked
            .insert((id, fallback.and_then(Resources::holder)))
        {
            return Ok(());
        }
        let lex = self.initial();
        self.walk(id, lex, fallback, depth, limits)
    }

    /// Пространство по значению ресурса или массиву (Т7): Device, ICCBased N = 1, 3, 4,
    /// Cal, Lab; прочее — «вне класса».
    fn space_of(&self, object: &Object) -> Arc<ColorSpace> {
        let doc = self.doc;
        let [gray, rgb, cmyk, other] = &self.device;
        let object = match object {
            Object::Ref(_) => ifpdf_content::edit::resolve(doc, object).ok().flatten(),
            direct => Some(direct.clone()),
        };
        match object {
            Some(Object::Name(name)) => match name.as_bytes() {
                b"DeviceGray" => gray.clone(),
                b"DeviceRGB" => rgb.clone(),
                b"DeviceCMYK" => cmyk.clone(),
                _ => other.clone(),
            },
            Some(Object::Array(items)) => {
                let family = items.first().and_then(Object::as_name).map(<[u8]>::to_vec);
                // Cal и Lab — словарь параметров (второй элемент), как у `ifpdf-content` на
                // вызываемом пути: одна форма `src` для `cal_bytes`.
                let inline = || Src::Inline(items.get(1).cloned().unwrap_or(Object::Null));
                match family.as_deref() {
                    Some(b"ICCBased") => {
                        let value = items
                            .get(1)
                            .and_then(Object::as_ref_id)
                            .and_then(|id| doc.value(id).ok().flatten());
                        let n = value
                            .as_ref()
                            .and_then(|v| v.dict())
                            .and_then(|d| d.get(b"N").cloned())
                            .and_then(|n| ifpdf_content::edit::resolve(doc, &n).ok().flatten())
                            .and_then(|n| n.as_int());
                        match (value, n) {
                            (Some(value), Some(n @ (1 | 3 | 4))) => {
                                Arc::new(ColorSpace::IccBased {
                                    n: n as u8,
                                    alternate: None,
                                    profile: Src::Value(value),
                                })
                            }
                            _ => other.clone(),
                        }
                    }
                    Some(b"CalGray") => Arc::new(ColorSpace::CalGray(inline())),
                    Some(b"CalRGB") => Arc::new(ColorSpace::CalRGB(inline())),
                    Some(b"CalCMYK") => Arc::new(ColorSpace::CalCMYK(inline())),
                    Some(b"Lab") => Arc::new(ColorSpace::Lab(inline())),
                    _ => other.clone(),
                }
            }
            _ => other.clone(),
        }
    }

    /// Рисование лексического учёта: `/Default*` области подменяет Device-пространство.
    #[allow(clippy::too_many_arguments)]
    fn lex_used(
        &mut self,
        ch: usize,
        text: bool,
        enabled: bool,
        lex: &Lex,
        defaults: &[Option<Arc<ColorSpace>>; 3],
        resources: Option<&Resources<'_>>,
        at: Span,
    ) {
        let (ink, op) = if ch == 0 {
            (&lex.fill, lex.op_fill)
        } else {
            (&lex.stroke, lex.op_stroke)
        };
        let default = match *ink.space {
            ColorSpace::DeviceGray => defaults[0].as_ref(),
            ColorSpace::DeviceRGB => defaults[1].as_ref(),
            ColorSpace::DeviceCMYK => defaults[2].as_ref(),
            _ => None,
        };
        let ink = Ink {
            space: default.unwrap_or(&ink.space),
            components: &ink.components,
            set_by: ink.set_by,
        };
        self.used(ch, text, enabled, ink, op && lex.opm, resources, at);
    }

    /// Лексический обход потока без вызовов (Т11) с состоянием `lex`; ресурсы — свои, без
    /// них — `fallback` (страницы или вызывающего, §7.8.3). Вложенные формы — с состоянием
    /// вызывающего; формы ресурсов, которые поток не вызывает и проход не исполнял, — с
    /// начальным. Узоры, `sh`, изображения не обходятся: они только кончают серию.
    fn walk(
        &mut self,
        id: ObjId,
        lex: Lex,
        fallback: Option<&Resources<'d>>,
        depth: usize,
        limits: &Limits,
    ) -> Result<(), Error> {
        let place = format!("obj {} {}", id.num, id.r#gen);
        if depth > limits.depth {
            return Err(Error::new(code::LIMIT, format!("form nesting at {place}")));
        }
        let doc = self.doc;
        let own = doc
            .value(id)
            .ok()
            .flatten()
            .and_then(|v| Resources::of(doc, &v).ok())
            .and_then(|read| read.value);
        let resources = own.or_else(|| fallback.cloned());
        let resources = resources.as_ref();
        let mut records = Vec::new();
        if let Err(e) = each_operator(doc, OpTarget::Stream(id), &mut |record| {
            records.push(record);
            true
        }) {
            self.out.refuse(
                &format!("unreadable uncalled stream ({})", e.kind.code()),
                place,
            );
            return Ok(());
        }
        let [gray, rgb, cmyk, other] = self.device.clone();
        let defaults = [&b"DefaultGray"[..], b"DefaultRGB", b"DefaultCMYK"].map(|key| {
            let value = resources.and_then(|r| lookup(r, key))?;
            Some(self.space_of(value.object()?))
        });
        let res = |category: Category, name: &[u8]| -> Option<ifpdf_model::Value> {
            resources?.lookup(category, name).ok()?.value
        };
        let mut lex = lex;
        let mut stack: Vec<Lex> = Vec::new();
        let mut path: Option<Span> = None;
        let mut called: BTreeSet<ObjId> = BTreeSet::new();
        self.frames.push(Frame::new(true));
        for record in &records {
            if self.tick() == Flow::Stop {
                return Err(Error::new(code::LIMIT, "work limit exceeded"));
            }
            let name = record.name.as_slice();
            let span = record.span;
            let operand = record.operands.first().and_then(Object::as_name);
            let numbers = || -> Arc<[f64]> {
                record
                    .operands
                    .iter()
                    .filter_map(|o| number(o).map(f64::from))
                    .collect()
            };
            self.on_op(name, span);
            match name {
                b"q" => stack.push(lex.clone()),
                b"Q" => {
                    if let Some(saved) = stack.pop() {
                        lex = saved;
                    }
                }
                b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K" => {
                    let space = match name {
                        b"g" | b"G" => &gray,
                        b"rg" | b"RG" => &rgb,
                        _ => &cmyk,
                    };
                    *lex.ink(name) = Owned {
                        space: space.clone(),
                        components: numbers(),
                        set_by: Some(span),
                    };
                }
                b"cs" | b"CS" => {
                    let space = match operand {
                        Some(b"DeviceGray") => gray.clone(),
                        Some(b"DeviceRGB") => rgb.clone(),
                        Some(b"DeviceCMYK") => cmyk.clone(),
                        Some(b"Pattern") | None => other.clone(),
                        Some(n) => match res(Category::ColorSpace, n) {
                            Some(value) => value
                                .object()
                                .map_or_else(|| other.clone(), |o| self.space_of(o)),
                            None => other.clone(),
                        },
                    };
                    let components: Arc<[f64]> = space.initial().into();
                    *lex.ink(name) = Owned {
                        space,
                        components,
                        set_by: Some(span),
                    };
                }
                b"sc" | b"scn" | b"SC" | b"SCN" => {
                    let pattern = record.operands.last().and_then(Object::as_name).is_some();
                    let ink = lex.ink(name);
                    if pattern {
                        ink.space = other.clone();
                    }
                    ink.components = numbers();
                    ink.set_by = Some(span);
                }
                b"gs" => {
                    if let Some(d) = operand
                        .and_then(|n| res(Category::ExtGState, n))
                        .and_then(|v| v.dict().cloned())
                    {
                        let value = |key: &[u8]| {
                            d.get(key)
                                .and_then(|v| ifpdf_content::edit::resolve(doc, v).ok().flatten())
                        };
                        let flag = |key: &[u8]| match value(key) {
                            Some(Object::Bool(b)) => Some(b),
                            _ => None,
                        };
                        // Табл. 57: `OP` — обводка и, без `op`, заливка.
                        if let Some(op) = flag(b"OP") {
                            lex.op_stroke = op;
                            if d.get(b"op").is_none() {
                                lex.op_fill = op;
                            }
                        }
                        if let Some(op) = flag(b"op") {
                            lex.op_fill = op;
                        }
                        if let Some(mode) = value(b"OPM").as_ref().and_then(Object::as_int) {
                            lex.opm = mode == 1;
                        }
                    }
                }
                b"Tr" => {
                    if let Some(mode) = record
                        .operands
                        .first()
                        .and_then(Object::as_int)
                        .and_then(|m| u8::try_from(m).ok())
                        .filter(|m| *m <= 7)
                    {
                        lex.tr = mode;
                    }
                }
                b"Tf" => {
                    lex.type3 = operand
                        .and_then(|n| res(Category::Font, n))
                        .and_then(|v| v.dict().and_then(|d| d.get(b"Subtype")).cloned())
                        .is_some_and(|s| s.as_name() == Some(b"Type3"));
                }
                b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {
                    path.get_or_insert(span);
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                    let at = path.take().unwrap_or(span);
                    let vector = self.options.vector;
                    if matches!(name, b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*") {
                        self.lex_used(0, false, vector, &lex, &defaults, resources, at);
                    }
                    if matches!(name, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*") {
                        self.lex_used(1, false, vector, &lex, &defaults, resources, at);
                    }
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    let enabled = self.options.text && !lex.type3;
                    if matches!(lex.tr, 0 | 2 | 4 | 6) {
                        self.lex_used(0, true, enabled, &lex, &defaults, resources, span);
                    }
                    if matches!(lex.tr, 1 | 2 | 5 | 6) {
                        self.lex_used(1, true, enabled, &lex, &defaults, resources, span);
                    }
                }
                // Встроенное изображение (трафарет — цветом заливки) кончает серию заливки.
                b"BI" => self.close(0, span.from),
                b"Do" => {
                    if let Some(form) = operand
                        .and_then(|n| res(Category::XObject, n))
                        .and_then(|v| v.id())
                        .filter(|f| crate::lexical::is_form(doc, *f))
                    {
                        called.insert(form);
                        self.walk(form, lex.clone(), resources, depth + 1, limits)?;
                    }
                }
                _ => {}
            }
        }
        self.frames.pop();
        for form in crate::lexical::resource_forms(doc, id) {
            if !called.contains(&form) && !self.entered.contains(&form) {
                self.root(form, resources, depth + 1, limits)?;
            }
        }
        Ok(())
    }
}

/// Потоки записи `/AP` `key`: поток или словарь состояний.
fn appearance_streams(doc: &Document, ap: &Dict, key: &[u8]) -> Vec<ObjId> {
    let Some(entry) = ap.get(key) else {
        return Vec::new();
    };
    if let Some(id) = entry.as_ref_id()
        && doc
            .get(id)
            .ok()
            .flatten()
            .is_some_and(|p| matches!(p.body, Body::Stream(_)))
    {
        return vec![id];
    }
    let Some(states) = resolve_dict(doc, entry).ok().flatten() else {
        return Vec::new();
    };
    let mut ids: Vec<ObjId> = states.iter().filter_map(|(_, v)| v.as_ref_id()).collect();
    ids.sort();
    ids
}

/// Проход шага без перевода (P — выходной профиль `sources`).
pub(crate) fn pass_alone(
    doc: &Document,
    options: &BlackPaint,
    limits: &Limits,
) -> Result<Collected, Error> {
    let p: Arc<[u8]> = transform_api::output(&options.sources).to_vec().into();
    let interpreter = ifpdf_content::Interpreter::new(
        doc,
        ifpdf_content::Options {
            annotations: true,
            ..ifpdf_content::Options::default()
        },
    )?
    .value;
    let mut black = Black::new(doc, options, p, limits.work);
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page?;
        black.start();
        interpreter.run(&page, &mut black)?;
        if black.stopped {
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
    }
    black.uncalled(limits)?;
    Ok(black.out)
}

/// Отказ шага: `transform.context` с местами.
pub(crate) fn refusal(out: &Collected) -> Result<(), Error> {
    if out.refusals.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = out.refusals.keys().map(String::as_str).collect();
    let places = out.refusals.values().flatten().cloned();
    Err(Error::new(code::CONTEXT, names.join("; ")).with_places(places))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_not_l1() {
        // Т8: квадрат по a*, b* с центром в нейтрали; граница L* включительно.
        assert_eq!(shade([90.0, 0.0, 0.0], 90.0, 3.0), Shade::White);
        assert_eq!(shade([89.999, 0.0, 0.0], 90.0, 3.0), Shade::Black);
        assert_eq!(shade([95.0, -2.5161, 2.2936], 90.0, 3.0), Shade::White);
        assert_eq!(shade([95.0, -3.1988, 0.0015], 90.0, 3.0), Shade::Black);
        assert_eq!(shade([95.0, 0.0, 0.0], 101.0, 3.0), Shade::Black);
        assert_eq!(shade([95.0, 0.0, 0.0], 90.0, -1.0), Shade::Black);
    }

    #[test]
    fn last_token_reads_operator() {
        assert_eq!(last_token(b"0.5 0 0 sc"), b"sc");
        assert_eq!(last_token(b"/CS0 cs\n"), b"cs");
        assert_eq!(last_token(b"[/a]rg"), b"rg");
    }
}
