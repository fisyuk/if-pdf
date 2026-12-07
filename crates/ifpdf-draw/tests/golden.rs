//! Детерминизм (бриф S1-27, Р22, A9): сцена дважды в одном процессе — одни байты;
//! SHA-256 сцен равны записанным здесь — в `cargo test -p ifpdf-draw` и в
//! `cargo test --workspace` (другой набор фич `flate2`), на macOS, Linux и Windows (CI
//! координатора). Обновление `flate2`, `zlib-rs`, `png`, `subsetter` в `Cargo.lock`
//! пересчитывает эти хеши тем же коммитом; расхождение между сборками или машинами —
//! остановка.
mod common;

use common::scenes;
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Сцена 1 (часть 1).
const PART1: &str = "8a0debfa193661a82fb2bf7d9e6bfc10d4dd26397600844ddb438125056bf084";

/// Сцена 2 (часть 2).
const PART2: &str = "15091eed5cc3fb8d98e31f8b814aba2d5bec4415ef6ab0e944c028a93e6f879f";

#[test]
fn part1_same_bytes_and_golden() {
    let first = scenes::part1().bytes();
    let second = scenes::part1().bytes();
    assert_eq!(first, second, "две сборки сцены в одном процессе");
    assert_eq!(hex(&first), PART1, "эталон сцены 1");
}

#[test]
fn part2_same_bytes_and_golden() {
    let first = scenes::part2().bytes();
    let second = scenes::part2().bytes();
    assert_eq!(first, second, "две сборки сцены в одном процессе");
    assert_eq!(hex(&first), PART2, "эталон сцены 2");
}

/// Сцена 3 (часть 3, A10 без изображений).
const PART3: &str = "281b006cf2da2ad215cac38f62aff47e7a4b538ca6d09ce8a1531f71f938add1";

/// Сцена 4 (часть 4): листы A10 с JPEG и PNG, трафарет и сырые выборки.
const PART4: &str = "fd2bb8cc8ba0f9c20b896349aaa462b38b2ea1a4beef9fb2b6b25b204a0a3727";

/// Подмножество `pdfetest-sans.ttf` для строки «Hello Привет» (стабильность `subsetter`).
const SUBSET: &str = "4dafe845385493f8fc7b0a3035b29b409a0bca7a211f62c867230f45dcdd5b58";

#[test]
fn part3_same_bytes_and_golden() {
    let first = scenes::part3().bytes();
    let second = scenes::part3().bytes();
    assert_eq!(first, second, "две сборки сцены в одном процессе");
    assert_eq!(hex(&first), PART3, "эталон сцены 3");
}

#[test]
fn part4_same_bytes_and_golden() {
    let first = scenes::part4().bytes();
    let second = scenes::part4().bytes();
    assert_eq!(first, second, "две сборки сцены в одном процессе");
    assert_eq!(hex(&first), PART4, "эталон сцены 4");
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
        "эталон подмножества"
    );
}
