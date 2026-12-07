//! Цвет по стандарту (бриф S1-50): сцены посадок с ожиданиями-константами из
//! `docs/tasks/S1-50/measurements.md` («Синтетика», «Шаг 0 задачи», (4)). Их считал
//! lcms 2.19.1 через ctypes (`method/s150_std.py`), а не `ifpdf-icc`; тест держит обе
//! ветви компенсации чёрной точки — `bpc: true` и `bpc: false`. Страница 72 × 72 pt,
//! 72 dpi, значение — в центре заливки; C, M, Y, K — первые четыре пластины.
mod common;

use common::{GREY, ISOCOATED, Pdf, SRGB, open, render, stream};
use ifpdf_render::{Bits, Options, Samples};

/// C, M, Y, K в точке (x, y) пластин.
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

/// Рендер страницы `pdf` с компенсацией `bpc` и разрядностью `bits`: C, M, Y, K в центре.
fn center(pdf: &Pdf, bpc: bool, bits: Bits) -> [u16; 4] {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    let rendered = render(&doc, &page, &options).unwrap_or_else(|e| panic!("рендер: {e}"));
    cmyk_at(&rendered, 36, 36)
}

/// Равенство с допуском `tol` на каждой краске.
fn near(got: [u16; 4], want: [u16; 4], tol: u16, what: &str) {
    let ok = got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= tol);
    assert!(ok, "{what}: {got:?}, ожидалось {want:?} ±{tol}");
}

/// sGrey-v4 набора с обнулённым Profile ID (байты 84–99): тот же профиль, другие байты
/// (сцена 3, «mod»; ICC.1:2022 §7.2.18 — нулевой ID значит «не вычислен»).
fn grey_mod() -> Vec<u8> {
    let mut bytes = GREY.to_vec();
    bytes[84..100].fill(0);
    bytes
}

/// Страница с заливкой `fill` в пространстве `/G [/ICCBased 5 0 R]` профиля `profile`.
fn icc_page(profile: &[u8], n: u8, fill: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", &format!("/G cs {fill} scn 0 0 72 72 re f"));
    pdf.resources = "/ColorSpace << /G [/ICCBased 5 0 R] >>".into();
    pdf.objects.push(stream(&format!("/N {n}"), profile));
    pdf
}

/// Страница с изолированной группой формы `/CS cs` и содержимым `body` на всю страницу.
fn group_page(cs: &str, body: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", "/F Do");
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
             /Group << /S /Transparency /I true /CS {cs} >>"
        ),
        format!("{body} 0 0 72 72 re f").as_bytes(),
    ));
    pdf
}

/// Посадка 1, «Инфраструктура» (а): связи набора профилей кешируются по тройке (вид,
/// намерение, BPC). В одном процессе `bpc: true`, `false`, `true` дают числа обеих ветвей,
/// как в отдельных процессах: связь файла (сцена 3, профиль «mod» — кеш страницы), связь
/// умолчания DeviceRGB (`Profiles::link`) и буфер группы `/DeviceRGB` (`group_link`).
/// Ожидания — `measurements.md`: сцена 3; «Шаг 0 задачи», (4), строки «с5 /DeviceRGB 0.2 0.7
/// 0.4 rg» и «с5 /DeviceRGB 0.5 g» (sGrey → sRGB → ISOcoated; ±1 — 8-битный буфер группы).
/// Сцена с ожиданиями обеих ветвей BPC.
struct Case {
    pdf: Pdf,
    with_bpc: [u16; 4],
    without_bpc: [u16; 4],
    tol: u16,
    what: &'static str,
}

#[test]
fn bpc_caches_keyed() {
    let grey = grey_mod();
    let cases = [
        Case {
            pdf: icc_page(&grey, 1, "0"),
            with_bpc: [220, 200, 170, 237],
            without_bpc: [216, 198, 186, 243],
            tol: 0,
            what: "ICCBased sGrey mod 0",
        },
        Case {
            pdf: icc_page(&grey, 1, "0.5"),
            with_bpc: [124, 100, 99, 52],
            without_bpc: [127, 102, 100, 55],
            tol: 0,
            what: "ICCBased sGrey mod 0.5",
        },
        Case {
            pdf: Pdf::new("0 0 72 72", "0.2 0.7 0.4 rg 0 0 72 72 re f"),
            with_bpc: [184, 0, 191, 0],
            without_bpc: [188, 0, 197, 0],
            tol: 0,
            what: "0.2 0.7 0.4 rg",
        },
        Case {
            pdf: group_page("/DeviceRGB", "0.5 g"),
            with_bpc: [124, 100, 99, 52],
            without_bpc: [127, 102, 100, 55],
            tol: 1,
            what: "группа /DeviceRGB, 0.5 g",
        },
    ];
    for bpc in [true, false, true] {
        for case in &cases {
            let want = if bpc { case.with_bpc } else { case.without_bpc };
            let got = center(&case.pdf, bpc, Bits::Eight);
            near(got, want, case.tol, &format!("{}, bpc {bpc}", case.what));
        }
    }
}

/// Посадка 1, «Инфраструктура» (в): имя вида с кодом gs в откате стенда ставит вид в
/// набор, вид без кода gs — неизвестное имя (переключатель есть только у вида с кодом gs).
#[test]
fn stand_rollback_kinds() {
    use ifpdf_color::{ColorGs, ColorKind};
    let rollback = ifpdf_render::Rollback::from_stand("gray, pattern_b_stroke_alone").unwrap();
    assert_eq!(rollback.color_gs, ColorGs::NONE.with(ColorKind::Gray));
    assert!(rollback.pattern_b_stroke_alone);
    assert_eq!(rollback.stand_names(), ["pattern_b_stroke_alone", "gray"]);
    for name in ["bpc", "names", "intent_do", "icc_alternate"] {
        let error = ifpdf_render::Rollback::from_stand(name).unwrap_err();
        assert!(error.contains(name) && error.contains("gray"), "{error}");
    }
}

// ---- Посадка 1: серое по стандарту (сцены 1–5, «Синтетика»; константы — бриф и
// `measurements.md`, «Шаг 0 задачи», (4)) ----

/// Рендер страницы `pdf` с правилом Ц1 по стандарту или по gs (`gray_curve`).
fn rendered(pdf: &Pdf, bpc: bool, bits: Bits, gray_curve: bool) -> ifpdf_render::Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    if gray_curve {
        options.color_gs = ifpdf_render::ColorGs::NONE.with(ifpdf_render::ColorKind::Gray);
    }
    render(&doc, &page, &options).unwrap_or_else(|e| panic!("рендер: {e}"))
}

fn at(pdf: &Pdf, bpc: bool, bits: Bits, gray_curve: bool) -> [u16; 4] {
    cmyk_at(&rendered(pdf, bpc, bits, gray_curve), 36, 36)
}

const INTENTS: [&str; 4] = [
    "Perceptual",
    "RelativeColorimetric",
    "Saturation",
    "AbsoluteColorimetric",
];

fn fill(content: &str) -> Pdf {
    Pdf::new("0 0 72 72", &format!("{content} 0 0 72 72 re f"))
}

/// Сцена 1: DeviceGray → K = 1 − g при любом намерении (ISO 32000-2 §10.3.2 → §10.4.2.3),
/// и K равен пластине `0 0 0 (1−g) k` той же сборки (два пути к одному ответу).
#[test]
fn gray_scene1_k_is_one_minus_g() {
    let tones = [
        "0", "0.02", "0.25", "0.5", "0.75", "0.98", "1", "0.1", "0.3",
    ];
    let k8 = [255, 250, 191, 127, 63, 5, 0, 230, 179];
    let k16 = [65535, 64225, 49151, 32767, 16383, 1310, 0, 58980, 45875];
    for intent in INTENTS {
        for (i, g) in tones.iter().enumerate() {
            let k = format!("{:.2}", 1.0 - g.parse::<f64>().unwrap());
            for (bits, want) in [(Bits::Eight, k8[i]), (Bits::Sixteen, k16[i])] {
                let got = at(&fill(&format!("/{intent} ri {g} g")), true, bits, false);
                assert_eq!(got, [0, 0, 0, want], "{g} g, {intent}, {bits:?}");
                let cmyk = at(&fill(&format!("0 0 0 {k} k")), true, bits, false);
                if k.parse::<f64>().unwrap() == 1.0 - g.parse::<f64>().unwrap() {
                    assert_eq!(got, cmyk, "{g} g = 0 0 0 {k} k, {bits:?}");
                }
            }
        }
    }
}

/// Сцена 2 («первое событие», `/Perceptual ri` и `/RI`, с BPC): по стандарту `0.5 g` — K127
/// (16 бит — 32767, как сцена 1) при любом порядке, и после плашки с запасным DeviceGray,
/// даже не нарисованной; ICCBased sGrey — своим профилем (C124 M99 Y98 K50).
#[test]
fn gray_scene2_no_first_event() {
    let icc = |body: &str| {
        let mut pdf = Pdf::new("0 0 72 72", body);
        pdf.resources = "/ColorSpace << /G [/ICCBased 5 0 R] >>".into();
        pdf.objects.push(stream("/N 1", GREY));
        pdf
    };
    let spot = |body: &str| {
        let mut pdf = Pdf::new("0 0 72 72", body);
        pdf.resources = "/ColorSpace << /S [/Separation /SpotG /DeviceGray 5 0 R] >> \
                         /ExtGState << /R << /RI /Perceptual >> >>"
            .into();
        pdf.objects
            .push(b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>".to_vec());
        pdf
    };
    // Все пластины (C, M, Y, K и плашки) в точке (x, 36).
    let planes = |r: &ifpdf_render::Rendered, x: u32| -> Vec<u16> {
        let at = (36 * r.plates.width + x) as usize;
        let value = |p: &ifpdf_render::Plane| match &p.samples {
            Samples::U8(v) => u16::from(v[at]),
            Samples::U16(v) => v[at],
        };
        r.plates.planes.iter().map(value).collect()
    };
    let left_right = |pdf: &Pdf, bits: Bits, curve: bool| {
        let r = rendered(pdf, true, bits, curve);
        (cmyk_at(&r, 18, 36), cmyk_at(&r, 54, 36))
    };
    // (а): слева SpotG 1 — своя пластина, справа `0.5 g` — только K; намерение — `ri` и `/RI`.
    for prefix in ["/Perceptual ri", "/R gs"] {
        let pdf = spot(&format!(
            "{prefix} /S cs 1 scn 0 0 36 72 re f 0.5 g 36 0 36 72 re f"
        ));
        for (bits, full, k) in [(Bits::Eight, 255, 127), (Bits::Sixteen, 65535, 32767)] {
            let r = rendered(&pdf, true, bits, false);
            assert_eq!(
                (planes(&r, 18), planes(&r, 54)),
                (vec![0, 0, 0, 0, full], vec![0, 0, 0, k, 0]),
                "(а) {prefix}, {bits:?}"
            );
        }
        // Правило gs (`gray_curve`): справа — связь «первого события».
        let r = rendered(&pdf, true, Bits::Eight, true);
        assert_eq!(planes(&r, 54), [124, 99, 98, 50, 0], "(а) {prefix}, gs");
    }
    // (а2): `/S cs 1 scn` без рисования, затем `0.5 g`.
    let unpainted = spot("/Perceptual ri /S cs 1 scn 0.5 g 0 0 72 72 re f");
    assert_eq!(at(&unpainted, true, Bits::Eight, false), [0, 0, 0, 127]);
    assert_eq!(at(&unpainted, true, Bits::Sixteen, false), [0, 0, 0, 32767]);
    assert_eq!(at(&unpainted, true, Bits::Eight, true), [124, 99, 98, 50]);
    let icc_then_gray = icc("/Perceptual ri /G cs 0.5 scn 0 0 36 72 re f 0.5 g 36 0 36 72 re f");
    let gray_then_icc = icc("/Perceptual ri 0.5 g 0 0 36 72 re f /G cs 0.5 scn 36 0 36 72 re f");
    let sgrey = [124, 99, 98, 50];
    let k127 = [0, 0, 0, 127];
    let eight = |pdf: &Pdf, curve: bool| left_right(pdf, Bits::Eight, curve);
    assert_eq!(eight(&icc_then_gray, false), (sgrey, k127), "(б)");
    assert_eq!(eight(&gray_then_icc, false), (k127, sgrey), "(в)");
    // Правило gs (`gray_curve`): связь «первого события» — прежние числа.
    assert_eq!(eight(&icc_then_gray, true), (sgrey, sgrey), "(б) gs");
    assert_eq!(eight(&gray_then_icc, true), (k127, k127), "(в) gs");
    // 16 бит: 16-битной константы sGrey при P в `measurements.md` нет — sGrey равен той же
    // заливке одной на странице, его старшие 8 бит — константе 8 бит; K — 32767.
    let alone = icc("/Perceptual ri /G cs 0.5 scn 0 0 72 72 re f");
    let alone = at(&alone, true, Bits::Sixteen, false);
    assert_eq!(alone.map(|v| v >> 8), sgrey, "sGrey, 16 бит ≫ 8");
    let k16 = [0, 0, 0, 32767];
    let sixteen = |pdf: &Pdf| left_right(pdf, Bits::Sixteen, false);
    assert_eq!(sixteen(&icc_then_gray), (alone, k16), "(б), 16 бит");
    assert_eq!(sixteen(&gray_then_icc), (k16, alone), "(в), 16 бит");
}

/// 16-битная константа нейтрального sGrey 0,5 → ISOcoated (с BPC, без BPC) — строка «с5
/// /DeviceRGB 0.5 g: sGrey → sRGB → ISOcoated» `measurements.md`, «Шаг 0 задачи», (4)
/// (повторное ревью посадки 1, М3). Допуск ±2 в пластине = ±1 в u до пути K
/// (отклонение 10 «Итога посадки 1»): константа — цепочка связей lcms.
const GREY_HALF_16: ([u16; 4], [u16; 4]) =
    ([31933, 25644, 25368, 13319], [32525, 26170, 25854, 14201]);

/// Сцена 3: ICCBased sGrey — своим профилем, побайтно равный `Profiles::gray` и с
/// обнулённым Profile ID дают одинаковые пластины (решение координатора 5).
#[test]
fn gray_scene3_icc_grey_own_profile() {
    for (fill, with_bpc, without_bpc, sixteen) in [
        ("0", [220, 200, 170, 237], [216, 198, 186, 243], None),
        (
            "0.5",
            [124, 100, 99, 52],
            [127, 102, 100, 55],
            Some(GREY_HALF_16),
        ),
    ] {
        for bpc in [true, false] {
            let want = if bpc { with_bpc } else { without_bpc };
            let exact = at(&icc_page(GREY, 1, fill), bpc, Bits::Eight, false);
            let modified = at(&icc_page(&grey_mod(), 1, fill), bpc, Bits::Eight, false);
            assert_eq!(exact, want, "sGrey {fill}, bpc {bpc}");
            assert_eq!(
                exact, modified,
                "sGrey {fill}: байты и Profile ID, bpc {bpc}"
            );
            // 16 бит: у `0.5` — константа нейтрального sGrey 0,5 ([`GREY_HALF_16`], ±2);
            // у `0` 16-битной константы в `measurements.md` нет — старшие 8 бит равны
            // константе 8 бит. Оба профиля дают одинаковые пластины.
            let exact = at(&icc_page(GREY, 1, fill), bpc, Bits::Sixteen, false);
            let modified = at(&icc_page(&grey_mod(), 1, fill), bpc, Bits::Sixteen, false);
            match sixteen {
                Some((with_bpc, without_bpc)) => near(
                    exact,
                    if bpc { with_bpc } else { without_bpc },
                    2,
                    &format!("sGrey {fill}, bpc {bpc}, 16 бит"),
                ),
                None => assert_eq!(
                    exact.map(|v| v >> 8),
                    want,
                    "sGrey {fill}, bpc {bpc}, 16 бит ≫ 8"
                ),
            }
            assert_eq!(exact, modified, "sGrey {fill}, bpc {bpc}, 16 бит");
        }
    }
    // Правило gs: побайтно равный — кривая серого.
    assert_eq!(
        at(&icc_page(GREY, 1, "0"), true, Bits::Eight, true),
        [0, 0, 0, 255]
    );
    assert_eq!(
        at(&icc_page(GREY, 1, "0.5"), true, Bits::Eight, true),
        [0, 0, 0, 127]
    );
}

/// Изолированная группа формы `/CS cs` с ExtGState `/A` (`/ca 0.5`) и содержимым `body` на
/// всю страницу; `profile` (словарь и байты) — объект 6.
fn form(cs: &str, body: &str, profile: Option<(&str, &[u8])>) -> Pdf {
    let mut pdf = group_page(cs, "");
    pdf.objects[0] = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
             /Group << /S /Transparency /I true /CS {cs} >> \
             /Resources << /ExtGState << /A << /ca 0.5 >> >> >>"
        ),
        format!("{body} 0 0 72 72 re f").as_bytes(),
    );
    if let Some((dict, bytes)) = profile {
        pdf.objects.push(stream(dict, bytes));
    }
    pdf
}

/// Сцена 4: буфер группы `/DeviceGray` в CMYK устройства — K = 1 − g (ISO 32000-2
/// §11.7.2, §10.4.2.3); `/CS [/ICCBased sGrey]` — своим профилем; `/DeviceCMYK`,
/// `/DeviceRGB` и `[/ICCBased sRGB]` — без изменений. Константы — бриф и `measurements.md`
/// («Синтетика», сцена 4; «Шаг 0 задачи», (4), строки «с4»).
#[test]
fn gray_scene4_group_buffer() {
    let k = |v: u16| [0, 0, 0, v];
    for bpc in [true, false] {
        // 8 бит: буфер серого хранит ⌊0,5·255⌋ = 127, K = 255 − 127 = 128 (отклонение 6
        // «Итога посадки 1»); 16 бит — точно, как `0 0 0 0.5 k`.
        let gray = form("/DeviceGray", "0.5 g", None);
        assert_eq!(at(&gray, bpc, Bits::Eight, false), k(128), "bpc {bpc}");
        assert_eq!(at(&gray, bpc, Bits::Sixteen, false), k(32767), "bpc {bpc}");
        // `/DeviceCMYK` — серое §10.4.2.3, как сейчас: K127, с `/ca 0.5` — K64.
        let cmyk = form("/DeviceCMYK", "0.5 g", None);
        assert_eq!(at(&cmyk, bpc, Bits::Eight, false), k(127), "bpc {bpc}");
        assert_eq!(at(&cmyk, bpc, Bits::Sixteen, false), k(32767), "bpc {bpc}");
        let cmyk_half = form("/DeviceCMYK", "/A gs 0.5 g", None);
        assert_eq!(at(&cmyk_half, bpc, Bits::Eight, false), k(64), "bpc {bpc}");
        // `/ca 0.5`: по стандарту K = ½ · (1 − 0,5) = 0,25 — 0,25·255 = 63,75 → K64 и
        // 0,25·65535 = 16383,75 → K16384; числа строки «с4 /DeviceGray и /DeviceCMYK»
        // (K63, K16383) — округление вниз (отклонение 9 «Итога посадки 1»; повторное
        // ревью, М2).
        let half = form("/DeviceGray", "/A gs 0.5 g", None);
        assert_eq!(
            at(&half, bpc, Bits::Eight, false),
            k(64),
            "ca 0.5, 8 бит, bpc {bpc}"
        );
        for pdf in [&half, &cmyk_half] {
            assert_eq!(
                at(pdf, bpc, Bits::Sixteen, false),
                k(16384),
                "ca 0.5, 16 бит, bpc {bpc}"
            );
        }
        // `/DeviceRGB` и `[/ICCBased sRGB]`: R = G = B = 0,5 → sRGB → ISOcoated (±1 —
        // 8-битный буфер); с `/ca 0.5` — строка «с4 /DeviceRGB» (±1; в 16 битах ±2:
        // ±2 в пластине = ±1 в u до пути K — отклонение 10 «Итога посадки 1»).
        let (full, half8, half16) = if bpc {
            (
                [124, 100, 99, 52],
                [62, 50, 49, 26],
                [15967, 12821, 12683, 6659],
            )
        } else {
            (
                [127, 102, 100, 55],
                [63, 51, 50, 27],
                [16263, 13085, 12927, 7101],
            )
        };
        for (cs, profile) in [
            ("/DeviceRGB", None),
            ("[/ICCBased 6 0 R]", Some(("/N 3", SRGB))),
        ] {
            let what = format!("{cs}, bpc {bpc}");
            let opaque = form(cs, "0.5 g", profile);
            near(at(&opaque, bpc, Bits::Eight, false), full, 1, &what);
            let alpha = form(cs, "/A gs 0.5 g", profile);
            near(at(&alpha, bpc, Bits::Eight, false), half8, 1, &what);
            near(at(&alpha, bpc, Bits::Sixteen, false), half16, 2, &what);
        }
        // `/CS [/ICCBased sGrey]` (байты = `Profiles::gray`) — своим профилем: 8 бит — числа
        // сцены 3 (±1 — 8-битный буфер); 16 бит — константа нейтрального sGrey 0,5
        // ([`GREY_HALF_16`], ±2 — отклонение 10).
        let grey = form("[/ICCBased 6 0 R]", "0.5 g", Some(("/N 1", GREY)));
        near(at(&grey, bpc, Bits::Eight, false), full, 1, "/CS sGrey");
        near(
            at(&grey, bpc, Bits::Sixteen, false),
            if bpc { GREY_HALF_16.0 } else { GREY_HALF_16.1 },
            2,
            &format!("/CS sGrey, 16 бит, bpc {bpc}"),
        );
    }
    // Правило gs: буфер — связь sGrey → выход.
    let gray = form("/DeviceGray", "0.5 g", None);
    assert_eq!(at(&gray, true, Bits::Eight, true), [125, 100, 99, 52]);
}

/// Сцена 5: группа страницы `/CS /DeviceGray` (действует при неиспользуемом `/ca`):
/// DeviceCMYK в неё — §10.4.2.3, RGB и ICCBased (и равный выходному) — связью в sGrey,
/// буфер — K = 1 − g (толкование 10).
#[test]
fn gray_scene5_page_group() {
    let page = |body: &str| {
        let mut pdf = fill(body);
        pdf.page
            .push_str(" /Group << /S /Transparency /CS /DeviceGray >>");
        pdf.resources = "/ExtGState << /U << /ca 0.999 >> >> \
                         /ColorSpace << /O [/ICCBased 5 0 R] >>"
            .into();
        pdf.objects.push(stream("/N 4", ISOCOATED));
        pdf
    };
    for bpc in [true, false] {
        let k = |v: u16| [0, 0, 0, v];
        let cases = [
            ("0.5 g", k(127), 1),
            ("0 0 0 1 k", k(255), 0),
            ("0.2 0.4 0.6 0.1 k", k(118), 1),
            ("0.2 0.7 0.4 rg", k(98), 1),
            ("/O cs 0 0 0 1 scn", k(if bpc { 230 } else { 213 }), 1),
            ("/O cs 0.2 0.4 0.6 0.1 scn", k(if bpc { 95 } else { 93 }), 1),
        ];
        for (body, want, tol) in cases {
            near(
                at(&page(body), bpc, Bits::Eight, false),
                want,
                tol,
                &format!("{body}, bpc {bpc}"),
            );
        }
        // 16 бит: связи — строки «с5/т10» шага 0 (4); ±2 в пластине = ±1 в u до пути K
        // (отклонение 10 «Итога посадки 1») — только у строк, которые точно не сходятся.
        let cases = [
            ("0.5 g", k(32767), 0),
            ("0 0 0 1 k", k(65535), 0),
            ("0.2 0.7 0.4 rg", k(25214), 2),
            (
                "/O cs 0 0 0 1 scn",
                k(if bpc { 58972 } else { 54533 }),
                if bpc { 0 } else { 2 },
            ),
            (
                "/O cs 0.2 0.4 0.6 0.1 scn",
                k(if bpc { 24529 } else { 24043 }),
                0,
            ),
        ];
        for (body, want, tol) in cases {
            let what = format!("{body}, bpc {bpc}, 16 бит");
            near(at(&page(body), bpc, Bits::Sixteen, false), want, tol, &what);
        }
        // `0.2 0.4 0.6 0.1 k` в 16 битах: константы нет — по §10.4.2.3 серое 0,538, как
        // `0.538 g` той же группы.
        assert_eq!(
            at(&page("0.2 0.4 0.6 0.1 k"), bpc, Bits::Sixteen, false),
            at(&page("0.538 g"), bpc, Bits::Sixteen, false),
            "§10.4.2.3, bpc {bpc}"
        );
    }
    // Без группы ICCBased, равный выходному, — тождество при переводе в устройство.
    let mut direct = fill("/O cs 0 0 0 1 scn");
    direct.resources = "/ColorSpace << /O [/ICCBased 5 0 R] >>".into();
    direct.objects.push(stream("/N 4", ISOCOATED));
    assert_eq!(at(&direct, true, Bits::Eight, false), [0, 0, 0, 255]);
    // Правило gs: связи выход → sGrey → выход.
    assert_eq!(
        at(&page("0 0 0 1 k"), true, Bits::Eight, true),
        [195, 172, 156, 209]
    );
    assert_eq!(
        at(&page("0.5 g"), true, Bits::Eight, true),
        [125, 100, 99, 52]
    );
}

/// Правило gs (`gray_curve`) — прежние числа кривой: сцена 1 при P в 16 битах.
#[test]
fn gray_curve_switch_keeps_gs() {
    let want = [65307, 64003, 48981, 32653, 16327, 1304];
    for (g, k) in ["0", "0.02", "0.25", "0.5", "0.75", "0.98"]
        .iter()
        .zip(want)
    {
        let got = at(
            &fill(&format!("/Perceptual ri {g} g")),
            true,
            Bits::Sixteen,
            true,
        );
        assert_eq!(got, [0, 0, 0, k], "{g} g");
    }
    let got = at(&fill("0.98 g"), true, Bits::Sixteen, true);
    assert_eq!(got, [0, 0, 0, 1308], "0.98 g при R");
}

/// Счёт Ц1: точный под-счёт и «первое событие» на глубине рендера; записи — с числом.
#[test]
fn gray_count() {
    let count = |pdf: &Pdf, bits: Bits| {
        let r = rendered(pdf, true, bits, false);
        let gray = ifpdf_render::ColorKind::Gray.index();
        let texts: Vec<&str> = r.warnings.iter().map(|w| w.text.as_str()).collect();
        let exact = r.spent.color.gray_exact;
        let first = r.spent.color.gray_first;
        assert_eq!(r.spent.color_gs_differs[gray], exact + first);
        for (prefix, n) in [
            (ifpdf_render::GRAY_BY_STANDARD, exact),
            (ifpdf_render::GRAY_FIRST_BY_STANDARD, first),
        ] {
            let record = format!("{prefix}{n}");
            assert_eq!(
                texts.contains(&record.as_str()),
                n > 0,
                "{record}: {texts:?}"
            );
        }
        (exact, first)
    };
    let cases = [
        ("0.5 g", Bits::Eight, (0, 0)),
        ("0.5 g", Bits::Sixteen, (0, 0)),
        ("0.98 g", Bits::Eight, (0, 0)),
        ("0.98 g", Bits::Sixteen, (1, 0)),
        ("/Perceptual ri 0.1 g", Bits::Eight, (1, 0)),
        ("/Perceptual ri 0.5 g", Bits::Eight, (0, 1)),
        ("/Perceptual ri 0.5 g", Bits::Sixteen, (1, 0)),
        ("/Perceptual ri 0 g", Bits::Eight, (0, 1)),
    ];
    for (body, bits, want) in cases {
        assert_eq!(count(&fill(body), bits), want, "{body}, {bits:?}");
    }
    // Два рисования — два события.
    let two = Pdf::new("0 0 72 72", "0.98 g 0 0 9 9 re f 0 0 9 9 re f");
    assert_eq!(count(&two, Bits::Sixteen), (2, 0));
    // Изображение DeviceGray 8 бит, все 256 тонов, при R в 8 битах — 0.
    let mut image = Pdf::new("0 0 72 72", "q 72 0 0 72 0 0 cm /I Do Q");
    image.resources = "/XObject << /I 5 0 R >>".into();
    let samples: Vec<u8> = (0..=255).collect();
    image.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &samples,
    ));
    assert_eq!(count(&image, Bits::Eight), (0, 0));
    assert_eq!(count(&image, Bits::Sixteen), (1, 0));
    // Группа `/DeviceGray`: перевод буфера — одно событие на `Do`.
    assert_eq!(
        count(&group_page("/DeviceGray", "0.5 g"), Bits::Eight),
        (1, 0)
    );
    // Правило gs — счёта нет.
    let r = rendered(&fill("/Perceptual ri 0.1 g"), true, Bits::Eight, true);
    assert_eq!((r.spent.color.gray_exact, r.spent.color.gray_first), (0, 0));
}

/// Страницы со счётом Ц1 для A10 и A11 (посадка 1): заливки при P и R, изображение
/// DeviceGray 8 бит, группа `/DeviceGray` с серым и DeviceCMYK, `B` и плашка с запасным
/// DeviceGray при P.
fn gray_pages() -> Vec<(&'static str, Pdf)> {
    let fills = Pdf::new(
        "0 0 72 72",
        "/Perceptual ri 0.5 g 0 0 36 36 re f 0.1 g 36 0 36 36 re f \
         /RelativeColorimetric ri 0.98 g 0 36 36 36 re f 0.5625 g 36 36 36 36 re f",
    );
    let mut image = Pdf::new("0 0 72 72", "q 72 0 0 72 0 0 cm /I Do Q");
    image.resources = "/XObject << /I 5 0 R >>".into();
    let samples: Vec<u8> = (0..=255).collect();
    image.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &samples,
    ));
    let mut spot = Pdf::new(
        "0 0 72 72",
        "/Perceptual ri /S cs 0.6 scn 0 0 72 40 re f 0.5 g 0 40 72 32 re f",
    );
    spot.resources = "/ColorSpace << /S [/Separation /Spot /DeviceGray << /FunctionType 2 \
                      /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>"
        .into();
    vec![
        ("заливки", fills),
        ("изображение", image),
        ("группа серое", group_page("/DeviceGray", "0.5 g")),
        (
            "группа CMYK",
            group_page("/DeviceGray", "0.2 0.4 0.6 0.1 k"),
        ),
        (
            "B",
            Pdf::new("0 0 72 72", "0.98 g 0.5 G 6 w 10 10 50 50 re B"),
        ),
        ("плашка", spot),
    ]
}

/// A10 (посадка 1): пластины и `Spent` (кроме `memory`), в том числе `color_gs_differs` и
/// `color.gray_*`, — от полос (`band_rows` 1, 2, 3, 7), потоков (1 и 18) и проходов
/// (`render_rows`, `pass_rows` = ⌈H/3⌉) не зависят; счёт Ц1 > 0 хоть на одной глубине.
#[test]
fn gray_count_bands_and_passes() {
    bands_and_passes(gray_pages(), ifpdf_render::ColorKind::Gray);
}

/// A10 для страниц `pages` и вида `kind`: пластины, `Spent` (кроме `memory`) и записи от
/// полос, потоков и проходов не зависят; счёт вида > 0 хоть на одной глубине.
fn bands_and_passes(pages: Vec<(&'static str, Pdf)>, kind: ifpdf_render::ColorKind) {
    bands_and_passes_kinds(pages, &[kind]);
}

/// [`bands_and_passes`] with the count of every kind of `kinds` > 0 at one depth at least, from
/// the same renders.
fn bands_and_passes_kinds(pages: Vec<(&'static str, Pdf)>, kinds: &[ifpdf_render::ColorKind]) {
    for (name, pdf) in pages {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut counted = vec![0; kinds.len()];
        for bits in [Bits::Eight, Bits::Sixteen] {
            let mut options = Options::new(72);
            options.bits = bits;
            let one = render(&doc, &page, &options).unwrap();
            for (c, kind) in counted.iter_mut().zip(kinds) {
                *c += one.spent.color_gs_differs[kind.index()];
            }
            let mut want = one.spent;
            want.memory = 0;
            for threads in [1, 18] {
                for rows in [1, 2, 3, 7] {
                    let mut banded = options.clone();
                    banded.band_rows = rows;
                    banded.threads = threads;
                    let got = render(&doc, &page, &banded).unwrap();
                    let mut spent = got.spent;
                    spent.memory = 0;
                    let what = format!("{name} {bits:?}, полосы {rows}, потоков {threads}");
                    assert!(got.plates == one.plates, "{what}: пластины");
                    assert_eq!(spent, want, "{what}: Spent");
                    assert_eq!(got.warnings, one.warnings, "{what}: записи");
                }
            }
            let mut passes = options.clone();
            passes.pass_rows = 72u32.div_ceil(3);
            let mut n = 0;
            let rows = ifpdf_render::render_rows(&doc, &page, &passes, &mut |_, _| {
                n += 1;
                Ok(())
            })
            .unwrap();
            assert_eq!(n, 3, "{name}: проходов");
            let mut spent = rows.spent;
            spent.memory = 0;
            assert_eq!(spent, want, "{name} {bits:?}: Spent проходами");
            assert_eq!(
                rows.warnings, one.warnings,
                "{name} {bits:?}: записи проходами"
            );
        }
        for (c, kind) in counted.iter().zip(kinds) {
            assert!(*c > 0, "{name}: count {} 0 at both depths", kind.name());
        }
    }
}

/// A11: два рендера одного входа в процессе и `threads` 1 против 18 — пластины и счёт
/// видов побайтно равны; счёт вида `kind` > 0 хоть на одной глубине (детерминизм между
/// процессами — `measurements.md`, A11 посадок).
fn deterministic(name: &str, pdf: &Pdf, kind: ifpdf_render::ColorKind) {
    deterministic_with(name, pdf, &[kind], || Options::new(72));
}

/// [`deterministic`] with the options of `base` (its `bits`, `threads`, `band_rows` are set
/// here) and the count of every kind of `kinds` > 0 at one depth at least.
fn deterministic_with(
    name: &str,
    pdf: &Pdf,
    kinds: &[ifpdf_render::ColorKind],
    base: impl Fn() -> Options,
) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut counted = vec![0; kinds.len()];
    for bits in [Bits::Eight, Bits::Sixteen] {
        let mut options = base();
        options.bits = bits;
        let a = render(&doc, &page, &options).unwrap();
        let b = render(&doc, &page, &options).unwrap();
        options.threads = 18;
        options.band_rows = 5;
        let c = render(&doc, &page, &options).unwrap();
        for (n, kind) in counted.iter_mut().zip(kinds) {
            *n += a.spent.color_gs_differs[kind.index()];
        }
        // Строка для сверки двух процессов (A11): тот же тест, запущенный дважды с
        // `--nocapture`, печатает те же строки.
        let digest = format!("{:?} {:?}", a.plates, a.spent.color_gs_differs);
        println!(
            "A11 {name} {bits:?} links {} {}",
            a.spent.color.links,
            gsref::hex(&gsref::sha256(digest.as_bytes()))
        );
        for (got, what) in [(&b, "повтор"), (&c, "18 потоков")] {
            assert!(got.plates == a.plates, "{name} {bits:?} {what}: пластины");
            assert_eq!(
                got.spent.color_gs_differs, a.spent.color_gs_differs,
                "{name} {bits:?} {what}: счёт"
            );
        }
    }
    for (n, kind) in counted.iter().zip(kinds) {
        assert!(*n > 0, "{name}: count {} 0 at both depths", kind.name());
    }
}

/// A11 (посадка 1): три страницы со счётом Ц1.
#[test]
fn gray_count_deterministic() {
    for (name, pdf) in gray_pages().into_iter().take(3) {
        deterministic(name, &pdf, ifpdf_render::ColorKind::Gray);
    }
}

/// A11 (посадка 2): три сцены со счётом Ц2 и Ц3 — заливки Lab D65, изображение CalRGB D65
/// 8 бит, плашка с запасным Lab D65 (эквивалент — при регистрации краски).
#[test]
fn lab_cal_count_deterministic() {
    use ifpdf_render::ColorKind;
    let lab = space_page(LAB_D65, "30 20 -60");
    let mut image = Pdf::new("0 0 72 72", "q 72 0 0 72 0 0 cm /I Do Q");
    image.resources = "/XObject << /I 5 0 R >>".into();
    let samples: Vec<u8> = (0..16 * 16 * 3).map(|i| (i * 7 % 256) as u8).collect();
    image.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace [/CalRGB << \
         /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 \
         0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>] /BitsPerComponent 8",
        &samples,
    ));
    let mut spot = Pdf::new("0 0 72 72", "/S cs 0.7 scn 0 0 72 72 re f");
    spot.resources = format!(
        "/ColorSpace << /S [/Separation /SpotL {LAB_D65} << /FunctionType 2 /Domain [0 1] \
         /C0 [100 0 0] /C1 [30 20 -60] /N 1 >>] >>"
    );
    deterministic("заливки Lab D65", &lab, ColorKind::LabWhite);
    deterministic("изображение CalRGB D65", &image, ColorKind::Cal);
    deterministic("плашка с запасным Lab D65", &spot, ColorKind::LabWhite);
}

/// Шаг 2 посадки 1: рисование `B` (заливка и обводка одним `Sink::paint`) — одно событие
/// цвета, даже если обе краски расходятся с кривой gs; две отдельные закраски — два. Текст
/// Type 3: глифы одного показа рисуют своими `Sink::paint` — событие на глиф.
#[test]
fn gray_event_is_one_paint() {
    let count = |pdf: &Pdf| {
        rendered(pdf, true, Bits::Sixteen, false)
            .spent
            .color
            .gray_exact
    };
    // 0.98 расходится с кривой в 16 битах при R (K 1310 против 1308; сцена 1).
    assert_eq!(
        count(&Pdf::new("0 0 72 72", "0.98 g 0.98 G 4 w 10 10 50 50 re B")),
        1
    );
    assert_eq!(
        count(&Pdf::new("0 0 72 72", "0.98 g 0.98 G 4 w 10 10 50 50 re b")),
        1
    );
    assert_eq!(
        count(&Pdf::new(
            "0 0 72 72",
            "0.98 g 0.98 G 4 w 10 10 50 50 re f 10 10 50 50 re S"
        )),
        2
    );
    // Type 3: глиф `d1` закрашивает текущим цветом текста; показ двух глифов.
    let mut text = Pdf::new("0 0 72 72", "0.98 g BT /F 10 Tf 10 10 Td (aa) Tj ET");
    text.resources = "/Font << /F 5 0 R >>".into();
    text.objects.push(
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
          /CharProcs << /a 6 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 \
          /LastChar 97 /Widths [10] >>"
            .to_vec(),
    );
    text.objects
        .push(stream("", b"10 0 0 0 10 10 d1 0 0 10 10 re f"));
    assert_eq!(count(&text), 2, "Type 3: глиф — свой Sink::paint");
}

// ---- Посадка 2: Lab `/WhitePoint`, CalRGB, CalGray (сцены 7–8) ----

/// Lab с белой D65 сцены 7 (`measurements.md`, «Синтетика»).
const LAB_D65: &str = "[/Lab << /WhitePoint [0.9505 1 1.089] >>]";
/// Lab с белой, точно равной D50 PCS (ICC.1:2022 §7.2.16).
const LAB_D50: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]";

/// Страница с заливкой `fill scn` в пространстве `/L space`.
fn space_page(space: &str, fill: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", &format!("/L cs {fill} scn 0 0 72 72 re f"));
    pdf.resources = format!("/ColorSpace << /L {space} >>");
    pdf
}

/// Рендер с компенсацией `bpc`, разрядностью `bits` и набором видов `kinds`: C, M, Y, K в
/// центре и счёт видов S1-50.
fn center_kinds(
    pdf: &Pdf,
    bpc: bool,
    bits: Bits,
    kinds: ifpdf_color::ColorGs,
) -> ([u16; 4], [u64; ifpdf_color::COLOR_KINDS]) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    options.color_gs = kinds;
    let rendered = render(&doc, &page, &options).unwrap_or_else(|e| panic!("рендер: {e}"));
    (cmyk_at(&rendered, 36, 36), rendered.spent.color_gs_differs)
}

/// Сцена со значением, ожиданиями обеих ветвей BPC и прежним числом (правило gs, с BPC).
struct Scene {
    space: &'static str,
    fill: &'static str,
    with_bpc: [u16; 4],
    without_bpc: [u16; 4],
    gs: [u16; 4],
}

/// Сцены по стандарту и по правилу gs вида `kind` (бриф S1-50, посадка 2): 8 бит — константы
/// с допуском ±1 уровень (к «Lab D50 с пересчитанными значениями»), обе ветви BPC; правило
/// gs (вид в наборе, BPC) — прежнее число точно, счёт вида 0. Счёт вида по стандарту — 1,
/// если значение по стандарту ≠ значению gs той же ветви на глубине рендера, иначе 0;
/// 16 бит ≫ 8 — то же, что 8 бит (путь K: 8-битная пластина — старший байт cv).
fn check_scenes(scenes: &[Scene], kind: ifpdf_color::ColorKind) {
    use ifpdf_color::ColorGs;
    let gs_set = ColorGs::NONE.with(kind);
    for scene in scenes {
        let pdf = space_page(scene.space, scene.fill);
        let what = format!("{} {}", scene.space, scene.fill);
        for bpc in [true, false] {
            let want = if bpc {
                scene.with_bpc
            } else {
                scene.without_bpc
            };
            let (got, counts) = center_kinds(&pdf, bpc, Bits::Eight, ColorGs::NONE);
            near(got, want, 1, &format!("{what}, bpc {bpc}"));
            let (gs, gs_counts) = center_kinds(&pdf, bpc, Bits::Eight, gs_set);
            if bpc {
                assert_eq!(gs, scene.gs, "{what}: правило gs");
            }
            assert_eq!(gs_counts[kind.index()], 0, "{what}: счёт с видом в наборе");
            assert_eq!(
                counts[kind.index()],
                u64::from(got != gs),
                "{what}, bpc {bpc}: счёт"
            );
            let (got16, counts16) = center_kinds(&pdf, bpc, Bits::Sixteen, ColorGs::NONE);
            let (gs16, _) = center_kinds(&pdf, bpc, Bits::Sixteen, gs_set);
            assert_eq!(got16.map(|v| v >> 8), got, "{what}, bpc {bpc}: 16 бит ≫ 8");
            assert_eq!(
                counts16[kind.index()],
                u64::from(got16 != gs16),
                "{what}, bpc {bpc}: счёт 16 бит"
            );
        }
    }
}

/// Сцена 7: Lab с белой D65 — L\*a\*b\* → XYZ по белой (ISO 32000-2 §8.6.5.4), линейный
/// Bradford к D50 (ICC.1:2022 §6.2.1, прил. E), связь Lab D50 → выход. Lab D50 по стандарту
/// (`s150_std.py`): (30, 20, −60) → 28,856 10,996 −61,653; (50, 60, −60) → 49,426 54,550
/// −60,537; (70, −50, 50) → 70,094 −45,755 49,143; нейтрали остаются нейтралями. Правило gs
/// (`lab_white`) — значения как Lab D50.
#[test]
fn lab_white_point_scene7() {
    let scene = |fill, with_bpc, without_bpc, gs| Scene {
        space: LAB_D65,
        fill,
        with_bpc,
        without_bpc,
        gs,
    };
    check_scenes(
        &[
            scene(
                "30 20 -60",
                [255, 187, 0, 0],
                [255, 188, 0, 0],
                [249, 203, 0, 0],
            ),
            scene(
                "50 60 -60",
                [152, 188, 0, 0],
                [155, 193, 0, 0],
                [145, 192, 0, 0],
            ),
            scene(
                "70 -50 50",
                [159, 0, 222, 0],
                [162, 0, 230, 0],
                [164, 0, 225, 0],
            ),
            scene(
                "50 0 0",
                [130, 105, 104, 62],
                [133, 108, 106, 66],
                [130, 105, 104, 62],
            ),
            scene("100 0 0", [0; 4], [0; 4], [0; 4]),
        ],
        ifpdf_color::ColorKind::LabWhite,
    );
}

/// Посадка 2: белая `[0.96422 1 0.82521]` — не D50 точно (допуска «почти D50» нет, решение
/// координатора 9): Bradford, как у любой белой. Lab D50 по стандарту для (30, 20, −60) —
/// 29,9988 19,9916 −60,0015 (`s150_std.py`, `lab_std`): сдвиг против D50 −0,0012 −0,0084
/// −0,0015. В 16 битах пластины = Lab D50 с пересчитанными значениями (±2: значения — до
/// четырёх знаков) и ≠ тем же значениям как Lab D50; белая, точно равная D50, — короткий
/// путь (= значения как Lab D50, без счёта).
#[test]
fn lab_near_d50_is_adapted() {
    use ifpdf_color::{ColorGs, ColorKind};
    let near_d50 = "[/Lab << /WhitePoint [0.96422 1 0.82521] >>]";
    for bpc in [true, false] {
        let (got, counts) = center_kinds(
            &space_page(near_d50, "30 20 -60"),
            bpc,
            Bits::Sixteen,
            ColorGs::NONE,
        );
        let (recomputed, _) = center_kinds(
            &space_page(LAB_D50, "29.9988 19.9916 -60.0015"),
            bpc,
            Bits::Sixteen,
            ColorGs::NONE,
        );
        near(got, recomputed, 2, &format!("почти D50, bpc {bpc}"));
        let (as_d50, d50_counts) = center_kinds(
            &space_page(LAB_D50, "30 20 -60"),
            bpc,
            Bits::Sixteen,
            ColorGs::NONE,
        );
        assert_ne!(
            got, as_d50,
            "почти D50, bpc {bpc}: Bradford, не короткий путь"
        );
        assert_eq!(counts[ColorKind::LabWhite.index()], 1, "bpc {bpc}");
        assert_eq!(d50_counts[ColorKind::LabWhite.index()], 0, "D50, bpc {bpc}");
    }
}

/// Сцена 8, γ 2,2: CalRGB и CalGray по стандарту — профиль v4.4 с точной гаммой и
/// Bradford (ISO 32000-2 §8.6.5.2–§8.6.5.3 → ICC.1:2022). Lab D50 (`s150_std.py`): CalRGB
/// D65 (0,2 0,7 0,4) → 65,092 −49,950 29,136; (1 0 0) → 54,285 80,832 69,909; нейтрали →
/// 53,775 0 0; D50 — те же Lab ± 0,01. Правило gs (`cal`) — CAT02 и γ ⌊γ·256⌋/256: прежние
/// числа (CalGray 0,5 с BPC — C123, модель «сейчас» даёт C124: не вход lcms, а связь —
/// серый профиль γ 563/256 → ISOcoated с BPC даёт C123, Lab D50 того же L — C124; замер
/// lcms, `measurements.md`, «Посадка 2»).
#[test]
fn cal_scene8() {
    const RGB_D65: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] \
        /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>]";
    const RGB_D50: &str = "[/CalRGB << /WhitePoint [0.9642 1 0.8249] /Gamma [2.2 2.2 2.2] \
        /Matrix [0.4361 0.2225 0.0139 0.3851 0.7169 0.0971 0.1431 0.0606 0.7141] >>]";
    const GRAY_D65: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";
    const GRAY_D50: &str = "[/CalGray << /WhitePoint [0.9642 1 0.8249] /Gamma 2.2 >>]";
    let scene = |space, fill, with_bpc, without_bpc, gs| Scene {
        space,
        fill,
        with_bpc,
        without_bpc,
        gs,
    };
    let neutral = [124, 99, 98, 50];
    let neutral_without = [126, 101, 100, 54];
    check_scenes(
        &[
            scene(
                RGB_D65,
                "0.2 0.7 0.4",
                [183, 0, 191, 0],
                [187, 0, 197, 0],
                [183, 0, 193, 0],
            ),
            scene(
                RGB_D65,
                "1 0 0",
                [0, 235, 249, 0],
                [0, 232, 255, 0],
                [0, 235, 250, 0],
            ),
            scene(RGB_D65, "0.5 0.5 0.5", neutral, neutral_without, neutral),
            scene(GRAY_D65, "0.5", neutral, neutral_without, [123, 99, 98, 50]),
            scene(
                RGB_D50,
                "0.2 0.7 0.4",
                [183, 0, 191, 0],
                [187, 0, 197, 0],
                [183, 0, 191, 0],
            ),
            scene(
                RGB_D50,
                "1 0 0",
                [0, 235, 249, 0],
                [0, 232, 255, 0],
                [0, 235, 249, 0],
            ),
            scene(RGB_D50, "0.5 0.5 0.5", neutral, neutral_without, neutral),
            scene(GRAY_D50, "0.5", neutral, neutral_without, [123, 99, 98, 50]),
        ],
        ifpdf_color::ColorKind::Cal,
    );
}

/// Посадка 2, эквивалент Lab-запасного (ревьюер Ж7, адвокат М8; М6 ревьюера): плашка с
/// запасным Lab D65 и тоном 1 → (30, 20, −60) — эквивалент тем же правилом, что рисование:
/// = эквиваленту плашки с запасным Lab D50 и пересчитанными значениями; константы шага 0
/// (`measurements.md`, «Шаг 0 задачи», (4), «п2 эквивалент»): frac C32760 M24082 без BPC,
/// C32722 M23986 с BPC (cv C65535 M48175 и C65459 M47983); счёт Ц2 — 1 на регистрацию
/// краски.
#[test]
fn lab_alternate_equivalent() {
    use ifpdf_color::{ColorGs, ColorKind};
    let spot = |alternate: &str, c1: &str| {
        let mut pdf = Pdf::new("0 0 72 72", "/S cs 1 scn 0 0 72 72 re f");
        pdf.resources = format!(
            "/ColorSpace << /S [/Separation /SpotL {alternate} << /FunctionType 2 \
             /Domain [0 1] /C0 [100 0 0] /C1 [{c1}] /N 1 >>] >>"
        );
        pdf
    };
    let equivalent = |pdf: &Pdf, bpc: bool, kinds: ColorGs| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = Options::new(72);
        options.bpc = bpc;
        options.color_gs = kinds;
        let rendered = render(&doc, &page, &options).unwrap_or_else(|e| panic!("рендер: {e}"));
        let plane = rendered
            .plates
            .planes
            .iter()
            .find(|plane| plane.name.as_bytes() == b"SpotL")
            .expect("плоскость SpotL");
        (plane.equivalent, rendered.spent.color_gs_differs)
    };
    for (bpc, want) in [(false, [32760, 24082, 0, 0]), (true, [32722, 23986, 0, 0])] {
        let (got, counts) = equivalent(&spot(LAB_D65, "30 20 -60"), bpc, ColorGs::NONE);
        let (recomputed, _) = equivalent(
            &spot(LAB_D50, "28.8558 10.9962 -61.6533"),
            bpc,
            ColorGs::NONE,
        );
        let got = got.expect("эквивалент");
        near(got, want, 1, &format!("эквивалент SpotL, bpc {bpc}"));
        assert_eq!(
            Some(got),
            recomputed,
            "bpc {bpc}: = Lab D50 с пересчитанными"
        );
        assert_eq!(counts[ColorKind::LabWhite.index()], 1, "bpc {bpc}");
        let (gs, gs_counts) = equivalent(
            &spot(LAB_D65, "30 20 -60"),
            bpc,
            ColorGs::NONE.with(ColorKind::LabWhite),
        );
        let (as_d50, _) = equivalent(&spot(LAB_D50, "30 20 -60"), bpc, ColorGs::NONE);
        assert_eq!(gs, as_d50, "bpc {bpc}: правило gs — значения как Lab D50");
        assert_eq!(gs_counts[ColorKind::LabWhite.index()], 0, "bpc {bpc}");
    }
}

/// Посадка 2, бомба: страница с 10⁴ Lab с разными `/WhitePoint` и 10⁴ CalRGB с разными
/// белыми (у каждого свой профиль и свой двойник gs). Профили и связи — в прежнем пределе
/// `links` (связи двойника — в том же счёте): `Ok` или `render.limit` `links`; время по
/// стандарту — не больше 1,5 времени правил gs (виды Ц2, Ц3 в наборе — прежний код; замер
/// 1,17 под нагрузкой). Срок «≤ 5 с» прежний код не держит (связь CalRGB → ISOcoated с
/// точным предрасчётом lcms — ~0,2 с, 128 связей — ~28 с; `measurements.md`, «Посадка 2»,
/// Б5) — срок брифа заменён этим (решение координатора 1, остановка `88282fc`).
/// Release, по одному:
///
/// ```sh
/// cargo test --release -p ifpdf-render --test color_standard -- --ignored lab_cal_bomb
/// ```
#[test]
#[ignore]
fn lab_cal_bomb() {
    use ifpdf_render::Error;
    const N: usize = 10_000;
    let mut spaces = String::new();
    let mut content = String::new();
    for i in 0..N {
        let x = 0.9 + i as f64 * 1e-5;
        spaces.push_str(&format!(
            "/L{i} [/Lab << /WhitePoint [{x:.5} 1 1.089] >>] /C{i} [/CalRGB << /WhitePoint \
             [{x:.5} 1 1.089] /Gamma [2.2 2.2 2.2] >>] "
        ));
        content.push_str(&format!(
            "/L{i} cs 30 20 -60 scn 0 0 1 1 re f /C{i} cs 0.2 0.7 0.4 scn 0 0 1 1 re f\n"
        ));
    }
    let mut pdf = Pdf::new("0 0 72 72", &content);
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut times = Vec::new();
    for (bits, kinds) in [
        (Bits::Eight, ifpdf_color::ColorGs::NONE),
        (Bits::Eight, ifpdf_color::ColorGs::all_gs()),
        (Bits::Sixteen, ifpdf_color::ColorGs::NONE),
    ] {
        let mut options = Options::new(72);
        options.bits = bits;
        options.color_gs = kinds;
        let start = std::time::Instant::now();
        let result = render(&doc, &page, &options);
        let spent = start.elapsed();
        match &result {
            Ok(rendered) => assert!(rendered.spent.color.links <= 128),
            Err(Error::Limit { what, .. }) => assert_eq!(*what, "links", "{bits:?}"),
            Err(e) => panic!("{bits:?}: ждали Ok или render.limit, вышло {e}"),
        }
        eprintln!("{bits:?} {kinds:?}: {spent:?}");
        times.push(spent.as_secs_f64());
    }
    assert!(times[0] <= 1.5 * times[1], "по стандарту {times:?}");
}

// ---- Посадка 3: намерение на `Do` (Ц4), неизвестное `/Intent`, Indexed и OPM ----

/// Цвет сцены 6 (`measurements.md`, «Синтетика», сцена 6; «Посадка 3», шаг 0).
const SCENE6: &str = "0.15 0.55 0.85 rg";

/// Рендер с компенсацией `bpc`, разрядностью `bits` и набором профилей `profiles`
/// (`None` — умолчание).
fn render_set(
    pdf: &Pdf,
    bpc: bool,
    bits: Bits,
    profiles: Option<&ifpdf_render::Profiles>,
) -> ifpdf_render::Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    if let Some(profiles) = profiles {
        options.profiles = profiles.clone();
    }
    render(&doc, &page, &options).unwrap_or_else(|e| panic!("рендер: {e}"))
}

/// Допуск перевода буфера группы против того же цвета прямо: 8 бит — уровень 8-битного
/// буфера (±1); 16 бит — 16 уровней (`measurements.md`, (4) шага 0, строка «п3 … в
/// изолированной группе /DeviceRGB»: цепочка с 16-битным буфером — до 16 уровней).
fn buffer_tol(bits: Bits) -> u16 {
    if bits == Bits::Sixteen { 16 } else { 1 }
}

/// Значение по глубине: 8 бит — `eight`, 16 бит — `sixteen`.
fn by_bits(bits: Bits, eight: [u16; 4], sixteen: [u16; 4]) -> [u16; 4] {
    if bits == Bits::Sixteen {
        sixteen
    } else {
        eight
    }
}

/// Страница сцены 6 (а): `/{ri} ri`, затем изолированная группа формы `/CS cs` с цветом
/// сцены 6.
fn intent_group(cs: &str, ri: &str) -> Pdf {
    let mut pdf = group_page(cs, SCENE6);
    pdf.content = format!("/{ri} ri /F Do").into_bytes();
    pdf
}

/// RGB-профиль, не равный sRGB (`WideGamutCompat-v4.icc`, фикстура `ifpdf-color`, CC0).
const WIDE: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");

/// Набор умолчания с RGB = [`WIDE`]: ICCBased sRGB файла при нём — профиль файла, а не
/// RGB набора (байты не равны `Profiles::rgb`).
fn wide_set() -> ifpdf_render::Profiles {
    use std::sync::Arc;
    ifpdf_render::Profiles::new(
        Arc::from(GREY),
        Arc::from(WIDE),
        Arc::from(ISOCOATED),
        Arc::from(ISOCOATED),
    )
}

/// Страница сцены 6 под `/{ri} ri` в пространстве `/G [/ICCBased 5 0 R]` (sRGB объектом
/// 5): заливка `0.15 0.55 0.85 scn` прямо или (`group`) в изолированной группе формы с
/// `/CS [/ICCBased 5 0 R]` — цвет в пространстве группы, буфер переводит только `Do`.
fn icc_scene6(ri: &str, group: bool) -> Pdf {
    let space = "/ColorSpace << /G [/ICCBased 5 0 R] >>";
    let body = "/G cs 0.15 0.55 0.85 scn 0 0 72 72 re f";
    let content = if group { "/F Do" } else { body };
    let mut pdf = Pdf::new("0 0 72 72", &format!("/{ri} ri {content}"));
    pdf.resources = space.into();
    pdf.objects.push(stream("/N 3", SRGB));
    if group {
        pdf.resources.push_str(" /XObject << /F 6 0 R >>");
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Resources << {space} >> \
                 /Group << /S /Transparency /I true /CS [/ICCBased 5 0 R] >>"
            ),
            body.as_bytes(),
        ));
    }
    pdf
}

/// Страница с изображением 1 × 1 DeviceRGB (`samples`, `bits` бит) на всю страницу под
/// `/{ri} ri`, со `/SMask` 1 × 1 уровня `alpha`; `intent` — `/Intent` изображения, `matte` —
/// `/Matte` маски (ISO 32000-2 §11.6.5.3: ключ словаря мягкой маски-изображения).
fn smask_image(ri: &str, samples: &[u8], bits: u8, alpha: u8, intent: &str, matte: bool) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", &format!("/{ri} ri q 72 0 0 72 0 0 cm /I Do Q"));
    pdf.resources = "/XObject << /I 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
             /BitsPerComponent {bits} /SMask 6 0 R /Intent /{intent}"
        ),
        samples,
    ));
    let matte = if matte { " /Matte [0 0 0]" } else { "" };
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8{matte}"
        ),
        &[alpha],
    ));
    pdf
}

/// Записи вида Ц4 рендера.
fn intent_do_records(rendered: &ifpdf_render::Rendered) -> usize {
    rendered
        .warnings
        .iter()
        .filter(|w| w.text.starts_with(ifpdf_render::INTENT_DO_BY_STANDARD))
        .count()
}

/// Сцена 6, (8 бит, 16 бит) sRGB (0.15 0.55 0.85) → ISOcoated при P (`measurements.md`,
/// «Посадка 3», шаг 0, lcms).
const SCENE6_P: ([u16; 4], [u16; 4]) = ([193, 88, 0, 0], [49522, 22535, 130, 0]);

/// То же при R: с BPC или без (`measurements.md`, «Посадка 3», шаг 0, lcms).
fn scene6_r(bpc: bool) -> ([u16; 4], [u16; 4]) {
    if bpc {
        ([197, 88, 0, 0], [50572, 22783, 30, 0])
    } else {
        ([203, 91, 0, 0], [52026, 23327, 36, 0])
    }
}

/// Цвет сцены 6 прямо под `/{ri} ri` набором умолчания: C, M, Y, K в центре.
fn scene6_direct(ri: &str, bpc: bool, bits: Bits) -> [u16; 4] {
    let pdf = fill(&format!("/{ri} ri {SCENE6}"));
    cmyk_at(&render_set(&pdf, bpc, bits, None), 36, 36)
}

/// Группа сцены 6 рендера `got`: значение — `want` по глубине и `same` (тот же цвет прямо)
/// с допуском буфера группы; счёт Ц4 > 0 и одна запись вида — только при `perceptual`.
fn intent_check(
    got: &ifpdf_render::Rendered,
    bits: Bits,
    want: ([u16; 4], [u16; 4]),
    same: [u16; 4],
    perceptual: bool,
    what: &str,
) {
    let tol = buffer_tol(bits);
    let value = cmyk_at(got, 36, 36);
    near(value, by_bits(bits, want.0, want.1), tol, what);
    near(value, same, tol, &format!("{what}: = прямо"));
    let count = got.spent.color_gs_differs[ifpdf_render::ColorKind::IntentDo.index()];
    assert_eq!(count > 0, perceptual, "{what}: счёт Ц4 {count}");
    assert_eq!(intent_do_records(got), usize::from(perceptual), "{what}");
}

/// Сцена 6, Ц4 (ISO 32000-2 §11.6.6, «Final compositing»; толкование Т1 брифа): буфер
/// группы переводится в родителя намерением состояния на `Do`, группа изображения с
/// `/Matte` — его `/Intent`. Ожидания — `measurements.md`, «Посадка 3», шаг 0 (lcms),
/// и отношение «группа = тот же цвет прямо» с допуском буфера группы; 8 и 16 бит, обе
/// ветви BPC. Под P — счёт Ц4 > 0 и одна запись вида; под R — счёта и записи нет.
#[test]
fn intent_do_scene6() {
    let kind = ifpdf_render::ColorKind::IntentDo;
    let p = SCENE6_P;
    // RGB 38 140 217 при P (изображение сцены 6 (б)).
    let p_image = ([193, 88, 0, 0], [49574, 22649, 108, 0]);
    // ICCBased sRGB группы при RGB набора `WIDE` — профиль файла: буфер переводит связь с
    // профилем файла (а не связь набора), её намерение — тоже состояния на `Do`.
    let wide = wide_set();
    for bits in [Bits::Eight, Bits::Sixteen] {
        let tol = buffer_tol(bits);
        for bpc in [true, false] {
            let direct_p = scene6_direct("Perceptual", bpc, bits);
            let direct_r = scene6_direct("RelativeColorimetric", bpc, bits);
            let icc_p = render_set(&icc_scene6("Perceptual", false), bpc, bits, Some(&wide));
            let r = scene6_r(bpc);
            for (cs, ri, want, same, page, set) in [
                (
                    "[/ICCBased sRGB] профилем файла",
                    "Perceptual",
                    p,
                    cmyk_at(&icc_p, 36, 36),
                    icc_scene6("Perceptual", true),
                    Some(&wide),
                ),
                (
                    "/DeviceRGB",
                    "Perceptual",
                    p,
                    direct_p,
                    intent_group("/DeviceRGB", "Perceptual"),
                    None,
                ),
                (
                    "/DeviceRGB",
                    "RelativeColorimetric",
                    r,
                    direct_r,
                    intent_group("/DeviceRGB", "RelativeColorimetric"),
                    None,
                ),
            ] {
                let what = format!("группа {cs} под {ri}, {bits:?}, bpc {bpc}");
                let got = render_set(&page, bpc, bits, set);
                intent_check(&got, bits, want, same, ri == "Perceptual", &what);
            }
            // `/Matte [0 0 0]`, `/Intent /Perceptual` под Relative состояния.
            let what = format!("/Matte, /SMask 255, {bits:?}, bpc {bpc}");
            let got = render_set(
                &smask_image(
                    "RelativeColorimetric",
                    &[38, 140, 217],
                    8,
                    255,
                    "Perceptual",
                    true,
                ),
                bpc,
                bits,
                None,
            );
            near(
                cmyk_at(&got, 36, 36),
                by_bits(bits, p_image.0, p_image.1),
                tol,
                &what,
            );
            assert!(
                got.spent.color_gs_differs[kind.index()] > 0,
                "{what}: счёт Ц4"
            );
            assert_eq!(intent_do_records(&got), 1, "{what}");
            // `/SMask` 128: c = m + (c′ − m)/α (ISO 32000-2 §11.6.5.2), m = 0 — то же, что
            // изображение без `/Matte` со значениями c′/α (16 бит: c′·65535/128).
            let what = format!("/Matte, /SMask 128, {bits:?}, bpc {bpc}");
            let premul = [19u8, 70, 109];
            let got = render_set(
                &smask_image("RelativeColorimetric", &premul, 8, 128, "Perceptual", true),
                bpc,
                bits,
                None,
            );
            let straight: Vec<u8> = premul
                .iter()
                .flat_map(|&c| {
                    let v = (f64::from(c) * 65535.0 / 128.0).round().min(65535.0) as u16;
                    v.to_be_bytes()
                })
                .collect();
            let plain = render_set(
                &smask_image(
                    "RelativeColorimetric",
                    &straight,
                    16,
                    128,
                    "Perceptual",
                    false,
                ),
                bpc,
                bits,
                None,
            );
            near(cmyk_at(&got, 36, 36), cmyk_at(&plain, 36, 36), tol, &what);
            assert!(
                got.spent.color_gs_differs[kind.index()] > 0,
                "{what}: счёт Ц4"
            );
        }
    }
}

/// Набор `Profiles::new(sGrey, sRGB, PSO_Uncoated, ISOcoated)`: DeviceCMYK — PSO, выход —
/// ISOcoated.
fn pso_set() -> ifpdf_render::Profiles {
    use std::sync::Arc;
    ifpdf_render::Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(common::PSO),
        Arc::from(ISOCOATED),
    )
}

/// Охрана «как сейчас» посадки 3 (Ц4 меняет перевод буфера, при Relative выход прежний):
/// набор с PSO, ri R, обе ветви BPC. Ожидания — `measurements.md`, (4) шага 0, строки «п3»
/// (lcms): `0.2 0.4 0.6 0.1 k` прямо; то же в изолированной группе `/DeviceRGB` — 8 бит те
/// же (±1: 8-битный буфер группы); фон `1 0 0 0 k`, сверху OPM 1 `0 0 0 0.5 k`. Группа в
/// 16 битах — числа движка до посадки 3 (бриф: «записать его числа и держать их»;
/// `measurements.md`, «Посадка 3», шаг 1): lcms цепочкой без квантования буфера даёт с BPC
/// C16149 M27292 Y38729 K7733 — до 16 уровней от прямого, движок с 16-битным буфером — до 18.
#[test]
fn intent_do_guard_as_now() {
    let set = pso_set();
    let mut opm = Pdf::new(
        "0 0 72 72",
        "1 0 0 0 k 0 0 72 72 re f /O gs 0 0 0 0.5 k 0 0 72 72 re f",
    );
    opm.resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> >>".into();
    let cmyk = "0.2 0.4 0.6 0.1 k";
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [true, false] {
            let at = |pdf: &Pdf| cmyk_at(&render_set(pdf, bpc, bits, Some(&set)), 36, 36);
            let what = format!("{bits:?}, bpc {bpc}");
            let (direct_want, opm_want, group_now) = match (bits, bpc) {
                (Bits::Eight, false) => ([61, 99, 136, 25], [102, 82, 84, 27], None),
                (Bits::Eight, true) => ([63, 106, 151, 30], [108, 88, 89, 33], None),
                (_, false) => (
                    [15799, 25508, 34834, 6447],
                    [26248, 21211, 21719, 6977],
                    Some([15805, 25513, 34833, 6438]),
                ),
                (_, true) => (
                    [16139, 27292, 38733, 7749],
                    [27714, 22587, 23035, 8572],
                    Some([16147, 27293, 38728, 7731]),
                ),
            };
            let direct = at(&fill(cmyk));
            near(direct, direct_want, 1, &format!("{cmyk} прямо, {what}"));
            let group = at(&group_page("/DeviceRGB", cmyk));
            let in_group = format!("{cmyk} в группе /DeviceRGB, {what}");
            match group_now {
                Some(now) => assert_eq!(group, now, "{in_group}: как до посадки 3"),
                None => near(group, direct, 1, &in_group),
            }
            near(at(&opm), opm_want, 1, &format!("OPM 1, {what}"));
        }
    }
}

/// Две малые страницы сцены 6 со счётом Ц4: группа `/DeviceRGB` под P и изображение с
/// `/Matte` и `/Intent /Perceptual`.
fn intent_do_pages() -> Vec<(&'static str, Pdf)> {
    vec![
        ("группа под P", intent_group("/DeviceRGB", "Perceptual")),
        (
            "/Matte под P",
            smask_image(
                "RelativeColorimetric",
                &[19, 70, 109],
                8,
                128,
                "Perceptual",
                true,
            ),
        ),
        ("группа CMYK в маске под P", c4m_ri(true, "Perceptual")),
        ("группа RGB в маске под P", c4m_ri(false, "Perceptual")),
    ]
}

/// A10 (посадка 3): страницы Ц4 — пластины и `Spent` от полос, потоков и проходов не
/// зависят.
#[test]
fn intent_do_count_bands_and_passes() {
    bands_and_passes(intent_do_pages(), ifpdf_render::ColorKind::IntentDo);
}

/// A11 (посадка 3): страницы Ц4 — два рендера и 18 потоков побайтно.
#[test]
fn intent_do_count_deterministic() {
    for (name, pdf) in intent_do_pages() {
        deterministic(name, &pdf, ifpdf_render::ColorKind::IntentDo);
    }
}

/// Изолированная группа формы `/DeviceRGB` с цветом сцены 6 на всю страницу.
fn scene6_group_form() -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
         /Group << /S /Transparency /I true /CS /DeviceRGB >>",
        format!("{SCENE6} 0 0 72 72 re f").as_bytes(),
    )
}

/// Страница, последний оператор содержимого которой — `Do` изображения под `/Perceptual
/// ri` (без `Q`), и печатная аннотация на всю страницу: вид — изолированная группа
/// `/DeviceRGB` с цветом сцены 6. Форма вида лежит и в ресурсах страницы (`/U`, содержимое
/// её не рисует): форма с `/Group` в ресурсах — признак прозрачности, он включает
/// компоновщик (`/Group` самого вида — нет), и буфер группы вида переводится.
fn annotation_after_do() -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", "/Perceptual ri 72 0 0 72 0 0 cm /I Do");
    pdf.page.push_str(" /Annots [7 0 R]");
    pdf.resources = "/XObject << /I 5 0 R /U 6 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8",
        &[255, 0, 0],
    ));
    pdf.objects.push(scene6_group_form());
    pdf.objects.push(
        b"<< /Type /Annot /Subtype /Square /Rect [0 0 72 72] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
    );
    pdf
}

/// Ц4, вид аннотации: вид рисуется от начального состояния, его намерение —
/// RelativeColorimetric (ISO 32000-2 §8.4.1, «Device-independent graphics state
/// parameters»), а не намерение последнего `Do` содержимого страницы: буфер группы вида —
/// под R (= тот же цвет прямо под R), счёта Ц4 и записи вида нет.
#[test]
fn intent_do_annotation_initial() {
    let pdf = annotation_after_do();
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [true, false] {
            let what = format!("вид аннотации после `/I Do` под P, {bits:?}, bpc {bpc}");
            let got = render_set(&pdf, bpc, bits, None);
            let same = scene6_direct("RelativeColorimetric", bpc, bits);
            intent_check(&got, bits, scene6_r(bpc), same, false, &what);
        }
    }
}

/// Страница вложенных `Do`: `/{outer} ri /F1 Do`; форма F1 без группы — `/{inner} ri /F2
/// Do`; F2 — изолированная группа `/DeviceRGB` с цветом сцены 6.
fn nested_do(outer: &str, inner: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", &format!("/{outer} ri /F1 Do"));
    pdf.resources = "/XObject << /F1 5 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
         /Resources << /XObject << /F2 6 0 R >> >>",
        format!("/{inner} ri /F2 Do").as_bytes(),
    ));
    pdf.objects.push(scene6_group_form());
    pdf
}

/// Ц4, вложенные `Do`: буфер группы переводится намерением состояния на её собственном
/// `Do`, а не на `Do` вызвавшей её формы без группы: `/Perceptual ri /F1 Do`, внутри
/// `/RelativeColorimetric ri /F2 Do` — R; обратно — P.
#[test]
fn intent_do_nested() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [true, false] {
            let direct_p = scene6_direct("Perceptual", bpc, bits);
            let direct_r = scene6_direct("RelativeColorimetric", bpc, bits);
            for (outer, inner, want, same) in [
                (
                    "Perceptual",
                    "RelativeColorimetric",
                    scene6_r(bpc),
                    direct_r,
                ),
                ("RelativeColorimetric", "Perceptual", SCENE6_P, direct_p),
            ] {
                let what = format!("F1 под {outer}, F2 под {inner}, {bits:?}, bpc {bpc}");
                let got = render_set(&nested_do(outer, inner), bpc, bits, None);
                intent_check(&got, bits, want, same, inner == "Perceptual", &what);
            }
        }
    }
}

/// Страница с изображением 1 × 1 DeviceRGB 38 140 217 (сцена 6 (в)) под `/Perceptual ri`
/// с `/Intent /{intent}`.
fn intent_image(intent: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", "/Perceptual ri q 72 0 0 72 0 0 cm /I Do Q");
    pdf.resources = "/XObject << /I 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Intent /{intent}"
        ),
        &[38, 140, 217],
    ));
    pdf
}

/// Шаг 2 посадки 3: неизвестное имя `/Intent` изображения — RelativeColorimetric (ISO
/// 32000-2 §8.6.5.8: «shall use the RelativeColorimetric intent by default»), а не
/// намерение состояния; одна запись `pdf.content`, отказа нет. `/Intent /Foo` под
/// `/Perceptual ri` = `/Intent /RelativeColorimetric`; RGB 38 140 217 → ISOcoated при R —
/// C197 M89 с BPC, C203 M91 без (`measurements.md`, «Посадка 3», шаг 0; 16 бит ≫ 8 — то же).
#[test]
fn image_unknown_intent_is_relative() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [true, false] {
            let what = format!("{bits:?}, bpc {bpc}");
            let foo = render_set(&intent_image("Foo"), bpc, bits, None);
            let relative = render_set(&intent_image("RelativeColorimetric"), bpc, bits, None);
            let value = cmyk_at(&foo, 36, 36);
            assert_eq!(value, cmyk_at(&relative, 36, 36), "{what}: /Foo = Relative");
            let want = if bpc {
                [197, 89, 0, 0]
            } else {
                [203, 91, 0, 0]
            };
            let shift = if bits == Bits::Sixteen { 8 } else { 0 };
            near(value.map(|v| v >> shift), want, 1, &what);
            assert!(foo.repairs.is_empty(), "{what}: {:?}", foo.repairs);
            let notes = foo
                .warnings
                .iter()
                .filter(|w| w.code == "pdf.content" && w.text.contains("/Intent"))
                .count();
            assert_eq!(notes, 1, "{what}: {:?}", foo.warnings);
        }
    }
}

/// Шаг 5 посадки 3, сверка Indexed (ISO 32000-2 §8.6.6.3: индекс — ближайшее целое, «0.5
/// values shall be rounded up», вне 0…hival — к краю): `[/Indexed /DeviceCMYK 3 …]`,
/// записи — чистые C, M, Y, K; `0.49`, `0.5`, `1.5`, `2.5`, `3.7`, `-1 sc` — записи 0, 1,
/// 2, 3, 3, 0. Полосы по 12 pt; DeviceCMYK набора — выход (без связи).
#[test]
fn indexed_index_rounding() {
    let values = ["0.49", "0.5", "1.5", "2.5", "3.7", "-1"];
    let entries = [0usize, 1, 2, 3, 3, 0];
    let mut content = String::from("/X cs");
    for (i, v) in values.iter().enumerate() {
        content.push_str(&format!(" {v} sc {} 0 12 72 re f", 12 * i));
    }
    let mut pdf = Pdf::new("0 0 72 72", &content);
    pdf.resources =
        "/ColorSpace << /X [/Indexed /DeviceCMYK 3 <FF000000 00FF0000 0000FF00 000000FF>] >>"
            .into();
    for bits in [Bits::Eight, Bits::Sixteen] {
        let rendered = render_set(&pdf, false, bits, None);
        let full = if bits == Bits::Sixteen { 65535 } else { 255 };
        for (i, (&entry, v)) in entries.iter().zip(values).enumerate() {
            let mut want = [0u16; 4];
            want[entry] = full;
            let got = cmyk_at(&rendered, 12 * i as u32 + 6, 36);
            assert_eq!(got, want, "{v} sc, {bits:?}: запись {entry}");
        }
    }
}

/// Шаг 5 посадки 3, сверка OPM 1 (ISO 32000-2 §8.6.7: ноль — «before quantisation into a
/// device tint value»): фон `1 0 0 0 k`, сверху `/OP true /OPM 1`. `0.001 0 0 0.5 k` — C
/// не ноль, фон закрыт: C как у той же заливки прямо; `0 0 0 0.5 k` — C фона (полный).
#[test]
fn opm1_zero_before_quantisation() {
    let page = |fill: &str| {
        let mut pdf = Pdf::new(
            "0 0 72 72",
            &format!("1 0 0 0 k 0 0 72 72 re f /O gs {fill} 0 0 72 72 re f"),
        );
        pdf.resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> >>".into();
        pdf
    };
    for bits in [Bits::Eight, Bits::Sixteen] {
        let full = if bits == Bits::Sixteen { 65535 } else { 255 };
        let at = |pdf: &Pdf| cmyk_at(&render_set(pdf, false, bits, None), 36, 36);
        let tiny = "0.001 0 0 0.5 k";
        let direct = at(&fill(tiny));
        assert_eq!(at(&page(tiny)), direct, "{tiny}, {bits:?}: фон закрыт");
        assert_ne!(direct[0], full, "{tiny}, {bits:?}");
        let zero = "0 0 0 0.5 k";
        let mut want = at(&fill(zero));
        want[0] = full;
        assert_eq!(at(&page(zero)), want, "{zero}, {bits:?}: C фона");
    }
}

/// Плашка `name` (Separation, запасное DeviceCMYK `0 0 0 1`).
fn spot_space(name: &str) -> String {
    format!(
        "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0 0 1] /N 1 >>]"
    )
}

/// Сцена 10 (посадка Ц6, `measurements.md`): у страницы `/CS0` — PageSpot, F1 (объект 5)
/// со своими `/Resources` — `/CS0` FormSpot, F2 (объект 6) без `/Resources` закрашивает
/// страницу `/CS0`. `own` — есть ли у F1 свои `/Resources` (иначе F1 и F2 без них).
fn scene10(own: bool) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", "/F1 Do");
    pdf.resources = format!(
        "/ColorSpace << /CS0 {} >> /XObject << /F1 5 0 R /F2 6 0 R >>",
        spot_space("PageSpot")
    );
    let f1 = match own {
        true => format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Resources << /ColorSpace << \
             /CS0 {} >> /XObject << /F2 6 0 R >> >>",
            spot_space("FormSpot")
        ),
        false => "/Type /XObject /Subtype /Form /BBox [0 0 72 72]".into(),
    };
    pdf.objects.push(stream(&f1, b"/F2 Do"));
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72]",
        b"/CS0 cs 1 scn 0 0 72 72 re f",
    ));
    pdf
}

/// Двойник сцены 10 с видом в наборе (ревью диффа Ц6, п. 3): F2 со своими `/Resources`,
/// равными `/Resources` F1, — по стандарту закрашивает тем же, чем F2 без них с правилом gs
/// (до посадки Ц6 — всегда).
fn scene10_twin() -> Pdf {
    let mut pdf = scene10(true);
    pdf.objects[1] = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Resources << /ColorSpace << \
             /CS0 {} >> /XObject << /F2 6 0 R >> >>",
            spot_space("FormSpot")
        ),
        b"/CS0 cs 1 scn 0 0 72 72 re f",
    );
    pdf
}

/// Опции рендера сцены 10 с правилом gs Ц6 или без.
fn scene10_options(bits: Bits, gs: bool) -> Options {
    let mut options = Options::new(72);
    options.bits = bits;
    if gs {
        options.color_gs = ifpdf_render::ColorGs::NONE.with(ifpdf_render::ColorKind::FormResources);
    }
    options
}

/// Все пластины рендера `pdf`: имя и отсчёты.
fn scene10_all(pdf: &Pdf, bits: Bits, gs: bool) -> Vec<(Vec<u8>, Vec<u16>)> {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let r =
        render(&doc, &page, &scene10_options(bits, gs)).unwrap_or_else(|e| panic!("рендер: {e}"));
    r.plates
        .planes
        .iter()
        .map(|p| {
            let samples = match &p.samples {
                Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
                Samples::U16(v) => v.clone(),
            };
            (p.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// Пластины в центре по именам и записи вида Ц6 рендера `pdf` с правилом gs Ц6 или без.
fn scene10_plates(pdf: &Pdf, bits: Bits, gs: bool) -> (Vec<(String, u16)>, u64, usize) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let r =
        render(&doc, &page, &scene10_options(bits, gs)).unwrap_or_else(|e| panic!("рендер: {e}"));
    let at = (36 * r.plates.width + 36) as usize;
    let spots = r.plates.planes[4..]
        .iter()
        .map(|p| {
            let value = match &p.samples {
                Samples::U8(v) => u16::from(v[at]),
                Samples::U16(v) => v[at],
            };
            (
                String::from_utf8_lossy(p.name.as_bytes()).into_owned(),
                value,
            )
        })
        .collect();
    let records = r
        .warnings
        .iter()
        .filter(|w| w.text.starts_with(ifpdf_render::FORM_RESOURCES_BY_STANDARD))
        .count();
    (
        spots,
        r.spent.color_gs_differs[ifpdf_render::ColorKind::FormResources.index()],
        records,
    )
}

/// Ц6 (посадка Ц6), 8 и 16 бит: сцена 10 по стандарту — PageSpot полной, пластины
/// FormSpot нет, счёт > 0 и одна запись вида; с видом в наборе — FormSpot полной, счёт 0,
/// записи нет, пластины побайтно как у двойника по стандарту. F1 и F2 без `/Resources` —
/// PageSpot в обоих режимах, счёта нет.
#[test]
fn form_resources_scene10() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        let full = if bits == Bits::Sixteen { 65535 } else { 255 };
        let (spots, count, records) = scene10_plates(&scene10(true), bits, false);
        assert_eq!(
            spots,
            [("PageSpot".to_string(), full)],
            "{bits:?} по стандарту"
        );
        assert!(count > 0, "{bits:?}: счёт Ц6");
        assert_eq!(records, 1, "{bits:?}: одна запись вида");
        let (spots, count, records) = scene10_plates(&scene10(true), bits, true);
        assert_eq!(spots, [("FormSpot".to_string(), full)], "{bits:?} с видом");
        assert_eq!((count, records), (0, 0), "{bits:?}: с видом счёта нет");
        assert!(
            scene10_all(&scene10(true), bits, true) == scene10_all(&scene10_twin(), bits, false),
            "{bits:?}: с видом пластины побайтно как у двойника по стандарту"
        );
        for gs in [false, true] {
            let (spots, count, records) = scene10_plates(&scene10(false), bits, gs);
            assert_eq!(
                spots,
                [("PageSpot".to_string(), full)],
                "{bits:?} без /Resources, правило gs {gs}"
            );
            assert_eq!(
                (count, records),
                (0, 0),
                "{bits:?}: без /Resources счёта нет"
            );
        }
    }
}

/// A10 и A11 (посадка Ц6): сцена 10 — пластины, `Spent` и записи от полос, потоков и
/// проходов не зависят; два рендера и 18 потоков — побайтно равны.
#[test]
fn form_resources_count_bands_and_deterministic() {
    use ifpdf_render::ColorKind;
    bands_and_passes(vec![("сцена 10", scene10(true))], ColorKind::FormResources);
    deterministic("сцена 10", &scene10(true), ColorKind::FormResources);
}

/// Узлы CMYK (b по C M Y K) с K = 0, у которых связь маски CMYK → серый на пути буфера
/// даёт P ≠ R на 8 битах (`measurements.md`, «Посадка Ц4м», шаг 0 (1);
/// `ifpdf-color/tests/mask_intent.rs`).
const C4M_CMYK: [[u8; 4]; 8] = [
    [136, 102, 0, 0],
    [153, 170, 0, 0],
    [170, 238, 0, 0],
    [17, 119, 102, 0],
    [34, 187, 102, 0],
    [51, 51, 119, 0],
    [102, 51, 136, 0],
    [204, 170, 17, 0],
];

/// Цвета плашек RGB-группы (b по R G B).
const C4M_RGB: [[u8; 3]; 8] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [136, 102, 0],
    [51, 170, 238],
    [204, 51, 119],
    [238, 238, 17],
    [102, 102, 102],
];

/// Плашка `i` (0…7): 4 × 2, по 14 × 24 pt, левый нижний угол (2 + 18·(i mod 4),
/// 6 + 36·(i div 4)).
fn c4m_patch(i: usize) -> (u32, u32) {
    (2 + 18 * (i as u32 % 4), 6 + 36 * (i as u32 / 4))
}

/// Пиксель (x, строка сверху) внутри какой-либо плашки (72 dpi: пиксель — пункт).
fn c4m_inside(x: u32, row: u32) -> bool {
    let y = 71 - row;
    (0..8).any(|i| {
        let (px, py) = c4m_patch(i);
        (px..px + 14).contains(&x) && (py..py + 24).contains(&y)
    })
}

/// Сцена Ц4м (как `method/s150_c4m_gs.py`): `0 0 0 1 k` на всю страницу под мягкой маской
/// `/Luminosity` с `/CS /DeviceGray`; в содержимом маски — `{inside} /F Do` изолированной
/// группы `/CS cs` с плашками. `before` — операторы страницы перед `/M gs`, `ext` — ключи
/// `ExtGState` маски сверх `/SMask`. Цвет плашек — `b/255` десятичной дробью с 6 знаками.
fn c4m_scene(cmyk: bool, before: &str, ext: &str, inside: &str) -> Pdf {
    let mut body = String::new();
    for i in 0..8 {
        let (x, y) = c4m_patch(i);
        let color: Vec<String> = if cmyk {
            C4M_CMYK[i]
                .iter()
                .map(|&b| format!("{:.6}", f64::from(b) / 255.0))
                .collect()
        } else {
            C4M_RGB[i]
                .iter()
                .map(|&b| format!("{:.6}", f64::from(b) / 255.0))
                .collect()
        };
        let op = if cmyk { "k" } else { "rg" };
        body.push_str(&format!("{} {op} {x} {y} 14 24 re f\n", color.join(" ")));
    }
    let cs = if cmyk { "/DeviceCMYK" } else { "/DeviceRGB" };
    let mut pdf = Pdf::new(
        "0 0 72 72",
        &format!("{before} q /M gs 0 0 0 1 k 0 0 72 72 re f Q"),
    );
    pdf.resources = "/ExtGState << /M 5 0 R >>".into();
    pdf.objects.push(
        format!("<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >>{ext} >>")
            .into_bytes(),
    );
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
         /Group << /S /Transparency /CS /DeviceGray >> /Resources << /XObject << /F 7 0 R >> >>",
        format!("{inside} /F Do").as_bytes(),
    ));
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
             /Group << /S /Transparency /I true /CS {cs} >>"
        ),
        body.as_bytes(),
    ));
    pdf
}

/// Сцена Ц4м с `/{ri} ri` в содержимом маски перед `Do` группы.
fn c4m_ri(cmyk: bool, ri: &str) -> Pdf {
    c4m_scene(cmyk, "", "", &format!("/{ri} ri"))
}

/// Пластины рендера набором умолчания: по краске — отсчёты строками сверху.
fn c4m_plates(pdf: &Pdf, bits: Bits) -> (Vec<Vec<u16>>, ifpdf_render::Rendered) {
    let got = render_set(pdf, false, bits, None);
    let plates = got
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v.iter().map(|&b| u16::from(b)).collect(),
            Samples::U16(v) => v.clone(),
        })
        .collect();
    (plates, got)
}

/// Счёт Ц4 рендера и число его записей.
fn c4m_count(got: &ifpdf_render::Rendered) -> (u64, usize) {
    (
        got.spent.color_gs_differs[ifpdf_render::ColorKind::IntentDo.index()],
        intent_do_records(got),
    )
}

/// Ц4 в мягкой маске (бриф S1-50, часть Ц4м; ISO 32000-2 §11.6.6, «Final compositing»):
/// буфер группы `/DeviceCMYK`, вызванной `Do` в содержимом маски, переводится в серый
/// маски намерением состояния на `Do`. Узлы — с P ≠ R у связи маски (шаг 0 (1)): под P
/// пластина K отличается от пластины под R; вне плашек пиксели равны; разница на пикселе —
/// не больше разницы связи (8 бит — 1; 16 бит — 2) плюс 1 на округление компоновки.
/// Под P — счёт Ц4 > 0 и одна запись вида, под R — 0 и записей нет.
#[test]
fn intent_do_in_soft_mask_cmyk_group() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        let (p, got_p) = c4m_plates(&c4m_ri(true, "Perceptual"), bits);
        let (r, got_r) = c4m_plates(&c4m_ri(true, "RelativeColorimetric"), bits);
        let tol = if bits == Bits::Sixteen { 3 } else { 1 };
        let mut differ = 0;
        for (plate, (pp, rr)) in p.iter().zip(&r).enumerate() {
            for (at, (a, b)) in pp.iter().zip(rr).enumerate() {
                let (x, row) = (at as u32 % 72, at as u32 / 72);
                let what = format!("{bits:?} пластина {plate} ({x}, {row}): P {a}, R {b}");
                if c4m_inside(x, row) {
                    assert!(a.abs_diff(*b) <= tol, "{what}: разница > {tol}");
                    differ += usize::from(plate == 3 && a != b);
                } else {
                    assert_eq!(a, b, "{what}: вне плашек");
                }
            }
        }
        assert!(
            differ > 0,
            "{bits:?}: пластина K под P равна пластине под R"
        );
        let (count, records) = c4m_count(&got_p);
        assert!(count > 0, "{bits:?}: счёт Ц4 под P {count}");
        assert_eq!(records, 1, "{bits:?}: записи Ц4 под P");
        assert_eq!(c4m_count(&got_r), (0, 0), "{bits:?}: счёт и записи под R");
    }
}

/// Ц4м, наследование `ri`: в содержимом маски `ri` нет, намерение — из состояния на `gs`
/// с маской (`research/27` §18.3 п. 6): (а) `/Perceptual ri` перед `gs`, (б) `/RI
/// /Perceptual` в том же `ExtGState`, что `/SMask`. Пластины обоих побайтно равны варианту
/// с `/Perceptual ri` в содержимом маски и отличаются от варианта с `/RelativeColorimetric
/// ri` там же.
#[test]
fn intent_do_in_soft_mask_inherits_ri() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        let (p, _) = c4m_plates(&c4m_ri(true, "Perceptual"), bits);
        let (r, _) = c4m_plates(&c4m_ri(true, "RelativeColorimetric"), bits);
        let variants = [
            ("(а) ri перед gs", c4m_scene(true, "/Perceptual ri", "", "")),
            (
                "(б) /RI в ExtGState",
                c4m_scene(true, "", " /RI /Perceptual", ""),
            ),
        ];
        for (what, pdf) in variants {
            let (got, _) = c4m_plates(&pdf, bits);
            assert!(
                got == p,
                "{bits:?} {what}: ≠ варианту с /Perceptual ri в маске"
            );
            assert!(
                got != r,
                "{bits:?} {what}: = варианту с /RelativeColorimetric ri в маске"
            );
        }
    }
}

/// Ц4м, группа `/DeviceRGB` в маске: связи маски RGB → серый при P и R равны (шаг 0 (1)) —
/// пластины под P и под R побайтно равны; счёт Ц4 под P > 0 и одна запись вида (перевод
/// буфера с намерением ≠ Relative), под R — 0 и записей нет.
#[test]
fn intent_do_in_soft_mask_rgb_group() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        let (p, got_p) = c4m_plates(&c4m_ri(false, "Perceptual"), bits);
        let (r, got_r) = c4m_plates(&c4m_ri(false, "RelativeColorimetric"), bits);
        assert!(
            p == r,
            "{bits:?}: пластины RGB-группы под P и R различаются"
        );
        let (count, records) = c4m_count(&got_p);
        assert!(count > 0, "{bits:?}: счёт Ц4 под P {count}");
        assert_eq!(records, 1, "{bits:?}: записи Ц4 под P");
        assert_eq!(c4m_count(&got_r), (0, 0), "{bits:?}: счёт и записи под R");
    }
}

// ---- Ц5а: имена красок `""`, `N`, `No`, `Non` (сцена 9; `measurements.md`, «Сцена 9»,
// «Посадка Ц5а») ----

/// Оттенок Separation: запасное DeviceCMYK, M 100.
const S9_TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";

/// Страница сцены 9: пространство `/X space`, заливка тонами `fill` на всю страницу; объект
/// 5 — функция запасного DeviceN `[c n]` → (c, 0, 0, 0).
fn s9_page(space: &str, fill: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", &format!("/X cs {fill} scn 0 0 72 72 re f"));
    pdf.resources = format!("/ColorSpace << /X {space} >>");
    pdf.objects.push(stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop 0 0 0 }",
    ));
    pdf
}

fn s9_separation(name: &str) -> Pdf {
    s9_page(&format!("[/Separation /{name} /DeviceCMYK {S9_TINT}]"), "1")
}

fn s9_device_n(names: &str) -> Pdf {
    s9_page(
        &format!("[/DeviceN [{names}] /DeviceCMYK 5 0 R]"),
        "0.6 0.8",
    )
}

/// Пластины в центре (C, M, Y, K, затем плашки по именам), счёт вида Ц5 и число записей
/// `NAMES_BY_STANDARD` рендера `pdf`; краски `unavailable` — не на устройстве.
fn s9_render(pdf: &Pdf, bits: Bits, unavailable: &[&str]) -> (Vec<(String, u16)>, u64, usize) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.unavailable = unavailable.iter().map(|n| n.as_bytes().to_vec()).collect();
    let r = render(&doc, &page, &options).unwrap_or_else(|e| panic!("рендер: {e}"));
    let at = (36 * r.plates.width + 36) as usize;
    let plates = r
        .plates
        .planes
        .iter()
        .map(|p| {
            let value = match &p.samples {
                Samples::U8(v) => u16::from(v[at]),
                Samples::U16(v) => v[at],
            };
            (
                String::from_utf8_lossy(p.name.as_bytes()).into_owned(),
                value,
            )
        })
        .collect();
    let records = r
        .warnings
        .iter()
        .filter(|w| w.text.starts_with(ifpdf_render::NAMES_BY_STANDARD))
        .count();
    (
        plates,
        r.spent.color_gs_differs[ifpdf_render::ColorKind::Names.index()],
        records,
    )
}

/// Ненулевые пластины: имя и значение.
fn s9_inked(plates: &[(String, u16)]) -> Vec<(String, u16)> {
    plates.iter().filter(|(_, v)| *v > 0).cloned().collect()
}

/// Шкала 8 бит в разрядность `bits`.
fn s9_scale(v8: u16, bits: Bits) -> u16 {
    if bits == Bits::Sixteen { v8 * 257 } else { v8 }
}

/// Страницы сцены 9 со счётом Ц5 (A10, A11).
fn names_pages() -> Vec<(&'static str, Pdf)> {
    vec![
        ("Separation /N", s9_separation("N")),
        ("Separation пустое имя", s9_separation("")),
        ("DeviceN [/Cyan /N]", s9_device_n("/Cyan /N")),
        (
            "NChannel [/Cy /Ma /Ye /Bk /SpotA]",
            c5b_page(&C5B_NAMES, &C5B_NAMES[..4], C5bProcess::Cmyk, "", C5B_FILL),
        ),
    ]
}

/// Ц5а, 8 и 16 бит (ISO 32000-2 §8.6.6.4: особые имена — только `All` и `None`): Separation
/// `/N`, `/No`, `/Non`, `/` тоном 1 — своя пластина полной, M пуст; `/None` — ничего; DeviceN
/// `[/Cyan /N]` 0,6 0,8 — C153 и N:204. У каждого случая (а) счёт > 0 и одна запись.
#[test]
fn names_scene9() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        for name in ["N", "No", "Non", ""] {
            let (plates, count, records) = s9_render(&s9_separation(name), bits, &[]);
            assert_eq!(
                s9_inked(&plates),
                [(name.to_string(), s9_scale(255, bits))],
                "{bits:?} Separation /{name}"
            );
            assert!(
                plates.iter().any(|(n, _)| n == name),
                "{bits:?} /{name}: пластина"
            );
            assert!(count > 0, "{bits:?} /{name}: счёт Ц5 0");
            assert_eq!(records, 1, "{bits:?} /{name}: записи");
        }
        let (plates, count, records) = s9_render(&s9_separation("None"), bits, &[]);
        assert!(s9_inked(&plates).is_empty(), "{bits:?} /None: {plates:?}");
        assert_eq!((count, records), (0, 0), "{bits:?} /None: счёт");
        let (plates, count, records) = s9_render(&s9_device_n("/Cyan /N"), bits, &[]);
        assert_eq!(
            s9_inked(&plates),
            [
                ("Cyan".to_string(), s9_scale(153, bits)),
                ("N".to_string(), s9_scale(204, bits))
            ],
            "{bits:?} DeviceN [/Cyan /N]"
        );
        assert!(count > 0, "{bits:?} [/Cyan /N]: счёт Ц5 0");
        assert_eq!(records, 1, "{bits:?} [/Cyan /N]: записи");
    }
}

/// Ц5а, охрана «как сейчас», 8 и 16 бит: `/Nx` — Nx полной, `[/Cyan /Nx]` — C153 Nx:204,
/// счёта Ц5 нет; `All` в DeviceN среди нескольких имён — жалоба gs, отказ, как прежде.
#[test]
fn names_guard_as_now() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        let (plates, count, records) = s9_render(&s9_separation("Nx"), bits, &[]);
        assert_eq!(s9_inked(&plates), [("Nx".to_string(), s9_scale(255, bits))]);
        assert_eq!((count, records), (0, 0), "{bits:?} /Nx");
        let (plates, count, records) = s9_render(&s9_device_n("/Cyan /Nx"), bits, &[]);
        assert_eq!(
            s9_inked(&plates),
            [
                ("Cyan".to_string(), s9_scale(153, bits)),
                ("Nx".to_string(), s9_scale(204, bits))
            ],
            "{bits:?} [/Cyan /Nx]"
        );
        assert_eq!((count, records), (0, 0), "{bits:?} [/Cyan /Nx]");
        // `All` среди нескольких имён DeviceN — плашка `All` и жалоба gs (Г): страница, как
        // и до Ц5а, отказывает списком (`gs_repair`, `All` сверх ёмкости — `ink_drop`).
        let pdf = s9_device_n("/All /Nx");
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = Options::new(72);
        options.bits = bits;
        let error = render(&doc, &page, &options)
            .expect_err("[/All /Nx]")
            .to_string();
        assert!(error.contains("gs_repair"), "{bits:?} [/All /Nx]: {error}");
    }
}

/// Ц5а, счёт при `unavailable`, 8 и 16 бит: Separation `/N` с `N` не на устройстве — путь
/// gs (запасное, M полной), счёта нет; DeviceN `[/Cyan /N]` с `N` не на устройстве — весь
/// цвет запасным (§8.6.6.5), у gs компонента не рисуется: счёт > 0.
#[test]
fn names_count_unavailable() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        let (plates, count, records) = s9_render(&s9_separation("N"), bits, &["N"]);
        assert_eq!(
            s9_inked(&plates),
            [("Magenta".to_string(), s9_scale(255, bits))]
        );
        assert_eq!((count, records), (0, 0), "{bits:?} /N в unavailable");
        let (_, count, records) = s9_render(&s9_device_n("/Cyan /N"), bits, &["N"]);
        assert!(count > 0, "{bits:?} [/Cyan /N] с N в unavailable: счёт 0");
        assert_eq!(records, 1, "{bits:?} [/Cyan /N] с N в unavailable: записи");
    }
}

/// A10 (Ц5а): страницы сцены 9 со счётом Ц5 — полосы, потоки и проходы.
#[test]
fn names_count_bands_and_passes() {
    bands_and_passes(names_pages(), ifpdf_render::ColorKind::Names);
}

/// A11 (Ц5а): страницы сцены 9 со счётом Ц5 — два рендера и 18 потоков побайтно.
#[test]
fn names_count_deterministic() {
    for (name, pdf) in names_pages() {
        deterministic(name, &pdf, ifpdf_render::ColorKind::Names);
    }
}

/// Ц5а, бывшая строка П-none-prefix набора `color` (К3), 8 и 16 бит: на одной странице
/// пустое имя, `N`, `No`, `Non`, `None`, `Nonex` тоном 1 в своих клетках — плашки `""`, `N`,
/// `No`, `Non`, `Nonex` в порядке регистрации, полной в своей клетке; `None` — ничего;
/// событий Ц5 — 4 (по рисованию каждого имени (а)), одна запись.
#[test]
fn names_none_prefix_page() {
    let names = ["", "N", "No", "Non", "None", "Nonex"];
    let mut resources = String::from("/ColorSpace <<");
    let mut content = String::new();
    for (k, name) in names.iter().enumerate() {
        resources.push_str(&format!(
            " /S{k} [/Separation /{name} /DeviceCMYK {S9_TINT}]"
        ));
        content.push_str(&format!("/S{k} cs 1 scn {} 0 12 72 re f ", 12 * k));
    }
    resources.push_str(" >>");
    let mut pdf = Pdf::new("0 0 72 72", &content);
    pdf.resources = resources;
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    for bits in [Bits::Eight, Bits::Sixteen] {
        let mut options = Options::new(72);
        options.bits = bits;
        let r = render(&doc, &page, &options).unwrap_or_else(|e| panic!("рендер: {e}"));
        let spots: Vec<&[u8]> = r.plates.planes[4..]
            .iter()
            .map(|p| p.name.as_bytes())
            .collect();
        assert_eq!(spots, [&b""[..], b"N", b"No", b"Non", b"Nonex"], "{bits:?}");
        for (k, name) in names.iter().enumerate() {
            let at = (36 * r.plates.width + 12 * k as u32 + 6) as usize;
            for plane in &r.plates.planes {
                let value = match &plane.samples {
                    Samples::U8(v) => u16::from(v[at]),
                    Samples::U16(v) => v[at],
                };
                let own = plane.name.as_bytes() == name.as_bytes() && *name != "None";
                let want = if own { s9_scale(255, bits) } else { 0 };
                assert_eq!(
                    value, want,
                    "{bits:?} клетка /{name}, пластина {:?}",
                    plane.name
                );
            }
        }
        assert_eq!(
            r.spent.color_gs_differs[ifpdf_render::ColorKind::Names.index()],
            4,
            "{bits:?}: счёт Ц5"
        );
        let records = r
            .warnings
            .iter()
            .filter(|w| w.text.starts_with(ifpdf_render::NAMES_BY_STANDARD))
            .count();
        assert_eq!(records, 1, "{bits:?}: записи");
    }
}

// ---- C5b: NChannel `/Process /Components` by place (ISO 32000-2 §8.6.6.5, Table 71; S1-50
// part Ц5б–Ц12, `docs/tasks/S1-50/measurements.md` scene 9, M:300–310) ----

/// Names and tones of scene 9 row "NChannel" (M:310).
const C5B_NAMES: [&str; 5] = ["Cy", "Ma", "Ye", "Bk", "SpotA"];
const C5B_FILL: &str = "0.1 0.2 0.3 0.4 0.5";
/// The same names renamed to the process names of their `/Components` place.
const C5B_RENAMED: [&str; 5] = ["Cyan", "Magenta", "Yellow", "Black", "SpotA"];

/// `/Process /ColorSpace` of a C5b page.
#[derive(Clone, Copy)]
enum C5bProcess {
    Cmyk,
    /// ICCBased `/N 4` with the bytes of the default output profile.
    IccOutput,
}

/// Page of NChannel `names` with `/Process` `process` and `/Components components`, extra
/// attribute entries `extra`, tones `fill` on the whole page; object 5 — tint function
/// (all inputs → C M Y K 0: the alternate never paints), object 6 — the ICC stream.
fn c5b_page(
    names: &[&str],
    components: &[&str],
    process: C5bProcess,
    extra: &str,
    fill: &str,
) -> Pdf {
    let list = |items: &[&str]| -> String {
        items
            .iter()
            .map(|name| format!("/{name}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let space = match process {
        C5bProcess::Cmyk => "/DeviceCMYK",
        C5bProcess::IccOutput => "[/ICCBased 6 0 R]",
    };
    let mut pdf = Pdf::new("0 0 72 72", &format!("/X cs {fill} scn 0 0 72 72 re f"));
    pdf.resources = format!(
        "/ColorSpace << /X [/DeviceN [{}] /DeviceCMYK 5 0 R << /Subtype /NChannel /Process \
         << /ColorSpace {space} /Components [{}] >> {extra} >>] >>",
        list(names),
        list(components)
    );
    let domain = vec!["0 1"; names.len()].join(" ");
    let pops = vec!["pop"; names.len()].join(" ");
    pdf.objects.push(stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{ {pops} 0 0 0 0 }}").as_bytes(),
    ));
    pdf.objects.push(stream("/N 4", ISOCOATED));
    pdf
}

/// Options of a C5b render: separation device (`rgb` false) or RGB preview device.
fn c5b_options(bits: Bits, bpc: bool, rgb: bool) -> Options {
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    if rgb {
        options.profiles = ifpdf_render::Profiles::new(
            std::sync::Arc::from(GREY),
            std::sync::Arc::from(SRGB),
            std::sync::Arc::from(ISOCOATED),
            std::sync::Arc::from(SRGB),
        );
        options.process = ifpdf_render::Process::Rgb;
    }
    options
}

/// Planes at the centre (name, value), C5 count and `NAMES_BY_STANDARD` records.
fn c5b_render(pdf: &Pdf, options: &Options) -> (Vec<(String, u16)>, u64, usize) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let r = render(&doc, &page, options).unwrap_or_else(|e| panic!("render: {e}"));
    let at = (36 * r.plates.width + 36) as usize;
    let plates = r
        .plates
        .planes
        .iter()
        .map(|p| {
            let value = match &p.samples {
                Samples::U8(v) => u16::from(v[at]),
                Samples::U16(v) => v[at],
            };
            (
                String::from_utf8_lossy(p.name.as_bytes()).into_owned(),
                value,
            )
        })
        .collect();
    let records = r
        .warnings
        .iter()
        .filter(|w| w.text.starts_with(ifpdf_render::NAMES_BY_STANDARD))
        .count();
    (
        plates,
        r.spent.color_gs_differs[ifpdf_render::ColorKind::Names.index()],
        records,
    )
}

/// C5b cases: (case, page, the page renamed to Cyan…Black by place).
fn c5b_cases() -> Vec<(&'static str, Pdf, Pdf)> {
    let colorant = format!("/Colorants << /Cy [/Separation /Cy /DeviceCMYK {S9_TINT}] >>");
    vec![
        (
            "[/Cy /Ma /Ye /Bk /SpotA] DeviceCMYK",
            c5b_page(&C5B_NAMES, &C5B_NAMES[..4], C5bProcess::Cmyk, "", C5B_FILL),
            c5b_page(
                &C5B_RENAMED,
                &C5B_RENAMED[..4],
                C5bProcess::Cmyk,
                "",
                C5B_FILL,
            ),
        ),
        (
            "[/Cy /Ma /Ye /Bk /SpotA] ICCBased /N 4",
            c5b_page(
                &C5B_NAMES,
                &C5B_NAMES[..4],
                C5bProcess::IccOutput,
                "",
                C5B_FILL,
            ),
            c5b_page(
                &C5B_RENAMED,
                &C5B_RENAMED[..4],
                C5bProcess::IccOutput,
                "",
                C5B_FILL,
            ),
        ),
        (
            "[/Cy /Bk] of [/Bk /Cy /Ma /Ye]",
            c5b_page(
                &["Cy", "Bk"],
                &["Bk", "Cy", "Ma", "Ye"],
                C5bProcess::Cmyk,
                "",
                "0.2 0.6",
            ),
            c5b_page(
                &["Magenta", "Cyan"],
                &["Cyan", "Magenta", "Yellow", "Black"],
                C5bProcess::Cmyk,
                "",
                "0.2 0.6",
            ),
        ),
        (
            "/Colorants with /Cy",
            c5b_page(
                &C5B_NAMES,
                &C5B_NAMES[..4],
                C5bProcess::Cmyk,
                &colorant,
                C5B_FILL,
            ),
            c5b_page(
                &C5B_RENAMED,
                &C5B_RENAMED[..4],
                C5bProcess::Cmyk,
                "",
                C5B_FILL,
            ),
        ),
    ]
}

/// C5b, 8 and 16 bit, both BPC branches: a `/Components` name of a CMYK `/Process` is the
/// process component of its place, place over name (ISO 32000-2 §8.6.6.5, Table 71). Each
/// case paints the planes of the page renamed to Cyan…Black by place, on the separation
/// device and on the RGB preview device; no plate of a `/Components` name; C5 count > 0
/// and one record (gs: spots, M:300–310). 8-bit numbers of M:310: C25 M51 Y76 K102
/// SpotA:127; `[/Cy /Bk]` of `[/Bk /Cy /Ma /Ye]` 0.2 0.6 → C153 M51.
#[test]
fn nchannel_components_by_place() {
    let inked = |plates: &[(String, u16)]| s9_inked(plates);
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [false, true] {
            // The RGB device is 8-bit only (`render.options`).
            for rgb in [false, bits == Bits::Eight] {
                let options = c5b_options(bits, bpc, rgb);
                for (case, pdf, renamed) in c5b_cases() {
                    let what = format!("{case} {bits:?} bpc {bpc} rgb {rgb}");
                    let (plates, count, records) = c5b_render(&pdf, &options);
                    let (want, renamed_count, _) = c5b_render(&renamed, &options);
                    assert_eq!(plates, want, "{what}");
                    assert!(
                        !plates
                            .iter()
                            .any(|(name, _)| ["Cy", "Ma", "Ye", "Bk"].contains(&name.as_str())),
                        "{what}: {plates:?}"
                    );
                    assert!(count > 0, "{what}: C5 count 0");
                    assert_eq!(records, 1, "{what}: records");
                    assert_eq!(renamed_count, 0, "{what}: renamed page counted");
                }
            }
        }
        let options = c5b_options(bits, false, false);
        let scale = |values: [u16; 5]| values.map(|v| s9_scale(v, bits));
        let (plates, ..) = c5b_render(&c5b_cases()[0].1, &options);
        if bits == Bits::Eight {
            let want: Vec<(String, u16)> = C5B_RENAMED
                .iter()
                .zip(scale([25, 51, 76, 102, 127]))
                .map(|(name, value)| (name.to_string(), value))
                .collect();
            assert_eq!(inked(&plates), want, "{bits:?} M:310");
            let (plates, ..) = c5b_render(&c5b_cases()[2].1, &options);
            assert_eq!(
                inked(&plates),
                [("Cyan".to_string(), 153), ("Magenta".to_string(), 51)],
                "[/Cy /Bk]"
            );
        }
    }
}

/// C5b guards, 8 and 16 bit, both BPC branches: NChannel with in-order Cyan…Black
/// `/Components` — no count, the planes of the same space as DeviceN; NChannel `[/Cyan /Nx]` over
/// CMYK `/Components [/Cyan /Magenta /Yellow /Black]` 0.6 0.8 — C153 Nx:204 as DeviceN
/// `[/Cyan /Nx]` (`names_guard_as_now`), no count.
#[test]
fn nchannel_components_guard_as_now() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [false, true] {
            let options = c5b_options(bits, bpc, false);
            let (_, _, in_order) = c5b_cases().remove(0);
            let (plates, count, records) = c5b_render(&in_order, &options);
            assert_eq!((count, records), (0, 0), "{bits:?} bpc {bpc} in order");
            // The same attributes with `/Subtype /DeviceN`: names read by name, as at B0.
            let mut by_name = c5b_cases().remove(0).2;
            by_name.resources = by_name
                .resources
                .replace("/Subtype /NChannel", "/Subtype /DeviceN");
            let (want, ..) = c5b_render(&by_name, &options);
            assert_eq!(plates, want, "{bits:?} bpc {bpc}");
            let nx = c5b_page(
                &["Cyan", "Nx"],
                &["Cyan", "Magenta", "Yellow", "Black"],
                C5bProcess::Cmyk,
                "",
                "0.6 0.8",
            );
            let (plates, count, records) = c5b_render(&nx, &options);
            assert_eq!(
                s9_inked(&plates),
                [
                    ("Cyan".to_string(), s9_scale(153, bits)),
                    ("Nx".to_string(), s9_scale(204, bits))
                ],
                "{bits:?} bpc {bpc} [/Cyan /Nx]"
            );
            assert_eq!((count, records), (0, 0), "{bits:?} bpc {bpc} [/Cyan /Nx]");
        }
    }
}

/// C5b, a reserved name and a `/Components` name on one plane (diff review Ц5б–Ц12,
/// finding 6; coordinator answer to the stop at `f9eace73`): in an NChannel over CMYK
/// `/Components [/Cy /Ma /Ye /Bk]`, `/Black` is plane K by name and `/Bk` plane K by place
/// (ISO 32000-2 §8.6.6.5, Table 71), and the collision is read as a repeated name: the first
/// component in order writes the plane (`research/23` §2.2, row N02). 8 and 16 bit, both
/// BPC branches, separation and RGB device: each page paints the planes of the same page
/// with names `[/Black /Black]` and the same operands. K is tone path T of the first
/// operand, 255 · 0.2 = 51 and 255 · 0.6 = 153 (`measurements.md`, "Coordinator rulings on
/// findings 6 and 2"): the same operands in both orders give the same pixels, the tints
/// swapped with the names do not. C5 count > 0 and one record (gs: `/Bk` is a spot).
#[test]
fn nchannel_reserved_and_place_as_repeated_name() {
    const COMPONENTS: [&str; 4] = ["Cy", "Ma", "Ye", "Bk"];
    let rows: [([&str; 2], &str, u16); 3] = [
        (["Black", "Bk"], "0.2 0.6", 51),
        (["Bk", "Black"], "0.2 0.6", 51),
        (["Bk", "Black"], "0.6 0.2", 153),
    ];
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [false, true] {
            // The RGB device is 8-bit only (`render.options`).
            for rgb in [false, bits == Bits::Eight] {
                let options = c5b_options(bits, bpc, rgb);
                for (names, fill, black) in rows {
                    let what = format!("{names:?} {fill} {bits:?} bpc {bpc} rgb {rgb}");
                    let page = c5b_page(&names, &COMPONENTS, C5bProcess::Cmyk, "", fill);
                    let repeated =
                        c5b_page(&["Black", "Black"], &COMPONENTS, C5bProcess::Cmyk, "", fill);
                    let (plates, count, records) = c5b_render(&page, &options);
                    let (want, ..) = c5b_render(&repeated, &options);
                    assert_eq!(plates, want, "{what}");
                    assert!(count > 0, "{what}: C5 count 0");
                    assert_eq!(records, 1, "{what}: records");
                    if !rgb {
                        assert_eq!(
                            s9_inked(&plates),
                            [("Black".to_string(), s9_scale(black, bits))],
                            "{what}"
                        );
                    }
                }
            }
        }
    }
}

// ---- C5c: process names when `cmyk` ≠ `output` (S1-50 review-C5a.md:3–11, ruling (А);
// ISO 32000-2 §8.6.6.4, §11.7.3; M:506–561, rows п3) ----

/// Separation `/Cyan`: alternate DeviceCMYK C 100.
const C5C_CYAN: &str = "[/Separation /Cyan /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>]";

/// Page painting `/X` (Separation `/Cyan`) and `/D` (DeviceN `[/Cyan /Magenta]`, object 5
/// → C M 0 0) with `body`; with `group`, inside an isolated form group `/CS /DeviceRGB`.
fn c5c_page(body: &str, group: bool) -> Pdf {
    let spaces =
        format!("/ColorSpace << /X {C5C_CYAN} /D [/DeviceN [/Cyan /Magenta] /DeviceCMYK 5 0 R] >>");
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    if !group {
        let mut pdf = Pdf::new("0 0 72 72", &format!("{body} 0 0 72 72 re f"));
        pdf.resources = spaces;
        pdf.objects.push(function);
        return pdf;
    }
    let mut pdf = Pdf::new("0 0 72 72", "/F Do");
    pdf.resources = "/XObject << /F 6 0 R >>".to_string();
    pdf.objects.push(function);
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Group << /S /Transparency /I true \
             /CS /DeviceRGB >> /Resources << {spaces} >>"
        ),
        format!("{body} 0 0 72 72 re f").as_bytes(),
    ));
    pdf
}

/// Options with `cmyk` = PSO Uncoated, `output` = ISO Coated ([`pso_set`]) or the
/// default set (`cmyk` = `output`).
fn c5c_options(bits: Bits, bpc: bool, pso: bool) -> Options {
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    if pso {
        options.profiles = pso_set();
    }
    options
}

/// C5c, 8 and 16 bit, both BPC branches: with `cmyk` ≠ `output`, Separation `/Cyan` 1 and
/// DeviceN `[/Cyan /Magenta]` 1 0.5 are device colorants — the planes of the same page
/// with `cmyk` = `output` (no link), C full; C5 count > 0 and one record. Inside an
/// isolated group `/CS /DeviceRGB` both take the alternate: the planes of the alternate
/// colour painted as DeviceCMYK in the same group (within [`buffer_tol`]), no count. With `cmyk` = `output`: no
/// count.
#[test]
fn process_names_are_device_colorants() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [false, true] {
            let what = format!("{bits:?} bpc {bpc}");
            for (case, body, alternate) in [
                ("Separation /Cyan", "/X cs 1 scn", "1 0 0 0 k"),
                ("DeviceN [/Cyan /Magenta]", "/D cs 1 0.5 scn", "1 0.5 0 0 k"),
            ] {
                let (plates, count, records) =
                    c5b_render(&c5c_page(body, false), &c5c_options(bits, bpc, true));
                let (same, same_count, _) =
                    c5b_render(&c5c_page(body, false), &c5c_options(bits, bpc, false));
                assert_eq!(plates, same, "{what} {case}");
                assert_eq!(plates[0].1, s9_scale(255, bits), "{what} {case}: C");
                assert!(count > 0, "{what} {case}: C5 count 0");
                assert_eq!(records, 1, "{what} {case}: records");
                assert_eq!(same_count, 0, "{what} {case}: cmyk = output counted");
                let (plates, count, _) =
                    c5b_render(&c5c_page(body, true), &c5c_options(bits, bpc, true));
                let (want, ..) =
                    c5b_render(&c5c_page(alternate, true), &c5c_options(bits, bpc, true));
                // The alternate through the tint function against the same colour as
                // operands: equal up to the group buffer tolerance (16 bit: 3 levels seen).
                assert_eq!(plates.len(), want.len(), "{what} {case}: group");
                for ((name, got), (_, value)) in plates.iter().zip(&want) {
                    assert!(
                        got.abs_diff(*value) <= buffer_tol(bits),
                        "{what} {case}: group {name} {got} {value}"
                    );
                }
                assert_eq!(count, 0, "{what} {case}: group counted");
            }
        }
    }
}

/// A11 (step 2, C5c): three pages with a C5 count under `cmyk` ≠ `output` — two renders and
/// 18 threads byte for byte.
#[test]
fn process_names_count_deterministic() {
    for (name, body) in [
        ("C5c Separation /Cyan", "/X cs 1 scn"),
        ("C5c DeviceN [/Cyan /Magenta] 1 0.5", "/D cs 1 0.5 scn"),
        ("C5c DeviceN [/Cyan /Magenta] 0.25 1", "/D cs 0.25 1 scn"),
    ] {
        deterministic_with(
            name,
            &c5c_page(body, false),
            &[ifpdf_render::ColorKind::Names],
            || c5c_options(Bits::Eight, true, true),
        );
    }
}

// ---- C7: a profile the engine does not process → `/Alternate` (S1-50 C7; ISO 32000-2
// §8.6.5.5, Tables 65–67; scene 11, D:209) ----

/// Page filled with `fill` in `/G [/ICCBased 5 0 R]`: stream dictionary `dict`, profile
/// bytes `profile`.
fn icc_alt_page(dict: &str, profile: &[u8], fill: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", &format!("/G cs {fill} scn 0 0 72 72 re f"));
    pdf.resources = "/ColorSpace << /G [/ICCBased 5 0 R] >>".into();
    pdf.objects.push(stream(dict, profile));
    pdf
}

/// sRGB of the set with the header version `major`.`minor` (ICC.1:2022 §7.2.4, bytes 8–9)
/// and the class `class` (§7.2.5, bytes 12–15).
fn srgb_patched(major: u8, minor: u8, class: &[u8; 4]) -> Vec<u8> {
    let mut bytes = SRGB.to_vec();
    bytes[8] = major;
    bytes[9] = minor;
    bytes[12..16].copy_from_slice(class);
    bytes
}

/// C, M, Y, K at the centre and the C7 count, 8 bit.
fn c7_center(pdf: &Pdf, bpc: bool) -> ([u16; 4], u64) {
    let (got, counts) = center_kinds(pdf, bpc, Bits::Eight, ifpdf_color::ColorGs::NONE);
    (got, counts[ifpdf_color::ColorKind::IccAlternate.index()])
}

/// Scene 11 (D:209): constants of both BPC branches (±1), the same as the alternate painted
/// directly (two paths), the C7 count where gs reads otherwise.
#[test]
fn icc_alternate_scene11() {
    const RGB: &str = "/DeviceRGB";
    let garbage = b"not an ICC profile".as_slice();
    // (what, page, the same painted directly, with BPC, without BPC, counted).
    type Scene11 = (&'static str, Pdf, Pdf, [u16; 4], [u16; 4], bool);
    let cases: Vec<Scene11> = vec![
        (
            "garbage /N 3, /Alternate /DeviceRGB",
            icc_alt_page(&format!("/N 3 /Alternate {RGB}"), garbage, "0.2 0.7 0.4"),
            fill("0.2 0.7 0.4 rg"),
            [184, 0, 191, 0],
            [188, 0, 197, 0],
            false,
        ),
        (
            "garbage /N 3, /Alternate Lab D50",
            icc_alt_page(
                "/N 3 /Alternate [/Lab << /WhitePoint [0.9642 1 0.8249] >>] /Range [0 100 -128 127 -128 127]",
                garbage,
                "50 20 -30",
            ),
            space_page("[/Lab << /WhitePoint [0.9642 1 0.8249] >>]", "50 20 -30"),
            [144, 157, 10, 1],
            [148, 162, 8, 1],
            true,
        ),
        (
            "garbage /N 3, no /Alternate",
            icc_alt_page("/N 3", garbage, "0.2 0.7 0.4"),
            fill("0.2 0.7 0.4 rg"),
            [184, 0, 191, 0],
            [188, 0, 197, 0],
            false,
        ),
        (
            "garbage /N 4, no /Alternate",
            icc_alt_page("/N 4", garbage, "0.2 0.4 0.6 0.1"),
            fill("0.2 0.4 0.6 0.1 k"),
            [51, 102, 153, 25],
            [51, 102, 153, 25],
            false,
        ),
        (
            "sRGB version 5.1, /Alternate /DeviceRGB",
            icc_alt_page(
                &format!("/N 3 /Alternate {RGB}"),
                &srgb_patched(5, 0x10, b"mntr"),
                "0.2 0.7 0.4",
            ),
            fill("0.2 0.7 0.4 rg"),
            [184, 0, 191, 0],
            [188, 0, 197, 0],
            // gs also takes `/Alternate` from version 5.1 (D:205): not counted; 5.0 is
            // (`icc_alternate_version5_calrgb`).
            false,
        ),
        (
            "class link, /Alternate /DeviceRGB",
            icc_alt_page(
                &format!("/N 3 /Alternate {RGB}"),
                &srgb_patched(4, 0x20, b"link"),
                "0.2 0.7 0.4",
            ),
            fill("0.2 0.7 0.4 rg"),
            [184, 0, 191, 0],
            [188, 0, 197, 0],
            true,
        ),
    ];
    for (what, page, direct, with_bpc, without_bpc, counted) in &cases {
        for bpc in [true, false] {
            let (got, count) = c7_center(page, bpc);
            let want = if bpc { *with_bpc } else { *without_bpc };
            near(got, want, 1, &format!("{what}, bpc {bpc}"));
            assert_eq!(
                got,
                c7_center(direct, bpc).0,
                "{what}, bpc {bpc}: = the alternate"
            );
            assert_eq!(count > 0, *counted, "{what}, bpc {bpc}: C7 count {count}");
        }
    }
}

/// Scene 11: sRGB at version 5.0 with `/Alternate` CalRGB γ 1.0 paints as that CalRGB, not
/// as sRGB (gs: by the profile); counted.
#[test]
fn icc_alternate_version5_calrgb() {
    let cal = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1 1 1] >>]";
    let page = icc_alt_page(
        &format!("/N 3 /Alternate {cal}"),
        &srgb_patched(5, 0, b"mntr"),
        "0.2 0.7 0.4",
    );
    let srgb = icc_alt_page("/N 3", SRGB, "0.2 0.7 0.4");
    for bpc in [true, false] {
        let (got, count) = c7_center(&page, bpc);
        assert_eq!(
            got,
            c7_center(&space_page(cal, "0.2 0.7 0.4"), bpc).0,
            "bpc {bpc}"
        );
        assert_ne!(
            got,
            c7_center(&srgb, bpc).0,
            "bpc {bpc}: not by the profile"
        );
        assert!(count > 0, "bpc {bpc}: C7 count");
    }
}

/// Scene 11: the ICCBased `/Range` clamps before the alternate (Table 65): 0.8 under
/// `[0 0.5 …]` paints as 0.5 in `/DeviceRGB`.
#[test]
fn icc_alternate_range_first() {
    let page = icc_alt_page(
        "/N 3 /Alternate /DeviceRGB /Range [0 0.5 0 1 0 1]",
        b"not an ICC profile",
        "0.8 0.7 0.4",
    );
    for bpc in [true, false] {
        let (got, _) = c7_center(&page, bpc);
        assert_eq!(got, c7_center(&fill("0.5 0.7 0.4 rg"), bpc).0, "bpc {bpc}");
    }
}

/// Scene 11, Table 65 with a non-Device alternate: a Separation `/Cyan` alternate takes the
/// tint clamped to the ICCBased `/Range` first — 0.8 under `[0 0.5]` paints as the
/// Separation at 0.5, not at 0.8 (two paths: the alternate painted directly).
#[test]
fn icc_alternate_range_first_separation() {
    let separation = "[/Separation /Cyan /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 \
                      0 0] /C1 [1 0 0 0] /N 1 >>]";
    let page = icc_alt_page(
        &format!("/N 1 /Alternate {separation} /Range [0 0.5]"),
        b"not an ICC profile",
        "0.8",
    );
    let direct = |tint: &str| {
        let mut pdf = Pdf::new("0 0 72 72", &format!("/S cs {tint} scn 0 0 72 72 re f"));
        pdf.resources = format!("/ColorSpace << /S {separation} >>");
        pdf
    };
    for bpc in [true, false] {
        let (got, count) = c7_center(&page, bpc);
        assert_eq!(got, c7_center(&direct("0.5"), bpc).0, "bpc {bpc}");
        assert_ne!(got, c7_center(&direct("0.8"), bpc).0, "bpc {bpc}");
        assert!(count > 0, "bpc {bpc}: a non-Device alternate is counted");
    }
}

/// Scene 11, D:209 (coordinator ruling 2026-12-06; ISO 32000-2 §8.6.5.5, Table 65: the
/// alternate is used when the profile is not processed): an ICCBased `/N 1` with
/// `/Alternate [/Separation /SpotQ …]`, the render's reading (`Reading::Gs`), both BPC
/// branches. Major version 5.0 (not processed, valid input): the SpotQ plate, all plates
/// equal those of the Separation painted directly (SpotQ 255 at tint 1), counted. Garbage
/// (invalid input): no SpotQ plate, as gs 10.08 `tiffsep` (`measurements.md`, step 3); the
/// Separation goes through its own alternate (= `0 1 0 0 k`), counted. sGrey-v4
/// (processed): no SpotQ plate, = the profile without `/Alternate`, not counted.
#[test]
fn icc_alternate_separation_plates() {
    let spot = "[/Separation /SpotQ /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 1 0 0] /N 1 >>]";
    let dict = format!("/N 1 /Alternate {spot}");
    let mut v5 = GREY.to_vec();
    v5[8] = 5;
    v5[9] = 0;
    let mut direct = Pdf::new("0 0 72 72", "/S cs 1 scn 0 0 72 72 re f");
    direct.resources = format!("/ColorSpace << /S {spot} >>");
    let spot_q =
        |plates: &[(String, u16)]| plates.iter().find(|(name, _)| name == "SpotQ").map(|p| p.1);
    for bpc in [true, false] {
        let mut options = Options::new(72);
        options.bpc = bpc;
        let page = icc_alt_page(&dict, &v5, "1");
        let (plates, ..) = c5b_render(&page, &options);
        assert_eq!(plates, c5b_render(&direct, &options).0, "5.0, bpc {bpc}");
        assert_eq!(spot_q(&plates), Some(255), "5.0, bpc {bpc}");
        assert!(c7_center(&page, bpc).1 > 0, "5.0, bpc {bpc}: counted");
        let page = icc_alt_page(&dict, b"not an ICC profile", "1");
        let (plates, ..) = c5b_render(&page, &options);
        assert_eq!(spot_q(&plates), None, "garbage, bpc {bpc}");
        assert_eq!(
            plates,
            c5b_render(&fill("0 1 0 0 k"), &options).0,
            "garbage, bpc {bpc}"
        );
        assert!(c7_center(&page, bpc).1 > 0, "garbage, bpc {bpc}: counted");
        let page = icc_alt_page(&dict, GREY, "0.5");
        let (plates, ..) = c5b_render(&page, &options);
        assert_eq!(spot_q(&plates), None, "sGrey-v4, bpc {bpc}");
        assert_eq!(
            plates,
            c5b_render(&icc_page(GREY, 1, "0.5"), &options).0,
            "sGrey-v4, bpc {bpc}"
        );
        assert_eq!(c7_center(&page, bpc).1, 0, "sGrey-v4, bpc {bpc}: processed");
    }
}

/// Scene 11: `/N` ≠ the profile channels stays a refusal (S1-50 int. 3).
#[test]
fn icc_alternate_n_mismatch_refused() {
    let page = icc_alt_page("/N 4 /Alternate /DeviceCMYK", SRGB, "0.2 0.4 0.6 0.1");
    let doc = open(&page.bytes());
    let page = doc.page(1).unwrap().unwrap();
    assert!(render(&doc, &page, &Options::new(72)).is_err());
}

/// zlib stream of `data` in stored blocks (RFC 1950 §2.2, https://www.rfc-editor.org/rfc/rfc1950;
/// RFC 1951 §3.2.4), its Adler-32 (RFC 1950 §8.2) xored with `flip`.
fn zlib_stored(data: &[u8], flip: u32) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut chunks = data.chunks(0xFFFF).peekable();
    while let Some(chunk) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&(((b << 16) | a) ^ flip).to_be_bytes());
    out
}

/// Scene 11, coordinator ruling 2026-12-06 (option (A); ISO 32000-2 §8.6.5.5): a profile
/// stream that does not read — FlateDecode with a wrong Adler-32, which gs 10.08 inflates
/// and paints by the profile (`measurements.md`, "Landing point after step 3") — paints as
/// the `/Alternate` and is counted. The same stream with the right checksum paints as the
/// profile, not counted.
#[test]
fn icc_alternate_stream_unread_counted() {
    const DICT: &str = "/N 3 /Alternate /DeviceRGB";
    const FILL: &str = "0.2 0.7 0.4";
    let flate = format!("{DICT} /Filter /FlateDecode");
    for bpc in [true, false] {
        let direct = c7_center(&fill("0.2 0.7 0.4 rg"), bpc).0;
        let profile = c7_center(&icc_alt_page(DICT, WIDE, FILL), bpc).0;
        assert_ne!(profile, direct, "bpc {bpc}: the scene tells them apart");
        let good = c7_center(&icc_alt_page(&flate, &zlib_stored(WIDE, 0), FILL), bpc);
        assert_eq!(good, (profile, 0), "bpc {bpc}: right checksum, processed");
        let (got, count) = c7_center(&icc_alt_page(&flate, &zlib_stored(WIDE, 1), FILL), bpc);
        assert_eq!(got, direct, "bpc {bpc}: wrong Adler-32, = the alternate");
        assert!(count > 0, "bpc {bpc}: wrong Adler-32, C7 count {count}");
    }
}

/// A11 (step 3, C7): three scene-11 pages with a C7 count (a Lab alternate, a class outside
/// Table 67, a stream that does not read) — two renders and 18 threads byte for byte.
#[test]
fn icc_alternate_count_deterministic() {
    let pages = [
        (
            "C7 garbage, /Alternate Lab",
            icc_alt_page(
                &format!("/N 3 /Alternate {LAB_D50} /Range [0 100 -128 127 -128 127]"),
                b"not an ICC profile",
                "50 20 -30",
            ),
        ),
        (
            "C7 class link",
            icc_alt_page(
                "/N 3 /Alternate /DeviceRGB",
                &srgb_patched(4, 0x20, b"link"),
                "0.2 0.7 0.4",
            ),
        ),
        (
            "C7 wrong Adler-32",
            icc_alt_page(
                "/N 3 /Alternate /DeviceRGB /Filter /FlateDecode",
                &zlib_stored(WIDE, 1),
                "0.2 0.7 0.4",
            ),
        ),
    ];
    for (name, pdf) in &pages {
        deterministic(name, pdf, ifpdf_render::ColorKind::IccAlternate);
    }
}

/// Bomb (C7): a chain of 64 not processed ICCBased alternates paints (Device by `/N` past
/// depth 8) within 1 s.
#[test]
fn icc_alternate_chain_bomb() {
    let mut pdf = Pdf::new("0 0 72 72", "/G cs 0.2 0.7 0.4 scn 0 0 72 72 re f");
    pdf.resources = "/ColorSpace << /G [/ICCBased 5 0 R] >>".into();
    for k in 0..64u32 {
        let alternate = if k < 63 {
            format!("/Alternate [/ICCBased {} 0 R] ", 6 + k)
        } else {
            String::new()
        };
        pdf.objects
            .push(stream(&format!("/N 3 {alternate}"), b"not an ICC profile"));
    }
    let started = std::time::Instant::now();
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let rendered = render(&doc, &page, &Options::new(72));
    assert!(rendered.is_ok(), "{:?}", rendered.err());
    assert!(
        started.elapsed().as_secs_f64() < 1.0,
        "{:?}",
        started.elapsed()
    );
}

// ---- Diff review Ц5б–Ц12, finding 1: C7 branches without a test ----

/// sRGB of the set with the tags a link needs renamed (ICC.1:2022 §7.3: the tag table at
/// byte 128 is a count and 12-byte entries, the signature first): the header stays an
/// allowed `mntr` RGB profile, the tags `A2B*`, `*XYZ` of the colorants and `*TRC` are gone.
fn srgb_unlinkable() -> Vec<u8> {
    let mut bytes = SRGB.to_vec();
    let count = u32::from_be_bytes(bytes[128..132].try_into().unwrap()) as usize;
    for entry in 0..count {
        let at = 132 + 12 * entry;
        let signature = &mut bytes[at..at + 4];
        if signature.starts_with(b"A2B")
            || signature.ends_with(b"XYZ")
            || signature.ends_with(b"TRC")
        {
            signature[1] = b'_';
        }
    }
    bytes
}

/// Scene 11, D:209 "link not built": a profile of an allowed class that opens but gives no
/// link paints as `/Alternate /DeviceRGB` and is counted (gs paints nothing there, D:207),
/// both BPC branches; the same bytes with their tags are processed and not counted.
#[test]
fn icc_alternate_link_not_built() {
    let dict = "/N 3 /Alternate /DeviceRGB";
    let page = icc_alt_page(dict, &srgb_unlinkable(), "0.2 0.7 0.4");
    for bpc in [true, false] {
        let (got, count) = c7_center(&page, bpc);
        assert_eq!(
            got,
            c7_center(&fill("0.2 0.7 0.4 rg"), bpc).0,
            "bpc {bpc}: = the alternate"
        );
        assert!(count > 0, "bpc {bpc}: link not built is counted");
        let whole = icc_alt_page(dict, SRGB, "0.2 0.7 0.4");
        assert_eq!(c7_center(&whole, bpc).1, 0, "bpc {bpc}: processed");
    }
}

/// Scene 11, Table 65 with an Indexed alternate: the index is clamped to the ICCBased
/// `/Range` first — 3 under `[0 2]` paints entry 2, not entry 3 (two paths: the Indexed
/// painted directly); counted as a non-Device alternate.
#[test]
fn icc_alternate_range_first_indexed() {
    let indexed = "[/Indexed /DeviceRGB 3 <000000 FF0000 00FF00 0000FF>]";
    let page = icc_alt_page(
        &format!("/N 1 /Alternate {indexed} /Range [0 2]"),
        b"not an ICC profile",
        "3",
    );
    for bpc in [true, false] {
        let (got, count) = c7_center(&page, bpc);
        assert_eq!(
            got,
            c7_center(&space_page(indexed, "2"), bpc).0,
            "bpc {bpc}"
        );
        assert_ne!(
            got,
            c7_center(&space_page(indexed, "3"), bpc).0,
            "bpc {bpc}"
        );
        assert!(count > 0, "bpc {bpc}: a non-Device alternate is counted");
    }
}

/// Scene 11, Table 65 with a Separation alternate that paints through its tint function
/// (the RGB device has no plate for it): the tint is clamped to the ICCBased `/Range`
/// first — 0.8 under `[0 0.5]` paints as the Separation at 0.5, not at 0.8. The profile is
/// sGrey at version 5.0: not processed, valid input.
#[test]
fn icc_alternate_range_first_tint_function() {
    let spot = "[/Separation /SpotQ /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 1 0 0] /N 1 >>]";
    let mut v5 = GREY.to_vec();
    v5[8] = 5;
    v5[9] = 0;
    let page = icc_alt_page(
        &format!("/N 1 /Alternate {spot} /Range [0 0.5]"),
        &v5,
        "0.8",
    );
    let direct = |tint: &str| {
        let mut pdf = Pdf::new("0 0 72 72", &format!("/S cs {tint} scn 0 0 72 72 re f"));
        pdf.resources = format!("/ColorSpace << /S {spot} >>");
        pdf
    };
    for bpc in [true, false] {
        let options = c5b_options(Bits::Eight, bpc, true);
        let (got, ..) = c5b_render(&page, &options);
        assert_eq!(got, c5b_render(&direct("0.5"), &options).0, "bpc {bpc}");
        assert_ne!(got, c5b_render(&direct("0.8"), &options).0, "bpc {bpc}");
    }
}

/// Pages with a C8 count (S1-50 C8b, A10 and A11): DeviceCMYK fills with a non-separable
/// mode over a backdrop that covers part of the page (so bands and passes cut through it) —
/// Hue (the §15 S73 inks), Luminosity (S85), Color with `ca 0.5` over a part of the backdrop
/// inside an isolated form group.
fn luminosity_pages() -> Vec<(&'static str, Pdf)> {
    let page = |mode: &str, ca: &str, body: &str| {
        let mut pdf = Pdf::new(
            "0 0 72 72",
            &format!("1 0 0 0 k 0 10 72 50 re f /G gs 0 1 0 0 k {body}"),
        );
        pdf.resources = format!("/ExtGState << /G << /BM /{mode} {ca} >> >>");
        pdf
    };
    let mut group = page("Normal", "", "q /F Do Q");
    group.resources.push_str(" /XObject << /F 5 0 R >>");
    group.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Group << /S /Transparency /I true \
         >> /Resources << /ExtGState << /C << /BM /Color /ca 0.5 >> >> >>",
        b"0.2 0.4 0.6 0.1 k 0 20 72 30 re f /C gs 0.7 0.3 0.8 0.25 k 6 6 60 60 re f",
    ));
    vec![
        ("C8 Hue", page("Hue", "", "0 30 72 30 re f")),
        ("C8 Luminosity", page("Luminosity", "", "0 30 72 30 re f")),
        ("C8 Color ca 0.5 in a group", group),
    ]
}

/// A10 (step 4, C8b): C8 pages — plates, `Spent` and records do not depend on bands,
/// threads and passes (the C8 count of the bands is summed as `gs_differs`).
#[test]
fn luminosity_count_bands_and_passes() {
    bands_and_passes(luminosity_pages(), ifpdf_render::ColorKind::Luminosity);
}

/// A11 (step 4, C8b): C8 pages — two renders and 18 threads byte for byte.
#[test]
fn luminosity_count_deterministic() {
    for (name, pdf) in &luminosity_pages() {
        deterministic(name, pdf, ifpdf_render::ColorKind::Luminosity);
    }
}

// ---- S1-50 C9: the page group `/CS` acts always (scene 5, D:243; ISO 32000-2 §11.4.7,
// Table 145) ----

/// Scene 5 page: page group `/S /Transparency /CS cs`, `body` filled over the page; `ca` —
/// an unused `ExtGState` `/ca 0.999` in the resources (the old rule and gs compose then);
/// `profile` — object 5 (`/N`, bytes).
fn page_cs_page(cs: &str, body: &str, ca: bool, profile: Option<(&str, &[u8])>) -> Pdf {
    let mut pdf = fill(body);
    pdf.page
        .push_str(&format!(" /Group << /S /Transparency /CS {cs} >>"));
    if ca {
        pdf.resources = "/ExtGState << /U << /ca 0.999 >> >>".into();
    }
    if let Some((n, bytes)) = profile {
        pdf.objects.push(stream(n, bytes));
    }
    pdf
}

/// Render of `pdf` with `bpc`, `bits`; `gs` — kind `page_cs` in the set (the gs rule).
fn page_cs_render(pdf: &Pdf, bpc: bool, bits: Bits, gs: bool) -> ifpdf_render::Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    if gs {
        options.color_gs = ifpdf_render::ColorGs::NONE.with(ifpdf_render::ColorKind::PageCs);
    }
    render(&doc, &page, &options).unwrap_or_else(|e| panic!("render: {e}"))
}

/// C9 count and its `pdf.by_standard` record of a render.
fn page_cs_count(rendered: &ifpdf_render::Rendered) -> (u64, usize) {
    let records = rendered
        .warnings
        .iter()
        .filter(|w| w.text.starts_with(ifpdf_render::PAGE_CS_BY_STANDARD))
        .count();
    (
        rendered.spent.color_gs_differs[ifpdf_render::ColorKind::PageCs.index()],
        records,
    )
}

/// Scene 5, `/CS /DeviceRGB` (D:243): without transparency the page is composed in the
/// group space as with an unused `/ca 0.999` — plates byte-equal (two paths to one answer).
/// The values are lcms chains (`method/s150_c9_buf8.py`, Relative, "without BPC" and "with
/// BPC"): at 16 bit the link without a buffer (`measurements.md` M:506–561, rows `с5`), at
/// 8 bit the same chain through the 8-bit RGB group buffer (the 16-bit RGB value `>> 8`, back
/// as `× 257`), ±1; at 16 bit ±2 levels of 8 bit (D:243, the group buffer). The count is 1 with its record without `/ca`, 0
/// with it; the gs rule (`page_cs` in the set) gives the page without its group: the plates
/// of the same body without `/Group`, count 0.
#[test]
fn page_cs_scene5_device_rgb() {
    // (body, 8 bit without BPC, with BPC, 16 bit without BPC, with BPC)
    let cases: [(&str, [[u16; 4]; 4]); 4] = [
        (
            "0 0 0 1 k",
            [
                [193, 175, 158, 209],
                [193, 173, 160, 209],
                [49428, 43964, 41342, 53553],
                [49404, 43940, 41330, 53529],
            ],
        ),
        (
            "0.2 0.4 0.6 0.1 k",
            [
                [53, 103, 153, 22],
                [53, 103, 154, 22],
                [13741, 26404, 39423, 5859],
                [13741, 26402, 39425, 5861],
            ],
        ),
        (
            "0.5 g",
            [
                [127, 102, 101, 56],
                [125, 100, 99, 52],
                [32525, 26170, 25854, 14201],
                [31933, 25644, 25368, 13319],
            ],
        ),
        (
            "0.2 0.7 0.4 rg",
            [
                [188, 0, 197, 0],
                [183, 0, 191, 0],
                [48269, 2, 50582, 0],
                [47129, 232, 49005, 0],
            ],
        ),
    ];
    for (body, want) in cases {
        for bpc in [false, true] {
            for (bits, tol, link) in [
                (Bits::Eight, 1, want[usize::from(bpc)]),
                (Bits::Sixteen, 2 * 257, want[2 + usize::from(bpc)]),
            ] {
                let what = format!("{body}, bpc {bpc}, {bits:?}");
                let alone = page_cs_render(
                    &page_cs_page("/DeviceRGB", body, false, None),
                    bpc,
                    bits,
                    false,
                );
                let with_ca = page_cs_render(
                    &page_cs_page("/DeviceRGB", body, true, None),
                    bpc,
                    bits,
                    false,
                );
                assert!(
                    alone.plates == with_ca.plates,
                    "{what}: without /ca = with /ca"
                );
                near(cmyk_at(&alone, 36, 36), link, tol, &what);
                assert_eq!(page_cs_count(&alone), (1, 1), "{what}: count without /ca");
                assert_eq!(page_cs_count(&with_ca), (0, 0), "{what}: count with /ca");
                let gs = page_cs_render(
                    &page_cs_page("/DeviceRGB", body, false, None),
                    bpc,
                    bits,
                    true,
                );
                let flat = page_cs_render(&fill(body), bpc, bits, false);
                assert!(gs.plates == flat.plates, "{what}: gs rule = no group");
                assert_eq!(page_cs_count(&gs), (0, 0), "{what}: count of the gs rule");
            }
        }
    }
}

/// Scene 5, the other page group spaces (D:243): `/CS /DeviceGray` acts without
/// transparency as with an unused `/ca` (the numbers of [`gray_scene5_page_group`]);
/// `/CS [/ICCBased sRGB]` (bytes = the recipe sRGB) gives DeviceRGB the plates of
/// `/CS /DeviceRGB`; `/CS /DeviceCMYK` and an ICCBased equal to the output are the output —
/// the plates of the page without `/Group`, count 0. Both BPC branches, 8 and 16 bit.
#[test]
fn page_cs_scene5_other_spaces() {
    for bpc in [false, true] {
        for bits in [Bits::Eight, Bits::Sixteen] {
            let what = |s: &str| format!("{s}, bpc {bpc}, {bits:?}");
            for body in ["0.5 g", "0 0 0 1 k", "0.2 0.7 0.4 rg"] {
                let alone = page_cs_render(
                    &page_cs_page("/DeviceGray", body, false, None),
                    bpc,
                    bits,
                    false,
                );
                let with_ca = page_cs_render(
                    &page_cs_page("/DeviceGray", body, true, None),
                    bpc,
                    bits,
                    false,
                );
                assert!(alone.plates == with_ca.plates, "{}", what(body));
                assert_eq!(page_cs_count(&alone), (1, 1), "{}", what(body));
            }
            let srgb = page_cs_render(
                &page_cs_page(
                    "[/ICCBased 5 0 R]",
                    "0.2 0.7 0.4 rg",
                    false,
                    Some(("/N 3", SRGB)),
                ),
                bpc,
                bits,
                false,
            );
            let rgb = page_cs_render(
                &page_cs_page("/DeviceRGB", "0.2 0.7 0.4 rg", false, None),
                bpc,
                bits,
                false,
            );
            assert!(
                srgb.plates == rgb.plates,
                "{}",
                what("/CS sRGB = /CS /DeviceRGB")
            );
            assert_eq!(page_cs_count(&srgb), (1, 1), "{}", what("/CS sRGB"));
            for (cs, profile) in [
                ("/DeviceCMYK", None),
                ("[/ICCBased 5 0 R]", Some(("/N 4", ISOCOATED))),
            ] {
                for body in ["0.5 g", "0.2 0.4 0.6 0.1 k", "0.2 0.7 0.4 rg"] {
                    let got =
                        page_cs_render(&page_cs_page(cs, body, false, profile), bpc, bits, false);
                    let flat = page_cs_render(&fill(body), bpc, bits, false);
                    assert!(
                        got.plates == flat.plates,
                        "{}",
                        what(&format!("{cs} {body}"))
                    );
                    assert_eq!(page_cs_count(&got), (0, 0), "{}", what(cs));
                }
            }
        }
    }
}

/// S1-50 C9, step 5.3: `Composes` (the sheet decision) and `compositor_enabled` (the census)
/// keep a page group `/CS /DeviceRGB` without transparency, and not a `/CS /DeviceCMYK` one (the
/// output) or a page without a group.
#[test]
fn page_cs_composes_keeps_group() {
    for (cs, want) in [
        (Some("/DeviceRGB"), true),
        (Some("/DeviceCMYK"), false),
        (None, false),
    ] {
        let pdf = match cs {
            Some(cs) => page_cs_page(cs, "0 0 0 1 k", false, None),
            None => fill("0 0 0 1 k"),
        };
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let composes = ifpdf_render::Composes::new(&doc, true).unwrap();
        assert_eq!(composes.page(&page).unwrap(), want, "Composes, {cs:?}");
        assert_eq!(
            ifpdf_render::compositor_enabled(&doc, &page, true, &Default::default()).unwrap(),
            want,
            "compositor_enabled, {cs:?}"
        );
    }
}

/// Scene 15 (S1-50 C10, ISO 32000-2 §11.7.2): RGB-γ1,8 and Gray-γ1,8, the CalRGB and CalGray
/// of `measurements.md` M:506–561 built by the landing-2 builder (`cal_profile_bytes`).
fn s15_profiles() -> (Vec<u8>, Vec<u8>) {
    let white = [0.9642, 1.0, 0.8249];
    let rgb = ifpdf_color::transform_api::cal_profile_bytes(
        white,
        [0.0; 3],
        &[1.8, 1.8, 1.8],
        Some([
            0.4361, 0.2225, 0.0139, 0.3851, 0.7169, 0.0971, 0.1431, 0.0606, 0.7141,
        ]),
    );
    let gray = ifpdf_color::transform_api::cal_profile_bytes(white, [0.0; 3], &[1.8], None);
    (rgb, gray)
}

const S15_TINT_K: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";
const S15_TINT_C: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";

/// A scene-15 page: page group `/CS page_cs` (none — no page group), page `/ColorSpace`
/// entries `defaults` (`/DefaultCMYK`, `/DefaultRGB`) besides the scene's spaces, `body`
/// filling the page (with a form — the whole content), and an isolated form group `/F`
/// (`/CS`, body filling it) without own `/Resources`. Objects: 5 PSO, 6 ISOcoated, 7
/// RGB-γ1,8, 8 Gray-γ1,8, 9 sRGB, 10 the form.
fn s15_page(page_cs: Option<&str>, defaults: &str, body: &str, form: Option<(&str, &str)>) -> Pdf {
    let (rgb18, gray18) = s15_profiles();
    let mut pdf = match form {
        Some(_) => Pdf::new("0 0 72 72", body),
        None => fill(body),
    };
    if let Some(cs) = page_cs {
        pdf.page
            .push_str(&format!(" /Group << /S /Transparency /CS {cs} >>"));
    }
    pdf.resources = format!(
        "/ColorSpace << /P [/ICCBased 5 0 R] /G [/ICCBased 7 0 R] /S [/ICCBased 9 0 R] \
         /Bk [/Separation /Black /DeviceCMYK {S15_TINT_K}] \
         /Cy [/Separation /Cyan /DeviceCMYK {S15_TINT_C}] \
         /Sa [/Separation /SpotA /DeviceCMYK {S15_TINT_C}] \
         /All [/Separation /All /DeviceCMYK {S15_TINT_K}] \
         /X [/Indexed /DeviceRGB 0 <33B366>] {defaults} >> \
         /ExtGState << /O << /OP true /op true /OPM 1 >> >> /XObject << /F 10 0 R >>"
    );
    pdf.objects.push(stream("/N 4", common::PSO));
    pdf.objects.push(stream("/N 4", ISOCOATED));
    pdf.objects.push(stream("/N 3", &rgb18));
    pdf.objects.push(stream("/N 1", &gray18));
    pdf.objects.push(stream("/N 3", SRGB));
    let (cs, inner) = form.unwrap_or(("/DeviceRGB", ""));
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
             /Group << /S /Transparency /I true /CS {cs} >>"
        ),
        format!("{inner} 0 0 72 72 re f").as_bytes(),
    ));
    pdf
}

/// Render of a scene-15 page and its C10 count with the number of its records.
fn s15_render(pdf: &Pdf, bpc: bool, bits: Bits) -> (ifpdf_render::Rendered, u64, usize) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    let rendered = render(&doc, &page, &options).unwrap_or_else(|e| panic!("render: {e}"));
    let records = rendered
        .warnings
        .iter()
        .filter(|w| w.text.starts_with(ifpdf_render::GROUP_CIE_BY_STANDARD))
        .count();
    let count = rendered.spent.color_gs_differs[ifpdf_render::ColorKind::GroupCie.index()];
    (rendered, count, records)
}

/// Scene 15 (a)–(i) (S1-50 C10, D:244–254; ISO 32000-2 §11.7.2): the values are the lcms
/// chains of `measurements.md` M:506–561, rows `с15…` (8 bit without, with BPC; 16 bit
/// without, with BPC); tolerance D:244 — ±1 level of 8 bit (the builder's s15Fixed16 and
/// `para` against the lcms profile) plus ±2 of the group buffer (every case goes through a
/// page or form group buffer), at 16 bit in levels of 8 bit. The C10 count and its record
/// are > 0 where a Device object or a Device group space takes the rule (gs: the former
/// link, variants V1, V3 of step 5.0), 0 where the object is an ICCBased (by `/Default*`
/// too) and where gs does the same (V2: Cyan…Black as components of the ICC CMYK group, no
/// OPM for an ICCBased CMYK). (g) OPM 1: an ICCBased CMYK (by `/DefaultCMYK`) has no OPM —
/// the same as `0 0 0 0.5 k` alone, byte for byte.
#[test]
fn group_cie_scene15() {
    const K1: [[u16; 4]; 4] = [
        [156, 138, 139, 135],
        [169, 168, 178, 197],
        [39941, 35406, 35616, 34560],
        [43350, 43094, 45597, 50540],
    ];
    const C05: [[u16; 4]; 4] = [
        [124, 3, 3, 0],
        [131, 5, 6, 0],
        [31817, 912, 894, 0],
        [33716, 1420, 1548, 0],
    ];
    const OPM: [[u16; 4]; 4] = [
        [154, 87, 78, 37],
        [169, 94, 82, 45],
        [39573, 22411, 20096, 9648],
        [43392, 24111, 21129, 11666],
    ];
    const G18: [[u16; 4]; 4] = [
        [171, 0, 172, 0],
        [168, 0, 168, 0],
        [43922, 0, 44162, 0],
        [43054, 0, 43070, 0],
    ];
    const SRGB18: [[u16; 4]; 4] = [
        [188, 0, 197, 0],
        [184, 0, 191, 0],
        [48261, 0, 50590, 0],
        [47121, 210, 48997, 0],
    ];
    const GRAY18: [[u16; 4]; 4] = [
        [112, 89, 89, 35],
        [110, 87, 87, 33],
        [28869, 22809, 22795, 9158],
        [28394, 22371, 22397, 8598],
    ];
    const E: [[u16; 4]; 4] = [
        [62, 99, 136, 25],
        [63, 106, 151, 30],
        [15891, 25428, 34886, 6491],
        [16247, 27194, 38783, 7799],
    ];
    const F_CMYK: [[u16; 4]; 4] = [
        [170, 3, 172, 0],
        [167, 4, 167, 0],
        [43730, 964, 44054, 0],
        [42800, 1164, 42920, 0],
    ];
    const G_K: [[u16; 4]; 4] = [
        [166, 142, 140, 150],
        [195, 172, 160, 209],
        [42520, 36554, 35886, 38633],
        [49970, 44104, 41076, 53671],
    ];
    let p = Some("[/ICCBased 5 0 R]");
    let g = Some("[/ICCBased 7 0 R]");
    let dcmyk = "/DefaultCMYK [/ICCBased 6 0 R]";
    // (label, page /CS, defaults, body, form, rows, counted)
    type S15Case<'a> = (
        &'a str,
        Option<&'a str>,
        &'a str,
        &'a str,
        Option<(&'a str, &'a str)>,
        [[u16; 4]; 4],
        bool,
    );
    let cases: Vec<S15Case<'_>> = vec![
        ("(a) k", p, "", "0 0 0 1 k", None, K1, true),
        ("(a) Black", p, "", "/Bk cs 1 scn", None, K1, false),
        ("(a) Cyan", p, "", "/Cy cs 0.5 scn", None, C05, false),
        (
            "(a) OPM",
            p,
            "",
            "0.5 0 0 0 k 0 0 72 72 re f /O gs 0 0 0 0.5 k",
            None,
            OPM,
            true,
        ),
        ("(b) rg", g, "", "0.2 0.7 0.4 rg", None, G18, true),
        (
            "(b) sRGB",
            g,
            "",
            "/S cs 0.2 0.7 0.4 scn",
            None,
            SRGB18,
            false,
        ),
        (
            "(b) Gray form",
            g,
            "",
            "/F Do",
            Some(("[/ICCBased 8 0 R]", "0.5 g")),
            GRAY18,
            true,
        ),
        (
            "(c)",
            g,
            "",
            "/F Do",
            Some(("/DeviceRGB", "0.2 0.7 0.4 rg")),
            G18,
            true,
        ),
        (
            "(e)",
            p,
            "",
            "/F Do",
            Some(("/DeviceRGB", "0.2 0.4 0.6 0.1 k")),
            E,
            true,
        ),
        ("(f) Indexed", g, "", "/X cs 0 scn", None, G18, true),
        (
            "(f) CMYK form",
            g,
            "",
            "/F Do",
            Some(("/DeviceCMYK", "0.2 0.7 0.4 rg")),
            F_CMYK,
            true,
        ),
        ("(g) k", p, dcmyk, "0 0 0 1 k", None, G_K, false),
        ("(g) Black", p, dcmyk, "/Bk cs 1 scn", None, K1, false),
        (
            "(h)",
            Some("/DeviceCMYK"),
            "/DefaultCMYK [/ICCBased 5 0 R]",
            "0 0 0 1 k",
            None,
            K1,
            false,
        ),
        (
            "(i)",
            Some("/DeviceRGB"),
            "/DefaultRGB [/ICCBased 7 0 R]",
            "0.2 0.7 0.4 rg",
            None,
            G18,
            false,
        ),
    ];
    for (label, page_cs, defaults, body, form, rows, counted) in cases {
        let pdf = s15_page(page_cs, defaults, body, form);
        for (i, (bits, bpc)) in [
            (Bits::Eight, false),
            (Bits::Eight, true),
            (Bits::Sixteen, false),
            (Bits::Sixteen, true),
        ]
        .into_iter()
        .enumerate()
        {
            let (rendered, count, records) = s15_render(&pdf, bpc, bits);
            let level = if bits == Bits::Eight { 1 } else { 257 };
            near(
                cmyk_at(&rendered, 36, 36),
                rows[i],
                3 * level,
                &format!("{label} {bits:?} bpc {bpc}"),
            );
            assert_eq!(
                (count > 0, records),
                (counted, usize::from(counted)),
                "{label} {bits:?} bpc {bpc}: count {count}"
            );
        }
    }
    // (g) OPM 1 under `/DefaultCMYK`: no OPM, the overprinting paint alone.
    for bits in [Bits::Eight, Bits::Sixteen] {
        for bpc in [false, true] {
            let over = s15_page(
                p,
                dcmyk,
                "0.5 0 0 0 k 0 0 72 72 re f /O gs 0 0 0 0.5 k",
                None,
            );
            let alone = s15_page(p, dcmyk, "0 0 0 0.5 k", None);
            let (a, count, _) = s15_render(&over, bpc, bits);
            let (b, _, _) = s15_render(&alone, bpc, bits);
            assert_eq!(
                a.plates.planes, b.plates.planes,
                "(g) OPM {bits:?} bpc {bpc}"
            );
            assert_eq!(count, 0, "(g) OPM {bits:?} bpc {bpc}");
        }
    }
}

/// Scene 15 (d) (§11.7.3 NOTE 2, scene 12): `/All` 1 in an isolated `/DeviceRGB` form group
/// over SpotA 1 — RGB (0, 0, 0) in the group, after conversion as `0 0 0 rg` of scene 12 (C220
/// M200 Y170 K237 with BPC, C216 M198 Y186 K243 without; ±1 builder-free, ±2 buffer), SpotA
/// 255; not a C10 case: count 0.
#[test]
fn group_cie_scene15_all() {
    let pdf = s15_page(
        None,
        "",
        "/Sa cs 1 scn 0 0 72 72 re f /F Do",
        Some(("/DeviceRGB", "/All cs 1 scn")),
    );
    for (bpc, want) in [(true, [220, 200, 170, 237]), (false, [216, 198, 186, 243])] {
        let (rendered, count, records) = s15_render(&pdf, bpc, Bits::Eight);
        near(
            cmyk_at(&rendered, 36, 36),
            want,
            3,
            &format!("(d) bpc {bpc}"),
        );
        let spot = match &rendered.plates.planes[4].samples {
            Samples::U8(v) => v[36 * rendered.plates.width as usize + 36],
            Samples::U16(_) => unreachable!(),
        };
        assert_eq!(spot, 255, "(d) SpotA bpc {bpc}");
        assert_eq!((count, records), (0, 0), "(d) bpc {bpc}");
    }
}

/// Three C9 pages (scene 5): the page group alone turns the compositor on.
fn page_cs_pages() -> Vec<(&'static str, Pdf)> {
    vec![
        (
            "C9 /DeviceRGB k",
            page_cs_page("/DeviceRGB", "0 0 0 1 k", false, None),
        ),
        (
            "C9 /DeviceRGB g",
            page_cs_page("/DeviceRGB", "0.5 g", false, None),
        ),
        (
            "C9 /DeviceGray rg",
            page_cs_page("/DeviceGray", "0.2 0.7 0.4 rg", false, None),
        ),
    ]
}

/// A10 (step 5.1, C9): plates, `Spent` and records do not depend on bands, threads and
/// passes.
#[test]
fn page_cs_count_bands_and_passes() {
    bands_and_passes(page_cs_pages(), ifpdf_render::ColorKind::PageCs);
}

/// A11 (step 5.1, C9): two renders and 18 threads byte for byte.
#[test]
fn page_cs_count_deterministic() {
    for (name, pdf) in &page_cs_pages() {
        deterministic(name, pdf, ifpdf_render::ColorKind::PageCs);
    }
}

/// Three C10 pages (scene 15 (a), (b), (e)).
fn group_cie_pages() -> Vec<(&'static str, Pdf)> {
    vec![
        (
            "C10 (a) k",
            s15_page(Some("[/ICCBased 5 0 R]"), "", "0 0 0 1 k", None),
        ),
        (
            "C10 (b) rg",
            s15_page(Some("[/ICCBased 7 0 R]"), "", "0.2 0.7 0.4 rg", None),
        ),
        (
            "C10 (e) form",
            s15_page(
                Some("[/ICCBased 5 0 R]"),
                "",
                "/F Do",
                Some(("/DeviceRGB", "0.2 0.4 0.6 0.1 k")),
            ),
        ),
    ]
}

/// A10 (step 5.2, C10): plates, `Spent` and records do not depend on bands, threads and
/// passes.
#[test]
fn group_cie_count_bands_and_passes() {
    bands_and_passes(group_cie_pages(), ifpdf_render::ColorKind::GroupCie);
}

/// A11 (step 5.2, C10): two renders and 18 threads byte for byte.
#[test]
fn group_cie_count_deterministic() {
    for (name, pdf) in &group_cie_pages() {
        deterministic(name, pdf, ifpdf_render::ColorKind::GroupCie);
    }
}

// ---- Landing 8 (C11, C12): `/UseBlackPtComp`, default `bpc: false`, ISO 18619 (D:326–344) ----

/// Render with `bpc`, `bits`; `c12` — kind C12 in the set (the gs rule: the lcms flag).
fn l8_render(pdf: &Pdf, bpc: bool, bits: Bits, c12: bool) -> ifpdf_render::Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = bits;
    options.bpc = bpc;
    if c12 {
        options.color_gs = ifpdf_render::ColorGs::NONE.with(ifpdf_render::ColorKind::BpcIso);
    }
    render(&doc, &page, &options).unwrap_or_else(|e| panic!("render: {e}"))
}

/// Counts of C11 and C12 at the depth of the render and their records.
fn l8_counts(r: &ifpdf_render::Rendered) -> ([u64; 2], [usize; 2]) {
    let records = |start: &str| {
        r.warnings
            .iter()
            .filter(|w| w.text.starts_with(start))
            .count()
    };
    let kinds = &r.spent.color_gs_differs;
    (
        [
            kinds[ifpdf_render::ColorKind::Bpc.index()],
            kinds[ifpdf_render::ColorKind::BpcIso.index()],
        ],
        [
            records(ifpdf_render::BPC_KEY_BY_STANDARD),
            records(ifpdf_render::BPC_ISO_BY_STANDARD),
        ],
    )
}

/// `/B` = `<< /UseBlackPtComp /{key} >>` in the resources `res` (without `<< >>`).
fn l8_ext(key: Option<&str>) -> String {
    key.map_or(String::new(), |key| {
        format!(" /ExtGState << /B << /UseBlackPtComp /{key} >> >>")
    })
}

/// A page under `/{ri} ri`: `/S cs {fill} scn` in `space` (profile `profile` as object 5),
/// after `/B gs` when `key` is set.
fn l8_page(space: &str, profile: Option<&[u8]>, fill: &str, ri: &str, key: Option<&str>) -> Pdf {
    let gs = if key.is_some() { "/B gs " } else { "" };
    let mut pdf = Pdf::new(
        "0 0 72 72",
        &format!("/{ri} ri {gs}/S cs {fill} scn 0 0 72 72 re f"),
    );
    pdf.resources = format!("/ColorSpace << /S {space} >>{}", l8_ext(key));
    if let Some(bytes) = profile {
        pdf.objects.push(stream("/N 3", bytes));
    }
    pdf
}

/// Scene 13 and the key (D:327, D:328): Lab D50 L 0…12 and ICCBased sRGB at R and S into the
/// default set (ISOcoated v2). Without a key the option decides: `false` — the "without BPC"
/// numbers, `true` — "with BPC"; `/ON` at `false` gives "with BPC", `/OFF` at `true` "without"
/// (8 bit: the constants of D:327; 16 bit: the same relation, two paths to one answer). With
/// `/ON` at S the ISO 18619 mode equals the lcms flag on these pairs ("equal", step 6.0 (b)).
/// At A the key changes nothing (§8.6.5.9: treated as `OFF`). C11 counts the fill where the
/// key changed the mode (one record), C12 none of these pairs.
#[test]
fn bpc_key_scene13() {
    const R_OFF: [[u16; 4]; 5] = [
        [216, 198, 186, 243],
        [217, 200, 183, 242],
        [218, 201, 180, 241],
        [219, 202, 177, 240],
        [220, 200, 170, 237],
    ];
    const R_ON: [[u16; 4]; 5] = [
        [220, 200, 170, 237],
        [211, 189, 164, 227],
        [200, 178, 160, 217],
        [194, 172, 156, 208],
        [189, 165, 153, 199],
    ];
    const S_OFF: [[u16; 4]; 5] = [
        [216, 198, 186, 243],
        [206, 186, 175, 230],
        [197, 174, 163, 217],
        [190, 167, 158, 205],
        [184, 160, 153, 193],
    ];
    const S_ON: [[u16; 4]; 5] = [
        [215, 196, 184, 241],
        [205, 184, 173, 228],
        [196, 172, 162, 215],
        [189, 166, 157, 203],
        [183, 159, 152, 192],
    ];
    // Pages without a key, with `/ON`, `/OFF`, `/Foo`; the "without BPC" and "with BPC" numbers.
    struct Case {
        what: String,
        pages: [Pdf; 4],
        off: [u16; 4],
        on: [u16; 4],
    }
    let case = |what: String, space: &str, profile: Option<&[u8]>, fill: &str, ri: &str| {
        let page = |key| l8_page(space, profile, fill, ri, key);
        let pages = [
            page(None),
            page(Some("ON")),
            page(Some("OFF")),
            page(Some("Foo")),
        ];
        move |off, on| Case {
            what,
            pages,
            off,
            on,
        }
    };
    let mut cases = Vec::new();
    for (ri, off, on) in [
        ("RelativeColorimetric", R_OFF, R_ON),
        ("Saturation", S_OFF, S_ON),
    ] {
        for (i, l) in ["0", "3", "6", "9", "12"].iter().enumerate() {
            let fill = format!("{l} 0 0");
            cases.push(case(format!("Lab L {l} {ri}"), LAB_D50, None, &fill, ri)(
                off[i], on[i],
            ));
        }
    }
    for (ri, f, off, on) in [
        (
            "RelativeColorimetric",
            "0 0 0",
            [216, 198, 186, 243],
            [220, 200, 170, 237],
        ),
        (
            "RelativeColorimetric",
            "0.05 0.05 0.05",
            [217, 200, 182, 242],
            [208, 187, 163, 225],
        ),
        (
            "Saturation",
            "0 0 0",
            [216, 198, 186, 243],
            [215, 196, 184, 241],
        ),
    ] {
        let space = "[/ICCBased 5 0 R]";
        cases.push(case(format!("sRGB {f} {ri}"), space, Some(SRGB), f, ri)(
            off, on,
        ));
    }
    for Case {
        what,
        pages: [none, on, off, foo],
        off: want_off,
        on: want_on,
    } in &cases
    {
        for bits in [Bits::Eight, Bits::Sixteen] {
            let px = |pdf: &Pdf, bpc: bool| {
                let r = l8_render(pdf, bpc, bits, false);
                (cmyk_at(&r, 36, 36), l8_counts(&r))
            };
            let (n0, c_n0) = px(none, false);
            let (n1, c_n1) = px(none, true);
            let (on0, c_on0) = px(on, false);
            let (on1, c_on1) = px(on, true);
            let (off1, c_off1) = px(off, true);
            let (off0, c_off0) = px(off, false);
            let (foo1, _) = px(foo, true);
            if bits == Bits::Eight {
                assert_eq!(n0, *want_off, "{what}: no key, bpc false");
                assert_eq!(n1, *want_on, "{what}: no key, bpc true");
            }
            assert_eq!(on0, n1, "{what} {bits:?}: /ON at bpc false = with BPC");
            assert_eq!(on1, n1, "{what} {bits:?}: /ON at bpc true");
            assert_eq!(off1, n0, "{what} {bits:?}: /OFF at bpc true = without BPC");
            assert_eq!(off0, n0, "{what} {bits:?}: /OFF at bpc false");
            assert_eq!(foo1, n1, "{what} {bits:?}: /Foo = Default");
            for (c, key_changed) in [
                (c_n0, false),
                (c_n1, false),
                (c_on0, true),
                (c_on1, false),
                (c_off1, true),
                (c_off0, false),
            ] {
                let want = ([u64::from(key_changed), 0], [usize::from(key_changed), 0]);
                assert_eq!(c, want, "{what} {bits:?}: counts and records C11, C12");
            }
        }
    }
    // `/Foo`: `Default` with a `pdf.content` note.
    let r = l8_render(&cases[0].pages[3], true, Bits::Eight, false);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("/UseBlackPtComp")),
        "/Foo: note {:?}",
        r.warnings
    );
    // The key changes the link within a page (D:319): the same colour before and after
    // `/B gs` with `/OFF` at `bpc: true` takes the two modes; one event changed.
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "/S cs 6 0 0 scn 0 0 36 72 re f /B gs 6 0 0 scn 36 0 36 72 re f",
    );
    pdf.resources = format!("/ColorSpace << /S {LAB_D50} >>{}", l8_ext(Some("OFF")));
    let r = l8_render(&pdf, true, Bits::Eight, false);
    assert_eq!(cmyk_at(&r, 18, 36), R_ON[2], "before /OFF");
    assert_eq!(cmyk_at(&r, 54, 36), R_OFF[2], "after /OFF");
    assert_eq!(l8_counts(&r), ([1, 0], [1, 0]), "one event changed");
    // AbsoluteColorimetric: never BPC, the key changes nothing and is not counted.
    for key in ["ON", "OFF"] {
        let page = |key| l8_page(LAB_D50, None, "6 0 0", "AbsoluteColorimetric", key);
        for bpc in [false, true] {
            let a = l8_render(&page(Some(key)), bpc, Bits::Eight, false);
            let b = l8_render(&page(None), false, Bits::Eight, false);
            assert_eq!(
                cmyk_at(&a, 36, 36),
                cmyk_at(&b, 36, 36),
                "A /{key} bpc {bpc}"
            );
            assert_eq!(l8_counts(&a), ([0, 0], [0, 0]), "A /{key} bpc {bpc}");
        }
    }
}

/// C12 and C11 under a proof profile (S1-50 diff review Ц8б–Ц12, second round, findings 1
/// and 2): `[/ICCBased PSO]` `0 0 0 1` with the proof sRGB-v4 over the default output. At
/// Perceptual the first leg PSO → sRGB-v4 takes ISO 18619, which differs from the lcms flag
/// on that pair (scene 17 (c); `crates/ifpdf-icc/src/tests/bpc.tsv`): at `bpc: true` C12
/// counts the fill (one event, one record), at `false` nothing. At Absolute the return leg
/// sRGB-v4 → output runs at RelativeColorimetric and takes the mode: `/ON` at `bpc: false`
/// changes the plates against the page without the key, and C11 counts it (one event, one
/// record).
#[test]
fn bpc_counts_under_a_proof() {
    let render_proofed = |ri: &str, key: Option<&str>, bpc: bool| {
        let gs = if key.is_some() { "/B gs " } else { "" };
        let mut pdf = Pdf::new(
            "0 0 72 72",
            &format!("/{ri} ri {gs}/S cs 0 0 0 1 scn 0 0 72 72 re f"),
        );
        pdf.resources = format!("/ColorSpace << /S [/ICCBased 5 0 R] >>{}", l8_ext(key));
        pdf.objects.push(stream("/N 4", common::PSO));
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = Options::new(72);
        options.bpc = bpc;
        let mut overrides = ifpdf_color::Overrides::default();
        overrides.proof = Some(std::sync::Arc::from(v4(SRGB)));
        options.keys = ifpdf_render::Keys {
            color: Some(std::sync::Arc::new(overrides)),
            ..ifpdf_render::Keys::default()
        };
        render(&doc, &page, &options).unwrap_or_else(|e| panic!("render: {e}"))
    };
    let p = "Perceptual";
    assert_eq!(
        l8_counts(&render_proofed(p, None, true)),
        ([0, 1], [0, 1]),
        "P, bpc: true"
    );
    assert_eq!(
        l8_counts(&render_proofed(p, None, false)),
        ([0, 0], [0, 0]),
        "P, bpc: false"
    );
    let a = "AbsoluteColorimetric";
    let keyed = render_proofed(a, Some("ON"), false);
    assert_ne!(
        cmyk_at(&keyed, 36, 36),
        cmyk_at(&render_proofed(a, None, false), 36, 36),
        "A: /ON acts on the return leg"
    );
    assert_eq!(l8_counts(&keyed), ([1, 0], [1, 0]), "A /ON, bpc: false");
}

/// The key in a Type 3 glyph and a pattern cell (D:328; ISO 32000-2 §8.6.8: ignored in a `d1`
/// glyph and an uncoloured pattern): `/OFF` there at `bpc: true` leaves the DeviceRGB black of
/// the page "with BPC" (scene 13, sRGB (0, 0, 0) at R); in a `d0` glyph and a coloured
/// pattern the same `/OFF` acts ("without BPC").
#[test]
fn bpc_key_ignored_in_d1_glyph_and_uncoloured_pattern() {
    const WITH: [u16; 4] = [220, 200, 170, 237];
    const WITHOUT: [u16; 4] = [216, 198, 186, 243];
    let glyph = |d: &str| {
        let mut pdf = Pdf::new("0 0 72 72", "0 0 0 rg BT /T 72 Tf 0 0 Td (a) Tj ET");
        pdf.resources = "/Font << /T 5 0 R >>".into();
        let metrics = if d == "d1" {
            "1000 0 0 0 1000 1000 d1"
        } else {
            "1000 0 d0"
        };
        pdf.objects.push(
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 \
                 0 0.001 0 0] /CharProcs << /a 6 0 R >> /Encoding << /Differences [97 /a] >> \
                 /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << {} >> >>",
                l8_ext(Some("OFF"))
            )
            .into_bytes(),
        );
        pdf.objects.push(stream(
            "",
            format!("{metrics} /B gs 0 0 1000 1000 re f").as_bytes(),
        ));
        pdf
    };
    let pattern = |paint: u8| {
        let (cs, fill) = if paint == 2 {
            ("[/Pattern /DeviceRGB]", "0 0 0 /P scn")
        } else {
            ("/Pattern", "/P scn")
        };
        let mut pdf = Pdf::new("0 0 72 72", &format!("/Q cs {fill} 0 0 72 72 re f"));
        pdf.resources = format!("/ColorSpace << /Q {cs} >> /Pattern << /P 5 0 R >>");
        let body = if paint == 2 {
            "/B gs 0 0 72 72 re f"
        } else {
            "/B gs 0 0 0 rg 0 0 72 72 re f"
        };
        pdf.objects.push(stream(
            &format!(
                "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 72 72] /XStep 72 \
                 /YStep 72 /Resources << {} >>",
                l8_ext(Some("OFF"))
            ),
            body.as_bytes(),
        ));
        pdf
    };
    for (what, pdf, want) in [
        ("d1 glyph", glyph("d1"), WITH),
        ("d0 glyph", glyph("d0"), WITHOUT),
        ("PaintType 2", pattern(2), WITH),
        ("PaintType 1", pattern(1), WITHOUT),
    ] {
        let r = l8_render(&pdf, true, Bits::Eight, false);
        assert_eq!(cmyk_at(&r, 36, 36), want, "{what}");
        let changed = u64::from(want == WITHOUT);
        assert_eq!(l8_counts(&r).0, [changed, 0], "{what}: C11, C12");
    }
}

/// A group buffer on `Do` (D:328; ISO 32000-2 §11.6.6): scene 6 (a), the group `[/ICCBased
/// sRGB]` under R, the key in the state at `Do` decides — `/ON` at `bpc: false` gives the
/// "with BPC" buffer conversion (C197 M89), `/OFF` at `true` the one without (C203 M91), with
/// the tolerance of the group buffer; C11 one event (the buffer conversion). The page group
/// `/CS /DeviceRGB` goes to the output by the option: `/ON` on the page changes nothing.
#[test]
fn bpc_key_group_buffer_and_page_group() {
    for bits in [Bits::Eight, Bits::Sixteen] {
        for (key, bpc, by) in [("ON", false, true), ("OFF", true, false)] {
            let mut pdf = icc_scene6("RelativeColorimetric", true);
            pdf.content = b"/B gs /F Do".to_vec();
            pdf.resources.push_str(&l8_ext(Some(key)));
            let r = l8_render(&pdf, bpc, bits, false);
            let (eight, sixteen) = scene6_r(by);
            near(
                cmyk_at(&r, 36, 36),
                by_bits(bits, eight, sixteen),
                buffer_tol(bits),
                &format!("/{key} at Do, bpc {bpc}, {bits:?}"),
            );
            assert_eq!(l8_counts(&r), ([1, 0], [1, 0]), "/{key} at Do, {bits:?}");
        }
        for bpc in [false, true] {
            let plain = page_cs_page("/DeviceRGB", "0.2 0.7 0.4 rg", false, None);
            let mut keyed = page_cs_page("/DeviceRGB", "/B gs 0.2 0.7 0.4 rg", false, None);
            keyed
                .resources
                .push_str(&l8_ext(Some(if bpc { "OFF" } else { "ON" })));
            let a = l8_render(&keyed, bpc, bits, false);
            let b = l8_render(&plain, bpc, bits, false);
            assert_eq!(a.plates.planes.len(), b.plates.planes.len());
            assert_eq!(
                cmyk_at(&a, 36, 36),
                cmyk_at(&b, 36, 36),
                "page group, bpc {bpc}"
            );
            assert_eq!(l8_counts(&a).0, [0, 0], "page group, bpc {bpc}");
        }
        let plain = page_cs_page("/DeviceRGB", "0.2 0.7 0.4 rg", false, None);
        assert_ne!(
            cmyk_at(&l8_render(&plain, false, bits, false), 36, 36),
            cmyk_at(&l8_render(&plain, true, bits, false), 36, 36),
            "the page group conversion depends on the option"
        );
    }
}

/// C12 at the buffer conversion: an isolated form group `/CS [/ICCBased PSO]` filled in its
/// own space (identity into the buffer) under `/Perceptual ri`, so the one ICC link of the page
/// is the buffer conversion PSO → output at P. At `bpc: true` C12 counts it (one record); at
/// `bpc: false` there is no black point compensation and no C12 count.
#[test]
fn bpc_iso_count_group_buffer() {
    let mut pdf = Pdf::new("0 0 72 72", "/Perceptual ri /F Do");
    pdf.resources = "/XObject << /F 6 0 R >>".into();
    pdf.objects.push(stream("/N 4", common::PSO));
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Resources << /ColorSpace << /P \
         [/ICCBased 5 0 R] >> >> /Group << /S /Transparency /I true /CS [/ICCBased 5 0 R] >>",
        b"/P cs 0 0 0 1 scn 0 0 72 72 re f",
    ));
    for bits in [Bits::Eight, Bits::Sixteen] {
        let (counts, records) = l8_counts(&l8_render(&pdf, true, bits, false));
        assert!(
            counts[1] >= 1 && records[1] == 1,
            "bpc true, {bits:?}: C12 count {}, records {}",
            counts[1],
            records[1]
        );
        let (counts, records) = l8_counts(&l8_render(&pdf, false, bits, false));
        assert_eq!((counts[1], records[1]), (0, 0), "bpc false, {bits:?}: C12");
    }
}

/// A profile of the set with version 4.3 in bytes 8–11 of its header (the "-v4" profiles of
/// step 6.0).
fn v4(bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[8..12].copy_from_slice(&[4, 0x30, 0, 0]);
    out
}

/// Scene 17 (c) (D:342): an isolated form group `/CS [/ICCBased sRGB-v4]` under `/{ri} ri`
/// with `[/ICCBased PSO]` `0 0 0 1` (left half) and `0.6 0.5 0.5 0.9` (right half), after
/// `/B gs` of `key` inside the group; or (`rgb`) the same group with the two RGB values in its
/// own space (identity into the buffer; 16-bit values).
fn scene17(ri: &str, key: Option<&str>, rgb: Option<[[u16; 3]; 2]>) -> Pdf {
    let gs = if key.is_some() { "/B gs " } else { "" };
    let body = match rgb {
        None => format!("{gs}/P cs 0 0 0 1 scn 0 0 36 72 re f 0.6 0.5 0.5 0.9 scn 36 0 36 72 re f"),
        Some([a, b]) => {
            let v = |c: [u16; 3]| {
                c.map(|x| format!("{:.9}", f64::from(x) / 65535.0))
                    .join(" ")
            };
            format!(
                "/R cs {} scn 0 0 36 72 re f {} scn 36 0 36 72 re f",
                v(a),
                v(b)
            )
        }
    };
    let mut pdf = Pdf::new("0 0 72 72", &format!("/{ri} ri /F Do"));
    pdf.resources = "/XObject << /F 7 0 R >>".into();
    pdf.objects.push(stream("/N 4", common::PSO));
    pdf.objects.push(stream("/N 3", &v4(SRGB)));
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Resources << /ColorSpace << /P \
             [/ICCBased 5 0 R] /R [/ICCBased 6 0 R] >>{} >> /Group << /S /Transparency /I true \
             /CS [/ICCBased 6 0 R] >>",
            l8_ext(key)
        ),
        body.as_bytes(),
    ));
    pdf
}

/// Scene 17 (c) (D:342): the link PSO → sRGB-v4 inside the group takes the mode of the key
/// and the option — none (`/OFF`, or no key at `false`), ISO 18619 (`/ON`, or no key at
/// `true`), the lcms flag (the same with kind C12 in the set). Plates: the group filled with
/// the step 6.0 constants of that mode in its own space (16-bit link outputs of
/// `crates/ifpdf-icc/src/tests/bpc.tsv`, rows PSO → sRGB-v4; the 8-bit ones are step 6.0 (a));
/// the modes differ by more than 100 levels of 16 bit there. C11 — 2 (two colour
/// events) where the key changed the mode, C12 — 2 where ISO 18619 (the pair differs from
/// lcms), with C12 in the set the same count and record (the standard rule counts, D:342,
/// D:312) and the lcms output.
#[test]
fn bpc_scene17_group_modes() {
    let constants = |ri: &str, mode: &str| -> [[u16; 3]; 2] {
        match (ri, mode) {
            ("Perceptual", "none") => [[7811, 6330, 5347], [5595, 5232, 4619]],
            ("Perceptual", "lcms") => [[6142, 6807, 6272], [3053, 5792, 5653]],
            ("Perceptual", _) => [[7644, 6128, 5109], [5359, 4985, 4351]],
            (_, "none") => [[8258, 6509, 5408], [5745, 5425, 4857]],
            (_, "lcms") => [[6957, 6906, 6205], [3739, 5892, 5723]],
            _ => [[8056, 6259, 5101], [5455, 5129, 4526]],
        }
    };
    let mut bad = Vec::new();
    for bits in [Bits::Eight, Bits::Sixteen] {
        // The twin depends on (ri, mode, bpc, c12) at this depth only: rendered once each.
        let mut twins = std::collections::HashMap::new();
        // The twin's RGB reaches the buffer by another quantisation path than the link output:
        // 16 bit — the group buffer tolerance of this file (`buffer_tol`, measured up to 9
        // levels); 8 bit — one level of the 8-bit RGB buffer, up to 4 plate levels in the dark
        // Perceptual table (measured: ISO 18619 at P, right half, Y 172 against 176).
        let tol = if bits == Bits::Sixteen {
            buffer_tol(bits)
        } else {
            4
        };
        for ri in ["Perceptual", "Saturation"] {
            for key in [None, Some("ON"), Some("OFF")] {
                for bpc in [false, true] {
                    for c12 in [false, true] {
                        let on = match key {
                            Some("ON") => true,
                            Some(_) => false,
                            None => bpc,
                        };
                        let mode = match (on, c12) {
                            (false, _) => "none",
                            (true, true) => "lcms",
                            (true, false) => "iso",
                        };
                        let what = format!("{ri} {key:?} bpc {bpc} c12 {c12} {bits:?}");
                        let r = l8_render(&scene17(ri, key, None), bpc, bits, c12);
                        let t = twins.entry((ri, mode, bpc, c12)).or_insert_with(|| {
                            let twin = scene17(ri, None, Some(constants(ri, mode)));
                            let t = l8_render(&twin, bpc, bits, c12);
                            [cmyk_at(&t, 18, 36), cmyk_at(&t, 54, 36)]
                        });
                        for (x, want) in [18, 54].into_iter().zip(*t) {
                            let got = cmyk_at(&r, x, 36);
                            if got.iter().zip(want).any(|(g, w)| g.abs_diff(w) > tol) {
                                bad.push(format!("{what} x {x}: {got:?} against {want:?}"));
                            }
                        }
                        let changed = key.is_some() && on != bpc;
                        let want = (
                            [2 * u64::from(changed), 2 * u64::from(on)],
                            [usize::from(changed), usize::from(on)],
                        );
                        assert_eq!(l8_counts(&r), want, "{what}: counts, records C11, C12");
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} cases off:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The grey destination (D:343): `[/ICCBased ISOcoated]` and `[/ICCBased PSO]` `0 0 0 1` in an
/// isolated group `/CS /DeviceGray` (sGrey-v4, matrix/TRC: no §6.3.4.3 correction); the group
/// buffer goes to the CMYK output as K = 1 − g, so K16 = 65535 − the 16-bit link output of
/// D:343 (`measurements.md`, "Fourth brief revision", Е): R 11001 without BPC, 6561 with
/// (ISO 18619 at R = the lcms flag); P and S without BPC and with the lcms flag (C12 in the
/// set) one value, ISO 18619 another.
#[test]
fn bpc_grey_destination() {
    let page = |profile: &[u8], ri: &str| {
        let mut pdf = Pdf::new("0 0 72 72", &format!("/{ri} ri /F Do"));
        pdf.resources = "/XObject << /F 6 0 R >>".into();
        pdf.objects.push(stream("/N 4", profile));
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Resources << /ColorSpace << /I \
             [/ICCBased 5 0 R] >> >> /Group << /S /Transparency /I true /CS /DeviceGray >>",
            b"/I cs 0 0 0 1 scn 0 0 72 72 re f",
        ));
        pdf
    };
    // (profile, intent, without BPC = lcms flag, ISO 18619)
    let rows: [(&str, &[u8], &str, u16, u16); 5] = [
        ("ISOcoated", ISOCOATED, "RelativeColorimetric", 11001, 6561),
        ("ISOcoated", ISOCOATED, "Perceptual", 6376, 5767),
        ("ISOcoated", ISOCOATED, "Saturation", 5982, 5291),
        ("PSO", common::PSO, "Perceptual", 6634, 6440),
        ("PSO", common::PSO, "Saturation", 6876, 6637),
    ];
    for (name, profile, ri, none, iso) in rows {
        let pdf = page(profile, ri);
        let k = |bpc: bool, c12: bool| {
            let r = l8_render(&pdf, bpc, Bits::Sixteen, c12);
            (cmyk_at(&r, 36, 36), l8_counts(&r).0)
        };
        let lcms = if ri == "RelativeColorimetric" {
            iso
        } else {
            none
        };
        let ps = ri != "RelativeColorimetric";
        for (bpc, c12, g, c12_count) in [
            (false, false, none, 0),
            (false, true, none, 0),
            (true, false, iso, u64::from(ps)),
            (true, true, lcms, u64::from(ps)),
        ] {
            let (got, counts) = k(bpc, c12);
            // The group buffer tolerance (`buffer_tol`; the modes differ by 194 and more).
            let what = format!("{name} {ri} bpc {bpc} c12 {c12}");
            near(got, [0, 0, 0, 65535 - g], buffer_tol(Bits::Sixteen), &what);
            assert_eq!(
                counts,
                [0, c12_count],
                "{name} {ri} bpc {bpc} c12 {c12}: C11, C12"
            );
        }
    }
}

/// Pages of A10 and A11 for landing 8: scene 17 (c) with `/ON` at P and S (C11 and C12 at
/// `bpc: false`), and scene 13 Lab L 6 at R with `/ON` (C11 only).
fn bpc_pages() -> Vec<(&'static str, Pdf)> {
    vec![
        ("scene 17 P /ON", scene17("Perceptual", Some("ON"), None)),
        ("scene 17 S /ON", scene17("Saturation", Some("ON"), None)),
        (
            "scene 13 Lab L 6 R /ON",
            l8_page(LAB_D50, None, "6 0 0", "RelativeColorimetric", Some("ON")),
        ),
    ]
}

/// Kinds counted on the page `i` of [`bpc_pages`]: C11 and C12 on scene 17, C11 on scene 13.
fn bpc_kinds(i: usize) -> &'static [ifpdf_render::ColorKind] {
    use ifpdf_render::ColorKind::{Bpc, BpcIso};
    if i < 2 { &[Bpc, BpcIso] } else { &[Bpc] }
}

/// A10 (landing 8, C11 and C12): band rows 1, 2, 3, 7, threads 1 and 18, three passes; each
/// page rendered once for all its kinds.
#[test]
fn bpc_count_bands_and_passes() {
    for (i, page) in bpc_pages().into_iter().enumerate() {
        bands_and_passes_kinds(vec![page], bpc_kinds(i));
    }
}

/// A11 (landing 8, C11 and C12): two renders and 18 threads byte for byte.
#[test]
fn bpc_count_deterministic() {
    for (i, (name, pdf)) in bpc_pages().iter().enumerate() {
        deterministic_with(name, pdf, bpc_kinds(i), || Options::new(72));
    }
}
