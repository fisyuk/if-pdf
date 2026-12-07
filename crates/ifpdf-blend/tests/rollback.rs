//! Откаты (A2 брифа S1-20): правило выключено — хотя бы один случай без gs ломается.
//! Ожидания — случаи §15 (`scenes.tsv`) и `sweeps.tsv`; gs не запускается.

use ifpdf_blend::Rules;
use ifpdf_blend::scene::{model, parse};

fn rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split('\t').collect())
        .collect()
}

fn values(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|v| v.parse().expect("число"))
        .collect()
}

/// Случаи §15 с ожиданием: (id, сцена, ожидание).
fn scenes() -> Vec<(String, String, Vec<u8>)> {
    rows(include_str!("scenes.tsv"))
        .into_iter()
        .filter(|r| r[2] != "-" && !r[1].contains("SoftLight"))
        .map(|r| (r[0].to_string(), r[1].to_string(), values(r[2])))
        .collect()
}

/// Сколько из случаев с данными id ломается при правилах `rules`.
fn broken(rules: Rules, ids: &[&str]) -> Vec<String> {
    let all = scenes();
    let mut out = Vec::new();
    for id in ids {
        let (_, scene, exp) = all
            .iter()
            .find(|(i, _, _)| i == id)
            .unwrap_or_else(|| panic!("нет случая {id}"));
        let got = model(&parse(scene).expect("сцена"), &rules).ok();
        if got.as_deref() != Some(exp.as_slice()) {
            out.push(id.to_string());
        }
    }
    out
}

fn range(prefix: &str, a: u32, b: u32) -> Vec<String> {
    (a..=b).map(|i| format!("{prefix}{i}")).collect()
}

fn check(name: &str, rules: Rules, ids: &[String]) {
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    assert!(
        broken(Rules::GS, &ids).is_empty(),
        "{name}: с правилами gs ломается"
    );
    let b = broken(rules, &ids);
    assert!(!b.is_empty(), "{name}: откат не ловится на {ids:?}");
    println!("{name}: ловят {}", b.join(", "));
}

fn off(f: impl FnOnce(&mut Rules)) -> Rules {
    let mut r = Rules::GS;
    f(&mut r);
    r
}

#[test]
fn group_alpha() {
    check(
        "альфа группы",
        off(|r| r.group_alpha = false),
        &["S8".into(), "S10".into(), "S12".into()],
    );
}

#[test]
fn complement() {
    check(
        "смешение в дополнении",
        off(|r| r.complement = false),
        &["S27".into(), "S31".into()],
    );
}

#[test]
fn luminosity_int() {
    check(
        "яркость 77/151/28",
        off(|r| r.luminosity_int = false),
        &range("S", 71, 86),
    );
}

#[test]
fn k_rule() {
    check(
        "K от источника или фона",
        off(|r| r.k_rule = false),
        &["S74".into(), "S86".into()],
    );
}

#[test]
fn spot_normal() {
    check(
        "плашка — Normal при шести режимах",
        off(|r| r.spot_normal = false),
        &range("S", 107, 118),
    );
}

#[test]
fn knockout_spots() {
    check(
        "выбивание: плашки всеми режимами",
        off(|r| r.knockout_spots = false),
        &["KS".into()],
    );
}

#[test]
fn knockout_normal() {
    let mut ids = range("S", 135, 150);
    ids.push("S155".into());
    ids.extend(range("KN", 1, 6));
    check(
        "своя формула Normal в выбивании",
        off(|r| r.knockout_normal = false),
        &ids,
    );
}

#[test]
fn decompose() {
    check(
        "раскомпозиция неизолированной",
        off(|r| r.decompose = false),
        &range("S", 119, 124),
    );
}

#[test]
fn bc_quant() {
    check(
        "/BC внутри ⌊⌋, вне — округление",
        off(|r| r.bc_quant = false),
        &["MK3b".into(), "MK9".into()],
    );
}

#[test]
fn luminosity_over_black() {
    check(
        "Luminosity: серый на чёрное",
        off(|r| r.luminosity_over_black = false),
        &["MK14".into()],
    );
}

#[test]
fn overprint_group() {
    check(
        "оверпринт с режимом — фон дважды",
        off(|r| r.overprint_group = false),
        &["O6".into()],
    );
}

#[test]
fn overprint_scale() {
    check(
        "CompatibleOverprint, шаг 4",
        off(|r| r.overprint_scale = false),
        &["O15".into()],
    );
}

#[test]
fn fast_path() {
    check(
        "быстрый путь в краске",
        off(|r| r.fast_path = false),
        &["F1a".into()],
    );
}

/// `D`, `M`, `U` с +128 и `L` в 16.16 — ловит `sweeps.tsv`.
#[test]
fn rounding() {
    let rules = off(|r| r.rounding = false);
    let mut bad = 0;
    let mut n = 0;
    for r in rows(include_str!("sweeps.tsv")) {
        n += 1;
        let got = model(&parse(r[2]).expect("сцена"), &rules).ok();
        if got.as_deref() != Some(values(r[3]).as_slice()) {
            bad += 1;
        }
    }
    assert!(bad > 0, "откат округления не ловится");
    println!("округление: ловят {bad} из {n} сцен sweeps.tsv");
}

/// Ленивый фон: те же пластины, что у полной копии, а тронутая площадь, память и
/// работа — меньше (страница 200 × 200, группы на всю страницу, рисуется одна строка).
#[test]
fn lazy() {
    use ifpdf_blend::{Ink, Layout, Mode, Params, Rect, Source, Stack, Work};
    let run = |rules: Rules| {
        let mut work = Work::new(u64::MAX, u64::MAX);
        let page = Rect::new(0, 0, 200, 200);
        let mut st = Stack::with_rules(
            page,
            Layout {
                process: 4,
                spots: 1,
            },
            None,
            rules,
            &mut work,
        )
        .expect("стек");
        let bg = [40u8, 80, 120, 10, 200];
        let fg = [200u8, 10, 0, 90, 30];
        let src = |ink: &'static [u8], alpha, mode| Source {
            ink: Ink::Const(ink),
            alpha,
            shape: 255,
            mode,
            overprint: None,
        };
        for y in 0..200 {
            st.mark(
                y,
                0,
                200,
                &src(Box::leak(Box::new(bg)), 255, Mode::Normal),
                &mut work,
            )
            .expect("фон");
        }
        let g = |isolated, knockout| Params {
            isolated,
            knockout,
            alpha: 128,
            mode: Mode::Multiply,
        };
        st.push_group(page, g(false, false), None, &mut work)
            .expect("группа");
        st.push_group(page, g(false, true), None, &mut work)
            .expect("выбивающая");
        st.mark(
            50,
            10,
            60,
            &src(Box::leak(Box::new(fg)), 100, Mode::Screen),
            &mut work,
        )
        .expect("объект");
        st.pop_group(None, None, &mut work).expect("закрыть");
        st.pop_group(None, None, &mut work).expect("закрыть");
        let planes = st.finish(None, &mut work).expect("вывод");
        (planes, work)
    };
    let (a, wa) = run(Rules::GS);
    let (b, wb) = run(off(|r| r.lazy = false));
    assert_eq!(a, b, "пластины");
    assert!(
        wa.peak < wb.peak && wa.pixels < wb.pixels,
        "ленивый {wa:?}, полный {wb:?}"
    );
    println!(
        "ленивый фон: пик {} против {}, работа {} против {}",
        wa.peak, wb.peak, wa.pixels, wb.pixels
    );
}
