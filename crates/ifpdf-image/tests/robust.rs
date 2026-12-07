//! A6 брифа S1-17 (часть `ifpdf-image`): замены байта данных кодеков (10 000 позиций на
//! фикстуру), случайные байты и случайные словари. Итог — `Ok` или `Err`, без паники.
mod common;

use common::*;
use ifpdf_image::Limits;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn small() -> Limits {
    Limits {
        image_bytes: 1 << 22,
        codec_memory: 1 << 24,
    }
}

/// Прогон файла: интерпретатор, открытие и строки каждого изображения.
fn run(bytes: &[u8]) {
    let Ok(doc) = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(bytes.to_vec()),
        &ifpdf_model::Limits::default(),
    ) else {
        return;
    };
    for image in try_images(&doc).unwrap_or_default() {
        let _ = rows_of(&doc, &image, &small());
    }
}

/// Файл с XObject и место его данных в байтах файла.
fn with_data(dict: &str, data: &[u8], objects: &[(u32, Vec<u8>)]) -> (Vec<u8>, usize) {
    let mut all = vec![(
        11,
        stream(
            format!("/Type /XObject /Subtype /Image {dict}").as_bytes(),
            data,
        ),
    )];
    all.extend_from_slice(objects);
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &all,
    );
    let at = bytes
        .windows(data.len().max(1))
        .position(|w| w == data)
        .unwrap();
    (bytes, at)
}

/// Замен на фикстуру: 10 000 в `--release`; в отладочной сборке — 1 000 (`hayro-jbig2`
/// разбирает поток дважды, и 10 000 замен шли бы минуты).
const REPLACEMENTS: usize = if cfg!(debug_assertions) {
    1_000
} else {
    10_000
};

fn replacements(dict: &str, data: &[u8], seed: u64) {
    let (bytes, at) = with_data(dict, data, &[]);
    let mut rng = Rng(seed);
    for _ in 0..REPLACEMENTS {
        let mut bad = bytes.clone();
        let pos = at + rng.below(data.len() as u64) as usize;
        bad[pos] = rng.next() as u8;
        run(&bad);
    }
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).unwrap()
}

#[test]
fn ccitt_byte_replacements() {
    for (name, parms) in [
        ("K12.ccitt", "/K -1/Columns 32"),
        ("K15.ccitt", "/K 2/Columns 32"),
        ("K14.ccitt", "/K 0/Columns 32"),
    ] {
        let dict = format!(
            "/Width 32 /Height 8 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <<{parms}>>"
        );
        replacements(&dict, &fixture(name), 0xCC17 ^ name.len() as u64);
    }
}

#[test]
fn jbig2_byte_replacements() {
    for (name, w, h) in [
        ("generic_mmr.jb2", 163, 109),
        ("generic_template1.jb2", 0, 0),
        ("K22.jb2", 32, 8),
    ] {
        let (w, h) = if w == 0 {
            let row = tsv("jbig2.tsv")
                .into_iter()
                .find(|r| r[0] == name.trim_end_matches(".jb2"))
                .unwrap();
            (row[1].parse().unwrap(), row[2].parse().unwrap())
        } else {
            (w, h)
        };
        let dict = format!("/Width {w} /Height {h} /ImageMask true /Filter /JBIG2Decode");
        replacements(&dict, &fixture(name), 0x7B16 ^ name.len() as u64);
    }
}

/// JPEG `width` × `height` из шума `ifpdf-jpeg::encode`.
fn noise_jpeg(
    pixels: ifpdf_jpeg::Pixels,
    ycc: Option<bool>,
    subsampling: ifpdf_jpeg::Subsampling,
) -> Vec<u8> {
    let (width, height) = (24u32, 16u32);
    let comps = match pixels {
        ifpdf_jpeg::Pixels::Gray => 1,
        ifpdf_jpeg::Pixels::Rgb => 3,
        ifpdf_jpeg::Pixels::Cmyk => 4,
    };
    let mut rng = Rng(0xDC7 + comps as u64);
    let data: Vec<u8> = (0..width * height * comps)
        .map(|_| rng.next() as u8)
        .collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width,
            height,
            pixels,
            data: &data,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 90,
            subsampling,
            ycc,
            ..ifpdf_jpeg::EncodeOptions::default()
        },
    )
    .unwrap()
}

/// A6 для DCT (ревью диффа шагов 4–5, п. 5): замены байта у серого, YCbCr 4:2:0, YCCK
/// 4:2:2, CMYK без преобразования и прогрессивного с 606 сканами (`dct_scans600.jpg`).
#[test]
fn dct_byte_replacements() {
    use ifpdf_jpeg::{Pixels, Subsampling};
    let cases = [
        (
            "/DeviceGray",
            noise_jpeg(Pixels::Gray, None, Subsampling::S444),
            24,
            16,
        ),
        (
            "/DeviceRGB",
            noise_jpeg(Pixels::Rgb, None, Subsampling::S420),
            24,
            16,
        ),
        (
            "/DeviceCMYK",
            noise_jpeg(Pixels::Cmyk, Some(true), Subsampling::S422),
            24,
            16,
        ),
        (
            "/DeviceCMYK",
            noise_jpeg(Pixels::Cmyk, Some(false), Subsampling::S444),
            24,
            16,
        ),
        ("/DeviceGray", fixture("dct_scans600.jpg"), 16, 16),
    ];
    for (n, (space, jpeg, w, h)) in cases.iter().enumerate() {
        let dict = format!(
            "/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent 8 /Filter /DCTDecode"
        );
        replacements(&dict, jpeg, 0xDC7_0000 ^ n as u64);
    }
}

/// Случайные потоки DCT с SOI: SOI и случайные байты; SOI, случайный маркер и случайная
/// длина; заголовок настоящего JPEG и случайный хвост.
#[test]
fn random_dct_streams() {
    let mut rng = Rng(0x50_1D8);
    let real = noise_jpeg(
        ifpdf_jpeg::Pixels::Gray,
        None,
        ifpdf_jpeg::Subsampling::S444,
    );
    let dict =
        "/Width 24 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    let rounds = if cfg!(debug_assertions) { 300 } else { 3_000 };
    for round in 0..rounds {
        let len = rng.below(600) as usize;
        let mut data = vec![0xFF, 0xD8];
        match round % 3 {
            0 => {}
            1 => {
                let marker = 0xC0 + rng.below(0x40) as u8;
                data.extend_from_slice(&[0xFF, marker]);
                data.extend_from_slice(&(rng.next() as u16).to_be_bytes());
            }
            _ => {
                let cut = 2 + rng.below(real.len() as u64 - 2) as usize;
                data = real[..cut].to_vec();
            }
        }
        data.extend((0..len).map(|_| rng.next() as u8));
        let all = vec![(
            11,
            stream(
                format!("/Type /XObject /Subtype /Image {dict}").as_bytes(),
                &data,
            ),
        )];
        run(&pdf(b"/Im1 Do", b"<</XObject <</Im1 11 0 R>>>>", &all));
    }
}

#[test]
fn random_codec_bytes() {
    let mut rng = Rng(0xBADC0DE);
    for filter in [
        "/CCITTFaxDecode /DecodeParms <</K -1 /Columns 32>>",
        "/JBIG2Decode",
        "/JPXDecode",
        "/FlateDecode /DecodeParms <</Predictor 12 /Columns 4>>",
        "/LZWDecode",
    ] {
        for len in [0usize, 1, 7, 64, 500] {
            let data: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            let dict = format!(
                "/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter {filter}"
            );
            let all = vec![(
                11,
                stream(
                    format!("/Type /XObject /Subtype /Image {dict}").as_bytes(),
                    &data,
                ),
            )];
            run(&pdf(b"/Im1 Do", b"<</XObject <</Im1 11 0 R>>>>", &all));
        }
    }
}

/// Случайные словари: числа до 10^30 десятичной записью, отрицательные, `/Decode` и
/// `/Mask` любой длины, любые пространства.
#[test]
fn random_dictionaries() {
    let mut rng = Rng(0x5EED);
    let numbers = [
        "0",
        "1",
        "-1",
        "2",
        "3",
        "8",
        "16",
        "4.6",
        "-4",
        "1000000000000000000000000000000",
        "0.5",
        "255",
        "65535",
        "1e3",
        "/A",
    ];
    let spaces = [
        "/DeviceGray",
        "/DeviceRGB",
        "/DeviceCMYK",
        "[/Indexed /DeviceGray 3 <00408000>]",
        "[/Indexed /DeviceRGB 1 <000000ffffff>]",
        "/Pattern",
        "5",
    ];
    for _ in 0..3_000 {
        let mut rng2 = Rng(rng.next() | 1);
        let mut picker = Rng(rng.next() | 1);
        let mut pick = |list: &[&str]| list[picker.below(list.len() as u64) as usize].to_string();
        let mut dict = format!(
            "/Width {} /Height {} /BitsPerComponent {} /ColorSpace {}",
            pick(&numbers),
            pick(&numbers),
            pick(&numbers),
            pick(&spaces)
        );
        if rng2.below(3) == 0 {
            let n = rng2.below(10);
            let items: Vec<String> = (0..n).map(|_| pick(&numbers)).collect();
            dict.push_str(&format!(" /Decode [{}]", items.join(" ")));
        }
        if rng2.below(3) == 0 {
            let n = rng2.below(10);
            let items: Vec<String> = (0..n).map(|_| pick(&numbers)).collect();
            dict.push_str(&format!(" /Mask [{}]", items.join(" ")));
        }
        if rng2.below(4) == 0 {
            dict.push_str(" /ImageMask true");
        }
        if rng2.below(4) == 0 {
            dict.push_str(&format!(" /Interpolate {}", pick(&["true", "false", "1"])));
        }
        let len = rng2.below(64) as usize;
        let data: Vec<u8> = (0..len).map(|_| rng2.next() as u8).collect();
        let all = vec![(
            11,
            stream(
                format!("/Type /XObject /Subtype /Image {dict}").as_bytes(),
                &data,
            ),
        )];
        run(&pdf(
            b"q 10 0 0 10 0 0 cm /Im1 Do Q",
            b"<</XObject <</Im1 11 0 R>>>>",
            &all,
        ));
    }
}
