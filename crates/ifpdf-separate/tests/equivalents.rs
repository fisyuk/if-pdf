//! Эквиваленты плашек и композит с плашками (бриф S1-16, Р10, A5; шаг 4).
//!
//! - `refused_equivalent_refuses_the_page`, `unready_equivalent_refuses_the_page` — без
//!   gs: эквивалент, который не вычисляется (ошибка функции запасного; неготовый вид
//!   запасного), — отказ страницы без «черновика» (Р10, Р11); в «черновике» — пластины, у
//!   краски нет `Plane::equivalent`, композит — без неё, с предупреждением.
//! - `equivalents_and_composite_follow_gs` — на macOS с gs: `Plane::equivalent` плашек =
//!   числам `%%SeparationColor` `tiffsep` (рецепт с профилями `gsref.txt`), композит
//!   операции = `p1.tif` gs побайтно; пластины всех страниц равны эталону.
//!   Страницы: синтетика цвета S1-15 (`color.tsv`, «совпал», набор `gsref`) и случаи
//!   замеров шага 0 (`measurements.md` М1–М5: З1, З2, первая регистрация, запасные
//!   ICCBased, Lab, CalRGB, намерение, `All` до регистрации плашки). Случаи «по
//!   стандарту» (`Expect::StandardAs`, С1–С10 S1-15, решение 2026-11-29 «стандарт
//!   сильнее gs») — так же, но эталон gs снят с двойника: файла, который gs рисует по
//!   стандарту. Вне macOS — пропуск; `PDFE_GSREF_SKIP=1` — явный пропуск.

#[allow(dead_code)]
#[path = "../../ifpdf-render/tests/color/cases.rs"]
mod color_cases;
#[path = "../../ifpdf-color/tests/common/mod.rs"]
mod colorkit;
#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;
mod util;

use std::sync::Mutex;

use common::{Pdf, Set, Temp, cache, gs_ready, input, plates_hash, stream, to_gsref};
use ifpdf_plates::{Equivalent, Ink, TiffCompression, tiff_composite};
use ifpdf_render::{ColorKind, Error, Rendered, Samples, render};
use util::*;

const DPI: u32 = 72;

/// Тип 4 с делением на ноль: функция запасного не вычисляется (как случай `EqT`
/// `ifpdf-color`; gs молчит и пишет `0 0 0 0`, по брифу S1-15 — отказ).
fn broken() -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 div 0 0 0 }",
    )
}

fn render_page(pdf: &[u8], draft: bool) -> Result<Rendered, Error> {
    render_page_with(pdf, draft, &[])
}

/// [`render_page`]; `kinds` — виды S1-50 в наборе (правила gs: Ц1 серого, Ц2 Lab, Ц3 Cal).
fn render_page_with(pdf: &[u8], draft: bool, kinds: &[ColorKind]) -> Result<Rendered, Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = common::gs_options(DPI);
    options.draft = draft;
    // S1-50 Ц5а: имена (а) в наборе — средство пути запасного (`common::NAMES_MEANS`).
    options.unavailable = common::names_means();
    for &kind in kinds {
        options.color_gs = options.color_gs.with(kind);
    }
    render(&doc, &page, &options)
}

/// Страницы синтетики цвета, ушедшие из «совпал» по виду Ц1 (бриф S1-50, посадка 1,
/// «Наборы с эталонами gs»; те же строки, что `KIND_ROWS` набора
/// `ifpdf-render/tests/color.rs` на `tiffsep`, причины — там): по стандарту DeviceGray →
/// K = 1 − g без кривой и без намерения, ICCBased sGrey — своим профилем; gs — кривая K
/// по намерению и связь «первого события». Свои пластины ≠ gs, счёт Ц1 > 0; с видом Ц1 в
/// наборе пластины и эквиваленты = gs. Композит операции `separate` с gs не сверяется:
/// у API операции переключателя видов нет (бриф S1-50: в API — только `bpc`).
const GRAY_ROWS: &[&str] = &[
    "§10-G",
    "§10-G18",
    "КП-CG-Perceptual",
    "КП-CG-RelativeColorimetric",
    "КП-CG-Saturation",
    "КП-CG-AbsoluteColorimetric",
    "И-icc-gray",
    "И-icc-gray-ramp-RelativeColorimetric",
    "И-gray-icc-first",
    "И-gray-dev-first",
    "И-gray-alt-first",
    "И-gray-idx-icc",
    "И-gray-icc-abs",
    "И-gray-cs",
    "И-gray-cs-after",
    "И-gray-cs-other",
    "И-gray-cs-fill",
    "О-cache-intent",
];

/// Страницы, ушедшие из «совпал» по видам Ц2 и Ц3 (бриф S1-50, посадка 2; те же строки
/// `tiffsep`, что `KIND_ROWS` набора `ifpdf-render/tests/color.rs`, и страница замера М3):
/// страница, вид и причина. По стандарту пластины или эквиваленты ≠ gs, счёт каждого вида
/// строки > 0; с видами строки в наборе (и Ц1, если страница в [`GRAY_ROWS`]) пластины и
/// эквиваленты = gs; композит операции с gs не сверяется (как у [`GRAY_ROWS`]).
const LAB_CAL_ROWS: &[(&str, ColorKind, &str)] = &[
    // §10, семейство G: и CalGray (Ц1 — по `GRAY_ROWS`).
    ("§10-G", ColorKind::Cal, common::CAL_WHY),
    ("§10-R", ColorKind::LabWhite, common::LAB_WHITE_WHY),
    ("И-calrgb-0", ColorKind::Cal, common::CAL_WHY),
    ("И-calgray-0", ColorKind::Cal, common::CAL_WHY),
    ("И-calrgb-1", ColorKind::Cal, common::CAL_WHY),
    ("И-calgray-1", ColorKind::Cal, common::CAL_WHY),
    ("О-lab-OP0", ColorKind::LabWhite, common::LAB_WHITE_WHY),
    ("О-lab-OP1", ColorKind::LabWhite, common::LAB_WHITE_WHY),
    // Запасное CalRGB D65 γ 2,2 плашки `C0`: пластины = gs, эквивалент ≠.
    ("М3 icc lab calrgb", ColorKind::Cal, common::CAL_WHY),
    // S1-50 landing 8 (D:312): C12 in the set of this row — ISO 18619 at Saturation from PSO
    // leaves gs (the lcms black point compensation); the `tiffsep` row of `color.rs`.
    (
        "И-icc-pso-saturation",
        ColorKind::BpcIso,
        "C12: ISO 18619 black point compensation at Saturation",
    ),
];

/// Виды S1-50 строки `name`: Ц1 по [`GRAY_ROWS`], Ц2 и Ц3 по [`LAB_CAL_ROWS`].
fn kinds_of(name: &str) -> Vec<ColorKind> {
    let gray = GRAY_ROWS.contains(&name).then_some(ColorKind::Gray);
    gray.into_iter()
        .chain(
            LAB_CAL_ROWS
                .iter()
                .filter(|(case, ..)| *case == name)
                .map(|&(_, kind, _)| kind),
        )
        .collect()
}

/// Две плашки: `Good` с запасным DeviceCMYK рисуется напрямую, `Bad` с запасным `bad` —
/// `bad_ops` (рисование или одна регистрация `cs`).
fn two_spots(bad: &str, bad_ops: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new(
        "0 0 8 8",
        &format!("0.2 0 0 0 k 0 0 8 8 re f /G cs 1 scn 0 0 4 8 re f {bad_ops}"),
    );
    pdf.resources = format!(
        "/ColorSpace << /G [/Separation /Good /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
         /C0 [0 0 0 0] /C1 [0 0.5 0 0] /N 1 >>] /B [/Separation /Bad {bad}] >>"
    );
    pdf.objects = objects;
    pdf.bytes()
}

/// Без «черновика» — отказ страницы с видом `kind` задачи `task`, у операции — полный
/// текст `text`: причина и краска (ревью диффа шага 4, п. 1); в «черновике» —
/// `Plane::equivalent` только у `Bad` нет, композит операции = композиту пластин с
/// эквивалентом и предупреждение о `Bad`; `painted` — краска `Bad` на пластине есть.
fn check_refusal(pdf: &[u8], task: &str, kind: &str, painted: bool, text: &str) {
    match render_page(pdf, false) {
        Err(Error::NotReady(missing)) => assert!(
            missing
                .iter()
                .any(|m| m.task == task && m.kinds.iter().any(|k| k.contains(kind))),
            "{missing:?}"
        ),
        other => panic!("ждали NotReady «{task}», вышло {:?}", other.map(|_| "Ok")),
    }
    let engine = engine();
    let refused = run(
        &engine,
        sep::Options {
            dpi: DPI,
            bpc: true,
            ..Default::default()
        },
        pdf,
    );
    assert_eq!(error_code(&refused).as_deref(), Some("render.not_ready"));
    assert_eq!(error_text(&refused), text, "текст отказа");

    let rendered = render_page(pdf, true).expect("черновик");
    let planes = &rendered.plates.planes;
    let named: Vec<(&[u8], bool)> = planes
        .iter()
        .map(|p| (p.name.as_bytes(), p.equivalent.is_some()))
        .collect();
    assert_eq!(
        named,
        [
            (&b"Cyan"[..], true),
            (b"Magenta", true),
            (b"Yellow", true),
            (b"Black", true),
            (b"Good", true),
            (b"Bad", false)
        ]
    );
    let draft = run(
        &engine,
        sep::Options {
            dpi: DPI,
            draft: true,
            bpc: true,
            ..Default::default()
        },
        pdf,
    );
    assert_eq!(draft.outcome.status, Status::Warning);
    assert!(
        draft
            .outcome
            .messages
            .iter()
            .any(|m| m.code == "render.draft"
                && m.text
                    == "page 1: 'draft': ink Bad is not in the composite: its CMYK equivalent \
                    was not computed"),
        "{:?}",
        draft.outcome.messages
    );
    let inks: Vec<(Ink<'_>, Equivalent)> = planes
        .iter()
        .filter_map(|p| match (&p.samples, p.equivalent) {
            (Samples::U8(v), Some(e)) => Some((Ink::U8(v), Equivalent(e))),
            _ => None,
        })
        .collect();
    let (w, h) = (rendered.plates.width, rendered.plates.height);
    let want = tiff_composite(w, h, &inks, DPI, TiffCompression::Lzw, u64::MAX).unwrap();
    assert_eq!(output(&draft, "p1.tif").bytes, want);
    // Краска `Bad` на пластине есть (если рисовалась), в композит не вошла.
    let Samples::U8(bad) = &planes[5].samples else {
        unreachable!()
    };
    assert_eq!(bad.iter().any(|&v| v > 0), painted);
}

/// Ошибка функции запасного: жалоба «Илья: gs_repair» с видом «эквивалент: …».
#[test]
fn refused_equivalent_refuses_the_page() {
    let pdf = two_spots(
        "/DeviceCMYK 5 0 R",
        "/B cs 0.5 scn 2 2 4 4 re f",
        vec![broken()],
    );
    check_refusal(
        &pdf,
        "Ilya",
        "equivalent",
        true,
        "page 1: Ilya: gs_repair (equivalent: error evaluating the tint function: division by \
         0; colourant Bad: CMYK equivalent is not computed)",
    );
}

/// Неготовый вид запасного (CalRGB без девяти чисел `/Matrix`) у плашки, которую только
/// зарегистрировали (`cs` без рисования: пластина есть, З4): `R5+` с признаком Separation
/// — пространства первой регистрации. Рисование такой плашки — неготовое уже в проходе.
#[test]
fn unready_equivalent_refuses_the_page() {
    let pdf = two_spots(
        "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Matrix [1 0 0] >>] << /FunctionType 2 \
         /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>",
        "/B cs",
        Vec::new(),
    );
    check_refusal(
        &pdf,
        "R5+",
        "CalRGB",
        false,
        "page 1: R5+: separation (CalRGB: /Matrix is not made of nine numbers; colourant Bad: \
         CMYK equivalent is not computed)",
    );
    if let Err(Error::NotReady(missing)) = render_page(&pdf, false) {
        let r5 = missing.iter().find(|m| m.task == "R5+").unwrap();
        assert_eq!(
            r5.features.iter().map(|f| f.name()).collect::<Vec<_>>(),
            ["separation"]
        );
    }
}

// ---------- сверка с gs ----------

/// Страницы замеров шага 0: имя и PDF. Клетки 4 × 4 pt, профили — набор `gsref`.
fn measured_pages() -> Vec<(String, Vec<u8>)> {
    let cmyk =
        |c1: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1 >>");
    let rgb = |c1: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [{c1}] /N 1 >>");
    let cell = |k: usize| format!("{} 0 4 4 re f", 4 * k);
    let mut pages = Vec::new();
    let mut page = |name: &str, content: String, resources: String, objects: Vec<Vec<u8>>| {
        let mut pdf = Pdf::new("0 0 64 8", &content);
        pdf.resources = resources;
        pdf.objects = objects;
        pages.push((name.to_string(), pdf.bytes()));
    };
    // З1, З2: Separation с запасным DeviceCMYK и DeviceRGB.
    page(
        "З1-З2 separation",
        format!(
            "/A cs 1 scn {} /B cs 1 scn {} /R cs 1 scn {}",
            cell(0),
            cell(1),
            cell(2)
        ),
        format!(
            "/ColorSpace << /A [/Separation /S1 /DeviceCMYK {}] /B [/Separation /S2 /DeviceCMYK \
             {}] /R [/Separation /SpotR /DeviceRGB {}] >>",
            cmyk("0.2 0.4 0.6 0.8"),
            cmyk("0.123 0.456 0.789 0.333"),
            rgb("1 0 0")
        ),
        Vec::new(),
    );
    // DeviceN (x, y) → (0,3x, 0,6y, 0, 0); с `/Colorants` у DX — запись главнее функции.
    let devn = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.6 mul exch 0.3 mul exch 0 0 }",
    );
    let colorants = format!(
        "<< /Colorants << /DX [/Separation /DX /DeviceCMYK {}] >> >>",
        cmyk("0 0 0.9 0")
    );
    page(
        "З2 devicen",
        format!("/N cs 1 1 scn {}", cell(0)),
        "/ColorSpace << /N [/DeviceN [/DX /DY] /DeviceCMYK 5 0 R] >>".into(),
        vec![devn.clone()],
    );
    page(
        "З2 devicen colorants",
        format!("/N cs 1 1 scn {}", cell(0)),
        format!("/ColorSpace << /N [/DeviceN [/DX /DY] /DeviceCMYK 5 0 R {colorants}] >>"),
        vec![devn.clone()],
    );
    // Одно имя с двумя запасными — по первой регистрации, оба порядка (М1, М2).
    for (name, first, second) in [("З2 first A-B", "A", "B"), ("З2 first B-A", "B", "A")] {
        page(
            name,
            format!(
                "/{first} cs 1 scn {} /{second} cs 1 scn {}",
                cell(0),
                cell(1)
            ),
            format!(
                "/ColorSpace << /A [/Separation /SpotA /DeviceCMYK {}] /B [/Separation /SpotA \
                 /DeviceCMYK {}] >>",
                cmyk("0.5 0 0 0"),
                cmyk("0 0.5 0 0")
            ),
            Vec::new(),
        );
    }
    for (name, content) in [
        ("М2 devicen-separation", "/N cs 1 1 scn {0} /X cs 1 scn {1}"),
        ("М2 separation-devicen", "/X cs 1 scn {1} /N cs 1 1 scn {0}"),
    ] {
        page(
            name,
            content.replace("{0}", &cell(0)).replace("{1}", &cell(1)),
            format!(
                "/ColorSpace << /N [/DeviceN [/DX /DY] /DeviceCMYK 5 0 R] /X [/Separation /DX \
                 /DeviceCMYK {}] >>",
                cmyk("0 0 0.9 0")
            ),
            vec![devn.clone()],
        );
    }
    // Запасные ICCBased (sRGB), Lab, CalRGB (М3).
    let srgb = stream("/N 3", common::SRGB);
    page(
        "М3 icc lab calrgb",
        format!(
            "/I cs 1 scn {} /L cs 1 scn {} /C cs 1 scn {}",
            cell(0),
            cell(1),
            cell(2)
        ),
        format!(
            "/ColorSpace << /I [/Separation /I0 [/ICCBased 5 0 R] {}] /L [/Separation /L0 [/Lab \
             << /WhitePoint [0.9642 1 0.8249] >>] << /FunctionType 2 /Domain [0 1] /C0 [100 0 \
             0] /C1 [50 20 -30] /N 1 >>] /C [/Separation /C0 [/CalRGB << /WhitePoint [0.9505 1 \
             1.089] /Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 \
             0.1805 0.0722 0.9505] >>] {}] >>",
            rgb("0.2 0.7 0.3"),
            rgb("1 0 0")
        ),
        vec![srgb],
    );
    // Намерение (М5): без `ri`; `ri` и `/RI` до `cs`; `ri` после `cs`; `q … cs Q`.
    let intent = "/ColorSpace << /R [/Separation /SpotR /DeviceRGB << /FunctionType 2 /Domain \
                  [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>] >> /ExtGState << /P << /RI \
                  /Perceptual >> >>";
    for (name, content) in [
        ("М5 без ri", "/R cs 1 scn {0}"),
        ("М5 ri до cs", "/Perceptual ri /R cs 1 scn {0}"),
        ("М5 /RI до cs", "/P gs /R cs 1 scn {0}"),
        ("М5 ri после cs", "/R cs /Perceptual ri 1 scn {0}"),
        ("М5 q ri cs Q", "q /Perceptual ri /R cs Q /R cs 1 scn {0}"),
        ("М5 q ri Q", "q /Perceptual ri Q /R cs 1 scn {0}"),
    ] {
        page(
            name,
            content.replace("{0}", &cell(0)),
            intent.into(),
            Vec::new(),
        );
    }
    // `All` до регистрации плашки (М4): её пластина несёт тон `All` и входит в композит.
    page(
        "М4 all",
        format!(
            "/E cs 1 scn {} /A cs 0.5 scn {} /L cs 1 scn {}",
            cell(0),
            cell(1),
            cell(2)
        ),
        format!(
            "/ColorSpace << /E [/Separation /SpotEarly /DeviceCMYK {}] /A [/Separation /All \
             /DeviceCMYK {}] /L [/Separation /SpotLate /DeviceCMYK {}] /N [/Separation \
             /SpotNever /DeviceCMYK {}] >>",
            cmyk("0.5 0 0 0"),
            cmyk("0 0 0 1"),
            cmyk("0 0.5 0 0"),
            cmyk("0 0 0.5 0")
        ),
        Vec::new(),
    );
    pages
}

/// Страницы «по стандарту» для эквивалента (С1–С5 S1-15, решение 2026-11-29 «стандарт
/// сильнее gs»): у плашки функция оттенка, которую gs на тоне 1 (Separation) или в
/// единичном векторе (DeviceN) вычисляет не по стандарту. Имя, страница, двойник — та же
/// плашка с функцией, которую gs вычисляет по стандарту.
fn standard_pages() -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let cell = |k: usize| format!("{} 0 4 4 re f", 4 * k);
    let page = |space: &str, content: &str, objects: Vec<Vec<u8>>| {
        let mut pdf = Pdf::new("0 0 64 8", content);
        pdf.resources = format!("/ColorSpace << /S {space} >>");
        pdf.objects = objects;
        pdf.bytes()
    };
    let separation = format!("/S cs 1 scn {} 0.5 scn {}", cell(0), cell(1));
    let calc = |domain: &str, program: &str| {
        stream(
            &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
            program.as_bytes(),
        )
    };
    let mut pages = Vec::new();
    // С5: `gt not` — на тоне 1 по стандарту ложь (C = 1), у gs `true not` — истина
    // (C = 0,5). Двойник — `le`.
    pages.push((
        "С5 not".to_string(),
        page(
            "[/Separation /SpotNot /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc("0 1", "{ dup 0.7 gt not { 0.5 mul } if 0.2 0 0 }")],
        ),
        page(
            "[/Separation /SpotNot /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc("0 1", "{ dup 0.7 le { 0.5 mul } if 0.2 0 0 }")],
        ),
    ));
    // С5 только регистрацией (`cs` без рисования, пластина пуста): `pdf.by_standard` даёт
    // один путь эквивалента (ревью диффа шага 4, п. 6).
    let only_cs = "0.2 0 0 0 k 0 0 8 8 re f /S cs";
    pages.push((
        "С5 not, только cs".to_string(),
        page(
            "[/Separation /SpotNotCs /DeviceCMYK 5 0 R]",
            only_cs,
            vec![calc("0 1", "{ dup 0.7 gt not { 0.5 mul } if 0.2 0 0 }")],
        ),
        page(
            "[/Separation /SpotNotCs /DeviceCMYK 5 0 R]",
            only_cs,
            vec![calc("0 1", "{ dup 0.7 le { 0.5 mul } if 0.2 0 0 }")],
        ),
    ));
    // С2: тип 3 с `/Domain [0 2] /Bounds [1]` — тон 1 ровно на границе: по стандарту
    // правая подфункция (`0 0,6 0 0`), у gs левая (`0,4 0 0 0`; ревью диффа шага 4, п. 2).
    // Двойник — тип 4 с тем же значением на [0, 1].
    let bounds = "[/Separation /SpotBounds /DeviceCMYK << /FunctionType 3 /Domain [0 2] \
                  /Functions [5 0 R 6 0 R] /Bounds [1] /Encode [0 1 0 1] >>]";
    let sub = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>").into_bytes()
    };
    pages.push((
        "С2 type 3 bounds".to_string(),
        page(
            bounds,
            &separation,
            vec![sub("0 0 0 0", "0.4 0 0 0"), sub("0 0.6 0 0", "0 1 0 0")],
        ),
        page(
            "[/Separation /SpotBounds /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc(
                "0 1",
                "{ dup 1 ge { pop 0 0.6 0 0 } { 0.4 mul 0 0 0 } ifelse }",
            )],
        ),
    ));
    // С4: вход за `/Domain` [0,2 0,7] — по стандарту зажат (тон 1 → 0,7). Двойник — зажим
    // в программе при `/Domain [0 1]`.
    pages.push((
        "С4 domain".to_string(),
        page(
            "[/Separation /SpotDomain /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc("0.2 0.7", "{ dup 0.5 mul exch 1 exch sub 0 0 }")],
        ),
        page(
            "[/Separation /SpotDomain /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc(
                "0 1",
                "{ dup 0.2 lt { pop 0.2 } if dup 0.7 gt { pop 0.7 } if dup 0.5 mul exch 1 exch \
                 sub 0 0 }",
            )],
        ),
    ));
    // С4 у DeviceN: ноль единичного вектора тоже зажат (в 0,2).
    let devn = "[/DeviceN [/DomA /DomB] /DeviceCMYK 5 0 R]";
    let devn_ops = format!("/S cs 1 0 scn {} 0 1 scn {}", cell(0), cell(1));
    let clamp = "dup 0.2 lt { pop 0.2 } if dup 0.7 gt { pop 0.7 } if";
    pages.push((
        "С4 devicen domain".to_string(),
        page(
            devn,
            &devn_ops,
            vec![stream(
                "/FunctionType 4 /Domain [0.2 0.7 0.2 0.7] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0.5 mul exch 0.8 mul exch 0 0 }",
            )],
        ),
        page(
            devn,
            &devn_ops,
            vec![stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                format!("{{ {clamp} exch {clamp} exch 0.5 mul exch 0.8 mul exch 0 0 }}").as_bytes(),
            )],
        ),
    ));
    // С3 у типа 4: первый выход 1,5 при `/Range [0 0,6 …]` — по стандарту 0,6, у gs 1,5
    // (зажим DeviceCMYK — 1). Двойник — зажим в программе.
    pages.push((
        "С3 type 4 range".to_string(),
        page(
            "[/Separation /SpotRange4 /DeviceCMYK 5 0 R]",
            &separation,
            vec![stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 0.6 0 1 0 1 0 1]",
                b"{ dup 0.5 add exch 0.3 0 }",
            )],
        ),
        page(
            "[/Separation /SpotRange4 /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc(
                "0 1",
                "{ dup 0.5 add exch 0.3 0 4 -1 roll dup 0.6 gt { pop 0.6 } if 4 1 roll }",
            )],
        ),
    ));
    // С3 у типа 3: свой `/Range` по стандарту зажимает выход подфункции. Двойник — тот же
    // `/Range` у подфункций типа 2 (gs его применяет), у типа 3 — без него.
    let t2 = |c0: &str, c1: &str, range: &str| {
        format!("<< /FunctionType 2 /Domain [0 1]{range} /C0 [{c0}] /C1 [{c1}] /N 1 >>")
            .into_bytes()
    };
    let range = " /Range [0 0.6 0 0.4 0 1 0 1]";
    let stitch = |range: &str| {
        format!(
            "[/Separation /SpotRange3 /DeviceCMYK << /FunctionType 3 /Domain [0 1]{range} \
             /Functions [5 0 R 6 0 R] /Bounds [0.45] /Encode [0 1 0 1] >>]"
        )
    };
    pages.push((
        "С3 type 3 range".to_string(),
        page(
            &stitch(range),
            &separation,
            vec![
                t2("0 0 0 0", "0.3 0.3 0 0", ""),
                t2("0 0 0.5 0", "1 1 0.5 0", ""),
            ],
        ),
        page(
            &stitch(""),
            &separation,
            vec![
                t2("0 0 0 0", "0.3 0.3 0 0", range),
                t2("0 0 0.5 0", "1 1 0.5 0", range),
            ],
        ),
    ));
    // С1: тип 0 `/Order 3` с `/Encode [3 0]` — по стандарту тон 1 → отсчёт 0, gs `/Encode`
    // не учитывает (отсчёт 3). Двойник — `/Order 1` (на узле сетки тот же отсчёт).
    let samples: Vec<u8> = [
        [0x33, 0x10, 0, 0],
        [0x80, 0x20, 0, 0],
        [0xc0, 0x40, 0x10, 0],
        [0xff, 0x80, 0x20, 0],
    ]
    .concat();
    let sampled = |order: u8| {
        stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [4] \
                 /BitsPerSample 8 /Order {order} /Encode [3 0]"
            ),
            &samples,
        )
    };
    pages.push((
        "С1 type 0 order 3 encode".to_string(),
        page(
            "[/Separation /SpotOrder3 /DeviceCMYK 5 0 R]",
            &separation,
            vec![sampled(3)],
        ),
        page(
            "[/Separation /SpotOrder3 /DeviceCMYK 5 0 R]",
            &separation,
            vec![sampled(1)],
        ),
    ));
    pages
}

/// Известное расхождение страницы «по стандарту»: свой эквивалент ≠ `%%SeparationColor`
/// gs на самой странице (иначе строка устарела), у рендера и операции — `pdf.by_standard`.
fn differs_from_gs(
    cache: &gsref::Cache,
    dir: &std::path::Path,
    name: &str,
    pdf: &[u8],
) -> Vec<String> {
    let mut errors = Vec::new();
    let rendered = match render_page(pdf, false) {
        Ok(rendered) => rendered,
        Err(e) => return vec![format!("{name}: рендер {e}")],
    };
    if !rendered
        .warnings
        .iter()
        .any(|w| w.code == ifpdf_color::BY_STANDARD)
    {
        errors.push(format!(
            "{name}: у рендера нет {}",
            ifpdf_color::BY_STANDARD
        ));
    }
    let op = run(
        &engine(),
        sep::Options {
            dpi: DPI,
            bpc: true,
            unavailable: common::names_means(),
            ..Default::default()
        },
        pdf,
    );
    if !op
        .outcome
        .messages
        .iter()
        .any(|m| m.code == ifpdf_color::BY_STANDARD)
    {
        errors.push(format!(
            "{name}: у операции нет {}",
            ifpdf_color::BY_STANDARD
        ));
    }
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, DPI);
    recipe.profiles = Some(Set::Gsref.recipe());
    let input = input(dir, &format!("{name}-gs"), pdf);
    let reference = {
        let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
        gsref::reference_full(cache, &input, 1, &recipe)
    };
    match reference {
        Ok((reference, _)) => {
            let ours: Vec<Option<[u16; 4]>> = rendered.plates.planes[4..]
                .iter()
                .map(|p| p.equivalent)
                .collect();
            let theirs: Vec<Option<[u16; 4]>> = reference
                .composite
                .iter()
                .flat_map(|c| c.colors.iter().map(|c| Some(*c)))
                .collect();
            if ours == theirs {
                errors.push(format!(
                    "{name}: по стандарту, а эквиваленты совпали с gs ({ours:?}): страница \
                     устарела"
                ));
            }
        }
        Err(e) => errors.push(format!("{name}: нет эталона gs: {e:?}")),
    }
    errors
}

/// Эталон gs строится одним процессом разом.
static GS: Mutex<()> = Mutex::new(());

/// Страница `pdf` против эталона `tiffsep` с композитом, снятого с `reference_pdf`
/// (у «совпал» — та же страница, у «по стандарту» — двойник): ошибки строками и число
/// плашек. Пластины должны быть равны эталону: тогда сверяется и композит.
fn against_gs(
    cache: &gsref::Cache,
    dir: &std::path::Path,
    name: &str,
    pdf: &[u8],
    reference_pdf: &[u8],
) -> (Vec<String>, usize) {
    let mut errors = Vec::new();
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, DPI);
    recipe.profiles = Some(Set::Gsref.recipe());
    let input = input(dir, name, reference_pdf);
    let reference = {
        let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
        gsref::reference_full(cache, &input, 1, &recipe)
    };
    let reference = match reference {
        Ok((reference, _)) => reference,
        Err(e) => return (vec![format!("{name}: нет эталона gs: {e:?}")], 0),
    };
    let Some(composite) = &reference.composite else {
        return (vec![format!("{name}: у эталона нет композита")], 0);
    };
    let theirs: Vec<(Vec<u8>, Option<[u16; 4]>)> = reference
        .plates
        .iter()
        .skip(4)
        .zip(&composite.colors)
        .map(|(p, c)| (p.name.clone(), Some(*c)))
        .collect();
    let equivalents = |rendered: &Rendered| -> Vec<(Vec<u8>, Option<[u16; 4]>)> {
        rendered.plates.planes[4..]
            .iter()
            .map(|p| (p.name.as_bytes().to_vec(), p.equivalent))
            .collect()
    };
    let kinds = kinds_of(name);
    if !kinds.is_empty() {
        match render_page(pdf, false) {
            Ok(own) => {
                // Ц1 (`GRAY_ROWS`) — по пластинам; Ц2, Ц3 — по пластинам или эквивалентам.
                let lab_cal = kinds.iter().any(|&k| k != ColorKind::Gray);
                if plates_hash(&to_gsref(&own.plates)) == plates_hash(&reference)
                    && (!lab_cal || equivalents(&own) == theirs)
                {
                    errors.push(format!(
                        "{name}: по стандарту = gs, а строка в GRAY_ROWS или LAB_CAL_ROWS"
                    ));
                }
                for &kind in &kinds {
                    if own.spent.color_gs_differs[kind.index()] == 0 {
                        errors.push(format!("{name}: ≠ gs без счёта вида {}", kind.name()));
                    }
                }
            }
            Err(e) => errors.push(format!("{name}: рендер {e}")),
        }
    }
    let rendered = match render_page_with(pdf, false, &kinds) {
        Ok(rendered) => rendered,
        Err(e) => return (vec![format!("{name}: рендер {e}")], 0),
    };
    let ours = equivalents(&rendered);
    if ours != theirs || reference.plates.len() - 4 != composite.colors.len() {
        errors.push(format!(
            "{name}: эквиваленты {ours:?}, %%SeparationColor {theirs:?}"
        ));
    }
    let spots = ours.len();
    if plates_hash(&to_gsref(&rendered.plates)) != plates_hash(&reference) {
        errors.push(format!("{name}: пластины ≠ gs"));
    } else if kinds.is_empty() {
        let op = run(
            &engine(),
            sep::Options {
                dpi: DPI,
                bpc: true,
                unavailable: common::names_means(),
                ..Default::default()
            },
            pdf,
        );
        if op.outcome.status == Status::Error {
            errors.push(format!("{name}: операция {}", error_text(&op)));
        } else {
            let (w, h, cmyk) =
                gsref::read::tiff_composite(&output(&op, "p1.tif").bytes, 1 << 32).unwrap();
            if (w, h) != (composite.width, composite.height) || cmyk != composite.cmyk {
                let diff = cmyk
                    .iter()
                    .zip(&composite.cmyk)
                    .filter(|(a, b)| a != b)
                    .count();
                errors.push(format!("{name}: композит ≠ p1.tif gs, байтов {diff}"));
            }
        }
    }
    (errors, spots)
}

#[test]
fn equivalents_and_composite_follow_gs() {
    if !gs_ready("equivalents_and_composite_follow_gs") {
        return;
    }
    let cache = cache();
    let inputs = Temp::new("separate-equivalents");
    // Страница и файл эталона: у «по стандарту» — двойник.
    let mut pages: Vec<(String, Vec<u8>, Option<Vec<u8>>)> = Vec::new();
    let mut standard = 0;
    for c in color_cases::all() {
        if c.set != Set::Gsref {
            continue;
        }
        match c.expect {
            color_cases::Expect::Match => pages.push((c.name, c.pdf, None)),
            color_cases::Expect::StandardAs(_) => {
                let twin = c.twin.expect("у «по стандарту» есть двойник");
                pages.push((format!("{}-двойник", c.name), c.pdf, Some(twin)));
                standard += 1;
            }
            _ => {}
        }
    }
    let synthetic = pages.len();
    pages.extend(measured_pages().into_iter().map(|(n, p)| (n, p, None)));
    let measured = pages.len() - synthetic;
    let mut errors = Vec::new();
    // Эквиваленты «по стандарту»: против двойника, и gs на самой странице — иначе.
    let equivalents = standard_pages();
    for (name, pdf, _) in &equivalents {
        errors.extend(differs_from_gs(&cache, &inputs.0, name, pdf));
    }
    pages.extend(
        equivalents
            .into_iter()
            .map(|(n, p, twin)| (format!("{n}-двойник"), p, Some(twin))),
    );
    let mut with_spots = 0;
    for (name, pdf, twin) in &pages {
        let (e, spots) = against_gs(&cache, &inputs.0, name, pdf, twin.as_ref().unwrap_or(pdf));
        errors.extend(e);
        with_spots += usize::from(spots > 0);
    }
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    assert!(
        errors.is_empty(),
        "эквиваленты и композит против gs{kept}: {} ошибок:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!(
        "эквиваленты и композит = gs: страниц {} (синтетика цвета {synthetic}, из них по \
         стандарту — против двойника — {standard}; замеры {measured}; эквиваленты по \
         стандарту — против двойника — {}), с плашками {with_spots}",
        pages.len(),
        pages.len() - synthetic - measured
    );
}
