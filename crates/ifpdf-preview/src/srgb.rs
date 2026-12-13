//! The sRGB preview from the composite (brief S1-21, R5 item 3): CMYK₈ × 257 → the lcms 16-bit link
//! `output` → `rgb` of the set (`ifpdf_icc::Options::default()`: Relative, `HIGHRESPRECALC |
//! BLACKPOINTCOMPENSATION`) → ⌊(v + 128) / 257⌋. Measurement Z4: this is byte for byte the lcms
//! 8-bit link with the same flags (`docs/tasks/S1-21/measurements.md`). The grey proof is the same
//! link into `gray` of the set ([`gray_from_composite`]).

use std::sync::Arc;

use ifpdf_icc::{Intent, Limits, Model, Options, Precalc, Profile, Transform};
use ifpdf_model::Document;
use ifpdf_render::{Error, Profiles};

/// Pixels per `Transform::apply` call, if the row width is not given.
pub(crate) const CHUNK: usize = 4096;

/// 16 bits to 8 bits, rounded to nearest: ⌊(v + 128) / 257⌋. It matches the lcms `FROM_16_TO_8`
/// packing, ⌊(v·65281 + 2²³) / 2²⁴⌋
/// (`crates/ifpdf-icc/vendor/lcms2-2.19.1/src/lcms2_internal.h:126`), on all 65 536 values (test
/// `rounding_is_lcms_8bit`).
pub fn narrow(v: u16) -> u8 {
    ((u32::from(v) + 128) / 257) as u8
}

/// The key of the preview's output link in a [`ifpdf_render::KeptDocument`] (brief S1-178 P2,
/// D15): the set, compared by pointer, and the target model.
#[derive(PartialEq)]
struct Key {
    profiles: Profiles,
    model: Model,
}

/// The link `output` → `rgb` of the set (or `gray` — the grey proof, brief S1-47, P5b, item 2).
pub(crate) struct Link {
    transform: Transform,
    /// Channels per output pixel: 3 or 1.
    channels: usize,
}

impl Link {
    pub(crate) fn new(profiles: &Profiles) -> Result<Link, Error> {
        Link::to(profiles, Model::Rgb)
    }

    /// The link of [`Link::new`] through the store of `options.kept` when `doc` is its document
    /// (brief S1-178 P2, D15): kept by the set and the target model, charged by the transform's
    /// memory. Without a store, or for another document, it is built as [`Link::new`].
    pub(crate) fn kept(
        doc: &Document,
        options: &ifpdf_render::Options,
    ) -> Result<Arc<Link>, Error> {
        let model = Model::Rgb;
        match options
            .kept
            .as_ref()
            .filter(|kept| std::ptr::eq(doc, &**kept.document()))
        {
            Some(kept) => kept.entry(
                Key {
                    profiles: options.profiles.clone(),
                    model,
                },
                || {
                    let link = Link::to(&options.profiles, model)?;
                    let bytes = link.transform.memory() as u64;
                    Ok((link, bytes))
                },
            ),
            None => Link::to(&options.profiles, model).map(Arc::new),
        }
    }

    /// The link from the composite to the gray of the recipe ([`gray_from_composite`]).
    pub(crate) fn gray(profiles: &Profiles) -> Result<Link, Error> {
        Link::to(profiles, Model::Gray)
    }

    /// The link `output` → the set profile of model `model`: `Model::Gray` — `gray`, otherwise
    /// `rgb`.
    fn to(profiles: &Profiles, model: Model) -> Result<Link, Error> {
        let bytes = profiles.bytes();
        let limits = Limits::default();
        let output = Profile::from_bytes(bytes.output, &limits).map_err(profile)?;
        let (target, channels) = match model {
            Model::Gray => (bytes.gray, 1),
            _ => (bytes.rgb, 3),
        };
        let target = Profile::from_bytes(target, &limits).map_err(profile)?;
        let options = Options {
            intent: Intent::RelativeColorimetric,
            black_point_compensation: true,
            precalc: Precalc::High,
        };
        debug_assert_eq!(options, Options::default());
        Transform::new(&output, Model::Cmyk, &target, model, &options, &limits)
            .map(|transform| Link {
                transform,
                channels,
            })
            .map_err(profile)
    }

    /// Pixels `cmyk` (4 bytes) → `out` (3 bytes or 1) in pieces of `step` pixels.
    pub(crate) fn apply(&self, cmyk: &[u8], out: &mut [u8], step: usize) -> Result<(), Error> {
        let step = step.max(1);
        let mut input = Vec::with_capacity(4 * step);
        let mut output = vec![0u16; self.channels * step];
        for (src, dst) in cmyk
            .chunks(4 * step)
            .zip(out.chunks_mut(self.channels * step))
        {
            input.clear();
            input.extend(src.iter().map(|&v| u16::from(v) * 257));
            let wide = output.get_mut(..dst.len()).unwrap_or_default();
            self.transform.apply(&input, wide).map_err(profile)?;
            for (d, &v) in dst.iter_mut().zip(wide.iter()) {
                *d = narrow(v);
            }
        }
        Ok(())
    }
}

/// The set profile error: the lcms limit — `icc_memory`, anything else — the engine profile
/// (`pdf.unsupported`, as with the render).
fn profile(error: ifpdf_icc::Error) -> Error {
    if error.kind == ifpdf_icc::ErrorKind::Limit {
        let limit = Limits::default().max_memory as u64;
        return Error::Limit {
            what: "icc_memory",
            need: limit + 1,
            limit,
        };
    }
    Error::Pdf(ifpdf_model::Error::new(
        ifpdf_model::ErrorKind::Unsupported,
        format!("engine profile: {error}"),
    ))
}

/// The link of [`srgb_from_composite`], built once for many composites (brief S1-190, D6): the lcms
/// 16-bit link `output` → `rgb` of the set with the same options. [`SrgbLink::convert`] gives the
/// bytes of [`srgb_from_composite`] with the same profiles. The link is `Send + Sync`: threads
/// share one by `Arc`.
///
/// # Examples
///
/// ```
/// use ifpdf_preview::SrgbLink;
/// use ifpdf_render::Profiles;
///
/// fn shared<T: Send + Sync>(_: &T) {}
///
/// let link = SrgbLink::new(&Profiles::default())?;
/// shared(&link);
/// // Two composites through one link: bare paper, then full black ink.
/// let paper = link.convert(&[0, 0, 0, 0])?;
/// let black = link.convert(&[0, 0, 0, 255])?;
/// assert_eq!((paper.len(), black.len()), (3, 3));
/// assert!(paper[0] > black[0]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct SrgbLink {
    link: Link,
}

impl SrgbLink {
    /// The link `output` → `rgb` of `profiles` with the options of [`srgb_from_composite`].
    pub fn new(profiles: &Profiles) -> Result<SrgbLink, Error> {
        Link::new(profiles).map(|link| SrgbLink { link })
    }

    /// An 8-bit CMYK composite (4 bytes per pixel) to 8-bit sRGB (3 bytes) by R5 item 3. A length
    /// that is not a multiple of 4 loses its tail.
    pub fn convert(&self, cmyk: &[u8]) -> Result<Vec<u8>, Error> {
        let pixels = cmyk.len() / 4;
        let mut rgb = vec![0u8; 3 * pixels];
        self.link
            .apply(cmyk.get(..4 * pixels).unwrap_or_default(), &mut rgb, CHUNK)?;
        Ok(rgb)
    }
}

/// An 8-bit CMYK composite (4 bytes per pixel) to 8-bit sRGB (3 bytes) by R5 item 3. A length that
/// is not a multiple of 4 loses its tail.
pub fn srgb_from_composite(cmyk: &[u8], p: &Profiles) -> Result<Vec<u8>, Error> {
    SrgbLink::new(p)?.convert(cmyk)
}

/// A gray colour proof (brief S1-47, P5b, item 2): an 8-bit CMYK composite (4 bytes per pixel) ×
/// 257, through the 16-bit lcms link `output` → `gray` of the set (the same options as
/// [`srgb_from_composite`]), then [`narrow`]: one brightness byte per pixel, 255 is white. A length
/// that is not a multiple of 4 loses its tail.
///
/// # Examples
///
/// ```
/// use ifpdf_render::Profiles;
///
/// // Two pixels: bare paper, then full black ink.
/// let cmyk = [0, 0, 0, 0, 0, 0, 0, 255];
/// let gray = ifpdf_preview::gray_from_composite(&cmyk, &Profiles::default())?;
/// assert_eq!(gray.len(), 2);
/// assert!(gray[0] > gray[1]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn gray_from_composite(cmyk: &[u8], p: &Profiles) -> Result<Vec<u8>, Error> {
    let pixels = cmyk.len() / 4;
    let mut gray = vec![0u8; pixels];
    Link::to(p, Model::Gray)?.apply(
        cmyk.get(..4 * pixels).unwrap_or_default(),
        &mut gray,
        CHUNK,
    )?;
    Ok(gray)
}
