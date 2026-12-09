//! Image kinds by the gs measurement for the diff review of S1-17 part 3, item 10
//! (`docs/tasks/S1-17/method/m_short.py`). Relations:
//! - an invisible image (a clip without pixels) with short data gives the same kind as a visible
//!   one (gs: 'recoverable image error' in both cases);
//! - a `/Mask` mask with kind G does not draw the image partially: in the 'draft' the sheet is
//!   empty, and with a full mask it is not;
//! - a mask enlargement with short data — R7+ without G 'less data' (gs is silent), in the 'draft'
//!   it is not drawn.
//! - JPX `colr` 18 (sYCC) and 19 (CIEJab) without `/ColorSpace` — R7+ (the YCbCr and Jab conversion
//!   is not done; gs converts 18, 19 — 'error in image colour'; measurement `m_std_jpx.py`), the
//!   same stream with `colr` 16 is drawn.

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
        other => panic!("expected render.not_ready, got {:?}", other.as_ref().err()),
    }
}

/// The refusal kinds, or (S1-96 P2: a short image is drawn as gs draws it) the `pdf.gs_repair`
/// texts of a drawn page as `("drawn", text)`.
fn marks(result: &Result<Rendered, Error>) -> Vec<(String, String)> {
    match result {
        Ok(rendered) => rendered
            .repairs
            .iter()
            .filter(|w| w.code == "pdf.gs_repair")
            .map(|w| ("drawn".to_string(), w.text.clone()))
            .collect(),
        other => kinds(other),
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
            "broken Flate",
            format!("{GRAY} /Filter /FlateDecode"),
            b"\x78\x9c\xff\xff\xff\xff".to_vec(),
        ),
        (
            "ImageMask, short",
            "/Width 8 /Height 8 /ImageMask true".into(),
            vec![0u8; 4],
        ),
    ] {
        let visible = marks(&go(
            &page("q 64 0 0 64 0 0 cm /Im0 Do Q", &dict, &data, None),
            false,
        ));
        let hidden = marks(&go(
            &page(
                "q 0 0 0 0 re W n 64 0 0 64 0 0 cm /Im0 Do Q",
                &dict,
                &data,
                None,
            ),
            false,
        ));
        assert!(
            visible
                .iter()
                .any(|(task, kind)| task == "Ilya" || kind.contains("(E1)")),
            "{name}: {visible:?}"
        );
        assert_eq!(hidden, visible, "{name}");
    }
}

#[test]
fn short_mask_paints_under_whole_rows_only() {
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
    // S1-96 P2 (rules R on masks and T): the mask rows 0–3 and the row 4 completed by the LF
    // before `endstream` (0x0A: 6 of 8 samples 0) open; rows 5–7 do not: 38 of 64 samples.
    for draft in [false, true] {
        let drawn = go(&short, draft).unwrap();
        assert_eq!(inked(&drawn) * 64, inked(&full) * 38, "draft {draft}");
    }
}

#[test]
fn short_mask_upscale_pads_missing_samples_with_ones() {
    let mask = |data: &[u8]| {
        page(
            "0 g q 64 0 0 64 0 0 cm /Im0 Do Q",
            "/Width 8 /Height 8 /ImageMask true /Interpolate true",
            data,
            None,
        )
    };
    // S1-96 P2 (rules T and U): the LF before `endstream` (0x0A) completes row 4, every missing
    // sample is 1: drawn as the whole mask with those samples; the E1 kind among the repairs, no
    // refusal.
    let drawn = go(&mask(b"\xff\x00\xff\x00"), false).unwrap();
    assert!(
        drawn
            .repairs
            .iter()
            .any(|w| w.code == "pdf.gs_repair" && w.text.contains("(E1)")),
        "{:?}",
        drawn.repairs
    );
    let whole = go(&mask(b"\xff\x00\xff\x00\x0a\xff\xff\xff"), false).unwrap();
    assert_eq!(drawn.plates.planes, whole.plates.planes);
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

/// The kind G of an image is marked with the prefix 'image: ' in both modes (census of the corpus
/// kinds, step 8): the 'Ilya' refusal carries the same text as the `pdf.gs_repair` complaint of the
/// 'draft'; a content complaint (too few operands of `re`) gets no prefix.
#[test]
fn image_repair_is_marked_in_both_modes() {
    let bytes = page("q 64 0 0 64 0 0 cm /Im0 Do Q", GRAY, &[0u8; 32], None);
    // S1-96 P2: short data is drawn as gs draws it, the kind in the repairs of both modes.
    let refused = marks(&go(&bytes, false));
    let image: Vec<&String> = refused
        .iter()
        .filter(|(task, _)| task == "Ilya" || task == "drawn")
        .map(|(_, k)| k)
        .collect();
    assert!(
        !image.is_empty() && image.iter().all(|k| k.starts_with("image: ")),
        "{refused:?}"
    );
    let draft = go(&bytes, true).expect("'draft'");
    let repairs: Vec<&str> = draft
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair")
        .map(|w| w.text.as_str())
        .collect();
    for k in &image {
        assert!(repairs.contains(&k.as_str()), "{k} is not in {repairs:?}");
    }
    let content = page("0 0 10 re 0 0 10 10 re f", GRAY, &[0u8; 64], None);
    let other = go(&content, true).expect("'draft'");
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
