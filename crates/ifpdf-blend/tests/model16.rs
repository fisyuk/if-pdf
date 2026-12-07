//! Модель 16 бит против gs (A3 брифа S1-30): наборы шага 0 — ответ gs 10.08.0
//! (`psdcmyk16`, рецепт `gsref`, `docs/tasks/S1-30/method/s130_sets.py`) — ожидание.
//!
//! - С [`Rules::GS`] (все правила и ошибки gs) — побайтно на всех строках.
//! - С [`Rules::GS`] счёт ошибок — нули (ветки ошибок включены, считать нечего).
//! - С [`Rules::ENGINE`] (без ошибок О1–О11, по стандарту) отличия только там, где счёт
//!   ошибок > 0, и каждое уходит, если включить ошибки тех видов, чей счёт > 0.
//!
//! Восьмой набор — пробы шага 3 (`probes16.tsv`, `docs/tasks/S1-30/method/s130_probe.py`):
//! сцены разбора расхождений, ответ gs тем же рецептом.

use ifpdf_blend::scene::{model_depth, parse};
use ifpdf_blend::{D16, GS_ERRORS, Rules};

const SETS: [(&str, &str, usize); 8] = [
    ("pairs16", include_str!("pairs16.tsv"), 6480),
    ("random16", include_str!("random16.tsv"), 12000),
    ("fast16", include_str!("fast16.tsv"), 1200),
    ("overprint16", include_str!("overprint16.tsv"), 1800),
    ("masks16", include_str!("masks16.tsv"), 408),
    ("ais16", include_str!("ais16.tsv"), 300),
    ("fine16", include_str!("fine16.tsv"), 2000),
    ("probes16", include_str!("probes16.tsv"), 1699),
];

/// Строки набора: (вариант, сцена, ожидание).
fn rows(text: &str) -> Vec<(&str, &str, Vec<u16>)> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let exp = f[4]
                .split_whitespace()
                .map(|v| v.parse().expect("число"))
                .collect();
            (f[2], f[3], exp)
        })
        .collect()
}

fn model(scene: &str, rules: &Rules) -> Result<(Vec<u16>, [u64; GS_ERRORS]), String> {
    let sc = parse(scene).map_err(|e| e.to_string())?;
    let (v, work) = model_depth::<D16>(&sc, rules).map_err(|e| e.to_string())?;
    Ok((v, work.gs_differs))
}

fn check(name: &str, text: &str, count: usize) {
    let mut bad = Vec::new();
    let all = rows(text);
    assert_eq!(all.len(), count, "{name}: строк");
    for (variant, scene, exp) in &all {
        match model(scene, &Rules::GS) {
            Ok((got, counts)) if &got == exp && counts == [0; GS_ERRORS] => {}
            Ok((got, counts)) if &got == exp => {
                bad.push(format!("{variant} {scene}: в режиме gs счёт {counts:?}"))
            }
            Ok((got, _)) => bad.push(format!("{variant} {scene}: модель {got:?}, gs {exp:?}")),
            Err(e) => bad.push(format!("{variant} {scene}: {e}")),
        }
    }
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(
        bad.is_empty(),
        "{name}: {} из {count} не сошлись:\n{}",
        bad.len(),
        shown.join("\n")
    );
}

#[test]
fn pairs16() {
    let (n, t, c) = SETS[0];
    check(n, t, c);
}

#[test]
fn random16() {
    let (n, t, c) = SETS[1];
    check(n, t, c);
}

#[test]
fn fast16() {
    let (n, t, c) = SETS[2];
    check(n, t, c);
}

#[test]
fn overprint16() {
    let (n, t, c) = SETS[3];
    check(n, t, c);
}

#[test]
fn masks16() {
    let (n, t, c) = SETS[4];
    check(n, t, c);
}

#[test]
fn ais16() {
    let (n, t, c) = SETS[5];
    check(n, t, c);
}

#[test]
fn fine16() {
    let (n, t, c) = SETS[6];
    check(n, t, c);
}

#[test]
fn probes16() {
    let (n, t, c) = SETS[7];
    check(n, t, c);
}

/// Turns on the gs errors of kinds `kinds` (index i is О(i+1)) over [`Rules::ENGINE`]; index
/// [`GS_ERRORS`] — the gs rule of C8 (`luminosity_int`, S1-50 C8b).
fn with_errors(kinds: &[usize]) -> Rules {
    let mut r = Rules::ENGINE;
    for &k in kinds {
        match k {
            0 => r.gs_gray_buffer = true,
            1 => r.gs_mask_outside = true,
            2 => r.gs_matte = true,
            3 => r.gs_overprint_last = true,
            4 => r.gs_parent_shape = true,
            5 => r.gs_after_mask_ko = true,
            6 => r.gs_mask_skip = true,
            7 => r.gs_text_co = true,
            8 => r.gs_glyph_group = true,
            9 => r.gs_text_stroke_op = true,
            10 => r.gs_stroke_ca = true,
            11 => r.gs_image_co = true,
            12 => r.gs_softlight16 = true,
            _ => r.luminosity_int = true,
        }
    }
    r
}

/// Работа (`Rules::ENGINE`): отличие от gs только при счёте О1–О11 > 0; ошибки видов
/// с ненулевым счётом, включённые обратно (и виды, чей счёт открылся после них), возвращают
/// ответ gs. Таблица «вид — сцены».
#[test]
fn engine_differs_only_by_counted_errors() {
    let mut per_kind = [0usize; GS_ERRORS];
    let mut c8_scenes = 0;
    let mut differ = 0;
    let mut bad = Vec::new();
    let mut total = 0;
    for (name, text, _) in SETS {
        for (variant, scene, exp) in rows(text) {
            total += 1;
            let (got, counts, c8) = model_c8(scene, &Rules::ENGINE).expect("модель");
            if got == exp {
                continue;
            }
            differ += 1;
            // S1-50 C8b: a C8 count > 0 also allows a difference; the gs rule of C8 goes back
            // on with the counted errors (index `GS_ERRORS` of `with_errors`).
            let mut kinds: Vec<usize> = (0..GS_ERRORS).filter(|&k| counts[k] > 0).collect();
            for &k in &kinds {
                per_kind[k] += 1;
            }
            if c8 > 0 {
                c8_scenes += 1;
                kinds.push(GS_ERRORS);
            }
            if kinds.is_empty() {
                bad.push(format!("{name} {variant} {scene}: отличие без счёта"));
                continue;
            }
            // Ошибка может открыть другую (каскад: О5 меняет форму, и пропуск становится
            // «вне формы» — О7, `research/27` §21.4): включаем виды, чей счёт > 0 при уже
            // включённых, до неподвижной точки.
            let back = loop {
                let (back, more) = model(scene, &with_errors(&kinds)).expect("модель");
                let fresh: Vec<usize> = (0..GS_ERRORS)
                    .filter(|&k| more[k] > 0 && !kinds.contains(&k))
                    .collect();
                if fresh.is_empty() {
                    break back;
                }
                kinds.extend(fresh);
            };
            if back != exp {
                bad.push(format!(
                    "{name} {variant} {scene}: с ошибками {kinds:?} {back:?}, gs {exp:?}"
                ));
            }
        }
    }
    println!(
        "ENGINE ≠ gs: {differ} из {total}; по видам О1–О11 (сцены): {per_kind:?}; C8 count > 0: \
         {c8_scenes}"
    );
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(bad.is_empty(), "{}:\n{}", bad.len(), shown.join("\n"));
}

/// Сцены SoftLight (бриф S1-49, посадка 1): §15 (`scenes.tsv`) и новые — плашка, группа
/// изолированная и выбивающая, `ca 0.5`. Те же записи рисует A3 (`ifpdf-render`,
/// `transparency.rs`, семейство «SL»).
pub const SOFTLIGHT_NEW: [&str; 6] = [
    "f(X); g[f(Z); I SoftLight]",
    "f(X); g[f(K½); f(Z, SoftLight); I]",
    "f(X); g[f(Z, ca 0.6); f(M, SoftLight); ¬I K]",
    "f(X); g[f(Z, ca 0.6); f(M, ca 0.5, SoftLight); I K]",
    "f(n[51 102 153 25 128 0]); f(n[230 60 90 30 204 0], SoftLight)",
    "f(X); g[f(Z); I ca 0.5 SoftLight]",
];

/// SoftLight 16 бит (бриф S1-49, посадка 1): работа отличается от режима gs только при
/// счёте О13 > 0, и правило gs О13, включённое поверх работы, возвращает выход режима gs;
/// других видов ошибок сцены SoftLight не дают.
#[test]
fn softlight16_differs_only_by_o13() {
    let scenes: Vec<&str> = include_str!("scenes.tsv")
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains("SoftLight"))
        .filter_map(|l| l.split('\t').nth(1))
        .chain(SOFTLIGHT_NEW)
        .collect();
    assert_eq!(scenes.len(), 12);
    let mut differ = 0;
    for scene in scenes {
        let (gs, gs_counts) = model(scene, &Rules::GS).expect("модель");
        let (own, counts) = model(scene, &Rules::ENGINE).expect("модель");
        assert_eq!(gs_counts, [0; GS_ERRORS], "{scene}");
        let others: u64 = counts.iter().take(12).sum();
        assert_eq!(others, 0, "{scene}: {counts:?}");
        if own != gs {
            differ += 1;
            assert!(counts[12] > 0, "{scene}: отличие без счёта О13");
            let (back, _) = model(scene, &with_errors(&[12])).expect("модель");
            assert_eq!(back, gs, "{scene}");
        }
        println!("{scene}: О13 {}, свой {own:?}, gs {gs:?}", counts[12]);
    }
    assert!(
        differ > 0,
        "ни одна сцена SoftLight не различает работу и gs"
    );
}

/// Модель 16 бит: выход, счёт ошибок gs и счёт Ц8 (`Work::luminosity_differs`).
fn model_c8(scene: &str, rules: &Rules) -> Result<(Vec<u16>, [u64; GS_ERRORS], u64), String> {
    let sc = parse(scene).map_err(|e| e.to_string())?;
    let (v, work) = model_depth::<D16>(&sc, rules).map_err(|e| e.to_string())?;
    Ok((v, work.gs_differs, work.luminosity_differs))
}

/// T5 (б) Ц8а брифа S1-50-C8: работа с неразделимыми режимами по ISO 32000-2 §11.3.5.3
/// (`luminosity_int` выключено) отличается от ответа gs только при счёте О1–О13 > 0 или
/// счёте Ц8 > 0. Таблица «набор — сцены с отличием, со счётом Ц8».
#[test]
fn iso_differs_only_by_counted() {
    let iso = Rules {
        luminosity_int: false,
        ..Rules::ENGINE
    };
    let mut bad = Vec::new();
    let mut counted_all = 0;
    for (name, text, _) in SETS {
        let (mut differ, mut counted, mut n) = (0, 0, 0);
        for (variant, scene, exp) in rows(text) {
            n += 1;
            let (got, counts, c8) = model_c8(scene, &iso).expect("модель");
            if c8 > 0 {
                counted += 1;
            }
            if got == exp {
                continue;
            }
            differ += 1;
            if counts == [0; GS_ERRORS] && c8 == 0 {
                bad.push(format!("{name} {variant} {scene}: отличие без счёта"));
            }
        }
        println!("{name}: сцен {n}, ISO ≠ gs {differ}, счёт Ц8 > 0 {counted}");
        counted_all += counted;
    }
    assert!(counted_all > 0, "ни одной сцены со счётом Ц8");
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(bad.is_empty(), "{}:\n{}", bad.len(), shown.join("\n"));
}
