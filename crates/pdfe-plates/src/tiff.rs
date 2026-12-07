//! TIFF 6.0 (Adobe, 1992; https://www.itu.int/itudoc/itu-t/com16/tiff-fx/docs/tiff6.pdf):
//! `II`, один IFD после полос. Теги по возрастанию: 256, 257, 258, 259, 262, 273, 277, 278,
//! 279, 282, 283, 284, 296, у композита ещё 332 и, если задан профиль, 34675 — профиль ICC
//! целиком, тип 7 UNDEFINED (ICC.1:2010, приложение B.3, табл. B.1). IFD и значения вне записи — с чётного
//! смещения; после полосы нечётной длины — байт-заполнитель (с. 13, 15). `Software`,
//! `DateTime`, `Predictor`, `SubfileType`, `PageNumber` не пишутся. `RowsPerStrip` =
//! max(1, ⌊65 536 / байт строки⌋). 16 бит — little-endian.
//!
//! BigTIFF (бриф S1-36, Р5) — если худшая оценка размера ([`worst_size`]) больше
//! 2³² − 1: заголовок `II`, 43, 8, 0 и 64-битное смещение IFD; IFD — 64-битное число
//! записей, записи по 20 байт (тег, тип, 64-битное число, 8 байт значения или
//! смещения), 64-битное смещение следующего IFD; смещения и длины полос — LONG8 (16).
//! Источник — описание BigTIFF libtiff:
//! <http://www.simplesystems.org/libtiff/bigtiffdesign.html>. Значение до 8 байт — в
//! записи. Выбор по оценке, а не по факту, — детерминирован.
//!
//! Файл пишется потоком в `Write + Seek`: заголовок, полосы по порядку, IFD; смещение IFD
//! правится в заголовке в конце. Полосы сжимает [`crate::page`], здесь — раскладка.

use std::io::{Seek, Write};
use std::sync::Arc;

use crate::buf::Capped;
use crate::error::Error;
use crate::lzw::Lzw;
use crate::out::{Budget, Out};
use crate::page::{FileContent, FileFormat, FileSpec, PageWriter, PlateSpec};
use crate::size::{TIFF_MAX, rows_per_strip, worst_size};
use crate::{Bits, Equivalent, Format, Ink, TiffCompression};

const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const UNDEFINED: u16 = 7;
/// Тег профиля ICC (ICC.1:2010, приложение B.3).
const ICC_TAG: u16 = 34675;
const LONG8: u16 = 16;

/// Gray plate: 262 = 1 (`BlackIsZero`), the file holds 255 − v or 65535 − v.
pub fn tiff_gray(
    w: u32,
    h: u32,
    ink: Ink<'_>,
    dpi: u32,
    compression: TiffCompression,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    ink.check(w, h)?;
    let spec = PlateSpec {
        bits: ink.bits(),
        equivalent: None,
    };
    one_file(
        w,
        h,
        dpi,
        vec![spec],
        &[ink],
        FileSpec::new(
            FileContent::Plate(0),
            FileFormat::Tiff(compression),
            Capped::new(cap),
        ),
        cap,
    )
}

/// CMYK composite 8 bits (262 = 5, 332 = 1): K_c = min(255, ⌊Σ vᵢ·eᵢ,c / 32760⌋) over the plates
/// `plates`, row by row, without a full CMYK buffer. The plates are `U8` or empty.
pub fn tiff_composite(
    w: u32,
    h: u32,
    plates: &[(Ink<'_>, Equivalent)],
    dpi: u32,
    compression: TiffCompression,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let mut specs = Vec::with_capacity(plates.len());
    let mut inks = Vec::with_capacity(plates.len());
    for (ink, equivalent) in plates {
        ink.check(w, h)?;
        if ink.bits() != Bits::Eight {
            return Err(Error::Usage("composite is 8 bits only".into()));
        }
        specs.push(PlateSpec {
            bits: Bits::Eight,
            equivalent: Some(*equivalent),
        });
        inks.push(*ink);
    }
    one_file(
        w,
        h,
        dpi,
        specs,
        &inks,
        FileSpec::new(
            FileContent::Composite,
            FileFormat::Tiff(compression),
            Capped::new(cap),
        ),
        cap,
    )
}

/// Samples of a flat image [`tiff_image`]: gray (262 = 1 `BlackIsZero`, 277 = 1) or RGB (262 = 2,
/// 277 = 3), 8 bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TiffSamples {
    /// Brightness, 255 is white.
    Gray,
    /// R, G, B per pixel.
    Rgb,
}

/// A flat 8-bit image (brief S1-47, P5b, item 3): the samples `data` as is, rows top to bottom, `w
/// × h × (1 or 3)` bytes, without 332. The layout, bands, LZW and BigTIFF are as for plates and the
/// composite; the profile `icc` goes in tag 34675. The file cap is `cap`.
#[allow(clippy::too_many_arguments)]
pub fn tiff_image(
    w: u32,
    h: u32,
    samples: TiffSamples,
    data: &[u8],
    dpi: u32,
    compression: TiffCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let (samples, photometric) = match samples {
        TiffSamples::Gray => (1u16, 1u16),
        TiffSamples::Rgb => (3, 2),
    };
    let layout = Layout {
        w,
        h,
        samples,
        bits: Bits::Eight,
        photometric,
        compression,
        dpi: [f64::from(dpi); 2],
        inkset: false,
    };
    let row_bytes = layout.row_bytes();
    let need = (row_bytes as u64).saturating_mul(u64::from(h));
    if data.len() as u64 != need {
        return Err(Error::Usage(format!(
            "samples {}, need {w} × {h} × {samples} = {need}",
            data.len()
        )));
    }
    let mut out = Out::new(Capped::new(cap), Budget::new(cap));
    let mut file = TiffFile::start(layout, icc.map(Arc::from), false, &mut out)?;
    let mut lzw = None;
    let rps = file.rps();
    for strip in 0..file.strips() {
        let first = strip * rps * row_bytes;
        let end = ((strip + 1) * rps * row_bytes).min(data.len());
        let mut encoder = Strip::begin(compression, &mut lzw)?;
        for row in data.get(first..end).unwrap_or_default().chunks(row_bytes) {
            encoder.row(row)?;
        }
        let bytes = encoder.finish()?;
        file.strip(&mut out, &bytes)?;
    }
    file.finish(&mut out)?;
    let (buf, _) = out.finish()?;
    Ok(buf.into_vec())
}

/// Один файл страницы `file` целиком в буфер с потолком `cap`, один поток.
pub(crate) fn one_file(
    w: u32,
    h: u32,
    dpi: u32,
    specs: Vec<PlateSpec>,
    inks: &[Ink<'_>],
    file: FileSpec<Capped>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let mut page = PageWriter::new(w, h, dpi, specs, vec![file], 1, cap)?;
    page.rows(0, h, inks)?;
    let mut files = page.finish()?;
    match files.pop() {
        Some((buf, _)) => Ok(buf.into_vec()),
        None => Err(Error::Codec("no file".into())),
    }
}

/// Раскладка файла TIFF.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub w: u32,
    pub h: u32,
    pub samples: u16,
    pub bits: Bits,
    pub photometric: u16,
    pub compression: TiffCompression,
    /// Разрешение по осям (rx, ry), dpi.
    pub dpi: [f64; 2],
    pub inkset: bool,
}

impl Layout {
    pub(crate) fn row_bytes(&self) -> usize {
        self.w as usize * usize::from(self.samples) * usize::from(self.bits.bytes())
    }

    /// Худшая оценка размера с `extra` байтами вне полос (профиль ICC) больше 2³² − 1 —
    /// BigTIFF.
    pub(crate) fn big(&self, extra: u64) -> bool {
        let samples = u8::try_from(self.samples).unwrap_or(u8::MAX);
        worst_size(
            Format::Tiff(self.compression),
            self.w,
            self.h,
            self.bits,
            samples,
        )
        .saturating_add(extra)
            > TIFF_MAX
    }
}

/// Значение записи IFD: в самой записи (до 4 байт, у BigTIFF — до 8) или вне её.
enum Value {
    Inline(Vec<u8>),
    Data(Vec<u8>),
}

impl Value {
    /// По байтам и вместимости записи.
    fn of(bytes: Vec<u8>, room: usize) -> Value {
        if bytes.len() <= room {
            Value::Inline(bytes)
        } else {
            Value::Data(bytes)
        }
    }
}

fn shorts(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn longs(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn long8s(values: &[u64]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// XResolution, YResolution (бриф S1-78 П2а, п. 4): по TIFF 6.0 (раздел 8) — число
/// пикселей на ResolutionUnit, поэтому дробное r — несократимой дробью
/// round(r·1000)/1000 (100,7 → 1007/10, 100,5 → 201/2), целое — r/1. gs пишет trunc(r)/1
/// (сознательное отличие, FACTS «CLI gs»).
fn rational(r: f64) -> Result<Vec<u8>, Error> {
    let (numerator, denominator) = ratio(r)?;
    let mut data = numerator.to_le_bytes().to_vec();
    data.extend_from_slice(&denominator.to_le_bytes());
    Ok(data)
}

/// Дробь разрешения r: целое — (r, 1), иначе round(r·1000)/1000 без общего делителя.
pub(crate) fn ratio(r: f64) -> Result<(u32, u32), Error> {
    let too_big = || Error::Usage(format!("resolution {r} does not fit in RATIONAL"));
    if r.fract() == 0.0 {
        return (r >= 1.0 && r <= f64::from(u32::MAX))
            .then_some((r as u32, 1))
            .ok_or_else(too_big);
    }
    let n = (r * 1000.0).round();
    if !(n >= 1.0 && n <= f64::from(u32::MAX)) {
        return Err(too_big());
    }
    let (mut a, mut b) = (n as u64, 1000u64);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Ok(((n as u64 / a) as u32, (1000 / a) as u32))
}

/// Байт до следующей 8-байтной границы после `at`.
fn gap8(at: u64) -> u64 {
    (8 - at % 8) % 8
}

/// `n` нулей, `n` < 8.
fn zeros(n: u64) -> &'static [u8] {
    const ZEROS: [u8; 8] = [0; 8];
    ZEROS.get(..n as usize).unwrap_or(&[])
}

fn offset(at: u64) -> Result<u32, Error> {
    u32::try_from(at).map_err(|_| Error::Size {
        what: "TIFF",
        need: at,
        limit: TIFF_MAX,
    })
}

/// Файл TIFF в записи: раскладка, полосы по порядку, затем IFD.
pub(crate) struct TiffFile {
    layout: Layout,
    /// Профиль ICC тегом 34675 (композит `tiff32nc`, бриф S1-47, П3).
    icc: Option<Arc<[u8]>>,
    big: bool,
    rps: usize,
    strips: usize,
    offsets: Vec<u64>,
    counts: Vec<u64>,
}

impl TiffFile {
    /// Проверка размеров и заголовок в `out`.
    pub(crate) fn start<W: Write + Seek>(
        layout: Layout,
        icc: Option<Arc<[u8]>>,
        force_big: bool,
        out: &mut Out<W>,
    ) -> Result<TiffFile, Error> {
        if layout.w == 0 || layout.h == 0 {
            return Err(Error::Usage(format!("size {} × {}", layout.w, layout.h)));
        }
        crate::page::check_resolution(layout.dpi)?;
        let extra = icc.as_ref().map_or(0, |icc| icc.len() as u64);
        let big = force_big || layout.big(extra);
        let row_bytes = layout.row_bytes();
        let rps = rows_per_strip(row_bytes as u64, layout.h) as usize;
        let strips = (layout.h as usize).div_ceil(rps);
        if big {
            out.write(b"II\x2b\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00")?;
        } else {
            out.write(b"II\x2a\x00\x00\x00\x00\x00")?;
        }
        Ok(TiffFile {
            layout,
            icc,
            big,
            rps,
            strips,
            offsets: Vec::new(),
            counts: Vec::new(),
        })
    }

    /// Строк в полосе.
    pub(crate) fn rps(&self) -> usize {
        self.rps
    }

    /// Полос записано.
    pub(crate) fn done(&self) -> usize {
        self.offsets.len()
    }

    /// Всего полос.
    pub(crate) fn strips(&self) -> usize {
        self.strips
    }

    pub(crate) fn compression(&self) -> TiffCompression {
        self.layout.compression
    }

    /// Следующая полоса: байты (сжатые или сырые) и байт-заполнитель после нечётной.
    pub(crate) fn strip<W: Write + Seek>(
        &mut self,
        out: &mut Out<W>,
        data: &[u8],
    ) -> Result<(), Error> {
        if self.done() >= self.strips {
            return Err(Error::Usage("more bands than rows".into()));
        }
        let start = out.len();
        let count = data.len() as u64;
        if !self.big {
            offset(start)?;
            offset(count)?;
        }
        out.write(data)?;
        if count % 2 == 1 {
            out.write(&[0])?;
        }
        self.offsets.push(start);
        self.counts.push(count);
        Ok(())
    }

    /// IFD и его значения после полос; смещение IFD — в заголовок.
    pub(crate) fn finish<W: Write + Seek>(&self, out: &mut Out<W>) -> Result<(), Error> {
        if self.done() != self.strips {
            return Err(Error::Usage(format!(
                "bands written {} of {}",
                self.done(),
                self.strips
            )));
        }
        let layout = &self.layout;
        let bits = match layout.bits {
            Bits::Eight => 8u16,
            Bits::Sixteen => 16,
        };
        let compression = match layout.compression {
            TiffCompression::Lzw => 5u16,
            TiffCompression::None => 1,
        };
        let room = if self.big { 8 } else { 4 };
        let strips = self.strips as u64;
        let (strip_kind, offsets, counts) = if self.big {
            (LONG8, long8s(&self.offsets), long8s(&self.counts))
        } else {
            let offsets: Vec<u32> = self
                .offsets
                .iter()
                .map(|&v| offset(v))
                .collect::<Result<_, _>>()?;
            let counts: Vec<u32> = self
                .counts
                .iter()
                .map(|&v| offset(v))
                .collect::<Result<_, _>>()?;
            (LONG, longs(&offsets), longs(&counts))
        };
        let mut entries: Vec<(u16, u16, u64, Value)> = vec![
            (256, LONG, 1, Value::of(longs(&[layout.w]), room)),
            (257, LONG, 1, Value::of(longs(&[layout.h]), room)),
            (
                258,
                SHORT,
                u64::from(layout.samples),
                Value::of(shorts(&vec![bits; usize::from(layout.samples)]), room),
            ),
            (259, SHORT, 1, Value::of(shorts(&[compression]), room)),
            (
                262,
                SHORT,
                1,
                Value::of(shorts(&[layout.photometric]), room),
            ),
            (273, strip_kind, strips, Value::of(offsets, room)),
            (277, SHORT, 1, Value::of(shorts(&[layout.samples]), room)),
            (
                278,
                LONG,
                1,
                Value::of(longs(&[offset(self.rps as u64)?]), room),
            ),
            (279, strip_kind, strips, Value::of(counts, room)),
            (282, RATIONAL, 1, Value::of(rational(layout.dpi[0])?, room)),
            (283, RATIONAL, 1, Value::of(rational(layout.dpi[1])?, room)),
            (284, SHORT, 1, Value::of(shorts(&[1]), room)),
            (296, SHORT, 1, Value::of(shorts(&[2]), room)),
        ];
        if layout.inkset {
            entries.push((332, SHORT, 1, Value::of(shorts(&[1]), room)));
        }
        if let Some(icc) = &self.icc {
            entries.push((
                ICC_TAG,
                UNDEFINED,
                icc.len() as u64,
                Value::of(icc.to_vec(), room),
            ));
        }
        // BigTIFF: IFD и значения вне записи — с 8-байтной границы (BigTIFF Design: «All
        // values must begin at an 8-byte-aligned address»; ревью диффа посадки 2 S1-36,
        // М1). Классический TIFF — как был: значения с чётного смещения.
        if self.big {
            out.write(zeros(gap8(out.len())))?;
        }
        let ifd_at = out.len();
        let count = entries.len() as u64;
        let (head, entry, tail) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
        let mut data_at = ifd_at + head + entry * count + tail;
        let mut blobs: Vec<&[u8]> = Vec::new();
        if self.big {
            out.write(&count.to_le_bytes())?;
        } else {
            out.write(&(entries.len() as u16).to_le_bytes())?;
        }
        for (tag, kind, n, value) in &entries {
            out.write(&tag.to_le_bytes())?;
            out.write(&kind.to_le_bytes())?;
            if self.big {
                out.write(&n.to_le_bytes())?;
            } else {
                out.write(&offset(*n)?.to_le_bytes())?;
            }
            match value {
                Value::Inline(bytes) => {
                    let mut slot = vec![0u8; room];
                    if let Some(head) = slot.get_mut(..bytes.len()) {
                        head.copy_from_slice(bytes);
                    }
                    out.write(&slot)?;
                }
                Value::Data(data) => {
                    if self.big {
                        data_at += gap8(data_at);
                        out.write(&data_at.to_le_bytes())?;
                        data_at += data.len() as u64;
                    } else {
                        out.write(&offset(data_at)?.to_le_bytes())?;
                        data_at += data.len() as u64 + (data.len() as u64 % 2);
                    }
                    blobs.push(data);
                }
            }
        }
        if self.big {
            out.write(&0u64.to_le_bytes())?;
        } else {
            out.write(&0u32.to_le_bytes())?;
        }
        for data in blobs {
            if self.big {
                out.write(zeros(gap8(out.len())))?;
                out.write(data)?;
            } else {
                out.write(data)?;
                if data.len() % 2 == 1 {
                    out.write(&[0])?;
                }
            }
        }
        if self.big {
            out.patch(8, &ifd_at.to_le_bytes())
        } else {
            offset(out.len())?;
            out.patch(4, &offset(ifd_at)?.to_le_bytes())
        }
    }
}

/// Сжатие одной полосы из строк в значениях файла: LZW (кодер потока, переиспользуется
/// между полосами — `begin` сбрасывает таблицу) или как есть.
pub(crate) struct Strip<'l> {
    lzw: Option<&'l mut Lzw>,
    out: Capped,
}

impl<'l> Strip<'l> {
    pub(crate) fn begin(
        compression: TiffCompression,
        lzw: &'l mut Option<Lzw>,
    ) -> Result<Strip<'l>, Error> {
        let mut out = Capped::new(u64::MAX);
        let lzw = match compression {
            TiffCompression::Lzw => {
                let lzw = lzw.get_or_insert_with(Lzw::new);
                lzw.begin(&mut out)?;
                Some(lzw)
            }
            TiffCompression::None => None,
        };
        Ok(Strip { lzw, out })
    }

    pub(crate) fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        match self.lzw.as_mut() {
            Some(lzw) => lzw.feed(&mut self.out, data),
            None => self.out.push(data),
        }
    }

    pub(crate) fn finish(mut self) -> Result<Vec<u8>, Error> {
        if let Some(lzw) = self.lzw.as_mut() {
            lzw.finish(&mut self.out)?;
        }
        Ok(self.out.into_raw())
    }
}
