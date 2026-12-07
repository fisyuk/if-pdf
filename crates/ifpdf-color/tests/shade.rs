//! Добавления S1-19 (Р5): монотонность функции на отрезке (`research/26` §6.8) — по типам
//! функций; отношения, а не числа с вывода.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::cells::SRGB;
use common::{calc, file, open, parse, sampled, stream};
use ifpdf_color::function::Quirks;
use ifpdf_color::{
    Converter, Intent, Linearity, Options, Reading, intent_of, planes, planes_status,
};
use ifpdf_content::{ColorSpace, Flow, Interpreter, Paint, Sink};

fn t3() -> Vec<u8> {
    b"<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [\
      <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>> \
      <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]>>"
        .to_vec()
}

/// Тип 2 — монотонна всегда; тип 4 — немонотонна всегда (биты 0, 3, …).
#[test]
fn exponential_and_calculator() {
    let f = parse(
        b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2>>".to_vec(),
        Reading::Gs,
    )
    .unwrap();
    assert_eq!(f.monotonic(&[0.0], &[1.0]), Ok(0));
    let f = parse(calc("{ dup mul }", "0 1"), Reading::Gs).unwrap();
    assert_eq!(f.monotonic(&[0.2], &[0.3]), Ok(1));
}

/// Вырожденный отрезок (`a = b`, §6.8; §21.12 п. 5): тип 4 немонотонен и на нём, как на
/// любом отрезке; прочие типы — монотонны, в том числе там, где на невырожденном отрезке
/// ответ «немонотонна» или «неизвестно» (граница сшитой, излом табличной, «решётка» с
/// двумя входами).
#[test]
fn degenerate_segment() {
    let ps = parse(calc("{ dup mul }", "0 1"), Reading::Gs).unwrap();
    assert_eq!(ps.monotonic(&[0.4], &[0.4]), ps.monotonic(&[0.2], &[0.3]));
    assert_eq!(ps.monotonic(&[0.4], &[0.4]), Ok(1));
    let t3 = parse(t3(), Reading::Gs).unwrap();
    assert_eq!(t3.monotonic(&[0.25], &[0.75]), Ok(1));
    assert_eq!(t3.monotonic(&[0.5], &[0.5]), Ok(0));
    let peak = parse(sampled(&[5], 8, &[0, 255, 0, 255, 0], 1, ""), Reading::Gs).unwrap();
    assert_eq!(peak.monotonic(&[0.0], &[0.5]), Ok(1));
    assert_eq!(peak.monotonic(&[0.25], &[0.25]), Ok(0));
    // Два входа `Order 1` — §22.1 пп. 2–6 (S1-28, Р3): у седла 2 × 2 каждая направляющая
    // монотонна — монотонна (до S1-28 — «неизвестно» по обоим входам, `Ok(3)`); яма по x
    // немонотонна.
    let saddle = parse(sampled(&[2, 2], 8, &[0, 255, 255, 0], 1, ""), Reading::Gs).unwrap();
    assert_eq!(saddle.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(0));
    let two = parse(
        sampled(&[3, 2], 8, &[255, 0, 255, 255, 0, 255], 1, ""),
        Reading::Gs,
    )
    .unwrap();
    assert_eq!(two.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(1));
    assert_eq!(two.monotonic(&[0.5, 0.5], &[0.5, 0.5]), Ok(0));
}

/// Сшитая: граница подфункций внутри отрезка — излом; отрезок по одну сторону — по
/// подфункции; граница на конце отрезка — не внутри.
#[test]
fn stitching_boundary_is_a_kink() {
    let f = parse(t3(), Reading::Gs).unwrap();
    assert_eq!(f.monotonic(&[0.25], &[0.75]), Ok(1));
    assert_eq!(f.monotonic(&[0.0], &[0.5]), Ok(0));
    assert_eq!(f.monotonic(&[0.5], &[1.0]), Ok(0));
    assert_eq!(f.monotonic(&[0.6], &[0.9]), Ok(0));
    assert_eq!(f.monotonic(&[0.4], &[0.4]), Ok(0));
}

/// Табличная, один вход, `Order 1`: по отсчётам целых ячеек внутри отрезка; «решётка»
/// (`Order 3`) — по ячейкам (`research/26` §6.8, §21.7 п. 3; `lattice_by_cells`).
#[test]
fn sampled_by_samples() {
    // Отсчёты 0, 255, 0, 255, 0: пик в узле 1.
    let f = parse(sampled(&[5], 8, &[0, 255, 0, 255, 0], 1, ""), Reading::Gs).unwrap();
    // Узлы 0…1 (вход 0…0,25) — одна ячейка: монотонна.
    assert_eq!(f.monotonic(&[0.0], &[0.25]), Ok(0));
    // Узлы 0…2 — подъём и спуск.
    assert_eq!(f.monotonic(&[0.0], &[0.5]), Ok(1));
    let g = parse(sampled(&[5], 8, &[0, 10, 20, 30, 40], 1, ""), Reading::Gs).unwrap();
    assert_eq!(g.monotonic(&[0.0], &[1.0]), Ok(0));
    assert!(!g.lattice());
    let h = parse(
        sampled(&[5], 8, &[0, 10, 20, 30, 40], 1, "/Order 3"),
        Reading::Gs,
    )
    .unwrap();
    assert!(h.lattice());
    assert_eq!(h.monotonic(&[0.0], &[1.0]), Ok(0));
    // Вне `Domain` — зажим, как у `eval`: отрезок 2…3 — точка 1.
    assert_eq!(f.monotonic(&[2.0], &[3.0]), Ok(0));
    assert_eq!(f.monotonic(&[-1.0], &[3.0]), Ok(1));
}

/// Табличная, один вход: изломы при разборе и двоичный поиск (ревью диффа части 2,
/// п. 1) дают тот же ответ, что обход отсчётов узлов i0…i1 по каждому выходу, — на всех
/// отрезках между узлами случайных отсчётов с повторами.
#[test]
fn sampled_turns_match_scan() {
    let mut state = 0x5119_0001u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as u32
    };
    for round in 0..20 {
        let n = 3 + (next() % 40) as usize;
        let outputs = 1 + (round % 3);
        let spread = 2 + next() % 4;
        let samples: Vec<u32> = (0..n * outputs).map(|_| next() % spread).collect();
        let f = parse(sampled(&[n as u32], 8, &samples, outputs, ""), Reading::Gs).unwrap();
        let at = |k: usize| k as f32 / (n - 1) as f32;
        for i0 in 0..n {
            for i1 in i0..n {
                let both = (0..outputs).any(|j| {
                    let values: Vec<u32> = (i0..=i1).map(|k| samples[k * outputs + j]).collect();
                    let up = values.windows(2).any(|w| w[1] > w[0]);
                    let down = values.windows(2).any(|w| w[1] < w[0]);
                    up && down
                });
                assert_eq!(
                    f.monotonic(&[at(i0)], &[at(i1)]),
                    Ok(u32::from(both)),
                    "отсчёты {samples:?}, выходов {outputs}, узлы {i0}…{i1}"
                );
                assert_eq!(f.monotonic(&[at(i1)], &[at(i0)]), Ok(u32::from(both)));
            }
        }
    }
}

/// «Решётка» с одним входом (`research/26` §6.8, ветка «иначе»; §21.7 п. 3): ячейки,
/// задетые отрезком, сужаются на свою часть; ответ — по порядку полюсов Безье ячейки.
#[test]
fn lattice_by_cells() {
    let order3 = |samples: &[u32]| {
        let size = [samples.len() as u32];
        parse(sampled(&size, 8, samples, 1, "/Order 3"), Reading::Gs).unwrap()
    };
    // Пик в узле 1: как у `Order 1` — ячейка 0 растёт, ячейка 1 убывает.
    let peak = order3(&[0, 255, 0, 255, 0]);
    assert_eq!(peak.monotonic(&[0.0], &[0.25]), Ok(0));
    assert_eq!(peak.monotonic(&[0.0], &[0.5]), Ok(1));
    // Плато 255, 255 между нулями: у `Order 1` средняя ячейка постоянна, у `Order 3`
    // кубика над ней выгибается (полюса 255, 297,5, 297,5, 255) — неизвестно; первая
    // половина ячейки (сужение) растёт.
    let plateau = [0, 255, 255, 0];
    let linear = parse(sampled(&[4], 8, &plateau, 1, ""), Reading::Gs).unwrap();
    let cubic = order3(&plateau);
    let (a, b) = (1.0 / 3.0, 2.0 / 3.0);
    assert_eq!(linear.monotonic(&[a], &[b]), Ok(0));
    assert_eq!(cubic.monotonic(&[a], &[b]), Ok(1));
    assert_eq!(cubic.monotonic(&[a], &[0.5]), Ok(0));
    assert_eq!(cubic.monotonic(&[0.5], &[b]), Ok(0));
    assert_eq!(cubic.monotonic(&[0.4], &[0.6]), Ok(1));
}

/// «Решётка» `Order 1` с 9 выходами: по ячейкам на отрезках между узлами — тот же ответ,
/// что обход отсчётов (у прямой ячейки порядок полюсов — знак шага).
#[test]
fn lattice_order1_matches_scan() {
    let mut state = 0x5119_0021u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as u32
    };
    let outputs = 9;
    for _ in 0..10 {
        let n = 3 + (next() % 12) as usize;
        let samples: Vec<u32> = (0..n * outputs).map(|_| next() % 3).collect();
        let f = parse(sampled(&[n as u32], 8, &samples, outputs, ""), Reading::Gs).unwrap();
        assert!(f.lattice());
        let at = |k: usize| k as f32 / (n - 1) as f32;
        for i0 in 0..n {
            for i1 in i0..n {
                let both = (0..outputs).any(|j| {
                    let values: Vec<u32> = (i0..=i1).map(|k| samples[k * outputs + j]).collect();
                    let up = values.windows(2).any(|w| w[1] > w[0]);
                    let down = values.windows(2).any(|w| w[1] < w[0]);
                    up && down
                });
                assert_eq!(
                    f.monotonic(&[at(i0)], &[at(i1)]),
                    Ok(u32::from(both)),
                    "отсчёты {samples:?}, узлы {i0}…{i1}"
                );
            }
        }
    }
}

/// Разметка больше остатка предела — «неизвестно» (ревью дельты части 2, п. 2): «пила» с
/// изломом в каждом узле; `used` — байты её разметки при неограниченном остатке. При
/// остатке `used` разметка строится и остаток — 0; при `used − 1` — «неизвестно», остаток не
/// тронут, и у этой функции так и остаётся.
#[test]
fn marks_over_budget_unknown() {
    let n = 4096u32;
    let samples: Vec<u32> = (0..n).map(|k| if k % 2 == 0 { 0 } else { 255 }).collect();
    let bytes = sampled(&[n], 8, &samples, 1, "");
    let fresh = || parse(bytes.clone(), Reading::Gs).unwrap();
    let cell = 1.0 / (n - 1) as f32;
    let mut budget = usize::MAX;
    assert_eq!(
        fresh().monotonic_within(&[0.0], &[cell], &mut budget),
        Ok(0)
    );
    let used = usize::MAX - budget;
    assert!(used >= 8 * (n as usize - 2), "разметка {used} байт");
    let mut budget = used;
    let fits = fresh();
    assert_eq!(fits.monotonic_within(&[0.0], &[cell], &mut budget), Ok(0));
    assert_eq!(budget, 0);
    // Разметка уже есть — остаток больше не тратится.
    assert_eq!(
        fits.monotonic_within(&[0.0], &[2.0 * cell], &mut budget),
        Ok(1)
    );
    let mut budget = used - 1;
    let over = fresh();
    assert_eq!(over.monotonic_within(&[0.0], &[cell], &mut budget), Ok(1));
    assert_eq!(budget, used - 1);
    let mut budget = usize::MAX;
    assert_eq!(over.monotonic_within(&[0.0], &[cell], &mut budget), Ok(1));
    assert_eq!(budget, usize::MAX);
}

/// Общий на страницу предел разметки (ревью дельты части 2, п. 2): у перевода с `cache` на
/// полторы разметки «пилы» первая функция отвечает по отсчётам, вторая такая же —
/// «неизвестно» (остатка нет), у свежего перевода — снова по отсчётам; память перевода
/// (`Spent::memory`) растёт на разметку.
#[test]
fn page_marks_budget_shared() {
    let n = 4096u32;
    let samples: Vec<u32> = (0..n).map(|k| if k % 2 == 0 { 0 } else { 255 }).collect();
    let bytes = sampled(&[n], 8, &samples, 1, "");
    let fresh = || parse(bytes.clone(), Reading::Gs).unwrap();
    let cell = 1.0 / (n - 1) as f32;
    let mut budget = usize::MAX;
    fresh()
        .monotonic_within(&[0.0], &[cell], &mut budget)
        .unwrap();
    let used = usize::MAX - budget;
    let doc = open(file(b"0 g 0 0 1 1 re f", "<<>>", &BTreeMap::new()));
    let mut options = Options::default();
    options.limits.cache = used + used / 2;
    let planes = planes(&ifpdf_content::Inks::default(), &options.limits).expect("пластины");
    let mut converter = Converter::new(&doc, &planes, &options).expect("перевод");
    let before = converter.spent().memory;
    assert_eq!(converter.monotonic(&fresh(), &[0.0], &[cell]), Ok(0));
    assert_eq!(converter.spent().memory, before + used as u64);
    assert_eq!(converter.monotonic(&fresh(), &[0.0], &[cell]), Ok(1));
    let mut again = Converter::new(&doc, &planes, &options).expect("перевод");
    assert_eq!(again.monotonic(&fresh(), &[0.0], &[cell]), Ok(0));
}

/// `/Order 3` при `/Size` меньше 4 не действует (ISO 32000-1 §7.10.2; повторное ревью
/// диффа части 2, п. 4): значения побитно те же, что у функции с `/Order 1`, и это не
/// «решётка»; странность `ORDER3_SMALL` (gs считает кубику) — где кубика отличалась бы
/// от прямой (`/Size [3]`), не при `/Size [2]`. При `/Size [4]` кубика действует.
#[test]
fn order3_small_size_is_linear() {
    let nodes = [0u32, 200, 30, 120];
    let pair = |size: usize| {
        let samples = &nodes[..size];
        let size = [size as u32];
        (
            parse(sampled(&size, 8, samples, 1, "/Order 3"), Reading::Gs).unwrap(),
            parse(sampled(&size, 8, samples, 1, ""), Reading::Gs).unwrap(),
        )
    };
    let value = |f: &ifpdf_color::function::Function, x: f32| {
        let mut out = [0f32];
        f.eval(&[x], &mut out, Reading::Gs).unwrap();
        out[0].to_bits()
    };
    for (size, quirk) in [(2, false), (3, true)] {
        let (cubic, linear) = pair(size);
        assert_eq!(
            cubic.quirks().contains(Quirks::ORDER3_SMALL),
            quirk,
            "Size {size}"
        );
        assert!(!cubic.lattice(), "Size {size}");
        for k in 0..=200 {
            let x = k as f32 / 200.0;
            assert_eq!(value(&cubic, x), value(&linear, x), "Size {size}, x = {x}");
        }
    }
    let (cubic, linear) = pair(4);
    assert!(cubic.lattice() && !cubic.quirks().contains(Quirks::ORDER3_SMALL));
    assert!((1..200).any(|k| {
        let x = k as f32 / 200.0;
        value(&cubic, x) != value(&linear, x)
    }));
}

/// `/Order 3` при `/Size` меньше 4 у части входов (ревью дельты части 2, п. 3): стандарт
/// читается двояко — как gs, кубика по всем входам (`pdf.gs_reading`). Функция
/// `/Size [3 4]`, постоянная по первому входу, совпадает с кубикой `/Size [4]` по второму
/// входу и отличается от своего двойника с `/Order 1`; `/Size [3 3]` (меньше 4 у обоих) —
/// по стандарту, побитно как `/Order 1`.
#[test]
fn order3_mixed_size_is_cubic() {
    let nodes = [0u32, 200, 30, 120];
    let grid = |rows: usize| -> Vec<u32> { (0..rows).flat_map(|i1| [nodes[i1]; 3]).collect() };
    let two = |rows: u32, extra: &str| {
        parse(
            sampled(&[3, rows], 8, &grid(rows as usize), 1, extra),
            Reading::Gs,
        )
        .unwrap()
    };
    let one = parse(sampled(&[4], 8, &nodes, 1, "/Order 3"), Reading::Gs).unwrap();
    let value = |f: &ifpdf_color::function::Function, x: &[f32]| {
        let mut out = [0f32];
        f.eval(x, &mut out, Reading::Gs).unwrap();
        out[0]
    };
    let (mixed, mixed_linear) = (two(4, "/Order 3"), two(4, ""));
    assert!(mixed.quirks().contains(Quirks::ORDER3_MIXED));
    assert!(!mixed.quirks().contains(Quirks::ORDER3_SMALL));
    let mut differs = false;
    for k in 0..=40 {
        for j in 0..=4 {
            let x = [j as f32 / 4.0, k as f32 / 40.0];
            let v = value(&mixed, &x);
            assert!((v - value(&one, &x[1..])).abs() < 1e-5, "x = {x:?}");
            differs |= (v - value(&mixed_linear, &x)).abs() > 1e-3;
        }
    }
    assert!(differs);
    let (small, small_linear) = (two(3, "/Order 3"), two(3, ""));
    assert!(small.quirks().contains(Quirks::ORDER3_SMALL));
    assert!(!small.quirks().contains(Quirks::ORDER3_MIXED));
    for k in 0..=40 {
        for j in 0..=4 {
            let x = [j as f32 / 4.0, k as f32 / 40.0];
            assert_eq!(
                value(&small, &x).to_bits(),
                value(&small_linear, &x).to_bits(),
                "x = {x:?}"
            );
        }
    }
}

/// `Order 3` (`research/26` §21.7 п. 1): `Decode` и зажим в `Range` — после интерполяции
/// по сырым отсчётам. С `Decode [0 2]` и `Range [0 1]` функция — та же кривая, удвоенная
/// и зажатая; при `Decode` до интерполяции отсчёт 170 зажался бы в 1 раньше.
#[test]
fn order3_decode_after_interpolation() {
    let samples = [0, 85, 170, 255];
    let one = parse(sampled(&[4], 8, &samples, 1, "/Order 3"), Reading::Gs).unwrap();
    let two = parse(
        sampled(&[4], 8, &samples, 1, "/Order 3 /Decode [0 2]"),
        Reading::Gs,
    )
    .unwrap();
    for k in 1..20 {
        let x = k as f32 / 20.0;
        let (mut a, mut b) = ([0f32], [0f32]);
        one.eval(&[x], &mut a, Reading::Gs).unwrap();
        two.eval(&[x], &mut b, Reading::Gs).unwrap();
        let want = (2.0 * f64::from(a[0])).min(1.0);
        assert!(
            (f64::from(b[0]) - want).abs() < 1e-6,
            "x = {x}: {} против {want}",
            b[0]
        );
    }
}

/// Ф1 (S1-28, Р3; `research/26` §22.1 п. 13): два входа `Order 1`, `Size [3 2]`, обе
/// строки узлов — горб 0, 1, 0 или яма 1, 0, 1; работа вопроса (Р7) — ряды × ячейки ×
/// направляющие × `cost` (4 узла ячейки × выходы × чтений отсчёта, [`f1_work_counts_reads`]).
#[test]
fn f1_rows_guides_early_exit() {
    let two = |rows: [u32; 3], extra: &str| {
        let samples = [rows, rows].concat();
        parse(sampled(&[3, 2], 8, &samples, 1, extra), Reading::Gs).unwrap()
    };
    let hump = two([0, 255, 0], "");
    // Диагональ: в ячейке x 0 обе направляющие растут — ранний выход, горб не виден; по y
    // постоянна.
    assert_eq!(hump.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(0));
    // По x: 1 ряд × 2 ячейки × 2 направляющие; по y: 2 × 1 × 2.
    assert_eq!(
        hump.monotonic_work(&[0.0, 0.0], &[1.0, 1.0]),
        8 * hump.cost()
    );
    // y = 0,5: нулевая длина на нецелом w — одна направляющая (узел y 0), раннего выхода
    // нет: растёт, затем убывает.
    assert_eq!(hump.monotonic(&[0.0, 0.5], &[1.0, 0.5]), Ok(1));
    assert_eq!(
        hump.monotonic_work(&[0.0, 0.5], &[1.0, 0.5]),
        2 * hump.cost()
    );
    // y = 0: нулевая длина на узле — рядов нет, монотонна.
    assert_eq!(hump.monotonic(&[0.0, 0.0], &[1.0, 0.0]), Ok(0));
    assert_eq!(hump.monotonic_work(&[0.0, 0.0], &[1.0, 0.0]), 0);
    // Яма: для «убывает» раннего выхода нет — немонотонна по x.
    let pit = two([255, 0, 255], "");
    assert_eq!(pit.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(1));
    // Допуск 10⁻¹³ кода ячейки: разность узлов 5·10⁻¹⁴ — постоянна.
    let tiny = two([0, 255, 0], "/Decode [0 0.00000000000005]");
    assert_eq!(tiny.monotonic(&[0.0, 0.5], &[1.0, 0.5]), Ok(0));
}

/// Находка ревью безопасности S1-28 (Р7): работа вопроса монотонности Ф1 — ряды × ячейки ×
/// направляющие × выходы × 4 узла ячейки × чтений отсчёта; чтения — тем же правилом, что
/// `cost` вычисления (по байту при ширине, кратной 8, иначе по биту): 1 при 8 битах, 12 при
/// 12, 4 при 32. На ряд, ячейку и направляющую — ровно `cost` одного вычисления (те же 4
/// узла по каждому выходу), при любой ширине.
#[test]
fn f1_work_counts_reads() {
    // `Size [5 4]`, 2 выхода; ряды × ячейки × направляющие по окнам: вся область (x — 4
    // ячейки, y — 3); x 0,1…0,7 и y 0,2…0,9 (w 0,4…2,8 и 0,6…2,7 — по 3 ячейки); y = 0,5
    // (w 1,5: нулевая длина на нецелом — один ряд и одна направляющая, по y не спрашивается).
    let windows: [([f32; 2], [f32; 2], u64); 3] = [
        ([0.0, 0.0], [1.0, 1.0], 3 * 4 * 2 + 4 * 3 * 2),
        ([0.1, 0.2], [0.7, 0.9], 3 * 3 * 2 + 3 * 3 * 2),
        ([0.0, 0.5], [1.0, 0.5], 4),
    ];
    for (bits, reads) in [(8u8, 1u64), (12, 12), (32, 4)] {
        let values = 1u64 << bits;
        let samples: Vec<u32> = (0..40u64)
            .map(|k| (k * 2_654_435_761 % values) as u32)
            .collect();
        let f = parse(sampled(&[5, 4], bits, &samples, 2, ""), Reading::Gs).unwrap();
        for (a, b, cells) in windows {
            let work = f.monotonic_work(&a, &b);
            assert_eq!(work, cells * 2 * 4 * reads, "{bits} бит, {a:?} → {b:?}");
            assert_eq!(work, cells * f.cost(), "{bits} бит, {a:?} → {b:?}");
        }
    }
}

/// Странности первого вычисления функции в точке 0,5 (с разбора — в `quirks`).
fn eval_quirks(function: &ifpdf_color::function::Function) -> Quirks {
    let mut out = vec![0f32; function.outputs()];
    let input = vec![0.5f32; function.inputs()];
    function.quirks() | function.eval(&input, &mut out, Reading::Gs).unwrap()
}

/// Р1 S1-28: странность `ORDER3_DECODE` — только когда у кубической функции есть узел,
/// значение которого после `Decode` вне `Range` (по отсчётам, как `ORDER3_SMALL`).
/// Проверка — при вычислении (ревью диффа, п. 5): разбор её не ставит.
#[test]
fn order3_decode_quirk_by_nodes() {
    let quirk = |samples: &[u32], extra: &str| {
        let f = parse(
            sampled(&[samples.len() as u32], 8, samples, 1, extra),
            Reading::Gs,
        )
        .unwrap();
        assert!(!f.quirks().contains(Quirks::ORDER3_DECODE), "{extra}");
        eval_quirks(&f).contains(Quirks::ORDER3_DECODE)
    };
    let bump = [0, 128, 255, 128, 0];
    // Ос-р1: узлы −0,5 и 1,5 за [0, 1].
    assert!(quirk(&bump, "/Order 3 /Decode [-0.5 1.5]"));
    // `Decode` внутри `Range` и обратный — узлы внутри.
    assert!(!quirk(&bump, "/Order 3 /Decode [0.1 0.9]"));
    assert!(!quirk(&bump, "/Order 3 /Decode [1 0]"));
    // `Decode` шире, но все узлы внутри: 64 → 0,0020, 191 → 0,9980.
    assert!(!quirk(&[64, 100, 150, 191], "/Order 3 /Decode [-0.5 1.5]"));
    // `Order 1` и кубическая при `Size` < 4 (линейно, `ORDER3_SMALL`) — не кубические.
    assert!(!quirk(&bump, "/Decode [-0.5 1.5]"));
    assert!(!quirk(&[0, 255, 0], "/Order 3 /Decode [-0.5 1.5]"));
}

/// Ревью диффа S1-28, п. 5: перебор отсчётов проверки `ORDER3_DECODE` — при первом
/// вычислении, его работа — в `cost` до него (вызывающий вычитает `cost` из остатка
/// `function_ops` до вычисления): чтения отсчётов у выходов, где `Decode` шире `Range`.
/// После проверки `cost` — прежний; без такого выхода проверки нет. У сшитой — работа всех
/// подфункций, проверка — всех сразу.
#[test]
fn order3_decode_scan_in_cost() {
    // `Size [5 4]`, 3 выхода, у одного (второго) `Decode` шире `Range`.
    let samples: Vec<u32> = (0..60).map(|k| (k * 37 % 256) as u32).collect();
    let body = |decode: &str, bits: u8| {
        let samples: Vec<u32> = samples.iter().map(|&s| s >> (8 - bits)).collect();
        sampled(
            &[5, 4],
            bits,
            &samples,
            3,
            &format!("/Order 3 /Decode [{decode}]"),
        )
    };
    let wide = "0 1 -0.5 1.5 0 1";
    for (bits, reads) in [(8u8, 1u64), (4, 4)] {
        let f = parse(body(wide, bits), Reading::Gs).unwrap();
        let before = f.cost();
        eval_quirks(&f);
        let after = f.cost();
        assert_eq!(before - after, 5 * 4 * reads, "{bits} бит");
        let plain = parse(body("0 1 0 1 0 1", bits), Reading::Gs).unwrap();
        assert_eq!(plain.cost(), after, "{bits} бит");
        eval_quirks(&plain);
        assert_eq!(plain.cost(), after, "{bits} бит");
    }
    // Сшитая из двух табличных и типа 2: до вычисления — работа обеих проверок.
    let mut objects = BTreeMap::new();
    objects.insert(
        10,
        b"<< /FunctionType 3 /Domain [0 1] /Functions [11 0 R 12 0 R << /FunctionType 2 \
          /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >>] /Bounds [0.3 0.6] \
          /Encode [0 1 0 1 0 1] >>"
            .to_vec(),
    );
    // Подфункции типа 3 — с одним входом: `Size [20]`, те же 60 отсчётов.
    let one = || sampled(&[20], 8, &samples, 3, &format!("/Order 3 /Decode [{wide}]"));
    objects.insert(11, one());
    objects.insert(12, one());
    let doc = open(file(b"", "<<>>", &objects));
    let f = common::parse_in(&doc, &ifpdf_color::Limits::default(), Reading::Gs)
        .unwrap()
        .unwrap();
    let before = f.cost();
    assert!(eval_quirks(&f).contains(Quirks::ORDER3_DECODE));
    // Отсчёты двух подфункций и 3 шага обхода `/Functions`.
    assert_eq!(before - f.cost(), 2 * 20 + 3);
}

/// Находка ревью безопасности S1-28: сшитая глубины 30, на каждом уровне `/Functions
/// [F F]` с одной и той же подфункцией (одним объектом): работа проверки узлов — отсчёты
/// табличной один раз и по 2 шага обхода на уровень (без учёта общих узлов было бы
/// 2³⁰ раз); `cost` и вычисление — без обхода по путям.
#[test]
fn order3_decode_scan_shared_dag() {
    let samples: Vec<u32> = (0..60).map(|k| (k * 37 % 256) as u32).collect();
    let mut objects = BTreeMap::new();
    for level in 0..30u32 {
        let child = 11 + level;
        objects.insert(
            10 + level,
            format!(
                "<< /FunctionType 3 /Domain [0 1] /Functions [{child} 0 R {child} 0 R] \
                 /Bounds [0.5] /Encode [0 1 0 1] >>"
            )
            .into_bytes(),
        );
    }
    objects.insert(
        40,
        sampled(&[20], 8, &samples, 3, "/Order 3 /Decode [0 1 -0.5 1.5 0 1]"),
    );
    let doc = open(file(b"", "<<>>", &objects));
    let f = common::parse_in(&doc, &ifpdf_color::Limits::default(), Reading::Gs)
        .unwrap()
        .unwrap();
    let before = f.cost();
    assert!(eval_quirks(&f).contains(Quirks::ORDER3_DECODE));
    assert_eq!(before - f.cost(), 20 + 2 * 30);
}

/// Р1 S1-28: `Order 3` с узким `Range` и `Decode` шире — по ISO 32000-1 §7.10.2 значение
/// интерполяции по отсчётам после `Decode` зажимается в `Range` только в конце: та же
/// функция с `Range [0 1]` (её `Decode` = `Range`), зажатая в [0,2; 0,8], побитно.
#[test]
fn order3_narrow_range_clips_result() {
    let samples = [0u8, 255, 255, 0, 64];
    let body = |range: &str| {
        common::stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [{range}] /Decode [0 1] /Size [5] \
                 /BitsPerSample 8 /Order 3"
            ),
            &samples,
        )
    };
    let narrow = parse(body("0.2 0.8"), Reading::Gs).unwrap();
    let wide = parse(body("0 1"), Reading::Gs).unwrap();
    assert!(eval_quirks(&narrow).contains(Quirks::ORDER3_DECODE));
    assert!(!eval_quirks(&wide).contains(Quirks::ORDER3_DECODE));
    let (lo, hi) = (0.2f32, 0.8f32);
    let mut inside = 0;
    for k in 0..=200 {
        let x = k as f32 / 200.0;
        let (mut a, mut b) = ([0f32], [0f32]);
        narrow.eval(&[x], &mut a, Reading::Gs).unwrap();
        wide.eval(&[x], &mut b, Reading::Gs).unwrap();
        assert_eq!(a[0].to_bits(), b[0].clamp(lo, hi).to_bits(), "x = {x}");
        if b[0] > lo && b[0] < hi {
            inside += 1;
        }
    }
    // Кривая проходит через [0,2; 0,8], а не только по краям.
    assert!(inside > 20, "внутри {inside}");
}

/// Пространство заливки первого рисования и его намерение.
struct First(Option<(Arc<ColorSpace>, Intent)>);

impl Sink for First {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.0.is_none() {
            self.0 = Some((
                Arc::clone(&paint.state.fill.space),
                intent_of(&paint.state.intent),
            ));
        }
        Flow::Continue
    }
}

/// Проверки §6.9 на пространстве `space` (ресурс `/CS0`, объекты от 10): вид
/// линейности и ответы на отрезках и треугольниках (`colors`, допуск 0,02, 8 бит).
fn linearity(
    space: &str,
    objects: BTreeMap<u32, Vec<u8>>,
    checks: &[&[&[f32]]],
) -> (Linearity, Vec<bool>) {
    let bytes = file(
        b"/CS0 cs 0 0 1 1 re f",
        &format!("<</ColorSpace <</CS0 {space}>>>>"),
        &objects,
    );
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    let inks = interpreter.inks(&page).expect("краски");
    let options = Options::default();
    // `/No` (S1-50 Ц5а) — средство пути запасного: краски нет на устройстве.
    let planes = planes_status(&inks.inks, &options.limits, &[b"No".to_vec()]).expect("пластины");
    let mut first = First(None);
    interpreter.run(&page, &mut first).expect("прогон");
    let (space, intent) = first.0.expect("рисование");
    let mut converter = Converter::new(&doc, &planes, &options).expect("перевод");
    converter.register(&space, intent).expect("регистрация");
    let mut shade = converter
        .shade_space(&space)
        .expect("пространство шейдинга");
    let answers = checks
        .iter()
        .map(|colors| {
            converter
                .shade_linear(&mut shade, &space, colors, 0.02, intent, 255.0)
                .expect("проверка")
        })
        .collect();
    (shade.linearity(), answers)
}

/// Separation с запасным DeviceCMYK и функцией типа 2 с показателем `n`; краска `/No` — в
/// `unavailable` ([`linearity`]), через запасное (S1-15 Р5; S1-50 Ц5а).
fn separation(n: &str) -> String {
    format!(
        "[/Separation /No /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [1 0.5 0 0] /N {n}>>]"
    )
}

/// §6.9 (ревью диффа части 2, п. 7): краски устройства напрямую — «линейно всегда».
#[test]
fn device_cmyk_is_always_linear() {
    let (kind, answers) = linearity(
        "/DeviceCMYK",
        BTreeMap::new(),
        &[&[&[0.0, 0.0, 0.0, 0.0], &[1.0, 0.0, 0.0, 0.0]]],
    );
    assert_eq!(kind, Linearity::Always);
    assert_eq!(answers, [true]);
}

/// §6.9: Separation через запасное — в уровнях пластин: линейная функция — отрезок и
/// треугольник линейны, квадратичная — нет; короткий отрезок квадратичной — линеен.
#[test]
fn separation_alternate_by_levels() {
    let checks: &[&[&[f32]]] = &[
        &[&[0.0], &[1.0]],
        &[&[0.0], &[1.0], &[0.5]],
        &[&[0.5], &[0.51]],
    ];
    let (kind, linear) = linearity(&separation("1"), BTreeMap::new(), checks);
    assert_eq!(kind, Linearity::Alternate);
    assert_eq!(linear, [true, true, true]);
    let (kind, square) = linearity(&separation("2"), BTreeMap::new(), checks);
    assert_eq!(kind, Linearity::Alternate);
    assert_eq!(square, [false, false, true]);
}

/// §6.9: ICCBased с `Range` в [0, 1] — через ту же связь в 16 битах: sRGB → CMYK на всём
/// отрезке нелинейно, на отрезке в одну тысячную — линейно; треугольник — как отрезок.
#[test]
fn icc_based_by_link() {
    let mut objects = BTreeMap::new();
    objects.insert(10, stream("/N 3", SRGB));
    let (kind, answers) = linearity(
        "[/ICCBased 10 0 R]",
        objects,
        &[
            &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]],
            &[&[0.5, 0.5, 0.5], &[0.501, 0.5, 0.5]],
            &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0], &[0.0, 1.0, 0.0]],
        ],
    );
    assert_eq!(kind, Linearity::Icc);
    assert_eq!(answers, [false, true, false]);
}

/// §22.2 п. 2 (S1-28 Р4): Lab и ICCBased с `Range` вне [0, 1] проверяются через связь,
/// как ICC (было «неопределённо», ветка Р11 (а)); у ICCBased с `Range` шире [0, 1] на
/// значениях внутри [0, 1] ответы те же, что у того же профиля без `Range`.
#[test]
fn lab_and_wide_range_icc_by_link() {
    let (lab, _) = linearity(
        "[/Lab <</WhitePoint [0.9505 1 1.089]>>]",
        BTreeMap::new(),
        &[],
    );
    assert_eq!(lab, Linearity::Icc);
    let answers = |dict: &str| {
        let mut objects = BTreeMap::new();
        objects.insert(10, stream(dict, SRGB));
        linearity(
            "[/ICCBased 10 0 R]",
            objects,
            &[
                &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]],
                &[&[0.5, 0.5, 0.5], &[0.501, 0.5, 0.5]],
                &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0], &[0.0, 1.0, 0.0]],
            ],
        )
    };
    let (wide, wide_answers) = answers("/N 3 /Range [0 2 0 1 0 1]");
    assert_eq!(wide, Linearity::Icc);
    assert_eq!(wide_answers, answers("/N 3").1);
}
