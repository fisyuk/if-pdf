//! Правки интерпретатора по брифу S1-14: признаки `stroke` и `intent` (Р2), `i` и
//! неизвестное намерение (Р14), числа по чтению gs (Р15). Ожидания — отношения: то же,
//! что `Real::gs` `ifpdf-cos`, то же, что другой путь к тому же состоянию.
mod common;

use common::*;
use ifpdf_content::{
    Clip, Feature, Flow, Interpreter, Options, Outcome, Paint, PaintKind, Segment, Sink,
};
use ifpdf_model::{Object, Real};

/// Снимок состояния при рисовании пути.
#[derive(Clone, Debug, PartialEq)]
struct Shot {
    segments: Vec<Segment>,
    fill: Vec<f64>,
    flatness: f64,
    intent: Vec<u8>,
    width: f64,
    exact: [f64; 6],
    gs: [f32; 6],
    /// Путь верхнего узла обтравки.
    clip: Vec<Segment>,
    /// Допуск спрямления верхнего узла обтравки.
    clip_flatness: Option<f64>,
}

#[derive(Default)]
struct Shots(Vec<Shot>);

impl Sink for Shots {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { path, .. } = &paint.kind {
            let state = paint.state;
            self.0.push(Shot {
                segments: path.segments.clone(),
                fill: state.fill.components.to_vec(),
                flatness: state.flatness,
                intent: state.intent.as_bytes().to_vec(),
                width: state.line.width,
                exact: state.ctm.exact,
                gs: state.ctm.gs,
                clip: match &*state.clip {
                    Clip::Path { path, .. } => path.segments.clone(),
                    _ => Vec::new(),
                },
                clip_flatness: match &*state.clip {
                    Clip::Path { flatness, .. } => Some(*flatness),
                    _ => None,
                },
            });
        }
        Flow::Continue
    }
}

fn shots(content: &[u8], resources: &[u8]) -> (Outcome, Vec<Shot>, Outcome) {
    let bytes = Page::new(content, resources).bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Shots::default();
    let outcome = interpreter.run(&page, &mut sink).unwrap();
    let inks = interpreter.inks(&page).unwrap();
    (outcome, sink.0, inks)
}

fn shot(content: &[u8]) -> Shot {
    shots(content, b"<<>>").1.remove(0)
}

/// Вещественное лексемы по чтению gs через `ifpdf-cos`.
fn gs(lexeme: &str) -> f64 {
    let bytes = Page::new(b"", b"<<>>")
        .page_extra(format!("/X {lexeme}").as_bytes())
        .bytes();
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    let Some(Object::Real(real)) = page.dict().get(b"X") else {
        panic!("{lexeme}")
    };
    let real: &Real = real;
    let (value, beyond) = real.gs();
    assert!(!beyond);
    f64::from(value)
}

// ---- Р2: признаки переписи ----

#[test]
fn stroke_feature_marks_visible_stroke_only() {
    for (content, stroke) in [
        (&b"0 0 10 10 re f"[..], false),
        (b"0 0 10 10 re f*", false),
        (b"0 0 10 10 re n", false),
        (b"0 0 10 10 re W n", false),
        (b"0 0 10 10 re S", true),
        (b"0 0 m 10 10 l s", true),
        (b"0 0 10 10 re B", true),
        (b"0 0 10 10 re B*", true),
        (b"0 0 10 10 re b", true),
        (b"0 0 10 10 re b*", true),
    ] {
        let (run, _, inks) = shots(content, b"<<>>");
        let text = String::from_utf8_lossy(content);
        assert_eq!(run.features.contains(&Feature::Stroke), stroke, "{text}");
        assert_eq!(inks.features.contains(&Feature::Stroke), stroke, "{text}");
    }
    // Бриф S1-24, Р10 п. 7: с шага 4 обводка готова (R4).
    assert_eq!(Feature::Stroke.task(), "R4");
    assert_eq!(Feature::Stroke.name(), "stroke");
}

/// Обводка в скрытом слое — не признак: «видимая обводка» (Р2). Тот же слой
/// включённым — признак.
#[test]
fn hidden_stroke_is_not_a_feature() {
    for (off, stroke) in [(&b" /OFF [20 0 R]"[..], false), (b"", true)] {
        let bytes = Page::new(
            b"/OC /oc1 BDC 0 0 10 10 re S EMC",
            b"<</Properties <</oc1 20 0 R>>>>",
        )
        .obj(20, b"<</Type /OCG /Name (Layer)>>")
        .catalog_extra(&[&b" /OCProperties <</OCGs [20 0 R] /D <<"[..], off, b">>>>"].concat())
        .bytes();
        let doc = open(&bytes);
        let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
        let page = doc.page(1).unwrap().unwrap();
        let outcome = interpreter.inks(&page).unwrap();
        assert_eq!(outcome.features.contains(&Feature::Stroke), stroke);
    }
}

#[test]
fn intent_feature_from_ri_and_ext_state() {
    let resources = b"<</ExtGState <</P <</RI /Perceptual>> /B <</RI /Bogus>> /N <</LW 2>>>>>>";
    for (content, intent) in [
        (&b"0 0 10 10 re f"[..], false),
        (b"/N gs 0 0 10 10 re f", false),
        (b"/Saturation ri 0 0 10 10 re f", true),
        (b"/Bogus ri 0 0 10 10 re f", true),
        (b"/P gs 0 0 10 10 re f", true),
        (b"/B gs 0 0 10 10 re f", true),
    ] {
        let (run, _, inks) = shots(content, resources);
        let text = String::from_utf8_lossy(content);
        assert_eq!(run.features.contains(&Feature::Intent), intent, "{text}");
        assert_eq!(inks.features.contains(&Feature::Intent), intent, "{text}");
    }
    assert_eq!(Feature::Intent.task(), "R4");
}

/// Новые признаки — в конце перечисления: порядок прежних в CSV S1-12 тот же.
#[test]
fn new_features_come_last() {
    let all = Feature::ALL;
    // S1-24, Р10 п. 8: `stroke_pattern` — после признаков S1-14.
    assert_eq!(
        &all[all.len() - 3..],
        &[Feature::Stroke, Feature::Intent, Feature::StrokePattern]
    );
    assert_eq!(all[all.len() - 4], Feature::InkDrop);
}

// ---- Р14 ----

/// `i` больше 1 — как `1 i` (`research/21` §3.1); меньше — как есть; `/FL` не
/// зажимается единицей.
#[test]
fn flatness_above_one_is_one() {
    let resources = b"<</ExtGState <</F <</FL 5>>>>>>";
    let flat = |content: &[u8]| shots(content, resources).1.remove(0).flatness;
    assert_eq!(flat(b"2 i 0 0 1 1 re f"), flat(b"1 i 0 0 1 1 re f"));
    assert_eq!(flat(b"100 i 0 0 1 1 re f"), flat(b"1 i 0 0 1 1 re f"));
    assert_eq!(flat(b"0.5 i 0 0 1 1 re f"), gs("0.5"));
    assert_eq!(flat(b"/F gs 0 0 1 1 re f"), 5.0);
    assert_eq!(flat(b"0 0 1 1 re f"), 1.0);
}

/// Неизвестное имя в `ri` и `/RI` — `RelativeColorimetric`, сброс, а не прежнее;
/// остальные ключи ExtGState действуют (решение 2026-11-28, п. 3).
#[test]
fn unknown_intent_resets_to_relative() {
    let resources = b"<</ExtGState <</B <</RI /Bogus /LW 3>>>>>>";
    let take = |content: &[u8]| shots(content, resources);
    let (outcome, shots, _) = take(b"/Perceptual ri /Bogus ri 0 0 1 1 re f");
    assert_eq!(shots[0].intent, b"RelativeColorimetric");
    assert!(has(&outcome, "pdf.content", "unknown rendering intent ri"));
    assert!(outcome.repairs.is_empty());
    let (outcome, shots, _) = take(b"/Perceptual ri /B gs 0 0 1 1 re f");
    assert_eq!(shots[0].intent, b"RelativeColorimetric");
    assert_eq!(shots[0].width, 3.0);
    assert!(has(&outcome, "pdf.content", "unknown rendering intent /RI"));
    assert!(outcome.repairs.is_empty());
    let (_, shots, _) = take(b"/AbsoluteColorimetric ri 0 0 1 1 re f");
    assert_eq!(shots[0].intent, b"AbsoluteColorimetric");
}

// ---- Р15: числа по чтению gs ----

#[test]
fn path_color_and_cm_numbers_read_like_gs() {
    let shot = shot(
        b"1 0 0 1 0.070588235 0 cm 0.261699855 g 0.070588235 1000010.97 m \
          10 10 l 1 2 3 4 5.000000001 6 c 0.3 0.7 2.000000001 3 re f",
    );
    let (a, b, c) = (gs("0.070588235"), gs("1000010.97"), gs("5.000000001"));
    assert_eq!(
        shot.segments,
        vec![
            Segment::Move(a, b),
            Segment::Line(10.0, 10.0),
            Segment::Curve(1.0, 2.0, 3.0, 4.0, c, 6.0),
            Segment::Rect(gs("0.3"), gs("0.7"), gs("2.000000001"), 3.0),
        ]
    );
    assert_eq!(shot.fill, vec![gs("0.261699855")]);
    // Точная матрица — по стандарту, цепочка gs — по чтению gs.
    assert_eq!(shot.exact[4], 0.070588235);
    assert_eq!(f64::from(shot.gs[4]), a);
    assert_ne!(shot.gs[4], 0.070588235f64 as f32);
}

/// За пределом чтения gs — точное значение и `pdf.gs_limit`; целое 2³² − 1 — точно и
/// молча.
#[test]
fn beyond_gs_reading_is_exact_with_warning() {
    for (content, value, limit) in [
        (
            &b"3000000000.5 0 m 10 10 l 0 10 l f"[..],
            3_000_000_000.5,
            true,
        ),
        (b"4294967296 0 m 10 10 l 0 10 l f", 4_294_967_296.0, true),
        (b"4294967295 0 m 10 10 l 0 10 l f", 4_294_967_295.0, false),
        (b"-4294967295 0 m 10 10 l 0 10 l f", -4_294_967_295.0, false),
    ] {
        let (outcome, shots, _) = shots(content, b"<<>>");
        let text = String::from_utf8_lossy(content);
        assert_eq!(shots[0].segments[0], Segment::Move(value, 0.0), "{text}");
        assert_eq!(
            has(
                &outcome,
                "pdf.gs_limit",
                "beyond the Ghostscript read limit"
            ),
            limit,
            "{text}"
        );
    }
}

/// `/Matrix` и `/BBox` формы — по чтению gs, как `cm` и `re` (Р15).
#[test]
fn form_matrix_reads_like_cm() {
    let form = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 10.000000001 10] \
          /Matrix [1 0 0 1 0.070588235 0]",
        b"0 0 1 1 re f",
    );
    let bytes = Page::new(b"/F Do", b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form)
        .bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Shots::default();
    interpreter.run(&page, &mut sink).unwrap();
    let direct = shot(b"1 0 0 1 0.070588235 0 cm 0 0 1 1 re f");
    assert_eq!(sink.0[0].gs, direct.gs);
    assert_eq!(sink.0[0].exact, direct.exact);
    assert_eq!(
        sink.0[0].clip,
        vec![Segment::Rect(0.0, 0.0, gs("10.000000001"), 10.0)]
    );
}

/// Узел обтравки несёт допуск спрямления момента, когда обтравка встала (промежуточное
/// ревью диффа S1-14, п. 5): у `W n` — состояния при `n`, у BBox формы — при `Do`;
/// позднее `i` его не меняет.
#[test]
fn clip_node_keeps_flatness_of_its_moment() {
    let resources = b"<</ExtGState <</F <</FL 5>>>>>>";
    // Последнее событие — заливка; первое у `W n` — сам путь обтравки.
    let last = |content: &[u8]| shots(content, resources).1.pop().unwrap();
    let s = last(b"0.5 i 0 0 9 9 re W n 0.25 i 0 0 1 1 re f");
    assert_eq!((s.clip_flatness, s.flatness), (Some(gs("0.5")), gs("0.25")));
    let s = last(b"/F gs 0 0 9 9 re W n 1 i 0 0 1 1 re f");
    assert_eq!((s.clip_flatness, s.flatness), (Some(5.0), 1.0));
    assert_eq!(last(b"0 0 1 1 re f").clip_flatness, None);
    let form = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
        b"1 i 0 0 1 1 re f",
    );
    let bytes = Page::new(b"0.3 i /X Do", b"<</XObject <</X 10 0 R>>>>")
        .obj(10, &form)
        .bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Shots::default();
    interpreter.run(&page, &mut sink).unwrap();
    assert_eq!(sink.0[0].clip_flatness, Some(gs("0.3")));
    assert_eq!(sink.0[0].flatness, 1.0);
}
