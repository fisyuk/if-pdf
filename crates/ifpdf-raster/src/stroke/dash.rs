//! Пунктир (§10): начальное состояние по фазе (§10.1), мелкий пунктир gs (§10.2) — только
//! счёт расхождения, штрихи рисуются по стандарту; разбиение подпутя на штрихи с переносом через начало замкнутого (§10.3),
//! точность положения (§10.4), «отрезки-штрихи» (§10.5), оценка числа штрихов (§10.6).
//! Штрихи идут в обводчик потоком; перенос — повторным обходом подпутя, без копии.

use super::charge;
use super::geom::{Matrix, P, fma, len, sub, trunc};
use super::walk::{Replay, Stream, Walker};
use super::{Cap, Dash};
use crate::limits::Error;

/// Начальное состояние пунктира (§10.1). Массив не копируется: его длину вызывающий
/// списывает в `stroke_segments` до разбора (промежуточное ревью диффа, п. 2).
#[derive(Clone, Debug)]
pub(crate) struct Pattern<'a> {
    a: &'a [f32],
    /// Период: Λ, у нечётного массива — 2Λ (§10.6).
    period: f64,
    idx: usize,
    ink: bool,
    rem: f32,
}

/// `v − ⌊q⌋·p` со слиянием (§0.1: «начальная фаза пунктира»).
fn reduce(v: f64, q: f64, p: f64) -> f64 {
    fma(-q.floor(), p, v)
}

impl<'a> Pattern<'a> {
    /// Массив по чтению gs (элементы ≥ 0, сумма > 0 — проверено интерпретатором) и фаза.
    pub(crate) fn new(dash: &Dash<'a>) -> Option<Pattern<'a>> {
        let a = dash.array;
        let n = a.len();
        if n == 0 {
            return None;
        }
        let mut lam = 0.0f32;
        for v in a {
            lam += *v;
        }
        if lam.is_nan() || lam <= 0.0 || lam.is_infinite() {
            return None;
        }
        let phi = dash.phase;
        let mut ink = true;
        // п. 1–3: период (у нечётного — удвоенный), остаток дважды; второе частное — во
        // f32.
        let p = if n % 2 == 1 {
            2.0 * f64::from(lam)
        } else {
            f64::from(lam)
        };
        let r1 = reduce(phi, phi / p, p) as f32;
        let q2 = f64::from((f64::from(r1) / p) as f32);
        let mut r = reduce(f64::from(r1), q2, p) as f32;
        if n % 2 == 1 && r >= lam {
            r -= lam;
            ink = false;
        }
        // п. 4: проход по элементам.
        let mut i = 0usize;
        loop {
            let ai = a.get(i).copied().unwrap_or(0.0);
            let d = r - ai;
            if !(d >= 0.0 && (d > 0.0 || ai != 0.0)) {
                break;
            }
            r = d;
            ink = !ink;
            i = (i + 1) % n;
        }
        let ai = a.get(i).copied().unwrap_or(0.0);
        Some(Pattern {
            period: p,
            idx: i,
            ink,
            rem: -(r - ai),
            a,
        })
    }

    /// §10.2: у gs мелкий пунктир — обводка сплошная. Здесь только для счёта
    /// расхождений: по ISO 32000-1 §8.4.3.6 штрихи рисуются при любой длине (§13;
    /// стандарт сильнее gs, решение Ильи 2026-11-29).
    pub(crate) fn small(&self, m: &Matrix, hw: f32) -> bool {
        let max = self.a.iter().copied().fold(0.0f32, f32::max);
        let mut g = 128.0f32;
        if hw > 1.0 {
            g /= hw;
        }
        let d = m.det.abs() * (max * max);
        d * 65_536.0 < g * g
    }

    fn element(&self, i: usize) -> f64 {
        f64::from(self.a.get(i).copied().unwrap_or(0.0))
    }
}

/// Отрезок подпутя, ждущий следующего: «последний» станет известен потом.
#[derive(Clone, Copy, Debug)]
struct Pending {
    e: P,
    nf: bool,
    close: bool,
}

/// Пунктир перед обводчиком: принимает отрезки подпутя, отдаёт штрихи.
pub(crate) struct Dasher<'d, 'w, 'a> {
    pattern: &'d Pattern<'d>,
    matrix: Matrix,
    cap: Cap,
    limit: u64,
    walker: &'d mut Walker<'w, 'a>,
    // Подпуть.
    start: P,
    closed: bool,
    wrap: bool,
    idx: usize,
    ink: bool,
    rem: f64,
    suppress: bool,
    cur: P,
    nonzero: bool,
    pending: Option<Pending>,
    // Штрих.
    active: bool,
    segments: u64,
    /// Второй проход переноса кончился.
    done: bool,
}

impl<'d, 'w, 'a> Dasher<'d, 'w, 'a> {
    pub(crate) fn new(
        pattern: &'d Pattern<'d>,
        matrix: Matrix,
        cap: Cap,
        limit: u64,
        walker: &'d mut Walker<'w, 'a>,
    ) -> Self {
        Dasher {
            pattern,
            matrix,
            cap,
            limit,
            walker,
            start: (0, 0),
            closed: false,
            wrap: false,
            idx: 0,
            ink: true,
            rem: 0.0,
            suppress: false,
            cur: (0, 0),
            nonzero: false,
            pending: None,
            active: false,
            segments: 0,
            done: false,
        }
    }

    fn reset(&mut self) {
        self.idx = self.pattern.idx;
        self.ink = self.pattern.ink;
        self.rem = f64::from(self.pattern.rem);
        self.cur = self.start;
    }

    /// Начало штриха в `p`.
    fn move_to(&mut self, p: P, closed: bool) -> Result<(), Error> {
        if self.active {
            self.walker.end()?;
        }
        self.walker.begin(p, closed);
        self.active = true;
        self.segments = 0;
        Ok(())
    }

    /// Отрезок штриха: первый отрезок каждого штриха — «первый» (§10.3).
    fn line_to(&mut self, p: P, tan: Option<P>, nf: bool) -> Result<(), Error> {
        if !self.active {
            self.move_to(p, false)?;
        }
        let nf = nf && self.segments > 0;
        self.segments += 1;
        self.walker.segment(p, nf, tan)
    }

    /// Отрезок к `e` (§10.3 пп. 1–4); `true` — второй проход переноса кончился.
    fn step(
        &mut self,
        e: P,
        nf: bool,
        close: bool,
        last: bool,
        second: bool,
    ) -> Result<bool, Error> {
        let u = sub(e, self.cur);
        let length = if u == (0, 0) {
            // п. 1: нулевой отрезок — только при круглых концах (и замыкающий
            // ненулевого подпутя).
            if self.cap != Cap::Round && !(close && self.nonzero) {
                return Ok(false);
            }
            0.0
        } else {
            self.nonzero = true;
            let v = self.matrix.inverse(u.0 as f64, u.1 as f64);
            len(v.0, v.1) / 256.0
        };
        // §10.6: переходов на отрезке — до порождения.
        let n = self.pattern.a.len() as f64;
        let estimate = (length / self.pattern.period).ceil() * n + 2.0;
        let estimate = if estimate.is_finite() {
            estimate.min(u64::MAX as f64) as u64
        } else {
            u64::MAX
        };
        charge(
            "stroke_segments",
            &mut self.walker.spent.segments,
            estimate,
            self.limit,
        )?;
        let mut left = length;
        let mut x = self.cur;
        let size = self.pattern.a.len();
        // п. 3: строгое `left > rem`, шаг отбрасывается отдельно.
        while left > self.rem {
            let fr = self.rem / length;
            let point = (
                x.0.saturating_add(trunc(u.0 as f64 * fr)),
                x.1.saturating_add(trunc(u.1 as f64 * fr)),
            );
            if self.ink {
                if !self.suppress {
                    let step = (point.0 - x.0).unsigned_abs() + (point.1 - x.1).unsigned_abs();
                    self.line_to(point, (step < 128).then_some(u), nf)?;
                }
            } else {
                self.move_to(point, false)?;
            }
            x = point;
            left -= self.rem;
            self.ink = !self.ink;
            if !self.ink {
                if second {
                    return Ok(true);
                }
                self.suppress = false;
            }
            self.idx = (self.idx + 1) % size;
            self.rem = self.pattern.element(self.idx);
        }
        // п. 4: остаток элемента — в `double`.
        self.rem -= left;
        if self.ink {
            if !self.suppress {
                let step = (e.0 - x.0).unsigned_abs() + (e.1 - x.1).unsigned_abs();
                let tan = (step < 128 && u != (0, 0)).then_some(u);
                self.line_to(e, tan, nf)?;
            }
        } else {
            self.move_to(e, false)?;
            if self.rem < 1.0 / 256.0 && (last || self.rem == 0.0) {
                if last {
                    // Нулевой штрих в конце подпутя — от точки X (3360758).
                    let step = (e.0 - x.0).unsigned_abs() + (e.1 - x.1).unsigned_abs();
                    let tan = (step < 128 && u != (0, 0)).then_some(u);
                    self.line_to(e, tan, nf)?;
                } else if self.pattern.element((self.idx + 1) % size) == 0.0 {
                    self.line_to(e, Some(u), nf)?;
                    self.idx = (self.idx + 2) % size;
                    self.ink = false;
                    self.rem = self.pattern.element(self.idx);
                    self.move_to(e, false)?;
                } else if self.idx == 0 && size >= 3 {
                    // Индекс остаётся (ISO 32000-1 §8.4.3.6: массив идёт по порядку). У gs
                    // здесь ошибка: индекс становится n − 1, и следующим берётся a[0]
                    // вместо a[1] (§10.3 п. 4, §13). Стандарт сильнее gs (решение Ильи
                    // 2026-11-29) — счёт; в режиме gs — как gs.
                    if self.walker.gs() {
                        self.idx = size - 1;
                    } else {
                        self.walker.mark_differs();
                    }
                }
            }
        }
        self.cur = e;
        Ok(false)
    }

    /// Отрезок с ожиданием следующего; второй проход — до первого промежутка.
    fn take(&mut self, next: Option<Pending>, second: bool) -> Result<(), Error> {
        if self.done {
            return Ok(());
        }
        let previous = match next {
            Some(next) => self.pending.replace(next),
            None => self.pending.take(),
        };
        if let Some(p) = previous
            && self.step(p.e, p.nf, p.close, next.is_none(), second)?
        {
            self.done = true;
        }
        Ok(())
    }
}

impl Stream for Dasher<'_, '_, '_> {
    fn open(&mut self, start: P, closed: bool) {
        self.start = start;
        self.closed = closed;
        self.pending = None;
        self.nonzero = false;
        self.done = false;
        self.active = false;
        self.reset();
        self.wrap = self.ink && closed;
        self.suppress = self.wrap;
        // Без переноса подпуть начинается штрихом (или промежутком) из первой точки.
        if !self.wrap {
            self.walker.begin(start, false);
            self.active = true;
            self.segments = 0;
        }
    }

    fn push(&mut self, e: P, nf: bool, close: bool) -> Result<(), Error> {
        self.take(Some(Pending { e, nf, close }), false)
    }

    fn charge(&mut self, need: u64, limit: u64) -> Result<(), Error> {
        charge(
            "stroke_segments",
            &mut self.walker.spent.segments,
            need,
            limit,
        )
    }

    fn left(&self, limit: u64) -> u64 {
        limit.saturating_sub(self.walker.spent.segments)
    }

    fn close(&mut self, replay: &mut Replay<'_>) -> Result<(), Error> {
        self.take(None, false)?;
        if self.wrap {
            // Перенос: второй проход с начала дорисовывает штрих до первого промежутка;
            // без штрихов в первом проходе подпуть — один замкнутый штрих.
            self.reset();
            self.suppress = false;
            if !self.active {
                self.move_to(self.start, true)?;
            }
            replay(&mut |e, nf, close| self.take(Some(Pending { e, nf, close }), true))?;
            self.take(None, true)?;
        }
        if self.active {
            self.active = false;
            self.walker.end()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(a: &[f32], phase: f64) -> Pattern<'_> {
        Pattern::new(&Dash { array: a, phase }).unwrap()
    }

    /// §10.1 п. 3: `−1` при `[4 2]` — то же, что фаза 5.
    #[test]
    fn negative_phase_wraps() {
        let a = pattern(&[4.0, 2.0], -1.0);
        let b = pattern(&[4.0, 2.0], 5.0);
        assert_eq!((a.idx, a.ink, a.rem), (b.idx, b.ink, b.rem));
        assert_eq!((b.idx, b.ink, b.rem), (1, false, 1.0));
    }

    /// §10.1 п. 1: нечётный массив — период удваивается, во втором проходе чернила и
    /// промежутки меняются местами.
    #[test]
    fn odd_array_doubles_period() {
        let p = pattern(&[3.0], 4.0);
        assert_eq!((p.idx, p.ink, p.rem, p.period), (0, false, 2.0, 6.0));
        // п. 4: нулевой элемент при остатке 0 сохраняется.
        let p = pattern(&[0.0, 2.0], 0.0);
        assert_eq!((p.idx, p.ink, p.rem), (0, true, 0.0));
    }

    /// §10.2: Ж49/Ж50 — `det` 0,99999994 даёт сплошную линию у `[0.5 0.5]` при `2 w`,
    /// `det` 1 — пунктир; 72 dpi `1 w`: 0,48828125 — сплошная, 0,5 — пунктир.
    #[test]
    fn small_dash_threshold() {
        let ctm = |a: f32, b: f32| Matrix::new(&[a, -b, -b, -a, 0.0, 40.0]);
        let p = pattern(&[0.5, 0.5], 0.0);
        assert!(p.small(&ctm(0.96, 0.28), 1.0));
        assert!(!p.small(&ctm(0.936, 0.352), 1.0));
        let m = Matrix::new(&[1.0, 0.0, 0.0, -1.0, 0.0, 40.0]);
        assert!(pattern(&[0.488_281_25], 0.0).small(&m, 0.5));
        assert!(!pattern(&[0.5], 0.0).small(&m, 0.5));
        // hw > 1: порог 0,5/hw.
        assert!(!pattern(&[0.300_781_25], 0.0).small(&m, 2.0));
        assert!(pattern(&[0.246_093_75], 0.0).small(&m, 2.0));
    }
}
