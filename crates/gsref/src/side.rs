//! Сравниваемая сторона (бриф, Р7): цветопроба движка (`if-pdf-engine -difPDFProof`, бриф
//! S1-47, П5а; до неё — превью бинарника продукта, до S1-21 — Hayro) или готовые файлы в
//! формате `dir` (Р6).
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::classes::stream::{Head, Rows};
use crate::inks::{self, PROCESS};
use crate::read::{self, PngImage, ReadError, ReadErrorKind};
use crate::recipe::{Annots, Device, PageBox};
use crate::smooth::Smooth;
use crate::{Bits, Composite, Input, Plane, Recipe, Rendered, Samples, hex};

/// Сравниваемая сторона: рендер страницы по рецепту.
pub trait Side: Sync {
    fn name(&self) -> String;
    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal>;

    /// Рендер с маской «плавного цвета» (бриф S1-19, Р12): маска — в размер растра.
    /// По умолчанию маски нет: сравнение — как у `compare`.
    fn render_smooth(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<Smooth>), Refusal> {
        self.render(input, page, recipe)
            .map(|rendered| (rendered, None))
    }

    /// Рендер с маской и счётом «по стандарту» ([`ByStandard`]): объекты, нарисованные по
    /// стандарту там, где gs иначе (S1-24, «стандарт сильнее gs»), — те, у которых есть
    /// правило режима gs (бриф S1-39, Р6), и их виды. Счёт больше 0 у страницы, не равной
    /// эталону, ведёт к сверке рендера в режиме gs ([`Side::render_gs_mode`]). По
    /// умолчанию — 0, без видов.
    fn render_standard(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<Smooth>, ByStandard), Refusal> {
        self.render_smooth(input, page, recipe)
            .map(|(rendered, smooth)| (rendered, smooth, ByStandard::default()))
    }

    /// Рендер в режиме gs (S1-24, ревью диффа шагов 4–5, п. 2): там, где сторона рисует
    /// по стандарту, а gs иначе, — правило gs. Итог «по стандарту»
    /// ([`crate::Verdict::Standard`]) — только если этот рендер побайтно равен эталону;
    /// иначе — итог его сравнения. `None` — режима у стороны нет (по умолчанию).
    fn render_gs_mode(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Option<Result<(Rendered, Option<Smooth>), Refusal>> {
        let _ = (input, page, recipe);
        None
    }

    /// Размер страницы P, которую gs подгоняет под формат своей таблицы, а сторона —
    /// нет (`docs/research/25_gs_text_rules.md` §24; ISO 32000-1 табл. 30, §14.11.2). У
    /// страницы, не равной эталону, стенд строит эталон-двойник — тот же рецепт с
    /// [`crate::Recipe::media`] = P, где gs не подгоняет: равен рендеру стороны — итог «по
    /// стандарту», иначе — итог сравнения с двойником. `None` — подгонки нет (по
    /// умолчанию).
    fn gs_media(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<crate::Media> {
        let _ = (input, page, recipe);
        None
    }

    /// Размер растра страницы в пикселях по геометрии стороны — до gs (бриф S1-36, Р8 (а),
    /// ревью Ж11): по нему стенд выбирает кадр эталона и оценивает пик gs. `None` — сторона
    /// не знает (по умолчанию): кадр — по dpi.
    fn page_pixels(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<(u32, u32)> {
        let _ = (input, page, recipe);
        None
    }

    /// Настройки стороны из ключей стенда (бриф S1-36, Р8 (в)): предел памяти рендера.
    /// По умолчанию сторона их не берёт.
    fn configure(&self, config: &SideConfig) {
        let _ = config;
    }

    /// Свои настройки стороны, меняющие итог (откат правил `PDFE_STAND_ROLLBACK`, бриф
    /// S1-39, Р6): «имя → значение» в заголовок построчных итогов и в `report.json` (ревью
    /// диффа посадки 1 S1-36, Ж2). По умолчанию — нет.
    fn settings(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The side renders `recipe` in passes ([`Side::render_stream`]) and the stand reads the
    /// reference by rows (S1-75-P4b, E1). By default it does not: the stand compares whole
    /// pages.
    fn streams(&self, recipe: &Recipe) -> bool {
        let _ = recipe;
        false
    }

    /// Render a page in passes into `sink` (S1-75-P4b, E3): [`Sink::head`] first, then per
    /// pass [`Sink::rows`] in row order with the plates, the 8-bit composite (`tiffsep`) and
    /// the mask. An `Err` of the sink stops the render: [`Stopped::Sink`]. `repeat`: a
    /// re-comparison of the same page (no remembered output). [`Mode::Standard`] renders as
    /// [`Side::render_standard`], [`Mode::Gs`] as [`Side::render_gs_mode`]. `None`: no
    /// stream in this mode (the default).
    fn render_stream(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        mode: Mode,
        repeat: bool,
        sink: &mut dyn Sink,
    ) -> Option<Result<StreamEnd, Stopped>> {
        let _ = (input, page, recipe, mode, repeat, sink);
        None
    }
}

/// What a side stream renders (S1-75-P4b, E3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// By the standard: the mask and the "by standard" count.
    Standard,
    /// By the rules of the gs mode.
    Gs,
}

/// The sink stopped the stream; the reason stays with the sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stop;

/// Receiver of a side stream ([`Side::render_stream`]).
pub trait Sink {
    /// Width, height, bits and plate names in plate order; the first call.
    fn head(&mut self, head: Head) -> Result<(), Stop>;
    /// Rows `y0..y0 + rows.rows` of the plates, the composite and the mask.
    fn rows(&mut self, y0: u32, rows: &Rows<'_>) -> Result<(), Stop>;
}

/// End of a side stream.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StreamEnd {
    /// The "by standard" count ([`Mode::Standard`]; default in [`Mode::Gs`]).
    pub by_standard: ByStandard,
    /// `psdcmyk16`: the shared free-slot buffer had ink. With unnamed plates in the head
    /// and no ink the stand repeats the comparison without them (E3).
    pub shared_ink: bool,
}

/// Why a side stream ended early.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Stopped {
    Refused(Refusal),
    /// The sink returned `Err`.
    Sink,
}

/// Push a whole page into `sink` in passes of `passes()` rows (at least 1): the stream of a
/// side that renders whole pages.
pub fn push_whole(
    rendered: &Rendered,
    smooth: Option<&Smooth>,
    passes: &mut dyn FnMut() -> u32,
    sink: &mut dyn Sink,
) -> Result<(), Stop> {
    sink.head(Head {
        width: rendered.width,
        height: rendered.height,
        bits: rendered.bits,
        names: rendered.plates.iter().map(|p| p.name.clone()).collect(),
        composite: rendered.composite.is_some(),
        mask: smooth.is_some(),
    })?;
    let w = rendered.width as usize;
    let mut y = 0;
    while y < rendered.height {
        let n = passes().clamp(1, rendered.height - y);
        let (a, b) = (y as usize * w, (y + n) as usize * w);
        let plates: Vec<Samples> = rendered
            .plates
            .iter()
            .map(|p| match &p.ink {
                Samples::U8(v) => Samples::U8(v.get(a..b).unwrap_or_default().to_vec()),
                Samples::U16(v) => Samples::U16(v.get(a..b).unwrap_or_default().to_vec()),
            })
            .collect();
        let rows = Rows {
            rows: n,
            plates: &plates,
            composite: rendered
                .composite
                .as_ref()
                .map(|c| c.cmyk.get(a * 4..b * 4).unwrap_or_default()),
            mask: smooth.map(|m| m.sources.get(a..b).unwrap_or_default()),
        };
        sink.rows(y, &rows)?;
        y += n;
    }
    Ok(())
}

/// Настройки стороны из ключей стенда.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SideConfig {
    /// Предел памяти рендера стороны, байт (`--side-memory`).
    pub memory: u64,
    /// Потоков рендера стороны: ядра / `--jobs`, не меньше 1 (бриф S1-36, Р8 (в)). Выход
    /// от него не зависит.
    pub threads: usize,
}

/// Счёт «по стандарту» стороны ([`Side::render_standard`]; S1-24, бриф S1-39, Р6): ворота
/// сверки в режиме gs.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ByStandard {
    /// Объектов, нарисованных по стандарту там, где gs иначе, у видов с правилом режима
    /// gs; 0 — ворот нет.
    pub count: u64,
    /// Виды, открывшие ворота, короткими кодами стороны (`stroke`, …): в отчёт у итога
    /// «по стандарту» ([`crate::run::DpiResult::gate`]).
    pub kinds: Vec<String>,
    /// Заметок рендера о подстановке невстроенного простого шрифта вне карты — по флагам
    /// или псевдониму gs (бриф S1-41, Р6; заметки схлопываются по тексту, их число на
    /// странице ограничено): строка отчёта «текст подстановкой»; итог не меняет. 0 — нет
    /// или сторона не считает.
    pub substituted: u64,
    /// Байты TTF, которым сторона подставила невстроенный CID-шрифт на странице (бриф
    /// S1-41, Р8): у страницы, не равной эталону, стенд строит эталон-двойник — gs с тем
    /// же TTF (`-sCIDFSubstFont`); равен рендеру стороны — итог «по решению». `None` —
    /// подстановки CID не было или сторона её не ведёт.
    pub cid_font: Option<Arc<[u8]>>,
    /// Имена подставленных CID-шрифтов (без `/`) — в отчёт у итога «по решению».
    pub cid_fonts: Vec<String>,
    /// Символьные шрифты, которыми сторона подставила невстроенные `Symbol` и
    /// `ZapfDingbats` на странице (бриф S1-74, П2, Р2): имя карты и байты той же программы
    /// Type 1, без повторов. У страницы, не равной эталону, стенд строит эталон-двойник — gs
    /// с этими программами в карте ([`crate::Recipe::symbol_fonts`]); равен — итог «по
    /// решению». Пусто — подстановки не было или сторона её не ведёт.
    pub symbol_fonts: Vec<crate::fonts::SymbolFont>,
}

/// Отказ стороны.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refusal {
    pub kind: RefusalKind,
    /// Код (`side.kind`, `preview.limit`…) или причина «не умеем».
    pub reason: String,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefusalKind {
    /// Неготовое по решению 2026-11-27 («Страница с тем, чего рендер ещё не умеет»).
    NotReady,
    Failed,
}

fn failed(reason: &str, detail: impl Into<String>) -> Refusal {
    Refusal {
        kind: RefusalKind::Failed,
        reason: reason.to_string(),
        detail: detail.into(),
    }
}

fn from_read(error: ReadError) -> Refusal {
    let reason = match error.kind {
        ReadErrorKind::Alpha => "side.alpha",
        ReadErrorKind::Limit => "side.limit",
        ReadErrorKind::Unsupported => "side.format",
        ReadErrorKind::Unreadable => "side.unreadable",
    };
    failed(reason, error.message)
}

/// Растр RGB из PNG стороны.
fn rgb_rendered(image: PngImage) -> Result<Rendered, Refusal> {
    image
        .into_rgb()
        .ok_or_else(|| failed("side.format", "PNG стороны серый, а нужен RGB"))
}

// ---------- preview ----------

/// Цветопроба движка через его бинарник (бриф S1-47, П5а, Р8): `if-pdf-engine -q
/// -sDEVICE=png16m -difPDFProof -dFirstPage=N -dLastPage=N -r<dpi> [-dUse<Box>Box]
/// [-dShowAnnots=false] -dTextAlphaBits=<aa> -dGraphicsAlphaBits=<aa> -o p.png <вход>`.
/// Цветопроба даёт RGB: рецепт — `png16m` (с `simulate` или без: наложение симулируется
/// всегда) и профили набора (она переводит цвет встроенным набором движка — те же файлы,
/// что `crates/pdfe-color/profiles/gsref.txt`). Отказ `render.not_ready` — «не умеем» с
/// текстом отказа, прочие — отказ стороны с кодом.
pub struct Preview {
    /// Бинарник `if-pdf-engine`.
    pub engine: PathBuf,
    /// Папка для временных папок вызова (`<кеш>/tmp`).
    pub scratch: PathBuf,
    pub timeout: Duration,
    pub max_pixels: u64,
    counter: AtomicU64,
}

impl Preview {
    pub fn new(engine: PathBuf, scratch: PathBuf, timeout: Duration, max_pixels: u64) -> Self {
        Self {
            engine,
            scratch,
            timeout,
            max_pixels,
            counter: AtomicU64::new(0),
        }
    }

    /// Аргументы движка по рецепту и странице, вход — последним: `-dUse<Box>Box` — при
    /// любом боксе, кроме `media`; `-dShowAnnots=false` — при `annots none`; оба AlphaBits —
    /// всегда, значение `aa` рецепта (умолчание зависит от устройства).
    pub fn args(page: u32, recipe: &Recipe, input: &Path) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = vec![
            "-q".into(),
            "-sDEVICE=png16m".into(),
            "-difPDFProof".into(),
            format!("-dFirstPage={page}").into(),
            format!("-dLastPage={page}").into(),
            format!("-r{}", recipe.dpi).into(),
        ];
        let page_box = match recipe.page_box {
            PageBox::Media => None,
            PageBox::Crop => Some("Crop"),
            PageBox::Trim => Some("Trim"),
            PageBox::Bleed => Some("Bleed"),
            PageBox::Art => Some("Art"),
        };
        if let Some(name) = page_box {
            args.push(format!("-dUse{name}Box").into());
        }
        if recipe.annots == Annots::None {
            args.push("-dShowAnnots=false".into());
        }
        args.push(format!("-dTextAlphaBits={}", recipe.aa).into());
        args.push(format!("-dGraphicsAlphaBits={}", recipe.aa).into());
        args.extend(["-o".into(), "p.png".into(), input.as_os_str().to_owned()]);
        args
    }

    /// Команда вызова в папке `dir`: движок и вход — абсолютные (пути списка бывают
    /// относительными), рабочая папка — `dir` (в имени вывода нет `%`), без `GS_OPTIONS` и
    /// `GS_DEVICE` (движок их читает); stdin пуст, stdout и stderr — в файлы `dir/stdout`,
    /// `dir/stderr` (канал без вычитки подвесил бы вызов). PNG — `dir/p.png`.
    pub fn command(
        engine: &Path,
        input: &Path,
        page: u32,
        recipe: &Recipe,
        dir: &Path,
    ) -> std::io::Result<Command> {
        let engine = std::path::absolute(engine)?;
        let input = std::path::absolute(input)?;
        let mut command = Command::new(engine);
        command
            .args(Self::args(page, recipe, &input))
            .current_dir(dir)
            .env_remove("GS_OPTIONS")
            .env_remove("GS_DEVICE")
            .stdin(Stdio::null())
            .stdout(File::create(dir.join("stdout"))?)
            .stderr(File::create(dir.join("stderr"))?);
        Ok(command)
    }

    /// Отказ по последней строке stderr движка `Error: <код>: <текст>`: `render.not_ready`
    /// — «не умеем» с текстом, прочие — отказ стороны с кодом; строки нет — `side.exit`.
    /// Из текста «не умеем» снят префикс `<вход>: page N: ` вызова (`input` — вход, как его
    /// получил движок): отчёт группирует «не умеем» по причине, как у стороны `dir`.
    pub fn refusal(stderr: &str, status: &str, input: &Path, page: u32) -> Refusal {
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
        let parsed = last
            .and_then(|l| l.strip_prefix("Error: "))
            .and_then(|l| l.split_once(": "));
        match parsed {
            Some(("render.not_ready", text)) => {
                let prefix = format!("{}: page {page}: ", input.display());
                Refusal {
                    kind: RefusalKind::NotReady,
                    reason: text.strip_prefix(&prefix).unwrap_or(text).to_string(),
                    detail: String::new(),
                }
            }
            Some((code, text)) => failed(code, format!("if-pdf-engine: {status}: {text}")),
            None => failed("side.exit", format!("if-pdf-engine: {status}")),
        }
    }

    fn call(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        tmp: &Path,
    ) -> Result<Rendered, Refusal> {
        let io = |e: std::io::Error| failed("side.io", e.to_string());
        let mut command =
            Self::command(&self.engine, &input.path, page, recipe, tmp).map_err(io)?;
        let path = std::path::absolute(&input.path).map_err(io)?;
        let started = Instant::now();
        let mut child = command
            .spawn()
            .map_err(|e| failed("side.io", format!("{}: {e}", self.engine.display())))?;
        let status = crate::gs::wait(&mut child, started, self.timeout)
            .map_err(io)?
            .ok_or_else(|| failed("side.timeout", "if-pdf-engine не уложился в таймаут"))?;
        if !status.success() {
            let text = fs::read_to_string(tmp.join("stderr")).unwrap_or_default();
            return Err(Self::refusal(&text, &status.to_string(), &path, page));
        }
        let bytes = fs::read(tmp.join("p.png")).map_err(io)?;
        rgb_rendered(read::png(&bytes, self.max_pixels).map_err(from_read)?)
    }
}

impl Side for Preview {
    fn name(&self) -> String {
        "preview".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        if recipe.device != Device::Png16m {
            return Err(failed(
                "side.kind",
                "цветопроба `if-pdf-engine -difPDFProof` даёт RGB: нужен рецепт png16m",
            ));
        }
        if recipe.profiles.is_none() {
            return Err(failed(
                "side.profiles",
                "цветопроба `if-pdf-engine -difPDFProof` переводит цвет набором движка: нужен \
                 рецепт с профилями (--profiles crates/pdfe-color/profiles/gsref.txt)",
            ));
        }
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .scratch
            .join(format!("{}-preview-{n}", std::process::id()));
        fs::create_dir_all(&self.scratch)
            .and_then(|()| crate::cache::fresh_dir(&tmp))
            .map_err(|e| failed("side.io", e.to_string()))?;
        let result = self.call(input, page, recipe, &tmp);
        let _ = fs::remove_dir_all(&tmp);
        result
    }
}

// ---------- dir ----------

/// Готовые файлы: `<корень>/<sha256 входа>/p<N>-<ключ рецепта>/`. Процессные —
/// `p(Cyan).tif` … `p(Black).tif`, плашки — `s<k>(<имя>).tif|png`, RGB — `p.png`,
/// композит CMYK 8 бит — `p.tif` (бриф S1-16, Р14).
/// Файл `NOT_READY` — «не умеем», его текст — причина.
pub struct DirSide {
    pub root: PathBuf,
    pub max_pixels: u64,
}

impl DirSide {
    pub fn page_dir(&self, input: &Input, page: u32, recipe: &Recipe) -> PathBuf {
        self.root
            .join(hex(&input.sha256))
            .join(format!("p{page}-{}", recipe.key()))
    }
}

enum Entry {
    Process(usize),
    Spot(u64, Vec<u8>),
    Rgb,
    Composite,
}

/// Разбор имени файла стороны `dir`.
fn entry(name: &[u8]) -> Option<(Entry, &'static str)> {
    if name == b"p.png" {
        return Some((Entry::Rgb, "png"));
    }
    if name == b"p.tif" {
        return Some((Entry::Composite, "tif"));
    }
    let (stem, ext) = if let Some(stem) = name.strip_suffix(b".tif") {
        (stem, "tif")
    } else if let Some(stem) = name.strip_suffix(b".png") {
        (stem, "png")
    } else {
        (name.strip_suffix(b".psd")?, "psd")
    };
    let inner = stem.strip_suffix(b")")?;
    if let Some(process) = inner.strip_prefix(b"p(") {
        let k = PROCESS.iter().position(|p| *p == process)?;
        return Some((Entry::Process(k), ext));
    }
    let rest = inner.strip_prefix(b"s")?;
    let open = rest.iter().position(|&b| b == b'(')?;
    let number = std::str::from_utf8(rest.get(..open)?).ok()?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let k = number.parse().ok()?;
    let encoded = rest.get(open + 1..)?;
    Some((Entry::Spot(k, inks::decode(encoded)), ext))
}

impl Side for DirSide {
    fn name(&self) -> String {
        "dir".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        let dir = self.page_dir(input, page, recipe);
        if !dir.is_dir() {
            return Err(failed("side.missing", format!("нет {}", dir.display())));
        }
        let not_ready = dir.join("NOT_READY");
        if not_ready.exists() {
            let text = fs::read_to_string(&not_ready).unwrap_or_default();
            return Err(Refusal {
                kind: RefusalKind::NotReady,
                reason: text.trim().to_string(),
                detail: String::new(),
            });
        }
        let io = |e: std::io::Error| failed("side.io", e.to_string());
        let mut process: Vec<(usize, Plane)> = Vec::new();
        let mut spots: Vec<(u64, Plane)> = Vec::new();
        let mut rgb = None;
        let mut composite = None;
        let mut size = None;
        let mut bits = None;
        let mut names = Vec::new();
        let mut listing: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(io)?
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<_, _>>()
            .map_err(io)?;
        listing.sort();
        for path in listing {
            let file_name = path
                .file_name()
                .map(|n| n.as_encoded_bytes().to_vec())
                .unwrap_or_default();
            let (kind, ext) = entry(&file_name).ok_or_else(|| {
                failed(
                    "side.format",
                    format!("файл {}", String::from_utf8_lossy(&file_name)),
                )
            })?;
            let bytes = fs::read(&path).map_err(io)?;
            if let Entry::Composite = kind {
                // Композит — всегда 8 бит: разрядность пластин он не задаёт.
                let (width, height, cmyk) =
                    read::tiff_composite(&bytes, self.max_pixels).map_err(from_read)?;
                if *size.get_or_insert((width, height)) != (width, height) {
                    return Err(failed("side.format", "файлы стороны разного размера"));
                }
                composite = Some(Composite {
                    width,
                    height,
                    cmyk,
                    colors: Vec::new(),
                });
                continue;
            }
            let rendered = match (&kind, ext) {
                (Entry::Rgb, _) => {
                    rgb_rendered(read::png(&bytes, self.max_pixels).map_err(from_read)?)?
                }
                (_, "tif") => {
                    let gray = read::tiff(&bytes, self.max_pixels).map_err(from_read)?;
                    single(gray.width, gray.height, gray.ink)
                }
                (_, "png") => match read::png(&bytes, self.max_pixels).map_err(from_read)? {
                    PngImage::Gray(gray) => single(gray.width, gray.height, gray.ink),
                    PngImage::Rgb { .. } => {
                        return Err(failed("side.format", "пластина в цветном PNG"));
                    }
                },
                _ => {
                    return Err(failed(
                        "side.format",
                        "PSD не бывает одной пластиной: читатель PSD — только CMYK",
                    ));
                }
            };
            if *size.get_or_insert((rendered.width, rendered.height))
                != (rendered.width, rendered.height)
            {
                return Err(failed("side.format", "файлы стороны разного размера"));
            }
            if *bits.get_or_insert(rendered.bits) != rendered.bits {
                return Err(failed("side.bits", "файлы стороны разной разрядности"));
            }
            match kind {
                Entry::Rgb => rgb = rendered.rgb,
                Entry::Composite => {}
                Entry::Process(k) => {
                    let name = PROCESS.get(k).map(|p| p.to_vec()).unwrap_or_default();
                    for plane in rendered.plates {
                        names.push(name.clone());
                        process.push((
                            k,
                            Plane {
                                name: name.clone(),
                                ink: plane.ink,
                            },
                        ));
                    }
                }
                Entry::Spot(k, name) => {
                    for plane in rendered.plates {
                        names.push(name.clone());
                        spots.push((
                            k,
                            Plane {
                                name: name.clone(),
                                ink: plane.ink,
                            },
                        ));
                    }
                }
            }
        }
        // Отказ — только при побайтно равных именах: `p(Black)` и `s1(BLACK)`, `s1(Die)` и
        // `s2(DIE)` — разные файлы и на томе без учёта регистра (ревью диффа, решение
        // координатора 3). Сверка без учёта регистра — только для имён файлов gs.
        names.sort();
        if names
            .windows(2)
            .any(|pair| matches!(pair, [a, b] if a == b))
        {
            return Err(failed("side.names", "два имени пластин побайтно равны"));
        }
        let (width, height) = size.ok_or_else(|| failed("side.format", "нет файлов"))?;
        process.sort_by_key(|(k, _)| *k);
        spots.sort_by_key(|(k, _)| *k);
        Ok(Rendered {
            width,
            height,
            bits: bits.unwrap_or(Bits::Eight),
            plates: process
                .into_iter()
                .map(|(_, plane)| plane)
                .chain(spots.into_iter().map(|(_, p)| p))
                .collect(),
            rgb,
            composite,
        })
    }
}

fn single(width: u32, height: u32, ink: Samples) -> Rendered {
    Rendered {
        width,
        height,
        bits: ink.bits(),
        plates: vec![Plane {
            name: Vec::new(),
            ink,
        }],
        rgb: None,
        composite: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names() {
        assert!(matches!(
            entry(b"p(Cyan).tif"),
            Some((Entry::Process(0), "tif"))
        ));
        assert!(matches!(
            entry(b"p(Black).png"),
            Some((Entry::Process(3), "png"))
        ));
        assert!(entry(b"p(cyan).tif").is_none());
        assert!(matches!(entry(b"p.png"), Some((Entry::Rgb, _))));
        match entry(b"s12(a%2Fb (x)).tif") {
            Some((Entry::Spot(12, name), "tif")) => assert_eq!(name, b"a/b (x)"),
            _ => panic!(),
        }
        assert!(entry(b"s(Die).tif").is_none());
        assert!(entry(b"sx(Die).tif").is_none());
        assert!(entry(b"other.txt").is_none());
        assert!(matches!(entry(b"p.tif"), Some((Entry::Composite, "tif"))));
    }

    #[test]
    fn dir_side_reads_composite() {
        let root = std::env::temp_dir().join(format!("gsref-dircomp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let side = DirSide {
            root: root.clone(),
            max_pixels: 1 << 20,
        };
        let input = Input {
            path: PathBuf::from("/x.pdf"),
            label: None,
            sha256: [2; 32],
            tags: Vec::new(),
        };
        let recipe = Recipe::new(Device::Tiffsep, 72);
        let dir = side.page_dir(&input, 1, &recipe);
        fs::create_dir_all(&dir).unwrap();
        plate_file(&dir, "p(Black).tif", 9);
        let without = side.render(&input, 1, &recipe).unwrap();
        assert_eq!(without.composite, None);
        let cmyk = [1, 2, 3, 4, 5, 6, 7, 8];
        let file = crate::read::tests::write_composite(false, 2, 1, true, 1, &cmyk, &[]);
        fs::write(dir.join("p.tif"), file).unwrap();
        let with = side.render(&input, 1, &recipe).unwrap();
        let composite = with.composite.expect("композит p.tif");
        assert_eq!((composite.width, composite.height), (2, 1));
        assert_eq!(composite.cmyk, cmyk);
        assert_eq!(with.plates, without.plates);
        // Композит другого размера — `side.format`.
        let wide = crate::read::tests::write_composite(false, 3, 1, false, 1, &[0; 12], &[]);
        fs::write(dir.join("p.tif"), wide).unwrap();
        assert_eq!(
            side.render(&input, 1, &recipe).unwrap_err().reason,
            "side.format"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    fn plate_file(dir: &Path, name: &str, ink: u8) {
        let spec = crate::read::tests::TiffSpec {
            big: false,
            width: 2,
            height: 1,
            bits: 8,
            photometric: 1,
            lzw: false,
            rows_per_strip: 1,
        };
        let data = crate::read::tests::write_tiff(spec, &[u16::from(255 - ink), 255]);
        fs::write(dir.join(name), data).unwrap();
    }

    #[test]
    fn dir_side_reads_plates_and_refuses_twins() {
        let root = std::env::temp_dir().join(format!("gsref-dirside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let side = DirSide {
            root: root.clone(),
            max_pixels: 1 << 20,
        };
        let input = Input {
            path: PathBuf::from("/x.pdf"),
            label: None,
            sha256: [1; 32],
            tags: Vec::new(),
        };
        let recipe = Recipe::new(Device::Tiffsep, 72);
        let missing = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(
            (missing.kind, missing.reason.as_str()),
            (RefusalKind::Failed, "side.missing")
        );
        let dir = side.page_dir(&input, 1, &recipe);
        fs::create_dir_all(&dir).unwrap();
        for (name, ink) in [
            ("p(Black).tif", 200),
            ("p(Cyan).tif", 10),
            ("s2(Die%2F1).tif", 5),
            ("s1(Varnish).tif", 7),
        ] {
            plate_file(&dir, name, ink);
        }
        let rendered = side.render(&input, 1, &recipe).unwrap();
        let names: Vec<&[u8]> = rendered.plates.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(names, [b"Cyan".as_slice(), b"Black", b"Varnish", b"Die/1"]);
        assert_eq!(rendered.plates[1].ink, Samples::U8(vec![200, 0]));
        // `Varnish` и `VARNISH`, `Black` и `BLACK` — разные файлы, имена законны.
        plate_file(&dir, "s3(VARNISH).tif", 1);
        plate_file(&dir, "s4(BLACK).tif", 2);
        let cased = side.render(&input, 1, &recipe).unwrap();
        assert_eq!(cased.plates.len(), 6);
        // Побайтно равные имена — отказ `side.names`.
        plate_file(&dir, "s5(Varnish).tif", 3);
        let twins = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(twins.reason, "side.names");
        fs::remove_file(dir.join("s5(Varnish).tif")).unwrap();
        plate_file(&dir, "s5(Black).tif", 3);
        let process_twin = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(process_twin.reason, "side.names");
        fs::write(dir.join("NOT_READY"), "прозрачность — R10\n").unwrap();
        let not_ready = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(not_ready.kind, RefusalKind::NotReady);
        assert_eq!(not_ready.reason, "прозрачность — R10");
        fs::remove_dir_all(&root).unwrap();
    }
}
