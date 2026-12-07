//! S1-50, посадка Ц6: форма без своих `/Resources` берёт словарь страницы, откуда бы её ни
//! вызвали (ISO 32000-2 §7.8.3; решение 2026-12-05). С правилом gs
//! (`Interpreter::set_form_resources_gs`) — словарь вызывающего потока (замер S1-22), счёт
//! Ц6 (`Outcome::form_resources_differs`) — 0. Сцена 10 — `docs/tasks/S1-50/measurements.md`.
mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Lookup, Operator, Options, Outcome, Sink};
use ifpdf_model::Category;

const FILL: &[u8] = b"/CS0 cs 1 scn 0 0 10 10 re f";

fn space(name: &str) -> String {
    String::from_utf8(sep(name, "0 0 0 1")).expect("ASCII")
}

/// `run` и `inks` (пропуск повторов) первой страницы; `gs_rule` — правило gs Ц6.
fn both(page: &Page, gs_rule: bool) -> (Outcome, Outcome) {
    let bytes = page.bytes();
    let doc = open(&bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let run = interpreter
        .run(&page, &mut ifpdf_content::NoSink)
        .expect("прогон");
    let inks = interpreter.inks(&page).expect("inks");
    assert_eq!(run.inks, inks.inks, "inks = run");
    assert_eq!(
        run.form_resources_differs, inks.form_resources_differs,
        "счёт Ц6 с пропуском повторов = без пропуска"
    );
    (run, inks)
}

/// Краски, счёт Ц6 и признак заметки (код, подстрока) по стандарту и с правилом gs.
fn expect(page: &Page, standard: (&[&str], u64, (&str, &str)), gs: (&[&str], (&str, &str))) {
    let (run, _) = both(page, false);
    assert_eq!(spots(&run), standard.0, "краски по стандарту");
    assert_eq!(
        run.form_resources_differs, standard.1,
        "счёт Ц6 по стандарту"
    );
    assert!(
        has(&run, standard.2.0, standard.2.1),
        "по стандарту нет {:?}: {:?}",
        standard.2,
        run.warnings
    );
    let (run, _) = both(page, true);
    assert_eq!(spots(&run), gs.0, "краски с правилом gs");
    assert_eq!(run.form_resources_differs, 0, "счёт Ц6 с правилом gs");
    assert!(
        has(&run, gs.1.0, gs.1.1),
        "с правилом gs нет {:?}: {:?}",
        gs.1,
        run.warnings
    );
}

const PAGE_NOTE: (&str, &str) = (
    "pdf.content",
    "stream without /Resources takes the page resources",
);
const CALLER_NOTE: (&str, &str) = ("pdf.gs_accepted", "resources of the calling stream");
const FOUND_BELOW: (&str, &str) = ("pdf.gs_accepted", "taken from the calling stream");

/// Сцена 10: у страницы и у F1 со своими `/Resources` один `/CS0` с разными красками; F2
/// без `/Resources` из F1 — страница, счёт 1; с правилом gs — F1.
#[test]
fn scene_10_takes_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R>>>>",
                    space("FormSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["FormSpot"], CALLER_NOTE),
    );
}

/// F1 и F2 без `/Resources` — страница в обоих режимах, счёта нет.
#[test]
fn both_without_resources_take_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R /F2 11 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(10, &form(b"/F2 Do", None, b""))
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 0, PAGE_NOTE),
        (&["PageSpot"], PAGE_NOTE),
    );
}

/// Имя только у F1: находка у F1 (Гп), счёта нет.
#[test]
fn name_only_at_caller_is_found_there() {
    let page = Page::new(b"/F1 Do", b"<</XObject <</F1 10 0 R>>>>")
        .obj(
            10,
            &form(
                b"/F2 Do",
                Some(
                    format!(
                        "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R>>>>",
                        space("FormSpot")
                    )
                    .as_bytes(),
                ),
                b"",
            ),
        )
        .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["FormSpot"], 0, FOUND_BELOW),
        (&["FormSpot"], CALLER_NOTE),
    );
}

/// Имя только у страницы: страница, заметка А, счёта нет; с правилом gs — Гп (поиск ушёл
/// ниже F1).
#[test]
fn name_only_at_page_is_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(b"/F2 Do", Some(b"<</XObject <</F2 11 0 R>>>>"), b""),
    )
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 0, PAGE_NOTE),
        (&["PageSpot"], FOUND_BELOW),
    );
}

/// F0 (своё значение) → F1 (свои, без имени) → F2: страница; с правилом gs — F0, счёт 1.
#[test]
fn caller_below_the_nearest_is_not_taken() {
    let page = Page::new(
        b"/F0 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F0 9 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        9,
        &form(
            b"/F1 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
                    space("ZeroSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(
        10,
        &form(b"/F2 Do", Some(b"<</XObject <</F2 11 0 R>>>>"), b""),
    )
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["ZeroSpot"], FOUND_BELOW),
    );
}

/// Цепочка F1 (свои) → F2 → F3 без `/Resources`: страница. `/F3` в F2 — только у F1
/// (находка у вызывающего в обоих режимах, счёта нет); `/CS0` в F3 — счёт 1.
#[test]
fn chain_of_forms_without_resources_takes_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R /F3 12 0 R>>>>",
                    space("FormSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(11, &form(b"/F3 Do", None, b""))
    .obj(12, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["FormSpot"], CALLER_NOTE),
    );
}

/// Страница с `/CS0` PageSpot и F1 (объект 10) со своими `/Resources`: `/CS0` FormSpot, F2
/// (11) и F3 (12); F2 без `/Resources` вызывает F3 со своими `/Resources` без `/CS0` (`f3`),
/// F3 — F4 (13) без `/Resources`, закрашивающую `/CS0` (`f4`).
fn own_under_bare(f3: (&[u8], &[u8]), f4: &[u8]) -> Page {
    Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R /F3 12 0 R>>>>",
                    space("FormSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(11, &form(b"/F3 Do", None, b""))
    .obj(12, &form(f3.0, Some(f3.1), b""))
    .obj(13, &form(f4, None, b""))
}

/// Ревью диффа Ц6, п. 1 (а): F1 (свои) → F2 (без) → F3 (свои, без `/CS0`) → F4 (без),
/// `/CS0` в F4. По стандарту — страница; цепочка gs идёт за F3 по контекстам gs
/// вызывающих (F2 — словарь F1): FormSpot, счёт 1.
#[test]
fn gs_chain_follows_the_callers_gs_context() {
    let page = own_under_bare((b"/F4 Do", b"<</XObject <</F4 13 0 R>>>>"), FILL);
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["FormSpot"], FOUND_BELOW),
    );
}

/// Ревью диффа Ц6, п. 1 (б): та же цепочка, `/CS0` закрашивает сама F3 со своими
/// `/Resources` над F2 без них: по стандарту F2 — страница, с правилом gs — F1; счёт 1.
#[test]
fn own_resources_above_a_bare_form_are_probed() {
    let page = own_under_bare((FILL, b"<<>>"), b"");
    expect(
        &page,
        (&["PageSpot"], 1, FOUND_BELOW),
        (&["FormSpot"], FOUND_BELOW),
    );
}

/// Ревью диффа Ц6, п. 2: `/CS0` у F1 — ссылка на отсутствующий объект, F2 без
/// `/Resources` закрашивает `/CS0`. По стандарту словарь F1 не читается: PageSpot, счёт 1
/// (цепочка gs кончается ошибкой); с правилом gs — ошибка `Malformed`.
#[test]
fn broken_caller_dictionary_is_a_count_not_an_error() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(b"<</ColorSpace <</CS0 99 0 R>> /XObject <</F2 11 0 R>>>>"),
            b"",
        ),
    )
    .obj(11, &form(FILL, None, b""));
    let (run, _) = both(&page, false);
    assert_eq!(spots(&run), ["PageSpot"], "краски по стандарту");
    assert_eq!(run.form_resources_differs, 1, "счёт Ц6 по стандарту");
    let bytes = page.bytes();
    let doc = open(&bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    interpreter.set_form_resources_gs(true);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let error = interpreter
        .run(&page, &mut ifpdf_content::NoSink)
        .expect_err("с правилом gs — ошибка словаря F1");
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Malformed, "{error}");
}

/// Пропуск повторов: F2 из F1 и из F1′ с разными `/CS0` — счёт и краски `inks` те же, что
/// у `run` (`both` сверяет): ключ повтора несёт контекст gs вызывающего.
#[test]
fn repeats_keep_the_count() {
    let caller = |spot: &str| {
        form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R>>>>",
                    space(spot)
                )
                .as_bytes(),
            ),
            b"",
        )
    };
    let page = Page::new(
        b"/F1 Do /F1b Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R /F1b 13 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(10, &caller("FormSpot"))
    .obj(13, &caller("OtherSpot"))
    .obj(11, &form(FILL, None, b""));
    let (run, inks) = both(&page, false);
    assert_eq!(spots(&run), ["PageSpot"]);
    assert_eq!(run.form_resources_differs, 2);
    assert_eq!(inks.form_resources_differs, 2);
    let (run, _) = both(&page, true);
    assert_eq!(spots(&run), ["FormSpot", "OtherSpot"]);
}

/// Событие поиска: категория, имя, у находки — держатель значения и держатель словаря
/// ресурсов, кадр находки.
type Seen = (Category, String, Found, usize);

/// Находка: держатель значения и держатель словаря ресурсов.
type Found = Option<(u32, Option<u32>)>;

/// Случай категории: имя категории, имя, содержимое F2, значения страницы и вызывающего.
type CategoryCase = (&'static str, &'static str, &'static [u8], Vec<u8>, Vec<u8>);

#[derive(Default)]
struct Lookups {
    seen: Vec<Seen>,
    operators: usize,
}

impl Sink for Lookups {
    fn operator(&mut self, _: &Operator<'_>) -> Flow {
        self.operators += 1;
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.seen.push((
            lookup.category,
            String::from_utf8_lossy(lookup.name).into_owned(),
            lookup.found.map(|(value, resources)| {
                (value.holder().num, resources.holder().map(|id| id.num))
            }),
            lookup.frame,
        ));
    }
}

/// События поиска и итог прогона первой страницы; `gs_rule` — правило gs Ц6, `gs_mode` —
/// режим gs `/Default*`.
fn lookups(bytes: &[u8], gs_rule: bool, gs_mode: bool) -> (Lookups, Outcome) {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    interpreter.set_gs_mode(gs_mode);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Lookups::default();
    let outcome = interpreter.run(&page, &mut sink).expect("прогон");
    assert!(sink.operators > 0, "операторы исполнены");
    (sink, outcome)
}

/// События поиска имени `name`.
fn found(seen: &[Seen], name: &str) -> Vec<(Found, usize)> {
    seen.iter()
        .filter(|(_, n, _, _)| n == name)
        .map(|(_, _, found, frame)| (*found, *frame))
        .collect()
}

/// Страница — объект 3, значение страницы — объект 20, значение вызывающего — 21: по
/// стандарту одно событие `name` с находкой у страницы, счёт 1; с правилом gs — у
/// вызывающего `caller`, счёт 0. Кадр в обоих режимах — `frame`, кадр F2 (шаг своих
/// ресурсов — верхний кадр). Проба — без своего события.
fn page_vs_caller(bytes: &[u8], name: &str, caller: u32, frame: usize) {
    let (sink, outcome) = lookups(bytes, false, false);
    assert_eq!(
        found(&sink.seen, name),
        [(Some((20, Some(3))), frame)],
        "по стандарту: {:?}",
        sink.seen
    );
    assert_eq!(outcome.form_resources_differs, 1, "счёт Ц6 по стандарту");
    let (sink, outcome) = lookups(bytes, true, false);
    assert_eq!(
        found(&sink.seen, name),
        [(Some((21, Some(caller))), frame)],
        "с правилом gs: {:?}",
        sink.seen
    );
    assert_eq!(outcome.form_resources_differs, 0, "счёт Ц6 с правилом gs");
}

/// Категории ресурсов: у страницы и у F1 (объект 10, свои `/Resources`) одно имя с
/// разными значениями (20 и 21); F2 без `/Resources` из F1 — страница по стандарту, F1 с
/// правилом gs.
#[test]
fn every_category_takes_the_page() {
    let shading = |c: u8| {
        format!(
            "<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 10 0] /Function \
             <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [{c}] /N 1>>>>"
        )
    };
    let cases: Vec<CategoryCase> = vec![
        (
            "ColorSpace",
            "N0",
            b"/N0 cs 1 scn 0 0 1 1 re f",
            sep("PageSpot", "0 0 0 1"),
            sep("FormSpot", "0 0 0 1"),
        ),
        (
            "ExtGState",
            "N0",
            b"/N0 gs 0 0 1 1 re f",
            b"<</Type /ExtGState /LW 2>>".to_vec(),
            b"<</Type /ExtGState /LW 3>>".to_vec(),
        ),
        (
            "Font",
            "N0",
            b"BT /N0 12 Tf ET",
            b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>".to_vec(),
            b"<</Type /Font /Subtype /Type1 /BaseFont /Courier>>".to_vec(),
        ),
        (
            "XObject",
            "N0",
            b"/N0 Do",
            form(b"", Some(b"<<>>"), b""),
            form(b"0 g", Some(b"<<>>"), b""),
        ),
        (
            "Pattern",
            "N0",
            b"/Pattern cs /N0 scn 0 0 1 1 re f",
            format!("<</PatternType 2 /Shading {}>>", shading(1)).into_bytes(),
            format!("<</PatternType 2 /Shading {}>>", shading(0)).into_bytes(),
        ),
        (
            "Shading",
            "N0",
            b"/N0 sh",
            shading(1).into_bytes(),
            shading(0).into_bytes(),
        ),
    ];
    for (category, name, body, page_value, caller_value) in cases {
        let (page_res, caller_res) = match category {
            "XObject" => (
                format!("<</XObject <</{name} 20 0 R /F1 10 0 R>>>>"),
                format!("<</XObject <</{name} 21 0 R /F2 11 0 R>>>>"),
            ),
            _ => (
                format!("<</{category} <</{name} 20 0 R>> /XObject <</F1 10 0 R>>>>"),
                format!("<</{category} <</{name} 21 0 R>> /XObject <</F2 11 0 R>>>>"),
            ),
        };
        let bytes = Page::new(b"/F1 Do", page_res.as_bytes())
            .obj(10, &form(b"/F2 Do", Some(caller_res.as_bytes()), b""))
            .obj(11, &form(body, None, b""))
            .obj(20, &page_value)
            .obj(21, &caller_value)
            .bytes();
        eprintln!("категория {category}");
        page_vs_caller(&bytes, name, 10, 2);
    }
}

/// Ресурсы вызывающего со своим `/CS0` (объект 21) и `/F2`, у страницы `/CS0` — 20.
const CALLER_RES: &[u8] = b"<</ColorSpace <</CS0 21 0 R>> /XObject <</F2 11 0 R>>>>";

/// Вызывающие со своими ресурсами — ячейка узора, глиф Type 3, вид аннотации, группа
/// мягкой маски (объект 30): F2 без `/Resources` берёт страницу; с правилом gs — их
/// словарь.
#[test]
fn every_caller_with_resources_gives_the_page() {
    let caller_res = String::from_utf8(CALLER_RES.to_vec()).expect("ASCII");
    let base = |content: &[u8], extra: &str| {
        Page::new(
            content,
            format!("<</ColorSpace <</CS0 20 0 R>>{extra}>>").as_bytes(),
        )
        .obj(11, &form(b"/CS0 cs 1 scn 0 0 1 1 re f", None, b""))
        .obj(20, &sep("PageSpot", "0 0 0 1"))
        .obj(21, &sep("FormSpot", "0 0 0 1"))
    };
    let cell = base(
        b"/Pattern cs /P1 scn 0 0 10 10 re f",
        " /Pattern <</P1 30 0 R>>",
    )
    .obj(
        30,
        &stream(
            format!(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 /Resources {caller_res}"
            )
            .as_bytes(),
            b"/F2 Do",
        ),
    );
    let glyph = base(b"BT /T3 1 Tf (A) Tj ET", " /Font <</T3 30 0 R>>")
        .obj(
            30,
            format!(
                "<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix \
                 [0.1 0 0 0.1 0 0] /CharProcs <</g 31 0 R>> /Encoding <</Type /Encoding \
                 /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [10] \
                 /Resources {caller_res}>>"
            )
            .as_bytes(),
        )
        .obj(31, &stream(b"", b"10 0 d0 /F2 Do"));
    let annotation = base(b"0 g", "")
        .page_extra(b" /Annots [30 0 R]")
        .obj(
            30,
            b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP <</N 31 0 R>>>>",
        )
        .obj(31, &form(b"/F2 Do", Some(CALLER_RES), b""));
    let mask = base(
        b"/GS1 gs 0 0 10 10 re f",
        " /ExtGState <</GS1 <</Type /ExtGState /SMask <</Type /Mask /S /Luminosity \
         /G 30 0 R>>>>>>",
    )
    .obj(
        30,
        &form(
            b"/F2 Do",
            Some(CALLER_RES),
            b" /Group <</S /Transparency /CS /DeviceGray>>",
        ),
    );
    // Кадр F2: у вида аннотации — под кадром аннотации и кадром вида.
    for (what, page, holder, frame) in [
        ("ячейка узора", cell, 30, 2),
        ("глиф Type 3", glyph, 30, 2),
        ("вид аннотации", annotation, 31, 3),
        ("группа мягкой маски", mask, 30, 2),
    ] {
        eprintln!("вызывающий: {what}");
        page_vs_caller(&page.bytes(), "CS0", holder, frame);
    }
}

/// `/Default*` (Т3): F1 с `/DefaultRGB` X (объект 21), страница с Y (20); в F2 без
/// `/Resources` по стандарту — Y (словарь страницы) и `default_gs_differs` > 0, счёт Ц6
/// 0 (расхождение — прежний счёт `/Default*`); с `gs_mode` — X.
#[test]
fn default_space_follows_the_page_and_gs_mode() {
    let bytes = Page::new(
        b"/F1 Do",
        b"<</ColorSpace <</DefaultRGB 20 0 R>> /XObject <</F1 10 0 R>>>>",
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(b"<</ColorSpace <</DefaultRGB 21 0 R>> /XObject <</F2 11 0 R>>>>"),
            b"",
        ),
    )
    .obj(11, &form(b"1 0 0 rg 0 0 1 1 re f", None, b""))
    .obj(20, b"[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]")
    .obj(
        21,
        b"[/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [2 2 2]>>]",
    )
    .bytes();
    // События `/DefaultRGB` в кадре F2 (2): у входа в кадры страницы и F1 — свои.
    let in_f2 = |sink: &Lookups| {
        found(&sink.seen, "DefaultRGB")
            .into_iter()
            .filter(|(_, frame)| *frame == 2)
            .map(|(found, _)| found)
            .collect::<Vec<_>>()
    };
    let (sink, outcome) = lookups(&bytes, false, false);
    let rgb = in_f2(&sink);
    assert!(
        !rgb.is_empty() && rgb.iter().all(|found| *found == Some((20, Some(3)))),
        "по стандарту — Y страницы: {:?}",
        sink.seen
    );
    assert!(outcome.default_gs_differs > 0, "расхождение `/Default*`");
    assert_eq!(outcome.form_resources_differs, 0, "счёт Ц6 — 0 (Т3)");
    let (sink, outcome) = lookups(&bytes, false, true);
    // Цепочка gs — последний поиск в кадре F2: X у F1.
    assert_eq!(
        in_f2(&sink).last(),
        Some(&Some((21, Some(10)))),
        "с gs_mode — X F1: {:?}",
        sink.seen
    );
    assert_eq!(outcome.default_gs_differs, 0, "режим gs");
}
