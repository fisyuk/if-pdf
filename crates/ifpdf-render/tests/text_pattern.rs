//! Text with a pattern (brief S1-73 P2): relations without gs on the scenes of
//! `docs/tasks/S1-73/method/s173_p2.py` (`tests/fixtures/s173_p2/`; Helvetica 60 pt, 'HH', `3 w`;
//! Ph is an axial shading pattern with C 0 → 1 along x 0…200, and C > 0 everywhere at the text).

mod common;

use ifpdf_render::{Error, Rendered, Samples};

/// A scene of the `s173_p2.py` set.
fn scene(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/s173_p2/{name}.pdf",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn draw(pdf: &[u8], dpi: u32, gs_mode: bool) -> Result<Rendered, Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = common::gs_options(dpi);
    options.gs_mode = gs_mode;
    ifpdf_render::render(&doc, &page, &options)
}

fn drawn(name: &str, dpi: u32, gs_mode: bool) -> Rendered {
    draw(&scene(name), dpi, gs_mode)
        .unwrap_or_else(|e| panic!("{name}, {dpi} dpi, gs mode {gs_mode}: {e}"))
}

/// Pixels with colourant on the plate `plate`.
fn inked(r: &Rendered, plate: &[u8]) -> Vec<bool> {
    let plane = r
        .plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == plate)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(plate)));
    match &plane.samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// 8-bit twins, 72 and 300 dpi.
const DPIS: [u32; 2] = [72, 300];

/// T1: the shading pattern Ph paints at the text the same area as solid cyan (ISO 32000-2 §9.3.6:
/// 'the same effects for a text object as they do for a path object'): fill `Tr` 0 (h1), stroke
/// `Tr` 1 (a5), 2 with a K fill per glyph (b3), 5 with a clip (c2), stroke with overprint (e3;
/// `OPM` does not apply to the shading pattern, so the magenta plate is different). Without `TK`
/// false; in the gs mode and outside it.
#[test]
fn shading_covers_like_solid() {
    let pairs: [(&str, &str, &[&[u8]]); 8] = [
        ("h1_fill_shade", "h1s_fill_plain", &[b"Cyan"]),
        // The compositor (step 2, T4): `CA` 0.5 for the path and the text, `Tr` 0 with `ca` 0.5.
        ("p2_path_shade_ca", "p1_path_plain_ca", &[b"Cyan"]),
        ("d3_shade_ca", "d1_plain_ca", &[b"Cyan"]),
        ("d5_fill_shade_ca", "d5s_fill_plain_ca", &[b"Cyan"]),
        ("a5_shade", "a1_plain", &[b"Cyan"]),
        ("b3_shade", "b1_plain", &[b"Cyan", b"Black"]),
        ("c2_clipsh", "c1s_clip_plain", &[b"Cyan", b"Magenta"]),
        ("e3_op_shade", "e1_op_plain", &[b"Cyan"]),
    ];
    for (name, twin, plates) in pairs {
        for dpi in DPIS {
            for gs_mode in [false, true] {
                let (a, b) = (drawn(name, dpi, gs_mode), drawn(twin, dpi, gs_mode));
                for &plate in plates {
                    let (x, y) = (inked(&a, plate), inked(&b, plate));
                    assert!(
                        x.iter().any(|&p| p),
                        "{name}, {dpi} dpi: plate {} is empty",
                        String::from_utf8_lossy(plate)
                    );
                    assert!(
                        x == y,
                        "{name} ≠ {twin}, {dpi} dpi, gs mode {gs_mode}, plate {}",
                        String::from_utf8_lossy(plate)
                    );
                }
            }
        }
    }
}

/// T1, T3, T4: a text stroke with the tiling pattern Ps (the cell is solid cyan) is byte for byte
/// equal to a stroke with cyan: `Tr` 1 (a2 = a1), 2 with a K fill per glyph (b2 = b1), 5 with a
/// clip and a magenta fill after it (c1 = c1s), under the compositor `CA` 0.5 (d2 = d1) and `TK`
/// true with an overlap (f2 = f1). 8-bit, 72 and 300 dpi, in the gs mode and outside it; the
/// `pdf.by_standard` records are the same.
#[test]
fn tiling_stroke_equals_solid() {
    let pairs = [
        ("a2_tile", "a1_plain"),
        ("b2_tile", "b1_plain"),
        ("c1_clip", "c1s_clip_plain"),
        ("d2_tile_ca", "d1_plain_ca"),
        ("f2_tile_tk", "f1_plain_tk"),
    ];
    for (name, twin) in pairs {
        for dpi in DPIS {
            for gs_mode in [false, true] {
                let (a, b) = (drawn(name, dpi, gs_mode), drawn(twin, dpi, gs_mode));
                let at = format!("{name} ≠ {twin}, {dpi} dpi, gs mode {gs_mode}");
                assert!(inked(&a, b"Cyan").iter().any(|&p| p), "{at}: empty");
                assert_eq!(
                    common::plates_hash(&common::to_gsref(&a.plates)),
                    common::plates_hash(&common::to_gsref(&b.plates)),
                    "{at}"
                );
                let standard = |r: &Rendered| {
                    r.warnings
                        .iter()
                        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
                        .map(|w| w.text.clone())
                        .collect::<Vec<_>>()
                };
                assert_eq!(standard(&a), standard(&b), "{at}: pdf.by_standard");
            }
        }
    }
}

/// T1, T3, the 'one area' rule: showing a space `( ) Tj` (an empty outline) with `Tr` 1 and the
/// tiling pattern Ps, then a path `S` with the same Ps: tiles only in the area of the path: the
/// plates and the number of cell executions are as for one path; one show alone gives neither tiles
/// nor colourant.
#[test]
fn empty_show_takes_no_tiles_of_later_path() {
    let page = |content: &str| {
        let mut pdf = common::Pdf::new("0 0 100 100", content);
        pdf.resources = "/Pattern << /P 5 0 R >> /Font << /F << /Type /Font /Subtype /Type1 \
                         /BaseFont /Helvetica >> >>"
            .into();
        pdf.objects.push(common::stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
             /YStep 10 /Resources << >>",
            b"1 0 0 0 k 0 0 10 10 re f",
        ));
        pdf.bytes()
    };
    let show = "BT /F 60 Tf 1 Tr 10 20 Td ( ) Tj ET";
    let path = "10 10 m 90 90 l S";
    for dpi in DPIS {
        for gs_mode in [false, true] {
            let render = |content: String| {
                draw(&page(&content), dpi, gs_mode)
                    .unwrap_or_else(|e| panic!("{content}, {dpi} dpi: {e}"))
            };
            let both = render(format!("/Pattern CS /P SCN 3 w {show} {path}"));
            let alone = render(format!("/Pattern CS /P SCN 3 w {path}"));
            let empty = render(format!("/Pattern CS /P SCN 3 w {show}"));
            let at = format!("{dpi} dpi, gs mode {gs_mode}");
            assert!(alone.spent.tiles > 0, "{at}");
            assert_eq!(both.spent.tiles, alone.spent.tiles, "{at}");
            assert_eq!(
                common::plates_hash(&common::to_gsref(&both.plates)),
                common::plates_hash(&common::to_gsref(&alone.plates)),
                "{at}"
            );
            assert_eq!(empty.spent.tiles, 0, "{at}");
            assert!(!inked(&empty, b"Cyan").iter().any(|&p| p), "{at}");
        }
    }
}

/// T6, a limitation: one area per show. f5 (`TK` false, glyph overlap, `CA` 0.5, stroke Ps) outside
/// the gs mode: by §9.3.8 the glyphs are separate objects and the overlap accumulates (so in the
/// solid twin f4), but the engine, like gs (the table of the S1-73 P2 brief: C 1 744 at f1–f6,
/// overlap not accumulated), gives one area per show: f5 is byte for byte equal to itself in the gs
/// mode and to f2 (`TK` true), cyan as a single value. 72 and 300 dpi. The 'For QUEUE' line is the
/// model of the record.
#[test]
fn tiling_stroke_no_knockout_one_region_per_show() {
    let values = |r: &Rendered| {
        let plane = r
            .plates
            .planes
            .iter()
            .find(|p| p.name.as_bytes() == b"Cyan")
            .expect("the cyan plate");
        match &plane.samples {
            Samples::U8(v) => v
                .iter()
                .copied()
                .filter(|&x| x != 0)
                .collect::<std::collections::BTreeSet<u8>>(),
            Samples::U16(_) => panic!("8 bits"),
        }
    };
    let hash = |r: &Rendered| common::plates_hash(&common::to_gsref(&r.plates));
    for dpi in DPIS {
        let f5 = drawn("f5_tile_nk", dpi, false);
        assert_eq!(
            values(&f5).len(),
            1,
            "f5, {dpi} dpi: the overlap is not accumulated"
        );
        assert_eq!(
            hash(&f5),
            hash(&drawn("f5_tile_nk", dpi, true)),
            "f5, {dpi} dpi"
        );
        assert_eq!(
            hash(&f5),
            hash(&drawn("f2_tile_tk", dpi, false)),
            "f5 ≠ f2, {dpi} dpi"
        );
        let f4 = drawn("f4_plain_nk", dpi, false);
        assert!(
            values(&f4).len() > 1,
            "f4, {dpi} dpi: the overlap is accumulated (§9.3.8)"
        );
    }
}

/// T1, T2: `Tr` 2 with fill Ph and a cyan stroke (b5): the fill is drawn (before P2 it was empty
/// without a failure): the cyan of b5 = (cyan ∪ black) of the twin b1 with a K fill, no black.
#[test]
fn shading_fill_of_fill_stroke_text_draws() {
    for dpi in DPIS {
        for gs_mode in [false, true] {
            let (a, b) = (
                drawn("b5_shfill", dpi, gs_mode),
                drawn("b1_plain", dpi, gs_mode),
            );
            let union: Vec<bool> = inked(&b, b"Cyan")
                .iter()
                .zip(inked(&b, b"Black"))
                .map(|(&c, k)| c || k)
                .collect();
            assert!(
                inked(&a, b"Cyan") == union,
                "b5, {dpi} dpi, gs mode {gs_mode}"
            );
            assert!(!inked(&a, b"Black").iter().any(|&k| k), "b5: no black");
        }
    }
}

/// T1, protection: an `ImageMask` stencil painted with a shading pattern is a failure 'R9 shading
/// pattern' of the kind 'pattern off the area', not a silent skip.
#[test]
fn stencil_by_shading_is_refused() {
    let mut pdf = common::Pdf::new(
        "0 0 100 100",
        "/Pattern cs /P scn q 80 0 0 80 10 10 cm /M Do Q",
    );
    pdf.resources = "/Pattern << /P 5 0 R >> /XObject << /M 6 0 R >>".into();
    pdf.objects.push(
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
          /Coords [0 0 100 0] /Extend [true true] /Function << /FunctionType 2 \
          /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>"
            .to_vec(),
    );
    pdf.objects.push(common::stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
         /BitsPerComponent 1",
        &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
    ));
    match draw(&pdf.bytes(), 72, false) {
        Err(Error::NotReady(missing)) => assert!(
            missing.iter().any(|m| m.task == "R9 shading pattern"
                && m.kinds
                    .iter()
                    .any(|k| k.contains("pattern outside the drawing area"))),
            "{missing:?}"
        ),
        other => panic!("expected NotReady: {:?}", other.map(|r| r.warnings)),
    }
}

/// T2, scenes with gs: b3 (`Tr` 2, stroke Ph), b5 (`Tr` 2, fill Ph), b2, b4 (`Tr` 2, stroke Ps,
/// fill K or Py; step 4) and p5 (b3 under the compositor) outside the gs mode: by the standard,
/// fill and stroke per glyph; f6 (`TK` false, overlap, `CA` 0.5): the glyphs are composed with each
/// other (§9.3.8, T6). The rows of `shading.tsv` are with the size `std`; in the gs mode (a show as
/// a fill, then a stroke, as one object) byte for byte = gs at 72 and 300 dpi, `tiffsep` and
/// `psdcmyk16` (the recipe of the `shading.tsv` set); outside the gs mode ≠ gs and writes
/// `pdf.by_standard`.
#[test]
fn fill_stroke_gs_mode_is_gs() {
    if !common::gs_ready("fill_stroke_gs_mode_is_gs") {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s173p2-fill-stroke");
    for name in [
        "b3_shade",
        "b5_shfill",
        "p5_text_shade_cmp",
        "f6_shade_nk",
        "b2_tile",
        "b4_tiles",
        // `Tr` 2 in the implicit group with a pattern part (brief S1-85, check 2): d4, d6
        // (shading), t2 (tiling stroke), t3 (tiling fill) of `tests/fixtures/s185/`.
        "d4_shade_ca2",
        "d6_shfill_ca",
        "s185/t2",
        "s185/t3",
    ] {
        let pdf = match name.split_once('/') {
            Some((dir, file)) => {
                let path = format!(
                    "{}/tests/fixtures/{dir}/{file}.pdf",
                    env!("CARGO_MANIFEST_DIR")
                );
                std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
            }
            None => scene(name),
        };
        let name = name.replace('/', "-");
        let name = name.as_str();
        let input = common::input(&dir.0, name, &pdf);
        for dpi in DPIS {
            for (device, bits) in [
                (gsref::Device::Tiffsep, ifpdf_render::Bits::Eight),
                (gsref::Device::Psdcmyk16, ifpdf_render::Bits::Sixteen),
            ] {
                let mut recipe = gsref::Recipe::new(device, dpi);
                recipe.profiles = Some(common::Set::Gsref.recipe());
                let (reference, _) =
                    gsref::reference(&cache, &input, 1, &recipe).expect("gs reference");
                let gs = common::plates_hash(&reference);
                let own = |gs_mode: bool| {
                    let doc = common::open(&pdf);
                    let page = doc.page(1).expect("page").expect("the page can be read");
                    let mut options = common::gs_options(dpi);
                    options.bits = bits;
                    options.gs_mode = gs_mode;
                    ifpdf_render::render(&doc, &page, &options)
                        .unwrap_or_else(|e| panic!("{name}, {dpi} dpi: {e}"))
                };
                let at = format!("{name}, {dpi} dpi, {device:?}");
                let gs_mode = own(true);
                assert_eq!(
                    common::plates_hash(&common::to_gsref(&gs_mode.plates)),
                    gs,
                    "{at}: gs mode ≠ gs"
                );
                let standard = own(false);
                assert_ne!(
                    common::plates_hash(&common::to_gsref(&standard.plates)),
                    gs,
                    "{at}: by the standard = gs"
                );
                assert!(
                    standard
                        .warnings
                        .iter()
                        .any(|w| w.code == ifpdf_content::BY_STANDARD),
                    "{at}: no pdf.by_standard: {:?}",
                    standard.warnings
                );
            }
        }
    }
}
