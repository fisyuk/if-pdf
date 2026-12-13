//! Image kinds by the gs measurement for the diff review of S1-17 part 3, item 10
//! (`docs/tasks/S1-17/method/m_short.py`). Relations:
//! - an invisible image (a clip without pixels) with short data gives the same kind as a visible
//!   one (gs: 'recoverable image error' in both cases);
//! - a `/Mask` mask with kind G does not draw the image partially: in the 'draft' the sheet is
//!   empty, and with a full mask it is not;
//! - a mask enlargement with short data — R7+ without G 'less data' (gs is silent), in the 'draft'
//!   it is not drawn.
//! - JPX `colr` 18 (sYCC) without `/ColorSpace` — R7+ (the YCbCr conversion is not done; gs
//!   converts it; measurement `m_std_jpx.py`), the same stream with `colr` 16 is drawn.
//! - JPX without `/ColorSpace` whose `colr` boxes are EnumCS 19 (CIEJab) or method 4 only: the
//!   Device space of its channel count (ISO 32000-2 §7.4.9; brief S1-172, D2, T2).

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

/// A JPX fixture of `ifpdf-jpx` and the offset of its single `colr` box (method 1).
fn jp2_fixture(name: &str) -> (Vec<u8>, usize) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-jpx/tests/fixtures")
        .join(name);
    let original = std::fs::read(path).unwrap();
    let at = original
        .windows(5)
        .position(|w| w == b"colr\x01")
        .expect("colr");
    (original, at)
}

/// A JPX image of 96 × 64 (`rgb8_97_ict.jp2`) with `dict` beside it.
fn jpx_page(jp2: &[u8], dict: &str) -> Vec<u8> {
    page(
        "q 64 0 0 64 0 0 cm /Im0 Do Q",
        &format!("/Width 96 /Height 64 /Filter /JPXDecode {dict}"),
        jp2,
        None,
    )
}

#[test]
fn jpx_sycc_is_r7_plus() {
    let (original, at) = jp2_fixture("rgb8_97_ict.jp2");
    assert_eq!(original[at + 7..at + 11], 16u32.to_be_bytes());
    let with = |enumerated: u32| {
        let mut jp2 = original.clone();
        jp2[at + 7..at + 11].copy_from_slice(&enumerated.to_be_bytes());
        jpx_page(&jp2, "")
    };
    assert!(go(&with(16), false).is_ok());
    let found = kinds(&go(&with(18), false));
    assert!(
        found
            .iter()
            .any(|(task, kind)| task.starts_with("R7+") && kind.contains("colr 18")),
        "{found:?}"
    );
}

/// T2 (brief S1-172, D2): `colr` boxes of EnumCS 19 or method 4 are passed over in file order. With
/// no other box, 3 colour channels read as `/DeviceRGB`, with the `pdf.by_standard` note; with a
/// `colr` 16 after them, that box decides; 2 colour channels keep a refusal that names them.
#[test]
fn jpx_unsupported_colr_is_passed_over() {
    let (original, at) = jp2_fixture("rgb8_97_ict.jp2");
    let planes = |bytes: &[u8]| {
        let rendered = go(bytes, false).expect("drawn");
        let noted = rendered
            .warnings
            .iter()
            .any(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains("read as /DeviceRGB"));
        (rendered.plates.planes, noted)
    };
    let device = planes(&jpx_page(&original, "/ColorSpace /DeviceRGB"));
    let colr16 = planes(&jpx_page(&original, ""));
    // `colr` 16 is drawn as DeviceRGB under the recipe sRGB (`image_space`): the note tells it apart
    // from the fallback.
    // `colr` 19, and method 4 (the box keeps its length: METH, PREC, APPROX, 4 bytes).
    let mut jab = original.clone();
    jab[at + 7..at + 11].copy_from_slice(&19u32.to_be_bytes());
    let mut vendor = original.clone();
    vendor[at + 4] = 4;
    for (name, jp2) in [("colr 19", &jab), ("method 4", &vendor)] {
        assert_eq!(
            planes(&jpx_page(jp2, "")),
            (device.0.clone(), true),
            "{name}"
        );
    }
    // Method 4 before `colr` 16: a new box at the `colr` one, the `jp2h` length grown by it.
    let mut both = original[..at + 11].to_vec();
    both[at + 4] = 4;
    both.extend_from_slice(&original[at - 4..]);
    let jp2h = original
        .windows(4)
        .position(|w| w == b"jp2h")
        .expect("jp2h")
        - 4;
    let length = u32::from_be_bytes(original[jp2h..jp2h + 4].try_into().unwrap()) + 15;
    both[jp2h..jp2h + 4].copy_from_slice(&length.to_be_bytes());
    assert_eq!(
        planes(&jpx_page(&both, "")),
        (colr16.0.clone(), false),
        "method 4, colr 16"
    );
    // 2 colour channels: `gray_alpha_cdef.jp2` (24 × 12) with its opacity row made colour.
    let (mut two, at) = jp2_fixture("gray_alpha_cdef.jp2");
    two[at + 7..at + 11].copy_from_slice(&19u32.to_be_bytes());
    let cdef = two.windows(4).position(|w| w == b"cdef").expect("cdef");
    assert_eq!(
        two[cdef + 4..cdef + 18],
        [0, 2, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0]
    );
    two[cdef + 15] = 0;
    let found = kinds(&go(
        &page(
            "q 64 0 0 64 0 0 cm /Im0 Do Q",
            "/Width 24 /Height 12 /Filter /JPXDecode",
            &two,
            None,
        ),
        false,
    ));
    assert!(
        found.iter().any(|(task, kind)| task.starts_with("R7+")
            && kind.contains("JPX colr 19 or method 4 with 2 colour channels")),
        "{found:?}"
    );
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

/// S1-180 P2 T3 N4 (D2, `s1180_p2`, `im_width`, `im_decode`, `im_mask`, `im_smask`): a 2 x 2 RGB
/// image (red, green / blue, white) whose key is the chain 6 -> 7 -> value: the `pdf.by_standard`
/// note; `/Decode`, the colour-key `/Mask` and `/SMask` drawn as their twins with the value written
/// in place (ISO 32000-2 §7.3.10). Catches the `/Decode` refusal and the three one-level reads
/// (`data.rs` twice, `image.rs` `soft_mask`).
#[test]
fn image_keys_by_a_chain_read_at_the_end() {
    const RGB: &[u8] = &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
    const IMAGE: &str = "/ColorSpace /DeviceRGB /BitsPerComponent 8";
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[255, 0, 128, 255],
    );
    // The image 5 with `/key value` written by `put`; the objects 6, 7 and the grey image 8.
    let image = |put: &str, more: &[Vec<u8>]| {
        let mut pdf = Pdf::new("0 0 64 64", "q 40 0 0 40 10 10 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Image {IMAGE} {put}"),
            RGB,
        ));
        pdf.objects.extend(more.iter().cloned());
        pdf.bytes()
    };
    let chain = |value: &[u8]| vec![b"7 0 R".to_vec(), value.to_vec(), smask.clone()];
    // `end`: 7, or for `/SMask` the image 8 that 7 refers to.
    let note = |key: &str, end: u32, gs: &str| {
        format!(
            "standard: an image's /{key} refers to object 6 0, whose value is a reference: the \
             value is object {end} 0 at the chain's end (§7.3.10); {gs}"
        )
    };
    let by_standard = |rendered: &Rendered| -> Vec<String> {
        rendered
            .warnings
            .iter()
            .chain(&rendered.repairs)
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.clone())
            .collect()
    };
    let width = image("/Width 6 0 R /Height 2", &chain(b"2"));
    let rendered = go(&width, false).unwrap();
    assert_eq!(
        by_standard(&rendered),
        [note("Width", 7, "gs does not draw the image")]
    );
    for (key, value, direct, end) in [
        ("Decode", "[1 0 1 0 1 0]", "[1 0 1 0 1 0]", 7),
        ("Mask", "[200 255 0 50 0 50]", "[200 255 0 50 0 50]", 7),
        ("SMask", "8 0 R", "8 0 R", 8),
    ] {
        let more = chain(value.as_bytes());
        let chained = image(&format!("/Width 2 /Height 2 /{key} 6 0 R"), &more);
        let rendered = go(&chained, false).unwrap();
        assert_eq!(
            by_standard(&rendered),
            [note(key, end, &format!("gs reads no /{key}"))]
        );
        let twin = image(&format!("/Width 2 /Height 2 /{key} {direct}"), &more);
        let twin = go(&twin, false).unwrap();
        assert_eq!(rendered.plates.planes.len(), twin.plates.planes.len());
        for (plane, expected) in rendered.plates.planes.iter().zip(&twin.plates.planes) {
            assert!(plane.samples == expected.samples, "/{key}");
        }
    }
}
