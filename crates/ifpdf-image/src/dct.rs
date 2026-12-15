//! DCT (`research/24` §6.1; brief S1-17, R10; measurement M3): the colour is decided by the markers
//! only, decompression — `ifpdf-jpeg` (libjpeg-turbo 3.2.1, as in gs).

use ifpdf_jpeg::{ErrorKind, JpegColor};

use ifpdf_model::filter::Work;

use crate::{DrawnNote, Error, Limits, Notes, drawn, limit, not_ready, repair};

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
    /// The number of components `Ns` of the first SOS (ITU-T T.81, B.2.3).
    first_scan: Option<u8>,
}

/// The width, the height and the sampling factors (H, V) of the components from the SOF.
#[derive(Debug, Default, PartialEq)]
struct Frame {
    /// The SOF marker (ITU-T T.81, Table B.1): `C0` baseline, `C1` extended sequential Huffman.
    marker: u8,
    width: u32,
    height: u32,
    sampling: Vec<(u8, u8)>,
}

impl Markers {
    /// K10 (brief S1-102): a sequential Huffman frame (SOF `C0` or `C1`) whose first scan lists
    /// every component of the frame, the `dctg_noeoi` shape of measure `s1102_kinds`. In it the
    /// libjpeg warning `JWRN_JPEG_EOF` alone means the data ends after the scan: a progressive or
    /// arithmetic frame, or one whose components come in several scans, may be cut between scans
    /// without another warning.
    fn whole_at_eof(&self) -> bool {
        self.frame.as_ref().is_some_and(|frame| {
            matches!(frame.marker, 0xC0 | 0xC1)
                && self.first_scan.map(usize::from) == Some(frame.sampling.len())
        })
    }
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
                marker,
                width,
                height,
                sampling,
            });
        }
        if marker == 0xDA {
            out.scans += 1;
            if out.first_scan.is_none() {
                out.first_scan = segment.first().copied();
            }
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
        ..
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
/// `inline`: the data of an inline image. `threads`: the threads of
/// [`ifpdf_jpeg::decode_threaded`], the same bytes as one; its bands run only when `work` also
/// covers a second decode, which a band that fails costs and which is then charged too (security
/// review of brief S1-203).
pub(crate) fn decode(
    data: &[u8],
    transform: Option<u8>,
    limits: &Limits,
    work: &mut Work,
    notes: &mut Notes,
    inline: bool,
    threads: usize,
) -> Result<(Vec<u8>, u32, u32), Error> {
    let lead = lead_before_soi(data);
    let data = data.get(lead..).unwrap_or(data);
    let decoded = decode_jpeg(data, transform, limits, work, notes, inline, threads)
        .map_err(|error| undrawn_data(data, inline, error))?;
    if lead > 0 {
        notes.warn(format!(
            "DCT: {lead} bytes before SOI dropped, as gs does (ISO/IEC 10918-1 Annex B: the data \
             starts with SOI)"
        ));
    }
    Ok(decoded)
}

/// The bytes before SOI that gs drops silently (brief S1-172 D1; measure `s1172_main`, `dct_*`,
/// `ii_l0a`; `s1172_more`, `dct_smask`): data that does not start with `FF` and whose first `FF`
/// is followed by `D8`. Data whose first `FF` is followed by anything else (`FF 00`, `A FF A`
/// before SOI), data without `FF`, and data that starts with `FF` keep their outcome: gs does not
/// draw those. A scan for `FF D8` anywhere would draw `A FF A`, which gs does not.
fn lead_before_soi(data: &[u8]) -> usize {
    if data.first() == Some(&0xFF) {
        return 0;
    }
    match data.iter().position(|b| *b == 0xFF) {
        Some(at) if data.get(at + 1) == Some(&0xD8) => at,
        _ => 0,
    }
}

/// The PNG file signature (ISO/IEC 15948, 5.2; <https://www.w3.org/TR/png-3/#5PNG-file-signature>).
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// The libjpeg message of data with SOI and no image (`JERR_NO_IMAGE`), as the facade gives it.
const NO_IMAGE: &str = "JPEG datastream contains no image";

/// DCT data gs does not draw (a measured gs repair kind is drawn as gs): the page is drawn
/// without the image ([`Error::Drawn`], the G error in `was`).
/// - K8 (measure `s1102_kinds`, `*_png`, `*_empty`, `*_ffffd8`; S1-96 `dct_png`, `dct_empty`,
///   `dct_ff_ff_d8`): data that starts with the PNG signature, is empty, or starts `FF FF D8`, on
///   every path; but PNG or empty data of an inline image stays G (gs paints nothing more of that
///   stream: `inline_after_png`, `inline_after_empty`).
/// - K9 (`dct_soi`, `dct_soi_eoi`): data with SOI and no image, for the own data of an image
///   XObject only (`own_only`); an inline image stays G.
///
/// Any other decode failure is not measured as drawn and stays as it was. Non-`FF` bytes before
/// SOI are dropped before decoding ([`lead_before_soi`]).
fn undrawn_data(data: &[u8], inline: bool, error: Error) -> Error {
    let Error::Repair(text) = error else {
        return error;
    };
    let png_or_empty = data.starts_with(&PNG_SIGNATURE) || data.is_empty();
    if (png_or_empty && !inline) || data.starts_with(&[0xFF, 0xFF, 0xD8]) {
        return drawn(text.clone(), Error::Repair(text), false);
    }
    if !inline && data.starts_with(&[0xFF, 0xD8]) && text.contains(NO_IMAGE) {
        return drawn(text.clone(), Error::Repair(text), true);
    }
    Error::Repair(text)
}

fn decode_jpeg(
    data: &[u8],
    transform: Option<u8>,
    limits: &Limits,
    work: &mut Work,
    notes: &mut Notes,
    inline: bool,
    threads: usize,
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
    // A failed band decodes the image again (`fallback`): the bands run only when the work left
    // covers that decode, and it is charged to the page as the first one.
    let threads = if (work.left() as u64) < need {
        1
    } else {
        threads
    };
    let mut again = false;
    let decoded =
        ifpdf_jpeg::decode_threaded(data, &limits_of(limits), Some(color), threads, &mut || {
            again = true
        });
    if again {
        *work = Work::new(work.left().saturating_sub(need as usize));
    }
    let decoded = decoded.map_err(|e| error_of(e, limits, Some(output), coefficients))?;
    let eof = ifpdf_jpeg::warning_code_eof();
    if decoded.warning_codes.contains(&eof) {
        notes.not_ready(TRUNCATED);
        // K10 (a measured gs repair kind is drawn as gs; measure `s1102_kinds`,
        // `dctg_noeoi`): the only warning is `JWRN_JPEG_EOF` in the `dctg_noeoi` frame shape; gs
        // draws the image whole, silently. Scan data cut (`dctg_trunc`: another warning too) and
        // an inline image stay.
        if !inline && decoded.warning_codes.iter().all(|c| *c == eof) && found.whole_at_eof() {
            notes.drawn_note(DrawnNote {
                text: "DCT: data ends without EOI: drawn whole, as gs does".into(),
                was: Some(format!("R7+ (S1-17): {TRUNCATED}")),
            });
        }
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

/// The `not_ready` kind of DCT data that ends early.
const TRUNCATED: &str = "DCT: data truncated (JWRN_JPEG_EOF)";

#[cfg(test)]
mod tests {
    use ifpdf_model::filter::Work;

    use super::markers;
    use crate::{Error, Limits, Notes};

    /// A valid 2 × 2 gray JPEG (`dct_ok` of measure `s196_review_dct`, 394 bytes).
    const JPEG: [&str; 9] = [
        "ffd8ffe000104a46494600010100000100010000ffdb0043000101010101010101010101010101010101010101",
        "0101010101010101010101010101010101010101010101010101010101010101010101010101010101010101ff",
        "c0000b080002000201011100ffc4001f0000010501010101010100000000000000000102030405060708090a0b",
        "ffc400b5100002010303020403050504040000017d01020300041105122131410613516107227114328191a108",
        "2342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a434445464748494a53545556",
        "5758595a636465666768696a737475767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9",
        "aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7",
        "f8f9faffda0008010100003f00fecd3e0ffec8dfb28d9fc25f85d6969fb317ecf56b696bf0ebc136d6d6d6df05",
        "be1bc16f6d6f0786b4c8a1820862f0d2c70c30c6ab1c5146aa91a2aa2285000fffd9",
    ];

    /// SOI, a SOF segment `sof` with `components` components (8 bits, 16 × 16, H = V = 1), and a
    /// SOS segment with the first `scan` of them, then two bytes of entropy data and no EOI (ITU-T
    /// T.81, B.2.2, B.2.3).
    fn header(sof: u8, components: u8, scan: u8) -> Vec<u8> {
        let mut data = vec![
            0xFF,
            0xD8,
            0xFF,
            sof,
            0,
            8 + 3 * components,
            8,
            0,
            16,
            0,
            16,
        ];
        data.push(components);
        for c in 1..=components {
            data.extend([c, 0x11, 0]);
        }
        data.extend([0xFF, 0xDA, 0, 6 + 2 * scan, scan]);
        for c in 1..=scan {
            data.extend([c, 0]);
        }
        data.extend([0, 63, 0, 0x12, 0x34]);
        data
    }

    /// U1 (brief S1-102, K10): the frame test on marker bytes. A baseline frame with one scan of
    /// all components is drawn whole at `JWRN_JPEG_EOF`; a progressive frame, and a baseline frame
    /// of three components whose first scan has one, stay. Catches K10 drawing a frame cut between
    /// scans, where the warning set sees nothing.
    #[test]
    fn whole_at_eof_needs_one_sequential_scan_of_all_components() {
        assert!(markers(&header(0xC0, 1, 1)).whole_at_eof());
        assert!(markers(&header(0xC0, 3, 3)).whole_at_eof());
        assert!(!markers(&header(0xC2, 1, 1)).whole_at_eof());
        assert!(!markers(&header(0xC0, 3, 1)).whole_at_eof());
    }

    fn jpeg() -> Vec<u8> {
        let hex = JPEG.concat();
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    type Decoded = Result<(Vec<u8>, u32, u32), Error>;

    /// A baseline gray JPEG of 4096 x 2048, 8 MiB of output: two bands at the 4 MiB floor of
    /// `decode_threaded` (brief S1-203, D3). One Huffman code of 1 bit per table (DC difference
    /// category 0, AC EOB), so every block is flat and an MCU row of 512 blocks is 128 zero bytes;
    /// a restart interval of one MCU row (ITU-T T.81, B.2.4.1–B.2.4.4, F.1.2). `short`: MCU row 200
    /// lacks its last 16 bytes, so libjpeg reaches the RST marker inside it and warns.
    fn restart_jpeg(short: bool) -> Vec<u8> {
        let (width, height) = (4096u16, 2048u16);
        let [w1, w0] = width.to_be_bytes();
        let [h1, h0] = height.to_be_bytes();
        let per_row = width / 8;
        let [r1, r0] = per_row.to_be_bytes();
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xDB, 0, 67, 0];
        data.extend([1u8; 64]);
        data.extend([0xFF, 0xC0, 0, 11, 8, h1, h0, w1, w0, 1, 1, 0x11, 0]);
        for class in [0x00, 0x10] {
            data.extend([0xFF, 0xC4, 0, 20, class, 1]);
            data.extend([0u8; 15]);
            data.push(0);
        }
        data.extend([0xFF, 0xDD, 0, 4, r1, r0]);
        data.extend([0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0]);
        for row in 0..height / 8 {
            if row > 0 {
                data.extend([0xFF, 0xD0 + ((row - 1) % 8) as u8]);
            }
            let cut = if short && row == 200 { 16 } else { 0 };
            data.extend(vec![0u8; usize::from(per_row) / 4 - cut]);
        }
        data.extend([0xFF, 0xD9]);
        data
    }

    /// The band path's fallback is charged (security review of brief S1-203): with 4 threads the
    /// image and its notes are those of one thread; an intact image is charged as on one thread
    /// (output x scans, `decode`'s rule); a damaged one, whose band warns and which then decodes
    /// whole, twice that; with a budget one short of two decodes, the work left after the first
    /// cannot cover a second, so no band runs and the charge is that of one thread. Catches a fallback outside the page's `image_work`, a charge on a band
    /// path that kept its bands, and a band path that could exceed the work left.
    #[test]
    fn band_fallback_is_charged() {
        let run = |data: &[u8], threads: usize, budget: usize| {
            let mut notes = Notes::default();
            let mut work = Work::new(budget);
            let limits = Limits::default();
            let result = super::decode(data, None, &limits, &mut work, &mut notes, false, threads);
            (result, notes, budget - work.left())
        };
        // Compared without printing the 8 MiB of rows.
        let same = |a: &(Decoded, Notes, usize), b: &(Decoded, Notes, usize)| {
            assert!(a.0 == b.0, "rows or error differ");
            assert_eq!((&a.1, a.2), (&b.1, b.2));
        };
        let output = 4096 * 2048;
        let intact = restart_jpeg(false);
        let one = run(&intact, 1, usize::MAX);
        assert_eq!(one.2, output);
        same(&run(&intact, 4, usize::MAX), &one);
        let damaged = restart_jpeg(true);
        let one = run(&damaged, 1, usize::MAX);
        assert!(one.0.is_ok() && !one.1.warnings.is_empty(), "{:?}", one.1);
        let four = run(&damaged, 4, usize::MAX);
        same(&four, &(one.0.clone(), one.1.clone(), 2 * one.2));
        let short = 2 * one.2 - 1;
        same(&run(&damaged, 4, short), &run(&damaged, 1, short));
    }

    fn decode(data: &[u8]) -> (Decoded, Notes) {
        let mut notes = Notes::default();
        let limits = Limits::default();
        let mut work = Work::new(usize::MAX);
        let result = super::decode(data, None, &limits, &mut work, &mut notes, false, 1);
        (result, notes)
    }

    /// T1 (brief S1-172, D1): non-`FF` bytes before SOI whose first `FF` starts SOI are dropped,
    /// with one class 2 note, and the image equals the plain JPEG; `FF 00` and `A FF A` before SOI
    /// keep the outcome of today (gs does not draw them). Catches a rule too narrow (spaces only)
    /// or too wide (a scan for `FF D8`).
    #[test]
    fn bytes_before_soi_are_dropped_when_the_first_ff_starts_soi() {
        let plain = decode(&jpeg());
        let (Ok(image), notes) = plain else {
            panic!("the plain JPEG decodes");
        };
        assert_eq!(notes, Notes::default());
        let lead_100 = vec![b'x'; 100];
        for lead in [&b"\n"[..], b"\r\n", b"A", &lead_100] {
            let mut data = lead.to_vec();
            data.extend(jpeg());
            let (result, notes) = decode(&data);
            assert_eq!(result.as_ref().ok(), Some(&image), "{lead:?}");
            let text = format!(
                "DCT: {} bytes before SOI dropped, as gs does (ISO/IEC 10918-1 Annex B: the data \
                 starts with SOI)",
                lead.len()
            );
            let expected = Notes {
                warnings: vec![text],
                ..Notes::default()
            };
            assert_eq!(notes, expected, "{lead:?}");
        }
        for lead in [&[0xFF, 0x00][..], &[b'A', 0xFF, b'A']] {
            let mut data = lead.to_vec();
            data.extend(jpeg());
            let (result, _) = decode(&data);
            assert!(
                matches!(result, Err(Error::Repair(_))),
                "{lead:?}: {result:?}"
            );
        }
    }
}
