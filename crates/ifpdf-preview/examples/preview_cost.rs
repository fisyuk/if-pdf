//! Замер З5 (бриф S1-21): время одного превью страницы при заданном k.
//!
//! `cargo run --release -p ifpdf-preview --example preview_cost -- <pdf> <страница> <dpi>
//!  <k>` — k: 4, 2 (предел памяти чуть ниже оценки k = 4) или 1 (без сглаживания).
//! Печатает `k`, размер и время превью, мс; пик памяти процесса снимает
//! `/usr/bin/time -l` снаружи (`docs/tasks/S1-21/method/z5.py`).

use std::process::ExitCode;
use std::time::Instant;

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_preview::{PreviewOptions, own_memory, preview};
use ifpdf_render::{Options, geometry};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, page, dpi, k] = args.as_slice() else {
        eprintln!("нужно: <pdf> <страница> <dpi> <k>");
        return ExitCode::from(2);
    };
    let (Ok(number), Ok(dpi), Ok(k)) =
        (page.parse::<usize>(), dpi.parse::<u32>(), k.parse::<u32>())
    else {
        eprintln!("страница, dpi и k — числа");
        return ExitCode::from(2);
    };
    let Ok(data) = std::fs::read(path) else {
        eprintln!("{path}: не читается");
        return ExitCode::from(2);
    };
    let Ok(doc) = Document::open(Bytes::from(data), &Limits::default()) else {
        eprintln!("файл не открылся");
        return ExitCode::from(1);
    };
    let Some(Ok(page)) = doc.page(number) else {
        eprintln!("страницы нет");
        return ExitCode::from(1);
    };
    let mut render = Options::new(dpi);
    let base = geometry(&page, &render).map(|g| g.value);
    let four = {
        let mut o = render.clone();
        o.dpi = 4 * dpi;
        geometry(&page, &o).map(|g| g.value)
    };
    if k == 2
        && let (Ok(base), Ok(four)) = (&base, &four)
    {
        // Чуть ниже оценки k = 4: четыре плоскости при 4 × dpi и память превью.
        render.limits.memory = 4 * u64::from(four.width) * u64::from(four.height)
            + own_memory(base.width, base.height, false)
            - 1;
    }
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent: false,
    };
    let started = Instant::now();
    match preview(&doc, &page, &o) {
        Ok(p) => {
            println!(
                "k={} size={}x{} ms={}",
                p.k,
                p.width,
                p.height,
                started.elapsed().as_millis()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("error={} ms={}", e.code(), started.elapsed().as_millis());
            ExitCode::from(1)
        }
    }
}
