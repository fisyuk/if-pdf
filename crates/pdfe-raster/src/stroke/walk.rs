//! Проход по отрезкам подпутя (§2 пп. 7–8): пропуск нулевых и пометки (§11.1),
//! векторы толщины (§3), подгонка (§5), тип вершины (§7.3), начало и окончание куска
//! (§2), закраска куска (§12) и тонкие отрезки (§4.2). Поток: кусок строится, когда
//! пришёл следующий отрезок; у замкнутого подпутя хранится первый.

use std::cell::{Cell, RefCell};

use super::adjust::{self, Target};
use super::geom::{Matrix, P, add, sub, trunc};
use super::piece::{self, End, Outline, Seg, Shape, Start};
use super::thin;
use super::{Cap, Gradient, Join, Stroke, StrokeWork, charge};
use crate::fill::{Coverage, Fill, Rule, Variant, fill};
use crate::limits::{Error, Limits};
use crate::path::{Item, Path, Subpath};
use crate::region::{PixelRect, Runs};

/// Направление точки и нулевой касательной — 1 px по x устройства при любом
/// `/Rotate` (§11.2, §14; замер автора брифа 1, З1 шага 0).
const DOT: P = (256, 0);

/// Постоянные одной обводки.
pub(crate) struct Ctx<'a> {
    pub(crate) s: &'a Stroke<'a>,
    pub(crate) matrix: Matrix,
    pub(crate) hw: f32,
    /// Вся обводка тонкая (§4.1): нулевая толщина или ненулевая, тонкая для gs, при
    /// [`Ctx::thin_as_gs`].
    pub(crate) thin: bool,
    /// Ненулевая толщина, тонкая для gs, идёт тонким путём, как у gs: подгонка (ISO
    /// 32000-1 §10.6.5: тоньше половины пикселя — однопиксельная линия), глиф Type 3
    /// (§10.6.4, последний абзац) или режим gs. Иначе — кусками (§10.6.4).
    pub(crate) thin_as_gs: bool,
    pub(crate) check: f32,
    /// В обводке правило стандарта заменило правило gs (тонкая ненулевая без подгонки,
    /// ошибка `a[0]`, мелкий пунктир, подгонка gs при незаданном `/SA`):
    /// [`StrokeWork::gs_differs`].
    pub(crate) differs: Cell<bool>,
    /// Рамка обтравки: тело тонкого отрезка перебирается только в ней.
    pub(crate) bounds: PixelRect,
    /// Допуск спрямления дуг куска (`research/21` §3.1).
    pub(crate) tolerance: i64,
    /// Общий путь обводки под прозрачностью ([`crate::Variant::Transparent`],
    /// `research/27` §17.3): куски и многоугольники тонких отрезков не закрашиваются
    /// сразу, а копятся подпутями и заливаются один раз в конце обводки; с ним — его
    /// память в байтах (предел `memory` заливки). `None` — без прозрачности.
    pub(crate) combined: RefCell<Option<(Vec<Subpath>, u64)>>,
}

/// Отрезок подпутя после спрямления и пунктира: конец, пометка «не первый» и у
/// «отрезка-штриха» — касательная (§10.3).
#[derive(Clone, Copy, Debug)]
struct Raw {
    o: P,
    e: P,
    nf: bool,
    tan: Option<P>,
}

/// Отрезок, оставшийся после пропуска нулевых (§11.1).
#[derive(Clone, Copy, Debug)]
struct Eff {
    o: P,
    e: P,
    nf: bool,
    some: bool,
    tan: Option<P>,
    zero: bool,
    /// Точка: нулевая касательная заменена направлением [`DOT`] (§10.5, §11.2).
    dot: bool,
}

/// Повторный обход подпутя: отрезки — конец, «не первый», замыкающий.
pub(crate) type Replay<'r> =
    dyn FnMut(&mut dyn FnMut(P, bool, bool) -> Result<(), Error>) -> Result<(), Error> + 'r;

/// Приёмник отрезков подпутей после спрямления: обводчик или пунктир перед ним.
pub(crate) trait Stream {
    /// Новый подпуть; замкнутость известна сразу.
    fn open(&mut self, start: P, closed: bool);
    /// Отрезок к `e`: «не первый», замыкающий.
    fn push(&mut self, e: P, nf: bool, close: bool) -> Result<(), Error>;
    /// Конец подпутя; `replay` — повторный обход (перенос пунктира, §10.3).
    fn close(&mut self, replay: &mut Replay<'_>) -> Result<(), Error>;
    /// Счёт отрезков за страницу до порождения (Р14): предел `stroke_segments`.
    fn charge(&mut self, need: u64, limit: u64) -> Result<(), Error>;
    /// Остаток предела `stroke_segments` при пределе `limit`.
    fn left(&self, limit: u64) -> u64;
}

impl Stream for Walker<'_, '_> {
    fn open(&mut self, start: P, closed: bool) {
        self.begin(start, closed);
    }

    fn push(&mut self, e: P, nf: bool, _close: bool) -> Result<(), Error> {
        self.segment(e, nf, None)
    }

    fn close(&mut self, _replay: &mut Replay<'_>) -> Result<(), Error> {
        self.end()
    }

    fn charge(&mut self, need: u64, limit: u64) -> Result<(), Error> {
        charge("stroke_segments", &mut self.spent.segments, need, limit)
    }

    fn left(&self, limit: u64) -> u64 {
        limit.saturating_sub(self.spent.segments)
    }
}

/// Обводчик подпутей одной обводки.
pub(crate) struct Walker<'w, 'a> {
    ctx: &'w Ctx<'a>,
    gradient: &'w mut Gradient,
    pub(crate) spent: &'w mut StrokeWork,
    out: &'w mut dyn FnMut(&Runs) -> Result<(), Error>,
    pixels: Vec<(i64, i64)>,
    /// Работа заливок кусков на начало обводки (`Work::total`): остаток предела `work`
    /// считается от неё.
    work_start: u64,
    // Подпуть.
    start: P,
    cur: P,
    closed: bool,
    raws: u64,
    all_zero: bool,
    pending: Option<Raw>,
    carry_first: bool,
    carry_some: bool,
    effective: u64,
    prev: Option<Seg>,
    first: Option<Seg>,
    /// Тип вершины перед `prev`.
    prev_end: Option<End>,
    /// Рамка контура обводки в `fixed` (`research/27` §17.5: контур «strokepath» —
    /// куски, контуры «под стыком» и многоугольники тонких отрезков §17.4).
    contour: Option<[i64; 4]>,
    /// Был тонкий отрезок без признака (тонкая линия §4.2): рамка контура — в
    /// [`StrokeWork::thin_frame`].
    thin_plain: bool,
    /// Тонкий отрезок «всей тонкой» обводки, ждущий следующего или конца подпутя: его
    /// конец по `J` известен только тогда (нулевые отрезки после него пропускаются,
    /// §11.1). Начало, конец, номер, начало по `J`.
    thin_held: Option<(P, P, u64, bool)>,
}

impl<'w, 'a> Walker<'w, 'a> {
    /// Правило стандарта заменило правило gs ([`Ctx::differs`]).
    pub(crate) fn mark_differs(&self) {
        self.ctx.differs.set(true);
    }

    /// Режим gs ([`Stroke::gs`]).
    pub(crate) fn gs(&self) -> bool {
        self.ctx.s.gs
    }

    pub(crate) fn new(
        ctx: &'w Ctx<'a>,
        gradient: &'w mut Gradient,
        spent: &'w mut StrokeWork,
        out: &'w mut dyn FnMut(&Runs) -> Result<(), Error>,
    ) -> Self {
        let work_start = spent.fill.total();
        Walker {
            ctx,
            gradient,
            spent,
            out,
            pixels: Vec::new(),
            work_start,
            start: (0, 0),
            cur: (0, 0),
            closed: false,
            raws: 0,
            all_zero: true,
            pending: None,
            carry_first: false,
            carry_some: false,
            effective: 0,
            prev: None,
            first: None,
            prev_end: None,
            contour: None,
            thin_plain: false,
            thin_held: None,
        }
    }

    /// Конец обводки: рамка контура — в [`StrokeWork::thin_frame`], если в обводке была
    /// тонкая линия без признака (у gs под мягкой маской это рамка временной группы,
    /// `research/27` §17.5).
    pub(crate) fn finish(&mut self) {
        self.spent.thin_frame = if self.thin_plain { self.contour } else { None };
    }

    /// Рамку контура расширить рамкой `f`.
    fn extend_contour(&mut self, f: [i64; 4]) {
        self.contour = Some(match self.contour {
            None => f,
            Some(c) => [
                c[0].min(f[0]),
                c[1].min(f[1]),
                c[2].max(f[2]),
                c[3].max(f[3]),
            ],
        });
    }

    /// Новый подпуть из точки `start`; замкнутость известна сразу.
    pub(crate) fn begin(&mut self, start: P, closed: bool) {
        self.start = start;
        self.cur = start;
        self.closed = closed;
        self.raws = 0;
        self.all_zero = true;
        self.pending = None;
        self.carry_first = false;
        self.carry_some = false;
        self.effective = 0;
        self.prev = None;
        self.first = None;
        self.prev_end = None;
        self.thin_held = None;
    }

    /// Отрезок к `e`; у «отрезка-штриха» — касательная `tan`.
    pub(crate) fn segment(&mut self, e: P, nf: bool, tan: Option<P>) -> Result<(), Error> {
        let raw = Raw {
            o: self.cur,
            e,
            nf,
            tan,
        };
        self.cur = e;
        self.raws += 1;
        if raw.o != raw.e {
            self.all_zero = false;
        }
        match self.pending.replace(raw) {
            Some(previous) => self.raw(previous, false),
            None => Ok(()),
        }
    }

    /// Конец подпутя: последний отрезок, вырожденный подпуть (§11.2), последний кусок.
    pub(crate) fn end(&mut self) -> Result<(), Error> {
        if let Some(last) = self.pending.take() {
            self.raw(last, true)?;
        }
        // Последний отрезок «всей тонкой» обводки, за которым шли только нулевые (§11.1),
        // — с концом по `J` (ревью диффа шага 5в, п. 6).
        if let Some((o, e, index, start)) = self.thin_held.take() {
            let closed = self.closed && !self.all_zero;
            self.thin(o, e, index >= 1, start, !closed, false)?;
        }
        if self.raws == 0 {
            return Ok(());
        }
        if self.effective == 0 {
            if self.ctx.s.cap != Cap::Round {
                return Ok(());
            }
            let pt = self.start;
            self.push(
                Eff {
                    o: pt,
                    e: pt,
                    nf: false,
                    some: false,
                    tan: Some(DOT),
                    zero: true,
                    dot: true,
                },
                true,
            )?;
        }
        let Some(last) = self.prev.take() else {
            return Ok(());
        };
        let next = if self.closed && !self.all_zero {
            self.first
        } else {
            None
        };
        let end = self.vertex(&last, next.as_ref());
        self.piece(&last, next.as_ref(), end, self.effective - 1, true)
    }

    /// Пропуск нулевых отрезков с переносом пометок (§11.1); «отрезок-штрих» нулевой
    /// длины остаётся, если он последний в подпути (§10.5).
    fn raw(&mut self, raw: Raw, last: bool) -> Result<(), Error> {
        if raw.o == raw.e {
            if let Some(tan) = raw.tan
                && last
            {
                let dot = tan == (0, 0);
                return self.push(
                    Eff {
                        o: raw.o,
                        e: raw.e,
                        nf: raw.nf,
                        some: raw.nf,
                        tan: Some(if dot { DOT } else { tan }),
                        zero: true,
                        dot,
                    },
                    last,
                );
            }
            if !raw.nf {
                self.carry_first = true;
            }
            if self.effective > 0 && raw.nf {
                self.carry_some = true;
            }
            return Ok(());
        }
        let mut nf = raw.nf;
        if self.carry_first {
            nf = false;
            self.carry_first = false;
        }
        let some = nf || self.carry_some;
        self.carry_some = false;
        self.push(
            Eff {
                o: raw.o,
                e: raw.e,
                nf,
                some,
                tan: raw.tan,
                zero: false,
                dot: false,
            },
            last,
        )
    }

    /// Отрезок обводки: тонкая обводка — сразу (§4.2); иначе векторы, подгонка и кусок
    /// предыдущего отрезка.
    fn push(&mut self, eff: Eff, last: bool) -> Result<(), Error> {
        let index = self.effective;
        self.effective += 1;
        if self.ctx.thin {
            let closed = self.closed && !self.all_zero;
            if let Some((o, e, i, start)) = self.thin_held.take() {
                self.thin(o, e, i >= 1, start, false, false)?;
            }
            let start = index == 0 && !closed;
            if last {
                let single = self.raws == 1 && (!self.closed || self.all_zero);
                return self.thin(eff.o, eff.e, index >= 1, start, !closed, single);
            }
            self.thin_held = Some((eff.o, eff.e, index, start));
            return Ok(());
        }
        let ctx = self.ctx;
        let u = eff.tan.unwrap_or(sub(eff.e, eff.o));
        let (c, p, thin_gs) = ctx.matrix.vectors(ctx.hw, u, ctx.s.reflected);
        // Осевой отрезок, тонкий для gs при неравномерной матрице (§3 п. 6): при
        // `thin_as_gs` — тонким путём, как у gs; иначе куском (ISO 32000-1 §10.6.4:
        // толщина не нулевая) и счёт расхождения.
        let thin = thin_gs && ctx.thin_as_gs;
        if thin_gs && !thin {
            self.mark_differs();
        }
        let mut e = eff.e;
        // §10.5: нулевой «отрезок-штрих» с плоским концом — 1 px вперёд по касательной.
        if eff.zero && !eff.dot && ctx.s.cap == Cap::Butt {
            let k = (256.0 / u.0.unsigned_abs().max(u.1.unsigned_abs()) as f64) as f32;
            e = add(
                eff.o,
                (
                    trunc(u.0 as f64 * f64::from(k)),
                    trunc(u.1 as f64 * f64::from(k)),
                ),
            );
        }
        let mut seg = Seg {
            o: eff.o,
            e,
            c,
            p,
            u,
            thin,
            nf: eff.nf,
            some: eff.some,
        };
        // §5.4: начало второго и следующих отрезков подпутя стирает память.
        if index >= 1 {
            self.gradient.memory = None;
        }
        if !seg.thin {
            // Подгонка gs при незаданном `/SA` (ниже 150 dpi) — там, где она применима к
            // отрезку (§5.1: поперечный вектор осевой): счёт расхождения.
            if ctx.s.adjust != ctx.s.gs_adjust && (seg.p.0 == 0 || seg.p.1 == 0) {
                self.mark_differs();
            }
            if ctx.s.adjust {
                let single = last && self.raws == 1 && (!self.closed || self.all_zero);
                let mut fired = false;
                self.gradient.memory = adjust::apply(
                    Target {
                        o: &mut seg.o,
                        e: &mut seg.e,
                        p: &mut seg.p,
                        u: seg.u,
                    },
                    ctx.s.cap == Cap::Butt,
                    self.gradient.memory,
                    single,
                    256,
                    &mut fired,
                );
                if fired {
                    self.spent.gradient_after += 1;
                }
            } else {
                self.gradient.memory = None;
            }
        }
        match self.prev.take() {
            Some(prev) => {
                let end = self.vertex(&prev, Some(&seg));
                self.piece(&prev, Some(&seg), end, index - 1, false)?;
                self.prev_end = Some(end);
            }
            None => {
                if self.closed {
                    self.first = Some(seg);
                }
            }
        }
        self.prev = Some(seg);
        Ok(())
    }

    /// Тип вершины после `s` (§7.3).
    fn vertex(&self, s: &Seg, next: Option<&Seg>) -> End {
        let Some(next) = next else {
            return End::Cap;
        };
        let join = self.ctx.s.join;
        let jt = if next.nf && matches!(join, Join::Round | Join::None) {
            Join::Bevel
        } else {
            join
        };
        if jt == Join::None {
            return End::NoJoin;
        }
        if next.thin {
            return End::Butt;
        }
        if jt == Join::Round {
            return End::Join(Join::Round);
        }
        if s.nf && next.nf {
            return End::Arc;
        }
        End::Join(jt)
    }

    /// Кусок отрезка `s` номер `index` (§2): начало, окончание, контур «под стыком»,
    /// закраска.
    fn piece(
        &mut self,
        s: &Seg,
        next: Option<&Seg>,
        end: End,
        index: u64,
        last: bool,
    ) -> Result<(), Error> {
        let closed = self.closed && !self.all_zero;
        let after_nojoin = self.prev_end == Some(End::NoJoin);
        let mut start = if index == 0 {
            if closed { Start::Butt } else { Start::Cap }
        } else if after_nojoin && !self.closed {
            Start::Cap
        } else {
            Start::Butt
        };
        if end == End::NoJoin {
            start = if closed && last {
                if index == 0 || after_nojoin {
                    Start::Cap
                } else {
                    Start::Butt
                }
            } else {
                Start::Cap
            };
        }
        if s.thin {
            let single = last && self.raws == 1 && (!self.closed || self.all_zero);
            let cap_last = matches!(end, End::Cap | End::NoJoin);
            let forget = self.effective >= 2;
            return self.thin(s.o, s.e, forget, start == Start::Cap, cap_last, single);
        }
        let ctx = self.ctx;
        let shape = Shape {
            matrix: &ctx.matrix,
            cap: ctx.s.cap,
            check: ctx.check,
            r0: ctx.s.reflected,
        };
        let mut outline = Outline::default();
        piece::build(&mut outline, s, next, start, end, &shape)?;
        let some = match next {
            Some(n) if !last => s.some || n.some,
            _ => s.some || self.carry_some,
        };
        if let Some(n) = next
            && some
            && !n.thin
            && !matches!(end, End::Cap | End::NoJoin)
        {
            piece::under(&mut outline, s, n, ctx.s.reflected)?;
        }
        self.fill(outline)
    }

    /// Закраска куска заливкой S1-14 (§12; бриф Р6): ненулевое правило, «любая часть
    /// пикселя».
    fn fill(&mut self, outline: Outline) -> Result<(), Error> {
        let ctx = self.ctx;
        let edges = outline.edges(ctx.tolerance);
        charge(
            "stroke_edges",
            &mut self.spent.edges,
            edges,
            ctx.s.limits.edges,
        )?;
        if outline.beyond() {
            self.spent.beyond_gs = true;
        }
        super::record::push(&outline);
        self.spent.pieces += 1;
        if let Some(f) = outline.bounds() {
            self.extend_contour(f);
        }
        let subpaths = outline.subpaths();
        if let Some((all, bytes)) = ctx.combined.borrow_mut().as_mut() {
            // Память общего пути: элементы подпутей и запись подпутя — вдвое, на рост
            // вектора подпутей (ревью диффа шага 5в, п. 3). Предел — до добавления.
            let more: u64 = subpaths
                .iter()
                .map(|sub| {
                    (sub.items.capacity() as u64)
                        .saturating_mul(size_of::<Item>() as u64)
                        .saturating_add(2 * size_of::<Subpath>() as u64)
                })
                .fold(0, u64::saturating_add);
            *bytes = bytes.saturating_add(more);
            let limit = ctx.s.fill_limits.memory;
            if *bytes > limit {
                return Err(Error::Limit {
                    what: "memory",
                    need: *bytes,
                    limit,
                });
            }
            self.spent.fill.memory = self.spent.fill.memory.max(*bytes);
            all.extend(subpaths);
            return Ok(());
        }
        let path = Path::device(subpaths);
        // Остаток предела работы, положенный вызывающим, — за вычетом работы прежних
        // кусков этой обводки (S1-14, `Limits::work`).
        let used = self.spent.fill.total().saturating_sub(self.work_start);
        let limits = Limits {
            work: ctx.s.fill_limits.work.saturating_sub(used),
            ..*ctx.s.fill_limits
        };
        let (runs, work) = fill(
            &path,
            &Fill {
                rule: Rule::NonZero,
                coverage: Coverage::AnyPart,
                variant: ctx.s.variant,
                flatness: ctx.s.flatness,
                clip: ctx.s.clip,
                frame: ctx.s.frame,
                limits: &limits,
            },
        )?;
        let total = &mut self.spent.fill;
        total.edges = total.edges.saturating_add(work.edges);
        total.records = total.records.saturating_add(work.records);
        total.memory = total.memory.max(work.memory);
        total.double = total.double.saturating_add(work.double);
        if runs.is_empty() {
            return Ok(());
        }
        (self.out)(&runs)
    }

    /// Тонкий отрезок `a → b`: концы по `J` у начала (`cap_first`) и конца (`cap_last`)
    /// открытого подпутя, `single` — единственный отрезок (подгонка вдоль, §5.3),
    /// `forget` — отрезок не первый: под прозрачностью стирает память распознавателя
    /// (§5.4). Под прозрачностью — многоугольник в общий путь обводки
    /// ([`Walker::polygon`]); иначе тонкая линия (§4.2) внутри обтравки, а рамка
    /// многоугольника — в рамку контура ([`StrokeWork::thin_frame`]).
    fn thin(
        &mut self,
        a: P,
        b: P,
        forget: bool,
        cap_first: bool,
        cap_last: bool,
        single: bool,
    ) -> Result<(), Error> {
        let transparent = self.ctx.s.variant == Variant::Transparent;
        let seg = self.polygon_seg(a, b, single, transparent, forget);
        if transparent {
            super::record::thin(a, b);
            return match seg {
                Some(seg) => self.polygon(&seg, cap_first, cap_last),
                None => Ok(()),
            };
        }
        if let Some(seg) = seg {
            self.frame(&seg, cap_first, cap_last);
        }
        super::record::thin(a, b);
        let bounds = self.ctx.bounds;
        if bounds.is_empty() {
            return Ok(());
        }
        // Предел — до перебора (ревью безопасности, п. 2).
        charge(
            "stroke_thin_pixels",
            &mut self.spent.thin_pixels,
            thin::estimate(a, b, &bounds),
            self.ctx.s.limits.thin_pixels,
        )?;
        self.pixels.clear();
        thin::pixels(a, b, &bounds, &mut self.pixels);
        if self.pixels.is_empty() {
            return Ok(());
        }
        let runs = self.ctx.s.clip.cut(&thin::runs(&mut self.pixels));
        if runs.is_empty() {
            return Ok(());
        }
        (self.out)(&runs)
    }

    /// Отрезок многоугольника тонкого отрезка (`research/27` §17.4 пп. 1–2): у
    /// «горизонтального» (|dx| > |dy|) полутолщина — ½ px по y и вынос ½ px по x, иначе
    /// наоборот; подгонка — §5.2–§5.3 с F2 = 0. Память распознавателя (§5.4) многоугольник
    /// под прозрачностью (`memory`) пишет и стирает, как кусок; без неё не трогает. Отрезок
    /// нулевой длины не с круглым концом — `None` (§11.2).
    fn polygon_seg(&mut self, o: P, e: P, single: bool, memory: bool, forget: bool) -> Option<Seg> {
        let ctx = self.ctx;
        if o == e && ctx.s.cap != Cap::Round {
            return None;
        }
        let (dx, dy) = sub(e, o);
        let half = |v: i64| if v < 0 { -128 } else { 128 };
        let c = if dx.abs() > dy.abs() {
            (half(dx), 0)
        } else {
            (0, half(dy))
        };
        let p = if ctx.s.reflected {
            (c.1, -c.0)
        } else {
            (-c.1, c.0)
        };
        let u = if o == e { c } else { (dx, dy) };
        let mut seg = Seg {
            o,
            e,
            c,
            p,
            u,
            thin: false,
            nf: false,
            some: false,
        };
        let flat = ctx.s.cap == Cap::Butt;
        // Подгонка gs при незаданном `/SA` (ниже 150 dpi) двигает только многоугольник с
        // признаком (без него тонкая линия не подгоняется, §17.6) и только осевой: §17.4
        // п. 2 — поперёк, если поперечная координата концов одна; вдоль — у осевого же
        // (ревью диффа шага 5в, п. 1). Там — счёт расхождения, как у куска.
        if memory && ctx.s.adjust != ctx.s.gs_adjust && (o.0 == e.0 || o.1 == e.1) {
            self.mark_differs();
        }
        if memory {
            if forget {
                self.gradient.memory = None;
            }
            if ctx.s.adjust {
                let mut fired = false;
                self.gradient.memory = adjust::apply(
                    Target {
                        o: &mut seg.o,
                        e: &mut seg.e,
                        p: &mut seg.p,
                        u,
                    },
                    flat,
                    self.gradient.memory,
                    single,
                    0,
                    &mut fired,
                );
                if fired {
                    self.spent.gradient_after += 1;
                }
            } else {
                self.gradient.memory = None;
            }
        } else if ctx.s.adjust {
            let mut fired = false;
            adjust::apply(
                Target {
                    o: &mut seg.o,
                    e: &mut seg.e,
                    p: &mut seg.p,
                    u,
                },
                flat,
                None,
                single,
                0,
                &mut fired,
            );
        }
        Some(seg)
    }

    /// Многоугольник тонкого отрезка (`research/27` §17.4 п. 3): концы по `J` только у
    /// начала и конца открытого подпутя, между отрезками — торцы; в общий путь обводки.
    fn polygon(&mut self, seg: &Seg, cap_first: bool, cap_last: bool) -> Result<(), Error> {
        let ctx = self.ctx;
        let shape = Shape {
            matrix: &ctx.matrix,
            cap: ctx.s.cap,
            check: ctx.check,
            r0: ctx.s.reflected,
        };
        let start = if cap_first { Start::Cap } else { Start::Butt };
        let end = if cap_last { End::Cap } else { End::Butt };
        let mut outline = Outline::default();
        piece::build(&mut outline, seg, None, start, end, &shape)?;
        self.fill(outline)
    }

    /// Рамка многоугольника тонкого отрезка — в рамку контура обводки: концы `o ± p`,
    /// `e ± p` и вынос `c` у концов линии не с плоским `J` (полукруг радиуса ½ px лежит в
    /// той же рамке).
    fn frame(&mut self, seg: &Seg, cap_first: bool, cap_last: bool) {
        let ext = self.ctx.s.cap != Cap::Butt;
        let (o, e) = (
            if cap_first && ext {
                sub(seg.o, seg.c)
            } else {
                seg.o
            },
            if cap_last && ext {
                add(seg.e, seg.c)
            } else {
                seg.e
            },
        );
        for q in [add(o, seg.p), sub(o, seg.p), add(e, seg.p), sub(e, seg.p)] {
            self.extend_contour([q.0, q.1, q.0, q.1]);
        }
        self.thin_plain = true;
    }
}
