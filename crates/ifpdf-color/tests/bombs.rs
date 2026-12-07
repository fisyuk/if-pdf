//! Бомбы пределов цвета (бриф A5, Р6, Р14): каждая — `Limit` до выделения или работы,
//! без переполнения стека и паники. `#[ignore]`, release, по одной:
//! `cargo test --release -p ifpdf-color --test bombs -- --ignored --test-threads 1`.

mod common;

use std::collections::BTreeMap;
use std::time::Instant;

use common::{file, open, parse_in, stream, with_object};
use ifpdf_color::{Converter, Error, Ink, Limits, Op, Options, Reading, intent_of, planes};
use ifpdf_content::{Flow, Interpreter, Paint, PaintKind, Sink};

fn limit_of(result: Result<impl std::fmt::Debug, Error>) -> &'static str {
    match result {
        Err(Error::Limit { what, .. }) => what,
        other => panic!("ожидался Limit, получено {other:?}"),
    }
}

/// Тип 4 с вложенностью `{` × 10⁵: предел глубины при разборе, без рекурсии.
#[test]
#[ignore]
fn calculator_nesting() {
    let start = Instant::now();
    let mut program = "{ ".repeat(100_000);
    program.push_str(&"} ".repeat(100_000));
    let doc = with_object(stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1]",
        program.as_bytes(),
    ));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_depth");
    eprintln!("calculator_nesting: {:?}", start.elapsed());
}

/// Тип 3 на 10⁴ уровней ссылками: предел глубины.
#[test]
#[ignore]
fn stitching_depth() {
    let start = Instant::now();
    let mut objects = BTreeMap::new();
    let levels = 10_000u32;
    for level in 0..levels {
        let number = 10 + level;
        let body = if level + 1 == levels {
            "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>".to_string()
        } else {
            format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{} 0 R] /Bounds [] /Encode [0 1]>>",
                number + 1
            )
        };
        objects.insert(number, body.into_bytes());
    }
    let doc = open(file(b"", "<<>>", &objects));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_depth");
    eprintln!("stitching_depth: {:?}", start.elapsed());
}

/// Цикл подфункций: ошибка создания, без переполнения стека.
#[test]
#[ignore]
fn stitching_cycle() {
    let mut objects = BTreeMap::new();
    objects.insert(
        10,
        b"<</FunctionType 3 /Domain [0 1] /Functions [11 0 R] /Bounds [] /Encode [0 1]>>".to_vec(),
    );
    objects.insert(
        11,
        b"<</FunctionType 3 /Domain [0 1] /Functions [10 0 R] /Bounds [] /Encode [0 1]>>".to_vec(),
    );
    let doc = open(file(b"", "<<>>", &objects));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs).expect("без предела");
    assert!(result.is_err(), "цикл — ошибка создания");
}

/// Тип 0 `/Size [4096 4096]`, 4 выхода, 16 бит (134 МБ) — `function_bytes` до
/// распаковки (данные — Flate-заглушка, она не распаковывается).
#[test]
#[ignore]
fn sampled_too_big() {
    let doc = with_object(stream(
        "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Size [4096 4096] \
         /BitsPerSample 16 /Filter /FlateDecode",
        b"x\x9c",
    ));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_bytes");
}

/// Тип 0 на 64 входа, `/Size` по 2²⁰: произведение переполняет u64 — `Limit`, без паники.
#[test]
#[ignore]
fn sampled_overflow() {
    let domain = vec!["0 1"; 64].join(" ");
    let size = vec!["1048576"; 64].join(" ");
    let doc = with_object(stream(
        &format!("/FunctionType 0 /Domain [{domain}] /Range [0 1] /Size [{size}] /BitsPerSample 8"),
        b"",
    ));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_bytes");
}

/// Ревью безопасности S1-15, находка 1: тип 3, у которого каждый уровень — 10 ссылок на
/// один объект следующего уровня. 8 уровней — 10⁸ листьев, 32 (предел глубины) — 10³²,
/// из 9 и 33 объектов. Разбор — по объекту: быстрый, с малой памятью, функция — тождество
/// (gs 10.08.0 рисует такое дерево, разбирая его целиком: 10 × 6 — 7,7 с и 4,3 ГБ, 10 × 8
/// не закончил за 120 с; `measurements.md`, раздел Б).
#[test]
#[ignore]
fn shared_subfunctions() {
    for depth in [8u32, 32] {
        let start = Instant::now();
        let mut objects = BTreeMap::new();
        let bounds: Vec<String> = (1..10)
            .map(|j| format!("{:.1}", f64::from(j) / 10.0))
            .collect();
        let encode: Vec<String> = (0..10)
            .flat_map(|j| {
                [
                    format!("{:.1}", f64::from(j) / 10.0),
                    format!("{:.1}", f64::from(j + 1) / 10.0),
                ]
            })
            .collect();
        for level in 0..depth {
            let refs = vec![format!("{} 0 R", 11 + level); 10];
            objects.insert(
                10 + level,
                format!(
                    "<</FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}]>>",
                    refs.join(" "),
                    bounds.join(" "),
                    encode.join(" ")
                )
                .into_bytes(),
            );
        }
        objects.insert(
            10 + depth,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>".to_vec(),
        );
        let doc = open(file(b"", "<<>>", &objects));
        let function = parse_in(&doc, &Limits::default(), Reading::Gs)
            .expect("в пределах")
            .expect("функция");
        let mut out = [0f32; 4];
        function
            .eval(&[0.5], &mut out, Reading::Gs)
            .expect("вычисление");
        assert_eq!(common::alternate_c(out[0]), 32767);
        assert!(function.memory() < 1 << 16, "память {}", function.memory());
        let elapsed = start.elapsed();
        assert!(elapsed.as_secs_f64() < 1.0, "{elapsed:?}");
        eprintln!(
            "shared_subfunctions 10 × {depth}: {elapsed:?}, память разбора {} байт",
            function.memory()
        );
    }
}

// ---------- рисования с функцией DeviceN через запасное ----------

/// Приёмник: регистрация на `cs`, рисование заливок; первая ошибка останавливает прогон.
struct Painter<'c, 'd> {
    converter: &'c mut Converter<'d>,
    ink: Ink,
    paints: usize,
    error: Option<Error>,
}

impl Sink for Painter<'_, '_> {
    fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> Flow {
        if op.name != b"cs" {
            return Flow::Continue;
        }
        match self
            .converter
            .register(&op.state.fill.space, intent_of(&op.state.intent))
        {
            Ok(()) => Flow::Continue,
            Err(error) => {
                self.error = Some(error);
                Flow::Stop
            }
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Path { fill: Some(_), .. } = paint.kind else {
            return Flow::Continue;
        };
        match self
            .converter
            .paint(&paint.state.fill, paint.state, Op::Fill, &mut self.ink)
        {
            Ok(_) => {
                self.paints += 1;
                Flow::Continue
            }
            Err(error) => {
                self.error = Some(error);
                Flow::Stop
            }
        }
    }
}

/// Рисования файла перевода цвета без плашек (только процессные плоскости): имена
/// DeviceN не на плоскостях — рисование через запасное и функцию. В рендере DeviceN
/// с такими именами всегда прямой (имена регистрирует перепись), поэтому бомба — на
/// уровне перевода цвета. Итог — число рисований до ошибки и ошибка.
fn paint_without_spots(bytes: Vec<u8>) -> (usize, Option<Error>) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    let options = Options::default();
    let planes = planes(&ifpdf_content::Inks::default(), &options.limits).expect("плоскости");
    assert_eq!(planes.count(), 4);
    let mut converter = Converter::new(&doc, &planes, &options).expect("перевод цвета");
    let mut painter = Painter {
        ink: Ink::new(&planes),
        converter: &mut converter,
        paints: 0,
        error: None,
    };
    interpreter.run(&page, &mut painter).expect("прогон");
    (painter.paints, painter.error)
}

/// DeviceN на `m` имён, запасное DeviceGray, функция `function` (объект 10); 300 заливок
/// разными тонами первой компоненты, прочие — 0,5 (вес у каждого узла не 0: обход всех
/// узлов, худший случай вычисления).
fn device_n_fills(m: usize, function: Vec<u8>) -> Vec<u8> {
    let names: Vec<String> = (0..m).map(|i| format!("/N{i}")).collect();
    let rest = " 0.5".repeat(m - 1);
    let content: String = (1..=300)
        .map(|k| format!("{:.6}{rest} scn 0 0 1 1 re f ", k as f64 / 301.0))
        .collect();
    let mut objects = BTreeMap::new();
    objects.insert(10, function);
    file(
        format!("/X cs {content}").as_bytes(),
        &format!(
            "<</ColorSpace <</X [/DeviceN [{}] /DeviceGray 10 0 R]>>>>",
            names.join(" ")
        ),
        &objects,
    )
}

/// Р6, Р14: оценка работы — 2^24 на рисование (узлы × выход × чтения отсчёта,
/// `function/sampled.rs`): 256 рисований в пределе 2^32, 257-е — `Limit function_ops`
/// до вычисления.
fn assert_257th_is_limit(name: &str, bytes: Vec<u8>) {
    let start = Instant::now();
    let (paints, error) = paint_without_spots(bytes);
    let elapsed = start.elapsed();
    let limit = Limits::default().function_ops;
    assert_eq!(limit, 1 << 32);
    assert_eq!(paints, 256, "{name}");
    match error {
        Some(Error::Limit {
            what,
            need,
            limit: l,
        }) => {
            assert_eq!(
                (what, need, l),
                ("function_ops", 257 << 24, limit),
                "{name}"
            );
        }
        other => panic!("{name}: ожидался Limit, получено {other:?}"),
    }
    eprintln!("{name}: {elapsed:?}, рисований до предела {paints}");
}

/// DeviceN на 24 имени, тип 0 `/Size [2 …]`, 1 бит, 1 выход: 2^24 узлов на рисование.
#[test]
#[ignore]
fn device_n_24_inputs() {
    let domain = ["0 1"; 24].join(" ");
    let size = ["2"; 24].join(" ");
    let function = stream(
        &format!("/FunctionType 0 /Domain [{domain}] /Range [0 1] /Size [{size}] /BitsPerSample 1"),
        &vec![0u8; 1 << 21],
    );
    assert_257th_is_limit("DeviceN, 24 входа", device_n_fills(24, function));
}

/// DeviceN на 12 имён, тип 0 `/Order 3`, `/Size [4 …]`, 8 бит, 1 выход: 4^12 = 2^24
/// узлов на рисование.
#[test]
#[ignore]
fn device_n_12_inputs_order_3() {
    let domain = ["0 1"; 12].join(" ");
    let size = ["4"; 12].join(" ");
    let function = stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [0 1] /Size [{size}] /BitsPerSample 8 \
             /Order 3"
        ),
        &vec![0u8; 1 << 24],
    );
    assert_257th_is_limit("DeviceN, 12 входов, Order 3", device_n_fills(12, function));
}

/// Ревью диффа шагов 5–6, п. 1: Indexed с базой DeviceN из 300 000 имён `/Cyan` —
/// таблица (hival + 1)·m = 256 · 300 000 = 76,8 МБ больше `function_bytes` (64 МиБ):
/// `Limit function_bytes` до разбора базы, чтения и выделения таблицы (раньше таблица
/// дополнялась нулями до 76,8 МБ). Поток таблицы — 1 КиБ: до него дело не доходит.
#[test]
#[ignore]
fn indexed_table_beyond_function_bytes() {
    let start = Instant::now();
    let m = 300_000;
    let names = "/Cyan ".repeat(m);
    let need = 256 * m;
    let mut objects = BTreeMap::new();
    objects.insert(10, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec());
    objects.insert(11, stream("", &[0u8; 1024]));
    let bytes = file(
        b"/X cs 0 sc 0 0 1 1 re f",
        &format!(
            "<</ColorSpace <</X [/Indexed [/DeviceN [{names}] /DeviceGray 10 0 R] 255 11 0 R]>>>>"
        ),
        &objects,
    );
    let (paints, error) = paint_without_spots(bytes);
    assert_eq!(paints, 0);
    match error {
        Some(Error::Limit {
            what,
            need: n,
            limit,
        }) => {
            assert_eq!((what, n), ("function_bytes", need as u64));
            assert_eq!(limit, Limits::default().function_bytes as u64);
        }
        other => panic!("ожидался Limit function_bytes, получено {other:?}"),
    }
    eprintln!("indexed_table_beyond_function_bytes: {:?}", start.elapsed());
}
