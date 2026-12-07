//! Холст (бриф S1-78 П2а, п. 2–3): поле `Options::media`. Холст, равный боксу страницы,
//! даёт те же пластины, что `Page`; `Paper` меняет только запись 0 предупреждения §24;
//! негодный холст — `render.options`. Сверка размещения с gs — К1 в
//! `pdfe-engine-cli/tests/geometry.rs`.

use pdfe_cos::testing::{document, stream_object};
use pdfe_model::{Bytes, Document};
use pdfe_render::{Media, Options, Plates, geometry, render};

fn open(page: &str, content: &str) -> Document {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    Document::open(
        Bytes::from(document(&objects)),
        &pdfe_model::Limits::default(),
    )
    .expect("синтетика открывается")
}

fn plates(doc: &Document, options: &Options) -> Plates {
    let page = doc.page(1).expect("страница").expect("страница читается");
    render(doc, &page, options).expect("рендер").plates
}

fn with_media(dpi: u32, media: Media) -> Options {
    let mut options = Options::new(dpi);
    options.media = media;
    options
}

const CONTENT: &str = "0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 0 30 6 6 re f \
                       0 1 0 0 K 1.7 w 5.13 2 m 5.13 34 l 2 3.21 m 70 3.21 l S";

/// Холст, равный боксу страницы после `/Rotate`, — без сдвига и масштаба: пластины `Fixed`
/// и `Fit` равны пластинам `Page`.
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
            for media in [Media::Fixed { width, height }, Media::Fit { width, height }] {
                assert!(
                    plates(&doc, &with_media(dpi, media)) == base,
                    "{page}, {dpi} dpi, {media:?}"
                );
            }
        }
    }
}

/// `Paper` — запись 0 кандидатов §24 (`research/25` §24.1, §24.3): страница в допуске от
/// неё даёт предупреждение, без `Paper` — нет; размер растра — от бокса страницы.
#[test]
fn paper_is_record_zero() {
    let doc = open("/MediaBox [0 0 100.03 50] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    let plain = geometry(&page, &Options::new(72)).expect("геометрия");
    assert_eq!(plain.value.gs_media, None);
    let paper = with_media(
        72,
        Media::Paper {
            width: 100.0,
            height: 50.0,
        },
    );
    let near = geometry(&page, &paper).expect("геометрия");
    let found = near.value.gs_media.expect("запись 0");
    assert_eq!(found.format, [100.0, 50.0]);
    assert_eq!(
        (near.value.width, near.value.height),
        (plain.value.width, plain.value.height)
    );
    let warned = |w: &[pdfe_model::Warning]| w.iter().any(|w| w.text.contains("fitted"));
    assert!(warned(&near.warnings) && !warned(&plain.warnings));
    // На холсте (`Fixed`, `Fit`) подгонки нет и у gs (§24.1): записи нет.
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
        let read = geometry(&page, &with_media(72, media)).expect("геометрия");
        assert_eq!(read.value.gs_media, None, "{media:?}");
        assert!(!warned(&read.warnings), "{media:?}");
    }
}

/// К7 брифа S1-78 П2а: негодный холст и `page_space` с холстом — `render.options`, сторона
/// холста в пикселях за пределом растра — тоже, не паника.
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
        let error = render(&doc, &page, &options).expect_err("негодный холст");
        assert_eq!(error.code(), "render.options", "{media:?}");
        let error = geometry(&page, &options).expect_err("негодный холст");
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
    let error = render(&doc, &page, &options).expect_err("page_space с холстом");
    assert_eq!(error.code(), "render.options");
}
