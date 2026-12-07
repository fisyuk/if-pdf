//! Кодеки против строк gs 10.08.0 (фикстуры `tests/fixtures`, порождают скрипты
//! `docs/tasks/S1-17/method/`): CCITT (`ccitt.tsv`, М6, §9 K12–K21), JBIG2 generic
//! region (`jbig2.tsv`, М5) и K22–K26 (`jbig2k.tsv`), а также данные без кодека (М1, М2,
//! М9).
mod common;

use common::*;
use ifpdf_image::{Codec, Error, Limits};
use sha2::{Digest, Sha256};

/// Строки маски «краска — 1» по строкам изображения (отсчёт 0 красит, `/Decode [1 0]`
/// — наоборот); недостающие строки не закрашены.
fn painted(rows: &[Vec<u8>], width: usize, height: usize, inverted: bool) -> Vec<String> {
    (0..height)
        .map(|y| {
            let bytes = width.div_ceil(8);
            let mut out = vec![0u8; bytes];
            if let Some(row) = rows.get(y) {
                for x in 0..width {
                    let bit = row.get(x / 8).copied().unwrap_or(0) >> (7 - x % 8) & 1;
                    if (bit == 0) != inverted {
                        out[x / 8] |= 0x80 >> (x % 8);
                    }
                }
            }
            out.iter().map(|b| format!("{b:02x}")).collect()
        })
        .collect()
}

#[test]
fn ccitt_matches_ghostscript_rows() {
    let mut failed = Vec::new();
    for fields in tsv("ccitt.tsv") {
        let [name, parms, extra, w, h, rows] = &fields[..] else {
            panic!("строка ccitt.tsv: {fields:?}");
        };
        let (w, h): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
        let data = std::fs::read(fixtures().join(format!("{name}.ccitt"))).unwrap();
        let dict = format!(
            "/Width {w} /Height {h} /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <<{parms}>> {extra}"
        );
        let got = match xobject(dict.as_bytes(), &data) {
            Ok(got) => got,
            // gs выравнивает вход после строки и при EOL; hayro-ccitt — нет: R7+ (М6).
            Err(Error::NotReady(text)) if name == "M6.align_k_pos" => {
                assert!(text.contains("EncodedByteAlign"), "{text}");
                continue;
            }
            Err(error) => panic!("{name}: {error}"),
        };
        assert_eq!(got.layout.codec, Codec::Ccitt);
        if name == "M6.damaged3" {
            // Починка испорченной строки при /DamagedRowsBeforeError — R7+ (М6).
            assert!(!got.notes.not_ready.is_empty(), "{name}: {:?}", got.notes);
            continue;
        }
        let ours = painted(&got.rows, w, h, extra.contains("/Decode[1 0]"));
        let expected: Vec<String> = rows.split(' ').map(str::to_string).collect();
        if ours != expected {
            failed.push(format!(
                "{name}: {ours:?} ≠ gs {expected:?} ({:?})",
                got.notes
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Виды CCITT по М6 и §7: ошибка кода — Г, строки до неё; лишняя ширина — класс 2.
#[test]
fn ccitt_kinds() {
    let read = |name: &str| std::fs::read(fixtures().join(format!("{name}.ccitt"))).unwrap();
    let mask = |parms: &str, w: u32| {
        format!(
            "/Width {w} /Height 8 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <<{parms}>>"
        )
    };
    let got = xobject(mask("/K -1/Columns 32", 32).as_bytes(), &read("K20")).unwrap();
    assert!(
        got.notes.repairs.iter().any(|r| r.contains("K20")),
        "{:?}",
        got.notes
    );
    let got = xobject(
        mask("/K -1/Columns 32", 24).as_bytes(),
        &read("M6.columns_gt_width"),
    )
    .unwrap();
    assert!(got.notes.repairs.is_empty(), "{:?}", got.notes);
    assert!(!got.notes.warnings.is_empty(), "{:?}", got.notes);
    let got = xobject(
        mask("/K -1/Columns 32", 40).as_bytes(),
        &read("M6.columns_lt_width"),
    )
    .unwrap();
    assert!(
        got.notes.repairs.iter().any(|r| r.contains("E1")),
        "{:?}",
        got.notes
    );
}

/// Хеш строк «краска — 1» как в `jbig2.tsv`.
fn digest(rows: &[Vec<u8>], w: usize, h: usize) -> String {
    let mut hasher = Sha256::new();
    for line in painted(rows, w, h, false) {
        let bytes: Vec<u8> = (0..line.len() / 2)
            .map(|i| u8::from_str_radix(&line[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        hasher.update(&bytes);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn jbig2_generic_matches_ghostscript() {
    let mut failed = Vec::new();
    let table = tsv("jbig2.tsv");
    let generic: Vec<_> = table
        .iter()
        .filter(|f| f[0].starts_with("generic_"))
        .collect();
    assert_eq!(generic.len(), 23, "потоков generic region в jbig2.tsv");
    for fields in generic {
        let [name, w, h, expected] = &fields[..] else {
            panic!("строка jbig2.tsv: {fields:?}");
        };
        let (w, h): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
        let data = std::fs::read(fixtures().join(format!("{name}.jb2"))).unwrap();
        let dict = format!("/Width {w} /Height {h} /ImageMask true /Filter /JBIG2Decode");
        let got = match xobject(dict.as_bytes(), &data) {
            Ok(got) => got,
            // Расширенный шаблон: hayro-jbig2 ≠ gs на всех трёх потоках — R7+.
            Err(Error::NotReady(text)) if name.starts_with("generic_template0_ext") => {
                assert!(text.contains("EXTTEMPLATE"), "{text}");
                continue;
            }
            Err(error) => panic!("{name}: {error}"),
        };
        let ours = digest(&got.rows, w, h);
        if &ours != expected {
            failed.push(format!("{name}: {:?}", got.notes));
        }
    }
    assert!(failed.is_empty(), "разошлись с gs:\n{}", failed.join("\n"));
}

#[test]
fn jbig2_page_rules_match_ghostscript() {
    let mut failed = Vec::new();
    for fields in tsv("jbig2k.tsv") {
        let [name, rows, _background] = &fields[..] else {
            panic!("строка jbig2k.tsv: {fields:?}");
        };
        let data = std::fs::read(fixtures().join(format!("{name}.jb2"))).unwrap();
        let globals = std::fs::read(fixtures().join(format!("{name}.globals"))).ok();
        let mut dict =
            b"/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode"
                .to_vec();
        let mut objects = Vec::new();
        if let Some(globals) = &globals {
            dict.extend_from_slice(b" /DecodeParms <</JBIG2Globals 6 0 R>>");
            objects.push((6, stream(b"", globals)));
        }
        let got = xobject_with(&dict, &data, &objects, &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let ours = painted(&got.rows, 32, 8, false);
        let expected: Vec<String> = rows.split(' ').map(str::to_string).collect();
        if ours != expected {
            failed.push(format!(
                "{name}: {ours:?} ≠ gs {expected:?} ({:?})",
                got.notes
            ));
        }
        // Обрыв и мусор — класс 2 (М5), не Г.
        assert!(got.notes.repairs.is_empty(), "{name}: {:?}", got.notes);
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Сегменты встроенного JBIG2 с короткими полями (T.88 §7.2: номер до 256, без ссылок,
/// страница одним байтом): (вид, ширина, высота) из первых 8 байт данных.
fn jbig2_sides(data: &[u8]) -> Vec<(u8, u64, u64)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 11 <= data.len() {
        assert_eq!(data[pos + 5], 0, "сегмент со ссылками");
        let len = u32::from_be_bytes(data[pos + 7..pos + 11].try_into().unwrap()) as usize;
        let body = &data[pos + 11..];
        let side = |at: usize| u64::from(u32::from_be_bytes(body[at..at + 4].try_into().unwrap()));
        out.push((data[pos + 4] & 0x3f, side(0), side(4)));
        pos += 11 + len;
    }
    out
}

/// Р13, ревью диффа части 1, п. 3–4: `codec_memory` JBIG2 — три растра страницы,
/// наибольший немедленный регион, 192 байт на сегмент и `/JBIG2Globals`; растр —
/// 4·⌈w/32⌉·h по заголовкам (строка — слова u32 `hayro-jbig2`; повторное ревью правок
/// части 1, находки 2, 3).
#[test]
fn jbig2_codec_memory_counts_page_regions_and_globals() {
    let bytes = |w: u64, h: u64| 4 * w.div_ceil(32) * h;
    for name in ["generic_template0_tpgdon", "generic_template0", "K26"] {
        let data = std::fs::read(fixtures().join(format!("{name}.jb2"))).unwrap();
        let globals = std::fs::read(fixtures().join(format!("{name}.globals"))).ok();
        let sides = jbig2_sides(&data);
        let (_, pw, ph) = *sides.iter().find(|s| s.0 == 48).unwrap();
        let region = sides
            .iter()
            .filter(|s| s.0 == 38 || s.0 == 39)
            .map(|&(_, w, h)| bytes(w, h))
            .max()
            .unwrap();
        // Сегменты — без ссылок (`jbig2_sides`); у `K26.globals` сегментов нет: поле
        // числа ссылок первого — 6, недопустимо (T.88 §7.2.4).
        let need = 3 * bytes(pw, ph)
            + region
            + 192 * sides.len() as u64
            + globals.as_ref().map_or(0, |g| g.len() as u64);
        let mut dict = format!("/Width {pw} /Height {ph} /ImageMask true /Filter /JBIG2Decode");
        let mut objects = Vec::new();
        if let Some(globals) = &globals {
            dict.push_str(" /DecodeParms <</JBIG2Globals 6 0 R>>");
            objects.push((6, stream(b"", globals)));
        }
        let at = |codec_memory| {
            xobject_with(
                dict.as_bytes(),
                &data,
                &objects,
                &Limits {
                    image_bytes: 1 << 30,
                    codec_memory,
                },
            )
        };
        assert!(at(need).is_ok(), "{name}: {:?}", at(need).err());
        match at(need - 1).err() {
            Some(Error::Limit {
                what: "codec_memory",
                need: got,
                ..
            }) => assert_eq!(got, need, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

/// Сумма площадей generic region не больше 4 площадей страницы (повторное ревью правок
/// части 1, находка 1; k = 4 — решение координатора): ровно 4 — просмотр проходит, на
/// пиксель больше — R7+ до разжатия. Регионы — заголовки без данных (`scan` их не
/// разжимает).
#[test]
fn jbig2_regions_over_four_pages_are_r7_plus() {
    let segment = |number: u32, kind: u8, body: &[u8]| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&[kind, 0, 1]);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
        out
    };
    // Сведения о регионе (T.88 §7.4.1): w, h, x, y, флаги; затем флаги generic region.
    let sides = |w: u32, h: u32, tail: usize| {
        let mut body = w.to_be_bytes().to_vec();
        body.extend_from_slice(&h.to_be_bytes());
        body.resize(8 + tail, 0);
        body
    };
    let page = segment(0, 48, &sides(8, 8, 11));
    let mut data = page.clone();
    for (number, kind) in (1..).zip([38, 39, 36, 38]) {
        data.extend_from_slice(&segment(number, kind, &sides(8, 8, 10)));
    }
    let scan = ifpdf_image::scan(&data).unwrap();
    assert_eq!(scan.regions_area, 4 * 64);
    data.extend_from_slice(&segment(5, 38, &sides(1, 1, 10)));
    match ifpdf_image::scan(&data) {
        Err(Error::NotReady(text)) => assert!(text.contains("sum of region areas"), "{text}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn jbig2_segments_beyond_generic_are_r7_plus() {
    // Словарь символов (вид 0) перед страницей.
    let mut data = vec![0, 0, 0, 0, 0x00, 0x00, 1, 0, 0, 0, 2, 0, 0];
    data.extend_from_slice(&std::fs::read(fixtures().join("K22.jb2")).unwrap());
    let error = xobject(
        b"/Width 32 /Height 8 /ImageMask true /Filter /JBIG2Decode",
        &data,
    )
    .err()
    .unwrap();
    assert!(
        matches!(&error, Error::NotReady(t) if t.contains("segment of kind 0")),
        "{error}"
    );
}

/// Данные без кодека: мало — Г, строки до конца (E1); больше — класс 2 (E2).
#[test]
fn short_and_long_data() {
    let dict = b"/Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let data: Vec<u8> = (0..16u8).map(|i| 16 * i).collect();
    let got = xobject(dict, &data[..10]).unwrap();
    assert_eq!(got.rows, vec![data[..4].to_vec(), data[4..8].to_vec()]);
    assert!(got.notes.repairs.iter().any(|r| r.contains("E1")));
    let mut long = data.clone();
    long.extend_from_slice(&[0; 30]);
    let got = xobject(dict, &long).unwrap();
    assert_eq!(got.rows.len(), 4);
    assert!(got.notes.repairs.is_empty() && !got.notes.warnings.is_empty());
    // Встроенное идёт тем же путём (E14).
    let got = inline(b"/W 4 /H 4 /CS /G /BPC 8", &data).unwrap();
    assert_eq!(got.rows.concat(), data);
}

/// Flate (М1): обрезан — Г и целые строки; хвост — класс 2; неверная adler32 — Г.
#[test]
fn flate_defects() {
    let dict =
        b"/Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode";
    let data: Vec<u8> = (0..16u8).map(|i| 16 * i).collect();
    let z = zlib(&data);
    let got = xobject(dict, &z[..z.len() - 8]).unwrap();
    assert_eq!(got.rows.len(), 3);
    assert!(!got.notes.repairs.is_empty());
    let mut tail = z.clone();
    tail.extend_from_slice(b"garbage!");
    let got = xobject(dict, &tail).unwrap();
    assert_eq!(got.rows.concat(), data);
    assert!(got.notes.repairs.is_empty() && !got.notes.warnings.is_empty());
    let mut bad = z.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    let got = xobject(dict, &bad).unwrap();
    assert_eq!(got.rows.concat(), data);
    assert!(!got.notes.repairs.is_empty());
    // Неполная adler32 — класс 2 при любом числе недостающих байт (М1, ответ
    // координатора на вопрос 1 `measurements.md`).
    for missing in 1..=4 {
        let got = xobject(dict, &z[..z.len() - missing]).unwrap();
        assert_eq!(got.rows.concat(), data, "без {missing} байт adler32");
        assert!(
            got.notes.repairs.is_empty() && !got.notes.warnings.is_empty(),
            "без {missing} байт adler32: {:?}",
            got.notes
        );
    }
}

/// Предиктор (М9): тег ≥ 5 — Г и строки до тега (K28); неверные параметры — Г без
/// строк; предиктор не у последнего звена — R7+ при открытии.
#[test]
fn predictor_kinds() {
    let dict = |parms: &str| {
        format!(
            "/Width 5 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms <<{parms}>>"
        )
    };
    let raw: Vec<u8> = (0..4u32)
        .flat_map(|y| (0..5u32).map(move |x| ((40 * x + 25 * y) % 256) as u8))
        .collect();
    let mut png = Vec::new();
    for (y, tag) in [0u8, 0, 5, 0].iter().enumerate() {
        png.push(*tag);
        png.extend_from_slice(&raw[5 * y..5 * y + 5]);
    }
    let got = xobject(dict("/Predictor 15 /Columns 5").as_bytes(), &zlib(&png)).unwrap();
    assert_eq!(got.rows.concat(), raw[..10]);
    assert!(!got.notes.repairs.is_empty());
    let error = xobject(dict("/Predictor 7 /Columns 5").as_bytes(), &zlib(&raw))
        .err()
        .unwrap();
    assert!(matches!(error, Error::Repair(_)), "{error}");
    let chained = b"/Width 5 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/FlateDecode /FlateDecode] /DecodeParms [<</Predictor 12 /Columns 5>> null]";
    let error = xobject(chained, &zlib(&zlib(&png))).err().unwrap();
    assert!(
        matches!(&error, Error::NotReady(t) if t.contains("predictor is not on the last filter")),
        "{error}"
    );
}

/// Предел `image_bytes` до распаковки по W·H у сжатых данных; без фильтров данные —
/// сам поток (A5).
#[test]
fn image_bytes_before_decode() {
    let limits = Limits {
        image_bytes: 1 << 20,
        codec_memory: 1 << 20,
    };
    let error = xobject_with(
        b"/Width 2048 /Height 1024 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&[0; 16]),
        &[],
        &limits,
    )
    .err()
    .unwrap();
    assert!(
        matches!(
            error,
            Error::Limit {
                what: "image_bytes",
                ..
            }
        ),
        "{error}"
    );
    let got = xobject_with(
        b"/Width 2147483648 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[0; 10],
        &[],
        &limits,
    )
    .unwrap();
    assert!(got.rows.is_empty() && !got.notes.repairs.is_empty());
}

/// Предупреждение OpenJPEG (TPsot==TNsot у фикстуры `ifpdf-jpx`) — класс 2, а не Г: gs
/// на таких потоках молчит (ревью диффа части 1, п. 2). Строки — отсчёты OpenJPEG.
#[test]
fn jpx_openjpeg_warning_is_class_2() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-jpx/tests/fixtures/gray8_tp_tnsot.jp2");
    let data = std::fs::read(path).unwrap();
    let decoded = ifpdf_jpx::decode(&data, &Default::default(), &Default::default()).unwrap();
    assert!(
        decoded.warning_count > 0,
        "фикстура без предупреждения OpenJPEG"
    );
    let plane: Vec<u8> = decoded.planes[0].iter().map(|&v| v as u8).collect();
    for dict in [
        &b"/Width 40 /Height 30 /Filter /JPXDecode"[..],
        b"/Width 40 /Height 30 /ColorSpace /DeviceGray /Filter /JPXDecode",
    ] {
        let got = xobject(dict, &data).unwrap();
        assert!(got.notes.repairs.is_empty(), "{:?}", got.notes);
        assert!(
            got.notes.warnings.iter().any(|w| w.contains("OpenJPEG")),
            "{:?}",
            got.notes
        );
        assert_eq!(got.rows.concat(), plane);
    }
}

/// Р10, §6.1: цвет DCT решают маркеры — transform Adobe, без него 1 у трёх компонент и
/// 0 у прочих; transform 2 у трёх компонент — YCbCr (М3).
#[test]
fn dct_color_by_markers() {
    use ifpdf_image::dct_color;
    use ifpdf_jpeg::JpegColor::*;
    assert_eq!(dct_color(1, None, None), Some(Gray));
    assert_eq!(dct_color(3, None, None), Some(YCbCr));
    assert_eq!(dct_color(3, Some(0), None), Some(Rgb));
    assert_eq!(dct_color(3, Some(2), None), Some(YCbCr));
    assert_eq!(dct_color(4, None, None), Some(Cmyk));
    assert_eq!(dct_color(4, Some(2), None), Some(Ycck));
    assert_eq!(dct_color(2, None, None), None);
    // `/ColorTransform` словаря — без маркера Adobe (ISO 32000-1, табл. 13); маркер главнее.
    assert_eq!(dct_color(3, None, Some(0)), Some(Rgb));
    assert_eq!(dct_color(4, None, Some(1)), Some(Ycck));
    assert_eq!(dct_color(3, Some(1), Some(0)), Some(YCbCr));
    assert_eq!(dct_color(4, Some(0), Some(1)), Some(Cmyk));
}

/// Сегменты JPEG до SOS: (маркер, тело).
fn segments(jpeg: &[u8]) -> Vec<(u8, usize, usize)> {
    let mut out = Vec::new();
    let mut at = 2;
    while at + 4 <= jpeg.len() && jpeg[at] == 0xFF {
        let marker = jpeg[at + 1];
        let len = u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]) as usize;
        out.push((marker, at, at + 2 + len));
        if marker == 0xDA {
            break;
        }
        at += 2 + len;
    }
    out
}

/// Трёхкомпонентный JPEG без JFIF и Adobe с номерами компонент R, G, B: libjpeg
/// угадывает RGB, gs — YCbCr (§6.1). Строки ifpdf-image = разжатию с YCbCr, не догадке
/// (откат правила «по маркерам» эту разницу теряет).
#[test]
fn dct_rgb_ids_without_markers_are_ycbcr() {
    let pixels: Vec<u8> = (0..16 * 8 * 3).map(|i| (i * 37 % 251) as u8).collect();
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let mut bare = jpeg[..2].to_vec();
    let mut tail_from = 0;
    for (marker, from, to) in segments(&jpeg) {
        tail_from = to;
        if marker == 0xE0 || marker == 0xEE {
            continue;
        }
        let mut segment = jpeg[from..to].to_vec();
        if marker == 0xC0 {
            // SOF0: длина 2, точность 1, высота 2, ширина 2, число 1, затем по 3 байта.
            for (i, id) in b"RGB".iter().enumerate() {
                segment[4 + 6 + 3 * i] = *id;
            }
        }
        if marker == 0xDA {
            // SOS: число компонент, затем пары (номер, таблицы).
            for i in 0..usize::from(segment[4]) {
                segment[5 + 2 * i] = b"RGB"[i];
            }
        }
        bare.extend_from_slice(&segment);
    }
    bare.extend_from_slice(&jpeg[tail_from..]);
    let header = ifpdf_jpeg::read_header(&bare, &ifpdf_jpeg::Limits::default()).unwrap();
    assert!(!header.jfif && header.adobe_transform.is_none());
    let limits = ifpdf_jpeg::Limits::default();
    let ycc = ifpdf_jpeg::decode(&bare, &limits, Some(ifpdf_jpeg::JpegColor::YCbCr)).unwrap();
    let guess = ifpdf_jpeg::decode(&bare, &limits, None).unwrap();
    assert_ne!(ycc.data, guess.data, "libjpeg угадывает RGB по номерам");
    let got = xobject(
        b"/Width 16 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
        &bare,
    )
    .unwrap();
    assert_eq!(got.rows.concat(), ycc.data);
    assert!(
        got.notes.repairs.is_empty() && got.notes.not_ready.is_empty(),
        "{:?}",
        got.notes
    );
}

/// Обрыв DCT — R7+ по коду `JWRN_JPEG_EOF` (Р10, М3); строки — выход libjpeg.
#[test]
fn dct_truncation_is_r7_plus() {
    let pixels = vec![128u8; 16 * 16];
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 16,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let dict =
        b"/Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    let got = xobject(dict, &jpeg).unwrap();
    assert_eq!(got.rows.len(), 16);
    assert!(got.notes.not_ready.is_empty() && got.notes.warnings.is_empty());
    let got = xobject(dict, &jpeg[..jpeg.len() - 2]).unwrap();
    assert_eq!(got.rows.len(), 16);
    assert!(
        got.notes
            .not_ready
            .iter()
            .any(|t| t.contains("JWRN_JPEG_EOF")),
        "{:?}",
        got.notes
    );
}

/// JPEG 8×8 с постоянными отсчётами `pixel` (CMYK) при качестве 100 (таблица
/// квантования из единиц: постоянный блок декодируется точно, как в §9 K1–K7); `ycc` —
/// YCCK (Adobe transform 2), иначе CMYK (Adobe transform 0).
fn cmyk_jpeg(pixel: [u8; 4], ycc: bool) -> Vec<u8> {
    let data: Vec<u8> = pixel.iter().copied().cycle().take(8 * 8 * 4).collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 8,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Cmyk,
            data: &data,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 100,
            ycc: Some(ycc),
            ..ifpdf_jpeg::EncodeOptions::default()
        },
    )
    .unwrap()
}

/// Тот же JPEG без сегмента `marker`.
fn without(jpeg: &[u8], marker: u8) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    let mut tail_from = 2;
    for (m, from, to) in segments(jpeg) {
        if m != marker {
            out.extend_from_slice(&jpeg[from..to]);
        }
        tail_from = to;
    }
    out.extend_from_slice(&jpeg[tail_from..]);
    out
}

/// §9 K2–K6 (замер gs, `research/24` §6.1): CMYK с Adobe 0 и без APP14 — пластина =
/// отсчёт; YCCK (Adobe 2) — C, M, Y = 255 − RGB после YCbCr, K как есть (Y = Cb = Cr =
/// 128 → C = M = Y = 7F); `/ColorTransform` не читается. Строки ifpdf-image — это
/// пиксели CMYK пластин (у `DeviceCMYK` значение — отсчёт, §3.6).
#[test]
fn dct_cmyk_and_ycck_k2_to_k6() {
    let dict = |parms: &str| {
        format!(
            "/Width 8 /Height 8 /ColorSpace /DeviceCMYK /BitsPerComponent 8 /Filter /DCTDecode{parms}"
        )
    };
    let pixels = |got: &Got| -> Vec<[u8; 4]> {
        got.rows
            .concat()
            .chunks(4)
            .map(|p| p.try_into().unwrap())
            .collect()
    };
    // K2: Adobe 0 — без инверсии; K3: без APP14 — так же; K6: /ColorTransform 1 не
    // читается.
    let cmyk = cmyk_jpeg([10, 60, 120, 200], false);
    assert_eq!(
        ifpdf_jpeg::read_header(&cmyk, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .adobe_transform,
        Some(0)
    );
    let bare = without(&cmyk, 0xEE);
    assert_eq!(
        ifpdf_jpeg::read_header(&bare, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .adobe_transform,
        None
    );
    for (case, jpeg, parms) in [
        ("K2", &cmyk, ""),
        ("K3", &bare, ""),
        ("K6", &cmyk, " /DecodeParms <</ColorTransform 1>>"),
    ] {
        let got = xobject(dict(parms).as_bytes(), jpeg).unwrap();
        assert_eq!(pixels(&got), vec![[0x0A, 0x3C, 0x78, 0xC8]; 64], "{case}");
        assert!(got.notes.warnings.is_empty(), "{case}: {:?}", got.notes);
    }
    // K4: YCCK; K5: /ColorTransform 0 не читается.
    let ycck = cmyk_jpeg([127, 127, 127, 30], true);
    assert_eq!(
        ifpdf_jpeg::read_header(&ycck, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .adobe_transform,
        Some(2)
    );
    let raw = ifpdf_jpeg::decode(
        &ycck,
        &ifpdf_jpeg::Limits::default(),
        Some(ifpdf_jpeg::JpegColor::Cmyk),
    )
    .unwrap();
    assert_eq!(
        &raw.data[..4],
        [128, 128, 128, 30],
        "отсчёты файла Y Cb Cr K"
    );
    for (case, parms) in [("K4", ""), ("K5", " /DecodeParms <</ColorTransform 0>>")] {
        let got = xobject(dict(parms).as_bytes(), &ycck).unwrap();
        assert_eq!(pixels(&got), vec![[0x7F, 0x7F, 0x7F, 0x1E]; 64], "{case}");
    }
}

/// М3: Adobe transform 2 у трёх компонент — YCbCr с предупреждением libjpeg; gs молчит,
/// пиксели = `djpeg` — класс 2 (`notes.warn`), не Г и не R7+.
#[test]
fn dct_unknown_adobe_transform_is_class_2() {
    let pixels: Vec<u8> = (0..16 * 8 * 3).map(|i| (i * 53 % 241) as u8).collect();
    let mut jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions {
            ycc: Some(false),
            ..ifpdf_jpeg::EncodeOptions::default()
        },
    )
    .unwrap();
    let (_, from, _) = segments(&jpeg)
        .into_iter()
        .find(|(m, _, _)| *m == 0xEE)
        .unwrap();
    // APP14: FF EE, длина, «Adobe», версия, два слова флагов, transform.
    assert_eq!(&jpeg[from + 4..from + 9], b"Adobe");
    assert_eq!(jpeg[from + 15], 0);
    jpeg[from + 15] = 2;
    let limits = ifpdf_jpeg::Limits::default();
    let ycc = ifpdf_jpeg::decode(&jpeg, &limits, Some(ifpdf_jpeg::JpegColor::YCbCr)).unwrap();
    assert!(!ycc.warning_codes.is_empty());
    let got = xobject(
        b"/Width 16 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
        &jpeg,
    )
    .unwrap();
    assert_eq!(got.rows.concat(), ycc.data);
    assert!(
        got.notes.warnings.iter().any(|w| w.contains("libjpeg")),
        "{:?}",
        got.notes
    );
    assert!(
        got.notes.repairs.is_empty() && got.notes.not_ready.is_empty(),
        "{:?}",
        got.notes
    );
}

/// М3: точность 12 бит — gs «recoverable image error», не рисует (Г); фасад её не
/// разжимает, а заголовок читает.
#[test]
fn dct_precision_12_is_repair() {
    let pixels = vec![77u8; 8 * 8];
    let mut jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 8,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let (_, from, _) = segments(&jpeg)
        .into_iter()
        .find(|(m, _, _)| *m == 0xC0)
        .unwrap();
    jpeg[from + 4] = 12;
    let dict = b"/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    match xobject(dict, &jpeg) {
        Err(Error::Repair(text)) => assert!(text.contains("12"), "{text}"),
        other => panic!("{:?}", other.map(|g| g.notes)),
    }
}

/// Р13: предел сканов (500) — `Limit` с `what` = `max_scans`, а не память кодека, по
/// счёту маркеров SOS до разжатия (ревью диффа шагов 4–5, п. 2): `need` — число сканов.
/// Фикстура — `cjpeg -progressive` с 600 повторами последнего скана
/// (`method/dct_fixtures.py`): 6 сканов простой прогрессии одной компоненты
/// (libjpeg-turbo `jcparam.c`, `jpeg_simple_progression`: 2 DC + 4 AC) и 600 повторов;
/// `djpeg -verbose -verbose` печатает 606 «Start Of Scan».
#[test]
fn dct_scans_over_facade_limit_are_max_scans() {
    let jpeg = std::fs::read(fixtures().join("dct_scans600.jpg")).unwrap();
    assert!(
        ifpdf_jpeg::read_header(&jpeg, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .progressive
    );
    let dict =
        b"/Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    match xobject(dict, &jpeg) {
        Err(Error::Limit { what, need, limit }) => {
            assert_eq!((what, need, limit), ("max_scans", 6 + 600, 500));
        }
        other => panic!("{:?}", other.map(|g| g.notes)),
    }
}

/// `image_work`, списанный `rows` у страницы с содержимым `content`, и байты отданных
/// строк.
fn work_spent(content: &[u8], resources: &[u8], objects: &[(u32, Vec<u8>)]) -> (usize, usize) {
    let doc = open(&pdf(content, resources, objects));
    let image = images(&doc).remove(0);
    let start = 1usize << 40;
    let mut work = ifpdf_model::filter::Work::new(start);
    let mut opened = ifpdf_image::open(
        &doc,
        &image,
        image.inline_data(),
        &Limits::default(),
        &mut work,
    )
    .unwrap();
    let mut rows = 0;
    opened
        .rows(&mut work, |_, row| {
            rows += row.len();
            ifpdf_content::Flow::Continue
        })
        .unwrap();
    (start - work.left(), rows)
}

/// Р13, ревью диффа части 1, п. 4: `image_work` списывает вход кодека (выход звеньев
/// до него, в том числе прочитанный при открытии), `/JBIG2Globals` и данные без фильтра
/// (сколько их возьмёт изображение) — сверх выхода кодека, равного строкам; у CCITT и
/// JBIG2 вместо выхода — пиксели (ревью диффа части 3, п. 3): W·H строк CCITT, у JBIG2
/// — страница и регионы просмотра сегментов за два разбора.
#[test]
fn image_work_counts_codec_input_globals_and_raw_data() {
    let xobject_page = |dict: &[u8], data: &[u8], extra: &[(u32, Vec<u8>)]| {
        let mut objects = vec![(
            11,
            stream(
                &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
                data,
            ),
        )];
        objects.extend_from_slice(extra);
        work_spent(
            b"q 10 0 0 10 0 0 cm /Im1 Do Q",
            b"<</XObject <</Im1 11 0 R>>>>",
            &objects,
        )
    };
    // Без фильтра: XObject меньше, ровно и больше W·H; встроенное (его данные — ровно
    // W·H по словарю).
    let gray = b"/Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8";
    for len in [10usize, 16, 46] {
        let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let (spent, _) = xobject_page(gray, &data, &[]);
        assert_eq!(spent, len.min(16), "XObject, {len} байт");
    }
    let content = [
        b"q 10 0 0 10 0 0 cm BI /W 4 /H 4 /CS /G /BPC 8 ID ".as_slice(),
        &[0x40; 16],
        b"\nEI Q",
    ]
    .concat();
    assert_eq!(work_spent(&content, b"<<>>", &[]), (16, 16), "встроенное");
    // CCITT: вход читается при `rows`.
    let ccitt = std::fs::read(fixtures().join("K12.ccitt")).unwrap();
    let (spent, rows) = xobject_page(
        b"/Width 32 /Height 8 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <</K -1 /Columns 32>>",
        &ccitt,
        &[],
    );
    assert_eq!((rows, spent - 32 * 8), (32, ccitt.len()), "CCITT");
    // DCT за Flate: вход кодека — выход Flate.
    let pixels: Vec<u8> = (0..16 * 8).map(|i| (i * 37 % 251) as u8).collect();
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let (spent, rows) = xobject_page(
        b"/Width 16 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/FlateDecode /DCTDecode]",
        &zlib(&jpeg),
        &[],
    );
    assert_eq!((rows, spent - rows), (128, jpeg.len()), "DCT за Flate");
    // JBIG2: вход прочитан при открытии, плюс `/JBIG2Globals`.
    let jbig2 = std::fs::read(fixtures().join("K26.jb2")).unwrap();
    let globals = std::fs::read(fixtures().join("K26.globals")).unwrap();
    let (spent, rows) = xobject_page(
        b"/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode /DecodeParms <</JBIG2Globals 6 0 R>>",
        &jbig2,
        &[(6, stream(b"", &globals))],
    );
    let scan = ifpdf_image::scan(&jbig2).unwrap();
    let (w, h, _) = scan.page.unwrap();
    let pixels = 2 * (u64::from(w) * u64::from(h) + scan.regions_area);
    assert!(pixels >= 2 * 32 * 8, "{pixels}");
    assert_eq!(
        (rows, (spent - jbig2.len() - globals.len()) as u64),
        (32, pixels),
        "JBIG2"
    );
}
