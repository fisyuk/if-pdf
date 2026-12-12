//! The device: the interpreter's event sink, the clip by the nodes of the chain with a cache, the
//! `ifpdf-raster` fill, the `ifpdf-color` colour conversion and the painting of the planes by the
//! mask of the drawn ones — overprint on the raster (briefs S1-14, R6, R7, R9, R11, R16; S1-15, R2,
//! R3, R9, R11). Text — the module [`text`] (brief S1-18), stroke — the module [`stroke`] (brief
//! S1-24).

mod marked;
mod stroke;

pub(crate) mod compose;
mod text;
mod tiles;

pub(crate) use tiles::{TILING_INHERIT_ALPHA, TILING_OVERLAP_ALPHA, TILING_TT1_SPACING};

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::{Converter, Equivalent, Ink, Notes, Op, Painted, indexed_index};
use ifpdf_content::{
    Clip, Color, ColorSpace, Feature, FillRule, Flow, GState, Operator, Paint, PaintKind, Scope,
    Segment, Sink, Span,
};
use ifpdf_model::{Document, Name, Object};
use ifpdf_raster::clip::{ClipCache, clip};
use ifpdf_raster::{Area, Coverage, Fill, Frame, Path, Rule, Runs, Work};

use crate::band::Band;
use crate::geometry::Layout;
use crate::list::{Job, Pipeline, Target};
use crate::{Bits, ColorSpent, Error, Features, Options, Plates, Samples, Spent};

/// The largest number of exact Indexed indices per page (S7): beyond it — the index by the parse
/// float, as before. A record exists only for the tokens whose index by the standard changes the
/// float (beyond the precision of Annex C).
const EXACT_INDICES: usize = 4096;

/// S7: the remembered exact number of the Indexed index of the colour `color` (fill or stroke) by
/// its `set_by`; `None` — the index by the parse float.
fn exact_of(exact: &BTreeMap<Span, f64>, color: &Color<'_>) -> Option<f64> {
    color.set_by.and_then(|span| exact.get(&span).copied())
}

/// The process planes; after them — the spot colourants in order of registration and the shared
/// buffer of the free slots (brief S1-15, R3).
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];
/// The planes of an RGB device (brief S1-71, step 3 item 4).
const DEVICE_RGB: [&[u8]; 3] = [b"Red", b"Green", b"Blue"];

/// The records of the clip cache and the budget of its bytes (R7): beyond it the long-unneeded ones
/// are evicted; the removal of an ownerless record — before every insertion.
const CACHE_ENTRIES: usize = 256;

/// Bytes of one sample.
fn sample_bytes(bits: Bits) -> u64 {
    match bits {
        Bits::Eight => 1,
        Bits::Sixteen => 2,
    }
}

/// The memory estimate of all the page's planes: `count` planes with a buffer (brief S1-15, R14:
/// W·H·(4 + spot colourants + shared buffer)·(1 or 2) bytes).
pub(crate) fn planes_memory(geometry: &crate::Geometry, bits: Bits, count: usize) -> u64 {
    (count as u64)
        .saturating_mul(u64::from(geometry.width))
        .saturating_mul(u64::from(geometry.height))
        .saturating_mul(sample_bytes(bits))
}

/// The painting of a set of pixels with the current values and the mask of the drawn ones — one for
/// fill, text and stroke: the page limit `pixels` (phase A), the write into the band and the
/// removal of 'smooth colour' from the written pixels (brief S1-17, R14; flattening S1-18, N3, and
/// S1-24; S1-36, R1). The fields are parts of the device: the stroke collects it itself, next to
/// the memory held by the recognizer.
pub(crate) struct Painter<'a> {
    pub(crate) target: &'a mut Target,
    pub(crate) values: &'a [u16],
    pub(crate) mask: &'a [bool],
    pub(crate) pixels: &'a mut u64,
    pub(crate) limit: u64,
}

impl Painter<'_> {
    pub(crate) fn put(&mut self, runs: &Runs) -> Result<(), Error> {
        let pixels = self.pixels.saturating_add(runs.count());
        if pixels > self.limit {
            return Err(Error::Limit {
                what: "pixels",
                need: pixels,
                limit: self.limit,
            });
        }
        *self.pixels = pixels;
        self.target.put(runs, self.values, self.mask)
    }
}

/// The result of the fill list after phase B.
#[derive(Default)]
struct ListEnd {
    /// The compositor plates by bands ([`compose::BlendCmd::Finish`]).
    planes: Vec<Option<Result<compose::Planes, Error>>>,
    /// The lcms link of the group buffer failed in some band.
    failed: bool,
    /// The error at the end of phase A ([`compose::Compose::seal`]).
    sealed: Option<Error>,
    /// The work `pixels` of composing the page in bands.
    finish_pixels: u64,
    /// The work of the bands of this pass (without the work of the past passes).
    pub(crate) bands: crate::BandWork,
    /// The threads of assembling a page from bands ([`crate::band::join`]).
    threads: usize,
}

pub(crate) struct Device<'d> {
    pub(crate) doc: &'d Document,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The rows of the pass (brief S1-36, R2): the plates — only them.
    rows: std::ops::Range<u32>,
    /// The work of the bands of the past passes: to the work of this one (additive counters B, R4).
    carry: crate::BandWork,
    bits: Bits,
    /// The 16-bit plates of a page without the compositor are the screen input of `tiffsep1`
    /// (`Options::screen`; brief S1-154 P1, D1): [`Device::plate_screen`].
    screen: bool,
    /// S1-166 P2 D2: the screen input of `tiffsep1` takes the codes of gated 8-bit plate bytes
    /// ([`compose::ScreenValue::Code`]): the CMYK plates of a page without spot plates, the set
    /// `research/36` §3.1 item 1 names (the plate set is per page).
    pub(crate) codes: bool,
    frame: Frame,
    base: Arc<Area>,
    cache: ClipCache<Clip>,
    /// Where the pixels are written (brief S1-36, R1, R2): a band for the whole page — at once, or
    /// a fill list for the bands.
    pub(crate) target: Target,
    /// The fill list after the pass: the compositor plates of the bands, the lcms link failure, the
    /// error at the end of phase A.
    list: ListEnd,
    /// The colour conversion of the page; taken by [`Device::take_notes`].
    pub(crate) converter: Option<Converter<'d>>,
    /// The rendering intent of the state at `Do` (brief S1-50, part 3, Ts4): set by the event
    /// `operator` of the operator `Do` — it arrives right before entering the form; cleared by
    /// `operator` of any other operator and by `enter` of any region (an annotation region too),
    /// the other events of the sink (`paint`, `leave`, `lookup`, …) do not touch it. None — the
    /// intent of the initial state (the annotation appearance).
    pub(crate) do_intent: Option<ifpdf_color::Intent>,
    /// `/UseBlackPtComp` of the state at `Do` (ISO 32000-2 §11.6.6; S1-50 landing 8): the
    /// buffer of the group goes to its parent with it.
    pub(crate) do_black_point: Option<ifpdf_content::BlackPoint>,
    /// The drawing values and mask — a buffer per page (brief S1-15, R2).
    pub(crate) ink: Ink,
    /// The plane painting mask by the bits `ink.drawn` (R9: overprint on the raster).
    pub(crate) mask: Vec<bool>,
    /// The capacity S, the free slots, whether there is a shared buffer (brief S1-15, R3).
    capacity: usize,
    free: usize,
    shared: bool,
    /// The drawing spaces with a not-ready kind of colour conversion (`R5+`).
    pub(crate) unready: Features,
    /// The CMYK equivalents of the named planes ([`Device::equivalents`]).
    equivalents: Vec<Option<[u16; 4]>>,
    /// The colourants without an equivalent — a refusal kind with the colourant name (diff review
    /// of step 4 S1-16, item 1): for a not-ready alternate kind (`true`, to `R5+`) and for a gs
    /// complaint (`false`, to 'Ilya'); the cause — in the colour conversion records.
    pub(crate) equivalent_kinds: Vec<(bool, String)>,
    /// The colour conversion work after the converter is taken off.
    color: ColorSpent,
    /// The count of the kind Ts5 at the render depth (brief S1-50, Ts5a): a snapshot when the
    /// converter is taken off, like [`Device::color`]; there is no field in the public
    /// `ColorSpent`.
    names: u64,
    /// Count of kind C7 (S1-50) after the converter is taken: [`Device::icc_alternate_spent`].
    icc_alternate: u64,
    /// Count of kind C10 (S1-50) after the converter is taken: [`Device::group_cie_spent`].
    group_cie: u64,
    /// Count of kind C12 (S1-50 landing 8) after the converter is taken:
    /// [`Device::bpc_iso_spent`].
    bpc_iso: u64,
    /// Count of kind C11 (S1-50 landing 8) after the converter is taken:
    /// [`Device::bpc_key_spent`].
    bpc_key: u64,
    pub(crate) limits: crate::Limits,
    planes_memory: u64,
    draft: bool,
    pub(crate) spent: Spent,
    error: Option<Error>,
    unexpected: Features,
    /// The pixels painted twice by the last raster in the compositor
    /// ([`ifpdf_raster::Work::double`]): taken by the object's painting (a 'by the standard'
    /// record).
    double: u64,
    /// The gs mode (brief S1-39, R4): the pixels of the last fill in the compositor that more than
    /// one row segment touches — (row, column) once per extra segment
    /// ([`ifpdf_raster::fill_twice`]); taken by the object's painting. Outside the gs mode — empty.
    twice: Vec<(i32, i32)>,
    /// A part of `B`, `b` (a fill or a stroke) is running: the flag 'transparent painting' follows
    /// its own rules there ([`compose::Op`]).
    in_fill_stroke: bool,
    /// The path went through the guard frame (a point beyond ±2²³ px): outside the gs reference
    /// (R4).
    far: bool,
    /// The page images (brief S1-17): the decompression counter and the kinds along the way.
    pub(crate) images: crate::image::Page<'d>,
    /// The profiles of the set — the recipe S1-15 (JPX `colr` 16, 17; brief S1-17, R11).
    pub(crate) recipe: crate::Recipe,
    /// Text: the fonts of the page render (brief S1-18); `None` — the text census gave none.
    text: Option<text::Text<'d>>,
    /// The fonts of the marked-box query of own appearance text (S1-171 P2).
    marks: marked::Marks<'d>,
    /// S7: the exact number of the Indexed index by the `set_by` of the fill and stroke colour —
    /// only where the index by the standard from the token and from the gs parse float differ (diff
    /// review of part 4, item 4; stroke — the repeated review, item 2).
    exact_index: BTreeMap<Span, f64>,
    /// The transparency compositor (brief S1-20): `Some` — on by the page resources, all drawing
    /// goes through it.
    pub(crate) compose: Option<compose::Compose>,
    /// `Keys::no_glyph_cache` (brief S1-123 D2, D3): every FreeType glyph of a fill is the
    /// outline fill of compositor rule T1 on every buffer, and a Type 3 `d1` glyph takes the
    /// branch of a refused cache.
    pub(crate) no_glyph_cache: bool,
    /// The image sample rules of the options (brief S1-166 P1, D1–D4).
    pub(crate) samples: crate::image::SampleRules,
    /// The rollbacks of the transparency rules (tests A3).
    rollback: crate::Rollback,
    /// The page stroke (brief S1-24): the recognizer memory, the count, the defaults.
    strokes: stroke::Strokes,
    /// Depth of Type 3 glyph procedures being run: inside one every object is text for the colour
    /// keys (`Keys::color`; brief S1-78-P3, item 1).
    glyph_scopes: u32,
    /// The page shadings (brief S1-19).
    pub(crate) shading: crate::shading::Page,
    /// The regions drawn with tiling patterns, waiting for tiles (brief S1-49, part 3).
    tiling_queue: Vec<tiles::Pending>,
    /// Implicit groups of `B`, `b`, `Tr` 2, 6 with a tiling part, open across events (brief
    /// S1-85, R3).
    fs_open: Vec<tiles::FsOpen>,
    /// The stroke area of a grouped `Tr` 2, 6 whose tiling stroke paints at its cell: the
    /// group of the paint's fill also holds it ([`Device::compose_fill_stroke_by`]).
    fs_want: Option<ifpdf_raster::Runs>,
    /// The implicit group the next tiling fill area opens if a late stroke follows.
    fs_next: Option<compose::FsSpec>,
    /// The glyphs of a show painted glyph by glyph with a tiling part in the implicit group:
    /// the overlap watch's glyphs across its paints (brief S1-85, R4).
    fs_seen: std::collections::VecDeque<text::Seen>,
    /// The patterns whose tiles are running: a stack (a pattern in a pattern cell).
    tilings: Vec<tiles::Active>,
    /// The offset of the current tile, whole pixels (rule 3): for all paths and images.
    offset: (i32, i32),
    /// The records 'by the standard, gs differently' of the tiling patterns (`pdf.by_standard`),
    /// without repeats.
    pub(crate) tiling_standard: Vec<String>,
    /// `ca`, `CA` of the first drawing with a tiling pattern by key (pattern, M on the device) —
    /// for the gs mode rules under the compositor (the gs cache; brief S1-49, part 3).
    tiling_first: std::collections::HashMap<(Option<ifpdf_model::ObjId>, [u32; 6]), (f64, f64)>,
    /// The sample raster of the tile acceleration in phase B (brief S1-49, part 3, rule 7): the
    /// largest page raster × threads — in the memory estimate.
    pub(crate) sample_memory: u64,
    /// Text and stencil with a tiling pattern: the parts of the region instead of painting (brief
    /// S1-49, part 3; [`Device::tiling_collect_begin`]).
    tiling_parts: Option<Vec<ifpdf_raster::Runs>>,
    /// The stencil segments with a tiling pattern before the region part.
    tiling_spans: Vec<[i32; 3]>,
    /// A text stroke with a tiling pattern per glyph (brief S1-73 P2, T2, T3): the depth of the
    /// tiles, the frame of the strokes of the previous glyphs of the show and the stroke pattern —
    /// for counting the divergences from gs at the fill of the next glyph (the show batches are
    /// different drawings). Cleared by an operator outside the cells: a show ends with its own
    /// operator.
    pub(crate) text_stroked: Option<(usize, ifpdf_raster::PixelRect, Option<ifpdf_model::ObjId>)>,
}

impl<'d> Device<'d> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        doc: &'d Document,
        layout: &Layout,
        options: &Options,
        planes: &ifpdf_color::Planes,
        color: &ifpdf_color::Options,
        library: Option<&'d ifpdf_font::Library>,
        composing: bool,
        gs_composing: bool,
        pass: &crate::Pass,
    ) -> Result<Device<'d>, Error> {
        let g = &layout.geometry;
        // The rows of the pass (R2, R3): the buffers of the plates, bands and compositor — only
        // them.
        let pass_rows = pass.rows.clone().unwrap_or(0..g.height);
        let pass_rows = pass_rows.start.min(g.height)..pass_rows.end.min(g.height);
        let rows_geometry = crate::Geometry {
            height: pass_rows.end - pass_rows.start,
            ..*g
        };
        let converter = Converter::new(doc, planes, color)?;
        // An RGB or gray device (brief S1-71, step 3 item 4): the device planes and, with `alpha`,
        // the alpha; no spot colourants.
        let mut names: Vec<Name> = match options.process {
            crate::Process::Cmyk => PROCESS.iter().map(|name| Name::new(*name)).collect(),
            crate::Process::Rgb => DEVICE_RGB.iter().map(|name| Name::new(*name)).collect(),
            crate::Process::Gray => vec![Name::new(b"Gray")],
        };
        if options.process == crate::Process::Rgb && options.alpha {
            names.push(Name::new(b"Alpha"));
        }
        names.extend(planes.spots().iter().cloned());
        if planes.shared() {
            names.push(Name::new(b""));
        }
        let device_planes = options.process != crate::Process::Cmyk;
        let count = if device_planes {
            names.len()
        } else {
            planes.count()
        };
        let memory = planes_memory(&rows_geometry, options.bits, count);
        let frame = Frame::new(g.width, g.height).ok_or(Error::Limit {
            what: "size",
            need: u64::from(g.width.max(g.height)),
            limit: u64::from(ifpdf_raster::MAX_SIDE),
        })?;
        let smooth_memory = if options.smooth_mask {
            u64::from(g.width) * u64::from(rows_geometry.height)
        } else {
            0
        };
        let memory = memory.saturating_add(smooth_memory);
        // The compositor (brief S1-20, R4, R12): the plates are the planes of its page buffer, it
        // counts their memory (output in place); the device planes are not allocated.
        let planes_estimate = planes_memory(&rows_geometry, options.bits, count);
        // The free slots of `psdcmyk16` (`research/23` §1.1: planes 4 + S) — in the 16-bit
        // compositor buffer by one unnamed spot colourant (they are always equal; with `All` — its
        // plane): its colourant is given by blending and knockout, as for an unpainted spot
        // colourant, and with it the buffer is 'with spot colourants' for O1 (measurement M5; brief
        // S1-30, step 6, `§15-KS`). The output — the shared buffer of the free slots. 8 bit
        // (`tiffsep` does not output them) — without it.
        let spot_channels = compose::spot_channels(
            planes.spots().len(),
            planes.free(),
            options.bits == Bits::Sixteen,
        );
        // A streaming pass (S1-94, decision 2): the bands of the pass are joined into a copy at
        // the output (`crate::band::join`), so the base memory keeps room for it — the plates
        // twice without the compositor, once beside its page buffer (which holds the plates);
        // the compositor, the pipeline and every fill take only what is left. A page in memory
        // ([`crate::render`]) keeps its budgets: the compositor and the pipeline beside the mask.
        let join = if pass.streaming { planes_estimate } else { 0 };
        let memory = memory.saturating_add(join);
        let base = match (pass.streaming, composing) {
            (true, false) => memory,
            _ => memory.saturating_sub(planes_estimate),
        };
        let compose_memory = options.limits.memory.saturating_sub(base);
        // S1-50 C8b: kind `luminosity` in the set — the gs integer rule of the
        // non-separable modes.
        let luminosity_gs = options
            .color_gs
            .union(options.rollback.color_gs)
            .has(ifpdf_color::ColorKind::Luminosity);
        let mut compose = composing.then(|| {
            let mut compose = compose::Compose::new(
                g.width,
                g.height,
                spot_channels,
                compose_memory,
                options.limits.pixels,
                options.bits == Bits::Sixteen,
                options.gs_mode,
                (options.rollback.softlight16_iso, luminosity_gs),
                None,
            );
            if device_planes {
                compose.set_device(converter.output_space(), options.alpha, !gs_composing);
            } else {
                // S1-120 D1: the CMYK page buffer, the glyph raster of its device class.
                compose.set_glyph_bitmap(options.glyph_bitmap_in_compositor);
            }
            compose.set_eight(converter.eight());
            // S1-154 P1 D3: the screen input reads the option.
            compose.set_screen(options.screen);
            compose
        });
        let memory = if composing {
            memory.saturating_sub(planes_estimate)
        } else {
            memory
        };
        if memory > options.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need: memory,
                limit: options.limits.memory,
            });
        }
        // The fill list (brief S1-36, R2, R4): more than one band — phase B by bands. One thread —
        // one band per pass (the coordinator's decision, part 3, cheap pages): the bands are needed
        // for the threads, the passes hold the memory; the whole page — a write at once, without a
        // list. An explicit band height (tests A2, measurements) — at any number of threads.
        let rows = match options.band_rows {
            0 if options.threads <= 1 => rows_geometry.height.max(1),
            0 => crate::list::band_rows(g.width, names.len(), options.bits, composing),
            rows => rows,
        };
        let whole = pass_rows == (0..g.height);
        // S1-154 P1 D1: the CMYK plates of a page without the compositor are the screen input
        // themselves (`tiffsep1`); with the compositor (a gray device) it maps the paints.
        let screen = options.screen && !composing;
        let (target, sink) = if g.height > rows || !whole {
            let mut jobs = Vec::new();
            let mut y0 = pass_rows.start;
            while y0 < pass_rows.end {
                let y1 = y0.saturating_add(rows).min(pass_rows.end);
                let band = Band::new(
                    g.width,
                    g.height,
                    y0..y1,
                    options.bits,
                    options.limits.memory,
                    names.iter().cloned(),
                    options.smooth_mask,
                )
                .with_screen(screen);
                let replay = composing.then(|| {
                    compose::Replay::new(
                        g.width,
                        g.height,
                        y0..y1,
                        (
                            options.bits == Bits::Sixteen,
                            options.gs_mode,
                            options.rollback.softlight16_iso,
                            luminosity_gs,
                        ),
                        compose_memory,
                    )
                });
                jobs.push(Job::new(band, replay));
                y0 = y1;
            }
            // A cheap page (the coordinator's decision, part 3, cheap pages): without the
            // compositor and the 'smooth colour' mask, the band height is its own; a short list is
            // repeated by one band for the whole pass ([`Pipeline::settle`]).
            let single =
                (options.band_rows == 0 && !composing && !options.smooth_mask && jobs.len() > 1)
                    .then(|| {
                        let band = Band::new(
                            g.width,
                            g.height,
                            pass_rows.clone(),
                            options.bits,
                            options.limits.memory,
                            names.iter().cloned(),
                            false,
                        )
                        .with_screen(screen);
                        Job::new(band, None)
                    });
            let pipe = Pipeline::new(
                jobs,
                options.threads,
                (options.limits.pixels, pass.carry.pixels),
                compose_memory,
            );
            let pipe = Arc::new(match single {
                Some(job) => pipe.with_single(job),
                None => pipe,
            });
            let planes = names.len();
            let sink = |pipe: &Arc<Pipeline>| {
                crate::list::Sink::new(Arc::clone(pipe), planes, options.bits)
            };
            let compose_sink = composing.then(|| sink(&pipe));
            (Target::List(sink(&pipe)), compose_sink)
        } else {
            // The 'smooth colour' mask of the side (brief S1-19, R12; S1-17, R14): a source per
            // pixel, a write by another drawing removes it.
            let band = Band::new(
                g.width,
                g.height,
                0..g.height,
                options.bits,
                options.limits.memory,
                names,
                options.smooth_mask,
            )
            .with_screen(screen);
            (Target::Band(band), None)
        };
        if let (Some(compose), Some(sink)) = (compose.as_mut(), sink) {
            compose.set_sink(sink);
        }
        let mut device = Device {
            doc,
            width: g.width,
            height: g.height,
            rows: pass_rows,
            carry: pass.carry,
            bits: options.bits,
            screen,
            codes: screen && options.process == crate::Process::Cmyk && planes.spots().is_empty(),
            frame,
            base: Arc::new(Area::Rect(layout.clip)),
            cache: ClipCache::new(CACHE_ENTRIES, options.limits.clip_cache),
            target,
            list: ListEnd {
                threads: options.threads.max(1),
                ..ListEnd::default()
            },
            converter: Some(converter),
            ink: Ink::new(planes),
            mask: vec![false; planes.count()],
            capacity: planes.capacity(),
            free: planes.free(),
            shared: planes.shared(),
            unready: Features::new(),
            exact_index: BTreeMap::new(),
            equivalents: Vec::new(),
            equivalent_kinds: Vec::new(),
            compose,
            // S1-123 D2, D3: `-dNOCACHE`, beside the compositor setup.
            no_glyph_cache: options.keys.no_glyph_cache,
            samples: crate::image::SampleRules::new(options),
            rollback: options.rollback,
            shading: crate::shading::Page::default(),
            color: ColorSpent::default(),
            names: 0,
            icc_alternate: 0,
            group_cie: 0,
            bpc_iso: 0,
            bpc_key: 0,
            do_intent: None,
            do_black_point: None,
            limits: options.limits,
            planes_memory: memory,
            draft: options.draft,
            spent: Spent {
                memory,
                ..Spent::default()
            },
            error: None,
            unexpected: Features::new(),
            tiling_queue: Vec::new(),
            fs_open: Vec::new(),
            fs_want: None,
            fs_next: None,
            fs_seen: std::collections::VecDeque::new(),
            tilings: Vec::new(),
            offset: (0, 0),
            tiling_standard: Vec::new(),
            tiling_first: std::collections::HashMap::new(),
            sample_memory: 0,
            tiling_parts: None,
            text_stroked: None,
            tiling_spans: Vec::new(),
            double: 0,
            twice: Vec::new(),
            in_fill_stroke: false,
            far: false,
            images: crate::image::Page::new(&options.limits),
            recipe: options.profiles.recipe(),
            text: match library {
                Some(library) => {
                    let limits = options.fonts.limits();
                    let fonts = ifpdf_font::Fonts::new(doc, library, &limits)
                        .map_err(|e| Error::Pdf(font_error(&e)))?;
                    Some(text::Text::new(fonts, options.axes()))
                }
                None => None,
            },
            marks: marked::Marks::new(doc, library, options.fonts.limits()),
            strokes: stroke::Strokes::new(layout, options, composing),
            glyph_scopes: 0,
        };
        if let Some(crop) = &layout.crop {
            let path = crop.path();
            let base = Arc::clone(&device.base);
            let limits = device.raster_limits();
            let result = clip(&base, &path, Rule::NonZero, 1.0, &device.frame, &limits)
                .map_err(|e| device.raster_error(e))?;
            if let Some((area, work)) = result {
                device.account(&work)?;
                device.base = Arc::new(area);
            }
        }
        Ok(device)
    }

    /// The page's work: the render, the colour conversion (the memory of the colour caches — as a
    /// summand) and the fonts.
    pub(crate) fn spent(&self) -> Spent {
        let mut spent = self.spent;
        if let Some(compose) = &self.compose {
            let work = &compose.work;
            spent.pixels = spent.pixels.saturating_add(work.pixels);
            // `memory_now` already holds the live memory of the compositor: the peak takes its
            // place (diff review of step 4, item 3).
            spent.memory = spent.memory.max(
                self.memory_now()
                    .saturating_sub(work.memory)
                    .saturating_add(work.peak),
            );
            spent.masks = work.masks;
            spent.touched = work.touched;
        }
        spent.color = self.color_spent();
        spent.memory = spent.memory.saturating_add(spent.color.memory);
        for (kind, n) in [
            (
                ifpdf_color::ColorKind::Gray,
                spent
                    .color
                    .gray_exact
                    .saturating_add(spent.color.gray_first),
            ),
            (ifpdf_color::ColorKind::LabWhite, spent.color.lab_white),
            (ifpdf_color::ColorKind::Cal, spent.color.cal),
            (ifpdf_color::ColorKind::IntentDo, spent.color.intent_do),
            (ifpdf_color::ColorKind::Names, self.names_spent()),
            (
                ifpdf_color::ColorKind::IccAlternate,
                self.icc_alternate_spent(),
            ),
            (ifpdf_color::ColorKind::GroupCie, self.group_cie_spent()),
            (ifpdf_color::ColorKind::Bpc, self.bpc_key_spent()),
            (ifpdf_color::ColorKind::BpcIso, self.bpc_iso_spent()),
        ] {
            if let Some(slot) = spent.color_gs_differs.get_mut(kind.index()) {
                *slot = n;
            }
        }
        if let Some(text) = &self.text {
            spent.fonts = crate::FontSpent::of(&text.spent());
        }
        spent
    }

    /// The font drawing refusals (brief S1-18, R11).
    pub(crate) fn refused(&self) -> Vec<crate::census::Refused> {
        let mut refused: Vec<crate::census::Refused> = self
            .text
            .as_ref()
            .map(|text| text.refused())
            .unwrap_or_default();
        refused.extend(self.shading.refused.iter().cloned());
        refused
    }

    /// The text warnings: substitution of a non-embedded font, a type not by the key (class 2).
    pub(crate) fn take_text_warnings(&mut self) -> Vec<ifpdf_model::Warning> {
        self.text
            .as_mut()
            .map(text::Text::take_warnings)
            .unwrap_or_default()
    }

    fn color_spent(&self) -> ColorSpent {
        match &self.converter {
            Some(converter) => {
                let spent = converter.spent();
                // The sub-counts Ts1 — at the render depth (brief S1-50, 'Count Ts1'); on the
                // screen input of `tiffsep1` at 8 bits, the depth of its plates before S1-154 (the
                // coordinator's ruling on the S1-154 P1 stop at K1: the notes stay as they were).
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                ColorSpent {
                    function_ops: spent.function_ops,
                    links: spent.links,
                    decoded: spent.decoded,
                    memory: spent.memory,
                    gray_exact: spent.gray_exact.get(d).copied().unwrap_or(0),
                    gray_first: spent.gray_first.get(d).copied().unwrap_or(0),
                    lab_white: spent.lab_white.get(d).copied().unwrap_or(0),
                    cal: spent.cal.get(d).copied().unwrap_or(0),
                    intent_do: spent.intent_do.get(d).copied().unwrap_or(0),
                }
            }
            None => self.color,
        }
    }

    /// The count of the kind Ts5 (brief S1-50, Ts5a) at the render depth: from the converter, after
    /// it is taken off — a snapshot.
    fn names_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                converter.spent().names.get(d).copied().unwrap_or(0)
            }
            None => self.names,
        }
    }

    /// Count of kind C7 (S1-50) at the render depth: from the converter, after it is taken —
    /// the kept one.
    fn icc_alternate_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                converter.spent().icc_alternate.get(d).copied().unwrap_or(0)
            }
            None => self.icc_alternate,
        }
    }

    /// Count of kind C11 (S1-50 landing 8; `/UseBlackPtComp`) at the depth of the render.
    fn bpc_key_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                converter.spent().bpc_key.get(d).copied().unwrap_or(0)
            }
            None => self.bpc_key,
        }
    }

    /// Count of kind C12 (S1-50 landing 8; ISO 18619) at the depth of the render.
    fn bpc_iso_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().bpc_iso.get(d).copied().unwrap_or(0)
            }
            None => self.bpc_iso,
        }
    }

    /// Count of kind C10 (S1-50; ISO 32000-2 §11.7.2) at the depth of the render.
    fn group_cie_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().group_cie.get(d).copied().unwrap_or(0)
            }
            None => self.group_cie,
        }
    }

    /// The colour conversion records of the page: warnings, gs complaints, not-ready kinds.
    pub(crate) fn take_notes(&mut self) -> Notes {
        self.color = self.color_spent();
        self.names = self.names_spent();
        self.icc_alternate = self.icc_alternate_spent();
        self.group_cie = self.group_cie_spent();
        self.bpc_iso = self.bpc_iso_spent();
        self.bpc_key = self.bpc_key_spent();
        self.converter
            .take()
            .map(Converter::finish)
            .unwrap_or_default()
    }

    /// The CMYK equivalents of the named planes `planes` (brief S1-16, R10) — after the pass,
    /// before the converter is taken off ([`Device::take_notes`]): a failure of an equivalent is
    /// written as a complaint, a not-ready alternate kind — as not-ready (`R5+`, the space flag of
    /// the first registration), and without a 'draft' it is a page refusal (R11); such a plane has
    /// no equivalent.
    pub(crate) fn equivalents(&mut self, planes: &ifpdf_color::Planes) -> Result<(), Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(());
        };
        let mut equivalents = Vec::with_capacity(planes.named());
        for plane in 0..planes.named() {
            let failed = match converter.equivalent_cmyk(plane)? {
                Equivalent::Frac(frac) => {
                    equivalents.push(Some(frac));
                    continue;
                }
                // A tint function with fewer results: the plate stays without an equivalent, its
                // note is drawn, never a refusal (brief S1-172, D3).
                Equivalent::Free | Equivalent::Drawn => {
                    equivalents.push(None);
                    continue;
                }
                Equivalent::Unready => {
                    let feature = planes
                        .first(plane)
                        .map_or(Feature::Separation, |first| space_feature(&first.space));
                    self.unready.insert(feature);
                    true
                }
                Equivalent::Refused => false,
            };
            equivalents.push(None);
            // The process ones (0…3) always have an equivalent; a spot colourant — `spots()[plane −
            // 4]`.
            let name = plane
                .checked_sub(4)
                .and_then(|spot| planes.spots().get(spot))
                .map_or_else(String::new, |name| {
                    name.as_bytes().escape_ascii().to_string()
                });
            self.equivalent_kinds.push((
                failed,
                format!("colourant {name}: CMYK equivalent is not computed"),
            ));
        }
        self.equivalents = equivalents;
        Ok(())
    }

    /// The flags of the spaces whose colour conversion is a not-ready kind (`R5+`).
    pub(crate) fn unready(&self) -> Features {
        self.unready.clone()
    }

    /// The end of the page's run: open implicit groups close (brief S1-85, R3) and the
    /// watch's glyphs of their shows go, then the run's error.
    pub(crate) fn take_error(&mut self) -> Option<Error> {
        self.fs_close_all();
        self.fs_seen_drop();
        self.error.take()
    }

    pub(crate) fn unexpected(&self) -> Features {
        self.unexpected.clone()
    }

    /// There was a path with a point beyond ±2²³ pixels.
    pub(crate) fn far(&self) -> bool {
        self.far
    }

    /// A point beyond ±2²³ pixels (a shading, brief S1-19, R13).
    pub(crate) fn mark_far(&mut self) {
        self.far = true;
    }

    pub(crate) fn frame(&self) -> &Frame {
        &self.frame
    }

    pub(crate) fn draft(&self) -> bool {
        self.draft
    }

    /// The memory estimate now: the planes, the clip cache, the mesh cache (S1-19 R13).
    pub(crate) fn memory_now(&self) -> u64 {
        self.planes_memory
            .saturating_add(self.cache.memory())
            .saturating_add(self.shading.memory())
            .saturating_add(self.base.memory())
            .saturating_add(self.compose.as_ref().map_or(0, |c| c.work.memory))
            .saturating_add(self.text.as_ref().map_or(0, text::Text::held))
            .saturating_add(self.sample_memory)
            .saturating_add(self.images.cache_memory())
    }

    /// The limits of one fill or region: the remainder of the page's work and memory.
    pub(crate) fn raster_limits(&self) -> ifpdf_raster::Limits {
        ifpdf_raster::Limits {
            edges: self.limits.edges,
            records: self.limits.records,
            work: self.limits.work.saturating_sub(self.spent.work),
            memory: self.limits.memory.saturating_sub(self.memory_now()),
        }
    }

    /// A rasterizer refusal — in the numbers of the page.
    pub(crate) fn raster_error(&self, error: ifpdf_raster::Error) -> Error {
        let ifpdf_raster::Error::Limit { what, need, .. } = error;
        match what {
            "work" => Error::Limit {
                what,
                need: self.spent.work.saturating_add(need),
                limit: self.limits.work,
            },
            "memory" => Error::Limit {
                what,
                need: self.memory_now().saturating_add(need),
                limit: self.limits.memory,
            },
            "edges" => Error::Limit {
                what,
                need,
                limit: self.limits.edges as u64,
            },
            _ => Error::Limit {
                what,
                need,
                limit: self.limits.records,
            },
        }
    }

    /// The work of a fill or region — into the page's count.
    pub(crate) fn account(&mut self, work: &Work) -> Result<(), Error> {
        self.spent.edges = self.spent.edges.max(work.edges);
        self.spent.records = self.spent.records.max(work.records);
        self.spent.work = self.spent.work.saturating_add(work.total());
        let memory = self.memory_now().saturating_add(work.memory);
        self.spent.memory = self.spent.memory.max(memory);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        Ok(())
    }

    /// The clip region of a node: from the nearest ancestor in the cache or from the page clip down
    /// the chain, without recursion; each computed node goes into the cache.
    pub(crate) fn area(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        self.area_on(node, None)
    }

    /// The clip region of a node above the base `base` instead of the device base — the whole
    /// chain, bypassing the cache (the cell frame of a tiling pattern without a pattern drawing
    /// region, S3 of the diff review of part 3).
    pub(crate) fn area_over(
        &mut self,
        node: &Arc<Clip>,
        base: Arc<Area>,
    ) -> Result<Arc<Area>, Error> {
        self.area_on(node, Some(base))
    }

    fn area_on(&mut self, node: &Arc<Clip>, over: Option<Arc<Area>>) -> Result<Arc<Area>, Error> {
        let cached = over.is_none();
        let base = over.unwrap_or_else(|| Arc::clone(&self.base));
        let mut chain: Vec<Arc<Clip>> = Vec::new();
        let mut current = Arc::clone(node);
        let mut area = loop {
            if let Clip::Page = *current {
                break Arc::clone(&base);
            }
            if cached && let Some(area) = self.cache.get(&current) {
                break area;
            }
            let parent = match current.parent() {
                Some(parent) => Arc::clone(parent),
                None => break Arc::clone(&base),
            };
            chain.push(current);
            current = parent;
        };
        while let Some(node) = chain.pop() {
            area = match &*node {
                Clip::Path {
                    path,
                    ctm,
                    rule,
                    flatness,
                    ..
                } => {
                    let raster = raster_path(&path.segments, ctm.gs, self.offset);
                    self.far |= raster.beyond_fixed();
                    let limits = self.raster_limits();
                    let rule = raster_rule(*rule);
                    let result = clip(&area, &raster, rule, *flatness, &self.frame, &limits)
                        .map_err(|e| self.raster_error(e))?;
                    match result {
                        Some((next, work)) => {
                            self.account(&work)?;
                            Arc::new(next)
                        }
                        // No path and no current point — the clip does not change (G10).
                        None => area,
                    }
                }
                // A text clip (brief S1-18, R9).
                Clip::Text {
                    glyphs,
                    flatness,
                    implicit,
                    ..
                } => Arc::new(self.text_clip_area(&area, glyphs, *flatness, *implicit)?),
                Clip::Page => Arc::clone(&base),
            };
            if cached {
                self.cache.insert(node, Arc::clone(&area));
            }
            self.spent.memory = self.spent.memory.max(self.memory_now());
        }
        Ok(area)
    }

    /// A fill of the path `path` by the rule `rule` in the state `state` with the values and the
    /// mask `ink`, `mask`.
    fn fill(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let runs = self.fill_runs(path, rule, state)?;
        if runs.is_empty() {
            return Ok(());
        }
        if self.composing() {
            let result = self.compose_marks(runs, state);
            // The list R4 — of this fill only, and when there was no painting (a glyph collection).
            self.twice = Vec::new();
            return result;
        }
        self.put_runs(&runs)
    }

    /// The fill set of a path under the clip of the drawing moment, with the work count.
    fn fill_runs(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        self.twice = Vec::new();
        let area = self.area(&state.clip)?;
        let area = self.glyph_cut(area);
        if area.is_empty() {
            return Ok(Runs::default());
        }
        let raster = raster_path(&path.segments, state.ctm.gs, self.offset);
        self.far |= raster.beyond_fixed();
        let limits = self.raster_limits();
        // The fill variant — by the object's state in the compositor (a measurement of step 5v), by
        // the rule of the device and the page without transparency, as for a stroke (S1-71 P2a,
        // diff review); a Type 3 glyph with a cache is rasterized without transparency.
        let composed = self.composing() && !self.glyph_collecting();
        let fill = Fill {
            rule: raster_rule(rule),
            coverage: Coverage::AnyPart,
            variant: if composed {
                let op = if self.in_fill_stroke {
                    compose::Op::FillOfB
                } else {
                    compose::Op::Fill
                };
                self.paint_variant(state, op)
            } else {
                ifpdf_raster::Variant::Opaque
            },
            flatness: state.flatness,
            clip: &area,
            frame: &self.frame,
            limits: &limits,
        };
        // The gs mode (brief S1-39, R4): the pixels of double painting — as a list. The `B` parts
        // are outside R4 (the record [`compose::Part::double`]): they have no list.
        let listed = composed && self.gs_mode() && !self.rollback.gs_single_paint;
        let (runs, work) = if listed && !self.in_fill_stroke {
            let (runs, work, twice) =
                ifpdf_raster::fill_twice(&raster, &fill).map_err(|e| self.raster_error(e))?;
            self.twice = twice;
            (runs, work)
        } else {
            ifpdf_raster::fill(&raster, &fill).map_err(|e| self.raster_error(e))?
        };
        self.account(&work)?;
        self.double = if composed { work.double } else { 0 };
        Ok(runs)
    }

    /// The painting of a set with the current values and the mask: fill, text ([`Painter`]).
    pub(crate) fn put_runs(&mut self, runs: &Runs) -> Result<(), Error> {
        self.painter().put(runs)
    }

    /// The painting by the device fields ([`Painter`]).
    pub(crate) fn painter(&mut self) -> Painter<'_> {
        Painter {
            target: &mut self.target,
            values: &self.ink.values,
            mask: &self.mask,
            pixels: &mut self.spent.pixels,
            limit: self.limits.pixels,
        }
    }

    /// The 'smooth colour' mask to hand out: the rows of the pass (S1-75 P4c, E2).
    pub(crate) fn take_smooth(&mut self) -> Option<crate::SmoothMask> {
        let sources = match &mut self.target {
            Target::Band(band) => band.take_smooth(),
            Target::Bands(bands) => {
                let mut joined: Option<Vec<Option<crate::Smooth>>> = None;
                for band in bands.iter_mut() {
                    let part = band.take_smooth()?;
                    match joined.as_mut() {
                        Some(all) => all.extend(part),
                        None => joined = Some(part),
                    }
                }
                joined
            }
            Target::List(_) | Target::Record(_) => None,
        };
        sources.map(|sources| crate::SmoothMask {
            width: self.width,
            height: self.rows.end - self.rows.start,
            sources,
        })
    }

    /// The work of the bands of this pass (R2, R4).
    pub(crate) fn bands(&self) -> crate::BandWork {
        self.list.bands
    }

    /// The pipe of the bands of the fill list; `None` — a write at once into the page band.
    pub(crate) fn pipe(&self) -> Option<Arc<Pipeline>> {
        match &self.target {
            Target::List(sink) => Some(Arc::clone(sink.pipe())),
            _ => None,
        }
    }

    /// The end of phase A of the fill list: the page composition — the last command, the windows —
    /// to the bands (before [`Pipeline::close`]).
    pub(crate) fn seal(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            self.list.sealed = compose.seal().err();
        }
        if let Some(compose) = self.compose.as_mut() {
            compose.flush();
        }
        if let Target::List(sink) = &mut self.target {
            sink.flush();
            sink.pipe()
                .settle(self.spent.pixels <= crate::list::CHEAP_PIXELS);
        }
    }

    /// The bands after phase B: the counters of the band compositor — into the work of A (additive,
    /// R4), the band error — as the device error (earlier than the error of A: A got farther than
    /// it).
    pub(crate) fn collect(&mut self, pipe: &Pipeline) -> Option<Error> {
        let (jobs, error) = pipe.finish();
        let mut bands = Vec::with_capacity(jobs.len());
        for job in jobs {
            let (band, replay) = job.into_parts();
            if let Some(replay) = replay {
                let own = &mut self.list.bands;
                own.pixels = own.pixels.saturating_add(replay.work.pixels);
                own.touched = own.touched.saturating_add(replay.work.touched);
                for (x, y) in own.gs_differs.iter_mut().zip(replay.work.gs_differs) {
                    *x = x.saturating_add(y);
                }
                own.luminosity_differs = own
                    .luminosity_differs
                    .saturating_add(replay.work.luminosity_differs);
                if let Some(compose) = self.compose.as_mut() {
                    let (a, b) = (&mut compose.work, &replay.work);
                    a.pixels = a
                        .pixels
                        .saturating_add(b.pixels.saturating_sub(replay.finish_pixels));
                    a.touched = a.touched.saturating_add(b.touched);
                    for (x, y) in a.gs_differs.iter_mut().zip(b.gs_differs) {
                        *x = x.saturating_add(y);
                    }
                    a.luminosity_differs =
                        a.luminosity_differs.saturating_add(b.luminosity_differs);
                    a.peak = a.peak.saturating_add(b.peak);
                }
                self.list.failed |= replay.failed;
                self.list.finish_pixels =
                    self.list.finish_pixels.saturating_add(replay.finish_pixels);
                self.list.planes.push(replay.planes);
            }
            bands.push(band);
        }
        // The work of the bands of the past passes (R2): the result of the pass — the result of the
        // page.
        if let Some(compose) = self.compose.as_mut() {
            let (a, carry) = (&mut compose.work, &self.carry);
            a.pixels = a.pixels.saturating_add(carry.pixels);
            a.touched = a.touched.saturating_add(carry.touched);
            for (x, y) in a.gs_differs.iter_mut().zip(carry.gs_differs) {
                *x = x.saturating_add(y);
            }
            a.luminosity_differs = a
                .luminosity_differs
                .saturating_add(carry.luminosity_differs);
        }
        self.target = Target::Bands(bands);
        error
    }

    /// The compositor plates into a band (output in place, R4): the free-slot spot colourant of the
    /// 16-bit buffer (`Device::new`) — the shared buffer.
    fn adopt(&self, band: &mut Band, planes: compose::Planes) -> Option<Samples> {
        match planes {
            compose::Planes::U8(planes) => {
                band.adopt_u8(&mut planes.into_iter());
                None
            }
            compose::Planes::U16(mut planes) => {
                let free = if planes.len() > band.planes() && self.free > 0 && !self.shared {
                    planes.pop().map(Samples::U16)
                } else {
                    None
                };
                band.adopt_u16(&mut planes.into_iter());
                free
            }
        }
    }

    /// The plates: an unpainted plane — zeros.
    pub(crate) fn finish(mut self) -> Result<(Plates, Spent), Error> {
        let mut spent = self.spent();
        if let Some(error) = self.list.sealed.take() {
            return Err(error);
        }
        let mut page_planes = None;
        if let Some(compose) = self.compose.take() {
            spent.image_drawn_close = compose.image_drawn_close;
            // Output in place (R4): the planes of the page buffer — the plates.
            let (planes, work) = compose.finish()?;
            // The peak with the output (the conversion of the page buffer in `finish`).
            spent.memory = spent.memory.max(
                self.memory_now()
                    .saturating_add(work.peak)
                    .saturating_add(spent.color.memory),
            );
            spent.pixels = self
                .spent
                .pixels
                .saturating_add(work.pixels)
                .saturating_add(self.list.finish_pixels);
            spent.masks = work.masks;
            spent.touched = work.touched;
            spent.compose_gs_differs = work.gs_differs;
            // S1-50 C8b: points where the non-separable modes by ISO 32000-2 §11.3.5.3 and by
            // the gs integer rule differ.
            if let Some(slot) = spent
                .color_gs_differs
                .get_mut(ifpdf_color::ColorKind::Luminosity.index())
            {
                *slot = work.luminosity_differs;
            }
            page_planes = Some(planes);
        }
        let target = std::mem::replace(&mut self.target, Target::Bands(Vec::new()));
        let (planes, shared) = match target {
            Target::Band(mut band) => {
                let free_places = page_planes.and_then(|planes| self.adopt(&mut band, planes));
                let (planes, shared) = band.finish(self.shared, &self.equivalents)?;
                (planes, shared.or(free_places))
            }
            Target::Bands(bands) => {
                let mut list = std::mem::take(&mut self.list.planes).into_iter();
                let mut parts = Vec::with_capacity(bands.len());
                for mut band in bands {
                    let mut free_places = None;
                    if page_planes.is_some()
                        && let Some(Some(planes)) = list.next()
                    {
                        free_places = self.adopt(&mut band, planes?);
                    }
                    let mut part = band.part(self.shared, &self.equivalents);
                    part.or_free(free_places);
                    parts.push(part);
                }
                let joined = crate::band::join(parts, self.list.threads)?;
                if self.list.failed {
                    return Err(Error::Pdf(ifpdf_model::Error::new(
                        ifpdf_model::ErrorKind::Unsupported,
                        "compositor: the lcms link of the group buffer failed".to_string(),
                    )));
                }
                joined
            }
            Target::List(_) | Target::Record(_) => {
                return Err(Error::Pdf(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Unsupported,
                    "paint list: bands are not assembled".to_string(),
                )));
            }
        };
        Ok((
            Plates {
                width: self.width,
                height: self.rows.end - self.rows.start,
                bits: self.bits,
                planes,
                capacity: self.capacity,
                free: self.free,
                shared,
            },
            spent,
        ))
    }

    /// S7: the exact number of the Indexed index for `sc`/`scn` (the fill colour) and `SC`/`SCN`
    /// (the stroke colour) — if the index by the standard from the token and from the gs parse
    /// float (the colour components) differ. The key — the `set_by` of the colour: it survives
    /// `q`/`Q`.
    fn remember_index(&mut self, op: &Operator<'_>, color: &Color<'_>) {
        let (ColorSpace::Indexed { hival, .. }, Some(Object::Real(real)), Some(span), Some(&gs)) = (
            &*color.space,
            op.operands.first(),
            color.set_by,
            color.components.first(),
        ) else {
            return;
        };
        let exact = real.value();
        if indexed_index(exact, *hival) != indexed_index(gs, *hival)
            && self.exact_index.len() < EXACT_INDICES
        {
            self.exact_index.insert(span, exact);
        }
    }

    /// The colour conversion of the fill (brief S1-15, R2): the values and the mask of the drawn
    /// ones — into `ink`, `mask`; `Ok(false)` — nothing to draw (nothing, a 'draft' cancel, a gs
    /// complaint or a not-ready kind — their list after the pass).
    pub(crate) fn color(&mut self, state: &GState<'_>) -> Result<bool, Error> {
        let color = &state.fill;
        if let ColorSpace::Pattern { .. } = &*color.space {
            // A tiling pattern for text and stencil goes by region collection (brief S1-49, part
            // 3), a shading pattern for text — by the glyph region (brief S1-73 P2, T1); here —
            // bypassing them (a stencil, a glyph `d1`): the guard — a refusal, not a silent skip.
            match color.pattern.as_ref() {
                Some(p) if p.tiling => self.refuse_tiling(TILING_TEXT_MASK),
                Some(p) if p.shading.is_some() => {
                    self.refuse_pattern_aside(Feature::ShadingPattern)
                }
                _ => {
                    self.unexpected.insert(space_feature(&color.space));
                }
            }
            return Ok(false);
        }
        let Some(converter) = self.converter.as_mut() else {
            return Ok(false);
        };
        let exact = exact_of(&self.exact_index, color);
        match converter.paint_exact(color, exact, state, Op::Fill, &mut self.ink)? {
            Painted::Ink => {}
            Painted::Nothing | Painted::Cancelled | Painted::Refused => return Ok(false),
            Painted::Unready => {
                self.unready.insert(space_feature(&color.space));
                return Ok(false);
            }
        }
        let mut any = false;
        for (plane, slot) in self.mask.iter_mut().enumerate() {
            *slot = self.ink.is_drawn(plane);
            any |= *slot;
        }
        Ok(any)
    }

    fn fail(&mut self, error: Error) -> Flow {
        self.error = Some(error);
        Flow::Stop
    }

    /// A refusal to draw with a tiling pattern of the kind `kind` (the label [`TILING_LATER`]),
    /// once per kind.
    pub(crate) fn refuse_tiling(&mut self, kind: &str) {
        let refused = &mut self.shading.refused;
        if !refused
            .iter()
            .any(|r| r.task == TILING_LATER && r.kind == kind)
        {
            refused.push(crate::census::Refused {
                task: TILING_LATER,
                feature: Feature::TilingColored,
                kind: kind.into(),
            });
        }
    }

    /// A refusal to draw with a pattern bypassing the region (brief S1-73 P2, T1, guard): a shading
    /// pattern in [`Device::color`] (an `ImageMask` stencil, a glyph `d1`) and a pattern colour in
    /// the stroke colour conversion; the label [`stroke::TEXT_STROKE_SHADING`], once per flag.
    pub(crate) fn refuse_pattern_aside(&mut self, feature: Feature) {
        let refused = &mut self.shading.refused;
        if !refused
            .iter()
            .any(|r| r.task == stroke::TEXT_STROKE_SHADING && r.feature == feature)
        {
            refused.push(crate::census::Refused {
                task: stroke::TEXT_STROKE_SHADING,
                feature,
                kind: PATTERN_ASIDE.into(),
            });
        }
    }

    /// A fill of a path with a tiling pattern (brief S1-49, part 3, rule 1): the fill set (path ∩
    /// clip) — into the queue before the interpreter's tiles.
    fn tiling_fill(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let id = fill_pattern(state);
        let runs = self.fill_runs(path, rule, state)?;
        self.tiling_region(false, id, runs, state);
        Ok(())
    }
}

impl Device<'_> {
    /// S1-154 P1 D1: the values of a paint written straight to the 16-bit plates of a page that
    /// are the screen input of `tiffsep1` (`Options::screen`, no compositor) as `screen` maps
    /// them, 8-bit samples by [`ifpdf_color::quant::eight`] as the 8-bit plates write them, a
    /// gated 8-bit plate byte as its code (S1-166 P2, D2); the values themselves elsewhere. The
    /// band maps the fills, strokes, glyphs, shadings and tiling cells itself; images and stencil
    /// masks come here.
    pub(crate) fn plate_screen(&self, values: &mut [u16], screen: compose::ScreenValue) {
        if self.screen {
            for v in values {
                *v = screen.of(*v, ifpdf_color::quant::eight);
            }
        }
    }

    /// The paints of the page go to the screen input of a 1-bit device: the 16-bit plates
    /// themselves or the buffer of a gray device (`Options::screen`; brief S1-154 P1, D1).
    pub(crate) fn screen_input(&self) -> bool {
        self.screen || self.compose.as_ref().is_some_and(|c| c.screen_input())
    }

    /// A stroke of a path under the compositor: with a tiling pattern — by a region before the
    /// tiles (brief S1-49, part 3), with a shading pattern — by a shading object (brief S1-73 P2,
    /// T4), otherwise — by a compositor object.
    fn compose_path_stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if tiling_color(&state.stroke) {
            Device::stroke(self, path, state)
        } else if let Some(pattern) = stroke::shading_pattern(state) {
            let in_b = self.in_fill_stroke;
            self.compose_stroke_shading(path, state, &pattern, in_b)
        } else {
            self.compose_path(path, None, true, state)
        }
    }
}

/// The label of a refusal to draw with a tiling pattern that part 3 of S1-49 does not do yet.
pub(crate) const TILING_LATER: &str = "R9 tiling";
/// A refusal kind (guard): a fill of text or stencil with a tiling pattern bypassing the region
/// collection (`Tr` 2, 6 the interpreter divides into a fill and a stroke).
const TILING_TEXT_MASK: &str = "fill of text or a stencil mask with a tiling pattern";
/// A refusal kind: an `ImageMask` with `/Interpolate` with a tiling pattern (the coverage by the
/// filter — fractions of a pixel; the gs rule is not measured).
pub(crate) const TILING_STENCIL_INTERPOLATE: &str =
    "ImageMask with /Interpolate painted with a tiling pattern";

/// The colour is a tiling pattern.
pub(crate) fn tiling_color(color: &Color<'_>) -> bool {
    matches!(&*color.space, ColorSpace::Pattern { .. })
        && color.pattern.as_ref().is_some_and(|p| p.tiling)
}

/// The pattern object of the fill colour: the region key in the tile queue.
pub(crate) fn fill_pattern(state: &GState<'_>) -> Option<ifpdf_model::ObjId> {
    state.fill.pattern.as_ref().and_then(|p| p.id)
}

/// A fill with a type 2 pattern colour (brief S1-19, R4).
fn shading_fill(state: &GState<'_>) -> bool {
    shading_fill_pattern(state).is_some()
}

/// The shading pattern of the fill colour, if there is one.
pub(crate) fn shading_fill_pattern<'a>(
    state: &GState<'a>,
) -> Option<Arc<ifpdf_content::PatternRef<'a>>> {
    match &*state.fill.space {
        ColorSpace::Pattern { .. } => state
            .fill
            .pattern
            .as_ref()
            .filter(|p| p.shading.is_some())
            .cloned(),
        _ => None,
    }
}

/// A refusal kind of the pattern guard (brief S1-73 P2, T1): a pattern that reached the colour
/// conversion bypassing the drawing region; drawing a stencil and a glyph `d1` with a pattern — a
/// queue line.
const PATTERN_ASIDE: &str = "pattern outside the drawing area: stencil mask or d1 glyph";

impl Device<'_> {
    /// A paint event; `late` — the late stroke of an open implicit group (brief S1-85, R3).
    fn paint_event(&mut self, paint: &Paint<'_>, late: bool) -> Flow {
        // A drawing is a colour event: the count of the S1-50 kinds — by the event (brief S1-50,
        // 'Count — by the colour event').
        if let Some(converter) = self.converter.as_mut() {
            converter.event();
            // The kind of the object for the colour keys (brief S1-78-P3, item 1, item 5).
            converter.set_kind(Some(match &paint.kind {
                _ if self.glyph_scopes > 0 => ifpdf_color::Kind::Text,
                PaintKind::Text { .. } => ifpdf_color::Kind::Text,
                PaintKind::Image(_) => ifpdf_color::Kind::Image,
                PaintKind::Path { .. } | PaintKind::Shading { .. } => ifpdf_color::Kind::Vector,
            }));
            converter.set_black_point(paint.state.black_point);
        }
        if paint.visible {
            // The stroke recognizer memory (brief S1-24, R8): fill, image, text.
            self.strokes.mark(&paint.kind);
        }
        match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                if !paint.visible {
                    return Flow::Continue;
                }
                // The late stroke of an open implicit group (brief S1-85, R3).
                if late && fill.is_none() && *stroke {
                    return match self.compose_late_stroke(path, paint.state) {
                        Ok(()) => Flow::Continue,
                        Err(error) => self.fail(error),
                    };
                }
                // A path with a stroke under the compositor (step 5v): the stroke is one object,
                // `B` and `b` — the implicit group of ISO 32000-1 §11.7.4.4.
                if *stroke && self.composing() {
                    // A fill with a type 2 pattern colour (step 5g): without an implicit group
                    // (`ca` = `CA` = 1, Normal, no mask) — the shading, then the stroke as its own
                    // object; in a group — a kind without a model. The stroke is rasterized as a
                    // part of `B` (brief S1-39, R1; `research/27` §17.1: there is no group — both
                    // parts lack the flag 'transparent painting', also at `OP`); the rollback — a
                    // single `S`.
                    if let Some(rule) = fill
                        && shading_fill(paint.state)
                    {
                        let state = paint.state;
                        if compose::fill_stroke_grouped(state) {
                            // The implicit group of the solid `B` with a shading part (brief
                            // S1-85, R1, R2); a tiling stroke paints at its cell (R3).
                            let fill_pattern = state.fill.pattern.clone();
                            let stroke_pattern = stroke::shading_pattern(state);
                            let stroke_by = match stroke_pattern.as_deref() {
                                _ if tiling_color(&state.stroke) => stroke::By::Tiling,
                                Some(pattern) => stroke::By::Shading(pattern),
                                None => stroke::By::Solid,
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                state,
                                fill_pattern
                                    .as_deref()
                                    .map_or(stroke::By::Solid, stroke::By::Shading),
                                stroke_by,
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match &state.fill.pattern {
                            Some(pattern) => {
                                let pattern = Arc::clone(pattern);
                                crate::shading::pattern_fill(self, path, *rule, state, &pattern)
                            }
                            None => Ok(()),
                        };
                        let result = result.and_then(|()| {
                            self.in_fill_stroke = !self.rollback.pattern_b_stroke_alone;
                            let stroke = self.compose_path_stroke(path, state);
                            self.in_fill_stroke = false;
                            stroke
                        });
                        return match result {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    // A stroke with a shading pattern (brief S1-73 P2, T4, T5): the fill — a
                    // compositor object, the stroke — a shading object on the stroke region; `B`,
                    // `b` under transparency (the implicit group §11.7.4.4) — a kind without a
                    // model.
                    if let Some(pattern) = stroke::shading_pattern(paint.state) {
                        let state = paint.state;
                        if let Some(rule) = fill
                            && compose::fill_stroke_grouped(state)
                        {
                            // The implicit group of the solid `B` with a shading stroke (brief
                            // S1-85, R1, R2); a tiling fill paints at its cell (R3).
                            let fill_by = if tiling_color(&state.fill) {
                                stroke::By::Tiling
                            } else {
                                stroke::By::Solid
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                state,
                                fill_by,
                                stroke::By::Shading(&pattern),
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match fill {
                            Some(rule) => self.compose_path(path, Some(*rule), false, state),
                            None => Ok(()),
                        };
                        let in_b = fill.is_some() && !self.rollback.pattern_b_stroke_alone;
                        let result = result.and_then(|()| {
                            self.compose_stroke_shading(path, state, &pattern, in_b)
                        });
                        return match result {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    // A stroke with a tiling pattern (brief S1-49, part 3): the fill — a compositor
                    // object, the stroke — a region before the tiles; `B`, `b` under transparency
                    // (the implicit group §11.7.4.4) — a kind without a model.
                    if tiling_color(&paint.state.stroke) {
                        // The implicit group with a tiling stroke, open until its cell (brief
                        // S1-85, R1–R3).
                        if let Some(rule) = fill
                            && compose::fill_stroke_grouped(paint.state)
                        {
                            let fill_by = if tiling_color(&paint.state.fill) {
                                stroke::By::Tiling
                            } else {
                                stroke::By::Solid
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                paint.state,
                                fill_by,
                                stroke::By::Tiling,
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match fill {
                            Some(rule) => self.compose_path(path, Some(*rule), false, paint.state),
                            None => Ok(()),
                        };
                        return match result.and_then(|()| Device::stroke(self, path, paint.state)) {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    return match self.compose_path(path, *fill, *stroke, paint.state) {
                        Ok(()) => Flow::Continue,
                        Err(error) => self.fail(error),
                    };
                }
                // `B`, `b`: a fill, then a stroke — two drawings, each with its own colour and flag
                // (brief S1-15, R2; S1-24, R11).
                if let Some(rule) = fill {
                    // A type 2 pattern colour (brief S1-19, R4); in the compositor — step 5g of
                    // S1-20.
                    if let Some(pattern) = &paint.state.fill.pattern
                        && shading_fill(paint.state)
                    {
                        let pattern = Arc::clone(pattern);
                        if let Err(error) =
                            crate::shading::pattern_fill(self, path, *rule, paint.state, &pattern)
                        {
                            return self.fail(error);
                        }
                    } else if tiling_color(&paint.state.fill) {
                        // Under transparency the group a late stroke may follow (brief S1-85,
                        // R1, R3): the frame of the solid `B`; the mask's group holds the
                        // stroke too (the frame and a pixel's margin of the stroke edge).
                        if self.composing() && compose::fill_stroke_grouped(paint.state) {
                            let frame = stroke::fill_stroke_frame(
                                path,
                                paint.state,
                                self.width,
                                self.height,
                            );
                            let drawn = compose::grown(&frame, 2, self.width, self.height);
                            self.fs_next = Some(compose::FsSpec::of(paint.state, frame, drawn));
                        }
                        let filled = self.tiling_fill(path, *rule, paint.state);
                        self.fs_next = None;
                        if let Err(error) = filled {
                            return self.fail(error);
                        }
                    } else {
                        match self.color(paint.state) {
                            Ok(true) => {
                                if let Err(error) = Device::fill(self, path, *rule, paint.state) {
                                    return self.fail(error);
                                }
                            }
                            Ok(false) => {}
                            Err(error) => return self.fail(error),
                        }
                    }
                }
                if *stroke && let Err(error) = Device::stroke(self, path, paint.state) {
                    return self.fail(error);
                }
                Flow::Continue
            }
            PaintKind::Text { font, glyphs } => match self.paint_text(paint, font, glyphs) {
                Ok(()) => Flow::Continue,
                Err(error) => self.fail(error),
            },
            PaintKind::Image(image) => {
                if !paint.visible {
                    return Flow::Continue;
                }
                match crate::image::draw(self, paint, image) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                }
            }
            PaintKind::Shading { shading, space } => {
                if !paint.visible {
                    return Flow::Continue;
                }
                match crate::shading::sh(self, paint, shading, space) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                }
            }
        }
    }

    fn enter_event(&mut self, scope: &Scope<'_>) -> Flow {
        // A pattern tile (brief S1-49, part 3): the base and the tile offset.
        if let Scope::Pattern { tile: Some(_), .. } = scope {
            self.tile_enter();
        }
        // A stroke in a Type 3 glyph — its own rule of a thin non-zero (S1-24): the depth is the
        // stroke's; the exit — also after skipping the region.
        if let Scope::Glyph { .. } = scope {
            self.strokes.enter_glyph();
            self.glyph_scopes += 1;
        }
        // The compositor (brief S1-20): groups and masks open at the region entry; the region is
        // open also when skipped — its exit closes what is open.
        let run = match self.compose_enter(scope) {
            Ok(run) => run,
            Err(error) => return self.fail(error),
        };
        if !run {
            return Flow::Skip;
        }
        // A soft mask without the compositor (16 bit, 'draft'): the content of the mask group does
        // not go to the plates (diff review of step 4, item 1).
        if matches!(scope, Scope::SoftMask { .. }) && !self.composing() {
            return Flow::Skip;
        }
        // A Type 3 glyph (brief S1-18, R10): in mode 3 — a skip.
        if let Scope::Glyph { render, .. } = scope {
            return if self.enter_glyph(*render) {
                Flow::Continue
            } else {
                Flow::Skip
            };
        }
        if !self.draft {
            return Flow::Continue;
        }
        // 'Draft': a pattern cell without device tiles — a not-ready drawing (R10); the tiles of
        // the ready kinds are drawn (brief S1-49, part 3), the not-ready ones are refused before
        // the cell (`refuse_tiling`). Soft masks are drawn by the compositor (brief S1-20).
        match scope {
            Scope::Pattern { tile: None, .. } => Flow::Skip,
            _ => Flow::Continue,
        }
    }

    fn leave_event(&mut self, scope: &Scope<'_>) {
        if let Scope::Glyph { .. } = scope {
            self.strokes.leave_glyph();
            self.glyph_scopes = self.glyph_scopes.saturating_sub(1);
            if let Err(error) = self.leave_glyph()
                && self.error.is_none()
            {
                self.error = Some(error);
            }
        }
        if self.error.is_none()
            && let Err(error) = self.compose_leave(scope)
        {
            self.error = Some(error);
        }
        if let Scope::Pattern { tile: Some(at), .. } = scope {
            self.tile_leave(at.index, at.count);
        }
    }
}

impl Sink for Device<'_> {
    /// `cs`, `CS` — the colourant registration event for the page's gray link (brief S1-15,
    /// measurement V1 of `measurements.md`): the equivalent of a spot colourant with an alternate
    /// gray builds it at the intent of the moment of setting, as the gs link cache.
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        self.fs_operator();
        if let Err(error) = self.compose_operator(op.name) {
            return self.fail(error);
        }
        if self
            .text_stroked
            .is_some_and(|(depth, ..)| depth == self.tilings_depth())
        {
            self.text_stroked = None;
        }
        // The end of a show (its operator event): the watch's glyphs of its paints go.
        if !self.fs_seen.is_empty() && self.fs_open.is_empty() {
            self.fs_seen_drop();
        }
        self.do_intent = (op.name == b"Do").then(|| ifpdf_color::intent_of(&op.state.intent));
        self.do_black_point = (op.name == b"Do").then_some(op.state.black_point);
        let space = match op.name {
            b"cs" => &op.state.fill.space,
            b"CS" => &op.state.stroke.space,
            // The Type 3 glyph cache frame (brief S1-18, R10).
            b"d1" => {
                return match self.glyph_d1(op.operands, op.state) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                };
            }
            b"sc" | b"scn" => {
                self.remember_index(op, &op.state.fill);
                return Flow::Continue;
            }
            b"SC" | b"SCN" => {
                self.remember_index(op, &op.state.stroke);
                return Flow::Continue;
            }
            _ => return Flow::Continue,
        };
        let Some(converter) = self.converter.as_mut() else {
            return Flow::Continue;
        };
        converter.set_black_point(op.state.black_point);
        match converter.register(space, ifpdf_color::intent_of(&op.state.intent)) {
            Ok(()) => Flow::Continue,
            Err(error) => self.fail(error.into()),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        // The open implicit group of a `B`, `b`, `Tr` 2, 6 with a tiling part (brief S1-85,
        // R3): this paint is its late stroke, or the group closes.
        let late = self.fs_paint();
        let flow = self.paint_event(paint, late);
        self.fs_paint_done();
        flow
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        self.fs_event();
        self.enter_event(scope)
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.fs_event();
        self.leave_event(scope);
    }

    fn tiles(&mut self, tiling: &ifpdf_content::Tiling<'_>) -> Option<usize> {
        if self.error.is_some() {
            return Some(0);
        }
        let depth = self.tilings_depth();
        let ours = self.fs_tiles();
        let count = self.tiles_begin(tiling);
        if ours {
            self.fs_tiles_begun(depth);
        }
        count
    }

    fn tiles_again(&mut self) -> Option<usize> {
        if self.error.is_some() {
            return None;
        }
        self.tiles_again_answer()
    }

    fn tile(&mut self, index: usize) -> Option<ifpdf_content::Tile> {
        self.tile_at(index)
    }

    /// The code width from the font program (brief S1-18, R7). The limit — a page error: the run
    /// stops at the next event. A model refusal for a hidden glyph — `None` without an error (the
    /// short repeated review, N2): the position does not shift.
    fn width(&mut self, font: &Arc<ifpdf_content::Font>, code: u32, hidden: bool) -> Option<f64> {
        let text = self.text.as_mut()?;
        match text.width(font, code) {
            Ok(width) => width,
            Err(Error::Pdf(_)) if hidden => None,
            Err(error) => {
                self.error.get_or_insert(error);
                None
            }
        }
    }

    /// FontMatrix·(1, 0) of a Type 1 or CFF program for the width of the gs chain (`research/25`
    /// §13). A font refusal — `None`: the drawing handles it.
    fn font_matrix(&mut self, font: &Arc<ifpdf_content::Font>) -> Option<[f32; 2]> {
        self.text.as_mut()?.font_matrix(font)
    }

    /// FontMatrix·(1, 0) of the Type 1 substitute program of a non-embedded simple font for the
    /// program width of the gs chain (brief S1-168, D8).
    fn substitute_type1(&mut self, font: &Arc<ifpdf_content::Font>) -> Option<[f32; 2]> {
        self.text.as_mut()?.substitute_type1(font)
    }

    /// The FontMatrix of a CIDFontType0 glyph for the `/W` width of the gs chain (`research/25`
    /// §25.1). A font refusal — `None`: the drawing handles it.
    fn cid_matrix(&mut self, font: &Arc<ifpdf_content::Font>, code: u32) -> Option<[f32; 4]> {
        self.text.as_mut()?.cid_matrix(font, code)
    }

    /// The marked box of own appearance text (S1-171 P2): the device's glyph images in the
    /// measuring space, with a font memory of their own.
    fn marked(
        &mut self,
        font: &Arc<ifpdf_content::Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Option<[f64; 4]> {
        self.marks.marked(font, glyphs)
    }
}

/// An error creating the page's fonts — as a model error.
fn font_error(refusal: &ifpdf_font::Refusal) -> ifpdf_model::Error {
    ifpdf_model::Error::new(
        ifpdf_model::ErrorKind::Unsupported,
        format!("page fonts: {refusal}"),
    )
}

/// A plane of zeros; an OS refusal — the page's `memory` limit `limit`, not an abort (R11).
/// The device path from the interpreter's segments and the CTM of the drawing moment (§2), with the
/// tile offset of the pattern by a whole number of pixels `offset` (brief S1-49, part 3, rule 3).
pub(crate) fn raster_path(segments: &[Segment], ctm: [f32; 6], offset: (i32, i32)) -> Path {
    let mut path = Path::new(ctm).with_offset(offset.0, offset.1);
    for segment in segments {
        match *segment {
            Segment::Move(x, y) => path.move_to(x, y),
            Segment::Line(x, y) => path.line_to(x, y),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => path.curve_to(x1, y1, x2, y2, x3, y3),
            Segment::Rect(x, y, w, h) => path.rect(x, y, w, h),
            Segment::Close => path.close(),
        }
    }
    path
}

fn raster_rule(rule: FillRule) -> Rule {
    match rule {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    }
}

/// The space flag — for a not-ready kind of colour conversion and the guard, if the census did not
/// give it.
pub(crate) fn space_feature(space: &ColorSpace) -> Feature {
    match space {
        ColorSpace::DeviceGray => Feature::DeviceGray,
        ColorSpace::DeviceCMYK => Feature::DeviceCmyk,
        ColorSpace::DeviceRGB => Feature::DeviceRgb,
        ColorSpace::CalGray(_) => Feature::CalGray,
        ColorSpace::CalRGB(_) => Feature::CalRgb,
        ColorSpace::CalCMYK(_) => Feature::CalCmyk,
        ColorSpace::Lab(_) => Feature::Lab,
        ColorSpace::IccBased { .. } => Feature::IccBased,
        ColorSpace::Indexed { .. } => Feature::Indexed,
        ColorSpace::Pattern { .. } => Feature::TilingColored,
        ColorSpace::Separation { .. } => Feature::Separation,
        ColorSpace::DeviceN { .. } => Feature::DeviceN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of one 4 × 4 pt page with the content `content` and an Indexed `/IC` (base
    /// DeviceCMYK, 4 entries).
    fn indexed_page(content: &[u8]) -> Vec<u8> {
        page_of(4, content)
    }

    /// A file of one `side` × `side` pt page with the content `content` and an Indexed `/IC`.
    fn page_of(side: u32, content: &[u8]) -> Vec<u8> {
        let objects: [Vec<u8>; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {side} {side}] /Resources << \
                 /ColorSpace << /IC [/Indexed /DeviceCMYK 3 <00000000 40000000 80000000 \
                 c0000000>] >> >> /Contents 4 0 R >>"
            )
            .into_bytes(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content,
                b"\nendstream",
            ]
            .concat(),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        pdf
    }

    /// S7 for the stroke (the repeated review of part 4, item 2): `SC` with the token 2.4999999
    /// (exactly 2.5 in float — index 3) remembers the exact number, the index by it — 2; a whole
    /// fill index is not remembered. The stroke drawing — S1-24: it takes the number through
    /// [`exact_of`] of the stroke colour.
    #[test]
    fn stroke_index_from_lexeme() {
        let bytes = indexed_page(b"/IC CS 2.4999999 SC /IC cs 1 sc 0 0 1 1 re f");
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let options = Options::new(72);
        let layout = crate::geometry::layout(&page, &options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            &doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                device: layout.geometry.device,
            },
        )
        .unwrap()
        .value;
        let (census, _) = interpreter.inks_measured(&page);
        let limits = options.color.color();
        let planes = ifpdf_color::planes(&census.unwrap().inks, &limits).unwrap();
        let color = ifpdf_color::Options {
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let mut device = Device::new(
            &doc,
            &layout,
            &options,
            &planes,
            &color,
            None,
            false,
            false,
            &crate::Pass::default(),
        )
        .unwrap();
        interpreter.run_measured(&page, &mut device).0.unwrap();
        let exact: Vec<f64> = device.exact_index.values().copied().collect();
        assert_eq!(exact, [2.4999999]);
        assert_eq!(indexed_index(2.4999999, 3), 2);
        let float: f32 = "2.4999999".parse().unwrap();
        assert_eq!(indexed_index(f64::from(float), 3), 3);
    }

    /// The bands of the pass list (`None` — a write at once, without a list).
    fn list_spans(
        doc: &Document,
        page: &ifpdf_model::Page<'_>,
        options: &Options,
    ) -> Option<Vec<(i64, i64)>> {
        let layout = crate::geometry::layout(page, options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                device: layout.geometry.device,
            },
        )
        .unwrap()
        .value;
        let (census, _) = interpreter.inks_measured(page);
        let limits = options.color.color();
        let planes = ifpdf_color::planes(&census.unwrap().inks, &limits).unwrap();
        let color = ifpdf_color::Options {
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let device = Device::new(
            doc,
            &layout,
            options,
            &planes,
            &color,
            None,
            false,
            false,
            &crate::Pass::default(),
        )
        .unwrap();
        device.pipe().map(|pipe| pipe.band_spans())
    }

    /// One thread — one band per pass, the whole page — a write at once without a list (the
    /// coordinator's decision, part 3, cheap pages); an explicit band height (A2) and more than one
    /// thread — the list by bands.
    #[test]
    fn one_thread_is_one_band_unless_rows_given() {
        let bytes = page_of(2000, b"0 0 0 1 k 0 0 500 500 re f");
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        for (threads, band_rows, list) in [(1, 0, false), (1, 7, true), (4, 0, true)] {
            let mut options = Options::new(72);
            options.threads = threads;
            options.band_rows = band_rows;
            assert!(
                crate::list::band_rows(2000, 4, Bits::Eight, false) < 2000,
                "a page taller than the default band"
            );
            assert_eq!(
                list_spans(&doc, &page, &options).is_some(),
                list,
                "threads {threads}, rows in a band {band_rows}"
            );
        }
    }

    /// The default band height and the output do not depend on the number of threads (A10 of the
    /// brief S1-36, principle 5): at T = 2, 4 and 8 the list bands are `list::band_rows` rows each
    /// (the last — the remainder), at T = 1 — a write at once by one band (the coordinator's
    /// decision, part 3, cheap pages); the plates and `Spent` (except `memory`) are the same at T =
    /// 1, 2, 4 and 8.
    #[test]
    fn default_bands_and_output_do_not_depend_on_threads() {
        let bytes = page_of(
            2000,
            b"0 0 0 1 k 0 0 500 500 re f 0.5 0.2 0 0 k 100 300 1800 1500 re f \
              0 0.7 0.3 0 k 0 1100 2000 37 re f",
        );
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let rows = i64::from(crate::list::band_rows(2000, 4, Bits::Eight, false));
        assert!(rows < 2000, "a page taller than the default band");
        let mut want = None;
        for threads in [1, 2, 4, 8] {
            let mut options = Options::new(72);
            options.threads = threads;
            let spans = list_spans(&doc, &page, &options);
            if threads == 1 {
                assert_eq!(spans, None, "one thread — writes at once");
            } else {
                let spans = spans.expect("band list");
                assert!(
                    spans.iter().all(|&(a, b)| b - a == rows || b == 2000),
                    "threads {threads}: bands {spans:?}, default {rows} rows"
                );
            }
            let rendered = crate::render(&doc, &page, &options).expect("render");
            let mut spent = rendered.spent;
            spent.memory = 0;
            let got = (rendered.plates, format!("{spent:?}"));
            match &want {
                None => want = Some(got),
                Some(w) => assert!(
                    *w == got,
                    "threads {threads}: output differs from one thread"
                ),
            }
        }
    }

    /// The fonts of the text paints of a run in order; every event goes on to the device (T2).
    struct Grab<'a, 'd> {
        device: &'a mut Device<'d>,
        fonts: Vec<Arc<ifpdf_content::Font>>,
    }

    impl Sink for Grab<'_, '_> {
        fn operator(&mut self, op: &Operator<'_>) -> Flow {
            self.device.operator(op)
        }
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, .. } = &paint.kind
                && !self.fonts.iter().any(|f| Arc::ptr_eq(f, font))
            {
                self.fonts.push(Arc::clone(font));
            }
            self.device.paint(paint)
        }
        fn enter(&mut self, scope: &Scope<'_>) -> Flow {
            self.device.enter(scope)
        }
        fn leave(&mut self, scope: &Scope<'_>) {
            self.device.leave(scope)
        }
        fn width(
            &mut self,
            font: &Arc<ifpdf_content::Font>,
            code: u32,
            hidden: bool,
        ) -> Option<f64> {
            self.device.width(font, code, hidden)
        }
        fn font_matrix(&mut self, font: &Arc<ifpdf_content::Font>) -> Option<[f32; 2]> {
            self.device.font_matrix(font)
        }
    }

    /// T2 of S1-171 P2: the device's answer to the marked-box query on the synthetic fonts of own
    /// appearances (`/Type1` by name, no `/Widths`) equals the gauges gs gives with the reference
    /// font map (`docs/tasks/S1-171/design.md` "Gauges", measure `s1171_p2`, read from `pdfwrite`):
    /// h of "Hy" in Helvetica at 9, 12, 20 and W of three `Stamp` captions in Times-Bold, all
    /// glyph bitmaps. The outline gauge (h 80.5504 at 90) is not reproduced (the outline box gives
    /// 80.5797): text above [`ifpdf_model::OWN_TEXT_MAX_SIZE`] is not drawn here (brief step 1).
    #[test]
    fn marked_box_matches_the_gauges() {
        let content: &[u8] = b"BT /H 12 Tf (Hy) Tj /T 30 Tf (D) Tj ET";
        let objects: [Vec<u8>; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << \
              /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
              /T << /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >> >> >> /Contents 4 0 R >>"
                .to_vec(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content,
                b"\nendstream",
            ]
            .concat(),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        let doc = Document::open(
            ifpdf_model::Bytes::from(pdf),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let options = Options::new(72);
        let layout = crate::geometry::layout(&page, &options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            &doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                device: layout.geometry.device,
            },
        )
        .unwrap()
        .value;
        let (census, _) = interpreter.inks_measured(&page);
        let limits = options.color.color();
        let planes = ifpdf_color::planes(&census.unwrap().inks, &limits).unwrap();
        let color = ifpdf_color::Options {
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let library = ifpdf_font::Library::new(&options.fonts.limits().freetype).unwrap();
        let mut device = Device::new(
            &doc,
            &layout,
            &options,
            &planes,
            &color,
            Some(&library),
            false,
            false,
            &crate::Pass::default(),
        )
        .unwrap();
        let mut grab = Grab {
            device: &mut device,
            fonts: Vec::new(),
        };
        interpreter.run_measured(&page, &mut grab).0.unwrap();
        let fonts = std::mem::take(&mut grab.fonts);
        assert_eq!(fonts.len(), 2);
        // The box of `text` at `size` in points of the measuring space (10 pixels a point).
        let mut measure = |font: &Arc<ifpdf_content::Font>, text: &[u8], size: f64| {
            let widths: Vec<f64> = text
                .iter()
                .map(|&code| device.width(font, u32::from(code), false).unwrap())
                .collect();
            let glyphs = ifpdf_content::marking_glyphs(text, &widths, size, 100.0);
            let [x0, y0, x1, y1] = device.marked(font, &glyphs).unwrap();
            let scale = ifpdf_content::MARK_DPI / 72.0;
            ((x1 - x0) / scale, (y1 - y0) / scale)
        };
        for (size, h) in [(9.0, 8.1), (12.0, 10.8), (20.0, 18.0)] {
            let (_, got) = measure(&fonts[0], b"Hy", size);
            assert!((got - h).abs() < 1e-6, "h at {size}: {got}");
        }
        for (text, size, w) in [
            (&b"DRAFT"[..], 30.0, 102.3),
            (&b"CONFIDENTIAL"[..], 20.0, 153.7),
            (&b"FOR PUBLIC"[..], 18.0, 108.8),
        ] {
            let (got, _) = measure(&fonts[1], text, size);
            assert!((got - w).abs() < 1e-6, "W of {text:?} at {size}: {got}");
        }
    }
}
