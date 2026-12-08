//! Preview files (brief S1-21, R5 item 7): PNG RGB or RGBA 8 bit (`png` 0.18, `Compression::Fast`,
//! without `tIME` and text, `pHYs`) and JPEG RGB (`ifpdf_jpeg::encode`, subsampling `S420`).

use std::fmt;

use crate::Preview;
use crate::image::{FileProfile, Image, Samples};

/// `gAMA` of sRGB: 1/2.2 × 100 000, rounded (PNG 3rd ed. §11.3.2.5, recommended with `sRGB`).
const SRGB_GAMMA: u32 = 45_455;

/// A failure to write the preview file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodeError(pub String);

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EncodeError {}

/// Dots per metre from dots per inch: ⌊(dpi·10 000 + 127) / 254⌋, as for PNG plates.
pub fn pixels_per_meter(dpi: u32) -> u32 {
    let ppm = (u64::from(dpi) * 10_000 + 127) / 254;
    u32::try_from(ppm).unwrap_or(u32::MAX)
}

/// PNG samples: RGB or, with alpha, RGBA per pixel.
fn png_samples(preview: &Preview) -> Vec<u8> {
    match &preview.alpha {
        None => preview.rgb.clone(),
        Some(alpha) => {
            let mut out = Vec::with_capacity(preview.rgb.len() / 3 * 4);
            for (rgb, &a) in preview.rgb.as_chunks::<3>().0.iter().zip(alpha) {
                out.extend_from_slice(rgb);
                out.push(a);
            }
            out
        }
    }
}

/// PNG RGB or RGBA 8 bit (R5 item 7): `Compression::Fast`, `pHYs` by `dpi`, without `tIME` and
/// text. Colour chunks by `profile` (brief S1-71 P2b, item 5): none — no colour chunk;
/// [`FileProfile::Srgb`] — `sRGB` with intent 1 and `gAMA` 45455 (PNG 3rd ed. §11.3.2.5), no `iCCP`
/// and `cHRM`; [`FileProfile::Icc`] — `iCCP` written by hand before the image data (`png` 0.18
/// names the profile `_`), no `gAMA` and `cHRM`.
pub(crate) fn png_color(
    width: u32,
    height: u32,
    alpha: bool,
    samples: &[u8],
    dpi: u32,
    profile: Option<FileProfile<'_>>,
) -> Result<Vec<u8>, EncodeError> {
    let codec = |e: png::EncodingError| EncodeError(format!("PNG: {e}"));
    if width == 0 || height == 0 {
        return Err(EncodeError(format!("PNG: size {width} × {height}")));
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(if alpha {
        png::ColorType::Rgba
    } else {
        png::ColorType::Rgb
    });
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let ppm = pixels_per_meter(dpi);
    encoder.set_pixel_dims(Some(png::PixelDimensions {
        xppu: ppm,
        yppu: ppm,
        unit: png::Unit::Meter,
    }));
    let iccp = match profile {
        None => None,
        Some(FileProfile::Srgb(_)) => {
            encoder.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
            encoder.set_source_gamma(png::ScaledFloat::from_scaled(SRGB_GAMMA));
            None
        }
        Some(FileProfile::Icc { name, bytes }) => Some(
            ifpdf_plates::png_iccp(name, bytes).map_err(|e| EncodeError(format!("PNG: {e}")))?,
        ),
    };
    let mut writer = encoder.write_header().map_err(codec)?;
    if let Some(data) = iccp {
        writer
            .write_chunk(png::chunk::ChunkType(*b"iCCP"), &data)
            .map_err(codec)?;
    }
    writer.write_image_data(samples).map_err(codec)?;
    writer.finish().map_err(codec)?;
    Ok(out)
}

/// JPEG RGB: `ifpdf_jpeg::encode_with_icc`, subsampling `S420`, JFIF density — `dpi`; profile `icc`
/// — APP2 `ICC_PROFILE` markers (ICC.1:2010, B.4), `None` — none.
pub(crate) fn jpeg_rgb(
    width: u32,
    height: u32,
    rgb: &[u8],
    dpi: u32,
    quality: u8,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, EncodeError> {
    ifpdf_jpeg::encode_with_icc(
        &ifpdf_jpeg::Image {
            width,
            height,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: rgb,
        },
        &jpeg_options(dpi, quality),
        icc,
    )
    .map_err(|e| EncodeError(format!("JPEG: {}", e.message)))
}

impl Preview {
    /// A flat preview image (brief S1-47, P5b, item 3): RGB or, with alpha, RGBA.
    pub fn image(&self) -> Image {
        Image {
            width: self.width,
            height: self.height,
            samples: if self.alpha.is_some() {
                Samples::Rgba
            } else {
                Samples::Rgb
            },
            data: png_samples(self),
        }
    }

    /// PNG RGB (without alpha) or RGBA (with alpha), 8 bits; `pHYs` follows `dpi`.
    pub fn png(&self, dpi: u32) -> Result<Vec<u8>, EncodeError> {
        png_color(
            self.width,
            self.height,
            self.alpha.is_some(),
            &png_samples(self),
            dpi,
            None,
        )
    }

    /// JPEG RGB: `ifpdf_jpeg::encode`, quality `quality` (1…100), `S420` sampling, JFIF density
    /// `dpi` (above 65 535 there is no density). With alpha it is a refusal: JPEG has none.
    pub fn jpeg(&self, dpi: u32, quality: u8) -> Result<Vec<u8>, EncodeError> {
        if self.alpha.is_some() {
            return Err(EncodeError(
                "JPEG without alpha: a transparent background is PNG only".into(),
            ));
        }
        jpeg_rgb(self.width, self.height, &self.rgb, dpi, quality, None)
    }
}

/// The preview JPEG parameters.
fn jpeg_options(dpi: u32, quality: u8) -> ifpdf_jpeg::EncodeOptions {
    ifpdf_jpeg::EncodeOptions {
        quality,
        subsampling: ifpdf_jpeg::Subsampling::S420,
        ycc: None,
        dpi: u16::try_from(dpi).ok(),
    }
}
