//! Текст и текст в кривые на пластинах своего рендера (бриф S1-27, Р19; A7): `text`
//! против `text_outlined` при `Fill` — только «сдвиг края» (хинтинг TrueType в рендере);
//! прочие режимы кривых — отношениями между пластинами.
mod common;

use common::sfnt::fixture;
use common::{draw, new_doc};
use ifpdf_draw::{Affine, Cap, FillRule, Join, Line, NewPage, Paint, Path, Rect, Render, Text};
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
use ifpdf_render::{Options, Samples, render};

const WIDTH: u32 = 300;
const HEIGHT: u32 = 80;

fn line() -> Line {
    Line {
        width: 1.5,
        cap: Cap::Butt,
        join: Join::Miter,
        miter: 10.0,
        dash: None,
    }
}

/// Пластины страницы со строкой `pdfetest-sans.ttf` 40 pt в режиме `render_mode`
/// текстом или кривыми; `after` — заливка всей страницы после строки (до `Q`).
fn page_with(render_mode: Render, outlined: bool, after: Option<Paint>) -> Vec<(String, Vec<u8>)> {
    let mut doc = new_doc();
    let mut draw = draw();
    let font = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap().id;
    let text = Text {
        font,
        size: 40.0,
        origin: (10.0, 20.0),
        matrix: Affine::IDENTITY,
        chars: "Привет, Hg",
        char_spacing: 0.0,
        render: render_mode,
        fill: Some(Paint::Cmyk([0.0, 0.0, 0.0, 1.0])),
        stroke: Some((line(), Paint::Cmyk([0.0, 0.0, 0.0, 1.0]))),
    };
    let mut canvas = draw.canvas();
    canvas
        .save(|c| {
            if outlined {
                c.text_outlined(&text)?;
            } else {
                c.text(&text)?;
            }
            if let Some(paint) = &after {
                c.fill(
                    &Path::from_rect(0.0, 0.0, f64::from(WIDTH), f64::from(HEIGHT)),
                    FillRule::NonZero,
                    paint,
                )?;
            }
            Ok(())
        })
        .unwrap();
    let drawing = canvas.finish();
    let page = NewPage::new(Rect::new(0.0, 0.0, f64::from(WIDTH), f64::from(HEIGHT)));
    draw.page(&mut doc, &page, drawing).unwrap();
    let bytes = doc.save(&SaveOptions::default()).unwrap().bytes.to_vec();
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let rendered = render(&doc, &page, &Options::default()).unwrap();
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| {
            let Samples::U8(samples) = &plane.samples else {
                panic!("не 8 бит");
            };
            (
                String::from_utf8_lossy(plane.name.as_bytes()).into_owned(),
                samples.clone(),
            )
        })
        .collect()
}

fn black(planes: &[(String, Vec<u8>)]) -> &[u8] {
    &planes.iter().find(|(name, _)| name == "Black").unwrap().1
}

/// Отличие `a` от `b`: число отличных отсчётов и наибольшее расстояние Чебышёва до
/// отсчёта того же значения в другом растре (0 — равны).
fn shift(a: &[u8], b: &[u8]) -> (usize, u32) {
    let (w, h) = (WIDTH as i64, HEIGHT as i64);
    let at = |x: i64, y: i64| (y * w + x) as usize;
    let mut count = 0;
    let mut far = 0;
    for y in 0..h {
        for x in 0..w {
            let p = at(x, y);
            if a[p] == b[p] {
                continue;
            }
            count += 1;
            let reach = |from: &[u8], value: u8| {
                (1..=8)
                    .find(|r: &i64| {
                        (-r..=*r).any(|dy| {
                            (-r..=*r).any(|dx| {
                                let (nx, ny) = (x + dx, y + dy);
                                nx >= 0 && ny >= 0 && nx < w && ny < h && from[at(nx, ny)] == value
                            })
                        })
                    })
                    .unwrap_or(99)
            };
            far = far.max(reach(b, a[p]).max(reach(a, b[p])) as u32);
        }
    }
    (count, far)
}

#[test]
fn outlined_fill_differs_from_text_by_edge_shift_only() {
    let shown = page_with(Render::Fill, false, None);
    let outlined = page_with(Render::Fill, true, None);
    let (a, b) = (black(&shown), black(&outlined));
    let ink = a.iter().filter(|v| **v != 0).count();
    let (differ, far) = shift(a, b);
    println!(
        "text против text_outlined (Fill, 40 pt, 72 dpi): закрашено {ink}, отлично {differ} ({:.2} %), расстояние ≤ {far}",
        100.0 * differ as f64 / ink as f64
    );
    // Отличие — только у края: глифы текста растрирует FreeType (центр пикселя, хинтинг),
    // кривые — заливка пути с правилом «любая часть пикселя», как у gs; на 72 dpi край
    // кривых шире на 1–2 пикселя (замер — `result.md`).
    assert!(ink > 1000);
    assert!(far <= 2, "отличие дальше 2 пикселей от края: {far}");
    let only_text = a
        .iter()
        .zip(b)
        .filter(|(p, q)| **p != 0 && **q == 0)
        .count();
    assert!(
        only_text * 20 < differ,
        "кривые не покрывают текст: {only_text} из {differ}"
    );
    // Прочие пластины пусты.
    for (name, plane) in shown.iter().chain(&outlined) {
        if name != "Black" {
            assert!(plane.iter().all(|v| *v == 0), "{name}");
        }
    }
}

#[test]
fn outlined_modes_by_relations() {
    let fill = page_with(Render::Fill, true, None);
    let stroke = page_with(Render::Stroke, true, None);
    let both = page_with(Render::FillStroke, true, None);
    // `FillStroke` одной краской = объединение заливки и обводки.
    let union: Vec<u8> = black(&fill)
        .iter()
        .zip(black(&stroke))
        .map(|(f, s)| (*f).max(*s))
        .collect();
    assert_eq!(black(&both), union.as_slice());
    assert_ne!(black(&stroke), black(&fill));
    // `Clip`: кривые, затем заливка всей страницы той же краской = заливка кривых.
    let clip = page_with(Render::Clip, true, Some(Paint::Cmyk([0.0, 0.0, 0.0, 1.0])));
    assert_eq!(black(&clip), black(&fill));
    // `Invisible`: ничего.
    let invisible = page_with(Render::Invisible, true, None);
    assert!(black(&invisible).iter().all(|v| *v == 0));
    // Текстом: `Tr 7` и заливка = `Tr 0`; `Tr 3` — ничего.
    let text_fill = page_with(Render::Fill, false, None);
    let text_clip = page_with(Render::Clip, false, Some(Paint::Cmyk([0.0, 0.0, 0.0, 1.0])));
    // Отсечение глифами — по контурам, заливка — растром FreeType: отличие у края.
    assert!(shift(black(&text_clip), black(&text_fill)).1 <= 1);
    let text_invisible = page_with(Render::Invisible, false, None);
    assert!(black(&text_invisible).iter().all(|v| *v == 0));
}
