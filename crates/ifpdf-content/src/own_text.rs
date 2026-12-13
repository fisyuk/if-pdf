//! The text of own appearances (S1-171 P2, `docs/tasks/S1-171/design.md` "Text piece: model →
//! run"): the glyphs of the marked-box query.
use crate::font::{Glyph, GlyphGs};

/// The resolution of the space in which the height h of "Hy" and the width W of a caption are
/// measured: 720 dpi with no page matrix (`docs/research/29` §1.6.17).
pub const MARK_DPI: f64 = 720.0;

/// The glyphs of a [`crate::Sink::marked`] query: the one-byte codes `codes` of a simple font
/// shown at `size` with the horizontal scaling `tz` (percent) from the origin of the space of
/// [`MARK_DPI`], the y axis down; `widths` the width of each code in thousandths of the text
/// unit, as `/Widths`. The gs chain as the interpreter keeps it (`research/25` §3, §10): the show
/// matrix in `f32`, each origin `round½↑(v·256)` of the current point, each advance truncated to
/// 24.8.
pub fn marking_glyphs(codes: &[u8], widths: &[f64], size: f64, tz: f64) -> Vec<Glyph> {
    let scale = MARK_DPI / 72.0;
    let matrix = [
        (size * tz / 100.0 * scale) as f32,
        0.0,
        0.0,
        (-size * scale) as f32,
        0.0,
        0.0,
    ];
    let xx = f64::from(matrix[0]);
    let mut point = 0.0f64;
    let mut glyphs = Vec::with_capacity(codes.len());
    for (&code, &width) in codes.iter().zip(widths) {
        glyphs.push(Glyph {
            code: u32::from(code),
            raw: u64::from(code),
            len: 1,
            width: Some(width),
            matrix: None,
            gs: Some(GlyphGs {
                origin: [(point * 256.0 + 0.5).floor() as i64, 0],
                matrix,
            }),
        });
        point += (width / 1000.0 * xx * 256.0).trunc() / 256.0;
    }
    glyphs
}

/// A number of a text piece as gs prints it, 6 significant digits (`%g`); a value whose `%g`
/// form has an exponent is written as its rounding in plain decimal (brief S1-171 P2 step 0,
/// outcome (a): gs draws it at the value).
pub fn own_number(value: f64) -> String {
    if value == 0.0 || !value.is_finite() {
        return "0".into();
    }
    let rounded = format!("{value:.5e}");
    let (mantissa, exponent) = rounded.rsplit_once('e').unwrap_or((&rounded, "0"));
    let exponent: i64 = exponent.parse().unwrap_or_default();
    if exponent > 5 {
        // Above 10^6 the 6 digits of the mantissa, then zeros up to the units.
        let mut text: String = mantissa.chars().filter(|c| *c != '.').collect();
        text.push_str(&"0".repeat(usize::try_from(exponent - 5).unwrap_or_default()));
        return text;
    }
    let decimals = usize::try_from(5 - exponent).unwrap_or_default();
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').into();
    }
    if text == "-0" { "0".into() } else { text }
}

/// The hexadecimal string of `bytes`.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len() + 2);
    text.push('<');
    for byte in bytes {
        text.push_str(&format!("{byte:02X}"));
    }
    text.push('>');
    text
}

/// The lines of a formatted text (`design.md`, "Text piece: model → run"): bytes one by one; CR
/// or LF on an empty line writes a break with no character at once, else ends the line; a byte
/// whose advance takes x beyond `width` starts a new line unless it is the first of its line.
pub fn formatted_lines(bytes: &[u8], width: f64, advance: &dyn Fn(u8) -> f64) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut x = 0.0;
    for &byte in bytes {
        if matches!(byte, b'\r' | b'\n') {
            lines.push(std::mem::take(&mut line));
            x = 0.0;
            continue;
        }
        let step = advance(byte);
        if x + step > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            x = 0.0;
        }
        line.push(byte);
        x += step;
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The content text of a text piece (`design.md`, "Text piece: model → run", step 5): `h` the
/// height of "Hy" and `marked` the width W of the line's marked box (a caption), both from
/// [`crate::Sink::marked`]; `advance` the advance of one byte in text space, its size, `Tc`, `Tw`
/// and `Tz` applied. The text has no `Tf`: the run sets the piece's font and size in its initial
/// state, so that no resource name of the page is involved.
pub fn own_text_content(
    text: &ifpdf_model::OwnText,
    h: f64,
    marked: f64,
    advance: &dyn Fn(u8) -> f64,
) -> String {
    use ifpdf_model::OwnLayout;
    let n = own_number;
    let mut out = format!("q {}", text.prefix);
    let color = |out: &mut String, color: &[f64]| {
        for part in color {
            out.push_str(&n(*part));
            out.push(' ');
        }
        out.push_str(match color.len() {
            1 => "g ",
            3 => "rg ",
            _ => "k ",
        });
    };
    let font = "BT ";
    let width = |bytes: &[u8]| bytes.iter().map(|byte| advance(*byte)).sum::<f64>();
    if let OwnLayout::Caption { y } = text.layout {
        let x = 95.0 - marked / 2.0;
        out.push_str("0.75 g ");
        out.push_str(&format!(
            "{font}{} {} Td {} Tj ET ",
            n(x + 1.0),
            n(y - 1.0),
            hex(&text.bytes)
        ));
        if let Some(fill) = &text.color {
            color(&mut out, fill);
        }
        out.push_str(&format!(
            "{font}{} {} Td {} Tj ET Q",
            n(x),
            n(y),
            hex(&text.bytes)
        ));
        return out;
    }
    if let Some(fill) = &text.color {
        color(&mut out, fill);
    }
    for (value, op) in &text.state {
        out.push_str(&format!("{} {op} ", n(*value)));
    }
    out.push_str(font);
    match &text.layout {
        OwnLayout::Line { field, centred } => {
            let [x0, y0, x1, y1] = *field;
            let x = if *centred {
                x0 + (x1 - x0 - width(&text.bytes)) / 2.0
            } else {
                x0 + 2.0
            };
            let y = y0 + (y1 - y0 - h) / 2.0 + (h + 6.0) / 10.0;
            out.push_str(&format!("{} {} Td {} Tj ", n(x), n(y), hex(&text.bytes)));
        }
        OwnLayout::Right { field } => {
            let [_, y0, x1, y1] = *field;
            let x = x1 - 2.0 - width(&text.bytes);
            let y = y0 + (y1 - y0 - h) / 2.0 + (h + 6.0) / 10.0;
            out.push_str(&format!("{} {} Td {} Tj ", n(x), n(y), hex(&text.bytes)));
        }
        OwnLayout::Title { x0, width: full, y } => {
            let x = x0 + (full - width(&text.bytes)) / 2.0;
            out.push_str(&format!("{} {} Td {} Tj ", n(x), n(*y), hex(&text.bytes)));
        }
        OwnLayout::Formatted { field } => {
            let [x0, _, x1, y1] = *field;
            let lines = formatted_lines(&text.bytes, x1 - x0, advance);
            for (index, line) in lines.iter().enumerate() {
                if index == 0 {
                    out.push_str(&format!("{} {} Td ", n(x0), n(y1 - h)));
                } else {
                    out.push_str(&format!("0 {} Td ", n(-h)));
                }
                out.push_str(&hex(line));
                out.push_str(" Tj ");
            }
        }
        OwnLayout::Caption { .. } => {}
    }
    out.push_str("ET Q");
    out
}

/// T3 of brief S1-171 P2: the layout with given h and advances, no font.
#[cfg(test)]
mod tests {
    use super::{formatted_lines, own_number, own_text_content};
    use ifpdf_model::{OwnLayout, OwnText, OwnTextFont};

    fn piece(layout: OwnLayout, bytes: &[u8]) -> OwnText {
        OwnText {
            font: OwnTextFont::Named("Helvetica"),
            size: 12.0,
            color: None,
            state: Vec::new(),
            prefix: String::new(),
            layout,
            bytes: bytes.to_vec(),
        }
    }

    /// A53: CR or LF ends a line, on an empty line it is a break of its own (CR LF counted
    /// twice), a leading CR starts one line lower; the wrap keeps the first byte of a line
    /// whatever its advance.
    #[test]
    fn lines_break_as_gs_breaks_them() {
        let six = |_: u8| 6.0;
        let lines = |bytes: &[u8], width: f64| formatted_lines(bytes, width, &six);
        assert_eq!(lines(b"A\rB", 100.0), [b"A".to_vec(), b"B".to_vec()]);
        assert_eq!(
            lines(b"AB\r\nC", 100.0),
            [b"AB".to_vec(), vec![], b"C".to_vec()]
        );
        assert_eq!(
            lines(b"\rAB\r\nC", 100.0),
            [vec![], b"AB".to_vec(), vec![], b"C".to_vec()]
        );
        // Five bytes of 6 fit in 30, the sixth starts a line; a byte wider than the field is
        // still placed.
        assert_eq!(
            lines(b"Hello world\rX", 30.0),
            [
                b"Hello".to_vec(),
                b" worl".to_vec(),
                b"d".to_vec(),
                b"X".to_vec()
            ]
        );
        assert_eq!(lines(b"AB", 1.0), [b"A".to_vec(), b"B".to_vec()]);
    }

    /// The widget y and the `/Q 1` x of `t_wd12_q1` (96.28, 77.3271 with h 10.8 and the advance
    /// 45.345703125 = 7,739/2,048 · 12), the `Popup` title x (93.7488 = 40 + (120 −
    /// 2,845/2,048 · 9)/2), the formatted first baseline y₁ − h and line step h.
    #[test]
    fn positions_are_the_gauge_positions() {
        let line = piece(
            OwnLayout::Line {
                field: [40.0, 40.0, 160.0, 160.0],
                centred: true,
            },
            b"Hello Hy",
        );
        let per = 45.345_703_125 / 8.0;
        let text = own_text_content(&line, 10.8, 0.0, &|_| per);
        assert!(text.contains(" 77.3271 96.28 Td "), "{text}");
        let title = piece(
            OwnLayout::Title {
                x0: 40.0,
                width: 120.0,
                y: 149.0,
            },
            b"Me",
        );
        let text = own_text_content(&title, 8.1, 0.0, &|_| 2845.0 / 2048.0 * 9.0 / 2.0);
        assert!(text.contains(" 93.7488 149 Td <4D65> Tj "), "{text}");
        let formatted = piece(
            OwnLayout::Formatted {
                field: [42.0, 42.0, 158.0, 158.0],
            },
            b"Hy\rAB",
        );
        let text = own_text_content(&formatted, 10.8, 0.0, &|_| 6.0);
        assert_eq!(text, "q BT 42 147.2 Td <4879> Tj 0 -10.8 Td <4142> Tj ET Q");
    }

    /// `%g` with 6 significant digits; a value whose `%g` form has an exponent in plain decimal
    /// (step 0, outcome (a)).
    #[test]
    fn numbers_are_the_g_form() {
        for (value, text) in [
            (77.327_148_437_5, "77.3271"),
            (96.28, "96.28"),
            (-10.8, "-10.8"),
            (3e-5, "0.00003"),
            (0.000_099_999_9, "0.0000999999"),
            (1_000_000.0, "1000000"),
            (999_999.5, "1000000"),
            (1_000_037.327_1, "1000040"),
            (0.0, "0"),
        ] {
            assert_eq!(own_number(value), text, "{value}");
        }
    }
}
