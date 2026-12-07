//! Геометрия «пространство страницы» (бриф S1-59, П1б, шаг 1; Т3): поле
//! `Options::page_space`. Без поля пластины прежние; с полем на странице без `/Rotate` и с
//! CropBox = MediaBox — те же, кроме полосы округления (последняя колонка и верхняя строка);
//! `/Rotate` и CropBox не действуют, `/UserUnit` и начало MediaBox — как у страницы.

use ifpdf_cos::testing::{document, stream_object};
use ifpdf_model::{Bytes, Document};
use ifpdf_render::{Options, Plates, Samples, render};

/// Одна страница: `page` — ключи словаря страницы, `content` — содержимое.
fn open(page: &str, content: &str) -> Document {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << >> {page} >>")
            .into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    Document::open(
        Bytes::from(document(&objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("синтетика открывается")
}

fn plates(doc: &Document, dpi: u32, page_space: bool) -> Plates {
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = Options::new(dpi);
    options.page_space = page_space;
    render(doc, &page, &options).expect("рендер").plates
}

fn bytes(plates: &Plates, plane: usize) -> &[u8] {
    match &plates.planes[plane].samples {
        Samples::U8(values) => values,
        Samples::U16(_) => panic!("8 бит"),
    }
}

/// Пластина `plane` в пикселе (x, y), строки сверху вниз.
fn at(plates: &Plates, plane: usize, x: u32, y: u32) -> u8 {
    bytes(plates, plane)[(y * plates.width + x) as usize]
}

/// Четыре квадрата K у углов и голубой по середине.
const CONTENT: &str = "0 0 0 1 k 0 0 10 10 re f 90 0 10 10 re f 0 40 10 10 re f \
                       90 40 10 10 re f 1 0 0 0 k 40 20 20 10 re f";

#[test]
fn integral_size_matches_default_geometry() {
    // 100 × 50 pt при 72 и 144 dpi — целые стороны: пластины побайтно те же.
    let doc = open("/MediaBox [0 0 100 50]", CONTENT);
    for dpi in [72, 144] {
        assert_eq!(
            plates(&doc, dpi, true),
            plates(&doc, dpi, false),
            "{dpi} dpi"
        );
    }
}

#[test]
fn fractional_size_rounds_up_and_differs_only_in_rounding_band() {
    // 100,3 × 50,2 pt при 72 dpi: по умолчанию 100 × 50, в пространстве страницы — 101 × 51
    // (вверх); сетка привязана к левому нижнему углу: строка y растра по умолчанию — строка
    // y + 1 пространства страницы (лишняя строка сверху), колонки те же.
    let doc = open("/MediaBox [0 0 100.3 50.2]", CONTENT);
    let base = plates(&doc, 72, false);
    let space = plates(&doc, 72, true);
    assert_eq!((base.width, base.height), (100, 50));
    assert_eq!((space.width, space.height), (101, 51));
    assert_eq!(space.planes.len(), base.planes.len());
    let mut differ = 0;
    for plane in 0..base.planes.len() {
        for y in 0..base.height {
            for x in 0..base.width {
                // Полоса округления: последняя колонка и верхняя строка растра по умолчанию.
                if x + 1 == base.width || y == 0 {
                    continue;
                }
                if at(&base, plane, x, y) != at(&space, plane, x, y + 1) {
                    differ += 1;
                }
            }
        }
    }
    assert_eq!(differ, 0, "вне полосы округления пластины те же");
    // Квадрат K в левом нижнем углу — в нижней строке растра, в колонке 0.
    assert_eq!(at(&space, 3, 0, space.height - 1), 255);
}

#[test]
fn rotate_and_crop_box_do_not_apply() {
    let plain = open("/MediaBox [0 0 100 50]", CONTENT);
    let reference = plates(&plain, 72, true);
    for extra in [
        "/Rotate 90",
        "/Rotate 180",
        "/Rotate 270",
        "/CropBox [20 10 80 40]",
        "/Rotate 90 /CropBox [20 10 80 40]",
    ] {
        let doc = open(&format!("/MediaBox [0 0 100 50] {extra}"), CONTENT);
        assert_eq!(plates(&doc, 72, true), reference, "{extra}");
    }
    // Без поля CropBox режет вылет, поворот меняет растр.
    let cropped = open("/MediaBox [0 0 100 50] /CropBox [20 10 80 40]", CONTENT);
    assert_ne!(plates(&cropped, 72, false), reference);
    let turned = open("/MediaBox [0 0 100 50] /Rotate 90", CONTENT);
    assert_ne!(plates(&turned, 72, false), reference);
}

#[test]
fn user_unit_and_media_box_origin() {
    // `/UserUnit 2`: стороны в pt вдвое больше, растр 200 × 100 при 72 dpi; квадрат K
    // 10 × 10 единиц — 20 × 20 пикселей в левом нижнем углу.
    let doc = open("/MediaBox [0 0 100 50] /UserUnit 2", CONTENT);
    let space = plates(&doc, 72, true);
    assert_eq!((space.width, space.height), (200, 100));
    assert_eq!(at(&space, 3, 19, 80), 255);
    assert_eq!(at(&space, 3, 20, 79), 0);
    // Начало MediaBox (10,5; 20,25), стороны 100,3 × 50,2: растр 101 × 51; квадрат с
    // левым нижним углом в начале MediaBox — в левом нижнем пикселе.
    let doc = open(
        "/MediaBox [10.5 20.25 110.8 70.45]",
        "0 0 0 1 k 10.5 20.25 10 10 re f",
    );
    let space = plates(&doc, 72, true);
    assert_eq!((space.width, space.height), (101, 51));
    assert_eq!(at(&space, 3, 0, 50), 255);
    assert_eq!(at(&space, 3, 9, 41), 255);
    assert_eq!(at(&space, 3, 10, 50), 0);
    assert_eq!(at(&space, 3, 0, 40), 0);
}

#[test]
fn near_integral_side_is_integral() {
    // 110,8 − 10,5 = 100,3 pt и 70,95 − 20,25 = 50,7 pt при 720 dpi — ровно 1003 × 507; в
    // `f32` сторона 100,3 чуть больше, и простое «вверх» дало бы 1004 (замер шага 0 П1б).
    let doc = open("/MediaBox [10.5 20.25 110.8 70.95]", "");
    let space = plates(&doc, 720, true);
    assert_eq!((space.width, space.height), (1003, 507));
}
