//! Список закраски (бриф S1-36, Р2, устройство II): фаза А (интерпретатор и устройство,
//! один поток, порядок содержимого) пишет команды записи пикселей окнами; фаза Б
//! повторяет окно на полосах строк, задачи «окно × полоса» — на любом свободном потоке
//! (окно k полосы — после окна k − 1 той же полосы). Окно раскладывается по полосам при
//! записи (решение координатора, посадка 3, скорость фазы Б): строчные команды и
//! множества — только полосам, чьи строки они задевают, структура стека компоновщика —
//! всем; полоса без команд в окне его пропускает. Работа Б — команды и задетые полосы,
//! а не команды × полосы. Полоса — чистая функция команд и своих строк: запись команды —
//! тот же метод [`Band`] или того же стека компоновщика, что у рендера одной полосой, с
//! фильтром строк полосы (Р1); команда, не задевающая строк полосы, у неё ничего не
//! пишет и не отказывает, поэтому раскладка выхода не меняет. Счётчики и решения — из А
//! (Р4); аддитивный предел Б — `pixels` компоновщика — общий атомарный.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use ifpdf_raster::Runs;

use crate::band::Band;
use crate::device::compose::{BlendCmd, Replay};
use crate::{Bits, Error, Smooth};

/// Байт команд в окне: окно уходит полосам, когда набрало столько (оценка).
const WINDOW_BYTES: usize = 4 << 20;

/// Байт буферов полосы (Р4): высота полосы — от ширины, числа плоскостей и разрядности,
/// не от числа потоков; не меньше одной строки.
pub(crate) const BAND_BYTES: u64 = 4 << 20;

/// Окон, которые труба с полосой на весь проход ([`Pipeline::with_single`]) держит до
/// конца фазы А: список длиннее — страница не дешёвая, окна уходят полосам сразу.
/// Дешёвые страницы замера — не больше двух окон (`measurements.md`, «Дешёвые
/// страницы»).
const HOLD_WINDOWS: usize = 2;

/// Работа `pixels` фазы А, не больше которой страница без компоновщика с коротким
/// списком — дешёвая: повтор одной полосой на весь проход ([`Pipeline::settle`]).
/// Замер (`measurements.md`, «Дешёвые страницы»): у дешёвых — до 4,2·10⁸, у страниц с
/// выигрышем полос без компоновщика — от 1,8·10⁹; 2²⁹ ≈ 5,4·10⁸ — около четверти
/// секунды записи одним потоком.
pub(crate) const CHEAP_PIXELS: u64 = 1 << 29;

/// Значения и маска рисуемых плоскостей команды (общие у соседних команд).
#[derive(PartialEq, Eq)]
pub(crate) struct Ink {
    values: Vec<u16>,
    mask: Vec<bool>,
}

/// Команда записи пикселей.
pub(crate) enum Cmd {
    /// Заливка, обводка, текст ([`Band::put`]).
    Put { runs: Runs, ink: Arc<Ink> },
    /// Пролёт изображения ([`Band::span`]).
    Span {
        y: i32,
        x: (usize, usize),
        ink: Arc<Ink>,
        source: Option<Smooth>,
    },
    /// Покрытие `ImageMask` в пикселе ([`Band::cover`]).
    Cover {
        y: i32,
        x: usize,
        a: u8,
        ink: Arc<Ink>,
    },
    /// Сплошной отрезок шейдинга ([`Band::solid`]).
    Solid {
        y: i32,
        x: (i32, i32),
        cv: Arc<[u16]>,
        drawn: Arc<[bool]>,
        smooth: Option<Option<Smooth>>,
    },
    /// Линейный отрезок шейдинга ([`Band::linear`]).
    Linear {
        y: i32,
        x: (i32, i32),
        l: (i32, i64),
        c: Box<[i64]>,
        drawn: Arc<[bool]>,
        smooth: Option<Option<Smooth>>,
    },
    /// Периодическая заливка узором-плиткой ([`Band::periodic`]).
    Periodic(Arc<Periodic>),
    /// Действие стека компоновщика.
    Blend(BlendCmd),
    /// Проба тестов: паника полосы.
    #[cfg(test)]
    Panic,
}

/// Периодическая заливка (бриф S1-49, посадка 3, правило 7): образец ячейки — множества и
/// краски в рамке плитки [0, `x.clip`) × [0, `y.clip`) — на плитках осевой решётки,
/// обтравленный областью рисования. Растр образца строит полоса ([`Band::periodic`]).
pub(crate) struct Periodic {
    pub(crate) cells: Vec<(Runs, Arc<Ink>)>,
    pub(crate) x: crate::tiling::Axis,
    pub(crate) y: crate::tiling::Axis,
    /// Сдвиг рамки рисования узором, px: начало плитки k — `frame` + `start` + сдвиг k.
    pub(crate) frame: (i64, i64),
    pub(crate) region: Arc<ifpdf_raster::Area>,
    /// Различные начала плиток по осям над областью (в рамке рисования узором).
    pub(crate) starts: (crate::tiling::Starts, crate::tiling::Starts),
}

impl Periodic {
    /// Значения и рисуемые плоскости краски множества образца.
    pub(crate) fn ink(ink: &Ink) -> (&[u16], &[bool]) {
        (&ink.values, &ink.mask)
    }
}

/// Запись образца ячейки (бриф S1-49, посадка 3, правило 7): множества [`Target::put`] в
/// рамке плитки по порядку; иная запись пикселей (изображение, покрытие, шейдинг) — образец
/// не годится (`other`).
pub(crate) struct Record {
    pub(crate) cells: Vec<(Runs, Arc<Ink>)>,
    pub(crate) other: bool,
    planes: usize,
    bits: Bits,
}

impl Record {
    pub(crate) fn new(planes: usize, bits: Bits) -> Record {
        Record {
            cells: Vec::new(),
            other: false,
            planes,
            bits,
        }
    }
}

/// Куда пишет устройство: полоса на всю страницу (запись сразу) или список команд.
pub(crate) enum Target {
    Band(Band),
    List(Sink),
    /// Полосы после прохода, по порядку строк.
    Bands(Vec<Band>),
    /// Образец ячейки узора-плитки ([`Record`]).
    Record(Record),
}

impl Target {
    pub(crate) fn planes(&self) -> usize {
        match self {
            Target::Band(band) => band.planes(),
            Target::List(sink) => sink.planes,
            Target::Bands(bands) => bands.first().map_or(0, Band::planes),
            Target::Record(record) => record.planes,
        }
    }

    pub(crate) fn bits(&self) -> Bits {
        match self {
            Target::Band(band) => band.bits(),
            Target::List(sink) => sink.bits,
            Target::Bands(bands) => bands.first().map_or(Bits::Eight, Band::bits),
            Target::Record(record) => record.bits,
        }
    }

    /// [`Band::put`].
    pub(crate) fn put(&mut self, runs: &Runs, values: &[u16], mask: &[bool]) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.put(runs, values, mask),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                let bytes = runs.memory() as usize;
                sink.push(
                    Cmd::Put {
                        runs: runs.clone(),
                        ink,
                    },
                    bytes,
                );
                Ok(())
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                let ink = Arc::new(Ink {
                    values: values.to_vec(),
                    mask: mask.to_vec(),
                });
                record.cells.push((runs.clone(), ink));
                Ok(())
            }
        }
    }

    /// [`Band::periodic`].
    pub(crate) fn periodic(&mut self, periodic: Periodic) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.periodic(&periodic),
            Target::List(sink) => {
                let bytes = periodic
                    .cells
                    .iter()
                    .map(|(runs, ink)| runs.memory() as usize + ink.values.len() * 3)
                    .sum::<usize>()
                    .saturating_add(
                        usize::try_from(
                            periodic
                                .starts
                                .0
                                .bytes()
                                .saturating_add(periodic.starts.1.bytes()),
                        )
                        .unwrap_or(usize::MAX),
                    );
                sink.push(Cmd::Periodic(Arc::new(periodic)), bytes);
                Ok(())
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::span`].
    pub(crate) fn span(
        &mut self,
        y: i32,
        x: (usize, usize),
        values: &[u16],
        mask: &[bool],
        source: Option<Smooth>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.span(y, x.0, x.1, values, mask, source),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                sink.push(Cmd::Span { y, x, ink, source }, 0);
                Ok(())
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::cover`].
    pub(crate) fn cover(
        &mut self,
        y: i32,
        x: usize,
        a: u8,
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.cover(y, x, a, values, mask),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                sink.push(Cmd::Cover { y, x, a, ink }, 0);
                Ok(())
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::solid`].
    pub(crate) fn solid(
        &mut self,
        y: i32,
        x: (i32, i32),
        cv: &[u16],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.solid(y, x, cv, drawn, smooth),
            Target::List(sink) => {
                let (cv, drawn) = sink.shade(cv, drawn);
                let bytes = cv.len() * 2;
                sink.push(
                    Cmd::Solid {
                        y,
                        x,
                        cv,
                        drawn,
                        smooth,
                    },
                    bytes,
                );
                Ok(())
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }

    /// [`Band::linear`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linear(
        &mut self,
        y: i32,
        x: (i32, i32),
        l: (i32, i64),
        c0: &[i64],
        c1: &[i64],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.linear(y, x, l, c0, c1, drawn, smooth),
            Target::List(sink) => {
                let (_, drawn) = sink.shade(&[], drawn);
                let c: Box<[i64]> = c0.iter().chain(c1).copied().collect();
                let bytes = c.len() * 8;
                sink.push(
                    Cmd::Linear {
                        y,
                        x,
                        l,
                        c,
                        drawn,
                        smooth,
                    },
                    bytes,
                );
                Ok(())
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.other = true;
                Ok(())
            }
        }
    }
}

/// Цвет и рисуемые плоскости отрезка шейдинга.
type Shade = (Arc<[u16]>, Arc<[bool]>);

/// Окно команд и их раскладка по полосам.
#[derive(Default)]
pub(crate) struct Window {
    cmds: Vec<Cmd>,
    /// Номер первой команды окна в проходе (порядок ошибок полос, [`Pipeline::finish`]).
    base: u64,
    /// Номера команд окна для всех полос.
    all: Vec<u32>,
    /// Номера команд окна по полосам: команды, задевающие строки полосы, но не всех полос.
    own: Vec<Vec<u32>>,
    /// Полосы со своими командами в окне (по порядку; считаются до замка трубы).
    touched: Vec<usize>,
}

impl Window {
    /// У полосы в окне нет команд.
    fn idle(&self, slot: usize) -> bool {
        self.all.is_empty() && self.own.get(slot).is_none_or(Vec::is_empty)
    }

    /// Раскладка окна для одной полосы на весь проход: её команды — команды всех полос и
    /// свои команды каждой полосы, по порядку окна, каждая один раз; команда, не
    /// задевшая ни одной полосы, не задевает и её.
    fn merge(&mut self) {
        if self.own.is_empty() {
            return;
        }
        let mut mark = vec![false; self.cmds.len()];
        for &k in self.all.iter().chain(self.own.iter().flatten()) {
            if let Some(m) = mark.get_mut(k as usize) {
                *m = true;
            }
        }
        self.all = (mark.iter().enumerate())
            .filter(|(_, m)| **m)
            .map(|(k, _)| u32::try_from(k).unwrap_or(u32::MAX))
            .collect();
        self.own = Vec::new();
        self.touched = Vec::new();
    }
}

/// Байт номера команды в раскладке окна.
const INDEX_BYTES: usize = std::mem::size_of::<u32>();

/// Запись команд фазы А: окно до [`WINDOW_BYTES`], затем — полосам.
pub(crate) struct Sink {
    pipe: Arc<Pipeline>,
    window: Window,
    bytes: usize,
    last: Option<Arc<Ink>>,
    shade: Option<Shade>,
    planes: usize,
    bits: Bits,
}

impl Sink {
    pub(crate) fn new(pipe: Arc<Pipeline>, planes: usize, bits: Bits) -> Sink {
        Sink {
            pipe,
            window: Window::default(),
            bytes: 0,
            last: None,
            shade: None,
            planes,
            bits,
        }
    }

    /// Команда в окно и в раскладку окна по полосам; `bytes` — её данные сверх самой
    /// команды (раскладка — в счёт окна).
    pub(crate) fn push(&mut self, cmd: Cmd, bytes: usize) {
        if self.window.cmds.capacity() == 0 {
            // Окно не больше `WINDOW_BYTES` — команд в нём не больше этого: без
            // перевыделений по ходу записи.
            self.window
                .cmds
                .reserve_exact(WINDOW_BYTES / std::mem::size_of::<Cmd>() + 1);
        }
        let index = u32::try_from(self.window.cmds.len()).unwrap_or(u32::MAX);
        let bands = self.pipe.rows.len();
        let touched = self.pipe.route(&cmd);
        let routed = if touched.len() >= bands {
            self.window.all.push(index);
            INDEX_BYTES
        } else {
            if self.window.own.len() < bands {
                self.window.own.resize_with(bands, Vec::new);
            }
            for slot in touched.clone() {
                if let Some(own) = self.window.own.get_mut(slot) {
                    own.push(index);
                }
            }
            touched.len() * INDEX_BYTES
        };
        self.window.cmds.push(cmd);
        self.bytes += bytes + std::mem::size_of::<Cmd>() + routed;
        if self.bytes >= WINDOW_BYTES {
            self.flush();
        }
    }

    /// Окно — полосам.
    pub(crate) fn flush(&mut self) {
        if self.window.cmds.is_empty() {
            return;
        }
        let mut window = std::mem::take(&mut self.window);
        self.bytes = 0;
        window.touched = (window.own.iter().enumerate())
            .filter(|(_, own)| !own.is_empty())
            .map(|(slot, _)| slot)
            .collect();
        self.pipe.send(window);
    }

    /// Краска команды: та же `Arc`, что у прошлой, если значения и маска те же.
    fn ink(&mut self, values: &[u16], mask: &[bool]) -> Arc<Ink> {
        if let Some(last) = &self.last
            && last.values == values
            && last.mask == mask
        {
            return Arc::clone(last);
        }
        let ink = Arc::new(Ink {
            values: values.to_vec(),
            mask: mask.to_vec(),
        });
        self.last = Some(Arc::clone(&ink));
        ink
    }

    /// Цвет и рисуемые плоскости отрезка шейдинга (общие у соседних).
    fn shade(&mut self, cv: &[u16], drawn: &[bool]) -> (Arc<[u16]>, Arc<[bool]>) {
        if let Some((c, d)) = &self.shade
            && &c[..] == cv
            && &d[..] == drawn
        {
            return (Arc::clone(c), Arc::clone(d));
        }
        let pair: (Arc<[u16]>, Arc<[bool]>) = (cv.into(), drawn.into());
        self.shade = Some((Arc::clone(&pair.0), Arc::clone(&pair.1)));
        pair
    }

    /// Труба полос.
    pub(crate) fn pipe(&self) -> &Arc<Pipeline> {
        &self.pipe
    }
}

/// Полоса фазы Б: буферы, стек компоновщика полосы, первая ошибка.
pub(crate) struct Job {
    pub(crate) band: Band,
    pub(crate) replay: Option<Replay>,
    /// Первая ошибка полосы: номер команды и ошибка; дальше полоса не пишет.
    error: Option<(u64, Error)>,
    /// Работа `pixels` компоновщика полосы, уже сложенная в общий счётчик.
    pixels: u64,
    /// Пик памяти компоновщика полосы, уже сложенный в общую сумму пиков.
    peak: u64,
}

impl Job {
    pub(crate) fn new(band: Band, replay: Option<Replay>) -> Job {
        Job {
            band,
            replay,
            error: None,
            pixels: 0,
            peak: 0,
        }
    }

    /// Полоса и её стек компоновщика.
    pub(crate) fn into_parts(self) -> (Band, Option<Replay>) {
        (self.band, self.replay)
    }

    /// Повтор окна на полосе `slot`: её команды и команды всех полос — по порядку окна.
    fn run(&mut self, slot: usize, window: &Window, pipe: &Pipeline) {
        let own = window.own.get(slot).map_or(&[][..], Vec::as_slice);
        let (mut own, mut all) = (own.iter().peekable(), window.all.iter().peekable());
        let mut applied = 0u64;
        loop {
            let next = match (own.peek(), all.peek()) {
                (Some(a), Some(b)) if a < b => own.next(),
                (Some(_), None) => own.next(),
                _ => all.next(),
            };
            let Some(&k) = next else {
                break;
            };
            if self.error.is_some() || pipe.stop.load(Ordering::Relaxed) {
                break;
            }
            let Some(cmd) = window.cmds.get(k as usize) else {
                continue;
            };
            let index = window.base + u64::from(k);
            applied += 1;
            let result = self.apply(cmd);
            if let Some(replay) = &self.replay {
                let pixels = replay.pixels();
                let delta = pixels.saturating_sub(self.pixels);
                self.pixels = pixels;
                if delta > 0 && add(&pipe.pixels, delta) > pipe.pixels_limit {
                    pipe.stop.store(true, Ordering::Relaxed);
                    pipe.over.store(true, Ordering::Relaxed);
                }
                // Память (Р3, Р4): стеки всех полос живут весь проход — в счёт идёт
                // сумма пиков полос. Она от расписания не зависит (пик полосы — функция
                // её команд), а живая память полос её не превышает.
                let peak = replay.work.peak;
                let delta = peak.saturating_sub(self.peak);
                self.peak = peak;
                if delta > 0 && add(&pipe.memory, delta) > pipe.memory_limit {
                    pipe.stop.store(true, Ordering::Relaxed);
                    pipe.over_memory.store(true, Ordering::Relaxed);
                }
            }
            if let Err(error) = result {
                self.error = Some((index, error));
            }
        }
        pipe.applied.fetch_add(applied, Ordering::Relaxed);
    }

    fn apply(&mut self, cmd: &Cmd) -> Result<(), Error> {
        let band = &mut self.band;
        match cmd {
            Cmd::Put { runs, ink } => band.put(runs, &ink.values, &ink.mask),
            Cmd::Span { y, x, ink, source } => {
                band.span(*y, x.0, x.1, &ink.values, &ink.mask, *source)
            }
            Cmd::Cover { y, x, a, ink } => band.cover(*y, *x, *a, &ink.values, &ink.mask),
            Cmd::Solid {
                y,
                x,
                cv,
                drawn,
                smooth,
            } => band.solid(*y, *x, cv, drawn, *smooth),
            Cmd::Linear {
                y,
                x,
                l,
                c,
                drawn,
                smooth,
            } => {
                let (c0, c1) = c.split_at(c.len() / 2);
                band.linear(*y, *x, *l, c0, c1, drawn, *smooth)
            }
            Cmd::Periodic(periodic) => band.periodic(periodic),
            Cmd::Blend(cmd) => match self.replay.as_mut() {
                Some(replay) => replay.apply(cmd, band),
                None => Ok(()),
            },
            #[cfg(test)]
            Cmd::Panic => panic!("проба теста: паника полосы"),
        }
    }
}

/// Полосы прохода и окна команд в работе.
pub(crate) struct Pipeline {
    state: Mutex<State>,
    /// Потокам закраски: есть задача или конец.
    ready: Condvar,
    /// Фазе А: окно освободилось.
    space: Condvar,
    /// Строки полос по порядку (раскладка окна, [`Pipeline::route`]).
    rows: Vec<(i64, i64)>,
    /// Полосы подряд равной высоты (последняя — не выше): первая строка и высота —
    /// номер полосы строки делением, без поиска.
    step: Option<(i64, i64)>,
    /// Применений «команда × полоса» (мера работы фазы Б: команды и задетые полосы).
    applied: AtomicU64,
    /// Окон в работе не больше (бюджет памяти списка).
    budget: usize,
    /// Потоков закраски.
    threads: usize,
    /// Работа `pixels` компоновщика всех полос (аддитивный предел Б, Р4).
    pixels: AtomicU64,
    pixels_limit: u64,
    /// Сумма пиков памяти компоновщика полос и её предел (бюджет компоновщика страницы).
    memory: AtomicU64,
    memory_limit: u64,
    /// Полосы больше не пишут: сумма `pixels` или пиков памяти больше предела, паника.
    stop: AtomicBool,
    over: AtomicBool,
    over_memory: AtomicBool,
    panicked: AtomicBool,
}

struct State {
    /// Окна в работе и число полос, которым окно ещё нужно (полосы с командами в нём).
    windows: VecDeque<(Arc<Window>, usize)>,
    /// Полоса на весь проход ([`Pipeline::with_single`]): пока она есть, окна А держатся
    /// в `held` (не больше [`HOLD_WINDOWS`]); `None` — окна уходят полосам сразу.
    /// В куче: состояние трубы под замком — маленькое (замок берут все потоки).
    single: Option<Box<Job>>,
    held: Vec<Window>,
    /// Полосы сведены к одной ([`Pipeline::settle`]): окна — её раскладкой.
    merged: bool,
    /// Номер окна `windows[0]`.
    first: usize,
    /// Команд в отданных окнах.
    sent: u64,
    /// А закончила: новых окон не будет.
    closed: bool,
    slots: Vec<Slot>,
    /// Полосы с задачей: (номер окна, полоса), старейшее окно — первым.
    queue: BinaryHeap<Reverse<(usize, usize)>>,
    /// Полос в работе на потоках.
    busy: usize,
}

/// Полоса прохода: в работе на потоке (`job` — `None`), в очереди задач (окно `next` с
/// её командами) или ждёт окна с её командами (`waiting`).
struct Slot {
    job: Option<Job>,
    /// Номер окна полосы: в работе или следующего с её командами ([`skip`]).
    next: usize,
    /// В окнах в работе команд полосы нет; `next` устарел.
    waiting: bool,
}

/// Задача: полоса, её окно.
type Task = (usize, Job, Arc<Window>);

impl Pipeline {
    pub(crate) fn new(
        jobs: Vec<Job>,
        threads: usize,
        (pixels_limit, carry): (u64, u64),
        memory_limit: u64,
    ) -> Pipeline {
        let rows: Vec<(i64, i64)> = jobs
            .iter()
            .map(|job| {
                let rows = job.band.rows();
                (rows.start as i64, rows.end as i64)
            })
            .collect();
        let step = rows.first().and_then(|&(start, end)| {
            let height = end - start;
            let last = rows.len() - 1;
            let uniform = rows.iter().enumerate().all(|(i, &(a, b))| {
                a == start + i as i64 * height && (b - a == height || (i == last && b > a))
            });
            (height > 0 && uniform).then_some((start, height))
        });
        Pipeline {
            rows,
            step,
            applied: AtomicU64::new(0),
            state: Mutex::new(State {
                windows: VecDeque::new(),
                single: None,
                held: Vec::new(),
                merged: false,
                first: 0,
                sent: 0,
                closed: false,
                slots: jobs
                    .into_iter()
                    .map(|job| Slot {
                        job: Some(job),
                        next: 0,
                        waiting: true,
                    })
                    .collect(),
                queue: BinaryHeap::new(),
                busy: 0,
            }),
            ready: Condvar::new(),
            space: Condvar::new(),
            budget: 2 * threads.max(1) + 2,
            threads: threads.max(1),
            pixels: AtomicU64::new(carry),
            pixels_limit,
            memory: AtomicU64::new(0),
            memory_limit,
            stop: AtomicBool::new(false),
            over: AtomicBool::new(false),
            over_memory: AtomicBool::new(false),
            panicked: AtomicBool::new(false),
        }
    }

    /// Дешёвая страница (решение координатора, посадка 3, дешёвые страницы): `job` —
    /// полоса на все строки прохода. Окна А держатся до [`Pipeline::settle`], пока их не
    /// больше [`HOLD_WINDOWS`]; дешёвая страница повторяется одной этой полосой — без
    /// буферов полос и их сборки, выход тот же (полоса — функция команд и своих строк).
    pub(crate) fn with_single(self, job: Job) -> Pipeline {
        self.lock().single = Some(Box::new(job));
        self
    }

    /// Конец записи фазы А: `cheap` — страница дешёвая, повтор — полосой на весь проход
    /// (если окна ещё держатся); иначе держащиеся окна — полосам.
    pub(crate) fn settle(&self, cheap: bool) {
        let mut state = self.lock();
        let Some(single) = state.single.take() else {
            return;
        };
        if cheap {
            state.slots = vec![Slot {
                job: Some(*single),
                next: 0,
                waiting: true,
            }];
            state.merged = true;
        }
        for window in std::mem::take(&mut state.held) {
            self.dispatch(&mut state, window);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Полосы, чьи строки команда задевает: строчные команды — полоса строки `y`,
    /// множества — полосы рамки, прочее (структура стека компоновщика) — все.
    fn route(&self, cmd: &Cmd) -> std::ops::Range<usize> {
        let rows = match cmd {
            Cmd::Periodic(periodic) => {
                let b = periodic.region.outer();
                if b.y0 >= b.y1 {
                    return 0..0;
                }
                (i64::from(b.y0), i64::from(b.y1))
            }
            Cmd::Put { runs, .. } | Cmd::Blend(BlendCmd::Runs { runs, .. }) => {
                match runs.bounds() {
                    Some(b) => (i64::from(b.y0), i64::from(b.y1)),
                    None => return 0..0,
                }
            }
            Cmd::Span { y, .. }
            | Cmd::Cover { y, .. }
            | Cmd::Solid { y, .. }
            | Cmd::Linear { y, .. } => (i64::from(*y), i64::from(*y) + 1),
            Cmd::Blend(BlendCmd::Mark { y, .. }) => (i64::from(*y), i64::from(*y) + 1),
            _ => return 0..self.rows.len(),
        };
        if let (Some((start, height)), Some(&(_, end))) = (self.step, self.rows.last()) {
            let (a, b) = (rows.0.max(start), rows.1.min(end));
            if a >= b {
                return 0..0;
            }
            let lo = ((a - start) / height) as usize;
            let hi = ((b - 1 - start) / height) as usize + 1;
            return lo..hi.min(self.rows.len());
        }
        let lo = self.rows.partition_point(|&(_, end)| end <= rows.0);
        let hi = self.rows.partition_point(|&(start, _)| start < rows.1);
        lo..hi.max(lo)
    }

    /// Строки полос прохода: [начало, конец) каждой.
    #[cfg(test)]
    pub(crate) fn band_spans(&self) -> Vec<(i64, i64)> {
        self.rows.clone()
    }

    /// Применений «команда × полоса» за проход.
    #[cfg(test)]
    pub(crate) fn applied(&self) -> u64 {
        self.applied.load(Ordering::Relaxed)
    }

    /// Окно от А. Окон в работе больше бюджета — А сама закрашивает старейшее (при
    /// одном потоке иначе — взаимная блокировка; ревью А-12).
    fn send(&self, window: Window) {
        let mut state = self.lock();
        if state.single.is_some() {
            if state.held.len() < HOLD_WINDOWS {
                state.held.push(window);
                return;
            }
            // Список длиннее: страница не дешёвая.
            state.single = None;
            for held in std::mem::take(&mut state.held) {
                self.dispatch(&mut state, held);
            }
        }
        while state.windows.len() >= self.budget {
            match take(&mut state) {
                Some(task) => {
                    drop(state);
                    let done = self.run(task);
                    state = self.lock();
                    self.put_back(&mut state, done);
                }
                None => {
                    state = self.space.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
        self.dispatch(&mut state, window);
    }

    /// Окно — в работу: полосам с его командами.
    fn dispatch(&self, state: &mut State, mut window: Window) {
        if state.merged {
            window.merge();
        }
        window.base = state.sent;
        state.sent += window.cmds.len() as u64;
        // Полосы с командами окна: все (общие команды) или свои.
        let targets: Vec<usize> = match window.all.is_empty() {
            true => std::mem::take(&mut window.touched),
            false => (0..state.slots.len()).collect(),
        };
        let index = state.first + state.windows.len();
        state.windows.push_back((Arc::new(window), targets.len()));
        // Ждавшие полосы — в очередь.
        for slot in targets {
            if let Some(s) = state.slots.get_mut(slot)
                && s.waiting
            {
                s.waiting = false;
                s.next = index;
                state.queue.push(Reverse((index, slot)));
                self.ready.notify_one();
            }
        }
        self.release(state);
    }

    /// Задача; паника полосы — её ошибка и остановка всех полос (ни один поток не
    /// ждёт полосу, которая не вернётся; ревью безопасности посадки 3).
    fn run(&self, (slot, mut job, window): Task) -> (usize, Job) {
        if catch_unwind(AssertUnwindSafe(|| job.run(slot, &window, self))).is_err() {
            self.panicked.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
        }
        (slot, job)
    }

    /// Полоса закрасила окно: окно ей больше не нужно; следующее окно с её командами —
    /// в очередь; окна, не нужные ни одной полосе, освобождаются.
    fn put_back(&self, state: &mut State, (slot, job): (usize, Job)) {
        state.busy = state.busy.saturating_sub(1);
        let first = state.first;
        let Some(s) = state.slots.get_mut(slot) else {
            return;
        };
        s.job = Some(job);
        let done = s.next;
        s.next += 1;
        if let Some((_, pending)) = done
            .checked_sub(first)
            .and_then(|i| state.windows.get_mut(i))
        {
            *pending = pending.saturating_sub(1);
        }
        let end = state.first + state.windows.len();
        match skip(state, slot) {
            Some(next) if next < end => {
                state.queue.push(Reverse((next, slot)));
                self.ready.notify_one();
            }
            _ => {
                if let Some(s) = state.slots.get_mut(slot) {
                    s.waiting = true;
                }
            }
        }
        self.release(state);
        if state.closed && state.busy == 0 && state.queue.is_empty() {
            self.ready.notify_all();
        }
    }

    /// Окна в начале, не нужные ни одной полосе, освобождаются; А — место для окна.
    fn release(&self, state: &mut State) {
        let mut freed = false;
        while state
            .windows
            .front()
            .is_some_and(|(_, pending)| *pending == 0)
        {
            state.windows.pop_front();
            state.first += 1;
            freed = true;
        }
        if freed {
            self.space.notify_one();
        }
    }

    /// Поток закраски: задачи, пока А не закончила и окна не закрашены.
    pub(crate) fn work(&self) {
        let mut state = self.lock();
        loop {
            // Задач больше, чем потоков, — пачкой (свою долю очереди): меньше захватов
            // замка на мелких задачах (много полос, мало команд у каждой).
            let share = state.queue.len().div_ceil(self.threads).max(1);
            let tasks: Vec<Task> = std::iter::from_fn(|| take(&mut state))
                .take(share)
                .collect();
            if !tasks.is_empty() {
                drop(state);
                let done: Vec<(usize, Job)> =
                    tasks.into_iter().map(|task| self.run(task)).collect();
                state = self.lock();
                for done in done {
                    self.put_back(&mut state, done);
                }
                continue;
            }
            if state.closed && state.busy == 0 {
                self.ready.notify_all();
                return;
            }
            state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// А закончила; держащиеся окна — полосам.
    pub(crate) fn close(&self) {
        self.settle(false);
        self.lock().closed = true;
        self.ready.notify_all();
    }

    /// Полосы по порядку строк (после [`Pipeline::close`] и [`Pipeline::work`]) и ошибка
    /// Б: отказ аддитивного предела — раньше прочих; иначе — первая по порядку команд,
    /// при равном номере — полосы с меньшим y0.
    pub(crate) fn finish(&self) -> (Vec<Job>, Option<Error>) {
        let mut state = self.lock();
        let jobs: Vec<Job> = state.slots.drain(..).filter_map(|s| s.job).collect();
        if self.panicked.load(Ordering::Relaxed) {
            let error = Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                "band painting: panic".to_string(),
            ));
            return (jobs, Some(error));
        }
        if self.over_memory.load(Ordering::Relaxed) {
            let error = Error::Limit {
                what: "memory",
                need: self.memory_limit.saturating_add(1),
                limit: self.memory_limit,
            };
            return (jobs, Some(error));
        }
        if self.over.load(Ordering::Relaxed) {
            let error = Error::Limit {
                what: "pixels",
                need: self.pixels_limit.saturating_add(1),
                limit: self.pixels_limit,
            };
            return (jobs, Some(error));
        }
        let mut first: Option<(u64, Error)> = None;
        for job in &jobs {
            if let Some((index, error)) = &job.error
                && first.as_ref().is_none_or(|(i, _)| index < i)
            {
                first = Some((*index, error.clone()));
            }
        }
        (jobs, first.map(|(_, error)| error))
    }
}

/// Конец фазы А при любом выходе из неё (в том числе панике): потоки Б не ждут вечно.
pub(crate) struct Close<'a>(pub(crate) &'a Pipeline);

impl Drop for Close<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Прибавить к общему счётчику; итог.
fn add(total: &AtomicU64, delta: u64) -> u64 {
    total
        .fetch_add(delta, Ordering::Relaxed)
        .saturating_add(delta)
}

/// Задача с наименьшим номером окна (старейшее окно освобождается первым).
fn take(state: &mut State) -> Option<Task> {
    let Reverse((index, slot)) = state.queue.pop()?;
    let window = Arc::clone(&state.windows.get(index.checked_sub(state.first)?)?.0);
    let job = state.slots.get_mut(slot)?.job.take()?;
    state.busy += 1;
    Some((slot, job, window))
}

/// Полоса не в работе пропускает окна, где у неё нет команд; итог — её окно (с её
/// командами или конец), `None` — полоса в работе.
fn skip(state: &mut State, slot: usize) -> Option<usize> {
    let State {
        windows,
        first,
        slots,
        ..
    } = state;
    let s = slots.get_mut(slot)?;
    s.job.as_ref()?;
    while s
        .next
        .checked_sub(*first)
        .and_then(|i| windows.get(i))
        .is_some_and(|(w, _)| w.idle(slot))
    {
        s.next += 1;
    }
    Some(s.next)
}

/// Строк в полосе (Р4): буферы полосы — около [`BAND_BYTES`]; не меньше одной строки.
pub(crate) fn band_rows(width: u32, planes: usize, bits: Bits, compose: bool) -> u32 {
    let sample = match bits {
        Bits::Eight => 1u64,
        Bits::Sixteen => 2,
    };
    // Компоновщик: буфер страницы — каналы и альфа.
    let planes = planes as u64 + u64::from(compose);
    let row = u64::from(width)
        .saturating_mul(planes.max(1))
        .saturating_mul(sample)
        .max(1);
    u32::try_from((BAND_BYTES / row).max(1)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use ifpdf_model::Name;
    use ifpdf_raster::PixelRect;

    use super::*;

    /// Итог `f` не позже `seconds` секунд; зависание — провал теста, а не вечный прогон.
    fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(Duration::from_secs(seconds)) {
            Ok(value) => value,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("зависание дольше {seconds} с"),
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("паника вместо итога"),
        }
    }

    /// Проход 8 полос по 2 строки, 20 окон; в окне `bad` — паника полосы.
    fn pass(threads: usize, bad: usize) -> Option<Error> {
        let jobs = (0..8)
            .map(|i| {
                let band = Band::new(
                    4,
                    16,
                    i * 2..i * 2 + 2,
                    Bits::Eight,
                    1 << 20,
                    [Name::new(b"Cyan")],
                    false,
                );
                Job::new(band, None)
            })
            .collect();
        let pipe = Arc::new(Pipeline::new(jobs, threads, (u64::MAX, 0), u64::MAX));
        let ink = Arc::new(Ink {
            values: vec![65535],
            mask: vec![true],
        });
        std::thread::scope(|scope| {
            let close = Close(&pipe);
            for _ in 1..threads {
                scope.spawn(|| pipe.work());
            }
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for k in 0..20 {
                let cmd = if k == bad {
                    Cmd::Panic
                } else {
                    let rect = PixelRect {
                        x0: 0,
                        y0: 0,
                        x1: 4,
                        y1: 16,
                    };
                    Cmd::Put {
                        runs: Runs::from_rect(&rect),
                        ink: Arc::clone(&ink),
                    }
                };
                sink.push(cmd, 0);
                sink.flush();
            }
            drop(close);
            pipe.work();
        });
        pipe.finish().1
    }

    /// Полоса строк `rows` страницы 64 × 600, одна плоскость.
    fn strip(rows: std::ops::Range<u32>) -> Band {
        Band::new(
            64,
            600,
            rows,
            Bits::Eight,
            1 << 30,
            [Name::new(b"Cyan")],
            false,
        )
    }

    /// Плоскость полос по порядку строк.
    fn joined(bands: Vec<Band>) -> Vec<u8> {
        let parts = bands
            .into_iter()
            .map(|band| band.part(false, &[]))
            .collect();
        match crate::band::join(parts, 4)
            .expect("сборка")
            .0
            .pop()
            .map(|plane| plane.samples)
        {
            Some(crate::Samples::U8(samples)) => samples,
            _ => Vec::new(),
        }
    }

    /// Команды страницы 64 × 600 и их строки: 3 600 строчных (пролёты, покрытия, отрезки
    /// шейдинга), 40 множеств на несколько строк и одно на всю высоту.
    fn commands() -> Vec<(Cmd, std::ops::Range<i32>)> {
        let ink = |v: u16| {
            Arc::new(Ink {
                values: vec![v],
                mask: vec![true],
            })
        };
        let rect =
            |y0: i32, y1: i32, x0: i32, x1: i32| Runs::from_rect(&PixelRect { x0, y0, x1, y1 });
        let mut cmds: Vec<(Cmd, std::ops::Range<i32>)> = Vec::new();
        cmds.push((
            Cmd::Put {
                runs: rect(0, 600, 0, 64),
                ink: ink(1000),
            },
            0..600,
        ));
        for y in 0..600i32 {
            let x = (y as usize * 7) % 50;
            cmds.push((
                Cmd::Span {
                    y,
                    x: (x, x + 9),
                    ink: ink(3000 + y as u16),
                    source: None,
                },
                y..y + 1,
            ));
            cmds.push((
                Cmd::Cover {
                    y,
                    x: x + 3,
                    a: 128,
                    ink: ink(60000),
                },
                y..y + 1,
            ));
            for k in 0..4i32 {
                let x0 = (k * 13 + y) % 60;
                let drawn: Arc<[bool]> = Arc::from([true]);
                let cmd = match k % 2 {
                    0 => Cmd::Solid {
                        y,
                        x: (x0, x0 + 4),
                        cv: Arc::from([(y as u16) * 97]),
                        drawn,
                        smooth: None,
                    },
                    _ => Cmd::Linear {
                        y,
                        x: (x0, x0 + 4),
                        l: (x0, 4),
                        c: Box::new([0, 1 << 30]),
                        drawn,
                        smooth: None,
                    },
                };
                cmds.push((cmd, y..y + 1));
            }
            if y % 15 == 0 {
                let y1 = (y + 1 + (y % 23)).min(600);
                cmds.push((
                    Cmd::Put {
                        runs: rect(y, y1, 5, 40),
                        ink: ink(20000),
                    },
                    y..y1,
                ));
            }
        }
        cmds
    }

    /// Команды [`commands`] на полосах `bands` при 4 потоках: применений «команда ×
    /// полоса», полос, задетых строками команд (счёт без раскладки), плоскость.
    fn banded(bands: &[std::ops::Range<u32>]) -> (u64, u64, Vec<u8>) {
        let cmds = commands();
        let expected = cmds
            .iter()
            .map(|(_, rows)| {
                let touched = |b: &&std::ops::Range<u32>| {
                    (b.start as i32) < rows.end && rows.start < b.end as i32
                };
                bands.iter().filter(touched).count() as u64
            })
            .sum();
        // Окна по ~500 команд: раскладка через много окон.
        let (_, applied, plane) = replayed(bands, 500, None);
        (applied, expected, plane)
    }

    /// Команды [`commands`] на полосах `bands` окнами по `window` команд, 4 потока;
    /// `cheap` — труба с полосой на всю страницу ([`Pipeline::with_single`]) и итог
    /// [`Pipeline::settle`]. Итог: полос после фазы Б, применений, плоскость.
    fn replayed(
        bands: &[std::ops::Range<u32>],
        window: usize,
        cheap: Option<bool>,
    ) -> (usize, u64, Vec<u8>) {
        let cmds = commands();
        let jobs = bands
            .iter()
            .map(|rows| Job::new(strip(rows.clone()), None))
            .collect();
        let pipe = Pipeline::new(jobs, 4, (u64::MAX, 0), u64::MAX);
        let pipe = Arc::new(match cheap {
            Some(_) => pipe.with_single(Job::new(strip(0..600), None)),
            None => pipe,
        });
        let (jobs, error) = std::thread::scope(|scope| {
            let close = Close(&pipe);
            for _ in 1..4 {
                scope.spawn(|| pipe.work());
            }
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for (cmd, _) in cmds {
                sink.push(cmd, 0);
                if sink.window.cmds.len() >= window {
                    sink.flush();
                }
            }
            sink.flush();
            if let Some(cheap) = cheap {
                pipe.settle(cheap);
            }
            drop(close);
            pipe.work();
            pipe.finish()
        });
        assert!(error.is_none());
        let count = jobs.len();
        let bands = jobs.into_iter().map(|job| job.into_parts().0).collect();
        (count, pipe.applied(), joined(bands))
    }

    /// Решение координатора (посадка 3, скорость фазы Б): работа фазы Б — команды и
    /// задетые полосы, а не команды × полосы. Страница [`commands`] на 300 полосах по 2
    /// строки (номер полосы — делением) и на 300 полосах по 1 и 3 строки (поиском):
    /// применений «команда × полоса» — столько, сколько полос задевают строки команд, а
    /// плоскость — как у одной полосы.
    #[test]
    fn band_work_is_linear_in_commands() {
        let mut whole = Job::new(strip(0..600), None);
        let cmds = commands();
        assert!(cmds.len() > 3600);
        for (cmd, _) in &cmds {
            whole.apply(cmd).expect("одна полоса");
        }
        let plane = joined(vec![whole.band]);
        let even: Vec<_> = (0..300).map(|i| i * 2..i * 2 + 2).collect();
        let odd: Vec<_> = (0..150)
            .flat_map(|i| [i * 4..i * 4 + 1, i * 4 + 1..i * 4 + 4])
            .collect();
        for bands in [even, odd] {
            let (applied, expected, banded) = banded(&bands);
            assert_eq!(
                applied,
                expected,
                "команд {}, полос {}: применений {applied}, задетых полос {expected}",
                cmds.len(),
                bands.len()
            );
            assert!(banded == plane, "плоскость полос ≠ одной полосы");
        }
    }

    /// Дешёвая страница (решение координатора, посадка 3, дешёвые страницы): короткий
    /// список (окон не больше [`HOLD_WINDOWS`]) дешёвой страницы — одной полосой на всю
    /// страницу, каждая команда, задевающая страницу, — один раз; не дешёвая или длинный
    /// список — полосами. Плоскость — как у одной полосы.
    #[test]
    fn cheap_page_is_one_band() {
        let cmds = commands();
        let mut whole = Job::new(strip(0..600), None);
        for (cmd, _) in &cmds {
            whole.apply(cmd).expect("одна полоса");
        }
        let plane = joined(vec![whole.band]);
        let on_page = cmds
            .iter()
            .filter(|(_, rows)| rows.start < 600 && rows.end > 0)
            .count() as u64;
        let bands: Vec<_> = (0..300).map(|i| i * 2..i * 2 + 2).collect();
        for (window, cheap, one) in [
            (usize::MAX, true, true),
            (usize::MAX, false, false),
            (cmds.len() / HOLD_WINDOWS + 1, true, true),
            (cmds.len() / (HOLD_WINDOWS + 1), true, false),
        ] {
            let (count, applied, banded) = replayed(&bands, window, Some(cheap));
            let case = format!("окна по {window} команд, дешёвая {cheap}");
            match one {
                true => {
                    assert_eq!(count, 1, "{case}: полос {count}");
                    assert_eq!(applied, on_page, "{case}: применений {applied}");
                }
                false => assert_eq!(count, bands.len(), "{case}: полос {count}"),
            }
            assert!(banded == plane, "{case}: плоскость ≠ одной полосы");
        }
    }

    /// Ревью безопасности посадки 3: паника полосы в потоке закраски или в потоке А (при
    /// полном бюджете окон он закрашивает сам) — ошибка прохода, а не зависание, при 1 и
    /// 4 потоках.
    #[test]
    fn band_panic_is_error_not_hang() {
        for threads in [1, 4] {
            for bad in [0, 7, 19] {
                let error = within(120, move || pass(threads, bad).map(|e| format!("{e:?}")));
                assert!(
                    error.as_deref().is_some_and(|e| e.contains("panic")),
                    "потоков {threads}, окно {bad}: {error:?}"
                );
            }
            assert!(within(120, move || pass(threads, usize::MAX).is_none()));
        }
    }
}
