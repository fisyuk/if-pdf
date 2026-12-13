//! T1 of brief S1-181 P1: two paths to one proof image. `proof_image_max_k` gives the image built
//! from `preview_max_k` with the same arguments (`Preview::rgb`, `Preview::image()` with alpha,
//! `gray_from_composite` of `Preview::cmyk`), with the same k, warnings and skips.

use ifpdf_model::{Bytes, Document, Limits, Page};
use ifpdf_preview::{
    PreviewOptions, Samples, gray_from_composite, preview_max_k, proof_image_max_k,
};
use ifpdf_render::{Error, Options, Window};

/// A one-page PDF: `media`, the colour spaces `/S0`, `/S1`, `/S2` and `content`.
fn pdf(media: &str, content: &str) -> Vec<u8> {
    let sep = |name: &str, c0: &str, c1: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [{c0}] \
             /C1 [{c1}] /N 1 >>]"
        )
    };
    let spaces = format!(
        "/ColorSpace << /S0 {} /S1 {} /S2 {} >>",
        sep("Spot0", "0 0 0 0", "0 0.6 1 0"),
        sep("Spot1", "0 0 0 0", "0.7 0 0.2 0"),
        // One result for four alternate components: the plate has no CMYK equivalent.
        sep("Bad", "0", "0.7"),
    );
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] /Resources << {spaces} >> \
             /Contents 4 0 R >>"
        ),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Process and spot fills, a stroke, paper left around them (the alpha); the page height in
/// points is fractional, so the grids of k × dpi and dpi are shifted (d ≠ 0).
const CONTENT: &str = "0.2 0.5 0 0.1 k 3 3 30 20 re f \
    /S0 cs 0.8 scn 20 10 30 25 re f /S1 cs 0.5 scn 35 20 20 20 re f \
    1 0 0 0 k 10 30 m 40 45 l 5 40 l h f 0 0 0 1 K 1.3 w 2 2 m 58 44 l S";
const MEDIA: &str = "0 0 61.3 47.6";

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &Limits::default()).unwrap()
}

fn options(transparent: bool, pass_rows: u32) -> PreviewOptions {
    let mut render = Options::new(72);
    render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
    render.pass_rows = pass_rows;
    PreviewOptions {
        render,
        antialias: true,
        transparent,
    }
}

/// Both paths with the same arguments; their image, k, warnings and skips are equal. Returns the
/// warning codes.
fn same(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
    samples: Samples,
) -> Vec<&'static str> {
    let new = proof_image_max_k(doc, page, o, max_k, samples).unwrap();
    let old = preview_max_k(doc, page, o, max_k).unwrap();
    let data = match samples {
        Samples::Rgb => old.rgb.clone(),
        Samples::Rgba => old.image().data,
        Samples::Gray => gray_from_composite(&old.cmyk, &o.render.profiles).unwrap(),
    };
    let what = format!("{samples:?} k ≤ {max_k}, pass_rows {}", o.render.pass_rows);
    assert_eq!(
        (new.image.width, new.image.height, new.image.samples, new.k),
        (old.width, old.height, samples, old.k),
        "{what}"
    );
    assert!(new.image.data == data, "{what}: the pixels differ");
    assert_eq!(
        format!("{:?}", new.warnings),
        format!("{:?}", old.warnings),
        "{what}"
    );
    assert_eq!(
        format!("{:?}", new.skipped),
        format!("{:?}", old.skipped),
        "{what}"
    );
    new.warnings.iter().map(|w| w.code).collect()
}

#[test]
fn rgb_one_pass_and_several() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    for max_k in [1u8, 4] {
        // One pass, then passes of 7 raster rows: across the k-blocks and the shift d.
        for pass_rows in [0u32, 7] {
            same(&doc, &page, &options(false, pass_rows), max_k, Samples::Rgb);
        }
    }
}

#[test]
fn rgba_several_passes() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    same(&doc, &page, &options(true, 7), 4, Samples::Rgba);
}

#[test]
fn gray_several_passes() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    same(&doc, &page, &options(false, 7), 4, Samples::Gray);
}

#[test]
fn rgb_window() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    let mut o = options(false, 0);
    o.render.window = Some(Window {
        x: 5,
        y: 7,
        width: 30,
        height: 20,
    });
    same(&doc, &page, &o, 4, Samples::Rgb);
}

#[test]
fn plate_without_equivalent_in_draft() {
    let doc = open(pdf(
        MEDIA,
        &format!("{CONTENT} /S2 cs 1 scn 8 8 20 12 re f"),
    ));
    let page = doc.page(1).unwrap().unwrap();
    let mut o = options(false, 0);
    o.render.draft = true;
    let codes = same(&doc, &page, &o, 4, Samples::Rgb);
    assert!(codes.contains(&ifpdf_preview::NO_EQUIVALENT), "{codes:?}");
}

#[test]
fn samples_must_agree_with_transparent() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    for (transparent, samples) in [
        (true, Samples::Rgb),
        (true, Samples::Gray),
        (false, Samples::Rgba),
    ] {
        let got = proof_image_max_k(&doc, &page, &options(transparent, 0), 4, samples);
        assert!(
            matches!(got, Err(Error::Options(_))),
            "{transparent} {samples:?}"
        );
    }
}
