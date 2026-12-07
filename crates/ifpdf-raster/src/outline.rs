//! Путь устройства в `fixed`: спрямление (§3) и охранная рамка (Р4). Итог — подпути
//! ломаными; ребро — отрезок между соседними точками подпутя и неявное замыкание.

use crate::fixed::to_fixed;
use crate::flatten::{self, FPoint};
use crate::guard::{Frame, inside};
use crate::limits::{Error, Limits, check, reserve};
use crate::path::{DPoint, Item, Path};

/// Способ спрямления (§3.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Method {
    /// Точная выборка с поправкой концов (заливка до 50 подпутей, любая обтравка).
    Exact,
    /// Деление пополам с полом (заливка больше 50 подпутей).
    Bisect,
}

/// Рамка в `fixed`: [x0, x1] × [y0, y1].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FBox {
    pub(crate) x0: i64,
    pub(crate) y0: i64,
    pub(crate) x1: i64,
    pub(crate) y1: i64,
}

impl FBox {
    fn point(p: FPoint) -> FBox {
        FBox {
            x0: p.0,
            y0: p.1,
            x1: p.0,
            y1: p.1,
        }
    }

    fn add(&mut self, p: FPoint) {
        self.x0 = self.x0.min(p.0);
        self.y0 = self.y0.min(p.1);
        self.x1 = self.x1.max(p.0);
        self.y1 = self.y1.max(p.1);
    }
}

/// Точка ломаной в памяти: координаты `fixed` по 32 бита — их и даёт `to_fixed`, а
/// спрямление не выходит за рамку опорных точек. Счёт — в [`FPoint`] ([`wide`]).
pub(crate) type Stored = (i32, i32);

/// Точка для счёта.
pub(crate) fn wide(p: Stored) -> FPoint {
    (i64::from(p.0), i64::from(p.1))
}

/// Точка в память; значения вне 32 бит сюда не приходят, зажим — без паники.
fn store(p: FPoint) -> Stored {
    let narrow = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (narrow(p.0), narrow(p.1))
}

/// Подпути ломаными в `fixed`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Outline {
    pub(crate) points: Vec<Stored>,
    /// Конец подпутя в `points` (не включительно), по порядку.
    pub(crate) ends: Vec<usize>,
    /// Рамка исходного пути с опорными точками кривых (§4.2 п. 1).
    pub(crate) source: Option<FBox>,
}

impl Outline {
    /// Подпути: срезы точек.
    pub(crate) fn subpaths(&self) -> impl Iterator<Item = &[Stored]> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let sub = self.points.get(start..end).unwrap_or_default();
            start = end;
            sub
        })
    }

    /// Рёбер: у подпутя из m точек — m (m − 1 отрезков и замыкание).
    pub(crate) fn edges(&self) -> usize {
        self.points.len()
    }

    /// Оценка байтов: точки и концы подпутей.
    pub(crate) fn memory(&self) -> u64 {
        (self.points.capacity() * size_of::<Stored>() + self.ends.capacity() * size_of::<usize>())
            as u64
    }

    /// Рамка спрямлённого пути.
    pub(crate) fn bounds(&self) -> Option<FBox> {
        let mut points = self.points.iter();
        let mut b = FBox::point(wide(*points.next()?));
        for p in points {
            b.add(wide(*p));
        }
        Some(b)
    }
}

fn fix(p: DPoint) -> FPoint {
    (i64::from(to_fixed(p.0)), i64::from(to_fixed(p.1)))
}

/// Приёмник точек: счёт или запись.
trait Points {
    fn push(&mut self, p: FPoint);
    /// Точки спрямления кривой в `fixed` после P₀.
    fn curve(&mut self, p: &[FPoint; 4], k: u32, method: Method);
    /// Счёт перешёл предел: обход можно прекратить.
    fn over(&self) -> bool {
        false
    }
}

/// Счёт точек с пределом: кривая в `fixed` — числом точек в замкнутой форме, без
/// обхода. За пределом счёт замирает (Р11): обход дальше только досчитывает рамку
/// исходного пути (§4.2) — невидимый путь сверх предела не даёт отказа.
struct Count {
    points: u64,
    limit: u64,
}

impl Points for Count {
    fn push(&mut self, _: FPoint) {
        if !self.over() {
            self.points = self.points.saturating_add(1);
        }
    }

    fn curve(&mut self, p: &[FPoint; 4], k: u32, method: Method) {
        if self.over() {
            return;
        }
        let n = match method {
            Method::Exact => flatten::exact_count(p, k as i32),
            Method::Bisect => 1u64.checked_shl(k).unwrap_or(u64::MAX),
        };
        self.points = self.points.saturating_add(n);
    }

    fn over(&self) -> bool {
        self.points > self.limit
    }
}

impl Points for Vec<Stored> {
    fn push(&mut self, p: FPoint) {
        Vec::push(self, store(p));
    }

    fn curve(&mut self, p: &[FPoint; 4], k: u32, method: Method) {
        match method {
            Method::Exact => flatten::exact(p, k as i32, &mut |q| Points::push(self, q)),
            Method::Bisect => flatten::bisect(p, k, &mut |q| Points::push(self, q)),
        }
    }
}

/// Обход пути с выбранным приёмником: одни и те же решения при счёте и при записи.
struct Walk<'a, P: Points> {
    frame: &'a Frame,
    method: Method,
    f: i64,
    out: P,
    /// Последняя точка в устройстве: начало следующего ребра.
    at: DPoint,
    source: Option<FBox>,
}

impl<P: Points> Walk<'_, P> {
    fn note(&mut self, p: FPoint) {
        match &mut self.source {
            Some(b) => b.add(p),
            None => self.source = Some(FBox::point(p)),
        }
    }

    /// Точка подпутя в `fixed`: в диапазоне — как есть, иначе прижатая к рамке.
    fn place(&self, p: DPoint) -> FPoint {
        if inside(p) {
            fix(p)
        } else {
            fix(self.frame.clamp(p))
        }
    }

    fn start(&mut self, p: DPoint) {
        let q = self.place(p);
        self.note(q);
        self.out.push(q);
        self.at = p;
    }

    fn line(&mut self, q: DPoint) {
        let p = self.at;
        self.at = q;
        if inside(p) && inside(q) {
            let q = fix(q);
            self.note(q);
            self.out.push(q);
            return;
        }
        // Своё правило Р4: ребро с концом за ±2²³ — через рамку.
        if inside(p) && self.frame.clamp(p) != p {
            let start = fix(self.frame.clamp(p));
            self.note(start);
            self.out.push(start);
        }
        let frame = *self.frame;
        let mut points = Vec::new();
        frame.clip(p, q, &mut |point| points.push(fix(point)));
        // Конец в диапазоне, но за рамкой: от рамки обратно к нему, чтобы следующее
        // ребро внутри диапазона пошло без рамки. Этот кусок лежит вне рамки.
        if inside(q) && frame.clamp(q) != q {
            points.push(fix(q));
        }
        for point in points {
            self.note(point);
            self.out.push(point);
        }
    }

    fn curve(&mut self, c1: DPoint, c2: DPoint, c3: DPoint) {
        let p0 = self.at;
        if [p0, c1, c2, c3].iter().all(|p| inside(*p)) {
            let p = [fix(p0), fix(c1), fix(c2), fix(c3)];
            for q in &p {
                self.note(*q);
            }
            let k = flatten::split_depth(&p, self.f);
            self.out.curve(&p, k, self.method);
            self.at = c3;
            return;
        }
        // Счёт уже за пределом: рамке исходного пути хватает опорных точек, прижатых к
        // охранной рамке (она не меньше рамки ломаной), — без спрямления в `f64`.
        if self.out.over() {
            for q in [c1, c2, c3] {
                let q = fix(self.frame.clamp(q));
                self.note(q);
            }
            self.at = c3;
            return;
        }
        // Своё правило Р4: опорная точка за ±2²³ — спрямление в `f64`, рёбра через рамку.
        let far = [p0, c1, c2, c3];
        let k = flatten::far_samples(&far, self.f);
        let n = 1u32 << k;
        for i in 1..=n {
            let point = if i == n {
                c3
            } else {
                flatten::far_point(&far, f64::from(i) / f64::from(n))
            };
            self.line(point);
        }
    }
}

/// Счёт до записи (Р11): точек подпутей и рамка исходного пути с опорными точками
/// кривых (§4.2 п. 1).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    pub(crate) points: u64,
    pub(crate) source: Option<FBox>,
    limit: u64,
}

impl Plan {
    /// Предел `edges`: за пределом `need` — счёт в момент, когда он замер, не весь путь.
    /// Проверяется после §4.2: путь, который обтравку не задевает, отказа не даёт.
    pub(crate) fn check(&self) -> Result<(), Error> {
        check("edges", self.points, self.limit)
    }

    /// Байтов записи точек и концов `subpaths` подпутей.
    pub(crate) fn memory(&self, subpaths: usize) -> u64 {
        self.points
            .saturating_mul(size_of::<Stored>() as u64)
            .saturating_add((subpaths as u64).saturating_mul(size_of::<usize>() as u64))
    }
}

/// Счёт рёбер — без записи точек; кривые считаются в замкнутой форме. Рамка исходного
/// пути досчитывается и за пределом `edges` (ревью диффа правок части 1, п. 3).
pub(crate) fn plan(
    path: &Path,
    method: Method,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Plan {
    let limit = limits.edges as u64;
    let mut count = Walk {
        frame,
        method,
        f: flatten::tolerance(flatness),
        out: Count { points: 0, limit },
        at: (0.0, 0.0),
        source: None,
    };
    for sub in &path.subpaths {
        walk(&mut count, sub.start, &sub.items, sub.closed);
    }
    Plan {
        points: count.out.points,
        source: count.source,
        limit,
    }
}

/// Запись точек по счёту `plan` (Р11: до выделения).
pub(crate) fn write(
    path: &Path,
    plan: &Plan,
    method: Method,
    flatness: f64,
    frame: &Frame,
) -> Result<Outline, Error> {
    let mut points = Vec::new();
    reserve(&mut points, plan.points as usize)?;
    let mut ends = Vec::new();
    reserve(&mut ends, path.subpaths.len())?;
    let mut write = Walk {
        frame,
        method,
        f: flatten::tolerance(flatness),
        out: points,
        at: (0.0, 0.0),
        source: None,
    };
    for sub in &path.subpaths {
        walk(&mut write, sub.start, &sub.items, sub.closed);
        ends.push(write.out.len());
    }
    Ok(Outline {
        points: write.out,
        ends,
        source: write.source,
    })
}

/// Путь в `fixed`: сначала счёт рёбер и предел, затем запись (для тестов).
#[cfg(test)]
pub(crate) fn outline(
    path: &Path,
    method: Method,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<Outline, Error> {
    let plan = plan(path, method, flatness, frame, limits);
    plan.check()?;
    write(path, &plan, method, flatness, frame)
}

/// Обход подпутя.
fn walk<P: Points>(w: &mut Walk<'_, P>, start: DPoint, items: &[Item], closed: bool) {
    w.start(start);
    for item in items {
        match *item {
            Item::Line(q) => w.line(q),
            Item::Curve(c1, c2, c3) => w.curve(c1, c2, c3),
        }
    }
    // Неявное замыкание при заливке — отрезок от последней точки к первой (§2). Если
    // один из его концов за диапазоном, оно идёт через рамку явно, как любое ребро.
    if closed || !inside(start) || !inside(w.at) {
        w.line(start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

    fn frame() -> Frame {
        Frame::new(100, 100).unwrap()
    }

    /// Счёт рёбер до записи равен записанному; предел `edges` — до выделения.
    #[test]
    fn count_matches_points_and_limit_applies() {
        let mut p = Path::new(ID);
        p.move_to(10.0, 10.0);
        p.curve_to(90.0, 10.0, 90.0, 90.0, 10.0, 90.0);
        p.line_to(1e9, 50.0);
        p.close();
        let o = outline(&p, Method::Exact, 1.0, &frame(), &Limits::default()).unwrap();
        let edges = o.edges();
        let limits = Limits {
            edges: edges - 1,
            ..Limits::default()
        };
        let err = outline(&p, Method::Exact, 1.0, &frame(), &limits).unwrap_err();
        assert_eq!(
            err,
            Error::Limit {
                what: "edges",
                need: edges as u64,
                limit: edges as u64 - 1
            }
        );
        let limits = Limits {
            edges,
            ..Limits::default()
        };
        assert!(outline(&p, Method::Exact, 1.0, &frame(), &limits).is_ok());
    }

    /// Счёт рёбер кривой — в замкнутой форме, и за пределом обход останавливается:
    /// путь из тысячи кривых с большим k отказывает тем же счётом, что путь из одной
    /// (дальше первой кривой счёт не идёт). Замкнутая форма равна записанному.
    #[test]
    fn count_stops_at_limit() {
        let curves = |n: usize| {
            let mut p = Path::new(ID);
            p.move_to(0.0, 0.0);
            for _ in 0..n {
                p.curve_to(1e6, 1e6, -1e6, 1e6, 0.0, 0.0);
            }
            p
        };
        let limits = Limits {
            edges: 1000,
            ..Limits::default()
        };
        for method in [Method::Exact, Method::Bisect] {
            let one = outline(&curves(1), method, 1.0, &frame(), &limits).unwrap_err();
            let many = outline(&curves(1000), method, 1.0, &frame(), &limits).unwrap_err();
            assert_eq!(one, many);
            let Error::Limit { need, .. } = one;
            let all = outline(&curves(1), method, 1.0, &frame(), &Limits::default()).unwrap();
            assert_eq!(need, all.edges() as u64);
            assert!(need > 4000);
        }
    }

    /// Закрытый подпуть получает отрезок-замыкание; рамка исходного пути — с опорными
    /// точками кривых.
    #[test]
    fn closed_subpath_and_source_box() {
        let mut p = Path::new(ID);
        p.move_to(10.0, 10.0);
        p.curve_to(10.0, -20.0, 30.0, -20.0, 30.0, 10.0);
        p.close();
        let o = outline(&p, Method::Bisect, 1.0, &frame(), &Limits::default()).unwrap();
        assert_eq!(o.points.first(), o.points.last());
        let source = o.source.unwrap();
        assert_eq!(source.y0, -20 * 256);
        assert!(o.bounds().unwrap().y0 > source.y0);
    }
}
