//! Тип 2, осевой (`research/26` §7): патч по рамке `R`, продолжения, подрезка §7.4.

use super::color::Col;
use super::num::{Inverse, P, mid, to_fixed};
use super::patch::{Filler, Patch, coons, thirds};

/// Текст `pdf.gs_reading`: нулевая ось.
const GS_ZERO_AXIS: &str = "axial shading: a zero-length axis draws nothing, as gs does (the standard does not define the result)";

/// Словарь типа 2 по чтению gs.
#[derive(Clone, Debug)]
pub(crate) struct Axial {
    pub(crate) coords: [f32; 4],
    pub(crate) domain: [f32; 2],
    pub(crate) extend: [bool; 2],
}

/// Рисование (§7.1–7.3): основная область, затем продолжения.
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    a: &Axial,
    m: &[f32; 6],
    rect_user: [f64; 4],
    standard: bool,
) {
    let [x0, y0, x1, y1] = a.coords;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let frame = [dy, -dx, dx, dy, x0, y0];
    let Some(inv) = Inverse::of(&frame) else {
        // Нулевая ось (§7.5): ничего и с `Extend`, как gs; стандарт итога не задаёт
        // (x' в ISO 32000-1 §8.7.4.5.3 — деление на ноль).
        f.gs_reading = Some(GS_ZERO_AXIS);
        return;
    };
    let [u0, tp, u1, tq] = inv.rect(rect_user[0], rect_user[1], rect_user[2], rect_user[3]);
    // t0 = min(max(tp, 0), 1), t1 = max(min(tq, 1), 0) (§7.1 п. 3; NaN — 0 и 1).
    let t0 = if tp.is_nan() { 0.0 } else { tp.clamp(0.0, 1.0) };
    let t1 = if tq.is_nan() { 1.0 } else { tq.clamp(0.0, 1.0) };
    let [d0, d1] = a.domain;
    let dd = d1 - d0;
    // §7.1 п. 5 [2026-11-29]: t·dd + d0 слитно (§18.5).
    let ta = t0.mul_add(f64::from(dd), f64::from(d0)) as f32;
    let tb = t1.mul_add(f64::from(dd), f64::from(d0)) as f32;
    let geo = Geo {
        x0: f64::from(x0),
        y0: f64::from(y0),
        dx: f64::from(dx),
        dy: f64::from(dy),
        u0,
        u1,
    };
    region(f, &geo, m, t0, t1, ta, tb, standard);
    if a.extend[0] && t0 > tp {
        region(f, &geo, m, tp, t0, ta, ta, standard);
    }
    if a.extend[1] && t1 < tq {
        region(f, &geo, m, t1, tq, tb, tb, standard);
    }
}

struct Geo {
    x0: f64,
    y0: f64,
    dx: f64,
    dy: f64,
    u0: f64,
    u1: f64,
}

/// Область v0…v1 (§7.1 п. 4).
#[allow(clippy::too_many_arguments)]
fn region(
    f: &mut Filler<'_, '_, '_>,
    g: &Geo,
    m: &[f32; 6],
    v0: f64,
    v1: f64,
    ta: f32,
    tb: f32,
    standard: bool,
) {
    if f.stopped() {
        return;
    }
    // §18.2 п. 5: точки оси — слитно; сдвиги поперёк и суммы — обычные.
    let (px0, py0) = (g.dx.mul_add(v0, g.x0), g.dy.mul_add(v0, g.y0));
    let (px1, py1) = (g.dx.mul_add(v1, g.x0), g.dy.mul_add(v1, g.y0));
    let user = [
        (px0 + g.dy * g.u0, py0 - g.dx * g.u0),
        (px1 + g.dy * g.u0, py1 - g.dx * g.u0),
        (px1 + g.dy * g.u1, py1 - g.dx * g.u1),
        (px0 + g.dy * g.u1, py0 - g.dx * g.u1),
    ];
    let k = [ta, tb, tb, ta];
    let mut c = [P::default(); 4];
    for (slot, &(x, y)) in c.iter_mut().zip(&user) {
        match to_fixed(m, x, y) {
            Some(p) => *slot = p,
            None => {
                far_region(f, m, user, k);
                return;
            }
        }
    }
    near_region(f, c, k, standard);
}

/// Глубина деления §7.6 у gs: глубже — ошибка gs (предел gs, Р13: дальше — по стандарту).
const GS_FAR_DEPTH: u32 = 32;

/// Текст `pdf.by_standard`: огромная CTM, подрезка частей запасного пути (§20.6).
const STANDARD_FAR_TRIM: &str = "axial shading with corners outside fixed: the colour by ISO 32000-1 §8.7.4.5.3; when trimming the parts of the fallback path gs assigns t to the corners not by their place (the 'quarter' step is ¼ of the path, t is ¾), and the colour differs from the exact one";

/// Текст `pdf.by_standard`: огромная CTM, ошибка единиц gs (§19.7 п. 2).
const STANDARD_FAR: &str = "axial shading with corners outside fixed: drawn by ISO 32000-1 §8.7.4.5.3; gs compares the box in fixed with the corners in pixels and drops the part whole";

/// Точка устройства в `f64` (§7.6).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct D {
    x: f64,
    y: f64,
}

/// §7.6: угол вне `fixed` — углы в `f64` устройства, подрезка §7.4 в `f64`, затем деление
/// на четыре равные части, пока углы части не войдут в `fixed`; часть — обычным путём.
fn far_region(f: &mut Filler<'_, '_, '_>, m: &[f32; 6], user: [(f64, f64); 4], mut k: [f32; 4]) {
    // Порядок как у прямого преобразования §1.2, но в `f64` (замерить: §7.6 порядка
    // слагаемых не называет).
    let [xx, xy, yx, yy, tx, ty] = m.map(f64::from);
    let mut c = user.map(|(x, y)| D {
        x: (x * xx + tx) + if yx != 0.0 { y * yx } else { 0.0 },
        y: (y * yy + ty) + if xy != 0.0 { x * xy } else { 0.0 },
    });
    if c.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        f.far = true;
        return;
    }
    let r = f.r.map(|v| v as f64 / 256.0);
    // §19.7 п. 2: gs берёт здесь рамку `R` в fixed (256 на пиксель) и сравнивает с углами
    // в пикселях; где эта рамка отбрасывает весь кусок, а по стандарту он рисуется, —
    // `pdf.by_standard` (решение координатора по второму кругу, `review.md`: ошибку не
    // повторяем).
    let stretched = f.r.map(|v| v as f64);
    let (mut gc, mut gk) = (c, k);
    let gs_drops = !trim(&mut gc, &mut gk, stretched, false);
    // §7.6 п. 3: деление gs ушло бы до 32-го уровня — `pdf.gs_limit` условием на вход
    // (оценка по ширине части после 31 деления; «ошибки нет» — только ниже границы).
    if !gs_drops && gs_split_too_deep(&gc, stretched) {
        f.far = true;
    }
    // §20.6 (решение координатора по третьему кругу, п. 7): подрезка gs (в `f64` и у
    // частей в `fixed`) назначает углам `t` не по их месту, и цвет расходится с точным
    // (s76-003, s76-004); рисуем по стандарту — `t` идёт за точкой, поперёк — четверть,
    // `pdf.by_standard`, где углы gs другие и часть что-то нарисовала.
    let gs_differs = gs_trim_off(f, c, k, r);
    if !trim(&mut c, &mut k, r, true) {
        return;
    }
    let before = f.canvas.pixels;
    let parts_differ = far_parts(f, (c, k), r);
    if f.canvas.pixels > before {
        if gs_drops {
            f.by_standard = Some(STANDARD_FAR);
        } else if gs_differs || parts_differ {
            f.by_standard = Some(STANDARD_FAR_TRIM);
        }
    }
}

/// Деление gs по §7.6 п. 3 могло бы дойти до 32-го уровня: по одной из осей ширина части
/// после 31 деления, w = (|e₁| + |e₂|)/2³¹ (e₁, e₂ — стороны из угла c0), не меньше
/// 2²³ − (дальний край растянутой рамки `stretched`).
fn gs_split_too_deep(c: &[D; 4], stretched: [f64; 4]) -> bool {
    let levels = f64::from(1u32 << (GS_FAR_DEPTH - 1));
    let limit = f64::from(1u32 << 23);
    let (e1, e2) = (
        (c[1].x - c[0].x, c[1].y - c[0].y),
        (c[3].x - c[0].x, c[3].y - c[0].y),
    );
    let wx = (e1.0.abs() + e2.0.abs()) / levels;
    let wy = (e1.1.abs() + e2.1.abs()) / levels;
    let fx = stretched[0].abs().max(stretched[2].abs());
    let fy = stretched[1].abs().max(stretched[3].abs());
    wx >= limit - fx || wy >= limit - fy
}

/// Часть деления запасного пути: углы в `f64` устройства и их параметры.
type Part = ([D; 4], [f32; 4]);

/// Четыре части (§7.6 п. 3): новые точки — середины сторон и центр (середина отрезка
/// между серединами сторон c0c3 и c1c2); параметр на сторонах c0c3 и c1c2 — свой, на
/// средней линии — среднее в `f32`. Части — у углов c0, c1, c2, c3; у каждой c0 и c3 —
/// начало по оси, c0 и c1 — сторона u0.
fn quarters((c, k): Part) -> [Part; 4] {
    let half = |a: D, b: D| D {
        x: (a.x + b.x) / 2.0,
        y: (a.y + b.y) / 2.0,
    };
    let (m01, m12, m23, m30) = (
        half(c[0], c[1]),
        half(c[1], c[2]),
        half(c[2], c[3]),
        half(c[3], c[0]),
    );
    let o = half(m30, m12);
    let ka = (k[0] + k[1]) * 0.5;
    let kb = (k[3] + k[2]) * 0.5;
    [
        ([c[0], m01, o, m30], [k[0], ka, ka, k[3]]),
        ([m01, c[1], m12, o], [ka, k[1], k[2], ka]),
        ([o, m12, c[2], m23], [ka, k[1], k[2], kb]),
        ([m30, o, m23, c[3]], [k[0], ka, kb, k[3]]),
    ]
}

/// Угол в `fixed`, если обе координаты в [−2²³, 2²³) пикселей (§7.6 п. 3): v·256 с
/// усечением к нулю.
fn fixed_corner(p: D) -> Option<P> {
    const EDGE: f64 = (1u32 << 23) as f64;
    let fits = |v: f64| (-EDGE..EDGE).contains(&v);
    (fits(p.x) && fits(p.y)).then(|| P::new((p.x * 256.0) as i64, (p.y * 256.0) as i64))
}

/// Деление патча запасного пути по стандарту (Р5): части, целиком лежащие за одним краем
/// `r` (пиксели), отбрасываются; часть, вошедшая в `fixed`, рисуется обычным путём с
/// подрезкой «по стандарту»; остальные делятся дальше. Патч делится хотя бы раз. Обход —
/// в глубину явным стеком, уровень стека — [`Filler::enter`], каждая часть —
/// [`Filler::piece`]. Итог — подрезка gs у какой-то нарисованной части дала бы углам цвет
/// дальше уровня ([`gs_trim_off`]).
fn far_parts(f: &mut Filler<'_, '_, '_>, root: Part, r: [f64; 4]) -> bool {
    let outside = |c: &[D; 4]| {
        c.iter().all(|p| p.x < r[0])
            || c.iter().all(|p| p.x > r[2])
            || c.iter().all(|p| p.y < r[1])
            || c.iter().all(|p| p.y > r[3])
    };
    let mut differ = false;
    let Some(nest) = f.enter() else {
        return differ;
    };
    let mut stack = vec![(quarters(root), 0usize, nest)];
    while let Some(top) = stack.last_mut() {
        let Some(&part) = top.0.get(top.1) else {
            stack.pop();
            continue;
        };
        top.1 += 1;
        if !f.piece() {
            return differ;
        }
        let (c, k) = part;
        if outside(&c) {
            continue;
        }
        if let [Some(a), Some(b), Some(d), Some(e)] = c.map(fixed_corner) {
            let fixed = [a, b, d, e];
            let before = f.canvas.pixels;
            near_region(f, fixed, k, true);
            // Р5: подрезку gs проверяем только у части, которая нарисовала пиксели.
            if f.canvas.pixels > before {
                differ |= gs_trim_off(f, fixed, k, f.r);
            }
            if f.stopped() {
                return differ;
            }
            continue;
        }
        let Some(nest) = f.enter() else {
            return differ;
        };
        stack.push((quarters(part), 0, nest));
    }
    differ
}

/// Подрезка gs по `r` у части запасного пути (§7.4, §7.6: `t` угла — не по его месту)
/// даёт какому-то углу цвет, отличный от точного (`t` части аффинно по углам), больше
/// чем на уровень 8 бит (§20.6: у s76-001 так не бывает — gs там равен формуле ±1).
fn gs_trim_off<T: Point>(f: &mut Filler<'_, '_, '_>, c: [T; 4], k: [f32; 4], r: [T::N; 4]) -> bool {
    let (mut gc, mut gk) = (c, k);
    if !trim(&mut gc, &mut gk, r, false) {
        return false;
    }
    // t(p) = k0 + a·(k1 − k0) + b·(k3 − k0), где p − c0 = a·(c1 − c0) + b·(c3 − c0).
    let v = |p: T| (p.get(Axis::X).to_f64(), p.get(Axis::Y).to_f64());
    let (o, e1, e3) = (v(c[0]), v(c[1]), v(c[3]));
    let (ux, uy, wx, wy) = (e1.0 - o.0, e1.1 - o.1, e3.0 - o.0, e3.1 - o.1);
    let det = ux * wy - uy * wx;
    if det == 0.0 {
        return false;
    }
    let (k0, k1, k3) = (f64::from(k[0]), f64::from(k[1]), f64::from(k[3]));
    for (&p, &t) in gc.iter().zip(&gk) {
        let (px, py) = (v(p).0 - o.0, v(p).1 - o.1);
        let a = (px * wy - py * wx) / det;
        let b = (ux * py - uy * px) / det;
        let exact = (k0 + a * (k1 - k0) + b * (k3 - k0)) as f32;
        let (cg, ce) = (f.colors.at(t), f.colors.at(exact));
        let (dg, de) = (f.colors.solid(&cg), f.colors.solid(&ce));
        if dg
            .iter()
            .zip(&de)
            .any(|(&x, &y)| (i32::from(x) - i32::from(y)).abs() > 257)
        {
            return true;
        }
    }
    false
}

/// Обычный путь §7.4: подрезка в `fixed`, патч с прямыми краями.
fn near_region(f: &mut Filler<'_, '_, '_>, mut c: [P; 4], mut k: [f32; 4], standard: bool) {
    if !trim(&mut c, &mut k, f.r, standard) {
        return;
    }
    let ca = f.colors.at(k[0]);
    let cb = if k[1].to_bits() == k[0].to_bits() {
        ca.clone()
    } else {
        f.colors.at(k[1])
    };
    let cc = if k[2].to_bits() == k[1].to_bits() {
        cb.clone()
    } else {
        f.colors.at(k[2])
    };
    let cd = if k[3].to_bits() == k[0].to_bits() {
        ca.clone()
    } else {
        f.colors.at(k[3])
    };
    f.patch(&straight(c, [ca, cb, cc, cd]));
}

/// Патч с прямыми краями: вершины c0…c3 по кругу, цвета вершин.
pub(crate) fn straight(c: [P; 4], col: [Col; 4]) -> Patch {
    let mut p = [[P::default(); 4]; 4];
    p[0][0] = c[0];
    p[3][0] = c[1];
    p[3][3] = c[2];
    p[0][3] = c[3];
    (p[1][0], p[2][0]) = thirds(c[0], c[1]);
    (p[3][1], p[3][2]) = thirds(c[1], c[2]);
    (p[2][3], p[1][3]) = thirds(c[2], c[3]);
    (p[0][2], p[0][1]) = thirds(c[3], c[0]);
    coons(&mut p);
    let [c0, c1, c2, c3] = col;
    Patch {
        p,
        c: [[c0, c3], [c1, c2]],
    }
}

/// Ось координаты угла.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

/// Число координаты: `i64` в `fixed` или `f64` устройства.
trait Num: Copy + PartialOrd {
    fn to_f64(self) -> f64;
}

impl Num for i64 {
    fn to_f64(self) -> f64 {
        self as f64
    }
}

impl Num for f64 {
    fn to_f64(self) -> f64 {
        self
    }
}

/// Угол патча для подрезки §7.4: в `fixed` ([`P`]) или в `f64` устройства ([`D`],
/// §7.6 п. 2).
trait Point: Copy + PartialEq {
    type N: Num;
    /// Запасы правого и нижнего краёв: у шага пополам и у шага на четверть.
    const SLACK: [Self::N; 2];
    fn get(self, axis: Axis) -> Self::N;
    /// `v` правее (ниже) края `edge` больше чем на `slack`.
    fn past(v: Self::N, edge: Self::N, slack: Self::N) -> bool;
    /// Шаг пополам: обе координаты — в середину отрезка к напарнику `to`.
    fn halfway(self, to: Self) -> Self;
    /// Шаг на четверть к напарнику `to` по оси `axis`, поперёк края: новый угол и его
    /// параметр (`k` — свой, `k_to` — напарника); `None` — шага на этом пути нет.
    /// `left_across` — поперечная кромка у левого края; `standard` — вариант по
    /// стандарту (Р6).
    fn quarter(
        self,
        to: Self,
        k: f32,
        k_to: f32,
        axis: Axis,
        left_across: bool,
        standard: bool,
    ) -> Option<(Self, f32)>;
}

impl Point for P {
    type N = i64;
    const SLACK: [i64; 2] = [1, 3];

    fn get(self, axis: Axis) -> i64 {
        match axis {
            Axis::X => self.x,
            Axis::Y => self.y,
        }
    }

    fn past(v: i64, edge: i64, slack: i64) -> bool {
        v > edge.saturating_add(slack)
    }

    fn halfway(self, to: P) -> P {
        P::new(mid(self.x, to.x), mid(self.y, to.y))
    }

    /// По оси края — ¼ пути (середина до середины); вторая координата — так же, кроме
    /// поперечной кромки у левого края в варианте gs: там середина (§7.4, ошибка (б)).
    /// Параметр: у gs — ¾ пути, f32(3·k_н + k)·0,25 с одним округлением суммы, хотя угол
    /// сдвинут на ¼ (§7.4 п. 3, ошибка (а); §18.5); по стандарту идёт за точкой — ¼ пути.
    fn quarter(
        self,
        to: P,
        k: f32,
        k_to: f32,
        axis: Axis,
        left_across: bool,
        standard: bool,
    ) -> Option<(P, f32)> {
        let q = |a: i64, b: i64| mid(a, mid(a, b));
        let (x, y) = (q(self.x, to.x), q(self.y, to.y));
        if standard {
            return Some((P::new(x, y), (3.0 * k + k_to) * 0.25));
        }
        let p = match (left_across, axis) {
            (true, Axis::X) => P::new(x, mid(self.y, to.y)),
            (true, Axis::Y) => P::new(mid(self.x, to.x), y),
            (false, _) => P::new(x, y),
        };
        Some((p, 3.0f32.mul_add(k_to, k) * 0.25))
    }
}

impl Point for D {
    type N = f64;
    const SLACK: [f64; 2] = [0.0001, 0.0003];

    fn get(self, axis: Axis) -> f64 {
        match axis {
            Axis::X => self.x,
            Axis::Y => self.y,
        }
    }

    fn past(v: f64, edge: f64, slack: f64) -> bool {
        v > edge + slack
    }

    fn halfway(self, to: D) -> D {
        D {
            x: (self.x + to.x) / 2.0,
            y: (self.y + to.y) / 2.0,
        }
    }

    /// §7.6 п. 2: шага на четверть в `f64` нет — он не принимается никогда (точка на ¾
    /// пути лежит дальше середины, а середина уже не за краем с запасом).
    fn quarter(self, _: D, _: f32, _: f32, _: Axis, _: bool, _: bool) -> Option<(D, f32)> {
        None
    }
}

/// Край рамки.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Кромки: пары (угол, напарник). Поперечные — углы на одном конце оси, напарник — на
/// другом конце той же стороны; продольные — углы одной стороны, напарник — на другой
/// стороне того же конца.
const ACROSS: [[(usize, usize); 2]; 2] = [[(0, 1), (3, 2)], [(1, 0), (2, 3)]];
const ALONG: [[(usize, usize); 2]; 2] = [[(0, 3), (1, 2)], [(3, 0), (2, 1)]];

/// Шаги круга §7.4 п. 4 по оси: край и кромка (поперечная — `true`).
const X_STEPS: [(Side, bool); 4] = [
    (Side::Left, true),
    (Side::Right, true),
    (Side::Left, false),
    (Side::Right, false),
];
const Y_STEPS: [(Side, bool); 4] = [
    (Side::Top, false),
    (Side::Bottom, false),
    (Side::Top, true),
    (Side::Bottom, true),
];

/// Предел кругов подрезки: у патча круги кончаются за несколько проходов; предел
/// бережёт от зацикливания на произвольной четвёрке углов.
const TRIM_ROUNDS: u32 = 4096;

/// Подрезка патча рамкой `r` = `[x0, y0, x1, y1]` (`research/26` §7.4; в `f64` — §7.6
/// п. 2): от патча отрезаются полосы, целиком лежащие за краем. `false` — рисовать
/// нечего. `standard` — вариант по стандарту (Р6): на шаге четверти параметр идёт за
/// точкой (¼), вторая координата — тоже ¼; иначе — как gs, с ошибками (а) и (б).
fn trim<T: Point>(c: &mut [T; 4], k: &mut [f32; 4], r: [T::N; 4], standard: bool) -> bool {
    // Пустая `R` отдельно не проверяется: пикселей за ней нет, а итог подрезки задан
    // проверками круга (снимок «до», `measurements.md`, шаг 4–5).
    let [x0, y0, x1, y1] = r;
    for _ in 0..TRIM_ROUNDS {
        let mut moved = false;
        for (axis, lo, hi, steps) in [(Axis::X, x0, x1, X_STEPS), (Axis::Y, y0, y1, Y_STEPS)] {
            if c.iter().all(|p| p.get(axis) <= lo) || c.iter().all(|p| p.get(axis) >= hi) {
                return false;
            }
            for (side, across) in steps {
                moved |= trim_side(c, k, r, side, across, standard);
            }
        }
        if !moved {
            break;
        }
    }
    true
}

/// Подрезка одной кромки с края `side` (§7.4 пп. 2–3): кромка, оба угла которой за
/// краем, переносится к напарникам — сначала пополам, затем на четверть, пока новые
/// точки за краем с запасом. Параметр считается по той же формуле и у продольной
/// кромки: у патча её напарники с тем же параметром, и он не меняется (снимок «до» —
/// `measurements.md`, шаг 4–5). Итог — угол сдвинулся.
fn trim_side<T: Point>(
    c: &mut [T; 4],
    k: &mut [f32; 4],
    r: [T::N; 4],
    side: Side,
    across: bool,
    standard: bool,
) -> bool {
    let [x0, y0, x1, y1] = r;
    let (axis, edge, far) = match side {
        Side::Left => (Axis::X, x0, false),
        Side::Right => (Axis::X, x1, true),
        Side::Top => (Axis::Y, y0, false),
        Side::Bottom => (Axis::Y, y1, true),
    };
    // За краем: слева и сверху — строго меньше края, справа и снизу — больше края с
    // запасом (`None` — без запаса).
    let out = |p: T, slack: Option<T::N>| {
        let v = p.get(axis);
        match (far, slack) {
            (false, _) => v < edge,
            (true, None) => v > edge,
            (true, Some(s)) => T::past(v, edge, s),
        }
    };
    let pairs = if across { ACROSS } else { ALONG };
    let beyond = |c: &[T; 4], pair: &[(usize, usize); 2], slack: Option<T::N>| {
        pair.iter()
            .all(|&(i, _)| c.get(i).is_some_and(|&p| out(p, slack)))
    };
    let Some(&pair) = pairs.iter().find(|pair| beyond(c, pair, None)) else {
        return false;
    };
    let [half_slack, quarter_slack] = T::SLACK;
    let mut moved = false;
    for (quarter, slack) in [(false, half_slack), (true, quarter_slack)] {
        loop {
            let (mut next, mut next_k) = (*c, *k);
            for &(i, j) in &pair {
                let (Some(&a), Some(&b), Some(&ka), Some(&kb)) =
                    (c.get(i), c.get(j), k.get(i), k.get(j))
                else {
                    return moved;
                };
                let step = if quarter {
                    a.quarter(b, ka, kb, axis, across && side == Side::Left, standard)
                } else {
                    Some((a.halfway(b), (ka + kb) * 0.5))
                };
                let Some((p, kp)) = step else {
                    return moved;
                };
                if let Some(slot) = next.get_mut(i) {
                    *slot = p;
                }
                if let Some(slot) = next_k.get_mut(i) {
                    *slot = kp;
                }
            }
            if next == *c || !beyond(&next, &pair, Some(slack)) {
                break;
            }
            (*c, *k) = (next, next_k);
            moved = true;
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §7.4: точка слева от R сдвигается к середине, пока середина левее; четверть
    /// сдвигает точку на ¼, а `t` — на ¾ (ошибка gs), «ст.» — на ¼.
    #[test]
    fn trim_left_pair() {
        let r = [100 * 256, 0, 200 * 256, 200 * 256];
        let base = [
            P::new(0, 0),
            P::new(0, 150 * 256),
            P::new(150 * 256, 150 * 256),
            P::new(150 * 256, 0),
        ];
        // Ось вдоль y (v), поперёк — x: левая пара по x — «повёрнутая» (0, 1).
        let mut c = base;
        let mut k = [0.0, 1.0, 1.0, 0.0];
        assert!(trim(&mut c, &mut k, r, false));
        assert!(c[0].x < r[0] && c[0].x >= r[0] - 3 * 256 * 38);
        // У «повёрнутой» пары t вдоль c0–c3 не меняется.
        assert_eq!(k, [0.0, 1.0, 1.0, 0.0]);
        // Ось вдоль x: «прямая» пара (0, 3) левее R.
        let mut c = [
            P::new(0, 0),
            P::new(150 * 256, 0),
            P::new(150 * 256, 150 * 256),
            P::new(0, 150 * 256),
        ];
        let mut k = [0.0, 1.0, 1.0, 0.0];
        let mut cs = c;
        let mut ks = k;
        assert!(trim(&mut c, &mut k, r, false));
        assert!(trim(&mut cs, &mut ks, r, true));
        assert_eq!(c[0].x, cs[0].x);
        // 0 → 75 → 112,5 (≥ 100: стоп середин) → четверть 0..75: 75 + 18,75 = 93,75.
        assert_eq!(c[0].x, 24000);
        assert_eq!(k[0], 0.5 + 0.375);
        assert_eq!(ks[0], 0.5 + 0.125);
    }

    /// Страница 200×200 пт: осевой CMYK по оси (0, 50)–(0, 150) под содержимым `content`.
    fn axial_page(content: &str) -> Vec<u8> {
        use ifpdf_cos::testing::{CATALOG, PAGES, document};
        let stream = format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        );
        document(&[
            CATALOG.to_vec(),
            PAGES.to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
              /Resources << /Shading << /Sh0 5 0 R >> >> /Contents 4 0 R >>"
                .to_vec(),
            stream.into_bytes(),
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 50 0 150] \
              /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] \
              /C0 [.2 0 0 0] /C1 [.8 0 0 0] /N 1 >> >>"
                .to_vec(),
        ])
    }

    /// Кусков шейдинга и отсчётов на странице и итог рендера при пределе `limit`.
    fn pieces(pdf: &[u8], limit: u64) -> (u64, u64, Result<crate::Rendered, crate::Error>) {
        let doc = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(pdf.to_vec()),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let mut o = crate::Options::new(72);
        o.limits.shade_pieces = limit;
        let (r, spent, _) = crate::render_measured(&doc, &page, &o);
        (spent.shade_pieces, spent.pixels, r)
    }

    /// Р5: каждая часть деления дальнего пути — кусок в счёт `shade_pieces`. При s = 10¹⁰ и
    /// 72 dpi патч шириной около 4·10¹² пикселей входит в fixed (±2²³) не раньше 18-го
    /// уровня деления: обход в глубину проходит до первой нарисованной части не меньше 18
    /// частей, и при пределе 16 рендер кончается `Error::Limit("shade_pieces")`, не записав
    /// ни одного отсчёта.
    #[test]
    fn far_parts_count_as_pieces() {
        let far = axial_page("10000000000 0 -10000000000 1 0 0 cm /Sh0 sh");
        let (spent, pixels, r) = pieces(&far, 16);
        match r {
            Err(crate::Error::Limit { what, .. }) => assert_eq!(what, "shade_pieces"),
            other => panic!("{:?}", other.map(|_| spent)),
        }
        assert_eq!(pixels, 0);
    }
}

#[cfg(test)]
#[path = "axial_snap.rs"]
mod snap;
