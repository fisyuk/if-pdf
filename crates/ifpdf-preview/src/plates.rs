//! Превью страницы из пластин (бриф S1-21, Р5, Р6, Р11): пластины 8 бит рисует
//! `ifpdf_render::render` при k × dpi, композит и альфа — [`crate::composite`], sRGB —
//! [`crate::srgb`].
//!
//! Превью — цветопроба печати по профилю рецепта, не экранный вид: плашки по
//! эквиваленту, оверпринт всегда, `DeviceGray` 0 — тёмно-серый (Р5 п. 8).

use ifpdf_model::{Document, Page, Warning};
use ifpdf_render::{
    Bits, Error, Limits, Missing, Options, Plates, Process, Rendered, geometry, render, render_rows,
};

use crate::composite::{Composed, Composer, compose};
use crate::device::Averager;
use crate::image::{Image, Samples};
use crate::srgb::Link;

/// Smoothing had to be switched off: k × dpi did not pass the limits that grow with the resolution
/// (R6). Memory is not one of them (brief S1-36, R3): its refusal is final.
pub const NO_AA: &str = "render.aa";

/// The preview parameters. `render` is the resolution, box, annotations, 'draft', limits and
/// profiles; the bit depth and the 'smooth colour' mask of the preview are its own (8 bits, no
/// mask).
#[derive(Clone, Debug)]
pub struct PreviewOptions {
    pub render: Options,
    /// Smoothing at k × dpi with averaging (R6); on by default.
    pub antialias: bool,
    /// A transparent background: alpha by the share of subpixels with ink (R5 item 6).
    pub transparent: bool,
}

impl Default for PreviewOptions {
    fn default() -> Self {
        PreviewOptions {
            render: Options::default(),
            antialias: true,
            transparent: false,
        }
    }
}

/// The preview of a page at `render.dpi`.
#[derive(Clone, Debug)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    /// The actual smoothing factor: 4, 2 or 1 (R6).
    pub k: u8,
    /// The C, M, Y, K composite per pixel (R5 item 2).
    pub cmyk: Vec<u8>,
    /// sRGB R, G, B per pixel (R5 item 3): from `cmyk`, and with a transparent background from the
    /// composite over the painted subpixels ([`crate::Composed::ink`]).
    pub rgb: Vec<u8>,
    /// The alpha of a transparent background (R5 item 6).
    pub alpha: Option<Vec<u8>>,
    /// The render warnings, the repairs of 'draft', `preview.equivalent`, `render.aa`.
    pub warnings: Vec<Warning>,
    /// What was skipped in 'draft'.
    pub skipped: Vec<Missing>,
}

/// The preview memory beyond the plates on the `w × h` grid, in bytes (R11): the composite and RGB;
/// with a transparent background also the alpha and the composite over the painted subpixels.
pub fn own_memory(w: u32, h: u32, transparent: bool) -> u64 {
    let area = u64::from(w).saturating_mul(u64::from(h));
    area.saturating_mul(4 + 3 + 5 * u64::from(transparent))
}

/// Пределы рендера, которые растут с разрешением: при меньшем k они могут пройти (Р6;
/// ревью диффа части 3, Н2) — размер, отсчёты, рёбра, записи и работа заливок, куски
/// обводки, шаги функций цвета (в счёт идут и функции на пиксель). Прочие — шрифты,
/// плашки, профили, изображения и их кодеки — от k не зависят: отказ сразу. Память — не
/// здесь (бриф S1-36, Р3): от неё k не зависит, иначе выход зависел бы от машины.
const BY_RESOLUTION: [&str; 10] = [
    "size",
    "pixels",
    "edges",
    "records",
    "work",
    "stroke_segments",
    "stroke_edges",
    "stroke_thin_pixels",
    "stroke_width",
    "function_ops",
];

/// Пределы рендера при `to` dpi из пределов `base` при `from` dpi (бриф S1-36, Р4): каждый
/// предел, растущий с разрешением, — в отношении [`Limits::for_dpi`]`(to)` к
/// [`Limits::for_dpi`]`(from)`; пределы по умолчанию дают ровно `for_dpi(to)`, заданные
/// вызывающим — тот же множитель. Прочие (память — тоже) — как в `base`.
fn limits_at(base: &Limits, from: u32, to: u32) -> Limits {
    let (a, b) = (Limits::for_dpi(from), Limits::for_dpi(to));
    let scale = |v: u64, f: u64, t: u64| {
        if f == t || f == 0 {
            v
        } else {
            u64::try_from(u128::from(v) * u128::from(t) / u128::from(f)).unwrap_or(u64::MAX)
        }
    };
    Limits {
        pixels: scale(base.pixels, a.pixels, b.pixels),
        work: scale(base.work, a.work, b.work),
        records: scale(base.records, a.records, b.records),
        shade_pieces: scale(base.shade_pieces, a.shade_pieces, b.shade_pieces),
        stroke_thin_pixels: scale(
            base.stroke_thin_pixels,
            a.stroke_thin_pixels,
            b.stroke_thin_pixels,
        ),
        ..*base
    }
}

/// Повторять ли рендер с меньшим k после этой ошибки.
fn by_resolution(error: &Error) -> bool {
    matches!(error, Error::Limit { what, .. } if BY_RESOLUTION.contains(what))
}

/// Предел, на котором остановилась попытка с этим k, — для текста [`NO_AA`].
fn stop(k: u8, what: &str, need: u64, limit: u64) -> String {
    format!("k = {k}: {what}: need {need}, limit {limit}")
}

/// The preview of a page (R5, R6, R11).
///
/// k comes from the parameters (brief S1-36, R3): 4 with smoothing, otherwise 1; a retry with a
/// smaller k (2, then 1 with [`NO_AA`], the text naming the limits at which k = 4 and 2 stopped)
/// happens only after a refusal by a limit that grows with the resolution (the size of the k × dpi
/// raster or the render's [`BY_RESOLUTION`] in the middle of a run). The render limits at k are as
/// [`Limits::for_dpi`] of k × dpi (`limits_at`), the memory is `limits.memory` less the preview
/// memory. Memory is not a choice of k: a preview memory above `limits.memory` or a render memory
/// refusal is an error at any k (with the preview memory). The k × dpi raster is drawn in passes by
/// the memory plan and merged into the preview as it goes (brief S1-36, step 12): only the preview
/// is whole in memory.
pub fn preview(doc: &Document, page: &Page<'_>, o: &PreviewOptions) -> Result<Preview, Error> {
    preview_max_k(doc, page, o, if o.antialias { 4 } else { 1 })
}

/// The preview with the largest k = `max_k` (brief S1-47, P5a, R4): k from {4, 2, 1}, not above
/// `max_k` (0 counts as 1), with the same fallback as [`preview`], and [`NO_AA`] if k = 1 had to be
/// taken at `max_k` > 1. The field `antialias` is not read: [`preview`] is a call with 4 when it is
/// set, otherwise with 1.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, preview_max_k};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let shown = preview_max_k(&doc, &page, &PreviewOptions::default(), 4)?;
/// println!("{} x {} pixels, k = {}", shown.width, shown.height, shown.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn preview_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
) -> Result<Preview, Error> {
    let mut base = o.render.clone();
    base.bits = Bits::Eight;
    base.smooth_mask = false;
    let (rendered, composed, k, stops) = by_k(
        doc,
        page,
        &base,
        max_k,
        |w, h| own_memory(w, h, o.transparent),
        |options, k, kh, w, h| streamed(doc, page, options, k, kh, w, h, o.transparent),
    )?;
    finish(rendered, composed, k, max_k, o, &stops)
}

/// The RGB or gray device page at `render.dpi` (brief S1-71 P2b, item 1): the image in the device
/// space, k, the warnings and skips of the render.
#[derive(Clone, Debug)]
pub struct DevicePage {
    /// `Samples::Rgb`, `Rgba` (transparent background) or `Gray`.
    pub image: Image,
    /// The actual smoothing factor: 4, 2 or 1.
    pub k: u8,
    /// The warnings and repairs of the render, [`NO_AA`].
    pub warnings: Vec<Warning>,
    /// What was skipped in 'draft'.
    pub skipped: Vec<Missing>,
}

/// The memory of a device page on top of the render, on the grid `w × h`, in bytes (brief S1-71
/// P2b, item 1): the image w·h·`channels` and the row sums 4·w·(`channels` + 1). The raster line
/// buffer of the averaging, k·w·`channels` bytes per pass (at most 16·w), is not counted: it is
/// small next to the image, and counting it by k would change the cost closure of `by_k` shared
/// with the preview.
pub fn device_memory(w: u32, h: u32, channels: usize) -> u64 {
    let channels = channels as u64;
    u64::from(w)
        .saturating_mul(u64::from(h))
        .saturating_mul(channels)
        .saturating_add(
            4u64.saturating_mul(u64::from(w))
                .saturating_mul(channels + 1),
        )
}

/// The RGB or gray device page (brief S1-71 P2b, items 1, 2) with the largest k = `max_k`: the
/// choice of k, the limits at k × dpi, the fall-back 4 → 2 → 1 with [`NO_AA`] and the refusal by
/// memory go by the same loop as in [`preview_max_k`]; the k × dpi raster is drawn as a stream and
/// averaged along the way in the device space ([`crate::device`]). `render.process` is `Rgb` or
/// `Gray`; `transparent` is the alpha (`render.alpha`), only with `Rgb`; otherwise
/// `render.options`. The field `antialias` is not read.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, device_max_k};
/// use ifpdf_render::Process;
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let mut options = PreviewOptions::default();
/// options.render.process = Process::Rgb;
/// let device = device_max_k(&doc, &page, &options, 4)?;
/// println!("{} x {} pixels, k = {}", device.image.width, device.image.height, device.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn device_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
) -> Result<DevicePage, Error> {
    let samples = match (o.render.process, o.transparent) {
        (Process::Rgb, false) => Samples::Rgb,
        (Process::Rgb, true) => Samples::Rgba,
        (Process::Gray, false) => Samples::Gray,
        (Process::Gray, true) => {
            return Err(Error::Options(
                "device page: a transparent background is only for process Rgb, got Gray".into(),
            ));
        }
        (Process::Cmyk, _) => {
            return Err(Error::Options(
                "device page: process must be Rgb or Gray, got Cmyk".into(),
            ));
        }
    };
    let mut base = o.render.clone();
    base.bits = Bits::Eight;
    base.smooth_mask = false;
    base.alpha = o.transparent;
    let (rendered, image, k, stops) = by_k(
        doc,
        page,
        &base,
        max_k,
        |w, h| device_memory(w, h, samples.channels()),
        |options, k, kh, w, h| {
            let mut averager = Averager::new(k, kh, w, h, samples);
            let mut sink = |y0: u32, rows: Plates| averager.feed(y0, &rows);
            let rendered = render_rows(doc, page, options, &mut sink)?;
            Ok((rendered, averager.finish()))
        },
    )?;
    let Rendered {
        mut warnings,
        repairs,
        skipped,
        ..
    } = rendered;
    warnings.extend(repairs);
    if let Some(warning) = no_aa(k, max_k, &stops) {
        warnings.push(warning);
    }
    Ok(DevicePage {
        image,
        k,
        warnings,
        skipped,
    })
}

/// Цикл k (Р6, бриф S1-36, Р3, Р4) — один для превью и страницы устройства: k из {4, 2, 1},
/// не больше `max_k` (0 — как 1); геометрия при dpi (её отказ — как у рендера: после
/// переписи); память `own(w, h)` сверх рендера больше `limits.memory` — отказ `memory` до
/// рендера при любом k; `draw(опции при k × dpi, k, высота растра k × dpi, w, h)` — рендер
/// потоком со своим приёмником строк. Повтор с меньшим k — только после отказа по пределу,
/// растущему с разрешением ([`BY_RESOLUTION`]); итог — и пределы, на которых
/// остановились k > 1 (текст [`NO_AA`]).
#[allow(clippy::type_complexity)]
fn by_k<T>(
    doc: &Document,
    page: &Page<'_>,
    base: &Options,
    max_k: u8,
    own: impl Fn(u32, u32) -> u64,
    mut draw: impl FnMut(&Options, u8, u32, u32, u32) -> Result<(Rendered, T), Error>,
) -> Result<(Rendered, T, u8, Vec<String>), Error> {
    // Геометрия при dpi. Её отказ — как у рендера: после переписи (неготовое — списком).
    let size = match geometry(page, base) {
        Ok(read) => read.value,
        Err(error) => {
            return match render(doc, page, base) {
                Err(rendered) => Err(rendered),
                Ok(_) => Err(error),
            };
        }
    };
    let (w, h) = (size.width, size.height);
    let extra = own(w, h);
    let memory = base.limits.memory;
    let ks = [4u8, 2, 1].into_iter().filter(|&k| k <= max_k.max(1));
    // Где остановились попытки с k > 1 (ревью диффа части 4, М2).
    let mut stops = Vec::new();
    for k in ks {
        let last = k == 1;
        let Some(dpi) = base.dpi.checked_mul(u32::from(k)) else {
            stops.push(format!("k = {k}: dpi × k exceeds 2³²"));
            continue;
        };
        let mut options = base.clone();
        options.dpi = dpi;
        if k > 1 {
            options.limits = limits_at(&base.limits, base.dpi, dpi);
        }
        let kh = if last {
            h
        } else {
            match geometry(page, &options) {
                Ok(read) => read.value.height,
                Err(Error::Limit { what, need, limit }) => {
                    stops.push(stop(k, what, need, limit));
                    continue;
                }
                Err(error) => {
                    stops.push(format!("k = {k}: {error}"));
                    continue;
                }
            }
        };
        // Растр k × dpi — проходами рендера по плану памяти (бриф S1-36, шаг 12): в памяти
        // целиком — только итог; его памяти нет — отказ до рендера при любом k.
        if extra > memory {
            return Err(Error::Limit {
                what: "memory",
                need: extra,
                limit: memory,
            });
        }
        options.limits.memory = memory - extra;
        match draw(&options, k, kh, w, h) {
            Ok((rendered, out)) => return Ok((rendered, out, k, stops)),
            Err(error) if !last && by_resolution(&error) => {
                if let Error::Limit { what, need, limit } = error {
                    stops.push(stop(k, what, need, limit));
                }
                continue;
            }
            Err(Error::Limit {
                what: "memory",
                need,
                limit,
            }) => {
                return Err(Error::Limit {
                    what: "memory",
                    need: need.saturating_add(extra),
                    limit: limit.saturating_add(extra),
                });
            }
            Err(error) => return Err(error),
        }
    }
    // k = 1 всегда пробуется последним и возвращает.
    Err(Error::Limit {
        what: "memory",
        need: extra,
        limit: memory,
    })
}

/// Предупреждение [`NO_AA`], если k = 1 пришлось взять при `max_k` > 1.
fn no_aa(k: u8, max_k: u8, stops: &[String]) -> Option<Warning> {
    (max_k > 1 && k == 1).then(|| Warning {
        code: NO_AA,
        text: format!(
            "smoothing is off: the k × dpi raster does not fit the limits ({})",
            stops.join("; ")
        ),
        object: None,
        offset: None,
    })
}

/// Рендер при k × dpi потоком (бриф S1-36, шаг 12): строки проходов сводятся в превью по
/// ходу ([`Composer`]); `kh` — высота растра k × dpi.
#[allow(clippy::too_many_arguments)]
fn streamed(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    k: u8,
    kh: u32,
    w: u32,
    h: u32,
    alpha: bool,
) -> Result<(Rendered, Composed), Error> {
    let mut composer: Option<Composer> = None;
    let mut sink = |y0: u32, rows: Plates| {
        composer
            .get_or_insert_with(|| Composer::new(&rows, kh, k, w, h, alpha))
            .feed(y0, rows);
        Ok(())
    };
    let rendered = render_rows(doc, page, options, &mut sink)?;
    let composed = match composer {
        Some(composer) => composer.finish(),
        None => compose(&rendered.plates, k, w, h, alpha),
    };
    Ok((rendered, composed))
}

fn finish(
    rendered: Rendered,
    composed: Composed,
    k: u8,
    max_k: u8,
    o: &PreviewOptions,
    stops: &[String],
) -> Result<Preview, Error> {
    let w = composed.width;
    let Rendered {
        mut warnings,
        repairs,
        skipped,
        ..
    } = rendered;
    warnings.extend(repairs);
    warnings.extend(composed.warnings);
    if let Some(warning) = no_aa(k, max_k, stops) {
        warnings.push(warning);
    }
    let mut rgb = vec![0u8; 3 * composed.cmyk.len() / 4];
    // По строкам (Р5 п. 3); прозрачный фон — цвет краски без бумаги (С2).
    let source = composed.ink.as_deref().unwrap_or(&composed.cmyk);
    Link::new(&o.render.profiles)?.apply(source, &mut rgb, (w as usize).max(1))?;
    Ok(Preview {
        width: composed.width,
        height: composed.height,
        k,
        cmyk: composed.cmyk,
        rgb,
        alpha: composed.alpha,
        warnings,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(what: &'static str) -> Error {
        Error::Limit {
            what,
            need: 2,
            limit: 1,
        }
    }

    /// Н2: повтор — только по пределам, растущим с разрешением; память — нет (бриф S1-36,
    /// Р3).
    /// Р4: пределы по умолчанию при k × dpi — ровно `for_dpi(k × dpi)` (память — своя);
    /// заданные — тем же множителем; до 600 dpi — как есть.
    #[test]
    fn limits_follow_for_dpi() {
        let memory = 123 << 20;
        for (dpi, k) in [(72u32, 4u32), (150, 4), (300, 4), (600, 2), (1200, 4)] {
            let base = Limits {
                memory,
                ..Limits::for_dpi(dpi)
            };
            assert_eq!(
                limits_at(&base, dpi, k * dpi),
                Limits {
                    memory,
                    ..Limits::for_dpi(k * dpi)
                },
                "{dpi} × {k}"
            );
        }
        let custom = Limits {
            pixels: 1000,
            work: 77,
            ..Limits::default()
        };
        assert_eq!(limits_at(&custom, 72, 288), custom);
        let at = limits_at(&custom, 300, 1200);
        assert_eq!((at.pixels, at.work, at.edges), (4000, 154, custom.edges));
    }

    #[test]
    fn retry_only_by_resolution() {
        for what in ["pixels", "edges", "work", "size", "stroke_segments"] {
            assert!(by_resolution(&limit(what)), "{what}");
        }
        for what in [
            "memory",
            "spots",
            "links",
            "image_bytes",
            "codec_memory",
            "font_loads",
            "items",
        ] {
            assert!(!by_resolution(&limit(what)), "{what}");
        }
        assert!(!by_resolution(&Error::NotReady(Vec::new())));
    }
}
