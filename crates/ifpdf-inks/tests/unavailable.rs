//! Эталон замены плашки процессом (бриф S1-43, Р10, шаг 2.2): опция рендера
//! `unavailable` — краски нет на устройстве. Отношения: пустой список — пластины прежние
//! побайтно; Separation и DeviceN — как двойник, где тот же цвет нарисован в запасном
//! пространстве; NChannel — по компонентам со смешением Р9. Сверка с gs
//! `-dMaxSpots=0` — `method/gs_maxspots.py`; the dump test that fed it is deleted
//! (S1-81-P5, audit B10).
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use support::*;

/// Фон: Magenta 100 % без наложения.
const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
/// Тон 1 в запасном: (0,8 0 0,4 0,2) — нулевая Magenta над фоном M 100 % (В1, ревьюер М9).
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]";
const Y: &str = "[/Separation /Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.3 0.9 0] /N 1>>]";
const GS: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";

fn page(body: &str, resources: &str) -> Page {
    Page::new(format!("{BACK}{body}").as_bytes(), resources).extra(" /MediaBox [0 0 100 100]")
}

/// Страница В1: заливка тоном 0,5, обводка тоном 1, начальный цвет после `cs` (тон 1).
fn b1(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}/X cs 0.5 scn 10 10 30 30 re f /X CS 1 SCN 4 w 60 15 m 90 15 l S /X cs 60 60 30 30 re f"
        ),
        &format!("<</ColorSpace <</X {X}>> {GS}>>"),
    )
}

/// Двойник В1: тот же цвет в DeviceCMYK.
fn b1_twin(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}0.4 0 0.2 0.1 k 10 10 30 30 re f 0.8 0 0.4 0.2 K 4 w 60 15 m 90 15 l S 0.8 0 0.4 0.2 k 60 60 30 30 re f"
        ),
        &format!("<<{GS}>>"),
    )
}

/// В2: запасные Lab, DeviceRGB, DeviceGray (тон 1). Имена ресурсов не `/L`, `/R`, `/G`:
/// `/G` — сокращение DeviceGray встроенного изображения, gs 10.08.0 на `/G cs` пишет «used
/// inline colour space inappropriately» и квадрат не рисует (шаг 2.3).
fn b2() -> Page {
    page(
        "/La cs 1 scn 5 5 25 25 re f /Rg cs 1 scn 35 5 25 25 re f /Gy cs 1 scn 65 5 25 25 re f",
        "<</ColorSpace <</La [/Separation /X [/Lab <</WhitePoint [0.9505 1 1.089]>>] \
         <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 -30] /N 1>>] \
         /Rg [/Separation /X /DeviceRGB <</FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.2 0.6 0.4] /N 1>>] \
         /Gy [/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1>>]>>>>",
    )
}

fn b2_twin() -> Page {
    page(
        "/L cs 50 60 -30 sc 5 5 25 25 re f 0.2 0.6 0.4 rg 35 5 25 25 re f 0.3 g 65 5 25 25 re f",
        "<</ColorSpace <</L [/Lab <</WhitePoint [0.9505 1 1.089]>>]>>>>",
    )
}

/// В3: DeviceN `[/X /Y]` и `[/X /Cyan]` — целиком через запасное.
fn b3() -> Page {
    page(
        "/D cs 0.5 0.7 scn 10 10 30 30 re f /C cs 0.6 0.3 scn 60 60 30 30 re f",
        "<</ColorSpace <</D [/DeviceN [/X /Y] /DeviceCMYK 100 0 R] \
         /C [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R]>>>>",
    )
}

/// В4: NChannel `[/X /Cyan]` с записью X, без неё и NChannel `[/X /Y]`.
fn b4() -> Page {
    page(
        &format!(
            "/N cs 0.5 0.3 scn 5 5 25 25 re f /M cs 0.5 0.3 scn 35 5 25 25 re f \
             /P cs 0.5 0.7 scn 65 5 25 25 re f {}",
            "/OP gs /N cs 1 0.2 scn 5 60 25 25 re f"
        ),
        &format!(
            "<</ColorSpace <</N [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R \
             <</Subtype /NChannel /Colorants <</X {X}>>>>] \
             /M [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R <</Subtype /NChannel>>] \
             /P [/DeviceN [/X /Y] /DeviceCMYK 100 0 R <</Subtype /NChannel /Colorants <</X {X} /Y {Y}>>>>]>> {GS}>>"
        ),
    )
}

fn doc(pages: Vec<Page>) -> Vec<u8> {
    // 100: (x, y) → (0,8x 0,3y 0,9y 0,2x); 101: (x, c) → (min(1, 0,8x + c) 0 0,4x 0,2x).
    Doc::new(pages)
        .obj(
            100,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul exch 0.2 mul 3 -1 roll dup 0.3 mul exch 0.9 mul 3 -1 roll }",
            ),
        )
        .obj(
            101,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul 3 -1 roll add 1 2 copy gt { exch } if pop exch 0 exch dup 0.4 mul exch 0.2 mul }",
            ),
        )
        .bytes()
}

fn names(pages: &[Vec<(String, Vec<u8>)>]) -> Vec<Vec<String>> {
    pages
        .iter()
        .map(|page| page.iter().map(|(name, _)| name.clone()).collect())
        .collect()
}

#[test]
fn empty_list_keeps_plates() {
    let input = doc(vec![b1(false), b1(true), b2(), b3(), b4()]);
    assert_eq!(plates_device(&input, &[]), plates(&input));
}

#[test]
fn separation_equals_alternate_twin() {
    let input = doc(vec![b1(false), b1(true), b2()]);
    let twin = doc(vec![b1_twin(false), b1_twin(false), b2_twin()]);
    let reference = plates_device(&input, &["X"]);
    assert_eq!(names(&reference)[0], ["Cyan", "Magenta", "Yellow", "Black"]);
    let twin = plates(&twin);
    assert_eq!(reference[0], twin[0], "В1 без наложения");
    // Под OP через запасное рисуются все четыре процессные (табл. 148): нулевая Magenta
    // выбивает фон — как двойник без наложения.
    assert_eq!(reference[1], twin[1], "В1 под OP OPM 1");
    assert_eq!(reference[2], twin[2], "В2");
}

#[test]
fn device_n_whole_alternate() {
    let input = doc(vec![b3()]);
    let reference = plates_device(&input, &["X"]);
    // Y есть на устройстве, но DeviceN [/X /Y] целиком в запасном (§8.6.6.5): пластина Y
    // остаётся (регистрация), на ней пусто.
    let full = plates_device(&input, &["X", "Y"]);
    assert_eq!(reference[0].get(..4), full[0].get(..4));
    assert_eq!(
        names(&reference)[0],
        ["Cyan", "Magenta", "Yellow", "Black", "Y"]
    );
    assert!(
        reference[0][4].1.iter().all(|&v| v == 0),
        "на пластине Y пусто"
    );
}

#[test]
fn nchannel_by_components() {
    let input = doc(vec![b4()]);
    let reference = plates_device(&input, &["X"]);
    let at = |name: &str, x: usize, y: usize| -> u8 {
        let plane = reference[0]
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("пластина {name}"));
        plane.1[(99 - y) * 100 + x]
    };
    // N: X 0,5 → (0,4 0 0,2 0,1), Cyan 0,3; C = 1 − 0,7·0,6 = 0,58.
    let expect = |v: f32| (v * 255.0).round() as u8;
    assert!(at("Cyan", 15, 15).abs_diff(expect(0.58)) <= 1);
    assert!(at("Yellow", 15, 15).abs_diff(expect(0.2)) <= 1);
    assert!(at("Black", 15, 15).abs_diff(expect(0.1)) <= 1);
    assert_eq!(at("Magenta", 15, 15), 0, "без наложения M выбита");
    // M: записи X нет — целиком через запасное: функция 101 (x, c) → (min(1, 0,8x + c) 0 0,4x 0,2x).
    assert!(at("Cyan", 45, 15).abs_diff(expect(0.7)) <= 1);
    // P: [/X /Y], Y на устройстве — пластина Y тоном 0,7, X — через запись `/Colorants`.
    assert!(at("Y", 75, 15).abs_diff(expect(0.7)) <= 1);
    assert!(at("Cyan", 75, 15).abs_diff(expect(0.4)) <= 1);
    assert_eq!(at("Magenta", 75, 15), 0);
    // Под OP: процессные рисуются, плашки сохранены (табл. 148); X 1 → (0,8 0 0,4 0,2),
    // Cyan 0,2: C = 1 − 0,2·0,8 = 0,84; M выбита (рисуются все четыре процессные).
    assert!(at("Cyan", 15, 70).abs_diff(expect(0.84)) <= 1);
    assert_eq!(at("Magenta", 15, 70), 0);
}

/// Порог пластин у шейдингов — наш рендер против нашего (ревью диффа посадки 2, Б-М5: замер
/// ревьюера — до 3–4 уровней); порог класса «плавный цвет» 13 (S1-19, решение 2026-11-28) — для
/// сверки с gs, здесь он пропустил бы ошибку выборки.
const SMOOTH: u8 = 4;

/// Осевой шейдинг во всю страницу (причина А Г1, `method/g1_causes.py syn` `a_nchannel`).
fn axial_page(space: &str, function: &str) -> Page {
    page(
        "q 0 0 100 100 re W n /Sh sh Q",
        &format!(
            "<</Shading <</Sh <</ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] \
             /Extend [true true] /Function {function}>>>>>>"
        ),
    )
}

/// Шейдинг в NChannel с недоступной краской (причина А Г1): смешение Р9 нелинейно по t,
/// эталон проверяет линейность в уровнях пластин, как у запасного. X тоном x — (0,5x 0 x 0),
/// Cyan тоном c; t ↦ (x, c) = (1 − t, t): C = 1 − (1 − 0,5x)(1 − c) = 0,5 + 0,5t², Y = 1 − t.
/// Двойник — тот же шейдинг в DeviceCMYK с функцией типа 4, считающей смешение (объект 103).
#[test]
fn nchannel_shading_mix_not_linear() {
    let nchannel = "[/DeviceN [/X /Cyan] /DeviceCMYK 102 0 R <</Subtype /NChannel /Colorants \
                    <</X [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                    /C0 [0 0 0 0] /C1 [0.5 0 1 0] /N 1>>]>> /Process <</ColorSpace /DeviceCMYK \
                    /Components [/Cyan /Magenta /Yellow /Black]>>>>]";
    let objects = |page: Page| {
        Doc::new(vec![page])
            .obj(
                102,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ exch dup 0.5 mul 1 exch sub 3 -1 roll 1 exch sub mul 1 exch sub exch 0 exch 0 }",
                ),
            )
            .obj(
                103,
                &stream(
                    "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ dup 0.5 mul 0.5 add 1 index 1 exch sub mul 1 exch sub exch 1 exch sub 0 exch 0 }",
                ),
            )
            .bytes()
    };
    let input = objects(axial_page(
        nchannel,
        "<</FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1>>",
    ));
    let twin = objects(axial_page("/DeviceCMYK", "103 0 R"));
    let reference = plates_device(&input, &["X"]);
    let twin = plates(&twin);
    assert_eq!(names(&reference), names(&twin));
    let mut most = 0;
    for ((_, got), (_, want)) in reference[0].iter().zip(&twin[0]) {
        for (a, b) in got.iter().zip(want) {
            most = most.max(a.abs_diff(*b));
        }
    }
    assert!(most <= SMOOTH, "эталон против двойника: разница до {most}");
    // Ожидание по формуле в середине строки (t ≈ 0,5): C = 0,5 + 0,5t²; по прямой между
    // концами (0,5 и 1) было бы 0,75.
    let cyan = &reference[0][0].1;
    let t = 50.5 / 100.0;
    let want = ((0.5 + 0.5 * t * t) * 255.0f32).round() as u8;
    assert!(cyan[50 * 100 + 50].abs_diff(want) <= SMOOTH);
}
