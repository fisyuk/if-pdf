//! Худшие оценки размера файла (бриф S1-16, Р12). Оценка — верхняя граница: файл любого
//! содержимого не больше её.
//!
//! - TIFF LZW: 1,5 · сырые + 4 байта на полосу + заголовок. Код LZW не шире 12 бит, а
//!   несёт не меньше байта (1,5 ×); на полосу сверх того — Clear, EOI, добивка до байта и
//!   байт-заполнитель, их покрывают 9-битные коды начала таблицы и 4 байта.
//! - TIFF без сжатия: сырые + байт-заполнитель на полосу + заголовок.
//! - PNG (`fdeflate`, постоянная таблица Хаффмана, литерал не длиннее 12 бит): 1,5 · сырые с
//!   байтом фильтра на строку + 64 байта zlib и хвоста + 12 байт на каждые 4 КиБ IDAT +
//!   заголовок.
//! - JPEG (серый, базовый, стандартные таблицы): 2 × наибольший замер на блок 8 × 8 при
//!   q 100 + файл 1 × 1 (`measurements.md`, М6; `examples/jpeg_worst.rs`). Не зависит от
//!   качества: при q < 100 файл меньше.

use crate::{Bits, Format, TiffCompression};

/// The largest TIFF without BigTIFF: the offsets are 32 bits.
pub const TIFF_MAX: u64 = u32::MAX as u64;

/// Сигнатура, IHDR, pHYs, IEND.
const PNG_HEADER: u128 = 8 + 25 + 21 + 12;
/// Наибольший IDAT потокового писателя `png` (4 КиБ).
const PNG_CHUNK: u128 = 4096;
/// JPEG: 2 × 121 байт на блок 8 × 8 — наибольший замер (120,72, шум 0/255 при q 100) с
/// запасом 2× (М6).
const JPEG_BLOCK: u128 = 2 * 121;
/// JPEG: белый файл 1 × 1 при q 100 (М6).
const JPEG_HEADER: u128 = 333;

/// Строк в полосе TIFF: max(1, ⌊65 536 / байт строки⌋), не больше высоты.
pub(crate) fn rows_per_strip(row_bytes: u64, h: u32) -> u32 {
    let rows = (65_536 / row_bytes.max(1)).max(1);
    u32::try_from(rows).unwrap_or(u32::MAX).min(h.max(1))
}

/// The worst-case size of a file of format `format` for `w × h` with `channels` channels.
pub fn worst_size(format: Format, w: u32, h: u32, bits: Bits, channels: u8) -> u64 {
    let row = u128::from(w) * u128::from(channels) * u128::from(bits.bytes());
    let raw = row * u128::from(h);
    let total = match format {
        Format::Tiff(compression) => {
            let rps = u128::from(rows_per_strip(u64::try_from(row).unwrap_or(u64::MAX), h));
            let strips = u128::from(h).div_ceil(rps);
            let body = match compression {
                TiffCompression::Lzw => (3 * raw).div_ceil(2) + 4 * strips,
                TiffCompression::None => raw + strips,
            };
            body + tiff_header(strips, channels)
        }
        Format::Png => {
            let filtered = u128::from(h) * (1 + row);
            let deflated = (3 * filtered).div_ceil(2) + 64;
            let chunks = deflated.div_ceil(PNG_CHUNK) + 1;
            deflated + 12 * chunks + PNG_HEADER
        }
        Format::Jpeg => {
            let blocks = u128::from(w.div_ceil(8)) * u128::from(h.div_ceil(8));
            JPEG_BLOCK * blocks * u128::from(channels) + JPEG_HEADER
        }
    };
    u64::try_from(total).unwrap_or(u64::MAX)
}

/// The worst-case size of a CMYK JPEG composite (`jpegcmyk`, brief S1-78, P1, item 4): the
/// [`worst_size`] of a JPEG for 4 channels and the APP2 markers of an ICC profile of length `icc`
/// (the profile and 18 bytes per piece). The gray estimate holds here too: the components are 1 × 1
/// with the same tables, and the extra bytes of the CMYK header (SOF and SOS for 4 components) are
/// covered by the double reserve per block (M6).
pub fn jpeg_cmyk_worst(w: u32, h: u32, icc: Option<usize>) -> u64 {
    worst_size(Format::Jpeg, w, h, Bits::Eight, 4)
        .saturating_add(icc.map_or(0, ifpdf_jpeg::icc_markers_size))
}

/// Заголовок, IFD из 14 записей, `BitsPerSample` четырёх каналов, два RATIONAL, массивы
/// смещений и длин полос.
fn tiff_header(strips: u128, channels: u8) -> u128 {
    let bits = if channels > 2 {
        2 * u128::from(channels)
    } else {
        0
    };
    let arrays = if strips > 1 { 8 * strips } else { 0 };
    8 + (2 + 12 * 14 + 4) + bits + 16 + arrays + 2
}
