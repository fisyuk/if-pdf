//! A11 брифа S1-36 (Р8 (д)): большие координаты без gs. Одна и та же синтетика —
//! заливка, обтравка, обводка, текст, изображение, шейдинг, группа — в начале страницы и
//! со сдвигом на 2¹⁶ и 2²⁰ px (целое число пикселей; 9216 dpi — 128 px на pt, страница
//! шириной сдвиг + 16 pt). Координаты, точные в f32 на сдвинутом месте (кратные 1/128 pt),
//! — окна побайтно равны; с дробями (`cm` с дробным сдвигом и масштабом) — «сдвиг края на
//! 1» (значение разного пикселя есть в окне 3 × 3 другого выхода, и наоборот — правило
//! `gsref::arbiter`, `method/shiftcheck.py`) и «плавный сдвиг» (шейдинг: значение — между
//! крайними окна 3 × 3 другого выхода, и наоборот), прочих нет; числа — в выводе. 8 и 16 бит, одна полоса и случайная высота полосы.
//! «Плавный сдвиг» — не больше 1 уровня 8 бит (257 в 16 бит; решение координатора,
//! посадка 3, скорость фазы Б, п. 4): поле цвета шейдинга сдвинуто на долю пикселя
//! (точность f32 координат устройства на сдвинутом месте).
//! `#[ignore]`: страница 2²⁰ px шириной — 1–2 ГБ растра.
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test coords -- --ignored --nocapture
//! ```

mod common;

use common::*;
use ifpdf_render::{Bits, Options, Samples, render};

const DPI: u32 = 9216;
const PX: u32 = 128;
/// Ширина и высота синтетики, pt.
const W: u32 = 16;
const H: u32 = 2;

/// Синтетика в поле 16 × 2 pt; `prefix` — `cm` перед ней (дробный вариант).
fn content(shift_pt: u32, prefix: &str) -> String {
    format!(
        "1 0 0 1 {shift_pt} 0 cm {prefix} \
         0.5 0 0 0 k 0.25 0.25 3 1.5 re f \
         q 4 0.25 3 1.5 re W n 0 0.6 0 0 k 3.5 0 4 2 re f Q \
         0 0 0.8 0 K 0.125 w 8.25 0.25 2.5 1.5 re S \
         q 0 0 0 1 k BT /F1 1.5 Tf 11 0.25 Td (A) Tj ET Q \
         q 1.5 0 0 1.5 12.75 0.25 cm /Im Do Q \
         q 14.5 0.25 1 1.5 re W n /Sh sh Q \
         /Fm Do"
    )
}

fn pdf(shift_pt: u32, prefix: &str) -> Vec<u8> {
    let mut pdf = dots_pdf(
        &format!("0 0 {} {H}", shift_pt + W),
        &content(shift_pt, prefix),
    );
    pdf.resources.push_str(
        " /XObject << /Im 7 0 R /Fm 8 0 R >> /Shading << /Sh << /ShadingType 2 /ColorSpace \
         /DeviceCMYK /Coords [14.5 0 15.5 0] /Function << /FunctionType 2 /Domain [0 1] /C0 \
         [0 0 0 0] /C1 [0.9 0.1 0 0.3] /N 1 >> /Extend [true true] >> >>",
    );
    let image: Vec<u8> = (0..4u8 * 3 * 4).map(|k| k.wrapping_mul(37)).collect();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8",
        &image,
    ));
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 2] /Group << /S /Transparency >> \
         /Resources << /ExtGState << /G << /ca 0.5 /BM /Multiply >> >> >>",
        b"/G gs 0 0 0.5 0.1 k 1 0.5 13 1 re f",
    ));
    pdf.bytes()
}

/// Окно `x0..x0 + W·128` всех плоскостей: отсчёты в u16.
fn window(pdf: &[u8], x0: u32, bits: Bits, band_rows: u32) -> (u32, u32, Vec<Vec<u16>>) {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = Options::new(DPI);
    o.bits = bits;
    o.band_rows = band_rows;
    o.threads = 4;
    let r = render(&doc, &page, &o).unwrap_or_else(|e| panic!("рендер: {e}"));
    let (w, h) = (r.plates.width, r.plates.height);
    let ww = W * PX;
    let planes = r
        .plates
        .planes
        .iter()
        .map(|p| {
            let mut out = Vec::with_capacity((ww * h) as usize);
            for y in 0..h {
                let at = (y * w + x0) as usize..(y * w + x0 + ww) as usize;
                match &p.samples {
                    Samples::U8(v) => out.extend(v[at].iter().map(|&s| u16::from(s))),
                    Samples::U16(v) => out.extend_from_slice(&v[at]),
                }
            }
            out
        })
        .collect();
    (ww, h, planes)
}

/// Разные пиксели окон по классам: (разных, «сдвиг края на 1» — значение есть в окне
/// 3 × 3 другого выхода и наоборот, «плавный сдвиг» — значение лежит между наименьшим и
/// наибольшим окна 3 × 3 другого выхода и наоборот: поле цвета сдвинуто меньше чем на
/// пиксель, прочие, наибольшая |Δ| «плавного сдвига»).
fn compare(a: &(u32, u32, Vec<Vec<u16>>), b: &(u32, u32, Vec<Vec<u16>>)) -> [u64; 5] {
    assert_eq!((a.0, a.1, a.2.len()), (b.0, b.1, b.2.len()), "размер окна");
    let (w, h) = (a.0 as i64, a.1 as i64);
    let mut count = [0u64; 5];
    for (pa, pb) in a.2.iter().zip(&b.2) {
        let at = |p: &Vec<u16>, x: i64, y: i64| {
            (x >= 0 && y >= 0 && x < w && y < h).then(|| p[(y * w + x) as usize])
        };
        let window = |p: &Vec<u16>, x: i64, y: i64| -> Vec<u16> {
            (-1..=1)
                .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
                .filter_map(|(dx, dy)| at(p, x + dx, y + dy))
                .collect()
        };
        for y in 0..h {
            for x in 0..w {
                let (va, vb) = (pa[(y * w + x) as usize], pb[(y * w + x) as usize]);
                if va == vb {
                    continue;
                }
                count[0] += 1;
                let (wa, wb) = (window(pa, x, y), window(pb, x, y));
                let shift = wb.contains(&va) && wa.contains(&vb);
                let between = |w: &[u16], v: u16| {
                    w.iter().min().is_some_and(|&m| m <= v)
                        && w.iter().max().is_some_and(|&m| m >= v)
                };
                if shift {
                    count[1] += 1;
                } else if between(&wb, va) && between(&wa, vb) {
                    count[2] += 1;
                    count[4] = count[4].max(u64::from(va.abs_diff(vb)));
                } else {
                    if count[3] < 12 {
                        eprintln!("    прочее: x {x}, y {y}: {va} против {vb}");
                    }
                    count[3] += 1;
                }
            }
        }
    }
    count
}

#[test]
#[ignore]
fn far_coordinates_draw_the_same() {
    let seed = std::env::var("S136_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(36u64);
    let random = 1 + (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 57) as u32;
    eprintln!("зерно {seed}: случайная высота полосы {random}");
    for (name, prefix) in [
        ("точные", ""),
        ("дробные", "1.0007 0.0003 -0.0002 0.9993 0.3001 0.1703 cm"),
    ] {
        for bits in [Bits::Eight, Bits::Sixteen] {
            for band_rows in [u32::MAX, random] {
                let origin = window(&pdf(0, prefix), 0, bits, band_rows);
                for shift in [1u32 << 16, 1 << 20] {
                    let far = window(&pdf(shift / PX, prefix), shift, bits, band_rows);
                    let [differ, edge, smooth, other, delta] = compare(&origin, &far);
                    eprintln!(
                        "{name}, {bits:?}, полоса {band_rows}, сдвиг {shift} px: разных {differ}, \
                         «сдвиг края на 1» {edge}, «плавный сдвиг» {smooth} (|Δ| до {delta}), \
                         прочих {other}"
                    );
                    if prefix.is_empty() {
                        assert_eq!(differ, 0, "{name} {bits:?} {band_rows} {shift}");
                    }
                    assert_eq!(other, 0, "{name} {bits:?} {band_rows} {shift}");
                    let level = if bits == Bits::Eight { 1 } else { 257 };
                    assert!(
                        delta <= level,
                        "{name} {bits:?} {band_rows} {shift}: |Δ| {delta}"
                    );
                }
            }
        }
    }
}
