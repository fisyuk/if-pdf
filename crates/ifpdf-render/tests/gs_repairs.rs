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
