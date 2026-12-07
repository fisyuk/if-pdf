//! Stroke adjust (§5.2, §5.3) и распознаватель «градиента из штрихов» (§5.4).

use super::geom::{P, rhu};

/// Память распознавателя: исходные концы, поперечный вектор и вектор последнего
/// отрезка до подгонки и подогнанные (§5.4).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Memory {
    o: P,
    e: P,
    p: P,
    u: P,
    ao: P,
    ae: P,
    pa: P,
    /// После записи были заливка, изображение или текст (бриф Р8, счётчик).
    pub(crate) before_event: bool,
}

/// Составляющая точки по оси: 0 — x, 1 — y.
fn get(p: P, axis: usize) -> i64 {
    if axis == 0 { p.0 } else { p.1 }
}

fn set(p: &mut P, axis: usize, v: i64) {
    if axis == 0 {
        p.0 = v;
    } else {
        p.1 = v;
    }
}

/// Отрезок, к которому применяется подгонка: концы и поперечный вектор меняются.
pub(crate) struct Target<'a> {
    pub(crate) o: &'a mut P,
    pub(crate) e: &'a mut P,
    pub(crate) p: &'a mut P,
    pub(crate) u: P,
}

/// Подгонка отрезка, дошедшего до §5.1 (не тонкого, при включённом stroke adjust):
/// распознаватель, затем §5.2 и §5.3 (`single` — отрезок единственный в открытом или
/// нулевом подпути). `expansion` — поправка F2 заливки в `fixed`: 1 px у куска, 0 у
/// многоугольника тонкого отрезка под прозрачностью (`research/27` §17.4 п. 2). Возвращает
/// новую память; `fired` — распознаватель сработал по памяти, записанной до заливки,
/// изображения или текста.
pub(crate) fn apply(
    mut t: Target<'_>,
    flat: bool,
    memory: Option<Memory>,
    single: bool,
    expansion: i64,
    fired: &mut bool,
) -> Option<Memory> {
    let p = *t.p;
    // §5.1: наклонный поперечный вектор не подгоняется и стирает память.
    if !(p.0 == 0 || p.1 == 0) {
        return None;
    }
    if flat
        && let Some(memory) = memory
        && memory.u == t.u
        && recognize(&t, &memory)
    {
        *fired = memory.before_event;
        shift(&mut t, &memory);
        return Some(Memory {
            o: *t.o,
            e: *t.e,
            p: *t.p,
            u: t.u,
            ao: *t.o,
            ae: *t.e,
            pa: *t.p,
            before_event: false,
        });
    }
    let (o0, e0, p0) = (*t.o, *t.e, *t.p);
    // §5.2: ось подгонки — y у «горизонтального» (|p.x| ≤ |p.y|), иначе x.
    let (axis, w) = if p.0.abs() <= p.1.abs() {
        (1, p.1)
    } else {
        (0, p.0)
    };
    let w2 = rhu(2 * w.abs());
    // п. 1: полутолщина по оси меньше ¼ px — составляющая становится 0.
    if w2 == 0 && w != 0 {
        set(t.p, axis, 0);
    }
    let (to, te) = (get(*t.o, axis), get(*t.e, axis));
    if to == te {
        // п. 2: T = W2 + F2 — нечётное: середина пикселя, чётное — граница.
        let big = w2 + expansion;
        let v = if (big >> 8) & 1 == 1 {
            (to & !255) + 128
        } else {
            rhu(to)
        };
        set(t.o, axis, v);
        set(t.e, axis, v);
        if single {
            along(&mut *t.o, &mut *t.e, 1 - axis, w, flat, expansion);
        }
    }
    if !flat {
        return None;
    }
    Some(Memory {
        o: o0,
        e: e0,
        p: p0,
        u: t.u,
        ao: *t.o,
        ae: *t.e,
        pa: *t.p,
        before_event: false,
    })
}

/// §5.3: подгонка вдоль единственного отрезка не длиннее 1 px.
fn along(o: &mut P, e: &mut P, axis: usize, w: i64, flat: bool, expansion: i64) {
    let (a, b) = (get(*o, axis), get(*e, axis));
    let len = (b - a).abs();
    if len > 256 {
        return;
    }
    let mid = (a + b) / 2;
    let (whole, half) = if flat {
        let whole = rhu(len).max(256);
        (whole, whole / 2)
    } else {
        (rhu(len + 2 * w.abs() + expansion), rhu(len) / 2)
    };
    let center = if (whole >> 8) & 1 == 1 {
        (mid & !255) + 128
    } else {
        mid & !255
    };
    if a <= b {
        set(o, axis, center - half);
        set(e, axis, center + half);
    } else {
        set(o, axis, center + half);
        set(e, axis, center - half);
    }
}

/// Условия срабатывания §5.4 пп. 1–4 и сдвиг кромки; подгонка 5.2–5.3 тогда не
/// делается.
fn recognize(t: &Target<'_>, m: &Memory) -> bool {
    let (o, e, p, u) = (*t.o, *t.e, *t.p, t.u);
    let wide = |v: i64| i128::from(v);
    // п. 1: концы на тех же прямых, поперёк направления.
    if wide(o.0 - m.o.0) * wide(u.0) != wide(o.1 - m.o.1) * wide(u.1) {
        return false;
    }
    if wide(e.0 - m.e.0) * wide(u.0) != wide(e.1 - m.e.1) * wide(u.1) {
        return false;
    }
    // п. 2: касание.
    let (sx, sy) = ((p.0 + m.p.0).abs(), (p.1 + m.p.1).abs());
    let d = [
        (o.0 - m.o.0).abs(),
        (o.1 - m.o.1).abs(),
        (e.0 - m.e.0).abs(),
        (e.1 - m.e.1).abs(),
    ];
    let [d0, d1, d2, d3] = d;
    if !(d0 <= sx && d1 <= sy && d2 <= sx && d3 <= sy) {
        return false;
    }
    // п. 3: малое перекрытие.
    if !(d0 >= sx / 2 && d1 >= sy / 2 && d2 >= sx / 2 && d3 >= sy / 2) {
        return false;
    }
    // п. 4: подгонка разорвала касание.
    let (ax, ay) = ((p.0 + m.pa.0).abs(), (p.1 + m.pa.1).abs());
    !((o.0 - m.ao.0).abs() <= ax
        && (o.1 - m.ao.1).abs() <= ay
        && (e.0 - m.ae.0).abs() <= ax
        && (e.1 - m.ae.1).abs() <= ay)
}

/// Сдвиг кромки после срабатывания (§5.4): касание слева — `+(s − dw)/2`, справа —
/// `p −= (s_o + dw)/2`, концы `+= (s + dw)/2`; деление с отбрасыванием к нулю.
fn shift(t: &mut Target<'_>, m: &Memory) {
    let (o, e, p) = (*t.o, *t.e, *t.p);
    let dw = (m.pa.0 - m.p.0, m.pa.1 - m.p.1);
    let so = (m.ao.0 - m.o.0, m.ao.1 - m.o.1);
    let se = (m.ae.0 - m.e.0, m.ae.1 - m.e.1);
    let left = o.0 < m.o.0 || (o.0 == m.o.0 && o.1 < m.o.1);
    if left {
        let dp = ((so.0 - dw.0) / 2, (so.1 - dw.1) / 2);
        let de = ((se.0 - dw.0) / 2, (se.1 - dw.1) / 2);
        *t.p = (p.0 + dp.0, p.1 + dp.1);
        *t.o = (o.0 + dp.0, o.1 + dp.1);
        *t.e = (e.0 + de.0, e.1 + de.1);
    } else {
        let dp = ((so.0 + dw.0) / 2, (so.1 + dw.1) / 2);
        let de = ((se.0 + dw.0) / 2, (se.1 + dw.1) / 2);
        *t.p = (p.0 - dp.0, p.1 - dp.1);
        *t.o = (o.0 + dp.0, o.1 + dp.1);
        *t.e = (e.0 + de.0, e.1 + de.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adjust(o: P, e: P, p: P, flat: bool, single: bool) -> (P, P, P) {
        let (mut o, mut e, mut p) = (o, e, p);
        let u = (e.0 - o.0, e.1 - o.1);
        let mut fired = false;
        apply(
            Target {
                o: &mut o,
                e: &mut e,
                p: &mut p,
                u,
            },
            flat,
            None,
            single,
            256,
            &mut fired,
        );
        (o, e, p)
    }

    /// §5.2: осевая линия при 72 dpi закрашивает `round½↑(W) + 1` пикселей: 1 pt (W2 =
    /// 256, T = 2 px) — граница пикселя; 1,5 pt (W2 = 512, T = 3) — середина.
    #[test]
    fn transversal_snaps_by_parity() {
        let (o, e, _) = adjust((2600, 500), (2600, 5000), (128, 0), true, false);
        assert_eq!((o.0, e.0), (2560, 2560));
        let (o, _, _) = adjust((2600, 500), (2600, 5000), (192, 0), true, false);
        assert_eq!(o.0, 2560 + 128);
        // Почти осевой (концы на разных x) не сдвигается.
        let (o, e, _) = adjust((2600, 500), (2601, 5000), (128, 0), true, false);
        assert_eq!((o.0, e.0), (2600, 2601));
        // п. 1: полутолщина меньше ¼ px обнуляется.
        let (_, _, p) = adjust((2600, 500), (2601, 5000), (63, 0), true, false);
        assert_eq!(p, (0, 0));
    }

    /// §5.3, 72 dpi, `2 w`: `0 J` 10 → 10,3 — столбец 10 (кусок [10, 11)); `1 J` — круг
    /// с центром 10,5.
    #[test]
    fn longitudinal_examples() {
        let (o, e, _) = adjust((2560, 2560), (2637, 2560), (0, -256), true, true);
        assert_eq!((o.0, e.0), (2560, 2816));
        let (o, e, _) = adjust((2560, 2560), (2637, 2560), (0, -256), false, true);
        assert_eq!((o.0, e.0), (2688, 2688));
        // Длиннее 1 px — без продольной подгонки.
        let (o, e, _) = adjust((2560, 2560), (2563 + 256, 2560), (0, -256), true, true);
        assert_eq!((o.0, e.0), (2560, 2819));
    }
}
