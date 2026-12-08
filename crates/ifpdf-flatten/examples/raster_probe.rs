//! Measurements of step 0 of landing P1b of S1-59 (brief, 'P1b', step 0).
//!
//! `cargo run --release -p ifpdf-flatten --example raster_probe -- grid` — (1), (2): an image W ×
//! H, 8 bits, DeviceCMYK and DeviceN (Cyan Magenta Yellow Black and two spot colourants, alternate
//! — a type 4 function), on a page with MediaBox [10.5 20.25 110.8 70.95] (sides 100.3 × 50.7) and
//! `/UserUnit` 1 and 2, placed by the `cm` matrix of two forms (T18): `A` — one `W·72/(dpi·U) 0 0
//! H·72/(dpi·U) x0 y0 cm`; `B` — `s 0 0 s x0 y0 cm W 0 0 H 0 0 cm`, s = 72/(dpi·U). Render in page
//! space (`Options::page_space`) at the same dpi; a row: dpi, space, form, U, W × H, pixels where
//! the plate ≠ the sample.
//!
//! `… -- corpus <file> <page from 1> <dpi>` — (3): `render_rows` render in page space, Flate by
//! bands with the PNG Up predictor and without; a row: W × H, plates, the render time with
//! compression (ms), bytes with the predictor, bytes without. Peak memory — `/usr/bin/time -l`;
//! `PROBE_MEMORY=<bytes>` — the render memory limit instead of `Limits::for_dpi`;
//! `PROBE_PASS_ROWS=<rows>` — rows per render pass.
//!
//! `… -- sizes <file>` — page sides in pt with `/UserUnit`: a row `page from 1, w, h`.
//!
//! `… -- check <file> <page from 1> <dpi>` — checks (a) and (b) on the corpus: flattening of the
//! document, writing and reopening; the plates of the page (flattening render: page space, without
//! annotations, profiles with `cmyk` = P) of the source and of the output; a row: whether the page
//! was flattened, whether the names are equal, pixels with a sample divergence, the largest
//! divergence of the equivalent (frac), whether the output page is transparent by `detect`.
//!
//! `… -- flatten <file> <dpi> [page from 1]` — flattening of the document
//! (`ifpdf_flatten::flatten`, the profiles of the built-in set, `max_channels` 32, the page in
//! `force`) and writing with `strip_unreachable`; a row: flattened pages, the largest raster W × H,
//! bytes of compressed rasters, bytes of the output, ms. Peak memory — `/usr/bin/time -l` (the
//! coordinator's ruling on step 0 of P1b, check (b)). `PROBE_OUT=<file>` — write the output (report
//! (g)).
//!
//! `… -- composite <file> <page from 1> <dpi>` — (v) on the corpus, report: flattening, as for
//! `check`; a render of the source page and of the output with `unavailable` = all the page's spot
//! colourants (names — the plates of the source render), CMYK plates (255 — full colourant) → Lab
//! D50 through P (`ifpdf_color::Link`, relative colorimetric intent with BPC — as for the engine's
//! links), ΔE00 (CIEDE2000) at every point; a row: whether the page was flattened, W × H, spot
//! colourants, points, the mean, p99 (by a histogram with step 0.01), the share of points with ΔE00
//! > 5, the largest, the mean plate samples C/M/Y/K of the source > the output.
//!
//! `… -- form <file> <dpi>` — P4, K3: flatten the whole file with `Annotations::Render`, write with
//! `strip_unreachable` (to `PROBE_OUT` when set), reopen. One line: flattened pages, widgets
//! painted, nodes taken out of the field tree, `/AcroForm` before and after, violations (i)–(iv) of
//! K3 and the column of fields kept only by kids in no `/Annots`; or the error code, object and
//! cause.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::process::ExitCode;
use std::time::Instant;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ifpdf_cos::testing::{document, stream_object};
use ifpdf_model::{Bytes, Document};
use ifpdf_render::{Options, Plates, Samples, render, render_rows};

const DPIS: [u32; 9] = [72, 150, 254, 300, 600, 720, 1200, 2400, 2540];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("grid") => grid(),
        Some("corpus") if args.len() == 4 => corpus(&args[1], &args[2], &args[3]),
        Some("sizes") if args.len() == 2 => sizes(&args[1]),
        Some("check") if args.len() == 4 => check(&args[1], &args[2], &args[3]),
        Some("composite") if args.len() == 4 => composite(&args[1], &args[2], &args[3]),
        Some("form") if args.len() == 3 => form(&args[1], &args[2]),
        Some("flatten") if args.len() == 3 || args.len() == 4 => {
            flatten(&args[1], &args[2], args.get(3).map(String::as_str))
        }
        _ => {
            eprintln!(
                "raster_probe grid | corpus <file> <page> <dpi> | sizes <file> | \
                 check | composite <file> <page> <dpi> | flatten <file> <dpi> [page] | \
                 form <file> <dpi>"
            );
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// Sample of channel c at pixel (x, y): shuffled values, all 256 occur.
fn sample(x: u32, y: u32, c: u32) -> u8 {
    let v = x
        .wrapping_mul(2_654_435_761)
        .wrapping_add(y.wrapping_mul(40_503))
        .wrapping_add(c.wrapping_mul(97));
    (v ^ (v >> 13) ^ (v >> 21)) as u8
}

fn grid() {
    let (x0, y0, w, h) = (10.5f64, 20.25f64, 100.3f64, 50.7f64);
    for dpi in DPIS {
        for unit in [1.0f64, 2.0] {
            // As the render in page space: the side is `f32`, rounded up, an almost-integer is an
            // integer.
            let side = |v: f64| {
                let v = f64::from(v as f32) * unit * f64::from(dpi) / 72.0;
                if (v - v.round()).abs() <= v * 1e-6 {
                    v.round()
                } else {
                    v.ceil()
                }
            };
            let (width, height) = (side(w) as u32, side(h) as u32);
            for (space, n) in [("cmyk", 4u32), ("devicen", 6)] {
                let mut data = Vec::with_capacity((width * height * n) as usize);
                for y in 0..height {
                    for x in 0..width {
                        for c in 0..n {
                            data.push(sample(x, y, c));
                        }
                    }
                }
                let s = 72.0 / (f64::from(dpi) * unit);
                for form in ["A", "B"] {
                    let content = match form {
                        "A" => format!(
                            "q {} 0 0 {} {x0} {y0} cm /Im0 Do Q",
                            f64::from(width) * s,
                            f64::from(height) * s
                        ),
                        _ => format!(
                            "q {s} 0 0 {s} {x0} {y0} cm {width} 0 0 {height} 0 0 cm /Im0 Do Q"
                        ),
                    };
                    let objects = vec![
                        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
                        format!(
                            "<< /Type /Page /Parent 2 0 R /MediaBox [{x0} {y0} {} {}] /UserUnit {unit} \
                             /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >>",
                            x0 + w,
                            y0 + h
                        )
                        .into_bytes(),
                        stream_object(content.as_bytes(), ""),
                        stream_object(
                            &data,
                            &format!(
                                "/Type /XObject /Subtype /Image /Width {width} /Height {height} \
                                 /BitsPerComponent 8 /ColorSpace {}",
                                if n == 4 { "/DeviceCMYK" } else { "6 0 R" }
                            ),
                        ),
                        b"[/DeviceN [/Cyan /Magenta /Yellow /Black /SpotA /SpotB] /DeviceCMYK 7 0 R]"
                            .to_vec(),
                        stream_object(
                            b"{ pop pop }",
                            "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                        ),
                    ];
                    let doc = Document::open(
                        Bytes::from(document(&objects)),
                        &ifpdf_model::Limits::default(),
                    )
                    .expect("synthetic");
                    let page = doc.page(1).expect("page").expect("is readable");
                    let mut options = Options::new(dpi);
                    options.page_space = true;
                    let plates = match render(&doc, &page, &options) {
                        Ok(r) => r.plates,
                        Err(e) => {
                            println!(
                                "{dpi}\t{space}\t{form}\t{unit}\t{width}x{height}\trefusal {e}"
                            );
                            continue;
                        }
                    };
                    let bad = mismatches(&plates, width, height, n);
                    println!(
                        "{dpi}\t{space}\t{form}\t{unit}\t{width}x{height}\t{}x{}\tplanes={}\tbad={bad}",
                        plates.width,
                        plates.height,
                        plates.planes.len()
                    );
                }
            }
        }
    }
}

fn mismatches(plates: &Plates, width: u32, height: u32, n: u32) -> u64 {
    if plates.width != width || plates.height != height || plates.planes.len() != n as usize {
        return u64::MAX;
    }
    let mut bad = 0;
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) as usize;
            if (0..n).any(|c| match &plates.planes[c as usize].samples {
                Samples::U8(v) => v[i] != sample(x, y, c),
                Samples::U16(_) => true,
            }) {
                bad += 1;
            }
        }
    }
    bad
}

fn corpus(path: &str, page: &str, dpi: &str) {
    let bytes = std::fs::read(path).expect("file");
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("opening");
    let number: usize = page.parse().expect("page");
    let dpi: u32 = dpi.parse().expect("dpi");
    let page = doc.page(number).expect("page").expect("is readable");
    let mut options = Options::new(dpi);
    options.page_space = true;
    options.annotations = false;
    // Render memory limit, bytes (`PROBE_MEMORY`; without it — `Limits::for_dpi`).
    if let Some(memory) = std::env::var("PROBE_MEMORY")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        options.limits.memory = memory;
    }
    // Rows per render pass (`PROBE_PASS_ROWS`; without it — by the plan from `limits.memory`).
    if let Some(rows) = std::env::var("PROBE_PASS_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        options.pass_rows = rows;
    }
    let start = Instant::now();
    let mut with = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut without = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut previous: Vec<u8> = Vec::new();
    let mut head = (0, 0, 0);
    let result = render_rows(&doc, &page, &options, &mut |_, plates| {
        let n = plates.planes.len();
        let w = plates.width as usize;
        head = (plates.width, plates.height, n);
        if previous.len() != w * n {
            previous = vec![0; w * n];
        }
        let rows = plates.planes.first().map_or(0, |p| p.samples.len()) / w.max(1);
        let mut line = vec![0u8; w * n];
        let mut up = vec![0u8; w * n + 1];
        for y in 0..rows {
            for (c, plane) in plates.planes.iter().enumerate() {
                if let Samples::U8(v) = &plane.samples {
                    for x in 0..w {
                        line[x * n + c] = v[y * w + x];
                    }
                }
            }
            without.write_all(&line).expect("flate");
            up[0] = 2;
            for i in 0..line.len() {
                up[i + 1] = line[i].wrapping_sub(previous[i]);
            }
            with.write_all(&up).expect("flate");
            std::mem::swap(&mut previous, &mut line);
        }
        Ok(())
    });
    let elapsed = start.elapsed().as_millis();
    match result {
        Ok(rendered) => println!(
            "{}x{}\tplanes={}\tms={elapsed}\tpred={}\traw={}",
            rendered.plates.width,
            rendered.plates.height,
            head.2,
            with.finish().expect("flate").len(),
            without.finish().expect("flate").len()
        ),
        Err(e) => println!("error\t{e}"),
    }
}

fn open(path: &str) -> Document {
    let bytes = std::fs::read(path).expect("file");
    Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("opening")
}

fn sizes(path: &str) {
    let doc = open(path);
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let media = page.media_box();
        let unit = page.user_unit();
        println!(
            "{number}\t{}\t{}",
            (media.right - media.left) * unit,
            (media.top - media.bottom) * unit
        );
    }
}

fn params(dpi: &str, page: Option<&str>) -> (ifpdf_flatten::Flatten, ifpdf_flatten::Limits) {
    let builtin = ifpdf_render::Profiles::default();
    let bytes = builtin.bytes();
    let params = ifpdf_flatten::Flatten {
        dpi: dpi.parse().expect("dpi"),
        color: ifpdf_flatten::Color {
            gray: std::sync::Arc::from(bytes.gray),
            rgb: std::sync::Arc::from(bytes.rgb),
            output: std::sync::Arc::from(bytes.output),
        },
        // P2: `PROBE_RENDER` — `Annotations::Render` (the P2 corpus check).
        annotations: if std::env::var_os("PROBE_RENDER").is_some() {
            ifpdf_flatten::Annotations::Render
        } else {
            ifpdf_flatten::Annotations::Keep
        },
        unavailable: Vec::new(),
        force: page
            .map(|p| p.parse::<u32>().expect("page") - 1)
            .into_iter()
            .collect(),
        max_channels: 32,
    };
    let limits = ifpdf_flatten::Limits {
        content: ifpdf_content::Limits::default(),
        walk: 1 << 24,
        bytes: u64::MAX,
        pixels: u64::MAX,
    };
    (params, limits)
}

fn sweep(params: &ifpdf_flatten::Flatten) -> Options {
    let mut options = Options::new(params.dpi);
    options.page_space = true;
    options.annotations = params.annotations == ifpdf_flatten::Annotations::Render;
    options.profiles = ifpdf_render::Profiles::new(
        params.color.gray.clone(),
        params.color.rgb.clone(),
        params.color.output.clone(),
        params.color.output.clone(),
    );
    options
}

fn check(path: &str, page: &str, dpi: &str) {
    let source = open(path);
    let mut doc = open(path);
    let (params, limits) = params(dpi, None);
    let number: usize = page.parse().expect("page");
    let report = match ifpdf_flatten::flatten(&mut doc, &params, &limits) {
        Ok(report) => report,
        Err(error) => {
            println!("error\t{error}");
            return;
        }
    };
    let saved = doc
        .save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("writing");
    let output = Document::open(saved.bytes, &ifpdf_model::Limits::default()).expect("output");
    let options = sweep(&params);
    let plates = |doc: &Document| {
        let page = doc.page(number).expect("page").expect("is readable");
        render(doc, &page, &options).map(|r| r.plates)
    };
    let (before, after) = match (plates(&source), plates(&output)) {
        (Ok(b), Ok(a)) => (b, a),
        (b, a) => {
            println!("render\t{:?}\t{:?}", b.err(), a.err());
            return;
        }
    };
    let flattened = report.pages.iter().any(|p| p.page as usize + 1 == number);
    let names = before
        .planes
        .iter()
        .map(|p| &p.name)
        .eq(after.planes.iter().map(|p| &p.name));
    let mut bad = 0u64;
    let mut eq = 0u16;
    if names && before.width == after.width && before.height == after.height {
        let n = (before.width as usize) * (before.height as usize);
        for i in 0..n {
            if before.planes.iter().zip(&after.planes).any(|(b, a)| {
                match (&b.samples, &a.samples) {
                    (Samples::U8(b), Samples::U8(a)) => b[i] != a[i],
                    _ => true,
                }
            }) {
                bad += 1;
            }
        }
        for (b, a) in before.planes.iter().zip(&after.planes) {
            if let (Some(b), Some(a)) = (b.equivalent, a.equivalent) {
                for (x, y) in b.iter().zip(a) {
                    eq = eq.max(x.abs_diff(y));
                }
            }
        }
    } else {
        bad = u64::MAX;
    }
    let detection = ifpdf_flatten::detect(&output, (number - 1) as u32, &limits);
    let detected = detection.as_ref().map(|d| d.transparent());
    // P2, 'no double printing': drawn annotations on the flattened output page.
    let drawn = detection
        .as_ref()
        .map(|d| d.annotations.iter().filter(|a| a.drawn).count());
    let removed: usize = report
        .pages
        .iter()
        .map(|p| p.rendered_annotations.len() + p.rendered_popups.len())
        .sum();
    println!(
        "flat={flattened}\tnames={names}\t{}x{}x{}\tbad={bad}\teq={eq}\ttransparent={detected:?}\t\
         drawn={drawn:?}\trendered={removed}",
        after.width,
        after.height,
        after.planes.len()
    );
}

const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// ΔE00 (CIEDE2000; G. Sharma, W. Wu, E. N. Dalal, 'The CIEDE2000 color-difference formula:
/// implementation notes…', Color Res. Appl. 30 (2005), formulas (1)–(22)).
fn de2000(x: [f64; 3], y: [f64; 3]) -> f64 {
    let p7 = |c: f64| c.powi(7) / (c.powi(7) + 25f64.powi(7));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            b.atan2(a).to_degrees().rem_euclid(360.0)
        }
    };
    let cbar = (x[1].hypot(x[2]) + y[1].hypot(y[2])) / 2.0;
    let g = 0.5 * (1.0 - p7(cbar).sqrt());
    let (a1, a2) = ((1.0 + g) * x[1], (1.0 + g) * y[1]);
    let (c1, c2) = (a1.hypot(x[2]), a2.hypot(y[2]));
    let (h1, h2) = (hue(x[2], a1), hue(y[2], a2));
    let dl = y[0] - x[0];
    let dc = c2 - c1;
    let dh = if c1 * c2 == 0.0 {
        0.0
    } else if h2 - h1 > 180.0 {
        h2 - h1 - 360.0
    } else if h2 - h1 < -180.0 {
        h2 - h1 + 360.0
    } else {
        h2 - h1
    };
    let dhh = 2.0 * (c1 * c2).sqrt() * (dh / 2.0).to_radians().sin();
    let lbar = (x[0] + y[0]) / 2.0;
    let cbarp = (c1 + c2) / 2.0;
    let hbar = if c1 * c2 == 0.0 {
        h1 + h2
    } else if (h1 - h2).abs() <= 180.0 {
        (h1 + h2) / 2.0
    } else if h1 + h2 < 360.0 {
        (h1 + h2 + 360.0) / 2.0
    } else {
        (h1 + h2 - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hbar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hbar).to_radians().cos()
        + 0.32 * (3.0 * hbar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hbar - 63.0).to_radians().cos();
    let theta = 30.0 * (-((hbar - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * p7(cbarp).sqrt();
    let sl = 1.0 + 0.015 * (lbar - 50.0).powi(2) / (20.0 + (lbar - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbarp;
    let sh = 1.0 + 0.015 * cbarp * t;
    let rt = -(2.0 * theta).to_radians().sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh))
        .sqrt()
}

fn composite(path: &str, page: &str, dpi: &str) {
    // Pairs 1, 25 and 17 of Table 1 of Sharma et al. (2005): ΔE00 2.0425, 2.0373 and 27.1492.
    for (x, y, want) in [
        ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
        (
            [22.7233, 20.0904, -46.6940],
            [23.0331, 14.9730, -42.5619],
            2.0373,
        ),
        ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
    ] {
        assert!((de2000(x, y) - want).abs() < 1e-4, "ΔE00 {x:?} {y:?}");
    }
    let source = open(path);
    let mut doc = open(path);
    let (params, limits) = params(dpi, None);
    let number: usize = page.parse().expect("page");
    let report = match ifpdf_flatten::flatten(&mut doc, &params, &limits) {
        Ok(report) => report,
        Err(error) => {
            println!("error\t{error}");
            return;
        }
    };
    let saved = doc
        .save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("writing");
    let output = Document::open(saved.bytes, &ifpdf_model::Limits::default()).expect("output");
    let flattened = report.pages.iter().any(|p| p.page as usize + 1 == number);
    let mut options = sweep(&params);
    let plates = |doc: &Document, options: &Options| {
        let page = doc.page(number).expect("page").expect("is readable");
        render(doc, &page, options).map(|r| r.plates)
    };
    let spots: Vec<Vec<u8>> = match plates(&source, &options) {
        Ok(p) => p
            .planes
            .iter()
            .map(|p| p.name.as_bytes().to_vec())
            .filter(|n| !PROCESS.contains(&n.as_slice()))
            .collect(),
        Err(e) => {
            println!("render\t{e}");
            return;
        }
    };
    options.unavailable = spots.clone();
    let (before, after) = match (plates(&source, &options), plates(&output, &options)) {
        (Ok(b), Ok(a)) => (b, a),
        (b, a) => {
            println!("render\t{:?}\t{:?}", b.err(), a.err());
            return;
        }
    };
    let cmyk = |plates: &Plates| -> Option<Vec<Vec<u8>>> {
        PROCESS
            .iter()
            .map(|name| {
                plates
                    .planes
                    .iter()
                    .find(|p| p.name.as_bytes() == *name)
                    .and_then(|p| match &p.samples {
                        Samples::U8(v) => Some(v.to_vec()),
                        Samples::U16(_) => None,
                    })
            })
            .collect()
    };
    let (Some(b), Some(a)) = (cmyk(&before), cmyk(&after)) else {
        println!("planes\tno 8-bit CMYK plates");
        return;
    };
    if before.width != after.width || before.height != after.height {
        println!(
            "size\t{}x{} {}x{}",
            before.width, before.height, after.width, after.height
        );
        return;
    }
    let p = ifpdf_color::Space::from_bytes(params.color.output.clone()).expect("P");
    let link = ifpdf_color::Link::new(
        &p,
        &ifpdf_color::Space::lab(),
        ifpdf_color::Intent::RelativeColorimetric,
    )
    .expect("link P → Lab");
    let lab = |u: &[u16]| {
        [
            f64::from(u[0]) * 100.0 / 65535.0,
            f64::from(u[1]) * 255.0 / 65535.0 - 128.0,
            f64::from(u[2]) * 255.0 / 65535.0 - 128.0,
        ]
    };
    let (w, h) = (before.width as usize, before.height as usize);
    let mut histogram = vec![0u64; 10_001];
    let (mut sum, mut max, mut over) = (0f64, 0f64, 0u64);
    let (mut ib, mut ia) = (Vec::new(), Vec::new());
    for y in 0..h {
        ib.clear();
        ia.clear();
        for x in 0..w {
            let i = y * w + x;
            if (0..4).all(|c| b[c][i] == a[c][i]) {
                histogram[0] += 1;
                continue;
            }
            for c in 0..4 {
                ib.push(u16::from(b[c][i]) * 257);
                ia.push(u16::from(a[c][i]) * 257);
            }
        }
        if ib.is_empty() {
            continue;
        }
        let mut ob = vec![0u16; ib.len() / 4 * 3];
        let mut oa = vec![0u16; ia.len() / 4 * 3];
        link.apply(&ib, &mut ob).expect("conversion");
        link.apply(&ia, &mut oa).expect("conversion");
        for (lb, la) in ob.as_chunks::<3>().0.iter().zip(oa.as_chunks::<3>().0) {
            let de = de2000(lab(lb), lab(la));
            sum += de;
            max = max.max(de);
            if de > 5.0 {
                over += 1;
            }
            histogram[((de * 100.0).round() as usize).min(10_000)] += 1;
        }
    }
    let total = (w * h) as u64;
    let rank = total - total / 100;
    let mut seen = 0u64;
    let mut p99 = 0.0;
    for (bin, count) in histogram.iter().enumerate() {
        seen += count;
        if seen >= rank {
            p99 = bin as f64 / 100.0;
            break;
        }
    }
    // Mean plate samples C, M, Y, K of the source and the output — for analysing large ΔE00.
    let means = |planes: &[Vec<u8>]| {
        planes
            .iter()
            .map(|p| {
                format!(
                    "{:.1}",
                    p.iter().map(|&v| u64::from(v)).sum::<u64>() as f64 / total as f64
                )
            })
            .collect::<Vec<_>>()
            .join("/")
    };
    println!(
        "flat={flattened}\t{w}x{h}\tspots={}\tpx={total}\tmean={:.4}\tp99={p99:.2}\tgt5={:.6}\tmax={max:.2}\tcmyk={}>{}",
        spots.len(),
        sum / total as f64,
        over as f64 / total as f64,
        means(&b),
        means(&a)
    );
}

fn flatten(path: &str, dpi: &str, page: Option<&str>) {
    let mut doc = open(path);
    let (params, limits) = params(dpi, page);
    let start = Instant::now();
    match ifpdf_flatten::flatten(&mut doc, &params, &limits) {
        Ok(report) => {
            let saved = doc
                .save(&ifpdf_model::SaveOptions {
                    strip_unreachable: true,
                    ..ifpdf_model::SaveOptions::default()
                })
                .expect("writing");
            if let Ok(out) = std::env::var("PROBE_OUT") {
                std::fs::write(out, &saved.bytes[..]).expect("writing the output");
            }
            let largest = report
                .pages
                .iter()
                .max_by_key(|p| u64::from(p.width) * u64::from(p.height))
                .map_or((0, 0, 0), |p| (p.width, p.height, 4 + p.spots.len()));
            println!(
                "pages={}\t{}x{}x{}\traster={}\tout={}\tms={}",
                report.pages.len(),
                largest.0,
                largest.1,
                largest.2,
                report.pages.iter().map(|p| p.bytes).sum::<u64>(),
                saved.bytes.len(),
                start.elapsed().as_millis()
            );
        }
        Err(error) => println!("error\t{error}"),
    }
}

/// Value of object `id` (a stream: its dictionary).
fn value_of(doc: &Document, id: ifpdf_model::ObjId) -> Option<ifpdf_model::Object> {
    match &doc.get(id).ok()??.body {
        ifpdf_model::Body::Object(object) => Some(object.clone()),
        ifpdf_model::Body::Stream(stream) => Some(ifpdf_model::Object::Dict(stream.dict.clone())),
    }
}

/// An array, direct or by reference.
fn array_of(
    doc: &Document,
    object: Option<&ifpdf_model::Object>,
) -> Option<Vec<ifpdf_model::Object>> {
    match object? {
        ifpdf_model::Object::Array(items) => Some(items.clone()),
        ifpdf_model::Object::Ref(id) => match value_of(doc, *id)? {
            ifpdf_model::Object::Array(items) => Some(items),
            _ => None,
        },
        _ => None,
    }
}

/// The form field tree of `doc`, walked from `/Fields` along `/Kids`, each object once:
/// node → `/Kids` references (`None`: no array); top-level references of `/Fields`.
type Tree = (
    BTreeMap<ifpdf_model::ObjId, Option<Vec<ifpdf_model::ObjId>>>,
    Vec<ifpdf_model::ObjId>,
);

fn field_tree(doc: &Document) -> Tree {
    let mut nodes = BTreeMap::new();
    let refs = |items: Vec<ifpdf_model::Object>| -> Vec<ifpdf_model::ObjId> {
        items
            .iter()
            .filter_map(ifpdf_model::Object::as_ref_id)
            .collect()
    };
    let form = match doc.catalog().get(b"AcroForm") {
        Some(ifpdf_model::Object::Ref(id)) => value_of(doc, *id),
        other => other.cloned(),
    };
    let Some(ifpdf_model::Object::Dict(form)) = form else {
        return (nodes, Vec::new());
    };
    let top = array_of(doc, form.get(b"Fields"))
        .map(refs)
        .unwrap_or_default();
    let mut stack = top.clone();
    while let Some(node) = stack.pop() {
        if nodes.contains_key(&node) {
            continue;
        }
        let kids = match value_of(doc, node) {
            Some(ifpdf_model::Object::Dict(dict)) => array_of(doc, dict.get(b"Kids")).map(refs),
            _ => None,
        };
        stack.extend(kids.iter().flatten().copied());
        nodes.insert(node, kids);
    }
    (nodes, top)
}

/// References of all pages' `/Annots`.
fn annot_refs(doc: &Document) -> BTreeSet<ifpdf_model::ObjId> {
    let mut out = BTreeSet::new();
    for number in 1..=doc.page_count() {
        if let Some(Ok(page)) = doc.page(number)
            && let Some(items) = array_of(doc, page.dict().get(b"Annots"))
        {
            out.extend(items.iter().filter_map(ifpdf_model::Object::as_ref_id));
        }
    }
    out
}

fn is_widget(doc: &Document, id: ifpdf_model::ObjId) -> bool {
    matches!(value_of(doc, id), Some(ifpdf_model::Object::Dict(dict))
        if dict.get(b"Subtype").and_then(ifpdf_model::Object::as_name) == Some(&b"Widget"[..]))
}

fn form(path: &str, dpi: &str) {
    let source = open(path);
    let mut doc = open(path);
    let (mut params, limits) = params(dpi, None);
    params.annotations = ifpdf_flatten::Annotations::Render;
    let report = match ifpdf_flatten::flatten(&mut doc, &params, &limits) {
        Ok(report) => report,
        Err(error) => {
            let cause = error
                .pages
                .first()
                .map_or(error.text.as_str(), |(_, text)| text);
            let cause: String = cause.chars().take(160).collect();
            println!(
                "error\tcode={}\tobject={:?}\tpage={:?}\tcause={cause}",
                error.code,
                error.object.map(|id| id.num),
                error.pages.first().map(|(page, _)| page + 1)
            );
            return;
        }
    };
    let saved = doc
        .save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("save");
    if let Ok(out) = std::env::var("PROBE_OUT") {
        std::fs::write(out, &saved.bytes[..]).expect("write the output");
    }
    let output =
        Document::open(saved.bytes, &ifpdf_model::Limits::default()).expect("output opens");
    let painted = report
        .pages
        .iter()
        .flat_map(|page| page.rendered_annotations.iter())
        .filter(|at| {
            let Some(Ok(page)) = source.page(at.page as usize + 1) else {
                return false;
            };
            page.annotations().is_ok_and(|list| {
                list.value
                    .get(at.index)
                    .is_some_and(|a| a.subtype.as_bytes() == b"Widget")
            })
        })
        .count();
    let (before, top_before) = field_tree(&source);
    let (after, _) = field_tree(&output);
    let taken: BTreeSet<_> = report.fields.iter().copied().collect();
    let listed = annot_refs(&output);
    // (i) no taken-out widget in any `/Annots`.
    let i = listed.iter().filter(|id| taken.contains(id)).count();
    // (ii) widgets of the output's `/Annots` that were in the tree stay reachable.
    let ii = listed
        .iter()
        .filter(|id| before.contains_key(id) && !after.contains_key(id) && is_widget(&output, **id))
        .count();
    // (iii) no reachable node has a `/Kids` emptied, no taken-out node is reachable.
    let emptied = after
        .iter()
        .filter(|(id, kids)| {
            kids.as_ref().is_some_and(Vec::is_empty)
                && before
                    .get(id)
                    .is_some_and(|k| k.as_ref().is_some_and(|k| !k.is_empty()))
        })
        .count();
    let reach = after.keys().filter(|id| taken.contains(id)).count();
    // Column: fields that lost a kid and are kept only by kids in no `/Annots`.
    let orphan = after
        .iter()
        .filter(|(id, kids)| {
            !taken.contains(id)
                && before
                    .get(id)
                    .is_some_and(|k| k.iter().flatten().any(|kid| taken.contains(kid)))
                && kids.iter().flatten().all(|kid| !listed.contains(kid))
        })
        .count();
    let acro = |doc: &Document| doc.catalog().get(b"AcroForm").is_some();
    // (iv) `/AcroForm` removed only when no node of its `/Fields` stays.
    let iv = usize::from(
        acro(&source) && !acro(&output) && top_before.iter().any(|id| !taken.contains(id)),
    );
    println!(
        "flat={}\twidgets={painted}\tfields={}\tacro={}>{}\tremoved={}\ti={i}\tii={ii}\t\
         iii_emptied={emptied}\tiii_reach={reach}\tiv={iv}\torphan={orphan}",
        report.pages.len(),
        taken.len(),
        acro(&source),
        acro(&output),
        report.acroform_removed
    );
}
