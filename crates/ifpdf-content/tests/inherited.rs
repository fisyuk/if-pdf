//! S1-22, П2: имя, которого нет в `/Resources` потока. Значение маски у нас и у gs
//! (маска плашек не даёт, поэтому — пиксели), счёт шагов поиска в операторы и память
//! промахов. Бомбы `#[ignore]`:
//! `cargo test --release -p ifpdf-content --test inherited -- --ignored --nocapture`.
mod common;

use std::time::{Duration, Instant};

use common::cases;
use common::*;
use ifpdf_content::{Interpreter, Options, Outcome};
use ifpdf_model::{Error, ErrorKind, ObjId};

/// Тела `/Fw` (бриф S1-22, П2): у страницы — белое на четверти ширины, у вызывающего —
/// на трёх четвертях; площади разные, и сумма пластины Black их различает.
const PAGE_FW: &[u8] = b"1 g 0 0 25 100 re f";
const CALLER_FW: &[u8] = b"1 g 0 0 75 100 re f";

/// Объекты потоков, чьи операторы исполнены внутри областей мягкой маски.
fn streams_in_masks(sink: &Recorder) -> Vec<ObjId> {
    let mut depth = 0usize;
    let mut found = Vec::new();
    for event in &sink.events {
        match event {
            Event::Enter("mask") => depth += 1,
            Event::Leave("mask") => depth -= 1,
            Event::Operator { span, .. } if depth > 0 => found.push(span.from.stream.id()),
            _ => {}
        }
    }
    found
}

/// Прогон первой страницы; `gs_rule` — форма без своих `/Resources` по правилу gs
/// (посадка Ц6 S1-50).
fn run_rule(bytes: &[u8], gs_rule: bool) -> Recorder {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Recorder::default();
    interpreter.run(&page, &mut sink).expect("прогон");
    sink
}

/// Значение у нас: внутри области маски исполнены операторы потока той `/Fw`, которую
/// находит gs (с правилом gs, посадка Ц6 S1-50), и ни одного оператора другой; по
/// стандарту у строк [`cases::FORM_RESOURCES_ROWS`] — `/Fw` страницы.
#[test]
fn mask_takes_the_value_gs_takes() {
    let rows = cases::mask_rows(PAGE_FW, CALLER_FW);
    eprintln!("mask_takes_the_value_gs_takes: строк {}", rows.len());
    let mut failed = Vec::new();
    for gs_rule in [true, false] {
        for (case, _, fw) in &rows {
            let gone = cases::FORM_RESOURCES_ROWS
                .iter()
                .any(|row| row.0 == case.name);
            let fw = if gone && !gs_rule { fw.other() } else { *fw };
            let sink = run_rule(&case.bytes, gs_rule);
            let streams = streams_in_masks(&sink);
            let ran = |object: u32| streams.contains(&ObjId::new(object, 0));
            if !ran(fw.object()) || ran(fw.other().object()) {
                failed.push(format!(
                    "{} (правило gs {gs_rule}): ждём /Fw {}, потоки в маске {streams:?}",
                    case.name,
                    fw.object()
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Контроль: тот же файл, где `/Fw` объекта `object` лежит в своих ресурсах группы и
/// группа рисует её сама.
fn control(page: &Page, object: u32) -> Vec<u8> {
    let resources = format!("<</XObject <</Fw {object} 0 R>>>>");
    page.clone()
        .obj(
            20,
            &cases::mask_group(Some(resources.as_bytes()), b"/Fw Do"),
        )
        .bytes()
}

/// Краска пластины Black свежего `gs tiffsep`.
fn black(pdf: &[u8], temp: &Temp, name: &str) -> u64 {
    let gs = tiffsep(pdf, &temp.0, name);
    assert_eq!(gs.code, 0, "{name}: код gs {}, {:?}", gs.code, gs.messages);
    plate_ink(&temp.0.join(format!("{name}-p1(Black).tif")))
}

/// Значение у gs — отношение «вариант = контроль»: сумма пластины Black варианта равна
/// сумме контроля с ожидаемой `/Fw` и не равна сумме контроля с другой.
#[test]
fn gs_takes_the_expected_mask() {
    if !gs_ready("gs_takes_the_expected_mask") {
        return;
    }
    let temp = Temp::new("inherited");
    let rows = cases::mask_rows(PAGE_FW, CALLER_FW);
    eprintln!("gs_takes_the_expected_mask: строк {}", rows.len());
    let mut failed = Vec::new();
    for (case, page, fw) in &rows {
        let variant = black(&case.bytes, &temp, case.name);
        let expected = black(
            &control(page, fw.object()),
            &temp,
            &format!("{}-expected", case.name),
        );
        let other = black(
            &control(page, fw.other().object()),
            &temp,
            &format!("{}-other", case.name),
        );
        eprintln!(
            "{}: Black — вариант {variant}, контроль {expected}, другая {other}",
            case.name
        );
        if variant != expected || variant == other {
            failed.push(format!(
                "{}: вариант {variant}, контроль с /Fw {} — {expected}, с другой — {other}",
                case.name,
                fw.object()
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

// ---- повтор в `inks` ----

/// `/ColorSpace <</CSA …>>` с плашкой `name`.
fn spot_space(name: &str, c1: &str) -> String {
    format!(
        "/ColorSpace <</CSA {}>>",
        String::from_utf8_lossy(&sep(name, c1))
    )
}

/// Я8 (`measure.py`, `P8a`): одна ячейка `<<>>`, `scn` на странице без имени, рисование
/// в G1 (B) и G2 (C).
fn cell_twice() -> Vec<u8> {
    let cell = stream(
        b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
        b"/CSA cs 1 scn 0 0 5 5 re f",
    );
    Page::new(
        b"/Pattern cs /P1 scn /G1 Do /G2 Do",
        b"<< /Pattern <</P1 12 0 R>> /XObject <</G1 31 0 R /G2 32 0 R>>>>",
    )
    .obj(12, &cell)
    .obj(
        31,
        &form(
            b"10 10 30 30 re f",
            Some(format!("<<{}>>", spot_space("SpotB", "1 0 0 0")).as_bytes()),
            b"",
        ),
    )
    .obj(
        32,
        &form(
            b"50 50 30 30 re f",
            Some(format!("<<{}>>", spot_space("SpotC", "0 0 1 0")).as_bytes()),
            b"",
        ),
    )
    .bytes()
}

/// Глиф `<<>>` показан в форме X без имени; X зовут G1 (B) и G2 (C), у страницы имени нет.
fn glyph_through_form() -> Vec<u8> {
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <<>>>>";
    let caller = |spot: &str, c1: &str| {
        form(
            b"/X Do",
            Some(format!("<<{} /XObject <</X 30 0 R>>>>", spot_space(spot, c1)).as_bytes()),
            b"",
        )
    };
    Page::new(b"/G1 Do /G2 Do", b"<</XObject <</G1 31 0 R /G2 32 0 R>>>>")
        .obj(
            30,
            &form(
                b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET",
                Some(b"<</Font <</T3 14 0 R>>>>"),
                b"",
            ),
        )
        .obj(14, font)
        .obj(
            15,
            &stream(b"", b"1000 0 d0 /CSA cs 1 scn 0 0 800 800 re f"),
        )
        .obj(31, &caller("SpotB", "1 0 0 0"))
        .obj(32, &caller("SpotC", "0 0 1 0"))
        .bytes()
}

/// Правка 4 через кадры ячейки и глифа (ревью диффа, п. 1): ключ ячейки идёт в `never`,
/// признак проходит через кадр глифа к форме — `inks` = `run`; страница отказывает (Г).
/// Отношение двух путей к одному ответу, gs не нужен.
#[test]
fn repeats_through_cell_and_glyph_keep_inks_equal_to_run() {
    for (name, bytes) in [
        ("cell_twice", cell_twice()),
        ("glyph_through_form", glyph_through_form()),
    ] {
        let (run, _) = run(&bytes);
        let skipped = inks(&bytes).expect("inks");
        assert!(!run.repairs.is_empty(), "{name}: {:?}", run.warnings);
        assert_eq!(
            spots(&run),
            ["SpotB", "SpotC"],
            "{name}: краски run по кадру на момент исполнения"
        );
        assert_eq!(skipped.inks, run.inks, "{name}");
    }
}

// ---- операторы и память ----

/// Цепочка «страница → `k` форм со своими ресурсами → ячейка P1 → ячейка P2 `<<>>`»;
/// P2 просит `n` отсутствующих имён.
fn chain_to_cell(k: usize, n: usize) -> Vec<u8> {
    let mut page = Page::new(b"/F0 Do", b"<</XObject <</F0 100 0 R>>>>");
    for index in 0..k {
        let number = 100 + index as u32;
        let (body, resources) = if index + 1 < k {
            (
                format!("/F{} Do", index + 1),
                format!("<</XObject <</F{} {} 0 R>>>>", index + 1, number + 1),
            )
        } else {
            (
                "/Pattern cs /P1 scn 0 0 1 1 re f".to_string(),
                "<</Pattern <</P1 200 0 R>>>>".to_string(),
            )
        };
        page = page.obj(
            number,
            &form(body.as_bytes(), Some(resources.as_bytes()), b""),
        );
    }
    let tiling = |resources: &[u8], body: &[u8]| {
        stream(
            &[
                b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources ".as_slice(),
                resources,
            ]
            .concat(),
            body,
        )
    };
    let names: String = (0..n).map(|name| format!("/M{name} cs ")).collect();
    page.obj(
        200,
        &tiling(
            b"<</Pattern <</P2 201 0 R>>>>",
            b"/Pattern cs /P2 scn 0 0 1 1 re f",
        ),
    )
    .obj(201, &tiling(b"<<>>", names.as_bytes()))
    .bytes()
}

/// Р3: каждый шаг поиска сверх своих ресурсов — оператор, и с повтором контекста. На
/// имя: шаг страницы у P2, кадр P1, шаг страницы за P1, `k` кадров форм, кадр страницы.
#[test]
fn every_search_step_counts_as_operator() {
    for (k, n) in [(1, 1), (3, 10), (5, 7)] {
        let (outcome, sink) = run(&chain_to_cell(k, n));
        // Свои операторы по потокам: `Do` страницы и `k − 1` форм; у последней формы и
        // у P1 — `cs`, `scn`, `re`, `f`; у P2 — `n` пропущенных `cs`.
        let own = (1 + (k - 1) + 4 + 4 + n) as u64;
        let walked = (n * (k + 4)) as u64;
        assert_eq!(
            outcome.spent.operators,
            own + walked,
            "k={k} n={n}: {:?}",
            outcome.spent
        );
        // Пропущенный оператор события `Operator` не даёт.
        assert_eq!(
            outcome.spent.operators - sink.operators,
            (n * (k + 5)) as u64,
            "k={k} n={n}: {:?}, событий {}",
            outcome.spent,
            sink.operators
        );
    }
}

/// Глиф Type 3 `<<>>` просит `count` разных отсутствующих имён.
fn glyph_missing(count: usize) -> Vec<u8> {
    let names: String = (0..count).map(|name| format!("/N{name} cs ")).collect();
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <<>>>>";
    Page::new(
        b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET",
        b"<</ColorSpace <</A /DeviceGray>> /Font <</T3 14 0 R>>>>",
    )
    .obj(14, font)
    .obj(
        15,
        &stream(b"", &[b"1000 0 d0 ".as_slice(), names.as_bytes()].concat()),
    )
    .bytes()
}

/// Р3: промахи шагов страницы и вызывающих не запоминаются — удержанное не растёт с
/// числом разных отсутствующих имён.
#[test]
fn page_step_misses_are_not_remembered() {
    let (few, _) = run(&glyph_missing(10));
    let (many, _) = run(&glyph_missing(1000));
    assert_eq!(few.spent.held, many.spent.held);
}

// ---- бомбы ----

/// `run` и `inks` первой страницы со временем каждого.
fn timed(bytes: &[u8], options: Options) -> [(Result<Outcome, Error>, Duration); 2] {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, options)
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let start = Instant::now();
    let run = interpreter.run(&page, &mut ifpdf_content::NoSink);
    let run_time = start.elapsed();
    let start = Instant::now();
    let inks = interpreter.inks(&page);
    [(run, run_time), (inks, start.elapsed())]
}

/// Цепочка из `length` форм, у предпоследней `/CSA`, последняя `<<>>` делает `/CSA cs`
/// `searches` раз; содержимое последней сжато Flate.
fn deep_chain(length: u32, searches: usize) -> Vec<u8> {
    let mut page = Page::new(b"/F Do", b"<</XObject <</F 100 0 R>>>>");
    for index in 0..length - 1 {
        let space = if index + 2 == length {
            "/ColorSpace <</CSA /DeviceGray>> "
        } else {
            ""
        };
        let resources = format!("<<{space}/XObject <</F {} 0 R>>>>", 101 + index);
        page = page.obj(
            100 + index,
            &form(b"/F Do", Some(resources.as_bytes()), b""),
        );
    }
    let content = "/CSA cs ".repeat(searches);
    let last = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>> /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(content.as_bytes()),
    );
    page.obj(100 + length - 1, &last).bytes()
}

/// Глубина цепочки бомбы (откат 6 П3: обход кадров до страницы на каждом поиске).
/// Проход по кадру дешевле находки в сотни раз, и отношение «откат / правка» от числа
/// находок не зависит, только от глубины: при 1 000 формах откат добавлял к 0,5 с лишь
/// 0,14 с, при 10 000 — 6,4 с, при 30 000 — 22 с против 0,8 с (release, `result.md`).
/// Глубина — сверх предела вложенности по умолчанию; предел поднят только здесь.
const DEEP: u32 = 30_000;

/// Повторное ревью, п. 2: отметка «брал у вызывающих» — за O(1) на поиск. Глубокая
/// цепочка и 10^6 находок у ближнего кадра: `run` и `inks` — `Ok`, каждый меньше 2 с.
#[test]
#[ignore]
fn deep_chain_with_a_million_finds() {
    let bytes = deep_chain(DEEP, 1_000_000);
    let mut options = Options::default();
    options.limits.depth = DEEP as usize + 24;
    for (label, (result, time)) in ["run", "inks"].into_iter().zip(timed(&bytes, options)) {
        let outcome = result.unwrap_or_else(|error| panic!("{label}: {error:?}"));
        eprintln!(
            "deep_chain_with_a_million_finds: {label} {:.3} с, операторов {}",
            time.as_secs_f64(),
            outcome.spent.operators
        );
        assert!(
            has(&outcome, "pdf.gs_accepted", "taken from the calling stream"),
            "{label}"
        );
        assert!(time < Duration::from_secs(2), "{label}: {time:?}");
    }
}

/// Веер 40 уровней, лист `<<>>` берёт имя у страницы: итог каждой формы зависит от
/// вызывающих, повтор в `inks` не пропускается, и `inks`, как `run`, упирается в предел
/// операторов (бриф S1-22, правка 4: ключ с цепочкой контекстов отвергнут).
#[test]
#[ignore]
fn fan_of_forty_levels_with_inherited_leaf() {
    let mut page = Page::new(
        b"/F0 Do",
        b"<</ColorSpace <</CSA /DeviceGray>> /XObject <</F0 100 0 R>>>>",
    );
    for level in 0..40u32 {
        let (body, resources): (&[u8], String) = if level + 1 < 40 {
            (
                b"/N Do /N Do",
                format!("<</XObject <</N {} 0 R>>>>", 101 + level),
            )
        } else {
            (b"/CSA cs 0 0 1 1 re f", "<<>>".to_string())
        };
        page = page.obj(100 + level, &form(body, Some(resources.as_bytes()), b""));
    }
    for (label, (result, time)) in ["run", "inks"]
        .into_iter()
        .zip(timed(&page.bytes(), Options::default()))
    {
        eprintln!(
            "fan_of_forty_levels_with_inherited_leaf: {label} {:.3} с",
            time.as_secs_f64()
        );
        let error = result.expect_err(label);
        assert_eq!(error.kind, ErrorKind::Limit, "{label}: {error:?}");
        assert!(
            error.message.contains("operator limit"),
            "{label}: {error:?}"
        );
    }
}
