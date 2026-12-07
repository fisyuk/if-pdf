//! A2: классы без gs. Растры собираются в тесте.
use super::*;

fn plane8(name: &str, w: u32, h: u32, ink: impl Fn(u32, u32) -> u8) -> Plane {
    let mut values = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            values.push(ink(x, y));
        }
    }
    Plane {
        name: name.as_bytes().to_vec(),
        ink: Samples::U8(values),
    }
}

fn plane16(name: &str, w: u32, h: u32, ink: impl Fn(u32, u32) -> u16) -> Plane {
    let mut values = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            values.push(ink(x, y));
        }
    }
    Plane {
        name: name.as_bytes().to_vec(),
        ink: Samples::U16(values),
    }
}

fn plates(w: u32, h: u32, bits: Bits, plates: Vec<Plane>) -> Rendered {
    Rendered {
        width: w,
        height: h,
        bits,
        plates,
        rgb: None,
        composite: None,
    }
}

fn black(w: u32, h: u32, ink: impl Fn(u32, u32) -> u8) -> Rendered {
    plates(w, h, Bits::Eight, vec![plane8("Black", w, h, ink)])
}

fn run(side: &Rendered, reference: &Rendered) -> UnitResults {
    compare(side, reference, &Thresholds::default())
}

fn only(results: &UnitResults) -> &UnitResult {
    assert_eq!(results.units.len(), 1);
    &results.units[0]
}

/// Пороги равны строке DECISIONS 2026-11-27: «Пороги классов разницы с Ghostscript —
/// стартовые, по `docs/research/20_render_like_ghostscript.md` §7: размер страницы —
/// 0 пикселей (иначе ошибка); округление цвета ±1 уровень из 255; сдвиг края — радиус
/// 1 пиксель, в обе стороны; знаковый тест — группа от 13 пикселей, ошибка при перекосе
/// больше 3√n + 2; систематическое округление — пометка при области от 64 пикселей
/// одного знака; сумма краски по пластине — пометка при расхождении больше 0,1 %; …».
/// Пометка «рассеянный перекос» — окрестность 5×5 (решение координатора 5); счётчик
/// 16 бит — 1 < |Δ| ≤ 257 (решение 7).
#[test]
fn default_thresholds_follow_decisions() {
    let t = Thresholds::default();
    assert_eq!(t.size, 0);
    assert_eq!(t.rounding, 1);
    assert_eq!(t.shift_radius, 1);
    assert_eq!(t.sign_group, 13);
    assert_eq!((t.sign_k, t.sign_c), (3.0, 2.0));
    assert_eq!(t.rounding_region, 64);
    assert_eq!(t.ink, 0.001);
    assert_eq!(t.scatter_radius, 2);
    assert_eq!(t.wide16, 257);
}

#[test]
fn rounding_limit_eight_and_sixteen_bits() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        for (delta, verdict) in [(1, Verdict::Tolerance), (2, Verdict::Divergence)] {
            let base = 1000u16;
            let make = |extra: u16| match bits {
                Bits::Eight => black(5, 5, |x, y| {
                    if (x, y) == (2, 2) {
                        100 + extra as u8
                    } else {
                        100
                    }
                }),
                Bits::Sixteen => plates(
                    5,
                    5,
                    Bits::Sixteen,
                    vec![plane16("Black", 5, 5, |x, y| {
                        if (x, y) == (2, 2) { base + extra } else { base }
                    })],
                ),
            };
            let results = run(&make(delta), &make(0));
            let unit = only(&results);
            assert_eq!(unit.diff, 1);
            assert_eq!(unit.rounding, u64::from(delta == 1), "{bits:?} {delta}");
            assert_eq!(unit.real, u64::from(delta == 2));
            assert_eq!(results.verdict(), verdict, "{bits:?} {delta}");
        }
    }
}

#[test]
fn shift_needs_both_directions() {
    let row = |values: [u8; 3]| black(3, 1, move |x, _| values[x as usize]);
    // A в соседях B и B в соседях A — сдвиг.
    let both = run(&row([50, 10, 90]), &row([10, 50, 90]));
    assert_eq!((only(&both).shift, only(&both).real), (2, 0));
    // A есть среди соседей B, а B (10) среди соседей A нет — настоящее.
    let one = run(&row([50, 50, 90]), &row([10, 50, 90]));
    assert_eq!((only(&one).shift, only(&one).real), (0, 1));
    assert_eq!(one.verdict(), Verdict::Divergence);
}

/// Вертикальная линия краски 255 шириной `wide` с колонки `x`, высотой `len` с `y = 10`.
fn line(w: u32, x: u32, wide: u32, len: u32) -> Rendered {
    black(w, w, move |px, py| {
        if px >= x && px < x + wide && (10..10 + len).contains(&py) {
            255
        } else {
            0
        }
    })
}

#[test]
fn sign_group_thirteen_and_twelve() {
    // З7: линия 2 px против 1 px длиной 13 — ловится (13 > 3√13 + 2 = 12,8);
    // длиной 12 — группы нет, по пластине 12 < 12,4.
    let thirteen = run(&line(80, 20, 2, 13), &line(80, 20, 1, 13));
    let unit = only(&thirteen);
    assert_eq!((unit.shift_plus, unit.shift_minus), (13, 0));
    assert_eq!(
        unit.biased_groups,
        [Group {
            size: 13,
            plus: 13,
            minus: 0
        }]
    );
    assert!(unit.page_bias);
    assert_eq!(thirteen.verdict(), Verdict::Divergence);

    let twelve = run(&line(80, 20, 2, 12), &line(80, 20, 1, 12));
    let unit = only(&twelve);
    assert_eq!((unit.shift_plus, unit.shift_minus), (12, 0));
    assert!(unit.biased_groups.is_empty());
    assert!(!unit.page_bias);
    assert_eq!(twelve.verdict(), Verdict::Tolerance);
}

#[test]
fn rounding_region_sixty_four_and_sixty_three() {
    let area = |w: u32, h: u32| black(20, 20, move |x, y| if x < w && y < h { 128 } else { 0 });
    let reference =
        |w: u32, h: u32| black(20, 20, move |x, y| if x < w && y < h { 127 } else { 0 });
    let big = run(&area(8, 8), &reference(8, 8));
    assert_eq!(only(&big).rounding, 64);
    assert_eq!(only(&big).marks.systematic_rounding, 1);
    let small = run(&area(9, 7), &reference(9, 7));
    assert_eq!(only(&small).rounding, 63);
    assert_eq!(only(&small).marks.systematic_rounding, 0);
    assert_eq!(big.verdict(), Verdict::Tolerance);
    // Области разных знаков не сливаются: 32 плюса и 32 минуса — не 64.
    let mixed_side = black(20, 20, |x, y| match (x < 8, y < 4, y < 8) {
        (true, true, _) => 128,
        (true, false, true) => 126,
        _ => 0,
    });
    let mixed_ref = black(20, 20, |x, y| if x < 8 && y < 8 { 127 } else { 0 });
    let mixed = run(&mixed_side, &mixed_ref);
    assert_eq!(only(&mixed).rounding, 64);
    assert_eq!(only(&mixed).marks.systematic_rounding, 0);
}

#[test]
fn ink_mark_at_one_tenth_percent() {
    // ΣB = 1000 · 100 = 100 000; +100 — ровно 0,1 %, +101 — больше.
    let reference = black(40, 25, |_, _| 100);
    let side = |extra: u32| {
        black(
            40,
            25,
            move |x, y| if y * 40 + x < extra { 101 } else { 100 },
        )
    };
    let at = run(&side(100), &reference);
    assert_eq!((only(&at).ink_ours, only(&at).ink_ref), (100_100, 100_000));
    assert!(!only(&at).marks.ink);
    let above = run(&side(101), &reference);
    assert!(only(&above).marks.ink);
}

#[test]
fn size_composition_tie_and_bits() {
    // Размер: общая часть равна, но страница — расхождение.
    let small = black(10, 10, |x, _| x as u8);
    let tall = black(10, 11, |x, _| x as u8);
    let size = run(&small, &tall);
    assert!(!size.size_equal);
    assert_eq!((size.width, size.height), (10, 10));
    assert_eq!(only(&size).diff, 0);
    assert_eq!(size.verdict(), Verdict::Divergence);

    // Состав: лишняя пустая плашка у стороны.
    let mut extra = small.clone();
    extra.plates.push(plane8("Die", 10, 10, |_, _| 0));
    let composition = run(&extra, &small);
    assert!(!composition.plates_equal);
    assert_eq!(composition.units[1].presence, Presence::SideOnly);
    assert_eq!(composition.units[1].diff, 0);
    assert_eq!(composition.verdict(), Verdict::Divergence);
    // Плашка только у эталона: сторона пустая того же размера.
    let mut die = small.clone();
    die.plates.push(plane8("Die", 10, 10, |x, y| {
        if x == 3 && y == 3 { 200 } else { 0 }
    }));
    let missing = run(&small, &die);
    assert_eq!(missing.units[1].presence, Presence::ReferenceOnly);
    assert_eq!(missing.units[1].real, 1);

    // Ничья у кортежа RGB идёт в «−».
    let rgb = |pixels: [[u8; 3]; 3]| Rendered {
        width: 3,
        height: 1,
        bits: Bits::Eight,
        plates: Vec::new(),
        rgb: Some(
            ["R", "G", "B"]
                .iter()
                .enumerate()
                .map(|(c, name)| plane8(name, 3, 1, |x, _| pixels[x as usize][c]))
                .collect(),
        ),
        composite: None,
    };
    let p = [10, 20, 30];
    let q = [20, 10, 30];
    let tie = run(&rgb([q, p, [0, 0, 0]]), &rgb([p, q, [0, 0, 0]]));
    let unit = only(&tie);
    assert_eq!(unit.name, b"RGB");
    assert_eq!((unit.shift_plus, unit.shift_minus), (0, 2));
    assert_eq!(unit.hash_side.len(), 3);

    // Разрядность стороны не равна эталону — отказ `side.bits`.
    let wide = plates(
        10,
        10,
        Bits::Sixteen,
        vec![plane16("Black", 10, 10, |_, _| 0)],
    );
    let bits = run(&small, &wide);
    assert_eq!(bits.refusal, Some("side.bits"));
    assert_eq!(bits.verdict(), Verdict::SideRefusal);
}

#[test]
fn wide_counter_sixteen_bits() {
    let side = plates(
        4,
        1,
        Bits::Sixteen,
        vec![plane16("Black", 4, 1, |x, _| {
            [1002, 1257, 1258, 1001][x as usize]
        })],
    );
    let reference = plates(
        4,
        1,
        Bits::Sixteen,
        vec![plane16("Black", 4, 1, |_, _| 1000)],
    );
    let results = run(&side, &reference);
    let unit = only(&results);
    // |Δ| 2 и 257 считаются, 258 — нет; 1 — округление.
    assert_eq!(unit.marks.wide16, Some(2));
    assert_eq!(unit.rounding, 1);
    let eight = run(&black(2, 1, |_, _| 3), &black(2, 1, |_, _| 0));
    assert_eq!(only(&eight).marks.wide16, None);
}

// ---------- случаи З7 ----------

#[test]
fn line_two_px_against_one() {
    let vertical = run(&line(80, 20, 2, 50), &line(80, 20, 1, 50));
    let unit = only(&vertical);
    assert_eq!(
        (unit.diff, unit.shift_plus, unit.shift_minus, unit.real),
        (50, 50, 0, 0)
    );
    assert_eq!(
        unit.biased_groups,
        [Group {
            size: 50,
            plus: 50,
            minus: 0
        }]
    );
    assert!(unit.page_bias);
    assert_eq!(vertical.verdict(), Verdict::Divergence);

    let across = |wide: u32| {
        black(80, 80, move |x, y| {
            if y >= 20 && y < 20 + wide && (10..60).contains(&x) {
                255
            } else {
                0
            }
        })
    };
    let horizontal = run(&across(2), &across(1));
    assert_eq!(only(&horizontal).biased_groups.len(), 1);
    assert_eq!(horizontal.verdict(), Verdict::Divergence);
}

#[test]
fn line_three_px_against_one() {
    let results = run(&line(80, 19, 3, 50), &line(80, 20, 1, 50));
    let unit = only(&results);
    assert_eq!(
        (unit.diff, unit.shift_plus, unit.shift_minus),
        (100, 100, 0)
    );
    assert_eq!(unit.biased_groups.len(), 2);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

#[test]
fn line_moved_by_one_px_is_accepted() {
    let results = run(&line(80, 21, 1, 50), &line(80, 20, 1, 50));
    let unit = only(&results);
    assert_eq!(
        (unit.diff, unit.shift_plus, unit.shift_minus),
        (100, 50, 50)
    );
    assert!(unit.biased_groups.is_empty() && !unit.page_bias);
    assert_eq!(results.verdict(), Verdict::Tolerance);
}

#[test]
fn missing_line_is_real() {
    let results = run(&black(80, 80, |_, _| 0), &line(80, 20, 1, 50));
    let unit = only(&results);
    assert_eq!(
        (
            unit.diff,
            unit.real,
            unit.real_comps,
            unit.real_big,
            unit.real_maxd
        ),
        (50, 50, 1, 50, 255)
    );
    assert_eq!(
        unit.regions,
        [Region {
            bbox: [20, 10, 20, 59],
            area: 50,
            max_delta: 255,
            ink_delta: -50 * 255
        }]
    );
    assert_eq!(results.verdict(), Verdict::Divergence);
}

#[test]
fn tint_128_against_127() {
    let area = |v: u8| {
        black(80, 80, move |x, y| {
            if (10..30).contains(&x) && (10..30).contains(&y) {
                v
            } else {
                0
            }
        })
    };
    let results = run(&area(128), &area(127));
    let unit = only(&results);
    assert_eq!((unit.diff, unit.rounding), (400, 400));
    assert_eq!(unit.marks.systematic_rounding, 1);
    assert_eq!(results.verdict(), Verdict::Tolerance);
}

/// Диагональная волосяная линия (k + 10, k + 10), k = 0…62; у стороны нечётные
/// пиксели выпали (пунктир через пиксель): 31 выпадение, не 8-связны.
fn diagonal(dropout: bool) -> impl Fn(u32, u32) -> u8 {
    move |x, y| {
        let on = x == y && (10..=72).contains(&x);
        if on && !(dropout && (x - 10) % 2 == 1) {
            255
        } else {
            0
        }
    }
}

/// Десять вертикальных линий 1 × 60, у стороны сдвинуты на 1 px.
fn noise(shifted: bool) -> impl Fn(u32, u32) -> u8 {
    move |x, y| {
        let x = if shifted { x.wrapping_sub(1) } else { x };
        if (120..180).contains(&y) && x >= 110 && (x - 110) % 8 == 0 && x < 190 {
            255
        } else {
            0
        }
    }
}

#[test]
fn diagonal_dropout() {
    let results = run(
        &black(200, 200, diagonal(true)),
        &black(200, 200, diagonal(false)),
    );
    let unit = only(&results);
    assert_eq!(
        (unit.diff, unit.shift_plus, unit.shift_minus, unit.real),
        (31, 0, 31, 0)
    );
    assert!(unit.biased_groups.is_empty());
    assert!(unit.page_bias);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

#[test]
fn diagonal_dropout_diluted() {
    let side = black(200, 200, |x, y| diagonal(true)(x, y).max(noise(true)(x, y)));
    let reference = black(200, 200, |x, y| {
        diagonal(false)(x, y).max(noise(false)(x, y))
    });
    let results = run(&side, &reference);
    let unit = only(&results);
    assert_eq!(
        (unit.diff, unit.shift_plus, unit.shift_minus, unit.real),
        (1231, 600, 631, 0)
    );
    assert!(unit.biased_groups.is_empty());
    assert!(!unit.page_bias);
    // Группы по окрестности 5×5 собирают 31 выпадение в одну группу 0/31.
    assert_eq!(unit.marks.scattered_bias, 1);
    assert_eq!(results.verdict(), Verdict::Tolerance);
}

/// Решение координатора 6: сдвиг краёв объекта в одну сторону — правило растеризации
/// расходится с gs, знаковый тест ловит его двумя группами, каждая одного знака.
#[test]
fn rectangle_moved_by_one_px() {
    let rect = |x0: u32| {
        black(80, 80, move |x, y| {
            if (x0..x0 + 30).contains(&x) && (20..70).contains(&y) {
                255
            } else {
                0
            }
        })
    };
    let results = run(&rect(21), &rect(20));
    let unit = only(&results);
    assert_eq!(
        (unit.diff, unit.shift_plus, unit.shift_minus),
        (100, 50, 50)
    );
    assert_eq!(
        unit.biased_groups,
        [
            Group {
                size: 50,
                plus: 0,
                minus: 50
            },
            Group {
                size: 50,
                plus: 50,
                minus: 0
            }
        ]
    );
    assert!(!unit.page_bias);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

#[test]
fn equal_rasters_match_and_compare_is_repeatable() {
    let a = line(80, 20, 2, 50);
    let same = run(&a, &a);
    assert_eq!(same.verdict(), Verdict::Match);
    let b = line(80, 21, 1, 30);
    assert_eq!(run(&a, &b), run(&a, &b));
}

#[test]
fn worst_verdict_order() {
    use Verdict::*;
    assert_eq!(Verdict::worst([Match, Tolerance]), Some(Tolerance));
    assert_eq!(Verdict::worst([NotReady, NoReference]), Some(NoReference));
    assert_eq!(
        Verdict::worst([NoReference, SideRefusal]),
        Some(SideRefusal)
    );
    assert_eq!(
        Verdict::worst([SideRefusal, Divergence, Match]),
        Some(Divergence)
    );
    assert_eq!(Verdict::worst([Tolerance, NotReady]), Some(NotReady));
}

fn with_composite(w: u32, h: u32, cmyk: impl Fn(u32, u32) -> [u8; 4]) -> Rendered {
    let mut rendered = black(w, h, |_, _| 0);
    let mut bytes = Vec::new();
    for y in 0..h {
        for x in 0..w {
            bytes.extend_from_slice(&cmyk(x, y));
        }
    }
    rendered.composite = Some(Composite {
        width: w,
        height: h,
        cmyk: bytes,
        colors: Vec::new(),
    });
    rendered
}

#[test]
fn composite_unit_is_a_four_channel_tuple() {
    let base = |x: u32, _| [10, 20, 30, if x == 2 { 200 } else { 0 }];
    // Равные композиты — единица `CMYK` последней, «совпал».
    let same = run(&with_composite(5, 1, base), &with_composite(5, 1, base));
    assert_eq!(same.units.len(), 2);
    let unit = &same.units[1];
    assert_eq!(unit.name, COMPOSITE);
    assert_eq!(unit.presence, Presence::Both);
    assert_eq!(unit.hash_side, unit.hash_ref);
    assert_eq!(same.verdict(), Verdict::Match);

    // Разница ±1 в одном канале — округление, как у RGB.
    let off = |x: u32, y| {
        let mut p = base(x, y);
        if x == 0 {
            p[1] += 1;
        }
        p
    };
    let rounded = run(&with_composite(5, 1, off), &with_composite(5, 1, base));
    let unit = &rounded.units[1];
    assert_eq!((unit.diff, unit.rounding, unit.real), (1, 1, 0));
    assert_eq!(rounded.verdict(), Verdict::Tolerance);

    // Кортеж: по каналам C и K в x = 2 — сдвиг, кортежем — настоящее (как у RGB).
    let reference = [[0, 0], [5, 0], [0, 0], [0, 9], [0, 0]];
    let mut torn = reference;
    torn[2] = [5, 9];
    let cmyk = |row: [[u8; 2]; 5]| move |x: u32, _| [row[x as usize][0], 0, 0, row[x as usize][1]];
    let real = run(
        &with_composite(5, 1, cmyk(torn)),
        &with_composite(5, 1, cmyk(reference)),
    );
    let unit = &real.units[1];
    assert_eq!((unit.diff, unit.shift, unit.real), (1, 0, 1));
    assert_eq!(real.verdict(), Verdict::Divergence);
    // Знак — по Σ краски: у стороны в x = 2 на 14 больше.
    assert_eq!(unit.regions[0].ink_delta, 14);
    // Те же каналы отдельными пластинами — сдвиг в каждой.
    let split = |row: [[u8; 2]; 5]| {
        plates(
            5,
            1,
            Bits::Eight,
            vec![
                plane8("Cyan", 5, 1, |x, _| row[x as usize][0]),
                plane8("Black", 5, 1, |x, _| row[x as usize][1]),
            ],
        )
    };
    let apart = run(&split(torn), &split(reference));
    for unit in &apart.units {
        assert_eq!((unit.shift, unit.real), (1, 0), "{:?}", unit.name);
    }

    // Композит только у одной стороны — единицы нет.
    let one_side = run(&with_composite(5, 1, base), &black(5, 1, |_, _| 0));
    assert_eq!(one_side.units.len(), 1);
    let other_side = run(&black(5, 1, |_, _| 0), &with_composite(5, 1, base));
    assert_eq!(other_side.units.len(), 1);
}

#[test]
fn composite_of_wrong_size_is_side_format() {
    let mut side = with_composite(3, 2, |_, _| [0; 4]);
    if let Some(c) = side.composite.as_mut() {
        c.cmyk.pop();
    }
    let results = run(&side, &with_composite(3, 2, |_, _| [0; 4]));
    assert_eq!(results.refusal, Some("side.format"));
}
