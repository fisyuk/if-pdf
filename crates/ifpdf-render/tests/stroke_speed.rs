//! A8 обводки: скорость (бриф S1-24). Три тяжёлые синтетические страницы A4 при 300 и
//! 600 dpi: свой рендер (открытие, перепись, прогон, плоскости) против gs с рецептом
//! эталона (`tiffsep`, весь процесс). `#[ignore]`, release, по одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test stroke_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Время — лучшее из трёх прогонов. A8 не останавливает: медленнее gs вдвое и больше —
//! строка очереди с профилем; тест только печатает.

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Options, render};

const A4: &str = "0 0 595 842";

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

fn coord(rng: &mut Lcg, hi: f64) -> String {
    fmt((rng.unit() * hi * 100.0).round() / 100.0)
}

/// 10 000 ломаных из 3–6 отрезков: все стыки, толщины 0,5–4 pt, пунктир у половины.
fn joins_and_dashes() -> Vec<u8> {
    let mut rng = Lcg(0x5124_a801);
    let mut s = String::from("0 G ");
    let dashes = ["[]", "[3 2]", "[6 2 1 2]", "[0.5 1.5]", "[4]"];
    for _ in 0..10_000 {
        let (x, y) = (rng.unit() * 595.0, rng.unit() * 842.0);
        let _ = std::fmt::Write::write_fmt(
            &mut s,
            format_args!(
                "{} w {} J {} j {} 0 d {} {} m ",
                fmt(0.5 + (rng.unit() * 35.0).round() / 10.0),
                rng.below(3),
                rng.below(3),
                dashes[rng.below(5) as usize],
                fmt((x * 100.0).round() / 100.0),
                fmt((y * 100.0).round() / 100.0)
            ),
        );
        for _ in 0..3 + rng.below(4) {
            let dx = rng.unit() * 60.0 - 30.0;
            let dy = rng.unit() * 60.0 - 30.0;
            let _ = std::fmt::Write::write_fmt(
                &mut s,
                format_args!(
                    "{} {} l ",
                    fmt(((x + dx) * 100.0).round() / 100.0),
                    fmt(((y + dy) * 100.0).round() / 100.0)
                ),
            );
        }
        s.push_str(if rng.below(4) == 0 { "s " } else { "S " });
    }
    Pdf::new(A4, &s).bytes()
}

/// 10 000 тонких (`0 w`) линий и кривых.
fn thin_curves() -> Vec<u8> {
    let mut rng = Lcg(0x5124_a802);
    let mut s = String::from("0 G 0 w ");
    for k in 0..10_000 {
        let p: Vec<String> = (0..8)
            .map(|i| coord(&mut rng, if i % 2 == 0 { 595.0 } else { 842.0 }))
            .collect();
        if k % 2 == 0 {
            s.push_str(&format!(
                "{} {} m {} {} {} {} {} {} c S ",
                p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]
            ));
        } else {
            s.push_str(&format!("{} {} m {} {} l S ", p[0], p[1], p[2], p[3]));
        }
    }
    Pdf::new(A4, &s).bytes()
}

/// 1 000 широких кривых (`20–60 w`, `1 J 1 j`) под обтравкой — круг из четырёх кривых и
/// многоугольник.
fn wide_curves_clipped() -> Vec<u8> {
    let mut rng = Lcg(0x5124_a803);
    let mut s = String::from(
        "0 G 297 100 m 462 100 595 233 595 421 c 595 609 462 742 297 742 c 132 742 0 609 0 \
         421 c 0 233 132 100 297 100 c h W n 50 50 m 545 80 l 500 800 l 80 760 l 300 420 l h \
         W* n 1 J 1 j ",
    );
    for _ in 0..1_000 {
        let p: Vec<String> = (0..8)
            .map(|i| coord(&mut rng, if i % 2 == 0 { 595.0 } else { 842.0 }))
            .collect();
        s.push_str(&format!(
            "{} w {} {} m {} {} {} {} {} {} c S ",
            fmt(20.0 + (rng.unit() * 400.0).round() / 10.0),
            p[0],
            p[1],
            p[2],
            p[3],
            p[4],
            p[5],
            p[6],
            p[7]
        ));
    }
    Pdf::new(A4, &s).bytes()
}

#[test]
#[ignore]
fn heavy_stroke_pages_against_gs() {
    if !gs_ready("heavy_stroke_pages_against_gs") {
        return;
    }
    let dir = Temp::new("stroke-speed");
    let pages = [
        ("10 000 обводок со стыками и пунктиром", joins_and_dashes()),
        ("10 000 тонких линий с кривыми", thin_curves()),
        ("1 000 широких кривых под обтравкой", wide_curves_clipped()),
    ];
    for (k, (name, bytes)) in pages.iter().enumerate() {
        let path = dir.0.join(format!("{k}.pdf"));
        std::fs::write(&path, bytes).unwrap();
        for dpi in [300, 600] {
            let mut spent = None;
            let ours = best(|| {
                let doc = open(bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(dpi)).unwrap();
                spent = Some(r.spent);
            });
            let out = dir.0.join(format!("{k}-{dpi}"));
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
            let spent = spent.unwrap();
            eprintln!(
                "{name}, {dpi} dpi: свой {:.3} с, gs {:.3} с, отношение {:.2}; отрезков {}, рёбер \
                 кусков {}, пикселей тонких {}, работа {}",
                ours.as_secs_f64(),
                gs.as_secs_f64(),
                ours.as_secs_f64() / gs.as_secs_f64(),
                spent.stroke_segments,
                spent.stroke_edges,
                spent.stroke_thin_pixels,
                spent.work
            );
        }
    }
}
