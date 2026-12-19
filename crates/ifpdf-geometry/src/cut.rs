//! Own clipping (D22): a closed contour to a box (Sutherland–Hodgman, which keeps the winding
//! number of every point inside the box, so both fill rules hold), a polyline to a box
//! (Liang–Barsky) and a polyline to an area. Every computation takes halves first, so points
//! near the f64 limit give finite results.

/// An area: shapes, each an outer ring (counter-clockwise) and its holes (clockwise), as the
/// boolean operation normalises them; every ring is closed implicitly.
pub(crate) type Area = Vec<Vec<Vec<[f64; 2]>>>;

/// `a + (b - a) s` for `s` in 0..=1, as a convex combination: finite for finite ends.
fn lerp(a: f64, b: f64, s: f64) -> f64 {
    if s <= 0.0 {
        a
    } else if s >= 1.0 {
        b
    } else {
        a * (1.0 - s) + b * s
    }
}

pub(crate) fn lerp2(a: [f64; 2], b: [f64; 2], s: f64) -> [f64; 2] {
    [lerp(a[0], b[0], s), lerp(a[1], b[1], s)]
}

/// The box of the points; `None` for none.
pub(crate) fn box_of(points: &[[f64; 2]]) -> Option<[f64; 4]> {
    let first = points.first()?;
    let mut b = [first[0], first[1], first[0], first[1]];
    for p in points {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    Some(b)
}

/// `b` lies within `outer`.
pub(crate) fn within(b: [f64; 4], outer: [f64; 4]) -> bool {
    b[0] >= outer[0] && b[1] >= outer[1] && b[2] <= outer[2] && b[3] <= outer[3]
}

/// The contour, closed implicitly, cut to the box `b` (Sutherland–Hodgman, one pass per side).
/// Every point of the result lies in `b`. A contour whose box misses `b` winds around no point of
/// it and gives nothing.
pub(crate) fn contour(points: &[[f64; 2]], b: [f64; 4]) -> Vec<[f64; 2]> {
    let Some(own) = box_of(points) else {
        return Vec::new();
    };
    if within(own, b) {
        return points.to_vec();
    }
    if !crate::flat::meets(own, b) {
        return Vec::new();
    }
    let mut out = points.to_vec();
    // Axis 0 is x, 1 is y; the side keeps the points at or beyond `edge` in its sense.
    for (axis, edge, low) in [
        (0, b[0], true),
        (0, b[2], false),
        (1, b[1], true),
        (1, b[3], false),
    ] {
        out = pass(&out, axis, edge, low);
        if out.is_empty() {
            return out;
        }
    }
    for p in &mut out {
        p[0] = p[0].clamp(b[0], b[2]);
        p[1] = p[1].clamp(b[1], b[3]);
    }
    out
}

/// One Sutherland–Hodgman pass against the line `axis = edge`, keeping `axis >= edge` when `low`.
fn pass(input: &[[f64; 2]], axis: usize, edge: f64, low: bool) -> Vec<[f64; 2]> {
    let inside = |p: &[f64; 2]| {
        let v = p.get(axis).copied().unwrap_or(f64::NAN);
        if low { v >= edge } else { v <= edge }
    };
    let cross = |p: [f64; 2], q: [f64; 2]| {
        let (pv, qv) = (p.get(axis).copied(), q.get(axis).copied());
        let (pv, qv) = (pv.unwrap_or(0.0), qv.unwrap_or(0.0));
        let s = (edge / 2.0 - pv / 2.0) / (qv / 2.0 - pv / 2.0);
        let mut at = lerp2(p, q, s);
        if let Some(v) = at.get_mut(axis) {
            *v = edge;
        }
        at
    };
    let mut out = Vec::with_capacity(input.len() + 4);
    let Some(&last) = input.last() else {
        return out;
    };
    let mut prev = last;
    for &p in input {
        match (inside(&prev), inside(&p)) {
            (true, true) => out.push(p),
            (true, false) => out.push(cross(prev, p)),
            (false, true) => {
                out.push(cross(prev, p));
                out.push(p);
            }
            (false, false) => {}
        }
        prev = p;
    }
    out
}

/// The parameter range of the segment `p`–`q` within the box `b`, sides included
/// (Liang–Barsky); `None`: it misses the box.
pub(crate) fn segment_in(p: [f64; 2], q: [f64; 2], b: [f64; 4]) -> Option<(f64, f64)> {
    let (mut s0, mut s1) = (0.0f64, 1.0f64);
    let d = [q[0] / 2.0 - p[0] / 2.0, q[1] / 2.0 - p[1] / 2.0];
    for (axis, low, high) in [(0, b[0], b[2]), (1, b[1], b[3])] {
        let (pv, dv) = (p.get(axis).copied()?, d.get(axis).copied()?);
        if dv == 0.0 {
            if pv < low || pv > high {
                return None;
            }
            continue;
        }
        let a = (low / 2.0 - pv / 2.0) / dv;
        let e = (high / 2.0 - pv / 2.0) / dv;
        let (enter, leave) = if a < e { (a, e) } else { (e, a) };
        s0 = s0.max(enter);
        s1 = s1.min(leave);
        if s0 > s1 {
            return None;
        }
    }
    Some((s0, s1))
}

/// Adds the part `a`–`b` of a polyline to its pieces: it continues the last piece when it starts
/// where that one ends and `joined`.
pub(crate) fn extend(pieces: &mut Vec<Vec<[f64; 2]>>, a: [f64; 2], b: [f64; 2], joined: bool) {
    match pieces.last_mut() {
        Some(piece) if joined && piece.last() == Some(&a) => piece.push(b),
        _ => pieces.push(vec![a, b]),
    }
}

/// The parts of the polyline within the box `b`, its sides included, and whether nothing was cut
/// away.
pub(crate) fn polyline(points: &[[f64; 2]], b: [f64; 4]) -> (Vec<Vec<[f64; 2]>>, bool) {
    if box_of(points).is_some_and(|own| within(own, b)) {
        return (vec![points.to_vec()], true);
    }
    let mut pieces = Vec::new();
    let mut whole = true;
    let mut joined = false;
    for pair in points.windows(2) {
        let &[p, q] = pair else { continue };
        match segment_in(p, q, b) {
            Some((s0, s1)) => {
                whole &= s0 <= 0.0 && s1 >= 1.0;
                extend(
                    &mut pieces,
                    lerp2(p, q, s0),
                    lerp2(p, q, s1),
                    joined && s0 <= 0.0,
                );
                joined = s1 >= 1.0;
            }
            None => {
                whole = false;
                joined = false;
            }
        }
    }
    (pieces, whole)
}

/// The edges of an area whose box meets `b`, as `(from, to)`.
fn edges_near(area: &Area, b: [f64; 4]) -> Vec<([f64; 2], [f64; 2])> {
    let mut out = Vec::new();
    for ring in area.iter().flatten() {
        let Some(&last) = ring.last() else { continue };
        let mut prev = last;
        for &p in ring {
            let e = [
                prev[0].min(p[0]),
                prev[1].min(p[1]),
                prev[0].max(p[0]),
                prev[1].max(p[1]),
            ];
            if crate::flat::meets(e, b) {
                out.push((prev, p));
            }
            prev = p;
        }
    }
    out
}

fn cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

/// The distance from `p` to the segment `a`–`b`.
pub(crate) fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = sub(b, a);
    let len = d[0] * d[0] + d[1] * d[1];
    let s = if len > 0.0 {
        ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len
    } else {
        0.0
    };
    let s = s.clamp(0.0, 1.0);
    libm::hypot(p[0] - a[0] - s * d[0], p[1] - a[1] - s * d[1])
}

/// The winding number of the area's rings around `p` (non-zero: inside).
fn winding(area: &Area, p: [f64; 2]) -> i32 {
    let mut w = 0;
    for ring in area.iter().flatten() {
        let Some(&last) = ring.last() else { continue };
        let mut a = last;
        for &b in ring {
            if a[1] <= p[1] {
                if b[1] > p[1] && cross(sub(b, a), sub(p, a)) > 0.0 {
                    w += 1;
                }
            } else if b[1] <= p[1] && cross(sub(b, a), sub(p, a)) < 0.0 {
                w -= 1;
            }
            a = b;
        }
    }
    w
}

/// The parts of the polyline inside the area or on its boundary (within `eps`), and whether
/// nothing was cut away.
pub(crate) fn in_area(points: &[[f64; 2]], area: &Area, eps: f64) -> (Vec<Vec<[f64; 2]>>, bool) {
    let mut pieces = Vec::new();
    let mut whole = true;
    let mut joined = false;
    for pair in points.windows(2) {
        let &[a, b] = pair else { continue };
        let reach = [
            a[0].min(b[0]) - eps,
            a[1].min(b[1]) - eps,
            a[0].max(b[0]) + eps,
            a[1].max(b[1]) + eps,
        ];
        let near = edges_near(area, reach);
        let d = sub(b, a);
        let mut cuts = vec![0.0, 1.0];
        for &(c, e) in &near {
            let f = sub(e, c);
            let den = cross(d, f);
            let ca = sub(c, a);
            if den != 0.0 {
                let s = cross(ca, f) / den;
                let u = cross(ca, d) / den;
                if (0.0..=1.0).contains(&u) && s > 0.0 && s < 1.0 {
                    cuts.push(s);
                }
            } else {
                // Parallel: the ends of a collinear edge cut the segment.
                let len = d[0] * d[0] + d[1] * d[1];
                if len > 0.0 {
                    for end in [c, e] {
                        let s = ((end[0] - a[0]) * d[0] + (end[1] - a[1]) * d[1]) / len;
                        if s > 0.0 && s < 1.0 && to_segment(end, a, b) <= eps {
                            cuts.push(s);
                        }
                    }
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        for span in cuts.windows(2) {
            let &[s0, s1] = span else { continue };
            let m = lerp2(a, b, (s0 + s1) / 2.0);
            let on = near.iter().any(|&(c, e)| to_segment(m, c, e) <= eps);
            if on || winding(area, m) != 0 {
                extend(&mut pieces, lerp2(a, b, s0), lerp2(a, b, s1), joined);
                joined = true;
            } else {
                whole = false;
                joined = false;
            }
        }
    }
    (pieces, whole)
}
