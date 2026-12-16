//! Brief S1-177 P1, T1: a window of a page (W1). Every window is compared with the crop of the
//! whole-page render of the same options; both are computed here, and a pixel outside the page
//! raster is compared with the unpainted value of the same render.

mod common;

use std::sync::Arc;

use common::*;
use ifpdf_render::{
    Bits, KeptDocument, Media, Options, Plane, Plates, Process, Profiles, Samples, Window,
};

/// W1: the refusals of a window — out of range, and with `page_space`, a fixed or fitted canvas,
/// `smooth_mask` or `screen` — are `render.options`; the same options without the window render.
#[test]
fn window_options() {
    let doc = open(&Pdf::new("0 0 20 10", "0 0 0 1 k 0 0 10 10 re f").bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let max = ifpdf_raster::MAX_SIDE;
    let window = |x: i32, y: i32, width: u32, height: u32| Window {
        x,
        y,
        width,
        height,
    };
    let refused = |options: &Options, why: &str| {
        let error = ifpdf_render::render(&doc, &page, options).expect_err(why);
        assert_eq!(error.code(), "render.options", "{why}: {error}");
    };
    let side = max as i32;
    for bad in [
        window(0, 0, 0, 5),
        window(0, 0, 5, 0),
        window(0, 0, max + 1, 5),
        window(0, 0, 5, max + 1),
        window(-side - 1, 0, 5, 5),
        window(0, -side - 1, 5, 5),
        window(side + 1, 0, 5, 5),
        window(0, side + 1, 5, 5),
    ] {
        let mut options = Options::new(72);
        options.window = Some(bad);
        refused(&options, &format!("{bad:?}"));
    }
    let good = window(-side, side, 5, 5);
    let mut options = Options::new(72);
    options.window = Some(good);
    ifpdf_render::render(&doc, &page, &options).expect("a window at the range edge");
    type Set = fn(&mut Options);
    let with: [(&str, Set); 5] = [
        ("page_space", |o| o.page_space = true),
        ("Media::Fixed", |o| {
            o.media = Media::Fixed {
                width: 20.0,
                height: 10.0,
            }
        }),
        ("Media::Fit", |o| {
            o.media = Media::Fit {
                width: 20.0,
                height: 10.0,
            }
        }),
        ("smooth_mask", |o| o.smooth_mask = true),
        ("screen", |o| {
            o.screen = true;
            o.bits = ifpdf_render::Bits::Sixteen;
        }),
    ];
    for (name, set) in with {
        let mut options = Options::new(72);
        set(&mut options);
        ifpdf_render::render(&doc, &page, &options)
            .unwrap_or_else(|e| panic!("{name} without a window: {e}"));
        options.window = Some(window(2, 2, 5, 5));
        refused(&options, name);
    }
}

/// The page of the families: 144 × 108 pt, at 100 ppi 200 × 150 pixels.
const MEDIA: &str = "0 0 144 108";
const PPI: u32 = 100;

/// Family 1: nonzero and even-odd curves, zero-width lines, a wide stroke with round joins,
/// dashes, a `W n` clip.
const FILLS: &str = "q 72 50 m 112 50 112 104 72 104 c 32 104 32 50 72 50 c W n \
    0 0.8 0.3 0 k 0 0 144 108 re f Q \
    0.1 0.6 0.2 0 k 10.3 8.7 m 60.2 95.1 l 120.5 12.4 l 30 70 140 40 30 20.6 c h f \
    0 0.5 0.9 0.1 k 20.4 20.2 m 130.7 90.3 l 130.2 20.9 l 20.1 89.6 l h f* \
    0 w 0 0 0 1 K 5.2 100.4 m 139.3 60.7 l S 0.5 0.1 37.8 106.5 m 38.1 0.3 l S \
    12 w 1 j 0.7 0 0 0.2 K 30.2 30.6 m 70.4 80.1 l 110.9 30.3 l S \
    2.3 w [7 3 2 3] 1.5 d 0.3 0.3 0 0 K 10.6 50.2 m 134.1 58.8 l 100.3 100.7 l S";

/// Family 3: the image draws (objects 5 to 10 of [`images_objects`]).
const IMAGES: &str = "q 21.02 2.2 -4.7 15.77 14.6 29.3 cm /Im1 Do Q \
    q 14.4 0 0 10.8 100.3 5.1 cm /Im2 Do Q \
    q 30.2 0 0 20.1 60.7 60.3 cm /Im3 Do Q \
    q 0.2 0.9 0 0 k 25.3 0 0 25.1 110.2 70.6 cm /Im4 Do Q \
    q 40.4 0 0 30.2 5.3 70.1 cm /Im5 Do Q";

const IMAGES_RESOURCES: &str =
    "/XObject << /Im1 5 0 R /Im2 6 0 R /Im3 7 0 R /Im4 8 0 R /Im5 9 0 R >>";

/// Objects 5 to 10: an RGB image 4 × 3 (scaled up by 7.3 and skewed), a gray image 60 × 45 drawn
/// into 20 × 15 pixels (scaled down by 3), an interpolated image, a stencil mask, an image with
/// `/SMask` (object 10).
fn images_objects() -> Vec<Vec<u8>> {
    let rgb: Vec<u8> = (0..36u32).map(|k| (k * 71 % 256) as u8).collect();
    let gray: Vec<u8> = (0..60 * 45u32)
        .map(|k| ((k % 60) * 4 + (k / 60) * 3) as u8)
        .collect();
    let mask: Vec<u8> = vec![0x3c, 0x7e, 0xe7, 0xc3, 0xc3, 0xe7, 0x7e, 0x3c];
    let smask: Vec<u8> = (0..16u32).map(|k| (k * 17) as u8).collect();
    vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8",
            &rgb,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 60 /Height 45 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &gray,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 3 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 128, 255, 255, 128, 0],
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
             /BitsPerComponent 1",
            &mask,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /SMask 10 0 R",
            &rgb,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &smask,
        ),
    ]
}

/// The font of the text tests (`f1-nobytecode.ttf`, a Liberation Sans subset) as `/F1`.
fn font_objects(first: usize) -> (String, Vec<Vec<u8>>) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures/f1-nobytecode.ttf");
    let font = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    (
        format!(
            "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans \
             /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >> >>",
            first + 1
        ),
        vec![
            stream(&format!("/Length1 {}", font.len()), &font),
            format!(
                "<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
                 /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                 /CapHeight 700 /StemV 80 /FontFile2 {first} 0 R >>"
            )
            .into_bytes(),
        ],
    )
}

/// The families of T1: a name and the page.
fn family(name: &str) -> Pdf {
    match name {
        "fills" => Pdf::new(MEDIA, FILLS),
        "text" => {
            let mut pdf = Pdf::new(
                MEDIA,
                "BT /F1 24 Tf 0 Tr 0.9 0.1 0 0 k 10.37 70.61 Td (Window) Tj ET \
                 BT /F1 30 Tf 1 Tr 1.3 w 0 0 0 1 K 8.53 35.29 Td (Tiles) Tj ET \
                 q BT /F1 40 Tf 7 Tr 60.41 10.77 Td (Cut) Tj ET \
                 0 0.8 0.4 0 k 0 0 144 108 re f Q",
            );
            let (resources, objects) = font_objects(5);
            pdf.resources = resources;
            pdf.objects = objects;
            pdf
        }
        "images" => {
            let mut pdf = Pdf::new(MEDIA, IMAGES);
            pdf.resources = IMAGES_RESOURCES.into();
            pdf.objects = images_objects();
            pdf
        }
        "shadings" => shadings(),
        "tiling" => tiling(),
        "transparency" => transparency(),
        "spot" => {
            let mut pdf = Pdf::new(
                MEDIA,
                "0 0 1 0 k 10.2 10.6 90.3 60.1 re f /CS0 cs 0.7 scn 40.4 30.3 90.2 60.7 re f \
                 /GS gs 0.6 0 0 0 k 60.6 20.2 70.1 70.4 re f /CS0 cs 0.4 scn \
                 5.5 50.5 60.3 50.2 re f",
            );
            pdf.resources = "/ColorSpace << /CS0 [/Separation /Spot1 /DeviceCMYK \
                 << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >> \
                 /ExtGState << /GS << /OP true /op true /OPM 1 >> >>"
                .into();
            pdf
        }
        "rotate" => {
            let content = format!("q 0 1 -1 0 121 7 cm {FILLS} {IMAGES} Q");
            let mut pdf = Pdf::new("13 7 121 151", &content);
            pdf.page.push_str(" /CropBox [15 9 119 149] /Rotate 90");
            pdf.resources = IMAGES_RESOURCES.into();
            pdf.objects = images_objects();
            pdf
        }
        _ => unreachable!("{name}"),
    }
}

/// Family 4: shading types 1–7, each by `sh` in one cell of a 4 × 4 grid of 36 × 27 pt and as a
/// shading pattern in another; axial and radial with `/Extend`.
fn shadings() -> Pdf {
    let function = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 1 >>";
    let tri: Vec<u8> = vec![0, 10, 10, 0, 0, 240, 30, 128, 0, 120, 240, 255];
    let lattice: Vec<u8> = vec![10, 10, 0, 240, 20, 90, 0, 230, 170, 250, 240, 255];
    let mut coons = vec![0u8];
    for (x, y) in [
        (0, 0),
        (0, 85),
        (30, 170),
        (0, 255),
        (85, 225),
        (170, 255),
        (255, 255),
        (225, 170),
        (255, 85),
        (255, 0),
        (170, 30),
        (85, 0),
    ] {
        coons.extend([x, y]);
    }
    let mut tensor = coons.clone();
    for (x, y) in [(85, 85), (85, 170), (170, 170), (170, 85)] {
        tensor.extend([x, y]);
    }
    coons.extend([0u8, 80, 160, 255]);
    tensor.extend([255u8, 160, 80, 0]);
    let mesh = "/ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8";
    let decode = "/Decode [0 36 0 27 0 1]";
    let objects = vec![
        // 5: function-based.
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
           /Matrix [36 0 0 27 0 0] /Function 12 0 R >>"
            .to_vec(),
        // 6: axial, extended both ways.
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [10.3 5.1 25.7 20.2] \
             /Extend [true true] /Function {function} >>"
        )
        .into_bytes(),
        // 7: radial, extended at the start.
        format!(
            "<< /ShadingType 3 /ColorSpace /DeviceCMYK /Coords [12.1 10.3 2.2 20.4 14.6 11.7] \
             /Extend [true false] /Function {function} >>"
        )
        .into_bytes(),
        // 8: free-form triangles.
        stream(
            &format!("/ShadingType 4 {mesh} /BitsPerFlag 8 {decode}"),
            &tri,
        ),
        // 9: lattice.
        stream(
            &format!("/ShadingType 5 {mesh} /VerticesPerRow 2 {decode}"),
            &lattice,
        ),
        // 10: Coons.
        stream(
            &format!("/ShadingType 6 {mesh} /BitsPerFlag 8 {decode}"),
            &coons,
        ),
        // 11: tensor.
        stream(
            &format!("/ShadingType 7 {mesh} /BitsPerFlag 8 {decode}"),
            &tensor,
        ),
        // 12: the function of shading 5.
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch pop dup 1 exch sub 0 0 }",
        ),
    ];
    let mut content = String::new();
    let mut shading = String::new();
    let mut patterns = String::new();
    for k in 0..7 {
        let (sx, sy) = ((k % 4) as f64 * 36.0, (k / 4) as f64 * 27.0);
        let (px, py) = (((k + 8) % 4) as f64 * 36.0, ((k + 8) / 4) as f64 * 27.0);
        shading.push_str(&format!("/Sh{k} {} 0 R ", k + 5));
        patterns.push_str(&format!(
            "/P{k} << /PatternType 2 /Shading {} 0 R /Matrix [1 0 0 1 {px} {py}] >> ",
            k + 5
        ));
        content.push_str(&format!(
            "q {sx} {sy} 36 27 re W n 1 0 0 1 {sx} {sy} cm /Sh{k} sh Q \
             q /Pattern cs /P{k} scn {} {} 34.3 25.6 re f Q ",
            px + 0.6,
            py + 0.7
        ));
    }
    let mut pdf = Pdf::new(MEDIA, &content);
    pdf.resources = format!("/Shading << {shading}>> /Pattern << {patterns}>>");
    pdf.objects = objects;
    pdf
}

/// Family 5: tiling patterns — coloured, uncoloured, a shading cell, a skewed lattice.
fn tiling() -> Pdf {
    let mut pdf = Pdf::new(
        MEDIA,
        "/Pattern cs /T1 scn 3.3 4.1 66.2 48.7 re f \
         /Cs cs 0.2 0.7 0 0 /T2 scn 74.6 4.4 66.1 48.3 re f \
         /Pattern cs /T3 scn 3.7 56.2 66.4 48.9 re f \
         /Pattern cs /T4 scn 74.2 56.6 66.3 48.1 re f",
    );
    pdf.resources = "/ColorSpace << /Cs [/Pattern /DeviceCMYK] >> \
        /Pattern << /T1 5 0 R /T2 6 0 R /T3 7 0 R /T4 8 0 R >>"
        .into();
    pdf.objects = vec![
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 7] /XStep 9.3 /YStep 7.6 \
             /Resources << >>",
            b"0 0.9 0.2 0 k 1 1 5 4 re f 0 0 0 1 K 0.7 w 0 0 m 9 7 l S",
        ),
        stream(
            "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 8 8] /XStep 8.4 /YStep 6.9 \
             /Resources << >>",
            b"4 1 m 7 7 l 1 7 l h f",
        ),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 12 10] /XStep 12 /YStep 10 \
             /Resources << /Shading << /S << /ShadingType 2 /ColorSpace /DeviceCMYK \
             /Coords [0 0 12 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0.9 0.4 0 0] /N 1 >> >> >> >>",
            b"0 0 12 10 re W n /S sh",
        ),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 \
             /Matrix [1.3 0.5 -0.6 1.1 2.2 1.7] /Resources << >>",
            b"0.5 0 0.8 0 k 0.5 0.5 3 2 re f",
        ),
    ];
    pdf
}

/// Family 6: a page group, `/BM /Multiply`, a knockout group, a luminosity soft mask with `/BC`,
/// an isolated group, `ca 0.5`.
fn transparency() -> Pdf {
    let mut pdf = Pdf::new(
        MEDIA,
        "0 0.6 0.9 0 k 5.5 5.5 133.3 97.4 re f \
         /M gs 0.8 0 0.1 0 k 20.3 10.2 60.4 50.6 re f \
         /A gs 0 0 0 0.7 k 60.1 40.3 70.6 50.2 re f \
         q /S gs /Fk Do Q q 1 0 0 1 70.3 5.6 cm /Fi Do Q",
    );
    pdf.page
        .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
    pdf.resources = "/ExtGState << /M << /BM /Multiply >> /A << /ca 0.5 >> \
        /S << /SMask << /S /Luminosity /G 7 0 R /BC [0.4] >> >> >> \
        /XObject << /Fk 5 0 R /Fi 6 0 R >>"
        .into();
    pdf.objects = vec![
        // 5: a knockout group.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
             /Group << /S /Transparency /K true >> /Resources << /ExtGState << \
             /H << /ca 0.6 >> >> >>",
            b"/H gs 0.9 0 0 0 k 10.2 50.3 50.6 40.1 re f 0 0.9 0 0 k 30.7 60.6 50.2 40.3 re f",
        ),
        // 6: an isolated group with a Multiply fill.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 60] \
             /Group << /S /Transparency /I true >> /Resources << /ExtGState << \
             /B << /BM /Multiply /ca 0.8 >> >> >>",
            b"0 0.4 0 0.2 k 2.3 2.4 40.1 30.6 re f /B gs 0.5 0 0.6 0 k 15.6 12.2 40.3 40.4 re f",
        ),
        // 7: the luminosity mask: a gray ramp in a part of the page.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            b"0.9 g 15.2 45.5 40.3 50.4 re f 0.2 g 35.6 55.3 30.7 30.2 re f",
        ),
    ];
    pdf
}

/// A configuration of T1: its name, the options and whether it renders by `render_rows`.
struct Config {
    name: &'static str,
    options: Options,
    rows: bool,
}

/// C0–C4 of T1.
fn configs() -> Vec<Config> {
    let base = Options::new(PPI);
    let mut c1 = base.clone();
    c1.bits = Bits::Sixteen;
    let mut c2 = base.clone();
    c2.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(ISOCOATED),
        Arc::from(SRGB),
    );
    c2.process = Process::Rgb;
    c2.alpha = true;
    let mut c3 = base.clone();
    c3.threads = 4;
    c3.band_rows = 7;
    let mut c4 = base.clone();
    c4.pass_rows = 5;
    vec![
        Config {
            name: "C0",
            options: base,
            rows: false,
        },
        Config {
            name: "C1",
            options: c1,
            rows: false,
        },
        Config {
            name: "C2",
            options: c2,
            rows: false,
        },
        Config {
            name: "C3",
            options: c3,
            rows: false,
        },
        Config {
            name: "C4",
            options: c4,
            rows: true,
        },
    ]
}

/// The plates of a render: [`ifpdf_render::render`], or the rows of
/// [`ifpdf_render::render_rows`] joined in the order the receiver gets them.
fn plates(doc: &ifpdf_model::Document, options: &Options, rows: bool) -> Plates {
    outcome(doc, options, rows).1
}

/// A render's whole `Rendered` as text (with `Spent::memory`; for `rows`, the last pass's) and its
/// plates as [`plates`] gives them.
fn outcome(doc: &ifpdf_model::Document, options: &Options, rows: bool) -> (String, Plates) {
    let page = doc.page(1).expect("page 1").expect("page");
    if !rows {
        let rendered =
            ifpdf_render::render(doc, &page, options).unwrap_or_else(|e| panic!("render: {e}"));
        return (format!("{rendered:?}"), rendered.plates);
    }
    let mut joined: Option<Plates> = None;
    let mut next = 0u32;
    let rendered = ifpdf_render::render_rows(doc, &page, options, &mut |y0, part| {
        assert_eq!(y0, next, "the receiver's rows follow on");
        next += part.height;
        match joined.as_mut() {
            None => joined = Some(part),
            Some(all) => {
                all.height += part.height;
                for (plane, more) in all.planes.iter_mut().zip(part.planes) {
                    assert_eq!(plane.name, more.name);
                    match (&mut plane.samples, more.samples) {
                        (Samples::U8(a), Samples::U8(b)) => a.extend(b),
                        (Samples::U16(a), Samples::U16(b)) => a.extend(b),
                        _ => panic!("bit depths of the passes differ"),
                    }
                }
            }
        }
        Ok(())
    })
    .unwrap_or_else(|e| panic!("render_rows: {e}"));
    let mut joined = joined.expect("rows");
    assert_eq!(
        next, rendered.plates.height,
        "all rows reached the receiver"
    );
    joined.height = next;
    (format!("{rendered:?}"), joined)
}

/// The crop of `whole` by `window`: a pixel past the page raster is the plate's `unpainted`
/// value by plate name (0 for a plate the blank page lacks).
fn crop(whole: &Plates, window: &Window, unpainted: &[(Vec<u8>, u16)]) -> Plates {
    let (w, h) = (whole.width as i64, whole.height as i64);
    let pick = |samples: &Samples, fill: u16| -> Samples {
        let at = |i: u32, j: u32| -> Option<usize> {
            let (x, y) = (
                i64::from(window.x) + i64::from(i),
                i64::from(window.y) + i64::from(j),
            );
            (x >= 0 && y >= 0 && x < w && y < h).then(|| (y * w + x) as usize)
        };
        let cells = (0..window.height).flat_map(|j| (0..window.width).map(move |i| (i, j)));
        match samples {
            Samples::U8(v) => Samples::U8(
                cells
                    .map(|(i, j)| at(i, j).map_or(fill as u8, |k| v[k]))
                    .collect(),
            ),
            Samples::U16(v) => Samples::U16(
                cells
                    .map(|(i, j)| at(i, j).map_or(fill, |k| v[k]))
                    .collect(),
            ),
        }
    };
    Plates {
        width: window.width,
        height: window.height,
        bits: whole.bits,
        planes: whole
            .planes
            .iter()
            .map(|plane| Plane {
                name: plane.name.clone(),
                samples: pick(
                    &plane.samples,
                    unpainted
                        .iter()
                        .find(|(name, _)| name.as_slice() == plane.name.as_bytes())
                        .map_or(0, |(_, v)| *v),
                ),
                equivalent: plane.equivalent,
            })
            .collect(),
        capacity: whole.capacity,
        free: whole.free,
        shared: whole.shared.as_ref().map(|s| pick(s, 0)),
    }
}

/// The first difference of two plate sets, for a short message.
fn first_difference(got: &Plates, want: &Plates) -> Option<String> {
    if (got.width, got.height, got.bits) != (want.width, want.height, want.bits) {
        return Some(format!(
            "size {}×{} {:?}, want {}×{} {:?}",
            got.width, got.height, got.bits, want.width, want.height, want.bits
        ));
    }
    let names = |p: &Plates| -> Vec<_> {
        p.planes
            .iter()
            .map(|plane| (plane.name.clone(), plane.equivalent))
            .collect()
    };
    if names(got) != names(want) {
        return Some(format!("plates {:?}, want {:?}", names(got), names(want)));
    }
    let samples = |s: &Samples| -> Vec<u16> {
        match s {
            Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
            Samples::U16(v) => v.clone(),
        }
    };
    let mut pairs: Vec<(String, Samples, Samples)> = got
        .planes
        .iter()
        .zip(&want.planes)
        .map(|(a, b)| {
            (
                format!("{:?}", a.name),
                a.samples.clone(),
                b.samples.clone(),
            )
        })
        .collect();
    match (&got.shared, &want.shared) {
        (Some(a), Some(b)) => pairs.push(("shared".into(), a.clone(), b.clone())),
        (None, None) => {}
        _ => return Some("the shared buffer differs".into()),
    }
    for (name, a, b) in pairs {
        let (a, b) = (samples(&a), samples(&b));
        if a.len() != b.len() {
            return Some(format!("{name}: {} samples, want {}", a.len(), b.len()));
        }
        if let Some(k) = (0..a.len()).find(|&k| a[k] != b[k]) {
            let n = a.iter().zip(&b).filter(|(x, y)| x != y).count();
            return Some(format!(
                "{name}: pixel ({}, {}) {} want {}, {n} samples differ",
                k % got.width as usize,
                k / got.width as usize,
                a[k],
                b[k]
            ));
        }
    }
    None
}

/// The windows of T1 on a W × H raster: the 4 × 4 partition cut at columns 0, 37, 38, 101, W and
/// rows 0, 23, 24, 90, H (16 tiles, row by row), then the three that cross the page edges.
fn windows(width: u32, height: u32) -> Vec<Window> {
    let cols = [0, 37, 38, 101, width];
    let rows = [0, 23, 24, 90, height];
    let mut out = Vec::new();
    for j in 0..4 {
        for i in 0..4 {
            out.push(Window {
                x: cols[i] as i32,
                y: rows[j] as i32,
                width: cols[i + 1] - cols[i],
                height: rows[j + 1] - rows[j],
            });
        }
    }
    let (w, h) = (width as i32, height as i32);
    out.push(Window {
        x: -7,
        y: -5,
        width: 40,
        height: 30,
    });
    out.push(Window {
        x: w - 20,
        y: h - 10,
        width: 50,
        height: 40,
    });
    out.push(Window {
        x: w + 3,
        y: 2,
        width: 5,
        height: 5,
    });
    out
}

/// T1 for one family: every configuration, each window equal to the crop of its whole page.
fn check_family(name: &str) {
    let pdf = family(name);
    let doc = Arc::new(open(&pdf.bytes()));
    let blank = open(
        &Pdf {
            content: Vec::new(),
            ..pdf.clone()
        }
        .bytes(),
    );
    for config in configs() {
        let whole = plates(&doc, &config.options, config.rows);
        let empty = plates(&blank, &config.options, config.rows);
        let unpainted: Vec<(Vec<u8>, u16)> = empty
            .planes
            .iter()
            .map(|plane| {
                let v = match &plane.samples {
                    Samples::U8(v) => u16::from(v[0]),
                    Samples::U16(v) => v[0],
                };
                (plane.name.as_bytes().to_vec(), v)
            })
            .collect();
        let all = windows(whole.width, whole.height);
        let chosen: Vec<&Window> = if config.name == "C0" {
            all.iter().collect()
        } else {
            // The three crossing windows and the tiles (1, 1) and (2, 2).
            [16, 17, 18, 5, 10].iter().map(|&k| &all[k]).collect()
        };
        // L1 (brief S1-178 P2): every window again through one store, the first one cold, equals
        // its fresh render field by field; then the whole page.
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let through = |options: &Options| {
            let mut options = options.clone();
            options.kept = Some(kept.clone());
            options
        };
        let first = chosen.first().copied().copied();
        for (k, window) in chosen.into_iter().enumerate() {
            let mut options = config.options.clone();
            options.window = Some(*window);
            let (fresh, got) = outcome(&doc, &options, config.rows);
            let want = crop(&whole, window, &unpainted);
            if let Some(diff) = first_difference(&got, &want) {
                panic!("{name} {} {window:?}: {diff}", config.name);
            }
            let before = kept.stats();
            let (served, _) = outcome(&doc, &through(&options), config.rows);
            assert_eq!(served, fresh, "{name} {} {window:?}: kept", config.name);
            // The T1 change (brief S1-215 P4 (C)): after the first window of the level, each window
            // through the store is served by exactly one of the page record and the prepared page.
            // C4 is outside: its windows of more than five rows take several passes, and `run`
            // puts a page record and a prepared page only from a render in one pass on the fill
            // list (`run`'s put, `Device::capture`).
            if config.name != "C4" && k > 0 {
                let after = kept.stats();
                let gained = (after.page_hits - before.page_hits)
                    + (after.prepared_hits - before.prepared_hits);
                assert_eq!(gained, 1, "{name} {} {window:?}: {after:?}", config.name);
            }
        }
        // A window at another level is not served by the prepared page of this one.
        if config.name != "C4"
            && let Some(window) = first
        {
            let mut options = config.options.clone();
            options.ppi = 2 * PPI;
            options.window = Some(window);
            let before = kept.stats().prepared_hits;
            let (served, _) = outcome(&doc, &through(&options), config.rows);
            let (fresh, _) = outcome(&doc, &options, config.rows);
            assert_eq!(
                served, fresh,
                "{name} {} {window:?}: other level",
                config.name
            );
            let stats = kept.stats();
            assert_eq!(
                stats.prepared_hits, before,
                "{name} {}: {stats:?}",
                config.name
            );
        }
        let (fresh, _) = outcome(&doc, &config.options, config.rows);
        let (served, _) = outcome(&doc, &through(&config.options), config.rows);
        assert_eq!(served, fresh, "{name} {}: the whole page kept", config.name);
        // C4's windows of one to five rows take one pass, the others several (L3): no record.
        // A window that cuts an image draw (brief S1-207 P1, T2) or a path's rows (brief S1-215
        // P2) keeps a record for its own held area only: the first chosen window rendered once
        // more through the store is a page hit.
        if config.name != "C4"
            && let Some(window) = first
        {
            let mut options = config.options.clone();
            options.window = Some(window);
            let before = kept.stats().page_hits;
            let (served, _) = outcome(&doc, &through(&options), config.rows);
            let (fresh, _) = outcome(&doc, &options, config.rows);
            assert_eq!(
                served, fresh,
                "{name} {} {window:?}: kept again",
                config.name
            );
            let stats = kept.stats();
            assert_eq!(
                stats.page_hits,
                before + 1,
                "{name} {}: {stats:?}",
                config.name
            );
        }
    }
}

#[test]
fn window_fills() {
    check_family("fills");
}

#[test]
fn window_text() {
    check_family("text");
}

#[test]
fn window_images() {
    check_family("images");
}

#[test]
fn window_shadings() {
    check_family("shadings");
}

#[test]
fn window_tiling() {
    check_family("tiling");
}

#[test]
fn window_transparency() {
    check_family("transparency");
}

#[test]
fn window_spot() {
    check_family("spot");
}

#[test]
fn window_rotate() {
    check_family("rotate");
}

/// W1: a `MAX_SIDE` × `MAX_SIDE` window at the default limits is refused by a limit before any
/// window-sized buffer (a window-sized allocation before the check would be a bomb), by the
/// render and by the streaming render.
#[test]
fn huge_window_refused() {
    let doc = open(&Pdf::new("0 0 20 10", "0 0 0 1 k 0 0 10 10 re f").bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let max = ifpdf_raster::MAX_SIDE;
    let mut options = Options::new(72);
    options.window = Some(Window {
        x: 0,
        y: 0,
        width: max,
        height: max,
    });
    let error = ifpdf_render::render(&doc, &page, &options).expect_err("a huge window");
    assert_eq!(error.code(), "render.limit", "{error}");
    let mut rows = 0u64;
    let error = ifpdf_render::render_rows(&doc, &page, &options, &mut |_, part| {
        rows += u64::from(part.height);
        Ok(())
    })
    .expect_err("a huge window by rows");
    assert_eq!(error.code(), "render.limit", "{error}");
    assert_eq!(rows, 0, "no rows before the refusal");
    // A 1000 × 1000 window crossing the page's top edge at `limits.memory` = 1 MiB (diff review
    // P1, finding 1): its padding past the page is memory too. The render holds the window's
    // plates (4 MB of CMYK) and is refused by `memory`; the streaming render sends every part,
    // the padding included, within the limit.
    options.limits.memory = 1 << 20;
    options.window = Some(Window {
        x: -490,
        y: -500,
        width: 1000,
        height: 1000,
    });
    let error = ifpdf_render::render(&doc, &page, &options).expect_err("a window over memory");
    assert!(
        matches!(error, ifpdf_render::Error::Limit { what: "memory", .. }),
        "{error}"
    );
    let memory = options.limits.memory;
    let mut rows = 0u32;
    ifpdf_render::render_rows(&doc, &page, &options, &mut |_, part| {
        let bytes: u64 = part
            .planes
            .iter()
            .map(|plane| match &plane.samples {
                Samples::U8(v) => v.len() as u64,
                Samples::U16(v) => 2 * v.len() as u64,
            })
            .sum();
        assert!(bytes <= memory, "a part of {} rows: {bytes} B", part.height);
        rows += part.height;
        Ok(())
    })
    .unwrap_or_else(|e| panic!("render_rows: {e}"));
    assert_eq!(rows, 1000, "every window row reached the receiver");
}

/// The samples of an unpainted pixel per plate: those of a page without content.
fn unpainted_of(pdf: &Pdf, options: &Options) -> Vec<(Vec<u8>, u16)> {
    let blank = open(
        &Pdf {
            content: Vec::new(),
            ..pdf.clone()
        }
        .bytes(),
    );
    plates(&blank, options, false)
        .planes
        .iter()
        .map(|plane| {
            let v = match &plane.samples {
                Samples::U8(v) => u16::from(v[0]),
                Samples::U16(v) => v[0],
            };
            (plane.name.as_bytes().to_vec(), v)
        })
        .collect()
}

/// T1 of brief S1-207 P1: on C0 and C2 the window's warnings, repairs and skipped kinds equal the
/// page's, and its plates the page's crop. `want`: a text the page's notes hold on C0.
fn check_notes(name: &str, pdf: &Pdf, window: Window, want: &str) {
    check_notes_in(name, pdf, window, want, false);
}

/// [`check_notes`] with the 'draft' `draft` on C0 and C2 (T3 (b) of brief S1-230 P1: outside the
/// draft a shading's function fault refuses the render).
fn check_notes_in(name: &str, pdf: &Pdf, window: Window, want: &str, draft: bool) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let notes =
        |r: &ifpdf_render::Rendered| format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.skipped);
    for mut config in configs()
        .into_iter()
        .filter(|c| matches!(c.name, "C0" | "C2"))
    {
        config.options.draft = draft;
        let whole = ifpdf_render::render(&doc, &page, &config.options)
            .unwrap_or_else(|e| panic!("{name} {}: {e}", config.name));
        if config.name == "C0" {
            assert!(
                notes(&whole).contains(want),
                "{name}: the page holds no {want:?}: {}",
                notes(&whole)
            );
        }
        let mut options = config.options.clone();
        options.window = Some(window);
        let got = ifpdf_render::render(&doc, &page, &options)
            .unwrap_or_else(|e| panic!("{name} {} window: {e}", config.name));
        assert_eq!(notes(&got), notes(&whole), "{name} {}: notes", config.name);
        let want = crop(&whole.plates, &window, &unpainted_of(pdf, &config.options));
        if let Some(diff) = first_difference(&got.plates, &want) {
            panic!("{name} {} {window:?}: {diff}", config.name);
        }
    }
}

/// The page of T1 (S1-207 P1): `content` over a fill inside the window, `objects` from 5.
fn notes_page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let content = format!("0 0.6 0.2 0 k 80 10 60 60 re f {content}");
    let mut pdf = Pdf::new(MEDIA, &content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf
}

/// The window of T1: page pixels 110–170 × 40–100 (the page is 200 × 150).
const NOTES_WINDOW: Window = Window {
    x: 110,
    y: 40,
    width: 60,
    height: 60,
};

/// T1 (a): an image with its own `/SMask` and a `/Mask` stream wholly outside the window, clipped
/// to its own square (so that the clip, which `draw` reads, lies outside the window too): the
/// window keeps the page's note that the `/SMask` cancels the `/Mask`.
#[test]
fn image_notes_smask_over_mask() {
    let rgb: Vec<u8> = (0..48u32).map(|k| (k * 53 % 256) as u8).collect();
    let smask: Vec<u8> = (0..16u32).map(|k| (k * 15) as u8).collect();
    let pdf = notes_page(
        "q 8 30 40 40 re W n 40 0 0 40 8 30 cm /Im Do Q",
        "/XObject << /Im 5 0 R >>",
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /SMask 6 0 R /Mask 7 0 R",
                &rgb,
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
                &smask,
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ImageMask true \
                 /BitsPerComponent 1",
                &[0x50, 0xa0, 0x50, 0xa0],
            ),
        ],
    );
    check_notes("smask over mask", &pdf, NOTES_WINDOW, "cancels the /Mask");
}

/// T1 (b), the Ts1 count: a DeviceGray image whose mid gray (K = 1 − g against the gs curve)
/// lies outside the window after its first row, its white elsewhere.
#[test]
fn image_notes_gray() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![split_image(
            "/DeviceGray",
            "/Intent /Perceptual",
            &[255],
            &[128],
        )],
    );
    check_notes("gray", &pdf, NOTES_WINDOW, "1 − g");
    check_cut("gray", &pdf, NOTES_WINDOW);
}

/// T1-cut of brief S1-215 P1: on C0 the window samples fewer pixels than the page. Its page does
/// not compose and its fill is not cut, so only the image's sampling differs: the valued draw is
/// cut.
fn check_cut(name: &str, pdf: &Pdf, window: Window) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let pixels = |options: &Options| {
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent.pixels
    };
    let options = Options::new(PPI);
    let whole = pixels(&options);
    let mut windowed = options.clone();
    windowed.window = Some(window);
    let got = pixels(&windowed);
    assert!(
        got < whole,
        "{name}: the window's pixels {got}, the page's {whole}"
    );
}

/// T1 (b), the first evaluation: an `ICCBased` image whose profile is not read, wholly outside
/// the window: its note comes from the space's preparation, which the window's cut draw makes
/// on its first row.
#[test]
fn image_notes_first_evaluation() {
    let pdf = notes_page(
        "q 40 0 0 40 8 30 cm /Im Do Q",
        "/XObject << /Im 5 0 R >>",
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace [/ICCBased 6 0 R] \
                 /BitsPerComponent 8",
                &[10, 200, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120],
            ),
            stream("/N 3 /Alternate /DeviceRGB", b"not a profile"),
        ],
    );
    check_notes("first evaluation", &pdf, NOTES_WINDOW, "pdf.");
}

/// T1 (c): an image inside a tiling cell, an image mask alone inside another cell, and an image
/// mask inside a cached Type 3 glyph, all cut by the window: they paint outside page coordinates
/// and are not cut. The lone mask's cell is first executed once in its own frame (the cell sample
/// of S1-49, part 3, rule 7), away from the window: cut there, it would leave the sample empty.
#[test]
fn image_notes_cell_and_glyph() {
    let rgb: Vec<u8> = (0..48u32).map(|k| (k * 29 % 256) as u8).collect();
    let mut glyph = b"1000 0 0 0 1000 1000 d1 q 1000 0 0 1000 0 0 cm \
        BI /W 8 /H 8 /IM true /BPC 1 ID "
        .to_vec();
    glyph.extend_from_slice(&[0x0f, 0x3c, 0xf0, 0xc3, 0x0f, 0x3c, 0xf0, 0xc3]);
    glyph.extend_from_slice(b" EI Q");
    let mut cell = b"0.2 0.7 0 0 k q 13 0 0 11 0 0 cm BI /W 8 /H 8 /IM true /BPC 1 ID ".to_vec();
    cell.extend_from_slice(&[0x0f, 0x3c, 0xf0, 0xc3, 0x0f, 0x3c, 0xf0, 0xc3]);
    cell.extend_from_slice(b" EI Q");
    let pdf = notes_page(
        "q /Pattern cs /P scn 60 30 70 50 re f Q \
         q /Pattern cs /P2 scn 90 40 50 40 re f Q \
         BT /T3 18 Tf 0.9 0 0.1 0 k 4 52 Td (aaaaaaa) Tj ET",
        "/Pattern << /P 6 0 R /P2 9 0 R >> /Font << /T3 7 0 R >>",
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8",
                &rgb,
            ),
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 13 11] /XStep 13 \
                 /YStep 11 /Resources << /XObject << /Im 5 0 R >> >>",
                b"q 13 0 0 11 0 0 cm /Im Do Q",
            ),
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
               /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 8 0 R >> \
               /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
               /LastChar 97 /Widths [1100] >>"
                .to_vec(),
            stream("", &glyph),
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 13 11] /XStep 13 \
                 /YStep 11 /Resources << >>",
                &cell,
            ),
        ],
    );
    check_notes("cell and glyph", &pdf, NOTES_WINDOW, "");
}

/// A 2 × 2 image of `components` per sample: its first row and its right column `a`, the sample
/// of its second row and left column `n`. Drawn by [`SPLIT_DRAW`], the left column lies outside
/// [`NOTES_WINDOW`] and the right column crosses it, so a window cut through the image never
/// samples `n` after the first row (T1 (b) of S1-207 P1).
fn split_samples(a: &[u8], n: &[u8]) -> Vec<u8> {
    [a, a, n, a].concat()
}

/// The placement of the split image: page pixels 28–167 × 53–122.
const SPLIT_DRAW: &str = "q 100 0 0 50 20 20 cm /Im Do Q";

/// The split image's dictionary over `space`.
fn split_image(space: &str, extra: &str, a: &[u8], n: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace {space} \
             /BitsPerComponent 8 {extra}"
        ),
        &split_samples(a, n),
    )
}

/// T1 (b), `INDEX_NOTE`: an Indexed image whose index after `/Decode` (1.506) rounds otherwise
/// than gs truncates it, only in the sample outside the window.
#[test]
fn image_notes_indexed() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![split_image(
            "[/Indexed /DeviceRGB 3 <ff0000 00ff00 0000ff 808080>]",
            "/Decode [0 3]",
            &[0],
            &[128],
        )],
    );
    check_notes("indexed", &pdf, NOTES_WINDOW, "Indexed index after /Decode");
    check_cut("indexed", &pdf, NOTES_WINDOW);
}

/// The gray image of T2 (S1-215 P1), object 5: 4 × 3, white except 128 in its first and last
/// columns on image rows 1 and 2 (under `/Perceptual` every tone but white raises the K = 1 − g
/// mark).
fn steps_gray() -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Intent /Perceptual",
        &[255, 255, 255, 255, 128, 255, 255, 128, 128, 255, 255, 128],
    )
}

/// T2 of S1-215 P1 on one page and its windows, on C0: the plates equal the page's crop and the
/// notes the page's, which hold every text of `wants`; with `fewer`, each window samples fewer
/// pixels.
fn check_steps(name: &str, pdf: &Pdf, windows: &[Window], wants: &[&str], fewer: bool) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let notes =
        |r: &ifpdf_render::Rendered| format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.skipped);
    let render = |options: &Options| {
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
        (
            result.unwrap_or_else(|e| panic!("{name}: {e}")),
            spent.pixels,
        )
    };
    let options = Options::new(PPI);
    let (whole, whole_pixels) = render(&options);
    for want in wants {
        assert!(
            notes(&whole).contains(want),
            "{name}: the page holds no {want}: {}",
            notes(&whole)
        );
    }
    let unpainted = unpainted_of(pdf, &options);
    for (k, window) in windows.iter().enumerate() {
        let mut windowed = options.clone();
        windowed.window = Some(*window);
        let (got, pixels) = render(&windowed);
        assert_eq!(notes(&got), notes(&whole), "{name} w{}: notes", k + 1);
        let want = crop(&whole.plates, window, &unpainted);
        if let Some(diff) = first_difference(&got.plates, &want) {
            panic!("{name} w{} {window:?}: {diff}", k + 1);
        }
        if fewer {
            assert!(
                pixels < whole_pixels,
                "{name} w{}: the window's pixels {pixels}, the page's {whole_pixels}",
                k + 1
            );
        }
    }
}

/// T2 of brief S1-215 P1. Page 1, the page `deep` in miniature: two copies of a form whose
/// transparency group draws the gray image (composed onto the plates: the `1 − g` mark) and over
/// it an Indexed image with its own `/SMask`, each under a luminosity soft mask whose `/G` group
/// (`/CS /DeviceCMYK`) draws an Indexed image with `/Decode [0 3]` (its note only in its outer
/// columns) and over it the gray image, both converted to the mask's gray; beside them a
/// DeviceCMYK image and a DeviceCMYK image with a `/SMask`. Page 2, without transparency: the gray image turned by 90°
/// (`Landscape`, painted by the phase B `Rows`) and by 30° (a skew, not cut). The windows: w1
/// through the first copy or the 90° image, w2 missing every image, w3 through the second copy or
/// the 30° image, each holding only samples of the middle two columns of the images it crosses.
#[test]
fn image_steps() {
    let window = |x: i32, y: i32, width: u32, height: u32| Window {
        x,
        y,
        width,
        height,
    };
    let mut first = Pdf::new(
        MEDIA,
        "q 1 0 0 1 10 60 cm /M gs /Fm Do Q q 1 0 0 1 60 60 cm /M gs /Fm Do Q \
         q 40 0 0 30 10 10 cm /C Do Q q 40 0 0 30 60 10 cm /Cs Do Q",
    );
    first.resources = "/ExtGState << /M << /SMask << /S /Luminosity /G 9 0 R >> >> >> \
        /XObject << /Fm 6 0 R /C 10 0 R /Cs 11 0 R >>"
        .into();
    let cmyk: Vec<u8> = (0..48u32).map(|k| (k * 37 % 256) as u8).collect();
    let soft = [255u8, 200, 150, 100, 220, 180, 140, 90, 250, 170, 130, 60];
    first.objects = vec![
        steps_gray(),
        // 6: the form with a transparency group.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 30] /Group << /S /Transparency >> \
             /Resources << /XObject << /Gi 5 0 R /Ix 7 0 R >> >>",
            b"q 40 0 0 30 0 0 cm /Gi Do Q q 40 0 0 30 0 0 cm /Ix Do Q",
        ),
        // 7: the Indexed image with its own `/SMask`, the identity `/Decode`.
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 \
             /ColorSpace [/Indexed /DeviceCMYK 1 <00000000c0408020>] /BitsPerComponent 8 \
             /Decode [0 255] /SMask 8 0 R",
            &[0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1, 0],
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &soft,
        ),
        // 9: the luminosity mask's group.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 30] \
             /Group << /S /Transparency /CS /DeviceCMYK >> \
             /Resources << /XObject << /Gi 5 0 R /Id 13 0 R >> >>",
            b"q 40 0 0 30 0 0 cm /Id Do Q q 40 0 0 30 0 0 cm /Gi Do Q",
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8",
            &cmyk,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8 /SMask 12 0 R",
            &cmyk,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &soft,
        ),
        // 13: the mask's Indexed image; 128 (index 1.506 after `/Decode`, `image_notes_indexed`)
        // only in its outer columns, on image rows 1 and 2; 0, 85, 170 and 255 give whole indexes.
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 \
             /ColorSpace [/Indexed /DeviceCMYK 3 <00000000c0408020208040c0000000ff>] \
             /BitsPerComponent 8 /Decode [0 3]",
            &[0, 85, 170, 255, 128, 170, 85, 128, 128, 0, 255, 128],
        ),
    ];
    // The copies' middle two columns: page pixels 27.8–55.6 and 97.2–125, rows 25–66.7.
    check_steps(
        "page 1",
        &first,
        &[
            window(29, 20, 25, 52),
            window(150, 5, 40, 30),
            window(99, 20, 25, 52),
        ],
        &["1 − g", "Indexed index after /Decode"],
        false,
    );
    let mut second = Pdf::new(
        MEDIA,
        "q 0 40 -30 0 50 10 cm /G Do Q q 34.64 20 -15 25.98 100 20 cm /G Do Q",
    );
    second.resources = "/XObject << /G 5 0 R >>".into();
    second.objects = vec![steps_gray()];
    // The 90° image's middle two columns: page pixel rows 94.4–122.2, its rows 27.8–69.4; the
    // 30° image's centre (152.5, 90.3) in its row 1 and columns 1 and 2.
    check_steps(
        "page 2",
        &second,
        &[
            window(20, 96, 60, 25),
            window(5, 5, 20, 20),
            window(150, 88, 6, 6),
        ],
        &["1 − g"],
        true,
    );
}

/// T1 (b), Ts2: a Lab image with a D65 white point; its black is the same relative to either
/// white, its saturated sample (outside the window) is not.
#[test]
fn image_notes_lab() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![split_image(
            "[/Lab << /WhitePoint [0.9505 1 1.089] >>]",
            "/Decode [0 100 0 100 0 0]",
            &[0, 0, 0],
            &[128, 255, 0],
        )],
    );
    check_notes("lab", &pdf, NOTES_WINDOW, "Lab always relative to D50");
}

/// T1 (b), Ts3: a CalRGB image; its black is the same by either gamma, its colour (outside the
/// window) is not.
#[test]
fn image_notes_cal() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![split_image(
            "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]",
            "",
            &[0, 0, 0],
            &[200, 60, 120],
        )],
    );
    check_notes("cal", &pdf, NOTES_WINDOW, "CAT02");
}

/// T1 (b), C10: a DeviceRGB image on a page whose group space is an ICCBased RGB other than the
/// page's RGB (gamma 1.8, ISO 32000-2 §11.7.2): each of its colours is counted, the one outside
/// the window too.
#[test]
fn image_notes_group_cie() {
    let profile = ifpdf_color::transform_api::cal_profile_bytes(
        [0.9642, 1.0, 0.8249],
        [0.0; 3],
        &[1.8, 1.8, 1.8],
        Some([
            0.4361, 0.2225, 0.0139, 0.3851, 0.7169, 0.0971, 0.1431, 0.0606, 0.7141,
        ]),
    );
    let mut pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![
            split_image("/DeviceRGB", "", &[0, 0, 0], &[200, 60, 120]),
            stream("/N 3", &profile),
        ],
    );
    pdf.page
        .push_str(" /Group << /S /Transparency /CS [/ICCBased 6 0 R] >>");
    check_notes("group cie", &pdf, NOTES_WINDOW, "11.7.2: in a group");
}

/// T1 (b), the C10 rule's boundary (the coordinator's ruling of 2026-12-14): a DeviceCMYK image
/// under a page group `/CS /DeviceCMYK` (a Device group space does not block the cut), and the
/// same page with a `/DefaultCMYK` other than the output profile, which remaps the group space
/// (ISO 32000-2 §8.6.5.6): each with the window equal to the page and with a window inside it.
#[test]
fn image_notes_group_device() {
    let page = Window {
        x: 0,
        y: 0,
        width: 200,
        height: 150,
    };
    for (label, defaults, want) in [
        ("group device", "", ""),
        (
            "group device default",
            " /ColorSpace << /DefaultCMYK [/ICCBased 6 0 R] >>",
            "/DefaultCMYK is applied",
        ),
    ] {
        let mut pdf = notes_page(
            SPLIT_DRAW,
            &format!("/XObject << /Im 5 0 R >>{defaults}"),
            vec![
                split_image("/DeviceCMYK", "", &[0, 0, 0, 0], &[200, 60, 120, 30]),
                stream("/N 4", PSO),
            ],
        );
        pdf.page
            .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        for window in [page, NOTES_WINDOW] {
            check_notes(label, &pdf, window, want);
        }
    }
}

/// T1 (b), a Separation through its alternate: in a luminosity soft mask the spot takes its Lab
/// alternate (D65 white), whose saturated sample lies outside the window.
#[test]
fn image_notes_separation() {
    let pdf = notes_page(
        "q /M gs 0 0 0 1 k 0 0 144 108 re f Q",
        "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>",
        vec![
            split_image(
                "[/Separation /Spot [/Lab << /WhitePoint [0.9505 1 1.089] >>] 7 0 R]",
                "",
                &[0],
                &[255],
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
                 /Group << /S /Transparency /CS /DeviceGray >> \
                 /Resources << /XObject << /Im 5 0 R >> >>",
                SPLIT_DRAW.as_bytes(),
            ),
            b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [50 100 0] /N 1 >>".to_vec(),
        ],
    );
    check_notes(
        "separation",
        &pdf,
        NOTES_WINDOW,
        "Lab always relative to D50",
    );
}

/// T1 (b), a colour key: an image whose profile is not read, its first row and right column
/// hidden by the key, its one shown sample outside the window: the space is prepared (and
/// noted) only when that sample is evaluated.
#[test]
fn image_notes_color_key() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![
            split_image(
                "[/ICCBased 6 0 R]",
                "/Mask [0 10 0 10 0 10]",
                &[0, 0, 0],
                &[200, 60, 120],
            ),
            stream("/N 3 /Alternate /DeviceRGB", b"not a profile"),
        ],
    );
    check_notes("color key", &pdf, NOTES_WINDOW, "pdf.");
}

/// The row window of brief S1-215 P2's tests: page rows 50 to 100 of 150, under half of them,
/// so variant (B) cuts as (A).
const ROWS_WINDOW: Window = Window {
    x: 0,
    y: 50,
    width: 200,
    height: 50,
};

/// A page of `media` drawing the transparency group form 5 whose content is `group`.
fn group_page(media: &str, content: &str, group: &str, resources: &str) -> Pdf {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/XObject << /G 5 0 R >>".into();
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [{media}] /Group << /S /Transparency >> \
             /Resources << {resources} >>"
        ),
        group.as_bytes(),
    )];
    pdf
}

/// The tall page of T-sites: 144 × 432 pt, 200 × 600 pixels at [`PPI`].
const TALL: &str = "0 0 144 432";

/// The window of T-sites: page rows 250 to 300 of 600, so a closure round of 64 rows stays under
/// half of the bar's range.
const SITES_WINDOW: Window = Window {
    x: 0,
    y: 250,
    width: 200,
    height: 50,
};

/// T-sites of brief S1-215 P2: each path site builds only the window's rows. On C0 and C2 the
/// window's notes equal the page's and its plates the page's crop; on C0 the opaque sites (1)
/// to (4) spend less `work` than the page. (5) is a stroke painted by a shading pattern whose
/// `/ExtGState` raises a warning, wholly outside the window's rows: it is not cut, so the window
/// keeps the warning.
#[test]
fn path_sites_cut() {
    // (1) A tall slanted bar (`Chains`, rows 17 to 586) with a second subpath beside it at rows
    // 220 to 240 and 310 to 330, so the closure stops inside the page's rows.
    let bar = "0 0.6 0.2 0 k 60 10 m 90 10 l 110 420 l 80 420 l h \
               20 260 m 40 260 l 40 273 l 20 273 l h 120 195 m 140 195 l 140 208 l 120 208 l h f";
    // (2) A zigzag of segments 7 pt (about 10 rows) tall.
    let zigzag: String = (0..60)
        .map(|i| {
            let (x, y) = (if i % 2 == 0 { 20 } else { 40 }, 10 + 7 * i);
            format!("{x} {y} {} ", if i == 0 { "m" } else { "l" })
        })
        .collect::<String>()
        + "S";
    let zigzag = format!("3 w 0 0 0 1 K {zigzag}");
    let tall = |content: &str| Pdf::new(TALL, content);
    let group = |content: &str| group_page(TALL, "/G Do", content, "");
    let pages = [
        ("fill", tall(bar)),
        ("stroke", tall(&zigzag)),
        ("group fill", group(bar)),
        ("group stroke", group(&zigzag)),
    ];
    for (name, pdf) in &pages {
        check_notes(name, pdf, SITES_WINDOW, "");
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let work = |options: &Options| {
            let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
            result.unwrap_or_else(|e| panic!("{name}: {e}"));
            spent.work
        };
        let options = Options::new(PPI);
        let mut windowed = options.clone();
        windowed.window = Some(SITES_WINDOW);
        let (whole, got) = (work(&options), work(&windowed));
        assert!(
            got < whole,
            "{name}: the window's work {got}, the page's {whole}"
        );
    }
    let mut pdf = tall("/Pattern CS /P SCN 4 w 20 10 m 120 15 l S");
    pdf.resources = "/Pattern << /P 5 0 R >>".into();
    pdf.objects = vec![
        b"<< /PatternType 2 /ExtGState << /TR /Default >> /Shading << /ShadingType 2 \
           /ColorSpace /DeviceGray /Coords [0 0 144 0] /Function << /FunctionType 2 \
           /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>"
            .to_vec(),
    ];
    check_notes("pattern stroke", &pdf, SITES_WINDOW, "/TR /Default");
}

/// T-double of brief S1-215 P2: a fill at `/ca 0.5` in a transparency group whose path has a
/// notch narrower than a pixel only in rows 11 to 32, outside the window: the compositor's repeat
/// reads the whole path, so the window is not cut and keeps the page's `DOUBLE_PAINT` note.
#[test]
fn double_paint_not_cut() {
    let pdf = group_page(
        MEDIA,
        "/G Do",
        "/H gs 0.9 0 0 0 k 20 5 m 100 5 l 100 100 l 60.3 100 l 60.1 85 l 59.9 100 l 20 100 l h f",
        "/ExtGState << /H << /ca 0.5 >> >>",
    );
    check_notes("double", &pdf, ROWS_WINDOW, "a narrow notch");
}

/// T-serve of brief S1-215 P2, one store: a small opaque fill (page rows 73 to 95); window H1
/// holds its rows whole (an uncut record), H2 cuts them. H2 through the store equals H2 fresh
/// field by field, and H1 again is a page hit. Step 7 (variant (B)): H3, rows 0 to 80 of 150 (over
/// half) and cutting the fill's rows, after H1 is a page hit equal to H3 fresh field by field.
#[test]
fn row_extent_serves() {
    let doc = Arc::new(open(
        &Pdf::new(MEDIA, "0 0.6 0.2 0 k 60 40 20 15 re f").bytes(),
    ));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let at = |y: i32, store: bool| {
        let mut options = Options::new(PPI);
        options.window = Some(Window { y, ..ROWS_WINDOW });
        if store {
            options.kept = Some(kept.clone());
        }
        outcome(&doc, &options, false).0
    };
    let (h1, h2) = (60, 80);
    assert_eq!(at(h1, true), at(h1, false), "H1");
    assert_eq!(at(h2, true), at(h2, false), "H2");
    assert_eq!(kept.stats().page_hits, 0, "{:?}", kept.stats());
    assert_eq!(at(h1, true), at(h1, false), "H1 again");
    assert_eq!(kept.stats().page_hits, 1, "{:?}", kept.stats());
    let mut h3 = Options::new(PPI);
    h3.window = Some(Window {
        y: 0,
        height: 80,
        ..ROWS_WINDOW
    });
    let fresh = outcome(&doc, &h3, false).0;
    h3.kept = Some(kept.clone());
    assert_eq!(outcome(&doc, &h3, false).0, fresh, "H3");
    assert_eq!(kept.stats().page_hits, 2, "{:?}", kept.stats());
}

/// T-op of brief S1-215 P4: on `options` (a CMYK device) the window's notes equal the page's and
/// its plates the page's crop.
fn check_crop(name: &str, pdf: &Pdf, window: Window, options: &Options) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let notes =
        |r: &ifpdf_render::Rendered| format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.skipped);
    let whole =
        ifpdf_render::render(&doc, &page, options).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut windowed = options.clone();
    windowed.window = Some(window);
    let got = ifpdf_render::render(&doc, &page, &windowed)
        .unwrap_or_else(|e| panic!("{name} window: {e}"));
    assert_eq!(notes(&got), notes(&whole), "{name}: notes");
    let want = crop(&whole.plates, &window, &unpainted_of(pdf, options));
    if let Some(diff) = first_difference(&got.plates, &want) {
        panic!("{name} {window:?}: {diff}");
    }
}

/// The put window of T-op's and T-clip's served pair (brief S1-215 P4 (C)): rows 40 to 99, under
/// half of the page's rows, missing the drawings outside [`ROWS_WINDOW`]. It holds more rows than
/// the served [`ROWS_WINDOW`]: a culled drawing takes the shortcut only where the limits leave it
/// no less room than in the put (its walker's checks pass where they passed), and a window's
/// planes take room.
const SERVED_WINDOW: Window = Window {
    x: 0,
    y: 40,
    width: 200,
    height: 60,
};

/// After (C) (brief S1-215 P4): [`SERVED_WINDOW`] through a store puts the prepared page; then
/// [`ROWS_WINDOW`] through the store is served by it and equals its fresh render field by field.
fn check_served(name: &str, pdf: &Pdf, options: &Options) {
    check_served_pair(name, pdf, options, (SERVED_WINDOW, ROWS_WINDOW));
}

/// The window `put` through a store puts the prepared page; then `served` through the store is
/// served by it and equals its fresh render field by field.
fn check_served_pair(name: &str, pdf: &Pdf, options: &Options, (put, served): (Window, Window)) {
    let doc = Arc::new(open(&pdf.bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut first = options.clone();
    first.window = Some(put);
    first.kept = Some(kept.clone());
    outcome(&doc, &first, false);
    let before = kept.stats().prepared_hits;
    let mut second = options.clone();
    second.window = Some(served);
    let (fresh, _) = outcome(&doc, &second, false);
    second.kept = Some(kept.clone());
    let (served, _) = outcome(&doc, &second, false);
    assert_eq!(served, fresh, "{name}: served");
    let stats = kept.stats();
    assert_eq!(stats.prepared_hits, before + 1, "{name}: {stats:?}");
}

/// The overprinted stroke of T-op, page rows 15 to 21, wholly outside [`ROWS_WINDOW`].
/// Bevel joins: the prepared page's box of a stroke (brief S1-215 P4 (C)) widens a miter join's by
/// its limit, so with the default limit of 10 the box would reach the windows' rows.
const OP_STROKE: &str = "/O gs 1 0 0 0 K 4 w 2 j 10 95 m 130 95 l S";

/// The fill of T-op inside [`ROWS_WINDOW`], in `/BM /CompatibleOverprint` without `op`: painted
/// only once an object with `op` was drawn (measurement S1-20, rule 4).
const CO_FILL: &str = "/C gs 0 1 0 0 k 20 45 40 20 re f";

/// T-op of brief S1-215 P4 (A), C0: in a transparency group an overprinted stroke wholly outside
/// the window's rows (cut by (A)), then the fill inside it that only `op_seen` paints. (1) The
/// stroke is visible: the window paints the fill as the page does. (2) The stroke is clipped away
/// by a triangle whose box holds the stroke's rows and whose area misses it: the uncut runs are
/// empty, so neither paints the fill.
#[test]
fn overprint_cut() {
    let resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> \
                     /C << /BM /CompatibleOverprint >> >>";
    let pages = [
        ("visible", format!("q {OP_STROKE} Q {CO_FILL}")),
        (
            "clipped",
            format!("q 100 60 m 144 60 l 144 100 l h W n {OP_STROKE} Q {CO_FILL}"),
        ),
    ];
    for (name, group) in &pages {
        let pdf = group_page(MEDIA, "/G Do", group, resources);
        check_crop(name, &pdf, ROWS_WINDOW, &Options::new(PPI));
        check_served(name, &pdf, &Options::new(PPI));
    }
}

/// The page of T-mem (brief S1-221 P1), 144 pt (200 pixels) wide and `height` pt tall: under
/// `/G` (overprint on, `ca` 1, Normal) one stroke of 36 vertical lines of the page's height, then
/// one fill of 36 rectangles 1 pt wide of the page's height. `/U` is never set: it makes the page
/// composed (`research/27` §1: a sign counts whether used or not).
fn overprint_page(height: u32) -> Pdf {
    let lines: String = (0..36)
        .map(|i| {
            let x = 1.5 + 4.0 * f64::from(i);
            format!("{x} 0 m {x} {height} l ")
        })
        .collect();
    let rects: String = (0..36)
        .map(|i| format!("{} 0 1 {height} re ", 3 + 4 * i))
        .collect();
    let content = format!("/G gs 0 0 0 1 K 1 w {lines}S 1 0 0 0 k {rects}f");
    let mut pdf = Pdf::new(&format!("0 0 144 {height}"), &content);
    pdf.resources = "/ExtGState << /G << /OP true /op true /OPM 1 >> /U << /ca 0.5 >> >>".into();
    pdf
}

/// T-mem of brief S1-221 P1: S1-215 P4 (A) cuts an overprinted composed stroke and fill to the
/// window's rows, so a window of the same 16 rows spends no more on a page of 2000 rows than on a
/// page of 200 (at most 2 ×); built over the page's clip, their row records grow with the page's
/// height. The tall page is composed (else `path_cut` cuts before reading overprint), and its
/// window's plates and notes equal the page's crop (a window that drops the paths spends less).
#[test]
fn overprint_window_memory() {
    let window = Window {
        x: 0,
        y: 0,
        width: 200,
        height: 16,
    };
    let (short, tall) = (overprint_page(144), overprint_page(1440));
    let memory = |name: &str, pdf: &Pdf| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        if name == "tall" {
            let composed = ifpdf_render::compositor_enabled(
                &doc,
                &page,
                true,
                &std::collections::BTreeSet::new(),
            );
            assert!(composed.expect("compositor"), "{name}: not composed");
        }
        let mut options = Options::new(PPI);
        options.window = Some(window);
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent.memory
    };
    let (low, high) = (memory("short", &short), memory("tall", &tall));
    assert!(
        high <= 2 * low,
        "the tall page's window spends {high} bytes, the short page's {low}"
    );
    check_crop("overprint memory", &tall, window, &Options::new(PPI));
}

/// The page of T-clip (brief S1-215 P4 (B)) in a transparency group: a star clip over the window
/// with a fill inside the window's rows, a fill and an overprinted stroke outside them; a second
/// clip of 23 points, with a vertex beyond the fixed range where `far`, whose two fills lie
/// outside [`ROWS_WINDOW`] and outside both windows of the half pair.
fn clip_page(far: bool) -> Pdf {
    let star = "72 104 m 42.61 13.55 l 119.55 69.45 l 24.45 69.45 l 101.39 13.55 l h W n";
    let zigzag: Vec<String> = (0..20)
        .map(|i| format!("{} {:.1} l", 5 + (i % 2) * 5, 3.0 + f64::from(i) * 5.1))
        .collect();
    let spike = if far { "10000000 54 l" } else { "100 54 l" };
    let second = format!("5 3 m {} 60 105 l {spike} 60 3 l h W n", zigzag.join(" "));
    let group = format!(
        "q {star} 0 0 1 0 k 50 45 40 20 re f 0 1 0 0 k 50 80 40 15 re f \
         /O gs 1 0 0 0 K 4 w 50 15 m 100 15 l S Q \
         q {second} 0 0 0 1 k 20 85 30 10 re f 20 5 30 10 re f Q"
    );
    group_page(
        MEDIA,
        "/G Do",
        &group,
        "/ExtGState << /O << /OP true /op true /OPM 1 >> >>",
    )
}

/// T-clip of brief S1-215 P4 (B), C0: paths outside the window leave their clips unbuilt where
/// no output reads them. The window equals the page's crop, the far vertex's `pdf.gs_limit`
/// warning included; under an `edges` limit between the second clip's points and every other
/// path's, the window is refused as the page is; a window of half the rows cuts nothing, so the
/// second of a half pair is a page hit.
#[test]
fn clip_unbuilt() {
    let options = Options::new(PPI);
    check_crop("clip", &clip_page(true), ROWS_WINDOW, &options);
    check_served("clip", &clip_page(true), &options);
    // Without the vertex beyond the fixed range the second clip stays unbuilt: its fills take the
    // shortcut under its box, and the served window builds it no more than its fresh render.
    check_served("clip near", &clip_page(false), &options);
    let doc = open(&clip_page(false).bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut limited = Options::new(PPI);
    limited.limits.edges = 16;
    let whole = ifpdf_render::render(&doc, &page, &limited).map(|_| ());
    assert!(whole.is_err(), "the page under the edges limit");
    limited.window = Some(ROWS_WINDOW);
    let windowed = ifpdf_render::render(&doc, &page, &limited).map(|_| ());
    assert_eq!(format!("{windowed:?}"), format!("{whole:?}"), "edges");
    let doc = Arc::new(open(&clip_page(true).bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let half = |y: i32, height: u32| {
        let mut options = Options::new(PPI);
        options.window = Some(Window {
            y,
            height,
            ..ROWS_WINDOW
        });
        options.kept = Some(kept.clone());
        outcome(&doc, &options, false).0
    };
    half(40, 80);
    let hits = kept.stats().page_hits;
    half(35, 90);
    assert_eq!(kept.stats().page_hits, hits + 1, "{:?}", kept.stats());
}

/// The exactness of (B) for strokes (coordinator's ruling 3, S1-215 P4), C0 at 72 ppi: under a
/// triangle clip whose widest row ends at x = 60.5 (its area's box ends at column 61, the box of
/// [`ifpdf_raster::clip::clip_bound`] too), two thin strokes outside the window's rows, both
/// outside the clip's area: one whose box (half the width and half a pixel past its line) ends
/// at 61.25, past the clip's box, is not drawn at all; one whose box reaches 60.75 is drawn, so
/// it counts in the note of strokes by the standard (ISO 32000-2 10.7.4: a thin width marks
/// every pixel it touches), as on the page.
#[test]
fn clip_box_reach() {
    let content =
        "q 10 98 m 60.5 98 l 10 68 l h W n 0.5 w 62 96 m 62 78 l S 61.5 96 m 61.5 78 l S Q";
    let pdf = Pdf::new(MEDIA, content);
    let options = Options::new(72);
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let whole = ifpdf_render::render(&doc, &page, &options).expect("page");
    assert!(!whole.warnings.is_empty(), "the thin stroke's note");
    let window = Window {
        x: 0,
        y: 50,
        width: 144,
        height: 50,
    };
    check_crop("reach", &pdf, window, &options);
}

/// T-box of brief S1-215 P4 (C), C0, on the tall page (600 rows at [`PPI`]): a horizontal stroke
/// 10 device pixels wide with butt caps whose path lies on row 296, 4 pixels above window B's
/// first row 300, paints that row (its box without the stroke's reach, the path ± 2, misses B by
/// 2 rows); a fill on rows 120 to 179 lies inside window A's rows and outside B's. A through a
/// store puts the prepared page with the stroke's outside work; B through the store is served by
/// it and equals B fresh, and B fresh is the page's crop. The diff review of P4: a second page has
/// a V stroke 40 pixels wide with the triangular join (`4 j`) whose vertex lies on row 265, 35
/// rows above B's first row: its join reaches B within 2 × the half-width (the raster stroker's
/// factor at `4 j`), but its box at √2 × the half-width and the pad misses B.
#[test]
fn stroke_box_reach() {
    let strokes = [
        ("box", "q 0 0 0 1 K 7.2 w 0 J 10 218.88 m 130 218.88 l S Q"),
        (
            "triangle",
            "q 0 0 0 1 K 28.8 w 0 J 4 j 10 244.8 m 70 241.2 l 130 244.8 l S Q",
        ),
    ];
    let options = Options::new(PPI);
    let a = Window {
        x: 0,
        y: 100,
        width: 200,
        height: 100,
    };
    let b = Window {
        x: 0,
        y: 300,
        width: 200,
        height: 100,
    };
    for (label, stroke) in strokes {
        let pdf = Pdf::new(TALL, &format!("{stroke} 0 1 0 0 k 20 302.4 100 43.2 re f"));
        check_crop(label, &pdf, b, &options);
        check_served_pair(label, &pdf, &options, (a, b));
    }
}

/// The security review of S1-215 P4 step 3, C0: under a chain of `depth` equal triangle clips,
/// `fills` fills outside [`ROWS_WINDOW`]'s rows leave the chain unbuilt; the window's work.
fn chain_work(depth: usize, fills: usize) -> u64 {
    let clips = "0 0 m 144 0 l 72 108 l h W n ".repeat(depth);
    let drawn = "0 0 0 1 k 20 5 30 10 re f ".repeat(fills);
    let pdf = Pdf::new(MEDIA, &format!("q {clips}{drawn}Q"));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(PPI);
    options.window = Some(ROWS_WINDOW);
    let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
    result.unwrap_or_else(|e| panic!("{depth} clips, {fills} fills: {e}"));
    spent.work
}

/// The security review of S1-215 P4 step 3: the boxes of an unbuilt clip chain are computed once
/// per node, not per drawing, and charged to the page's work. More drawings cost as much under 40
/// clips as under one; the same drawings cost more under 40 clips than under one.
#[test]
fn clip_chain_linear() {
    let more = |depth| chain_work(depth, 60) - chain_work(depth, 30);
    assert_eq!(
        more(40),
        more(1),
        "30 more drawings under 40 clips and under one"
    );
    assert!(
        chain_work(40, 30) > chain_work(1, 30),
        "the chain's boxes in the page's work"
    );
}

/// The screen of the coordinator's decision 7 (brief S1-215 P4): page rows 20 to 109, a window
/// of a fill list (a window of the whole page renders without one and puts nothing).
const SCREEN: Window = Window {
    x: 0,
    y: 20,
    width: 200,
    height: 90,
};

/// The strip of the coordinator's decision 7 (brief S1-215 P4): page rows 50 to 69.
const STRIP: Window = Window {
    x: 0,
    y: 50,
    width: 200,
    height: 20,
};

/// A fill of 1000 edges (its working memory above the strip's plates) inside [`STRIP`]'s rows
/// (page rows 53 to 69); with `clip`, under a triangle clip that no other drawing reads; with
/// `outside`, also a fill inside [`SCREEN`] and outside the strip (rows 82 to 98).
fn strip_page(clip: bool, outside: bool) -> Pdf {
    let zigzag: String = (0..1000)
        .map(|i| format!("{:.1} {} l ", 20.0 + f64::from(i) * 0.1, 58 + (i % 2) * 12))
        .collect();
    let clip = if clip {
        "30 58 m 72 70 l 114 58 l h W n "
    } else {
        ""
    };
    let mut content = format!("q {clip}0 1 0 0 k 20 58 m {zigzag}h f Q");
    if outside {
        content.push_str(" 0 0 1 0 k 10 37 60 12 re f");
    }
    Pdf::new(MEDIA, &content)
}

/// `options` with the window `window`, the memory limit `memory` and the store `kept`.
fn strip_options(window: Window, memory: u64, kept: Option<&KeptDocument>) -> Options {
    let mut options = Options::new(PPI);
    options.window = Some(window);
    options.limits.memory = memory;
    options.kept = kept.cloned();
    options
}

/// A render's result, `Spent` and content counters as text.
fn measured(doc: &ifpdf_model::Document, options: &Options) -> String {
    let page = doc.page(1).expect("page 1").expect("page");
    format!("{:?}", ifpdf_render::render_measured(doc, &page, options))
}

/// The coordinator's decision 7 (brief S1-215 P4), (c): the page key holds no memory limit. After
/// the screen through a store, the strip at the same level with a smaller `limits.memory` is
/// served by the prepared page, and equals its fresh render field by field.
#[test]
fn smaller_memory_served() {
    let doc = Arc::new(open(&strip_page(true, true).bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let memory = Options::new(PPI).limits.memory;
    measured(&doc, &strip_options(SCREEN, memory, Some(&kept)));
    let before = kept.stats();
    let fresh = measured(&doc, &strip_options(STRIP, memory / 2, None));
    let served = measured(&doc, &strip_options(STRIP, memory / 2, Some(&kept)));
    assert_eq!(served, fresh, "the strip through the store");
    let after = kept.stats();
    assert_eq!(
        after.page_hits + after.prepared_hits,
        before.page_hits + before.prepared_hits + 1,
        "{after:?}"
    );
}

/// The coordinator's decision 7 (brief S1-215 P4), (d): a strip that a store would serve charges
/// its own need to its own limit. `least` is the smallest memory limit at which the strip's fresh
/// render succeeds (found by halving); after the screen through a store, the strip through it
/// equals the fresh render at the screen's limit (first: a strip put through the store replaces
/// the screen's page record), is refused below `least` exactly as the fresh call, and at `least`
/// equals the fresh render. Three pages: the strip that the screen's page record serves under the
/// screen's limit (its drawing inside the strip's rows); with the clip, that the record does not
/// serve (a screen of half the page's rows or more leaves the clip's box uncounted, the strip
/// counts it); with the fill outside the strip, that the prepared page serves.
#[test]
fn smaller_memory_refused() {
    for (clip, outside) in [(false, false), (true, false), (true, true)] {
        let doc = Arc::new(open(&strip_page(clip, outside).bytes()));
        let page = doc.page(1).expect("page 1").expect("page");
        let memory = Options::new(PPI).limits.memory;
        let fits =
            |limit| ifpdf_render::render(&doc, &page, &strip_options(STRIP, limit, None)).is_ok();
        let (mut low, mut least) = (0u64, memory);
        assert!(fits(least) && !fits(low), "{clip} {outside}: the bounds");
        while least - low > 1 {
            let mid = low + (least - low) / 2;
            match fits(mid) {
                true => least = mid,
                false => low = mid,
            }
        }
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        measured(&doc, &strip_options(SCREEN, memory, Some(&kept)));
        for limit in [memory, least - 1, least] {
            let fresh = measured(&doc, &strip_options(STRIP, limit, None));
            let served = measured(&doc, &strip_options(STRIP, limit, Some(&kept)));
            assert_eq!(
                served, fresh,
                "{clip} {outside}: the strip at {limit} (least {least})"
            );
        }
    }
}

/// [`strip_options`] at the default memory limit with `threads` threads.
fn threaded(window: Window, threads: usize, kept: Option<&KeptDocument>) -> Options {
    let mut options = strip_options(window, Options::new(PPI).limits.memory, kept);
    options.threads = threads;
    options
}

/// The coordinator's decision 8 (brief S1-215 P4), (b): the page key holds no thread count. The
/// page's 150 rows are within one default band (`Options::band_rows` 0: about 4 MiB of band
/// buffers), so one thread and 4 threads paint [`SCREEN`] in one band of the fill list. After the
/// screen through a store with one thread, the screen with 4 threads is served by its page record,
/// and [`STRIP`] at the same level with 2 threads by its prepared page (the record does not serve
/// the strip: `smaller_memory_refused`'s third page); each equals its fresh render field by field.
#[test]
fn threads_served() {
    let doc = Arc::new(open(&strip_page(true, true).bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
    for (window, threads, record) in [(SCREEN, 4, true), (STRIP, 2, false)] {
        let before = kept.stats();
        let fresh = measured(&doc, &threaded(window, threads, None));
        let served = measured(&doc, &threaded(window, threads, Some(&kept)));
        assert_eq!(served, fresh, "{window:?} at {threads} threads");
        let after = kept.stats();
        let hits = |s: &ifpdf_render::KeptStats| match record {
            true => (s.page_hits, s.prepared_hits),
            false => (s.prepared_hits, s.page_hits),
        };
        assert_eq!(
            hits(&after),
            (hits(&before).0 + 1, hits(&before).1),
            "{window:?} at {threads} threads: {after:?}"
        );
    }
}

/// The coordinator's decision 8 (brief S1-215 P4), (A): the tile sample raster of a tiling
/// pattern is charged once per thread (`device/tiles.rs`), so a page record whose phase A charged
/// it serves only a render of its own thread count. After [`tiling`]'s [`SCREEN`] through a store
/// with one thread, the screen with 4 threads takes no page record (the prepared page replays its
/// calls on the render's own device, which charges its own threads); the record it puts serves the
/// next screen with 4 threads. Each equals the fresh 4-thread render field by field,
/// `Spent::memory` included.
#[test]
fn tiling_threads() {
    let doc = Arc::new(open(&tiling().bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
    let fresh = measured(&doc, &threaded(SCREEN, 4, None));
    for hits in [0, 1] {
        let before = kept.stats();
        let served = measured(&doc, &threaded(SCREEN, 4, Some(&kept)));
        assert_eq!(served, fresh, "the screen at 4 threads, page hits +{hits}");
        let after = kept.stats();
        assert_eq!(after.page_hits, before.page_hits + hits, "{after:?}");
    }
}

/// A page of one fill inside [`SCREEN`] after a path of 1000 line segments: with `clip`, the path
/// ends in `W n` and clips the fill; without, in `n`. The operators and operands are the same.
fn clip_copy_page(clip: bool) -> Pdf {
    let zigzag: String = (0..1000)
        .map(|i| format!("{:.1} {} l ", 20.0 + f64::from(i) * 0.1, 30 + (i % 2) * 60))
        .collect();
    let end = if clip { "W n" } else { "n" };
    let content = format!("q 10 60 m {zigzag}h {end} 0 1 0 0 k 20 40 100 40 re f Q");
    Pdf::new(MEDIA, &content)
}

/// The previous diff review of brief S1-215 P4, finding 2 (the coordinator's decision 5: the
/// prepared page is charged to the store's limit): a clip copy in the prepared page charges its
/// path's segments. [`SCREEN`] of the clipped and the unclipped [`clip_copy_page`], each through
/// its own store: the same calls but for the clip, so the prepared pages' held bytes differ by at
/// least the clip path's 1000 segments.
#[test]
fn clip_copy_charged() {
    let held = |clip: bool| {
        let doc = Arc::new(open(&clip_copy_page(clip).bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
        kept.stats()
    };
    let (clipped, plain) = (held(true), held(false));
    let segments = 1000 * std::mem::size_of::<ifpdf_content::Segment>() as u64;
    assert!(
        clipped.prepared_held >= plain.prepared_held + segments,
        "{segments}: {clipped:?} {plain:?}"
    );
}

/// The axial of T3 and T4 of brief S1-230 P1: along the page's width, extended both ways.
const AXIAL: &str = "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 144 0] \
    /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] \
    /C1 [0 0.3 1 0] /N 2.2 >> >>";

/// A page holding only `content`, its resources `resources`, objects from 5.
fn shading_page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let mut pdf = Pdf::new(MEDIA, content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf
}

/// T3 (a) of brief S1-230 P1: an axial pattern fill under `/ca 0.5` covering the window, whose
/// left edge (device x 20.7) puts its any-part column 20 outside its rounded point frame (from
/// x 21); every other edge lies on a pixel boundary. The window keeps the page's note that gs trims
/// that edge, which only spans outside the window give (D2 (iii)). T2 of brief S1-231 P1: the draw
/// is cut, the note is its probe's (D1), and the probe charges the page's colour work nothing.
#[test]
fn shading_notes_edge() {
    let pdf = shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 7.2 114.696 93.6 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /G << /ca 0.5 >> >>",
        vec![AXIAL.as_bytes().to_vec()],
    );
    check_notes("edge", &pdf, NOTES_WINDOW, "trims the edge");
    check_shading_work("edge", &pdf);
}

/// T2 of brief S1-231 P1, on C0: the window's `Spent::color` and `Spent::shade_pieces` are the
/// page's, so a cut draw's probe (D1) neither charges the converter nor counts its pieces.
fn check_shading_work(name: &str, pdf: &Pdf) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let spent = |window: Option<Window>| {
        let mut options = Options::new(PPI);
        options.window = window;
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent
    };
    let (got, whole) = (spent(Some(NOTES_WINDOW)), spent(None));
    assert_eq!(
        (got.color, got.shade_pieces),
        (whole.color, whole.shade_pieces),
        "{name}: the window's colour work and pieces, the page's"
    );
}

/// T3 of brief S1-231 P1: the page of [`shading_notes_edge`] with a pattern whose axial starts at
/// user x 60, unextended, and whose `/Background` paints the rest of the fill: only the background
/// paints the edge column 20 outside the frame. The window keeps the page's note, which the probe
/// gives from the background rows (D1).
#[test]
fn shading_notes_background() {
    let pdf = shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 7.2 114.696 93.6 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /G << /ca 0.5 >> >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [60 0 144 0] \
               /Extend [false false] /Background [0 0.2 0.6 0] /Function << /FunctionType 2 \
               /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 2.2 >> >>"
                .to_vec(),
        ],
    );
    check_notes("background", &pdf, NOTES_WINDOW, "trims the edge");
    // T2's assertion, as the brief's T3 names it. It guards nothing T2 does not: the probe stops
    // at its first background row, before any piece or function call, and the background colour
    // hits the device cache (R6 leaves it green).
    check_shading_work("background", &pdf);
}

/// The diff review of brief S1-231 P1, finding 1 (D1, D3): the page of
/// [`shading_notes_background`] with a `Separation` whose tint transform is valid at 0 (the first
/// colour) and faults at the `/Background` tint 0.5; `Spot` is unavailable, so the conversion runs
/// the tint transform and refuses the background (a draft draw stops there, painting nothing). The
/// window's probe must stop at the same place: its notes are the page's, which hold no edge note.
#[test]
fn shading_notes_refused() {
    let pdf = shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 7.2 114.696 93.6 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /G << /ca 0.5 >> >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace [/Separation /Spot /DeviceCMYK 6 0 R] \
               /Coords [60 0 144 0] /Extend [false false] /Background [0.5] /Function \
               << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.4] /N 1 >> >>"
                .to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ dup 0.4 gt { pop pop } { dup dup dup } ifelse }",
            ),
        ],
    );
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let notes =
        |r: &ifpdf_render::Rendered| format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.skipped);
    let mut options = configs()
        .into_iter()
        .find(|c| c.name == "C0")
        .expect("C0")
        .options;
    options.draft = true;
    options.unavailable = vec![b"Spot".to_vec()];
    let whole = ifpdf_render::render(&doc, &page, &options).expect("the page");
    options.window = Some(NOTES_WINDOW);
    let got = ifpdf_render::render(&doc, &page, &options).expect("the window");
    assert_eq!(notes(&got), notes(&whole), "the window's notes, the page's");
}

/// T3 (b) of brief S1-230 P1: a type 1 shading over the page whose type 4 function takes the
/// square root of 0.8 − y: it faults for the parameters of the page's rows above device row 30
/// (above the window) and paints elsewhere. The page stops at its first pixel; the window keeps
/// its repair and paints nothing either (D2 (i)). In the draft: outside it the fault refuses.
#[test]
fn shading_notes_type1() {
    let pdf = shading_page(
        "/Sh0 sh",
        "/Shading << /Sh0 5 0 R >>",
        vec![
            b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
               /Matrix [144 0 0 108 0 0] /Function 6 0 R >>"
                .to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0.8 exch sub sqrt pop dup 1 exch sub 0 0 }",
            ),
        ],
    );
    check_notes_in(
        "type 1",
        &pdf,
        NOTES_WINDOW,
        "function evaluation error",
        true,
    );
}

/// A Coons patch of T3 (c) in the 255 × 255 grid: its sides bent by `a`, its corner order turned by
/// `turn` quarters, its corner grays `grays` (in the order of the unturned corners).
fn coons_patch(a: i32, turn: usize, grays: [u8; 4]) -> Vec<u8> {
    let points = [
        (0, 0),
        (-a / 2, 85),
        (a, 170),
        (0, 255),
        (85, 255 - a / 2),
        (170, 255 + a / 3),
        (255, 255),
        (255 - a, 170),
        (255 + a / 2, 85),
        (255, 0),
        (170, a / 2),
        (85, -a / 3),
    ]
    .map(|(x, y)| (20 + x * 215 / 255, 20 + y * 215 / 255));
    let byte = |v: i32| v.clamp(0, 255) as u8;
    let mut data = vec![0u8];
    for k in 0..12 {
        let (x, y) = points[(k + 3 * turn) % 12];
        data.extend([byte(x), byte(y)]);
    }
    data.extend((0..4).map(|k| grays[(k + turn) % 4]));
    data
}

/// T3 (c) of brief S1-230 P1: an `sh` of one Coons patch with curved sides and four distinct
/// corner grays under a clip wholly left of the window. On the first page only the closing of a
/// top-level piece's side u0 draws a wedge whose gs colour differs, on the second only a closing
/// of a cut by v (`measurements.md`, 'T3 (c)'). The window keeps the page's note, which those
/// closings' pixels outside the window give (D1, uncut operations).
#[test]
fn shading_notes_list() {
    for (name, a, turn, grays) in [
        ("u0", 20, 1, [0, 80, 160, 255]),
        ("cut by v", 20, 0, [200, 40, 250, 90]),
    ] {
        let pdf = shading_page(
            "q 5 5 70 95 re W n 1 0 0 1 5 5 cm /Sh0 sh Q",
            "/Shading << /Sh0 5 0 R >>",
            vec![stream(
                "/ShadingType 6 /ColorSpace /DeviceGray /BitsPerCoordinate 8 \
                 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 70 0 95 0 1]",
                &coons_patch(a, turn, grays),
            )],
        );
        check_notes(name, &pdf, NOTES_WINDOW, "wedges at the joints");
    }
}

/// T3 (d) of brief S1-230 P1: the axial of `shading_rules.rs`'s
/// `huge_terms_under_clip_by_standard` (a CTM of 10⁶, its corners outside fixed) under a clip
/// wholly left of the window whose box does not start at 0. The window keeps the page's note,
/// which the fallback path's pixels outside the window give (D1, uncut operations).
#[test]
fn shading_notes_far() {
    let pdf = shading_page(
        "q 20 30 50 60 re W n 1000000 0 -1000000 1 0 0 cm /Sh0 sh Q",
        "/Shading << /Sh0 5 0 R >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 50 0 150] \
               /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] \
               /C0 [.2 0 0 0] /C1 [.8 0 0 0] /N 1 >> >>"
                .to_vec(),
        ],
    );
    check_notes("far", &pdf, NOTES_WINDOW, "corners outside fixed");
}

/// T4 of brief S1-230 P1, on C0: `page` with the rectangle `50 10 90 90` (holding [`NOTES_WINDOW`],
/// 4.3 times its area) and its reference with the window's own rectangle `79.2 36 43.2 43.2`.
/// (a) At the window their `Spent::pixels` differ by less than one window area: an uncut draw
/// counts its pixels outside the window, which the reference lacks. (b) The window's
/// `Spent::shade_pieces` is the whole page's: no piece is culled by the window.
fn check_shading_cut(name: &str, page: impl Fn(&str) -> Pdf) {
    let spent = |pdf: &Pdf, window: Option<Window>| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(PPI);
        options.window = window;
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent
    };
    let pdf = page("50 10 90 90");
    let got = spent(&pdf, Some(NOTES_WINDOW));
    let reference = spent(&page("79.2 36 43.2 43.2"), Some(NOTES_WINDOW));
    let area = u64::from(NOTES_WINDOW.width) * u64::from(NOTES_WINDOW.height);
    assert!(
        got.pixels.abs_diff(reference.pixels) < area,
        "{name}: the window's pixels {}, the reference's {}",
        got.pixels,
        reference.pixels
    );
    let whole = spent(&pdf, None);
    assert_eq!(
        got.shade_pieces, whole.shade_pieces,
        "{name}: the window's pieces, the page's"
    );
}

/// T4 of brief S1-230 P1: an axial `sh` under the rectangle as a clip.
#[test]
fn shading_cut_sh() {
    check_shading_cut("sh", |rect| {
        shading_page(
            &format!("q {rect} re W n /Sh0 sh Q"),
            "/Shading << /Sh0 5 0 R >>",
            vec![AXIAL.as_bytes().to_vec()],
        )
    });
}

/// The pattern fill page of T4: an axial pattern fill of `rect`.
fn shading_fill_page(rect: &str) -> Pdf {
    shading_page(
        &format!("/Pattern cs /P0 scn {rect} re f"),
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
        vec![AXIAL.as_bytes().to_vec()],
    )
}

/// T4 of brief S1-230 P1: an axial pattern fill of the rectangle.
#[test]
fn shading_cut_fill() {
    check_shading_cut("fill", shading_fill_page);
}

/// T4 of brief S1-230 P1: the pattern fill on a page with a CMYK transparency group at `ca` 1:
/// composed on CMYK plates.
#[test]
fn shading_cut_group() {
    check_shading_cut("group", |rect| {
        let mut pdf = shading_fill_page(rect);
        pdf.page
            .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        pdf
    });
}

/// T1 of brief S1-231 P1: the pattern fill under `/ca 0.5`, in a shading group whose note reads
/// spans leaving its frame: the draw is cut all the same (D1).
#[test]
fn shading_cut_edge() {
    check_shading_cut("edge", |rect| {
        let mut pdf = shading_fill_page(rect);
        let mut content = b"/G gs ".to_vec();
        content.extend_from_slice(&pdf.content);
        pdf.content = content;
        pdf.resources.push_str(" /ExtGState << /G << /ca 0.5 >> >>");
        pdf
    });
}
