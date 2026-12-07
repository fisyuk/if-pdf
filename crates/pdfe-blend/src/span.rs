//! Быстрый путь нанесения (В5 ревью диффа шага 4): невыбивающий буфер без оверпринта.
//! Альфа источника на отрезке одна, поэтому доли §4 считаются один раз на пиксель, а
//! цвет — циклом по плоскости, с режимом, выбранным до цикла; значение неразделимого
//! режима (§5.3) — заранее по пикселю, из всех каналов. Побайтно
//! равен пиксельному пути (`Ctx::mark` → `Ctx::composite`): тест `span_equals_pixel` и
//! хеши A3.

use std::cell::Cell;

use crate::depth::{Depth, Sample};
use crate::mode::{Mode, blend_with, nonsep_differs};
use crate::pixel::Set;
use crate::rules::Rules;
use crate::stack::Ink;

/// Правила с округлением §3.1 — постоянная: разделимые режимы и формулы отрезка читают
/// из правил только его и правило SoftLight 16 бит (О13): при нём — эта постоянная, без
/// него SoftLight 16 бит идёт [`softlight13`].
const ROUNDED: Rules = Rules::GS;

/// Черновые векторы отрезка: живут в `Stack`, растут до самого длинного отрезка.
/// Пиксель — одна формула без ветвлений: «копия источника» — `a_b = 0`, `r = 65536`;
/// «цвет не меняется» — `a_b = 0`, `r = 0` (`L(b, m, 0) = b`); иначе `a_b` фона и доля
/// `R(aₛ, aᵣ)`. Так же считает и `Ctx::composite`, поэтому результат побайтно тот же.
#[derive(Debug, Default)]
pub(crate) struct Scratch<S> {
    ab: Vec<S>,
    r: Vec<i32>,
    /// Значения неразделимого режима: по `n` на пиксель.
    beta: Vec<S>,
    bh: Vec<S>,
    sh: Vec<S>,
    /// Пиксели отрезка, где β SoftLight по стандарту и по правилу gs §16.4 различаются (О13).
    diff: Vec<Cell<bool>>,
}

/// Подходит ли объект быстрому пути.
pub(crate) fn fits(knockout: bool, overprint: bool) -> bool {
    !knockout && !overprint
}

/// Маска дополнения канала `p` (§2.1): `MAX` у вычитательных, 0 у аддитивных.
pub(crate) fn complement<S: Sample>(process: u8, p: usize, rules: &Rules) -> S {
    let subtractive = process == 4 || p >= usize::from(process);
    if subtractive && rules.complement {
        S::MAX
    } else {
        S::default()
    }
}

/// Объект на отрезке строки.
pub(crate) struct Span<'a, D: Depth> {
    /// Цветовых каналов.
    pub n: usize,
    /// Процессных каналов.
    pub process: u8,
    /// Начало отрезка в строке буфера.
    pub fx: usize,
    /// Длина отрезка.
    pub len: usize,
    /// Начало отрезка в `Ink::Row`.
    pub lo: usize,
    pub ink: Ink<'a, D>,
    pub alpha: D::S,
    pub shape: D::S,
    pub mode: Mode,
    pub set: Set,
    /// Плоскость формы и альфы группы, если они есть.
    pub shape_plane: Option<usize>,
    pub ag_plane: Option<usize>,
}

/// Нанести `span` на плоскости строки `planes` (цвет, альфа, форма, альфа группы).
/// Возвращает число точек ошибки gs О13 (SoftLight 16 бит в работе, [`softlight13`]) и
/// число точек Ц8 (неразделимые режимы по ISO, [`joint_beta`]).
pub(crate) fn mark<D: Depth>(
    planes: &mut [&mut [D::S]],
    span: &Span<'_, D>,
    rules: &Rules,
    scratch: &mut Scratch<D::S>,
) -> (u64, u64) {
    let Span { n, fx, len, .. } = *span;
    let a_s = span.alpha;
    let range = fx..fx + len;
    let count13 = D::SIXTEEN
        && span.mode == Mode::SoftLight
        && span.set != Set::None
        && !rules.gs_softlight16;
    let mut differs13 = 0;
    let mut lum_differs = 0;
    if count13 {
        scratch.diff.clear();
        scratch.diff.resize(len, Cell::new(false));
    }
    if a_s.get() != 0 {
        scratch.ab.clear();
        scratch.ab.resize(len, D::S::default());
        scratch.r.clear();
        scratch.r.resize(len, 0);
        if let Some(alpha) = planes.get_mut(n).and_then(|p| p.get_mut(range.clone())) {
            let copy_all = span.mode == Mode::Normal && a_s == D::S::MAX;
            for ((a, ab), r) in alpha
                .iter_mut()
                .zip(scratch.ab.iter_mut())
                .zip(scratch.r.iter_mut())
            {
                let a_b = *a;
                if copy_all || a_b.get() == 0 {
                    *r = D::WHOLE;
                    *a = a_s;
                    continue;
                }
                let a_r = D::union(a_b.get(), a_s.get(), rules);
                if a_r == 0 {
                    *a = D::S::default();
                    continue;
                }
                *ab = a_b;
                *r = D::ratio(a_s.get(), a_r);
                *a = D::S::of(a_r);
            }
        }
        let joint = span.mode.non_separable() && span.set != Set::None;
        if joint {
            lum_differs = joint_beta(planes, span, rules, scratch);
        }
        for p in 0..n {
            let k = complement::<D::S>(span.process, p, rules);
            let beta = match span.set {
                Set::None => false,
                Set::First(m) => p < m,
                Set::All => true,
            };
            let Some(plane) = planes.get_mut(p).and_then(|pl| pl.get_mut(range.clone())) else {
                continue;
            };
            let s = Source {
                ink: span.ink,
                n,
                lo: span.lo,
                p,
            };
            // С правилом округления §3.1 (всегда, кроме откатов) — целые формулы без
            // ветвлений: режим и округление известны до цикла, цикл векторизуется.
            // Разделимые режимы читают из правил округление, а SoftLight 16 бит — ещё и
            // правило §16.4 (`gs_softlight16`): у `ROUNDED` оно включено, поэтому SoftLight
            // 16 бит по стандарту (`count13`) обязан уйти в `softlight13` раньше ветви с
            // `ROUNDED` — порядок ветвей держит работу по ISO.
            // Откат `mstep_stretch` (16 бит) — тоже формулами с правилами.
            if count13 && beta {
                if rules.rounding && rules.mstep_stretch {
                    softlight13::<D, true>(plane, &s, k, scratch, rules);
                } else {
                    softlight13::<D, false>(plane, &s, k, scratch, rules);
                }
            } else if rules.rounding && rules.mstep_stretch {
                debug_assert!(
                    !(D::SIXTEEN && span.mode == Mode::SoftLight && beta && !rules.gs_softlight16),
                    "by the standard, SoftLight at 16 bits must not go with ROUNDED (rule §16.4)"
                );
                by_plane::<D, true>(plane, &s, k, scratch, &ROUNDED, span.mode, beta, joint);
            } else {
                by_plane::<D, false>(plane, &s, k, scratch, rules, span.mode, beta, joint);
            }
        }
        if count13 {
            differs13 = scratch.diff.iter().filter(|d| d.get()).count() as u64;
        }
    }
    if let Some(plane) = span
        .shape_plane
        .and_then(|p| planes.get_mut(p))
        .and_then(|pl| pl.get_mut(range.clone()))
    {
        for px in plane {
            *px = D::S::of(D::union_plane(px.get(), span.shape.get(), rules));
        }
    }
    if let Some(plane) = span
        .ag_plane
        .and_then(|p| planes.get_mut(p))
        .and_then(|pl| pl.get_mut(range))
    {
        for px in plane {
            *px = D::S::of(D::union_plane(px.get(), a_s.get(), rules));
        }
    }
    (differs13, lum_differs)
}

/// SoftLight 16 бит в работе (О13): канал `src.p` отрезка — β по стандарту; пиксель с альфой
/// фона > 0, где β по правилу gs §16.4 другая, отмечается в `scratch.diff` (его обнуляет
/// [`mark`]) — как `pixel::differs13` пиксельного пути.
fn softlight13<D: Depth, const ROUND: bool>(
    plane: &mut [D::S],
    src: &Source<'_, D>,
    k: D::S,
    scratch: &Scratch<D::S>,
    rules: &Rules,
) {
    let gs = Rules {
        gs_softlight16: true,
        ..*rules
    };
    let (ab, diff) = (&scratch.ab, &scratch.diff);
    channel::<D, ROUND>(plane, src, k, scratch, rules, |i, b, s| {
        let beta = D::separable(Mode::SoftLight, b.get(), s.get(), rules);
        if ab.get(i).is_some_and(|a| a.get() != 0)
            && beta != D::separable(Mode::SoftLight, b.get(), s.get(), &gs)
            && let Some(d) = diff.get(i)
        {
            d.set(true);
        }
        beta
    });
}

/// Значения неразделимого режима у смешиваемых пикселей (`a_b > 0`, §5.3): по `n` на пиксель, на
/// дополненных значениях фона и источника — как `Ctx::composite`. Возвращает счёт Ц8 —
/// пиксели, где β по ISO и по правилу gs различаются ([`nonsep_differs`]), как у пиксельного
/// пути.
fn joint_beta<D: Depth>(
    planes: &[&mut [D::S]],
    span: &Span<'_, D>,
    rules: &Rules,
    scratch: &mut Scratch<D::S>,
) -> u64 {
    let mut differs = 0;
    let n = span.n;
    scratch.beta.clear();
    scratch.beta.resize(span.len * n, D::S::default());
    scratch.bh.clear();
    scratch.bh.resize(n, D::S::default());
    scratch.sh.clear();
    scratch.sh.resize(n, D::S::default());
    for (i, (&a_b, out)) in scratch
        .ab
        .iter()
        .zip(scratch.beta.chunks_exact_mut(n.max(1)))
        .enumerate()
    {
        if a_b.get() == 0 {
            continue;
        }
        for (p, (bh, sh)) in scratch.bh.iter_mut().zip(scratch.sh.iter_mut()).enumerate() {
            let k = complement::<D::S>(span.process, p, rules);
            let b = planes
                .get(p)
                .and_then(|pl| pl.get(span.fx + i))
                .copied()
                .unwrap_or_default();
            let s = match span.ink {
                Ink::Const(v) => v.get(p),
                Ink::Row(v) => v.get((span.lo + i) * n + p),
            }
            .copied()
            .unwrap_or_default();
            *bh = b ^ k;
            *sh = s ^ k;
        }
        blend_with::<D>(
            span.mode,
            &scratch.bh,
            &scratch.sh,
            out,
            span.process,
            rules,
        );
        if nonsep_differs::<D>(
            span.mode,
            [&scratch.bh, &scratch.sh, out],
            span.process,
            rules,
        ) {
            differs += 1;
        }
    }
    differs
}

/// Канал `src.p` отрезка: режим выбирается до цикла.
#[allow(clippy::too_many_arguments)]
fn by_plane<D: Depth, const ROUND: bool>(
    plane: &mut [D::S],
    src: &Source<'_, D>,
    k: D::S,
    scratch: &Scratch<D::S>,
    rules: &Rules,
    mode: Mode,
    beta: bool,
    joint: bool,
) {
    if !beta {
        return channel::<D, ROUND>(plane, src, k, scratch, rules, |_, _, s| s.get());
    }
    if joint {
        let all = &scratch.beta;
        let (n, p) = (src.n, src.p);
        return channel::<D, ROUND>(plane, src, k, scratch, rules, |i, _, _| {
            all.get(i * n + p).copied().unwrap_or_default().get()
        });
    }
    macro_rules! by_mode {
        ($($m:ident),*) => {
            match mode {
                $(Mode::$m => channel::<D, ROUND>(plane, src, k, scratch, rules, |_, b, s| {
                    D::separable(Mode::$m, b.get(), s.get(), rules)
                }),)*
                _ => channel::<D, ROUND>(plane, src, k, scratch, rules, |_, b, s| {
                    D::separable(mode, b.get(), s.get(), rules)
                }),
            }
        };
    }
    by_mode!(
        Normal, Multiply, Screen, Overlay, HardLight, SoftLight, ColorDodge, ColorBurn, Darken,
        Lighten, Difference, Exclusion
    );
}

/// Значения источника канала `p`.
struct Source<'a, D: Depth> {
    ink: Ink<'a, D>,
    n: usize,
    lo: usize,
    p: usize,
}

/// Один канал отрезка: `blend(i, b, s)` — значение режима пикселя `i` на дополненных
/// значениях; для каналов вне набора смешения — `s` (тогда `m = s`, §4).
#[inline(always)]
fn channel<D: Depth, const ROUND: bool>(
    plane: &mut [D::S],
    src: &Source<'_, D>,
    k: D::S,
    scratch: &Scratch<D::S>,
    rules: &Rules,
    blend: impl Fn(usize, D::S, D::S) -> i32,
) {
    let one = |i: usize, c: &mut D::S, sv: D::S, a_b: D::S, r: i32| {
        let (bh, sh) = (*c ^ k, sv ^ k);
        let s = sh.get();
        let beta = blend(i, bh, sh);
        let b = bh.get();
        let v = if ROUND {
            D::mark_round(b, s, beta, a_b.get(), r)
        } else {
            D::lerp(b, D::mstep(s, beta, a_b.get(), rules), r, rules)
        };
        *c = D::S::of(v) ^ k;
    };
    let pixels = scratch.ab.iter().zip(&scratch.r);
    match src.ink {
        Ink::Const(v) => {
            let sv = v.get(src.p).copied().unwrap_or_default();
            for (i, (c, (&a_b, &r))) in plane.iter_mut().zip(pixels).enumerate() {
                one(i, c, sv, a_b, r);
            }
        }
        Ink::Row(v) => {
            for (i, (c, (&a_b, &r))) in plane.iter_mut().zip(pixels).enumerate() {
                let sv = v
                    .get((src.lo + i) * src.n + src.p)
                    .copied()
                    .unwrap_or_default();
                one(i, c, sv, a_b, r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{D8, D16, Depth, Sample};
    use crate::pixel::{Ctx, blended};

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }

        fn byte(&mut self) -> u8 {
            // Края чаще: 0 и 255 — особые случаи правила.
            match self.next() % 8 {
                0 => 0,
                1 => 255,
                _ => (self.next() % 256) as u8,
            }
        }
    }

    /// Два пути к одному ответу: быстрый путь отрезка и пиксельное правило `Ctx::mark`
    /// (с формой и альфой группы, как в `Stack::mark`) на случайных фонах, источниках,
    /// режимах, наборах смешения, раскладках и правилах — побайтно равны.
    #[test]
    fn span_equals_pixel() {
        span_vs_pixel::<D8>(0x5120_0b55, 4_000, |rng| rng.byte());
    }

    /// То же на 16 битах (бриф S1-30, Р2): `mark_round` отрезка задаёт округление жёстко,
    /// пиксельный путь — по правилам. Серый буфер без плашек, где возможна ветка О1
    /// (режим не Normal или плоскости), `Stack::mark` ведёт пиксельным путём — здесь
    /// такие случаи пропускаются.
    #[test]
    fn span_equals_pixel16() {
        span_vs_pixel::<D16>(0x5130_0b16, 4_000, |rng| match rng.next() % 8 {
            0 => 0,
            1 => 65535,
            2 => (rng.next() % 256) as u16 * 257,
            _ => (rng.next() % 65536) as u16,
        });
    }

    fn span_vs_pixel<D: Depth>(seed: u64, cases: usize, sample: fn(&mut Lcg) -> D::S) {
        let modes = [
            Mode::Normal,
            Mode::Multiply,
            Mode::Screen,
            Mode::Overlay,
            Mode::HardLight,
            Mode::SoftLight,
            Mode::ColorDodge,
            Mode::ColorBurn,
            Mode::Darken,
            Mode::Lighten,
            Mode::Difference,
            Mode::Exclusion,
            Mode::Hue,
            Mode::Saturation,
            Mode::Color,
            Mode::Luminosity,
            Mode::CompatibleOverprint,
        ];
        let mut rng = Lcg(seed);
        let mut checked = 0;
        let mut counted13 = 0;
        let mut counted_c8 = 0;
        for case in 0..cases {
            let mut rules = Rules::GS;
            if case % 5 == 1 {
                rules.rounding = false;
            }
            if case % 7 == 2 {
                rules.complement = false;
            }
            if case % 3 == 0 {
                rules.spot_normal = false;
            }
            if case % 11 == 3 {
                rules.k_rule = false;
            }
            if case % 13 == 4 {
                rules.luminosity_int = false;
            }
            if case % 17 == 5 {
                rules.mstep_stretch = false;
            }
            if case % 19 == 6 {
                rules = Rules::ENGINE;
            }
            // SoftLight 16 бит по стандарту — со счётом О13 на обоих путях.
            if case % 4 == 3 {
                rules.gs_softlight16 = false;
            }
            let process = [1u8, 3, 4][(rng.next() % 3) as usize];
            let spots = (rng.next() % 3) as usize;
            let n = usize::from(process) + spots;
            let mode = modes[(rng.next() % modes.len() as u64) as usize];
            let set = blended(mode, process, spots, false, &rules);
            let len = 1 + (rng.next() % 9) as usize;
            let fx = (rng.next() % 3) as usize;
            let width = fx + len + 2;
            let (shape_on, ag_on) = (rng.next().is_multiple_of(2), rng.next().is_multiple_of(2));
            let planes_n = n + 1 + usize::from(shape_on) + usize::from(ag_on);
            let start: Vec<Vec<D::S>> = (0..planes_n)
                .map(|_| (0..width).map(|_| sample(&mut rng)).collect())
                .collect();
            let row_ink = rng.next().is_multiple_of(2);
            let lo = (rng.next() % 2) as usize;
            let ink: Vec<D::S> = (0..(lo + len) * n).map(|_| sample(&mut rng)).collect();
            let alpha = sample(&mut rng);
            let shape = sample(&mut rng);
            if D::SIXTEEN
                && process == 1
                && spots == 0
                && (mode != Mode::Normal || shape_on || ag_on)
            {
                continue;
            }
            checked += 1;
            let ink_ref = if row_ink {
                Ink::Row(&ink)
            } else {
                Ink::Const(&ink[..n])
            };
            let shape_plane = shape_on.then_some(n + 1);
            let ag_plane = ag_on.then(|| n + 1 + usize::from(shape_on));

            let mut fast = start.clone();
            let (n13, nc8);
            {
                let mut refs: Vec<&mut [D::S]> =
                    fast.iter_mut().map(|p| p.as_mut_slice()).collect();
                let span = Span {
                    n,
                    process,
                    fx,
                    len,
                    lo,
                    ink: ink_ref,
                    alpha,
                    shape,
                    mode,
                    set,
                    shape_plane,
                    ag_plane,
                };
                (n13, nc8) = mark::<D>(&mut refs, &span, &rules, &mut Scratch::default());
            }

            let mut slow = start.clone();
            let mut ctx = Ctx::<D>::new(rules, process, spots);
            ctx.planes = shape_on || ag_on;
            for i in 0..len {
                let x = fx + i;
                let mut c: Vec<D::S> = (0..n).map(|p| slow[p][x]).collect();
                let s: Vec<D::S> = match ink_ref {
                    Ink::Const(v) => v.to_vec(),
                    Ink::Row(v) => v[(lo + i) * n..(lo + i + 1) * n].to_vec(),
                };
                let a = ctx.mark(&mut c, slow[n][x], &s, alpha, mode, set);
                for (p, v) in c.into_iter().enumerate() {
                    slow[p][x] = v;
                }
                slow[n][x] = a;
                if let Some(p) = shape_plane {
                    slow[p][x] = D::S::of(D::union_plane(slow[p][x].get(), shape.get(), &rules));
                }
                if let Some(p) = ag_plane {
                    slow[p][x] = D::S::of(D::union_plane(slow[p][x].get(), alpha.get(), &rules));
                }
            }
            assert_eq!(
                fast, slow,
                "случай {case}: {mode:?} {set:?} n {n} a {alpha:?}"
            );
            assert_eq!(n13, ctx.differs[12], "случай {case}: счёт О13");
            counted13 += n13;
            // Ц8 (S1-50): неразделимые режимы по ISO — отбор по итоговым правилам (случай
            // `case % 19 == 6` возвращает `ENGINE` с правилом gs).
            if !rules.luminosity_int {
                assert_eq!(nc8, ctx.lum_differs, "случай {case}: счёт Ц8");
                counted_c8 += nc8;
            }
        }
        assert!(checked > cases / 2, "проверено {checked}");
        // На 16 битах SoftLight по стандарту встречается и где-то расходится с gs.
        assert_eq!(counted13 > 0, D::SIXTEEN, "точек О13 {counted13}");
        // Неразделимые режимы по ISO встречаются и где-то расходятся с правилом gs.
        assert!(counted_c8 > 0, "точек Ц8 {counted_c8}");
    }
}
