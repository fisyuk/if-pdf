//! A5: синтетика текста с gs (бриф S1-18). Хеши пластин эталона — в `tests/text.tsv`:
//! строка на случай × устройство × разрешение — имя, устройство, dpi, sha256 входа,
//! размер, хеш набора пластин (как `tests/synthetic.tsv`) или ожидание (`not_ready`),
//! у «черновика» — `draft:` и хеш gs.
//!
//! - `hashes` — везде, без gs: свой рендер против файла.
//! - `with_gs` — на macOS: эталон gs по рецепту с картой шрифтов (Р13) против файла и
//!   против своего рендера; итог gs из таблицы §19 (K, рамка) — ещё одна проверка.
//!   Вне macOS — пропуск; `PDFE_GSREF_SKIP=1` — явный пропуск.
//! - Пересчёт файла — только из эталонов gs: `PDFE_RENDER_REGEN=1 cargo test -p
//!   ifpdf-render --test text`.
//! - `PDFE_TEXT_ONLY=<подстрока>` — только случаи с подстрокой в имени (отладка).
//!
//! Catches: a glyph raster of the own render ≠ gs (fonts, render modes, Type 3); axes: 300 dpi
//! everywhere — sub-pixel advance; 600 dpi and up for family Т, §19 Type 3 and the explicit
//! 1200/2400/4800 rows — the glyph cache threshold; `psdcmyk16` at 72 dpi — 16-bit samples
//! (S1-81-P6).

#[path = "text/build.rs"]
mod build;
#[path = "text/cases.rs"]
mod cases;
mod common;
#[path = "stroke/contour.rs"]
mod contour;
#[path = "text/families.rs"]
mod families;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Check, Equivalent, Expect};
use common::*;
use ifpdf_render::{Bits, Error, Options};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/text.tsv");
const HINT: &str = "пересчёт: PDFE_RENDER_REGEN=1 cargo test -p ifpdf-render --test text";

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

    fn bits(self) -> Bits {
        match self {
            Device::Tiffsep => Bits::Eight,
            Device::Psd16 => Bits::Sixteen,
        }
    }

    /// Байт на компоненту кадра gs.
    fn bytes(self) -> u64 {
        match self {
            Device::Tiffsep => 1,
            Device::Psd16 => 2,
        }
    }

    fn gsref(self) -> gsref::Device {
        match self {
            Device::Tiffsep => gsref::Device::Tiffsep,
            Device::Psd16 => gsref::Device::Psdcmyk16,
        }
    }
}

struct Job<'a> {
    case: &'a Case,
    device: Device,
    dpi: u32,
}

impl Job<'_> {
    fn key(&self) -> (String, &'static str, u32) {
        (self.case.name.clone(), self.device.name(), self.dpi)
    }

    fn options(&self, draft: bool) -> Options {
        let mut o = common::gs_options(self.dpi);
        o.bits = self.device.bits();
        o.draft = draft;
        o
    }

    /// Рецепт эталона при `dpi`: профили `gsref.txt` (как синтетика S1-15) и карта
    /// шрифтов (Р13); у [`Case::symbolic`] — с символьными шрифтами движка (бриф S1-74, Р6).
    fn recipe(&self, dpi: u32) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), dpi);
        r.profiles = Some(Set::Gsref.recipe());
        assert!(r.fonts);
        if self.case.symbolic {
            r.symbol_fonts = symbol_fonts();
        }
        r
    }

    /// Вход gs и его разрешение: у контура — контур кусков своей обводки при 72 dpi
    /// ([`Equivalent::Contour`]), иначе [`Case::gs_pdf`] при разрешении работы.
    fn gs_input(&self) -> Result<(Vec<u8>, u32), String> {
        match self.case.gs_pdf() {
            Some(pdf) => Ok((pdf.to_vec(), self.dpi)),
            None => contour::contour(&self.case.pdf, 1, &self.options(false))
                .1
                .map(|pdf| (pdf, 72))
                .ok_or_else(|| "контур: рендер случая не удался".to_string()),
        }
    }
}

/// Символьные шрифты движка (бриф S1-74, Р6): имя `/BaseFont` → байты `.pfa` подстановки
/// (`ifpdf_content::substitute::SYMBOLIC`, `ifpdf_font::fontmap::SYMBOLIC_FILES`).
fn symbol_fonts() -> Vec<gsref::fonts::SymbolFont> {
    ifpdf_content::substitute::SYMBOLIC
        .iter()
        .map(|(name, file)| {
            let (_, bytes) = ifpdf_font::fontmap::SYMBOLIC_FILES
                .iter()
                .find(|(f, _)| f == file)
                .expect("файл символьной подстановки");
            let name = std::str::from_utf8(name).expect("имя символьного шрифта");
            gsref::fonts::SymbolFont::new(name, std::sync::Arc::from(*bytes))
        })
        .collect()
}

fn selected(cases: Vec<Case>) -> Vec<Case> {
    match std::env::var("PDFE_TEXT_ONLY") {
        Ok(part) if !part.is_empty() => cases
            .into_iter()
            .filter(|c| part.split(',').any(|p| c.name.contains(p)))
            .collect(),
        _ => cases,
    }
}

/// Whether a job runs (S1-81-P6, audit A; a job's cost is mostly fixed, so the cut drops
/// whole jobs): the resolution rule [`families::at_resolution`] (shared with
/// `substitute.rs`); `psdcmyk16` at 72 dpi and at the explicit 1200/2400/4800-dpi rows only —
/// glyphs in K change only the sample type at 16 bits.
fn kept(case: &Case, device: Device, dpi: u32) -> bool {
    let resolution = families::at_resolution(&case.name, dpi);
    let depth = device == Device::Tiffsep || dpi == 72 || dpi >= 1200;
    resolution && depth
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
            for &dpi in &case.dpis {
                if kept(case, device, dpi) {
                    jobs.push(Job { case, device, dpi });
                }
            }
        }
    }
    jobs
}

#[derive(Clone, Debug, PartialEq)]
struct Row {
    sha256: String,
    size: String,
    hash: String,
}

fn read_file() -> BTreeMap<(String, String, u32), Row> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, device, dpi, sha256, size, hash] = cols[..] else {
            panic!("строка text.tsv: {line}")
        };
        rows.insert(
            (name.to_string(), device.to_string(), dpi.parse().unwrap()),
            Row {
                sha256: sha256.into(),
                size: size.into(),
                hash: hash.into(),
            },
        );
    }
    rows
}

fn ours(pdf: &[u8], options: &Options) -> Result<gsref::Rendered, Error> {
    rendered(pdf, options).map(|r| to_gsref(&r.plates))
}

fn rendered(pdf: &[u8], options: &Options) -> Result<ifpdf_render::Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options)
}

/// Свой рендер, сведённый к тому, что берут проверки (хеш, размер, тексты `pdf.by_standard`
/// — решение Ильи 2026-11-29 «стандарт сильнее gs»), раз на процесс для входа и настроек
/// (S1-81-P6, pattern 1: `hashes` и `with_gs` берут один рендер).
fn own(pdf: &[u8], options: &Options) -> Result<common::shared::Seen, Error> {
    common::shared::seen(pdf, options, rendered)
}

/// Прогоны, чей кадр gs ([`Case::gs_frame`]) не больше 4 ГБ, и остальные — их с gs не
/// запускаем (правило нагрузки координатора 2026-11-29), их строки файла остаются.
fn fit(jobs: Vec<Job<'_>>) -> (Vec<Job<'_>>, Vec<Job<'_>>) {
    jobs.into_iter()
        .partition(|job| job.case.gs_frame(job.dpi, job.device.bytes()) <= cases::FRAME_LIMIT)
}

/// Эталон gs: по одному процессу gs разом (решение Ильи 2026-11-29 о нагрузке), свой
/// рендер — в потоках [`parallel`].
fn reference(
    cache: &gsref::Cache,
    input: &gsref::Input,
    recipe: &gsref::Recipe,
) -> Result<gsref::Rendered, String> {
    // `PDFE_TEXT_CACHE_ONLY=1` — только записи кеша, gs не запускается (отладка, пока
    // единственный gs занят другим замером).
    if std::env::var_os("PDFE_TEXT_CACHE_ONLY").is_some()
        && !cache.entry_dir(input, 1, recipe).is_dir()
    {
        return Err("нет в кеше (PDFE_TEXT_CACHE_ONLY)".into());
    }
    static GS: Mutex<()> = Mutex::new(());
    common::shared::reference(cache, input, recipe, &GS)
        .map(|(r, _)| r)
        .map_err(|e| format!("{e:?}"))
}

/// Задания в потоках: не больше 4 (решение Ильи 2026-11-29 о нагрузке).
fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(4);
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

/// Ожидаемый отказ: `NotReady` с группой метки `label`.
fn refused(job: &Job<'_>, label: &str) -> Result<(), String> {
    match own(&job.case.pdf, &job.options(false)) {
        Err(Error::NotReady(missing)) if missing.iter().any(|m| m.task == label) => Ok(()),
        Err(e) => Err(format!("ждали NotReady «{label}», вышло {e}")),
        Ok(_) => Err(format!("ждали NotReady «{label}», вышло Ok")),
    }
}

/// Итог своей стороны: хеш (у «черновика» — `draft:` и хеш) или ожидание. У «совпал» —
/// `pdf.by_standard` есть ровно у известного расхождения со стандартом (бриф S1-18,
/// шаг 5): поведение по стандарту, где gs иначе, всегда с предупреждением, и без
/// расхождения — без него.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let draft = |r: common::shared::Seen| (r.hash.clone(), r.size());
    match &job.case.expect {
        Expect::Match => {
            let r = own(&job.case.pdf, &job.options(false)).map_err(|e| format!("рендер: {e}"))?;
            let noted = r.noted.clone();
            match (&job.case.standard, noted.is_empty()) {
                // Пункты расхождения («§9.6.6.4», «табл. 115») — в тексте предупреждения.
                (Some((_, clause)), _)
                    if !clause
                        .trim_start_matches("ISO 32000-1 ")
                        .split(", ")
                        .all(|item| noted.iter().any(|text| text.contains(item))) =>
                {
                    return Err(format!(
                        "нет pdf.by_standard с {clause}: {}",
                        noted.join(" | ")
                    ));
                }
                // Ниже 150 dpi начальное `/SA` у gs — `true`, по стандарту `false` (S1-24):
                // обводка без явного `/SA` идёт в счёт расхождений и там, где пиксели те
                // же. Как в `stroke.rs`: тот же итог и без предупреждения на входе с явным
                // `/SA false`; сверка с gs — по файлу (`hashes`, `with_gs`).
                (None, false) if job.dpi < 150 => {
                    let explicit = own(&sa_false(&job.case.pdf), &job.options(false))
                        .map_err(|e| format!("рендер с /SA false: {e}"))?;
                    if explicit.hash != r.hash || !explicit.noted.is_empty() {
                        return Err(format!(
                            "pdf.by_standard без расхождения: {}",
                            noted.join(" | ")
                        ));
                    }
                }
                (None, false) => {
                    return Err(format!(
                        "pdf.by_standard без расхождения: {}",
                        noted.join(" | ")
                    ));
                }
                _ => {}
            }
            Ok(draft(r))
        }
        Expect::NotReady(label) => refused(job, label).map(|()| ("not_ready".into(), "-".into())),
        Expect::Draft(label) => {
            refused(job, label)?;
            own(&job.case.pdf, &job.options(true))
                .map(|r| {
                    let (h, s) = draft(r);
                    (format!("draft:{h}"), s)
                })
                .map_err(|e| format!("рендер «черновика»: {e}"))
        }
    }
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: пропуск — идёт пересчёт файла");
        return;
    }
    let cases = selected(cases::all());
    let jobs = jobs(&cases);
    let file = read_file();
    let results = parallel(&jobs, |job| {
        let sha = job.case.input_sha();
        let (name, device, dpi) = job.key();
        let Some(row) = file.get(&(name.clone(), device.to_string(), dpi)) else {
            return Err(format!("{name} {device} {dpi}: нет строки в файле; {HINT}"));
        };
        if row.sha256 != sha {
            return Err(format!("{name} {device} {dpi}: вход изменился; {HINT}"));
        }
        // Контур — равносильный вход, только если свой рендер его тот же, что случая.
        if job.case.gs_pdf().is_none() {
            let mut o = common::gs_options(72);
            o.bits = job.device.bits();
            let same = job
                .gs_input()
                .and_then(|(pdf, _)| own(&pdf, &o).map_err(|e| format!("рендер контура: {e}")))
                .and_then(|theirs| {
                    let mine = own(&job.case.pdf, &job.options(false))
                        .map_err(|e| format!("рендер: {e}"))?;
                    Ok(theirs.hash == mine.hash)
                });
            match same {
                Ok(true) => {}
                Ok(false) => {
                    return Err(format!(
                        "{name} {device} {dpi}: свой рендер контура ≠ своему рендеру случая"
                    ));
                }
                Err(e) => return Err(format!("{name} {device} {dpi}: {e}")),
            }
        }
        match own_result(job) {
            Ok((hash, size))
                if hash == row.hash.strip_prefix("std:").unwrap_or(&row.hash)
                    && (size == "-" || size == row.size) =>
            {
                Ok(())
            }
            Ok((hash, size)) => Err(format!(
                "{name} {device} {dpi}: свой {hash} {size}, файл {} {}",
                row.hash, row.size
            )),
            Err(e) => Err(format!("{name} {device} {dpi}: {e}")),
        }
    });
    let errors: Vec<String> = results.into_iter().filter_map(Result::err).collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "синтетика текста: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика текста: {total} из {total} по файлу");
}

/// Число случаев: §19 — все номера 1–231, кроме 213–220 (только A3); семейства — не
/// меньше таблицы A5 брифа.
#[test]
fn counts() {
    let cases = cases::all();
    let mut numbers = std::collections::BTreeSet::new();
    for case in &cases {
        if let Some(rest) = case.name.strip_prefix("§19-") {
            let n: u32 = rest.split('-').next().unwrap().parse().unwrap();
            numbers.insert(n);
        }
    }
    let want: std::collections::BTreeSet<u32> =
        (1..=231).filter(|n| !(213..=220).contains(n)).collect();
    let lost: Vec<u32> = want.difference(&numbers).copied().collect();
    assert!(lost.is_empty(), "нет случаев §19: {lost:?}");
    let mut line = Vec::new();
    for (family, least) in [
        ("П", 40),
        ("Р", 20),
        ("Ш", 35),
        ("К", 30),
        ("О", 15),
        ("Т", 15),
        ("Н", 18),
    ] {
        let count = cases
            .iter()
            .filter(|c| c.name.starts_with(&format!("{family}-")))
            .count();
        assert!(count >= least, "семейство {family}: {count} < {least}");
        line.push(format!("{family} {count}"));
    }
    let jobs = jobs(&cases).len();
    eprintln!(
        "случаев: {} (§19 — {} номеров; {}); прогонов: {jobs}",
        cases.len(),
        numbers.len(),
        line.join(", ")
    );
}

/// Кадр страницы каждого прогона — не больше 4 ГБ (правило нагрузки 2026-11-29): высокая
/// плотность — на маленьком MediaBox; кадр страницы у gs ([`Case::gs_page`], `psdcmyk16`)
/// — не больше `-dMaxBitmap` рецепта: gs рисует страницу одним проходом, без полос.
/// Печатает наибольший кадр и прогоны, чей кадр gs ([`Case::gs_frame`]) больше 4 ГБ.
#[test]
fn frames_fit() {
    let cases = cases::all();
    let mut worst = (0u64, String::new());
    let mut over = Vec::new();
    for case in &cases {
        for &dpi in &case.dpis {
            let frame = case.frame(dpi);
            if frame > cases::FRAME_LIMIT {
                over.push(format!("{} {dpi}: {frame} байт", case.name));
            }
            let page = case.gs_page(dpi, Device::Psd16.bytes());
            if page > cases::gs_max_bitmap() {
                over.push(format!("{} {dpi}: кадр gs {page} байт — полосы", case.name));
            }
            if frame > worst.0 {
                worst = (frame, format!("{} {dpi}", case.name));
            }
        }
    }
    eprintln!("наибольший кадр страницы: {} байт — {}", worst.0, worst.1);
    let all = jobs(&cases);
    let total = all.len();
    let (_, heavy) = fit(all);
    let mut by: std::collections::BTreeMap<(&str, u32), usize> = Default::default();
    for job in &heavy {
        *by.entry((job.device.name(), job.dpi)).or_default() += 1;
    }
    eprintln!(
        "кадр gs больше 4 ГБ: {} из {total} прогонов {by:?}",
        heavy.len()
    );
    if let Some(dir) = std::env::var_os("PDFE_TEXT_DUMP") {
        for case in selected(cases.clone()) {
            fs::write(
                Path::new(&dir).join(format!("{}.pdf", case.name)),
                &case.pdf,
            )
            .unwrap();
            // Равносильный файл известного расхождения со стандартом — рядом.
            match &case.standard {
                Some((Equivalent::Page(pdf), _)) => {
                    fs::write(Path::new(&dir).join(format!("{}.std.pdf", case.name)), pdf).unwrap();
                }
                // Контур — при 72 dpi случая.
                Some((Equivalent::Contour, _)) => {
                    if let Some(pdf) = contour::contour(&case.pdf, 1, &common::gs_options(72)).1 {
                        fs::write(
                            Path::new(&dir).join(format!("{}.std72.pdf", case.name)),
                            pdf,
                        )
                        .unwrap();
                    }
                }
                None => {}
            }
        }
    }
    if std::env::var_os("PDFE_TEXT_FRAMES").is_some() {
        for case in &cases {
            for &dpi in case.dpis.iter().filter(|d| **d >= 1200) {
                eprintln!(
                    "{} {dpi}: {:?} pt, {} байт",
                    case.name,
                    case.size,
                    case.frame(dpi)
                );
            }
        }
    }
    assert!(over.is_empty(), "кадр не по правилу:\n{}", over.join("\n"));
}

/// Метод e12 (семейство Н): невстроенный шрифт по карте и встроенный Liberation дают
/// одни пиксели — в файле (эталоны gs) хеши пар равны; свои равны файлу (`hashes`).
#[test]
fn same_pixels() {
    let cases = cases::all();
    let file = read_file();
    let mut pairs = 0;
    for case in cases.iter().filter(|c| c.same.is_some()) {
        let other = case.same.as_deref().unwrap();
        for device in Device::ALL {
            // The jobs of the axis rule ([`kept`]) only: the file has no other rows.
            for &dpi in case.dpis.iter().filter(|&&dpi| kept(case, device, dpi)) {
                let row = |name: &str| file.get(&(name.to_string(), device.name().into(), dpi));
                let (Some(a), Some(b)) = (row(&case.name), row(other)) else {
                    panic!(
                        "{} {} {dpi}: нет строк пары; {HINT}",
                        case.name,
                        device.name()
                    );
                };
                assert_eq!(
                    a.hash,
                    b.hash,
                    "{} = {other}, {} {dpi}",
                    case.name,
                    device.name()
                );
                pairs += 1;
            }
        }
    }
    assert!(pairs > 0);
}

/// Растры плоскости в PGM: свой и эталон.
fn dump(dir: &Path, name: &str, ours: &gsref::Rendered, reference: &gsref::Rendered) {
    for (tag, r) in [("ours", ours), ("gs", reference)] {
        for (k, plane) in r.plates.iter().enumerate() {
            let bytes: Vec<u8> = match &plane.ink {
                gsref::Samples::U8(v) => v.iter().map(|x| 255 - x).collect(),
                gsref::Samples::U16(v) => v.iter().map(|x| 255 - (x >> 8) as u8).collect(),
            };
            let mut out = format!("P5\n{} {}\n255\n", r.width, r.height).into_bytes();
            out.extend_from_slice(&bytes);
            let _ = fs::write(dir.join(format!("{name}-{tag}-{k}.pgm")), out);
        }
    }
}

/// Закрашенные пиксели пластины `k` (0 — C, 1 — M, 3 — K) и рамка (столбцы, строки).
/// Рамка: (первый, последний) столбец и строка.
type Frame = ((i32, i32), (i32, i32));

fn painted(r: &gsref::Rendered, k: usize) -> (u64, Option<Frame>) {
    let Some(plane) = r.plates.get(k) else {
        return (0, None);
    };
    let w = r.width as usize;
    let on: Vec<usize> = match &plane.ink {
        gsref::Samples::U8(v) => v
            .iter()
            .enumerate()
            .filter(|(_, x)| **x != 0)
            .map(|(i, _)| i)
            .collect(),
        gsref::Samples::U16(v) => v
            .iter()
            .enumerate()
            .filter(|(_, x)| **x != 0)
            .map(|(i, _)| i)
            .collect(),
    };
    if on.is_empty() {
        return (0, None);
    }
    let cols = on.iter().map(|i| (i % w) as i32);
    let rows = on.iter().map(|i| (i / w) as i32);
    let frame = (
        (cols.clone().min().unwrap(), cols.max().unwrap()),
        (rows.clone().min().unwrap(), rows.max().unwrap()),
    );
    (on.len() as u64, Some(frame))
}

/// Итог таблицы §19 против эталона gs.
fn table(check: &Check, r: &gsref::Rendered) -> Result<(), String> {
    let mut errors = Vec::new();
    for (k, want, name) in [(3, check.k, "K"), (0, check.c, "C"), (1, check.m, "M")] {
        if let Some(want) = want {
            let (got, _) = painted(r, k);
            if got != want {
                errors.push(format!("{name} {got}, в таблице {want}"));
            }
        }
    }
    let (_, frame) = painted(r, 3);
    if let Some(cols) = check.cols
        && frame.map(|f| f.0) != Some(cols)
    {
        errors.push(format!(
            "столбцы K {:?}, в таблице {cols:?}",
            frame.map(|f| f.0)
        ));
    }
    if let Some(rows) = check.rows
        && frame.map(|f| f.1) != Some(rows)
    {
        errors.push(format!(
            "строки K {:?}, в таблице {rows:?}",
            frame.map(|f| f.1)
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(", "))
    }
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    let cases = selected(cases::all());
    let (jobs, heavy) = fit(jobs(&cases));
    let cache = cache();
    let inputs = Temp::new("text-inputs");
    let out = Temp::new("text-diff");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    struct Res {
        line: Option<String>,
        error: Option<String>,
        table: Option<String>,
    }
    let results = parallel(&jobs, |job| {
        let (name, device, dpi) = job.key();
        let sha = job.case.input_sha();
        let draft = match &job.case.expect {
            Expect::NotReady(_) => {
                let line = match own_result(job) {
                    Ok((hash, size)) => format!("{name}\t{device}\t{dpi}\t{sha}\t{size}\t{hash}"),
                    Err(e) => format!("{name}\t{device}\t{dpi}\t{sha}\t-\tошибка: {e}"),
                };
                let error = own_result(job)
                    .err()
                    .map(|e| format!("{name} {device} {dpi}: {e}"));
                return Res {
                    line: Some(line),
                    error,
                    table: None,
                };
            }
            Expect::Draft(_) => true,
            Expect::Match => false,
        };
        let (pdf, gs_dpi) = match job.gs_input() {
            Ok(v) => v,
            Err(e) => {
                return Res {
                    line: None,
                    error: Some(format!("{name} {device} {dpi}: {e}")),
                    table: None,
                };
            }
        };
        let input = input(&inputs.0, &name, &pdf);
        let reference = match reference(&cache, &input, &job.recipe(gs_dpi)) {
            Ok(r) => r,
            Err(e) => {
                return Res {
                    line: None,
                    error: Some(format!("{name} {device} {dpi}: нет эталона gs: {e}")),
                    table: None,
                };
            }
        };
        let gs_hash = plates_hash(&reference);
        let size = format!("{}x{}", reference.width, reference.height);
        let stored = if draft {
            format!("draft:{gs_hash}")
        } else if job.case.standard.is_some() {
            // Известное расхождение gs со стандартом: хеш gs на равносильном файле.
            format!("std:{gs_hash}")
        } else {
            gs_hash.clone()
        };
        let line = format!("{name}\t{device}\t{dpi}\t{sha}\t{size}\t{stored}");
        let mut errors = Vec::new();
        if !regen {
            match file.get(&(name.clone(), device.to_string(), dpi)) {
                Some(row) if row.sha256 == sha && row.hash == stored => {}
                Some(row) if row.sha256 != sha => errors.push(format!("вход изменился; {HINT}")),
                Some(_) => errors.push(format!("эталон изменился; {HINT}")),
                None => errors.push(format!("нет строки в файле; {HINT}")),
            }
        }
        if draft && let Err(e) = own_result(job).map(|_| ()) {
            errors.push(e);
        }
        // Обводка текста по стандарту (бриф S1-18, шаг 5): режим gs (`Options::gs_mode`)
        // на исходном файле — побайтно gs, и правило стандарта меняет итог.
        if let Some((_, clause)) = &job.case.standard
            && *clause == cases::TEXT_STROKE
            && let Err(e) = gs_mode_check(job, &cache, &inputs.0)
        {
            errors.push(e);
        }
        if let Some(page) = &job.case.gs_reading
            && let Err(e) = gs_reading_check(job, page, &cache, &inputs.0)
        {
            errors.push(e);
        }
        match own(&job.case.pdf, &job.options(draft)) {
            Ok(seen) if seen.hash != gs_hash => {
                // The raster of the difference: the same render again (principle 5).
                match ours(&job.case.pdf, &job.options(draft)) {
                    Ok(side) => {
                        let results = gsref::compare(&side, &reference, &thresholds);
                        let diff: Vec<String> = results
                            .units
                            .iter()
                            .filter(|u| u.diff > 0)
                            .map(|u| {
                                format!(
                                    "{} diff {} real {}",
                                    String::from_utf8_lossy(&u.name),
                                    u.diff,
                                    u.real
                                )
                            })
                            .collect();
                        let stem = format!("{name}-{device}-{dpi}");
                        dump(&out.0, &stem, &side, &reference);
                        errors.push(format!(
                            "свой ≠ gs: {:?}, размер {}x{} / {size}; {}",
                            results.verdict(),
                            side.width,
                            side.height,
                            diff.join(", ")
                        ));
                    }
                    Err(e) => errors.push(format!("рендер: {e}")),
                }
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("рендер: {e}")),
        }
        let table = match &job.case.check {
            Some(check) if check.dpi == dpi && job.device == Device::Tiffsep => {
                table(check, &reference)
                    .err()
                    .map(|e| format!("{name}: {e}"))
            }
            _ => None,
        };
        Res {
            line: Some(line),
            error: (!errors.is_empty())
                .then(|| format!("{name} {device} {dpi}: {}", errors.join("; "))),
            table,
        }
    });
    let errors: Vec<String> = results.iter().filter_map(|r| r.error.clone()).collect();
    let tables: Vec<String> = results.iter().filter_map(|r| r.table.clone()).collect();
    if !tables.is_empty() {
        eprintln!(
            "итог gs против таблицы §19 — {} расхождений (measurements.md):\n{}",
            tables.len(),
            tables.join("\n")
        );
    }
    if regen {
        // Пересчёт части (`PDFE_TEXT_ONLY`) оставляет прочие строки файла; порядок —
        // порядок случаев.
        let fresh: BTreeMap<(String, String, u32), String> = results
            .iter()
            .filter_map(|r| r.line.clone())
            .map(|line| {
                let cols: Vec<&str> = line.split('\t').collect();
                (
                    (
                        cols[0].to_string(),
                        cols[1].to_string(),
                        cols[2].parse().unwrap(),
                    ),
                    line,
                )
            })
            .collect();
        let all = cases::all();
        let mut text = String::from(
            "# Синтетика текста S1-18 (бриф A5): имя\tустройство\tdpi\tsha256 входа\t\
             размер\tхеш пластин gs или ожидание; std: — хеш gs на равносильном файле \
             (расхождение gs со стандартом). Пересчёт — только из эталонов gs.\n",
        );
        for job in self::jobs(&all) {
            let (name, device, dpi) = job.key();
            let key = (name, device.to_string(), dpi);
            let line = match (fresh.get(&key), file.get(&key)) {
                (Some(line), _) => line.clone(),
                (None, Some(row)) => format!(
                    "{}\t{}\t{}\t{}\t{}\t{}",
                    key.0, key.1, key.2, row.sha256, row.size, row.hash
                ),
                (None, None) => continue,
            };
            text.push_str(&line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("text.tsv пересчитан");
    }
    let total = jobs.len();
    if !heavy.is_empty() {
        eprintln!(
            "не запущено с gs — кадр gs больше 4 ГБ: {} прогонов",
            heavy.len()
        );
    }
    if errors.is_empty() {
        eprintln!("синтетика текста с gs: {total} из {total}");
        return;
    }
    let kept: PathBuf = out.keep();
    panic!(
        "синтетика текста с gs: {} из {total} не так (растры — {}):\n{}",
        errors.len(),
        kept.display(),
        errors.join("\n")
    );
}

/// Режим gs у известного расхождения обводки текста: свой рендер исходного файла с
/// правилами gs (перо Trm × CTM, пунктир в пространстве текста, строка заливкой, затем
/// обводкой) равен gs на нём же, а рендер по стандарту — нет.
fn gs_mode_check(job: &Job<'_>, cache: &gsref::Cache, dir: &Path) -> Result<(), String> {
    let (name, ..) = job.key();
    let input = input(dir, &name, &job.case.pdf);
    let reference = reference(cache, &input, &job.recipe(job.dpi))
        .map_err(|e| format!("нет эталона gs исходного: {e}"))?;
    let mut o = job.options(false);
    common::gs_rules(&mut o, true);
    let gs_mode = own(&job.case.pdf, &o).map_err(|e| format!("режим gs: {e}"))?;
    let mine = own(&job.case.pdf, &job.options(false)).map_err(|e| format!("рендер: {e}"))?;
    if gs_mode.hash != plates_hash(&reference) {
        return Err("режим gs ≠ gs на исходном файле".into());
    }
    if gs_mode.hash == mine.hash {
        return Err("по стандарту = режим gs: правило ничего не меняет".into());
    }
    Ok(())
}

/// Бриф S1-74, A3 (режима gs выбора глифа нет): gs на исходном файле — побайтно свой
/// рендер страницы чтения gs, и правило стандарта меняет итог.
fn gs_reading_check(
    job: &Job<'_>,
    page: &[u8],
    cache: &gsref::Cache,
    dir: &Path,
) -> Result<(), String> {
    let (name, ..) = job.key();
    let input = input(dir, &name, &job.case.pdf);
    let reference = reference(cache, &input, &job.recipe(job.dpi))
        .map_err(|e| format!("нет эталона gs исходного: {e}"))?;
    let reading = own(page, &job.options(false)).map_err(|e| format!("чтение gs: {e}"))?;
    let mine = own(&job.case.pdf, &job.options(false)).map_err(|e| format!("рендер: {e}"))?;
    if reading.hash != plates_hash(&reference) {
        return Err("чтение gs ≠ gs на исходном файле".into());
    }
    if reading.hash == mine.hash {
        return Err("по стандарту = чтение gs: правило ничего не меняет".into());
    }
    Ok(())
}

/// A5, один прогон: эталон случаев без невстроенных шрифтов по рецепту без карты — тот
/// же, что в файле (карта меняет только невстроенные). `cargo test -p ifpdf-render --test
/// text -- --ignored without_map`.
#[test]
#[ignore]
fn without_map() {
    if !gs_ready("without_map") {
        return;
    }
    let cases: Vec<Case> = selected(cases::all())
        .into_iter()
        .filter(|c| !c.unembedded && !matches!(c.expect, Expect::NotReady(_)))
        .collect();
    let (jobs, _) = fit(jobs(&cases));
    let cache = cache();
    let inputs = Temp::new("text-nomap");
    let file = read_file();
    let errors: Vec<String> = parallel(&jobs, |job| {
        let (name, device, dpi) = job.key();
        let (pdf, gs_dpi) = match job.gs_input() {
            Ok(v) => v,
            Err(e) => return Some(format!("{name} {device} {dpi}: {e}")),
        };
        let input = input(&inputs.0, &name, &pdf);
        let mut recipe = job.recipe(gs_dpi);
        recipe.fonts = false;
        let reference = match reference(&cache, &input, &recipe) {
            Ok(r) => r,
            Err(e) => return Some(format!("{name} {device} {dpi}: нет эталона: {e}")),
        };
        let hash = plates_hash(&reference);
        let row = file.get(&(name.clone(), device.to_string(), dpi))?;
        let stored = row
            .hash
            .strip_prefix("draft:")
            .or_else(|| row.hash.strip_prefix("std:"))
            .unwrap_or(&row.hash);
        (stored != hash).then(|| format!("{name} {device} {dpi}: без карты другой эталон"))
    })
    .into_iter()
    .flatten()
    .collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "без карты: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("без карты: {total} из {total} — тот же эталон");
}

/// Обводка текста под компоновщиком (бриф S1-20, шаг 5г): у текста без своей
/// прозрачности (`ca`, `CA` 1, Normal) режимы 1 и 2 на странице с компоновщиком
/// (`/ca 0.999` в ресурсах, не используется) дают те же пластины, что на странице без
/// него — обводка глифа как объединение кусков, составленное один раз (ISO 32000-1
/// §11.6.2), и заливка, затем обводка по глифу (§9.3.6) при разных цветах и перекрытии
/// глифов; в режиме gs — то же. Под компоновщиком нет ни отказа, ни пропуска.
#[test]
fn text_stroke_under_compositor_equals_plain() {
    let page = |mode: u8, compositor: bool| {
        let mut page = build::Page::new(
            120.0,
            60.0,
            vec![cases::ls_font()],
            format!("0 1 0 0 k 0 0 0 1 K 3 w BT /F0 40 Tf -12 Tc 10 12 Td {mode} Tr (HAV) Tj ET"),
        );
        if compositor {
            page.resources = "/ExtGState << /On << /ca 0.999 >> >>".into();
        }
        page.bytes()
    };
    for mode in [1u8, 2] {
        for gs in [false, true] {
            let mut options = common::gs_options(150);
            common::gs_rules(&mut options, gs);
            let rendered = |pdf: &[u8]| {
                let doc = open(pdf);
                let page = doc.page(1).unwrap().unwrap();
                render(&doc, &page, &options).unwrap()
            };
            let plain = rendered(&page(mode, false));
            let composed = rendered(&page(mode, true));
            assert!(
                composed.skipped.is_empty(),
                "режим {mode}, gs {gs}: {:?}",
                composed.skipped
            );
            assert_eq!(
                plates_hash(&to_gsref(&composed.plates)),
                plates_hash(&to_gsref(&plain.plates)),
                "режим {mode}, gs {gs}"
            );
        }
    }
}

/// Покраска пластины K: да/нет по пикселям, ширина и высота.
fn black(plates: &ifpdf_render::Plates) -> (Vec<bool>, usize, usize) {
    let ink = match &plates.planes[3].samples {
        ifpdf_render::Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        ifpdf_render::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    };
    (ink, plates.width as usize, plates.height as usize)
}

/// Отрезки краски строки `y`: `[начало, конец)`.
fn row_runs(ink: &[bool], width: usize, y: usize) -> Vec<(usize, usize)> {
    let row = &ink[y * width..(y + 1) * width];
    let mut runs = Vec::new();
    let mut x = 0;
    while x < width {
        if row[x] {
            let start = x;
            while x < width && row[x] {
                x += 1;
            }
            runs.push((start, x));
        } else {
            x += 1;
        }
    }
    runs
}

/// Обводка пути глифа при Trm не подобия (ревью диффа шага 5, п. 1): перо — CTM с
/// толщиной `w` (ISO 32000-1 §9.3.6: «parameters affecting those operations, such as
/// line width, shall be interpreted in user space rather than in text space»). `4 w`,
/// `50 Tz`, косая Tm (вертикальный край глифа наклонён на θ, tg θ = 0.25; горизонтальный
/// остаётся горизонтальным), `1 Tr (I) Tj`: полоса обводки по нормали к краю — поперёк
/// ножки и поперёк верхнего края — одна и та же, W = 4·dpi/72, при 72 и 300 dpi. Отрезок
/// пикселей поперёк полосы ширины W' (по строке у ножки W' = W / cos θ, по столбцу у края
/// W' = W) при покраске куска обводки «любой частью» (`research/21` §4, S1-24) —
/// от ⌈W'⌉ до ⌈W'⌉ + 1, то есть W' + 1 ± 1. Перо gs (Trm × CTM: круг радиуса
/// h' = |Trm⁻¹·(hw, 0)| = 2h / size в пространстве текста) при `50 Tz` вдвое толще
/// поперёк горизонтального края: откат «перо Trm × CTM» тест валит.
#[test]
fn text_stroke_pen_in_user_space() {
    const SKEW: f64 = 0.25;
    let content = format!("0 0 0 1 K 4 w BT /F0 300 Tf 50 Tz 1 0 {SKEW} 1 40 50 Tm 1 Tr (I) Tj ET");
    let pdf = build::Page::new(200.0, 300.0, vec![cases::ls_font()], content).bytes();
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let cos = 1.0 / (1.0 + SKEW * SKEW).sqrt();
    for dpi in [72u32, 300] {
        let rendered = render(&doc, &page, &common::gs_options(dpi)).unwrap();
        let (ink, width, height) = black(&rendered.plates);
        let band = 4.0 * f64::from(dpi) / 72.0;
        let rows: Vec<usize> = (0..height)
            .filter(|&y| ink[y * width..(y + 1) * width].iter().any(|&on| on))
            .collect();
        let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else {
            panic!("{dpi} dpi: обводки нет");
        };
        // Ножка: посередине высоты — две полосы (левый и правый края).
        let mid = row_runs(&ink, width, (top + bottom) / 2);
        assert_eq!(mid.len(), 2, "{dpi} dpi: строка посередине {mid:?}");
        let any_part = |run: usize, exact: f64| (run as f64 - (exact + 1.0)).abs() <= 1.0;
        for (a, b) in &mid {
            assert!(
                any_part(b - a, band / cos),
                "{dpi} dpi: полоса ножки по строке {} px, ждали {:.2} + 1 ± 1",
                b - a,
                band / cos
            );
        }
        // Верхний край: столбец посередине между полосами ножки ниже края (на три
        // толщины: и полоса пера gs вдвое толще — ниже).
        let below = row_runs(&ink, width, top + (3.0 * band).ceil() as usize);
        assert_eq!(below.len(), 2, "{dpi} dpi: строка под краем {below:?}");
        let x = (below[0].1 + below[1].0) / 2;
        let Some(start) = (0..height).find(|&y| ink[y * width + x]) else {
            panic!("{dpi} dpi: в столбце {x} краски нет");
        };
        let across = (start..height).take_while(|&y| ink[y * width + x]).count();
        assert!(
            any_part(across, band),
            "{dpi} dpi: полоса верхнего края {across} px, ждали {band:.2} + 1 ± 1"
        );
    }
}

/// Обводка пути глифа, не нарисовавшая ничего (глиф за страницей), — не в счёт
/// расхождений и без записи `pdf.by_standard` (ревью диффа шага 5, п. 2); та же обводка
/// на странице — в счёте и с записью.
#[test]
fn text_stroke_off_page_not_counted() {
    let page = |x: u32| {
        build::Page::new(
            200.0,
            300.0,
            vec![cases::ls_font()],
            format!("0 0 0 1 K 4 w BT /F0 300 Tf 50 Tz 1 0 0.25 1 {x} 50 Tm 1 Tr (I) Tj ET"),
        )
        .bytes()
    };
    let noted = |r: &ifpdf_render::Rendered| {
        r.warnings
            .iter()
            .any(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains("§9.3.6 text stroke"))
    };
    let run = |pdf: &[u8]| {
        let doc = open(pdf);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &common::gs_options(72)).unwrap()
    };
    let on = run(&page(40));
    assert!(
        on.spent.text_stroke_gs_differs > 0 && noted(&on),
        "{:?}",
        on.warnings
    );
    let off = run(&page(1000));
    assert_eq!(off.spent.text_stroke_gs_differs, 0);
    assert!(!noted(&off), "{:?}", off.warnings);
}

/// Перо gs за пределом f32 (Trm порядка 10⁻³⁹: h' = |Trm⁻¹·(hw, 0)| = ∞) — ветка
/// стандарта, а не отказ страницы пределом толщины (ревью диффа шага 5, п. 4); и в
/// режиме gs.
#[test]
fn text_stroke_tiny_trm_renders() {
    let tiny = format!("0.{}1", "0".repeat(19));
    let pdf = build::Page::new(
        100.0,
        100.0,
        vec![cases::ls_font()],
        format!("0 0 0 1 K 4 w BT /F0 {tiny} Tf {tiny} 0 0 {tiny} 50 50 Tm 1 Tr (I) Tj ET"),
    )
    .bytes();
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    for gs in [false, true] {
        let mut options = common::gs_options(72);
        common::gs_rules(&mut options, gs);
        if let Err(e) = render(&doc, &page, &options) {
            panic!("режим gs {gs}: {e:?}");
        }
    }
}

/// Режимы 2 и 6 под компоновщиком (шаг 5г S1-20): каждый глиф — свой объект (заливка и
/// обводка — одним), как у режима 0 (ревью диффа шага 5, п. 5). Под мягкой маской при
/// `/TK false` перекрытие двух глифов показа — запись «по стандарту» (§9.3.8), а не
/// «части одного глифа» без модели: записи и пропуски компоновщика — те же, что у
/// режима 0.
#[test]
fn text_fill_stroke_glyphs_under_compositor() {
    let page = |mode: u8| {
        let mut page = build::Page::new(
            200.0,
            100.0,
            vec![cases::ls_font()],
            format!("/M gs 0 0 0 1 k 0 0 0 1 K BT /F0 60 Tf -20 Tc 10 20 Td {mode} Tr (HH) Tj ET"),
        );
        page.resources = "/ExtGState << /M << /SMask << /S /Luminosity /G {o0} 0 R >> \
                          /TK false >> >>"
            .into();
        page.objects = vec![build::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency \
             /CS /DeviceGray >>",
            b"0.6 g 0 0 200 100 re f",
        )];
        page.bytes()
    };
    let mut options = common::gs_options(72);
    options.draft = true;
    let notes = |mode: u8| {
        let doc = open(&page(mode));
        let page = doc.page(1).unwrap().unwrap();
        let r = render(&doc, &page, &options).unwrap();
        let standard: Vec<String> = r
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains("§9.3.8"))
            .map(|w| w.text.clone())
            .collect();
        let kinds: Vec<String> = r
            .skipped
            .iter()
            .flat_map(|m| m.kinds.iter().cloned())
            .collect();
        (standard, kinds)
    };
    let fill = notes(0);
    assert!(!fill.0.is_empty(), "режим 0: записи §9.3.8 нет");
    assert_eq!(notes(2), fill);
}

/// Сверка перекрытий глифов показа в режиме 2 под компоновщиком (ревью диффа шага 5г,
/// п. 1): «H» 40 pt, глифы друг на друге (`Tc` = −ширина), `ca CA 0.5`, 150 dpi.
/// - `TK` false, одна краска: перекрытие — запись при втором глифе, дальше сверки нет —
///   прирост работы от 8 к 16 глифам тот же, что при `TK` true (сверки нет вовсе);
/// - `TK` true, разные краски (заливка поверх обводки предыдущего — без записи, сверка
///   идёт до конца): пересечения — в работе, копии глифов — в памяти страницы: больше,
///   чем у той же страницы с одной краской;
/// - под мягкой маской (`TK` false; своя сверка компоновщика): прирост работы и памяти
///   от 8 к 16 глифам больше, чем без маски.
#[test]
fn glyph_overlap_watch_counted() {
    let spent = |tk: bool, inks: &str, n: usize, mask: bool| -> ifpdf_render::Spent {
        let show = "H".repeat(n);
        let mut page = build::Page::new(
            120.0,
            60.0,
            vec![cases::ls_font()],
            format!("/E gs {inks} 1 w BT /F0 40 Tf -28.88 Tc 10 12 Td 2 Tr ({show}) Tj ET"),
        );
        let smask = if mask {
            "/SMask << /S /Luminosity /G {o0} 0 R >> "
        } else {
            ""
        };
        page.resources = format!("/ExtGState << /E << /ca 0.5 /CA 0.5 {smask}/TK {tk} >> >>");
        if mask {
            page.objects = vec![build::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 120 60] /Group << /S /Transparency \
                 /CS /DeviceGray >>",
                b"0.6 g 0 0 120 60 re f",
            )];
        }
        let doc = open(&page.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = common::gs_options(150);
        options.draft = true;
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        assert!(result.is_ok(), "{:?}", result.err());
        spent
    };
    let one = "0 0 0 1 k 0 0 0 1 K";
    let two = "1 0 0 0 k 0 0 0 1 K";
    let grow = |tk: bool, inks: &str, mask: bool| {
        let (a, b) = (spent(tk, inks, 8, mask), spent(tk, inks, 16, mask));
        (b.work - a.work, b.memory as i64 - a.memory as i64)
    };
    let plain = grow(true, one, false);
    assert_eq!(grow(false, one, false).0, plain.0, "сверка после записи");
    let (watched, quiet) = (spent(true, two, 16, false), spent(true, one, 16, false));
    assert!(
        watched.work > quiet.work,
        "пересечения вне работы: {} = {}",
        watched.work,
        quiet.work
    );
    assert!(
        watched.memory > quiet.memory,
        "копии глифов вне памяти: {} = {}",
        watched.memory,
        quiet.memory
    );
    let masked = grow(false, one, true);
    assert!(
        masked.0 > plain.0,
        "под маской: работа {} против {}",
        masked.0,
        plain.0
    );
    assert!(
        masked.1 > plain.1,
        "под маской: память {} против {}",
        masked.1,
        plain.1
    );
}

/// Предупреждения класса 2 о шрифтах (ревью диффа шага 5, п. 6): 2 000 словарей
/// невстроенного `/Helvetica` — одна запись о подстановке (тот же текст); 150 словарей с
/// разными `/BaseFont` и одной программой TrueType под ключом `/FontFile3 /Type1C` (тип
/// не по ключу) — 100 записей и строка счёта «ещё 50».
#[test]
fn font_notes_bounded() {
    let notes = |pdf: &Pdf| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let r = render(&doc, &page, &common::gs_options(72)).unwrap();
        r.warnings
            .into_iter()
            .filter(|w| w.code == "pdf.content")
            .map(|w| w.text)
            .collect::<Vec<_>>()
    };
    let shows = |n: usize| -> String {
        (0..n)
            .map(|k| format!("BT /F{k} 10 Tf 10 10 Td (a) Tj ET "))
            .collect()
    };
    let mut same = Pdf::new("0 0 100 100", &shows(2_000));
    let fonts: String = (0..2_000)
        .map(|k| format!("/F{k} << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> "))
        .collect();
    same.resources = format!("/Font << {fonts}>>");
    let same = notes(&same);
    let substituted = same
        .iter()
        .filter(|t| t.contains("is not embedded: substituted"))
        .count();
    assert_eq!(substituted, 1, "{same:?}");
    let mut many = Pdf::new("0 0 100 100", &shows(150));
    let fonts: String = (0..150)
        .map(|k| {
            format!(
                "/F{k} << /Type /Font /Subtype /Type1 /BaseFont /PdfeKey{k} /FirstChar 97 \
                 /LastChar 97 /Widths [556] /FontDescriptor 6 0 R >> "
            )
        })
        .collect();
    many.resources = format!("/Font << {fonts}>>");
    many.objects = vec![
        stream("/Subtype /Type1C", &build::ls()),
        b"<< /Type /FontDescriptor /FontName /PdfeKey /Flags 32 /FontBBox [0 0 1000 1000] \
           /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 \
           /FontFile3 5 0 R >>"
            .to_vec(),
    ];
    let many = notes(&many);
    let keyed = many
        .iter()
        .filter(|t| t.contains("is not of the type"))
        .count();
    assert_eq!(keyed, 100, "{}", many.len());
    assert!(
        many.iter().any(|t| t.starts_with("50 more font warnings")),
        "{:?}",
        many.iter()
            .filter(|t| !t.contains("is not of the type"))
            .collect::<Vec<_>>()
    );
}

/// A10: страница текста четырёх видов (TrueType, Type 1, CFF, Type 3; кегли 3–40 pt,
/// повороты): два рендера и восемь потоков — равные хеши; ёмкость кешей шрифтов 1 МиБ и
/// 64 МиБ — равные хеши.
#[test]
fn deterministic_threads_and_cache() {
    let mut content = String::from("BT ");
    for k in 0..40u32 {
        let font = k % 4;
        let size = 3.0 + f64::from(k) * 0.93;
        let angle = f64::from(k) * 0.37;
        let (s, c) = angle.sin_cos();
        content.push_str(&format!(
            "/F{font} {size:.2} Tf {:.4} {:.4} {:.4} {:.4} {} {} Tm (Hamburgefonstiv) Tj ",
            c,
            s,
            -s,
            c,
            30 + (k * 37) % 500,
            30 + (k * 53) % 700
        ));
    }
    content.push_str("ET");
    let type3 = cases::type3(&[(b'H', "500 0 0 0 400 700 d1 0 0 400 700 re f")]);
    let page = build::Page::new(
        595.0,
        842.0,
        vec![cases::ls_font(), cases::t1_font(), cases::cff_font(), type3],
        content,
    );
    let pdf = page.bytes();
    let doc = open(&pdf);
    let hash = |options: &Options| {
        let page = doc.page(1).unwrap().unwrap();
        plates_hash(&to_gsref(&render(&doc, &page, options).unwrap().plates))
    };
    let base = common::gs_options(150);
    let one = hash(&base);
    assert_eq!(hash(&base), one);
    let threads: std::collections::BTreeSet<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| hash(&base))).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(threads.into_iter().collect::<Vec<_>>(), vec![one.clone()]);
    for cache in [1 << 20, 64 << 20] {
        let mut o = common::gs_options(150);
        o.fonts.cache = cache;
        assert_eq!(hash(&o), one, "ёмкость кешей {cache}");
    }
    // Ёмкость 16 КиБ: грани вытесняются и открываются снова (`programs` растёт), итог тот же.
    let programs = |options: &Options| {
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, options).unwrap().spent.fonts.programs
    };
    let mut small = common::gs_options(150);
    small.fonts.cache = 16 << 10;
    assert_eq!(hash(&small), one);
    assert!(programs(&small) > programs(&base));
}
