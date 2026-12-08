//! Images and ICC (brief S1-27, R13–R15, A6): JPEG by bytes as is, PNG and raw samples through
//! Flate, masks, stencil mask, profiles; refusals and commit rollback.
mod common;

use std::sync::Arc;

use common::{data, dict, draw, new_doc, object, page, reference, reopen};
use ifpdf_cos::{Body, Dict, ObjId, Object};
use ifpdf_draw::{
    Affine, Alternate, Draw, ErrorKind, IccChoice, ImageId, ImageOptions, ImageSource, Ink,
    Inverted, Paint, RawImage, RawMask, RawSpace,
};
use ifpdf_model::{Document, Limits, SaveOptions, Version};

const PROFILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-color/profiles/");
const JPEGS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-render/tests/fixtures/"
);

fn file(path: String) -> Arc<[u8]> {
    Arc::from(std::fs::read(path).unwrap())
}

fn srgb() -> Arc<[u8]> {
    file(format!("{PROFILES}sRGB.icc"))
}

fn grey_v4() -> Arc<[u8]> {
    file(format!("{PROFILES}sGrey-v4.icc"))
}

/// JPEG from `ifpdf_jpeg::encode`: flat fields, quality 100.
fn jpeg(pixels: ifpdf_jpeg::Pixels, values: &[u8], ycc: Option<bool>) -> Vec<u8> {
    let n = values.len();
    let (width, height) = (16u32, 16u32);
    let data: Vec<u8> = (0..width * height)
        .flat_map(|_| values.iter().copied())
        .collect();
    assert_eq!(data.len(), (width * height) as usize * n);
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width,
            height,
            pixels,
            data: &data,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 100,
            subsampling: ifpdf_jpeg::Subsampling::S444,
            ycc,
            dpi: None,
        },
    )
    .unwrap()
}

/// An APP2 `ICC_PROFILE` segment after SOI.
fn with_icc(jpeg: &[u8], profile: &[u8], pieces: usize, skip: Option<usize>) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    let size = profile.len().div_ceil(pieces);
    for (index, piece) in profile.chunks(size).enumerate() {
        if Some(index) == skip {
            continue;
        }
        let mut body = b"ICC_PROFILE\0".to_vec();
        body.push(index as u8 + 1);
        body.push(pieces as u8);
        body.extend_from_slice(piece);
        out.extend_from_slice(&[0xff, 0xe2]);
        out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&body);
    }
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// The place of the SOF0 marker (`FF C0`).
fn sof(jpeg: &[u8]) -> usize {
    jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap()
}

fn options() -> ImageOptions {
    ImageOptions::default()
}

/// A page with a full-area 200 × 100 image; the result is the document after writing.
fn placed(draw: &mut Draw, doc: &mut Document, image: ImageId) {
    let mut canvas = draw.canvas();
    canvas
        .image(image, Affine([200.0, 0.0, 0.0, 100.0, 0.0, 0.0]))
        .unwrap();
    let drawing = canvas.finish();
    draw.page(doc, &page(), drawing).unwrap();
}

/// The image dictionaries of page 1 by resource names.
fn images(doc: &Document) -> Vec<(ObjId, Dict)> {
    let page = doc.page(1).unwrap().unwrap();
    let resources = dict(doc, page.id().unwrap())
        .get(b"Resources")
        .unwrap()
        .clone();
    let Object::Dict(resources) = resources else {
        panic!("resources are not a dictionary");
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject").cloned() else {
        return Vec::new();
    };
    xobjects
        .iter()
        .map(|(_, value)| {
            let id = value.as_ref_id().unwrap();
            (id, dict(doc, id))
        })
        .collect()
}

/// The stream bytes as in the file (without decompression).
fn raw_stream(doc: &Document, id: ObjId) -> Vec<u8> {
    match &doc.get(id).unwrap().unwrap().body {
        Body::Stream(stream) => stream.data.to_vec(),
        Body::Object(_) => panic!("not a stream"),
    }
}

fn name_of(dict: &Dict, key: &[u8]) -> Vec<u8> {
    match dict.get(key) {
        Some(Object::Name(name)) => name.as_bytes().to_vec(),
        other => panic!("{}: not a name: {other:?}", String::from_utf8_lossy(key)),
    }
}

fn decode_of(dict: &Dict) -> Option<Vec<f64>> {
    dict.get(b"Decode").map(common::numbers)
}

/// One image per page: the document after writing and opening, its dictionary.
fn one(source: ImageSource, options: &ImageOptions) -> (Document, ObjId, Dict) {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.image(source, options).unwrap();
    placed(&mut draw, &mut doc, info.id);
    let (_, back) = reopen(&doc);
    let (id, dict) = images(&back).remove(0);
    (back, id, dict)
}

/// The image space: a name or the head of an array.
fn space_head(doc: &Document, dict: &Dict) -> Vec<u8> {
    let space = match dict.get(b"ColorSpace").unwrap() {
        Object::Ref(id) => object(doc, *id),
        other => other.clone(),
    };
    match space {
        Object::Name(name) => name.as_bytes().to_vec(),
        Object::Array(items) => match &items[0] {
            Object::Name(name) => name.as_bytes().to_vec(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// The bytes of the `ICCBased` profile of an image.
fn icc_bytes(doc: &Document, dict: &Dict) -> Vec<u8> {
    let space = match dict.get(b"ColorSpace").unwrap() {
        Object::Ref(id) => object(doc, *id),
        other => other.clone(),
    };
    let Object::Array(items) = space else {
        panic!("not an array");
    };
    data(doc, items[1].as_ref_id().unwrap())
}

#[test]
fn jpeg_bytes_as_is_and_spaces() {
    use ifpdf_jpeg::Pixels;
    let cases: Vec<(&str, Vec<u8>, &[u8], usize)> = vec![
        ("серый", jpeg(Pixels::Gray, &[100], None), b"DeviceGray", 1),
        (
            "YCbCr",
            jpeg(Pixels::Rgb, &[200, 100, 50], None),
            b"DeviceRGB",
            3,
        ),
        (
            "CMYK",
            jpeg(Pixels::Cmyk, &[10, 20, 30, 40], None),
            b"DeviceCMYK",
            4,
        ),
        (
            "YCCK",
            jpeg(Pixels::Cmyk, &[10, 20, 30, 40], Some(true)),
            b"DeviceCMYK",
            4,
        ),
    ];
    for (label, bytes, space, n) in cases {
        let (doc, id, dict) = one(ImageSource::Jpeg(Arc::from(bytes.clone())), &options());
        assert_eq!(raw_stream(&doc, id), bytes, "{label}: data = input");
        assert_eq!(name_of(&dict, b"Filter"), b"DCTDecode", "{label}");
        assert_eq!(name_of(&dict, b"ColorSpace"), space, "{label}");
        assert_eq!(dict.get(b"BitsPerComponent"), Some(&Object::Int(8)));
        assert!(dict.get(b"ColorTransform").is_none());
        // `Auto`: the Adobe marker for CMYK and YCCK (`encode` writes it) — `/Decode [1 0 …]`.
        let want = (n == 4).then(|| [1.0, 0.0].repeat(4));
        assert_eq!(decode_of(&dict), want, "{label}");
    }
    // `Yes` and `No` for own CMYK.
    let cmyk = Arc::from(jpeg(Pixels::Cmyk, &[10, 20, 30, 40], None));
    for (inverted, want) in [
        (Inverted::Yes, Some([1.0, 0.0].repeat(4))),
        (Inverted::No, None),
    ] {
        let (_, _, dict) = one(
            ImageSource::Jpeg(Arc::clone(&cmyk)),
            &ImageOptions {
                cmyk_inverted: inverted,
                ..options()
            },
        );
        assert_eq!(decode_of(&dict), want, "{inverted:?}");
    }
    // `Auto` without the Adobe marker — without `/Decode`: cut APP14 out of own CMYK.
    let bytes = cmyk.to_vec();
    let at = bytes.windows(2).position(|w| w == [0xff, 0xee]).unwrap();
    let len = usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
    let stripped: Vec<u8> = [&bytes[..at], &bytes[at + 2 + len..]].concat();
    let mut draw = draw();
    let info = draw.image(ImageSource::Jpeg(Arc::from(stripped)), &options());
    // Without the Adobe marker and JFIF libjpeg takes 4 components as CMYK.
    let info = info.unwrap();
    let mut doc = new_doc();
    placed(&mut draw, &mut doc, info.id);
    let (_, back) = reopen(&doc);
    assert_eq!(decode_of(&images(&back)[0].1), None);
}

#[test]
fn progressive_jpeg_needs_1_3() {
    for name in ["dct_gray_progressive.jpg", "dct_rgb_progressive.jpg"] {
        let bytes = file(format!("{JPEGS}{name}"));
        let mut doc = Document::new(Version { major: 1, minor: 0 }, &Limits::default()).unwrap();
        let mut draw = draw();
        let info = draw
            .image(ImageSource::Jpeg(Arc::clone(&bytes)), &options())
            .unwrap();
        placed(&mut draw, &mut doc, info.id);
        assert_eq!(doc.version(), Version { major: 1, minor: 3 }, "{name}");
        let (_, back) = reopen(&doc);
        assert_eq!(raw_stream(&back, images(&back)[0].0), bytes.to_vec());
    }
    // A baseline JPEG without Flate compression: `/Name` is not written — PDF 1.1 (Table 89).
    let mut doc = Document::new(Version { major: 1, minor: 0 }, &Limits::default()).unwrap();
    let mut draw = draw();
    let gray = jpeg(ifpdf_jpeg::Pixels::Gray, &[100], None);
    let info = draw
        .image(ImageSource::Jpeg(Arc::from(gray)), &options())
        .unwrap();
    placed(&mut draw, &mut doc, info.id);
    assert_eq!(doc.version(), Version { major: 1, minor: 1 });
}

#[test]
fn jpeg_refusals() {
    use ifpdf_jpeg::Pixels;
    let refused = |bytes: Vec<u8>| draw().image(ImageSource::Jpeg(Arc::from(bytes)), &options());
    let code = |bytes: Vec<u8>| {
        let error = refused(bytes).unwrap_err();
        (error.kind, error.code)
    };
    // Arithmetic coding.
    for name in ["dct_gray_arith.jpg", "dct_rgb_arith_422.jpg"] {
        let bytes = std::fs::read(format!("{JPEGS}{name}")).unwrap();
        assert_eq!(
            code(bytes),
            (ErrorKind::Unsupported, "draw.jpeg_unsupported"),
            "{name}"
        );
    }
    let gray = jpeg(Pixels::Gray, &[100], None);
    let at = sof(&gray);
    // 12 bits: the SOF precision.
    let mut twelve = gray.clone();
    twelve[at + 4] = 12;
    assert_eq!(
        code(twelve),
        (ErrorKind::Unsupported, "draw.jpeg_unsupported")
    );
    // Lossless: SOF3.
    let mut lossless = gray.clone();
    lossless[at + 1] = 0xc3;
    assert_eq!(
        code(lossless),
        (ErrorKind::Unsupported, "draw.jpeg_unsupported")
    );
    // Two components: the RGB SOF and SOS are cut to two.
    let rgb = jpeg(Pixels::Rgb, &[200, 100, 50], Some(false));
    let at = sof(&rgb);
    let mut two = rgb[..at].to_vec();
    two.extend_from_slice(&[0xff, 0xc0, 0, 14]);
    two.extend_from_slice(&rgb[at + 4..at + 9]);
    two.push(2);
    two.extend_from_slice(&rgb[at + 10..at + 16]);
    let rest = &rgb[at + 19..];
    let sos = rest.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    two.extend_from_slice(&rest[..sos]);
    two.extend_from_slice(&[0xff, 0xda, 0, 10, 2]);
    two.extend_from_slice(&rest[sos + 5..sos + 9]);
    two.extend_from_slice(&rest[sos + 11..]);
    let error = refused(two).unwrap_err();
    assert_eq!(error.code, "draw.jpeg_unsupported", "{error}");
    // Truncated: no EOI.
    let mut cut = gray.clone();
    cut.truncate(gray.len() - 2);
    assert_eq!(code(cut), (ErrorKind::Input, "draw.jpeg_truncated"));
}

#[test]
fn jpeg_icc_pieces() {
    let rgb = jpeg(ifpdf_jpeg::Pixels::Rgb, &[200, 100, 50], None);
    let profile = srgb();
    for pieces in [1, 3] {
        let bytes = with_icc(&rgb, &profile, pieces, None);
        let (doc, _, dict) = one(ImageSource::Jpeg(Arc::from(bytes)), &options());
        assert_eq!(space_head(&doc, &dict), b"ICCBased", "{pieces}");
        assert_eq!(icc_bytes(&doc, &dict), profile.to_vec(), "{pieces}");
    }
    // A skipped piece — no ICCBased, a warning.
    let bytes = with_icc(&rgb, &profile, 3, Some(1));
    let mut draw = draw();
    let info = draw
        .image(ImageSource::Jpeg(Arc::from(bytes)), &options())
        .unwrap();
    let codes: Vec<_> = info.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.jpeg_icc"]);
    let mut doc = new_doc();
    placed(&mut draw, &mut doc, info.id);
    assert_eq!(
        name_of(&images(&reopen(&doc).1)[0].1, b"ColorSpace"),
        b"DeviceRGB"
    );
    // A profile `ifpdf_icc` did not accept (truncated) — no ICCBased.
    let bytes = with_icc(&rgb, &profile[..200], 1, None);
    let info = draw
        .image(ImageSource::Jpeg(Arc::from(bytes)), &options())
        .unwrap();
    let codes: Vec<_> = info.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.icc_ignored"]);
    // A grey profile for RGB — no ICCBased; `Ignore` — no profile and no warnings.
    let bytes = with_icc(&rgb, &grey_v4(), 1, None);
    let info = draw
        .image(ImageSource::Jpeg(Arc::from(bytes.clone())), &options())
        .unwrap();
    assert_eq!(info.warnings.len(), 1);
    let info = draw
        .image(
            ImageSource::Jpeg(Arc::from(bytes)),
            &ImageOptions {
                icc: IccChoice::Ignore,
                ..options()
            },
        )
        .unwrap();
    assert!(info.warnings.is_empty());
}

/// Optional PNG chunks: palette, `tRNS`, `iCCP`.
#[derive(Default)]
struct Chunks<'a> {
    palette: Option<&'a [u8]>,
    trns: Option<&'a [u8]>,
    icc: Option<&'a [u8]>,
}

/// A PNG by the `png` encoder: the rows `rows` (already packed) and chunks.
fn png_file(
    width: u32,
    height: u32,
    color: png::ColorType,
    depth: png::BitDepth,
    rows: &[u8],
    chunks: Chunks<'_>,
) -> Vec<u8> {
    let Chunks { palette, trns, icc } = chunks;
    let mut out = Vec::new();
    {
        let mut info = png::Info::with_size(width, height);
        info.color_type = color;
        info.bit_depth = depth;
        if let Some(palette) = palette {
            info.palette = Some(std::borrow::Cow::Owned(palette.to_vec()));
        }
        if let Some(trns) = trns {
            info.trns = Some(std::borrow::Cow::Owned(trns.to_vec()));
        }
        if let Some(icc) = icc {
            info.icc_profile = Some(std::borrow::Cow::Owned(icc.to_vec()));
        }
        let encoder = png::Encoder::with_info(&mut out, info).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rows).unwrap();
    }
    out
}

/// Rows by bit depth: sample i of row y — (i·7 + y·3) mod 2^depth.
fn samples(width: u32, height: u32, channels: u32, depth: u8) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..height {
        let count = width * channels;
        let mut bits: Vec<u32> = (0..count)
            .map(|i| (i * 7 + y * 3) % (1u32 << depth.min(16)))
            .collect();
        if depth == 16 {
            for value in &mut bits {
                *value = (*value * 4099) & 0xffff;
            }
            out.extend(bits.iter().flat_map(|v| (*v as u16).to_be_bytes()));
            continue;
        }
        let mut row = Vec::new();
        let mut acc = 0u32;
        let mut filled = 0u32;
        for value in bits {
            acc = (acc << depth) | value;
            filled += u32::from(depth);
            if filled == 8 {
                row.push(acc as u8);
                acc = 0;
                filled = 0;
            }
        }
        if filled > 0 {
            row.push((acc << (8 - filled)) as u8);
        }
        out.extend(row);
    }
    out
}

/// Grey+A or RGBA rows: colour and alpha separated.
fn interleave(color: &[u8], alpha: &[u8], channels: usize, sample: usize) -> Vec<u8> {
    color
        .chunks(channels * sample)
        .zip(alpha.chunks(sample))
        .flat_map(|(c, a)| c.iter().chain(a).copied().collect::<Vec<u8>>())
        .collect()
}

#[test]
fn png_types_and_depths() {
    use png::{BitDepth, ColorType};
    let (w, h) = (13u32, 5u32);
    let depth_of = |d: u8| match d {
        1 => BitDepth::One,
        2 => BitDepth::Two,
        4 => BitDepth::Four,
        8 => BitDepth::Eight,
        _ => BitDepth::Sixteen,
    };
    // Grey and RGB: the stream samples = the PNG rows.
    for (color, channels, depths, space) in [
        (
            ColorType::Grayscale,
            1u32,
            vec![1u8, 2, 4, 8, 16],
            &b"DeviceGray"[..],
        ),
        (ColorType::Rgb, 3, vec![8, 16], &b"DeviceRGB"[..]),
    ] {
        for depth in depths {
            let rows = samples(w, h, channels, depth);
            let bytes = png_file(w, h, color, depth_of(depth), &rows, Chunks::default());
            let (doc, id, dict) = one(ImageSource::Png(Arc::from(bytes)), &options());
            assert_eq!(data(&doc, id), rows, "{color:?} {depth}");
            assert_eq!(name_of(&dict, b"ColorSpace"), space);
            assert_eq!(
                dict.get(b"BitsPerComponent"),
                Some(&Object::Int(i64::from(depth)))
            );
            assert_eq!(name_of(&dict, b"Filter"), b"FlateDecode");
            assert!(dict.get(b"SMask").is_none() && dict.get(b"Mask").is_none());
            if depth == 16 {
                assert!(doc.version() >= Version { major: 1, minor: 5 });
            }
        }
    }
    // Palette: indices as is, `[/Indexed /DeviceRGB hival lookup]`.
    for depth in [1u8, 2, 4, 8] {
        let entries = 1usize << depth.min(4);
        let palette: Vec<u8> = (0..entries * 3).map(|i| (i * 37 % 256) as u8).collect();
        let rows = samples(w, h, 1, depth.min(4));
        let rows = if depth == 8 {
            samples(w, h, 1, 4)
                .iter()
                .map(|b| b & 0x0f)
                .collect::<Vec<_>>()
        } else {
            rows
        };
        let rows = if depth == 8 {
            // One byte per sample: indices 0…15.
            (0..h)
                .flat_map(|y| (0..w).map(move |x| ((x * 7 + y * 3) % 16) as u8))
                .collect()
        } else {
            rows
        };
        let bytes = png_file(
            w,
            h,
            ColorType::Indexed,
            depth_of(depth),
            &rows,
            Chunks {
                palette: Some(&palette),
                ..Chunks::default()
            },
        );
        let (doc, id, dict) = one(ImageSource::Png(Arc::from(bytes)), &options());
        assert_eq!(data(&doc, id), rows, "palette {depth}");
        let Some(Object::Array(space)) = dict.get(b"ColorSpace").cloned() else {
            panic!("palette: not an array");
        };
        assert_eq!(space[0], Object::Name(ifpdf_cos::Name::new("Indexed")));
        assert_eq!(space[1], Object::Name(ifpdf_cos::Name::new("DeviceRGB")));
        assert_eq!(space[2], Object::Int(entries as i64 - 1));
        assert_eq!(space[3], Object::Str(palette.clone()));
    }
    // Grey+A and RGBA: the colour is in the image, the alpha is the `/SMask` of the same bit depth.
    for (color, channels, space) in [
        (ColorType::GrayscaleAlpha, 1usize, &b"DeviceGray"[..]),
        (ColorType::Rgba, 3, &b"DeviceRGB"[..]),
    ] {
        for depth in [8u8, 16] {
            let sample = usize::from(depth / 8);
            let colors = samples(w, h, channels as u32, depth);
            let alpha = samples(w, h, 1, depth)
                .iter()
                .map(|b| b.wrapping_mul(3))
                .collect::<Vec<_>>();
            let rows = interleave(&colors, &alpha, channels, sample);
            let bytes = png_file(w, h, color, depth_of(depth), &rows, Chunks::default());
            let (doc, id, dict) = one(ImageSource::Png(Arc::from(bytes)), &options());
            assert_eq!(data(&doc, id), colors, "{color:?} {depth}");
            assert_eq!(name_of(&dict, b"ColorSpace"), space);
            let mask = reference(&dict, b"SMask");
            let mask_dict = dict_of(&doc, mask);
            assert_eq!(data(&doc, mask), alpha, "{color:?} {depth}: alpha");
            assert_eq!(name_of(&mask_dict, b"ColorSpace"), b"DeviceGray");
            assert_eq!(
                mask_dict.get(b"BitsPerComponent"),
                Some(&Object::Int(i64::from(depth)))
            );
        }
    }
}

fn dict_of(doc: &Document, id: ObjId) -> Dict {
    dict(doc, id)
}

#[test]
fn png_transparency_and_profile() {
    use png::{BitDepth, ColorType};
    let (w, h) = (6u32, 2u32);
    // A palette with `tRNS` — an 8-bit `/SMask` by indices (the missing ones — 255).
    let palette: Vec<u8> = (0..4 * 3).map(|i| i as u8 * 20).collect();
    let rows: Vec<u8> = vec![0, 1, 2, 3, 0, 1, 3, 2, 1, 0, 3, 3];
    let bytes = png_file(
        w,
        h,
        ColorType::Indexed,
        BitDepth::Eight,
        &rows,
        Chunks {
            palette: Some(&palette),
            trns: Some(&[0, 128]),
            ..Chunks::default()
        },
    );
    let (doc, _, dict) = one(ImageSource::Png(Arc::from(bytes)), &options());
    let mask = reference(&dict, b"SMask");
    let alpha: Vec<u8> = rows
        .iter()
        .map(|i| [0, 128, 255, 255][usize::from(*i)])
        .collect();
    assert_eq!(data(&doc, mask), alpha);
    // Grey and RGB with `tRNS` — the colour key mask `/Mask [v v …]`.
    let rows = samples(w, h, 1, 8);
    let bytes = png_file(
        w,
        h,
        ColorType::Grayscale,
        BitDepth::Eight,
        &rows,
        Chunks {
            trns: Some(&[0, 7]),
            ..Chunks::default()
        },
    );
    let (_, _, dict) = one(ImageSource::Png(Arc::from(bytes)), &options());
    assert_eq!(
        dict.get(b"Mask"),
        Some(&Object::Array(vec![Object::Int(7), Object::Int(7)]))
    );
    let rows = samples(w, h, 3, 16);
    let bytes = png_file(
        w,
        h,
        ColorType::Rgb,
        BitDepth::Sixteen,
        &rows,
        Chunks {
            trns: Some(&[1, 2, 3, 4, 5, 6]),
            ..Chunks::default()
        },
    );
    let (_, _, dict) = one(ImageSource::Png(Arc::from(bytes)), &options());
    let key: Vec<Object> = [258, 258, 772, 772, 1286, 1286]
        .into_iter()
        .map(Object::Int)
        .collect();
    assert_eq!(dict.get(b"Mask"), Some(&Object::Array(key)));
    // `iCCP` — `ICCBased` with the same bytes.
    let profile = srgb();
    let rows = samples(w, h, 3, 8);
    let bytes = png_file(
        w,
        h,
        ColorType::Rgb,
        BitDepth::Eight,
        &rows,
        Chunks {
            icc: Some(&profile),
            ..Chunks::default()
        },
    );
    let (doc, _, dict) = one(ImageSource::Png(Arc::from(bytes)), &options());
    assert_eq!(space_head(&doc, &dict), b"ICCBased");
    assert_eq!(icc_bytes(&doc, &dict), profile.to_vec());
}

/// The IDAT of a `png` file replaced by one chunk with the `deflate` data of the rows `raw` (filter
/// byte 0 before each row) and `extra` zeros beyond the frame.
fn png_with_idat(
    png: &[u8],
    raw_rows: &[u8],
    row: usize,
    extra: usize,
    cut: Option<usize>,
) -> Vec<u8> {
    let mut filtered = Vec::new();
    for line in raw_rows.chunks(row) {
        filtered.push(0);
        filtered.extend_from_slice(line);
    }
    filtered.extend(std::iter::repeat_n(0u8, extra));
    if let Some(cut) = cut {
        filtered.truncate(cut);
    }
    replace_idat(png, &filtered)
}

/// The IDAT of a `png` file replaced by one chunk: the `deflate` of ready filtered rows.
fn replace_idat(png: &[u8], filtered: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(filtered).unwrap();
    let idat = encoder.finish().unwrap();
    let at = png.windows(4).position(|w| w == b"IDAT").unwrap() - 4;
    let iend = png.windows(4).position(|w| w == b"IEND").unwrap() - 4;
    let mut out = png[..at].to_vec();
    out.extend_from_slice(&(idat.len() as u32).to_be_bytes());
    let mut chunk = b"IDAT".to_vec();
    chunk.extend_from_slice(&idat);
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&crc32(&chunk).to_be_bytes());
    out.extend_from_slice(&png[iend..]);
    out
}

/// The CRC-32 of PNG (ISO 3309, polynomial 0xEDB88320).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[test]
fn png_extra_and_missing_idat() {
    use png::{BitDepth, ColorType};
    let (w, h) = (4u32, 4u32);
    let rows = samples(w, h, 3, 8);
    let base = png_file(
        w,
        h,
        ColorType::Rgb,
        BitDepth::Eight,
        &rows,
        Chunks::default(),
    );
    // Extra IDAT data after the frame — `Ok`, the samples = the declared frame.
    let extra = png_with_idat(&base, &rows, 12, 100_000, None);
    let (doc, id, _) = one(ImageSource::Png(Arc::from(extra)), &options());
    assert_eq!(data(&doc, id), rows);
    // The missing ones — `draw.image` `Ok`, `draw.page` — `Input` `draw.png`; the document and
    // registry as before: the next commit without the image — the same file as without it.
    let short = png_with_idat(&base, &rows, 12, 0, Some(30));
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw
        .image(ImageSource::Png(Arc::from(short)), &options())
        .unwrap();
    let mut canvas = draw.canvas();
    canvas.image(info.id, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    let error = draw.page(&mut doc, &page(), drawing).unwrap_err();
    assert_eq!((error.kind, error.code), (ErrorKind::Input, "draw.png"));
    assert_eq!(doc.page_count(), 0);
    let fill = |draw: &mut Draw, doc: &mut Document| {
        let mut canvas = draw.canvas();
        canvas
            .fill(
                &ifpdf_draw::Path::from_rect(0.0, 0.0, 10.0, 10.0),
                ifpdf_draw::FillRule::NonZero,
                &Paint::Gray(0.5),
            )
            .unwrap();
        let drawing = canvas.finish();
        draw.page(doc, &page(), drawing).unwrap();
    };
    fill(&mut draw, &mut doc);
    let mut clean = new_doc();
    fill(&mut common::draw(), &mut clean);
    assert_eq!(reopen(&doc).0, reopen(&clean).0);
}

#[test]
fn interlaced_png_same_samples() {
    use png::{BitDepth, ColorType};
    let (w, h) = (11u32, 9u32);
    let colors = samples(w, h, 3, 8);
    let alpha: Vec<u8> = samples(w, h, 1, 8);
    let rows = interleave(&colors, &alpha, 3, 1);
    let plain = png_file(
        w,
        h,
        ColorType::Rgba,
        BitDepth::Eight,
        &rows,
        Chunks::default(),
    );
    // Adam7 by own code (PNG, §8.2): passes (x₀, y₀, dx, dy), filter byte 0 for a row.
    let mut filtered = Vec::new();
    for (x0, y0, dx, dy) in [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ] {
        if x0 >= w || y0 >= h {
            continue;
        }
        for y in (y0..h).step_by(dy) {
            filtered.push(0);
            for x in (x0..w).step_by(dx) {
                let at = ((y * w + x) * 4) as usize;
                filtered.extend_from_slice(&rows[at..at + 4]);
            }
        }
    }
    let mut interlaced = replace_idat(&plain, &filtered);
    interlaced[28] = 1;
    let crc = crc32(&interlaced[12..29]);
    interlaced[29..33].copy_from_slice(&crc.to_be_bytes());
    let (doc_a, id_a, dict_a) = one(ImageSource::Png(Arc::from(plain)), &options());
    let (doc_b, id_b, dict_b) = one(ImageSource::Png(Arc::from(interlaced)), &options());
    assert_eq!(data(&doc_a, id_a), colors);
    assert_eq!(data(&doc_b, id_b), colors);
    assert_eq!(
        data(&doc_b, reference(&dict_b, b"SMask")),
        data(&doc_a, reference(&dict_a, b"SMask"))
    );
}

#[test]
fn png_and_jpeg_limits_before_allocation() {
    use png::{BitDepth, ColorType};
    // A header 10⁵ × 10⁵: `Limit` at `draw.image` by samples.
    let tiny = png_file(
        1,
        1,
        ColorType::Rgb,
        BitDepth::Eight,
        &[1, 2, 3],
        Chunks::default(),
    );
    let mut huge = tiny.clone();
    huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    huge[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    let ihdr_crc = crc32(&huge[12..29]);
    huge[29..33].copy_from_slice(&ihdr_crc.to_be_bytes());
    let error = draw()
        .image(ImageSource::Png(Arc::from(huge)), &options())
        .unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.image_samples")
    );
    let gray = jpeg(ifpdf_jpeg::Pixels::Rgb, &[1, 2, 3], None);
    let at = sof(&gray);
    let mut huge = gray.clone();
    // The JPEG side is 16 bits (SOF): 65,000 × 65,000 × 3 is more than 2³³.
    huge[at + 5..at + 7].copy_from_slice(&65_000u16.to_be_bytes());
    huge[at + 7..at + 9].copy_from_slice(&65_000u16.to_be_bytes());
    let error = draw()
        .image(ImageSource::Jpeg(Arc::from(huge)), &options())
        .unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.image_samples")
    );
    // Interlaced, a frame larger than `decode_buffer_bytes` — `Limit` before allocation.
    let mut bytes = png_file(
        4,
        4,
        ColorType::Rgba,
        BitDepth::Eight,
        &[0u8; 64],
        Chunks::default(),
    );
    bytes[28] = 1;
    let crc = crc32(&bytes[12..29]);
    bytes[29..33].copy_from_slice(&crc.to_be_bytes());
    let mut small = Draw::new(ifpdf_draw::DrawLimits {
        decode_buffer_bytes: 63,
        ..ifpdf_draw::DrawLimits::default()
    });
    let error = small
        .image(ImageSource::Png(Arc::from(bytes)), &options())
        .unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.decode_buffer_bytes")
    );
}

/// A profile with 4 header bytes replaced at `at`.
fn patched(profile: &[u8], at: usize, value: &[u8; 4]) -> Arc<[u8]> {
    let mut out = profile.to_vec();
    out[at..at + 4].copy_from_slice(value);
    Arc::from(out)
}

#[test]
fn icc_registry() {
    let mut draw = draw();
    let profile = srgb();
    let a = draw.icc(Arc::clone(&profile)).unwrap();
    assert_eq!(draw.icc(Arc::from(profile.to_vec())).unwrap(), a);
    let error = draw.icc(Arc::from(&profile[..100])).unwrap_err();
    assert_eq!((error.kind, error.code), (ErrorKind::Input, "draw.icc"));
    let error = draw.icc(patched(&profile, 16, b"Lab ")).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Unsupported, "draw.icc_space")
    );
    let error = draw.icc(patched(&profile, 12, b"link")).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Unsupported, "draw.icc_class")
    );
    // Colour by a profile on the canvas: `[/ICCBased s]` with `/N 3` and `/Alternate /DeviceRGB`;
    // profile version 2.1 (sRGB.icc) — PDF 1.3, 4.x (sGrey-v4.icc) — by Table 67.
    for (bytes, n, alternate) in [
        (srgb(), 3usize, &b"DeviceRGB"[..]),
        (grey_v4(), 1, &b"DeviceGray"[..]),
    ] {
        let mut doc = Document::new(Version { major: 1, minor: 0 }, &Limits::default()).unwrap();
        let mut draw = common::draw();
        let id = draw.icc(Arc::clone(&bytes)).unwrap();
        let mut canvas = draw.canvas();
        canvas
            .fill(
                &ifpdf_draw::Path::from_rect(0.0, 0.0, 10.0, 10.0),
                ifpdf_draw::FillRule::NonZero,
                &Paint::Icc(id, vec![0.5; n]),
            )
            .unwrap();
        let error = canvas
            .fill(
                &ifpdf_draw::Path::from_rect(0.0, 0.0, 10.0, 10.0),
                ifpdf_draw::FillRule::NonZero,
                &Paint::Icc(id, vec![0.5; n + 1]),
            )
            .unwrap_err();
        assert_eq!(error.code, "draw.color");
        let drawing = canvas.finish();
        draw.page(&mut doc, &page(), drawing).unwrap();
        let (_, back) = reopen(&doc);
        let page = back.page(1).unwrap().unwrap();
        let resources = dict(&back, page.id().unwrap());
        let Some(Object::Dict(resources)) = resources.get(b"Resources").cloned() else {
            panic!();
        };
        let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace").cloned() else {
            panic!();
        };
        let space = object(&back, spaces.get(b"Cs1").unwrap().as_ref_id().unwrap());
        let Object::Array(items) = space else {
            panic!()
        };
        let stream = items[1].as_ref_id().unwrap();
        let stream_dict = dict(&back, stream);
        assert_eq!(stream_dict.get(b"N"), Some(&Object::Int(n as i64)));
        assert_eq!(name_of(&stream_dict, b"Alternate"), alternate);
        assert_eq!(data(&back, stream), bytes.to_vec());
        let (major, minor) = (bytes[8], bytes[9] >> 4);
        let want = match (major, minor) {
            (2, 0..=1) => Version { major: 1, minor: 3 },
            (2, 2..=3) => Version { major: 1, minor: 4 },
            (4, 0) => Version { major: 1, minor: 5 },
            (4, 1) => Version { major: 1, minor: 6 },
            (4, _) => Version { major: 1, minor: 7 },
            other => panic!("profile version {other:?}"),
        };
        assert_eq!(doc.version(), want, "profile {major}.{minor}");
    }
}

#[test]
fn raw_samples_spaces_and_masks() {
    let mut doc = new_doc();
    let mut draw = draw();
    let spot = draw
        .ink(Ink::Spot {
            name: "Лак".into(),
            alternate: Alternate::Cmyk([0.0, 0.0, 0.2, 0.0]),
        })
        .unwrap();
    let cyan = draw.ink(Ink::Process(ifpdf_draw::Process::Cyan)).unwrap();
    let set = draw.ink_set(&[cyan, spot]).unwrap();
    let (w, h) = (3u32, 2u32);
    let cases: Vec<(RawSpace, u8, &[u8])> = vec![
        (RawSpace::Gray, 1, b"DeviceGray"),
        (RawSpace::Rgb, 3, b"DeviceRGB"),
        (RawSpace::Cmyk, 4, b"DeviceCMYK"),
        (RawSpace::Lab, 3, b"Lab"),
        (RawSpace::Ink(spot), 1, b"Separation"),
        (RawSpace::Set(set), 2, b"DeviceN"),
    ];
    let mut ids = Vec::new();
    for (space, n, _) in &cases {
        let bytes: Vec<u8> = (0..w * h * u32::from(*n)).map(|i| (i * 11) as u8).collect();
        let info = draw
            .image(
                ImageSource::Raw(RawImage {
                    width: w,
                    height: h,
                    bpc: 8,
                    space: *space,
                    data: Arc::from(bytes.clone()),
                    mask: None,
                }),
                &options(),
            )
            .unwrap();
        assert_eq!(info.components, *n);
        ids.push((info.id, bytes));
    }
    // An explicit mask (bit 1 is painted, `/Decode [1 0]`) and a soft one.
    let hard = draw
        .image(
            ImageSource::Raw(RawImage {
                width: w,
                height: h,
                bpc: 8,
                space: RawSpace::Gray,
                data: Arc::from(vec![9u8; 6]),
                mask: Some(RawMask::Hard(Arc::from(vec![0b1010_0000u8, 0b0100_0000]))),
            }),
            &options(),
        )
        .unwrap();
    let soft = draw
        .image(
            ImageSource::Raw(RawImage {
                width: w,
                height: h,
                bpc: 8,
                space: RawSpace::Gray,
                data: Arc::from(vec![9u8; 6]),
                mask: Some(RawMask::Soft {
                    bpc: 8,
                    data: Arc::from(vec![1u8, 2, 3, 4, 5, 6]),
                }),
            }),
            &options(),
        )
        .unwrap();
    // A wrong data length — `draw.image_data`.
    let error = draw
        .image(
            ImageSource::Raw(RawImage {
                width: w,
                height: h,
                bpc: 8,
                space: RawSpace::Rgb,
                data: Arc::from(vec![0u8; 17]),
                mask: None,
            }),
            &options(),
        )
        .unwrap_err();
    assert_eq!(error.code, "draw.image_data");
    let mut canvas = draw.canvas();
    for (id, _) in &ids {
        canvas.image(*id, Affine::IDENTITY).unwrap();
    }
    canvas.image(hard.id, Affine::IDENTITY).unwrap();
    canvas.image(soft.id, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    let placed = images(&back);
    assert_eq!(placed.len(), cases.len() + 2);
    for (((id, dict), (space, _, head)), (_, bytes)) in placed.iter().zip(&cases).zip(&ids) {
        assert_eq!(space_head(&back, dict), *head, "{space:?}");
        assert_eq!(data(&back, *id), *bytes, "{space:?}");
    }
    let hard_dict = &placed[cases.len()].1;
    let mask = reference(hard_dict, b"Mask");
    let mask_dict = dict(&back, mask);
    assert_eq!(mask_dict.get(b"ImageMask"), Some(&Object::Bool(true)));
    assert_eq!(decode_of(&mask_dict), Some(vec![1.0, 0.0]));
    assert_eq!(data(&back, mask), [0b1010_0000, 0b0100_0000]);
    let soft_dict = &placed[cases.len() + 1].1;
    assert_eq!(
        data(&back, reference(soft_dict, b"SMask")),
        [1, 2, 3, 4, 5, 6]
    );
}

#[test]
fn dedup_and_unplaced_images() {
    let mut doc = new_doc();
    let mut draw = draw();
    let bytes: Arc<[u8]> = Arc::from(jpeg(ifpdf_jpeg::Pixels::Gray, &[100], None));
    let a = draw
        .image(ImageSource::Jpeg(Arc::clone(&bytes)), &options())
        .unwrap()
        .id;
    let b = draw
        .image(ImageSource::Jpeg(Arc::from(bytes.to_vec())), &options())
        .unwrap()
        .id;
    assert_eq!(a, b);
    let c = draw
        .image(
            ImageSource::Jpeg(Arc::clone(&bytes)),
            &ImageOptions {
                interpolate: true,
                ..options()
            },
        )
        .unwrap()
        .id;
    assert_ne!(a, c);
    // Registered and not placed — did not get into the output.
    let unused = draw
        .image(
            ImageSource::Jpeg(Arc::from(jpeg(ifpdf_jpeg::Pixels::Gray, &[7], None))),
            &options(),
        )
        .unwrap()
        .id;
    let _ = unused;
    let mut canvas = draw.canvas();
    canvas.image(a, Affine::IDENTITY).unwrap();
    canvas.image(b, Affine::scale(2.0, 2.0)).unwrap();
    canvas.image(c, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    // A second page with the same image — the same object.
    let mut canvas = draw.canvas();
    canvas.image(a, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    let images_count = common::count(&back, |object| {
        common::has_name(object, b"Subtype", b"Image")
    });
    assert_eq!(images_count, 2);
    assert_eq!(images(&back).len(), 2);
    let interpolated = images(&back)
        .iter()
        .filter(|(_, d)| d.get(b"Interpolate").is_some())
        .count();
    assert_eq!(interpolated, 1);
}

#[test]
fn stencil_and_layer() {
    let mut doc = new_doc();
    let mut draw = draw();
    let spot = draw
        .ink(Ink::Spot {
            name: "Белила".into(),
            alternate: Alternate::Cmyk([0.0, 0.0, 0.0, 0.1]),
        })
        .unwrap();
    let mask = draw
        .stencil(10, 2, Arc::from(vec![0xff, 0xc0, 0x00, 0x00]))
        .unwrap();
    let error = draw
        .stencil(10, 2, Arc::from(vec![0xff, 0xc0, 0x00]))
        .unwrap_err();
    assert_eq!(error.code, "draw.image_data");
    let layer = draw
        .layer(
            &mut doc,
            &ifpdf_draw::Layer {
                name: "Картинки".into(),
                intent: ifpdf_draw::Intent::View,
                view: true,
                print: true,
                export: true,
                locked: false,
                extra: Vec::new(),
            },
        )
        .unwrap()
        .value;
    let gray = draw
        .image(
            ImageSource::Jpeg(Arc::from(jpeg(ifpdf_jpeg::Pixels::Gray, &[100], None))),
            &ImageOptions {
                layer: Some(layer),
                ..options()
            },
        )
        .unwrap();
    let mut canvas = draw.canvas();
    let error = canvas.image(mask, Affine::IDENTITY).unwrap_err();
    assert_eq!(error.code, "draw.image_kind");
    let error = canvas
        .stencil(gray.id, &Paint::Gray(0.0), Affine::IDENTITY)
        .unwrap_err();
    assert_eq!(error.code, "draw.image_kind");
    canvas
        .stencil(mask, &Paint::Ink(spot, 1.0), Affine::scale(200.0, 100.0))
        .unwrap();
    canvas.image(gray.id, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    let placed = images(&back);
    let stencil = &placed[0].1;
    assert_eq!(stencil.get(b"ImageMask"), Some(&Object::Bool(true)));
    assert_eq!(decode_of(stencil), Some(vec![1.0, 0.0]));
    assert!(stencil.get(b"ColorSpace").is_none());
    assert_eq!(data(&back, placed[0].0), [0xff, 0xc0, 0x00, 0x00]);
    assert!(placed[1].1.get(b"OC").is_some());
    let page = back.page(1).unwrap().unwrap();
    let content = String::from_utf8(data(&back, reference(page.dict(), b"Contents"))).unwrap();
    let content = content.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(content.contains("/Cs1 cs 1 scn /Im1 Do"), "{content}");
    let _ = SaveOptions::default();
}

#[test]
fn compressed_checked_against_file_bytes() {
    use png::{BitDepth, ColorType};
    // 64 × 64 RGB noise: the compressed size above 2,000 bytes — `Limit` `draw.file_bytes` at the
    // commit, `draw.image` — `Ok`; a document without the page.
    let mut state = 7u32;
    let rows: Vec<u8> = (0..64 * 64 * 3)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as u8
        })
        .collect();
    let bytes = png_file(
        64,
        64,
        ColorType::Rgb,
        BitDepth::Eight,
        &rows,
        Chunks::default(),
    );
    let limits = Limits {
        file_bytes: 2_000,
        ..Limits::default()
    };
    let mut doc = Document::new(common::V14, &limits).unwrap();
    let mut draw = draw();
    let info = draw
        .image(ImageSource::Png(Arc::from(bytes)), &options())
        .unwrap();
    let mut canvas = draw.canvas();
    canvas.image(info.id, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    let error = draw.page(&mut doc, &page(), drawing).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.file_bytes")
    );
    assert_eq!(doc.page_count(), 0);
}

/// The version after a page with one image in a PDF 1.0 document (R5).
fn version_with(source: ImageSource) -> Version {
    let mut doc = Document::new(Version { major: 1, minor: 0 }, &Limits::default()).unwrap();
    let mut draw = draw();
    let info = draw.image(source, &options()).unwrap();
    placed(&mut draw, &mut doc, info.id);
    let (_, back) = reopen(&doc);
    assert_eq!(back.version(), doc.version());
    doc.version()
}

#[test]
fn image_versions() {
    use png::{BitDepth, ColorType};
    let v = |minor| Version { major: 1, minor };
    let raw = |mask| {
        ImageSource::Raw(RawImage {
            width: 2,
            height: 1,
            bpc: 8,
            space: RawSpace::Gray,
            data: Arc::from(vec![1u8, 2]),
            mask,
        })
    };
    // FlateDecode — PDF 1.2 (Table 6); an explicit mask — 1.3 (Table 89); `/SMask` — 1.4.
    assert_eq!(version_with(raw(None)), v(2));
    assert_eq!(
        version_with(raw(Some(RawMask::Hard(Arc::from(vec![0x80u8]))))),
        v(3)
    );
    assert_eq!(
        version_with(raw(Some(RawMask::Soft {
            bpc: 8,
            data: Arc::from(vec![1u8, 2]),
        }))),
        v(4)
    );
    // 16 bits — 1.5; a colour key mask — 1.3.
    let rows = samples(2, 2, 1, 16);
    let bytes = png_file(
        2,
        2,
        ColorType::Grayscale,
        BitDepth::Sixteen,
        &rows,
        Chunks::default(),
    );
    assert_eq!(version_with(ImageSource::Png(Arc::from(bytes))), v(5));
    let rows = samples(2, 2, 1, 8);
    let bytes = png_file(
        2,
        2,
        ColorType::Grayscale,
        BitDepth::Eight,
        &rows,
        Chunks {
            trns: Some(&[0, 1]),
            ..Chunks::default()
        },
    );
    assert_eq!(version_with(ImageSource::Png(Arc::from(bytes))), v(3));
}

#[test]
fn samples_product_checked() {
    // Diff review of part 2, item 6: 2³⁰ × 2³⁰ × 16 is outside u64 — `Limit`, not an overflow.
    let mut draw = Draw::new(ifpdf_draw::DrawLimits {
        image_dimension: 1 << 31,
        ..ifpdf_draw::DrawLimits::default()
    });
    let inks: Vec<_> = (0..16)
        .map(|i| {
            draw.ink(Ink::Spot {
                name: format!("Краска {i}"),
                alternate: Alternate::Cmyk([0.0, 0.0, 0.0, 0.5]),
            })
            .unwrap()
        })
        .collect();
    let set = draw.ink_set(&inks).unwrap();
    let error = draw
        .image(
            ImageSource::Raw(RawImage {
                width: 1 << 30,
                height: 1 << 30,
                bpc: 8,
                space: RawSpace::Set(set),
                data: Arc::from(vec![0u8; 16]),
                mask: None,
            }),
            &options(),
        )
        .unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.image_samples"),
        "{error}"
    );
}

#[test]
fn jpeg_bytes_before_marker_skipped() {
    // Diff review of part 2, item 9: libjpeg-turbo skips non-`FF` bytes between segments
    // (`next_marker`); the `ifpdf_jpeg` header accepts such a file — and so does `draw.image`, the
    // stream data is the input byte for byte.
    let mut bytes = jpeg(ifpdf_jpeg::Pixels::Gray, &[128], None);
    let first = 4 + usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
    bytes.splice(first..first, [0x00, 0x12]);
    assert!(ifpdf_jpeg::read_header(&bytes, &ifpdf_jpeg::Limits::default()).is_ok());
    // The skip is with a warning, as `JWRN_EXTRANEOUS_DATA` of libjpeg-turbo (re-review, minor item
    // 9); a file without extra bytes has none.
    let codes = |bytes: &[u8]| -> Vec<&'static str> {
        let info = draw()
            .image(ImageSource::Jpeg(Arc::from(bytes)), &options())
            .unwrap();
        info.warnings.iter().map(|w| w.code).collect()
    };
    assert_eq!(codes(&bytes), ["draw.jpeg_extraneous"]);
    assert!(codes(&jpeg(ifpdf_jpeg::Pixels::Gray, &[128], None)).is_empty());
    let (doc, id, _) = one(ImageSource::Jpeg(Arc::from(bytes.clone())), &options());
    assert_eq!(raw_stream(&doc, id), bytes);
    // Garbage without a marker to the end — a parse refusal, not a panic.
    let mut cut = bytes[..first + 2].to_vec();
    cut.extend_from_slice(&[0x00; 8]);
    let error = draw()
        .image(ImageSource::Jpeg(Arc::from(cut)), &options())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Input, "{error}");
}
