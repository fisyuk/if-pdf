//! A3 of brief S1-9, 'Inks': `kind`, `plates`, `painted`, `dropped`; in every case `plates` and
//! `dropped` equal `inks` of the interpreter, `painted` ⊆ `plates` ∪ `dropped`.
mod common;

use common::*;
use ifpdf_info::{InkKind, Pages};

const SPOT: &str = "/ColorSpace <</S /SPOT>>";

fn spot_res(extra: &str) -> String {
    format!("<<{} {extra}>>", SPOT.replace("/SPOT", &sep("Spot")))
}

fn page1() -> Option<Pages> {
    Some(vec![[1, 1]])
}

/// Ink `Spot` of kind `spot`: (plates, painted, dropped).
fn spot(bytes: &[u8]) -> Option<(Option<Pages>, Option<Pages>, Option<Pages>)> {
    check_plates(bytes);
    let data = data(bytes);
    ink(&data, InkKind::Spot, "Spot")
        .map(|ink| (ink.plates.clone(), ink.painted.clone(), ink.dropped.clone()))
}

#[test]
fn painted_separation() {
    let bytes = Doc::one(b"/S cs 1 scn 0 0 10 10 re f", &spot_res("")).bytes();
    assert_eq!(spot(&bytes), Some((page1(), page1(), None)));
}

#[test]
fn separation_only_in_resources() {
    let bytes = Doc::one(b"0 0 1 rg 0 0 10 10 re f", &spot_res("")).bytes();
    assert_eq!(spot(&bytes), None);
}

#[test]
fn set_but_painted_in_rgb() {
    let bytes = Doc::one(b"/S cs 1 scn 0 0 1 rg 0 0 10 10 re f", &spot_res("")).bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
}

#[test]
fn form_under_layer_off_for_print() {
    let bytes = Doc::one(b"/F Do", "<</XObject <</F 100 0 R>>>>")
        .obj(
            100,
            &form(b"/S cs 1 scn 0 0 10 10 re f", &spot_res(""), " /OC 101 0 R"),
        )
        .obj(101, b"<</Type /OCG /Name (L)>>")
        .catalog(" /OCProperties <</OCGs [101 0 R] /D <</OFF [101 0 R]>>>>")
        .bytes();
    assert_eq!(spot(&bytes), None);
}

#[test]
fn hidden_bdc_sets_but_does_not_paint() {
    let bytes = Doc::one(
        b"/OC /L BDC /S cs 1 scn 0 0 10 10 re f EMC",
        &spot_res("/Properties <</L 101 0 R>>"),
    )
    .obj(101, b"<</Type /OCG /Name (L)>>")
    .catalog(" /OCProperties <</OCGs [101 0 R] /D <</OFF [101 0 R]>>>>")
    .bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
}

#[test]
fn k5_two_separations_inherited_in_form() {
    let resources = format!(
        "<</ColorSpace <</A {} /B {}>> /XObject <</F 100 0 R>>>>",
        sep("SpotA"),
        sep("SpotB")
    );
    let bytes = Doc::one(b"/A cs 1 sc /F Do /B cs 1 sc /F Do", &resources)
        .obj(100, &form(b"0 0 10 10 re f", "<<>>", ""))
        .bytes();
    check_plates(&bytes);
    let data = data(&bytes);
    for name in ["SpotA", "SpotB"] {
        let found = ink(&data, InkKind::Spot, name).expect("ink");
        assert_eq!(found.painted, page1(), "{name}");
    }
}

#[test]
fn spot_only_under_soft_mask_group() {
    let resources = "<</ExtGState <</G <</SMask <</S /Luminosity /G 100 0 R>>>>>>>>";
    let bytes = Doc::one(b"/G gs 0 0 1 rg 0 0 10 10 re f", resources)
        .obj(
            100,
            &form(
                b"/S cs 1 scn 0 0 10 10 re f",
                &spot_res(""),
                " /Group <</S /Transparency /CS /DeviceGray>>",
            ),
        )
        .bytes();
    assert_eq!(spot(&bytes), None);
}

/// A soft mask group in the appearance of a print annotation: the mask outweighs the annotation —
/// context `smask`, the spot ink is not painted in the group (R3, R5); the appearance sets the spot
/// ink with `cs` and paints in DeviceCMYK.
#[test]
fn soft_mask_in_annotation_appearance() {
    let mask = "/ExtGState <</G <</SMask <</S /Luminosity /G 102 0 R>>>>>>";
    let bytes = Doc::new(vec![
        Page::new(b"", "<<>>").extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
    ])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP <</N 101 0 R>>>>",
    )
    .obj(
        101,
        &form(
            b"/S cs 1 scn /G gs 0 0 0 1 k 0 0 10 10 re f",
            &spot_res(mask),
            "",
        ),
    )
    .obj(
        102,
        &form(
            b"0 0 1 rg 0 0 5 5 re f /S cs 1 scn 0 0 5 5 re f",
            &spot_res(""),
            " /Group <</S /Transparency /CS /DeviceGray>>",
        ),
    )
    .bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
    assert_eq!(
        spaces(&data(&bytes)),
        ["DeviceCMYK 4 [annotation]", "DeviceRGB 3 [smask]"]
    );
}

fn annotated(flags: u32) -> Vec<u8> {
    Doc::new(vec![
        Page::new(b"0 0 1 rg 0 0 10 10 re f", "<<>>")
            .extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
    ])
    .obj(
        100,
        format!(
            "<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F {flags} /AP <</N 101 0 R>>>>"
        )
        .as_bytes(),
    )
    .obj(101, &form(b"/S cs 1 scn 0 0 10 10 re f", &spot_res(""), ""))
    .bytes()
}

#[test]
fn printed_annotation_paints_spot() {
    assert_eq!(spot(&annotated(4)), Some((page1(), page1(), None)));
}

#[test]
fn annotation_without_print_has_no_spot() {
    assert_eq!(spot(&annotated(0)), None);
}

fn devn_function(count: usize) -> Vec<u8> {
    let domain = "0 1 ".repeat(count);
    let pops = vec!["pop"; count].join(" ");
    stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{{pops} 0 0 0 0}}").as_bytes(),
    )
}

#[test]
fn devicen_cyan_spot_none() {
    let resources = "<</ColorSpace <</D [/DeviceN [/Cyan /Spot /None] /DeviceCMYK 102 0 R]>>>>";
    let bytes = Doc::one(b"/D cs 1 1 1 scn 0 0 10 10 re f", resources)
        .obj(102, &devn_function(3))
        .bytes();
    assert_eq!(spot(&bytes), Some((page1(), page1(), None)));
    let data = data(&bytes);
    let cyan = ink(&data, InkKind::Process, "Cyan").expect("Cyan");
    assert_eq!((cyan.plates.clone(), cyan.painted.clone()), (None, page1()));
    assert!(data.inks.iter().all(|ink| ink.name != "None"));
}

#[test]
fn separation_black_and_spot() {
    let resources = format!("<</ColorSpace <</K {} /S {}>>>>", sep("Black"), sep("Spot"));
    let bytes = Doc::one(
        b"/K cs 1 scn 0 0 10 10 re f /S cs 1 scn 0 0 10 10 re f",
        &resources,
    )
    .bytes();
    check_plates(&bytes);
    let data = data(&bytes);
    let kinds: Vec<(InkKind, &str)> = data
        .inks
        .iter()
        .map(|ink| (ink.kind, ink.name.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [(InkKind::Spot, "Spot"), (InkKind::Process, "Black")]
    );
}

#[test]
fn separation_all_comes_last() {
    let resources = format!("<</ColorSpace <</A {} /S {}>>>>", sep("All"), sep("Spot"));
    let bytes = Doc::one(
        b"/A cs 1 scn 0 0 10 10 re f /S cs 1 scn 0 0 10 10 re f",
        &resources,
    )
    .bytes();
    check_plates(&bytes);
    let data = data(&bytes);
    let last = data.inks.last().expect("inks");
    assert_eq!((last.kind, last.name.as_str()), (InkKind::All, "All"));
    assert_eq!(
        (last.plates.clone(), last.painted.clone()),
        (page1(), page1())
    );
}

/// Ts5a (a): `""`, `N`, `No`, `Non` — spot inks of their own name by the standard (§8.6.6.4); in gs
/// — the alternate (scene 9). `None` is not an ink.
#[test]
fn none_prefix_names_are_spots() {
    let resources = format!(
        "<</ColorSpace <</A {} /B {} /C {} /D {} /E [/Separation / /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>>>>",
        sep("N"),
        sep("No"),
        sep("Non"),
        sep("None")
    );
    let bytes = Doc::one(
        b"/A cs 1 scn 0 0 10 10 re f /B cs 1 scn 0 0 10 10 re f /C cs 1 scn 0 0 10 10 re f /D cs 1 scn 0 0 10 10 re f /E cs 1 scn 0 0 10 10 re f",
        &resources,
    )
    .bytes();
    check_plates(&bytes);
    let report = report(&bytes);
    for name in ["", "N", "No", "Non"] {
        let found = ink(&report.data, InkKind::Spot, name).expect("spot ink (a)");
        assert_eq!(
            (found.plates.clone(), found.painted.clone()),
            (page1(), page1()),
            "{name:?}"
        );
    }
    assert!(
        report.data.inks.iter().all(|ink| ink.name != "None"),
        "{:?}",
        report.data.inks
    );
    assert_eq!(report.data.inks.len(), 4, "{:?}", report.data.inks);
    assert!(!codes(&report).iter().any(|code| code == "pdf.gs_reading"));
}

#[test]
fn nchannel_process_names_as_plates() {
    let resources = "<</ColorSpace <</D [/DeviceN [/ProcR /ProcG /ProcB] /DeviceCMYK 102 0 R <</Subtype /NChannel /Process <</ColorSpace /DeviceRGB /Components [/ProcR /ProcG /ProcB]>>>>]>>>>";
    let bytes = Doc::one(b"/D cs 1 1 1 scn 0 0 10 10 re f", resources)
        .obj(102, &devn_function(3))
        .bytes();
    check_plates(&bytes);
    let report = report(&bytes);
    let (spots, ..) = interpreter_inks(&bytes, 1);
    for name in &spots {
        let found = ink(&report.data, InkKind::Spot, name).expect("plate");
        assert_eq!(found.painted, page1());
    }
    // S1-50 C5b: a non-CMYK `/Process` keeps its names as spots; the `/Process` note of
    // `pdf.gs_reading` is gone (brief Ts5b–Ts12, C5b).
    assert!(!codes(&report).iter().any(|code| code == "pdf.gs_reading"));
}

#[test]
fn spot_through_every_path() {
    let shading = "<</ShadingType 2 /ColorSpace 103 0 R /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>";
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "Indexed",
            Doc::one(
                b"/I cs 0 sc 0 0 10 10 re f",
                "<</ColorSpace <</I [/Indexed 103 0 R 0 <ff>]>>>>",
            )
            .obj(103, sep("Spot").as_bytes())
            .bytes(),
        ),
        (
            "неокрашенный паттерн",
            Doc::one(
                b"/P cs 1 /T scn 0 0 10 10 re f",
                "<</ColorSpace <</P [/Pattern 103 0 R]>> /Pattern <</T 104 0 R>>>>",
            )
            .obj(103, sep("Spot").as_bytes())
            .obj(
                104,
                &stream(
                    "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
                    b"0 0 5 5 re f",
                ),
            )
            .bytes(),
        ),
        (
            "шейдинг",
            Doc::one(b"/Sh sh", &format!("<</Shading <</Sh {shading}>>>>"))
                .obj(103, sep("Spot").as_bytes())
                .bytes(),
        ),
        (
            "изображение",
            Doc::one(b"q 10 0 0 10 0 0 cm /Im Do Q", "<</XObject <</Im 104 0 R>>>>")
                .obj(103, sep("Spot").as_bytes())
                .obj(
                    104,
                    &stream(
                        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace 103 0 R",
                        b"\x80",
                    ),
                )
                .bytes(),
        ),
        (
            "inline image",
            Doc::one(
                b"q 10 0 0 10 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /S ID \x80 EI Q",
                "<</ColorSpace <</S 103 0 R>>>>",
            )
            .obj(103, sep("Spot").as_bytes())
            .bytes(),
        ),
        (
            "Type 3 glyph d0",
            Doc::one(b"BT /T 10 Tf (a) Tj ET", "<</Font <</T 104 0 R>>>>")
                .obj(103, sep("Spot").as_bytes())
                .obj(104, b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 105 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources <</ColorSpace <</S 103 0 R>>>>>>")
                .obj(105, &stream("", b"10 0 d0 /S cs 1 scn 0 0 10 10 re f"))
                .bytes(),
        ),
        (
            "three nested forms",
            Doc::one(b"/F1 Do", "<</XObject <</F1 104 0 R>>>>")
                .obj(103, sep("Spot").as_bytes())
                .obj(104, &form(b"/F2 Do", "<</XObject <</F2 105 0 R>>>>", ""))
                .obj(105, &form(b"/F3 Do", "<</XObject <</F3 106 0 R>>>>", ""))
                .obj(
                    106,
                    &form(b"/S cs 1 scn 0 0 10 10 re f", "<</ColorSpace <</S 103 0 R>>>>", ""),
                )
                .bytes(),
        ),
    ];
    for (name, bytes) in cases {
        assert_eq!(spot(&bytes), Some((page1(), page1(), None)), "{name}");
    }
}

#[test]
fn type3_glyph_in_tr3_sets_but_does_not_paint() {
    let bytes = Doc::one(b"BT /T 10 Tf 3 Tr (a) Tj ET", "<</Font <</T 104 0 R>>>>")
        .obj(103, sep("Spot").as_bytes())
        .obj(104, b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 105 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources <</ColorSpace <</S 103 0 R>>>>>>")
        .obj(105, &stream("", b"10 0 d0 /S cs 1 scn 0 0 10 10 re f"))
        .bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
}

#[test]
fn state_dictionary_appearance_is_registered_and_painted() {
    // Beyond the capacity, registered with `pdf.gs_limit` since S1-172 D8, where S1-9 recorded the gs drop.
    let bytes = Doc::new(vec![
        Page::new(b"0 0 1 rg 0 0 10 10 re f", "<<>>")
            .extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
    ])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AS /On /AP <</N <</On 101 0 R /Off 102 0 R>>>>>>",
    )
    .obj(101, &form(b"/S cs 1 scn 0 0 10 10 re f", &spot_res(""), ""))
    .obj(102, &form(b"", "<<>>", ""))
    .bytes();
    assert_eq!(spot(&bytes), Some((page1(), page1(), None)));
}
