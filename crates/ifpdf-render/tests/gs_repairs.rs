//! S1-96 P1 (DECISIONS 2026-12-09, "S1-96, R2"): the gs repair kinds measured equal to gs 10.08
//! on synthetics are drawn as gs draws them, by default, with the warning `pdf.gs_repair` in
//! `Rendered::repairs`; any other kind fails the page without the draft option and the refusal
//! names it (QUEUE line 1032). The cases are rebuilt from the measures `s196_repair_kinds` and
//! `s196_review_dct` (`docs/tasks/S1-96/method/`); the expected probes are the gs column there.
//! S1-102 P1 (DECISIONS 2026-12-09, "gs repairs, general rule") adds the kinds of measure
//! `s1102_kinds` (`docs/tasks/S1-102/method/s1102_gen.py`): each case against its twin, the same
//! input with the broken part removed, which gs draws as the case there.

mod common;

use common::{Pdf, gs_options, open, stream};
use ifpdf_model::{Bytes, Document, Limits, Repair};
use ifpdf_render::{Error, Rendered, Samples, render};

const MEDIA: &str = "0 0 100 100";

/// The Type 3 font `/F` of the measures: one glyph `o`, a rectangle 900 × 700 (objects 5, 6).
const TYPE3: &str = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix \
                     [0.001 0 0 0.001 0 0] /CharProcs << /o 6 0 R >> /Encoding << /Type \
                     /Encoding /Differences [111 /o] >> /FirstChar 111 /LastChar 111 /Widths \
                     [1000] >>";

/// A valid 2 × 2 gray JPEG (`dct_ok` of `s196_review_dct`).
const JPEG: [&str; 9] = [
    "ffd8ffe000104a46494600010100000100010000ffdb0043000101010101010101010101010101010101010101010101",
    "0101010101010101010101010101010101010101010101010101010101010101010101010101010101ffc0000b080002",
    "000201011100ffc4001f0000010501010101010100000000000000000102030405060708090a0bffc400b51000020103",
    "03020403050504040000017d01020300041105122131410613516107227114328191a1082342b1c11552d1f024336272",
    "82090a161718191a25262728292a3435363738393a434445464748494a535455565758595a636465666768696a737475",
    "767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9",
    "cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7f8f9faffda0008010100003f00fecd3e0ffec8dfb2",
    "8d9fc25f85d6969fb317ecf56b696bf0ebc136d6d6d6df05be1bc16f6d6f0786b4c8a1820862f0d2c70c30c6ab1c5146",
    "aa91a2aa2285000fffd9",
];

/// The 32 × 32 gray JPEG of measure `s1102_kinds` (`GRAY_JPEG` of `s1102_gen.py`); its entropy-coded
/// data starts at [`GRAY_SCAN`].
const GRAY_JPEG: [&str; 19] = [
    "ffd8ffe000104a46494600010100004800480000ffc0000b080020002001011100ffc4001f0000010501010101010100",
    "000000000000000102030405060708090a0bffc400b5100002010303020403050504040000017d010203000411051221",
    "31410613516107227114328191a1082342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a",
    "434445464748494a535455565758595a636465666768696a737475767778797a838485868788898a9293949596979899",
    "9aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1",
    "f2f3f4f5f6f7f8f9faffdb00430002020202020203020203040303030405040404040507050505050507080707070707",
    "0708080808080808080a0a0a0a0a0a0b0b0b0b0b0d0d0d0d0d0d0d0d0d0dffdd00040004ffda0008010100003f00fc7d",
    "f08aa689e77db97c8f2b6fd9fcd2b1fda33bb7797bbaf9795ce33db38dd5fa01e1154d13cefb72f91e56dfb3f9a563fb",
    "46776ef2f775f2f2b9c67b671babf403c22a9a279df6e5f23cadbf67f34ac7f68ceedde5eeebe5e5738cf6ce3757e807",
    "8455344f3bedcbe4795b7ecfe6958fed19ddbbcbddd7cbcae719ed9c6eafffd0fcddbcf825e27f1a7d9ffb12e34f83ec",
    "fbfc9fb4caebb7ccc6fced85faed6eb9c64e3a57a05e7c69f0978cfecffd8965a841f67dfe4fda638176f998df9db2bf",
    "5dadd738c9c74afdc0bcf825e27f1a7d9ffb12e34f83ecfbfc9fb4caebb7ccc6fced85faed6eb9c64e3a57a05e7c69f0",
    "978cfecffd8965a841f67dfe4fda638176f998df9db2bf5dadd738c9c74affd1f9f5d53c23e66f5f3ffb576efc958fec",
    "df66fbb9ceeddbf2b8cede83aeee3f3fdd53c23e66f5f3ff00b576efc958fecdf66fbb9ceeddbf2b8cede83aeee3fb00",
    "754f08f99bd7cffed5dbbf2563fb37d9beee73bb76fcae33b7a0ebbb8fcff754f08f99bd7cff00ed5dbbf2563fb37d9b",
    "eee73bb76fcae33b7a0ebbb8ffd2efb45f857e01f11fdaff00e126d2bed9f64f2fcec5c4b16ef3738c6c913d39e98e7a",
    "e39fa0345fd81ff64bf11fdaff00e126f01fdb3ec9e5f9d8d63538b779b9c6365e27a73d31cf5c73f8ff00a2fede9fb5",
    "7788fed7ff0009378dfed9f64f2fcec693a445bbcdce31b2c93d39e98e7ae39fa0345f8a1e38f11fdaff00e126d47ed9",
    "f64f2fcec416d16ef3738c6c8d3d39e98e7ae39fffd9",
];
const GRAY_SCAN: usize = 334;

/// The content texts of the kinds (the note texts the engine writes).
const RE_TYPE: &str = "invalid operand type for re: operator skipped";
const CS_TYPE: &str = "invalid operand type for cs: operator skipped";
const FORM_LOOP: &str = "form loop: repeated Do skipped";
const ANNOT_ZERO: &str = "annotation /Rect of zero width or height: gs writes 'Annotation has a \
                          scale factor of zero and was ignored' and draws the appearance without \
                          scaling";
const DCT_FAILED: &str = "image: DCT: stream did not decompress";
const EXPONENT: &str = "number in exponent form: read as its value, as gs does";
const XXX_DRAWN: &str = "image: filter /XXXDecode: Ghostscript does not draw the image";

fn jpeg() -> Vec<u8> {
    bytes(&JPEG)
}

fn bytes(hex: &[&str]) -> Vec<u8> {
    let hex: String = hex.concat();
    (0..hex.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&hex[k..k + 2], 16).expect("hex"))
        .collect()
}

fn page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let mut pdf = Pdf::new(MEDIA, content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf
}

fn type3(content: &str) -> Pdf {
    page(
        content,
        "/Font << /F 5 0 R >>",
        vec![
            TYPE3.as_bytes().to_vec(),
            stream("", b"1000 0 d0 0 0 900 700 re f"),
        ],
    )
}

/// A page with an image XObject `/Im1` of 2 × 2 gray samples over a 0.3 C background.
fn image(dict: &str, data: &[u8]) -> Pdf {
    page(
        "0.3 0 0 0 k 0 0 100 100 re f q 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 {dict}"
            ),
            data,
        )],
    )
}

/// A page whose form `/X1` runs `Do` on itself (`form_loop`); `before` precedes it.
fn form_loop(before: &str) -> Pdf {
    page(
        &format!("{before} 0 0 0 1 k /X1 Do"),
        "/XObject << /X1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /X1 5 \
             0 R >> >>",
            b"10 10 20 20 re f 1 0 0 1 40 0 cm /X1 Do",
        )],
    )
}

fn run(pdf: &Pdf, draft: bool) -> Result<Rendered, Error> {
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    let mut options = gs_options(72);
    options.draft = draft;
    render(&doc, &page, &options)
}

/// The composite probe of the measure at (x, y), rows from the top: the ink of Cyan, Magenta,
/// Yellow, Black.
fn probe(rendered: &Rendered, x: u32, y: u32) -> [u8; 4] {
    let plates = &rendered.plates;
    let at = (y * plates.width + x) as usize;
    let ink = |name: &[u8]| {
        plates
            .planes
            .iter()
            .find(|plane| plane.name.as_bytes() == name)
            .and_then(|plane| match &plane.samples {
                Samples::U8(v) => v.get(at).copied(),
                Samples::U16(v) => v.get(at).map(|s| (s >> 8) as u8),
            })
            .unwrap_or(0)
    };
    [ink(b"Cyan"), ink(b"Magenta"), ink(b"Yellow"), ink(b"Black")]
}

fn repair_texts(rendered: &Rendered) -> Vec<&str> {
    rendered
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair")
        .map(|w| w.text.as_str())
        .collect()
}

/// T1. A refusing kind (an invalid operand type for `re`; `cs` without operands is drawn since
/// S1-102, K1) and a drawn one (a form `Do` of itself) on one page: without the draft the refusal
/// names the `re` kind and not the form loop; in the draft the 'Ilya' entry of `skipped` has the
/// same kind and `repairs` both notes. Catches the kind dropped on the refusal before the pass or
/// in the draft (QUEUE line 1032), or a drawn kind named as a refusal cause.
#[test]
fn refusal_names_the_refusing_kind_only() {
    let pdf = form_loop("10 10 (x) 10 re");
    match run(&pdf, false) {
        Err(Error::NotReady(missing)) => {
            let ilya = missing.iter().find(|m| m.task == "Ilya").expect("Ilya");
            assert_eq!(ilya.kinds, [RE_TYPE], "{missing:?}");
            let text = Error::NotReady(missing.clone()).to_string();
            assert!(!text.contains(FORM_LOOP), "{text}");
        }
        other => panic!("expected render.not_ready: {:?}", other.map(|r| r.repairs)),
    }
    let rendered = run(&pdf, true).expect("draft");
    let ilya = rendered
        .skipped
        .iter()
        .find(|m| m.task == "Ilya")
        .expect("Ilya in skipped");
    assert_eq!(ilya.kinds, [RE_TYPE]);
    let texts = repair_texts(&rendered);
    assert!(
        texts.contains(&RE_TYPE) && texts.contains(&FORM_LOOP),
        "{texts:?}"
    );
}

/// T2 of S1-121 (D3): an image XObject in a three-member `/Indexed` space keeps refusing with
/// the text a four-member one with an undefined lookup also has (not measured; ISO 32000-2
/// §7.3.10 reads a missing array member as nothing). Catches an image `Do` that compares the text
/// without the array length.
#[test]
fn three_member_indexed_image_refuses() {
    let pdf = page(
        "q 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
             [/Indexed /DeviceRGB 1]",
            b"\x01",
        )],
    );
    match run(&pdf, false) {
        Err(Error::NotReady(missing)) => {
            let ilya = missing.iter().find(|m| m.task == "Ilya").expect("Ilya");
            assert_eq!(
                ilya.kinds,
                ["Do: image: Indexed has no table"],
                "{missing:?}"
            );
        }
        other => panic!("expected render.not_ready: {:?}", other.map(|r| r.repairs)),
    }
}

/// T2 of S1-121 (D3, diff review): `cs` of a Pattern space whose base is an `/Indexed` without a
/// table keeps refusing with the text the space's parse gives (a nested shape, not measured).
/// Catches a `cs` site that draws on the text alone, whatever space it comes from.
#[test]
fn nested_indexed_without_table_refuses() {
    let pdf = page(
        "/CS0 cs 0 sc 10 10 30 30 re f",
        "/ColorSpace << /CS0 [/Pattern [/Indexed /DeviceRGB 1]] >>",
        Vec::new(),
    );
    match run(&pdf, false) {
        Err(Error::NotReady(missing)) => {
            let ilya = missing.iter().find(|m| m.task == "Ilya").expect("Ilya");
            assert_eq!(ilya.kinds, ["cs: Indexed has no table"], "{missing:?}");
        }
        other => panic!("expected render.not_ready: {:?}", other.map(|r| r.repairs)),
    }
}

/// T4. The five drawn kinds, one case each (`cs_number`, `form_loop`, `annot_zero_w`, `dct_png`,
/// `xxx_image` of `s196_repair_kinds`): without the draft the page is drawn, the probes are those
/// of gs there, and `repairs` names the kind. Catches a site that still refuses (each kind is its
/// own site) or a drawn route that loses the warning. `tj_size0_tc` is read by the standard since
/// S1-118 (D4): the 36 pt glyph stands at x = 50, moved by the `20 Tc` of the two codes shown at
/// size 0 (ISO 32000-2 9.4.4), with the `pdf.by_standard` note and no repair.
#[test]
fn drawn_kinds_draw_as_gs() {
    const K: [u8; 4] = [0, 0, 0, 255];
    const C: [u8; 4] = [76, 0, 0, 0];
    const NONE: [u8; 4] = [0, 0, 0, 0];
    let mut annotated = page(
        "",
        "",
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [20 20 20 60] /F 4 /AP << /N 6 0 R >> >>"
                .to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 30 30]",
                b"0 0 0 1 k 0 0 30 30 re f",
            ),
        ],
    );
    annotated.page = format!("/MediaBox [{MEDIA}] /Annots [5 0 R]");
    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let cases: [(&str, Pdf, [[u8; 4]; 4], &str); 5] = [
        (
            "cs_number",
            page(
                "/DeviceCMYK cs 0 0 0 1 sc 10 10 30 30 re f 0 cs 0.3 0 0 0 sc 50 10 30 30 re f",
                "",
                Vec::new(),
            ),
            [K, K, NONE, C],
            CS_TYPE,
        ),
        ("form_loop", form_loop(""), [K, K, NONE, NONE], FORM_LOOP),
        ("annot_zero_w", annotated, [NONE, K, NONE, NONE], ANNOT_ZERO),
        (
            "dct_png",
            image("/Filter /DCTDecode", png),
            [C, C, C, C],
            DCT_FAILED,
        ),
        (
            "xxx_image",
            image("/Filter /XXXDecode", b"\x10\x80\xc0\xff"),
            [C, C, C, C],
            XXX_DRAWN,
        ),
    ];
    for (name, pdf, expected, kind) in cases {
        let rendered = run(&pdf, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        let got = [(11, 70), (20, 70), (45, 30), (60, 70)].map(|(x, y)| probe(&rendered, x, y));
        assert_eq!(got, expected, "{name}");
        let texts = repair_texts(&rendered);
        assert!(
            texts.iter().any(|t| t.starts_with(kind)),
            "{name}: {texts:?}"
        );
    }
    let size0 = type3("BT 0 0 0 1 k /F 0 Tf 20 Tc 10 10 Td (oo) Tj /F 36 Tf 0 Tc (o) Tj ET");
    let rendered = run(&size0, false).unwrap_or_else(|e| panic!("tj_size0_tc: {e}"));
    let got = [(11, 70), (48, 70), (51, 70), (60, 70)].map(|(x, y)| probe(&rendered, x, y));
    assert_eq!(got, [NONE, NONE, K, K], "tj_size0_tc");
    assert!(
        rendered
            .warnings
            .iter()
            .any(|w| w.code == "pdf.by_standard"
                && w.text.starts_with("showing at font size 0 or Tz 0")),
        "tj_size0_tc: {:?}",
        rendered.warnings
    );
    assert!(
        rendered.repairs.is_empty(),
        "tj_size0_tc: {:?}",
        rendered.repairs
    );
    for (name, pdf, twin, kinds) in twin_rows() {
        let rendered = run(&pdf, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        let expected = run(&twin, false).unwrap_or_else(|e| panic!("{name} twin: {e}"));
        assert!(raster(&rendered) == raster(&expected), "{name}: raster");
        let texts = repair_texts(&rendered);
        for kind in kinds {
            assert!(
                texts.iter().any(|t| t.starts_with(kind.as_str())),
                "{name}: {kind}: {texts:?}"
            );
        }
    }
    // S1-102 P2 (`an_n_mid` against `an_ctl`): a null `/Annots` item skipped by the model under
    // the gs reading is a drawn kind; the page does not refuse for the reader's `pdf.gs_repair`,
    // and a refusal for another kind on the same page does not name it.
    let annots = |items: &str, content: &str| {
        let annotation = |rect: &str| {
            format!("<< /Type /Annot /Subtype /Square /Rect [{rect}] /F 4 /AP << /N 7 0 R >> >>")
                .into_bytes()
        };
        let mut pdf = page(
            content,
            "",
            vec![
                annotation("50 50 80 80"),
                annotation("50 10 80 40"),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 30 30]",
                    b"0 0 0 1 k 0 0 30 30 re f",
                ),
            ],
        );
        pdf.page = format!("/MediaBox [{MEDIA}] /Annots [{items}]");
        pdf
    };
    let fill = "0 0 0 1 k 0 0 30 30 re f";
    let gs_reading = |pdf: &Pdf| {
        let doc =
            Document::open_gs_reading(Bytes::from(pdf.bytes()), &Limits::default(), Repair::off())
                .expect("an_n_mid opens");
        let page = doc.page(1).expect("page 1").expect("the page reads");
        render(&doc, &page, &gs_options(72))
    };
    let rendered =
        gs_reading(&annots("5 0 R null 6 0 R", fill)).unwrap_or_else(|e| panic!("an_n_mid: {e}"));
    let expected =
        run(&annots("5 0 R 6 0 R", fill), false).unwrap_or_else(|e| panic!("an_ctl: {e}"));
    assert!(raster(&rendered) == raster(&expected), "an_n_mid: raster");
    let texts = repair_texts(&rendered);
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("/Annots: 1 null item skipped")),
        "an_n_mid: {texts:?}"
    );
    match gs_reading(&annots("5 0 R null 6 0 R", "10 10 (x) 10 re")) {
        Err(Error::NotReady(missing)) => {
            let ilya = missing.iter().find(|m| m.task == "Ilya").expect("Ilya");
            assert_eq!(ilya.kinds, [RE_TYPE], "an_n_mid with re: {missing:?}");
        }
        other => panic!(
            "an_n_mid with re: expected render.not_ready: {:?}",
            other.map(|r| r.repairs)
        ),
    }
    // S1-102 P3, T4 (`c3_split` against `c3_split_ctl`): a null `/Contents` item between two
    // streams is skipped under the gs reading and the stream after it is drawn (the path the
    // first stream ends with is filled by the second); the note is a warning with the code
    // `pdf.beyond_gs`, not an entry of `repairs`: gs draws no stream after the item.
    let split = |contents: &str, gs: bool| {
        let bytes = with_contents(
            &page(
                "0 0 0 1 k 0 0 50 50 re f 50 50 50 50 re",
                "",
                vec![stream("", b"f")],
            ),
            contents,
        );
        let doc = if gs {
            Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
                .expect("c3_split opens")
        } else {
            open(&bytes)
        };
        let page = doc.page(1).expect("page 1").expect("the page reads");
        render(&doc, &page, &gs_options(72)).unwrap_or_else(|e| panic!("{contents}: {e}"))
    };
    let rendered = split("[4 0 R null 5 0 R]", true);
    let expected = split("[4 0 R 5 0 R]", false);
    assert!(raster(&rendered) == raster(&expected), "c3_split: raster");
    let beyond = |warnings: &[ifpdf_model::Warning]| {
        warnings
            .iter()
            .filter(|w| w.code == "pdf.beyond_gs")
            .count()
    };
    assert_eq!(
        (beyond(&rendered.warnings), beyond(&rendered.repairs)),
        (1, 0),
        "c3_split: {:?}",
        rendered.warnings
    );
}

/// The file of `pdf` with `/Contents {contents}` on its page in place of `/Contents 4 0 R`: the
/// page keys are padded by the growth of the value, so no object offset moves.
fn with_contents(pdf: &Pdf, contents: &str) -> Vec<u8> {
    let pad = " ".repeat(contents.len() - "4 0 R".len());
    let mut padded = page("", &pdf.resources, pdf.objects.clone());
    padded.content = pdf.content.clone();
    padded.page = format!("{}{pad}", pdf.page);
    let tail = format!(" /Resources << {} >> /Contents ", pdf.resources);
    let old = format!("{pad}{tail}4 0 R");
    let new = format!("{tail}{contents}");
    let mut bytes = padded.bytes();
    let at = bytes
        .windows(old.len())
        .position(|window| window == old.as_bytes())
        .expect("the page keys");
    bytes[at..at + old.len()].copy_from_slice(new.as_bytes());
    bytes
}

/// The planes of a render: the name and the samples.
fn raster(rendered: &Rendered) -> Vec<(Vec<u8>, Vec<u16>)> {
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| {
            let samples = match &plane.samples {
                Samples::U8(v) => v.iter().map(|s| u16::from(*s)).collect(),
                Samples::U16(v) => v.clone(),
            };
            (plane.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// The colour operators of K1 with an invalid operand type or too few operands (`col_*` of
/// `s1102_kinds`) and the note each writes.
const COLOUR: [(&str, &str); 22] = [
    ("cs", "too few operands for cs"),
    ("0 0.6 (x) 0 sc", "invalid operand type for sc"),
    ("0 0.6 0 sc", "too few operands for sc"),
    ("0 0.6 0 scn", "too few operands for scn"),
    ("(x) g", "invalid operand type for g"),
    ("g", "too few operands for g"),
    ("0 (x) 0 rg", "invalid operand type for rg"),
    ("0 0.6 rg", "too few operands for rg"),
    ("0 0.6 (x) 0 k", "invalid operand type for k"),
    ("0 0.6 0 k", "too few operands for k"),
    ("0 CS", "invalid operand type for CS"),
    ("CS", "too few operands for CS"),
    ("0 0.6 (x) 0 SC", "invalid operand type for SC"),
    ("0 0.6 0 SC", "too few operands for SC"),
    ("0 0.6 (x) 0 SCN", "invalid operand type for SCN"),
    ("0 0.6 0 SCN", "too few operands for SCN"),
    ("(x) G", "invalid operand type for G"),
    ("G", "too few operands for G"),
    ("0 (x) 0 RG", "invalid operand type for RG"),
    ("0 0.6 RG", "too few operands for RG"),
    ("0 0.6 (x) 0 K", "invalid operand type for K"),
    ("0 0.6 0 K", "too few operands for K"),
];

/// A form XObject with `/Resources`; `extra` goes into its dictionary.
fn form_object(extra: &str, content: &[u8]) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {extra}"),
        content,
    )
}

/// The T4 rows of S1-102: the case, its twin and the note texts the case writes.
fn twin_rows() -> Vec<(&'static str, Pdf, Pdf, Vec<String>)> {
    let mut rows = Vec::new();
    // K1: one page with every broken colour operator between a cyan reference and the paint.
    let reference = "/DeviceCMYK cs 1 0 0 0 sc /DeviceCMYK CS 1 0 0 0 SC";
    let paint = "10 10 30 30 re f 20 w 10 70 m 40 70 l S";
    let broken: Vec<&str> = COLOUR.iter().map(|(op, _)| *op).collect();
    rows.push((
        "colour_all",
        page(
            &format!("{reference} {} {paint}", broken.join(" ")),
            "",
            Vec::new(),
        ),
        page(&format!("{reference} {paint}"), "", Vec::new()),
        COLOUR
            .iter()
            .map(|(_, text)| format!("{text}: operator skipped"))
            .collect(),
    ));
    // K2: `"` at size 0 with Helvetica (`txt_dq0_h`). Its twin writes out the word and character
    // spacing, the line move of `"` and the advance of `(o)` at `30 Tc` by ISO 32000-2 9.4.4 (D4 of
    // S1-118): the valid input is read by the standard, with no repair.
    let helvetica = || vec![b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()];
    rows.push((
        "txt_dq0_h",
        page(
            "BT 0 0 0 1 k 30 TL /H 0 Tf 10 70 Td 0 30 (o) \" /H 20 Tf (oo) Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        page(
            "BT 0 0 0 1 k 30 TL /H 0 Tf 10 70 Td 0 Tw 30 Tc T* 30 0 Td /H 20 Tf (oo) Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        Vec::new(),
    ));
    // K3: a form cycle through another form (`form_cycle`); the twin without the repeated `Do`.
    let cycle = |repeat: &str| {
        page(
            "/X1 Do",
            "/XObject << /X1 5 0 R >>",
            vec![
                form_object(
                    "/Resources << /XObject << /X2 6 0 R >> >>",
                    b"0 0 0 1 k 10 10 30 30 re f /X2 Do",
                ),
                form_object(
                    "/Resources << /XObject << /X1 5 0 R >> >>",
                    format!("1 0 0 0 k 30 30 30 30 re f {repeat} 0 1 0 0 k 60 60 30 30 re f")
                        .as_bytes(),
                ),
            ],
        )
    };
    rows.push((
        "form_cycle",
        cycle("/X1 Do"),
        cycle(""),
        vec![FORM_LOOP.into()],
    ));
    // K4: `/Nope` at each of the six sites, each category dictionary present (`undef_*`).
    let resources = "/ColorSpace << /C0 /DeviceGray >> /ExtGState << /E << /ca 0.5 >> >> \
                     /Pattern << >> /Shading << >> /XObject << /X1 5 0 R >> /Properties << >>";
    let undef = |content: &str| {
        page(
            content,
            resources,
            vec![form_object("", b"0 1 0 0 k 0 0 5 5 re f")],
        )
    };
    rows.push((
        "undef_all",
        undef(
            "1 0 0 0 k /Nope cs /Nope gs /Nope sh /Nope Do /OC /Nope BDC 0 0 0 1 k 10 10 30 30 \
             re f EMC q /Pattern cs /Nope scn 50 50 30 30 re f Q 1 0 0 0 k 60 10 30 30 re f",
        ),
        undef(
            "1 0 0 0 k 0 0 0 1 k 10 10 30 30 re f q /Pattern cs 50 50 30 30 re f Q 1 0 0 0 k 60 \
             10 30 30 re f",
        ),
        vec![
            "cs: resource /ColorSpace /Nope not found".into(),
            "gs: resource /ExtGState /Nope not found".into(),
            "sh: resource /Shading /Nope not found".into(),
            "Do: resource /XObject /Nope not found".into(),
            "BDC /OC: property /Nope not found: visible".into(),
            "scn: resource /Pattern /Nope not found".into(),
        ],
    ));
    // S1-117 P1, T1 (measure `s1117_names`, `cs_cat_a`, `do_cat_a`): K4 without the category
    // dictionary, `/ColorSpace` at `cs` and `/XObject` at `Do`; the twin is the page without the
    // operator.
    rows.push((
        "nodict_cs",
        page("/Nope cs 10 10 30 30 re f", "", Vec::new()),
        page("10 10 30 30 re f", "", Vec::new()),
        vec!["cs: resource /ColorSpace /Nope not found".into()],
    ));
    rows.push((
        "nodict_do",
        page(
            "/Nope Do 0 0 0 1 k 10 10 30 30 re f",
            "/ExtGState << >>",
            Vec::new(),
        ),
        page("0 0 0 1 k 10 10 30 30 re f", "/ExtGState << >>", Vec::new()),
        vec!["Do: resource /XObject /Nope not found".into()],
    ));
    // S1-102 P2, D5: K4 on a dangling resource item (`99 0 R`, no such object) at each of the
    // four sites, as on a name the resources do not hold (measure `s1102_p2_k4`).
    let dangling = "/ColorSpace << /C 99 0 R >> /ExtGState << /G 99 0 R >> /Shading << /S 99 0 R \
                    >> /Pattern << /P 99 0 R >>";
    rows.push((
        "dang_all",
        page(
            "1 0 0 0 k /C cs /G gs /S sh 0 0 0 1 k 10 10 30 30 re f q /Pattern cs /P scn 50 50 30 \
             30 re f Q 1 0 0 0 k 60 10 30 30 re f",
            dangling,
            Vec::new(),
        ),
        page(
            "1 0 0 0 k 0 0 0 1 k 10 10 30 30 re f q /Pattern cs 50 50 30 30 re f Q 1 0 0 0 k 60 \
             10 30 30 re f",
            dangling,
            Vec::new(),
        ),
        vec![
            "cs: resource /ColorSpace /C not found".into(),
            "gs: resource /ExtGState /G not found".into(),
            "sh: resource /Shading /S not found".into(),
            "scn: resource /Pattern /P not found".into(),
        ],
    ));
    // K5: numbers in exponent form in content (`exp_forms`).
    rows.push((
        "exp_forms",
        page("1 0 0 0 k .6e2 1E+1 3.e1 3000e-2 re f", "", Vec::new()),
        page("1 0 0 0 k 60 10 30 30 re f", "", Vec::new()),
        vec![EXPONENT.into()],
    ));
    // K6: a form with `/XXXDecode` (`xform_XXXDecode`); the twin without its `Do`.
    let xform = |content: &str| {
        page(
            content,
            "/XObject << /X1 5 0 R >>",
            vec![form_object(
                "/Filter /XXXDecode",
                b"0 0 0 1 k 10 10 30 30 re f",
            )],
        )
    };
    rows.push((
        "xform_XXXDecode",
        xform("/X1 Do 1 0 0 0 k 60 60 30 30 re f"),
        xform("1 0 0 0 k 60 60 30 30 re f"),
        vec!["Do: form with filter /XXXDecode: Ghostscript does not draw the form".into()],
    ));
    // K7, K8 on four paths of measure `s1102_kinds`; gs draws none of the images, so the twin has
    // no image.
    const BACK: &str = "0.3 0 0 0 k 0 0 100 100 re f";
    const PLACE: &str = "q 40 0 0 40 30 50 cm /Im1 Do Q";
    const IMAGE2: &str = "/Type /XObject /Subtype /Image /Width 2 /Height 2";
    let gray4: &[u8] = b"\x10\x80\xc0\xff";
    let png: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let ffffd8: &[u8] = b"\xff\xff\xd8\xff\xe0\x00\x10JFIF\x00";
    let back = || page(BACK, "", Vec::new());
    let with_image =
        |content: &str, objects: Vec<Vec<u8>>| page(content, "/XObject << /Im1 5 0 R >>", objects);
    let gray = format!("{IMAGE2} /ColorSpace /DeviceGray /BitsPerComponent 8");
    rows.push((
        "smask_XXXDecode",
        with_image(
            &format!("{BACK} {PLACE}"),
            vec![
                stream(&format!("{gray} /SMask 6 0 R"), gray4),
                stream(&format!("{gray} /Filter /XXXDecode"), b"\x00\xff\xff\x00"),
            ],
        ),
        back(),
        vec![XXX_DRAWN.into()],
    ));
    rows.push((
        "mask_png",
        with_image(
            &format!("{BACK} {PLACE}"),
            vec![
                stream(&format!("{gray} /Mask 6 0 R"), gray4),
                stream(
                    &format!("{IMAGE2} /ImageMask true /BitsPerComponent 1 /Filter /DCTDecode"),
                    png,
                ),
            ],
        ),
        back(),
        vec![DCT_FAILED.into()],
    ));
    rows.push((
        "imask_ffffd8",
        with_image(
            &format!("{BACK} 0 0 0 1 k {PLACE}"),
            vec![stream(
                &format!("{IMAGE2} /ImageMask true /BitsPerComponent 1 /Filter /DCTDecode"),
                ffffd8,
            )],
        ),
        page(&format!("{BACK} 0 0 0 1 k"), "", Vec::new()),
        vec![DCT_FAILED.into()],
    ));
    let after = "0 0 0 1 k 60 10 30 30 re f";
    rows.push((
        "inline_after_XXXDecode",
        page(
            &format!(
                "{BACK} q 40 0 0 40 30 50 cm BI /W 2 /H 2 /CS /G /BPC 8 /F /XXXDecode ID \
                 1234 EI Q {after}"
            ),
            "",
            Vec::new(),
        ),
        page(
            &format!("{BACK} q 40 0 0 40 30 50 cm Q {after}"),
            "",
            Vec::new(),
        ),
        vec![XXX_DRAWN.into()],
    ));
    // K9: DCT data with SOI and no image (`dct_soi_eoi`).
    rows.push((
        "dct_soi_eoi",
        image("/Filter /DCTDecode", b"\xff\xd8\xff\xd9"),
        back(),
        vec![DCT_FAILED.into()],
    ));
    // K10: DCT data without EOI (`dctg_noeoi`); gs draws it as the whole JPEG (`dctg_ok`).
    let full = bytes(&GRAY_JPEG);
    rows.push((
        "dctg_noeoi",
        gray32(&full[..full.len() - 2]),
        gray32(&full),
        vec!["image: DCT: data ends without EOI: drawn whole, as gs does".into()],
    ));
    // S1-112 P1, T5 (`w_only_lit` of measure `s1112_hexmodel`): the bad hexadecimal
    // string is no operand, its rest is read on and its `>` ignored; the page is drawn as the
    // twin without the broken tokens, the two notes in `repairs`.
    rows.push((
        "hex_read_on",
        page(
            "BT 0 0 0 1 k /H 20 Tf 10 40 Td <G(B)> Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        page(
            "BT 0 0 0 1 k /H 20 Tf 10 40 Td (B) Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        vec![
            "hexadecimal string with an invalid character: no operand, read on after its bad \
             pair, as gs does"
                .into(),
            "closing delimiter > without an opening one: ignored, as gs does".into(),
        ],
    ));
    // T2 of S1-121 (measure `s1121_kinds`): an image XObject without `/ColorSpace` (`e5_absent`,
    // D2) and with a four-member `/Indexed` space whose lookup is null (`ix_image`, D3), the
    // twin without the `Do`; `cs` of an `/Indexed` space without a table, with each of the two
    // texts (`ix_absent`, three members; `ix_null`), the twin without the `cs`.
    let image_page = |space: &str, draw: bool| {
        page(
            if draw {
                "0.3 0 0 0 k 0 0 100 100 re f q 40 0 0 40 30 50 cm /Im1 Do Q"
            } else {
                "0.3 0 0 0 k 0 0 100 100 re f"
            },
            "/XObject << /Im1 5 0 R >>",
            vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 {space}"
                ),
                b"\x01",
            )],
        )
    };
    rows.push((
        "e5_absent",
        image_page("", true),
        image_page("", false),
        vec!["image XObject without /ColorSpace: not drawn (E5)".into()],
    ));
    let indexed = "/ColorSpace [/Indexed /DeviceGray 1 null]";
    rows.push((
        "ix_image",
        image_page(indexed, true),
        image_page(indexed, false),
        vec!["Do: image: Indexed table is neither a string nor a stream".into()],
    ));
    let space = |lookup: &str, set: bool| {
        page(
            &format!("{}0 sc 10 10 30 30 re f", if set { "/CS0 cs " } else { "" }),
            &format!("/ColorSpace << /CS0 [/Indexed /DeviceCMYK 0{lookup}] >>"),
            Vec::new(),
        )
    };
    rows.push((
        "ix_absent",
        space("", true),
        space("", false),
        vec!["cs: Indexed has no table".into()],
    ));
    rows.push((
        "ix_null",
        space(" null", true),
        space(" null", false),
        vec!["cs: Indexed table is neither a string nor a stream".into()],
    ));
    rows
}

/// A page with the 32 × 32 gray DCT image `/Im1` of measure `s1102_kinds` (`dctg_*`).
fn gray32(data: &[u8]) -> Pdf {
    page(
        "0.3 0 0 0 k 0 0 100 100 re f q 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 32 /Height 32 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /DCTDecode",
            data,
        )],
    )
}

/// T5. One case per narrowing, each still `render.not_ready` naming its kind: another operator
/// with an invalid operand type, a JPEG after one `00` byte (gs draws it), the filter
/// `/BrotliDecode`, a soft mask group running `Do` on its own form; of S1-102: K9 on an
/// `/ImageMask true` image XObject, a form whose `/Filter` is an array. Catches a narrowing that
/// does not hold: an unmeasured kind or shape drawn (DECISIONS 2026-12-09, "gs repairs, general
/// rule").
#[test]
fn narrowings_stay_refusals() {
    let mut lead = vec![0u8];
    lead.extend(jpeg());
    let gray = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    // K9 off the own data of an image XObject: `dct_soi` as an `/SMask`.
    let mut soi_smask = image("/SMask 6 0 R", b"\x10\x80\xc0\xff");
    soi_smask
        .objects
        .push(stream(&format!("{gray} /Filter /DCTDecode"), b"\xff\xd8"));
    // K9 on an `/ImageMask true` image XObject: not the own data of a sampled image (diff review
    // of S1-102 P1, item 1).
    let soi_stencil = page(
        "0.3 0 0 0 k 0 0 100 100 re f q 0 0 0 1 k 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true \
             /BitsPerComponent 1 /Filter /DCTDecode",
            b"\xff\xd8\xff\xd9",
        )],
    );
    // `inline_after_png`: gs paints nothing more of the stream.
    let mut inline_png = page("", "", Vec::new());
    inline_png.content = [
        &b"q 40 0 0 40 30 50 cm BI /W 2 /H 2 /CS /G /BPC 8 /F /DCT ID "[..],
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR",
        b" EI Q 0 0 0 1 k 60 10 30 30 re f",
    ]
    .concat();
    // `dctg_trunc`: the scan data cut.
    let full = bytes(&GRAY_JPEG);
    let mask_loop = page(
        "q /SM gs 0 0 0 1 k 10 10 50 50 re f Q",
        "/ExtGState << /SM 5 0 R >>",
        vec![
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >>".to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
                 /CS /DeviceGray >> /Resources << /XObject << /G 6 0 R >> >>",
                b"1 g 0 0 100 100 re f /G Do",
            ),
        ],
    );
    // A mask group that runs `Do` on itself (refused) and a form that does the same (drawn): one
    // note text, and the refusal still names its kind (diff review of S1-96 P1, item 2).
    let mask_and_own = page(
        "q /SM gs 0 0 0 1 k 10 10 50 50 re f Q /X1 Do",
        "/ExtGState << /SM 5 0 R >> /XObject << /X1 7 0 R >>",
        vec![
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >>".to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
                 /CS /DeviceGray >> /Resources << /XObject << /G 6 0 R >> >>",
                b"1 g 0 0 100 100 re f /G Do",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << \
                 /X1 7 0 R >> >>",
                b"10 10 20 20 re f /X1 Do",
            ),
        ],
    );
    let cases: [(&str, Pdf, &str); 9] = [
        (
            "re",
            page("/A 10 10 10 re f", "", Vec::new()),
            "invalid operand type for re: operator skipped",
        ),
        ("dct_lead00", image("/Filter /DCTDecode", &lead), DCT_FAILED),
        (
            "brotli",
            image("/Filter /BrotliDecode", b"\x10\x80\xc0\xff"),
            "R7+ (S1-17): filter /BrotliDecode",
        ),
        (
            "dctg_trunc",
            gray32(&full[..GRAY_SCAN + 250]),
            "R7+ (S1-17): DCT: data truncated (JWRN_JPEG_EOF)",
        ),
        ("inline_after_png", inline_png, DCT_FAILED),
        ("dct_soi_smask", soi_smask, DCT_FAILED),
        ("imask_soi", soi_stencil, DCT_FAILED),
        ("mask_loop", mask_loop, FORM_LOOP),
        ("mask_and_own", mask_and_own, FORM_LOOP),
    ];
    for (name, pdf, kind) in cases {
        match run(&pdf, false) {
            Err(error @ Error::NotReady(_)) => {
                let text = error.to_string();
                assert!(text.contains(kind), "{name}: {text}");
            }
            other => panic!(
                "{name}: expected render.not_ready: {:?}",
                other.map(|r| r.repairs)
            ),
        }
    }
    // A form with a filter outside the six names of K6, and a filter array whose first item is one
    // of them (not measured; diff review of S1-102 P1, item 2): the page fails as
    // `pdf.unsupported`.
    for (filter, name) in [
        ("/BrotliDecode", "/BrotliDecode"),
        ("[/XXXDecode /FlateDecode]", "/XXXDecode"),
    ] {
        let form = page(
            "/X1 Do",
            "/XObject << /X1 5 0 R >>",
            vec![form_object(
                &format!("/Filter {filter}"),
                b"0 0 0 1 k 10 10 30 30 re f",
            )],
        );
        match run(&form, false) {
            Err(error) => {
                assert_eq!(error.code(), "pdf.unsupported", "{filter}: {error}");
                assert!(error.to_string().contains(name), "{filter}: {error}");
            }
            Ok(rendered) => panic!("{filter} form: drawn: {:?}", rendered.repairs),
        }
    }
}

// ---- S1-96 P2: image data shorter than its declared size (E1) ----

/// The `/Backdrop` space of `s196_e1_gen.py` (`BACK`).
const E1_BACK: &str = "[/Separation /Backdrop /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 \
                       0 0] /C1 [0 0 0 0.5] /N 1 >>]";
const E1_GRAY: &str = "/Type /XObject /Subtype /Image /Width 12 /Height 6 /ColorSpace /DeviceGray \
                       /BitsPerComponent 8";
const E1_MASK: &str = "/Type /XObject /Subtype /Image /ImageMask true /Width 12 /Height 6";
/// 1-bit rows of 2 bytes (`s196_e1_gen2.py`, `bits`): four whole rows and the first byte of row 4.
const E1_BITS: [u8; 9] = [0xA5, 0xA0, 0x5A, 0x50, 0xC3, 0xC0, 0xFF, 0xF0, 0x00];
const E1_INLINE: &[u8] = b"q 48 0 0 24 4 4 cm BI /W 12 /H 6 /CS /G /BPC 8 ID ";
const E1_SENTINEL: &str = " 0 0 0 1 k 52 0 4 4 re f";
const E1_ROWS: &str = "image: data is less than W·H";
const E1_PAST_EI: &str =
    "inline image without a filter: W·H bytes taken past EI, as Ghostscript does";

/// The 12 × 6 8-bit pattern of `s196_e1_gen.py` (`value`), component `k`.
fn e1_pattern(k: usize) -> Vec<u8> {
    (0..6usize)
        .flat_map(|r| (0..12usize).map(move |c| ((37 + 29 * r + 17 * c + 61 * k) % 256) as u8))
        .collect()
}

/// "half" of `s196_e1_gen.py`: four whole rows and half of row 4 (54 bytes).
fn e1_half() -> Vec<u8> {
    e1_pattern(0)[..54].to_vec()
}

/// PNG Sub predictor rows (RFC 2083 §6.3) of `columns` bytes, bpp 1; a last partial row is
/// encoded over its own bytes, as `png(.., 1)` of `s196_e1_gen.py`.
fn e1_png_sub(data: &[u8], columns: usize) -> Vec<u8> {
    data.chunks(columns)
        .flat_map(|row| {
            std::iter::once(1u8).chain(
                row.iter()
                    .enumerate()
                    .map(|(j, &x)| x.wrapping_sub(if j > 0 { row[j - 1] } else { 0 })),
            )
        })
        .collect()
}

/// The page of `s196_e1_gen.py` (`page`): 56 × 32 pt, the Backdrop fill over it, `mid`, then
/// `body` (by default the image `/Im` at `48 0 0 24 4 4 cm`) and `tail`; objects 5 the Backdrop
/// space, 6 the image, 7… `extra`.
fn e1_page(image: Option<Vec<u8>>, extra: Vec<Vec<u8>>, mid: &str, body: &[u8], tail: &str) -> Pdf {
    let xobject = if image.is_some() {
        " /XObject << /Im 6 0 R >>"
    } else {
        ""
    };
    let mut pdf = Pdf::new("0 0 56 32", "");
    pdf.content = [
        format!("/Bk cs 1 scn 0 0 56 32 re f {mid}").as_bytes(),
        if body.is_empty() {
            b"q 48 0 0 24 4 4 cm /Im Do Q"
        } else {
            body
        },
        tail.as_bytes(),
    ]
    .concat();
    pdf.resources = format!("/ColorSpace << /Bk 5 0 R >>{xobject}");
    pdf.objects = vec![
        E1_BACK.as_bytes().to_vec(),
        image.unwrap_or_else(|| stream("", b"")),
    ];
    pdf.objects.extend(extra);
    pdf
}

/// An unfiltered inline 12 × 6 gray image of `data` after `E1_INLINE`.
fn e1_inline(data: &[u8], after: &[u8]) -> Vec<u8> {
    [E1_INLINE, data, after].concat()
}

/// The value of the plate `name` at (x, y), rows from the top, as the measure gives it (255 = no
/// ink, `tiffsep`).
fn plate(rendered: &Rendered, name: &[u8], x: u32, y: u32) -> u8 {
    let plates = &rendered.plates;
    let at = (y * plates.width + x) as usize;
    let plane = plates
        .planes
        .iter()
        .find(|plane| plane.name.as_bytes() == name)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(name)));
    let ink = match &plane.samples {
        Samples::U8(v) => v[at],
        Samples::U16(v) => (v[at] >> 8) as u8,
    };
    255 - ink
}

/// T3 (brief S1-96 P2). One case per engine route that changes for short image data, rebuilt with
/// the bytes of the generators: drawn without the draft at 72 dpi, `repairs` holds the note of the
/// route, and the Backdrop / Black plates at the probes are those of gs (measures `s196_e1_shapes`,
/// `s196_e1_fill`, `s196_e1_edges`) within 1, 0 and 255 exactly. Catches a route that still
/// refuses or skips, or paints the missing rows: E1 drawn (`g8_half`), the `/Mask` skip
/// (`mask_fl_half_inv`), the `/SMask` skip and alpha 0 in its missing rows (`smask_half`), P
/// through a soft mask (`smask_png_tail`, the corpus shape, no E1 left), U with fill 1
/// (`imask_interp_fl_half_inv`), I resuming after the W·H bytes (`inl_half_resume`) and I to the
/// end of the content, then R (`inl_half_eos`).
#[test]
fn short_image_data_draws_as_gs() {
    type Probe = ((u32, u32), (u8, u8));
    let fl = "/Filter /FlateDecode";
    let zlib = ifpdf_cos::testing::zlib;
    let masked = |key: &str, mask: Vec<u8>| {
        e1_page(
            Some(stream(&format!("{E1_GRAY} {key} 7 0 R"), &e1_pattern(1))),
            vec![mask],
            "",
            b"",
            "",
        )
    };
    let png4 = "/Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 1 /BitsPerComponent 4 \
                /Columns 9 >>";
    let resume = [&b"\nEI"[..], &[b' '; 15], b" Q"].concat();
    let cases: Vec<(&str, Pdf, Vec<Probe>, &str)> = vec![
        (
            "g8_half",
            e1_page(Some(stream(E1_GRAY, &e1_half())), vec![], "", b"", ""),
            vec![
                ((6, 18), (255, 124)),
                ((6, 22), (0, 255)),
                ((6, 26), (0, 255)),
            ],
            E1_ROWS,
        ),
        (
            "mask_fl_half_inv",
            masked(
                "/Mask",
                stream(&format!("{E1_MASK} {fl} /Decode [1 0]"), &zlib(&E1_BITS)),
            ),
            vec![
                ((6, 6), (255, 98)),
                ((6, 18), (255, 185)),
                ((6, 22), (0, 255)),
                ((6, 26), (0, 255)),
            ],
            E1_ROWS,
        ),
        (
            "smask_half",
            masked("/SMask", stream(E1_GRAY, &e1_half())),
            vec![
                ((6, 6), (37, 232)),
                ((6, 18), (124, 221)),
                ((6, 22), (0, 255)),
                ((6, 26), (0, 255)),
            ],
            E1_ROWS,
        ),
        (
            "smask_png_tail",
            masked(
                "/SMask",
                stream(
                    &format!("{E1_GRAY} {png4}"),
                    &zlib(&e1_png_sub(&e1_pattern(0), 5)),
                ),
            ),
            vec![((6, 22), (153, 230)), ((6, 26), (182, 246))],
            "image: incomplete last predictor row",
        ),
        (
            "imask_interp_fl_half_inv",
            e1_page(
                Some(stream(
                    &format!("{E1_MASK} /Interpolate true {fl} /Decode [1 0]"),
                    &zlib(&E1_BITS),
                )),
                vec![],
                "0 0 0 1 k ",
                b"",
                "",
            ),
            vec![
                ((6, 6), (255, 0)),
                ((6, 22), (0, 255)),
                ((38, 22), (255, 0)),
                ((6, 26), (255, 0)),
            ],
            E1_ROWS,
        ),
        (
            "inl_half_resume",
            e1_page(
                None,
                vec![],
                "",
                &e1_inline(&e1_half(), &resume),
                E1_SENTINEL,
            ),
            vec![
                ((38, 22), (255, 73)),
                ((6, 26), (255, 32)),
                ((54, 30), (255, 0)),
            ],
            E1_PAST_EI,
        ),
        (
            "inl_half_eos",
            e1_page(None, vec![], "", &e1_inline(&e1_half(), b"\nEI Q"), ""),
            vec![((6, 18), (255, 124)), ((6, 22), (0, 255))],
            E1_PAST_EI,
        ),
    ];
    for (name, pdf, probes, note) in cases {
        let rendered = run(&pdf, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        for ((x, y), (backdrop, black)) in probes {
            let got = (
                plate(&rendered, b"Backdrop", x, y),
                plate(&rendered, b"Black", x, y),
            );
            let near = |got: u8, want: u8| match want {
                0 | 255 => got == want,
                _ => got.abs_diff(want) <= 1,
            };
            assert!(
                near(got.0, backdrop) && near(got.1, black),
                "{name} ({x},{y}): {got:?}, gs ({backdrop}, {black})"
            );
        }
        let texts = repair_texts(&rendered);
        assert!(
            texts.iter().any(|t| t.starts_with(note)),
            "{name}: {texts:?}"
        );
        if name == "smask_png_tail" {
            assert!(!texts.iter().any(|t| t.contains("(E1)")), "{texts:?}");
        }
    }
}

/// T4 (brief S1-96 P2). The narrowings of short image data, each still `render.not_ready` with its
/// kind: an unfiltered inline image whose first `EI` comes 6 bytes after its W·H bytes ("longer"),
/// the short inline image of `inl_half_resume` with `/L 54` (PDF 2.0, not measured), a JBIG2 image
/// XObject whose `/Height` (12) is above its output (8 rows; JBIG2 and JPX output not measured).
/// Catches a narrowing that does not hold: an unmeasured shape drawn.
#[test]
fn short_image_narrowings_stay_refusals() {
    let resume = [&b"\nEI"[..], &[b' '; 15], b" Q"].concat();
    let longer = e1_inline(&[&e1_pattern(0)[..], b"abcdef"].concat(), b"\nEI Q");
    let with_l = [
        &b"q 48 0 0 24 4 4 cm BI /W 12 /H 6 /CS /G /BPC 8 /L 54 ID "[..],
        &e1_half(),
        &resume,
    ]
    .concat();
    let jbig2 = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-image/tests/fixtures/K22.jb2"),
    )
    .expect("the JBIG2 fixture K22 (32 × 8, no globals)");
    let cases: [(&str, Pdf, &str); 3] = [
        (
            "inl_longer",
            e1_page(None, vec![], "", &longer, ""),
            "length of the data of an inline image without a filter is not W·H",
        ),
        (
            "inl_half_l",
            e1_page(None, vec![], "", &with_l, E1_SENTINEL),
            "length of the data of an inline image without a filter is not W·H",
        ),
        (
            "jbig2_short",
            e1_page(
                Some(stream(
                    "/Type /XObject /Subtype /Image /Width 32 /Height 12 /ColorSpace /DeviceGray \
                     /BitsPerComponent 1 /Filter /JBIG2Decode",
                    &jbig2,
                )),
                vec![],
                "",
                b"",
                "",
            ),
            "data is less than W·H: rows 8 of 12 (E1)",
        ),
    ];
    for (name, pdf, kind) in cases {
        match run(&pdf, false) {
            Err(error @ Error::NotReady(_)) => {
                let text = error.to_string();
                assert!(text.contains(kind), "{name}: {text}");
            }
            other => panic!(
                "{name}: expected render.not_ready: {:?}",
                other.map(|r| r.repairs)
            ),
        }
    }
}
