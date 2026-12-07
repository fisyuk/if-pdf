//! Прогон по списку (бриф, Р9, Р11): входы, эталоны, сторона, сравнение — по страницам
//! и разрешениям, параллельно (`--jobs`), с результатами по порядку входа.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::arbiter::{self, Decision, FLATTER};
use crate::cache::Fetched;
use crate::classes::{UnitResults, Verdict};
use crate::fonts::CidFont;
use crate::inputs::{Resolved, Row, Store};
use crate::progress::Progress;
use crate::report::{self, Window};
use crate::side::{Refusal, RefusalKind, Side};
use crate::smooth::{Smooth, compare_smooth};
use crate::{
    Bits, Cache, Device, Error, Frame, Input, Recipe, RefError, Thresholds, hex, plane_hash,
};

mod stream;

pub use stream::{BAND, SPOOL_MAX, Stream};

/// Итог страницы при одном разрешении.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// `ref`: эталон есть.
    Built {
        size: (u32, u32),
        bits: Bits,
        planes: Vec<(Vec<u8>, [u8; 32])>,
    },
    /// `run`: сравнено.
    Compared(UnitResults),
    /// «Нет эталона» с кодом.
    NoReference(&'static str),
    /// Эталон «gs полосами» (код `gs.bands`): кадр больше порога
    /// [`crate::recipe::BANDED_BYTES`], страница не сверяется — отдельный итог, не «нет
    /// эталона» (короткое повторное ревью S1-18, Н5).
    Banded,
    /// Сторона отказала.
    Refused(Refusal),
}

/// Время частей одного сравнения и пики RSS (бриф S1-36, Р8 (в)): только в `report.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    /// Эталон: gs или кеш.
    pub reference: Duration,
    pub side: Duration,
    pub compare: Duration,
    /// Наибольший RSS gs за задачу, байт (0 — эталоны из кеша).
    pub gs_rss: u64,
    /// Наибольший RSS процесса стенда за рендер стороны, байт (опрос `ps`; 0 — нет).
    pub side_rss: u64,
}

/// Сверка с gs на 600 dpi и выше (бриф S1-36, Р8): кадр эталона итога и решение
/// арбитра. Только у задач с кадром `single`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameNote {
    /// Эталон итога: [`Frame::Single`] или [`Frame::Bands`].
    pub reference: Frame,
    /// Оценка пика однопроходного gs больше бюджета: эталон — полосы.
    pub over_budget: bool,
    /// Что выбрало эталон итога: решение арбитра (полосы по признаку или пометка кеша
    /// «неполон»), отказ однопроходного gs, «полос нет» ([`Decision`]); `None` — эталон
    /// без арбитра (однопроходный без признака или за бюджетом gs).
    pub arbiter: Option<Decision>,
    /// Однопроходный неполон (`gs.single_incomplete`): по арбитру, по пометке кеша или по
    /// отказу однопроходного gs.
    pub single_incomplete: bool,
    /// Сторона против полос при «разборе» (ревью диффа посадки 1, вопрос 3): только в
    /// `report.md`; `None` — не сравнивалось.
    pub side_bands: Option<Verdict>,
    /// Эталон по пластинам (ревью диффа посадки 1, вопрос 2; решение координатора 6):
    /// пластин эталона-полос, взятых у однопроходного (целые — только «сдвиг края» против
    /// полос); 0 — эталон целиком полосы или однопроходный.
    pub plates_single: u32,
}

impl FrameNote {
    fn new() -> Self {
        Self {
            reference: Frame::Single,
            over_budget: false,
            arbiter: None,
            single_incomplete: false,
            side_bands: None,
            plates_single: 0,
        }
    }

    /// Решение после однопроходного (Р8 (б), (г); ревью диффа посадки 1, Ж3 и вопрос 1):
    /// «неполон» арбитра или пометки кеша и отказ однопроходного gs — эталон итога полосы,
    /// счёт `gs.single_incomplete`; прочие решения — однопроходный.
    fn settle(mut self, decision: Decision) -> Self {
        self.arbiter = Some(decision);
        if decision.loses_single() {
            self.single_incomplete = true;
            self.reference = Frame::Bands;
        }
        self
    }

    /// Итог с учётом эталона: «разбор» при разнице однопроходного с полосами без признака
    /// потери; «сверено с полосами gs» вместо «совпал» и «совпал с допуском», когда
    /// эталон — полосы (Р8 (г)); иначе итог сравнения.
    pub fn verdict(&self, verdict: Verdict) -> Verdict {
        if self.arbiter == Some(Decision::Unexplained) {
            return Verdict::Review;
        }
        match (self.reference, verdict) {
            (Frame::Bands, Verdict::Match | Verdict::Tolerance) => Verdict::Bands,
            _ => verdict,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DpiResult {
    pub dpi: u32,
    pub key: String,
    pub outcome: Outcome,
    /// Флаг жалобы gs; `None` — gs не дал ответа о файле (`input.changed`).
    pub complaint: Option<bool>,
    /// Окна вырезок настоящих областей.
    pub windows: Vec<Window>,
    pub times: Times,
    /// Объектов, нарисованных стороной по стандарту там, где gs иначе, у видов с правилом
    /// режима gs ([`Side::render_standard`], [`crate::side::ByStandard::count`]); 0 — нет
    /// или сторона их не считает.
    pub by_standard: u64,
    /// Итог сравнения рендера стороны в режиме gs с эталоном ([`Side::render_gs_mode`]):
    /// только у сравненного разрешения со счётом `by_standard`, не равного эталону
    /// побайтно; `None` — не сверялось или режима нет.
    pub gs_mode: Option<Verdict>,
    /// Виды, открывшие ворота сверки в режиме gs ([`crate::side::ByStandard::kinds`], бриф
    /// S1-39, Р6); в отчёте — только у итога «по стандарту», рядом с `standard_side` (итог
    /// режима стандарта и сумма отличий по единицам — пластины и композит, как в
    /// `report.md`). Пусто — ворот нет или сторона видов не даёт.
    pub gate: Vec<String>,
    /// Итог сравнения с эталоном-двойником ([`Side::gs_media`], `research/25` §24): только
    /// у сравненного разрешения, не равного эталону, у страницы, которую gs подгоняет под
    /// формат; `None` — не сверялось или двойника нет.
    pub twin: Option<Verdict>,
    /// Двойник — с подстановкой CID-шрифта стороны (бриф S1-41, Р8; вместе с подгонкой
    /// формата, если она есть): его «совпал» — итог «по решению», а не «по стандарту».
    pub twin_cid: bool,
    /// Двойник — с символьными шрифтами стороны в карте (бриф S1-74, П2, Р2; вместе с
    /// прочими изменениями двойника): его «совпал» — итог «по решению», как у `twin_cid`.
    pub twin_symbol: bool,
    /// Почему двойник не принят (код «нет эталона» gs двойника: `gs.cidfont` — лог не тот,
    /// `gs.exit`, …; `gs.bands` — двойник gs полосами): итог прежний, причина — в отчёт.
    /// `None` — двойник принят или не строился.
    pub twin_refusal: Option<&'static str>,
    /// Заметок стороны о подстановке невстроенного простого шрифта вне карты
    /// ([`crate::side::ByStandard::substituted`], бриф S1-41, Р6): строка отчёта «текст
    /// подстановкой»; итог не меняет.
    pub substituted: u64,
    /// Невстроенные CID-шрифты, подставленные стороной ([`crate::side::ByStandard::cid_fonts`],
    /// бриф S1-41, Р8): в отчёт у итога «по решению». Пусто — подстановки не было.
    pub cid_fonts: Vec<String>,
    /// Символьные шрифты, которыми сторона подставила невстроенные `Symbol` и `ZapfDingbats`
    /// ([`crate::side::ByStandard::symbol_fonts`], бриф S1-74, П2, Р2): имена карты, в отчёт
    /// у итога «по решению». Пусто — подстановки не было.
    pub symbol_fonts: Vec<String>,
    /// Кадр эталона и арбитр (бриф S1-36, Р8); `None` — прежний рецепт.
    pub frame: Option<FrameNote>,
}

impl DpiResult {
    /// Итог; у `ref` с эталоном — `None`.
    pub fn verdict(&self) -> Option<Verdict> {
        match &self.outcome {
            Outcome::Built { .. } => None,
            Outcome::Compared(results) => {
                let verdict = standard(results, self.by_standard, self.gs_mode);
                let verdict = self.frame.map_or(verdict, |note| note.verdict(verdict));
                // Подгонка gs под формат (§24): сторона рисует по стандарту, сверка — с
                // двойником; равен — «по стандарту», иначе — его итог. Двойник с
                // подстановкой CID (бриф S1-41, Р8) или символьными шрифтами стороны в карте
                // (бриф S1-74, П2, Р1) равен — «по решению».
                Some(match (verdict, self.twin) {
                    (Verdict::Match, _) | (_, None) => verdict,
                    (_, Some(Verdict::Match)) if self.twin_cid || self.twin_symbol => {
                        Verdict::Decision
                    }
                    (_, Some(Verdict::Match)) => Verdict::Standard,
                    (_, Some(twin)) => twin,
                })
            }
            Outcome::NoReference(_) => Some(Verdict::NoReference),
            Outcome::Banded => Some(Verdict::Banded),
            Outcome::Refused(refusal) => Some(match refusal.kind {
                RefusalKind::NotReady => Verdict::NotReady,
                RefusalKind::Failed => Verdict::SideRefusal,
            }),
        }
    }
}

/// Итог сравнения с учётом счёта «по стандарту»: страница, не равная эталону побайтно
/// («расхождение» или «совпал с допуском»), у которой сторона нарисовала по стандарту там,
/// где gs иначе, — «по стандарту», только если рендер в режиме gs побайтно равен эталону
/// (ревью диффа шагов 4–5 S1-24, п. 2: иначе разница не только в правилах стандарта);
/// иначе — итог сравнения режима gs. Без режима или при отказе рендера в режиме gs — итог
/// прежний (повторное ревью, п. 3): отказ виден только в `gs_mode` отчёта. Размер, состав
/// пластин и отказ сравнения счётом не объясняются: там итог прежний.
fn standard(results: &UnitResults, by_standard: u64, gs_mode: Option<Verdict>) -> Verdict {
    let verdict = results.verdict();
    let explained =
        by_standard > 0 && results.refusal.is_none() && results.size_equal && results.plates_equal;
    match (verdict, gs_mode) {
        (Verdict::Divergence | Verdict::Tolerance, Some(gs)) if explained => match gs {
            Verdict::Match => Verdict::Standard,
            Verdict::NotReady | Verdict::SideRefusal => verdict,
            other => other,
        },
        (other, _) => other,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageResult {
    /// Строка списка, с 1.
    pub line: usize,
    /// Имя в отчёте: метка, иначе путь из списка.
    pub name: String,
    /// Короткое имя для файлов отчёта: метка, иначе 12 знаков sha256 (`Input::name`).
    pub short: String,
    pub sha256: Option<[u8; 32]>,
    pub page: u32,
    pub tags: Vec<String>,
    pub dpis: Vec<DpiResult>,
}

impl PageResult {
    /// Сторона рисовала невстроенный простой шрифт вне карты подстановкой хотя бы при
    /// одном разрешении (бриф S1-41, Р6): строка отчёта «текст подстановкой».
    pub fn substituted(&self) -> bool {
        self.dpis.iter().any(|d| d.substituted > 0)
    }

    /// Худший итог по разрешениям.
    pub fn verdict(&self) -> Option<Verdict> {
        Verdict::worst(self.dpis.iter().filter_map(DpiResult::verdict))
    }

    /// «Совпал с допуском» при прогоне только на 72 dpi: неверная цифра мелкого
    /// текста при 72 dpi проходит сдвигами (З7).
    pub fn only_72(&self) -> bool {
        self.verdict() == Some(Verdict::Tolerance) && self.dpis.iter().all(|d| d.dpi <= 72)
    }
}

/// Что прогнать.
pub struct Plan<'a> {
    pub cache: &'a Cache,
    pub store: &'a Store,
    pub rows: &'a [Row],
    /// По рецепту на разрешение.
    pub recipes: &'a [Recipe],
    /// `None` — только эталоны (`ref`).
    pub side: Option<&'a dyn Side>,
    pub thresholds: &'a Thresholds,
    pub jobs: usize,
    /// Построчные итоги с продолжением после обрыва (бриф S1-36, Р8 (в)).
    pub progress: Option<&'a Progress>,
}

struct Task<'a> {
    page: usize,
    dpi: usize,
    input: &'a Input,
    number: u32,
}

/// Прогнать план. Ошибка кеша или запуска в любой задаче — ошибка всего прогона.
pub fn execute(plan: &Plan<'_>) -> Result<Vec<PageResult>, Error> {
    execute_with(plan, &Stream::default())
}

/// Run the plan with the settings of the stand by bands (S1-75-P4b, E1, E6, E7).
pub fn execute_with(plan: &Plan<'_>, stream: &Stream) -> Result<Vec<PageResult>, Error> {
    let mut resolved = Vec::with_capacity(plan.rows.len());
    for row in plan.rows {
        resolved.push(plan.store.resolve(row)?);
    }
    let mut pages = Vec::new();
    let mut tasks = Vec::new();
    for (row, resolution) in plan.rows.iter().zip(&resolved) {
        for &number in &row.pages {
            let index = pages.len();
            let mut dpis = Vec::new();
            match resolution {
                Resolved::Ready(input) => {
                    for dpi in 0..plan.recipes.len() {
                        tasks.push(Task {
                            page: index,
                            dpi,
                            input,
                            number,
                        });
                    }
                }
                Resolved::Changed { .. } => {
                    for recipe in plan.recipes {
                        dpis.push(DpiResult {
                            dpi: recipe.dpi,
                            key: recipe.key(),
                            outcome: Outcome::NoReference("input.changed"),
                            complaint: None,
                            windows: Vec::new(),
                            times: Times::default(),
                            by_standard: 0,
                            gs_mode: None,
                            gate: Vec::new(),
                            twin: None,
                            twin_cid: false,
                            twin_refusal: None,
                            substituted: 0,
                            cid_fonts: Vec::new(),
                            symbol_fonts: Vec::new(),
                            twin_symbol: false,
                            frame: None,
                        });
                    }
                }
            }
            pages.push(PageResult {
                line: row.line,
                name: row.name(),
                short: match resolution {
                    Resolved::Ready(input) => input.name(),
                    Resolved::Changed { actual } => row
                        .label
                        .clone()
                        .unwrap_or_else(|| hex(actual).chars().take(12).collect()),
                },
                sha256: match resolution {
                    Resolved::Ready(input) => Some(input.sha256),
                    Resolved::Changed { .. } => row.sha256,
                },
                page: number,
                tags: row.tags.clone(),
                dpis,
            });
        }
    }
    let slots: Mutex<Vec<Option<Result<DpiResult, Error>>>> = Mutex::new(
        tasks
            .iter()
            .map(|task| {
                let page = pages.get(task.page)?;
                let recipe = plan.recipes.get(task.dpi)?;
                plan.progress?
                    .done(page.line, page.page, recipe.dpi, &task.input.sha256)
                    .map(Ok)
            })
            .collect(),
    );
    // Большие страницы (кадр gs больше порога) — по одной, без соседей (Р8 (ж)).
    let big = std::sync::RwLock::new(());
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..plan.jobs.max(1).min(tasks.len().max(1)) {
            scope.spawn(|| {
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(task) = tasks.get(k) else { break };
                    let Some(recipe) = plan.recipes.get(task.dpi) else {
                        break;
                    };
                    let done = slots
                        .lock()
                        .ok()
                        .and_then(|s| s.get(k).map(Option::is_some))
                        .unwrap_or(false);
                    if done {
                        continue;
                    }
                    let size = plan
                        .side
                        .and_then(|side| side.page_pixels(task.input, task.number, recipe));
                    // Без размера (`ref`, сторона без геометрии) кадр `single` — тоже по
                    // одной: пик однопроходного gs не оценить (ревью диффа посадки 1, Ж4).
                    let large = match size {
                        Some((w, h)) => recipe.device.banded(w, h),
                        None => Frame::choose(recipe.device, recipe.dpi, None) != Frame::Recipe,
                    };
                    // The spool limit per process, split among the tasks running at once (E7).
                    let at_once = if large { 1 } else { plan.jobs.max(1) as u64 };
                    let spool = stream.spool_max / at_once;
                    let result = {
                        let _guard = match large {
                            true => Lock::Write(big.write()),
                            false => Lock::Read(big.read()),
                        };
                        job(plan, (stream, spool), task.input, task.number, recipe, size)
                    };
                    if result.is_err() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    if let (Ok(done), Some(progress), Some(page)) =
                        (&result, plan.progress, pages.get(task.page))
                        && let Err(error) =
                            progress.record(page.line, page.page, &task.input.sha256, done)
                    {
                        stop.store(true, Ordering::Relaxed);
                        if let Ok(mut slots) = slots.lock()
                            && let Some(slot) = slots.get_mut(k)
                        {
                            *slot = Some(Err(error));
                        }
                        continue;
                    }
                    if let Ok(mut slots) = slots.lock()
                        && let Some(slot) = slots.get_mut(k)
                    {
                        *slot = Some(result);
                    }
                }
            });
        }
    });
    let slots = slots
        .into_inner()
        .map_err(|_| Error::new("run", "поток прогона упал"))?;
    let mut done: Vec<Vec<Option<DpiResult>>> = pages
        .iter()
        .map(|p| {
            if p.dpis.is_empty() {
                vec![None; plan.recipes.len()]
            } else {
                Vec::new()
            }
        })
        .collect();
    for (task, slot) in tasks.iter().zip(slots) {
        match slot {
            Some(Ok(result)) => {
                if let Some(cell) = done.get_mut(task.page).and_then(|p| p.get_mut(task.dpi)) {
                    *cell = Some(result);
                }
            }
            Some(Err(error)) => return Err(error),
            None => return Err(Error::new("run", "прогон остановлен")),
        }
    }
    for (page, results) in pages.iter_mut().zip(done) {
        if page.dpis.is_empty() {
            page.dpis = results.into_iter().flatten().collect();
        }
    }
    Ok(pages)
}

/// Замок больших страниц: большая — одна, прочие — вместе.
#[allow(dead_code)]
enum Lock<'a> {
    Read(std::sync::LockResult<std::sync::RwLockReadGuard<'a, ()>>),
    Write(std::sync::LockResult<std::sync::RwLockWriteGuard<'a, ()>>),
}

/// Задача «страница × разрешение»: кадр эталона — до gs (Р8 (а)); `size` — размер растра
/// по геометрии стороны, если она его знает.
fn job(
    plan: &Plan<'_>,
    stream: (&Stream, u64),
    input: &Input,
    page: u32,
    recipe: &Recipe,
    size: Option<(u32, u32)>,
) -> Result<DpiResult, Error> {
    match Frame::choose(recipe.device, recipe.dpi, size) {
        Frame::Recipe => job_recipe(plan, input, page, recipe),
        Frame::Single | Frame::Bands => job_single(plan, stream, input, page, recipe, size),
    }
}

/// Прежний рецепт (`-dMaxBitmap=2·10⁹`, начальный кадр Letter): ключи, кеш и итог прежние.
fn job_recipe(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    recipe: &Recipe,
) -> Result<DpiResult, Error> {
    let mut result = DpiResult {
        dpi: recipe.dpi,
        key: recipe.key(),
        outcome: Outcome::NoReference("gs.error"),
        complaint: None,
        windows: Vec::new(),
        times: Times::default(),
        by_standard: 0,
        gs_mode: None,
        gate: Vec::new(),
        twin: None,
        twin_cid: false,
        twin_refusal: None,
        substituted: 0,
        cid_fonts: Vec::new(),
        symbol_fonts: Vec::new(),
        twin_symbol: false,
        frame: None,
    };
    let started = Instant::now();
    // Композит эталона нужен только для сравнения: `ref` его не читает (Р14).
    let reference = match plan.side {
        Some(_) => crate::reference_full(plan.cache, input, page, recipe),
        None => crate::reference(plan.cache, input, page, recipe),
    };
    result.times.reference = started.elapsed();
    let (reference, complaint) = match reference {
        Ok(found) => found,
        Err(RefError::NoReference { code, complaint }) => {
            result.outcome = Outcome::NoReference(code);
            result.complaint = Some(complaint);
            return Ok(result);
        }
        Err(RefError::Cache(error)) => return Err(error),
    };
    result.complaint = Some(complaint);
    // Кадр страницы больше `-dMaxBitmap`: gs рисовал полосами — эталон не однопроходный,
    // страница не сверяется и ошибкой движка не считается (Н5).
    if recipe.device.banded(reference.width, reference.height) {
        result.outcome = Outcome::Banded;
        return Ok(result);
    }
    let Some(side) = plan.side else {
        result.outcome = built(&reference);
        return Ok(result);
    };
    let started = Instant::now();
    // Маска «плавного цвета» — если сторона её даёт (Р12 S1-19); счёт «по стандарту» и
    // его виды — если сторона их ведёт (S1-24; S1-39, Р6).
    let (rendered, side_rss) = sampled(|| side.render_standard(input, page, recipe));
    result.times.side = started.elapsed();
    result.times.side_rss = side_rss;
    let (rendered, smooth, gate) = match rendered {
        Ok(found) => found,
        Err(refusal) => {
            result.outcome = Outcome::Refused(refusal);
            return Ok(result);
        }
    };
    result.by_standard = gate.count;
    result.substituted = gate.substituted;
    result.cid_fonts = gate.cid_fonts;
    result.symbol_fonts = gate
        .symbol_fonts
        .iter()
        .map(|f| f.name().to_string())
        .collect();
    result.gate = gate.kinds;
    let ours = Ours {
        rendered: &rendered,
        smooth: smooth.as_ref(),
        by_standard: result.by_standard,
        cid_font: gate.cid_font,
        symbol_fonts: gate.symbol_fonts,
    };
    let started = Instant::now();
    let compared = compare_page(
        &rendered,
        &reference,
        smooth.as_ref(),
        recipe,
        plan.thresholds,
    );
    result.times.compare = started.elapsed();
    let at = Page {
        plan,
        side,
        input,
        page,
        recipe,
    };
    finish(&at, &ours, reference, compared, Source::Recipe, &mut result)?;
    Ok(result)
}

/// Итог `ref`: размер, разрядность и хеши плоскостей эталона.
fn built(reference: &crate::Rendered) -> Outcome {
    Outcome::Built {
        size: (reference.width, reference.height),
        bits: reference.bits,
        planes: reference
            .planes()
            .map(|p| {
                let hash = plane_hash(reference.width, reference.height, reference.bits, p);
                (p.name.clone(), hash)
            })
            .collect(),
    }
}

/// Наибольший RSS процесса стенда за время `work` (опрос `ps` раз в 250 мс, бриф S1-36,
/// Р8 (в)): у стороны в процессе — её рендер вместе со всем, что держит стенд.
fn sampled<T>(work: impl FnOnce() -> T) -> (T, u64) {
    let stop = AtomicBool::new(false);
    let peak = std::sync::atomic::AtomicU64::new(0);
    let out = std::thread::scope(|scope| {
        scope.spawn(|| {
            let pid = std::process::id();
            while !stop.load(Ordering::Relaxed) {
                if let Some(rss) = crate::gs::rss(pid) {
                    peak.fetch_max(rss, Ordering::Relaxed);
                }
                for _ in 0..25 {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        let out = work();
        stop.store(true, Ordering::Relaxed);
        out
    });
    (out, peak.load(Ordering::Relaxed))
}

/// Эталон или итог «нет эталона».
enum Got {
    Ref(Fetched),
    No(&'static str, bool),
}

/// Эталон рецепта; `composite` — с композитом `tiffsep` (нужен только сравнению, Р14).
fn get(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    composite: bool,
) -> Result<Got, Error> {
    match crate::cache::fetch(plan.cache, input, page, recipe, composite) {
        Ok(found) => Ok(Got::Ref(found)),
        Err(RefError::NoReference { code, complaint }) => Ok(Got::No(code, complaint)),
        Err(RefError::Cache(error)) => Err(error),
    }
}

/// Эталон итога высокого разрешения (Р8 (б)).
struct Judged {
    reference: crate::Rendered,
    /// Сравнение стороны с ним; `None` — у `ref`.
    compared: Option<UnitResults>,
    note: FrameNote,
    complaint: bool,
    peak: u64,
}

/// Признак, по которому арбитр запускает полосы: недостающий или лишний файл, «настоящие»
/// области или пометка «краска» у стороны против однопроходного (Р8 (б)).
fn suspicious(compared: &UnitResults) -> bool {
    !compared.plates_equal || compared.units.iter().any(|u| u.real > 0 || u.marks.ink)
}

/// «Ленивый арбитр» (Р8 (б)): однопроходный эталон `single` (кадр [`Frame::Single`]) против
/// рендера стороны; полосы — за бюджетом gs, по пометке кеша «неполон», при отказе
/// однопроходного gs (`gs.error`, `gs.memory`; ревью диффа посадки 1, вопрос 1) или по
/// признаку. Эталон итога — переносом, без копии; однопроходный отпускается до чтения
/// полос с композитом, полосы для арбитра — без композита (ревью диффа посадки 1, С1).
/// `Err((код, жалоба))` — нет эталона.
fn judge(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    single: &Recipe,
    size: Option<(u32, u32)>,
    ours: Option<&Ours<'_>>,
) -> Result<Result<Judged, (&'static str, bool)>, Error> {
    let bands = single.with_frame(Frame::Bands);
    let mut note = FrameNote::new();
    let mut peak = 0;
    note.over_budget = size.is_some_and(|(w, h)| single.gs_peak(w, h) > plan.cache.gs_memory());
    let first = match note.over_budget {
        true => None,
        false => match get(plan, input, page, single, ours.is_some())? {
            // Пометка кеша — сохранённое решение арбитра (ревью диффа посадки 1, Ж1); без
            // стороны эталон — полосы целиком, со стороной — по пластинам (ниже).
            Got::Ref(found) if found.incomplete && ours.is_none() => {
                note = note.settle(Decision::Incomplete);
                None
            }
            Got::Ref(found) => {
                peak = found.peak;
                Some(found)
            }
            Got::No(code, complaint) => match Decision::after_single(code) {
                Some(decision) => {
                    plan.cache
                        .mark_failed(input, page, single, code, complaint)?;
                    note = note.settle(decision);
                    None
                }
                None => return Ok(Err((code, complaint))),
            },
        },
    };
    let Some(found) = first else {
        return with_bands(plan, input, page, &bands, note, peak, ours, Vec::new());
    };
    let Some(ours) = ours else {
        return Ok(Ok(Judged {
            reference: found.rendered,
            compared: None,
            note,
            complaint: found.complaint,
            peak,
        }));
    };
    let compare = |reference: &crate::Rendered| {
        compare_page(
            ours.rendered,
            reference,
            ours.smooth,
            single,
            plan.thresholds,
        )
    };
    let keep = |found: Fetched, compared: UnitResults, note: FrameNote, peak: u64| Judged {
        reference: found.rendered,
        compared: Some(compared),
        note,
        complaint: found.complaint,
        peak,
    };
    // Однопроходный с пометкой «неполон» — сразу к полосам: решение уже принято (Ж1).
    let marked = found.incomplete;
    let compared = match marked {
        true => None,
        false => {
            let compared = compare(&found.rendered);
            if !suspicious(&compared) {
                return Ok(Ok(keep(found, compared, note, peak)));
            }
            Some(compared)
        }
    };
    let other = match get(plan, input, page, &bands, plan.cache.no_cache())? {
        Got::Ref(other) => other,
        Got::No(code, complaint) => match compared {
            // Полос нет — итог по однопроходному, с отметкой (ревью диффа посадки 1, Ж8).
            Some(compared) => {
                let note = note.settle(Decision::NoBands);
                return Ok(Ok(keep(found, compared, note, peak)));
            }
            // Однопроходный помечен «неполон», полос нет — нет эталона.
            None => return Ok(Err((code, complaint))),
        },
    };
    peak = peak.max(other.peak);
    let arbitration = arbiter::check(&found.rendered, &other.rendered);
    let decision = match marked {
        true => Decision::Incomplete,
        false => arbitration.decision(FLATTER),
    };
    note = note.settle(decision);
    if decision == Decision::Unexplained {
        // Сторона против полос — в `report.md` (ревью диффа посадки 1, вопрос 3).
        note.side_bands = Some(compare(&other.rendered).verdict());
    }
    if note.reference == Frame::Single
        && let Some(compared) = compared
    {
        return Ok(Ok(keep(found, compared, note, peak)));
    }
    if !marked {
        plan.cache.mark_incomplete(input, page, single)?;
    }
    // Эталон по пластинам (вопрос 2, решение координатора 6): целые пластины
    // однопроходного — его, прочие и композит — полос.
    let kept = arbiter::intact(found.rendered, &other.rendered, &arbitration);
    // Полосы с композитом: без кеша они уже такие, иначе — перечитать запись.
    if other.rendered.composite.is_some() || single.device != Device::Tiffsep {
        let mut reference = other.rendered;
        note.plates_single = arbiter::mix(&mut reference, kept);
        return Ok(Ok(Judged {
            compared: Some(compare(&reference)),
            reference,
            note,
            complaint: other.complaint,
            peak,
        }));
    }
    drop(other);
    with_bands(plan, input, page, &bands, note, peak, Some(ours), kept)
}

/// Эталон итога — полосы `bands` (Р8 (б), (г)); пластины `kept` однопроходного — вместо
/// пластин полос с теми же именами (эталон по пластинам, вопрос 2).
#[allow(clippy::too_many_arguments)]
fn with_bands(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    bands: &Recipe,
    mut note: FrameNote,
    peak: u64,
    ours: Option<&Ours<'_>>,
    kept: Vec<crate::Plane>,
) -> Result<Result<Judged, (&'static str, bool)>, Error> {
    note.reference = Frame::Bands;
    match get(plan, input, page, bands, ours.is_some())? {
        Got::No(code, complaint) => Ok(Err((code, complaint))),
        Got::Ref(mut found) => Ok(Ok(Judged {
            note: FrameNote {
                plates_single: arbiter::mix(&mut found.rendered, kept),
                ..note
            },
            compared: ours.map(|ours| {
                compare_page(
                    ours.rendered,
                    &found.rendered,
                    ours.smooth,
                    bands,
                    plan.thresholds,
                )
            }),
            reference: found.rendered,
            complaint: found.complaint,
            peak: peak.max(found.peak),
        })),
    }
}

/// Оценка памяти процесса стенда на задачу кадра `single` после рендера стороны, байт
/// (ревью диффа посадки 1, С2): растр стороны (плоскости, композит, маска) и ещё один
/// при счёте «по стандарту» (рендер в режиме gs); эталон — плоскости по числу и разрядности
/// стороны и композит `tiffsep` (4 Б/пкс); полосы арбитра без композита, если
/// однопроходный в бюджете gs; запас сравнения — 4 Б/пкс (классы, края, обход).
///
/// `held` — RSS процесса после рендера стороны (0 — не замерен): вместо растра стороны,
/// если больше. Распределитель macOS держит освобождённые большие блоки в RSS (кеш
/// больших блоков: `b2-03` при 600 dpi — 11,8 ГБ после освобождения растра стороны,
/// `measurements.md`), а сторож машины считает RSS; с `MallocLargeCache=0` RSS ≈ живая
/// память.
fn stand_bytes(single: &Recipe, ours: &Ours<'_>, gs_memory: u64, held: u64) -> u64 {
    let r = ours.rendered;
    let area = r.area();
    let depth = u64::from(r.bits.depth() / 8);
    let planes = (r.planes().count() as u64)
        .saturating_mul(area)
        .saturating_mul(depth);
    let composite = |c: Option<&crate::Composite>| c.map_or(0, |c| c.cmyk.len() as u64);
    let side = planes
        .saturating_add(composite(r.composite.as_ref()))
        .saturating_add(ours.smooth.map_or(0, |_| area));
    let gs_mode = if ours.by_standard > 0 { side } else { 0 };
    let side = side.max(held);
    let reference = planes.saturating_add(match single.device {
        Device::Tiffsep => area.saturating_mul(4),
        Device::Psdcmyk16 | Device::Png16m => 0,
    });
    let arbiter = match single.gs_peak(r.width, r.height) > gs_memory {
        true => 0,
        false => planes,
    };
    side.saturating_add(gs_mode)
        .saturating_add(reference)
        .saturating_add(arbiter)
        .saturating_add(area.saturating_mul(4))
}

/// Ключ эталона итога: полосы — их ключ (ревью диффа посадки 1, мелочи).
fn reference_key(single: &Recipe, note: FrameNote) -> String {
    single.with_frame(note.reference).key()
}

/// Кадр `single` (600 dpi и выше или большой кадр): эталон — по арбитру (Р8 (б)), двойник —
/// под арбитром (Р8 (а)).
fn job_single(
    plan: &Plan<'_>,
    (stream, spool): (&Stream, u64),
    input: &Input,
    page: u32,
    recipe: &Recipe,
    size: Option<(u32, u32)>,
) -> Result<DpiResult, Error> {
    let single = recipe.with_frame(Frame::Single);
    let mut result = DpiResult {
        dpi: recipe.dpi,
        key: single.key(),
        outcome: Outcome::NoReference("gs.error"),
        complaint: None,
        windows: Vec::new(),
        times: Times::default(),
        by_standard: 0,
        gs_mode: None,
        gate: Vec::new(),
        twin: None,
        twin_cid: false,
        twin_refusal: None,
        substituted: 0,
        cid_fonts: Vec::new(),
        symbol_fonts: Vec::new(),
        twin_symbol: false,
        frame: None,
    };
    // The stand by bands (S1-75-P4b, E1).
    if stream::serves(stream, plan.side, recipe) {
        return stream::job(plan, stream, spool, input, page, recipe, size, result);
    }
    let Some(side) = plan.side else {
        let started = Instant::now();
        let judged = judge(plan, input, page, &single, size, None)?;
        result.times.reference = started.elapsed();
        let judged = match judged {
            Ok(judged) => judged,
            Err((code, complaint)) => {
                result.outcome = Outcome::NoReference(code);
                result.complaint = Some(complaint);
                return Ok(result);
            }
        };
        result.key = reference_key(&single, judged.note);
        result.complaint = Some(judged.complaint);
        result.times.gs_rss = judged.peak;
        result.frame = Some(judged.note);
        result.outcome = built(&judged.reference);
        return Ok(result);
    };
    // Сторона — до эталона: арбитру нужно её сравнение с однопроходным.
    let started = Instant::now();
    let (rendered, side_rss) = sampled(|| side.render_standard(input, page, recipe));
    result.times.side = started.elapsed();
    result.times.side_rss = side_rss;
    let (rendered, smooth, gate) = match rendered {
        Ok(found) => found,
        Err(refusal) => {
            result.outcome = Outcome::Refused(refusal);
            return Ok(result);
        }
    };
    result.by_standard = gate.count;
    result.substituted = gate.substituted;
    result.cid_fonts = gate.cid_fonts;
    result.symbol_fonts = gate
        .symbol_fonts
        .iter()
        .map(|f| f.name().to_string())
        .collect();
    result.gate = gate.kinds;
    let ours = Ours {
        rendered: &rendered,
        smooth: smooth.as_ref(),
        by_standard: result.by_standard,
        cid_font: gate.cid_font,
        symbol_fonts: gate.symbol_fonts,
    };
    // Бюджет процесса стенда — до gs (С2), с памятью, которую процесс уже держит.
    let held = crate::gs::rss(std::process::id()).unwrap_or(0);
    if stand_bytes(&single, &ours, plan.cache.gs_memory(), held) > plan.cache.stand_memory() {
        result.outcome = Outcome::NoReference("stand.limit");
        return Ok(result);
    }
    let started = Instant::now();
    let judged = judge(plan, input, page, &single, size, Some(&ours))?;
    result.times.reference = started.elapsed();
    let judged = match judged {
        Ok(judged) => judged,
        Err((code, complaint)) => {
            result.outcome = Outcome::NoReference(code);
            result.complaint = Some(complaint);
            return Ok(result);
        }
    };
    result.key = reference_key(&single, judged.note);
    result.complaint = Some(judged.complaint);
    result.times.gs_rss = judged.peak;
    result.frame = Some(judged.note);
    let Some(compared) = judged.compared else {
        return Ok(result);
    };
    let at = Page {
        plan,
        side,
        input,
        page,
        recipe,
    };
    finish(
        &at,
        &ours,
        judged.reference,
        compared,
        Source::Single(size),
        &mut result,
    )?;
    Ok(result)
}

/// Сравнение страницы: при рецепте со сглаживанием (`aa 4`) — класс «край сглаживания»
/// ([`crate::aa::compare_aa_units`], бриф S1-21, Р13; ревью диффа части 3, М1), иначе —
/// классы пластин с маской «плавного цвета».
fn compare_page(
    rendered: &crate::Rendered,
    reference: &crate::Rendered,
    smooth: Option<&Smooth>,
    recipe: &Recipe,
    thresholds: &Thresholds,
) -> UnitResults {
    if recipe.aa == 4 {
        crate::aa::compare_aa_units(rendered, reference, &crate::AaThresholds::default())
    } else {
        compare_smooth(rendered, reference, smooth, thresholds)
    }
}

/// Рендер стороны для сверки с эталоном и двойником.
struct Ours<'a> {
    rendered: &'a crate::Rendered,
    smooth: Option<&'a crate::smooth::Smooth>,
    by_standard: u64,
    /// TTF подстановки CID стороны ([`crate::side::ByStandard::cid_font`]): двойник с ним.
    cid_font: Option<std::sync::Arc<[u8]>>,
    /// Символьные шрифты стороны ([`crate::side::ByStandard::symbol_fonts`]): двойник с
    /// ними в карте.
    symbol_fonts: Vec<crate::fonts::SymbolFont>,
}

/// Страница задачи: план, сторона, вход, номер, рецепт разрешения.
struct Page<'a> {
    plan: &'a Plan<'a>,
    side: &'a dyn Side,
    input: &'a Input,
    page: u32,
    recipe: &'a Recipe,
}

/// Откуда эталон-двойник (ревью диффа посадки 1, Ж6): прежний рецепт или кадр `single` под
/// арбитром (Р8 (а)) — с размером стороны для оценки пика.
#[derive(Clone, Copy)]
enum Source {
    Recipe,
    Single(Option<(u32, u32)>),
}

/// Общий хвост сверки (ревью диффа посадки 1, Ж6): вырезки, рендер в режиме gs при счёте
/// «по стандарту» (S1-24), эталон-двойник у не равной эталону страницы, которую gs
/// подгоняет под формат (`research/25` §24), где сторона подставила невстроенный
/// CID-шрифт своим TTF (бриф S1-41, Р8) или невстроенные `Symbol` и `ZapfDingbats` своими
/// программами Type 1 (бриф S1-74, П2, Р2) — один двойник со всеми изменениями. Эталон
/// отпускается до двойника (С1).
fn finish(
    at: &Page<'_>,
    ours: &Ours<'_>,
    reference: crate::Rendered,
    compared: UnitResults,
    source: Source,
    result: &mut DpiResult,
) -> Result<(), Error> {
    let started = Instant::now();
    result.windows = report::windows(ours.rendered, &reference, &compared);
    result.times.compare += started.elapsed();
    result.gs_mode = gs_mode(
        at,
        ours.by_standard,
        &reference,
        &compared,
        &mut result.times,
    );
    let unequal = standard(&compared, ours.by_standard, result.gs_mode) != Verdict::Match;
    drop(reference);
    if unequal {
        let media = at.side.gs_media(at.input, at.page, at.recipe);
        let cid = ours.cid_font.clone().map(CidFont::new);
        // Символьные шрифты — строки карты: рецепт без карты их не примет (`Recipe::check`),
        // двойника с ними у него нет.
        let symbol = match at.recipe.fonts {
            true => ours.symbol_fonts.clone(),
            false => Vec::new(),
        };
        if media.is_some() || cid.is_some() || !symbol.is_empty() {
            result.twin_cid = cid.is_some();
            result.twin_symbol = !symbol.is_empty();
            match twin(at, media, cid, symbol, ours, source, &mut result.times)? {
                Ok(verdict) => result.twin = Some(verdict),
                Err(code) => result.twin_refusal = Some(code),
            }
        }
    }
    result.outcome = Outcome::Compared(compared);
    Ok(())
}

/// Итог рендера в режиме gs против эталона (S1-24): только при счёте «по стандарту» у
/// сравнения «расхождение» или «совпал с допуском»; `None` — не сверялось или режима нет.
/// Время рендера — стороне, сравнения — сравнению.
fn gs_mode(
    at: &Page<'_>,
    by_standard: u64,
    reference: &crate::Rendered,
    compared: &UnitResults,
    times: &mut Times,
) -> Option<Verdict> {
    if by_standard == 0 || !matches!(compared.verdict(), Verdict::Divergence | Verdict::Tolerance) {
        return None;
    }
    let started = Instant::now();
    let gs = at.side.render_gs_mode(at.input, at.page, at.recipe);
    times.side += started.elapsed();
    let started = Instant::now();
    let verdict = gs.map(|gs| match gs {
        Ok((rendered, smooth)) => compare_page(
            &rendered,
            reference,
            smooth.as_ref(),
            at.recipe,
            at.plan.thresholds,
        )
        .verdict(),
        Err(refusal) => match refusal.kind {
            RefusalKind::NotReady => Verdict::NotReady,
            RefusalKind::Failed => Verdict::SideRefusal,
        },
    });
    times.compare += started.elapsed();
    verdict
}

/// Сверка с эталоном-двойником: тот же рецепт с записью 0 носителей = P, где gs страницу
/// не подгоняет (`research/25` §24), и (или) с TTF подстановки CID стороны (бриф S1-41,
/// Р8), и (или) с символьными шрифтами стороны в карте (бриф S1-74, П2, Р2); у кадра
/// `single` — под арбитром (Р8 (а)). Итог — как у основного эталона, с режимом gs при
/// счёте «по стандарту». Нет эталона-двойника — `Err` с кодом причины.
fn twin(
    at: &Page<'_>,
    media: Option<crate::Media>,
    cid_font: Option<CidFont>,
    symbol_fonts: Vec<crate::fonts::SymbolFont>,
    ours: &Ours<'_>,
    source: Source,
    times: &mut Times,
) -> Result<Result<Verdict, &'static str>, Error> {
    let (plan, recipe) = (at.plan, at.recipe);
    let mut twin = recipe.clone();
    twin.media = media;
    twin.cid_font = cid_font;
    twin.symbol_fonts = symbol_fonts;
    let started = Instant::now();
    let (reference, compared, note) = match source {
        Source::Recipe => {
            let reference = match crate::reference_full(plan.cache, at.input, at.page, &twin) {
                Ok((reference, _)) => reference,
                Err(RefError::NoReference { code, .. }) => return Ok(Err(code)),
                Err(RefError::Cache(error)) => return Err(error),
            };
            if recipe.device.banded(reference.width, reference.height) {
                return Ok(Err("gs.bands"));
            }
            let compared = compare_page(
                ours.rendered,
                &reference,
                ours.smooth,
                recipe,
                plan.thresholds,
            );
            (reference, compared, None)
        }
        Source::Single(size) => {
            let twin = twin.with_frame(Frame::Single);
            let judged = match judge(plan, at.input, at.page, &twin, size, Some(ours))? {
                Ok(judged) => judged,
                Err((code, _)) => return Ok(Err(code)),
            };
            times.gs_rss = times.gs_rss.max(judged.peak);
            let Some(compared) = judged.compared else {
                return Ok(Err("gs.error"));
            };
            (judged.reference, compared, Some(judged.note))
        }
    };
    times.reference += started.elapsed();
    let gs_mode = gs_mode(at, ours.by_standard, &reference, &compared, times);
    let verdict = standard(&compared, ours.by_standard, gs_mode);
    Ok(Ok(note.map_or(verdict, |note| note.verdict(verdict))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classes::compare;
    use crate::{Plane, Rendered, Samples};

    fn plate(values: &[u8]) -> Rendered {
        Rendered {
            width: values.len() as u32,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(values.to_vec()),
            }],
            rgb: None,
            composite: None,
        }
    }

    /// Разрешение: сторона `side` против эталона `reference`, счёт «по стандарту» и
    /// рендер в режиме gs `gs` (сравнивается с эталоном, как в `job`).
    fn dpi(side: &[u8], reference: &[u8], by_standard: u64) -> DpiResult {
        dpi_gs(side, reference, by_standard, Some(reference))
    }

    fn dpi_gs(side: &[u8], reference: &[u8], by_standard: u64, gs: Option<&[u8]>) -> DpiResult {
        let t = Thresholds::default();
        DpiResult {
            dpi: 72,
            key: String::new(),
            outcome: Outcome::Compared(compare(&plate(side), &plate(reference), &t)),
            complaint: Some(false),
            windows: Vec::new(),
            times: Times::default(),
            by_standard,
            gs_mode: gs.map(|gs| compare(&plate(gs), &plate(reference), &t).verdict()),
            gate: Vec::new(),
            twin: None,
            twin_cid: false,
            twin_refusal: None,
            substituted: 0,
            cid_fonts: Vec::new(),
            symbol_fonts: Vec::new(),
            twin_symbol: false,
            frame: None,
        }
    }

    /// RGB-растр 3 × `rows`: в строке 0 | `mid` | 255.
    fn rgb_edge(rows: u32, mid: u8) -> Rendered {
        let channel = |name: &[u8]| Plane {
            name: name.to_vec(),
            ink: Samples::U8((0..rows).flat_map(|_| [0, mid, 255]).collect()),
        };
        Rendered {
            width: 3,
            height: rows,
            bits: Bits::Eight,
            plates: Vec::new(),
            rgb: Some(vec![channel(b"R"), channel(b"G"), channel(b"B")]),
            composite: None,
        }
    }

    /// Рецепт со сглаживанием (`aa 4`) сверяется классом «край сглаживания»: полутон края
    /// на 32 выше — «совпал с допуском»; тот же растр без сглаживания — «расхождение»
    /// (сдвиг края его не объясняет). Бриф S1-21, Р13.
    #[test]
    fn aa_recipe_uses_the_edge_class() {
        let t = Thresholds::default();
        let (side, reference) = (rgb_edge(4, 160), rgb_edge(4, 128));
        let mut recipe = Recipe::new(crate::Device::Png16m, 72);
        assert_eq!(
            compare_page(&side, &reference, None, &recipe, &t).verdict(),
            Verdict::Divergence
        );
        recipe.aa = 4;
        let compared = compare_page(&side, &reference, None, &recipe, &t);
        assert_eq!(compared.verdict(), Verdict::Tolerance);
        assert!(compared.units[0].marks.aa_sign.is_some());
    }

    /// Эталон-двойник (`research/25` §24): у не равной эталону страницы, которую gs
    /// подгоняет под формат, итог — сверка с двойником; равен — «по стандарту», иначе —
    /// итог двойника; равная эталону страница и страница без двойника — прежний итог.
    #[test]
    fn twin_replaces_unequal_verdict() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let shifted = [0, 0, 255, 0, 0, 0, 0, 0];
        let with = |side: &[u8], twin: Option<Verdict>| DpiResult {
            twin,
            ..dpi(side, &reference, 0)
        };
        assert_eq!(with(&shifted, None).verdict(), Some(Verdict::Divergence));
        let cases = [
            (Verdict::Match, Verdict::Standard),
            (Verdict::Tolerance, Verdict::Tolerance),
            (Verdict::Divergence, Verdict::Divergence),
            (Verdict::Standard, Verdict::Standard),
        ];
        for (twin, verdict) in cases {
            assert_eq!(
                with(&shifted, Some(twin)).verdict(),
                Some(verdict),
                "{twin:?}"
            );
        }
        assert_eq!(
            with(&reference, Some(Verdict::Divergence)).verdict(),
            Some(Verdict::Match)
        );
    }

    /// Двойник с подстановкой CID (бриф S1-41, Р8): равен — «по решению», иначе — итог
    /// двойника; равная эталону страница — «совпал»; двойник не принят — итог прежний.
    #[test]
    fn cid_twin_gives_decision() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let shifted = [0, 0, 255, 0, 0, 0, 0, 0];
        let with = |side: &[u8], twin: Option<Verdict>| DpiResult {
            twin,
            twin_cid: true,
            ..dpi(side, &reference, 0)
        };
        let cases = [
            (Verdict::Match, Verdict::Decision),
            (Verdict::Tolerance, Verdict::Tolerance),
            (Verdict::Divergence, Verdict::Divergence),
        ];
        for (twin, verdict) in cases {
            assert_eq!(
                with(&shifted, Some(twin)).verdict(),
                Some(verdict),
                "{twin:?}"
            );
        }
        assert_eq!(with(&shifted, None).verdict(), Some(Verdict::Divergence));
        assert_eq!(
            with(&reference, Some(Verdict::Divergence)).verdict(),
            Some(Verdict::Match)
        );
        // «По решению» хуже «по стандарту», лучше «не умеем» и «разбора».
        assert!(Verdict::Decision < Verdict::Standard && Verdict::Decision > Verdict::NotReady);
        assert!(Verdict::Decision > Verdict::Review && Verdict::Decision < Verdict::Bands);
    }

    /// Двойник с символьными шрифтами стороны в карте (бриф S1-74, П2, Р1): равен — «по
    /// решению», иначе — итог двойника; равная эталону страница — «совпал»; без признака
    /// равный двойник — «по стандарту», как прежде.
    #[test]
    fn symbol_twin_gives_decision() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let shifted = [0, 0, 255, 0, 0, 0, 0, 0];
        let with = |side: &[u8], twin: Option<Verdict>, twin_symbol: bool| DpiResult {
            twin,
            twin_symbol,
            symbol_fonts: vec!["ZapfDingbats".into()],
            ..dpi(side, &reference, 0)
        };
        let cases = [
            (Verdict::Match, Verdict::Decision),
            (Verdict::Tolerance, Verdict::Tolerance),
            (Verdict::Divergence, Verdict::Divergence),
        ];
        for (twin, verdict) in cases {
            assert_eq!(
                with(&shifted, Some(twin), true).verdict(),
                Some(verdict),
                "{twin:?}"
            );
        }
        assert_eq!(
            with(&reference, Some(Verdict::Divergence), true).verdict(),
            Some(Verdict::Match)
        );
        assert_eq!(
            with(&shifted, Some(Verdict::Match), false).verdict(),
            Some(Verdict::Standard)
        );
    }

    /// Итог «по стандарту» (S1-24): разница с эталоном, счёт стороны больше 0 и рендер в
    /// режиме gs, побайтно равный эталону, — «по стандарту»; режим gs не равен эталону —
    /// итог его сравнения (ревью диффа шагов 4–5, п. 2); режима нет, его рендер отказал
    /// (повторное ревью, п. 3) или нет счёта — прежний итог; побайтное равенство — «совпал»
    /// и со счётом; размер счётом не объясняется.
    #[test]
    fn standard_needs_count_and_difference() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let thick = [0, 255, 255, 255, 255, 0, 0, 0];
        assert_eq!(
            dpi(&thick, &reference, 0).verdict(),
            Some(Verdict::Divergence)
        );
        assert_eq!(
            dpi(&thick, &reference, 3).verdict(),
            Some(Verdict::Standard)
        );
        // Режим gs не равен эталону: разница не только в правилах стандарта.
        let near = [0, 0, 0, 1, 0, 0, 0, 0];
        assert_eq!(
            dpi_gs(&thick, &reference, 3, Some(&thick)).verdict(),
            Some(Verdict::Divergence)
        );
        assert_eq!(
            dpi_gs(&thick, &reference, 3, Some(&near)).verdict(),
            Some(Verdict::Tolerance)
        );
        assert_eq!(
            dpi_gs(&thick, &reference, 3, None).verdict(),
            Some(Verdict::Divergence)
        );
        // Отказ рендера в режиме gs итог не подменяет.
        for refusal in [Verdict::NotReady, Verdict::SideRefusal] {
            let mut refused = dpi(&thick, &reference, 3);
            refused.gs_mode = Some(refusal);
            assert_eq!(refused.verdict(), Some(Verdict::Divergence), "{refusal:?}");
        }
        // Отличие округлением на 1 — «совпал с допуском», со счётом — «по стандарту».
        let rounded = [0, 1, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            dpi(&rounded, &reference, 0).verdict(),
            Some(Verdict::Tolerance)
        );
        assert_eq!(
            dpi(&rounded, &reference, 1).verdict(),
            Some(Verdict::Standard)
        );
        assert_eq!(
            dpi(&reference, &reference, 3).verdict(),
            Some(Verdict::Match)
        );
        assert_eq!(
            dpi(&reference, &reference, 0).verdict(),
            Some(Verdict::Match)
        );
        let wider = [0, 255, 255, 255, 255, 0, 0, 0, 0];
        assert_eq!(
            dpi(&wider, &reference, 3).verdict(),
            Some(Verdict::Divergence)
        );
        // Худший итог страницы: «расхождение» без счёта хуже «по стандарту».
        let page = PageResult {
            line: 1,
            name: "a".into(),
            short: "a".into(),
            sha256: None,
            page: 1,
            tags: Vec::new(),
            dpis: vec![dpi(&thick, &reference, 3), dpi(&thick, &reference, 0)],
        };
        assert_eq!(page.verdict(), Some(Verdict::Divergence));
        let page = PageResult {
            dpis: vec![dpi(&thick, &reference, 3), dpi(&reference, &reference, 0)],
            ..page
        };
        assert_eq!(page.verdict(), Some(Verdict::Standard));
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use crate::classes::compare;
    use crate::{Plane, Rendered, Samples};

    /// Полосы ширины 4 через 8 px на 64 × 64; в правой половине (`grow`) правый край каждой
    /// полосы сдвинут на +1 px.
    fn bars(grow: bool) -> Rendered {
        let ink = (0..64 * 64)
            .map(|i| {
                let x = i % 64;
                let width = if grow && x >= 32 { 5 } else { 4 };
                if x % 8 < width { 200 } else { 0 }
            })
            .collect();
        Rendered {
            width: 64,
            height: 64,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(ink),
            }],
            rgb: None,
            composite: None,
        }
    }

    /// Бриф S1-36, Р8 (г), A10: эталон — полосы gs; сторона — «сдвиг края» одного знака по
    /// всей правой половине. Каждый пиксель — «сдвиг», но знаковый тест остаётся: итог —
    /// «расхождение», не «сверено с полосами gs»; без знакового теста (порог больше любой
    /// группы) — получился бы «сверено с полосами gs». Сдвиг без перекоса — «сверено».
    #[test]
    fn bands_verdict_keeps_sign_test() {
        let note = FrameNote {
            reference: Frame::Bands,
            ..FrameNote::new()
        };
        let t = Thresholds::default();
        let compared = compare(&bars(true), &bars(false), &t);
        let unit = &compared.units[0];
        assert_eq!(unit.real, 0);
        assert_eq!(unit.shift, unit.diff);
        assert!(unit.page_bias || !unit.biased_groups.is_empty());
        assert_eq!(note.verdict(compared.verdict()), Verdict::Divergence);
        let blind = Thresholds {
            sign_group: usize::MAX,
            sign_k: f64::MAX,
            ..Thresholds::default()
        };
        let compared = compare(&bars(true), &bars(false), &blind);
        assert_eq!(note.verdict(compared.verdict()), Verdict::Bands);
        // Совпал побайтно — всё равно «сверено с полосами gs».
        let same = compare(&bars(false), &bars(false), &t);
        assert_eq!(note.verdict(same.verdict()), Verdict::Bands);
        // Однопроходный эталон — итог сравнения; «разбор» — при решении арбитра.
        let single = FrameNote::new();
        assert_eq!(single.verdict(same.verdict()), Verdict::Match);
        let review = FrameNote {
            arbiter: Some(Decision::Unexplained),
            ..FrameNote::new()
        };
        assert_eq!(review.verdict(same.verdict()), Verdict::Review);
    }

    /// Решение после однопроходного — путь эталона итога (ревью диффа посадки 1, Ж3,
    /// вопрос 1, Ж8): «неполон» и отказ однопроходного gs — полосы и счёт
    /// `gs.single_incomplete`, итог «сверено с полосами gs»; «цел» и «полос нет» —
    /// однопроходный, итог сравнения; «разбор» — однопроходный, итог «разбор».
    #[test]
    fn settle_picks_reference() {
        let t = Thresholds::default();
        let same = compare(&bars(false), &bars(false), &t).verdict();
        for decision in [Decision::Incomplete, Decision::Error, Decision::Memory] {
            let note = FrameNote::new().settle(decision);
            assert_eq!(note.reference, Frame::Bands, "{decision:?}");
            assert!(note.single_incomplete);
            assert_eq!(note.arbiter, Some(decision));
            assert_eq!(note.verdict(same), Verdict::Bands);
        }
        for decision in [Decision::Intact, Decision::NoBands] {
            let note = FrameNote::new().settle(decision);
            assert_eq!(note.reference, Frame::Single, "{decision:?}");
            assert!(!note.single_incomplete);
            assert_eq!(note.verdict(same), Verdict::Match);
        }
        let note = FrameNote::new().settle(Decision::Unexplained);
        assert_eq!(note.reference, Frame::Single);
        assert_eq!(note.verdict(same), Verdict::Review);
    }

    /// Оценка памяти стенда (С2): полосы арбитра — только если однопроходный в бюджете gs
    /// (разница — плоскости стороны); рендер в режиме gs — ещё один растр стороны.
    #[test]
    fn stand_bytes_follows_arbiter_and_gs_mode() {
        let r = bars(false);
        let ours = |by_standard| Ours {
            rendered: &r,
            smooth: None,
            by_standard,
            cid_font: None,
            symbol_fonts: Vec::new(),
        };
        let single = Recipe::new(Device::Tiffsep, 600).with_frame(Frame::Single);
        let plates = r.area();
        let with = stand_bytes(&single, &ours(0), u64::MAX, 0);
        let over = stand_bytes(&single, &ours(0), 0, 0);
        assert_eq!(with - over, plates);
        assert_eq!(stand_bytes(&single, &ours(1), u64::MAX, 0) - with, plates);
        // Память процесса больше растра стороны (одна пластина, без композита и маски) —
        // вместо него; меньше — не в счёт.
        let side = plates;
        assert_eq!(stand_bytes(&single, &ours(0), 0, side + 7) - over, 7);
        assert_eq!(stand_bytes(&single, &ours(0), 0, side - 7), over);
        // Эталон `tiffsep` — с композитом 4 Б/пкс, у `psdcmyk16` композита нет.
        let psd = Recipe {
            device: Device::Psdcmyk16,
            ..single.clone()
        };
        assert_eq!(
            stand_bytes(&single, &ours(0), 0, 0) - stand_bytes(&psd, &ours(0), 0, 0),
            4 * plates
        );
    }

    #[test]
    fn suspicious_on_real_ink_or_plates() {
        let t = Thresholds::default();
        assert!(!suspicious(&compare(&bars(false), &bars(false), &t)));
        // Полосы правой половины толще: краски больше на 6 % — пометка «краска».
        assert!(suspicious(&compare(&bars(true), &bars(false), &t)));
        // Сдвиг полосы целиком (вдали от края растра): краска та же, настоящих нет — не
        // признак.
        let at = |from: usize| {
            let mut r = bars(false);
            r.plates[0].ink = Samples::U8(
                (0..64 * 64)
                    .map(|i| {
                        if (from..from + 4).contains(&(i % 8)) && i % 64 < 56 {
                            200
                        } else {
                            0
                        }
                    })
                    .collect(),
            );
            r
        };
        assert!(!suspicious(&compare(&at(3), &at(2), &t)));
        let mut lost = bars(false);
        lost.plates[0].ink = Samples::U8(vec![0; 64 * 64]);
        assert!(suspicious(&compare(&lost, &bars(false), &t)));
        let mut extra = bars(false);
        extra.plates.push(Plane {
            name: b"Die".to_vec(),
            ink: Samples::U8(vec![0; 64 * 64]),
        });
        assert!(suspicious(&compare(&extra, &bars(false), &t)));
    }
}
