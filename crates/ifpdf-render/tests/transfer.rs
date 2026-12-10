//! Page transfer as a form (brief S1-33, A3 'render', 'feature', A5 'render'): a sheet with
//! MediaBox `[0 0 size]` and the content `q /F Do Q` against a source with `page_box` = `clip`; the
//! group is by `Composes`. The own render always; gs 10.08.0 `tiffsep` on macOS through the `gsref`
//! cache (`common::gs_ready`).
mod common;

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::testing::{flat, zlib};
use ifpdf_model::{
    BoxKind, Category, Dict, Document, FormGroup, FormOptions, Limits, Object, PageSpec, Put, Rect,
    SaveOptions, StreamData, Transfer, Version,
};
use ifpdf_render::{Composes, Error};

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// File: catalog 1 (`catalog`), tree 2, page 3 (`page`), bodies `extra`.
fn pdf(catalog: &str, page: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let cat = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let pg = format!("<< /Type /Page /Parent 2 0 R {page} >>");
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, cat.as_bytes()),
        (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, 0, pg.as_bytes()),
    ];
    objects.extend(extra.iter().map(|(n, b)| (*n, 0, b.as_slice())));
    flat("1.7", &objects)
}

fn group_of(doc: &Document) -> FormGroup {
    let page = doc.page(1).unwrap().unwrap();
    if Composes::new(doc, true).unwrap().page(&page).unwrap() {
        FormGroup::Isolate
    } else {
        FormGroup::Drop
    }
}

/// A sheet: the form of page 1 of the source on a page of its own size; `background` is before the
/// form, `after` is after it; `width` is the sheet width (`None` is the form size).
fn sheet_with(
    src: &[u8],
    clip: BoxKind,
    background: &str,
    after: &str,
    width: Option<f64>,
) -> Vec<u8> {
    let source = common::open(src);
    let options = FormOptions {
        clip,
        ..FormOptions::new(group_of(&source))
    };
    let mut sheet = Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap();
    let form = Transfer::new(&source)
        .forms(&mut sheet, &[1], &options)
        .unwrap()
        .value
        .remove(0);
    let (w, h) = form.size;
    sheet
        .insert_pages(
            1,
            &[PageSpec::new(Rect {
                left: 0.0,
                bottom: 0.0,
                right: width.unwrap_or(w),
                top: h,
            })],
        )
        .unwrap();
    sheet
        .edit_pages(|edit| {
            let name = edit.add_resource(
                1,
                Category::XObject,
                Object::Ref(form.id),
                None,
                &BTreeSet::new(),
            )?;
            let ops = format!(
                "{background}\nq /{} Do Q\n{after}",
                String::from_utf8_lossy(name.as_bytes())
            );
            let part = edit.batch().add(Put::Stream {
                dict: Dict::default(),
                data: StreamData::Plain(ops.into_bytes().into()),
            })?;
            edit.set_contents(1, &[part])
        })
        .unwrap();
    sheet.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

fn sheet(src: &[u8], clip: BoxKind) -> Vec<u8> {
    sheet_with(src, clip, "", "", None)
}

fn own(bytes: &[u8], page_box: BoxKind) -> Result<gsref::Rendered, Error> {
    let doc = common::open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let mut options = common::gs_options(72);
    options.page_box = page_box;
    ifpdf_render::render(&doc, &page, &options).map(|r| common::to_gsref(&r.plates))
}

fn values(samples: &gsref::Samples) -> Vec<u32> {
    match samples {
        gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
        gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
    }
}

/// A plate difference: the number of samples and the largest difference; the window `width` ×
/// height on the left.
fn differ(a: &gsref::Rendered, b: &gsref::Rendered) -> (usize, u32) {
    assert_eq!(a.height, b.height, "raster height");
    let by_name = |r: &gsref::Rendered| -> BTreeMap<Vec<u8>, Vec<u32>> {
        r.plates
            .iter()
            .map(|p| (p.name.clone(), values(&p.ink)))
            .collect()
    };
    let (pa, pb) = (by_name(a), by_name(b));
    let names: BTreeSet<&Vec<u8>> = pa.keys().chain(pb.keys()).collect();
    let (mut count, mut most) = (0, 0);
    let width = a.width.min(b.width) as usize;
    for name in names {
        let empty = Vec::new();
        let (va, vb) = (
            pa.get(name).unwrap_or(&empty),
            pb.get(name).unwrap_or(&empty),
        );
        for row in 0..a.height as usize {
            for col in 0..width {
                let x = va.get(row * a.width as usize + col).copied().unwrap_or(0);
                let y = vb.get(row * b.width as usize + col).copied().unwrap_or(0);
                if x != y {
                    count += 1;
                    most = most.max(x.abs_diff(y));
                }
            }
        }
    }
    (count, most)
}

fn page_box(kind: BoxKind) -> gsref::PageBox {
    match kind {
        BoxKind::Media => gsref::PageBox::Media,
        BoxKind::Crop => gsref::PageBox::Crop,
        BoxKind::Trim => gsref::PageBox::Trim,
        BoxKind::Bleed => gsref::PageBox::Bleed,
        BoxKind::Art => gsref::PageBox::Art,
    }
}

fn gs(dir: &std::path::Path, name: &str, bytes: &[u8], kind: BoxKind) -> gsref::Rendered {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<gsref::Cache>> = std::sync::OnceLock::new();
    let cache = CACHE
        .get_or_init(|| std::sync::Mutex::new(common::cache()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let input = common::input(dir, name, bytes);
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
    recipe.profiles = Some(common::Set::Gsref.recipe());
    recipe.page_box = page_box(kind);
    gsref::reference(&cache, &input, 1, &recipe)
        .expect("gs reference")
        .0
}

/// The content and resources of the G1 measurement (`method/group_mk.py`, a 200 × 200 pt page).
const G1_CONTENT: &str = "0.8 0 0 0 k 20 20 100 160 re f q /A gs 0 0.7 0 0 k 70 40 110 120 re f Q q /A gs /CS1 cs 0.5 scn 40 90 140 30 re f Q";
const G1_RESOURCES: &str = "/ExtGState << /A << /BM /Multiply /ca 0.6 >> >> /ColorSpace << /CS1 [/Separation /PROBE /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>] >>";

const MARK: &[u8] = b"0 0 0 1 k 0 0 20 20 re f 1 0 0 rg 30 10 40 30 re f";

/// A render case: the source, the box, the tolerance of the own render and of gs (levels).
struct Case {
    label: &'static str,
    bytes: Vec<u8>,
    clip: BoxKind,
    own: u32,
    gs: Option<u32>,
}

fn case(
    label: &'static str,
    page: &str,
    extra: Vec<(u32, Vec<u8>)>,
    own: u32,
    gs: Option<u32>,
) -> Case {
    Case {
        label,
        bytes: pdf("", page, &extra),
        clip: BoxKind::Crop,
        own,
        gs,
    }
}

const VIEW: &str = "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << >>";

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for rotate in [0, 90, 180, 270] {
        for unit in ["1", "2"] {
            let label: &'static str =
                Box::leak(format!("geometry r{rotate} u{unit}").into_boxed_str());
            cases.push(case(
                label,
                &format!("/MediaBox [0 0 100 80] /CropBox [5 3 90 77] /Rotate {rotate} /UserUnit {unit} /Contents 4 0 R /Annots [7 0 R]"),
                vec![
                    (4, stream("", MARK)),
                    (7, b"<< /Type /Annot /Subtype /Square /Rect [40 40 80 60] /F 4 /AP << /N 8 0 R >> >>".to_vec()),
                    (8, stream("/Type /XObject /Subtype /Form /BBox [10 5 30 25] /Matrix [0 1 -1 0 0 0] /Resources << >>", b"0 1 0 0 k 10 5 20 20 re f")),
                ],
                0,
                Some(0),
            ));
        }
    }
    let mut trim = case(
        "clip Trim",
        "/MediaBox [0 0 100 80] /TrimBox [10 10 70 60] /Contents 4 0 R",
        vec![(4, stream("", MARK))],
        0,
        Some(0),
    );
    trim.clip = BoxKind::Trim;
    cases.push(trim);
    cases.push(case(
        "three parts",
        "/MediaBox [0 0 100 80] /Contents [4 0 R 5 0 R 6 0 R]",
        vec![
            (4, stream("/Filter /FlateDecode", &zlib(b"1 0 0"))),
            (5, stream("", b"rg 0 0 50")),
            (6, stream("", b"50 re f")),
        ],
        0,
        Some(0),
    ));
    // G1: group × transparency × an unused `/ExtGState` with `/BM`.
    let groups = [
        ("RGB", "/Group << /S /Transparency /CS /DeviceRGB >>"),
        ("CMYK", "/Group << /S /Transparency /CS /DeviceCMYK >>"),
        ("without CS", "/Group << /S /Transparency >>"),
        ("without a group", ""),
    ];
    for (name, group) in groups {
        for (kind, resources, content) in [
            ("прозрачность", G1_RESOURCES, G1_CONTENT),
            (
                "без прозрачности",
                "",
                "0 0 0 1 k 0 0 40 40 re f 1 0 0 0 k 30 30 40 40 re f",
            ),
            (
                "unused BM",
                "/ExtGState << /A << /BM /Multiply >> >>",
                "0 0 0 1 k 0 0 40 40 re f 1 0 0 0 k 30 30 40 40 re f",
            ),
        ] {
            let label: &'static str = Box::leak(format!("G1 {name} {kind}").into_boxed_str());
            // An RGB group with transparency: the G1 measurement with the `gsref` profiles gives 21
            // 600 samples up to 10 levels for both the own render and gs (`measurements.md`,
            // 'Executor: F1'); for gs with the default profiles up to 1 (the brief author's
            // measurement).
            let rgb = if name == "RGB" && kind == "прозрачность" {
                10
            } else {
                0
            };
            cases.push(case(
                label,
                &format!(
                    "/MediaBox [0 0 200 200] {group} /Resources << {resources} >> /Contents 4 0 R"
                ),
                vec![(4, stream("", content.as_bytes()))],
                rgb,
                // S1-50 C9: by the standard the page group `/CS /DeviceRGB` acts without
                // transparency, on the page and on the sheet (the form keeps the group); gs
                // uses it on the sheet (a form `/Group` turns its compositor on) but not on
                // the source page, so gs does not equal itself here.
                (name != "RGB" || kind != "без прозрачности").then_some(rgb),
            ));
        }
    }
    // S1: an RGB group, the feature and a printable annotation in K.
    cases.push(case(
        "S1 annotation K in an RGB group",
        "/MediaBox [0 0 200 200] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ExtGState << /GS1 << /BM /Multiply /ca 0.6 >> >> >> /Contents 4 0 R /Annots [7 0 R]",
        vec![
            (4, stream("", b"0 0 0 1 k 10 10 80 80 re f q /GS1 gs 0 0.7 0 0 k 30 30 50 50 re f Q")),
            (7, b"<< /Type /Annot /Subtype /Stamp /F 4 /Rect [110 110 190 190] /AP << /N 8 0 R >> >>".to_vec()),
            (8, stream("/Type /XObject /Subtype /Form /BBox [0 0 80 80] /Resources << >>", b"0 0 0 1 k 0 0 80 80 re f")),
        ],
        1,
        Some(1),
    ));
    // Bi: an appearance with an isolated RGB group on a page without the feature.
    cases.push(case(
        "Bi вид с /I true без признака",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Annots [7 0 R]",
        vec![
            (4, stream("", b"0 1 0 0 k 0 0 60 60 re f")),
            (7, b"<< /Type /Annot /Subtype /Square /Rect [20 20 60 40] /F 4 /AP << /N 8 0 R >> >>".to_vec()),
            (8, stream("/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << >> /Group << /S /Transparency /CS /DeviceRGB /I true >>", b"0 0 0 1 k 0 0 40 20 re f")),
        ],
        0,
        Some(0),
    ));
    // E: an appearance without `/Type` and `/Subtype`; the name from the page resources.
    cases.push(case(
        "E вид без /Subtype, имя страницы",
        "/MediaBox [0 0 100 80] /Resources << /ExtGState << /Half << /CA 1 >> >> >> /Contents 4 0 R /Annots [7 0 R]",
        vec![
            (4, stream("", b"0 1 0 0 k 0 0 60 60 re f")),
            (7, b"<< /Type /Annot /Subtype /Square /Rect [20 20 60 40] /F 4 /AP << /N 8 0 R >> >>".to_vec()),
            (8, stream("/BBox [0 0 40 20] /Resources << >>", b"/Half gs 0 0 1 0 k 0 0 40 20 re f")),
        ],
        0,
        Some(0),
    ));
    cases
}

/// A3 'render': the own render of the sheet equals the source within the tolerance of the case.
#[test]
fn form_plates_equal_page_plates_own() {
    let mut table = Vec::new();
    for case in cases() {
        let sheet = sheet(&case.bytes, case.clip);
        let source = own(&case.bytes, case.clip).unwrap_or_else(|e| panic!("{}: {e}", case.label));
        let placed = own(&sheet, BoxKind::Media).unwrap_or_else(|e| panic!("{}: {e}", case.label));
        assert_eq!(
            (source.width, source.height),
            (placed.width, placed.height),
            "{}",
            case.label
        );
        let (count, most) = differ(&source, &placed);
        table.push(format!("{}: {count} samples, up to {most}", case.label));
        assert!(
            most <= case.own,
            "{}: {count} samples, up to {most}",
            case.label
        );
    }
    eprintln!("own render:\n{}", table.join("\n"));
}

/// A3 'render', gs `tiffsep -r72` with `-dUse<Box>Box` for the source.
#[test]
fn form_plates_equal_page_plates_gs() {
    if !common::gs_ready("transfer::form_plates_equal_page_plates_gs") {
        return;
    }
    let temp = common::Temp::new("transfer-gs");
    let mut table = Vec::new();
    for (k, case) in cases().iter().enumerate() {
        let Some(limit) = case.gs else { continue };
        let sheet = sheet(&case.bytes, case.clip);
        let source = gs(&temp.0, &format!("s{k}"), &case.bytes, case.clip);
        let placed = gs(&temp.0, &format!("t{k}"), &sheet, BoxKind::Media);
        assert_eq!(
            (source.width, source.height),
            (placed.width, placed.height),
            "{}",
            case.label
        );
        let (count, most) = differ(&source, &placed);
        table.push(format!("{}: {count} samples, up to {most}", case.label));
        assert!(
            most <= limit,
            "{}: {count} samples, up to {most}",
            case.label
        );
    }
    eprintln!("gs:\n{}", table.join("\n"));
}

/// `/BM [/Multiply]` as an array without the gs feature (F1b): `Isolate`; the own render is equal,
/// for gs record the difference. An RGB group and a page without `/Group`.
#[test]
fn blend_array_without_gs_sign() {
    let temp = common::Temp::new("transfer-bm");
    for group in ["/Group << /S /Transparency /CS /DeviceRGB >>", ""] {
        let bytes = pdf(
            "",
            &format!(
                "/MediaBox [0 0 100 80] {group} /Contents 4 0 R /Resources << /ExtGState << /A 5 0 R >> >>"
            ),
            &[
                (
                    4,
                    stream(
                        "",
                        b"0 1 1 0 k 0 0 60 60 re f /A gs 1 0 1 0 k 20 20 60 50 re f",
                    ),
                ),
                (5, b"<< /BM [/Multiply] >>".to_vec()),
            ],
        );
        assert_eq!(
            group_of(&common::open(&bytes)),
            FormGroup::Isolate,
            "{group}"
        );
        let sheet = sheet(&bytes, BoxKind::Crop);
        let (count, most) = differ(
            &own(&bytes, BoxKind::Crop).unwrap(),
            &own(&sheet, BoxKind::Media).unwrap(),
        );
        assert!(
            most <= u32::from(!group.is_empty()),
            "{group}: {count}, up to {most}"
        );
        if common::gs_ready("transfer::blend_array_without_gs_sign") {
            let (count, most) = differ(
                &gs(&temp.0, "bm_s", &bytes, BoxKind::Crop),
                &gs(&temp.0, "bm_t", &sheet, BoxKind::Media),
            );
            eprintln!("F1b {group:?}: gs {count} samples, up to {most}");
        }
    }
}

/// Not ready in the own render: a CalRGB group, `/DefaultRGB` = DeviceN (F5): both `NotReady`; gs
/// is within the tolerance. `/DefaultCMYK` = ICCBased is not checked: the synthetic set has no CMYK
/// profile.
#[test]
fn not_ready_on_both_sides_and_gs() {
    let temp = common::Temp::new("transfer-nr");
    let function = b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>".to_vec();
    let cases = [
        (
            "CalRGB",
            "/Group << /S /Transparency /CS [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> /Resources << /ExtGState << /A << /BM /Multiply /ca 0.6 >> >> >>",
            b"0.8 0 0 0 k 20 20 60 50 re f q /A gs 0 0.7 0 0 k 40 30 50 40 re f Q".to_vec(),
            // gs with the `gsref` profiles: 1 200 samples up to 19 (`measurements.md`, 'Executor:
            // F1').
            19,
        ),
        (
            "DefaultRGB DeviceN",
            "/Resources << /ColorSpace << /DefaultRGB [/DeviceN [/A /B /C] /DeviceCMYK 9 0 R] >> >> /Annots [7 0 R]",
            b"0 1 0 0 k 0 0 60 60 re f".to_vec(),
            0,
        ),
    ];
    for (label, page, content, limit) in cases {
        let bytes = pdf(
            "",
            &format!("/MediaBox [0 0 100 80] {page} /Contents 4 0 R"),
            &[
                (4, stream("", &content)),
                (7, b"<< /Type /Annot /Subtype /Square /Rect [20 20 60 40] /F 4 /AP << /N 8 0 R >> >>".to_vec()),
                (8, stream(VIEW, b"1 0 0 rg 0 0 40 20 re f")),
                (9, function.clone()),
            ],
        );
        let sheet = sheet(&bytes, BoxKind::Crop);
        // Before S1-34 the own render does not draw `/Default*` and CalRGB groups (F5): both
        // `NotReady`; when it draws, the plates are equal.
        match own(&bytes, BoxKind::Crop) {
            Err(Error::NotReady(_)) => assert!(
                matches!(own(&sheet, BoxKind::Media), Err(Error::NotReady(_))),
                "{label}"
            ),
            Ok(source) => {
                let (count, most) = differ(&source, &own(&sheet, BoxKind::Media).unwrap());
                eprintln!("{label}: own {count} samples, up to {most}");
                assert!(most <= limit, "{label}");
            }
            Err(error) => panic!("{label}: {error}"),
        }
        if common::gs_ready("transfer::not_ready_on_both_sides_and_gs") {
            let (count, most) = differ(
                &gs(&temp.0, &format!("{label}_s"), &bytes, BoxKind::Crop),
                &gs(&temp.0, &format!("{label}_t"), &sheet, BoxKind::Media),
            );
            eprintln!("{label}: gs {count} samples, up to {most}");
            assert!(most <= limit, "{label}: {count}, up to {most}");
        }
    }
}

/// F6: `q` without `Q` at the end: the data as they are; the sheet fails in the own render, gs is
/// equal.
#[test]
fn unbalanced_q_is_copied_as_is() {
    let bytes = pdf(
        "",
        "/MediaBox [0 0 100 80] /Contents 4 0 R",
        &[(4, stream("", b"q 0 0 0 1 k 0 0 40 40 re f"))],
    );
    let sheet = sheet(&bytes, BoxKind::Crop);
    assert!(own(&bytes, BoxKind::Crop).is_ok());
    assert!(
        own(&sheet, BoxKind::Media).is_err(),
        "a form with q without Q: repaired by gs"
    );
    if common::gs_ready("transfer::unbalanced_q_is_copied_as_is") {
        let temp = common::Temp::new("transfer-q");
        let (count, most) = differ(
            &gs(&temp.0, "q_s", &bytes, BoxKind::Crop),
            &gs(&temp.0, "q_t", &sheet, BoxKind::Media),
        );
        assert_eq!((count, most), (0, 0));
    }
}

/// F9: `BDC /OC` to a switched-off layer without `EMC`: the 'form' kind is equal; on the sheet the
/// neighbour to the right is hidden after the form, on the page by itself it is not (record).
#[test]
fn unclosed_marked_content_spills_on_the_sheet() {
    let bytes = pdf(
        "/OCProperties << /OCGs [9 0 R] /D << /OFF [9 0 R] >> >>",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Resources << /Properties << /x 9 0 R >> >>",
        &[
            (
                4,
                stream(
                    "",
                    b"0 0 0 1 k 0 0 40 40 re f /OC /x BDC 1 0 0 0 k 50 0 40 40 re f",
                ),
            ),
            (9, b"<< /Type /OCG /Name (L) >>".to_vec()),
        ],
    );
    let form_view = sheet(&bytes, BoxKind::Crop);
    let (count, _) = differ(
        &own(&bytes, BoxKind::Crop).unwrap(),
        &own(&form_view, BoxKind::Media).unwrap(),
    );
    assert_eq!(count, 0, "kind 'form'");
    let wide = sheet_with(
        &bytes,
        BoxKind::Crop,
        "",
        "0 1 0 0 k 110 0 40 40 re f",
        Some(200.0),
    );
    let placed = own(&wide, BoxKind::Media).unwrap();
    let magenta = placed
        .plates
        .iter()
        .find(|p| p.name == b"Magenta")
        .map(|p| values(&p.ink).iter().filter(|v| **v > 0).count())
        .unwrap_or(0);
    eprintln!(
        "F9: magenta samples of the neighbour on the sheet: {magenta} (the page alone has no neighbour)"
    );
}

/// A sheet with a background under an isolated form: record the plates ('sticker').
#[test]
fn background_under_an_isolated_form() {
    let bytes = pdf(
        "",
        "/MediaBox [0 0 100 80] /Group << /S /Transparency /CS /DeviceCMYK >> /Resources << /ExtGState << /A << /BM /Multiply /ca 0.6 >> >> >> /Contents 4 0 R",
        &[(4, stream("", b"/A gs 1 0 1 0 k 20 20 60 50 re f"))],
    );
    let wide = sheet_with(&bytes, BoxKind::Crop, "0 1 1 0 k 0 0 100 80 re f", "", None);
    let placed = own(&wide, BoxKind::Media).unwrap();
    let alone = own(&bytes, BoxKind::Crop).unwrap();
    let (count, most) = differ(&alone, &placed);
    eprintln!(
        "background under a form: difference from the page without a background {count} samples, up to {most}"
    );
}

/// A broken Flate in a part of the array: the same error as the interpreter gives on this page.
#[test]
fn broken_part_fails_like_the_interpreter() {
    let bytes = pdf(
        "",
        "/MediaBox [0 0 100 80] /Contents [4 0 R 5 0 R]",
        &[
            (4, stream("", b"0 g")),
            (
                5,
                stream("/Filter /FlateDecode", b"\x78\x9c\xff\xff\xff\xff"),
            ),
        ],
    );
    let doc = common::open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    let interpreter = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let expected = interpreter.inks(&page).unwrap_err();
    let mut target = Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap();
    let error = Transfer::new(&doc)
        .forms(&mut target, &[1], &FormOptions::new(FormGroup::Drop))
        .unwrap_err();
    assert_eq!(error.kind, expected.kind);
}

/// A5 'render': a page with an `/OFF` layer: the form plates are equal to the source.
#[test]
fn layer_off_renders_as_the_page() {
    let bytes = pdf(
        "/OCProperties << /OCGs [9 0 R 10 0 R] /D << /OFF [9 0 R] /Order [9 0 R 10 0 R] >> >>",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Resources << /Properties << /off 9 0 R /on 10 0 R >> >>",
        &[
            (4, stream("", b"/OC /off BDC 0 0 0 1 k 0 0 40 40 re f EMC /OC /on BDC 1 0 0 0 k 50 0 40 40 re f EMC")),
            (9, b"<< /Type /OCG /Name (Off) >>".to_vec()),
            (10, b"<< /Type /OCG /Name (On) >>".to_vec()),
        ],
    );
    let sheet = sheet(&bytes, BoxKind::Crop);
    let (count, _) = differ(
        &own(&bytes, BoxKind::Crop).unwrap(),
        &own(&sheet, BoxKind::Media).unwrap(),
    );
    assert_eq!(count, 0);
    if common::gs_ready("transfer::layer_off_renders_as_the_page") {
        let temp = common::Temp::new("transfer-oc");
        let (count, most) = differ(
            &gs(&temp.0, "oc_s", &bytes, BoxKind::Crop),
            &gs(&temp.0, "oc_t", &sheet, BoxKind::Media),
        );
        assert_eq!((count, most), (0, 0));
    }
}

/// Zh5 of the diff review (A3): printable annotations with `/OC`: to a switched-off layer (not
/// visible) and to a switched-on one; the own render of the form equals the page, record the gs
/// number.
#[test]
fn annotation_on_a_layer_off_renders_as_the_page() {
    let annot = |oc: u32, x: u32| {
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [{x} 20 {} 40] /F 4 /OC {oc} 0 R /AP << /N \
             12 0 R >> >>",
            x + 40
        )
        .into_bytes()
    };
    let bytes = pdf(
        "/OCProperties << /OCGs [9 0 R 10 0 R] /D << /OFF [9 0 R] /Order [9 0 R 10 0 R] >> >>",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Annots [7 0 R 8 0 R]",
        &[
            (4, stream("", b"0 1 0 0 k 0 0 60 60 re f")),
            (7, annot(9, 5)),
            (8, annot(10, 55)),
            (9, b"<< /Type /OCG /Name (Off) >>".to_vec()),
            (10, b"<< /Type /OCG /Name (On) >>".to_vec()),
            (12, stream(VIEW, b"0 0 0 1 k 0 0 40 20 re f")),
        ],
    );
    let sheet = sheet(&bytes, BoxKind::Crop);
    let source = own(&bytes, BoxKind::Crop).unwrap();
    let placed = own(&sheet, BoxKind::Media).unwrap();
    assert_eq!((source.width, source.height), (placed.width, placed.height));
    assert_eq!(differ(&source, &placed), (0, 0));
    if common::gs_ready("transfer::annotation_on_a_layer_off_renders_as_the_page") {
        let temp = common::Temp::new("transfer-annot-oc");
        let (count, most) = differ(
            &gs(&temp.0, "aoc_s", &bytes, BoxKind::Crop),
            &gs(&temp.0, "aoc_t", &sheet, BoxKind::Media),
        );
        eprintln!("gs, an annotation on a switched-off layer: {count} samples, up to {most}");
    }
}

/// The feature (`Composes`): resources, `/BM` as an array, the annotation `/ca`; `annotations`
/// switches the annotations off; one per document is the same as a fresh one per page; errors.
#[test]
fn composes_sign() {
    let page = |resources: &str, content: &[u8], annots: &str| {
        common::open(&pdf(
            "",
            &format!("/MediaBox [0 0 100 80] /Resources << {resources} >> /Contents 4 0 R {annots}"),
            &[
                (4, stream("", content)),
                (7, b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /ca 0.5 /AP << /N 8 0 R >> >>".to_vec()),
                (8, stream(VIEW, b"/G gs 0 g 0 0 1 1 re f")),
            ],
        ))
    };
    let sign = |doc: &Document, annotations: bool| {
        let p = doc.page(1).unwrap().unwrap();
        Composes::new(doc, annotations).unwrap().page(&p).unwrap()
    };
    let unused = page("/ExtGState << /A << /ca 0.5 >> >>", b"0 g 0 0 1 1 re f", "");
    assert!(sign(&unused, true));
    let array = page(
        "/ExtGState << /A << /BM [/Multiply] >> >>",
        b"/A gs 0 g 0 0 1 1 re f",
        "",
    );
    assert!(sign(&array, true));
    let annot = page("", b"0 g 0 0 1 1 re f", "/Annots [7 0 R]");
    assert!(sign(&annot, true), "/ca of a non-printable annotation");
    assert!(!sign(&annot, false));
    let view_array = common::open(&pdf(
        "",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Annots [7 0 R]",
        &[
            (4, stream("", b"0 g 0 0 1 1 re f")),
            (
                7,
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 8 0 R >> >>"
                    .to_vec(),
            ),
            (
                8,
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << /ExtGState << /G 9 0 R >> >>",
                    b"/G gs 0 g 0 0 1 1 re f",
                ),
            ),
            (9, b"<< /BM [/Multiply] >>".to_vec()),
        ],
    ));
    assert!(
        !sign(&view_array, false),
        "/BM as an array only in the appearance with annotations = false"
    );
    let plain = page("", b"0 g 0 0 1 1 re f", "");
    assert!(!sign(&plain, true));
    let group = common::open(&pdf(
        "",
        "/MediaBox [0 0 100 80] /Group << /S /Transparency /CS /DeviceRGB >> /Contents 4 0 R",
        &[(4, stream("", b"0 g 0 0 1 1 re f"))],
    ));
    // S1-50 C9: a page group `/CS /DeviceRGB` acts without transparency (ISO 32000-2
    // §11.4.7, Table 145); `/CS /DeviceCMYK` is the output and does not.
    assert!(
        sign(&group, true),
        "page group /CS /DeviceRGB without transparency"
    );
    let cmyk_group = common::open(&pdf(
        "",
        "/MediaBox [0 0 100 80] /Group << /S /Transparency /CS /DeviceCMYK >> /Contents 4 0 R",
        &[(4, stream("", b"0 g 0 0 1 1 re f"))],
    ));
    assert!(!sign(&cmyk_group, true), "page group /CS /DeviceCMYK");

    // One `Composes` per document gives the same answers as a fresh one for each page.
    let many = flat(
        "1.7",
        &[
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>"),
            (3, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << /ExtGState << /A << /ca 0.5 >> >> >> >>"),
            (4, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
            (5, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Group << /S /Transparency >> >>"),
        ],
    );
    let doc = common::open(&many);
    let shared = Composes::new(&doc, true).unwrap();
    for number in 1..=3 {
        let p = doc.page(number).unwrap().unwrap();
        let fresh = Composes::new(&doc, true).unwrap().page(&p).unwrap();
        assert_eq!(shared.page(&p).unwrap(), fresh, "page {number}");
    }

    // Errors: the `saves` limit of the run is the `page` error; a layer error is the `new` error.
    let deep = page("", "q ".repeat(100_001).as_bytes(), "");
    let p = deep.page(1).unwrap().unwrap();
    match Composes::new(&deep, true).unwrap().page(&p) {
        Err(Error::Pdf(error)) => assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit),
        other => panic!("{other:?}"),
    }
    let broken = common::open(&pdf("/OCProperties 5", "/MediaBox [0 0 9 9]", &[]));
    assert!(Composes::new(&broken, true).is_err());
}

/// A saturated semi-transparent colour over paper in an RGB group: the page composes with the paper
/// in RGB, and an isolated form in the sheet space after the conversion (the non-linearity of the
/// RGB → CMYK conversion). Record: the own render and gs.
#[test]
fn saturated_translucent_over_paper_is_recorded() {
    let bytes = pdf(
        "",
        "/MediaBox [0 0 100 80] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ExtGState << /A << /BM /Multiply /ca 0.6 >> >> >> /Contents 4 0 R",
        &[(
            4,
            stream(
                "",
                b"0 1 1 0 k 0 0 60 60 re f /A gs 1 0 1 0 k 20 20 60 50 re f",
            ),
        )],
    );
    let sheet = sheet(&bytes, BoxKind::Crop);
    let (count, most) = differ(
        &own(&bytes, BoxKind::Crop).unwrap(),
        &own(&sheet, BoxKind::Media).unwrap(),
    );
    eprintln!("saturated RGB over paper: own {count} samples, up to {most}");
    if common::gs_ready("transfer::saturated_translucent_over_paper_is_recorded") {
        let temp = common::Temp::new("transfer-sat");
        let (count, most) = differ(
            &gs(&temp.0, "sat_s", &bytes, BoxKind::Crop),
            &gs(&temp.0, "sat_t", &sheet, BoxKind::Media),
        );
        eprintln!("saturated RGB over paper: gs {count} samples, up to {most}");
    }
}

/// Page 1 of the source copied by `Transfer::pages` (brief S1-35) into a new document.
fn page_copy(src: &[u8]) -> Vec<u8> {
    let source = common::open(src);
    let mut target = Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap();
    Transfer::new(&source)
        .pages(&mut target, &[1], 1)
        .expect("transfer of the page");
    target.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

/// The own render of page 1 at 36 dpi, printable annotations (as the S1-35 stand, A6).
fn own36(bytes: &[u8]) -> Result<gsref::Rendered, Error> {
    let doc = common::open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let mut options = common::gs_options(36);
    options.annotations = true;
    ifpdf_render::render(&doc, &page, &options).map(|r| common::to_gsref(&r.plates))
}

/// Brief S1-35, A2 'render' (decision 15): the plates of the own render of the copied page `pages`
/// are equal to the plates of the source: a printable `Link` without an appearance with `/Border [0
/// 0 0]`, an appearance with states and `NoView`. A widget without `/AP` (its own `/FT /Tx`,
/// without `/V` and `/Parent`, `/DA` in `/AcroForm`) is not transferred by the engine (S1-63): its
/// part of the comparison is empty.
#[test]
fn page_copy_plates_equal_source() {
    let bytes = pdf(
        "/AcroForm << /Fields [5 0 R] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 11 0 R >> >> >>",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Annots [5 0 R 6 0 R 7 0 R 8 0 R]",
        &[
            (4, stream("", b"0 1 0 0 k 0 0 60 60 re f")),
            (
                5,
                b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [10 50 50 70] /F 4 >>"
                    .to_vec(),
            ),
            (
                6,
                b"<< /Type /Annot /Subtype /Link /Rect [60 10 90 30] /F 4 /Border [0 0 0] >>"
                    .to_vec(),
            ),
            (
                7,
                b"<< /Type /Annot /Subtype /Square /Rect [20 20 60 40] /F 4 /AS /On /AP << /N << /On 9 0 R /Off 10 0 R >> >> >>"
                    .to_vec(),
            ),
            (
                8,
                b"<< /Type /Annot /Subtype /Square /Rect [50 40 90 60] /F 36 /AP << /N 12 0 R >> >>"
                    .to_vec(),
            ),
            (9, stream(VIEW, b"0 0 1 0 k 0 0 40 20 re f")),
            (10, stream(VIEW, b"1 0 0 0 k 0 0 40 20 re f")),
            (
                11,
                b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            ),
            (12, stream(VIEW, b"0 0 0 1 k 0 0 40 20 re f")),
        ],
    );
    let copy = page_copy(&bytes);
    let (source, out) = (own36(&bytes).unwrap(), own36(&copy).unwrap());
    assert_eq!((source.width, source.height), (out.width, out.height));
    let names = |r: &gsref::Rendered| r.plates.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&source), names(&out));
    assert_eq!(differ(&source, &out), (0, 0));
    // The appearance of the state `/On` is drawn (yellow), not `/Off` (cyan is empty); `NoView`
    // with `Print` is printed (ISO 32000-1, table 165): the black one.
    let ink = |r: &gsref::Rendered, name: &[u8]| {
        r.plates
            .iter()
            .find(|p| p.name == name)
            .map(|p| values(&p.ink).into_iter().filter(|&v| v != 0).count())
            .unwrap_or(0)
    };
    assert!(ink(&source, b"Yellow") > 0 && ink(&source, b"Cyan") == 0);
    assert!(ink(&source, b"Black") > 0);
}

/// Brief S1-35, A2 'render' (decision 15, class 'same failure'): a printable `Link` without an
/// appearance with an underline border `/BS /S /U` (`annotation_synth`; a solid border is drawn
/// since S1-109 P2): the copy has the same `render.not_ready` as the source.
#[test]
fn page_copy_not_ready_as_source() {
    let bytes = pdf(
        "",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Annots [5 0 R]",
        &[
            (4, stream("", b"0 1 0 0 k 0 0 60 60 re f")),
            (
                5,
                b"<< /Type /Annot /Subtype /Link /Rect [60 10 90 30] /F 4 /BS << /S /U >> >>"
                    .to_vec(),
            ),
        ],
    );
    let copy = page_copy(&bytes);
    let missing = |result: Result<gsref::Rendered, Error>| match result {
        Err(Error::NotReady(missing)) => missing,
        Err(error) => panic!("{error}"),
        Ok(_) => panic!("draws"),
    };
    let source = missing(own36(&bytes));
    assert!(
        source.iter().any(|m| m
            .features
            .contains(&ifpdf_content::Feature::AnnotationSynth)),
        "{source:?}"
    );
    assert_eq!(source, missing(own36(&copy)));
}
