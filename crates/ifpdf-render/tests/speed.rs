//! A8: скорость (бриф S1-14; страницы цвета — S1-15, изображений — S1-17). Три тяжёлые
//! синтетические страницы A4 при 300 и 600 dpi:
//! свой рендер (открытие, перепись, прогон, плоскости) против gs с рецептом эталона
//! (`tiffsep`, рецепт Р13, весь процесс). `#[ignore]`, release, по одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Время — лучшее из трёх прогонов. Отдельно — время интерпретатора: построение
//! `Interpreter`, перепись (`inks`) и прогон без приёмника.

mod common;
mod heavy;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use heavy::pages;
use ifpdf_content::{Interpreter, NoSink};
use ifpdf_render::{Options, render};

fn best(mut f: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
#[ignore]
fn heavy_pages_against_gs() {
    if !gs_ready("heavy_pages_against_gs") {
        return;
    }
    let dir = Temp::new("speed");
    let mut slow = Vec::new();
    for (name, bytes) in pages() {
        let path = dir.0.join(format!("{name}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        for dpi in [300, 600] {
            let mut work = 0;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(dpi)).unwrap();
                work = r.spent.work;
            });
            let out = dir.0.join(format!("{name}-{dpi}"));
            std::fs::create_dir_all(&out).unwrap();
            let gs = best(|| {
                let status = Command::new(GS)
                    .args([
                        "-q",
                        "-dSAFER",
                        "-dBATCH",
                        "-dNOPAUSE",
                        "-dNONATIVEFONTMAP",
                        &format!("-r{dpi}"),
                        "-sDEVICE=tiffsep",
                        "-dTIFFDateTime=false",
                        "-dPrintSpotCMYK=true",
                        "-dMaxSpots=60",
                        "-dMaxBitmap=1000000000000000",
                        "-dFirstPage=1",
                        "-dLastPage=1",
                    ])
                    .arg(format!("-sOutputFile={}", out.join("p.tif").display()))
                    .arg(&path)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            eprintln!(
                "{name}, {dpi} dpi: свой {:.3} с, gs {:.3} с, отношение {ratio:.2}, работа {work}",
                ours.as_secs_f64(),
                gs.as_secs_f64()
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {dpi}"));
            }
        }
    }
    assert!(slow.is_empty(), "медленнее gs вдвое и больше: {slow:?}");
}

/// Время интерпретатора на тех же страницах: построение, перепись и прогон без
/// приёмника.
#[test]
#[ignore]
fn interpreter_time() {
    for (name, bytes) in pages() {
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let new = best(|| {
            Interpreter::new(&doc, ifpdf_content::Options::default()).unwrap();
        });
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let inks = best(|| {
            interpreter.inks(&page).unwrap();
        });
        let run = best(|| {
            interpreter.run(&page, &mut NoSink).unwrap();
        });
        eprintln!(
            "{name}: Interpreter::new {:.4} с, перепись {:.3} с, прогон {:.3} с",
            new.as_secs_f64(),
            inks.as_secs_f64(),
            run.as_secs_f64()
        );
    }
}

/// Три страницы A8 S1-15 (A4, по 10 000 заливок со случайными прямоугольниками, зерно в
/// тесте): случайные DeviceRGB; Separation через тип 4; DeviceN на 20 плашек под
/// оверпринтом (OPM 1).
fn color_pages() -> [(&'static str, Vec<u8>); 3] {
    const A4: &str = "0 0 595.28 841.89";
    let mut rng = Lcg(0x5115_a8a8);
    let rect = |rng: &mut Lcg| {
        format!(
            "{:.2} {:.2} {:.2} {:.2} re f\n",
            rng.unit() * 560.0,
            rng.unit() * 800.0,
            5.0 + rng.unit() * 60.0,
            5.0 + rng.unit() * 60.0
        )
    };
    let mut rgb = String::new();
    for _ in 0..10_000 {
        rgb.push_str(&format!(
            "{:.3} {:.3} {:.3} rg ",
            rng.unit(),
            rng.unit(),
            rng.unit()
        ));
        rgb.push_str(&rect(&mut rng));
    }
    let mut separation = String::from("/S cs ");
    for _ in 0..10_000 {
        separation.push_str(&format!("{:.4} scn ", rng.unit()));
        separation.push_str(&rect(&mut rng));
    }
    let mut device_n = String::from("/OP gs /N cs ");
    for _ in 0..10_000 {
        let tones: Vec<String> = (0..20)
            .map(|_| {
                if rng.below(3) == 0 {
                    format!("{:.3}", rng.unit())
                } else {
                    "0".to_string()
                }
            })
            .collect();
        device_n.push_str(&format!("{} scn ", tones.join(" ")));
        device_n.push_str(&rect(&mut rng));
    }
    let mut separation_pdf = Pdf::new(A4, &separation);
    separation_pdf.resources = "/ColorSpace << /S [/Separation /SpotA /DeviceCMYK 5 0 R] >>".into();
    separation_pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.2 mul exch dup 0.7 mul exch dup 0.1 mul exch 0.05 mul }",
    )];
    let names: Vec<String> = (0..20).map(|i| format!("/Spot{i:02}")).collect();
    let mut device_n_pdf = Pdf::new(A4, &device_n);
    device_n_pdf.resources = format!(
        "/ColorSpace << /N [/DeviceN [{}] /DeviceCMYK 5 0 R] >> \
         /ExtGState << /OP << /OP true /op true /OPM 1 >> >>",
        names.join(" ")
    );
    let pops = "pop ".repeat(19);
    device_n_pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 \
         0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        format!("{{ {pops}dup 0.5 mul exch dup 0.3 mul exch 0 exch }}").as_bytes(),
    )];
    [
        ("случайные RGB", Pdf::new(A4, &rgb).bytes()),
        ("Separation через тип 4", separation_pdf.bytes()),
        ("DeviceN на 20 плашек под оверпринтом", device_n_pdf.bytes()),
    ]
}

/// A8 (бриф S1-15): страницы цвета при 300 и 600 dpi против `gs tiffsep` с рецептом
/// эталона и профилями `gsref.txt` (весь процесс, по одному gs разом): цель — не
/// медленнее gs; вдвое и больше — остановка с профилем.
#[test]
#[ignore]
fn color_pages_against_gs() {
    if !gs_ready("color_pages_against_gs") {
        return;
    }
    let profiles = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles");
    let profile = |name: &str| profiles.join(name).display().to_string();
    let dir = Temp::new("speed-color");
    let mut slow = Vec::new();
    for (name, bytes) in color_pages() {
        let path = dir.0.join("page.pdf");
        std::fs::write(&path, &bytes).unwrap();
        for dpi in [300, 600] {
            let mut spent = None;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(dpi)).unwrap();
                spent = Some(r.spent);
            });
            let out = dir.0.join(format!("out-{dpi}"));
            std::fs::create_dir_all(&out).unwrap();
            let gs = best(|| {
                let status = Command::new(GS)
                    .args([
                        "-q",
                        "-dSAFER",
                        "-dBATCH",
                        "-dNOPAUSE",
                        "-dNONATIVEFONTMAP",
                        &format!("-r{dpi}"),
                        "-sDEVICE=tiffsep",
                        "-dTIFFDateTime=false",
                        "-dPrintSpotCMYK=true",
                        "-dMaxSpots=60",
                        "-dMaxBitmap=1000000000000000",
                        &format!("-sDefaultGrayProfile={}", profile("sGrey-v4.icc")),
                        &format!("-sDefaultRGBProfile={}", profile("sRGB.icc")),
                        &format!("-sDefaultCMYKProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        &format!("-sOutputICCProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        "-dFirstPage=1",
                        "-dLastPage=1",
                    ])
                    .arg(format!("-sOutputFile={}", out.join("p.tif").display()))
                    .arg(&path)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            let spent = spent.unwrap();
            eprintln!(
                "{name}, {dpi} dpi: свой {:.3} с, gs {:.3} с, отношение {ratio:.2}; связей {}, \
                 операций функций {}, память {} МиБ",
                ours.as_secs_f64(),
                gs.as_secs_f64(),
                spent.color.links,
                spent.color.function_ops,
                spent.memory >> 20
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {dpi}"));
            }
        }
    }
    assert!(slow.is_empty(), "медленнее gs вдвое и больше: {slow:?}");
}

/// Картинка A8 S1-17: гладкие волны и шум (зерно в тесте), `n` компонент по строкам.
fn picture(width: usize, height: usize, n: usize, seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut out = Vec::with_capacity(width * height * n);
    for y in 0..height {
        for x in 0..width {
            for c in 0..n {
                let phase = c as f64 * 1.7;
                let wave = (x as f64 / (31.0 + 7.0 * c as f64) + phase).sin()
                    * (y as f64 / (47.0 + 5.0 * c as f64) - phase).cos();
                let noise = rng.unit() * 40.0 - 20.0;
                out.push((128.0 + 90.0 * wave + noise).clamp(0.0, 255.0) as u8);
            }
        }
    }
    out
}

/// Тот же снимок RGB в JPX 9/7 (необратимое преобразование, сжатие 40:1) — `opj_compress`
/// Homebrew во временной папке: кодировщика JPX в движке нет.
fn jpx_97(dir: &std::path::Path, width: usize, height: usize, rgb: &[u8]) -> Vec<u8> {
    let ppm = dir.join("picture.ppm");
    let mut data = format!("P6\n{width} {height}\n255\n").into_bytes();
    data.extend_from_slice(rgb);
    std::fs::write(&ppm, data).unwrap();
    let jp2 = dir.join("picture.jp2");
    let status = Command::new("/opt/homebrew/bin/opj_compress")
        .arg("-i")
        .arg(&ppm)
        .arg("-o")
        .arg(&jp2)
        .args(["-I", "-r", "40"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("opj_compress Homebrew");
    assert!(status.success(), "opj_compress");
    std::fs::read(jp2).unwrap()
}

/// Страницы A8 S1-17 (A4): DCT 4:2:0 во всю страницу (2480 × 3508, DeviceRGB); тот же
/// снимок в JPX 9/7; CMYK 16 бит без сжатия во всю страницу (2480 × 3508); 10 000 малых
/// наклонных изображений (16 × 16 серое, поворот и масштаб случайные); увеличение с
/// `/Interpolate` (CMYK 128 × 180 во всю страницу); 8 повторов JPX на листе (сетка 2 × 4,
/// каждое `Do` разжимает заново — кеша разжатого нет, ревью диффа части 3, п. 3).
fn image_pages(dir: &std::path::Path) -> Vec<(&'static str, Vec<u8>)> {
    const A4: &str = "0 0 595.28 841.89";
    let full = "q 595.28 0 0 841.89 0 0 cm /Im Do Q";
    let (w, h) = (2480usize, 3508usize);
    let rgb = picture(w, h, 3, 0x5117_a801);
    let dct = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: w as u32,
            height: h as u32,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &rgb,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let jpx = jpx_97(dir, w, h, &rgb);
    let image = |filter: &str,
                 space: &str,
                 bits: u32,
                 width: usize,
                 height: usize,
                 extra: &str,
                 data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {width} /Height {height} \
                 /ColorSpace {space} /BitsPerComponent {bits} {filter} {extra}"
            ),
            data,
        )
    };
    let page = |content: &str, object: Vec<u8>| {
        let mut pdf = Pdf::new(A4, content);
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects = vec![object];
        pdf.bytes()
    };
    let mut rng = Lcg(0x5117_a802);
    let cmyk16: Vec<u8> = (0..w * h * 4)
        .flat_map(|_| ((rng.below(65_536)) as u16).to_be_bytes())
        .collect();
    let gray = picture(16, 16, 1, 0x5117_a803);
    let mut small = String::new();
    for _ in 0..10_000 {
        let (theta, size) = (rng.unit() * std::f64::consts::TAU, 3.0 + rng.unit() * 20.0);
        let (c, s) = (theta.cos() * size, theta.sin() * size);
        small.push_str(&format!(
            "q {} {} {} {} {} {} cm /Im Do Q\n",
            fmt((c * 1e3).round() / 1e3),
            fmt((s * 1e3).round() / 1e3),
            fmt((-s * 1e3).round() / 1e3),
            fmt((c * 1e3).round() / 1e3),
            fmt((rng.unit() * 570.0 * 100.0).round() / 100.0),
            fmt((rng.unit() * 815.0 * 100.0).round() / 100.0)
        ));
    }
    let coarse = picture(128, 180, 4, 0x5117_a804);
    let mut grid = String::new();
    for k in 0..8 {
        let (x, y) = ((k % 2) as f64 * 297.64, (k / 2) as f64 * 210.47);
        grid.push_str(&format!(
            "q 297.64 0 0 210.47 {} {} cm /Im Do Q\n",
            fmt(x),
            fmt(y)
        ));
    }
    vec![
        (
            "DCT 4:2:0 во всю страницу",
            page(
                full,
                image("/Filter /DCTDecode", "/DeviceRGB", 8, w, h, "", &dct),
            ),
        ),
        (
            "JPX 9/7 во всю страницу",
            page(
                full,
                image("/Filter /JPXDecode", "/DeviceRGB", 8, w, h, "", &jpx),
            ),
        ),
        (
            "CMYK 16 бит без сжатия",
            page(full, image("", "/DeviceCMYK", 16, w, h, "", &cmyk16)),
        ),
        (
            "10 000 малых наклонных изображений",
            page(&small, image("", "/DeviceGray", 8, 16, 16, "", &gray)),
        ),
        (
            "увеличение с /Interpolate",
            page(
                full,
                image("", "/DeviceCMYK", 8, 128, 180, "/Interpolate true", &coarse),
            ),
        ),
        (
            "8 повторов JPX на листе",
            page(
                &grid,
                image("/Filter /JPXDecode", "/DeviceRGB", 8, w, h, "", &jpx),
            ),
        ),
    ]
}

/// A8 (бриф S1-17): страницы изображений при 300 и 600 dpi против `gs tiffsep` с рецептом
/// эталона и профилями `gsref.txt` (весь процесс, по одному gs разом; время gs — М10).
/// Цель — не медленнее gs; вдвое и больше — остановка с профилем.
#[test]
#[ignore]
fn image_pages_against_gs() {
    if !gs_ready("image_pages_against_gs") {
        return;
    }
    let profiles = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles");
    let profile = |name: &str| profiles.join(name).display().to_string();
    let dir = Temp::new("speed-images");
    let mut slow = Vec::new();
    for (name, bytes) in image_pages(&dir.0) {
        let path = dir.0.join("page.pdf");
        std::fs::write(&path, &bytes).unwrap();
        for dpi in [300, 600] {
            let mut spent = None;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(dpi)).unwrap();
                spent = Some(r.spent);
            });
            let out = dir.0.join(format!("out-{dpi}"));
            std::fs::create_dir_all(&out).unwrap();
            let gs = best(|| {
                let output = Command::new(GS)
                    .args([
                        "-dSAFER",
                        "-dBATCH",
                        "-dNOPAUSE",
                        "-dNONATIVEFONTMAP",
                        &format!("-r{dpi}"),
                        "-sDEVICE=tiffsep",
                        "-dTIFFDateTime=false",
                        "-dPrintSpotCMYK=true",
                        "-dMaxSpots=60",
                        "-dMaxBitmap=1000000000000000",
                        &format!("-sDefaultGrayProfile={}", profile("sGrey-v4.icc")),
                        &format!("-sDefaultRGBProfile={}", profile("sRGB.icc")),
                        &format!("-sDefaultCMYKProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        &format!("-sOutputICCProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        "-dFirstPage=1",
                        "-dLastPage=1",
                    ])
                    .arg(format!("-sOutputFile={}", out.join("p.tif").display()))
                    .arg(&path)
                    .output()
                    .unwrap();
                assert!(output.status.success());
                // Страница A8 — допустимый вход: gs молчит (жалоба — не тот вход).
                let said = [&output.stdout, &output.stderr]
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .join("");
                assert!(!said.contains("rror"), "{name}: gs жалуется: {said}");
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            let spent = spent.unwrap();
            eprintln!(
                "{name}, {dpi} dpi: свой {:.3} с, gs {:.3} с, отношение {ratio:.2}; \
                 image_work {} МиБ, image_bytes {} МиБ, работа {}, память {} МиБ",
                ours.as_secs_f64(),
                gs.as_secs_f64(),
                spent.image_work >> 20,
                spent.image_bytes >> 20,
                spent.work,
                spent.memory >> 20
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {dpi}"));
            }
        }
    }
    assert!(slow.is_empty(), "медленнее gs вдвое и больше: {slow:?}");
}
