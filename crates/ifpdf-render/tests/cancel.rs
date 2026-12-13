//! The cancel of a render (brief S1-174, T3, T4): another thread sets the flag of
//! `Options::cancel` 50 ms after the start, and the render returns `render.cancelled` within 5 s
//! of it. A watchdog of 60 s turns a hang into a failure of the test.

mod common;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{Pdf, open, stream};
use ifpdf_host::Cancel;
use ifpdf_render::Options;

/// The page `ops`: a form of 16384 no-paint operators (`q Q` pairs) drawn 4096 times, 2^26
/// counted operators.
fn ops() -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 612 792", &"/F Do\n".repeat(4096));
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 612 792]",
        "q Q\n".repeat(8192).as_bytes(),
    )];
    pdf.bytes()
}

/// The page `fills`: 2,000 full-page fills of changing colour.
fn fills() -> Vec<u8> {
    let content: String = (0..2000)
        .map(|i| {
            let c = (i % 100) as f64 / 100.0;
            format!("{c:.2} {:.2} 0.3 0.1 k 0 0 612 792 re f\n", 1.0 - c)
        })
        .collect();
    Pdf::new("0 0 612 792", &content).bytes()
}

/// Renders page 1 of `bytes` on another thread, sets the flag at 50 ms and returns the error code
/// and the time from the flag to the return.
fn cancel_at_50ms(bytes: Vec<u8>, mut options: Options) -> (Result<(), &'static str>, Duration) {
    let cancel = Cancel::new();
    options.cancel = cancel.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let result = ifpdf_render::render(&doc, &page, &options)
            .map(|_| ())
            .map_err(|e| e.code());
        let _ = sender.send((result, Instant::now()));
    });
    std::thread::sleep(Duration::from_millis(50));
    let set = Instant::now();
    cancel.cancel();
    let (result, done) = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("watchdog: the render did not return within 60 s of the cancel");
    (result, done.saturating_duration_since(set))
}

/// T3: a missing interpreter poll or a missing boundary rule runs the 2^26 operators to the end
/// (tens of seconds in debug).
#[test]
fn cancel_ops_page_renders() {
    let (result, took) = cancel_at_50ms(ops(), Options::new(72));
    assert_eq!(result, Err("render.cancelled"));
    assert!(
        took <= Duration::from_secs(5),
        "returned {took:?} after the cancel"
    );
}

/// T4: the band pipeline on four threads stops without a hang: phase A does not wait for window
/// space forever and no band thread waits forever. The unpolled band replay is caught without
/// timing by the unit test `handed_windows_are_not_replayed_after_cancel` of `list.rs`.
#[test]
fn cancel_band_pipeline_four_threads() {
    let mut options = Options::new(300);
    options.threads = 4;
    let (result, took) = cancel_at_50ms(fills(), options);
    assert_eq!(result, Err("render.cancelled"));
    assert!(
        took <= Duration::from_secs(5),
        "returned {took:?} after the cancel"
    );
}
