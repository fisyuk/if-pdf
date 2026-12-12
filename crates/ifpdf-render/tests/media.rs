//! Canvas (brief S1-78 P2a, items 2–3): the `Options::media` field. A canvas equal to the page box
//! gives the same plates as `Page`; `Paper` changes only entry 0 of the §24 warning; an invalid
//! canvas — `render.options`. The placement check against gs — K1 in `ifpdf/tests/geometry.rs`.

use ifpdf_cos::testing::{document, stream_object};
use ifpdf_model::{Bytes, Document};
use ifpdf_render::{Media, Options, Plates, geometry, render};

fn open(page: &str, content: &str) -> Document {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    Document::open(
        Bytes::from(document(&objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("the synthetics open")
}

fn plates(doc: &Document, options: &Options) -> Plates {
    let page = doc.page(1).expect("page").expect("the page is readable");
    render(doc, &page, options).expect("render").plates
}

fn with_media(dpi: u32, media: Media) -> Options {
    let mut options = Options::new(dpi);
    options.media = media;
    options
}

const CONTENT: &str = "0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 0 30 6 6 re f \
                       0 1 0 0 K 1.7 w 5.13 2 m 5.13 34 l 2 3.21 m 70 3.21 l S";

/// A canvas equal to the page box after `/Rotate` — no shift and no scale: the `Fixed` and `Fit`
/// plates equal the `Page` plates. The target media of `Page` has those sides in pt at any dpi and
/// the default matrix (brief S1-172 P2, D10a; diff review 2).
#[test]
fn canvas_equal_to_box_is_page() {
    for (page, size) in [
        ("/MediaBox [0 0 72 36] /Resources << >>", [72.0, 36.0]),
        (
            "/MediaBox [10 20 82 56] /Rotate 90 /Resources << >>",
            [36.0, 72.0],
        ),
    ] {
        let doc = open(page, CONTENT);
        for dpi in [72u32, 150] {
            let [width, height] = size;
            let base = plates(&doc, &Options::new(dpi));
            let first = doc.page(1).unwrap().unwrap();
            let read = geometry(&first, &Options::new(dpi)).expect("geometry");
            assert_eq!(
                read.value.media,
                Some(ifpdf_content::TargetMedia {
                    size,
                    device: read.value.default
                }),
                "{page}, {dpi} dpi"
            );
            for media in [Media::Fixed { width, height }, Media::Fit { width, height }] {
                assert!(
                    plates(&doc, &with_media(dpi, media)) == base,
                    "{page}, {dpi} dpi, {media:?}"
                );
            }
        }
    }
}

/// `Paper` — entry 0 of the §24 candidates (`research/25` §24.1, §24.3): a page within the
/// tolerance of it gives the warning, without `Paper` — none; the raster size — from the page box.
#[test]
fn paper_is_record_zero() {
    let doc = open("/MediaBox [0 0 100.03 50] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    let plain = geometry(&page, &Options::new(72)).expect("geometry");
    assert_eq!(plain.value.gs_media, None);
    let paper = with_media(
        72,
        Media::Paper {
            width: 100.0,
            height: 50.0,
        },
    );
    let near = geometry(&page, &paper).expect("geometry");
    let found = near.value.gs_media.expect("entry 0");
    assert_eq!(found.format, [100.0, 50.0]);
    assert_eq!(
        (near.value.width, near.value.height),
        (plain.value.width, plain.value.height)
    );
    let warned = |w: &[ifpdf_model::Warning]| w.iter().any(|w| w.text.contains("fitted"));
    assert!(warned(&near.warnings) && !warned(&plain.warnings));
    // On a canvas (`Fixed`, `Fit`) there is no fitting in gs either (§24.1): no entry.
    for media in [
        Media::Fixed {
            width: 100.0,
            height: 50.0,
        },
        Media::Fit {
            width: 100.0,
            height: 50.0,
        },
    ] {
        let read = geometry(&page, &with_media(72, media)).expect("geometry");
        assert_eq!(read.value.gs_media, None, "{media:?}");
        assert!(!warned(&read.warnings), "{media:?}");
        // No target media on a canvas (brief S1-172 P2, D10a, T5): its default clip stays the page
        // box, so a `Watermark` with `/FixedPrint` stays refused.
        assert_eq!(read.value.media, None, "{media:?}");
    }
}

/// K7 of brief S1-78 P2a: an invalid canvas and `page_space` with a canvas — `render.options`, a
/// canvas side in pixels beyond the raster limit — too, not a panic.
#[test]
fn bad_media_is_options_error() {
    let doc = open("/MediaBox [0 0 72 36] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    let mut cases = Vec::new();
    for [width, height] in [
        [f64::NAN, 50.0],
        [100.0, 0.0],
        [f64::INFINITY, 50.0],
        [100.0, -1.0],
        [1.0e12, 50.0],
    ] {
        cases.push(Media::Fixed { width, height });
        cases.push(Media::Fit { width, height });
        if [width, height] != [1.0e12, 50.0] {
            cases.push(Media::Paper { width, height });
        }
    }
    for media in cases {
        let options = with_media(72, media);
        let error = render(&doc, &page, &options).expect_err("invalid canvas");
        assert_eq!(error.code(), "render.options", "{media:?}");
        let error = geometry(&page, &options).expect_err("invalid canvas");
        assert_eq!(error.code(), "render.options", "{media:?}");
    }
    let mut options = with_media(
        72,
        Media::Paper {
            width: 100.0,
            height: 50.0,
        },
    );
    options.page_space = true;
    let error = render(&doc, &page, &options).expect_err("page_space with a canvas");
    assert_eq!(error.code(), "render.options");
}
