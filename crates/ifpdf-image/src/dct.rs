//! DCT (`research/24` §6.1; brief S1-17, R10; measurement M3): the colour is decided by the markers
//! only, decompression — `ifpdf-jpeg` (libjpeg-turbo 3.2.1, as in gs).

use ifpdf_jpeg::{ErrorKind, JpegColor};

use ifpdf_model::filter::Work;

use crate::{Error, Limits, Notes, drawn, limit, not_ready, repair};

/// Colour (ISO 32000-1, Table 13): the transform from Adobe APP14; without the marker, the
/// dictionary's `/ColorTransform` (`dict`); without both, 1 for three components and 0 for the
/// others. gs does not read `/ColorTransform` (`research/24` §6.1): a known discrepancy (decision
/// 2026-11-29). JFIF and the component numbers are not taken into account.
pub fn color_of(
    components: u8,
    adobe_transform: Option<u8>,
    dict: Option<u8>,
) -> Option<JpegColor> {
    let transform = adobe_transform
        .or(dict)
        .unwrap_or(u8::from(components == 3));
    match (components, transform) {
        (1, _) => Some(JpegColor::Gray),
        (3, 0) => Some(JpegColor::Rgb),
        (3, _) => Some(JpegColor::YCbCr),
        (4, 0) => Some(JpegColor::Cmyk),
        (4, _) => Some(JpegColor::Ycck),
        _ => None,
    }
}

fn limits_of(limits: &Limits) -> ifpdf_jpeg::Limits {
    ifpdf_jpeg::Limits {
        max_output_bytes: limits.image_bytes,
        coefficient_memory: limits.codec_memory,
        max_scans: MAX_SCANS,
    }
}

/// The facade's scan count (R13: 'DCT — facade limits, `max_scans` 500').
const MAX_SCANS: u32 = 500;

/// Marker walk data before decompression (diff review of steps 4–5, items 2 and 8).
#[derive(Debug, Default, PartialEq)]
struct Markers {
    /// SOS markers before EOI.
    scans: u64,
    /// The first SOF.
    frame: Option<Frame>,
}

/// The width, the height and the sampling factors (H, V) of the components from the SOF.
#[derive(Debug, Default, PartialEq)]
struct Frame {
    width: u32,
    height: u32,
    sampling: Vec<(u8, u8)>,
}

/// A walk over JPEG markers (ITU-T T.81, B.1): segments with a length; after SOS — entropy data up
/// to the nearest 0xFF followed by neither 0x00, nor RST, nor 0xFF. The scan count — up to EOI or
/// the end of data. Linear in the input.
fn markers(data: &[u8]) -> Markers {
    let mut out = Markers::default();
    let byte = |i: usize| data.get(i).copied();
    let mut pos = 0usize;
    while let Some(start) = data
        .get(pos..)
        .and_then(|t| t.iter().position(|&b| b == 0xFF))
    {
        pos += start + 1;
        // 0xFF fill bytes before a marker.
        while byte(pos) == Some(0xFF) {
            pos += 1;
        }
        let Some(marker) = byte(pos) else { break };
        pos += 1;
        match marker {
            0xD9 => break,
            0x00 | 0x01 | 0xD0..=0xD8 => continue,
            _ => {}
        }
        let (Some(hi), Some(lo)) = (byte(pos), byte(pos + 1)) else {
            break;
        };
        let length = usize::from(u16::from_be_bytes([hi, lo]));
        let segment = data.get(pos + 2..pos + length.max(2)).unwrap_or(&[]);
        if matches!(marker, 0xC0..=0xCF)
            && !matches!(marker, 0xC4 | 0xC8 | 0xCC)
            && out.frame.is_none()
        {
            let get = |i: usize| segment.get(i).copied().unwrap_or(0);
            let height = u32::from(u16::from_be_bytes([get(1), get(2)]));
            let width = u32::from(u16::from_be_bytes([get(3), get(4)]));
            let sampling = (0..usize::from(get(5)))
                .map(|c| {
                    let hv = get(6 + 3 * c + 1);
                    (hv >> 4, hv & 0x0F)
                })
                .collect();
            out.frame = Some(Frame {
                width,
                height,
                sampling,
            });
        }
        if marker == 0xDA {
            out.scans += 1;
        }
        pos += length;
        if marker == 0xDA {
            // Entropy data: 0xFF 0x00 and RST are inside a scan.
            loop {
                let Some(next) = data
                    .get(pos..)
                    .and_then(|t| t.iter().position(|&b| b == 0xFF))
                else {
                    return out;
                };
                pos += next;
                match byte(pos + 1) {
                    Some(0x00 | 0xD0..=0xD7) => pos += 2,
                    Some(0xFF) => pos += 1,
                    _ => break,
                }
            }
        }
    }
    out
}

/// libjpeg's coefficient buffer for multi-scan images (`jdcoefct.c` `jinit_d_coef_controller`,
/// `jdinput.c` `initial_setup`, libjpeg-turbo 3.2.1): per component ⌈W·Hᵢ/(8·Hmax)⌉ ×
/// ⌈H·Vᵢ/(8·Vmax)⌉ blocks, padded to multiples of Hᵢ and Vᵢ, 64 coefficients of 2 bytes each.
fn coefficient_bytes(frame: &Frame) -> u64 {
    let Frame {
        width,
        height,
        sampling,
    } = frame;
    let hmax = sampling
        .iter()
        .map(|s| u64::from(s.0))
        .max()
        .unwrap_or(1)
        .max(1);
    let vmax = sampling
        .iter()
        .map(|s| u64::from(s.1))
        .max()
        .unwrap_or(1)
        .max(1);
    let round_up = |v: u64, m: u64| v.div_ceil(m.max(1)) * m.max(1);
    sampling
        .iter()
        .map(|&(h, v)| {
            let (h, v) = (u64::from(h), u64::from(v));
            let blocks_w = round_up((u64::from(*width) * h).div_ceil(8 * hmax), h);
            let blocks_h = round_up((u64::from(*height) * v).div_ceil(8 * vmax), v);
            blocks_w.saturating_mul(blocks_h).saturating_mul(128)
        })
        .fold(0u64, u64::saturating_add)
}

/// A facade refusal. `output` — W·H·components by the header: the `need` of the `image_bytes`
/// limit. The facade checks the output limit before decompression; scans — along the way
/// (`max_scans`); the other limits are libjpeg memory (`codec_memory`), `need` — the coefficient
/// buffer `coefficients`.
fn error_of(
    error: ifpdf_jpeg::Error,
    limits: &Limits,
    output: Option<u64>,
    coefficients: u64,
) -> Error {
    match error.kind {
        ErrorKind::Limit if error.message.contains("output") => limit(
            "image_bytes",
            output.unwrap_or(limits.image_bytes.saturating_add(1)),
            limits.image_bytes,
        ),
        ErrorKind::Limit if error.message.contains("maximum scans") => {
            limit("max_scans", u64::from(MAX_SCANS) + 1, u64::from(MAX_SCANS))
        }
        ErrorKind::Limit => limit(
            "codec_memory",
            coefficients.max(limits.codec_memory.saturating_add(1)),
            limits.codec_memory,
        ),
        ErrorKind::Unsupported | ErrorKind::Usage => not_ready(format!("DCT: {}", error.message)),
        _ => repair(format!(
            "DCT: stream did not decompress, not drawn: {}",
            error.message
        )),
    }
}

/// Decompression: libjpeg's output rows as one stream, the output size. Before decompression,
/// output × the number of scans is charged to `work` (the page's `image_work`): each libjpeg scan
/// passes through the whole coefficient buffer (diff review of steps 4–5, item 2); more than
/// `max_scans` scans — `Limit max_scans` by the marker count, without decompression.
pub(crate) fn decode(
    data: &[u8],
    transform: Option<u8>,
    limits: &Limits,
    work: &mut Work,
    notes: &mut Notes,
) -> Result<(Vec<u8>, u32, u32), Error> {
    decode_jpeg(data, transform, limits, work, notes).map_err(|error| png_data(data, error))
}

/// The PNG file signature (ISO/IEC 15948, 5.2; <https://www.w3.org/TR/png-3/#5PNG-file-signature>).
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// A DCT stream holding PNG data (S1-96, R2: measure `s196_repair_kinds`, `dct_png`): gs does not
/// draw the image, the page is drawn without it ([`Error::Drawn`], the G error in `was`). Any other
/// decode failure is not measured as drawn (gs draws a JPEG after a `00` byte or spaces, measure
/// `s196_review_dct`) and stays as it was.
fn png_data(data: &[u8], error: Error) -> Error {
    match error {
        Error::Repair(text) if data.starts_with(&PNG_SIGNATURE) => {
            drawn(text.clone(), Error::Repair(text))
        }
        other => other,
    }
}

fn decode_jpeg(
    data: &[u8],
    transform: Option<u8>,
    limits: &Limits,
    work: &mut Work,
    notes: &mut Notes,
) -> Result<(Vec<u8>, u32, u32), Error> {
    let found = markers(data);
    let coefficients = found.frame.as_ref().map_or(0, coefficient_bytes);
    let header = ifpdf_jpeg::read_header(data, &limits_of(limits))
        .map_err(|e| error_of(e, limits, None, coefficients))?;
    let output = u64::from(header.width)
        .saturating_mul(u64::from(header.height))
        .saturating_mul(u64::from(header.components));
    if found.scans > u64::from(MAX_SCANS) {
        return Err(limit("max_scans", found.scans, u64::from(MAX_SCANS)));
    }
    let need = output.saturating_mul(found.scans.max(1));
    let left = work.left() as u64;
    if need > left {
        return Err(limit("image_work", need, left));
    }
    *work = Work::new(work.left() - need as usize);
    if header.precision != 8 {
        return Err(repair(format!(
            "DCT: precision {} bits, not drawn (M3)",
            header.precision
        )));
    }
    let color = color_of(header.components, header.adobe_transform, transform)
        .ok_or_else(|| not_ready(format!("DCT: {} components", header.components)))?;
    let decoded = ifpdf_jpeg::decode(data, &limits_of(limits), Some(color))
        .map_err(|e| error_of(e, limits, Some(output), coefficients))?;
    if decoded
        .warning_codes
        .contains(&ifpdf_jpeg::warning_code_eof())
    {
        notes.not_ready("DCT: data truncated (JWRN_JPEG_EOF)");
    }
    if decoded
        .warning_codes
        .iter()
        .any(|c| *c != ifpdf_jpeg::warning_code_eof())
    {
        let first = decoded.warnings.first().cloned().unwrap_or_default();
        notes.warn(format!("DCT: libjpeg warning (M3, class 2): {first}"));
    }
    Ok((decoded.data, decoded.width, decoded.height))
}
