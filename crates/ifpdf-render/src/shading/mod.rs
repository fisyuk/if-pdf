//! Шейдинги (бриф S1-19; `docs/research/26_gs_shading_rules.md`): разбор словаря (§2),
//! область и прямоугольник заливки (§3), цвет (§4.1, Р5), деление патча (§6), осевой
//! (§7) и радиальный (§8) шейдинг; `sh` и заливка паттерном-шейдингом; жалобы gs —
//! отказ (Р8), ветки без правила — «R9 приближённо» (Р11).

mod axial;
mod color;
mod fill;
mod func;
mod mesh;
mod num;
mod patch;
mod radial;

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::function::Function;
use ifpdf_color::{Painted, intent_of};
use ifpdf_content::{ColorSpace, Feature, FillRule, GState, Paint, PatternRef, Segment, Src};
use ifpdf_model::{Document, Object, Value};
use ifpdf_raster::clip::clip;
use ifpdf_raster::{Area, Coverage, Fill, Path, PixelRect, Rule};

pub use patch::SHADE_DEPTH;

use crate::Error;
use crate::census::Refused;
use crate::device::Device;
use color::{Colors, Funcs};
use fill::Canvas;
use patch::Filler;

/// Шейдинги страницы: пространства `sh` по адресу, отказы и предупреждения.
#[derive(Default)]
pub(crate) struct Page {
    /// Пространство события `sh` — по адресу его `ColorSpace` в кеше прогона (живёт
    /// весь прогон): у перевода цвета кеш по адресу `Arc`.
    spaces: BTreeMap<usize, Arc<ColorSpace>>,
    /// Жалобы gs (Р8): виды для отказа и `pdf.gs_repair`.
    pub(crate) repairs: Vec<String>,
    /// Ветки Р11 в обычном режиме.
    pub(crate) refused: Vec<Refused>,
    /// Предупреждения: код и текст.
    pub(crate) warnings: Vec<(&'static str, String)>,
    /// Кусков за страницу (`shade_pieces`).
    pub(crate) pieces: u64,
    /// Ветки Р11, нарисованные «черновиком»: вид и счёт.
    approx: BTreeMap<String, u64>,
    /// Распакованные сетки страницы (Р13).
    meshes: Meshes,
}

/// Записей кеша сеток страницы и их байтов (Р13; запись больше бюджета не кешируется).
const MESH_ENTRIES: usize = 16;
const MESH_BYTES: u64 = 64 << 20;

/// Кеш распакованных потоков сеток страницы (Р13): ключ — диапазон данных потока в
/// файле (у каждого потока свой), вытеснение — давно не нужных по счётчику обращений
/// (детерминировано), память — в оценке страницы ([`Page::memory`]).
#[derive(Default)]
struct Meshes {
    entries: Vec<(std::ops::Range<usize>, Arc<Vec<u8>>, u64)>,
    tick: u64,
    memory: u64,
}

impl Meshes {
    fn get(&mut self, key: &std::ops::Range<usize>) -> Option<Arc<Vec<u8>>> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.iter_mut().find(|e| e.0 == *key)?;
        entry.2 = tick;
        Some(Arc::clone(&entry.1))
    }

    fn insert(&mut self, key: std::ops::Range<usize>, data: Arc<Vec<u8>>) {
        let size = data.len() as u64;
        if size > MESH_BYTES {
            return;
        }
        self.tick += 1;
        self.memory += size;
        self.entries.push((key, data, self.tick));
        while self.entries.len() > MESH_ENTRIES || self.memory > MESH_BYTES {
            let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.2)
                .map(|(i, _)| i)
            else {
                break;
            };
            let old = self.entries.swap_remove(oldest);
            self.memory -= old.1.len() as u64;
        }
    }
}

impl Page {
    /// Память шейдингов страницы: кеш распакованных сеток (Р13).
    pub(crate) fn memory(&self) -> u64 {
        self.meshes.memory
    }

    fn space(&mut self, space: &ColorSpace) -> Arc<ColorSpace> {
        let key = std::ptr::from_ref(space) as usize;
        Arc::clone(
            self.spaces
                .entry(key)
                .or_insert_with(|| Arc::new(space.clone())),
        )
    }

    fn repair(&mut self, kind: String) {
        if !self.repairs.contains(&kind) {
            self.repairs.push(kind);
        }
    }

    fn warn(&mut self, code: &'static str, text: String) {
        if !self.warnings.iter().any(|(c, t)| *c == code && *t == text) {
            self.warnings.push((code, text));
        }
    }

    /// Предупреждения к выдаче (с ветками Р11 «черновика»).
    pub(crate) fn take_warnings(&mut self) -> Vec<(&'static str, String)> {
        let mut out = std::mem::take(&mut self.warnings);
        for (kind, count) in std::mem::take(&mut self.approx) {
            out.push((
                "render.shade_approx",
                format!("'draft': a shading without a gs rule ({kind}) is drawn by the nearest rule, {count} times"),
            ));
        }
        out
    }
}

/// Что и где рисуется.
struct Target<'s> {
    region: Arc<Area>,
    /// Пространство шейдинга → устройство (`f32`, цепочка gs).
    matrix: [f32; 6],
    /// Та же матрица целиком: тип 1 приставляет к ней свою `/Matrix` (§9 п. 1).
    full: ifpdf_content::Matrix,
    background: bool,
    smoothness: Option<f64>,
    flatness: f64,
    overprint: bool,
    state: &'s GState<'s>,
    /// Основа состояния шейдинга — источник намерения: у `sh` — текущее состояние
    /// (постановление 2 S1-73), у узора-шейдинга — начало кадра, где узор поставлен цветом
    /// ([`PatternRef::start`]; ISO 32000-2 §8.7.4.1 табл. 75, §11.6.7; бриф S1-73 П1, Т3).
    base: &'s GState<'s>,
    /// Заливка узором-шейдингом (у `sh` — нет): запись «по стандарту» в группе шейдинга
    /// компоновщика, если gs там рисует иначе — теряет оверпринт или режет рамкой группы
    /// `frame` то, что рисует сам шейдинг (`research/27` §18.4 п. 2, §18.5).
    pattern: bool,
    frame: Option<PixelRect>,
    /// `sh` в ячейке узора-плитки осевой решётки — растр ячейки (С3 ревью диффа посадки 3).
    cell: Option<Cell>,
    /// Рамка раскладки `R` (§3.2) вместо внешней рамки области: у обводки текста
    /// узором-шейдингом — область всего показа, хотя красится она по глифу (бриф S1-73
    /// П2, замер `measurements.md`, «П2, шаг 1»).
    layout: Option<PixelRect>,
    /// Узор красит обводку: под компоновщиком альфа `CA` и флаг `OP` (бриф S1-73 П2, Т4).
    stroke: bool,
}

/// Растр ячейки узора-плитки для `sh` (бриф S1-49, посадка 3, правило 3; С3 ревью диффа):
/// gs рисует ячейку один раз в своём растре и кладёт его плитками — шейдинг в ячейке
/// строится в координатах растра (матрица без сдвига, `R` — обтравка ячейки ∩ рамка
/// плитки, а не область рисования узором), пиксели пишутся целым сдвигом плитки с маской
/// области. Так у всех плиток одна раскладка шейдинга, и обрезанная краем области плитка
/// не строит его заново по своему остатку.
struct Cell {
    /// Обтравка ячейки ∩ рамка плитки — на устройстве.
    area: Arc<Area>,
    /// Начало растра ячейки на устройстве ([`Device::offset`]).
    shift: (i32, i32),
}

/// Матрица шейдинга со сдвигом плитки узора на целое число пикселей (бриф S1-49, посадка
/// 3, правило 3): прибавка к переносу — точная в `f64`, во `f32` — с округлением при
/// |X| ≥ 2¹⁵ px. Так — заливка узором-шейдингом в ячейке и `sh` в ячейке неосевой
/// решётки; `sh` в ячейке осевой — растром ячейки ([`Cell`]).
fn shifted(matrix: &ifpdf_content::Matrix, offset: (i32, i32)) -> ifpdf_content::Matrix {
    if offset == (0, 0) {
        return *matrix;
    }
    let (dx, dy) = (f64::from(offset.0), f64::from(offset.1));
    let mut out = *matrix;
    out.exact[4] += dx;
    out.exact[5] += dy;
    out.gs[4] = (f64::from(out.gs[4]) + dx) as f32;
    out.gs[5] = (f64::from(out.gs[5]) + dy) as f32;
    out
}

/// `sh` (§3.1): область — текущая обтравка, матрица — CTM, `Background` не рисуется.
pub(crate) fn sh(
    dev: &mut Device<'_>,
    paint: &Paint<'_>,
    shading: &Value,
    space: &ColorSpace,
) -> Result<(), Error> {
    let state = paint.state;
    let area = dev.area(&state.clip)?;
    let area = dev.glyph_cut(area);
    if area.is_empty() {
        return Ok(());
    }
    let space = dev.shading.space(space);
    let cell = match dev.tile_cell() {
        Some(rect) => {
            let over = dev.area_over(&state.clip, Arc::new(Area::Rect(rect)))?;
            Some(Cell {
                area: dev.glyph_cut(over),
                shift: dev.offset(),
            })
        }
        None => None,
    };
    let full = if cell.is_some() {
        state.ctm
    } else {
        shifted(&state.ctm, dev.offset())
    };
    let target = Target {
        region: area,
        matrix: full.gs,
        full,
        background: false,
        smoothness: state.smoothness,
        flatness: state.flatness,
        overprint: state.overprint.fill,
        state,
        base: state,
        pattern: false,
        frame: None,
        cell,
        layout: None,
        stroke: false,
    };
    draw(dev, &target, shading, space)
}

/// Заливка путём цветом-паттерном типа 2 (§3.4): область — путь (покрытие как у
/// сплошной заливки) ∩ обтравка; матрица — `/Matrix` паттерна × `base`.
pub(crate) fn pattern_fill(
    dev: &mut Device<'_>,
    path: &ifpdf_content::Path,
    rule: FillRule,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
) -> Result<(), Error> {
    if pattern.shading.is_none() {
        return Ok(());
    }
    match pattern_fill_area(dev, path, rule, state)? {
        Some((runs, frame)) => pattern_framed(dev, runs, state, pattern, false, frame, None),
        None => Ok(()),
    }
}

/// Area of [`pattern_fill`]: the pixels of the path ∩ the clip and the gs shading group
/// frame (`research/27` §18.5); `None` — nothing to paint. The fill part of `B` by a
/// shading pattern under transparency takes it too (brief S1-85, R2).
pub(crate) fn pattern_fill_area(
    dev: &mut Device<'_>,
    path: &ifpdf_content::Path,
    rule: FillRule,
    state: &GState<'_>,
) -> Result<Option<(ifpdf_raster::Runs, Option<PixelRect>)>, Error> {
    let area = dev.area(&state.clip)?;
    let area = dev.glyph_cut(area);
    if area.is_empty() {
        return Ok(None);
    }
    let raster = crate::device::raster_path(&path.segments, state.ctm.gs, dev.offset());
    if raster.beyond_fixed() {
        dev.mark_far();
    }
    let limits = dev.raster_limits();
    let fill = Fill {
        rule: match rule {
            FillRule::NonZero => Rule::NonZero,
            FillRule::EvenOdd => Rule::EvenOdd,
        },
        coverage: Coverage::AnyPart,
        variant: ifpdf_raster::Variant::Opaque,
        flatness: state.flatness,
        clip: &area,
        frame: dev.frame(),
        limits: &limits,
    };
    let (runs, work) = ifpdf_raster::fill(&raster, &fill).map_err(|e| dev.raster_error(e))?;
    dev.account(&work)?;
    if runs.is_empty() {
        return Ok(None);
    }
    // Рамка группы шейдинга gs у заливки узором (S1-20, шаг 5г) — по пути и обтравке.
    let frame = gs_frame(&path.segments, state.ctm.gs, dev.offset(), &area);
    Ok(Some((runs, frame)))
}

/// The fill part of `B` by a shading pattern on its area `runs` with the shading group
/// frame `frame` ([`pattern_fill_area`]; brief S1-85, R2).
pub(crate) fn pattern_fill_on(
    dev: &mut Device<'_>,
    runs: ifpdf_raster::Runs,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    frame: Option<PixelRect>,
) -> Result<(), Error> {
    pattern_framed(dev, runs, state, pattern, false, frame, None)
}

/// Паттерн-шейдинг на готовой области `runs` (пиксели заливки или обводки, уже ∩
/// обтравка): §3.4 — матрица паттерна, его `/ExtGState`, `Background`; `overprint` —
/// флаг рисования (`op` у заливки, `OP` у обводки; OPM 0, §10.3).
pub(crate) fn pattern_area(
    dev: &mut Device<'_>,
    runs: ifpdf_raster::Runs,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    stroke: bool,
) -> Result<(), Error> {
    pattern_framed(dev, runs, state, pattern, stroke, None, None)
}

/// [`pattern_area`] с рамкой раскладки `layout` (`R`, §3.2) вместо внешней рамки `runs`:
/// обводка текста узором-шейдингом — `R` всего показа (бриф S1-73 П2).
pub(crate) fn pattern_area_laid(
    dev: &mut Device<'_>,
    runs: ifpdf_raster::Runs,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    stroke: bool,
    layout: PixelRect,
) -> Result<(), Error> {
    pattern_framed(dev, runs, state, pattern, stroke, None, Some(layout))
}

/// [`pattern_area`] с рамкой группы шейдинга gs `frame` у заливки узором под
/// компоновщиком (`research/27` §18.5; S1-20, шаг 5г); у обводки рамка — по точкам с
/// выносом, отрезков не режет (бриф S1-73 П2, Т4): `None`. `stroke` — узор красит
/// обводку: флаг `OP` вместо `op`, под компоновщиком альфа `CA`.
fn pattern_framed(
    dev: &mut Device<'_>,
    runs: ifpdf_raster::Runs,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    stroke: bool,
    frame: Option<PixelRect>,
    layout: Option<PixelRect>,
) -> Result<(), Error> {
    let overprint = if stroke {
        state.overprint.stroke
    } else {
        state.overprint.fill
    };
    let Some((space, _)) = pattern.shading.clone() else {
        return Ok(());
    };
    let doc = dev.doc;
    if runs.is_empty() {
        return Ok(());
    }
    let value = &pattern.pattern;
    let Some(shading) = resolve(doc, value.key(b"Shading"))? else {
        return Ok(());
    };
    let matrix = match numbers(doc, value, b"Matrix")? {
        Some(Ok(m)) if m.len() == 6 => {
            let exact: Vec<f64> = m.iter().map(|n| n.0).collect();
            let gs: Vec<f64> = m.iter().map(|n| n.1).collect();
            ifpdf_content::Matrix::read(
                <[f64; 6]>::try_from(exact.as_slice()).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
                <[f64; 6]>::try_from(gs.as_slice()).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            )
        }
        _ => ifpdf_content::Matrix::IDENTITY,
    };
    let matrix = shifted(&matrix.then(&pattern.base), dev.offset());
    // Основа — начало кадра, где узор поставлен цветом; поверх неё — `/ExtGState` узора
    // (ISO 32000-2 §8.7.4.1 табл. 75, §11.6.7; бриф S1-73 П1, Т3): `/SM`, `/FL` из него,
    // иначе — из начала (до П1 — «нет» и 1,0); намерение — из начала (`/RI` вне белого
    // списка). `/FL` §11.6.7 исключает (параметр рисования пути); прежним осталось только
    // чтение `/FL` из `/ExtGState` узора, значение по умолчанию — из начала кадра.
    let base: &GState<'_> = &pattern.start;
    let ext = resolve(doc, value.key(b"ExtGState"))?;
    // Белый список ключей (бриф S1-28 Р5): прочие — `NotReady`, в «черновике» не действуют.
    if let Some(ext) = &ext {
        let (bad, tr_default) = pattern_ext_keys(doc, ext)?;
        if tr_default {
            dev.shading.warn("pdf.content", TR_DEFAULT.into());
        }
        if !bad.is_empty() {
            if !dev.draft() {
                let kind = number_key(doc, &shading, b"ShadingType")?.map_or(2, |v| v as u8);
                for key in bad {
                    dev.shading.refused.push(Refused {
                        task: PATTERN_EXT,
                        feature: feature(kind),
                        kind: key,
                    });
                }
                return Ok(());
            }
            for key in bad {
                *dev.shading.approx.entry(key).or_insert(0) += 1;
            }
        }
    }
    let smoothness = match &ext {
        Some(ext) => number_key(doc, ext, b"SM")?,
        None => None,
    }
    .or(base.smoothness);
    // Как `/SM` в `gs` (Р7): вне [0, 1] стандарт нарушен, gs молчит — число как есть.
    if smoothness.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
        dev.shading.warn(
            "pdf.content",
            "/SM in the /ExtGState of a pattern is outside [0, 1] (ISO 32000-1 §10.6.3): as gs does, the number as it is; the effective value is at least 1/255"
                .into(),
        );
    }
    let flatness = match &ext {
        Some(ext) => number_key(doc, ext, b"FL")?,
        None => None,
    }
    .unwrap_or(base.flatness);
    let target = Target {
        region: Arc::new(Area::Runs(runs)),
        matrix: matrix.gs,
        full: matrix,
        background: true,
        smoothness,
        flatness,
        overprint,
        state,
        base,
        pattern: true,
        frame,
        cell: None,
        layout,
        stroke,
    };
    draw(dev, &target, &shading, space)
}

/// Рамка группы шейдинга gs у заливки узором (`research/27` §18.5): (рамка обтравки
/// `area`, целая) ∩ (рамка всех точек пути, с контрольными, в 1/256 пикселя после CTM),
/// каждая сторона — к ближайшему целому, половина вниз (`⌊(X + 127)/256⌋`); что шейдинг
/// (и фон `/Background`) рисует вне неё, gs не рисует. Стандарт рамки не знает.
fn gs_frame(
    segments: &[Segment],
    ctm: [f32; 6],
    offset: (i32, i32),
    area: &Area,
) -> Option<PixelRect> {
    let mut points: Vec<(f64, f64)> = Vec::new();
    for segment in segments {
        match *segment {
            Segment::Move(x, y) | Segment::Line(x, y) => points.push((x, y)),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => {
                points.extend([(x1, y1), (x2, y2), (x3, y3)]);
            }
            Segment::Rect(x, y, w, h) => {
                points.extend([(x, y), (x + w, y), (x + w, y + h), (x, y + h)]);
            }
            Segment::Close => {}
        }
    }
    let mut fixed = points.iter().map(|&(x, y)| {
        let (dx, dy) = ifpdf_raster::device_point(&ctm, x, y);
        let (dx, dy) = (dx + f64::from(offset.0), dy + f64::from(offset.1));
        (
            i64::from(ifpdf_raster::to_fixed(dx)),
            i64::from(ifpdf_raster::to_fixed(dy)),
        )
    });
    let first = fixed.next()?;
    let [mut x0, mut y0, mut x1, mut y1] = [first.0, first.1, first.0, first.1];
    for (x, y) in fixed {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let clip = area.outer();
    let x0 = x0.max(i64::from(clip.x0) * 256);
    let y0 = y0.max(i64::from(clip.y0) * 256);
    let x1 = x1.min(i64::from(clip.x1) * 256);
    let y1 = y1.min(i64::from(clip.y1) * 256);
    let round = |v: i64| {
        (v + 127)
            .div_euclid(256)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    };
    Some(PixelRect {
        x0: round(x0),
        y0: round(y0),
        x1: round(x1),
        y1: round(y1),
    })
}

/// Метка отказа: ключ `/ExtGState` паттерна вне белого списка (бриф S1-28 Р5).
const PATTERN_EXT: &str = "R9 ExtGState of a pattern";

/// Текст `pdf.content`: `/TR /Default` в `/ExtGState` паттерна.
const TR_DEFAULT: &str = "/TR /Default in the /ExtGState of a pattern: Default is allowed only for /TR2 (ISO 32000-1 Table 58); as gs does, as without the key";

/// Ключи `/ExtGState` паттерна-шейдинга вне белого списка (бриф S1-28 Р5) по порядку
/// словаря и признак `/TR /Default`. Белый список: `/Type`; `/SM`, `/FL`; `/BM`, `/CA`,
/// `/ca`, `/SMask` (их разбирает компоновщик); `/TR /Identity`, `/TR /Default`,
/// `/TR2 /Identity`, `/TR2 /Default` (замер gs: как без ключа, `measurements.md` §4, §5).
fn pattern_ext_keys(doc: &Document, ext: &Value) -> Result<(Vec<String>, bool), Error> {
    let Some(dict) = ext.dict() else {
        return Ok((Vec::new(), false));
    };
    let mut bad = Vec::new();
    let mut tr_default = false;
    for (key, _) in dict.iter() {
        let key = key.as_bytes();
        let name = match resolve(doc, ext.key(key))?.as_ref().and_then(Value::object) {
            Some(Object::Name(n)) => Some(n.as_bytes().to_vec()),
            _ => None,
        };
        let allowed = match key {
            b"Type" | b"SM" | b"FL" | b"BM" | b"CA" | b"ca" | b"SMask" => true,
            b"TR" => match name.as_deref() {
                Some(b"Identity") => true,
                Some(b"Default") => {
                    tr_default = true;
                    true
                }
                _ => false,
            },
            b"TR2" => matches!(name.as_deref(), Some(b"Identity" | b"Default")),
            _ => false,
        };
        if !allowed {
            bad.push(String::from_utf8_lossy(key).into_owned());
        }
    }
    Ok((bad, tr_default))
}

/// Признак типа шейдинга.
fn feature(kind: u8) -> Feature {
    match kind {
        1 => Feature::ShadingFunction,
        2 => Feature::ShadingAxial,
        3 => Feature::ShadingRadial,
        4 => Feature::ShadingFreeForm,
        5 => Feature::ShadingLattice,
        6 => Feature::ShadingCoons,
        _ => Feature::ShadingTensor,
    }
}

/// Что рисует шейдинг: тип и его разобранные числа.
enum Geometry {
    /// Ничего не рисуется (как gs; `pdf.content` уже записано).
    Nothing,
    Functional(func::Functional),
    Axial(axial::Axial),
    Radial(radial::Radial),
    Mesh(mesh::Mesh),
}

/// Разобранный словарь (§2).
struct Parsed {
    kind: u8,
    geometry: Geometry,
    funcs: Funcs,
    bbox: Option<[f64; 4]>,
    /// `Background` (у Indexed — индекс); `Err` — неверный: шейдинг не рисуется
    /// ([`background`]).
    background: Result<Option<Vec<f32>>, ()>,
}

fn draw(
    dev: &mut Device<'_>,
    t: &Target<'_>,
    value: &Value,
    space: Arc<ColorSpace>,
) -> Result<(), Error> {
    let doc = dev.doc;
    let Some(kind) = number_key(doc, value, b"ShadingType")?.map(|k| k as u8) else {
        return Ok(());
    };
    if !(1..=7).contains(&kind) {
        return Ok(());
    }
    if dev.converter.is_none() {
        return Ok(());
    }
    // Indexed у типов 1–3 (ISO 32000-1 §8.7.4.5.2–8.7.4.5.4: «shall not be used») —
    // битый вход; gs рисует его молча (`measurements.md` §16, замер Indexed): жалоба,
    // как Р8 (решение координатора по ревью диффа части 2, п. 2). У сеток 4–7 — индекс
    // в данных, цвет вершины — из таблицы базы (§10.2); дальше шейдинг идёт в базе.
    let mut palette = None;
    let mut space = space;
    if let ColorSpace::Indexed {
        base,
        hival,
        lookup,
    } = &*space
    {
        if kind <= 3 {
            dev.shading.repair(format!(
                "shading: Indexed for type {kind} (ISO 32000-1 §8.7.4.5)"
            ));
            return Ok(());
        }
        let Some(conv) = dev.converter.as_mut() else {
            return Ok(());
        };
        // Короткая таблица — жалоба gs перевода цвета (отказ; «черновик» — нули).
        let Some(table) = conv.indexed_table(base, *hival, lookup)? else {
            return Ok(());
        };
        palette = Some(mesh::Palette {
            table,
            width: base.components(),
            hival: *hival,
            raw: false,
        });
        space = Arc::new((**base).clone());
    }
    let n = space.components();
    let index = palette.is_some();
    let parsed = match parse(dev, value, kind, n, index)? {
        Ok(parsed) => parsed,
        Err(kind) => {
            dev.shading.repair(format!("shading: {kind}"));
            return Ok(());
        }
    };
    // Неверный `Background` — шейдинг не рисуется, как gs (молча; Р7: неправильный файл —
    // `pdf.content`).
    let Ok(background) = parsed.background.clone() else {
        dev.shading.warn(
            "pdf.content",
            "invalid /Background of a shading (ISO 32000-1 Table 78): as gs does, the shading is not drawn"
                .into(),
        );
        return Ok(());
    };

    // Область ∩ `BBox` (§3.3, §19.5): углы — в `fixed` правилом точек шейдинга §1.1
    // (усечение каждого слагаемого, не округление точек пути), путь из них — в
    // единичной матрице устройства; обтравка «любая часть»; переполнение `fixed` — без
    // `BBox`.
    // В ячейке узора-плитки ([`Cell`]) матрица — в растре ячейки, область — на
    // устройстве: путь `BBox` — со сдвигом растра (целым, точно в `fixed`).
    let shift = t.cell.as_ref().map_or((0, 0), |c| c.shift);
    let mut region = Arc::clone(&t.region);
    let mut cell = t.cell.as_ref().map(|c| Arc::clone(&c.area));
    if let Some([x0, y0, x1, y1]) = parsed.bbox {
        let corners =
            [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| num::to_fixed(&t.matrix, x, y));
        if let [Some(a), Some(b), Some(c), Some(d)] = corners {
            let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            let px = |v: i64| v as f64 / 256.0 + f64::from(shift.0);
            let py = |v: i64| v as f64 / 256.0 + f64::from(shift.1);
            path.move_to(px(a.x), py(a.y));
            path.line_to(px(b.x), py(b.y));
            path.line_to(px(c.x), py(c.y));
            path.line_to(px(d.x), py(d.y));
            path.close();
            for slot in [Some(&mut region), cell.as_mut()].into_iter().flatten() {
                let limits = dev.raster_limits();
                let result = clip(slot, &path, Rule::NonZero, t.flatness, dev.frame(), &limits)
                    .map_err(|e| dev.raster_error(e))?;
                if let Some((area, work)) = result {
                    dev.account(&work)?;
                    *slot = Arc::new(area);
                }
            }
        }
    }
    if region.is_empty() {
        return Ok(());
    }
    // `R` (§3.2): внешняя рамка области ∩ страница. В ячейке узора-плитки раскладка
    // шейдинга — по `R` растра ячейки (рамка обтравки ячейки ∩ рамка плитки, без
    // страницы), рисуются строки области — оба в координатах растра.
    let outer = t.layout.unwrap_or_else(|| region.outer());
    let page = PixelRect {
        x0: outer.x0.max(0),
        y0: outer.y0.max(0),
        x1: outer.x1.min(dev.width as i32),
        y1: outer.y1.min(dev.height as i32),
    };
    if page.is_empty() {
        return Ok(());
    }
    let back = |p: PixelRect| PixelRect {
        x0: p.x0.saturating_sub(shift.0),
        y0: p.y0.saturating_sub(shift.1),
        x1: p.x1.saturating_sub(shift.0),
        y1: p.y1.saturating_sub(shift.1),
    };
    let (laid, r) = match &cell {
        Some(cell) => (back(cell.outer()), back(page)),
        None => (page, page),
    };
    let Some(inverse) = num::Inverse::of(&t.matrix) else {
        return Ok(());
    };
    let rect_user = inverse.rect(
        f64::from(laid.x0),
        f64::from(laid.y0),
        f64::from(laid.x1),
        f64::from(laid.y1),
    );
    let intent = intent_of(&t.base.intent);
    let draft = dev.draft();
    let planes = dev.ink_planes();
    let Some(conv) = dev.converter.as_mut() else {
        return Ok(());
    };
    // Маска рисуемых пластин (OPM 0, §10.3; флаг `op`).
    let first = vec![0f32; n];
    let painted = conv.image(&space, &first, intent, t.overprint, 0, &mut dev.ink)?;
    match painted {
        Painted::Ink => {}
        Painted::Unready => {
            dev.unready.insert(crate::device::space_feature(&space));
            return Ok(());
        }
        Painted::Refused | Painted::Nothing | Painted::Cancelled => return Ok(()),
    }
    let drawn: Vec<bool> = (0..planes).map(|k| dev.ink.is_drawn(k)).collect();
    let shade = conv.shade_space(&space)?;
    let in_mask = matches!(conv.target(), ifpdf_color::Target::MaskGray);
    let limits = limits(doc, &space, n, shade.lab_profile())?;
    // Не готовы (ревью диффа S1-28, пп. 1–3): Lab с `/Range` не из 4 чисел (вход битый,
    // ISO 32000-1 §8.6.5.4; gs жалуется и шейдинг не рисует); ICCBased не на Lab с `/Range`
    // за [0, 1] в мягкой маске (свой ≠ gs двойника, `measurements.md` §14); у сетки
    // Indexed — база ICCBased на Lab (как у сплошной заливки S1-15) и база ICCBased с
    // `/Range`, не накрывающим [0, 1] (запись b/255 у gs не ограничивается, а перевод
    // вершины S1-15 зажимает её в `/Range`). «Черновик» — `/Range` по умолчанию, запись —
    // по области базы, с `render.shade_approx`.
    let icc = matches!(*space, ColorSpace::IccBased { .. }) && !shade.lab_profile();
    let icc_range = icc && limits.standard.iter().any(|&r| r != (0.0, 1.0));
    let icc_wide = icc && limits.standard.iter().any(|&(lo, hi)| lo < 0.0 || hi > 1.0);
    let icc_narrow = icc && limits.standard.iter().any(|&(lo, hi)| lo > 0.0 || hi < 1.0);
    let unready = if lab_range_broken(doc, &space)? {
        Some(LAB_BROKEN_RANGE)
    } else if icc_wide && in_mask {
        Some(ICC_WIDE_MASK)
    } else if palette.is_some() && shade.lab_profile() {
        Some(INDEXED_LAB_PROFILE)
    } else if palette.is_some() && icc_narrow {
        Some(INDEXED_ICC_NARROW)
    } else {
        None
    };
    if let Some(kind) = unready {
        if !draft {
            dev.shading.refused.push(Refused {
                task: "R9 approximate",
                feature: feature(parsed.kind),
                kind: kind.into(),
            });
            return Ok(());
        }
        *dev.shading.approx.entry(kind.into()).or_insert(0) += 1;
    }
    // Indexed у сеток (ревью диффа S1-28, п. 1; `docs/tasks/S1-28/measurements.md` §14):
    // gs берёт байт таблицы как значение компоненты базы, b/255, при любой базе. Lab — по
    // стандарту (ISO 32000-1 §8.6.6.3: байт — в `/Range` базы), `pdf.by_standard`; ICCBased
    // не на Lab с `/Range` шире [0, 1] (вход битый, §8.6.5.5) — как gs и как сплошная
    // заливка S1-15: запись b/255, `pdf.content`.
    if let Some(p) = palette.as_mut()
        && unready.is_none()
    {
        if matches!(*space, ColorSpace::Lab(_)) {
            dev.shading
                .warn(ifpdf_color::BY_STANDARD, INDEXED_LAB.into());
        } else if icc_range {
            p.raw = true;
            dev.shading.warn("pdf.content", INDEXED_ICC.into());
        }
    }
    // Indexed: фон — цвет таблицы по индексу; индекс — `trunc` первого числа, зажатый в
    // [0, hival] (замер, ревью диффа части 3, п. 7).
    let background = match (background, &palette) {
        (Some(b), Some(p)) => Some(mesh::palette_entry(
            p,
            b.first().copied().unwrap_or(0.0),
            &limits.standard,
        )),
        (b, _) => b,
    };
    // Ветка Р11 (б): «решётка» по видам (бриф S1-28 Р2).
    if let Some(kind) = parsed.funcs.not_ready(parsed.kind, t.background) {
        if !draft {
            dev.shading.refused.push(Refused {
                task: "R9 approximate",
                feature: feature(parsed.kind),
                kind: kind.into(),
            });
            return Ok(());
        }
        *dev.shading.approx.entry(kind.into()).or_insert(0) += 1;
    }
    // Компоновщик (бриф S1-20, шаг 5г; `research/27` §7.2, §7.4, §9.1): шейдинг —
    // объект верхнего буфера; группа (если нужна) — на `R`.
    let composed = dev.composing();
    if composed {
        if dev.glyph_collecting() {
            // Глиф Type 3 с кэшем копит форму без цвета (`d1`): шейдинга в ней gs не
            // рисует по-нашему — модели нет.
            dev.compose_unmodeled("shading in a Type 3 glyph with a cache (d1)");
            return Ok(());
        }
        let any_drawn = drawn.iter().any(|&d| d);
        if !dev.compose_shading_begin(
            t.state, &space, page, t.pattern, t.frame, any_drawn, t.stroke,
        )? {
            return Ok(());
        }
    }
    // Ряды решётки типа 5 (§11.4) — в пик памяти до чтения (с временной группой
    // компоновщика, если она открыта), сверх остатка — `Limit` (S1-19, Р13; ревью диффа
    // части 3, п. 1).
    if let Geometry::Mesh(m) = &parsed.geometry {
        let rows = mesh::lattice_memory(m);
        if rows > 0 {
            let need = dev.memory_now().saturating_add(rows);
            dev.spent.memory = dev.spent.memory.max(need);
            if need > dev.limits.memory {
                return close(
                    dev,
                    composed,
                    Err(Error::Limit {
                        what: "memory",
                        need,
                        limit: dev.limits.memory,
                    }),
                );
            }
        }
    }
    let Some(conv) = dev.converter.as_mut() else {
        return close(dev, composed, Ok(()));
    };
    let s = t.smoothness.unwrap_or(0.02).max(1.0 / 255.0);
    // §6.8: у осевого немонотонность единственного аргумента делит по v; у радиального
    // сдвиг ставит сам рисующий (вложенные окружности); у 1, 6, 7 — 0.
    let mono_shift = if parsed.kind == 2 { 1 } else { 0 };
    let funcs = parsed.funcs.clone();
    let colors = Colors::new(
        conv,
        Arc::clone(&space),
        shade,
        funcs,
        limits,
        s,
        intent,
        planes,
        mono_shift,
        match dev.target.bits() {
            crate::Bits::Eight => 255.0,
            crate::Bits::Sixteen => 65535.0,
        },
    );
    let left = dev.limits.pixels.saturating_sub(dev.spent.pixels);
    let (smooth, compose) = if composed {
        (false, dev.compose.as_mut())
    } else {
        (true, None)
    };
    let canvas = Canvas {
        target: &mut dev.target,
        region: &region,
        r,
        drawn,
        pixels: 0,
        left,
        smooth,
        // Источник «плавного цвета» (Р12): типы 1, 4, 5 — шейдинг, 6, 7 — патчи.
        source: match parsed.kind {
            1 | 4 | 5 => Some(crate::Smooth::Shade),
            6 | 7 => Some(crate::Smooth::Patch),
            _ => None,
        },
        error: None,
        limit: dev.limits.pixels,
        before: dev.spent.pixels,
        compose,
        row: Vec::new(),
        frame: None,
        outside: false,
        shift,
    };
    let fl = ifpdf_raster::flat_tolerance(t.flatness);
    let mut filler = Filler {
        canvas,
        colors,
        r: [
            i64::from(laid.x0) * 256,
            i64::from(laid.y0) * 256,
            i64::from(laid.x1) * 256,
            i64::from(laid.y1) * 256,
        ],
        fl,
        pieces: 0,
        piece_limit: dev.limits.shade_pieces.saturating_sub(dev.shading.pieces),
        pieces_before: dev.shading.pieces,
        error: None,
        far: false,
        gs_reading: None,
        by_standard: None,
        lists: patch::Lists::default(),
        nesting: Default::default(),
        inside: false,
        len_div: if parsed.kind == 1 {
            patch::len_div_function(s)
        } else {
            256
        },
        overlap: matches!(parsed.kind, 6 | 7),
    };
    // Рамка группы шейдинга gs у узора режет и фон (A3 `Ш-узор-фон-ca`).
    filler.canvas.frame = t.frame;
    // `Background` паттерна (§3.4): вся область цветом фона до шейдинга.
    if t.background
        && let Some(background) = &background
    {
        let cv = {
            let col = color::Col::direct(background.clone());
            filler.colors.solid(&col)
        };
        if !filler.stopped() {
            let r = filler.canvas.r;
            for row in r.y0..r.y1 {
                filler.canvas.solid_row(row, r.x0, r.x1, &cv);
            }
        }
    }
    let standard = false;
    let mut broken = None;
    match &parsed.geometry {
        Geometry::Nothing => {}
        Geometry::Functional(fs) => func::draw(&mut filler, fs, &t.full, rect_user),
        Geometry::Axial(a) => axial::draw(&mut filler, a, &t.matrix, rect_user, standard),
        Geometry::Radial(rd) => radial::draw(&mut filler, rd, &t.matrix, rect_user, standard),
        Geometry::Mesh(m) => broken = mesh::draw(&mut filler, m, &t.matrix, palette.as_ref()),
    }
    let pixels = filler.canvas.pixels;
    let pieces = filler.pieces;
    let far = filler.far;
    let gs_reading = filler.gs_reading;
    let by_standard = filler.by_standard;
    let canvas_error = filler.canvas.error.take();
    let error = filler.error.take();
    let color_error = filler.colors.error.take();
    let fault = filler.colors.fault;
    let refused = filler.colors.painted;
    let outside = filler.canvas.outside;
    let limited = filler.colors.limited;
    drop(filler);
    if composed && outside {
        dev.compose_shading_cut();
    }
    close(dev, composed, Ok(()))?;
    dev.spent.pixels = dev.spent.pixels.saturating_add(pixels);
    dev.shading.pieces = dev.shading.pieces.saturating_add(pieces);
    dev.spent.shade_pieces = dev.shading.pieces;
    if far {
        dev.mark_far();
    }
    if let Some(text) = gs_reading {
        dev.shading.warn("pdf.gs_reading", text.into());
    }
    if let Some(text) = by_standard {
        dev.shading.warn(ifpdf_color::BY_STANDARD, text.into());
    }
    if let Some(text) = limited {
        dev.shading.warn("pdf.gs_limit", text.into());
    }
    if let Some(error) = canvas_error.or(error).or(color_error) {
        return Err(error);
    }
    // Поток сетки нарушен (Р8): жалоба gs; нарисованное до нарушения — как gs.
    if let Some(kind) = broken {
        dev.shading.repair(format!("shading: {kind}"));
    }
    if let Some(fault) = fault {
        dev.shading
            .repair(format!("shading: function evaluation error: {fault}"));
    }
    if let Some(Painted::Unready) = refused {
        dev.unready.insert(crate::device::space_feature(&space));
    }
    Ok(())
}

/// Конец шейдинга в компоновщике: закрыть его временную группу; итог — `result`, если
/// закрытие прошло.
fn close(dev: &mut Device<'_>, composed: bool, result: Result<(), Error>) -> Result<(), Error> {
    if composed {
        dev.compose_image_end()?;
    }
    result
}

/// Вид отказа: Lab с `/Range` не из 4 чисел (ревью диффа S1-28, п. 2).
const LAB_BROKEN_RANGE: &str = "Lab with a broken /Range";

/// Вид отказа: ICCBased не на Lab с `/Range` за [0, 1] в мягкой маске (ревью диффа
/// S1-28, п. 3; `docs/tasks/S1-28/measurements.md` §14).
const ICC_WIDE_MASK: &str = "ICC with a Range outside [0, 1] in a soft mask";

/// Вид отказа: Indexed с базой ICCBased на Lab у сетки (ревью диффа S1-28, п. 1).
const INDEXED_LAB_PROFILE: &str = "Indexed with an ICCBased Lab base";

/// Вид отказа: Indexed с базой ICCBased, `/Range` которой не накрывает [0, 1], у сетки
/// (ревью диффа S1-28, п. 1).
const INDEXED_ICC_NARROW: &str = "Indexed with an ICCBased base: /Range is narrower than [0, 1]";

/// Текст `pdf.by_standard`: Indexed с базой Lab у сетки (ревью диффа S1-28, п. 1).
const INDEXED_LAB: &str = "by the standard (ISO 32000-1 §8.6.6.3), gs differs: Indexed with a Lab base for a mesh: the table byte goes into the /Range of the base; gs takes b/255 as the value of the Lab component";

/// Текст `pdf.content`: Indexed с базой ICCBased с `/Range` не [0, 1] у сетки (ревью диффа
/// S1-28, п. 1) — как у сплошной заливки S1-15.
const INDEXED_ICC: &str = "Indexed with an ICCBased base for a mesh: /Range is not by the profile (the standard requires them to match, ISO 32000-1 §8.6.5.5): as gs does, the entry b/255";

/// Текст `pdf.gs_limit`: Lab с `Range` a или b шире [−128, 127] (бриф S1-28 Р4).
const LAB_LIMIT: &str = "shading: Lab: a or b outside [−128, 127] are clamped to [−128, 127] (as the solid colour of S1-15; for a `Range` wider than ±128 gs wraps the 16-bit code, `research/26` §22.2 item 4)";

/// Текст `pdf.gs_limit`: ICCBased не на Lab с `Range` шире [0, 1] (бриф S1-28 Р4).
const ICC_LIMIT: &str = "shading: ICCBased: a value outside [0, 1] is clamped to [0, 1] (as the solid colour of S1-15; a `Range` wider than [0, 1] contradicts the profile, ISO 32000-1 §8.6.5.5; gs wraps the 16-bit code, `research/26` §22.2 item 4)";

/// Области компонент шейдинга (`research/26` §22.2 п. 1, бриф S1-28 Р4).
pub(crate) struct Limits {
    /// Ограничение (§4.1 п. 1): `Range` пространства; у Lab — в пересечении с
    /// [−128, 127], у ICCBased не на Lab — с [0, 1] (как зажим S1-15).
    pub(crate) clamp: Vec<(f32, f32)>,
    /// Нормировка (§6.2): `Range` словаря, как у gs.
    pub(crate) norm: Vec<(f32, f32)>,
    /// `Range` по стандарту (ISO 32000-1 §8.6.5.4, §8.6.5.5).
    pub(crate) standard: Vec<(f32, f32)>,
    /// Текст `pdf.gs_limit`, если ограничение уже стандарта сработало.
    pub(crate) text: &'static str,
}

/// Области компонент: ICCBased с профилем на Lab — всегда [0, 100], [−128, 127],
/// [−128, 127] (`Range` словаря не действует, молча — повторное ревью, решение 9).
fn limits(
    doc: &Document,
    space: &ColorSpace,
    n: usize,
    lab_profile: bool,
) -> Result<Limits, Error> {
    let lab = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
    if lab_profile && n == 3 {
        return Ok(Limits {
            clamp: lab.to_vec(),
            norm: lab.to_vec(),
            standard: lab.to_vec(),
            text: ICC_LIMIT,
        });
    }
    let standard = ranges(doc, space, n)?;
    let (bound, text) = match space {
        ColorSpace::Lab(_) => ((-128.0, 127.0), LAB_LIMIT),
        ColorSpace::IccBased { .. } => ((0.0, 1.0), ICC_LIMIT),
        _ => {
            return Ok(Limits {
                clamp: standard.clone(),
                norm: standard.clone(),
                standard,
                text: ICC_LIMIT,
            });
        }
    };
    let inside = |x: f32| x.clamp(bound.0, bound.1);
    let clamp = standard
        .iter()
        .enumerate()
        .map(|(k, &(lo, hi))| {
            // L у Lab — всегда [0, 100].
            if matches!(space, ColorSpace::Lab(_)) && k == 0 {
                (lo, hi)
            } else {
                (inside(lo), inside(hi))
            }
        })
        .collect();
    Ok(Limits {
        clamp,
        norm: standard.clone(),
        standard,
        text,
    })
}

/// Область компонент по `Range` пространства (§4.1 п. 1).
fn ranges(doc: &Document, space: &ColorSpace, n: usize) -> Result<Vec<(f32, f32)>, Error> {
    let from = |src: &Src, key: &[u8]| -> Result<Option<Vec<f64>>, Error> {
        let Src::Value(value) = src else {
            return Ok(None);
        };
        let dict = match value.object() {
            Some(Object::Array(_)) => resolve(doc, value.item(1))?,
            _ => Some(value.clone()),
        };
        Ok(match dict {
            Some(dict) => match numbers(doc, &dict, key)? {
                Some(Ok(list)) => Some(list.iter().map(|x| x.1).collect()),
                _ => None,
            },
            None => None,
        })
    };
    let mut out = vec![(0f32, 1f32); n];
    match space {
        ColorSpace::Lab(src) => {
            // Одно прочтение со сплошной заливкой S1-15 (ревью диффа S1-28, п. 2): ровно 4
            // числа — `/Range`, иначе умолчание [−100, 100] (битый — отказ, [`lab_range_broken`]).
            let r = match from(src, b"Range")? {
                Some(r) if r.len() == 4 => r,
                _ => vec![-100.0, 100.0, -100.0, 100.0],
            };
            if let ([a0, a1, b0, b1], 3) = (r.as_slice(), n) {
                out = vec![
                    (0.0, 100.0),
                    (*a0 as f32, *a1 as f32),
                    (*b0 as f32, *b1 as f32),
                ];
            }
        }
        ColorSpace::IccBased { profile, .. } => {
            if let Some(r) = from(profile, b"Range")?
                && r.len() == 2 * n
            {
                out = r
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|[a, b]| (*a as f32, *b as f32))
                    .collect();
            }
        }
        _ => {}
    }
    Ok(out)
}

/// Lab с `/Range` не из 4 чисел (ISO 32000-1 §8.6.5.4: массив из четырёх чисел) — вход
/// битый; gs жалуется и шейдинг не рисует (замер `docs/tasks/S1-28/measurements.md` §14).
fn lab_range_broken(doc: &Document, space: &ColorSpace) -> Result<bool, Error> {
    let ColorSpace::Lab(Src::Value(value)) = space else {
        return Ok(false);
    };
    let dict = match value.object() {
        Some(Object::Array(_)) => resolve(doc, value.item(1))?,
        _ => Some(value.clone()),
    };
    let Some(dict) = dict else {
        return Ok(false);
    };
    Ok(match numbers(doc, &dict, b"Range")? {
        None => false,
        Some(Ok(list)) => list.len() != 4,
        Some(Err(())) => true,
    })
}

/// Разыменование значения (цепочка ссылок не длиннее 32).
fn resolve(doc: &Document, value: Option<Value>) -> Result<Option<Value>, Error> {
    let mut value = value;
    for _ in 0..32 {
        match value.as_ref().and_then(Value::object) {
            Some(Object::Ref(id)) => value = doc.value(*id)?,
            _ => return Ok(value),
        }
    }
    Ok(None)
}

/// Число по чтению gs: `(точное, gs)`.
fn gs_number(object: &Object) -> Option<(f64, f64)> {
    match object {
        Object::Int(v) => Some((*v as f64, *v as f64)),
        Object::Real(real) => {
            let (gs, beyond) = real.gs();
            let exact = real.value();
            Some((exact, if beyond { exact } else { f64::from(gs) }))
        }
        _ => None,
    }
}

fn number_key(doc: &Document, value: &Value, key: &[u8]) -> Result<Option<f64>, Error> {
    Ok(resolve(doc, value.key(key))?
        .as_ref()
        .and_then(Value::object)
        .and_then(gs_number)
        .map(|n| n.1))
}

/// Массив чисел ключа: нет ключа — `None`, не массив чисел — `Some(Err)`.
#[allow(clippy::type_complexity)]
fn numbers(
    doc: &Document,
    value: &Value,
    key: &[u8],
) -> Result<Option<Result<Vec<(f64, f64)>, ()>>, Error> {
    let Some(found) = resolve(doc, value.key(key))? else {
        return Ok(None);
    };
    let Some(Object::Array(items)) = found.object() else {
        return Ok(Some(Err(())));
    };
    let mut out = Vec::with_capacity(items.len().min(64));
    for index in 0..items.len().min(1024) {
        match resolve(doc, found.item(index))?
            .as_ref()
            .and_then(Value::object)
            .and_then(gs_number)
        {
            Some(n) if n.0.is_finite() => out.push(n),
            _ => return Ok(Some(Err(()))),
        }
    }
    Ok(Some(Ok(out)))
}

/// `/Background` (ISO 32000-1 табл. 78) — первые `n` чисел массива, дальше — что угодно
/// (замер, `measurements.md` «Ревью диффа части 3», пп. 7, 8); не массив, короче `n` или
/// не число среди первых `n` — `Err`: gs шейдинг не рисует (ни `sh`, ни паттерн) и молчит.
fn background(
    doc: &Document,
    value: &Value,
    n: usize,
) -> Result<Result<Option<Vec<f32>>, ()>, Error> {
    let Some(found) = resolve(doc, value.key(b"Background"))? else {
        return Ok(Ok(None));
    };
    let Some(Object::Array(items)) = found.object() else {
        return Ok(Err(()));
    };
    if items.len() < n {
        return Ok(Err(()));
    }
    let mut out = Vec::with_capacity(n);
    for index in 0..n {
        match resolve(doc, found.item(index))?
            .as_ref()
            .and_then(Value::object)
            .and_then(gs_number)
        {
            Some(v) if v.0.is_finite() => out.push(v.1 as f32),
            _ => return Ok(Err(())),
        }
    }
    Ok(Ok(Some(out)))
}

/// Разбор словаря (§2); `Err` — вид жалобы gs (Р8). `index` — пространство Indexed
/// (у сеток компонента вершины одна — индекс, §10.2).
fn parse(
    dev: &mut Device<'_>,
    value: &Value,
    kind: u8,
    n: usize,
    index: bool,
) -> Result<Result<Parsed, String>, Error> {
    let doc = dev.doc;
    let bbox = match numbers(doc, value, b"BBox")? {
        None => None,
        Some(Ok(b)) if b.len() >= 4 => {
            if b.len() > 4 {
                dev.shading.warn(
                    "pdf.content",
                    "/BBox of a shading longer than 4 numbers (ISO 32000-1 §8.7.4.3): as gs does, the first four are taken"
                        .into(),
                );
            }
            match b.as_slice() {
                [x0, y0, x1, y1, ..] => Some([
                    x0.1.min(x1.1),
                    y0.1.min(y1.1),
                    x0.1.max(x1.1),
                    y0.1.max(y1.1),
                ]),
                _ => None,
            }
        }
        Some(_) => return Ok(Err("invalid /BBox".into())),
    };
    // `Background` (ISO 32000-1 табл. 78): компоненты пространства шейдинга, у Indexed —
    // одна, индекс (ревью диффа части 3, п. 7).
    let background = background(doc, value, if index { 1 } else { n })?;
    let common = |geometry: Geometry, funcs: Funcs| Parsed {
        kind,
        geometry,
        funcs,
        bbox,
        background: background.clone(),
    };
    match kind {
        1 => {
            return Ok(parse_functional(dev, value, n)?.map(|(g, f)| common(g, f)));
        }
        4..=7 => {
            return Ok(parse_mesh(dev, value, kind, n, index)?.map(|(g, f)| common(g, f)));
        }
        _ => {}
    }
    let domain = match numbers(doc, value, b"Domain")? {
        None => [0.0, 1.0],
        Some(Ok(d)) if d.len() == 2 || (kind == 3 && d.len() == 4) => {
            if d.len() == 4 {
                dev.shading.warn(
                    "pdf.content",
                    "/Domain of a radial shading of 4 numbers (ISO 32000-1 §8.7.4.5.4): as gs does, the first two are taken"
                        .into(),
                );
            }
            match d.as_slice() {
                [a, b, ..] => [a.1 as f32, b.1 as f32],
                _ => [0.0, 1.0],
            }
        }
        Some(_) => return Ok(Err("invalid /Domain".into())),
    };
    if kind == 3 && domain[0] == domain[1] {
        return Ok(Err("equal ends of the /Domain of a radial shading".into()));
    }
    let extend = match resolve(doc, value.key(b"Extend"))? {
        None => [false, false],
        Some(found) => match found.object() {
            Some(Object::Array(items)) if items.len() <= 2 => {
                if items.len() < 2 {
                    dev.shading.warn(
                        "pdf.content",
                        "/Extend of a shading shorter than 2 values (ISO 32000-1 §8.7.4.5.3): as gs does, the missing ones are false"
                            .into(),
                    );
                }
                let mut out = [false; 2];
                for (k, slot) in out.iter_mut().enumerate().take(items.len()) {
                    match resolve(doc, found.item(k))?
                        .as_ref()
                        .and_then(Value::object)
                    {
                        Some(Object::Bool(b)) => *slot = *b,
                        _ => return Ok(Err("invalid /Extend".into())),
                    }
                }
                out
            }
            _ => return Ok(Err("invalid /Extend".into())),
        },
    };
    let want = if kind == 2 { 4 } else { 6 };
    let mut coords: Vec<f64> = match numbers(doc, value, b"Coords")? {
        Some(Ok(c)) if c.len() <= want => c.iter().map(|x| x.1).collect(),
        _ => return Ok(Err("invalid /Coords".into())),
    };
    if coords.len() < want {
        dev.shading.warn(
            "pdf.content",
            "/Coords of a shading shorter than needed (ISO 32000-1 §8.7.4.5.3, §8.7.4.5.4): as gs does, the missing numbers are 0"
                .into(),
        );
        coords.resize(want, 0.0);
    }
    let num = |k: usize| coords.get(k).copied().unwrap_or(0.0) as f32;
    let funcs = match functions(dev, value, n, &[domain[0]], &[domain[1]])? {
        Ok(funcs) => funcs,
        Err(kind) => return Ok(Err(kind)),
    };
    let (axial, radial) = if kind == 2 {
        (
            Some(axial::Axial {
                coords: [num(0), num(1), num(2), num(3)],
                domain,
                extend,
            }),
            None,
        )
    } else {
        // Тип 3: [x0 y0 r0 x1 y1 r1].
        let (r0, r1) = (f64::from(num(2)), f64::from(num(5)));
        if r0 < 0.0 || r1 < 0.0 {
            return Ok(Err("negative radius".into()));
        }
        (
            None,
            Some(radial::Radial {
                c0: [num(0), num(1)],
                r0,
                c1: [num(3), num(4)],
                r1,
                domain,
                extend,
            }),
        )
    };
    let geometry = match (axial, radial) {
        (Some(a), _) => Geometry::Axial(a),
        (_, Some(r)) => Geometry::Radial(r),
        _ => return Ok(Err("invalid shading type".into())),
    };
    Ok(Ok(common(geometry, funcs)))
}

/// Тип 1 (§2, §9): `/Domain` из 4 чисел (по умолчанию `[0 1 0 1]`), `/Matrix` из 6 (по
/// умолчанию единичная), функция с двумя входами, её область накрывает `/Domain`.
fn parse_functional(
    dev: &mut Device<'_>,
    value: &Value,
    n: usize,
) -> Result<Result<(Geometry, Funcs), String>, Error> {
    let doc = dev.doc;
    let domain = match numbers(doc, value, b"Domain")? {
        None => [0.0, 1.0, 0.0, 1.0],
        Some(Ok(d)) if d.len() == 4 => {
            std::array::from_fn(|k| d.get(k).map_or(0.0, |v| v.1 as f32))
        }
        Some(_) => return Ok(Err("invalid /Domain".into())),
    };
    let matrix = match numbers(doc, value, b"Matrix")? {
        None => ifpdf_content::Matrix::IDENTITY,
        Some(Ok(m)) if m.len() == 6 => {
            let exact: [f64; 6] = std::array::from_fn(|k| m.get(k).map_or(0.0, |v| v.0));
            let gs: [f64; 6] = std::array::from_fn(|k| m.get(k).map_or(0.0, |v| v.1));
            ifpdf_content::Matrix::read(exact, gs)
        }
        Some(_) => return Ok(Err("invalid /Matrix".into())),
    };
    let (lo, hi) = ([domain[0], domain[2]], [domain[1], domain[3]]);
    let funcs = match functions(dev, value, n, &lo, &hi)? {
        Ok(funcs) => funcs,
        Err(kind) => return Ok(Err(kind)),
    };
    Ok(Ok((
        Geometry::Functional(func::Functional { domain, matrix }),
        funcs,
    )))
}

/// Целое число ключа: нет — `None`, не целое — `Some(Err)`.
fn integer_key(
    doc: &Document,
    value: &Value,
    key: &[u8],
) -> Result<Option<Result<i64, ()>>, Error> {
    Ok(
        match resolve(doc, value.key(key))?
            .as_ref()
            .and_then(Value::object)
        {
            None => None,
            Some(Object::Int(v)) => Some(Ok(*v)),
            Some(_) => Some(Err(())),
        },
    )
}

/// Сетки 4–7 (§2, §11.1–11.2, §12.1): разрядности, `VerticesPerRow`, `Decode` ровно из
/// 4 + 2·n чисел (n = 1 при `Function` и у Indexed), функция с одним входом (область не
/// проверяется: `t` зажимается в неё при чтении); поток — распаковкой под
/// `Limits::shade_bytes` (Р13).
fn parse_mesh(
    dev: &mut Device<'_>,
    value: &Value,
    kind: u8,
    n: usize,
    index: bool,
) -> Result<Result<(Geometry, Funcs), String>, Error> {
    let doc = dev.doc;
    let bits = |key: &str, allowed: &[i64]| -> Result<Result<u8, String>, Error> {
        Ok(match integer_key(doc, value, key.as_bytes())? {
            Some(Ok(v)) if allowed.contains(&v) => Ok(v as u8),
            _ => Err(format!("invalid or missing /{key}")),
        })
    };
    let coord = match bits("BitsPerCoordinate", &[1, 2, 4, 8, 12, 16, 24, 32])? {
        Ok(v) => v,
        Err(kind) => return Ok(Err(kind)),
    };
    let comp = match bits("BitsPerComponent", &[1, 2, 4, 8, 12, 16])? {
        Ok(v) => v,
        Err(kind) => return Ok(Err(kind)),
    };
    let flag = if kind == 5 {
        0
    } else {
        match bits("BitsPerFlag", &[2, 4, 8])? {
            Ok(v) => v,
            Err(kind) => return Ok(Err(kind)),
        }
    };
    let row_vertices = if kind == 5 {
        match integer_key(doc, value, b"VerticesPerRow")? {
            Some(Ok(v)) if v >= 2 => usize::try_from(v).unwrap_or(usize::MAX),
            _ => return Ok(Err("invalid or missing /VerticesPerRow".into())),
        }
    } else {
        0
    };
    let has_function = resolve(doc, value.key(b"Function"))?.is_some();
    let funcs = if has_function {
        if index {
            // ISO 32000-1 §8.7.4.5.5: «shall not be used with an Indexed colour space»;
            // gs — «error executing PDF token», ничего (`measurements.md`, «Часть 3»).
            return Ok(Err("Function of a mesh with Indexed".into()));
        }
        match functions(dev, value, n, &[], &[])? {
            Ok(funcs) => funcs,
            Err(kind) => return Ok(Err(kind)),
        }
    } else {
        Funcs::None
    };
    let comps = if has_function || index { 1 } else { n };
    // `Decode` (§2; замер З2, `measurements.md` §1): ровно 4 + 2·n; длиннее — ошибка gs
    // (М36, Ж28); короче на целые пары — gs молчит, компонента без пары — 0 (М35), у
    // сетки с функцией без пары `t` — ничего (М39): стандарт нарушен (ISO 32000-1
    // §8.7.4.5.5, табл. 83), правило (2) — как gs с `pdf.content`; только координаты без
    // функции — у gs невоспроизводимо (М37) — отказ, как и нечётная длина (не замерено).
    let decode: Vec<f64> = match numbers(doc, value, b"Decode")? {
        Some(Ok(d)) if d.len() == 4 + 2 * comps => d.iter().map(|x| x.1).collect(),
        Some(Ok(d)) if d.len() < 4 + 2 * comps && d.len() % 2 == 0 && d.len() >= 4 => {
            if d.len() == 4 && !has_function {
                return Ok(Err("/Decode of a mesh of coordinates only".into()));
            }
            dev.shading.warn(
                "pdf.content",
                "/Decode of a mesh shorter than 4 + 2·n numbers (ISO 32000-1 §8.7.4.5.5): as gs does, a component without a pair is 0, without a pair of t the shading is empty"
                    .into(),
            );
            if d.len() == 4 {
                // С функцией без пары `t` gs не рисует ничего (М39).
                return Ok(Ok((Geometry::Nothing, Funcs::None)));
            }
            d.iter().map(|x| x.1).collect()
        }
        _ => return Ok(Err("invalid or missing /Decode".into())),
    };
    let layout = mesh::Layout {
        coord,
        comp,
        flag,
        decode,
        n: comps,
    };
    let Some(stream) = value.stream() else {
        return Ok(Err("the mesh is not a stream".into()));
    };
    let data = match mesh_data(dev, stream)? {
        Ok(data) => data,
        Err(kind) => return Ok(Err(kind)),
    };
    Ok(Ok((
        Geometry::Mesh(mesh::Mesh {
            kind,
            layout,
            row_vertices,
            data,
        }),
        funcs,
    )))
}

/// Распаковка потока сетки под остатком `Limits::shade_bytes` страницы (Р13), через кеш
/// сеток страницы; байты считаются и при повторе из кеша (с повторами). Сверх —
/// `render.limit` `shade_bytes`; распаковано не больше предела + 1 байт.
fn mesh_data(
    dev: &mut Device<'_>,
    stream: &ifpdf_model::Stream,
) -> Result<Result<Arc<Vec<u8>>, String>, Error> {
    let limit = dev.limits.shade_bytes;
    let key = stream.data.range();
    if let Some(data) = dev.shading.meshes.get(&key) {
        dev.spent.shade_bytes = dev.spent.shade_bytes.saturating_add(data.len() as u64);
        if dev.spent.shade_bytes > limit {
            return Err(Error::Limit {
                what: "shade_bytes",
                need: dev.spent.shade_bytes,
                limit,
            });
        }
        return Ok(Ok(data));
    }
    let left = limit.saturating_sub(dev.spent.shade_bytes);
    let budget = usize::try_from(left.saturating_add(1)).unwrap_or(usize::MAX);
    let mut work = ifpdf_model::filter::Work::new(budget);
    let mut data = Vec::new();
    let result = dev.doc.decode(stream, budget, &mut work, |block| {
        let room = budget.saturating_sub(data.len());
        data.extend_from_slice(block.get(..room.min(block.len())).unwrap_or_default());
    });
    // Пик памяти страницы: распакованная сетка (по ёмкости буфера) живёт, пока рисуется
    // или до отказа (Р13).
    let now = dev.memory_now().saturating_add(data.capacity() as u64);
    dev.spent.memory = dev.spent.memory.max(now);
    dev.spent.shade_bytes = dev.spent.shade_bytes.saturating_add(data.len() as u64);
    if dev.spent.shade_bytes > limit {
        return Err(Error::Limit {
            what: "shade_bytes",
            need: dev.spent.shade_bytes,
            limit,
        });
    }
    match result {
        Ok(decoded) if decoded.image.is_some() => Ok(Err("image filter in a mesh stream".into())),
        Ok(_) => {
            let data = Arc::new(data);
            dev.shading.meshes.insert(key, Arc::clone(&data));
            Ok(Ok(data))
        }
        Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => Err(Error::Limit {
            what: "shade_bytes",
            need: limit.saturating_add(1),
            limit,
        }),
        Err(error) => Err(Error::Pdf(error)),
    }
}

/// `/Function` (§2): одна с n выходами или n с одним; входов — по длине `lo` (пусто —
/// один вход, область не проверяется: сетки); область функции накрывает `/Domain`
/// шейдинга (`lo`, `hi`), у сшитой — подфункции свои пары `Encode`.
fn functions(
    dev: &mut Device<'_>,
    value: &Value,
    n: usize,
    lo: &[f32],
    hi: &[f32],
) -> Result<Result<Funcs, String>, Error> {
    let inputs = lo.len().max(1);
    let doc = dev.doc;
    let Some(found) = resolve(doc, value.key(b"Function"))? else {
        return Ok(Err("no /Function".into()));
    };
    let Some(conv) = dev.converter.as_mut() else {
        return Ok(Err("no colour conversion".into()));
    };
    let one = |conv: &mut ifpdf_color::Converter<'_>,
               v: &Value,
               outputs: usize|
     -> Result<Result<Arc<Function>, String>, Error> {
        let f = match conv.shading_function(v)? {
            Ok(f) => f,
            Err(broken) => return Ok(Err(format!("function: {}", broken.0))),
        };
        if f.inputs() != inputs || f.outputs() != outputs {
            return Ok(Err(
                "the number of function inputs or outputs does not match the space".into(),
            ));
        }
        if !lo.is_empty() && !f.covers(lo, hi) {
            return Ok(Err(
                "the function domain does not cover the /Domain of the shading".into(),
            ));
        }
        Ok(Ok(f))
    };
    match found.object() {
        Some(Object::Array(items)) => {
            if items.len() != n {
                return Ok(Err(
                    "the number of functions does not match the number of components".into(),
                ));
            }
            let mut list = Vec::with_capacity(n);
            for k in 0..n {
                let Some(item) = resolve(doc, found.item(k))? else {
                    return Ok(Err("no function".into()));
                };
                match one(conv, &item, 1)? {
                    Ok(f) => list.push(f),
                    Err(kind) => return Ok(Err(kind)),
                }
            }
            Ok(Ok(Funcs::Many(list)))
        }
        _ => Ok(one(conv, &found, n)?.map(Funcs::One)),
    }
}
