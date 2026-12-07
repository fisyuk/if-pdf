//! Правила одного пикселя: нанесение (§4), оверпринт (§9.2), выбивание (§6.5).
//!
//! Значения каналов — как хранит буфер: краска у вычитательных (CMYK, плашки),
//! значение как есть у аддитивных процессных (RGB, Gray). Дополненное значение —
//! `v ^ inv` по каналу: `inv` = `MAX` у вычитательных, 0 у аддитивных.

use std::marker::PhantomData;

use crate::depth::{Depth, Sample};
use crate::mode::{Mode, blend_with, nonsep_differs};
use crate::rules::Rules;
use crate::work::GS_ERRORS;

/// Какие каналы смешиваются режимом (§4); прочие — как Normal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Set {
    /// Ни один (Normal, `CompatibleOverprint` у группы).
    None,
    /// Первые `n` (процессные).
    First(usize),
    /// Все.
    All,
}

/// Набор смешиваемых каналов (§4, §5.4, §6.5).
pub(crate) fn blended(mode: Mode, process: u8, spots: usize, knockout: bool, rules: &Rules) -> Set {
    if matches!(mode, Mode::Normal | Mode::CompatibleOverprint) {
        return Set::None;
    }
    if knockout && rules.knockout_spots {
        return Set::All;
    }
    if spots == 0 {
        return Set::All;
    }
    if mode.spot_as_normal() && rules.spot_normal {
        return Set::First(usize::from(process));
    }
    Set::All
}

/// Ошибка gs О13 (бриф S1-49, посадка 1): SoftLight на 16 битах при альфе фона `a_b` > 0 и
/// выключенном правиле gs §16.4 ([`Rules::gs_softlight16`]) — точка, если у смешиваемого
/// канала (первые `first`) β по стандарту (`beta`) и по §16.4 различаются. Оценка сверху
/// пикселей, где различается итог (при малой альфе разница β может не дойти до пластин); так
/// же считает быстрый путь отрезка (`span::softlight13`).
fn differs13<D: Depth>(
    [bh, sh, beta]: [&[D::S]; 3],
    mode: Mode,
    a_b: i32,
    first: usize,
    rules: &Rules,
) -> bool {
    if !(D::SIXTEEN && mode == Mode::SoftLight && a_b != 0 && !rules.gs_softlight16) {
        return false;
    }
    let gs = Rules {
        gs_softlight16: true,
        ..*rules
    };
    bh.iter()
        .zip(sh)
        .zip(beta)
        .take(first)
        .any(|((b, s), beta)| {
            D::S::of(D::separable(Mode::SoftLight, b.get(), s.get(), &gs)) != *beta
        })
}

/// Окружение правила: правила, число процессных каналов, маска дополнения.
pub(crate) struct Ctx<D: Depth> {
    pub rules: Rules,
    pub process: u8,
    pub inv: Vec<D::S>,
    /// Буфер — серый без плашек (один процессный канал): ошибка gs О1 (§19.5).
    pub gray: bool,
    /// У буфера есть плоскость альфы группы или формы (О1 при Normal).
    pub planes: bool,
    /// Счёт точек, где ошибка gs дала бы другое значение (О1–О13).
    pub differs: [u64; GS_ERRORS],
    /// Счёт Ц8 (S1-50): точки, где β неразделимого режима по ISO и по правилу gs
    /// различаются ([`nonsep_differs`]; в `Work` — `luminosity_differs`).
    pub lum_differs: u64,
    /// Выбивание общим правилом (16 бит после маски на уровне, `Level::after_mask`).
    pub general_knockout: bool,
    /// Оверпринт без шага 4 §9.2 (вложенная группа глифа Type 3, ошибка gs О9).
    pub no_scale: bool,
    bh: Vec<D::S>,
    sh: Vec<D::S>,
    beta: Vec<D::S>,
    _d: PhantomData<D>,
}

impl<D: Depth> Ctx<D> {
    pub fn new(rules: Rules, process: u8, spots: usize) -> Ctx<D> {
        let n = usize::from(process) + spots;
        let inv = (0..n)
            .map(|i| {
                let subtractive = process == 4 || i >= usize::from(process);
                if subtractive && rules.complement {
                    D::S::MAX
                } else {
                    D::S::default()
                }
            })
            .collect();
        Ctx {
            rules,
            process,
            inv,
            gray: D::SIXTEEN && process == 1 && spots == 0,
            planes: false,
            differs: [0; GS_ERRORS],
            lum_differs: 0,
            general_knockout: false,
            no_scale: false,
            bh: vec![D::S::default(); n],
            sh: vec![D::S::default(); n],
            beta: vec![D::S::default(); n],
            _d: PhantomData,
        }
    }

    /// Шаги 1–3 правила §4 без шага замены: `c` (фон, альфа `a_b`) ← источник `s`
    /// с альфой `a_s`, режим `mode`, смешиваемые каналы `set`. `ink` — смешение в
    /// краске (быстрый путь §6.3). Возвращает итоговую альфу; при `a_r = 0` пиксель
    /// не меняется.
    #[allow(clippy::too_many_arguments)]
    pub fn composite(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        ink: bool,
    ) -> D::S {
        self.composite_with(c, a_b, s, a_s, mode, set, ink, false)
    }

    /// [`Ctx::composite`]; `prime` — объединение альф `U′` (быстрый путь под маской
    /// §19.7; у 8 бит то же, что `U`). SoftLight 16 бит в работе — со счётом О13
    /// ([`differs13`]), неразделимые режимы по ISO — со счётом Ц8 ([`nonsep_differs`]).
    #[allow(clippy::too_many_arguments)]
    pub fn composite_with(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        ink: bool,
        prime: bool,
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        let rules = self.rules;
        let a_r = if prime && rules.union_prime {
            D::union_prime(a_b.get(), a_s.get(), &rules)
        } else {
            D::union(a_b.get(), a_s.get(), &rules)
        };
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let zero: [D::S; 0] = [];
        let inv: &[D::S] = if ink { &zero } else { &self.inv };
        for (i, ((bh, sh), (&cv, &sv))) in self
            .bh
            .iter_mut()
            .zip(self.sh.iter_mut())
            .zip(c.iter().zip(s))
            .enumerate()
        {
            let k = inv.get(i).copied().unwrap_or_default();
            *bh = cv ^ k;
            *sh = sv ^ k;
        }
        if set != Set::None {
            blend_with::<D>(
                mode,
                &self.bh,
                &self.sh,
                &mut self.beta,
                self.process,
                &rules,
            );
        }
        let first = match set {
            Set::None => 0,
            Set::First(n) => n,
            Set::All => usize::MAX,
        };
        let ab = a_b.get();
        if differs13::<D>([&self.bh, &self.sh, &self.beta], mode, ab, first, &rules) {
            self.differs[12] += 1;
        }
        if set != Set::None
            && ab != 0
            && nonsep_differs::<D>(mode, [&self.bh, &self.sh, &self.beta], self.process, &rules)
        {
            self.lum_differs += 1;
        }
        for (i, (out, ((&bh, &sh), &beta))) in c
            .iter_mut()
            .zip(self.bh.iter().zip(&self.sh).zip(&self.beta))
            .enumerate()
        {
            let (b, s) = (bh.get(), sh.get());
            let m = if i < first {
                D::mstep(s, beta.get(), ab, &rules)
            } else {
                s
            };
            let k = inv.get(i).copied().unwrap_or_default();
            *out = D::S::of(D::lerp(b, m, r, &rules)) ^ k;
        }
        D::S::of(a_r)
    }

    /// Нанесение объекта (§4) в невыбивающий буфер. Шаг 4 (a_g, форма) — у
    /// вызывающего. Возвращает новую альфу.
    pub fn mark(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        if (mode == Mode::Normal && a_s == D::S::MAX) || a_b.get() == 0 {
            c.copy_from_slice(s);
            return a_s;
        }
        // О1 (§19.5): серый буфер без плашек при альфе фона `MAX` — gs заменяет пиксель,
        // если режим не Normal или у буфера есть плоскость альфы группы или формы.
        if D::SIXTEEN && self.gray && a_b == D::S::MAX && (mode != Mode::Normal || self.planes) {
            if self.rules.gs_gray_buffer {
                c.copy_from_slice(s);
                return a_s;
            }
            let a = self.composite(c, a_b, s, a_s, mode, set, false);
            if a != a_s || c != s {
                self.differs[0] += 1;
            }
            return a;
        }
        self.composite(c, a_b, s, a_s, mode, set, false)
    }

    /// Нанесение с `CompatibleOverprint` (§9.2): `drawn` — рисуемые каналы, `opm1` —
    /// действует OPM 1 в группе CMYK (плашки тогда не рисуются).
    pub fn overprint(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        drawn: &[bool],
        opm1: bool,
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        if a_b.get() == 0 {
            c.copy_from_slice(s);
            return a_s;
        }
        let rules = self.rules;
        let (ab, a_r) = (a_b.get(), D::union(a_b.get(), a_s.get(), &rules));
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let process = usize::from(self.process);
        let scale = ab != a_r && rules.overprint_scale && !self.no_scale;
        let q = D::overprint_k(ab, a_r);
        let is_drawn = |i: usize| drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process);
        // О4 (§19.12): gs 16 бит масштабирует нерисуемые каналы только до последнего
        // рисуемого; по стандарту — все. Пустой набор рисуемых вызывающие не передают
        // (объект не рисуется); если всё же пуст — в режиме gs без масштаба.
        let last = (0..c.len()).rev().find(|&i| is_drawn(i));
        debug_assert!(last.is_some(), "overprint without drawn channels");
        let after_last = |i: usize| D::SIXTEEN && last.is_none_or(|l| i > l);
        let mut differs = false;
        for (i, (cv, &sv)) in c.iter_mut().zip(s).enumerate() {
            let k = self.inv.get(i).copied().unwrap_or_default();
            if is_drawn(i) {
                let (b, s) = ((*cv ^ k).get(), (sv ^ k).get());
                *cv = D::S::of(D::lerp(b, s, r, &rules)) ^ k;
            } else if scale {
                // В краске: «краска × альфа» сохраняется.
                let ink = (*cv ^ k ^ D::S::MAX).get();
                let v = D::S::of(D::overprint_scale(q, ink)) ^ k ^ D::S::MAX;
                if after_last(i) {
                    if rules.gs_overprint_last {
                        continue;
                    }
                    differs |= v != *cv;
                }
                *cv = v;
            }
        }
        if differs {
            self.differs[3] += 1;
        }
        D::S::of(a_r)
    }

    /// Составление группы `TK` в режиме `CompatibleOverprint` (ошибка gs О8, `research/27`
    /// §21.2, п. 4): при `a_b` = 0 — копия; иначе aᵣ = U(a_b, aₛ), r = R(aₛ, aᵣ), рисуемые
    /// каналы — L(ĉ, ŝ, r), нерисуемые не меняются (β = ĉ), без шага m и без шага 4 §9.2.
    pub fn overprint_co(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        (drawn, opm1): (&[bool], bool),
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        if a_b.get() == 0 {
            c.copy_from_slice(s);
            return a_s;
        }
        let rules = self.rules;
        let a_r = D::union(a_b.get(), a_s.get(), &rules);
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let process = usize::from(self.process);
        for (i, (cv, &sv)) in c.iter_mut().zip(s).enumerate() {
            if drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process) {
                let k = self.inv.get(i).copied().unwrap_or_default();
                let (b, s) = ((*cv ^ k).get(), (sv ^ k).get());
                *cv = D::S::of(D::lerp(b, s, r, &rules)) ^ k;
            }
        }
        D::S::of(a_r)
    }

    /// Составление вложенной группы глифа Type 3 (`CompatibleOverprint`) на выбивающего
    /// родителя (ошибка gs О9, `research/27` §21.2): `c` — начальный фон BD с альфой `a_b`;
    /// aᵣ = U(a_b, aₛ), β = ŝ у рисуемых каналов и b̂ у прочих, шаг m у всех каналов
    /// (⌊e(a_b)/2⌋), ĉ ← L(b̂, m, R(aₛ, aᵣ)).
    pub fn composite_drawn(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        (drawn, opm1): (&[bool], bool),
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        let rules = self.rules;
        let a_r = D::union(a_b.get(), a_s.get(), &rules);
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let process = usize::from(self.process);
        for (i, (cv, &sv)) in c.iter_mut().zip(s).enumerate() {
            let k = self.inv.get(i).copied().unwrap_or_default();
            let (b, s) = ((*cv ^ k).get(), (sv ^ k).get());
            let is_drawn = drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process);
            let beta = if is_drawn { s } else { b };
            let m = D::mstep(s, beta, a_b.get(), &rules);
            *cv = D::S::of(D::lerp(b, m, r, &rules)) ^ k;
        }
        D::S::of(a_r)
    }

    /// Нанесение в выбивающей группе (§6.5). `bd` — начальный фон (краска, альфа),
    /// `None` — изолированная группа без снимка. Возвращает `None`, если пиксель
    /// не меняется, иначе новую альфу (цвет — в `c`). `overprint` — рисуемые каналы, OPM 1
    /// и «заливка» ([`crate::Drawn::flat`]).
    #[allow(clippy::too_many_arguments)]
    pub fn knockout(
        &mut self,
        c: &mut [D::S],
        bd: Option<(&[D::S], D::S)>,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        overprint: Option<(&[bool], bool, bool)>,
    ) -> Option<D::S> {
        let Some((bdc, a_bd)) = bd else {
            if a_s.get() != 0 {
                c.copy_from_slice(s);
            }
            return Some(a_s);
        };
        let rules = self.rules;
        if let Some((drawn, opm1, flat)) = overprint {
            if D::SIXTEEN && rules.knockout_overprint16 && flat {
                let over = Some((drawn, opm1));
                return self.knockout16(c, (bdc, a_bd), s, a_s, Mode::Normal, Set::All, over);
            }
            c.copy_from_slice(bdc);
            return Some(self.overprint(c, a_bd, s, a_s, drawn, opm1));
        }
        if self.general_knockout {
            c.copy_from_slice(bdc);
            return Some(self.mark(c, a_bd, s, a_s, mode, set));
        }
        if mode == Mode::Normal {
            if a_s.get() == 0 {
                c.copy_from_slice(bdc);
                return Some(a_bd);
            }
            if a_s == D::S::MAX {
                c.copy_from_slice(s);
                return Some(D::S::MAX);
            }
            if !rules.knockout_normal {
                c.copy_from_slice(bdc);
                let a = self.composite(c, a_bd, s, a_s, mode, Set::None, false);
                return Some(a);
            }
            let (ab, as_) = (a_bd.get(), a_s.get());
            let a_r = D::knockout_alpha(ab, as_, &rules);
            if a_r == 0 {
                return None;
            }
            for (i, (cv, (&bv, &sv))) in c.iter_mut().zip(bdc.iter().zip(s)).enumerate() {
                let k = self.inv.get(i).copied().unwrap_or_default();
                let (b, s) = ((bv ^ k).get(), (sv ^ k).get());
                *cv = D::S::of(D::knockout_px(b, s, ab, as_, a_r)) ^ k;
            }
            return Some(D::S::of(a_r));
        }
        if D::SIXTEEN {
            return self.knockout16(c, (bdc, a_bd), s, a_s, mode, set, None);
        }
        let a_r = D::union(a_bd.get(), a_s.get(), &rules);
        if a_r == 0 {
            return None;
        }
        c.copy_from_slice(bdc);
        Some(self.composite(c, a_bd, s, a_s, mode, set, false))
    }

    /// Выбивание не Normal на 16 битах (§19.8, §16.5): объединение `U′`, шаг m по
    /// ⌊a_BD/2⌋ без растяжения со своим округлением, итог по модулю 65536. `overprint` —
    /// `CompatibleOverprint` (рисуемые каналы, OPM 1): β — ŝ у рисуемых, b̂ у прочих,
    /// шаг m — у всех каналов (`set` = `All`), без шага 4 §9.2
    /// ([`Rules::knockout_overprint16`]). SoftLight в работе (без `overprint`) — со
    /// счётом О13 ([`differs13`]), неразделимые режимы по ISO — со счётом Ц8
    /// ([`nonsep_differs`]).
    #[allow(clippy::too_many_arguments)]
    fn knockout16(
        &mut self,
        c: &mut [D::S],
        (bdc, a_bd): (&[D::S], D::S),
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        overprint: Option<(&[bool], bool)>,
    ) -> Option<D::S> {
        let rules = self.rules;
        if a_s.get() == 0 {
            if a_bd.get() == 0 {
                return None;
            }
            c.copy_from_slice(bdc);
            return Some(a_bd);
        }
        let a_r = if rules.union_prime {
            D::union_prime(a_bd.get(), a_s.get(), &rules)
        } else {
            D::union(a_bd.get(), a_s.get(), &rules)
        };
        if a_r == 0 {
            return None;
        }
        let r = i64::from(D::ratio(a_s.get(), a_r));
        for (i, ((bh, sh), (&bv, &sv))) in self
            .bh
            .iter_mut()
            .zip(self.sh.iter_mut())
            .zip(bdc.iter().zip(s))
            .enumerate()
        {
            let k = self.inv.get(i).copied().unwrap_or_default();
            *bh = bv ^ k;
            *sh = sv ^ k;
        }
        if let Some((drawn, opm1)) = overprint {
            let process = usize::from(self.process);
            for (i, (beta, (&bh, &sh))) in self
                .beta
                .iter_mut()
                .zip(self.bh.iter().zip(&self.sh))
                .enumerate()
            {
                let is_drawn = drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process);
                *beta = if is_drawn { sh } else { bh };
            }
        } else if set != Set::None {
            blend_with::<D>(
                mode,
                &self.bh,
                &self.sh,
                &mut self.beta,
                self.process,
                &rules,
            );
        }
        let first = match set {
            Set::None => 0,
            Set::First(n) => n,
            Set::All => usize::MAX,
        };
        if overprint.is_none() {
            let beta = [self.bh.as_slice(), self.sh.as_slice(), self.beta.as_slice()];
            if differs13::<D>(beta, mode, a_bd.get(), first, &rules) {
                self.differs[12] += 1;
            }
            if set != Set::None
                && a_bd.get() != 0
                && nonsep_differs::<D>(mode, beta, self.process, &rules)
            {
                self.lum_differs += 1;
            }
        }
        let (half, h15) = (
            i64::from(a_bd.get()) >> 1,
            if rules.rounding { 16384 } else { 0 },
        );
        for (i, (out, ((&bh, &sh), &beta))) in c
            .iter_mut()
            .zip(self.bh.iter().zip(&self.sh).zip(&self.beta))
            .enumerate()
        {
            let (b, s) = (i64::from(bh.get()), i64::from(sh.get()));
            let m = if i < first {
                let w = half * (i64::from(beta.get()) - s) + h15;
                s + ((w + (w >> 16)) >> 15)
            } else {
                s
            };
            let v = (b + ((r * (m - b) + h15) >> 15)) & 0xffff;
            let k = self.inv.get(i).copied().unwrap_or_default();
            *out = D::S::of(v as i32) ^ k;
        }
        Some(D::S::of(a_r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{D8, D16};

    /// The standard: work without the gs integer luminosity rule (C8, S1-50).
    const ISO: Rules = Rules {
        luminosity_int: false,
        ..Rules::ENGINE
    };

    /// β of `mode` on three RGB channels under `rules`.
    fn beta<D: Depth>(mode: Mode, b: &[D::S], s: &[D::S], rules: &Rules) -> Vec<D::S> {
        let mut out = vec![D::S::default(); 3];
        blend_with::<D>(mode, b, s, &mut out, 3, rules);
        out
    }

    /// C8 predicate on the 6⁶ grid of RGB pairs (step max / 5): `nonsep_differs` is true
    /// exactly where the ISO β and the gs β differ, and both answers occur. Returns the
    /// first differing pair.
    fn predicate_is_difference<D: Depth>(mode: Mode) -> ([D::S; 3], [D::S; 3]) {
        let gs = Rules {
            luminosity_int: true,
            ..ISO
        };
        let step = D::S::MAX.get() / 5;
        let (mut first, mut same) = (None, 0u32);
        for k in 0..6i32.pow(6) {
            let d = |i: u32| D::S::of(k / 6i32.pow(i) % 6 * step);
            let (b, s) = ([d(0), d(1), d(2)], [d(3), d(4), d(5)]);
            let iso = beta::<D>(mode, &b, &s, &ISO);
            let differs = iso != beta::<D>(mode, &b, &s, &gs);
            let counted = nonsep_differs::<D>(mode, [&b, &s, iso.as_slice()], 3, &ISO);
            assert_eq!(counted, differs, "{mode:?} {b:?} {s:?}");
            if differs {
                first.get_or_insert((b, s));
            } else {
                same += 1;
            }
        }
        assert!(same > 0, "{mode:?}: ISO and gs never agree");
        first.unwrap_or_else(|| panic!("{mode:?}: ISO and gs never differ"))
    }

    /// Pixel path: a pair whose β differs is counted over full backdrop alpha and not over
    /// zero backdrop alpha, where β does not reach the result (§11.3.6).
    fn counted_over_backdrop<D: Depth>() {
        let (b, s) = predicate_is_difference::<D>(Mode::Hue);
        let (max, zero) = (D::S::MAX, D::S::default());
        for (a_b, want) in [(max, 1), (zero, 0)] {
            let mut ctx = Ctx::<D>::new(ISO, 3, 0);
            let mut c = b;
            ctx.composite_with(&mut c, a_b, &s, max, Mode::Hue, Set::All, false, false);
            assert_eq!(ctx.lum_differs, want, "composite_with, a_b {a_b:?}");
            if D::SIXTEEN {
                let mut ctx = Ctx::<D>::new(ISO, 3, 0);
                let mut c = b;
                ctx.knockout16(&mut c, (&b, a_b), &s, max, Mode::Hue, Set::All, None);
                assert_eq!(ctx.lum_differs, want, "knockout16, a_b {a_b:?}");
            }
        }
    }

    /// C8 count (diff review 1): the predicate is exact on both sides, and backdrop alpha 0
    /// is not counted, at 8 and 16 bits.
    #[test]
    fn c8_count_exact() {
        for mode in [Mode::Hue, Mode::Saturation, Mode::Color, Mode::Luminosity] {
            predicate_is_difference::<D8>(mode);
            predicate_is_difference::<D16>(mode);
        }
        counted_over_backdrop::<D8>();
        counted_over_backdrop::<D16>();
    }

    /// О1 (бриф S1-30, Р4): серый буфер без плашек, альфа фона 1, Multiply. По стандарту
    /// (ISO 32000-1 §11.3.6, в `f64`): c = (1 − αₛ)·b + αₛ·B(b, s), альфа 1; ветка gs —
    /// замена (s, αₛ). Сверяется шаг, где ветки расходятся.
    #[test]
    fn gray_buffer_kernel() {
        for (b, s, a_s) in [
            (65535u16, 20000u16, 32768u16),
            (50000, 30000, 19661),
            (40000, 65535, 6554),
        ] {
            let run = |rules: Rules| {
                let mut ctx = Ctx::<D16>::new(rules, 1, 0);
                let mut c = [b];
                let a = ctx.mark(&mut c, 65535, &[s], a_s, Mode::Multiply, Set::All);
                (c[0], a, ctx.differs)
            };
            let (gc, ga, _) = run(Rules::GS);
            assert_eq!((gc, ga), (s, a_s), "gs: замена");
            let (c, a, d) = run(Rules::ENGINE);
            let (bf, sf, af) = (
                f64::from(b) / 65535.0,
                f64::from(s) / 65535.0,
                f64::from(a_s) / 65535.0,
            );
            let iso = ((1.0 - af) * bf + af * bf * sf) * 65535.0;
            assert_eq!(a, 65535);
            assert!((f64::from(c) - iso).abs() <= 2.0, "{c} против {iso}");
            assert_eq!(d[0], 1);
        }
    }

    /// О4 (Р4): нерисуемые каналы при смене альфы — по стандарту (§11.7.4.2–3 и §11.3.6)
    /// краска × альфа сохраняется у всех: ink_r·α_r = ink_b·α_b; gs 16 бит — только до
    /// последнего рисуемого канала.
    #[test]
    fn overprint_scale_kernel() {
        let drawn = [true, false, false, false, false];
        let bg = [10000u16, 30000, 20000, 40000, 50000];
        let ink = [50000u16, 0, 0, 0, 0];
        let run = |rules: Rules| {
            let mut ctx = Ctx::<D16>::new(rules, 4, 1);
            let mut c = bg;
            let a = ctx.overprint(&mut c, 32768, &ink, 45875, &drawn, false);
            (c, a, ctx.differs)
        };
        let (gc, _, _) = run(Rules::GS);
        assert_eq!(&gc[1..], &bg[1..], "gs: после C ничего не масштабируется");
        let (c, a, d) = run(Rules::ENGINE);
        for i in 1..5 {
            let iso = f64::from(bg[i]) * 32768.0 / f64::from(a);
            assert!(
                (f64::from(c[i]) - iso).abs() <= 1.0,
                "{i}: {} против {iso}",
                c[i]
            );
        }
        assert_eq!(d[3], 1);
    }
}
