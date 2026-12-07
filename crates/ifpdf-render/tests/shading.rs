//! A3 S1-19: шейдинги типов 2 и 3 с gs. Хеши пластин эталона — `tests/shading.tsv`
//! (строка на случай × устройство × разрешение, как `synthetic.tsv` S1-14).
//!
//! - `hashes` — везде, без gs: свой рендер против файла.
//! - `with_gs` — на macOS: эталон gs (рецепт стенда с профилями `gsref.txt`) против
//!   файла и своего рендера; пересчёт файла — `PDFE_RENDER_REGEN=1`.
//! - `built_as_described` — на macOS: gs по командной строке описателя (`research/26`,
//!   «Источники») даёт `sha` строки §17 (проверка постройки, Р15).
//! - `PDFE_SHADE_ONLY=<подстрока>` — только случаи с подстрокой в имени (отладка).
//! - Проверка A2 S1-36 (`common::render_with`): полный набор высот полос (1, 2, 3, 7, 64,
//!   случайная) и проходы — у всех заданий случаев [`full_a2`] (первый случай с каждым
//!   признаком [`A2_FEATURES`]), у прочих — полосы по 7 строк на задания первого
//!   разрешения без «черновика» при 8 и 16 битах; вход с теми же настройками проверяется
//!   один раз на процесс — наибольшей из запрошенных глубин ([`render_case`]).
//! - Список известных расхождений `tests/shading_known.tsv` — [`KNOWN_DEFAULT`],
//!   `PDFE_SHADE_KNOWN=1|0`; правила — [`settle`].

#[path = "shading/branches.rs"]
mod branches;
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[path = "shading/families.rs"]
mod families;
#[path = "shading/mesh_families.rs"]
mod mesh_families;
#[path = "shading/meshes.rs"]
mod meshes;
#[path = "shading/random_r11.rs"]
mod random_r11;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Expect};
use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/shading.tsv");
const HINT: &str = "пересчёт: PDFE_RENDER_REGEN=1 cargo test -p ifpdf-render --test shading";
const KNOWN_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/shading_known.tsv");

/// Включён ли по умолчанию список известных расхождений типов 2 и 3 (`KNOWN_FILE`). Пока
/// Илья не решил, сажать ли часть 2 с остатком (ответ координатора на `stop.md` c90860ac,
/// п. 5), — нет: A3 требует совпадения всех заданий. `PDFE_SHADE_KNOWN=1` включает
/// список, `PDFE_SHADE_KNOWN=0` выключает; другое значение — ошибка.
const KNOWN_DEFAULT: bool = false;

/// Задание A3: случай, устройство, разрешение.
type Key = (String, String, u32);

/// Итог сверки задания: `differs` — свой рендер разошёлся с эталоном (только это и прощает
/// список известных), `own` — хеш своего рендера, `other` — прочие ошибки (вход, эталон,
/// рендер, ожидание).
struct Verdict {
    key: Key,
    differs: Option<String>,
    own: Option<String>,
    other: Vec<String>,
}

impl Verdict {
    fn new(job: &Job<'_>) -> Verdict {
        let (name, device, dpi) = job.key();
        Verdict {
            key: (name, device.to_string(), dpi),
            differs: None,
            own: None,
            other: Vec::new(),
        }
    }
}

/// Список известных расхождений: задание → хеш своего рендера на момент посадки.
type Known = BTreeMap<Key, String>;

/// Строки списка известных расхождений: случай, устройство, dpi, причина, свой хеш.
fn read_known(text: &str) -> Known {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [name, device, dpi, _why, own] = cols[..] else {
                panic!("строка shading_known.tsv: {line}")
            };
            let key = (name.to_string(), device.to_string(), dpi.parse().unwrap());
            (key, own.to_string())
        })
        .collect()
}

/// Список известных расхождений, если он включён (`KNOWN_DEFAULT`, `PDFE_SHADE_KNOWN`).
fn known() -> Option<Known> {
    known_switch(std::env::var("PDFE_SHADE_KNOWN"))
        .unwrap()
        .then(|| read_known(&fs::read_to_string(KNOWN_FILE).unwrap()))
}

/// Значение `PDFE_SHADE_KNOWN`: «1» — включён, «0» — выключен, нет — [`KNOWN_DEFAULT`],
/// другое — ошибка.
fn known_switch(value: Result<String, std::env::VarError>) -> Result<bool, String> {
    match value {
        Ok(v) if v == "1" => Ok(true),
        Ok(v) if v == "0" => Ok(false),
        Err(std::env::VarError::NotPresent) => Ok(KNOWN_DEFAULT),
        other => Err(format!("PDFE_SHADE_KNOWN: ждали 1 или 0, вышло {other:?}")),
    }
}

/// Ошибки A3 по заданиям (строка на задание) с учётом списка известных `known`:
/// расхождение из списка прощается, только если свой хеш равен записанному, иначе —
/// ошибка «изменилось»; не из списка — ошибка; задание из списка, которое сошлось, — тоже
/// ошибка (строку убрать: список только пустеет по мере охоты); при `whole` (без
/// `PDFE_SHADE_ONLY`) строка списка без задания — ошибка. Второе — число прощённых.
fn settle(verdicts: &[Verdict], known: Option<&Known>, whole: bool) -> (Vec<String>, usize) {
    let mut errors = Vec::new();
    let mut forgiven = 0;
    for v in verdicts {
        let listed = known.and_then(|k| k.get(&v.key));
        let mut parts = v.other.clone();
        match (&v.differs, listed) {
            (Some(_), Some(own)) if v.own.as_ref() == Some(own) => forgiven += 1,
            (Some(d), Some(own)) => parts.push(format!(
                "известное расхождение изменилось: {d}; свой {}, в shading_known.tsv {own}",
                v.own.as_deref().unwrap_or("-")
            )),
            (Some(d), None) => parts.push(d.clone()),
            (None, Some(_)) if v.other.is_empty() => parts
                .push("известное расхождение сошлось — убрать строку из shading_known.tsv".into()),
            _ => {}
        }
        if !parts.is_empty() {
            let (name, device, dpi) = &v.key;
            errors.push(format!("{name} {device} {dpi}: {}", parts.join("; ")));
        }
    }
    if whole && let Some(known) = known {
        let seen: BTreeSet<&Key> = verdicts.iter().map(|v| &v.key).collect();
        for (name, device, dpi) in known.keys().filter(|k| !seen.contains(k)) {
            errors.push(format!(
                "{name} {device} {dpi}: строка shading_known.tsv без задания"
            ));
        }
    }
    (errors, forgiven)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
    const ALL: [Device; 2] = [Device::Tiffsep, Device::Psd16];

    fn name(self) -> &'static str {
        match self {
            Device::Tiffsep => "tiffsep",
            Device::Psd16 => "psdcmyk16",
        }
    }
}

struct Job<'a> {
    case: &'a Case,
    device: Device,
    dpi: u32,
    /// Задание «черновика» (`Case::draft`): рендер с `draft`, сверка с gs.
    draft: bool,
    /// Глубина проверки A2 рендеров задания ([`full_a2`]).
    a2: A2,
}

impl Job<'_> {
    fn key(&self) -> (String, &'static str, u32) {
        let name = if self.draft {
            format!("{}:draft", self.case.name)
        } else {
            self.case.name.clone()
        };
        (name, self.device.name(), self.dpi)
    }

    /// Отказ при 16 битах вместо ожидания случая (`Case::sixteen`).
    fn sixteen(&self) -> Option<&'static str> {
        if self.draft || self.device != Device::Psd16 {
            return None;
        }
        self.case.sixteen
    }

    /// Метка ожидаемого отказа обычного режима: 16 бит (`Case::sixteen`) или
    /// `Expect::NotReady`.
    fn not_ready(&self) -> Option<&'static str> {
        if self.draft {
            return None;
        }
        self.sixteen().or(self.case.expect.not_ready())
    }

    fn options(&self) -> Options {
        let mut o = common::gs_options(self.dpi);
        o.draft = self.draft;
        o.bits = match self.device {
            Device::Tiffsep => Bits::Eight,
            Device::Psd16 => Bits::Sixteen,
        };
        // Имена (а) в наборе — только средство (146–148, оттенки и тоны `branches.rs`,
        // S1-50 Ц5а).
        o.unavailable = common::names_means();
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let device = match self.device {
            Device::Tiffsep => gsref::Device::Tiffsep,
            Device::Psd16 => gsref::Device::Psdcmyk16,
        };
        let mut r = gsref::Recipe::new(device, self.dpi);
        r.profiles = Some(Set::Gsref.recipe());
        r
    }
}

fn selected() -> Vec<Case> {
    let only = std::env::var("PDFE_SHADE_ONLY").ok();
    all_cases()
        .into_iter()
        .filter(|c| only.as_ref().is_none_or(|o| c.name.contains(o.as_str())))
        .collect()
}

/// Все случаи A3: §17 типов 2 и 3, семейства, §17 типов 1, 4–7.
fn all_cases() -> Vec<Case> {
    cases::all()
        .into_iter()
        .chain(families::all())
        .chain(meshes::research26())
        .chain(mesh_families::all())
        .chain(meshes::review())
        // Ветки Р11 (S1-28).
        .chain(branches::all())
        // Начало узора-шейдинга (бриф S1-73 П1, Т3).
        .chain(cases::starts())
        // Текст узором-шейдингом (бриф S1-73 П2, шаг 1).
        .chain(cases::text_patterns())
        // Fill and stroke with a shading part in the implicit group (brief S1-85, check 2).
        .chain(cases::fill_strokes())
        .collect()
}

/// Cases rendered at every resolution of [`Case::dpis`] (S1-81-P4, step (e)); every other case
/// only at its first resolution, with its A2 depth. The cases whose gs rows changed at 150,
/// 300 or 600 dpi while their 72 dpi rows did not (`pdf-e` history of `shading.tsv`,
/// `f8be8bbdd` and `9d2b5f81a`; `docs/tasks/S1-81-P4/measurements.md`), then one case per
/// shading type and per mechanism that reads the device pixel size: type 1 (`ф-000`), type 2
/// with a sampled function and `Extend` (`os-002`), type 3 with `Extend` (`r-002`), type 4
/// (`с-000`), type 5 (`с-001`; types 6 and 7 — the first list: patch subdivision), smoothness
/// `/SM` (`р11-ф-р1`), the draft path (`os-041`).
const ALL_DPIS: [&str; 18] = [
    "с-002",
    "с-007",
    "с-010",
    "с-018",
    "с-022",
    "с-026",
    "с-030",
    "с-042",
    "с-055",
    "цс-003",
    "цс-011",
    "ф-000",
    "os-002",
    "r-002",
    "с-000",
    "с-001",
    "р11-ф-р1",
    "os-041",
];

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    // Выбор — по всем случаям, а не по отобранным `PDFE_SHADE_ONLY`: у случая одна
    // глубина при любом отборе.
    static FULL: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    let names = FULL.get_or_init(|| {
        let all = all_cases();
        all.iter()
            .zip(full_a2(&all))
            .filter(|(_, full)| *full)
            .map(|(case, _)| case.name.clone())
            .collect()
    });
    for case in cases {
        let full = names.contains(&case.name);
        for device in Device::ALL {
            for (i, &dpi) in case.dpis.iter().enumerate() {
                if i > 0 && !ALL_DPIS.contains(&case.name.as_str()) {
                    continue;
                }
                for draft in [false, true] {
                    if !draft || case.draft {
                        // Прочие случаи — одна высота полосы на задание первого разрешения
                        // без «черновика» у 8 и у 16 бит: два задания случая.
                        let a2 = match (full, i == 0 && !draft) {
                            (true, _) => A2::Full,
                            (false, true) => A2::Light,
                            (false, false) => A2::Off,
                        };
                        jobs.push(Job {
                            case,
                            device,
                            dpi,
                            draft,
                            a2,
                        });
                    }
                }
            }
        }
    }
    jobs
}

fn read_file() -> BTreeMap<(String, String, u32), (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, device, dpi, sha256, size, hash] = cols[..] else {
            panic!("строка shading.tsv: {line}")
        };
        rows.insert(
            (name.to_string(), device.to_string(), dpi.parse().unwrap()),
            (sha256.to_string(), size.to_string(), hash.to_string()),
        );
    }
    rows
}

/// Маска «плавного цвета» стороны в виде `gsref`.
fn smooth_of(rendered: &ifpdf_render::Rendered) -> Option<gsref::Smooth> {
    let mask = rendered.smooth.as_ref()?;
    let mut out = gsref::Smooth::new(mask.width, mask.height);
    for (i, source) in mask.sources.iter().enumerate() {
        let source = match source {
            Some(ifpdf_render::Smooth::Shade) => gsref::Source::Shade,
            Some(ifpdf_render::Smooth::Patch) => gsref::Source::Patch,
            Some(ifpdf_render::Smooth::Interpolate) => gsref::Source::Interpolate,
            _ => continue,
        };
        let (x, y) = (i as u32 % mask.width.max(1), i as u32 / mask.width.max(1));
        out.set(x, y, Some(source));
    }
    Some(out)
}

/// Хеш маски «плавного цвета»: источник на пиксель по строкам (0 — вне маски).
fn mask_hash(rendered: &ifpdf_render::Rendered) -> String {
    let Some(mask) = rendered.smooth.as_ref() else {
        return "-".into();
    };
    let bytes: Vec<u8> = mask
        .sources
        .iter()
        .map(|s| match s {
            None => 0,
            Some(ifpdf_render::Smooth::Shade) => 1,
            Some(ifpdf_render::Smooth::Patch) => 2,
            Some(_) => 3,
        })
        .collect();
    gsref::hex(&gsref::sha256(&bytes))
}

/// Свой итог «плавного цвета»: рендер с маской и рендер двойника.
fn own_smooth(
    job: &Job<'_>,
    twin: &[u8],
) -> Result<(ifpdf_render::Rendered, ifpdf_render::Rendered), String> {
    own_smooth_with(job, twin, &job.options())
}

/// [`own_smooth`] с параметрами `base` (строка варианта — с видом в наборе, бриф S1-50).
fn own_smooth_with(
    job: &Job<'_>,
    twin: &[u8],
    base: &Options,
) -> Result<(ifpdf_render::Rendered, ifpdf_render::Rendered), String> {
    let mut options = base.clone();
    options.smooth_mask = true;
    let own = render_case(&job.case.pdf, &options, job.a2).map_err(|e| format!("рендер: {e}"))?;
    if let Some(code) = job.case.warning
        && !job.draft
        && !own
            .warnings
            .iter()
            .chain(&own.repairs)
            .any(|w| w.code == code)
    {
        return Err(format!("нет предупреждения {code}"));
    }
    let twin = render_case(twin, base, job.a2).map_err(|e| format!("рендер двойника: {e}"))?;
    Ok((own, twin))
}

/// Значение строки файла «плавного цвета»: `smooth:<пластины>:<маска>:<двойник>`.
fn smooth_value(own: &ifpdf_render::Rendered, twin: &ifpdf_render::Rendered) -> String {
    format!(
        "smooth:{}:{}:{}",
        plates_hash(&to_gsref(&own.plates)),
        mask_hash(own),
        plates_hash(&to_gsref(&twin.plates))
    )
}

/// Рендер случая с проверкой A2 глубины `depth`; вход с теми же настройками (у заданий —
/// разрешение, разрядность, «черновик», маска «плавного цвета») проверяется на процесс
/// один раз каждой глубиной, которая глубже уже пройденной: `with_gs` рисует задание
/// дважды, `hashes` и `with_gs` — одни задания, вход двойника «плавного цвета» бывает
/// заданием другого случая с другой глубиной. Итог — наибольшая из запрошенных глубин при
/// любом порядке запросов (решение координатора, узкое ревью посадки 3, п. 5).
fn render_case(pdf: &[u8], options: &Options, depth: A2) -> Result<ifpdf_render::Rendered, Error> {
    render_at(pdf, options, a2_depth(pdf, options, depth))
}

/// The A2 depth [`render_case`] runs for `depth`: `depth` when it is deeper than the depths
/// this input with these settings was already checked with in the process, else `Off`.
fn a2_depth(pdf: &[u8], options: &Options, depth: A2) -> A2 {
    /// Хеш и длина входа; разрешение; 16 бит, «черновик», маска «плавного цвета».
    type Key = (u64, usize, u32, bool, bool, bool);
    static CHECKED: Mutex<BTreeMap<Key, A2>> = Mutex::new(BTreeMap::new());
    let key = {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        pdf.hash(&mut h);
        (
            h.finish(),
            pdf.len(),
            options.dpi,
            options.bits == Bits::Sixteen,
            options.draft,
            options.smooth_mask,
        )
    };
    let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    let done = checked.entry(key).or_insert(A2::Off);
    if depth > *done {
        *done = depth;
        depth
    } else {
        A2::Off
    }
}

/// Render with the A2 check of `depth` as given.
fn render_at(pdf: &[u8], options: &Options, depth: A2) -> Result<ifpdf_render::Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    render_with(&doc, &page, options, depth)
}

/// What the checks take from a render (S1-81-P4): the plate hash, the size, the warning and
/// repair codes, «by the standard», the counts.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    hash: String,
    size: String,
    codes: Vec<&'static str>,
    by_standard: bool,
    spent: ifpdf_render::Spent,
}

impl Seen {
    fn of(r: &ifpdf_render::Rendered) -> Seen {
        let g = to_gsref(&r.plates);
        Seen {
            hash: plates_hash(&g),
            size: format!("{}x{}", g.width, g.height),
            codes: r
                .warnings
                .iter()
                .chain(&r.repairs)
                .map(|w| w.code)
                .collect(),
            by_standard: by_standard(r),
            spent: r.spent,
        }
    }
}

/// Cell of [`render_seen`]: filled once, the other callers wait for it.
type SeenCell = std::sync::Arc<std::sync::OnceLock<Result<Seen, Error>>>;

/// [`render_case`] reduced to [`Seen`], once per process for an input with the same options
/// (S1-81-P4): `hashes` and `with_gs` render the same jobs, `with_gs` some of them twice;
/// the same input with the same options gives the same render (principle 5), so the second
/// caller takes the first one's result. The key is the input bytes and the whole `Options`.
/// The A2 check is not cached: a depth [`a2_depth`] still asks for renders again with it.
/// `seen_cache_equals_render` compares the cache with a render without it.
fn render_seen(pdf: &[u8], options: &Options, depth: A2) -> Result<Seen, Error> {
    type Memo = BTreeMap<Vec<u8>, Vec<(Options, SeenCell)>>;
    static MEMO: Mutex<Memo> = Mutex::new(BTreeMap::new());
    let cell = {
        let mut memo = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        let list = memo.entry(pdf.to_vec()).or_default();
        match list.iter().find(|(o, _)| o == options) {
            Some((_, cell)) => cell.clone(),
            None => {
                let cell = SeenCell::default();
                list.push((options.clone(), cell.clone()));
                cell
            }
        }
    };
    let depth = a2_depth(pdf, options, depth);
    let mut filled = false;
    let seen = cell
        .get_or_init(|| {
            filled = true;
            render_at(pdf, options, depth).map(|r| Seen::of(&r))
        })
        .clone();
    if depth != A2::Off && !filled {
        return render_at(pdf, options, depth).map(|r| Seen::of(&r));
    }
    seen
}

/// Признаки выбора полного набора A2 ([`a2_features`]; решение координатора «A10 и время
/// `shading`», п. 3, и узкое ревью посадки 3, п. 2): вид шейдинга (типы 1–7) и ветви кода
/// полос, которые задаёт случай.
const A2_FEATURES: [&str; 20] = [
    "тип 1",
    "тип 2",
    "тип 3",
    "тип 4",
    "тип 5",
    "тип 6",
    "тип 7",
    "узор",
    "sh",
    "маска",
    "смешение",
    "группа",
    "фон",
    "продолжение",
    "плашка",
    "заливка",
    "черновик",
    "плавный цвет",
    "не готово",
    "предупреждение",
];

/// Признаки случая из [`A2_FEATURES`]: вид шейдинга `/ShadingType` 1–7; узор
/// (`/PatternType 2`) и оператор `sh`; компоновщик — `/SMask`, `/BM`, `/Group`; `/Background`;
/// `/Extend [true`; плашка — `/Separation` или `/DeviceN` (пластин больше CMYK: полосы и
/// сборка с плашками); заливка — без компоновщика поток содержимого с оператором заливки
/// пути (`f`, `f*`, `F`, `B`, `B*`, `b`, `b*`) и цветом устройства (`k`, `g`, `rg`): команда
/// полосы `Put`; «черновик»; маска «плавного цвета» с двойником; ожидаемый отказ;
/// предупреждение. Операторы ищутся только в потоках (в таблице `xref` есть слово `f`).
/// 8 и 16 бит, разрешения случая и итог-ошибка — задания случая: полный набор идёт на всех.
fn a2_features(case: &Case) -> Vec<&'static str> {
    let has = |pattern: &[u8]| case.pdf.windows(pattern.len()).any(|w| w == pattern);
    let streams = content_streams(&case.pdf);
    // Оператор `op` отдельным словом в потоке `s`: пробел или перевод строки до и после.
    let word = |s: &[u8], op: &[u8]| {
        s.windows(op.len() + 2).any(|w| {
            w[0].is_ascii_whitespace()
                && &w[1..=op.len()] == op
                && w[op.len() + 1].is_ascii_whitespace()
        })
    };
    let any = |s: &[u8], ops: &[&[u8]]| ops.iter().any(|op| word(s, op));
    let composing = has(b"/SMask") || has(b"/BM") || has(b"/Group");
    let fill: [&[u8]; 7] = [b"f", b"f*", b"F", b"B", b"B*", b"b", b"b*"];
    let device: [&[u8]; 3] = [b"k", b"g", b"rg"];
    A2_FEATURES
        .into_iter()
        .filter(|&name| match name {
            "узор" => has(b"/PatternType 2"),
            "sh" => streams.iter().any(|s| word(s, b"sh")),
            "маска" => has(b"/SMask"),
            "смешение" => has(b"/BM"),
            "группа" => has(b"/Group"),
            "фон" => has(b"/Background"),
            "продолжение" => has(b"/Extend [true"),
            "плашка" => has(b"/Separation") || has(b"/DeviceN"),
            "заливка" => {
                !composing && streams.iter().any(|s| any(s, &fill) && any(s, &device))
            }
            "черновик" => case.draft,
            "плавный цвет" => case.expect.smooth(false).is_some(),
            "не готово" => case.expect.not_ready().is_some(),
            "предупреждение" => case.warning.is_some(),
            kind => has(format!("/ShadingType {}", &kind["тип ".len()..]).as_bytes()),
        })
        .collect()
}

/// Данные потоков PDF с переводом строки по краям: от конца `stream` до `endstream`.
fn content_streams(pdf: &[u8]) -> Vec<&[u8]> {
    let find = |from: usize, what: &[u8]| {
        pdf[from..]
            .windows(what.len())
            .position(|w| w == what)
            .map(|at| from + at)
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = find(at, b"stream") {
        if start >= 3 && &pdf[start - 3..start] == b"end" {
            at = start + 6;
            continue;
        }
        let Some(end) = find(start + 6, b"endstream") else {
            break;
        };
        out.push(&pdf[start + 6..end]);
        at = end + 9;
    }
    out
}

/// Случаи с полным набором A2: для каждого признака [`a2_features`] — первый по порядку
/// случай, у которого он есть (выбор детерминирован: порядок случаев — порядок
/// [`all_cases`]); прочие — полосы по 7 строк (`A2::Light`) на двух заданиях ([`jobs`]).
fn full_a2(cases: &[Case]) -> Vec<bool> {
    let mut seen = BTreeSet::new();
    cases
        .iter()
        .map(|case| {
            a2_features(case)
                .into_iter()
                .fold(false, |full, f| seen.insert(f) | full)
        })
        .collect()
}

/// Полный набор A2 покрывает каждый признак выбора [`A2_FEATURES`] — вид шейдинга (типы
/// 1–7) и ветви кода полос: признак, который перестал находиться в байтах и полях случаев,
/// роняет тест, а не уводит его случаи молча в лёгкую проверку (узкое ревью посадки 3, п. 4).
#[test]
fn full_a2_covers_kinds_and_branches() {
    let cases = all_cases();
    let full: Vec<&Case> = cases
        .iter()
        .zip(full_a2(&cases))
        .filter_map(|(case, full)| full.then_some(case))
        .collect();
    let covered: BTreeSet<&str> = full.iter().flat_map(|case| a2_features(case)).collect();
    eprintln!(
        "полный набор A2: {} из {} случаев — {:?}",
        full.len(),
        cases.len(),
        full.iter().map(|c| c.name.as_str()).collect::<Vec<_>>()
    );
    let missing: Vec<&str> = A2_FEATURES
        .into_iter()
        .filter(|need| !covered.contains(need))
        .collect();
    assert!(
        missing.is_empty(),
        "полный набор A2 без {missing:?}: {covered:?}"
    );
}

static GS_LOCK: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // Потоков — по `RUST_TEST_THREADS`, если задан (на маке его ставит окружение Claude Code
    // — правило нагрузки), иначе по числу ядер: в CI задания занимают все ядра.
    let threads = std::env::var("RUST_TEST_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        });
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(k) else { break };
                    let value = f(job);
                    out.lock().unwrap()[k] = Some(value);
                }
            });
        }
    });
    out.into_inner()
        .unwrap()
        .into_iter()
        .map(Option::unwrap)
        .collect()
}

/// Свой рендер сделал что-то по стандарту вопреки gs.
fn by_standard(r: &ifpdf_render::Rendered) -> bool {
    r.warnings.iter().any(|w| w.code == "pdf.by_standard")
}

/// Итог ожидаемого отказа `NotReady` с меткой `label`.
fn not_ready_result<T>(result: Result<T, Error>, label: &str) -> Result<(String, String), String> {
    match result {
        Err(Error::NotReady(missing)) if missing.iter().any(|m| m.task == label) => {
            Ok(("not_ready".into(), "-".into()))
        }
        Err(e) => Err(format!("ждали NotReady «{label}», вышло {e}")),
        Ok(_) => Err(format!("ждали NotReady «{label}», вышло Ok")),
    }
}

/// Строки, ушедшие из «совпал» по виду S1-50 (бриф S1-50, «Наборы с эталонами gs»;
/// вариант по строке, [`common::KindRow`]): в файле — хеш gs; свой ≠ ему, счёт вида > 0,
/// рендер с видом в наборе = ему.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "c-005",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "c-005",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "c-015",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "c-015",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "c-025",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "c-025",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-002",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-002",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-003",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-003",
        device: "tiffsep",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-003",
        device: "tiffsep",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-003",
        device: "tiffsep",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-005",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-005",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-009",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-009",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-013",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-013",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-018",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-018",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "цс-005",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "цс-005",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "c-009",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "c-009",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "c-019",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "c-019",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-132",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-132",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-150",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-150",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-002",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-002",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-004",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-004",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-007",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-007",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-008",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-008",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-012",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-012",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-013",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-013",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-014",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-014",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-015",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-015",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-017",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-017",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-000",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-000",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-003",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-003",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-004",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-004",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-005",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-005",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-007",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-007",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-013",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-013",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-016",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-016",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-018",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-018",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-019",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-019",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab-128",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab-128",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-bm-л-132",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-bm-л-132",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-bm-л-132",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-bm-л-132",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-л-132",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-л-132",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-132",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-132",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-150",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-150",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р3",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-сплошь",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-сплошь",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-132",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-132",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-р2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-р2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
];

/// Причина строк `tiffsep` (вид Ц1).
const WHY8: &str = "шейдинг DeviceGray (вершины, функция) — K = 1 − g без кривой (ISO \
     32000-2 §10.3.2 → §10.4.2.3; §8.7.4.3: цвета шейдинга — в его ColorSpace); gs — кривая \
     K: в 8 битах расходится на отдельных тонах, которые интерполяция проходит";
/// Причина строк `psdcmyk16` (вид Ц1).
const WHY16: &str = "шейдинг DeviceGray (вершины, функция) — K = 1 − g без кривой (ISO \
     32000-2 §10.3.2 → §10.4.2.3; §8.7.4.3: цвета шейдинга — в его ColorSpace); gs — кривая \
     K, в 16 битах расходится со светлого края";

/// Строка работы в [`KIND_ROWS`] (у «черновика» — нет).
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    (!job.draft)
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.dpi))
        .flatten()
}

/// Рендер с видом строки в наборе: хеш.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    render_seen(&job.case.pdf, &with_kind(&job.options(), row), A2::Off)
        .map(|r| r.hash)
        .map_err(|e| format!("рендер с видом: {e}"))
}

/// Параметры сверки с gs: у строки варианта — с видом в наборе (бриф S1-50).
fn compared_options(job: &Job<'_>) -> Options {
    match kind_of(job) {
        Some(row) => with_kind(&job.options(), row),
        None => job.options(),
    }
}

/// Проверка строки варианта против хеша gs `file` (у «плавного цвета» — против значения
/// `smooth:…` файла: оно своё, с видом в наборе).
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    if let Some((twin, _)) = job.case.expect.smooth(job.draft) {
        let (own, own_twin) = own_smooth(job, twin)?;
        let (kinded, kinded_twin) = own_smooth_with(job, twin, &with_kind(&job.options(), row))?;
        return kind_row_check(
            row,
            &smooth_value(&own, &own_twin),
            &own.spent,
            &smooth_value(&kinded, &kinded_twin),
            file,
        );
    }
    let own =
        render_seen(&job.case.pdf, &job.options(), job.a2).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash, &own.spent, &kind_hash(job, row)?, file)
}

/// Свой итог: хеш и размер или ожидание.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let options = job.options();
    let result = render_seen(&job.case.pdf, &options, job.a2);
    if let Some(label) = job.sixteen() {
        return not_ready_result(result, label);
    }
    if let Some((twin, _)) = job.case.expect.smooth(job.draft) {
        drop(result);
        let (own, twin) = own_smooth(job, twin)?;
        let g = to_gsref(&own.plates);
        let size =
            if matches!(job.case.expect, Expect::SmoothOrStandard { .. }) && by_standard(&own) {
                "std".to_string()
            } else {
                format!("{}x{}", g.width, g.height)
            };
        return Ok((smooth_value(&own, &twin), size));
    }
    if job.draft {
        return match result {
            Ok(r) => Ok((r.hash, r.size)),
            Err(e) => Err(format!("«черновик»: {e}")),
        };
    }
    match &job.case.expect {
        Expect::Smooth { twin, .. }
        | Expect::SmoothStandard { twin, .. }
        | Expect::SmoothOrStandard { twin, .. } => {
            drop(result);
            let (own, twin) = own_smooth(job, twin)?;
            let g = to_gsref(&own.plates);
            Ok((
                smooth_value(&own, &twin),
                format!("{}x{}", g.width, g.height),
            ))
        }
        Expect::Match | Expect::Standard { .. } | Expect::MatchOrStandard => match result {
            Ok(r) => {
                if let Some(code) = job.case.warning
                    && !r.codes.contains(&code)
                {
                    return Err(format!("нет предупреждения {code}"));
                }
                let size = if matches!(job.case.expect, Expect::MatchOrStandard) && r.by_standard {
                    "std".to_string()
                } else {
                    r.size
                };
                Ok((r.hash, size))
            }
            Err(e) => Err(format!("рендер: {e}")),
        },
        Expect::NotReady(label) => not_ready_result(result, label),
    }
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: пропуск — идёт пересчёт файла");
        return;
    }
    let cases = selected();
    let only = std::env::var_os("PDFE_SHADE_ONLY").is_some();
    let (jobs, sampled) = common::shared::sample("shading hashes", jobs(&cases), only);
    let file = read_file();
    // `PDFE_SHADE_DUMP=<файл>` — свои хеши всех заданий (откаты A2, `method/rollbacks.py`).
    let dump_to = std::env::var_os("PDFE_SHADE_DUMP");
    let own: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let verdicts: Vec<Verdict> = parallel(&jobs, |job| {
        let mut verdict = Verdict::new(job);
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let (name, device, dpi) = job.key();
        let Some((s, size0, hash0)) = file.get(&(name.clone(), device.to_string(), dpi)) else {
            verdict.other.push(format!("нет строки в файле; {HINT}"));
            return verdict;
        };
        let hash0 = own_part(hash0);
        if *s != sha {
            verdict.other.push(format!("вход изменился; {HINT}"));
            return verdict;
        }
        if let Some(row) = kind_of(job) {
            if let Err(e) = kind_result(job, row, hash0) {
                verdict.other.push(e);
            }
            return verdict;
        }
        let result = own_result(job);
        if dump_to.is_some() {
            let got = match &result {
                Ok((hash, _)) => hash.clone(),
                Err(e) => e.clone(),
            };
            own.lock()
                .unwrap()
                .push(format!("{name}\t{device}\t{dpi}\t{got}\t{}", got == *hash0));
        }
        if let Ok((hash, _)) = &result {
            verdict.own = Some(hash.clone());
        }
        match result {
            Ok((hash, size)) if hash == *hash0 && (size == "-" || size == *size0) => {}
            Ok((hash, size)) => {
                verdict.differs = Some(format!("свой {hash} {size}, файл {hash0} {size0}"));
            }
            Err(e) => verdict.other.push(e),
        }
        verdict
    });
    if let Some(path) = dump_to {
        let mut lines = own.into_inner().unwrap();
        lines.sort();
        fs::write(path, lines.join("\n") + "\n").unwrap();
    }
    let total = jobs.len();
    let known = known();
    let whole = std::env::var_os("PDFE_SHADE_ONLY").is_none() && !sampled;
    let (errors, forgiven) = settle(&verdicts, known.as_ref(), whole);
    assert!(
        errors.is_empty(),
        "шейдинги: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("шейдинги: {total} из {total} по файлу, известных расхождений {forgiven}");
}

fn dump(dir: &std::path::Path, name: &str, ours: &gsref::Rendered, reference: &gsref::Rendered) {
    for (tag, r) in [("ours", ours), ("gs", reference)] {
        for plane in &r.plates {
            let bytes: Vec<u8> = match &plane.ink {
                gsref::Samples::U8(v) => v.iter().map(|x| 255 - x).collect(),
                gsref::Samples::U16(v) => v.iter().map(|x| 255 - (x >> 8) as u8).collect(),
            };
            let mut out = format!("P5\n{} {}\n255\n", r.width, r.height).into_bytes();
            out.extend_from_slice(&bytes);
            let plane_name = String::from_utf8_lossy(&plane.name).into_owned();
            let _ = fs::write(dir.join(format!("{name}-{tag}-{plane_name}.pgm")), out);
        }
    }
}

/// Пиксели, где пластины расходятся: число, наибольшая |Δ| (8 бит) и первые места.
fn differ(a: &gsref::Rendered, b: &gsref::Rendered) -> String {
    let mut out = Vec::new();
    for (pa, pb) in a.plates.iter().zip(&b.plates) {
        let (va, vb): (Vec<i64>, Vec<i64>) = match (&pa.ink, &pb.ink) {
            (gsref::Samples::U8(x), gsref::Samples::U8(y)) => (
                x.iter().map(|&v| i64::from(v)).collect(),
                y.iter().map(|&v| i64::from(v)).collect(),
            ),
            (gsref::Samples::U16(x), gsref::Samples::U16(y)) => (
                x.iter().map(|&v| i64::from(v)).collect(),
                y.iter().map(|&v| i64::from(v)).collect(),
            ),
            _ => continue,
        };
        let mut n = 0;
        let mut max = 0;
        let mut first = Vec::new();
        for (k, (x, y)) in va.iter().zip(&vb).enumerate() {
            if x != y {
                n += 1;
                max = max.max((x - y).abs());
                if first.len() < 4 {
                    first.push(format!(
                        "({},{}) {x}/{y}",
                        k as u32 % a.width,
                        k as u32 / a.width
                    ));
                }
            }
        }
        if n > 0 {
            out.push(format!(
                "{} {n} px max {max} [{}]",
                String::from_utf8_lossy(&pa.name),
                first.join(" ")
            ));
        }
    }
    out.join("; ")
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    let cases = selected();
    let only = std::env::var_os("PDFE_SHADE_ONLY").is_some();
    let (jobs, sampled) = common::shared::sample("shading with_gs", jobs(&cases), only);
    let cache = cache();
    let inputs = Temp::new("shade-inputs");
    let out = Temp::new("shade-diff");
    let file = read_file();
    let results: Vec<(Option<String>, Verdict)> = parallel(&jobs, |job| {
        let mut verdict = Verdict::new(job);
        let (name, device, dpi) = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let standard = !job.draft
            && matches!(job.case.expect, Expect::MatchOrStandard)
            && render_seen(&job.case.pdf, &job.options(), job.a2).is_ok_and(|r| r.by_standard);
        if standard || job.not_ready().is_some() {
            return match own_result(job) {
                Ok((hash, size)) => (
                    Some(format!("{name}\t{device}\t{dpi}\t{sha}\t{size}\t{hash}")),
                    verdict,
                ),
                Err(e) => {
                    verdict.other.push(e);
                    (None, verdict)
                }
            };
        }
        let input = input(&inputs.0, &name.replace(':', "_"), &job.case.pdf);
        let gs = |path: &gsref::Input| {
            common::shared::reference(&cache, path, &job.recipe(), &GS_LOCK)
                .map(|(r, _)| r)
                .map_err(|e| format!("нет эталона gs: {e:?}"))
        };
        let reference = match gs(&input) {
            Ok(r) => r,
            Err(e) => {
                verdict.other.push(e);
                return (None, verdict);
            }
        };
        let reference = match &job.case.expect {
            Expect::Standard { equivalent, window } if !job.draft => {
                let path = self::input(&inputs.0, &format!("{name}-equivalent"), equivalent);
                match gs(&path).and_then(|e| compose(&reference, &e, *window)) {
                    Ok(r) => r,
                    Err(e) => {
                        verdict.other.push(e);
                        return (None, verdict);
                    }
                }
            }
            Expect::SmoothStandard { equivalent, .. } if !job.draft => {
                let path = self::input(&inputs.0, &format!("{name}-equivalent"), equivalent);
                match gs(&path) {
                    Ok(r) => r,
                    Err(e) => {
                        verdict.other.push(e);
                        return (None, verdict);
                    }
                }
            }
            _ => reference,
        };
        if let Some((twin, blank)) = job.case.expect.smooth(job.draft) {
            // По стандарту там, где gs ошибается в цвете (S1-28): свой рендер пишет
            // `pdf.by_standard` — расхождение с gs допускается, размер — `std`.
            let or_standard = matches!(job.case.expect, Expect::SmoothOrStandard { .. })
                && own_smooth(job, twin).is_ok_and(|(own, _)| by_standard(&own));
            let size = if or_standard {
                "std".to_string()
            } else {
                format!("{}x{}", reference.width, reference.height)
            };
            let twin_input = self::input(&inputs.0, &format!("{name}-twin"), twin);
            let blank_input = self::input(&inputs.0, &format!("{name}-blank"), blank);
            let refs = gs(&twin_input).and_then(|t| gs(&blank_input).map(|b| (t, b)));
            let (twin_ref, blank_ref) = match refs {
                Ok(r) => r,
                Err(e) => {
                    verdict.other.push(e);
                    return (None, verdict);
                }
            };
            // Расхождение — только в заданиях списка замера (ревью диффа S1-28, п. 4).
            let allowed = match &job.case.expect {
                Expect::SmoothOrStandard { allowed, .. } => allowed.contains(&(device, dpi)),
                _ => false,
            };
            let compared = match smooth_against(job, twin, &reference, &twin_ref, &blank_ref) {
                Err(e) if or_standard && allowed => {
                    own_smooth_with(job, twin, &compared_options(job))
                        .map(|(own, own_twin)| (smooth_value(&own, &own_twin), format!("std\t{e}")))
                }
                other => other,
            };
            match compared {
                Ok((value, stats)) => {
                    if let Some(path) = std::env::var_os("PDFE_SHADE_STATS") {
                        let _gs = GS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        use std::io::Write;
                        if let Ok(mut f) =
                            fs::OpenOptions::new().create(true).append(true).open(path)
                        {
                            let _ = writeln!(f, "{name}\t{device}\t{dpi}\t{stats}");
                        }
                    }
                    verdict.own = Some(value.clone());
                    if !regen {
                        match file.get(&(name.clone(), device.to_string(), dpi)) {
                            Some((s, _, h)) if *s == sha && *h == value => {}
                            Some((s, _, _)) if *s != sha => {
                                verdict.other.push(format!("вход изменился; {HINT}"))
                            }
                            Some(_) => verdict.other.push(format!("свой итог изменился; {HINT}")),
                            None => verdict.other.push(format!("нет строки в файле; {HINT}")),
                        }
                    }
                    let line = format!("{name}\t{device}\t{dpi}\t{sha}\t{size}\t{value}");
                    return (Some(line), verdict);
                }
                Err(e) => {
                    let own = render_case(&job.case.pdf, &job.options(), job.a2);
                    if let Ok(r) = own {
                        dump(
                            &out.0,
                            &format!("{}-{device}-{dpi}", name.replace(':', "_")),
                            &to_gsref(&r.plates),
                            &reference,
                        );
                    }
                    verdict.differs = Some(e);
                    return (None, verdict);
                }
            }
        }
        let gs_hash = plates_hash(&reference);
        let size = format!("{}x{}", reference.width, reference.height);
        let line = format!("{name}\t{device}\t{dpi}\t{sha}\t{size}\t{gs_hash}");
        if !regen {
            let other = &mut verdict.other;
            match file.get(&(name.clone(), device.to_string(), dpi)) {
                Some((s, _, h)) if *s == sha && *h == gs_hash => {}
                Some((s, _, _)) if *s != sha => other.push(format!("вход изменился; {HINT}")),
                Some(_) => other.push(format!("эталон изменился; {HINT}")),
                None => other.push(format!("нет строки в файле; {HINT}")),
            }
        }
        // Строка варианта (бриф S1-50): с gs сверяется рендер с видом в наборе, а свой
        // обязан отличаться.
        let kind = kind_of(job);
        let options = match kind {
            Some(row) => with_kind(&job.options(), row),
            None => job.options(),
        };
        if kind.is_some()
            && render_seen(&job.case.pdf, &job.options(), A2::Off).is_ok_and(|r| r.hash == gs_hash)
        {
            verdict
                .other
                .push("по стандарту = gs, а строка в KIND_ROWS".into());
        }
        match render_seen(&job.case.pdf, &options, job.a2) {
            Ok(r) => {
                verdict.own = Some(r.hash.clone());
                if r.hash != gs_hash {
                    // The raster of the difference: the same render again (principle 5).
                    let side = match render_at(&job.case.pdf, &options, A2::Off) {
                        Ok(r) => to_gsref(&r.plates),
                        Err(e) => {
                            verdict.other.push(format!("рендер: {e}"));
                            return (Some(line), verdict);
                        }
                    };
                    dump(
                        &out.0,
                        &format!("{}-{device}-{dpi}", name.replace(':', "_")),
                        &side,
                        &reference,
                    );
                    verdict.differs = Some(format!("свой ≠ gs: {}", differ(&side, &reference)));
                }
            }
            Err(e) => verdict.other.push(format!("рендер: {e}")),
        }
        (Some(line), verdict)
    });
    let (lines, verdicts): (Vec<Option<String>>, Vec<Verdict>) = results.into_iter().unzip();
    let known = known();
    let whole = std::env::var_os("PDFE_SHADE_ONLY").is_none() && !sampled;
    let (errors, forgiven) = settle(&verdicts, known.as_ref(), whole);
    if regen {
        let mut text = String::from(
            "# Шейдинги S1-19 (бриф A3): имя\tустройство\tdpi\tsha256 входа\tразмер\t\
             хеш пластин gs или ожидание. Пересчёт — только из эталонов gs.\n",
        );
        for line in lines.iter().flatten() {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("shading.tsv пересчитан");
    }
    let total = jobs.len();
    if errors.is_empty() {
        eprintln!("шейдинги с gs: {total} из {total}, известных расхождений {forgiven}");
        return;
    }
    let kept: PathBuf = out.keep();
    panic!(
        "шейдинги с gs: {} из {total} не так (растры — {}):\n{}",
        errors.len(),
        kept.display(),
        errors.join("\n")
    );
}

/// Сверка «плавного цвета» (бриф Р12, A3): двойник стороны = двойник gs («совпал»),
/// маска M стороны = пиксели, где двойник gs отличается от страницы без шейдинга, свой
/// рендер против gs с маской — «совпал» или «совпал с допуском». Итог — значение строки
/// файла и сводка (наибольшая |Δ| в M, пикселей «плавного цвета»).
fn smooth_against(
    job: &Job<'_>,
    twin: &[u8],
    reference: &gsref::Rendered,
    twin_ref: &gsref::Rendered,
    blank_ref: &gsref::Rendered,
) -> Result<(String, String), String> {
    let (own, own_twin) = own_smooth_with(job, twin, &compared_options(job))?;
    let side_twin = to_gsref(&own_twin.plates);
    let thresholds = gsref::Thresholds::default();
    let mut errors = Vec::new();
    let twin_result = gsref::compare(&side_twin, twin_ref, &thresholds);
    if twin_result.verdict() != gsref::Verdict::Match {
        errors.push(format!(
            "двойник ≠ gs ({:?}): {}",
            twin_result.verdict(),
            differ(&side_twin, twin_ref)
        ));
    }
    let mask = smooth_of(&own).ok_or("нет маски стороны")?;
    let side = to_gsref(&own.plates);
    let check = mask_against(&mask, twin_ref, blank_ref, &side, reference);
    if check.wrong > 0 {
        errors.push(format!(
            "маска M ≠ gs: {} px [{}]",
            check.wrong,
            check.first.join(" ")
        ));
    }
    let results = gsref::compare_smooth(&side, reference, Some(&mask), &thresholds);
    let v = results.verdict();
    if let Some(e) = forgiven_needs_match(&check, v) {
        errors.push(e);
    }
    if !matches!(v, gsref::Verdict::Match | gsref::Verdict::Tolerance) {
        let units: Vec<String> = results
            .units
            .iter()
            .filter(|u| u.diff > 0)
            .map(|u| {
                let s: Vec<String> = u
                    .smooth
                    .iter()
                    .map(|s| {
                        format!(
                            "{} M {} smooth {} above {} max {}×{} spots {}/{}",
                            s.source.code(),
                            s.mask,
                            s.smooth,
                            s.above,
                            s.max_delta,
                            s.at_max,
                            s.spots,
                            s.spot_max
                        )
                    })
                    .collect();
                format!(
                    "{} diff {} real {} real_maxd {} [{}]",
                    String::from_utf8_lossy(&u.name),
                    u.diff,
                    u.real,
                    u.real_maxd,
                    s.join("; ")
                )
            })
            .collect();
        errors.push(format!(
            "свой ≠ gs ({v:?}): {}; {}",
            units.join(", "),
            differ(&side, reference)
        ));
    }
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    let stats: Vec<String> = results
        .units
        .iter()
        .map(|u| {
            let s: Vec<String> = u
                .smooth
                .iter()
                .map(|s| {
                    let hist: Vec<String> = s
                        .histogram
                        .iter()
                        .map(|(d, n)| format!("{d}={n}"))
                        .collect();
                    format!(
                        "{}:M={}:smooth={}:above={}:max={}x{}:hist={}",
                        s.source.code(),
                        s.mask,
                        s.smooth,
                        s.above,
                        s.max_delta,
                        s.at_max,
                        hist.join(",")
                    )
                })
                .collect();
            format!(
                "{}:diff={}:{}",
                String::from_utf8_lossy(&u.name),
                u.diff,
                s.join("|")
            )
        })
        .collect();
    let mut value = smooth_value(&own, &own_twin);
    if check.forgiven > 0 {
        value.push_str(&format!("{M_EQ}{}", check.forgiven));
    }
    Ok((
        value,
        format!("{v:?}\tM_eq={}\t{}", check.forgiven, stats.join(" ")),
    ))
}

/// Пиксели с M ≠ M gs, прощённые правилом п. 1 (а) ([`mask_against`]), допустимы только
/// при вердикте «совпал» (решение координатора по ревью диффа части 3, п. 3): иначе —
/// ошибка.
fn forgiven_needs_match(check: &MaskCheck, v: gsref::Verdict) -> Option<String> {
    (check.forgiven > 0 && v != gsref::Verdict::Match).then(|| {
        format!(
            "маска M: {} px прощено при вердикте {v:?} (нужен Match)",
            check.forgiven
        )
    })
}

/// Хвост значения строки «плавного цвета» в `shading.tsv`: число прощённых пикселей маски
/// ([`mask_against`]); без gs его не узнать — `hashes` сверяет значение без хвоста.
const M_EQ: &str = ":M_eq=";

/// Значение строки `shading.tsv` без хвоста [`M_EQ`] — то, что считает `hashes`.
fn own_part(value: &str) -> &str {
    value.split(M_EQ).next().unwrap_or(value)
}

/// Итог сверки маски M стороны с M gs ([`mask_against`]).
struct MaskCheck {
    /// Пикселей с M ≠ M gs, где свой рендер случая ≠ рендеру gs, — ошибка.
    wrong: u64,
    /// Пикселей с M ≠ M gs, где свой рендер случая побайтно равен рендеру gs по всем
    /// пластинам, — не ошибка.
    forgiven: u64,
    /// Первые ошибочные пиксели (для сообщения).
    first: Vec<String>,
}

/// Отсчёт пластины `n`-го вхождения имени `name` в `r` в пикселе `k`; пластины нет — 0.
fn plate_value(r: &gsref::Rendered, name: &[u8], n: usize, k: usize) -> u32 {
    r.plates
        .iter()
        .filter(|p| p.name == name)
        .nth(n)
        .map_or(0, |p| match &p.ink {
            gsref::Samples::U8(v) => v.get(k).copied().map_or(0, u32::from),
            gsref::Samples::U16(v) => v.get(k).copied().map_or(0, u32::from),
        })
}

/// Растры `a` и `b` побайтно равны в пикселе `k` по всем пластинам обоих (пары — по имени и
/// номеру вхождения имени; пластины нет у одного — её отсчёт 0).
fn equal_at(a: &gsref::Rendered, b: &gsref::Rendered, k: usize) -> bool {
    let one_way = |x: &gsref::Rendered, y: &gsref::Rendered| {
        x.plates.iter().enumerate().all(|(i, p)| {
            let n = x.plates[..i].iter().filter(|q| q.name == p.name).count();
            plate_value(x, &p.name, n, k) == plate_value(y, &p.name, n, k)
        })
    };
    one_way(a, b) && one_way(b, a)
}

/// Маска M стороны против M gs (бриф Р12; решение координатора по `stop.md` 5ce74640,
/// п. 1 (а)). M gs — пиксели, где двойник gs `twin_ref` отличается от страницы без шейдинга
/// `blank_ref` (любая пластина). Пиксель с M ≠ M gs — ошибка, если свой рендер случая `side`
/// в нём не равен побайтно рендеру gs `reference` по всем пластинам; при равенстве — не
/// ошибка: у gs деление сложенного куска патча зависит от цвета, и покрытие цветного случая
/// там ≠ покрытию двойника (`measurements.md`, «A3 части 3»).
fn mask_against(
    mask: &gsref::Smooth,
    twin_ref: &gsref::Rendered,
    blank_ref: &gsref::Rendered,
    side: &gsref::Rendered,
    reference: &gsref::Rendered,
) -> MaskCheck {
    let (w, h) = (twin_ref.width, twin_ref.height);
    let mut check = MaskCheck {
        wrong: 0,
        forgiven: 0,
        first: Vec::new(),
    };
    for y in 0..h {
        for x in 0..w {
            let k = (y * w + x) as usize;
            let gs_m = twin_ref.plates.iter().any(|p| {
                plate_value(twin_ref, &p.name, 0, k) != plate_value(blank_ref, &p.name, 0, k)
            });
            let own_m = mask.get(x, y).is_some();
            if gs_m == own_m {
                continue;
            }
            if equal_at(side, reference, k) {
                check.forgiven += 1;
                continue;
            }
            check.wrong += 1;
            if check.first.len() < 4 {
                check.first.push(format!("({x},{y}) gs {gs_m}"));
            }
        }
    }
    check
}

/// Эталон случая «по стандарту»: внутри `window` — отсчёты gs на равнозначном файле
/// (тот же пиксель тех же координат), вне — gs на самом случае.
fn compose(
    case: &gsref::Rendered,
    equivalent: &gsref::Rendered,
    window: [u32; 4],
) -> Result<gsref::Rendered, String> {
    let [x0, y0, x1, y1] = window;
    // `WHOLE` — вся страница.
    let (x1, y1) = if window == cases::WHOLE {
        (case.width, case.height)
    } else {
        (x1, y1)
    };
    if x1 > case.width.min(equivalent.width) || y1 > case.height.min(equivalent.height) {
        return Err(format!(
            "окно {window:?} шире растров {}x{} и {}x{}",
            case.width, case.height, equivalent.width, equivalent.height
        ));
    }
    let mut out = case.clone();
    for plane in &mut out.plates {
        let Some(other) = equivalent.plates.iter().find(|p| p.name == plane.name) else {
            return Err(format!(
                "у равнозначного файла нет пластины {}",
                String::from_utf8_lossy(&plane.name)
            ));
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let to = (y * case.width + x) as usize;
                let from = (y * equivalent.width + x) as usize;
                match (&mut plane.ink, &other.ink) {
                    (gsref::Samples::U8(a), gsref::Samples::U8(b)) => a[to] = b[from],
                    (gsref::Samples::U16(a), gsref::Samples::U16(b)) => a[to] = b[from],
                    _ => return Err("разные глубины пластин".into()),
                }
            }
        }
    }
    Ok(out)
}

/// Проверка постройки (Р15): gs по командной строке описателя даёт `sha` §17.
#[test]
fn built_as_described() {
    if !gs_ready("built_as_described") {
        return;
    }
    let cases = selected();
    let temp = Temp::new("shade-built");
    let mut errors = Vec::new();
    let mut checked = 0;
    for case in &cases {
        let Some((plate, sha)) = case.built else {
            continue;
        };
        let dpi = case.dpis[0];
        let dir = temp.0.join(&case.name);
        fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("in.pdf");
        fs::write(&pdf, &case.pdf).unwrap();
        let status = {
            let _gs = GS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            Command::new(common::GS)
                .args([
                    "-q",
                    "-dSAFER",
                    "-dBATCH",
                    "-dNOPAUSE",
                    "-sDEVICE=tiffsep",
                    "-dTIFFDateTime=false",
                    "-sCompression=none",
                ])
                .arg(format!("-r{dpi}"))
                .arg(format!("-sOutputFile={}", dir.join("out.tif").display()))
                .arg(&pdf)
                .output()
                .expect("gs")
        };
        let _ = status;
        let path = dir.join(format!("out({plate}).tif"));
        let got = match fs::read(&path) {
            Ok(bytes) => match gsref::read::tiff(&bytes, 1 << 28) {
                Ok(gray) => {
                    let ink: Vec<u8> = match gray.ink {
                        gsref::Samples::U8(v) => v,
                        gsref::Samples::U16(v) => v.iter().map(|x| (x >> 8) as u8).collect(),
                    };
                    gsref::hex(&gsref::sha256(&ink))[..12].to_string()
                }
                Err(e) => format!("чтение: {e:?}"),
            },
            Err(_) => "нет пластины".into(),
        };
        checked += 1;
        if got != sha {
            errors.push(format!("{}: gs {got}, §17 {sha}", case.name));
        }
    }
    assert!(
        errors.is_empty(),
        "постройка: {} из {checked} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("постройка: {checked} из {checked} = §17");
}

/// The shared render cache ([`render_seen`]) gives what a render without it gives (S1-81-P4,
/// addition 1, p. 3): all jobs up to 150 dpi of every 31st case — one input with different
/// options (device, resolution, draft), refusals among them; the second call takes the cache.
#[test]
fn seen_cache_equals_render() {
    let cases: Vec<Case> = all_cases().into_iter().step_by(31).collect();
    let mut checked = 0;
    for job in jobs(&cases).iter().filter(|job| job.dpi <= 150) {
        let options = job.options();
        let direct = render_at(&job.case.pdf, &options, A2::Off)
            .map(|r| Seen::of(&r))
            .map_err(|e| e.to_string());
        for _ in 0..2 {
            let cached = render_seen(&job.case.pdf, &options, A2::Off).map_err(|e| e.to_string());
            assert_eq!(cached, direct, "{:?}", job.key());
        }
        checked += 1;
    }
    eprintln!("render cache: {checked} jobs = render without it");
}

/// Правило маски ([`mask_against`]; решение координатора по `stop.md` 5ce74640, п. 1 (а)):
/// пиксель с M ≠ M gs (в обе стороны) не ошибка, только если свой рендер случая в нём
/// побайтно равен рендеру gs по всем пластинам; иначе — ошибка.
#[test]
fn mask_rule_forgives_only_equal_pixels() {
    // Строка из четырёх пикселей: 0 — в M у обоих, 1 — только в M gs, 2 — только в M
    // стороны, 3 — ни у кого.
    let raster = |planes: &[(&str, [u8; 4])]| gsref::Rendered {
        width: 4,
        height: 1,
        bits: gsref::Bits::Eight,
        plates: planes
            .iter()
            .map(|(name, v)| gsref::Plane {
                name: name.as_bytes().to_vec(),
                ink: gsref::Samples::U8(v.to_vec()),
            })
            .collect(),
        rgb: None,
        composite: None,
    };
    let blank = raster(&[("Cyan", [0; 4]), ("Magenta", [0; 4])]);
    let twin = raster(&[("Cyan", [9, 9, 0, 0]), ("Magenta", [0; 4])]);
    let mut mask = gsref::Smooth::new(4, 1);
    mask.set(0, 0, Some(gsref::Source::Patch));
    mask.set(2, 0, Some(gsref::Source::Patch));
    let reference = raster(&[("Cyan", [10, 20, 30, 0]), ("Magenta", [1, 2, 3, 0])]);
    let run = |side: &gsref::Rendered| {
        let c = mask_against(&mask, &twin, &blank, side, &reference);
        (c.wrong, c.forgiven)
    };
    // Свой рендер побайтно = gs: оба пикселя с M ≠ M gs (1 и 2) — не ошибка.
    assert_eq!(run(&reference), (0, 2));
    // Не равен по одной пластине в пикселе 1 (только в M gs) — ошибка.
    let side = raster(&[("Cyan", [10, 20, 30, 0]), ("Magenta", [1, 7, 3, 0])]);
    assert_eq!(run(&side), (1, 1));
    // Не равен в пикселе 2 (только в M стороны) — ошибка.
    let side = raster(&[("Cyan", [10, 20, 31, 0]), ("Magenta", [1, 2, 3, 0])]);
    assert_eq!(run(&side), (1, 1));
    // Пластины нет у стороны, у gs в пикселе 1 она ненулевая — не равно, ошибка.
    let side = raster(&[("Cyan", [10, 20, 30, 0])]);
    assert_eq!(run(&side), (2, 0));
    // Разница вне пикселей с M ≠ M gs (0 и 3) маску не касается.
    let side = raster(&[("Cyan", [11, 20, 30, 5]), ("Magenta", [1, 2, 3, 0])]);
    assert_eq!(run(&side), (0, 2));
}

/// Прощённые пиксели маски — только при «совпал» ([`forgiven_needs_match`]); хвост
/// [`M_EQ`] значения строки `hashes` не видит ([`own_part`]).
#[test]
fn forgiven_pixels_need_match() {
    let check = |forgiven| MaskCheck {
        wrong: 0,
        forgiven,
        first: Vec::new(),
    };
    assert!(forgiven_needs_match(&check(2), gsref::Verdict::Match).is_none());
    assert!(forgiven_needs_match(&check(2), gsref::Verdict::Tolerance).is_some());
    assert!(forgiven_needs_match(&check(0), gsref::Verdict::Tolerance).is_none());
    assert_eq!(own_part("smooth:a:b:c:M_eq=2"), "smooth:a:b:c");
    assert_eq!(own_part("smooth:a:b:c"), "smooth:a:b:c");
}

/// Строки списка `list`, которых (с тем же хешем) нет в `base`: список только уменьшается.
fn grown<'a>(list: &'a Known, base: &Known) -> Vec<(&'a Key, &'a String)> {
    list.iter()
        .filter(|(key, own)| base.get(*key) != Some(*own))
        .collect()
}

/// Правила списка известных расхождений ([`settle`], [`known_switch`], [`grown`]) на заданиях без
/// рендера; строки `shading_known.tsv` — задания A3 (список читается, даже когда
/// выключен), и список только уменьшается: каждая его строка, с тем же хешем, есть в
/// `origin/main`, если файл там уже есть.
#[test]
fn known_list_rules() {
    let key = |name: &str| (name.to_string(), "tiffsep".to_string(), 72);
    let verdict = |name: &str, differs: bool| Verdict {
        key: key(name),
        differs: differs.then(|| "свой ≠ gs".to_string()),
        own: Some("h".to_string()),
        other: Vec::new(),
    };
    let verdicts = [
        verdict("известное", true),
        verdict("новое", true),
        verdict("сошлось", false),
        verdict("ровно", false),
        verdict("изменилось", true),
    ];
    let list: Known = [
        (key("известное"), "h".to_string()),
        (key("сошлось"), "h".to_string()),
        (key("лишняя"), "h".to_string()),
        (key("изменилось"), "g".to_string()),
    ]
    .into();
    let names = |errors: &[String]| -> Vec<String> {
        errors
            .iter()
            .map(|e| e.split(' ').next().unwrap().to_string())
            .collect()
    };
    // Список выключен — ошибка на каждое расхождение.
    let (errors, forgiven) = settle(&verdicts, None, true);
    assert_eq!(
        (names(&errors), forgiven),
        (
            vec!["известное".into(), "новое".into(), "изменилось".into()],
            0
        )
    );
    // Включён: известное с тем же хешем прощено; новое, сошедшееся и известное с другим
    // хешем — ошибки, строка без задания — при полном наборе.
    let (errors, forgiven) = settle(&verdicts, Some(&list), true);
    assert_eq!(
        (names(&errors), forgiven),
        (
            vec![
                "новое".into(),
                "сошлось".into(),
                "изменилось".into(),
                "лишняя".into()
            ],
            1
        )
    );
    assert!(errors[2].contains("известное расхождение изменилось"));
    let (errors, _) = settle(&verdicts, Some(&list), false);
    assert_eq!(
        names(&errors),
        vec!["новое".to_string(), "сошлось".into(), "изменилось".into()]
    );
    // Прочая ошибка задания из списка не прощается и не считается «сошлось».
    let mut broken = verdict("известное", true);
    broken.other.push("вход изменился".into());
    let (errors, forgiven) = settle(&[broken], Some(&list), false);
    assert_eq!((errors.len(), forgiven), (1, 1));
    assert!(errors[0].contains("вход изменился") && !errors[0].contains("сошлось"));
    // Переключатель: 1, 0, нет — умолчание; другое — ошибка.
    assert_eq!(known_switch(Ok("1".into())), Ok(true));
    assert_eq!(known_switch(Ok("0".into())), Ok(false));
    assert_eq!(
        known_switch(Err(std::env::VarError::NotPresent)),
        Ok(KNOWN_DEFAULT)
    );
    for bad in ["", "yes", "true", " 1"] {
        assert!(
            known_switch(Ok(bad.into())).is_err(),
            "PDFE_SHADE_KNOWN={bad:?}"
        );
    }
    // «Только уменьшается»: строка убрана — можно; новая строка или другой хеш — нет.
    let base: Known = [(key("а"), "h".to_string()), (key("б"), "h".to_string())].into();
    let fewer: Known = [(key("а"), "h".to_string())].into();
    let rehashed: Known = [(key("а"), "g".to_string())].into();
    let more: Known = [(key("в"), "h".to_string())].into();
    assert!(grown(&fewer, &base).is_empty());
    assert_eq!(grown(&rehashed, &base).len(), 1);
    assert_eq!(grown(&more, &base).len(), 1);

    // Строки файла — задания A3 (имя с «:draft» — «черновик»).
    let file = read_known(&fs::read_to_string(KNOWN_FILE).unwrap());
    let cases = all_cases();
    let all: BTreeSet<Key> = jobs(&cases)
        .iter()
        .map(|job| {
            let (name, device, dpi) = job.key();
            (name, device.to_string(), dpi)
        })
        .collect();
    let stray: Vec<&Key> = file.keys().filter(|k| !all.contains(*k)).collect();
    assert!(
        stray.is_empty(),
        "строки shading_known.tsv без задания: {stray:?}"
    );

    // Список только уменьшается относительно `origin/main`.
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(env!("CARGO_MANIFEST_DIR"))
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
    };
    if git(&["rev-parse", "--verify", "-q", "origin/main^{commit}"]).is_none() {
        eprintln!("known_list_rules: нет git или origin/main — «только уменьшается» не проверено");
        return;
    }
    let Some(base) = git(&["show", "origin/main:./tests/shading_known.tsv"]) else {
        eprintln!("known_list_rules: в origin/main списка ещё нет");
        return;
    };
    let base = read_known(&String::from_utf8(base.stdout).unwrap());
    let added = grown(&file, &base);
    assert!(
        added.is_empty(),
        "shading_known.tsv только уменьшается: строк (или хешей) нет в origin/main: {added:?}"
    );
}

/// Т3, ревью диффа S1-73 П1 (находка 1): `/SM` узора-шейдинга без `/SM` в его `/ExtGState`
/// берётся из начала кадра, где узор поставлен цветом (ISO 32000-2 §8.7.4.1, табл. 75;
/// §11.6.7). Два пути к одному ответу: `/SM 0.5` в `gs` до `Do` формы и `/SM 0.5` в
/// `/ExtGState` узора дают одни пластины; без `/SM` — другие (допуск 0,5 меняет ступени).
#[test]
fn shading_pattern_smoothness_from_frame_start() {
    let sh = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << \
              /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> \
              /Extend [true true] >>";
    let scene = |page: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 100 100", &format!("{page}/Fm Do"));
        pdf.resources = "/XObject << /Fm 5 0 R >> /ExtGState << /G << /SM 0.5 >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
             /Resources << /Pattern << /S 6 0 R >> >>",
            b"/Pattern cs /S scn 0 0 100 100 re f",
        ));
        pdf.objects
            .push(format!("<< /PatternType 2 /Shading {sh} {ext} >>").into_bytes());
        let bytes = pdf.bytes();
        let doc = open(&bytes);
        let page = doc.page(1).expect("страница").expect("страница читается");
        let rendered = render(&doc, &page, &Options::new(72)).expect("рендер");
        plates_hash(&to_gsref(&rendered.plates))
    };
    let start = scene("/G gs ", "");
    let own = scene("", "/ExtGState << /SM 0.5 >>");
    let none = scene("", "");
    assert_eq!(start, own, "/SM из начала кадра = /SM узора");
    assert_ne!(start, none, "/SM 0.5 меняет пластины");
}
