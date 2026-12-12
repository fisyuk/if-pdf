//! T1 of brief S1-171 P1: the text of every own appearance of D2 equals the twin content that
//! gs 10.08 draws the annotation equal to (measure `s1171_twins`, its generator
//! `docs/tasks/S1-171/method/s1171_twins_gen.py`; the rows below are its page 1 annotation and its
//! page 2 twin, inside the outer `q … Q`), numbers to 1e-6.
use super::{
    OWN_CIRCLE, OWN_FREETEXT, OWN_FREETEXT_DA, OWN_INK, OWN_LINE, OWN_POLYGON, OWN_POLYLINE,
    OWN_RD_ORDER, OWN_SQUARE, OWN_SQUIGGLY, OWN_STRIKEOUT, OWN_TEXT, OWN_UNDERLINE, OWN_WIDGET,
    OwnAppearance, OwnDrawing, OwnFont,
};
use crate::Document;
use ifpdf_cos::{Bytes, Limits};

const READ: &str = "pdf.gs_reading";
const BY: &str = "pdf.by_standard";
const REP: &str = "pdf.gs_repair";

enum Font {
    None,
    Field,
    Named(&'static str),
}

struct Row {
    name: &'static str,
    annot: &'static str,
    twin: &'static str,
    note: Option<(&'static str, &'static str)>,
    font: Font,
}

/// The own appearance of the annotation object `annot` on a 200 × 200 page.
pub(crate) fn own(annot: &str) -> OwnAppearance {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".to_vec(),
        annot.as_bytes().to_vec(),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("the file opens");
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let annotations = page.annotations().expect("the annotations read").value;
    annotations[0].own_appearance(&mut &doc).expect("no error")
}

/// The pieces as the generator writes the twin: each without its outer `q … Q`; a piece at
/// opacity 0.5 starts with `/Ga gs` (the twin's `/CA 0.5 /ca 0.5` state), inside `q … Q` unless
/// it is the last.
fn as_twin(drawing: &OwnDrawing) -> String {
    let count = drawing.pieces.len();
    let mut out = Vec::new();
    for (index, piece) in drawing.pieces.iter().enumerate() {
        let inner = piece
            .text
            .strip_prefix("q ")
            .and_then(|text| text.strip_suffix(" Q"))
            .expect("a piece is inside q … Q");
        match piece.opacity {
            None => out.push(inner.to_string()),
            Some(alpha) => {
                assert_eq!(alpha, 0.5, "the twins are measured at opacity 0.5");
                if index + 1 == count {
                    out.push(format!("/Ga gs {inner}"));
                } else {
                    out.push(format!("q /Ga gs {inner} Q"));
                }
            }
        }
    }
    out.join(" ")
}

/// Whether two content texts are equal token by token, numbers to 1e-6.
fn same(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (
        a.split_whitespace().collect(),
        b.split_whitespace().collect(),
    );
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(x, y)| match (x.parse::<f64>(), y.parse::<f64>()) {
                (Ok(x), Ok(y)) => (x - y).abs() <= 1e-6,
                _ => x == y,
            })
}

const ROWS: &[Row] = &[
    Row {
        name: "sq_c",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_c_gray",
        annot: "<< /Type /Annot /Subtype /Square /C [0.5] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0.5 G 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_c_rgb",
        annot: "<< /Type /Annot /Subtype /Square /C [1 0 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 RG 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic_c",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 40 40 120 120 re f 0 1 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 40 40 120 120 re f",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic_cempty",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 40 40 120 120 re f",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_rd",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /RD [10 5 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 50 45 100 110 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic_rd",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /RD [10 5 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 50 45 100 110 re f 0 1 1 0 K 2 w 51 46 98 108 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_dash",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /BS << /W 2 /S /D /D [6 3] >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w [6 3] 0 d 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_border",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /Border [0 0 3 [4 2]] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w [4 2] 0 d 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ca",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /CA 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 1 1 0 0 k 40 40 120 120 re f 0 1 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_rd_asym",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /RD [10 20 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 50 45 100 95 re S",
        note: Some((BY, OWN_RD_ORDER)),
        font: Font::None,
    },
    Row {
        name: "p0_sq_ca_only",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /ca 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 1 1 0 0 k 40 40 120 120 re f 0 1 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "p0_sq_ca_noic",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /CA 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "ci_c",
        annot: "<< /Type /Annot /Subtype /Circle /C [0 1 1 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 4 w 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c S",
        note: Some((READ, OWN_CIRCLE)),
        font: Font::None,
    },
    Row {
        name: "ci_ic_c",
        annot: "<< /Type /Annot /Subtype /Circle /IC [1 1 0 0] /C [0 1 1 0] /BS << /W 3 >> /Rect [30 60 170 140] /F 4 >>",
        twin: "1 1 0 0 k 30 100 m 30 122.07339 61.371567 140 100 140 c 138.628433 140 170 122.07339 170 100 c 170 77.92661 138.628433 60 100 60 c 61.371567 60 30 77.92661 30 100 c f 0 1 1 0 K 3 w 30 100 m 30 122.07339 61.371567 140 100 140 c 138.628433 140 170 122.07339 170 100 c 170 77.92661 138.628433 60 100 60 c 61.371567 60 30 77.92661 30 100 c S",
        note: Some((READ, OWN_CIRCLE)),
        font: Font::None,
    },
    Row {
        name: "ci_ca",
        annot: "<< /Type /Annot /Subtype /Circle /IC [1 1 0 0] /C [0 1 1 0] /CA 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "q /Ga gs 1 1 0 0 k 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c f Q 0 1 1 0 K 4 w 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c S",
        note: Some((READ, OWN_CIRCLE)),
        font: Font::None,
    },
    Row {
        name: "p0_ci_rd_asym",
        annot: "<< /Type /Annot /Subtype /Circle /C [0 1 1 0] /RD [10 20 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 50 92.5 m 50 118.712151 72.408263 140 100 140 c 127.591737 140 150 118.712151 150 92.5 c 150 66.287849 127.591737 45 100 45 c 72.408263 45 50 66.287849 50 92.5 c S",
        note: Some((BY, OWN_RD_ORDER)),
        font: Font::None,
    },
    Row {
        name: "pg_c",
        annot: "<< /Type /Annot /Subtype /Polygon /Vertices [50 50 150 60 100 150] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 50 50 m 150 60 l 100 150 l h S",
        note: Some((READ, OWN_POLYGON)),
        font: Font::None,
    },
    Row {
        name: "pg_ic_c",
        annot: "<< /Type /Annot /Subtype /Polygon /Vertices [50 50 150 60 100 150] /IC [1 1 0 0] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 50 50 m 150 60 l 100 150 l h f 0 1 1 0 K 3 w 50 50 m 150 60 l 100 150 l h S",
        note: Some((READ, OWN_POLYGON)),
        font: Font::None,
    },
    Row {
        name: "pg_ca",
        annot: "<< /Type /Annot /Subtype /Polygon /Vertices [50 50 150 60 100 150] /IC [1 1 0 0] /C [0 1 1 0] /CA 0.5 /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 1 1 0 0 k 50 50 m 150 60 l 100 150 l h f 0 1 1 0 K 3 w 50 50 m 150 60 l 100 150 l h S",
        note: Some((READ, OWN_POLYGON)),
        font: Font::None,
    },
    Row {
        name: "pl_c",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 40 50 m 100 150 l 160 60 l S",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    Row {
        name: "pl_plain",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 w 40 50 m 100 150 l 160 60 l S",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    Row {
        name: "li_c",
        annot: "<< /Type /Annot /Subtype /Line /L [50 60 150 140] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 50 60 m 150 140 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_plain",
        annot: "<< /Type /Annot /Subtype /Line /L [50 60 150 140] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 w 50 60 m 150 140 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_oa",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/OpenArrow /OpenArrow] /C [0 1 1 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_ca",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /None] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_sq",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/Square /Diamond] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 1 0 0 k -5 -5 10 10 re f -6 -6 12 12 re S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 1 1 0 0 k 0 -5 m 5 0 l 0 5 l -5 0 l h f 0 -6 m 6 0 l 0 6 l -6 0 l h S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_ci",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/Circle /Butt] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 1 0 0 k -5 0 m -5 2.761423 -2.761423 5 0 5 c 2.761423 5 5 2.761423 5 0 c 5 -2.761423 2.761423 -5 0 -5 c -2.761423 -5 -5 -2.761423 -5 0 c f -6 0 m -6 3.313708 -3.313708 6 0 6 c 3.313708 6 6 3.313708 6 0 c 6 -3.313708 3.313708 -6 0 -6 c -3.313708 -6 -6 -3.313708 -6 0 c S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 0 -6 m 0 6 l S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_sl",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/Slash /ROpenArrow] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 0 0 1 0 0 cm 0.866025 -0.5 0.5 0.866025 0 0 cm 0 -6 m 0 6 l S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 1 0 0 1 0 0 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_diag",
        annot: "<< /Type /Annot /Subtype /Line /L [50 60 150 140] /LE [/OpenArrow /Square] /C [0 1 1 0] /BS << /W 3 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w q 1 0 0 1 50 60 cm -0.780869 -0.624695 0.624695 -0.780869 0 0 cm -18 -12 m -2.5 0 l -18 12 l S Q q 1 0 0 1 150 140 cm 0.780869 0.624695 -0.624695 0.780869 0 0 cm 1 1 0 0 k -7.5 -7.5 15 15 re f -9 -9 18 18 re S Q 50 60 m 150 140 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_rca",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/None /RClosedArrow] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 1 0 0 1 0 0 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "p0_li_rca",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/RClosedArrow /None] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 0 0 1 0 0 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "p0_li_nol",
        annot: "<< /Type /Annot /Subtype /Line /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 0 0 m 1 1 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "ink_c",
        annot: "<< /Type /Annot /Subtype /Ink /InkList [[40 50 80 150 120 60 160 140]] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 1 w 1 J 1 j 40 50 m 80 150 l 120 60 l 160 140 l S",
        note: Some((READ, OWN_INK)),
        font: Font::None,
    },
    Row {
        name: "ink_two",
        annot: "<< /Type /Annot /Subtype /Ink /InkList [[40 50 80 150] [120 60 160 140]] /C [0 1 1 0] /BS << /W 5 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 1 w 1 J 1 j 40 50 m 80 150 l S 120 60 m 160 140 l S",
        note: Some((READ, OWN_INK)),
        font: Font::None,
    },
    Row {
        name: "p0_ink_ca",
        annot: "<< /Type /Annot /Subtype /Ink /InkList [[40 50 80 150 120 60 160 140]] /C [0 1 1 0] /CA 0.5 /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 1 w 1 J 1 j 40 50 m 80 150 l 120 60 l 160 140 l S",
        note: Some((READ, OWN_INK)),
        font: Font::None,
    },
    Row {
        name: "ul_c",
        annot: "<< /Type /Annot /Subtype /Underline /QuadPoints [50 120 150 120 50 80 150 80] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2.5 w 50 85.714286 m 150 85.714286 l S",
        note: Some((READ, OWN_UNDERLINE)),
        font: Font::None,
    },
    Row {
        name: "ul_ccw",
        annot: "<< /Type /Annot /Subtype /Underline /QuadPoints [50 80 150 80 150 120 50 120] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 6.731456 w 64.285714 85.714286 m 164.285714 85.714286 l S",
        note: Some((READ, OWN_UNDERLINE)),
        font: Font::None,
    },
    Row {
        name: "so_c",
        annot: "<< /Type /Annot /Subtype /StrikeOut /QuadPoints [50 120 150 120 50 80 150 80] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2.5 w 50 97.142857 m 150 97.142857 l S",
        note: Some((READ, OWN_STRIKEOUT)),
        font: Font::None,
    },
    Row {
        name: "sg_c",
        annot: "<< /Type /Annot /Subtype /Squiggly /QuadPoints [50 120 150 120 50 80 150 80] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "150 80 m 50 80 l 50 120 l 150 120 l h W n 0 1 1 0 K 1 0 0 0.555556 50 81.269841 cm 1 w 1 J 1 j 0 0 m 5 10 l 10 0 l 15 10 l 20 0 l 25 10 l 30 0 l 35 10 l 40 0 l 45 10 l 50 0 l 55 10 l 60 0 l 65 10 l 70 0 l 75 10 l 80 0 l 85 10 l 90 0 l 95 10 l 100 0 l 105 10 l 110 0 l 115 10 l 120 0 l S",
        note: Some((READ, OWN_SQUIGGLY)),
        font: Font::None,
    },
    Row {
        name: "tx_icon",
        annot: "<< /Type /Annot /Subtype /Text /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 1 40.5 141.5 cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        note: Some((READ, OWN_TEXT)),
        font: Font::None,
    },
    Row {
        name: "tx_c_name",
        annot: "<< /Type /Annot /Subtype /Text /C [1 0 0] /Name /Comment /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 1 40.5 141.5 cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        note: Some((READ, OWN_TEXT)),
        font: Font::None,
    },
    Row {
        name: "tx_zero",
        annot: "<< /Type /Annot /Subtype /Text /Border [0 0 0] /Rect [50 110 50 110] /F 4 >>",
        twin: "1 0 0 1 50.5 91.5 cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        note: None,
        font: Font::None,
    },
    Row {
        name: "wd_btn",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /MK << /BG [0 0 1 0] /BC [1 0 0 0] >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 0 1 0 k 40 40 120 120 re f 1 0 0 0 K 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::None,
    },
    Row {
        name: "wd_sig_bs",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Sig /T (s) /MK << /BC [0 1 0 0] >> /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 0 0 K 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::None,
    },
    Row {
        name: "wd_tx_nov",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Tx /T (t) /MK << /BG [0.75] >> /DA (/Helv 0 Tf 0 g) /Rect [40 40 160 160] /F 4 >>",
        twin: "0.75 g 40 40 120 120 re f",
        note: Some((READ, OWN_WIDGET)),
        font: Font::Field,
    },
    Row {
        name: "wd_btn_rgb",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /MK << /BG [1 1 0] /BC [0 0 1] >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 rg 40 40 120 120 re f 0 0 1 RG 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::None,
    },
    Row {
        name: "p0_wd_ch",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Ch /T (c) /MK << /BG [0.75] /BC [1 0 0 0] >> /DA (/Helv 0 Tf 0 g) /Rect [40 40 160 160] /F 4 >>",
        twin: "0.75 g 40 40 120 120 re f 1 0 0 0 K 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::Field,
    },
    Row {
        name: "ft_da_bad",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (Some Text) /Border [0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "",
        note: Some((REP, OWN_FREETEXT_DA)),
        font: Font::None,
    },
    Row {
        name: "ft_da_bad_c",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (Some Text) /Border [0 0 0] /C [1 0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 0 k 40 40 120 120 re f",
        note: Some((REP, OWN_FREETEXT_DA)),
        font: Font::None,
    },
    Row {
        name: "ft_da_bad_b1",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (Some Text) /Rect [40 40 160 160] /F 4 >>",
        twin: "1 w 40.5 40.5 119 119 re S",
        note: Some((REP, OWN_FREETEXT_DA)),
        font: Font::None,
    },
    Row {
        name: "ft_da_ok_b0c",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 0 k) /Border [0 0 0] /C [1 0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 0 k 40 40 120 120 re f",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::Named("Helv"),
    },
    Row {
        name: "p0_ft_noda",
        annot: "<< /Type /Annot /Subtype /FreeText /C [1 0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 0 k 40 40 120 120 re f 1 w 40.5 40.5 119 119 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
];

#[test]
fn own_appearance_is_the_twin_content() {
    for row in ROWS {
        let OwnAppearance::Drawn(drawing) = own(row.annot) else {
            panic!("{}: drawn", row.name);
        };
        let text = as_twin(&drawing);
        assert!(
            same(&text, row.twin),
            "{}:\n  {text}\n  {}",
            row.name,
            row.twin
        );
        let note = drawing.note.map(|note| (note.code, note.text));
        assert_eq!(note, row.note, "{}: the note", row.name);
        let font = match &row.font {
            Font::None => None,
            Font::Field => Some(OwnFont {
                name: None,
                missing: super::OWN_WIDGET_FONT,
            }),
            Font::Named(name) => Some(OwnFont {
                name: Some(name.as_bytes().to_vec()),
                missing: super::OWN_FREETEXT_FONT,
            }),
        };
        assert_eq!(drawing.font, font, "{}: the font", row.name);
    }
}

/// The shapes left *not drawn here* (brief S1-171, D2 (b), (d); P2): `hl_c`, `sq_c2` and
/// `p0_pl_le` of measure `s1171_twins` (gs differs from the twin or is not described), `/BE`,
/// `/Path`, `/MK /R` not 0, `FreeText` with `/Contents` or with a `/DA` colour and a border.
#[test]
fn own_appearance_leaves_the_unmeasured_shapes() {
    for (name, body) in [
        (
            "hl_c",
            "/Subtype /Highlight /QuadPoints [50 120 150 120 50 80 150 80] /C [0 0 1 0]",
        ),
        (
            "sq_c2",
            "/Subtype /Square /IC [1 1 0 0] /C [1 0] /BS << /W 4 >>",
        ),
        (
            "p0_pl_le",
            "/Subtype /PolyLine /Vertices [40 50 100 150 160 60] /LE [/ClosedArrow /OpenArrow] /C [0 1 1 0] /IC [1 1 0 0] /BS << /W 2 >>",
        ),
        ("be", "/Subtype /Square /C [0 1 1 0] /BE << /S /C /I 1 >>"),
        (
            "path",
            "/Subtype /Polygon /Path [[50 50] [150 60] [100 150]] /C [0 1 1 0]",
        ),
        (
            "mk_r",
            "/Subtype /Widget /FT /Btn /T (b) /MK << /BG [0 0 1 0] /R 90 >>",
        ),
        (
            "ft_contents",
            "/Subtype /FreeText /DA (/Helv 12 Tf 0 g) /C [1 0 0 0] /Contents (x)",
        ),
        (
            "ft_da_color",
            "/Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 rg) /Border [0 0 1]",
        ),
    ] {
        let annot = format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
        assert_eq!(own(&annot), OwnAppearance::Other, "{name}");
    }
}
