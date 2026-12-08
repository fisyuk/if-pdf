//! Measurement Z5 (brief S1-21): the time of one page preview at a given k.
//!
//! `cargo run --release -p ifpdf-preview --example preview_cost -- <pdf> <page> <dpi> <k>` — k: 4,
//! 2 (the memory limit a little below the estimate of k = 4) or 1 (no antialiasing). Prints `k`,
//! the size and the time of the preview, ms; the peak memory of the process is taken by
//! `/usr/bin/time -l` from outside (`docs/tasks/S1-21/method/z5.py`).

use std::process::ExitCode;
use std::time::Instant;

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_preview::{PreviewOptions, own_memory, preview};
use ifpdf_render::{Options, geometry};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, page, dpi, k] = args.as_slice() else {
        eprintln!("required: <pdf> <page> <dpi> <k>");
        return ExitCode::from(2);
    };
    let (Ok(number), Ok(dpi), Ok(k)) =
        (page.parse::<usize>(), dpi.parse::<u32>(), k.parse::<u32>())
    else {
        eprintln!("page, dpi and k are numbers");
        return ExitCode::from(2);
    };
    let Ok(data) = std::fs::read(path) else {
        eprintln!("{path}: not readable");
        return ExitCode::from(2);
    };
    let Ok(doc) = Document::open(Bytes::from(data), &Limits::default()) else {
        eprintln!("the file did not open");
        return ExitCode::from(1);
    };
    let Some(Ok(page)) = doc.page(number) else {
        eprintln!("there is no such page");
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
        // A little below the estimate of k = 4: four planes at 4 × dpi and the preview memory.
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
