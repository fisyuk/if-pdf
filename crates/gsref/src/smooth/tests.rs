//! A2 S1-19: класс «плавный цвет» без gs. Растры собираются в тесте. «Без маски — как
//! `compare`» на прежних тестовых растрах проверяют тесты `classes`: `compare` идёт
//! через тот же путь, что `compare_smooth(.., None, ..)`.
use super::*;
use crate::classes::{Verdict, compare};
use crate::{Plane, Samples};

fn plate(bits: Bits, w: u32, h: u32, ink: impl Fn(u32, u32) -> u32) -> Rendered {
    let values = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
    let ink = match bits {
        Bits::Eight => Samples::U8(values.map(|(x, y)| ink(x, y) as u8).collect()),
        Bits::Sixteen => Samples::U16(values.map(|(x, y)| ink(x, y) as u16).collect()),
    };
    Rendered {
        width: w,
        height: h,
        bits,
        plates: vec![Plane {
            name: b"Black".to_vec(),
            ink,
        }],
        rgb: None,
        composite: None,
    }
}

fn mask(w: u32, h: u32, inside: impl Fn(u32, u32) -> bool) -> Smooth {
    let mut m = Smooth::new(w, h);
    for y in 0..h {
        for x in 0..w {
            if inside(x, y) {
                m.set(x, y, Some(Source::Shade));
            }
        }
    }
    m
}

fn full(w: u32, h: u32) -> Smooth {
    mask(w, h, |_, _| true)
}

fn only(results: &UnitResults) -> &crate::UnitResult {
    assert_eq!(results.units.len(), 1);
    &results.units[0]
}

/// Порог и порог + 1 внутри M: «плавный цвет» и «настоящее»; у 8 и 16 бит — каждое своим
/// числом пары (пара здесь нарочно не (T, 257·T), чтобы числа не совпали случайно).
#[test]
fn threshold_and_one_more_eight_and_sixteen() {
    let t = Thresholds {
        smooth_shade: Levels {
            eight: 7,
            sixteen: 1000,
        },
        ..Thresholds::default()
    };
    for (bits, limit) in [(Bits::Eight, 7), (Bits::Sixteen, 1000)] {
        for (delta, smooth, verdict) in [
            (limit, 1, Verdict::Tolerance),
            (limit + 1, 0, Verdict::Divergence),
        ] {
            let base = 20;
            let side = plate(bits, 5, 5, |x, y| {
                base + if (x, y) == (2, 2) { delta } else { 0 }
            });
            let reference = plate(bits, 5, 5, |_, _| base);
            let results = compare_smooth(&side, &reference, Some(&full(5, 5)), &t);
            let unit = only(&results);
            let stats = &unit.smooth[0];
            assert_eq!(stats.threshold, limit, "{bits:?}");
            assert_eq!(stats.smooth, smooth, "{bits:?} {delta}");
            assert_eq!(unit.real, 1 - smooth, "{bits:?} {delta}");
            assert_eq!((unit.rounding, unit.shift, unit.diff), (0, 0, 1));
            assert_eq!(results.verdict(), verdict, "{bits:?} {delta}");
        }
    }
}

/// Пара по умолчанию — (T, 257·T) с T шага 0: у 16 бит та же граница, что у 8 бит.
#[test]
fn default_pair_is_t_and_257_t() {
    let t = Thresholds::default();
    assert_eq!(t.smooth(Source::Shade), t.smooth_shade);
    assert_eq!(t.smooth_shade, Levels::of_eight(SMOOTH_SHADE));
    assert_eq!(t.smooth_shade.sixteen, 257 * t.smooth_shade.eight);
    // Ступень 8 бит в 16 битах — 257: T уровней 8 бит = 257·T уровней 16 бит.
    for (bits, step) in [(Bits::Eight, 1), (Bits::Sixteen, 257)] {
        let limit = t.smooth_shade.at(bits);
        for (levels, smooth) in [(SMOOTH_SHADE, 1), (SMOOTH_SHADE + 1, 0)] {
            let delta = levels * step;
            let side = plate(bits, 3, 3, |x, y| if (x, y) == (1, 1) { delta } else { 0 });
            let reference = plate(bits, 3, 3, |_, _| 0);
            let results = compare_smooth(&side, &reference, Some(&full(3, 3)), &t);
            assert_eq!(only(&results).smooth[0].smooth, smooth, "{bits:?} {levels}");
            assert_eq!(delta <= limit, smooth == 1);
        }
    }
}

/// Пара (0, 0): любая |Δ| ≥ 1 внутри M — «настоящее».
#[test]
fn zero_pair_makes_any_difference_real() {
    let t = Thresholds {
        smooth_shade: Levels::of_eight(0),
        ..Thresholds::default()
    };
    for bits in [Bits::Eight, Bits::Sixteen] {
        let side = plate(bits, 4, 4, |x, _| 10 + u32::from(x == 1));
        let reference = plate(bits, 4, 4, |_, _| 10);
        let results = compare_smooth(&side, &reference, Some(&full(4, 4)), &t);
        let unit = only(&results);
        assert_eq!((unit.real, unit.rounding, unit.smooth[0].smooth), (4, 0, 0));
        assert_eq!(results.verdict(), Verdict::Divergence);
        // Та же разница без маски — округление.
        assert_eq!(only(&compare(&side, &reference, &t)).rounding, 4);
    }
}

/// Прямоугольник со сдвигом на 1 пиксель и полосой +1 — снаружи M; M — там, где растры
/// равны. Классы вне M те же, что у `compare` без маски.
#[test]
fn outside_mask_keeps_old_classes() {
    let reference = plate(Bits::Eight, 30, 20, |x, y| {
        if (5..15).contains(&x) && (5..15).contains(&y) {
            200
        } else if y == 18 {
            40
        } else {
            0
        }
    });
    let side = plate(Bits::Eight, 30, 20, |x, y| {
        if (6..16).contains(&x) && (5..15).contains(&y) {
            200
        } else if y == 18 {
            41
        } else {
            0
        }
    });
    let t = Thresholds::default();
    let plain = compare(&side, &reference, &t);
    let m = mask(30, 20, |x, y| x >= 20 && y < 17);
    let masked = compare_smooth(&side, &reference, Some(&m), &t);
    let (a, b) = (only(&plain), only(&masked));
    assert!(a.shift > 0 && a.rounding > 0);
    assert_eq!(
        (
            a.diff,
            a.rounding,
            a.shift,
            a.shift_plus,
            a.shift_minus,
            a.real
        ),
        (
            b.diff,
            b.rounding,
            b.shift,
            b.shift_plus,
            b.shift_minus,
            b.real
        )
    );
    assert_eq!(
        (&a.biased_groups, a.page_bias, &a.marks, &a.regions),
        (&b.biased_groups, b.page_bias, &b.marks, &b.regions)
    );
    assert_eq!(masked.verdict(), plain.verdict());
    // У маски — только счёт M: разницы в ней нет.
    let stats = &b.smooth[0];
    assert_eq!(
        (stats.mask, stats.smooth, stats.max_delta, stats.at_max),
        (170, 0, 0, 170)
    );
}

/// Систематический +1 внутри M: «плавный цвет», без пометки «систематическое округление»;
/// сдвиг края внутри M (|Δ| не больше порога) — без перекоса групп. Без маски — то и другое
/// есть.
#[test]
fn systematic_difference_inside_mask() {
    let t = Thresholds::default();
    let reference = plate(Bits::Eight, 20, 20, |_, _| 100);
    let side = plate(Bits::Eight, 20, 20, |_, _| 101);
    let plain = compare(&side, &reference, &t);
    assert!(only(&plain).marks.systematic_rounding > 0);
    let masked = compare_smooth(&side, &reference, Some(&full(20, 20)), &t);
    let unit = only(&masked);
    assert_eq!(unit.marks.systematic_rounding, 0);
    assert_eq!((unit.rounding, unit.smooth[0].smooth), (0, 400));
    assert_eq!(masked.verdict(), Verdict::Tolerance);

    // Край со ступенью 10 (не больше T = 13) сдвинут на 1 пиксель вправо по всей высоте:
    // группа одного знака.
    let edge = |shift: u32| move |x: u32, _: u32| if x >= 10 + shift { 10 } else { 0 };
    let reference = plate(Bits::Eight, 20, 20, edge(0));
    let side = plate(Bits::Eight, 20, 20, edge(1));
    let plain = compare(&side, &reference, &t);
    assert!(!only(&plain).biased_groups.is_empty());
    let masked = compare_smooth(&side, &reference, Some(&full(20, 20)), &t);
    let unit = only(&masked);
    assert!(unit.biased_groups.is_empty() && !unit.page_bias);
    assert_eq!((unit.shift, unit.smooth[0].smooth), (0, 20));
    assert_eq!(masked.verdict(), Verdict::Tolerance);
}

/// Маска другого размера, чем растр стороны, — `side.format`; маска — в координатах стороны.
#[test]
fn mask_size_and_coordinates() {
    let t = Thresholds::default();
    let reference = plate(Bits::Eight, 5, 5, |_, _| 0);
    let side = plate(
        Bits::Eight,
        6,
        5,
        |x, y| if (x, y) == (4, 2) { 10 } else { 0 },
    );
    for bad in [full(5, 5), full(6, 4)] {
        let results = compare_smooth(&side, &reference, Some(&bad), &t);
        assert_eq!(results.refusal, Some("side.format"));
        assert_eq!(results.verdict(), Verdict::SideRefusal);
    }
    let mut short = full(6, 5);
    short.sources.pop();
    assert_eq!(
        compare_smooth(&side, &reference, Some(&short), &t).refusal,
        Some("side.format")
    );
    // Сторона шире эталона: пиксель (4, 2) в M стороны — «плавный цвет»; M только в
    // столбце 5 (вне общей части) — как без маски.
    let at = mask(6, 5, |x, y| (x, y) == (4, 2));
    let unit = only(&compare_smooth(&side, &reference, Some(&at), &t)).clone();
    assert_eq!((unit.smooth[0].smooth, unit.real), (1, 0));
    let beyond = mask(6, 5, |x, _| x == 5);
    assert_eq!(
        compare_smooth(&side, &reference, Some(&beyond), &t),
        compare(&side, &reference, &t)
    );
}

/// Пустая маска (ни одного пикселя M) — итог как без маски: 8 и 16 бит, RGB, разные
/// размеры и состав пластин.
#[test]
fn empty_mask_equals_no_mask() {
    let t = Thresholds::default();
    let mut cases = Vec::new();
    for bits in [Bits::Eight, Bits::Sixteen] {
        let a = plate(bits, 9, 7, |x, y| (x * 37 + y * 11) % 200);
        let b = plate(bits, 9, 7, |x, y| (x * 37 + y * 13) % 200);
        cases.push((a.clone(), b.clone()));
        let mut wider = plate(bits, 10, 7, |x, y| (x * 7 + y) % 90);
        let die = Plane {
            name: b"Die".to_vec(),
            ink: wider.plates[0].ink.clone(),
        };
        wider.plates.push(die);
        cases.push((wider, b));
    }
    let rgb = |shift: u8| Rendered {
        width: 4,
        height: 3,
        bits: Bits::Eight,
        plates: Vec::new(),
        rgb: Some(
            [b"R", b"G", b"B"]
                .iter()
                .map(|name| Plane {
                    name: name.to_vec(),
                    ink: Samples::U8((0..12u8).map(|v| v.wrapping_mul(19) ^ shift).collect()),
                })
                .collect(),
        ),
        composite: None,
    };
    cases.push((rgb(0), rgb(3)));
    for (side, reference) in &cases {
        let empty = Smooth::new(side.width, side.height);
        let plain = compare(side, reference, &t);
        assert_eq!(compare_smooth(side, reference, None, &t), plain);
        assert_eq!(compare_smooth(side, reference, Some(&empty), &t), plain);
        assert!(plain.units.iter().all(|u| u.smooth.is_empty()));
    }
}

/// Поля отчёта: пикселей M, «плавного цвета», наибольшая |Δ| в M с «настоящими» и число
/// пикселей на ней, гистограмма от 1 до порога; у RGB |Δ| — наибольшая по каналам.
#[test]
fn stats_fields() {
    let t = Thresholds {
        smooth_shade: Levels::of_eight(5),
        ..Thresholds::default()
    };
    let deltas = [0, 1, 1, 2, 5, 9, 9, 0];
    let reference = plate(Bits::Eight, 8, 1, |_, _| 50);
    let side = plate(Bits::Eight, 8, 1, |x, _| 50 + deltas[x as usize]);
    let results = compare_smooth(&side, &reference, Some(&mask(8, 1, |x, _| x < 7)), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(stats.source, Source::Shade);
    assert_eq!((stats.threshold, stats.mask, stats.smooth), (5, 7, 4));
    assert_eq!((stats.max_delta, stats.at_max), (9, 2));
    // Выше порога 2 из 7 пикселей M — сверх допуска: оба «настоящие».
    assert_eq!((stats.above, stats.over, stats.edge_shift), (2, true, 0));
    assert_eq!(
        stats
            .histogram
            .iter()
            .map(|(d, n)| (*d, *n))
            .collect::<Vec<_>>(),
        [(1, 2), (2, 1), (5, 1)]
    );
    assert_eq!(
        (unit.diff, unit.real, unit.real_maxd, unit.real_comps),
        (6, 2, 9, 1)
    );

    let rgb = |values: [u8; 3]| Rendered {
        width: 1,
        height: 1,
        bits: Bits::Eight,
        plates: Vec::new(),
        rgb: Some(
            values
                .iter()
                .zip([b"R", b"G", b"B"])
                .map(|(&v, name)| Plane {
                    name: name.to_vec(),
                    ink: Samples::U8(vec![v]),
                })
                .collect(),
        ),
        composite: None,
    };
    let results = compare_smooth(
        &rgb([10, 14, 12]),
        &rgb([10, 10, 10]),
        Some(&full(1, 1)),
        &t,
    );
    let stats = &only(&results).smooth[0];
    assert_eq!((stats.max_delta, stats.smooth), (4, 1));
    assert_eq!(stats.histogram.get(&4), Some(&1));
}

/// У стороны без своей маски `render_smooth` = `render` без маски.
#[test]
fn side_without_mask_by_default() {
    use crate::side::{Refusal, Side};
    use crate::{Device, Input, Recipe};
    struct Fixed(Rendered);
    impl Side for Fixed {
        fn name(&self) -> String {
            "fixed".into()
        }
        fn render(&self, _: &Input, _: u32, _: &Recipe) -> Result<Rendered, Refusal> {
            Ok(self.0.clone())
        }
    }
    let raster = plate(Bits::Eight, 2, 2, |x, _| x);
    let side = Fixed(raster.clone());
    let input = Input {
        path: "in.pdf".into(),
        label: None,
        sha256: [0; 32],
        tags: Vec::new(),
    };
    let recipe = Recipe::new(Device::Tiffsep, 72);
    assert_eq!(side.render_smooth(&input, 1, &recipe), Ok((raster, None)));
}

/// Квадрат 100 × 100 в M (10 000 пикселей), фон 100; `hits` одиночных пикселей — +`delta`
/// (через пиксель по строке и по столбцу: соседей-кандидатов нет, решение (А)).
fn scattered(hits: u32, delta: u32) -> (Rendered, Rendered) {
    let reference = plate(Bits::Eight, 100, 100, |_, _| 100);
    let side = plate(Bits::Eight, 100, 100, move |x, y| {
        let hit = x % 2 == 0 && y % 2 == 0 && (y / 2) * 50 + x / 2 < hits;
        100 + if hit { delta } else { 0 }
    });
    (side, reference)
}

/// Допуск (Б): одиночных выше порога не больше 1 пикселя на 10 000 пикселей M — «плавный
/// цвет», больше (`count · 10 000 > N_M`) — все такие пиксели «настоящие».
#[test]
fn tolerance_one_per_ten_thousand() {
    let t = Thresholds::default();
    assert_eq!(t.smooth_per(Source::Shade), SMOOTH_SHADE_PER);
    let delta = SMOOTH_SHADE + 7;
    for (hits, verdict) in [(1, Verdict::Tolerance), (2, Verdict::Divergence)] {
        let (side, reference) = scattered(hits, delta);
        let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.mask, stats.above, stats.spots),
            (10_000, u64::from(hits), 0)
        );
        assert_eq!(stats.over, hits == 2);
        assert_eq!(unit.real, if hits == 2 { 2 } else { 0 });
        assert_eq!(results.verdict(), verdict, "{hits}");
    }
    // M на пиксель меньше 10 000: один пиксель выше порога — уже сверх допуска.
    let (side, reference) = scattered(1, delta);
    let m = mask(100, 100, |x, y| (x, y) != (99, 99));
    let results = compare_smooth(&side, &reference, Some(&m), &t);
    assert_eq!(
        (only(&results).smooth[0].mask, only(&results).real),
        (9_999, 1)
    );
    assert_eq!(results.verdict(), Verdict::Divergence);
    // Без допуска (0) — любой пиксель выше порога «настоящий».
    let strict = Thresholds {
        smooth_shade_per: 0,
        ..Thresholds::default()
    };
    let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &strict);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// Порог и допуск — решение Ильи 2026-11-28, вариант (Б): «порог 13 … и допуск: не больше
/// 1 пикселя выше порога на 10 000 пикселей шейдинга, иначе ошибка».
#[test]
fn decision_b_numbers() {
    let t = Thresholds::default();
    assert_eq!((SMOOTH_SHADE, SMOOTH_SHADE_PER), (13, 10_000));
    assert_eq!(t.smooth(Source::Patch), t.smooth(Source::Shade));
    assert_eq!(t.smooth_per(Source::Patch), t.smooth_per(Source::Shade));
}

/// Ошибка цвета 20 уровней на 1 % пикселей M — «расхождение»; при прежнем пороге 188 без
/// допуска она не ловилась бы.
#[test]
fn color_error_on_one_percent_is_caught() {
    let (side, reference) = scattered(100, 20);
    let results = compare_smooth(
        &side,
        &reference,
        Some(&full(100, 100)),
        &Thresholds::default(),
    );
    assert_eq!(only(&results).smooth[0].above, 100);
    assert_eq!(results.verdict(), Verdict::Divergence);
    let old = Thresholds {
        smooth_shade: Levels::of_eight(188),
        ..Thresholds::default()
    };
    let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &old);
    assert_eq!(results.verdict(), Verdict::Tolerance);
}

/// Квадрат 20 × 20 краски `ink(x, y)` в растре 40 × 40 с левого края `x0`, сверху `y = 10`.
fn square(x0: u32, ink: impl Fn(u32, u32) -> u32) -> Rendered {
    plate(Bits::Eight, 40, 40, move |x, y| {
        if (x0..x0 + 20).contains(&x) && (10..30).contains(&y) {
            ink(x - x0, y - 10)
        } else {
            0
        }
    })
}

fn square_mask(x0: u32, source: Source) -> Smooth {
    let mut m = Smooth::new(40, 40);
    for y in 10..30 {
        for x in x0..x0 + 20 {
            m.set(x, y, Some(source));
        }
    }
    m
}

/// Край M патчей (решение 2026-11-28, (1)): покрытие сдвинуто на 1 пиксель — «сдвиг на
/// краю», без знакового теста; у шейдинга без края (типы 1, 4, 5) — прежняя проверка.
#[test]
fn patch_edge_is_shift_without_sign_test() {
    let t = Thresholds::default();
    let (side, reference) = (square(10, |_, _| 200), square(11, |_, _| 200));
    let patch = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Patch)), &t);
    let unit = only(&patch);
    // Столбец x = 10 — только у стороны (в M), x = 30 — только у эталона (рядом с M).
    assert_eq!(unit.smooth[0].edge_shift, 40);
    assert_eq!((unit.shift, unit.real, unit.smooth[0].above), (0, 0, 0));
    assert!(unit.biased_groups.is_empty() && !unit.page_bias);
    assert_eq!(patch.verdict(), Verdict::Tolerance);
    let shade = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Shade)), &t);
    let unit = only(&shade);
    assert_eq!(unit.smooth[0].edge_shift, 0);
    assert!(unit.real > 0 && !unit.biased_groups.is_empty());
    assert_eq!(shade.verdict(), Verdict::Divergence);
}

/// Сдвиг всей сетки на 1 пиксель внутри M патчей — «расхождение»: край M — «сдвиг», а
/// границы патчей в глубине M — выше порога сверх допуска.
#[test]
fn deep_shift_inside_patch_mask_is_error() {
    let t = Thresholds::default();
    // Четыре патча сплошного цвета 10 × 10.
    let mesh = |x: u32, y: u32| [[40, 120], [200, 80]][(y / 10) as usize][(x / 10) as usize];
    let (side, reference) = (square(10, mesh), square(11, mesh));
    let results = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Patch)), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert!(stats.edge_shift > 0);
    assert!(stats.over && stats.above > 0, "{stats:?}");
    assert_eq!(unit.real, stats.above);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// «Плавный сдвиг» на краю M патчей: сторона закрасила лишний столбец цветом, который
/// отличается от соседа эталона на 10 (не больше T = 13), — объяснён, «совпал с
/// допуском»; на 40 (больше T, близкого соседа нет) — «расхождение».
#[test]
fn patch_edge_smooth_shift_needs_close_neighbour() {
    let t = Thresholds::default();
    // Эталон — квадрат с x = 11 до 29: у стороны (с x = 10) лишний столбец слева.
    let reference = plate(Bits::Eight, 40, 40, |x, y| {
        if (11..30).contains(&x) && (10..30).contains(&y) {
            200
        } else {
            0
        }
    });
    for (edge, verdict) in [(210, Verdict::Tolerance), (240, Verdict::Divergence)] {
        let side = square(10, move |x, _| if x == 0 { edge } else { 200 });
        let results = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Patch)), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        if verdict == Verdict::Tolerance {
            assert_eq!((stats.edge_smooth, stats.above, unit.real), (20, 0, 0));
        } else {
            assert_eq!(stats.edge_smooth, 0);
            assert!(stats.over && stats.above == 20, "{stats:?}");
        }
        assert_eq!(results.verdict(), verdict, "{edge}");
    }
}

/// Растр `n × n`, квадрат с отступом 2: пиксели с `Some(краска)` закрашены и входят в M
/// источника `source`, остальные — 0 и вне M.
fn drawn(n: u32, source: Source, ink: impl Fn(u32, u32) -> Option<u32>) -> (Rendered, Smooth) {
    let inside = |x: u32, y: u32| (2..n - 2).contains(&x) && (2..n - 2).contains(&y);
    let value = |x: u32, y: u32| if inside(x, y) { ink(x, y) } else { None };
    let raster = plate(Bits::Eight, n, n, |x, y| value(x, y).unwrap_or(0));
    let mut m = Smooth::new(n, n);
    for y in 0..n {
        for x in 0..n {
            if value(x, y).is_some() {
                m.set(x, y, Some(source));
            }
        }
    }
    (raster, m)
}

/// Квадрат цвета 200 целиком.
fn full_square(n: u32) -> Rendered {
    drawn(n, Source::Patch, |_, _| Some(200)).0
}

/// «Трещина» стороны (решения координатора 2026-11-28): одна трещина в 1 пиксель на M от
/// 10 000 пикселей — «совпал с допуском» со счётом; две одиночные трещины на M 10 199 —
/// сверх доли, «расхождение»; у `Shade` трещины нет — «расхождение»; щель в 2 пикселя —
/// «расхождение».
#[test]
fn crack_one_pixel_only() {
    let t = Thresholds::default();
    let whole = full_square(105);
    let hole = |x: u32, y: u32| (x, y) == (50, 50);
    let (side, m) = drawn(105, Source::Patch, |x, y| (!hole(x, y)).then_some(200));
    let results = compare_smooth(&side, &whole, Some(&m), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(
        (stats.mask, stats.edge_crack, stats.over, unit.real),
        (10_200, 1, false, 0)
    );
    assert_eq!(results.verdict(), Verdict::Tolerance);
    // Вторая трещина в 2 пикселях от первой: не соседи, но трещины — в доле.
    let holes = |x: u32, y: u32| (x, y) == (50, 50) || (x, y) == (52, 50);
    let (two, m2) = drawn(105, Source::Patch, |x, y| (!holes(x, y)).then_some(200));
    let results = compare_smooth(&two, &whole, Some(&m2), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(
        (
            stats.mask,
            stats.edge_crack,
            stats.spots,
            stats.over,
            unit.real
        ),
        (10_199, 2, 0, true, 2)
    );
    assert_eq!(results.verdict(), Verdict::Divergence);
    let (side, m) = drawn(105, Source::Shade, |x, y| (!hole(x, y)).then_some(200));
    let results = compare_smooth(&side, &whole, Some(&m), &t);
    assert_eq!(
        (only(&results).smooth[0].edge_crack, only(&results).real),
        (0, 1)
    );
    assert_eq!(results.verdict(), Verdict::Divergence);
    // Щель в 2 пикселя (столбцы 50 и 51, строки 40…59).
    let gap = |x: u32, y: u32| (50..52).contains(&x) && (40..60).contains(&y);
    let (side, m) = drawn(105, Source::Patch, |x, y| (!gap(x, y)).then_some(200));
    let results = compare_smooth(&side, &whole, Some(&m), &t);
    assert!(only(&results).real > 0);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// Шахматка у стороны: каждый второй пиксель не закрашен — по виду «трещины», но их больше
/// допуска: «расхождение».
#[test]
fn checkerboard_on_side_is_error() {
    let (side, m) = drawn(44, Source::Patch, |x, y| ((x + y) % 2 == 0).then_some(200));
    let results = compare_smooth(&side, &full_square(44), Some(&m), &Thresholds::default());
    let unit = only(&results);
    assert!(unit.smooth[0].over && unit.real > 0, "{:?}", unit.smooth[0]);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// Волосяная линия эталона в 1 пиксель через патч, которую сторона не нарисовала, — «выше
/// порога», не «трещина»: «расхождение».
#[test]
fn reference_hairline_missed_by_side_is_error() {
    let (side, m) = drawn(44, Source::Patch, |_, _| Some(200));
    let (reference, _) = drawn(44, Source::Patch, |x, _| {
        Some(if x == 22 { 0 } else { 200 })
    });
    let results = compare_smooth(&side, &reference, Some(&m), &Thresholds::default());
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(stats.edge_crack, 0);
    assert!(stats.above > 0 && stats.over, "{stats:?}");
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// Пропущенный стороной узкий патч шириной 1 пиксель (у эталона — столбец цвета 205 через
/// весь квадрат): «трещины» сверх допуска — «расхождение».
#[test]
fn missed_narrow_patch_is_error() {
    let (side, m) = drawn(44, Source::Patch, |x, _| (x != 22).then_some(200));
    let (reference, _) = drawn(44, Source::Patch, |x, _| {
        Some(if x == 22 { 205 } else { 200 })
    });
    let results = compare_smooth(&side, &reference, Some(&m), &Thresholds::default());
    let unit = only(&results);
    assert!(unit.smooth[0].edge_crack > 0 && unit.smooth[0].over);
    assert!(unit.real > 0);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

// ---------- пятна: до 2 пикселей в допуске (решения Ильи 2026-11-29, (А) и (1)) ----------

/// Сторона растра [`speckled`].
const SPECKLED: u32 = 204;

/// Сторона и M для правила пятен: растр 204 × 204, M источника `source` — квадрат 200 × 200
/// (40 000 пикселей: до 4 кандидатов — в пределах доли), цвет 100; пиксели `hit` — 160
/// (выше порога), пиксели `hole` не закрашены и вне M.
fn speckled(
    source: Source,
    hit: impl Fn(u32, u32) -> bool,
    hole: impl Fn(u32, u32) -> bool,
) -> (Rendered, Smooth) {
    drawn(SPECKLED, source, |x, y| {
        (!hole(x, y)).then_some(if hit(x, y) { 160 } else { 100 })
    })
}

/// Эталон для [`speckled`]: квадрат цвета 100 целиком.
fn plain_square() -> Rendered {
    drawn(SPECKLED, Source::Shade, |_, _| Some(100)).0
}

/// Шейдинг с пикселями выше порога в `points` против [`plain_square`].
fn hits(points: &[(u32, u32)]) -> UnitResults {
    let points = points.to_vec();
    let (side, m) = speckled(
        Source::Shade,
        move |x, y| points.contains(&(x, y)),
        |_, _| false,
    );
    compare_smooth(&side, &plain_square(), Some(&m), &Thresholds::default())
}

/// Граница пятна — решение Ильи 2026-11-29, вариант (1): до 2 пикселей в допуске.
#[test]
fn decision_spot_numbers() {
    let t = Thresholds::default();
    assert_eq!(SMOOTH_SHADE_SPOT, 2);
    assert_eq!(t.smooth_spot(Source::Shade), SMOOTH_SHADE_SPOT);
    assert_eq!(t.smooth_spot(Source::Patch), SMOOTH_SHADE_SPOT);
}

/// Одиночные пиксели выше порога в пределах доли — «совпал с допуском»: три кандидата через
/// пиксель друг от друга (расстояние Чебышёва 2) — не соседи, пятен нет (наибольшее
/// связное множество — 1 пиксель).
#[test]
fn single_pixels_within_share_are_tolerance() {
    for points in [
        [(50, 50), (52, 50), (54, 50)],
        [(50, 50), (52, 52), (54, 54)],
        [(50, 50), (50, 52), (52, 52)],
    ] {
        let results = hits(&points);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (
                stats.mask,
                stats.above,
                stats.spots,
                stats.spot_max,
                stats.over
            ),
            (40_000, 3, 0, 1, false),
            "{points:?}"
        );
        assert_eq!(unit.real, 0);
        assert_eq!(results.verdict(), Verdict::Tolerance, "{points:?}");
    }
}

/// Пятно из 2 пикселей выше порога — по стороне и по диагонали — в допуске: «совпал с
/// допуском» (решение (1)).
#[test]
fn spot_of_two_is_tolerance() {
    for other in [(51, 50), (50, 51), (51, 51), (49, 51)] {
        let results = hits(&[(50, 50), other]);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.above, stats.spots, stats.spot_max, stats.over),
            (2, 1, 2, false),
            "{other:?}"
        );
        assert_eq!(unit.real, 0);
        assert_eq!(results.verdict(), Verdict::Tolerance, "{other:?}");
    }
}

/// Пятно из 3 пикселей выше порога — линией, углом «Г», по диагонали — «расхождение», хотя
/// по доле три пикселя на 40 000 прошли бы.
#[test]
fn spot_of_three_is_error() {
    for points in [
        [(50, 50), (51, 50), (52, 50)],
        [(50, 50), (51, 50), (50, 51)],
        [(50, 50), (51, 51), (52, 52)],
    ] {
        let results = hits(&points);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.above, stats.spots, stats.spot_max, stats.over),
            (3, 1, 3, true),
            "{points:?}"
        );
        assert_eq!(unit.real, 3);
        assert_eq!(results.verdict(), Verdict::Divergence, "{points:?}");
    }
}

/// Доля — по всем кандидатам в допуске, одиночным и парам: две пары на 40 000 (4 пикселя)
/// — «совпал с допуском», две пары и одиночный (5 пикселей) — «расхождение».
#[test]
fn pairs_count_in_share() {
    let pairs = [(50, 50), (51, 50), (60, 60), (60, 61)];
    let results = hits(&pairs);
    let stats = &only(&results).smooth[0];
    assert_eq!(
        (stats.above, stats.spots, stats.spot_max, stats.over),
        (4, 2, 2, false)
    );
    assert_eq!(results.verdict(), Verdict::Tolerance);
    let mut more = pairs.to_vec();
    more.push((70, 70));
    let results = hits(&more);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    // Доля превышена до поиска пятен: итог решён, пятна не искались (0).
    assert_eq!(
        (stats.above, stats.spots, stats.spot_max, stats.over),
        (5, 0, 0, true)
    );
    assert_eq!(unit.real, 5);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// Трещина (щель в 1 пиксель) длиной 1 и 2 пикселя — «совпал с допуском»; длиной 3 —
/// пятно больше границы: «расхождение».
#[test]
fn crack_two_pixels_long_is_tolerance() {
    let reference = plain_square();
    let t = Thresholds::default();
    for long in 1..=3u32 {
        let hole = move |x: u32, y: u32| x == 50 && (50..50 + long).contains(&y);
        let (side, m) = speckled(Source::Patch, |_, _| false, hole);
        let results = compare_smooth(&side, &reference, Some(&m), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        let (spots, spot_max) = if long >= 2 { (1, long) } else { (0, 1) };
        assert_eq!(
            (stats.edge_crack, stats.above, stats.spots, stats.spot_max),
            (u64::from(long), 0, spots, u64::from(spot_max)),
            "{long}"
        );
        let error = long == 3;
        assert_eq!(
            (stats.over, unit.real),
            (error, if error { 3 } else { 0 }),
            "{long}"
        );
        let verdict = if error {
            Verdict::Divergence
        } else {
            Verdict::Tolerance
        };
        assert_eq!(results.verdict(), verdict, "{long}");
    }
}

/// «Трещина» и касающийся её пиксель выше порога — одно пятно: из 2 пикселей — «совпал с
/// допуском», с ещё одним пикселем выше порога рядом (3) — «расхождение».
#[test]
fn above_touching_crack_is_one_spot() {
    let hole = |x, y| (x, y) == (50, 50);
    for (hit, size) in [(51, 2), (52, 3)] {
        let (side, m) = speckled(
            Source::Patch,
            move |x, y| y == 50 && (51..=hit).contains(&x),
            hole,
        );
        let results = compare_smooth(&side, &plain_square(), Some(&m), &Thresholds::default());
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.above, stats.edge_crack, stats.spots, stats.spot_max),
            (size - 1, 1, 1, size),
            "{size}"
        );
        let error = size == 3;
        assert_eq!(
            (stats.over, unit.real),
            (error, if error { size } else { 0 }),
            "{size}"
        );
        let verdict = if error {
            Verdict::Divergence
        } else {
            Verdict::Tolerance
        };
        assert_eq!(results.verdict(), verdict, "{size}");
    }
}

/// Кандидат у края M с соседями вне M — одиночный: соседи вне маски («настоящие» своим
/// классом) и сосед-кандидат другого источника кандидата в пятно больше границы не
/// превращают.
#[test]
fn candidate_at_mask_edge_with_outside_neighbour_is_single() {
    let t = Thresholds::default();
    // Кандидат (2, 50) на левом краю M; слева от него (1, 50) и (1, 51) вне M: у эталона
    // там 90, у стороны 0 — «настоящие» вне M.
    let (side, m) = speckled(Source::Shade, |x, y| (x, y) == (2, 50), |_, _| false);
    let mut reference = plain_square();
    if let Samples::U8(v) = &mut reference.plates[0].ink {
        for y in [50, 51] {
            v[(y * SPECKLED + 1) as usize] = 90;
        }
    }
    let results = compare_smooth(&side, &reference, Some(&m), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(
        (stats.above, stats.spots, stats.spot_max, stats.over),
        (1, 0, 1, false)
    );
    assert_eq!(unit.real, 2, "настоящие — только пиксели вне M");

    // Левая половина M — шейдинг, правая — патчи (по 20 000 пикселей); пара шейдинга
    // (100, 50), (101, 50) и кандидат патчей (102, 50) — соседи, но разных источников:
    // пара в допуске, кандидат патчей одиночный, «совпал с допуском».
    let (side, _) = speckled(
        Source::Shade,
        |x, y| y == 50 && (100..103).contains(&x),
        |_, _| false,
    );
    let mut m = Smooth::new(SPECKLED, SPECKLED);
    for y in 2..SPECKLED - 2 {
        for x in 2..SPECKLED - 2 {
            m.set(
                x,
                y,
                Some(if x < 102 {
                    Source::Shade
                } else {
                    Source::Patch
                }),
            );
        }
    }
    let results = compare_smooth(&side, &plain_square(), Some(&m), &t);
    let unit = only(&results);
    let got: Vec<_> = unit
        .smooth
        .iter()
        .map(|s| (s.source, s.mask, s.above, s.spot_max, s.over))
        .collect();
    assert_eq!(
        got,
        [
            (Source::Shade, 20_000, 2, 2, false),
            (Source::Patch, 20_000, 1, 1, false)
        ]
    );
    assert_eq!(results.verdict(), Verdict::Tolerance);
}

/// Граница пятна 0 — ни одного кандидата: одиночный пиксель выше порога в пределах доли —
/// «расхождение»; при границе 1 — «совпал с допуском».
#[test]
fn spot_limit_zero_rejects_any_candidate() {
    let (side, m) = speckled(Source::Shade, |x, y| (x, y) == (50, 50), |_, _| false);
    for (spot, verdict) in [(0, Verdict::Divergence), (1, Verdict::Tolerance)] {
        let t = Thresholds {
            smooth_shade_spot: spot,
            ..Thresholds::default()
        };
        let results = compare_smooth(&side, &plain_square(), Some(&m), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!((stats.above, stats.spot_max), (1, 1), "{spot}");
        assert_eq!(stats.over, verdict == Verdict::Divergence, "{spot}");
        assert_eq!(unit.real, u64::from(stats.over), "{spot}");
        assert_eq!(results.verdict(), verdict, "{spot}");
    }
}

/// Пятна при 16 битах — то же правило: диагональная пара — «совпал с допуском»,
/// диагональная тройка — «расхождение».
#[test]
fn diagonal_spots_sixteen_bits() {
    let n = SPECKLED;
    let reference = plate(Bits::Sixteen, n, n, |_, _| 100 * 257);
    let m = mask(n, n, |x, y| {
        (2..n - 2).contains(&x) && (2..n - 2).contains(&y)
    });
    for (size, verdict) in [(2, Verdict::Tolerance), (3, Verdict::Divergence)] {
        let side = plate(Bits::Sixteen, n, n, |x, y| {
            let hit = x == y && (50..50 + size).contains(&x);
            if hit { 160 * 257 } else { 100 * 257 }
        });
        let results = compare_smooth(&side, &reference, Some(&m), &Thresholds::default());
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.mask, stats.above, stats.spots, stats.spot_max),
            (40_000, u64::from(size), 1, u64::from(size)),
            "{size}"
        );
        assert_eq!(results.verdict(), verdict, "{size}");
    }
}

/// Пиксели на конце строки (x = W − 1) и в начале следующей (x = 0) — не соседи: пара через
/// перенос строки — не пятно; с соседом слева у первого — пара и одиночный, «совпал с
/// допуском».
#[test]
fn pair_across_row_wrap_is_not_a_spot() {
    // M 30 000 пикселей: до 3 кандидатов — в пределах доли.
    let (w, h) = (300, 100);
    let reference = plate(Bits::Eight, w, h, |_, _| 100);
    for (points, spot_max) in [
        (vec![(299, 10), (0, 11)], 1),
        (vec![(298, 10), (299, 10), (0, 11)], 2),
    ] {
        let side = plate(Bits::Eight, w, h, |x, y| {
            if points.contains(&(x, y)) { 160 } else { 100 }
        });
        let results = compare_smooth(&side, &reference, Some(&full(w, h)), &Thresholds::default());
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.mask, stats.spots, stats.spot_max, stats.over),
            (30_000, u64::from(spot_max == 2), spot_max, false),
            "{points:?}"
        );
        assert_eq!(results.verdict(), Verdict::Tolerance, "{points:?}");
    }
}

/// Источник «интерполяция» (бриф S1-17, Р14): свой порог пары [`INTERPOLATE`] — у 8 бит
/// 0, у 16 бит 2; |Δ| = T — «плавный цвет», T + 1 — «настоящее»; допуска нет: один
/// пиксель выше порога на 10 000 пикселей M — уже «настоящее». Порог шейдингов не
/// меняется.
#[test]
fn interpolate_threshold_without_tolerance() {
    let t = Thresholds::default();
    assert_eq!(t.smooth(Source::Interpolate), INTERPOLATE);
    assert_eq!(t.smooth(Source::Shade), Levels::of_eight(SMOOTH_SHADE));
    assert_eq!(t.smooth_per(Source::Interpolate), 0);
    assert_eq!(
        (Source::Interpolate.code(), Source::Interpolate.russian()),
        ("interpolate", "интерполяция")
    );
    assert!(!Source::Interpolate.edge());
    let interpolated = |w: u32, h: u32| {
        let mut m = Smooth::new(w, h);
        for y in 0..h {
            for x in 0..w {
                m.set(x, y, Some(Source::Interpolate));
            }
        }
        m
    };
    for (bits, limit) in [(Bits::Eight, 0), (Bits::Sixteen, 2)] {
        for (delta, real) in [(limit, 0), (limit + 1, 1)] {
            if delta == 0 {
                continue;
            }
            let side = plate(bits, 5, 5, |x, y| {
                20 + if (x, y) == (2, 2) { delta } else { 0 }
            });
            let reference = plate(bits, 5, 5, |_, _| 20);
            let results = compare_smooth(&side, &reference, Some(&interpolated(5, 5)), &t);
            let unit = only(&results);
            assert_eq!(unit.smooth[0].source, Source::Interpolate);
            assert_eq!(unit.smooth[0].threshold, limit, "{bits:?}");
            assert_eq!(
                (unit.smooth[0].smooth, unit.real),
                (1 - real, real),
                "{bits:?}"
            );
        }
        // Допуска нет: 1 пиксель выше порога на 10 000 пикселей M — «настоящее».
        let side = plate(bits, 100, 100, |x, y| {
            20 + if (x, y) == (50, 50) { limit + 1 } else { 0 }
        });
        let reference = plate(bits, 100, 100, |_, _| 20);
        let results = compare_smooth(&side, &reference, Some(&interpolated(100, 100)), &t);
        assert_eq!(only(&results).real, 1, "{bits:?}");
        assert_eq!(results.verdict(), Verdict::Divergence);
        // У шейдинга тот же пиксель (выше его порога) в допуске (Б).
        let side = plate(bits, 100, 100, |x, y| {
            20 + if (x, y) == (50, 50) {
                t.smooth_shade.at(bits) + 1
            } else {
                0
            }
        });
        let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &t);
        assert_eq!(only(&results).real, 0, "{bits:?}");
    }
}

/// Композит (S1-16) получает ту же маску, что пластины (промежуточное ревью диффа,
/// п. 6): разница на T внутри M у композита — «плавный цвет», вне M — «настоящее».
#[test]
fn composite_uses_side_mask() {
    let (w, h) = (8u32, 4u32);
    let with_composite = |base: u8| {
        let mut r = plate(Bits::Eight, w, h, |_, _| 100);
        r.composite = Some(crate::Composite {
            width: w,
            height: h,
            cmyk: (0..w * h).flat_map(|_| [base, 0, 0, 0]).collect(),
            colors: Vec::new(),
        });
        r
    };
    let side = with_composite(110);
    let reference = with_composite(100);
    let t = Thresholds::default();
    let unit = |m: &Smooth| {
        let results = compare_smooth(&side, &reference, Some(m), &t);
        results
            .units
            .into_iter()
            .find(|u| u.name == b"CMYK")
            .expect("единица композита")
    };
    let inside = unit(&full(w, h));
    assert_eq!(inside.real, 0, "{inside:?}");
    let outside = unit(&mask(w, h, |_, _| false));
    assert!(outside.real > 0, "{outside:?}");
}
