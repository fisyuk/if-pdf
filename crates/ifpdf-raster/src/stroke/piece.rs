//! Кусок отрезка: многоугольник с началом и окончанием (§7.1), концы линий (§6), стыки и
//! предел среза (§7.2, §7.4), контур «под стыком» (§7.3). Точки — `fixed` в `i64`,
//! произведения — точно в `i128` или в `f64`, как в тексте (бриф Р3, Р13).

use super::geom::{Matrix, P, add, fma, neg, sub, trunc};
use super::{Cap, Join, STROKE_WIDTH};
use crate::fixed::FIXED_LIMIT;
use crate::limits::Error;
use crate::path::{Item, Subpath};

/// κ четверти дуги (§6).
const KAPPA: f64 = 0.552_284_749_830_793_3;

/// Отрезок обводки после подгонки (§3, §5): концы, векторы толщины, вектор (у
/// «отрезка-штриха» — касательная), пометки.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seg {
    pub(crate) o: P,
    pub(crate) e: P,
    pub(crate) c: P,
    pub(crate) p: P,
    pub(crate) u: P,
    pub(crate) thin: bool,
    /// «Не первый» (§7.3, §9.2).
    pub(crate) nf: bool,
    /// «Из кривой» (§11.1 п. 2).
    pub(crate) some: bool,
}

/// Начало куска (§2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Start {
    Cap,
    Butt,
}

/// Окончание куска — вершина (§2, §7.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End {
    /// Следующего отрезка нет: конец линии.
    Cap,
    /// Вершина `3 j`: конец линии.
    NoJoin,
    /// Следующий тонкий: плоский торец.
    Butt,
    /// Стык заданного типа (у «не первого» следующего — «стык кривых»).
    Join(Join),
    /// Оба «не первые»: круглая дуга стыка (§7.3 п. 5).
    Arc,
}

/// Элемент контура куска.
#[derive(Clone, Copy, Debug)]
enum Elem {
    Line(P),
    Curve(P, P, P),
}

/// Контуры куска: не больше двух замкнутых подпутей.
#[derive(Default)]
pub(crate) struct Outline {
    subs: Vec<(P, Vec<Elem>)>,
}

impl Outline {
    fn move_to(&mut self, p: P) {
        self.subs.push((p, Vec::with_capacity(8)));
    }

    fn line_to(&mut self, p: P) {
        if let Some((_, items)) = self.subs.last_mut() {
            items.push(Elem::Line(p));
        }
    }

    fn curve_to(&mut self, a: P, b: P, c: P) {
        if let Some((_, items)) = self.subs.last_mut() {
            items.push(Elem::Curve(a, b, c));
        }
    }

    /// Точки контура.
    fn points(&self) -> impl Iterator<Item = P> + '_ {
        self.subs.iter().flat_map(|(start, items)| {
            std::iter::once(*start).chain(items.iter().flat_map(|item| {
                match *item {
                    Elem::Line(p) => [Some(p), None, None],
                    Elem::Curve(a, b, c) => [Some(a), Some(b), Some(c)],
                }
                .into_iter()
                .flatten()
            }))
        })
    }

    /// Рамка точек контура (с опорными точками кривых) в `fixed`: `[x0, y0, x1, y1]`;
    /// пустой контур — `None`.
    pub(crate) fn bounds(&self) -> Option<[i64; 4]> {
        self.points().fold(None, |f, (x, y)| {
            Some(match f {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            })
        })
    }

    /// Угол куска за рабочим диапазоном gs ±2²³ px (бриф Р13).
    pub(crate) fn beyond(&self) -> bool {
        let limit = (FIXED_LIMIT * 256.0) as i64;
        self.points()
            .any(|(x, y)| !(-limit..limit).contains(&x) || !(-limit..limit).contains(&y))
    }

    /// Рёбер заливки куска до неё (Р14): точки подпутей с замыканием, дуги — по числу
    /// делений `research/21` §3.2 точной выборкой.
    pub(crate) fn edges(&self, tolerance: i64) -> u64 {
        let limit = (FIXED_LIMIT * 256.0) as i64;
        let mut total: u64 = 0;
        for (start, items) in &self.subs {
            let mut at = *start;
            total = total.saturating_add(2);
            for item in items {
                match *item {
                    Elem::Line(p) => {
                        total = total.saturating_add(1);
                        at = p;
                    }
                    Elem::Curve(a, b, c) => {
                        let q = [at, a, b, c];
                        let near = q.iter().all(|p| {
                            (-limit..limit).contains(&p.0) && (-limit..limit).contains(&p.1)
                        });
                        let n = if near {
                            let k = crate::flatten::split_depth(&q, tolerance);
                            crate::flatten::exact_count(&q, k as i32)
                        } else {
                            (1 << crate::flatten::FAR_K) + 2
                        };
                        total = total.saturating_add(n);
                        at = c;
                    }
                }
            }
        }
        total
    }

    /// Контур для записи ([`super::record`]): точки в `fixed` (1/256 пикселя), как есть.
    pub(crate) fn snapshot(&self) -> Vec<super::record::Contour> {
        use super::record::{Contour, Element};
        self.subs
            .iter()
            .map(|(start, items)| Contour {
                start: *start,
                items: items
                    .iter()
                    .map(|item| match *item {
                        Elem::Line(p) => Element::Line(p),
                        Elem::Curve(a, b, c) => Element::Curve(a, b, c),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Подпути устройства: точка `v/256` пикселя, все замкнуты.
    pub(crate) fn subpaths(self) -> Vec<Subpath> {
        let px = |p: P| (p.0 as f64 / 256.0, p.1 as f64 / 256.0);
        self.subs
            .into_iter()
            .map(|(start, items)| Subpath {
                start: px(start),
                items: items
                    .into_iter()
                    .map(|item| match item {
                        Elem::Line(p) => Item::Line(px(p)),
                        Elem::Curve(a, b, c) => Item::Curve(px(a), px(b), px(c)),
                    })
                    .collect(),
                closed: true,
            })
            .collect()
    }
}

/// Постоянные куска одной обводки.
pub(crate) struct Shape<'m> {
    pub(crate) matrix: &'m Matrix,
    pub(crate) cap: Cap,
    pub(crate) check: f32,
    pub(crate) r0: bool,
}

/// Поворот касательной на 90° (§7.2 п. 1).
fn rot90(t: P, r0: bool) -> P {
    if r0 { (t.1, -t.0) } else { (-t.1, t.0) }
}

fn dot(a: P, b: P) -> i128 {
    i128::from(a.0) * i128::from(b.0) + i128::from(a.1) * i128::from(b.1)
}

/// Пересечение прямых `(x, d1)` и `(n, d2)` (§7.4): сдвиг от `x` вдоль `d1` в `f64` до
/// отбрасывания; нет пересечения — `None`. Произведения `fixed` — точно в `i128`, затем
/// одно округление в `f64`: то же, что произведение со слиянием у gs, пока множители
/// точны (§0.1).
fn intersect(x: P, d1: P, n: P, d2: P) -> Option<(f64, f64)> {
    let w = i128::from;
    let den = w(d1.0) * w(d2.1) - w(d2.0) * w(d1.1);
    let (dx, dy) = (w(n.0) - w(x.0), w(n.1) - w(x.1));
    let lim = den.abs().saturating_mul(2_147_483_647);
    if dx.abs() >= lim || dy.abs() >= lim {
        return None;
    }
    let f = (w(d2.1) * dx - w(d2.0) * dy) as f64 / den as f64;
    // NaN — тоже «нет пересечения».
    if f.is_nan() || f < 0.0 {
        return None;
    }
    let ok = if w(d1.1) * dx >= w(d1.0) * dy {
        den >= 0
    } else {
        den < 0
    };
    ok.then_some((f * d1.0 as f64, f * d1.1 as f64))
}

fn shifted(x: P, off: (f64, f64)) -> P {
    add(x, (trunc(off.0), trunc(off.1)))
}

/// Р13 п. 3: сдвиг точки пересечения (вынос острого стыка, середина дуги, угол контура
/// «под стыком») больше 2⁴⁰ px — предел `stroke_width` до заливки; так точки куска
/// остаются в ±2⁴⁹ `fixed` и разности не переполняются.
fn reach(off: (f64, f64)) -> Result<(), Error> {
    let reach = off.0.abs().max(off.1.abs()) / 256.0;
    if reach.is_nan() || reach > STROKE_WIDTH {
        return Err(Error::Limit {
            what: "stroke_width",
            need: reach.min(u64::MAX as f64) as u64,
            limit: STROKE_WIDTH as u64,
        });
    }
    Ok(())
}

/// Разность `a − b` в `f64` без переполнения.
fn diff(a: i64, b: i64) -> f64 {
    (i128::from(a) - i128::from(b)) as f64
}

/// Четверть дуги от текущей точки `a` к `b` с углом `k` (§6).
fn quarter(o: &mut Outline, a: P, b: P, k: P) {
    let step = |from: P| {
        add(
            from,
            (
                trunc(diff(k.0, from.0) * KAPPA),
                trunc(diff(k.1, from.1) * KAPPA),
            ),
        )
    };
    o.curve_to(step(a), step(b), b);
}

/// Точка дуги стыка с касательной.
type Tangent = (P, P);

/// Дуга стыка с центром `e` от `a` (касательная `ta`) к `b` (касательная `tb`),
/// радиус-вектор `p` (§7.2). Текущая точка — `a`.
fn pie(
    o: &mut Outline,
    (mut a, mut ta): Tangent,
    (b, tb): Tangent,
    e: P,
    p: P,
    r0: bool,
) -> Result<(), Error> {
    if dot(ta, tb) > 0 {
        let a2 = add(e, ta);
        quarter(o, a, a2, add(a, ta));
        a = a2;
        ta = rot90(ta, r0);
    }
    let Some(off) = intersect(a, ta, b, tb) else {
        o.line_to(b);
        return Ok(());
    };
    reach(off)?;
    let m = shifted(a, off);
    let am = (
        i128::from(a.0) - i128::from(m.0),
        i128::from(a.1) - i128::from(m.1),
    );
    let d2 = (am.0 * am.0 + am.1 * am.1) as f64 / (dot(p, p) as f64);
    let f = (4.0 / 3.0) / (1.0 + (1.0 + d2).sqrt());
    let step = |from: P| {
        add(
            from,
            (trunc(diff(m.0, from.0) * f), trunc(diff(m.1, from.1) * f)),
        )
    };
    o.curve_to(step(a), step(b), b);
    Ok(())
}

/// Начало куска концом линии на `o` (вынос `−c`) (§6).
fn cap_start(out: &mut Outline, o: P, p: P, c: P, cap: Cap) {
    let (oco, oce) = (add(o, p), sub(o, p));
    match cap {
        Cap::Butt => {
            out.move_to(oco);
            out.line_to(oce);
        }
        Cap::Square => {
            out.move_to(sub(oco, c));
            out.line_to(sub(oce, c));
        }
        Cap::Triangle => {
            out.move_to(oco);
            out.line_to(sub(o, c));
            out.line_to(oce);
        }
        Cap::Round => {
            out.move_to(oco);
            let t = sub(o, c);
            quarter(out, oco, t, sub(oco, c));
            quarter(out, t, oce, sub(oce, c));
        }
    }
}

/// Конец линии на `e` (вынос `+c`) (§6).
fn cap_end(out: &mut Outline, e: P, p: P, c: P, cap: Cap) {
    let (eco, ece) = (sub(e, p), add(e, p));
    match cap {
        Cap::Butt => {
            out.line_to(eco);
            out.line_to(ece);
        }
        Cap::Square => {
            out.line_to(add(eco, c));
            out.line_to(add(ece, c));
        }
        Cap::Triangle => {
            out.line_to(eco);
            out.line_to(add(e, c));
            out.line_to(ece);
        }
        Cap::Round => {
            out.line_to(eco);
            let t = add(e, c);
            quarter(out, eco, t, add(eco, c));
            quarter(out, t, ece, add(ece, c));
        }
    }
}

/// Проверка острого стыка (§7.4 пп. 1–5): `x` и `n` — внешние углы этого и следующего.
fn miter_ok(s: &Seg, next: &Seg, shape: &Shape<'_>, x: P, n: P) -> bool {
    if x.0 >> 7 == n.0 >> 7 && x.1 >> 7 == n.1 >> 7 {
        return false;
    }
    let m = shape.matrix;
    let (u1, u2, ccw) = if m.uniform {
        let (u1, u2) = (
            (s.u.0 as f64, s.u.1 as f64),
            (next.u.0 as f64, next.u.1 as f64),
        );
        let (p, p2) = (s.p, next.p);
        (u1, u2, p.0 as f64 * p2.1 as f64 > p2.0 as f64 * p.1 as f64)
    } else {
        let u1 = m.inverse(s.u.0 as f64, s.u.1 as f64);
        let u2 = m.inverse(next.u.0 as f64, next.u.1 as f64);
        (u1, u2, u1.0 * u2.1 > u2.0 * u1.1)
    };
    let mut num = fma(-u1.1, u2.0, u1.0 * u2.1);
    let mut den = -fma(u1.1, u2.1, u1.0 * u2.0);
    if !ccw {
        num = -num;
    }
    if num == 0.0 && den == 0.0 {
        return false;
    }
    if den < 0.0 {
        num = -num;
        den = -den;
    }
    let dc = den * f64::from(shape.check);
    if shape.check > 0.0 {
        num < 0.0 || num >= dc
    } else {
        num < 0.0 && num >= dc
    }
}

/// Направление кромки для точки среза (§7.4): короткое (`|d.x| + |d.y| < 16`) —
/// вектор отрезка, умноженный во `f32` на `65536 / max(|u.x|, |u.y|)`.
fn direction(d: P, u: P, negate: bool) -> P {
    if d.0.unsigned_abs().saturating_add(d.1.unsigned_abs()) < 16 && u != (0, 0) {
        let k = 65_536.0f32 / (u.0.unsigned_abs().max(u.1.unsigned_abs()) as f32);
        let v = (
            trunc(f64::from(u.0 as f32 * k)),
            trunc(f64::from(u.1 as f32 * k)),
        );
        return if negate { neg(v) } else { v };
    }
    d
}

/// Многоугольник куска `s` со следующим отрезком `next` (§7.1, §7.2).
pub(crate) fn build(
    out: &mut Outline,
    s: &Seg,
    next: Option<&Seg>,
    start: Start,
    end: End,
    shape: &Shape<'_>,
) -> Result<(), Error> {
    let (o, e, c, p) = (s.o, s.e, s.c, s.p);
    match start {
        Start::Cap => cap_start(out, o, p, c, shape.cap),
        Start::Butt => {
            out.move_to(add(o, p));
            out.line_to(sub(o, p));
        }
    }
    let (eco, ece) = (sub(e, p), add(e, p));
    let (jt, next) = match (end, next) {
        (End::Join(jt), Some(next)) => (Some(jt), next),
        (End::Arc, Some(next)) => (None, next),
        (End::Butt, _) => {
            out.line_to(eco);
            out.line_to(ece);
            return Ok(());
        }
        _ => {
            cap_end(out, e, p, c, shape.cap);
            return Ok(());
        }
    };
    let (no, p2, c2) = (next.o, next.p, next.c);
    let (noco, noce) = (add(no, p2), sub(no, p2));
    let l = p.0 as f64 * p2.1 as f64;
    let r = p2.0 as f64 * p.1 as f64;
    let ccw = (l > r) != shape.r0;
    if matches!(jt, None | Some(Join::Round)) {
        out.line_to(eco);
        if l == r {
            if jt.is_some() && dot(p, p2) < 0 {
                let t = add(e, c);
                quarter(out, eco, t, add(eco, c));
                quarter(out, t, ece, add(ece, c));
            } else {
                out.line_to(ece);
            }
        } else if ccw {
            if eco == noce {
                out.line_to(ece);
            } else {
                pie(out, (eco, c), (noce, neg(c2)), e, p, shape.r0)?;
                out.line_to(e);
                out.line_to(ece);
            }
        } else {
            out.line_to(e);
            out.line_to(noco);
            if noco != ece {
                pie(out, (noco, neg(c2)), (ece, c), e, p, shape.r0)?;
            }
        }
        return Ok(());
    }
    let (x, n) = if ccw { (eco, noce) } else { (ece, noco) };
    if jt == Some(Join::Triangle) {
        let t = add(sub(x, no), n);
        let points = if ccw {
            [eco, t, noce, no, ece]
        } else {
            [eco, no, noco, t, ece]
        };
        for q in points {
            out.line_to(q);
        }
        return Ok(());
    }
    let mut corner = x;
    if jt == Some(Join::Miter) && miter_ok(s, next, shape, x, n) {
        let d1 = direction(c, s.u, false);
        let d2 = direction(neg(c2), next.u, true);
        if let Some(off) = intersect(x, d1, n, d2) {
            // Р13 п. 3: вынос острого стыка больше 2⁴⁰ px — предел до заливки.
            reach(off)?;
            corner = shifted(x, off);
        }
    }
    let points = if ccw {
        [corner, noce, no, ece]
    } else {
        [eco, no, noco, corner]
    };
    for q in points {
        out.line_to(q);
    }
    Ok(())
}

/// Контур «под стыком» (§7.3): второй замкнутый подпуть куска.
pub(crate) fn under(out: &mut Outline, s: &Seg, next: &Seg, r0: bool) -> Result<(), Error> {
    let (o, e, c, p) = (s.o, s.e, s.c, s.p);
    let (ne, p2, c2) = (next.e, next.p, next.c);
    let l = p.0 as f64 * p2.1 as f64;
    let r = p2.0 as f64 * p.1 as f64;
    if l == r {
        return Ok(());
    }
    if (l > r) != r0 {
        let (oco, nece) = (add(o, p), add(ne, p2));
        let Some(off) = intersect(oco, neg(p), nece, neg(p2)) else {
            return Ok(());
        };
        reach(off)?;
        out.move_to(shifted(oco, off));
        out.line_to(oco);
        pie(out, (oco, neg(c)), (nece, c2), e, p, r0)
    } else {
        let (oce, neco) = (sub(o, p), sub(ne, p2));
        let Some(off) = intersect(oce, p, neco, p2) else {
            return Ok(());
        };
        reach(off)?;
        out.move_to(shifted(oce, off));
        out.line_to(neco);
        pie(out, (neco, c2), (oce, neg(c)), e, p, r0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §7.4: при `2 M` `check` = 1,7320508; `tg φ` = 44340/25600 — срез, 44341/25600 —
    /// острый.
    #[test]
    fn miter_threshold_at_2m() {
        let check = super::super::geom::miter_bound(2.0);
        assert_eq!(check, 1.732_050_8);
        let m = Matrix::new(&[1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        let shape = Shape {
            matrix: &m,
            cap: Cap::Butt,
            check,
            r0: true,
        };
        // u1 вдоль x, u2 под углом φ к −u1: tg φ = y/x.
        let seg = |u: P| {
            let (c, p, _) = m.vectors(1.0, u, true);
            Seg {
                o: (0, 0),
                e: u,
                c,
                p,
                u,
                thin: false,
                nf: false,
                some: false,
            }
        };
        let s = seg((25_600, 0));
        for (y, sharp) in [(44_340, false), (44_341, true)] {
            let n = seg((-25_600, y));
            assert_eq!(miter_ok(&s, &n, &shape, (0, 0), (10_000, 10_000)), sharp);
        }
    }

    /// Ревью безопасности, п. 3: крайние точки и толщины (до ±2⁶³), почти параллельные
    /// кромки — без паники и в debug; итог — кусок или предел `stroke_width`.
    #[test]
    fn extreme_points_do_not_overflow() {
        let m = Matrix::new(&[1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut limits = 0;
        for i in 0..24_000u64 {
            let bits = 40 + (i % 24) as u32;
            let mut v = |bits: u32| {
                let r = next();
                let mag = (r >> (64 - bits)) as i64;
                if r >> 63 == 1 { -mag } else { mag }
            };
            let (e, c, o, ne) = (
                (v(bits), v(bits)),
                (v(bits), v(bits)),
                (v(bits), v(bits)),
                (v(bits), v(bits)),
            );
            let c2 = (
                c.0.saturating_add(v(bits - 20)),
                c.1.saturating_add(v(bits - 20)),
            );
            let no = (
                e.0.saturating_add(v(bits - 10)),
                e.1.saturating_add(v(bits - 10)),
            );
            let s = Seg {
                o,
                e,
                c,
                p: (c.1, c.0.saturating_neg()),
                u: c,
                thin: false,
                nf: true,
                some: true,
            };
            let n = Seg {
                o: no,
                e: ne,
                c: c2,
                p: (c2.1, c2.0.saturating_neg()),
                u: c2,
                thin: false,
                nf: true,
                some: true,
            };
            for (start, end, cap) in [
                (Start::Butt, End::Arc, Cap::Round),
                (Start::Cap, End::Join(Join::Round), Cap::Round),
                (Start::Butt, End::Join(Join::Miter), Cap::Square),
                (Start::Cap, End::Join(Join::Triangle), Cap::Triangle),
                (Start::Cap, End::Cap, Cap::Round),
            ] {
                let shape = Shape {
                    matrix: &m,
                    cap,
                    check: 1e6,
                    r0: true,
                };
                let mut out = Outline::default();
                let got = build(&mut out, &s, Some(&n), start, end, &shape)
                    .and_then(|()| under(&mut out, &s, &n, true));
                if let Err(Error::Limit { what, .. }) = got {
                    assert_eq!(what, "stroke_width");
                    limits += 1;
                }
                let _ = (out.beyond(), out.edges(256));
            }
        }
        assert!(limits > 0);
    }

    /// Пересечение: перпендикулярные кромки сходятся в углу.
    #[test]
    fn intersect_meets_at_corner() {
        let off = intersect((0, 256), (256, 0), (1280, 1280), (0, -256)).unwrap();
        assert_eq!(shifted((0, 256), off), (1280, 256));
        assert_eq!(intersect((0, 0), (256, 0), (0, 256), (256, 0)), None);
    }
}
