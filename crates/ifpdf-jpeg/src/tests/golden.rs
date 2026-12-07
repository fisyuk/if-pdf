//! A5 (сжатие, разжатие своих файлов, CMYK и YCCK, явный цвет) и A6 одним
//! тестом. Выход фасада по каждому случаю сверяется с `cjpeg`/`djpeg` Homebrew
//! (macOS) и с эталонным хешем `tests/golden.txt` (все ОС). Файл пишется только
//! из прогона со сверкой: `PDFE_GOLDEN_WRITE=1 cargo test -p ifpdf-jpeg golden`.

use std::fs;
use std::path::Path;

use super::{Img, Tools, images, options, pnm, pnm_body, sample_arg};
use crate::vendor_check::{homebrew_ready, sha256_hex};
use crate::{
    Decoded, EncodeOptions, JpegColor, Limits, OutColor, Pixels, Subsampling, decode, encode,
};

const QUALITIES: [u8; 7] = [10, 25, 50, 75, 90, 95, 100];
const SUBSAMPLINGS: [Subsampling; 3] = [Subsampling::S444, Subsampling::S422, Subsampling::S420];

fn golden_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden.txt")
}

/// Части JPEG: маркер и байты сегмента; у SOS — вместе с энтропийными данными.
pub(crate) fn chunks(jpeg: &[u8]) -> Vec<(u8, Vec<u8>)> {
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "SOI");
    let mut out = vec![(0xD8, jpeg[..2].to_vec())];
    let mut pos = 2;
    while pos < jpeg.len() {
        assert_eq!(jpeg[pos], 0xFF, "маркер на {pos}");
        let marker = jpeg[pos + 1];
        if marker == 0xD9 {
            out.push((marker, jpeg[pos..pos + 2].to_vec()));
            break;
        }
        let len = usize::from(u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]));
        let mut end = pos + 2 + len;
        if marker == 0xDA {
            // Энтропийные данные — до маркера, который не FF00 и не RSTn.
            while !(jpeg[end] == 0xFF
                && jpeg[end + 1] != 0
                && !(0xD0..=0xD7).contains(&jpeg[end + 1]))
            {
                end += 1;
            }
        }
        out.push((marker, jpeg[pos..end].to_vec()));
        pos = end;
    }
    out
}

fn join(parts: &[(u8, Vec<u8>)]) -> Vec<u8> {
    parts.iter().flat_map(|(_, b)| b.iter().copied()).collect()
}

fn is_sof(marker: u8) -> bool {
    (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker)
}

/// Копия без APP0 JFIF, с номерами компонент 'R', 'G', 'B' в SOF и во всех SOS.
pub(crate) fn without_jfif_rgb_ids(jpeg: &[u8]) -> Vec<u8> {
    let mut parts = chunks(jpeg);
    parts.retain(|(m, b)| !(*m == 0xE0 && b.get(4..9) == Some(b"JFIF\0")));
    let mut ids = Vec::new();
    for (marker, bytes) in &mut parts {
        if is_sof(*marker) {
            let n = usize::from(bytes[9]);
            assert_eq!(n, 3);
            for i in 0..n {
                ids.push(bytes[10 + 3 * i]);
                bytes[10 + 3 * i] = b"RGB"[i];
            }
        } else if *marker == 0xDA {
            let n = usize::from(bytes[4]);
            for i in 0..n {
                let slot = 5 + 2 * i;
                let k = ids
                    .iter()
                    .position(|&id| id == bytes[slot])
                    .expect("номер из SOF");
                bytes[slot] = b"RGB"[k];
            }
        }
    }
    join(&parts)
}

/// Без APP0 JFIF, остальное как есть.
fn without_jfif(jpeg: &[u8]) -> Vec<u8> {
    let mut parts = chunks(jpeg);
    parts.retain(|(m, b)| !(*m == 0xE0 && b.get(4..9) == Some(b"JFIF\0")));
    join(&parts)
}

/// APP14 Adobe (как пишет `jcmarker.c`: длина 14, «Adobe», версия 100,
/// флаги 0 и 0, transform) сразу после APP0 (или после SOI).
fn with_adobe(jpeg: &[u8], transform: u8) -> Vec<u8> {
    let mut parts = chunks(jpeg);
    let at = if parts.get(1).is_some_and(|(m, _)| *m == 0xE0) {
        2
    } else {
        1
    };
    let mut app14 = vec![0xFF, 0xEE, 0x00, 0x0E];
    app14.extend_from_slice(b"Adobe");
    app14.extend_from_slice(&[0x00, 0x64, 0x00, 0x00, 0x00, 0x00, transform]);
    parts.insert(at, (0xEE, app14));
    join(&parts)
}

/// RGB из CMYK, как `djpeg` пишет PPM: `cmyk_to_rgb` в `src/cmyk.h`
/// libjpeg-turbo 3.2.1 — `r = c·k/255 + 0,5` в `double`.
fn cmyk_to_rgb(cmyk: &[u8]) -> Vec<u8> {
    cmyk.chunks(4)
        .flat_map(|p| {
            let k = f64::from(p[3]);
            (0..3).map(move |i| (f64::from(p[i]) * k / 255.0 + 0.5) as u8)
        })
        .collect()
}

struct Run {
    tools: Option<Tools>,
    lines: Vec<(String, String)>,
    differences: Vec<String>,
    checked: usize,
}

impl Run {
    fn record(&mut self, case: String, bytes: &[u8]) {
        self.lines.push((case, sha256_hex(bytes)));
    }

    fn differ(&mut self, case: &str, what: &str, ours: &[u8], theirs: &[u8]) {
        self.checked += 1;
        if ours != theirs {
            let n = ours.iter().zip(theirs).filter(|(a, b)| a != b).count();
            self.differences.push(format!(
                "{case}: {what} — длины {} и {}, {n} байт отличаются",
                ours.len(),
                theirs.len()
            ));
        }
    }

    /// Разжатие фасадом; на macOS — сверка с телом PNM `djpeg` того же файла.
    fn decode_checked(&mut self, case: &str, jpeg: &[u8]) -> Decoded {
        let decoded = decode(jpeg, &Limits::default(), None).unwrap();
        if let Some(tools) = &self.tools {
            let (w, h, n, body) = pnm_body(&tools.djpeg(jpeg));
            assert_eq!((w, h), (decoded.width, decoded.height), "{case}");
            let ours = match decoded.color {
                OutColor::Cmyk => cmyk_to_rgb(&decoded.data),
                _ => decoded.data.clone(),
            };
            assert_eq!(ours.len(), body.len() / n * n, "{case}");
            self.differ(case, "разжатие против djpeg", &ours, &body);
        }
        decoded
    }
}

fn encode_case(run: &mut Run, img: &Img, q: u8, ss: Subsampling, prefix: &str) {
    let case = format!("{prefix}-{}-q{q}-{}", img.name, sample_arg(ss));
    let jpeg = encode(&img.image(), &options(q, ss)).unwrap();
    if let Some(tools) = &run.tools {
        let theirs = tools.cjpeg(
            &pnm(img),
            &[
                "-quality",
                &q.to_string(),
                "-baseline",
                "-sample",
                sample_arg(ss),
            ],
        );
        run.differ(&case, "сжатие против cjpeg", &jpeg, &theirs);
    }
    run.record(format!("{case}-enc"), &jpeg);
    let decoded = run.decode_checked(&case, &jpeg);
    run.record(format!("{case}-dec"), &decoded.data);
}

#[test]
fn golden() {
    let write = std::env::var_os("PDFE_GOLDEN_WRITE").is_some_and(|v| v == "1");
    let homebrew = homebrew_ready("golden");
    assert!(
        !write || homebrew,
        "PDFE_GOLDEN_WRITE=1 — только из прогона со сверкой с Homebrew на macOS"
    );
    let mut run = Run {
        tools: homebrew.then(|| Tools::open("golden")),
        lines: Vec::new(),
        differences: Vec::new(),
        checked: 0,
    };

    // Сжатие RGB и серого против `cjpeg -quality q -baseline -sample …`.
    for img in images(Pixels::Rgb) {
        for q in QUALITIES {
            for ss in SUBSAMPLINGS {
                encode_case(&mut run, &img, q, ss, "rgb");
            }
        }
    }
    for img in images(Pixels::Gray) {
        for q in QUALITIES {
            encode_case(&mut run, &img, q, Subsampling::S444, "gray");
        }
    }

    // CMYK и YCCK: сжатие фасадом, разжатие против PPM `djpeg` через cmyk_to_rgb.
    for img in images(Pixels::Cmyk) {
        for ycc in [false, true] {
            let case = format!("cmyk-{}-ycc{}", img.name, u8::from(ycc));
            let opts = EncodeOptions {
                ycc: Some(ycc),
                ..EncodeOptions::default()
            };
            let jpeg = encode(&img.image(), &opts).unwrap();
            let header = crate::read_header(&jpeg, &Limits::default()).unwrap();
            let expected = if ycc {
                JpegColor::Ycck
            } else {
                JpegColor::Cmyk
            };
            assert_eq!(header.color, expected, "{case}");
            run.record(format!("{case}-enc"), &jpeg);
            let decoded = run.decode_checked(&case, &jpeg);
            assert_eq!(decoded.color, OutColor::Cmyk, "{case}");
            run.record(format!("{case}-dec"), &decoded.data);
        }
    }

    // Явный цвет (повторное ревью, п. 1).
    for img in images(Pixels::Rgb) {
        let case = format!("color-{}", img.name);
        let original = encode(&img.image(), &EncodeOptions::default()).unwrap();
        let limits = Limits::default();
        let reference = run.decode_checked(&format!("{case}-original"), &original);

        // Без JFIF, номера 'R', 'G', 'B': libjpeg сам решил бы «RGB».
        let copy = without_jfif_rgb_ids(&original);
        assert_eq!(
            crate::read_header(&copy, &limits).unwrap().color,
            JpegColor::Rgb,
            "{case}"
        );
        let forced = decode(&copy, &limits, Some(JpegColor::YCbCr)).unwrap();
        assert_eq!(
            forced.data, reference.data,
            "{case}: Some(YCbCr) против исходного файла"
        );
        let guessed = decode(&copy, &limits, None).unwrap();
        assert_ne!(
            guessed.data, reference.data,
            "{case}: догадка libjpeg — RGB"
        );
        run.record(format!("{case}-ycbcr"), &forced.data);
        run.record(format!("{case}-guess-rgb"), &guessed.data);

        // JFIF вместе с Adobe transform 0: libjpeg выбирает YCbCr по JFIF.
        let adobe = with_adobe(&original, 0);
        assert_eq!(
            crate::read_header(&adobe, &limits).unwrap().color,
            JpegColor::YCbCr
        );
        let forced_rgb = decode(&adobe, &limits, Some(JpegColor::Rgb)).unwrap();
        let plain_adobe = without_jfif(&adobe);
        let header = crate::read_header(&plain_adobe, &limits).unwrap();
        assert_eq!(
            (header.color, header.adobe_transform),
            (JpegColor::Rgb, Some(0)),
            "{case}"
        );
        let by_libjpeg = run.decode_checked(&format!("{case}-adobe0"), &plain_adobe);
        assert_eq!(
            forced_rgb.data, by_libjpeg.data,
            "{case}: Some(Rgb) против Adobe без JFIF"
        );
        run.record(format!("{case}-rgb"), &forced_rgb.data);
    }

    if run.tools.is_some() {
        eprintln!(
            "golden: сверено с cjpeg/djpeg Homebrew — {} сравнений",
            run.checked
        );
    }
    assert!(
        run.differences.is_empty(),
        "фасад и Homebrew расходятся:\n{}",
        run.differences.join("\n")
    );

    if write {
        let mut text = String::from(
            "# Эталонные хеши A6 (бриф S1-23): SHA-256 выхода фасада по случаям A5 без входов\n\
             # Homebrew. Пишет только `PDFE_GOLDEN_WRITE=1 cargo test -p ifpdf-jpeg golden` на\n\
             # macOS после сверки с cjpeg/djpeg Homebrew; ручная правка запрещена.\n",
        );
        for (case, sum) in &run.lines {
            text.push_str(&format!("{case} {sum}\n"));
        }
        fs::create_dir_all(golden_path().parent().unwrap()).unwrap();
        fs::write(golden_path(), text).unwrap();
        eprintln!(
            "golden: записано {} случаев в {}",
            run.lines.len(),
            golden_path().display()
        );
        return;
    }
    let text = fs::read_to_string(golden_path()).unwrap();
    let expected: Vec<(String, String)> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (case, sum) = l.split_once(' ').unwrap();
            (case.to_string(), sum.to_string())
        })
        .collect();
    let mismatched: Vec<String> = run
        .lines
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .map(|((case, sum), (exp_case, exp_sum))| {
            format!("{case} {sum} — в golden.txt {exp_case} {exp_sum}")
        })
        .collect();
    assert_eq!(
        run.lines.len(),
        expected.len(),
        "число случаев против golden.txt"
    );
    assert!(
        mismatched.is_empty(),
        "хеши не равны эталонным:\n{}",
        mismatched.join("\n")
    );
}
