//! Признаки переписи S1-29 (бриф Р5): `soft_mask_cie` — группа мягкой маски с `/CS` CIE
//! по тому же условию, что у `open_mask` рендера; `cal_in_soft_mask` — CalRGB и CalGray в
//! дереве пространства рисования только внутри мягкой маски. Ожидания — отношения: признак
//! есть ровно там, где условие рендера выполнено.
mod common;

use std::collections::BTreeSet;

use common::*;
use ifpdf_content::{Feature, Interpreter, Options};

fn features(page: Page) -> BTreeSet<Feature> {
    let bytes = page.bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    interpreter.inks(&page).unwrap().features
}

const CAL_RGB: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]";
const CAL_GRAY: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";
const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]";
const ICC: &str = "[/ICCBased 11 0 R]";

/// Страница с мягкой маской: `/S` маски `subtype`, словарь `/Group` группы маски
/// `group` (`None` — без `/Group`), содержимое маски `body`.
fn masked(subtype: &str, group: Option<&str>, body: &str, resources: &str) -> Page {
    let extra = group.map(|g| format!(" /Group {g}")).unwrap_or_default();
    let res = format!(
        "<< {resources} /ExtGState << /SM << /SMask << /Type /Mask /S /{subtype} /G 10 0 R >> \
         >> >> >>"
    );
    Page::new(b"/SM gs 0 0 1 1 re f", res.as_bytes())
        .obj(
            10,
            &form(body.as_bytes(), Some(res.as_bytes()), extra.as_bytes()),
        )
        .obj(11, &stream(b"/N 3", b"icc"))
}

/// `soft_mask_cie` — по условию `open_mask`: пространство `/CS`, иначе `/ColorSpace`,
/// ICCBased, CalGray, CalRGB или Lab; любой `/S` маски и словаря группы; без `/Group`
/// маска не строится — признака нет.
#[test]
fn soft_mask_cie_follows_open_mask() {
    let cie = |space: &str| matches!(space, ICC | CAL_RGB | CAL_GRAY | LAB);
    let mut checked = 0;
    for subtype in ["Luminosity", "Alpha"] {
        for group_s in ["/S /Transparency ", "/S /Foo ", ""] {
            for (cs, color_space) in [
                (Some(ICC), None),
                (Some(CAL_RGB), None),
                (Some(CAL_GRAY), None),
                (Some(LAB), None),
                (Some("/DeviceGray"), None),
                (Some("/DeviceRGB"), None),
                (None, None),
                (None, Some(ICC)),
                (None, Some(LAB)),
                (None, Some("/DeviceRGB")),
                (Some("/DeviceGray"), Some(ICC)),
                (Some(ICC), Some("/DeviceGray")),
            ] {
                let mut group = format!("<< {group_s}");
                if let Some(cs) = cs {
                    group.push_str(&format!("/CS {cs} "));
                }
                if let Some(cs) = color_space {
                    group.push_str(&format!("/ColorSpace {cs} "));
                }
                group.push_str(">>");
                let found = features(masked(subtype, Some(&group), "0 0 1 1 re f", ""));
                let want = cs.or(color_space).is_some_and(cie);
                assert_eq!(
                    found.contains(&Feature::SoftMaskCie),
                    want,
                    "{subtype} {group}"
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 2 * 3 * 12);
    let without = features(masked("Luminosity", None, "0 0 1 1 re f", ""));
    assert!(without.contains(&Feature::SoftMaskLuminosity));
    assert!(!without.contains(&Feature::SoftMaskCie));
}

/// Пространства рисования для `cal_in_soft_mask`: имя ресурса, есть ли Cal в дереве,
/// которое готовит рендер (само, база Indexed, запасное Separation и DeviceN, в том числе
/// `/All`).
fn cal_spaces() -> (String, Vec<(&'static str, bool)>) {
    let fn1 = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>";
    let cmyk = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let res = format!(
        "/ColorSpace << /CR {CAL_RGB} /CG {CAL_GRAY} /IX [/Indexed {CAL_RGB} 1 <000000FF8040>] \
         /SP [/Separation /SpotA {CAL_RGB} {fn1}] /AL [/Separation /All {CAL_RGB} {fn1}] /DN \
         [/DeviceN [/SpotA /SpotB] {CAL_RGB} 12 0 R] /SC [/Separation /Cyan /DeviceCMYK {cmyk}] \
         /LB {LAB} >>"
    );
    let spaces = vec![
        ("CR", true),
        ("CG", true),
        ("IX", true),
        ("SP", true),
        ("AL", true),
        ("DN", true),
        ("SC", false),
        ("LB", false),
    ];
    (res, spaces)
}

fn components(name: &str) -> &'static str {
    match name {
        "CR" | "LB" => "0.2 0.4 0.6",
        "DN" => "0.3 0.7",
        "IX" => "1",
        _ => "0.5",
    }
}

/// `cal_in_soft_mask` — только в содержимом мягкой маски и во вложенных в него группах
/// (цель рендера — маска); на странице и в группе вне маски Cal рисуется — признака нет.
/// Запасное Separation и DeviceN, база Indexed — тоже.
#[test]
fn cal_in_soft_mask_only_inside_mask() {
    let (spaces, list) = cal_spaces();
    let function = stream(
        b"/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{ 0 }",
    );
    for (name, cal) in list {
        let paint = format!("/{name} cs {} scn 0 0 1 1 re f", components(name));
        let nested = form(
            paint.as_bytes(),
            Some(format!("<< {spaces} >>").as_bytes()),
            b" /Group << /S /Transparency /I true /CS /DeviceGray >>",
        );
        let inside = features(
            masked(
                "Luminosity",
                Some("<< /S /Transparency /CS /DeviceGray >>"),
                &paint,
                &spaces,
            )
            .obj(12, &function),
        );
        let deep = features(
            masked(
                "Luminosity",
                Some("<< /S /Transparency >>"),
                "/In Do",
                &format!("{spaces} /XObject << /In 13 0 R >>"),
            )
            .obj(12, &function)
            .obj(13, &nested),
        );
        let page_res = format!("<< {spaces} /XObject << /G 13 0 R >> >>");
        let outside = features(
            Page::new(format!("{paint} /G Do").as_bytes(), page_res.as_bytes())
                .obj(12, &function)
                .obj(13, &nested),
        );
        assert_eq!(
            inside.contains(&Feature::CalInSoftMask),
            cal,
            "{name} в маске"
        );
        assert_eq!(
            deep.contains(&Feature::CalInSoftMask),
            cal,
            "{name} во вложенной группе маски"
        );
        assert!(
            !outside.contains(&Feature::CalInSoftMask),
            "{name} вне маски"
        );
    }
}

/// `cal_in_soft_mask` у изображения и шейдинга (`sh`) в маске; вне маски — нет.
#[test]
fn cal_in_soft_mask_images_and_shadings() {
    let image = stream(
        format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {CAL_RGB}")
            .as_bytes(),
        b"\x10\x20\x30",
    );
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace {CAL_GRAY} /Coords [0 0 1 0] /Function << /FunctionType \
         2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>"
    );
    let res = format!("/XObject << /Im 14 0 R >> /Shading << /Sh {shading} >>");
    for body in ["q 1 0 0 1 0 0 cm /Im Do Q", "/Sh sh"] {
        let inside = features(
            masked("Luminosity", Some("<< /S /Transparency >>"), body, &res).obj(14, &image),
        );
        let outside =
            features(Page::new(body.as_bytes(), format!("<< {res} >>").as_bytes()).obj(14, &image));
        assert!(inside.contains(&Feature::CalInSoftMask), "{body} в маске");
        assert!(
            !outside.contains(&Feature::CalInSoftMask),
            "{body} вне маски"
        );
    }
}

/// Новые признаки — до `Transfer` (последние четыре держит `s114.rs`), задачи — «R10»
/// (`soft_mask_cie` готов с S1-40, бриф Р6) и «R5+».
#[test]
fn s129_features_and_tasks() {
    let all = Feature::ALL;
    let at = |f: Feature| all.iter().position(|&x| x == f).unwrap();
    assert!(at(Feature::SoftMaskCie) < at(Feature::Transfer));
    assert!(at(Feature::CalInSoftMask) < at(Feature::Transfer));
    assert_eq!(Feature::SoftMaskCie.task(), "R10");
    assert_eq!(Feature::CalInSoftMask.task(), "R5+");
}
