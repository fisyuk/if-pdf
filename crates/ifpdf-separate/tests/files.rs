//! A4 (бриф S1-16): файлы операции равны пластинам `ifpdf_render::render` с теми же
//! `Options`. PDF синтетики — построители `ifpdf-render/tests` (Контракт п. 6): каждый
//! случай `synthetic.tsv` при своём разрешении и разрядности устройства (`tiffsep` —
//! 8 бит, `psdcmyk16` — 16) и каждый случай `color.tsv` S1-15 с встроенными профилями
//! (обычный режим и «черновик», 72 dpi), форматы `tiff` и `png`, через `Registry::run`.
//!
//! - Разжатие — читатели `gsref` и вторым путём: `png` для PNG, LZW `ifpdf_cos` для TIFF.
//! - `plane_hash` каждой пластины = хешу рендера; имена и порядок — Р4, Р5; композит при
//!   8 бит = `tiff_composite` от тех же пластин и их `Plane::equivalent` (Р10), у
//!   процессных — 32760 на своём канале; при 16 бит композита нет.
//! - JPEG: байты = `ifpdf_jpeg::encode` от 255 − пластина, 1 компонента, 8 бит, базовый,
//!   плотность JFIF = dpi; белая страница разжимается в 255; пустые пластины страницы —
//!   одни байты.
//! - Отказ: неготовое без «черновика» — `render.not_ready`, выходов нет, список по Р11;
//!   растр не выделялся (счётный распределитель потока); с «черновиком» — файлы,
//!   `render.draft`, `skipped`.
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "../../ifpdf-render/tests/synthetic/cases.rs"]
mod cases;
#[allow(dead_code)]
#[path = "../../ifpdf-render/tests/color/cases.rs"]
mod color_cases;
#[path = "../../ifpdf-color/tests/common/mod.rs"]
mod colorkit;
#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;
mod util;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Expect};
use ifpdf_plates::{Equivalent, Ink as PlateInk, TiffCompression, tiff_composite};
use ifpdf_render::{Bits, Error, Options, Plates, Samples, render};
use ifpdf_separate::names;
use serde_json::{Value, json};
use util::*;

// ---------- счётный распределитель потока ----------

/// Считает выделения только того потока, где включён счёт: тесты бинарника идут
/// параллельно, чужие выделения в пик не входят.
struct Counting;

thread_local! {
    static TRACK: Cell<bool> = const { Cell::new(false) };
    static CURRENT: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(size: usize) {
    let _ = TRACK.try_with(|track| {
        if track.get() {
            let now = CURRENT.with(|c| {
                let v = c.get() + size;
                c.set(v);
                v
            });
            PEAK.with(|p| p.set(p.get().max(now)));
        }
    });
}

fn shrink(size: usize) {
    let _ = TRACK.try_with(|track| {
        if track.get() {
            CURRENT.with(|c| c.set(c.get().saturating_sub(size)));
        }
    });
}

// SAFETY: каждый вызов передаётся системному распределителю как есть; счётчики — свои у
// потока, без выделений (`const` thread_local).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: тот же `layout`, что у вызывающего.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: тот же `layout`, что у вызывающего.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` выделен этим же распределителем с этим `layout`.
        unsafe { System.dealloc(ptr, layout) };
        shrink(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` и `layout` — от этого распределителя; новый размер не 0.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            grow(new_size);
            shrink(layout.size());
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Пик выделений потока за `f`, байт.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    CURRENT.with(|c| c.set(0));
    PEAK.with(|p| p.set(0));
    TRACK.with(|t| t.set(true));
    let value = f();
    TRACK.with(|t| t.set(false));
    (value, PEAK.with(Cell::get))
}

// ---------- синтетика ----------

#[derive(Clone, Copy, Debug)]
enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
    fn bits(self) -> Bits {
        match self {
            Device::Tiffsep => Bits::Eight,
            Device::Psd16 => Bits::Sixteen,
        }
    }

    fn number(self) -> u32 {
        match self {
            Device::Tiffsep => 8,
            Device::Psd16 => 16,
        }
    }
}

struct Job<'a> {
    case: &'a Case,
    device: Device,
    dpi: u32,
}

fn options(job: &Job<'_>) -> Options {
    let mut o = Options::new(job.dpi);
    o.bits = job.device.bits();
    o.page_box = job.case.page_box;
    o
}

/// Опции API работы: композит — при 8 битах.
fn api_options(job: &Job<'_>, format: &str) -> sep::Options {
    sep::Options {
        dpi: job.dpi,
        bits: bits_of(job.device.number()),
        format: format_of(format),
        page_box: job.case.page_box,
        composite: job.device.number() == 8,
        ..Default::default()
    }
}

/// Параллельно по работам, ошибки по порядку. Не больше 4 потоков (нагрузка машины,
/// решение Ильи 2026-11-29).
fn parallel<T: Sync>(items: &[T], f: impl Fn(&T) -> Vec<String> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, Vec<String>)>> = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(4);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(k) else { break };
                    let errors = f(item);
                    if !errors.is_empty() {
                        out.lock().unwrap().push((k, errors));
                    }
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort_by_key(|(k, _)| *k);
    out.into_iter().flat_map(|(_, e)| e).collect()
}

const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

fn samples_ink(samples: &Samples) -> Ink {
    match samples {
        Samples::U8(v) => Ink::U8(v.clone()),
        Samples::U16(v) => Ink::U16(v.clone()),
    }
}

fn gsref_ink(samples: gsref::Samples) -> Ink {
    match samples {
        gsref::Samples::U8(v) => Ink::U8(v),
        gsref::Samples::U16(v) => Ink::U16(v),
    }
}

/// Хеш плоскости по `gsref::plane_hash`.
fn hash(plates: &Plates, name: &[u8], ink: &Ink) -> [u8; 32] {
    let bits = match plates.bits {
        Bits::Eight => gsref::Bits::Eight,
        Bits::Sixteen => gsref::Bits::Sixteen,
    };
    let ink = match ink {
        Ink::U8(v) => gsref::Samples::U8(v.clone()),
        Ink::U16(v) => gsref::Samples::U16(v.clone()),
    };
    gsref::plane_hash(
        plates.width,
        plates.height,
        bits,
        &gsref::Plane {
            name: name.to_vec(),
            ink,
        },
    )
}

/// Имена файлов пластин рендера по Р4, Р5 (префикс `p`, страница 1): процессные по
/// краске, плашки — `s1`, `s2`, … по порядку.
fn plate_files(plates: &Plates, ext: &str) -> Vec<String> {
    let mut k = 0;
    plates
        .planes
        .iter()
        .map(|plane| {
            let record = names::ink(plane.name.as_bytes());
            if PROCESS.contains(&record.as_str()) {
                names::process("p", 1, &record, ext)
            } else {
                k += 1;
                names::spot("p", 1, k, &record, ext)
            }
        })
        .collect()
}

/// Файлы одного прогона против пластин рендера. `composite` — флаг тикета; при 16 бит
/// композита нет. Ошибки — строками.
fn check_files(
    run: &Run,
    plates: &Plates,
    format: &str,
    dpi: u32,
    label: &str,
    composite: bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut fail = |text: String| errors.push(format!("{label} {format}: {text}"));
    if run.outcome.status == Status::Error {
        fail(format!("ошибка {:?}: {}", error_code(run), error_text(run)));
        return errors;
    }
    let ext = match format {
        "tiff" => "tif",
        "png" => "png",
        _ => "jpg",
    };
    let eight = plates.bits == Bits::Eight;
    let composite = composite && eight;
    let mut want = plate_files(plates, ext);
    let count = want.len();
    if composite {
        want.push("p1.tif".into());
    }
    if names(run) != want {
        fail(format!("имена {:?}, ждали {want:?}", names(run)));
        return errors;
    }
    let data = run.outcome.data.as_ref().expect("data");
    let files: Vec<&str> = data["pages"][0]["plates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["file"].as_str().unwrap())
        .collect();
    if files != want[..count] {
        fail(format!("data.plates {files:?}"));
    }
    let file = data["pages"][0]["composite"].as_str();
    if file != composite.then_some("p1.tif") {
        fail(format!("data.composite {file:?}"));
    }
    for (plane, file) in plates.planes.iter().zip(&want) {
        let bytes = &output(run, file).bytes;
        let own = samples_ink(&plane.samples);
        let want_hash = hash(plates, plane.name.as_bytes(), &own);
        // Читатели gsref.
        let (w, h, read) = match format {
            "tiff" => {
                let gray = gsref::read::tiff(bytes, 1 << 32).expect("gsref TIFF");
                (gray.width, gray.height, gsref_ink(gray.ink))
            }
            _ => match gsref::read::png(bytes, 1 << 32).expect("gsref PNG") {
                gsref::read::PngImage::Gray(gray) => (gray.width, gray.height, gsref_ink(gray.ink)),
                other => panic!("PNG не серый: {other:?}"),
            },
        };
        if (w, h) != (plates.width, plates.height) {
            fail(format!("{file}: размер {w}×{h}"));
        }
        if hash(plates, plane.name.as_bytes(), &read) != want_hash {
            fail(format!("{file}: хеш по gsref не равен рендеру"));
        }
        // Второй путь.
        let second = match format {
            "tiff" => tiff_ink(bytes),
            _ => png_ink(bytes).2,
        };
        if second != own {
            fail(format!("{file}: вторым путём не равно рендеру"));
        }
    }
    // Эквиваленты (Р10): процессная — 32760 на своём канале; без эквивалента — только
    // «черновик», и о краске, не вошедшей в композит, есть предупреждение.
    for plane in &plates.planes {
        let record = names::ink(plane.name.as_bytes());
        if let Some(k) = PROCESS.iter().position(|p| *p == record)
            && plane.equivalent != Some(Equivalent::PROCESS[k].0)
        {
            fail(format!("{record}: эквивалент {:?}", plane.equivalent));
        }
        if composite && plane.equivalent.is_none() {
            let want = format!("'draft': ink {record} is not in the composite");
            if !run.outcome.messages.iter().any(|m| m.text.contains(&want)) {
                fail(format!("{record}: нет эквивалента и нет предупреждения"));
            }
        }
    }
    if composite {
        let inks: Vec<(PlateInk<'_>, Equivalent)> = plates
            .planes
            .iter()
            .filter_map(|p| match (&p.samples, p.equivalent) {
                (Samples::U8(v), Some(e)) => Some((PlateInk::U8(v), Equivalent(e))),
                (Samples::U8(_), None) => None,
                (Samples::U16(_), _) => unreachable!(),
            })
            .collect();
        let want = tiff_composite(
            plates.width,
            plates.height,
            &inks,
            dpi,
            TiffCompression::Lzw,
            u64::MAX,
        )
        .unwrap();
        let ours = &output(run, "p1.tif").bytes;
        if *ours != want {
            fail("композит не равен tiff_composite от тех же пластин".into());
        }
        let (cw, ch, cmyk) = gsref::read::tiff_composite(ours, 1 << 32).expect("gsref композит");
        if (cw, ch) != (plates.width, plates.height) || cmyk.len() != 4 * (cw * ch) as usize {
            fail("композит: размер".into());
        }
    }
    errors
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in [Device::Tiffsep, Device::Psd16] {
            for &dpi in &case.dpis {
                jobs.push(Job { case, device, dpi });
            }
        }
    }
    jobs
}

/// A4: каждый случай синтетики S1-14 при своём разрешении, `tiff` и `png`, 8 и 16 бит.
/// Все 2 984 строки — `#[ignore]`, release (в debug — около 2 мин на 8 потоках macOS и
/// больше 10 мин на CI); CI гоняет их отдельным шагом на обеих ОС:
///
/// ```sh
/// cargo test --release -p ifpdf-separate --test files -- --include-ignored
/// ```
#[test]
#[ignore]
fn synthetic_files_all() {
    synthetic_files(1);
}

/// A4 в обычном `cargo test`: каждая 16-я строка синтетики (все семейства).
#[test]
fn synthetic_files_every_16th() {
    synthetic_files(16);
}

fn synthetic_files(step: usize) {
    let cases = cases::all();
    let jobs: Vec<Job<'_>> = jobs(&cases).into_iter().step_by(step).collect();
    let engine = engine();
    let started = std::time::Instant::now();
    let checked = AtomicUsize::new(0);
    let errors = parallel(&jobs, |job| {
        let label = format!(
            "{} {}бит {} dpi",
            job.case.name,
            job.device.number(),
            job.dpi
        );
        let doc = common::open(&job.case.pdf);
        let page = doc.page(1).unwrap().unwrap();
        let rendered = render(&doc, &page, &options(job));
        match (&job.case.expect, rendered) {
            (Expect::NotReady(task), Err(Error::NotReady(_))) => {
                let run = run(&engine, api_options(job, "tiff"), &job.case.pdf);
                let mut errors = Vec::new();
                if error_code(&run).as_deref() != Some("render.not_ready") {
                    errors.push(format!("{label}: ждали render.not_ready"));
                }
                if !run.outputs.is_empty() {
                    errors.push(format!("{label}: выходы при отказе"));
                }
                let text = error_text(&run);
                if !text.starts_with("page 1: ") || !text.contains(task) {
                    errors.push(format!("{label}: текст отказа {text:?}"));
                }
                checked.fetch_add(1, Ordering::Relaxed);
                errors
            }
            // `Standard` (S1-24, «стандарт сильнее gs»): рендер без отказа, как у `Match`;
            // пластины операции сверяются с рендером, а не с gs (ответ координатора
            // S1-24 2026-11-29, ожидание соседа по Р12).
            (Expect::Match | Expect::Relation(_) | Expect::Standard, Ok(rendered)) => {
                let mut errors = Vec::new();
                for format in ["tiff", "png"] {
                    let run = run(&engine, api_options(job, format), &job.case.pdf);
                    errors.extend(check_files(
                        &run,
                        &rendered.plates,
                        format,
                        job.dpi,
                        &label,
                        true,
                    ));
                }
                checked.fetch_add(1, Ordering::Relaxed);
                errors
            }
            (expect, rendered) => vec![format!(
                "{label}: рендер {:?} при ожидании {expect:?}",
                rendered.err()
            )],
        }
    });
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "файлы ≠ пластины: {} ошибок:\n{}",
        errors.len(),
        errors.join("\n")
    );
    assert_eq!(checked.load(Ordering::Relaxed), total);
    eprintln!(
        "A4: {total} из {total} строк синтетики (шаг {step}), {:.1} с",
        started.elapsed().as_secs_f64()
    );
}

// ---------- синтетика цвета S1-15 ----------

/// Работа синтетики цвета: случай × режим × устройство, 72 dpi (как `color.tsv`).
struct ColorJob<'a> {
    case: &'a color_cases::Case,
    draft: bool,
    device: Device,
}

/// Работы всех случаев: файлы операции сверяются с рендером при тех же `Options`, набор
/// профилей случая (`gsref`, `foreign`) задаёт только эталон gs, A4 его не берёт.
fn color_jobs(cases: &[color_cases::Case]) -> (Vec<ColorJob<'_>>, usize) {
    let mut jobs = Vec::new();
    let mut foreign = 0;
    for case in cases {
        if case.set != common::Set::Gsref {
            foreign += 1;
        }
        for device in [Device::Tiffsep, Device::Psd16] {
            jobs.push(ColorJob {
                case,
                draft: false,
                device,
            });
            if case.draft != color_cases::Draft::No {
                jobs.push(ColorJob {
                    case,
                    draft: true,
                    device,
                });
            }
        }
    }
    (jobs, foreign)
}

/// A4 на синтетике цвета S1-15, все работы — `#[ignore]`, release (шаг CI вместе с
/// [`synthetic_files_all`]).
#[test]
#[ignore]
fn color_files_all() {
    color_files(1);
}

/// A4 на синтетике цвета в обычном `cargo test`: каждая 8-я работа.
#[test]
fn color_files_every_8th() {
    color_files(8);
}

fn color_files(step: usize) {
    let cases = color_cases::all();
    let (jobs, foreign) = color_jobs(&cases);
    let jobs: Vec<ColorJob<'_>> = jobs.into_iter().step_by(step).collect();
    let engine = engine();
    let started = std::time::Instant::now();
    let checked = AtomicUsize::new(0);
    let errors = parallel(&jobs, |job| {
        let mode = if job.draft {
            "черновик"
        } else {
            "обычный"
        };
        let label = format!("{} {mode} {}бит", job.case.name, job.device.number());
        let mut options = Options::new(72);
        options.bits = job.device.bits();
        options.draft = job.draft;
        let rendered = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(job.case.pdf.clone()),
            &ifpdf_model::Limits::default(),
        )
        .map_err(Error::Pdf)
        .and_then(|doc| {
            let page = doc.page(1).expect("страница 1").map_err(Error::Pdf)?;
            render(&doc, &page, &options)
        });
        let t = |format: &str| sep::Options {
            dpi: 72,
            bits: bits_of(job.device.number()),
            format: format_of(format),
            draft: job.draft,
            composite: job.device.number() == 8,
            ..Default::default()
        };
        let mut errors = Vec::new();
        match rendered {
            Ok(rendered) => {
                for format in ["tiff", "png"] {
                    let run = run(&engine, t(format), &job.case.pdf);
                    errors.extend(check_files(
                        &run,
                        &rendered.plates,
                        format,
                        72,
                        &label,
                        true,
                    ));
                }
            }
            Err(error) => {
                // Отказ рендера — тот же код у операции, выходов нет.
                let run = run(&engine, t("tiff"), &job.case.pdf);
                if error_code(&run).as_deref() != Some(error.code()) || !run.outputs.is_empty() {
                    errors.push(format!(
                        "{label}: рендер {}, операция {:?} {:?}, выходов {}",
                        error.code(),
                        error_code(&run),
                        error_text(&run),
                        run.outputs.len()
                    ));
                }
            }
        }
        checked.fetch_add(1, Ordering::Relaxed);
        errors
    });
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "файлы ≠ пластины (цвет): {} ошибок:\n{}",
        errors.len(),
        errors.join("\n")
    );
    assert_eq!(checked.load(Ordering::Relaxed), total);
    eprintln!(
        "A4 цвет: {total} из {total} работ (шаг {step}; из них случаев с набором foreign — \
         {foreign}), {:.1} с",
        started.elapsed().as_secs_f64()
    );
}

// ---------- JPEG ----------

fn facade(w: u32, h: u32, ink: &[u8], dpi: u16, quality: u8) -> Vec<u8> {
    let inverted: Vec<u8> = ink.iter().map(|v| 255 - v).collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: w,
            height: h,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &inverted,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality,
            subsampling: ifpdf_jpeg::Subsampling::S420,
            ycc: None,
            dpi: Some(dpi),
        },
    )
    .unwrap()
}

/// Плотность JFIF (APP0): единицы и X, Y.
fn jfif_density(b: &[u8]) -> Option<(u8, u16, u16)> {
    let at = b.windows(5).position(|w| w == b"JFIF\0")?;
    let units = *b.get(at + 7)?;
    let x = u16::from_be_bytes([*b.get(at + 8)?, *b.get(at + 9)?]);
    let y = u16::from_be_bytes([*b.get(at + 10)?, *b.get(at + 11)?]);
    Some((units, x, y))
}

/// A4, JPEG: все случаи синтетики 8 бит при 72 dpi и своём разрешении, качество 90 и 75 —
/// `#[ignore]`, release (шаг CI, как у [`synthetic_files_all`]).
#[test]
#[ignore]
fn jpeg_files_all() {
    jpeg_files(1);
}

/// A4, JPEG в обычном `cargo test`: каждый 4-й случай.
#[test]
fn jpeg_files_every_4th() {
    jpeg_files(4);
}

fn jpeg_files(step: usize) {
    let cases = cases::all();
    let jobs: Vec<Job<'_>> = jobs(&cases)
        .into_iter()
        .filter(|j| matches!(j.device, Device::Tiffsep))
        .filter(|j| matches!(j.case.expect, Expect::Match))
        .filter(|j| j.dpi == 72 || j.dpi == *j.case.dpis.first().unwrap())
        .step_by(step)
        .collect();
    let engine = engine();
    let errors = parallel(&jobs, |job| {
        let label = format!("{} {} dpi", job.case.name, job.dpi);
        let doc = common::open(&job.case.pdf);
        let page = doc.page(1).unwrap().unwrap();
        let plates = render(&doc, &page, &options(job)).unwrap().plates;
        let mut errors = Vec::new();
        for quality in [90u8, 75] {
            let mut t = api_options(job, "jpeg");
            t.quality = quality;
            let run = run(&engine, t, &job.case.pdf);
            if run.outcome.status == Status::Error {
                errors.push(format!("{label}: {}", error_text(&run)));
                continue;
            }
            let mut empty: Option<&[u8]> = None;
            for (plane, file) in plates.planes.iter().zip(plate_files(&plates, "jpg")) {
                let bytes = &output(&run, &file).bytes;
                let Samples::U8(ink) = &plane.samples else {
                    unreachable!()
                };
                let dpi = job.dpi as u16;
                if *bytes != facade(plates.width, plates.height, ink, dpi, quality) {
                    errors.push(format!("{label} q{quality} {file}: не вызов фасада"));
                }
                let header =
                    ifpdf_jpeg::read_header(bytes, &ifpdf_jpeg::Limits::default()).unwrap();
                if (header.components, header.precision, header.progressive) != (1, 8, false)
                    || header.arithmetic
                    || header.lossless
                {
                    errors.push(format!("{label} {file}: заголовок {header:?}"));
                }
                if jfif_density(bytes) != Some((1, dpi, dpi)) {
                    errors.push(format!(
                        "{label} {file}: плотность {:?}",
                        jfif_density(bytes)
                    ));
                }
                if ink.iter().all(|&v| v == 0) {
                    match empty {
                        Some(first) if first != bytes.as_slice() => {
                            errors.push(format!("{label} {file}: пустые пластины — разные байты"))
                        }
                        _ => empty = Some(bytes),
                    }
                }
            }
            if !output(&run, "p1.tif").bytes.starts_with(b"II\x2a\x00") {
                errors.push(format!("{label}: композит не TIFF"));
            }
        }
        errors
    });
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    eprintln!("A4 JPEG: {} работ (шаг {step})", jobs.len());
}

/// Белая страница: все четыре JPEG — одни байты и разжимаются в 255.
#[test]
fn white_jpeg_page_decodes_to_255() {
    let pdf = pdf(&[page("0 0 30 20", "")]);
    let run = run(
        &engine(),
        sep::Options {
            dpi: 72,
            format: sep::Format::Jpeg,
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(run.outcome.status, Status::Ok);
    let first = &output(&run, "p1(Cyan).jpg").bytes;
    for p in PROCESS {
        let bytes = &output(&run, &format!("p1({p}).jpg")).bytes;
        assert_eq!(bytes, first);
        let decoded = ifpdf_jpeg::decode(bytes, &ifpdf_jpeg::Limits::default(), None).unwrap();
        assert_eq!((decoded.width, decoded.height), (30, 20));
        assert!(decoded.data.iter().all(|&v| v == 255));
    }
}

// ---------- отказ и «черновик» ----------

fn text_page(media: &str) -> PageSpec<'_> {
    PageSpec {
        media,
        resources: FONT,
        content: "0 0 0 1 k 10 10 50 50 re f BT /F1 12 Tf 20 20 Td (a) Tj ET",
    }
}

const A4: &str = "0 0 595 842";

/// Пять страниц A4, третья с текстом: без «черновика» — `render.not_ready` списком,
/// выходов нет, растр не выделялся ни у одной страницы; с «черновиком» — файлы всех
/// страниц, `render.draft` и `skipped` у третьей.
#[test]
fn not_ready_page_refuses_before_any_raster() {
    let plain = page(A4, "0.2 0.4 0.6 0.8 k 10 10 500 700 re f");
    let pages = [
        page(A4, plain.content),
        page(A4, plain.content),
        text_page(A4),
        page(A4, plain.content),
        page(A4, plain.content),
    ];
    let file = pdf(&pages);
    let engine = engine();
    let (refused, peak) = peak_of(|| {
        run(
            &engine,
            sep::Options {
                dpi: 300,
                ..Default::default()
            },
            &file,
        )
    });
    assert_eq!(error_code(&refused).as_deref(), Some("render.not_ready"));
    assert_eq!(error_text(&refused), "page 3: R8+: text_mmtype1");
    // Одна пластина A4 при 300 dpi — 2 480 × 3 508 байт; не выделялась ни одна.
    let plane = 2480 * 3508;
    assert!(peak < plane / 2, "пик {peak} при пластине {plane}");

    // То же с `pages` в обратном порядке — список по возрастанию.
    let two = pdf_two_not_ready();
    let run2 = run(
        &engine,
        sep::Options {
            dpi: 72,
            pages: Some(vec![3, 1]),
            ..Default::default()
        },
        &two,
    );
    assert_eq!(
        error_text(&run2),
        "page 1: R8+: text_mmtype1; page 3: R8+: text_mmtype1"
    );

    let draft = run(
        &engine,
        sep::Options {
            dpi: 72,
            draft: true,
            ..Default::default()
        },
        &file,
    );
    assert_eq!(draft.outcome.status, Status::Warning);
    assert_eq!(draft.outputs.len(), 5 * 5);
    let data = draft.outcome.data.as_ref().unwrap();
    for (k, p) in data["pages"].as_array().unwrap().iter().enumerate() {
        let skipped = p["skipped"].as_array().unwrap();
        if k == 2 {
            assert_eq!(
                skipped,
                &vec![json!({"task": "R8+", "features": ["text_mmtype1"]})]
            );
        } else {
            assert!(skipped.is_empty());
        }
    }
    let warned: Vec<&str> = draft
        .outcome
        .messages
        .iter()
        .filter(|m| m.code == "render.draft")
        .map(|m| m.text.as_str())
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].starts_with("page 3: "), "{warned:?}");
    // Страница с текстом в «черновике» — пластины прямоугольника без текста.
    let rect_only = run(
        &engine,
        sep::Options {
            dpi: 72,
            pages: Some(vec![3]),
            draft: true,
            ..Default::default()
        },
        &pdf(&[
            page(A4, ""),
            page(A4, ""),
            page(A4, "0 0 0 1 k 10 10 50 50 re f"),
        ]),
    );
    for p in PROCESS {
        let file = format!("p3({p}).tif");
        assert_eq!(
            output(&draft, &file).bytes,
            output(&rect_only, &file).bytes,
            "{file}"
        );
    }
}

fn pdf_two_not_ready() -> Vec<u8> {
    pdf(&[
        text_page("0 0 20 20"),
        page("0 0 20 20", ""),
        text_page("0 0 20 20"),
    ])
}

/// Имена и порядок страниц тикета, `prefix`; при 16 бит композита нет.
#[test]
fn pages_order_prefix_and_sixteen_bits() {
    let pdf = pdf(&[
        page("0 0 20 10", "1 0 0 0 k 0 0 10 10 re f"),
        page("0 0 10 20", "0 0 0 1 k 0 0 5 5 re f"),
    ]);
    let engine = engine();
    let r = run(
        &engine,
        sep::Options {
            dpi: 72,
            pages: Some(vec![2, 1]),
            prefix: "job-".into(),
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(r.outcome.status, Status::Ok);
    let want: Vec<String> = [2, 1]
        .iter()
        .flat_map(|n| {
            PROCESS
                .iter()
                .map(move |p| format!("job-{n}({p}).tif"))
                .chain(std::iter::once(format!("job-{n}.tif")))
        })
        .collect();
    assert_eq!(names(&r), want);
    let data = r.outcome.data.unwrap();
    assert_eq!(data["pages"][0]["page"], 2);
    assert_eq!(
        (
            data["pages"][0]["width"].clone(),
            data["pages"][0]["height"].clone()
        ),
        (json!(10), json!(20))
    );
    assert_eq!(
        data["pages"][0]["plates"][3],
        json!({"ink": "Black", "kind": "process", "file": "job-2(Black).tif"})
    );
    let sixteen = run(
        &engine,
        sep::Options {
            dpi: 72,
            bits: sep::Bits::Sixteen,
            format: sep::Format::Png,
            composite: false,
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(sixteen.outputs.len(), 8);
    assert!(
        sixteen
            .outputs
            .iter()
            .all(|o| o.name.ends_with(".png") && o.bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
    );
    for p in sixteen.outcome.data.unwrap()["pages"].as_array().unwrap() {
        assert_eq!(p["composite"], Value::Null);
    }
    let no_composite = run(
        &engine,
        sep::Options {
            dpi: 72,
            composite: false,
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(no_composite.outputs.len(), 8);
}

// ---------- пределы операции (Р12) ----------

/// Страница 10 × 10 pt с плашкой Separation (перепись: одна плашка).
fn spot_page() -> Vec<u8> {
    pdf(&[PageSpec {
        media: "0 0 10 10",
        resources: "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >>",
        content: "/CS0 cs 1 scn 0 0 10 10 re f",
    }])
}

/// `samples` точно — после переписи, с плашками переписи: W·H·(4 + 1 + 4) больше
/// предела, W·H·(4 + 0 + 4) — нет. В пределе — все пластины и композит с плашкой.
#[test]
fn samples_exact_counts_census_spots() {
    let pdf = spot_page();
    let at = |samples: u64| {
        let engine = engine_with(ifpdf_separate::Limits {
            samples,
            ..Default::default()
        });
        run(
            &engine,
            sep::Options {
                dpi: 72,
                ..Default::default()
            },
            &pdf,
        )
    };
    let refused = at(100 * 8);
    assert_eq!(error_code(&refused).as_deref(), Some("separate.limit"));
    assert!(error_text(&refused).starts_with("after the census: plate samples 900 "));
    assert!(error_text(&refused).contains("pages"));
    let fits = at(100 * 9);
    assert_eq!(fits.outcome.status, Status::Ok);
    assert_eq!(
        names(&fits),
        [
            "p1(Cyan).tif",
            "p1(Magenta).tif",
            "p1(Yellow).tif",
            "p1(Black).tif",
            "p1s1(Spot).tif",
            "p1.tif"
        ]
    );
    let before = at(100 * 8 - 1);
    assert!(error_text(&before).starts_with("before the census: plate samples 800 "));
}

/// `output_bytes` — по факту записи: TIFF и PNG упираются в потолок «предел − сумма».
#[test]
fn output_bytes_is_checked_by_fact() {
    let pdf = pdf(&[page("0 0 100 100", "0.5 0 0 0 k 0 0 50 50 re f"); 3]);
    let whole = run(
        &engine(),
        sep::Options {
            dpi: 72,
            ..Default::default()
        },
        &pdf,
    );
    let total: u64 = whole.outputs.iter().map(|o| o.bytes.len() as u64).sum();
    for format in ["tiff", "png"] {
        let at = |output_bytes: u64| {
            let engine = engine_with(ifpdf_separate::Limits {
                output_bytes,
                ..Default::default()
            });
            run(
                &engine,
                sep::Options {
                    dpi: 72,
                    format: format_of(format),
                    ..Default::default()
                },
                &pdf,
            )
        };
        let fits: u64 = run(
            &engine(),
            sep::Options {
                dpi: 72,
                format: format_of(format),
                ..Default::default()
            },
            &pdf,
        )
        .outputs
        .iter()
        .map(|o| o.bytes.len() as u64)
        .sum();
        assert_eq!(at(fits).outcome.status, Status::Ok, "{format}");
        let over = at(fits - 1);
        assert_eq!(
            error_code(&over).as_deref(),
            Some("separate.limit"),
            "{format}"
        );
        assert!(
            error_text(&over).starts_with("page 3: "),
            "{}",
            error_text(&over)
        );
    }
    assert!(total > 0);
}

/// Работа интерпретатора за вызов (ревью диффа шага 3, п. 1): перепись, оценка рендера
/// (два прохода на страницу) до растра и факт рендера — одной суммой с пределом `work`.
#[test]
fn interpreter_work_is_summed_over_the_call() {
    // 10 повторов страницы в `/Kids` с общим потоком Flate 256 КиБ пробелов.
    let pdf = kids(
        1,
        "0 0 10 10",
        "/Filter /FlateDecode",
        &deflated_spaces(256 << 10),
    );
    // Работа переписи одной страницы — вторым путём, интерпретатором напрямую.
    let one = {
        let doc = common::open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        let geometry = ifpdf_render::geometry(&page, &Options::new(72))
            .unwrap()
            .value;
        let interpreter = ifpdf_content::Interpreter::new(
            &doc,
            ifpdf_content::Options {
                device: geometry.device,
                ..Default::default()
            },
        )
        .unwrap()
        .value;
        interpreter.inks(&page).unwrap().spent
    };
    let d = one.decoded as u64;
    assert!(d >= 256 << 10, "{d}");
    let at = |decoded: u64| {
        let engine = engine_with(ifpdf_separate::Limits {
            work: ifpdf_separate::Work {
                decoded,
                ..Default::default()
            },
            ..Default::default()
        });
        run(
            &engine,
            sep::Options {
                dpi: 72,
                ..Default::default()
            },
            &pdf,
        )
    };
    // Перепись 10 страниц и два прохода рендера на каждую — 30 проходов.
    let fits = at(30 * d);
    assert_eq!(error_code(&fits), None, "{}", error_text(&fits));
    assert_eq!(fits.outputs.len(), 50);
    let predicted = at(30 * d - 1);
    assert_eq!(error_code(&predicted).as_deref(), Some("separate.limit"));
    let text = error_text(&predicted);
    assert!(
        text.starts_with("after the census, by the render estimate (two passes per page): ")
            && text.contains(&format!("decompression bytes {} ", 30 * d))
            && text.contains("the pages field"),
        "{text}"
    );
    // Сумма переписи сверх предела — на 6-й странице.
    let census = at(5 * d);
    assert_eq!(error_code(&census).as_deref(), Some("separate.limit"));
    let text = error_text(&census);
    assert!(
        text.starts_with(&format!(
            "page 6, census: interpreter work per call: decompression bytes {} ",
            6 * d
        )),
        "{text}"
    );
}

/// Факт рендера — в той же сумме: перепись пропускает повтор формы, прогон рендера
/// исполняет каждый, и оценка «два прохода как перепись» его не видит.
#[test]
fn interpreter_work_of_render_is_checked_by_fact() {
    let form = "q Q ".repeat(100);
    let content = "/F Do ".repeat(10);
    let pdf = assemble(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /MediaBox [0 0 10 10] /Resources << /XObject << /F 5 0 R >> >> \
          /Contents 4 0 R >>"
            .to_vec(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
        .into_bytes(),
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Length {} >>\nstream\n{form}\n\
             endstream",
            form.len()
        )
        .into_bytes(),
    ]);
    // Вторым путём: перепись — интерпретатором, прогон — `render`.
    let (census, rendered) = {
        let doc = common::open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        let options = Options::new(72);
        let geometry = ifpdf_render::geometry(&page, &options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            &doc,
            ifpdf_content::Options {
                device: geometry.device,
                ..Default::default()
            },
        )
        .unwrap()
        .value;
        let census = interpreter.inks(&page).unwrap().spent.operators;
        (
            census,
            render(&doc, &page, &options).unwrap().content.operators,
        )
    };
    eprintln!("перепись {census} операторов, рендер {rendered}");
    assert!(
        rendered > 3 * census,
        "перепись {census}, рендер {rendered}"
    );
    let at = |operators: u64| {
        let engine = engine_with(ifpdf_separate::Limits {
            work: ifpdf_separate::Work {
                operators,
                ..Default::default()
            },
            ..Default::default()
        });
        run(
            &engine,
            sep::Options {
                dpi: 72,
                ..Default::default()
            },
            &pdf,
        )
    };
    // Перепись и два прохода рендера, каждый — не больше `Rendered::content`.
    let fits = at(census + 2 * rendered);
    assert_eq!(error_code(&fits), None, "{}", error_text(&fits));
    let over = at(census + 2 * rendered - 1);
    assert_eq!(error_code(&over).as_deref(), Some("separate.limit"));
    let text = error_text(&over);
    assert!(
        text.starts_with(&format!(
            "page 1, render: interpreter work per call: operators {} ",
            census + 2 * rendered
        )),
        "{text}"
    );
}

/// JPEG — худшая оценка до рендера против «предел − сумма».
#[test]
fn jpeg_worst_size_is_checked_before_render() {
    let pdf = pdf(&[page("0 0 16 16", "")]);
    let worst = ifpdf_plates::worst_size(
        ifpdf_plates::Format::Jpeg,
        16,
        16,
        ifpdf_plates::Bits::Eight,
        1,
    );
    let at = |output_bytes: u64| {
        let engine = engine_with(ifpdf_separate::Limits {
            output_bytes,
            ..Default::default()
        });
        run(
            &engine,
            sep::Options {
                dpi: 72,
                format: sep::Format::Jpeg,
                composite: false,
                ..Default::default()
            },
            &pdf,
        )
    };
    assert_eq!(at(4 * worst).outcome.status, Status::Ok);
    let over = at(4 * worst - 1);
    assert_eq!(error_code(&over).as_deref(), Some("separate.limit"));
    assert!(
        error_text(&over).contains("by the worst JPEG estimate before rendering"),
        "{}",
        error_text(&over)
    );
}

/// Страница 14 400 × 14 400 pt при 300 dpi (60 000² px, TIFF больше 2³² − 1 байт по худшей
/// оценке — BigTIFF, а не `separate.size`, бриф S1-36, Р5; выбор BigTIFF по размерам —
/// `ifpdf-plates/tests/rules.rs` `huge_tiff_is_bigtiff_and_cap_stops_it_without_allocation`)
/// при `memory` 4 ГиБ рисуется проходами (Р3; решение координатора 2026-12-02, п. 1 —
/// раньше отказ `memory`), и работа интерпретатора до рендера оценивается на каждый проход
/// плана (п. 2): предел, в который входят перепись и два прохода на страницу, но не на
/// каждый проход, — отказ `separate.limit` по оценке, без растра. Полный рендер — тест
/// `tiff_over_four_gib_renders_in_passes` (`#[ignore]`, замер A7).
#[test]
fn large_page_work_is_estimated_per_pass() {
    let pdf = pdf(&[page("0 0 14400 14400", &"q Q ".repeat(10))]);
    let doc =
        ifpdf_model::Document::open(pdf.clone().into(), &ifpdf_model::Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let options = Options::new(300);
    let geometry = ifpdf_render::geometry(&page, &options).unwrap().value;
    assert_eq!((geometry.width, geometry.height), (60_000, 60_000));
    let outcome = ifpdf_content::Interpreter::new(
        &doc,
        ifpdf_content::Options {
            device: geometry.device,
            ..Default::default()
        },
    )
    .unwrap()
    .value
    .inks(&page)
    .unwrap();
    let ops = outcome.spent.operators;
    assert!(ops > 0);
    let passes = u64::from(ifpdf_render::passes(&doc, &page, &options, &outcome).unwrap());
    assert!(passes > 1, "{passes}");
    let at = |operators: u64| {
        let engine = engine_with(ifpdf_separate::Limits {
            work: ifpdf_separate::Work {
                operators,
                ..Default::default()
            },
            ..Default::default()
        });
        peak_of(|| {
            run(
                &engine,
                sep::Options {
                    dpi: 300,
                    ..Default::default()
                },
                &pdf,
            )
        })
    };
    for operators in [3 * ops, (1 + 2 * passes) * ops - 1] {
        let (refused, peak) = at(operators);
        assert_eq!(error_code(&refused).as_deref(), Some("separate.limit"));
        let text = error_text(&refused);
        assert!(
            text.starts_with(
                "after the census, by the render estimate (two passes per page and a memory pass): "
            ) && text.contains(&format!("operators {} ", (1 + 2 * passes) * ops)),
            "{text}"
        );
        assert!(peak < 1 << 20, "пик {peak}");
    }
}

/// Полный рендер страницы 60 000² px при `memory` 4 ГиБ проходами с записью TIFF на диск
/// (BigTIFF) — замер A7 брифа S1-36 (пик RSS процесса — `/usr/bin/time -l`, число — в
/// `measurements.md`). Пишет на диск и идёт минуты: вне обычного прогона.
#[test]
#[ignore]
fn tiff_over_four_gib_renders_in_passes() {
    let dir = std::env::temp_dir().join(format!("s136-bigtiff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = pdf(&[page("0 0 14400 14400", "0.5 0 0 0 k 0 0 7200 14400 re f")]);
    let sink = FileSink::new(dir.clone());
    let resources = ifpdf_host::Resources {
        threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
        memory: 4 << 30,
    };
    let started = std::time::Instant::now();
    let done = run_with(
        &engine(),
        &sep::Options {
            dpi: 300,
            ..Default::default()
        },
        &pdf,
        &sink,
        resources,
    );
    eprintln!("A7: 60 000² px, memory 4 ГиБ — {:?}", started.elapsed());
    assert_eq!(done.outcome.status, Status::Ok, "{}", error_text(&done));
    for name in sink.names() {
        let path = dir.join(name);
        let mut head = [0u8; 4];
        std::io::Read::read_exact(&mut std::fs::File::open(&path).unwrap(), &mut head).unwrap();
        assert_eq!(head, *b"II\x2b\x00", "{path:?}: BigTIFF");
        eprintln!("{path:?}: {} байт", std::fs::metadata(&path).unwrap().len());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Бриф S1-36, шаг 12: `separate` при нескольких проходах рендера (строки пишутся по ходу,
/// `open_page` / `page_rows` / `close_page`) — те же файлы и отчёт, что одним проходом:
/// TIFF, PNG, JPEG, 8 и 16 бит, с композитом, плашкой и компоновщиком; в памяти и через
/// фабрику хоста.
#[test]
fn passes_write_same_files() {
    let spec = PageSpec {
        media: "0 0 100 150",
        resources: "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> \
                    /ExtGState << /G << /ca 0.5 /BM /Multiply >> >>",
        content: "0.5 0 0 0.2 k 0 0 100 150 re f /CS0 cs 1 scn 10 10 80 60 re f \
                  /G gs 0 0.7 0.3 0 k 20 40 60 100 re f 1 0 0 0 k 5 5 m 95 140 l 50 2 l h f",
    };
    let pdf = pdf(&[spec, page("0 0 50 70", "0 0 0 1 k 10 10 30 50 re f")]);
    let tickets = [
        sep::Options {
            dpi: 72,
            format: sep::Format::Tiff,
            ..Default::default()
        },
        sep::Options {
            dpi: 72,
            format: sep::Format::Tiff,
            bits: sep::Bits::Sixteen,
            composite: false,
            ..Default::default()
        },
        sep::Options {
            dpi: 72,
            format: sep::Format::Png,
            bits: sep::Bits::Sixteen,
            composite: false,
            ..Default::default()
        },
        sep::Options {
            dpi: 72,
            format: sep::Format::Png,
            ..Default::default()
        },
        sep::Options {
            dpi: 72,
            format: sep::Format::Jpeg,
            ..Default::default()
        },
    ];
    let files = |run: &Run| -> Vec<(String, Vec<u8>)> {
        run.outputs
            .iter()
            .map(|o| (o.name.clone(), o.bytes.clone()))
            .collect()
    };
    for ticket in &tickets {
        let one = run(&engine(), ticket.clone(), &pdf);
        assert_eq!(one.outcome.status, Status::Ok, "{}", error_text(&one));
        for pass_rows in [1u32, 7, 64] {
            let engine = ifpdf_separate::Separate {
                pass_rows,
                ..Default::default()
            };
            let passed = run(&engine, ticket.clone(), &pdf);
            assert_eq!(passed.outcome, one.outcome, "{ticket:?} по {pass_rows}");
            assert!(files(&passed) == files(&one), "{ticket:?} по {pass_rows}");
            let sink = DiskSink {
                free: None,
                files: std::sync::Mutex::new(Vec::new()),
            };
            let resources = ifpdf_host::Resources {
                threads: 4,
                memory: 4 << 30,
            };
            let streamed = run_with(&engine, ticket, &pdf, &sink, resources);
            assert_eq!(
                streamed.outcome, one.outcome,
                "{ticket:?} по {pass_rows}, хост"
            );
            let got: Vec<(String, Vec<u8>)> = sink
                .files
                .lock()
                .unwrap()
                .iter()
                .map(|(name, bytes)| (name.clone(), bytes.lock().unwrap().clone()))
                .collect();
            assert!(got == files(&one), "{ticket:?} по {pass_rows}, хост");
        }
    }
}

/// Файлы тестовой фабрики хоста: имя → байты после `commit`; свободное место тома —
/// задано.
struct DiskSink {
    free: Option<u64>,
    files: std::sync::Mutex<Vec<(String, Shared)>>,
}

/// Байты файла тестовой фабрики после `commit`.
type Shared = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

struct DiskFile {
    cursor: std::io::Cursor<Vec<u8>>,
    shared: Shared,
}

impl std::io::Write for DiskFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut self.cursor, data)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for DiskFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        std::io::Seek::seek(&mut self.cursor, pos)
    }
}

impl ifpdf_host::HostFile for DiskFile {
    fn commit(self: Box<Self>) -> std::io::Result<()> {
        *self.shared.lock().unwrap() = self.cursor.into_inner();
        Ok(())
    }
}

impl ifpdf_host::OutputSink for DiskSink {
    fn create(&self, name: &str) -> Result<Box<dyn ifpdf_host::HostFile>, ifpdf_host::Error> {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        self.files
            .lock()
            .unwrap()
            .push((name.to_string(), shared.clone()));
        Ok(Box::new(DiskFile {
            cursor: std::io::Cursor::new(Vec::new()),
            shared,
        }))
    }

    fn free_space(&self) -> Option<u64> {
        self.free
    }

    fn kind(&self) -> ifpdf_host::SinkKind {
        ifpdf_host::SinkKind::Disk
    }
}

/// Бриф S1-36, Р4, Р5, A8: с фабрикой хоста файлы пишутся ей потоком — те же байты и имена,
/// что в памяти, при 1 и 4 потоках; предел байтов на диске — min(1 ТиБ, свободно − 10 %):
/// сверх него — `separate.limit` по факту (в тексте — предел).
#[test]
fn streamed_outputs_and_disk_limit() {
    let pdf = pdf(&[page(
        "0 0 100 100",
        "0.5 0 0 0 k 0 0 50 50 re f 1 0 0 1 k 60 60 30 30 re f",
    ); 3]);
    let engine = engine();
    let memory = run(
        &engine,
        sep::Options {
            dpi: 150,
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(memory.outcome.status, Status::Ok);
    let total: u64 = memory.outputs.iter().map(|o| o.bytes.len() as u64).sum();
    let with = |free: Option<u64>, threads: usize| {
        let sink = DiskSink {
            free,
            files: std::sync::Mutex::new(Vec::new()),
        };
        let resources = ifpdf_host::Resources {
            threads,
            memory: 4 << 30,
        };
        let options = sep::Options {
            dpi: 150,
            ..Default::default()
        };
        let run = run_with(&engine, &options, &pdf, &sink, resources);
        let files: Vec<(String, Vec<u8>)> = sink
            .files
            .lock()
            .unwrap()
            .iter()
            .map(|(name, bytes)| (name.clone(), bytes.lock().unwrap().clone()))
            .collect();
        (run, files)
    };
    let expected: Vec<(String, Vec<u8>)> = memory
        .outputs
        .iter()
        .map(|o| (o.name.clone(), o.bytes.clone()))
        .collect();
    for threads in [1, 4] {
        let (run, files) = with(None, threads);
        assert_eq!(run.outcome.status, Status::Ok, "{}", error_text(&run));
        assert_eq!(run.outcome, memory.outcome);
        assert_eq!(files, expected, "потоков {threads}");
    }
    // Свободно F: предел F − ⌊F / 10⌋. Наименьшее F, при котором сумма файлов проходит, —
    // проходит, на байт меньше — нет.
    let mut free = (total * 10).div_ceil(9);
    while free - free / 10 < total {
        free += 1;
    }
    while free - 1 - (free - 1) / 10 >= total {
        free -= 1;
    }
    let (fits, _) = with(Some(free), 4);
    assert_eq!(fits.outcome.status, Status::Ok, "{}", error_text(&fits));
    let (over, _) = with(Some(free - 1), 4);
    assert_eq!(error_code(&over).as_deref(), Some("separate.limit"));
    let limit = (free - 1) - (free - 1) / 10;
    assert!(
        error_text(&over).starts_with(&format!(
            "page 3: outputs exceed the operation limit of {limit} bytes"
        )),
        "{}",
        error_text(&over)
    );
}
