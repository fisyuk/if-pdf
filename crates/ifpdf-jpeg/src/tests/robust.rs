//! A7 `ifpdf-jpeg`: устойчивость и бомбы. Без паники и без падения процесса;
//! итог — `Ok` или `Err`. Тесты с пиком RSS — `#[ignore]`: их гоняют по одному
//! на бинарнике `--release` под `/usr/bin/time -l` (бриф S1-23, A7).

use super::golden::chunks;
use super::{XorShift, images};
use crate::{
    EncodeOptions, ErrorKind, Image, JpegColor, Limits, Pixels, decode, encode, ffi, read_header,
};

/// Базовый JPEG фасада.
fn baseline(img: &super::Img) -> Vec<u8> {
    encode(&img.image(), &EncodeOptions::default()).unwrap()
}

/// Параметры прослойки, как у `encode` с `EncodeOptions::default()`.
fn args(img: &super::Img) -> ffi::EncodeArgs {
    ffi::EncodeArgs {
        width: img.width,
        height: img.height,
        pixels: match img.pixels {
            Pixels::Gray => 0,
            Pixels::Rgb => 1,
            Pixels::Cmyk => 2,
        },
        quality: 75,
        subsampling: 2,
        ycc: -1,
        dpi: 0,
        progressive: false,
        lossless: false,
        out_cap: 0,
    }
}

/// Прогрессивный JPEG той же libjpeg: `jpeg_simple_progression`, как
/// `cjpeg -progressive` (только для тестов).
pub(crate) fn progressive(img: &super::Img) -> Vec<u8> {
    let args = ffi::EncodeArgs {
        progressive: true,
        ..args(img)
    };
    let jpeg = ffi::encode(&img.data, &args)
        .map_err(|r| r.message())
        .unwrap();
    assert!(read_header(&jpeg, &Limits::default()).unwrap().progressive);
    jpeg
}

fn image(name: &str, pixels: Pixels) -> super::Img {
    images(pixels).into_iter().find(|i| i.name == name).unwrap()
}

/// Пределы, при которых битый размер в SOF не раздувает выход.
fn small_limits() -> Limits {
    Limits {
        max_output_bytes: 4 << 20,
        coefficient_memory: 16 << 20,
        max_scans: 500,
    }
}

#[test]
fn every_prefix_is_ok_with_warnings_or_err() {
    let img = image("mix-64x64", Pixels::Rgb);
    for (kind, jpeg) in [
        ("базовый", baseline(&img)),
        ("прогрессивный", progressive(&img)),
    ] {
        let full = decode(&jpeg, &Limits::default(), None).unwrap();
        assert_eq!(
            full.warning_count, 0,
            "{kind}: целый файл без предупреждений"
        );
        for len in 0..jpeg.len() {
            match decode(&jpeg[..len], &Limits::default(), None) {
                Ok(d) => assert!(
                    d.warning_count > 0,
                    "{kind}, префикс {len}: Ok без предупреждений"
                ),
                Err(e) => assert_ne!(e.kind, ErrorKind::Usage, "{kind}, префикс {len}: {e}"),
            }
        }
    }
}

#[test]
fn byte_replacements_do_not_crash() {
    let img = image("mix-64x64", Pixels::Rgb);
    let files = [baseline(&img), progressive(&img)];
    let limits = small_limits();
    let mut rng = XorShift(0xBADC_0FFE_E0DD_F00D);
    let (mut ok, mut err) = (0, 0);
    for i in 0..10_000 {
        let mut jpeg = files[i % 2].clone();
        let at = (rng.next() % jpeg.len() as u64) as usize;
        jpeg[at] = rng.byte();
        match decode(&jpeg, &limits, None) {
            Ok(_) => ok += 1,
            Err(_) => err += 1,
        }
        let _ = read_header(&jpeg, &limits);
    }
    eprintln!("byte_replacements_do_not_crash: Ok {ok}, Err {err}");
}

/// Поток без энтропийных данных: SOI, DQT, SOFn, DHT (DC и AC), SOS, EOI.
fn bare(sof: u8, width: u16, height: u16, components: u8) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8];
    // DQT: таблица 0, 8 бит, все шаги 1.
    j.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00]);
    j.extend_from_slice(&[1u8; 64]);
    // SOFn: точность 8, размеры, компоненты 1×1 с таблицей 0.
    let len = 8 + 3 * u16::from(components);
    j.extend_from_slice(&[0xFF, sof]);
    j.extend_from_slice(&len.to_be_bytes());
    j.push(8);
    j.extend_from_slice(&height.to_be_bytes());
    j.extend_from_slice(&width.to_be_bytes());
    j.push(components);
    for c in 1..=components {
        j.extend_from_slice(&[c, 0x11, 0x00]);
    }
    // DHT: DC 0 и AC 0, по одному коду длины 1 (символ 0).
    for class in [0x00u8, 0x10] {
        j.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, class, 1]);
        j.extend_from_slice(&[0u8; 15]);
        j.push(0);
    }
    // SOS: все компоненты, таблицы 0/0; у прогрессивного — первый скан DC.
    let len = 6 + 2 * u16::from(components);
    j.extend_from_slice(&[0xFF, 0xDA]);
    j.extend_from_slice(&len.to_be_bytes());
    j.push(components);
    for c in 1..=components {
        j.extend_from_slice(&[c, 0x00]);
    }
    if sof == 0xC2 {
        j.extend_from_slice(&[0, 0, 0]);
    } else {
        j.extend_from_slice(&[0, 63, 0]);
    }
    j.extend_from_slice(&[0xFF, 0xD9]);
    j
}

/// SOF0 65 500×65 500×3: оценка выхода (12,9 ГБ > 1 ГиБ) до
/// `jpeg_start_decompress`. Пик RSS < 64 МБ.
#[test]
#[ignore = "пик RSS: бинарник --release под /usr/bin/time -l"]
fn bomb_sof0_65500_is_limit_before_start() {
    let jpeg = bare(0xC0, 65_500, 65_500, 3);
    let header = read_header(&jpeg, &Limits::default()).unwrap();
    assert_eq!((header.width, header.height), (65_500, 65_500));
    let err = decode(&jpeg, &Limits::default(), None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
}

/// 65 535×65 535 — больше `JPEG_MAX_DIMENSION` 65 500: `JERR_IMAGE_TOO_BIG`
/// в `jpeg_read_header`.
#[test]
fn sof0_65535_is_unsupported() {
    let jpeg = bare(0xC0, 65_535, 65_535, 3);
    let err = decode(&jpeg, &Limits::default(), None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
}

/// SOF2 30 000×30 000×3 при выходе до 8 ГиБ: буфер коэффициентов (5,4 ГБ)
/// больше `max_memory_to_use` 1 ГиБ — `Limit` от libjpeg. Пик RSS < 1 ГБ.
#[test]
#[ignore = "пик RSS: бинарник --release под /usr/bin/time -l"]
fn bomb_sof2_30000_is_limit_from_libjpeg() {
    let jpeg = bare(0xC2, 30_000, 30_000, 3);
    let limits = Limits {
        max_output_bytes: 8 << 30,
        ..Limits::default()
    };
    let err = decode(&jpeg, &limits, None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert!(err.message.contains("Memory limit"), "{err}");
}

/// Прогрессивный 333×217 с 600 повторами последнего скана (З6): по
/// умолчанию — `Limit` сканов; при `max_scans = 1000` — `Ok` с предупреждениями.
#[test]
fn repeated_scans_hit_scan_limit() {
    let img = image("mix-333x217", Pixels::Rgb);
    let jpeg = progressive(&img);
    let mut parts = chunks(&jpeg);
    let eoi = parts.pop().unwrap();
    assert_eq!(eoi.0, 0xD9);
    let last = parts.iter().rposition(|(m, _)| *m == 0xDA).unwrap();
    let scan = parts[last].clone();
    for _ in 0..600 {
        parts.push(scan.clone());
    }
    parts.push(eoi);
    let bomb: Vec<u8> = parts.iter().flat_map(|(_, b)| b.iter().copied()).collect();

    let err = decode(&bomb, &Limits::default(), None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert!(err.message.contains("exceeds maximum scans"), "{err}");
    let limits = Limits {
        max_scans: 1000,
        ..Limits::default()
    };
    let decoded = decode(&bomb, &limits, None).unwrap();
    assert!(decoded.warning_count > 0);
}

/// Точность 12 в SOF (libjpeg читает её без проверки) — `Unsupported`.
#[test]
fn precision_12_is_unsupported() {
    let img = image("mix-64x64", Pixels::Gray);
    let mut jpeg = baseline(&img);
    let parts = chunks(&jpeg);
    let mut offset = 0;
    for (marker, bytes) in &parts {
        if *marker == 0xC0 {
            jpeg[offset + 4] = 12;
            break;
        }
        offset += bytes.len();
    }
    assert_eq!(
        read_header(&jpeg, &Limits::default()).unwrap().precision,
        12
    );
    let err = decode(&jpeg, &Limits::default(), None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
}

#[test]
fn bad_calls_are_usage() {
    let img = image("mix-17x9", Pixels::Rgb);
    let usage = |r: Result<Vec<u8>, crate::Error>| {
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Usage, "{e}");
    };
    let short = Image {
        data: &img.data[1..],
        ..img.image()
    };
    usage(encode(&short, &EncodeOptions::default()));
    for quality in [0, 101] {
        usage(encode(
            &img.image(),
            &EncodeOptions {
                quality,
                ..EncodeOptions::default()
            },
        ));
    }
    usage(encode(
        &Image {
            width: 0,
            height: 0,
            data: &[],
            ..img.image()
        },
        &EncodeOptions::default(),
    ));
    usage(encode(
        &Image {
            width: 0,
            ..img.image()
        },
        &EncodeOptions::default(),
    ));
    let gray = image("mix-17x9", Pixels::Gray);
    usage(encode(
        &gray.image(),
        &EncodeOptions {
            ycc: Some(true),
            ..EncodeOptions::default()
        },
    ));

    let jpeg = baseline(&img);
    let zero = Limits {
        coefficient_memory: 0,
        ..Limits::default()
    };
    assert_eq!(
        decode(&jpeg, &zero, None).unwrap_err().kind,
        ErrorKind::Usage
    );
    assert_eq!(
        read_header(&jpeg, &zero).unwrap_err().kind,
        ErrorKind::Usage
    );
    // Цвет, не согласный с числом компонент, и Unknown.
    for color in [
        JpegColor::Gray,
        JpegColor::Cmyk,
        JpegColor::Ycck,
        JpegColor::Unknown,
    ] {
        let e = decode(&jpeg, &Limits::default(), Some(color)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Usage, "{color:?}: {e}");
    }
    let huge = Limits {
        coefficient_memory: u64::MAX,
        ..Limits::default()
    };
    assert_eq!(
        decode(&jpeg, &huge, None).unwrap_err().kind,
        ErrorKind::Usage
    );
}

/// Ревью диффа, пп. 1 и 5. Буфер `jpeg_mem_dest` растёт удвоением от 4 096
/// байт; предел выхода ровно по нужному буферу даёт тот же JPEG, на байт
/// меньше — `Limit` при очередном росте. Отказ идёт после ростов, которые уже
/// освободили прежние буферы: прослойка освобождает буфер один раз (раньше —
/// двойное освобождение и падение процесса).
#[test]
fn output_cap_is_limit_after_growth() {
    let img = image("noise-333x217", Pixels::Rgb);
    let base = ffi::EncodeArgs {
        quality: 100,
        subsampling: 0,
        ..args(&img)
    };
    let full = ffi::encode(&img.data, &base)
        .map_err(|r| r.message())
        .unwrap();
    let mut needed = 4096usize;
    while needed <= full.len() {
        needed *= 2;
    }
    assert!(
        needed >= 4 * 4096,
        "нужен второй рост буфера: {}",
        full.len()
    );
    let capped = ffi::encode(
        &img.data,
        &ffi::EncodeArgs {
            out_cap: needed,
            ..base
        },
    );
    assert_eq!(capped.map_err(|r| r.message()).unwrap(), full);
    for cap in [needed - 1, 8192] {
        let report = ffi::encode(
            &img.data,
            &ffi::EncodeArgs {
                out_cap: cap,
                ..base
            },
        )
        .unwrap_err();
        assert_eq!(
            report.kind(),
            ffi::KIND_LIMIT,
            "{cap}: {}",
            report.message()
        );
    }
}

/// Ревью диффа, п. 3: libjpeg-turbo не переводит цвет в lossless, кроме
/// RGB → RGB (`jdcolor.c:716`). Lossless с цветом YCbCr от вызывающего —
/// `Unsupported`, а не `Malformed`; тот же файл как RGB разжимается.
#[test]
fn lossless_with_ycbcr_is_unsupported() {
    let img = image("mix-64x64", Pixels::Rgb);
    let jpeg = ffi::encode(
        &img.data,
        &ffi::EncodeArgs {
            lossless: true,
            ycc: 0,
            ..args(&img)
        },
    )
    .map_err(|r| r.message())
    .unwrap();
    let limits = Limits::default();
    assert!(read_header(&jpeg, &limits).unwrap().lossless);
    let rgb = decode(&jpeg, &limits, Some(JpegColor::Rgb)).unwrap();
    assert_eq!(rgb.data, img.data, "lossless без перевода цвета");
    let err = decode(&jpeg, &limits, Some(JpegColor::YCbCr)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
}

/// Код предупреждения (бриф S1-17, Р10; замер М3): обрыв данных и отсутствие одного
/// EOI дают `JWRN_JPEG_EOF`, целый файл — ни одного кода; коды и счёт согласованы.
#[test]
fn truncation_is_told_by_warning_code() {
    let img = image("mix-64x64", Pixels::Rgb);
    let jpeg = baseline(&img);
    let eof = crate::warning_code_eof();
    let full = decode(&jpeg, &Limits::default(), None).unwrap();
    assert!(full.warning_codes.is_empty());
    assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9]);
    let no_eoi = decode(&jpeg[..jpeg.len() - 2], &Limits::default(), None).unwrap();
    assert_eq!(no_eoi.warning_codes, vec![eof]);
    let cut = decode(&jpeg[..jpeg.len() / 2], &Limits::default(), None).unwrap();
    assert!(cut.warning_codes.contains(&eof), "{:?}", cut.warnings);
    assert!(cut.warning_count >= cut.warning_codes.len() as u64);
}
