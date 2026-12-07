//! Сцены S1-27 (A4, A5, A8, A9, A10): документы и ожидание пластин формулой. Общие для
//! тестов (`tests/plates.rs`, `tests/golden.rs`) и примера `examples/scenes.rs`.
//!
//! Страницы 72 dpi, прямоугольники по сетке пикселей. Ожидание пластины — операции по
//! порядку отрисовки: «выбить и закрасить», «`All`», «только эти пластины»
//! (оверпринт). Уровень тона: путь K (`k`, DeviceCMYK) и путь T (Separation и DeviceN
//! напрямую, `All`) — `docs/research/23_gs_color_rules.md` §5.2, §5.4, §5.5;
//! DeviceGray 0 → K 255, 0,5 → K 127 — `docs/research/20_render_like_ghostscript.md`
//! §2.1, §3.5 (замеры `tiffsep`).
#![allow(dead_code)]

use std::sync::Arc;

use ifpdf_draw::{
    Affine, Alternate, Blend, Cap, Draw, DrawLimits, FillRule, FontId, FormSpec, GState,
    GroupSpace, GroupSpec, Info, Ink, Join, Layer, LayerId, Line, Mask, MaskKind, NewPage, Paint,
    Path, PdfDate, Process, Rect, Render, Text, Trapped,
};
use ifpdf_model::{Document, Limits, SaveOptions, Version};

/// Уровень 8 бит пути K для компоненты `c` DeviceCMYK (`research/23` §5.2, §5.5).
pub fn level_k(c: f64) -> u8 {
    let c = f64::from(c as f32);
    let u = (c * 65535.0).floor() as u32;
    let frac = (u >> 1) - (u >> 13);
    let cv = 2 * frac + (frac >> 11);
    (cv >> 8) as u8
}

/// Уровень 8 бит пути T для тона `t` (`research/23` §5.4, §5.5).
pub fn level_t(t: f64) -> u8 {
    let t = f64::from(t as f32);
    let frac = if t <= 0.0 {
        0
    } else if t >= 1.0 {
        32760
    } else {
        (t * 32760.0 + 0.5).floor() as u32
    };
    let cv = 2 * frac + (frac >> 11);
    (cv >> 8) as u8
}

/// Прямоугольник пикселей `[x0, y0, x1, y1)` в единицах страницы (y вверх).
pub type Area = [u32; 4];

/// Операция ожидания.
#[derive(Clone, Debug)]
pub enum Op {
    /// Выбить все пластины и закрасить названные.
    Knock(Area, Vec<(&'static str, u8)>),
    /// Только названные пластины (оверпринт, `None` — пустой список).
    Only(Area, Vec<(&'static str, u8)>),
    /// `All`: все пластины.
    All(Area, u8),
    /// Выбить C, M, Y, K и закрасить названные; плашки сохранены (оверпринт
    /// DeviceCMYK при OPM 0 и DeviceGray: `research/20` §3.7, п. 1, 3).
    Process(Area, Vec<(&'static str, u8)>),
    /// Как `Knock`, но уровень — формулой смешения без модели округления: допуск ±1
    /// (прозрачность).
    Blend(Area, Vec<(&'static str, u8)>),
    /// Строка текста на белом: все пластины выбиты, названная — свободна (растр глифов
    /// формулой не считается), но в области есть закрашенные отсчёты.
    Glyphs(Area, &'static str),
}

/// Допуск уровня в областях `Op::Blend`.
pub const BLEND_SLACK: u8 = 1;

const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// Ожидание страницы.
#[derive(Clone, Debug)]
pub struct Expect {
    pub width: u32,
    pub height: u32,
    /// Плашки в порядке регистрации.
    pub spots: Vec<&'static str>,
    /// Ставилась `All`.
    pub all: bool,
    pub ops: Vec<Op>,
}

impl Expect {
    /// Пластины: имя и отсчёты сверху вниз.
    pub fn planes(&self) -> Vec<(String, Vec<u8>)> {
        let mut names: Vec<String> = ["Cyan", "Magenta", "Yellow", "Black"]
            .iter()
            .map(|n| n.to_string())
            .collect();
        names.extend(self.spots.iter().map(|n| n.to_string()));
        let size = (self.width * self.height) as usize;
        let mut planes: Vec<(String, Vec<u8>)> =
            names.into_iter().map(|n| (n, vec![0u8; size])).collect();
        for op in &self.ops {
            let (area, knock, levels, all, process) = match op {
                Op::Knock(area, levels) | Op::Blend(area, levels) => {
                    (area, true, levels.as_slice(), None, false)
                }
                Op::Glyphs(area, _) => (area, true, &[][..], None, false),
                Op::Only(area, levels) => (area, false, levels.as_slice(), None, false),
                Op::All(area, level) => (area, false, &[][..], Some(*level), false),
                Op::Process(area, levels) => (area, false, levels.as_slice(), None, true),
            };
            let [x0, y0, x1, y1] = *area;
            for y in y0..y1 {
                let row = self.height - 1 - y;
                for x in x0..x1 {
                    let at = (row * self.width + x) as usize;
                    for (name, plane) in planes.iter_mut() {
                        if let Some(level) = all {
                            plane[at] = level;
                            continue;
                        }
                        if knock || (process && PROCESS.contains(&name.as_str())) {
                            plane[at] = 0;
                        }
                        if let Some((_, level)) = levels.iter().find(|(n, _)| n == name) {
                            plane[at] = *level;
                        }
                    }
                }
            }
        }
        planes
    }
}

impl Expect {
    /// Допуск каждого отсчёта: `BLEND_SLACK` в последней покрывшей его области
    /// `Op::Blend`, иначе 0.
    pub fn slack(&self) -> Vec<u8> {
        let mut slack = vec![0u8; (self.width * self.height) as usize];
        for op in &self.ops {
            let (area, value) = match op {
                Op::Blend(area, _) => (area, BLEND_SLACK),
                Op::Knock(area, _)
                | Op::Only(area, _)
                | Op::Process(area, _)
                | Op::Glyphs(area, _) => (area, 0),
                Op::All(area, _) => (area, 0),
            };
            let [x0, y0, x1, y1] = *area;
            for y in y0..y1 {
                let row = self.height - 1 - y;
                for x in x0..x1 {
                    slack[(row * self.width + x) as usize] = value;
                }
            }
        }
        slack
    }
}

impl Expect {
    /// Области строк текста: (пластина, область) — отсчёты пластины в области
    /// сравниваются не с ожиданием, а «есть закрашенные».
    pub fn glyphs(&self) -> Vec<(&'static str, Area)> {
        self.ops
            .iter()
            .filter_map(|op| match op {
                Op::Glyphs(area, plane) => Some((*plane, *area)),
                _ => None,
            })
            .collect()
    }
}

/// Сцена: документ и ожидание страниц (`None` — только классы gs).
pub struct Scene {
    pub name: &'static str,
    pub doc: Document,
    pub pages: Vec<Option<Expect>>,
}

impl Scene {
    pub fn bytes(&self) -> Vec<u8> {
        self.doc
            .save(&SaveOptions::default())
            .unwrap()
            .bytes
            .to_vec()
    }
}

pub const V14: Version = Version { major: 1, minor: 4 };

fn rect(area: Area) -> Path {
    let [x0, y0, x1, y1] = area.map(f64::from);
    Path::from_rect(x0, y0, x1 - x0, y1 - y0)
}

fn fill(canvas: &mut ifpdf_draw::Canvas<'_>, area: Area, paint: Paint) {
    canvas.fill(&rect(area), FillRule::NonZero, &paint).unwrap();
}

fn page(width: u32, height: u32) -> NewPage {
    NewPage::new(Rect::new(0.0, 0.0, f64::from(width), f64::from(height)))
}

fn spot(name: &str, alternate: Alternate) -> Ink {
    Ink::Spot {
        name: name.into(),
        alternate,
    }
}

const FULL: Area = [0, 0, 200, 100];

/// Сцена 1 (часть 1): Device-цвет, краски, наборы, линии и отсечение, форма с
/// поворотами — по странице на тему.
pub fn part1() -> Scene {
    let mut doc = Document::new(V14, &Limits::default()).unwrap();
    let mut draw = Draw::new(DrawLimits::default());
    let mut pages = Vec::new();
    device(&mut draw, &mut doc, &mut pages);
    inks(&mut draw, &mut doc, &mut pages);
    sets(&mut draw, &mut doc, &mut pages);
    lines(&mut draw, &mut doc, &mut pages);
    forms(&mut draw, &mut doc, &mut pages);
    boxes(&mut draw, &mut doc, &mut pages);
    Scene {
        name: "s127_part1",
        doc,
        pages,
    }
}

fn commit(
    draw: &mut Draw,
    doc: &mut Document,
    pages: &mut Vec<Option<Expect>>,
    f: impl FnOnce(&mut ifpdf_draw::Canvas<'_>),
    expect: Option<Expect>,
) {
    let mut canvas = draw.canvas();
    f(&mut canvas);
    let drawing = canvas.finish();
    draw.page(doc, &page(200, 100), drawing).unwrap();
    pages.push(expect);
}

fn device(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let cmyk = [
        ([0, 20, 20, 40], [1.0, 0.0, 0.0, 0.0]),
        ([20, 20, 40, 40], [0.0, 0.5, 0.0, 0.0]),
        ([40, 20, 60, 40], [0.0, 0.0, 0.75, 0.0]),
        ([60, 20, 80, 40], [0.1, 0.2, 0.3, 0.4]),
        ([80, 20, 100, 40], [0.0, 0.0, 0.0, 0.0]),
        ([100, 20, 120, 40], [0.25, 0.25, 0.25, 0.25]),
    ];
    let gray = [
        ([0, 0, 20, 20], 0.0, 255),
        ([20, 0, 40, 20], 0.5, 127),
        ([40, 0, 60, 20], 1.0, 0),
    ];
    let mut ops = vec![Op::Knock(FULL, vec![("Magenta", level_k(0.25))])];
    for (area, value, k) in gray {
        ops.push(Op::Knock(area, vec![("Black", k)]));
        let _ = value;
    }
    for (area, c) in cmyk {
        ops.push(Op::Knock(
            area,
            vec![
                ("Cyan", level_k(c[0])),
                ("Magenta", level_k(c[1])),
                ("Yellow", level_k(c[2])),
                ("Black", level_k(c[3])),
            ],
        ));
    }
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            fill(canvas, FULL, Paint::Cmyk([0.0, 0.25, 0.0, 0.0]));
            for (area, value, _) in gray {
                fill(canvas, area, Paint::Gray(value));
            }
            for (area, c) in cmyk {
                fill(canvas, area, Paint::Cmyk(c));
            }
        },
        Some(Expect {
            width: 200,
            height: 100,
            spots: vec![],
            all: false,
            ops,
        }),
    );
    // RGB: только классы gs (перевод цвета — правило S1-15).
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            fill(canvas, [0, 0, 50, 50], Paint::Rgb([1.0, 0.0, 0.0]));
            fill(canvas, [50, 0, 100, 50], Paint::Rgb([0.5, 0.5, 0.5]));
            fill(canvas, [100, 0, 150, 50], Paint::Rgb([0.0, 0.0, 0.0]));
            fill(canvas, [0, 50, 50, 100], Paint::Lab([50.0, 20.0, -30.0]));
        },
        None,
    );
}

fn inks(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let gold = draw
        .ink(spot("Gold", Alternate::Cmyk([0.0, 0.2, 0.8, 0.1])))
        .unwrap();
    let lab = draw
        .ink(spot("Lab Ink", Alternate::Lab([60.0, 40.0, -20.0])))
        .unwrap();
    let cyan = draw.ink(Ink::Process(Process::Cyan)).unwrap();
    let none = draw.ink(Ink::None).unwrap();
    let all = draw.ink(Ink::All).unwrap();
    let tints = [0.0, 0.5, 1.0];
    let mut ops = vec![Op::Knock(FULL, vec![("Magenta", 255)])];
    for (i, t) in tints.iter().enumerate() {
        let x = 20 * i as u32;
        ops.push(Op::Knock([x, 0, x + 20, 20], vec![("Gold", level_t(*t))]));
        ops.push(Op::Knock(
            [x, 20, x + 20, 40],
            vec![("Lab Ink", level_t(*t))],
        ));
    }
    ops.push(Op::Knock([60, 0, 80, 20], vec![("Cyan", level_t(0.5))]));
    ops.push(Op::Only([80, 0, 100, 20], vec![]));
    ops.push(Op::All([100, 0, 120, 20], level_t(0.5)));
    ops.push(Op::All([120, 0, 140, 20], level_t(1.0)));
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            fill(canvas, FULL, Paint::Cmyk([0.0, 1.0, 0.0, 0.0]));
            for (i, t) in tints.iter().enumerate() {
                let x = 20 * i as u32;
                fill(canvas, [x, 0, x + 20, 20], Paint::Ink(gold, *t));
                fill(canvas, [x, 20, x + 20, 40], Paint::Ink(lab, *t));
            }
            fill(canvas, [60, 0, 80, 20], Paint::Ink(cyan, 0.5));
            fill(canvas, [80, 0, 100, 20], Paint::Ink(none, 1.0));
            fill(canvas, [100, 0, 120, 20], Paint::Ink(all, 0.5));
            fill(canvas, [120, 0, 140, 20], Paint::Ink(all, 1.0));
        },
        Some(Expect {
            width: 200,
            height: 100,
            spots: vec!["Gold", "Lab Ink"],
            all: true,
            ops,
        }),
    );
}

fn sets(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let a = draw
        .ink(spot("Spot A", Alternate::Cmyk([0.5, 0.0, 0.0, 0.2])))
        .unwrap();
    let b = draw
        .ink(spot("Spot B", Alternate::Cmyk([0.0, 0.3, 0.6, 0.0])))
        .unwrap();
    let c2 = draw
        .ink(spot("Spot C", Alternate::Cmyk([0.0, 0.0, 0.2, 0.7])))
        .unwrap();
    let cyan = draw.ink(Ink::Process(Process::Cyan)).unwrap();
    let pair = draw.ink_set(&[a, b]).unwrap();
    let nchannel = draw.ink_set(&[cyan, c2]).unwrap();
    let ops = vec![
        Op::Knock(FULL, vec![("Yellow", level_k(0.5))]),
        Op::Knock(
            [0, 0, 20, 20],
            vec![("Spot A", level_t(0.5)), ("Spot B", level_t(1.0))],
        ),
        Op::Knock(
            [20, 0, 40, 20],
            vec![("Spot A", level_t(0.0)), ("Spot B", level_t(0.25))],
        ),
        Op::Knock(
            [40, 0, 60, 20],
            vec![("Cyan", level_t(1.0)), ("Spot C", level_t(0.5))],
        ),
        Op::Knock(
            [60, 0, 80, 20],
            vec![("Cyan", level_t(0.25)), ("Spot C", level_t(0.75))],
        ),
    ];
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            fill(canvas, FULL, Paint::Cmyk([0.0, 0.0, 0.5, 0.0]));
            fill(canvas, [0, 0, 20, 20], Paint::Set(pair, vec![0.5, 1.0]));
            fill(canvas, [20, 0, 40, 20], Paint::Set(pair, vec![0.0, 0.25]));
            fill(
                canvas,
                [40, 0, 60, 20],
                Paint::Set(nchannel, vec![1.0, 0.5]),
            );
            fill(
                canvas,
                [60, 0, 80, 20],
                Paint::Set(nchannel, vec![0.25, 0.75]),
            );
        },
        Some(Expect {
            width: 200,
            height: 100,
            spots: vec!["Spot A", "Spot B", "Spot C"],
            all: false,
            ops,
        }),
    );
}

fn lines(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let black = Paint::Cmyk([0.0, 0.0, 0.0, 1.0]);
    let butt = Line {
        width: 2.0,
        ..Line::default()
    };
    let dashed = Line {
        width: 2.0,
        dash: Some((vec![10.0, 5.0], 0.0)),
        ..Line::default()
    };
    let square = Line {
        width: 2.0,
        cap: Cap::Square,
        ..Line::default()
    };
    let k = level_k(1.0);
    let mut ops = vec![Op::Knock([10, 90, 60, 92], vec![("Black", k)])];
    for start in [10, 25, 40, 55] {
        ops.push(Op::Knock(
            [start, 70, (start + 10).min(60), 72],
            vec![("Black", k)],
        ));
    }
    ops.push(Op::Knock([129, 90, 151, 92], vec![("Black", k)]));
    // Рамка обводки прямоугольника: внешняя [149, 49]–[181, 81], внутренняя без краски.
    ops.push(Op::Knock([149, 49, 181, 81], vec![("Black", k)]));
    ops.push(Op::Knock([151, 51, 179, 79], vec![]));
    // Отсечение: голубой только в [10, 10]–[50, 30]; после Q — пурпурный без отсечения.
    ops.push(Op::Knock([10, 10, 50, 30], vec![("Cyan", 255)]));
    ops.push(Op::Knock([60, 10, 70, 20], vec![("Magenta", 255)]));
    // Вложенный save со сдвигом и своим отсечением.
    ops.push(Op::Knock([20, 40, 30, 45], vec![("Yellow", 255)]));
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            let mut path = Path::new();
            path.move_to(10.0, 91.0).line_to(60.0, 91.0);
            canvas.stroke(&path, &butt, &black).unwrap();
            let mut path = Path::new();
            path.move_to(10.0, 71.0).line_to(60.0, 71.0);
            canvas.stroke(&path, &dashed, &black).unwrap();
            let mut path = Path::new();
            path.move_to(130.0, 91.0).line_to(150.0, 91.0);
            canvas.stroke(&path, &square, &black).unwrap();
            canvas
                .stroke(&Path::from_rect(150.0, 50.0, 30.0, 30.0), &butt, &black)
                .unwrap();
            canvas
                .save(|c| {
                    c.clip(&rect([10, 10, 50, 50]), FillRule::NonZero)?;
                    c.fill(
                        &rect([0, 0, 60, 30]),
                        FillRule::NonZero,
                        &Paint::Cmyk([1.0, 0.0, 0.0, 0.0]),
                    )?;
                    c.save(|c| {
                        c.transform(Affine::translate(10.0, 30.0))?;
                        c.clip(&rect([10, 10, 20, 15]), FillRule::EvenOdd)?;
                        c.fill(
                            &rect([0, 0, 100, 100]),
                            FillRule::NonZero,
                            &Paint::Cmyk([0.0, 0.0, 1.0, 0.0]),
                        )
                    })
                })
                .unwrap();
            fill(canvas, [60, 10, 70, 20], Paint::Cmyk([0.0, 1.0, 0.0, 0.0]));
        },
        Some(Expect {
            width: 200,
            height: 100,
            spots: vec![],
            all: false,
            ops,
        }),
    );
    // Круглые концы и стыки, срез, пунктир с фазой: только классы gs.
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            let round = Line {
                width: 6.0,
                cap: Cap::Round,
                join: Join::Round,
                ..Line::default()
            };
            let bevel = Line {
                width: 8.0,
                join: Join::Bevel,
                dash: Some((vec![12.0, 4.0, 2.0, 4.0], 3.0)),
                ..Line::default()
            };
            let miter = Line {
                width: 5.0,
                join: Join::Miter,
                miter: 2.0,
                ..Line::default()
            };
            let mut zigzag = Path::new();
            zigzag
                .move_to(10.0, 10.0)
                .line_to(40.0, 80.0)
                .line_to(70.0, 10.0)
                .line_to(100.0, 80.0);
            canvas.stroke(&zigzag, &round, &black).unwrap();
            let mut tri = Path::new();
            tri.move_to(120.0, 10.0)
                .line_to(190.0, 20.0)
                .line_to(150.0, 90.0)
                .close();
            canvas
                .stroke(&tri, &bevel, &Paint::Cmyk([0.0, 1.0, 0.0, 0.0]))
                .unwrap();
            let mut sharp = Path::new();
            sharp
                .move_to(110.0, 50.0)
                .line_to(130.0, 55.0)
                .line_to(110.0, 60.0);
            canvas
                .stroke(&sharp, &miter, &Paint::Cmyk([1.0, 0.0, 0.0, 0.0]))
                .unwrap();
            let mut curve = Path::new();
            curve
                .move_to(10.0, 90.0)
                .curve_to(40.0, 100.0, 60.0, 60.0, 90.0, 95.0);
            canvas
                .fill_stroke(
                    &curve,
                    FillRule::EvenOdd,
                    &Paint::Cmyk([0.0, 0.0, 0.5, 0.0]),
                    &Line::default(),
                    &black,
                )
                .unwrap();
        },
        None,
    );
}

fn forms(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let mut canvas = draw.canvas();
    fill(
        &mut canvas,
        [0, 0, 10, 10],
        Paint::Cmyk([0.0, 0.5, 0.0, 0.0]),
    );
    fill(&mut canvas, [0, 0, 5, 5], Paint::Cmyk([0.0, 0.0, 0.0, 1.0]));
    let drawing = canvas.finish();
    let form = draw
        .form(
            doc,
            drawing,
            &FormSpec::new(Rect::new(0.0, 0.0, 10.0, 10.0)),
        )
        .unwrap()
        .value;
    let placements = [
        (0.0, (20.0, 20.0), [20, 20, 30, 30], [20, 20, 25, 25]),
        (90.0, (60.0, 20.0), [50, 20, 60, 30], [55, 20, 60, 25]),
        (180.0, (90.0, 30.0), [80, 20, 90, 30], [85, 25, 90, 30]),
        (270.0, (110.0, 30.0), [110, 20, 120, 30], [110, 25, 115, 30]),
    ];
    let mut ops = Vec::new();
    for (_, _, square, corner) in placements {
        ops.push(Op::Knock(square, vec![("Magenta", level_k(0.5))]));
        ops.push(Op::Knock(corner, vec![("Black", 255)]));
    }
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            for (angle, (x, y), _, _) in placements {
                canvas
                    .place(form, Affine::rotate(angle).then(&Affine::translate(x, y)))
                    .unwrap();
            }
        },
        Some(Expect {
            width: 200,
            height: 100,
            spots: vec![],
            all: false,
            ops,
        }),
    );
}

/// Боксы и поворот: `pdfinfo -box` против своей модели (A3).
fn boxes(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let mut spec = page(200, 100);
    spec.crop = Some(Rect::new(1.0, 2.0, 199.0, 98.0));
    spec.bleed = Some(Rect::new(3.0, 4.0, 197.0, 96.0));
    spec.trim = Some(Rect::new(6.5, 7.25, 193.5, 92.75));
    spec.art = Some(Rect::new(10.0, 10.0, 190.0, 90.0));
    spec.rotate = 90;
    let mut canvas = draw.canvas();
    fill(
        &mut canvas,
        [10, 10, 190, 90],
        Paint::Cmyk([0.0, 0.0, 0.0, 0.5]),
    );
    fill(
        &mut canvas,
        [10, 10, 30, 20],
        Paint::Cmyk([1.0, 0.0, 0.0, 0.0]),
    );
    let drawing = canvas.finish();
    draw.page(doc, &spec, drawing).unwrap();
    pages.push(None);
}

/// Сцена 2 (часть 2): оверпринт, прозрачность и группы, маски, слои и кусок A10 без
/// текста; `/Info` и XMP.
pub fn part2() -> Scene {
    let mut doc = Document::new(V14, &Limits::default()).unwrap();
    let mut draw = Draw::new(DrawLimits::default());
    let mut pages = Vec::new();
    overprint(&mut draw, &mut doc, &mut pages);
    transparency(&mut draw, &mut doc, &mut pages);
    layers(&mut draw, &mut doc, &mut pages);
    let info = part2_info();
    draw.set_info(&mut doc, &info).unwrap();
    draw.set_xmp(&mut doc, &info).unwrap();
    Scene {
        name: "s127_part2",
        doc,
        pages,
    }
}

/// `/Info` и XMP сцены 2.
pub fn part2_info() -> Info {
    Info {
        title: Some("S1-27 сцена 2".into()),
        author: Some("pdfe-draw".into()),
        subject: Some("Overprint & layers".into()),
        keywords: Some("overprint, transparency, layers".into()),
        creator: Some("scenes".into()),
        producer: Some("pdfe".into()),
        creation_date: Some(PdfDate {
            year: 2026,
            month: 11,
            day: 30,
            hour: 12,
            minute: 0,
            second: 0,
            offset_minutes: 180,
        }),
        mod_date: None,
        trapped: Some(Trapped::False),
        custom: vec![("Scene".into(), "2".into())],
    }
}

fn op_state(fill: bool, stroke: bool, mode: u8) -> GState {
    GState {
        overprint: Some((fill, stroke)),
        overprint_mode: Some(mode),
        ..GState::default()
    }
}

/// Оверпринт на `tiffsep` (`research/20` §3.7, FACTS «Оверпринт на `tiffsep`»): под
/// каждой полосой голубой 100 % и плашка `Spot1` с оверпринтом.
fn overprint(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let spot1 = draw
        .ink(spot("Spot1", Alternate::Cmyk([0.0, 0.0, 1.0, 0.0])))
        .unwrap();
    let spot2 = draw
        .ink(spot("Spot2", Alternate::Cmyk([0.0, 0.5, 0.0, 0.5])))
        .unwrap();
    let all = draw.ink(Ink::All).unwrap();
    let magenta = Paint::Cmyk([0.0, 1.0, 0.0, 0.0]);
    let x = |i: u32| 5 + 24 * i;
    let mut ops = Vec::new();
    for i in 0..8 {
        let area = [x(i), 10, x(i) + 20, 90];
        ops.push(Op::Knock(area, vec![("Cyan", 255)]));
        ops.push(Op::Only(area, vec![("Spot1", 255)]));
    }
    let inner = |i: u32| [x(i) + 5, 30, x(i) + 15, 70];
    ops.push(Op::Only(inner(0), vec![("Magenta", 255)]));
    ops.push(Op::Process(inner(1), vec![("Magenta", 255)]));
    ops.push(Op::Knock(inner(2), vec![("Magenta", 255)]));
    ops.push(Op::Only(inner(3), vec![("Spot2", 255)]));
    ops.push(Op::Knock(inner(4), vec![("Spot2", 255)]));
    ops.push(Op::Process(inner(5), vec![("Black", 127)]));
    ops.push(Op::All(inner(6), level_t(0.5)));
    ops.push(Op::Only([x(7), 48, x(7) + 20, 52], vec![("Magenta", 255)]));
    commit(
        draw,
        doc,
        pages,
        |canvas| {
            for i in 0..8 {
                let area = [x(i), 10, x(i) + 20, 90];
                fill(canvas, area, Paint::Cmyk([1.0, 0.0, 0.0, 0.0]));
                canvas
                    .with_state(&op_state(true, true, 1), |c| {
                        c.fill(&rect(area), FillRule::NonZero, &Paint::Ink(spot1, 1.0))
                    })
                    .unwrap();
            }
            let cases: [(Option<GState>, Paint); 7] = [
                (Some(op_state(true, true, 1)), magenta.clone()),
                (Some(op_state(true, true, 0)), magenta.clone()),
                (None, magenta.clone()),
                (Some(op_state(true, true, 1)), Paint::Ink(spot2, 1.0)),
                (None, Paint::Ink(spot2, 1.0)),
                (Some(op_state(true, true, 1)), Paint::Gray(0.5)),
                (None, Paint::Ink(all, 0.5)),
            ];
            for (i, (state, paint)) in cases.into_iter().enumerate() {
                let area = rect(inner(i as u32));
                match state {
                    Some(gs) => canvas
                        .with_state(&gs, |c| c.fill(&area, FillRule::NonZero, &paint))
                        .unwrap(),
                    None => canvas.fill(&area, FillRule::NonZero, &paint).unwrap(),
                }
            }
            // Обводка: `/OP true`, `/op false`.
            let mut line = Path::new();
            line.move_to(f64::from(x(7)), 50.0);
            line.line_to(f64::from(x(7) + 20), 50.0);
            let width = Line {
                width: 4.0,
                cap: Cap::Butt,
                join: Join::Miter,
                miter: 10.0,
                dash: None,
            };
            canvas
                .with_state(&op_state(false, true, 1), |c| {
                    c.stroke(&line, &width, &magenta)
                })
                .unwrap();
        },
        Some(Expect {
            width: 200,
            height: 100,
            spots: vec!["Spot1", "Spot2"],
            all: true,
            ops,
        }),
    );
}

fn alpha(value: f64, blend: Blend) -> GState {
    GState {
        fill_alpha: Some(value),
        blend: Some(blend),
        ..GState::default()
    }
}

/// Уровень смеси `value` (0…1) без модели округления: путь K, допуск `BLEND_SLACK`.
fn mix(value: f64) -> u8 {
    level_k(value)
}

/// Прозрачность (A5): `ca 0,5` Normal и Multiply над CMYK и плашкой, выбивающая и
/// изолированная группы, маски `Luminosity` и `Alpha`; группа страницы `/CS
/// /DeviceCMYK`.
fn transparency(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let spot1 = draw
        .ink(spot("Spot1", Alternate::Cmyk([0.0, 0.0, 1.0, 0.0])))
        .unwrap();
    let magenta = Paint::Cmyk([0.0, 1.0, 0.0, 0.0]);
    let left = [5, 5, 95, 95];
    let right = [105, 5, 195, 95];
    // Группы масок: Luminosity (`/CS /DeviceGray`, `/BC [0]`) и Alpha.
    let mask_group = |draw: &mut Draw, doc: &mut Document, area: Area, cs| {
        let mut canvas = draw.canvas();
        fill(&mut canvas, area, Paint::Gray(1.0));
        let drawing = canvas.finish();
        let mut spec = FormSpec::new(Rect::new(0.0, 0.0, 200.0, 100.0));
        spec.group = Some(GroupSpec {
            bbox: Rect::new(0.0, 0.0, 200.0, 100.0),
            isolated: true,
            knockout: false,
            cs,
        });
        draw.form(doc, drawing, &spec).unwrap().value
    };
    let luminosity = mask_group(draw, doc, [110, 20, 130, 40], Some(GroupSpace::Gray));
    let alpha_group = mask_group(draw, doc, [150, 20, 170, 40], None);
    let ops = vec![
        Op::Knock(left, vec![("Yellow", 255)]),
        Op::Knock(right, vec![("Spot1", 255)]),
        // Normal 0,5.
        Op::Blend(
            [15, 70, 45, 90],
            vec![("Magenta", mix(0.5)), ("Yellow", mix(0.5))],
        ),
        Op::Blend(
            [115, 70, 145, 90],
            vec![("Magenta", mix(0.5)), ("Spot1", mix(0.5))],
        ),
        // Multiply 0,5: компонента 0,5·cb + 0,5·(1 − (1 − cb)(1 − cs)).
        Op::Blend(
            [15, 45, 45, 65],
            vec![("Magenta", mix(0.5)), ("Yellow", mix(1.0))],
        ),
        Op::Blend(
            [115, 45, 145, 65],
            vec![("Magenta", mix(0.5)), ("Spot1", mix(1.0))],
        ),
        // Выбивающая группа: второй объект — над фоном группы, а не над первым.
        Op::Blend(
            [10, 20, 25, 40],
            vec![("Cyan", mix(0.5)), ("Yellow", mix(0.5))],
        ),
        Op::Blend(
            [25, 20, 50, 40],
            vec![("Magenta", mix(0.5)), ("Yellow", mix(0.5))],
        ),
        // Изолированная группа: Multiply над прозрачным фоном — как Normal.
        Op::Knock([60, 20, 90, 40], vec![("Magenta", 255)]),
        // Маски: заливка видна только там, где группа маски закрасила.
        Op::Knock([110, 20, 130, 40], vec![("Magenta", 255)]),
        Op::Knock([150, 20, 170, 40], vec![("Magenta", 255)]),
    ];
    let mut spec = page(200, 100);
    spec.group = Some(GroupSpec {
        bbox: Rect::new(0.0, 0.0, 200.0, 100.0),
        isolated: false,
        knockout: false,
        cs: Some(GroupSpace::Cmyk),
    });
    let mut canvas = draw.canvas();
    fill(&mut canvas, left, Paint::Cmyk([0.0, 0.0, 1.0, 0.0]));
    fill(&mut canvas, right, Paint::Ink(spot1, 1.0));
    for (blend, y) in [(Blend::Normal, 70), (Blend::Multiply, 45)] {
        canvas
            .with_state(&alpha(0.5, blend), |c| {
                c.fill(&rect([15, y, 45, y + 20]), FillRule::NonZero, &magenta)?;
                c.fill(&rect([115, y, 145, y + 20]), FillRule::NonZero, &magenta)
            })
            .unwrap();
    }
    let knockout = GroupSpec {
        bbox: Rect::new(5.0, 15.0, 55.0, 45.0),
        isolated: false,
        knockout: true,
        cs: None,
    };
    canvas
        .group(&knockout, |c| {
            c.with_state(&alpha(0.5, Blend::Normal), |c| {
                c.fill(
                    &rect([10, 20, 35, 40]),
                    FillRule::NonZero,
                    &Paint::Cmyk([1.0, 0.0, 0.0, 0.0]),
                )?;
                c.fill(&rect([25, 20, 50, 40]), FillRule::NonZero, &magenta)
            })
        })
        .unwrap();
    let isolated = GroupSpec {
        bbox: Rect::new(55.0, 15.0, 95.0, 45.0),
        isolated: true,
        knockout: false,
        cs: Some(GroupSpace::Cmyk),
    };
    canvas
        .group(&isolated, |c| {
            c.with_state(&alpha(1.0, Blend::Multiply), |c| {
                c.fill(&rect([60, 20, 90, 40]), FillRule::NonZero, &magenta)
            })
        })
        .unwrap();
    let masks = [
        (
            Mask {
                kind: MaskKind::Luminosity,
                group: luminosity,
                backdrop: Some(vec![0.0]),
            },
            [105, 15, 140, 45],
        ),
        (
            Mask {
                kind: MaskKind::Alpha,
                group: alpha_group,
                backdrop: None,
            },
            [145, 15, 190, 45],
        ),
    ];
    for (mask, area) in masks {
        canvas
            .soft_mask(&mask, |c| c.fill(&rect(area), FillRule::NonZero, &magenta))
            .unwrap();
    }
    let drawing = canvas.finish();
    draw.page(doc, &spec, drawing).unwrap();
    pages.push(Some(Expect {
        width: 200,
        height: 100,
        spots: vec!["Spot1"],
        all: false,
        ops,
    }));
}

/// Слои (A5) и кусок A10 без текста: печать — по `/AS` `/Print`; линия реза —
/// `CutContour` в слое `Cut` с оверпринтом, 100 %; метки — `All` формой, 4 постановки.
fn layers(draw: &mut Draw, doc: &mut Document, pages: &mut Vec<Option<Expect>>) {
    let combos = [(true, true), (true, false), (false, true), (false, false)];
    let ids: Vec<LayerId> = combos
        .iter()
        .enumerate()
        .map(|(i, (view, print))| {
            let layer = Layer {
                view: *view,
                print: *print,
                ..Layer::new(format!("View {view} Print {print} #{i}"))
            };
            draw.layer(doc, &layer).unwrap().value
        })
        .collect();
    let print = draw.layer(doc, &Layer::new("Print")).unwrap().value;
    let cut = draw.layer(doc, &Layer::new("Cut")).unwrap().value;
    let cut_hidden = Layer {
        print: false,
        ..Layer::new("Cut (не печатать)")
    };
    let cut_hidden = draw.layer(doc, &cut_hidden).unwrap().value;
    let cutcontour = draw
        .ink(spot("CutContour", Alternate::Cmyk([0.0, 1.0, 0.0, 0.0])))
        .unwrap();
    let all = draw.ink(Ink::All).unwrap();
    // Метка: `All` 100 %, одна форма.
    let mut canvas = draw.canvas();
    fill(&mut canvas, [0, 0, 6, 6], Paint::Ink(all, 1.0));
    let drawing = canvas.finish();
    let mark = draw
        .form(doc, drawing, &FormSpec::new(Rect::new(0.0, 0.0, 6.0, 6.0)))
        .unwrap()
        .value;
    // Форма в непечатаемом слое.
    let mut canvas = draw.canvas();
    fill(
        &mut canvas,
        [0, 0, 10, 10],
        Paint::Cmyk([0.0, 0.0, 0.0, 1.0]),
    );
    let drawing = canvas.finish();
    let mut spec = FormSpec::new(Rect::new(0.0, 0.0, 10.0, 10.0));
    spec.layer = Some(ids[3]);
    let hidden_form = draw.form(doc, drawing, &spec).unwrap().value;
    let corners = [(2, 2), (192, 2), (2, 92), (192, 92)];
    let ring = |level: u8| {
        vec![
            Op::Only([139, 39, 181, 41], vec![("CutContour", level)]),
            Op::Only([139, 19, 181, 21], vec![("CutContour", level)]),
            Op::Only([139, 21, 141, 39], vec![("CutContour", level)]),
            Op::Only([179, 21, 181, 39], vec![("CutContour", level)]),
        ]
    };
    for hidden in [false, true] {
        let mut ops = Vec::new();
        for (i, (_, printed)) in combos.iter().enumerate() {
            if *printed {
                let x = 10 + 30 * i as u32;
                ops.push(Op::Knock([x, 60, x + 20, 90], vec![("Black", 255)]));
            }
        }
        ops.push(Op::Knock(
            [130, 10, 190, 50],
            vec![("Cyan", level_k(0.5)), ("Magenta", level_k(0.5))],
        ));
        if !hidden {
            ops.extend(ring(255));
        }
        for (x, y) in corners {
            ops.push(Op::All([x, y, x + 6, y + 6], 255));
        }
        let mut canvas = draw.canvas();
        for (i, id) in ids.iter().enumerate() {
            let x = 10 + 30 * i as u32;
            canvas
                .layer(*id, |c| {
                    c.fill(
                        &rect([x, 60, x + 20, 90]),
                        FillRule::NonZero,
                        &Paint::Cmyk([0.0, 0.0, 0.0, 1.0]),
                    )
                })
                .unwrap();
        }
        canvas
            .place(hidden_form, Affine::translate(100.0, 60.0))
            .unwrap();
        canvas
            .layer(print, |c| {
                c.fill(
                    &rect([130, 10, 190, 50]),
                    FillRule::NonZero,
                    &Paint::Cmyk([0.5, 0.5, 0.0, 0.0]),
                )
            })
            .unwrap();
        let line = Line {
            width: 2.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 10.0,
            dash: None,
        };
        canvas
            .layer(if hidden { cut_hidden } else { cut }, |c| {
                c.with_state(&op_state(true, true, 1), |c| {
                    c.stroke(
                        &Path::from_rect(140.0, 20.0, 40.0, 20.0),
                        &line,
                        &Paint::Ink(cutcontour, 1.0),
                    )
                })
            })
            .unwrap();
        for (x, y) in corners {
            canvas
                .place(mark, Affine::translate(f64::from(x), f64::from(y)))
                .unwrap();
        }
        let drawing = canvas.finish();
        draw.page(doc, &page(200, 100), drawing).unwrap();
        pages.push(Some(Expect {
            width: 200,
            height: 100,
            spots: vec!["CutContour"],
            all: true,
            ops,
        }));
    }
}

/// Шрифт фикстур `ifpdf-font` (OFL): `tests/fixtures/<name>` или Liberation 2.1.5.
pub fn font_file(name: &str) -> Arc<[u8]> {
    let base = env!("CARGO_MANIFEST_DIR");
    let path = match name.strip_prefix("liberation/") {
        Some(file) => format!("{base}/../ifpdf-font/fonts/liberation-2.1.5/{file}"),
        None => format!("{base}/../ifpdf-font/tests/fixtures/{name}"),
    };
    Arc::from(std::fs::read(path).unwrap())
}

/// Подпись сцены 3 (A10): Liberation Sans с кириллицей.
pub const CAPTION: &str = "Лист печати и реза № 1";

/// Страница A10: обрез A4 (595,276 × 841,89) со сдвигом 10, вылеты 3 мм (8,504),
/// MediaBox целый — сетка пикселей при 72 dpi.
pub const SHEET: [u32; 2] = [615, 862];

fn sheet() -> NewPage {
    let mut page = NewPage::new(Rect::new(0.0, 0.0, 615.0, 862.0));
    page.trim = Some(Rect::new(10.0, 10.0, 605.276, 851.89));
    page.bleed = Some(Rect::new(1.496, 1.496, 613.78, 860.394));
    page
}

fn line_of(text: &str, font: FontId, size: f64, origin: (f64, f64), paint: Paint) -> Text<'_> {
    Text {
        font,
        size,
        origin,
        matrix: Affine::IDENTITY,
        chars: text,
        char_spacing: 0.0,
        render: Render::Fill,
        fill: Some(paint),
        stroke: None,
    }
}

/// Сцена 3 (часть 3) — сценарий A10 без изображений: лист A4 с обрезом и вылетами,
/// подпись Liberation Sans, приводные метки `All` формой × 4, линия реза `CutContour`
/// в слое `Cut` с оверпринтом 100 %, печатное — в слое `Print`; тот же лист со слоем
/// реза `print = false`; страница строк TrueType, CFF и кривых (только классы gs).
pub fn part3() -> Scene {
    let mut doc = Document::new(V14, &Limits::default()).unwrap();
    let mut draw = Draw::new(DrawLimits::default());
    let mut pages = Vec::new();
    let liberation = sheets(&mut draw, &mut doc, &mut pages, None);
    // Строки TrueType, CFF и кривыми — сверка с gs по классам текста (S1-18).
    let sans = draw.font(font_file("pdfetest-sans.ttf"), 0).unwrap().id;
    let cff = draw.font(font_file("otf-cff.otf"), 0).unwrap().id;
    let black = || Paint::Cmyk([0.0, 0.0, 0.0, 1.0]);
    let mut canvas = draw.canvas();
    canvas
        .text(&line_of(
            "Hello Привет € 123",
            sans,
            24.0,
            (40.0, 700.0),
            black(),
        ))
        .unwrap();
    canvas
        .text(&line_of("Hello € 123", cff, 24.0, (40.0, 600.0), black()))
        .unwrap();
    canvas
        .text_outlined(&line_of(CAPTION, liberation, 24.0, (40.0, 500.0), black()))
        .unwrap();
    canvas
        .text(&line_of(CAPTION, liberation, 9.0, (40.0, 400.0), black()))
        .unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &sheet(), drawing).unwrap();
    pages.push(None);
    Scene {
        name: "s127_part3",
        doc,
        pages,
    }
}

/// Изображения листа A10 (часть 4): JPEG CMYK и PNG с альфой в слое `Print`.
pub struct SheetImages {
    pub jpeg: ifpdf_draw::ImageId,
    pub png: ifpdf_draw::ImageId,
}

/// Область JPEG CMYK листа A10 и задуманные уровни (до инверсии данных, Р13).
pub const SHEET_JPEG: Area = [100, 100, 200, 180];
pub const SHEET_JPEG_LEVELS: [u8; 4] = [51, 153, 0, 26];
/// Область PNG чёрного с альфой 128 листа A10.
pub const SHEET_PNG: Area = [300, 100, 400, 180];

/// Листы A10 (сцены 3 и 4): лист со слоем реза и тот же со слоем реза
/// `print = false`; с `images` — JPEG и PNG в слое `Print`. Итог — шрифт подписи.
fn sheets(
    draw: &mut Draw,
    doc: &mut Document,
    pages: &mut Vec<Option<Expect>>,
    images: Option<&SheetImages>,
) -> FontId {
    let liberation = draw
        .font(font_file("liberation/LiberationSans-Regular.ttf"), 0)
        .unwrap()
        .id;
    let print = draw.layer(doc, &Layer::new("Print")).unwrap().value;
    let cut = draw.layer(doc, &Layer::new("Cut")).unwrap().value;
    let cut_hidden = Layer {
        print: false,
        ..Layer::new("Cut (не печатать)")
    };
    let cut_hidden = draw.layer(doc, &cut_hidden).unwrap().value;
    let cutcontour = draw
        .ink(spot("CutContour", Alternate::Cmyk([0.0, 1.0, 0.0, 0.0])))
        .unwrap();
    let all = draw.ink(Ink::All).unwrap();
    let mut canvas = draw.canvas();
    fill(&mut canvas, [0, 0, 6, 6], Paint::Ink(all, 1.0));
    let drawing = canvas.finish();
    let mark = draw
        .form(doc, drawing, &FormSpec::new(Rect::new(0.0, 0.0, 6.0, 6.0)))
        .unwrap()
        .value;
    let [_, height] = SHEET;
    let corners = [(2, 2), (607, 2), (2, height - 8), (607, height - 8)];
    let width = draw.measure(liberation, 24.0, CAPTION, 0.0).unwrap();
    let caption_area = [96, 290, 100 + width.ceil() as u32 + 4, 324];
    let ring = |level: u8| {
        vec![
            Op::Only([149, 649, 451, 651], vec![("CutContour", level)]),
            Op::Only([149, 449, 451, 451], vec![("CutContour", level)]),
            Op::Only([149, 451, 151, 649], vec![("CutContour", level)]),
            Op::Only([449, 451, 451, 649], vec![("CutContour", level)]),
        ]
    };
    for hidden in [false, true] {
        let mut ops = vec![
            Op::Knock(
                [100, 400, 500, 700],
                vec![("Cyan", level_k(0.5)), ("Magenta", level_k(0.5))],
            ),
            Op::Glyphs(caption_area, "Black"),
        ];
        if images.is_some() {
            let [c, m, y, k] = SHEET_JPEG_LEVELS;
            ops.push(Op::Blend(
                SHEET_JPEG,
                vec![("Cyan", c), ("Magenta", m), ("Yellow", y), ("Black", k)],
            ));
            ops.push(Op::Blend(SHEET_PNG, vec![("Black", 128)]));
        }
        if !hidden {
            ops.extend(ring(255));
        }
        for (x, y) in corners {
            ops.push(Op::All([x, y, x + 6, y + 6], 255));
        }
        let mut canvas = draw.canvas();
        canvas
            .layer(print, |c| {
                c.fill(
                    &rect([100, 400, 500, 700]),
                    FillRule::NonZero,
                    &Paint::Cmyk([0.5, 0.5, 0.0, 0.0]),
                )?;
                if let Some(images) = images {
                    for (image, area) in [(images.jpeg, SHEET_JPEG), (images.png, SHEET_PNG)] {
                        let [x0, y0, x1, y1] = area.map(f64::from);
                        c.image(image, Affine([x1 - x0, 0.0, 0.0, y1 - y0, x0, y0]))?;
                    }
                }
                c.text(&line_of(
                    CAPTION,
                    liberation,
                    24.0,
                    (100.0, 300.0),
                    Paint::Cmyk([0.0, 0.0, 0.0, 1.0]),
                ))
            })
            .unwrap();
        let line = Line {
            width: 2.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 10.0,
            dash: None,
        };
        canvas
            .layer(if hidden { cut_hidden } else { cut }, |c| {
                c.with_state(&op_state(true, true, 1), |c| {
                    c.stroke(
                        &Path::from_rect(150.0, 450.0, 300.0, 200.0),
                        &line,
                        &Paint::Ink(cutcontour, 1.0),
                    )
                })
            })
            .unwrap();
        for (x, y) in corners {
            canvas
                .place(mark, Affine::translate(f64::from(x), f64::from(y)))
                .unwrap();
        }
        let drawing = canvas.finish();
        draw.page(doc, &sheet(), drawing).unwrap();
        pages.push(Some(Expect {
            width: SHEET[0],
            height: SHEET[1],
            spots: vec!["CutContour"],
            all: true,
            ops,
        }));
    }
    liberation
}

/// Сцена шрифта с запретом встраивания (`fsType` 0x0002 в копии `pdfetest-sans.ttf`):
/// текст кривыми, шрифтов в файле нет (`pdffonts` пуст; A7).
pub fn part3_restricted() -> Scene {
    let mut doc = Document::new(V14, &Limits::default()).unwrap();
    let mut draw = Draw::new(DrawLimits::default());
    let font = font_file("pdfetest-sans.ttf");
    let font = super::sfnt::with_fs_type(&font, 0x0002, None);
    let id = draw.font(Arc::from(font), 0).unwrap().id;
    let mut canvas = draw.canvas();
    canvas
        .text(&line_of(
            "Запрет встраивания",
            id,
            24.0,
            (20.0, 40.0),
            Paint::Cmyk([0.0, 0.0, 0.0, 1.0]),
        ))
        .unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(300, 100), drawing).unwrap();
    Scene {
        name: "s127_part3_outlines",
        doc,
        pages: vec![None],
    }
}

/// JPEG CMYK «как Photoshop»: плоское поле 16 × 16, данные инвертированы (255 − уровень),
/// маркер Adobe (`ifpdf_jpeg::encode` пишет его у CMYK); `Auto` даёт `/Decode [1 0 …]`.
pub fn inverted_cmyk_jpeg(levels: [u8; 4]) -> Arc<[u8]> {
    let pixel = levels.map(|level| 255 - level);
    let data: Vec<u8> = (0..16 * 16).flat_map(|_| pixel).collect();
    let bytes = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 16,
            pixels: ifpdf_jpeg::Pixels::Cmyk,
            data: &data,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 100,
            subsampling: ifpdf_jpeg::Subsampling::S444,
            ycc: None,
            dpi: None,
        },
    )
    .unwrap();
    Arc::from(bytes)
}

/// PNG серый с альфой 16 × 16: серый `gray`, альфа `alpha`.
pub fn gray_alpha_png(gray: u8, alpha: u8) -> Arc<[u8]> {
    let mut out = Vec::new();
    {
        let mut info = png::Info::with_size(16, 16);
        info.color_type = png::ColorType::GrayscaleAlpha;
        info.bit_depth = png::BitDepth::Eight;
        let encoder = png::Encoder::with_info(&mut out, info).unwrap();
        let mut writer = encoder.write_header().unwrap();
        let rows: Vec<u8> = (0..16 * 16).flat_map(|_| [gray, alpha]).collect();
        writer.write_image_data(&rows).unwrap();
    }
    Arc::from(out)
}

/// Биты трафарета сцены 4 (8 × 1): закрашены ячейки 0, 2, 3, 6.
pub const STENCIL_BITS: u8 = 0b1011_0010;

/// Сцена 4 (часть 4) — сценарий A10 целиком: листы сцены 3 с JPEG CMYK (данные
/// инвертированы, маркер Adobe, `Auto`) и PNG с альфой в слое `Print`; страница
/// трафарета плашкой и сырых выборок CMYK.
pub fn part4() -> Scene {
    let mut doc = Document::new(V14, &Limits::default()).unwrap();
    let mut draw = Draw::new(DrawLimits::default());
    let mut pages = Vec::new();
    let options = ifpdf_draw::ImageOptions::default();
    let jpeg = draw
        .image(
            ifpdf_draw::ImageSource::Jpeg(inverted_cmyk_jpeg(SHEET_JPEG_LEVELS)),
            &options,
        )
        .unwrap()
        .id;
    let png = draw
        .image(
            ifpdf_draw::ImageSource::Png(gray_alpha_png(0, 128)),
            &options,
        )
        .unwrap()
        .id;
    sheets(
        &mut draw,
        &mut doc,
        &mut pages,
        Some(&SheetImages { jpeg, png }),
    );
    // Трафарет плашкой: бит 1 — закрашен, краска только на своей пластине.
    let lak = draw
        .ink(spot("Лак", Alternate::Cmyk([0.0, 0.0, 0.2, 0.0])))
        .unwrap();
    let stencil = draw.stencil(8, 1, Arc::from(vec![STENCIL_BITS])).unwrap();
    let raw = draw
        .image(
            ifpdf_draw::ImageSource::Raw(ifpdf_draw::RawImage {
                width: 2,
                height: 1,
                bpc: 8,
                space: ifpdf_draw::RawSpace::Cmyk,
                data: Arc::from(vec![255, 0, 0, 0, 0, 0, 0, 128]),
                mask: None,
            }),
            &options,
        )
        .unwrap()
        .id;
    let mut canvas = draw.canvas();
    canvas
        .stencil(
            stencil,
            &Paint::Ink(lak, 1.0),
            Affine([160.0, 0.0, 0.0, 20.0, 20.0, 20.0]),
        )
        .unwrap();
    canvas
        .image(raw, Affine([100.0, 0.0, 0.0, 20.0, 20.0, 60.0]))
        .unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(200, 100), drawing).unwrap();
    let mut ops = Vec::new();
    for cell in 0..8u32 {
        if STENCIL_BITS & (0x80 >> cell) != 0 {
            ops.push(Op::Only(
                [20 + 20 * cell, 20, 40 + 20 * cell, 40],
                vec![("Лак", level_t(1.0))],
            ));
        }
    }
    ops.push(Op::Blend([20, 60, 70, 80], vec![("Cyan", 255)]));
    ops.push(Op::Blend([70, 60, 120, 80], vec![("Black", 128)]));
    pages.push(Some(Expect {
        width: 200,
        height: 100,
        spots: vec!["Лак"],
        all: false,
        ops,
    }));
    // Плашка с альтернативой ICC CMYK и изолированная группа с `/CS` ICC (ревью диффа
    // посадки 2, п. 3; Р8, Р10, A4): на `tiffsep` плашка — своя пластина, группа в
    // пространстве профиля вывода — те же уровни CMYK.
    let cmyk = draw
        .icc(Arc::from(
            std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
            ))
            .unwrap(),
        ))
        .unwrap();
    let blue = draw
        .ink(spot(
            "Голубая",
            Alternate::Icc(cmyk, vec![0.8, 0.1, 0.0, 0.0]),
        ))
        .unwrap();
    let mut canvas = draw.canvas();
    canvas
        .fill(
            &Path::from_rect(20.0, 20.0, 70.0, 60.0),
            FillRule::NonZero,
            &Paint::Ink(blue, 1.0),
        )
        .unwrap();
    canvas
        .group(
            &GroupSpec {
                bbox: Rect::new(0.0, 0.0, 200.0, 100.0),
                isolated: true,
                knockout: false,
                cs: Some(GroupSpace::Icc(cmyk)),
            },
            |g| {
                g.fill(
                    &Path::from_rect(110.0, 20.0, 70.0, 60.0),
                    FillRule::NonZero,
                    &Paint::Cmyk([0.0, 0.0, 0.0, 0.5]),
                )
            },
        )
        .unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(200, 100), drawing).unwrap();
    pages.push(Some(Expect {
        width: 200,
        height: 100,
        spots: vec!["Голубая"],
        all: false,
        ops: vec![
            Op::Knock([20, 20, 90, 80], vec![("Голубая", level_t(1.0))]),
            Op::Knock([110, 20, 180, 80], vec![("Black", level_k(0.5))]),
        ],
    }));
    Scene {
        name: "s127_part4",
        doc,
        pages,
    }
}
