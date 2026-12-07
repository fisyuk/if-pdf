//! Файл превью страницы (бриф S1-21, Р7; API — бриф S1-46, Р3): превью на своём рендере —
//! пластины, композит, sRGB и простое сглаживание ([`crate::preview`]), файл PNG или JPEG.
//!
//! Ход [`preview_file`]:
//! 1. Вход больше 64 МиБ — `preview.limit`; опции — `preview.ticket`, `preview.scale`.
//! 2. `ifpdf_model::Document::open`: шифрованный файл (и с пустым паролем) —
//!    `preview.encrypted`, прочие отказы открытия — `preview.open`; нет страницы —
//!    `preview.page`.
//! 3. Размер выхода при dpi до рендера: пустой — `preview.scale`, больше 2²⁷ пикселей или
//!    сторона JPEG больше 65 500 — `preview.limit`.
//! 4. Превью при пределе памяти ресурсов (бриф S1-36, Р3: умолчание библиотеки — 4 ГиБ);
//!    k — из опций (сглаживание — 4), не по памяти (бриф S1-21, Р6, Р11); отказ рендера —
//!    как есть: `render.not_ready` со списком, `render.limit`, `pdf.*`.
//! 5. Файл, предупреждения (без повторов, не больше 100; пропущенное «черновиком» —
//!    `render.draft` рендера), данные. Предупреждения документа и страницы — и при отказе
//!    шагов 3–4.
//!
//! Превью — цветопроба печати на встроенном наборе профилей (ISO Coated v2 → sRGB,
//! `crates/ifpdf-color/profiles/`), не экранный вид (бриф S1-21, Р5 п. 8).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;

use ifpdf_host::Resources;
use ifpdf_model::{BoxKind, Bytes, Document, ErrorKind, Page, Warning};
use ifpdf_render::{Missing, Options, geometry};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{Preview, PreviewOptions, preview};

/// The largest input, in bytes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
/// The largest output, in pixels: 2²⁷ ≈ 134 Mpx, checked before the render (A2 at 600 dpi is 139.2
/// Mpx: `preview.limit`). Below it the page is limited by the resource memory limit
/// (`crate::preview`; brief S1-36, R3): at k the render planes take (4 + n)·k²·W·H, plus the
/// composite and RGB: 7·W·H on a white background, 12·W·H on a transparent one; n is the
/// spot-ink planes (with the shared buffer `/All`).
pub const MAX_OUTPUT_PIXELS: u64 = 1 << 27;
/// No more warnings than this are kept in the result, then one `preview.messages`.
pub const MESSAGES_MAX: usize = 100;

/// The format of the preview file.
#[derive(Clone, Copy, Debug, Default, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Png,
    Jpeg,
}

/// The report data.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// The page number from 1.
    pub page: u32,
    /// The preview size, in pixels.
    pub width: u32,
    pub height: u32,
    /// The actual scale: dpi / 72.
    pub scale: f64,
    /// The actual resolution.
    pub dpi: u32,
    /// Smoothing was requested.
    pub antialias: bool,
    /// The actual smoothing factor: 4, 2 or 1.
    pub k: u8,
    pub format: Format,
}

/// The options of the preview file (brief S1-46, R3). The defaults are a project decision (brief
/// S1-21, R7): page 1, 72 dpi (one pixel per default user space unit, 1/72 inch: ISO 32000-1,
/// 7.7.3.3, Table 30), CropBox, printable annotations, smoothing, PNG on a white background, JPEG
/// 90, no 'draft'.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileOptions {
    /// The page number from 1.
    pub page: u32,
    /// The resolution on both axes, 1…65 535.
    pub dpi: u32,
    /// The page box.
    pub page_box: BoxKind,
    /// Printable annotations are drawn.
    pub annotations: bool,
    /// A transparent background: alpha by the share of painted subpixels, PNG only.
    pub transparent: bool,
    /// Smoothing: a render at k × dpi (k = 4, with a shortage of memory 2 or 1) and averaging of k
    /// × k blocks.
    pub antialias: bool,
    pub format: Format,
    /// The JPEG quality 1…100; PNG does not read it.
    pub quality: u8,
    /// 'Draft': what is not ready is skipped with a warning instead of a refusal.
    pub draft: bool,
}

impl Default for FileOptions {
    fn default() -> Self {
        FileOptions {
            page: 1,
            dpi: 72,
            page_box: BoxKind::Crop,
            annotations: true,
            transparent: false,
            antialias: true,
            format: Format::Png,
            quality: 90,
            draft: false,
        }
    }
}

/// An API error (brief S1-46, R3): a code and a text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
}

impl Error {
    pub fn new(code: impl Into<Cow<'static, str>>, text: impl Into<String>) -> Self {
        Error {
            code: code.into(),
            text: text.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for Error {}

fn options_error(text: impl Into<String>) -> Error {
    Error::new("preview.ticket", text)
}

fn scale_error(text: impl Into<String>) -> Error {
    Error::new("preview.scale", text)
}

impl FileOptions {
    /// A check without a document: the resolution, a transparent background with JPEG, the JPEG
    /// quality.
    pub fn check(&self) -> Result<(), Error> {
        if !(1..=65_535).contains(&self.dpi) {
            return Err(scale_error(format!("dpi {} is outside 1…65 535", self.dpi)));
        }
        if self.format == Format::Jpeg && self.transparent {
            return Err(options_error(
                "JPEG without alpha: a transparent background is PNG only",
            ));
        }
        if self.format == Format::Jpeg && !(1..=100).contains(&self.quality) {
            return Err(options_error(format!(
                "jpeg_quality {} is outside 1…100",
                self.quality
            )));
        }
        Ok(())
    }

    /// The preview parameters; memory and threads are resources (brief S1-36, R3).
    fn preview(&self, resources: Resources) -> PreviewOptions {
        let mut render = Options::new(self.dpi);
        render.page_box = self.page_box;
        render.annotations = self.annotations;
        render.draft = self.draft;
        render.limits.memory = resources.memory;
        render.threads = resources.threads;
        PreviewOptions {
            render,
            antialias: self.antialias,
            transparent: self.transparent,
        }
    }
}

/// The preview file and the data.
#[derive(Clone, Debug)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub data: Data,
}

/// The outcome of the call: the file or an error; the warnings (code, text) in order, also on a
/// refusal at steps 3–4.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub result: Result<Encoded, Error>,
    pub warnings: Vec<(&'static str, String)>,
}

/// The input is not larger than [`MAX_INPUT_BYTES`], otherwise `preview.limit`.
pub fn check_input(input: &[u8]) -> Result<(), Error> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(Error::new("preview.limit", "input PDF exceeds 64 MiB"));
    }
    Ok(())
}

/// The preview of page `options.page` of the file `input`: a PNG or JPEG file.
pub fn preview_file(input: &[u8], options: &FileOptions, resources: Resources) -> Outcome {
    let mut notes = Notes::default();
    let result = encode(input, options, resources, &mut notes);
    Outcome {
        result,
        warnings: notes.flush(),
    }
}

fn encode(
    input: &[u8],
    s: &FileOptions,
    resources: Resources,
    notes: &mut Notes,
) -> Result<Encoded, Error> {
    check_input(input)?;
    s.check()?;
    let doc = Document::open(Bytes::from(input.to_vec()), &ifpdf_model::Limits::default())
        .map_err(|error| match error.kind {
            ErrorKind::Encrypted => Error::new(
                "preview.encrypted",
                format!("encrypted PDF cannot be opened: {}", error.message),
            ),
            _ => Error::new(
                "preview.open",
                format!(
                    "could not open the PDF: {}: {}",
                    error.kind.code(),
                    error.message
                ),
            ),
        })?;
    let number = s.page;
    let page = match doc.page(number as usize) {
        Some(Ok(page)) => page,
        Some(Err(error)) => {
            return Err(Error::new(
                error.kind.code(),
                format!("page {number}: {}", error.message),
            ));
        }
        None => {
            return Err(Error::new("preview.page", format!("no page {number}")));
        }
    };
    for warning in doc.warnings() {
        notes.add(None, warning);
    }
    for warning in page.warnings() {
        notes.add(Some(number), warning);
    }
    // Предупреждения документа и страницы — в итоге и при отказе (ревью диффа части 4
    // брифа S1-21, Ж5).
    let (result, bytes) = draw(&doc, &page, s, resources, notes)?;
    Ok(Encoded {
        bytes,
        data: Data {
            page: number,
            width: result.width,
            height: result.height,
            scale: f64::from(s.dpi) / 72.0,
            dpi: s.dpi,
            antialias: s.antialias,
            k: result.k,
            format: s.format,
        },
    })
}

/// Превью страницы и файл; предупреждения рендера — в `notes`.
fn draw(
    doc: &Document,
    page: &Page<'_>,
    s: &FileOptions,
    resources: Resources,
    notes: &mut Notes,
) -> Result<(Preview, Vec<u8>), Error> {
    let options = s.preview(resources);
    // Размер выхода при dpi — до рендера. Отказ геометрии — у `preview`: после переписи,
    // как у рендера (неготовое — списком).
    if let Ok(size) = geometry(page, &options.render).map(|read| read.value) {
        check_size(s.format, s.dpi, size.width, size.height)?;
    }
    let result = preview(doc, page, &options).map_err(|e| render_error(s.page, &e))?;
    let file = match s.format {
        Format::Png => result.png(s.dpi),
        Format::Jpeg => result.jpeg(s.dpi, s.quality),
    }
    .map_err(|e| Error::new("preview.encode", e.0))?;
    // Пропущенное «черновиком» рендер уже назвал предупреждением `render.draft`.
    for warning in &result.warnings {
        notes.add(Some(s.page), warning);
    }
    Ok((result, file))
}

/// Размер выхода при dpi: пустой — `preview.scale`; больше [`MAX_OUTPUT_PIXELS`] или сторона
/// JPEG больше [`ifpdf_plates::JPEG_MAX_SIDE`] — `preview.limit`.
pub(crate) fn check_size(format: Format, dpi: u32, width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(scale_error(format!(
            "preview {width} × {height} pixels at {dpi} dpi: less than a pixel on a side"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_OUTPUT_PIXELS {
        return Err(Error::new(
            "preview.limit",
            format!(
                "preview {width} × {height} = {pixels} pixels exceeds the limit of {MAX_OUTPUT_PIXELS} (2²⁷); reduce dpi"
            ),
        ));
    }
    let side = width.max(height);
    if format == Format::Jpeg && side > ifpdf_plates::JPEG_MAX_SIDE {
        return Err(Error::new(
            "preview.limit",
            format!(
                "JPEG side {side} pixels exceeds {}",
                ifpdf_plates::JPEG_MAX_SIDE
            ),
        ));
    }
    Ok(())
}

/// Неготовое задачами, с видами после прохода: `R8+: text_x; Илья: gs_repair (вид)`.
fn missing_list(missing: &Missing) -> String {
    let names: Vec<&str> = missing.features.iter().map(|f| f.name()).collect();
    if missing.kinds.is_empty() {
        format!("{}: {}", missing.task, names.join(", "))
    } else {
        format!(
            "{}: {} ({})",
            missing.task,
            names.join(", "),
            missing.kinds.join("; ")
        )
    }
}

/// Отказ рендера — код как есть (`render.not_ready`, `render.limit`, `pdf.*`).
fn render_error(number: u32, error: &ifpdf_render::Error) -> Error {
    match error {
        ifpdf_render::Error::NotReady(missing) => Error::new(
            "render.not_ready",
            format!(
                "page {number}: {}",
                missing
                    .iter()
                    .map(missing_list)
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        ),
        ifpdf_render::Error::Limit { what, need, limit } => Error::new(
            "render.limit",
            format!("page {number}: {what}: need {need}, limit {limit}"),
        ),
        ifpdf_render::Error::Pdf(error) => Error::new(
            error.kind.code(),
            format!("page {number}: {}", error.message),
        ),
        other => Error::new(other.code(), format!("page {number}: {other}")),
    }
}

/// Предупреждения итога: «стр. N: …», без повторов (код и текст), не больше
/// [`MESSAGES_MAX`], затем одно `preview.messages`.
#[derive(Default)]
struct Notes {
    kept: Vec<(&'static str, String)>,
    more: usize,
    seen: BTreeSet<(&'static str, String)>,
}

impl Notes {
    fn add(&mut self, number: Option<u32>, warning: &Warning) {
        let text = match number {
            Some(number) => format!("page {number}: {}", warning.text),
            None => warning.text.clone(),
        };
        if !self.seen.insert((warning.code, text.clone())) {
            return;
        }
        if self.kept.len() < MESSAGES_MAX {
            self.kept.push((warning.code, text));
        } else {
            self.more += 1;
        }
    }

    fn flush(self) -> Vec<(&'static str, String)> {
        let mut kept = self.kept;
        if self.more > 0 {
            kept.push((
                "preview.messages",
                format!("{} more warnings are not shown", self.more),
            ));
        }
        kept
    }
}
