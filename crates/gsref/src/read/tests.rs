//! A3: читатели без gs. Файлы собираются в тесте.
use super::*;
use crate::Plane;

const MAX: u64 = 1 << 30;

/// Устройство TIFF одной пластины.
#[derive(Clone, Copy)]
pub(crate) struct TiffSpec {
    pub big: bool,
    pub width: u32,
    pub height: u32,
    pub bits: u16,
    pub photometric: u16,
    pub lzw: bool,
    pub rows_per_strip: u32,
}

/// TIFF одной пластины: `values` — сырые отсчёты файла (не краска).
pub(crate) fn write_tiff(spec: TiffSpec, values: &[u16]) -> Vec<u8> {
    let TiffSpec {
        big,
        width,
        height,
        bits,
        photometric,
        lzw,
        rows_per_strip,
    } = spec;
    let u16b = |v: u16| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let u32b = |v: u32| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let sample = usize::from(bits / 8);
    let row = width as usize * sample;
    let mut raw = Vec::new();
    for &v in values {
        if bits == 8 {
            raw.push(v as u8);
        } else {
            raw.extend_from_slice(&u16b(v));
        }
    }
    let mut strips = Vec::new();
    for chunk in raw.chunks(row * rows_per_strip as usize) {
        strips.push(if lzw {
            ifpdf_cos::testing::lzw_encode(chunk, true, 0).bytes
        } else {
            chunk.to_vec()
        });
    }
    let mut out = Vec::new();
    out.extend_from_slice(if big { b"MM\0*" } else { b"II*\0" });
    out.extend_from_slice(&u32b(0));
    let mut offsets = Vec::new();
    for strip in &strips {
        offsets.push(out.len() as u32);
        out.extend_from_slice(strip);
        if out.len() % 2 == 1 {
            out.push(0);
        }
    }
    // Массивы смещений и длин полос — после данных.
    let offsets_at = out.len() as u32;
    for &o in &offsets {
        out.extend_from_slice(&u32b(o));
    }
    let counts_at = out.len() as u32;
    for strip in &strips {
        out.extend_from_slice(&u32b(strip.len() as u32));
    }
    let ifd = out.len() as u32;
    out[4..8].copy_from_slice(&u32b(ifd));
    let n = strips.len() as u32;
    let mut entries: Vec<(u16, u16, u32, [u8; 4])> = vec![
        (256, 4, 1, u32b(width)),
        (257, 4, 1, u32b(height)),
        (258, 3, 1, pad(u16b(bits))),
        (259, 3, 1, pad(u16b(if lzw { 5 } else { 1 }))),
        (262, 3, 1, pad(u16b(photometric))),
        (277, 3, 1, pad(u16b(1))),
        (278, 4, 1, u32b(rows_per_strip)),
    ];
    if n == 1 {
        entries.push((273, 4, 1, u32b(offsets[0])));
        entries.push((279, 4, 1, u32b(strips[0].len() as u32)));
    } else {
        entries.push((273, 4, n, u32b(offsets_at)));
        entries.push((279, 4, n, u32b(counts_at)));
    }
    entries.sort_by_key(|e| e.0);
    out.extend_from_slice(&u16b(entries.len() as u16));
    for (tag, kind, count, value) in entries {
        out.extend_from_slice(&u16b(tag));
        out.extend_from_slice(&u16b(kind));
        out.extend_from_slice(&u32b(count));
        out.extend_from_slice(&value);
    }
    out.extend_from_slice(&u32b(0));
    out
}

/// 8 бит, `min-is-black`.
pub(crate) fn spec(big: bool, width: u32, height: u32, lzw: bool, rows_per_strip: u32) -> TiffSpec {
    TiffSpec {
        big,
        width,
        height,
        bits: 8,
        photometric: 1,
        lzw,
        rows_per_strip,
    }
}

fn pad(two: [u8; 2]) -> [u8; 4] {
    [two[0], two[1], 0, 0]
}

/// PSD CMYK: `channels` — сырые отсчёты каналов (65535 или 255 − краска).
pub(crate) fn write_psd(
    width: u32,
    height: u32,
    bits: u16,
    channels: &[Vec<u16>],
    names: Option<&[u8]>,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&(channels.len() as u16).to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&bits.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    let mut resources = Vec::new();
    // Посторонний ресурс с нечётной длиной — проверка выравнивания.
    resources.extend_from_slice(b"8BIM");
    resources.extend_from_slice(&1005u16.to_be_bytes());
    resources.extend_from_slice(&[0, 0]);
    resources.extend_from_slice(&3u32.to_be_bytes());
    resources.extend_from_slice(&[1, 2, 3, 0]);
    if let Some(names) = names {
        resources.extend_from_slice(b"8BIM");
        resources.extend_from_slice(&1006u16.to_be_bytes());
        resources.extend_from_slice(&[0, 0]);
        resources.extend_from_slice(&(names.len() as u32).to_be_bytes());
        resources.extend_from_slice(names);
        if names.len() % 2 == 1 {
            resources.push(0);
        }
    }
    out.extend_from_slice(&(resources.len() as u32).to_be_bytes());
    out.extend_from_slice(&resources);
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    for channel in channels {
        for &v in channel {
            if bits == 8 {
                out.push(v as u8);
            } else {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
    }
    out
}

pub(crate) fn write_png(
    width: u32,
    height: u32,
    color: png::ColorType,
    depth: png::BitDepth,
    data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
    }
    out
}

/// Краска 3×2: разные значения во всех пикселях.
fn ink8() -> Vec<u16> {
    vec![0, 1, 127, 128, 254, 255]
}

fn ink16() -> Vec<u16> {
    vec![0, 1, 257, 32768, 65534, 65535]
}

#[test]
fn tiff_variants() {
    for big in [false, true] {
        for lzw in [false, true] {
            for (bits, ink) in [(8u16, ink8()), (16u16, ink16())] {
                let max: u16 = if bits == 8 { 255 } else { 65535 };
                for photometric in [0u16, 1] {
                    for rows in [1u32, 2] {
                        // min-is-black: в файле макс − краска; min-is-white: краска.
                        let file_values: Vec<u16> = ink
                            .iter()
                            .map(|&v| if photometric == 1 { max - v } else { v })
                            .collect();
                        let spec = TiffSpec {
                            big,
                            width: 3,
                            height: 2,
                            bits,
                            photometric,
                            lzw,
                            rows_per_strip: rows,
                        };
                        let data = write_tiff(spec, &file_values);
                        let gray = tiff(&data, MAX).unwrap_or_else(|e| {
                            panic!("big {big} lzw {lzw} bits {bits} ph {photometric}: {e:?}")
                        });
                        assert_eq!((gray.width, gray.height), (3, 2));
                        let expected = if bits == 8 {
                            Samples::U8(ink.iter().map(|&v| v as u8).collect())
                        } else {
                            Samples::U16(ink.clone())
                        };
                        assert_eq!(gray.ink, expected);
                    }
                }
            }
        }
    }
}

#[test]
fn tiff_refusals() {
    let values = vec![0u16; 6];
    let base = write_tiff(spec(false, 3, 2, false, 2), &values);
    assert!(tiff(&base, MAX).is_ok());
    // Предел пикселей.
    assert_eq!(tiff(&base, 5).unwrap_err().kind, ReadErrorKind::Limit);
    // Predictor 2 — не поддержано.
    let mut predicted = base.clone();
    let ifd = u32::from_le_bytes(predicted[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes([predicted[ifd], predicted[ifd + 1]]) as usize;
    // Заменить тег 277 (SamplesPerPixel) на 317 (Predictor) = 2 — порядок тегов не важен читателю.
    for k in 0..count {
        let at = ifd + 2 + 12 * k;
        if u16::from_le_bytes([predicted[at], predicted[at + 1]]) == 277 {
            predicted[at..at + 2].copy_from_slice(&317u16.to_le_bytes());
            predicted[at + 8..at + 10].copy_from_slice(&2u16.to_le_bytes());
        }
    }
    assert_eq!(
        tiff(&predicted, MAX).unwrap_err().kind,
        ReadErrorKind::Unsupported
    );
}

pub(crate) fn cmyk_channels(bits: u16, spots: &[Vec<u16>]) -> Vec<Vec<u16>> {
    let max: u16 = if bits == 8 { 255 } else { 65535 };
    let mut out = vec![
        vec![max - 1, max, max, max],
        vec![max, max - 2, max, max],
        vec![max, max, max - 3, max],
        vec![max, max, max, max - 4],
    ];
    out.extend(spots.iter().cloned());
    out
}

#[test]
fn psd_names_and_values() {
    for bits in [8u16, 16] {
        let max: u16 = if bits == 8 { 255 } else { 65535 };
        let channels = cmyk_channels(bits, &[vec![0, max, max, max], vec![max; 4]]);
        // `Die` и пустое имя — `03 44 69 65 00 00` при размере 6 (байт выравнивания, З3).
        let data = write_psd(2, 2, bits, &channels, Some(&[3, b'D', b'i', b'e', 0, 0]));
        let image = psd(&data, MAX).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        let names: Vec<&[u8]> = image.channels.iter().map(|(n, _)| n.as_slice()).collect();
        assert_eq!(
            names,
            [
                b"Cyan".as_slice(),
                b"Magenta",
                b"Yellow",
                b"Black",
                b"Die",
                b""
            ]
        );
        let rendered = psd_rendered(image).unwrap();
        let names: Vec<&[u8]> = rendered.plates.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(
            names,
            [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black", b"Die"]
        );
        let die = &rendered.plates[4];
        let full = u32::from(max);
        match &die.ink {
            Samples::U8(v) => assert_eq!(
                v.iter().map(|&x| u32::from(x)).collect::<Vec<_>>(),
                [full, 0, 0, 0]
            ),
            Samples::U16(v) => assert_eq!(
                v.iter().map(|&x| u32::from(x)).collect::<Vec<_>>(),
                [full, 0, 0, 0]
            ),
        }
        assert_eq!(
            rendered.bits,
            if bits == 8 {
                Bits::Eight
            } else {
                Bits::Sixteen
            }
        );
    }
}

/// Безымянный канал с краской — свободное место с пластиной `All` (`research/23` §1.4):
/// плоскость с пустым именем по порядку каналов (бриф S1-15, Р13; ожидание сменено —
/// было «ошибка чтения»).
#[test]
fn psd_empty_name_with_ink_is_a_plane() {
    let channels = cmyk_channels(
        16,
        &[vec![0, 65535, 65535, 65535], vec![65535, 65535, 65535, 1]],
    );
    let data = write_psd(2, 2, 16, &channels, Some(&[3, b'D', b'i', b'e', 0, 0]));
    let image = psd(&data, MAX).unwrap();
    let rendered = psd_rendered(image).unwrap();
    let names: Vec<&[u8]> = rendered.plates.iter().map(|p| p.name.as_slice()).collect();
    assert_eq!(
        names,
        [
            b"Cyan".as_slice(),
            b"Magenta",
            b"Yellow",
            b"Black",
            b"Die",
            b""
        ]
    );
    assert_eq!(rendered.plates[5].ink, Samples::U16(vec![0, 0, 0, 65534]));
}

#[test]
fn psd_name_count_must_match_channels() {
    let channels = cmyk_channels(16, &[vec![65535; 4]]);
    // Имён два при одном канале плашки.
    let two = write_psd(2, 2, 16, &channels, Some(&[3, b'D', b'i', b'e', 1, b'X']));
    assert_eq!(psd(&two, MAX).unwrap_err().kind, ReadErrorKind::Unreadable);
    // Остаток больше одного нулевого байта.
    let tail = write_psd(2, 2, 16, &channels, Some(&[3, b'D', b'i', b'e', 0, 0]));
    assert_eq!(psd(&tail, MAX).unwrap_err().kind, ReadErrorKind::Unreadable);
    // Имени нет вовсе.
    let none = write_psd(2, 2, 16, &channels, None);
    assert_eq!(psd(&none, MAX).unwrap_err().kind, ReadErrorKind::Unreadable);
    // Имя длиннее остатка ресурса.
    let short = write_psd(2, 2, 16, &channels, Some(&[9, b'D']));
    assert_eq!(
        psd(&short, MAX).unwrap_err().kind,
        ReadErrorKind::Unreadable
    );
    // Ровно одно имя с байтом выравнивания — верно.
    let ok = write_psd(2, 2, 16, &channels, Some(&[3, b'D', b'i', b'e', 0]));
    assert!(psd(&ok, MAX).is_ok());
}

#[test]
fn png_variants() {
    use png::{BitDepth, ColorType};
    let gray = write_png(3, 1, ColorType::Grayscale, BitDepth::Eight, &[0, 128, 255]);
    let PngImage::Gray(g) = png(&gray, MAX).unwrap() else {
        panic!()
    };
    assert_eq!(g.ink, Samples::U8(vec![255, 127, 0]));

    let gray16 = write_png(
        2,
        1,
        ColorType::Grayscale,
        BitDepth::Sixteen,
        &[0, 0, 0xff, 0xfe],
    );
    let PngImage::Gray(g) = png(&gray16, MAX).unwrap() else {
        panic!()
    };
    assert_eq!(g.ink, Samples::U16(vec![65535, 1]));

    let rgb = write_png(
        2,
        1,
        ColorType::Rgb,
        BitDepth::Eight,
        &[0, 10, 255, 255, 254, 1],
    );
    let PngImage::Rgb { channels, .. } = png(&rgb, MAX).unwrap() else {
        panic!()
    };
    assert_eq!(channels, [vec![255, 0], vec![245, 1], vec![0, 254]]);

    let rgba = write_png(
        2,
        1,
        ColorType::Rgba,
        BitDepth::Eight,
        &[0, 10, 255, 255, 254, 255, 1, 255],
    );
    let PngImage::Rgb { channels, .. } = png(&rgba, MAX).unwrap() else {
        panic!()
    };
    assert_eq!(channels, [vec![255, 1], vec![245, 0], vec![0, 254]]);

    let alpha = write_png(
        2,
        1,
        ColorType::Rgba,
        BitDepth::Eight,
        &[0, 10, 255, 255, 254, 255, 1, 254],
    );
    assert_eq!(png(&alpha, MAX).unwrap_err().kind, ReadErrorKind::Alpha);

    let ga = write_png(1, 1, ColorType::GrayscaleAlpha, BitDepth::Eight, &[0, 255]);
    assert_eq!(png(&ga, MAX).unwrap_err().kind, ReadErrorKind::Unsupported);
    let rgb16 = write_png(1, 1, ColorType::Rgb, BitDepth::Sixteen, &[0; 6]);
    assert_eq!(
        png(&rgb16, MAX).unwrap_err().kind,
        ReadErrorKind::Unsupported
    );
}

/// Каждое усечение — ошибка; каждая замена байта на 0x00 и 0xFF — ошибка или растр,
/// но не паника.
#[test]
fn damaged_files_do_not_panic() {
    let tiff_file = write_tiff(
        spec(false, 4, 3, true, 2),
        &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
    );
    let psd_file = write_psd(
        2,
        2,
        16,
        &cmyk_channels(16, &[vec![0, 65535, 65535, 65535]]),
        Some(&[3, b'D', b'i', b'e']),
    );
    let png_file = write_png(2, 2, png::ColorType::Rgb, png::BitDepth::Eight, &[9; 12]);
    type Reads<'a> = &'a dyn Fn(&[u8]) -> bool;
    let readers: [(&str, &[u8], Reads); 3] = [
        ("tiff", &tiff_file, &|d| tiff(d, MAX).is_ok()),
        ("psd", &psd_file, &|d| {
            psd(d, MAX).and_then(psd_rendered).is_ok()
        }),
        ("png", &png_file, &|d| png(d, MAX).is_ok()),
    ];
    for (name, file, read) in readers {
        assert!(read(file), "{name}: целый файл читается");
        for len in 0..file.len() {
            assert!(!read(&file[..len]), "{name}: усечение до {len} прочитано");
        }
        for at in 0..file.len() {
            for byte in [0x00, 0xff] {
                let mut damaged = file.to_vec();
                damaged[at] = byte;
                let _ = read(&damaged);
            }
        }
    }
}

#[test]
fn tiff_tags_listed() {
    let data = write_tiff(spec(true, 1, 1, false, 1), &[0]);
    let tags = tiff_tag_ids(&data).unwrap();
    assert!(tags.contains(&256) && !tags.contains(&306));
}

#[test]
fn psd_rendered_keeps_plane_sizes() {
    let channels = cmyk_channels(8, &[]);
    let rendered = psd_rendered(psd(&write_psd(2, 2, 8, &channels, None), MAX).unwrap()).unwrap();
    assert!(rendered.check().is_ok());
    assert_eq!(
        rendered.plates[0],
        Plane {
            name: b"Cyan".to_vec(),
            ink: Samples::U8(vec![1, 0, 0, 0])
        }
    );
}

#[test]
fn rgb_png_limit_counts_three_planes() {
    let rgb = write_png(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[0; 6]);
    assert_eq!(png(&rgb, 5).unwrap_err().kind, ReadErrorKind::Limit);
    assert!(png(&rgb, 6).is_ok());
    let gray = write_png(
        2,
        1,
        png::ColorType::Grayscale,
        png::BitDepth::Eight,
        &[0; 2],
    );
    assert!(png(&gray, 2).is_ok());
}

/// Заголовок 30000 × 30000 при полосе в несколько байт — ошибка по полосам, а не
/// попытка занять память под весь растр.
#[test]
fn huge_header_with_tiny_strip() {
    for lzw in [false, true] {
        let mut data = write_tiff(spec(false, 2, 1, lzw, 1), &[0, 0]);
        let ifd = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes([data[ifd], data[ifd + 1]]) as usize;
        for k in 0..count {
            let at = ifd + 2 + 12 * k;
            let tag = u16::from_le_bytes([data[at], data[at + 1]]);
            if tag == 256 || tag == 257 || tag == 278 {
                data[at + 8..at + 12].copy_from_slice(&30_000u32.to_le_bytes());
            }
        }
        let error = tiff(&data, 1 << 31).unwrap_err();
        assert_eq!(
            error.kind,
            ReadErrorKind::Unreadable,
            "lzw {lzw}: {error:?}"
        );
    }
}

/// Композит Separated 4 × 8 бит (`p<N>.tif` `tiffsep`): `cmyk` — C, M, Y, K по пикселям;
/// `patch` — замены значений тегов (номер, тип, число, значение в записи).
pub(crate) fn write_composite(
    big: bool,
    width: u32,
    height: u32,
    lzw: bool,
    rows_per_strip: u32,
    cmyk: &[u8],
    patch: &[(u16, u16, u32, [u8; 4])],
) -> Vec<u8> {
    let u16b = |v: u16| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let u32b = |v: u32| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let row = width as usize * 4;
    let strips: Vec<Vec<u8>> = cmyk
        .chunks(row * rows_per_strip as usize)
        .map(|chunk| {
            if lzw {
                ifpdf_cos::testing::lzw_encode(chunk, true, 0).bytes
            } else {
                chunk.to_vec()
            }
        })
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(if big { b"MM\0*" } else { b"II*\0" });
    out.extend_from_slice(&u32b(0));
    let mut offsets = Vec::new();
    for strip in &strips {
        offsets.push(out.len() as u32);
        out.extend_from_slice(strip);
        if out.len() % 2 == 1 {
            out.push(0);
        }
    }
    let bits_at = out.len() as u32;
    for _ in 0..4 {
        out.extend_from_slice(&u16b(8));
    }
    let offsets_at = out.len() as u32;
    for &o in &offsets {
        out.extend_from_slice(&u32b(o));
    }
    let counts_at = out.len() as u32;
    for strip in &strips {
        out.extend_from_slice(&u32b(strip.len() as u32));
    }
    let ifd = out.len() as u32;
    out[4..8].copy_from_slice(&u32b(ifd));
    let n = strips.len() as u32;
    let mut entries: Vec<(u16, u16, u32, [u8; 4])> = vec![
        (256, 4, 1, u32b(width)),
        (257, 4, 1, u32b(height)),
        (258, 3, 4, u32b(bits_at)),
        (259, 3, 1, pad(u16b(if lzw { 5 } else { 1 }))),
        (262, 3, 1, pad(u16b(5))),
        (
            273,
            4,
            n,
            if n == 1 {
                u32b(offsets[0])
            } else {
                u32b(offsets_at)
            },
        ),
        (277, 3, 1, pad(u16b(4))),
        (278, 4, 1, u32b(rows_per_strip)),
        (
            279,
            4,
            n,
            if n == 1 {
                u32b(strips[0].len() as u32)
            } else {
                u32b(counts_at)
            },
        ),
        (284, 3, 1, pad(u16b(1))),
    ];
    for &(tag, kind, count, value) in patch {
        let value = if kind == 3 {
            pad(u16b(u16::from_le_bytes([value[0], value[1]])))
        } else {
            value
        };
        match entries.iter_mut().find(|e| e.0 == tag) {
            Some(entry) => *entry = (tag, kind, count, value),
            None => entries.push((tag, kind, count, value)),
        }
    }
    entries.sort_by_key(|e| e.0);
    out.extend_from_slice(&u16b(entries.len() as u16));
    for (tag, kind, count, value) in entries {
        out.extend_from_slice(&u16b(tag));
        out.extend_from_slice(&u16b(kind));
        out.extend_from_slice(&u32b(count));
        out.extend_from_slice(&value);
    }
    out.extend_from_slice(&u32b(0));
    out
}

pub(crate) fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as u8
        })
        .collect()
}

#[test]
fn composite_variants() {
    let (w, h) = (37u32, 11u32);
    let cmyk = noise((w * h * 4) as usize, 7);
    for big in [false, true] {
        for lzw in [false, true] {
            for rows in [1, 4, h] {
                let file = write_composite(big, w, h, lzw, rows, &cmyk, &[]);
                let got = tiff_composite(&file, MAX).unwrap();
                assert_eq!(got, (w, h, cmyk.clone()), "big {big} lzw {lzw} rows {rows}");
            }
        }
    }
    // InkSet 1 (CMYK) — как пишет `ifpdf_plates`: читается так же.
    let file = write_composite(false, w, h, true, 4, &cmyk, &[(332, 3, 1, [1, 0, 0, 0])]);
    assert_eq!(tiff_composite(&file, MAX).unwrap().2, cmyk);
}

#[test]
fn composite_refusals() {
    let (w, h) = (5u32, 3u32);
    let cmyk = noise((w * h * 4) as usize, 3);
    let kind = |patch: &[(u16, u16, u32, [u8; 4])]| {
        tiff_composite(&write_composite(false, w, h, false, h, &cmyk, patch), MAX)
            .unwrap_err()
            .kind
    };
    use ReadErrorKind::{Limit, Unsupported};
    assert_eq!(
        kind(&[(262, 3, 1, [1, 0, 0, 0])]),
        Unsupported,
        "не Separated"
    );
    assert_eq!(kind(&[(277, 3, 1, [3, 0, 0, 0])]), Unsupported, "3 канала");
    assert_eq!(kind(&[(332, 3, 1, [2, 0, 0, 0])]), Unsupported, "InkSet 2");
    assert_eq!(kind(&[(284, 3, 1, [2, 0, 0, 0])]), Unsupported, "Planar 2");
    assert_eq!(kind(&[(259, 3, 1, [8, 0, 0, 0])]), Unsupported, "Deflate");
    assert_eq!(
        kind(&[(317, 3, 1, [2, 0, 0, 0])]),
        Unsupported,
        "Predictor 2"
    );
    let file = write_composite(false, w, h, false, h, &cmyk, &[]);
    assert_eq!(
        tiff_composite(&file, u64::from(w * h) - 1)
            .unwrap_err()
            .kind,
        Limit
    );
    // Обрезанный файл — ошибка, а не падение.
    for cut in 0..file.len() {
        let _ = tiff_composite(&file[..cut], MAX);
    }
    // Пластина (1 канал) — не композит.
    let plate = write_tiff(spec(false, w, h, false, h), &vec![0; (w * h) as usize]);
    assert_eq!(tiff_composite(&plate, MAX).unwrap_err().kind, Unsupported);
}

/// BigTIFF (версия 43, бриф S1-36, Р8 (з)) с теми же полосами, что `write_tiff`: смещения
/// полос — LONG8 (тип 16), IFD — 8-байтовые счётчики и значения.
pub(crate) fn write_bigtiff(spec: TiffSpec, values: &[u16]) -> Vec<u8> {
    let classic = write_tiff(spec, values);
    let rd = |at: usize| u32::from_le_bytes(classic[at..at + 4].try_into().unwrap());
    let ifd = rd(4) as usize;
    let n = u16::from_le_bytes([classic[ifd], classic[ifd + 1]]) as usize;
    let mut entries = Vec::new();
    for k in 0..n {
        let at = ifd + 2 + 12 * k;
        let tag = u16::from_le_bytes([classic[at], classic[at + 1]]);
        let kind = u16::from_le_bytes([classic[at + 2], classic[at + 3]]);
        let count = rd(at + 4);
        entries.push((tag, kind, count, rd(at + 8)));
    }
    // Данные полос — как есть, со сдвигом на 8 байт заголовка.
    let mut out = b"II\x2b\0\x08\0\0\0".to_vec();
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&classic[8..ifd]);
    let shift = |o: u32| u64::from(o) + 8;
    let mut table = Vec::new();
    for (tag, kind, count, value) in entries {
        let strips = tag == 273 || tag == 279;
        let list: Vec<u64> = match (strips, count) {
            (true, 1) => vec![if tag == 273 {
                shift(value)
            } else {
                u64::from(value)
            }],
            (true, _) => (0..count as usize)
                .map(|i| {
                    let v = rd(value as usize + 4 * i);
                    if tag == 273 { shift(v) } else { u64::from(v) }
                })
                .collect(),
            _ => Vec::new(),
        };
        if strips {
            let at = out.len() as u64;
            if list.len() > 1 {
                for v in &list {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            let slot = if list.len() > 1 { at } else { list[0] };
            table.push((tag, 16u16, list.len() as u64, slot));
        } else {
            table.push((tag, kind, u64::from(count), u64::from(value)));
        }
    }
    let at = out.len() as u64;
    out[8..16].copy_from_slice(&at.to_le_bytes());
    out.extend_from_slice(&(table.len() as u64).to_le_bytes());
    for (tag, kind, count, value) in table {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&0u64.to_le_bytes());
    out
}

/// Бриф S1-36, Р8 (з): BigTIFF читается в то же, что классический TIFF (одна и несколько
/// полос, с LZW и без); обрезанный BigTIFF — отказ, не паника.
#[test]
fn bigtiff_equals_classic() {
    for lzw in [false, true] {
        for rows in [1u32, 2] {
            let s = spec(false, 3, 2, lzw, rows);
            let values: Vec<u16> = ink8().iter().map(|&v| 255 - v).collect();
            let classic = tiff(&write_tiff(s, &values), 1_000).unwrap();
            let big = write_bigtiff(s, &values);
            assert_eq!(&big[..4], b"II\x2b\0");
            let read = tiff(&big, 1_000).unwrap();
            assert_eq!(
                (read.width, read.height, &read.ink),
                (classic.width, classic.height, &classic.ink)
            );
            for cut in [10, 20, big.len() - 3] {
                assert!(tiff(&big[..cut], 1_000).is_err());
            }
        }
    }
}

/// Смещения BigTIFF у края `u64` (IFD и список смещений полос) — отказ, не паника (ревью
/// диффа посадки 1 S1-36, принцип 7: сумма смещения с длиной переполнялась).
#[test]
fn bigtiff_offsets_near_u64_max() {
    let s = spec(false, 3, 2, false, 1);
    let values: Vec<u16> = ink8().iter().map(|&v| 255 - v).collect();
    let big = write_bigtiff(s, &values);
    assert!(tiff(&big, 1_000).is_ok());
    for ifd in [u64::MAX, u64::MAX - 3] {
        let mut bad = big.clone();
        bad[8..16].copy_from_slice(&ifd.to_le_bytes());
        assert!(tiff(&bad, 1_000).is_err(), "{ifd}");
    }
    let ifd = u64::from_le_bytes(big[8..16].try_into().unwrap()) as usize;
    // Число записей IFD: × 20 байт ещё помещается в u64, а с началом IFD — уже нет.
    let mut bad = big.clone();
    bad[ifd..ifd + 8].copy_from_slice(&(u64::MAX / 20).to_le_bytes());
    assert!(tiff(&bad, 1_000).is_err());
    let n = u64::from_le_bytes(big[ifd..ifd + 8].try_into().unwrap()) as usize;
    let strips = (0..n)
        .map(|k| ifd + 8 + 20 * k)
        .find(|&at| u16::from_le_bytes([big[at], big[at + 1]]) == 273)
        .unwrap();
    // Две полосы: смещения — списком вне записи, значение записи — его смещение.
    assert_eq!(
        u64::from_le_bytes(big[strips + 4..strips + 12].try_into().unwrap()),
        2
    );
    for offset in [u64::MAX - 7, u64::MAX] {
        let mut bad = big.clone();
        bad[strips + 12..strips + 20].copy_from_slice(&offset.to_le_bytes());
        assert!(tiff(&bad, 1_000).is_err(), "{offset}");
    }
}
