//! SoftLight (бриф S1-49, посадка 1): ISO 32000-1 §11.3.5, табл. 136, на аддитивных
//! значениях — у CMYK и плашек дополненных (§11.3.4), как прочие разделимые режимы:
//!
//! B(b, s) = b − (1 − 2s)·b·(1 − b) при s ≤ ½, иначе b + (2s − 1)·(D(b) − b);
//! D(x) = ((16x − 12)x + 4)x при x ≤ ¼, иначе √x.
//!
//! 8 бит — целая арифметика gs (`research/27` §5.1; округление стандарт не задаёт) с
//! таблицами Q и T(b) = round(255·(D(b/255) − b/255)); обе считаются здесь формулами (T —
//! формулой ISO), чисел из `research/27` нет. От ISO 8 бит отходит меньше чем на единицу.
//!
//! 16 бит — по стандарту в `f64` при всех s, итог ⌊65535·B + ½⌋. Правило gs (§16.4) отходит
//! от ISO больше чем на единицу — ошибка gs О13 ([`Rules::gs_softlight16`]): в режиме gs —
//! формула §16.4, в работе — ISO со счётом точек, где §16.4 дала бы другое.

use crate::depth16::{e, half16};
use crate::num::d128;
use crate::rules::Rules;

/// Q(b) = ⌊(b − b²/255)·65536/255 + ½⌋ (§5.1), b = 0…255, точно в целых: (b − b²/255)·65536/255
/// = 65536·b(255 − b)/65025, половина — 65025/2. Ровно на половине дробь не бывает
/// (числитель чётный, знаменатель нечётный), поэтому ⌊x + ½⌋ в `double` у gs и здесь — одно.
#[cfg(test)]
fn q_of(b: i64) -> i32 {
    ((2 * 65536 * b * (255 - b) + 65025) / 130_050) as i32
}

/// T(b) = round(255·(D(x) − x)), x = b/255, точно в целых. При x ≤ ¼ (b ≤ 63):
/// 255·(D(x) − x) = (16b³ − 3060b² + 195075b)/65025 ≥ 0; иначе 255·(√x − x) = √(255b) − b, а
/// round(√n) = k + 1, если n > k² + k (k = ⌊√n⌋), иначе k. Ровно на половине ни одна ветка
/// не бывает, поэтому направление округления не важно.
#[cfg(test)]
fn t_of(b: i64) -> i32 {
    if b <= 63 {
        let n = 16 * b * b * b - 3060 * b * b + 195_075 * b;
        ((2 * n + 65025) / 130_050) as i32
    } else {
        let n = (255 * b).unsigned_abs();
        let k = n.isqrt();
        let round = if n > k * k + k { k + 1 } else { k };
        (round as i64 - b) as i32
    }
}

// Ниже — те же Q и T без таблиц и без деления (`f32`), чтобы цикл отрезка векторизовался
// (скорость, A1 брифа); равенство с [`q_of`], [`t_of`] на всех 256 b — тест
// `fast_equals_exact`.

/// Q(b), b = 0…255: round(x·65536/65025), x = b(255 − b) < 2²⁴.
#[inline(always)]
fn q_fast(b: i32) -> i32 {
    ((b * (255 - b)) as f32 * (65536.0 / 65025.0) + 0.5) as i32
}

/// T(b), b = 0…255: при b ≤ 63 — round(N/65025), N = 16b³ − 3060b² + 195075b < 2²⁴; иначе
/// round(√(255b)) − b.
#[inline(always)]
fn t_fast(b: i32) -> i32 {
    let n = 16 * b * b * b - 3060 * b * b + 195_075 * b;
    let poly = (n as f32 / 65025.0 + 0.5) as i32;
    let root = ((255 * b) as f32).sqrt();
    let round = (root + 0.5) as i32 - b;
    if b <= 63 { poly } else { round }
}

/// SoftLight 8 бит (§5.1): b, s — дополненные значения 0…255, итог до зажима.
#[inline(always)]
pub(crate) fn soft_light8(b: i32, s: i32, rules: &Rules) -> i32 {
    if s < 128 {
        let half = if rules.rounding { 32768 } else { 0 };
        b - (((255 - 2 * s) * q_fast(b) + half) >> 16)
    } else {
        b + d128((2 * s - 255) * t_fast(b), rules)
    }
}

/// SoftLight 16 бит: b, s — дополненные значения 0…65535. По стандарту ([`iso16`]); при
/// [`Rules::gs_softlight16`] — формула gs ([`gs16`]).
#[inline(always)]
pub(crate) fn soft_light16(b: i64, s: i64, rules: &Rules) -> i64 {
    if rules.gs_softlight16 {
        gs16(b, s, rules)
    } else {
        iso16(b, s)
    }
}

/// 1/65535 и 1/65535².
const INV: f64 = 1.0 / 65535.0;
const INV2: f64 = 1.0 / (65535.0 * 65535.0);

/// ISO 32000-1 §11.3.5, табл. 136 в `f64`: ⌊65535·B(b/65535, s/65535) + ½⌋. В единицах 16 бит:
/// при 2s ≤ 65535 — 65535·B = b − (65535 − 2s)·b·(65535 − b)/65535²; иначе
/// 65535·B = b + (2s − 65535)·E/65535, E = 65535·D(b/65535) − b = √(65535·b) − b при
/// b > 16383 и 16b³/65535² − 12b²/65535 + 3b при b ≤ 16383 (x ≤ ¼). Произведения целых меньше
/// 2⁵³ — точны; деления — умножением на обратное (без деления цикл векторизуется).
#[inline(always)]
pub(crate) fn iso16(b: i64, s: i64) -> i64 {
    let bf = b as f64;
    let v = if 2 * s <= 65535 {
        bf - (65535 - 2 * s) as f64 * bf * (65535 - b) as f64 * INV2
    } else {
        let e = if b <= 16383 {
            16.0 * bf * bf * bf * INV2 - 12.0 * bf * bf * INV + 3.0 * bf
        } else {
            (65535.0 * bf).sqrt() - bf
        };
        bf + (2 * s - 65535) as f64 * e * INV
    };
    (v + 0.5).floor() as i64
}

/// Формула gs (`research/27` §16.4): при s < 32768 —
/// b − ⌊((65535 − 2s)·e(b − ⌊b·e(b)/65536⌋) + 32768)/65536⌋, иначе
/// b + ⌊((2s − 65535)·257·T(⌊b/256⌋) + 32768)/65536⌋ с 8-битной T. Произведения ветки s <
/// 32768 меньше 2³⁴ — в `f64` точно, ⌊·/65536⌋ — умножение на 2⁻¹⁶ и `floor`; ветка s ≥ 32768
/// — в `i32` (|(2s − 65535)·257·T| < 2³¹).
#[inline(always)]
pub(crate) fn gs16(b: i64, s: i64, rules: &Rules) -> i64 {
    const SHIFT: f64 = 1.0 / 65536.0;
    let h = half16(rules);
    if s < 32768 {
        let q = ((b as f64 * e(b) as f64) * SHIFT).floor() as i64;
        let u = b - q;
        let r = (((65535 - 2 * s) as f64 * e(u) as f64 + h as f64) * SHIFT).floor() as i64;
        b - r
    } else {
        let (b32, s32) = (b as i32, s as i32);
        let t = t_fast(b32 >> 8);
        i64::from(b32 + (((2 * s32 - 65535) * 257 * t + h as i32) >> 16))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{D8, D16, Depth};
    use crate::mode::Mode;

    /// B(b, s) ISO 32000-1 §11.3.5, табл. 136 на долях 0…1 — своё выражение теста.
    fn iso(b: f64, s: f64) -> f64 {
        let d = |x: f64| {
            if x <= 0.25 {
                16.0 * x * x * x - 12.0 * x * x + 4.0 * x
            } else {
                x.sqrt()
            }
        };
        if s <= 0.5 {
            b - (1.0 - 2.0 * s) * b * (1.0 - b)
        } else {
            b + (2.0 * s - 1.0) * (d(b) - b)
        }
    }

    /// 65535·B для целых b, s 16 бит: ветка s ≤ ½ — точной дробью из целых, другая —
    /// [`iso`].
    fn iso_units16(b: i64, s: i64) -> f64 {
        if 2 * s <= 65535 {
            let n = (65535 - 2 * s) * b * (65535 - b);
            b as f64 - n as f64 / (65535.0 * 65535.0)
        } else {
            65535.0 * iso(b as f64 / 65535.0, s as f64 / 65535.0)
        }
    }

    /// Два пути к одной T: в целых и та же формула ISO в `f64` с `sqrt`; Q — в целых и в `f64`.
    #[test]
    fn t_is_iso_formula() {
        for b in 0..256i64 {
            let x = b as f64 / 255.0;
            let d = if x <= 0.25 {
                ((16.0 * x - 12.0) * x + 4.0) * x
            } else {
                x.sqrt()
            };
            let want = (255.0 * (d - x)).round() as i32;
            assert_eq!(t_of(b), want, "b = {b}");
            let q = ((b as f64 - (b * b) as f64 / 255.0) * 65536.0 / 255.0 + 0.5).floor();
            assert_eq!(q_of(b), q as i32, "Q, b = {b}");
        }
    }

    /// Два пути к одним Q и T: без таблицы (`f32`, цикл отрезка) и точно в целых — на всех
    /// 256 значениях b.
    #[test]
    fn fast_equals_exact() {
        for b in 0..256 {
            assert_eq!(q_fast(b), q_of(i64::from(b)), "Q, b = {b}");
            assert_eq!(t_fast(b), t_of(i64::from(b)), "T, b = {b}");
        }
    }

    /// 8 бит: все 65 536 пар — |свой − 255·B_ISO| < 1 (бриф S1-49, A1), в работе и в
    /// режиме gs одно и то же.
    #[test]
    fn eight_bit_all_pairs_within_one() {
        let mut worst = (0.0f64, 0, 0);
        for b in 0..=255i32 {
            for s in 0..=255i32 {
                let own = D8::separable(Mode::SoftLight, b, s, &Rules::ENGINE);
                assert_eq!(own, D8::separable(Mode::SoftLight, b, s, &Rules::GS));
                let want = 255.0 * iso(f64::from(b) / 255.0, f64::from(s) / 255.0);
                let d = (f64::from(own) - want).abs();
                if d > worst.0 {
                    worst = (d, b, s);
                }
            }
        }
        assert!(worst.0 < 1.0, "наибольшее |Δ| {worst:?}");
        eprintln!("8 бит: наибольшее |Δ| {worst:?}");
    }

    fn check16(b: i64, s: i64, worst: &mut (f64, i64, i64)) {
        let own = D16::separable(Mode::SoftLight, b as i32, s as i32, &Rules::ENGINE);
        let d = (f64::from(own) - iso_units16(b, s)).abs();
        assert!(d <= 0.5 + 1e-9, "b = {b}, s = {s}: свой {own}, |Δ| {d}");
        if d > worst.0 {
            *worst = (d, b, s);
        }
    }

    /// 16 бит в работе: сетка b шаг 7 × s шаг 61 и 10⁶ случайных пар — |свой − 65535·B_ISO|
    /// ≤ 0,5 + 10⁻⁹ (бриф S1-49, A1).
    #[test]
    fn sixteen_bit_iso_grid_and_random() {
        let mut worst = (0.0, 0, 0);
        for b in (0..=65535i64).step_by(7) {
            for s in (0..=65535i64).step_by(61) {
                check16(b, s, &mut worst);
            }
        }
        let mut x: u64 = 0x5149_0001;
        for _ in 0..1_000_000 {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let (b, s) = (((x >> 33) & 0xffff) as i64, ((x >> 17) & 0xffff) as i64);
            check16(b, s, &mut worst);
        }
        eprintln!("16 бит: наибольшее |Δ| {worst:?}");
    }

    /// 16 бит: все 2³² пар (release: `cargo test --release -p ifpdf-blend -- --ignored`).
    #[test]
    #[ignore]
    fn sixteen_bit_iso_all_pairs() {
        let mut worst = (0.0, 0, 0);
        for b in 0..=65535i64 {
            for s in 0..=65535i64 {
                check16(b, s, &mut worst);
            }
        }
        eprintln!("16 бит, все пары: наибольшее |Δ| {worst:?}");
    }

    /// Два пути к правилу gs §16.4: [`gs16`] (`f64` и `i32`, без таблицы) и та же формула в
    /// `i64` с T в целых — на сетке b шаг 7 × s шаг 61 и краях.
    #[test]
    fn gs16_equals_integer_formula() {
        let e = |x: i64| x + (x >> 15);
        let plain = |b: i64, s: i64| {
            if s < 32768 {
                b - (((65535 - 2 * s) * e(b - ((b * e(b)) >> 16)) + 32768) >> 16)
            } else {
                b + (((2 * s - 65535) * 257 * i64::from(t_of(b >> 8)) + 32768) >> 16)
            }
        };
        let edges = [0, 1, 255, 256, 16383, 16384, 32767, 32768, 65534, 65535];
        let grid = |step: usize| (0..=65535i64).step_by(step).chain(edges);
        for b in grid(7) {
            for s in grid(61) {
                assert_eq!(gs16(b, s, &Rules::GS), plain(b, s), "b = {b}, s = {s}");
            }
        }
    }

    /// Три пары, где gs (§16.4) и ISO расходятся больше чем на единицу (`measurements.md`
    /// §8.6, расчёт формулами): в работе — ISO, в режиме gs — §16.4.
    #[test]
    fn three_pairs_engine_and_gs() {
        for (b, s, engine, gs) in [
            (849, 19, 11, 10),
            (40000, 50000, 45890, 45812),
            (1000, 60000, 3344, 2922),
        ] {
            let own = D16::separable(Mode::SoftLight, b, s, &Rules::ENGINE);
            let gs_mode = D16::separable(Mode::SoftLight, b, s, &Rules::GS);
            assert_eq!((own, gs_mode), (engine, gs), "b = {b}, s = {s}");
            let want = iso_units16(i64::from(b), i64::from(s));
            assert!((f64::from(own) - want).abs() <= 0.5, "{b} {s}: ISO {want}");
            assert!(
                (f64::from(gs_mode) - want).abs() > 1.0,
                "{b} {s}: ISO {want}"
            );
        }
    }
}
