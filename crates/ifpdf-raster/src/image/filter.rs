//! Фильтр `/Interpolate` gs (§4.4; вариант (А) брифа S1-17, решение Ильи 2026-11-28):
//! раздельный, по компонентам исходного пространства, до перевода цвета. Ядро по оси —
//! Митчелл B = C = 1/3 при увеличении и 1:1, ступенька 1 − 3t² + 2|t|³ шириной ±1/s
//! при уменьшении (п. 2); центры, окно, нормировка, край-повтор (п. 3); целые веса в
//! 1/4096 с переносом ошибки (п. 4); проход x с округлением в байт, затем y во `frac`
//! (п. 5); FMA в многочлене Митчелла — `f64::mul_add` (п. 8). Смешение покрытия
//! `ImageMask` — [`blend`] (п. 7). Вход (п. 1) и выход (п. 6) — числа `ifpdf-image`.
//!
//! Значение выхода зависит только от своего окна, поэтому фильтр считает только
//! видимые столбцы и строки (п. 9: обрезка на значения не влияет).

use std::ops::Range;

use crate::limits::{Error, Limits, check, reserve};

/// The unit `frac` (§3.5).
pub const FRAC_ONE: u16 = 32760;

/// Input of pass x (item 1): a table byte 0…255 (1–8 bit, `ImageMask`) or `frac` 0…32 760 (16 bit).
/// Decided by the multiplier r of axis x (item 4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Depth {
    Byte,
    Frac,
}

/// Output of pass y (items 4–5): an image — `frac` 0…32 760, `ImageMask` — coverage 0…255.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Image,
    Mask,
}

/// The gs filter rules with a fallback (brief S1-17, A2, only variant (A)).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterRules {
    /// The step when reducing (item 2); fallback — Mitchell stretched by 1/s.
    pub step_downscale: bool,
    /// The intermediate byte after pass x (item 5); fallback — without rounding.
    pub byte_between: bool,
    /// Carrying the error of integer weights (item 4); fallback — rounding each weight.
    pub error_carry: bool,
    /// FMA in the Mitchell polynomial (item 8); fallback — multiplication and addition separately.
    pub fma: bool,
    /// A filter on an axis at 1:1 (item 2); fallback — no filter on such an axis.
    pub unit_axis: bool,
}

impl Default for FilterRules {
    fn default() -> Self {
        FilterRules {
            step_downscale: true,
            byte_between: true,
            error_carry: true,
            fma: true,
            unit_axis: true,
        }
    }
}

/// A filter axis: n samples → m outputs (n is `/Width` along a row or `/Height` across, m is Wout
/// or Hout §4.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Axis {
    pub n: u32,
    pub m: u32,
}

/// Митчелл–Нетравали B = C = 1/3, радиус 2 (п. 2), с FMA по п. 8.
fn mitchell(t: f64, fma: bool) -> f64 {
    let at = t.abs();
    let t2 = t * t;
    let t3 = at * t2;
    let p = if at < 1.0 {
        if fma {
            7.0f64.mul_add(t3, -12.0 * t2) + 16.0 / 3.0
        } else {
            7.0 * t3 + -12.0 * t2 + 16.0 / 3.0
        }
    } else if at < 2.0 {
        if fma {
            (-20.0f64).mul_add(at, (-7.0f64 / 3.0).mul_add(t3, 12.0 * t2)) + 32.0 / 3.0
        } else {
            -20.0 * at + (-7.0 / 3.0 * t3 + 12.0 * t2) + 32.0 / 3.0
        }
    } else {
        return 0.0;
    };
    p / 6.0
}

/// Ступенька 1 − 3t² + 2|t|³ при |t| < 1 (п. 2).
fn step(t: f64) -> f64 {
    let at = t.abs();
    if at < 1.0 {
        let t2 = t * t;
        1.0 - 3.0 * t2 + 2.0 * (at * t2)
    } else {
        0.0
    }
}

/// Ядро оси.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kernel {
    /// Митчелл, растянутый в `f` раз (f = 1 — п. 2; f = 1/s — откат ступеньки).
    Mitchell { f: f64 },
    /// Ступенька, растянутая в `f` = 1/s раз.
    Step { f: f64 },
    /// Без фильтра (откат оси 1:1).
    Identity,
}

/// Окно выхода i (п. 3): центр c = N/D, N = 2·i·n + n − m, D = 2m; номера отсчётов j от
/// ⌈(N − R·D)/D⌉ до ⌊(N + R·D)/D⌋, всё в double.
#[derive(Clone, Copy, Debug)]
struct Window {
    c: f64,
    lo: f64,
    hi: f64,
    kernel: Kernel,
}

fn window(axis: Axis, i: u32, rules: &FilterRules) -> Window {
    let (n, m) = (f64::from(axis.n), f64::from(axis.m));
    let num = 2 * i128::from(i) * i128::from(axis.n) + i128::from(axis.n) - i128::from(axis.m);
    let (nn, dd) = (num as f64, 2.0 * m);
    let c = nn / dd;
    let (kernel, radius) = if axis.m == axis.n && !rules.unit_axis {
        (Kernel::Identity, 0.0)
    } else if axis.m >= axis.n {
        (Kernel::Mitchell { f: 1.0 }, 2.0)
    } else {
        let s = m / n;
        let f = 1.0 / s;
        if rules.step_downscale {
            (Kernel::Step { f }, f)
        } else {
            (Kernel::Mitchell { f }, 2.0 * f)
        }
    };
    Window {
        c,
        lo: ((nn - radius * dd) / dd).ceil(),
        hi: ((nn + radius * dd) / dd).floor(),
        kernel,
    }
}

impl Window {
    /// Число номеров окна (верхняя граница памяти весов).
    fn count(&self) -> u64 {
        if let Kernel::Identity = self.kernel {
            return 1;
        }
        let count = self.hi - self.lo + 1.0;
        if count.is_finite() && count > 0.0 {
            count.min(u64::MAX as f64) as u64
        } else {
            0
        }
    }
}

/// Integer weights of the outputs of one axis (items 3–4): each output has pairs (sample number
/// after edge repetition, weight in 1/4096), in ascending number.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Taps {
    first: u32,
    starts: Vec<usize>,
    taps: Vec<(u32, i32)>,
}

impl Taps {
    /// The weights of axis `axis` with multiplier `r` (item 4) for outputs `outputs`. The weight
    /// memory (estimated by windows, before allocation) is no more than `memory`.
    pub fn new(
        axis: Axis,
        r: f64,
        outputs: Range<u32>,
        rules: &FilterRules,
        memory: u64,
    ) -> Result<Taps, Error> {
        let outputs = outputs.start.min(axis.m)..outputs.end.min(axis.m);
        if axis.n == 0 || outputs.is_empty() {
            return Ok(Taps::default());
        }
        let mut total = 0u64;
        let mut widest = 0u64;
        for i in outputs.clone() {
            let count = window(axis, i, rules).count();
            total = total.saturating_add(count);
            widest = widest.max(count);
        }
        let entry = std::mem::size_of::<(u32, i32)>() as u64;
        let need = total
            .saturating_mul(entry)
            .saturating_add(widest.saturating_mul(8))
            .saturating_add((u64::from(outputs.len() as u32) + 1).saturating_mul(8));
        check("memory", need, memory)?;
        let mut taps = Taps {
            first: outputs.start,
            starts: Vec::new(),
            taps: Vec::new(),
        };
        reserve(&mut taps.starts, outputs.len() + 1)?;
        reserve(&mut taps.taps, total as usize)?;
        let mut raw: Vec<f64> = Vec::new();
        reserve(&mut raw, widest as usize)?;
        let last = i64::from(axis.n) - 1;
        for i in outputs {
            taps.starts.push(taps.taps.len());
            let w = window(axis, i, rules);
            if let Kernel::Identity = w.kernel {
                taps.taps.push((i, (4096.0 * r + 0.5).floor() as i32));
                continue;
            }
            raw.clear();
            let lo = w.lo as i64;
            let count = w.count() as i64;
            for k in 0..count {
                let t = w.c - (lo + k) as f64;
                raw.push(match w.kernel {
                    Kernel::Mitchell { f: 1.0 } => mitchell(t, rules.fma),
                    Kernel::Mitchell { f } => mitchell(t / f, rules.fma) / f,
                    Kernel::Step { f } => step(t / f) / f,
                    Kernel::Identity => 0.0,
                });
            }
            let sum: f64 = raw.iter().sum();
            let mut e = 0.0f64;
            for (k, &value) in raw.iter().enumerate() {
                let weight = if sum != 0.0 { value / sum } else { 0.0 };
                let q = if rules.error_carry {
                    e += weight * r * 4096.0;
                    let q = (e + 0.5).trunc();
                    e -= q;
                    q
                } else {
                    (weight * r * 4096.0 + 0.5).floor()
                } as i32;
                let j = (lo + k as i64).clamp(0, last) as u32;
                let own = taps.starts.last().is_some_and(|&s| s < taps.taps.len());
                match taps.taps.last_mut() {
                    Some(tap) if own && tap.0 == j => tap.1 += q,
                    _ => taps.taps.push((j, q)),
                }
            }
        }
        taps.starts.push(taps.taps.len());
        Ok(taps)
    }

    /// The weights of output `out`.
    pub fn of(&self, out: u32) -> &[(u32, i32)] {
        let k = out.wrapping_sub(self.first) as usize;
        match (self.starts.get(k), self.starts.get(k + 1)) {
            (Some(&a), Some(&b)) => self.taps.get(a..b).unwrap_or_default(),
            _ => &[],
        }
    }

    /// The smallest and largest sample number of output `out`.
    pub fn span(&self, out: u32) -> Option<(u32, u32)> {
        let taps = self.of(out);
        Some((taps.first()?.0, taps.last()?.0))
    }

    /// Bytes of weights.
    pub fn memory(&self) -> u64 {
        (self.taps.capacity() * std::mem::size_of::<(u32, i32)>()
            + self.starts.capacity() * std::mem::size_of::<usize>()) as u64
    }

    fn len(&self) -> usize {
        self.taps.len()
    }
}

/// An image for the filter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterSpec {
    /// Axis x is along the image row (n = `/Width`, m = Wout), axis y is by rows (n = `/Height`, m
    /// = Hout).
    pub x: Axis,
    pub y: Axis,
    /// Components per pixel of input and output.
    pub components: usize,
    pub depth: Depth,
    pub target: Target,
    /// The row is flipped before the filter (§4.4 item 1).
    pub reverse_row: bool,
}

/// A filter of the visible part of the output: input rows are fed in stream order
/// ([`Filter::push`]), ready output rows are handed out in ascending number.
#[derive(Debug)]
pub struct Filter {
    spec: FilterSpec,
    cols: Range<u32>,
    rows: Range<u32>,
    x: Taps,
    y: Taps,
    /// Input rows needed by the visible output rows.
    needs: Range<u32>,
    /// Input row samples (numbers in the stream) that the weights of the visible columns touch.
    columns: Range<u32>,
    /// Rows in the ring: the largest window of axis y.
    cap: usize,
    ring: Vec<u8>,
    wide: Vec<i32>,
    next: u32,
    out: Vec<u16>,
    rules: FilterRules,
    work: u64,
    limit_work: u64,
    memory: u64,
}

impl Filter {
    /// A filter of output columns `cols` and rows `rows` (numbers of axes x and y). The memory of
    /// the weights, of the row ring and of the output row — before allocation, no more than
    /// `limits.memory`; the work (weight multiplications) no more than `limits.work`.
    pub fn new(
        spec: &FilterSpec,
        cols: Range<u32>,
        rows: Range<u32>,
        rules: &FilterRules,
        limits: &Limits,
    ) -> Result<Filter, Error> {
        let cols = cols.start.min(spec.x.m)..cols.end.min(spec.x.m);
        let rows = rows.start.min(spec.y.m)..rows.end.min(spec.y.m);
        let rx = match spec.depth {
            Depth::Byte => 1.0,
            Depth::Frac => 255.0 / f64::from(FRAC_ONE),
        };
        let ry = match spec.target {
            Target::Image => f64::from(FRAC_ONE) / 255.0,
            Target::Mask => 1.0,
        };
        let mut filter = Filter {
            spec: *spec,
            cols: cols.clone(),
            rows: rows.clone(),
            x: Taps::default(),
            y: Taps::default(),
            needs: 0..0,
            columns: 0..0,
            cap: 0,
            ring: Vec::new(),
            wide: Vec::new(),
            next: rows.end,
            out: Vec::new(),
            rules: *rules,
            work: 0,
            limit_work: limits.work,
            memory: 0,
        };
        if cols.is_empty() || rows.is_empty() || spec.x.n == 0 || spec.y.n == 0 {
            return Ok(filter);
        }
        filter.x = Taps::new(spec.x, rx, cols.clone(), rules, limits.memory)?;
        let (mut a, mut b) = (u32::MAX, 0u32);
        for col in cols.clone() {
            if let Some((lo, hi)) = filter.x.span(col) {
                a = a.min(lo);
                b = b.max(hi);
            }
        }
        if a <= b {
            // Номер веса — после переворота строки (п. 1): в потоке — n − 1 − k.
            let n = spec.x.n;
            filter.columns = if spec.reverse_row {
                n - 1 - b..n - a
            } else {
                a..b + 1
            };
        }
        let left = limits.memory.saturating_sub(filter.x.memory());
        filter.y = Taps::new(spec.y, ry, rows.clone(), rules, left)?;
        let left = left.saturating_sub(filter.y.memory());
        let (mut lo, mut hi, mut cap) = (u32::MAX, 0u32, 0usize);
        for i in rows.clone() {
            if let Some((a, b)) = filter.y.span(i) {
                lo = lo.min(a);
                hi = hi.max(b);
                cap = cap.max((b - a) as usize + 1);
            }
        }
        if lo > hi {
            return Ok(filter);
        }
        let stride = cols.len() as u64 * spec.components as u64;
        let cell = if rules.byte_between { 1 } else { 4 };
        let need = (cap as u64)
            .saturating_mul(stride)
            .saturating_mul(cell)
            .saturating_add(stride.saturating_mul(2));
        check("memory", need, left)?;
        let slots = cap * stride as usize;
        if rules.byte_between {
            reserve(&mut filter.ring, slots)?;
            filter.ring.resize(slots, 0);
        } else {
            reserve(&mut filter.wide, slots)?;
            filter.wide.resize(slots, 0);
        }
        reserve(&mut filter.out, stride as usize)?;
        filter.out.resize(stride as usize, 0);
        filter.needs = lo..hi + 1;
        filter.cap = cap;
        filter.next = rows.start;
        filter.memory = filter.x.memory() + filter.y.memory() + need;
        Ok(filter)
    }

    /// Bytes of filter memory.
    pub fn memory(&self) -> u64 {
        self.memory
    }

    /// Work: multiplications of weights by samples.
    pub fn work(&self) -> u64 {
        self.work
    }

    /// Input rows that affect the visible output rows; [`Filter::push`] skips the others.
    pub fn needs(&self) -> Range<u32> {
        self.needs.clone()
    }

    /// Samples of an input row (numbers in the stream) that the weights of the visible output
    /// columns touch: [`Filter::push_window`] takes only them (diff review S1-17 part 3, item 1).
    pub fn columns(&self) -> Range<u32> {
        self.columns.clone()
    }

    /// All visible output rows have been handed out.
    pub fn done(&self) -> bool {
        self.next >= self.rows.end
    }

    fn charge(&mut self, n: u64) -> Result<(), Error> {
        let need = self.work.saturating_add(n);
        check("work", need, self.limit_work)?;
        self.work = need;
        Ok(())
    }

    /// Input row `j` (rows in stream order): by components, n·components numbers (item 1). Ready
    /// output rows go to `emit(row number, columns × components of numbers)`.
    pub fn push(
        &mut self,
        j: u32,
        row: &[u16],
        emit: impl FnMut(u32, &[u16]),
    ) -> Result<(), Error> {
        self.push_window(j, 0, row, emit)
    }

    /// As [`Filter::push`], but `row` holds the samples from number `start` of the row (by
    /// components); samples outside `row` are 0.
    pub fn push_window(
        &mut self,
        j: u32,
        start: u32,
        row: &[u16],
        mut emit: impl FnMut(u32, &[u16]),
    ) -> Result<(), Error> {
        if !self.needs.contains(&j) {
            return Ok(());
        }
        let comps = self.spec.components;
        let stride = self.cols.len() * comps;
        self.charge((self.x.len() * comps) as u64)?;
        let slot = (j - self.needs.start) as usize % self.cap * stride;
        let n = self.spec.x.n as usize;
        for (ci, col) in self.cols.clone().enumerate() {
            let taps = self.x.of(col);
            for comp in 0..comps {
                let mut a = 0i64;
                for &(k, q) in taps {
                    let k = if self.spec.reverse_row {
                        n - 1 - k as usize
                    } else {
                        k as usize
                    };
                    let b = k
                        .checked_sub(start as usize)
                        .and_then(|k| row.get(k * comps + comp))
                        .copied()
                        .unwrap_or(0);
                    a += i64::from(b) * i64::from(q);
                }
                let at = slot + ci * comps + comp;
                if self.rules.byte_between {
                    if let Some(cell) = self.ring.get_mut(at) {
                        *cell = ((a + 2048) >> 12).clamp(0, 255) as u8;
                    }
                } else if let Some(cell) = self.wide.get_mut(at) {
                    *cell = a.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                }
            }
        }
        let max = match self.spec.target {
            Target::Image => i64::from(FRAC_ONE),
            Target::Mask => 255,
        };
        while self.next < self.rows.end {
            let i = self.next;
            match self.y.span(i) {
                Some((_, hi)) if hi > j => break,
                _ => {}
            }
            let count = self.y.of(i).len();
            self.charge((count * stride) as u64)?;
            let taps = self.y.of(i);
            for (at, cell) in self.out.iter_mut().enumerate() {
                let mut a = 0i64;
                for &(jj, q) in taps {
                    let src = (jj - self.needs.start) as usize % self.cap * stride + at;
                    let u = if self.rules.byte_between {
                        i64::from(self.ring.get(src).copied().unwrap_or(0))
                    } else {
                        i64::from(self.wide.get(src).copied().unwrap_or(0))
                    };
                    a += u * i64::from(q);
                }
                let v = if self.rules.byte_between {
                    (a + 2048) >> 12
                } else {
                    (a + (1 << 23)) >> 24
                };
                *cell = v.clamp(0, max) as u16;
            }
            emit(i, &self.out);
            self.next += 1;
        }
        Ok(())
    }
}

/// Blending of `ImageMask` coverage (item 7): a = 0 — the pixel is not touched, a = 255 — the fill
/// value `color`; otherwise a′ = a + ⌊a/128⌋, new = ⌊(old·256 + (C − old)·a′) / 256⌋ — in 16-bit
/// plate values.
pub fn blend(old: u16, color: u16, a: u8) -> u16 {
    match a {
        0 => old,
        255 => color,
        _ => {
            let a = i64::from(a) + i64::from(a >> 7);
            let (old, color) = (i64::from(old), i64::from(color));
            ((old * 256 + (color - old) * a) >> 8).clamp(0, 65535) as u16
        }
    }
}
