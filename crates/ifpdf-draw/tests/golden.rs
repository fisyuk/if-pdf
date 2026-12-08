//! Determinism (brief S1-27, R22, A9): a scene twice in one process — the same bytes; the SHA-256
//! of the scenes equal those recorded here — in `cargo test -p ifpdf-draw` and in `cargo test
//! --workspace` (another set of `flate2` features), on macOS, Linux and Windows (the coordinator's
//! CI). An update of `flate2`, `zlib-rs`, `png`, `subsetter` in `Cargo.lock` recomputes these
//! hashes in the same commit; a divergence between builds or machines is a stop.
mod common;

use common::scenes;
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Scene 1 (part 1).
const PART1: &str = "8a0debfa193661a82fb2bf7d9e6bfc10d4dd26397600844ddb438125056bf084";

/// Scene 2 (part 2).
const PART2: &str = "15091eed5cc3fb8d98e31f8b814aba2d5bec4415ef6ab0e944c028a93e6f879f";

#[test]
fn part1_same_bytes_and_golden() {
    let first = scenes::part1().bytes();
    let second = scenes::part1().bytes();
    assert_eq!(first, second, "two builds of the scene in one process");
    assert_eq!(hex(&first), PART1, "golden of scene 1");
}

#[test]
fn part2_same_bytes_and_golden() {
    let first = scenes::part2().bytes();
    let second = scenes::part2().bytes();
    assert_eq!(first, second, "two builds of the scene in one process");
    assert_eq!(hex(&first), PART2, "golden of scene 2");
}

/// Scene 3 (part 3, A10 without images).
const PART3: &str = "281b006cf2da2ad215cac38f62aff47e7a4b538ca6d09ce8a1531f71f938add1";

/// Scene 4 (part 4): the A10 sheets with JPEG and PNG, a stencil mask and raw samples.
const PART4: &str = "fd2bb8cc8ba0f9c20b896349aaa462b38b2ea1a4beef9fb2b6b25b204a0a3727";

/// The subset of `pdfetest-sans.ttf` for the string 'Hello Privet' (the second word in Cyrillic)
/// (`subsetter` stability).
const SUBSET: &str = "4dafe845385493f8fc7b0a3035b29b409a0bca7a211f62c867230f45dcdd5b58";

#[test]
fn part3_same_bytes_and_golden() {
    let first = scenes::part3().bytes();
    let second = scenes::part3().bytes();
    assert_eq!(first, second, "two builds of the scene in one process");
    assert_eq!(hex(&first), PART3, "golden of scene 3");
}

#[test]
fn part4_same_bytes_and_golden() {
    let first = scenes::part4().bytes();
    let second = scenes::part4().bytes();
    assert_eq!(first, second, "two builds of the scene in one process");
    assert_eq!(hex(&first), PART4, "golden of scene 4");
}

#[test]
fn subset_golden() {
    use ifpdf_draw::{Affine, Draw, DrawLimits, NewPage, Paint, Rect, Render, Text};
    let mut doc = ifpdf_model::Document::new(scenes::V14, &ifpdf_model::Limits::default()).unwrap();
    let mut draw = Draw::new(DrawLimits::default());
    let font = draw
        .font(scenes::font_file("pdfetest-sans.ttf"), 0)
        .unwrap()
        .id;
    let mut canvas = draw.canvas();
    canvas
        .text(&Text {
            font,
            size: 12.0,
            origin: (10.0, 10.0),
            matrix: Affine::IDENTITY,
            chars: "Hello Привет",
            char_spacing: 0.0,
            render: Render::Fill,
            fill: Some(Paint::Gray(0.0)),
            stroke: None,
        })
        .unwrap();
    let drawing = canvas.finish();
    draw.page(
        &mut doc,
        &NewPage::new(Rect::new(0.0, 0.0, 100.0, 50.0)),
        drawing,
    )
    .unwrap();
    let file = common::live(&doc)
        .into_iter()
        .find_map(|(_, object)| {
            object
                .as_dict()
                .and_then(|dict| dict.get(b"FontFile2"))
                .and_then(ifpdf_cos::Object::as_ref_id)
        })
        .unwrap();
    assert_eq!(
        hex(&common::data(&doc, file)),
        SUBSET,
        "golden of the subset"
    );
}
