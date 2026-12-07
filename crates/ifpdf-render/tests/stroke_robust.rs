//! A6 обводки: устойчивость (бриф S1-24). Без паники, итог — `Ok` или `Err`.
//!
//! - `random_strokes` — 100 000 случайных обводок в release, 1 000 в debug (`ci.yml`
//!   гоняет debug: переполнение целых — паника, она и ловится, Р13); пределы обводки и
//!   работы снижены (ниже), поведение при умолчаниях — `stroke_bombs.rs`;
//! - `byte_replacements` — замены байта содержимого пяти страниц синтетики обводки,
//!   10 000 позиций на файл (как A4 S1-12);
//! - «черновик» `prod-1…3` при 72 и 300 dpi — `draft_of_prod_files` в `tests/robust.rs`
//!   S1-14 (обводка там теперь рисуется).
//!
//! Catches: a panic or an unexpected error code of the stroke code on hostile strokes; axes:
//! resolution — the stroke-adjust branch below 150 dpi and the one without it, «huge» pages —
//! the integer arithmetic of far numbers, draft — the draft path.

mod common;

use common::*;
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, render};

/// Рендер первой страницы: открытие и рендер могут отказать, но не упасть.
fn exercise(bytes: &[u8], options: &Options) -> Option<Result<String, String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    Some(
        render(&doc, &page, options)
            .map(|r| plates_hash(&to_gsref(&r.plates)))
            .map_err(|e| e.code().to_string()),
    )
}

thread_local! {
    /// «Дикая» страница — каждая четвёртая: числа за 2³² по модулю (gs читает их с
    /// сообщением, `research/21` §1.1), неверные и дробные коды `J`, `j`, пунктир с
    /// отрицательным элементом или из нулей, операторы пути без текущей точки. На ней
    /// gs пропускает оператор с сообщением, и страница отказывает «Илья» (Г); на прочих
    /// этого нет, иначе до рисования не доходила бы почти ни одна.
    static HUGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Число десятичной записью, |v| до 10³⁰ (на страницах `HUGE`; на прочих — до 10⁹).
fn number(rng: &mut Lcg) -> String {
    match rng.below(7) {
        0 => format!("{}", rng.below(200) as i64 - 50),
        1 | 2 => format!("{:.3}", rng.unit() * 40.0 - 10.0),
        3 if HUGE.get() => format!("{:.0}", (rng.unit() - 0.5) * 1e30),
        3 | 4 => format!("{:.0}", (rng.unit() - 0.5) * 2e9),
        5 => format!("-{:.9}", rng.unit()),
        _ => format!("{:.7}", rng.unit() * 1e7),
    }
}

/// Небольшое неотрицательное: толщина, элементы пунктира.
fn size(rng: &mut Lcg) -> String {
    match rng.below(6) {
        0 => "0".into(),
        1 => format!("{:.4}", rng.unit() * 0.01),
        2 | 3 => format!("{:.3}", rng.unit() * 8.0),
        4 => format!("{:.0}", rng.unit() * 1e6),
        _ => number(rng).trim_start_matches('-').to_string(),
    }
}

const STROKE: [&str; 6] = ["S", "s", "B", "B*", "b", "b*"];

/// CTM: обычные, вырожденные, почти вырожденные и дающие ∞ и NaN во `f32`.
fn ctm(rng: &mut Lcg) -> String {
    let m: Vec<String> = match rng.below(5) {
        0 => vec!["0", "0", "0", "0", "5", "5"]
            .into_iter()
            .map(String::from)
            .collect(),
        1 => vec![
            "1".into(),
            "0.0000001".into(),
            "10000000".into(),
            "1".into(),
            number(rng),
            number(rng),
        ],
        // 10⁹ пять раз — 10⁴⁵: во `f32` ∞, дальше и NaN (число за 2³² gs прочёл бы с
        // сообщением, и страница отказала бы «Илья»).
        2 => return "1000000000 0 0 1000000000 0 0 cm ".repeat(5),
        _ => (0..6).map(|_| number(rng)).collect(),
    };
    format!("{} cm ", m.join(" "))
}

/// Пунктир: тысячи элементов, нули, огромные фазы, отрицательные (Г).
fn dash(rng: &mut Lcg) -> String {
    let n = match rng.below(4) {
        0 => 0,
        1 => 1 + rng.below(4),
        2 => 1000 + rng.below(3000),
        _ => 2 + rng.below(8),
    };
    let mut items = Vec::new();
    for _ in 0..n {
        items.push(match rng.below(4) {
            0 => "0".to_string(),
            1 if HUGE.get() && rng.below(64) == 0 => "-1".to_string(),
            _ => size(rng),
        });
    }
    // Пунктир из нулей (Г) — только на «дикой» странице.
    if !HUGE.get() && !items.is_empty() && items.iter().all(|v| v.parse::<f64>() == Ok(0.0)) {
        items.push("1".into());
    }
    let phase = match rng.below(4) {
        0 => "0".to_string(),
        1 if HUGE.get() => format!("{:.0}", rng.unit() * 1e20),
        1 => format!("{:.0}", rng.unit() * 2e9),
        _ => number(rng),
    };
    format!("[{}] {phase} d ", items.join(" "))
}

/// Одна случайная обводка с параметрами линии, путём и, иногда, обтравкой.
fn random_stroke(rng: &mut Lcg) -> String {
    let mut s = String::from("q ");
    if rng.below(3) == 0 {
        s.push_str(&ctm(rng));
    }
    if rng.below(4) == 0 {
        s.push_str(&format!("{} i ", size(rng)));
    }
    if rng.below(3) == 0 {
        s.push_str(["/SA1 gs ", "/SA0 gs ", "/FL gs ", "/LN gs "][rng.below(4) as usize]);
    }
    s.push_str(&format!("{} w ", size(rng)));
    // Все коды, в том числе неверные и дробные (Г).
    // Все коды: верные (`J` 0…3, `j` 0…4), на «дикой» странице — и неверные, дробные.
    let mut code = |valid: u64| {
        if HUGE.get() && rng.below(4) == 0 {
            ["5", "-1", "1.5", "1.0"][rng.below(4) as usize].to_string()
        } else {
            rng.below(valid).to_string()
        }
    };
    let (cap, join) = (code(4), code(5));
    s.push_str(&format!("{cap} J {join} j "));
    s.push_str(&format!("{:.3} M ", rng.unit().powi(4) * 1e6));
    if rng.below(2) == 0 {
        s.push_str(&dash(rng));
    }
    if rng.below(8) == 0 {
        s.push_str(&format!(
            "{} {} {} {} re W n ",
            number(rng),
            number(rng),
            size(rng),
            size(rng)
        ));
    }
    // Путь начинается с `m`; на «дикой» странице — не всегда.
    let start = !HUGE.get() || rng.below(4) != 0;
    for i in 0..1 + rng.below(8) {
        let (op, n) = match rng.below(9) {
            _ if i == 0 && start => ("m", 2),
            0 => ("m", 2),
            1..=3 => ("l", 2),
            4 => ("c", 6),
            5 => ("v", 4),
            6 => ("y", 4),
            7 => ("re", 4),
            _ => ("h", 0),
        };
        for _ in 0..n {
            s.push_str(&number(rng));
            s.push(' ');
        }
        s.push_str(op);
        s.push(' ');
    }
    s.push_str(STROKE[rng.below(6) as usize]);
    s.push_str(" Q ");
    s
}

const RESOURCES: &str = "/ExtGState << /SA1 << /SA true >> /SA0 << /SA false >> /FL << /FL \
                         0.2 >> /LN << /LW 3 /LC 1 /LJ 2 /ML 1.5 /D [[2 1] 0.5] >> >>";

/// Resolutions (S1-81-P5, step 4): 72 and 150 dpi, one on each side of the 150-dpi
/// stroke-adjust threshold — the one place where the stroke code reads the scale beyond the
/// matrix (audit A). The former third resolution, 300 dpi, took ≈ 90 % of the test time in
/// debug (26 of 29 s, `docs/tasks/S1-81-P5/measurements.md`) and reaches no other branch.
#[test]
fn random_strokes() {
    let pages = if cfg!(debug_assertions) { 100 } else { 10_000 };
    let mut rng = Lcg(0x5124_a6a6);
    let (mut ok, mut failed) = (0, 0);
    let mut codes = std::collections::BTreeMap::<String, usize>::new();
    for k in 0..pages {
        HUGE.set(k % 4 == 0);
        let mut content = String::from("0 G ");
        for _ in 0..10 {
            content.push_str(&random_stroke(&mut rng));
        }
        let mut options = Options::new([72, 150][k % 2]);
        // Пределы обводки и работы снижены: при умолчаниях одна обводка с толщиной 10⁸ pt и
        // дальними точками идёт минуты до `Limit` (`stroke_bombs.rs`,
        // `wide_far_round_curve`), и 100 000 обводок не прошли бы. Арифметика крайних
        // чисел — до проверки предела, её проверка не слабеет.
        options.limits.stroke_segments = 1 << 18;
        options.limits.stroke_edges = 1 << 20;
        options.limits.stroke_thin_pixels = 1 << 22;
        options.limits.work = 1 << 26;
        options.draft = k % 5 == 4;
        let mut pdf = Pdf::new("0 0 20 20", &content);
        pdf.resources = RESOURCES.into();
        match exercise(&pdf.bytes(), &options).expect("файл открывается") {
            Ok(_) => ok += 1,
            Err(code) => {
                assert!(
                    code == "render.limit"
                        || code == "render.not_ready"
                        || code.starts_with("pdf."),
                    "страница {k}: {code}"
                );
                failed += 1;
                *codes.entry(code).or_default() += 1;
            }
        }
    }
    eprintln!("случайные обводки: страниц {pages} по 10, Ok {ok}, отказ {failed}: {codes:?}");
    assert!(ok > pages / 4, "Ok {ok} из {pages}");
}

/// Замены байта распакованного содержимого (как A4 S1-12): 10 000 позиций на файл.
#[test]
fn byte_replacements() {
    const REPLACEMENTS: [u8; 6] = [0x00, b'(', b'[', b'<', b'9', b'/'];
    let files = [
        "0 G 4 w 1 J 1 j 10 10 m 50 80 l 90 10 l S 2 w [6 3 1 3] 2 d 10 50 m 30 90 70 10 90 \
         50 c S",
        "q 0.96 0.28 -0.28 0.96 10 5 cm 0 G 3 w 0 j 2 M 10 10 m 60 12 l 10 14 l s Q 0 0 0 1 k \
         0.5 w 20 20 60 60 re B",
        "/SA1 gs 0 G 0.24 w 10.95 90 m 10.95 10 l S 12.95 90 m 12.95 10 l S 0 w 30 10 m 80 \
         90 l S",
        "/LN gs 1 0 0 0 K 30 30 m 70 30 l 70 70 l h 40 40 m 60 40 l 60 60 l h b* 20 80 m 80 \
         80 l S",
        "q 20.3 20.6 40 40 re W n 0 G 8 w 2 J [0 6] 0 d 10 50 m 90 50 l S Q 10 10 m 0 0 l S",
    ];
    let mut rng = Lcg(0x5124_b17e);
    for content in files {
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = RESOURCES.into();
        let count = if cfg!(debug_assertions) { 200 } else { 10_000 };
        for _ in 0..count {
            let mut mutated = pdf.clone();
            let at = rng.below(mutated.content.len() as u64) as usize;
            mutated.content[at] = REPLACEMENTS[rng.below(6) as usize];
            let _ = exercise(&mutated.bytes(), &Options::new(72));
        }
    }
}
