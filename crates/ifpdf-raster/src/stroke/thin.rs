//! Тонкий отрезок (§4.2) и точка тонкой линии (§4.3): ровно один пиксель на строку или
//! столбец по правилу центра, целочисленно; точная абсцисса — в `i128` (бриф Р6).

use super::geom::P;
use crate::region::{PixelRect, Runs};

/// ⌈a/b⌉ при b > 0.
fn ceil_div(a: i128, b: i128) -> i128 {
    -((-a).div_euclid(b))
}

/// Пиксели тонкого отрезка `a → b` (`fixed`) внутри рамки `bounds`: `(строка, столбец)`.
/// Тело перебирается только по строкам или столбцам рамки, поэтому работа не больше её
/// стороны.
pub(crate) fn pixels(a: P, b: P, bounds: &PixelRect, out: &mut Vec<(i64, i64)>) {
    let inside = |c: i64, r: i64| {
        c >= i64::from(bounds.x0)
            && c < i64::from(bounds.x1)
            && r >= i64::from(bounds.y0)
            && r < i64::from(bounds.y1)
    };
    let mut put = |c: i64, r: i64| {
        if inside(c, r) {
            out.push((r, c));
        }
    };
    // Оси переставляются так, что «главная» — та, по которой отрезок длиннее (или
    // равный): почти вертикальный — главная y.
    let vertical = (b.0 - a.0).abs() <= (b.1 - a.1).abs();
    let swap = |p: P| if vertical { p } else { (p.1, p.0) };
    // (поперечная, главная) → пиксель (столбец, строка).
    let mut paint = |t: i64, m: i64| {
        if vertical { put(t, m) } else { put(m, t) }
    };
    let (mut p0, mut p1) = (swap(a), swap(b));
    if p0.1 > p1.1 {
        std::mem::swap(&mut p0, &mut p1);
    }
    let ((x0, y0), (x1, y1)) = (p0, p1);
    let (dx, dy) = (x1 - x0, y1 - y0);
    // Добавочный пиксель на конце P1: центр за концом не дальше 0,5 в норме L1.
    let f1 = y1 & 255;
    if dx == 0 {
        if f1 < 128 {
            paint(x1 >> 8, y1 >> 8);
        }
    } else if f1 < 128 && (128 - f1) + ((x1 & !255) + 128 - x1).abs() <= 128 {
        paint(x1 >> 8, y1 >> 8);
    }
    // На начале P0.
    let f0 = y0 & 255;
    if dx == 0 {
        if f0 > 128 {
            paint(x0 >> 8, y0 >> 8);
        }
    } else if f0 > 128 && (f0 - 128) + ((x0 & !255) + 128 - x0).abs() <= 128 {
        paint(x0 >> 8, y0 >> 8);
    }
    // Тело: строки с центром в [y0, y1) — внутри рамки.
    let (lo, hi) = if vertical {
        (bounds.y0, bounds.y1)
    } else {
        (bounds.x0, bounds.x1)
    };
    let r0 = ceil_div(i128::from(y0) - 128, 256).max(i128::from(lo));
    let r1 = (ceil_div(i128::from(y1) - 128, 256) - 1).min(i128::from(hi) - 1);
    if r0 > r1 {
        return;
    }
    let (r0, r1) = (r0 as i64, r1 as i64);
    if x0 >> 8 == x1 >> 8 {
        for r in r0..=r1 {
            paint(x0 >> 8, r);
        }
    } else {
        let (x0, y0, dx, dy) = (
            i128::from(x0),
            i128::from(y0),
            i128::from(dx),
            i128::from(dy),
        );
        for r in r0..=r1 {
            // Пиксель ⌈X + 1/256⌉ − 1, X — точная абсцисса на высоте r + ½.
            let yc = 256 * i128::from(r) + 128;
            let num = x0 * dy + dx * (yc - y0) + dy;
            let t = ceil_div(num, 256 * dy) - 1;
            paint(
                t.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
                r,
            );
        }
    }
}

/// Число пикселей тела отрезка внутри рамки и два добавочных — до рисования (Р14).
pub(crate) fn estimate(a: P, b: P, bounds: &PixelRect) -> u64 {
    let vertical = (b.0 - a.0).abs() <= (b.1 - a.1).abs();
    let (m0, m1, lo, hi) = if vertical {
        (a.1.min(b.1), a.1.max(b.1), bounds.y0, bounds.y1)
    } else {
        (a.0.min(b.0), a.0.max(b.0), bounds.x0, bounds.x1)
    };
    let r0 = (m0 >> 8).max(i64::from(lo));
    let r1 = ((m1 >> 8) + 1).min(i64::from(hi));
    (r1 - r0).max(0) as u64 + 2
}

/// Множество пикселей по строкам; `pixels` сортируется.
pub(crate) fn runs(pixels: &mut [(i64, i64)]) -> Runs {
    Runs::from_pixels(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: PixelRect = PixelRect {
        x0: 0,
        y0: 0,
        x1: 100,
        y1: 100,
    };

    fn line(a: (f64, f64), b: (f64, f64)) -> Runs {
        let f = |v: f64| (v * 256.0) as i64;
        let mut px = Vec::new();
        pixels((f(a.0), f(a.1)), (f(b.0), f(b.1)), &PAGE, &mut px);
        runs(&mut px)
    }

    fn cols(r: &Runs, row: i32) -> Vec<[i32; 2]> {
        r.row(row).to_vec()
    }

    /// Примеры §4.2 при 72 dpi (y устройства = 100 − y): `10 10 m 20 10 l` — строка 90,
    /// столбцы 10–20; `10.5 → 20.5` — 10–19; `10.75 → 20.75` — 10–20.
    #[test]
    fn horizontal_ends() {
        assert_eq!(cols(&line((10.0, 90.0), (20.0, 90.0)), 90), vec![[10, 21]]);
        assert_eq!(cols(&line((10.5, 90.0), (20.5, 90.0)), 90), vec![[10, 20]]);
        assert_eq!(
            cols(&line((10.75, 90.0), (20.75, 90.0)), 90),
            vec![[10, 21]]
        );
    }

    /// Диагональ 45° `2 2 m 12 12 l` — по одному пикселю в строках 88–97 (8–17 снизу).
    #[test]
    fn diagonal_one_per_row() {
        let r = line((2.0, 98.0), (12.0, 88.0));
        assert_eq!(r.count(), 10);
        assert_eq!(r.bounds().map(|b| (b.y0, b.y1)), Some((88, 98)));
        for (_, spans) in r.rows() {
            assert_eq!(spans.len(), 1);
            assert_eq!(spans[0][1] - spans[0][0], 1);
        }
    }

    /// §4.3: точка закрашивает свой пиксель, кроме `frac(y) = 0,5`.
    #[test]
    fn dot_rule() {
        assert_eq!(line((20.0, 79.5), (20.0, 79.5)).count(), 0);
        assert_eq!(line((20.0, 80.0), (20.0, 80.0)).count(), 1);
        assert_eq!(line((20.5, 79.75), (20.5, 79.75)).count(), 1);
    }

    /// Тело перебирается только внутри рамки; итог тот же, что обрезка всего отрезка.
    #[test]
    fn bounds_limit_the_body() {
        let f = |v: f64| (v * 256.0) as i64;
        let (a, b) = ((f(5.3), f(-1e6)), (f(40.7), f(1e6)));
        let mut px = Vec::new();
        pixels(a, b, &PAGE, &mut px);
        assert!(px.len() <= 102);
        assert!(estimate(a, b, &PAGE) <= 102);
        let r = runs(&mut px);
        assert_eq!(r.bounds().map(|b| (b.y0, b.y1)), Some((0, 100)));
    }
}
