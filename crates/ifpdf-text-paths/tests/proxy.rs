//! Шаг 0 П1 (бриф S1-55, Р10): прокси допуска — пластины исходника против выхода gs
//! `-dNoOutputFonts` на 300 dpi по случаям (б); П2 (п. 5) — по случаям (а) П2 и узорам
//! на 72 и 300 dpi. Замер, не проверка: запуск
//! `cargo test -p ifpdf-text-paths --test proxy -- --ignored --nocapture`.
mod support;

use support::{case, ink, open, try_edge};

/// Случаи (б) П1 и П2–П3 — пары «наш — gs», где gs и стандарт сходятся (Р10).
pub const PAIRS: [&str; 25] = [
    "fill",
    "fill-twice",
    "quote",
    "tj-kern",
    "rise-scale",
    "tm-rot",
    "ctm",
    "cid-h",
    "cid-v",
    "clip7",
    "clip4",
    "marked",
    "gs-in-bt",
    "form",
    "annot",
    "pattern",
    "t1",
    "t1-skew",
    "cff-2048",
    "cid-fdarray",
    "t3",
    "t3-stroke",
    "t3-d1color",
    "t3-d0big",
    "mixed",
];

#[test]
#[ignore]
fn source_against_gs_at_300_dpi() {
    let src = open(&std::fs::read(support::fixture("cases.pdf")).unwrap());
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut worst = 0;
    for name in PAIRS {
        let c = case(name);
        let (far, count) = match try_edge(&src, c.first, &gs, c.first, 300) {
            Ok(v) => v,
            Err(e) => {
                println!("{name}\tрендер: {e}");
                continue;
            }
        };
        let far72 = try_edge(&src, c.first, &gs, c.first, 72).map_or(0, |v| v.0);
        let ink = ink(&src, c.first, 300);
        println!("{name}\tE={far}\tотлично={count}\tзакрашено={ink}\tE72={far72}");
        worst = worst.max(far);
    }
    println!("наибольшее E={worst}");
}

/// Случаи (а) П2 (с узорами `pattern`, `pattern-cell`, `pattern-ctx`, `pattern-tr6`).
pub const P2: [&str; 16] = [
    "stroke-tz",
    "fillstroke",
    "clip7",
    "clip4",
    "clip5",
    "note2",
    "dash",
    "clip-spaces",
    "clip-mixed",
    "clip-cm",
    "clip-ctx",
    "pattern-tr6",
    "pattern",
    "pattern-cell",
    "pattern-ctx",
    "hidden-clip7",
];

/// П2, п. 5: прокси «исходник — выход gs» по всем страницам случая, 72 и 300 dpi.
#[test]
#[ignore]
fn p2_source_against_gs() {
    let src = open(&std::fs::read(support::fixture("cases.pdf")).unwrap());
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    for name in P2 {
        let c = case(name);
        for p in c.first..c.first + c.pages {
            let at = |dpi| match try_edge(&src, p, &gs, p, dpi) {
                Ok((far, count)) => format!("{far}\t{count}"),
                Err(e) => format!("рендер: {e}\t-"),
            };
            println!(
                "{name}\tстр. {}\tE72={}\tE300={}\tзакрашено={}",
                p - c.first + 1,
                at(72),
                at(300),
                ink(&src, p, 300)
            );
        }
    }
}

/// Новые случаи П3 (шаг 0.4).
pub const P3: [&str; 7] = [
    "t3-hidden",
    "t3-stencil",
    "t3-d1image",
    "t3-d1out",
    "t3-d0w",
    "t3-clip-mixed",
    "t3-space",
];

/// П3, шаг 0.5: прокси «исходник — выход gs» по новым случаям, 72 и 300 dpi; пластины
/// `ifpdf-render` исходника: чернила изображения не-маски `t3-d1image` вне `re f` (стр. x
/// 26–42, y 108–124 pt) и рисования `t3-d1out` за рамкой `d1` (x 54–90, y 60–140 pt и y
/// 104–140 pt) — сумма отсчётов всех пластин на 72 dpi.
#[test]
#[ignore]
fn p3_source_against_gs() {
    let src = open(&std::fs::read(support::fixture("cases.pdf")).unwrap());
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    for name in P3 {
        let p = case(name).first;
        let at = |dpi| match try_edge(&src, p, &gs, p, dpi) {
            Ok((far, count)) => format!("{far}\t{count}"),
            Err(e) => format!("рендер: {e}\t-"),
        };
        println!(
            "{name}\tE72={}\tE300={}\tзакрашено={}",
            at(72),
            at(300),
            ink(&src, p, 300)
        );
    }
    // Сумма отсчётов пластин в прямоугольнике страницы (pt, начало внизу), 72 dpi.
    let sum = |name: &str, x: [usize; 2], y: [usize; 2]| -> u64 {
        support::plates(&src, case(name).first, 72)
            .iter()
            .map(|(_, s, w, h)| {
                let mut t = 0u64;
                for row in h - y[1]..h - y[0] {
                    for col in x[0]..x[1] {
                        t += u64::from(s[row * w + col]);
                    }
                }
                t
            })
            .sum()
    };
    println!(
        "t3-d1image: изображение вне re f — {}",
        sum("t3-d1image", [26, 42], [108, 124])
    );
    println!(
        "t3-d1out: за рамкой d1 — {} (x), {} (y)",
        sum("t3-d1out", [54, 90], [60, 140]),
        sum("t3-d1out", [10, 90], [104, 140])
    );
}
