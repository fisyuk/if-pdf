//! Стенд сверки своего рендера с Ghostscript (бриф S1-14, Р13): `gsref` со стороной
//! `pdfe`.
//!
//! `cargo run --release -p ifpdf-render --example render_stand -- run --list <L>
//!  --device tiffsep|psdcmyk16 --dpi 72,300 --side pdfe [--jobs N]` — остальные
//! аргументы как у `gsref run`.
//!
//! Рецепт → параметры рендера: `dpi`, `box`, `annots`, профили (бриф S1-15, Р13: байты
//! четырёх файлов `--profiles`); устройство задаёт разрядность (`tiffsep` — 8 бит,
//! `psdcmyk16` — 16). `png16m`, `aa` ≠ 1, `profiles=gs` (профилей gs у движка нет) —
//! отказ стороны `side.kind`, `side.aa`, `side.profiles`. Пластины: `tiffsep` —
//! именованные; `psdcmyk16` — именованные и, если в общем буфере свободных мест есть
//! краска, его копии без имени на каждое свободное место (бриф S1-15, Р3). Неготовое —
//! «не умеем» со списком по задачам; прочие ошибки — отказ стороны с кодом ошибки.
//! Маска «плавного цвета» (`render_smooth`, бриф S1-19, Р12) — из [`Rendered::smooth`]
//! рендера: пиксели фильтра `/Interpolate` (бриф S1-17, Р14; ревью диффа части 3, п. 7).
//! Счёт «по стандарту» (`render_standard`, S1-24; бриф S1-39, Р6) — ворота режима gs:
//! `Spent::stroke_gs_differs` (обводки, нарисованные по ISO 32000-1 там, где gs иначе),
//! `Spent::compose_gs_differs` (точки компоновщика по ISO 32000-1 там, где gs иначе, по
//! видам ошибок gs О1…; бриф S1-30, Р4) и записи `pdf.by_standard` видов с правилом
//! режима gs (`ifpdf_render::GS_MODE_RECORDS`, сравнение текста записи побайтно); записи
//! прочих видов ворот не открывают. Виды, открывшие ворота (`stroke`, коды О1… и коды
//! списка), идут в отчёт у итога «по стандарту» (`gate`). Страница, не равная эталону, с
//! таким счётом рендерится ещё раз в режиме gs (`render_gs_mode`, `Options::gs_mode`):
//! равен эталону побайтно — итог «по стандарту», иначе — итог сравнения режима gs (ревью
//! диффа шагов 4–5 S1-24, п. 2). Страница, которую gs подгоняет под формат своей таблицы
//! (`research/25` §24; движок по ISO 32000-1 не подгоняет), сверяется ещё и с
//! эталоном-двойником без подгонки (`gs_media`, `gsref::Recipe::media`).
//!
//! При `tiffsep` сторона даёт и композит CMYK 8 бит (бриф S1-16, Р14): построчно из
//! пластин и их `Plane::equivalent` по правилу З3 (`ifpdf_plates::composite_row8`).
//!
//! Все прогоны S1-15 и S1-16: `--profiles crates/ifpdf-color/profiles/gsref.txt`.
//!
//! Откат правил на стенде (бриф S1-39, Р6; проверки B3, B4): `PDFE_STAND_ROLLBACK=<имя>[,<имя>…]`
//! — имена флагов `ifpdf_render::Rollback` задач S1-39, S1-40, S1-49 (`softlight16_iso`;
//! `Rollback::from_stand`); неизвестное имя — ошибка запуска (код 2). Откат действует на оба рендера стороны (режим стандарта и
//! режим gs), на эталон и кеш — нет. При старте стенд печатает в stderr действующий откат
//! или «нет». Отчёт с откатом пишется в свою папку (`--out`) и в «до/после» не идёт.
//!
//! Компенсация чёрной точки (бриф S1-50, посадка 1, «Хеши стороны»): `PDFE_STAND_BPC=0|1`
//! (умолчание 1 — настройка gs) — `Options::bpc` всех рендеров стороны; значение — в
//! `settings()` и `report.json` (продолжение `--resume` с другим значением — ошибка).
//!
//! «Сохранять чёрный» (бриф S1-54 Ч1а, Ч1б): `PDFE_STAND_KEEP_BLACK=<field>:<mode>` — one of
//! `cmyk:Pure`, `cmyk:KOnly`, `cmyk:LcmsKOnly`, `cmyk:LcmsKPlane`, `gray:Pure`, `gray:KOnly`,
//! `rgb:Pure` — `Options::keep_black` всех рендеров стороны; без ключа — `KeepBlack::OFF`. Значение — в
//! `settings()` (продолжение `--resume` с другим значением — ошибка) и в stderr при старте.
//!
//! Повторный рендер в режиме gs (бриф S1-50, «Принцип», «Повторный рендер стенда»): рендер
//! по стандарту запоминает по ключу (sha256 входа, страница, `Recipe::key`), открыты ли
//! прежние ворота (обводки, О1–О12, `/Default*`, записи `GS_MODE_RECORDS`) и виды S1-50 с
//! кодом gs и счётом > 0; `render_gs_mode` забирает запись (нет — например, после
//! `--resume` — сначала рендер по стандарту) и рендерит с `gs_mode` = «прежние ворота
//! открыты» и набором видов = эти виды. Остальные правила S1-50 в нём — по стандарту.
//!
//! Хеши стороны (бриф S1-50, «Принцип», «Хеши стороны»): `PDFE_STAND_HASHES=<файл>` — на
//! каждый рендер стороны строка TSV в конец файла: sha256 входа, страница, ключ рецепта
//! (`Recipe::key`), режим (`std` — по стандарту, `gs` — повторный рендер в режиме gs), хеш
//! пластин (как `plates_hash` наборов: sha256 от `gsref::plane_hash` пластин по порядку, с
//! именами), виды S1-50 со счётом > 0 (`имя:число` через запятую; пусто — нет). Отказ
//! строки не даёт. Порядок строк не важен (рендеры идут потоками); сравнивают скрипты
//! `method/` по ключу. Выход стороны ключ не меняет, в `settings()` не входит.
//!
//! Подстановка невстроенного простого шрифта вне карты (бриф S1-41, Р6) — счёт заметок
//! шрифта по флагам или по псевдониму gs ([`ifpdf_render::SUBSTITUTE_FLAGS`],
//! [`ifpdf_render::SUBSTITUTE_ALIAS`]) в `ByStandard::substituted`: строка отчёта «текст
//! подстановкой» со счётчиком страниц; итог не меняет (gs подставляет те же файлы карты).
//!
//! Подстановка невстроенного CID-шрифта (бриф S1-41, Р7, Р8): заметка шрифта
//! «CID-шрифт /X не встроен — [`ifpdf_render::SUBSTITUTE_CJK`]» — в `ByStandard::cid_font`
//! байты распакованного TTF движка (`ifpdf_font::cjk::bytes`, тот же `Arc` на процесс), в
//! `ByStandard::cid_fonts` — имена X: у страницы, не равной эталону, стенд строит
//! эталон-двойник — gs с тем же TTF; равен — итог «по решению».
//!
//! Подстановка невстроенных `Symbol` и `ZapfDingbats` программами Type 1 движка (бриф
//! S1-74, П2, Р2): заметка шрифта «шрифт /N не встроен — подставлен F … (класс 2)», F —
//! файл `ifpdf_content::substitute::SYMBOLIC` — в `ByStandard::symbol_fonts` имя карты из
//! той же таблицы и байты программы (`ifpdf_font::fontmap::SYMBOLIC_FILES`), без повторов,
//! в порядке таблицы: у страницы, не равной эталону, стенд строит эталон-двойник — gs с
//! этими программами в карте (`gsref::Recipe::symbol_fonts`); равен — итог «по решению».
//! Строку «текст подстановкой» символьная подстановка не открывает (заметка без
//! [`ifpdf_render::SUBSTITUTE_FLAGS`] и [`ifpdf_render::SUBSTITUTE_ALIAS`]).
//!
//! Краски, которых нет на устройстве (бриф S1-43, Р10): `--unavailable <hex>[,<hex>…]`
//! (повторяется) — своя сторона рисует их по §8.6.6.4–§8.6.6.5 (`Options::unavailable`),
//! эталон gs не меняется (его пара — `-dMaxSpots=N`, `method/gs_maxspots.py`).

use std::collections::HashMap;
use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gsref::read::rows::PlaneHasher;
use gsref::side::{
    ByStandard, Mode, Refusal, RefusalKind, Side, SideConfig, Sink, Stop, Stopped, StreamEnd,
};
use gsref::{Annots, Device, Head, Input, PageBox, Recipe, Rendered, Rows};
use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_plates::{Equivalent, composite_row8};
use ifpdf_render::{
    Bits, ColorGs, ColorKind, Error, Options, Plates, Profiles, Rollback, SUBSTITUTE_ALIAS,
    SUBSTITUTE_CJK, SUBSTITUTE_FLAGS, Samples, Smooth, SmoothMask,
};

/// Ключ памяти видов: sha256 входа, страница, ключ рецепта.
type GateKey = ([u8; 32], u32, String);

/// Что повторный рендер в режиме gs берёт от рендера по стандарту: открыты ли прежние
/// ворота и виды S1-50 с кодом gs и счётом > 0.
#[derive(Clone, Copy, Debug, Default)]
struct GsRules {
    old: bool,
    kinds: ColorGs,
}

/// Сторона `pdfe`: профили рецепта — один набор на четыре суммы (связи умолчания
/// строятся раз на прогон); откат правил `PDFE_STAND_ROLLBACK` (бриф S1-39, Р6). Предел
/// памяти рендера — из ключа стенда `--side-memory` (бриф S1-36, Р8 (в), ревью Ж12); 0 —
/// умолчание библиотеки; потоков — ядра / `--jobs` (там же), 0 — умолчание библиотеки.
#[derive(Default)]
struct Pdfe {
    profiles: Mutex<Vec<([[u8; 32]; 4], Profiles)>>,
    rollback: Rollback,
    memory: AtomicU64,
    threads: AtomicUsize,
    /// Краски `--unavailable` (бриф S1-43, Р10).
    unavailable: Vec<Vec<u8>>,
    /// `PDFE_STAND_BPC=0`: рендеры без компенсации чёрной точки (бриф S1-50, посадка 1);
    /// умолчание — с ней, как gs.
    bpc_off: bool,
    /// `PDFE_STAND_KEEP_BLACK` (бриф S1-54 Ч1а); умолчание — выключено.
    keep_black: ifpdf_render::KeepBlack,
    /// `PDFE_STAND_HASHES`: файл строк хешей стороны (бриф S1-50, «Хеши стороны»).
    hashes: Option<Mutex<std::fs::File>>,
    /// Память видов рендера по стандарту для `render_gs_mode` (бриф S1-50, «Повторный
    /// рендер стенда»).
    gates: Mutex<HashMap<GateKey, GsRules>>,
}

impl Pdfe {
    /// Строка хешей стороны на рендер (`PDFE_STAND_HASHES`): ошибка записи — в stderr, рендер
    /// не отменяет.
    fn write_hash(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        gs_mode: bool,
        rendered: &Rendered,
        spent: &ifpdf_render::Spent,
    ) {
        if self.hashes.is_none() {
            return;
        }
        let mut all = Vec::with_capacity(rendered.plates.len() * 32);
        for plane in &rendered.plates {
            all.extend_from_slice(&gsref::plane_hash(
                rendered.width,
                rendered.height,
                rendered.bits,
                plane,
            ));
        }
        self.write_hash_line(input, page, recipe, gs_mode, &all, spent);
    }

    /// The line of [`Pdfe::write_hash`] from the plate hashes `all` (`gsref::plane_hash` of
    /// the plates in order, joined): the whole path hashes the page, the stream its rows
    /// (S1-75 P4c, E3).
    fn write_hash_line(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        gs_mode: bool,
        all: &[u8],
        spent: &ifpdf_render::Spent,
    ) {
        let Some(file) = &self.hashes else {
            return;
        };
        let line = format!(
            "{}\t{page}\t{}\t{}\t{}\t{}\n",
            gsref::hex(&input.sha256),
            recipe.key(),
            if gs_mode { "gs" } else { "std" },
            gsref::hex(&gsref::sha256(all)),
            color_counts(spent),
        );
        match file.lock() {
            Ok(mut file) => {
                if let Err(e) = file.write_all(line.as_bytes()) {
                    eprintln!("PDFE_STAND_HASHES: {e}");
                }
            }
            Err(_) => eprintln!("PDFE_STAND_HASHES: файл недоступен"),
        }
    }
}

impl Pdfe {
    /// Память видов рендера по стандарту: прежние ворота — любой вид ворот, кроме видов S1-50;
    /// виды S1-50 в воротах — только с кодом gs ([`ifpdf_render::gs_mode_gate`]).
    fn remember(&self, input: &Input, page: u32, recipe: &Recipe, by_standard: &ByStandard) {
        let mut rules = GsRules::default();
        for name in &by_standard.kinds {
            match ColorKind::from_name(name) {
                Some(kind) => rules.kinds = rules.kinds.with(kind),
                None => rules.old = true,
            }
        }
        if let Ok(mut gates) = self.gates.lock() {
            gates.insert((input.sha256, page, recipe.key()), rules);
        }
    }
}

/// Виды S1-50 со счётом > 0 — `имя:число` через запятую (все виды, в том числе без кода gs).
fn color_counts(spent: &ifpdf_render::Spent) -> String {
    ColorKind::ALL
        .into_iter()
        .zip(&spent.color_gs_differs)
        .filter(|(_, n)| **n > 0)
        .map(|(kind, n)| format!("{}:{n}", kind.name()))
        .collect::<Vec<_>>()
        .join(",")
}

impl Pdfe {
    fn profiles(&self, recipe: &gsref::Profiles) -> Result<Profiles, Refusal> {
        let files = [&recipe.gray, &recipe.rgb, &recipe.cmyk, &recipe.output];
        let key = files.map(|file| file.sha256);
        let mut cache = self
            .profiles
            .lock()
            .map_err(|_| failed("side.profiles", "кеш профилей недоступен"))?;
        if let Some((_, profiles)) = cache.iter().find(|(k, _)| *k == key) {
            return Ok(profiles.clone());
        }
        let mut bytes: Vec<Arc<[u8]>> = Vec::with_capacity(4);
        for file in files {
            let data = std::fs::read(&file.path)
                .map_err(|e| failed("side.profiles", format!("{}: {e}", file.path.display())))?;
            if gsref::sha256(&data) != file.sha256 {
                return Err(failed(
                    "side.profiles",
                    format!("{}: сумма не та, что в рецепте", file.path.display()),
                ));
            }
            bytes.push(Arc::from(data));
        }
        let [gray, rgb, cmyk, output]: [Arc<[u8]>; 4] = bytes
            .try_into()
            .map_err(|_| failed("side.profiles", "нужны четыре профиля"))?;
        let profiles = Profiles::new(gray, rgb, cmyk, output);
        cache.push((key, profiles.clone()));
        Ok(profiles)
    }
}

/// Композит `tiffsep` (бриф S1-16, Р10, Р14): строки C, M, Y, K из пластин 8 бит и их
/// эквивалентов. Без эквивалента у краски (только «черновик») или при 16 битах — нет.
fn composite(plates: &Plates) -> Option<gsref::Composite> {
    let width = plates.width as usize;
    let mut planes = Vec::with_capacity(plates.planes.len());
    for plane in &plates.planes {
        let (Samples::U8(samples), Some(equivalent)) = (&plane.samples, plane.equivalent) else {
            return None;
        };
        planes.push((samples.as_slice(), Equivalent(equivalent)));
    }
    let mut cmyk = vec![0u8; 4 * width * plates.height as usize];
    if width > 0 {
        let mut rows = Vec::with_capacity(planes.len());
        for (y, out) in cmyk.chunks_exact_mut(4 * width).enumerate() {
            rows.clear();
            for (samples, equivalent) in &planes {
                rows.push((samples.get(y * width..(y + 1) * width)?, *equivalent));
            }
            composite_row8(&rows, out);
        }
    }
    Some(gsref::Composite {
        width: plates.width,
        height: plates.height,
        cmyk,
        colors: Vec::new(),
    })
}

fn failed(reason: &str, detail: impl Into<String>) -> Refusal {
    Refusal {
        kind: RefusalKind::Failed,
        reason: reason.to_string(),
        detail: detail.into(),
    }
}

/// Маска «плавного цвета» рендера в виде `gsref`.
fn smooth_of(mask: &SmoothMask) -> gsref::Smooth {
    let mut out = gsref::Smooth::new(mask.width, mask.height);
    for (i, source) in mask.sources.iter().enumerate() {
        let (x, y) = (i as u32 % mask.width.max(1), i as u32 / mask.width.max(1));
        let source = match source {
            Some(Smooth::Interpolate) => Some(gsref::Source::Interpolate),
            Some(Smooth::Shade) => Some(gsref::Source::Shade),
            Some(Smooth::Patch) => Some(gsref::Source::Patch),
            _ => None,
        };
        if source.is_some() {
            out.set(x, y, source);
        }
    }
    out
}

impl Side for Pdfe {
    fn name(&self) -> String {
        "pdfe".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        self.side(input, page, recipe, false, None)
            .map(|(rendered, _, _)| rendered)
    }

    fn render_smooth(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>), Refusal> {
        self.side(input, page, recipe, true, None)
            .map(|(rendered, smooth, _)| (rendered, smooth))
    }

    fn render_standard(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>, ByStandard), Refusal> {
        self.side(input, page, recipe, true, None)
    }

    fn render_gs_mode(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Option<Result<(Rendered, Option<gsref::Smooth>), Refusal>> {
        let key = (input.sha256, page, recipe.key());
        let mut rules = self.take_gates(&key);
        if rules.is_none() {
            // Записи нет (`--resume`): сначала рендер по стандарту — он её кладёт.
            if let Err(e) = self.side(input, page, recipe, true, None) {
                return Some(Err(e));
            }
            rules = self.take_gates(&key);
        }
        let rules = match rules {
            Some(rules) => rules,
            None => return Some(Err(failed("side.gates", "нет памяти видов рендера"))),
        };
        Some(
            self.side(input, page, recipe, true, Some(rules))
                .map(|(rendered, smooth, _)| (rendered, smooth)),
        )
    }

    /// Подгонка gs под формат (`research/25` §24) — по геометрии страницы рендера
    /// (`Geometry::gs_media`): размер страницы P для эталона-двойника.
    fn gs_media(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<gsref::Media> {
        let bytes = std::fs::read(&input.path).ok()?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).ok()?;
        let page = doc.page(page as usize)?.ok()?;
        let mut options = Options::new(recipe.dpi);
        options.page_box = page_box(recipe.page_box);
        let [w, h] = ifpdf_render::geometry(&page, &options)
            .ok()?
            .value
            .gs_media?
            .page;
        gsref::Media::points(w, h)
    }

    /// Размер растра по геометрии рендера — до gs (бриф S1-36, Р8 (а)): по нему стенд
    /// выбирает кадр эталона и оценивает пик gs.
    fn page_pixels(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<(u32, u32)> {
        let bytes = std::fs::read(&input.path).ok()?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).ok()?;
        let page = doc.page(page as usize)?.ok()?;
        let mut options = Options::new(recipe.dpi);
        options.page_box = page_box(recipe.page_box);
        let geometry = ifpdf_render::geometry(&page, &options).ok()?.value;
        Some((geometry.width, geometry.height))
    }

    fn configure(&self, config: &SideConfig) {
        self.memory.store(config.memory, Ordering::Relaxed);
        self.threads.store(config.threads, Ordering::Relaxed);
    }

    /// The side renders plates in passes (S1-75 P4c, E3): `tiffsep` and `psdcmyk16` without
    /// antialiasing.
    fn streams(&self, recipe: &Recipe) -> bool {
        matches!(recipe.device, Device::Tiffsep | Device::Psdcmyk16) && recipe.aa == 1
    }

    /// The page in passes ([`ifpdf_render::render_rows_masked`]) into `sink` (S1-75 P4c, E3).
    /// [`Mode::Gs`] renders by the remembered kinds of the standard render, as
    /// [`Side::render_gs_mode`]; without a record (`--resume`) a standard stream into no
    /// sink leaves it first. The record stays for a repeat of the gs stream.
    fn render_stream(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        mode: Mode,
        repeat: bool,
        sink: &mut dyn Sink,
    ) -> Option<Result<StreamEnd, Stopped>> {
        if !self.streams(recipe) {
            return None;
        }
        let gs = match mode {
            Mode::Standard => None,
            Mode::Gs => {
                let key = (input.sha256, page, recipe.key());
                let mut rules = self.gates_of(&key);
                if rules.is_none() {
                    if let Err(stopped) =
                        self.stream(input, page, recipe, None, false, &mut Discard)
                    {
                        return Some(Err(stopped));
                    }
                    rules = self.gates_of(&key);
                }
                match rules {
                    Some(rules) => Some(rules),
                    None => {
                        return Some(Err(Stopped::Refused(failed(
                            "side.gates",
                            "no remembered kinds of the standard render",
                        ))));
                    }
                }
            }
        };
        Some(self.stream(input, page, recipe, gs, repeat, sink))
    }

    /// Откат правил S1-39 — в заголовок итогов и в `report.json` (ревью диффа посадки 1
    /// S1-36, Ж2): продолжение `--resume` с другим откатом — ошибка.
    fn settings(&self) -> Vec<(String, String)> {
        let names = self.rollback.stand_names();
        let mut settings = match names.is_empty() {
            true => Vec::new(),
            false => vec![("rollback".into(), names.join(","))],
        };
        // Бриф S1-50, посадка 1: `PDFE_STAND_BPC`.
        let bpc = if self.bpc_off { "0" } else { "1" };
        settings.push(("bpc".into(), bpc.into()));
        // Бриф S1-54 Ч1а: `PDFE_STAND_KEEP_BLACK`.
        settings.push(("keep_black".into(), keep_black_name(self.keep_black).into()));
        settings
    }
}

fn page_box(page_box: PageBox) -> BoxKind {
    match page_box {
        PageBox::Media => BoxKind::Media,
        PageBox::Crop => BoxKind::Crop,
        PageBox::Trim => BoxKind::Trim,
        PageBox::Bleed => BoxKind::Bleed,
        PageBox::Art => BoxKind::Art,
    }
}

impl Pdfe {
    /// Запись памяти видов (забирается).
    fn take_gates(&self, key: &GateKey) -> Option<GsRules> {
        self.gates.lock().ok()?.remove(key)
    }

    /// Рендер страницы по рецепту; `smooth` — вести маску «плавного цвета», `gs` — режим gs
    /// повторного рендера (`Options::gs_mode` и набор видов), `None` — по стандарту: тогда
    /// рендер кладёт память видов. Третье — счёт «по стандарту» ([`gate`]).
    fn side(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        smooth: bool,
        gs: Option<GsRules>,
    ) -> Result<(Rendered, Option<gsref::Smooth>, ByStandard), Refusal> {
        let gs_mode = gs.is_some();
        let bits = match recipe.device {
            Device::Tiffsep => Bits::Eight,
            Device::Psdcmyk16 => Bits::Sixteen,
            _ => return Err(failed("side.kind", "своя сторона даёт только пластины")),
        };
        if recipe.aa != 1 {
            return Err(failed("side.aa", "сглаживания нет (R11)"));
        }
        let Some(profiles) = &recipe.profiles else {
            return Err(failed(
                "side.profiles",
                "профилей gs у движка нет: нужен --profiles (crates/ifpdf-color/profiles/gsref.txt)",
            ));
        };
        let profiles = self.profiles(profiles)?;
        let bytes = std::fs::read(&input.path).map_err(|e| failed("side.io", e.to_string()))?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default())
            .map_err(|e| failed(e.kind.code(), e.message))?;
        let page_number = page;
        let page = match doc.page(page as usize) {
            Some(Ok(page)) => page,
            Some(Err(e)) => return Err(failed(e.kind.code(), e.message)),
            None => return Err(failed("side.page", format!("нет страницы {page}"))),
        };
        let mut options = Options::new(recipe.dpi);
        options.bits = bits;
        options.page_box = page_box(recipe.page_box);
        options.annotations = recipe.annots == Annots::Print;
        options.profiles = profiles;
        options.smooth_mask = smooth;
        let rules = gs.unwrap_or_default();
        options.gs_mode = rules.old;
        options.color_gs = rules.kinds;
        options.rollback = self.rollback;
        // Сравнение с gs — в настройке gs (бриф S1-50, посадка 1, «Инфраструктура» (б)),
        // если `PDFE_STAND_BPC` не выключил компенсацию.
        options.bpc = !self.bpc_off;
        options.keep_black = self.keep_black;
        options.unavailable = self.unavailable.clone();
        let memory = self.memory.load(Ordering::Relaxed);
        if memory > 0 {
            options.limits.memory = memory;
        }
        let threads = self.threads.load(Ordering::Relaxed);
        if threads > 0 {
            options.threads = threads;
        }
        match render_assembled(&doc, &page, &options) {
            Ok(rendered) => {
                let mask = rendered.smooth.as_ref().map(smooth_of);
                let by_standard = gate(&rendered);
                let spent = rendered.spent;
                if !gs_mode {
                    self.remember(input, page_number, recipe, &by_standard);
                }
                let plates = rendered.plates;
                let composite = match recipe.device {
                    Device::Tiffsep => composite(&plates),
                    _ => None,
                };
                let ink = |samples: Samples| match samples {
                    Samples::U8(v) => gsref::Samples::U8(v),
                    Samples::U16(v) => gsref::Samples::U16(v),
                };
                let mut planes: Vec<gsref::Plane> = plates
                    .planes
                    .into_iter()
                    .map(|plane| gsref::Plane {
                        name: plane.name.as_bytes().to_vec(),
                        ink: ink(plane.samples),
                    })
                    .collect();
                // `psdcmyk16`: свободные места — копии общего буфера, если в нём краска
                // (безымянный канал без краски `gsref` пропускает).
                if recipe.device == Device::Psdcmyk16
                    && let Some(shared) = plates.shared
                {
                    let shared = ink(shared);
                    if !shared.is_blank() {
                        for _ in 0..plates.free {
                            planes.push(gsref::Plane {
                                name: Vec::new(),
                                ink: shared.clone(),
                            });
                        }
                    }
                }
                let rendered = Rendered {
                    width: plates.width,
                    height: plates.height,
                    bits: match plates.bits {
                        Bits::Eight => gsref::Bits::Eight,
                        Bits::Sixteen => gsref::Bits::Sixteen,
                    },
                    plates: planes,
                    rgb: None,
                    composite,
                };
                self.write_hash(input, page_number, recipe, gs_mode, &rendered, &spent);
                Ok((rendered, mask, by_standard))
            }
            Err(Error::NotReady(missing)) => {
                let list: Vec<String> = missing
                    .iter()
                    .map(|m| {
                        let names: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
                        if m.kinds.is_empty() {
                            format!("{}: {}", m.task, names.join(", "))
                        } else {
                            format!("{}: {} ({})", m.task, names.join(", "), m.kinds.join("; "))
                        }
                    })
                    .collect();
                Err(Refusal {
                    kind: RefusalKind::NotReady,
                    reason: list.join("; "),
                    detail: String::new(),
                })
            }
            Err(e) => Err(failed(e.code(), e.to_string())),
        }
    }
}

impl Pdfe {
    /// Render options of a page by the recipe (whole path and stream alike): `smooth`, the
    /// mask of "smooth colour"; `gs`, the rules of the repeated render in the gs mode.
    fn options(
        &self,
        recipe: &Recipe,
        smooth: bool,
        gs: Option<GsRules>,
    ) -> Result<Options, Refusal> {
        let bits = match recipe.device {
            Device::Tiffsep => Bits::Eight,
            Device::Psdcmyk16 => Bits::Sixteen,
            _ => return Err(failed("side.kind", "своя сторона даёт только пластины")),
        };
        if recipe.aa != 1 {
            return Err(failed("side.aa", "сглаживания нет (R11)"));
        }
        let Some(profiles) = &recipe.profiles else {
            return Err(failed(
                "side.profiles",
                "профилей gs у движка нет: нужен --profiles (crates/ifpdf-color/profiles/gsref.txt)",
            ));
        };
        let profiles = self.profiles(profiles)?;
        let mut options = Options::new(recipe.dpi);
        options.bits = bits;
        options.page_box = page_box(recipe.page_box);
        options.annotations = recipe.annots == Annots::Print;
        options.profiles = profiles;
        options.smooth_mask = smooth;
        let rules = gs.unwrap_or_default();
        options.gs_mode = rules.old;
        options.color_gs = rules.kinds;
        options.rollback = self.rollback;
        // Сравнение с gs — в настройке gs (бриф S1-50, посадка 1, «Инфраструктура» (б)),
        // если `PDFE_STAND_BPC` не выключил компенсацию.
        options.bpc = !self.bpc_off;
        options.keep_black = self.keep_black;
        options.unavailable = self.unavailable.clone();
        let memory = self.memory.load(Ordering::Relaxed);
        if memory > 0 {
            options.limits.memory = memory;
        }
        let threads = self.threads.load(Ordering::Relaxed);
        if threads > 0 {
            options.threads = threads;
        }
        Ok(options)
    }
}

/// A render error as a refusal of the side: not ready, with the list by tasks; any other,
/// by its code.
fn refusal(error: Error) -> Refusal {
    match error {
        Error::NotReady(missing) => {
            let list: Vec<String> = missing
                .iter()
                .map(|m| {
                    let names: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
                    if m.kinds.is_empty() {
                        format!("{}: {}", m.task, names.join(", "))
                    } else {
                        format!("{}: {} ({})", m.task, names.join(", "), m.kinds.join("; "))
                    }
                })
                .collect();
            Refusal {
                kind: RefusalKind::NotReady,
                reason: list.join("; "),
                detail: String::new(),
            }
        }
        e => failed(e.code(), e.to_string()),
    }
}

/// A sink that takes nothing: a standard stream run only for its remembered kinds.
struct Discard;

impl Sink for Discard {
    fn head(&mut self, _: Head) -> Result<(), Stop> {
        Ok(())
    }

    fn rows(&mut self, _: u32, _: &Rows<'_>) -> Result<(), Stop> {
        Ok(())
    }
}

impl Pdfe {
    /// The record of remembered kinds, left in place (a gs stream may be repeated).
    fn gates_of(&self, key: &GateKey) -> Option<GsRules> {
        self.gates.lock().ok()?.get(key).copied()
    }

    /// The page in passes into `sink` (S1-75 P4c, E3): the head at the first pass, then per
    /// pass the rows of the plates as [`Pdfe::side`] builds them, the composite of `tiffsep`
    /// by [`composite`] and the mask by [`smooth_of`]. `psdcmyk16`: the free slots (unnamed
    /// plates, copies of the shared buffer) go whenever the pass has the buffer;
    /// [`StreamEnd::shared_ink`] says whether it had ink. Without `repeat`: the standard
    /// render remembers its kinds, and the `PDFE_STAND_HASHES` line is written after the
    /// stream ends, without unnamed plates when the buffer had no ink: the line of the
    /// whole path.
    fn stream(
        &self,
        input: &Input,
        page_number: u32,
        recipe: &Recipe,
        gs: Option<GsRules>,
        repeat: bool,
        sink: &mut dyn Sink,
    ) -> Result<StreamEnd, Stopped> {
        let gs_mode = gs.is_some();
        let options = self.options(recipe, true, gs).map_err(Stopped::Refused)?;
        let refused = |reason: &str, detail: String| Stopped::Refused(failed(reason, detail));
        let bytes = std::fs::read(&input.path).map_err(|e| refused("side.io", e.to_string()))?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default())
            .map_err(|e| refused(e.kind.code(), e.message))?;
        let page = match doc.page(page_number as usize) {
            Some(Ok(page)) => page,
            Some(Err(e)) => return Err(refused(e.kind.code(), e.message)),
            None => return Err(refused("side.page", format!("нет страницы {page_number}"))),
        };
        let height = ifpdf_render::geometry(&page, &options)
            .map_err(|e| Stopped::Refused(refusal(e)))?
            .value
            .height;
        let hashing = self.hashes.is_some() && !repeat;
        let mut flow = Flow {
            sink,
            height,
            tiffsep: recipe.device == Device::Tiffsep,
            psd: recipe.device == Device::Psdcmyk16,
            hashing,
            head: None,
            hashers: Vec::new(),
            shared_ink: false,
            stopped: false,
            fault: None,
        };
        let result = {
            let mut push = |y0: u32, rows: Plates, mask: Option<SmoothMask>| {
                flow.push(y0, rows, mask)
                    .map_err(|()| Error::Options("stream stopped".into()))
            };
            ifpdf_render::render_rows_masked(&doc, &page, &options, &mut push)
        };
        let rendered = match result {
            Ok(rendered) => rendered,
            Err(_) if flow.stopped => return Err(Stopped::Sink),
            Err(e) => {
                return Err(match flow.fault.take() {
                    Some(fault) => refused("side.stream", fault),
                    None => Stopped::Refused(refusal(e)),
                });
            }
        };
        // A page without a pass: the head alone.
        if flow.head.is_none() {
            let mut plates = rendered.plates.clone();
            plates.height = 0;
            flow.push(
                0,
                plates,
                options.smooth_mask.then(|| SmoothMask {
                    width: rendered.plates.width,
                    height: 0,
                    sources: Vec::new(),
                }),
            )
            .map_err(|()| Stopped::Sink)?;
        }
        let by_standard = gate(&rendered);
        let shared_ink = flow.shared_ink;
        if !repeat {
            if !gs_mode {
                self.remember(input, page_number, recipe, &by_standard);
            }
            if hashing {
                let named = rendered.plates.planes.len();
                let mut all = Vec::with_capacity(flow.hashers.len() * 32);
                for (index, hasher) in flow.hashers.into_iter().enumerate() {
                    if index < named || shared_ink {
                        all.extend_from_slice(&hasher.finish());
                    }
                }
                self.write_hash_line(input, page_number, recipe, gs_mode, &all, &rendered.spent);
            }
        }
        Ok(StreamEnd {
            by_standard: if gs_mode {
                ByStandard::default()
            } else {
                by_standard
            },
            shared_ink,
        })
    }
}

/// State of a side stream ([`Pdfe::stream`]) between the passes.
struct Flow<'a> {
    sink: &'a mut dyn Sink,
    /// Page height: the head carries it before the last pass.
    height: u32,
    tiffsep: bool,
    psd: bool,
    /// Plate hashes for the `PDFE_STAND_HASHES` line are kept.
    hashing: bool,
    /// What the head said: unnamed plates, composite, mask.
    head: Option<(usize, bool, bool)>,
    hashers: Vec<PlaneHasher>,
    shared_ink: bool,
    /// The sink returned `Err`.
    stopped: bool,
    /// A pass differs from the head.
    fault: Option<String>,
}

impl Flow<'_> {
    /// Rows of a pass to the sink; `Err`: the stream stops (`stopped` or `fault` says why).
    fn push(&mut self, y0: u32, rows: Plates, mask: Option<SmoothMask>) -> Result<(), ()> {
        let bits = match rows.bits {
            Bits::Eight => gsref::Bits::Eight,
            Bits::Sixteen => gsref::Bits::Sixteen,
        };
        let unnamed = match (self.psd, &rows.shared) {
            (true, Some(_)) => rows.free,
            _ => 0,
        };
        let composite = match self.tiffsep {
            true => composite(&rows),
            false => None,
        };
        let mask = mask.as_ref().map(smooth_of);
        let said = (unnamed, composite.is_some(), mask.is_some());
        match self.head {
            None => {
                let mut names: Vec<Vec<u8>> = rows
                    .planes
                    .iter()
                    .map(|plane| plane.name.as_bytes().to_vec())
                    .collect();
                names.extend(std::iter::repeat_n(Vec::new(), unnamed));
                if self.hashing {
                    self.hashers = names
                        .iter()
                        .map(|name| PlaneHasher::new(name, rows.width, self.height, bits))
                        .collect();
                }
                self.head = Some(said);
                let head = Head {
                    width: rows.width,
                    height: self.height,
                    bits,
                    names,
                    composite: said.1,
                    mask: said.2,
                };
                if self.sink.head(head).is_err() {
                    self.stopped = true;
                    return Err(());
                }
            }
            Some(head) if head != said => {
                self.fault = Some(format!(
                    "rows from {y0}: unnamed plates, composite, mask {said:?}, the head said {head:?}"
                ));
                return Err(());
            }
            Some(_) => {}
        }
        if rows.height == 0 {
            return Ok(());
        }
        let ink = |samples: Samples| match samples {
            Samples::U8(v) => gsref::Samples::U8(v),
            Samples::U16(v) => gsref::Samples::U16(v),
        };
        let mut plates: Vec<gsref::Samples> = rows
            .planes
            .into_iter()
            .map(|plane| ink(plane.samples))
            .collect();
        if unnamed > 0
            && let Some(shared) = rows.shared
        {
            let shared = ink(shared);
            self.shared_ink |= !shared.is_blank();
            plates.extend(std::iter::repeat_n(shared, unnamed));
        }
        for (hasher, plate) in self.hashers.iter_mut().zip(&plates) {
            hasher.update(plate);
        }
        let pushed = self.sink.rows(
            y0,
            &Rows {
                rows: rows.height,
                plates: &plates,
                composite: composite.as_ref().map(|c| c.cmyk.as_slice()),
                mask: mask.as_ref().map(|m| m.sources.as_slice()),
            },
        );
        if pushed.is_err() {
            self.stopped = true;
            return Err(());
        }
        Ok(())
    }
}

/// Ворота режима gs (S1-24; бриф S1-39, Р6): [`ifpdf_render::gs_mode_gate`] — обводки по
/// стандарту (вид `stroke`), ошибки gs О1–О12 (бриф S1-30, Р4; О12 — бриф S1-40) и записи
/// `pdf.by_standard` видов [`ifpdf_render::GS_MODE_RECORDS`]; прочие записи — нет. Записи
/// `pdf.by_standard` компоновщика в [`ifpdf_render::GS_MODE_RECORDS`] не входят: его счёт
/// берётся из `Spent`, не из записей.
fn gate(rendered: &ifpdf_render::Rendered) -> ByStandard {
    let (count, kinds) = ifpdf_render::gs_mode_gate(rendered);
    // Подстановка невстроенного простого шрифта вне карты (бриф S1-41, Р6): заметки шрифта
    // «… не встроен — подставлен F по флагам …» и «… по псевдониму gs …» — строка отчёта
    // «текст подстановкой», ворот и итога не меняет.
    let substituted = rendered
        .warnings
        .iter()
        .filter(|w| {
            w.code == "pdf.content"
                && w.text.contains("is not embedded: substituted with")
                && (w.text.contains(SUBSTITUTE_FLAGS) || w.text.contains(SUBSTITUTE_ALIAS))
        })
        .count() as u64;
    // Подстановка невстроенного CID-шрифта (бриф S1-41, Р8): имена из заметок шрифта и байты
    // того же TTF, которым рисовал движок, — для эталона-двойника.
    let suffix = format!(" is not embedded: {SUBSTITUTE_CJK}");
    let mut cid_fonts: Vec<String> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content")
        .filter_map(|w| {
            w.text
                .strip_prefix("CID font /")?
                .strip_suffix(suffix.as_str())
                .map(str::to_string)
        })
        .collect();
    cid_fonts.sort();
    cid_fonts.dedup();
    let cid_font = match cid_fonts.is_empty() {
        true => None,
        false => ifpdf_font::cjk::bytes().ok(),
    };
    ByStandard {
        count,
        kinds: kinds.into_iter().map(String::from).collect(),
        substituted,
        cid_font,
        cid_fonts,
        symbol_fonts: symbol_fonts(rendered),
    }
}

/// Символьная подстановка невстроенных `Symbol` и `ZapfDingbats` (бриф S1-74, П2, Р2):
/// заметка шрифта «шрифт /N не встроен — подставлен F … (класс 2)», F — файл
/// `ifpdf_content::substitute::SYMBOLIC`. Имя карты — из той же таблицы, байты — из
/// `ifpdf_font::fontmap::SYMBOLIC_FILES`; список без повторов, в порядке таблицы: от
/// порядка зависит ключ двойника.
fn symbol_fonts(rendered: &ifpdf_render::Rendered) -> Vec<gsref::fonts::SymbolFont> {
    let tails: Vec<&str> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content" && w.text.starts_with("font /"))
        .filter_map(|w| w.text.rsplit_once(" is not embedded: substituted with "))
        .map(|(_, tail)| tail)
        .collect();
    symbolic()
        .iter()
        .filter(|(file, _)| {
            tails.iter().any(|tail| {
                tail.strip_prefix(file)
                    .is_some_and(|rest| rest.starts_with([' ', ',']))
            })
        })
        .map(|(_, font)| font.clone())
        .collect()
}

/// Таблица символьной подстановки: файл и шрифт карты двойника (байты — один `Arc` на
/// процесс).
fn symbolic() -> &'static [(&'static str, gsref::fonts::SymbolFont)] {
    static TABLE: OnceLock<Vec<(&'static str, gsref::fonts::SymbolFont)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        ifpdf_content::substitute::SYMBOLIC
            .iter()
            .filter_map(|&(name, file)| {
                let name = std::str::from_utf8(name).ok()?;
                let (_, bytes) = ifpdf_font::fontmap::SYMBOLIC_FILES
                    .iter()
                    .find(|(f, _)| *f == file)?;
                Some((file, gsref::fonts::SymbolFont::new(name, Arc::from(*bytes))))
            })
            .collect()
    })
}

/// Своя сторона полосами и проходами (бриф S1-36, шаг 12): потоковый рендер
/// [`ifpdf_render::render_rows_masked`] по плану `limits.memory` (`--side-memory`), строки
/// проходов собираются в пластины страницы — сверке с gs нужна вся страница. With
/// `smooth_mask` the page is one pass (`pass_rows` above any page height; S1-75 P4c, "Whole
/// path"): the whole path renders as before the mask went by passes.
fn render_assembled(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &Options,
) -> Result<ifpdf_render::Rendered, Error> {
    let mut options = options.clone();
    if options.smooth_mask {
        options.pass_rows = u32::MAX;
    }
    let mut parts: Vec<Plates> = Vec::new();
    let mut masks: Vec<SmoothMask> = Vec::new();
    let mut sink = |_: u32, rows: Plates, mask: Option<SmoothMask>| {
        parts.push(rows);
        masks.extend(mask);
        Ok(())
    };
    let mut rendered = ifpdf_render::render_rows_masked(doc, page, &options, &mut sink)?;
    let append = |all: &mut Samples, rows: &Samples| match (all, rows) {
        (Samples::U8(all), Samples::U8(rows)) => all.extend_from_slice(rows),
        (Samples::U16(all), Samples::U16(rows)) => all.extend_from_slice(rows),
        _ => {}
    };
    for part in &parts {
        for (plane, rows) in rendered.plates.planes.iter_mut().zip(&part.planes) {
            append(&mut plane.samples, &rows.samples);
        }
        if let (Some(all), Some(rows)) = (&mut rendered.plates.shared, &part.shared) {
            append(all, rows);
        }
    }
    // The masks of the passes, joined in row order.
    if let Some(first) = masks.first() {
        rendered.smooth = Some(SmoothMask {
            width: first.width,
            height: masks.iter().map(|mask| mask.height).sum(),
            sources: masks
                .iter()
                .flat_map(|mask| mask.sources.iter().copied())
                .collect(),
        });
    }
    Ok(rendered)
}

fn main() -> ExitCode {
    // Откат правил S1-39 на стенде (Р6): неизвестное имя — ошибка запуска.
    let rollback = match std::env::var("PDFE_STAND_ROLLBACK") {
        Ok(names) => match Rollback::from_stand(&names) {
            Ok(rollback) => rollback,
            Err(e) => {
                eprintln!("PDFE_STAND_ROLLBACK: {e}");
                return ExitCode::from(2);
            }
        },
        Err(std::env::VarError::NotPresent) => Rollback::default(),
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("PDFE_STAND_ROLLBACK: не UTF-8");
            return ExitCode::from(2);
        }
    };
    // Компенсация чёрной точки стороны (бриф S1-50, посадка 1): 0 или 1, умолчание 1.
    let bpc_off = match std::env::var("PDFE_STAND_BPC").as_deref() {
        Ok("0") => true,
        Ok("1") | Err(std::env::VarError::NotPresent) => false,
        Ok(other) => {
            eprintln!("PDFE_STAND_BPC: «{other}» — ждали 0 или 1");
            return ExitCode::from(2);
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("PDFE_STAND_BPC: не UTF-8");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "render_stand: компенсация чёрной точки (PDFE_STAND_BPC) — {}",
        if bpc_off { "нет" } else { "да" }
    );
    // «Сохранять чёрный» стороны (бриф S1-54 Ч1а): без ключа — выключено.
    let keep_black = match std::env::var("PDFE_STAND_KEEP_BLACK").as_deref() {
        Err(std::env::VarError::NotPresent) => ifpdf_render::KeepBlack::OFF,
        Ok(value) => match keep_black_of(value) {
            Some(keep) => keep,
            None => {
                eprintln!(
                    "PDFE_STAND_KEEP_BLACK: «{value}» — ждали одно из: {}",
                    KEEP_BLACK_MODES.map(|(name, _)| name).join(", ")
                );
                return ExitCode::from(2);
            }
        },
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("PDFE_STAND_KEEP_BLACK: не UTF-8");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "render_stand: сохранять чёрный (PDFE_STAND_KEEP_BLACK) — {}",
        keep_black_name(keep_black)
    );
    let names = rollback.stand_names();
    eprintln!(
        "render_stand: откат правил (PDFE_STAND_ROLLBACK) — {}",
        if names.is_empty() {
            "нет".to_string()
        } else {
            names.join(", ")
        }
    );
    let (args, unavailable) = match keys(std::env::args().skip(1).collect()) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("--unavailable: {e}");
            return ExitCode::from(2);
        }
    };
    if !unavailable.is_empty() {
        eprintln!(
            "render_stand: красок нет на устройстве (--unavailable) — {}",
            unavailable.len()
        );
    }
    // Хеши стороны (бриф S1-50, «Хеши стороны»): файл дописывается.
    let hashes = match std::env::var_os("PDFE_STAND_HASHES") {
        Some(path) => match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            Ok(file) => {
                eprintln!(
                    "render_stand: хеши стороны (PDFE_STAND_HASHES) — {}",
                    std::path::Path::new(&path).display()
                );
                Some(Mutex::new(file))
            }
            Err(e) => {
                eprintln!("PDFE_STAND_HASHES: {e}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let side = Pdfe {
        rollback,
        unavailable,
        bpc_off,
        keep_black,
        hashes,
        ..Pdfe::default()
    };
    ExitCode::from(gsref::cli::main(&args, &[&side]))
}

/// Аргументы для `gsref` и краски `--unavailable`.
type Keys = (Vec<String>, Vec<Vec<u8>>);

/// Ключ `--unavailable <hex>[,<hex>…]` из аргументов: остальные — для `gsref` (ключ
/// псевдонимов `--alias` снят с эталоном — бриф S1-51, «Д1»).
fn keys(args: Vec<String>) -> Result<Keys, String> {
    let mut rest = Vec::with_capacity(args.len());
    let mut unavailable = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--unavailable" {
            let value = args.next().ok_or("нет значения <hex>[,<hex>…]")?;
            for name in value.split(',') {
                unavailable.push(hex(name)?);
            }
            continue;
        }
        rest.push(arg);
    }
    Ok((rest, unavailable))
}

fn hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err(format!("{text}: нечётная длина"));
    }
    (0..text.len())
        .step_by(2)
        .map(|at| {
            text.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| format!("{text}: не шестнадцатеричная запись"))
        })
        .collect()
}

/// Modes of `PDFE_STAND_KEEP_BLACK` (brief S1-54 Ч1а, Ч1б): the value and the option.
const KEEP_BLACK_MODES: [(&str, ifpdf_render::KeepBlack); 7] = [
    ("cmyk:Pure", keep_cmyk(ifpdf_render::KeepCmyk::Pure)),
    ("cmyk:KOnly", keep_cmyk(ifpdf_render::KeepCmyk::KOnly)),
    (
        "cmyk:LcmsKOnly",
        keep_cmyk(ifpdf_render::KeepCmyk::LcmsKOnly),
    ),
    (
        "cmyk:LcmsKPlane",
        keep_cmyk(ifpdf_render::KeepCmyk::LcmsKPlane),
    ),
    (
        "gray:Pure",
        ifpdf_render::KeepBlack {
            gray: ifpdf_render::KeepGray::Pure,
            ..ifpdf_render::KeepBlack::OFF
        },
    ),
    (
        "gray:KOnly",
        ifpdf_render::KeepBlack {
            gray: ifpdf_render::KeepGray::KOnly,
            ..ifpdf_render::KeepBlack::OFF
        },
    ),
    (
        "rgb:Pure",
        ifpdf_render::KeepBlack {
            rgb: ifpdf_render::KeepRgb::Pure,
            ..ifpdf_render::KeepBlack::OFF
        },
    ),
];

const fn keep_cmyk(cmyk: ifpdf_render::KeepCmyk) -> ifpdf_render::KeepBlack {
    ifpdf_render::KeepBlack {
        cmyk,
        ..ifpdf_render::KeepBlack::OFF
    }
}

/// Значение `PDFE_STAND_KEEP_BLACK`.
fn keep_black_of(value: &str) -> Option<ifpdf_render::KeepBlack> {
    KEEP_BLACK_MODES
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(_, keep)| *keep)
}

/// Имя режима для `settings()` и stderr: `off` или значение ключа.
fn keep_black_name(keep: ifpdf_render::KeepBlack) -> &'static str {
    KEEP_BLACK_MODES
        .iter()
        .find(|(_, mode)| *mode == keep)
        .map_or("off", |(name, _)| name)
}
