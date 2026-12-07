//! Класс «край сглаживания» (бриф S1-21, Р13): сглаженный композит CMYK или RGB стороны
//! против эталона gs с `-dGraphicsAlphaBits=4 -dTextAlphaBits=4`.
//!
//! Пороги — DECISIONS 2026-11-27 («Пороги классов разницы с Ghostscript…»; описание —
//! `docs/research/20_render_like_ghostscript.md` §7, «Сглаженный композит»):
//! - пиксель края — у которого хоть в одном из растров размах окрестности 3 × 3 (max − min)
//!   хоть по одному каналу ≥ 16;
//! - на краю принимается |Δ| ≤ 64 по каждому каналу при разнице суммы окна 3 × 3 ≤ 192 на
//!   канал;
//! - внутри — ±1, как без сглаживания;
//! - всё прочее — «настоящее»;
//! - знаковый тест — тот же, что у пластин (`research/20` §7): у принятых на краю знак
//!   суммы разниц каналов; связная (8 соседей) группа от 13 пикселей и весь растр
//!   проваливают его при |n₊ − n₋| > 3√n + 2. Тест считается и пишется в итог, но на
//!   вердикт не влияет (DECISIONS 2026-11-30, решение Ильи по М1 ревью диффа части 3
//!   S1-21): простое сглаживание (Р6) нарочно не повторяет таблицу gs (`research/29`
//!   §3.3) и даёт на прямом краю разницу одного знака.
//!
//! [`compare_aa_units`] — тот же класс для страницы `gsref run` при рецепте `aa 4`.
//!
//! [`AaResult::excuse`] принимает настоящие пиксели, настоящие и в другом сравнении на
//! том же месте (gs против самого себя, решение координатора М2).
//!
//! Растры — каналы по пикселям подряд (C, M, Y, K или R, G, B), строки сверху вниз;
//! окна у границы растра обрезаются.

use crate::classes::{Marks, Presence, Region, UnitResult, UnitResults};
use crate::{Bits, COMPOSITE, Rendered, Samples, Verdict, composite_hash, plane_hash};

/// Пороги класса.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AaThresholds {
    /// Размах окна 3 × 3, с которого пиксель — край.
    pub range: u32,
    /// Наибольшая |Δ| канала на краю.
    pub edge: u32,
    /// Наибольшая разница суммы окна 3 × 3 канала на краю.
    pub window: u32,
    /// Наибольшая |Δ| канала внутри.
    pub inside: u32,
}

impl Default for AaThresholds {
    fn default() -> Self {
        AaThresholds {
            range: 16,
            edge: 64,
            window: 192,
            inside: 1,
        }
    }
}

/// Группа принятых на краю, проваливающая знаковый тест.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SignGroup {
    /// Рамка: левый верхний и правый нижний пиксели включительно.
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    /// Пикселей «+» (у стороны больше по сумме каналов) и «−».
    pub plus: u64,
    pub minus: u64,
}

/// Знаковый тест принятых на краю (`research/20` §7).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SignTest {
    /// По всему растру: «+», «−» и провал.
    pub plus: u64,
    pub minus: u64,
    pub whole_fails: bool,
    /// Групп от 13 пикселей и провалившихся из них.
    pub groups: u64,
    pub failed: u64,
    /// Первые провалившиеся группы в порядке строк.
    pub first_failed: Vec<SignGroup>,
}

impl SignTest {
    /// Провал: весь растр или хоть одна группа.
    pub fn fails(&self) -> bool {
        self.whole_fails || self.failed > 0
    }
}

/// Перекос знаков больше 3√n + 2 (`research/20` §7).
fn skewed(plus: u64, minus: u64) -> bool {
    let n = (plus + minus) as f64;
    plus.abs_diff(minus) as f64 > 3.0 * n.sqrt() + 2.0
}

/// Наименьшая группа знакового теста.
const GROUP: u64 = 13;

/// Итог сравнения растра.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AaResult {
    pub width: u32,
    pub height: u32,
    /// Размеры сторон равны.
    pub size_equal: bool,
    pub n: u64,
    /// Пикселей с отличием.
    pub diff: u64,
    /// Внутри: |Δ| не больше `inside`.
    pub inside: u64,
    /// На краю в пределах порогов.
    pub edge: u64,
    /// Настоящих.
    pub real: u64,
    /// Наибольшая |Δ| среди настоящих.
    pub real_maxd: u32,
    /// Наибольшая |Δ| среди принятых на краю.
    pub edge_maxd: u32,
    /// Все настоящие в порядке строк: x, y, |Δ|.
    pub real_at: Vec<(u32, u32, u32)>,
    /// Настоящих, принятых [`AaResult::excuse`].
    pub excused: u64,
    /// Знаковый тест принятых на краю (на вердикт не влияет, М1).
    pub sign: SignTest,
}

impl AaResult {
    /// Первые `n` настоящих.
    pub fn first_real(&self, n: usize) -> &[(u32, u32, u32)] {
        self.real_at
            .get(..self.real_at.len().min(n))
            .unwrap_or_default()
    }

    /// Настоящие пиксели, которые настоящие и в `by` на том же месте, принимаются
    /// (`excused`); остальные остаются настоящими. Для правила «gs расходится сам с собой»
    /// (решение координатора М2 по ревью диффа части 3 S1-21): `by` — сравнение двух
    /// эталонов gs той же страницы.
    pub fn excuse(&self, by: &AaResult) -> AaResult {
        let (w, h) = (self.width as usize, self.height as usize);
        let at = |x: u32, y: u32| ((x as usize) < w).then(|| y as usize * w + x as usize);
        let mut mask = vec![false; w * h];
        for &(x, y, _) in &by.real_at {
            if let Some(m) = at(x, y).and_then(|i| mask.get_mut(i)) {
                *m = true;
            }
        }
        let (gone, kept): (Vec<_>, Vec<_>) = self
            .real_at
            .iter()
            .partition(|&&(x, y, _)| at(x, y).and_then(|i| mask.get(i).copied()).unwrap_or(false));
        AaResult {
            real: kept.len() as u64,
            real_maxd: kept.iter().map(|&(_, _, d)| d).max().unwrap_or(0),
            real_at: kept,
            excused: self.excused + gone.len() as u64,
            ..self.clone()
        }
    }

    /// «совпал» — только равные; «совпал с допуском» — без настоящих; иначе
    /// «расхождение».
    pub fn verdict(&self) -> Verdict {
        if !self.size_equal || self.real > 0 {
            Verdict::Divergence
        } else if self.diff == 0 {
            Verdict::Match
        } else {
            Verdict::Tolerance
        }
    }
}

/// Сравнить растр стороны `side` (`side_w × side_h`) с эталоном `reference`
/// (`ref_w × ref_h`), `channels` каналов на пиксель. Разные размеры — «расхождение»,
/// классы считаются по общей части.
pub fn compare_aa(
    side: (&[u8], u32, u32),
    reference: (&[u8], u32, u32),
    channels: usize,
    t: &AaThresholds,
) -> AaResult {
    let (a, aw, ah) = side;
    let (b, bw, bh) = reference;
    let (w, h) = (aw.min(bw), ah.min(bh));
    let mut result = AaResult {
        width: w,
        height: h,
        size_equal: (aw, ah) == (bw, bh),
        n: u64::from(w) * u64::from(h),
        ..AaResult::default()
    };
    let ch = channels.max(1);
    // Знак принятых на краю: 1 — «+», −1 — «−», 0 — нет.
    let mut signs = vec![0i8; w as usize * h as usize];
    let at = |data: &[u8], stride: u32, x: u32, y: u32, c: usize| -> u32 {
        let i = (y as usize * stride as usize + x as usize) * ch + c;
        data.get(i).map_or(0, |&v| u32::from(v))
    };
    // Размах и сумма окна 3 × 3 канала.
    let window = |data: &[u8], stride: u32, x: u32, y: u32, c: usize| -> (u32, u32) {
        let (mut lo, mut hi, mut sum) = (u32::MAX, 0, 0);
        for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                let v = at(data, stride, xx, yy, c);
                lo = lo.min(v);
                hi = hi.max(v);
                sum += v;
            }
        }
        (hi - lo, sum)
    };
    for y in 0..h {
        for x in 0..w {
            let delta = (0..ch)
                .map(|c| at(a, aw, x, y, c).abs_diff(at(b, bw, x, y, c)))
                .max()
                .unwrap_or(0);
            if delta == 0 {
                continue;
            }
            result.diff += 1;
            if delta <= t.inside {
                result.inside += 1;
                continue;
            }
            let mut edge = false;
            let mut sums_ok = true;
            for c in 0..ch {
                let (ra, sa) = window(a, aw, x, y, c);
                let (rb, sb) = window(b, bw, x, y, c);
                edge = edge || ra >= t.range || rb >= t.range;
                sums_ok = sums_ok && sa.abs_diff(sb) <= t.window;
            }
            if edge && delta <= t.edge && sums_ok {
                result.edge += 1;
                result.edge_maxd = result.edge_maxd.max(delta);
                let sum: i64 = (0..ch)
                    .map(|c| i64::from(at(a, aw, x, y, c)) - i64::from(at(b, bw, x, y, c)))
                    .sum();
                if let Some(s) = signs.get_mut(y as usize * w as usize + x as usize) {
                    *s = sum.signum() as i8;
                }
            } else {
                result.real += 1;
                result.real_maxd = result.real_maxd.max(delta);
                result.real_at.push((x, y, delta));
            }
        }
    }
    result.sign = sign_test(&signs, w, h);
    result
}

/// Знаковый тест по карте знаков `w × h`: весь растр и связные (8 соседей) группы.
fn sign_test(signs: &[i8], w: u32, h: u32) -> SignTest {
    let (w, h) = (w as usize, h as usize);
    let mut test = SignTest {
        plus: signs.iter().filter(|&&s| s > 0).count() as u64,
        minus: signs.iter().filter(|&&s| s < 0).count() as u64,
        ..SignTest::default()
    };
    test.whole_fails = skewed(test.plus, test.minus);
    let mut seen = vec![false; signs.len()];
    let mut stack = Vec::new();
    let sign = |i: usize| signs.get(i).copied().unwrap_or(0);
    for start in 0..signs.len() {
        match seen.get_mut(start) {
            Some(s) if sign(start) != 0 && !*s => *s = true,
            _ => continue,
        }
        stack.push(start);
        let mut group = SignGroup {
            x0: (start % w) as u32,
            y0: (start / w) as u32,
            x1: (start % w) as u32,
            y1: (start / w) as u32,
            ..SignGroup::default()
        };
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            if sign(i) > 0 {
                group.plus += 1;
            } else {
                group.minus += 1;
            }
            group.x0 = group.x0.min(x as u32);
            group.y0 = group.y0.min(y as u32);
            group.x1 = group.x1.max(x as u32);
            group.y1 = group.y1.max(y as u32);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if let Some(s) = seen.get_mut(j)
                        && sign(j) != 0
                        && !*s
                    {
                        *s = true;
                        stack.push(j);
                    }
                }
            }
        }
        if group.plus + group.minus < GROUP {
            continue;
        }
        test.groups += 1;
        if skewed(group.plus, group.minus) {
            test.failed += 1;
            if test.first_failed.len() < 8 {
                test.first_failed.push(group);
            }
        }
    }
    test
}

/// Сравнить страницу классом «край сглаживания» (бриф S1-21, Р13; `gsref run` при рецепте
/// `aa 4`, ревью диффа части 3, М1): единицы — RGB (у `png16m`) и композит CMYK (у
/// `tiffsep`), если они есть у обеих сторон; пластины не сверяются — у gs AA4 они
/// сглажены, у стороны — нет. Итог единицы — как [`AaResult::verdict`]: принятые на краю —
/// «сдвиг» (`shift`, знаки — по знаку суммы разниц каналов), внутри — «округление»,
/// настоящие — с областями (8 соседей). Знаковый тест — пометка [`Marks::aa_sign`]: на
/// итог не влияет (DECISIONS 2026-11-30). Общей единицы нет — отказ `side.kind`; разная
/// разрядность — `side.bits`; растр не согласован с заголовком — `side.format`.
pub fn compare_aa_units(side: &Rendered, reference: &Rendered, t: &AaThresholds) -> UnitResults {
    let mut results = UnitResults {
        refusal: None,
        side_size: (side.width, side.height),
        ref_size: (reference.width, reference.height),
        width: side.width.min(reference.width),
        height: side.height.min(reference.height),
        size_equal: (side.width, side.height) == (reference.width, reference.height),
        plates_equal: true,
        units: Vec::new(),
    };
    if side.bits != reference.bits || side.bits != Bits::Eight {
        results.refusal = Some("side.bits");
        return results;
    }
    if side.check().is_err() || reference.check().is_err() {
        results.refusal = Some("side.format");
        return results;
    }
    if let (Some(own), Some(theirs)) = (rgb(side), rgb(reference)) {
        let r = compare_aa(
            (&own, side.width, side.height),
            (&theirs, reference.width, reference.height),
            3,
            t,
        );
        let hashes = |x: &Rendered| {
            x.rgb
                .iter()
                .flatten()
                .map(|p| plane_hash(x.width, x.height, x.bits, p))
                .collect()
        };
        results
            .units
            .push(unit(b"RGB", &r, hashes(side), hashes(reference)));
    }
    if let (Some(own), Some(theirs)) = (&side.composite, &reference.composite) {
        let r = compare_aa(
            (&own.cmyk, own.width, own.height),
            (&theirs.cmyk, theirs.width, theirs.height),
            4,
            t,
        );
        results.size_equal &= (own.width, own.height) == (theirs.width, theirs.height);
        results.units.push(unit(
            COMPOSITE,
            &r,
            vec![composite_hash(own)],
            vec![composite_hash(theirs)],
        ));
    }
    if results.units.is_empty() {
        results.refusal = Some("side.kind");
    }
    results
}

/// RGB по пикселям из трёх каналов 8 бит.
fn rgb(r: &Rendered) -> Option<Vec<u8>> {
    let planes = r.rgb.as_ref()?;
    let channels: Vec<&[u8]> = planes
        .iter()
        .map(|p| match &p.ink {
            Samples::U8(v) => Some(v.as_slice()),
            Samples::U16(_) => None,
        })
        .collect::<Option<_>>()?;
    let [red, green, blue] = channels.as_slice() else {
        return None;
    };
    Some(
        red.iter()
            .zip(*green)
            .zip(*blue)
            .flat_map(|((&r, &g), &b)| [r, g, b])
            .collect(),
    )
}

/// Единица отчёта из итога класса.
fn unit(
    name: &[u8],
    r: &AaResult,
    hash_side: Vec<[u8; 32]>,
    hash_ref: Vec<[u8; 32]>,
) -> UnitResult {
    let regions = regions(r);
    UnitResult {
        name: name.to_vec(),
        presence: Presence::Both,
        n: r.n,
        diff: r.diff,
        rounding: r.inside,
        shift: r.edge,
        shift_plus: r.sign.plus,
        shift_minus: r.sign.minus,
        page_bias: false,
        biased_groups: Vec::new(),
        real: r.real,
        real_comps: regions.len() as u64,
        real_big: regions.iter().map(|g| g.area as u64).max().unwrap_or(0),
        real_maxd: r.real_maxd,
        ink_ours: 0,
        ink_ref: 0,
        marks: Marks {
            aa_sign: Some(r.sign.clone()),
            ..Marks::default()
        },
        regions: {
            let mut top = regions;
            top.sort_by(|a, b| b.area.cmp(&a.area).then(a.bbox.cmp(&b.bbox)));
            top.truncate(8);
            top
        },
        hash_side,
        hash_ref,
        smooth: Vec::new(),
    }
}

/// Области настоящих пикселей (8 соседей) по [`AaResult::real_at`], по порядку строк.
fn regions(r: &AaResult) -> Vec<Region> {
    let (w, h) = (r.width as usize, r.height as usize);
    let mut delta = vec![0u32; w * h];
    for &(x, y, d) in &r.real_at {
        if let Some(cell) = delta.get_mut(y as usize * w + x as usize) {
            *cell = d.max(1);
        }
    }
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..delta.len() {
        if delta.get(start).copied().unwrap_or(0) == 0 {
            continue;
        }
        let mut region = Region {
            bbox: [
                (start % w) as u32,
                (start / w) as u32,
                (start % w) as u32,
                (start / w) as u32,
            ],
            area: 0,
            max_delta: 0,
            ink_delta: 0,
        };
        stack.push(start);
        let first = delta.get(start).copied().unwrap_or(0);
        region.max_delta = first;
        if let Some(cell) = delta.get_mut(start) {
            *cell = 0;
        }
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            region.area += 1;
            region.bbox[0] = region.bbox[0].min(x as u32);
            region.bbox[1] = region.bbox[1].min(y as u32);
            region.bbox[2] = region.bbox[2].max(x as u32);
            region.bbox[3] = region.bbox[3].max(y as u32);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if let Some(cell) = delta.get_mut(j)
                        && *cell > 0
                    {
                        region.max_delta = region.max_delta.max(*cell);
                        *cell = 0;
                        stack.push(j);
                    }
                }
            }
        }
        out.push(region);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(values: &[u8]) -> Vec<u8> {
        values.to_vec()
    }

    /// Пороги DECISIONS: край — размах ≥ 16; на краю |Δ| ≤ 64 и окно ≤ 192; внутри ±1.
    #[test]
    fn classes() {
        let t = AaThresholds::default();
        // Ступень 0 | 255 на строке 3 × 1: край. Сторона сдвигает полутон на 64.
        let reference = gray(&[0, 128, 255]);
        let side = gray(&[0, 192, 255]);
        let r = compare_aa((&side, 3, 1), (&reference, 3, 1), 1, &t);
        assert_eq!(
            (r.diff, r.edge, r.real, r.verdict()),
            (1, 1, 0, Verdict::Tolerance)
        );
        // |Δ| 65 на краю — настоящее.
        let side = gray(&[0, 193, 255]);
        let r = compare_aa((&side, 3, 1), (&reference, 3, 1), 1, &t);
        assert_eq!((r.real, r.real_maxd), (1, 65));
        // Ровное поле: ±1 — внутри, ±2 — настоящее (размах окна 2 < 16).
        let flat = gray(&[100; 9]);
        let mut one = flat.clone();
        one[4] = 101;
        let r = compare_aa((&one, 3, 3), (&flat, 3, 3), 1, &t);
        assert_eq!((r.inside, r.real, r.verdict()), (1, 0, Verdict::Tolerance));
        one[4] = 102;
        assert_eq!(compare_aa((&one, 3, 3), (&flat, 3, 3), 1, &t).real, 1);
        // Размах 16 у стороны делает пиксель краем.
        one[4] = 116;
        let r = compare_aa((&one, 3, 3), (&flat, 3, 3), 1, &t);
        assert_eq!((r.edge, r.real), (1, 0));
        // Окно: три пикселя по 64 в одной строке окна — 192, четвёртый — 256.
        let reference = gray(&[0, 0, 0, 255, 255, 255, 0, 0, 0]);
        let side = gray(&[64, 64, 64, 255, 255, 255, 0, 0, 0]);
        let r = compare_aa((&side, 3, 3), (&reference, 3, 3), 1, &t);
        assert_eq!((r.edge, r.real), (3, 0));
        // Шесть пикселей по 64 в окне — 384 > 192: настоящее, хоть |Δ| ≤ 64 и это край.
        let reference = gray(&[0, 0, 0, 0, 0, 0, 255, 255, 255]);
        let side = gray(&[64, 64, 64, 64, 64, 64, 255, 255, 255]);
        let r = compare_aa((&side, 3, 3), (&reference, 3, 3), 1, &t);
        assert!(r.real > 0 && r.real_maxd == 64, "{r:?}");
        // Равные растры — «совпал»; разный размер — «расхождение».
        let r = compare_aa((&flat, 3, 3), (&flat, 3, 3), 1, &t);
        assert_eq!(r.verdict(), Verdict::Match);
        let r = compare_aa((&flat, 3, 3), (&flat[..6], 3, 2), 1, &t);
        assert_eq!(r.verdict(), Verdict::Divergence);
    }

    /// Вертикальный край 0 | x | 255 в `rows` строк: сторона даёт в середине `mid(y)`,
    /// эталон — 128.
    fn edge_column(rows: u32, mid: impl Fn(u32) -> u8) -> (Vec<u8>, Vec<u8>) {
        let side = (0..rows).flat_map(|y| [0, mid(y), 255]).collect();
        let reference = (0..rows).flat_map(|_| [0, 128, 255]).collect();
        (side, reference)
    }

    /// Знаковый тест (`research/20` §7): группа от 13 принятых на краю одного знака
    /// проваливает его, поровну знаков — нет, группа из 12 — не группа; на вердикт он не
    /// влияет (М1).
    #[test]
    fn sign_test() {
        let t = AaThresholds::default();
        // 20 строк, везде «+32»: группа 20, |20 − 0| > 3√20 + 2.
        let (side, reference) = edge_column(20, |_| 160);
        let r = compare_aa((&side, 3, 20), (&reference, 3, 20), 1, &t);
        assert_eq!((r.edge, r.real, r.verdict()), (20, 0, Verdict::Tolerance));
        assert_eq!(
            (r.sign.plus, r.sign.minus, r.sign.groups, r.sign.failed),
            (20, 0, 1, 1)
        );
        assert!(r.sign.whole_fails && r.sign.fails());
        let g = r.sign.first_failed[0];
        assert_eq!(
            (g.x0, g.y0, g.x1, g.y1, g.plus, g.minus),
            (1, 0, 1, 19, 20, 0)
        );
        // Знаки чередуются: 10 и 10 — не перекос.
        let (side, reference) = edge_column(20, |y| if y % 2 == 0 { 160 } else { 96 });
        let r = compare_aa((&side, 3, 20), (&reference, 3, 20), 1, &t);
        assert_eq!((r.sign.plus, r.sign.minus, r.sign.groups), (10, 10, 1));
        assert!(!r.sign.fails());
        // 12 строк одного знака: группы нет, по растру 12 ≤ 3√12 + 2.
        let (side, reference) = edge_column(12, |_| 160);
        let r = compare_aa((&side, 3, 12), (&reference, 3, 12), 1, &t);
        assert_eq!((r.sign.plus, r.sign.groups), (12, 0));
        assert!(!r.sign.fails());
    }

    /// М2: настоящий пиксель принимается, только если он настоящий и в другом сравнении
    /// на том же месте.
    #[test]
    fn excuse_by_pixel() {
        let t = AaThresholds::default();
        let flat = gray(&[100; 15]);
        let mut side = flat.clone();
        side[6] = 105; // (1, 1)
        side[8] = 105; // (3, 1)
        let ours = compare_aa((&side, 5, 3), (&flat, 5, 3), 1, &t);
        assert_eq!(ours.real_at, [(1, 1, 5), (3, 1, 5)]);
        // В другом сравнении настоящий только (1, 1).
        let mut other = flat.clone();
        other[6] = 90;
        let by = compare_aa((&other, 5, 3), (&flat, 5, 3), 1, &t);
        let r = ours.excuse(&by);
        assert_eq!(
            (r.real, r.excused, r.real_at.clone()),
            (1, 1, vec![(3, 1, 5)])
        );
        assert_eq!(r.verdict(), Verdict::Divergence);
        // Настоящие на обоих местах — «совпал с допуском».
        other[8] = 90;
        let by = compare_aa((&other, 5, 3), (&flat, 5, 3), 1, &t);
        let r = ours.excuse(&by);
        assert_eq!((r.real, r.excused, r.diff), (0, 2, 2));
        assert_eq!(r.verdict(), Verdict::Tolerance);
        // Настоящий в другом месте не принимает.
        let mut elsewhere = flat.clone();
        elsewhere[12] = 90;
        let by = compare_aa((&elsewhere, 5, 3), (&flat, 5, 3), 1, &t);
        assert_eq!(ours.excuse(&by).real, 2);
    }

    fn rgb_page(w: u32, h: u32, pixels: &[[u8; 3]]) -> Rendered {
        let plane = |k: usize, name: &[u8]| crate::Plane {
            name: name.to_vec(),
            ink: Samples::U8(pixels.iter().map(|p| p[k]).collect()),
        };
        Rendered {
            width: w,
            height: h,
            bits: Bits::Eight,
            plates: Vec::new(),
            rgb: Some(vec![plane(0, b"R"), plane(1, b"G"), plane(2, b"B")]),
            composite: None,
        }
    }

    /// Страница классом (`gsref run`, `aa 4`): итог единицы RGB — как у
    /// [`compare_aa`] на тех же отсчётах; знаковый тест — пометкой, итог не роняет;
    /// настоящие — областями; общей единицы нет — `side.kind`.
    #[test]
    fn units_follow_compare_aa() {
        let t = AaThresholds::default();
        // Край 0 | 128 | 255 в 20 строк; сторона везде +32 — знак проваливается.
        let reference: Vec<[u8; 3]> = (0..20).flat_map(|_| [[0; 3], [128; 3], [255; 3]]).collect();
        let side: Vec<[u8; 3]> = (0..20).flat_map(|_| [[0; 3], [160; 3], [255; 3]]).collect();
        let r = compare_aa_units(&rgb_page(3, 20, &side), &rgb_page(3, 20, &reference), &t);
        assert_eq!(r.units.len(), 1);
        let u = &r.units[0];
        assert_eq!((u.diff, u.shift, u.real), (20, 20, 0));
        assert!(u.marks.aa_sign.as_ref().is_some_and(SignTest::fails));
        assert_eq!(r.verdict(), Verdict::Tolerance);
        let flat = |v: &[[u8; 3]]| v.iter().flatten().copied().collect::<Vec<u8>>();
        let direct = compare_aa((&flat(&side), 3, 20), (&flat(&reference), 3, 20), 3, &t);
        assert_eq!(direct.verdict(), r.verdict());
        // Два настоящих пикселя рядом и один отдельно: две области.
        let mut real = reference.clone();
        real[0] = [100; 3];
        real[3] = [100; 3];
        real[30] = [100; 3];
        let r = compare_aa_units(&rgb_page(3, 20, &real), &rgb_page(3, 20, &reference), &t);
        let u = &r.units[0];
        assert_eq!((u.real, u.real_comps, u.real_big), (3, 2, 2));
        assert_eq!(r.verdict(), Verdict::Divergence);
        // Равные — «совпал»; разный размер — «расхождение»; без общей единицы — отказ.
        let same = compare_aa_units(
            &rgb_page(3, 20, &reference),
            &rgb_page(3, 20, &reference),
            &t,
        );
        assert_eq!(same.verdict(), Verdict::Match);
        let short = compare_aa_units(
            &rgb_page(3, 19, &reference[..57]),
            &rgb_page(3, 20, &reference),
            &t,
        );
        assert_eq!(short.verdict(), Verdict::Divergence);
        let mut plates = rgb_page(3, 20, &reference);
        plates.rgb = None;
        plates.plates = vec![crate::Plane {
            name: b"Black".to_vec(),
            ink: Samples::U8(vec![0; 60]),
        }];
        let r = compare_aa_units(&plates, &rgb_page(3, 20, &reference), &t);
        assert_eq!(r.refusal, Some("side.kind"));
    }

    /// Каналы: |Δ| — наибольшая по каналам; край — по любому каналу.
    #[test]
    fn channels() {
        let t = AaThresholds::default();
        let reference = [0, 0, 0, 0, 0, 0, 128, 0, 0, 255, 0, 0];
        let side = [0, 0, 0, 0, 0, 0, 128, 2, 0, 255, 0, 0];
        let r = compare_aa((&side, 4, 1), (&reference, 4, 1), 3, &t);
        assert_eq!((r.diff, r.edge, r.real), (1, 1, 0));
    }
}
