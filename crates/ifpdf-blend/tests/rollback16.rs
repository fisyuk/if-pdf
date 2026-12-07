//! Откаты 16 бит (A4 брифа S1-30, таблица Р10): правило, выключенное по одному, ломает
//! хотя бы одну сцену наборов шага 0 и проб шага 3 (ответ gs `psdcmyk16`); ошибка gs О1–О7,
//! выключенная по одной, меняет хотя бы одну сцену. `group_alpha` на 16 битах не действует
//! (§19.4) — его в таблице нет; `lazy` — памятью, как в `rollback.rs`. Ошибки О8–О11
//! (текст, глифы Type 3, обводка) в сценах модели не встречаются — их откаты в харнесе
//! `transparency` `ifpdf-render` (`docs/tasks/S1-30/measurements.md`).

use ifpdf_blend::scene::{Scene, model_depth, parse};
use ifpdf_blend::{D16, Depth, GS_ERRORS, Rules};

const SETS: [&str; 8] = [
    include_str!("pairs16.tsv"),
    include_str!("random16.tsv"),
    include_str!("fast16.tsv"),
    include_str!("overprint16.tsv"),
    include_str!("masks16.tsv"),
    include_str!("ais16.tsv"),
    include_str!("fine16.tsv"),
    include_str!("probes16.tsv"),
];

/// Разные сцены наборов и ответ gs.
fn scenes() -> Vec<(String, Scene, Vec<u16>)> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for text in SETS {
        for l in text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let f: Vec<&str> = l.split('\t').collect();
            if !seen.insert(f[3].to_string()) {
                continue;
            }
            let exp = f[4]
                .split_whitespace()
                .map(|v| v.parse().expect("число"))
                .collect();
            out.push((f[3].to_string(), parse(f[3]).expect("сцена"), exp));
        }
    }
    out
}

fn model(sc: &Scene, rules: &Rules) -> Option<Vec<u16>> {
    model_depth::<D16>(sc, rules).ok().map(|(v, _)| v)
}

fn off(f: impl Fn(&mut Rules)) -> Rules {
    let mut r = Rules::GS;
    f(&mut r);
    r
}

/// Сколько сцен ломает каждый откат; таблица — в выводе теста.
#[test]
fn every_rule_is_caught() {
    let all = scenes();
    let cases: Vec<(&str, Rules)> = vec![
        ("complement", off(|r| r.complement = false)),
        ("rounding", off(|r| r.rounding = false)),
        ("luminosity_int", off(|r| r.luminosity_int = false)),
        ("k_rule", off(|r| r.k_rule = false)),
        ("spot_normal", off(|r| r.spot_normal = false)),
        ("knockout_spots", off(|r| r.knockout_spots = false)),
        ("knockout_normal", off(|r| r.knockout_normal = false)),
        ("decompose", off(|r| r.decompose = false)),
        ("bc_quant", off(|r| r.bc_quant = false)),
        (
            "luminosity_over_black",
            off(|r| r.luminosity_over_black = false),
        ),
        ("overprint_group", off(|r| r.overprint_group = false)),
        ("overprint_scale", off(|r| r.overprint_scale = false)),
        ("fast_path", off(|r| r.fast_path = false)),
        ("union_prime", off(|r| r.union_prime = false)),
        ("mstep_stretch", off(|r| r.mstep_stretch = false)),
        ("tr_interp", off(|r| r.tr_interp = false)),
        (
            "knockout_overprint16",
            off(|r| r.knockout_overprint16 = false),
        ),
        ("after_mask", off(|r| r.after_mask = false)),
        ("О1 gs_gray_buffer", off(|r| r.gs_gray_buffer = false)),
        ("О2 gs_mask_outside", off(|r| r.gs_mask_outside = false)),
        ("О3 gs_matte", off(|r| r.gs_matte = false)),
        ("О4 gs_overprint_last", off(|r| r.gs_overprint_last = false)),
        ("О5 gs_parent_shape", off(|r| r.gs_parent_shape = false)),
        ("О6 gs_after_mask_ko", off(|r| r.gs_after_mask_ko = false)),
        ("О7 gs_mask_skip", off(|r| r.gs_mask_skip = false)),
    ];
    let mut missed = Vec::new();
    for (name, rules) in &cases {
        let broken = all
            .iter()
            .filter(|(_, sc, exp)| model(sc, rules).as_ref() != Some(exp))
            .count();
        println!("{name}\t{broken} из {}", all.len());
        // О3 (`/Matte`) нотация сцен не выражает — модульный тест ядра ниже и A5.
        if broken == 0 && !name.starts_with("О3") {
            missed.push(*name);
        }
    }
    assert!(missed.is_empty(), "откат не ловится: {missed:?}");
}

/// О3 — модульно: ветка ошибки и ветка стандарта ядра `/Matte` дают разное там, где
/// стандарт это предсказывает (§11.6.5.3: c = m + (c′ − m)/α со знаком), и одно — там, где
/// c′ ≥ m (деление со знаком и без знака совпадают), и это одно — ISO в `f64`.
#[test]
fn matte_kernel() {
    use ifpdf_blend::{Ink, Layout, Mode, Params, Rect, Source, Stack, Work};
    // Изображение K `ink` со своей маской μ = `mu` и `/Matte` K `matte` на белой странице;
    // выход — пластина K.
    let run = |rules: Rules, mu: u16, matte: u16, ink: u16| -> u16 {
        let mut w = Work::new(u64::MAX, u64::MAX);
        let page = Rect::new(0, 0, 1, 1);
        let layout = Layout {
            process: 4,
            spots: 0,
        };
        let mut st = Stack::<D16>::with_depth(page, layout, None, rules, &mut w).expect("стек");
        st.push_mask(page, None, &mut w).expect("маска");
        let gray = [mu];
        let src = Source::<D16> {
            ink: Ink::Const(&gray),
            alpha: 65535,
            shape: 65535,
            mode: Mode::Normal,
            overprint: None,
        };
        st.mark(0, 0, 1, &src, &mut w).expect("маска");
        let mask = st.pop_mask(false, &D16::identity(), &mut w).expect("маска");
        let p = Params::<D16> {
            isolated: true,
            knockout: false,
            alpha: 65535,
            mode: Mode::Normal,
        };
        st.push_group(page, p, None, &mut w).expect("группа");
        let ink = [0u16, 0, 0, ink];
        st.mark(
            0,
            0,
            1,
            &Source {
                ink: Ink::Const(&ink),
                ..src
            },
            &mut w,
        )
        .expect("изображение");
        st.pop_group_matte(Some(&mask), Some(&[0, 0, 0, matte]), None, &mut w)
            .expect("составление");
        st.finish(None, &mut w).expect("вывод")[3][0]
    };
    // c′ < m: `/Matte` K 1 (m = 65535), K c′ = 32896 (cv 8-битного 128), μ = 16384: по
    // стандарту c = 1 + (0,502 − 1)/0,25 < 0 → 0; gs делит без знака, ≈ μ.
    let (std, gs) = (
        run(Rules::ENGINE, 16384, 65535, 32896),
        run(Rules::GS, 16384, 65535, 32896),
    );
    assert_eq!(std, 0, "по стандарту обрезка в 0");
    assert!(gs > 10000, "gs: деление без знака, K {gs}");
    let iso = 1.0 + (32896.0 / 65535.0 - 1.0) / (16384.0 / 65535.0);
    assert!(iso < 0.0);
    // c′ ≥ m: m = 16384, c′ = 32896, μ = 49152 — ветки совпадают; на белом выход α·c =
    // α·m + c′ − m (ISO в f64; μ после `/TR` на 257 узлах — 49151, разница < 1).
    let (std, gs) = (
        run(Rules::ENGINE, 49152, 16384, 32896),
        run(Rules::GS, 49152, 16384, 32896),
    );
    assert_eq!(std, gs, "c′ ≥ m: ветки совпадают");
    let (a, m, c1) = (49152.0 / 65535.0, 16384.0 / 65535.0, 32896.0 / 65535.0);
    let iso = 65535.0 * (a * (m + (c1 - m) / a));
    assert!(
        (f64::from(std) - iso).abs() <= 2.0,
        "K {std} против ISO {iso}"
    );
}

/// `/Matte` при разных профилях группы изображения и родителя (`research/27` §21.3, ветка
/// 1): снимается до перевода, на хранимых значениях (у серого — как есть), по стандарту и в
/// режиме gs — без ошибки О3 и без счёта. Серое изображение 0 (чёрное) с `/Matte [1]`,
/// μ = 16384: по стандарту c = 1 + (0 − 1)/0,25 < 0 → 0; ветка О3 дала бы почти белое.
#[test]
fn matte_before_convert_is_standard() {
    use ifpdf_blend::{Convert, Ink, Layout, Mode, Params, Rect, Source, Stack, Work};
    /// Серый в CMYK: K = 1 − серый.
    struct GrayToK;
    impl Convert<u16> for GrayToK {
        fn convert(&mut self, _from: u8, _to: u8, src: &[u16], dst: &mut [u16]) {
            let (pixels, _) = dst.as_chunks_mut::<4>();
            for (g, d) in src.iter().zip(pixels) {
                *d = [0, 0, 0, 65535 - g];
            }
        }
    }
    let run = |rules: Rules| -> (u16, [u64; GS_ERRORS]) {
        let mut w = Work::new(u64::MAX, u64::MAX);
        let page = Rect::new(0, 0, 1, 1);
        let layout = Layout {
            process: 4,
            spots: 0,
        };
        let mut st = Stack::<D16>::with_depth(page, layout, None, rules, &mut w).expect("стек");
        st.push_mask(page, None, &mut w).expect("маска");
        let gray = [16384u16];
        let src = Source::<D16> {
            ink: Ink::Const(&gray),
            alpha: 65535,
            shape: 65535,
            mode: Mode::Normal,
            overprint: None,
        };
        st.mark(0, 0, 1, &src, &mut w).expect("маска");
        let mask = st.pop_mask(false, &D16::identity(), &mut w).expect("маска");
        let p = Params::<D16> {
            isolated: true,
            knockout: false,
            alpha: 65535,
            mode: Mode::Normal,
        };
        let gray_layout = Layout {
            process: 1,
            spots: 0,
        };
        st.push_group(page, p, Some(gray_layout), &mut w)
            .expect("группа");
        let black = [0u16];
        st.mark(
            0,
            0,
            1,
            &Source {
                ink: Ink::Const(&black),
                ..src
            },
            &mut w,
        )
        .expect("изображение");
        st.pop_group_matte(Some(&mask), Some(&[65535]), Some(&mut GrayToK), &mut w)
            .expect("составление");
        let k = st.finish(None, &mut w).expect("вывод")[3][0];
        (k, w.gs_differs)
    };
    let (std, counts) = run(Rules::ENGINE);
    let (gs, gs_counts) = run(Rules::GS);
    assert_eq!(std, gs, "ветка 1: режим gs = стандарт");
    assert_eq!((counts[2], gs_counts[2]), (0, 0), "без счёта О3");
    // Серый 0 после `/Matte` по стандарту — 0 (обрезка), в CMYK — K 1 с альфой μ.
    assert!(std > 16000 && std < 16500, "K {std} ≈ μ");
}
