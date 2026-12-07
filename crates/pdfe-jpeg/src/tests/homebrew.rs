//! A5, разжатие файлов `cjpeg` Homebrew 3.2.1: базовые, `-progressive`,
//! `-arithmetic`, `-restart 1`, `-optimize`, `-lossless 1`; выборки 1x1, 2x1,
//! 1x2, 2x2, 4x1; серый и RGB. `decode(…, None)` побайтно равен телу PNM
//! `djpeg`; `Header::lossless` — только у `-lossless 1`. Только macOS.

use super::{Tools, images, pnm, pnm_body};
use crate::vendor_check::homebrew_ready;
use crate::{Limits, Pixels, decode, read_header};

const VARIANTS: [&[&str]; 5] = [
    &[],
    &["-progressive"],
    &["-arithmetic"],
    &["-restart", "1"],
    &["-optimize"],
];
const SAMPLES: [&str; 5] = ["1x1", "2x1", "1x2", "2x2", "4x1"];

#[test]
fn decode_matches_djpeg() {
    if !homebrew_ready("decode_matches_djpeg") {
        return;
    }
    let tools = Tools::open("decode_matches_djpeg");
    let limits = Limits::default();
    let mut differences = Vec::new();
    let mut checked = 0;
    for pixels in [Pixels::Gray, Pixels::Rgb] {
        for img in images(pixels) {
            let input = pnm(&img);
            let mut cases: Vec<(String, Vec<String>, bool)> = Vec::new();
            for variant in VARIANTS {
                for sample in SAMPLES {
                    let mut args: Vec<String> = variant.iter().map(|s| s.to_string()).collect();
                    args.extend(["-sample".to_string(), sample.to_string()]);
                    cases.push((format!("{} {}", variant.join(" "), sample), args, false));
                }
            }
            cases.push((
                "-lossless 1".to_string(),
                vec!["-lossless".into(), "1".into()],
                true,
            ));
            for (name, args, lossless) in cases {
                let case = format!("{pixels:?} {} {name}", img.name);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let jpeg = tools.cjpeg(&input, &args);
                let header = read_header(&jpeg, &limits).unwrap();
                assert_eq!(header.lossless, lossless, "{case}");
                let decoded = decode(&jpeg, &limits, None).unwrap();
                let (w, h, _, body) = pnm_body(&tools.djpeg(&jpeg));
                assert_eq!((w, h), (decoded.width, decoded.height), "{case}");
                checked += 1;
                if decoded.data != body {
                    let n = decoded
                        .data
                        .iter()
                        .zip(&body)
                        .filter(|(a, b)| a != b)
                        .count();
                    differences.push(format!("{case}: {n} байт отличаются"));
                }
            }
        }
    }
    eprintln!("decode_matches_djpeg: {checked} файлов cjpeg");
    assert!(
        differences.is_empty(),
        "фасад и djpeg расходятся:\n{}",
        differences.join("\n")
    );
}
