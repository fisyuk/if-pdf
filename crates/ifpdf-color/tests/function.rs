//! Функции (бриф Р6, A2): случаи F01–F18 `research/23` §10 (выход эталона, 16 бит, C
//! запасного DeviceCMYK) и отношения §3 и замеров Ф1–Ф4 `measurements.md`.

mod common;

use std::collections::BTreeMap;

use common::{alternate_c, calc, file, gs, open, parse, parse_in, sampled, stream, with_object};
use ifpdf_color::function::{Broken, Fault, Function, Quirks};
use ifpdf_color::{Error, Limits, Reading};

const CMYK: &str = "0 1 0 1 0 1 0 1";

/// Отсчёты C при M = Y = K = 0.
fn c_only(c: &[u32]) -> Vec<u32> {
    c.iter().flat_map(|&c| [c, 0, 0, 0]).collect()
}

fn t0l(extra: &str) -> Vec<u8> {
    sampled(&[5], 8, &c_only(&[0, 64, 128, 192, 255]), 4, extra)
}

fn t0lz(extra: &str) -> Vec<u8> {
    sampled(&[7], 8, &c_only(&[0, 255, 0, 255, 0, 200, 30]), 4, extra)
}

fn t2(n: &str) -> Vec<u8> {
    format!("<</FunctionType 2 /Domain [0 1] /C0 [0.1 0 0 0] /C1 [0.9 0 0 0] {n}>>").into_bytes()
}

fn t3() -> Vec<u8> {
    b"<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [\
      <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.2 0 0 0] /N 1>> \
      <</FunctionType 2 /Domain [0 1] /C0 [0.8 0 0 0] /C1 [1 0 0 0] /N 1>>]>>"
        .to_vec()
}

fn t4(program: &str) -> Vec<u8> {
    calc(program, "-10 10 0 1 0 1 0 1")
}

/// Первый выход функции на тоне `token` (чтение gs) по чтению `reading`.
fn first(function: &Function, token: &str, reading: Reading) -> Result<f32, Fault> {
    let mut out = [0f32; 4];
    function.eval(&[gs(token)], &mut out, reading)?;
    Ok(out[0])
}

/// C 16 бит по случаю §10: функция, тон, ожидание.
fn c16(body: Vec<u8>, token: &str) -> u16 {
    let function = parse(body, Reading::Gs).expect("функция");
    alternate_c(first(&function, token, Reading::Gs).expect("вычисление"))
}

#[test]
fn cases_f01_f18() {
    assert_eq!(c16(t0l(""), "0.3"), 19736, "F01");
    assert_eq!(c16(t0l(""), "1"), 65535, "F02");
    assert_eq!(c16(t0lz("/Order 3"), "0.25"), 32767, "F03");
    assert_eq!(c16(t0lz("/Order 3"), "0.5"), 65535, "F04");
    assert_eq!(c16(t0lz(""), "0.25"), 32767, "F05");
    assert_eq!(c16(t0l("/Encode [4 0]"), "0.3"), 46055, "F06");
    // F07 (`/Order 3` с `/Encode`) — по стандарту, `order3_encode_applies`.
    assert_eq!(c16(t0l("/Decode [1 0 0 1 0 1 0 1]"), "0.3"), 45797, "F08");
    // F09: данных 8 байт из 20 — ошибка создания (§2.3 п. 5).
    let short = stream(
        &format!("/FunctionType 0 /Domain [0 1] /Range [{CMYK}] /Size [5] /BitsPerSample 8"),
        &[0; 8],
    );
    assert!(parse(short, Reading::Gs).is_err(), "F09");
    assert_eq!(c16(t2("/N 2.2"), "0.5"), 17962, "F10");
    assert_eq!(c16(t2(""), "0.5"), 58982, "F11");
    // F12 (граница типа 3) — по стандарту, `stitching_boundary_goes_right`.
    assert_eq!(c16(t3(), "0.5001"), 52430, "F13");
    assert_eq!(
        c16(t4("{ 16777216 add 16777216 sub 0 0 0 }"), "0.3"),
        0,
        "F14"
    );
    assert_eq!(
        c16(t4("{ 10 mul round 10 div 0 0 0 }"), "0.35"),
        26214,
        "F15"
    );
    assert_eq!(
        c16(t4("{ 3 mul abcdefgh 3 div 0 0 0 }"), "0.5"),
        21845,
        "F16"
    );
    // F17: деление на 0 — ошибка вычисления, закраска отменяется.
    let zero = parse(t4("{ 0 div 0 0 0 }"), Reading::Gs).expect("функция");
    assert_eq!(
        first(&zero, "0.5", Reading::Gs),
        Err(Fault::DivideByZero),
        "F17"
    );
    assert_eq!(
        c16(t4("{ 0.5 0.9 0.8 4 -1 roll 0 0 0 }"), "0.3"),
        19660,
        "F18"
    );
}

/// С2, ISO 32000-1 §7.10.4: интервалы `/Bounds` полуоткрытые, «closed on the left and
/// open on the right» — вход ровно на границе идёт в правую подфункцию при любом чтении.
/// Замер gs (§10 F12): левая, f₁(1) = 0,2 → C 51; по стандарту f₂(0) = 0,8.
#[test]
fn stitching_boundary_goes_right() {
    let f12 = parse(t3(), Reading::Gs).expect("функция");
    let mut out = [0f32; 4];
    for reading in [Reading::Gs, Reading::Standard] {
        let quirks = f12.eval(&[0.5], &mut out, reading).expect("вычисление");
        assert!(quirks.contains(Quirks::BOUNDARY), "{reading:?}");
        // Правая подфункция в начале своего отрезка: f₂(0) = C0 = 0,8.
        assert_eq!(alternate_c(out[0]), alternate_c(0.8), "{reading:?}");
    }
    let quirks = f12.eval(&[0.4], &mut out, Reading::Gs).expect("вычисление");
    assert!(!quirks.contains(Quirks::BOUNDARY));
}

/// С1, ISO 32000-1 §7.10.2: eᵢ = Interpolate(xᵢ′, Domain₂ᵢ, Domain₂ᵢ₊₁, Encode₂ᵢ,
/// Encode₂ᵢ₊₁) при любом `/Order` — `/Encode` действует и при `/Order 3`. Замер gs (§10
/// F07): не учитывается, F07 = F01. Тождество: при `/Domain [0 1]`, `/Size [5]` и
/// `/Encode [4 0]` e = 4 − 4x = 4·(1 − x) — та же точка, что у функции без `/Encode` на
/// входе 1 − x (умножение на 4 точное), f(x) = f₀(1 − x) побитно при любом чтении.
#[test]
fn order3_encode_applies() {
    let f07 = parse(t0l("/Encode [4 0] /Order 3"), Reading::Gs).expect("функция");
    assert!(f07.quirks().contains(Quirks::ORDER3_ENCODE));
    let f0 = parse(t0l("/Order 3"), Reading::Gs).expect("функция");
    for reading in [Reading::Gs, Reading::Standard] {
        for k in 0..=200 {
            let x = k as f32 / 200.0;
            let (mut a, mut b) = ([0f32; 4], [0f32; 4]);
            f07.eval(&[x], &mut a, reading).expect("вычисление");
            f0.eval(&[1.0 - x], &mut b, reading).expect("вычисление");
            assert_eq!(
                a.map(f32::to_bits),
                b.map(f32::to_bits),
                "{reading:?}, x = {x}"
            );
        }
    }
    // Значение gs (`/Encode` не учтён) — f₀(x), а не f₀(1 − x).
    let (mut a, mut b) = ([0f32; 4], [0f32; 4]);
    f07.eval(&[0.3], &mut a, Reading::Gs).expect("вычисление");
    f0.eval(&[0.3], &mut b, Reading::Gs).expect("вычисление");
    assert_ne!(a, b);
    // `/Encode`, равный умолчанию, — не странность.
    let plain = parse(t0l("/Encode [0 4] /Order 3"), Reading::Gs).expect("функция");
    assert!(!plain.quirks().contains(Quirks::ORDER3_ENCODE));
}

/// Код и текст предупреждений части 4 (решение координатора 2026-11-29): «по стандарту,
/// gs иначе» — `pdf.by_standard` и текст «по стандарту (ISO 32000-1 §…), gs иначе: …»;
/// странности недопустимого входа и чтения gs — свои коды, не `pdf.by_standard` и не
/// `pdf.gs_limit`.
#[test]
fn by_standard_warnings() {
    assert_eq!(ifpdf_color::BY_STANDARD, "pdf.by_standard");
    let standard = [
        Quirks::ORDER3_ENCODE,
        Quirks::BOUNDARY,
        Quirks::DOMAIN4,
        Quirks::RANGE,
        Quirks::NOT_BOOL,
    ];
    for flag in standard {
        let (code, text) = flag.warning().expect("предупреждение");
        assert_eq!(code, ifpdf_color::BY_STANDARD, "{flag:?}");
        assert!(
            text.starts_with("by the standard (ISO 32000-1 §") && text.contains("), gs differs: "),
            "{flag:?}: {text}"
        );
    }
    for flag in [
        Quirks::NO_EXPONENT,
        Quirks::EIGHT_LETTERS,
        Quirks::LONG_NUMBER,
        Quirks::BOOL_INT,
        Quirks::BARE_IF,
    ] {
        let (code, _) = flag.warning().expect("предупреждение");
        assert!(
            !matches!(code, "pdf.by_standard" | "pdf.gs_limit"),
            "{flag:?}: {code}"
        );
    }
}

/// Откаты «ст.» (A2) на недопустимом входе: тип 2 без `/N`, оператор из 8 букв.
#[test]
fn readings_and_standard_rollbacks() {
    let f11 = parse(t2(""), Reading::Gs).expect("функция");
    assert!(f11.quirks().contains(Quirks::NO_EXPONENT));
    assert!(
        parse(t2(""), Reading::Standard).is_err(),
        "тип 2 без /N (ст.)"
    );

    let f16 = parse(t4("{ 3 mul abcdefgh 3 div 0 0 0 }"), Reading::Gs).expect("функция");
    assert!(f16.quirks().contains(Quirks::EIGHT_LETTERS));
    assert!(
        parse(t4("{ 3 mul abcdefgh 3 div 0 0 0 }"), Reading::Standard).is_err(),
        "оператор из 8 букв (ст.)"
    );
    // Оператор из 7 букв — ошибка создания и у gs (§3.4).
    assert!(parse(t4("{ 3 mul abcdefg 3 div 0 0 0 }"), Reading::Gs).is_err());
}

/// §3.1 п. 5: при φ = 0 соседний отсчёт не читается — `/Size [2]` с ровно двумя
/// отсчётами, вход на правом краю `/Domain` даёт последний отсчёт.
#[test]
fn zero_phase_reads_no_neighbour() {
    let function = parse(sampled(&[2], 8, &[10, 200], 1, ""), Reading::Gs).expect("функция");
    let mut out = [0f32; 1];
    function
        .eval(&[1.0], &mut out, Reading::Gs)
        .expect("вычисление");
    let mut last = [0f32; 1];
    // Тот же отсчёт напрямую: функция из одного узла.
    let single = parse(sampled(&[1], 8, &[200], 1, ""), Reading::Gs).expect("функция");
    single
        .eval(&[0.0], &mut last, Reading::Gs)
        .expect("вычисление");
    assert_eq!(out, last);
}

/// Ф5: `/Order 3` при Size 2 — прямая, как `/Order 1`.
#[test]
fn cubic_of_two_nodes_is_linear() {
    let samples = c_only(&[13, 241]);
    let linear = parse(sampled(&[2], 8, &samples, 4, ""), Reading::Gs).expect("функция");
    let cubic = parse(sampled(&[2], 8, &samples, 4, "/Order 3"), Reading::Gs).expect("функция");
    for k in 0..=1000 {
        let x = k as f32 / 1000.0;
        let (mut a, mut b) = ([0f32; 4], [0f32; 4]);
        linear.eval(&[x], &mut a, Reading::Gs).expect("вычисление");
        cubic.eval(&[x], &mut b, Reading::Gs).expect("вычисление");
        assert!((a[0] - b[0]).abs() <= 1e-6, "x = {x}: {} и {}", a[0], b[0]);
    }
}

/// §3.4: во float `t + 2²⁴ − 2²⁴` = 0 при t ∈ (0, 1), в double было бы t.
#[test]
fn calculator_is_float() {
    let function = parse(t4("{ 16777216 add 16777216 sub 0 0 0 }"), Reading::Gs).expect("функция");
    for k in 1..100 {
        let mut out = [1f32; 4];
        function
            .eval(&[k as f32 / 100.0], &mut out, Reading::Gs)
            .expect("вычисление");
        assert_eq!(out[0], 0.0);
    }
}

/// `bitshift`: вправо — логический сдвиг (ревьюер: 252 вправо на 1 = 126, C 32381).
#[test]
fn bitshift() {
    let shifted = c16(t4("{ pop 252 -1 bitshift 255 div 0 0 0 }"), "0.5");
    let direct = c16(t4("{ pop 126 255 div 0 0 0 }"), "0.5");
    assert_eq!((shifted, direct), (32381, 32381));
    let left = parse(t4("{ pop 1 3 bitshift 0 0 0 }"), Reading::Gs).expect("функция");
    let mut out = [0f32; 4];
    left.eval(&[0.0], &mut out, Reading::Gs)
        .expect("вычисление");
    assert_eq!(out[0], 8.0);
    // 15 — за `/Range` [−10, 10] у `t4`: свой `/Range` шире (С3 зажал бы).
    let logical = parse(
        calc("{ pop -1 -28 bitshift 0 0 0 }", "-100 100 0 1 0 1 0 1"),
        Reading::Gs,
    )
    .expect("функция");
    logical
        .eval(&[0.0], &mut out, Reading::Gs)
        .expect("вычисление");
    assert_eq!(out[0], 15.0);
    let far = parse(t4("{ pop 1 32 bitshift 0 0 0 }"), Reading::Gs).expect("функция");
    far.eval(&[0.0], &mut out, Reading::Gs).expect("вычисление");
    assert_eq!(out[0], 0.0);
}

/// Каждая ошибка вычисления §2.3 п. 5 и §3.4 — свой вид.
#[test]
fn faults_are_distinct() {
    let cases = [
        ("{ 0 div 0 0 0 }", Fault::DivideByZero),
        ("{ pop 1 0 idiv 0 0 0 }", Fault::DivideByZero),
        ("{ neg sqrt 0 0 0 }", Fault::Undefined),
        ("{ pop 0 0 0 }", Fault::FewResults),
        ("{ pop true 0 0 0 }", Fault::BoolResult),
        ("{ true add 0 0 0 }", Fault::Type),
        ("{ pop pop 0 0 0 0 }", Fault::StackUnderflow),
        ("{ 10 copy 0 0 0 }", Fault::Range),
    ];
    for (program, fault) in cases {
        let function = parse(t4(program), Reading::Gs).expect(program);
        let mut out = [0f32; 4];
        assert_eq!(
            function.eval(&[0.5], &mut out, Reading::Gs),
            Err(fault),
            "{program}"
        );
    }
    // Стек больше 256.
    let deep = format!("{{ {} }}", "dup ".repeat(256));
    let function = parse(t4(&deep), Reading::Gs).expect("функция");
    let mut out = [0f32; 4];
    assert_eq!(
        function.eval(&[0.5], &mut out, Reading::Gs),
        Err(Fault::StackOverflow)
    );
    // `ln 0` — −∞ без ошибки, как gs (§3.4; стандарт §7.10.5.2 — ошибка: битый вход,
    // случай 2, `pdf.content`); `/Range` [−10, 10] его не зажимает, зажим — у запасного.
    let ln = parse(t4("{ pop 0 ln 0 0 0 }"), Reading::Gs).expect("функция");
    let quirks = ln.eval(&[0.5], &mut out, Reading::Gs).expect("ln 0");
    assert_eq!(out[0], f32::NEG_INFINITY);
    assert!(quirks.contains(Quirks::INFINITE));
    assert!(!quirks.contains(Quirks::RANGE));
}

/// Ошибки создания (§2.3 п. 5, §3.1, Ф1, Ф2).
#[test]
fn creation_errors() {
    let bad_bits = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 3",
        &[0, 0],
    );
    assert!(parse(bad_bits, Reading::Gs).is_err(), "bps 3");
    let order = sampled(&[2], 8, &[0, 255], 1, "/Order 2");
    assert!(parse(order, Reading::Gs).is_err(), "/Order 2");
    let sub = |c0: &str, c1: &str| {
        format!("<</FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1>>")
    };
    let (g1, g2, g3) = (
        sub("0 0 0 0", "0.2 0 0 0"),
        sub("0.8 0 0 0", "1 0 0 0"),
        sub("0.4 0 0 0", "0.6 0 0 0"),
    );
    // Ф1: длины /Bounds, /Encode, /Functions не сходятся.
    let stitch = |functions: &str, bounds: &str, encode: &str| {
        format!("<</FunctionType 3 /Domain [0 1] /Functions [{functions}] /Bounds [{bounds}] /Encode [{encode}]>>")
            .into_bytes()
    };
    let pair = format!("{g1} {g2}");
    let broken = [
        stitch(&pair, "", "0 1 0 1"),
        stitch(&pair, "0.3 0.6", "0 1 0 1"),
        stitch(&pair, "0.5", "0 1 0"),
        stitch(&pair, "0.5", "0 1 0 1 0 1"),
        stitch(&g1, "0.5", "0 1 0 1"),
        stitch(&format!("{g1} {g2} {g3}"), "0.5", "0 1 0 1"),
    ];
    for (index, body) in broken.into_iter().enumerate() {
        assert!(parse(body, Reading::Gs).is_err(), "Ф1 № {index}");
    }
    // Ф2: длины /C0 и /C1 разные, в том числе нет одного ключа при n > 1.
    let exponential =
        |keys: &str| format!("<</FunctionType 2 /Domain [0 1] {keys} /N 1>>").into_bytes();
    for keys in [
        "/C0 [0.1] /C1 [0.9 0 0 0]",
        "/C0 [0.1 0 0 0] /C1 [0.9]",
        "/C1 [0.9 0.5 0 0]",
        "/C0 [0.1 0.5 0 0]",
        "/C0 [0.1 0 0] /C1 [0.9 0 0 0]",
    ] {
        assert!(parse(exponential(keys), Reading::Gs).is_err(), "Ф2 {keys}");
    }
    assert!(
        parse(exponential(""), Reading::Gs).is_ok(),
        "умолчания /C0 [0] /C1 [1]"
    );
}

/// С3, ISO 32000-1 §7.10.1, табл. 38: «Output values outside the declared range shall
/// be clipped» — свой `/Range` типа 3 и типа 4 зажимает выход при любом чтении. Замер gs
/// Ф1: не зажимает (тип 3 с `/Range [0 0.5 …]` на 0,7 даёт f₂ > 0,5).
#[test]
fn own_range_clips() {
    let t3_range = String::from_utf8(t3()).expect("текст").replace(
        "/Domain [0 1] /Bounds",
        "/Domain [0 1] /Range [0 0.5 0 1 0 1 0 1] /Bounds",
    );
    // Тип 4 с узким `/Range` у первого выхода: та же программа, что выдаёт 0,7.
    let t4_range = calc("{ pop 0.7 0 0 0 }", "0 0.5 0 1 0 1 0 1");
    for (name, body) in [("тип 3", t3_range.into_bytes()), ("тип 4", t4_range)] {
        let function = parse(body, Reading::Gs).expect("функция");
        for reading in [Reading::Gs, Reading::Standard] {
            let mut out = [0f32; 4];
            let quirks = function
                .eval(&[gs("0.7")], &mut out, reading)
                .expect("вычисление");
            assert_eq!(out[0], 0.5, "{name} {reading:?}");
            assert!(quirks.contains(Quirks::RANGE), "{name} {reading:?}");
        }
    }
    // Нижняя граница: −0,5 при `/Range [0 1 …]` — 0.
    let low = parse(calc("{ pop -0.5 0 0 0 }", "0 1 0 1 0 1 0 1"), Reading::Gs).expect("функция");
    let mut out = [0f32; 4];
    let quirks = low.eval(&[0.5], &mut out, Reading::Gs).expect("вычисление");
    assert_eq!(out[0], 0.0);
    assert!(quirks.contains(Quirks::RANGE));
    // Перевёрнутый `/Range` (табл. 38 велит min ≤ max) — битый вход; gs жалуется и не
    // строит пространство (замер ревью диффа части 4, типы 0, 2, 3, 4): правило (3) —
    // ошибка создания функции, как у перевёрнутого `/Domain`.
    let reversed3 = String::from_utf8(t3())
        .expect("текст")
        .replace(
            "/Domain [0 1] /Bounds",
            "/Domain [0 1] /Range [0.5 0 0 1 0 1 0 1] /Bounds",
        )
        .into_bytes();
    let sampled = t0l("");
    let key: &[u8] = b"/Range [0 1 0 1 0 1 0 1]";
    let at = sampled
        .windows(key.len())
        .position(|window| window == key)
        .expect("/Range типа 0");
    let mut reversed0 = sampled[..at].to_vec();
    reversed0.extend_from_slice(b"/Range [0.6 0.2 0 1 0 1 0 1]");
    reversed0.extend_from_slice(&sampled[at + key.len()..]);
    for (name, body) in [
        ("тип 0", reversed0),
        ("тип 2", t2("/N 1 /Range [0.6 0.2 0 1 0 1 0 1]")),
        ("тип 3", reversed3),
        ("тип 4", calc("{ pop 0.7 0 0 0 }", "0.5 0 0 1 0 1 0 1")),
    ] {
        assert!(parse(body, Reading::Gs).is_err(), "{name}");
    }
    // В пределах `/Range` — без зажима и без странности.
    let function =
        parse(calc("{ pop 0.3 0 0 0 }", "0 0.5 0 1 0 1 0 1"), Reading::Gs).expect("функция");
    let mut out = [0f32; 4];
    let quirks = function
        .eval(&[0.5], &mut out, Reading::Gs)
        .expect("вычисление");
    assert_eq!(out[0], 0.3);
    assert!(!quirks.contains(Quirks::RANGE));
}

/// Ф3: лексемы чисел длиннее предела разбора.
#[test]
fn long_number_tokens() {
    let value = |token: &str| -> Option<f32> {
        let function = parse(t4(&format!("{{ pop {token} 0 0 0 }}")), Reading::Gs).ok()?;
        let mut out = [0f32; 4];
        function
            .eval(&[0.5], &mut out, Reading::Gs)
            .expect("вычисление");
        Some(out[0])
    };
    assert_eq!(value("0000000000000001"), Some(1.0));
    assert_eq!(value("00000000000000001"), None);
    assert_eq!(value("000000000000000.5"), Some(0.0));
    assert_eq!(value("0000000000000000.5"), Some(0.0));
    assert_eq!(value("00000000000000000.5"), None);
    assert_eq!(value("-0000000000000001"), None);
    assert_eq!(
        alternate_c(value("0000000000000.987654321").expect("число")),
        64225
    );
    let function = parse(t4("{ pop 000000000000000.5 0 0 0 }"), Reading::Gs).expect("функция");
    assert!(function.quirks().contains(Quirks::LONG_NUMBER));
}

/// С4, ISO 32000-1 §7.10.1, табл. 38: «Input values outside the declared domain shall be
/// clipped» — вход типа 4 за `/Domain` зажат при любом чтении, как у типа 2 (тот же вход
/// и то же отображение x → C). Замер gs Ф4: тип 4 не зажимает (C 52428 на 0,8).
#[test]
fn calculator_domain_clamped() {
    let body = stream(
        &format!("/FunctionType 4 /Domain [0 0.5] /Range [{CMYK}]"),
        b"{ 0 0 0 }",
    );
    let exponential =
        b"<</FunctionType 2 /Domain [0 0.5] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>".to_vec();
    let exponential = parse(exponential, Reading::Gs).expect("функция");
    let mut out = [0f32; 4];
    exponential
        .eval(&[gs("0.8")], &mut out, Reading::Gs)
        .expect("вычисление");
    let clamped = out[0];
    let function = parse(body, Reading::Gs).expect("функция");
    for reading in [Reading::Gs, Reading::Standard] {
        let quirks = function
            .eval(&[gs("0.8")], &mut out, reading)
            .expect("вычисление");
        assert_eq!(out[0], clamped, "{reading:?}");
        assert!(quirks.contains(Quirks::DOMAIN4), "{reading:?}");
    }
    let quirks = function
        .eval(&[gs("0.3")], &mut out, Reading::Gs)
        .expect("вычисление");
    assert_eq!(out[0], gs("0.3"));
    assert!(!quirks.contains(Quirks::DOMAIN4));
}

/// Оценка работы (бриф Р6): 2^m у `/Order 1`, 4^m у `/Order 3`, операторы типа 4,
/// тип 3 — 1 и наибольшая подфункция.
#[test]
fn costs() {
    let order1 = parse(sampled(&[2, 2, 2], 8, &[0; 8], 1, ""), Reading::Gs).expect("функция");
    assert_eq!(order1.cost(), 8);
    let order3 =
        parse(sampled(&[2, 2, 2], 8, &[0; 8], 1, "/Order 3"), Reading::Gs).expect("функция");
    assert_eq!(order3.cost(), 64);
    let program = parse(
        t4("{ dup 0.5 gt { pop 1 } { pop 0 } ifelse 0 0 0 }"),
        Reading::Gs,
    )
    .expect("функция");
    assert_eq!(program.cost(), 11);
    assert_eq!(parse(t3(), Reading::Gs).expect("функция").cost(), 2);
}

/// `if`, `ifelse`, сравнения и стековые операторы.
#[test]
fn calculator_control() {
    let function = parse(
        t4("{ dup 0.5 gt { pop 1 } { pop 0 } ifelse dup 1 eq { 0.25 } { 0.75 } ifelse 0 0 }"),
        Reading::Gs,
    )
    .expect("функция");
    let mut out = [0f32; 4];
    function
        .eval(&[0.7], &mut out, Reading::Gs)
        .expect("вычисление");
    assert_eq!(&out[..2], &[1.0, 0.25]);
    function
        .eval(&[0.3], &mut out, Reading::Gs)
        .expect("вычисление");
    assert_eq!(&out[..2], &[0.0, 0.75]);
    // Процедура не перед if — ошибка создания.
    assert!(parse(t4("{ { 1 } 0 0 0 0 }"), Reading::Gs).is_err());
}

/// С5, ISO 32000-1 §7.10.5.1: операторы типа 4 — как в PostScript, `not` булева —
/// логическое отрицание; так при любом чтении. Замер gs В2 (`measurements.md`,
/// `m_not.py`, 20 из 20): булево — целое 0/1, `not` побитовое, условие — «не 0»;
/// `true not` — истина. Где gs решил бы иначе — странность `NOT_BOOL`. Столбец gs —
/// выход замера, столбец стандарта — логика.
#[test]
fn calculator_not_of_bool() {
    for (program, gs, standard) in [
        ("true not", 1.0, 0.0),
        ("false not", 1.0, 1.0),
        ("true not not", 1.0, 1.0),
        ("false not not", 0.0, 0.0),
        ("true not false eq", 0.0, 1.0),
        ("false not true eq", 0.0, 1.0),
        ("true not true ne", 1.0, 1.0),
        ("true not true and", 0.0, 0.0),
        ("true not false or", 1.0, 0.0),
        ("false not true xor", 1.0, 0.0),
        ("1 2 lt not", 1.0, 0.0),
        ("0.9 0.7 gt not", 1.0, 0.0),
        ("0.5 0.7 gt not", 1.0, 1.0),
    ] {
        let body = t4(&format!("{{ pop {program} {{ 1 }} {{ 0 }} ifelse 0 0 0 }}"));
        for reading in [Reading::Gs, Reading::Standard] {
            let function = parse(body.clone(), reading).expect("функция");
            let mut out = [0f32; 4];
            let quirks = function
                .eval(&[0.5], &mut out, reading)
                .expect("вычисление");
            assert_eq!(out[0], standard, "{program} {reading:?}");
            // Странность — только где gs расходится с отрицанием.
            let odd = program.contains("not") && gs != standard;
            assert_eq!(
                quirks.contains(Quirks::NOT_BOOL),
                odd,
                "{program} {reading:?}"
            );
        }
    }
}

/// `eq`, `ne` булева с числом — ошибка вычисления `Fault::Type` (у gs «error executing
/// PDF token», закраска отменена; программы ревьюера, ревью диффа шага 4, п. 3).
#[test]
fn calculator_bool_with_number_is_type_error() {
    for program in ["true 1 eq", "1 true eq", "true 0 ne"] {
        let body = t4(&format!("{{ pop {program} {{ 1 }} {{ 0 }} ifelse 0 0 0 }}"));
        for reading in [Reading::Gs, Reading::Standard] {
            let function = parse(body.clone(), reading).expect("функция");
            let mut out = [0f32; 4];
            assert_eq!(
                function.eval(&[0.5], &mut out, reading),
                Err(Fault::Type),
                "{program} {reading:?}"
            );
        }
    }
}

/// Исход программы `{ pop … }` на тоне 0,5 при обоих чтениях: первый выход или ошибка
/// вычисления, и странности.
fn outcome(program: &str, reading: Reading) -> (Result<f32, Fault>, Quirks) {
    let function = parse(t4(&format!("{{ pop {program} }}")), reading).expect("функция");
    let mut out = [0f32; 4];
    match function.eval(&[0.5], &mut out, reading) {
        Ok(quirks) => (Ok(out[0]), quirks | function.quirks()),
        Err(fault) => (Err(fault), function.quirks()),
    }
}

/// `and`, `or`, `xor` булева с целым (замер В4 `measurements.md`, `m_logic.py`; строка
/// очереди шага 5): булево снизу и целое сверху gs молча считает над целыми — истина 1,
/// `true not` −2, — итог булев (выходом — ошибка, в `eq` с числом — ошибка, с булевым —
/// сравнение); целое снизу и булево сверху, вещественное с булевым — ошибка вычисления
/// (у gs «error executing PDF token»). Ожидание — выход замера; странность `BOOL_INT`
/// (`pdf.content`) — только у принятых.
#[test]
fn calculator_bool_with_int_on_top() {
    let branch = |b: &str| format!("{b} {{ 1 }} {{ 0 }} ifelse 0 0 0");
    let silent: Vec<(String, f32)> = [
        ("true 1 and", 1.0),
        ("true 0 and", 0.0),
        ("true 2 and", 0.0),
        ("true 3 and", 1.0),
        ("false 1 or", 1.0),
        ("false 0 or", 0.0),
        ("false 2 or", 1.0),
        ("true 0 xor", 1.0),
        ("true 1 xor", 0.0),
        ("true 3 xor", 1.0),
        ("true not 1 and", 0.0),
        ("true not 2 and", 1.0),
        ("false not 1 xor", 1.0),
        ("true 1 and true eq", 1.0),
        ("true 1 and true and", 1.0),
        ("true 0 and 1 or", 1.0),
    ]
    .into_iter()
    .map(|(b, gs)| (branch(b), gs))
    .collect();
    let faults: Vec<(String, Fault)> = [
        ("1 true and", Fault::Type),
        ("1 true or", Fault::Type),
        ("0 true xor", Fault::Type),
        ("2 false or", Fault::Type),
        ("true 1.0 and", Fault::Type),
        ("1.0 true and", Fault::Type),
        ("1.0 1 and", Fault::Type),
        ("true 1 and 1 eq", Fault::Type),
    ]
    .into_iter()
    .map(|(b, fault)| (branch(b), fault))
    .chain(
        [
            ("true 1 and 0 0 0", Fault::BoolResult),
            ("true 3 and 0 0 0", Fault::BoolResult),
            ("true not 3 and 0 0 0", Fault::BoolResult),
            ("true 1 and 0.5 mul 0 0 0", Fault::Type),
            ("true 1 and not 2 add 0 0 0", Fault::Type),
            ("true 1 and 1 bitshift 0.25 mul 0 0 0", Fault::Type),
        ]
        .into_iter()
        .map(|(p, fault)| (p.to_string(), fault)),
    )
    .collect();
    for reading in [Reading::Gs, Reading::Standard] {
        for (program, gs) in &silent {
            let (value, quirks) = outcome(program, reading);
            assert_eq!(value, Ok(*gs), "{program} {reading:?}");
            assert!(quirks.contains(Quirks::BOOL_INT), "{program} {reading:?}");
        }
        for (program, fault) in &faults {
            assert_eq!(outcome(program, reading).0, Err(*fault), "{program}");
        }
    }
}

/// `if`, `ifelse` без процедур (замер В4; строка очереди шага 5): gs молча пропускает
/// оператор, стек не меняется — итог верхние n значений (`… 0.25 0.75 ifelse 0 0 0` —
/// C 0,75, программа ревьюера: C 49151); булево, оставленное пропуском наверху, — ошибка
/// булева результата. Странность `BARE_IF` (`pdf.content`). Неверные формы с процедурами
/// (одна у `ifelse`, две у `if`, число между процедурой и `if`) gs тоже рисует, но
/// движок их не принимает (строка очереди) — ошибка создания.
#[test]
fn calculator_bare_if_is_skipped() {
    let skipped = [
        ("1 2 lt not 0.25 0.75 ifelse 0 0 0", 0.75),
        ("0.1 0.2 0.3 0.4 0.5 0.6 0.7 ifelse", 0.4),
        ("0.1 0.2 0.3 0.4 0.5 0.6 0.7 if", 0.4),
        ("ifelse 0.1 0.2 0.3 0.4", 0.1),
        ("if 0.1 0.2 0.3 0.4", 0.1),
        ("0.1 0.2 0.3 0.4 ifelse ifelse", 0.1),
        ("0.1 0.2 0.3 0.4 true { 0.5 0.6 ifelse } if", 0.3),
        ("0.1 0.2 0.3 0.4 true { 0.5 if } { 0.6 } ifelse", 0.2),
        ("true { 0.9 } if if 0 0 0", 0.9),
        ("true { 0.9 } { 0.8 } ifelse ifelse 0 0 0", 0.9),
        ("0.6 ifelse true { 0.9 } if 0 0 0", 0.9),
    ];
    for reading in [Reading::Gs, Reading::Standard] {
        for (program, gs) in skipped {
            let (value, quirks) = outcome(program, reading);
            assert_eq!(value, Ok(gs), "{program} {reading:?}");
            assert!(quirks.contains(Quirks::BARE_IF), "{program} {reading:?}");
        }
        for program in [
            "0.1 0.2 0.3 0.4 true ifelse",
            "0.1 0.2 0.3 0.4 true if",
            "0.1 0.2 0.3 0.4 true ifelse true { 0.9 } if",
        ] {
            assert_eq!(
                outcome(program, reading).0,
                Err(Fault::BoolResult),
                "{program}"
            );
        }
        for program in [
            "true { 0.9 } ifelse 0 0 0",
            "true { 0.9 } { 0.8 } if 0 0 0",
            "0.1 0.2 0.3 0.4 true { 0.9 } 0.5 if",
            "0.1 0.2 0.3 0.4 true { 0.9 } { 0.8 } { 0.7 } ifelse",
            "0.1 0.2 0.3 { 0.9 } 0.4",
        ] {
            let body = t4(&format!("{{ pop {program} }}"));
            assert!(parse(body, reading).is_err(), "{program}");
        }
    }
}

// ---------- ревью безопасности S1-15, находка 1: повторы подфункций ----------

/// Тип 3 с одним входом: `/Functions` — `refs`, отрезки j/k и `/Encode` [j/k, (j+1)/k]
/// (тождество на [0, 1]).
fn stitch(refs: &[String]) -> Vec<u8> {
    let k = refs.len();
    let bounds: Vec<String> = (1..k)
        .map(|j| format!("{:.4}", j as f64 / k as f64))
        .collect();
    let encode: Vec<String> = (0..k)
        .flat_map(|j| {
            [
                format!("{:.4}", j as f64 / k as f64),
                format!("{:.4}", (j + 1) as f64 / k as f64),
            ]
        })
        .collect();
    format!(
        "<</FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}]>>",
        refs.join(" "),
        bounds.join(" "),
        encode.join(" ")
    )
    .into_bytes()
}

const LEAF: &[u8] = b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>";

/// Дерево из `depth` уровней по `k` ссылок; `shared` — все ссылки уровня на один объект
/// (объект 10 — корень), иначе у каждого узла свой объект.
fn tree(k: usize, depth: usize, shared: bool) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = BTreeMap::new();
    if shared {
        for level in 0..depth {
            let child = 11 + level as u32;
            let refs = vec![format!("{child} 0 R"); k];
            objects.insert(10 + level as u32, stitch(&refs));
        }
        objects.insert(10 + depth as u32, LEAF.to_vec());
        return objects;
    }
    // Свои объекты: уровень за уровнем, номера подряд.
    let mut next = 11u32;
    let mut level = vec![10u32];
    for _ in 0..depth {
        let mut below = Vec::new();
        for &number in &level {
            let children: Vec<u32> = (0..k as u32).map(|j| next + j).collect();
            next += k as u32;
            let refs: Vec<String> = children.iter().map(|c| format!("{c} 0 R")).collect();
            objects.insert(number, stitch(&refs));
            below.extend(children);
        }
        level = below;
    }
    for number in level {
        objects.insert(number, LEAF.to_vec());
    }
    objects
}

fn parse_tree(
    objects: &BTreeMap<u32, Vec<u8>>,
    limits: &Limits,
) -> Result<Result<Function, Broken>, Error> {
    let doc = open(file(b"", "<<>>", objects));
    parse_in(&doc, limits, Reading::Gs)
}

/// Выходы C на сетке входов.
fn outputs(function: &Function) -> Vec<u32> {
    (0..=64)
        .map(|i| {
            let mut out = [0f32; 4];
            function
                .eval(&[i as f32 / 64.0], &mut out, Reading::Gs)
                .expect("вычисление");
            out[0].to_bits()
        })
        .collect()
}

/// Повтор ссылки на подфункцию берёт разобранный объект: дерево 10 ссылок × 8 уровней
/// (10⁸ листьев из десяти объектов) разбирается в пределе `cache` 1 МиБ, а то же дерево
/// из своих объектов на каждый узел (3 × 3) вычисляется так же, как общее. Без памяти
/// разобранного разбор 10⁸ узлов упирается в `cache` (откат валит тест).
#[test]
fn shared_subfunctions_parse_once() {
    let limits = Limits {
        cache: 1 << 20,
        ..Limits::default()
    };
    let big = parse_tree(&tree(10, 8, true), &limits)
        .expect("в пределах")
        .expect("функция");
    assert!(big.memory() < 1 << 16, "память разбора {}", big.memory());
    let mut out = [0f32; 4];
    big.eval(&[0.5], &mut out, Reading::Gs).expect("вычисление");
    assert_eq!(alternate_c(out[0]), 32767);
    let shared = parse_tree(&tree(3, 3, true), &limits)
        .expect("в пределах")
        .expect("функция");
    let own = parse_tree(&tree(3, 3, false), &limits)
        .expect("в пределах")
        .expect("функция");
    assert_eq!(outputs(&shared), outputs(&own));
    assert_eq!(shared.cost(), own.cost());
    assert!(shared.memory() < own.memory());
}

/// Повтор подфункции глубже первого раза — тот же предел глубины, что у нового разбора:
/// X высоты 2 сначала на глубине 1, затем на глубине 3 при `function_depth` 4.
#[test]
fn shared_subfunction_keeps_depth_limit() {
    let limits = Limits {
        function_depth: 4,
        ..Limits::default()
    };
    // 10 — корень [X, B]; B → C → X; X (20) → 21 → лист 22.
    let with_x = |x_number: u32| {
        let mut objects = BTreeMap::new();
        objects.insert(10, stitch(&["20 0 R".into(), "11 0 R".into()]));
        objects.insert(11, stitch(&["12 0 R".into()]));
        objects.insert(12, stitch(&[format!("{x_number} 0 R")]));
        objects.insert(20, stitch(&["21 0 R".into()]));
        objects.insert(21, stitch(&["22 0 R".into()]));
        objects.insert(22, LEAF.to_vec());
        objects
    };
    // Общий X и X своим объектом (30 → 31 → 32 — копия 20 → 21 → 22).
    let shared = with_x(20);
    let mut own = with_x(30);
    own.insert(30, stitch(&["31 0 R".into()]));
    own.insert(31, stitch(&["32 0 R".into()]));
    own.insert(32, LEAF.to_vec());
    for objects in [&shared, &own] {
        match parse_tree(objects, &limits) {
            Err(Error::Limit {
                what: "function_depth",
                need,
                limit: 4,
            }) => assert_eq!(need, 5),
            other => panic!("ожидался предел глубины, получено {other:?}"),
        }
    }
}

/// Оценка памяти разбора проверяется до каждого нового узла: тип 3 из 10 000 своих
/// (встроенных) подфункций при `cache` 64 КиБ — `Limit` `cache` при разборе (без
/// проверки разбор доходит до конца).
#[test]
fn parse_budget_counts_inline_nodes() {
    let limits = Limits {
        cache: 64 << 10,
        ..Limits::default()
    };
    let leaves = vec![String::from_utf8(LEAF.to_vec()).expect("текст"); 10_000];
    let mut objects = BTreeMap::new();
    objects.insert(10, stitch(&leaves));
    match parse_tree(&objects, &limits) {
        Err(Error::Limit { what: "cache", .. }) => {}
        other => panic!("ожидался предел cache, получено {other:?}"),
    }
}

// ---------- ревью безопасности S1-15, находка 2: работа типа 0 ----------

/// Работа типа 0 растёт с числом выходов и с ценой чтения отсчёта (побитовое чтение при
/// ширине не кратной байту — шаг на бит, иначе шаг на байт): у вычисления на каждый выход
/// свой обход узлов (откат «2^m без выходов и чтения» валит тест).
#[test]
fn sampled_cost_counts_outputs_and_reads() {
    let cost = |bits: u8, outputs: usize| {
        let samples = vec![0u32; 8 * outputs];
        parse(
            sampled(&[2, 2, 2], bits, &samples, outputs, ""),
            Reading::Gs,
        )
        .expect("функция")
        .cost()
    };
    let one = cost(8, 1);
    assert_eq!(cost(8, 4), 4 * one);
    assert_eq!(cost(8, 64), 64 * one);
    // Шагов чтения: 1, 2, 4, 12 бит — по биту; 8, 16, 24, 32 — по байту.
    for (bits, steps) in [(1, 1), (2, 2), (4, 4), (12, 12), (16, 2), (24, 3), (32, 4)] {
        assert_eq!(cost(bits, 1), steps * one, "{bits} бит");
    }
    // `/Order 3`: 4^m узлов на выход.
    let cubic = parse(
        sampled(&[3, 3, 3], 8, &vec![0; 27 * 4], 4, "/Order 3"),
        Reading::Gs,
    )
    .expect("функция")
    .cost();
    assert_eq!(cubic, 4 * 64);
}

/// Работа типа 0 в переводе цвета: запасное DeviceCMYK из функции на 4 выхода, 1 бит —
/// одно вычисление стоит 2 узла × 4 выхода; при `function_ops` на единицу меньше первое
/// же рисование — `Limit` до вычисления.
#[test]
fn sampled_outputs_reach_function_ops() {
    let mut objects = BTreeMap::new();
    objects.insert(10, sampled(&[2], 1, &[1, 0, 1, 0, 0, 1, 0, 1], 4, ""));
    let bytes = file(
        b"/X cs 0.5 scn 0 0 1 1 re f",
        "<</ColorSpace <</X [/Separation /Non /DeviceCMYK 10 0 R]>>>>",
        &objects,
    );
    let mut options = ifpdf_color::Options::default();
    let one = parse(sampled(&[2], 1, &[0; 8], 4, ""), Reading::Gs)
        .expect("функция")
        .cost();
    assert_eq!(one, 2 * 4);
    options.limits.function_ops = one;
    let cell = common::cells::cell_of(bytes.clone(), &options).expect("в пределе");
    assert_eq!(cell.painted, [ifpdf_color::Painted::Ink]);
    options.limits.function_ops = one - 1;
    match common::cells::cell_of(bytes, &options) {
        Err(Error::Limit {
            what: "function_ops",
            need,
            limit,
        }) => assert_eq!((need, limit), (one, one - 1)),
        other => panic!("ожидался предел function_ops, получено {other:?}"),
    }
}

/// Ревью безопасности шага 5: копия потока функции без цепочки фильтров (`/Filter` нет,
/// `null`, `[]`, `null` по ссылке — `ifpdf-cos` отдаёт данные как есть и не списывает)
/// идёт в счёт `decoded`. Тип 3 из двух подфункций по 100 байт данных (тип 0) и по
/// 60 байт программы (тип 4): при остатке, равном сумме, обе разбираются, при остатке на
/// байт меньше вторая — `Limit decoded`.
#[test]
fn raw_function_streams_are_charged() {
    let kinds = [
        (
            "тип 0",
            "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [100] /BitsPerSample 8",
            vec![7u8; 100],
        ),
        (
            "тип 4",
            "/FunctionType 4 /Domain [0 1] /Range [0 1]",
            format!("{{ {} }}", "dup pop ".repeat(7)).into_bytes(),
        ),
    ];
    for (kind, dict, data) in kinds {
        let total = 2 * data.len();
        for filter in ["", "/Filter null", "/Filter []", "/Filter 30 0 R"] {
            let mut objects = BTreeMap::new();
            objects.insert(
                10,
                b"<</FunctionType 3 /Domain [0 1] /Functions [11 0 R 12 0 R] /Bounds [0.5] \
                  /Encode [0 1 0 1]>>"
                    .to_vec(),
            );
            for id in [11, 12] {
                objects.insert(id, stream(&format!("{dict} {filter}"), &data));
            }
            objects.insert(30, b"null".to_vec());
            let doc = open(file(b"", "<<>>", &objects));
            let limits = |decoded| Limits {
                decoded,
                ..Limits::default()
            };
            assert!(
                matches!(parse_in(&doc, &limits(total), Reading::Gs), Ok(Ok(_))),
                "{kind}, «{filter}»: остаток {total}"
            );
            match parse_in(&doc, &limits(total - 1), Reading::Gs) {
                Err(Error::Limit { what, .. }) => {
                    assert_eq!(what, "decoded", "{kind}, «{filter}»")
                }
                other => panic!("{kind}, «{filter}»: остаток {} — {other:?}", total - 1),
            }
        }
    }
}

/// Ревью диффа шагов 5–6, п. 5: программа типа 4 читается с бюджетом
/// min(`function_bytes` + 1, остаток `decoded`) — короткая программа не упирается в
/// остаток меньше `function_bytes`, а программа длиннее остатка — `Limit decoded`, а не
/// обрезанный текст. Поток без фильтра и Flate.
#[test]
fn calculator_budget_is_left_decoded() {
    let program = format!("{{ {} }}", "dup pop ".repeat(7)).into_bytes();
    assert_eq!(program.len(), 60);
    for filter in ["", "/Filter /FlateDecode"] {
        let data = if filter.is_empty() {
            program.clone()
        } else {
            zlib_stored(&program)
        };
        let doc = with_object(stream(
            &format!("/FunctionType 4 /Domain [0 1] /Range [0 1] {filter}"),
            &data,
        ));
        let limits = |decoded| Limits {
            decoded,
            ..Limits::default()
        };
        assert!(
            matches!(parse_in(&doc, &limits(1000), Reading::Gs), Ok(Ok(_))),
            "«{filter}»: остаток 1000"
        );
        match parse_in(&doc, &limits(50), Reading::Gs) {
            Err(Error::Limit {
                what: "decoded", ..
            }) => {}
            other => panic!("«{filter}»: остаток 50 — {other:?}"),
        }
    }
}

/// Поток zlib из одного несжатого блока (RFC 1950, RFC 1951 §3.2.4).
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01, 0x01];
    let len = data.len() as u16;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(data);
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}
