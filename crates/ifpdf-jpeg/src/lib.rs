//! Facade over libjpeg-turbo 3.2.1 (brief S1-23): 8-bit JPEG decompression and compression through
//! the
//! libjpeg API. The library is vendored as an archive slice (`vendor/`) and built by
//! `build.rs` with the settings of the Homebrew reference build (`JPEG_LIB_VERSION` 80,
//! arithmetic coding), without SIMD: the C path gives the same bytes as the Homebrew SIMD build
//! (brief, Z2,
//! Z3). No libjpeg type is exposed.
//!
//! Decompression uses `JDCT_ISLOW` and `do_fancy_upsampling = TRUE` (libjpeg defaults,
//! `jdapimin.c`, and `djpeg`). The output size is checked before allocation, the
//! coefficient buffer of multi-scan files is capped by `max_memory_to_use`, and the number of
//! scans by the progress monitor, like `-maxscans` of `djpeg`.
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

use std::ffi::{c_long, c_uint};
use std::fmt;

#[allow(unsafe_code)]
mod ffi;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vendor_check;

/// The name and version of the embedded library — from `vendor/UPSTREAM`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Library {
    /// The name of the Homebrew formula, as in the gs reference manifest.
    pub name: &'static str,
    pub version: &'static str,
}

/// Vendored libjpeg-turbo: `jpeg-turbo` 3.2.1. Reports only.
pub fn library() -> Library {
    Library {
        name: env!("PDFE_JPEG_LIBRARY_NAME"),
        version: env!("PDFE_JPEG_LIBRARY_VERSION"),
    }
}

/// The kind of a facade error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Broken stream.
    Malformed,
    /// Not 8 bits, size over 65 500 (the libjpeg limit) or not built into the library.
    Unsupported,
    /// Limit exceeded: output, coefficient buffer, number of scans, memory.
    Limit,
    /// Invalid call: dimensions, data length, quality, colour, limits.
    Usage,
}

/// Facade error: kind and text (for libjpeg errors, its message).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

impl Error {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Error {
            kind,
            message: message.into(),
        }
    }

    fn from_report(report: &ffi::Report) -> Self {
        let kind = match report.kind() {
            ffi::KIND_UNSUPPORTED => ErrorKind::Unsupported,
            ffi::KIND_LIMIT => ErrorKind::Limit,
            ffi::KIND_USAGE => ErrorKind::Usage,
            ffi::KIND_MALFORMED => ErrorKind::Malformed,
            // An unknown shim result.
            _ => ErrorKind::Malformed,
        };
        let text = report.message();
        let message = if text.is_empty() {
            "libjpeg refused without a message".to_string()
        } else {
            text
        };
        Error::new(kind, message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for Error {}

/// Decompression limits. Defaults (brief, item 12): output up to 1 GiB, coefficient
/// buffer up to 1 GiB, up to 500 scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest output size `width × height × components` in bytes.
    pub max_output_bytes: u64,
    /// Coefficient buffer of multi-scan files (libjpeg virtual arrays,
    /// `max_memory_to_use`); `1..=c_long::MAX`, 0 gives [`ErrorKind::Usage`].
    pub coefficient_memory: u64,
    /// Largest number of scans; more gives [`ErrorKind::Limit`].
    pub max_scans: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_output_bytes: 1 << 30,
            coefficient_memory: 1 << 30,
            max_scans: 500,
        }
    }
}

impl Limits {
    fn checked(&self) -> Result<(c_long, c_uint), Error> {
        let memory = c_long::try_from(self.coefficient_memory)
            .ok()
            .filter(|&m| m > 0)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Usage,
                    format!(
                        "coefficient_memory {} is outside 1..={} (0 means no limit in libjpeg)",
                        self.coefficient_memory,
                        c_long::MAX
                    ),
                )
            })?;
        if self.max_scans == 0 {
            return Err(Error::new(ErrorKind::Usage, "max_scans is zero"));
        }
        Ok((memory, self.max_scans))
    }
}

/// Colour of JPEG data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JpegColor {
    Gray,
    YCbCr,
    Rgb,
    Cmyk,
    Ycck,
    Unknown,
}

impl JpegColor {
    fn from_code(code: i32) -> Self {
        match code {
            ffi::COLOR_GRAY => JpegColor::Gray,
            ffi::COLOR_YCBCR => JpegColor::YCbCr,
            ffi::COLOR_RGB => JpegColor::Rgb,
            ffi::COLOR_CMYK => JpegColor::Cmyk,
            ffi::COLOR_YCCK => JpegColor::Ycck,
            _ => JpegColor::Unknown,
        }
    }

    fn code(self) -> i32 {
        match self {
            JpegColor::Gray => ffi::COLOR_GRAY,
            JpegColor::YCbCr => ffi::COLOR_YCBCR,
            JpegColor::Rgb => ffi::COLOR_RGB,
            JpegColor::Cmyk => ffi::COLOR_CMYK,
            JpegColor::Ycck => ffi::COLOR_YCCK,
            JpegColor::Unknown => ffi::COLOR_UNKNOWN,
        }
    }

    /// The number of components the colour agrees with; `None` for `Unknown`.
    fn components(self) -> Option<u8> {
        match self {
            JpegColor::Gray => Some(1),
            JpegColor::YCbCr | JpegColor::Rgb => Some(3),
            JpegColor::Cmyk | JpegColor::Ycck => Some(4),
            JpegColor::Unknown => None,
        }
    }
}

/// JPEG header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    /// Sample precision (SOF): 8, 12, 16 or another value from the file.
    pub precision: u8,
    /// The libjpeg guess of the colour (`default_decompress_parms`): takes JFIF,
    /// the Adobe marker and component numbers into account.
    pub color: JpegColor,
    pub jfif: bool,
    /// Transform of the Adobe marker; `None` means there is no marker.
    pub adobe_transform: Option<u8>,
    pub progressive: bool,
    pub arithmetic: bool,
    pub lossless: bool,
}

fn header_of(raw: &ffi::RawHeader) -> Header {
    Header {
        width: raw.width,
        height: raw.height,
        components: u8::try_from(raw.components).unwrap_or(u8::MAX),
        precision: u8::try_from(raw.precision).unwrap_or(u8::MAX),
        color: JpegColor::from_code(raw.color),
        jfif: raw.jfif != 0,
        adobe_transform: (raw.adobe != 0)
            .then(|| u8::try_from(raw.adobe_transform).unwrap_or(u8::MAX)),
        progressive: raw.progressive != 0,
        arithmetic: raw.arithmetic != 0,
        lossless: raw.lossless != 0,
    }
}

fn data_len_check(data: &[u8]) -> Result<(), Error> {
    if std::ffi::c_ulong::try_from(data.len()).is_err() {
        return Err(Error::new(
            ErrorKind::Limit,
            "stream is longer than c_ulong::MAX bytes",
        ));
    }
    Ok(())
}

/// Reads the JPEG header (`jpeg_read_header`) without decompression.
pub fn read_header(data: &[u8], limits: &Limits) -> Result<Header, Error> {
    let (memory, scans) = limits.checked()?;
    data_len_check(data)?;
    let mut decoder = ffi::Decoder::new(data)
        .ok_or_else(|| Error::new(ErrorKind::Limit, "no memory for the decoder"))?;
    let raw = decoder
        .header(memory, scans, -1)
        .map_err(|()| Error::from_report(decoder.report()))?;
    Ok(header_of(&raw))
}

/// Colour of the decompression output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutColor {
    Gray,
    Rgb,
    Cmyk,
    /// No conversion: the components of the file as they are.
    Other {
        components: u8,
    },
}

/// Result of decompression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub color: OutColor,
    /// Rows from top to bottom, without padding.
    pub data: Vec<u8>,
    /// The first 16 libjpeg warnings.
    pub warnings: Vec<String>,
    pub warning_count: u64,
    /// Codes of all warnings (libjpeg `msg_code`) without repeats, in ascending order:
    /// a truncation is told apart by the code [`warning_code_eof`], not by the text (brief S1-17,
    /// R10).
    pub warning_codes: Vec<i32>,
}

/// Code of the libjpeg warning 'Premature end of JPEG file' (`JWRN_JPEG_EOF`).
pub fn warning_code_eof() -> i32 {
    ffi::warning_eof()
}

/// Decompresses an 8-bit JPEG.
///
/// `color: None` is the libjpeg guess: gray gives Gray, YCbCr and RGB give RGB, CMYK and
/// YCCK give CMYK, anything else gives no conversion. `Some(c)` sets the colour of the file
/// explicitly (after `jpeg_read_header`, before `jpeg_calc_output_dimensions`): YCbCr and
/// RGB give RGB, CMYK and YCCK give CMYK, Gray gives Gray. A colour that disagrees with the number
/// of
/// components, and `Some(Unknown)`, give [`ErrorKind::Usage`]. The gs rule for choosing the colour
/// belongs to the caller (S1-17).
pub fn decode(data: &[u8], limits: &Limits, color: Option<JpegColor>) -> Result<Decoded, Error> {
    let (memory, scans) = limits.checked()?;
    data_len_check(data)?;
    if let Some(c) = color
        && c.components().is_none()
    {
        return Err(Error::new(
            ErrorKind::Usage,
            "colour Unknown cannot be set explicitly",
        ));
    }
    let mut decoder = ffi::Decoder::new(data)
        .ok_or_else(|| Error::new(ErrorKind::Limit, "no memory for the decoder"))?;
    let raw = decoder
        .header(memory, scans, color.map_or(-1, JpegColor::code))
        .map_err(|()| Error::from_report(decoder.report()))?;

    // An estimate before allocation (the lesson of S1-12).
    if raw.precision != 8 {
        return Err(Error::new(
            ErrorKind::Unsupported,
            format!(
                "precision is {} bits: the facade decompresses only 8 bits",
                raw.precision
            ),
        ));
    }
    let components = u8::try_from(raw.out_components)
        .ok()
        .filter(|&c| c > 0)
        .ok_or_else(|| Error::new(ErrorKind::Malformed, "no output components"))?;
    let size = u64::from(raw.out_width)
        .checked_mul(u64::from(raw.out_height))
        .and_then(|n| n.checked_mul(u64::from(components)))
        .filter(|&n| n <= limits.max_output_bytes)
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Limit,
                format!(
                    "output {}×{}×{} exceeds the limit of {} bytes",
                    raw.out_width, raw.out_height, components, limits.max_output_bytes
                ),
            )
        })?;
    let size = usize::try_from(size)
        .map_err(|_| Error::new(ErrorKind::Limit, "output does not fit in the address space"))?;

    decoder
        .start()
        .map_err(|()| Error::from_report(decoder.report()))?;
    let mut data_out = Vec::new();
    data_out.try_reserve_exact(size).map_err(|_| {
        Error::new(
            ErrorKind::Limit,
            format!("no memory for output of {size} bytes"),
        )
    })?;
    data_out.resize(size, 0);
    decoder
        .read(&mut data_out)
        .map_err(|()| Error::from_report(decoder.report()))?;

    let color = match raw.out_color {
        ffi::COLOR_GRAY => OutColor::Gray,
        ffi::COLOR_RGB => OutColor::Rgb,
        ffi::COLOR_CMYK => OutColor::Cmyk,
        _ => OutColor::Other { components },
    };
    Ok(Decoded {
        width: raw.out_width,
        height: raw.out_height,
        color,
        data: data_out,
        warnings: decoder.report().warnings(),
        warning_count: decoder.report().warning_count(),
        warning_codes: decoder.report().warning_codes(),
    })
}

/// Pixel layout for compression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pixels {
    Gray,
    Rgb,
    Cmyk,
}

impl Pixels {
    fn components(self) -> usize {
        match self {
            Pixels::Gray => 1,
            Pixels::Rgb => 3,
            Pixels::Cmyk => 4,
        }
    }
}

/// Chroma subsampling for YCbCr and YCCK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subsampling {
    S444,
    S422,
    /// Default of libjpeg and `cjpeg`.
    S420,
}

/// Image to compress: rows from top to bottom without padding.
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub data: &'a [u8],
}

/// Compression parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EncodeOptions {
    /// 1..=100, default 75, as in `cjpeg`.
    pub quality: u8,
    /// Subsampling of component 0 (and K of YCCK); for gray and without YCC everything is 1×1.
    pub subsampling: Subsampling,
    /// `None`: RGB gives YCbCr, CMYK stays as it is; `Some(true)` is YCbCr/YCCK,
    /// `Some(false)` is no conversion.
    pub ycc: Option<bool>,
    /// JFIF density in dots per inch; `None` is 1:1 without units, as in `cjpeg`.
    /// JFIF is written for gray and YCbCr only.
    pub dpi: Option<u16>,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions {
            quality: 75,
            subsampling: Subsampling::S420,
            ycc: None,
            dpi: None,
        }
    }
}

/// Compresses an image into a baseline JPEG (`jpeg_set_defaults`,
/// `jpeg_set_quality(q, TRUE)`). The markers are only those that libjpeg writes: JFIF
/// for gray and YCbCr, Adobe for RGB without YCC, CMYK and YCCK. CMYK is written as given.
/// An output over `c_ulong::MAX` bytes (on Windows, 4 GiB less one byte) gives
/// [`ErrorKind::Limit`]: libjpeg returns the size as `unsigned long`.
pub fn encode(image: &Image<'_>, options: &EncodeOptions) -> Result<Vec<u8>, Error> {
    let usage = |m: String| Error::new(ErrorKind::Usage, m);
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|n| n.checked_mul(image.pixels.components()));
    if image.width != 0 && image.height != 0 && expected != Some(image.data.len()) {
        return Err(usage(format!(
            "data length {} is not {}×{}×{}",
            image.data.len(),
            image.width,
            image.height,
            image.pixels.components()
        )));
    }
    let args = encode_args(image.width, image.height, image.pixels, options)?;
    ffi::encode(image.data, &args).map_err(|report| Error::from_report(&report))
}

/// Profile data in one APP2 `ICC_PROFILE` marker: 65 533 bytes of marker data without the
/// 14 bytes of the signature `ICC_PROFILE\0`, the chunk number and the chunk count (ICC.1:2022,
/// Annex B.4).
pub const ICC_CHUNK: usize = 65_519;

/// At most 255 APP2 chunks: the chunk number and the chunk count are one byte each (ICC.1:2022,
/// Annex B.4).
pub const ICC_CHUNKS_MAX: usize = 255;

/// APP2 marker bytes of a profile of length `len`: the profile plus 18 bytes per chunk: marker (2),
/// length (2), signature with the chunk number and the chunk count (14) (brief S1-78, P1, item 4).
pub fn icc_markers_size(len: usize) -> u64 {
    let chunks = len.div_ceil(ICC_CHUNK) as u64;
    (len as u64).saturating_add(18 * chunks)
}

/// An ICC profile for APP2: not empty, at most [`ICC_CHUNKS_MAX`] chunks.
fn check_icc(icc: Option<&[u8]>) -> Result<&[u8], Error> {
    match icc {
        None => Ok(&[]),
        Some([]) => Err(Error::new(ErrorKind::Usage, "ICC profile is empty")),
        Some(icc) if icc.len().div_ceil(ICC_CHUNK) > ICC_CHUNKS_MAX => Err(Error::new(
            ErrorKind::Usage,
            format!(
                "ICC profile of {} bytes exceeds {} APP2 chunks of {ICC_CHUNK}",
                icc.len(),
                ICC_CHUNKS_MAX
            ),
        )),
        Some(icc) => Ok(icc),
    }
}

/// [`encode`] with an ICC profile in APP2 `ICC_PROFILE` markers (ICC.1:2022, Annex B.4; brief
/// S1-78, P1): the markers go after JFIF or Adobe, before the tables. `None` gives the same bytes
/// as
/// [`encode`]. An empty profile and a profile of more than 255 chunks give [`ErrorKind::Usage`].
pub fn encode_with_icc(
    image: &Image<'_>,
    options: &EncodeOptions,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, Error> {
    let icc = check_icc(icc)?;
    if icc.is_empty() {
        return encode(image, options);
    }
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|n| n.checked_mul(image.pixels.components()));
    if image.width != 0 && image.height != 0 && expected != Some(image.data.len()) {
        return Err(Error::new(
            ErrorKind::Usage,
            format!(
                "data length {} is not {}×{}×{}",
                image.data.len(),
                image.width,
                image.height,
                image.pixels.components()
            ),
        ));
    }
    let args = encode_args(image.width, image.height, image.pixels, options)?;
    ffi::encode_icc(image.data, &args, icc).map_err(|report| Error::from_report(&report))
}

/// Checking the compression parameters and the shim numbers, shared by [`encode`] and [`Encoder`].
fn encode_args(
    width: u32,
    height: u32,
    pixels: Pixels,
    options: &EncodeOptions,
) -> Result<ffi::EncodeArgs, Error> {
    let usage = |m: String| Error::new(ErrorKind::Usage, m);
    if width == 0 || height == 0 {
        return Err(usage(format!("zero size {width}×{height}")));
    }
    if !(1..=100).contains(&options.quality) {
        return Err(usage(format!(
            "quality {} is outside 1..=100",
            options.quality
        )));
    }
    let jfif = match (pixels, options.ycc) {
        (Pixels::Gray, Some(true)) => {
            return Err(usage("gray has no YCC".to_string()));
        }
        (Pixels::Gray, _) => true,
        (Pixels::Rgb, None | Some(true)) => true,
        (Pixels::Rgb, Some(false)) | (Pixels::Cmyk, _) => false,
    };
    if options.dpi == Some(0) {
        return Err(usage("density is 0 dots per inch".to_string()));
    }
    if options.dpi.is_some() && !jfif {
        return Err(usage(
            "dpi is written to JFIF, and JFIF exists only for gray and YCbCr".to_string(),
        ));
    }
    Ok(ffi::EncodeArgs {
        width,
        height,
        pixels: match pixels {
            Pixels::Gray => 0,
            Pixels::Rgb => 1,
            Pixels::Cmyk => 2,
        },
        quality: i32::from(options.quality),
        subsampling: match options.subsampling {
            Subsampling::S444 => 0,
            Subsampling::S422 => 1,
            Subsampling::S420 => 2,
        },
        ycc: match options.ycc {
            None => -1,
            Some(false) => 0,
            Some(true) => 1,
        },
        dpi: options.dpi.map_or(0, u32::from),
        progressive: false,
        lossless: false,
        out_cap: 0,
    })
}

/// Row-wise compression (brief S1-36, R5): the same parameters and the same bytes as [`encode`] on
/// the whole image, but the rows are fed in parts and the output is taken after each
/// call ([`Encoder::output`], [`Encoder::consume`]), so memory does not grow with the height.
pub struct Encoder {
    stream: ffi::Stream,
    width: u32,
    height: u32,
    components: usize,
    /// Rows fed so far.
    rows: u32,
}

impl Encoder {
    /// Starts compressing an image `width × height` of layout `pixels`.
    pub fn new(
        width: u32,
        height: u32,
        pixels: Pixels,
        options: &EncodeOptions,
    ) -> Result<Encoder, Error> {
        Encoder::with_icc(width, height, pixels, options, None)
    }

    /// [`Encoder::new`] with an ICC profile in APP2 markers: the same bytes as
    /// [`encode_with_icc`] (brief S1-78, P1); `None` gives the same as [`Encoder::new`].
    pub fn with_icc(
        width: u32,
        height: u32,
        pixels: Pixels,
        options: &EncodeOptions,
        icc: Option<&[u8]>,
    ) -> Result<Encoder, Error> {
        let icc = check_icc(icc)?;
        let args = encode_args(width, height, pixels, options)?;
        let stream =
            ffi::Stream::start_icc(&args, icc).map_err(|report| Error::from_report(&report))?;
        Ok(Encoder {
            stream,
            width,
            height,
            components: pixels.components(),
            rows: 0,
        })
    }

    /// The next rows from top to bottom in sequence, without padding; the number of rows is the
    /// length of `data` divided by the bytes per row, not more than the rows left.
    pub fn write_rows(&mut self, data: &[u8]) -> Result<(), Error> {
        let usage = |m: String| Error::new(ErrorKind::Usage, m);
        let stride = (self.width as usize).saturating_mul(self.components);
        if stride == 0 || !data.len().is_multiple_of(stride) {
            return Err(usage(format!(
                "length {} is not a multiple of the row of {stride} bytes",
                data.len()
            )));
        }
        let rows = u32::try_from(data.len() / stride).unwrap_or(u32::MAX);
        if rows > self.height - self.rows {
            return Err(usage(format!(
                "rows {rows} exceed the remaining {}",
                self.height - self.rows
            )));
        }
        self.stream.write(data).map_err(Error::from_report)?;
        self.rows += rows;
        Ok(())
    }

    /// End of compression: all rows are fed; the last bytes are in [`Encoder::output`].
    pub fn finish(&mut self) -> Result<(), Error> {
        if self.rows != self.height {
            return Err(Error::new(
                ErrorKind::Usage,
                format!("rows supplied: {} of {}", self.rows, self.height),
            ));
        }
        self.stream.finish().map_err(Error::from_report)
    }

    /// Bytes accumulated since the last [`Encoder::consume`].
    pub fn output(&self) -> &[u8] {
        self.stream.output()
    }

    /// Forgets the accumulated bytes (the caller has already written them).
    pub fn consume(&mut self) {
        self.stream.clear();
    }
}

/// Compression parameters with a table scale (brief S1-56, T7), like the DCT of gs `pdfwrite`
/// (`research/24` §10.10.2): the Adobe marker always, no JFIF, standard Huffman
/// tables, baseline JPEG.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScaledOptions {
    /// Scale of the ITU-T T.81 Annex K tables in percent: an element is ⌊(Kᵢ·scale + 50)/100⌋,
    /// clamped to [1, 255] (`jpeg_set_linear_quality(scale, TRUE)`, `libjpeg.txt`).
    pub scale: u16,
    /// Subsampling of components 0 and 3 (Y and K of YCCK, C and K of CMYK, L of Lab); the others
    /// are 1×1,
    /// in any space, as in gs (`[2 1 1 2]` is [`Subsampling::S420`]).
    pub subsampling: Subsampling,
    /// `None`: RGB gives YCbCr, CMYK stays as it is; `Some(true)` is YCbCr/YCCK, `Some(false)` is
    /// no conversion. The transform code is in the Adobe marker.
    pub ycc: Option<bool>,
}

/// Compresses an image with a table scale: the same bytes as [`Encoder::new_scaled`]
/// with all rows at once.
pub fn encode_scaled(image: &Image<'_>, options: &ScaledOptions) -> Result<Vec<u8>, Error> {
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|n| n.checked_mul(image.pixels.components()));
    if image.width != 0 && image.height != 0 && expected != Some(image.data.len()) {
        return Err(Error::new(
            ErrorKind::Usage,
            format!(
                "data length {} is not {}×{}×{}",
                image.data.len(),
                image.width,
                image.height,
                image.pixels.components()
            ),
        ));
    }
    let mut encoder = Encoder::new_scaled(image.width, image.height, image.pixels, options)?;
    encoder.write_rows(image.data)?;
    encoder.finish()?;
    Ok(encoder.output().to_vec())
}

impl Encoder {
    /// Starts compression with a table scale ([`ScaledOptions`]); rows and output are as in
    /// [`Encoder::new`].
    pub fn new_scaled(
        width: u32,
        height: u32,
        pixels: Pixels,
        options: &ScaledOptions,
    ) -> Result<Encoder, Error> {
        let usage = |m: String| Error::new(ErrorKind::Usage, m);
        if width == 0 || height == 0 {
            return Err(usage(format!("zero size {width}×{height}")));
        }
        if pixels == Pixels::Gray && options.ycc == Some(true) {
            return Err(usage("gray has no YCC".to_string()));
        }
        let args = ffi::ScaledArgs {
            width,
            height,
            pixels: match pixels {
                Pixels::Gray => 0,
                Pixels::Rgb => 1,
                Pixels::Cmyk => 2,
            },
            scale: i32::from(options.scale),
            subsampling: match options.subsampling {
                Subsampling::S444 => 0,
                Subsampling::S422 => 1,
                Subsampling::S420 => 2,
            },
            ycc: match options.ycc {
                None => -1,
                Some(false) => 0,
                Some(true) => 1,
            },
        };
        let stream =
            ffi::Stream::start_scaled(&args).map_err(|report| Error::from_report(&report))?;
        Ok(Encoder {
            stream,
            width,
            height,
            components: pixels.components(),
            rows: 0,
        })
    }
}
