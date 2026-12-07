//! A6 (бриф S1-15): устойчивость перевода цвета — без паники и падения процесса, итог
//! `Ok` или `Err`; и рисование без выделений на вызов (Р2, Д13; промежуточное ревью
//! диффа шагов 0–3, п. 5).
//!
//! Распределитель этого бинарника считает выделения только в потоке, где включён
//! счёт (`COUNTING`), — прочие тесты бинарника ему не мешают.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell as Flag;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::cells::{self, options};
use common::open;
use ifpdf_color::{Converter, Ink, Op, Painted, Profiles, Reading, intent_of, planes_status};
use ifpdf_content::{Flow, Interpreter, Paint, PaintKind, Sink};

// ---------- счёт выделений ----------

struct Counting;

thread_local! {
    static COUNTING: Flag<bool> = const { Flag::new(false) };
}

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
/// Байты, выделенные и не освобождённые в потоке со счётом (сальдо).
static LIVE: AtomicI64 = AtomicI64::new(0);

fn counting() -> bool {
    COUNTING.try_with(Flag::get).unwrap_or(false)
}

fn count() {
    if counting() {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    }
}

fn live(delta: i64) {
    if counting() {
        LIVE.fetch_add(delta, Ordering::Relaxed);
    }
}

// SAFETY: каждый вызов передаётся системному распределителю как есть; счётчик — атомарный,
// флаг потока — `Cell<bool>` без деструктора (доступ не выделяет памяти).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        live(layout.size() as i64);
        // SAFETY: тот же `layout`, что у вызывающего.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        live(layout.size() as i64);
        // SAFETY: тот же `layout`, что у вызывающего.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        live(-(layout.size() as i64));
        // SAFETY: `ptr` выделен этим же распределителем с этим `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        live(new_size as i64 - layout.size() as i64);
        // SAFETY: `ptr` и `layout` — от этого распределителя; новый размер не 0.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Выделений в этом потоке за время `f`.
fn counted<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    COUNTING.with(|flag| flag.set(true));
    let value = f();
    COUNTING.with(|flag| flag.set(false));
    (value, ALLOCATIONS.load(Ordering::Relaxed) - before)
}

/// Приёмник: каждое рисование — `paint`, без флага оверпринта ещё и `convert`; выделения
/// считаются у рисований после первого.
struct Meter<'c, 'd> {
    converter: &'c mut Converter<'d>,
    ink: Ink,
    values: Vec<u16>,
    components: Vec<f32>,
    paints: usize,
    allocations: u64,
    painted: Vec<Painted>,
}

impl Sink for Meter<'_, '_> {
    fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> Flow {
        let space = match op.name {
            b"cs" => &op.state.fill.space,
            b"CS" => &op.state.stroke.space,
            _ => return Flow::Continue,
        };
        self.converter
            .register(space, intent_of(&op.state.intent))
            .expect("регистрация");
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Path { fill: Some(_), .. } = paint.kind else {
            return Flow::Continue;
        };
        let color = &paint.state.fill;
        self.components.clear();
        self.components
            .extend(color.components.iter().map(|&c| c as f32));
        let flag = paint.state.overprint.fill;
        let ((painted, _), n) = counted(|| {
            let painted = self
                .converter
                .paint(color, paint.state, Op::Fill, &mut self.ink)
                .expect("рисование");
            let converted = (!flag).then(|| {
                self.converter
                    .convert(
                        &color.space,
                        &self.components,
                        intent_of(&paint.state.intent),
                        &mut self.values,
                    )
                    .expect("перевод")
            });
            (painted, converted)
        });
        if self.paints > 0 {
            self.allocations += n;
        }
        self.paints += 1;
        self.painted.push(painted);
        Flow::Continue
    }
}

/// Выделений у рисований после первого и итоги рисований: файл §10 с `content`.
fn allocations(content: &str) -> (u64, Vec<Painted>) {
    let doc = open(cells::bytes(content));
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    let inks = interpreter.inks(&page).expect("краски");
    let options = options(Profiles::builtin(), false, Reading::Gs);
    // Имена (а) S1-50 Ц5а — средство пути запасного (`cells::MEANS`).
    let means: Vec<Vec<u8>> = cells::MEANS.iter().map(|name| name.to_vec()).collect();
    let planes = planes_status(&inks.inks, &options.limits, &means).expect("плоскости");
    let mut converter = Converter::new(&doc, &planes, &options).expect("перевод цвета");
    let mut meter = Meter {
        ink: Ink::new(&planes),
        values: vec![0; planes.count()],
        components: Vec::new(),
        converter: &mut converter,
        paints: 0,
        allocations: 0,
        painted: Vec::new(),
    };
    interpreter.run(&page, &mut meter).expect("прогон");
    (meter.allocations, meter.painted)
}

/// Р2, Д13: рисование и перевод цвета пишут в буфер вызывающего и не выделяют памяти на
/// вызов — после первого рисования пространства (подготовка, связь, запись кеша) каждое
/// следующее новым цветом идёт без выделений на всех видах пространств и функций.
#[test]
fn painting_allocates_nothing_after_first() {
    let tones: Vec<String> = (0..24)
        .map(|k| format!("{:.4}", 0.03 + 0.04 * k as f64))
        .collect();
    let fills = |set: &dyn Fn(&str) -> String| -> String {
        tones
            .iter()
            .map(|t| format!("{} 0 0 1 1 re f ", set(t)))
            .collect()
    };
    let cases: Vec<(&str, String)> = vec![
        ("g", fills(&|t| format!("{t} g"))),
        ("rg", fills(&|t| format!("{t} 0.5 0.2 rg"))),
        ("k", fills(&|t| format!("{t} 0.1 0.6 0.2 k"))),
        (
            "ICCBased sRGB",
            fills(&|t| format!("/ISR cs {t} 0.3 0.7 sc")),
        ),
        (
            "ICCBased PSO",
            fills(&|t| format!("/IPU cs {t} 0.3 0.7 0.1 sc")),
        ),
        ("Lab", fills(&|t| format!("/L cs 50 {t} -20 sc"))),
        ("CalRGB", fills(&|t| format!("/CR cs {t} 0.3 0.7 sc"))),
        ("CalGray", fills(&|t| format!("/CG cs {t} sc"))),
        ("Separation", fills(&|t| format!("/SA cs {t} scn"))),
        ("All", fills(&|t| format!("/SAll cs {t} scn"))),
        ("DeviceN", fills(&|t| format!("/NAB cs {t} 0.4 scn"))),
        (
            "DeviceN процессные",
            fills(&|t| format!("/BO cs {t} 0.2 0 0.1 0.6 scn")),
        ),
        ("тип 0", fills(&|t| format!("/FT0L cs {t} scn"))),
        ("тип 0 Order 3", fills(&|t| format!("/FT0C cs {t} scn"))),
        ("тип 2", fills(&|t| format!("/FT2 cs {t} scn"))),
        ("тип 3", fills(&|t| format!("/FT3 cs {t} scn"))),
        ("тип 4", fills(&|t| format!("/FT4F cs {t} scn"))),
        ("запасное Lab", fills(&|t| format!("/XL cs {t} scn"))),
        (
            "Indexed",
            (0..24)
                .map(|i| format!("/IC cs {} sc 0 0 1 1 re f ", i * 10))
                .collect(),
        ),
        (
            "Indexed при OPM 1",
            (0..24)
                .map(|i| format!("/OP1 gs /IO cs {} sc 0 0 1 1 re f ", i % 5))
                .collect(),
        ),
        ("оверпринт k", fills(&|t| format!("/OP1 gs {t} 0 0.3 0 k"))),
    ];
    for (name, content) in cases {
        let (n, painted) = allocations(&format!("q {content} Q"));
        assert_eq!(painted.len(), 24, "{name}");
        assert!(
            painted
                .iter()
                .all(|p| matches!(p, Painted::Ink | Painted::Nothing)),
            "{name}: {painted:?}"
        );
        assert_eq!(n, 0, "{name}: выделений на 23 рисования — {n}");
    }
}

// ---------- связи умолчания: время и память ----------

/// Время и удержанные байты `f` в этом потоке: сальдо выделений после возврата.
fn kept<T>(f: impl FnOnce() -> T) -> (T, Duration, i64) {
    let before = LIVE.load(Ordering::Relaxed);
    let start = Instant::now();
    let (value, _) = counted(f);
    (
        value,
        start.elapsed(),
        LIVE.load(Ordering::Relaxed) - before,
    )
}

/// Бриф S1-15, «Что записать»: время и память связей умолчания. Наборы `gsref.txt`
/// (cmyk = output — DeviceCMYK тождество, связи нет), `gsref-foreign.txt` (cmyk —
/// CGATS) и cmyk = PSO Uncoated (самый большой профиль CMYK синтетики A3). На каждый вид и
/// намерение: сборка в движке — клетка с одной заливкой на свежем
/// наборе профилей минус та же клетка ещё раз (связь уже в наборе); память — пул lcms той
/// же связи, собранной `ifpdf_icc` с параметрами связей умолчания (§4.1: намерение, BPC,
/// `HIGHRESPRECALC`); удержано в куче Rust после первой клетки — разобранный выходной
/// профиль набора. Запас `icc_memory` над наибольшим пулом одной связи — не меньше 16×
/// (ответ координатора в `review.md` S1-15). `#[ignore]`, release:
/// `cargo test --release -p ifpdf-color --test robust -- --ignored default_links --nocapture`.
#[test]
#[ignore]
fn default_links_time_and_memory() {
    use ifpdf_icc::{Limits, Model, Options as IccOptions, Precalc, Profile, Transform};
    let sets: [(&str, &[u8]); 3] = [
        ("gsref", cells::ISOCOATED),
        ("foreign", cells::CGATS),
        ("pso", cells::PSO),
    ];
    let mut largest = 0usize;
    let kinds = [
        ("DeviceGray", "0.5 g", cells::GREY, Model::Gray),
        ("DeviceRGB", "0.2 0.5 0.8 rg", cells::SRGB, Model::Rgb),
        (
            "DeviceCMYK",
            "0.1 0.2 0.3 0.4 k",
            cells::ISOCOATED,
            Model::Cmyk,
        ),
    ];
    let intents = [
        ("Perceptual", ifpdf_icc::Intent::Perceptual),
        (
            "RelativeColorimetric",
            ifpdf_icc::Intent::RelativeColorimetric,
        ),
        ("Saturation", ifpdf_icc::Intent::Saturation),
        (
            "AbsoluteColorimetric",
            ifpdf_icc::Intent::AbsoluteColorimetric,
        ),
    ];
    let limits = Limits::default();
    let output = Profile::from_bytes(cells::ISOCOATED, &limits).expect("выходной профиль");
    eprintln!("связи умолчания: набор\tвид\tнамерение\tсборка в движке, мс\tпул lcms, байт");
    for (set, cmyk) in sets {
        let (mut time, mut pool, mut heap) = (Duration::ZERO, 0usize, 0i64);
        for (kind, fill, source, model) in kinds {
            let source = if model == Model::Cmyk { cmyk } else { source };
            for (intent, icc_intent) in intents {
                // Свежий набор: связи умолчания живут в нём (`OnceLock`) и строятся первой
                // заливкой вида при намерении.
                let profiles = Arc::new(Profiles::new(
                    cells::GREY.into(),
                    cells::SRGB.into(),
                    cmyk.into(),
                    cells::ISOCOATED.into(),
                ));
                let content = format!("/{intent} ri {fill} 0 0 1 1 re f");
                let options = options(profiles.clone(), false, Reading::Gs);
                let (_, first, held) = kept(|| cells::cell(&content, &options).expect("клетка"));
                let (_, again, held_again) =
                    kept(|| cells::cell(&content, &options).expect("клетка"));
                let build = first.saturating_sub(again);
                heap = heap.max(held - held_again);
                let memory = if source == cells::ISOCOATED {
                    0
                } else {
                    let options = IccOptions {
                        intent: icc_intent,
                        black_point_compensation: true,
                        precalc: Precalc::High,
                    };
                    let source = Profile::from_bytes(source, &limits).expect("профиль");
                    Transform::new(&source, model, &output, Model::Cmyk, &options, &limits)
                        .expect("связь")
                        .memory()
                };
                time += build;
                pool += memory;
                largest = largest.max(memory);
                eprintln!(
                    "связи умолчания: {set}\t{kind}\t{intent}\t{:.2}\t{memory}",
                    build.as_secs_f64() * 1e3
                );
            }
        }
        eprintln!(
            "связи умолчания: {set} всего: сборка {:.2} мс, пул lcms {pool} байт, в куче Rust \
             после первой клетки — до {heap} байт",
            time.as_secs_f64() * 1e3
        );
    }
    let icc_memory = ifpdf_color::Limits::default().icc_memory;
    let margin = icc_memory / largest.max(1);
    eprintln!(
        "связи умолчания: icc_memory {icc_memory}, наибольший пул {largest}, запас {margin}×"
    );
    assert!(margin >= 16, "запас icc_memory {margin}× < 16×");
}

// ---------- A6: случайные функции ----------

/// Линейный конгруэнтный генератор (Knuth MMIX): зерно в тесте.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn unit(&mut self) -> f64 {
        self.next() as f64 / (1u64 << 31) as f64
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len() as u64) as usize]
    }
}

/// Число записью PDF: целые, дроби, большие и малые, отрицательные.
fn number(rng: &mut Lcg) -> String {
    match rng.below(8) {
        0 => format!("{}", rng.below(12) as i64 - 3),
        1 => format!("{:.3}", rng.unit() * 3.0 - 1.0),
        2 => format!("{:.1}", (rng.unit() - 0.5) * 1e30),
        3 => format!("{:.12}", rng.unit() * 1e-6),
        4 => format!("{}", rng.below(1 << 31) as i64 - (1 << 30)),
        5 => "0".to_string(),
        6 => "1".to_string(),
        _ => format!("{:.5}", rng.unit()),
    }
}

/// Массив из `n` чисел; иногда — не той длины или с нечислом.
fn numbers(rng: &mut Lcg, n: usize) -> String {
    let n = match rng.below(10) {
        0 => n + 1,
        1 => n.saturating_sub(1),
        _ => n,
    };
    let mut items: Vec<String> = (0..n).map(|_| number(rng)).collect();
    if rng.below(40) == 0 {
        items.push(rng.pick(&["/X", "true", "null", "(s)", "[1]"]).to_string());
    }
    format!("[{}]", items.join(" "))
}

/// Пары `/Domain` и `/Range`: обычно [0 1], иногда случайные (обратные, пустые).
fn pairs(rng: &mut Lcg, n: usize) -> String {
    if rng.below(4) == 0 {
        return numbers(rng, 2 * n);
    }
    format!("[{}]", vec!["0 1"; n].join(" "))
}

const CALC: [&str; 42] = [
    "abs", "add", "atan", "ceiling", "cos", "cvi", "cvr", "div", "exp", "floor", "idiv", "ln",
    "log", "mod", "mul", "neg", "round", "sin", "sqrt", "sub", "truncate", "and", "bitshift", "eq",
    "false", "ge", "gt", "le", "lt", "ne", "not", "or", "true", "xor", "if", "ifelse", "copy",
    "dup", "exch", "index", "pop", "roll",
];

/// Программа типа 4: операторы, числа, процедуры (иногда несбалансированные), мусор.
fn program(rng: &mut Lcg) -> String {
    let mut s = String::from("{ ");
    let mut open = 0usize;
    for _ in 0..rng.below(40) {
        match rng.below(12) {
            0..=4 => s.push_str(rng.pick(&CALC)),
            5..=7 => s.push_str(&number(rng)),
            8 if open < 6 => {
                s.push('{');
                open += 1;
            }
            9 if open > 0 => {
                s.push('}');
                open -= 1;
            }
            10 if rng.below(10) == 0 => {
                s.push_str(rng.pick(&["foo", "/x", "(", "[", "]", "}", "{", "1e5", "--1", ".5."]))
            }
            _ => s.push_str(rng.pick(&["dup", "1", "0.5", "exch", "pop"])),
        }
        s.push(' ');
    }
    for _ in 0..open {
        if rng.below(20) != 0 {
            s.push_str("} ");
        }
    }
    if rng.below(20) != 0 {
        s.push('}');
    }
    s
}

/// Случайная функция — объект `id` (подфункции типа 3 — номера 4·id + 1…).
fn random_function(rng: &mut Lcg, objects: &mut BTreeMap<u32, Vec<u8>>, id: u32, depth: u32) {
    let m = 1 + rng.below(3) as usize;
    let n = 1 + rng.below(4) as usize;
    let kind = rng.below(10);
    let domain = pairs(rng, m);
    let range = pairs(rng, n);
    let body = match kind {
        // Тип 0.
        0..=2 => {
            let size: Vec<String> = (0..m)
                .map(|_| match rng.below(12) {
                    0 => "0".to_string(),
                    1 => "1".to_string(),
                    2 => "100000".to_string(),
                    _ => format!("{}", 2 + rng.below(4)),
                })
                .collect();
            let bits = rng.pick(&[
                "1", "2", "4", "8", "12", "16", "24", "32", "8", "8", "3", "0",
            ]);
            let mut dict = format!(
                "/FunctionType 0 /Domain {domain} /Range {range} /Size [{}] /BitsPerSample {bits}",
                size.join(" ")
            );
            if rng.below(3) == 0 {
                dict.push_str(&format!(" /Order {}", rng.pick(&["1", "3", "2", "3.0"])));
            }
            if rng.below(4) == 0 {
                dict.push_str(&format!(" /Encode {}", numbers(rng, 2 * m)));
            }
            if rng.below(4) == 0 {
                dict.push_str(&format!(" /Decode {}", numbers(rng, 2 * n)));
            }
            let len = rng.below(300) as usize;
            let data: Vec<u8> = (0..len).map(|_| rng.below(256) as u8).collect();
            common::stream(&dict, &data)
        }
        // Тип 2.
        3 | 4 => {
            let mut dict = format!("<</FunctionType 2 /Domain {domain} /N {}", number(rng));
            if rng.below(5) != 0 {
                dict.push_str(&format!(" /C0 {}", numbers(rng, n)));
            }
            if rng.below(5) != 0 {
                dict.push_str(&format!(" /C1 {}", numbers(rng, n)));
            }
            if rng.below(3) == 0 {
                dict.push_str(&format!(" /Range {range}"));
            }
            dict.push_str(">>");
            dict.into_bytes()
        }
        // Тип 3.
        5 | 6 if depth < 3 => {
            let k = 1 + rng.below(3) as u32;
            let mut refs = Vec::new();
            for j in 0..k {
                let child = id * 4 + 1 + j;
                if rng.below(15) == 0 {
                    refs.push(format!("{id} 0 R"));
                } else {
                    random_function(rng, objects, child, depth + 1);
                    refs.push(format!("{child} 0 R"));
                }
            }
            let mut bounds: Vec<f64> = (1..k).map(|_| rng.unit()).collect();
            if rng.below(5) != 0 {
                bounds.sort_by(f64::total_cmp);
            }
            let bounds: Vec<String> = bounds.iter().map(|b| format!("{b:.3}")).collect();
            format!(
                "<</FunctionType 3 /Domain {} /Functions [{}] /Bounds [{}] /Encode {}>>",
                pairs(rng, 1),
                refs.join(" "),
                bounds.join(" "),
                numbers(rng, 2 * k as usize)
            )
            .into_bytes()
        }
        // Тип 4.
        7 | 8 => common::stream(
            &format!("/FunctionType 4 /Domain {domain} /Range {range}"),
            program(rng).as_bytes(),
        ),
        // Неверный тип или не словарь.
        _ => rng
            .pick(&[
                "<</FunctionType 1 /Domain [0 1]>>",
                "<</Domain [0 1]>>",
                "[0 1]",
                "/Identity",
                "<</FunctionType 4.0 /Domain [0 1] /Range [0 1]>>",
            ])
            .as_bytes()
            .to_vec(),
    };
    objects.insert(id, body);
}

/// 100 000 случайных функций (зерно в тесте): разбор при обоих чтениях и вычисление на
/// четырёх случайных входах — без паники, итог `Ok` или `Err`.
#[test]
fn random_functions() {
    let mut rng = Lcg(0x5115_a6f0);
    let (mut parsed, mut evaluated, mut faults, mut unreadable) = (0u32, 0u32, 0u32, 0u32);
    for k in 0..100_000u32 {
        let mut objects = BTreeMap::new();
        random_function(&mut rng, &mut objects, 10, 0);
        // Файл или объект 10, которые `ifpdf-cos` не читает (целое за пределом и т. п.), —
        // ошибка чтения, а не функции: пропускаются.
        let Ok(doc) = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(common::file(b"", "<<>>", &objects)),
            &ifpdf_model::Limits::default(),
        ) else {
            unreadable += 1;
            continue;
        };
        if !matches!(doc.value(ifpdf_model::ObjId::new(10, 0)), Ok(Some(_))) {
            unreadable += 1;
            continue;
        }
        let reading = if k % 2 == 0 {
            Reading::Gs
        } else {
            Reading::Standard
        };
        let Ok(Ok(function)) = common::parse_in(&doc, &ifpdf_color::Limits::default(), reading)
        else {
            continue;
        };
        parsed += 1;
        for _ in 0..4 {
            let input: Vec<f32> = (0..function.inputs())
                .map(|_| match rng.below(6) {
                    0 => -0.5,
                    1 => 1.5,
                    2 => 0.0,
                    3 => 1.0,
                    _ => rng.unit() as f32,
                })
                .collect();
            let mut output = vec![0f32; function.outputs()];
            match function.eval(&input, &mut output, reading) {
                Ok(_) => evaluated += 1,
                Err(_) => faults += 1,
            }
        }
    }
    eprintln!(
        "случайные функции: не читается {unreadable}, разобрано {parsed}, вычислено \
         {evaluated}, ошибок вычисления {faults}"
    );
    assert!(parsed > 10_000 && evaluated > 20_000 && faults > 1_000);
}

// ---------- A6: профили ICCBased с изъянами ----------

/// Страница с ICCBased `/N n` на байтах `profile`: заливка серединой каждой компоненты.
fn icc_file(profile: &[u8], n: usize) -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(10, common::stream(&format!("/N {n}"), profile));
    let tones = vec!["0.5"; n].join(" ");
    common::file(
        format!("/I cs {tones} sc 0 0 1 1 re f /Perceptual ri {tones} sc 0 0 1 1 re f").as_bytes(),
        "<</ColorSpace <</I [/ICCBased 10 0 R]>>>>",
        &objects,
    )
}

/// Итог перевода цвета страницы — без паники.
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    /// Обе заливки нарисованы.
    drawn: usize,
    /// Отказ рисования (жалоба gs или неготовый вид) без ошибки.
    refused: usize,
    /// Ошибка перевода цвета (`Err`).
    failed: usize,
}

impl Tally {
    fn add(&mut self, profile: &[u8], n: usize) {
        let options = options(Profiles::builtin(), false, Reading::Gs);
        match cells::cell_of(icc_file(profile, n), &options) {
            Ok(cell) if cell.painted.iter().all(|p| matches!(p, Painted::Ink)) => self.drawn += 1,
            Ok(_) => self.refused += 1,
            Err(_) => self.failed += 1,
        }
    }
}

const PROFILES: [(&str, &[u8], usize); 3] = [
    ("sGrey-v4", cells::GREY, 1),
    ("sRGB", cells::SRGB, 3),
    ("CGATS001Compat-v2-micro", cells::CGATS, 4),
];

/// Замена байта профиля: позиция и байт (особые — 0, 0xFF, 0x80, 0x7F — и случайные).
fn replaced(rng: &mut Lcg, profile: &[u8]) -> Vec<u8> {
    let mut bytes = profile.to_vec();
    let at = rng.below(bytes.len() as u64) as usize;
    bytes[at] = match rng.below(6) {
        0 => 0x00,
        1 => 0xFF,
        2 => 0x80,
        3 => 0x7F,
        _ => rng.below(256) as u8,
    };
    bytes
}

/// Все префиксы трёх профилей и по 70 замен байта на профиль внутри ICCBased — без
/// паники, итог `Ok` или `Err`; целый профиль — `Ok`. A profile the engine does not process
/// gives way to Device by `/N` (S1-50 C7; ISO 32000-2 Table 65): no prefix or replacement is
/// refused.
#[test]
fn icc_prefixes_and_replacements() {
    let mut rng = Lcg(0x5115_1cc0);
    for (name, profile, n) in PROFILES {
        let mut whole = Tally::default();
        whole.add(profile, n);
        assert_eq!(whole.drawn, 1, "{name}: целый профиль");
        let mut prefixes = Tally::default();
        for len in 0..profile.len() {
            prefixes.add(&profile[..len], n);
        }
        let mut replacements = Tally::default();
        for _ in 0..70 {
            replacements.add(&replaced(&mut rng, profile), n);
        }
        eprintln!(
            "{name}: префиксов {} — {prefixes:?}; замен 70 — {replacements:?}",
            profile.len()
        );
        assert_eq!(
            prefixes.refused + replacements.refused,
            0,
            "{name}: refused"
        );
    }
}

/// 10 000 замен байта на профиль (release): `cargo test --release -p ifpdf-color --test
/// robust -- --ignored icc_replacements_many`.
#[test]
#[ignore]
fn icc_replacements_many() {
    let mut rng = Lcg(0x5115_1cc1);
    for (name, profile, n) in PROFILES {
        let start = std::time::Instant::now();
        let mut tally = Tally::default();
        for _ in 0..10_000 {
            tally.add(&replaced(&mut rng, profile), n);
        }
        eprintln!("{name}: замен 10 000 — {tally:?}, {:?}", start.elapsed());
    }
}
