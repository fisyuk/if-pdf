//! Заливка по `research/21` §4. Случаи с номерами — строки таблицы §9.3 (`research/21`,
//! замеры gs 10.08.0): вход, растр и итог оттуда; здесь они проверяют, что правила §1–§4
//! в коде дают тот же итог, что и в описании. Остальное — отношения: два пути к одному
//! ответу.

use super::*;
use crate::guard::Frame;
use crate::outline::Method;
use crate::testing::{CIRCLE, Page, Summary, count_and_box, gs_rows, page, parse, render, rows};

fn paint(page: &Page, content: &str, flatness: f64) -> Runs {
    let (path, rule) = parse(page, content);
    let clip = page.clip();
    let frame = page.frame();
    let limits = Limits::default();
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    fill(&path, &f).unwrap().0
}

fn triangles(n: usize) -> String {
    (0..n)
        .map(|i| format!("-50 {i} m -40 {i} l -40 {} l h ", i + 1))
        .collect()
}

/// §9.3 B, C, D: края, точки и отрезки при 72 dpi.
#[test]
fn edges_points_and_lines() {
    let p = page(72, 100.0);
    let cases: &[(&str, &str, Runs)] = &[
        (
            "B01",
            "5 5 m 10.001953125 5 l 10.001953125 6 l 5 6 l h f",
            rows(&[(94, 94, &[(5, 10)])]),
        ),
        (
            "B02",
            "5 5 m 10.0009765625 5 l 10.0009765625 6 l 5 6 l h f",
            rows(&[(94, 94, &[(5, 9)])]),
        ),
        (
            "B03",
            "5 5 m 10.00390625 5 l 10.00390625 6 l 5 6 l h f",
            rows(&[(94, 94, &[(5, 10)])]),
        ),
        (
            "B04",
            "9.998046875 5 m 15 5 l 15 6 l 9.998046875 6 l h f",
            rows(&[(94, 94, &[(10, 14)])]),
        ),
        (
            "B05",
            "9.994140625 5 m 15 5 l 15 6 l 9.994140625 6 l h f",
            rows(&[(94, 94, &[(9, 14)])]),
        ),
        (
            "B06",
            "5 89.998046875 m 6 89.998046875 l 6 95 l 5 95 l h f",
            rows(&[(5, 10, &[(5, 5)])]),
        ),
        (
            "B07",
            "5 90.001953125 m 6 90.001953125 l 6 95 l 5 95 l h f",
            rows(&[(5, 9, &[(5, 5)])]),
        ),
        (
            "B11",
            "10.5 10.5 20 20 re f",
            rows(&[(69, 89, &[(10, 30)])]),
        ),
        (
            "B12",
            "10.25 10.25 20.5 20.5 re f",
            rows(&[(69, 89, &[(10, 30)])]),
        ),
        ("B16", "10 10 0.01 20 re f", rows(&[(70, 89, &[(10, 10)])])),
        (
            "B17",
            "10.25 10.25 0.5 0.5 re f",
            rows(&[(89, 89, &[(10, 10)])]),
        ),
        ("B18", "9.9 9.9 0.2 0.2 re f", rows(&[(89, 90, &[(9, 10)])])),
        ("B19", "10 10 1 1 re f", rows(&[(89, 89, &[(10, 10)])])),
        ("B20", "10 10 20 20 re f", rows(&[(70, 89, &[(10, 29)])])),
        (
            "C01",
            "0 0 m 8388607 0 l 8388607 10 l 0 10 l h f",
            rows(&[(90, 99, &[(0, 99)])]),
        ),
        (
            "C05",
            "0 0 m -8388509 0 l -8388509 10 l 50 10 l 50 0 l h f",
            rows(&[(90, 99, &[(0, 49)])]),
        ),
        (
            "D01",
            "30.5 30.5 -20 -20 re f",
            rows(&[(69, 89, &[(10, 30)])]),
        ),
        ("D02", "10.5 50.5 m h f", rows(&[(49, 49, &[(10, 10)])])),
        ("D03", "10 50.5 m h f", Runs::default()),
        ("D04", "10.5 50 m h f", rows(&[(50, 50, &[(10, 10)])])),
        ("D05", "10 50 m 20 50 l f", rows(&[(50, 50, &[(10, 19)])])),
        (
            "D06",
            "10 50.5 m 20 50.5 l f",
            rows(&[(49, 49, &[(10, 19)])]),
        ),
        (
            "D07",
            "10 50 m 20 50 l 30 60 m 30 70 l 31 70 l f",
            rows(&[(30, 39, &[(30, 30)])]),
        ),
        (
            "D08",
            "10 50.5 m 20 50.5 l 30 60 m 30 70 l 31 70 l f",
            rows(&[(30, 39, &[(30, 30)]), (49, 49, &[(10, 19)])]),
        ),
        ("D09", "10 10 m 10 50 l f", Runs::default()),
        (
            "D10",
            "10.5 10 m 10.5 50 l f",
            rows(&[(50, 89, &[(10, 10)])]),
        ),
        ("D11", "10 10 20 0 re f", rows(&[(90, 90, &[(10, 29)])])),
        ("D12", "10 10 0 20 re f", Runs::default()),
        (
            "E15",
            "10 30 m 30 31.33203125 50 31.33203125 70 30 c h f",
            rows(&[(69, 69, &[(10, 69)])]),
        ),
        (
            "E16",
            "10 30 m 30 31.33593750 50 31.33593750 70 30 c h f",
            rows(&[(68, 68, &[(39, 40)]), (69, 69, &[(10, 69)])]),
        ),
        (
            "E17",
            "10 30 m 30 35.33203125 50 35.33203125 70 30 c h f",
            rows(&[
                (66, 66, &[(30, 49)]),
                (67, 67, &[(21, 58)]),
                (68, 68, &[(13, 66)]),
                (69, 69, &[(10, 69)]),
            ]),
        ),
        (
            "E21",
            "10 50 m 15.33203125 55 20.6640625 55 25.99609375 50 c h f",
            rows(&[
                (46, 46, &[(14, 21)]),
                (47, 47, &[(12, 23)]),
                (48, 48, &[(11, 24)]),
                (49, 49, &[(10, 25)]),
            ]),
        ),
        (
            "E22",
            "10 50 m 15.33333333 55 20.66666667 55 26 50 c h f",
            rows(&[
                (46, 46, &[(16, 19)]),
                (47, 47, &[(13, 22)]),
                (48, 48, &[(11, 24)]),
                (49, 49, &[(10, 25)]),
            ]),
        ),
        ("E23", "30 30 m 30 30 30 30 30 30 c h f", Runs::default()),
        (
            "F01",
            "10 10 50 50 re 40 40 50 50 re f",
            rows(&[
                (10, 39, &[(40, 89)]),
                (40, 59, &[(10, 89)]),
                (60, 89, &[(10, 59)]),
            ]),
        ),
        (
            "F02",
            "10 10 50 50 re 40 40 50 50 re f*",
            rows(&[
                (10, 39, &[(40, 89)]),
                (40, 59, &[(10, 39), (60, 89)]),
                (60, 89, &[(10, 59)]),
            ]),
        ),
        (
            "F03",
            "10 10 80 80 re 30 70 m 70 70 l 70 30 l 30 30 l h f",
            rows(&[
                (10, 29, &[(10, 89)]),
                (30, 69, &[(10, 29), (70, 89)]),
                (70, 89, &[(10, 89)]),
            ]),
        ),
        (
            "F09",
            "10 50 m 90 50.3 l 90 50.6 l h f",
            rows(&[(49, 49, &[(10, 89)])]),
        ),
        (
            "F10",
            "10 50 m 90 50.1 l 10 50.05 l h f",
            rows(&[(49, 49, &[(10, 89)])]),
        ),
        (
            "F15",
            "10 10 m 60 10 l 60 60 l 10 60 l h 10 10 m 60 10 l 60 60 l 10 60 l h f*",
            Runs::default(),
        ),
    ];
    for (name, content, expected) in cases {
        assert_eq!(&paint(&p, content, 1.0), expected, "{name}");
    }
}

/// §9.3: число пикселей и рамка — кривые (§3), трапеции (§4.6), многоугольники.
#[test]
fn counts_and_boxes() {
    let circle = |extra: &str| format!("{CIRCLE} {extra} f");
    let cases: Vec<(&str, u32, f64, String, Summary)> = vec![
        (
            "C03",
            72,
            1.0,
            "0 0 m 8000000 4000000 l 0 4000000 l h f".into(),
            (7550, (0, 99), (0, 99)),
        ),
        (
            "D14",
            72,
            1.0,
            "10 10 m 30 10 l 30 30 l h 10 30 l f".into(),
            (210, (70, 89), (10, 29)),
        ),
        (
            "D16",
            72,
            1.0,
            "10 10 m 50 10 l 30 40 l f".into(),
            (640, (60, 89), (10, 49)),
        ),
        (
            "D17",
            72,
            1.0,
            "50.3 20.7 m 60 20 80 30 v 80.2 40.1 70 70 y h f".into(),
            (777, (30, 79), (50, 80)),
        ),
        (
            "D18",
            72,
            1.0,
            "90 90 m 10 10 m 50 10 l 30 40 l h f".into(),
            (640, (60, 89), (10, 49)),
        ),
        ("E01", 72, 1.0, circle(""), (5140, (10, 89), (10, 89))),
        ("E02", 72, 0.5, circle(""), (5140, (10, 89), (10, 89))),
        ("E03", 72, 0.2, circle(""), (5165, (10, 89), (10, 89))),
        ("E06", 72, 5.0, circle(""), (5092, (10, 89), (10, 89))),
        ("E08", 150, 1.0, circle(""), (22053, (20, 187), (20, 187))),
        (
            "E09",
            150,
            1.0,
            circle(&triangles(50)),
            (22017, (20, 187), (20, 187)),
        ),
        (
            "E10",
            150,
            1.0,
            circle(&triangles(49)),
            (22053, (20, 187), (20, 187)),
        ),
        ("E11", 300, 1.0, circle(""), (87822, (42, 375), (41, 374))),
        (
            "E12",
            300,
            1.0,
            circle(&triangles(50)),
            (87812, (42, 375), (41, 374)),
        ),
        ("E13", 600, 1.0, circle(""), (349967, (83, 749), (83, 749))),
        (
            "E14",
            600,
            1.0,
            circle(&triangles(50)),
            (349932, (83, 749), (83, 749)),
        ),
        (
            "E18",
            72,
            1.0,
            "10 30 m 30 35.33593750 50 35.33593750 70 30 c h f".into(),
            (190, (65, 69), (10, 69)),
        ),
        (
            "E19",
            72,
            1.0,
            "10 30 m 30 51.33203125 50 51.33203125 70 30 c h f".into(),
            (660, (54, 69), (10, 69)),
        ),
        (
            "E20",
            72,
            1.0,
            "10 30 m 30 51.33593750 50 51.33593750 70 30 c h f".into(),
            (680, (53, 69), (10, 69)),
        ),
        (
            "E24",
            72,
            1.0,
            "10 10 m 30 30 50 50 70 70 c 70 10 l h f".into(),
            (1830, (30, 89), (10, 69)),
        ),
        (
            "E25",
            72,
            1.0,
            "20 20 m 120 80 -20 80 80 20 c h f".into(),
            (956, (35, 79), (20, 79)),
        ),
        (
            "E26",
            72,
            1.0,
            "20 20 m 120 80 -20 80 80 20 c h f*".into(),
            (956, (35, 79), (20, 79)),
        ),
        (
            "F04",
            72,
            1.0,
            "50 90 m 26.5 17.6 l 88 62.4 l 12 62.4 l 73.5 17.6 l h f".into(),
            (1984, (10, 82), (12, 87)),
        ),
        (
            "F05",
            72,
            1.0,
            "50 90 m 26.5 17.6 l 88 62.4 l 12 62.4 l 73.5 17.6 l h f*".into(),
            (1480, (10, 82), (12, 87)),
        ),
        (
            "F06",
            72,
            1.0,
            "37.25 60.75 m 71.25 78.25 l 30.25 18.50 l h f".into(),
            (762, (21, 81), (30, 71)),
        ),
        (
            "F07",
            72,
            1.0,
            "13.50 34.75 m 56.75 80.25 l 99.25 70.50 l h f".into(),
            (1311, (19, 65), (13, 99)),
        ),
        (
            "F08",
            72,
            1.0,
            "6.25 29.75 m 85.75 64.00 l 98.50 48.50 l h f".into(),
            (963, (36, 70), (6, 98)),
        ),
        (
            "F11",
            72,
            1.0,
            "10 10 m 50 50 l 50 10 l h f".into(),
            (820, (50, 89), (10, 49)),
        ),
        (
            "F12",
            72,
            1.0,
            "50 10 m 90 50 l 50 90 l 10 50 l h f".into(),
            (3280, (10, 89), (10, 89)),
        ),
        (
            "F13",
            72,
            1.0,
            "50.5 10.5 m 90.5 50.5 l 50.5 90.5 l 10.5 50.5 l h f".into(),
            (3281, (9, 89), (10, 90)),
        ),
    ];
    for (name, dpi, flatness, content, expected) in &cases {
        let p = page(*dpi, 100.0);
        let runs = paint(&p, content, *flatness);
        assert_eq!(count_and_box(&runs), *expected, "{name}");
    }
}

/// F06–F08: трапеция внутренних строк не то же, что построчные отрезки; пиксели из
/// таблицы — (столбец, строка).
#[test]
fn trapezoid_differs_from_rows() {
    let p = page(72, 100.0);
    let cases = [
        (
            "F06",
            "37.25 60.75 m 71.25 78.25 l 30.25 18.50 l h f",
            (62, 25),
            false,
        ),
        (
            "F07",
            "13.50 34.75 m 56.75 80.25 l 99.25 70.50 l h f",
            (27, 49),
            false,
        ),
        (
            "F08",
            "6.25 29.75 m 85.75 64.00 l 98.50 48.50 l h f",
            (37, 64),
            true,
        ),
    ];
    for (name, content, (c, r), painted) in cases {
        let (path, rule) = parse(&p, content);
        let clip = p.clip();
        let frame = p.frame();
        let limits = Limits::default();
        let f = Fill {
            rule,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
        let has = |runs: &Runs| runs.row(r).iter().any(|s| s[0] <= c && c < s[1]);
        let chains = pixels(&o, &f, Paint::Chains).unwrap().0;
        let rows = pixels(&o, &f, Paint::Rows).unwrap().0;
        assert_eq!(has(&chains), painted, "{name}: трапеции");
        assert_eq!(has(&rows), !painted, "{name}: построчно");
    }
}

/// Случай с ответом gs: имя, страница, содержимое, число пикселей и рамка, пиксель
/// (строка, столбец) и закрашен ли он.
type Known<'a> = (&'a str, &'a Page, &'a str, Summary, (i32, i32), bool);

/// §4.3, обрезка диапазоном обоих концов: второй край — от уже обрезанного первого.
/// G19–G22 — строки §9.3 (`cm` 1/256 при 72 dpi — матрица [1/256 0 0 −1/256 0 60] по
/// §1.4); ra1…ra6 — случайные страницы 60 × 60 pt промежуточного ревью: ra1, ra2 — его
/// два случая, ra3…ra6 — из своего набора того же вида (`measurements.md`). По прежнему
/// тексту каждый расходится с gs на названный пиксель (строка, столбец).
#[test]
fn both_ends_cut_by_range() {
    let g = Page {
        matrix: [1.0 / 256.0, 0.0, 0.0, -1.0 / 256.0, 0.0, 60.0],
        width: 60,
        height: 60,
    };
    let (p72, p150) = (page(72, 60.0), page(150, 60.0));
    let cases: &[Known<'_>] = &[
        (
            "G19",
            &g,
            "2560 6144 8448 3328 re W n -1390 17241 m 6910 15357 l 4244 5439 l 6995 1155 l h f",
            (87, (23, 35), (10, 20)),
            (28, 12),
            true,
        ),
        (
            "G20",
            &g,
            "5888 6656 5376 4608 re W n 11239 3862 m 768 15750 l 9446 2738 l 9725 16489 l \
             17364 12347 l h f",
            (203, (16, 33), (23, 43)),
            (27, 29),
            false,
        ),
        (
            "G21",
            &g,
            "7424 1536 5120 11520 re W n 2515 16861 m 13760 -2557 l 5757 16393 l 12274 115 l \
             h f",
            (139, (11, 53), (29, 46)),
            (53, 47),
            false,
        ),
        (
            "G22",
            &g,
            "2816 2560 9728 6400 re W n 1499 16297 m 3720 15808 l 11548 -435 l 713 16225 l \
             4006 15126 l h f",
            (142, (25, 49), (21, 39)),
            (40, 30),
            true,
        ),
        (
            "ra1",
            &p72,
            "6.75 -30 m 17 64 l -13.12890625 8 l h f*",
            (646, (0, 59), (0, 16)),
            (51, 11),
            false,
        ),
        (
            "ra2",
            &p150,
            "63.6171875 -10 m 57.08 -20 l 21 16 l 16 90.66796875 l h f",
            (6057, (0, 124), (37, 122)),
            (38, 82),
            true,
        ),
        (
            "ra3",
            &p150,
            "57.1484375 80.9296875 m 77.3359375 94.709 l 50.89 -32.18 l h f",
            (1497, (0, 124), (109, 124)),
            (83, 111),
            true,
        ),
        (
            "ra4",
            &p72,
            "-35.36328125 43.04 m 59.0546875 -7.0390625 l 54.79 -38.35 l 47.52 75.1 l \
             -5.12109375 -27.61 l h f*",
            (1663, (0, 59), (0, 52)),
            (22, 27),
            false,
        ),
        (
            "ra5",
            &p72,
            "17.35 37.4140625 m 48.573 35.465 l 56.796875 -12.35 l 3.712 80.390625 l \
             -12.71875 90.982 l h f*",
            (788, (0, 59), (4, 54)),
            (43, 39),
            true,
        ),
        (
            "ra6",
            &p150,
            "24.85 22.753 34.18 -37.4 re W* n 60.65625 68.65 m 22.29 -28.37 l 89.654 0.34 l \
             87.42578125 82.62 l 76.02 53.151 l h f",
            (2130, (77, 124), (69, 122)),
            (121, 70),
            false,
        ),
    ];
    for (name, p, content, summary, (r, c), painted) in cases {
        let runs = render(p, content);
        assert_eq!(count_and_box(&runs), *summary, "{name}");
        let has = runs.row(*r).iter().any(|s| s[0] <= *c && *c < s[1]);
        assert_eq!(has, *painted, "{name}: пиксель ({r}, {c})");
    }
}

/// §4.3, новый x на краю диапазона: t = trunc₀(((ex − sx)·d + trunc₀(h/2)) / h), а не
/// ближайшее к (ex − sx)·d/h. Ребро через край обтравки (cut1) и через верх и низ
/// страницы (cut2, cut3), 20 × 20 pt, 72 dpi; ответ gs — все пиксели
/// (`measurements.md`, раздел 2).
#[test]
fn range_cut_formula() {
    let p = page(72, 20.0);
    let cases = [
        (
            "cut1",
            "8.8984375 9.83203125 8.765625 4.83203125 re W n 16.98828125 0.6015625 m \
             6.796875 21.69140625 l 13.73828125 7.6328125 l h f*",
            "5:10-11;6:10-12;7:10-12;8:11-13;9:11-13;10:12-14",
        ),
        (
            "cut2",
            "12.9921875 7.8984375 m 7.046875 20.42578125 l 23.51171875 22.6875 l h f",
            "0:7-20;1:7-20;2:8-20;3:8-20;4:9-19;5:9-19;6:10-18;7:10-17;8:11-16;9:11-16;\
             10:11-15;11:12-14;12:12-14",
        ),
        (
            "cut3",
            "8.1953125 1.9296875 m 0.53515625 20.10546875 l 17.4375 -0.65234375 l h f",
            "0:0-2;1:0-3;2:1-4;3:1-4;4:2-5;5:2-6;6:3-7;7:3-8;8:3-8;9:4-9;10:4-10;11:5-11;\
             12:5-12;13:6-13;14:6-13;15:6-14;16:7-15;17:7-16;18:8-17;19:11-17",
        ),
    ];
    for (name, content, gs) in cases {
        assert_eq!(render(&p, content), gs_rows(gs), "{name}");
    }
}

/// §4.3, удержание первой записи: первая запись подпутя откладывается и в конце
/// сливается с последней, если та в той же строке и того же направления. Подпути
/// внутри страницы (hold1…hold3), через край обтравки (hold4) и страницы (hold5),
/// 20 × 20 pt, 72 dpi; ответ gs — все пиксели (`measurements.md`, раздел 2).
#[test]
fn first_record_held() {
    let p = page(72, 20.0);
    let cases = [
        (
            "hold1",
            "5.65234375 7.19140625 m 10.6171875 3.19140625 l 5.27734375 10.8828125 l h f*",
            "9:5-6;10:5-7;11:5-8;12:5-8;13:5-9;14:7-10;15:8-11;16:9-11",
        ),
        (
            "hold2",
            "7.6484375 9.18359375 m 15.10546875 8.5703125 l 4.06640625 12.4296875 l \
             6.8203125 14.21875 l h f*",
            "5:6-7;6:4-8;7:4-8;8:5-9;9:7-12;10:7-14;11:9-16",
        ),
        (
            "hold3",
            "7.25 8.5078125 m 8.98046875 16.53125 l 10.640625 4.7421875 l h f*",
            "3:8-10;4:8-10;5:8-10;6:8-10;7:8-10;8:7-10;9:7-10;10:7-11;11:7-11;12:7-11;\
             13:8-11;14:9-11;15:10-11",
        ),
        (
            "hold4",
            "5.96484375 4.43359375 7.18359375 4.29296875 re W n -3.171875 4.56640625 m \
             15.51953125 -5.203125 l 7.96484375 -1.95703125 l 13.109375 20.96484375 l h f*",
            "11:5-11;12:5-11;13:5-10;14:5-10;15:5-10",
        ),
        (
            "hold5",
            "2.75390625 15.55078125 m 21.35546875 -1.21484375 l 4.4296875 17.07421875 l h f*",
            "2:4-5;3:3-6;4:2-7;5:3-8;6:4-9;7:5-10;8:6-11;9:7-11;10:8-12;11:10-13;12:11-14;\
             13:12-15;14:13-16;15:14-17;16:15-18;17:16-19;18:17-20;19:18-20",
        ),
    ];
    for (name, content, gs) in cases {
        assert_eq!(render(&p, content), gs_rows(gs), "{name}");
    }
}

/// §4.2 п. 2 до спрямления: кривая ниже страницы при flatness 0,2 не спрямляется и не
/// пишет точек — работа нулевая, пикселей нет. Та же кривая, записанная и спрямлённая,
/// пуста и в закраске; на странице она даёт рёбра.
#[test]
fn invisible_path_is_not_flattened() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 0.2,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let curve = |y: f64| {
        let content = format!("10 {y} m 2000 {b} -2000 {b} 90 {y} c h f", b = y + 50.0);
        parse(&p, &content).0
    };
    let below = curve(-60.0);
    let (runs, work) = fill(&below, &f).unwrap();
    assert!(runs.is_empty());
    assert_eq!(work, Work::default());
    let o = outline(&below, Method::Exact, 0.2, &frame, &limits).unwrap();
    assert!(o.edges() > 200);
    assert!(pixels(&o, &f, Paint::Rows).unwrap().0.is_empty());
    let (runs, work) = fill(&curve(10.0), &f).unwrap();
    assert!(!runs.is_empty() && work.edges > 200);
}

/// Предел `edges` — после §4.2 (ревью диффа правок части 1, п. 3): путь сверх предела
/// ниже страницы обтравку не задевает и отказа не даёт; тот же путь на странице —
/// `edges`. Рамка исходного пути досчитывается и за пределом: последняя кривая уходит
/// далеко за охранную рамку, а путь всё равно невидим.
#[test]
fn invisible_path_over_edge_limit_is_empty() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits {
        edges: 100,
        ..Limits::default()
    };
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 0.2,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let curves = |y: f64| {
        let mut content = format!("10 {y} m ");
        for _ in 0..20 {
            content.push_str(&format!("2000 {b} -2000 {b} 90 {y} c ", b = y + 50.0));
        }
        content.push_str(&format!("9000000000 {y} -9000000000 {y} 90 {y} c h f"));
        parse(&p, &content).0
    };
    let (runs, work) = fill(&curves(-60.0), &f).unwrap();
    assert!(runs.is_empty());
    assert_eq!(work, Work::default());
    let Err(Error::Limit { what, .. }) = fill(&curves(10.0), &f) else {
        panic!("на странице — предел")
    };
    assert_eq!(what, "edges");
}

/// Предел работы `work` (рёбра плюс записи) — до построения: на единицу меньше работы
/// заливки — отказ `work`, ровно работа — тот же итог, что без предела.
#[test]
fn work_limit_before_building() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let (path, _) = parse(&p, CIRCLE);
    let run = |work: u64| {
        let limits = Limits {
            work,
            ..Limits::default()
        };
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f)
    };
    let (runs, work) = run(u64::MAX).unwrap();
    let total = work.total();
    assert_eq!(total, work.edges as u64 + work.records);
    assert_eq!(run(total).unwrap(), (runs, work));
    let Err(Error::Limit { what, need, limit }) = run(total - 1) else {
        panic!("предел работы")
    };
    assert_eq!((what, need, limit), ("work", total, total - 1));
    // Предел памяти рабочих структур — тоже до выделения; оценка его не превышает.
    let limits = Limits {
        memory: 1000,
        ..Limits::default()
    };
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let Err(Error::Limit { what, .. }) = fill(&path, &f) else {
        panic!("предел памяти")
    };
    assert_eq!(what, "memory");
}

/// Детерминированный генератор для отношений.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// Число в [0, span) с шагом 1/256.
    fn coord(&mut self, span: u64) -> f64 {
        (self.next() % (span * 256)) as f64 / 256.0
    }
}

/// Отношение: `re` заливкой по §4 — тот же прямоугольник пикселей, что и правило
/// «любая часть» §5.2 по его вершинам в `fixed` (`research/21` §5.3, последняя строка).
#[test]
fn rect_fill_equals_any_part_rect() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let mut rng = Lcg(14);
    for _ in 0..400 {
        let (x, y) = (rng.coord(90), rng.coord(90));
        let (w, h) = (rng.coord(10) + 1.0 / 256.0, rng.coord(10) + 1.0 / 256.0);
        let mut path = Path::new(p.matrix);
        path.rect(x, y, w, h);
        for rule in [Rule::NonZero, Rule::EvenOdd] {
            let f = Fill {
                rule,
                coverage: Coverage::AnyPart,
                variant: crate::Variant::Opaque,
                flatness: 1.0,
                clip: &clip,
                frame: &frame,
                limits: &limits,
            };
            let (runs, _) = fill(&path, &f).unwrap();
            let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
            let b = o.bounds().unwrap();
            let rect = PixelRect {
                x0: b.x0.div_euclid(256) as i32,
                y0: b.y0.div_euclid(256) as i32,
                x1: ceil256(b.x1) as i32,
                y1: ceil256(b.y1) as i32,
            };
            assert_eq!(runs, Runs::from_rect(&rect), "{x} {y} {w} {h}");
        }
    }
}

/// Отношение: у пути из отрезков построчный вариант и цепочки с трапециями совпадают на
/// прямоугольниках (трапеция с вертикальными сторонами — те же столбцы, §4.6).
#[test]
fn rows_and_chains_agree_on_rects() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let mut rng = Lcg(7);
    for _ in 0..200 {
        let mut path = Path::new(p.matrix);
        for _ in 0..3 {
            path.rect(rng.coord(60), rng.coord(60), rng.coord(30), rng.coord(30));
        }
        let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
        for rule in [Rule::NonZero, Rule::EvenOdd] {
            let f = Fill {
                rule,
                coverage: Coverage::AnyPart,
                variant: crate::Variant::Opaque,
                flatness: 1.0,
                clip: &clip,
                frame: &frame,
                limits: &limits,
            };
            assert_eq!(
                pixels(&o, &f, Paint::Rows).unwrap().0,
                pixels(&o, &f, Paint::Chains).unwrap().0
            );
        }
    }
}

/// Отношение (охранная рамка, бриф Р4, A2): путь из отрезков с точками за ±2²³ — те же
/// пиксели, что тот же путь, заранее обрезанный внутри диапазона. Числа подобраны так,
/// что точки пересечения с рамкой и с прямоугольником обрезки — точные двоичные дроби.
#[test]
fn far_points_equal_clipped_path() {
    let page = Page {
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        width: 100,
        height: 100,
    };
    let frame = page.frame();
    let clip = page.clip();
    let limits = Limits::default();
    let run = |points: &[(f64, f64)]| {
        let mut path = Path::new(page.matrix);
        let (first, rest) = points.split_first().unwrap();
        path.move_to(first.0, first.1);
        for q in rest {
            path.line_to(q.0, q.1);
        }
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    // Наклон 1/1024 и −1/512: рёбра пересекают x = −2¹⁶ и x = 2¹⁶ + 100 рамки и x = ±2²⁰
    // обрезки в точках с двоичными дробями — без округления.
    let far = [
        (-33_554_432.0, -32_704.0),
        (60.0, 64.058_593_75),
        (60.0, 20.25),
        (16_777_216.0, -32_747.632_812_5),
    ];
    let runs = run(&far);
    assert!(!runs.is_empty());
    // Тот же путь, обрезанный тестом по x = ±2²⁰ (своя обрезка, не рамка): замыкание
    // дальних концов лежит ниже страницы.
    let clipped = [
        (-1_048_576.0, -960.0),
        far[1],
        far[2],
        (1_048_576.0, -2_027.632_812_5),
    ];
    let reference = run(&clipped);
    assert_eq!(runs, reference);
}

/// Отношение (охранная рамка, A2) для очень далёких точек: ребро к точке 10³⁰ или 10³⁶
/// пикселей идёт по той же прямой, что ребро к её образу на 2²⁰ — точка пересечения с
/// рамкой считается от ближнего конца, конечные координаты не зажимаются. Наклоны −1 и
/// ½ дают точные точки пересечения у обоих путей.
#[test]
fn huge_points_keep_the_line() {
    let page = Page {
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        width: 100,
        height: 100,
    };
    let frame = page.frame();
    let clip = page.clip();
    let limits = Limits::default();
    let run = |points: &[(f64, f64)]| {
        let mut path = Path::new(page.matrix);
        let (first, rest) = points.split_first().unwrap();
        path.move_to(first.0, first.1);
        for q in rest {
            path.line_to(q.0, q.1);
        }
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    let near = 1_048_576.0;
    for far in [1e30, 1e36] {
        // Наклон −1: в f64 у 60 − 10³⁰ шестьдесят теряется, ребро — ровно диагональ.
        let diagonal = run(&[(0.0, 60.0), (far, 60.0), (far, -far)]);
        let reference = run(&[(0.0, 60.0), (near, 60.0), (near, 60.0 - near)]);
        assert!(!reference.is_empty());
        assert_eq!(diagonal, reference, "{far}: наклон −1");
        // Наклон ½ у точки дальше 2¹⁰⁰ по обеим осям.
        let half = run(&[(0.0, 10.0), (far, 10.0 + far / 2.0), (0.0, 90.0)]);
        let reference = run(&[(0.0, 10.0), (near, 10.0 + near / 2.0), (0.0, 90.0)]);
        assert_eq!(half, reference, "{far}: наклон ½");
    }
}

/// Оба конца ребра далеко и по разные стороны рамки (ревью диффа правок части 1, п. 1):
/// страница 60 pt при 72 dpi, CTM — C×4 и C×5, C = `1000000000 0 0 1000000000 0 0 cm`
/// (`research/21` §1.4: [10³⁶ 0 0 −10³⁶ 0 60] во `f32` и [+∞ 0 0 −∞ 0 60]). gs 10.08.0:
/// `-1 -1 m 1 1 l 1 -1 l h f` — вся страница, `-1 -1 m 1 1 l -1 1 l h f` — пусто
/// (`measurements.md`, раздел 4, строки big36d, big36e, inf3, inf4). Диагональ
/// проходит через угол страницы: точка её пересечения с рамкой, посчитанная долей от
/// конца, уходила с прямой на сотни пикселей и больше, и заливка менялась на обратную.
#[test]
fn far_ends_on_both_sides_keep_the_line() {
    let full = Runs::from_rect(&PixelRect {
        x0: 0,
        y0: 0,
        x1: 60,
        y1: 60,
    });
    for scale in [1e36f32, f32::INFINITY] {
        let p = Page {
            matrix: [scale, 0.0, 0.0, -scale, 0.0, 60.0],
            width: 60,
            height: 60,
        };
        let below = paint(&p, "-1 -1 m 1 1 l 1 -1 l h f", 1.0);
        let above = paint(&p, "-1 -1 m 1 1 l -1 1 l h f", 1.0);
        assert_eq!(below, full, "{scale}: вся страница");
        assert!(above.is_empty(), "{scale}: пусто");
    }
}

/// Отношение: путь внутри диапазона рамка не трогает — точки контура те же при любой
/// рамке, в том числе опоры кривых между рамкой и 2²³.
#[test]
fn frame_leaves_in_range_paths() {
    let small = Frame::new(100, 100).unwrap();
    let large = Frame::new(MAX_SIDE_TEST, MAX_SIDE_TEST).unwrap();
    let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    path.move_to(10.0, 10.0);
    path.curve_to(8_000_000.0, 10.0, -8_000_000.0, 90.0, 90.0, 90.0);
    path.line_to(-7_000_000.0, 50.0);
    path.close();
    let limits = Limits::default();
    let a = outline(&path, Method::Exact, 1.0, &small, &limits).unwrap();
    let b = outline(&path, Method::Exact, 1.0, &large, &limits).unwrap();
    assert_eq!(a.points, b.points);
}

const MAX_SIDE_TEST: u32 = crate::guard::MAX_SIDE;

/// Отношения правил: тот же контур дважды по чёт-нечет — пусто (F15); обход в обратную
/// сторону вырезает дыру при ненулевом (F03), в одну сторону — нет (G05).
#[test]
fn rule_relations() {
    let p = page(72, 100.0);
    let square = paint(&p, "10 10 80 80 re f", 1.0);
    let same_way = paint(&p, "10 10 80 80 re 30 30 40 40 re f", 1.0);
    assert_eq!(square, same_way);
    let even_odd = paint(&p, "10 10 80 80 re 30 30 40 40 re f*", 1.0);
    let hole = paint(&p, "30 30 40 40 re f", 1.0);
    assert_eq!(even_odd.count() + hole.count(), square.count());
    assert!(even_odd.intersect(&hole).is_empty());
}

/// Счёт записей до построения не меньше построенных; предел `records` — до выделения.
#[test]
fn records_counted_before_building() {
    let p = page(150, 100.0);
    let frame = p.frame();
    let limits = Limits::default();
    let (path, _) = parse(&p, &format!("{CIRCLE} {} f", triangles(50)));
    let o = outline(&path, Method::Bisect, 1.0, &frame, &limits).unwrap();
    let range = Range { b: 0, end: 209 };
    let need = count_records(&o, &range);
    let mut out = Vec::new();
    walk(&o, &range, &mut out);
    assert!(out.len() as u64 <= need);
    let clip = p.clip();
    let tight = Limits {
        records: need - 1,
        ..Limits::default()
    };
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &tight,
    };
    assert!(matches!(
        fill(&path, &f),
        Err(Error::Limit {
            what: "records",
            ..
        })
    ));
}

/// «Центр» (`research/25` §20.6, §20.7): край ровно в центре столбца. Трапеции (путь
/// без кривых) красят при X_L ≤ x_c < X_R, построчный вариант (путь с вырожденной
/// кривой, flatness 0,5) — при L < x_c ≤ R: те же края, столбцы сдвинуты на один.
#[test]
fn center_boundary_by_variant() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let run = |content: &str, flatness: f64| {
        let (path, rule) = parse(&p, content);
        let f = Fill {
            rule,
            coverage: Coverage::Center,
            variant: crate::Variant::Opaque,
            flatness,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    let lines = "10.5 10 m 20.5 10 l 20.5 20 l 10.5 20 l h f";
    let curve = "10.5 10 m 20.5 10 l 20.5 20 l 10.5 20 10.5 20 10.5 20 c h f";
    let columns = |runs: &Runs| {
        let (_, spans) = runs.rows().nth(5).unwrap();
        spans.to_vec()
    };
    assert_eq!(columns(&run(lines, 1.0)), vec![[10, 20]]);
    assert_eq!(columns(&run(curve, 0.5)), vec![[11, 21]]);
}

/// «Центр»: у прямоугольника с целыми краями — то же, что «любая часть»; у выпуклой
/// фигуры — подмножество «любой части».
#[test]
fn center_coverage_relations() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let run = |content: &str, coverage| {
        let (path, rule) = parse(&p, content);
        let f = Fill {
            rule,
            coverage,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    let rect = "10 10 20 20 re f";
    assert_eq!(run(rect, Coverage::Center), run(rect, Coverage::AnyPart));
    for content in [
        CIRCLE,
        "37.25 60.75 m 71.25 78.25 l 30.25 18.50 l h f",
        "10.5 10.5 20 20 re f",
    ] {
        let center = run(content, Coverage::Center);
        let any = run(content, Coverage::AnyPart);
        assert!(center.count() < any.count());
        assert_eq!(center.intersect(&any), center);
    }
}

/// Прямоугольник под прозрачностью (`research/27` §17.2 п. 1) строит строки только внутри
/// рамки обтравки: `re` 10⁹ × 10⁹ pt — то же множество, что прямоугольник страницы, а
/// память работы — по странице, не по пути; предел памяти — до выделения.
#[test]
fn transparent_rect_is_built_inside_clip() {
    let p = page(72, 100.0);
    let clip = p.clip();
    let frame = p.frame();
    let run = |content: &str, memory: u64| {
        let (path, rule) = parse(&p, content);
        let limits = Limits {
            memory,
            ..Limits::default()
        };
        let f = Fill {
            rule,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Transparent,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f)
    };
    let (huge, work) = run(
        "-1000000000 -1000000000 2000000000 2000000000 re f",
        u64::MAX,
    )
    .unwrap();
    let (page_rect, _) = run("0 0 100 100 re f", u64::MAX).unwrap();
    assert_eq!(huge, page_rect);
    assert!(work.memory < 1 << 16, "память {}", work.memory);
    let Err(Error::Limit { what, .. }) =
        run("-1000000000 -1000000000 2000000000 2000000000 re f", 100)
    else {
        panic!("предел памяти")
    };
    assert_eq!(what, "memory");
}

/// Заливка `content` под прозрачностью (построчно) при 72 dpi на странице 100 pt
/// обтравкой `clip`: [`fill_twice`] и [`fill`] на одном входе.
fn twice_and_fill(content: &str, clip: Option<PixelRect>) -> ((Runs, Work, Twice), (Runs, Work)) {
    let p = page(72, 100.0);
    let clip = clip.map_or_else(|| p.clip(), Area::Rect);
    let frame = p.frame();
    let limits = Limits::default();
    let (path, rule) = parse(&p, content);
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Transparent,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    (fill_twice(&path, &f).unwrap(), fill(&path, &f).unwrap())
}

/// Две части со щелью 75,3…75,6 внутри столбца 75, по y 20…40 (`method/divg_syn_b429.py`).
const TWO_PARTS: &str =
    "70 20 m 75.3 20 l 75.3 40 l 70 40 l h 75.6 20 m 80 20 l 80 40 l 75.6 40 l h f";
/// Три части, щели 75,2…75,4 и 75,6…75,8 внутри столбца 75 (`method/brief_triple.py`).
const THREE_PARTS: &str = "70 20 m 75.2 20 l 75.2 40 l 70 40 l h 75.4 20 m 75.6 20 l 75.6 40 l \
     75.4 40 l h 75.8 20 m 80 20 l 80 40 l 75.8 40 l h f";

/// Пиксели двойного нанесения (бриф S1-39, Р4, А7): у двух частей со щелью уже пикселя —
/// одна запись на строку (столбец щели), у трёх — две записи того же пикселя; пиксели и
/// работа — как у [`fill`]; число разных пикселей списка — [`Work::double`].
#[test]
fn twice_lists_extra_row_hits() {
    for (content, per_row) in [(TWO_PARTS, 1), (THREE_PARTS, 2)] {
        let ((runs, work, twice), (plain_runs, plain_work)) = twice_and_fill(content, None);
        assert_eq!((&runs, work), (&plain_runs, plain_work));
        // y 20…40 pt — строки устройства 60…80 (страница 100 pt, ось y вниз).
        let want: Vec<(i32, i32)> = (60..80)
            .flat_map(|r| std::iter::repeat_n((r, 75), per_row))
            .collect();
        assert_eq!(twice, want, "{content}");
        let mut distinct = twice.clone();
        distinct.dedup();
        assert_eq!(work.double, distinct.len() as u64);
    }
}

/// Касание и перекрытие отрезков строки — слияние до покраски (§4.5): записей нет; вне
/// построчного варианта (непрозрачно, прямые) — тоже.
#[test]
fn twice_empty_without_split_pixel() {
    for content in [
        "70 20 m 75.3 20 l 75.3 40 l 70 40 l h 75.3 20 m 80 20 l 80 40 l 75.3 40 l h f",
        "70 20 m 75.4 20 l 75.4 40 l 70 40 l h 75.2 20 m 80 20 l 80 40 l 75.2 40 l h f",
    ] {
        let ((runs, work, twice), (plain_runs, plain_work)) = twice_and_fill(content, None);
        assert_eq!((&runs, work), (&plain_runs, plain_work));
        assert!(twice.is_empty(), "{content}: {twice:?}");
        assert_eq!(work.double, 0);
    }
    let p = page(72, 100.0);
    let (clip, frame, limits) = (p.clip(), p.frame(), Limits::default());
    let (path, rule) = parse(&p, TWO_PARTS);
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let (runs, work, twice) = fill_twice(&path, &f).unwrap();
    assert_eq!((runs, work), fill(&path, &f).unwrap());
    assert!(twice.is_empty());
}

/// Обтравка режет записи: остаются только строки внутри неё — те же, что у списка без
/// обтравки в этих строках.
#[test]
fn twice_cut_by_clip() {
    let clip = PixelRect {
        x0: 0,
        y0: 65,
        x1: 100,
        y1: 72,
    };
    for content in [TWO_PARTS, THREE_PARTS] {
        let ((runs, work, twice), (plain_runs, plain_work)) = twice_and_fill(content, Some(clip));
        assert_eq!((&runs, work), (&plain_runs, plain_work));
        let ((_, _, all), _) = twice_and_fill(content, None);
        let inside: Vec<(i32, i32)> = all
            .into_iter()
            .filter(|&(r, _)| (65..72).contains(&r))
            .collect();
        assert!(!inside.is_empty());
        assert_eq!(twice, inside, "{content}");
    }
}
