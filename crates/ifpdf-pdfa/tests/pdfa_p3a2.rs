//! Правила П3а-2 (цвет; бриф S1-60 П3а-2, проверка 1) на синтетике частей 1–3, случаи —
//! `docs/tasks/S1-60/cases-P3a2.md`.
//!
//! Отношение 1: нарушенные правила П3а-1а, П3а-1б и П3а-2 = цели случая (сравниваются
//! правила со статусом `Checked`; правила вне `DONE` пропускаются). Отношение 2: то же,
//! что у veraPDF 1.30.4 (`PDFE_VERAPDF`), кроме пар Т-строк; «не проверено» не
//! сравнивается. Итог veraPDF по пунктам цвета и расхождения целей П3а-2 с ним печатаются
//! для `measurements.md`.
mod common;

use std::collections::BTreeSet;

use common::content::{catalogued, form, part_number, report, stream, tail_of};
use common::verapdf::verapdf_utc;
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Level, Part, Report, Status};
use ifpdf_pdfa::{A1B, A2B, A3B, RULES};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

struct Case {
    name: &'static str,
    file: Vec<u8>,
    /// Хвосты нарушенных правил по частям 1, 2, 3.
    targets: [Vec<&'static str>; 3],
    /// Хвосты правил «не проверено» по частям 1, 2, 3.
    skipped: [Vec<&'static str>; 3],
}

/// Цели: ч.1 и ч.2/3.
fn t(one: &[&'static str], two: &[&'static str]) -> [Vec<&'static str>; 3] {
    [one.to_vec(), two.to_vec(), two.to_vec()]
}

fn case(name: &'static str, file: Vec<u8>, targets: [Vec<&'static str>; 3]) -> Case {
    Case {
        name,
        file,
        targets,
        skipped: [Vec::new(), Vec::new(), Vec::new()],
    }
}

/// Случай с правилами «не проверено» `skipped` по частям.
fn skip(case: Case, skipped: [Vec<&'static str>; 3]) -> Case {
    Case { skipped, ..case }
}

/// Профиль ICC: заголовок 128 байт (версия `major.minor`, класс, пространство) и пустая
/// таблица тегов; `/N` — по пространству.
fn icc_v(class: &[u8; 4], space: &[u8; 4], major: u8, minor: u8) -> Vec<u8> {
    let mut header = vec![0u8; 132];
    header[0..4].copy_from_slice(&132u32.to_be_bytes());
    header[8] = major;
    header[9] = minor;
    header[12..16].copy_from_slice(class);
    header[16..20].copy_from_slice(space);
    header[20..24].copy_from_slice(b"XYZ ");
    header[36..40].copy_from_slice(b"acsp");
    let components = match space {
        b"GRAY" => 1,
        b"CMYK" => 4,
        _ => 3,
    };
    stream(&format!("/N {components}"), &header)
}

/// Профиль версии 2.1 класса по пространству (`mntr` у RGB и Gray, `prtr` у CMYK).
fn icc(space: &[u8; 4]) -> Vec<u8> {
    let class = if space == b"CMYK" { b"prtr" } else { b"mntr" };
    icc_v(class, space, 2, 0x10)
}

/// Намерение PDF/A: нет, RGB или CMYK.
#[derive(Clone, Copy)]
enum Oi {
    None,
    Rgb,
    Cmyk,
}

/// Файл: каталог (1) с намерением `oi` (профиль — объект 5, без намерения — `null`),
/// `/Pages` (2), страница (3, добавка `page`), `/Contents` (4, `content`), `extras` — с
/// объекта 6.
fn doc(oi: Oi, page: &str, content: &[u8], extras: Vec<Vec<u8>>) -> Vec<u8> {
    let (catalog, profile) = match oi {
        Oi::None => (String::new(), b"null".to_vec()),
        Oi::Rgb | Oi::Cmyk => (
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
             /OutputConditionIdentifier (x) /DestOutputProfile 5 0 R >>]"
                .to_owned(),
            icc(if matches!(oi, Oi::Rgb) {
                b"RGB "
            } else {
                b"CMYK"
            }),
        ),
    };
    let mut objects = vec![profile];
    objects.extend(extras);
    catalogued(&catalog, "", page, content, objects)
}

/// [`doc`] со своим `/Resources` страницы.
fn res(oi: Oi, resources: &str, content: &[u8], extras: Vec<Vec<u8>>) -> Vec<u8> {
    doc(
        oi,
        &format!("/Resources << {resources} >>"),
        content,
        extras,
    )
}

/// Функция типа 2 из 1 входа в `n` выходов.
fn tint(n: usize) -> String {
    format!(
        "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>",
        "0 ".repeat(n),
        "1 ".repeat(n)
    )
}

/// Функция типа 4 из `inputs` входов в `outputs` выходов (поток).
fn calculator(inputs: usize, outputs: usize) -> Vec<u8> {
    stream(
        &format!(
            "/FunctionType 4 /Domain [{}] /Range [{}]",
            "0 1 ".repeat(inputs),
            "0 1 ".repeat(outputs)
        ),
        format!("{{ {} {} }}", "pop ".repeat(inputs), "0 ".repeat(outputs)).as_bytes(),
    )
}

/// Изображение 1×1 пространства `space` с добавкой `extra`.
fn image(space: &str, extra: &str) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {space} \
             /BitsPerComponent 8 {extra}"
        ),
        b"abcd",
    )
}

const FILL: &[u8] = b"0 0 10 10 re f";
const EXT: &str = "/Type /ExtGState";

/// Цели Device-цвета: RGB, CMYK, Gray (ч.1 и ч.2/3).
const DEV_RGB: (&str, &str) = ("6.2.3.3-1", "6.2.4.3-2");
const DEV_CMYK: (&str, &str) = ("6.2.3.3-2", "6.2.4.3-3");
const DEV_GRAY: (&str, &str) = ("6.2.3.3-3", "6.2.4.3-4");

fn dev(families: &[(&'static str, &'static str)]) -> [Vec<&'static str>; 3] {
    let one: Vec<_> = families.iter().map(|family| family.0).collect();
    let two: Vec<_> = families.iter().map(|family| family.1).collect();
    [one, two.clone(), two]
}

/// Device-цвет (Т60–Т63).
fn device_cases() -> Vec<Case> {
    let none = || t(&[], &[]);
    let icc_rgb = || icc(b"RGB ");
    let icc_cmyk = || icc(b"CMYK");
    let sep_cmyk = format!("[/Separation /Spot1 /DeviceCMYK {}]", tint(4));
    vec![
        case(
            "rg_fill",
            res(Oi::None, "", b"1 0 0 rg 0 0 10 10 re f", vec![]),
            dev(&[DEV_RGB]),
        ),
        case(
            "rg_only",
            res(Oi::None, "", b"1 0 0 rg", vec![]),
            dev(&[DEV_RGB]),
        ),
        case(
            "k_fill",
            res(Oi::None, "", b"0 0 0 1 k 0 0 10 10 re f", vec![]),
            dev(&[DEV_CMYK]),
        ),
        case(
            "k_only",
            res(Oi::None, "", b"0 0 0 1 k", vec![]),
            dev(&[DEV_CMYK]),
        ),
        case(
            "g_fill",
            res(Oi::None, "", b"0.5 g 0 0 10 10 re f", vec![]),
            dev(&[DEV_GRAY]),
        ),
        case(
            "initial_gray",
            res(Oi::None, "", FILL, vec![]),
            dev(&[DEV_GRAY]),
        ),
        // Review of the П3а-2 diff, remark 3: `sc` sets the initial DeviceGray, no `cs`.
        case(
            "initial_gray_set_by_sc",
            res(Oi::None, "", b"0.5 sc 0 0 10 10 re f", vec![]),
            dev(&[DEV_GRAY]),
        ),
        case(
            "rg_rgb_intent",
            res(Oi::Rgb, "", b"1 0 0 rg 0 0 10 10 re f", vec![]),
            none(),
        ),
        case(
            "rg_cmyk_intent",
            res(Oi::Cmyk, "", b"1 0 0 rg 0 0 10 10 re f", vec![]),
            dev(&[DEV_RGB]),
        ),
        case(
            "k_cmyk_intent",
            res(Oi::Cmyk, "", b"0 0 0 1 k 0 0 10 10 re f", vec![]),
            none(),
        ),
        case(
            "k_rgb_intent",
            res(Oi::Rgb, "", b"0 0 0 1 k 0 0 10 10 re f", vec![]),
            dev(&[DEV_CMYK]),
        ),
        case(
            "g_rgb_intent",
            res(Oi::Rgb, "", b"0.5 g 0 0 10 10 re f", vec![]),
            none(),
        ),
        case(
            "inline_rgb",
            res(
                Oi::None,
                "",
                b"q 10 0 0 10 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 ID abc EI Q",
                vec![],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "image_rgb",
            res(
                Oi::None,
                "/XObject << /I 6 0 R >>",
                b"q 10 0 0 10 0 0 cm /I Do Q",
                vec![image("/DeviceRGB", "")],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "shading_rgb",
            res(
                Oi::None,
                &format!(
                    "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB \
                     /Coords [0 0 10 0] /Function {} >> >>",
                    tint(3)
                ),
                b"/S sh",
                vec![],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "indexed_rgb",
            res(
                Oi::None,
                "/ColorSpace << /I [/Indexed /DeviceRGB 1 <000000FFFFFF>] >>",
                b"/I cs 1 sc 0 0 10 10 re f",
                vec![],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "pattern_base_rgb",
            res(
                Oi::None,
                "/ColorSpace << /P [/Pattern /DeviceRGB] >> /Pattern << /T 6 0 R >>",
                b"/P cs 1 0 0 /T scn 0 0 10 10 re f",
                vec![stream(
                    "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 5 5] /XStep 5 \
                     /YStep 5 /Resources << >>",
                    b"0 0 5 5 re f",
                )],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "separation_cmyk_alternate",
            res(
                Oi::None,
                &format!("/ColorSpace << /S {sep_cmyk} >>"),
                b"/S cs 1 sc 0 0 10 10 re f",
                vec![],
            ),
            dev(&[DEV_CMYK]),
        ),
        case(
            "default_rgb_icc",
            res(
                Oi::None,
                "/ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >>",
                b"1 0 0 rg 0 0 10 10 re f",
                vec![icc_rgb()],
            ),
            none(),
        ),
        case(
            "default_rgb_page_not_form",
            res(
                Oi::None,
                "/ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >> /XObject << /F 7 0 R >>",
                b"/F Do",
                vec![
                    icc_rgb(),
                    form("/Resources << >>", b"1 0 0 rg 0 0 10 10 re f"),
                ],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "default_rgb_device",
            res(
                Oi::None,
                "/ColorSpace << /DefaultRGB /DeviceRGB >>",
                b"1 0 0 rg 0 0 10 10 re f",
                vec![],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "default_rgb_icc_four",
            res(
                Oi::None,
                "/ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >>",
                b"1 0 0 rg 0 0 10 10 re f",
                vec![icc_cmyk()],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "default_cmyk_devicen",
            res(
                Oi::None,
                "/ColorSpace << /DefaultCMYK [/DeviceN [/Cyan /Magenta /Yellow /Black] \
                 /DeviceCMYK 6 0 R] >>",
                b"0 0 0 1 k 0 0 10 10 re f",
                vec![calculator(4, 4)],
            ),
            t(&[DEV_CMYK.0], &[]),
        ),
        case(
            "default_gray_separation",
            res(
                Oi::None,
                &format!("/ColorSpace << /DefaultGray {sep_cmyk} >>"),
                FILL,
                vec![],
            ),
            dev(&[DEV_GRAY]),
        ),
        case(
            "default_rgb_devicen",
            res(
                Oi::None,
                "/ColorSpace << /DefaultRGB [/DeviceN [/Red /Green /Blue] /DeviceRGB 6 0 R] >>",
                b"1 0 0 rg 0 0 10 10 re f",
                vec![calculator(3, 3)],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "default_cmyk_devicen_form",
            res(
                Oi::None,
                "/ColorSpace << /DefaultCMYK [/DeviceN [/Cyan /Magenta /Yellow /Black] \
                 /DeviceCMYK 6 0 R] >> /XObject << /F 7 0 R >>",
                b"0 0 0 1 k /F Do",
                vec![calculator(4, 4), form("", FILL)],
            ),
            t(&[DEV_CMYK.0], &[]),
        ),
        case(
            "default_cmyk_calcmyk_form",
            res(
                Oi::None,
                "/ColorSpace << /DefaultCMYK [/CalCMYK << /WhitePoint [0.9505 1 1.089] >>] >> \
                 /XObject << /F 6 0 R >>",
                b"0 0 0 1 k /F Do",
                vec![form("", FILL)],
            ),
            dev(&[DEV_CMYK]),
        ),
        case(
            "default_cmyk_page_form_own_resources",
            res(
                Oi::None,
                "/ColorSpace << /DefaultCMYK [/ICCBased 6 0 R] >> /XObject << /F 7 0 R >>",
                b"0 0 0 1 k /F Do",
                vec![icc_cmyk(), form("/Resources << >>", FILL)],
            ),
            dev(&[DEV_CMYK]),
        ),
        case(
            "separation_equal_to_default_gray",
            res(
                Oi::None,
                "/ColorSpace << /DefaultGray 6 0 R /S 6 0 R >>",
                b"/S cs 1 sc 0 0 10 10 re f",
                vec![
                    format!("[/Separation /Spot1 [/ICCBased 7 0 R] {}]", tint(4)).into_bytes(),
                    icc_cmyk(),
                ],
            ),
            none(),
        ),
        case(
            "chosen_default_cmyk_form",
            res(
                Oi::None,
                "/ColorSpace << /DefaultCMYK 6 0 R /CS0 6 0 R >> /XObject << /F 8 0 R >>",
                b"/CS0 cs 0 0 0 1 sc /F Do",
                vec![
                    b"[/ICCBased 7 0 R]".to_vec(),
                    icc_cmyk(),
                    form("/Resources << >>", FILL),
                ],
            ),
            none(),
        ),
        case(
            "chosen_default_cmyk_form_and_k",
            res(
                Oi::None,
                "/ColorSpace << /DefaultCMYK 6 0 R /CS0 6 0 R >> /XObject << /F 8 0 R >>",
                b"0 0 0 1 k /CS0 cs 0 0 0 1 sc /F Do",
                vec![
                    b"[/ICCBased 7 0 R]".to_vec(),
                    icc_cmyk(),
                    form("/Resources << >>", FILL),
                ],
            ),
            dev(&[DEV_CMYK]),
        ),
        // Т89: Device colour of a form that the census does not restore; softer than the
        // standard (Т60, Т75 give DeviceCMYK of the form), targets are the engine's verdict.
        // (a) The form sets the page's DeviceCMYK again by `sc`.
        case(
            "form_sc_after_page_k",
            res(
                Oi::None,
                "/ColorSpace << /DefaultCMYK [/ICCBased 6 0 R] >> /XObject << /F 7 0 R >>",
                b"0 0 0 1 k /F Do",
                vec![
                    icc_cmyk(),
                    form("/Resources << >>", b"0 0 0 1 sc 0 0 10 10 re f"),
                ],
            ),
            none(),
        ),
        // (b) The form paints the page's Separation, alternate DeviceCMYK.
        case(
            "form_inherits_separation_cmyk_alternate",
            res(
                Oi::None,
                &format!(
                    "/ColorSpace << /DefaultCMYK [/ICCBased 6 0 R] /CS0 {sep_cmyk} >> \
                     /XObject << /F 7 0 R >>"
                ),
                b"/CS0 cs 1 sc /F Do",
                vec![icc_cmyk(), form("/Resources << >>", FILL)],
            ),
            none(),
        ),
        case(
            "smask_g_gray",
            res(
                Oi::None,
                "/ExtGState << /M << /Type /ExtGState /SMask << /S /Luminosity /G 6 0 R >> \
                 >> >> /ColorSpace << /C [/ICCBased 7 0 R] >>",
                b"/M gs /C cs 1 0 0 sc 0 0 10 10 re f",
                vec![
                    form(
                        "/Group << /S /Transparency /CS /DeviceGray >> /Resources << >>",
                        b"0.5 g 0 0 10 10 re f",
                    ),
                    icc_rgb(),
                ],
            ),
            t(&[DEV_GRAY.0, "6.4-1", "6.4-3"], &[DEV_GRAY.1, "6.2.10-2"]),
        ),
        case(
            "smask_g_default_gray",
            res(
                Oi::None,
                "/ExtGState << /M << /Type /ExtGState /SMask << /S /Luminosity /G 6 0 R >> \
                 >> >> /ColorSpace << /C [/ICCBased 7 0 R] >>",
                b"/M gs /C cs 1 0 0 sc 0 0 10 10 re f",
                vec![
                    form(
                        "/Group << /S /Transparency /CS /DeviceGray >> \
                         /Resources << /ColorSpace << /DefaultGray [/ICCBased 8 0 R] >> >>",
                        b"0.5 g 0 0 10 10 re f",
                    ),
                    icc_rgb(),
                    icc(b"GRAY"),
                ],
            ),
            t(&["6.4-1", "6.4-3"], &["6.2.10-2"]),
        ),
        case(
            "image_smask_gray",
            res(
                Oi::None,
                "/XObject << /I 6 0 R >>",
                b"q 10 0 0 10 0 0 cm /I Do Q",
                vec![
                    image("[/ICCBased 7 0 R]", "/SMask 8 0 R"),
                    icc_rgb(),
                    image("/DeviceGray", ""),
                ],
            ),
            t(&["6.4-2"], &["6.2.10-2"]),
        ),
        case(
            "page_group_rgb",
            doc(
                Oi::None,
                "/Group << /S /Transparency /CS /DeviceRGB >> /Resources << >>",
                b"",
                vec![],
            ),
            t(&[DEV_RGB.0, "6.4-3"], &[DEV_RGB.1]),
        ),
        case(
            "form_group_rgb",
            res(
                Oi::None,
                "/XObject << /F 6 0 R >>",
                b"/F Do",
                vec![form(
                    "/Group << /S /Transparency /CS /DeviceRGB >> /Resources << >>",
                    b"",
                )],
            ),
            t(&[DEV_RGB.0, "6.4-3"], &[DEV_RGB.1, "6.2.10-2"]),
        ),
        case(
            "page_group_not_transparency",
            doc(
                Oi::None,
                "/Group << /S /Other /CS /DeviceRGB >> /Resources << >>",
                b"",
                vec![],
            ),
            none(),
        ),
        case(
            "hidden_form_rg",
            catalogued(
                "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>",
                "",
                "/Resources << /XObject << /H 7 0 R >> >>",
                b"/H Do",
                vec![
                    b"null".to_vec(),
                    b"<< /Type /OCG /Name (L) >>".to_vec(),
                    form("/OC 6 0 R /Resources << >>", b"1 0 0 rg 0 0 10 10 re f"),
                ],
            ),
            dev(&[DEV_RGB]),
        ),
        case(
            "nonprinting_annotation_rg",
            doc(
                Oi::None,
                "/Resources << >> /Annots [6 0 R]",
                b"",
                vec![
                    b"<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 0 \
                      /AP << /N 7 0 R >> >>"
                        .to_vec(),
                    form("/Resources << >>", b"1 0 0 rg 0 0 5 5 re f"),
                ],
            ),
            none(),
        ),
    ]
}

/// 6.2.10-2 (Т66): прозрачность страницы без PDF/A OutputIntent и без `/CS` группы.
fn transparency_cases() -> Vec<Case> {
    let icc_rgb = || icc(b"RGB ");
    // Заливка ICC RGB (6) после `/G0 gs` — без Device-цвета.
    let state = |oi: Oi, entry: &str, page: &str| {
        doc(
            oi,
            &format!(
                "{page} /Resources << /ExtGState << /G0 << {EXT} {entry} >> >> \
                 /ColorSpace << /C [/ICCBased 6 0 R] >> >>"
            ),
            b"/G0 gs /C cs 1 0 0 sc 0 0 10 10 re f",
            vec![icc_rgb()],
        )
    };
    let ours = |one: &[&'static str]| t(one, &["6.2.10-2"]);
    vec![
        case("ca_half", state(Oi::None, "/ca 0.5", ""), ours(&["6.4-6"])),
        case(
            "ca_half_intent",
            state(Oi::Rgb, "/ca 0.5", ""),
            t(&["6.4-6"], &[]),
        ),
        case(
            "ca_half_group_cs",
            state(
                Oi::None,
                "/ca 0.5",
                "/Group << /S /Transparency /CS [/ICCBased 6 0 R] >>",
            ),
            t(&["6.4-3", "6.4-6"], &[]),
        ),
        case(
            "ca_half_group_without_cs",
            state(Oi::None, "/ca 0.5", "/Group << /S /Transparency >>"),
            ours(&["6.4-3", "6.4-6"]),
        ),
        case(
            "bm_compatible",
            state(Oi::None, "/BM /Compatible", ""),
            ours(&[]),
        ),
        case(
            "form_group",
            res(
                Oi::None,
                "/XObject << /F 6 0 R >>",
                b"/F Do",
                vec![form("/Group << /S /Transparency >> /Resources << >>", b"")],
            ),
            ours(&["6.4-3"]),
        ),
        case(
            "image_smask",
            res(
                Oi::None,
                "/XObject << /I 6 0 R >>",
                b"q 10 0 0 10 0 0 cm /I Do Q",
                vec![
                    image("[/ICCBased 7 0 R]", "/SMask 8 0 R"),
                    icc_rgb(),
                    image("[/ICCBased 9 0 R]", ""),
                    icc(b"GRAY"),
                ],
            ),
            ours(&["6.4-2"]),
        ),
        case(
            "annotation_ca",
            doc(
                Oi::None,
                "/Resources << >> /Annots [6 0 R]",
                b"",
                vec![
                    b"<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 4 \
                      /AP << /N 7 0 R >> >>"
                        .to_vec(),
                    form(
                        "/Resources << /ExtGState << /G0 << /ca 0.5 >> >> \
                         /ColorSpace << /C [/ICCBased 8 0 R] >> >>",
                        b"/G0 gs /C cs 1 0 0 sc 0 0 5 5 re f",
                    ),
                    icc_rgb(),
                ],
            ),
            ours(&["6.4-6"]),
        ),
        case(
            "pattern_ca",
            res(
                Oi::None,
                "/Pattern << /T 6 0 R >>",
                b"/Pattern cs /T scn 0 0 10 10 re f",
                vec![
                    stream(
                        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 \
                         /YStep 5 /Resources << /ExtGState << /G0 << /ca 0.5 >> >> \
                         /ColorSpace << /C [/ICCBased 7 0 R] >> >>",
                        b"/G0 gs /C cs 1 0 0 sc 0 0 5 5 re f",
                    ),
                    icc_rgb(),
                ],
            ),
            ours(&["6.4-6"]),
        ),
        case(
            "hidden_ca",
            catalogued(
                "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>",
                "",
                "/Resources << /XObject << /H 7 0 R >> >>",
                b"/H Do",
                vec![
                    b"null".to_vec(),
                    b"<< /Type /OCG /Name (L) >>".to_vec(),
                    form(
                        "/OC 6 0 R /Resources << /ExtGState << /G0 << /ca 0.5 >> >> \
                         /ColorSpace << /C [/ICCBased 8 0 R] >> >>",
                        b"/G0 gs /C cs 1 0 0 sc 0 0 5 5 re f",
                    ),
                    icc_rgb(),
                ],
            ),
            t(&["6.4-6"], &[]),
        ),
    ]
}

/// Профиль ICC (Т9): 6.2.4.2-1; ч.1 — 6.2.3.2-1 (заголовок), 6.2.3.2-2 (`/N`).
const ICC_ONE: &str = "6.2.3.2-1";
const ICC_N: &str = "6.2.3.2-2";
const ICC_TWO: &str = "6.2.4.2-1";

/// Профиль ICC со словарём потока `dict` и заголовком [`icc_v`].
fn icc_dict(dict: &str, space: &[u8; 4]) -> Vec<u8> {
    let mut header = vec![0u8; 132];
    header[0..4].copy_from_slice(&132u32.to_be_bytes());
    header[8] = 2;
    header[9] = 0x10;
    header[12..16].copy_from_slice(if space == b"CMYK" { b"prtr" } else { b"mntr" });
    header[16..20].copy_from_slice(space);
    header[20..24].copy_from_slice(b"XYZ ");
    header[36..40].copy_from_slice(b"acsp");
    stream(dict, &header)
}

/// Заливка пространством `space` (ресурс `/C`), объекты — с 6.
fn filled(space: &str, extras: Vec<Vec<u8>>) -> Vec<u8> {
    res(
        Oi::None,
        &format!("/ColorSpace << /C {space} >>"),
        b"/C cs 0 0 10 10 re f",
        extras,
    )
}

fn icc_cases() -> Vec<Case> {
    let icc_fill = |profile: Vec<u8>| filled("[/ICCBased 6 0 R]", vec![profile]);
    let bad = || icc_v(b"mntr", b"RGB ", 5, 0);
    let both = || t(&[ICC_ONE], &[ICC_TWO]);
    // Намерение — объект 5 с битым потоком Flate.
    let broken_intent = catalogued(
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
         /OutputConditionIdentifier (x) /DestOutputProfile 5 0 R >>]",
        "",
        "/Resources << >>",
        b"1 0 0 rg 0 0 10 10 re f",
        vec![stream("/N 3 /Filter /FlateDecode", b"not a flate stream")],
    );
    vec![
        case(
            "icc_v21",
            icc_fill(icc_v(b"mntr", b"RGB ", 2, 0x10)),
            t(&[], &[]),
        ),
        case(
            "icc_v42",
            icc_fill(icc_v(b"mntr", b"RGB ", 4, 0x20)),
            t(&[ICC_ONE], &[]),
        ),
        case("icc_v50", icc_fill(bad()), both()),
        case(
            "icc_link",
            icc_fill(icc_v(b"link", b"RGB ", 2, 0x10)),
            both(),
        ),
        case(
            "icc_abst",
            icc_fill(icc_v(b"abst", b"RGB ", 2, 0x10)),
            both(),
        ),
        case(
            "icc_xyz",
            icc_fill(icc_v(b"mntr", b"XYZ ", 2, 0x10)),
            both(),
        ),
        case(
            "icc_short",
            icc_fill(stream("/N 3", &[0u8; 100])),
            t(&[ICC_ONE, ICC_N], &[ICC_TWO]),
        ),
        case(
            "icc_cmyk_n3",
            icc_fill(icc_dict("/N 3", b"CMYK")),
            t(&[ICC_N], &[]),
        ),
        case(
            "icc_without_n",
            res(
                Oi::None,
                "/ColorSpace << /C [/ICCBased 6 0 R] >>",
                b"/C cs",
                vec![icc_dict("", b"RGB ")],
            ),
            t(&[ICC_N], &[]),
        ),
        case(
            "icc_indexed_base",
            filled("[/Indexed [/ICCBased 6 0 R] 0 <000000>]", vec![bad()]),
            both(),
        ),
        case(
            "icc_separation_alternate",
            filled(
                &format!("[/Separation /Spot1 [/ICCBased 6 0 R] {}]", tint(3)),
                vec![bad()],
            ),
            both(),
        ),
        case(
            "icc_default_rgb",
            res(
                Oi::None,
                "/ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >>",
                b"1 0 0 rg 0 0 10 10 re f",
                vec![bad()],
            ),
            both(),
        ),
        case(
            "icc_group_cs",
            doc(
                Oi::None,
                "/Group << /S /Transparency /CS [/ICCBased 6 0 R] >> /Resources << >>",
                b"",
                vec![bad()],
            ),
            t(&["6.4-3", ICC_ONE], &[ICC_TWO]),
        ),
        skip(
            case("intent_profile_broken", broken_intent, t(&[], &[])),
            dev(&[DEV_RGB]),
        ),
    ]
}

/// OPM 1 при наложении и рисовании ICCBased CMYK (6.2.4.2-2; ч.1 правила нет).
const OPM: &str = "6.2.4.2-2";

fn opm_cases() -> Vec<Case> {
    let cmyk = || icc(b"CMYK");
    let page = |entry: &str, content: &[u8]| {
        res(
            Oi::None,
            &format!(
                "/ExtGState << /G0 << {EXT} {entry} >> >> \
                 /ColorSpace << /C [/ICCBased 6 0 R] >>"
            ),
            content,
            vec![cmyk()],
        )
    };
    let none = || t(&[], &[]);
    let ours = || t(&[], &[OPM]);
    vec![
        case(
            "opm_fill",
            page("/OP true /OPM 1", b"/G0 gs /C cs 0 0 10 10 re f"),
            ours(),
        ),
        case(
            "opm_stroke_fill_overprint",
            page("/op true /OPM 1", b"/G0 gs /C CS 0 0 10 10 re S"),
            ours(),
        ),
        case(
            "opm_without_overprint",
            page("/OPM 1", b"/G0 gs /C cs 0 0 10 10 re f"),
            none(),
        ),
        case(
            "opm_default_cmyk",
            res(
                Oi::None,
                &format!(
                    "/ExtGState << /G0 << {EXT} /OP true /OPM 1 >> >> \
                     /ColorSpace << /DefaultCMYK [/ICCBased 6 0 R] >>"
                ),
                b"/G0 gs 0 0 0 1 k 0 0 10 10 re f",
                vec![cmyk()],
            ),
            ours(),
        ),
        case(
            "opm_form",
            res(
                Oi::None,
                &format!(
                    "/ExtGState << /G0 << {EXT} /OP true /OPM 1 >> >> /XObject << /F 7 0 R >>"
                ),
                b"/G0 gs /F Do",
                vec![
                    cmyk(),
                    form(
                        "/Resources << /ColorSpace << /C [/ICCBased 6 0 R] >> >>",
                        b"/C cs 0 0 5 5 re f",
                    ),
                ],
            ),
            ours(),
        ),
        case(
            "opm_select_only",
            page("/OP true /OPM 1", b"/G0 gs /C cs"),
            none(),
        ),
    ]
}

/// Число красок DeviceN (ч.1 и ч.2/3), `/Colorants`, Separation одного имени (Т64).
const INKS: (&str, &str) = ("6.1.12-9", "6.1.13-9");
const COLORANTS: &str = "6.2.4.4-1";
const SAME_SEP: &str = "6.2.4.4-2";

/// Separation `name` с запасным ICC CMYK (6) и функцией `tint`.
fn sep(name: &str, tint: &str) -> String {
    format!("[/Separation /{name} [/ICCBased 6 0 R] {tint}]")
}

/// DeviceN имён `names` с запасным ICC CMYK (6), функцией 7 и атрибутами `attrs`.
fn devn(names: &[&str], attrs: &str) -> String {
    let names: String = names.iter().map(|name| format!("/{name} ")).collect();
    format!("[/DeviceN [{names}] [/ICCBased 6 0 R] 7 0 R {attrs}]")
}

/// Пространства `spaces` (ресурсы `/C0`…) выбраны и залиты; ICC CMYK — 6, `extras` — с 7.
fn inked(spaces: &[String], extras: Vec<Vec<u8>>) -> Vec<u8> {
    let dict: String = spaces
        .iter()
        .enumerate()
        .map(|(index, space)| format!("/C{index} {space} "))
        .collect();
    let content: String = (0..spaces.len())
        .map(|index| format!("/C{index} cs 0 0 10 10 re f\n"))
        .collect();
    let mut objects = vec![icc(b"CMYK")];
    objects.extend(extras);
    res(
        Oi::None,
        &format!("/ColorSpace << {dict}>>"),
        content.as_bytes(),
        objects,
    )
}

/// DeviceN на `n` плашек, все в `/Colorants`.
fn many_inks(n: usize) -> Vec<u8> {
    let names: Vec<String> = (1..=n).map(|index| format!("Spot{index}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let colorants: String = names
        .iter()
        .map(|name| format!("/{name} {} ", sep(name, &tint(4))))
        .collect();
    inked(
        &[devn(&refs, &format!("<< /Colorants << {colorants}>> >>"))],
        vec![calculator(n, 4)],
    )
}

fn ink_cases() -> Vec<Case> {
    let none = || t(&[], &[]);
    let colorants = || t(&[], &[COLORANTS]);
    let same = || t(&[], &[SAME_SEP]);
    let other_tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";
    let program = b"{ pop 0 0 0 0 }";
    let tint_stream = |dict: &str, data: &[u8]| {
        stream(
            &format!("/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] {dict}"),
            data,
        )
    };
    let hex: String = program.iter().map(|byte| format!("{byte:02X}")).collect();
    let hex_spaced: String = program.iter().map(|byte| format!("{byte:02x} ")).collect();
    vec![
        case(
            "devicen_cyan_spot",
            inked(&[devn(&["Cyan", "Spot1"], "")], vec![calculator(2, 4)]),
            colorants(),
        ),
        case(
            "devicen_red_green",
            inked(&[devn(&["Red", "Green"], "")], vec![calculator(2, 4)]),
            colorants(),
        ),
        case(
            "devicen_none_spot_colorants",
            inked(
                &[devn(
                    &["None", "Spot1"],
                    &format!("<< /Colorants << /Spot1 {} >> >>", sep("Spot1", &tint(4))),
                )],
                vec![calculator(2, 4)],
            ),
            none(),
        ),
        case(
            "nchannel_process_cmyk",
            inked(
                &[devn(
                    &["Cyan", "Spot1"],
                    "<< /Subtype /NChannel /Process << /ColorSpace [/ICCBased 6 0 R] \
                     /Components [/Cyan /Magenta /Yellow /Black] >> >>",
                )],
                vec![calculator(2, 4)],
            ),
            colorants(),
        ),
        case(
            "nchannel_process_names",
            inked(
                &[devn(
                    &["P1", "Spot1"],
                    &format!(
                        "<< /Subtype /NChannel /Process << /ColorSpace [/ICCBased 6 0 R] \
                         /Components [/P1 /P2 /P3 /P4] >> /Colorants << /Spot1 {} >> >>",
                        sep("Spot1", &tint(4))
                    ),
                )],
                vec![calculator(2, 4)],
            ),
            none(),
        ),
        case(
            "separation_two_tints",
            inked(&[sep("Spot1", &tint(4)), sep("Spot1", other_tint)], vec![]),
            same(),
        ),
        case(
            "separation_same_direct",
            inked(&[sep("Spot1", &tint(4)), sep("Spot1", &tint(4))], vec![]),
            none(),
        ),
        case(
            "separation_same_direct_indirect",
            inked(
                &[sep("Spot1", &tint(4)), sep("Spot1", "7 0 R")],
                vec![tint(4).into_bytes()],
            ),
            none(),
        ),
        case(
            "separation_same_filtered",
            inked(
                &[sep("Spot1", "7 0 R"), sep("Spot1", "8 0 R")],
                vec![
                    tint_stream("", program),
                    tint_stream("/Filter /ASCIIHexDecode", format!("{hex}>").as_bytes()),
                ],
            ),
            none(),
        ),
        case(
            "separation_same_raw_differs",
            inked(
                &[sep("Spot1", "7 0 R"), sep("Spot1", "8 0 R")],
                vec![
                    tint_stream("/Filter /ASCIIHexDecode", format!("{hex}>").as_bytes()),
                    tint_stream(
                        "/Filter /ASCIIHexDecode",
                        format!("{hex_spaced}>").as_bytes(),
                    ),
                ],
            ),
            none(),
        ),
        case(
            "separation_alternates_differ",
            inked(
                &[
                    sep("Spot1", &tint(4)),
                    format!("[/Separation /Spot1 [/ICCBased 7 0 R] {}]", tint(4)),
                ],
                vec![icc_v(b"prtr", b"CMYK", 2, 0)],
            ),
            same(),
        ),
        case(
            "separation_in_colorants",
            inked(
                &[
                    devn(
                        &["Spot1"],
                        &format!("<< /Colorants << /Spot1 {} >> >>", sep("Spot1", &tint(4))),
                    ),
                    sep("Spot1", other_tint),
                ],
                vec![calculator(1, 4)],
            ),
            same(),
        ),
        case("devicen_8", many_inks(8), none()),
        case("devicen_9", many_inks(9), t(&[INKS.0], &[])),
        case("devicen_32", many_inks(32), t(&[INKS.0], &[])),
        case("devicen_33", many_inks(33), t(&[INKS.0], &[INKS.1])),
    ]
}

/// JPX (Т65): коробки JP2 и кодовый поток с маркером `SIZ`.
const JPX_CHANNELS: &str = "6.2.8.3-1";
const JPX_APPROX: &str = "6.2.8.3-2";
const JPX_METH: &str = "6.2.8.3-3";
const JPX_JAB: &str = "6.2.8.3-4";
const JPX_DEPTH: &str = "6.2.8.3-5";

/// Коробка JP2: длина, тип, тело.
fn jbox(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(body.len() + 8).expect("длина коробки");
    let mut bytes = length.to_be_bytes().to_vec();
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(body);
    bytes
}

/// `ihdr`: 1×1, `channels` каналов, поле BPC — `bpc` (глубина минус 1; 255 — разные).
fn ihdr(channels: u16, bpc: u8) -> Vec<u8> {
    let mut body = 1u32.to_be_bytes().to_vec();
    body.extend_from_slice(&1u32.to_be_bytes());
    body.extend_from_slice(&channels.to_be_bytes());
    body.extend_from_slice(&[bpc, 7, 0, 0]);
    jbox(b"ihdr", &body)
}

/// `colr` METH 1 с перечислимым пространством `enum_cs`.
fn colr(approx: u8, enum_cs: u32) -> Vec<u8> {
    let mut body = vec![1, 0, approx];
    body.extend_from_slice(&enum_cs.to_be_bytes());
    jbox(b"colr", &body)
}

/// Кодовый поток: `SOC`, `SIZ` на `channels` каналов глубины `depth`, `EOC`.
fn codestream(channels: u16, depth: u8) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0x4F, 0xFF, 0x51];
    bytes.extend_from_slice(&(38 + 3 * channels).to_be_bytes());
    bytes.extend_from_slice(&[0, 0]);
    for value in [1u32, 1, 0, 0, 1, 1, 0, 0] {
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    bytes.extend_from_slice(&channels.to_be_bytes());
    for _ in 0..channels {
        bytes.extend_from_slice(&[depth - 1, 1, 1]);
    }
    bytes.extend_from_slice(&[0xFF, 0xD9]);
    bytes
}

/// Файл JP2: подпись, `ftyp`, `jp2h` из коробок `header`, `jp2c`.
fn jp2(header: &[Vec<u8>], channels: u16, depth: u8) -> Vec<u8> {
    let mut bytes = jbox(b"jP  ", &[0x0D, 0x0A, 0x87, 0x0A]);
    bytes.extend(jbox(b"ftyp", b"jp2 \0\0\0\0jp2 "));
    bytes.extend(jbox(b"jp2h", &header.concat()));
    bytes.extend(jbox(b"jp2c", &codestream(channels, depth)));
    bytes
}

/// Страница с изображением JPX `data` (6), добавка словаря `extra`; объекты — с 7.
fn jpx_page(data: &[u8], extra: &str, extras: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![stream(
        &format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter /JPXDecode {extra}"),
        data,
    )];
    objects.extend(extras);
    res(
        Oi::None,
        "/XObject << /I 6 0 R >>",
        b"q 10 0 0 10 0 0 cm /I Do Q",
        objects,
    )
}

fn jpx_cases() -> Vec<Case> {
    // Ч.1: JPXDecode запрещён (Т52, 5.1-1).
    let ours = |two: &[&'static str]| t(&["5.1-1"], two);
    let rgb = |boxes: &[Vec<u8>]| jpx_page(&jp2(boxes, 3, 8), "", vec![]);
    let enum_cs = |code: u32, channels: u16, extra: &str| {
        jpx_page(
            &jp2(&[ihdr(channels, 7), colr(0, code)], channels, 8),
            extra,
            vec![],
        )
    };
    let mut icc_colr = vec![2, 0, 0];
    icc_colr.extend_from_slice(&{
        let mut header = vec![0u8; 132];
        header[0..4].copy_from_slice(&132u32.to_be_bytes());
        header[8] = 5;
        header[12..16].copy_from_slice(b"mntr");
        header[16..20].copy_from_slice(b"RGB ");
        header[36..40].copy_from_slice(b"acsp");
        header
    });
    let mut meth4 = vec![4, 0, 0];
    meth4.extend_from_slice(&16u32.to_be_bytes());
    vec![
        case("jpx_rgb", rgb(&[ihdr(3, 7), colr(0, 16)]), ours(&[])),
        case(
            "jpx_gray_alpha",
            jpx_page(
                &jp2(
                    &[
                        ihdr(2, 7),
                        colr(0, 17),
                        jbox(b"cdef", &[0, 2, 0, 0, 0, 0, 0, 1, 0, 1, 1, 0, 0, 0]),
                    ],
                    2,
                    8,
                ),
                "",
                vec![],
            ),
            ours(&[]),
        ),
        case("jpx_five", enum_cs(16, 5, ""), ours(&[JPX_CHANNELS])),
        case(
            "jpx_two_colr_both_approx",
            rgb(&[ihdr(3, 7), colr(1, 16), colr(1, 16)]),
            ours(&[JPX_APPROX]),
        ),
        case(
            "jpx_two_colr_one_approx",
            rgb(&[ihdr(3, 7), colr(1, 16), colr(0, 16)]),
            ours(&[]),
        ),
        case(
            "jpx_meth4",
            rgb(&[ihdr(3, 7), jbox(b"colr", &meth4)]),
            ours(&[JPX_METH]),
        ),
        case("jpx_enum19", enum_cs(19, 3, ""), ours(&[JPX_JAB])),
        case(
            "jpx_enum12",
            enum_cs(12, 4, ""),
            t(&["5.1-1", DEV_CMYK.0], &[DEV_CMYK.1]),
        ),
        case("jpx_enum9", enum_cs(9, 3, ""), ours(&[])),
        case("jpx_enum11", enum_cs(11, 4, ""), ours(&[])),
        case("jpx_enum14", enum_cs(14, 3, ""), ours(&[])),
        case("jpx_enum16", enum_cs(16, 3, ""), ours(&[])),
        case("jpx_enum17", enum_cs(17, 1, ""), ours(&[])),
        case("jpx_enum18", enum_cs(18, 3, ""), ours(&[])),
        case(
            "jpx_enum19_device_rgb",
            enum_cs(19, 3, "/ColorSpace /DeviceRGB"),
            t(&["5.1-1", DEV_RGB.0], &[JPX_JAB, DEV_RGB.1]),
        ),
        case(
            "jpx_enum12_device_rgb",
            enum_cs(12, 3, "/ColorSpace /DeviceRGB"),
            t(&["5.1-1", DEV_RGB.0], &[DEV_RGB.1]),
        ),
        case(
            "jpx_bpcc_equal",
            rgb(&[ihdr(3, 255), colr(0, 16), jbox(b"bpcc", &[7, 7, 7])]),
            ours(&[]),
        ),
        case(
            "jpx_bpcc_differ",
            rgb(&[ihdr(3, 255), colr(0, 16), jbox(b"bpcc", &[7, 7, 3])]),
            ours(&[JPX_DEPTH]),
        ),
        case(
            "jpx_depth39",
            jpx_page(&jp2(&[ihdr(3, 38), colr(0, 16)], 3, 39), "", vec![]),
            ours(&[JPX_DEPTH]),
        ),
        case(
            "jpx_codestream",
            jpx_page(&codestream(5, 8), "", vec![]),
            ours(&[JPX_CHANNELS]),
        ),
        case(
            "jpx_icc_v5",
            rgb(&[ihdr(3, 7), jbox(b"colr", &icc_colr)]),
            t(&["5.1-1", ICC_ONE], &[ICC_TWO]),
        ),
    ]
}

fn cases() -> Vec<Case> {
    let mut all = device_cases();
    all.extend(transparency_cases());
    all.extend(icc_cases());
    all.extend(opm_cases());
    all.extend(ink_cases());
    all.extend(jpx_cases());
    all
}

/// Сравниваемые правила части: П3а-1а, П3а-1б, П3а-2 со статусом `Checked`.
fn compared(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| matches!(entry.landing, "P3a-1a" | "P3a-1b" | "P3a-2"))
        .filter(|entry| entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| tail_of(entry.rule.id))
        .collect()
}

/// Правила П3а-2 части (все, и вне `DONE`).
fn color(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| entry.landing == "P3a-2")
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| tail_of(entry.rule.id))
        .collect()
}

/// Своё правило (`own`): у veraPDF пары нет (Т6, Т52).
fn own(part: &'static Part, tail: &str) -> bool {
    RULES.iter().any(|entry| {
        entry.own && entry.rule.clause(part).is_some() && tail_of(entry.rule.id) == tail
    })
}

/// Наши нарушенные сравниваемые правила (хвосты), без «не проверено».
fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = compared(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&tail_of(finding.rule)))
        .map(|finding| tail_of(finding.rule).to_owned())
        .collect()
}

fn expected(case: &Case, index: usize) -> BTreeSet<String> {
    let rules = compared(PARTS[index]);
    case.targets[index]
        .iter()
        .filter(|rule| rules.contains(rule))
        .map(|rule| (*rule).to_owned())
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.file, part);
            let mine = ours(&report, part);
            let want = expected(&case, index);
            let unchecked: BTreeSet<&str> = report
                .unchecked
                .iter()
                .map(|item| tail_of(item.rule))
                .filter(|rule| compared(part).contains(rule))
                .collect();
            let skipped: BTreeSet<&str> = case.skipped[index]
                .iter()
                .copied()
                .filter(|rule| compared(part).contains(rule))
                .collect();
            if mine != want || unchecked != skipped {
                wrong.push(format!(
                    "{} {}: наши {mine:?}, цель {want:?}, не проверено {unchecked:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Проверка 2 брифа П3а-2: находки правил П3а-2 на `full.pdf` (вход §1 `measurements.md`,
/// замер veraPDF: 2b — 6.2.4.3-2, -4, 6.2.10-2); «не проверено» — 0.
#[test]
fn full_pdf_color_findings() {
    for (index, part) in PARTS.into_iter().enumerate() {
        let report = report(&common::full(), part);
        let rules = color(part);
        let found: BTreeSet<&str> = report
            .findings
            .iter()
            .filter(|finding| finding.level == Level::Error)
            .map(|finding| tail_of(finding.rule))
            .filter(|rule| rules.contains(rule))
            .collect();
        let want: BTreeSet<&str> = if index == 0 {
            BTreeSet::from(["6.2.3.3-1", "6.2.3.3-3"])
        } else {
            BTreeSet::from(["6.2.4.3-2", "6.2.4.3-4", "6.2.10-2"])
        };
        assert_eq!(found, want, "{}", part.name);
        let unchecked: Vec<&str> = report
            .unchecked
            .iter()
            .map(|item| tail_of(item.rule))
            .filter(|rule| rules.contains(rule))
            .collect();
        assert!(unchecked.is_empty(), "{}: {unchecked:?}", part.name);
    }
}

/// Пары «случай, часть, правило», где veraPDF расходится по Т-строке.
fn exceptions() -> Vec<(&'static str, u8, &'static str, &'static str)> {
    // Device-цвет (Т71–Т78): правило ч.1 и ч.2/3 по каждой части.
    let mut list = Vec::new();
    for (name, family, row) in [
        ("pattern_base_rgb", DEV_RGB, "Т71"),
        ("default_rgb_icc_four", DEV_RGB, "Т72"),
        ("default_gray_separation", DEV_GRAY, "Т73"),
        ("default_gray_separation", DEV_CMYK, "Т73"),
        ("default_cmyk_page_form_own_resources", DEV_CMYK, "Т75"),
        ("chosen_default_cmyk_form_and_k", DEV_CMYK, "Т75"),
        ("smask_g_gray", DEV_GRAY, "Т76"),
        ("page_group_not_transparency", DEV_RGB, "Т77"),
        ("nonprinting_annotation_rg", DEV_RGB, "Т78"),
    ] {
        list.push((name, 1, family.0, row));
        list.push((name, 2, family.1, row));
        list.push((name, 3, family.1, row));
    }
    for name in ["default_cmyk_devicen", "default_cmyk_devicen_form"] {
        list.push((name, 2, DEV_CMYK.1, "Т74"));
        list.push((name, 3, DEV_CMYK.1, "Т74"));
    }
    // Плашки, JPX, прозрачность (Т65, Т79–Т83): ч.2/3.
    for (name, rule, row) in [
        ("default_rgb_devicen", "6.2.4.4-1", "Т79"),
        ("separation_same_direct_indirect", "6.2.4.4-2", "Т80"),
        ("separation_same_filtered", "6.2.4.4-2", "Т80"),
        ("separation_same_raw_differs", "6.2.4.4-2", "Т80"),
        ("jpx_gray_alpha", "6.2.8.3-1", "Т81"),
        ("jpx_enum19_device_rgb", "6.2.8.3-4", "Т65"),
        ("jpx_bpcc_equal", "6.2.8.3-5", "Т65"),
        ("jpx_codestream", "6.2.8.3-2", "Т82"),
        ("jpx_codestream", "6.2.8.3-3", "Т82"),
        ("jpx_codestream", "6.2.8.3-5", "Т82"),
        ("hidden_ca", "6.2.10-2", "Т83"),
    ] {
        list.push((name, 2, rule, row));
        list.push((name, 3, rule, row));
    }
    // Т54: форму `/G` мягкой маски veraPDF 1.30.4 не судит.
    list.extend(vec![
        ("smask_g_gray", 1, "6.4-3", "Т54"),
        ("smask_g_default_gray", 1, "6.4-3", "Т54"),
        ("icc_xyz", 1, "6.2.3.2-2", "Т68"),
        ("intent_profile_broken", 1, "6.2.3.2-2", "Т69"),
        ("opm_stroke_fill_overprint", 2, "6.2.4.2-2", "Т70"),
        ("opm_stroke_fill_overprint", 3, "6.2.4.2-2", "Т70"),
    ]);
    list
}

/// Пункты, итог veraPDF по которым печатается для `measurements.md`.
const MEASURED: [&str; 10] = [
    "5.1", "6.1.12", "6.1.13", "6.2.3.2", "6.2.3.3", "6.2.4.2", "6.2.4.3", "6.2.4.4", "6.2.8.3",
    "6.2.10",
];

#[test]
fn verapdf_agrees_on_p3a2_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p3a2-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let exceptions = exceptions();
    let mut mismatches = Vec::new();
    let mut pairs = 0usize;
    for (flavour, part) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ] {
        let n = part_number(part);
        let dir = root.join(format!("part{n}"));
        std::fs::create_dir_all(&dir).expect("папка");
        for (number, case) in cases.iter().enumerate() {
            std::fs::write(dir.join(format!("{number}.pdf")), &case.file).expect("файл");
        }
        let run = vera.validate(&dir, flavour);
        for (number, case) in cases.iter().enumerate() {
            let outcome = run.files.get(&format!("{number}.pdf")).expect("итог файла");
            let measured: Vec<String> = match outcome {
                Outcome::Validated { rules, .. } => rules
                    .iter()
                    .filter(|rule| rule.status == "failed" && MEASURED.contains(&&*rule.clause))
                    .map(|rule| format!("{}-{}", rule.clause, rule.test))
                    .collect(),
                other => vec![format!("{other:?}")],
            };
            println!(
                "veraPDF {} {}: {}",
                part.name,
                case.name,
                measured.join(" ")
            );
            // Цели П3а-2 против veraPDF — до кода правил (бриф П3а-2, шаг 2).
            let index = usize::from(n - 1);
            for rule in color(part) {
                let (clause, test) = rule.rsplit_once('-').expect("пункт и номер");
                let theirs = outcome.failed(clause, test);
                let target = case.targets[index].contains(&rule);
                if target != theirs {
                    println!(
                        "цель П3а-2 {} {} {rule}: цель {target}, veraPDF {theirs}",
                        part.name, case.name
                    );
                }
            }
            let report = report(&case.file, part);
            let mine_all = ours(&report, part);
            for rule in compared(part) {
                if own(part, rule)
                    || report
                        .unchecked
                        .iter()
                        .any(|item| tail_of(item.rule) == rule)
                {
                    continue;
                }
                let (clause, test) = rule.rsplit_once('-').expect("пункт и номер");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(rule);
                pairs += 1;
                let excused = exceptions
                    .iter()
                    .any(|(name, part, r, _)| *name == case.name && *part == n && *r == rule);
                if mine != theirs && !excused {
                    mismatches.push(format!(
                        "{} {} {rule}: мы {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {rule}: исключение не нужно",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!(
        "П3а-2: пар «файл, правило» {pairs}, расхождений {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "расхождения с veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// Проверка 7 брифа П3а-2 (по образцу П3а-1б): проверка не меняет документ; отчёты одинаковы в процессе и в двух
/// дочерних процессах.
#[test]
fn check_does_not_change_the_document() {
    use ifpdf_conform::Options;
    use ifpdf_model::{Bytes, Document, Limits};
    let fingerprint = |doc: &Document| {
        let store = doc.store();
        (
            store.changed().count(),
            store.next_id(),
            doc.catalog().clone(),
        )
    };
    for case in cases() {
        let doc = Document::open(Bytes::from(case.file.clone()), &Limits::default())
            .expect("открывается");
        let before = fingerprint(&doc);
        for part in PARTS {
            let options = Options {
                part: Some(part),
                ..Options::default()
            };
            ifpdf_pdfa::check(&doc, &options).expect("проверка");
            assert_eq!(fingerprint(&doc), before, "{} {}", case.name, part.name);
        }
    }
}

#[test]
fn reports_are_deterministic() {
    const CHILD: &str = "PDFE_PDFA_P3A2_CHILD";
    const REPORT: &str = "отчёт: ";
    let reports = || -> Vec<String> {
        let mut out = Vec::new();
        for case in cases() {
            for part in PARTS {
                out.push(format!(
                    "{REPORT}{} {} {:?}",
                    case.name,
                    part.name,
                    report(&case.file, part)
                ));
            }
        }
        out
    };
    if std::env::var_os(CHILD).is_some() {
        for line in reports() {
            println!("{line}");
        }
        return;
    }
    let here = reports();
    assert_eq!(here, reports());
    let exe = std::env::current_exe().expect("тест");
    let run = || {
        let output = std::process::Command::new(&exe)
            .args(["--exact", "reports_are_deterministic", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("дочерний процесс");
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).expect("UTF-8");
        stdout
            .lines()
            .filter(|line| line.starts_with(REPORT))
            .map(str::to_owned)
            .collect::<Vec<String>>()
    };
    let first = run();
    assert_eq!(first.len(), here.len());
    assert_eq!(first, run());
    assert_eq!(first, here);
}
