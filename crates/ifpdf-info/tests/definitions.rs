//! A10 брифа S1-43 (часть `info`): `order`, `definitions` (источник, запасное, функция,
//! эквивалент через крючок, страницы), `inks_with` на правленом документе, `name_bytes`.
mod common;

use common::*;
use ifpdf_content::ColorSpace;
use ifpdf_info::{DefSource, InkKind, Limits, info_with, inks_with, name, name_bytes};
use ifpdf_model::{Document, Name, Object, Put};

/// Separation с функцией типа 2 в DeviceGray.
fn sep_gray(name: &str) -> String {
    format!(
        "[/Separation /{name} /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.25] /N 1>>]"
    )
}

/// Крючок теста: компонента и число компонент запасного вместо вычисления — проверка
/// передачи пространства и номера компоненты.
fn probe(
    _: &Document,
    space: &ColorSpace,
    component: usize,
    _: &mut ifpdf_model::filter::Work,
) -> Option<[f64; 4]> {
    match space {
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => Some([
            component as f64,
            alternate.components() as f64,
            0.123_456,
            1.0,
        ]),
        _ => None,
    }
}

fn data_with(bytes: &[u8]) -> ifpdf_info::Data {
    let doc = open(bytes);
    let report = info_with(&doc, &Limits::default(), Some(probe)).expect("info");
    common::schema::check(&report.data);
    report.data
}

/// (имя, вид, order) по порядку `order`.
fn orders(data: &ifpdf_info::Data) -> Vec<(String, InkKind, u32)> {
    let mut list: Vec<_> = data
        .inks
        .iter()
        .map(|ink| (ink.name.clone(), ink.kind, ink.order))
        .collect();
    list.sort_by_key(|entry| entry.2);
    list
}

#[test]
fn order_by_first_registration_page_by_page() {
    let first = format!(
        "<</ColorSpace <</B {} /K {} /L {}>>>>",
        sep("SpotB"),
        sep("Black"),
        sep("All")
    );
    let second = format!(
        "<</ColorSpace <</C {} /A {} /B {}>>>>",
        sep("SpotC"),
        sep("SpotA"),
        sep("SpotB")
    );
    let bytes = Doc::new(vec![
        Page::new(
            b"/B cs 1 scn 0 0 10 10 re f /K cs 1 scn 0 0 5 5 re f /L cs 1 scn 0 0 2 2 re f",
            &first,
        ),
        Page::new(
            b"/C cs 1 scn 0 0 10 10 re f /A cs 1 scn 0 0 5 5 re f /B cs 1 scn 1 1 2 2 re f 1 0 0 0 k 0 0 1 1 re f",
            &second,
        ),
    ])
    .bytes();
    let data = data_with(&bytes);
    assert_eq!(
        orders(&data),
        [
            ("Black".into(), InkKind::Process, 4),
            ("SpotB".into(), InkKind::Spot, 5),
            ("SpotC".into(), InkKind::Spot, 6),
            ("SpotA".into(), InkKind::Spot, 7),
            ("All".into(), InkKind::All, 8),
        ]
    );
    // Порядок поля, а не массива: массив по-прежнему по виду и имени.
    let names: Vec<&str> = data.inks.iter().map(|ink| ink.name.as_str()).collect();
    assert_eq!(names, ["SpotA", "SpotB", "SpotC", "Black", "All"]);
}

#[test]
fn order_puts_unregistered_spots_after_registered() {
    // Вид состояния `/AP` с плашкой — нарисован, но без пластины (сброс, S1-9).
    let resources = format!("<</ColorSpace <</S {}>>>>", sep("Spot"));
    let late = format!("<</ColorSpace <</Z {}>>>>", sep("Zed"));
    let bytes = Doc::new(vec![
        Page::new(b"/Z cs 1 scn 0 0 1 1 re f", &late)
            .extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
    ])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AS /On /AP <</N <</On 101 0 R /Off 102 0 R>>>>>>",
    )
    .obj(101, &form(b"/S cs 1 scn 0 0 10 10 re f", &resources, ""))
    .obj(102, &form(b"", "<<>>", ""))
    .bytes();
    let data = data_with(&bytes);
    let spot = ink(&data, InkKind::Spot, "Spot").expect("Spot");
    assert!(spot.plates.is_none() && spot.dropped.is_some());
    assert_eq!(
        orders(&data),
        [
            ("Zed".into(), InkKind::Spot, 5),
            ("Spot".into(), InkKind::Spot, 6)
        ]
    );
}

#[test]
fn definitions_by_value_with_pages_and_sources() {
    // Стр. 1 и 3 — одно определение по значению (функция — разные объекты с равными
    // данными), стр. 2 — запасное DeviceGray.
    let p1 = "<</ColorSpace <</S [/Separation /Spot /DeviceCMYK 200 0 R]>>>>";
    let p2 = format!("<</ColorSpace <</S {}>>>>", sep_gray("Spot"));
    let p3 = "<</ColorSpace <</S [/Separation /Spot /DeviceCMYK 201 0 R]>>>>";
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{0.5 mul 0 0 0}",
    );
    let bytes = Doc::new(vec![
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", p1),
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", &p2),
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", p3),
    ])
    .obj(200, &function)
    .obj(201, &function)
    .bytes();
    let data = data_with(&bytes);
    let spot = ink(&data, InkKind::Spot, "Spot").expect("Spot");
    let defs: Vec<_> = spot
        .definitions
        .iter()
        .map(|def| {
            (
                def.source,
                def.alternate.as_str(),
                def.components,
                def.function,
                def.pages.clone(),
            )
        })
        .collect();
    assert_eq!(
        defs,
        [
            (
                DefSource::Separation,
                "DeviceCMYK",
                4,
                Some(4),
                vec![[1, 1], [3, 3]]
            ),
            (
                DefSource::Separation,
                "DeviceGray",
                1,
                Some(2),
                vec![[2, 2]]
            ),
        ]
    );
    // Крючок получает пространство регистрации и компоненту; 4 знака.
    assert_eq!(
        spot.definitions[0].equivalent,
        Some([0.0, 4.0, 0.1235, 1.0])
    );
    // Без крючка — `null`; остальное равно.
    let plain = common::data(&bytes);
    let without = ink(&plain, InkKind::Spot, "Spot").expect("Spot");
    assert!(
        without
            .definitions
            .iter()
            .all(|def| def.equivalent.is_none())
    );
    assert_eq!(without.definitions.len(), 2);
}

#[test]
fn definitions_devicen_component_and_colorants() {
    // DeviceN [/Cyan /A /B] без `/Colorants` у B, с записью у A.
    let resources = "<</ColorSpace <</D [/DeviceN [/Cyan /A /B] /DeviceCMYK 102 0 R <</Colorants <</A 103 0 R>>>>]>>>>";
    let bytes = Doc::one(b"/D cs 1 1 1 scn 0 0 10 10 re f", resources)
        .obj(
            102,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{pop pop 0 0 0}",
            ),
        )
        .obj(103, sep_gray("A").as_bytes())
        .bytes();
    let data = data_with(&bytes);
    let a = ink(&data, InkKind::Spot, "A").expect("A");
    let b = ink(&data, InkKind::Spot, "B").expect("B");
    assert_eq!(a.definitions.len(), 1);
    assert_eq!(
        (
            a.definitions[0].source,
            a.definitions[0].alternate.as_str(),
            a.definitions[0].equivalent
        ),
        (
            DefSource::Colorants,
            "DeviceGray",
            Some([0.0, 1.0, 0.1235, 1.0])
        )
    );
    assert_eq!(
        (
            b.definitions[0].source,
            b.definitions[0].alternate.as_str(),
            b.definitions[0].equivalent
        ),
        (
            DefSource::Devicen,
            "DeviceCMYK",
            Some([2.0, 4.0, 0.1235, 1.0])
        )
    );
    // Процессная — без определений.
    let cyan = ink(&data, InkKind::Process, "Cyan").expect("Cyan");
    assert!(cyan.definitions.is_empty());
}

#[test]
fn indexed_base_is_separation_source() {
    let resources = format!("<</ColorSpace <</I [/Indexed {} 1 <00ff>]>>>>", sep("Spot"));
    let bytes = Doc::one(b"/I cs 1 sc 0 0 10 10 re f", &resources).bytes();
    let data = data_with(&bytes);
    let spot = ink(&data, InkKind::Spot, "Spot").expect("Spot");
    assert_eq!(spot.definitions[0].source, DefSource::Separation);
}

#[test]
fn inks_with_reads_edited_document() {
    let resources = format!("<</ColorSpace <</S {}>>>>", sep("Spot"));
    let bytes = Doc::one(b"/S cs 1 scn 0 0 10 10 re f", &resources).bytes();
    let mut doc = open(&bytes);
    let before = inks_with(&doc, &Limits::default(), None)
        .expect("inks")
        .inks;
    assert_eq!(before.len(), 1);
    // Правка: новый объект в памяти — `info` отказывает, `inks_with` читает.
    doc.add(Put::Object(Object::Name(Name::new("X"))))
        .expect("правка");
    assert!(info_with(&doc, &Limits::default(), None).is_err());
    let after = inks_with(&doc, &Limits::default(), None)
        .expect("inks правленого")
        .inks;
    assert_eq!(after, before);
}

#[test]
fn name_bytes_inverts_name() {
    for bytes in [
        &b"PANTONE 185 C"[..],
        b"A#C4",
        b"A\xC4",
        "Голубой #1".as_bytes(),
        b"#",
        b"",
    ] {
        assert_eq!(name_bytes(&name(bytes)).expect("обратимо"), bytes);
    }
    assert_eq!(name_bytes("#2a").expect("звёздочка"), b"*");
    assert_eq!(name_bytes("#2A#41").expect("регистр"), b"*A");
    assert!(name_bytes("A#4").is_err());
    assert!(name_bytes("A#zz").is_err());
}

/// Повторное ревью правок, М2: две страницы, у каждой прямое Separation `/S` с прямой
/// функцией типа 3, вложенной `levels` раз; функции различаются только в самой глубине.
/// Глубже предела подписи определения остаются раздельными, как у мелкой вложенности
/// (неизвестная часть прямого значения — своя у регистрации), и есть заметка
/// `info.limit`; у мелкой — нет.
#[test]
fn deep_direct_definitions_stay_apart() {
    fn nested(levels: usize, c1: &str) -> String {
        let mut function =
            format!("<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1>>");
        for _ in 0..levels {
            function = format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{function}] /Bounds [] /Encode [0 1]>>"
            );
        }
        function
    }
    let split = |levels: usize| {
        let page = |c1: &str| {
            Page::new(
                b"/CS cs 1 scn 0 0 10 10 re f",
                &format!(
                    "<</ColorSpace <</CS [/Separation /S /DeviceCMYK {}]>>>>",
                    nested(levels, c1)
                ),
            )
        };
        let bytes = Doc::new(vec![page("1 0 0 0"), page("0 1 0 0")]).bytes();
        let report = ifpdf_info::info(&open(&bytes), &Limits::default()).expect("info");
        let ink = report
            .data
            .inks
            .iter()
            .find(|ink| ink.name == "S")
            .expect("S");
        let pages: Vec<_> = ink
            .definitions
            .iter()
            .map(|definition| definition.pages.clone())
            .collect();
        let limited = report.notes.iter().any(|note| note.code == "info.limit");
        (pages, limited)
    };
    let (shallow, shallow_limited) = split(3);
    assert_eq!(shallow.len(), 2, "{shallow:?}");
    assert!(!shallow_limited);
    let (deep, deep_limited) = split(8);
    assert_eq!(deep, shallow);
    assert!(deep_limited);
}
