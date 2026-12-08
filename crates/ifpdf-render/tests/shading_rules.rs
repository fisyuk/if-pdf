//! A2 S1-19 (part 2): the rules of shadings of types 2 and 3 without gs: relations, not numbers.
//! The rollbacks of the rules by hashes are `docs/tasks/S1-19/method/rollbacks.py`.

#[allow(dead_code)]
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[allow(dead_code)]
#[path = "shading/meshes.rs"]
mod meshes;

use cases::{FL, pattern_page, sh_page, t2, t3};
use common::*;
use ifpdf_render::{ColorKind, Error, Options, Rendered, Samples, render};

const MB: &str = "0 0 100 100";

fn draw(pdf: &[u8], draft: bool) -> Result<Rendered, Error> {
    draw_kind(pdf, draft, None)
}

/// [`draw`] with the S1-50 kind `kind` in the set (the gs rule of the kind).
fn draw_kind(pdf: &[u8], draft: bool, kind: Option<ColorKind>) -> Result<Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = Options::new(72);
    o.draft = draft;
    if let Some(kind) = kind {
        o.color_gs = o.color_gs.with(kind);
    }
    render(&doc, &page, &o)
}

/// Pixels with colourant on the plate `name`.
fn covered(r: &Rendered, name: &[u8]) -> Vec<bool> {
    let plate = r
        .plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == name)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(name)));
    match &plate.samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// §3.4: a shading pattern with `Extend` both ways and non-zero colours, a path fill: the same set
/// of pixels as a solid fill by the same path.
#[test]
fn pattern_covers_like_solid_fill() {
    let paths = [
        "10.3 12.7 60.6 50.2 re f",
        "10 10 m 90 15.5 l 45.25 88.8 l h f",
        "10 50 m 10 100 90 0 90 50 c 90 90 10 90 10 50 c f",
        "10 10 m 90 10 l 50 90 l h 30 30 m 70 30 l 50 70 l h f*",
    ];
    for (i, path) in paths.iter().enumerate() {
        for shading in [
            t2("/DeviceCMYK", "20 20 80 70", "true true", FL, ""),
            t3("/DeviceCMYK", "50 50 5 60 50 30", "true true", FL, ""),
        ] {
            let pattern = pattern_page(MB, &format!("/Pattern cs /P0 scn {path}"), "", &shading);
            let solid = Pdf::new(MB, &format!("1 0 0 0 k {path}")).bytes();
            let a = covered(&draw(&pattern, false).unwrap(), b"Cyan");
            let b = covered(&draw(&solid, false).unwrap(), b"Cyan");
            assert!(b.iter().any(|&x| x), "path {i} is empty");
            assert_eq!(a, b, "path {i}: the pattern coverage ≠ the solid fill");
        }
    }
}

/// The 'draft' (R9) does not discard a ready tile (S1-49, landing 3: the 'R9 tile' refusal for a
/// path fill is gone): a 'shading + tile' page is drawn without the 'draft' and in it identically,
/// and the tile is the same 16 squares 5 × 5 as a solid `re f` fill over the same shading (10 × 10
/// cells from the page origin, the area 20…60).
#[test]
fn draft_keeps_ready_tiling() {
    let shading = t2("/DeviceCMYK", "10 0 90 0", "false false", FL, "");
    let squares: String = (0..4)
        .flat_map(|i| (0..4).map(move |j| format!("{} {} 5 5 re ", 20 + 10 * i, 20 + 10 * j)))
        .collect();
    let solid = sh_page(
        MB,
        &format!("/Sh0 sh 0 1 0 0 k {squares}f"),
        &shading,
        Vec::new(),
        "",
    );
    let mut with_tile = Pdf::new(MB, "/Sh0 sh /Pattern cs /T0 scn 20 20 40 40 re f");
    with_tile.resources = "/Shading << /Sh0 5 0 R >> /Pattern << /T0 6 0 R >>".into();
    with_tile.objects.push(shading.as_bytes().to_vec());
    with_tile.objects.push(stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
         /Resources << >>",
        b"0 1 0 0 k 0 0 5 5 re f",
    ));
    let with_tile = with_tile.bytes();
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    let plain = draw(&with_tile, false).expect("the tile is drawn without the 'draft'");
    let draft = draw(&with_tile, true).unwrap();
    let squares = draw(&solid, false).unwrap();
    assert_eq!(hash(&plain), hash(&squares), "the tile = 16 squares `re f`");
    assert_eq!(
        hash(&plain),
        hash(&draft),
        "the 'draft' does not discard the tile"
    );
}

/// R8: a gs complaint about a dictionary is a refusal before the planes are issued, the kind is in
/// the refusal; R11 is `NotReady` 'R9 approximate', in the 'draft' it is drawn with
/// `render.shade_approx`.
#[test]
fn refusals_and_approximate_branch() {
    // A function with 1 output on CMYK (case 8).
    let broken = t2(
        "/DeviceCMYK",
        "10 0 90 0",
        "false false",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
        "",
    );
    match draw(&sh_page(MB, "", &broken, Vec::new(), ""), false) {
        Err(Error::NotReady(missing)) => {
            let m = missing.iter().find(|m| m.task == "Ilya").expect("'Ilya'");
            assert!(m.kinds.iter().any(|k| k.contains("shading")), "{m:?}");
        }
        other => panic!("expected NotReady 'Ilya', got {:?}", other.map(|_| ())),
    }
    // A cubic table function: the R11 branch (b), kind 'Os3' (Lab with the default `Range` has been
    // ready since S1-28, R4).
    let cubic = t2("/DeviceCMYK", "10 0 90 0", "false false", "6 0 R", "");
    let page = sh_page(
        MB,
        "",
        &cubic,
        vec![table(&[5], 4, &bump(5, 4), " /Order 3")],
        "",
    );
    match draw(&page, false) {
        Err(Error::NotReady(missing)) => {
            assert!(
                missing.iter().any(|m| m.task == "R9 approximate"),
                "{missing:?}"
            )
        }
        other => panic!(
            "expected NotReady 'R9 approximate', got {:?}",
            other.map(|_| ())
        ),
    }
    let drafted = draw(&page, true).unwrap();
    assert!(
        drafted
            .warnings
            .iter()
            .any(|w| w.code == "render.shade_approx"),
        "{:?}",
        drafted.warnings
    );
    assert!(drafted.plates.planes.iter().any(|p| match &p.samples {
        Samples::U8(v) => v.iter().any(|&x| x != 0),
        Samples::U16(v) => v.iter().any(|&x| x != 0),
    }));
}

/// §7.6: the summands of §1.1 outside `fixed` (a CTM with large cancelling terms), the sum is on
/// the page. An axial without `Extend` paints the same pixels as the same shading without such a
/// CTM (the axis in the device is the same), and without `pdf.gs_limit` (division no deeper than
/// 32).
#[test]
fn huge_terms_cover_like_plain_axis() {
    let shading = t2("/DeviceCMYK", "0 50 0 150", "false false", FL, "");
    let far = sh_page(
        "0 0 200 200",
        "1000000 0 -1000000 1 0 0 cm /Sh0 sh",
        &shading,
        Vec::new(),
        "",
    );
    let plain = sh_page("0 0 200 200", "", &shading, Vec::new(), "");
    let a = draw(&far, false).unwrap();
    let b = draw(&plain, false).unwrap();
    assert!(
        !a.warnings.iter().any(|w| w.code == "pdf.gs_limit"),
        "{:?}",
        a.warnings
    );
    let (ca, cb) = (covered(&a, b"Cyan"), covered(&b, b"Cyan"));
    assert!(cb.iter().any(|&x| x));
    assert_eq!(ca, cb);
}

/// §19.7 items 2–3 (s76-002), the coordinator's decision on the second round (`review.md`): under a
/// clip whose lower box edge `R` is above 0, gs compares the box in fixed with the corners in
/// pixels and draws nothing. The own render draws by the standard: the same pixels as the same
/// shading without the huge CTM under the same clip, and writes `pdf.by_standard`; without a clip
/// (the box from 0, gs draws) it does not.
#[test]
fn huge_terms_under_clip_by_standard() {
    let shading = t2("/DeviceCMYK", "0 50 0 150", "false false", FL, "");
    let page = |content: &str| sh_page("0 0 200 200", content, &shading, Vec::new(), "");
    let far = draw(
        &page("20 30 100 120 re W n 1000000 0 -1000000 1 0 0 cm /Sh0 sh"),
        false,
    )
    .unwrap();
    let plain = draw(&page("20 30 100 120 re W n /Sh0 sh"), false).unwrap();
    let open = draw(&page("1000000 0 -1000000 1 0 0 cm /Sh0 sh"), false).unwrap();
    let by_standard =
        |r: &ifpdf_render::Rendered| r.warnings.iter().any(|w| w.code == "pdf.by_standard");
    assert!(by_standard(&far), "{:?}", far.warnings);
    assert!(!by_standard(&open), "{:?}", open.warnings);
    let (ca, cb) = (covered(&far, b"Cyan"), covered(&plain, b"Cyan"));
    assert!(cb.iter().any(|&x| x));
    assert_eq!(ca, cb);
}

/// The plate `name` as levels 0…255 (an empty one is zeros).
fn levels(r: &Rendered, name: &[u8]) -> Vec<u8> {
    let n = (r.plates.width * r.plates.height) as usize;
    let plate = r.plates.planes.iter().find(|p| p.name.as_bytes() == name);
    match plate.map(|p| &p.samples) {
        Some(Samples::U8(v)) if v.len() == n => v.clone(),
        Some(Samples::U16(v)) if v.len() == n => v.iter().map(|&x| (x >> 8) as u8).collect(),
        _ => vec![0; n],
    }
}

/// The coordinator's decision on the third round, item 7 (`research/26` §20.6): s76 is an axial
/// with a huge CTM under the fallback path of §7.6. The render is compared with the exact formula
/// of ISO 32000-1 §8.7.4.5.3 (t is the projection of the point on the axis, `Extend` is a clamp,
/// Cyan = 0.2 + 0.6·t) to ±1 level in all pixels whose centre is farther than a pixel from the clip
/// edge and from the unclamped end of the axis; where there is no shading, 0. s76-003 and s76-004,
/// where gs draws against the standard, are with `pdf.by_standard`; s76-001 (gs = the formula ±1)
/// is without it.
///
/// The full set in debug takes minutes (the fallback path divides into thousands of parts): here it
/// is `#[ignore]` and runs in release in the A checks, while `cargo test` runs the sample
/// [`far_terms_by_standard_formula_sample`] (the coordinator's answer to `stop.md` c90860ac, item
/// 3).
#[test]
#[ignore]
fn far_terms_by_standard_formula() {
    let failures = far_formula(&["s76-001", "s76-003", "s76-004"], 72, false);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The sample [`far_terms_by_standard_formula`] for `cargo test` (≈ 6 s in debug): s76-001 (without
/// `pdf.by_standard`) and s76-004 (with it, under a clip) at 9 dpi; a pixel is 8 pt, and the colour
/// is compared with the formula over the whole pixel ±1. Trimming the parts of the fallback path as
/// gs does (the §20.6 rollback) gives 10 pixels off the formula for s76-004 (`measurements.md`
/// §18).
#[test]
fn far_terms_by_standard_formula_sample() {
    let failures = far_formula(&["s76-001", "s76-004"], 9, true);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A comparison of the s76 cases `names` at `dpi` with the formula (`whole_pixel` is a tolerance
/// over the whole pixel, not at the centre); the result is a list of differences.
fn far_formula(names: &[&str], dpi: u32, whole_pixel: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for case in cases::far() {
        let k = case.name.as_str();
        if !names.contains(&k) {
            continue; // s76-002 under a clip with a box above 0: `huge_terms_under_clip_by_standard`.
        }
        let (cm, axis, extend, clip): ([f64; 6], [f64; 4], [bool; 2], Option<[f64; 4]>) = match k {
            "s76-001" => (
                [1e6, 0.0, -1e6, 1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 200.0],
                [true, true],
                None,
            ),
            "s76-003" => (
                [1e6, 1e6, -1e6, -999_999.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 200.0],
                [true, true],
                None,
            ),
            _ => (
                [1e6, 1e6, -1e6, -999_999.0, 0.0, 0.0],
                [0.0, 20.0, 0.0, 180.0],
                [false, true],
                Some([35.5, 10.0, 155.5, 160.25]),
            ),
        };
        let r = {
            let doc = open(&case.pdf);
            let page = doc.page(1).unwrap().unwrap();
            render(&doc, &page, &Options::new(dpi)).unwrap()
        };
        let cyan = levels(&r, b"Cyan");
        // A pixel in page units.
        let px = 72.0 / f64::from(dpi);
        let (w, h) = (r.plates.width as usize, r.plates.height as usize);
        let [a, b, c, d, e, f] = cm;
        let det = a * d - b * c;
        let [x0, y0, x1, y1] = axis;
        let len2 = (x1 - x0).powi(2) + (y1 - y0).powi(2);
        // t at a page point and its change per pixel (along the page x and y).
        let t_at = |x: f64, y: f64| {
            let u = (d * (x - e) - c * (y - f)) / det;
            let v = (-b * (x - e) + a * (y - f)) / det;
            ((u - x0) * (x1 - x0) + (v - y0) * (y1 - y0)) / len2
        };
        let (gx, gy) = (
            t_at(px, 0.0) - t_at(0.0, 0.0),
            t_at(0.0, px) - t_at(0.0, 0.0),
        );
        let step = gx.abs().max(gy.abs());
        // The spread of t over a pixel around the centre: with `whole_pixel` the colour of the
        // pixel is the formula at any of its points (a large pixel changes the level by more than
        // 1), otherwise at the centre.
        let half = if whole_pixel {
            (gx.abs() + gy.abs()) / 2.0
        } else {
            0.0
        };
        let level = |t: f64| (255.0 * (0.2 + 0.6 * t.clamp(0.0, 1.0))).round() as i32;
        let (mut checked, mut bad) = (0usize, Vec::new());
        for j in 0..h {
            for i in 0..w {
                let (x, y) = ((i as f64 + 0.5) * px, (h as f64 - (j as f64 + 0.5)) * px);
                if let Some([cx0, cy0, cx1, cy1]) = clip {
                    let margin = (x - cx0).min(cx1 - x).min(y - cy0).min(cy1 - y);
                    if margin.abs() < px {
                        continue;
                    }
                    if margin < 0.0 {
                        if cyan[j * w + i] != 0 {
                            bad.push((i, j, cyan[j * w + i], 0));
                        }
                        continue;
                    }
                }
                let t = t_at(x, y);
                let open = (t < 0.0 && !extend[0]) || (t > 1.0 && !extend[1]);
                if (!extend[0] && t.abs() < step) || (!extend[1] && (t - 1.0).abs() < step) {
                    continue;
                }
                let (lo, hi) = if open {
                    (0, 0)
                } else {
                    (level(t - half), level(t + half))
                };
                checked += 1;
                let got = i32::from(cyan[j * w + i]);
                let slack = i32::from(!open);
                if got < lo.min(hi) - slack || got > lo.max(hi) + slack {
                    bad.push((i, j, cyan[j * w + i], level(t)));
                }
            }
        }
        // At least 1 000 checked pixels at 72 dpi, converted to `dpi`.
        if checked * 72 * 72 <= 1000 * (dpi * dpi) as usize {
            failures.push(format!("{k}: checked {checked}"));
        }
        if !bad.is_empty() {
            failures.push(format!(
                "{k}: {} pixels not by the formula, the first: {:?}",
                bad.len(),
                &bad[..bad.len().min(8)]
            ));
        }
        let by_standard = r.warnings.iter().any(|w| w.code == "pdf.by_standard");
        if by_standard != (k != "s76-001") {
            failures.push(format!(
                "{k}: pdf.by_standard {by_standard}: {:?}",
                r.warnings
            ));
        }
    }
    failures
}

/// A shading with the transparency compositor on (S1-20, step 5g): `sh` and a fill with a shading
/// pattern go to the compositor's buffer. Without transparency of its own (`ca` in the resources
/// turns the compositor on, the drawing does not take it) the plates are the same as without the
/// compositor; with `ca 0.5` it is drawn (`Ok`, not 'step 5').
#[test]
fn shading_in_compositor_equals_plain() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    let gs = " /ExtGState << /G0 << /ca 0.5 >> >>";
    // A path fill with a shading pattern: the pattern is object 5, the shading is 6.
    let pattern = |content: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 200 200", content);
        pdf.resources = format!("/Pattern << /P0 5 0 R >>{ext}");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let fill = "/Pattern cs /P0 scn 10 10 180 180 re f";
    let pages = [
        (
            sh_page("0 0 200 200", "/Sh0 sh", &shading, Vec::new(), gs),
            sh_page("0 0 200 200", "/Sh0 sh", &shading, Vec::new(), ""),
            sh_page("0 0 200 200", "/G0 gs /Sh0 sh", &shading, Vec::new(), gs),
        ),
        (
            pattern(fill, gs),
            pattern(fill, ""),
            pattern(&format!("/G0 gs {fill}"), gs),
        ),
    ];
    for (k, (composed, plain, alpha)) in pages.iter().enumerate() {
        let composed = draw(composed, false).unwrap_or_else(|e| panic!("{k}: {e}"));
        let plain = draw(plain, false).unwrap_or_else(|e| panic!("{k}: {e}"));
        assert_eq!(
            plates_hash(&to_gsref(&composed.plates)),
            plates_hash(&to_gsref(&plain.plates)),
            "{k}"
        );
        assert!(draw(alpha, false).is_ok(), "{k}");
    }
}

/// The plates of a render by names, 8 bits; an unallocated plane is zeros.
fn planes8(r: &Rendered) -> Vec<(Vec<u8>, Vec<u8>)> {
    let area = r.plates.width as usize * r.plates.height as usize;
    r.plates
        .planes
        .iter()
        .map(|p| {
            let samples = match &p.samples {
                Samples::U8(v) if v.len() == area => v.clone(),
                Samples::U8(_) => vec![0; area],
                Samples::U16(_) => panic!("expected 8 bits"),
            };
            (p.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// Shadings of types 1, 4–7 (S1-19, part 3) with the compositor on (S1-20, step 5g; flattening with
/// part 3): the segments of all types go to its buffer. Without transparency of its own (`ca` in
/// the resources turns the compositor on, the drawing does not take it) the plates are the same as
/// without the compositor; with `ca 0.5` on white, half the sample without the compositor (±1 for
/// rounding, Normal: B·(1 − α) + S·α at B = 0), including where triangles and patches overlap: the
/// knockout group of the shading does not accumulate alpha (`research/27` §7.4).
#[test]
fn mesh_in_compositor_equals_plain() {
    let page = |shading: &[u8], objects: &[Vec<u8>], content: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 200 200", content);
        pdf.resources = format!("/Shading << /Sh0 5 0 R >>{ext}");
        pdf.objects.push(shading.to_vec());
        pdf.objects.extend(objects.iter().cloned());
        pdf.bytes()
    };
    let cm = meshes::cm;
    // Type 1: a function of two inputs (§17, 74).
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 2 copy mul 3 1 roll pop 0 0 }",
    );
    let t1 = b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
               /Matrix [180 0 0 180 10 10] /Function 6 0 R >>"
        .to_vec();
    // Type 4: two overlapping triangles with different vertex colours (§17, 80, 88).
    let t4 = meshes::Mesh::cmyk(4).stream(&meshes::triangles(&[
        [
            ((20.0, 20.0), cm(0.0, 1.0)),
            ((180.0, 30.0), cm(1.0, 0.2)),
            ((100.0, 180.0), cm(0.5, 0.0)),
        ],
        [
            ((20.0, 180.0), cm(0.8, 0.1)),
            ((180.0, 170.0), cm(0.1, 0.9)),
            ((100.0, 20.0), cm(0.4, 0.4)),
        ],
    ]));
    // Type 5: a 3 × 3 grid (§17, 97).
    let lattice: Vec<meshes::Record> = (0..3)
        .map(|j| meshes::Record {
            flag: None,
            points: (0..3)
                .map(|i| (20.0 + 80.0 * f64::from(i), 20.0 + 80.0 * f64::from(j)))
                .collect(),
            colors: (0..3)
                .map(|i| {
                    cm(
                        f64::from((7 * i + 3 * j) % 5) / 4.0,
                        f64::from((3 * i + 5 * j) % 4) / 3.0,
                    )
                })
                .collect(),
        })
        .collect();
    let t5 = meshes::Mesh {
        extra: " /VerticesPerRow 3".into(),
        ..meshes::Mesh::cmyk(5)
    }
    .stream(&lattice);
    // Types 6, 7: two overlapping patches, the second on top (§17, 99, 109).
    let patches = |kind: u8| {
        let patch = |x0: f64, y0: f64, x1: f64, y1: f64, colors: Vec<Vec<f64>>| {
            let mut points = meshes::rect_points(x0, y0, x1, y1);
            if kind == 7 {
                points.extend(meshes::rect_inner(x0, y0, x1, y1));
            }
            meshes::Record {
                flag: Some(0),
                points,
                colors,
            }
        };
        meshes::Mesh::cmyk(kind).stream(&[
            patch(
                20.0,
                20.0,
                140.0,
                140.0,
                vec![cm(0.0, 0.0), cm(1.0, 0.0), cm(1.0, 1.0), cm(0.0, 1.0)],
            ),
            patch(
                60.0,
                60.0,
                180.0,
                180.0,
                vec![cm(0.2, 0.9), cm(0.9, 0.2), cm(0.5, 0.5), cm(0.1, 0.1)],
            ),
        ])
    };
    let shadings: [(u8, Vec<u8>, Vec<Vec<u8>>); 5] = [
        (1, t1, vec![function]),
        (4, t4, Vec::new()),
        (5, t5, Vec::new()),
        (6, patches(6), Vec::new()),
        (7, patches(7), Vec::new()),
    ];
    let gs = " /ExtGState << /G0 << /ca 0.5 >> >>";
    for (kind, shading, objects) in &shadings {
        let render = |content: &str, ext: &str| {
            draw(&page(shading, objects, content, ext), false)
                .unwrap_or_else(|e| panic!("type {kind}: {e}"))
        };
        let plain = render("/Sh0 sh", "");
        let composed = render("/Sh0 sh", gs);
        assert_eq!(
            plates_hash(&to_gsref(&composed.plates)),
            plates_hash(&to_gsref(&plain.plates)),
            "type {kind}"
        );
        let half = render("/G0 gs /Sh0 sh", gs);
        let (plain, half) = (planes8(&plain), planes8(&half));
        assert_eq!(plain.len(), half.len(), "type {kind}");
        let mut inked = 0usize;
        for ((name, full), (_, part)) in plain.iter().zip(&half) {
            for (i, (&f, &p)) in full.iter().zip(part).enumerate() {
                inked += usize::from(f != 0);
                assert!(
                    (i32::from(p) - i32::from(f) / 2).abs() <= 1,
                    "type {kind}, {}, sample {i}: without a compositor {f}, at ca 0.5 {p}",
                    String::from_utf8_lossy(name)
                );
            }
        }
        assert!(inked > 1000, "type {kind}: almost no colourant ({inked})");
    }
}

/// A text stroke with a shading pattern under the compositor (brief S1-73 P2, T4, T5): it is drawn
/// by the shading object without a refusal (before P2: 'R10 (S1-20, step 5)'), as a solid colour;
/// `Tr` 2 in the implicit group §11.7.4.4 (`ca` 0.5) draws too (brief S1-85, R4).
#[test]
fn text_stroke_by_shading_in_compositor_draws() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    // The font is objects 5, 6 (`dots_pdf`); the pattern is 7, its shading is 8.
    let page = |content: &str| {
        let mut pdf = dots_pdf("0 0 200 200", content);
        pdf.resources
            .push_str(" /Pattern << /P0 7 0 R >> /ExtGState << /G0 << /ca 0.5 >> >>");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 8 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let text = |pre: &str, stroke: &str, mode: u8| {
        page(&format!(
            "{pre} {stroke} 2 w BT /F1 100 Tf {mode} Tr 20 50 Td (A) Tj ET"
        ))
    };
    // Coverage is as for a solid colour: scenes d3 = d1 (`text_pattern.rs`); here without a refusal
    // (the glyph of `dots.ttf` at `Tr` 1 marks no pixels with a solid colour either).
    for mode in [1, 2] {
        if let Err(e) = draw(&text("", "/Pattern CS /P0 SCN", mode), false) {
            panic!("Tr {mode}: {e}");
        }
        assert!(
            draw(&text("", "0 0 0 1 K", mode), false).is_ok(),
            "Tr {mode}"
        );
    }
    for stroke in ["/Pattern CS /P0 SCN", "0 0 0 1 K"] {
        if let Err(e) = draw(&text("/G0 gs", stroke, 2), false) {
            panic!("Tr 2, ca 0.5, {stroke}: {e}");
        }
    }
}

/// `/SM` in the pattern's `/ExtGState` outside [0, 1] gives `pdf.content`, as `/SM` in the `gs`
/// operator (diff review of part 2, item 13); within [0, 1] it does not.
#[test]
fn pattern_smoothness_outside_unit_warns() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    let page = |sm: &str| {
        pattern_page(
            "0 0 200 200",
            "/Pattern cs /P0 scn 10 10 180 180 re f",
            &format!(" /ExtGState << /SM {sm} >>"),
            &shading,
        )
    };
    let content = |sm: &str| {
        draw(&page(sm), false)
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("/SM"))
    };
    assert!(content("2"));
    assert!(content("-0.5"));
    assert!(!content("0.5"));
}

/// A shading in the file profile under a group with its own space (S1-20, step 5g): the colours go
/// through the group's link, only the linearity check takes a link into the plates (`research/26`
/// §6.9). The number of links on the page is the same with 200 `sh` as with two (before the fix, a
/// new link for every `sh` and `Limit` `links` after 128).
#[test]
fn shading_file_link_once_under_group() {
    // The sRGB of the fixture with another creation-date byte: the file's profile, not the set's
    // 'own' profile.
    let mut icc = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-color/profiles/sRGB.icc"
    ))
    .unwrap();
    icc[24] ^= 1;
    let shading = t3(
        "[/ICCBased 6 0 R]",
        "20 20 0 30 30 40",
        "false false",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0.5 1] /N 1 >>",
        "",
    );
    let page = |n: usize| {
        let content: String = (0..n)
            .map(|i| {
                format!(
                    "q 1 0 0 1 {} {} cm /Sh0 sh Q\n",
                    (i % 10) * 55,
                    (i / 10) * 40
                )
            })
            .collect();
        let mut pdf = Pdf::new("0 0 595 842", &content);
        pdf.page += " /Group << /S /Transparency /CS /DeviceRGB >>";
        pdf.resources = "/Shading << /Sh0 5 0 R >> /ExtGState << /G0 << /ca 0.5 >> >>".into();
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.objects.push(stream("/N 3", &icc));
        pdf.bytes()
    };
    let few = draw(&page(2), false).unwrap();
    let many = draw(&page(200), false).unwrap_or_else(|e| panic!("{e}"));
    assert!(few.spent.color.links > 0);
    assert_eq!(few.spent.color.links, many.spent.color.links);
}

/// The hash of the plates of a render of a mesh page (normal mode, 72 dpi).
fn mesh_hash(pdf: &[u8]) -> String {
    let r = draw(pdf, false).expect("render of the mesh");
    plates_hash(&to_gsref(&r.plates))
}

/// A type 4 triangle (§17, 80) with the vertex colours `colors`.
fn tri(colors: [Vec<f64>; 3]) -> Vec<meshes::Record> {
    let [a, b, c] = colors;
    meshes::triangles(&[[((20.0, 20.0), a), ((180.0, 30.0), b), ((100.0, 180.0), c)]])
}

/// Indexed in meshes (§10.2): the index is the `trunc` of the decoded number. The code 217 at
/// `Decode [0 2]` and 8 bits is 1.70…: drawn as index 1, not 2.
#[test]
fn mesh_indexed_index_is_truncated() {
    let space = "[/Indexed /DeviceCMYK 2 <00000000 FF000000 00FF0000>]";
    let mesh = |top: f64| meshes::Mesh {
        space: space.into(),
        bpcm: 8,
        cdec: vec![(0.0, top)],
        ..meshes::Mesh::cmyk(4)
    };
    let page = |top: f64, index: f64| {
        let m = mesh(top);
        meshes::sh_page(
            m.stream(&tri([vec![index], vec![index], vec![index]])),
            Vec::new(),
        )
    };
    let fraction = mesh_hash(&page(2.0, 1.7));
    assert_eq!(fraction, mesh_hash(&page(255.0, 1.0)));
    assert_ne!(fraction, mesh_hash(&page(255.0, 2.0)));
}

/// A mesh `Decode` shorter by a pair (measurement Z2, `measurements.md` §1 and 'Part 3'): a
/// component without a pair is 0, as in gs; data K ≠ 0 with a `Decode` without a pair for K are
/// drawn as K = 0.
#[test]
fn mesh_decode_without_pair_is_zero() {
    let m = meshes::Mesh::cmyk(4);
    let with_k = m.stream(&tri([
        vec![0.2, 0.6, 0.4, 0.8],
        vec![1.0, 0.2, 0.6, 0.8],
        vec![0.5, 0.0, 0.2, 0.8],
    ]));
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let full = b"0 1 0 1 0 1 0 1]";
    let at = find(&with_k, full).expect("Decode");
    let mut short = with_k[..at].to_vec();
    short.extend_from_slice(b"0 1 0 1 0 1]");
    short.extend_from_slice(&with_k[at + full.len()..]);
    let without_k = m.stream(&tri([
        vec![0.2, 0.6, 0.4, 0.0],
        vec![1.0, 0.2, 0.6, 0.0],
        vec![0.5, 0.0, 0.2, 0.0],
    ]));
    assert_eq!(
        mesh_hash(&meshes::sh_page(short, Vec::new())),
        mesh_hash(&meshes::sh_page(without_k, Vec::new()))
    );
}

/// A text stroke with a shading pattern (`Tr` 1 and 2) is drawn (brief S1-73 P2, T1; before P2 a
/// refusal 'R9 text stroke'): the same area as for a solid stroke colour; a path stroke with the
/// same pattern too.
#[test]
fn text_stroke_by_shading_draws() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    // The font is objects 5, 6 (`dots_pdf`); the pattern is 7, its shading is 8.
    let page = |content: &str| {
        let mut pdf = dots_pdf("0 0 200 200", content);
        pdf.resources.push_str(" /Pattern << /P0 7 0 R >>");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 8 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let text = |stroke: &str, mode: u8| {
        page(&format!(
            "{stroke} 2 w BT /F1 100 Tf {mode} Tr 20 50 Td (A) Tj ET"
        ))
    };
    for mode in [1, 2] {
        let shaded = draw(&text("/Pattern CS /P0 SCN", mode), false)
            .unwrap_or_else(|e| panic!("Tr {mode}: {e}"));
        let solid = draw(&text("1 0 0 0 K", mode), false).expect("solid");
        // The glyph of `dots.ttf` has one-point contours: coverage is compared on the scenes of
        // `tests/text_pattern.rs`, here the drawing and the equality of the areas.
        let cyan = covered(&shaded, b"Cyan");
        assert!(
            cyan == covered(&solid, b"Cyan"),
            "Tr {mode}: the area ≠ solid"
        );
    }
    assert!(draw(&page("/Pattern CS /P0 SCN 10 w 20 20 m 180 180 l S"), false).is_ok());
}

/// A table function `size`, samples `samples` (8 bits), `outputs` outputs, `/Range [0 1 …]`, the
/// other keys are `extra`.
fn table(size: &[u32], outputs: usize, samples: &[u8], extra: &str) -> Vec<u8> {
    let domain = vec!["0 1"; size.len()].join(" ");
    let range = vec!["0 1"; outputs].join(" ");
    let size: Vec<String> = size.iter().map(u32::to_string).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{}] /BitsPerSample 8{extra}",
            size.join(" ")
        ),
        samples,
    )
}

/// The samples of `n` nodes × `outputs`: a hump on the first output.
fn bump(n: usize, outputs: usize) -> Vec<u8> {
    (0..n)
        .flat_map(|k| {
            (0..outputs).map(move |j| {
                if j == 0 {
                    [0u8, 200, 90, 255, 30][k % 5]
                } else {
                    0
                }
            })
        })
        .collect()
}

/// The result of a normal render: `None` is ready, otherwise the kind of the 'R9 approximate'
/// refusal.
fn approx_kind(pdf: &[u8]) -> Option<String> {
    match draw(pdf, false) {
        Ok(_) => None,
        Err(Error::NotReady(missing)) => {
            let m = missing
                .iter()
                .find(|m| m.task == "R9 approximate")
                .unwrap_or_else(|| panic!("no 'R9 approximate': {missing:?}"));
            Some(m.kinds.join(","))
        }
        Err(e) => panic!("render: {e}"),
    }
}

/// S1-28, R2: a cubic table function (after the `Size` < 4 rule) is `NotReady` 'R9 approximate'
/// with a kind, also inside a stitched one and an array; Ts9 (`Order 1`, 9 outputs) and F1 (two
/// inputs `Order 1`) are ready.
#[test]
fn lattice_kinds() {
    let axial = |function: &str, objects: Vec<Vec<u8>>| {
        sh_page(
            MB,
            "",
            &t2("/DeviceCMYK", "10 0 90 0", "false false", function, ""),
            objects,
            "",
        )
    };
    let cubic = table(&[5], 4, &bump(5, 4), " /Order 3");
    assert_eq!(
        approx_kind(&axial("6 0 R", vec![cubic.clone()])).as_deref(),
        Some("Os3")
    );
    // Inside a stitched one.
    let stitched = "<< /FunctionType 3 /Domain [0 1] /Functions [6 0 R << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] /Bounds [0.5] \
                    /Encode [0 1 0 1] >>";
    assert_eq!(
        approx_kind(&axial(stitched, vec![cubic.clone()])).as_deref(),
        Some("Os3")
    );
    // In an array: one of four.
    let one = table(&[5], 1, &bump(5, 1), " /Order 3");
    let flat = table(&[2], 1, &[0, 0], "");
    assert_eq!(
        approx_kind(&axial(
            "[6 0 R 7 0 R 7 0 R 7 0 R]",
            vec![one.clone(), flat.clone()]
        ))
        .as_deref(),
        Some("Os3")
    );
    // A non-default `Encode`.
    let encoded = table(&[5], 4, &bump(5, 4), " /Order 3 /Encode [0 3]");
    assert_eq!(
        approx_kind(&axial("6 0 R", vec![encoded])).as_deref(),
        Some("Order 3 with Encode")
    );
    // A pattern.
    let mut pdf = Pdf::new(MB, "/Pattern cs /P0 scn 0 0 100 100 re f");
    pdf.resources = "/Pattern << /P0 5 0 R >>".into();
    pdf.objects
        .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
    pdf.objects
        .push(t2("/DeviceCMYK", "10 0 90 0", "false false", "7 0 R", "").into_bytes());
    pdf.objects.push(cubic.clone());
    assert_eq!(
        approx_kind(&pdf.bytes()).as_deref(),
        Some("pattern with Order 3")
    );
    // Type 1: two inputs `Order 3` is F3; `Order 1` is ready (F1).
    let type1 = |f: Vec<u8>| {
        let shading = "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
                       /Matrix [100 0 0 100 0 0] /Function 6 0 R >>";
        sh_page(MB, "", shading, vec![f], "")
    };
    let grid = bump(16, 4);
    assert_eq!(
        approx_kind(&type1(table(&[4, 4], 4, &grid, " /Order 3"))).as_deref(),
        Some("F3")
    );
    assert_eq!(approx_kind(&type1(table(&[4, 4], 4, &grid, ""))), None);
    // A cubic on one input of two (`Size [5 2]`, the second input has `Size` < 4) is also F3.
    assert_eq!(
        approx_kind(&type1(table(&[5, 2], 4, &bump(10, 4), " /Order 3"))).as_deref(),
        Some("F3")
    );
    // Mesh 4 with a function `Order 3` is S3.
    let mesh = meshes::Mesh::with_function(4, "6 0 R");
    let records = meshes::triangles(&[[
        ((10.0, 10.0), vec![0.0]),
        ((90.0, 10.0), vec![1.0]),
        ((50.0, 90.0), vec![0.5]),
    ]]);
    let mut pdf = Pdf::new(MB, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(mesh.stream(&records));
    pdf.objects.push(cubic.clone());
    assert_eq!(approx_kind(&pdf.bytes()).as_deref(), Some("C3"));
    // Mesh 6 with a function `Order 3` is also S3.
    let patch = [meshes::Record {
        flag: Some(0),
        points: meshes::rect_points(10.0, 10.0, 90.0, 90.0),
        colors: vec![vec![0.0], vec![0.4], vec![1.0], vec![0.7]],
    }];
    let mut pdf = Pdf::new(MB, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects
        .push(meshes::Mesh::with_function(6, "6 0 R").stream(&patch));
    pdf.objects.push(cubic.clone());
    assert_eq!(approx_kind(&pdf.bytes()).as_deref(), Some("C3"));
    // DeviceN with 9 colourants: `Order 3` is Ts9-3; `Order 1` is ready (Ts9).
    let names: Vec<String> = (0..9).map(|j| format!("/N9x{j}")).collect();
    let alternate = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1] \
         /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop pop pop pop pop pop pop 0 0 0 0 }",
    );
    let devicen = |extra: &str| {
        sh_page(
            MB,
            "",
            &t2(
                &format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" ")),
                "10 0 90 0",
                "false false",
                "6 0 R",
                "",
            ),
            vec![table(&[5], 9, &bump(5, 9), extra), alternate.clone()],
            "",
        )
    };
    assert_eq!(approx_kind(&devicen(" /Order 3")).as_deref(), Some("Ts9-3"));
    assert_eq!(approx_kind(&devicen("")), None);
}

/// The own render of a page with an axial shading `space` and a type 2 function with the ends `c0`,
/// `c1` and the keys `extra`.
fn axial_in(space: &str, c0: &str, c1: &str, extra: &str, objects: Vec<Vec<u8>>) -> Rendered {
    axial_kind(space, c0, c1, extra, objects, None)
}

/// [`axial_in`] with the S1-50 kind `kind` in the set.
fn axial_kind(
    space: &str,
    c0: &str,
    c1: &str,
    extra: &str,
    objects: Vec<Vec<u8>>,
    kind: Option<ColorKind>,
) -> Rendered {
    let function = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1{extra} >>");
    let shading = t2(space, "10 0 90 0", "false false", &function, "");
    draw_kind(&sh_page(MB, "", &shading, objects, ""), false, kind).unwrap()
}

fn gs_limit(r: &Rendered) -> bool {
    r.warnings.iter().any(|w| w.code == "pdf.gs_limit")
}

/// S1-28 R4: Lab with `Range` of a, b wider than [−128, 127]: a limit to [−128, 127] with
/// `pdf.gs_limit`, the normalization is by the dictionary's `Range`. The render = the render of a
/// page where the function itself is limited by `/Range` to [−128, 127] (the twin, gs does not wrap
/// it), the twin has no warning; with the dictionary's `Range` [−100, 100] the limit is by it,
/// silently.
///
/// S1-50, landing 2: white D65 with the kind Ts2 in the set (Lab as D50, the gs rule) is as before;
/// by the standard (Bradford to D50 after clamping to `Range`) the own render and the twin still
/// share a clamp after the adaptation to the lcms encoding, and the limit by the dictionary's
/// `Range` is still an extra warning of the own render, the renders are equal.
#[test]
fn lab_wide_range_clamps_like_twin() {
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    let limits = |r: &Rendered| -> std::collections::BTreeSet<String> {
        r.warnings
            .iter()
            .filter(|w| w.code == "pdf.gs_limit")
            .map(|w| w.text.to_string())
            .collect()
    };
    for kind in [Some(ColorKind::LabWhite), None] {
        let wide = lab("-200 200 -200 200");
        let own = axial_kind(&wide, "50 -150 0", "50 150 0", "", Vec::new(), kind);
        let twin = axial_kind(
            &wide,
            "50 -150 0",
            "50 150 0",
            " /Range [0 100 -128 127 -128 127]",
            Vec::new(),
            kind,
        );
        assert_eq!(hash(&own), hash(&twin), "{kind:?}");
        assert!(gs_limit(&own), "{kind:?}: {:?}", own.warnings);
        assert_eq!(
            limits(&own).difference(&limits(&twin)).count(),
            1,
            "{kind:?}: {:?} / {:?}",
            own.warnings,
            twin.warnings
        );
        if kind.is_some() {
            assert!(!gs_limit(&twin), "{:?}", twin.warnings);
        }
        let narrow = lab("-100 100 -100 100");
        let own = axial_kind(&narrow, "50 -150 0", "50 150 0", "", Vec::new(), kind);
        let twin = axial_kind(
            &narrow,
            "50 -150 0",
            "50 150 0",
            " /Range [0 100 -100 100 -100 100]",
            Vec::new(),
            kind,
        );
        assert_eq!(hash(&own), hash(&twin), "{kind:?}");
        assert_eq!(limits(&own), limits(&twin), "{kind:?}");
        if kind.is_some() {
            assert!(!gs_limit(&own), "{:?}", own.warnings);
        }
    }
}

/// S1-28 R4: ICCBased not on Lab with `Range` wider than [0, 1]: a limit to [0, 1] with
/// `pdf.gs_limit` (`Range` ≠ the profile's: silently), the normalization is by the dictionary's
/// `Range`: the render = the render of the twin with `/Range [0 1 …]` on the function; without
/// going beyond [0, 1], without a warning.
#[test]
fn icc_wide_range_clamps_like_twin() {
    let profile = || vec![stream("/N 3 /Range [0 2 0 2 0 2]", SRGB)];
    let space = "[/ICCBased 6 0 R]";
    let own = axial_in(space, "0 0 0", "2 2 2", "", profile());
    let twin = axial_in(space, "0 0 0", "2 2 2", " /Range [0 1 0 1 0 1]", profile());
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    assert_eq!(hash(&own), hash(&twin));
    assert!(gs_limit(&own), "{:?}", own.warnings);
    assert!(!gs_limit(&twin), "{:?}", twin.warnings);
    let inside = axial_in(space, "0 0 0", "1 1 1", "", profile());
    assert!(!gs_limit(&inside), "{:?}", inside.warnings);
}

/// S1-28 R4, ICC wider: the limit to [0, 1] acts not only on the colour of the vertices (its
/// conversion in S1-15 clamps by itself) but also on the division. At `/SM 0.2` a piece through v =
/// 1 with the limit is a kink of the function within the tolerance, as with the twin that has
/// `/Range [0 1 …]` on the function; without the limit the space check sees a 16-bit code beyond
/// 65535 (`research/26` §22.2 item 2) and divides differently. The render = the render of the twin
/// at 72 and 300 dpi, the dictionary's `Range` [0 2] and [−0.5 1.5].
#[test]
fn icc_wide_range_clamp_drives_division() {
    let at = |range: &str, c0: &str, c1: &str, extra: &str, dpi: u32| {
        let function =
            format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1{extra} >>");
        let shading = t2(
            "[/ICCBased 6 0 R]",
            "10 0 90 0",
            "false false",
            &function,
            "",
        );
        let profile = stream(&format!("/N 3 /Range [{range}]"), SRGB);
        let pdf = sh_page(
            MB,
            "/S1 gs",
            &shading,
            vec![profile],
            " /ExtGState << /S1 << /SM 0.2 >> >>",
        );
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &Options::new(dpi)).unwrap()
    };
    let twin = " /Range [0 1 0 1 0 1]";
    for (range, c0, c1) in [
        ("0 2 0 2 0 2", "0 0.2 0.4", "2 1.6 1.2"),
        ("-0.5 1.5 -0.5 1.5 -0.5 1.5", "-0.5 0 1.5", "1.5 1 -0.5"),
    ] {
        for dpi in [72, 300] {
            let own = at(range, c0, c1, "", dpi);
            let tw = at(range, c0, c1, twin, dpi);
            assert_eq!(
                hash_of(&own),
                hash_of(&tw),
                "Range [{range}], {dpi} dpi: render ≠ twin"
            );
            assert!(gs_limit(&own), "{:?}", own.warnings);
            assert!(!gs_limit(&tw), "{:?}", tw.warnings);
        }
    }
}

/// A page: a shading pattern (an axial CMYK, a function with `N 3`, non-linear) with the keys `ext`
/// in the pattern's `/ExtGState` (empty: without it); `before` and `after` are the operators before
/// and after `scn` (`/S1` is the state's `/SM 0.2`).
fn pattern_with(ext: &str, before: &str, after: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(
        MB,
        &format!("{before} /Pattern cs /P0 scn {after} 0 0 100 100 re f"),
    );
    pdf.resources = "/Pattern << /P0 5 0 R >> /ExtGState << /S1 << /SM 0.2 >> >>".into();
    let ext = if ext.is_empty() {
        String::new()
    } else {
        format!(" /ExtGState << {ext} >>")
    };
    pdf.objects
        .push(format!("<< /PatternType 2 /Shading 6 0 R{ext} >>").into_bytes());
    pdf.objects.push(
        t2(
            "/DeviceCMYK",
            "10 0 90 0",
            "false false",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 3 >>",
            "",
        )
        .into_bytes(),
    );
    pdf.bytes()
}

fn hash_of(r: &Rendered) -> String {
    plates_hash(&to_gsref(&r.plates))
}

/// S1-28 R5: the allow-list of the pattern's `/ExtGState`. The allowed keys (neutral values of the
/// compositor keys) are as without `/ExtGState`; `/TR /Default` is the same, with `pdf.content`;
/// any other key or value is `NotReady` 'R9 ExtGState of a pattern' with the key, in the 'draft'
/// the key does not act (`render.shade_approx`).
#[test]
fn pattern_ext_gstate_whitelist() {
    let plain = hash_of(&draw(&pattern_with("", "", ""), false).unwrap());
    for ext in [
        "/Type /ExtGState",
        "/FL 1",
        "/TR /Identity",
        "/TR2 /Identity",
        "/TR2 /Default",
        "/BM /Normal",
        "/CA 1",
        "/ca 1",
        "/SMask /None",
    ] {
        let r = draw(&pattern_with(ext, "", ""), false).unwrap();
        assert_eq!(hash_of(&r), plain, "{ext}");
        assert!(
            !r.warnings.iter().any(|w| w.code == "pdf.content"),
            "{ext}: {:?}",
            r.warnings
        );
    }
    let r = draw(&pattern_with("/TR /Default", "", ""), false).unwrap();
    assert_eq!(hash_of(&r), plain);
    assert!(
        r.warnings.iter().any(|w| w.code == "pdf.content"),
        "{:?}",
        r.warnings
    );
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>";
    let refused: Vec<(&str, String)> = vec![
        ("TR", format!("/TR {f}")),
        ("TR", format!("/TR [{f} {f} {f} {f}]")),
        ("TR", "/TR /Foo".into()),
        ("TR2", format!("/TR2 {f}")),
        ("TR2", format!("/TR2 [{f} {f} {f} {f}]")),
        ("OP", "/OP true".into()),
        ("op", "/op true".into()),
        ("OPM", "/OPM 1".into()),
        ("BG", format!("/BG {f}")),
        ("BG2", "/BG2 /Default".into()),
        ("UCR", format!("/UCR {f}")),
        ("UCR2", "/UCR2 /Default".into()),
        ("HT", "/HT /Default".into()),
        ("RI", "/RI /Perceptual".into()),
        ("LW", "/LW 2".into()),
        ("LC", "/LC 1".into()),
        ("LJ", "/LJ 1".into()),
        ("ML", "/ML 5".into()),
        ("D", "/D [[3] 0]".into()),
        ("SA", "/SA true".into()),
        ("Font", "/Font [7 0 R 12]".into()),
        ("AIS", "/AIS true".into()),
        ("TK", "/TK false".into()),
        ("Xyz", "/Xyz 1".into()),
    ];
    for (key, ext) in refused {
        let pdf = pattern_with(&ext, "", "");
        match draw(&pdf, false) {
            Err(Error::NotReady(missing)) => {
                let m = missing
                    .iter()
                    .find(|m| m.task == "R9 ExtGState of a pattern")
                    .unwrap_or_else(|| panic!("{ext}: {missing:?}"));
                assert_eq!(m.kinds, [key], "{ext}");
            }
            other => panic!(
                "{ext}: expected NotReady, got {:?}",
                other.map(|r| r.warnings)
            ),
        }
        let drafted = draw(&pdf, true).unwrap();
        assert_eq!(hash_of(&drafted), plain, "{ext}");
        assert!(
            drafted
                .warnings
                .iter()
                .any(|w| w.code == "render.shade_approx"),
            "{ext}: {:?}",
            drafted.warnings
        );
    }
}

/// Z5 S1-19 (S11–S14): for a shading pattern only the `/SM` of its `/ExtGState` acts (S11 differs
/// from the default); the page state's `/SM 0.2` does not act, neither before `scn` (S12) nor after
/// it (S14).
#[test]
fn pattern_ignores_state_smoothness() {
    let hash = |pdf: Vec<u8>| hash_of(&draw(&pdf, false).unwrap());
    let plain = hash(pattern_with("", "", ""));
    assert_ne!(hash(pattern_with("/SM 0.2", "", "")), plain, "S11");
    assert_eq!(hash(pattern_with("", "/S1 gs", "")), plain, "S12");
    assert_eq!(hash(pattern_with("", "", "/S1 gs")), plain, "S14");
}

/// Diff review of S1-28, item 2: Lab with a `/Range` that is not 4 numbers (and not an array of
/// numbers): the input is broken (ISO 32000-1 §8.6.5.4; gs complains and does not draw,
/// `measurements.md` §14): `NotReady` 'R9 approximate', the kind 'Lab with a broken /Range'. The
/// 'draft' reads `/Range` the same way as the solid fill of S1-15 (`Converter::lab_range`: not 4
/// numbers gives the default [−100, 100]): the render = the render of the same shading without
/// `/Range`, with `render.shade_approx`.
#[test]
fn lab_broken_range_refused() {
    let page = |range: &str| {
        let space = format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
        let function = "<< /FunctionType 2 /Domain [0 1] /C0 [40 -60 40] /C1 [80 60 -40] /N 1 >>";
        sh_page(
            MB,
            "",
            &t2(&space, "10 0 90 0", "false false", function, ""),
            Vec::new(),
            "",
        )
    };
    let plain = hash_of(&draw(&page(""), false).unwrap());
    assert_eq!(approx_kind(&page(" /Range [-50 50 -50 50]")), None);
    for bad in [
        " /Range [-50 50]",
        " /Range [-50 50 -50 50 0]",
        " /Range 5",
        " /Range [-50 50 /a 50]",
    ] {
        assert_eq!(
            approx_kind(&page(bad)).as_deref(),
            Some("Lab with a broken /Range"),
            "{bad}"
        );
        let draft = draw(&page(bad), true).unwrap();
        assert_eq!(hash_of(&draft), plain, "{bad}");
        assert!(
            draft
                .warnings
                .iter()
                .any(|w| w.code == "render.shade_approx"),
            "{bad}: {:?}",
            draft.warnings
        );
    }
}

/// Diff review of S1-28, item 1 (`measurements.md` §14): Indexed in a mesh (type 4, two solid
/// triangles, the reviewer's table). A Lab base is by the standard (ISO 32000-1 §8.6.6.3: the byte
/// in the base's `/Range`): the render = the render of the same colours directly in Lab, with
/// `pdf.by_standard` (the twin without). An ICCBased base not on Lab with `/Range` wider than [0,
/// 1] is as in gs and the solid fill of S1-15: the record b/255 (= direct colours b/255 in sRGB
/// without `/Range`), with `pdf.content`; with `/Range` [0, 1] without a warning. A `/Range` that
/// does not cover [0, 1] (gs does not limit the record, the vertex conversion of S1-15 clamps) is
/// `NotReady` with a kind.
///
/// S1-50, landing 2: a Lab D65 base with the kind Ts2 in the set as before; by the standard both
/// renders also have the Ts2 record (count > 0), while the record of the Indexed rule is only in
/// the own one.
#[test]
fn mesh_indexed_bases() {
    let warned = |r: &Rendered, code: &str| r.warnings.iter().any(|w| w.code == code);
    let not_lab = |r: &Rendered| {
        r.warnings.iter().any(|w| {
            w.code == "pdf.by_standard" && !w.text.starts_with(ifpdf_render::LAB_BY_STANDARD)
        })
    };
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
    for kind in [Some(ColorKind::LabWhite), None] {
        for (range, a) in [
            ("", (-100.0, 100.0)),
            (" /Range [-128 127 -128 127]", (-128.0, 127.0)),
        ] {
            let (indexed, twin) =
                meshes::indexed_pair(&lab(range), &lab(range), &[(0.0, 100.0), a, a]);
            let own = draw_kind(&meshes::sh_page(indexed, Vec::new()), false, kind).unwrap();
            let twin = draw_kind(&meshes::sh_page(twin, Vec::new()), false, kind).unwrap();
            assert_eq!(hash_of(&own), hash_of(&twin), "Lab{range} {kind:?}");
            assert!(not_lab(&own), "Lab{range} {kind:?}: {:?}", own.warnings);
            assert!(!not_lab(&twin), "{kind:?}: {:?}", twin.warnings);
            if kind.is_some() {
                assert!(!warned(&twin, "pdf.by_standard"), "{:?}", twin.warnings);
            } else {
                for r in [&own, &twin] {
                    let lab_white = r.spent.color_gs_differs[ColorKind::LabWhite.index()];
                    assert!(lab_white > 0, "Lab{range}: {:?}", r.spent.color_gs_differs);
                }
            }
        }
    }
    let plain = "[/ICCBased 7 0 R]";
    let unit = [(0.0, 1.0); 3];
    let profiles = |range: &str| {
        vec![
            stream(&format!("/N 3 /Range [{range}]"), SRGB),
            stream("/N 3", SRGB),
        ]
    };
    for range in ["0.2 0.8 0.2 0.8 0.2 0.8", "0 2 0 0.5 0 1"] {
        let (indexed, _) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
        assert_eq!(
            approx_kind(&meshes::sh_page(indexed, profiles(range))).as_deref(),
            Some("Indexed with an ICCBased base: /Range is narrower than [0, 1]"),
            "ICC {range}"
        );
    }
    for range in ["0 2 0 2 0 2", "-0.5 1.5 0 1 0 3"] {
        let (indexed, twin) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
        let own = draw(&meshes::sh_page(indexed, profiles(range)), false).unwrap();
        let twin = draw(&meshes::sh_page(twin, profiles(range)), false).unwrap();
        assert_eq!(hash_of(&own), hash_of(&twin), "ICC {range}");
        assert!(
            warned(&own, "pdf.content"),
            "ICC {range}: {:?}",
            own.warnings
        );
        assert!(
            !warned(&own, "pdf.gs_limit"),
            "ICC {range}: {:?}",
            own.warnings
        );
    }
    let (indexed, _) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
    let own = draw(&meshes::sh_page(indexed, vec![stream("/N 3", SRGB)]), false).unwrap();
    assert!(own.warnings.is_empty(), "{:?}", own.warnings);
}

/// Diff review of S1-28, item 3 (`measurements.md` §14): in a soft mask (`/S /Luminosity`, group
/// `/CS /DeviceGray`) Lab is ready (including `/Range` wider than ±128), ICCBased not on Lab with
/// `/Range` beyond [0, 1] is `NotReady` 'R9 approximate' with a kind (own ≠ the gs of the twin);
/// with `/Range` inside [0, 1] it is ready.
#[test]
fn shading_in_soft_mask_kinds() {
    let masked = |space: &str, c0: &str, c1: &str, profile: Option<Vec<u8>>| {
        let mut pdf = Pdf::new(MB, "/M0 gs 0 0 0 1 k 0 0 100 100 re f");
        pdf.resources =
            "/ExtGState << /M0 << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
             /CS /DeviceGray >> /Resources << /Shading << /Sh0 6 0 R >> >>",
            b"/Sh0 sh",
        ));
        let f = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>");
        pdf.objects
            .push(t2(space, "10 0 90 0", "false false", &f, "").into_bytes());
        pdf.objects.extend(profile);
        pdf.bytes()
    };
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
    assert_eq!(
        approx_kind(&masked(
            &lab("-100 100 -100 100"),
            "90 -60 40",
            "30 60 -40",
            None
        )),
        None
    );
    assert_eq!(
        approx_kind(&masked(
            &lab("-200 200 -200 200"),
            "50 -150 0",
            "50 150 0",
            None
        )),
        None
    );
    let icc = |range: &str| Some(stream(&format!("/N 3 /Range [{range}]"), SRGB));
    for range in ["0 2 0 2 0 2", "-0.5 1 0 1 0 1"] {
        assert_eq!(
            approx_kind(&masked(
                "[/ICCBased 7 0 R]",
                "0 0.2 0.8",
                "0.9 0.9 0",
                icc(range)
            ))
            .as_deref(),
            Some("ICC with a Range outside [0, 1] in a soft mask"),
            "{range}"
        );
    }
    assert_eq!(
        approx_kind(&masked(
            "[/ICCBased 7 0 R]",
            "0.3 0.2 0.8",
            "0.6 0.5 0.4",
            icc("0.2 0.8 0.2 0.8 0.2 0.8")
        )),
        None
    );
}

/// Diff review of S1-28, item 8 (`measurements.md` §9): the value of the function at a vertex of a
/// type 5 mesh outside [0, 1] is limited by the standard (ISO 32000-1 Table 83); `pdf.by_standard`
/// is for DeviceCMYK (gs does not limit the value and wraps it), not for DeviceGray and DeviceRGB
/// (the conversion to the device clamps by itself, no difference from gs).
#[test]
fn mesh_vertex_limit_warns_where_visible() {
    for (space, c1, warn) in [
        ("/DeviceCMYK", "1.5 0 0 0", true),
        ("/DeviceRGB", "1.5 0 0", false),
        ("/DeviceGray", "1.5", false),
    ] {
        let zeros = vec!["0"; c1.split(' ').count()].join(" ");
        let f = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{zeros}] /C1 [{c1}] /N 1 >>");
        let mut m = meshes::Mesh::with_function(5, &f);
        m.space = space.into();
        m.extra = " /VerticesPerRow 2".into();
        let row = |y: f64, a: f64, b: f64| meshes::Record {
            flag: None,
            points: vec![(20.0, y), (180.0, y)],
            colors: vec![vec![a], vec![b]],
        };
        let pdf = meshes::sh_page(
            m.stream(&[row(20.0, 0.0, 0.5), row(180.0, 0.7, 1.0)]),
            Vec::new(),
        );
        let r = draw(&pdf, false).unwrap();
        // The records of kind Ts1 (brief S1-50, landing 1: the DeviceGray of a shading is K = 1 −
        // g, an event by the function table) are not about the vertex limit: not counted here.
        let gray = |t: &str| {
            t.starts_with(ifpdf_render::GRAY_BY_STANDARD)
                || t.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
        };
        assert_eq!(
            r.warnings
                .iter()
                .any(|w| w.code == "pdf.by_standard" && !gray(&w.text)),
            warn,
            "{space}: {:?}",
            r.warnings
        );
    }
}
