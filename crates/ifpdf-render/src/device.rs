//! Устройство: приёмник событий интерпретатора, обтравка по узлам цепочки с кешем,
//! заливка `ifpdf-raster`, перевод цвета `ifpdf-color` и покраска плоскостей по маске
//! рисуемых — оверпринт на растре (брифы S1-14, Р6, Р7, Р9, Р11, Р16; S1-15, Р2, Р3,
//! Р9, Р11). Текст — модуль [`text`] (бриф S1-18), обводка — модуль [`stroke`] (бриф
//! S1-24).

mod stroke;

pub(crate) mod compose;
mod text;
mod tiles;

pub(crate) use tiles::{TILING_INHERIT_ALPHA, TILING_OVERLAP_ALPHA, TILING_TT1_SPACING};

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::{Converter, Equivalent, Ink, Notes, Op, Painted, indexed_index};
use ifpdf_content::{
    Clip, Color, ColorSpace, Feature, FillRule, Flow, GState, Operator, Paint, PaintKind, Scope,
    Segment, Sink, Span,
};
use ifpdf_model::{Document, Name, Object};
use ifpdf_raster::clip::{ClipCache, clip};
use ifpdf_raster::{Area, Coverage, Fill, Frame, Path, Rule, Runs, Work};

use crate::band::Band;
use crate::geometry::Layout;
use crate::list::{Job, Pipeline, Target};
use crate::{Bits, ColorSpent, Error, Features, Options, Plates, Samples, Spent};

/// Наибольшее число точных индексов Indexed на страницу (С7): сверх — индекс по float
/// разбора, как прежде. Запись есть только у лексем, чей индекс по стандарту меняет float
/// (за пределом точности Annex C).
const EXACT_INDICES: usize = 4096;

/// С7: запомненное точное число индекса Indexed цвета `color` (заливки или обводки) по
/// его `set_by`; `None` — индекс по float разбора.
fn exact_of(exact: &BTreeMap<Span, f64>, color: &Color<'_>) -> Option<f64> {
    color.set_by.and_then(|span| exact.get(&span).copied())
}

/// Процессные плоскости; за ними — плашки в порядке регистрации и общий буфер
/// свободных мест (бриф S1-15, Р3).
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];
/// Плоскости устройства RGB (бриф S1-71, шаг 3 п. 4).
const DEVICE_RGB: [&[u8]; 3] = [b"Red", b"Green", b"Blue"];

/// Записей кеша обтравки и бюджет его байтов (Р7): сверх — вытесняются давно не
/// нужные; снятие записи без владельца — перед каждой вставкой.
const CACHE_ENTRIES: usize = 256;

/// Байтов одного отсчёта.
fn sample_bytes(bits: Bits) -> u64 {
    match bits {
        Bits::Eight => 1,
        Bits::Sixteen => 2,
    }
}

/// Оценка памяти всех плоскостей страницы: `count` плоскостей с буфером (бриф S1-15,
/// Р14: W·H·(4 + плашки + общий буфер)·(1 или 2) байт).
pub(crate) fn planes_memory(geometry: &crate::Geometry, bits: Bits, count: usize) -> u64 {
    (count as u64)
        .saturating_mul(u64::from(geometry.width))
        .saturating_mul(u64::from(geometry.height))
        .saturating_mul(sample_bytes(bits))
}

/// Покраска множества пикселей текущими значениями и маской рисуемых — одна для заливки,
/// текста и обводки: предел `pixels` страницы (фаза А), запись в полосу и снятие
/// «плавного цвета» с записанных пикселей (бриф S1-17, Р14; сведение S1-18, Н3, и S1-24;
/// S1-36, Р1). Поля — части устройства: обводка собирает её сама, рядом с занятой памятью
/// распознавателя.
pub(crate) struct Painter<'a> {
    pub(crate) target: &'a mut Target,
    pub(crate) values: &'a [u16],
    pub(crate) mask: &'a [bool],
    pub(crate) pixels: &'a mut u64,
    pub(crate) limit: u64,
}

impl Painter<'_> {
    pub(crate) fn put(&mut self, runs: &Runs) -> Result<(), Error> {
        let pixels = self.pixels.saturating_add(runs.count());
        if pixels > self.limit {
            return Err(Error::Limit {
                what: "pixels",
                need: pixels,
                limit: self.limit,
            });
        }
        *self.pixels = pixels;
        self.target.put(runs, self.values, self.mask)
    }
}

/// Итог списка закраски после фазы Б.
#[derive(Default)]
struct ListEnd {
    /// Пластины компоновщика по полосам ([`compose::BlendCmd::Finish`]).
    planes: Vec<Option<Result<compose::Planes, Error>>>,
    /// Связь lcms буфера группы отказала в какой-либо полосе.
    failed: bool,
    /// Ошибка конца фазы А ([`compose::Compose::seal`]).
    sealed: Option<Error>,
    /// Работа `pixels` составления страницы в полосах.
    finish_pixels: u64,
    /// Работа полос этого прохода (без работы прошлых проходов).
    pub(crate) bands: crate::BandWork,
    /// Потоков у сборки страницы из полос ([`crate::band::join`]).
    threads: usize,
}

pub(crate) struct Device<'d> {
    pub(crate) doc: &'d Document,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Строки прохода (бриф S1-36, Р2): пластины — только их.
    rows: std::ops::Range<u32>,
    /// Работа полос прошлых проходов: к работе этого (аддитивные счётчики Б, Р4).
    carry: crate::BandWork,
    bits: Bits,
    frame: Frame,
    base: Arc<Area>,
    cache: ClipCache<Clip>,
    /// Куда пишутся пиксели (бриф S1-36, Р1, Р2): полоса на всю страницу — сразу, или
    /// список закраски полосам.
    pub(crate) target: Target,
    /// Список закраски после прохода: пластины компоновщика полос, отказ связи lcms,
    /// ошибка конца фазы А.
    list: ListEnd,
    /// Перевод цвета страницы; снимается [`Device::take_notes`].
    pub(crate) converter: Option<Converter<'d>>,
    /// Намерение состояния на `Do` (бриф S1-50, посадка 3, Ц4): ставит событие `operator`
    /// оператора `Do` — оно приходит прямо перед входом в форму; снимают `operator` любого
    /// другого оператора и `enter` любой области (в том числе области аннотации), прочие
    /// события приёмника (`paint`, `leave`, `lookup`, …) его не трогают. Нет — намерение
    /// начального состояния (вид аннотации).
    pub(crate) do_intent: Option<ifpdf_color::Intent>,
    /// `/UseBlackPtComp` of the state at `Do` (ISO 32000-2 §11.6.6; S1-50 landing 8): the
    /// buffer of the group goes to its parent with it.
    pub(crate) do_black_point: Option<ifpdf_content::BlackPoint>,
    /// Значения и маска рисования — буфер на страницу (бриф S1-15, Р2).
    pub(crate) ink: Ink,
    /// Маска покраски плоскостей по битам `ink.drawn` (Р9: оверпринт на растре).
    pub(crate) mask: Vec<bool>,
    /// Ёмкость S, свободные места, есть ли общий буфер (бриф S1-15, Р3).
    capacity: usize,
    free: usize,
    shared: bool,
    /// Пространства рисований с неготовым видом перевода цвета (`R5+`).
    pub(crate) unready: Features,
    /// CMYK-эквиваленты именованных плоскостей ([`Device::equivalents`]).
    equivalents: Vec<Option<[u16; 4]>>,
    /// Краски без эквивалента — вид отказа с именем краски (ревью диффа шага 4 S1-16,
    /// п. 1): у неготового вида запасного (`true`, к `R5+`) и у жалобы gs (`false`, к
    /// «Илья»); причина — в записях перевода цвета.
    pub(crate) equivalent_kinds: Vec<(bool, String)>,
    /// Работа перевода цвета после снятия переводчика.
    color: ColorSpent,
    /// Счёт вида Ц5 на глубине рендера (бриф S1-50, Ц5а): снимок при снятии переводчика,
    /// как [`Device::color`]; в публичном `ColorSpent` поля нет.
    names: u64,
    /// Count of kind C7 (S1-50) after the converter is taken: [`Device::icc_alternate_spent`].
    icc_alternate: u64,
    /// Count of kind C10 (S1-50) after the converter is taken: [`Device::group_cie_spent`].
    group_cie: u64,
    /// Count of kind C12 (S1-50 landing 8) after the converter is taken:
    /// [`Device::bpc_iso_spent`].
    bpc_iso: u64,
    /// Count of kind C11 (S1-50 landing 8) after the converter is taken:
    /// [`Device::bpc_key_spent`].
    bpc_key: u64,
    pub(crate) limits: crate::Limits,
    planes_memory: u64,
    draft: bool,
    pub(crate) spent: Spent,
    error: Option<Error>,
    unexpected: Features,
    /// Пикселей, закрашенных дважды последним растром в компоновщике
    /// ([`ifpdf_raster::Work::double`]): берёт нанесение объекта (запись «по стандарту»).
    double: u64,
    /// Режим gs (бриф S1-39, Р4): пиксели последней заливки в компоновщике, которые задевает
    /// больше одного отрезка строки, — (строка, столбец) по разу на лишний отрезок
    /// ([`ifpdf_raster::fill_twice`]); берёт нанесение объекта. Вне режима gs — пусто.
    twice: Vec<(i32, i32)>,
    /// Идёт часть `B`, `b` (заливка или обводка): признак «прозрачная покраска» у неё по
    /// своим правилам ([`compose::Op`]).
    in_fill_stroke: bool,
    /// Путь шёл через охранную рамку (точка за ±2²³ px): вне эталона gs (Р4).
    far: bool,
    /// Изображения страницы (бриф S1-17): счётчик распаковки и виды по ходу.
    pub(crate) images: crate::image::Page<'d>,
    /// Профили набора — рецепт S1-15 (JPX `colr` 16, 17; бриф S1-17, Р11).
    pub(crate) recipe: crate::Recipe,
    /// Текст: шрифты рендера страницы (бриф S1-18); `None` — перепись текста не дала.
    text: Option<text::Text<'d>>,
    /// С7: точное число индекса Indexed по `set_by` цвета заливки и обводки — только где
    /// индекс по стандарту от лексемы и от float разбора gs расходятся (ревью диффа части
    /// 4, п. 4; обводка — повторное ревью, п. 2).
    exact_index: BTreeMap<Span, f64>,
    /// Компоновщик прозрачности (бриф S1-20): `Some` — включён по ресурсам страницы,
    /// всё рисование идёт через него.
    pub(crate) compose: Option<compose::Compose>,
    /// Откаты правил прозрачности (тесты A3).
    rollback: crate::Rollback,
    /// Обводка страницы (бриф S1-24): память распознавателя, счёт, умолчания.
    strokes: stroke::Strokes,
    /// Depth of Type 3 glyph procedures being run: inside one every object is text for
    /// the colour keys (`Keys::color`; brief S1-78-P3, п. 1).
    glyph_scopes: u32,
    /// Шейдинги страницы (бриф S1-19).
    pub(crate) shading: crate::shading::Page,
    /// Области рисования узорами-плитками, ждущие плиток (бриф S1-49, посадка 3).
    tiling_queue: Vec<tiles::Pending>,
    /// Implicit groups of `B`, `b`, `Tr` 2, 6 with a tiling part, open across events (brief
    /// S1-85, R3).
    fs_open: Vec<tiles::FsOpen>,
    /// The stroke area of a grouped `Tr` 2, 6 whose tiling stroke paints at its cell: the
    /// group of the paint's fill also holds it ([`Device::compose_fill_stroke_by`]).
    fs_want: Option<ifpdf_raster::Runs>,
    /// The implicit group the next tiling fill area opens if a late stroke follows.
    fs_next: Option<compose::FsSpec>,
    /// The glyphs of a show painted glyph by glyph with a tiling part in the implicit group:
    /// the overlap watch's glyphs across its paints (brief S1-85, R4).
    fs_seen: std::collections::VecDeque<text::Seen>,
    /// Узоры, чьи плитки исполняются: стек (узор в ячейке узора).
    tilings: Vec<tiles::Active>,
    /// Сдвиг текущей плитки, целые пиксели (правило 3): ко всем путям и изображениям.
    offset: (i32, i32),
    /// Записи «по стандарту, gs иначе» узоров-плиток (`pdf.by_standard`), без повторов.
    pub(crate) tiling_standard: Vec<String>,
    /// `ca`, `CA` первого рисования узором-плиткой по ключу (узор, M на устройстве) — для
    /// правил режима gs под компоновщиком (кеш gs; бриф S1-49, посадка 3).
    tiling_first: std::collections::HashMap<(Option<ifpdf_model::ObjId>, [u32; 6]), (f64, f64)>,
    /// Растр образца ускорения плиток в фазе Б (бриф S1-49, посадка 3, правило 7): наибольший
    /// растр страницы × потоки — в оценке памяти.
    pub(crate) sample_memory: u64,
    /// Текст и трафарет узором-плиткой: части области вместо покраски (бриф S1-49,
    /// посадка 3; [`Device::tiling_collect_begin`]).
    tiling_parts: Option<Vec<ifpdf_raster::Runs>>,
    /// Отрезки трафарета узором-плиткой до части области.
    tiling_spans: Vec<[i32; 3]>,
    /// Обводка текста узором-плиткой по глифу (бриф S1-73 П2, Т2, Т3): глубина плиток,
    /// рамка обводок предыдущих глифов показа и узор обводки — для счёта расхождений с gs
    /// у заливки следующего глифа (пачки показа — разные рисования). Снимается оператором
    /// вне ячеек: показ кончается своим оператором.
    pub(crate) text_stroked: Option<(usize, ifpdf_raster::PixelRect, Option<ifpdf_model::ObjId>)>,
}

impl<'d> Device<'d> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        doc: &'d Document,
        layout: &Layout,
        options: &Options,
        planes: &ifpdf_color::Planes,
        color: &ifpdf_color::Options,
        library: Option<&'d ifpdf_font::Library>,
        composing: bool,
        gs_composing: bool,
        pass: &crate::Pass,
    ) -> Result<Device<'d>, Error> {
        let g = &layout.geometry;
        // Строки прохода (Р2, Р3): буферы пластин, полос и компоновщика — только их.
        let pass_rows = pass.rows.clone().unwrap_or(0..g.height);
        let pass_rows = pass_rows.start.min(g.height)..pass_rows.end.min(g.height);
        let rows_geometry = crate::Geometry {
            height: pass_rows.end - pass_rows.start,
            ..*g
        };
        let converter = Converter::new(doc, planes, color)?;
        // Устройство RGB или серого (бриф S1-71, шаг 3 п. 4): плоскости устройства и при
        // `alpha` альфа; плашек нет.
        let mut names: Vec<Name> = match options.process {
            crate::Process::Cmyk => PROCESS.iter().map(|name| Name::new(*name)).collect(),
            crate::Process::Rgb => DEVICE_RGB.iter().map(|name| Name::new(*name)).collect(),
            crate::Process::Gray => vec![Name::new(b"Gray")],
        };
        if options.process == crate::Process::Rgb && options.alpha {
            names.push(Name::new(b"Alpha"));
        }
        names.extend(planes.spots().iter().cloned());
        if planes.shared() {
            names.push(Name::new(b""));
        }
        let device_planes = options.process != crate::Process::Cmyk;
        let count = if device_planes {
            names.len()
        } else {
            planes.count()
        };
        let memory = planes_memory(&rows_geometry, options.bits, count);
        let frame = Frame::new(g.width, g.height).ok_or(Error::Limit {
            what: "size",
            need: u64::from(g.width.max(g.height)),
            limit: u64::from(ifpdf_raster::MAX_SIDE),
        })?;
        let smooth_memory = if options.smooth_mask {
            u64::from(g.width) * u64::from(rows_geometry.height)
        } else {
            0
        };
        let memory = memory.saturating_add(smooth_memory);
        // Компоновщик (бриф S1-20, Р4, Р12): пластины — плоскости его буфера страницы,
        // их память считает он (вывод на месте); плоскости устройства не выделяются.
        let planes_estimate = planes_memory(&rows_geometry, options.bits, count);
        // Свободные места `psdcmyk16` (`research/23` §1.1: плоскостей 4 + S) — в буфере
        // компоновщика 16 бит одной плашкой без имени (они всегда равны; при `All` — её
        // плоскость): её краску дают смешение и выбивание, как у непокрашенной плашки, и с
        // ней буфер — «с плашками» для О1 (замер M5; бриф S1-30, шаг 6, `§15-KS`). Выход —
        // общий буфер свободных мест. 8 бит (`tiffsep` их не выводит) — без неё.
        let spot_channels = compose::spot_channels(
            planes.spots().len(),
            planes.free(),
            options.bits == Bits::Sixteen,
        );
        let compose_memory = options
            .limits
            .memory
            .saturating_sub(memory.saturating_sub(planes_estimate));
        // S1-50 C8b: kind `luminosity` in the set — the gs integer rule of the
        // non-separable modes.
        let luminosity_gs = options
            .color_gs
            .union(options.rollback.color_gs)
            .has(ifpdf_color::ColorKind::Luminosity);
        let mut compose = composing.then(|| {
            let mut compose = compose::Compose::new(
                g.width,
                g.height,
                spot_channels,
                compose_memory,
                options.limits.pixels,
                options.bits == Bits::Sixteen,
                options.gs_mode,
                (options.rollback.softlight16_iso, luminosity_gs),
                None,
            );
            if device_planes {
                compose.set_device(converter.output_space(), options.alpha, !gs_composing);
            }
            compose.set_eight(converter.eight());
            compose
        });
        let memory = if composing {
            memory.saturating_sub(planes_estimate)
        } else {
            memory
        };
        if memory > options.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need: memory,
                limit: options.limits.memory,
            });
        }
        // Список закраски (бриф S1-36, Р2, Р4): полос больше одной — фаза Б полосами.
        // Один поток — одна полоса на проход (решение координатора, посадка 3, дешёвые
        // страницы): полосы нужны ради потоков, память держат проходы; вся страница —
        // запись сразу, без списка. Явная высота полосы (тесты A2, замеры) — при любом
        // числе потоков.
        let rows = match options.band_rows {
            0 if options.threads <= 1 => rows_geometry.height.max(1),
            0 => crate::list::band_rows(g.width, names.len(), options.bits, composing),
            rows => rows,
        };
        let whole = pass_rows == (0..g.height);
        let (target, sink) = if g.height > rows || !whole {
            let mut jobs = Vec::new();
            let mut y0 = pass_rows.start;
            while y0 < pass_rows.end {
                let y1 = y0.saturating_add(rows).min(pass_rows.end);
                let band = Band::new(
                    g.width,
                    g.height,
                    y0..y1,
                    options.bits,
                    options.limits.memory,
                    names.iter().cloned(),
                    options.smooth_mask,
                );
                let replay = composing.then(|| {
                    compose::Replay::new(
                        g.width,
                        g.height,
                        y0..y1,
                        (
                            options.bits == Bits::Sixteen,
                            options.gs_mode,
                            options.rollback.softlight16_iso,
                            luminosity_gs,
                        ),
                        compose_memory,
                    )
                });
                jobs.push(Job::new(band, replay));
                y0 = y1;
            }
            // Дешёвая страница (решение координатора, посадка 3, дешёвые страницы): без
            // компоновщика и маски «плавного цвета», высота полосы — своя; короткий список
            // повторяется одной полосой на весь проход ([`Pipeline::settle`]).
            let single =
                (options.band_rows == 0 && !composing && !options.smooth_mask && jobs.len() > 1)
                    .then(|| {
                        let band = Band::new(
                            g.width,
                            g.height,
                            pass_rows.clone(),
                            options.bits,
                            options.limits.memory,
                            names.iter().cloned(),
                            false,
                        );
                        Job::new(band, None)
                    });
            let pipe = Pipeline::new(
                jobs,
                options.threads,
                (options.limits.pixels, pass.carry.pixels),
                compose_memory,
            );
            let pipe = Arc::new(match single {
                Some(job) => pipe.with_single(job),
                None => pipe,
            });
            let planes = names.len();
            let sink = |pipe: &Arc<Pipeline>| {
                crate::list::Sink::new(Arc::clone(pipe), planes, options.bits)
            };
            let compose_sink = composing.then(|| sink(&pipe));
            (Target::List(sink(&pipe)), compose_sink)
        } else {
            // Маска «плавного цвета» стороны (бриф S1-19, Р12; S1-17, Р14): источник на
            // пиксель, запись другим рисованием его снимает.
            let band = Band::new(
                g.width,
                g.height,
                0..g.height,
                options.bits,
                options.limits.memory,
                names,
                options.smooth_mask,
            );
            (Target::Band(band), None)
        };
        if let (Some(compose), Some(sink)) = (compose.as_mut(), sink) {
            compose.set_sink(sink);
        }
        let mut device = Device {
            doc,
            width: g.width,
            height: g.height,
            rows: pass_rows,
            carry: pass.carry,
            bits: options.bits,
            frame,
            base: Arc::new(Area::Rect(layout.clip)),
            cache: ClipCache::new(CACHE_ENTRIES, options.limits.clip_cache),
            target,
            list: ListEnd {
                threads: options.threads.max(1),
                ..ListEnd::default()
            },
            converter: Some(converter),
            ink: Ink::new(planes),
            mask: vec![false; planes.count()],
            capacity: planes.capacity(),
            free: planes.free(),
            shared: planes.shared(),
            unready: Features::new(),
            exact_index: BTreeMap::new(),
            equivalents: Vec::new(),
            equivalent_kinds: Vec::new(),
            compose,
            rollback: options.rollback,
            shading: crate::shading::Page::default(),
            color: ColorSpent::default(),
            names: 0,
            icc_alternate: 0,
            group_cie: 0,
            bpc_iso: 0,
            bpc_key: 0,
            do_intent: None,
            do_black_point: None,
            limits: options.limits,
            planes_memory: memory,
            draft: options.draft,
            spent: Spent {
                memory,
                ..Spent::default()
            },
            error: None,
            unexpected: Features::new(),
            tiling_queue: Vec::new(),
            fs_open: Vec::new(),
            fs_want: None,
            fs_next: None,
            fs_seen: std::collections::VecDeque::new(),
            tilings: Vec::new(),
            offset: (0, 0),
            tiling_standard: Vec::new(),
            tiling_first: std::collections::HashMap::new(),
            sample_memory: 0,
            tiling_parts: None,
            text_stroked: None,
            tiling_spans: Vec::new(),
            double: 0,
            twice: Vec::new(),
            in_fill_stroke: false,
            far: false,
            images: crate::image::Page::new(&options.limits),
            recipe: options.profiles.recipe(),
            text: match library {
                Some(library) => {
                    let limits = options.fonts.limits();
                    let fonts = ifpdf_font::Fonts::new(doc, library, &limits)
                        .map_err(|e| Error::Pdf(font_error(&e)))?;
                    Some(text::Text::new(fonts, options.axes()))
                }
                None => None,
            },
            strokes: stroke::Strokes::new(layout, options, composing),
            glyph_scopes: 0,
        };
        if let Some(crop) = &layout.crop {
            let path = crop.path();
            let base = Arc::clone(&device.base);
            let limits = device.raster_limits();
            let result = clip(&base, &path, Rule::NonZero, 1.0, &device.frame, &limits)
                .map_err(|e| device.raster_error(e))?;
            if let Some((area, work)) = result {
                device.account(&work)?;
                device.base = Arc::new(area);
            }
        }
        Ok(device)
    }

    /// Работа страницы: рендер, перевод цвета (память кешей цвета — слагаемым) и шрифты.
    pub(crate) fn spent(&self) -> Spent {
        let mut spent = self.spent;
        if let Some(compose) = &self.compose {
            let work = &compose.work;
            spent.pixels = spent.pixels.saturating_add(work.pixels);
            // `memory_now` уже держит живую память компоновщика: её место занимает пик
            // (ревью диффа шага 4, п. 3).
            spent.memory = spent.memory.max(
                self.memory_now()
                    .saturating_sub(work.memory)
                    .saturating_add(work.peak),
            );
            spent.masks = work.masks;
            spent.touched = work.touched;
        }
        spent.color = self.color_spent();
        spent.memory = spent.memory.saturating_add(spent.color.memory);
        for (kind, n) in [
            (
                ifpdf_color::ColorKind::Gray,
                spent
                    .color
                    .gray_exact
                    .saturating_add(spent.color.gray_first),
            ),
            (ifpdf_color::ColorKind::LabWhite, spent.color.lab_white),
            (ifpdf_color::ColorKind::Cal, spent.color.cal),
            (ifpdf_color::ColorKind::IntentDo, spent.color.intent_do),
            (ifpdf_color::ColorKind::Names, self.names_spent()),
            (
                ifpdf_color::ColorKind::IccAlternate,
                self.icc_alternate_spent(),
            ),
            (ifpdf_color::ColorKind::GroupCie, self.group_cie_spent()),
            (ifpdf_color::ColorKind::Bpc, self.bpc_key_spent()),
            (ifpdf_color::ColorKind::BpcIso, self.bpc_iso_spent()),
        ] {
            if let Some(slot) = spent.color_gs_differs.get_mut(kind.index()) {
                *slot = n;
            }
        }
        if let Some(text) = &self.text {
            spent.fonts = crate::FontSpent::of(&text.spent());
        }
        spent
    }

    /// Отказы рисования шрифтов (бриф S1-18, Р11).
    pub(crate) fn refused(&self) -> Vec<crate::census::Refused> {
        let mut refused: Vec<crate::census::Refused> = self
            .text
            .as_ref()
            .map(|text| text.refused())
            .unwrap_or_default();
        refused.extend(self.shading.refused.iter().cloned());
        refused
    }

    /// Предупреждения текста: подстановка невстроенного, тип не по ключу (класс 2).
    pub(crate) fn take_text_warnings(&mut self) -> Vec<ifpdf_model::Warning> {
        self.text
            .as_mut()
            .map(text::Text::take_warnings)
            .unwrap_or_default()
    }

    fn color_spent(&self) -> ColorSpent {
        match &self.converter {
            Some(converter) => {
                let spent = converter.spent();
                // Под-счёты Ц1 — на глубине рендера (бриф S1-50, «Счёт Ц1»).
                let d = usize::from(self.bits == Bits::Sixteen);
                ColorSpent {
                    function_ops: spent.function_ops,
                    links: spent.links,
                    decoded: spent.decoded,
                    memory: spent.memory,
                    gray_exact: spent.gray_exact.get(d).copied().unwrap_or(0),
                    gray_first: spent.gray_first.get(d).copied().unwrap_or(0),
                    lab_white: spent.lab_white.get(d).copied().unwrap_or(0),
                    cal: spent.cal.get(d).copied().unwrap_or(0),
                    intent_do: spent.intent_do.get(d).copied().unwrap_or(0),
                }
            }
            None => self.color,
        }
    }

    /// Счёт вида Ц5 (бриф S1-50, Ц5а) на глубине рендера: из переводчика, после его снятия
    /// — снимок.
    fn names_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().names.get(d).copied().unwrap_or(0)
            }
            None => self.names,
        }
    }

    /// Count of kind C7 (S1-50) at the render depth: from the converter, after it is taken —
    /// the kept one.
    fn icc_alternate_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().icc_alternate.get(d).copied().unwrap_or(0)
            }
            None => self.icc_alternate,
        }
    }

    /// Count of kind C11 (S1-50 landing 8; `/UseBlackPtComp`) at the depth of the render.
    fn bpc_key_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().bpc_key.get(d).copied().unwrap_or(0)
            }
            None => self.bpc_key,
        }
    }

    /// Count of kind C12 (S1-50 landing 8; ISO 18619) at the depth of the render.
    fn bpc_iso_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().bpc_iso.get(d).copied().unwrap_or(0)
            }
            None => self.bpc_iso,
        }
    }

    /// Count of kind C10 (S1-50; ISO 32000-2 §11.7.2) at the depth of the render.
    fn group_cie_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().group_cie.get(d).copied().unwrap_or(0)
            }
            None => self.group_cie,
        }
    }

    /// Записи перевода цвета страницы: предупреждения, жалобы gs, неготовые виды.
    pub(crate) fn take_notes(&mut self) -> Notes {
        self.color = self.color_spent();
        self.names = self.names_spent();
        self.icc_alternate = self.icc_alternate_spent();
        self.group_cie = self.group_cie_spent();
        self.bpc_iso = self.bpc_iso_spent();
        self.bpc_key = self.bpc_key_spent();
        self.converter
            .take()
            .map(Converter::finish)
            .unwrap_or_default()
    }

    /// CMYK-эквиваленты именованных плоскостей `planes` (бриф S1-16, Р10) — после прохода,
    /// до снятия переводчика ([`Device::take_notes`]): отказ эквивалента пишется жалобой,
    /// неготовый вид запасного — неготовым (`R5+`, признак пространства первой
    /// регистрации), и без «черновика» это отказ страницы (Р11); у такой плоскости
    /// эквивалента нет.
    pub(crate) fn equivalents(&mut self, planes: &ifpdf_color::Planes) -> Result<(), Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(());
        };
        let mut equivalents = Vec::with_capacity(planes.named());
        for plane in 0..planes.named() {
            let failed = match converter.equivalent_cmyk(plane)? {
                Equivalent::Frac(frac) => {
                    equivalents.push(Some(frac));
                    continue;
                }
                Equivalent::Free => {
                    equivalents.push(None);
                    continue;
                }
                Equivalent::Unready => {
                    let feature = planes
                        .first(plane)
                        .map_or(Feature::Separation, |first| space_feature(&first.space));
                    self.unready.insert(feature);
                    true
                }
                Equivalent::Refused => false,
            };
            equivalents.push(None);
            // Процессные (0…3) эквивалент имеют всегда; плашка — `spots()[plane − 4]`.
            let name = plane
                .checked_sub(4)
                .and_then(|spot| planes.spots().get(spot))
                .map_or_else(String::new, |name| {
                    name.as_bytes().escape_ascii().to_string()
                });
            self.equivalent_kinds.push((
                failed,
                format!("colourant {name}: CMYK equivalent is not computed"),
            ));
        }
        self.equivalents = equivalents;
        Ok(())
    }

    /// Признаки пространств, чей перевод цвета — неготовый вид (`R5+`).
    pub(crate) fn unready(&self) -> Features {
        self.unready.clone()
    }

    /// The end of the page's run: open implicit groups close (brief S1-85, R3) and the
    /// watch's glyphs of their shows go, then the run's error.
    pub(crate) fn take_error(&mut self) -> Option<Error> {
        self.fs_close_all();
        self.fs_seen_drop();
        self.error.take()
    }

    pub(crate) fn unexpected(&self) -> Features {
        self.unexpected.clone()
    }

    /// Был путь с точкой за ±2²³ пикселей.
    pub(crate) fn far(&self) -> bool {
        self.far
    }

    /// Точка за ±2²³ пикселей (шейдинг, бриф S1-19, Р13).
    pub(crate) fn mark_far(&mut self) {
        self.far = true;
    }

    pub(crate) fn frame(&self) -> &Frame {
        &self.frame
    }

    pub(crate) fn draft(&self) -> bool {
        self.draft
    }

    /// Оценка памяти сейчас: плоскости, кеш обтравки, кеш сеток (S1-19 Р13).
    pub(crate) fn memory_now(&self) -> u64 {
        self.planes_memory
            .saturating_add(self.cache.memory())
            .saturating_add(self.shading.memory())
            .saturating_add(self.base.memory())
            .saturating_add(self.compose.as_ref().map_or(0, |c| c.work.memory))
            .saturating_add(self.text.as_ref().map_or(0, text::Text::held))
            .saturating_add(self.sample_memory)
            .saturating_add(self.images.cache_memory())
    }

    /// Пределы одной заливки или области: остаток работы и памяти страницы.
    pub(crate) fn raster_limits(&self) -> ifpdf_raster::Limits {
        ifpdf_raster::Limits {
            edges: self.limits.edges,
            records: self.limits.records,
            work: self.limits.work.saturating_sub(self.spent.work),
            memory: self.limits.memory.saturating_sub(self.memory_now()),
        }
    }

    /// Отказ растеризатора — в числах страницы.
    pub(crate) fn raster_error(&self, error: ifpdf_raster::Error) -> Error {
        let ifpdf_raster::Error::Limit { what, need, .. } = error;
        match what {
            "work" => Error::Limit {
                what,
                need: self.spent.work.saturating_add(need),
                limit: self.limits.work,
            },
            "memory" => Error::Limit {
                what,
                need: self.memory_now().saturating_add(need),
                limit: self.limits.memory,
            },
            "edges" => Error::Limit {
                what,
                need,
                limit: self.limits.edges as u64,
            },
            _ => Error::Limit {
                what,
                need,
                limit: self.limits.records,
            },
        }
    }

    /// Работа заливки или области — в счёт страницы.
    pub(crate) fn account(&mut self, work: &Work) -> Result<(), Error> {
        self.spent.edges = self.spent.edges.max(work.edges);
        self.spent.records = self.spent.records.max(work.records);
        self.spent.work = self.spent.work.saturating_add(work.total());
        let memory = self.memory_now().saturating_add(work.memory);
        self.spent.memory = self.spent.memory.max(memory);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        Ok(())
    }

    /// Область обтравки узла: от ближнего предка в кеше или от обтравки страницы вниз
    /// по цепочке, без рекурсии; каждый посчитанный узел — в кеш.
    pub(crate) fn area(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        self.area_on(node, None)
    }

    /// Область обтравки узла над базой `base` вместо базы устройства — вся цепочка, мимо
    /// кеша (рамка ячейки узора-плитки без области рисования узором, С3 ревью диффа
    /// посадки 3).
    pub(crate) fn area_over(
        &mut self,
        node: &Arc<Clip>,
        base: Arc<Area>,
    ) -> Result<Arc<Area>, Error> {
        self.area_on(node, Some(base))
    }

    fn area_on(&mut self, node: &Arc<Clip>, over: Option<Arc<Area>>) -> Result<Arc<Area>, Error> {
        let cached = over.is_none();
        let base = over.unwrap_or_else(|| Arc::clone(&self.base));
        let mut chain: Vec<Arc<Clip>> = Vec::new();
        let mut current = Arc::clone(node);
        let mut area = loop {
            if let Clip::Page = *current {
                break Arc::clone(&base);
            }
            if cached && let Some(area) = self.cache.get(&current) {
                break area;
            }
            let parent = match current.parent() {
                Some(parent) => Arc::clone(parent),
                None => break Arc::clone(&base),
            };
            chain.push(current);
            current = parent;
        };
        while let Some(node) = chain.pop() {
            area = match &*node {
                Clip::Path {
                    path,
                    ctm,
                    rule,
                    flatness,
                    ..
                } => {
                    let raster = raster_path(&path.segments, ctm.gs, self.offset);
                    self.far |= raster.beyond_fixed();
                    let limits = self.raster_limits();
                    let rule = raster_rule(*rule);
                    let result = clip(&area, &raster, rule, *flatness, &self.frame, &limits)
                        .map_err(|e| self.raster_error(e))?;
                    match result {
                        Some((next, work)) => {
                            self.account(&work)?;
                            Arc::new(next)
                        }
                        // Ни пути, ни текущей точки — обтравка не меняется (G10).
                        None => area,
                    }
                }
                // Текстовая обтравка (бриф S1-18, Р9).
                Clip::Text {
                    glyphs,
                    flatness,
                    implicit,
                    ..
                } => Arc::new(self.text_clip_area(&area, glyphs, *flatness, *implicit)?),
                Clip::Page => Arc::clone(&base),
            };
            if cached {
                self.cache.insert(node, Arc::clone(&area));
            }
            self.spent.memory = self.spent.memory.max(self.memory_now());
        }
        Ok(area)
    }

    /// Заливка пути `path` правилом `rule` в состоянии `state` значениями и маской
    /// `ink`, `mask`.
    fn fill(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let runs = self.fill_runs(path, rule, state)?;
        if runs.is_empty() {
            return Ok(());
        }
        if self.composing() {
            let result = self.compose_marks(runs, state);
            // Список Р4 — только этой заливки, и когда нанесения не было (сбор глифа).
            self.twice = Vec::new();
            return result;
        }
        self.put_runs(&runs)
    }

    /// Множество заливки пути под обтравкой момента рисования, со счётом работы.
    fn fill_runs(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        self.twice = Vec::new();
        let area = self.area(&state.clip)?;
        let area = self.glyph_cut(area);
        if area.is_empty() {
            return Ok(Runs::default());
        }
        let raster = raster_path(&path.segments, state.ctm.gs, self.offset);
        self.far |= raster.beyond_fixed();
        let limits = self.raster_limits();
        // Вариант закраски — по состоянию объекта в компоновщике (замер шага 5в), правилом
        // устройства и страницы без прозрачности, как у обводки (S1-71 П2а, ревью диффа);
        // глиф Type 3 с кэшем растрируется без прозрачности.
        let composed = self.composing() && !self.glyph_collecting();
        let fill = Fill {
            rule: raster_rule(rule),
            coverage: Coverage::AnyPart,
            variant: if composed {
                let op = if self.in_fill_stroke {
                    compose::Op::FillOfB
                } else {
                    compose::Op::Fill
                };
                self.paint_variant(state, op)
            } else {
                ifpdf_raster::Variant::Opaque
            },
            flatness: state.flatness,
            clip: &area,
            frame: &self.frame,
            limits: &limits,
        };
        // Режим gs (бриф S1-39, Р4): пиксели двойного нанесения — списком. Части `B` — вне
        // Р4 (запись [`compose::Part::double`]): у них списка нет.
        let listed = composed && self.gs_mode() && !self.rollback.gs_single_paint;
        let (runs, work) = if listed && !self.in_fill_stroke {
            let (runs, work, twice) =
                ifpdf_raster::fill_twice(&raster, &fill).map_err(|e| self.raster_error(e))?;
            self.twice = twice;
            (runs, work)
        } else {
            ifpdf_raster::fill(&raster, &fill).map_err(|e| self.raster_error(e))?
        };
        self.account(&work)?;
        self.double = if composed { work.double } else { 0 };
        Ok(runs)
    }

    /// Покраска множества текущими значениями и маской: заливка, текст ([`Painter`]).
    pub(crate) fn put_runs(&mut self, runs: &Runs) -> Result<(), Error> {
        self.painter().put(runs)
    }

    /// Покраска по полям устройства ([`Painter`]).
    pub(crate) fn painter(&mut self) -> Painter<'_> {
        Painter {
            target: &mut self.target,
            values: &self.ink.values,
            mask: &self.mask,
            pixels: &mut self.spent.pixels,
            limit: self.limits.pixels,
        }
    }

    /// Маска «плавного цвета» к выдаче: the rows of the pass (S1-75 P4c, E2).
    pub(crate) fn take_smooth(&mut self) -> Option<crate::SmoothMask> {
        let sources = match &mut self.target {
            Target::Band(band) => band.take_smooth(),
            Target::Bands(bands) => {
                let mut joined: Option<Vec<Option<crate::Smooth>>> = None;
                for band in bands.iter_mut() {
                    let part = band.take_smooth()?;
                    match joined.as_mut() {
                        Some(all) => all.extend(part),
                        None => joined = Some(part),
                    }
                }
                joined
            }
            Target::List(_) | Target::Record(_) => None,
        };
        sources.map(|sources| crate::SmoothMask {
            width: self.width,
            height: self.rows.end - self.rows.start,
            sources,
        })
    }

    /// Работа полос этого прохода (Р2, Р4).
    pub(crate) fn bands(&self) -> crate::BandWork {
        self.list.bands
    }

    /// Труба полос списка закраски; `None` — запись сразу в полосу страницы.
    pub(crate) fn pipe(&self) -> Option<Arc<Pipeline>> {
        match &self.target {
            Target::List(sink) => Some(Arc::clone(sink.pipe())),
            _ => None,
        }
    }

    /// Конец фазы А списка закраски: составление страницы — последней командой, окна —
    /// полосам (до [`Pipeline::close`]).
    pub(crate) fn seal(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            self.list.sealed = compose.seal().err();
        }
        if let Some(compose) = self.compose.as_mut() {
            compose.flush();
        }
        if let Target::List(sink) = &mut self.target {
            sink.flush();
            sink.pipe()
                .settle(self.spent.pixels <= crate::list::CHEAP_PIXELS);
        }
    }

    /// Полосы после фазы Б: счётчики компоновщика полос — к работе А (аддитивные, Р4),
    /// ошибка полос — ошибкой устройства (раньше ошибки А: А дошла дальше неё).
    pub(crate) fn collect(&mut self, pipe: &Pipeline) -> Option<Error> {
        let (jobs, error) = pipe.finish();
        let mut bands = Vec::with_capacity(jobs.len());
        for job in jobs {
            let (band, replay) = job.into_parts();
            if let Some(replay) = replay {
                let own = &mut self.list.bands;
                own.pixels = own.pixels.saturating_add(replay.work.pixels);
                own.touched = own.touched.saturating_add(replay.work.touched);
                for (x, y) in own.gs_differs.iter_mut().zip(replay.work.gs_differs) {
                    *x = x.saturating_add(y);
                }
                own.luminosity_differs = own
                    .luminosity_differs
                    .saturating_add(replay.work.luminosity_differs);
                if let Some(compose) = self.compose.as_mut() {
                    let (a, b) = (&mut compose.work, &replay.work);
                    a.pixels = a
                        .pixels
                        .saturating_add(b.pixels.saturating_sub(replay.finish_pixels));
                    a.touched = a.touched.saturating_add(b.touched);
                    for (x, y) in a.gs_differs.iter_mut().zip(b.gs_differs) {
                        *x = x.saturating_add(y);
                    }
                    a.luminosity_differs =
                        a.luminosity_differs.saturating_add(b.luminosity_differs);
                    a.peak = a.peak.saturating_add(b.peak);
                }
                self.list.failed |= replay.failed;
                self.list.finish_pixels =
                    self.list.finish_pixels.saturating_add(replay.finish_pixels);
                self.list.planes.push(replay.planes);
            }
            bands.push(band);
        }
        // Работа полос прошлых проходов (Р2): итог прохода — итог страницы.
        if let Some(compose) = self.compose.as_mut() {
            let (a, carry) = (&mut compose.work, &self.carry);
            a.pixels = a.pixels.saturating_add(carry.pixels);
            a.touched = a.touched.saturating_add(carry.touched);
            for (x, y) in a.gs_differs.iter_mut().zip(carry.gs_differs) {
                *x = x.saturating_add(y);
            }
            a.luminosity_differs = a
                .luminosity_differs
                .saturating_add(carry.luminosity_differs);
        }
        self.target = Target::Bands(bands);
        error
    }

    /// Пластины компоновщика в полосу (вывод на месте, Р4): плашка свободных мест буфера
    /// 16 бит (`Device::new`) — общий буфер.
    fn adopt(&self, band: &mut Band, planes: compose::Planes) -> Option<Samples> {
        match planes {
            compose::Planes::U8(planes) => {
                band.adopt_u8(&mut planes.into_iter());
                None
            }
            compose::Planes::U16(mut planes) => {
                let free = if planes.len() > band.planes() && self.free > 0 && !self.shared {
                    planes.pop().map(Samples::U16)
                } else {
                    None
                };
                band.adopt_u16(&mut planes.into_iter());
                free
            }
        }
    }

    /// Пластины: непокрашенная плоскость — нули.
    pub(crate) fn finish(mut self) -> Result<(Plates, Spent), Error> {
        let mut spent = self.spent();
        if let Some(error) = self.list.sealed.take() {
            return Err(error);
        }
        let mut page_planes = None;
        if let Some(compose) = self.compose.take() {
            spent.image_drawn_close = compose.image_drawn_close;
            // Вывод на месте (Р4): плоскости буфера страницы — пластины.
            let (planes, work) = compose.finish()?;
            // Пик с выводом (перевод буфера страницы в `finish`).
            spent.memory = spent.memory.max(
                self.memory_now()
                    .saturating_add(work.peak)
                    .saturating_add(spent.color.memory),
            );
            spent.pixels = self
                .spent
                .pixels
                .saturating_add(work.pixels)
                .saturating_add(self.list.finish_pixels);
            spent.masks = work.masks;
            spent.touched = work.touched;
            spent.compose_gs_differs = work.gs_differs;
            // S1-50 C8b: points where the non-separable modes by ISO 32000-2 §11.3.5.3 and by
            // the gs integer rule differ.
            if let Some(slot) = spent
                .color_gs_differs
                .get_mut(ifpdf_color::ColorKind::Luminosity.index())
            {
                *slot = work.luminosity_differs;
            }
            page_planes = Some(planes);
        }
        let target = std::mem::replace(&mut self.target, Target::Bands(Vec::new()));
        let (planes, shared) = match target {
            Target::Band(mut band) => {
                let free_places = page_planes.and_then(|planes| self.adopt(&mut band, planes));
                let (planes, shared) = band.finish(self.shared, &self.equivalents)?;
                (planes, shared.or(free_places))
            }
            Target::Bands(bands) => {
                let mut list = std::mem::take(&mut self.list.planes).into_iter();
                let mut parts = Vec::with_capacity(bands.len());
                for mut band in bands {
                    let mut free_places = None;
                    if page_planes.is_some()
                        && let Some(Some(planes)) = list.next()
                    {
                        free_places = self.adopt(&mut band, planes?);
                    }
                    let mut part = band.part(self.shared, &self.equivalents);
                    part.or_free(free_places);
                    parts.push(part);
                }
                let joined = crate::band::join(parts, self.list.threads)?;
                if self.list.failed {
                    return Err(Error::Pdf(ifpdf_model::Error::new(
                        ifpdf_model::ErrorKind::Unsupported,
                        "compositor: the lcms link of the group buffer failed".to_string(),
                    )));
                }
                joined
            }
            Target::List(_) | Target::Record(_) => {
                return Err(Error::Pdf(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Unsupported,
                    "paint list: bands are not assembled".to_string(),
                )));
            }
        };
        Ok((
            Plates {
                width: self.width,
                height: self.rows.end - self.rows.start,
                bits: self.bits,
                planes,
                capacity: self.capacity,
                free: self.free,
                shared,
            },
            spent,
        ))
    }

    /// С7: точное число индекса Indexed у `sc`/`scn` (цвет заливки) и `SC`/`SCN` (цвет
    /// обводки) — если индекс по стандарту от лексемы и от float разбора gs (компоненты
    /// цвета) расходятся. Ключ — `set_by` цвета: он переживает `q`/`Q`.
    fn remember_index(&mut self, op: &Operator<'_>, color: &Color<'_>) {
        let (ColorSpace::Indexed { hival, .. }, Some(Object::Real(real)), Some(span), Some(&gs)) = (
            &*color.space,
            op.operands.first(),
            color.set_by,
            color.components.first(),
        ) else {
            return;
        };
        let exact = real.value();
        if indexed_index(exact, *hival) != indexed_index(gs, *hival)
            && self.exact_index.len() < EXACT_INDICES
        {
            self.exact_index.insert(span, exact);
        }
    }

    /// Перевод цвета заливки (бриф S1-15, Р2): значения и маска рисуемых — в `ink`,
    /// `mask`; `Ok(false)` — рисовать нечего (ничего, отмена «черновика», жалоба gs или
    /// неготовый вид — их список после прохода).
    pub(crate) fn color(&mut self, state: &GState<'_>) -> Result<bool, Error> {
        let color = &state.fill;
        if let ColorSpace::Pattern { .. } = &*color.space {
            // Узор-плитка у текста и трафарета идёт сбором области (бриф S1-49, посадка 3),
            // узор-шейдинг у текста — областью глифов (бриф S1-73 П2, Т1); сюда — мимо них
            // (трафарет, глиф `d1`): защита — отказ, не тихий пропуск.
            match color.pattern.as_ref() {
                Some(p) if p.tiling => self.refuse_tiling(TILING_TEXT_MASK),
                Some(p) if p.shading.is_some() => {
                    self.refuse_pattern_aside(Feature::ShadingPattern)
                }
                _ => {
                    self.unexpected.insert(space_feature(&color.space));
                }
            }
            return Ok(false);
        }
        let Some(converter) = self.converter.as_mut() else {
            return Ok(false);
        };
        let exact = exact_of(&self.exact_index, color);
        match converter.paint_exact(color, exact, state, Op::Fill, &mut self.ink)? {
            Painted::Ink => {}
            Painted::Nothing | Painted::Cancelled | Painted::Refused => return Ok(false),
            Painted::Unready => {
                self.unready.insert(space_feature(&color.space));
                return Ok(false);
            }
        }
        let mut any = false;
        for (plane, slot) in self.mask.iter_mut().enumerate() {
            *slot = self.ink.is_drawn(plane);
            any |= *slot;
        }
        Ok(any)
    }

    fn fail(&mut self, error: Error) -> Flow {
        self.error = Some(error);
        Flow::Stop
    }

    /// Отказ рисования узором-плиткой вида `kind` (метка [`TILING_LATER`]), раз на вид.
    pub(crate) fn refuse_tiling(&mut self, kind: &str) {
        let refused = &mut self.shading.refused;
        if !refused
            .iter()
            .any(|r| r.task == TILING_LATER && r.kind == kind)
        {
            refused.push(crate::census::Refused {
                task: TILING_LATER,
                feature: Feature::TilingColored,
                kind: kind.into(),
            });
        }
    }

    /// Отказ рисования узором мимо области (бриф S1-73 П2, Т1, защита): узор-шейдинг
    /// в [`Device::color`] (трафарет `ImageMask`, глиф `d1`) и цвет-узор в переводе цвета
    /// обводки; метка [`stroke::TEXT_STROKE_SHADING`], раз на признак.
    pub(crate) fn refuse_pattern_aside(&mut self, feature: Feature) {
        let refused = &mut self.shading.refused;
        if !refused
            .iter()
            .any(|r| r.task == stroke::TEXT_STROKE_SHADING && r.feature == feature)
        {
            refused.push(crate::census::Refused {
                task: stroke::TEXT_STROKE_SHADING,
                feature,
                kind: PATTERN_ASIDE.into(),
            });
        }
    }

    /// Заливка пути узором-плиткой (бриф S1-49, посадка 3, правило 1): множество заливки
    /// (путь ∩ обтравка) — в очередь до плиток интерпретатора.
    fn tiling_fill(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let id = fill_pattern(state);
        let runs = self.fill_runs(path, rule, state)?;
        self.tiling_region(false, id, runs, state);
        Ok(())
    }
}

impl Device<'_> {
    /// Обводка пути под компоновщиком: узором-плиткой — областью до плиток (бриф S1-49,
    /// посадка 3), узором-шейдингом — объектом шейдинга (бриф S1-73 П2, Т4), иначе —
    /// объектом компоновщика.
    fn compose_path_stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if tiling_color(&state.stroke) {
            Device::stroke(self, path, state)
        } else if let Some(pattern) = stroke::shading_pattern(state) {
            let in_b = self.in_fill_stroke;
            self.compose_stroke_shading(path, state, &pattern, in_b)
        } else {
            self.compose_path(path, None, true, state)
        }
    }
}

/// Метка отказа рисования узором-плиткой, которое посадка 3 S1-49 ещё не делает.
pub(crate) const TILING_LATER: &str = "R9 tiling";
/// Вид отказа (защита): заливка текста или трафарета узором-плиткой мимо сбора области
/// (`Tr` 2, 6 интерпретатор делит на заливку и обводку).
const TILING_TEXT_MASK: &str = "fill of text or a stencil mask with a tiling pattern";
/// Вид отказа: `ImageMask` с `/Interpolate` узором-плиткой (покрытие фильтром — доли
/// пикселя; правило gs не замерено).
pub(crate) const TILING_STENCIL_INTERPOLATE: &str =
    "ImageMask with /Interpolate painted with a tiling pattern";

/// Цвет — плиточный узор.
pub(crate) fn tiling_color(color: &Color<'_>) -> bool {
    matches!(&*color.space, ColorSpace::Pattern { .. })
        && color.pattern.as_ref().is_some_and(|p| p.tiling)
}

/// Объект узора цвета заливки: ключ области в очереди плиток.
pub(crate) fn fill_pattern(state: &GState<'_>) -> Option<ifpdf_model::ObjId> {
    state.fill.pattern.as_ref().and_then(|p| p.id)
}

/// Заливка цветом-паттерном типа 2 (бриф S1-19, Р4).
fn shading_fill(state: &GState<'_>) -> bool {
    shading_fill_pattern(state).is_some()
}

/// Узор-шейдинг цвета заливки, если он есть.
pub(crate) fn shading_fill_pattern<'a>(
    state: &GState<'a>,
) -> Option<Arc<ifpdf_content::PatternRef<'a>>> {
    match &*state.fill.space {
        ColorSpace::Pattern { .. } => state
            .fill
            .pattern
            .as_ref()
            .filter(|p| p.shading.is_some())
            .cloned(),
        _ => None,
    }
}

/// Вид отказа защиты узора (бриф S1-73 П2, Т1): узор, дошедший до перевода цвета мимо
/// области рисования; рисование трафарета и глифа `d1` узором — строка очереди.
const PATTERN_ASIDE: &str = "pattern outside the drawing area: stencil mask or d1 glyph";

impl Device<'_> {
    /// A paint event; `late` — the late stroke of an open implicit group (brief S1-85, R3).
    fn paint_event(&mut self, paint: &Paint<'_>, late: bool) -> Flow {
        // Рисование — событие цвета: счёт видов S1-50 — по событию (бриф S1-50, «Счёт —
        // по событию цвета»).
        if let Some(converter) = self.converter.as_mut() {
            converter.event();
            // The kind of the object for the colour keys (brief S1-78-P3, п. 1, п. 5).
            converter.set_kind(Some(match &paint.kind {
                _ if self.glyph_scopes > 0 => ifpdf_color::Kind::Text,
                PaintKind::Text { .. } => ifpdf_color::Kind::Text,
                PaintKind::Image(_) => ifpdf_color::Kind::Image,
                PaintKind::Path { .. } | PaintKind::Shading { .. } => ifpdf_color::Kind::Vector,
            }));
            converter.set_black_point(paint.state.black_point);
        }
        if paint.visible {
            // Память распознавателя обводки (бриф S1-24, Р8): заливка, изображение, текст.
            self.strokes.mark(&paint.kind);
        }
        match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                if !paint.visible {
                    return Flow::Continue;
                }
                // The late stroke of an open implicit group (brief S1-85, R3).
                if late && fill.is_none() && *stroke {
                    return match self.compose_late_stroke(path, paint.state) {
                        Ok(()) => Flow::Continue,
                        Err(error) => self.fail(error),
                    };
                }
                // Путь с обводкой под компоновщиком (шаг 5в): обводка — один объект, `B` и
                // `b` — неявная группа ISO 32000-1 §11.7.4.4.
                if *stroke && self.composing() {
                    // Заливка цветом-паттерном типа 2 (шаг 5г): без неявной группы
                    // (`ca` = `CA` = 1, Normal, без маски) — шейдинг, затем обводка своим
                    // объектом; в группе — вид без модели. Обводка растрируется как часть
                    // `B` (бриф S1-39, Р1; `research/27` §17.1: группы нет — у обеих частей
                    // признака «прозрачная покраска» нет, и при `OP`); откат — одиночная `S`.
                    if let Some(rule) = fill
                        && shading_fill(paint.state)
                    {
                        let state = paint.state;
                        if compose::fill_stroke_grouped(state) {
                            // The implicit group of the solid `B` with a shading part (brief
                            // S1-85, R1, R2); a tiling stroke paints at its cell (R3).
                            let fill_pattern = state.fill.pattern.clone();
                            let stroke_pattern = stroke::shading_pattern(state);
                            let stroke_by = match stroke_pattern.as_deref() {
                                _ if tiling_color(&state.stroke) => stroke::By::Tiling,
                                Some(pattern) => stroke::By::Shading(pattern),
                                None => stroke::By::Solid,
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                state,
                                fill_pattern
                                    .as_deref()
                                    .map_or(stroke::By::Solid, stroke::By::Shading),
                                stroke_by,
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match &state.fill.pattern {
                            Some(pattern) => {
                                let pattern = Arc::clone(pattern);
                                crate::shading::pattern_fill(self, path, *rule, state, &pattern)
                            }
                            None => Ok(()),
                        };
                        let result = result.and_then(|()| {
                            self.in_fill_stroke = !self.rollback.pattern_b_stroke_alone;
                            let stroke = self.compose_path_stroke(path, state);
                            self.in_fill_stroke = false;
                            stroke
                        });
                        return match result {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    // Обводка узором-шейдингом (бриф S1-73 П2, Т4, Т5): заливка — объектом
                    // компоновщика, обводка — объектом шейдинга на области обводки; `B`,
                    // `b` под прозрачностью (неявная группа §11.7.4.4) — вид без модели.
                    if let Some(pattern) = stroke::shading_pattern(paint.state) {
                        let state = paint.state;
                        if let Some(rule) = fill
                            && compose::fill_stroke_grouped(state)
                        {
                            // The implicit group of the solid `B` with a shading stroke (brief
                            // S1-85, R1, R2); a tiling fill paints at its cell (R3).
                            let fill_by = if tiling_color(&state.fill) {
                                stroke::By::Tiling
                            } else {
                                stroke::By::Solid
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                state,
                                fill_by,
                                stroke::By::Shading(&pattern),
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match fill {
                            Some(rule) => self.compose_path(path, Some(*rule), false, state),
                            None => Ok(()),
                        };
                        let in_b = fill.is_some() && !self.rollback.pattern_b_stroke_alone;
                        let result = result.and_then(|()| {
                            self.compose_stroke_shading(path, state, &pattern, in_b)
                        });
                        return match result {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    // Обводка узором-плиткой (бриф S1-49, посадка 3): заливка — объектом
                    // компоновщика, обводка — областью до плиток; `B`, `b` под
                    // прозрачностью (неявная группа §11.7.4.4) — вид без модели.
                    if tiling_color(&paint.state.stroke) {
                        // The implicit group with a tiling stroke, open until its cell (brief
                        // S1-85, R1–R3).
                        if let Some(rule) = fill
                            && compose::fill_stroke_grouped(paint.state)
                        {
                            let fill_by = if tiling_color(&paint.state.fill) {
                                stroke::By::Tiling
                            } else {
                                stroke::By::Solid
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                paint.state,
                                fill_by,
                                stroke::By::Tiling,
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match fill {
                            Some(rule) => self.compose_path(path, Some(*rule), false, paint.state),
                            None => Ok(()),
                        };
                        return match result.and_then(|()| Device::stroke(self, path, paint.state)) {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    return match self.compose_path(path, *fill, *stroke, paint.state) {
                        Ok(()) => Flow::Continue,
                        Err(error) => self.fail(error),
                    };
                }
                // `B`, `b`: заливка, затем обводка — два рисования, каждое со своим
                // цветом и флагом (бриф S1-15, Р2; S1-24, Р11).
                if let Some(rule) = fill {
                    // Цвет-паттерн типа 2 (бриф S1-19, Р4); в компоновщике — шаг 5г S1-20.
                    if let Some(pattern) = &paint.state.fill.pattern
                        && shading_fill(paint.state)
                    {
                        let pattern = Arc::clone(pattern);
                        if let Err(error) =
                            crate::shading::pattern_fill(self, path, *rule, paint.state, &pattern)
                        {
                            return self.fail(error);
                        }
                    } else if tiling_color(&paint.state.fill) {
                        // Under transparency the group a late stroke may follow (brief S1-85,
                        // R1, R3): the frame of the solid `B`; the mask's group holds the
                        // stroke too (the frame and a pixel's margin of the stroke edge).
                        if self.composing() && compose::fill_stroke_grouped(paint.state) {
                            let frame = stroke::fill_stroke_frame(
                                path,
                                paint.state,
                                self.width,
                                self.height,
                            );
                            let drawn = compose::grown(&frame, 2, self.width, self.height);
                            self.fs_next = Some(compose::FsSpec::of(paint.state, frame, drawn));
                        }
                        let filled = self.tiling_fill(path, *rule, paint.state);
                        self.fs_next = None;
                        if let Err(error) = filled {
                            return self.fail(error);
                        }
                    } else {
                        match self.color(paint.state) {
                            Ok(true) => {
                                if let Err(error) = Device::fill(self, path, *rule, paint.state) {
                                    return self.fail(error);
                                }
                            }
                            Ok(false) => {}
                            Err(error) => return self.fail(error),
                        }
                    }
                }
                if *stroke && let Err(error) = Device::stroke(self, path, paint.state) {
                    return self.fail(error);
                }
                Flow::Continue
            }
            PaintKind::Text { font, glyphs } => match self.paint_text(paint, font, glyphs) {
                Ok(()) => Flow::Continue,
                Err(error) => self.fail(error),
            },
            PaintKind::Image(image) => {
                if !paint.visible {
                    return Flow::Continue;
                }
                match crate::image::draw(self, paint, image) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                }
            }
            PaintKind::Shading { shading, space } => {
                if !paint.visible {
                    return Flow::Continue;
                }
                match crate::shading::sh(self, paint, shading, space) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                }
            }
        }
    }

    fn enter_event(&mut self, scope: &Scope<'_>) -> Flow {
        // Плитка узора (бриф S1-49, посадка 3): база и сдвиг плитки.
        if let Scope::Pattern { tile: Some(_), .. } = scope {
            self.tile_enter();
        }
        // Обводка в глифе Type 3 — своё правило тонкой ненулевой (S1-24): глубина — у
        // обводки; выход — и после пропуска области.
        if let Scope::Glyph { .. } = scope {
            self.strokes.enter_glyph();
            self.glyph_scopes += 1;
        }
        // Компоновщик (бриф S1-20): группы и маски открываются на входе в область; область
        // открыта и при пропуске — её выход закрывает открытое.
        let run = match self.compose_enter(scope) {
            Ok(run) => run,
            Err(error) => return self.fail(error),
        };
        if !run {
            return Flow::Skip;
        }
        // Мягкая маска без компоновщика (16 бит, «черновик»): содержимое группы маски на
        // пластины не идёт (ревью диффа шага 4, п. 1).
        if matches!(scope, Scope::SoftMask { .. }) && !self.composing() {
            return Flow::Skip;
        }
        // Глиф Type 3 (бриф S1-18, Р10): в режиме 3 — пропуск.
        if let Scope::Glyph { render, .. } = scope {
            return if self.enter_glyph(*render) {
                Flow::Continue
            } else {
                Flow::Skip
            };
        }
        if !self.draft {
            return Flow::Continue;
        }
        // «Черновик»: ячейка паттерна без плиток устройства — неготовое рисование (Р10);
        // плитки готовых видов рисуются (бриф S1-49, посадка 3), неготовые отказаны до
        // ячейки (`refuse_tiling`). Мягкие маски рисуются компоновщиком (бриф S1-20).
        match scope {
            Scope::Pattern { tile: None, .. } => Flow::Skip,
            _ => Flow::Continue,
        }
    }

    fn leave_event(&mut self, scope: &Scope<'_>) {
        if let Scope::Glyph { .. } = scope {
            self.strokes.leave_glyph();
            self.glyph_scopes = self.glyph_scopes.saturating_sub(1);
            if let Err(error) = self.leave_glyph()
                && self.error.is_none()
            {
                self.error = Some(error);
            }
        }
        if self.error.is_none()
            && let Err(error) = self.compose_leave(scope)
        {
            self.error = Some(error);
        }
        if let Scope::Pattern { tile: Some(at), .. } = scope {
            self.tile_leave(at.index, at.count);
        }
    }
}

impl Sink for Device<'_> {
    /// `cs`, `CS` — событие регистрации плашек для связи серого страницы (бриф S1-15,
    /// замер В1 `measurements.md`): эквивалент плашки с запасным серым строит её при
    /// намерении на момент установки, как кеш связей gs.
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        self.fs_operator();
        if let Err(error) = self.compose_operator(op.name) {
            return self.fail(error);
        }
        if self
            .text_stroked
            .is_some_and(|(depth, ..)| depth == self.tilings_depth())
        {
            self.text_stroked = None;
        }
        // The end of a show (its operator event): the watch's glyphs of its paints go.
        if !self.fs_seen.is_empty() && self.fs_open.is_empty() {
            self.fs_seen_drop();
        }
        self.do_intent = (op.name == b"Do").then(|| ifpdf_color::intent_of(&op.state.intent));
        self.do_black_point = (op.name == b"Do").then_some(op.state.black_point);
        let space = match op.name {
            b"cs" => &op.state.fill.space,
            b"CS" => &op.state.stroke.space,
            // Рамка кэша глифа Type 3 (бриф S1-18, Р10).
            b"d1" => {
                return match self.glyph_d1(op.operands, op.state) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                };
            }
            b"sc" | b"scn" => {
                self.remember_index(op, &op.state.fill);
                return Flow::Continue;
            }
            b"SC" | b"SCN" => {
                self.remember_index(op, &op.state.stroke);
                return Flow::Continue;
            }
            _ => return Flow::Continue,
        };
        let Some(converter) = self.converter.as_mut() else {
            return Flow::Continue;
        };
        converter.set_black_point(op.state.black_point);
        match converter.register(space, ifpdf_color::intent_of(&op.state.intent)) {
            Ok(()) => Flow::Continue,
            Err(error) => self.fail(error.into()),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        // The open implicit group of a `B`, `b`, `Tr` 2, 6 with a tiling part (brief S1-85,
        // R3): this paint is its late stroke, or the group closes.
        let late = self.fs_paint();
        let flow = self.paint_event(paint, late);
        self.fs_paint_done();
        flow
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        self.fs_event();
        self.enter_event(scope)
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.fs_event();
        self.leave_event(scope);
    }

    fn tiles(&mut self, tiling: &ifpdf_content::Tiling<'_>) -> Option<usize> {
        if self.error.is_some() {
            return Some(0);
        }
        let depth = self.tilings_depth();
        let ours = self.fs_tiles();
        let count = self.tiles_begin(tiling);
        if ours {
            self.fs_tiles_begun(depth);
        }
        count
    }

    fn tiles_again(&mut self) -> Option<usize> {
        if self.error.is_some() {
            return None;
        }
        self.tiles_again_answer()
    }

    fn tile(&mut self, index: usize) -> Option<ifpdf_content::Tile> {
        self.tile_at(index)
    }

    /// Ширина кода из программы шрифта (бриф S1-18, Р7). Предел — ошибка страницы:
    /// прогон останавливается на следующем событии. Отказ модели у скрытого глифа —
    /// `None` без ошибки (короткое повторное ревью, Н2): позиция не сдвигается.
    fn width(&mut self, font: &Arc<ifpdf_content::Font>, code: u32, hidden: bool) -> Option<f64> {
        let text = self.text.as_mut()?;
        match text.width(font, code) {
            Ok(width) => width,
            Err(Error::Pdf(_)) if hidden => None,
            Err(error) => {
                self.error.get_or_insert(error);
                None
            }
        }
    }

    /// FontMatrix·(1, 0) программы Type 1 или CFF для ширины цепочки gs (`research/25`
    /// §13). Отказ шрифта — `None`: его разбирает рисование.
    fn font_matrix(&mut self, font: &Arc<ifpdf_content::Font>) -> Option<[f32; 2]> {
        self.text.as_mut()?.font_matrix(font)
    }

    /// FontMatrix глифа CIDFontType0 для ширины `/W` цепочки gs (`research/25` §25.1).
    /// Отказ шрифта — `None`: его разбирает рисование.
    fn cid_matrix(&mut self, font: &Arc<ifpdf_content::Font>, code: u32) -> Option<[f32; 4]> {
        self.text.as_mut()?.cid_matrix(font, code)
    }
}

/// Ошибка создания шрифтов страницы — как ошибка модели.
fn font_error(refusal: &ifpdf_font::Refusal) -> ifpdf_model::Error {
    ifpdf_model::Error::new(
        ifpdf_model::ErrorKind::Unsupported,
        format!("page fonts: {refusal}"),
    )
}

/// Плоскость нулей; отказ ОС — предел `memory` страницы `limit`, а не аварийный выход
/// (Р11).
/// Путь устройства из сегментов интерпретатора и CTM момента рисования (§2), со сдвигом
/// плитки узора на целое число пикселей `offset` (бриф S1-49, посадка 3, правило 3).
pub(crate) fn raster_path(segments: &[Segment], ctm: [f32; 6], offset: (i32, i32)) -> Path {
    let mut path = Path::new(ctm).with_offset(offset.0, offset.1);
    for segment in segments {
        match *segment {
            Segment::Move(x, y) => path.move_to(x, y),
            Segment::Line(x, y) => path.line_to(x, y),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => path.curve_to(x1, y1, x2, y2, x3, y3),
            Segment::Rect(x, y, w, h) => path.rect(x, y, w, h),
            Segment::Close => path.close(),
        }
    }
    path
}

fn raster_rule(rule: FillRule) -> Rule {
    match rule {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    }
}

/// Признак пространства — для неготового вида перевода цвета и защиты, если перепись
/// его не дала.
pub(crate) fn space_feature(space: &ColorSpace) -> Feature {
    match space {
        ColorSpace::DeviceGray => Feature::DeviceGray,
        ColorSpace::DeviceCMYK => Feature::DeviceCmyk,
        ColorSpace::DeviceRGB => Feature::DeviceRgb,
        ColorSpace::CalGray(_) => Feature::CalGray,
        ColorSpace::CalRGB(_) => Feature::CalRgb,
        ColorSpace::CalCMYK(_) => Feature::CalCmyk,
        ColorSpace::Lab(_) => Feature::Lab,
        ColorSpace::IccBased { .. } => Feature::IccBased,
        ColorSpace::Indexed { .. } => Feature::Indexed,
        ColorSpace::Pattern { .. } => Feature::TilingColored,
        ColorSpace::Separation { .. } => Feature::Separation,
        ColorSpace::DeviceN { .. } => Feature::DeviceN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Файл из одной страницы 4 × 4 pt с содержимым `content` и Indexed `/IC` (база
    /// DeviceCMYK, 4 записи).
    fn indexed_page(content: &[u8]) -> Vec<u8> {
        page_of(4, content)
    }

    /// Файл из одной страницы `side` × `side` pt с содержимым `content` и Indexed `/IC`.
    fn page_of(side: u32, content: &[u8]) -> Vec<u8> {
        let objects: [Vec<u8>; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {side} {side}] /Resources << \
                 /ColorSpace << /IC [/Indexed /DeviceCMYK 3 <00000000 40000000 80000000 \
                 c0000000>] >> >> /Contents 4 0 R >>"
            )
            .into_bytes(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content,
                b"\nendstream",
            ]
            .concat(),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        pdf
    }

    /// С7 у обводки (повторное ревью части 4, п. 2): `SC` с лексемой 2,4999999 (во float
    /// ровно 2,5 — индекс 3) запоминает точное число, индекс по нему — 2; целый индекс
    /// заливки не запоминается. Рисование обводки — S1-24: она берёт число через
    /// [`exact_of`] цвета обводки.
    #[test]
    fn stroke_index_from_lexeme() {
        let bytes = indexed_page(b"/IC CS 2.4999999 SC /IC cs 1 sc 0 0 1 1 re f");
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let options = Options::new(72);
        let layout = crate::geometry::layout(&page, &options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            &doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                device: layout.geometry.device,
            },
        )
        .unwrap()
        .value;
        let (census, _) = interpreter.inks_measured(&page);
        let limits = options.color.color();
        let planes = ifpdf_color::planes(&census.unwrap().inks, &limits).unwrap();
        let color = ifpdf_color::Options {
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let mut device = Device::new(
            &doc,
            &layout,
            &options,
            &planes,
            &color,
            None,
            false,
            false,
            &crate::Pass::default(),
        )
        .unwrap();
        interpreter.run_measured(&page, &mut device).0.unwrap();
        let exact: Vec<f64> = device.exact_index.values().copied().collect();
        assert_eq!(exact, [2.4999999]);
        assert_eq!(indexed_index(2.4999999, 3), 2);
        let float: f32 = "2.4999999".parse().unwrap();
        assert_eq!(indexed_index(f64::from(float), 3), 3);
    }

    /// Полосы списка прохода (`None` — запись сразу, без списка).
    fn list_spans(
        doc: &Document,
        page: &ifpdf_model::Page<'_>,
        options: &Options,
    ) -> Option<Vec<(i64, i64)>> {
        let layout = crate::geometry::layout(page, options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                device: layout.geometry.device,
            },
        )
        .unwrap()
        .value;
        let (census, _) = interpreter.inks_measured(page);
        let limits = options.color.color();
        let planes = ifpdf_color::planes(&census.unwrap().inks, &limits).unwrap();
        let color = ifpdf_color::Options {
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let device = Device::new(
            doc,
            &layout,
            options,
            &planes,
            &color,
            None,
            false,
            false,
            &crate::Pass::default(),
        )
        .unwrap();
        device.pipe().map(|pipe| pipe.band_spans())
    }

    /// Один поток — одна полоса на проход, вся страница — запись сразу без списка
    /// (решение координатора, посадка 3, дешёвые страницы); явная высота полосы (A2) и
    /// потоков больше одного — список полосами.
    #[test]
    fn one_thread_is_one_band_unless_rows_given() {
        let bytes = page_of(2000, b"0 0 0 1 k 0 0 500 500 re f");
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        for (threads, band_rows, list) in [(1, 0, false), (1, 7, true), (4, 0, true)] {
            let mut options = Options::new(72);
            options.threads = threads;
            options.band_rows = band_rows;
            assert!(
                crate::list::band_rows(2000, 4, Bits::Eight, false) < 2000,
                "страница выше полосы по умолчанию"
            );
            assert_eq!(
                list_spans(&doc, &page, &options).is_some(),
                list,
                "потоков {threads}, строк в полосе {band_rows}"
            );
        }
    }

    /// Высота полосы по умолчанию и выход не зависят от числа потоков (A10 брифа S1-36,
    /// принцип 5): при T = 2, 4 и 8 полосы списка — по `list::band_rows` строк (последняя
    /// — остаток), при T = 1 — запись сразу одной полосой (решение координатора, посадка 3,
    /// дешёвые страницы); пластины и `Spent` (кроме `memory`) одни при T = 1, 2, 4 и 8.
    #[test]
    fn default_bands_and_output_do_not_depend_on_threads() {
        let bytes = page_of(
            2000,
            b"0 0 0 1 k 0 0 500 500 re f 0.5 0.2 0 0 k 100 300 1800 1500 re f \
              0 0.7 0.3 0 k 0 1100 2000 37 re f",
        );
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let rows = i64::from(crate::list::band_rows(2000, 4, Bits::Eight, false));
        assert!(rows < 2000, "страница выше полосы по умолчанию");
        let mut want = None;
        for threads in [1, 2, 4, 8] {
            let mut options = Options::new(72);
            options.threads = threads;
            let spans = list_spans(&doc, &page, &options);
            if threads == 1 {
                assert_eq!(spans, None, "один поток — запись сразу");
            } else {
                let spans = spans.expect("список полос");
                assert!(
                    spans.iter().all(|&(a, b)| b - a == rows || b == 2000),
                    "потоков {threads}: полосы {spans:?}, по умолчанию {rows} строк"
                );
            }
            let rendered = crate::render(&doc, &page, &options).expect("рендер");
            let mut spent = rendered.spent;
            spent.memory = 0;
            let got = (rendered.plates, format!("{spent:?}"));
            match &want {
                None => want = Some(got),
                Some(w) => assert!(*w == got, "потоков {threads}: выход иной, чем при одном"),
            }
        }
    }
}
