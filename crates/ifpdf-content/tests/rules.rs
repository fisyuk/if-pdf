//! A2: правила исполнения сверх строк таблиц — матрицы F1, объект пути, `/OP`, лишние
//! операнды, ширины и `Trm`, скрытый текст, span, пачки глифов, пропуск повторов в
//! `inks`. Ожидания выведены из входа (стандарт, расчёт), а не сняты с вывода.
mod common;

use common::*;
use ifpdf_content::{
    Clip, Feature, Flow, Interpreter, Operator, Options, Outcome, Paint, PaintKind, Pos, Scope,
    Segment, Sink, Span, StreamRef,
};
use ifpdf_model::ObjId;

/// Снимок события рисования.
#[derive(Clone, Debug)]
struct Shot {
    kind: &'static str,
    segments: Vec<Segment>,
    exact: [f64; 6],
    gs: [f32; 6],
    fill: Vec<f64>,
    fill_set_by: Option<Span>,
    overprint: (bool, bool),
    page_clip: bool,
    glyphs: Vec<(u32, Option<f64>, Option<[f64; 6]>)>,
    spans: Vec<Span>,
}

#[derive(Default)]
struct Grab {
    shots: Vec<Shot>,
    operators: Vec<(Vec<u8>, Span)>,
    depth: usize,
}

impl Sink for Grab {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.operators.push((op.name.to_vec(), op.span));
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        let (kind, segments, glyphs) = match &paint.kind {
            PaintKind::Path { path, .. } => ("path", path.segments.clone(), Vec::new()),
            PaintKind::Text { glyphs, .. } => (
                "text",
                Vec::new(),
                glyphs
                    .iter()
                    .map(|glyph| (glyph.code, glyph.width, glyph.matrix.map(|m| m.exact)))
                    .collect(),
            ),
            PaintKind::Image(_) => ("image", Vec::new(), Vec::new()),
            PaintKind::Shading { .. } => ("shading", Vec::new(), Vec::new()),
        };
        self.shots.push(Shot {
            kind,
            segments,
            exact: state.ctm.exact,
            gs: state.ctm.gs,
            fill: state.fill.components.to_vec(),
            fill_set_by: state.fill.set_by,
            overprint: (state.overprint.fill, state.overprint.stroke),
            page_clip: matches!(&*state.clip, Clip::Page),
            glyphs,
            spans: paint.spans.to_vec(),
        });
        Flow::Continue
    }

    fn enter(&mut self, _scope: &Scope<'_>) -> Flow {
        self.depth += 1;
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.depth -= 1;
    }
}

fn grab_with(bytes: &[u8], options: Options) -> (Outcome, Grab) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, options)
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Grab::default();
    let outcome = interpreter.run(&page, &mut sink).expect("прогон");
    assert_eq!(sink.depth, 0);
    (outcome, sink)
}

fn grab(bytes: &[u8]) -> (Outcome, Grab) {
    grab_with(bytes, Options::default())
}

fn paths(grab: &Grab) -> Vec<&Shot> {
    grab.shots
        .iter()
        .filter(|shot| shot.kind == "path")
        .collect()
}

// ---- F1: пара матриц ----

/// 3 000 раз `cm` со сдвигом 1/3: цепочка f32 gs отстаёт от точной суммы, прямой сдвиг
/// 1 000 у обеих равен 1 000 (бриф S1-12, F1).
#[test]
fn f1_gs_chain_drifts_exact_does_not() {
    let mut content = "1 0 0 1 0.3333333333333333 0 cm\n".repeat(3000);
    content.push_str("0 0 1 1 re f");
    let (_, sink) = grab(&Page::new(content.as_bytes(), b"<<>>").bytes());
    let shot = paths(&sink)[0];
    assert!(shot.gs[4] < 1000.0, "gs e = {}", shot.gs[4]);
    assert!(
        shot.exact[4] >= 1000.0 - 1e-9,
        "точная e = {}",
        shot.exact[4]
    );
    let (_, direct) = grab(&Page::new(b"1 0 0 1 1000 0 cm 0 0 1 1 re f", b"<<>>").bytes());
    let shot = paths(&direct)[0];
    assert_eq!(shot.gs[4], 1000.0);
    assert_eq!(shot.exact[4], 1000.0);
}

/// `Options::device` 600 dpi и 10 000 раз сдвиг 0.1: у gs `e` в [8333, 8334).
#[test]
fn f1_device_600_dpi_column_8333() {
    let scale = 600.0 / 72.0;
    let options = Options {
        device: [scale, 0.0, 0.0, scale, 0.0, 0.0],
        ..Options::default()
    };
    let mut content = "1 0 0 1 0.1 0 cm\n".repeat(10_000);
    content.push_str("0 0 1 1 re f");
    let (_, sink) = grab_with(&Page::new(content.as_bytes(), b"<<>>").bytes(), options);
    let e = paths(&sink)[0].gs[4];
    assert!((8333.0..8334.0).contains(&e), "gs e = {e}");
}

// ---- объект пути ----

/// `v`, `y` — кривые с повтором точки (§8.5.2.1, табл. 59); `re` — один сегмент.
#[test]
fn v_y_re_segments() {
    let (_, sink) =
        grab(&Page::new(b"10 10 m 20 20 30 30 v 40 40 50 50 y 0 0 5 5 re f", b"<<>>").bytes());
    assert_eq!(
        paths(&sink)[0].segments,
        vec![
            Segment::Move(10.0, 10.0),
            Segment::Curve(10.0, 10.0, 20.0, 20.0, 30.0, 30.0),
            Segment::Curve(40.0, 40.0, 50.0, 50.0, 50.0, 50.0),
            Segment::Rect(0.0, 0.0, 5.0, 5.0),
        ]
    );
}

/// `q`/`Q` путь не сохраняют: путь цел после `Q` (M4).
#[test]
fn path_survives_q_and_restore() {
    let (outcome, sink) = grab(&Page::new(b"10 10 m 50 10 l q Q 50 50 l f", b"<<>>").bytes());
    assert_eq!(
        paths(&sink)[0].segments,
        vec![
            Segment::Move(10.0, 10.0),
            Segment::Line(50.0, 10.0),
            Segment::Line(50.0, 50.0)
        ]
    );
    assert!(has(&outcome, "pdf.content", "q inside path construction"));
}

/// Путь — в пользовательских координатах, CTM и цвет — на момент рисования (M2).
#[test]
fn path_takes_ctm_and_color_at_paint() {
    let (_, sink) = grab(
        &Page::new(
            b"10 10 m 50 10 l 2 0 0 2 0 0 cm 1 0 0 0 k 50 50 l f",
            b"<<>>",
        )
        .bytes(),
    );
    let shot = paths(&sink)[0];
    assert_eq!(shot.exact, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
    assert_eq!(shot.fill, vec![1.0, 0.0, 0.0, 0.0]);
    assert_eq!(shot.segments.first(), Some(&Segment::Move(10.0, 10.0)));
}

/// Обтравка `W` действует после рисования (§8.5.4): само рисование — со старой.
#[test]
fn clip_applies_after_paint() {
    let (_, sink) = grab(&Page::new(b"0 0 50 50 re W f 0 0 1 1 re f", b"<<>>").bytes());
    let shots = paths(&sink);
    assert!(shots[0].page_clip, "рисование с W — ещё без обтравки");
    assert!(!shots[1].page_clip, "следующее — с обтравкой");
}

/// Текстовая обтравка без глифов не обтравливает (ISO 32000-1 §9.3.6: «no clipping
/// shall occur»; gs обтравливает всё — замер C1, решение Ильи 2026-11-29 «стандарт
/// сильнее gs»): следующее рисование — с обтравкой страницы, без чтения по gs.
#[test]
fn empty_text_clip_does_not_clip() {
    let (outcome, sink) = grab(&Page::new(b"BT 7 Tr ET 0 0 100 100 re f", b"<<>>").bytes());
    assert!(paths(&sink)[0].page_clip);
    assert!(!has(
        &outcome,
        "pdf.gs_reading",
        "text clipping without glyphs"
    ));
}

/// Текстовая обтравка больше одного куска (65 536 глифов): узел несёт все глифы по
/// порядку.
#[test]
fn text_clip_keeps_all_glyphs_in_order() {
    let mut content = b"BT /F 1 Tf 7 Tr (".to_vec();
    for _ in 0..35_000 {
        content.extend_from_slice(b"AB");
    }
    content.extend_from_slice(b") Tj ET 0 0 1 1 re f");
    let page = Page::new(&content, HIDDEN_RES).obj(30, DESCRIPTOR);
    let doc = open(&page.bytes());
    let interpreter = Interpreter::new(&doc, Options::default()).expect("и").value;
    let page = doc.page(1).expect("страница").expect("страница");
    struct ClipSink(Vec<u32>);
    impl Sink for ClipSink {
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let (PaintKind::Path { .. }, Clip::Text { glyphs, .. }) =
                (&paint.kind, &*paint.state.clip)
            {
                self.0 = glyphs.iter().map(|(_, glyph)| glyph.code).collect();
            }
            Flow::Continue
        }
    }
    let mut sink = ClipSink(Vec::new());
    interpreter.run(&page, &mut sink).expect("прогон");
    assert_eq!(sink.0.len(), 70_000);
    assert!(
        sink.0
            .iter()
            .enumerate()
            .all(|(index, &code)| code == if index % 2 == 0 { 65 } else { 66 })
    );
}

// ---- ExtGState, операнды ----

/// `/OP true` без `/op` задаёт и `op` (замер Г1: голубой под заливкой сохранён); ключ
/// `/op` с неверным значением это отменяет: `/OP true /op 5` = `/OP true /op false`
/// (`research/22` §16.1, замер на странице без прежнего оверпринта).
#[test]
fn op_without_lowercase_sets_both() {
    let resources =
        b"<</ExtGState <</A <</OP true>> /B <</OP true /op false>> /C <</OP true /op 5>>>>>>";
    let (_, sink) = grab(&Page::new(b"/A gs 0 0 1 1 re f /B gs 0 0 1 1 re f", resources).bytes());
    let shots = paths(&sink);
    assert_eq!(shots[0].overprint, (true, true));
    assert_eq!(shots[1].overprint, (false, true));
    let alone = |content: &[u8]| {
        let (outcome, sink) = grab(&Page::new(content, resources).bytes());
        (paths(&sink)[0].overprint, outcome)
    };
    let (bad, outcome) = alone(b"/C gs 0 0 1 1 re f");
    assert_eq!(bad, alone(b"/B gs 0 0 1 1 re f").0);
    // Неверный `op` останавливает разбор (Г).
    assert!(has(&outcome, "pdf.gs_repair", "/op ExtGState"));
}

/// Лишние операнды: берутся последние N (замер: `0.5 0.2 0.4 0.6 0.8 k` = `0.2 0.4 0.6
/// 0.8 k`).
#[test]
fn excess_operands_take_the_last() {
    let (outcome, sink) =
        grab(&Page::new(b"0.5 0.2 0.4 0.6 0.8 k 99 10 10 20 20 re f", b"<<>>").bytes());
    let shot = paths(&sink)[0];
    // Компоненты — по чтению gs (бриф S1-14, Р15): у коротких дробей это `f32`.
    assert_eq!(shot.fill, [0.2f32, 0.4, 0.6, 0.8].map(f64::from).to_vec());
    assert_eq!(shot.segments, vec![Segment::Rect(10.0, 10.0, 20.0, 20.0)]);
    assert!(has(&outcome, "pdf.content", "extra operands for k"));
    assert!(has(&outcome, "pdf.content", "extra operands for re"));
}

// ---- текст ----

fn text_shots(grab: &Grab) -> Vec<(u32, Option<f64>, Option<[f64; 6]>)> {
    grab.shots
        .iter()
        .filter(|shot| shot.kind == "text")
        .flat_map(|shot| shot.glyphs.clone())
        .collect()
}

const SIMPLE: &[u8] = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 65 /LastChar 66 /Widths [500 600] /FontDescriptor 30 0 R>>>>>>";
const DESCRIPTOR: &[u8] =
    b"<</Type /FontDescriptor /FontName /X /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /MissingWidth 250>>";

/// Простой шрифт: ширина — `/Widths`/1000, вне диапазона — `/MissingWidth`; `Trm` =
/// [Tfs·Th 0 0 Tfs 0 Trise] × Tm × CTM, сдвиг — (w0·Tfs + Tc + Tw)·Th (§9.4.4).
#[test]
fn simple_font_widths_and_trm() {
    let page = Page::new(
        b"BT /F 10 Tf 2 0 0 2 100 200 Tm 1 Tc 50 Tz (AB C) Tj ET",
        SIMPLE,
    )
    .obj(30, DESCRIPTOR);
    let (_, sink) = grab(&page.bytes());
    let glyphs = text_shots(&sink);
    let widths: Vec<_> = glyphs.iter().map(|glyph| glyph.1).collect();
    assert_eq!(widths, vec![Some(0.5), Some(0.6), Some(0.25), Some(0.25)]);
    // Th = 0.5: Trm = [5 0 0 10 0 0] × [2 0 0 2 100 200] = [10 0 0 20 100 200].
    assert_eq!(glyphs[0].2, Some([10.0, 0.0, 0.0, 20.0, 100.0, 200.0]));
    // Сдвиг в пространстве текста: (0.5·10 + 1)·0.5 = 3; × Tm (масштаб 2) — 6.
    let e1 = glyphs[1].2.expect("позиция")[4];
    assert!((e1 - 106.0).abs() < 1e-9, "{e1}");
    // Пробел однобайтового кода 32 получает Tw (0 здесь); C — (0.6·10 + 1)·0.5·2 = 7.
    let e2 = glyphs[2].2.expect("позиция")[4];
    assert!((e2 - 113.0).abs() < 1e-9, "{e2}");
}

/// Type 3: ширина — `/Widths` × `FontMatrix[0]` (§9.6.5).
#[test]
fn type3_width_uses_font_matrix() {
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.002 0 0 0.002 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [700] /Resources <<>>>>";
    let page = Page::new(b"0 g BT /T 10 Tf (AA) Tj ET", b"<</Font <</T 14 0 R>>>>")
        .obj(14, font)
        .obj(15, &stream(b"", b"700 0 d0 0 0 500 500 re f"));
    let (_, sink) = grab(&page.bytes());
    let glyphs = text_shots(&sink);
    let width = glyphs[0].1.expect("ширина");
    assert!((width - 1.4).abs() < 1e-12, "{width}");
    let e = glyphs[1].2.expect("позиция")[4];
    assert!((e - 14.0).abs() < 1e-9, "{e}");
}

/// `Identity-H`: двухбайтовые коды, ширины по `/W` и `/DW` (§9.7.4.3).
#[test]
fn identity_h_widths_from_w() {
    let font = b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /FontDescriptor 30 0 R /DW 1000 /W [1 [700] 5 7 300]>>]>>";
    let page = Page::new(
        b"BT /F 10 Tf <000100020006> Tj ET",
        b"<</Font <</F 14 0 R>>>>",
    )
    .obj(14, font)
    .obj(30, DESCRIPTOR);
    let (_, sink) = grab(&page.bytes());
    let glyphs = text_shots(&sink);
    let codes: Vec<_> = glyphs.iter().map(|glyph| (glyph.0, glyph.1)).collect();
    assert_eq!(codes, vec![(1, Some(0.7)), (2, Some(1.0)), (6, Some(0.3))]);
}

/// Нет `/Widths` у Type1 и неизвестная CMap (бриф S1-41, Р5): ширина `None`, позиция
/// после первого глифа неизвестна, признак R8; у CMap — и отказ «gs рисует, мы нет».
/// Известная CMap — `/W` по CID (Р3).
#[test]
fn unknown_widths_are_none_with_r8_feature() {
    let type1 = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>";
    let (outcome, sink) = grab(&Page::new(b"BT /F 10 Tf (AB) Tj ET", type1).bytes());
    let glyphs = text_shots(&sink);
    assert_eq!(glyphs[0].1, None);
    assert!(glyphs[0].2.is_some(), "первый глиф — на известной позиции");
    assert_eq!(
        glyphs[1].2, None,
        "после глифа без ширины позиция неизвестна"
    );
    assert!(outcome.features.contains(&Feature::FontProgramMetrics));

    let type0 = |cmap: &str| {
        format!(
            "<</Font <</F <</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /{cmap} \
             /DescendantFonts [<</Type /Font /Subtype /CIDFontType0 /BaseFont /X /CIDSystemInfo \
             <</Registry (Adobe) /Ordering (Japan1) /Supplement 6>> /W [34 [700]]>>]>>>>>>"
        )
    };
    let unknown = type0("UniAKR-UTF16-H");
    let (outcome, sink) =
        grab(&Page::new(b"BT /F 10 Tf <00410042> Tj ET", unknown.as_bytes()).bytes());
    let glyphs = text_shots(&sink);
    assert!(glyphs.iter().all(|glyph| glyph.1.is_none()), "{glyphs:?}");
    assert!(outcome.features.contains(&Feature::FontProgramMetrics));
    // Отказ по CMap виден переписи (ревью диффа посадки 2, М3): «gs рисует, мы нет», как
    // отказ шрифта рендера (Р5; там же, п. 6), не «готово».
    assert!(outcome.features.contains(&Feature::TextType0CMapRefused));
    assert_eq!(Feature::TextType0CMapRefused.task(), "gs draws, we do not");

    // UniJIS-UCS2-H: U+0041 → CID 34, U+0042 → CID 35.
    let known = type0("UniJIS-UCS2-H");
    let (outcome, sink) =
        grab(&Page::new(b"BT /F 10 Tf <00410042> Tj ET", known.as_bytes()).bytes());
    let glyphs = text_shots(&sink);
    let got: Vec<_> = glyphs.iter().map(|g| (g.0, g.1)).collect();
    assert_eq!(got, [(34, Some(0.7)), (35, Some(1.0))]);
    assert!(!outcome.features.contains(&Feature::FontProgramMetrics));
    assert!(outcome.features.contains(&Feature::TextType0Predefined));
    assert!(!outcome.features.contains(&Feature::TextType0CMapRefused));
}

const HIDDEN_RES: &[u8] = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 65 /LastChar 65 /Widths [500] /FontDescriptor 30 0 R>>>> /Properties <</oc1 20 0 R>>>>";

fn hidden_page(content: &[u8]) -> Vec<u8> {
    Page::new(content, HIDDEN_RES)
        .obj(30, DESCRIPTOR)
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
        .bytes()
}

/// Скрытый показ сдвигает позицию (ISO 32000-1 §8.11.3.1; gs — нет, замер О1 S1-12;
/// стандарт сильнее gs — ревью диффа S1-18 шага 4, Н2): ширина 500 при 10 pt — 5.
/// Скрытый `Td` действует.
#[test]
fn hidden_text_moves_position_td_applies() {
    let (_, sink) = grab(&hidden_page(
        b"BT /F 10 Tf 10 10 Td /OC /oc1 BDC (A) Tj EMC (A) Tj ET",
    ));
    let glyphs = text_shots(&sink);
    let visible = glyphs.last().expect("видимый глиф").2.expect("позиция");
    assert_eq!(visible[4], 15.0, "скрытый Tj сдвинул");
    let (_, sink) = grab(&hidden_page(
        b"BT /F 10 Tf 10 10 Td /OC /oc1 BDC 30 30 Td EMC (A) Tj ET",
    ));
    let visible = text_shots(&sink)[0].2.expect("позиция");
    assert_eq!(
        (visible[4], visible[5]),
        (40.0, 40.0),
        "скрытый Td действует"
    );
}

/// Пачка глифов — не больше 65 536 (бриф S1-12, п. 2).
#[test]
fn text_batches_are_bounded() {
    let mut content = b"BT /F 1 Tf (".to_vec();
    content.extend(std::iter::repeat_n(b'A', 100_000));
    content.extend_from_slice(b") Tj ET");
    let (outcome, sink) = grab(&Page::new(&content, HIDDEN_RES).obj(30, DESCRIPTOR).bytes());
    let sizes: Vec<_> = sink
        .shots
        .iter()
        .filter(|shot| shot.kind == "text")
        .map(|shot| shot.glyphs.len())
        .collect();
    assert_eq!(sizes, vec![65_536, 100_000 - 65_536]);
    assert_eq!(outcome.spent.glyphs, 100_000);
}

// ---- span ----

fn part(index: u32, offset: u64) -> Pos {
    Pos {
        stream: StreamRef::Contents {
            part: index,
            id: ObjId::new(40 + index, 0),
        },
        offset,
    }
}

/// Операнды начались в предыдущей части `/Contents`: span оператора — от первого операнда.
#[test]
fn span_starts_in_previous_part() {
    let page = Page::parts(&[b"1 0 0 0 k 10 10", b"20 20 re f"], b"<<>>");
    let (_, sink) = grab(&page.bytes());
    let (_, span) = sink
        .operators
        .iter()
        .find(|(name, _)| name == b"re")
        .expect("re");
    assert_eq!(span.from, part(0, 10));
    assert_eq!(span.to, part(1, 8));
}

/// `BI…EI` — один span от `BI` до конца `EI`.
#[test]
fn inline_image_span_covers_bi_to_ei() {
    let content: &[u8] = b"q 1 0 0 1 0 0 cm BI /W 2 /H 2 /BPC 8 /CS /G ID \x00\x80\xc0\xff EI Q";
    let (_, sink) = grab(&Page::new(content, b"<<>>").bytes());
    let (_, span) = sink
        .operators
        .iter()
        .find(|(name, _)| name == b"BI")
        .expect("BI");
    let bi = content.windows(2).position(|w| w == b"BI").expect("BI") as u64;
    let ei = content.windows(2).position(|w| w == b"EI").expect("EI") as u64 + 2;
    assert_eq!((span.from.offset, span.to.offset), (bi, ei));
}

/// Span пути — операторы построения и рисования, без операторов состояния между ними.
#[test]
fn path_spans_skip_state_operators() {
    let content: &[u8] = b"10 10 m 1 0 0 0 k 50 50 l f";
    let (_, sink) = grab(&Page::new(content, b"<<>>").bytes());
    let spans: Vec<_> = paths(&sink)[0]
        .spans
        .iter()
        .map(|span| (span.from.offset, span.to.offset))
        .collect();
    assert_eq!(spans, vec![(0, 7), (18, 25), (26, 27)]);
}

/// `set_by` цвета — span установщика `scn`.
#[test]
fn color_set_by_points_to_setter() {
    let resources = [
        b"<</ColorSpace <</CSA ".as_slice(),
        &sep("SpotA", "0 1 0 0"),
        b">>>>",
    ]
    .concat();
    let content: &[u8] = b"/CSA cs 0.5 scn 10 10 20 20 re f";
    let (_, sink) = grab(&Page::new(content, &resources).bytes());
    let span = paths(&sink)[0].fill_set_by.expect("set_by");
    assert_eq!((span.from.offset, span.to.offset), (8, 15));
}

// ---- inks ----

/// `inks` пропускает повтор области с тем же входом: форма, вызванная дважды, исполняется
/// один раз; `run` — дважды.
#[test]
fn inks_skips_repeated_scope() {
    let form_body = b"0 g 0 0 1 1 re f 0 0 1 1 re f";
    let page = Page::new(b"/F Do /F Do", b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(form_body, Some(b"<<>>"), b""));
    let bytes = page.bytes();
    let (run, _) = grab(&bytes);
    let skipped = inks(&bytes).expect("inks");
    let form_operators = 5;
    assert_eq!(run.spent.operators, 2 + 2 * form_operators);
    assert_eq!(skipped.spent.operators, 2 + form_operators);
    assert_eq!(skipped.inks, run.inks);
}

// ---- Прозрачность: Р3 брифа S1-20 ----

/// Снимок для Р3: состояние прозрачности в рисовании и поля областей.
#[derive(Default)]
struct Glass {
    /// (ca, CA, режим, маска есть, толщина линии) каждого рисования.
    paints: Vec<(f64, f64, Vec<u8>, bool, f64)>,
    /// Вызывающий формы: (ca, CA, режим, маска есть, op).
    callers: Vec<(f64, f64, Vec<u8>, bool, bool)>,
    /// Группы форм и страницы: (`/S /Transparency`, `/CS` есть, `/ColorSpace` есть).
    groups: Vec<(bool, bool, bool)>,
    /// Маски: (обтравка вызывающего — вся страница, группа: `/S /Transparency`).
    masks: Vec<(bool, Option<bool>)>,
    /// Глубина групп масок: их рисование не снимается.
    in_mask: usize,
    /// (`AIS`, `TK`) каждого рисования.
    shapes: Vec<(bool, bool)>,
}

fn blend_name(blend: &ifpdf_model::Object) -> Vec<u8> {
    match blend {
        ifpdf_model::Object::Name(name) => name.as_bytes().to_vec(),
        other => format!("{other:?}").into_bytes(),
    }
}

impl Sink for Glass {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.in_mask > 0 {
            return Flow::Continue;
        }
        let state = paint.state;
        self.shapes
            .push((state.alpha.is_shape, state.text_knockout));
        self.paints.push((
            state.alpha.fill,
            state.alpha.stroke,
            blend_name(&state.blend),
            state.soft_mask.is_some(),
            state.line.width,
        ));
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let group = |group: Option<&ifpdf_content::Group>| {
            group.map(|g| (g.transparency, g.space.is_some(), g.color_space.is_some()))
        };
        match scope {
            Scope::Page { group: g } => self.groups.extend(group(*g)),
            Scope::Form {
                group: g, caller, ..
            } => {
                self.groups.extend(group(*g));
                self.callers.push((
                    caller.alpha.fill,
                    caller.alpha.stroke,
                    blend_name(&caller.blend),
                    caller.soft_mask.is_some(),
                    caller.overprint.fill,
                ));
            }
            Scope::SoftMask { clip, group, .. } => {
                self.in_mask += 1;
                self.masks.push((
                    matches!(&***clip, Clip::Page),
                    group.map(|g| g.transparency),
                ));
            }
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::SoftMask { .. }) {
            self.in_mask -= 1;
        }
    }
}

fn glass(bytes: &[u8]) -> (Outcome, Glass) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Glass::default();
    let outcome = interpreter.run(&page, &mut sink).expect("прогон");
    (outcome, sink)
}

const MASK_FORM: &[u8] = b"<</SMask <</S /Luminosity /G 18 0 R>>>>";

fn mask_group() -> Vec<u8> {
    stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency /CS /DeviceGray>> /Resources <<>>",
        b"0.5 g 0 0 100 100 re f",
    )
}

/// Форма с группой прозрачности: внутри `ca`, `CA` — 1, Normal, маски нет (§11.6.6);
/// вызывающий — в `Scope::Form`. Форма с `/Group /S /Foo` и без группы наследует
/// состояние по стандарту; у первой — признак `group_subtype` (Р3 п. 2).
#[test]
fn form_group_resets_transparency_state() {
    let page = |group: &[u8]| {
        Page::new(
            b"/E gs /F Do",
            &[
                b"<</ExtGState <</E <</ca 0.5 /CA 0.25 /BM /Multiply /op true /SMask <</S /Luminosity /G 18 0 R>>>>>> /XObject <</F 10 0 R>>>>".as_slice(),
            ]
            .concat(),
        )
        .obj(10, &form(b"0 0 0 1 k 0 0 50 50 re f", Some(b"<<>>"), group))
        .obj(18, &mask_group())
        .bytes()
    };
    let caller = (0.5, 0.25, b"Multiply".to_vec(), true, true);
    let (outcome, sink) = glass(&page(b" /Group <</S /Transparency>>"));
    assert_eq!(sink.callers, vec![caller.clone()]);
    assert_eq!(
        sink.paints,
        vec![(1.0, 1.0, b"Normal".to_vec(), false, 1.0)]
    );
    assert_eq!(sink.groups, vec![(true, false, false)]);
    assert!(outcome.features.contains(&Feature::FormGroup));
    assert!(!outcome.features.contains(&Feature::GroupSubtype));
    for (group, subtype) in [(b" /Group <</S /Foo>>".as_slice(), true), (b"", false)] {
        let (outcome, sink) = glass(&page(group));
        assert_eq!(sink.callers, vec![caller.clone()]);
        assert_eq!(
            sink.paints,
            vec![(caller.0, caller.1, caller.2.clone(), true, 1.0)]
        );
        assert!(!outcome.features.contains(&Feature::FormGroup));
        assert_eq!(outcome.features.contains(&Feature::GroupSubtype), subtype);
    }
}

/// `Scope::SoftMask`: обтравка вызывающего на момент `gs` и `/Group` формы маски (Р3
/// п. 3); группы страницы и маски — любой словарь, `/ColorSpace` — отдельно (п. 1).
#[test]
fn mask_scope_and_group_dictionaries() {
    let bytes = |content: &[u8], group: &[u8], page_group: &[u8]| {
        Page::new(
            content,
            &[b"<</ExtGState <</E ", MASK_FORM, b">>>>"].concat(),
        )
        .obj(
            18,
            &stream(
                &[
                    b"/Type /XObject /Subtype /Form /BBox [0 0 100 100]".as_slice(),
                    group,
                    b" /Resources <<>>",
                ]
                .concat(),
                b"0.5 g 0 0 100 100 re f",
            ),
        )
        .page_extra(page_group)
        .bytes()
    };
    let (_, sink) = glass(&bytes(
        b"10 10 50 50 re W n /E gs",
        b" /Group <</S /Transparency /CS /DeviceGray>>",
        b" /Group <</S /Transparency /ColorSpace /DeviceRGB>>",
    ));
    assert_eq!(sink.masks, vec![(false, Some(true))]);
    assert_eq!(sink.groups, vec![(true, false, true)]);
    let (outcome, sink) = glass(&bytes(
        b"/E gs",
        b" /Group <</S /Foo>>",
        b" /Group <</CS /DeviceRGB>>",
    ));
    assert_eq!(sink.masks, vec![(true, Some(false))]);
    assert_eq!(sink.groups, vec![(false, true, false)]);
    assert!(!outcome.features.contains(&Feature::PageGroup));
    let (_, sink) = glass(&bytes(b"/E gs", b"", b""));
    assert_eq!(sink.masks, vec![(true, None)]);
}

/// ExtGState в порядке разбора gs: на неверном ключе разбор останавливается, ключи
/// раньше него по порядку gs действуют, он и позже — нет, порядок записи не важен;
/// неизвестный `/BM` — так же (Р3 п. 5).
#[test]
fn extgstate_stops_at_bad_key_in_gs_order() {
    let paint = |keys: &str| {
        let resources = format!("<</ExtGState <</A <</ca 0.3 /BM /Screen>> /E <<{keys}>>>>>>");
        let (outcome, sink) = glass(
            &Page::new(
                b"/A gs /E gs 0 0 0 1 k 0 0 50 50 re f",
                resources.as_bytes(),
            )
            .bytes(),
        );
        let (ca, stroke, blend, _, width) = sink.paints[0].clone();
        (
            ca,
            stroke,
            String::from_utf8(blend).expect("имя"),
            width,
            !outcome.repairs.is_empty(),
        )
    };
    // Неизвестный `/BM` гасит и `AIS`, `TK` (`research/22` §16).
    let (_, sink) = glass(
        &Page::new(
            b"/E gs 0 0 0 1 k 0 0 50 50 re f",
            b"<</ExtGState <</E <</TK false /AIS true /BM /Foo>>>>>>",
        )
        .bytes(),
    );
    assert_eq!(sink.shapes, vec![(false, true)]);
    // Порядок записи не важен.
    for keys in [
        "/LW 7 /BM /Foo /ca 0.5 /CA 0.5",
        "/CA 0.5 /ca 0.5 /BM /Foo /LW 7",
    ] {
        assert_eq!(paint(keys), (0.3, 1.0, "Screen".into(), 7.0, true));
    }
    // /SA неверный гасит /BM, /CA, /ca, но не /LW; /CA неверный — /ca, но не /BM.
    assert_eq!(
        paint("/SA 1 /LW 7 /BM /Multiply /ca 0.5"),
        (0.3, 1.0, "Screen".into(), 7.0, true)
    );
    assert_eq!(
        paint("/CA /x /BM /Multiply /ca 0.5"),
        (0.3, 1.0, "Multiply".into(), 1.0, true)
    );
    // Вне [0, 1] — зажим с замечанием, разбор идёт дальше.
    assert_eq!(
        paint("/ca 1.5 /CA -1"),
        (1.0, 0.0, "Screen".into(), 1.0, true)
    );
    // Без ошибок — всё действует.
    assert_eq!(
        paint("/LW 7 /BM /Multiply /ca 0.5 /CA 0.5"),
        (0.5, 0.5, "Multiply".into(), 7.0, false)
    );
}

/// `/SMask` именем найденного ресурса и не именем, не словарём — ключ пропущен, маска
/// прежняя (класс 2); имя без ресурса — остановка разбора (Г).
#[test]
fn soft_mask_by_name_keeps_mask() {
    let run = |second: &str| {
        let resources = format!(
            "<</ExtGState <</M {} /E <<{second} /ca 0.5>>>>>>",
            String::from_utf8_lossy(MASK_FORM)
        );
        let (outcome, sink) = glass(
            &Page::new(
                b"/M gs /E gs 0 0 0 1 k 0 0 50 50 re f",
                resources.as_bytes(),
            )
            .obj(18, &mask_group())
            .bytes(),
        );
        let (ca, _, _, mask, _) = sink.paints[0].clone();
        (ca, mask, codes(&outcome))
    };
    assert_eq!(run("/SMask /M"), (0.5, true, vec!["pdf.content"]));
    assert_eq!(run("/SMask 5"), (0.5, true, vec!["pdf.content"]));
    assert_eq!(run("/SMask /Nope"), (1.0, true, vec!["pdf.gs_repair"]));
    assert_eq!(run("/SMask /None"), (0.5, false, Vec::<&str>::new()));
    // Словарь при разборе не проверяется, разбор идёт дальше: `/S` неизвестный — маска
    // (Luminosity), без `/G` — маски нет, прежняя снята; оба — Г.
    assert_eq!(
        run("/SMask <</S /Foo /G 18 0 R>>"),
        (0.5, true, vec!["pdf.gs_repair"])
    );
    assert_eq!(
        run("/SMask <</S /Luminosity>>"),
        (0.5, false, vec!["pdf.gs_repair"])
    );
}

/// Признаки Р3 п. 8 и `group_space`: из входа.
#[test]
fn transparency_features() {
    let features = |bytes: Vec<u8>| glass(&bytes).0.features;
    let ext = |keys: &str| format!("<</ExtGState <</E <<{keys}>>>>>>");
    let fill: &[u8] = b"/E gs 0 0 0 1 k 0 0 50 50 re f";
    assert!(
        features(Page::new(fill, ext("/BM /SoftLight").as_bytes()).bytes())
            .contains(&Feature::SoftLight)
    );
    assert!(
        features(Page::new(fill, ext("/BM [/Foo /SoftLight]").as_bytes()).bytes())
            .contains(&Feature::SoftLight)
    );
    // Массив — первое известное имя (Р3 п. 5).
    assert!(
        features(Page::new(fill, ext("/BM [/Foo /Multiply]").as_bytes()).bytes())
            .contains(&Feature::BlendMode)
    );
    assert!(
        !features(Page::new(fill, ext("/BM [/Foo]").as_bytes()).bytes())
            .contains(&Feature::BlendMode)
    );
    // Изображение с /SMask: при маске состояния — признак, без маски — нет.
    let image = |content: &[u8]| {
        Page::new(
            content,
            &[b"<</ExtGState <</E ", MASK_FORM, b">> /XObject <</Im 11 0 R>>>>"].concat(),
        )
        .obj(18, &mask_group())
        .obj(
            11,
            &stream(
                b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 12 0 R",
                b"\x00",
            ),
        )
        .obj(
            12,
            &stream(
                b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x80",
            ),
        )
        .bytes()
    };
    assert!(features(image(b"/E gs /Im Do")).contains(&Feature::ImageSmaskInMask));
    assert!(!features(image(b"/Im Do")).contains(&Feature::ImageSmaskInMask));
    // Пространство группы без модели: изолированная группа формы и группа страницы.
    let group = |form_group: &[u8], page_group: &[u8]| {
        features(
            Page::new(b"/F Do", b"<</XObject <</F 10 0 R>>>>")
                .obj(10, &form(b"0 g 0 0 1 1 re f", Some(b"<<>>"), form_group))
                .page_extra(page_group)
                .bytes(),
        )
        .contains(&Feature::GroupSpace)
    };
    let cal = b"[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]";
    let with = |prefix: &[u8], space: &[u8]| [prefix, space, b">>"].concat();
    assert!(group(
        &with(b" /Group <</S /Transparency /I true /CS ", cal),
        b""
    ));
    assert!(!group(&with(b" /Group <</S /Transparency /CS ", cal), b""));
    assert!(!group(
        b" /Group <</S /Transparency /I true /CS /DeviceRGB>>",
        b""
    ));
    assert!(group(
        b"",
        &with(
            b" /Group <</S /Transparency /CS ",
            b"[/Lab <</WhitePoint [0.9505 1 1.089]>>]"
        )
    ));
    assert!(group(
        b"",
        &with(b" /Group <</S /Transparency /ColorSpace ", cal)
    ));
    assert!(!group(b"", b" /Group <</S /Transparency /CS /DeviceRGB>>"));
}

/// `inks` исполняет группы масок: их признаки — в переписи, как у `run` (Р3 п. 7).
/// Группа маски рисуется в состоянии, снятом при `gs` (шаг 6, `research/27` §18.3 п. 6):
/// повтор с тем же состоянием `inks` пропускает, с другим цветом вызывающего — нет.
#[test]
fn inks_reads_mask_groups() {
    let page = |content: &[u8]| {
        Page::new(
            content,
            &[b"<</ExtGState <</E ", MASK_FORM, b">>>>"].concat(),
        )
        .obj(
            18,
            &stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency>> /Resources <</Shading <</S 19 0 R>>>>",
                b"/S sh",
            ),
        )
        .obj(
            19,
            b"<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>",
        )
        .bytes()
    };
    let same = page(b"0 0 0 1 k /E gs 0 0 50 50 re f /E gs");
    let (run, _) = glass(&same);
    let fast = inks(&same).expect("inks");
    assert!(run.features.contains(&Feature::ShadingAxial));
    assert_eq!(fast.features, run.features);
    // Повтор группы маски с тем же входом `inks` пропускает.
    assert!(fast.spent.operators < run.spent.operators);
    // Цвет вызывающего сменился (DeviceGray → DeviceCMYK): вход группы другой.
    let other = page(b"/E gs 0 0 0 1 k 0 0 50 50 re f /E gs");
    let (run, _) = glass(&other);
    let fast = inks(&other).expect("inks");
    assert_eq!(fast.features, run.features);
    assert_eq!(fast.spent.operators, run.spent.operators);
}

/// Виды без модели S1-20 — задача «R10+», признаки компоновщика — «R10» (бриф Р13,
/// шаг 4: `missing()` знает «R10+ (S1-20)»). В части 1 те же виды временно стояли у
/// задачи R10 (промежуточное ревью диффа S1-20, п. 1). `image_smask_in_mask` — «R10» с
/// шага 5а (рисуется по стандарту); `soft_light` — «R10» с посадки 1 S1-49.
#[test]
fn transparency_features_tasks() {
    for feature in [Feature::GroupSubtype, Feature::GroupSpace] {
        assert_eq!(feature.task(), "R10+", "{}", feature.name());
    }
    for feature in [
        Feature::FormGroup,
        Feature::PageGroup,
        Feature::GsCompositor,
        Feature::ImageSmaskInMask,
        Feature::SoftLight,
    ] {
        assert_eq!(feature.task(), "R10", "{}", feature.name());
    }
}

/// Ключи после места остановки разбора gs не читает: их замечаний и загрузки `/Font`
/// нет — итог тот же, что у словаря без них, при любом порядке записи; шрифт, не
/// загруженный до остановки, сам останавливает разбор на `/Font`, со своим текстом
/// (`research/22` §16.1–§16.2; промежуточное ревью диффа S1-20, п. 5).
#[test]
fn extgstate_keys_after_stop_are_silent() {
    let run = |keys: &str| {
        let resources = format!(
            "<</ExtGState <</M {} /E <<{keys}>>>>>>",
            String::from_utf8_lossy(MASK_FORM)
        );
        glass(
            &Page::new(b"/E gs 0 0 0 1 k 0 0 50 50 re f", resources.as_bytes())
                .obj(18, &mask_group())
                .bytes(),
        )
    };
    let said = |keys: &str| {
        let (outcome, sink) = run(keys);
        let notes: Vec<(&str, String)> = outcome
            .warnings
            .iter()
            .chain(&outcome.repairs)
            .map(|warning| (warning.code, warning.text.clone()))
            .collect();
        (notes, sink.paints[0].0)
    };
    let font = "/Font [<</Type /Font>> 12]";
    for (stop, after) in [
        ("/BM /Foo", "/SMask /M"),
        ("/BM /Foo", "/ca 2"),
        ("/LW /Foo", font),
    ] {
        assert_eq!(
            said(&format!("{stop} {after}")),
            said(stop),
            "{stop} {after}"
        );
        assert_eq!(
            said(&format!("{after} {stop}")),
            said(stop),
            "{after} {stop}"
        );
    }
    // Загрузка шрифта видна в удержанном (`Spent::held`): без остановки загружаемый
    // шрифт стоит больше незагружаемого, после остановки — столько же.
    let held = |keys: &str| run(keys).0.spent.held;
    let widths = "500 ".repeat(1000);
    let loadable = format!(
        "/Font [<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 0 /LastChar 999 \
         /Widths [{widths}]>> 12]"
    );
    let unloadable = loadable.replace("/Subtype /Type1 ", "");
    assert!(held(&loadable) > held(&unloadable));
    assert_eq!(
        held(&format!("/LW /Foo {loadable}")),
        held(&format!("/LW /Foo {unloadable}"))
    );
    // Шрифт не загружен, остановки до него нет: остановка на `/Font`, `ca` не действует.
    let (notes, ca) = said(&format!("{font} /ca 0.5"));
    assert_eq!(ca, 1.0);
    assert!(
        notes
            .iter()
            .any(|(code, text)| *code == "pdf.gs_repair" && text.contains("/Font")),
        "{notes:?}"
    );
}

// ---- Бриф S1-15, Р10 ----

/// Состояние на рисовании: ширина линии, подгонка обводки, оверпринт (заливка,
/// обводка, OPM).
type Snapshot = (f64, Option<bool>, (bool, bool, u8));

#[derive(Default)]
struct States(Vec<Snapshot>);

impl Sink for States {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        self.0.push((
            state.line.width,
            state.stroke_adjust,
            (
                state.overprint.fill,
                state.overprint.stroke,
                state.overprint.mode,
            ),
        ));
        Flow::Continue
    }
}

fn states(dict: &str) -> (Outcome, Vec<Snapshot>) {
    let resources = format!("<</ExtGState <</E {dict}>>>>");
    let bytes = Page::new(b"/E gs 0 0 1 1 re f", resources.as_bytes()).bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = States::default();
    let outcome = interpreter.run(&page, &mut sink).expect("прогон");
    (outcome, sink.0)
}

/// `/OPM` по порядку разбора gs (`research/22` §16.1, замер 225 из 225; бриф S1-15,
/// Р10 п. 9 в замене координатора): неверный `/OPM` останавливает разбор — ключи до
/// него по порядку gs (`LW`, `OP`, `op`) действуют, `/OPM` и после него (`SA`) — нет,
/// в каком бы порядке они ни были записаны; жалоба — починка.
#[test]
fn opm_stops_extgstate_in_gs_order() {
    for dict in [
        "<</SA false /OPM 2 /OP true /LW 3>>",
        "<</LW 3 /OP true /OPM 2 /SA false>>",
        "<</OPM 1.5 /LW 3 /SA false /OP true>>",
        "<</OPM /x /SA false /OP true /LW 3>>",
    ] {
        let (outcome, shots) = states(dict);
        assert_eq!(shots, [(3.0, None, (true, true, 0))], "{dict}");
        assert!(
            outcome
                .repairs
                .iter()
                .any(|repair| repair.text.contains("/OPM is neither 0 nor 1")),
            "{dict}: {:?}",
            outcome.repairs
        );
    }
    // `/op` раньше `/OPM`: действует, `OP` ставит только обводку.
    let (_, shots) = states("<</OPM 2 /op false /OP true>>");
    assert_eq!(shots, [(1.0, None, (false, true, 0))]);
}

/// `/OPM` — целое по младшим 32 битам, `1.0` — с записью `pdf.content` (`research/22`
/// §16.2, замер).
#[test]
fn opm_integer_rules() {
    for (dict, content) in [
        ("<</OP true /OPM 4294967297 /SA false>>", false),
        ("<</OP true /OPM 1.0 /SA false>>", true),
        ("<</OP true /OPM 1 /SA false>>", false),
    ] {
        let (outcome, shots) = states(dict);
        assert_eq!(shots, [(1.0, Some(false), (true, true, 1))], "{dict}");
        assert!(outcome.repairs.is_empty(), "{dict}: {:?}", outcome.repairs);
        let has = outcome
            .warnings
            .iter()
            .any(|warning| warning.code == "pdf.content");
        assert_eq!(has, content, "{dict}");
    }
}

/// Ёмкость S (`research/23` §1.1; бриф S1-15, Р10 п. 2): пустое имя, `N`, `No`, `Non`
/// входят; точные процессные, `None`, `All` — нет; считается и при первой `All`. Пустое
/// имя, `N`, `No`, `Non` — плашки (S1-50 Ц5а, ISO 32000-2 §8.6.6.4).
#[test]
fn capacity_counts_like_gs() {
    let names = ["", "N", "No", "Non", "SpotA", "None", "All", "Cyan", "cyan"];
    let mut spaces = String::new();
    for (index, name) in names.iter().enumerate() {
        spaces.push_str(&format!(
            " /S{index} {}",
            String::from_utf8_lossy(&sep(name, "1 0 0 0"))
        ));
    }
    let resources = format!("<</ColorSpace <<{spaces}>>>>");
    // Регистрация SpotA: ёмкость — пустое, N, No, Non, SpotA, cyan.
    let outcome = inks(&Page::new(b"/S4 cs 1 scn 0 0 1 1 re f", resources.as_bytes()).bytes())
        .expect("краски");
    assert_eq!(outcome.inks.capacity, Some(6));
    assert_eq!(spots(&outcome), ["SpotA"]);
    // Только `All`: ёмкость считается, плашек нет.
    let outcome = inks(&Page::new(b"/S6 cs 0.5 scn 0 0 1 1 re f", resources.as_bytes()).bytes())
        .expect("краски");
    assert_eq!(outcome.inks.capacity, Some(6));
    assert!(outcome.inks.all);
    assert!(outcome.inks.spots.is_empty());
    // Пустое имя, `N`, `No`, `Non` регистрируются плашками; `None` — нет.
    let content = b"/S0 cs 1 scn /S1 cs 1 scn /S2 cs 1 scn /S3 cs 1 scn /S5 cs 1 scn 0 0 1 1 re f";
    let outcome = inks(&Page::new(content, resources.as_bytes()).bytes()).expect("краски");
    assert_eq!(spots(&outcome), ["", "N", "No", "Non"]);
    assert_eq!(outcome.inks.capacity, Some(6));
}

/// S1-50 Ц5а (ISO 32000-2 §8.6.6.4: особые имена — только `All` и `None`): Separation с
/// пустым именем, `N`, `No`, `Non` и компоненты DeviceN с такими именами — плашки, заметки
/// `pdf.gs_reading` о них нет (расхождение с gs несёт счёт вида Ц5 рендера). Бывшие строки
/// набора `table` `sep_empty_name`, `sep_n`, `sep_no`, `sep_non`, `devn_none_prefixes`.
#[test]
fn none_prefix_names_are_inks() {
    let f1 = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>";
    for (spaces, content, want) in [
        (
            format!("[/Separation /N /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec!["N"],
        ),
        (
            format!("[/Separation /No /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec!["No"],
        ),
        (
            format!("[/Separation /Non /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec!["Non"],
        ),
        (
            format!("[/Separation / /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec![""],
        ),
        (
            format!("[/Separation /None /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec![],
        ),
        (
            "[/DeviceN [/No /Non] /DeviceCMYK 10 0 R]".to_string(),
            "/X cs 1 1 scn",
            vec!["No", "Non"],
        ),
        (
            "[/DeviceN [/None /N] /DeviceCMYK 10 0 R]".to_string(),
            "/X cs 1 1 scn",
            vec!["N"],
        ),
    ] {
        let mut page = Page::new(
            format!("{content} 10 10 20 20 re f").as_bytes(),
            format!("<</ColorSpace <</X {spaces}>>>>").as_bytes(),
        );
        page.objects.insert(
            10,
            stream(
                b"/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ pop pop 0 0 0 1 }",
            ),
        );
        let bytes = page.bytes();
        let outcome = inks(&bytes).expect("краски");
        assert_eq!(spots(&outcome), want, "{spaces}");
        let (outcome, _) = run(&bytes);
        assert!(
            !outcome
                .warnings
                .iter()
                .any(|warning| warning.code == "pdf.gs_reading"),
            "{spaces}: {:?}",
            outcome.warnings
        );
    }
}

/// Перенос (бриф S1-15, Р10 п. 10, замер П1; ответ координатора 1): действующий
/// `/TR2`, а без него `/TR`, с функцией — признак `transfer` (`R5+`);
/// `/Identity`, `/TR2 /Default` — нет; `/TR2` перекрывает `/TR` (`research/22`
/// §16.1); после неверного `/OPM` перенос не читается (§16.1); `/TR /Default` —
/// жалоба gs, не признак.
#[test]
fn transfer_feature() {
    let f = "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2>>";
    for (dict, transfer, repaired) in [
        (format!("<</TR {f}>>"), true, false),
        (format!("<</TR2 {f}>>"), true, false),
        (format!("<</TR [{f} {f} {f} {f}]>>"), true, false),
        (format!("<</TR /Identity /TR2 {f}>>"), true, false),
        (format!("<</TR {f} /TR2 /Identity>>"), false, false),
        (format!("<</TR {f} /TR2 /Default>>"), false, false),
        ("<</TR /Identity>>".to_string(), false, false),
        ("<</TR2 /Default>>".to_string(), false, false),
        ("<</TR /Default>>".to_string(), false, true),
        (format!("<</OPM 2 /TR {f}>>"), false, true),
        // Промежуточное ревью диффа S1-15, п. 4: массив без функции — не перенос;
        // остановка на `/LC` раньше `/TR`.
        (
            "<</TR [/Identity /Identity /Identity /Identity]>>".to_string(),
            false,
            false,
        ),
        (
            format!("<</TR [/Identity {f} /Default /Identity]>>"),
            true,
            false,
        ),
        (format!("<</LC 5 /TR {f}>>"), false, true),
        (format!("<</TR [{f} {f} {f}]>>"), false, true),
        (format!("<</TR [{f} {f} {f} /Foo]>>"), false, true),
    ] {
        let (outcome, _) = states(&dict);
        assert_eq!(
            outcome.features.contains(&Feature::Transfer),
            transfer,
            "{dict}"
        );
        assert_eq!(!outcome.repairs.is_empty(), repaired, "{dict}");
    }
    assert_eq!(Feature::Transfer.task(), "R5+");
}

/// Остановки разбора на параметрах устройства (`research/22` §16.2; промежуточное
/// ревью диффа S1-15, п. 4, замер ревьюера): неверный тип `BG`, `BG2`, `UCR`, `UCR2`,
/// функция не с одним выходом, `/HT` с именем, кроме `/Default`, — ключи после них по
/// порядку gs (`SA`) не действуют, до них (`LW`) — действуют; жалоба — починка.
/// Недопустимое имя — жалоба без остановки.
#[test]
fn device_params_stop_like_gs() {
    let two = "<</FunctionType 2 /Domain [0 1] /C0 [0 0] /C1 [1 1] /N 1>>";
    let one = "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>";
    for (value, stops, repaired) in [
        ("/BG2 5".to_string(), true, true),
        ("/BG 5".to_string(), true, true),
        ("/UCR (x)".to_string(), true, true),
        ("/HT /Foo".to_string(), true, true),
        (format!("/BG {two}"), true, true),
        (format!("/UCR2 {two}"), true, true),
        (format!("/BG {one}"), false, false),
        ("/BG2 /Default".to_string(), false, false),
        ("/BG /Default".to_string(), false, true),
        ("/UCR2 /Foo".to_string(), false, true),
        ("/HT /Default".to_string(), false, false),
        ("/HT 5".to_string(), false, true),
        // `BG` при `BG2` не читается вовсе.
        ("/BG 5 /BG2 /Default".to_string(), false, false),
    ] {
        let (outcome, shots) = states(&format!("<</LW 3 {value} /SA false>>"));
        let adjust = if stops { None } else { Some(false) };
        assert_eq!(shots, [(3.0, adjust, (false, false, 0))], "{value}");
        assert_eq!(
            !outcome.repairs.is_empty(),
            repaired,
            "{value}: {:?}",
            outcome.repairs
        );
    }
}

/// Первая регистрация плашек базы Indexed (Р10 п. 11): копия базы — одна на
/// регистрацию, у всех её плашек — один `Arc` (промежуточное ревью диффа S1-15, п. 6);
/// компоненты — по порядку имён.
#[test]
fn indexed_base_copied_once_per_registration() {
    let resources = b"<</ColorSpace <</I [/Indexed [/DeviceN [/SpotA /SpotB /SpotC] /DeviceCMYK \
        <</FunctionType 2 /Domain [0 1 0 1 0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>] 1 \
        <000000ffffff>]>>>>";
    let bytes = Page::new(b"/I cs 1 sc 0 0 1 1 re f", resources).bytes();
    let outcome = inks(&bytes).expect("inks");
    assert_eq!(spots(&outcome), ["SpotA", "SpotB", "SpotC"]);
    let first: Vec<_> = outcome
        .inks
        .first
        .iter()
        .map(|first| first.as_ref().expect("первая регистрация"))
        .collect();
    assert!(matches!(
        &*first[0].space,
        ifpdf_content::ColorSpace::DeviceN { .. }
    ));
    for (k, entry) in first.iter().enumerate() {
        assert!(std::sync::Arc::ptr_eq(&entry.space, &first[0].space), "{k}");
        assert_eq!(entry.component, k);
    }
}
