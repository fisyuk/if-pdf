//! Растр сводимой страницы (бриф S1-59, П1б, «Проверки»): (а) равенство пластин, (б) нет
//! прозрачности, (в) композит без плашек, «K остаётся K», предиктор, «плашки не
//! теряются», нетронутое, недостижимое, версия, детерминизм.
mod common;

use std::sync::Arc;

use common::{COATED, UNCOATED, flattened, obj, open, params, plates_with, refused, saved, sweep};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{Flatten, error};
use ifpdf_model::{Name, Object};

/// Документ из одной страницы: `page` — ключи словаря страницы (без `/Contents`),
/// содержимое — объект 4, `rest` — с номера 5.
fn doc(page: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    objects.extend(rest);
    objects
}

/// Состояние `/G` с `ca 0.5` — объект 5.
const ALPHA: &str = "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>";
/// Процесс, затем прозрачный прямоугольник в вылете и внутри.
const PAINT: &str = "0.2 0.4 0 0 k 0 0 100 100 re f /G gs 0 0 0.7 0.1 k -5 -5 60 60 re f";

/// Плашки: Separation c запасными DeviceCMYK (тип 2), Lab (тип 2), ICC (тип 2) и DeviceCMYK
/// (тип 0), DeviceN [SpotC SpotD] с DeviceCMYK (тип 4) — объекты 6…9.
fn spot_rest() -> Vec<Vec<u8>> {
    vec![
        obj(ALPHA),
        obj(
            "<< /SA [/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] \
             /SB [/Separation /SpotB [/Lab << /WhitePoint [0.9505 1 1.089] \
             /Range [-100 100 -100 100] >>] << /FunctionType 2 /Domain [0 1] /C0 [100 0 0] \
             /C1 [50 60 40] /N 1 >>] \
             /SC [/DeviceN [/SpotC /SpotD] /DeviceCMYK 7 0 R] \
             /SE [/Separation /SpotE /DeviceCMYK 8 0 R] \
             /SF [/Separation /SpotF [/ICCBased 9 0 R] << /FunctionType 2 /Domain [0 1] \
             /C0 [1 1 1] /C1 [0.2 0.4 0.8] /N 1 >>] >>",
        ),
        stream_object(
            b"{ 0 exch 0 }",
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        ),
        stream_object(
            &[0, 0, 0, 0, 0x40, 0x80, 0, 0x20],
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] \
             /BitsPerSample 8",
        ),
        stream_object(common::RGB, "/N 3"),
    ]
}

fn spots(content: &str, max_channels: u8) -> (Vec<Vec<u8>>, Flatten) {
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /ColorSpace 6 0 R >>",
        content,
        spot_rest(),
    );
    let mut flatten = params();
    flatten.max_channels = max_channels;
    (objects, flatten)
}

fn names(list: &[Name]) -> Vec<String> {
    list.iter()
        .map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned())
        .collect()
}

#[test]
fn process_only_page_is_device_cmyk() {
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> >>",
        PAINT,
        vec![obj(ALPHA)],
    );
    let (report, output) = flattened(&objects, &params());
    assert_eq!(report.pages.len(), 1);
    let page = &report.pages[0];
    assert_eq!((page.width, page.height, page.dpi), (100, 100, 72));
    assert!(page.spots.is_empty());
    let (dict, _) = &common::raster_images(&output, &report)[0];
    assert_eq!(
        dict.get(b"ColorSpace"),
        Some(&Object::Name(Name::new("DeviceCMYK")))
    );
    for key in [&b"Interpolate"[..], b"Decode"] {
        assert!(dict.get(key).is_none());
    }
}

#[test]
fn spots_of_all_alternates_become_device_n_channels() {
    // Плашки 1 и 3+ (Separation и DeviceN, запасные DeviceCMYK, Lab, ICC; функции 0, 2, 4).
    for (content, expected) in [
        ("/G gs /SA cs 0.8 scn 10 10 50 50 re f", vec!["SpotA"]),
        (
            "/SA cs 1 scn 0 0 30 30 re f /G gs /SB cs 0.5 scn 20 20 30 30 re f \
             /SC cs 0.7 0.3 scn 40 40 30 30 re f /SE cs 1 scn 60 0 30 30 re f \
             /SF cs 0.6 scn 0 60 30 30 re f",
            vec!["SpotA", "SpotB", "SpotC", "SpotD", "SpotE", "SpotF"],
        ),
    ] {
        let (objects, flatten) = spots(content, 32);
        let (report, output) = flattened(&objects, &flatten);
        assert_eq!(names(&report.pages[0].spots), expected);
        let (dict, _) = &common::raster_images(&output, &report)[0];
        let Some(Object::Array(space)) = dict.get(b"ColorSpace") else {
            panic!("DeviceN массивом");
        };
        assert_eq!(space.len(), 4, "словаря атрибутов нет");
        assert_eq!(space[0], Object::Name(Name::new("DeviceN")));
    }
}

#[test]
fn zero_spot_plane_is_written() {
    // Плашка установлена `cs` и не нарисована — нулевая плоскость пишется (Т5).
    let (objects, flatten) = spots("/SA cs /G gs 0 0 0 1 k 10 10 50 50 re f", 8);
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(names(&report.pages[0].spots), vec!["SpotA"]);
}

#[test]
fn overprint_spot_over_process() {
    for opm in [0, 1] {
        let objects = doc(
            "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R /O 10 0 R >> \
             /ColorSpace 6 0 R >>",
            "0.5 0.5 0 0 k 0 0 100 100 re f /O gs /SA cs 1 scn 20 20 50 50 re f \
             0 0 0.3 0 k 60 60 30 30 re f /G gs 0 0 0 1 k 5 5 20 20 re f",
            {
                let mut rest = spot_rest();
                rest.push(obj(&format!(
                    "<< /Type /ExtGState /OP true /op true /OPM {opm} >>"
                )));
                rest
            },
        );
        flattened(&objects, &params());
    }
}

#[test]
fn transparency_features_of_annex_q() {
    // Q: `ca`, `/BM`, форма-группа, изображение с `/SMask`.
    let cases = [
        (
            "/Resources << /ExtGState << /B 5 0 R >> >>",
            "0 1 0 0 k 0 0 100 100 re f /B gs 1 0 0 0 k 20 20 50 50 re f",
            vec![obj("<< /Type /ExtGState /BM /Multiply >>")],
        ),
        (
            "/Resources << /XObject << /F 5 0 R >> >>",
            "0 0 1 0 k 0 0 100 100 re f /F Do",
            vec![stream_object(
                b"1 0 0 0 k 0 0 40 40 re f",
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] \
                 /Group << /S /Transparency >>",
            )],
        ),
        (
            "/Resources << /XObject << /I 5 0 R >> >>",
            "0 0 1 0 k 0 0 100 100 re f q 80 0 0 80 10 10 cm /I Do Q",
            vec![
                stream_object(
                    &[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255],
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 \
                     /BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 6 0 R",
                ),
                stream_object(
                    &[255, 128, 64, 0],
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 \
                     /BitsPerComponent 8 /ColorSpace /DeviceGray",
                ),
            ],
        ),
    ];
    for (resources, content, rest) in cases {
        let objects = doc(
            &format!("/MediaBox [0 0 100 100] {resources}"),
            content,
            rest,
        );
        let (report, _) = flattened(&objects, &params());
        assert!(!report.pages[0].reasons.is_empty());
    }
}

#[test]
fn page_group_is_removed() {
    // Группа страницы `/CS /DeviceRGB` и ICC CMYK (Т9): снята, растр уже в её пространстве.
    for cs in ["/DeviceRGB", "[/ICCBased 6 0 R]"] {
        let objects = doc(
            &format!(
                "/MediaBox [0 0 100 100] /Group << /S /Transparency /CS {cs} >> \
                 /Resources << /ExtGState << /G 5 0 R >> >>"
            ),
            "0.2 0.5 0.9 rg 0 0 100 100 re f /G gs 0 0 0 1 k 20 20 50 50 re f",
            vec![obj(ALPHA), stream_object(COATED, "/N 4")],
        );
        let (_, output) = flattened(&objects, &params());
        let page = output.page(1).expect("стр.").expect("читается");
        assert!(page.dict().get(b"Group").is_none(), "группа снята");
    }
}

#[test]
fn geometry_of_page_space() {
    // `CropBox` меньше `MediaBox` с содержимым в вылете; `/Rotate`; `/UserUnit 2`;
    // `MediaBox` с ненулевым началом и дробными сторонами (Т3).
    for page in [
        "/MediaBox [0 0 100 100] /CropBox [10 10 90 90]",
        "/MediaBox [0 0 100 60] /Rotate 90",
        "/MediaBox [0 0 100 60] /Rotate 180",
        "/MediaBox [0 0 100 60] /Rotate 270",
        "/MediaBox [0 0 50 40] /UserUnit 2",
        "/MediaBox [10.5 20.25 110.8 70.95]",
    ] {
        let objects = doc(
            &format!("{page} /Resources << /ExtGState << /G 5 0 R >> >>"),
            PAINT,
            vec![obj(ALPHA)],
        );
        for dpi in [72, 150] {
            let mut flatten = params();
            flatten.dpi = dpi;
            let (report, output) = flattened(&objects, &flatten);
            let source = open(&objects);
            let before = source.page(1).expect("стр.").expect("читается");
            let after = output.page(1).expect("стр.").expect("читается");
            assert_eq!(after.rotate(), before.rotate(), "{page}");
            assert_eq!(after.media_box(), before.media_box(), "{page}");
            assert_eq!(after.crop_box(), before.crop_box(), "{page}");
            let media = before.media_box();
            let side =
                |v: f64| (v * before.user_unit() * f64::from(dpi) / 72.0 - 1e-6).ceil() as u32;
            assert_eq!(
                (report.pages[0].width, report.pages[0].height),
                (
                    side(media.right - media.left),
                    side(media.top - media.bottom)
                ),
                "{page}: W, H вверх"
            );
            // Вылет за `CropBox` — в растре (Т3): пиксель (2, 2) сверху несёт Cyan 0,2
            // заливки всей страницы. Отсчёт — из данных изображения (предиктор Up снят).
            let (_, raw) = &common::raster_images(&output, &report)[0];
            let stride = report.pages[0].width as usize * 4 + 1;
            let cyan = (0..=2).fold(0u8, |sum, row| {
                sum.wrapping_add(raw[row * stride + 1 + 2 * 4])
            });
            assert!(cyan > 0, "{page}: вылет в растре");
        }
    }
}

#[test]
fn two_pages_only_transparent_is_flattened() {
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources << /ExtGState << /G 7 0 R >> >> >>",
        ),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R >>"),
        stream_object(PAINT.as_bytes(), ""),
        stream_object(b"0 0 0 1 k 10 10 50 50 re f", ""),
        obj(ALPHA),
    ];
    let (report, output) = flattened(&objects, &params());
    assert_eq!(
        report.pages.iter().map(|p| p.page).collect::<Vec<_>>(),
        vec![0]
    );
    // Нетронутая страница — те же номера и байты (проверено в `flattened`), содержимое —
    // прежний поток 6.
    let page = output.page(2).expect("стр.").expect("читается");
    assert_eq!(
        page.dict().get(b"Contents"),
        Some(&Object::Ref(common::id(6)))
    );
}

#[test]
fn forced_group_only_page_is_flattened() {
    // Т19: страница `group_only` (группа без прозрачного рисования) из `force`.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>",
        "0.1 0.2 0.3 rg 0 0 100 100 re f",
        Vec::new(),
    );
    let mut flatten = params();
    flatten.force = vec![0];
    let (report, output) = flattened(&objects, &flatten);
    assert!(report.pages[0].forced);
    assert!(report.pages[0].reasons.is_empty());
    let page = output.page(1).expect("стр.").expect("читается");
    assert!(page.dict().get(b"Group").is_none());
}

#[test]
fn black_stays_black() {
    // «K остаётся K»: P ≠ встроенного CMYK, K 100 % на сводимой странице — [0 0 0 255].
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> \
         /Font << /F 6 0 R >> >>",
        "q /G gs 0.3 0 0 0 k 0 0 40 40 re f Q 0 0 0 1 k 50 50 40 40 re f \
         BT /F 30 Tf 0 0 0 1 k 45 10 Td (K) Tj ET",
        vec![
            obj(ALPHA),
            obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        ],
    );
    let mut flatten = params();
    flatten.color.output = Arc::from(UNCOATED);
    let (_, output) = flattened(&objects, &flatten);
    let plates = plates_with(&output, &sweep(&flatten));
    let at = |c: usize, x: usize, y: usize| match &plates[0].planes[c].samples {
        ifpdf_render::Samples::U8(v) => v[y * 100 + x],
        ifpdf_render::Samples::U16(_) => unreachable!(),
    };
    // Пиксель (70, 30) сверху — внутри прямоугольника K 100 %.
    assert_eq!(
        [at(0, 70, 30), at(1, 70, 30), at(2, 70, 30), at(3, 70, 30)],
        [0, 0, 0, 255]
    );
}

#[test]
fn spots_are_not_lost() {
    // 5 плашек при `max_channels` 8 — `flatten.spots`, в том числе когда одна из них
    // установлена `cs` и не нарисована; при 32 — DeviceN из 9 компонент.
    let content = "/G gs /SA cs 1 scn 0 0 30 30 re f /SB cs 0.5 scn 20 20 30 30 re f \
                   /SC cs 0.7 0.3 scn 40 40 30 30 re f /SE cs";
    let (objects, flatten) = spots(content, 8);
    let error = refused(&objects, &flatten);
    assert_eq!(error.code, error::SPOTS, "{error}");
    let (objects, flatten) = spots(content, 32);
    let (report, output) = flattened(&objects, &flatten);
    assert_eq!(report.pages[0].spots.len(), 5);
    let (dict, _) = &common::raster_images(&output, &report)[0];
    let Some(Object::Array(space)) = dict.get(b"ColorSpace") else {
        panic!("DeviceN");
    };
    let Object::Array(channels) = &space[1] else {
        panic!("имена каналов");
    };
    assert_eq!(channels.len(), 9);

    // Плашка сверх ёмкости рендера (Т13): ёмкость — имена плашек статического обхода
    // ресурсов (здесь два имени DeviceN), а `/Colorants` словаря атрибутов регистрирует
    // SpotC раньше них, и SpotA не вмещается (`Feature::InkDrop`). Отказ — `flatten.spots`
    // с её именем до рендера, а не отказ рендера (`flatten.render`).
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /ColorSpace \
         << /DN [/DeviceN [/SpotB /SpotA] /DeviceCMYK 6 0 R << /Colorants << /SpotC \
         [/Separation /SpotC /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 1 0 0] /N 1 >>] >> >>] >> >>",
        "/G gs /DN cs 1 1 scn 10 10 30 30 re f",
        vec![
            obj(ALPHA),
            stream_object(
                b"{ 0 0 }",
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            ),
        ],
    );
    let error = refused(&objects, &params());
    assert_eq!(error.code, error::SPOTS, "{error}");
    assert!(error.to_string().contains("SpotA"), "{error}");
}

#[test]
fn shading_pattern_state_is_flattened() {
    // Т1: `/ExtGState` используемого узора-шейдинга с ключами прозрачности — признак. Бриф
    // ждал `flatten.render` (рендер держал их неготовыми), но белый список рендера (S1-28
    // Р5) уже пускает `CA`, `ca`, `BM`, `SMask`: страница сводится, (а) и (б) — как у
    // прочих (отклонение П1б, `landing-P1b.md`).
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /Pattern << /P 5 0 R >> >>",
        "/Pattern cs /P scn 0 0 100 100 re f",
        vec![obj(
            "<< /PatternType 2 /ExtGState << /ca 0.5 >> /Shading << /ShadingType 2 \
             /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function << /FunctionType 2 \
             /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>",
        )],
    );
    let (report, _) = flattened(&objects, &params());
    assert!(matches!(
        report.pages[0].reasons[..],
        [ifpdf_flatten::Reason::PatternState { .. }]
    ));
}

#[test]
fn old_content_is_unreachable() {
    // Т11: метка прежнего потока сведённой страницы после записи со `strip_unreachable`.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> >>",
        "% MARK-S159\n/G gs 0 0 0 1 k 10 10 50 50 re f",
        vec![obj(ALPHA)],
    );
    let mut doc = open(&objects);
    ifpdf_flatten::flatten(&mut doc, &params(), &common::limits()).expect("сведение");
    let bytes = doc
        .save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("запись")
        .bytes;
    assert!(
        !bytes.windows(9).any(|w| w == b"MARK-S159"),
        "прежнее содержимое в выходе"
    );
}

#[test]
fn output_is_deterministic() {
    let (objects, flatten) = spots("/G gs /SA cs 1 scn 0 0 30 30 re f", 8);
    let run = || {
        let mut doc = open(&objects);
        ifpdf_flatten::flatten(&mut doc, &flatten, &common::limits()).expect("сведение");
        saved(&doc);
        doc.save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("запись")
        .bytes
        .to_vec()
    };
    assert_eq!(run(), run());
}

#[test]
fn default_limits_do_not_change_output() {
    // Т16: пределы `Limits::for_dpi` на обычной странице выход не меняют — тот же выход,
    // что без пределов.
    let (objects, flatten) = spots("/G gs /SA cs 1 scn 0 0 30 30 re f", 8);
    let run = |limits: &ifpdf_flatten::Limits| {
        let mut doc = open(&objects);
        ifpdf_flatten::flatten(&mut doc, &flatten, limits).expect("сведение");
        doc.save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("запись")
        .bytes
        .to_vec()
    };
    let unlimited = ifpdf_flatten::Limits {
        bytes: u64::MAX,
        pixels: u64::MAX,
        ..ifpdf_flatten::Limits::for_dpi(flatten.dpi)
    };
    assert_eq!(
        run(&ifpdf_flatten::Limits::for_dpi(flatten.dpi)),
        run(&unlimited)
    );
}

#[test]
fn composite_without_spots_is_linear_sum() {
    // (в): рендер с `unavailable` = все плашки, исходник и выход — ±1 на пластинах CMYK
    // (Normal, без наложения, линейные плашки: Separation c DeviceCMYK тип 2, C0 = 0, N = 1;
    // с DeviceGray C0 = [1], N = 1; DeviceN тип 4, вклад линеен и нулевой при нуле).
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /ColorSpace 6 0 R >>",
        "0.1 0.2 0 0 k 0 0 100 100 re f /SA cs 0.9 scn 0 0 60 60 re f /G gs \
         /SG cs 0.8 scn 30 30 60 60 re f /SC cs 0.6 0.9 scn 10 50 50 40 re f \
         0 0.5 0 0 k 50 0 40 40 re f",
        vec![
            obj(ALPHA),
            obj(
                "<< /SA [/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] \
                 /SG [/Separation /SpotG /DeviceGray << /FunctionType 2 /Domain [0 1] \
                 /C0 [1] /C1 [0.3] /N 1 >>] \
                 /SC [/DeviceN [/SpotC /SpotD] /DeviceCMYK 7 0 R] >>",
            ),
            stream_object(
                b"{ 0.3 mul exch 0.5 mul exch 0 0 }",
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            ),
        ],
    );
    let flatten = params();
    let (report, output) = flattened(&objects, &flatten);
    let mut options = sweep(&flatten);
    options.unavailable = report.pages[0]
        .spots
        .iter()
        .map(|name| name.as_bytes().to_vec())
        .collect();
    assert_eq!(options.unavailable.len(), 4);
    let before = plates_with(&open(&objects), &options);
    let after = plates_with(&output, &options);
    for (b, a) in before[0].planes.iter().zip(&after[0].planes).take(4) {
        let (ifpdf_render::Samples::U8(b), ifpdf_render::Samples::U8(a)) = (&b.samples, &a.samples)
        else {
            unreachable!()
        };
        let worst = b.iter().zip(a).map(|(x, y)| x.abs_diff(*y)).max();
        assert!(worst <= Some(1), "композит: расхождение {worst:?}");
    }
}

#[test]
fn kept_annotation_keeps_page_resource_names() {
    // Шаг 6: вид оставленной аннотации без своего `/Resources` берёт `/K` из ресурсов
    // страницы — имя переносится в новый словарь той же ссылкой; печатная непрозрачная
    // аннотация рисуется поверх растра так же, как над исходником.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Annots [6 0 R] \
         /Resources << /ExtGState << /G 5 0 R /K 8 0 R >> >>",
        PAINT,
        vec![
            obj(ALPHA),
            obj("<< /Type /Annot /Subtype /Square /Rect [20 20 60 60] /F 4 \
                 /AP << /N 7 0 R >> >>"),
            stream_object(
                b"/K gs 0 0 0 1 k 0 0 40 40 re f",
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
            ),
            obj("<< /Type /ExtGState /LW 2 >>"),
        ],
    );
    let flatten = params();
    let (_, output) = flattened(&objects, &flatten);
    let page = output.page(1).expect("стр.").expect("читается");
    let Some(Object::Dict(resources)) = page.dict().get(b"Resources") else {
        panic!("прямой /Resources");
    };
    let Some(Object::Dict(states)) = resources.get(b"ExtGState") else {
        panic!("/ExtGState перенесён");
    };
    assert_eq!(states.get(b"K"), Some(&Object::Ref(common::id(8))));
    assert!(states.get(b"G").is_none(), "/G не берётся видом");
    let mut options = sweep(&flatten);
    options.annotations = true;
    common::same_plates(
        &plates_with(&open(&objects), &options),
        &plates_with(&output, &options),
    );
}

#[test]
fn raster_limits_refuse_before_writing() {
    // Т16: `pixels` на страницу, `bytes` на документ — `flatten.limit`, документ прежний.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> >>",
        PAINT,
        vec![obj(ALPHA)],
    );
    for (pixels, bytes) in [(9_999, u64::MAX), (u64::MAX, 10)] {
        let mut doc = open(&objects);
        let limits = ifpdf_flatten::Limits {
            pixels,
            bytes,
            ..common::limits()
        };
        let error = ifpdf_flatten::flatten(&mut doc, &params(), &limits).expect_err("предел");
        assert_eq!(error.code, error::LIMIT, "{error}");
        assert!(common::changed(&doc).is_empty());
    }
}

#[test]
fn broken_input_is_an_error() {
    // Принцип 7: битый поток содержимого сводимой страницы — ошибка, не паника.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /XObject << /F 6 0 R >> >>",
        "/G gs /F Do",
        vec![
            obj(ALPHA),
            stream_object(
                b"\x78\x9c garbage",
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Filter /FlateDecode",
            ),
        ],
    );
    let mut doc = open(&objects);
    let error = ifpdf_flatten::flatten(&mut doc, &params(), &common::limits())
        .expect_err("битый поток формы — ошибка");
    // Поток формы не читается: код ядра с номером объекта и страницей; документ прежний.
    assert_eq!(error.code, "pdf.malformed");
    assert_eq!(error.object.map(|id| id.num), Some(6));
    assert_eq!(error.pages.first().map(|(page, _)| *page), Some(0));
    assert!(common::changed(&doc).is_empty());
}
