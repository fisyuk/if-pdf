//! S1-96 P1 (DECISIONS 2026-12-09, "S1-96, R2"): the gs repair kinds measured equal to gs 10.08
//! on synthetics are drawn as gs draws them, by default, with the warning `pdf.gs_repair` in
//! `Rendered::repairs`; any other kind fails the page without the draft option and the refusal
//! names it (QUEUE line 1032). The cases are rebuilt from the measures `s196_repair_kinds` and
//! `s196_review_dct` (`docs/tasks/S1-96/method/`); the expected probes are the gs column there.

mod common;

use common::{Pdf, gs_options, open, stream};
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

/// The content texts of the kinds (the note texts the engine writes).
const CS_TOO_FEW: &str = "too few operands for cs: operator skipped";
const CS_TYPE: &str = "invalid operand type for cs: operator skipped";
const TJ_SIZE0: &str = "Tj with font size 0 or Tz 0: skipped";
const FORM_LOOP: &str = "form loop: repeated Do skipped";
const ANNOT_ZERO: &str = "annotation /Rect of zero width or height: gs writes 'Annotation has a \
                          scale factor of zero and was ignored' and draws the appearance without \
                          scaling";
const DCT_FAILED: &str = "image: DCT: stream did not decompress";
const XXX_DRAWN: &str = "image: filter /XXXDecode: Ghostscript does not draw the image";

fn jpeg() -> Vec<u8> {
    let hex: String = JPEG.concat();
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

/// T1. A refusing kind (`cs` without operands) and a drawn one (a form `Do` of itself) on one
/// page: without the draft the refusal names the `cs` kind and not the form loop; in the draft the
/// 'Ilya' entry of `skipped` has the same kind and `repairs` both notes. Catches the kind dropped
/// on the refusal before the pass or in the draft (QUEUE line 1032), or a drawn kind named as a
/// refusal cause.
#[test]
fn refusal_names_the_refusing_kind_only() {
    let pdf = form_loop("cs");
    match run(&pdf, false) {
        Err(Error::NotReady(missing)) => {
            let ilya = missing.iter().find(|m| m.task == "Ilya").expect("Ilya");
            assert_eq!(ilya.kinds, [CS_TOO_FEW], "{missing:?}");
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
    assert_eq!(ilya.kinds, [CS_TOO_FEW]);
    let texts = repair_texts(&rendered);
    assert!(
        texts.contains(&CS_TOO_FEW) && texts.contains(&FORM_LOOP),
        "{texts:?}"
    );
}

/// T4. The six drawn kinds, one case each (`cs_number`, `tj_size0_tc`, `form_loop`,
/// `annot_zero_w`, `dct_png`, `xxx_image` of `s196_repair_kinds`): without the draft the page is
/// drawn, the probes are those of gs there, and `repairs` names the kind. Catches a site that still
/// refuses (each kind is its own site) or a drawn route that loses the warning.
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
    let cases: [(&str, Pdf, [[u8; 4]; 4], &str); 6] = [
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
        (
            "tj_size0_tc",
            type3("BT 0 0 0 1 k /F 0 Tf 20 Tc 10 10 Td (oo) Tj /F 36 Tf 0 Tc (o) Tj ET"),
            [K, K, NONE, NONE],
            TJ_SIZE0,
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
}

/// T5. One case per narrowing, each still `render.not_ready` naming its kind: another operator
/// with an invalid operand type, `TJ` at size 0, a JPEG after one `00` byte (gs draws it), the
/// filter `/BrotliDecode`, `/XXXDecode` on an `/SMask`, a soft mask group running `Do` on its own
/// form; a form cycle through another form and `Tj` at size 0 with a Type 1 font (the corpus
/// shapes of measure `s196_corpus_boxes`). Catches a narrowing that does not hold: an unmeasured
/// kind drawn (four-case rule).
#[test]
fn narrowings_stay_refusals() {
    let mut lead = vec![0u8];
    lead.extend(jpeg());
    let gray = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let mut smasked = image("/SMask 6 0 R", b"\x10\x80\xc0\xff");
    smasked.objects.push(stream(
        &format!("{gray} /Filter /XXXDecode"),
        b"\x10\x80\xc0\xff",
    ));
    let mut masked = image("/Mask 6 0 R", b"\x10\x80\xc0\xff");
    masked.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /Filter /XXXDecode",
        b"\x40\x80",
    ));
    let stencil = page(
        "q 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /Filter /XXXDecode",
            b"\x40\x80",
        )],
    );
    let inline = page(
        "q 40 0 0 40 30 50 cm BI /W 2 /H 2 /CS /G /BPC 8 /F /XXXDecode ID 1234 EI Q",
        "",
        Vec::new(),
    );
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
    let form = |content: &[u8], other: u32| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << \
                 /X{other} {} 0 R >> >>",
                other + 4
            ),
            content,
        )
    };
    let form_cycle = page(
        "0 0 0 1 k /X1 Do",
        "/XObject << /X1 5 0 R >>",
        vec![
            form(b"10 10 20 20 re f /X2 Do", 2),
            form(b"40 40 20 20 re f /X1 Do", 1),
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
    let tj_type1 = page(
        "BT 0 0 0 1 k /H 0 Tf 10 10 Td (o) Tj ET",
        "/Font << /H 5 0 R >>",
        vec![b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()],
    );
    let cases: [(&str, Pdf, &str); 12] = [
        (
            "re",
            page("/A 10 10 10 re f", "", Vec::new()),
            "invalid operand type for re: operator skipped",
        ),
        (
            "TJ",
            type3("BT 0 0 0 1 k /F 0 Tf 10 10 Td [(o)] TJ ET"),
            "TJ with font size 0 or Tz 0: skipped",
        ),
        ("dct_lead00", image("/Filter /DCTDecode", &lead), DCT_FAILED),
        (
            "brotli",
            image("/Filter /BrotliDecode", b"\x10\x80\xc0\xff"),
            "R7+ (S1-17): filter /BrotliDecode",
        ),
        ("smask_xxx", smasked, "R7+ (S1-17): filter /XXXDecode"),
        ("mask_xxx", masked, "R7+ (S1-17): filter /XXXDecode"),
        ("inline_xxx", inline, "R7+ (S1-17): filter /XXXDecode"),
        ("stencil_xxx", stencil, "R7+ (S1-17): filter /XXXDecode"),
        ("mask_loop", mask_loop, FORM_LOOP),
        ("form_cycle", form_cycle, FORM_LOOP),
        ("mask_and_own", mask_and_own, FORM_LOOP),
        ("tj_type1", tj_type1, TJ_SIZE0),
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
