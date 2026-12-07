//! Заливка кусков шейдинга на устройстве (`research/26` §4.2, §5): правило центра,
//! линейная заливка трапеции и треугольника в целых (31-битная дробь цвета), полоса
//! края в «режиме клина» и сплошные многоугольники. Пиксель пишется, только если он в
//! области (`Area`) и в прямоугольнике `R` (§3.2).

use ifpdf_raster::{Area, PixelRect};

use super::num::P;
use crate::Error;
use crate::device::compose::{Compose, SpanInk};
use crate::list::Target;

/// Куда пишет шейдинг: плоскости, область, `R`, маска рисуемых плоскостей, счёт.
pub(crate) struct Canvas<'a> {
    pub(crate) target: &'a mut Target,
    pub(crate) region: &'a Area,
    /// `R` в пикселях (§3.2).
    pub(crate) r: PixelRect,
    /// Плоскость рисуется (оверпринт при OPM 0, §10.3).
    pub(crate) drawn: Vec<bool>,
    /// Записано пикселей (на все плоскости — один отсчёт).
    pub(crate) pixels: u64,
    /// Остаток предела `pixels` страницы.
    pub(crate) left: u64,
    /// Маска «плавного цвета»: запись шейдинга типов 2 и 3 снимает бит, типов 1, 4–7 —
    /// ставит свой источник (бриф S1-19, Р12). Под компоновщиком — `None`: отрезки идут в
    /// его буфер, маску он не ведёт (как у изображений, `image::write`).
    pub(crate) smooth: bool,
    /// Источник «плавного цвета» записи этого шейдинга; `None` — типы 2 и 3.
    pub(crate) source: Option<crate::Smooth>,
    pub(crate) error: Option<Error>,
    /// Предел страницы `pixels` (для текста ошибки).
    pub(crate) limit: u64,
    /// Записано до этого шейдинга (для текста ошибки).
    pub(crate) before: u64,
    /// Компоновщик (бриф S1-20, шаг 5г): отрезки — в его верхний буфер, а не в
    /// плоскости; объект начат (`compose_shading_begin`).
    pub(crate) compose: Option<&'a mut Compose>,
    /// Цвета отрезка по пикселю для компоновщика.
    pub(crate) row: Vec<u8>,
    /// Рамка группы шейдинга gs у узора (`research/27` §18.5) и признак: шейдинг рисовал
    /// вне неё (там gs не рисует — запись «по стандарту»).
    pub(crate) frame: Option<PixelRect>,
    pub(crate) outside: bool,
    /// Сдвиг записи (С3 ревью диффа посадки 3): шейдинг в ячейке узора-плитки строится в
    /// координатах растра ячейки (`r`, строки и пиксели рисующих), пишется со сдвигом
    /// плитки на устройство целым числом пикселей; `region` — уже на устройстве. Вне
    /// ячейки — (0, 0).
    pub(crate) shift: (i32, i32),
}

/// ⌈n/d⌉ при d > 0.
fn ceil_div(n: i128, d: i128) -> i128 {
    -((-n).div_euclid(d))
}

impl Canvas<'_> {
    fn count(&mut self, n: u64) -> bool {
        if self.error.is_some() {
            return false;
        }
        if n > self.left {
            self.error = Some(Error::Limit {
                what: "pixels",
                need: self.before.saturating_add(self.pixels).saturating_add(n),
                limit: self.limit,
            });
            return false;
        }
        self.left -= n;
        self.pixels += n;
        true
    }

    /// Строка или пиксель растра шейдинга на устройстве.
    fn y(&self, row: i32) -> i32 {
        row.saturating_add(self.shift.1)
    }

    fn x(&self, col: i32) -> i32 {
        col.saturating_add(self.shift.0)
    }

    /// Отрезки строки `row` растра шейдинга в пределах `[a, b)` внутри области — на
    /// устройстве.
    fn spans(&self, row: i32, a: i32, b: i32, out: &mut Vec<(i32, i32)>) {
        out.clear();
        if b <= a {
            return;
        }
        let (row, a, b) = (self.y(row), self.x(a), self.x(b));
        match self.region {
            Area::Rect(rect) => {
                if row >= rect.y0 && row < rect.y1 {
                    let (x0, x1) = (a.max(rect.x0), b.min(rect.x1));
                    if x0 < x1 {
                        out.push((x0, x1));
                    }
                }
            }
            Area::Runs(runs) => {
                for &[s0, s1] in runs.row(row) {
                    let (x0, x1) = (a.max(s0), b.min(s1));
                    if x0 < x1 {
                        out.push((x0, x1));
                    }
                }
            }
        }
    }

    /// Пиксель устройства в области.
    fn inside(&self, x: i32, y: i32) -> bool {
        match self.region {
            Area::Rect(rect) => x >= rect.x0 && x < rect.x1 && y >= rect.y0 && y < rect.y1,
            Area::Runs(runs) => runs.row(y).iter().any(|&[a, b]| x >= a && x < b),
        }
    }

    /// Ошибка записи — первая ошибка шейдинга.
    fn wrote(&mut self, result: Result<(), Error>) {
        if let Err(error) = result {
            self.error = Some(error);
        }
    }

    /// Запись маски «плавного цвета»: источник шейдинга или снятие; `None` — не ведётся.
    fn smooth_write(&self) -> Option<Option<crate::Smooth>> {
        self.smooth.then_some(self.source)
    }

    /// Отрезок в компоновщик (если он есть): `true` — отрезок ушёл туда.
    fn compose_span(&mut self, row: i32, x0: i32, x1: i32, ink: SpanInk<'_>) -> bool {
        let Some(compose) = self.compose.as_deref_mut() else {
            return false;
        };
        if let Some(f) = &self.frame
            && x0 < x1
            && (row < f.y0 || row >= f.y1 || x0 < f.x0 || x1 > f.x1)
        {
            self.outside = true;
        }
        if let Err(error) = compose.object_span(row, x0, x1, ink, &self.drawn)
            && self.error.is_none()
        {
            self.error = Some(error);
        }
        true
    }

    /// Строка `row`, пиксели `[a, b)` (уже в `R`) сплошным цветом `cv` (16 бит).
    pub(crate) fn solid_row(&mut self, row: i32, a: i32, b: i32, cv: &[u16]) {
        let mut spans = Vec::new();
        self.spans(row, a, b, &mut spans);
        let row = self.y(row);
        for (x0, x1) in spans {
            if !self.count((x1 - x0) as u64) {
                return;
            }
            if self.compose_span(row, x0, x1, SpanInk::Planes(cv)) {
                continue;
            }
            let smooth = self.smooth_write();
            let result = self.target.solid(row, (x0, x1), cv, &self.drawn, smooth);
            self.wrote(result);
        }
    }

    /// Столбец `col`, строки `[a, b)` (уже в `R`) сплошным цветом (полоса со сменой
    /// осей, §4.2).
    pub(crate) fn solid_column(&mut self, col: i32, a: i32, b: i32, cv: &[u16]) {
        let col = self.x(col);
        for row in a..b {
            let row = self.y(row);
            if !self.inside(col, row) {
                continue;
            }
            if !self.count(1) {
                return;
            }
            if self.compose_span(row, col, col + 1, SpanInk::Planes(cv)) {
                continue;
            }
            let smooth = self.smooth_write();
            let result = self
                .target
                .solid(row, (col, col + 1), cv, &self.drawn, smooth);
            self.wrote(result);
        }
    }

    /// Строка `row`, пиксели `[a, b)` (в `R`) линейным цветом §5 п. 6:
    /// c = c0 + ⌊(i − il)·(c1 − c0)/den⌋, отсчёт — c >> 15 (16 бит), c >> 23 (8 бит).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linear_row(
        &mut self,
        row: i32,
        a: i32,
        b: i32,
        il: i32,
        den: i64,
        c0: &[i64],
        c1: &[i64],
    ) {
        let mut spans = Vec::new();
        self.spans(row, a, b, &mut spans);
        let (row, il) = (self.y(row), self.x(il));
        for (x0, x1) in spans {
            if !self.count((x1 - x0) as u64) {
                return;
            }
            if let Some(compose) = self.compose.as_deref() {
                // Буфер компоновщика 8 бит: отсчёт c >> 23, как у 8-битной плоскости; 16 бит
                // (бриф S1-30, Р3): c >> 15, как у 16-битной.
                let (process, spots) = compose.span_channels();
                let value = |k: usize, i: i32| -> i64 {
                    let ca = c0.get(k).copied().unwrap_or(0);
                    let cb = c1.get(k).copied().unwrap_or(ca);
                    let d = (i128::from(i - il) * i128::from(cb - ca)).div_euclid(i128::from(den));
                    ca + d as i64
                };
                if compose.sixteen() {
                    let channel = |k: usize, i: i32| (value(k, i) >> 15).clamp(0, 65535) as u16;
                    let mut buf = Vec::with_capacity((x1 - x0) as usize * (process + spots));
                    for i in x0..x1 {
                        buf.extend((0..process).map(|k| channel(k, i)));
                        buf.extend((0..spots).map(|j| channel(4 + j, i)));
                    }
                    self.compose_span(row, x0, x1, SpanInk::Row16(&buf));
                    continue;
                }
                // 8 бит — `eight` верхнего буфера (бриф S1-71): cv ≫ 8 равно c >> 23,
                // буфер устройства RGB или серого — округлением.
                let eight = compose.eight();
                let channel = |k: usize, i: i32| eight((value(k, i) >> 15).clamp(0, 65535) as u16);
                let mut buf = std::mem::take(&mut self.row);
                buf.clear();
                for i in x0..x1 {
                    buf.extend((0..process).map(|k| channel(k, i)));
                    buf.extend((0..spots).map(|j| channel(4 + j, i)));
                }
                self.compose_span(row, x0, x1, SpanInk::Row(&buf));
                self.row = buf;
                continue;
            }
            let smooth = self.smooth_write();
            let result = self
                .target
                .linear(row, (x0, x1), (il, den), c0, c1, &self.drawn, smooth);
            self.wrote(result);
        }
    }
}

/// Край трапеции: от (x0, y0) к (x1, y1), y0 < y1 (в своих осях).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edge {
    pub(crate) a: P,
    pub(crate) b: P,
}

impl Edge {
    /// «Почти вертикальный» (§4.2): начало и конец — в одном интервале центров.
    fn vertical(&self) -> bool {
        (self.a.x + 127) & !255 == (self.b.x + 127) & !255
    }

    /// xl = ⌈X⌉ − 1 (§5 п. 3): наибольшее целое строго меньше пересечения края с
    /// центральной линией `yc`; у «почти вертикального» X — начало края.
    pub(crate) fn below(&self, yc: i64) -> i64 {
        if self.vertical() {
            return self.a.x - 1;
        }
        let dy = i128::from(self.b.y - self.a.y);
        let n =
            i128::from(self.a.x) * dy + i128::from(yc - self.a.y) * i128::from(self.b.x - self.a.x);
        (ceil_div(n, dy) - 1) as i64
    }
}

/// Конец пикселей строки линейной заливки (§5 п. 6 [2026-11-29]): при `ir = il` строка
/// пуста, при `ir < il` (края пересеклись после округлений) — один пиксель `il` (цветом
/// c0: у него i − il = 0).
fn row_end(il: i64, ir: i64) -> Option<i64> {
    (ir != il).then_some(ir.max(il + 1))
}

/// Первый пиксель с центром > xl: ⌊(xl − 128)/256⌋ + 1.
pub(crate) fn first_pixel(xl: i64) -> i64 {
    (xl - 128).div_euclid(256) + 1
}

/// Строки с y_from ≤ 256j + 128 < y_to.
fn rows(y_from: i64, y_to: i64) -> (i64, i64) {
    let j0 = ceil_div(i128::from(y_from - 128), 256) as i64;
    let j1 = ceil_div(i128::from(y_to - 128), 256) as i64;
    (j0, j1)
}

/// Цвет края в строке: c_s + ⌊(c_e − c_s)·(yc − ys)/(ye − ys)⌋ (§5 п. 1).
fn along(cs: i64, ce: i64, yc: i64, ys: i64, ye: i64) -> i64 {
    let n = i128::from(ce - cs) * i128::from(yc - ys);
    cs + n.div_euclid(i128::from(ye - ys)) as i64
}

/// Линейная трапеция §5: левый и правый края с цветами концов; строки в
/// `[y_from, y_to)` и в `R`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn trapezoid(
    canvas: &mut Canvas<'_>,
    left: Edge,
    right: Edge,
    lc: (&[i64], &[i64]),
    rc: (&[i64], &[i64]),
    y_from: i64,
    y_to: i64,
) {
    let r = canvas.r;
    let y_from = y_from.max(i64::from(r.y0) * 256);
    let y_to = y_to.min(i64::from(r.y1) * 256);
    if y_to <= y_from {
        return;
    }
    let (j0, j1) = rows(y_from, y_to);
    let n = lc.0.len();
    let mut cl = vec![0i64; n];
    let mut cr = vec![0i64; n];
    let mut c0 = vec![0i64; n];
    let mut c1 = vec![0i64; n];
    for j in j0..j1 {
        if canvas.error.is_some() {
            return;
        }
        let yc = 256 * j + 128;
        let xl = left.below(yc);
        let xr = right.below(yc);
        let il = first_pixel(xl);
        let ir = first_pixel(xr);
        let Some(last) = row_end(il, ir) else {
            continue;
        };
        for (((l, r), (&l0, &l1)), (&r0, &r1)) in cl
            .iter_mut()
            .zip(cr.iter_mut())
            .zip(lc.0.iter().zip(lc.1))
            .zip(rc.0.iter().zip(rc.1))
        {
            *l = along(l0, l1, yc, left.a.y, left.b.y);
            *r = along(r0, r1, yc, right.a.y, right.b.y);
        }
        let x0 = 256 * il + 128;
        let x1 = 256 * ir - 128;
        let den = (ir - il - 1).max(1);
        let w = i128::from(xr - xl);
        for (((o0, o1), &l), &r) in c0.iter_mut().zip(c1.iter_mut()).zip(&cl).zip(&cr) {
            let d = i128::from(r - l);
            if w == 0 {
                *o0 = l;
                *o1 = l;
            } else {
                *o0 = l + (d * i128::from(x0 - xl) / w) as i64;
                *o1 = l + (d * i128::from(x1 - xl) / w) as i64;
            }
        }
        let a = il.max(i64::from(r.x0));
        let b = last.min(i64::from(r.x1));
        if a >= b {
            continue;
        }
        canvas.linear_row(j as i32, a as i32, b as i32, il as i32, den, &c0, &c1);
    }
}

/// Трапеция «режима клина» (полоса края §4.2, клин §6.7): цвет по строке — от `c0`
/// при `y_from` к `c1` при `y_to`, по x не меняется. `swap` — оси переставлены: строка
/// своих осей — столбец устройства.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wedge(
    canvas: &mut Canvas<'_>,
    swap: bool,
    left: Edge,
    right: Edge,
    y_from: i64,
    y_to: i64,
    span: (i64, i64),
    c0: &[i64],
    c1: &[i64],
) {
    let r = if swap {
        PixelRect {
            x0: canvas.r.y0,
            y0: canvas.r.x0,
            x1: canvas.r.y1,
            y1: canvas.r.x1,
        }
    } else {
        canvas.r
    };
    let yb = y_from.max(i64::from(r.y0) * 256);
    let yt = y_to.min(i64::from(r.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    let n = c0.len();
    let mut cv = vec![0u16; n];
    for j in j0..j1 {
        if canvas.error.is_some() {
            return;
        }
        let yc = 256 * j + 128;
        let il = first_pixel(left.below(yc));
        let ir = first_pixel(right.below(yc));
        let a = il.max(i64::from(r.x0));
        let b = ir.min(i64::from(r.x1));
        if a >= b {
            continue;
        }
        for ((slot, &a), &b) in cv.iter_mut().zip(c0).zip(c1) {
            let c = along(a, b, yc, span.0, span.1);
            *slot = (c >> 15).clamp(0, 65535) as u16;
        }
        if swap {
            canvas.solid_column(j as i32, a as i32, b as i32, &cv);
        } else {
            canvas.solid_row(j as i32, a as i32, b as i32, &cv);
        }
    }
}

/// Сплошная трапеция (`swap` — в переставленных осях): строки `[y_from, y_to)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn solid_trapezoid(
    canvas: &mut Canvas<'_>,
    swap: bool,
    left: Edge,
    right: Edge,
    y_from: i64,
    y_to: i64,
    cv: &[u16],
) {
    let r = if swap {
        PixelRect {
            x0: canvas.r.y0,
            y0: canvas.r.x0,
            x1: canvas.r.y1,
            y1: canvas.r.x1,
        }
    } else {
        canvas.r
    };
    let yb = y_from.max(i64::from(r.y0) * 256);
    let yt = y_to.min(i64::from(r.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    for j in j0..j1 {
        if canvas.error.is_some() {
            return;
        }
        let yc = 256 * j + 128;
        let il = first_pixel(left.below(yc));
        let ir = first_pixel(right.below(yc));
        let a = il.max(i64::from(r.x0));
        let b = ir.min(i64::from(r.x1));
        if a >= b {
            continue;
        }
        if swap {
            canvas.solid_column(j as i32, a as i32, b as i32, cv);
        } else {
            canvas.solid_row(j as i32, a as i32, b as i32, cv);
        }
    }
}

/// Сплошной выпуклый многоугольник правилом центра (§4.2): строка — между крайними
/// пересечениями рёбер с центральной линией.
pub(crate) fn solid_polygon(canvas: &mut Canvas<'_>, pts: &[P], cv: &[u16]) {
    let r = canvas.r;
    let (Some(ymin), Some(ymax)) = (pts.iter().map(|p| p.y).min(), pts.iter().map(|p| p.y).max())
    else {
        return;
    };
    let yb = ymin.max(i64::from(r.y0) * 256);
    let yt = ymax.min(i64::from(r.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    let n = pts.len();
    for j in j0..j1 {
        if canvas.error.is_some() {
            return;
        }
        let yc = 256 * j + 128;
        let mut lo = i64::MAX;
        let mut hi = i64::MIN;
        for (k, &a) in pts.iter().enumerate() {
            let b = pts.get((k + 1) % n).copied().unwrap_or(a);
            if a.y == b.y {
                continue;
            }
            let edge = if a.y < b.y {
                Edge { a, b }
            } else {
                Edge { a: b, b: a }
            };
            if !(edge.a.y <= yc && yc < edge.b.y) {
                continue;
            }
            let x = edge.below(yc);
            lo = lo.min(x);
            hi = hi.max(x);
        }
        if lo > hi {
            continue;
        }
        let il = first_pixel(lo);
        let ir = first_pixel(hi);
        let a = il.max(i64::from(r.x0));
        let b = ir.min(i64::from(r.x1));
        if a < b {
            canvas.solid_row(j as i32, a as i32, b as i32, cv);
        }
    }
}

/// Сплошной четырёхугольник gs (§19.9 п. 1): вершины `q` по кругу `Q00, Q01, Q11, Q10`,
/// круг — от первой вершины с наименьшей y. Кусок режется горизонталями по y вершин на
/// трапеции; рёбра — две цепочки от нижней вершины к верхней (через q1 и через q3), у
/// невыпуклой цепочки — первое от низа ребро, перекрывающее полосу. Левое и правое
/// ребро — по одному признаку `orient` (знак произведения у нижней вершины) на весь
/// кусок: строка, где «левое» правее «правого», пуста. Коллинеарные стороны у нижней
/// вершины (`orient = 0`) — особые ветки gs не описаны: многоугольником. `clip` — `R` в
/// fixed, если кусок не помечен «внутри `R`»: трапеции режутся по §20.2.
pub(crate) fn solid_quadrangle(
    canvas: &mut Canvas<'_>,
    q: [P; 4],
    cv: &[u16],
    clip: Option<[i64; 4]>,
) {
    let [q0, q1, q2, q3] = q;
    // Первая по кругу вершина с наименьшей y и круг от неё.
    let v = if q0.y <= q1.y && q0.y <= q2.y && q0.y <= q3.y {
        [q0, q1, q2, q3]
    } else if q1.y <= q2.y && q1.y <= q3.y {
        [q1, q2, q3, q0]
    } else if q2.y <= q3.y {
        [q2, q3, q0, q1]
    } else {
        [q3, q0, q1, q2]
    };
    let [v0, v1, v2, v3] = v;
    let turn = i128::from(v1.x - v0.x) * i128::from(v3.y - v0.y)
        - i128::from(v1.y - v0.y) * i128::from(v3.x - v0.x);
    if turn == 0 {
        // Коллинеарность (§19.9 п. 1): обе стороны у нижней вершины вырождены — ничего;
        // иначе особые ветки gs на 2 трапеции не описаны — многоугольником.
        if v1 == v0 && v3 == v0 {
            return;
        }
        solid_polygon(canvas, &q, cv);
        return;
    }
    let e = |a: P, b: P| Edge { a, b };
    // Верхняя вершина (первая по кругу при равенстве) и две цепочки к ней: через q1
    // (вперёд по кругу) и через q3 (назад).
    let (forward, backward): (Vec<Edge>, Vec<Edge>) = if v1.y >= v2.y && v1.y >= v3.y {
        (vec![e(v0, v1)], vec![e(v0, v3), e(v3, v2), e(v2, v1)])
    } else if v2.y >= v3.y {
        (vec![e(v0, v1), e(v1, v2)], vec![e(v0, v3), e(v3, v2)])
    } else {
        (vec![e(v0, v1), e(v1, v2), e(v2, v3)], vec![e(v0, v3)])
    };
    // Ребро цепочки на полосе [ya, yb): первое от низа, идущее вверх и перекрывающее её.
    let active = |chain: &[Edge], ya: i64, yb: i64| -> Option<Edge> {
        chain
            .iter()
            .find(|e| e.a.y < e.b.y && e.a.y <= ya && yb <= e.b.y)
            .copied()
    };
    let mut ys = [v0.y, v1.y, v2.y, v3.y];
    ys.sort_unstable();
    for w in ys.windows(2) {
        let [ya, yb] = [w.first().copied(), w.get(1).copied()].map(|y| y.unwrap_or(0));
        if ya >= yb {
            continue;
        }
        let (Some(f), Some(b)) = (active(&forward, ya, yb), active(&backward, ya, yb)) else {
            continue;
        };
        // turn > 0: цепочка через q1 — справа.
        let (left, right) = if turn > 0 { (b, f) } else { (f, b) };
        match clip {
            Some(frame) => framed_trapezoid(canvas, left, right, ya, yb, frame, cv),
            None => solid_trapezoid(canvas, false, left, right, ya, yb, cv),
        }
    }
}

/// Частное с усечением к нулю (`T` в `research/26` §20.2).
fn quot(n: i128, d: i128) -> i64 {
    (n / d) as i64
}

/// Отвес `x` на `[lo, hi]`.
fn plumb(x: i64, lo: i64, hi: i64) -> Edge {
    Edge {
        a: P::new(x, lo),
        b: P::new(x, hi),
    }
}

/// Отвесное ребро: оба конца на одной x.
fn upright(e: &Edge) -> bool {
    e.a.x == e.b.x
}

/// x точной прямой ребра `e` на высоте `y`, округлённый наружу: у левого ребра — вниз,
/// у правого — вверх (`research/26` §20.2 п. 3).
fn x_at(e: &Edge, y: i64, outward_right: bool) -> i64 {
    let dy = i128::from(e.b.y - e.a.y);
    let n = i128::from(e.a.x) * dy + i128::from(y - e.a.y) * i128::from(e.b.x - e.a.x);
    if outward_right {
        ceil_div(n, dy) as i64
    } else {
        n.div_euclid(dy) as i64
    }
}

/// Ребро, привязанное к полосе `[lo, hi]` (§20.2 п. 3): начало ниже `lo` — на прямой
/// ребра у `lo`, конец выше `hi` — на прямой через новое начало и прежний конец у `hi`;
/// оба округлены наружу.
fn bind(e: Edge, lo: i64, hi: i64, outward_right: bool) -> Edge {
    let mut out = e;
    if e.a.y < lo {
        out.a = P::new(x_at(&e, lo, outward_right), lo);
    }
    if e.b.y > hi {
        out.b = P::new(x_at(&out, hi, outward_right), hi);
    }
    out
}

/// Зона, где граница строки — вертикаль рамки `wall`, а не ребро `e` (§20.2 п. 5):
/// полуинтервал `[from, to)` в fixed. `left` — ребро левое.
fn wall_zone(e: &Edge, wall: i64, lo: i64, hi: i64, left: bool) -> (i64, i64) {
    if upright(e) {
        return (lo, hi);
    }
    let h = i128::from(e.b.y - e.a.y);
    let run = i128::from(e.b.x - e.a.x);
    // Ребро уходит наружу (левое — влево, правое — вправо): вертикаль служит границей
    // выше пересечения, иначе — ниже.
    let outward = if left { run < 0 } else { run > 0 };
    let gap = if left {
        i128::from(if outward { e.a.x - wall } else { e.b.x - wall })
    } else {
        i128::from(if outward { wall - e.a.x } else { wall - e.b.x })
    };
    let rise = quot(gap * h, run.abs());
    if outward {
        (hi.min(lo + rise), hi)
    } else {
        (lo, lo.max(hi - rise))
    }
}

/// Сплошная трапеция под рамкой `R` (`frame` — `[x0, y0, x1, y1]` в fixed) по
/// `research/26` §20.2: `left` и `right` — целые рёбра куска, полоса — `[y_from, y_to)`.
/// Если ни одно ребро не пересекает вертикали рамки — обычная заливка; иначе рёбра
/// привязываются к полосе со сдвигом наружу, стык рёбер поднимает край полосы, а у
/// вертикалей рамки граница строки — сама вертикаль в своей зоне.
#[allow(clippy::too_many_arguments)]
fn framed_trapezoid(
    canvas: &mut Canvas<'_>,
    left: Edge,
    right: Edge,
    y_from: i64,
    y_to: i64,
    frame: [i64; 4],
    cv: &[u16],
) {
    let [fx0, fy0, fx1, fy1] = frame;
    // п. 1: полоса в рамке; рёбра целиком за рамкой.
    let mut lo = y_from.max(fy0);
    let mut hi = y_to.min(fy1);
    if lo >= hi || (left.a.x > fx1 && left.b.x > fx1) || (right.a.x < fx0 && right.b.x < fx0) {
        return;
    }
    let mut l = if left.a.x < fx0 && left.b.x < fx0 {
        plumb(fx0, lo, hi)
    } else {
        left
    };
    let mut r = if right.a.x > fx1 && right.b.x > fx1 {
        plumb(fx1, lo, hi)
    } else {
        right
    };
    // п. 2: решают концы целых рёбер.
    let crosses = |e: &Edge| (e.a.x < fx0) != (e.b.x < fx0) || (e.a.x > fx1) != (e.b.x > fx1);
    if !crosses(&l) && !crosses(&r) {
        solid_trapezoid(canvas, false, l, r, lo, hi, cv);
        return;
    }
    // п. 5: вертикали — по концам до привязки.
    let wl = fx0.max(l.a.x.min(l.b.x));
    let wr = fx1.min(r.a.x.max(r.b.x));
    // п. 3: привязка к полосе.
    l = bind(l, lo, hi, false);
    r = bind(r, lo, hi, true);
    if l.a.x < fx0 && l.b.x < fx0 {
        l = plumb(fx0, lo, hi);
    }
    if r.a.x > fx1 && r.b.x > fx1 {
        r = plumb(fx1, lo, hi);
    }
    // п. 4: стык внизу, затем вверху (по величинам после низа).
    if l.a.x > r.a.x {
        if upright(&l) && upright(&r) {
            return;
        }
        let gap = i128::from(l.a.x - r.a.x);
        let at = if upright(&l) {
            lo += quot(i128::from(r.b.y - r.a.y) * gap, i128::from(r.b.x - r.a.x));
            P::new(l.a.x, lo)
        } else {
            lo += quot(i128::from(l.b.y - l.a.y) * gap, i128::from(l.a.x - l.b.x));
            P::new(r.a.x, lo)
        };
        l.a = at;
        r.a = at;
        if lo >= hi {
            return;
        }
    }
    if l.b.x > r.b.x {
        if upright(&l) && upright(&r) {
            return;
        }
        let gap = i128::from(l.b.x - r.b.x);
        let at = if upright(&l) {
            hi -= quot(i128::from(r.b.y - r.a.y) * gap, i128::from(r.a.x - r.b.x));
            P::new(l.b.x, hi)
        } else {
            hi -= quot(i128::from(l.b.y - l.a.y) * gap, i128::from(l.b.x - l.a.x));
            P::new(r.b.x, hi)
        };
        l.b = at;
        r.b = at;
        if lo >= hi {
            return;
        }
    }
    // п. 5: зоны вертикалей; у двух рёбер, уходящих влево, левой зоны нет, если правая
    // кончается ниже её начала.
    let mut zl = wall_zone(&l, wl, lo, hi, true);
    let zr = wall_zone(&r, wr, lo, hi, false);
    if l.b.x < l.a.x && r.b.x < r.a.x && zr.1 < zl.0 {
        zl = (hi, hi);
    }
    // п. 6: строки с центром в полосе и в `R`, граница — по правилу центра.
    let px = canvas.r;
    let yb = lo.max(i64::from(px.y0) * 256);
    let yt = hi.min(i64::from(px.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    let within = |z: (i64, i64), yc: i64| z.0 <= yc && yc < z.1;
    for j in j0..j1 {
        if canvas.error.is_some() {
            return;
        }
        let yc = 256 * j + 128;
        let xl = if within(zl, yc) { wl - 1 } else { l.below(yc) };
        let xr = if within(zr, yc) { wr - 1 } else { r.below(yc) };
        let a = first_pixel(xl).max(i64::from(px.x0));
        let b = first_pixel(xr).min(i64::from(px.x1));
        if a < b {
            canvas.solid_row(j as i32, a as i32, b as i32, cv);
        }
    }
}

/// Линейный треугольник §5: ориентация, первая — с наименьшей y, разбиение на
/// трапеции.
pub(crate) fn triangle(canvas: &mut Canvas<'_>, p: [P; 3], c: [&[i64]; 3]) {
    let (mut p0, mut p1, mut p2) = (p[0], p[1], p[2]);
    let (mut c0, mut c1, mut c2) = (c[0], c[1], c[2]);
    let (dx1, dy1) = (i128::from(p1.x - p0.x), i128::from(p1.y - p0.y));
    let (dx2, dy2) = (i128::from(p2.x - p0.x), i128::from(p2.y - p0.y));
    if dx1 * dy2 < dx2 * dy1 {
        std::mem::swap(&mut p1, &mut p2);
        std::mem::swap(&mut c1, &mut c2);
    }
    // Первая — вершина с наименьшей y; тройка сдвигается по кругу.
    if p0.y <= p1.y && p0.y <= p2.y {
    } else if p1.y <= p0.y && p1.y <= p2.y {
        (p0, p1, p2) = (p1, p2, p0);
        (c0, c1, c2) = (c1, c2, c0);
    } else {
        (p0, p1, p2) = (p2, p0, p1);
        (c0, c1, c2) = (c2, c0, c1);
    }
    let e = |a: P, b: P| Edge { a, b };
    if p0.y == p1.y {
        trapezoid(canvas, e(p0, p2), e(p1, p2), (c0, c2), (c1, c2), p0.y, p2.y);
    } else if p1.y == p2.y {
        trapezoid(canvas, e(p0, p2), e(p0, p1), (c0, c2), (c0, c1), p0.y, p1.y);
    } else if p1.y < p2.y {
        trapezoid(canvas, e(p0, p2), e(p0, p1), (c0, c2), (c0, c1), p0.y, p1.y);
        trapezoid(canvas, e(p0, p2), e(p1, p2), (c0, c2), (c1, c2), p1.y, p2.y);
    } else {
        trapezoid(canvas, e(p0, p2), e(p0, p1), (c0, c2), (c0, c1), p0.y, p2.y);
        trapezoid(canvas, e(p2, p1), e(p0, p1), (c2, c1), (c0, c1), p2.y, p1.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §4.2: строки с центром в [y_from, y_to); столбцы с XL ≤ центр < XR.
    #[test]
    fn center_rule_rows_and_columns() {
        assert_eq!(rows(39 * 256 + 128, 160 * 256 + 128), (39, 160));
        assert_eq!(rows(40 * 256, 160 * 256), (40, 160));
        // Центр строки 40 (40·256 + 128) ниже y_from = 40·256 + 129 — строка не входит.
        assert_eq!(rows(40 * 256 + 129, 160 * 256 + 129), (41, 161));
        // Край x = 50 пикселей: первый центр > xl = 50·256 − 1 — пиксель 50 (50,5).
        let edge = Edge {
            a: P::new(50 * 256, 0),
            b: P::new(50 * 256, 256 * 10),
        };
        assert_eq!(first_pixel(edge.below(128)), 50);
        // Край 50,5: центр 50,5 = XL — входит (XL ≤ центр).
        assert_eq!(first_pixel(50 * 256 + 128 - 1), 50);
        assert_eq!(first_pixel(50 * 256 + 128), 51);
    }

    /// §5 п. 6: пересёкшиеся края дают один пиксель `il`, совпавшие — ни одного.
    #[test]
    fn crossed_edges_paint_one_pixel() {
        // Левый край на 10 пикселях, правый — на 9,5: il = 10, ir = 9.
        let left = Edge {
            a: P::new(10 * 256, 0),
            b: P::new(10 * 256, 2560),
        };
        let right = Edge {
            a: P::new(9 * 256 + 128, 0),
            b: P::new(9 * 256 + 128, 2560),
        };
        let il = first_pixel(left.below(128));
        let ir = first_pixel(right.below(128));
        assert!(ir < il);
        assert_eq!(row_end(il, ir), Some(il + 1));
        assert_eq!(row_end(il, il), None);
        assert_eq!(row_end(il, il + 3), Some(il + 3));
    }

    /// Закрашенные строки сплошного куска на холсте 20 × 30 (одна плоскость).
    fn painted(quad: bool, q: [P; 4]) -> Vec<(usize, usize)> {
        let mut planes = Target::Band(crate::band::Band::new(
            20,
            30,
            0..30,
            crate::Bits::Eight,
            u64::MAX,
            [ifpdf_model::Name::new(b"Cyan")],
            false,
        ));
        let r = PixelRect {
            x0: 0,
            y0: 0,
            x1: 20,
            y1: 30,
        };
        let region = Area::Rect(r);
        let mut canvas = Canvas {
            target: &mut planes,
            region: &region,
            r,
            drawn: vec![true],
            pixels: 0,
            left: u64::MAX,
            smooth: false,
            source: None,
            error: None,
            limit: u64::MAX,
            before: 0,
            compose: None,
            row: Vec::new(),
            frame: None,
            outside: false,
            shift: (0, 0),
        };
        if quad {
            solid_quadrangle(&mut canvas, q, &[65535], None);
        } else {
            solid_polygon(&mut canvas, &q, &[65535]);
        }
        let Target::Band(planes) = planes else {
            return Vec::new();
        };
        let Ok((list, _)) = planes.finish(false, &[]) else {
            return Vec::new();
        };
        let Some(crate::Samples::U8(ink)) = list.into_iter().next().map(|p| p.samples) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for y in 0..30 {
            let row = &ink[y * 20..y * 20 + 20];
            let n = row.iter().filter(|&&v| v != 0).count();
            if n > 0 {
                out.push((y, n));
            }
        }
        out
    }

    /// §19.9 п. 1: сплошной кусок gs — трапеции между цепочками от нижней вершины, левая и
    /// правая — по одному знаку у нижней вершины. У перекрученного куска (рёбра 0–1 и
    /// 3–2 пересекаются) строки, где «левая» цепочка правее «правой», пусты; многоугольник
    /// «min/max пересечений» их закрашивает. У выпуклого куска оба пути равны.
    #[test]
    fn solid_quadrangle_by_chains() {
        let twisted = [
            P::new(0, 0),
            P::new(2560, 3840),
            P::new(1280, 5120),
            P::new(2560, 1280),
        ];
        let ours = painted(true, twisted);
        let polygon = painted(false, twisted);
        // Рёбра пересекаются при y ≈ 2 987 (строка 11,7); строки 12…18 выше — только у
        // многоугольника.
        for y in 12..19 {
            assert!(ours.iter().all(|&(row, _)| row != y), "{ours:?}");
            assert!(polygon.iter().any(|&(row, _)| row == y), "{polygon:?}");
        }
        let convex = [
            P::new(512, 0),
            P::new(4096, 2560),
            P::new(2048, 6400),
            P::new(0, 3000),
        ];
        assert_eq!(painted(true, convex), painted(false, convex));
    }

    /// §19.9 п. 1: у сплошного четырёхугольника, у которого обе стороны при нижней
    /// вершине вырождены в точку, ничего не красится (многоугольник по центрам пикселей
    /// у такого отрезка тоже пуст — правило без следа на пикселях).
    #[test]
    fn solid_quadrangle_degenerate_sides() {
        let q = [
            P::new(1280, 1280),
            P::new(1280, 1280),
            P::new(3840, 5120),
            P::new(1280, 1280),
        ];
        assert!(painted(true, q).is_empty());
        assert_eq!(painted(true, q), painted(false, q));
    }

    /// §5 п. 1: цвет края — деление с округлением вниз.
    #[test]
    fn edge_color_floors() {
        assert_eq!(along(0, 10, 1, 0, 3), 3);
        assert_eq!(along(10, 0, 1, 0, 3), 6);
        assert_eq!(along(0, -10, 1, 0, 3), -4);
    }
}
