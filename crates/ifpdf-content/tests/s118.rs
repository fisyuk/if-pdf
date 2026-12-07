//! Правила интерпретатора по брифу S1-18 (A3): цепочка положения gs (Р7;
//! `docs/research/25_gs_text_rules.md` §3, §10), неявные `ET`/`BT` (Р9, §11.2), глиф
//! Type 3 в целом начале (Р10, §14), ширины из программы через приёмник (Р7). Ожидания —
//! числа таблицы §19 (замер gs) или правило описания, пересчитанное от входа.
mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{
    Clip, Feature, Flow, Font, GlyphGs, Interpreter, Options, Outcome, Paint, PaintKind, Scope,
    Sink,
};

/// Снимок видимого глифа.
#[derive(Clone, Copy, Debug)]
struct G {
    code: u32,
    width: Option<f64>,
    exact: Option<[f64; 6]>,
    gs: Option<GlyphGs>,
}

#[derive(Default)]
struct Probe {
    glyphs: Vec<G>,
    /// CTM путей внутри глифа Type 3: точная и gs.
    glyph_paths: Vec<([f64; 6], [f32; 6])>,
    /// Режим `Tr` областей глифов.
    renders: Vec<u8>,
    /// Узлы обтравки у путей вне глифов: текстовая обтравка и её глифы.
    clips: Vec<Option<usize>>,
    depth: usize,
    /// Ответ ширин из программы и число вопросов.
    program: Option<f64>,
    asked: usize,
    /// Ответ `Sink::cid_matrix` (M глифа CIDFontType0) и `Sink::font_matrix`.
    cid: Option<[f32; 4]>,
    font_matrix: Option<[f32; 2]>,
}

impl Sink for Probe {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        match &paint.kind {
            PaintKind::Text { glyphs, .. } if paint.visible => {
                self.glyphs.extend(glyphs.iter().map(|g| G {
                    code: g.code,
                    width: g.width,
                    exact: g.matrix.map(|m| m.exact),
                    gs: g.gs,
                }));
            }
            PaintKind::Path { .. } if self.depth > 0 => {
                self.glyph_paths
                    .push((paint.state.ctm.exact, paint.state.ctm.gs));
            }
            PaintKind::Path { .. } => self.clips.push(match &*paint.state.clip {
                Clip::Text { glyphs, .. } => Some(glyphs.len()),
                _ => None,
            }),
            _ => {}
        }
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Glyph { render, .. } = scope {
            self.depth += 1;
            self.renders.push(*render);
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if let Scope::Glyph { .. } = scope {
            self.depth -= 1;
        }
    }

    fn width(&mut self, _font: &Arc<Font>, _code: u32, _hidden: bool) -> Option<f64> {
        self.asked += 1;
        self.program
    }

    fn cid_matrix(&mut self, _font: &Arc<Font>, _code: u32) -> Option<[f32; 4]> {
        self.cid
    }

    fn font_matrix(&mut self, _font: &Arc<Font>) -> Option<[f32; 2]> {
        self.font_matrix
    }
}

/// Приёмник с ответами матриц программы: `cid` — M глифа CIDFontType0, `font_matrix` —
/// FontMatrix·(1, 0) Type 1 или CFF.
fn probe_matrices(bytes: &[u8], cid: Option<[f32; 4]>, font_matrix: Option<[f32; 2]>) -> Probe {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Probe {
        cid,
        font_matrix,
        ..Probe::default()
    };
    interpreter.run(&page, &mut sink).unwrap();
    sink
}

/// Шаги начала по x в 24.8 между соседними глифами.
fn steps(probe: &Probe) -> Vec<i64> {
    probe
        .glyphs
        .windows(2)
        .map(|w| w[1].gs.unwrap().origin[0] - w[0].gs.unwrap().origin[0])
        .collect()
}

/// `research/25` §25.1 (бриф S1-18, шаг 6): ширина `/W` CIDFontType0 — назад через
/// N = M⁻¹ во `f32` и вперёд матрицей символа M × S. Пример описания: W 275 при S.xx = 25
/// (`Tf` 1, Tm 25) и M = [0,001 …] — 1759/256 px (N.xx = 999,99994 < 1000), путь
/// CIDFontType2 (W/1000 через S) — 1760. M с наклоном (xy ≠ 0) возвращает ту же ширину
/// по x (M⁻¹·M) с точностью до единицы 24.8, вертикальной составляющей нет. `Tc` — отдельным
/// вектором: + trunc(Tc/fs·25·256).
#[test]
fn cid_width_through_font_matrix() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType0 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /W [79 [275]]>>]>>>>>>";
    let page = |content: &[u8]| Page::new(content, font).bytes();
    let line = page(b"BT /F 1 Tf 25 0 0 25 10 10 Tm <004F004F004F> Tj ET");
    let m = [0.001f32, 0.0, 0.0, 0.001];
    assert_eq!(steps(&probe_matrices(&line, Some(m), None)), [1759, 1759]);
    assert_eq!(steps(&probe_matrices(&line, None, None)), [1760, 1760]);
    let slanted = probe_matrices(&line, Some([0.001, 0.0003, 0.0, 0.001]), None);
    for step in steps(&slanted) {
        assert!((step - 1760).abs() <= 1, "{step}");
    }
    let [a, b] = [slanted.glyphs[0], slanted.glyphs[1]].map(|g| g.gs.unwrap().origin[1]);
    assert!((a - b).abs() <= 1, "{a} {b}");
    let spaced = page(b"BT /F 1 Tf 0.01 Tc 25 0 0 25 10 10 Tm <004F004F> Tj ET");
    let tc = (f64::from(0.01f32) / 1.0 * 25.0 * 256.0).trunc() as i64;
    assert_eq!(steps(&probe_matrices(&spaced, Some(m), None)), [1759 + tc]);
}

fn probe_with(bytes: &[u8], options: Options, program: Option<f64>) -> (Outcome, Probe) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, options).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Probe {
        program,
        ..Probe::default()
    };
    let outcome = interpreter.run(&page, &mut sink).unwrap();
    (outcome, sink)
}

/// Простой TrueType без программы с `/Widths` (A 556, B 667, пробел 278).
const SIMPLE: &[u8] = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 32 /LastChar 66 /Widths [278 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 556 667] /FontDescriptor 30 0 R>>>>>>";
const DESCRIPTOR: &[u8] = b"<</Type /FontDescriptor /FontName /X /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80>>";

fn simple(content: &[u8], height: u32) -> Vec<u8> {
    Page::new(content, SIMPLE)
        .obj(30, DESCRIPTOR)
        .size(height)
        .bytes()
}

/// Целый пиксель начала (§3): (c + 128) >> 8.
fn pixel(origin: [i64; 2]) -> [i64; 2] {
    origin.map(|c| (c + 128) >> 8)
}

/// §3, строки 18–34 таблицы §19 (замер gs, 72 dpi, страница 120 pt): целое начало
/// первого глифа строки.
#[test]
fn origin_rounding_rows_18_34() {
    let device = Options {
        device: [1.0, 0.0, 0.0, -1.0, 0.0, 120.0],
        ..Options::default()
    };
    // (строка §19, Td x, Td y, ожидаемые x, строка устройства)
    let rows: [(u32, &str, &str, i64, i64); 17] = [
        (18, "10", "50", 10, 70),
        (19, "10.4375", "50", 10, 70),
        (20, "10.5", "50", 11, 70),
        (21, "11.4375", "50", 11, 70),
        (22, "11.5", "50", 12, 70),
        (23, "10", "50.5", 10, 70),
        (24, "10", "50.625", 10, 69),
        (25, "10", "51.5", 10, 69),
        (26, "10", "51.625", 10, 68),
        (27, "10.5", "50", 11, 70),
        (28, "10.49609375", "50", 10, 70),
        (29, "10.50390625", "50", 11, 70),
        (30, "10.498046875", "50", 11, 70),
        (31, "10.501953125", "50", 11, 70),
        (32, "10", "50.5", 10, 70),
        (33, "10", "50.49609375", 10, 70),
        (34, "10", "50.50390625", 10, 69),
    ];
    for (row, x, y, px, py) in rows {
        let content = format!("BT /F 12 Tf {x} {y} Td (A) Tj ET");
        let (_, probe) = probe_with(&simple(content.as_bytes(), 120), device, None);
        let gs = probe.glyphs[0].gs.expect("позиция известна");
        assert_eq!(pixel(gs.origin), [px, py], "строка {row}");
    }
}

/// Сдвиг цепочки gs по §10.2 от матрицы показа M строки: ширина `/Widths` во `f32`,
/// `Tc`/fs и `Tw`/fs (только у кода 32) во `f32`, перевод в 24.8 по слагаемым с
/// усечением; числа `TJ` — в `f64` без усечения. Пример e18: 300 dpi, `Tz` 87,5.
#[test]
fn advance_in_fixed_point() {
    let device = Options {
        device: [300.0 / 72.0, 0.0, 0.0, -300.0 / 72.0, 0.0, 500.0],
        ..Options::default()
    };
    let content = b"BT /F 11 Tf 87.5 Tz 0.37 Tc 1.3 Tw 13.3 41.7 Td [(AB A) -123.5 (BA)] TJ ET";
    let (_, probe) = probe_with(&simple(content, 120), device, None);
    let g = &probe.glyphs;
    assert_eq!(g.len(), 6);
    let m = g[0].gs.unwrap().matrix;
    let (fs, tc, tw) = (11.0f32, 0.37f32, 1.3f32);
    let w = |code: u32| -> f32 {
        let raw: f64 = match code {
            65 => 556.0,
            66 => 667.0,
            _ => 278.0,
        };
        let mut w = (raw * 0.001) as f32 + tc / fs;
        if code == 32 {
            w += tw / fs;
        }
        w
    };
    let t = |v: f64| (v * 256.0).trunc() as i64;
    let mut point = [f64::from(m[4]), f64::from(m[5])];
    for (index, glyph) in g.iter().enumerate() {
        if index == 4 {
            let shift = 123.5 / 1000.0;
            point[0] += shift * f64::from(m[0]);
            point[1] += shift * f64::from(m[1]);
        }
        let origin = point.map(|v| (v * 256.0 + 0.5).floor() as i64);
        assert_eq!(glyph.gs.unwrap().origin, origin, "глиф {index}");
        let wd = f64::from(w(glyph.code));
        point[0] += t(wd * f64::from(m[0])) as f64 / 256.0;
        point[1] += t(wd * f64::from(m[1])) as f64 / 256.0;
    }
}

/// §10.2 п. 6: после строки текущая точка возвращается в Tm с округлением Tm.tx до
/// `f32`. При Tm.tx = 2¹⁷ шаг `f32` — 1/64: начало второй строки берётся от
/// округлённой Tm, а не от точки конца первой.
#[test]
fn return_through_tm_in_f32() {
    let content = b"BT /F 12 Tf 1 0 0 1 131072 50 Tm (B) Tj (B) Tj ET";
    let (_, probe) = probe_with(&simple(content, 120), Options::default(), None);
    let first = probe.glyphs[0].gs.unwrap();
    let m = first.matrix.map(f64::from);
    let w = f64::from((667.0f64 * 0.001) as f32);
    let end = m[4] + ((w * m[0]) * 256.0).trunc() / 256.0;
    // В Trm: (end − M.tx)/M.xx; вектором через [fs 0 0 fs] × Tm (Tm.a = 1): × 12.
    let u = (end - m[4]) / m[0];
    let tx = (131_072.0f64 + u * 12.0) as f32;
    let second = probe.glyphs[1].gs.unwrap();
    assert_eq!(second.matrix[4], tx);
    assert_eq!(
        second.origin[0],
        (f64::from(tx) * 256.0 + 0.5).floor() as i64
    );
    assert_ne!(
        second.origin[0],
        (end * 256.0 + 0.5).floor() as i64,
        "пример различает возврат через f32"
    );
}

/// §11.2, З2: смена `Tr` 7 → 0 внутри `BT` — неявный `ET` (обтравка из «A» вступает в
/// силу) и неявный `BT` (Tm и Tlm единичные: «B» — в начале координат) в обеих цепочках.
#[test]
fn clip_to_fill_mode_closes_text_object() {
    let content = b"BT /F 12 Tf 30 40 Td 7 Tr (A) Tj 0 Tr (B) Tj ET 0 0 10 10 re f";
    let (outcome, probe) = probe_with(&simple(content, 120), Options::default(), None);
    let b = probe.glyphs.iter().find(|g| g.code == 66).unwrap();
    let exact = b.exact.unwrap();
    assert_eq!([exact[4], exact[5]], [0.0, 0.0]);
    assert_eq!(b.gs.unwrap().origin, [0, 0]);
    assert_eq!(probe.clips, vec![Some(1)], "обтравка из одного глифа «A»");
    assert!(
        outcome
            .repairs
            .iter()
            .any(|w| w.text.contains("Tr from a clipping mode"))
    );
}

const T3: &[u8] = b"<</Font <</F <</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 31 0 R>> /Encoding <</Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000]>>>>>>";

/// §3, §14: глиф Type 3 — в начале, округлённом до целого пикселя, в цепочке gs; точная
/// цепочка — без округления. Режим `Tr` — в области глифа; в обтравку глиф не идёт.
#[test]
fn type3_glyph_at_integral_origin() {
    let page = |content: &[u8]| {
        Page::new(content, T3)
            .obj(
                31,
                &stream(b"", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
            )
            .bytes()
    };
    let (_, probe) = probe_with(
        &page(b"BT /F 20 Tf 10.3 10.6 Td (A) Tj 7 Tr (A) Tj ET 0 0 1 1 re f"),
        Options::default(),
        None,
    );
    let (exact, gs) = probe.glyph_paths[0];
    assert_eq!([exact[4], exact[5]], [10.3, 10.6]);
    assert_eq!([gs[4], gs[5]], [10.0, 11.0]);
    // FontMatrix × матрица показа по сцеплению `research/21` §1.4: элемент — `f32`
    // произведения в `f64`.
    let scale = (f64::from(0.001f32) * 20.0) as f32;
    assert_eq!([gs[0], gs[3]], [scale, scale]);
    assert_eq!(probe.renders, vec![0, 7]);
    // Глиф Type 3 в обтравку не идёт; обтравки без глифов нет (ISO 32000-1 §9.3.6).
    assert_eq!(probe.clips, vec![None], "глиф Type 3 в обтравку не идёт");
}

/// Р7: ширины из программы — ответ приёмника; решение общее для обеих цепочек; скрытый
/// показ приёмник тоже спрашивает: он сдвигает позицию (ISO 32000-1 §8.11.3.1; ревью
/// диффа шага 4, Н2). Без ответа позиции неизвестны в обеих цепочках.
#[test]
fn program_widths_from_sink() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /Properties <</oc 20 0 R>>>>";
    let bytes = Page::new(
        b"BT /F 10 Tf 10 10 Td (AB) Tj /OC /oc BDC (A) Tj EMC ET",
        font,
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes();
    let (outcome, probe) = probe_with(&bytes, Options::default(), Some(500.0));
    assert!(outcome.features.contains(&Feature::FontProgramMetrics));
    assert_eq!(probe.asked, 3, "и скрытый глиф");
    let [a, b] = [probe.glyphs[0], probe.glyphs[1]];
    assert_eq!(a.width, Some(0.5));
    assert_eq!(b.exact.unwrap()[4] - a.exact.unwrap()[4], 5.0);
    assert_eq!(b.gs.unwrap().origin[0] - a.gs.unwrap().origin[0], 5 * 256);
    let (_, none) = probe_with(&bytes, Options::default(), None);
    assert!(none.glyphs[1].exact.is_none() && none.glyphs[1].gs.is_none());
}

/// Н2 (короткое повторное ревью): ширины скрытого глифа нет — позиция не сдвигается,
/// как gs, с `pdf.gs_reading`; позиции не теряются. Видимый «B» после скрытого «A» стоит
/// там же, где на странице без скрытого показа; с ответом приёмника — сдвинут на ширину.
#[test]
fn hidden_glyph_without_width_keeps_position() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /Properties <</oc 20 0 R>>>>";
    let hidden = Page::new(
        b"BT /F 10 Tf 10 10 Td /OC /oc BDC (A) Tj EMC (B) Tj ET",
        font,
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes();
    let plain = Page::new(b"BT /F 10 Tf 10 10 Td (B) Tj ET", font).bytes();
    let (outcome, probe) = probe_with(&hidden, Options::default(), None);
    let (_, alone) = probe_with(&plain, Options::default(), None);
    let [b, alone] = [probe.glyphs[0], alone.glyphs[0]];
    assert_eq!((b.code, alone.code), (66, 66));
    assert!(b.exact.is_some() && b.gs.is_some(), "позиция известна");
    assert_eq!((b.exact, b.gs), (alone.exact, alone.gs));
    let reading = |o: &Outcome| {
        o.warnings
            .iter()
            .any(|w| w.code == "pdf.gs_reading" && w.text.contains("width of a hidden glyph"))
    };
    assert!(reading(&outcome), "{:?}", outcome.warnings);
    let (known, shifted) = probe_with(&hidden, Options::default(), Some(500.0));
    assert!(!reading(&known));
    let moved = shifted.glyphs[0].exact.unwrap()[4] - alone.exact.unwrap()[4];
    assert_eq!(moved, 5.0);
}

/// §10.4: начало глифа WMode 1 — к округлённой до 24.8 точке прибавлены усечённые
/// слагаемые (−vx/1000, −vy/1000) × Trm×CTM; v = (w0/2, `/DW2`[0]).
#[test]
fn vertical_origin_shift() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-V /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /W [1 [600]] /DW2 [700 -1100]>>]>>>>>>";
    let bytes = Page::new(
        b"BT /F 13.3 Tf 0.5 0.866 -0.866 0.5 50.3 60.7 Tm <00010001> Tj ET",
        font,
    )
    .bytes();
    let (_, probe) = probe_with(&bytes, Options::default(), None);
    let g = probe.glyphs[0].gs.unwrap();
    let m = g.matrix.map(f64::from);
    let t = |v: f64| (v * 256.0).trunc() as i64;
    let (vx, vy) = (300.0f64 / 1000.0, 700.0f64 / 1000.0);
    let start = [m[4], m[5]].map(|v| (v * 256.0 + 0.5).floor() as i64);
    let expected = [
        start[0] + t(-vx * m[0]) + t(-vy * m[2]),
        start[1] + t(-vx * m[1]) + t(-vy * m[3]),
    ];
    assert_eq!(g.origin, expected);
    // Сдвиг: (0, w1y/1000) по слагаемым.
    let next = probe.glyphs[1].gs.unwrap();
    let w = f64::from((-1100.0f64 / 1000.0) as f32);
    assert_eq!(
        next.origin,
        [expected[0] + t(w * m[2]), expected[1] + t(w * m[3])]
    );
}

/// §13: сдвиг глифа Type 3 — по x на sign(W)·|FontMatrix·(W, 0)| (ревью диффа S1-18,
/// п. 3). Замер gs (`measurements.md`, 72 dpi, 40 pt, «AA»): у всех четырёх матриц
/// второй глиф на (+40, 0) пикселей при W = 1000 и на (−40, 0) при W = −1000. Обе
/// цепочки дают тот же сдвиг: gs — целое начало в 24.8, точная — Tm.
#[test]
fn type3_advance_along_x() {
    let device = Options {
        device: [1.0, 0.0, 0.0, -1.0, 0.0, 200.0],
        ..Options::default()
    };
    for matrix in [
        "0.001 0 0 0.001 0 0",
        "-0.001 0 0 0.001 0 0",
        "0 0.001 -0.001 0 0 0",
        "0.0008 0.0006 -0.0006 0.0008 0 0",
    ] {
        for width in [1000i64, -1000] {
            let font = format!(
                "<</Font <</F <</Type /Font /Subtype /Type3 /FontBBox [-1000 -1000 1000 1000] \
                 /FontMatrix [{matrix}] /CharProcs <</g 31 0 R>> /Encoding <</Differences \
                 [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [{width}]>>>>>>"
            );
            let bytes = Page::new(b"BT /F 40 Tf 150 100 Td (AA) Tj ET", font.as_bytes())
                .obj(31, &stream(b"", b"1000 0 d0 0 0 100 100 re f"))
                .size(200)
                .bytes();
            let (_, probe) = probe_with(&bytes, device, None);
            let [first, second] = [probe.glyphs[0], probe.glyphs[1]];
            let step = 40 * width.signum();
            let (a, b) = (first.gs.unwrap().origin, second.gs.unwrap().origin);
            assert_eq!(
                [pixel(b)[0] - pixel(a)[0], pixel(b)[1] - pixel(a)[1]],
                [step, 0],
                "{matrix} {width}"
            );
            let (a, b) = (first.exact.unwrap(), second.exact.unwrap());
            assert_eq!(
                [b[4] - a[4], b[5] - a[5]],
                [step as f64, 0.0],
                "{matrix} {width}"
            );
        }
    }
}

/// Положение ушло от gs по двум пунктам стандарта — скрытый показ (§8.11.3.1) и показ в
/// режиме 3 (§9.4.4): видимый глиф после них даёт обе записи `pdf.by_standard`, а не
/// последнюю (ревью диффа шага 5, п. 3); каждая — раз на страницу.
#[test]
fn moved_reports_every_clause() {
    let resources = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 32 /LastChar 66 /Widths [278 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 556 667] /FontDescriptor 30 0 R>>>> /Properties <</oc 20 0 R>>>>";
    let page = Page::new(
        b"BT /F 10 Tf 10 10 Td /OC /oc BDC (A) Tj EMC 3 Tr (A) Tj 0 Tr (B) Tj (B) Tj ET \
          BT /F 10 Tf 10 30 Td 3 Tr (A) Tj 0 Tr (B) Tj ET",
        resources,
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .obj(30, DESCRIPTOR)
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes();
    let (outcome, _) = probe_with(&page, Options::default(), None);
    let count = |clause: &str| {
        outcome
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains(clause))
            .count()
    };
    assert_eq!(
        (count("§8.11.3.1"), count("§9.4.4")),
        (1, 1),
        "{:?}",
        outcome.warnings
    );
}

/// `research/25` §26.1 (бриф S1-18, шаг 6): ширина `/Widths` у Type 1 и CFF — длина
/// вектора w₀·FontMatrix·(1, 0), w₀ = f32(W·k), k = 0,001/|FontMatrix·(1, 0)|: в длину
/// входят обе составляющие. Наклонная FontMatrix (xy ≠ 0) даёт тот же шаг, что прямая, —
/// W/1000·fs (ISO 32000-1 табл. 111: 1000 единиц — 1 единица текста); с одной xx шаг был бы
/// в √2 короче. W 500, `Tf` 10: 5 pt = 1280/256 ± 1.
#[test]
fn slanted_font_matrix_width() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /X /FirstChar 65 /LastChar 65 /Widths [500] /FontDescriptor 30 0 R>>>>>>";
    let bytes = Page::new(b"BT /F 10 Tf 10 10 Td (AAA) Tj ET", font)
        .obj(30, DESCRIPTOR)
        .bytes();
    let straight = steps(&probe_matrices(&bytes, None, Some([0.001, 0.0])));
    let slanted = steps(&probe_matrices(&bytes, None, Some([0.001, 0.001])));
    assert_eq!(straight, [1280, 1280]);
    for step in slanted {
        assert!((step - 1280).abs() <= 1, "{step}");
    }
    // Второй случай (ревью диффа шага 6, п. 6): откат «xx и в k, и в длине» (k =
    // 0,001/xx, длина |w₀·xx|) xx сокращает — шаг меняет только округление. W 400, `Tf`
    // 10: W/1000·fs = 4 pt = 1024/256 ровно; по §26.1 — 1024, с одной xx — 1023 (поиск по
    // формулам, scratchpad).
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /X /FirstChar 65 /LastChar 65 /Widths [400] /FontDescriptor 30 0 R>>>>>>";
    let bytes = Page::new(b"BT /F 10 Tf 10 10 Td (AAA) Tj ET", font)
        .obj(30, DESCRIPTOR)
        .bytes();
    let (a, b) = (f64::from(0.001f32), f64::from(0.001f32));
    // Шаг по длине ширины: trunc(f32(длина)·S·256), S = 10.
    let step = |length: f64| (f64::from(length as f32) * 10.0 * 256.0).trunc() as i64;
    let w0 = f64::from((400.0 * (0.001 / a.hypot(b))) as f32);
    let rule = step(((w0 * a).powi(2) + (w0 * b).powi(2)).sqrt());
    let w0_xx = f64::from((400.0 * (0.001 / a)) as f32);
    let only_xx = step(w0_xx * a);
    assert_eq!(rule, 400 * 10 * 256 / 1000);
    assert_ne!(rule, only_xx, "вход различает");
    assert_eq!(
        steps(&probe_matrices(&bytes, None, Some([0.001, 0.001]))),
        [rule, rule]
    );
}

/// `research/25` §26.1 п. 4 и §26.2: `Tc`/fs — деление в `f64` хранимых `f32`, сумма с
/// шириной → `f32` (не `f32`-деление). Вход, где они расходятся на единицу 24.8 (поиск по
/// формуле): W 556, `Tf` 1,5, `Tc` 0,376, Tm 100 — шаг trunc(f32(f32(0,556) + Tc/fs)·S·256)
/// с S = f32(1,5·100); с `f32`-делением — на единицу меньше.
#[test]
fn char_spacing_divides_in_f64() {
    let bytes = simple(
        b"BT /F 1.5 Tf 0.376 Tc 100 0 0 100 10 10 Tm (AA) Tj ET",
        200,
    );
    let (_, probe) = probe_with(&bytes, Options::default(), None);
    let (fs, tc) = (f64::from(1.5f32), f64::from(0.376f32));
    let w = f64::from((f64::from(0.556f32) + tc / fs) as f32);
    let s = f64::from((fs * 100.0) as f32);
    let want = (w * s * 256.0).trunc() as i64;
    let f32_div = f64::from((f64::from(0.556f32) + f64::from((tc / fs) as f32)) as f32);
    assert_ne!(want, (f32_div * s * 256.0).trunc() as i64, "вход различает");
    assert_eq!(steps(&probe), [want]);
}
