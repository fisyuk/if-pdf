//! Images and ICC profiles (brief S1-27, R13–R15, part 4): JPEG — bytes as is (`DCTDecode`), PNG
//! and raw samples — row by row into Flate at the first commit, explicit masks, soft masks and a
//! colour key mask, a stencil mask; an ICC profile passes `ifpdf_icc` before writing. `draw.image`
//! reads only the header and checks the limits.
use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ifpdf_cos::{Bytes, ObjId, Object, Put, StreamData, Version};
use sha2::{Digest, Sha256};

use crate::draw::{Bound, Commit, Draw, InkId, LayerId, SetId};
use crate::error::{Error, ErrorKind, Warning, limit, unsupported, usage, warning};
use crate::pdf::{dict, name};
use crate::version::{self, Feature};

/// An ICC profile of the registry (R15).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct IccId {
    pub(crate) draw: u64,
    pub(crate) index: u32,
}

/// An image of the registry (R13, R14): the object comes with the first commit that places it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ImageId {
    pub(crate) draw: u64,
    pub(crate) index: u32,
}

/// Image profile: embedded in the file, none, or a registry profile.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum IccChoice {
    /// The file profile (JPEG APP2, PNG `iCCP`), if `ifpdf_icc` accepted it.
    #[default]
    Embedded,
    /// No profile: a Device space by the number of components.
    Ignore,
    /// Registry profile; the number of channels is that of the image.
    Use(IccId),
}

/// Inversion of CMYK and YCCK in JPEG (R13, decision 9).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Inverted {
    /// The Photoshop rule: if the Adobe APP14 marker is present, the data are inverted,
    /// `/Decode [1 0 1 0 1 0 1 0]`; if not, no `/Decode`.
    #[default]
    Auto,
    /// Inverted: `/Decode [1 0 …]`.
    Yes,
    /// As is (own JPEGs from `ifpdf_jpeg::encode`).
    No,
}

/// Image parameters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ImageOptions {
    /// `/Interpolate true`.
    pub interpolate: bool,
    /// `/OC` is a registry layer (PDF 1.5).
    pub layer: Option<LayerId>,
    pub icc: IccChoice,
    pub cmyk_inverted: Inverted,
}

/// Space of the raw samples.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawSpace {
    Gray,
    Rgb,
    Cmyk,
    /// Registry Lab (D50); values as for `Paint::Lab` before the `/Decode` encoding.
    Lab,
    Icc(IccId),
    /// A colourant: one component, the tint.
    Ink(InkId),
    /// A set: the components are the tints of the members in order.
    Set(SetId),
}

/// A mask of raw samples of the same size as the image.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RawMask {
    /// An explicit mask (§8.9.6.3), 1 bit, rows padded to bytes: bit 1 means the image
    /// is painted (`/Decode [1 0]`).
    Hard(Arc<[u8]>),
    /// A soft mask `/SMask` (DeviceGray) with bit depth `bpc`.
    Soft { bpc: u8, data: Arc<[u8]> },
}

/// Raw samples (marks: barcode, raster logo): rows from top to bottom, each
/// padded to a byte.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawImage {
    pub width: u32,
    pub height: u32,
    /// 1, 2, 4, 8 or 16.
    pub bpc: u8,
    pub space: RawSpace,
    pub data: Arc<[u8]>,
    pub mask: Option<RawMask>,
}

/// Source of the image.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImageSource {
    Jpeg(Arc<[u8]>),
    Png(Arc<[u8]>),
    Raw(RawImage),
}

/// Result of registration: number, size, colour components, bit depth and warnings
/// (`draw.png_color`, `draw.icc_ignored`, `draw.jpeg_icc`).
#[derive(Clone, Debug, PartialEq)]
pub struct ImageInfo {
    pub id: ImageId,
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub bpc: u8,
    pub warnings: Vec<Warning>,
}

/// A registry profile: bytes, the number of channels, the header version, the `[/ICCBased s]`
/// object.
#[derive(Clone, Debug)]
pub(crate) struct IccEntry {
    bytes: Arc<[u8]>,
    /// The fingerprint of the profile bytes (`icc_digest`): the registry key and the check against
    /// the ICCBased alternate colour space of the colourants of an existing document.
    digest: [u8; 32],
    channels: u8,
    version: Version,
    space: Option<ObjId>,
}

/// The image space in the registry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Space {
    Gray,
    Rgb,
    Cmyk,
    Lab,
    Icc(u32),
    Ink(u32),
    Set(u32),
    /// `[/Indexed base hival lookup]`.
    Indexed(Box<Space>, Vec<u8>),
}

/// PNG transparency.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Alpha {
    None,
    /// The alpha channel in the samples (grey+A, RGBA).
    Channel,
    /// Alpha by palette indices (the palette's `tRNS`).
    Palette(Vec<u8>),
}

/// The image data before writing.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Body {
    Jpeg {
        data: Arc<[u8]>,
        progressive: bool,
        decode: bool,
    },
    Png {
        data: Arc<[u8]>,
        interlaced: bool,
        alpha: Alpha,
    },
    Raw {
        data: Arc<[u8]>,
        mask: Option<RawMask>,
    },
    Stencil {
        bits: Arc<[u8]>,
    },
}

/// A parsed image: width, height, bit depth, space, colour key mask, data.
type Prepared = (u32, u32, u8, Option<Space>, Option<Vec<u16>>, Body);

/// An image stream: data, filter, mask (compressed bytes, bit depth, whether explicit).
type Written = (StreamData, &'static str, Option<(Vec<u8>, u8, bool)>);

/// The registry's image.
#[derive(Clone, Debug)]
pub(crate) struct ImageEntry {
    width: u32,
    height: u32,
    bpc: u8,
    /// `None` for a stencil mask.
    pub(crate) space: Option<Space>,
    /// The colour key mask `/Mask [min max …]` (§8.9.6.4).
    key: Option<Vec<u16>>,
    interpolate: bool,
    layer: Option<u32>,
    body: Body,
    id: Option<ObjId>,
}

impl ImageEntry {
    pub(crate) fn is_stencil(&self) -> bool {
        matches!(self.body, Body::Stencil { .. })
    }
}

fn input(code: &'static str, message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Input, code, message)
}

fn be16(data: &[u8], at: usize) -> Option<usize> {
    let bytes: [u8; 2] = data.get(at..at + 2)?.try_into().ok()?;
    Some(usize::from(u16::from_be_bytes(bytes)))
}

/// Bytes per row: ⌈width × components × bit depth / 8⌉.
fn row_bytes(width: u32, components: u8, bpc: u8) -> Option<usize> {
    let bits = u64::from(width)
        .checked_mul(u64::from(components))?
        .checked_mul(u64::from(bpc))?;
    usize::try_from(bits.div_ceil(8)).ok()
}

/// Data samples in total: row × height.
fn data_bytes(width: u32, height: u32, components: u8, bpc: u8) -> Option<usize> {
    row_bytes(width, components, bpc)?.checked_mul(usize::try_from(height).ok()?)
}

/// A fingerprint for finding an identical one (identical bytes and parameters — one object). The
/// fingerprint of the ICC profile bytes: the registry key (R15) and the ICCBased check of the
/// colourants of an existing document (R8).
pub(crate) fn icc_digest(bytes: &[u8]) -> [u8; 32] {
    digest(&[b"icc", bytes])
}

fn digest(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// JPEG segments by own walk (R13): SOI … EOI, lengths within the data, after SOS — the entropy
/// data up to the next marker. The result is a profile from the APP2 `ICC_PROFILE` pieces
/// (`Ok(None)` — no pieces, `Err` — the pieces are incomplete or contradict).
fn jpeg_markers(
    data: &[u8],
    warnings: &mut Vec<Warning>,
) -> Result<Result<Option<Vec<u8>>, String>, Error> {
    let truncated = || {
        input(
            "draw.jpeg_truncated",
            "JPEG is truncated: no EOI or a segment goes past the end of the data",
        )
    };
    if !data.starts_with(&[0xff, 0xd8]) {
        return Err(input("draw.jpeg", "no SOI marker"));
    }
    let mut chunks: BTreeMap<u8, &[u8]> = BTreeMap::new();
    let mut count: Option<u8> = None;
    let mut broken: Option<String> = None;
    let mut at = 2;
    let mut extraneous = 0usize;
    loop {
        // Non-`FF` bytes before a marker are skipped, as in libjpeg-turbo (`next_marker`: 'Skip any
        // non-FF bytes', the warning `JWRN_EXTRANEOUS_DATA`; diff review of part 2, item 9): the
        // `ifpdf_jpeg` header accepts such a file. The skip is with the warning
        // `draw.jpeg_extraneous` (re-review, minor item 9).
        let skip = data
            .get(at..)
            .and_then(|rest| rest.iter().position(|byte| *byte == 0xff))
            .ok_or_else(truncated)?;
        at += skip;
        extraneous += skip;
        while data.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *data.get(at).ok_or_else(truncated)?;
        at += 1;
        match marker {
            0xd9 => break,
            0x01 | 0xd0..=0xd7 => continue,
            0xd8 => return Err(input("draw.jpeg", "second SOI")),
            _ => {}
        }
        let length = be16(data, at).ok_or_else(truncated)?;
        if length < 2 {
            return Err(input("draw.jpeg", format!("segment length {length}")));
        }
        let end = at.checked_add(length).ok_or_else(truncated)?;
        let body = data.get(at + 2..end).ok_or_else(truncated)?;
        if marker == 0xe2 && body.starts_with(b"ICC_PROFILE\0") {
            match (body.get(12), body.get(13), body.get(14..)) {
                (Some(&seq), Some(&total), Some(piece)) => {
                    if seq == 0 || seq > total || count.is_some_and(|known| known != total) {
                        broken = Some(format!("ICC chunk {seq} of {total} is out of range"));
                    } else if chunks.insert(seq, piece).is_some() {
                        broken = Some(format!("ICC chunk {seq} is repeated"));
                    }
                    count = Some(total);
                }
                _ => broken = Some("ICC chunk without a number".into()),
            }
        }
        at = end;
        if marker == 0xda {
            // Entropy data: `FF 00` is a data byte, `FF D0…D7` is RST, `FF FF` is fill before a
            // marker; anything else is the next marker.
            loop {
                let offset = data
                    .get(at..)
                    .and_then(|rest| rest.iter().position(|byte| *byte == 0xff))
                    .ok_or_else(truncated)?;
                let p = at + offset;
                match data.get(p + 1) {
                    None => return Err(truncated()),
                    Some(0x00 | 0xd0..=0xd7) => at = p + 2,
                    Some(0xff) => at = p + 1,
                    Some(_) => {
                        at = p;
                        break;
                    }
                }
            }
        }
    }
    if extraneous > 0 {
        warnings.push(warning(
            "draw.jpeg_extraneous",
            format!(
                "{extraneous} non-FF bytes before the JPEG markers are skipped, as libjpeg-turbo does"
            ),
        ));
    }
    if let Some(reason) = broken {
        return Ok(Err(reason));
    }
    let Some(total) = count else {
        return Ok(Ok(None));
    };
    if chunks.len() != usize::from(total) {
        return Ok(Err(format!(
            "ICC chunks {} of {total}: a chunk is missing",
            chunks.len()
        )));
    }
    Ok(Ok(Some(
        chunks
            .values()
            .flat_map(|piece| piece.iter())
            .copied()
            .collect(),
    )))
}

fn png_error(error: png::DecodingError) -> Error {
    match error {
        png::DecodingError::LimitsExceeded => limit(
            "draw.decode_buffer_bytes",
            "PNG: decompression buffer exceeds the limit",
        ),
        other => input("draw.png", format!("PNG: {other}")),
    }
}

/// The compressed `size` within the `file_bytes` of the document (`cap`).
fn within_cap(size: usize, cap: usize) -> Result<(), Error> {
    if size > cap {
        return Err(limit(
            "draw.file_bytes",
            format!("compressed image exceeds the document limit of {cap} bytes"),
        ));
    }
    Ok(())
}

/// Flate compression as in the S1-25 write (`ZlibEncoder`, `Compression::default()`, a new
/// compressor per stream) with a check of the compressed total against the `file_bytes` of the
/// document as it goes.
struct Packer {
    color: ZlibEncoder<Vec<u8>>,
    alpha: Option<ZlibEncoder<Vec<u8>>>,
    cap: usize,
}

impl Packer {
    fn new(alpha: bool, cap: usize) -> Packer {
        let encoder = || ZlibEncoder::new(Vec::new(), Compression::default());
        Packer {
            color: encoder(),
            alpha: alpha.then(encoder),
            cap,
        }
    }

    fn check(&self) -> Result<(), Error> {
        within_cap(
            self.color.get_ref().len()
                + self.alpha.as_ref().map_or(0, |alpha| alpha.get_ref().len()),
            self.cap,
        )
    }

    fn color(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.color
            .write_all(bytes)
            .map_err(|error| input("draw.image", format!("compression: {error}")))?;
        self.check()
    }

    fn alpha(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if let Some(alpha) = self.alpha.as_mut() {
            alpha
                .write_all(bytes)
                .map_err(|error| input("draw.image", format!("compression: {error}")))?;
        }
        self.check()
    }

    fn finish(self) -> Result<(Vec<u8>, Option<Vec<u8>>), Error> {
        let fail = |error: std::io::Error| input("draw.image", format!("compression: {error}"));
        let cap = self.cap;
        let color = self.color.finish().map_err(fail)?;
        let alpha = match self.alpha {
            Some(alpha) => Some(alpha.finish().map_err(fail)?),
            None => None,
        };
        let total = color.len() + alpha.as_ref().map_or(0, Vec::len);
        within_cap(total, cap)?;
        Ok((color, alpha))
    }
}

/// The bytes in rows of 64 KiB into the packer.
fn pack_all(packer: &mut Packer, data: &[u8]) -> Result<(), Error> {
    for chunk in data.chunks(1 << 16) {
        packer.color(chunk)?;
    }
    Ok(())
}

/// The palette samples of a row (bit depth 1, 2, 4, 8) → alpha by the `tRNS` table.
fn palette_alpha(row: &[u8], width: usize, depth: u8, table: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let per_byte = 8 / usize::from(depth);
    let mask = u8::MAX >> (8 - depth);
    for x in 0..width {
        let byte = row.get(x / per_byte).copied().unwrap_or(0);
        let shift = 8 - usize::from(depth) * (x % per_byte + 1);
        let index = usize::from((byte >> shift) & mask);
        out.push(table.get(index).copied().unwrap_or(u8::MAX));
    }
}

/// A grey+A or RGBA row → colour and alpha.
fn split_alpha(
    row: &[u8],
    channels: usize,
    sample: usize,
    color: &mut Vec<u8>,
    alpha: &mut Vec<u8>,
) {
    color.clear();
    alpha.clear();
    let pixel = (channels + 1) * sample;
    for chunk in row.chunks_exact(pixel) {
        let (left, right) = chunk.split_at(channels * sample);
        color.extend_from_slice(left);
        alpha.extend_from_slice(right);
    }
}

impl Draw {
    /// ICC profile (R15): `ifpdf_icc::Profile::from_bytes` with the limit `icc_bytes`;
    /// a refusal is `Input` `draw.icc`; a space that is not `GRAY`, `RGB `, `CMYK` gives
    /// `Unsupported` `draw.icc_space`; class `link`, `abst`, `nmcl` gives `Unsupported`
    /// `draw.icc_class`. The same bytes give the same `IccId`.
    pub fn icc(&mut self, bytes: Arc<[u8]>) -> Result<IccId, Error> {
        let index = self.icc_index(bytes)?;
        Ok(IccId {
            draw: self.id,
            index,
        })
    }

    fn icc_index(&mut self, bytes: Arc<[u8]>) -> Result<u32, Error> {
        let key = icc_digest(&bytes);
        if let Some(&index) = self.icc_keys.get(&key) {
            return Ok(index);
        }
        let limits = ifpdf_icc::Limits {
            max_profile_bytes: self.limits.icc_bytes,
            ..ifpdf_icc::Limits::default()
        };
        let profile = ifpdf_icc::Profile::from_bytes(&bytes, &limits).map_err(|error| {
            let kind = if error.kind == ifpdf_icc::ErrorKind::Limit {
                ErrorKind::Limit
            } else {
                ErrorKind::Input
            };
            Error::new(kind, "draw.icc", format!("ICC profile: {}", error.message))
        })?;
        use ifpdf_icc::{Class, ColorSpace};
        if matches!(
            profile.class(),
            Class::Link | Class::Abstract | Class::NamedColor
        ) {
            return Err(unsupported(
                "draw.icc_class",
                format!(
                    "profile class {:?}: ICCBased describes a space, not a link",
                    profile.class()
                ),
            ));
        }
        let channels = match profile.color_space() {
            ColorSpace::Gray => 1,
            ColorSpace::Rgb => 3,
            ColorSpace::Cmyk => 4,
            other => {
                return Err(unsupported(
                    "draw.icc_space",
                    format!("profile space {other:?}: only GRAY, RGB, CMYK"),
                ));
            }
        };
        if profile.channels().is_some_and(|known| known != channels) {
            return Err(input(
                "draw.icc",
                "profile channel count does not agree with the space",
            ));
        }
        // The header version: byte 8 is the major one, the high nibble of byte 9 the minor one
        // (R5).
        let major = bytes.get(8).copied().unwrap_or(0);
        let minor = bytes.get(9).copied().unwrap_or(0) >> 4;
        let index = u32::try_from(self.iccs.len())
            .map_err(|_| limit("draw.icc", "profile number is outside u32"))?;
        self.icc_keys.insert(key, index);
        self.iccs.push(IccEntry {
            bytes,
            digest: key,
            channels,
            version: version::of_icc(major, minor),
            space: None,
        });
        Ok(index)
    }

    pub(crate) fn own_icc(&self, id: IccId) -> Result<u32, Error> {
        if id.draw != self.id || id.index as usize >= self.iccs.len() {
            return Err(usage("draw.wrong_draw", "profile of another registry"));
        }
        Ok(id.index)
    }

    /// Fingerprint of a registry profile.
    pub(crate) fn icc_digest(&self, index: u32) -> Result<[u8; 32], Error> {
        self.iccs
            .get(index as usize)
            .map(|entry| entry.digest)
            .ok_or_else(|| usage("draw.wrong_draw", "profile of another registry"))
    }

    pub(crate) fn icc_channels(&self, index: u32) -> Result<u8, Error> {
        self.iccs
            .get(index as usize)
            .map(|entry| entry.channels)
            .ok_or_else(|| usage("draw.wrong_draw", "profile of another registry"))
    }

    /// Bytes of a registry profile (output intent, brief S1-45, R3).
    pub(crate) fn icc_bytes(&self, index: u32) -> Result<Arc<[u8]>, Error> {
        self.iccs
            .get(index as usize)
            .map(|entry| entry.bytes.clone())
            .ok_or_else(|| usage("draw.wrong_draw", "profile of another registry"))
    }

    pub(crate) fn own_image(&self, id: ImageId) -> Result<u32, Error> {
        if id.draw != self.id || id.index as usize >= self.images.len() {
            return Err(usage("draw.wrong_draw", "image of another registry"));
        }
        Ok(id.index)
    }

    pub(crate) fn image_entry(&self, index: u32) -> Result<&ImageEntry, Error> {
        self.images
            .get(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "image of another registry"))
    }

    /// File profile by the choice `options.icc`: `Some(number)` gives `ICCBased`; a profile
    /// that is not accepted or has another number of channels gives a warning and Device.
    fn image_icc(
        &mut self,
        embedded: Option<Vec<u8>>,
        choice: IccChoice,
        channels: u8,
        warnings: &mut Vec<Warning>,
    ) -> Result<Option<u32>, Error> {
        match choice {
            IccChoice::Ignore => Ok(None),
            IccChoice::Use(id) => {
                let index = self.own_icc(id)?;
                if self.icc_channels(index)? != channels {
                    return Err(usage(
                        "draw.icc_channels",
                        format!(
                            "profile has {} channels, image has {channels}",
                            self.icc_channels(index)?
                        ),
                    ));
                }
                Ok(Some(index))
            }
            IccChoice::Embedded => {
                let Some(bytes) = embedded else {
                    return Ok(None);
                };
                match self.icc_index(Arc::from(bytes)) {
                    Ok(index) if self.icc_channels(index)? == channels => Ok(Some(index)),
                    Ok(_) => {
                        warnings.push(warning(
                            "draw.icc_ignored",
                            "embedded profile with a different channel count: Device space",
                        ));
                        Ok(None)
                    }
                    Err(error) => {
                        warnings.push(warning(
                            "draw.icc_ignored",
                            format!("embedded profile is not accepted ({error}): Device space"),
                        ));
                        Ok(None)
                    }
                }
            }
        }
    }

    /// Side and samples within limits (`Limit` before allocation).
    fn image_size(&self, width: u32, height: u32, components: u8) -> Result<(), Error> {
        if width == 0 || height == 0 {
            return Err(input("draw.image", format!("size {width} × {height}")));
        }
        let side = u64::from(width.max(height));
        if side > self.limits.image_dimension {
            return Err(limit(
                "draw.image_dimension",
                format!("side {side} exceeds {}", self.limits.image_dimension),
            ));
        }
        // The product is checked: 2³⁰ × 2³⁰ × 16 is outside u64 (diff review of part 2, item 6).
        let samples = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(u64::from(components)));
        match samples {
            Some(samples) if samples <= self.limits.image_samples => Ok(()),
            _ => Err(limit(
                "draw.image_samples",
                format!(
                    "samples {width} × {height} × {components} exceed {}",
                    self.limits.image_samples
                ),
            )),
        }
    }

    /// An image (R13, R14): header and limits; decompression and compression happen in the first
    /// commit that places it. The same bytes and parameters give the same number.
    pub fn image(
        &mut self,
        source: ImageSource,
        options: &ImageOptions,
    ) -> Result<ImageInfo, Error> {
        let layer = options.layer.map(|id| self.own_layer(id)).transpose()?;
        let mut warnings = Vec::new();
        let (width, height, bpc, space, key, body) = match source {
            ImageSource::Jpeg(data) => self.jpeg(data, options, &mut warnings)?,
            ImageSource::Png(data) => self.png(data, options, &mut warnings)?,
            ImageSource::Raw(raw) => self.raw(raw)?,
        };
        let components = space.as_ref().map_or(1, |space| self.components(space));
        let entry = ImageEntry {
            width,
            height,
            bpc,
            space,
            key,
            interpolate: options.interpolate,
            layer,
            body,
            id: None,
        };
        let index = self.add_image(entry)?;
        Ok(ImageInfo {
            id: ImageId {
                draw: self.id,
                index,
            },
            width,
            height,
            components,
            bpc,
            warnings,
        })
    }

    /// A stencil mask (§8.9.6.2): 1 bit, rows padded to bytes; bit 1 paints with the current
    /// fill colour (`/ImageMask true /Decode [1 0]`).
    pub fn stencil(&mut self, width: u32, height: u32, bits: Arc<[u8]>) -> Result<ImageId, Error> {
        self.image_size(width, height, 1)?;
        let want = data_bytes(width, height, 1, 1)
            .ok_or_else(|| limit("draw.image_samples", "stencil mask size is outside usize"))?;
        if bits.len() != want {
            return Err(usage(
                "draw.image_data",
                format!("stencil mask bytes {}, need {want}", bits.len()),
            ));
        }
        let index = self.add_image(ImageEntry {
            width,
            height,
            bpc: 1,
            space: None,
            key: None,
            interpolate: false,
            layer: None,
            body: Body::Stencil { bits },
            id: None,
        })?;
        Ok(ImageId {
            draw: self.id,
            index,
        })
    }

    /// A registry entry; the same entry gives the same number.
    fn add_image(&mut self, entry: ImageEntry) -> Result<u32, Error> {
        let key = image_key(&entry);
        if let Some(&index) = self.image_keys.get(&key)
            && self
                .images
                .get(index as usize)
                .is_some_and(|known| same_image(known, &entry))
        {
            return Ok(index);
        }
        let index = u32::try_from(self.images.len())
            .map_err(|_| limit("draw.image", "image number is outside u32"))?;
        self.image_keys.insert(key, index);
        self.images.push(entry);
        Ok(index)
    }

    /// A colour component of the space.
    pub(crate) fn components(&self, space: &Space) -> u8 {
        match space {
            Space::Gray | Space::Ink(_) | Space::Indexed(..) => 1,
            Space::Rgb | Space::Lab => 3,
            Space::Cmyk => 4,
            Space::Icc(index) => self.icc_channels(*index).unwrap_or(0),
            Space::Set(index) => self
                .set_entry(*index)
                .map_or(0, |set| u8::try_from(set.members.len()).unwrap_or(u8::MAX)),
        }
    }

    fn jpeg(
        &mut self,
        data: Arc<[u8]>,
        options: &ImageOptions,
        warnings: &mut Vec<Warning>,
    ) -> Result<Prepared, Error> {
        let limits = ifpdf_jpeg::Limits {
            max_output_bytes: self.limits.image_samples,
            ..ifpdf_jpeg::Limits::default()
        };
        let header = ifpdf_jpeg::read_header(&data, &limits).map_err(|error| {
            let kind = if error.kind == ifpdf_jpeg::ErrorKind::Limit {
                ErrorKind::Limit
            } else {
                ErrorKind::Input
            };
            Error::new(kind, "draw.jpeg", format!("JPEG: {}", error.message))
        })?;
        self.image_size(header.width, header.height, header.components.max(1))?;
        let refuse = |what: String| Err(unsupported("draw.jpeg_unsupported", what));
        if header.precision != 8 {
            return refuse(format!("JPEG {} bits: 8 are accepted", header.precision));
        }
        if header.arithmetic {
            return refuse("JPEG with arithmetic coding".into());
        }
        if header.lossless {
            return refuse("lossless JPEG".into());
        }
        if !matches!(header.components, 1 | 3 | 4) {
            return refuse(format!("JPEG with {} components", header.components));
        }
        if header.color == ifpdf_jpeg::JpegColor::Unknown {
            return refuse("JPEG with unknown colour".into());
        }
        let embedded = match jpeg_markers(&data, warnings)? {
            Ok(profile) => profile,
            Err(reason) => {
                warnings.push(warning(
                    "draw.jpeg_icc",
                    format!("APP2 profile is not assembled ({reason}): without ICCBased"),
                ));
                None
            }
        };
        let icc = self.image_icc(embedded, options.icc, header.components, warnings)?;
        let space = match (icc, header.components) {
            (Some(index), _) => Space::Icc(index),
            (None, 1) => Space::Gray,
            (None, 3) => Space::Rgb,
            (None, _) => Space::Cmyk,
        };
        let decode = header.components == 4
            && match options.cmyk_inverted {
                Inverted::Auto => header.adobe_transform.is_some(),
                Inverted::Yes => true,
                Inverted::No => false,
            };
        Ok((
            header.width,
            header.height,
            8,
            Some(space),
            None,
            Body::Jpeg {
                data,
                progressive: header.progressive,
                decode,
            },
        ))
    }

    fn png(
        &mut self,
        data: Arc<[u8]>,
        options: &ImageOptions,
        warnings: &mut Vec<Warning>,
    ) -> Result<Prepared, Error> {
        let mut decoder = png::Decoder::new_with_limits(
            Cursor::new(data.as_ref()),
            png::Limits {
                bytes: self.limits.decode_buffer_bytes,
            },
        );
        decoder.set_transformations(png::Transformations::IDENTITY);
        let (width, height, depth, color, interlaced) = {
            let info = decoder.read_header_info().map_err(png_error)?;
            (
                info.width,
                info.height,
                info.bit_depth as u8,
                info.color_type,
                info.interlaced,
            )
        };
        let channels = match color {
            png::ColorType::Grayscale | png::ColorType::Indexed => 1u8,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
        };
        self.image_size(width, height, channels)?;
        if interlaced {
            let frame = data_bytes(width, height, channels, depth)
                .ok_or_else(|| limit("draw.decode_buffer_bytes", "frame is outside usize"))?;
            if frame > self.limits.decode_buffer_bytes {
                return Err(limit(
                    "draw.decode_buffer_bytes",
                    format!(
                        "interlaced PNG: frame of {frame} bytes exceeds {}",
                        self.limits.decode_buffer_bytes
                    ),
                ));
            }
        }
        let reader = decoder.read_info().map_err(png_error)?;
        let info = reader.info();
        let profile = info.icc_profile.as_ref().map(|bytes| bytes.to_vec());
        if profile.is_none()
            && (info.gama_chunk.is_some() || info.chrm_chunk.is_some() || info.srgb.is_some())
        {
            warnings.push(warning(
                "draw.png_color",
                "gAMA, cHRM or sRGB without iCCP are not taken into account",
            ));
        }
        let trns = info.trns.as_ref().map(|bytes| bytes.to_vec());
        let palette = info.palette.as_ref().map(|bytes| bytes.to_vec());
        drop(reader);
        let base_channels = if color == png::ColorType::Indexed {
            3
        } else {
            channels
                - u8::from(matches!(
                    color,
                    png::ColorType::GrayscaleAlpha | png::ColorType::Rgba
                ))
        };
        let icc = self.image_icc(profile, options.icc, base_channels, warnings)?;
        let device = |channels: u8| match (icc, channels) {
            (Some(index), _) => Space::Icc(index),
            (None, 1) => Space::Gray,
            (None, _) => Space::Rgb,
        };
        let mut key = None;
        let mut alpha = Alpha::None;
        let space = match color {
            png::ColorType::Indexed => {
                let palette =
                    palette.ok_or_else(|| input("draw.png", "PNG with a palette without PLTE"))?;
                if palette.is_empty() || palette.len() % 3 != 0 || palette.len() > 256 * 3 {
                    return Err(input("draw.png", "PLTE of the wrong length"));
                }
                if let Some(table) = trns {
                    alpha = Alpha::Palette(table);
                }
                Space::Indexed(Box::new(device(3)), palette)
            }
            png::ColorType::Grayscale | png::ColorType::Rgb => {
                if let Some(table) = trns {
                    let max = (1u32 << depth) - 1;
                    // `png` stores the `tRNS` of grey and RGB at a bit depth below 16 one byte per
                    // channel (the low byte of the value), at 16 — as big-endian pairs.
                    let values: Vec<u16> = if depth == 16 {
                        table
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|pair| u16::from_be_bytes(*pair))
                            .collect()
                    } else {
                        table.iter().map(|byte| u16::from(*byte)).collect()
                    };
                    if values.len() != usize::from(channels)
                        || values.iter().any(|value| u32::from(*value) > max)
                    {
                        return Err(input(
                            "draw.png",
                            format!(
                                "tRNS {values:?} is outside the bit depth {depth} or not per {channels} channels"
                            ),
                        ));
                    }
                    key = Some(values.iter().flat_map(|value| [*value, *value]).collect());
                }
                device(channels)
            }
            png::ColorType::GrayscaleAlpha | png::ColorType::Rgba => {
                alpha = Alpha::Channel;
                device(channels - 1)
            }
        };
        Ok((
            width,
            height,
            depth,
            Some(space),
            key,
            Body::Png {
                data,
                interlaced,
                alpha,
            },
        ))
    }

    fn raw(&mut self, raw: RawImage) -> Result<Prepared, Error> {
        let space = match raw.space {
            RawSpace::Gray => Space::Gray,
            RawSpace::Rgb => Space::Rgb,
            RawSpace::Cmyk => Space::Cmyk,
            RawSpace::Lab => Space::Lab,
            RawSpace::Icc(id) => Space::Icc(self.own_icc(id)?),
            RawSpace::Ink(id) => Space::Ink(self.own_ink(id)?),
            RawSpace::Set(id) => Space::Set(self.own_set(id)?),
        };
        if !matches!(raw.bpc, 1 | 2 | 4 | 8 | 16) {
            return Err(usage(
                "draw.image_bpc",
                format!("bit depth {}: allowed 1, 2, 4, 8, 16", raw.bpc),
            ));
        }
        let components = self.components(&space);
        self.image_size(raw.width, raw.height, components)?;
        let want = data_bytes(raw.width, raw.height, components, raw.bpc)
            .ok_or_else(|| limit("draw.image_samples", "data size is outside usize"))?;
        if raw.data.len() != want {
            return Err(usage(
                "draw.image_data",
                format!("sample bytes {}, need {want}", raw.data.len()),
            ));
        }
        match &raw.mask {
            None => {}
            Some(RawMask::Hard(bits)) => {
                let want = data_bytes(raw.width, raw.height, 1, 1).unwrap_or(usize::MAX);
                if bits.len() != want {
                    return Err(usage(
                        "draw.image_data",
                        format!("mask bytes {}, need {want}", bits.len()),
                    ));
                }
            }
            Some(RawMask::Soft { bpc, data }) => {
                if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
                    return Err(usage(
                        "draw.image_bpc",
                        format!("mask bit depth {bpc}: allowed 1, 2, 4, 8, 16"),
                    ));
                }
                let want = data_bytes(raw.width, raw.height, 1, *bpc).unwrap_or(usize::MAX);
                if data.len() != want {
                    return Err(usage(
                        "draw.image_data",
                        format!("soft mask bytes {}, need {want}", data.len()),
                    ));
                }
            }
        }
        Ok((
            raw.width,
            raw.height,
            raw.bpc,
            Some(space),
            None,
            Body::Raw {
                data: raw.data,
                mask: raw.mask,
            },
        ))
    }

    /// The space `[/ICCBased s]` of a profile: the stream `<< /N n /Alternate … >>` and the array,
    /// one object per profile (R15).
    pub(crate) fn icc_space(&mut self, c: &mut Commit<'_, '_>, index: u32) -> Result<ObjId, Error> {
        let entry = self
            .iccs
            .get(index as usize)
            .ok_or_else(|| usage("draw.wrong_draw", "profile of another registry"))?;
        c.need(Feature::IccBased);
        c.need_version(entry.version);
        if let Some(id) = entry.space {
            return Ok(id);
        }
        let alternate = match entry.channels {
            1 => "DeviceGray",
            3 => "DeviceRGB",
            _ => "DeviceCMYK",
        };
        let stream = c.add(Put::Stream {
            dict: dict(vec![
                ("N", Object::Int(i64::from(entry.channels))),
                ("Alternate", name(alternate)),
            ])?,
            data: StreamData::Plain(Bytes::from(entry.bytes.clone())),
        })?;
        let space = c.add(Put::Object(Object::Array(vec![
            name("ICCBased"),
            Object::Ref(stream),
        ])))?;
        if let Some(entry) = self.iccs.get_mut(index as usize) {
            entry.space = Some(space);
        }
        c.bound.push(Bound::Icc(index));
        Ok(space)
    }

    /// The image space as an object.
    fn space_object(&mut self, c: &mut Commit<'_, '_>, space: &Space) -> Result<Object, Error> {
        Ok(match space {
            Space::Gray => name("DeviceGray"),
            Space::Rgb => name("DeviceRGB"),
            Space::Cmyk => name("DeviceCMYK"),
            Space::Lab => Object::Ref(self.lab(c)?),
            Space::Icc(index) => Object::Ref(self.icc_space(c, *index)?),
            Space::Ink(index) => Object::Ref(self.ink_space(c, *index)?),
            Space::Set(index) => Object::Ref(self.set_space(c, *index)?),
            Space::Indexed(base, lookup) => {
                let base = self.space_object(c, base)?;
                let hival = lookup.len() / 3 - 1;
                Object::Array(vec![
                    name("Indexed"),
                    base,
                    Object::Int(hival as i64),
                    Object::Str(lookup.clone()),
                ])
            }
        })
    }

    /// The image object: written earlier or new (PNG decompression and compression happen here).
    pub(crate) fn forget_icc(&mut self, index: u32) {
        if let Some(entry) = self.iccs.get_mut(index as usize) {
            entry.space = None;
        }
    }

    pub(crate) fn forget_image(&mut self, index: u32) {
        if let Some(entry) = self.images.get_mut(index as usize) {
            entry.id = None;
        }
    }

    pub(crate) fn image_object(
        &mut self,
        c: &mut Commit<'_, '_>,
        index: u32,
    ) -> Result<ObjId, Error> {
        let entry = self.image_entry(index)?.clone();
        if let Some(id) = entry.id {
            return Ok(id);
        }
        c.need(Feature::Image);
        let cap = c.batch.store().limits().file_bytes;
        let mut pairs: Vec<(&str, Object)> = vec![
            ("Type", name("XObject")),
            ("Subtype", name("Image")),
            ("Width", Object::Int(i64::from(entry.width))),
            ("Height", Object::Int(i64::from(entry.height))),
        ];
        if let Some(space) = &entry.space {
            pairs.push(("ColorSpace", self.space_object(c, space)?));
        }
        pairs.push(("BitsPerComponent", Object::Int(i64::from(entry.bpc))));
        if entry.bpc == 16 {
            c.need(Feature::Bits16);
        }
        let (data, filter, extra): Written = match &entry.body {
            Body::Jpeg {
                data,
                progressive,
                decode,
            } => {
                if *progressive {
                    c.need(Feature::ProgressiveJpeg);
                }
                if *decode {
                    pairs.push((
                        "Decode",
                        crate::pdf::nums(&[1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0])?,
                    ));
                }
                let bytes = Bytes::from(data.clone());
                let whole = bytes.slice(0..bytes.len());
                (StreamData::Encoded(whole), "DCTDecode", None)
            }
            Body::Png {
                data,
                interlaced,
                alpha,
            } => {
                let (color, alpha_data) =
                    self.png_streams(&entry, data, *interlaced, alpha, cap)?;
                (
                    StreamData::Encoded(Bytes::from(color).slice_all()),
                    "FlateDecode",
                    alpha_data.map(|bytes| {
                        let bpc = if matches!(alpha, Alpha::Palette(_)) {
                            8
                        } else {
                            entry.bpc
                        };
                        (bytes, bpc, false)
                    }),
                )
            }
            Body::Raw { data, mask } => {
                let mut packer = Packer::new(false, cap);
                pack_all(&mut packer, data)?;
                let (color, _) = packer.finish()?;
                let extra = match mask {
                    None => None,
                    Some(RawMask::Hard(bits)) => {
                        let mut packer = Packer::new(false, cap.saturating_sub(color.len()));
                        pack_all(&mut packer, bits)?;
                        Some((packer.finish()?.0, 1, true))
                    }
                    Some(RawMask::Soft { bpc, data }) => {
                        let mut packer = Packer::new(false, cap.saturating_sub(color.len()));
                        pack_all(&mut packer, data)?;
                        Some((packer.finish()?.0, *bpc, false))
                    }
                };
                (
                    StreamData::Encoded(Bytes::from(color).slice_all()),
                    "FlateDecode",
                    extra,
                )
            }
            Body::Stencil { bits } => {
                pairs.push(("ImageMask", Object::Bool(true)));
                pairs.push(("Decode", crate::pdf::nums(&[1.0, 0.0])?));
                let mut packer = Packer::new(false, cap);
                pack_all(&mut packer, bits)?;
                let (bytes, _) = packer.finish()?;
                (
                    StreamData::Encoded(Bytes::from(bytes).slice_all()),
                    "FlateDecode",
                    None,
                )
            }
        };
        if let Some(values) = &entry.key {
            c.need(Feature::Mask);
            pairs.push((
                "Mask",
                Object::Array(
                    values
                        .iter()
                        .map(|value| Object::Int(i64::from(*value)))
                        .collect(),
                ),
            ));
        }
        if let Some((bytes, bpc, hard)) = extra {
            c.need(Feature::Flate);
            let mut mask = vec![
                ("Type", name("XObject")),
                ("Subtype", name("Image")),
                ("Width", Object::Int(i64::from(entry.width))),
                ("Height", Object::Int(i64::from(entry.height))),
            ];
            if hard {
                // The explicit mask (§8.9.6.3) is a stencil mask: `/Decode [1 0]`, bit 1 paints.
                c.need(Feature::Mask);
                mask.push(("ImageMask", Object::Bool(true)));
                mask.push(("Decode", crate::pdf::nums(&[1.0, 0.0])?));
            } else {
                c.need(Feature::ImageSoftMask);
                mask.push(("ColorSpace", name("DeviceGray")));
                mask.push(("BitsPerComponent", Object::Int(i64::from(bpc))));
                if bpc == 16 {
                    c.need(Feature::Bits16);
                }
            }
            mask.push(("Filter", name("FlateDecode")));
            let id = c.add(Put::Stream {
                dict: dict(mask)?,
                data: StreamData::Encoded(Bytes::from(bytes).slice_all()),
            })?;
            pairs.push((if hard { "Mask" } else { "SMask" }, Object::Ref(id)));
        }
        if entry.interpolate {
            pairs.push(("Interpolate", Object::Bool(true)));
        }
        if let Some(layer) = entry.layer {
            c.need(Feature::Layers);
            let ocg = self
                .layers
                .get(layer as usize)
                .copied()
                .ok_or_else(|| usage("draw.wrong_draw", "layer of another registry"))?;
            pairs.push(("OC", Object::Ref(ocg)));
        }
        if filter == "FlateDecode" {
            c.need(Feature::Flate);
        }
        pairs.push(("Filter", name(filter)));
        let id = c.add(Put::Stream {
            dict: dict(pairs)?,
            data,
        })?;
        if let Some(entry) = self.images.get_mut(index as usize) {
            entry.id = Some(id);
        }
        c.bound.push(Bound::Image(index));
        Ok(id)
    }

    /// PNG by rows: colour samples and alpha go to their own compressors (R14). An interlaced one
    /// is handled as a whole frame within `decode_buffer_bytes`. Extra IDAT data after the
    /// declared frame are not read; missing ones give `Input` `draw.png`.
    fn png_streams(
        &self,
        entry: &ImageEntry,
        data: &[u8],
        interlaced: bool,
        alpha: &Alpha,
        cap: usize,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>), Error> {
        let mut decoder = png::Decoder::new_with_limits(
            Cursor::new(data),
            png::Limits {
                bytes: self.limits.decode_buffer_bytes,
            },
        );
        decoder.set_transformations(png::Transformations::IDENTITY);
        let mut reader = decoder.read_info().map_err(png_error)?;
        let (_, depth) = reader.output_color_type();
        let depth = depth as u8;
        let color_type = reader.info().color_type;
        let width = entry.width as usize;
        let height = entry.height as usize;
        let mut packer = Packer::new(!matches!(alpha, Alpha::None), cap);
        let channels = match color_type {
            png::ColorType::GrayscaleAlpha => 1,
            png::ColorType::Rgba => 3,
            _ => 0,
        };
        let sample = usize::from(depth / 8).max(1);
        let (mut color, mut extra) = (Vec::new(), Vec::new());
        let mut take = |packer: &mut Packer, row: &[u8]| -> Result<(), Error> {
            match alpha {
                Alpha::None => packer.color(row),
                Alpha::Channel => {
                    split_alpha(row, channels, sample, &mut color, &mut extra);
                    packer.color(&color)?;
                    packer.alpha(&extra)
                }
                Alpha::Palette(table) => {
                    palette_alpha(row, width, depth, table, &mut extra);
                    packer.color(row)?;
                    packer.alpha(&extra)
                }
            }
        };
        if interlaced {
            let size = reader
                .output_buffer_size()
                .filter(|size| *size <= self.limits.decode_buffer_bytes)
                .ok_or_else(|| {
                    limit(
                        "draw.decode_buffer_bytes",
                        "interlaced PNG: frame exceeds the limit",
                    )
                })?;
            let mut frame = vec![0u8; size];
            let output = reader.next_frame(&mut frame).map_err(png_error)?;
            for row in frame.chunks_exact(output.line_size).take(height) {
                take(&mut packer, row)?;
            }
        } else {
            for line in 0..height {
                let row = reader.next_row().map_err(png_error)?.ok_or_else(|| {
                    input(
                        "draw.png",
                        format!(
                            "PNG: lines {line} of {height}: IDAT data is shorter than the frame"
                        ),
                    )
                })?;
                take(&mut packer, row.data())?;
            }
        }
        packer.finish()
    }
}

/// The fingerprint of an image record: kind, sizes, space, parameters and bytes.
fn image_key(entry: &ImageEntry) -> [u8; 32] {
    let head = format!(
        "{}x{}:{}:{:?}:{:?}:{}:{:?}",
        entry.width,
        entry.height,
        entry.bpc,
        entry.space,
        entry.key,
        entry.interpolate,
        entry.layer
    );
    match &entry.body {
        Body::Jpeg {
            data,
            progressive,
            decode,
        } => digest(&[
            b"jpeg",
            head.as_bytes(),
            &[u8::from(*progressive), u8::from(*decode)],
            data,
        ]),
        Body::Png {
            data,
            interlaced,
            alpha,
        } => digest(&[
            b"png",
            head.as_bytes(),
            &[u8::from(*interlaced)],
            format!("{alpha:?}").as_bytes(),
            data,
        ]),
        Body::Raw { data, mask } => {
            let (kind, bytes): (&[u8], &[u8]) = match mask {
                None => (b"-", &[]),
                Some(RawMask::Hard(bits)) => (b"hard", bits),
                Some(RawMask::Soft { data, .. }) => (b"soft", data),
            };
            let soft_bpc = match mask {
                Some(RawMask::Soft { bpc, .. }) => *bpc,
                _ => 0,
            };
            digest(&[b"raw", head.as_bytes(), data, kind, &[soft_bpc], bytes])
        }
        Body::Stencil { bits } => digest(&[b"stencil", head.as_bytes(), bits]),
    }
}

/// The records are equal (the fingerprint matched — a byte check).
fn same_image(a: &ImageEntry, b: &ImageEntry) -> bool {
    a.width == b.width
        && a.height == b.height
        && a.bpc == b.bpc
        && a.space == b.space
        && a.key == b.key
        && a.interpolate == b.interpolate
        && a.layer == b.layer
        && a.body == b.body
}

/// A slice of the whole `Bytes`.
trait SliceAll {
    fn slice_all(self) -> ifpdf_cos::Slice;
}

impl SliceAll for Bytes {
    fn slice_all(self) -> ifpdf_cos::Slice {
        self.slice(0..self.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0xff, marker];
        out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    fn icc_chunk(seq: u8, total: u8, piece: &[u8]) -> Vec<u8> {
        let mut body = b"ICC_PROFILE\0".to_vec();
        body.extend_from_slice(&[seq, total]);
        body.extend_from_slice(piece);
        segment(0xe2, &body)
    }

    fn jpeg(parts: &[Vec<u8>], entropy: &[u8], eoi: bool) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8];
        for part in parts {
            out.extend_from_slice(part);
        }
        out.extend(segment(0xda, &[1, 1, 0, 0, 63, 0]));
        out.extend_from_slice(entropy);
        if eoi {
            out.extend_from_slice(&[0xff, 0xd9]);
        }
        out
    }

    #[test]
    fn markers_collect_icc_in_order() {
        let data = jpeg(
            &[icc_chunk(2, 2, b"world"), icc_chunk(1, 2, b"hello ")],
            &[1, 2, 0xff, 0x00, 3, 0xff, 0xd3, 4, 0xff, 0xff],
            true,
        );
        assert_eq!(
            jpeg_markers(&data, &mut Vec::new()).unwrap(),
            Ok(Some(b"hello world".to_vec()))
        );
        let none = jpeg(&[], &[7], true);
        assert_eq!(jpeg_markers(&none, &mut Vec::new()).unwrap(), Ok(None));
    }

    #[test]
    fn markers_refuse_or_skip() {
        // A skipped piece, a repeat, a number out of the series — no profile.
        for parts in [
            vec![icc_chunk(1, 3, b"a"), icc_chunk(3, 3, b"c")],
            vec![icc_chunk(1, 2, b"a"), icc_chunk(1, 2, b"a")],
            vec![icc_chunk(0, 2, b"a")],
            vec![icc_chunk(1, 2, b"a"), icc_chunk(2, 3, b"b")],
        ] {
            assert!(
                jpeg_markers(&jpeg(&parts, &[1], true), &mut Vec::new())
                    .unwrap()
                    .is_err()
            );
        }
        // No EOI, a segment past the end — `draw.jpeg_truncated`.
        let error = jpeg_markers(&jpeg(&[], &[1, 2], false), &mut Vec::new()).unwrap_err();
        assert_eq!(error.code, "draw.jpeg_truncated");
        let mut cut = jpeg(&[icc_chunk(1, 1, b"abc")], &[1], true);
        cut.truncate(10);
        assert_eq!(
            jpeg_markers(&cut, &mut Vec::new()).unwrap_err().code,
            "draw.jpeg_truncated"
        );
        assert_eq!(
            jpeg_markers(b"\x89PNG", &mut Vec::new()).unwrap_err().code,
            "draw.jpeg"
        );
    }

    #[test]
    fn palette_alpha_by_depth() {
        let mut out = Vec::new();
        // 2 bits: the indices 0 1 2 3 in one byte 0b00_01_10_11.
        palette_alpha(&[0b0001_1011], 4, 2, &[10, 20], &mut out);
        assert_eq!(out, [10, 20, 255, 255]);
        palette_alpha(&[0b1000_0000], 2, 1, &[0, 7], &mut out);
        assert_eq!(out, [7, 0]);
        palette_alpha(&[3, 0], 2, 8, &[1, 2, 3, 4], &mut out);
        assert_eq!(out, [4, 1]);
    }

    #[test]
    fn split_alpha_16_bit() {
        let (mut color, mut alpha) = (Vec::new(), Vec::new());
        split_alpha(&[1, 2, 3, 4, 5, 6, 7, 8], 1, 2, &mut color, &mut alpha);
        assert_eq!((color, alpha), (vec![1, 2, 5, 6], vec![3, 4, 7, 8]));
    }
}
