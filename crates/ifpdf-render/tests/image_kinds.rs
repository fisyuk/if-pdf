//! Виды изображений по замеру gs к ревью диффа S1-17 части 3, п. 10
//! (`docs/tasks/S1-17/method/m_short.py`). Отношения:
//! - невидимое изображение (обтравка без пикселей) с короткими данными даёт тот же вид,
//!   что видимое (gs: «recoverable image error» в обоих случаях);
//! - маска `/Mask` с видом Г не рисует изображение частично: в «черновике» лист пуст,
//!   а с полной маской — нет;
//! - увеличение маски с короткими данными — R7+ без Г «данных меньше» (gs молчит), в
//!   «черновике» не рисуется.
//! - JPX `colr` 18 (sYCC) и 19 (CIEJab) без `/ColorSpace` — R7+ (перевод YCbCr и Jab не
//!   сделан; gs 18 переводит, 19 — «error in image colour»; замер `m_std_jpx.py`), тот же
//!   поток с `colr` 16 — рисуется.

mod common;

use common::*;
use ifpdf_render::{Error, Options, Rendered, Samples, render};

fn page(content: &str, dict: &str, data: &[u8], extra: Option<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 64 64", content);
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!("/Type /XObject /Subtype /Image {dict}"),
        data,
    ));
    pdf.objects.extend(extra);
    pdf.bytes()
}

fn go(bytes: &[u8], draft: bool) -> Result<Rendered, Error> {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.draft = draft;
    render(&doc, &page, &options)
}

fn kinds(result: &Result<Rendered, Error>) -> Vec<(String, String)> {
    match result {
        Err(Error::NotReady(missing)) => missing
            .iter()
            .flat_map(|m| m.kinds.iter().map(|k| (m.task.to_string(), k.clone())))
            .collect(),
        other => panic!("ждали render.not_ready, вышло {:?}", other.as_ref().err()),
    }
}

fn inked(rendered: &Rendered) -> usize {
    rendered
        .plates
        .planes
        .iter()
        .map(|p| match &p.samples {
            Samples::U8(v) => v.iter().filter(|&&x| x != 0).count(),
            Samples::U16(v) => v.iter().filter(|&&x| x != 0).count(),
        })
        .sum()
}

const GRAY: &str = "/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8";

#[test]
fn invisible_image_has_the_same_kind() {
    for (name, dict, data) in [
        ("короткие данные", GRAY.to_string(), vec![0u8; 32]),
        (
            "битый Flate",
            format!("{GRAY} /Filter /FlateDecode"),
            b"\x78\x9c\xff\xff\xff\xff".to_vec(),
        ),
        (
            "ImageMask, короткие",
            "/Width 8 /Height 8 /ImageMask true".into(),
            vec![0u8; 4],
        ),
    ] {
        let visible = kinds(&go(
            &page("q 64 0 0 64 0 0 cm /Im0 Do Q", &dict, &data, None),
            false,
        ));
        let hidden = kinds(&go(
            &page(
                "q 0 0 0 0 re W n 64 0 0 64 0 0 cm /Im0 Do Q",
                &dict,
                &data,
                None,
            ),
            false,
        ));
        assert!(
            visible.iter().any(|(task, _)| task == "Ilya"),
            "{name}: {visible:?}"
        );
        assert_eq!(hidden, visible, "{name}");
    }
}

#[test]
fn mask_with_repair_does_not_draw_partially() {
    let mask = |data: &[u8]| stream("/Type /XObject /Subtype /Image /Width 8 /Height 8", data);
    let dict = format!("{GRAY} /Mask 6 0 R");
    let full = go(
        &page(
            "q 64 0 0 64 0 0 cm /Im0 Do Q",
            &dict,
            &[0u8; 64],
            Some(mask(&[0; 8])),
        ),
        true,
    )
    .unwrap();
    assert!(inked(&full) > 0);
    let short = page(
        "q 64 0 0 64 0 0 cm /Im0 Do Q",
        &dict,
        &[0u8; 64],
        Some(mask(&[0; 4])),
    );
    assert!(
        kinds(&go(&short, false))
            .iter()
            .any(|(task, _)| task == "Ilya")
    );
    let draft = go(&short, true).unwrap();
    assert_eq!(inked(&draft), 0);
}

#[test]
fn short_mask_upscale_is_r7_plus_without_repair() {
    let bytes = page(
        "0 g q 64 0 0 64 0 0 cm /Im0 Do Q",
        "/Width 8 /Height 8 /ImageMask true /Interpolate true",
        b"\xff\x00\xff\x00",
        None,
    );
    let found = kinds(&go(&bytes, false));
    assert!(
        found
            .iter()
            .any(|(task, kind)| task.starts_with("R7+") && kind.contains("mask upscale")),
        "{found:?}"
    );
    assert!(!found.iter().any(|(task, _)| task == "Ilya"), "{found:?}");
    assert_eq!(inked(&go(&bytes, true).unwrap()), 0);
}

#[test]
fn jpx_sycc_and_jab_are_r7_plus() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");
    let original = std::fs::read(path).unwrap();
    let at = original
        .windows(5)
        .position(|w| w == b"colr\x01")
        .expect("colr");
    assert_eq!(original[at + 7..at + 11], 16u32.to_be_bytes());
    let with = |enumerated: u32| {
        let mut jp2 = original.clone();
        jp2[at + 7..at + 11].copy_from_slice(&enumerated.to_be_bytes());
        page(
            "q 64 0 0 64 0 0 cm /Im0 Do Q",
            "/Width 96 /Height 64 /Filter /JPXDecode",
            &jp2,
            None,
        )
    };
    assert!(go(&with(16), false).is_ok());
    for (enumerated, name) in [(18, "colr 18"), (19, "colr 19")] {
        let found = kinds(&go(&with(enumerated), false));
        assert!(
            found
                .iter()
                .any(|(task, kind)| task.starts_with("R7+") && kind.contains(name)),
            "{name}: {found:?}"
        );
    }
}

/// Вид Г изображения помечен приставкой «изображение: » в обоих режимах (перепись видов
/// корпуса, шаг 8): отказ «Илья» несёт тот же текст, что жалоба `pdf.gs_repair`
/// «черновика»; жалоба содержимого (мало операндов у `re`) приставки не получает.
#[test]
fn image_repair_is_marked_in_both_modes() {
    let bytes = page("q 64 0 0 64 0 0 cm /Im0 Do Q", GRAY, &[0u8; 32], None);
    let refused = kinds(&go(&bytes, false));
    let image: Vec<&String> = refused
        .iter()
        .filter(|(task, _)| task == "Ilya")
        .map(|(_, k)| k)
        .collect();
    assert!(
        !image.is_empty() && image.iter().all(|k| k.starts_with("image: ")),
        "{refused:?}"
    );
    let draft = go(&bytes, true).expect("«черновик»");
    let repairs: Vec<&str> = draft
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair")
        .map(|w| w.text.as_str())
        .collect();
    for k in &image {
        assert!(repairs.contains(&k.as_str()), "{k} нет в {repairs:?}");
    }
    let content = page("0 0 10 re 0 0 10 10 re f", GRAY, &[0u8; 64], None);
    let other = go(&content, true).expect("«черновик»");
    let texts: Vec<&str> = other
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair")
        .map(|w| w.text.as_str())
        .collect();
    assert!(
        !texts.is_empty() && texts.iter().all(|t| !t.starts_with("image: ")),
        "{texts:?}"
    );
}
