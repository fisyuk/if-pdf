//! The CMYK devices of the gs mode (brief S1-47, P3; R3, R4, R5, R7, R10, R11): `tiffsep`,
//! `tiff32nc`, `pamcmyk32`, `inkcov`, `ink_cov`. Each selected page is a separate call of the
//! `separate` API (R11: the work limit is per call): it computes the plates and the composite, the
//! CLI
//! only names the files by the gs rule and writes the output.
//!
//! - `tiffsep` — plates and a TIFF composite; the names are R4;
//! - `tiff32nc`, `pamcmyk32`, `inkcov`, `ink_cov` — an 8-bit CMYK composite from the process
//!   plates of the render, all spot inks of the page go to `unavailable` (R3: ISO 32000-2 §8.6.6.4,
//!   the alternate colour space);
//! - `tiffscaled32` — `tiff32nc` with `-dDownScaleFactor` (brief S1-78, P2b);
//! - `tiff64nc` — a 16-bit CMYK composite from the 16-bit process plates, spot inks go to
//!   `unavailable`; `psdcmyk`, `psdcmyk16` — the plates of the page as channels of one PSD;
//!   `jpegcmyk` — an 8-bit CMYK JPEG composite, spot inks go to `unavailable` (brief S1-78, P1);
//! - the files written by this run are deleted on failure (R10).

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_host::{HostFile, MemorySink, OutputSink, Resources, SinkKind};
use ifpdf_model::{BoxKind, Document};
use ifpdf_separate::{
    Bits, CompositeFormat, Compression, FileNames, Format, KeepBlack, KeepCmyk, Options, PlateKind,
    Prefix, Separate,
};

use super::boxes;
use super::exec::{Opened, Report, repair_code};
use super::output::Output;
use super::parse::{Form, Switch, Value};
use super::plan::{InputKeys, Plan};
use crate::CliError;

/// Процессные краски в порядке пластин.
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// Устройство П3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Dev {
    Tiffsep,
    Tiff32nc,
    Pamcmyk32,
    /// Доля пикселей с краской.
    Inkcov,
    /// Средний тон × 100.
    InkCov,
    /// Композит CMYK 16 бит (бриф S1-78, П1).
    Tiff64nc,
    /// PSD CMYK 8 бит: каналы пластин.
    Psdcmyk,
    /// PSD CMYK 16 бит.
    Psdcmyk16,
    /// JPEG CMYK 8 бит.
    Jpegcmyk,
    /// `tiff32nc` with `-dDownScaleFactor` (brief S1-78, П2б, item 4).
    Tiffscaled32,
}

impl Dev {
    fn of(name: &str) -> Result<Dev, CliError> {
        Ok(match name {
            "tiffsep" => Dev::Tiffsep,
            "tiff32nc" => Dev::Tiff32nc,
            "pamcmyk32" => Dev::Pamcmyk32,
            "inkcov" => Dev::Inkcov,
            "ink_cov" => Dev::InkCov,
            "tiff64nc" => Dev::Tiff64nc,
            "psdcmyk" => Dev::Psdcmyk,
            "psdcmyk16" => Dev::Psdcmyk16,
            "jpegcmyk" => Dev::Jpegcmyk,
            "tiffscaled32" => Dev::Tiffscaled32,
            other => {
                return Err(CliError::new(
                    "device.not_ready",
                    format!("device {other} is not available yet"),
                ));
            }
        })
    }

    /// Файлы пишет `separate` прямо на диск (TIFF; PSD в файл — имя ровно из шаблона);
    /// иначе — файл страницы в памяти (PAM, JPEG, PSD в `-o -`).
    fn disk(self, output: &Output) -> bool {
        match self {
            Dev::Tiffsep | Dev::Tiff32nc | Dev::Tiff64nc | Dev::Tiffscaled32 => true,
            Dev::Psdcmyk | Dev::Psdcmyk16 => matches!(output, Output::File(_)),
            Dev::Pamcmyk32 | Dev::Inkcov | Dev::InkCov | Dev::Jpegcmyk => false,
        }
    }

    fn psd(self) -> bool {
        matches!(self, Dev::Psdcmyk | Dev::Psdcmyk16)
    }

    /// `-dDownScaleFactor` applies (brief S1-78, П2б, item 4); on the other CMYK devices
    /// the switch has no effect at any value (gs measurement). `jpegcmyk` only checks the
    /// value: N above 1 is refused there by the class table (К1j ruling, outcome (b)).
    fn downscales(self) -> bool {
        matches!(
            self,
            Dev::Tiffsep | Dev::Tiffscaled32 | Dev::Psdcmyk | Dev::Psdcmyk16 | Dev::Jpegcmyk
        )
    }
}

/// `-dDownScaleFactor=N` of the device `dev`: 1 without the switch and where it has no
/// effect. On the devices it applies to: an integer 1…8 written as an integer, and -r/N
/// at least 1 on both axes; otherwise `switch.value` before rendering (brief S1-78, П2б,
/// items 1 and 4).
fn downscale(plan: &Plan, dev: Dev) -> Result<u32, CliError> {
    let Some(switch) = last(&plan.switches, "DownScaleFactor").filter(|_| dev.downscales()) else {
        return Ok(1);
    };
    let max = ifpdf_separate::DOWNSCALE_MAX;
    let n = match switch.value {
        Value::Int(n) => u32::try_from(n).ok().filter(|n| (1..=max).contains(n)),
        _ => None,
    }
    .ok_or_else(|| {
        CliError::new(
            "switch.value",
            format!(
                "{}: the factor is a whole number 1 to {max} on {}",
                switch.raw, plan.device.name
            ),
        )
    })?;
    let axes = plan.resolution.unwrap_or([f64::from(plan.dpi); 2]);
    if axes.iter().any(|r| r / f64::from(n) < 1.0) {
        return Err(CliError::new(
            "switch.value",
            format!(
                "{}: the resolution {} x {} divided by {n} is below 1",
                switch.raw, axes[0], axes[1]
            ),
        ));
    }
    Ok(n)
}

/// Последний ключ с именем `name`.
pub(super) fn last<'a>(switches: &'a [Switch], name: &str) -> Option<&'a Switch> {
    switches.iter().rev().find(|s| s.name == name)
}

/// The writing of an ink in a plate name by gs (R4; S1-46 §3; `measurements.md`, part P1:
/// `%` → `%25`, `:` → `%3A`, `\` → `%5C`; `(`, `)`, space — as is): bytes outside printable
/// ASCII, `/`, `%`, `:`, `\` — `%XX` in capitals.
pub fn ink_record(name: &[u8]) -> String {
    let mut out = String::with_capacity(name.len());
    for &b in name {
        if (0x20..=0x7e).contains(&b) && !matches!(b, b'/' | b'%' | b':' | b'\\') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The plate name by the composite name (R4; §1, §2 E): a composite on `.tif`/`.tiff` without
/// regard to
/// case — the base + `(<writing>)` + the same extension in lower case; otherwise — the whole name +
/// `(<writing>).tif`.
pub fn plate_name(composite: &str, record: &str) -> String {
    let lower = composite.to_ascii_lowercase();
    for ext in [".tiff", ".tif"] {
        if lower.ends_with(ext) {
            let base = &composite[..composite.len() - ext.len()];
            return format!("{base}({record}){ext}");
        }
    }
    format!("{composite}({record}).tif")
}

/// Имена `tiffsep` страницы: композит — имя файла выходной страницы, пластины — Р4.
/// Плашка, чья запись без учёта регистра совпадает с процессной краской, получает свой
/// номер среди плашек страницы с 0, как у gs (замер П3, P3-C: `YELLOW`, `yellow` первыми —
/// `YELLOW0`, `yellow1`; `cyan`, `Black0`, `BLACK` — `cyan0`, `Black0`, `BLACK2`). Имя,
/// которое и после этого без учёта регистра совпадает с уже данным, получает наименьший
/// номер с 0, при котором имя без учёта регистра не совпадает ни с данным, ни с записью
/// любой краски страницы по переписи (`Gold`, `GOLD`, `GOLD0` → `Gold`, `GOLD1`, `GOLD0`;
/// ревью диффа П3, п. 1): gs оставляет его как есть, и на томе без учёта регистра (APFS,
/// NTFS по умолчанию) пластина затирает прежнюю (P3-C: `Gold`, `GOLD` — один файл) —
/// сознательное отличие.
struct GsNames {
    composite: String,
    used: Mutex<Vec<String>>,
    /// Записи всех плашек страницы строчными (перепись).
    inks: Vec<String>,
}

impl GsNames {
    fn new(composite: String, spots: &[Vec<u8>]) -> GsNames {
        GsNames {
            composite,
            used: Mutex::new(PROCESS.iter().map(|p| p.to_ascii_lowercase()).collect()),
            inks: spots
                .iter()
                .map(|s| ink_record(s).to_ascii_lowercase())
                .collect(),
        }
    }
}

impl FileNames for GsNames {
    fn plate(&self, _page: u32, kind: PlateKind, spot: usize, ink: &[u8], _ext: &str) -> String {
        let mut record = ink_record(ink);
        if kind == PlateKind::Spot {
            let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
            if PROCESS.iter().any(|p| p.eq_ignore_ascii_case(&record)) {
                // `spot` у `separate` — с 1, у gs — с 0.
                record = format!("{record}{}", spot.saturating_sub(1));
            }
            let taken = |name: &str, used: &[String]| {
                let lower = name.to_ascii_lowercase();
                used.contains(&lower) || self.inks.contains(&lower)
            };
            let suffixed = !record.eq_ignore_ascii_case(&ink_record(ink));
            if used.contains(&record.to_ascii_lowercase()) || suffixed && taken(&record, &used) {
                let mut k = 0u32;
                while taken(&format!("{record}{k}"), &used) {
                    k += 1;
                }
                record = format!("{record}{k}");
            }
            used.push(record.to_ascii_lowercase());
        }
        plate_name(&self.composite, &record)
    }

    fn composite(&self, _page: u32, _ext: &str) -> String {
        self.composite.clone()
    }

    fn check(&self, name: &str) -> Result<(), ifpdf_separate::Error> {
        gs_name(name).map_err(|text| ifpdf_separate::Error::new("output.name", text))
    }
}

/// Знаки, которые gs пишет в имени файла как есть (замер П3, P3-C; бриф П6б, п. 1 (в)).
/// На Windows отказ ОС — обычная ошибка вывода.
const GS_WRITES: [char; 6] = ['*', '?', '"', '<', '>', '|'];

/// Правило имени файла `tiffsep` и `tiff32nc` (композит и пластины): то же, что
/// `ifpdf_host::check_output_name` у `separate`, но знаки [`GS_WRITES`] пишутся. Ошибка —
/// текст с исходным именем.
fn gs_name(name: &str) -> Result<(), String> {
    let plain: String = name
        .chars()
        .map(|c| if GS_WRITES.contains(&c) { '_' } else { c })
        .collect();
    ifpdf_host::check_output_name(&plain)
        .map_err(|e| e.text.replace(&format!("{plain:?}"), &format!("{name:?}")))
}

/// Приёмник на диске: файлы в папке `dir`; созданные — в общий список запуска (Р10).
struct Disk {
    dir: PathBuf,
    created: Arc<Mutex<Vec<PathBuf>>>,
}

struct DiskFile(BufWriter<File>);

impl Write for DiskFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.write(data)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Seek for DiskFile {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(pos)
    }
}

impl HostFile for DiskFile {
    fn commit(mut self: Box<Self>) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl OutputSink for Disk {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, ifpdf_host::Error> {
        let path = self.dir.join(name);
        let file = File::create(&path).map_err(|e| {
            ifpdf_host::Error::new("output.write", format!("{}: {e}", path.display()))
        })?;
        self.created
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(path);
        Ok(Box::new(DiskFile(BufWriter::new(file))))
    }

    fn free_space(&self) -> Option<u64> {
        ifpdf_host::free_space(&self.dir)
    }

    fn kind(&self) -> SinkKind {
        SinkKind::Disk
    }
}

/// Папка и имя файла выходного имени.
fn split(name: &str) -> (PathBuf, String) {
    let path = Path::new(name);
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    (dir, file)
}

/// Ошибка API — код как есть (коды `separate` статические).
fn api(error: ifpdf_separate::Error, label: &str) -> CliError {
    let code = match error.code {
        Cow::Borrowed(code) => code,
        Cow::Owned(_) => "separate.error",
    };
    CliError::new(code, format!("{label}: {}", error.text))
}

/// Профили ключей (Р5): файлы → `ifpdf_render::Profiles::new`; умолчания — встроенные.
/// Без ключей — встроенный набор как есть (выход равен `separate` с умолчаниями).
/// `-dUsePDFX3Profile` с CMYK-профилем намерения входа — он и профиль вывода, и источник
/// DeviceCMYK, сильнее `-sDefaultCMYKProfile` (замер П3, P3-A;
/// `GhostscriptColorManagement.html`); не CMYK и с `-sOutputICCProfile` — отказ в плане.
pub(super) fn profiles(plan: &Plan, doc: &Document) -> Result<ifpdf_render::Profiles, CliError> {
    let intent = match super::cond::output_profile(doc, &plan.switches)? {
        Some((true, bytes)) => Some(bytes),
        _ => None,
    };
    let read = |name: &str| -> Result<Option<Arc<[u8]>>, CliError> {
        let Some(switch) = last(&plan.switches, name) else {
            return Ok(None);
        };
        let Some(path) = switch.value.text() else {
            return Ok(None);
        };
        std::fs::read(path)
            .map(|b| Some(Arc::from(b)))
            .map_err(|e| CliError::new("profile.read", format!("{}: {e}", switch.raw)))
    };
    let given = [
        read("DefaultGrayProfile")?,
        read("DefaultRGBProfile")?,
        match &intent {
            Some(bytes) => Some(Arc::clone(bytes)),
            None => read("DefaultCMYKProfile")?,
        },
        match intent {
            Some(bytes) => Some(bytes),
            None => read("OutputICCProfile")?,
        },
    ];
    if given.iter().all(Option::is_none) {
        return Ok(ifpdf_render::Profiles::default());
    }
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let [gray, rgb, cmyk, output] = given;
    Ok(ifpdf_render::Profiles::new(
        gray.unwrap_or_else(|| Arc::from(b.gray)),
        rgb.unwrap_or_else(|| Arc::from(b.rgb)),
        cmyk.unwrap_or_else(|| Arc::from(b.cmyk)),
        output.unwrap_or_else(|| Arc::from(b.output)),
    ))
}

/// Бокс страницы `number` по ключам входа (Р5; бриф П7, п. 1: выбор на странице —
/// [`boxes`]) и проверка стороны 0 выбранного бокса до рендера ([`boxes::side`]). Без
/// ключей страница не читается; страница не читается — путь прежний, ошибку даст рендер.
/// The side check gets the `dpi`, `resolution` and `media` of `plan`, the same values the
/// page render gets, so `-g`, `-dFIXEDMEDIA` and a fractional `-r` size the box as the
/// render does.
pub(super) fn page_box(
    keys: &InputKeys,
    doc: &Document,
    number: u32,
    plan: &Plan,
    label: &str,
) -> Result<BoxKind, CliError> {
    if keys.boxes.is_empty() {
        return Ok(BoxKind::Media);
    }
    let Some(Ok(page)) = doc.page(number as usize) else {
        return Ok(boxes::choose(&keys.boxes, |_| false).kind);
    };
    let chosen = boxes::choose(&keys.boxes, |kind| boxes::drawn(&page, kind));
    if let Some(name) = chosen.name {
        let mut options = ifpdf_render::Options::new(plan.dpi);
        options.resolution = plan.resolution;
        options.media = plan.media;
        options.page_box = chosen.kind;
        boxes::side(&page, &options, name, label)?;
    }
    Ok(chosen.kind)
}

/// Плашки страницы по переписи интерпретатора — те же, что видит `separate`.
fn spots(
    doc: &Document,
    number: u32,
    annotations: bool,
    force: ifpdf_content::Force,
    label: &str,
) -> Result<Vec<Vec<u8>>, CliError> {
    let at = |e: ifpdf_model::Error| {
        CliError::new(
            e.kind.code(),
            format!("{label}: page {number}: {}", e.message),
        )
    };
    let page = doc
        .page(number as usize)
        .ok_or_else(|| CliError::new("pages.not_found", format!("{label}: page {number}")))?
        .map_err(at)?;
    let mut interpreter = ifpdf_content::Interpreter::new(
        doc,
        ifpdf_content::Options {
            limits: ifpdf_content::Limits::default(),
            annotations,
            device: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        },
    )
    .map_err(at)?
    .value;
    // The census of the render under the same keys (brief S1-78-P3, п. 9).
    interpreter.set_force(force);
    let outcome = interpreter.inks(&page).map_err(at)?;
    Ok(outcome
        .inks
        .spots
        .iter()
        .map(|n| n.as_bytes().to_vec())
        .collect())
}

/// The `inkcov`/`ink_cov` line by an 8-bit CMYK PAM composite (§1, §2 A; the format — measurement
/// P3: `%8.5f` separated by spaces and ` CMYK OK`). `inkcov` — the share of pixels with a non-zero
/// channel;
/// `ink_cov` — the mean tint of the channel × 100 over the 8-bit values.
pub fn coverage(pam: &[u8], tone: bool) -> Result<String, CliError> {
    let bad = || CliError::new("internal.encode", "composite is not PAM CMYK 8 bit");
    let end = pam
        .windows(7)
        .position(|w| w == b"ENDHDR\n")
        .ok_or_else(bad)?
        + 7;
    let data = pam.get(end..).ok_or_else(bad)?;
    if data.is_empty() || data.len() % 4 != 0 {
        return Err(bad());
    }
    let n = (data.len() / 4) as f64;
    let mut count = [0u64; 4];
    let mut sum = [0u64; 4];
    for px in data.as_chunks::<4>().0 {
        for ((count, sum), &v) in count.iter_mut().zip(sum.iter_mut()).zip(px) {
            *count += u64::from(v != 0);
            *sum += u64::from(v);
        }
    }
    let value = |c: usize| {
        if tone {
            sum[c] as f64 * 100.0 / (n * 255.0)
        } else {
            count[c] as f64 / n
        }
    };
    Ok(format!(
        "{:8.5} {:8.5} {:8.5} {:8.5} CMYK OK\n",
        value(0),
        value(1),
        value(2),
        value(3)
    ))
}

/// Записать файл; созданный — в список записанных этим запуском.
pub(super) fn put(path: &str, bytes: &[u8], created: &Mutex<Vec<PathBuf>>) -> Result<(), CliError> {
    let fail = |e: std::io::Error| CliError::new("output.write", format!("{path}: {e}"));
    let mut file = File::create(path).map_err(fail)?;
    created
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(PathBuf::from(path));
    file.write_all(bytes).map_err(fail)
}

/// Имена файлов `tiffsep` (композит и пластины по переписи плашек) и `tiff32nc` (композит)
/// всех выбранных страниц — до первого рендера (Р7; бриф: имя длиннее предела тома —
/// ошибка до рендера). Правило имени — [`gs_name`], то же, что у `GsNames` при создании
/// файла: 1…255 байт, без `/ \ :` и управляющих; `* ? " < > |` пишутся, как у gs (замер
/// П3, P3-C; бриф П6б, п. 1 (в)).
fn check_names(
    plan: &Plan,
    output: &Output,
    opened: &[Opened],
    plates: bool,
) -> Result<(), CliError> {
    let Output::File(t) = output else {
        return Ok(());
    };
    let mut n = 0u32;
    for (source, o) in plan.inputs.iter().zip(opened) {
        let Some(doc) = &o.doc else { continue };
        for &number in &o.pages {
            n += 1;
            let (_, file) = split(&t.name(n));
            let mut all = vec![file.clone()];
            if plates {
                let force = super::keys::keys(&plan.switches).force;
                let spots = spots(doc, number, !source.keys.hide_annots, force, &o.label)?;
                let names = GsNames::new(file, &spots);
                for ink in PROCESS {
                    all.push(names.plate(number, PlateKind::Process, 0, ink.as_bytes(), "tif"));
                }
                for (i, ink) in spots.iter().enumerate() {
                    all.push(names.plate(number, PlateKind::Spot, i + 1, ink, "tif"));
                }
            }
            for name in &all {
                gs_name(name).map_err(|text| {
                    CliError::new("output.name", format!("{}: page {number}: {text}", o.label))
                })?;
            }
        }
    }
    Ok(())
}

/// `-dNoUserUnit`: `/UserUnit` выбранных страниц снят правкой документа в памяти, как у
/// `pdfwrite` (Р5; ревью диффа П1, п. 4).
pub(super) fn remove_user_units(plan: &Plan, opened: &mut [Opened]) -> Result<(), CliError> {
    for (source, o) in plan.inputs.iter().zip(opened.iter_mut()) {
        let Some(doc) = &mut o.doc else { continue };
        if source.keys.no_user_unit {
            let pages: Vec<usize> = o.pages.iter().map(|&p| p as usize).collect();
            doc.remove_user_units(&pages)
                .map_err(|e| CliError::new(e.kind.code(), format!("{}: {}", o.label, e.message)))?;
        }
    }
    Ok(())
}

/// Execute the CMYK device over the inputs already opened and checked (R7).
pub fn run(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    let dev = Dev::of(plan.device.name)?;
    // Before rendering and before writing (brief S1-78, П2б, item 4).
    let downscale = downscale(plan, dev)?;
    let output = plan
        .output
        .as_ref()
        .ok_or_else(|| CliError::new("output.none", "the device needs an output file"))?;
    let total: usize = opened
        .iter()
        .filter(|o| o.doc.is_some())
        .map(|o| o.pages.len())
        .sum();
    // Р7: до рендера; gs у `tiffsep` пишет стр. 1, у `tiff32nc` и `tiff64nc` —
    // многостраничный TIFF, у `psdcmyk` — пустой файл с кодом 0 (бриф S1-78, П1).
    let single = match output {
        Output::File(t) if t.number.is_none() && dev.disk(output) => Some(t.raw.as_str()),
        Output::Stdout if dev.psd() => Some("-"),
        _ => None,
    };
    if let Some(raw) = single
        && total > 1
    {
        return Err(CliError::new(
            "output.template",
            format!(
                "{raw}: use %d in the output file name to write more than one page with {}",
                plan.device.name
            ),
        ));
    }
    remove_user_units(plan, opened)?;
    // Brief S1-78-P3, п. 10: the values and the files of the colour keys, before any file
    // is written.
    super::keys::color(&plan.switches)?;
    super::keys::device_link(&plan.switches)?;
    // Brief S1-78-P3, п. 8: before the census of the plate names and before the render.
    super::black::run(plan, opened, report)?;
    if dev.disk(output) {
        check_names(plan, output, opened, dev == Dev::Tiffsep)?;
    }
    created(|created| pages(plan, dev, downscale, output, opened, report, created))
}

/// Вывод запуска: файлы, которые `write` создал, при её сбое удаляются (Р10).
pub(super) fn created<T>(
    write: impl FnOnce(&Arc<Mutex<Vec<PathBuf>>>) -> Result<T, CliError>,
) -> Result<T, CliError> {
    let created = Arc::new(Mutex::new(Vec::new()));
    let result = write(&created);
    if result.is_err() {
        for path in created
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            let _ = std::fs::remove_file(path);
        }
    }
    result
}

/// Ресурсы машины (бриф S1-36, Р3): память и потоки; потоки — `-dNumRenderingThreads`,
/// память — `--memory=<размер>` (S1-75 П3, Р1; без ключа — `Resources::for_machine`).
pub(super) fn resources(plan: &Plan) -> Resources {
    let (cores, physical) = (
        std::thread::available_parallelism().map_or(1, usize::from),
        ifpdf_host::physical_memory(),
    );
    resources_on(plan, cores, physical)
}

/// [`resources`] машины с `cores` ядер и `physical` байт памяти.
fn resources_on(plan: &Plan, cores: usize, physical: Option<u64>) -> Resources {
    let (mut resources, _) = Resources::for_machine(cores, physical);
    if let Some(n) = last(&plan.switches, "NumRenderingThreads").and_then(|s| s.value.int()) {
        resources.threads = usize::try_from(n.max(1)).unwrap_or(1);
    }
    // Повтор ключа — действует последний.
    if let Some(bytes) = plan
        .switches
        .iter()
        .rev()
        .find(|s| s.form == Form::Memory)
        .and_then(|s| s.value.int())
        .and_then(|n| u64::try_from(n).ok())
    {
        resources.memory = bytes;
    }
    resources
}

/// Страница за страницей: вызов `separate` на страницу.
fn pages(
    plan: &Plan,
    dev: Dev,
    downscale: u32,
    output: &Output,
    opened: &[Opened],
    report: &mut Report,
    created: &Arc<Mutex<Vec<PathBuf>>>,
) -> Result<(), CliError> {
    // BPC — всегда явно (Р5): ключ или правило gs при намерении по умолчанию
    // (RelativeColorimetric — включена; решение 2026-12-03).
    let bpc = last(&plan.switches, "BlackPtComp").is_none_or(|s| s.value != Value::Int(0));
    // `-dKPreserve` — действующее (последнее) значение, как у плана `pdfwrite`: 1 — K only,
    // 2 — K plane lcms (S1-54 Ч1а); 0 и без ключа — выключено. Таблица пускает 1 и 2 только
    // на CMYK-устройства.
    let cmyk = match last(&plan.switches, "KPreserve").and_then(|s| s.value.int()) {
        Some(1) => KeepCmyk::LcmsKOnly,
        Some(2) => KeepCmyk::LcmsKPlane,
        _ => KeepCmyk::Off,
    };
    // Форма брифа (Ч1а): вне `ifpdf-color` — только `..KeepBlack::OFF`, Ч1б добавит поля.
    #[allow(clippy::needless_update)]
    let keep_black = KeepBlack {
        cmyk,
        ..KeepBlack::OFF
    };
    // Render keys (brief S1-78-P3, п. 10): the table lets them through on CMYK only.
    let mut keys = super::keys::keys(&plan.switches);
    keys.color = super::keys::color(&plan.switches)?;
    // The device link (п. 7): the process plates of every page go through it.
    let device_link = super::keys::device_link(&plan.switches)?;
    let compression = match last(&plan.switches, "Compression").and_then(|s| s.value.text()) {
        // PSD и JPEG сжатия на выбор нет: ключ без действия (бриф S1-78, П1, п. 5).
        _ if dev.psd() || dev == Dev::Jpegcmyk => Compression::None,
        Some("lzw") => Compression::Lzw,
        Some("none") => Compression::None,
        _ if dev == Dev::Tiffsep => Compression::Lzw,
        _ => Compression::None,
    };
    // `-dJPEGQ`: 1…100; 0 и без ключа — 75 (бриф П5б, п. 5).
    let quality = last(&plan.switches, "JPEGQ")
        .and_then(|s| s.value.int())
        .and_then(|q| u8::try_from(q).ok())
        .filter(|q| (1..=100).contains(q))
        .unwrap_or(75);
    let bits = match dev {
        Dev::Tiff64nc | Dev::Psdcmyk16 => Bits::Sixteen,
        _ => Bits::Eight,
    };
    let resources = resources(plan);
    let mut n = 0u32;
    let mut text = String::new();
    let mut stream = Vec::new();
    for (source, o) in plan.inputs.iter().zip(opened) {
        let Some(doc) = &o.doc else { continue };
        let (Some(first), Some(last_page)) = (o.pages.first(), o.pages.last()) else {
            continue;
        };
        report
            .progress
            .push(format!("Processing pages {first} through {last_page}."));
        let annotations = !source.keys.hide_annots;
        let profiles = profiles(plan, doc)?;
        for &number in &o.pages {
            n += 1;
            report.progress.push(format!("Page {number}"));
            let census = spots(doc, number, annotations, keys.force, &o.label)?;
            let unavailable = if dev == Dev::Tiffsep || dev.psd() {
                Vec::new()
            } else {
                census.clone()
            };
            let label = format!("{}: page {number}", o.label);
            let options = Options {
                pages: Some(vec![number]),
                dpi: plan.dpi,
                resolution: plan.resolution,
                media: plan.media,
                downscale,
                device_link: device_link.clone(),
                page_box: page_box(&source.keys, doc, number, plan, &label)?,
                composite: !dev.psd(),
                annotations,
                draft: plan.draft,
                bpc,
                keep_black,
                keys: keys.clone(),
                unavailable,
                profiles: profiles.clone(),
                compression,
                plates: dev == Dev::Tiffsep || dev.psd(),
                composite_format: match dev {
                    Dev::Tiffsep | Dev::Tiff32nc | Dev::Tiff64nc | Dev::Tiffscaled32 => {
                        CompositeFormat::Tiff
                    }
                    Dev::Jpegcmyk => CompositeFormat::Jpeg,
                    _ => CompositeFormat::Pam,
                },
                format: if dev.psd() { Format::Psd } else { Format::Tiff },
                bits,
                quality,
                icc: !matches!(
                    dev,
                    Dev::Tiffsep | Dev::Pamcmyk32 | Dev::Inkcov | Dev::InkCov
                ),
                ..Options::default()
            };
            let separate = Separate::default();
            let warnings = match output {
                Output::File(t) if dev.disk(output) => {
                    let (dir, file) = split(&t.name(n));
                    let sink = Disk {
                        dir,
                        created: Arc::clone(created),
                    };
                    let names = GsNames::new(file, &census);
                    separate
                        .run_named(doc, &options, &names, &sink, resources)
                        .map_err(|e| api(e, &o.label))?
                        .warnings
                }
                _ => {
                    let sink = MemorySink::new();
                    let done = separate
                        .run_named(doc, &options, &Prefix("p"), &sink, resources)
                        .map_err(|e| api(e, &o.label))?;
                    let ext = match dev {
                        Dev::Jpegcmyk => "jpg",
                        Dev::Psdcmyk | Dev::Psdcmyk16 => "psd",
                        _ => "pam",
                    };
                    let pam = sink.take(&format!("p{number}.{ext}")).ok_or_else(|| {
                        CliError::new("internal.encode", format!("{label}: no composite"))
                    })?;
                    match dev {
                        Dev::Pamcmyk32 | Dev::Jpegcmyk | Dev::Psdcmyk | Dev::Psdcmyk16 => {
                            emit(output, n, &pam, &mut stream, created)?
                        }
                        _ => {
                            let line = coverage(&pam, dev == Dev::InkCov)?;
                            match output {
                                Output::File(t) if t.number.is_some() => {
                                    put(&t.name(n), line.as_bytes(), created)?;
                                }
                                _ => text.push_str(&line),
                            }
                        }
                    }
                    done.warnings
                }
            };
            for (code, w) in warnings {
                // Коды починки — только строкой конца (S1-61 П4, ревью диффа п. 1).
                if repair_code(code) {
                    continue;
                }
                report
                    .warnings
                    .push(format!("Warning: {code}: {}: {w}", o.label));
            }
        }
    }
    // Без `%d` — всё подряд в один файл или в stdout (Р7).
    let tail: Vec<u8> = if text.is_empty() {
        stream
    } else {
        text.into_bytes()
    };
    if n > 0 && !dev.disk(output) {
        match output {
            Output::Stdout => report.data = tail,
            Output::File(t) if t.number.is_none() => put(&t.name(1), &tail, created)?,
            Output::File(_) => {}
        }
    }
    Ok(())
}

/// Изображение страницы: с `%d` — свой файл, иначе — в общий поток.
pub(super) fn emit(
    output: &Output,
    n: u32,
    image: &[u8],
    stream: &mut Vec<u8>,
    created: &Mutex<Vec<PathBuf>>,
) -> Result<(), CliError> {
    match output {
        Output::File(t) if t.number.is_some() => put(&t.name(n), image, created),
        _ => {
            stream.extend_from_slice(image);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse, plan};
    use super::*;

    fn plan_of(args: &[&str]) -> Result<Plan, crate::CliError> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let mut read = |_: &str| -> Result<String, String> { Err("@-файлов нет".into()) };
        let items = parse::parse(&args, &mut read)?;
        plan::plan(&items, None)
    }

    /// Ч4 S1-75 П3 (R1): without the switch — `Resources::for_machine`; `--memory=4GiB` —
    /// memory 4 GiB, threads as before, a repeat — the last one; `-dNumRenderingThreads` —
    /// threads only; a wrong size — a refusal. After the first input the switch is not
    /// applied, as a device switch (the plan rule of S1-47: neither an input switch,
    /// `--repair` nor an own `-dif…` switch): a `switch.ignored` warning, machine resources.
    /// Rollback О5 (the switch does not reach `resources()`, or without it not `for_machine`)
    /// — red.
    #[test]
    fn memory_switch_sets_memory_only() {
        let (cores, physical) = (8usize, Some(16u64 << 30));
        let (machine, _) = Resources::for_machine(cores, physical);
        let with = |extra: &[&str]| {
            let mut args = vec!["-sDEVICE=tiffsep", "-o", "out_1.tif"];
            args.extend_from_slice(extra);
            resources_on(&plan_of(&args).expect("план"), cores, physical)
        };
        assert_eq!(with(&[]), machine);
        let four = Resources {
            memory: 4 << 30,
            ..machine
        };
        assert_ne!(four, machine);
        assert_eq!(with(&["--memory=4GiB"]), four);
        assert_eq!(with(&["--memory=1GiB", "--memory=4GiB"]), four);
        let threads = Resources {
            threads: 3,
            ..machine
        };
        assert_ne!(threads, machine);
        assert_eq!(with(&["-dNumRenderingThreads=3"]), threads);
        assert_eq!(
            with(&["-dNumRenderingThreads=3", "--memory=4GiB"]),
            Resources {
                threads: 3,
                memory: 4 << 30
            }
        );
        for wrong in ["--memory=4XB", "--memory"] {
            let args = ["-sDEVICE=tiffsep", "-o", "out_1.tif", wrong];
            let Err(error) = plan_of(&args) else {
                panic!("{wrong}: план без отказа");
            };
            assert_eq!(error.code, "switch.value", "{wrong}");
        }
        let after = [
            "-sDEVICE=tiffsep",
            "-o",
            "out_1.tif",
            "in_1.pdf",
            "--memory=4GiB",
        ];
        let after = plan_of(&after).expect("plan");
        assert!(
            after
                .warnings
                .iter()
                .any(|w| w.contains("switch.ignored: --memory=4GiB")),
            "after the input: {:?}",
            after.warnings
        );
        assert_eq!(resources_on(&after, cores, physical), machine);
    }
}
