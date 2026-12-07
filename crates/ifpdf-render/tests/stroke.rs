//! A3 обводки (бриф S1-24, Р16): хеши пластин эталона — в `tests/stroke.tsv`, строка на
//! случай × устройство × разрешение: имя, устройство, dpi, sha256 входа, размер, хеш
//! набора пластин (как `synthetic.rs` S1-14). Случаи — `tests/stroke/cases.rs`.
//!
//! - `hashes` — везде, без gs: свой рендер против файла.
//! - `with_gs` — на macOS: эталон gs (кеш основной копии или `PDFE_GSREF_CACHE`) против
//!   файла и против своего рендера; расхождение — классы `gsref::compare` и растры во
//!   временной папке. Вне macOS — пропуск; `PDFE_GSREF_SKIP=1` — явный пропуск. gs — один
//!   процесс разом, свой рендер — в четырёх потоках (решение Ильи 2026-11-29).
//! - Пересчёт файла — только из эталонов gs: `PDFE_RENDER_REGEN=1 cargo test --release
//!   -p ifpdf-render --test stroke`.
//! - Вход gs (sha256 в файле) ниже 150 dpi — случай с явным `/SA false` в начале
//!   ([`sa_false`]: начальное `/SA` по ISO 32000-1 — `false`, gs там включает подгонку
//!   сам); у известного расхождения — равносильный вход `cases::Standard` (у тонкой
//!   ненулевой обводки — контур кусков заливкой при 72 dpi, [`contour`]).
//! - Зерно ревьюера для семейства Л: `PDFE_RENDER_SEED=<n>` — его случаи сверяются с gs
//!   без файла.
//!
//! Отношения без gs (A2) и детерминизм (A7) — тесты ниже.
//!
//! Catches: a stroke raster of the own render ≠ gs (widths, dashes, joins, stroke adjust);
//! axes: every case's resolutions on `tiffsep` — stroke adjust reads the scale; `psdcmyk16`
//! for the first case of every family — 16-bit samples (S1-81-P6).

#[path = "stroke/cases.rs"]
mod cases;
mod common;
#[path = "stroke/contour.rs"]
mod contour;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Equivalent};
use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Samples};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/stroke.tsv");
/// Замок эталона: не больше одного процесса gs разом.
static GS_ONE: Mutex<()> = Mutex::new(());

const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test stroke";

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

    fn options(&self) -> Options {
        let mut o = common::gs_options(self.dpi);
        o.bits = self.device.bits();
        o.draft = self.case.draft;
        o
    }

    fn recipe(&self, dpi: u32) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), dpi);
        r.profiles = Some(Set::Gsref.recipe());
        r
    }
}

/// Family of a case: its name up to the first `-` (`S-А1` — S, `Т-З1-1` — Т, `Л-порог-72` —
/// Л).
fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// The jobs (S1-81-P6, audit A): `psdcmyk16` only for the first case of every family, at all
/// its resolutions — a stroke in K changes only the sample type at 16 bits; `tiffsep` for every
/// case and resolution (stroke adjust below 150 dpi reads the scale).
fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for case in cases {
        let first = seen.insert(family(&case.name).to_string());
        for device in Device::ALL {
            if device != Device::Tiffsep && !first {
                continue;
            }
            for &dpi in &case.dpis {
                jobs.push(Job { case, device, dpi });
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
            panic!("строка stroke.tsv: {line}")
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

fn rendered(pdf: &[u8], options: &Options) -> Result<Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options)
}

fn ours(pdf: &[u8], options: &Options) -> Result<gsref::Rendered, Error> {
    rendered(pdf, options).map(|r| to_gsref(&r.plates))
}

/// [`rendered`] reduced to what the checks take, once per process for an input and options
/// (S1-81-P6, pattern 1: `hashes` and `with_gs` share it).
fn own(pdf: &[u8], options: &Options) -> Result<common::shared::Seen, Error> {
    common::shared::seen(pdf, options, rendered)
}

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

/// Свой рендер случая (хеш пластин, размер) и отношения: ниже 150 dpi итог равен итогу
/// на входе с явным `/SA false` (ISO 32000-1, табл. 52), счёт `stroke_gs_differs` на
/// нём — по списку `cases::STANDARD` ([`differs`]); у контура — свой рендер контура
/// при 72 dpi равен своему рендеру случая.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let r = own(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    let hash = r.hash.clone();
    let count = if job.dpi < 150 {
        let explicit = own(&sa_false(&job.case.pdf), &job.options())
            .map_err(|e| format!("рендер с /SA false: {e}"))?;
        if explicit.hash != hash {
            return Err("итог ≠ итогу с явным /SA false".into());
        }
        if explicit.spent.stroke_gs_differs > r.spent.stroke_gs_differs {
            return Err("счёт с явным /SA false больше".into());
        }
        explicit.spent.stroke_gs_differs
    } else {
        r.spent.stroke_gs_differs
    };
    differs(job, count)?;
    if matches!(
        standard(job),
        Some(cases::Standard {
            gs_input: Equivalent::Contour,
            ..
        })
    ) {
        let mut o = common::gs_options(72);
        o.bits = job.device.bits();
        let theirs = own(&contour(job), &o).map_err(|e| format!("рендер контура: {e}"))?;
        if theirs.hash != hash {
            return Err("свой рендер контура ≠ своему рендеру случая".into());
        }
    }
    Ok((hash, r.size()))
}

/// Известное расхождение случая при разрешении работы.
fn standard<'c>(job: &Job<'c>) -> Option<&'c cases::Standard> {
    job.case
        .standard
        .as_ref()
        .filter(|s| s.dpis.is_none_or(|d| d.contains(&job.dpi)))
}

/// Ниже 150 dpi — с явным `/SA false` ([`sa_false`]), иначе как есть.
fn below150(pdf: &[u8], dpi: u32) -> Vec<u8> {
    if dpi < 150 {
        sa_false(pdf)
    } else {
        pdf.to_vec()
    }
}

/// Контур кусков своей обводки при разрешении работы ([`contour::contour`]).
fn contour(job: &Job<'_>) -> Vec<u8> {
    contour::contour(&job.case.pdf, 1, &job.options())
        .1
        .expect("рендер случая")
}

/// Вход для gs и его разрешение: равносильный у известного расхождения
/// (`cases::Standard`), иначе сам случай; ниже 150 dpi — с явным `/SA false`.
fn gs_input(job: &Job<'_>) -> (Vec<u8>, u32) {
    match standard(job).map(|s| &s.gs_input) {
        Some(Equivalent::Contour) => (contour(job), 72),
        Some(Equivalent::Bytes(pdf)) => (below150(pdf, job.dpi), job.dpi),
        _ => (below150(&job.case.pdf, job.dpi), job.dpi),
    }
}

/// Известное расхождение — у gs нет равносильного входа: сверка только счётом.
fn unmatched(job: &Job<'_>) -> bool {
    matches!(
        standard(job),
        Some(cases::Standard {
            gs_input: Equivalent::None,
            ..
        })
    )
}

/// Счёт `stroke_gs_differs` (ниже 150 dpi — на входе с явным `/SA false`): у случаев из
/// `cases::STANDARD` при их разрешениях — не 0, у прочих — 0 (так список расхождений
/// полон).
fn differs(job: &Job<'_>, count: u64) -> Result<(), String> {
    match (standard(job), count) {
        (Some(standard), 0) => Err(format!(
            "известное расхождение не сосчитано ({})",
            standard.reason
        )),
        (None, n) if n > 0 => Err(format!(
            "stroke_gs_differs {n}: расхождение с gs не в списке cases::STANDARD"
        )),
        _ => Ok(()),
    }
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: пропуск — идёт пересчёт файла");
        return;
    }
    let cases = cases::all();
    let jobs = jobs(&cases);
    let file = read_file();
    let names: std::collections::BTreeSet<&str> = cases.iter().map(|c| c.name.as_str()).collect();
    for name in cases::standard_names() {
        assert!(names.contains(name), "cases::STANDARD: нет случая {name}");
    }
    let errors: Vec<String> = parallel(&jobs, |job| {
        let sha = gsref::hex(&gsref::sha256(&gs_input(job).0));
        let (name, device, dpi) = job.key();
        let Some(row) = file.get(&(name.clone(), device.to_string(), dpi)) else {
            return Err(format!("{name} {device} {dpi}: нет строки в файле; {HINT}"));
        };
        if row.sha256 != sha {
            return Err(format!("{name} {device} {dpi}: вход изменился; {HINT}"));
        }
        match own_result(job) {
            Ok(_) if unmatched(job) => Ok(()),
            Ok((hash, size)) if hash == row.hash && size == row.size => Ok(()),
            Ok((hash, size)) => Err(format!(
                "{name} {device} {dpi}: свой {hash} {size}, файл {} {}",
                row.hash, row.size
            )),
            Err(e) => Err(format!("{name} {device} {dpi}: {e}")),
        }
    })
    .into_iter()
    .filter_map(Result::err)
    .collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "синтетика обводки: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    assert!(file.len() == total, "лишние строки в файле; {HINT}");
    eprintln!("синтетика обводки: {total} из {total} по файлу");
}

/// Растры плоскостей в PGM: свой и эталон.
fn dump(dir: &Path, name: &str, ours: &gsref::Rendered, reference: &gsref::Rendered) {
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

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    let mut cases = cases::all();
    let base = cases.len();
    if let Some(seed) = std::env::var("PDFE_RENDER_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        cases.extend(cases::family_l(seed, &format!("Л{seed}")));
    }
    let base_names: std::collections::BTreeSet<String> =
        cases[..base].iter().map(|c| c.name.clone()).collect();
    let jobs = jobs(&cases);
    let cache = cache();
    let inputs = Temp::new("stroke-inputs");
    let out = Temp::new("stroke-diff");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let results: Vec<(Option<String>, Option<String>)> = parallel(&jobs, |job| {
        let (name, device, dpi) = job.key();
        let (gs_pdf, gs_dpi) = gs_input(job);
        let sha = gsref::hex(&gsref::sha256(&gs_pdf));
        let in_file = base_names.contains(&name);
        let input = input(&inputs.0, &format!("{name}-{dpi}"), &gs_pdf);
        // gs — один процесс разом (решение Ильи 2026-11-29); из кеша — так же по одному.
        let reference = common::shared::reference(&cache, &input, &job.recipe(gs_dpi), &GS_ONE);
        let reference = match reference {
            Ok((r, _)) => r,
            Err(e) => {
                return (
                    None,
                    Some(format!("{name} {device} {dpi}: нет эталона gs: {e:?}")),
                );
            }
        };
        let gs_hash = plates_hash(&reference);
        let size = format!("{}x{}", reference.width, reference.height);
        let line = in_file.then(|| format!("{name}\t{device}\t{dpi}\t{sha}\t{size}\t{gs_hash}"));
        let mut errors = Vec::new();
        if in_file && !regen {
            match file.get(&(name.clone(), device.to_string(), dpi)) {
                Some(row) if row.sha256 == sha && row.hash == gs_hash => {}
                Some(row) if row.sha256 != sha => errors.push(format!("вход изменился; {HINT}")),
                Some(_) => errors.push(format!("эталон изменился; {HINT}")),
                None => errors.push(format!("нет строки в файле; {HINT}")),
            }
        }
        if let Err(e) = own_result(job) {
            errors.push(e);
        }
        // The own render once per job (S1-81-P6, pattern 1); the raster again only for a
        // difference to dump (principle 5).
        let side = match own(&job.case.pdf, &job.options()) {
            Ok(seen) if unmatched(job) || seen.hash == gs_hash => Ok(None),
            Ok(_) => ours(&job.case.pdf, &job.options()).map(Some),
            Err(e) => Err(e),
        };
        match side {
            Ok(None) => {}
            Ok(Some(side)) => {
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
                dump(&out.0, &format!("{name}-{device}-{dpi}"), &side, &reference);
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
        (
            line,
            (!errors.is_empty()).then(|| format!("{name} {device} {dpi}: {}", errors.join("; "))),
        )
    });
    let errors: Vec<String> = results.iter().filter_map(|r| r.1.clone()).collect();
    if regen {
        let mut text = String::from(
            "# Синтетика обводки S1-24 (бриф A3): имя\tустройство\tdpi\tsha256 входа\tразмер\t\
             хеш пластин gs. Пересчёт — только из эталонов gs.\n",
        );
        for line in results.iter().filter_map(|r| r.0.clone()) {
            text.push_str(&line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("stroke.tsv пересчитан");
    }
    let total = jobs.len();
    if errors.is_empty() {
        eprintln!("синтетика обводки с gs: {total} из {total}");
        return;
    }
    let kept: PathBuf = out.keep();
    panic!(
        "синтетика обводки с gs: {} из {total} не так (растры — {}):\n{}",
        errors.len(),
        kept.display(),
        errors.join("\n")
    );
}

// ---------- A2: отношения без gs ----------

fn page(content: &str) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 60 60", content);
    pdf.resources = "/ExtGState << /S0 << /SA false >> /S1 << /SA true >> >>".into();
    pdf.bytes()
}

fn hash_of(pdf: &[u8], options: &Options) -> String {
    plates_hash(&ours(pdf, options).unwrap())
}

const PATHS: [&str; 3] = [
    "10 10 m 50 15 l 30 50 l 20 30 l",
    "12.3 8.7 m 48.1 40.2 l 20 52 l 30 10 l 41 33 l",
    "5 30 m 30 5 55 55 30 55 c 20 50 l",
];

/// `B` = `f`, затем `S`; `b` = `h`, `f`, `S` (и `*`) — попиксельно (бриф A2).
#[test]
fn fill_stroke_equals_fill_then_stroke() {
    for path in PATHS {
        for dpi in [72, 150, 300] {
            let o = common::gs_options(dpi);
            for (op, fill, close) in [
                ("B", "f", false),
                ("B*", "f*", false),
                ("b", "f", true),
                ("b*", "f*", true),
            ] {
                let colors = "0 0.4 0 0 k 1 0 0 0 K 3 w 1 j";
                let h = if close { "h " } else { "" };
                let one = page(&format!("{colors} {path} {op}"));
                let two = page(&format!("{colors} q {path} {h}{fill} Q {path} {h}S"));
                assert_eq!(hash_of(&one, &o), hash_of(&two, &o), "{op} {dpi} {path}");
            }
        }
    }
}

/// Stroke adjust по умолчанию — `/SA false` при любом разрешении (ISO 32000-1, табл. 52:
/// «Initial value: false», параметр не зависит от устройства; ответ координатора
/// 2026-11-29). gs ниже 150 dpi включает подгонку сам: обводка, где подгонка применима
/// (осевой поперечный вектор), считается в `stroke_gs_differs`; с явным `/SA` — нет.
#[test]
fn default_stroke_adjust_is_false() {
    for dpi in [72, 100, 149, 150, 151, 300] {
        let o = common::gs_options(dpi);
        // Осевые линии с центром в центре пикселя: с подгонкой — round½↑(W) + 1 пикселей
        // поперёк (§5.2), без неё — сколько пересекает интервал: W = 1,2 px — 2 и 3,
        // W = 2,6 px — 4 и 3.
        let s = f64::from(dpi) / 72.0;
        let mut body = String::from("0 G 0 J ");
        for (k, w) in [(10.0, 1.2), (20.0, 2.6)] {
            let x = fmt((k + 0.5) / s);
            body.push_str(&format!("{} w {x} 5 m {x} 55 l S ", fmt(w / s)));
        }
        let count = |pdf: &[u8]| rendered(pdf, &o).unwrap().spent.stroke_gs_differs;
        let plain = hash_of(&page(&body), &o);
        let off = hash_of(&page(&format!("/S0 gs {body}")), &o);
        let on = hash_of(&page(&format!("/S1 gs {body}")), &o);
        assert_eq!(plain, off, "{dpi}");
        assert_ne!(plain, on, "{dpi}: страница должна различать подгонку");
        let expected = if dpi < 150 { 2 } else { 0 };
        assert_eq!(count(&page(&body)), expected, "{dpi}");
        assert_eq!(count(&page(&format!("/S0 gs {body}"))), 0, "{dpi}");
        assert_eq!(count(&page(&format!("/S1 gs {body}"))), 0, "{dpi}");
    }
}

/// Маска «плавного цвета» (S1-17, `Options::smooth_mask`): запись другим рисованием снимает
/// источник пикселя. Обводка поверх серого изображения с `/Interpolate` снимает его ровно
/// у своих пикселей (пиксели обводки — по странице с одной обводкой), у прочих маска та
/// же, что у страницы без обводки.
#[test]
fn stroke_clears_smooth_mask() {
    let image = |content: &str| {
        let mut pdf = Pdf::new("0 0 60 60", content);
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        let data: Vec<u8> = (0..7 * 5).map(|i| (i * 37 % 256) as u8).collect();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Image /Width 7 /Height 5 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &data,
        ));
        pdf.bytes()
    };
    let strokes = "0 0 0 1 K 3 w 1 J 1 j 5 10 m 50 45 l 20 55 l S 0 w 8 50 m 52 6 l S";
    let picture = "q 50 0 0 50 5 5 cm /Im0 Do Q";
    for dpi in [72, 150] {
        let mut o = common::gs_options(dpi);
        o.smooth_mask = true;
        let mask = |pdf: &[u8]| {
            rendered(pdf, &o)
                .unwrap()
                .smooth
                .expect("маска запрошена")
                .sources
        };
        let under = mask(&image(picture));
        let over = mask(&image(&format!("{picture} {strokes}")));
        let alone = ours(&page(strokes), &o).unwrap();
        let black = alone.plates.iter().find(|p| p.name == b"Black").unwrap();
        let stroked: Vec<bool> = match &black.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        };
        assert_eq!(under.len(), stroked.len(), "{dpi}");
        let (mut cleared, mut kept) = (0, 0);
        for (i, &hit) in stroked.iter().enumerate() {
            if hit {
                assert_eq!(over[i], None, "{dpi}: пиксель {i} под обводкой");
                cleared += usize::from(under[i].is_some());
            } else {
                assert_eq!(over[i], under[i], "{dpi}: пиксель {i} вне обводки");
                kept += usize::from(under[i].is_some());
            }
        }
        assert!(
            cleared > 0 && kept > 0,
            "{dpi}: снято {cleared}, осталось {kept}"
        );
    }
}

/// `pdf.by_standard` обводки (ответ координатора 2026-11-29): раз на страницу, число в
/// тексте — `Spent::stroke_gs_differs`; без обводок по стандарту — нет. Осевые обводки
/// при 72 dpi без `/SA`: у gs подгонка, у движка нет (табл. 52) — каждая в счёте; с явным
/// `/SA false` — ни одной.
#[test]
fn by_standard_warning_once_per_page() {
    let o = common::gs_options(72);
    for (n, noun) in [
        (1u32, "stroke"),
        (2, "strokes"),
        (5, "strokes"),
        (11, "strokes"),
        (21, "stroke"),
        (22, "strokes"),
    ] {
        let mut body = String::from("0 G 1.2 w 0 J ");
        for k in 0..n {
            let x = fmt(2.5 + 2.5 * f64::from(k));
            body.push_str(&format!("{x} 5 m {x} 55 l S "));
        }
        let r = rendered(&page(&body), &o).unwrap();
        assert_eq!(r.spent.stroke_gs_differs, u64::from(n), "{n}");
        let notes: Vec<&str> = r
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.as_str())
            .collect();
        assert_eq!(notes.len(), 1, "{n}: {notes:?}");
        assert!(
            notes[0].starts_with("by the standard (ISO 32000-1 "),
            "{}",
            notes[0]
        );
        assert!(
            notes[0].ends_with(&format!("gs differs: {n} {noun}")),
            "{}",
            notes[0]
        );
        let r = rendered(&page(&format!("/S0 gs {body}")), &o).unwrap();
        assert_eq!(r.spent.stroke_gs_differs, 0, "{n}");
        assert!(
            r.warnings.iter().all(|w| w.code != "pdf.by_standard"),
            "{n}"
        );
    }
}

/// Пунктир `[]` = без пунктира (бриф A2). `[x]` ниже порога gs §10.2 у gs — сплошная, у
/// движка — штрихи по ISO 32000-1 §8.4.3.6 (стандарт сильнее gs, решение Ильи
/// 2026-11-29): обводка считается в `stroke_gs_differs`; рисунок штрихов сверяет с gs
/// семейство «Ст» синтетики (`cases::standard_cases`).
#[test]
fn empty_dash_equals_solid_small_dash_counted() {
    let body = "0 G 1 w 2 J 1 j 5 5 m 40 12 l 30 50 l S";
    for dpi in [72, 300] {
        let o = common::gs_options(dpi);
        let solid = hash_of(&page(body), &o);
        assert_eq!(hash_of(&page(&format!("[] 0 d {body}")), &o), solid);
        let small = if dpi == 72 { "0.2" } else { "0.05" };
        let counted = |dash: &str| {
            rendered(&page(&format!("[{dash}] 0 d {body}")), &o)
                .unwrap()
                .spent
                .stroke_gs_differs
        };
        assert_eq!(counted(small), 1, "{dpi}");
        assert_eq!(counted("3"), 0, "{dpi}");
        assert_ne!(hash_of(&page(&format!("[3] 0 d {body}")), &o), solid);
    }
}

/// Примеры таблицы 56 ISO 32000-1:2008 (§8.4.3.6): массив и фаза дают те участки «вкл.»,
/// что в таблице. Линия по x от 2 до 26 pt при 72 dpi, `1 w 0 J`, без подгонки: участок
/// [a, b) закрашивает столбцы 2 + a … 2 + b − 1.
#[test]
fn dash_examples_of_table_56() {
    let examples: [(&str, &[(u32, u32)]); 6] = [
        ("[] 0", &[(0, 24)]),
        ("[3] 0", &[(0, 3), (6, 9), (12, 15), (18, 21)]),
        (
            "[2] 1",
            &[
                (0, 1),
                (3, 5),
                (7, 9),
                (11, 13),
                (15, 17),
                (19, 21),
                (23, 24),
            ],
        ),
        (
            "[2 1] 0",
            &[
                (0, 2),
                (3, 5),
                (6, 8),
                (9, 11),
                (12, 14),
                (15, 17),
                (18, 20),
                (21, 23),
            ],
        ),
        ("[3 5] 6", &[(2, 5), (10, 13), (18, 21)]),
        ("[2 3] 11", &[(0, 1), (4, 6), (9, 11), (14, 16), (19, 21)]),
    ];
    for (dash, on) in examples {
        let r = ours(
            &page(&format!("/S0 gs 0 G 1 w 0 J {dash} d 2 30.5 m 26 30.5 l S")),
            &common::gs_options(72),
        )
        .unwrap();
        let black = r.plates.iter().find(|p| p.name == b"Black").unwrap();
        let gsref::Samples::U8(ink) = &black.ink else {
            panic!("8 бит")
        };
        let width = r.width as usize;
        let columns: Vec<u32> = (0..width)
            .filter(|&x| ink.chunks(width).any(|row| row[x] != 0))
            .map(|x| x as u32)
            .collect();
        let expected: Vec<u32> = on.iter().flat_map(|&(a, b)| 2 + a..2 + b).collect();
        assert_eq!(columns, expected, "{dash}");
    }
}

/// Вырожденный подпуть (ISO 32000-1 §8.5.3.2): при плоском и квадратном конце `S` ничего
/// не рисует, при круглом — круг; одиночное `m` — ничего даже с круглым концом; `m h` —
/// круг. Нулевой штрих пунктира рисуется при любом конце.
#[test]
fn degenerate_subpaths_by_standard() {
    let ink = |content: &str| {
        let r = ours(
            &page(&format!("0 G 6 w {content}")),
            &common::gs_options(72),
        )
        .unwrap();
        let black = r.plates.iter().find(|p| p.name == b"Black").unwrap();
        match &black.ink {
            gsref::Samples::U8(v) => v.iter().filter(|&&x| x != 0).count(),
            gsref::Samples::U16(v) => v.iter().filter(|&&x| x != 0).count(),
        }
    };
    for cap in [0, 2] {
        assert_eq!(ink(&format!("{cap} J 20 20 m 20 20 l S")), 0, "{cap} J");
        assert_eq!(ink(&format!("{cap} J 20 20 m h S")), 0, "{cap} J h");
        assert!(
            ink(&format!("{cap} J [0 10] 0 d 10 20 m 40 20 l S")) > 0,
            "{cap} J штрих"
        );
    }
    assert!(ink("1 J 20 20 m 20 20 l S") > 0);
    assert!(ink("1 J 20 20 m h S") > 0);
    assert_eq!(ink("1 J 20 20 m S"), 0);
}

/// Множество закрашенных пикселей обводки одного цвета одинаково при 8 и 16 битах.
#[test]
fn eight_and_sixteen_stroke_same_pixels() {
    let pdf = page(
        "0 0 0 1 K 0 w 3 3 m 57 40 l S 2.5 w 1 J 1 j 10 50 m 30 10 l 50 50 l S [3 2] 0 d 4 w 5 30 m 55 32 l S",
    );
    let painted = |bits: Bits| -> Vec<bool> {
        let mut o = common::gs_options(150);
        o.bits = bits;
        let r = rendered(&pdf, &o).unwrap();
        match &r.plates.planes[3].samples {
            Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    let eight = painted(Bits::Eight);
    assert!(eight.iter().any(|&p| p));
    assert_eq!(eight, painted(Bits::Sixteen));
}

/// «Черновик» страницы, где всё готово, = обычный рендер; пропущенного нет.
#[test]
fn draft_of_ready_page_equals_render() {
    for path in PATHS {
        let pdf = page(&format!("1 0 0 0 K 4 w 1 J [5 2] 1 d {path} b"));
        let normal = rendered(&pdf, &common::gs_options(150)).unwrap();
        let mut o = common::gs_options(150);
        o.draft = true;
        let rough = rendered(&pdf, &o).unwrap();
        assert_eq!(
            plates_hash(&to_gsref(&normal.plates)),
            plates_hash(&to_gsref(&rough.plates))
        );
        assert!(rough.skipped.is_empty());
    }
}

/// Обводка под компоновщиком S1-20 (шаг 5в): страница с неиспользуемым `/CA 0.5` в
/// ресурсах идёт через компоновщик, а непрозрачная обводка в нём — та же, что без него:
/// `S`, `B`, `b` с пунктиром и стыками, без пропусков и в «черновике», и без него. Откат
/// (обводка под компоновщиком не рисуется, как до шага 5в) тест валит.
#[test]
fn opaque_stroke_under_compositor_equals_plain() {
    let with = |content: &str, compositor: bool| {
        let mut pdf = Pdf::new("0 0 60 60", content);
        if compositor {
            pdf.resources = "/ExtGState << /T << /CA 0.5 >> >>".into();
        }
        pdf.bytes()
    };
    for path in PATHS {
        for op in ["S", "B", "b*"] {
            let content = format!("0 1 0 0 k 0 0 0 1 K 4 w 0 j 3 M 1 J [5 2] 1 d {path} {op}");
            for dpi in [72, 150] {
                let o = common::gs_options(dpi);
                let plain = rendered(&with(&content, false), &o).unwrap();
                let composed = rendered(&with(&content, true), &o).unwrap();
                assert!(composed.skipped.is_empty(), "{:?}", composed.skipped);
                assert_eq!(
                    plates_hash(&to_gsref(&plain.plates)),
                    plates_hash(&to_gsref(&composed.plates)),
                    "{path} {op} {dpi} dpi"
                );
            }
        }
    }
}

/// Счёт подгонки gs у тонкой линии (S1-20, ревью диффа шага 5в, п. 1; `research/27`
/// §17.4 п. 2, §17.6): при 72 dpi без `/SA` gs подгоняет сам, но тонкую линию без признака
/// «прозрачная покраска» — никогда, а с признаком двигает только осевой многоугольник. Без
/// компоновщика и с признаком у наклонной — ни счёта, ни `pdf.by_standard`; у осевой с
/// признаком — счёт.
#[test]
fn thin_adjust_counted_only_axial_with_flag() {
    let with = |content: &str, compositor: bool| {
        let mut pdf = Pdf::new("0 0 60 60", content);
        if compositor {
            pdf.resources = "/ExtGState << /T << /CA 0.5 >> >>".into();
        }
        pdf.bytes()
    };
    let o = common::gs_options(72);
    let count = |pdf: &[u8]| {
        let r = rendered(pdf, &o).unwrap();
        let noted = r.warnings.iter().any(|w| w.code == "pdf.by_standard");
        (r.spent.stroke_gs_differs, noted)
    };
    let slant = "0 G 0 w 5.3 10.7 m 52.6 31.1 l 12.2 48.8 l S";
    let axial = "0 G 0 w 5 20 m 50 20 l S";
    for body in [slant, axial] {
        assert_eq!(count(&with(body, false)), (0, false), "{body}");
    }
    assert_eq!(count(&with(&format!("/T gs {slant}"), true)), (0, false));
    assert_eq!(count(&with(&format!("/T gs {axial}"), true)), (1, true));
}

/// Под мягкой маской рамка временной группы gs — рамка всего контура обводки
/// (`research/27` §17.5; S1-20, ревью диффа шага 5в, п. 2): тонкая линия вне неё
/// пропадает, а толстые куски той же обводки рамка не режет. Обводка при неравномерной
/// матрице и `/SA true`: вертикаль — кусок 2 px, горизонталь — тонкий отрезок (§3 п. 6).
/// Под белой маской все пиксели куска (та же вертикаль одна) остаются.
#[test]
fn masked_thin_frame_keeps_thick_pieces() {
    let page = |path: &str| {
        let mut pdf = Pdf::new(
            "0 0 60 60",
            &format!("/M gs 0 0 0 1 K q 1 0 0 0.02 0 0 cm 2 w 0 J {path} S Q"),
        );
        pdf.resources =
            "/ExtGState << /M << /SA true /SMask << /S /Luminosity /G 5 0 R >> >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Group << /S /Transparency \
             /CS /DeviceGray >>",
            b"1 g 0 0 60 60 re f",
        ));
        pdf.bytes()
    };
    let inked = |pdf: &[u8], dpi: u32| -> Vec<bool> {
        let r = ours(pdf, &common::gs_options(dpi)).unwrap();
        let black = r.plates.iter().find(|p| p.name == b"Black").unwrap();
        match &black.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    for dpi in [72, 150] {
        let mixed = inked(&page("30.3 500 m 30.3 2500 l 50.4 2500 l"), dpi);
        let piece = inked(&page("30.3 500 m 30.3 2500 l"), dpi);
        let lost = piece
            .iter()
            .zip(&mixed)
            .filter(|(p, m)| **p && !**m)
            .count();
        assert!(piece.iter().any(|&p| p), "{dpi}");
        assert_eq!(lost, 0, "{dpi} dpi: рамка срезала {lost} пикселей куска");
    }
}

/// Двойное нанесение (`research/27` §17.2 п. 3, §17.3): U-обводка `2 w` с щелью 0,03 pt
/// между ногами — столбец щели gs наносит дважды; по стандарту (ISO 32000-1 §11.6.2) —
/// один раз, запись `pdf.by_standard`, где повтор менял бы итог. Во временной группе
/// маски (S1-20, ревью диффа шага 5в, п. 8) — так же: с Multiply запись есть, как и без
/// маски; под маской при Normal признака нет — двойного нанесения нет.
#[test]
fn double_paint_noted_in_temporary_group() {
    let page = |gs: &str| {
        let mut pdf = Pdf::new(
            "0 0 20 20",
            "/E gs 0 0 0 0.5 K 2 w 0 j 4.46 9 m 4.46 1 l 6.49 1 l 6.49 9 l S",
        );
        pdf.resources = format!("/ExtGState << /E << /SA false {gs} >> >>");
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency \
             /CS /DeviceGray >>",
            b"1 g 0 0 20 20 re f",
        ));
        pdf.bytes()
    };
    let noted = |gs: &str| {
        let r = rendered(&page(gs), &common::gs_options(72)).unwrap();
        r.warnings
            .iter()
            .any(|w| w.code == "pdf.by_standard" && w.text.contains("two segments of a line"))
    };
    let mask = "/SMask << /S /Luminosity /G 5 0 R >>";
    assert!(noted("/BM /Multiply"));
    assert!(noted(&format!("/BM /Multiply {mask}")));
    assert!(noted("/CA 0.5"));
    assert!(!noted(&format!("/CA 0.5 {mask}")));
    assert!(!noted(mask));
}

/// `B` с заливкой паттерн-шейдингом под компоновщиком (шаг 5г S1-20): без неявной группы
/// ISO 32000-1 §11.7.4.4 (`ca` = `CA` = 1, Normal) — шейдинг, затем обводка: те же
/// пластины, что у `f` узором и `S` отдельно; in the group (`CA 0.5`) it draws (brief
/// S1-85).
#[test]
fn shaded_fill_stroke_under_compositor() {
    let page = |gs: &str, ops: &str| {
        let mut pdf = Pdf::new(
            "0 0 60 60",
            &format!("/T gs /Pattern cs /P0 scn 0 1 0 0 K 4 w {gs}{ops}"),
        );
        pdf.resources = "/ExtGState << /T << /SA false >> /H << /CA 0.5 >> /On << /ca 0.999 >> \
                         >> /Pattern << /P0 5 0 R >>"
            .into();
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
        pdf.objects.push(
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 60 0] /Extend [true true] \
              /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >>"
                .to_vec(),
        );
        pdf.bytes()
    };
    let o = common::gs_options(72);
    let b = rendered(&page("", "10 10 40 40 re B"), &o).unwrap();
    let apart = rendered(&page("", "10 10 40 40 re f 10 10 40 40 re S"), &o).unwrap();
    assert_eq!(
        plates_hash(&to_gsref(&b.plates)),
        plates_hash(&to_gsref(&apart.plates))
    );
    // In the group (`CA 0.5`) the `B` draws (brief S1-85, R1, R2): its stroke covers the
    // pixels of the stroke without the group; the draft skips nothing.
    let magenta = |r: &ifpdf_render::Rendered| {
        let plane = r
            .plates
            .planes
            .iter()
            .find(|p| p.name.as_bytes() == b"Magenta");
        match &plane.expect("Magenta").samples {
            ifpdf_render::Samples::U8(v) => v.iter().map(|&x| x != 0).collect::<Vec<_>>(),
            ifpdf_render::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    let grouped = rendered(&page("/H gs ", "10 10 40 40 re B"), &o).unwrap();
    assert!(magenta(&grouped) == magenta(&b));
    let mut draft = common::gs_options(72);
    draft.draft = true;
    let drafted = rendered(&page("/H gs ", "10 10 40 40 re B"), &draft).unwrap();
    assert!(drafted.skipped.is_empty(), "{:?}", drafted.skipped);
}

/// Р13: линия от страницы до 10⁹ px = та же линия, заранее обрезанная тестом рамкой
/// страницы с запасом (2¹⁶ + 2R px); предупреждение `pdf.gs_limit` — только у первой.
#[test]
fn far_line_equals_cut_line() {
    let o = common::gs_options(72);
    // 72 dpi: 1 pt = 1 px. Конец в 10⁹ по x; рамка разреза — охранная рамка страницы
    // (запас 2¹⁶ px) плюс 2R, R = hw·√2 = 2√2 (Р13 пп. 1–2).
    let far = page("0 G 4 w 0 J 10 20 m 1000000000 30 l S");
    let edge = 60.0 + 65_536.0 + 2.0 * (2.0 * std::f64::consts::SQRT_2);
    let y = 20.0 + 10.0 * (edge - 10.0) / (1e9 - 10.0);
    let cut = page(&format!("0 G 4 w 0 J 10 20 m {} {} l S", fmt(edge), fmt(y)));
    let a = rendered(&far, &o).unwrap();
    let b = rendered(&cut, &o).unwrap();
    assert_eq!(
        plates_hash(&to_gsref(&a.plates)),
        plates_hash(&to_gsref(&b.plates))
    );
    assert!(a.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
    assert!(!b.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
}

// ---------- A7: детерминизм ----------

/// Два рендера — равные хеши; рендер одной страницы в четырёх потоках — те же.
#[test]
fn deterministic_across_threads() {
    let pdf = page(
        "0 G 3 w 1 j 1 J [4 1 2] 3 d 5 30 m 30 5 55 55 30 55 c 20 50 l S 0.2 w 0 J 5 5 m 55 \
         7 l S 6 w 0 j 10 M 10 50 m 30 40 l 12 30 l S",
    );
    let doc = open(&pdf);
    let one = {
        let page = doc.page(1).unwrap().unwrap();
        plates_hash(&to_gsref(
            &render(&doc, &page, &common::gs_options(300))
                .unwrap()
                .plates,
        ))
    };
    let hashes: std::collections::BTreeSet<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let page = doc.page(1).unwrap().unwrap();
                    plates_hash(&to_gsref(
                        &render(&doc, &page, &common::gs_options(300))
                            .unwrap()
                            .plates,
                    ))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(hashes, std::collections::BTreeSet::from([one]));
}

// ---------- счёт и пределы (Р14) ----------

/// Счёт обводки страницы в `Spent`, работа заливок кусков — в работе страницы; предел
/// `stroke_segments` на единицу меньше счёта — отказ, ровно счёт — `Ok` с тем же счётом.
#[test]
fn stroke_spent_and_limits() {
    let pdf = page("0 G 3 w 1 j [2 1] 0 d 5 30 m 30 5 55 55 30 55 c S 0 w 5 5 m 55 7 l S");
    let full = rendered(&pdf, &common::gs_options(300)).unwrap();
    let s = full.spent;
    assert_eq!(s.strokes, 2);
    assert!(s.stroke_segments > 0 && s.stroke_edges > 0 && s.stroke_thin_pixels > 0);
    let fills_only = rendered(&page("0 G 5 5 50 50 re f"), &common::gs_options(300))
        .unwrap()
        .spent;
    assert!(
        s.work > fills_only.work,
        "работа кусков — в работе страницы"
    );
    for (what, value) in [
        ("stroke_segments", s.stroke_segments),
        ("stroke_edges", s.stroke_edges),
        ("stroke_thin_pixels", s.stroke_thin_pixels),
    ] {
        let mut o = common::gs_options(300);
        match what {
            "stroke_segments" => o.limits.stroke_segments = value,
            "stroke_edges" => o.limits.stroke_edges = value,
            _ => o.limits.stroke_thin_pixels = value,
        }
        assert_eq!(rendered(&pdf, &o).unwrap().spent, s, "{what}");
        match what {
            "stroke_segments" => o.limits.stroke_segments = value - 1,
            "stroke_edges" => o.limits.stroke_edges = value - 1,
            _ => o.limits.stroke_thin_pixels = value - 1,
        }
        let Err(Error::Limit {
            what: got, limit, ..
        }) = rendered(&pdf, &o)
        else {
            panic!("предел {what}")
        };
        assert_eq!((got, limit), (what, value - 1));
    }
    let mut o = common::gs_options(300);
    o.limits.work = s.work - 1;
    let Err(Error::Limit { what, .. }) = rendered(&pdf, &o) else {
        panic!("предел work")
    };
    assert_eq!(what, "work");
}

/// Пометка «черновик» у случая нужна и достаточна: без «черновика» помеченный —
/// `NotReady`, прочие рендерятся.
#[test]
fn draft_marks_match_readiness() {
    let mut errors = Vec::new();
    for case in cases::all() {
        let Some(&dpi) = case.dpis.first() else {
            continue;
        };
        let result = ours(&case.pdf, &common::gs_options(dpi));
        match (case.draft, &result) {
            (true, Err(Error::NotReady(_))) | (false, Ok(_)) => {}
            (_, other) => errors.push(format!(
                "{} (черновик: {}): {:?}",
                case.name,
                case.draft,
                other.as_ref().map(|_| "Ok").map_err(|e| e.to_string())
            )),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Число случаев семейств не меньше брифа (A3: Л — 30, П — 15).
#[test]
fn family_sizes() {
    let all = cases::all();
    let count = |prefix: &str| all.iter().filter(|c| c.name.starts_with(prefix)).count();
    eprintln!(
        "§15: {}, замеры: {}, Л: {}, П: {}",
        count("S-"),
        count("Т-"),
        count("Л-"),
        count("П-")
    );
    assert!(count("Л-") >= 30 && count("П-") >= 15);
}
