//! Маска `/Mask` потоком (`research/24` §5.2): [`ifpdf_image::open_mask`] открывает поток
//! маски как однобитное изображение со своими `/Width`, `/Height`, `/Decode` и
//! фильтрами. Отношение: строки маски равны строкам той же маски, нарисованной как
//! `ImageMask`-XObject (тот же путь данных), а «открывает» — число 0 по `/Decode`.
mod common;

use common::{images, open, pdf, stream, zlib};
use ifpdf_content::{Flow, Src};
use ifpdf_image::{Error, Limits};
use ifpdf_model::filter::Work;

/// Строки изображения.
type Rows = Vec<Vec<u8>>;

/// Строки маски `/Mask` объекта 12 и строки той же маски `ImageMask`-XObject объекта 13.
fn mask_and_stencil(dict: &[u8], data: &[u8]) -> (Result<Rows, Error>, Rows) {
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
          /BitsPerComponent 8 /Mask 12 0 R",
        &[0],
    );
    let mask = stream(
        &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
        data,
    );
    let stencil = stream(
        &[
            b"/Type /XObject /Subtype /Image /ImageMask true ".as_slice(),
            dict,
        ]
        .concat(),
        data,
    );
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do /Im2 Do Q",
        b"<</XObject <</Im1 11 0 R /Im2 13 0 R>>>>",
        &[(11, image), (12, mask), (13, stencil)],
    );
    let doc = open(&bytes);
    let found = images(&doc);
    let rows = |opened: Result<ifpdf_image::Opened<'_>, Error>| -> Result<Rows, Error> {
        let mut opened = opened?;
        let mut work = Work::new(usize::MAX);
        let mut rows = Vec::new();
        opened.rows(&mut work, |_, row| {
            rows.push(row.to_vec());
            Flow::Continue
        })?;
        Ok(rows)
    };
    let value = doc
        .value(ifpdf_model::ObjId { num: 12, r#gen: 0 })
        .unwrap()
        .unwrap();
    let src = Src::Value(value);
    let mut work = Work::new(usize::MAX);
    let mask_rows = rows(ifpdf_image::open_mask(
        &doc,
        &src,
        &Limits::default(),
        &mut work,
    ));
    let mut work = Work::new(usize::MAX);
    let stencil_rows = rows(ifpdf_image::open(
        &doc,
        &found[1],
        None,
        &Limits::default(),
        &mut work,
    ))
    .unwrap();
    (mask_rows, stencil_rows)
}

#[test]
fn mask_rows_equal_stencil_rows() {
    let data = [0b0110_0000, 0b1001_0000, 0b0110_0000, 0b1001_0000];
    for (dict, bytes) in [
        (b"/Width 4 /Height 4".as_slice(), data.to_vec()),
        (
            b"/Width 4 /Height 4 /BitsPerComponent 1".as_slice(),
            data.to_vec(),
        ),
        (
            b"/Width 4 /Height 4 /Filter /FlateDecode".as_slice(),
            zlib(&data),
        ),
        // `/Filter null` — без фильтра, как у изображения (ревью диффа части 3, п. 11).
        (b"/Width 4 /Height 4 /Filter null".as_slice(), data.to_vec()),
        (
            b"/Width 4 /Height 4 /Filter [/FlateDecode] /Decode [1 0]".as_slice(),
            zlib(&data),
        ),
    ] {
        let (mask, stencil) = mask_and_stencil(dict, &bytes);
        assert_eq!(mask.unwrap(), stencil, "{}", String::from_utf8_lossy(dict));
    }
}

/// «Открывает» — число 0 по `/Decode`: при [1 0] открывают единицы.
#[test]
fn decode_inverts_open_samples() {
    let image = |decode: &[u8]| {
        let mask = stream(
            &[b"/Width 2 /Height 1 ".as_slice(), decode].concat(),
            &[0b0100_0000],
        );
        let bytes = pdf(b"", b"<<>>", &[(12, mask)]);
        let doc = open(&bytes);
        let value = doc
            .value(ifpdf_model::ObjId { num: 12, r#gen: 0 })
            .unwrap()
            .unwrap();
        let src = Src::Value(value);
        let mut work = Work::new(usize::MAX);
        let opened = ifpdf_image::open_mask(&doc, &src, &Limits::default(), &mut work).unwrap();
        let layout = opened.layout();
        assert!(layout.stencil && layout.bits == 1 && layout.components == 1);
        let mut out = [0f32; 1];
        (0..2)
            .map(|x| {
                opened.decode().numbers(&[0b0100_0000], x, &mut out);
                out[0] == 0.0
            })
            .collect::<Vec<bool>>()
    };
    assert_eq!(image(b""), [true, false]);
    assert_eq!(image(b"/Decode [1 0]"), [false, true]);
}

/// Маска не 1 бит — R7+ (не замерено); без размера — Г.
#[test]
fn mask_kinds() {
    let kind = |dict: &[u8]| {
        let bytes = pdf(b"", b"<<>>", &[(12, stream(dict, &[0; 16]))]);
        let doc = open(&bytes);
        let value = doc
            .value(ifpdf_model::ObjId { num: 12, r#gen: 0 })
            .unwrap()
            .unwrap();
        let src = Src::Value(value);
        let mut work = Work::new(usize::MAX);
        ifpdf_image::open_mask(&doc, &src, &Limits::default(), &mut work).err()
    };
    assert!(matches!(
        kind(b"/Width 4 /Height 4 /BitsPerComponent 8"),
        Some(Error::NotReady(_))
    ));
    assert!(matches!(kind(b"/Width 4"), Some(Error::Repair(_))));
}

/// Цветовой ключ 16 бит по умолчанию сравнивается с отсчётом (ISO 32000-1 §8.9.6.4; повторное
/// ревью части 3): /Mask [16384 32768] прячет ровно отсчёты 16 384…32 768 — 4000 и 8000, но не
/// 3FFF и 8001 (у gs через `frac` — M22, иначе).
#[test]
fn sixteen_bit_key_compares_samples_by_default() {
    let samples = [0x3FFFu16, 0x4000, 0x8000, 0x8001];
    let data: Vec<u8> = samples.iter().flat_map(|v| v.to_be_bytes()).collect();
    let bytes = pdf(
        b"q 4 0 0 1 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(
            11,
            stream(
                b"/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray \
                  /BitsPerComponent 16 /Mask [16384 32768]",
                &data,
            ),
        )],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    let mut work = Work::new(usize::MAX);
    let opened = ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work).unwrap();
    let key = opened.color_key().expect("ключ");
    for (x, v) in samples.iter().enumerate() {
        assert_eq!(
            key.hides(&data, x as u32),
            (16_384..=32_768).contains(v),
            "{v:04X}"
        );
    }
}

/// Цветовой ключ JPX точности 5 (короткое ревью правок точности JPX, п. 1): числа `/Mask` —
/// в единицах отсчёта p бит (§8.9.6.4), отсчёт — в 16 битах полной шкалы. У
/// `prec5_cmyk.jp2` (C = 0, 1, 2, 4, 8, 16, 30, 31; `method/jpx_prec_fixtures.py`)
/// `/Mask [8 16 0 31 0 31 0 31]` прячет ровно столбцы с C = 8 и 16.
#[test]
fn jpx_key_in_units_of_precision() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/prec5_cmyk.jp2");
    let jp2 = std::fs::read(path).unwrap();
    let bytes = pdf(
        b"q 8 0 0 1 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(
            11,
            stream(
                b"/Type /XObject /Subtype /Image /Width 8 /Height 1 /Filter /JPXDecode \
                  /Mask [8 16 0 31 0 31 0 31]",
                &jp2,
            ),
        )],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    let mut work = Work::new(usize::MAX);
    let mut opened = ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work).unwrap();
    let mut rows = Vec::new();
    opened
        .rows(&mut work, |_, row| {
            rows.push(row.to_vec());
            Flow::Continue
        })
        .unwrap();
    let key = opened.color_key().expect("ключ");
    let hidden: Vec<bool> = (0..8).map(|x| key.hides(&rows[0], x)).collect();
    let cyan = [0u32, 1, 2, 4, 8, 16, 30, 31];
    let want: Vec<bool> = cyan.iter().map(|c| (8..=16).contains(c)).collect();
    assert_eq!(hidden, want);
}
