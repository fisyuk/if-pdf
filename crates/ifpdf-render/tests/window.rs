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

/// The page of the families: 144 × 108 pt, at 100 dpi 200 × 150 pixels.
const MEDIA: &str = "0 0 144 108";
const DPI: u32 = 100;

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
    let base = Options::new(DPI);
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
        for window in chosen {
            let mut options = config.options.clone();
            options.window = Some(*window);
            let (fresh, got) = outcome(&doc, &options, config.rows);
            let want = crop(&whole, window, &unpainted);
            if let Some(diff) = first_difference(&got, &want) {
                panic!("{name} {} {window:?}: {diff}", config.name);
            }
            let (served, _) = outcome(&doc, &through(&options), config.rows);
            assert_eq!(served, fresh, "{name} {} {window:?}: kept", config.name);
        }
        let (fresh, _) = outcome(&doc, &config.options, config.rows);
        let (served, _) = outcome(&doc, &through(&config.options), config.rows);
        assert_eq!(served, fresh, "{name} {}: the whole page kept", config.name);
        // C4's windows of one to five rows take one pass, the others several (L3).
        if config.name != "C4" {
            let stats = kept.stats();
            assert!(stats.page_hits >= 1, "{name} {}: {stats:?}", config.name);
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
