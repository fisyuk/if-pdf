//! API `separate` (brief S1-16; without an operation contract: brief S1-46, R3): the plates of the
//! pages of a PDF by ink into a folder of TIFF, PNG or JPEG files (8 bits; 16 bits for TIFF and
//! PNG) and an 8-bit CMYK TIFF composite by the `tiffsep` rule. There is no render of its own here:
//! `ifpdf-render` gives the plates, `ifpdf-plates` the files.
//!
//! The course (R11, R12):
//! 1. The geometry of all requested pages and a preliminary check of `samples` with n = 0, before
//!    the interpreter: repeats of a page in `/Kids` do not reach it.
//! 2. A census of all pages without a raster (`Interpreter::inks`, what is not ready is
//!    `ifpdf_render::missing`) with the same annotations, limits and device matrix that `render`
//!    builds. The interpreter work per call is the sum over pages with the limit [`Limits::work`]:
//!    the census, then the render estimate (two passes per page and per memory pass, brief S1-36,
//!    R3) before the raster, then the render fact page by page (the sum over passes).
//! 3. Without 'draft', anything not ready on at least one page is `render.not_ready` as a list by
//!    page, and no raster is allocated.
//! 4. The exact check of `samples` against the spot inks of the census and the worst-case sizes
//!    (the JPEG side) happen before the first raster. A TIFF over 2³² − 1 bytes by the worst-case
//!    estimate is BigTIFF (brief S1-36, R5).
//! 5. Page by page: the render, then the plate and composite files of the page as a stream
//!    (`ifpdf_plates::PageWriter`, brief S1-36, R5): the TIFF bands of all files are compressed on
//!    the `threads` resource threads, the files are written through the sink
//!    `ifpdf_host::OutputSink` and committed as a batch (`ifpdf_host::commit_all`). The cap is 'limit
//!    − sum' by the actual write.
//!
//! A refusal of the whole call: 'a wrong plate is worse than none'. The same input and options give
//! the same bytes of files and result (R13): no time; the bytes do not depend on the number of
//! threads or the memory limit; the order is by the pages of the ticket.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_host::{MemorySink, Resources};
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_separate::{Options, Separate};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let options = Options {
//!     dpi: 150,
//!     ..Options::default()
//! };
//! let sink = MemorySink::new();
//! let done = Separate::default().run(&doc, &options, &sink, Resources::default())?;
//! for page in &done.data.pages {
//!     for plate in &page.plates {
//!         let file = sink.take(&plate.file).ok_or("plate not written")?;
//!         std::fs::write(&plate.file, file)?;
//!     }
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

mod downscale;
mod link;
pub mod names;
mod options;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;

use ifpdf_content::Interpreter;
use ifpdf_host::{CommitError, HostFile, OutputSink, Resources, SinkKind, check_output_name};
use ifpdf_model::{Document, Page, Warning};
use ifpdf_plates::{
    Equivalent, FileContent, FileFormat, FileSpec, Ink, JPEG_MAX_SIDE, PageWriter, PlateSpec,
    PsdChannels, PsdSpot, TiffCompression, jpeg_cmyk_worst, psd_check, psd_size, worst_size,
};
use ifpdf_render::{Geometry, Missing, Options as RenderOptions, Plane, Plates, Samples};
use schemars::JsonSchema;
use serde::Serialize;

pub use downscale::DOWNSCALE_MAX;
pub use ifpdf_render::{KeepBlack, KeepCmyk, KeepGray, KeepRgb};
pub use options::{
    Bits, CompositeFormat, Compression, Format, Media, Options, PREFIX_MAX_BYTES, check_pages,
    check_prefix,
};

/// The file names of a page (brief S1-47, P3, R4): by default [`Prefix`] (`names.rs`); the caller
/// may give its own rule (gs mode: `tiffsep` names). The name is checked by [`FileNames::check`]
/// before the sink.
pub trait FileNames: Sync {
    /// The plate of page `page` (the number in the document): the kind, the spot ink number `spot`
    /// from 1 (0 for a process ink), the bytes of the ink name, the extension without a dot.
    fn plate(&self, page: u32, kind: PlateKind, spot: usize, ink: &[u8], ext: &str) -> String;
    /// The composite of page `page`; the extension without a dot.
    fn composite(&self, page: u32, ext: &str) -> String;
    /// A file name check before the sink (`output.name`); by default `ifpdf_host::check_output_name`
    /// (brief S1-47, P6b, item 1 (v)).
    fn check(&self, name: &str) -> Result<(), Error> {
        Ok(check_output_name(name)?)
    }
}

/// Names by prefix (`names.rs`): `<P><N>c<ink>`, `<P><N>s<k>(…)`, `<P><N>.tif`.
pub struct Prefix<'a>(pub &'a str);

impl FileNames for Prefix<'_> {
    fn plate(&self, page: u32, kind: PlateKind, spot: usize, ink: &[u8], ext: &str) -> String {
        let record = names::ink(ink);
        match kind {
            PlateKind::Process => names::process(self.0, page, &record, ext),
            PlateKind::Spot => names::spot(self.0, page, spot, &record, ext),
        }
    }

    fn composite(&self, page: u32, ext: &str) -> String {
        if ext == "tif" {
            names::composite(self.0, page)
        } else {
            format!("{}{page}.{ext}", self.0)
        }
    }
}

/// An API error (brief S1-46, R3): a code and a text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
    /// A failure to write a sink file (`output.write`; brief S1-46, the coordinator's decision on
    /// the stop of P0a, item 1): the text is '{name:?}: {reason}', the caller sets the folder
    /// address.
    pub sink_write: bool,
}

impl Error {
    pub fn new(code: impl Into<Cow<'static, str>>, text: impl Into<String>) -> Self {
        Error {
            code: code.into(),
            text: text.into(),
            sink_write: false,
        }
    }

    fn sink_write(name: &str, error: &std::io::Error) -> Self {
        Error {
            code: Cow::Borrowed("output.write"),
            text: format!("{name:?}: {error}"),
            sink_write: true,
        }
    }
}

impl From<ifpdf_host::Error> for Error {
    fn from(error: ifpdf_host::Error) -> Self {
        Error::new(error.code, error.text)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for Error {}

/// The call limits (R12); they are not part of the options.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// The sum of output bytes in a memory sink ([`SinkKind::Memory`]): 2 GiB.
    pub output_bytes: u64,
    /// The sum of output bytes on disk ([`SinkKind::Disk`]; brief S1-36, R4): min(this limit, free
    /// space on the folder's volume − 10 %); 1 TiB.
    pub disk_bytes: u64,
    /// Σ W·H·(4 + n + 4 if the composite is written)·(1 for 8 bits, 2 for 16) over the requested
    /// pages; n is the named spot inks of the page by the census: 2³⁵.
    pub samples: u64,
    /// The interpreter work per call, the sum over pages: 4 page limits `ifpdf_content::Limits` for
    /// each quantity (diff review of step 3, item 1).
    pub work: Work,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            output_bytes: 2 << 30,
            disk_bytes: 1 << 40,
            samples: 1 << 35,
            work: Work::default(),
        }
    }
}

/// The interpreter work per call (diff review of step 3, item 1): the sum of
/// [`ifpdf_content::Spent`] over the passes of all pages: the census of the operation and two
/// `render` passes per page (a census and a run; each is at most the larger of the two that
/// `render` returns in `Rendered::content`). It does not depend on the number of pages: repeats of
/// a page in `/Kids` with a shared heavy stream run into it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Work {
    /// Operators executed, counting form repeats: 2³⁰.
    pub operators: u64,
    /// Bytes through the lexer, with repeats: 2³⁶.
    pub bytes: u64,
    /// Bytes of decompressed streams (each stream once per page pass): 1 GiB.
    pub decoded: u64,
}

/// Во сколько пределов страницы — предел вызова по умолчанию.
const WORK_PAGES: u64 = 4;

impl Default for Work {
    fn default() -> Self {
        let page = ifpdf_content::Limits::default();
        Work {
            operators: page.operators.saturating_mul(WORK_PAGES),
            bytes: page.bytes.saturating_mul(WORK_PAGES),
            decoded: (page.decoded as u64).saturating_mul(WORK_PAGES),
        }
    }
}

impl Work {
    const ZERO: Work = Work {
        operators: 0,
        bytes: 0,
        decoded: 0,
    };

    fn of(spent: &ifpdf_content::Spent) -> Work {
        Work {
            operators: spent.operators,
            bytes: spent.bytes,
            decoded: spent.decoded as u64,
        }
    }

    fn plus(self, other: Work) -> Work {
        Work {
            operators: self.operators.saturating_add(other.operators),
            bytes: self.bytes.saturating_add(other.bytes),
            decoded: self.decoded.saturating_add(other.decoded),
        }
    }

    fn times(self, k: u64) -> Work {
        Work {
            operators: self.operators.saturating_mul(k),
            bytes: self.bytes.saturating_mul(k),
            decoded: self.decoded.saturating_mul(k),
        }
    }

    /// Первая величина сверх предела: имя, сумма, предел.
    fn over(&self, limit: &Work) -> Option<(&'static str, u64, u64)> {
        [
            ("operators", self.operators, limit.operators),
            ("lexer bytes", self.bytes, limit.bytes),
            ("decompression bytes", self.decoded, limit.decoded),
        ]
        .into_iter()
        .find(|(_, need, limit)| need > limit)
    }
}

/// Separation: the limits and the render passes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Separate {
    pub limits: Limits,
    /// Rows per render pass (brief S1-36, R3): 0 means by the resource memory plan; otherwise
    /// passes of that many rows. For tests and measurements: the file bytes do not depend on it.
    pub pass_rows: u32,
}

/// The report data (R15).
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Data {
    pub pages: Vec<PageData>,
}

/// A report page.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageData {
    /// The page number in the document from 1.
    pub page: u32,
    pub width: u32,
    pub height: u32,
    /// The plates in file order: C, M, Y, K, then the spot inks.
    pub plates: Vec<PlateData>,
    /// The composite file; `null` means there is no composite.
    pub composite: Option<String>,
    /// What 'draft' skipped, by task.
    pub skipped: Vec<Skipped>,
}

/// A report plate.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlateData {
    /// The full spelling of the ink name by R5, without truncation.
    pub ink: String,
    pub kind: PlateKind,
    /// The file name in the folder.
    pub file: String,
}

/// The plate kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PlateKind {
    Process,
    Spot,
}

/// What one task skipped.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Skipped {
    /// The task label: 'R8 (S1-18)' and the like.
    pub task: String,
    /// The census features.
    pub features: Vec<String>,
}

/// Процессные краски в порядке пластин (Р4).
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// No more warnings than this are kept in the result, then one `separate.messages` (R15).
pub const MESSAGES_MAX: usize = 100;

/// No more pages than this are listed as not ready, then 'and N more' (R11).
pub const NOT_READY_PAGES_MAX: usize = 100;

/// The outcome of the call: the data and the warnings in order.
#[derive(Clone, Debug)]
pub struct Separated {
    pub data: Data,
    /// (code, text), no more than [`MESSAGES_MAX`], then one `separate.messages`.
    pub warnings: Vec<(&'static str, String)>,
}

impl Separate {
    /// The plates of the pages of `doc` by `options` into the sink `sink`: the files in page order
    /// (plates, then the composite), each page committed as a batch on `resources.threads` threads.
    /// The limit on output bytes is by the sink kind.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_host::{MemorySink, Resources};
    /// use ifpdf_model::{Bytes, Document, Limits};
    /// use ifpdf_separate::{Options, Separate};
    ///
    /// let bytes = std::fs::read("input.pdf")?;
    /// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    /// let sink = MemorySink::new();
    /// let done = Separate::default().run(&doc, &Options::default(), &sink, Resources::default())?;
    /// for (code, text) in &done.warnings {
    ///     eprintln!("Warning: {code}: {text}");
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn run(
        &self,
        doc: &Document,
        options: &Options,
        sink: &dyn OutputSink,
        resources: Resources,
    ) -> Result<Separated, Error> {
        self.run_named(doc, options, &Prefix(&options.prefix), sink, resources)
    }

    /// As [`Separate::run`], with the file names by the rule `names` (brief S1-47, P3).
    pub fn run_named(
        &self,
        doc: &Document,
        options: &Options,
        names: &dyn FileNames,
        sink: &dyn OutputSink,
        resources: Resources,
    ) -> Result<Separated, Error> {
        options.check()?;
        let mut notes = Notes::default();
        for warning in doc.warnings() {
            notes.add(None, warning);
        }
        // Предел байтов выходов: на диске — min(предел, свободно − 10 %), в памяти — свой.
        let output_limit = match sink.kind() {
            SinkKind::Disk => match sink.free_space() {
                Some(free) => self.limits.disk_bytes.min(free - free / 10),
                None => self.limits.disk_bytes,
            },
            SinkKind::Memory => self.limits.output_bytes,
        };
        let data = Job {
            limits: self.limits,
            output_limit,
            threads: resources.threads,
            memory: resources.memory,
            pass_rows: self.pass_rows,
            settings: options,
            names,
            doc,
            sink,
        }
        .run(&mut notes)?;
        Ok(Separated {
            data,
            warnings: notes.flush(),
        })
    }
}

/// Перепись страницы.
struct Census {
    missing: Vec<Missing>,
    /// Именованные плашки по переписи.
    spots: u64,
    /// Имена плашек по переписи, кроме `unavailable`: пластины страницы (PSD, композит 16 бит).
    plates: Vec<Vec<u8>>,
    /// Работа интерпретатора переписи страницы.
    work: Work,
    /// Проходов рендера по плану памяти (бриф S1-36, Р3): фаза А — на каждом.
    passes: u32,
}

struct Job<'a> {
    limits: Limits,
    /// Действующий предел байтов выходов (в памяти или на диске).
    output_limit: u64,
    /// Ресурсы хоста: потоки записи и предел памяти рендера (бриф S1-36, Р3).
    threads: usize,
    memory: u64,
    /// Строк в проходе рендера; 0 — по плану ([`Separate::pass_rows`]).
    pass_rows: u32,
    settings: &'a Options,
    names: &'a dyn FileNames,
    doc: &'a Document,
    sink: &'a dyn OutputSink,
}

impl Job<'_> {
    fn options(&self) -> RenderOptions {
        let s = self.settings;
        // Пределы — от ⌈max(rx, ry)⌉ (бриф S1-78 П2а, п. 1); при `dpi` — те же, что прежде.
        let [rx, ry] = s.axes();
        let mut options = RenderOptions::new(rx.max(ry).ceil() as u32);
        options.resolution = s.resolution;
        options.media = s.media;
        options.threads = self.threads;
        options.limits.memory = self.memory;
        options.pass_rows = self.pass_rows;
        options.page_box = s.page_box;
        options.bits = match s.bits {
            Bits::Eight => ifpdf_render::Bits::Eight,
            Bits::Sixteen => ifpdf_render::Bits::Sixteen,
        };
        options.annotations = s.annotations;
        options.draft = s.draft;
        options.bpc = s.bpc;
        options.keep_black = s.keep_black;
        options.unavailable = s.unavailable.clone();
        options.profiles = s.profiles.clone();
        options.keys = s.keys.clone();
        options
    }

    fn bytes_per_sample(&self) -> u128 {
        match self.settings.bits {
            Bits::Eight => 1,
            Bits::Sixteen => 2,
        }
    }

    /// Output size of a render raster (brief S1-78 П2б, decision 2): ⌊W/N⌋ × ⌊H/N⌋ at the
    /// downscale factor N; W × H at N = 1. Output checks and files use it, render checks
    /// use W × H.
    fn out_size(&self, g: &Geometry) -> (u32, u32) {
        let n = self.settings.downscale;
        (downscale::side(g.width, n), downscale::side(g.height, n))
    }

    /// Отсчётов страницы: W·H·(4 + n + 4, если пишется композит)·(1 или 2) (Р12).
    fn samples(&self, geometry: &Geometry, spots: u64) -> u128 {
        let composite = if self.settings.composite { 4 } else { 0 };
        u128::from(geometry.width)
            * u128::from(geometry.height)
            * (4 + u128::from(spots) + composite)
            * self.bytes_per_sample()
    }

    fn samples_limit(&self, need: u128, when: &str) -> Error {
        Error::new(
            "separate.limit",
            format!(
                "{when}: plate samples {need} exceed the operation limit {}; split the work into parts with the pages field",
                self.limits.samples
            ),
        )
    }

    /// Сумма работы интерпретатора сверх [`Limits::work`] — `separate.limit`.
    fn check_work(&self, work: &Work, at: &str) -> Result<(), Error> {
        match work.over(&self.limits.work) {
            None => Ok(()),
            Some((what, need, limit)) => Err(Error::new(
                "separate.limit",
                format!(
                    "{at}: interpreter work per call: {what} {need} exceeds the operation limit {limit}; split the work into parts with the pages field"
                ),
            )),
        }
    }

    fn page<'d>(&'d self, number: u32) -> Result<Page<'d>, Error> {
        let index = usize::try_from(number).unwrap_or(usize::MAX);
        match self.doc.page(index) {
            Some(Ok(page)) => Ok(page),
            Some(Err(error)) => Err(pdf_error(Some(number), &error)),
            None => Err(Error::new("separate.page", format!("no page {number}"))),
        }
    }

    fn run(&self, notes: &mut Notes) -> Result<Data, Error> {
        let s = self.settings;
        let count = self.doc.page_count();
        let pages: Vec<u32> = match &s.pages {
            Some(pages) => {
                check_pages(pages, Some(count))?;
                pages.clone()
            }
            None => {
                if count == 0 {
                    return Err(Error::new("separate.page", "the document has no pages"));
                }
                (1..=count)
                    .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
                    .collect()
            }
        };
        let options = self.options();

        // 1. Геометрия и предварительная проверка `samples` (n = 0) — до интерпретатора.
        let mut geometries = Vec::with_capacity(pages.len());
        let mut need: u128 = 0;
        for &number in &pages {
            let page = self.page(number)?;
            let geometry = ifpdf_render::geometry(&page, &options).map(|read| read.value);
            if let Ok(geometry) = &geometry {
                need += self.samples(geometry, 0);
            }
            geometries.push(geometry);
        }
        if need > u128::from(self.limits.samples) {
            return Err(self.samples_limit(need, "before the census"));
        }

        // 2. Перепись всех страниц без растра; работа интерпретатора — суммой.
        let mut work = Work::ZERO;
        let mut census = Vec::with_capacity(pages.len());
        for (&number, geometry) in pages.iter().zip(&geometries) {
            let page = self.page(number)?;
            let device = match geometry {
                Ok(geometry) => geometry.device,
                Err(_) => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            };
            let mut interpreter = Interpreter::new(
                self.doc,
                ifpdf_content::Options {
                    limits: options.content,
                    annotations: options.annotations,
                    device,
                },
            )
            .map_err(|error| pdf_error(Some(number), &error))?
            .value;
            // The census of the render (brief S1-78-P3, п. 9): `opaque` and
            // `overprint_off` act, nothing is dropped.
            interpreter.set_force(options.keys.force);
            let outcome = interpreter
                .inks(&page)
                .map_err(|error| pdf_error(Some(number), &error))?;
            work = work.plus(Work::of(&outcome.spent));
            self.check_work(&work, &format!("page {number}, census"))?;
            // Отказ плана — у рендера, в его порядке; для оценки — один проход.
            let passes = ifpdf_render::passes(self.doc, &page, &options, &outcome).unwrap_or(1);
            census.push(Census {
                missing: ifpdf_render::missing(&outcome.features),
                spots: outcome.inks.spots.len() as u64,
                plates: outcome
                    .inks
                    .spots
                    .iter()
                    .map(|n| n.as_bytes().to_vec())
                    .filter(|n| !s.unavailable.contains(n))
                    .collect(),
                work: Work::of(&outcome.spent),
                passes,
            });
        }

        // 3. Неготовое без «черновика» — отказ до растра.
        if !s.draft {
            let mut not_ready: Vec<(u32, &[Missing])> = pages
                .iter()
                .zip(&census)
                .filter(|(_, c)| !c.missing.is_empty())
                .map(|(&number, c)| (number, c.missing.as_slice()))
                .collect();
            if !not_ready.is_empty() {
                not_ready.sort_by_key(|(number, _)| *number);
                return Err(Error::new("render.not_ready", not_ready_list(&not_ready)));
            }
        }

        // 4. Геометрия с отказом (после переписи, как у `render`), точная проверка
        //    `samples`, худшие размеры — до первого растра.
        let mut sizes = Vec::with_capacity(pages.len());
        let mut need: u128 = 0;
        for ((&number, geometry), c) in pages.iter().zip(&geometries).zip(&census) {
            let geometry = match geometry {
                Ok(geometry) => *geometry,
                Err(error) => return Err(render_error(number, error)),
            };
            need += self.samples(&geometry, c.spots);
            self.check_sizes(number, &geometry, &c.plates)?;
            sizes.push(geometry);
        }
        if need > u128::from(self.limits.samples) {
            return Err(self.samples_limit(need, "after the census"));
        }
        // Рендер страницы — два прохода интерпретатора, каждый — как перепись, на каждый
        // проход по плану памяти (бриф S1-36, Р3; решение координатора 2026-12-02).
        let predicted = census.iter().fold(work, |sum, c| {
            sum.plus(c.work.times(2u64.saturating_mul(u64::from(c.passes))))
        });
        let how = if census.iter().all(|c| c.passes <= 1) {
            "after the census, by the render estimate (two passes per page)"
        } else {
            "after the census, by the render estimate (two passes per page and a memory pass)"
        };
        self.check_work(&predicted, how)?;

        // 5. Страница за страницей.
        let device_link = s.device_link.as_deref().map(link::open).transpose()?;
        let mut used: u64 = 0;
        let mut data = Data { pages: Vec::new() };
        for ((&number, geometry), c) in pages.iter().zip(&sizes).zip(&census) {
            self.check_exact(number, geometry, c, used)?;
            let out = self.out_size(geometry);
            if s.format == Format::Jpeg {
                let one = worst_size(
                    ifpdf_plates::Format::Jpeg,
                    out.0,
                    out.1,
                    ifpdf_plates::Bits::Eight,
                    1,
                );
                let need = u128::from(one) * u128::from(4 + c.spots);
                if u128::from(used) + need > u128::from(self.output_limit) {
                    return Err(self.output_limit(
                        number,
                        u64::try_from(need).unwrap_or(u64::MAX),
                        used,
                        "by the worst JPEG estimate before rendering",
                    ));
                }
            }
            let page = self.page(number)?;
            for warning in page.warnings() {
                notes.add(Some(number), warning);
            }
            // Строки проходов (бриф S1-36, Р2, Р5): страница в пределе памяти — один проход,
            // пишется после рендера, как раньше; иначе строки пишутся по ходу (первый
            // проход ждёт второго: тогда видно, что проходов больше одного).
            let mut held: Option<Plates> = None;
            let mut open: Option<OpenPage> = None;
            let mut drafts: Vec<Warning> = Vec::new();
            let mut failed: Option<Error> = None;
            let size = (geometry.width, geometry.height);
            // Downscale (brief S1-78 П2б, decision 2): render rows pass through the reducer;
            // everything after the sink sees only output rows.
            let mut reducer = (s.downscale > 1).then(|| downscale::Reducer::new(s.downscale, size));
            let rendered = {
                let mut state = (&mut held, &mut open, &mut drafts);
                let mut sink = |y0: u32, mut rows: Plates| {
                    // Device link (brief S1-78-P3, п. 7): on render rows, before the reducer.
                    let linked = match &device_link {
                        None => Ok(()),
                        Some(link) => link::apply(link, &mut rows),
                    };
                    let next = linked.and_then(|()| match reducer.as_mut() {
                        None => Ok(Some((y0, rows))),
                        Some(reducer) => reducer.push(y0, &rows),
                    });
                    next.and_then(|next| match next {
                        Some((y0, rows)) => {
                            self.stream_rows(number, (out, size), used, &mut state, y0, rows)
                        }
                        None => Ok(()),
                    })
                    .map_err(|error| {
                        failed = Some(error);
                        ifpdf_render::Error::Pdf(ifpdf_model::Error::new(
                            ifpdf_model::ErrorKind::Unsupported,
                            "writing the page rows".to_string(),
                        ))
                    })
                };
                ifpdf_render::render_rows_measured(self.doc, &page, &options, &mut sink)
            };
            // Работа интерпретатора — сумма по проходам (решение координатора 2026-12-02).
            let (rendered, content) = (rendered.0, rendered.2);
            if let Some(error) = failed {
                return Err(error);
            }
            let rendered = rendered.map_err(|error| render_error(number, &error))?;
            drop(page);
            work = work.plus(Work::of(&content).times(2));
            self.check_work(&work, &format!("page {number}, render"))?;
            for warning in rendered.warnings.iter().chain(&rendered.repairs) {
                notes.add(Some(number), warning);
            }
            let skipped = rendered
                .skipped
                .iter()
                .map(|m| Skipped {
                    task: m.task.to_string(),
                    features: m.features.iter().map(|f| f.name().to_string()).collect(),
                })
                .collect();
            let mut page_data = match open {
                None => {
                    let plates = held.ok_or_else(|| {
                        Error::new("internal.encode", format!("page {number}: no rows"))
                    })?;
                    self.write_page(notes, number, plates, size, &mut used)?
                }
                Some(page) => {
                    for warning in &drafts {
                        notes.add(Some(number), warning);
                    }
                    self.close_page(page, number, &mut used)?
                }
            };
            page_data.skipped = skipped;
            notes.next_page();
            data.pages.push(page_data);
        }
        Ok(data)
    }

    /// Размеры PSD и композита JPEG до рендера страницы (бриф S1-78, П1, п. 2, 4): точный
    /// размер PSD и худший композита CMYK JPEG с профилем — против предела выходов операции.
    fn check_exact(&self, number: u32, g: &Geometry, c: &Census, used: u64) -> Result<(), Error> {
        let s = self.settings;
        let icc = s.icc.then(|| s.profiles.bytes().output.len());
        let (need, how) = if s.format == Format::Psd {
            let names: Vec<&[u8]> = c.plates.iter().map(Vec::as_slice).collect();
            let bits = match s.bits {
                Bits::Eight => ifpdf_plates::Bits::Eight,
                Bits::Sixteen => ifpdf_plates::Bits::Sixteen,
            };
            let (w, h) = self.out_size(g);
            let size = psd_size(w, h, bits, &names, icc);
            (size, "exact PSD size before rendering")
        } else if s.composite && s.composite_format == CompositeFormat::Jpeg {
            let (w, h) = self.out_size(g);
            let size = jpeg_cmyk_worst(w, h, icc);
            (
                size,
                "by the worst estimate of the JPEG composite before rendering",
            )
        } else {
            return Ok(());
        };
        if u128::from(used) + u128::from(need) > u128::from(self.output_limit) {
            return Err(self.output_limit(number, need, used, how));
        }
        Ok(())
    }

    /// Худшие размеры до рендера: сторона JPEG больше 65 500, пустой растр (Р7, Р9). TIFF
    /// больше 2³² − 1 байт — BigTIFF, не отказ (бриф S1-36, Р5). PSD — пределы описания
    /// формата; композит 16 бит — без пластин плашек (бриф S1-78, П1).
    fn check_sizes(&self, number: u32, g: &Geometry, plates: &[Vec<u8>]) -> Result<(), Error> {
        let s = self.settings;
        let size = |text: String| Error::new("separate.size", format!("page {number}: {text}"));
        if g.width == 0 || g.height == 0 {
            return Err(size(format!(
                "raster {} × {} is empty; exclude the page with the pages field",
                g.width, g.height
            )));
        }
        // Output checks on the output size (brief S1-78 П2б, decision 2).
        let (w, h) = self.out_size(g);
        if w == 0 || h == 0 {
            return Err(size(format!(
                "render raster {} × {} at downscale {}: the output {w} × {h} is empty; exclude \
                 the page with pages or lower the factor",
                g.width, g.height, s.downscale
            )));
        }
        if s.format == Format::Psd {
            let names: Vec<&[u8]> = plates.iter().map(Vec::as_slice).collect();
            if let Err(error) = psd_check(w, h, &names) {
                return Err(match error {
                    ifpdf_plates::Error::Size { what, need, limit } => {
                        size(format!("{what} {need} exceeds {limit}"))
                    }
                    other => size(other.to_string()),
                });
            }
        }
        if s.composite
            && s.bits == Bits::Sixteen
            && let Some(ink) = plates.first()
        {
            return Err(Error::new(
                "separate.ticket",
                format!(
                    "page {number}: a 16-bit composite is from process plates only, but ink {} is its own plate (add it to unavailable)",
                    names::ink(ink)
                ),
            ));
        }
        let jpeg_composite = s.composite && s.composite_format == CompositeFormat::Jpeg;
        if s.format == Format::Jpeg || jpeg_composite {
            let side = w.max(h);
            if side > JPEG_MAX_SIDE {
                return Err(size(format!("JPEG side {side} px exceeds {JPEG_MAX_SIDE}")));
            }
        }
        Ok(())
    }

    fn output_limit(&self, number: u32, need: u64, used: u64, how: &str) -> Error {
        Error::new(
            "separate.limit",
            format!(
                "page {number}: outputs exceed the operation limit of {} bytes ({how}: {used} already, {need} more needed); split the work into parts with the pages field",
                self.output_limit
            ),
        )
    }

    fn plates_error(&self, number: u32, used: u64, error: ifpdf_plates::Error) -> Error {
        match error {
            ifpdf_plates::Error::Size { what, need, limit } => Error::new(
                "separate.size",
                format!("page {number}: {what}: need {need} bytes, limit {limit}"),
            ),
            ifpdf_plates::Error::Cap { cap } => Error::new(
                "separate.limit",
                format!(
                    "page {number}: outputs exceed the operation limit of {} bytes ({used} already, the page files exceed the remainder {cap}); split the work into parts with the pages field",
                    self.output_limit
                ),
            ),
            ifpdf_plates::Error::Io(text) => Error::new(
                "output.write",
                format!("page {number}: writing files: {text}"),
            ),
            other => Error::new("internal.encode", format!("page {number}: {other}")),
        }
    }

    /// Пластины и композит страницы (бриф S1-36, Р5): файлы открываются в порту по
    /// порядку — пластины, затем композит, — и пишутся одним приёмником строк
    /// (`PageWriter`): полосы TIFF всех файлов — на `threads` потоках, байты те же.
    /// Пустая пластина — `Ink::Empty` (белая, Р6). Композит — из пластин с эквивалентом.
    fn write_page(
        &self,
        notes: &mut Notes,
        number: u32,
        plates: Plates,
        render: (u32, u32),
        used: &mut u64,
    ) -> Result<PageData, Error> {
        let mut page = self.open_page(
            number,
            ((plates.width, plates.height), render),
            &plates.planes,
            *used,
            &mut |warning| notes.add(Some(number), &warning),
        )?;
        self.page_rows(&mut page, number, *used, 0, &plates)?;
        drop(plates);
        self.close_page(page, number, used)
    }

    /// Файлы страницы и приёмник строк (бриф S1-36, Р5): по именам, разрядности и
    /// эквивалентам пластин `planes`; предупреждения «черновика» — в `draft`. Sizes: the
    /// output (files) and the render raster (they differ at a downscale).
    fn open_page(
        &self,
        number: u32,
        ((width, height), render): ((u32, u32), (u32, u32)),
        planes: &[Plane],
        used: u64,
        draft: &mut dyn FnMut(Warning),
    ) -> Result<OpenPage, Error> {
        let s = self.settings;
        // Вид и номер каждой пластины: процессная по имени, плашки — s1, s2, … по порядку.
        let mut kinds = Vec::with_capacity(planes.len());
        let mut k = 0usize;
        for plane in planes {
            let name = plane.name.as_bytes();
            match PROCESS.iter().position(|p| p.as_bytes() == name) {
                Some(index) => kinds.push((PlateKind::Process, index)),
                None => {
                    k += 1;
                    kinds.push((PlateKind::Spot, k));
                }
            }
        }

        // Пластины и их место в композите. Эквивалент каждой пластины — у рендера (Р10):
        // процессная — 32760 на своём канале, плашка — по первой регистрации.
        let mut specs = Vec::with_capacity(planes.len());
        for plane in planes {
            let bits = match &plane.samples {
                Samples::U8(_) => ifpdf_plates::Bits::Eight,
                Samples::U16(_) => ifpdf_plates::Bits::Sixteen,
            };
            let equivalent = if s.composite {
                // Без эквивалента рендер отдаёт пластину только в «черновике» (отказ
                // функции или неготовый вид запасного): краска в композит не входит, с
                // предупреждением. Неверный композит не выдаём.
                match plane.equivalent {
                    Some(equivalent) => {
                        // Композит 16 бит (`tiff64nc`) — из процессных пластин 16 бит: проверка
                        // по переписи и в `ifpdf_plates` (бриф S1-78, П1).
                        if bits != ifpdf_plates::Bits::Eight && s.bits == Bits::Eight {
                            return Err(Error::new(
                                "internal.encode",
                                format!("page {number}: composite of 16-bit plates"),
                            ));
                        }
                        Some(Equivalent(equivalent))
                    }
                    None => {
                        let ink = names::ink(plane.name.as_bytes());
                        // Без «черновика» недостижимо: рендер отказывает страницу раньше, с
                        // краской и причиной (Р10, Р11). Ветка — защита от неверного
                        // композита.
                        if !s.draft {
                            return Err(Error::new(
                                "render.not_ready",
                                format!("page {number}: no CMYK equivalent of ink {ink}"),
                            ));
                        }
                        draft(Warning {
                            code: "render.draft",
                            text: format!(
                                "'draft': ink {ink} is not in the composite: its CMYK equivalent was not computed"
                            ),
                            object: None,
                            offset: None,
                        });
                        None
                    }
                }
            } else {
                None
            };
            specs.push(PlateSpec { bits, equivalent });
        }

        let compression = match s.compression {
            options::Compression::Lzw => TiffCompression::Lzw,
            options::Compression::None => TiffCompression::None,
        };
        let (ext, format) = match s.format {
            Format::Tiff => ("tif", FileFormat::Tiff(compression)),
            Format::Png => ("png", FileFormat::Png),
            Format::Jpeg => ("jpg", FileFormat::Jpeg { quality: s.quality }),
            Format::Psd => ("psd", FileFormat::Psd),
        };
        let mut psd = None;
        if s.format == Format::Psd {
            let file = self.names.composite(number, ext);
            let mut process = [usize::MAX; 4];
            let mut spots = Vec::new();
            for (index, (plane, (kind, place))) in planes.iter().zip(&kinds).enumerate() {
                if *kind == PlateKind::Process {
                    if let Some(slot) = process.get_mut(*place) {
                        *slot = index;
                    }
                    continue;
                }
                let equivalent = match plane.equivalent {
                    Some(e) => e,
                    // «Черновик»: канал пишется, его вид в 1007 — белый; предупреждение — как у
                    // композита (ревью диффа П1, Д6).
                    None if s.draft => {
                        draft(Warning {
                            code: "render.draft",
                            text: format!(
                                "'draft': ink {} has no CMYK equivalent: the PSD channel is shown white (resource 1007)",
                                names::ink(plane.name.as_bytes())
                            ),
                            object: None,
                            offset: None,
                        });
                        [0; 4]
                    }
                    None => {
                        return Err(Error::new(
                            "render.not_ready",
                            format!(
                                "page {number}: no CMYK equivalent of ink {}",
                                names::ink(plane.name.as_bytes())
                            ),
                        ));
                    }
                };
                spots.push(PsdSpot {
                    plate: index,
                    name: plane.name.as_bytes().to_vec(),
                    equivalent: Equivalent(equivalent),
                });
            }
            let channels = PsdChannels { process, spots };
            let names_list: Vec<&[u8]> = channels.spots.iter().map(|p| p.name.as_slice()).collect();
            psd_check(width, height, &names_list)
                .map_err(|error| self.plates_error(number, used, error))?;
            let named = self.create(&file)?;
            let mut spec = FileSpec::new(FileContent::Composite, FileFormat::Psd, named)
                .with_psd(std::sync::Arc::new(channels));
            if s.downscale > 1 {
                // PSD 1005 keeps the physical size of the render raster: (rx·W′/W, ry·H′/H),
                // as gs (measured; brief S1-78 П2б, decision 3).
                let [rx, ry] = s.axes();
                spec = spec.with_resolution([
                    rx * f64::from(width) / f64::from(render.0),
                    ry * f64::from(height) / f64::from(render.1),
                ]);
            }
            if s.icc {
                spec = spec.with_icc(std::sync::Arc::from(s.profiles.bytes().output));
            }
            psd = Some((file, spec));
        }
        let mut files = Vec::with_capacity(planes.len() + 1);
        let mut names_out = Vec::with_capacity(planes.len() + 1);
        let mut out = Vec::with_capacity(planes.len());
        for (index, (plane, (kind, place))) in planes.iter().zip(kinds).enumerate() {
            if let Some((file, _)) = &psd {
                // PSD: пластины — каналы одного файла.
                out.push(PlateData {
                    ink: names::ink(plane.name.as_bytes()),
                    kind,
                    file: file.clone(),
                });
                continue;
            }
            if !s.plates {
                break;
            }
            let record = names::ink(plane.name.as_bytes());
            let spot = if kind == PlateKind::Spot { place } else { 0 };
            let file = self
                .names
                .plate(number, kind, spot, plane.name.as_bytes(), ext);
            let named = self.create(&file)?;
            names_out.push(file.clone());
            files.push(FileSpec::new(FileContent::Plate(index), format, named));
            out.push(PlateData {
                ink: record,
                kind,
                file,
            });
        }
        if let Some((file, spec)) = psd {
            names_out.push(file);
            files.push(spec);
        }
        let composite = if s.composite {
            let (ext, format) = match s.composite_format {
                CompositeFormat::Tiff => ("tif", FileFormat::Tiff(compression)),
                CompositeFormat::Pam => ("pam", FileFormat::Pam),
                CompositeFormat::Jpeg => ("jpg", FileFormat::Jpeg { quality: s.quality }),
            };
            let file = self.names.composite(number, ext);
            let named = self.create(&file)?;
            names_out.push(file.clone());
            let mut spec = FileSpec::new(FileContent::Composite, format, named);
            if s.icc && s.composite_format != CompositeFormat::Pam {
                spec = spec.with_icc(std::sync::Arc::from(s.profiles.bytes().output));
            }
            files.push(spec);
            Some(file)
        } else {
            None
        };
        let cap = self.output_limit.saturating_sub(used);
        // Tags of the output: (rx/N, ry/N) (brief S1-78 П2б, decision 3); at N = 1 the pair
        // as is.
        let n = f64::from(s.downscale);
        let [rx, ry] = s.axes();
        let writer = PageWriter::with_resolution(
            width,
            height,
            [rx / n, ry / n],
            specs,
            files,
            self.threads,
            cap,
        )
        .map_err(|error| self.plates_error(number, used, error))?;
        Ok(OpenPage {
            writer,
            names: names_out,
            out,
            composite,
            width,
            height,
        })
    }

    /// Строки `rows` (с `y0`, высота — `rows.height`) — в файлы страницы. Пустая пластина
    /// в этих строках — `Ink::Empty` (белая, Р6).
    fn page_rows(
        &self,
        page: &mut OpenPage,
        number: u32,
        used: u64,
        y0: u32,
        rows: &Plates,
    ) -> Result<(), Error> {
        let inks: Vec<Ink<'_>> = rows
            .planes
            .iter()
            .map(|plane| match &plane.samples {
                samples if blank(samples) => Ink::Empty(match samples {
                    Samples::U8(_) => ifpdf_plates::Bits::Eight,
                    Samples::U16(_) => ifpdf_plates::Bits::Sixteen,
                }),
                Samples::U8(values) => Ink::U8(values),
                Samples::U16(values) => Ink::U16(values),
            })
            .collect();
        page.writer
            .rows(y0, rows.height, &inks)
            .map_err(|error| self.plates_error(number, used, error))
    }

    /// Строки прохода потокового рендера: первый проход ждёт второго; со второго — файлы
    /// страницы открыты и строки пишутся по ходу.
    #[allow(clippy::too_many_arguments)]
    fn stream_rows(
        &self,
        number: u32,
        sizes: ((u32, u32), (u32, u32)),
        used: u64,
        (held, open, drafts): &mut (
            &mut Option<Plates>,
            &mut Option<OpenPage>,
            &mut Vec<Warning>,
        ),
        y0: u32,
        rows: Plates,
    ) -> Result<(), Error> {
        if open.is_none() {
            let Some(first) = held.take() else {
                **held = Some(rows);
                return Ok(());
            };
            let mut page =
                self.open_page(number, sizes, &first.planes, used, &mut |w| drafts.push(w))?;
            self.page_rows(&mut page, number, used, 0, &first)?;
            **open = Some(page);
        }
        match open.as_mut() {
            Some(page) => self.page_rows(page, number, used, y0, &rows),
            None => Ok(()),
        }
    }

    /// Новый файл приёмника: имя проверяется до приёмника (`output.name`).
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, Error> {
        self.names.check(name)?;
        Ok(self.sink.create(name)?)
    }

    /// Конец записи страницы: файлы фиксируются пачкой по порядку.
    fn close_page(&self, page: OpenPage, number: u32, used: &mut u64) -> Result<PageData, Error> {
        let written = page
            .writer
            .finish()
            .map_err(|error| self.plates_error(number, *used, error))?;
        // Файл без имени или имя без файла — неверный набор пластин: отказ, не обрезка `zip`.
        if written.len() != page.names.len() {
            return Err(Error::new(
                "internal.encode",
                format!(
                    "page {number}: files {}, names {}",
                    written.len(),
                    page.names.len()
                ),
            ));
        }
        let mut commits = Vec::with_capacity(written.len());
        let mut lengths = Vec::with_capacity(written.len());
        for ((mut file, _), name) in written.into_iter().zip(page.names) {
            let len = std::io::Seek::seek(&mut file, std::io::SeekFrom::End(0))
                .map_err(|error| Error::sink_write(&name, &error))?;
            lengths.push(len);
            commits.push((name, file));
        }
        ifpdf_host::commit_all(commits, self.threads).map_err(|error| match error {
            CommitError::Write(name, error) => Error::sink_write(&name, &error),
            CommitError::NotRun => Error::new("output.write", "file flush was not done"),
        })?;
        for len in lengths {
            *used = used.saturating_add(len);
        }
        Ok(PageData {
            page: number,
            width: page.width,
            height: page.height,
            plates: page.out,
            composite: page.composite,
            skipped: Vec::new(),
        })
    }
}

/// Страница в записи: приёмник строк, пластины и композит (бриф S1-36, Р5).
struct OpenPage {
    writer: PageWriter<Box<dyn HostFile>>,
    /// Имена файлов в порядке `writer`.
    names: Vec<String>,
    out: Vec<PlateData>,
    composite: Option<String>,
    width: u32,
    height: u32,
}

/// Пластина без краски.
fn blank(samples: &Samples) -> bool {
    match samples {
        Samples::U8(values) => values.iter().all(|&v| v == 0),
        Samples::U16(values) => values.iter().all(|&v| v == 0),
    }
}

/// Неготовое задачами, с видами после прохода, как у рендера: `R8 (S1-18):
/// text_truetype; Илья: gs_repair (вид; краска X: CMYK-эквивалент не вычислен)`.
fn missing_list(missing: &[Missing]) -> String {
    missing
        .iter()
        .map(|m| {
            let names: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
            if m.kinds.is_empty() {
                format!("{}: {}", m.task, names.join(", "))
            } else {
                format!("{}: {} ({})", m.task, names.join(", "), m.kinds.join("; "))
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Неготовое по страницам по возрастанию, не больше 100 страниц, затем «и ещё N» (Р11).
fn not_ready_list(pages: &[(u32, &[Missing])]) -> String {
    let mut parts: Vec<String> = pages
        .iter()
        .take(NOT_READY_PAGES_MAX)
        .map(|(number, missing)| format!("page {number}: {}", missing_list(missing)))
        .collect();
    if pages.len() > NOT_READY_PAGES_MAX {
        parts.push(format!("and {} more", pages.len() - NOT_READY_PAGES_MAX));
    }
    parts.join("; ")
}

/// Ошибка модели или интерпретатора — код как есть, текст со страницей.
fn pdf_error(number: Option<u32>, error: &ifpdf_model::Error) -> Error {
    let text = match number {
        Some(number) => format!("page {number}: {}", error.message),
        None => error.message.clone(),
    };
    Error::new(error.kind.code(), text)
}

/// Отказ рендера страницы — код как есть (`render.not_ready`, `render.limit`, `pdf.*`).
fn render_error(number: u32, error: &ifpdf_render::Error) -> Error {
    match error {
        ifpdf_render::Error::NotReady(missing) => Error::new(
            "render.not_ready",
            format!("page {number}: {}", missing_list(missing)),
        ),
        ifpdf_render::Error::Limit { what, need, limit } => Error::new(
            "render.limit",
            format!("page {number}: {what}: need {need}, limit {limit}"),
        ),
        ifpdf_render::Error::Pdf(error) => pdf_error(Some(number), error),
        other => Error::new(other.code(), format!("page {number}: {other}")),
    }
}

/// Предупреждения отчёта: «стр. N: …», без повторов (код и текст), не больше
/// [`MESSAGES_MAX`], затем одно `separate.messages` (Р15). Текст несёт номер страницы,
/// поэтому повтор возможен только внутри страницы: множество — на страницу.
#[derive(Default)]
struct Notes {
    kept: Vec<(&'static str, String)>,
    more: usize,
    page: BTreeSet<(&'static str, String)>,
    document: BTreeSet<(&'static str, String)>,
}

impl Notes {
    fn add(&mut self, number: Option<u32>, warning: &Warning) {
        let (text, seen) = match number {
            Some(number) => (format!("page {number}: {}", warning.text), &mut self.page),
            None => (warning.text.clone(), &mut self.document),
        };
        if !seen.insert((warning.code, text.clone())) {
            return;
        }
        if self.kept.len() < MESSAGES_MAX {
            self.kept.push((warning.code, text));
        } else {
            self.more += 1;
        }
    }

    fn next_page(&mut self) {
        self.page.clear();
    }

    fn flush(&mut self) -> Vec<(&'static str, String)> {
        let mut out = std::mem::take(&mut self.kept);
        if self.more > 0 {
            out.push((
                "separate.messages",
                format!("{} more warnings are not shown", self.more),
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests;
