//! Харнес таблицы `research/22` §15 без устройства (бриф S1-24, Р16): поток — через
//! интерпретатор `ifpdf-content` (числа и `cm` как в движке), путь, обтравка, заливка и
//! обводка — через `ifpdf-raster`. Итог — канон пластины Black §15 (закрашенный пиксель
//! — краска ≥ 1; у всех случаев цвет `0 G`/`0 g`), сверка с таблицей. Входы —
//! `stroke_table.tsv`: строки §15 и замеров (`method/cases22.py`, числа без правки).
//! Случаи, где движок по стандарту расходится с gs, — [`STANDARD`]: ожидание там — итог
//! gs на равносильном входе. gs харнесу не нужен: он идёт и в CI на Linux и Windows.

use std::sync::Arc;

use ifpdf_content::{
    Clip, FillRule, Flow, GState, Interpreter, Options, Paint, PaintKind, Segment, Sink,
};
use ifpdf_model::{Bytes, Document, Limits as ModelLimits};
use ifpdf_raster::{
    Area, Cap, Coverage, Dash, Fill, Frame, Gradient, Join, Limits, PixelRect, Rule, Runs, Stroke,
    StrokeLimits, StrokeWork, clip, fill, stroke, stroke_area,
};
use sha2::{Digest, Sha256};

/// Строка таблицы.
#[derive(Clone)]
struct Case {
    name: String,
    width: String,
    height: String,
    dpi: u32,
    sa: String,
    ops: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    include_str!("stroke_table.tsv")
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            assert_eq!(f.len(), 7, "{line}");
            Case {
                name: f[0].into(),
                width: f[1].into(),
                height: f[2].into(),
                dpi: f[3].parse().unwrap(),
                sa: f[4].into(),
                ops: f[5].into(),
                expected: f[6].into(),
            }
        })
        .collect()
}

/// Тело `/G0` по столбцу SA (`research/22` §15; `cases22.py`, `extg_of`).
fn extg(sa: &str) -> Option<String> {
    match sa {
        "true" | "false" => Some(format!("<< /SA {sa} >>")),
        _ if sa.starts_with("/FL ") => Some(format!("<< {sa} >>")),
        _ if sa.starts_with("<<") => Some(sa.to_string()),
        _ => None,
    }
}

fn pdf(case: &Case) -> Vec<u8> {
    let g0 = extg(&case.sa);
    let content = match &g0 {
        Some(_) => format!("/G0 gs {}", case.ops),
        None => case.ops.clone(),
    };
    let resources = match &g0 {
        Some(body) => format!("/ExtGState << /G0 {body} >> "),
        None => String::new(),
    };
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content.as_bytes());
    stream.extend_from_slice(b"\nendstream");
    ifpdf_cos::testing::document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << {resources}>> \
             /Contents 4 0 R >>",
            case.width, case.height
        )
        .into_bytes(),
        stream,
    ])
}

/// Геометрия страницы `MediaBox [0 0 W H]` без `/Rotate` (`research/21` §1.2, §1.3,
/// §1.6): размер растра, матрица устройства, обтравка по умолчанию. На шаге 4 —
/// сверка с `ifpdf_render::geometry`.
struct Geometry {
    width: u32,
    height: u32,
    device: [f64; 6],
    clip: PixelRect,
}

fn geometry(w: &str, h: &str, dpi: u32) -> Geometry {
    let (w, h) = (
        w.parse::<f64>().unwrap() as f32,
        h.parse::<f64>().unwrap() as f32,
    );
    let dpi = f64::from(dpi);
    let width = (f64::from(w) * dpi / 72.0 + 0.5).floor() as u32;
    let height = (f64::from(h) * dpi / 72.0 + 0.5).floor() as u32;
    let r = (dpi / 72.0) as f32;
    let yy = (-dpi / 72.0) as f32;
    // §1.6: верх страницы — f32(f32(h·yy) + H), в `fixed` с отбрасыванием, затем к
    // пикселю с половиной вверх.
    let top = (h * yy) + height as f32;
    let top = (((f64::from(top) * 256.0).trunc() as i64 + 128) >> 8) as i32;
    Geometry {
        width,
        height,
        device: [
            f64::from(r),
            0.0,
            0.0,
            f64::from(yy),
            0.0,
            f64::from(height),
        ],
        clip: PixelRect {
            x0: 0,
            y0: top,
            x1: width as i32,
            y1: height as i32,
        },
    }
}

fn raster_path(path: &ifpdf_content::Path, matrix: [f32; 6]) -> ifpdf_raster::Path {
    let mut p = ifpdf_raster::Path::new(matrix);
    for segment in &path.segments {
        match *segment {
            Segment::Move(x, y) => p.move_to(x, y),
            Segment::Line(x, y) => p.line_to(x, y),
            Segment::Curve(a, b, c, d, e, f) => p.curve_to(a, b, c, d, e, f),
            Segment::Rect(x, y, w, h) => p.rect(x, y, w, h),
            Segment::Close => p.close(),
        }
    }
    p
}

fn rule(r: FillRule) -> Rule {
    match r {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    }
}

/// Как рисовать обводку: прямой покраской или областью (Р7, A2).
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Direct,
    Area,
}

/// Пластина Black: закрашено или нет.
struct Painter {
    geo: Geometry,
    frame: Frame,
    dpi: u32,
    mode: Mode,
    /// Режим gs (`Stroke::gs`, ревью диффа шагов 4–5, п. 2).
    gs: bool,
    plane: Vec<bool>,
    gradient: Gradient,
    work: StrokeWork,
    error: Option<String>,
}

impl Painter {
    fn new(geo: Geometry, dpi: u32, mode: Mode, gs: bool) -> Painter {
        let frame = Frame::new(geo.width, geo.height).unwrap();
        let plane = vec![false; geo.width as usize * geo.height as usize];
        Painter {
            geo,
            frame,
            dpi,
            mode,
            gs,
            plane,
            gradient: Gradient::default(),
            work: StrokeWork::default(),
            error: None,
        }
    }

    fn paint(&mut self, runs: &Runs) {
        for (row, spans) in runs.rows() {
            for [a, z] in spans {
                for x in *a..*z {
                    let (x, y) = (x as usize, row as usize);
                    if x < self.geo.width as usize && y < self.geo.height as usize {
                        self.plane[y * self.geo.width as usize + x] = true;
                    }
                }
            }
        }
    }

    /// Область цепочки обтравки; допуск спрямления — у каждого узла свой, момента
    /// установки обтравки (S1-14).
    fn area(&self, node: &Arc<Clip>) -> Area {
        match &**node {
            Clip::Page => Area::Rect(self.geo.clip),
            Clip::Path {
                parent,
                path,
                ctm,
                rule: r,
                flatness,
            } => {
                let old = self.area(parent);
                let p = raster_path(path, ctm.gs);
                match clip::clip(
                    &old,
                    &p,
                    rule(*r),
                    *flatness,
                    &self.frame,
                    &Limits::default(),
                )
                .unwrap()
                {
                    Some((area, _)) => area,
                    None => old,
                }
            }
            Clip::Text { parent, .. } => self.area(parent),
        }
    }

    fn stroke(&mut self, p: &ifpdf_raster::Path, state: &GState<'_>, area: &Area) {
        let line = &state.line;
        let array: Vec<f32> = line.dash.array.iter().map(|v| *v as f32).collect();
        let s = Stroke {
            width: line.width as f32,
            cap: match line.cap {
                0 => Cap::Butt,
                1 => Cap::Round,
                2 => Cap::Square,
                _ => Cap::Triangle,
            },
            join: match line.join {
                0 => Join::Miter,
                1 => Join::Round,
                2 => Join::Bevel,
                3 => Join::None,
                _ => Join::Triangle,
            },
            miter: line.miter as f32,
            dash: (!array.is_empty()).then_some(Dash {
                array: &array,
                phase: line.dash.phase,
            }),
            // Харнес повторяет устройство gs: `/SA` по умолчанию — ниже 150 dpi, как в
            // каноне §15. Умолчание стандарта (`false`) — у устройства `ifpdf-render`, его
            // сверка — `tests/stroke.rs` и `synthetic.rs` на равносильном входе.
            adjust: state.stroke_adjust.unwrap_or(self.dpi < 150),
            gs_adjust: state.stroke_adjust.unwrap_or(self.dpi < 150),
            gs: self.gs,
            glyph: false,
            flatness: state.flatness,
            variant: ifpdf_raster::Variant::Opaque,
            reflected: true,
            clip: area,
            frame: &self.frame,
            fill_limits: &Limits::default(),
            limits: &StrokeLimits::default(),
        };
        let result = match self.mode {
            Mode::Direct => {
                let mut runs_all = Vec::new();
                let r = stroke(p, &s, &mut self.gradient, &mut self.work, &mut |runs| {
                    runs_all.push(runs.clone());
                    Ok(())
                });
                for runs in &runs_all {
                    self.paint(runs);
                }
                r
            }
            Mode::Area => {
                stroke_area(p, &s, &mut self.gradient, &mut self.work).map(|runs| self.paint(&runs))
            }
        };
        if let Err(e) = result {
            self.error = Some(e.to_string());
        }
    }
}

impl Sink for Painter {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Path {
            path,
            fill: rule_of,
            stroke: stroked,
            ..
        } = &paint.kind
        else {
            return Flow::Continue;
        };
        if !paint.visible {
            return Flow::Continue;
        }
        let state = paint.state;
        let area = self.area(&state.clip);
        let p = raster_path(path, state.ctm.gs);
        if let Some(r) = rule_of {
            let f = Fill {
                rule: rule(*r),
                coverage: Coverage::AnyPart,
                variant: ifpdf_raster::Variant::Opaque,
                flatness: state.flatness,
                clip: &area,
                frame: &self.frame,
                limits: &Limits::default(),
            };
            let (runs, _) = fill(&p, &f).unwrap();
            Painter::paint(self, &runs);
        }
        if *stroked {
            self.stroke(&p, state, &area);
        }
        Flow::Continue
    }
}

/// Канон §15: строки `yA-B:x1-x2,…`, одинаковые подряд — одной группой.
fn canon(w: usize, h: usize, ink: &[bool]) -> String {
    let mut rows = Vec::with_capacity(h);
    for y in 0..h {
        let row = &ink[y * w..(y + 1) * w];
        let mut runs = Vec::new();
        let mut x = 0;
        while x < w {
            if row[x] {
                let s = x;
                while x < w && row[x] {
                    x += 1;
                }
                runs.push(if x - 1 > s {
                    format!("{s}-{}", x - 1)
                } else {
                    format!("{s}")
                });
            } else {
                x += 1;
            }
        }
        rows.push(runs.join(","));
    }
    let mut groups = Vec::new();
    let mut y = 0;
    while y < h {
        if !rows[y].is_empty() {
            let s = y;
            while y + 1 < h && rows[y + 1] == rows[s] {
                y += 1;
            }
            let head = if y > s {
                format!("y{s}-{y}:")
            } else {
                format!("y{s}:")
            };
            groups.push(head + &rows[s]);
        }
        y += 1;
    }
    groups.join("; ")
}

/// Итог §15: короткий канон, длинный — число, рамка и хеш.
fn summary(w: usize, h: usize, ink: &[bool]) -> String {
    let c = canon(w, h, ink);
    if c.is_empty() {
        return "пусто".into();
    }
    if c.chars().count() <= 140 {
        return c;
    }
    let points: Vec<(usize, usize)> = ink
        .iter()
        .enumerate()
        .filter(|(_, b)| **b)
        .map(|(i, _)| (i % w, i / w))
        .collect();
    let (x0, x1) = (
        points.iter().map(|p| p.0).min().unwrap(),
        points.iter().map(|p| p.0).max().unwrap(),
    );
    let (y0, y1) = (
        points.iter().map(|p| p.1).min().unwrap(),
        points.iter().map(|p| p.1).max().unwrap(),
    );
    let hash = Sha256::digest(c.as_bytes());
    let hex: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{} px; x {x0}–{x1}, y {y0}–{y1}; хеш {hex}", points.len())
}

/// Рендер случая: итог и счёт обводки.
fn render(case: &Case, mode: Mode) -> Result<(String, StrokeWork), String> {
    let (w, h, plane, work) = raster(case, mode)?;
    Ok((summary(w, h, &plane), work))
}

/// Рендер случая: размер, пластина, счёт обводки.
fn raster(case: &Case, mode: Mode) -> Result<(usize, usize, Vec<bool>, StrokeWork), String> {
    raster_in(case, mode, false)
}

/// То же в режиме gs или без него.
fn raster_in(
    case: &Case,
    mode: Mode,
    gs: bool,
) -> Result<(usize, usize, Vec<bool>, StrokeWork), String> {
    let bytes = pdf(case);
    let doc = Document::open(Bytes::from(bytes), &ModelLimits::default()).unwrap();
    let geo = geometry(&case.width, &case.height, case.dpi);
    let options = Options {
        device: geo.device,
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut painter = Painter::new(geo, case.dpi, mode, gs);
    interpreter.run(&page, &mut painter).unwrap();
    if let Some(e) = painter.error {
        return Err(e);
    }
    let (w, h) = (painter.geo.width as usize, painter.geo.height as usize);
    Ok((w, h, painter.plane, painter.work))
}

/// Случаи шага 2: без кривых и пунктира.
fn polyline(case: &Case) -> bool {
    let curves = case
        .ops
        .split_whitespace()
        .any(|t| matches!(t, "c" | "v" | "y" | "d"));
    !curves && !case.sa.contains("/D")
}

/// Равносильный вход gs у известного расхождения.
enum Equivalent {
    /// Поток того же размера и разрешения; итог gs — в [`STANDARD`].
    Ops(&'static str),
    /// Строка таблицы «контур» (the dump `contour_rows` that built it is deleted, S1-81-P5):
    /// свой контур кусков заливкой при 72 dpi;
    /// итог gs — в самой строке.
    Row(&'static str),
    /// Нет: только счёт.
    None,
}

/// Причина у тонкой ненулевой обводки (ответ координатора 2026-11-29, `review.md`).
const THIN: &str = "ISO 32000-1 §10.6.4: ненулевая толщина — каждый задетый пиксель; у gs \
                    тонкий путь (research/22 §4.1, §4.2); вход gs — контур кусков заливкой";
/// То же у осевого отрезка при неравномерной матрице (`research/22` §3 п. 6).
const THIN_AXIS: &str = "ISO 32000-1 §10.6.4: ненулевая толщина — каждый задетый пиксель; \
                         у gs осевой отрезок неравномерной матрицы тонкий (research/22 §3 \
                         п. 6); вход gs — контур кусков заливкой";

/// Известные расхождения с gs (решение Ильи 2026-11-29 «стандарт сильнее gs»;
/// `docs/tasks/S1-24/measurements.md` §8): случай, равносильный вход для gs (тот же
/// рисунок по стандарту, у gs без расхождения), итог gs на нём (`method/gs.py`,
/// `page_summary`, прогон 2026-11-29; у [`Equivalent::Row`] — в строке), причина. Свой
/// итог на случае и на равносильном входе должен быть равен итогу gs; в
/// `StrokeWork::gs_differs` случай считается. Равносильного входа нет —
/// [`Equivalent::None`]: тогда только счёт.
///
/// Ревью диффа шагов 4–5 (решения координатора): тонкая ненулевая при подгонке — тонкий
/// путь, как у gs (§10.6.5), полоса √2 — как у gs; случаи А18, А19, А30, А36, И3, И5,
/// И11, ТЛ-1, ТЛ-2 (подгонка харнеса ниже 150 dpi), Г9 и Г10 сверяются с каноном gs
/// напрямую. Строки «контур» первых девяти остаются обычными случаями: заливка контура
/// против gs.
const STANDARD: [(&str, Equivalent, &str, &str); 16] = [
    (
        "Ж23",
        Equivalent::Ops(
            "0 G 1 w 1.55859375 10 m 2.046875 10 l 2.53515625 10 m 3.0234375 10 l 3.51171875 \
             10 m 4 10 l S",
        ),
        "y9-10:1-3",
        "§8.4.3.6: мелкий пунктир — штрихи (у gs сплошная, §10.2); вход — штрихи подпутями",
    ),
    (
        "Ж25",
        Equivalent::Ops(
            "0 G 2 w 2.49609375 10 m 2.796875 10 l 3.09765625 10 m 3.3984375 10 l 3.69921875 \
             10 m 4 10 l S",
        ),
        "y9-10:2-3",
        "§8.4.3.6: мелкий пунктир — штрихи; вход — штрихи подпутями",
    ),
    (
        "Ж27",
        Equivalent::Ops(
            "0 G 4 w 2.76953125 10 m 3.015625 10 l 3.26171875 10 m 3.5078125 10 l 3.75390625 \
             10 m 4 10 l S",
        ),
        "y8-11:2-3",
        "§8.4.3.6: мелкий пунктир — штрихи; вход — штрихи подпутями",
    ),
    (
        "Ж29",
        Equivalent::Ops(
            "0 G 2.01 w 2.49609375 10 m 2.796875 10 l 3.09765625 10 m 3.3984375 10 l \
             3.69921875 10 m 4 10 l S",
        ),
        "y8-11:2-3",
        "§8.4.3.6: мелкий пунктир — штрихи; вход — штрихи подпутями",
    ),
    (
        "Ж41",
        Equivalent::Ops("0 G 1 w [2 1 3 2 1 3] 0 d 2 30 m 10 30 l 30 30 l S"),
        "y9-10:2-3,5-7,10,14-15,17-19,22,26-27,29",
        "§8.4.3.6: массив идёт по порядку; у gs после вершины a[0] вместо a[1] (§10.3 п. 4); \
         вход — тот же массив дважды (чётный, ошибки нет)",
    ),
    (
        "Ж49",
        Equivalent::None,
        "",
        "§8.4.3.6: мелкий пунктир при повороте — штрихи; равносильного входа нет: подпути \
         штрихов в повёрнутом пространстве не ложатся на сетку `fixed` точно",
    ),
    ("А21", Equivalent::Row("А21-контур"), "", THIN),
    ("А22", Equivalent::Row("А22-контур"), "", THIN),
    ("А24", Equivalent::Row("А24-контур"), "", THIN),
    ("А25", Equivalent::Row("А25-контур"), "", THIN),
    ("А27", Equivalent::Row("А27-контур"), "", THIN),
    ("А28", Equivalent::Row("А28-контур"), "", THIN),
    ("З8", Equivalent::Row("З8-контур"), "", THIN),
    ("Г25", Equivalent::Row("Г25-контур"), "", THIN_AXIS),
    ("Г26", Equivalent::Row("Г26-контур"), "", THIN_AXIS),
    ("И16", Equivalent::Row("И16-контур"), "", THIN),
];

fn check(select: impl Fn(&Case) -> bool) -> (usize, Vec<String>) {
    let mut total = 0;
    let mut bad = Vec::new();
    let all = cases();
    for case in all.iter().filter(|c| select(c)) {
        total += 1;
        if let Some((_, equivalent, expected, _)) =
            STANDARD.iter().find(|(name, ..)| *name == case.name)
        {
            let ours = render(case, Mode::Direct);
            let counted = matches!(&ours, Ok((_, work)) if work.gs_differs >= 1);
            let other = match equivalent {
                Equivalent::Ops(ops) => Some(Case {
                    ops: ops.to_string(),
                    ..case.clone()
                }),
                Equivalent::Row(row) => Some(
                    all.iter()
                        .find(|c| c.name == *row)
                        .unwrap_or_else(|| panic!("нет строки {row}"))
                        .clone(),
                ),
                Equivalent::None => None,
            };
            let expected = match equivalent {
                Equivalent::Row(_) => other.as_ref().map_or("", |c| c.expected.as_str()),
                _ => expected,
            };
            let same = match &other {
                Some(other) => {
                    let theirs = render(other, Mode::Direct);
                    matches!((&ours, &theirs), (Ok((a, _)), Ok((b, w)))
                        if a == expected && b == expected && w.gs_differs == 0)
                }
                None => true,
            };
            if !(counted && same) {
                bad.push(format!(
                    "{} (по стандарту): {:?}, ожидание {expected}",
                    case.name,
                    ours.map(|(got, work)| (got, work.gs_differs))
                ));
            }
            continue;
        }
        match render(case, Mode::Direct) {
            Ok((got, _)) if got == case.expected => {}
            Ok((got, _)) => bad.push(format!(
                "{}\n  ожидание: {}\n  итог:     {got}",
                case.name, case.expected
            )),
            Err(e) => bad.push(format!("{}: {e}", case.name)),
        }
    }
    (total, bad)
}

/// Шаг 3: все случаи таблицы — §15 и замеры автора и шага 0.
#[test]
fn table_all() {
    let (total, bad) = check(|_| true);
    eprintln!("таблица: совпало {} из {total}", total - bad.len());
    assert!(total >= 384, "{total}");
    assert!(
        bad.is_empty(),
        "не совпало {} из {total}:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn table_polylines() {
    let (total, bad) = check(polyline);
    assert!(total > 150, "{total}");
    assert!(
        bad.is_empty(),
        "не совпало {} из {total}:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// Ревью диффа шагов 4–5, п. 1: при подгонке ненулевая толщина тоньше пикселя —
/// однопиксельная линия (ISO 32000-1 §10.6.5), тонкий путь gs. Диагональ А30 (`0.9999 w`
/// под 53°, 72 dpi, подгонка харнеса) — по пикселю в строке, канон gs §15, без счёта.
/// Тот же поток без подгонки (`/SA false`) — каждый задетый пиксель (§10.6.4): в строке
/// больше пикселя, счёт 1. Откат (тонкий путь только у `0 w`) тест валит.
#[test]
fn thin_with_adjust_is_single_pixel_line() {
    let all = cases();
    let case = all.iter().find(|c| c.name == "А30").unwrap();
    assert_eq!(case.sa, "умолч.");
    let rows = |case: &Case| {
        let (w, h, ink, work) = raster(case, Mode::Direct).unwrap();
        let per_row: Vec<usize> = (0..h)
            .map(|y| ink[y * w..(y + 1) * w].iter().filter(|&&b| b).count())
            .filter(|&n| n > 0)
            .collect();
        (per_row, work.gs_differs)
    };
    let (adjusted, counted) = rows(case);
    assert!(
        adjusted.len() > 10 && adjusted.iter().all(|&n| n == 1),
        "{adjusted:?}"
    );
    assert_eq!(counted, 0);
    assert_eq!(render(case, Mode::Direct).unwrap().0, case.expected);
    let plain = Case {
        sa: "false".into(),
        ..case.clone()
    };
    let (pieces, counted) = rows(&plain);
    assert!(pieces.iter().any(|&n| n > 1), "{pieces:?}");
    assert_eq!(counted, 1);
}

/// Режим gs (ревью диффа шагов 4–5, п. 2; повторное ревью, п. 2): каждая строка таблицы —
/// и случаи [`STANDARD`], и строки «контур» — в режиме gs равна канону gs из таблицы, счёт
/// 0. Переключатели растеризатора: мелкий пунктир (Ж23, Ж25, Ж27, Ж29, Ж49), ошибка `a[0]`
/// (Ж41), тонкий путь без подгонки (А21, А22 при 150 dpi, А24…А28 выше, З8, Г25, Г26,
/// И16 — с `/SA false` или без `/SA` при 150 dpi и выше). Откат любого из трёх тест валит
/// (`a[0]` — на Ж41).
#[test]
fn gs_mode_equals_gs_canon() {
    let all = cases();
    let mut bad = Vec::new();
    for case in &all {
        match raster_in(case, Mode::Direct, true) {
            Ok((w, h, ink, work)) => {
                let got = summary(w, h, &ink);
                if got != case.expected || work.gs_differs != 0 {
                    bad.push(format!(
                        "{}: счёт {}\n  ожидание: {}\n  итог:     {got}",
                        case.name, work.gs_differs, case.expected
                    ));
                }
            }
            Err(e) => bad.push(format!("{}: {e}", case.name)),
        }
    }
    eprintln!(
        "режим gs: равно канону {} из {}",
        all.len() - bad.len(),
        all.len()
    );
    assert!(all.len() >= 384, "{}", all.len());
    assert!(
        bad.is_empty(),
        "не равно канону gs {} из {}:\n{}",
        bad.len(),
        all.len(),
        bad.join("\n")
    );
}

/// Р7, A2: объединение кусков = множество пикселей прямой покраски, на всех случаях.
#[test]
fn area_equals_direct_paint() {
    for case in &cases() {
        let direct = render(case, Mode::Direct).map(|r| r.0);
        let area = render(case, Mode::Area).map(|r| r.0);
        assert_eq!(direct, area, "{}", case.name);
    }
}

/// A7: цель Windows — только MSVC (`mul_add` UCRT; на `windows-gnu` неверен,
/// rust-lang/rust#140515).
#[test]
fn windows_target_is_msvc() {
    let (windows, msvc) = std::hint::black_box((cfg!(windows), cfg!(target_env = "msvc")));
    assert!(!windows || msvc, "цель Windows — x86_64-pc-windows-msvc");
}
