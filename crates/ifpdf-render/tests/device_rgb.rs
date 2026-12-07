//! S1-71 П1, шаг 3 п. 6: рендер на устройство RGB или серого (`Options::process`).
//!
//! Синтетика М1–М17, М19–М25 (`docs/tasks/S1-71/design.md`, «Замер gs»): страница
//! 10 × 10 pt (М25 — 72 × 72), прямоугольник на всю страницу, значение — центральный
//! пиксель. Колонки: `png16m` — `Rgb`, `pngalpha` — `Rgb` + `alpha`, `pnggray` — `Gray`.
//! Ожидания — числа gs, кроме классов брифа: М22 с тонами 1 0 равна М4 (К4), М24 на
//! `Gray` — как без `/OP` (К5), М25 — 146 ± 1.
//!
//! The dumps `synth_dump` and `corpus_dump` are deleted (S1-81-P5, audit B10): their output
//! is recorded in the closed task S1-71.
//!
//! Catches: a wrong value or a panic of the device (`Rgb`, `Gray`) render paths; axes:
//! device — the conversion to the device space, hostile inputs — the error paths on it.

mod common;

use std::sync::Arc;

use common::{Pdf, open, stream};
use ifpdf_render::{Bits, Options, Plates, Process, Profiles, Samples};

const GREY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// Колонка замера gs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Col {
    /// `png16m`.
    Rgb,
    /// `pngalpha`.
    Alpha,
    /// `pnggray`.
    Gray,
}

/// Профили замера: sGrey, sRGB, ISOcoated; вывод — `output` или sRGB (`Gray` — sGrey).
fn options(col: Col, output: Option<&[u8]>) -> Options {
    let mut o = Options::new(72);
    let out: &[u8] = output.unwrap_or(if col == Col::Gray { GREY } else { SRGB });
    o.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(COATED),
        Arc::from(out),
    );
    o.process = if col == Col::Gray {
        Process::Gray
    } else {
        Process::Rgb
    };
    o.alpha = col == Col::Alpha;
    o
}

/// Центральный пиксель: значения плоскостей по порядку.
fn center(plates: &Plates) -> Vec<u8> {
    let (w, h) = (plates.width as usize, plates.height as usize);
    let at = (h / 2) * w + w / 2;
    plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v[at],
            Samples::U16(v) => (v[at] >> 8) as u8,
        })
        .collect()
}

fn render(pdf: &[u8], options: &Options) -> Result<Plates, ifpdf_render::Error> {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    ifpdf_render::render(&doc, &page, options).map(|r| r.plates)
}

fn pixel(pdf: &[u8], col: Col) -> Vec<u8> {
    let plates = render(pdf, &options(col, None)).unwrap_or_else(|e| panic!("{col:?}: {e}"));
    center(&plates)
}

/// Страница `size` × `size` pt.
fn page(size: u32, resources: &str, content: &str) -> Pdf {
    let mut pdf = Pdf::new(&format!("0 0 {size} {size}"), content);
    pdf.resources = resources.into();
    pdf
}

const RECT: &str = "0 0 10 10 re f";
const GS_HALF: &str = "/ExtGState << /G0 << /ca 0.5 >> >>";
const OP_ON: &str = "/ExtGState << /OP << /OP true /op true /OPM 1 >> >>";

/// Форма 5 0 R с изолированной группой `/CS space` и содержимым `content`.
fn in_group(space: &str, resources: &str, content: &str) -> Pdf {
    let mut pdf = page(10, "/XObject << /Fm0 5 0 R >>", "/Fm0 Do");
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {resources} >> \
             /Group << /S /Transparency /I true /CS {space} >>"
        ),
        content.as_bytes(),
    )];
    pdf
}

/// Ожидания: `png16m`, `pnggray`, `pngalpha` (`None` — не замерено).
struct Case {
    name: String,
    pdf: Pdf,
    rgb: Option<[u8; 3]>,
    gray: Option<u8>,
    alpha: Option<[u8; 4]>,
}

fn case(
    name: &str,
    pdf: Pdf,
    rgb: Option<[u8; 3]>,
    gray: Option<u8>,
    alpha: Option<[u8; 4]>,
) -> Case {
    Case {
        name: name.into(),
        pdf,
        rgb,
        gray,
        alpha,
    }
}

fn fill(color: &str) -> Pdf {
    page(10, "", &format!("{color} {RECT}"))
}

fn sep(name: &str, alt: &str, c0: &str, c1: &str) -> String {
    format!(
        "/ColorSpace << /CS0 [/Separation /{name} {alt} << /FunctionType 2 /Domain [0 1] \
         /C0 [{c0}] /C1 [{c1}] /N 1 >>] >>"
    )
}

/// NChannel М22: `[/Cyan /Spot]`, Process DeviceCMYK, запасное — CMYK 0 0 1 0, у `Spot` —
/// 0 1 0 0.
fn m22(tones: &str) -> Pdf {
    let mut pdf = page(
        10,
        "/ColorSpace << /CS0 [/DeviceN [/Cyan /Spot] /DeviceCMYK 5 0 R << /Subtype /NChannel \
         /Process << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta /Yellow /Black] >> \
         /Colorants << /Spot [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
         /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> >>] >>",
        &format!("/CS0 cs {tones} scn {RECT}"),
    );
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{pop pop 0 0 1 0}",
    )];
    pdf
}

/// NChannel М23: `[/Red /Green /Blue /Spot]`, Process DeviceRGB, записи `/Colorants` у
/// `Spot` нет; запасное — RGB 0 0 1.
fn m23(tones: &str) -> Pdf {
    let mut pdf = page(
        10,
        "/ColorSpace << /CS0 [/DeviceN [/Red /Green /Blue /Spot] /DeviceRGB 5 0 R \
         << /Subtype /NChannel /Process << /ColorSpace /DeviceRGB \
         /Components [/Red /Green /Blue] >> >>] >>",
        &format!("/CS0 cs {tones} scn {RECT}"),
    );
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{pop pop pop pop 0 0 1}",
    )];
    pdf
}

const CAL_RGB: &str = "/DefaultRGB [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8] \
                       /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>]";
const CAL_GRAY: &str = "/DefaultGray [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 1.8 >>]";

/// Синтетика М1–М17, М19–М25 с ожиданиями gs (`design.md`, «Замер gs»).
fn synthetic() -> Vec<Case> {
    let op16 = format!("1 0 0 0 k {RECT} /OP gs 0 1 0 0 k {RECT}");
    let mut m12 = page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}"));
    m12.page
        .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
    let m10 = page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}"));
    let mut cases = vec![
        case(
            "m01",
            fill("0 1 0 rg"),
            Some([0, 255, 0]),
            Some(220),
            Some([0, 255, 0, 255]),
        ),
        case("m02", fill("0.5 g"), Some([127, 127, 127]), Some(127), None),
        case("m03", fill("0 0 0 1 k"), Some([26, 25, 24]), Some(26), None),
        case(
            "m04",
            fill("1 0 0 0 k"),
            Some([0, 158, 227]),
            Some(137),
            None,
        ),
        case(
            "m05",
            fill("1 0.5 0.25 rg"),
            Some([255, 127, 64]),
            Some(166),
            None,
        ),
        case(
            "m06",
            page(
                10,
                &sep("Red", "/DeviceRGB", "1 1 1", "0 0 1"),
                &format!("/CS0 cs 1 scn {RECT}"),
            ),
            Some([0, 0, 255]),
            Some(70),
            None,
        ),
        case(
            "m07",
            page(
                10,
                &sep("All", "/DeviceGray", "1", "0.5"),
                &format!("/CS0 cs 0.25 scn {RECT}"),
            ),
            Some([191, 191, 191]),
            Some(191),
            None,
        ),
        case(
            "m08",
            page(
                10,
                &sep("Cyan", "/DeviceCMYK", "0 0 0 0", "0 1 0 0"),
                &format!("/CS0 cs 1 scn {RECT}"),
            ),
            Some([230, 0, 125]),
            Some(118),
            None,
        ),
        case(
            "m09",
            page(
                10,
                &sep("None", "/DeviceGray", "1", "0"),
                &format!("0 1 0 rg {RECT} /CS0 cs 1 scn {RECT}"),
            ),
            Some([0, 255, 0]),
            Some(220),
            None,
        ),
        case("m10", m10, Some([255, 127, 127]), Some(192), None),
        case(
            "m11",
            page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}")),
            None,
            None,
            Some([255, 0, 0, 128]),
        ),
        case(
            "m12",
            m12,
            Some([245, 161, 128]),
            Some(182),
            Some([229, 40, 19, 128]),
        ),
        case(
            "m14",
            page(10, GS_HALF, &format!("1 0 0 0 k {RECT}")),
            Some([0, 158, 227]),
            None,
            None,
        ),
        case(
            "m15a",
            page(10, GS_HALF, &format!("0.07 0.93 0.51 0.33 k {RECT}")),
            Some([165, 31, 63]),
            None,
            None,
        ),
        case(
            "m15b",
            fill("0.07 0.93 0.51 0.33 k"),
            Some([165, 31, 63]),
            None,
            None,
        ),
        case(
            "m16",
            page(10, OP_ON, &op16),
            Some([230, 0, 125]),
            Some(118),
            None,
        ),
        case(
            "m17",
            page(10, "", ""),
            Some([255, 255, 255]),
            None,
            Some([255, 255, 255, 0]),
        ),
        case(
            "m19",
            in_group("/DeviceRGB", "", &format!("1 0 0 0 k {RECT}")),
            Some([0, 158, 227]),
            None,
            None,
        ),
    ];
    for (name, space, rgb) in [
        ("m20rgb", "/DeviceRGB", [165, 31, 63]),
        ("m20cmyk", "/DeviceCMYK", [165, 32, 63]),
        ("m20gray", "/DeviceGray", [88, 88, 88]),
    ] {
        cases.push(case(
            name,
            in_group(space, "", &format!("0.07 0.93 0.51 0.33 k {RECT}")),
            Some(rgb),
            None,
            None,
        ));
    }
    for (name, space, rgb) in [
        ("m21cmyk", "/DeviceCMYK", [0, 158, 227]),
        ("m21gray", "/DeviceGray", [137, 137, 137]),
    ] {
        cases.push(case(
            name,
            in_group(space, "", &format!("1 0 0 0 k {RECT}")),
            Some(rgb),
            None,
            None,
        ));
    }
    // К4: движок рисует NChannel с `/Process` по компонентам — тона 1 0 равны М4.
    cases.push(case(
        "m22a",
        m22("1 0"),
        Some([0, 158, 227]),
        Some(137),
        None,
    ));
    // К4: тона 0 1 — краска `Spot` по записи `/Colorants` (запасное 0 1 0 0), 1 1 — обе
    // компоненты смешаны; числа движка — `measurements.md`, «Синтетика — движок и gs»
    // (gs — запасное целиком, 255 237 0 и 237).
    cases.push(case(
        "m22b",
        m22("0 1"),
        Some([230, 0, 125]),
        Some(118),
        None,
    ));
    cases.push(case(
        "m22c",
        m22("1 1"),
        Some([47, 37, 131]),
        Some(51),
        None,
    ));
    // Группа страницы шире или уже устройства (шаг 2 п. 2: 1 → 3, 3 → 1, 4 → 1), `ca`
    // 0,5; числа gs 10.08.0 — замер ревьюера, `review.md`, «Ревью диффа П1», п. 3.
    let cmyk = format!("/G0 gs 0.07 0.93 0.51 0.33 k {RECT}");
    for (name, space, content, rgb, gray) in [
        (
            "pg_gray_rg",
            "/DeviceGray",
            format!("/G0 gs 1 0 0 rg {RECT}"),
            [192, 192, 192],
            192,
        ),
        (
            "pg_gray_k",
            "/DeviceGray",
            cmyk.clone(),
            [171, 171, 171],
            171,
        ),
        ("pg_rgb_k", "/DeviceRGB", cmyk, [210, 143, 159], 162),
    ] {
        let mut pdf = page(10, GS_HALF, &content);
        pdf.page
            .push_str(&format!(" /Group << /S /Transparency /CS {space} >>"));
        cases.push(case(name, pdf, Some(rgb), Some(gray), None));
    }
    for (name, tones) in [
        ("m23a", "1 0 0 0"),
        ("m23b", "1 0 0 1"),
        ("m23c", "0.5 0.5 0.5 0"),
    ] {
        cases.push(case(name, m23(tones), Some([0, 0, 255]), Some(70), None));
    }
    // К5: оверпринт в CMYK-группе на `Gray` не исполняется — 118, как без `/OP`.
    cases.push(case(
        "m24op",
        in_group("/DeviceCMYK", OP_ON, &op16),
        Some([230, 0, 125]),
        Some(118),
        Some([230, 0, 125, 255]),
    ));
    cases.push(case(
        "m24",
        in_group(
            "/DeviceCMYK",
            "",
            &format!("1 0 0 0 k {RECT} 0 1 0 0 k {RECT}"),
        ),
        Some([230, 0, 125]),
        Some(118),
        None,
    ));
    cases
}

/// М25 (`/DefaultRGB` и `/DefaultGray` через CIE): 146 ± 1 на всех каналах; без
/// `/Default*` — 127.
fn m25() -> Vec<(&'static str, Pdf, u8, u8)> {
    let rect = "0 0 72 72 re f";
    vec![
        (
            "m25rgb",
            page(
                72,
                &format!("/ColorSpace << {CAL_RGB} >>"),
                &format!("0.5 0.5 0.5 rg {rect}"),
            ),
            146,
            1,
        ),
        (
            "m25gray",
            page(
                72,
                &format!("/ColorSpace << {CAL_GRAY} >>"),
                &format!("0.5 g {rect}"),
            ),
            146,
            1,
        ),
        (
            "m25none",
            page(72, "", &format!("0.5 0.5 0.5 rg {rect}")),
            127,
            0,
        ),
    ]
}

/// К1: синтетика — значения движка равны ожиданиям побайтно на `Rgb`, `Gray`, `Rgb` +
/// `alpha`.
#[test]
fn synthetic_matches_gs() {
    let mut bad = Vec::new();
    for c in synthetic() {
        let bytes = c.pdf.bytes();
        let checks: [(Col, Option<Vec<u8>>); 3] = [
            (Col::Rgb, c.rgb.map(|v| v.to_vec())),
            (Col::Gray, c.gray.map(|v| vec![v])),
            (Col::Alpha, c.alpha.map(|v| v.to_vec())),
        ];
        for (col, want) in checks {
            let Some(want) = want else { continue };
            // Compared with gs: explicit `bpc: true` (S1-50 landing 1, "Infrastructure" (b)).
            let mut gs = options(col, None);
            gs.bpc = true;
            let plates = render(&bytes, &gs).unwrap_or_else(|e| panic!("{col:?}: {e}"));
            let got = center(&plates);
            if got != want {
                bad.push(format!("{} {col:?}: {got:?}, gs {want:?}", c.name));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn default_spaces_by_cie() {
    let mut bad = Vec::new();
    for (name, pdf, want, tolerance) in m25() {
        for col in [Col::Rgb, Col::Gray] {
            let got = match render(&pdf.bytes(), &options(col, None)) {
                Ok(plates) => center(&plates),
                Err(e) => {
                    bad.push(format!("{name} {col:?}: {e}"));
                    continue;
                }
            };
            if got.iter().any(|&v| v.abs_diff(want) > tolerance) {
                bad.push(format!("{name} {col:?}: {got:?}, gs {want} ± {tolerance}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Матричный RGB: первичные цвета и белая точка `sRGB.icc`, кривые — гамма 1,8 (`curv` с
/// одним значением u8Fixed8 461/256); Profile ID обнулён.
fn gamma18_rgb() -> Vec<u8> {
    let mut p = SRGB.to_vec();
    // Тег — с границы 4 байт (ICC.1 §7.3.1).
    p.resize(p.len().next_multiple_of(4), 0);
    let at = p.len();
    p.extend(b"curv\0\0\0\0");
    p.extend(1u32.to_be_bytes());
    p.extend(461u16.to_be_bytes());
    p.extend([0u8; 2]);
    let count = u32::from_be_bytes(p[128..132].try_into().unwrap()) as usize;
    for i in 0..count {
        let entry = 132 + 12 * i;
        if [b"rTRC", b"gTRC", b"bTRC"].contains(&&p[entry..entry + 4].try_into().unwrap()) {
            p[entry + 4..entry + 8].copy_from_slice(&(at as u32).to_be_bytes());
            p[entry + 8..entry + 12].copy_from_slice(&14u32.to_be_bytes());
        }
    }
    let size = p.len() as u32;
    p[0..4].copy_from_slice(&size.to_be_bytes());
    p[84..100].fill(0);
    p
}

/// Свой тест М10: группа страницы ICCBased RGB с гаммой 1,8 — смешение в пространстве
/// группы, затем перевод 3 → 3 в sRGB: (1, 0,5, 0,5) группы — R ≥ 254, G и B в [140, 152]
/// (расчёт ≈ 146). Без перевода — М10 (255, 127, 127).
#[test]
fn icc_page_group_converts_three_to_three() {
    let profile = gamma18_rgb();
    let mut pdf = page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}"));
    pdf.page
        .push_str(" /Group << /S /Transparency /CS [/ICCBased 5 0 R] >>");
    pdf.objects = vec![stream("/N 3", &profile)];
    let got = pixel(&pdf.bytes(), Col::Rgb);
    assert!(
        got[0] >= 254 && (140..=152).contains(&got[1]) && (140..=152).contains(&got[2]),
        "{got:?}"
    );
}

/// Откат «DeviceRGB на `Rgb` идёт связью»: профиль устройства — матричный RGB с гаммой
/// 1,8; DeviceRGB без перевода — `0.5 0.5 0.5 rg` даёт 127.
#[test]
fn device_rgb_without_link() {
    let profile = gamma18_rgb();
    let pdf = fill("0.5 0.5 0.5 rg").bytes();
    let plates = render(&pdf, &options(Col::Rgb, Some(&profile))).expect("рендер");
    assert_eq!(center(&plates), [127, 127, 127]);
}

/// DeviceN из одних `None` ничего не рисует (§8.6.6.5), запасное не берётся.
#[test]
fn devicen_of_none_paints_nothing() {
    let mut pdf = page(
        10,
        "/ColorSpace << /CS0 [/DeviceN [/None /None] /DeviceRGB 5 0 R] >>",
        &format!("0 1 0 rg {RECT} /CS0 cs 1 1 scn {RECT}"),
    );
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{pop pop 1 0 0}",
    )];
    let bytes = pdf.bytes();
    assert_eq!(pixel(&bytes, Col::Rgb), [0, 255, 0]);
    assert_eq!(pixel(&bytes, Col::Gray), [220]);
}

/// Множество закрашенного: пиксели, где хоть одна плоскость не белая (`Rgb`, `Gray`) или
/// не пустая (`Cmyk`).
fn painted(plates: &Plates, additive: bool) -> Vec<bool> {
    let n = (plates.width * plates.height) as usize;
    let blank = if additive { 255 } else { 0 };
    (0..n)
        .map(|i| {
            plates.planes.iter().any(|plane| match &plane.samples {
                Samples::U8(v) => v[i] != blank,
                Samples::U16(v) => (v[i] >> 8) as u8 != blank,
            })
        })
        .collect()
}

/// Шесть строк текста TrueType (`pdfetest-sans.ttf`) 5,5…13,7 pt с дробными началами на
/// странице 240 × 112 pt; `pre` — содержимое до текста, `resources` — ресурсы сверх шрифта.
/// Справа внизу (x 120…240, y 0…20) текста нет.
fn text_page(pre: &str, resources: &str) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures/pdfetest-sans.ttf");
    let font = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut text = String::new();
    for (k, size) in [5.5, 7.0, 8.3, 9.5, 11.0, 13.7].iter().enumerate() {
        text.push_str(&format!(
            "BT /F1 {size} Tf {} {} Td (Hamburgefonstiv QqWw 0123456789) Tj ET ",
            3.0 + 0.37 * k as f64,
            8.0 + 17.0 * k as f64
        ));
    }
    let mut pdf = Pdf::new("0 0 240 112", &format!("{pre}0 g {text}"));
    let widths = vec!["600"; 95].join(" ");
    pdf.resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans \
         /FirstChar 32 /LastChar 126 /Widths [{widths}] /FontDescriptor 6 0 R >> >> {resources}"
    );
    pdf.objects = vec![
        stream(&format!("/Length1 {}", font.len()), &font),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
           /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
    ];
    pdf.bytes()
}

/// Н1 шага 4 (`measurements.md`): на странице без прозрачности gs компоновщик не включает,
/// и глиф TrueType ставится битмапом, как на CMYK; правило Т1 (контур с заливкой «центр»)
/// — только где компоновщик включил бы gs. Отношение: покрытие текста на `Rgb` и `Gray`
/// равно покрытию на `Cmyk`.
#[test]
fn text_without_transparency_as_on_cmyk() {
    let bytes = text_page("", "");
    let cmyk = render(&bytes, &Options::new(72)).expect("рендер Cmyk");
    let want = painted(&cmyk, false);
    assert!(
        want.iter().filter(|&&p| p).count() > 1000,
        "текст нарисован"
    );
    for col in [Col::Rgb, Col::Gray] {
        let plates = render(&bytes, &options(col, None)).expect("рендер");
        let got = painted(&plates, true);
        let differ = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{col:?}: покрытие текста не как на Cmyk");
    }
}

/// S1-71 П2а, решение координатора (вариант (А), R10 `docs/FACTS.md`): на `Rgb` и `Gray`
/// глиф всегда битмапом, как без компоновщика, — как gs на `png16m` и `pnggray`; на `Cmyk`
/// под компоновщиком — правило Т1 (контур с заливкой «центр»), как `tiffsep`. Отношение
/// (синтетика `method/glyph_synth.py`, варианты 1 и 2): страница с квадратом `/ca 0.5` вне
/// текста против той же страницы с непрозрачным квадратом — покрытие на `Rgb` и `Gray`
/// равно, на `Cmyk` нет (страница включает компоновщик).
#[test]
fn text_with_transparency_as_without_on_device() {
    let square = "1 0 0 0 k 150 1 80 18 re f Q ";
    let opaque = text_page(&format!("q {square}"), "");
    let transparent = text_page(
        &format!("q /T gs {square}"),
        "/ExtGState << /T << /ca 0.5 >> >>",
    );
    let cmyk = |bytes: &[u8]| {
        painted(
            &render(bytes, &Options::new(72)).expect("рендер Cmyk"),
            false,
        )
    };
    let cmyk_differ = cmyk(&opaque)
        .iter()
        .zip(&cmyk(&transparent))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        cmyk_differ > 0,
        "Cmyk: правило Т1 под компоновщиком не сработало"
    );
    for col in [Col::Rgb, Col::Gray] {
        let got =
            |bytes: &[u8]| painted(&render(bytes, &options(col, None)).expect("рендер"), true);
        let want = got(&opaque);
        assert!(
            want.iter().filter(|&&p| p).count() > 1000,
            "текст нарисован"
        );
        let differ = got(&transparent)
            .iter()
            .zip(&want)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            differ, 0,
            "{col:?}: покрытие текста зависит от прозрачности на странице"
        );
    }
}

/// Н1-остаток шага 4 (`measurements.md`): на странице без прозрачности обводка с `/OP true`
/// в DeviceCMYK — без признака «прозрачная покраска» компоновщика gs: gs компоновщик не
/// включает, и тонкая линия растрируется, как на CMYK. Отношение: покрытие тонких линий с
/// началом внутри пикселя на `Rgb` и `Gray` равно покрытию на `Cmyk`.
#[test]
fn overprint_stroke_without_transparency_as_on_cmyk() {
    let mut lines = String::new();
    for k in 0..12 {
        let (x, y) = (2.0 + 0.94 + 0.07 * k as f64, 3.5 + 5.0 * k as f64);
        lines.push_str(&format!("{x} {y} m {} {y} l S ", x + 37.3));
    }
    let mut pdf = Pdf::new("0 0 48 64", &format!("0.2 w /G gs 0 0 0 1 K {lines}"));
    pdf.resources = "/ExtGState << /G << /Type /ExtGState /OP true /SA true >> >>".into();
    let bytes = pdf.bytes();
    let cmyk = render(&bytes, &Options::new(72)).expect("рендер Cmyk");
    let want = painted(&cmyk, false);
    assert!(
        want.iter().filter(|&&p| p).count() > 400,
        "линии нарисованы"
    );
    for col in [Col::Rgb, Col::Gray] {
        let plates = render(&bytes, &options(col, None)).expect("рендер");
        let got = painted(&plates, true);
        let differ = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{col:?}: покрытие линий с OP не как на Cmyk");
    }
}

/// S1-71 П2а (замер `measurements.md`, «Шаг 3 — исполнение решения»): на странице, где gs
/// включает компоновщик (квадрат `/ca 0.5` вне линий), `png16m` и `pnggray` растрируют
/// обводку с `/OP true` как без него, а с `/CA 0.5` — с признаком «прозрачная покраска»,
/// как `tiffsep`. Отношения: покрытие тонких линий на `Rgb` и `Gray` с `/OP` равно покрытию
/// без него, с `/CA` — покрытию на `Cmyk`; на `Cmyk` `/OP` покрытие меняет.
#[test]
fn overprint_stroke_with_transparency_on_device() {
    let lines_page = |gs: &str| {
        let mut lines = String::new();
        for k in 0..12 {
            let (x, y) = (2.0 + 0.94 + 0.07 * k as f64, 3.5 + 5.0 * k as f64);
            lines.push_str(&format!("{x} {y} m {} {y} l S ", x + 37.3));
        }
        let mut pdf = Pdf::new(
            "0 0 48 64",
            &format!("q /T gs 1 0 0 0 k 43 0 4 64 re f Q 0.2 w /{gs} gs 0 0 0 1 K {lines}"),
        );
        pdf.resources = "/ExtGState << /T << /ca 0.5 >> /N << /SA true >> \
             /O << /OP true /SA true >> /C << /CA 0.5 /SA true >> >>"
            .into();
        pdf.bytes()
    };
    let (plain, op, ca) = (lines_page("N"), lines_page("O"), lines_page("C"));
    let differ = |a: &[bool], b: &[bool]| a.iter().zip(b).filter(|(x, y)| x != y).count();
    let cmyk = |bytes: &[u8]| {
        painted(
            &render(bytes, &Options::new(72)).expect("рендер Cmyk"),
            false,
        )
    };
    assert!(
        differ(&cmyk(&op), &cmyk(&plain)) > 0,
        "Cmyk: /OP не дал признака"
    );
    for col in [Col::Rgb, Col::Gray] {
        let device =
            |bytes: &[u8]| painted(&render(bytes, &options(col, None)).expect("рендер"), true);
        let want = device(&plain);
        assert!(
            want.iter().filter(|&&p| p).count() > 400,
            "линии нарисованы"
        );
        assert_eq!(
            differ(&device(&op), &want),
            0,
            "{col:?}: /OP меняет покрытие линий"
        );
        assert_eq!(
            differ(&device(&ca), &cmyk(&ca)),
            0,
            "{col:?}: покрытие линий с /CA не как на Cmyk"
        );
    }
}

/// S1-71 П2а, ревью диффа (замер ревьюера, `review.md`, «Ревью диффа П2а», п. 1): заливка
/// с `/op true /OP true /OPM 1` у gs `png16m` и `pnggray` растрируется как без оверпринта —
/// на странице с прозрачностью (квадрат `/ca 0.5` вне треугольников) и без неё; `tiffsep` —
/// по-другому. Отношения: покрытие треугольников с дробными вершинами на `Rgb` и `Gray` с `/op`
/// равно покрытию без него на обеих страницах; на `Cmyk` со страницей с прозрачностью `/op`
/// покрытие меняет.
#[test]
fn overprint_fill_on_device() {
    let triangles_page = |transparent: bool, gs: &str| {
        let mut triangles = String::new();
        for k in 0..60 {
            let (x, y) = (
                1.3 + 7.1 * (k % 6) as f64 + 0.03 * k as f64,
                1.7 + 6.2 * (k / 6) as f64,
            );
            triangles.push_str(&format!(
                "{x} {y} m {} {} l {} {} l h f ",
                x + 5.37,
                y + 0.41,
                x + 1.93,
                y + 4.66
            ));
        }
        let square = if transparent {
            "q /T gs 1 0 0 0 k 50 0 4 70 re f Q "
        } else {
            ""
        };
        let mut pdf = Pdf::new(
            "0 0 56 70",
            &format!("{square}/{gs} gs 0 0 0 0.5 k {triangles}"),
        );
        pdf.resources = "/ExtGState << /T << /ca 0.5 >> /N << /SA true >> \
             /O << /op true /OP true /OPM 1 >> >>"
            .into();
        pdf.bytes()
    };
    let differ = |a: &[bool], b: &[bool]| a.iter().zip(b).filter(|(x, y)| x != y).count();
    let cmyk = |bytes: &[u8]| {
        painted(
            &render(bytes, &Options::new(72)).expect("рендер Cmyk"),
            false,
        )
    };
    assert!(
        differ(
            &cmyk(&triangles_page(true, "O")),
            &cmyk(&triangles_page(true, "N"))
        ) > 0,
        "Cmyk: /op не дал признака"
    );
    for transparent in [true, false] {
        let (plain, op) = (
            triangles_page(transparent, "N"),
            triangles_page(transparent, "O"),
        );
        for col in [Col::Rgb, Col::Gray] {
            let device =
                |bytes: &[u8]| painted(&render(bytes, &options(col, None)).expect("рендер"), true);
            let want = device(&plain);
            assert!(
                want.iter().filter(|&&p| p).count() > 400,
                "треугольники нарисованы"
            );
            assert_eq!(
                differ(&device(&op), &want),
                0,
                "{col:?}, прозрачность {transparent}: /op меняет покрытие заливки"
            );
        }
    }
}

/// S1-71 П2б, шаг 1 (замер `measurements.md`, «П2б — шаг 1», `docs/FACTS.md` R12): глиф с
/// `/BM /Darken` и `/OP true /op true /OPM 1` поверх плашки gs `png16m` и `pnggray`
/// растрирует так же, как без флагов оверпринта (`Tr` 0, 2, 6), `tiffsep` — по-другому.
/// Отношение: на `Rgb` и `Gray` страница текста `Tr` 2 с флагами побайтно равна странице без
/// них.
#[test]
fn overprint_glyph_with_blend_on_device() {
    // Строки 5…12,5 pt с дробными началами поверх строк `text_page`: больше краёв глифа.
    let mut rows = String::new();
    for k in 0..16 {
        let size = 5.0 + 0.5 * f64::from(k);
        rows.push_str(&format!(
            "BT /F1 {size} Tf {} {} Td (aeocsgmnuv aeocsgmnuv aeocsg) Tj ET ",
            1.0 + 0.13 * f64::from(k),
            2.37 + 6.9 * f64::from(k)
        ));
    }
    let text = |g: &str| {
        text_page(
            &format!("/CS0 cs 0.7 scn 0 0 240 112 re f /G gs 0.6 0.5 0.4 0.8 K 0.3 w 2 Tr {rows}"),
            &format!(
                "{} /ExtGState << /G << {g} >> >>",
                sep("Spot1", "/DeviceCMYK", "0 0 0 0", "0 1 0 0")
            ),
        )
    };
    let plain = text("/BM /Darken");
    let op = text("/BM /Darken /OP true /op true /OPM 1");
    // Guard (S1-71 P2b diff review, finding 4): on `Cmyk` the flags change the page, so the
    // page still goes through the flagged paint path the device check below relies on.
    let planes = |bytes: &[u8], o: &Options| {
        render(bytes, o)
            .expect("render")
            .planes
            .iter()
            .map(|plane| match &plane.samples {
                Samples::U8(v) => v.clone(),
                Samples::U16(v) => v.iter().map(|&s| (s >> 8) as u8).collect(),
            })
            .collect::<Vec<_>>()
    };
    let cmyk = Options::new(72);
    assert_ne!(
        planes(&plain, &cmyk),
        planes(&op, &cmyk),
        "Cmyk: /op, /OP change the page"
    );
    for col in [Col::Rgb, Col::Gray] {
        let samples = |bytes: &[u8]| planes(bytes, &options(col, None));
        let want = samples(&plain);
        let painted = want[0].iter().filter(|&&s| s < 100).count();
        assert!(painted > 1000, "{col:?}: текст нарисован ({painted})");
        let got = samples(&op);
        let differ = (0..want[0].len())
            .filter(|&i| want.iter().zip(&got).any(|(a, b)| a[i] != b[i]))
            .count();
        assert_eq!(differ, 0, "{col:?}: /op, /OP меняют глиф с Darken");
    }
}

/// S1-73 П2, step 2 (T4): on `Rgb` and `Gray` the compositor is on for every page, and a
/// stroke by a shading pattern is drawn there as an object, like a solid colour (until П2 it
/// was refused before the pass, brief S1-71 step 3 item 2). Relation (T1, a pattern covers
/// what a solid colour would): on each device the painted set of the shaded stroke equals
/// the painted set of its solid twin, and both equal the set on `Cmyk`, which draws the
/// stroke without the compositor.
#[test]
fn stroke_shading_pattern_draws_on_device() {
    let pattern = "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 \
                   /ColorSpace /DeviceRGB /Coords [0 0 10 0] /Function << /FunctionType 2 \
                   /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>";
    let line = "2 w 1 5 m 9 5 l S";
    let shaded = page(10, pattern, &format!("/Pattern CS /P0 SCN {line}")).bytes();
    let solid = page(10, "", &format!("1 0 0 RG {line}")).bytes();
    let cmyk = render(&shaded, &Options::new(72)).unwrap_or_else(|e| panic!("Cmyk: {e}"));
    let want = painted(&cmyk, false);
    assert!(want.iter().any(|&p| p), "the stroke is drawn on Cmyk");
    for col in [Col::Rgb, Col::Gray] {
        let o = options(col, None);
        let got = render(&shaded, &o).unwrap_or_else(|e| panic!("{col:?}, shading: {e}"));
        let twin = render(&solid, &o).unwrap_or_else(|e| panic!("{col:?}, solid: {e}"));
        let got = painted(&got, true);
        assert_eq!(
            got,
            painted(&twin, true),
            "{col:?}: not the solid twin's set"
        );
        assert_eq!(got, want, "{col:?}: not the set on Cmyk");
    }
}

/// Н2 шага 4 (`measurements.md`): буфер группы страницы `/CS /DeviceRGB` на `Gray` —
/// три канала, шейдинг и изображение пишут их все (gs `pnggray`: 209 с группой и без
/// неё). Отношение: с группой — как без неё.
#[test]
fn page_group_wider_than_device() {
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 0] \
                   /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
                   /C0 [0.968627 0.756863 0.909804] /C1 [0.968627 0.756863 0.909804] /N 1 >> >>";
    let image = "q 10 0 0 10 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID f7c1e8> EI Q";
    for (name, resources, content) in [
        (
            "шейдинг",
            format!("/Shading << /Sh0 {shading} >>"),
            "/Sh0 sh",
        ),
        ("изображение", String::new(), image),
    ] {
        let plain = page(10, &resources, content);
        let mut grouped = page(10, &resources, content);
        grouped
            .page
            .push_str(" /Group << /S /Transparency /CS /DeviceRGB >>");
        let a = pixel(&plain.bytes(), Col::Gray);
        let b = pixel(&grouped.bytes(), Col::Gray);
        assert!(a[0] < 250, "{name}: нарисовано ({a:?})");
        assert!(
            a[0].abs_diff(b[0]) <= 1,
            "{name}: с группой {b:?}, без неё {a:?}"
        );
    }
}

/// Плоскости выхода: `Red`, `Green`, `Blue` (+ `Alpha`) или `Gray`; без эквивалентов,
/// ёмкости и свободных мест.
#[test]
fn device_planes() {
    let bytes = fill("0 1 0 rg").bytes();
    for (col, names) in [
        (Col::Rgb, &["Red", "Green", "Blue"][..]),
        (Col::Alpha, &["Red", "Green", "Blue", "Alpha"][..]),
        (Col::Gray, &["Gray"][..]),
    ] {
        let plates = render(&bytes, &options(col, None)).expect("рендер");
        let got: Vec<&[u8]> = plates.planes.iter().map(|p| p.name.as_bytes()).collect();
        let want: Vec<&[u8]> = names.iter().map(|n| n.as_bytes()).collect();
        assert_eq!(got, want, "{col:?}");
        assert!(plates.planes.iter().all(|p| p.equivalent.is_none()));
        assert_eq!((plates.capacity, plates.free), (0, 0));
        assert!(plates.shared.is_none());
    }
}

/// К4: несовместимые опции — `Err` с кодом `render.options`, не паника.
#[test]
fn options_errors() {
    let bytes = fill("0 1 0 rg").bytes();
    let mut cases = Vec::new();
    let mut o = options(Col::Gray, None);
    o.alpha = true;
    cases.push(("alpha при Gray", o));
    let mut o = Options::new(72);
    o.alpha = true;
    cases.push(("alpha при Cmyk", o));
    let mut o = options(Col::Rgb, None);
    o.bits = Bits::Sixteen;
    cases.push(("16 бит при Rgb", o));
    let mut o = options(Col::Gray, None);
    o.bits = Bits::Sixteen;
    cases.push(("16 бит при Gray", o));
    let mut o = Options::new(72);
    o.process = Process::Rgb;
    cases.push(("Rgb с выводом CMYK", o));
    cases.push(("Gray с выводом sRGB", options(Col::Gray, Some(SRGB))));
    cases.push(("Rgb с выводом sGrey", options(Col::Rgb, Some(GREY))));
    for (what, o) in cases {
        match render(&bytes, &o) {
            Err(e) => assert_eq!(e.code(), "render.options", "{what}: {e}"),
            Ok(_) => panic!("{what}: рендер без ошибки"),
        }
    }
    // `Cmyk` с выводом не CMYK — прежний отказ (S1-15, Р13).
    let mut o = options(Col::Rgb, None);
    o.process = Process::Cmyk;
    let code = render(&bytes, &o).err().map(|e| e.code());
    assert_eq!(code, Some("pdf.unsupported"));
}

/// К5: 70 Separation на `Rgb` — без отказа `spots`; цвет — через запасные (каждая
/// краска — своё запасное DeviceRGB, последняя закрывает страницу).
#[test]
fn many_separations_go_by_alternates() {
    let mut spaces = String::new();
    let mut content = String::new();
    for i in 0..70 {
        spaces.push_str(&format!(
            "/S{i} [/Separation /Ink{i} /DeviceRGB << /FunctionType 2 /Domain [0 1] \
             /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] "
        ));
        content.push_str(&format!("/S{i} cs 1 scn {RECT} "));
    }
    let pdf = page(10, &format!("/ColorSpace << {spaces} >>"), &content).bytes();
    for col in [Col::Rgb, Col::Gray] {
        let plates = render(&pdf, &options(col, None)).unwrap_or_else(|e| panic!("{col:?}: {e}"));
        let want: &[u8] = if col == Col::Rgb { &[0, 0, 255] } else { &[70] };
        assert_eq!(center(&plates), want, "{col:?}");
    }
}

/// Отсчёты плоскостей одной строкой: проходы `render_rows` — подряд.
fn joined(parts: &[Plates]) -> Vec<Vec<u8>> {
    let n = parts.first().map_or(0, |p| p.planes.len());
    (0..n)
        .map(|i| {
            parts
                .iter()
                .flat_map(|p| match &p.planes[i].samples {
                    Samples::U8(v) => v.clone(),
                    Samples::U16(v) => v.iter().map(|&x| (x >> 8) as u8).collect(),
                })
                .collect()
        })
        .collect()
}

/// К6: входы `robust.rs` (`tests/common/robust.rs`, те же зёрна, начало их
/// последовательностей) на `Rgb` и `Gray` — `Ok` или `Err`, не паника. Входы
/// `transparency_bombs.rs` — там же при `PDFE_BOMBS_DEVICES=1` (release, `--ignored`).
///
/// Count (S1-81-P5, step 4): the seeds are fixed, so every run feeds the same inputs and a
/// repeat after the first green run catches nothing new; a debug run takes the first 100 of
/// each of the 3 sequences (per byte file for the second), a release run all 1 000. The
/// share of `Ok` renders asserted stays the one of the full run: more than 1 in 7.
#[test]
fn robust_inputs_on_device() {
    use common::robust::*;
    fn exercise(bytes: &[u8], options: &Options, ok: &mut usize) {
        let Ok(doc) = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(bytes.to_vec()),
            &ifpdf_model::Limits::default(),
        ) else {
            return;
        };
        let Some(Ok(page)) = doc.page(1) else {
            return;
        };
        match ifpdf_render::render(&doc, &page, options) {
            Ok(_) => *ok += 1,
            Err(e) => assert_ne!(e.code(), "render.options", "{e}"),
        }
    }
    let count = if cfg!(debug_assertions) { 100 } else { 1_000 };
    let total = count * (2 + BYTE_FILES.len());
    for process in [Process::Rgb, Process::Gray] {
        let mut ok = 0;
        let mut rng = common::Lcg(0x5114_a6a6);
        for k in 0..count {
            let mut content = String::new();
            for _ in 0..10 {
                content.push_str("q ");
                content.push_str(&random_path(&mut rng));
                content.push_str("Q ");
            }
            let mut base = common::gs_options(if k % 2 == 0 { 72 } else { 150 });
            base.draft = k % 4 == 3;
            let bytes = Pdf::new("0 0 20 20", &content).bytes();
            exercise(&bytes, &common::robust::on_device(&base, process), &mut ok);
        }
        let mut rng = common::Lcg(0x5114_b17e);
        let options = on_device(&common::gs_options(72), process);
        for content in BYTE_FILES {
            let mut pdf = Pdf::new("0 0 100 100", content);
            pdf.resources = BYTE_RESOURCES.into();
            for _ in 0..count {
                let mut mutated = pdf.clone();
                let at = rng.below(mutated.content.len() as u64) as usize;
                mutated.content[at] = REPLACEMENTS[rng.below(6) as usize];
                exercise(&mutated.bytes(), &options, &mut ok);
            }
        }
        let mut rng = common::Lcg(0x5115_a6c5);
        for k in 0..count {
            let mut objects = Vec::new();
            let mut spaces = String::new();
            let mut content = String::new();
            for i in 0..4 {
                let (space, n) = random_space(&mut rng, &mut objects, 0);
                spaces.push_str(&format!("/X{i} {space} "));
                let count = if rng.below(6) == 0 {
                    rng.below(10) as usize
                } else {
                    n
                };
                let tones: Vec<String> = (0..count).map(|_| tone_of(&mut rng)).collect();
                if rng.below(4) == 0 {
                    content.push_str("/OP gs ");
                }
                if rng.below(6) == 0 {
                    content.push_str(["/Perceptual ri ", "/Saturation ri "][rng.below(2) as usize]);
                }
                let op = ["scn", "sc"][rng.below(2) as usize];
                content.push_str(&format!(
                    "/X{i} cs {} {op} {} 0 5 5 re f ",
                    tones.join(" "),
                    5 * i
                ));
            }
            let mut pdf = Pdf::new("0 0 20 20", &content);
            pdf.resources = format!(
                "/ColorSpace << {spaces}>> /ExtGState << /OP << /OP true /op true /OPM 1 >> >>"
            );
            pdf.objects = objects;
            let mut base = common::gs_options(72);
            base.draft = k % 4 == 3;
            exercise(&pdf.bytes(), &on_device(&base, process), &mut ok);
        }
        eprintln!("К6 {process:?}: Ok {ok} из {total}");
        assert!(ok > total / 7, "{process:?}: Ok {ok} из {total}");
    }
}

/// К3: одни байты при `Rgb` и `Gray` — М10 и М12 на странице 600 × 600 pt: два прогона,
/// 1 и 4 потока, `render` и `render_rows` с `pass_rows` 2.
#[test]
fn same_bytes_across_threads_and_passes() {
    let big = |group: bool| {
        let mut pdf = page(600, GS_HALF, "/G0 gs 1 0 0 rg 0 0 600 600 re f");
        if group {
            pdf.page
                .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        }
        pdf.bytes()
    };
    for bytes in [big(false), big(true)] {
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        for col in [Col::Rgb, Col::Alpha, Col::Gray] {
            let mut outs = Vec::new();
            for threads in [1, 4, 1, 4] {
                let mut o = options(col, None);
                o.threads = threads;
                let whole = ifpdf_render::render(&doc, &page, &o)
                    .expect("render")
                    .plates;
                outs.push(joined(&[whole]));
                o.pass_rows = 2;
                let mut parts = Vec::new();
                ifpdf_render::render_rows(&doc, &page, &o, &mut |_, plates| {
                    parts.push(plates);
                    Ok(())
                })
                .expect("render_rows");
                outs.push(joined(&parts));
            }
            assert!(outs.windows(2).all(|w| w[0] == w[1]), "{col:?}");
        }
    }
}
