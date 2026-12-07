//! Контур кусков обводки — равносильный вход gs у тонкой ненулевой обводки (S1-24, ответ
//! координатора 2026-11-29): общий для `tests/stroke.rs` и `tests/stroke_corpus.rs`.

use ifpdf_raster::stroke::record::{Element, Mark, recorded};
use ifpdf_render::{Error, Options, Rendered};

/// Рендер с записью и PDF контура: свой итог и контур кусков своей обводки
/// (`ifpdf_raster::stroke::record`) заливками `0 g … f`, по куску на заливку, и тонкие
/// отрезки нулевой толщины — обводками `0 w`, в пикселях устройства: страница `W × H` pt
/// при 72 dpi — у gs та же сетка, что у случая при его разрешении; числа — целые `fixed`
/// под `cm` 1/256 (gs читает целые точно, `research/21` §1.1). У gs — заливка «любая
/// часть пикселя», как у кусков (ISO 32000-1 §10.6.4). Равносилен случаю, если тот — только
/// обводки одной краской K без обтравки и допуска `i`: это проверяет вызывающий, сравнив
/// свой итог контура со своим итогом случая.
pub fn contour(
    pdf: &[u8],
    page: usize,
    options: &Options,
) -> (Result<Rendered, Error>, Option<Vec<u8>>) {
    let (r, marks) = recorded(|| {
        let doc = super::common::open(pdf);
        let page = doc.page(page).unwrap().unwrap();
        ifpdf_render::render(&doc, &page, options)
    });
    let Ok(rendered) = &r else {
        return (r, None);
    };
    let side = super::common::to_gsref(&rendered.plates);
    let (w, h) = (side.width as i64, side.height as i64);
    let y = |v: i64| h * 256 - v;
    let mut c = String::from("0 g 0 G 0 w 1 J 0.00390625 0 0 0.00390625 0 0 cm");
    for mark in &marks {
        let piece = match mark {
            Mark::Piece(piece) => piece,
            // Тонкий отрезок нулевой толщины — та же обводка `0 w` в `fixed` (§4.2: у gs
            // рисунок зависит только от концов; точка — круглым концом, §4.3).
            Mark::Thin(a, b) => {
                c.push_str(&format!(" {} {} m {} {} l S", a.0, y(a.1), b.0, y(b.1)));
                continue;
            }
        };
        for sub in piece {
            c.push_str(&format!(" {} {} m", sub.start.0, y(sub.start.1)));
            for item in &sub.items {
                match *item {
                    Element::Line(p) => c.push_str(&format!(" {} {} l", p.0, y(p.1))),
                    Element::Curve(a, b, d) => c.push_str(&format!(
                        " {} {} {} {} {} {} c",
                        a.0,
                        y(a.1),
                        b.0,
                        y(b.1),
                        d.0,
                        y(d.1)
                    )),
                }
            }
            c.push_str(" h");
        }
        c.push_str(" f");
    }
    (
        r,
        Some(super::common::Pdf::new(&format!("0 0 {w} {h}"), &c).bytes()),
    )
}
