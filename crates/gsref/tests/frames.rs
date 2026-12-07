//! Сверка с gs на 600 dpi и выше (бриф S1-36, Р8): кадр `single` выбирается до gs,
//! «ленивый арбитр», бюджет и сторож gs, пометка «неполон», построчные итоги с
//! продолжением после обрыва.
mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Temp, cache, gs_ready, pdf};
use gsref::inputs::{Row, Store};
use gsref::progress::Progress;
use gsref::run::{FrameNote, Outcome, PageResult, Plan, execute};
use gsref::side::{Refusal, Side};
use gsref::{Cache, Device, Frame, Options, Recipe, Rendered, Samples, Thresholds, Verdict};

/// Сторона-копия эталона кадра `frame` (необязательно с +`plus` на Cyan; при `grow` —
/// правые края заливок шире на 1 px); знает размер растра, если `size`.
struct Copy<'a> {
    cache: &'a Cache,
    frame: Frame,
    plus: u8,
    grow: bool,
    size: Option<(u32, u32)>,
    renders: AtomicUsize,
}

impl<'a> Copy<'a> {
    fn new(cache: &'a Cache, frame: Frame, plus: u8, size: Option<(u32, u32)>) -> Self {
        Self {
            cache,
            frame,
            plus,
            grow: false,
            size,
            renders: AtomicUsize::new(0),
        }
    }
}

/// Правый край каждой заливки строки — на 1 px правее (сдвиг края одного знака).
fn grow_right(ink: &mut [u8], width: usize) {
    for row in ink.chunks_mut(width) {
        for x in (1..row.len()).rev() {
            if row[x] == 0 && row[x - 1] > 0 {
                row[x] = row[x - 1];
            }
        }
    }
}

impl Side for Copy<'_> {
    fn name(&self) -> String {
        "copy".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, Refusal> {
        self.renders.fetch_add(1, Ordering::Relaxed);
        let (mut rendered, _) =
            gsref::reference_full(self.cache, input, page, &recipe.with_frame(self.frame)).unwrap();
        if let Some(Samples::U8(cyan)) = rendered
            .plates
            .iter_mut()
            .find(|p| p.name == b"Cyan")
            .map(|p| &mut p.ink)
        {
            for v in cyan.iter_mut().filter(|v| **v > 0) {
                *v = v.saturating_add(self.plus);
            }
        }
        if self.grow {
            let width = rendered.width as usize;
            for plate in &mut rendered.plates {
                if let Samples::U8(ink) = &mut plate.ink {
                    grow_right(ink, width);
                }
            }
        }
        Ok(rendered)
    }

    fn page_pixels(&self, _: &gsref::Input, _: u32, _: &Recipe) -> Option<(u32, u32)> {
        self.size
    }
}

/// Сторона без gs: пустой растр.
struct Blank;

impl Side for Blank {
    fn name(&self) -> String {
        "blank".into()
    }

    fn render(&self, _: &gsref::Input, _: u32, _: &Recipe) -> Result<Rendered, Refusal> {
        Ok(Rendered {
            width: 1,
            height: 1,
            bits: gsref::Bits::Eight,
            plates: Vec::new(),
            rgb: None,
            composite: None,
        })
    }
}

struct Setup {
    temp: Temp,
    store: Store,
    rows: Vec<Row>,
    recipes: Vec<Recipe>,
    thresholds: Thresholds,
}

/// Страница 30 × 30 pt с квадратом Cyan при 600 dpi (250 × 250 px).
fn setup(name: &str) -> Setup {
    let temp = Temp::new(name);
    let source = temp.path("src/page.pdf");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, pdf(&["0.5 0 0 0 k 5 5 10 10 re f\n"], 30, 30, &[])).unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = vec![Row {
        line: 1,
        path: source,
        label: Some("page".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    Setup {
        temp,
        store,
        rows,
        recipes: vec![Recipe::new(Device::Tiffsep, 600)],
        thresholds: Thresholds::default(),
    }
}

fn run(s: &Setup, cache: &Cache, side: &dyn Side, progress: Option<&Progress>) -> Vec<PageResult> {
    let plan = Plan {
        cache,
        store: &s.store,
        rows: &s.rows,
        recipes: &s.recipes,
        side: Some(side),
        thresholds: &s.thresholds,
        jobs: 1,
        progress,
    };
    execute(&plan).unwrap()
}

/// На 600 dpi эталон — `single` (ключ с `frame=single`); сторона равна ему — «совпал»,
/// полосы не запускались. Разница с «настоящими» — арбитр запускает полосы: у малой
/// страницы полосы — один проход, однопроходный цел, итог — «расхождение» по нему.
#[test]
fn single_by_dpi_and_arbiter() {
    if !gs_ready("single_by_dpi_and_arbiter") {
        return;
    }
    let s = setup("single");
    let cache = cache(&s.temp, Options::default());
    let single = s.recipes[0].with_frame(Frame::Single);
    let same = Copy::new(&cache, Frame::Single, 0, None);
    let pages = run(&s, &cache, &same, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.key, single.key());
    assert_eq!(d.verdict(), Some(Verdict::Match));
    let note = d.frame.unwrap();
    assert_eq!((note.reference, note.arbiter), (Frame::Single, None));
    assert_eq!(cache.stats().gs_runs, 1);

    let plus = Copy::new(&cache, Frame::Single, 40, None);
    let pages = run(&s, &cache, &plus, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.verdict(), Some(Verdict::Divergence));
    let note = d.frame.unwrap();
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::Intact));
    assert_eq!(note.reference, Frame::Single);
    assert!(!note.single_incomplete);
    // Полосы — второй запуск gs.
    assert_eq!(cache.stats().gs_runs, 2);
    let json = gsref::report::json(&meta(&s.recipes, &s.thresholds), &pages);
    assert!(json.contains("\"arbiter\": \"intact\""), "{json}");
    assert!(!json.contains("gs_single_incomplete"));
}

fn meta<'a>(recipes: &'a [Recipe], thresholds: &'a Thresholds) -> gsref::report::Meta<'a> {
    gsref::report::Meta {
        command: "run",
        side: Some("copy".into()),
        manifest: [0; 32],
        warnings: Vec::new(),
        recipes,
        thresholds,
        settings: serde_json::Map::new(),
    }
}

/// Оценка пика однопроходного gs выше бюджета — эталон полосами без запуска `single`;
/// сторона равна полосам — «сверено с полосами gs», не «совпал». Пометка «неполон» в
/// кеше — тоже полосы, счёт `gs.single_incomplete`.
#[test]
fn bands_over_budget_and_incomplete_mark() {
    if !gs_ready("bands_over_budget_and_incomplete_mark") {
        return;
    }
    let s = setup("bands");
    let cache = cache(&s.temp, Options::default());
    // Размер стороны — 10⁵ × 10⁵ px: оценка 43 Б/пкс — 4,3·10¹¹ Б, больше 32 ГБ.
    let side = Copy::new(&cache, Frame::Bands, 0, Some((100_000, 100_000)));
    let pages = run(&s, &cache, &side, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.verdict(), Some(Verdict::Bands));
    let note = d.frame.unwrap();
    assert!(note.over_budget);
    assert_eq!(note.reference, Frame::Bands);
    // Один запуск gs — полосы (сторона их взяла первой), однопроходный не запускался.
    assert_eq!(cache.stats().gs_runs, 1);

    let single = s.recipes[0].with_frame(Frame::Single);
    let input = s.store.resolve(&s.rows[0]).unwrap();
    let gsref::inputs::Resolved::Ready(input) = input else {
        panic!("вход")
    };
    gsref::reference(&cache, &input, 1, &single).unwrap();
    cache.mark_incomplete(&input, 1, &single).unwrap();
    let pages = run(&s, &cache, &Copy::new(&cache, Frame::Bands, 0, None), None);
    let d = &pages[0].dpis[0];
    let note = d.frame.unwrap();
    assert!(note.single_incomplete && !note.over_budget);
    assert_eq!(note.reference, Frame::Bands);
    // Пометка — сохранённое решение арбитра (ревью диффа посадки 1, Ж1); ключ — полос.
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::Incomplete));
    assert_eq!(d.key, s.recipes[0].with_frame(Frame::Bands).key());
    assert_eq!(d.verdict(), Some(Verdict::Bands));
    let json = gsref::report::json(&meta(&s.recipes, &s.thresholds), &pages);
    assert!(json.contains("\"gs_single_incomplete\": 1"), "{json}");
}

/// Бриф S1-36, A10 (ревью диффа посадки 1, Ж3): путь стенда с эталоном-полосами держит
/// знаковый тест — сторона «полосы + правые края на 1 px шире» (сдвиг одного знака) даёт
/// «расхождение», не «сверено с полосами gs»; та же сторона без сдвига — «сверено».
#[test]
fn bands_reference_keeps_sign_test() {
    if !gs_ready("bands_reference_keeps_sign_test") {
        return;
    }
    let s = setup("sign");
    let cache = cache(&s.temp, Options::default());
    let mut grown = Copy::new(&cache, Frame::Bands, 0, Some((100_000, 100_000)));
    grown.grow = true;
    let pages = run(&s, &cache, &grown, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.frame.unwrap().reference, Frame::Bands);
    let Outcome::Compared(compared) = &d.outcome else {
        panic!("{:?}", d.outcome)
    };
    let unit = compared.units.iter().find(|u| u.diff > 0).unwrap();
    assert_eq!((unit.real, unit.shift), (0, unit.diff));
    assert_eq!(d.verdict(), Some(Verdict::Divergence));
    let same = Copy::new(&cache, Frame::Bands, 0, Some((100_000, 100_000)));
    let pages = run(&s, &cache, &same, None);
    assert_eq!(pages[0].dpis[0].verdict(), Some(Verdict::Bands));
}

/// Сторож: gs выше бюджета снят; однопроходный — пометка `gs.memory` с бюджетом и переход
/// на полосы (ревью диффа посадки 1, вопрос 1), полосы тоже сняты — итог `gs.memory`, их
/// записи нет. Прогон с большим бюджетом строит однопроходный заново.
#[test]
fn watchdog_kills_gs_over_budget() {
    if !gs_ready("watchdog_kills_gs_over_budget") {
        return;
    }
    let s = setup("watch");
    let cache = cache(
        &s.temp,
        Options {
            gs_memory: 1,
            ..Options::default()
        },
    );
    let pages = run(&s, &cache, &Blank, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.outcome, Outcome::NoReference("gs.memory"));
    let input = match s.store.resolve(&s.rows[0]).unwrap() {
        gsref::inputs::Resolved::Ready(input) => input,
        _ => panic!("вход"),
    };
    let single = s.recipes[0].with_frame(Frame::Single);
    let index = cache.entry_dir(&input, 1, &single).join("index.txt");
    let text = std::fs::read_to_string(&index).unwrap();
    assert!(text.contains("result=gs.memory\n"), "{text}");
    assert!(text.contains("incomplete=1\nbudget=1\n"), "{text}");
    let bands = s.recipes[0].with_frame(Frame::Bands);
    assert!(!cache.entry_dir(&input, 1, &bands).exists());
    assert_eq!(std::fs::read_dir(cache.pid_dir()).unwrap().count(), 0);
    // Тот же бюджет — пометка: однопроходный не запускается, полосы — снова.
    let runs = cache.stats().gs_runs;
    let pages = run(&s, &cache, &Blank, None);
    assert_eq!(pages[0].dpis[0].outcome, Outcome::NoReference("gs.memory"));
    assert_eq!(cache.stats().gs_runs, runs + 1);
    drop(cache);
    let cache = common::cache(&s.temp, Options::default());
    let pages = run(&s, &cache, &Blank, None);
    let note = pages[0].dpis[0].frame.unwrap();
    assert_ne!(note.arbiter, Some(gsref::arbiter::Decision::Memory));
    let text = std::fs::read_to_string(&index).unwrap();
    assert!(text.contains("result=ok\n"), "{text}");
}

/// Построчные итоги: прогон пишет строку на задачу; продолжение берёт её и не рисует
/// сторону снова; итог тот же. Чужой заголовок — ошибка.
#[test]
fn progress_resumes() {
    if !gs_ready("progress_resumes") {
        return;
    }
    let s = setup("progress");
    let cache = cache(&s.temp, Options::default());
    let dir = s.temp.path("report");
    std::fs::create_dir_all(&dir).unwrap();
    let header = serde_json::json!({"format": "x", "recipes": [s.recipes[0].canonical()]});
    let plus = Copy::new(&cache, Frame::Single, 40, None);
    let progress = Progress::open(&dir, &header, false).unwrap();
    let first = run(&s, &cache, &plus, Some(&progress));
    assert_eq!(plus.renders.load(Ordering::Relaxed), 1);
    drop(progress);

    let again = Copy::new(&cache, Frame::Single, 40, None);
    let progress = Progress::open(&dir, &header, true).unwrap();
    assert_eq!(progress.len(), 1);
    let second = run(&s, &cache, &again, Some(&progress));
    assert_eq!(again.renders.load(Ordering::Relaxed), 0);
    assert_eq!(first, second);
    let other = serde_json::json!({"format": "y"});
    assert!(Progress::open(&dir, &other, true).is_err());
    let _ = FrameNote::verdict;
}

/// Кеш высокого разрешения (Р8 (з)): записи кадра `single` — в своём корне, PSD — сырым;
/// сверх предела вытесняется старейшая по отметке доступа; `--no-cache` записи не делает.
#[test]
fn hi_cache_root() {
    if !gs_ready("hi_cache_root") {
        return;
    }
    let s = setup("hi");
    let input = match s.store.resolve(&s.rows[0]).unwrap() {
        gsref::inputs::Resolved::Ready(input) => input,
        _ => panic!("вход"),
    };
    let hi = s.temp.path("hi");
    let options = |max: u64, no_cache: bool| Options {
        hi_root: Some(hi.clone()),
        cache_max: max,
        no_cache,
        ..Options::default()
    };
    let big = cache(&s.temp, options(u64::MAX, false));
    let at = |dpi: u32, device: Device| Recipe::new(device, dpi).with_frame(Frame::Single);
    // PSD — раньше (отметка старше), затем TIFF.
    gsref::reference(&big, &input, 1, &at(600, Device::Psdcmyk16)).unwrap();
    let psd = big.entry_dir(&input, 1, &at(600, Device::Psdcmyk16));
    assert!(psd.join("p1.psd").is_file());
    assert!(!psd.join("p1.psd.gz").exists());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    gsref::reference(&big, &input, 1, &at(600, Device::Tiffsep)).unwrap();
    let first = big.entry_dir(&input, 1, &at(600, Device::Tiffsep));
    let hi = std::fs::canonicalize(&hi).unwrap();
    assert!(first.starts_with(&hi), "{}", first.display());
    // Прежний рецепт — в общем корне.
    assert!(
        !big.entry_dir(&input, 1, &Recipe::new(Device::Tiffsep, 600))
            .starts_with(&hi)
    );
    let size = |dir: &std::path::Path| -> u64 {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().metadata().unwrap().len())
            .sum()
    };
    // Предел меньше двух записей: новая TIFF (меньше PSD) вытесняет старейшую — PSD.
    let limit = size(&first) + size(&psd) - 1;
    drop(big);
    let small = cache(&s.temp, options(limit, false));
    gsref::reference(&small, &input, 1, &at(601, Device::Tiffsep)).unwrap();
    let third = small.entry_dir(&input, 1, &at(601, Device::Tiffsep));
    assert!(third.is_dir() && first.is_dir());
    assert!(!psd.exists());
    drop(small);
    let none = cache(&s.temp, options(u64::MAX, true));
    gsref::reference(&none, &input, 1, &at(602, Device::Tiffsep)).unwrap();
    assert!(
        !none
            .entry_dir(&input, 1, &at(602, Device::Tiffsep))
            .exists()
    );
}
