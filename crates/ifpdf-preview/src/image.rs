//! Плоское изображение 8 бит и его файлы (бриф S1-47, П5б, п. 3): PNG, JPEG и TIFF
//! цветопробы по устройству. Своих писателей серого и TIFF нет — `ifpdf_plates`:
//!
//! - PNG RGB и RGBA — как [`Preview::png`](crate::Preview::png);
//! - PNG и JPEG серые — `ifpdf_plates::png_gray_with_icc`, `jpeg_gray_with_icc` от 255 − L
//!   (они пишут 255 − v, то есть L): PNG — тип 0, JPEG — одна компонента;
//! - JPEG RGB — `ifpdf_jpeg::encode_with_icc`, `S420`, плотность JFIF — dpi;
//! - TIFF RGB и серый — `ifpdf_plates::tiff_image`: отсчёты как есть, профиль — тегом 34675.
//!
//! The profile of the pixels goes into PNG and JPEG by [`FileProfile`] (brief S1-71 P2b,
//! item 5); without it the files are as before.

use crate::encode::{EncodeError, jpeg_rgb, png_color};

pub use ifpdf_plates::{TiffCompression, png_keyword};

/// Profile the pixels of a PNG or JPEG file are in (brief S1-71 P2b, item 5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileProfile<'a> {
    /// Built-in sRGB of RGB pixels (`sRGB.icc`, these bytes): PNG — `sRGB` with intent 1 and
    /// `gAMA` 45455, no `iCCP`, as gs writes its own sRGB (M26) with the `gAMA` PNG 3rd ed.
    /// §11.3.2.5 recommends; JPEG — APP2 `ICC_PROFILE` with the bytes. Grey pixels — error.
    Srgb(&'a [u8]),
    /// ICC profile `bytes`: PNG — `iCCP` with the keyword made of `name` ([`png_keyword`]; none
    /// left — error); JPEG — APP2 `ICC_PROFILE` (ICC.1:2010, B.4), cut in 65 519-byte pieces.
    Icc { name: &'a [u8], bytes: &'a [u8] },
}

impl FileProfile<'_> {
    /// Bytes of the profile.
    pub fn bytes(&self) -> &[u8] {
        match *self {
            FileProfile::Srgb(bytes) | FileProfile::Icc { bytes, .. } => bytes,
        }
    }
}

/// The pixel samples, 8 bits each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Samples {
    /// Brightness, 255 is white.
    Gray,
    /// R, G, B.
    Rgb,
    /// R, G, B, alpha.
    Rgba,
}

impl Samples {
    /// Bytes per pixel.
    pub fn channels(self) -> usize {
        match self {
            Samples::Gray => 1,
            Samples::Rgb => 3,
            Samples::Rgba => 4,
        }
    }
}

/// A flat image: rows top to bottom without alignment, `width × height × channels` bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub samples: Samples,
    pub data: Vec<u8>,
}

/// Ошибка писателя `ifpdf_plates` с именем формата.
fn plates(format: &'static str) -> impl Fn(ifpdf_plates::Error) -> EncodeError {
    move |e| EncodeError(format!("{format}: {e}"))
}

/// Built-in sRGB given for grey pixels.
fn srgb_on_gray(format: &str) -> EncodeError {
    EncodeError(format!(
        "{format}: grey pixels with the built-in sRGB profile"
    ))
}

/// JFIF без плотности, как RGB при dpi больше 65 535 (бриф S1-47, П7, п. 2): в APP0
/// единицы 0 и плотность 1 × 1 (байты 13–17; JFIF 1.02: единицы 0 — только соотношение
/// сторон). gs пишет dpi по модулю 65 536 (замер В, `docs/tasks/S1-47/measurements.md`),
/// при 65 536 — нулевую плотность, а JFIF 1.02 требует ненулевую («should»). Файл должен
/// начинаться с SOI и APP0 `JFIF\0`; иначе — ошибка, байты не трогаются.
fn no_density(jpeg: &mut [u8]) -> Result<(), EncodeError> {
    let jfif = jpeg.get(..4) == Some(&[0xFF, 0xD8, 0xFF, 0xE0][..])
        && jpeg.get(6..11) == Some(&b"JFIF\0"[..]);
    match jpeg.get_mut(13..18) {
        Some(density) if jfif => {
            density.copy_from_slice(&[0, 0, 1, 0, 1]);
            Ok(())
        }
        _ => Err(EncodeError(
            "JPEG: no JFIF APP0 right after SOI to clear the density in".into(),
        )),
    }
}

impl Image {
    /// The size is not zero, and the sample length is `width × height × channels`.
    fn check(&self, format: &str) -> Result<(), EncodeError> {
        if self.width == 0 || self.height == 0 {
            return Err(EncodeError(format!(
                "{format}: size {} × {}",
                self.width, self.height
            )));
        }
        let need = u64::from(self.width)
            .saturating_mul(u64::from(self.height))
            .saturating_mul(self.samples.channels() as u64);
        if self.data.len() as u64 != need {
            return Err(EncodeError(format!(
                "{format}: samples {}, need {need}",
                self.data.len()
            )));
        }
        Ok(())
    }

    /// The ink of a gray `ifpdf_plates` plate from the brightness: 255 − L.
    fn ink(&self) -> Vec<u8> {
        self.data.iter().map(|&l| 255 - l).collect()
    }

    /// PNG 8 bits: gray is type 0, RGB is type 2, RGBA is type 6; `pHYs` follows `dpi`; colour
    /// chunks follow `profile` ([`FileProfile`]), `None` means none.
    pub fn png(&self, dpi: u32, profile: Option<FileProfile<'_>>) -> Result<Vec<u8>, EncodeError> {
        self.check("PNG")?;
        match self.samples {
            Samples::Gray => {
                let icc = match profile {
                    None => None,
                    Some(FileProfile::Srgb(_)) => return Err(srgb_on_gray("PNG")),
                    Some(FileProfile::Icc { name, bytes }) => Some(ifpdf_plates::PngIcc {
                        name,
                        profile: bytes,
                    }),
                };
                ifpdf_plates::png_gray_with_icc(
                    self.width,
                    self.height,
                    ifpdf_plates::Ink::U8(&self.ink()),
                    dpi,
                    u64::MAX,
                    icc,
                )
                .map_err(plates("PNG"))
            }
            Samples::Rgb | Samples::Rgba => png_color(
                self.width,
                self.height,
                self.samples == Samples::Rgba,
                &self.data,
                dpi,
                profile,
            ),
        }
    }

    /// JPEG of quality `quality` (1…100), JFIF density `dpi`: gray has one component, RGB has
    /// `S420`; a dpi above 65 535 means no density (units 0, density 1 × 1), for gray and for RGB
    /// alike (brief S1-47, P7, item 2). Alpha is a refusal. The profile `profile` goes into APP2
    /// `ICC_PROFILE` markers ([`FileProfile`]), `None` means none.
    pub fn jpeg(
        &self,
        dpi: u32,
        quality: u8,
        profile: Option<FileProfile<'_>>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.check("JPEG")?;
        let icc = profile.as_ref().map(FileProfile::bytes);
        match self.samples {
            Samples::Gray => {
                if let Some(FileProfile::Srgb(_)) = profile {
                    return Err(srgb_on_gray("JPEG"));
                }
                let dense = u16::try_from(dpi).ok();
                let mut bytes = ifpdf_plates::jpeg_gray_with_icc(
                    self.width,
                    self.height,
                    ifpdf_plates::Ink::U8(&self.ink()),
                    dense.unwrap_or(u16::MAX),
                    quality,
                    icc,
                )
                .map_err(plates("JPEG"))?;
                if dense.is_none() {
                    no_density(&mut bytes)?;
                }
                Ok(bytes)
            }
            Samples::Rgb => jpeg_rgb(self.width, self.height, &self.data, dpi, quality, icc),
            Samples::Rgba => Err(EncodeError(
                "JPEG without alpha: a transparent background is PNG only".into(),
            )),
        }
    }

    /// TIFF 8 bits, gray or RGB, compression `compression`, profile `icc` in tag 34675, file cap
    /// `cap`. Alpha is a refusal.
    pub fn tiff(
        &self,
        dpi: u32,
        compression: TiffCompression,
        icc: Option<&[u8]>,
        cap: u64,
    ) -> Result<Vec<u8>, EncodeError> {
        self.check("TIFF")?;
        let samples = match self.samples {
            Samples::Gray => ifpdf_plates::TiffSamples::Gray,
            Samples::Rgb => ifpdf_plates::TiffSamples::Rgb,
            Samples::Rgba => {
                return Err(EncodeError(
                    "TIFF without alpha: a transparent background is PNG only".into(),
                ));
            }
        };
        ifpdf_plates::tiff_image(
            self.width,
            self.height,
            samples,
            &self.data,
            dpi,
            compression,
            icc,
            cap,
        )
        .map_err(plates("TIFF"))
    }
}
