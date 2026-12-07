//! The print proof on the RGB and gray devices of the gs mode (brief S1-47, P5a, P5b; R3, R5,
//! R7, R10, R11) with `-d<PREFIX>Proof`. Each selected page is a separate call of the
//! `ifpdf_preview` API
//! on the open document: plates → CMYK composite → print profile → sRGB
//! or sGrey. Only it computes colour; the CLI chooses the parameters by the keys and writes files.
//!
//! - by device — the samples and the file format ([`DEVICES`]): `png16m`, `jpeg`, `tiff24nc` —
//!   RGB on white; `pngalpha`, `png16malpha` — RGBA with a transparent background, as in gs;
//!   `pnggray`, `jpeggray`, `tiffgray` — a gray proof (`gray_from_composite`);
//! - the computation of pixels ([`pixels`]) and the writing of a page ([`page_file`]) are separate:
//!   writing
//!   will also be called by the output in the device space (S1-71);
//! - one anti-aliasing for text and graphics: the larger of `-dTextAlphaBits`,
//!   `-dGraphicsAlphaBits` (in gs they are separate);
//! - the files written by this run are deleted on failure (R10).
//!
//! Without `-d<PREFIX>Proof` the same page loop writes output in the device colour space
//! (brief S1-71 P2b, items 3–5): `ifpdf_preview::device_max_k` with `process` `Rgb` or `Gray`,
//! the device profile ([`device_profiles`]) and the file profile of the pixels.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ifpdf_preview::{
    EncodeError, FileProfile, Image, Preview, PreviewOptions, Samples, TiffCompression,
};

use super::boxes;
use super::exec::{Opened, Report, repair_code};
use super::output::Output;
use super::plan::Plan;
use super::raster::{created, emit, last, profiles, put, remove_user_units, resources};
use super::switches::Kind;
use crate::CliError;

/// The format of the page file (brief P5b, item 4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Png,
    Jpeg,
    Tiff,
}

/// The proof devices: the samples and the file format (brief P5b, item 4). `pngalpha`,
/// `png16malpha` — RGBA with a transparent background, as in gs.
pub const DEVICES: [(&str, Samples, Format); 8] = [
    ("png16m", Samples::Rgb, Format::Png),
    ("pngalpha", Samples::Rgba, Format::Png),
    ("png16malpha", Samples::Rgba, Format::Png),
    ("jpeg", Samples::Rgb, Format::Jpeg),
    ("tiff24nc", Samples::Rgb, Format::Tiff),
    ("pnggray", Samples::Gray, Format::Png),
    ("jpeggray", Samples::Gray, Format::Jpeg),
    ("tiffgray", Samples::Gray, Format::Tiff),
];

/// Строка устройства; прочие цветопробы не дают.
fn device(name: &str) -> Result<(Samples, Format), CliError> {
    DEVICES
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|&(_, samples, format)| (samples, format))
        .ok_or_else(|| {
            CliError::new(
                "device.not_ready",
                format!("device {name} is not available yet"),
            )
        })
}

/// The parameters of the page file by the keys (brief P5b, items 3, 5).
#[derive(Clone, Debug)]
pub struct FileParams {
    pub dpi: u32,
    /// The JPEG quality 1…100: `-dJPEGQ`, and `=0` and no key — 75 (measurement A).
    pub quality: u8,
    /// The TIFF compression: `-sCompression=lzw` or no compression (`none`, the gs default,
    /// measurement A).
    pub compression: TiffCompression,
    /// The pixel profile: `rgb` or `gray` of the set — TIFF by tag 34675, PNG and JPEG by
    /// [`file_profile`].
    pub icc: Vec<u8>,
    /// Value of the switch the profile came from; `None` — built-in profile.
    pub icc_name: Option<String>,
    /// The TIFF file cap is the limit of the in-memory output of `ifpdf_separate`, as for the CMYK
    /// devices.
    pub cap: u64,
}

/// The JPEG quality by `-dJPEGQ` (brief P5b, item 5): 1…100 — as is; 0 and no key — 75.
/// The other values on JPEG devices were already rejected by the plan.
pub fn quality(plan: &Plan) -> u8 {
    match last(&plan.switches, "JPEGQ").and_then(|s| s.value.int()) {
        Some(q @ 1..=100) => q as u8,
        _ => 75,
    }
}

/// Сжатие TIFF по `-sCompression` (бриф П5б, п. 3): `lzw` — LZW, иначе без сжатия.
fn compression(plan: &Plan) -> TiffCompression {
    match last(&plan.switches, "Compression").and_then(|s| s.value.text()) {
        Some("lzw") => TiffCompression::Lzw,
        _ => TiffCompression::None,
    }
}

/// The pixels of the device page from the preview: gray — the gray proof of the composite, RGB and
/// RGBA —
/// the preview image.
pub fn pixels(
    proof: &Preview,
    samples: Samples,
    profiles: &ifpdf_render::Profiles,
) -> Result<Image, ifpdf_render::Error> {
    Ok(match samples {
        Samples::Gray => Image {
            width: proof.width,
            height: proof.height,
            samples,
            data: ifpdf_preview::gray_from_composite(&proof.cmyk, profiles)?,
        },
        Samples::Rgb | Samples::Rgba => proof.image(),
    })
}

/// Name of the built-in grey profile in PNG `iCCP` (brief S1-71 P2b, item 5).
pub const BUILTIN_GRAY_NAME: &str = "sGrey-v4.icc";

/// Profile of a PNG or JPEG file of `samples` pixels (brief S1-71 P2b, item 5): from a
/// switch — `iCCP` named by its value; built-in RGB — `sRGB`; built-in grey — `iCCP` named
/// [`BUILTIN_GRAY_NAME`].
pub fn file_profile(samples: Samples, o: &FileParams) -> FileProfile<'_> {
    match (&o.icc_name, samples) {
        (Some(name), _) => FileProfile::Icc {
            name: name.as_bytes(),
            bytes: &o.icc,
        },
        (None, Samples::Gray) => FileProfile::Icc {
            name: BUILTIN_GRAY_NAME.as_bytes(),
            bytes: &o.icc,
        },
        (None, Samples::Rgb | Samples::Rgba) => FileProfile::Srgb(&o.icc),
    }
}

/// The page file by the device format (brief P5b, item 4); the PNG and JPEG profile — by
/// [`file_profile`].
pub fn page_file(image: &Image, format: Format, o: &FileParams) -> Result<Vec<u8>, EncodeError> {
    let profile = Some(file_profile(image.samples, o));
    match format {
        Format::Png => image.png(o.dpi, profile),
        Format::Jpeg => image.jpeg(o.dpi, o.quality, profile),
        Format::Tiff => image.tiff(o.dpi, o.compression, Some(&o.icc), o.cap),
    }
}

/// Output in the device colour space: an RGB or grey device without `-d<PREFIX>Proof`.
fn on_device(plan: &Plan) -> bool {
    matches!(plan.kind, Kind::RgbDevice | Kind::GrayDevice)
}

/// Profiles of the device path (brief S1-71 P2b, item 4): `-sDefault*Profile` or ours; the
/// output (device) profile — `-sOutputICCProfile`, else ours `sRGB.icc` or `sGrey-v4.icc`
/// (`gray`). Output intents are not read: with one `-dUsePDFX3Profile` is refused earlier.
pub fn device_profiles(plan: &Plan, gray: bool) -> Result<ifpdf_render::Profiles, CliError> {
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
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let own = if gray { b.gray } else { b.rgb };
    Ok(ifpdf_render::Profiles::new(
        read("DefaultGrayProfile")?.unwrap_or_else(|| Arc::from(b.gray)),
        read("DefaultRGBProfile")?.unwrap_or_else(|| Arc::from(b.rgb)),
        read("DefaultCMYKProfile")?.unwrap_or_else(|| Arc::from(b.cmyk)),
        read("OutputICCProfile")?.unwrap_or_else(|| Arc::from(own)),
    ))
}

/// Black point compensation of the device path by `-dBlackPtComp` (brief S1-71 P2b, item 3):
/// `=0` — off; `=1` and no switch — on.
fn bpc(plan: &Plan) -> bool {
    last(&plan.switches, "BlackPtComp").and_then(|s| s.value.int()) != Some(0)
}

/// Value of `-sOutputICCProfile` on the device path: the name of the file profile.
fn output_name(plan: &Plan) -> Option<String> {
    last(&plan.switches, "OutputICCProfile")
        .and_then(|s| s.value.text())
        .map(str::to_owned)
}

/// Умолчание `-dTextAlphaBits` и `-dGraphicsAlphaBits` устройства: у `pngalpha` — 4
/// (Devices.html, PNG), у `png16m`, `png16malpha` — 1; текст и графика — замер автора
/// брифа П5а (`measurements.md`).
fn default_alpha(device: &str) -> i64 {
    if device == "pngalpha" { 4 } else { 1 }
}

/// The largest anti-aliasing factor k and the warning `switch.alpha` (brief P5a, R4): k is the
/// larger of the values of `-dTextAlphaBits`, `-dGraphicsAlphaBits` (given or the device
/// default); 1 — no anti-aliasing, 2 — k not more than 2, 4 — k not more than 4. Values
/// other than 1, 2, 4 were already rejected by the plan.
pub fn alpha(plan: &Plan) -> (u8, Option<String>) {
    let of = |name: &str| {
        last(&plan.switches, name)
            .and_then(|s| s.value.int())
            .unwrap_or_else(|| default_alpha(plan.device.name))
    };
    let (text, graphics) = (of("TextAlphaBits"), of("GraphicsAlphaBits"));
    let k = match text.max(graphics) {
        n if n >= 4 => 4,
        n if n >= 2 => 2,
        _ => 1,
    };
    let warning = (text != graphics).then(|| {
        format!(
            "Warning: switch.alpha: -dTextAlphaBits={text} -dGraphicsAlphaBits={graphics}: one anti-aliasing for text and graphics; using {k}"
        )
    });
    (k, warning)
}

/// Ошибка API превью (бриф П5а, Р7): код — `Error::code()`, текст — `<вход>: page N: ` и
/// текст API без префикса кода; у предела — поля.
fn api(error: &ifpdf_render::Error, label: &str, number: u32) -> CliError {
    let code = error.code();
    let text = match error {
        ifpdf_render::Error::Limit { what, need, limit } => {
            format!("{what}: need {need}, limit {limit}")
        }
        other => {
            let shown = other.to_string();
            let prefix = format!("{code}: ");
            match shown.strip_prefix(&prefix) {
                Some(rest) => rest.to_owned(),
                None => shown,
            }
        }
    };
    CliError::new(code, format!("{label}: page {number}: {text}"))
}

fn model(label: &str, number: u32, e: ifpdf_model::Error) -> CliError {
    CliError::new(
        e.kind.code(),
        format!("{label}: page {number}: {}", e.message),
    )
}

/// Execute the proof device over the inputs already opened and checked (R7).
pub fn run(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    let (samples, format) = device(plan.device.name)?;
    let output = plan
        .output
        .as_ref()
        .ok_or_else(|| CliError::new("output.none", "the device needs an output file"))?;
    let total: usize = opened
        .iter()
        .filter(|o| o.doc.is_some())
        .map(|o| o.pages.len())
        .sum();
    if let Output::File(t) = output
        && t.number.is_none()
        && format == Format::Tiff
        && total > 1
    {
        // Р7, как `tiff32nc`: до рендера; gs пишет многостраничный TIFF (замер А).
        return Err(CliError::new(
            "output.template",
            format!(
                "{}: use %d in the output file name to write more than one page with {}",
                t.raw, plan.device.name
            ),
        ));
    }
    // PNG `iCCP` keyword of the device profile name — before rendering (brief S1-71 P2b,
    // item 5; gs: `invalid keyword`, no page, M26).
    if on_device(plan)
        && format == Format::Png
        && let Some(name) = output_name(plan)
        && ifpdf_preview::png_keyword(name.as_bytes()).is_none()
    {
        return Err(CliError::new(
            "profile.name",
            format!(
                "-sOutputICCProfile={name}: no byte of the name is allowed in a PNG profile name (Latin-1 32-126, 161-255)"
            ),
        ));
    }
    let (k, warning) = alpha(plan);
    report.warnings.extend(warning);
    remove_user_units(plan, opened)?;
    let device = (samples, format);
    created(|created| pages(plan, output, opened, report, created, k, device))
}

/// Страница за страницей: вызов превью на страницу.
fn pages(
    plan: &Plan,
    output: &Output,
    opened: &[Opened],
    report: &mut Report,
    created: &Mutex<Vec<PathBuf>>,
    k: u8,
    (samples, format): (Samples, Format),
) -> Result<(), CliError> {
    let resources = resources(plan);
    let device_path = on_device(plan);
    let mut file = FileParams {
        dpi: plan.dpi,
        quality: quality(plan),
        compression: compression(plan),
        icc: Vec::new(),
        icc_name: None,
        cap: ifpdf_separate::Limits::default().output_bytes,
    };
    let mut n = 0u32;
    let mut stream = Vec::new();
    for (source, o) in plan.inputs.iter().zip(opened) {
        let Some(doc) = &o.doc else { continue };
        let (Some(first), Some(last_page)) = (o.pages.first(), o.pages.last()) else {
            continue;
        };
        report
            .progress
            .push(format!("Processing pages {first} through {last_page}."));
        // Коды починки — только строкой конца (S1-61 П4), как у растра.
        for w in doc.warnings().iter().filter(|w| !repair_code(w.code)) {
            report
                .warnings
                .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
        }
        let mut render = ifpdf_render::Options::new(plan.dpi);
        render.annotations = !source.keys.hide_annots;
        render.draft = plan.draft;
        if device_path {
            // Standard mode: `gs_mode` and `color_gs` stay off (brief S1-71 P2b, item 3).
            render.process = match samples {
                Samples::Gray => ifpdf_render::Process::Gray,
                Samples::Rgb | Samples::Rgba => ifpdf_render::Process::Rgb,
            };
            render.bpc = bpc(plan);
            render.profiles = device_profiles(plan, samples == Samples::Gray)?;
            file.icc = render.profiles.bytes().output.to_vec();
            file.icc_name = output_name(plan);
        } else {
            render.bpc = true;
            render.profiles = profiles(plan, doc)?;
            let set = render.profiles.bytes();
            let (icc, switch) = match samples {
                Samples::Gray => (set.gray, "DefaultGrayProfile"),
                Samples::Rgb | Samples::Rgba => (set.rgb, "DefaultRGBProfile"),
            };
            file.icc = icc.to_vec();
            file.icc_name = last(&plan.switches, switch)
                .and_then(|s| s.value.text())
                .map(str::to_owned);
        }
        let set = render.profiles.clone();
        render.limits.memory = resources.memory;
        render.threads = resources.threads;
        let mut options = PreviewOptions {
            render,
            antialias: k > 1,
            transparent: samples == Samples::Rgba,
        };
        for &number in &o.pages {
            n += 1;
            report.progress.push(format!("Page {number}"));
            let page = doc
                .page(number as usize)
                .ok_or_else(|| {
                    CliError::new("pages.not_found", format!("{}: page {number}", o.label))
                })?
                .map_err(|e| model(&o.label, number, e))?;
            // Бокс — на каждой странице (бриф П7, п. 1); выбранный — с проверкой стороны 0
            // на тех же параметрах рендера.
            let chosen = boxes::choose(&source.keys.boxes, |kind| boxes::drawn(&page, kind));
            options.render.page_box = chosen.kind;
            if let Some(name) = chosen.name {
                let label = format!("{}: page {number}", o.label);
                boxes::side(&page, &options.render, name, &label)?;
            }
            // Предупреждения страницы рендер сам кладёт в `Preview::warnings` — свой цикл по
            // ним дал бы повтор (ревью диффа П5а, п. 1); документа — нет, они выше.
            let (image, warnings) = if device_path {
                let page = ifpdf_preview::device_max_k(doc, &page, &options, k)
                    .map_err(|e| api(&e, &o.label, number))?;
                (page.image, page.warnings)
            } else {
                let proof = ifpdf_preview::preview_max_k(doc, &page, &options, k)
                    .map_err(|e| api(&e, &o.label, number))?;
                let image = pixels(&proof, samples, &set).map_err(|e| api(&e, &o.label, number))?;
                (image, proof.warnings)
            };
            let bytes = page_file(&image, format, &file).map_err(|e| {
                CliError::new(
                    "internal.encode",
                    format!("{}: page {number}: {}", o.label, e.0),
                )
            })?;
            for w in warnings.iter().filter(|w| !repair_code(w.code)) {
                report.warnings.push(format!(
                    "Warning: {}: {}: page {number}: {}",
                    w.code, o.label, w.text
                ));
            }
            emit(output, n, &bytes, &mut stream, created)?;
        }
    }
    // Без `%d` — файлы подряд в один файл или в stdout (Р7), как у gs; у TIFF без `%d`
    // страница одна (проверено до рендера).
    if n > 0 {
        match output {
            Output::Stdout => report.data = stream,
            Output::File(t) if t.number.is_none() => put(&t.name(1), &stream, created)?,
            Output::File(_) => {}
        }
    }
    Ok(())
}
