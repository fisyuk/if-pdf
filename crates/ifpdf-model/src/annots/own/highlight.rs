//! `Highlight` without `/AP` (S1-171 P2, E10; `docs/research/29` §1.6.9; `design.md`, "Content by
//! subtype (P2)"): one grouped piece per quadrilateral, its contour two arcs cut at every multiple
//! of 90°.
use ifpdf_cos::Error;

use super::{Key, OwnDrawing, OwnKind, OwnPiece, Paint, Reader, Resolve, Text, numbers_of};

/// The arc from `a` to `b` clockwise along the circle of `docs/research/29` §1.6.9, one `c` per
/// piece; every point written or used is added to `points`. `None`: `a` and `b` coincide.
fn arc(text: &mut Text, a: [f64; 2], b: [f64; 2], points: &mut Vec<[f64; 2]>) -> Option<()> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = libm::hypot(dx, dy);
    if length == 0.0 || !length.is_finite() {
        return None;
    }
    let (cx, cy) = (
        (a[0] + b[0]) / 2.0 + 15.0 / 16.0 * dy,
        (a[1] + b[1]) / 2.0 - 15.0 / 16.0 * dx,
    );
    let r = 17.0 * length / 16.0;
    let mut a1 = libm::atan2(a[1] - cy, a[0] - cx).to_degrees();
    let mut a2 = libm::atan2(b[1] - cy, b[0] - cx).to_degrees();
    while a1 < a2 {
        a2 -= 360.0;
    }
    while a2 < 0.0 {
        a1 += 360.0;
        a2 += 360.0;
    }
    let mut cuts = Vec::new();
    let mut start = a1;
    let first = (a1 / 90.0).floor() * 90.0;
    if first != a1 {
        if first < a2 {
            cuts.push((a1, a2));
            start = a2;
        } else {
            cuts.push((a1, first));
            start = first;
        }
    }
    while start - 90.0 >= a2 {
        cuts.push((start, start - 90.0));
        start -= 90.0;
    }
    if start > a2 {
        cuts.push((start, a2));
    }
    for (s, e) in cuts {
        let k = 4.0 / 3.0 * libm::tan((s - e).to_radians() / 4.0) * r;
        let (sr, er) = (s.to_radians(), e.to_radians());
        let (ss, sc, es, ec) = (libm::sin(sr), libm::cos(sr), libm::sin(er), libm::cos(er));
        let p0 = [cx + r * sc, cy + r * ss];
        let p3 = [cx + r * ec, cy + r * es];
        let p1 = [p0[0] + k * ss, p0[1] - k * sc];
        let p2 = [p3[0] - k * es, p3[1] + k * ec];
        text.nums(&[p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]])
            .op("c");
        points.extend([p0, p1, p2, p3]);
    }
    Some(())
}

impl Reader<'_> {
    /// `Highlight`: per group of 8 numbers of `/QuadPoints` (the rest dropped), Q₀…Q₃ in array
    /// order, the contour `Q₁ m`, the arc Q₁ → Q₃, `Q₂ l`, the arc Q₂ → Q₀, `h`, filled with `/C`
    /// inside a group whose bbox holds every point, widened by 1 and rounded out. `/CA`, `/ca`
    /// are not read (A27b); no `/C` or `/C []`: nothing to draw.
    pub(super) fn highlight(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        if self.value.key(b"RD").is_some() {
            return Ok(None);
        }
        let color = match self.paint(reads, b"C")? {
            Some(Paint::Set(color)) => Some(color),
            Some(Paint::Not) => None,
            Some(Paint::Wrong) => return Ok(self.halted(Vec::new(), b"C")),
            None => return Ok(None),
        };
        let Key::Found(found) = self.key(reads, b"QuadPoints")? else {
            return Ok(None);
        };
        let Some(numbers) = numbers_of(reads, &found)?
            .filter(|numbers| numbers.len() >= 8 && numbers.iter().all(|n| n.is_finite()))
        else {
            return Ok(None);
        };
        let Some(color) = color else {
            self.empty.set(true);
            return Ok(Some(OwnDrawing {
                pieces: Vec::new(),
                note: None,
                font: None,
            }));
        };
        let mut pieces = Vec::new();
        for &[x0, y0, x1, y1, x2, y2, x3, y3] in numbers.as_chunks::<8>().0 {
            let (q0, q1, q2, q3) = ([x0, y0], [x1, y1], [x2, y2], [x3, y3]);
            let mut text = Text::default();
            let mut points = vec![q0, q1, q2, q3];
            text.color(&color, false).nums(&q1).op("m");
            if arc(&mut text, q1, q3, &mut points).is_none() {
                return Ok(None);
            }
            text.nums(&q2).op("l");
            if arc(&mut text, q2, q0, &mut points).is_none() {
                return Ok(None);
            }
            text.op("h f");
            let bbox = points.iter().fold(
                [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ],
                |[l, b, r, t], [x, y]| [l.min(*x), b.min(*y), r.max(*x), t.max(*y)],
            );
            let bbox = [
                bbox[0].floor() - 1.0,
                bbox[1].floor() - 1.0,
                bbox[2].ceil() + 1.0,
                bbox[3].ceil() + 1.0,
            ];
            if let Some(piece) = text.piece(None) {
                pieces.push(OwnPiece {
                    kind: OwnKind::Group {
                        bbox,
                        multiply: !pieces.is_empty(),
                    },
                    ..piece
                });
            }
        }
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }
}
