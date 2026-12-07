//! Заливка (§4): диапазон строк от обтравки (§4.2), записи строк (§4.3), путь нулевой
//! высоты (§4.4), сортировка и правило заполнения (§4.5), закраска построчно или
//! цепочками с трапециями (§4.6). Правило покрытия — «любая часть пикселя» по §4 или
//! «центр» (бриф Р6, Р16).
//!
//! Всё, что растёт по данным, считается до выделения (бриф Р11): рёбра — при
//! спрямлении ([`crate::outline`]), записи строк — здесь, до их построения.

use crate::flatten::{self, FPoint};
use crate::guard::Frame;
use crate::limits::{Error, Limits, Work, check, reserve};
#[cfg(test)]
use crate::outline::outline;
use crate::outline::{FBox, Method, Outline, Stored, plan, wide, write};
use crate::path::Path;
use crate::region::{Area, Builder, PixelRect, Runs};

/// The fill rule (§4.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rule {
    /// Non-zero: `f`, `W`.
    NonZero,
    /// Even-odd: `f*`, `W*`.
    EvenOdd,
}

/// The coverage rule (brief R6, R16).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Coverage {
    /// 'Any part of the pixel' — the gs fill in PDF by §4.
    AnyPart,
    /// The pixel centre — the gs fill with adjustment 0 (`research/25` §20): an outline glyph
    /// outside the cache and the text clip. Edge points are at row centres (§20.5); per row a pixel
    /// is painted when L < x_c ≤ R (§20.6), by trapezoids when X_L ≤ x_c < X_R (§20.7).
    Center,
}

/// A variant of painting an object (measurement S1-20, step 5v, `measurements.md` 'Coverage under
/// transparency'): gs paints an object in a transparent state differently from an opaque one. The
/// caller knows the state and chooses; without transparency — [`Variant::Opaque`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Variant {
    /// As without transparency: the area by §4.1 (trapezoids, except a path with curves at flatness
    /// < 1), a thin line by `research/22` §4.2.
    #[default]
    Opaque,
    /// Under transparency: the area per row (§4.6) for any path; a thin line without extra pixels
    /// at the ends, the body — pixel ⌈X⌉ − 1 (without the 1/256 shift).
    Transparent,
}

/// A path fill: rule, coverage, tolerance, clip, guard box, limits.
#[derive(Clone, Copy, Debug)]
pub struct Fill<'a> {
    pub rule: Rule,
    pub coverage: Coverage,
    /// The painting variant ([`Variant`]).
    pub variant: Variant,
    /// The flatness of the graphics state before the common clamp (§3.1).
    pub flatness: f64,
    /// The clip at the moment of painting together with the default clip (§1.6, §5.4).
    pub clip: &'a Area,
    pub frame: &'a Frame,
    pub limits: &'a Limits,
}

/// The pixels of a path fill inside the clip (§4, §5.4) and the work.
///
/// Path curves with up to 50 subpaths are flattened by exact sampling, with more than 50 by
/// bisection (§3.3). The painting variant is per row if the path has curves and the flatness after
/// the clamp is less than 1, or the object is under transparency ([`Variant::Transparent`]),
/// otherwise chains with trapezoids (§4.1).
pub fn fill(path: &Path, fill: &Fill<'_>) -> Result<(Runs, Work), Error> {
    fill_keep(path, fill, None)
}

/// The pixels of double painting ([`fill_twice`]): `(row, column)`.
pub type Twice = Vec<(i32, i32)>;

/// [`fill`] and the pixels that the per-row variant paints more than once (`research/27` §17.2 item
/// 3, §17.3; brief S1-39, R4 — for the gs mode): `(row, column)` once for each extra hit of a row
/// segment (a triple one — two entries), in ascending order, only inside the clip. Outside the
/// per-row variant the list is empty. The pixels and the work are as in [`fill`]; the list memory
/// is no more than the number of row segments.
pub fn fill_twice(path: &Path, fill: &Fill<'_>) -> Result<(Runs, Work, Twice), Error> {
    let mut twice = Vec::new();
    let (runs, work) = fill_keep(path, fill, Some(&mut twice))?;
    Ok((runs, work, twice))
}

/// [`fill`]; `keep` — куда отдать пиксели двойного нанесения ([`fill_twice`]).
fn fill_keep(
    path: &Path,
    fill: &Fill<'_>,
    keep: Option<&mut Vec<(i32, i32)>>,
) -> Result<(Runs, Work), Error> {
    let method = if path.subpaths_len() <= 50 {
        Method::Exact
    } else {
        Method::Bisect
    };
    let plan = plan(path, method, fill.flatness, fill.frame, fill.limits);
    // §4.2 п. 2 — до предела рёбер, записи точек и спрямления: путь, который обтравку не
    // задевает, не стоит работы и отказа не даёт.
    if !plan
        .source
        .is_some_and(|source| reaches(&source, fill.clip))
    {
        return Ok((Runs::default(), Work::default()));
    }
    plan.check()?;
    check("work", plan.points, fill.limits.work)?;
    check(
        "memory",
        plan.memory(path.subpaths_len()),
        fill.limits.memory,
    )?;
    let outline = write(path, &plan, method, fill.flatness, fill.frame)?;
    if fill.variant == Variant::Transparent
        && let Some(rect) = rectangle(&outline)
    {
        return rect_pixels(&outline, &rect, fill);
    }
    let paint = if fill.variant == Variant::Transparent
        || (path.is_curved() && flatten::clamped(fill.flatness) < 1.0)
    {
        Paint::Rows
    } else {
        Paint::Chains
    };
    pixels_keep(&outline, fill, paint, keep)
}

/// Путь под прозрачностью — прямоугольник (`research/27` §17.2 п. 1): один подпуть из
/// четырёх точек со сторонами по осям и ненулевой площадью (повторы точек пропускаются);
/// его рамка в `fixed`.
fn rectangle(o: &Outline) -> Option<FBox> {
    if o.ends.len() != 1 {
        return None;
    }
    let mut pts: Vec<FPoint> = Vec::with_capacity(5);
    for &p in &o.points {
        let p = wide(p);
        if pts.last() != Some(&p) {
            if pts.len() == 5 {
                return None;
            }
            pts.push(p);
        }
    }
    if pts.len() == 5 && pts.first() == pts.last() {
        pts.pop();
    }
    let [a, b, c, d] = pts[..] else {
        return None;
    };
    // Стороны по очереди вертикальные и горизонтальные (или наоборот), без нулевых.
    let side = |a: FPoint, b: FPoint| match (a.0 == b.0, a.1 == b.1) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        _ => None,
    };
    let first = side(a, b)?;
    for (i, (p, q)) in [(b, c), (c, d), (d, a)].into_iter().enumerate() {
        if side(p, q)? != (first + i + 1) % 2 {
            return None;
        }
    }
    let (xs, ys) = (pts.iter().map(|p| p.0), pts.iter().map(|p| p.1));
    Some(FBox {
        x0: xs.clone().min()?,
        y0: ys.clone().min()?,
        x1: xs.max()?,
        y1: ys.max()?,
    })
}

/// Пиксели прямоугольника под прозрачностью: «любая часть» — [⌊x₀⌋, ⌈x₁⌉) ×
/// [⌊y₀⌋, ⌈y₁⌉); по центру — центр в [x₀, x₁) × [y₀, y₁) (`research/27` §17.2 п. 1,
/// §17.4 п. 4). Строки строятся только внутри внешней рамки обтравки, память — под
/// пределом `memory` до выделения.
fn rect_pixels(o: &Outline, r: &FBox, fill: &Fill<'_>) -> Result<(Runs, Work), Error> {
    let (x0, y0, x1, y1) = match fill.coverage {
        Coverage::AnyPart => (
            r.x0.div_euclid(256),
            r.y0.div_euclid(256),
            ceil256(r.x1),
            ceil256(r.y1),
        ),
        Coverage::Center => (
            ceil256(r.x0 - 128),
            ceil256(r.y0 - 128),
            ceil256(r.x1 - 128),
            ceil256(r.y1 - 128),
        ),
    };
    let outer = fill.clip.outer();
    let rect = PixelRect {
        x0: x0.max(i64::from(outer.x0)).min(i64::from(outer.x1)) as i32,
        y0: y0.max(i64::from(outer.y0)).min(i64::from(outer.y1)) as i32,
        x1: x1.min(i64::from(outer.x1)).max(i64::from(outer.x0)) as i32,
        y1: y1.min(i64::from(outer.y1)).max(i64::from(outer.y0)) as i32,
    };
    let mut work = Work {
        edges: o.edges(),
        records: 0,
        memory: o.memory(),
        double: 0,
    };
    if rect.is_empty() {
        return Ok((Runs::default(), work));
    }
    // Строка множества — начало (4 байта) и отрезок (8 байт).
    let rows = u64::from(rect.y1.abs_diff(rect.y0));
    let need = work
        .memory
        .saturating_add(rows.saturating_add(1).saturating_mul(12));
    check("memory", need, fill.limits.memory)?;
    let built = Runs::from_rect(&rect);
    let runs = fill.clip.cut(&built);
    work.memory = work
        .memory
        .saturating_add(built.memory())
        .saturating_add(runs.memory());
    Ok((runs, work))
}

/// Вариант закраски (§4.1, §4.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Paint {
    /// Каждая строка — своими отрезками.
    Rows,
    /// Цепочки строк, внутренние строки — трапециями.
    Chains,
}

/// Пиксели спрямлённого пути внутри обтравки `fill.clip`.
pub(crate) fn pixels(o: &Outline, fill: &Fill<'_>, paint: Paint) -> Result<(Runs, Work), Error> {
    pixels_keep(o, fill, paint, None)
}

/// [`pixels`]; `keep` — пиксели двойного нанесения ([`fill_twice`]).
fn pixels_keep(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    keep: Option<&mut Vec<(i32, i32)>>,
) -> Result<(Runs, Work), Error> {
    let mut work = Work {
        edges: o.edges(),
        records: 0,
        memory: o.memory(),
        double: 0,
    };
    // Номер ребра — 32 бита; рёбер больше 2³² − 1 предел не пропускает.
    check("edges", o.edges() as u64, u64::from(u32::MAX))?;
    let runs = match fill.coverage {
        Coverage::AnyPart => any_part(o, fill, paint, &mut work, keep)?,
        Coverage::Center => center(o, fill, paint, &mut work)?,
    };
    let runs = fill.clip.cut(&runs);
    work.memory = work.memory.saturating_add(runs.memory());
    Ok((runs, work))
}

/// Внешняя рамка обтравки в `fixed`.
fn fixed_box(rect: &PixelRect) -> FBox {
    FBox {
        x0: i64::from(rect.x0) * 256,
        y0: i64::from(rect.y0) * 256,
        x1: i64::from(rect.x1) * 256,
        y1: i64::from(rect.y1) * 256,
    }
}

/// §4.2 п. 2: рамка исходного пути `source` пересекается с внешней рамкой обтравки
/// не меньше чем на «минус пиксель» (запас в полпикселя с каждой стороны); иначе не
/// рисуется ничего. Рамка внутри внутренней рамки обтравки пересекается с ней всегда.
pub(crate) fn reaches(source: &FBox, clip: &Area) -> bool {
    let clip = fixed_box(&clip.outer());
    let (x0, x1) = (source.x0.max(clip.x0), source.x1.min(clip.x1));
    let (y0, y1) = (source.y0.max(clip.y0), source.y1.min(clip.y1));
    x0 - 128 < x1 + 128 && y0 - 128 < y1 + 128
}

/// ⌈v/256⌉.
fn ceil256(v: i64) -> i64 {
    -(-v).div_euclid(256)
}

/// Отрезок строки [L, R] в `fixed` красит столбцы ⌊L/256⌋ … ⌈R/256⌉ − 1 (§4.6).
fn columns(l: i32, r: i32) -> (i64, i64) {
    (i64::from(l).div_euclid(256), ceil256(i64::from(r)))
}

/// Строки диапазона заливки [b, end) (§4.2).
#[derive(Clone, Copy, Debug)]
struct Range {
    b: i64,
    end: i64,
}

impl Range {
    fn contains(&self, row: i32) -> bool {
        (self.b..self.end).contains(&i64::from(row))
    }
}

/// Запись строки (§4.3): L ≤ R в `fixed`, направление (+1 вниз, −1 вверх, 0 нет),
/// номера рёбер, давших L и R.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rec {
    row: i32,
    l: i32,
    r: i32,
    nl: u32,
    nr: u32,
    dir: i8,
}

/// Отрезок строки после правила заполнения и слияния (§4.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Span {
    row: i32,
    l: i32,
    r: i32,
    nl: u32,
    nr: u32,
}

fn any_part(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    work: &mut Work,
    keep: Option<&mut Vec<(i32, i32)>>,
) -> Result<Runs, Error> {
    let (Some(bounds), Some(source)) = (o.bounds(), o.source) else {
        return Ok(Runs::default());
    };
    let clip = fixed_box(&fill.clip.outer());
    if bounds.y0 == bounds.y1 {
        return zero_height(o, &bounds, &clip, work);
    }
    // §4.2 п. 2: рамка исходного пути внутри внутренней рамки обтравки — обтравка на
    // диапазон не влияет; иначе пересечение с внешней рамкой.
    let inner = fill.clip.inner().map(|rect| fixed_box(&rect));
    let inside = inner.is_some_and(|r| {
        source.x0 >= r.x0 && source.x1 <= r.x1 && source.y0 >= r.y0 && source.y1 <= r.y1
    });
    let (top, bottom) = if inside {
        (bounds.y0, bounds.y1)
    } else {
        if !reaches(&source, fill.clip) {
            return Ok(Runs::default());
        }
        (bounds.y0.max(clip.y0), bounds.y1.min(clip.y1))
    };
    // §4.2 п. 3.
    let b = top.div_euclid(256);
    let n = bottom.div_euclid(256) + 1 - b;
    if n <= 0 {
        return Ok(Runs::default());
    }
    let range = Range { b, end: b + n };
    // Р11: записей — до построения; запись — 32-битный индекс.
    let need = count_records(o, &range);
    work.records = need;
    check(
        "records",
        need,
        fill.limits.records.min(u64::from(u32::MAX)),
    )?;
    check("work", work.total(), fill.limits.work)?;
    // Записи, отрезки, строки цепочек и итог: отрезков итога не больше записей.
    let per_record = (size_of::<Rec>() + size_of::<Span>() + size_of::<&[Span]>()) as u64;
    let output = need
        .saturating_mul(8)
        .saturating_add((n as u64).saturating_mul(4));
    check(
        "memory",
        work.memory
            .saturating_add(need.saturating_mul(per_record))
            .saturating_add(output),
        fill.limits.memory,
    )?;
    let mut records = Vec::new();
    reserve(&mut records, need as usize)?;
    let mut spans = Vec::new();
    reserve(&mut spans, need as usize)?;
    work.memory = work.memory.saturating_add(need.saturating_mul(per_record));
    walk(o, &range, &mut records);
    records.sort_unstable_by_key(|r| {
        (
            r.row,
            r.l,
            r.r,
            2 * u64::from(r.nl) + u64::from(r.dir < 0),
            r.nr,
        )
    });
    apply_rule(&records, fill.rule, &mut spans);
    drop(records);
    let mut out = Builder::new(range.b as i32);
    match paint {
        Paint::Rows => {
            // Отрезки строки после слияния (§4.5) не перекрываются: общий у соседних — не
            // больше одного столбца, так что `twice` не длиннее числа отрезков.
            let mut twice = Vec::new();
            paint_rows(&spans, &mut out, &mut twice);
            let cut = fill.clip.cut(&Runs::from_pixels(&mut twice));
            work.double = cut.count();
            // Режим gs (бриф S1-39, Р4): `twice` уже по возрастанию (`from_pixels`), с
            // повторами; остаются пиксели внутри обтравки. Отрезки строки `cut` тоже по
            // возрастанию: проход слиянием, линейно (ревью диффа посадки 2, Ж1).
            if let Some(keep) = keep {
                let (mut row, mut spans, mut j) = (None, &[][..], 0);
                for &(r, c) in &twice {
                    let (Ok(r), Ok(c)) = (i32::try_from(r), i32::try_from(c)) else {
                        continue;
                    };
                    if row != Some(r) {
                        (row, spans, j) = (Some(r), cut.row(r), 0);
                    }
                    while spans.get(j).is_some_and(|&[_, b]| b <= c) {
                        j += 1;
                    }
                    if spans.get(j).is_some_and(|&[a, _]| a <= c) {
                        keep.push((r, c));
                    }
                }
            }
        }
        Paint::Chains => paint_chains(&spans, &mut out)?,
    }
    Ok(out.finish())
}

/// §4.4: весь спрямлённый путь на одном y — каждый подпуть красит в строке ⌊y/256⌋
/// отрезок [x_min, x_max] своих точек, даже если y на границе строк.
fn zero_height(o: &Outline, bounds: &FBox, clip: &FBox, work: &mut Work) -> Result<Runs, Error> {
    let y = bounds.y0;
    if y < clip.y0 || y > clip.y1 || bounds.x1 < clip.x0 || bounds.x0 > clip.x1 {
        return Ok(Runs::default());
    }
    let row = y.div_euclid(256) as i32;
    let mut spans = Vec::new();
    reserve(&mut spans, o.ends.len())?;
    work.records = o.ends.len() as u64;
    for sub in o.subpaths() {
        let lo = sub.iter().map(|p| i64::from(p.0)).min();
        let hi = sub.iter().map(|p| i64::from(p.0)).max();
        if let (Some(lo), Some(hi)) = (lo, hi) {
            spans.push((lo.div_euclid(256), ceil256(hi)));
        }
    }
    let mut out = Builder::new(row);
    out.row(row, &mut spans);
    Ok(out.finish())
}

/// Рёбра подпутя: отрезки между соседними точками и неявное замыкание.
fn edges(sub: &[Stored]) -> impl Iterator<Item = (FPoint, FPoint)> + '_ {
    let close = match (sub.last(), sub.first()) {
        (Some(&last), Some(&first)) => Some((last, first)),
        _ => None,
    };
    sub.windows(2)
        .filter_map(|w| match *w {
            [a, b] => Some((a, b)),
            _ => None,
        })
        .chain(close)
        .map(|(a, b)| (wide(a), wide(b)))
}

/// Записей не больше, чем кусков рёбер (по куску на строку, которую ребро задевает в
/// диапазоне, и на горизонталь) плюс две на подпуть (§4.3, конец подпутя).
fn count_records(o: &Outline, range: &Range) -> u64 {
    let mut total = 0u64;
    for sub in o.subpaths() {
        total = total.saturating_add(2);
        for (s, e) in edges(sub) {
            let rows = if s.1 == e.1 {
                1
            } else {
                let lo = s.1.min(e.1).div_euclid(256).max(range.b);
                let hi = s.1.max(e.1).div_euclid(256).min(range.end);
                (hi - lo + 1).max(0) as u64
            };
            total = total.saturating_add(rows);
        }
    }
    total
}

/// Записи строк всех подпутей (§4.3). Номер ребра — сквозной с 1 в порядке пути; у
/// подпутя из m точек m рёбер: m − 1 отрезков и неявное замыкание.
fn walk(o: &Outline, range: &Range, out: &mut Vec<Rec>) {
    let mut number: u32 = 0;
    for sub in o.subpaths() {
        let Some(&first) = sub.first() else {
            continue;
        };
        let mut w = Walker::new(*range, out, wide(first), number.wrapping_add(1));
        for (s, e) in edges(sub) {
            number = number.wrapping_add(1);
            w.edge(s, e, number);
        }
        w.finish();
    }
}

/// Обход подпутя: одна открытая запись, удержание первой (§4.3).
struct Walker<'a> {
    range: Range,
    out: &'a mut Vec<Rec>,
    cur: Option<Rec>,
    held: Option<Rec>,
    hold_next: bool,
    /// Подпуть закрыл хоть одну запись с направлением.
    closed_any: bool,
}

/// Запись {x} в строке точки; на границе строк — пустая.
fn point_record(p: FPoint, number: u32) -> Option<Rec> {
    (p.1.rem_euclid(256) != 0).then_some(Rec {
        row: p.1.div_euclid(256) as i32,
        l: p.0 as i32,
        r: p.0 as i32,
        nl: number,
        nr: number,
        dir: 0,
    })
}

impl<'a> Walker<'a> {
    fn new(range: Range, out: &'a mut Vec<Rec>, first: FPoint, number: u32) -> Walker<'a> {
        Walker {
            range,
            out,
            cur: point_record(first, number),
            held: None,
            hold_next: true,
            closed_any: false,
        }
    }

    /// Запись строки вне диапазона не записывается.
    fn emit(&mut self, rec: Rec) {
        if self.range.contains(rec.row) {
            self.out.push(rec);
        }
    }

    /// Закрыть открытую запись: без направления не выдаётся; первая выдаваемая
    /// откладывается (вне диапазона — пропадает, удержание всё равно кончается).
    fn close(&mut self) {
        let Some(rec) = self.cur.take() else {
            return;
        };
        if rec.dir == 0 {
            return;
        }
        self.closed_any = true;
        if self.hold_next {
            self.hold_next = false;
            if self.range.contains(rec.row) {
                self.held = Some(rec);
            }
        } else {
            self.emit(rec);
        }
    }

    /// Кусок ребра в строке `row` от входа `entry` до выхода `exit`.
    fn piece(&mut self, row: i64, entry: i64, exit: i64, dir: i8, number: u32) {
        let row = row as i32;
        let (lo, hi) = (entry.min(exit) as i32, entry.max(exit) as i32);
        if let Some(rec) = &mut self.cur
            && rec.row == row
            && (dir == 0 || rec.dir == 0 || rec.dir == dir)
        {
            if lo < rec.l {
                rec.l = lo;
                rec.nl = number;
            }
            if hi > rec.r {
                rec.r = hi;
                rec.nr = number;
            }
            if dir != 0 {
                rec.dir = dir;
            }
            return;
        }
        // Другая строка или смена направления: новая запись с точки входа.
        self.close();
        self.cur = Some(Rec {
            row,
            l: lo,
            r: hi,
            nl: number,
            nr: number,
            dir,
        });
    }

    /// Ребро S → E: обрезание диапазоном, затем куски (§4.3).
    fn edge(&mut self, s: FPoint, e: FPoint, number: u32) {
        let ((sx, sy), (ex, ey)) = (s, e);
        if sy == ey {
            // Горизонталь: на границе строк — пропуск, иначе кусок без направления.
            if sx != ex && sy.rem_euclid(256) != 0 {
                self.piece(sy.div_euclid(256), sx, ex, 0, number);
            }
            return;
        }
        let down = ey > sy;
        let (rs, re) = (sy.div_euclid(256), ey.div_euclid(256));
        let Range { b, end } = self.range;
        let outside = if down {
            re < b || rs >= end
        } else {
            rs < b || re >= end
        };
        if outside {
            // Обход переходит в E; удержание первой записи отменяется.
            self.cur = point_record(e, number);
            self.hold_next = false;
            return;
        }
        // Новый x на краю диапазона: t = trunc₀(((ex − sx)·d + trunc₀(h/2)) / h), h = ey − sy
        // отрезка a → z. Если обрезаются оба конца, сначала — тот, что на верхнем краю
        // (вниз — начало, вверх — конец), от исходных S и E; второй — от уже обрезанного
        // первого.
        let cut = |a: FPoint, z: FPoint, d: i64| -> i64 {
            let h = i128::from(z.1 - a.1);
            ((i128::from(z.0 - a.0) * i128::from(d) + h / 2) / h) as i64
        };
        let start_cut = (down && rs < b) || (!down && rs >= end);
        let end_cut = (down && re > end) || (!down && re < b);
        let cut_start = |z: FPoint| {
            let yk = if down { 256 * b } else { 256 * end };
            (sx + cut(s, z, yk - sy), yk)
        };
        let cut_end = |a: FPoint| {
            let yk = if down { 256 * end } else { 256 * b };
            (ex - cut(a, e, ey - yk), yk)
        };
        let (mut start, mut stop) = (s, e);
        if down {
            if start_cut {
                start = cut_start(e);
            }
            if end_cut {
                stop = cut_end(start);
            }
        } else {
            if end_cut {
                stop = cut_end(s);
            }
            if start_cut {
                start = cut_start(stop);
            }
        }
        if start_cut {
            self.cur = None;
        }
        self.pieces(start, stop, number);
        if end_cut {
            self.cur = point_record(e, number);
        }
    }

    /// Куски ребра по строкам с x пересечений границ по §4.3.
    fn pieces(&mut self, s: FPoint, e: FPoint, number: u32) {
        let ((sx, sy), (ex, ey)) = (s, e);
        if sy == ey {
            if ey.rem_euclid(256) == 0 {
                self.close();
            }
            return;
        }
        let down = ey > sy;
        let dir: i8 = if down { 1 } else { -1 };
        let sigma = (ex - sx).signum();
        let mut dx = (ex - sx).abs();
        let mut dy = (ey - sy).abs();
        let p1 = if down {
            (-sy).rem_euclid(256)
        } else {
            sy.rem_euclid(256)
        };
        let p3 = if down {
            ey.rem_euclid(256)
        } else {
            (-ey).rem_euclid(256)
        };
        // Строка куска, уходящего от границы y по ходу ребра.
        let row_after = |y: i64| {
            if down {
                y.div_euclid(256)
            } else {
                y.div_euclid(256) - 1
            }
        };
        if p1 > dy {
            // Ни одной границы: кусок в строке S.
            self.piece(sy.div_euclid(256), sx, ex, dir, number);
            return;
        }
        let first = if down { sy + p1 } else { sy - p1 };
        let mut x0 = sx;
        if p1 > 0 {
            let a1 = (dx * p1 + dy / 2) / dy;
            x0 = sx + sigma * a1;
            self.piece(sy.div_euclid(256), sx, x0, dir, number);
            dx -= a1;
            dy -= p1;
            if dy == 0 {
                self.close();
                return;
            }
        }
        let a3 = (dx * p3 + dy / 2) / dy;
        dx -= a3;
        let n = (dy - p3) / 256;
        let (q, rho, e0) = if n > 0 {
            (dx / n, dx % n, n / 2)
        } else {
            (0, 0, 0)
        };
        let step = if down { 256 } else { -256 };
        let (mut prev, mut y) = (x0, first);
        for j in 1..=n {
            let carry = if j * rho > e0 {
                (j * rho - e0 + n - 1) / n
            } else {
                0
            };
            let xj = x0 + sigma * (q * j + carry);
            self.piece(row_after(y), prev, xj, dir, number);
            prev = xj;
            y += step;
        }
        if p3 > 0 {
            self.piece(row_after(y), prev, ex, dir, number);
        } else {
            // Ребро кончилось на границе: запись закрыта и пуста.
            self.close();
        }
    }

    /// Конец подпутя: отложенная запись, последняя открытая, подпуть без выдачи (§4.3).
    fn finish(mut self) {
        let cur = self.cur.take();
        if !self.closed_any {
            if let Some(c) = cur {
                self.emit(Rec { dir: 1, ..c });
                self.emit(Rec {
                    l: c.r,
                    nl: c.nr,
                    dir: -1,
                    ..c
                });
            }
            return;
        }
        match (self.held.take(), cur) {
            (Some(h), Some(c))
                if c.row == h.row && c.dir != 0 && (h.dir == c.dir || h.dir == 0) =>
            {
                let (l, nl) = if h.l < c.l { (h.l, h.nl) } else { (c.l, c.nl) };
                let (r, nr) = if h.r > c.r { (h.r, h.nr) } else { (c.r, c.nr) };
                self.emit(Rec { l, r, nl, nr, ..c });
            }
            (held, cur) => {
                let last = cur.map_or(0, |c| c.dir);
                if let Some(c) = cur
                    && c.dir != 0
                {
                    self.emit(c);
                }
                if let Some(h) = held {
                    let dir = if h.dir == 0 { last } else { h.dir };
                    if dir != 0 {
                        self.emit(Rec { dir, ..h });
                    }
                }
            }
        }
    }
}

/// Правило заполнения и слияние по строкам (§4.5); записи отсортированы.
fn apply_rule(records: &[Rec], rule: Rule, out: &mut Vec<Span>) {
    for row in records.chunk_by(|a, b| a.row == b.row) {
        let mut i = 0;
        while let Some(first) = row.get(i) {
            let mut span = Span {
                row: first.row,
                l: first.l,
                r: first.r,
                nl: first.nl,
                nr: first.nr,
            };
            i += 1;
            let mut take = |rec: &Rec| {
                if rec.r > span.r {
                    span.r = rec.r;
                    span.nr = rec.nr;
                }
            };
            match rule {
                Rule::NonZero => {
                    let mut w = i32::from(first.dir);
                    while w != 0 {
                        let Some(rec) = row.get(i) else {
                            break;
                        };
                        take(rec);
                        w += i32::from(rec.dir);
                        i += 1;
                    }
                }
                Rule::EvenOdd => {
                    if let Some(rec) = row.get(i) {
                        take(rec);
                        i += 1;
                    }
                }
            }
            match out.last_mut() {
                Some(prev) if prev.row == span.row => {
                    if span.r < prev.r {
                        continue;
                    }
                    if span.l <= prev.r {
                        prev.r = span.r;
                        prev.nr = span.nr;
                        continue;
                    }
                    out.push(span);
                }
                _ => out.push(span),
            }
        }
    }
}

/// Построчный вариант: каждая строка — своими отрезками (§4.6). Отрезки строки
/// красятся по одному — пиксель, который задевают два отрезка (узкий вырез уже
/// пикселя), закрашен дважды: он — в `twice` как `(строка, столбец)` (замер S1-20, шаг
/// 5в: gs составляет его дважды).
fn paint_rows(spans: &[Span], out: &mut Builder, twice: &mut Vec<(i64, i64)>) {
    let mut buf = Vec::new();
    for row in spans.chunk_by(|a, b| a.row == b.row) {
        let mut end = i64::MIN;
        for s in row {
            let (a, z) = columns(s.l, s.r);
            if a < z {
                for c in a..z.min(end) {
                    twice.push((i64::from(s.row), c));
                }
                end = end.max(z);
            }
        }
        paint_row(row, &mut buf, out);
    }
}

fn paint_row(row: &[Span], buf: &mut Vec<(i64, i64)>, out: &mut Builder) {
    let Some(first) = row.first() else {
        return;
    };
    buf.extend(row.iter().map(|s| columns(s.l, s.r)));
    out.row(first.row, buf);
}

/// Строки одной цепочки: то же число отрезков и те же пары (№L, №R) на тех же местах.
fn same_chain(a: &[Span], b: &[Span]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.nl == y.nl && x.nr == y.nr)
}

/// Вариант с трапециями (§4.6): первая и последняя строки цепочки — отрезками строки,
/// внутренние — трапецией на каждом месте по правилу центров.
fn paint_chains(spans: &[Span], out: &mut Builder) -> Result<(), Error> {
    let mut rows: Vec<&[Span]> = Vec::new();
    reserve(&mut rows, spans.len())?;
    rows.extend(spans.chunk_by(|a, b| a.row == b.row));
    let mut buf = Vec::new();
    let mut g = 0;
    while let Some(&first) = rows.get(g) {
        let mut h = g + 1;
        while let (Some(&prev), Some(&next)) = (rows.get(h - 1), rows.get(h)) {
            let adjacent =
                matches!((prev.first(), next.first()), (Some(a), Some(b)) if b.row == a.row + 1);
            if !adjacent || !same_chain(first, next) {
                break;
            }
            h += 1;
        }
        let chain = rows.get(g..h).unwrap_or_default();
        paint_chain(chain, &mut buf, out);
        g = h;
    }
    Ok(())
}

fn paint_chain(chain: &[&[Span]], buf: &mut Vec<(i64, i64)>, out: &mut Builder) {
    let len = chain.len();
    let (Some(&first), Some(&last)) = (chain.first(), chain.last()) else {
        return;
    };
    paint_row(first, buf, out);
    if len >= 3 {
        let (Some(&second), Some(&before)) = (chain.get(1), chain.get(len - 2)) else {
            return;
        };
        for &row in chain.iter().take(len - 1).skip(1) {
            let Some(span) = row.first() else {
                continue;
            };
            let y = 256 * i64::from(span.row) + 128;
            for k in 0..row.len() {
                let place = |s: &[Span]| s.get(k).copied();
                let (Some(a), Some(b), Some(c), Some(d)) =
                    (place(first), place(second), place(before), place(last))
                else {
                    continue;
                };
                let i = i64::from(a.row);
                let j = i64::from(d.row) + 1;
                let (l0, l1) = left_side(&a, &b, &c, &d, i, j);
                let (r0, r1) = right_side(&a, &b, &c, &d, i, j);
                let from = column_at(l0, l1, y);
                let to = column_at(r0, r1, y);
                buf.push((from, to));
            }
            out.row(span.row, buf);
        }
    }
    if len >= 2 {
        paint_row(last, buf, out);
    }
}

/// Левая сторона трапеции (§4.6): строки i, i+1, j−2, j−1 — отрезки a, b, c, d.
fn left_side(a: &Span, b: &Span, c: &Span, d: &Span, i: i64, j: i64) -> (FPoint, FPoint) {
    let x = |s: &Span| i64::from(s.l) - 127;
    if a.l <= d.l {
        ((x(b), 256 * (i + 1) + 128), (x(d), 256 * (j - 1) + 128))
    } else {
        ((x(a), 256 * (i + 1) - 127), (x(c), 256 * (j - 1) - 127))
    }
}

/// Правая сторона трапеции (§4.6).
fn right_side(a: &Span, b: &Span, c: &Span, d: &Span, i: i64, j: i64) -> (FPoint, FPoint) {
    let x = |s: &Span| i64::from(s.r) + 128;
    if a.r <= d.r {
        ((x(a), 256 * (i + 1) - 127), (x(c), 256 * (j - 1) - 127))
    } else {
        ((x(b), 256 * (i + 1) + 128), (x(d), 256 * (j - 1) + 128))
    }
}

/// Первый столбец c, у которого центр 256c + 128 не левее точного x прямой p→q на
/// высоте y: ⌈(X − 128)/256⌉. Левая сторона даёт первый закрашенный столбец (X_L ≤
/// центр), правая — первый незакрашенный (центр < X_R).
fn column_at(p: FPoint, q: FPoint, y: i64) -> i64 {
    let den = i128::from(q.1 - p.1);
    let (num, den) = {
        let num = i128::from(p.0) * den + i128::from(q.0 - p.0) * i128::from(y - p.1);
        if den < 0 { (-num, -den) } else { (num, den) }
    };
    if den == 0 {
        return p.0.div_euclid(256);
    }
    ceil_div(num - 128 * den, 256 * den) as i64
}

/// ⌈a/b⌉ при b > 0.
fn ceil_div(a: i128, b: i128) -> i128 {
    -(-a).div_euclid(b)
}

/// Точки ребра в центрах строк (`research/25` §20.5): первая строка, X по строкам
/// (Брезенхем), направление. `None` — ребро центров строк диапазона [b, e) не задевает.
fn center_edge(s: FPoint, e: FPoint, b: i64, end: i64) -> Option<(i64, i64, i64, i64, i8)> {
    let (dir, (x0, y0), (x1, y1)) = if s.1 > e.1 { (1i8, e, s) } else { (-1i8, s, e) };
    if y0 == y1 {
        return None;
    }
    let mut ya = 256 * (y0 + 127).div_euclid(256) + 128;
    let mut yb = 256 * (y1 - 129).div_euclid(256) + 128;
    if ya > yb {
        return None;
    }
    ya = ya.max(256 * b + 128);
    yb = yb.min(256 * (end - 1) + 128);
    if y1 <= ya || y0 > yb || ya > yb {
        return None;
    }
    // trunc₀((a + ⌊d/2⌋)/d), d > 0: поправка ⌊d/2⌋ — при любом знаке a (§20.5 п. 5).
    let step = |a: i128, d: i128| -> i64 { ((a + d / 2) / d) as i64 };
    let (dx, dy) = (i128::from(x1 - x0), i128::from(y1 - y0));
    let xa = if ya > y0 {
        x0 + step(dx * i128::from(ya - y0), dy)
    } else {
        x0
    };
    let xb = if yb < y1 {
        let (dx, dy) = (i128::from(x1 - xa), i128::from(y1 - ya));
        x1 - step(dx * i128::from(y1 - yb), dy)
    } else {
        x1
    };
    Some(((ya - 128).div_euclid(256), (yb - ya) / 256, xa, xb, dir))
}

/// X строки j ребра по Брезенхему (§20.5 п. 6): X_a + σ·⌈(j·D − ⌊N/2⌋)/N⌉.
fn bresenham(xa: i64, xb: i64, n: i64, j: i64) -> i64 {
    if n == 0 {
        return xa;
    }
    let d = i128::from((xb - xa).abs());
    let sigma = if xb >= xa { 1 } else { -1 };
    let n = i128::from(n);
    xa + sigma * ceil_div(i128::from(j) * d - n / 2, n) as i64
}

/// Правило «центр» — заливка gs с расширением 0 (`research/25` §20): диапазон строк
/// §20.4, точки рёбер §20.5, построчный вариант §20.6 или трапеции §20.7. Деление на
/// части по таблице больше 1 МиБ (§20.8 п. 1) не повторено: у gs не замерено, в
/// синтетике A5 таких путей нет.
fn center(o: &Outline, fill: &Fill<'_>, paint: Paint, work: &mut Work) -> Result<Runs, Error> {
    let clip = fixed_box(&fill.clip.outer());
    let (mut y_min, mut y_max) = (i64::MAX, i64::MIN);
    for sub in o.subpaths() {
        for &p in sub {
            let y = wide(p).1;
            y_min = y_min.min(y);
            y_max = y_max.max(y);
        }
    }
    if y_min > y_max {
        return Ok(Runs::default());
    }
    // §20.4 п. 2: вне внутреннего прямоугольника обтравки — по внешнему; внутри зажим
    // ничего не меняет.
    let (y_min, y_max) = (y_min.max(clip.y0), y_max.min(clip.y1));
    let (b, end) = ((y_min + 127).div_euclid(256), (y_max + 128).div_euclid(256));
    if end <= b {
        return Ok(Runs::default());
    }
    let (mut need, mut crossing) = (0u64, 0u64);
    for sub in o.subpaths() {
        for (s, e) in edges(sub) {
            if let Some((_, n, ..)) = center_edge(s, e, b, end) {
                need = need.saturating_add(n as u64 + 1);
                crossing += 1;
            }
        }
    }
    work.records = need;
    check(
        "records",
        need,
        fill.limits.records.min(u64::from(u32::MAX)),
    )?;
    check("work", work.total(), fill.limits.work)?;
    type Hit = (i32, i64, u32, i8);
    // (L, R, ребро L, ребро R) и строка со своими отрезками.
    type Span = (i64, i64, u32, u32);
    type Row = (i32, Vec<Span>);
    let output = need
        .saturating_mul(8)
        .saturating_add(((end - b) as u64).saturating_mul(4));
    // Строки, группы трапеций и буфер строки (ревью диффа S1-18 шага 4, Н9) — оценкой
    // сверху до выделения: строк не больше высоты и точек; отрезков строки не больше
    // половины её точек (место под них — точно); у списков строк и групп запас роста ×2
    // и наименьшее место 4; в буфере строки отрезков не больше рёбер.
    let rows_max = need.min((end - b) as u64);
    let lists = rows_max.saturating_mul(2).saturating_add(4);
    let mut layout = lists
        .saturating_mul(size_of::<Row>() as u64)
        .saturating_add((need / 2).saturating_mul(size_of::<Span>() as u64))
        .saturating_add(
            crossing
                .saturating_add(4)
                .saturating_mul(size_of::<(i64, i64)>() as u64),
        );
    if matches!(paint, Paint::Chains) {
        layout = layout.saturating_add(
            lists.saturating_mul((size_of::<Vec<Row>>() + 3 * size_of::<Row>()) as u64),
        );
    }
    let structures = need
        .saturating_mul(size_of::<Hit>() as u64)
        .saturating_add(layout);
    check(
        "memory",
        work.memory
            .saturating_add(structures)
            .saturating_add(output),
        fill.limits.memory,
    )?;
    let mut hits: Vec<Hit> = Vec::new();
    reserve(&mut hits, need as usize)?;
    work.memory = work.memory.saturating_add(structures);
    let mut id = 0u32;
    for sub in o.subpaths() {
        for (s, e) in edges(sub) {
            if s.1 == e.1 {
                continue;
            }
            id = id.wrapping_add(1);
            let Some((first, n, xa, xb, dir)) = center_edge(s, e, b, end) else {
                continue;
            };
            for j in 0..=n {
                hits.push(((first + j) as i32, bresenham(xa, xb, n, j), id, dir));
            }
        }
    }
    hits.sort_unstable();
    let inside = |w: i32| match fill.rule {
        Rule::NonZero => w != 0,
        Rule::EvenOdd => w % 2 != 0,
    };
    // Отрезки строки по правилу: (L, R, ребро L, ребро R).
    let spans = |row: &[Hit]| -> Vec<Span> {
        let mut out = Vec::with_capacity(row.len() / 2);
        let (mut w, mut from) = (0i32, (0i64, 0u32));
        for &(_, x, id, d) in row {
            let before = inside(w);
            w += i32::from(d);
            match (before, inside(w)) {
                (false, true) => from = (x, id),
                (true, false) => out.push((from.0, x, from.1, id)),
                _ => {}
            }
        }
        out
    };
    // Построчно: L < x_c ≤ R — столбцы ⌊(L − 128)/256⌋ + 1 … ⌊(R − 128)/256⌋.
    let row_cols = |l: i64, r: i64| ((l - 128).div_euclid(256) + 1, (r - 128).div_euclid(256) + 1);
    let mut out = Builder::new(b as i32);
    let mut buf = Vec::new();
    let rows: Vec<Row> = hits
        .chunk_by(|a, b| a.0 == b.0)
        .filter_map(|row| row.first().map(|h| (h.0, spans(row))))
        .collect();
    match paint {
        Paint::Rows => {
            for (r, list) in &rows {
                buf.extend(list.iter().map(|&(l, rr, ..)| row_cols(l, rr)));
                out.row(*r, &mut buf);
            }
        }
        Paint::Chains => {
            // §20.7: отрезки с R = L отброшены; группа — подряд идущие строки с тем же
            // списком пар рёбер; одна строка — построчно, больше — трапеции через первую
            // и последнюю строку, стороны до Y_j + 1, X_L ≤ x_c < X_R.
            // Пары рёбер сравниваются без выделения; пустые отрезки убираются на месте.
            let same = |a: &[Span], z: &[Span]| {
                a.iter()
                    .map(|s| (s.2, s.3))
                    .eq(z.iter().map(|s| (s.2, s.3)))
            };
            let mut groups: Vec<Vec<Row>> = Vec::new();
            for (r, mut list) in rows {
                list.retain(|s| s.1 != s.0);
                let joins = groups
                    .last()
                    .and_then(|g| g.first().zip(g.last()))
                    .is_some_and(|((_, head), (last, _))| r == last + 1 && same(head, &list));
                match groups.last_mut() {
                    Some(group) if joins => group.push((r, list)),
                    _ => groups.push(vec![(r, list)]),
                }
            }
            for group in &groups {
                let (Some((ri, first)), Some((rj, last))) = (group.first(), group.last()) else {
                    continue;
                };
                if ri == rj {
                    buf.extend(first.iter().map(|&(l, r, ..)| row_cols(l, r)));
                    out.row(*ri, &mut buf);
                    continue;
                }
                let den = 256 * i128::from(rj - ri) + 1;
                let col = |a: i64, z: i64, k: i128| -> i64 {
                    let num = i128::from(a) * den + i128::from(z - a) * 256 * k;
                    ceil_div(num - 128 * den, 256 * den) as i64
                };
                for (k, r) in (*ri..=*rj).enumerate() {
                    let k = k as i128;
                    for (s, t) in first.iter().zip(last) {
                        buf.push((col(s.0, t.0, k), col(s.1, t.1, k)));
                    }
                    out.row(r, &mut buf);
                }
            }
        }
    }
    Ok(out.finish())
}

#[cfg(test)]
mod tests;
