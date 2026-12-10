//! S1-109 P2: the render draws the border of a print `Link` without `/AP` as the page content
//! `q <colour> <w> w <dash> d x y a b re S Q` in the initial graphics state with the resources of
//! the page. The cases repeat measure `s1109_link` (`docs/tasks/S1-109/method/s1109_link_gen.py`),
//! where gs 10.08 draws the annotation page byte-equal to that twin content.

mod common;

use common::{Pdf, gs_options, open};
use ifpdf_render::{Plates, Samples, render};

const BACK: &str = "0.2 0 0 0 k 0 0 200 200 re f ";
/// `/DefaultGray` of `ln_dg_plain`: a Separation with the tint function of object 6.
const DEFAULT_GRAY: &str = "/ColorSpace << /DefaultGray [/Separation /Foo /DeviceCMYK 6 0 R] >>";
const TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";

/// A page 200 × 200 with the content `content`; `link`: a print `Link` without `/AP` (object 5).
fn page(content: &str, resources: &str, link: bool) -> Pdf {
    let mut pdf = Pdf::new("0 0 200 200", content);
    pdf.resources = resources.into();
    if link {
        pdf.page.push_str(" /Annots [5 0 R]");
    }
    pdf.objects = vec![
        b"<< /Type /Annot /Subtype /Link /Rect [40 40 160 160] /F 4 >>".to_vec(),
        TINT.as_bytes().to_vec(),
    ];
    pdf
}

fn plates(pdf: &Pdf) -> Plates {
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let mut options = gs_options(72);
    options.annotations = true;
    render(&doc, &page, &options)
        .expect("the page is drawn")
        .plates
}

/// Every plate at (x, y), rows from the top: the name and the 8-bit sample.
fn pixel(plates: &Plates, x: u32, y: u32) -> Vec<(Vec<u8>, u8)> {
    let at = (y * plates.width + x) as usize;
    plates
        .planes
        .iter()
        .map(|plane| {
            let sample = match &plane.samples {
                Samples::U8(v) => v[at],
                Samples::U16(v) => (v[at] >> 8) as u8,
            };
            (plane.name.as_bytes().to_vec(), sample)
        })
        .collect()
}

/// The C, M, Y, K samples at (x, y).
fn cmyk(plates: &Plates, x: u32, y: u32) -> [u8; 4] {
    let all = pixel(plates, x, y);
    [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black"].map(|name| {
        all.iter()
            .find(|(plane, _)| plane == name)
            .map_or(0, |(_, sample)| *sample)
    })
}

/// T3 (brief S1-109 P2, E3). `ln_dirty`: the frame is the 1 pt line centred on x = 40.5 (pixel
/// column 40), black by `0 G`; inside and outside it the 0.2 cyan background (51 of 255) stays.
/// The page content leaves a scaled matrix and a wide dashed cyan stroke state: the border starts
/// from the initial graphics state. `ln_dg_plain`: the page `/DefaultGray` remaps `0 G`, so the
/// frame pixel is not black and equals the twin page, where the border is written as content.
/// Catches the border not executed, executed in the state the page content left, or without the
/// resources of the page.
#[test]
fn link_border_is_drawn_as_the_twin_content() {
    const BACKGROUND: [u8; 4] = [51, 0, 0, 0];
    const FRAME: (u32, u32) = (40, 100);
    let dirty = format!("{BACK}0.5 0 0 0.5 30 30 cm 5 w [2] 0 d 1 J 1 j 1 0 0 0 K");
    let plates_dirty = plates(&page(&dirty, "", true));
    assert_eq!(cmyk(&plates_dirty, FRAME.0, FRAME.1), [0, 0, 0, 255]);
    assert_eq!(cmyk(&plates_dirty, 100, 100), BACKGROUND, "inside");
    assert_eq!(cmyk(&plates_dirty, 20, 100), BACKGROUND, "outside");
    let link = plates(&page(BACK, DEFAULT_GRAY, true));
    let twin = plates(&page(
        &format!("{BACK}q 0 G 1 w [] 0 d 40.5 40.5 119 119 re S Q"),
        DEFAULT_GRAY,
        false,
    ));
    let frame = pixel(&link, FRAME.0, FRAME.1);
    assert_ne!(cmyk(&link, FRAME.0, FRAME.1), [0, 0, 0, 255], "ln_dg_plain");
    assert_ne!(cmyk(&link, FRAME.0, FRAME.1), BACKGROUND, "ln_dg_plain");
    assert_eq!(frame, pixel(&twin, FRAME.0, FRAME.1), "ln_dg_plain");
}
