//! Edit of the colour of images (brief S1-68, P3): the check of the rules (`parts.invalid`, T20),
//! then the synthetics of Check 1.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, form, sep as sep_array, stream};
use ifpdf_inks::Limits;
use ifpdf_inks::parts::{
    Change, ColorTest, Definition, Family, Layers, NewColor, PartsPlan, Rule, Select, Side, Tint,
    apply, apply_untouched, check, plan,
};
use ifpdf_model::{EditOptions, SaveOptions};
use support::{open, plates};

fn rule(sides: &[Side], color: Option<NewColor>) -> Rule {
    let select = Select::new(sides.iter().copied().collect(), Layers::All);
    let mut change = Change::default();
    change.color = color;
    Rule { select, change }
}

fn code(rules: &[Rule]) -> Option<String> {
    check(rules).err().map(|error| error.code.into_owned())
}

fn sep(name: &str, definition: Definition, tint: Tint) -> NewColor {
    NewColor::Separation {
        name: name.to_string(),
        definition,
        tint,
    }
}

// --- Check of the rules ------------------------------------------------------------------

/// T20: with `Image` in `sides` — only sample-wise targets (`CmykFromGray`, tint `Same`); flat ones
/// (`Gray`, `Cmyk`, tint `Value`) — `parts.invalid`, next to a vector side too. For `Shading` — any
/// `color`.
#[test]
fn check_image_targets() {
    let new = Definition::New {
        alternate: [0.0, 0.0, 1.0, 0.0],
    };
    let flat = [
        NewColor::Gray(0.0),
        NewColor::Cmyk([0.0, 0.0, 0.0, 1.0]),
        sep("X", Definition::Existing, Tint::Value(1.0)),
        sep("X", new.clone(), Tint::Value(0.5)),
    ];
    let per_sample = [
        NewColor::CmykFromGray,
        sep("X", Definition::Existing, Tint::Same),
        sep("X", new, Tint::Same),
    ];
    for color in &flat {
        for sides in [&[Side::Image][..], &[Side::PathFill, Side::Image]] {
            assert_eq!(
                code(&[rule(sides, Some(color.clone()))]).as_deref(),
                Some("parts.invalid"),
                "{color:?} at {sides:?}"
            );
        }
        // Without `Image` — a vector target, as in P2.
        assert_eq!(code(&[rule(&[Side::PathFill], Some(color.clone()))]), None);
    }
    for color in &per_sample {
        for sides in [&[Side::Image][..], &[Side::PathFill, Side::Image]] {
            assert_eq!(
                code(&[rule(sides, Some(color.clone()))]),
                None,
                "{color:?} at {sides:?}"
            );
        }
    }
    for color in flat.iter().chain(&per_sample) {
        for sides in [&[Side::Shading][..], &[Side::Image, Side::Shading]] {
            assert_eq!(
                code(&[rule(sides, Some(color.clone()))]).as_deref(),
                Some("parts.invalid"),
                "{color:?} at {sides:?}"
            );
        }
    }
    // Overprint of images and shadings — without colour — is edited.
    let mut overprint = rule(&[Side::Image, Side::Shading], None);
    overprint.change.overprint = Some(true);
    assert_eq!(code(&[overprint]), None);
}

// --- Synthetics ------------------------------------------------------------------------

fn page_with(content: &str, resources: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(content.as_bytes(), resources).extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]);
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn planned(bytes: &[u8], rules: &[Rule]) -> Result<PartsPlan, String> {
    plan(&open(bytes), rules, &Limits::default()).map_err(|e| e.code.into_owned())
}

/// Plan, edit and write; without edits — the input.
fn edited(bytes: &[u8], rules: &[Rule]) -> (Vec<u8>, PartsPlan) {
    let mut doc = open(bytes);
    let plan = plan(&doc, rules, &Limits::default()).expect("plan");
    let applied = apply(&mut doc, &plan, &EditOptions::default()).expect("edit");
    if plan.is_empty() {
        assert!(applied.objects.is_empty(), "an empty plan writes nothing");
        return (bytes.to_vec(), plan);
    }
    let saved = doc.save(&SaveOptions::default()).expect("entry");
    (saved.bytes.to_vec(), plan)
}

fn image_rule(colors: Vec<ColorTest>, color: NewColor) -> Rule {
    let mut rule = rule(&[Side::Image], Some(color));
    rule.select.colors = colors;
    rule
}

fn counts(plan: &PartsPlan) -> (u64, u64, u64) {
    let c = plan.report().rules[0].sides[&Side::Image];
    (c.selected, c.edited, c.already)
}

/// A 4 × 1 image (object 10) with the keys `keys` and the data `data`, painted by `Do`.
fn image_doc(keys: &str, data: &[u8], extra: &[(u32, Vec<u8>)], res: &str) -> Vec<u8> {
    let mut objects = vec![(
        10,
        stream(
            &format!("/Type /XObject /Subtype /Image /Width 4 /Height 1 {keys}"),
            data,
        ),
    )];
    objects.extend_from_slice(extra);
    page_with(
        "q 100 0 0 100 0 0 cm /Im Do Q",
        &format!("<</XObject <</Im 10 0 R>>{res}>>"),
        &objects,
    )
}

/// The dictionary and the raw stream data of image object 10.
fn image_obj(bytes: &[u8]) -> (ifpdf_model::Dict, Vec<u8>) {
    let doc = open(bytes);
    let value = doc
        .value(ifpdf_model::ObjId::new(10, 0))
        .expect("object")
        .expect("present");
    let stream = value.stream().expect("stream");
    (stream.dict.clone(), stream.data.as_ref().to_vec())
}

/// `/Length` of the image object, resolved through the document (in the input it can be indirect).
fn length(bytes: &[u8]) -> i64 {
    let (dict, _) = image_obj(bytes);
    let value = match dict.get(b"Length") {
        Some(ifpdf_model::Object::Ref(id)) => support::object(bytes, id.num),
        other => other.cloned().expect("/Length"),
    };
    match value {
        ifpdf_model::Object::Int(n) => n,
        other => panic!("/Length: {other:?}"),
    }
}

/// The data, `/Filter`, `/DecodeParms`, `/Length`, `/BitsPerComponent`, masks — as in the input.
fn same_data(input: &[u8], out: &[u8]) {
    let ((a, da), (b, db)) = (image_obj(input), image_obj(out));
    assert_eq!(da, db, "data");
    let len = i64::try_from(da.len()).expect("length");
    assert_eq!((length(input), length(out)), (len, len), "/Length");
    for key in [
        &b"Filter"[..],
        b"DecodeParms",
        b"BitsPerComponent",
        b"Width",
        b"Height",
        b"Mask",
        b"SMask",
        b"Interpolate",
    ] {
        assert_eq!(a.get(key), b.get(key), "{}", String::from_utf8_lossy(key));
    }
}

/// `CmykFromGray` at a DeviceGray 8 bit: the output equals the twin (`/ColorSpace` and without
/// `/Decode` written by hand), the data is the same, the plates of our own renderer of the input
/// and of the output are equal; a repeat — `parts.no_match`.
#[test]
fn cmyk_from_gray_gray8() {
    let data = [0u8, 0x40, 0xc0, 0xff];
    for decode in ["", " /Decode [1 0]", " /Decode [0.0 1.0]"] {
        let input = image_doc(
            &format!("/ColorSpace /DeviceGray /BitsPerComponent 8{decode}"),
            &data,
            &[],
            "",
        );
        let rules = [image_rule(
            vec![ColorTest::Family(Family::DeviceGray)],
            NewColor::CmykFromGray,
        )];
        let (out, plan) = edited(&input, &rules);
        assert_eq!(counts(&plan), (1, 1, 0), "{decode}");
        assert_eq!(
            (plan.report().images, plan.report().new_spaces),
            (1, 1),
            "{decode}"
        );
        let inverted = decode.contains("[1 0]");
        let mut table = Vec::new();
        for s in 0..=255u8 {
            table.extend_from_slice(&[0, 0, 0, if inverted { s } else { 255 - s }]);
        }
        let twin = image_doc(
            "/ColorSpace 11 0 R /BitsPerComponent 8",
            &data,
            &[(11, {
                let mut a = b"[/Indexed /DeviceCMYK 255 <".to_vec();
                for b in &table {
                    a.extend_from_slice(format!("{b:02x}").as_bytes());
                }
                a.extend_from_slice(b">]");
                a
            })],
            "",
        );
        assert_eq!(plates(&out), plates(&twin), "{decode}");
        assert_eq!(plates(&out), plates(&input), "{decode}");
        assert!(image_obj(&out).0.get(b"Decode").is_none(), "{decode}");
        same_data(&input, &out);
        let again = planned(&out, &rules).expect("repeat");
        assert!(again.is_empty());
        assert_eq!(again.warnings()[0].code, "parts.no_match");
    }
}

/// Tint `Same`: Separation X → Y (`New`), a repeat with `Colorant` Y — zero edits, 'already'.
#[test]
fn same_separation() {
    let input = image_doc(
        &format!("/ColorSpace {} /BitsPerComponent 8", sep_array("X")),
        &[0, 0x40, 0xc0, 0xff],
        &[],
        "",
    );
    let to_y = sep_new("Y");
    let rules = [image_rule(
        vec![ColorTest::Colorant {
            name: "X".to_string(),
            range: None,
            alone: false,
        }],
        to_y.clone(),
    )];
    let (out, plan) = edited(&input, &rules);
    assert_eq!(counts(&plan), (1, 1, 0));
    assert_eq!((plan.report().images, plan.report().new_spaces), (1, 1));
    let again = [image_rule(
        vec![ColorTest::Colorant {
            name: "Y".to_string(),
            range: None,
            alone: false,
        }],
        to_y,
    )];
    let repeat = planned(&out, &again).expect("repeat");
    assert!(repeat.is_empty());
    assert_eq!(counts(&repeat), (1, 0, 1));
}

fn sep_new(name: &str) -> NewColor {
    sep(
        name,
        Definition::New {
            alternate: [0.0, 0.0, 1.0, 0.0],
        },
        Tint::Same,
    )
}

/// An object of two `Do`: one is hidden at `Layers::Visible` — `parts.context`; both selected — one
/// edit of the dictionary.
#[test]
fn one_space_per_object() {
    let keys = "/ColorSpace /DeviceGray /BitsPerComponent 8";
    let image = stream(
        &format!("/Type /XObject /Subtype /Image /Width 4 /Height 1 {keys}"),
        &[0, 1, 2, 3],
    );
    let ocg = b"<</Type /OCG /Name (L)>>".to_vec();
    let doc = |content: &str| {
        Doc::new(vec![
            Page::new(
                content.as_bytes(),
                "<</XObject <</Im 10 0 R>> /Properties <</L 40 0 R>>>>",
            )
            .extra(" /MediaBox [0 0 100 100]"),
        ])
        .obj(10, &image)
        .obj(40, &ocg)
        .catalog(" /OCProperties <</OCGs [40 0 R] /D <</OFF [40 0 R]>>>>")
        .bytes()
    };
    let mut visible = image_rule(Vec::new(), NewColor::CmykFromGray);
    visible.select.layers = Layers::Visible;
    let both = doc("/Im Do /OC /L BDC /Im Do EMC");
    assert_eq!(
        planned(&both, std::slice::from_ref(&visible))
            .err()
            .as_deref(),
        Some("parts.context")
    );
    let all = image_rule(Vec::new(), NewColor::CmykFromGray);
    let (_, plan) = edited(&both, &[all]);
    assert_eq!(counts(&plan), (2, 2, 0));
    assert_eq!(plan.report().images, 1);
}

// --- Synthetics of Check 1: the remaining cases --------------------------------------------

fn colorant(name: &str) -> ColorTest {
    ColorTest::Colorant {
        name: name.to_string(),
        range: None,
        alone: false,
    }
}

const NEW_Y: &str = "[/Separation /Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                     /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1>>]";
const DEVN_X: &str = "[/DeviceN [/X] /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                      /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]";
/// DeviceN [X Z] with a type 4 function (object 14, `devn_fn`).
const DEVN_XZ: &str = "[/DeviceN [/X /Z] /DeviceCMYK 14 0 R]";

fn devn_fn() -> (u32, Vec<u8>) {
    (
        14,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{pop pop 0 0 0 1}",
        ),
    )
}

/// A page with a 4 × 1 image (object 10) and the content `content`.
fn image_page(
    content: &str,
    keys: &str,
    data: &[u8],
    extra: &[(u32, Vec<u8>)],
    res: &str,
) -> Vec<u8> {
    let mut objects = vec![(
        10,
        stream(
            &format!("/Type /XObject /Subtype /Image /Width 4 /Height 1 {keys}"),
            data,
        ),
    )];
    objects.extend_from_slice(extra);
    page_with(
        content,
        &format!("<</XObject <</Im 10 0 R>>{res}>>"),
        &objects,
    )
}

/// The table `CmykFromGray` of a DeviceGray of `bits` bits: the record s — (0, 0, 0, 255·(hival −
/// s)/hival), at `/Decode [1 0]` — 255·s/hival (T21), as a hexadecimal string.
fn gray_table(bits: u32, inverted: bool) -> String {
    let hival = (1u32 << bits) - 1;
    (0..=hival)
        .map(|s| {
            let k = if inverted {
                255 * s / hival
            } else {
                255 * (hival - s) / hival
            };
            format!("000000{k:02x}")
        })
        .collect()
}

fn indexed_cmyk(hival: u32, table: &str) -> Vec<u8> {
    format!("[/Indexed /DeviceCMYK {hival} <{table}>]").into_bytes()
}

/// Output against the twin: the plates of our own renderer are equal, the data and the other keys —
/// as in the input.
fn against_twin(label: &str, input: &[u8], rules: &[Rule], twin: &[u8]) -> (Vec<u8>, PartsPlan) {
    let (out, plan) = edited(input, rules);
    assert!(!plan.is_empty(), "{label}: there is an edit");
    assert_eq!(plates(&out), plates(twin), "{label}: the output = the twin");
    same_data(input, &out);
    (out, plan)
}

fn plate<'a>(plates: &'a [Vec<(String, Vec<u8>)>], ink: &str) -> &'a [u8] {
    &plates[0]
        .iter()
        .find(|(name, _)| name == ink)
        .expect("plate")
        .1
}

/// `CmykFromGray`: 1, 2, 4 bit without a filter, 8 bit DCT, `/Mask [a b]` with `/Decode [1 0]`,
/// `/Interpolate true` — output = the twin and the input by the plates of our own renderer,
/// `/Decode` is removed; a repeat — `parts.no_match`.
#[test]
fn cmyk_from_gray_cases() {
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 4,
            height: 1,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &[0, 0x50, 0xa0, 0xff],
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 90,
            subsampling: ifpdf_jpeg::Subsampling::S444,
            ycc: None,
            dpi: None,
        },
    )
    .expect("JPEG");
    let cases: Vec<(&str, u32, String, Vec<u8>, bool)> = vec![
        ("bits1", 1, String::new(), vec![0b1001_0000], false),
        ("bits2", 2, String::new(), vec![0b0001_1011], false),
        ("bits4", 4, String::new(), vec![0x0f, 0x8a], false),
        ("dct8", 8, " /Filter /DCTDecode".into(), jpeg, false),
        (
            "mask_decode",
            8,
            " /Decode [1 0] /Mask [0 63]".into(),
            vec![0, 0x40, 0xc0, 0xff],
            true,
        ),
        (
            "interpolate",
            8,
            " /Interpolate true".into(),
            vec![0, 0x40, 0xc0, 0xff],
            false,
        ),
    ];
    let rules = [image_rule(
        vec![ColorTest::Family(Family::DeviceGray)],
        NewColor::CmykFromGray,
    )];
    for (label, bits, keys, data, inverted) in cases {
        let input = image_doc(
            &format!("/ColorSpace /DeviceGray /BitsPerComponent {bits}{keys}"),
            &data,
            &[],
            "",
        );
        let twin_keys = keys.replace(" /Decode [1 0]", "");
        let hival = (1u32 << bits) - 1;
        let twin = image_doc(
            &format!("/ColorSpace 11 0 R /BitsPerComponent {bits}{twin_keys}"),
            &data,
            &[(11, indexed_cmyk(hival, &gray_table(bits, inverted)))],
            "",
        );
        let (out, plan) = against_twin(label, &input, &rules, &twin);
        assert_eq!(counts(&plan), (1, 1, 0), "{label}");
        // `/Interpolate true`: DeviceGray and Indexed are interpolated differently (§8.9.5.3 — a
        // hint; in gs — class I5), equality to the input — only without interpolation.
        if label != "interpolate" {
            assert_eq!(
                plates(&out),
                plates(&input),
                "{label}: the plates do not change"
            );
        }
        assert!(image_obj(&out).0.get(b"Decode").is_none(), "{label}");
        let again = planned(&out, &rules).expect("repeat");
        assert_eq!(again.warnings()[0].code, "parts.no_match", "{label}");
    }
}

/// Indexed over DeviceGray: the table as a string, as a stream and as a stream longer than hival +
/// 1 — the record i — (0, 0, 0, 255 − bᵢ), `/Decode` stays; a repeat with `Family(Indexed)` —
/// `parts.color`.
#[test]
fn cmyk_from_gray_indexed() {
    let twin_table = "000000ff000000aa0000005500000000";
    type Objects = Vec<(u32, Vec<u8>)>;
    let cases: Vec<(&str, &str, Objects)> = vec![
        ("string", "<0055aaff>", Vec::new()),
        (
            "stream",
            "12 0 R",
            vec![(12, stream("", &[0x00, 0x55, 0xaa, 0xff]))],
        ),
        (
            "stream_longer",
            "12 0 R",
            vec![(12, stream("", &[0x00, 0x55, 0xaa, 0xff, 0x11, 0x22]))],
        ),
    ];
    let rules = [image_rule(
        vec![ColorTest::Family(Family::Indexed)],
        NewColor::CmykFromGray,
    )];
    for (label, table, extra) in cases {
        let input = image_doc(
            &format!("/ColorSpace [/Indexed /DeviceGray 3 {table}] /BitsPerComponent 8"),
            &[0, 1, 2, 3],
            &extra,
            "",
        );
        let twin = image_doc(
            "/ColorSpace 11 0 R /BitsPerComponent 8",
            &[0, 1, 2, 3],
            &[(11, indexed_cmyk(3, twin_table))],
            "",
        );
        let (out, plan) = against_twin(label, &input, &rules, &twin);
        assert_eq!((counts(&plan), plan.report().new_spaces), ((1, 1, 0), 1));
        assert_eq!(plates(&out), plates(&input), "{label}");
        assert_eq!(
            planned(&out, &rules).err().as_deref(),
            Some("parts.color"),
            "{label}: repeat"
        );
    }
}

/// Under `/OP true /op true /OPM 1` over Cyan — the plates of the input = of the output (`OPM` does
/// not concern images, §6b); the own `/SMask` with `op` over a spot ink — the spot ink is intact
/// (our own renderer).
#[test]
fn cmyk_from_gray_overprint() {
    let keys = "/ColorSpace /DeviceGray /BitsPerComponent 8";
    let data = [0u8, 0x40, 0xc0, 0xff];
    let rules = [image_rule(Vec::new(), NewColor::CmykFromGray)];
    let input = image_page(
        "1 0 0 0 k 0 0 100 100 re f /G gs q 100 0 0 100 0 0 cm /Im Do Q",
        keys,
        &data,
        &[],
        " /ExtGState <</G <</OP true /op true /OPM 1>>>>",
    );
    let (out, plan) = edited(&input, &rules);
    assert_eq!(plan.report().images, 1);
    assert_eq!(plates(&out), plates(&input), "overprint over Cyan");
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0xff, 0x80, 0x40, 0x00],
    );
    let input = image_page(
        "/X cs 1 scn 0 0 100 100 re f /G gs q 100 0 0 100 0 0 cm /Im Do Q",
        &format!("{keys} /SMask 12 0 R"),
        &data,
        &[(12, smask)],
        &format!(
            " /ExtGState <</G <</OP true /op true>>>> /ColorSpace <</X {}>>",
            sep_array("X")
        ),
    );
    let (out, plan) = edited(&input, &rules);
    assert_eq!(plan.report().images, 1);
    assert_eq!(
        plate(&plates(&out), "X"),
        plate(&plates(&input), "X"),
        "the spot ink is intact"
    );
}

/// Tint `Same`: Separation X → `Existing` (an indirect and a direct array) and `New`; DeviceN [X] →
/// Separation; Indexed over X (the table as a string and as a stream) → over Y; `/Decode [1 0]` and
/// `/Matte` — unchanged. Output = the twin; a repeat with `Colorant` Y — 'already', with
/// `Family(Indexed)` at Indexed — too.
#[test]
fn same_cases() {
    let x = sep_array("X");
    let y = sep_array("Y");
    let draw_y = "/Y cs 1 scn 0 0 10 10 re f ";
    let image = "q 100 0 0 100 0 0 cm /Im Do Q";
    let matte = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Matte [0.5]",
        &[0xff, 0x80, 0x40, 0x00],
    );
    let existing = Definition::Existing;
    type Case<'a> = (
        &'a str,
        String,
        String,
        Vec<(u32, Vec<u8>)>,
        String,
        String,
        NewColor,
    );
    let cases: Vec<Case> = vec![
        (
            "existing_indirect",
            format!("{draw_y}{image}"),
            format!("/ColorSpace {x}"),
            vec![(13, y.clone().into_bytes())],
            " /ColorSpace <</Y 13 0 R>>".into(),
            format!("/ColorSpace {y}"),
            sep("Y", existing.clone(), Tint::Same),
        ),
        (
            "existing_direct",
            format!("{draw_y}{image}"),
            format!("/ColorSpace {x}"),
            Vec::new(),
            format!(" /ColorSpace <</Y {y}>>"),
            format!("/ColorSpace {y}"),
            sep("Y", existing.clone(), Tint::Same),
        ),
        (
            "new",
            image.into(),
            format!("/ColorSpace {x}"),
            Vec::new(),
            String::new(),
            format!("/ColorSpace {NEW_Y}"),
            sep_new("Y"),
        ),
        (
            "devicen_one",
            image.into(),
            format!("/ColorSpace {DEVN_X}"),
            Vec::new(),
            String::new(),
            format!("/ColorSpace {NEW_Y}"),
            sep_new("Y"),
        ),
        (
            "indexed_string",
            image.into(),
            format!("/ColorSpace [/Indexed {x} 3 <0055aaff>]"),
            Vec::new(),
            String::new(),
            format!("/ColorSpace [/Indexed {NEW_Y} 3 <0055aaff>]"),
            sep_new("Y"),
        ),
        (
            "indexed_stream",
            image.into(),
            format!("/ColorSpace [/Indexed {x} 3 12 0 R]"),
            vec![(12, stream("", &[0x00, 0x55, 0xaa, 0xff]))],
            String::new(),
            format!("/ColorSpace [/Indexed {NEW_Y} 3 12 0 R]"),
            sep_new("Y"),
        ),
        (
            "decode_matte",
            image.into(),
            format!("/ColorSpace {x} /Decode [1 0] /SMask 12 0 R"),
            vec![(12, matte)],
            String::new(),
            format!("/ColorSpace {NEW_Y} /Decode [1 0] /SMask 12 0 R"),
            sep_new("Y"),
        ),
    ];
    for (label, content, keys, extra, res, twin_keys, color) in cases {
        let indexed = keys.contains("Indexed");
        let data = if indexed {
            [0, 1, 2, 3]
        } else {
            [0, 0x40, 0xc0, 0xff]
        };
        let input = image_page(
            &content,
            &format!("{keys} /BitsPerComponent 8"),
            &data,
            &extra,
            &res,
        );
        let twin = image_page(
            &content,
            &format!("{twin_keys} /BitsPerComponent 8"),
            &data,
            &extra,
            &res,
        );
        // Indexed is selected by the Indexed itself: `Colorant` does not see the ink of the base
        // (T24).
        let select = if indexed {
            ColorTest::Family(Family::Indexed)
        } else {
            colorant("X")
        };
        let rules = [image_rule(vec![select], color.clone())];
        let (out, plan) = against_twin(label, &input, &rules, &twin);
        assert_eq!(
            (counts(&plan), plan.report().images),
            ((1, 1, 0), 1),
            "{label}"
        );
        assert_eq!(
            image_obj(&out).0.get(b"Decode"),
            image_obj(&input).0.get(b"Decode"),
            "{label}"
        );
        if label == "decode_matte" {
            assert_eq!(
                support::raws(&out)[&12],
                support::raws(&input)[&12],
                "{label}: /SMask"
            );
        }
        let again = if indexed {
            image_rule(vec![ColorTest::Family(Family::Indexed)], color)
        } else {
            image_rule(vec![colorant("Y")], color)
        };
        let (_, repeat) = edited(&out, &[again]);
        assert!(repeat.is_empty(), "{label}: repeat");
        assert_eq!(counts(&repeat), (1, 0, 1), "{label}: 'already'");
    }
}

/// One ink at a vector and an image of the plan — one Separation object; two images with one grey
/// table (and two 8 bit greys) — one Indexed array.
#[test]
fn shared_new_spaces() {
    let x = sep_array("X");
    let input = image_page(
        "/X cs 1 scn 0 0 10 10 re f q 100 0 0 100 0 0 cm /Im Do Q",
        &format!("/ColorSpace {x} /BitsPerComponent 8"),
        &[0, 1, 2, 3],
        &[],
        &format!(" /ColorSpace <</X {x}>>"),
    );
    let mut both = image_rule(vec![colorant("X")], sep_new("Y"));
    both.select.sides = [Side::PathFill, Side::Image].into_iter().collect();
    let (_, plan) = edited(&input, &[both]);
    assert_eq!((plan.report().new_spaces, plan.report().images), (1, 1));
    for space in ["[/Indexed /DeviceGray 3 <0055aaff>]", "/DeviceGray"] {
        let image = |data: &[u8]| {
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace {space} \
                     /BitsPerComponent 8"
                ),
                data,
            )
        };
        let input = page_with(
            "/Im Do /Im2 Do",
            "<</XObject <</Im 10 0 R /Im2 11 0 R>>>>",
            &[(10, image(&[0, 1, 2, 3])), (11, image(&[3, 2, 1, 0]))],
        );
        let (_, plan) = edited(&input, &[image_rule(Vec::new(), NewColor::CmykFromGray)]);
        assert_eq!(
            (plan.report().new_spaces, plan.report().images),
            (1, 2),
            "{space}"
        );
    }
}

fn gray_image(data: &[u8]) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        data,
    )
}

/// An object of two `Do` (two pages; a page and a form) — one edit of the dictionary; the same
/// image both in a soft mask group and in a tiling pattern cell — `parts.context`; in a `d0` glyph
/// at `Tr` 3 — does not interfere; an image that is the `/SMask` of another painted one —
/// `parts.context`.
#[test]
fn object_drawings() {
    let image = gray_image(&[0, 1, 2, 3]);
    let all = [image_rule(Vec::new(), NewColor::CmykFromGray)];
    let res = "<</XObject <</Im 10 0 R>>>>";
    let page = |content: &[u8]| Page::new(content, res).extra(" /MediaBox [0 0 100 100]");
    let two = Doc::new(vec![page(b"/Im Do"), page(b"/Im Do")])
        .obj(10, &image)
        .bytes();
    let (_, plan) = edited(&two, &all);
    assert_eq!(
        (counts(&plan), plan.report().images),
        ((2, 2, 0), 1),
        "two pages"
    );
    let page_form = page_with(
        "/Im Do /F Do",
        "<</XObject <</Im 10 0 R /F 20 0 R>>>>",
        &[(10, image.clone()), (20, common::form(b"/Im Do", res, ""))],
    );
    let (_, plan) = edited(&page_form, &all);
    assert_eq!(
        (counts(&plan), plan.report().images),
        ((2, 2, 0), 1),
        "page and form"
    );
    let group = common::form(
        b"/Im Do",
        res,
        " /Group <</S /Transparency /CS /DeviceGray>>",
    );
    let masked = page_with(
        "/Im Do /M gs 0 0 10 10 re f",
        "<</XObject <</Im 10 0 R>> /ExtGState <</M <</SMask <</S /Luminosity /G 20 0 R>>>>>>>>",
        &[(10, image.clone()), (20, group)],
    );
    assert_eq!(
        planned(&masked, &all).err().as_deref(),
        Some("parts.context"),
        "soft mask"
    );
    let cell = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 \
         /YStep 100 /Resources <</XObject <</Im 10 0 R>>>>",
        b"/Im Do",
    );
    let tiled = page_with(
        "/Im Do /Pattern cs /P scn 0 0 10 10 re f",
        "<</XObject <</Im 10 0 R>> /Pattern <</P 20 0 R>>>>",
        &[(10, image.clone()), (20, cell)],
    );
    assert_eq!(
        planned(&tiled, &all).err().as_deref(),
        Some("parts.context"),
        "pattern cell"
    );
    let font = format!(
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a 21 0 R>> \
         /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 \
         /Widths [1000] /Resources {res}>>"
    );
    let glyphs = page_with(
        "/Im Do BT 3 Tr /T3 50 Tf 10 10 Td (a) Tj ET",
        "<</XObject <</Im 10 0 R>> /Font <</T3 20 0 R>>>>",
        &[
            (10, image.clone()),
            (20, font.into_bytes()),
            (21, stream("", b"1000 0 d0 q 1000 0 0 1000 0 0 cm /Im Do Q")),
        ],
    );
    let (_, plan) = edited(&glyphs, &all);
    assert_eq!(
        (counts(&plan), plan.report().images),
        ((1, 1, 0), 1),
        "glyph at Tr 3"
    );
    let rgb = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /SMask 10 0 R",
        &[0; 12],
    );
    let smask = page_with(
        "/Im Do /Rgb Do",
        "<</XObject <</Im 10 0 R /Rgb 11 0 R>>>>",
        &[(10, image), (11, rgb)],
    );
    let gray = [image_rule(
        vec![ColorTest::Family(Family::DeviceGray)],
        NewColor::CmykFromGray,
    )];
    assert_eq!(
        planned(&smask, &gray).err().as_deref(),
        Some("parts.context"),
        "/SMask of another"
    );
}

/// Colour and overprint in one `Change` at a `Do`: the wrapper of the place and the edit of the
/// dictionary — in one transaction.
#[test]
fn color_and_overprint_at_do() {
    let input = image_doc(
        "/ColorSpace /DeviceGray /BitsPerComponent 8",
        &[0, 1, 2, 3],
        &[],
        "",
    );
    let mut rule = image_rule(Vec::new(), NewColor::CmykFromGray);
    rule.change.overprint = Some(true);
    let mut doc = open(&input);
    let plan = plan(&doc, &[rule], &Limits::default()).expect("plan");
    let report = plan.report();
    assert_eq!(
        (
            report.images,
            report.new_states,
            report.new_spaces,
            report.streams
        ),
        (1, 1, 1, 1)
    );
    let applied = apply(&mut doc, &plan, &EditOptions::default()).expect("edit");
    assert!(applied.objects.contains(&ifpdf_model::ObjId::new(10, 0)));
    let out = doc
        .save(&SaveOptions::default())
        .expect("entry")
        .bytes
        .to_vec();
    assert!(matches!(
        image_obj(&out).0.get(b"ColorSpace"),
        Some(ifpdf_model::Object::Ref(_))
    ));
    let raws = support::raws(&out);
    assert!(
        raws.values()
            .any(|raw| raw.windows(9).any(|w| w == b"/pdfe1 gs"))
    );
}

/// Refusals of Check 1: `parts.color` and `parts.unsupported` by the brief (§6b: kind, target,
/// write).
#[test]
fn refusals() {
    let cal = "[/CalGray <</WhitePoint [0.9505 1 1.089]>>]";
    let x = sep_array("X");
    let y = sep_array("Y");
    let from_gray = || image_rule(Vec::new(), NewColor::CmykFromGray);
    let same_y = || image_rule(Vec::new(), sep_new("Y"));
    let img = |keys: &str, extra: &[(u32, Vec<u8>)], res: &str| {
        image_doc(&format!("/BitsPerComponent 8 {keys}"), &[0; 12], extra, res)
    };
    let icc = (12, stream("/N 1 /Alternate /DeviceGray", b"xx"));
    let matte = (
        12,
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Matte [0.5]",
            &[0; 4],
        ),
    );
    let in_form = |form_res: &str, page_res: &str, content: &str| {
        page_with(
            content,
            &format!("<</XObject <</Im 10 0 R /F 20 0 R>>{page_res}>>"),
            &[
                (10, gray_image(&[0; 4])),
                (20, common::form(b"/Im Do", form_res, "")),
            ],
        )
    };
    let default_cmyk = " /ColorSpace <</DefaultCMYK /DeviceCMYK>>";
    let bad_gray = " /ColorSpace <</DefaultGray /DeviceRGB>>";
    let good_gray = format!(" /ColorSpace <</DefaultGray {cal}>>");
    let cases: Vec<(&str, Vec<u8>, Rule, &str)> = vec![
        // Target — `parts.color`.
        (
            "calgray",
            img(&format!("/ColorSpace {cal}"), &[], ""),
            from_gray(),
            "parts.color",
        ),
        (
            "icc1",
            img("/ColorSpace [/ICCBased 12 0 R]", &[icc], ""),
            from_gray(),
            "parts.color",
        ),
        (
            "rgb",
            img("/ColorSpace /DeviceRGB", &[], ""),
            from_gray(),
            "parts.color",
        ),
        (
            "indexed_rgb",
            img(
                "/ColorSpace [/Indexed /DeviceRGB 1 <000000ffffff>]",
                &[],
                "",
            ),
            from_gray(),
            "parts.color",
        ),
        (
            "devn_xz",
            img(&format!("/ColorSpace {DEVN_XZ}"), &[devn_fn()], ""),
            from_gray(),
            "parts.color",
        ),
        (
            "indexed_devn_xz",
            img(
                &format!("/ColorSpace [/Indexed {DEVN_XZ} 1 <0000ffff>]"),
                &[devn_fn()],
                "",
            ),
            from_gray(),
            "parts.color",
        ),
        (
            "same_gray",
            img("/ColorSpace /DeviceGray", &[], ""),
            same_y(),
            "parts.color",
        ),
        (
            "same_indexed_gray",
            img("/ColorSpace [/Indexed /DeviceGray 3 <0055aaff>]", &[], ""),
            same_y(),
            "parts.color",
        ),
        (
            "default_cmyk_page",
            img("/ColorSpace /DeviceGray", &[], default_cmyk),
            from_gray(),
            "parts.color",
        ),
        (
            "bad_gray_page",
            img("/ColorSpace /DeviceGray", &[], bad_gray),
            from_gray(),
            "parts.color",
        ),
        (
            "good_gray_page",
            img("/ColorSpace /DeviceGray", &[], &good_gray),
            from_gray(),
            "parts.color",
        ),
        (
            "default_cmyk_form",
            in_form(
                &format!("<</XObject <</Im 10 0 R>>{default_cmyk}>>"),
                "",
                "/F Do",
            ),
            from_gray(),
            "parts.color",
        ),
        (
            "bad_gray_form_no_resources",
            in_form("", bad_gray, "/F Do"),
            from_gray(),
            "parts.color",
        ),
        (
            "default_cmyk_one_of_two",
            in_form(
                &format!("<</XObject <</Im 10 0 R>>{default_cmyk}>>"),
                "",
                "/Im Do /F Do",
            ),
            from_gray(),
            "parts.color",
        ),
        (
            "existing_absent",
            img(&format!("/ColorSpace {x}"), &[], ""),
            image_rule(Vec::new(), sep("Y", Definition::Existing, Tint::Same)),
            "parts.color",
        ),
        (
            "new_other",
            image_page(
                "/Y cs 1 scn 0 0 10 10 re f /Im Do",
                &format!("/ColorSpace {x} /BitsPerComponent 8"),
                &[0; 4],
                &[],
                &format!(" /ColorSpace <</Y {y}>>"),
            ),
            same_y(),
            "parts.color",
        ),
        // Kind and write — `parts.unsupported`.
        (
            "inline",
            page_with(
                "q 100 0 0 100 0 0 cm BI /W 4 /H 1 /CS /G /BPC 8 ID ABCD EI Q",
                "<<>>",
                &[],
            ),
            from_gray(),
            "parts.unsupported",
        ),
        (
            "jpx_no_space",
            image_doc("/Filter /JPXDecode", &[0; 12], &[], ""),
            from_gray(),
            "parts.unsupported",
        ),
        (
            "alternates",
            img(
                "/ColorSpace /DeviceGray /Alternates [<</Image 11 0 R /DefaultForPrinting true>>]",
                &[(11, gray_image(&[3, 2, 1, 0]))],
                "",
            ),
            from_gray(),
            "parts.unsupported",
        ),
        (
            "same_devn_xz",
            img(&format!("/ColorSpace {DEVN_XZ}"), &[devn_fn()], ""),
            same_y(),
            "parts.unsupported",
        ),
        (
            "same_indexed_devn_xz",
            img(
                &format!("/ColorSpace [/Indexed {DEVN_XZ} 1 <0000ffff>]"),
                &[devn_fn()],
                "",
            ),
            same_y(),
            "parts.unsupported",
        ),
        (
            "bits16",
            image_doc(
                "/ColorSpace /DeviceGray /BitsPerComponent 16",
                &[0; 8],
                &[],
                "",
            ),
            from_gray(),
            "parts.unsupported",
        ),
        (
            "jpx",
            img("/ColorSpace /DeviceGray /Filter /JPXDecode", &[], ""),
            from_gray(),
            "parts.unsupported",
        ),
        (
            "decode_half",
            img("/ColorSpace /DeviceGray /Decode [0 0.5]", &[], ""),
            from_gray(),
            "parts.unsupported",
        ),
        (
            "matte",
            img("/ColorSpace /DeviceGray /SMask 12 0 R", &[matte], ""),
            from_gray(),
            "parts.unsupported",
        ),
        (
            "short_table",
            img("/ColorSpace [/Indexed /DeviceGray 3 <0055>]", &[], ""),
            from_gray(),
            "parts.unsupported",
        ),
        // A broken Flate of the table — a read error code, not `parts.unsupported` (`design.md`
        // §7).
        (
            "broken_table",
            img(
                "/ColorSpace [/Indexed /DeviceGray 3 12 0 R]",
                &[(12, stream("/Filter /FlateDecode", b"not a zlib stream"))],
                "",
            ),
            from_gray(),
            "pdf.malformed",
        ),
    ];
    for (label, input, rule, expected) in cases {
        assert_eq!(
            planned(&input, &[rule]).err().as_deref(),
            Some(expected),
            "{label}"
        );
    }
    // A valid `/DefaultGray` and `Family(DeviceGray)` — the part is not selected (T10).
    let good = img("/ColorSpace /DeviceGray", &[], &good_gray);
    let rule = image_rule(
        vec![ColorTest::Family(Family::DeviceGray)],
        NewColor::CmykFromGray,
    );
    let plan = planned(&good, &[rule]).expect("plan");
    assert_eq!(plan.warnings()[0].code, "parts.no_match");
}

/// The order of refusals (decision 2 of the coordinator at the stop of P3): image objects are
/// decided before places — at a refusal both at a place and at an image, the plan code is from the
/// image.
#[test]
fn image_refusal_before_place() {
    let mut rule = image_rule(Vec::new(), NewColor::CmykFromGray);
    rule.select.sides = [Side::PathFill, Side::Image].into_iter().collect();
    let place = page_with("1 0 0 rg 0 0 10 10 re f", "<<>>", &[]);
    assert_eq!(
        planned(&place, std::slice::from_ref(&rule))
            .err()
            .as_deref(),
        Some("parts.color")
    );
    let both = page_with(
        "1 0 0 rg 0 0 10 10 re f q 100 0 0 100 0 0 cm BI /W 4 /H 1 /CS /G /BPC 8 ID ABCD EI Q",
        "<<>>",
        &[],
    );
    assert_eq!(
        planned(&both, &[rule]).err().as_deref(),
        Some("parts.unsupported")
    );
}

/// A plan with image edits only (decision 2 of the coordinator at the second stop of P3): the
/// stream is not rewritten, but the appearance of the pages changed — `/LastModified` at the pages
/// that paint the edited image (themselves or through a form), and `/ModDate`, as for a plan with
/// places; a page without the image does not change its date.
#[test]
fn last_modified_images_only() {
    let date = "(D:20200101000000Z)";
    let piece = format!("/PieceInfo <</A <</LastModified {date} /Private 1>>>>");
    let extra = format!(" /MediaBox [0 0 100 100] {piece} /LastModified {date}");
    let input = Doc::new(vec![
        Page::new(
            b"q 100 0 0 100 0 0 cm /Im Do Q",
            "<</XObject <</Im 10 0 R>>>>",
        )
        .extra(&extra),
        Page::new(b"0 0 10 10 re f", "<<>>").extra(&extra),
        Page::new(b"q /F Do Q", "<</XObject <</F 11 0 R>>>>").extra(&extra),
    ])
    .obj(10, &gray_image(&[0, 1, 2, 3]))
    .obj(
        11,
        &form(
            b"q 100 0 0 100 0 0 cm /Im Do Q",
            "<</XObject <</Im 10 0 R>>>>",
            "",
        ),
    )
    .catalog(&format!(" {piece}"))
    .bytes();
    let last = |bytes: &[u8], index: usize| match support::object(bytes, Doc::page_object(index)) {
        ifpdf_model::Object::Dict(dict) => dict.get(b"LastModified").cloned(),
        _ => panic!("page"),
    };
    let lasts = |bytes: &[u8]| [0, 1, 2].map(|index| last(bytes, index) != last(&input, index));
    let mod_date = |bytes: &[u8]| bytes.windows(8).any(|w| w == b"/ModDate");
    let color = image_rule(Vec::new(), NewColor::CmykFromGray);
    // Without `/LastModified` (`apply_untouched`): the pages of the image — in `touched`.
    let mut doc = open(&input);
    let planned = plan(&doc, std::slice::from_ref(&color), &Limits::default()).expect("plan");
    let applied = apply_untouched(&mut doc, &planned, &EditOptions::default()).expect("edit");
    assert_eq!(applied.touched.pages, [1, 3]);
    let (out, plan) = edited(&input, std::slice::from_ref(&color));
    assert_eq!((plan.report().images, plan.report().streams), (1, 0));
    assert_eq!(lasts(&out), [true, false, true], "images only");
    assert!(mod_date(&out), "images only: /ModDate");
    let mut both = color;
    both.change.overprint = Some(true);
    let (out, _) = edited(&input, &[both]);
    assert_eq!(lasts(&out), [true, false, true], "with a place edit");
    assert!(mod_date(&out));
}

/// Forms and a plan with image edits only (the coordinator's ruling on forms, P3; ISO 32000-2 Table
/// 93): a form with `/PieceInfo` that paints the edited image itself (11) or through a nested form
/// (13 through 12) gets `/LastModified` with the same date as the page; a form without `/PieceInfo`
/// (12) and a form with `/PieceInfo` that does not paint the image (14) — as in the input.
#[test]
fn last_modified_image_forms() {
    let date = "(D:20200101000000Z)";
    let piece =
        format!(" /PieceInfo <</A <</LastModified {date} /Private 1>>>> /LastModified {date}");
    let im = "<</XObject <</Im 10 0 R>>>>";
    let draw = b"q 100 0 0 100 0 0 cm /Im Do Q";
    let input = Doc::new(vec![
        Page::new(
            b"/F Do /G Do /K Do",
            "<</XObject <</F 11 0 R /G 13 0 R /K 14 0 R>>>>",
        )
        .extra(&format!(" /MediaBox [0 0 100 100]{piece}")),
    ])
    .obj(10, &gray_image(&[0, 1, 2, 3]))
    .obj(11, &form(draw, im, &piece))
    .obj(12, &form(draw, im, ""))
    .obj(13, &form(b"/H Do", "<</XObject <</H 12 0 R>>>>", &piece))
    .obj(14, &form(b"0 0 10 10 re f", "<<>>", &piece))
    .catalog(&format!(" {piece}"))
    .bytes();
    let last = |bytes: &[u8], number: u32| match support::object(bytes, number) {
        ifpdf_model::Object::Dict(dict) => dict.get(b"LastModified").cloned(),
        _ => panic!("dictionary {number}"),
    };
    let color = image_rule(Vec::new(), NewColor::CmykFromGray);
    let (out, made) = edited(&input, std::slice::from_ref(&color));
    assert_eq!((made.report().images, made.report().streams), (1, 0));
    let page = last(&out, Doc::page_object(0));
    assert_ne!(page, last(&input, Doc::page_object(0)), "page");
    assert_eq!(
        [11, 12, 13, 14].map(|n| last(&out, n)),
        [page.clone(), None, page, last(&input, 14)],
        "forms 11, 12, 13, 14"
    );
    assert_eq!(
        support::object(&out, 12),
        support::object(&input, 12),
        "a form without /PieceInfo"
    );
    let mut doc = open(&input);
    let planned = plan(&doc, std::slice::from_ref(&color), &Limits::default()).expect("plan");
    let applied = apply_untouched(&mut doc, &planned, &EditOptions::default()).expect("edit");
    let forms: Vec<u32> = applied.touched.forms.iter().map(|id| id.num).collect();
    assert_eq!(forms, [11, 12, 13]);
}

/// Bomb: ≈ 10⁵ different selected images (99,900 — under the opening default of 10⁵ xref records)
/// at a small `edit_memory` — `pdf.limit` in time `within`.
#[test]
fn bomb_many_images() {
    const N: u32 = 99_900;
    let mut content = String::new();
    let mut names = String::new();
    for i in 0..N {
        content.push_str(&format!("/I{i} Do\n"));
        names.push_str(&format!("/I{i} {} 0 R ", 10 + i));
    }
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0x80],
    );
    let mut doc = Doc::new(vec![
        Page::new(content.as_bytes(), &format!("<</XObject <<{names}>>>>"))
            .extra(" /MediaBox [0 0 100 100]"),
    ]);
    for i in 0..N {
        doc = doc.obj(10 + i, &image);
    }
    let bytes = doc.bytes();
    let code = support::within(60, move || {
        let limits = Limits {
            edit_memory: 1 << 20,
            ..Limits::default()
        };
        let rules = [image_rule(Vec::new(), NewColor::CmykFromGray)];
        plan(&open(&bytes), &rules, &limits)
            .err()
            .map(|e| e.code.into_owned())
    });
    assert_eq!(code.as_deref(), Some("pdf.limit"));
}

/// A zlib stream of 1 + 258·`matches` zero bytes: a block with constant codes (RFC 1951 §3.2.6) —
/// the literal 0, then repeats of length 258 at distance 1; the Adler-32 of zeros — (L, 1).
fn zeros_zlib(matches: usize) -> Vec<u8> {
    struct Bits {
        out: Vec<u8>,
        acc: u32,
        n: u32,
    }
    impl Bits {
        fn put(&mut self, value: u32, width: u32) {
            self.acc |= value << self.n;
            self.n += width;
            while self.n >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.n -= 8;
            }
        }
        /// A Huffman code — most significant bit first (RFC 1951 §3.1.1).
        fn code(&mut self, code: u32, len: u32) {
            let reversed = code.reverse_bits() >> (32 - len);
            self.put(reversed, len);
        }
    }
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        n: 0,
    };
    bits.put(1, 1); // BFINAL
    bits.put(1, 2); // constant codes
    bits.code(0x30, 8); // literal 0
    for _ in 0..matches {
        bits.code(0xc5, 8); // length 258 (code 285)
        bits.code(0, 5); // distance 1
    }
    bits.code(0, 7); // end of block (256)
    if bits.n > 0 {
        bits.out.push(bits.acc as u8);
    }
    let length = 1 + 258 * matches as u64;
    let adler = (((length % 65521) as u32) << 16) | 1;
    bits.out.extend_from_slice(&adler.to_be_bytes());
    bits.out
}

/// Bomb: an Indexed table over DeviceGray — Flate of 2 GiB unpacked — `parts.unsupported` without
/// unpacking beyond the 4 KiB budget, in time `within` (3 s; the plan — fractions of a second, the
/// rollback 'unpacking without a budget' — longer, `measurements.md` §9). The stream is checked on
/// a small one: 4 repeats — 1,033 zeros.
#[test]
fn bomb_table_flate() {
    let small = zeros_zlib(4);
    let doc = open(&page_with(
        "",
        "<<>>",
        &[(10, stream("/Filter /FlateDecode", &small))],
    ));
    let value = doc
        .value(ifpdf_model::ObjId::new(10, 0))
        .expect("object")
        .expect("present");
    let mut work = ifpdf_model::filter::Work::new(1 << 20);
    let mut decoded = Vec::new();
    doc.decode(
        value.stream().expect("stream"),
        1 << 20,
        &mut work,
        |chunk| decoded.extend_from_slice(chunk),
    )
    .expect("unpacking");
    assert_eq!(decoded, vec![0u8; 1 + 258 * 4]);
    let matches = (2usize << 30) / 258 + 1;
    let input = image_doc(
        "/ColorSpace [/Indexed /DeviceGray 255 12 0 R] /BitsPerComponent 8",
        &[0, 1, 2, 3],
        &[(12, stream("/Filter /FlateDecode", &zeros_zlib(matches)))],
        "",
    );
    let code = support::within(3, move || {
        let rules = [image_rule(Vec::new(), NewColor::CmykFromGray)];
        planned(&input, &rules).err()
    });
    assert_eq!(code.as_deref(), Some("parts.unsupported"));
}

/// Pairs for comparison with gs (`method/s168_twins.py`): with `S168_TWINS=<directory>` the input,
/// the mechanism's output and the twin with `/ColorSpace` written by hand are written.
fn dump(name: &str, input: &[u8], out: &[u8], twin: &[u8]) {
    let Some(dir) = std::env::var_os("S168_TWINS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    for (kind, bytes) in [("in", input), ("out", out), ("twin", twin)] {
        std::fs::write(dir.join(format!("{name}.{kind}.pdf")), bytes).expect("writing the pair");
    }
}

/// Image twins (Check 1, comparison with gs): grey 8 bit → K, Separation X → Y, Indexed over X →
/// over Y; at our own renderer the output = the twin.
#[test]
fn twins_image() {
    let x = sep_array("X");
    let bg = "/Y cs 0.3 scn 0 0 100 100 re f q 100 0 0 100 0 0 cm /Im Do Q";
    let res = format!(" /ColorSpace <</Y {NEW_Y}>>");
    let ramp = [0u8, 0x55, 0xaa, 0xff];
    let cases: Vec<(&str, String, String, Rule)> = vec![
        (
            "image_gray8_k",
            "/ColorSpace /DeviceGray".into(),
            format!(
                "/ColorSpace [/Indexed /DeviceCMYK 255 <{}>]",
                gray_table(8, false)
            ),
            image_rule(Vec::new(), NewColor::CmykFromGray),
        ),
        (
            "image_separation_x_y",
            format!("/ColorSpace {x}"),
            format!("/ColorSpace {NEW_Y}"),
            image_rule(vec![colorant("X")], sep_new("Y")),
        ),
        (
            "image_indexed_x_y",
            format!("/ColorSpace [/Indexed {x} 3 <00408cff>]"),
            format!("/ColorSpace [/Indexed {NEW_Y} 3 <00408cff>]"),
            image_rule(vec![ColorTest::Family(Family::Indexed)], sep_new("Y")),
        ),
    ];
    for (name, keys, twin_keys, rule) in cases {
        let data = if keys.contains("Indexed") {
            [0, 1, 2, 3]
        } else {
            ramp
        };
        let input = image_page(bg, &format!("{keys} /BitsPerComponent 8"), &data, &[], &res);
        let twin = image_page(
            bg,
            &format!("{twin_keys} /BitsPerComponent 8"),
            &data,
            &[],
            &res,
        );
        let (out, _) = against_twin(name, &input, &[rule], &twin);
        dump(name, &input, &out, &twin);
    }
}

/// `/Alternates` (decision of the brief review of P3, decision 4 at the stop): an object with an
/// edit whose alternate is painted in at least one painting (here — hidden at `Layers::Visible`) —
/// `parts.unsupported` (kind before T); an object without an edit — does not interfere.
#[test]
fn alternates_any_drawing() {
    let base = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Alternates [<</Image 10 0 R /DefaultForPrinting true>>]",
        &[0; 12],
    );
    let input = Doc::new(vec![
        Page::new(
            b"/Im Do /OC /L BDC /B Do EMC",
            "<</XObject <</Im 10 0 R /B 11 0 R>> /Properties <</L 40 0 R>>>>",
        )
        .extra(" /MediaBox [0 0 100 100]"),
    ])
    .obj(10, &gray_image(&[0, 1, 2, 3]))
    .obj(11, &base)
    .obj(40, b"<</Type /OCG /Name (L)>>")
    .catalog(" /OCProperties <</OCGs [40 0 R] /D <</OFF [40 0 R]>>>>")
    .bytes();
    let mut visible = image_rule(Vec::new(), NewColor::CmykFromGray);
    visible.select.layers = Layers::Visible;
    assert_eq!(
        planned(&input, &[visible]).err().as_deref(),
        Some("parts.unsupported")
    );
    let rgb = image_rule(
        vec![ColorTest::Family(Family::DeviceRgb)],
        NewColor::CmykFromGray,
    );
    let plan = planned(&input, &[rgb]).expect("plan");
    assert_eq!(plan.warnings()[0].code, "parts.no_match");
}
