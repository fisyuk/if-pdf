//! S1-73 П1: начало ячейки узора-плитки — состояние начала родительского потока узора
//! (ISO 32000-2 §8.7.3.1 b, §11.6.7; бриф S1-73 П1, Т1, Т2, Т5, Т6). Сцены — как замер
//! `docs/tasks/S1-73/method/s173_syn.py` (таблица брифа); проверка — по событиям рисования
//! в ячейке.

mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Options, Outcome, Paint, Scope, Sink};

/// Рисование в ячейке: глубина ячеек, семейство и компоненты заливки и обводки, ширина
/// линии, наложение (`OP`, `op`, `OPM`), намерение, альфа заливки.
#[derive(Clone, Debug, PartialEq)]
struct Shot {
    cells: usize,
    fill: (&'static str, Vec<f64>),
    stroke: (&'static str, Vec<f64>),
    width: f64,
    overprint: (bool, bool, u8),
    intent: String,
    alpha: f64,
}

/// Приёмник: рисование внутри ячеек и альфа рисования узором вне их.
#[derive(Default)]
struct Cells {
    scopes: Vec<&'static str>,
    shots: Vec<Shot>,
    /// Альфа заливки рисования цветом-узором вне ячеек.
    outer: Vec<f64>,
}

impl Sink for Cells {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        let cells = self.scopes.iter().filter(|s| **s == "pattern").count();
        if cells == 0 {
            if state.fill.pattern.is_some() {
                self.outer.push(state.alpha.fill);
            }
            return Flow::Continue;
        }
        self.shots.push(Shot {
            cells,
            fill: (state.fill.space.family(), state.fill.components.to_vec()),
            stroke: (
                state.stroke.space.family(),
                state.stroke.components.to_vec(),
            ),
            width: state.line.width,
            overprint: (
                state.overprint.stroke,
                state.overprint.fill,
                state.overprint.mode,
            ),
            intent: String::from_utf8_lossy(state.intent.as_bytes()).into_owned(),
            alpha: state.alpha.fill,
        });
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.scopes.push(match scope {
            Scope::Pattern { .. } => "pattern",
            _ => "other",
        });
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.scopes.pop();
    }
}

fn cells_of(bytes: &[u8], gs_mode: bool) -> (Outcome, Cells) {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    interpreter.set_gs_mode(gs_mode);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Cells::default();
    let outcome = interpreter.run(&page, &mut sink).expect("прогон");
    assert!(sink.scopes.is_empty(), "каждый enter закрыт leave");
    (outcome, sink)
}

fn shots(bytes: &[u8]) -> Vec<Shot> {
    cells_of(bytes, false).1.shots
}

/// Узор-плитка 10 × 10, шаг 10, `PaintType` `paint`, ресурсы `res`.
fn tile(cell: &[u8], paint: u8, res: &str) -> Vec<u8> {
    stream(
        format!(
            "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
             /YStep 10 /Resources {res}"
        )
        .as_bytes(),
        cell,
    )
}

fn cell(cell: &[u8]) -> Vec<u8> {
    tile(cell, 1, "<< >>")
}

/// Форма, которая ставит свой узор `/P` (объект `pattern`) и заливает им страницу.
fn pattern_form(pattern: u32) -> Vec<u8> {
    form(
        b"/Pattern cs /P scn 0 0 100 100 re f",
        Some(format!("<< /Pattern << /P {pattern} 0 R >> >>").as_bytes()),
        b"",
    )
}

/// Сцена «форма с узором»: `before` на странице до `/Fm Do`, ячейка `body`.
fn in_form(before: &str, body: &[u8], extra_res: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    Page::new(
        format!("{before} /Fm Do").as_bytes(),
        format!("<< /XObject << /Fm 10 0 R >> {extra_res} >>").as_bytes(),
    )
    .obj(10, &pattern_form(11))
    .obj(11, &cell(body))
    .objs(extra)
    .bytes()
}

/// Та же ячейка на странице: начало страницы.
fn on_page(before: &str, body: &[u8], extra_res: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    Page::new(
        format!("{before} /Pattern cs /P scn 0 0 100 100 re f").as_bytes(),
        format!("<< /Pattern << /P 11 0 R >> {extra_res} >>").as_bytes(),
    )
    .obj(11, &cell(body))
    .objs(extra)
    .bytes()
}

const OP: &str = "/ExtGState << /O 12 0 R >>";
const ALPHA: &str = "/ExtGState << /A 12 0 R >>";

fn first(shots: &[Shot]) -> &Shot {
    shots.first().expect("в ячейке есть рисование")
}

fn cmyk(c: f64, m: f64, y: f64, k: f64) -> (&'static str, Vec<f64>) {
    ("DeviceCMYK", vec![c, m, y, k])
}

fn gray(g: f64) -> (&'static str, Vec<f64>) {
    ("DeviceGray", vec![g])
}

// ---- Т1, Т2: таблица брифа ----

/// t1, t2, t3, t4, c1: начало ячейки — состояние на `Do` формы, где узор поставлен.
#[test]
fn cell_starts_with_the_state_of_its_parent_stream() {
    let t1 = shots(&in_form("1 0 0 0 k", b"0 0 10 10 re f", "", &[]));
    assert_eq!(first(&t1).fill, cmyk(1.0, 0.0, 0.0, 0.0), "t1");

    let t2 = shots(&in_form("6 w", b"5 0 m 5 10 l S", "", &[]));
    assert_eq!(first(&t2).width, 6.0, "t2");

    let ext = vec![(
        12,
        b"<< /Type /ExtGState /OP true /op true /OPM 1 >>".to_vec(),
    )];
    let t3 = shots(&in_form(
        "/O gs",
        b"1 0 0 0 k 0 0 10 10 re f 0 0 1 0 k 2 2 6 6 re f",
        OP,
        &ext,
    ));
    assert_eq!(first(&t3).overprint, (true, true, 1), "t3");

    let ext = vec![(12, b"<< /ca 0.5 /CA 0.5 >>".to_vec())];
    let (_, t4) = cells_of(&in_form("/A gs", b"0 0 10 10 re f", ALPHA, &ext), false);
    assert_eq!(first(&t4.shots).alpha, 1.0, "t4: в ячейке ca 1 (§11.6.7)");
    assert_eq!(t4.outer, [0.5], "t4: заливка формы узором — ca 0,5");

    let c1 = shots(&in_form(
        "/AbsoluteColorimetric ri",
        b"0.2 0.6 0.3 rg 0 0 10 10 re f",
        "",
        &[],
    ));
    assert_eq!(first(&c1).intent, "AbsoluteColorimetric", "c1");
}

/// t1p, t3c, c1p: узор поставлен на странице — начало страницы, как и прежде.
#[test]
fn cell_on_page_starts_with_the_page_start() {
    let t1p = shots(&on_page("1 0 0 0 k", b"0 0 10 10 re f", "", &[]));
    assert_eq!(first(&t1p).fill, gray(0.0), "t1p");

    let ext = vec![(
        12,
        b"<< /Type /ExtGState /OP true /op true /OPM 1 >>".to_vec(),
    )];
    let t3c = shots(&on_page("/O gs", b"0 0 10 10 re f", OP, &ext));
    assert_eq!(first(&t3c).overprint, (false, false, 0), "t3c");

    let c1p = shots(&on_page(
        "/AbsoluteColorimetric ri",
        b"0.2 0.6 0.3 rg 0 0 10 10 re f",
        "",
        &[],
    ));
    assert_eq!(first(&c1p).intent, "RelativeColorimetric", "c1p");
}

/// t1n: форма без `/Resources`, узор из словаря страницы — начало формы (Т1).
#[test]
fn form_without_resources_is_the_parent_stream() {
    let bytes = Page::new(
        b"1 0 0 0 k /Fm Do",
        b"<< /XObject << /Fm 10 0 R >> /Pattern << /P 11 0 R >> >>",
    )
    .obj(10, &form(b"/Pattern cs /P scn 0 0 100 100 re f", None, b""))
    .obj(11, &cell(b"0 0 10 10 re f"))
    .bytes();
    assert_eq!(first(&shots(&bytes)).fill, cmyk(1.0, 0.0, 0.0, 0.0));
}

// ---- Т1: разные родительские потоки ----

/// Узор внутри ячейки: начало внутренней ячейки — начало внешней (жёлтый на `Do`), а не
/// цвет, поставленный во внешней ячейке до `scn`.
#[test]
fn pattern_in_a_cell_starts_with_the_outer_cell_start() {
    let inner = cell(b"0 0 5 5 re f");
    let outer = tile(
        b"0 1 0 0 k /Pattern cs /Q scn 0 0 10 10 re f",
        1,
        "<< /Pattern << /Q 12 0 R >> >>",
    );
    let bytes = Page::new(b"0 0 1 0 k /Fm Do", b"<< /XObject << /Fm 10 0 R >> >>")
        .obj(10, &pattern_form(11))
        .obj(11, &outer)
        .obj(12, &inner)
        .bytes();
    let shots = shots(&bytes);
    let inner: Vec<_> = shots.iter().filter(|shot| shot.cells == 2).collect();
    assert!(!inner.is_empty(), "{shots:?}");
    assert!(
        inner
            .iter()
            .all(|shot| shot.fill == cmyk(0.0, 0.0, 1.0, 0.0)),
        "{inner:?}"
    );
}

/// Узор из ресурсов глифа Type 3: начало кадра глифа — цвет показа.
#[test]
fn pattern_in_a_glyph_starts_with_the_glyph_start() {
    let font = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /g 13 0 R >> /Encoding << /Type /Encoding /Differences [65 /g] >> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources << /Pattern << /P 11 0 R >> >> >>";
    let bytes = Page::new(
        b"0 0 1 0 k BT /T3 50 Tf 10 10 Td (A) Tj ET",
        b"<< /Font << /T3 12 0 R >> >>",
    )
    .obj(11, &cell(b"0 0 10 10 re f"))
    .obj(12, font)
    .obj(
        13,
        &stream(b"", b"1000 0 d0 /Pattern cs /P scn 0 0 1000 1000 re f"),
    )
    .bytes();
    assert_eq!(first(&shots(&bytes)).fill, cmyk(0.0, 0.0, 1.0, 0.0));
}

/// Вид аннотации и группа мягкой маски начинаются с начального состояния (`w` 1): узор из
/// их ресурсов — начало их кадра; форма в них с `6 w` на `Do` — начало формы.
#[test]
fn pattern_in_annotation_and_mask_starts_with_their_frame() {
    let res = "<< /Pattern << /P 11 0 R >> /XObject << /Fm 14 0 R >> >>";
    let body = b"/Pattern cs /P scn 0 0 50 100 re f 6 w /Fm Do";
    let appearance = stream(
        format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources {res}").as_bytes(),
        body,
    );
    let annotated = Page::new(b"", b"<< >>")
        .obj(
            10,
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP << /N 12 0 R >> >>",
        )
        .obj(11, &cell(b"5 0 m 5 10 l S"))
        .obj(12, &appearance)
        .obj(14, &pattern_form(11))
        .page_extra(b" /Annots [10 0 R]")
        .bytes();
    let mask_group = stream(
        format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
             /CS /DeviceGray >> /Resources {res}"
        )
        .as_bytes(),
        body,
    );
    let masked = Page::new(
        b"/M gs 0 0 100 100 re f",
        b"<< /ExtGState << /M 13 0 R >> >>",
    )
    .obj(11, &cell(b"5 0 m 5 10 l S"))
    .obj(12, &mask_group)
    .obj(
        13,
        b"<< /Type /ExtGState /SMask << /S /Luminosity /G 12 0 R >> >>",
    )
    .obj(14, &pattern_form(11))
    .bytes();
    for (name, bytes) in [("annotation", annotated), ("mask", masked)] {
        let widths: Vec<f64> = shots(&bytes).iter().map(|shot| shot.width).collect();
        assert!(widths.contains(&1.0), "{name}: {widths:?}");
        assert!(widths.contains(&6.0), "{name}: {widths:?}");
        assert!(
            widths.iter().all(|w| [1.0, 6.0].contains(w)),
            "{name}: {widths:?}"
        );
    }
}

/// Один узор поставлен в форме Fx (на `Do` — `3 w`) и в форме Fm (на `Do` — `6 w`): два
/// разных начала. Цвет поставлен в Fx, рисование в Fy (на `Do` — `9 w`): начало Fx.
#[test]
fn one_pattern_two_parent_streams() {
    let p = cell(b"5 0 m 5 10 l S");
    let fy = form(b"0 0 100 100 re f", Some(b"<< >>"), b"");
    let fx = form(
        b"/Pattern cs /P scn 0 0 10 10 re f 6 w /Fm Do 9 w /Pattern cs /P scn /Fy Do",
        Some(b"<< /Pattern << /P 11 0 R >> /XObject << /Fm 10 0 R /Fy 13 0 R >> >>"),
        b"",
    );
    let bytes = Page::new(b"3 w /Fx Do", b"<< /XObject << /Fx 12 0 R >> >>")
        .obj(10, &pattern_form(11))
        .obj(11, &p)
        .obj(12, &fx)
        .obj(13, &fy)
        .bytes();
    let widths: Vec<f64> = shots(&bytes).iter().map(|shot| shot.width).collect();
    assert_eq!(widths.first(), Some(&3.0), "{widths:?}");
    assert!(widths.contains(&6.0), "{widths:?}");
    assert_eq!(
        widths.last(),
        Some(&3.0),
        "Fy: начало Fx, не 9 — {widths:?}"
    );
}

/// `PaintType` 2: цвет — из `scn`, остальное — начало формы (`4 w` на `Do`).
#[test]
fn uncolored_cell_takes_scn_color_and_the_form_start() {
    let fm = form(
        b"/CSp cs 0 0.5 0 0 /P scn 0 0 100 100 re f",
        Some(b"<< /Pattern << /P 11 0 R >> /ColorSpace << /CSp [/Pattern /DeviceCMYK] >> >>"),
        b"",
    );
    let bytes = Page::new(b"4 w 1 0 0 0 k /Fm Do", b"<< /XObject << /Fm 10 0 R >> >>")
        .obj(10, &fm)
        .obj(11, &tile(b"5 0 m 5 10 l S", 2, "<< >>"))
        .bytes();
    let shot = first(&shots(&bytes)).clone();
    assert_eq!(shot.stroke, cmyk(0.0, 0.5, 0.0, 0.0));
    assert_eq!(shot.width, 4.0);
}

// ---- Т5: пропуск повторов ----

/// Итог `inks` и переписи равен полному прогону: ключ ячейки — по её началу (Т5). У
/// переписи сверх итога — те же различные семейства заливки и обводки рисования в ячейках:
/// пропуск повтора не теряет ни одного.
fn repeats_agree(name: &str, bytes: &[u8]) {
    let (run, _) = run(bytes);
    let skipped = inks(bytes).expect("inks");
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let families = |sink: &Cells| -> std::collections::BTreeSet<_> {
        sink.shots
            .iter()
            .map(|shot| (shot.cells, shot.fill.0, shot.stroke.0))
            .collect()
    };
    let mut all = Cells::default();
    interpreter.run(&page, &mut all).expect("прогон");
    let mut sink = Cells::default();
    let census = interpreter.census(&page, &mut sink).expect("перепись");
    assert_eq!(skipped.inks, run.inks, "{name}: inks");
    assert_eq!(census.inks, run.inks, "{name}: перепись");
    assert_eq!(skipped.features, run.features, "{name}: признаки inks");
    assert_eq!(census.features, run.features, "{name}: признаки переписи");
    assert_eq!(
        families(&sink),
        families(&all),
        "{name}: семейства в ячейках"
    );
}

/// Форма с узором в своих ресурсах; ячейка рисует цветом начала.
fn form_called(calls: &[&str], spaces: &str) -> Vec<u8> {
    let content: Vec<String> = calls.iter().map(|call| format!("{call} /Fm Do")).collect();
    Page::new(
        content.join(" ").as_bytes(),
        format!("<< /XObject << /Fm 10 0 R >> /ColorSpace << {spaces} >> >>").as_bytes(),
    )
    .obj(10, &pattern_form(11))
    .obj(11, &cell(b"0 0 5 5 re f 5 5 m 10 10 l S"))
    .bytes()
}

#[test]
fn repeats_through_cell_start_keep_inks_equal_to_run() {
    let gold = String::from_utf8(sep("Gold", "0 0.2 0.8 0.1")).expect("строка");
    let silver = String::from_utf8(sep("Silver", "0 0 0 0.3")).expect("строка");
    let values = form_called(&["1 0 0 0 k", "0 1 0 0 k", "0 0 1 0 k"], "");
    let spots = form_called(
        &[
            "1 0 0 0 k",
            "/G cs 1 scn /G CS 1 SCN",
            "/S cs 1 scn /S CS 1 SCN",
            "/G cs 0.5 scn",
        ],
        &format!("/G {gold} /S {silver}"),
    );
    let c5 = cell(b"0 0 5 5 re f");
    let f0 = form(
        b"/Pattern cs /P scn /Fm Do",
        Some(b"<< /Pattern << /P 12 0 R >> /XObject << /Fm 11 0 R >> >>"),
        b"",
    );
    let t6 = Page::new(
        b"1 0 0 0 k /F0 Do /G cs 1 scn /F0 Do",
        format!("<< /XObject << /F0 10 0 R >> /ColorSpace << /G {gold} >> >>").as_bytes(),
    )
    .obj(10, &f0)
    .obj(11, &pattern_form(13))
    .obj(12, &c5)
    .obj(13, &c5)
    .bytes();
    // `PaintType` 2: один объект узора через два базовых пространства — у состояния
    // рисования цвет один и тот же узор, различает только начало ячейки (цвет `scn`).
    let uncolored = Page::new(
        b"/CSg cs 0.5 /P scn 0 0 10 10 re f /CSc cs 0 0.5 0 0 /P scn 0 0 10 10 re f",
        b"<< /Pattern << /P 11 0 R >> \
          /ColorSpace << /CSg [/Pattern /DeviceGray] /CSc [/Pattern /DeviceCMYK] >> >>",
    )
    .obj(11, &tile(b"0 0 5 5 re f 5 5 m 10 10 l S", 2, "<< >>"))
    .bytes();
    for (name, bytes) in [
        ("values", values),
        ("spots", spots),
        ("t6", t6),
        ("uncolored", uncolored),
    ] {
        repeats_agree(name, &bytes);
    }
}

// ---- Т6: цвет-узор в начале ячейки ----

/// t6 и t6s: страница голубая, F0 ставит P (объект 12) и зовёт Fm; Fm ставит свой `/P` —
/// другой объект (13, t6) или тот же (12, t6s). Ячейка Fm без своего цвета рисует узором
/// F0, его ячейка — голубым.
fn t6(same: bool) -> Vec<u8> {
    let c5 = cell(b"0 0 5 5 re f");
    let f0 = form(
        b"/Pattern cs /P scn /Fm Do",
        Some(b"<< /Pattern << /P 12 0 R >> /XObject << /Fm 11 0 R >> >>"),
        b"",
    );
    Page::new(b"1 0 0 0 k /F0 Do", b"<< /XObject << /F0 10 0 R >> >>")
        .obj(10, &f0)
        .obj(11, &pattern_form(if same { 12 } else { 13 }))
        .obj(12, &c5)
        .obj(13, &c5)
        .bytes()
}

fn nested(sink: &Cells) -> Vec<&Shot> {
    sink.shots.iter().filter(|shot| shot.cells == 2).collect()
}

#[test]
fn inherited_pattern_color_paints_with_its_own_start() {
    for (name, same, count) in [("t6", false, 0), ("t6s", true, 1)] {
        let (outcome, sink) = cells_of(&t6(same), false);
        let inner = nested(&sink);
        assert!(!inner.is_empty(), "{name}: {:?}", sink.shots);
        assert!(
            inner
                .iter()
                .all(|shot| shot.fill == cmyk(1.0, 0.0, 0.0, 0.0)),
            "{name}: {inner:?}"
        );
        assert_eq!(outcome.pattern_nested, count, "{name}");
        assert!(outcome.repairs.is_empty(), "{name}: {:?}", outcome.repairs);
    }
    // Режим gs: вложение того же объекта — цикл по номеру, ячейка пуста, счёт 0.
    let (outcome, sink) = cells_of(&t6(true), true);
    assert!(nested(&sink).is_empty(), "{:?}", sink.shots);
    assert_eq!(outcome.pattern_nested, 0);
    let (outcome, sink) = cells_of(&t6(false), true);
    assert!(!nested(&sink).is_empty());
    assert_eq!(outcome.pattern_nested, 0);
}

/// Узор P поставлен в своей ячейке — прямо, через форму, через ячейку узора Q: цикл,
/// починка, ячейка пуста; предел вложенности не срабатывает.
#[test]
fn pattern_set_in_its_own_cell_is_a_cycle() {
    let res = "<< /Pattern << /P 11 0 R /Q 12 0 R >> /XObject << /Fm 13 0 R >> >>";
    let direct = tile(b"0 0 5 5 re f /Pattern cs /P scn 0 0 5 5 re f", 1, res);
    let through_form = tile(b"0 0 5 5 re f /Fm Do", 1, res);
    let through_q = tile(b"0 0 5 5 re f /Pattern cs /Q scn 0 0 5 5 re f", 1, res);
    let q = tile(b"/Pattern cs /P scn 0 0 5 5 re f", 1, res);
    let fm = form(
        b"/Pattern cs /P scn 0 0 5 5 re f",
        Some(res.as_bytes()),
        b"",
    );
    for (name, p) in [("direct", direct), ("form", through_form), ("q", through_q)] {
        let bytes = Page::new(
            b"1 0 0 0 k /Pattern cs /P scn 0 0 100 100 re f",
            res.as_bytes(),
        )
        .obj(11, &p)
        .obj(12, &q)
        .obj(13, &fm)
        .bytes();
        let (outcome, sink) = cells_of(&bytes, false);
        assert!(
            outcome
                .repairs
                .iter()
                .any(|w| w.text.contains("pattern loop")),
            "{name}: {:?}",
            outcome.repairs
        );
        assert_eq!(outcome.pattern_nested, 0, "{name}");
        let deepest = sink.shots.iter().map(|shot| shot.cells).max();
        assert!(deepest <= Some(2), "{name}: {deepest:?}");
    }
}
