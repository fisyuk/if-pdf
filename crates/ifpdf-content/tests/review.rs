//! Ревью диффа S1-12, находки 1–11, и его перепроверка, Н1–Н8: память по объекту
//! (общий объект — один `Arc` разобранного), вес стека операндов, повтор `W`, сегменты
//! на прогон, промахи имён, поиск у вызывающих, предел удержанного, общие фильтры,
//! пространства встроенных изображений, отложенные показы Type 3, пунктиры в стеках
//! `q`. Каждый тест проверяет отношение (два пути к одному объекту — один `Arc`;
//! граница предела — `Ok`, на единицу больше — `Limit`) и падает при откате своей
//! правки (откаты — в `result.md`).
mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{Flow, Interpreter, Limits, Options, Outcome, Paint, PaintKind, Scope, Sink};
use ifpdf_model::{Error, ErrorKind};

/// Адреса разделяемых частей состояния на каждом рисовании и группы форм на входе.
#[derive(Default)]
struct Addresses {
    blend: Vec<usize>,
    dash: Vec<usize>,
    space: Vec<usize>,
    components: Vec<usize>,
    font: Vec<usize>,
    group: Vec<usize>,
    filters: Vec<usize>,
}

fn address<T: ?Sized>(arc: &Arc<T>) -> usize {
    Arc::as_ptr(arc).cast::<u8>() as usize
}

impl Sink for Addresses {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        self.blend.push(address(&state.blend));
        self.dash.push(address(&state.line.dash));
        self.space.push(address(&state.fill.space));
        self.components.push(address(&state.fill.components));
        if let Some(font) = &state.text.font {
            self.font.push(address(font));
        }
        if let PaintKind::Image(image) = &paint.kind {
            self.filters.push(address(&image.filters));
        }
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Form {
            group: Some(group), ..
        } = scope
            && let Some(space) = &group.space
        {
            self.group.push(address(space));
        }
        Flow::Continue
    }
}

fn options(limits: Limits) -> Options {
    Options {
        limits,
        ..Options::default()
    }
}

/// Прогон первой страницы с приёмником адресов.
fn addresses_with(bytes: &[u8], options: Options) -> (Result<Outcome, Error>, Addresses) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, options)
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut sink = Addresses::default();
    let outcome = interpreter.run(&page, &mut sink);
    (outcome, sink)
}

fn addresses(bytes: &[u8]) -> (Outcome, Addresses) {
    let (outcome, sink) = addresses_with(bytes, Options::default());
    (outcome.expect("прогон без отказа"), sink)
}

fn run_limits(bytes: &[u8], limits: Limits) -> Result<Outcome, Error> {
    addresses_with(bytes, options(limits)).0
}

fn all_equal(list: &[usize], expected: usize) {
    assert_eq!(list.len(), expected, "{list:?}");
    assert!(list.windows(2).all(|pair| pair[0] == pair[1]), "{list:?}");
}

fn limit(result: &Result<Outcome, Error>, text: &str) {
    match result {
        Err(error) => {
            assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
            assert!(error.message.contains(text), "{error:?}");
        }
        Ok(outcome) => panic!("ожидался Limit «{text}», итог Ok: {:?}", outcome.spent),
    }
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

const SEP: &[u8] = b"[/Separation /SpotA /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]";

/// П. 1: `/BM` одного ExtGState — один `Arc` после `gs`, `q`, повторного `gs` и `Do`.
#[test]
fn blend_is_one_arc_across_saves_gs_and_forms() {
    let page = Page::new(
        b"/G gs 0 0 1 1 re f q /G gs 0 0 1 1 re f Q /F Do",
        b"<</ExtGState <</G 20 0 R>> /XObject <</F 30 0 R>>>>",
    )
    .obj(20, b"<</BM [/Multiply /Normal]>>")
    .obj(30, &form(b"0 0 1 1 re f", Some(b"<<>>"), b""));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.blend, 3);
}

/// П. 2: косвенный шрифт под двумя именами ресурса — один разобранный шрифт.
#[test]
fn font_under_two_names_is_one_arc() {
    let page = Page::new(
        b"BT /F0 10 Tf (a) Tj /F1 10 Tf (b) Tj ET",
        b"<</Font <</F0 20 0 R /F1 20 0 R>>>>",
    )
    .obj(20, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.font, 2);
}

/// П. 3: общий ExtGState в своих `/Resources` двух форм — один разбор (один `Arc`
/// пунктира).
#[test]
fn shared_extgstate_is_parsed_once_across_contexts() {
    let body = b"/G gs 0 0 1 1 re S";
    let page = Page::new(b"/A Do /B Do", b"<</XObject <</A 30 0 R /B 31 0 R>>>>")
        .obj(20, b"<</D [[3 1] 0]>>")
        .obj(30, &form(body, Some(b"<</ExtGState <</G 20 0 R>>>>"), b""))
        .obj(31, &form(body, Some(b"<</ExtGState <</G 20 0 R>>>>"), b""));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.dash, 2);
}

/// П. 3: пространство по ссылке под двумя именами — один разбор; прямая запись общего
/// словаря `/Resources` двух форм — тоже один (контекст — на словарь, а не на форму).
#[test]
fn shared_space_is_parsed_once() {
    let page = Page::new(
        b"/A cs 1 scn 0 0 1 1 re f /B cs 1 scn 0 0 1 1 re f",
        b"<</ColorSpace <</A 20 0 R /B 20 0 R>>>>",
    )
    .obj(20, SEP);
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.space, 2);

    let resources = cat(&[b"<</ColorSpace <</S ", SEP, b">>>>"]);
    let body = b"/S cs 1 scn 0 0 1 1 re f";
    let page = Page::new(b"/A Do /B Do", b"<</XObject <</A 30 0 R /B 31 0 R>>>>")
        .obj(21, &resources)
        .obj(30, &form(body, None, b" /Resources 21 0 R"))
        .obj(31, &form(body, None, b" /Resources 21 0 R"));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.space, 2);
}

/// П. 3: группа формы с прямым `/CS` разбирается один раз на форму, а не на `Do`.
#[test]
fn form_group_is_parsed_once() {
    let group = cat(&[b" /Group <</S /Transparency /CS ", SEP, b">>"]);
    let page = Page::new(b"/F Do /F Do", b"<</XObject <</F 30 0 R>>>>")
        .obj(30, &form(b"0 0 1 1 re f", Some(b"<<>>"), &group));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.group, 2);
}

/// П. 4: начальный цвет DeviceN — один `Arc` на пространство, а не копия на `cs`.
#[test]
fn device_n_initial_color_is_shared() {
    let devn = b"[/DeviceN [/X /Y /Z] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>]";
    let page = Page::new(
        b"/N cs 0 0 1 1 re f /N cs 0 0 1 1 re f",
        b"<</ColorSpace <</N 20 0 R>>>>",
    )
    .obj(20, devn);
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.components, 2);
}

/// П. 4: плашки DeviceN считаются при разборе — ключи `/Colorants`, затем имена
/// массива, без повторов; повтор имени — класс 2, как прежде.
#[test]
fn device_n_spots_keep_order_and_dedupe() {
    let devn = b"[/DeviceN [/X /Cyan /Y /X] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>> <</Colorants <</Y 21 0 R>>>>]";
    let page = Page::new(b"/N cs", b"<</ColorSpace <</N 20 0 R>>>>")
        .obj(20, devn)
        .obj(21, &sep("Y", "0 0 1 0"));
    let (outcome, _) = addresses(&page.bytes());
    assert_eq!(spots(&outcome), ["Y", "X"]);
    assert!(has(&outcome, "pdf.content", "repeated colourant name"));
}

/// Страница: `count` массивов по `numbers` чисел, `scalars` чисел, затем `tail`.
fn stack(count: usize, numbers: usize, scalars: usize, tail: &[u8]) -> Vec<u8> {
    let array = format!("[{}] ", "0 ".repeat(numbers));
    let content = cat(&[
        array.repeat(count).as_bytes(),
        "0 ".repeat(scalars).as_bytes(),
        tail,
    ]);
    Page::new(&content, b"<<>>").bytes()
}

/// П. 5: вес стека операндов — в пределах `operands.value_items` и 128 (перепроверка,
/// Н8): сверх — старшие отбрасываются (класс 2); ровно предел — без отбрасывания.
#[test]
fn operand_stack_weight_is_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // Массив из 99 чисел весит 100 (больше одного операнда не бывает): два массива и
    // 28 чисел — ровно предел 100 + 128.
    let fits = run_limits(&stack(2, 99, 28, b"n"), limits).expect("в пределе");
    assert!(
        !has(&fits, "pdf.content", "elements together"),
        "{:?}",
        fits.warnings
    );
    let over = run_limits(&stack(2, 99, 29, b"n"), limits).expect("сверх веса — класс 2");
    assert!(
        has(&over, "pdf.content", "elements together"),
        "{:?}",
        over.warnings
    );
}

/// Н8: операнд после самого большого допустимого массива не сбрасывает его: `d` с
/// массивом в `value_items` элементов исполняется.
#[test]
fn largest_operand_survives_the_next_one() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    let content = format!("[{}] 0 d 0 0 m 1 1 l S", "1 ".repeat(99));
    let page = Page::new(content.as_bytes(), b"<<>>").bytes();
    let outcome = run_limits(&page, limits).expect("Ok");
    assert!(outcome.repairs.is_empty(), "{:?}", outcome.repairs);
    assert!(
        !has(&outcome, "pdf.content", "elements together"),
        "{:?}",
        outcome.warnings
    );
}

/// П. 6: повтор `W` в одном пути — сегмент: предел сегментов держит и их.
#[test]
fn repeated_w_counts_as_segments() {
    let limits = Limits {
        segments: 10,
        ..Limits::default()
    };
    let page = |count: usize| Page::new(format!("{}n", "W ".repeat(count)).as_bytes(), b"<<>>");
    // Первый `W` — не повтор: 11 `W` — 10 сегментов.
    run_limits(&page(11).bytes(), limits).expect("10 повторов — в пределе");
    limit(&run_limits(&page(12).bytes(), limits), "segment limit");
}

/// Страница с открытым путём из `outer` сегментов и мягкой маской, чья группа строит
/// путь из `inner` сегментов (у группы ещё обтравка по BBox — один сегмент).
fn nested_paths(outer: usize, inner: usize) -> Vec<u8> {
    let path = |count: usize| format!("0 0 m {}", "h ".repeat(count - 1));
    let content = format!("{}/G gs n", path(outer));
    let mask = format!("{}n", path(inner));
    Page::new(content.as_bytes(), b"<</ExtGState <</G 20 0 R>>>>")
        .obj(20, b"<</SMask <</S /Luminosity /G 30 0 R>>>>")
        .obj(
            30,
            &form(
                mask.as_bytes(),
                Some(b"<<>>"),
                b" /Group <</S /Transparency>>",
            ),
        )
        .bytes()
}

/// П. 8: сегменты открытых путей всех областей — в одном пределе на прогон.
#[test]
fn segments_are_counted_per_run() {
    let limits = Limits {
        segments: 20,
        ..Limits::default()
    };
    // 10 сегментов страницы, 9 пути группы и 1 BBox группы — ровно предел.
    let fits = run_limits(&nested_paths(10, 9), limits).expect("20 — в пределе");
    assert_eq!(fits.spent.segments, 20);
    limit(&run_limits(&nested_paths(10, 10), limits), "segment limit");
}

/// Страница: `count` разных отсутствующих имён `cs`.
fn missing(count: usize) -> Vec<u8> {
    let content: String = (0..count).map(|index| format!("/N{index} cs ")).collect();
    Page::new(content.as_bytes(), b"<</ColorSpace <</A /DeviceGray>>>>").bytes()
}

/// П. 7: промах имени не запоминается: удержанное не растёт с числом разных
/// отсутствующих имён.
#[test]
fn missing_names_are_not_remembered() {
    let (few, _) = addresses(&missing(10));
    let (many, _) = addresses(&missing(1000));
    assert_eq!(few.spent.held, many.spent.held);
}

/// Цепочка из `length` форм без `/Resources` (все берут ресурсы страницы); последняя
/// просит `names` отсутствующих имён.
fn callers(length: usize, names: usize) -> Vec<u8> {
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(b"/F0 Do", b"");
    for index in 0..length {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = if index + 1 < length {
            format!("/F{} Do", index + 1)
        } else {
            (0..names).map(|name| format!("/M{name} cs ")).collect()
        };
        page = page.obj(100 + index as u32, &form(body.as_bytes(), None, b""));
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    page.bytes()
}

/// П. 11: поиск имени у вызывающих потоков считает каждый пройденный кадр, даже когда
/// их контексты совпадают.
#[test]
fn every_caller_frame_counts_as_operator() {
    let (length, names) = (50, 10);
    let (outcome, _) = addresses(&callers(length, names));
    // Операторы потоков: `Do` страницы и форм, `cs` последней формы.
    let own = (length + names) as u64;
    // Ниже верхнего кадра — `length` кадров (страница и формы, кроме последней).
    let walked = (length * names) as u64;
    assert_eq!(outcome.spent.operators, own + walked, "{:?}", outcome.spent);
}

/// Общее правило: удержанное прогоном — в пределе `held`, включительно.
#[test]
fn held_limit_is_inclusive() {
    let page = Page::new(
        b"/A cs /B cs /G gs BT /F 1 Tf ET",
        b"<</ColorSpace <</A 20 0 R /B 21 0 R>> /ExtGState <</G <</LW 2>>>> /Font <</F 22 0 R>>>>",
    )
    .obj(20, SEP)
    .obj(21, &sep("SpotB", "1 0 0 0"))
    .obj(22, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
    let bytes = page.bytes();
    let (outcome, _) = addresses(&bytes);
    let held = outcome.spent.held;
    assert!(held > 0);
    let exact = Limits {
        held,
        ..Limits::default()
    };
    run_limits(&bytes, exact).expect("ровно предел — Ok");
    let below = Limits {
        held: held - 1,
        ..Limits::default()
    };
    limit(&run_limits(&bytes, below), "retained-memory limit");
}

/// Общее правило: ключи пропуска повтора `inks` — в счёте удержанного (их столько,
/// сколько разных входов в области).
#[test]
fn inks_scope_keys_are_held() {
    let page = Page::new(
        b"/F Do 0 0 0 1 k /F Do 1 g /F Do",
        b"<</XObject <</F 30 0 R>>>>",
    )
    .obj(30, &form(b"0 0 1 1 re f", Some(b"<<>>"), b""));
    let bytes = page.bytes();
    let (run, _) = addresses(&bytes);
    let inks = inks(&bytes).expect("inks — Ok");
    assert!(
        inks.spent.held > run.spent.held,
        "{:?} {:?}",
        inks.spent,
        run.spent
    );
}

/// Н1: общий объект `/Filter` двух изображений — один список фильтров на прогон.
#[test]
fn shared_filter_list_is_one_arc() {
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter 9 0 R",
        b"00>",
    );
    let page = Page::new(b"/A Do /B Do", b"<</XObject <</A 30 0 R /B 31 0 R>>>>")
        .obj(9, b"[/AHx]")
        .obj(30, &image)
        .obj(31, &image);
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.filters, 2);
}

/// Страница: `count` встроенных изображений DeviceN из 9 разных имён (больше порога
/// памяти регистрации), пространство — в словаре `BI`. Те же имена объявлены в
/// `/ColorSpace` страницы: ёмкость страницы вмещает все плашки.
fn inline_device_n(count: usize) -> Vec<u8> {
    let names: String = (0..9).map(|index| format!("/A{index} ")).collect();
    let space = format!(
        "[/DeviceN [{names}] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>]"
    );
    let image = format!("BI /W 1 /H 1 /BPC 8 /CS {space} ID {} EI\n", "0".repeat(9));
    Page::new(
        image.repeat(count).as_bytes(),
        format!("<</ColorSpace <</CS0 {space}>>>>").as_bytes(),
    )
    .bytes()
}

/// Н2: пространство из словаря встроенного изображения — новое на каждый `BI`, память
/// регистрации его не держит: удержанное не растёт с числом изображений.
#[test]
fn inline_image_spaces_are_not_remembered() {
    let (few, _) = addresses(&inline_device_n(10));
    let (many, _) = addresses(&inline_device_n(100));
    assert_eq!(spots(&few).len(), 9, "{:?} {:?}", few.warnings, few.repairs);
    assert_eq!(few.spent.held, many.spent.held);
}

/// Цепочка из `count` шрифтов Type 3: глиф шрифта `i` показывает глиф шрифта `i + 1`
/// через `TJ` с массивом из 100 элементов (строка и 99 чисел).
fn type3_chain(count: usize) -> Vec<u8> {
    let mut fonts = String::from("<</Font <<");
    let mut page = Page::new(b"BT /T0 10 Tf (a) Tj ET", b"");
    for index in 0..count {
        let font = 200 + index as u32;
        let glyph = 300 + index as u32;
        fonts.push_str(&format!("/T{index} {font} 0 R "));
        page = page.obj(
            font,
            format!(
                "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a {glyph} 0 R>> /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [1000]>>"
            )
            .as_bytes(),
        );
        let body = if index + 1 < count {
            format!(
                "1000 0 d0 BT /T{} 1 Tf [(a) {}] TJ ET",
                index + 1,
                "0 ".repeat(99)
            )
        } else {
            "1000 0 d0".to_string()
        };
        page = page.obj(glyph, &stream(b"", body.as_bytes()));
    }
    fonts.push_str(">>>>");
    page.resources = fonts.into_bytes();
    page.bytes()
}

/// Н3: операнды отложенных показов вложенных глифов Type 3 — в пределе
/// `operands.value_items` и 128 на прогон.
#[test]
fn deferred_type3_shows_are_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // Отложены `(a)` страницы (1) и `TJ` двух глифов (по 100): 201 — в пределе 228.
    run_limits(&type3_chain(3), limits).expect("три шрифта — в пределе");
    // Третий глиф откладывает ещё 100: 301 — сверх.
    limit(
        &run_limits(&type3_chain(4), limits),
        "nested Type 3 glyph showing",
    );
}

/// Страница: `count` раз пунктир из `numbers` единиц и `q`, затем `tail`.
fn dash_saves(count: usize, numbers: usize, tail: &str) -> Vec<u8> {
    let save = format!("[{}] 0 d q ", "1 ".repeat(numbers));
    let content = format!("{}{tail}", save.repeat(count));
    Page::new(content.as_bytes(), b"<<>>").bytes()
}

/// Н7: пунктиры в стеках `q` — в пределе `operands.value_items` и 128 чисел на прогон;
/// общий с прошлым сохранением пунктир не считается заново.
#[test]
fn dashes_in_save_stacks_are_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // 4 × 50 = 200 — в пределе 228; 5 × 50 = 250 — сверх.
    run_limits(&dash_saves(4, 50, ""), limits).expect("200 чисел — в пределе");
    limit(
        &run_limits(&dash_saves(5, 50, ""), limits),
        "dashes in saved states",
    );
    // Один пунктир из 99 чисел под десятью `q` — 99: копий нет.
    run_limits(&dash_saves(1, 99, &"q ".repeat(9)), limits).expect("общий пунктир");
}

/// Цепочка потоков: страница и формы `F0`…`F(count − 2)` ставят свой пунктир из
/// `numbers` единиц и зовут следующую форму; последняя форма — лист.
fn dash_chain(count: usize, numbers: usize) -> Vec<u8> {
    let dash = format!("[{}] 0 d ", "1 ".repeat(numbers));
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(format!("{dash}/F0 Do").as_bytes(), b"");
    for index in 0..count - 1 {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = if index + 2 < count {
            format!("{dash}/F{} Do", index + 1)
        } else {
            "0 0 m n".to_string()
        };
        page = page.obj(100 + index as u32, &form(body.as_bytes(), None, b""));
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    page.bytes()
}

/// Н7: состояние вызывающего потока ждёт возврата, как копия `q`: его пунктир — в
/// том же пределе.
#[test]
fn dashes_of_caller_frames_are_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // Под листом ждут 4 пунктира по 50 — 200, в пределе 228; 5 — 250, сверх.
    run_limits(&dash_chain(5, 50), limits).expect("200 чисел — в пределе");
    limit(
        &run_limits(&dash_chain(6, 50), limits),
        "dashes in saved states",
    );
}

/// К Н5: узлы обтравки без сегментов — в пределе сегментов отдельным счётом. Узел без
/// сегментов ставит только неявный `ET` при смене `Tr` 7 → 0 без глифов (как gs);
/// обычная текстовая обтравка без глифов узла не ставит (ISO 32000-1 §9.3.6).
#[test]
fn clip_nodes_without_segments_are_bounded() {
    let limits = Limits {
        segments: 10,
        ..Limits::default()
    };
    let page =
        |count: usize| Page::new("BT 7 Tr 0 Tr ET ".repeat(count).as_bytes(), b"<<>>").bytes();
    let fits = run_limits(&page(10), limits).expect("10 узлов — в пределе");
    assert_eq!(fits.spent.segments, 0);
    limit(&run_limits(&page(11), limits), "clip node");
    let plain = Page::new("BT 7 Tr ET ".repeat(11).as_bytes(), b"<<>>").bytes();
    let fits = run_limits(&plain, limits).expect("без глифов — узлов нет");
    assert_eq!(fits.spent.segments, 0);
}
