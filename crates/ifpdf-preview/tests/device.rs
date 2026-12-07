//! Страница устройства RGB или серого (бриф S1-71 П2б, шаг 2): `device_max_k` — рендер в
//! пространстве устройства при k × dpi и усреднение k × k по сетке и сдвигу превью.
//! Растр k × dpi — по ISO 32000-2 §10.7.4: закрашен подпиксель, который фигура задевает.

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use common::{Pdf, open};
use ifpdf_preview::{DevicePage, NO_AA, PreviewOptions, Samples, device_max_k, device_memory};
use ifpdf_render::{Error, Options, Process, Profiles, geometry, render};

const GREY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// Опции при 72 dpi: профили sGrey, sRGB, ISO Coated, вывод — sRGB или sGrey.
fn options(process: Process, transparent: bool) -> PreviewOptions {
    let mut render = Options::new(72);
    let output = if process == Process::Gray { GREY } else { SRGB };
    render.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(COATED),
        Arc::from(output),
    );
    render.process = process;
    PreviewOptions {
        render,
        antialias: true,
        transparent,
    }
}

fn device(pdf: &[u8], o: &PreviewOptions, max_k: u8) -> Result<DevicePage, Error> {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    device_max_k(&doc, &page, o, max_k)
}

/// Плоскости рендера `ifpdf_render::render` при `dpi` с опциями страницы устройства —
/// по пикселю подряд; ширина и высота.
fn planes(pdf: &[u8], o: &PreviewOptions, dpi: u32) -> (usize, usize, Vec<u8>) {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut render_options = o.render.clone();
    render_options.dpi = dpi;
    render_options.alpha = o.transparent;
    let plates = render(&doc, &page, &render_options).expect("рендер").plates;
    let (w, h) = (plates.width as usize, plates.height as usize);
    let mut out = Vec::with_capacity(w * h * plates.planes.len());
    for i in 0..w * h {
        for plane in &plates.planes {
            match &plane.samples {
                ifpdf_render::Samples::U8(v) => out.push(v[i]),
                ifpdf_render::Samples::U16(v) => out.push((v[i] >> 8) as u8),
            }
        }
    }
    (w, h, out)
}

/// Высота страницы в пикселях при `dpi`.
fn height(pdf: &[u8], dpi: u32) -> i64 {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut o = Options::new(dpi);
    o.process = Process::Gray;
    i64::from(geometry(&page, &o).expect("геометрия").value.height)
}

fn page(media: &str, content: &str, resources: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.into();
    pdf.bytes()
}

/// k = 1: изображение — плоскости `ifpdf_render::render` с теми же опциями, переставленные
/// по пикселю, побайтно — `Rgb`, `Rgba`, `Gray`.
#[test]
fn k1_is_the_render_planes() {
    let pdf = page(
        "0 0 40 20",
        "1 0 0 rg 2.3 2.2 20 10 re f q /T gs 0 0 1 rg 10.5 5.5 20 10 re f Q \
         0.5 g 25 2 10 15.4 re f 0 0 0 1 k 33 1 3 3 re f",
        "/ExtGState << /T << /ca 0.5 >> >>",
    );
    for (process, transparent, samples) in [
        (Process::Rgb, false, Samples::Rgb),
        (Process::Rgb, true, Samples::Rgba),
        (Process::Gray, false, Samples::Gray),
    ] {
        let o = options(process, transparent);
        let got = device(&pdf, &o, 1).expect("страница устройства");
        assert_eq!(got.k, 1);
        assert_eq!(got.image.samples, samples);
        let (w, h, want) = planes(&pdf, &o, 72);
        assert_eq!(
            (got.image.width as usize, got.image.height as usize),
            (w, h)
        );
        let differ = got
            .image
            .data
            .iter()
            .zip(&want)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(got.image.data.len(), want.len(), "{samples:?}");
        assert_eq!(differ, 0, "{samples:?}: байтов отличается");
        assert!(want.iter().any(|&v| v != 255), "{samples:?}: нарисовано");
    }
}

/// Г1 `research/29` §3.7: DeviceGray 0, x 10,3…20,6, y 5,4…14,6, страница 40 × 20 pt,
/// k = 4. Строка 10 — усреднение растра k × dpi, посчитанное здесь; края x = 10 и 20 — от
/// уровня gs 67 не дальше 17 (шаг уровня при bits 4), внутри 0, как у gs.
#[test]
fn g1_row_is_the_average_of_the_raster() {
    let pdf = page("0 0 40 20", "0 g 10.3 5.4 10.3 9.2 re f", "");
    let o = options(Process::Gray, false);
    let got = device(&pdf, &o, 4).expect("страница устройства");
    assert_eq!(got.k, 4);
    let (w, h) = (got.image.width as usize, got.image.height as usize);
    assert_eq!((w, h), (40, 20));
    let (kw, kh, raster) = planes(&pdf, &o, 288);
    let d = kh as i64 - 4 * h as i64;
    let row: Vec<u8> = (0..w)
        .map(|x| {
            let mut sum = 0u32;
            for j in 0..4i64 {
                for c in 0..4 {
                    let (r, col) = (4 * 10 + j + d, 4 * x + c);
                    sum += if (0..kh as i64).contains(&r) && col < kw {
                        u32::from(raster[r as usize * kw + col])
                    } else {
                        255
                    };
                }
            }
            ((sum + 8) / 16) as u8
        })
        .collect();
    assert_eq!(&got.image.data[10 * w..11 * w], &row[..]);
    for x in [10, 20] {
        let v = i32::from(row[x]);
        assert!((v - 67).abs() <= 17, "x = {x}: {v} против 67 у gs");
    }
    assert!(row[11..20].iter().all(|&v| v == 0), "внутри 0: {row:?}");
}

/// Сдвиг: высота страницы, у которой H_k ≠ k·H. Строки прямоугольника — на тех же местах,
/// что при k = 1; верхняя строка выхода частью вне растра — белая.
#[test]
fn shift_keeps_rows_in_place() {
    let pdf = page("0 0 20 19.6", "0 g 4 5 12 10 re f", "");
    let (h, hk) = (height(&pdf, 72), height(&pdf, 288));
    assert!(hk < 4 * h, "H_k = {hk}, H = {h}: нужно H_k < k·H");
    let o = options(Process::Gray, false);
    let rows = |k: u8| {
        let got = device(&pdf, &o, k).expect("страница устройства");
        assert_eq!(got.k, k);
        let w = got.image.width as usize;
        let painted: Vec<bool> = got
            .image
            .data
            .chunks_exact(w)
            .map(|row| row.iter().any(|&v| v != 255))
            .collect();
        (painted, got.image.data)
    };
    let (one, _) = rows(1);
    let (four, data) = rows(4);
    assert!(one.iter().filter(|&&p| p).count() >= 8, "нарисовано");
    assert_eq!(four, one, "строки прямоугольника при k = 4 и k = 1");
    assert!(
        data[..20].iter().all(|&v| v == 255),
        "верхняя строка — белая"
    );
}

/// Альфа: красный прямоугольник на пустой странице, левый край x = 10,6 (закрыты два
/// столбца подпикселей из четырёх), k = 4: пиксель края — A = 128, цвет 255, 0, 0; вне
/// прямоугольника — (255, 255, 255, 0).
#[test]
fn alpha_edge_keeps_unassociated_color() {
    let pdf = page("0 0 40 20", "1 0 0 rg 10.6 5 19.4 10 re f", "");
    let got = device(&pdf, &options(Process::Rgb, true), 4).expect("страница устройства");
    assert_eq!(got.k, 4);
    assert_eq!(got.image.samples, Samples::Rgba);
    let px = |x: usize, y: usize| {
        let at = 4 * (y * got.image.width as usize + x);
        got.image.data[at..at + 4].to_vec()
    };
    assert_eq!(px(10, 10), [255, 0, 0, 128]);
    assert_eq!(px(15, 10), [255, 0, 0, 255]);
    assert_eq!(px(5, 10), [255, 255, 255, 0]);
    assert_eq!(px(1, 1), [255, 255, 255, 0]);
}

/// Пределы: при малом `pixels` k = 4 и 2 не проходят — k = 1 и [`NO_AA`], изображение —
/// как при k = 1; память меньше своей — отказ `memory` до рендера.
#[test]
fn limits_fall_back_and_memory_refuses() {
    let pdf = page("0 0 40 20", "1 0 0 rg 10.6 5 19.4 10 re f", "");
    let mut o = options(Process::Rgb, false);
    o.render.limits.pixels = 20_000;
    let got = device(&pdf, &o, 4).expect("страница устройства");
    assert_eq!(got.k, 1);
    assert!(got.warnings.iter().any(|w| w.code == NO_AA));
    let plain = device(&pdf, &options(Process::Rgb, false), 1).expect("k = 1");
    assert_eq!(got.image, plain.image);
    assert!(!plain.warnings.iter().any(|w| w.code == NO_AA));

    let own = device_memory(40, 20, 3);
    let mut o = options(Process::Rgb, false);
    o.render.limits.memory = own - 1;
    match device(&pdf, &o, 4) {
        Err(Error::Limit {
            what: "memory",
            need,
            limit,
        }) => assert_eq!((need, limit), (own, own - 1)),
        other => panic!("ожидался отказ memory: {other:?}"),
    }
}

/// `Cmyk` и прозрачный фон при `Gray` — ошибка опций, не паника.
#[test]
fn cmyk_and_gray_alpha_are_option_errors() {
    let pdf = page("0 0 40 20", "0 g 1 1 5 5 re f", "");
    let mut cmyk = options(Process::Rgb, false);
    cmyk.render.process = Process::Cmyk;
    for o in [cmyk, options(Process::Gray, true)] {
        match device(&pdf, &o, 4) {
            Err(Error::Options(_)) => {}
            other => panic!("ожидалась ошибка опций: {other:?}"),
        }
    }
}
