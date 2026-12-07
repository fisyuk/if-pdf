//! «Сохранять чёрный» режимами lcms (бриф S1-54 Ч1а, «Проверки», рендер). Ожидания —
//! таблица `ifpdf-icc/src/tests/kpreserve.tsv`: lcms 2.19.1 Homebrew через ctypes
//! (`docs/tasks/S1-54/method/s154_lcms_kpreserve.py`), не `ifpdf-icc`; цепочка группы —
//! вывод того же скрипта и числа gs (`docs/tasks/S1-54/measurements.md`, «Ч1а, шаг 0»).
//! 72 dpi; C, M, Y, K — первые четыре пластины; допуск ±1 (8 бит — `cv >> 8` против
//! округления таблицы).
mod common;

use std::sync::Arc;

use common::{CGATS, GREY, ISOCOATED, PSO, Pdf, SRGB, open, render, stream};
use ifpdf_render::{Bits, KeepBlack, KeepCmyk, Options, Profiles, Samples};

const TABLE: &str = include_str!("../../ifpdf-icc/src/tests/kpreserve.tsv");

/// Входы таблицы по порядку.
const INPUTS: [&str; 8] = [
    "0 0 0 1",
    "0 0 0 0.5",
    "0 0 0 0.2",
    "0.2 0.3 0.4 0",
    "0.01 0 0 1",
    "0.5 0.4 0.3 0.6",
    "0.5 0 0 1",
    "0.5 0.3 0.2 0.1",
];

const MODES: [KeepCmyk; 2] = [KeepCmyk::LcmsKOnly, KeepCmyk::LcmsKPlane];

/// Ожидание таблицы: намерение lcms `code`, BPC, номер входа; 16 и 8 бит.
fn table(code: u32, bpc: bool, n: usize) -> [[u16; 4]; 2] {
    for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
        let v: Vec<u16> = line.split('\t').map(|x| x.parse().unwrap()).collect();
        if u32::from(v[0]) == code && (v[1] == 1) == bpc && usize::from(v[2]) == n {
            return [[v[7], v[8], v[9], v[10]], [v[11], v[12], v[13], v[14]]];
        }
    }
    panic!("нет строки {code} {bpc} {n}");
}

/// Код lcms режима при намерении (`None` — Relative, как без `/ri`).
fn code(keep: KeepCmyk, ri: Option<&str>) -> u32 {
    let intent = match ri {
        Some("Perceptual") => 0,
        None | Some("RelativeColorimetric") => 1,
        Some("Saturation") => 2,
        Some(_) => return 3,
    };
    // Без `match` по `KeepCmyk` вне `ifpdf-color` (бриф: Ч1б добавит варианты).
    if keep == KeepCmyk::LcmsKOnly {
        intent + 10
    } else if keep == KeepCmyk::LcmsKPlane {
        intent + 13
    } else {
        intent
    }
}

fn profiles(cmyk: &[u8]) -> Profiles {
    Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(cmyk),
        Arc::from(ISOCOATED),
    )
}

fn options(profiles: &Profiles, keep: KeepCmyk, bpc: bool, bits: Bits) -> Options {
    let mut options = Options::new(72);
    options.profiles = profiles.clone();
    options.bits = bits;
    options.bpc = bpc;
    // Форма брифа (Ч1а): вне `ifpdf-color` — только `..KeepBlack::OFF`, Ч1б добавит поля.
    #[allow(clippy::needless_update)]
    let keep_black = KeepBlack {
        cmyk: keep,
        ..KeepBlack::OFF
    };
    options.keep_black = keep_black;
    options
}

fn cmyk_at(rendered: &ifpdf_render::Rendered, x: u32, y: u32) -> [u16; 4] {
    let plates = &rendered.plates;
    let at = (y * plates.width + x) as usize;
    let mut out = [0u16; 4];
    for (value, plane) in out.iter_mut().zip(&plates.planes) {
        *value = match &plane.samples {
            Samples::U8(v) => u16::from(v[at]),
            Samples::U16(v) => v[at],
        };
    }
    out
}

/// Пластины целиком: равенство страниц.
fn plates(rendered: &ifpdf_render::Rendered) -> Vec<Vec<u16>> {
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v.iter().map(|&b| u16::from(b)).collect(),
            Samples::U16(v) => v.clone(),
        })
        .collect()
}

fn run(pdf: &Pdf, options: &Options) -> ifpdf_render::Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options).unwrap_or_else(|e| panic!("рендер: {e}"))
}

/// Пластины двух рендеров побайтно равны (без вывода массивов).
fn same(a: &ifpdf_render::Rendered, b: &ifpdf_render::Rendered, what: &str) {
    let (a, b) = (plates(a), plates(b));
    let diff = a
        .iter()
        .zip(&b)
        .flat_map(|(x, y)| x.iter().zip(y))
        .filter(|(x, y)| x != y)
        .count();
    assert!(a == b, "{what}: разных отсчётов {diff}");
}

fn near(got: [u16; 4], want: [u16; 4], what: &str) {
    let ok = got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1);
    assert!(ok, "{what}: {got:?}, ожидалось {want:?} ±1");
}

/// Откуда CMYK-цвет объекта.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// ICCBased `<CGATS>` (объект 5).
    Icc,
    /// DeviceCMYK под `/DefaultCMYK` `<CGATS>`.
    Default,
    /// DeviceCMYK при `Profiles::cmyk` = профиль набора.
    Device,
}

/// Восемь квадратов 10 × 10 входов таблицы подряд; `ri` — в начале содержимого.
fn squares(source: Source, ri: Option<&str>, profile: &[u8]) -> Pdf {
    let mut content = ri.map(|ri| format!("/{ri} ri\n")).unwrap_or_default();
    for (i, v) in INPUTS.iter().enumerate() {
        let op = match source {
            Source::Icc => format!("/C cs {v} scn"),
            Source::Default | Source::Device => format!("{v} k"),
        };
        content.push_str(&format!("{op} {} 0 10 10 re f\n", 10 * i));
    }
    let mut pdf = Pdf::new("0 0 80 10", &content);
    match source {
        Source::Icc => pdf.resources = "/ColorSpace << /C [/ICCBased 5 0 R] >>".into(),
        Source::Default => {
            pdf.resources = "/ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >>".into()
        }
        Source::Device => {}
    }
    pdf.objects.push(stream("/N 4", profile));
    pdf
}

fn square(rendered: &ifpdf_render::Rendered, n: usize) -> [u16; 4] {
    cmyk_at(rendered, 10 * n as u32 + 5, 5)
}

/// Вектор, три источника (ICCBased, `/DefaultCMYK`, DeviceCMYK при `Profiles::cmyk`), 8 и
/// 16 бит: константы таблицы кодов 11, 14 (Relative, BPC вкл.).
#[test]
fn vector_three_sources() {
    for (source, set) in [
        (Source::Icc, profiles(ISOCOATED)),
        (Source::Default, profiles(ISOCOATED)),
        (Source::Device, profiles(CGATS)),
    ] {
        let pdf = squares(source, None, CGATS);
        for keep in MODES {
            for (bits, k) in [(Bits::Sixteen, 0), (Bits::Eight, 1)] {
                let rendered = run(&pdf, &options(&set, keep, true, bits));
                for n in 0..INPUTS.len() {
                    let want = table(code(keep, None), true, n)[k];
                    near(
                        square(&rendered, n),
                        want,
                        &format!("{source:?} {keep:?} {bits:?} {n}"),
                    );
                }
            }
        }
    }
}

/// `/ri` P, R, S — коды 10–15, Absolute — как `OFF`; BPC вкл. и выкл. (ICCBased `<CGATS>`).
#[test]
fn intents_and_bpc() {
    let set = profiles(ISOCOATED);
    for ri in [
        "Perceptual",
        "RelativeColorimetric",
        "Saturation",
        "AbsoluteColorimetric",
    ] {
        let pdf = squares(Source::Icc, Some(ri), CGATS);
        for bpc in [true, false] {
            let off = run(&pdf, &options(&set, KeepCmyk::Off, bpc, Bits::Eight));
            for keep in MODES {
                let rendered = run(&pdf, &options(&set, keep, bpc, Bits::Eight));
                if ri == "AbsoluteColorimetric" {
                    same(&rendered, &off, &format!("{ri} {keep:?} {bpc}"));
                    continue;
                }
                for n in 0..INPUTS.len() {
                    let want = table(code(keep, Some(ri)), bpc, n)[1];
                    near(
                        square(&rendered, n),
                        want,
                        &format!("{ri} {keep:?} BPC {bpc} {n}"),
                    );
                }
            }
        }
    }
}

/// Тождество (профиль = P): DeviceCMYK при `Profiles::cmyk` = `<ISO>` и ICCBased `<ISO>` —
/// оба режима = `OFF` на `0.01 0 0 1` и `0.5 0.4 0.3 0.6`.
#[test]
fn identity_is_off() {
    for (source, set) in [
        (Source::Device, profiles(ISOCOATED)),
        (Source::Icc, profiles(ISOCOATED)),
    ] {
        let pdf = squares(source, None, ISOCOATED);
        let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
        for keep in MODES {
            let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
            for n in [4, 5] {
                assert_eq!(
                    square(&rendered, n),
                    square(&off, n),
                    "{source:?} {keep:?} {n}"
                );
            }
        }
    }
}

/// Изображение 1 × 1 ICCBased `<CGATS>` `0 0 0 1`, 8 и 16 бит; осевой шейдинг ICCBased
/// `<CGATS>` от `0 0 0 1` к `0.5 0 0 1` — концы (продолжения `/Extend`).
#[test]
fn image_and_shading() {
    let set = profiles(ISOCOATED);
    for (bpc_image, data) in [
        (8, vec![0, 0, 0, 255]),
        (16, vec![0, 0, 0, 0, 0, 0, 255, 255]),
    ] {
        let mut pdf = Pdf::new("0 0 10 10", "q 10 0 0 10 0 0 cm /Im Do Q");
        pdf.resources = "/XObject << /Im 6 0 R >>".into();
        pdf.objects.push(stream("/N 4", CGATS));
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 \
                 /ColorSpace [/ICCBased 5 0 R] /BitsPerComponent {bpc_image}"
            ),
            &data,
        ));
        for keep in MODES {
            for (bits, k) in [(Bits::Sixteen, 0), (Bits::Eight, 1)] {
                let rendered = run(&pdf, &options(&set, keep, true, bits));
                let want = table(code(keep, None), true, 0)[k];
                near(
                    cmyk_at(&rendered, 5, 5),
                    want,
                    &format!("изображение {bpc_image} {keep:?} {bits:?}"),
                );
            }
        }
    }
    let pdf = shading_page();
    for keep in MODES {
        for (bits, k) in [(Bits::Sixteen, 0), (Bits::Eight, 1)] {
            let rendered = run(&pdf, &options(&set, keep, true, bits));
            for (x, n) in [(5, 0), (66, 6)] {
                let want = table(code(keep, None), true, n)[k];
                near(
                    cmyk_at(&rendered, x, 5),
                    want,
                    &format!("шейдинг {keep:?} {bits:?} {x}"),
                );
            }
        }
    }
}

/// Осевой шейдинг ICCBased `<CGATS>` (объект 6) на странице 72 × 10: `x` < 20 — `0 0 0 1`,
/// `x` > 52 — `0.5 0 0 1`.
fn shading_page() -> Pdf {
    let mut pdf = Pdf::new("0 0 72 10", "/Sh sh");
    pdf.resources = "/Shading << /Sh 6 0 R >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    pdf.objects.push(shading_dict().into_bytes());
    pdf
}

fn shading_dict() -> String {
    "<< /ShadingType 2 /ColorSpace [/ICCBased 5 0 R] /Coords [20 0 52 0] /Extend [true true] \
     /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] /C1 [0.5 0 0 1] /N 1 >> >>"
        .into()
}

/// Indexed над ICCBased `<CGATS>` (вход таблицы `0 0 0 1`) и плашка с запасным `<CGATS>`
/// без своей пластины (рисуется запасным, тон 1 → `0 0 0 1`): константы таблицы (Т1).
#[test]
fn indexed_and_spot() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new(
        "0 0 20 10",
        "/I cs 0 scn 0 0 10 10 re f /S cs 1 scn 10 0 10 10 re f",
    );
    pdf.resources = "/ColorSpace << /I [/Indexed [/ICCBased 5 0 R] 0 <000000FF>] \
                     /S [/Separation /Spot [/ICCBased 5 0 R] << /FunctionType 2 /Domain [0 1] \
                     /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>"
        .into();
    pdf.objects.push(stream("/N 4", CGATS));
    for keep in MODES {
        let mut options = options(&set, keep, true, Bits::Eight);
        options.unavailable = vec![b"Spot".to_vec()];
        let rendered = run(&pdf, &options);
        let want = table(code(keep, None), true, 0)[1];
        near(square(&rendered, 0), want, &format!("Indexed {keep:?}"));
        near(square(&rendered, 1), want, &format!("плашка {keep:?}"));
    }
}

/// Источники не CMYK — sRGB ICCBased и Lab — при обоих режимах = `OFF`.
#[test]
fn non_cmyk_sources_are_off() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new(
        "0 0 20 10",
        "/R cs 0.1 0.2 0.3 scn 0 0 10 10 re f /L cs 30 10 -20 scn 10 0 10 10 re f",
    );
    pdf.resources =
        "/ColorSpace << /R [/ICCBased 5 0 R] /L [/Lab << /WhitePoint [0.9642 1 0.8249] >>] >>"
            .into();
    pdf.objects.push(stream("/N 3", SRGB));
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
        same(&rendered, &off, &format!("{keep:?}"));
    }
}

/// Группа CMYK ≠ P: изолированная группа `/CS` ICCBased `<PSO>`, `/BM /Multiply`, на белом;
/// внутри `<CGATS>` `0 0 0 1` и `0 0 0 0.5`. Оба режима — цепочка «режим до группы, обычная
/// после»: 8 бит — числа gs ±1; `OFF` — цепочка обычной 1 (вывод скрипта, стек 8 бит).
#[test]
fn group_cmyk_not_output() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new("0 0 20 10", "/GS0 gs /F Do");
    pdf.resources = "/ExtGState << /GS0 << /BM /Multiply >> >> /XObject << /F 7 0 R >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    pdf.objects.push(stream("/N 4", PSO));
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 10] \
         /Group << /S /Transparency /I true /CS [/ICCBased 6 0 R] >> \
         /Resources << /ColorSpace << /C [/ICCBased 5 0 R] >> >>",
        b"/C cs 0 0 0 1 scn 0 0 10 10 re f /C cs 0 0 0 0.5 scn 10 0 10 10 re f",
    ));
    let chain = [[169, 168, 177, 197], [114, 94, 95, 41]];
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Eight));
        for (n, want) in chain.iter().enumerate() {
            near(square(&rendered, n), *want, &format!("группа {keep:?} {n}"));
        }
    }
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Eight));
    for (n, want) in [[186, 169, 152, 198], [111, 84, 81, 28]].iter().enumerate() {
        near(square(&off, n), *want, &format!("группа OFF {n}"));
    }
}

/// Группа страницы `/CS /DeviceRGB` (страница с прозрачностью: `/BM /Multiply` на белом,
/// иначе группа страницы не составляется): `<CGATS>` `0 0 0 1` при обоих режимах = `OFF`
/// (назначение не CMYK); группа действует — `OFF` с ней ≠ `OFF` без неё.
#[test]
fn rgb_page_group_is_off() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new("0 0 10 10", "/GS0 gs /C cs 0 0 0 1 scn 0 0 10 10 re f");
    pdf.resources =
        "/ColorSpace << /C [/ICCBased 5 0 R] >> /ExtGState << /GS0 << /BM /Multiply >> >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    let plain = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    pdf.page
        .push_str(" /Group << /S /Transparency /CS /DeviceRGB >>");
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    assert_ne!(
        cmyk_at(&off, 5, 5),
        cmyk_at(&plain, 5, 5),
        "группа страницы не действует"
    );
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
        same(&rendered, &off, &format!("{keep:?}"));
    }
}

/// Мягкая маска яркости с шейдингом `<CGATS>` внутри; под маской — DeviceCMYK при
/// `Profiles::cmyk` = P (тождество). Пластины при обоих режимах = `OFF`: маска не цвет.
#[test]
fn soft_mask_is_off() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new("0 0 72 10", "/GS1 gs 0.2 0.3 0.4 0.5 k 0 0 72 10 re f");
    pdf.resources =
        "/ExtGState << /GS1 << /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    pdf.objects.push(shading_dict().into_bytes());
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 10] \
         /Group << /S /Transparency /I true /CS /DeviceGray >> \
         /Resources << /Shading << /Sh 6 0 R >> >>",
        b"/Sh sh",
    ));
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
        same(&rendered, &off, &format!("{keep:?}"));
    }
}

/// Общий `Arc<Profiles>` (`Profiles::cmyk` = `<CGATS>`, BPC вкл.): прогоны `OFF`,
/// `LcmsKOnly`, `OFF` с DeviceCMYK `0 0 0 1` — свои связи у каждого (индекс кеша с режимом).
#[test]
fn shared_profiles_keep_modes_apart() {
    let set = profiles(CGATS);
    let mut pdf = Pdf::new("0 0 10 10", "0 0 0 1 k 0 0 10 10 re f");
    pdf.resources = String::new();
    let off = table(1, true, 0)[1];
    let k_only = table(11, true, 0)[1];
    for (keep, want) in [
        (KeepCmyk::Off, off),
        (KeepCmyk::LcmsKOnly, k_only),
        (KeepCmyk::Off, off),
    ] {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Eight));
        near(cmyk_at(&rendered, 5, 5), want, &format!("{keep:?}"));
    }
}

/// Детерминизм при режиме: потоки 1 и 18 — побайтно; второй процесс (этот тест, запущенный
/// заново) — тот же хеш пластин.
#[test]
fn determinism() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let set = profiles(ISOCOATED);
    let mut hasher = DefaultHasher::new();
    for keep in MODES {
        for pdf in [squares(Source::Icc, None, CGATS), shading_page()] {
            let mut options = options(&set, keep, true, Bits::Sixteen);
            options.threads = 1;
            let one = plates(&run(&pdf, &options));
            options.threads = 18;
            assert!(
                plates(&run(&pdf, &options)) == one,
                "{keep:?}: потоки 1 и 18"
            );
            one.hash(&mut hasher);
        }
    }
    let hash = format!("{:016x}", hasher.finish());
    if std::env::var_os("PDFE_KEEP_BLACK_CHILD").is_some() {
        println!("хеш {hash}");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "determinism",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("PDFE_KEEP_BLACK_CHILD", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("хеш {hash}")),
        "другой процесс: {stdout}"
    );
}
