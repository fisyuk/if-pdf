//! Путь обводки в `fixed` (§2 пп. 3–6): подпути пути устройства, спрямление кривых для
//! обводки (§9), пунктир (§10), счёт отрезков до порождения (бриф Р14) и своё правило
//! за рабочим диапазоном gs (бриф Р13).

use super::dash::{Dasher, Pattern};
use std::cell::{Cell, RefCell};

use super::geom::{Matrix, P, miter_bound, trunc};
use super::walk::{Ctx, Stream, Walker};
use super::{Gradient, Join, STROKE_WIDTH, Stroke, StrokeWork};
use crate::fill::Variant;
use crate::fixed::{FIXED_LIMIT, to_fixed};
use crate::flatten;
use crate::limits::{Error, Limits};
use crate::path::{DPoint, Item, Path};
use crate::region::Runs;

/// Элемент подпутя в `fixed`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FItem {
    Line(P),
    Curve(P, P, P),
}

/// Подпуть пути в рабочем диапазоне: точки в `fixed`.
pub(crate) struct View<'p> {
    pub(crate) start: P,
    pub(crate) closed: bool,
    items: &'p [Item],
}

fn fix(p: DPoint) -> P {
    (i64::from(to_fixed(p.0)), i64::from(to_fixed(p.1)))
}

impl View<'_> {
    pub(crate) fn items(&self) -> impl Iterator<Item = FItem> + '_ {
        self.items.iter().map(|item| match *item {
            Item::Line(q) => FItem::Line(fix(q)),
            Item::Curve(a, b, c) => FItem::Curve(fix(a), fix(b), fix(c)),
        })
    }
}

/// Спрямление для обводки (§9.1): допуск `F` и расширение полосы `Ex`, `Ey`.
pub(crate) struct Flat {
    f: i64,
    ex: i64,
    ey: i64,
}

impl Flat {
    fn new(m: &Matrix, hw: f32, tolerance: i64) -> Flat {
        // Сумма, произведения и отбрасывание — в `double` от f32-элементов матрицы и
        // `hw`: замер З5 (`measurements.md` §5), толкование модели (сумма во f32) gs
        // опроверг.
        let band = |a: f32, b: f32| {
            trunc((f64::from(a.abs()) + f64::from(b.abs())) * f64::from(hw) * 256.0) * 2
        };
        Flat {
            f: tolerance,
            ex: band(m.xx, m.yx),
            ey: band(m.xy, m.yy),
        }
    }

    /// k кривой обводки (§9.1).
    fn samples(&self, p: &[P; 4]) -> u32 {
        let span = |axis: fn(&P) -> i64| {
            let (lo, hi) = p
                .iter()
                .map(axis)
                .fold((i64::MAX, i64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            hi - lo
        };
        let (ex, ey) = (span(|q| q.0), span(|q| q.1));
        if ex == 0 && ey == 0 {
            return 0;
        }
        let part = |e: i64, band: i64| {
            (i128::from(self.f) * i128::from(e) / (i128::from(e) + i128::from(band))) as i64
        };
        let f = if ex == 0 {
            part(ey, self.ey)
        } else if ey == 0 {
            part(ex, self.ex)
        } else {
            part(ex, self.ex).min(part(ey, self.ey))
        };
        flatten::split_depth(p, f)
    }

    /// Отрезков спрямлённого подпутя с замыканием — до порождения (Р14), при остатке
    /// предела `left`. Больше остатка — нижняя граница больше `left` без досчёта (см.
    /// [`curve_pieces`]).
    pub(crate) fn count(&self, view: &View<'_>, left: u64) -> u64 {
        let mut total: u64 = u64::from(view.closed);
        let mut at = view.start;
        for item in view.items() {
            let n = match item {
                FItem::Line(q) => {
                    at = q;
                    1
                }
                FItem::Curve(a, b, c) => {
                    let p = [at, a, b, c];
                    at = c;
                    match curve_pieces(&p, self.samples(&p), left) {
                        Ok(n) => n,
                        Err(lower) => return total.saturating_add(lower),
                    }
                }
            };
            total = total.saturating_add(n);
            // Сумма уже больше остатка — дальше не считать (ревью безопасности части 1).
            if total > left {
                return total;
            }
        }
        total
    }

    /// Отрезки подпутя по порядку: конец, «не первый», замыкающий (§9.2: у кривой
    /// «первый» — только первый отрезок всей кривой).
    pub(crate) fn walk(
        &self,
        view: &View<'_>,
        out: &mut dyn FnMut(P, bool, bool) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut at = view.start;
        for item in view.items() {
            match item {
                FItem::Line(q) => {
                    out(q, false, false)?;
                    at = q;
                }
                FItem::Curve(a, b, c) => {
                    self.curve(&[at, a, b, c], out)?;
                    at = c;
                }
            }
        }
        if view.closed {
            out(view.start, false, true)?;
        }
        Ok(())
    }

    /// Отрезки спрямлённой кривой: «первый» — только первый (§9.2).
    fn curve(
        &self,
        p: &[P; 4],
        out: &mut dyn FnMut(P, bool, bool) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut first = true;
        let mut failed = Ok(());
        flatten::exact(p, self.samples(p) as i32, &mut |q| {
            if failed.is_ok() {
                failed = out(q, !first, false);
            }
            first = false;
        });
        failed
    }
}

/// Обводка пути: параметры, предел R, подпути.
pub(crate) fn run(
    path: &Path,
    s: &Stroke<'_>,
    gradient: &mut Gradient,
    spent: &mut StrokeWork,
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<(), Error> {
    spent.thin_frame = None;
    let m = path.matrix();
    // Р13, З6: CTM с ∞ или NaN — обводка не рисуется.
    if m.iter().any(|v| !v.is_finite()) {
        if !path.is_empty() {
            spent.beyond_gs = true;
        }
        return Ok(());
    }
    let matrix = Matrix::new(&m);
    let hw = (f64::from(s.width.abs()) / 2.0) as f32;
    // Р13 п. 2: R — полутолщина по большей оси × max(√2, 2 при `4 j`).
    let factor = if s.join == Join::Triangle {
        2.0
    } else {
        std::f64::consts::SQRT_2
    };
    let reach = f64::from(hw) * matrix.stretch() * factor;
    if reach.is_nan() || reach > STROKE_WIDTH {
        return Err(Error::Limit {
            what: "stroke_width",
            need: reach.min(u64::MAX as f64) as u64,
            limit: STROKE_WIDTH as u64,
        });
    }
    if path.is_empty() {
        return Ok(());
    }
    let tolerance = flatten::tolerance(s.flatness);
    // Ненулевая толщина, тонкая для gs (§4.1), — тонким путём §4.2, как у gs: при подгонке
    // (ISO 32000-1 §10.6.5: «less than half a pixel … single-pixel line»), в глифе Type 3
    // (§10.6.4, последний абзац: растеризация глифов не задана) и в режиме gs. Без них
    // она закрашивает каждый задетый пиксель (§10.6.4), даже тоньше пикселя (ревью диффа
    // шагов 4–5, п. 1 и п. 3).
    let thin_as_gs = s.adjust || s.glyph || s.gs;
    let ctx = Ctx {
        s,
        matrix,
        hw,
        thin: hw == 0.0 || (thin_as_gs && matrix.thin_everywhere(hw)),
        thin_as_gs,
        check: miter_bound(s.miter),
        differs: Cell::new(false),
        bounds: s.clip.outer(),
        tolerance,
        combined: RefCell::new((s.variant == Variant::Transparent).then(|| (Vec::new(), 0))),
    };
    let flat = Flat::new(&matrix, hw, tolerance);
    let beyond = path.subpaths.iter().any(|sub| {
        !inside(sub.start)
            || sub.items.iter().any(|item| match *item {
                Item::Line(q) => !inside(q),
                Item::Curve(a, b, c) => !(inside(a) && inside(b) && inside(c)),
            })
    });
    if beyond {
        spent.beyond_gs = true;
    }
    // Обводка, чья рамка не достаёт до рамки обтравки, у gs не идёт вовсе: ни пикселей,
    // ни записи и стирания памяти распознавателя (§5.4; замер З7 `measurements.md`).
    if !reaches_clip(path, s, &m, hw) {
        return Ok(());
    }
    // Массив пунктира обходится целиком на каждой обводке (начальное состояние §10.1,
    // наибольший элемент §10.2): его длина — в `stroke_segments` до разбора, так что повтор
    // `S` с длинным массивом упирается в предел страницы (промежуточное ревью диффа, п. 2).
    if let Some(dash) = &s.dash {
        super::charge(
            "stroke_segments",
            &mut spent.segments,
            dash.array.len() as u64,
            s.limits.segments,
        )?;
    }
    // §2 п. 6: пунктир — если задан. Мельче полупикселя (§10.2) gs рисует сплошную; по
    // ISO 32000-1 §8.4.3.6 штрихи идут при любой длине — стандарт сильнее gs (решение
    // Ильи 2026-11-29): штрихи и счёт расхождения; в режиме gs — сплошная.
    let pattern = s.dash.as_ref().and_then(Pattern::new);
    let small = pattern.as_ref().is_some_and(|p| p.small(&matrix, hw));
    let pattern = if small && s.gs { None } else { pattern };
    if small && !s.gs {
        ctx.differs.set(true);
    }
    // Ненулевая толщина, у gs тонкая (§4.1), без `thin_as_gs`: gs рисует её тонким путём
    // §4.2, по стандарту — кусками, как толстую; здесь только счёт.
    if hw > 0.0 && matrix.thin_everywhere(hw) && !thin_as_gs {
        ctx.differs.set(true);
    }
    let work_start = spent.fill.total();
    let result = strokes(
        path,
        s,
        &ctx,
        &flat,
        beyond,
        reach,
        tolerance,
        pattern.as_ref(),
        gradient,
        spent,
        out,
    );
    if ctx.differs.get() {
        spent.gs_differs += 1;
    }
    result?;
    // `research/27` §17.3: под прозрачностью куски и многоугольники тонких отрезков — один
    // путь, одна заливка в конце (ненулевое правило, построчно); у «всей тонкой» обводки —
    // по центру пикселя (расширение 0). Путь живёт, пока идёт заливка: его память — в
    // память заливки, заливке — остаток предела (ревью диффа шага 5в, п. 3).
    let Some((all, bytes)) = ctx.combined.borrow_mut().take() else {
        return Ok(());
    };
    if all.is_empty() {
        return Ok(());
    }
    let used = spent.fill.total().saturating_sub(work_start);
    let limits = Limits {
        work: s.fill_limits.work.saturating_sub(used),
        memory: s.fill_limits.memory.saturating_sub(bytes),
        ..*s.fill_limits
    };
    let (runs, work) = crate::fill::fill(
        &Path::device(all),
        &crate::fill::Fill {
            rule: crate::fill::Rule::NonZero,
            coverage: if ctx.thin {
                crate::fill::Coverage::Center
            } else {
                crate::fill::Coverage::AnyPart
            },
            variant: Variant::Transparent,
            flatness: s.flatness,
            clip: s.clip,
            frame: s.frame,
            limits: &limits,
        },
    )?;
    let total = &mut spent.fill;
    total.edges = total.edges.saturating_add(work.edges);
    total.records = total.records.saturating_add(work.records);
    total.memory = total.memory.max(work.memory.saturating_add(bytes));
    total.double = total.double.saturating_add(work.double);
    if runs.is_empty() {
        return Ok(());
    }
    out(&runs)
}

/// Подпути обводки — в обводчик, через пунктир, если он задан.
#[allow(clippy::too_many_arguments)]
fn strokes(
    path: &Path,
    s: &Stroke<'_>,
    ctx: &Ctx<'_>,
    flat: &Flat,
    beyond: bool,
    reach: f64,
    tolerance: i64,
    pattern: Option<&Pattern<'_>>,
    gradient: &mut Gradient,
    spent: &mut StrokeWork,
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<(), Error> {
    let matrix = ctx.matrix;
    let mut walker = Walker::new(ctx, gradient, spent, out);
    let mut dasher;
    let stream: &mut dyn Stream = match pattern {
        Some(p) => {
            dasher = Dasher::new(p, matrix, s.cap, s.limits.segments, &mut walker);
            &mut dasher
        }
        None => &mut walker,
    };
    for sub in &path.subpaths {
        if !beyond {
            let view = View {
                start: fix(sub.start),
                closed: sub.closed,
                items: &sub.items,
            };
            subpath(&view, flat, s.limits.segments, stream)?;
            continue;
        }
        let cut = Cut::new(s, reach, tolerance);
        // Счёт — до порождения, без обхода точек (ревью безопасности, п. 1): каждый
        // элемент, в том числе точки дальних кривых вне рамки; затем два прохода потоком,
        // без копии.
        let left = stream.left(s.limits.segments);
        stream.charge(cut.count(sub, flat, left), s.limits.segments)?;
        let scan = cut.scan(sub)?;
        cut.emit(sub, &scan, flat, stream)?;
    }
    walker.finish();
    Ok(())
}

/// Точный счёт отрезков кривой (§9.1, `flatten::exact_count`) при остатке предела
/// `left` (ревью безопасности части 1). Точный счёт делит кривую пополам при k > 10 —
/// 2^(k−10) вызовов, в ветке `f == 0` у `split_depth` внутри ±2³¹ `fixed` k до 25, за
/// пределом gs (рамка Р13) — до ~45. Он не меньше 2^k: на каждом уровне деления сумма
/// листьев не меньше 2^k. Поэтому при `k ≥ 63` или `2^k > left` кривая заведомо больше
/// остатка: `Err` с нижней границей 2^k, без счёта.
///
/// Работа счёта подпутя: сумма обрывается, как только превысила `left`, поэтому
/// сосчитанные кривые вместе дают не больше `left` плюс одну последнюю (у неё 2^k ≤
/// `left`), а вызовов у кривой не больше вдвое больше её листьев. Внутри рабочего
/// диапазона gs лист — k = 10, 2^10 отрезков: около 2^(k−9) вызовов на кривую, итого не
/// больше ~4·`left`/2^10 плюс постоянная на кривую (ветка `big` — коэффициент ≥ BIG ≈
/// 2^28,4 — у точек в ±2³¹ `fixed` снимается делением за несколько уровней). За
/// пределом gs (рамка Р13) `big` держится дольше и листья мельче: не больше ~2·`left`
/// плюс постоянная на кривую.
fn curve_pieces(p: &[P; 4], k: u32, left: u64) -> Result<u64, u64> {
    if k >= 63 {
        return Err(u64::MAX);
    }
    if (1u64 << k) > left {
        return Err(1u64 << k);
    }
    Ok(flatten::exact_count(p, k as i32))
}

/// Один подпуть: счёт отрезков, затем проход; перенос пунктира — повторным обходом.
fn subpath(view: &View<'_>, flat: &Flat, limit: u64, stream: &mut dyn Stream) -> Result<(), Error> {
    let left = stream.left(limit);
    stream.charge(flat.count(view, left), limit)?;
    stream.open(view.start, view.closed);
    flat.walk(view, &mut |e, nf, close| stream.push(e, nf, close))?;
    stream.close(&mut |out| flat.walk(view, out))
}

/// Точка в рабочем диапазоне gs ±2²³ px и конечна.
fn inside(p: DPoint) -> bool {
    let ok = |v: f64| (-FIXED_LIMIT..FIXED_LIMIT).contains(&v);
    ok(p.0) && ok(p.1)
}

/// Своё правило Р13 п. 1: путь с точкой за ±2²³ px режется в `f64` рамкой страницы,
/// расширенной на 2R; место разреза — разрыв подпутя.
struct Cut {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    tolerance: i64,
}

/// ±∞ — ±2¹⁰⁰, NaN — 0 (как охранная рамка S1-14).
fn sanitize(p: DPoint) -> DPoint {
    let fix = |v: f64| {
        if v.is_nan() {
            0.0
        } else if v.is_infinite() {
            v.signum() * 1_267_650_600_228_229_401_496_703_205_376.0
        } else {
            v
        }
    };
    (fix(p.0), fix(p.1))
}

/// Достаёт ли обводка до рамки обтравки (замер З7, `measurements.md`; описания у
/// `research/22` нет). Рамка точек пути (с опорными точками кривых) в пикселях
/// устройства, расширенная на `hw · k` и ещё на 0,5 px, пересекается с внешней рамкой
/// обтравки строго. `k` — наибольшее из конца (√2 у квадратного, иначе 1) и стыка
/// (`M` у острого, 2 у треугольного, иначе 1); стык не расширяет путь из одного
/// отрезка и путь, где все подпути замкнуты и все отрезки осевые. Расширение по оси —
/// образ круга радиуса `hw · k`: `√(xx² + yx²)` по x, `√(xy² + yy²)` по y; при
/// повороте и неравномерной матрице не замерено.
///
/// Замер (72 dpi, `4 w`): круглая точка с краем на −0,45 px стирает память, на −0,5 —
/// нет; квадратный конец с краем на −0,6 px стирает, плоский — нет; прямой угол при
/// `2.4 M` стирает, при `1.5 M` — нет; путь из одного отрезка, замкнутый осевой
/// прямоугольник, `L` и `m l h` при `10 M` — как без стыка; два отрезка по прямой, два
/// подпути по отрезку, открытый прямоугольник, замкнутые треугольник и ромб, одна
/// кривая — с `M`.
fn reaches_clip(path: &Path, s: &Stroke<'_>, m: &[f32; 6], hw: f32) -> bool {
    let clip = s.clip.outer();
    if clip.is_empty() {
        return false;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut add = |p: DPoint| {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    };
    let mut rectilinear = true;
    for sub in &path.subpaths {
        add(sub.start);
        rectilinear &= sub.closed;
        let mut last = sub.start;
        for item in &sub.items {
            match *item {
                Item::Line(q) => {
                    add(q);
                    rectilinear &= q.0 == last.0 || q.1 == last.1;
                    last = q;
                }
                Item::Curve(a, b, c) => {
                    add(a);
                    add(b);
                    add(c);
                    rectilinear = false;
                    last = c;
                }
            }
        }
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        // Неконечные точки — своё правило Р13 дальше.
        return true;
    }
    let single = matches!(path.subpaths.as_slice(), [sub] if matches!(sub.items.as_slice(), [Item::Line(_)]) && !sub.closed);
    let cap = if s.cap == super::Cap::Square {
        std::f64::consts::SQRT_2
    } else {
        1.0
    };
    let join = match s.join {
        _ if single || rectilinear => 1.0,
        Join::Miter => f64::from(s.miter.max(1.0)),
        Join::Triangle => 2.0,
        _ => 1.0,
    };
    let k = f64::from(hw) * cap.max(join);
    let axis = |a: f32, b: f32| (f64::from(a) * f64::from(a) + f64::from(b) * f64::from(b)).sqrt();
    let ex = k * axis(m[0], m[2]) + 0.5;
    let ey = k * axis(m[1], m[3]) + 0.5;
    // `0 w` при `M` за f32 — 0·∞ = NaN (принцип 7: ошибка, а не тихая потеря): рамка не
    // известна — обводка идёт дальше (ревью диффа шагов 4–5, п. 5).
    if !(ex.is_finite() && ey.is_finite()) {
        return true;
    }
    x1 + ex > f64::from(clip.x0)
        && x0 - ex < f64::from(clip.x1)
        && y1 + ey > f64::from(clip.y0)
        && y0 - ey < f64::from(clip.y1)
}

/// Точка в `fixed` без зажима: ⌊256·v + 0,5⌋.
fn wide_fixed(p: DPoint) -> P {
    (
        (p.0 * 256.0 + 0.5).floor() as i64,
        (p.1 * 256.0 + 0.5).floor() as i64,
    )
}

impl Cut {
    fn new(s: &Stroke<'_>, reach: f64, tolerance: i64) -> Cut {
        let ext = 2.0 * reach;
        Cut {
            x0: s.frame.x0 - ext,
            y0: s.frame.y0 - ext,
            x1: s.frame.x1 + ext,
            y1: s.frame.y1 + ext,
            tolerance,
        }
    }

    fn contains(&self, p: DPoint) -> bool {
        p.0 >= self.x0 && p.0 <= self.x1 && p.1 >= self.y0 && p.1 <= self.y1
    }

    /// Доли [t0, t1] отрезка `p → q` внутри рамки (Лян — Барски).
    fn clip(&self, p: DPoint, q: DPoint) -> Option<(f64, f64)> {
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (pk, qk) in [
            (-dx, p.0 - self.x0),
            (dx, self.x1 - p.0),
            (-dy, p.1 - self.y0),
            (dy, self.y1 - p.1),
        ] {
            if pk == 0.0 {
                if qk < 0.0 {
                    return None;
                }
            } else {
                let r = qk / pk;
                if pk < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        (t0 <= t1).then_some((t0, t1))
    }

    /// Элементы подпутя в `f64` по порядку, с замыкающим: кривая в рамке — кривой,
    /// с опорой за рамкой — ломаной (`research/21`, S1-14 Р4). `out` вернул `false` —
    /// обход останавливается.
    fn elements(
        &self,
        sub: &crate::path::Subpath,
        out: &mut dyn FnMut(DPoint, Elem) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        let start = sanitize(sub.start);
        let mut at = start;
        for item in &sub.items {
            match *item {
                Item::Line(q) => {
                    let q = sanitize(q);
                    if !out(at, Elem::line(q))? {
                        return Ok(());
                    }
                    at = q;
                }
                Item::Curve(a, b, c) => {
                    let (a, b, c) = (sanitize(a), sanitize(b), sanitize(c));
                    if [at, a, b, c].iter().all(|p| self.contains(*p)) {
                        let curve = Elem {
                            q: c,
                            controls: Some((a, b)),
                            close: false,
                        };
                        if !out(at, curve)? {
                            return Ok(());
                        }
                    } else {
                        let far = [at, a, b, c];
                        let k = flatten::far_samples(&far, self.tolerance);
                        let n = 1u32 << k;
                        let mut from = at;
                        for i in 1..=n {
                            let point = if i == n {
                                c
                            } else {
                                flatten::far_point(&far, f64::from(i) / f64::from(n))
                            };
                            if !out(from, Elem::line(point))? {
                                return Ok(());
                            }
                            from = point;
                        }
                    }
                    at = c;
                }
            }
        }
        if sub.closed {
            let close = Elem {
                q: start,
                controls: None,
                close: true,
            };
            out(at, close)?;
        }
        Ok(())
    }

    /// Что делает рамка с элементом из `at` при открытом или нет текущем куске.
    fn act(&self, at: DPoint, el: &Elem, open: bool) -> Act {
        if el.controls.is_some() {
            return Act {
                begin: (!open).then_some(at),
                end: Some(el.q),
                open: true,
            };
        }
        let Some((t0, t1)) = self.clip(at, el.q) else {
            return Act {
                begin: None,
                end: None,
                open: false,
            };
        };
        let point = |t: f64| (at.0 + (el.q.0 - at.0) * t, at.1 + (el.q.1 - at.1) * t);
        Act {
            begin: (!open || t0 > 0.0).then(|| point(t0)),
            end: Some(if t1 < 1.0 { point(t1) } else { el.q }),
            open: t1 >= 1.0,
        }
    }

    /// Отрезков подпутя до порождения (Р14): отрезок — 1, кривая в рамке — по §9.1,
    /// дальняя — 2^k точек `research/21`; точки не перебираются. Остаток предела —
    /// `left`: больше него — нижняя граница без досчёта ([`curve_pieces`]).
    fn count(&self, sub: &crate::path::Subpath, flat: &Flat, left: u64) -> u64 {
        let mut total = u64::from(sub.closed);
        let mut at = sanitize(sub.start);
        for item in &sub.items {
            let n = match *item {
                Item::Line(q) => {
                    at = sanitize(q);
                    1
                }
                Item::Curve(a, b, c) => {
                    let (a, b, c) = (sanitize(a), sanitize(b), sanitize(c));
                    let n = if [at, a, b, c].iter().all(|p| self.contains(*p)) {
                        let p = [wide_fixed(at), wide_fixed(a), wide_fixed(b), wide_fixed(c)];
                        match curve_pieces(&p, flat.samples(&p), left) {
                            Ok(n) => n,
                            Err(lower) => return total.saturating_add(lower),
                        }
                    } else {
                        1u64 << flatten::far_samples(&[at, a, b, c], self.tolerance)
                    };
                    at = c;
                    n
                }
            };
            total = total.saturating_add(n);
            // Сумма уже больше остатка — дальше не считать.
            if total > left {
                return total;
            }
        }
        total
    }

    /// Первый проход: разрезан ли подпуть, где кончается кусок из начала, открыт ли
    /// конец — без записи.
    fn scan(&self, sub: &crate::path::Subpath) -> Result<Scan, Error> {
        let start = sanitize(sub.start);
        let mut open = self.contains(start);
        let mut scan = Scan {
            cut: !open,
            head: None,
            open: false,
        };
        let mut index = 0usize;
        self.elements(sub, &mut |at, el| {
            let act = self.act(at, &el, open);
            if act.begin.is_some() || !act.open {
                scan.cut = true;
            }
            if !act.open && scan.head.is_none() {
                scan.head = Some(index);
            }
            open = act.open;
            index += 1;
            Ok(true)
        })?;
        scan.open = open;
        Ok(scan)
    }

    /// Второй проход: куски в обводчик потоком. Замкнутый подпуть, разрезанный вне
    /// начала, — хвост, затем голова (из начала до первого выхода) одним подпутём.
    fn emit(
        &self,
        sub: &crate::path::Subpath,
        scan: &Scan,
        flat: &Flat,
        stream: &mut dyn Stream,
    ) -> Result<(), Error> {
        let start = sanitize(sub.start);
        let begins = self.contains(start);
        if !scan.cut {
            stream.open(wide_fixed(start), sub.closed);
            self.elements(sub, &mut |at, el| {
                feed(
                    &mut |e, nf, close| stream.push(e, nf, close),
                    flat,
                    at,
                    &el,
                    el.q,
                    el.close,
                )?;
                Ok(true)
            })?;
            return stream.close(&mut |out| {
                self.elements(sub, &mut |at, el| {
                    feed(out, flat, at, &el, el.q, el.close)?;
                    Ok(true)
                })
            });
        }
        let merge = sub.closed && begins && scan.open;
        let mut open = begins;
        // Кусок из начала при слиянии откладывается до конца.
        let mut deferred = merge;
        let mut active = begins && !merge;
        if active {
            stream.open(wide_fixed(start), false);
        }
        self.elements(sub, &mut |at, el| {
            let act = self.act(at, &el, open);
            if let Some(point) = act.begin {
                deferred = false;
                active = true;
                stream.open(wide_fixed(point), false);
            }
            if let Some(end) = act.end
                && !deferred
            {
                let from = act.begin.unwrap_or(at);
                feed(
                    &mut |e, nf, c| stream.push(e, nf, c),
                    flat,
                    from,
                    &el,
                    end,
                    false,
                )?;
            }
            if !act.open {
                if active && !deferred {
                    stream.close(&mut |_| Ok(()))?;
                    active = false;
                }
                deferred = false;
            }
            open = act.open;
            Ok(true)
        })?;
        if !active {
            return Ok(());
        }
        if merge {
            // Голова: из начала до первого выхода.
            let last = scan.head.unwrap_or(0);
            let mut index = 0usize;
            let mut open = true;
            self.elements(sub, &mut |at, el| {
                let act = self.act(at, &el, open);
                if let Some(end) = act.end {
                    feed(
                        &mut |e, nf, c| stream.push(e, nf, c),
                        flat,
                        at,
                        &el,
                        end,
                        false,
                    )?;
                }
                open = act.open;
                index += 1;
                Ok(index <= last && act.open)
            })?;
        }
        // Разрезанный подпуть открыт: переноса пунктира нет.
        stream.close(&mut |_| Ok(()))
    }
}

/// Элемент обхода за пределом: конец, опоры кривой в рамке, замыкающий.
#[derive(Clone, Copy, Debug)]
struct Elem {
    q: DPoint,
    controls: Option<(DPoint, DPoint)>,
    close: bool,
}

impl Elem {
    fn line(q: DPoint) -> Elem {
        Elem {
            q,
            controls: None,
            close: false,
        }
    }
}

/// Действие рамки над элементом: начало нового куска, конец части внутри, открыт ли
/// кусок после элемента.
struct Act {
    begin: Option<DPoint>,
    end: Option<DPoint>,
    open: bool,
}

/// Итог первого прохода.
struct Scan {
    cut: bool,
    /// Номер элемента, на котором кончается кусок из начала.
    head: Option<usize>,
    /// Конец подпутя внутри рамки.
    open: bool,
}

/// Часть элемента в приёмник: отрезок к `end` или кривая целиком (её `end` — конец);
/// `close` — замыкающий отрезок подпутя, не разрезанного рамкой.
fn feed(
    out: &mut dyn FnMut(P, bool, bool) -> Result<(), Error>,
    flat: &Flat,
    from: DPoint,
    el: &Elem,
    end: DPoint,
    close: bool,
) -> Result<(), Error> {
    match el.controls {
        Some((a, b)) => {
            let p = [
                wide_fixed(from),
                wide_fixed(a),
                wide_fixed(b),
                wide_fixed(end),
            ];
            flat.curve(&p, out)
        }
        None => out(wide_fixed(end), false, close),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Своё правило Р13: отрезок через рамку режется, части вне рамки отбрасываются;
    /// замкнутый подпуть, разрезанный вне начала, — хвост и голова одним куском.
    #[test]
    fn cut_scan_merges_tail_and_head() {
        let cut = Cut {
            x0: -10.0,
            y0: -10.0,
            x1: 110.0,
            y1: 110.0,
            tolerance: 256,
        };
        let sub = crate::path::Subpath {
            start: (50.0, 50.0),
            items: vec![
                Item::Line((1e12, 50.0)),
                Item::Line((1e12, 60.0)),
                Item::Line((50.0, 60.0)),
            ],
            closed: true,
        };
        let m = Matrix::new(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let flat = Flat::new(&m, 0.5, 256);
        let scan = cut.scan(&sub).unwrap();
        assert!(scan.cut && scan.open);
        assert_eq!(scan.head, Some(0));
        // Счёт — все элементы с замыкающим, и вне рамки тоже.
        assert_eq!(cut.count(&sub, &flat, u64::MAX), 4);
    }
}
