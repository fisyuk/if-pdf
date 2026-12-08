//! Text and text as curves on the plates of the own renderer (brief S1-27, R19; A7): `text` against
//! `text_outlined` under `Fill` — only an 'edge shift' (TrueType hinting in the render); the other
//! modes of curves — by relations between plates.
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

/// The plates of a page with a string of `pdfetest-sans.ttf` 40 pt in the mode `render_mode` as
/// text or curves; `after` is a fill of the whole page after the string (before `Q`).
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
                panic!("not 8 bits");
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

/// The difference of `a` from `b`: the number of differing samples and the greatest Chebyshev
/// distance to a sample of the same value in the other raster (0 — equal).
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
        "text against text_outlined (Fill, 40 pt, 72 dpi): painted {ink}, different {differ} ({:.2} %), distance ≤ {far}",
        100.0 * differ as f64 / ink as f64
    );
    // The difference is only at the edge: text glyphs are rasterized by FreeType (the pixel centre,
    // hinting), curves are a path fill with the rule 'any part of the pixel', as in gs; at 72 dpi
    // the edge of curves is wider by 1–2 pixels (measured — `result.md`).
    assert!(ink > 1000);
    assert!(
        far <= 2,
        "difference farther than 2 pixels from the edge: {far}"
    );
    let only_text = a
        .iter()
        .zip(b)
        .filter(|(p, q)| **p != 0 && **q == 0)
        .count();
    assert!(
        only_text * 20 < differ,
        "curves do not cover the text: {only_text} of {differ}"
    );
    // The other plates are empty.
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
    // `FillStroke` with one colourant = the union of the fill and the stroke.
    let union: Vec<u8> = black(&fill)
        .iter()
        .zip(black(&stroke))
        .map(|(f, s)| (*f).max(*s))
        .collect();
    assert_eq!(black(&both), union.as_slice());
    assert_ne!(black(&stroke), black(&fill));
    // `Clip`: curves, then a fill of the whole page with the same colourant = a fill of the curves.
    let clip = page_with(Render::Clip, true, Some(Paint::Cmyk([0.0, 0.0, 0.0, 1.0])));
    assert_eq!(black(&clip), black(&fill));
    // `Invisible`: nothing.
    let invisible = page_with(Render::Invisible, true, None);
    assert!(black(&invisible).iter().all(|v| *v == 0));
    // As text: `Tr 7` and a fill = `Tr 0`; `Tr 3` — nothing.
    let text_fill = page_with(Render::Fill, false, None);
    let text_clip = page_with(Render::Clip, false, Some(Paint::Cmyk([0.0, 0.0, 0.0, 1.0])));
    // Clipping by glyphs — by outlines, the fill — by the FreeType raster: a difference at the
    // edge.
    assert!(shift(black(&text_clip), black(&text_fill)).1 <= 1);
    let text_invisible = page_with(Render::Invisible, false, None);
    assert!(black(&text_invisible).iter().all(|v| *v == 0));
}
