//! Рисование изображений (бриф S1-17, Р6–Р9, Р13, Р14, Р16; `docs/research/24_gs_image_rules.md`,
//! ссылки `§` — на его разделы): изображение-XObject и встроенное, `ImageMask` цветом
//! заливки, маска `/Mask` потоком и цветовой ключ, `/Interpolate` (вариант (А) Р9) и
//! сглаживающее увеличение маски.
//!
//! Данные и числа — `ifpdf-image`, выбор пикселей и фильтр — `ifpdf-raster::image`, цвет —
//! `ifpdf-color` ([`ifpdf_color::Converter::image`]: вход без зажима, у изображения OPM 0;
//! у `ImageMask` — цвет заливки путём заливки, OPM из состояния). Обтравка — к выбранным
//! пикселям (§2.9) областью устройства. Строки идут по мере распаковки; у кодека —
//! изображение целиком в пределах Р13.
//!
//! Виды по ходу (Р3, Р16): Г — в жалобы gs страницы («Илья»), R7+ — в неготовое
//! «R7+ (S1-17)», класс 2 — предупреждения `pdf.image`, по стандарту там, где gs иначе, —
//! `pdf.by_standard` (решение 2026-11-29). Проход идёт до конца; отказ — после прохода
//! (`lib.rs`), как у неготовых видов перевода цвета S1-15.

use std::sync::Arc;

use ifpdf_color::{Converter, Ink, Intent, Painted, indexed_index, intent_of};
use ifpdf_content::{ColorSpace, Flow, GState, Image, Paint, Src};
use ifpdf_image::{Decode, Layout, Opened};
use ifpdf_model::filter::Work as Data;
use ifpdf_model::{Document, Object};
use ifpdf_raster::image::{
    Axis, Branch, Context, Depth, Filter, FilterRules, FilterSpec, Interpolation, Kind, Placement,
    Rules, Target,
};
use ifpdf_raster::{Area, PixelRect};

use crate::device::{Device, space_feature};
use crate::{Error, Features, Smooth};

pub(crate) mod sgray;

/// Наибольшее число разных записей видов изображений страницы (как у перевода цвета).
const NOTES: usize = 1024;

/// Виды изображений страницы по ходу прохода (Р3).
#[derive(Clone, Debug, Default)]
pub(crate) struct Notes {
    /// Класс 2: `pdf.image`.
    pub(crate) warnings: Vec<String>,
    /// Г: жалоба gs.
    pub(crate) repairs: Vec<String>,
    /// R7+: не повторено.
    pub(crate) not_ready: Vec<String>,
    /// По стандарту, gs иначе: `pdf.by_standard`.
    pub(crate) standard: Vec<String>,
}

/// Запись о расхождении индекса `Indexed` изображения с gs (С7 S1-15 у изображения).
const INDEX_NOTE: &str = "image: by the standard (ISO 32000-1 §8.6.6.3), gs differs: the Indexed index after /Decode goes to the nearest integer; gs drops the fractional part (int)(f + 0.001)";

fn push(list: &mut Vec<String>, text: String) {
    if list.len() < NOTES && !list.contains(&text) {
        list.push(text);
    }
}

/// Ключ кеша распаковки (S1-75 П3, Р2): объект потока изображения после выбора
/// `/Alternates` (у маски — объект маски) и нарезка строк — байт строки и строк.
type Key = (ifpdf_model::ObjId, usize, u32);

/// Строки потока без кодека, отданные одной распаковкой (S1-75 П3, Р2): отсчёты строк по
/// порядку, их число, заметки распаковки и списанный ею счёт `image_work`.
struct Kept {
    rows: Vec<u8>,
    count: u32,
    notes: ifpdf_image::Notes,
    work: u64,
}

/// Кеш распаковки изображений страницы между проходами `render_rows_measured` (S1-75 П3,
/// Р2). Живёт в [`crate::Pass`] до конца страницы; устройство прохода видит его память в
/// `memory_now`. Выход от кеша не зависит: запись отдаёт те же строки и заметки, что
/// распаковка, и списывает тот же счёт `image_work`.
#[derive(Clone, Default)]
pub(crate) struct Cache {
    entries: std::collections::HashMap<Key, Arc<Kept>>,
    /// Память записей, байт.
    memory: u64,
    /// Проход кладёт в кеш: по плану проходов больше одного и этот — не последний.
    filling: bool,
    /// После отказа `memory` при занятом кеше: до конца страницы не наполняется.
    closed: bool,
    /// Кеш держал память в этом проходе: запись или распаковка в запись.
    used: bool,
    /// Счёт `image_work`, прочитанный из кеша за проход (не распакован заново).
    pub(crate) replayed: u64,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache")
            .field("entries", &self.entries.len())
            .field("memory", &self.memory)
            .field("filling", &self.filling)
            .field("closed", &self.closed)
            .field("used", &self.used)
            .finish()
    }
}

impl Cache {
    /// Начало прохода: кладёт ли он в кеш.
    pub(crate) fn begin(&mut self, filling: bool) {
        self.filling = filling;
        self.used = false;
    }

    /// Кеш держал память в проходе: отказ `memory` — сброс и повтор с тем же R.
    pub(crate) fn used(&self) -> bool {
        self.used || !self.entries.is_empty()
    }

    /// Сброс после отказа `memory`: записи — целиком, до конца страницы не наполняется.
    pub(crate) fn close(&mut self) {
        self.entries.clear();
        self.memory = 0;
        self.closed = true;
        self.used = false;
    }
}

/// Открытое изображение и его строки через кеш страницы (S1-75 П3, Р2): поток в кеше —
/// строки из записи; иначе распаковка, при наполнении кеша — с записью.
pub(crate) struct Reader<'a> {
    opened: Opened<'a>,
    key: Option<Key>,
    ready: Option<Arc<Kept>>,
    /// Запись, которую наполняет распаковка в [`Reader::rows`].
    record: Option<Kept>,
    /// Запись, прочитанная целиком: только она идёт в кеш. Изображение, чьи строки не
    /// читались (ранний выход до [`Reader::rows`]) или читались не до конца, кеш не берёт.
    done: Option<Kept>,
    /// Память записи в `held` до её переноса в кеш.
    held: u64,
    replayed: u64,
}

impl<'a> std::ops::Deref for Reader<'a> {
    type Target = Opened<'a>;
    fn deref(&self) -> &Opened<'a> {
        &self.opened
    }
}

impl<'a> Reader<'a> {
    /// Поток XObject без кодека (`src` — его объект, не встроенное) — через кеш страницы;
    /// прочие — как есть. Запись — если кеш наполняется, «кеш + изображение» не больше
    /// `image_bytes` и запись помещается в `memory`.
    fn new(dev: &mut Device<'_>, src: &Src, inline: bool, opened: Opened<'a>) -> Reader<'a> {
        let mut reader = Reader {
            opened,
            key: None,
            ready: None,
            record: None,
            done: None,
            held: 0,
            replayed: 0,
        };
        let layout = reader.opened.layout();
        let id = match src {
            Src::Value(value) if !inline => value.id(),
            _ => None,
        };
        let (Some(id), ifpdf_image::Codec::None) = (id, layout.codec) else {
            return reader;
        };
        let key = (id, layout.row_bytes, layout.height);
        let need = (layout.row_bytes as u64).saturating_mul(u64::from(layout.height));
        let fits = dev
            .memory_now()
            .saturating_add(dev.images.held)
            .saturating_add(need)
            <= dev.limits.memory;
        let image_bytes = dev.limits.image_bytes;
        let Some(cache) = dev.images.cache.as_deref_mut() else {
            return reader;
        };
        if let Some(kept) = cache.entries.get(&key) {
            reader.ready = Some(Arc::clone(kept));
            return reader;
        }
        if !cache.filling || cache.closed || !fits {
            return reader;
        }
        if cache.memory.saturating_add(need) > image_bytes {
            return reader;
        }
        let Ok(capacity) = usize::try_from(need) else {
            return reader;
        };
        cache.used = true;
        reader.key = Some(key);
        reader.record = Some(Kept {
            rows: Vec::with_capacity(capacity),
            count: 0,
            notes: ifpdf_image::Notes::default(),
            work: 0,
        });
        reader.held = need;
        dev.images.held = dev.images.held.saturating_add(need);
        reader
    }

    /// Строки изображения, как [`Opened::rows`]: из записи кеша — те же строки, заметки
    /// и списание `image_work`, что у распаковки.
    pub(crate) fn rows(
        &mut self,
        work: &mut Data,
        mut row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<ifpdf_image::Notes, ifpdf_image::Error> {
        if let Some(kept) = &self.ready {
            let left = work.left() as u64;
            if kept.work > left {
                return Err(ifpdf_image::Error::Limit {
                    what: "image_work",
                    need: kept.work,
                    limit: left,
                });
            }
            *work = Data::new(work.left().saturating_sub(kept.work as usize));
            self.replayed = self.replayed.saturating_add(kept.work);
            let bytes = self.opened.layout().row_bytes;
            for y in 0..kept.count {
                let at = y as usize * bytes;
                let Some(data) = kept.rows.get(at..at + bytes) else {
                    break;
                };
                if row(y, data) == Flow::Stop {
                    break;
                }
            }
            return Ok(kept.notes.clone());
        }
        let Some(mut record) = self.record.take() else {
            return self.opened.rows(work, row);
        };
        let before = work.left();
        let mut whole = true;
        let result = self.opened.rows(work, |y, data| {
            record.rows.extend_from_slice(data);
            record.count += 1;
            let flow = row(y, data);
            whole &= flow == Flow::Continue;
            flow
        });
        if let Ok(notes) = &result
            && whole
        {
            record.notes = notes.clone();
            record.work = before.saturating_sub(work.left()) as u64;
            self.done = Some(record);
        }
        result
    }

    /// Итог чтения — в кеш страницы: запись, прочитанная целиком, — в записи кеша, память
    /// записи — из `held` в память кеша (прочая запись отброшена); прочитанный из кеша
    /// счёт — в `Cache::replayed`.
    fn keep(self, dev: &mut Device<'_>) {
        dev.images.held = dev.images.held.saturating_sub(self.held);
        let Some(cache) = dev.images.cache.as_deref_mut() else {
            return;
        };
        cache.replayed = cache.replayed.saturating_add(self.replayed);
        if let (Some(key), Some(record)) = (self.key, self.done)
            && !cache.closed
        {
            cache.memory = cache.memory.saturating_add(record.rows.capacity() as u64);
            cache.entries.insert(key, Arc::new(record));
        }
    }
}

/// Изображения страницы: счётчик распаковки `image_work` (общий у всех изображений
/// страницы, Р13) и виды.
pub(crate) struct Page<'d> {
    /// Кеш распаковки между проходами (S1-75 П3, Р2); `None` — без кеша.
    pub(crate) cache: Option<&'d mut Cache>,
    pub(crate) work: Data,
    limit: u64,
    notes: Notes,
    /// Память изображения, которое рисуется сейчас, сверх `Device::memory_now`: выход
    /// кодека, растр `/Mask`, строки входа фильтра (ревью диффа части 3, пп. 1, 2).
    held: u64,
    /// `/DefaultCMYK`, применённые к JPX `colr` 12 без `/ColorSpace`, раз на пространство:
    /// заметка `render.default_applied` (бриф S1-49, посадка 2).
    pub(crate) default_cmyk: Vec<Arc<ColorSpace>>,
}

impl<'d> Page<'d> {
    pub(crate) fn new(limits: &crate::Limits) -> Page<'d> {
        Page {
            cache: None,
            work: Data::new(usize::try_from(limits.image_work).unwrap_or(usize::MAX)),
            limit: limits.image_work,
            notes: Notes::default(),
            held: 0,
            default_cmyk: Vec::new(),
        }
    }

    pub(crate) fn take_notes(&mut self) -> Notes {
        std::mem::take(&mut self.notes)
    }

    fn add(&mut self, notes: ifpdf_image::Notes) {
        for text in notes.warnings {
            push(&mut self.notes.warnings, text);
        }
        for text in notes.repairs {
            push(&mut self.notes.repairs, text);
        }
        for text in notes.not_ready {
            push(&mut self.notes.not_ready, text);
        }
        for text in notes.standard {
            push(&mut self.notes.standard, text);
        }
    }

    fn not_ready(&mut self, kind: impl std::fmt::Display) {
        push(&mut self.notes.not_ready, format!("R7+ (S1-17): {kind}"));
    }

    fn used(&self, work: &Data) -> u64 {
        self.limit.saturating_sub(work.left() as u64)
    }

    /// Память кеша распаковки (S1-75 П3, Р2) — в `Device::memory_now`.
    pub(crate) fn cache_memory(&self) -> u64 {
        self.cache.as_ref().map_or(0, |cache| cache.memory)
    }
}

/// Отказ `ifpdf-image`: предел — отказ страницы; Г и R7+ — вид, изображение не рисуется.
fn refused(dev: &mut Device<'_>, error: ifpdf_image::Error) -> Result<(), Error> {
    match error {
        ifpdf_image::Error::Limit { what, need, limit } => Err(match what {
            // Счётчик страницы: остаток при отказе — уже не страница; итог — в числах
            // страницы.
            "image_work" => Error::Limit {
                what,
                need: dev.images.limit.saturating_add(1),
                limit: dev.images.limit,
            },
            _ => Error::Limit { what, need, limit },
        }),
        ifpdf_image::Error::Pdf(error) => Err(Error::Pdf(error)),
        ifpdf_image::Error::Repair(text) => {
            push(&mut dev.images.notes.repairs, text);
            Ok(())
        }
        ifpdf_image::Error::NotReady(text) => {
            push(&mut dev.images.notes.not_ready, text);
            Ok(())
        }
    }
}

/// Рисование изображения события.
pub(crate) fn draw(dev: &mut Device<'_>, paint: &Paint<'_>, image: &Image) -> Result<(), Error> {
    // Событие регистрации плашек (S1-15 В1): пространство изображения устанавливается
    // при рисовании, как `cs` (строка очереди S1-15, шаг 4) — и у невидимого обтравкой.
    if !image.masks.stencil
        && let Some(space) = &image.space
        && let Some(converter) = dev.converter.as_mut()
    {
        let intent = image_intent(dev.doc, image, paint.state);
        converter.register(space, intent)?;
    }
    // Внутри глифа Type 3 — и рамка его кэша, как у заливки (сведение с S1-18, Н3).
    let area = dev.area(&paint.state.clip)?;
    let area = dev.glyph_cut(area);
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: dev.width as i32,
        y1: dev.height as i32,
    };
    let visible = page.intersect(&area.outer());
    let mut work = std::mem::replace(&mut dev.images.work, Data::new(0));
    dev.images.held = 0;
    // Трафарет узором-плиткой (бриф S1-49, посадка 3, правило 1): область — то, что
    // закрасил бы трафарет (и под компоновщиком — путём без него: отсчёты не красятся);
    // плитки — ячейками интерпретатора после него.
    let tiled = image.masks.stencil && crate::device::tiling_color(&paint.state.fill);
    if tiled {
        dev.tiling_collect_begin();
    }
    let result = if area.is_empty() || visible.is_empty() {
        consume(dev, image, &mut work)
    } else if dev.composing() && !tiled {
        composed(dev, paint.state, image, &area, visible, &mut work)
    } else {
        draw_in(dev, paint.state, image, &area, visible, &mut work, true)
    };
    let result = if tiled {
        let end = dev.tiling_collect_end(crate::device::fill_pattern(paint.state), paint.state);
        dev.tiling_region_stencil();
        result.and(end)
    } else {
        result
    };
    dev.images.held = 0;
    dev.images.work = work;
    dev.spent.image_work = dev.images.used(&dev.images.work);
    result
}

/// Изображение для разбора `ifpdf_image`: у `/ColorSpace` DeviceGray, DeviceRGB или
/// DeviceCMYK, заменённого `/Default*` потока (ISO 32000-2 §8.6.5.6), `/Decode` по умолчанию
/// — у Device-пространства, [0 1] (табл. 90), а не `/Range` ICCBased замены (бриф S1-34,
/// Р10; бриф S1-49, посадка 2); рисуется — в замене (`image.space`).
fn as_declared(image: &Image) -> std::borrow::Cow<'_, Image> {
    if let Some(device) = &image.declared_device
        && !image.decode
    {
        let mut declared = image.clone();
        declared.space = Some(Arc::new(device.clone()));
        std::borrow::Cow::Owned(declared)
    } else {
        std::borrow::Cow::Borrowed(image)
    }
}

/// Невидимое изображение (обтравка без пикселей): данные разжимаются без рисования —
/// виды те же, что у видимого (замер gs к ревью диффа части 3, п. 10,
/// `method/m_short.py`: короткие и битые данные под обтравкой нулевой площади — «recoverable
/// image error», как у видимого). Маска `/Mask` потоком не читается (не замерено).
fn consume(dev: &mut Device<'_>, image: &Image, work: &mut Data) -> Result<(), Error> {
    let limits = image_limits(dev);
    let declared = as_declared(image);
    let opened = match ifpdf_image::open(dev.doc, &declared, image.inline_data(), &limits, work) {
        Ok(opened) => opened,
        Err(error) => return refused(dev, error),
    };
    let mut opened = Reader::new(dev, &image.dict, image.inline_data().is_some(), opened);
    let layout = opened.layout();
    let notes = match hold(dev, 0, codec_output(&layout)) {
        Ok(()) => opened.rows(work, |_, _| Flow::Continue),
        Err(error) => {
            opened.keep(dev);
            return Err(error);
        }
    };
    opened.keep(dev);
    finish(dev, notes, None, 0)
}

/// Изображение в компоновщике (бриф S1-20, шаг 5; `research/27` §7.2, §7.3, §8.6, §9.4):
/// отрезки выборки S1-17 наносятся на верхний буфер с альфой, режимом и оверпринтом
/// состояния; под маской состояния — изолированная группа; своя `/SMask` — маска
/// Luminosity из изображения маски (выборка S1-17, подгонка мягкой маски) и
/// изолированная группа с ней и `/Matte`.
fn composed(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
) -> Result<(), Error> {
    let frame = dev.image_frame(&state.ctm.gs.map(f64::from), visible);
    // Изображение в глифе Type 3 с кэшем: глиф — один объект (объединение его рисунка,
    // шаг 5б, Т2). Без прозрачности порядок не важен; иначе объединение с заливками
    // глифа не описано — `R10+`.
    let opaque = state.alpha.fill == 1.0
        && crate::device::compose::mode_of(&state.blend) == ifpdf_blend::Mode::Normal
        && state.soft_mask.is_none();
    // Изображение в глифе Type 3 во время показа под маской состояния: gs кладёт показ в
    // группу, у нас изображение — свой объект под маской; замер шага 5б расходится
    // (`Т-изобр-в-глифе-под-маской*`), модели нет.
    if dev.in_glyph() && dev.compose.as_ref().is_some_and(|c| c.masked_show()) {
        dev.compose_unmodeled(
            "image in a Type 3 glyph shown under a soft mask: gs puts the show into a group, the model is not measured",
        );
        return consume(dev, image, work);
    }
    if dev.glyph_collecting() && !opaque {
        dev.compose_unmodeled(
            "image in a Type 3 glyph with a cache at ca < 1, a mode other than Normal or a mask: merging with the fills of the glyph is not described",
        );
        return consume(dev, image, work);
    }
    if image.masks.stencil {
        // Трафарет — цветом заливки, OPM — как у заливки.
        if !dev.color(state)? {
            return consume(dev, image, work);
        }
        let opm1 = dev.converter.as_ref().is_some_and(|c| c.opm1());
        let space = state.fill.space.clone();
        let intent = ifpdf_color::intent_of(&state.intent);
        if !dev.compose_image_begin(state, &space, opm1, frame, None, false, intent)? {
            return consume(dev, image, work);
        }
        let result = draw_in(dev, state, image, area, visible, work, true);
        let end = dev.compose_image_end();
        return result.and(end);
    }
    let space = image
        .space
        .clone()
        .unwrap_or_else(|| Arc::new(ColorSpace::DeviceGray));
    let own = if image.masks.soft {
        match soft_mask(dev.doc, image)? {
            Soft::Ignored => None,
            Soft::Unmodeled(kind) => {
                dev.compose_unmodeled(kind);
                return consume(dev, image, work);
            }
            Soft::Image(smask, matte) => {
                let Some(matte) = matte_of(dev, &matte, image) else {
                    return consume(dev, image, work);
                };
                let before = dev.images.notes.repairs.len() + dev.images.notes.not_ready.len();
                let target = dev.compose_smask_begin(frame)?;
                let drawn = draw_in(dev, state, &smask, area, visible, work, true);
                let mask = dev.compose_smask_end(target)?;
                drawn?;
                let after = dev.images.notes.repairs.len() + dev.images.notes.not_ready.len();
                match mask {
                    // Маска с видом Г или R7+ — изображение не рисуется (как `/Mask`).
                    Some(mask) if after > before => {
                        if let Some(compose) = dev.compose.as_mut() {
                            mask.release(&mut compose.work);
                        }
                        return consume(dev, image, work);
                    }
                    Some(mask) => Some(crate::device::compose::OwnMask { mask, matte }),
                    None => None,
                }
            }
        }
    } else {
        None
    };
    // Своя `/SMask` отменяет `/Mask` изображения и маску состояния, `ca` и `/BM` остаются
    // (ISO 32000-1, табл. 89, `SMask`). gs применяет и `/Mask` — по стандарту (решение
    // 2026-11-29), запись `pdf.by_standard`. О маске состояния запись ставит компоновщик:
    // gs маскирует маской изображения следующие объекты того же состояния (`research/27`
    // §8.6) — разница есть, только если такой объект будет.
    let masks = own.is_none();
    if own.is_some() && (image.masks.explicit || image.masks.color_key) {
        push(&mut dev.images.notes.standard, SMASK_OVER_MASK.into());
    }
    // У изображения OPM на время рисования 0 (S1-15, §8 `research/24`).
    let image_mask = image.masks.explicit || image.masks.color_key;
    let intent = image_intent(dev.doc, image, state);
    if !dev.compose_image_begin(state, &space, false, frame, own, image_mask, intent)? {
        return consume(dev, image, work);
    }
    let result = draw_in(dev, state, image, area, visible, work, masks);
    let end = dev.compose_image_end();
    result.and(end)
}

/// Записи «по стандарту» своей `/SMask`.
const SMASK_OVER_MASK: &str = "image: by the standard (ISO 32000-1, Table 89, SMask), gs differs: its own /SMask cancels the /Mask of the image; gs applies the /Mask too";

/// Своя маска изображения.
enum Soft {
    /// Нет или не поток — gs игнорирует (§8.6).
    Ignored,
    /// Вид без модели (`R10+`).
    Unmodeled(&'static str),
    /// Изображение маски (DeviceGray) и `/Matte` числами.
    Image(Box<Image>, Option<Vec<f64>>),
}

/// `/SMask` изображения (§8.6): поток — изображение маски в DeviceGray со своими
/// `/Width`, `/Height`, `/BitsPerComponent`, `/Filter`, `/Decode`; имя — `R10+` (gs ищет
/// его в ресурсах `ExtGState`); иное — gs игнорирует. `SMaskInData` — `R10+` (альфа-канал
/// JPX декодер S1-17 не выводит).
fn soft_mask(doc: &Document, image: &Image) -> Result<Soft, Error> {
    let Src::Value(value) = &image.dict else {
        return Ok(Soft::Unmodeled("/SMask on an inline image"));
    };
    let Some(dict) = value.dict() else {
        return Ok(Soft::Ignored);
    };
    let resolve = |object: &Object| -> Result<Option<Object>, Error> {
        Ok(match object {
            Object::Ref(id) => doc.value(*id)?.and_then(|v| v.object().cloned()),
            other => Some(other.clone()),
        })
    };
    let entry = match dict.get(b"SMask") {
        Some(entry) => entry,
        None => {
            return Ok(Soft::Unmodeled(
                "SMaskInData of JPX (the alpha channel is not output by the S1-17 decoder)",
            ));
        }
    };
    let stream = match entry {
        Object::Ref(id) => match doc.value(*id)? {
            Some(v) if v.stream().is_some() => v,
            Some(v) if matches!(v.object(), Some(Object::Name(_))) => {
                return Ok(Soft::Unmodeled(
                    "image /SMask is a name (gs looks it up in ExtGState)",
                ));
            }
            _ => return Ok(Soft::Ignored),
        },
        Object::Name(_) => {
            return Ok(Soft::Unmodeled(
                "image /SMask is a name (gs looks it up in ExtGState)",
            ));
        }
        _ => return Ok(Soft::Ignored),
    };
    let Some(sdict) = stream.dict() else {
        return Ok(Soft::Ignored);
    };
    let number = |key: &[u8]| -> Result<Option<f64>, Error> {
        Ok(match sdict.get(key) {
            Some(object) => match resolve(object)? {
                Some(Object::Int(n)) => Some(n as f64),
                Some(Object::Real(r)) => Some(r.value()),
                _ => None,
            },
            None => None,
        })
    };
    const DICT: &str = "image /SMask: dictionary is not as for DeviceGray (not measured)";
    let (Some(width), Some(height), Some(bits)) = (
        number(b"Width")?,
        number(b"Height")?,
        number(b"BitsPerComponent")?,
    ) else {
        return Ok(Soft::Unmodeled(DICT));
    };
    if width < 1.0 || height < 1.0 || ![1.0, 2.0, 4.0, 8.0, 16.0].contains(&bits) {
        return Ok(Soft::Unmodeled(DICT));
    }
    if let Some(space) = sdict.get(b"ColorSpace") {
        let gray =
            matches!(resolve(space)?, Some(Object::Name(n)) if n.as_bytes() == b"DeviceGray");
        if !gray {
            return Ok(Soft::Unmodeled(DICT));
        }
    }
    // `/ImageMask` — false или нет (ISO 32000-1, табл. 145); `/SMask` у маски не бывает.
    let image_mask = match sdict.get(b"ImageMask") {
        None => false,
        Some(item) => !matches!(resolve(item)?, Some(Object::Bool(false))),
    };
    if image_mask || sdict.get(b"SMask").is_some() {
        return Ok(Soft::Unmodeled(DICT));
    }
    let mut filters = Vec::new();
    if let Some(item) = sdict.get(b"Filter") {
        match resolve(item)? {
            Some(Object::Name(name)) => filters.push(name),
            Some(Object::Array(items)) => {
                for item in &items {
                    match resolve(item)? {
                        Some(Object::Name(name)) => filters.push(name),
                        _ => return Ok(Soft::Unmodeled(DICT)),
                    }
                }
            }
            None | Some(Object::Null) => {}
            Some(_) => return Ok(Soft::Unmodeled(DICT)),
        }
    }
    let matte = match sdict.get(b"Matte") {
        Some(object) => match resolve(object)? {
            Some(Object::Array(items)) => {
                let mut numbers = Vec::with_capacity(items.len());
                for item in &items {
                    match resolve(item)? {
                        Some(Object::Int(n)) => numbers.push(n as f64),
                        Some(Object::Real(r)) => numbers.push(r.value()),
                        _ => {
                            return Ok(Soft::Unmodeled(
                                "/Matte is not made of numbers (not measured)",
                            ));
                        }
                    }
                }
                Some(numbers)
            }
            _ => return Ok(Soft::Unmodeled("/Matte is not an array (not measured)")),
        },
        None => None,
    };
    let mut smask = image.clone();
    smask.space = Some(Arc::new(ColorSpace::DeviceGray));
    smask.width = width.trunc();
    smask.height = height.trunc();
    smask.bits = Some(bits as i64);
    smask.masks = ifpdf_content::Masks::default();
    smask.filters = filters.into();
    smask.decode = sdict.get(b"Decode").is_some();
    smask.interpolate = matches!(sdict.get(b"Interpolate"), Some(Object::Bool(true)));
    smask.data = None;
    smask.dict = Src::Value(stream.clone());
    Ok(Soft::Image(Box::new(smask), matte))
}

/// m₁₆ `/Matte` по каналам буфера (§8.6, §19.13): ⌊65535·v + ½⌋ по компонентам
/// пространства изображения, лишние каналы — 0; 8-битный стек берёт m₈ = m₁₆ ≫ 8. Число
/// компонент не как у пространства — `R10+` (`None`: изображение не рисуется).
fn matte_of(
    dev: &mut Device<'_>,
    matte: &Option<Vec<f64>>,
    image: &Image,
) -> Option<Option<Vec<u16>>> {
    let Some(numbers) = matte else {
        return Some(None);
    };
    let components = image.space.as_ref().map_or(0, |s| s.components());
    if numbers.len() != components {
        dev.compose_unmodeled(
            "/Matte: the number of components is not as in the space (not measured)",
        );
        return None;
    }
    Some(Some(
        numbers
            .iter()
            .map(|&v| (65535.0 * v + 0.5).floor().clamp(0.0, 65535.0) as u16)
            .collect(),
    ))
}

/// Место выборки (`research/24` §2.7): в мягкой маске подгоняются все ортогональные; так
/// же — изображение под мягкой маской (своей, состояния, группы; замер шага 5). В ячейке
/// узора-плитки — накопитель паттерна (бриф S1-49, посадка 3; замер В3 —
/// `docs/tasks/S1-49/measurements.md`, «Посадка 3», «Изображение в ячейке»).
fn context(dev: &Device<'_>) -> Context {
    if dev.compose_in_mask() || dev.compose_masked() {
        Context::SoftMask
    } else if dev.in_tile() {
        Context::Pattern
    } else {
        Context::Page
    }
}

/// Пределы `ifpdf-image` из пределов рендера.
fn image_limits(dev: &Device<'_>) -> ifpdf_image::Limits {
    ifpdf_image::Limits {
        image_bytes: dev.limits.image_bytes,
        codec_memory: dev.limits.codec_memory,
    }
}

/// `masks` — действуют ли `/Mask` потоком и цветовой ключ (своя `/SMask` их отменяет:
/// ISO 32000-1, табл. 89, `SMask`).
fn draw_in(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
    masks: bool,
) -> Result<(), Error> {
    let doc: &Document = dev.doc;
    let limits = image_limits(dev);
    let declared = as_declared(image);
    let opened = match ifpdf_image::open(doc, &declared, image.inline_data(), &limits, work) {
        Ok(opened) => opened,
        Err(error) => return refused(dev, error),
    };
    let mut opened = Reader::new(dev, &image.dict, image.inline_data().is_some(), opened);
    let result = draw_opened(dev, state, image, area, visible, work, masks, &mut opened);
    opened.keep(dev);
    result
}

/// [`draw_in`] открытого изображения.
#[allow(clippy::too_many_arguments)]
fn draw_opened(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
    masks: bool,
    opened: &mut Reader<'_>,
) -> Result<(), Error> {
    let doc: &Document = dev.doc;
    let layout = opened.layout();
    let bytes = (layout.row_bytes as u64).saturating_mul(u64::from(layout.height));
    dev.spent.image_bytes = dev.spent.image_bytes.max(bytes);
    hold(dev, 0, codec_output(&layout))?;
    let ctm = state.ctm.gs;
    if layout.stencil {
        return stencil(
            dev, state, image, opened, &layout, &ctm, area, visible, work,
        );
    }
    let intent = image_intent(doc, image, state);
    let Some((space, sgray)) = image_space(dev, image, &layout, intent) else {
        return Ok(());
    };
    if sgray.is_some() && opened.decode().kind() == ifpdf_image::DecodeKind::Arbitrary {
        dev.images
            .not_ready("JPX colr 17 with /Decode that is neither [0 1] nor [1 0] (the table input is not measured, M4)");
        return Ok(());
    }
    // Маска `/Mask` потоком (§5.2).
    let mask_src = if masks && image.masks.explicit {
        match mask_source(doc, image)? {
            Some(src) => Some(src),
            None => {
                dev.images.not_ready("/Mask: not a stream");
                return Ok(());
            }
        }
    } else {
        None
    };
    let placement = Placement::new(
        &ctm,
        layout.width,
        layout.height,
        branch(&layout),
        Kind::Image,
        context(dev),
        &Rules::default(),
    )
    .with_offset(dev.offset().0, dev.offset().1);
    let key = masks && opened.color_key().is_some();
    let interp = placement.interpolates(image.interpolate && !key);
    if interp.is_some() && mask_src.is_some() {
        dev.images
            .not_ready("/Interpolate of an image with a stream /Mask (not measured)");
        return Ok(());
    }
    let open = match &mask_src {
        Some(src) => {
            let rect = visible.intersect(&placement.bounds());
            match mask_raster(dev, src, &ctm, &layout, rect, work)? {
                Some(raster) => Some(raster),
                None => return Ok(()),
            }
        }
        None => None,
    };
    if let Some(interp) = interp {
        if sgray.is_some() {
            dev.images
                .not_ready("/Interpolate of JPX colr 17 (the table is by bytes, M4)");
            return Ok(());
        }
        if let ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } = &*space
        {
            if layout.bits > 8 {
                dev.images
                    .not_ready("/Interpolate of a 16-bit Indexed (§4.4 'Not checked')");
                return Ok(());
            }
            // Байт записи масштабируется к области компоненты базы (ISO 32000-1 §8.6.6.3):
            // у Lab и ICCBased область не [0, 1], а выход фильтра — f32(v / 32 760) в [0, 1];
            // путь `Indexed` перевода цвета у Lab — как gs, b/255 (S1-15). Не сделано.
            // `gray: KOnly` (S1-54 Ч1б): a replaced base is DeviceGray.
            if matches!(**base, ColorSpace::Lab(_) | ColorSpace::IccBased { .. })
                && !dev.gray_replaced(base)?
            {
                dev.images.not_ready(
                    "/Interpolate of Indexed with a Lab or ICCBased base (the area of the base component)",
                );
                return Ok(());
            }
            // Номер записи — сам отсчёт (§4.4 п. 1, замер при /Decode по умолчанию);
            // иной /Decode не замерен.
            let full = ((1u32 << layout.bits) - 1) as f32;
            if opened.decode().pair(0) != Some((0.0, full)) {
                dev.images
                    .not_ready("/Interpolate of Indexed with a non-default /Decode (not measured)");
                return Ok(());
            }
            let Some(palette) = palette(dev, base, *hival, lookup)? else {
                return Ok(());
            };
            // Палитра до фильтра: числа — компоненты базы.
            let mut colors = Colors::new(
                dev,
                Arc::new((**base).clone()),
                None,
                intent,
                state.overprint.fill,
                &layout,
                base.components(),
            )?;
            return interpolated(
                dev,
                opened,
                &layout,
                &interp,
                &mut colors,
                Some(&palette),
                area,
                visible,
                work,
            );
        }
        let mut colors = Colors::new(
            dev,
            space,
            sgray,
            intent,
            state.overprint.fill,
            &layout,
            usize::from(layout.components),
        )?;
        return interpolated(
            dev,
            opened,
            &layout,
            &interp,
            &mut colors,
            None,
            area,
            visible,
            work,
        );
    }
    let mut colors = Colors::new(
        dev,
        space,
        sgray,
        intent,
        state.overprint.fill,
        &layout,
        usize::from(layout.components),
    )?;
    let decode = opened.decode().clone();
    let color_key = opened.color_key().cloned().filter(|_| masks);
    let comps = usize::from(layout.components);
    let mut numbers = vec![0f32; comps];
    // С7 S1-15 у изображения: индекс `Indexed` — к ближайшему целому от числа по `/Decode`
    // в double (ISO 32000-1 §8.6.6.3); где gs (§3.7) решил бы иначе — запись раз на
    // страницу (решение 2026-11-29 «стандарт сильнее gs»; X3, X4).
    let hival = match &*colors.space {
        ColorSpace::Indexed { hival, .. } => Some(*hival),
        _ => None,
    };
    let mut differs = false;
    // 16-битные отсчёты в мягкой маске 8-битного стека — к 8 битам ⌊255·v + ½⌋ до перевода
    // (замер шага 5, `method/m_img16.py`: μ = ⌊s/257 + ½⌋ у 256 из 256). У 16-битного стека
    // — как есть (бриф S1-30, Р3; M2).
    let eight = layout.bits == 16 && dev.compose_in_mask() && !compose_sixteen(dev);
    // 16-битный стек, серый маски, Gray, RGB, CMYK (бриф S1-30, Р3; M2, M2г, замер M2д
    // шага 6): значение маски — от самого 16-битного отсчёта s (число по `/Decode` в
    // double), а не от `frac` §3.5 пути цвета (он теряет младший бит s).
    let exact16 = colors.mask16 == Some(16) && mask16_model(&colors.space).is_some();
    let vis = visible.intersect(&placement.bounds());
    let mut failure: Option<Error> = None;
    let notes = opened.rows(work, |j, row| {
        if failure.is_some() || vis.is_empty() {
            return Flow::Continue;
        }
        let left = dev.limits.work.saturating_sub(dev.spent.work);
        let mut inner: Option<Error> = None;
        let spans = placement.row_spans(j, &vis, left, |y, x0, x1, i| {
            if inner.is_some() {
                return;
            }
            if color_key.as_ref().is_some_and(|k| k.hides(row, i)) {
                return;
            }
            decode.numbers(row, i, &mut numbers);
            if exact16 {
                for (c, n) in numbers.iter_mut().enumerate() {
                    *n = decode.exact(row, i, c) as f32;
                }
            }
            if eight {
                for n in numbers.iter_mut() {
                    *n = (*n * 255.0).round() / 255.0;
                }
            }
            if let (Some(hival), Some(first)) = (hival, numbers.first_mut()) {
                let standard = indexed_index(decode.exact(row, i, 0), hival);
                differs |= standard != ifpdf_image::index(*first, hival);
                *first = f32::from(standard);
            }
            let result = colors.get(dev, &numbers).and_then(|slot| match slot {
                Some(k) => {
                    let (values, mask) = colors.slot(k);
                    span(dev, area, y, x0, x1, values, mask, None, open.as_ref())
                }
                None => Ok(()),
            });
            if let Err(error) = result {
                inner = Some(error);
            }
        });
        let result = match (spans, inner) {
            (_, Some(error)) => Err(error),
            (Ok(done), None) => charge(dev, done),
            (Err(error), None) => Err(dev.raster_error(error)),
        };
        if let Err(error) = result {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    if differs {
        push(&mut dev.images.notes.standard, INDEX_NOTE.into());
    }
    finish(dev, notes, failure, colors.memory())
}

/// Итог строк изображения: ошибка прохода — отказ страницы; виды — в счёт страницы.
fn finish(
    dev: &mut Device<'_>,
    notes: Result<ifpdf_image::Notes, ifpdf_image::Error>,
    failure: Option<Error>,
    memory: u64,
) -> Result<(), Error> {
    let now = dev
        .memory_now()
        .saturating_add(dev.images.held)
        .saturating_add(memory);
    dev.spent.memory = dev.spent.memory.max(now);
    if let Some(error) = failure {
        return Err(error);
    }
    match notes {
        Ok(notes) => {
            dev.images.add(notes);
            Ok(())
        }
        Err(error) => refused(dev, error),
    }
}

/// Работа выборки или фильтра — в счёт страницы.
fn charge(dev: &mut Device<'_>, work: u64) -> Result<(), Error> {
    dev.spent.work = dev.spent.work.saturating_add(work);
    if dev.spent.work > dev.limits.work {
        return Err(Error::Limit {
            what: "work",
            need: dev.spent.work,
            limit: dev.limits.work,
        });
    }
    Ok(())
}

/// Память `need` изображения сверх занятого (`memory_now`, `held` и ещё не взятого
/// `extra`) — до выделения против `limits.memory`, в `Spent::memory`; дальше — в `held`.
fn hold(dev: &mut Device<'_>, extra: u64, need: u64) -> Result<(), Error> {
    let total = dev
        .memory_now()
        .saturating_add(dev.images.held)
        .saturating_add(extra)
        .saturating_add(need);
    if total > dev.limits.memory {
        // В оценку — занятое до отказа (без `need`).
        dev.spent.memory = dev.spent.memory.max(total.saturating_sub(need));
        return Err(Error::Limit {
            what: "memory",
            need: total,
            limit: dev.limits.memory,
        });
    }
    dev.images.held = dev.images.held.saturating_add(need);
    dev.spent.memory = dev.spent.memory.max(total);
    Ok(())
}

/// Отдать `n` байт из `held`.
fn release(dev: &mut Device<'_>, n: u64) {
    dev.images.held = dev.images.held.saturating_sub(n);
}

/// Выход кодека (DCT, JPX, JBIG2, CCITT) — изображение целиком до строк (ревью диффа
/// части 3, п. 2): row_bytes · H и память кодека по заголовкам (`Layout::codec_memory`).
fn codec_output(layout: &Layout) -> u64 {
    match layout.codec {
        ifpdf_image::Codec::None => 0,
        _ => (layout.row_bytes as u64)
            .saturating_mul(u64::from(layout.height))
            .saturating_add(layout.codec_memory),
    }
}

/// Строка входа фильтра — только отсчёты [`Filter::columns`] (ревью диффа части 3, п. 1):
/// память до выделения, сверх `extra` (кеш цветов, фильтр).
fn filter_row(
    dev: &mut Device<'_>,
    filter: &Filter,
    comps: usize,
    extra: u64,
) -> Result<(std::ops::Range<u32>, Vec<u16>), Error> {
    let columns = filter.columns();
    let len = columns.len().saturating_mul(comps);
    hold(dev, extra, (len as u64).saturating_mul(2))?;
    Ok((columns, vec![0u16; len]))
}

fn branch(layout: &Layout) -> Branch {
    match layout.branch {
        ifpdf_image::Branch::Mono => Branch::Mono,
        ifpdf_image::Branch::Color => Branch::Color,
        ifpdf_image::Branch::Frac => Branch::Frac,
    }
}

/// Пространство изображения: словарь главнее; JPX без `/ColorSpace` — по `colr` (Р11, М4):
/// 12 — DeviceCMYK, 18 — DeviceRGB (или `/DefaultRGB` потока, S1-34), 16 — ICCBased с `sRGB.icc` рецепта (у gs равно
/// DeviceRGB при нём, М4), 17 — таблица [`sgray`] (8 бит, профиль вывода рецепта).
/// Неготовое — вид R7+ и `None`.
fn image_space(
    dev: &mut Device<'_>,
    image: &Image,
    layout: &Layout,
    intent: Intent,
) -> Option<(Arc<ColorSpace>, Option<&'static sgray::Table>)> {
    use ifpdf_image::JpxColor;
    let space = match (&image.space, &layout.jpx) {
        (Some(space), _) => return Some((space.clone(), None)),
        // `colr` 12 — DeviceCMYK: `/DefaultCMYK` потока заменяет (бриф S1-49, посадка 2,
        // шаг 0: `jpx_k_*`).
        (None, Some(JpxColor::Cmyk)) => match &image.default_cmyk {
            Some(space) => {
                let images = &mut dev.images;
                if !images.default_cmyk.iter().any(|s| Arc::ptr_eq(s, space)) {
                    images.default_cmyk.push(space.clone());
                }
                return Some((space.clone(), None));
            }
            None => ColorSpace::DeviceCMYK,
        },
        // `colr` 18 — DeviceRGB: `/DefaultRGB` потока заменяет, `colr` 16 — нет (замер gs
        // Ш0.6, бриф S1-34, Р10).
        (None, Some(JpxColor::Rgb)) => match &image.default_rgb {
            Some(space) => return Some((space.clone(), None)),
            None => ColorSpace::DeviceRGB,
        },
        (None, Some(JpxColor::SRgb)) if dev.recipe.rgb => ColorSpace::DeviceRGB,
        (None, Some(JpxColor::SRgb)) => {
            dev.images.not_ready(
                "JPX colr 16 with an RGB profile that is not the sRGB of the recipe (R11)",
            );
            return None;
        }
        (None, Some(JpxColor::SGray)) if !dev.recipe.output => {
            dev.images.not_ready(
                "JPX colr 17 with an output profile that is not the recipe of S1-15 (the table is only for it, R11)",
            );
            return None;
        }
        (None, Some(JpxColor::SGray)) if layout.bits != 8 => {
            dev.images.not_ready(
                "JPX colr 17 not 8 bits: gs tells more than 256 inputs apart, the input is not the high byte (M4)",
            );
            return None;
        }
        (None, Some(JpxColor::SGray)) => {
            return Some((Arc::new(ColorSpace::DeviceGray), Some(sgray::table(intent))));
        }
        (None, Some(JpxColor::Icc(_))) => {
            dev.images
                .not_ready("JPX with a file ICC profile (colr method 2) is not repeated");
            return None;
        }
        (None, None) => {
            dev.images.not_ready("image without a space");
            return None;
        }
    };
    Some((Arc::new(space), None))
}

/// Таблица Indexed для `/Interpolate` (§4.4 п. 1) — чтением `ifpdf-color`
/// ([`Converter::indexed_table`], ревью диффа части 3, п. 5): длинная — первые
/// (hival + 1)·m байт, короткая — жалоба gs того же вида, что у перевода цвета, и `None`;
/// в «черновике» — нули.
fn palette(
    dev: &mut Device<'_>,
    base: &ColorSpace,
    hival: u8,
    lookup: &Src,
) -> Result<Option<Vec<u8>>, Error> {
    match dev.converter.as_mut() {
        Some(converter) => Ok(converter.indexed_table(base, hival, lookup)?),
        None => Ok(None),
    }
}

/// `/Intent` изображения на время рисования (§8): имя из четырёх — его намерение,
/// другое имя — RelativeColorimetric (§8.6.5.8; интерпретатор отметил `pdf.content`),
/// без `/Intent` — намерение состояния.
fn image_intent(doc: &Document, image: &Image, state: &GState<'_>) -> Intent {
    let dict = match &image.dict {
        Src::Value(value) => value.dict(),
        Src::Inline(object) => object.as_dict(),
    };
    let name = dict
        .and_then(|d| d.get(b"Intent"))
        .and_then(|object| match object {
            Object::Name(name) => Some(name.clone()),
            Object::Ref(id) => doc
                .value(*id)
                .ok()
                .flatten()
                .and_then(|v| match v.object() {
                    Some(Object::Name(name)) => Some(name.clone()),
                    _ => None,
                }),
            _ => None,
        });
    match name {
        Some(name)
            if matches!(
                name.as_bytes(),
                b"Perceptual" | b"RelativeColorimetric" | b"Saturation" | b"AbsoluteColorimetric"
            ) =>
        {
            intent_of(&name)
        }
        // Неизвестное имя — RelativeColorimetric, не намерение состояния
        // (ISO 32000-2 §8.6.5.8; gs 10.08 рисует так же — `measurements.md` S1-50, сцена 6 (в)).
        Some(_) => Intent::RelativeColorimetric,
        None => intent_of(&state.intent),
    }
}

/// Поток `/Mask` изображения-XObject.
fn mask_source(doc: &Document, image: &Image) -> Result<Option<Src>, Error> {
    let Src::Value(value) = &image.dict else {
        return Ok(None);
    };
    let Some(object) = value.dict().and_then(|d| d.get(b"Mask")) else {
        return Ok(None);
    };
    let Object::Ref(id) = object else {
        return Ok(None);
    };
    Ok(doc
        .value(*id)?
        .filter(|v| v.stream().is_some())
        .map(Src::Value))
}

// ---------- цвет ----------

/// Кеш значений цвета изображения (Р6): ключ — числа отсчёта (биты float32), значение —
/// значения всех плоскостей и маска рисуемых. Прямое отображение по хешу ключа:
/// вытеснение — перезапись, итог от порядка не зависит (перевод — чистая функция чисел).
struct Colors {
    space: Arc<ColorSpace>,
    /// JPX `colr` 17: таблица вместо перевода (Р11).
    sgray: Option<&'static sgray::Table>,
    intent: Intent,
    flag: bool,
    comps: usize,
    planes: usize,
    ink: Ink,
    /// Ключи (по `comps`), значения (по `planes`), маски (по `planes`) и исход слотов.
    keys: Vec<u32>,
    values: Vec<u16>,
    masks: Vec<bool>,
    state: Vec<u8>,
    scratch: Vec<f32>,
    /// 16-битный стек, цель — мягкая маска: бит на отсчёт (значение маски — [`mask16`]).
    mask16: Option<u8>,
}

/// Стек компоновщика 16 бит (бриф S1-30).
fn compose_sixteen(dev: &Device<'_>) -> bool {
    dev.compose.as_ref().is_some_and(|c| c.sixteen())
}

/// Значение маски 16-битного стека от отсчёта изображения (бриф S1-30, Р3; замеры M2 и
/// M2г, `docs/tasks/S1-30/measurements.md`); `None` — как у перевода цвета (8-битное серое
/// — cv(frac₈(v)), то есть путь K от v/255; прочие пространства и разрядности не замерены).
/// - серое 16 бит — сам отсчёт s;
/// - RGB и CMYK 16 бит — связь служебным профилем маски от s как есть
///   (`mask::image_value16`);
/// - RGB и CMYK 8 бит — 257 · `mask::image_value` (8-битное значение маски × 257).
///
/// Отсчёт — из числа после `/Decode`: s = ⌊65535·n + ½⌋, b = ⌊255·n + ½⌋.
fn mask16(
    space: &ColorSpace,
    numbers: &[f32],
    bits: u8,
    intent: Intent,
) -> Result<Option<u16>, Error> {
    use ifpdf_color::Model;
    let Some(model) = mask16_model(space) else {
        return Ok(None);
    };
    let level = |n: f32, max: f32| (f64::from(n.clamp(0.0, 1.0)) * f64::from(max) + 0.5).floor();
    if model == Model::Gray {
        return Ok(
            (bits == 16).then(|| level(numbers.first().copied().unwrap_or(0.0), 65535.0) as u16)
        );
    }
    let failed = |e: ifpdf_color::LinkError| {
        Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            format!("link of the 16-bit image mask: {e}"),
        ))
    };
    let link = ifpdf_color::mask::profiles()
        .and_then(|p| p.device(model, intent))
        .map_err(failed)?;
    let n = model.channels();
    match bits {
        16 => {
            let s: Vec<u16> = numbers
                .iter()
                .take(n)
                .map(|&v| level(v, 65535.0) as u16)
                .collect();
            Ok(Some(
                ifpdf_color::mask::image_value16(link, &s).map_err(failed)?,
            ))
        }
        8 => {
            let b: Vec<u8> = numbers
                .iter()
                .take(n)
                .map(|&v| level(v, 255.0) as u8)
                .collect();
            let m = ifpdf_color::mask::image_value(link, &b).map_err(failed)?;
            Ok(Some(u16::from(m) * 257))
        }
        _ => Ok(None),
    }
}

/// Модель служебного профиля маски для [`mask16`]: Gray, RGB, CMYK (Device и ICCBased).
fn mask16_model(space: &ColorSpace) -> Option<ifpdf_color::Model> {
    use ifpdf_color::Model;
    match space {
        ColorSpace::DeviceGray | ColorSpace::IccBased { n: 1, .. } => Some(Model::Gray),
        ColorSpace::DeviceRGB | ColorSpace::IccBased { n: 3, .. } => Some(Model::Rgb),
        ColorSpace::DeviceCMYK | ColorSpace::IccBased { n: 4, .. } => Some(Model::Cmyk),
        _ => None,
    }
}

/// Слот пуст / рисует / не рисует.
const EMPTY: u8 = 0;
const INK: u8 = 1;
const NONE: u8 = 2;

impl Colors {
    fn new(
        dev: &Device<'_>,
        space: Arc<ColorSpace>,
        sgray: Option<&'static sgray::Table>,
        intent: Intent,
        flag: bool,
        layout: &Layout,
        comps: usize,
    ) -> Result<Colors, Error> {
        let comps = comps.max(1);
        let planes = dev.ink_planes();
        // Входов не больше 2^(bpc·n) — у одной компоненты до 8 бит кеш — таблица.
        let inputs = 1u64
            .checked_shl(u32::from(layout.bits) * comps as u32)
            .unwrap_or(u64::MAX);
        let per = (comps * 4 + planes * 3 + 1) as u64;
        let budget = dev.limits.image_cache / per.max(1);
        // Разных чисел у выборки не больше отсчётов изображения: малому — малый кеш (у
        // фильтра чисел больше — не меньше 4 096 мест).
        let samples = (u64::from(layout.width) * u64::from(layout.height)).max(4096);
        let slots = inputs.min(1 << 16).min(budget).min(samples).max(1) as usize;
        let ink = dev.ink.clone();
        Ok(Colors {
            space,
            sgray,
            intent,
            flag,
            comps,
            planes,
            ink,
            keys: vec![0; slots * comps],
            values: vec![0; slots * planes],
            masks: vec![false; slots * planes],
            state: vec![EMPTY; slots],
            scratch: vec![0.0; comps],
            // Только серый маски (в группе маски с `/CS` — каналы её пространства, правило
            // перевода цвета).
            mask16: (compose_sixteen(dev)
                && sgray.is_none()
                && dev
                    .converter
                    .as_ref()
                    .is_some_and(|c| matches!(c.target(), ifpdf_color::Target::MaskGray)))
            .then_some(layout.bits),
        })
    }

    fn memory(&self) -> u64 {
        (self.keys.len() * 4 + self.values.len() * 2 + self.masks.len() + self.state.len()) as u64
    }

    fn slot(&self, k: usize) -> (&[u16], &[bool]) {
        let (p, a) = (self.planes, k * self.planes);
        (
            self.values.get(a..a + p).unwrap_or(&[]),
            self.masks.get(a..a + p).unwrap_or(&[]),
        )
    }

    /// Слот цвета чисел `numbers`; `None` — не рисуется (ничего, отмена «черновика»,
    /// жалоба gs или неготовый вид перевода цвета — их виды у переводчика).
    fn get(&mut self, dev: &mut Device<'_>, numbers: &[f32]) -> Result<Option<usize>, Error> {
        let slots = self.state.len();
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &n in numbers.iter().take(self.comps) {
            hash = (hash ^ u64::from(n.to_bits())).wrapping_mul(0x0100_0000_01b3);
        }
        let k = (hash ^ (hash >> 29)) as usize % slots;
        let at = k * self.comps;
        let same = self.state.get(k).is_some_and(|&s| s != EMPTY)
            && self
                .keys
                .get(at..at + self.comps)
                .is_some_and(|key| key.iter().zip(numbers).all(|(a, b)| *a == b.to_bits()));
        if !same {
            self.compute(dev, numbers, k)?;
        }
        Ok((self.state.get(k) == Some(&INK)).then_some(k))
    }

    fn compute(&mut self, dev: &mut Device<'_>, numbers: &[f32], k: usize) -> Result<(), Error> {
        for (slot, &n) in self.scratch.iter_mut().zip(numbers) {
            *slot = n;
        }
        let at = k * self.comps;
        for (slot, n) in self
            .keys
            .get_mut(at..at + self.comps)
            .unwrap_or_default()
            .iter_mut()
            .zip(numbers)
        {
            *slot = n.to_bits();
        }
        let painted = match (dev.converter.as_mut(), self.sgray) {
            // `colr` 17: маска рисуемых — как у DeviceCMYK-изображения (OPM 0), значения
            // процессных — из таблицы (16 бит устройства; 8 бит — `>> 8`, М4).
            (Some(converter), Some(table)) => {
                let painted = image_color(
                    converter,
                    &Arc::new(ColorSpace::DeviceCMYK),
                    &[0.0; 4],
                    self.intent,
                    self.flag,
                    &mut self.ink,
                )?;
                let input = sgray::input(self.scratch.first().copied().unwrap_or(0.0));
                let row = table.get(input).copied().unwrap_or([0; 4]);
                for (slot, &v) in self.ink.values.iter_mut().zip(&row) {
                    *slot = v;
                }
                painted
            }
            (Some(converter), None) => image_color(
                converter,
                &self.space,
                &self.scratch,
                self.intent,
                self.flag,
                &mut self.ink,
            )?,
            (None, _) => Painted::Nothing,
        };
        if painted == Painted::Unready {
            dev.unready.insert(space_feature(&self.space));
        }
        let ink = painted == Painted::Ink;
        if let Some(bits) = self.mask16
            && ink
            && let Some(m) = mask16(&self.space, &self.scratch, bits, self.intent)?
            && let Some(slot) = self.ink.values.first_mut()
        {
            *slot = m;
        }
        if let Some(state) = self.state.get_mut(k) {
            *state = if ink { INK } else { NONE };
        }
        let a = k * self.planes;
        if let (Some(values), Some(masks)) = (
            self.values.get_mut(a..a + self.planes),
            self.masks.get_mut(a..a + self.planes),
        ) {
            for (plane, (v, m)) in values.iter_mut().zip(masks.iter_mut()).enumerate() {
                *v = self.ink.values.get(plane).copied().unwrap_or(0);
                *m = ink && self.ink.is_drawn(plane);
            }
        }
        Ok(())
    }
}

/// Перевод цвета отсчёта: у изображения OPM на время рисования 0 (§8, M6, M7).
fn image_color(
    converter: &mut Converter<'_>,
    space: &Arc<ColorSpace>,
    numbers: &[f32],
    intent: Intent,
    flag: bool,
    ink: &mut Ink,
) -> Result<Painted, Error> {
    Ok(converter.image(space, numbers, intent, flag, 0, ink)?)
}

// ---------- покраска ----------

/// Пролёт [x0, x1) строки y значениями `values` по маске `mask`: обтравка (§2.9) — к
/// выбранным пикселям, маска `/Mask` — к пролёту; источник «плавного цвета» — `source`.
#[allow(clippy::too_many_arguments)]
fn span(
    dev: &mut Device<'_>,
    area: &Area,
    y: i32,
    x0: i32,
    x1: i32,
    values: &[u16],
    mask: &[bool],
    source: Option<Smooth>,
    open: Option<&MaskRaster>,
) -> Result<(), Error> {
    // Трафарет узором-плиткой: отрезок — в область (бриф S1-49, посадка 3).
    if dev.tiling_collecting() {
        return match area {
            Area::Rect(r) => {
                if y >= r.y0 && y < r.y1 {
                    dev.tiling_span(y, x0.max(r.x0), x1.min(r.x1))?;
                }
                Ok(())
            }
            Area::Runs(runs) => {
                let row = runs.row(y);
                let first = row.partition_point(|&[_, b]| b <= x0);
                for &[a, b] in row.get(first..).unwrap_or_default() {
                    if a >= x1 {
                        break;
                    }
                    dev.tiling_span(y, a.max(x0), b.min(x1))?;
                }
                Ok(())
            }
        };
    }
    match area {
        Area::Rect(r) => {
            if y >= r.y0 && y < r.y1 {
                let (a, b) = (x0.max(r.x0), x1.min(r.x1));
                if a < b {
                    masked(dev, y, a, b, values, mask, source, open)?;
                }
            }
        }
        Area::Runs(runs) => {
            // Отрезки строки — по возрастанию, без пересечений: первый, что кончается
            // правее x0, — поиском, до первого, что начинается не левее x1 (ревью диффа
            // части 3, п. 4).
            let row = runs.row(y);
            let first = row.partition_point(|&[_, b]| b <= x0);
            for &[a, b] in row.get(first..).unwrap_or_default() {
                if a >= x1 {
                    break;
                }
                let (a, b) = (a.max(x0), b.min(x1));
                if a < b {
                    masked(dev, y, a, b, values, mask, source, open)?;
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn masked(
    dev: &mut Device<'_>,
    y: i32,
    x0: i32,
    x1: i32,
    values: &[u16],
    mask: &[bool],
    source: Option<Smooth>,
    open: Option<&MaskRaster>,
) -> Result<(), Error> {
    let Some(open) = open else {
        return write(dev, y, x0, x1, values, mask, source);
    };
    let mut x = x0;
    while x < x1 {
        while x < x1 && !open.at(y, x) {
            x += 1;
        }
        let start = x;
        while x < x1 && open.at(y, x) {
            x += 1;
        }
        if start < x {
            write(dev, y, start, x, values, mask, source)?;
        }
    }
    Ok(())
}

/// Запись пролёта в плоскости: плоскость выделяется при первом значении не 0 (Р16).
fn write(
    dev: &mut Device<'_>,
    y: i32,
    x0: i32,
    x1: i32,
    values: &[u16],
    mask: &[bool],
    source: Option<Smooth>,
) -> Result<(), Error> {
    if dev.composing() {
        return dev.compose_image_span(y, x0, x1, values, mask);
    }
    let (Ok(y), Ok(x0), Ok(x1)) = (usize::try_from(y), usize::try_from(x0), usize::try_from(x1))
    else {
        return Ok(());
    };
    let count = (x1 - x0) as u64;
    pixels(dev, count)?;
    dev.target.span(y as i32, (x0, x1), values, mask, source)
}

/// Отсчётов за страницу ([`crate::Limits::pixels`]).
fn pixels(dev: &mut Device<'_>, count: u64) -> Result<(), Error> {
    let pixels = dev.spent.pixels.saturating_add(count);
    if pixels > dev.limits.pixels {
        return Err(Error::Limit {
            what: "pixels",
            need: pixels,
            limit: dev.limits.pixels,
        });
    }
    dev.spent.pixels = pixels;
    Ok(())
}

/// Пиксель в области обтравки.
fn inside(area: &Area, y: i32, x: i32) -> bool {
    match area {
        Area::Rect(r) => y >= r.y0 && y < r.y1 && x >= r.x0 && x < r.x1,
        Area::Runs(runs) => {
            let row = runs.row(y);
            row.get(row.partition_point(|&[_, b]| b <= x))
                .is_some_and(|&[a, _]| a <= x)
        }
    }
}

/// Смешение покрытия `ImageMask` в пикселе (x, y) (§4.4 п. 7): по каждой рисуемой
/// плоскости новое = [`blend`](старое, C, a) в 16-битных значениях.
fn coverage(
    dev: &mut Device<'_>,
    area: &Area,
    y: i32,
    x: i32,
    a: u8,
    values: &[u16],
    mask: &[bool],
) -> Result<(), Error> {
    if a == 0 || !inside(area, y, x) {
        return Ok(());
    }
    let (Ok(_), Ok(xu)) = (usize::try_from(y), usize::try_from(x)) else {
        return Ok(());
    };
    pixels(dev, 1)?;
    dev.target.cover(y, xu, a, values, mask)
}

// ---------- маска /Mask ----------

/// Растр маски `/Mask` разрешения устройства в прямоугольнике `rect` (§5.2): пиксель
/// открыт, если его центр покрыт открывающим отсчётом маски (ветка 1 бит, [a, b), сдвиг
/// в 1 отсчёт, без подгонки).
struct MaskRaster {
    rect: PixelRect,
    width: usize,
    bits: Vec<u64>,
}

impl MaskRaster {
    fn at(&self, y: i32, x: i32) -> bool {
        let r = &self.rect;
        if y < r.y0 || y >= r.y1 || x < r.x0 || x >= r.x1 {
            return false;
        }
        let i = (y - r.y0) as usize * self.width + (x - r.x0) as usize;
        self.bits
            .get(i / 64)
            .is_some_and(|word| word >> (i % 64) & 1 == 1)
    }

    fn set(&mut self, y: i32, x0: i32, x1: i32) {
        let r = self.rect;
        let (x0, x1) = (x0.max(r.x0), x1.min(r.x1));
        if y < r.y0 || y >= r.y1 || x0 >= x1 {
            return;
        }
        let row = (y - r.y0) as usize * self.width;
        for x in x0..x1 {
            let i = row + (x - r.x0) as usize;
            if let Some(word) = self.bits.get_mut(i / 64) {
                *word |= 1 << (i % 64);
            }
        }
    }
}

/// Растр маски `/Mask` потока `src` у изображения `layout` с матрицей `ctm`; `None` —
/// маска не рисуется (вид записан).
fn mask_raster(
    dev: &mut Device<'_>,
    src: &Src,
    ctm: &[f32; 6],
    layout: &Layout,
    rect: PixelRect,
    work: &mut Data,
) -> Result<Option<MaskRaster>, Error> {
    let doc: &Document = dev.doc;
    let limits = image_limits(dev);
    let opened = match ifpdf_image::open_mask(doc, src, &limits, work) {
        Ok(opened) => opened,
        Err(error) => return refused(dev, error).map(|()| None),
    };
    let mut opened = Reader::new(dev, src, false, opened);
    let result = mask_rows(dev, ctm, layout, rect, work, &mut opened);
    opened.keep(dev);
    result
}

/// [`mask_raster`] открытой маски.
fn mask_rows(
    dev: &mut Device<'_>,
    ctm: &[f32; 6],
    layout: &Layout,
    rect: PixelRect,
    work: &mut Data,
    opened: &mut Reader<'_>,
) -> Result<Option<MaskRaster>, Error> {
    let mask = opened.layout();
    let width = rect.x1.saturating_sub(rect.x0).max(0) as usize;
    let height = rect.y1.saturating_sub(rect.y0).max(0) as usize;
    // Растр маски живёт до конца изображения; выход кодека маски — до конца её строк.
    let need = (width as u64 * height as u64).div_ceil(64) * 8;
    hold(dev, 0, need)?;
    let output = codec_output(&mask);
    hold(dev, 0, output)?;
    let mut raster = MaskRaster {
        rect,
        width,
        bits: vec![0; (width * height).div_ceil(64)],
    };
    let placement = Placement::new(
        ctm,
        mask.width,
        mask.height,
        Branch::Mono,
        Kind::Mask {
            width: layout.width,
            height: layout.height,
        },
        context(dev),
        &Rules::default(),
    )
    .with_offset(dev.offset().0, dev.offset().1);
    let decode = opened.decode().clone();
    let vis = rect.intersect(&placement.bounds());
    let mut failure: Option<Error> = None;
    let mut number = [0f32; 1];
    let notes = opened.rows(work, |j, row| {
        if failure.is_some() || vis.is_empty() {
            return Flow::Continue;
        }
        let left = dev.limits.work.saturating_sub(dev.spent.work);
        let spans = placement.row_spans(j, &vis, left, |y, x0, x1, i| {
            decode.numbers(row, i, &mut number);
            if number[0] == 0.0 {
                raster.set(y, x0, x1);
            }
        });
        let result = match spans {
            Ok(done) => charge(dev, done),
            Err(error) => Err(dev.raster_error(error)),
        };
        if let Err(error) = result {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    // Маска с видом Г или R7+ (короткие или битые данные) — изображение не рисуется, а не
    // рисуется частично (ревью диффа части 3, п. 10).
    let skip = notes
        .as_ref()
        .map_or(true, |n| !n.repairs.is_empty() || !n.not_ready.is_empty());
    finish(dev, notes, failure, 0)?;
    release(dev, output);
    Ok((!skip).then_some(raster))
}

// ---------- /Interpolate ----------

/// Изображение с `/Interpolate` (§4.4, вариант (А) Р9): фильтр видимой части выхода по
/// компонентам исходного пространства, затем число по `/Decode` (п. 6) и цвет.
#[allow(clippy::too_many_arguments)]
fn interpolated(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    layout: &Layout,
    interp: &Interpolation,
    colors: &mut Colors,
    palette: Option<&[u8]>,
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
) -> Result<(), Error> {
    // `Indexed` (1–8 бит, §4.4 п. 1): вход — байты записи палитры, номер — сам отсчёт;
    // фильтр — по компонентам базы, выход — число f32(v / 32 760) базы (п. 6).
    let comps = match palette {
        Some(_) => colors.comps,
        None => usize::from(layout.components),
    };
    let entries = palette.map_or(0, |p| p.len() / comps.max(1));
    // Маска «плавного цвета» — только у DeviceGray (Р9, Р14: порог 16 бит — путь K-кривой
    // DeviceGray на `psdcmyk16`; ревью диффа части 3, п. 9).
    let source = (palette.is_none() && matches!(*colors.space, ColorSpace::DeviceGray))
        .then_some(Smooth::Interpolate);
    let spec = FilterSpec {
        x: Axis {
            n: layout.width,
            m: interp.wout,
        },
        y: Axis {
            n: layout.height,
            m: interp.hout,
        },
        components: comps,
        depth: if layout.bits == 16 {
            Depth::Frac
        } else {
            Depth::Byte
        },
        target: Target::Image,
        reverse_row: interp.reverse_row,
    };
    let (cols, rows) = interp.ranges(&visible);
    let mut filter = new_filter(dev, &spec, cols.clone(), rows, colors.memory())?;
    let decode = opened.decode().clone();
    let (columns, mut input) = filter_row(dev, &filter, comps, colors.memory() + filter.memory())?;
    let mut numbers = vec![0f32; comps];
    let mut failure: Option<Error> = None;
    let notes = opened.rows(work, |j, row| {
        if failure.is_some() || !filter.needs().contains(&j) {
            return Flow::Continue;
        }
        for x in columns.clone() {
            let at = (x - columns.start) as usize * comps;
            let Some(slot) = input.get_mut(at..at + comps) else {
                continue;
            };
            match palette {
                Some(palette) => {
                    let index =
                        (sample(row, x, layout.bits) as usize).min(entries.saturating_sub(1));
                    for (c, v) in slot.iter_mut().enumerate() {
                        *v = u16::from(palette.get(index * comps + c).copied().unwrap_or(0));
                    }
                }
                None => decode.filter_input(row, x, slot),
            }
        }
        let mut inner: Option<Error> = None;
        let pushed = filter.push_window(j, columns.start, &input, |out_row, out| {
            if inner.is_some() {
                return;
            }
            for (n, col) in cols.clone().enumerate() {
                let (x, y) = interp.device(col, out_row);
                for (c, slot) in numbers.iter_mut().enumerate() {
                    let v = out.get(n * comps + c).copied().unwrap_or(0);
                    *slot = match palette {
                        Some(_) => f32::from(v) / 32760.0,
                        None => decode.filter_number(c, v),
                    };
                }
                let result = colors.get(dev, &numbers).and_then(|slot| match slot {
                    Some(k) => {
                        let (values, mask) = colors.slot(k);
                        span(dev, area, y, x, x + 1, values, mask, source, None)
                    }
                    None => Ok(()),
                });
                if let Err(error) = result {
                    inner = Some(error);
                    return;
                }
            }
        });
        let result = match (pushed, inner) {
            (_, Some(error)) => Err(error),
            (Ok(()), None) => Ok(()),
            (Err(error), None) => Err(dev.raster_error(error)),
        };
        if let Err(error) = result {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    let done = filter.work();
    let memory = colors.memory().saturating_add(filter.memory());
    if failure.is_none()
        && let Err(error) = charge(dev, done)
    {
        failure = Some(error);
    }
    finish(dev, notes, failure, memory)
}

/// Отсчёт `x` строки `row` при 1–8 битах (одна компонента).
fn sample(row: &[u8], x: u32, bits: u8) -> u32 {
    let bits = u32::from(bits.clamp(1, 8));
    let bit = x as usize * bits as usize;
    let byte = u32::from(row.get(bit / 8).copied().unwrap_or(0));
    let shift = 8 - bits - (bit % 8) as u32;
    (byte >> shift) & ((1 << bits) - 1)
}

/// Фильтр в остатке работы и памяти страницы (сверх `held` байт изображения).
fn new_filter(
    dev: &Device<'_>,
    spec: &FilterSpec,
    cols: std::ops::Range<u32>,
    rows: std::ops::Range<u32>,
    held: u64,
) -> Result<Filter, Error> {
    let mut limits = dev.raster_limits();
    limits.memory = limits
        .memory
        .saturating_sub(held)
        .saturating_sub(dev.images.held);
    Filter::new(spec, cols, rows, &FilterRules::default(), &limits).map_err(|e| dev.raster_error(e))
}

// ---------- ImageMask ----------

/// `ImageMask` (§5.1, §4.3): цвет заливки состояния тем же переводом, что у пути, OPM
/// из состояния (M5); красит отсчёт с числом 0 по `/Decode`.
#[allow(clippy::too_many_arguments)]
fn stencil(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    opened: &mut Reader<'_>,
    layout: &Layout,
    ctm: &[f32; 6],
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
) -> Result<(), Error> {
    // Узор-плитка: отсчёты не красятся, а копят область (`span`).
    let collecting = dev.tiling_collecting();
    if !collecting && !dev.color(state)? {
        return Ok(());
    }
    let values = dev.ink.values.clone();
    let mask = dev.mask.clone();
    let decode = opened.decode().clone();
    let paints = |row: &[u8], i: u32| -> bool {
        let mut number = [0f32; 1];
        decode.numbers(row, i, &mut number);
        number[0] == 0.0
    };
    // Покрытие трафарета фильтром (§4.4 п. 7) под прозрачностью описания нет.
    if dev.composing()
        && image.interpolate
        && (ifpdf_raster::image::mask_upscale_on(ctm, layout.width, layout.height)
            || Placement::new(
                ctm,
                layout.width,
                layout.height,
                Branch::Mono,
                Kind::Stencil,
                context(dev),
                &Rules::default(),
            )
            .with_offset(dev.offset().0, dev.offset().1)
            .interpolates(true)
            .is_some())
    {
        dev.compose_unmodeled(
            "ImageMask with /Interpolate in the compositor (the coverage of §4.4 item 7 under transparency is not described)",
        );
        return Ok(());
    }
    // Покрытие фильтром даёт доли пикселя — у области узора-плитки их нет (gs не замерен).
    if collecting
        && image.interpolate
        && (ifpdf_raster::image::mask_upscale_on(ctm, layout.width, layout.height)
            || Placement::new(
                ctm,
                layout.width,
                layout.height,
                Branch::Mono,
                Kind::Stencil,
                context(dev),
                &Rules::default(),
            )
            .with_offset(dev.offset().0, dev.offset().1)
            .interpolates(true)
            .is_some())
    {
        dev.refuse_tiling(crate::device::TILING_STENCIL_INTERPOLATE);
        return Ok(());
    }
    if image.interpolate && ifpdf_raster::image::mask_upscale_on(ctm, layout.width, layout.height) {
        return draw_upscaled_mask(
            dev, opened, layout, ctm, &values, &mask, area, visible, work, &decode,
        );
    }
    let placement = Placement::new(
        ctm,
        layout.width,
        layout.height,
        Branch::Mono,
        Kind::Stencil,
        context(dev),
        &Rules::default(),
    )
    .with_offset(dev.offset().0, dev.offset().1);
    if let Some(interp) = placement.interpolates(image.interpolate) {
        return mask_coverage(
            dev,
            opened,
            layout.width,
            layout.height,
            &interp,
            &values,
            &mask,
            area,
            visible,
            work,
            |input: &mut [u16], row: &[u8], start: u32| {
                for (i, slot) in (start..).zip(input.iter_mut()) {
                    *slot = if paints(row, i) { 255 } else { 0 };
                }
            },
        );
    }
    let vis = visible.intersect(&placement.bounds());
    let mut failure: Option<Error> = None;
    let notes = opened.rows(work, |j, row| {
        if failure.is_some() || vis.is_empty() {
            return Flow::Continue;
        }
        let result = stencil_row(dev, &placement, j, &vis, area, &values, &mask, |i| {
            paints(row, i)
        });
        if let Err(error) = result {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    finish(dev, notes, failure, 0)
}

/// Строка трафарета ближайшим соседом.
#[allow(clippy::too_many_arguments)]
fn stencil_row(
    dev: &mut Device<'_>,
    placement: &Placement,
    j: u32,
    vis: &PixelRect,
    area: &Area,
    values: &[u16],
    mask: &[bool],
    paints: impl Fn(u32) -> bool,
) -> Result<(), Error> {
    let left = dev.limits.work.saturating_sub(dev.spent.work);
    let mut inner: Option<Error> = None;
    let spans = placement.row_spans(j, vis, left, |y, x0, x1, i| {
        if inner.is_none() && paints(i) {
            inner = span(dev, area, y, x0, x1, values, mask, None, None).err();
        }
    });
    match (spans, inner) {
        (_, Some(error)) => Err(error),
        (Ok(done), None) => charge(dev, done),
        (Err(error), None) => Err(dev.raster_error(error)),
    }
}

/// Покрытие `ImageMask` фильтром (§4.4 п. 7): вход — 255 у красящего отсчёта, выход —
/// покрытие a, смешение с цветом заливки. `fill(input, row, start)` — вход строки с
/// отсчёта `start`.
#[allow(clippy::too_many_arguments)]
fn mask_coverage(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    width: u32,
    height: u32,
    interp: &Interpolation,
    values: &[u16],
    mask: &[bool],
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
    fill: impl Fn(&mut [u16], &[u8], u32),
) -> Result<(), Error> {
    let spec = FilterSpec {
        x: Axis {
            n: width,
            m: interp.wout,
        },
        y: Axis {
            n: height,
            m: interp.hout,
        },
        components: 1,
        depth: Depth::Byte,
        target: Target::Mask,
        reverse_row: interp.reverse_row,
    };
    let (cols, rows) = interp.ranges(&visible);
    let mut filter = new_filter(dev, &spec, cols.clone(), rows, 0)?;
    let (columns, mut input) = filter_row(dev, &filter, 1, filter.memory())?;
    let mut failure: Option<Error> = None;
    let mut push_row = |dev: &mut Device<'_>, j: u32, row: &[u8]| -> Result<(), Error> {
        if !filter.needs().contains(&j) {
            return Ok(());
        }
        fill(&mut input, row, columns.start);
        let mut inner: Option<Error> = None;
        let pushed = filter.push_window(j, columns.start, &input, |out_row, out| {
            for (n, col) in cols.clone().enumerate() {
                if inner.is_some() {
                    return;
                }
                let (x, y) = interp.device(col, out_row);
                let a = out.get(n).copied().unwrap_or(0).min(255) as u8;
                inner = coverage(dev, area, y, x, a, values, mask).err();
            }
        });
        match (pushed, inner) {
            (_, Some(error)) => Err(error),
            (Ok(()), None) => Ok(()),
            (Err(error), None) => Err(dev.raster_error(error)),
        }
    };
    let notes = opened.rows(work, |j, row| {
        if failure.is_some() {
            return Flow::Continue;
        }
        if let Err(error) = push_row(dev, j, row) {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    drop(push_row);
    let done = filter.work();
    let memory = filter.memory();
    if failure.is_none()
        && let Err(error) = charge(dev, done)
    {
        failure = Some(error);
    }
    finish(dev, notes, failure, memory)
}

/// `ImageMask` с `/Interpolate` при s > 2 (§4.3): маска целиком, сглаживающее увеличение в
/// 4w × 4h, затем по §2 — ближайшим соседом (наклон, выход ровно 4w × 4h, нулевой выход)
/// или покрытием фильтра; уменьшение маски 4w × 4h (2 < s < 4) — R7+.
#[allow(clippy::too_many_arguments)]
fn draw_upscaled_mask(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    layout: &Layout,
    ctm: &[f32; 6],
    values: &[u16],
    mask: &[bool],
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
    decode: &Decode,
) -> Result<(), Error> {
    let (w, h) = (layout.width, layout.height);
    let (big_w, big_h) = (u64::from(w) * 4, u64::from(h) * 4);
    let input = (layout.row_bytes as u64).saturating_mul(u64::from(h));
    let output = big_w.div_ceil(8).saturating_mul(big_h);
    // Увеличение ×16 — до выделения (A5).
    if output > dev.limits.image_bytes || big_w > u64::from(u32::MAX) || big_h > u64::from(u32::MAX)
    {
        return Err(Error::Limit {
            what: "image_bytes",
            need: output,
            limit: dev.limits.image_bytes,
        });
    }
    hold(dev, 0, input.saturating_add(output))?;
    // Работа сглаживающего увеличения — 16·w·h отсчётов выхода, до разжатия (ревью диффа
    // части 3, п. 3).
    charge(dev, big_w.saturating_mul(big_h))?;
    let big = Placement::new(
        ctm,
        big_w as u32,
        big_h as u32,
        Branch::Mono,
        Kind::Stencil,
        context(dev),
        &Rules::default(),
    )
    .with_offset(dev.offset().0, dev.offset().1);
    let interp = big.interpolates(true);
    if interp.as_ref().is_some_and(Interpolation::shrinks) {
        dev.images.not_ready(
            "mask downscale 4w × 4h (ImageMask with /Interpolate at 2 < s < 4, §4.4 'Not checked')",
        );
        return Ok(());
    }
    let mut bits: Vec<u8> = Vec::new();
    let notes = opened.rows(work, |_, row| {
        bits.extend_from_slice(row);
        Flow::Continue
    });
    let mut notes = match notes {
        Ok(notes) => notes,
        Err(error) => return refused(dev, error),
    };
    // Короткие данные (замер gs к ревью диффа части 3, п. 10, `method/m_short.py`): gs
    // молчит, берёт байт за /Length (М1) и дополняет строки единицами — не повторено: R7+
    // вместо Г «данных меньше», изображение не рисуется.
    if (bits.len() as u64) < input {
        notes
            .repairs
            .retain(|text| !text.starts_with("data is less than"));
        dev.images.add(notes);
        dev.images.not_ready(
            "mask upscale with short data: gs is silent, reads a byte past /Length and pads with ones (measurement, M1); not repeated",
        );
        return Ok(());
    }
    dev.images.add(notes);
    let scaled = ifpdf_image::upscale_mask(&bits, w, h, layout.row_bytes);
    drop(bits);
    release(dev, input);
    let out_row = big_w.div_ceil(8) as usize;
    let paints = |row: &[u8], i: u32| -> bool {
        let mut number = [0f32; 1];
        decode.numbers(row, i, &mut number);
        number[0] == 0.0
    };
    match interp {
        Some(interp) => {
            let spec = FilterSpec {
                x: Axis {
                    n: big_w as u32,
                    m: interp.wout,
                },
                y: Axis {
                    n: big_h as u32,
                    m: interp.hout,
                },
                components: 1,
                depth: Depth::Byte,
                target: Target::Mask,
                reverse_row: interp.reverse_row,
            };
            let (cols, rows) = interp.ranges(&visible);
            let mut filter = new_filter(dev, &spec, cols.clone(), rows, 0)?;
            let (columns, mut input) = filter_row(dev, &filter, 1, filter.memory())?;
            for (j, row) in scaled.chunks(out_row.max(1)).enumerate() {
                let j = j as u32;
                if !filter.needs().contains(&j) {
                    continue;
                }
                for (i, slot) in (columns.start..).zip(input.iter_mut()) {
                    *slot = if paints(row, i) { 255 } else { 0 };
                }
                let mut inner: Option<Error> = None;
                let pushed = filter.push_window(j, columns.start, &input, |out_row, out| {
                    for (n, col) in cols.clone().enumerate() {
                        if inner.is_some() {
                            return;
                        }
                        let (x, y) = interp.device(col, out_row);
                        let a = out.get(n).copied().unwrap_or(0).min(255) as u8;
                        inner = coverage(dev, area, y, x, a, values, mask).err();
                    }
                });
                if let Some(error) = inner {
                    return Err(error);
                }
                pushed.map_err(|e| dev.raster_error(e))?;
            }
            let done = filter.work();
            let now = dev
                .memory_now()
                .saturating_add(dev.images.held)
                .saturating_add(filter.memory());
            dev.spent.memory = dev.spent.memory.max(now);
            charge(dev, done)
        }
        None => {
            let vis = visible.intersect(&big.bounds());
            if vis.is_empty() {
                return Ok(());
            }
            for (j, row) in scaled.chunks(out_row.max(1)).enumerate() {
                stencil_row(dev, &big, j as u32, &vis, area, values, mask, |i| {
                    paints(row, i)
                })?;
            }
            Ok(())
        }
    }
}

/// Признаки, которые устройство встретило без переписи, — тип в `lib.rs`.
#[allow(dead_code)]
type Unexpected = Features;
