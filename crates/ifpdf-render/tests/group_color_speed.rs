//! A8 S1-29 (бриф): свой рендер против gs (`tiffsep`, весь процесс) на страницах A4 при
//! 300 dpi — 10 000 заливок Separation `/Black` и 1 000 заливок `/All` в группе страницы
//! `/CS /DeviceRGB`. `#[ignore]`, release, по одному; gs — по одному процессу:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test group_color_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Время — лучшее из трёх прогонов; ключи gs — как `transparency_speed.rs` (S1-20).
//! Медленнее gs вдвое и больше — отказ теста.

mod common;
// Общий построитель A3: часть его нужна только `group_color.rs`.
#[allow(dead_code)]
#[path = "group_color/scene.rs"]
mod scene;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Options, render};
use scene::{Doc, SPOT_REG};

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

/// A4 в pt.
const W: u32 = 595;
const H: u32 = 842;

/// Страница A4 с группой `/CS /DeviceRGB`: `n` заливок пространства `space` случайных
/// прямоугольников и тонов.
fn page(space: &'static str, n: usize, seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut doc = Doc::new();
    doc.cs("SpA");
    let cs = doc.cs(space);
    let mut content = format!("{SPOT_REG}\n{cs}\n");
    for _ in 0..n {
        let (x, y) = (rng.unit() * 560.0, rng.unit() * 800.0);
        let (w, h) = (5.0 + rng.unit() * 60.0, 5.0 + rng.unit() * 60.0);
        content.push_str(&format!(
            "{:.3} scn {x:.2} {y:.2} {w:.2} {h:.2} re f\n",
            rng.unit()
        ));
    }
    doc.finish(
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        &content,
        W,
        H,
    )
}

fn pages() -> [(&'static str, Vec<u8>); 2] {
    [
        (
            "10 000 заливок Separation /Black в группе RGB",
            page("SepKg", 10_000, 0x5129_a801),
        ),
        (
            "1 000 заливок /All в группе RGB",
            page("AllM", 1_000, 0x5129_a802),
        ),
    ]
}

#[test]
#[ignore]
fn group_color_against_gs() {
    if !gs_ready("group_color_against_gs") {
        return;
    }
    let dir = Temp::new("group-color-speed");
    let dpi = 300;
    let mut slow = Vec::new();
    for (k, (name, bytes)) in pages().into_iter().enumerate() {
        let path = dir.0.join(format!("p{k}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        let mut work = 0;
        let ours = best(|| {
            let doc = open(&bytes);
            let page = doc.page(1).unwrap().unwrap();
            let r = render(&doc, &page, &Options::new(dpi)).unwrap();
            work = r.spent.work;
        });
        let out = dir.0.join(format!("p{k}"));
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
            slow.push(name);
        }
    }
    assert!(slow.is_empty(), "медленнее gs вдвое и больше: {slow:?}");
}
