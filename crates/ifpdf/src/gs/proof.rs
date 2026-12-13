//! The print proof on the RGB and gray devices of the gs mode (brief S1-47, P5a, P5b; R3, R5,
//! R7, R10, R11) with `-d<PREFIX>Proof`. Each selected page is a separate call of the
//! `ifpdf_preview` API
//! on the open document: plates → CMYK composite → print profile → sRGB
//! or sGrey. Only it computes colour; the CLI chooses the parameters by the keys and writes files.
//!
//! - by device — the samples and the file format ([`DEVICES`]): `png16m`, `jpeg`, `tiff24nc` —
//!   RGB on white; `pngalpha`, `png16malpha` — RGBA with a transparent background, as in gs;
//!   `pnggray`, `jpeggray`, `tiffgray` — a gray proof (`gray_from_composite`); `tiffscaled24`
//!   and `tiffscaled8` — `tiff24nc` and `tiffgray` with `-dDownScaleFactor` on the final pixels
//!   (brief S1-78 P5a, decision 2); `pbmraw`, `pngmono` (the default screen), `pngmonod`,
//!   `tiffscaled` (the error diffusion) — the 1-bit halftone of the `tiffgray` image (brief
//!   S1-78 P5b, decisions 2, 5, 6);
//! - the computation of pixels ([`pixels`]) and the writing of a page ([`page_file`]) are separate:
//!   writing
//!   will also be called by the output in the device space (S1-71);
//! - one anti-aliasing for text and graphics: the larger of `-dTextAlphaBits`,
//!   `-dGraphicsAlphaBits` (in gs they are separate);
//! - the files written by this run are deleted on failure (R10).
//!
//! Without `-d<PREFIX>Proof` the same page loop writes output in the device colour space
//! (brief S1-71 P2b, items 3–5): `ifpdf_preview::device_max_k` with `process` `Rgb` or `Gray`,
//! the device profile ([`device_profiles`]) and the file profile of the pixels; `pbmraw` and
//! `pngmono` screen `ifpdf_preview::screen_page` there, the 16-bit screen input (brief S1-136
//! P1, D2).
//!
//! On both paths (brief S1-181 P2, D6) `png16m`, `pngalpha`, `png16malpha` and `pnggray` hand
//! the image's rows to `ifpdf_preview::PngRows` as each finishes (`proof_rows_max_k`,
//! `device_rows_max_k`), so the page image is never held whole. The other formats take the
//! whole image as before.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ifpdf_preview::{
    EncodeError, FileProfile, Halftone, Image, ImageRows, OneBitCompression, OneBitImage, PngRows,
    Preview, PreviewOptions, Samples, Screen, ScreenInk, TiffCompression,
};

use super::boxes;
use super::exec::{Opened, Report, repair_code};
use super::output::Output;
use super::plan::Plan;
use super::raster::{
    created, downscale_factor, emit, last, min_feature, onebit_compression, profiles, put,
    remove_user_units, resources,
};
use super::switches::Kind;
use crate::CliError;

/// The PNG file of a page by rows (brief S1-181 P2, D6): the writer's own error, which the render
/// returns as an options error, is kept to be reported as the encoder's.
struct PngFile<'p> {
    png: PngRows<'p>,
    error: Option<EncodeError>,
}

impl PngFile<'_> {
    fn fail(&mut self, error: EncodeError) -> ifpdf_render::Error {
        let out = ifpdf_render::Error::Options(error.0.clone());
        self.error = Some(error);
        out
    }
}

impl ImageRows for PngFile<'_> {
    fn begin(
        &mut self,
        _k: u8,
        width: u32,
        height: u32,
        samples: Samples,
    ) -> Result<(), ifpdf_render::Error> {
        self.png
            .start(width, height, samples)
            .map_err(|e| self.fail(e))
    }

    fn row(&mut self, row: &[u8]) -> Result<(), ifpdf_render::Error> {
        self.png.push(row).map_err(|e| self.fail(e))
    }
}

/// The format of the page file (brief P5b, item 4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Png,
    Jpeg,
    Tiff,
    /// PBM P4 (`pbmraw`, brief S1-78 P5b).
    Pbm,
}

/// The proof devices: the samples and the file format (brief P5b, item 4). `pngalpha`,
/// `png16malpha` — RGBA with a transparent background, as in gs.
pub const DEVICES: [(&str, Samples, Format); 14] = [
    ("png16m", Samples::Rgb, Format::Png),
    ("pngalpha", Samples::Rgba, Format::Png),
    ("png16malpha", Samples::Rgba, Format::Png),
    ("jpeg", Samples::Rgb, Format::Jpeg),
    ("tiff24nc", Samples::Rgb, Format::Tiff),
    ("tiffscaled24", Samples::Rgb, Format::Tiff),
    ("pnggray", Samples::Gray, Format::Png),
    ("jpeggray", Samples::Gray, Format::Jpeg),
    ("tiffgray", Samples::Gray, Format::Tiff),
    ("tiffscaled8", Samples::Gray, Format::Tiff),
    ("pbmraw", Samples::Gray, Format::Pbm),
    ("pngmono", Samples::Gray, Format::Png),
    ("pngmonod", Samples::Gray, Format::Png),
    ("tiffscaled", Samples::Gray, Format::Tiff),
];

/// `tiffgray` and `tiff24nc` with `-dDownScaleFactor` (brief S1-78 P5a, decision 2); the error
/// diffusion devices sum the N × N blocks (brief S1-78 P5b, decision 6).
fn downscales(name: &str) -> bool {
    matches!(
        name,
        "tiffscaled8" | "tiffscaled24" | "tiffscaled" | "pngmonod"
    )
}

/// The 1-bit halftone of a gray device (brief S1-78 P5b): `Some(true)` — the default screen,
/// `Some(false)` — the error diffusion, `None` — an 8-bit device.
fn screened(name: &str) -> Option<bool> {
    match name {
        "pbmraw" | "pngmono" => Some(true),
        "pngmonod" | "tiffscaled" => Some(false),
        _ => None,
    }
}

/// The device line; other proofs give none.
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
    /// The TIFF resolution per axis: `dpi`, or `dpi`/N with `-dDownScaleFactor=N` (brief S1-78
    /// P5a, decision 2). PNG and JPEG take `dpi`.
    pub resolution: [f64; 2],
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

/// TIFF compression by `-sCompression` (brief P5b, item 3): `lzw` — LZW, otherwise none.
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
        Format::Tiff => image.tiff_at(o.resolution, o.compression, Some(&o.icc), o.cap),
        Format::Pbm => Err(EncodeError("PBM: 1-bit devices only".into())),
    }
}

/// The 1-bit page file of a halftoned gray device (brief S1-78 P5b): the halftone of the
/// full-size `tiffgray` image, then PBM, PNG with the profile chunks of `pnggray`, or a
/// bilevel TIFF with the profile of `tiffgray`; resolution r/N, as the 8-bit files.
fn onebit_file(
    image: &Image,
    halftone: Halftone<'_>,
    format: Format,
    o: &FileParams,
    compression: OneBitCompression,
) -> Result<Vec<u8>, EncodeError> {
    onebit_bytes(&image.halftone(halftone)?, format, o, compression)
}

/// The file of a 1-bit page.
fn onebit_bytes(
    one: &OneBitImage,
    format: Format,
    o: &FileParams,
    compression: OneBitCompression,
) -> Result<Vec<u8>, EncodeError> {
    match format {
        Format::Pbm => one.pbm(),
        Format::Png => one.png(o.resolution, Some(file_profile(Samples::Gray, o)), o.cap),
        Format::Tiff => one.tiff(o.resolution, compression, Some(&o.icc), o.cap),
        Format::Jpeg => Err(EncodeError("JPEG: no 1-bit file".into())),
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

/// Default of `-dTextAlphaBits` and `-dGraphicsAlphaBits` of the device: for `pngalpha` 4
/// (Devices.html, PNG), for `png16m`, `png16malpha` 1; text and graphics — the measurement of the
/// brief author P5a (`measurements.md`).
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

/// Preview API error (brief P5a, R7): the code is `Error::code()`, the text is `<input>: page N: `
/// and the API text without the code prefix; for a limit — the fields.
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
    // Before rendering and before writing, the check of the CMYK devices (brief S1-78 P5a,
    // decision 2).
    let factor = if downscales(plan.device.name) {
        downscale_factor(plan)?
    } else {
        1
    };
    let feature = if screened(plan.device.name) == Some(false) {
        min_feature(plan)?
    } else {
        false
    };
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
        // R7, as `tiff32nc`: before the render; gs writes a multi-page TIFF (measurement A).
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
    // `pbmraw` and `pngmono`: the alpha switches have no action, as gs (brief S1-78 P5b,
    // decision 8).
    let (k, warning) = if screened(plan.device.name) == Some(true) {
        (1, None)
    } else {
        alpha(plan)
    };
    report.warnings.extend(warning);
    remove_user_units(plan, opened)?;
    let device = (samples, format, (factor, feature));
    let cancel = report.cancel.clone();
    created(&cancel, |created| {
        pages(plan, output, opened, report, created, k, device)
    })
}

/// The page image downscaled by `n` (brief S1-78 P5a, decision 2), with or without the print
/// proof: the render is unchanged. An empty output is `separate.size`, as on the CMYK devices.
fn scaled(image: Image, n: u32, label: &str, number: u32) -> Result<Image, CliError> {
    if n < 2 {
        return Ok(image);
    }
    let (w, h) = (image.width / n, image.height / n);
    if w == 0 || h == 0 {
        return Err(CliError::new(
            "separate.size",
            format!(
                "{label}: page {number}: render raster {} × {} at downscale {n}: the output {w} × {h} is empty; exclude the page with pages or lower the factor",
                image.width, image.height
            ),
        ));
    }
    image.downscale(n).map_err(|e| {
        CliError::new(
            "internal.encode",
            format!("{label}: page {number}: {}", e.0),
        )
    })
}

/// Page by page: a preview call per page.
fn pages(
    plan: &Plan,
    output: &Output,
    opened: &[Opened],
    report: &mut Report,
    created: &Mutex<Vec<PathBuf>>,
    k: u8,
    (samples, format, (factor, feature)): (Samples, Format, (u32, bool)),
) -> Result<(), CliError> {
    let mut resources = resources(plan);
    resources.cancel = report.cancel.clone();
    // The 1-bit devices (brief S1-78 P5b): the screen is built once per run.
    let mode = screened(plan.device.name);
    let screen = match mode {
        Some(true) => Some(
            Screen::new(f64::from(plan.dpi), f64::from(plan.dpi), ScreenInk::Gray).map_err(
                |e| CliError::new("switch.value", format!("-r{}: screen: {e}", plan.dpi)),
            )?,
        ),
        _ => None,
    };
    let halftone = match (&screen, mode) {
        (Some(screen), _) => Some(Halftone::Screen(screen)),
        (None, Some(false)) => Some(Halftone::Diffuse { n: factor, feature }),
        _ => None,
    };
    let compression1 = onebit_compression(plan, OneBitCompression::None);
    let device_path = on_device(plan);
    let mut file = FileParams {
        dpi: plan.dpi,
        resolution: [f64::from(plan.dpi) / f64::from(factor); 2],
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
        // Repair codes — only by the end line (S1-61 P4), as for a raster.
        for w in doc.warnings().iter().filter(|w| !repair_code(w.code)) {
            report
                .warnings
                .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
        }
        let mut render = ifpdf_render::Options::new(plan.dpi);
        // The canvas and `PageOffset` (brief S1-177 P2, decisions 5–6).
        render.media = plan.media;
        render.translate = plan.translate;
        render.annotations = !source.keys.hide_annots;
        render.draft = plan.draft;
        // S1-123 D4, I2: `-dNOCACHE` (any value) on the device path and the print proof alike,
        // only without anti-aliasing: gs text with it does not change there.
        render.keys.no_glyph_cache = k == 1 && last(&plan.switches, "NOCACHE").is_some();
        if device_path {
            // Standard mode: `gs_mode` and `color_gs` stay off (brief S1-71 P2b, item 3).
            render.process = match samples {
                Samples::Gray => ifpdf_render::Process::Gray,
                Samples::Rgb | Samples::Rgba => ifpdf_render::Process::Rgb,
            };
            render.bpc = bpc(plan);
            // S1-166 P1 D1: the composite contone samples (rules A, B) on every device of this
            // path but the default screen, whose `screen_page` renders the 16-bit screen input.
            render.contone_samples = screened(plan.device.name) != Some(true);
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
        render.limits.memory = resources.memory;
        render.threads = resources.threads;
        render.cancel = resources.cancel.clone();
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
            // The box on every page (brief P7, item 1); the selected one with a check of side 0
            // on the same render parameters.
            let chosen = boxes::choose(&source.keys.boxes, |kind| boxes::drawn(&page, kind));
            options.render.page_box = chosen.kind;
            if let Some(name) = chosen.name {
                let label = format!("{}: page {number}", o.label);
                boxes::side(&page, &options.render, name, &label)?;
            }
            // The render itself puts the page warnings into `Preview::warnings` — a loop of our own
            // over them would repeat them (diff review P5a, item 1); the document's do not, they
            // are above.
            // S1-136 P1 D2: the default screen on the device path takes the 16-bit screen input.
            if let (true, Some(screen)) = (device_path, &screen) {
                let page = ifpdf_preview::screen_page(doc, &page, &options)
                    .map_err(|e| api(&e, &o.label, number))?;
                let bytes = page
                    .halftone(screen)
                    .and_then(|one| onebit_bytes(&one, format, &file, compression1))
                    .map_err(|e| {
                        CliError::new(
                            "internal.encode",
                            format!("{}: page {number}: {}", o.label, e.0),
                        )
                    })?;
                for w in page.warnings.iter().filter(|w| !repair_code(w.code)) {
                    report.warnings.push(format!(
                        "Warning: {}: {}: page {number}: {}",
                        w.code, o.label, w.text
                    ));
                }
                emit(output, n, &bytes, &mut stream, created)?;
                continue;
            }
            // `png16m`, `pngalpha`, `png16malpha`, `pnggray`: the rows into the PNG writer
            // (brief S1-181 P2, D6), the same bytes as `page_file`.
            if format == Format::Png && halftone.is_none() && factor < 2 {
                let mut png = PngFile {
                    png: PngRows::new(file.dpi, Some(file_profile(samples, &file))),
                    error: None,
                };
                let rows = if device_path {
                    ifpdf_preview::device_rows_max_k(doc, &page, &options, k, &mut png)
                } else {
                    ifpdf_preview::proof_rows_max_k(doc, &page, &options, k, samples, &mut png)
                };
                let encode = |e: EncodeError| {
                    CliError::new(
                        "internal.encode",
                        format!("{}: page {number}: {}", o.label, e.0),
                    )
                };
                if let Some(error) = png.error.take() {
                    return Err(encode(error));
                }
                let rows = rows.map_err(|e| api(&e, &o.label, number))?;
                let bytes = png.png.finish().map_err(encode)?;
                for w in rows.warnings.iter().filter(|w| !repair_code(w.code)) {
                    report.warnings.push(format!(
                        "Warning: {}: {}: page {number}: {}",
                        w.code, o.label, w.text
                    ));
                }
                emit(output, n, &bytes, &mut stream, created)?;
                continue;
            }
            let (image, warnings) = if device_path {
                let page = ifpdf_preview::device_max_k(doc, &page, &options, k)
                    .map_err(|e| api(&e, &o.label, number))?;
                (page.image, page.warnings)
            } else {
                // The image without a whole composite (brief S1-181 P1, step 4): the same pixels as
                // `preview_max_k` and `pixels`.
                let proof = ifpdf_preview::proof_image_max_k(doc, &page, &options, k, samples)
                    .map_err(|e| api(&e, &o.label, number))?;
                (proof.image, proof.warnings)
            };
            let bytes = match halftone {
                Some(halftone) => {
                    // The empty output is checked as on `tiffscaled8`; the diffusion sums the
                    // blocks of the full-size image itself.
                    if factor > 1 && (image.width / factor == 0 || image.height / factor == 0) {
                        scaled(image.clone(), factor, &o.label, number)?;
                    }
                    onebit_file(&image, halftone, format, &file, compression1)
                }
                None => {
                    let image = scaled(image, factor, &o.label, number)?;
                    page_file(&image, format, &file)
                }
            }
            .map_err(|e| {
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
    // Without `%d` — files in a row into one file or into stdout (R7), as in gs; a TIFF without
    // `%d` has one page (checked before the render).
    if n > 0 {
        match output {
            Output::Stdout => report.data = stream,
            Output::File(t) if t.number.is_none() => put(&t.name(1), &stream, created)?,
            Output::File(_) => {}
        }
    }
    Ok(())
}
