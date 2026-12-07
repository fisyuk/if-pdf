//! Синтетика `research/23` §10 без растра (бриф A2, «Перевод цвета»): каждый случай —
//! клетка-пиксель, интерпретатор даёт рисования, перевод цвета — значения и маску.
//! Ожидания — выход gs из §10 (8 бит / 16 бит), отступления — таблица A2.
mod common;

use common::cells::{BASE, Cell, cell, cell_own, equivalents, foreign, gray_curve, options};
use common::table::{CASES, PLATES, content};
use ifpdf_color::{ColorKind, Equivalent, Painted, Profiles, Reading};

/// Коды записей перевода цвета, которых ждёт случай (Р16); прочие случаи — без записей.
fn codes(id: &str, draft: bool, reading: Reading) -> Vec<&'static str> {
    let standard = reading == Reading::Standard;
    match id {
        // По стандарту при любом чтении (часть 4): gs иначе.
        "F07" | "F12" => vec!["pdf.by_standard"],
        "F11" | "F16" if !standard => vec!["pdf.content"],
        "F09" | "F11" | "F16" if draft => vec!["render.draft"],
        // A profile the engine does not process: its Device `/Alternate`, as gs paints it,
        // with a note in every mode (S1-50 C7; ISO 32000-2 Table 65).
        "R13" => vec!["pdf.content"],
        "F09" | "F11" | "F16" | "F17" if !draft => vec!["pdf.gs_repair"],
        "O04" | "O15" | "O17" | "O18" | "O19" => vec!["pdf.by_standard"],
        "R14" => vec!["pdf.gs_limit"],
        _ => Vec::new(),
    }
}

/// Пластины 8/16 бит по строке §10.
fn expected(text: &str) -> Vec<(&str, u8, u16)> {
    if text == "все 0" {
        return Vec::new();
    }
    text.split("; ")
        .map(|part| {
            let (name, values) = part.split_once(' ').expect("имя и значения");
            let (eight, sixteen) = values.split_once('/').expect("8/16");
            (
                name,
                eight.parse().expect("8 бит"),
                sixteen.parse().expect("16 бит"),
            )
        })
        .collect()
}

/// Сверка клетки с ожиданием: все пластины §10 и прочие плоскости.
fn check(id: &str, cell: &Cell, text: &str) -> Vec<String> {
    let want = expected(text);
    let mut errors = Vec::new();
    for plate in PLATES {
        let (eight, sixteen) = want
            .iter()
            .find(|(name, _, _)| *name == plate)
            .map_or((0, 0), |&(_, eight, sixteen)| (eight, sixteen));
        let cv = cell.plate(plate);
        if cv != sixteen || (cv >> 8) as u8 != eight {
            errors.push(format!(
                "{id}: {plate} {}/{cv}, ждали {eight}/{sixteen}",
                cv >> 8
            ));
        }
    }
    // Зарегистрированные плашки вне §10 (имена-префиксы `None` до шага 3) — 0.
    for (index, name) in cell.planes.spots().iter().enumerate() {
        let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
        if !PLATES.contains(&name.as_str()) && cell.pixel[4 + index] != 0 {
            errors.push(format!("{id}: плашка {name:?} {}", cell.pixel[4 + index]));
        }
    }
    errors
}

/// Ожидание строки [`GRAY_ROWS`] по стандарту, независимо от gs.
#[derive(Clone, Copy)]
enum Std {
    /// K = 1 − g листа DeviceGray, тон точен в f32: клетка равна клетке `0 0 0 (1 − g) k`.
    Tone(&'static str),
    /// Пластины константой (формат таблицы, «8 бит/16 бит»): K = 1 − g квантованием
    /// `quant.rs` от u = ⌊f32(1 − g)·65535⌋ — путём K у листа, путём C у запасного и базы
    /// Indexed (`measurements.md` S1-50, «Шаг 3, окончание», `dgc-page-g-dev`).
    Plates(&'static str),
    /// Своим профилем (связь lcms): константы набора нет — только «≠ gs» и счёт.
    Profile,
}

/// Случаи §10, ушедшие от gs по виду Ц1 (бриф S1-50, посадка 1, «Наборы с эталонами
/// gs»; вариант ожидания по строке): в таблице остаётся замер gs. По стандарту — клетка
/// ≠ таблице, точный под-счёт Ц1 > 0 на той глубине (8 или 16 бит), где расходится, и 0
/// на равной; с видом Ц1 в наборе (`gray_curve`) — = таблице. Второе поле — ожидание по
/// стандарту ([`Std`]; ISO 32000-2 §10.3.2 → §10.4.2.3; бриф, посадка 1, «Правило»).
const GRAY_ROWS: &[(&str, Std, &str)] = &[
    (
        "G06",
        Std::Profile,
        "ICCBased с байтами sGrey — своим профилем (§8.6.5.5, §10.3.1); gs — как DeviceGray",
    ),
    (
        "G08",
        Std::Tone("1"),
        "P: K = 1 − g без намерения; gs — кривая K по намерению",
    ),
    (
        "G09",
        // f32(1 − 0,003921569) → u 65278, путь K → 65279.
        Std::Plates("K 254/65279"),
        "P: K = 1 − g без намерения; gs — кривая K по намерению",
    ),
    (
        "G10",
        Std::Tone("0.9375"),
        "R: K = 1 − g; gs — кривая K (тон k/16)",
    ),
    (
        "G11",
        Std::Tone("0.9375"),
        "P: K = 1 − g; gs — кривая K по намерению",
    ),
    (
        "G12",
        Std::Tone("0.4375"),
        "R: K = 1 − g; gs — кривая K (тон k/16)",
    ),
    (
        "G13",
        Std::Tone("0.4375"),
        "P: K = 1 − g; gs — кривая K по намерению",
    ),
    (
        "G14",
        Std::Tone("0.5"),
        "S: K = 1 − g; gs — кривая K по намерению",
    ),
    (
        "G15",
        Std::Tone("0.4375"),
        "A: K = 1 − g; gs — кривая K (тон k/16)",
    ),
    (
        "G16",
        Std::Tone("0.4375"),
        "P из ExtGState: K = 1 − g; gs — кривая K по намерению",
    ),
    (
        "G17",
        Std::Tone("0.9375"),
        "A из ExtGState: K = 1 − g; gs — кривая K (тон k/16)",
    ),
    (
        "G18",
        Std::Tone("0.9375"),
        "неизвестное намерение → R: K = 1 − g; gs — кривая K",
    ),
    (
        "G19",
        Std::Tone("0.9375"),
        "R после P: K = 1 − g; gs — кривая K (тон k/16)",
    ),
    (
        "G20",
        // Запасное (функция-тождество) g = 0,25: u = ⌊0,75·65535⌋ = 49151, путь C → 49151.
        Std::Plates("K 191/49151"),
        "P, запасное DeviceGray: K = 1 − g; gs — кривая K по намерению",
    ),
    (
        "G22",
        // Запись 128: f32(1 − 128/255) → u 32638, путь C → 32637 (точное 127/255 — 32639);
        // потеря единицы на ⌊f32(1 − g)·65535⌋ перед путём C — строка `docs/QUEUE.md`
        // «S1-50 (посадка 1, двойник Ц1): потеря единицы на пути C» (2026-12-04).
        Std::Plates("K 127/32637"),
        "P, база Indexed DeviceGray: K = 1 − g; gs — кривая K по намерению",
    ),
    (
        "I11",
        // Как G22: u 32638, путь C → 32637; от намерения не зависит. Правило то же, что у
        // gs при R: кривая gs даёт точное 127/255 — 32639; ≠ gs — только потеря на
        // ⌊f32(1 − g)·65535⌋ перед путём C (строка `QUEUE.md` у G22).
        Std::Plates("K 127/32637"),
        "R, база Indexed DeviceGray, запись 128/255: K = 1 − g = 127/255 (кривая gs при R — \
         то же, 32639); ≠ gs в 16 битах — потеря единицы на ⌊f32(1 − g)⌋ перед путём C",
    ),
];

/// Случаи §10, ушедшие от gs по видам Ц2, Ц3 (бриф S1-50, посадка 2; вариант ожидания по
/// строке, как [`GRAY_ROWS`]): в таблице остаётся замер gs. По стандарту — клетка ≠
/// таблице, счёт вида > 0 на той глубине (8 или 16 бит), где расходится, и 0 на равной;
/// с видом в наборе — = таблице, счёт 0. Значения по стандарту — константами сцен 7–8 в
/// `ifpdf-render/tests/color_standard.rs`. Нейтрали Lab D65 (R05–R07, O22) после Bradford
/// остаются нейтралями — «совпал», счёт 0.
const KIND_ROWS: &[(&str, ColorKind, &str)] = &[
    (
        "G07",
        ColorKind::Cal,
        "CalGray D65, γ 2,2: профиль v4.4 (Bradford, `para`; §8.6.5.2, ICC.1:2022); gs — \
         `curv` u8Fixed8 отбрасыванием и CAT02",
    ),
    (
        "R08",
        ColorKind::LabWhite,
        "Lab D65 (50 100 −100): Bradford к D50 PCS (§8.6.5.4, ICC.1:2022 прил. E); gs — Lab \
         как D50",
    ),
    (
        "R09",
        ColorKind::Cal,
        "CalRGB D65, γ 2,2: профиль v4.4; gs — `curv` u8Fixed8 и CAT02 (8 бит = gs, 16 бит ≠)",
    ),
];

/// Счёт вида Ц2 или Ц3 клетки (места 8 и 16 бит).
fn kind_count(cell: &Cell, kind: ColorKind) -> [u64; 2] {
    match kind {
        ColorKind::LabWhite => cell.spent.lab_white,
        ColorKind::Cal => cell.spent.cal,
        other => panic!("вид {other:?} вне KIND_ROWS"),
    }
}

/// Строка, ушедшая по Ц2 или Ц3 (`KIND_ROWS`): по стандарту ≠ gs со счётом вида на
/// глубине расхождения, с видом в наборе — = таблице и счёт 0.
fn kind_row(
    id: &str,
    case: &str,
    text: &str,
    kind: ColorKind,
    cell_std: &Cell,
    options: &ifpdf_color::Options,
) -> Vec<String> {
    let mut errors = Vec::new();
    let depths = differs(cell_std, text);
    if depths == [false; 2] {
        errors.push(format!("{id}: по стандарту = gs, а строка в KIND_ROWS"));
    }
    let count = kind_count(cell_std, kind);
    if depths.map(u64::from) != count.map(|n| n.min(1)) {
        errors.push(format!(
            "{id}: расхождение 8/16 бит {depths:?}, счёт {kind:?} {count:?}"
        ));
    }
    let with_kind = ifpdf_color::Options {
        color_gs: options.color_gs.with(kind),
        ..options.clone()
    };
    let gs = cell(&content(id, case), &with_kind).expect("клетка");
    errors.extend(
        check(id, &gs, text)
            .into_iter()
            .map(|e| format!("{e} (вид {kind:?} в наборе)")),
    );
    if kind_count(&gs, kind) != [0; 2] {
        errors.push(format!(
            "{id}: счёт {kind:?} с видом в наборе {:?}",
            gs.spent
        ));
    }
    errors
}

/// Расходится ли клетка с ожиданием §10 на глубине 8 и 16 бит.
fn differs(cell: &Cell, text: &str) -> [bool; 2] {
    let want = expected(text);
    let mut out = [false; 2];
    for plate in PLATES {
        let (eight, sixteen) = want
            .iter()
            .find(|(name, _, _)| *name == plate)
            .map_or((0, 0), |&(_, eight, sixteen)| (eight, sixteen));
        let cv = cell.plate(plate);
        out[0] |= (cv >> 8) as u8 != eight;
        out[1] |= cv != sixteen;
    }
    out
}

/// Строка, ушедшая по Ц1 (`GRAY_ROWS`): по стандарту ≠ gs со счётом на глубине
/// расхождения, с `gray_curve` — = таблице, лист DeviceGray — как `0 0 0 (1 − g) k`.
fn gray_row(
    id: &str,
    case: &str,
    text: &str,
    want: Std,
    cell_std: &Cell,
    options: &ifpdf_color::Options,
) -> Vec<String> {
    let mut errors = Vec::new();
    let depths = differs(cell_std, text);
    if depths == [false; 2] {
        errors.push(format!("{id}: по стандарту = gs, а строка в GRAY_ROWS"));
    }
    if depths.map(u64::from) != cell_std.spent.gray_exact.map(|n| n.min(1)) {
        errors.push(format!(
            "{id}: расхождение 8/16 бит {depths:?}, точный счёт Ц1 {:?}",
            cell_std.spent.gray_exact
        ));
    }
    if let Std::Plates(plates) = want {
        errors.extend(
            check(id, cell_std, plates)
                .into_iter()
                .map(|e| format!("{e} (по стандарту)")),
        );
    }
    if let Std::Tone(k) = want {
        let device = cell(&format!("q 0 0 0 {k} k 0 0 1 1 re f Q"), options).expect("клетка");
        for plate in PLATES {
            if cell_std.plate(plate) != device.plate(plate) {
                errors.push(format!(
                    "{id}: {plate} {} ≠ {} у `0 0 0 {k} k`",
                    cell_std.plate(plate),
                    device.plate(plate)
                ));
            }
        }
    }
    let gs = cell(&content(id, case), &gray_curve(options.clone())).expect("клетка");
    errors.extend(
        check(id, &gs, text)
            .into_iter()
            .map(|e| format!("{e} (gray_curve)")),
    );
    if gs.spent.gray_exact != [0; 2] || gs.spent.gray_first != [0; 2] {
        errors.push(format!("{id}: счёт Ц1 при gray_curve {:?}", gs.spent));
    }
    errors
}

fn run_all(profiles: &std::sync::Arc<Profiles>, draft: bool, reading: Reading) -> Vec<String> {
    let options = options(profiles.clone(), draft, reading);
    let mut errors = Vec::new();
    for &(id, case, text) in CASES {
        // N05 (DeviceN `[/No /Non]`, К2) и P01 (пустое имя, К3): имя — предмет строки, по
        // стандарту — свои пластины (S1-50 Ц5а), из набора с эталонами gs ушли —
        // [`names_a_by_standard`].
        if matches!(id, "N05" | "P01") {
            continue;
        }
        let cell = cell(&content(id, case), &options).expect("клетка без ошибки");
        let refused = cell.painted.contains(&Painted::Refused);
        let gs_refusal = matches!(id, "F09" | "F17")
            || (reading == Reading::Standard && matches!(id, "F11" | "F16"));
        if refused != (gs_refusal && !draft) {
            errors.push(format!("{id}: отказ {refused}, {:?}", cell.notes.repairs));
        }
        if cell.painted.contains(&Painted::Unready) {
            errors.push(format!("{id}: неготовый вид {:?}", cell.notes.skipped));
        }
        // Починки интерпретатора: только O27 (`/OPM 2`, Г).
        let repaired = !cell.outcome.repairs.is_empty();
        if repaired != (id == "O27") {
            errors.push(format!("{id}: починки {:?}", cell.outcome.repairs));
        }
        // `convert` без флага = `paint` (Контракт: R7, R9).
        for mismatch in &cell.mismatches {
            errors.push(format!("{id}: {mismatch}"));
        }
        // Обычный режим при отказе: пиксель не проверяется (страница не рисуется).
        // F07 по стандарту (С1): значение без замера — отношение к F06 и F01 в
        // `function.rs`, `order3_encode_applies`.
        if !refused && id != "F07" {
            let text = match id {
                // «Черновик»: ошибка создания функции — рисование пропущено (Р11).
                "F11" | "F16" if reading == Reading::Standard => "все 0",
                _ => by_standard(id).unwrap_or(text),
            };
            let kind_row_of = KIND_ROWS.iter().find(|row| row.0 == id);
            match (GRAY_ROWS.iter().find(|row| row.0 == id), kind_row_of) {
                (Some(&(_, want, _)), _) => {
                    errors.extend(gray_row(id, case, text, want, &cell, &options));
                }
                (None, Some(&(_, kind, _))) => {
                    errors.extend(kind_row(id, case, text, kind, &cell, &options));
                }
                (None, None) => {
                    errors.extend(check(id, &cell, text));
                    // Строка «совпал» — без точного под-счёта Ц1 (бриф S1-50, «Наборы с
                    // эталонами gs»).
                    if cell.spent.gray_exact != [0; 2] {
                        errors.push(format!(
                            "{id}: = gs, а точный счёт Ц1 {:?}",
                            cell.spent.gray_exact
                        ));
                    }
                }
            }
            // Вне `KIND_ROWS` — без счёта Ц2, Ц3 (посадка 2).
            if kind_row_of.is_none() && (cell.spent.lab_white != [0; 2] || cell.spent.cal != [0; 2])
            {
                errors.push(format!(
                    "{id}: вне KIND_ROWS, а счёт Ц2 {:?}, Ц3 {:?}",
                    cell.spent.lab_white, cell.spent.cal
                ));
            }
        }
        let want = codes(id, draft, reading);
        if cell.codes() != want {
            errors.push(format!("{id}: записи {:?}, ждали {want:?}", cell.codes()));
        }
    }
    errors
}

/// Значение по стандарту при любом чтении (часть 4, решение 2026-11-29 «стандарт
/// сильнее gs»): там, где gs стандарту противоречит, §10 хранит замер gs, а движок
/// рисует по пункту ISO 32000-1.
fn by_standard(id: &str) -> Option<&'static str> {
    Some(match id {
        // С2, §7.10.4: тип 3 на границе — правая подфункция, f₂(0) = 0,8 (путь C); gs —
        // левая, f₁(1) = 0,2 (C 51/13107).
        "F12" => "C 204/52428",
        // С9, §8.6.7: при OPM 1 плоскость сохраняет только тон 0,0 — C 0,00196 рисуется
        // (путь K: u = 128 → 128, как C 0,00197 в O05); gs сохраняет тон до 0,5/255
        // (C 255/65535 подложки).
        "O04" => "C 0/128; M 255/65535; SpotA 255/65535",
        // С10, §8.6.7: через запасное под OP рисуются процессные краски запасного (C 1, M,
        // Y, K — 0), плашка подложки SpotA сохранена; gs выбивает все плоскости
        // (C 255/65535 и только).
        "O15" => "C 255/65535; SpotA 255/65535",
        // С8, §8.6.7: OPM 1 не действует у Indexed — C, M, Y, K записи `IO`, как при OPM 0,
        // плашки сохранены. gs принимает индекс за C: индекс 0 — ничего, прочие — C (§10).
        // Запись 0 — (0; 1; 0; 0).
        "O17" => "M 255/65535; SpotA 255/65535",
        // Запись 1 — (1; 0; 0; 0).
        "O18" => "C 255/65535; SpotA 255/65535",
        // Запись 3 — (0; 0; 0; 128/255), путь C: 128·257.
        "O19" => "K 128/32896; SpotA 255/65535",
        _ => return None,
    })
}

/// S1-50 Ц5а (ISO 32000-2 §8.6.6.4: особые имена — только `All` и `None`): строки §10, где
/// имя (а) — предмет. P01 (Separation с пустым именем, 0,5) — своя пластина `""` (у gs —
/// запасное, K 127); N05 (DeviceN `[/No /Non]` 1 1) — пластины `No` и `Non` (у gs — «все 0»).
/// Процессные пластины пусты; на рисование — одно событие вида Ц5 на обеих глубинах; при
/// именах в `unavailable` — путь gs и без счёта у Separation.
#[test]
fn names_a_by_standard() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    for (id, plates) in [
        ("P01", &[("", 127u16, 32767u16)][..]),
        ("N05", &[("No", 255, 65535), ("Non", 255, 65535)]),
    ] {
        let (_, case, gs) = CASES.iter().find(|row| row.0 == id).expect("строка");
        let own = cell_own(&content(id, case), &options).expect("клетка");
        for &(name, eight, sixteen) in plates {
            let v = own.plate(name);
            assert_eq!((v >> 8, v), (eight, sixteen), "{id}: пластина {name:?}");
        }
        for plate in PLATES {
            assert_eq!(own.plate(plate), 0, "{id}: {plate}");
        }
        assert_eq!(own.spent.names, [1, 1], "{id}: счёт Ц5");
        // С именами в `unavailable` — как эталон gs строки; счёт — только у DeviceN.
        let means = cell(&content(id, case), &options).expect("клетка");
        let errors = check(id, &means, gs);
        let devicen = id == "N05";
        if devicen {
            // DeviceN с компонентой в `unavailable` — весь цвет запасным (§8.6.6.5), у gs
            // компонента не рисуется.
            assert!(!errors.is_empty(), "{id}: запасным, а не как gs");
        } else {
            assert!(errors.is_empty(), "{id}: {errors:?}");
        }
        assert_eq!(
            means.spent.names,
            [u64::from(devicen); 2],
            "{id}: счёт при unavailable"
        );
    }
}

/// 146 случаев §10 (без P02, N05, P01) при эталонных профилях: значения и записи.
#[test]
fn cases_as_gs() {
    let errors = run_all(&Profiles::builtin(), false, Reading::Gs);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// «Черновик» (Р11): F09 — рисование пропущено, F17 — закраска отменена; прочие — как
/// обычный режим (R13 takes `/Alternate` in every mode, S1-50 C7).
#[test]
fn cases_in_draft() {
    let errors = run_all(&Profiles::builtin(), true, Reading::Gs);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// `Reading::Standard` — откаты «ст.» A2 и ничего сверх них: F11 и F16 — ошибки
/// создания.
#[test]
fn cases_by_standard() {
    let errors = run_all(&Profiles::builtin(), false, Reading::Standard);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Набор `gsref-foreign` (замер О5; S1-50 C5c, ruling (А), coordinator 2026-12-06):
/// Separation `/Cyan` and DeviceN `[/Cyan /Magenta]` without `/Process` are device
/// colorants (ISO 32000-2 §8.6.6.4) under `Reading::Gs` too (valid input: both readings
/// follow the standard), no link `cmyk` → `output`: the planes equal those of the same cell
/// with `cmyk` = `output`, and the C5 count is > 0 (gs links them, О5). Under the flag
/// only the named planes are painted; DeviceCMYK and Indexed CMYK under OPM 1 without
/// "profile equal" paint all four process planes (Р9).
#[test]
fn foreign_cmyk() {
    let same = options(Profiles::builtin(), false, Reading::Gs);
    let options = options(foreign(), false, Reading::Gs);
    let run = |case: &str| cell(&format!("q {case} 0 0 1 1 re f Q"), &options).expect("клетка");
    let run_same = |case: &str| cell(&format!("q {case} 0 0 1 1 re f Q"), &same).expect("клетка");
    let process = |cell: &Cell| ["C", "M", "Y", "K"].map(|p| cell.plate(p));
    for (case, cmyk) in [
        ("/SC cs 0.5 scn", "0.5 0 0 0 k"),
        ("/NCM cs 0.5 0 scn", "0.5 0 0 0 k"),
    ] {
        let cell = run(case);
        // Two paths to one answer: the device colorant, and DeviceCMYK with `cmyk` = `output`.
        assert_eq!(process(&cell), process(&run_same(case)), "{case}");
        assert_eq!(process(&cell), process(&run_same(cmyk)), "{case}");
        assert!(cell.spent.names[0] > 0, "{case}: C5 count");
        assert_eq!(run_same(case).spent.names, [0; 2], "{case}: C5 count");
    }
    // Плашка: процессные — связь от (0, 0, 0, 0), это 0.
    let spot = run("/SB cs 0.5 scn");
    assert_eq!(spot.plate("SpotB"), 32767);
    assert_eq!(["C", "M", "Y", "K"].map(|p| spot.plate(p)), [0; 4]);
    // Под OP — только названные: C (и M у DeviceN) как без флага, прочее — основа O.
    let base = run(BASE.trim_end().trim_end_matches(" 0 0 1 1 re f"));
    let plates = ["C", "M", "Y", "K", "SpotA"];
    let flagged = run(&format!("{BASE}/OP1 gs /SC cs 0.5 scn"));
    let plain = run("/SC cs 0.5 scn");
    let want = plates.map(|p| {
        if p == "C" {
            plain.plate(p)
        } else {
            base.plate(p)
        }
    });
    assert_eq!(plates.map(|p| flagged.plate(p)), want);
    let flagged = run(&format!("{BASE}/OP1 gs /NCM cs 0.5 0 scn"));
    let plain = run("/NCM cs 0.5 0 scn");
    let want = plates.map(|p| match p {
        "C" | "M" => plain.plate(p),
        _ => base.plate(p),
    });
    assert_eq!(plates.map(|p| flagged.plate(p)), want);
    // Без «профиль равен»: под OPM 1 — все четыре процессные со значением без флага,
    // плашки сохранены.
    for (case, plain) in [
        ("/IO cs 0 sc", "/IO cs 0 sc"),
        ("/IO cs 1 sc", "/IO cs 1 sc"),
        ("/IO cs 3 sc", "/IO cs 3 sc"),
        ("0 1 0 0 k", "0 1 0 0 k"),
    ] {
        let flagged = run(&format!("{BASE}/OP1 gs {case}"));
        let plain = run(plain);
        for plate in ["C", "M", "Y", "K"] {
            assert_eq!(flagged.plate(plate), plain.plate(plate), "{case}: {plate}");
        }
        assert_eq!(flagged.plate("SpotA"), 65535, "{case}");
        assert!(flagged.codes().is_empty(), "{case}: {:?}", flagged.codes());
    }
}

/// P02: байт 0 в имени — отказ `ifpdf-cos` (Вопрос 1), а не пластина по имени до нуля.
#[test]
fn null_byte_in_name_is_refused() {
    let bytes = common::file(
        b"q /SNul cs 0.5 scn 0 0 1 1 re f Q",
        "<< /ColorSpace << /SNul [/Separation /Spot#00X /DeviceCMYK 10 0 R] >> >>",
        &[(
            10,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>".to_vec(),
        )]
        .into_iter()
        .collect(),
    );
    let refused = match ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(bytes),
        &ifpdf_model::Limits::default(),
    ) {
        Err(_) => true,
        Ok(doc) => {
            let interpreter =
                ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
                    .expect("интерпретатор")
                    .value;
            match doc.page(1).expect("страница 1") {
                Err(_) => true,
                Ok(page) => interpreter.inks(&page).is_err(),
            }
        }
    };
    assert!(refused, "имя с байтом 0 должно отказывать");
}

/// `Converter::direct` (Р5): напрямую — найденные имена и `All`; запасное — префиксы
/// `None` у Separation и ненайденные имена; «ничего» — не напрямую.
#[test]
fn direct_or_alternate() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    for (case, direct) in [
        ("/SA cs 0.5 scn", true),
        ("/SC cs 0.5 scn", true),
        ("/Scy cs 0.5 scn", true),
        ("/SAll cs 0.5 scn", true),
        ("/NAB cs 0.5 0.5 scn", true),
        ("/NNo cs 0.5 0.5 scn", true),
        ("/NCM cs 0.5 0.5 scn", true),
        ("/IC cs 1 sc", false),
        ("/SNone cs 0.5 scn", false),
        ("/SE cs 0.5 scn", false),
        ("/XN cs 0.5 scn", false),
        ("/XG cs 0.5 scn", false),
        ("/NNN cs 1 1 scn", false),
        ("/FT0L cs 0.5 scn", false),
        ("0.5 g", false),
    ] {
        let cell = cell(&format!("q {case} 0 0 1 1 re f Q"), &options).expect("клетка");
        assert_eq!(cell.direct, [direct], "{case}");
    }
}

/// С7, ISO 32000-2 §8.6.6.3: вещественный индекс Indexed — к ближайшему целому, «0.5
/// values shall be rounded up» (в 32000-1 о 0,5 не сказано). gs (`research/23` §4.7):
/// +1 уже при дробной части > 0,49999 в double — 1,499995 (во float 1,4999949…) у gs
/// индекс 2, по стандарту 1, с `pdf.by_standard`; 1,49999 (во float 1,4999899…) — 1 у
/// обоих.
#[test]
fn indexed_index_rounds_to_nearest() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let run = |v: &str| {
        let cell = cell(&format!("q /IC cs {v} sc 0 0 1 1 re f Q"), &options).expect("клетка");
        (["C", "M", "Y", "K"].map(|p| cell.plate(p)), cell.codes())
    };
    let (one, _) = run("1");
    let (two, _) = run("2");
    assert_ne!(one, two);
    let (band, codes) = run("1.499995");
    assert_eq!(band, one);
    assert_eq!(codes, ["pdf.by_standard"]);
    for (v, want) in [("1.49999", one), ("1.4", one), ("1.5", two), ("1.6", two)] {
        let (got, codes) = run(v);
        assert_eq!(got, want, "{v}");
        assert!(codes.is_empty(), "{v}: {codes:?}");
    }
}

/// Таблица Indexed длиннее (hival + 1)·m (§8.6.6.3 велит ровно; gs берёт начало и
/// молчит — случай (2); ревью диффа шагов 5–6, п. 3): строкой и потоком пластины те же,
/// что у таблицы точной длины, и предупреждение `pdf.content`; у точной — без него.
#[test]
fn longer_indexed_table_warns() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let exact = "00000000 FF336600";
    let longer = "00000000 FF336600 AA";
    let run = |lookup: &str, as_stream: bool| {
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(5, common::stream("", &hex(lookup)));
        let table = if as_stream {
            "5 0 R".to_string()
        } else {
            format!("<{lookup}>")
        };
        let resources = format!("<</ColorSpace <</S [/Indexed /DeviceCMYK 1 {table}]>>>>");
        let content = b"q /S cs 1 sc 0 0 1 1 re f Q";
        common::cells::cell_of(common::file(content, &resources, &objects), &options)
            .expect("клетка")
    };
    let warned = |cell: &Cell| {
        cell.notes
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("table is longer than"))
    };
    for as_stream in [false, true] {
        let (a, b) = (run(exact, as_stream), run(longer, as_stream));
        assert_eq!(a.inks, b.inks, "поток: {as_stream}");
        assert!(!warned(&a), "поток: {as_stream}");
        assert!(warned(&b), "поток: {as_stream}: {:?}", b.notes.warnings);
    }
}

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    digits
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

/// `All` среди нескольких имён DeviceN (Р10 п. 3, `research/23` §1.4, замер
/// `[/All /SpotZ] 0.5 0.25` → `All` 127, `SpotZ` 63): плашка `All`; жалоба gs —
/// починка интерпретатора (обычный режим — отказ по переписи), «черновик» рисует.
#[test]
fn all_among_device_n_names() {
    let options = options(Profiles::builtin(), true, Reading::Gs);
    let cell = cell("q /NAZ cs 0.5 0.25 scn 0 0 1 1 re f Q", &options).expect("клетка");
    assert_eq!([cell.plate("All"), cell.plate("SpotZ")], [32767, 16383]);
    assert_eq!(["C", "M", "Y", "K"].map(|p| cell.plate(p)), [0; 4]);
    assert!(
        cell.outcome
            .repairs
            .iter()
            .any(|r| r.code == "pdf.gs_repair"),
        "{:?}",
        cell.outcome.repairs
    );
    assert_eq!(cell.direct, [true]);
}

/// Плашка сверх ёмкости (Р3, Д5, замер О7): `/Colorants` регистрирует SpotC до имён
/// массива, ёмкость 2 (SpotB, SpotA) — SpotA сброшена. Без флага её закраска выбивает
/// все плоскости и сама не рисуется; под флагом — ничего. DeviceN с ней — пишут только
/// найденные имена.
#[test]
fn dropped_spot_knocks_out_without_flag() {
    let f_k = b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>".to_vec();
    let objects: std::collections::BTreeMap<u32, Vec<u8>> = [
        (
            10,
            common::stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ pop pop 0 0 0 1 }",
            ),
        ),
        (11, f_k),
    ]
    .into_iter()
    .collect();
    let resources = "<< /ColorSpace << /NV [/DeviceN [/SpotB /SpotA] /DeviceCMYK 10 0 R \
                     << /Colorants << /SpotC [/Separation /SpotC /DeviceCMYK 11 0 R] >> >>] \
                     /SA [/Separation /SpotA /DeviceCMYK 11 0 R] \
                     /SB [/Separation /SpotB /DeviceCMYK 11 0 R] >> \
                     /ExtGState << /OP1 << /OP true /OPM 1 >> >> >>";
    let options = options(Profiles::builtin(), true, Reading::Gs);
    let run = |content: &str| {
        let bytes = common::file(content.as_bytes(), resources, &objects);
        common::cells::cell_of(bytes, &options).expect("клетка")
    };
    let under = "/NV cs /SB cs 1 scn 0 0 1 1 re f ";
    let plates = ["C", "M", "Y", "K", "SpotC", "SpotB"];
    let cell = run(&format!("{under}/SA cs 1 scn 0 0 1 1 re f"));
    assert_eq!(
        cell.planes
            .spots()
            .iter()
            .map(|n| n.as_bytes().to_vec())
            .collect::<Vec<_>>(),
        [b"SpotC".to_vec(), b"SpotB".to_vec()]
    );
    assert_eq!(plates.map(|p| cell.plate(p)), [0; 6]);
    let cell = run(&format!("{under}/OP1 gs /SA cs 1 scn 0 0 1 1 re f"));
    assert_eq!(plates.map(|p| cell.plate(p)), [0, 0, 0, 0, 0, 65535]);
    let cell = run(&format!("{under}/NV cs 0.5 1 scn 0 0 1 1 re f"));
    assert_eq!(plates.map(|p| cell.plate(p)), [0, 0, 0, 0, 0, 32767]);
    let cell = run("/NV cs 0 0 0 1 k 0 0 1 1 re f /OP1 gs /NV cs 0.5 1 scn 0 0 1 1 re f");
    assert_eq!(plates.map(|p| cell.plate(p)), [0, 0, 0, 65535, 0, 32767]);
}

/// CMYK-эквивалент плоскости (Р5, Р10 п. 11): числа — выход gs `%%SeparationColor`,
/// замеры З1, З2 брифа S1-16 (`f7ead9e`) и `m_equiv.py` при наборе `ref` (DeviceRGB
/// красный — `0 30156 31925 0`; число З2 `0 32704 32760 0` снято с профилями gs по
/// умолчанию). Separation — тон 1,0 через запасное; компонента DeviceN — функция от
/// единичного вектора; запись `/Colorants` — её Separation; плашка — по первой
/// регистрации, с намерением на момент `cs`; процессная — 32760 на своём канале;
/// свободное место — `Free`; ошибка функции запасного — отказ с видом в `repairs`.
#[test]
fn equivalents_follow_gs() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let f = "0 0 1 1 re f";
    let run = |content: String, names: &[&str]| {
        equivalents(&format!("q {content} Q"), &options, names).expect("клетка")
    };
    let frac = Equivalent::Frac;
    let (_, found) = run(
        format!("/EqC cs 1 scn {f}"),
        &["EqC", "C", "M", "Y", "K", "free"],
    );
    assert_eq!(
        found,
        [
            frac([4029, 14938, 25848, 10909]),
            frac([32760, 0, 0, 0]),
            frac([0, 32760, 0, 0]),
            frac([0, 0, 32760, 0]),
            frac([0, 0, 0, 32760]),
            Equivalent::Free,
        ]
    );
    let (_, found) = run(format!("/EqR cs 1 scn {f}"), &["EqR"]);
    assert_eq!(found, [frac([0, 30156, 31925, 0])]);
    let (_, found) = run(format!("/EqN cs 1 1 scn {f}"), &["DX", "DY"]);
    assert_eq!(found, [frac([9828, 0, 0, 0]), frac([0, 19656, 0, 0])]);
    let (_, found) = run(format!("/EqK cs 1 1 scn {f}"), &["DX", "DY"]);
    assert_eq!(found, [frac([0, 0, 29484, 0]), frac([0, 19656, 0, 0])]);
    // Одно имя `DX` с двумя запасными: действует первая регистрация.
    let (_, found) = run(format!("/EqX cs 1 scn {f} /EqN cs 1 1 scn {f}"), &["DX"]);
    assert_eq!(found, [frac([0, 0, 29484, 0])]);
    let (_, found) = run(format!("/EqN cs 1 1 scn {f} /EqX cs 1 scn {f}"), &["DX"]);
    assert_eq!(found, [frac([9828, 0, 0, 0])]);
    // Намерение — на момент `cs`, не закраски.
    let (_, found) = run(
        format!("/Perceptual ri /EqR cs /RelativeColorimetric ri 1 scn {f}"),
        &["EqR"],
    );
    assert_eq!(found, [frac([0, 29481, 32121, 0])]);
    let (_, found) = run(format!("/EqR cs /Perceptual ri 1 scn {f}"), &["EqR"]);
    assert_eq!(found, [frac([0, 30156, 31925, 0])]);
    // Запасное DeviceGray (промежуточное ревью диффа, п. 3; `m_equiv.py`, 12 из 12): gs
    // при намерении регистрации не Relative — связь `gray` → `output`, при Relative —
    // кривая K; это правило gs вида Ц1 (`gray_curve`). По стандарту (бриф S1-50, посадка
    // 1; ISO 32000-2 §10.3.2 → §10.4.2.3) — K = 1 − g без намерения: эквивалент при любом
    // намерении равен эквиваленту при Relative; строки не Relative уходят от gs со счётом
    // Ц1 (вариант по строке, «Наборы с эталонами gs»).
    let curve = gray_curve(options.clone());
    let run_gs = |content: String, names: &[&str]| {
        equivalents(&format!("q {content} Q"), &curve, names).expect("клетка")
    };
    for (space, intent, expected) in [
        ("EqG", "/Perceptual", [15883, 12748, 12611, 6522]),
        ("EqG", "/RelativeColorimetric", [0, 0, 0, 16380]),
        ("EqG", "/Saturation", [15304, 12289, 12607, 6025]),
        ("EqG", "/AbsoluteColorimetric", [15309, 12337, 12769, 6036]),
        ("EqZ", "/Perceptual", [27749, 25496, 23711, 31089]),
        ("EqZ", "/RelativeColorimetric", [0, 0, 0, 32760]),
    ] {
        let content =
            |intent: &str| format!("{intent} ri /{space} cs /RelativeColorimetric ri 1 scn {f}");
        let (_, found) = run_gs(content(intent), &[space]);
        assert_eq!(found, [frac(expected)], "{space} {intent} gray_curve");
        let (cell, standard) = run(content(intent), &[space]);
        let (_, relative) = run(content("/RelativeColorimetric"), &[space]);
        assert_eq!(
            standard, relative,
            "{space} {intent}: по стандарту — без намерения"
        );
        let counted = cell.spent.gray_exact[1] + cell.spent.gray_first[1];
        if intent == "/RelativeColorimetric" {
            assert_eq!(standard, [frac(expected)], "{space}: = gs");
            assert_eq!(cell.spent.gray_exact, [0; 2], "{space}: = gs без счёта");
        } else {
            assert_ne!(standard, [frac(expected)], "{space} {intent}: ≠ gs");
            assert!(counted > 0, "{space} {intent}: счёт Ц1 {:?}", cell.spent);
        }
    }
    // Ошибка функции запасного (gs молчит и пишет `0 0 0 0` — `m_equiv.py`; по брифу
    // — отказ, вопрос Ильи в очереди).
    let (cell, found) = run(format!("/EqT cs 1 scn {f}"), &["EqT"]);
    assert_eq!(found, [Equivalent::Refused]);
    assert!(
        cell.notes.repairs.iter().any(|warning| warning
            .text
            .contains("equivalent: error evaluating the tint function")),
        "{:?}",
        cell.notes.repairs
    );
}
