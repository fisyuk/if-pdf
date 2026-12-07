//! Ц4 в мягкой маске (бриф S1-50, часть Ц4м, шаг 0 (1)): связи служебных профилей маски
//! при Perceptual и Relative на пути буфера группы. Вход — `b·257`, b = 17·i, i = 0…15 на
//! компоненту (серый → RGB — все 65 536 входов u16). 8 бит — выход связи сведён
//! ⌊(o·65281 + 2²³) / 2²⁴⌋, как в `BufferConvert::convert`; 16 бит — выход как есть, как в
//! `BufferConvert::convert16`. Отношение: P и R — два намерения одной связи; у RGB и серого
//! выходы равны, у CMYK → серый — различаются на обеих глубинах.

use ifpdf_color::Intent;
use ifpdf_color::link::Model;
use ifpdf_color::mask;

/// Выход 16-битной связи → 8 бит (форматы lcms; `BufferConvert::convert`).
fn narrow(o: u16) -> u8 {
    ((u32::from(o) * 65281 + (1 << 23)) >> 24) as u8
}

/// Сетка входов: `b·257`, b = 17·i, i = 0…15, по `n` компонент.
fn grid(n: usize) -> Vec<u16> {
    let mut out = Vec::new();
    for index in 0..16usize.pow(n as u32) {
        let mut rest = index;
        let mut point = vec![0u16; n];
        for slot in point.iter_mut().rev() {
            *slot = (rest % 16) as u16 * 17 * 257;
            rest /= 16;
        }
        out.extend(point);
    }
    out
}

/// Выходы связи `from` → `to` при `intent` на входах `input`.
fn run(from: Model, to: Model, intent: Intent, input: &[u16], outs: usize) -> Vec<u16> {
    let link = mask::profiles()
        .expect("профили маски")
        .link(from, to, intent)
        .expect("связь маски");
    let ins = match from {
        Model::Gray => 1,
        Model::Rgb => 3,
        _ => 4,
    };
    let mut output = vec![0u16; input.len() / ins * outs];
    link.apply(input, &mut output).expect("перевод");
    output
}

/// Различия P и R: (входов с разницей на 8 битах, максимум, на 16 битах, максимум).
struct Diff {
    eight: usize,
    eight_max: u16,
    sixteen: usize,
    sixteen_max: u16,
    /// Входы (b по компонентам), у которых P ≠ R на 8 битах.
    eight_inputs: Vec<Vec<u8>>,
}

fn compare(from: Model, to: Model, input: &[u16], ins: usize, outs: usize) -> Diff {
    let p = run(from, to, Intent::Perceptual, input, outs);
    let r = run(from, to, Intent::RelativeColorimetric, input, outs);
    let mut diff = Diff {
        eight: 0,
        eight_max: 0,
        sixteen: 0,
        sixteen_max: 0,
        eight_inputs: Vec::new(),
    };
    for (point, (po, ro)) in input.chunks(ins).zip(p.chunks(outs).zip(r.chunks(outs))) {
        let sixteen = po.iter().zip(ro).map(|(a, b)| a.abs_diff(*b)).max();
        let eight = po
            .iter()
            .zip(ro)
            .map(|(a, b)| u16::from(narrow(*a).abs_diff(narrow(*b))))
            .max();
        if let Some(d) = sixteen.filter(|&d| d > 0) {
            diff.sixteen += 1;
            diff.sixteen_max = diff.sixteen_max.max(d);
        }
        if let Some(d) = eight.filter(|&d| d > 0) {
            diff.eight += 1;
            diff.eight_max = diff.eight_max.max(d);
            diff.eight_inputs
                .push(point.iter().map(|&v| (v / 257) as u8).collect());
        }
    }
    diff
}

#[test]
fn rgb_and_gray_links_do_not_depend_on_intent() {
    let rgb = grid(3);
    let d = compare(Model::Rgb, Model::Gray, &rgb, 3, 1);
    println!(
        "RGB → серый, {} входов: 8 бит {} (до {}), 16 бит {} (до {})",
        rgb.len() / 3,
        d.eight,
        d.eight_max,
        d.sixteen,
        d.sixteen_max
    );
    assert_eq!((d.eight, d.sixteen), (0, 0), "RGB → серый: P ≠ R");

    let gray: Vec<u16> = (0..=u16::MAX).collect();
    let d = compare(Model::Gray, Model::Rgb, &gray, 1, 3);
    println!(
        "серый → RGB, {} входов: 8 бит {} (до {}), 16 бит {} (до {})",
        gray.len(),
        d.eight,
        d.eight_max,
        d.sixteen,
        d.sixteen_max
    );
    assert_eq!((d.eight, d.sixteen), (0, 0), "серый → RGB: P ≠ R");
}

#[test]
fn cmyk_to_gray_link_depends_on_intent() {
    let cmyk = grid(4);
    let d = compare(Model::Cmyk, Model::Gray, &cmyk, 4, 1);
    let k0: Vec<_> = d.eight_inputs.iter().filter(|b| b[3] == 0).collect();
    println!(
        "CMYK → серый, {} входов: 8 бит {} (до {}), 16 бит {} (до {}); K = 0 на 8 битах: {} — {:?}",
        cmyk.len() / 4,
        d.eight,
        d.eight_max,
        d.sixteen,
        d.sixteen_max,
        k0.len(),
        k0
    );
    assert!(d.eight > 0, "CMYK → серый: P = R на 8 битах");
    assert!(d.sixteen > 0, "CMYK → серый: P = R на 16 битах");
}
