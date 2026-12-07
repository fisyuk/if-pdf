//! S1-54 Ч2: `BlackPaint` — класс (Т7), пороги (Т8), запись (Т9), правка и возврат цвета
//! (Т10), невмешательство, контекст. Ожидания — рукописные потоки и числа независимого
//! скрипта `docs/tasks/S1-54/method/s154_ch2_thr_consts.py` (lcms ctypes, Relative + BPC).
use std::sync::Arc;

use ifpdf_color::Profiles;
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{BlackPaint, ColorTarget, Limits, Plan, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn gray() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/sGrey-v4.icc")
}

fn srgb() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/sRGB.icc")
}

fn coated() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

/// CMYK-профиль ≠ P: ISOcoated с другим намерением в заголовке (v2, ID нет — сравнение по
/// байтам, Т3 S1-52).
fn other_cmyk() -> Arc<[u8]> {
    let mut bytes = coated().to_vec();
    bytes[67] ^= 1;
    bytes.into()
}

fn black(text: bool, vector: bool, l: f64, c: f64) -> BlackPaint {
    BlackPaint {
        text,
        vector,
        threshold_l: l,
        threshold_c: c,
        sources: Arc::new(Profiles::new(gray(), srgb(), coated(), coated())),
    }
}

fn plan(text: bool, vector: bool) -> Plan {
    let mut plan = Plan::default();
    plan.black = Some(black(text, vector, 90.0, 3.0));
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// 1 — каталог, 2 — страницы, 3 — страница (`resources` — содержимое словаря ресурсов;
/// без своего `/Font` к нему добавляется `FONT`), 4… — части содержимого, далее `rest`
/// (номера после частей).
fn doc(resources: &str, parts: &[&[u8]], rest: Vec<Vec<u8>>) -> Document {
    doc_with("", "", resources, parts, rest)
}

/// Как [`doc`], с записями каталога `catalog` и страницы `page`.
fn doc_with(
    catalog: &str,
    page: &str,
    resources: &str,
    parts: &[&[u8]],
    rest: Vec<Vec<u8>>,
) -> Document {
    let contents: Vec<String> = (0..parts.len()).map(|i| format!("{} 0 R", 4 + i)).collect();
    let font = if resources.contains("/Font") {
        ""
    } else {
        FONT
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents [{}] /Resources << {font} {resources} >> {page} >>",
            contents.join(" ")
        )
        .into_bytes(),
    ];
    objects.extend(parts.iter().map(|p| stream("", p)));
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        Object::Str(s) => format!("({})", String::from_utf8_lossy(s)),
        other => format!("{other:?}"),
    }
}

fn lines(doc: &Document, target: Option<u32>) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    let target = match target {
        Some(num) => OpTarget::Stream(ObjId { num, r#gen: 0 }),
        None => OpTarget::Page(&page),
    };
    operators(doc, target)
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// Прогон и операторы страницы.
fn after(plan: &Plan, resources: &str, parts: &[&[u8]], rest: Vec<Vec<u8>>) -> Vec<String> {
    let mut doc = doc(resources, parts, rest);
    run(&mut doc, plan, &Limits::default()).expect("run");
    lines(&doc, None)
}

fn split(text: &str) -> Vec<String> {
    text.split(" | ").map(str::to_string).collect()
}

/// Текст цвета `color` (DeviceRGB или DeviceCMYK): записанный цвет перед `Tj`.
fn text_mark(plan: &Plan, color: &str) -> String {
    let content = format!("{color} BT /F1 12 Tf 10 10 Td (a) Tj ET");
    let ops = after(plan, "", &[content.as_bytes()], vec![]);
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    ops[at - 1].clone()
}

#[test]
fn thresholds_on_independent_constants() {
    // Нейтраль sRGB у L* 90 ± 0,05; a*, b* ± 3 ± 0,05; a* −3,2; 237/242/236; ISOcoated K.
    let p = plan(true, false);
    for (color, expected) in [
        ("0.886999 0.886999 0.886999 rg", "0 g"),
        ("0.888113 0.888113 0.888113 rg", "1 g"),
        ("0.919966 0.950637 0.942931 rg", "1 g"),
        ("0.919158 0.950881 0.942916 rg", "0 g"),
        ("0.966522 0.93611 0.944015 rg", "1 g"),
        ("0.967285 0.935866 0.94403 rg", "0 g"),
        ("0.935515 0.943999 0.965774 rg", "1 g"),
        ("0.935241 0.944015 0.966537 rg", "0 g"),
        ("0.951095 0.942931 0.921141 rg", "1 g"),
        ("0.951354 0.942916 0.920394 rg", "0 g"),
        ("0.917952 0.951232 0.942885 rg", "0 g"),
        ("0.929412 0.94902 0.92549 rg", "1 g"),
        ("0 0 0 0.155 k", "1 g"),
        ("0 0 0 0.156 k", "0 g"),
    ] {
        assert_eq!(text_mark(&p, color), expected, "{color}");
    }
    let mut p50 = Plan::default();
    p50.black = Some(black(true, false, 50.0, 20.0));
    assert_eq!(text_mark(&p50, "0.465835 0.465835 0.465835 rg"), "0 g");
    assert_eq!(text_mark(&p50, "0.466812 0.466812 0.466812 rg"), "1 g");
}

#[test]
fn thresholds_out_of_range() {
    // §6, §7: L ≤ 0 — серые белые, насыщенные чёрные; C = 200 — все белые; L 101, C −1 — все чёрные.
    let colors = [
        "1 g",
        "0.9 0.9 0.9 rg",
        "0.5 g",
        "0 g",
        "1 0 0 rg",
        "0 0 1 rg",
    ];
    for (l, c, expected) in [
        (-1.0, 3.0, ["1 g", "1 g", "1 g", "1 g", "0 g", "0 g"]),
        (0.0, 3.0, ["1 g", "1 g", "1 g", "1 g", "0 g", "0 g"]),
        (-1.0, 200.0, ["1 g"; 6]),
        (101.0, 3.0, ["0 g"; 6]),
        (90.0, -1.0, ["0 g"; 6]),
    ] {
        let mut p = Plan::default();
        p.black = Some(black(true, false, l, c));
        for (color, want) in colors.iter().zip(expected) {
            assert_eq!(text_mark(&p, color), want, "L {l} C {c} {color}");
        }
    }
}

#[test]
fn non_finite_threshold_refused() {
    for (l, c) in [(f64::NAN, 3.0), (90.0, f64::INFINITY)] {
        let mut doc = doc("", &[b"0.5 g BT /F1 12 Tf (a) Tj ET"], vec![]);
        let before = saved(&doc);
        let mut p = Plan::default();
        p.black = Some(black(true, false, l, c));
        let error = run(&mut doc, &p, &Limits::default()).expect_err("refused");
        assert_eq!(error.code, code::BLACK_THRESHOLD);
        assert_eq!(saved(&doc), before);
    }
}

#[test]
fn restore_after_text() {
    // «t-after»: путь после текста того же цвета — прежний цвет.
    let ops = after(
        &plan(true, false),
        "",
        &[b"0.8 0 0 rg BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f"],
        vec![],
    );
    assert_eq!(
        ops,
        split("0.8 0 0 rg | BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0.8 0 0 rg | 0 0 5 5 re | f")
    );
}

#[test]
fn restore_after_path_and_two_shows() {
    // «v-text-after» и «t-inside».
    let ops = after(
        &plan(false, true),
        "",
        &[b"0.8 0 0 rg 0 0 5 5 re f BT /F1 12 Tf (a) Tj ET"],
        vec![],
    );
    assert_eq!(
        ops,
        split("0.8 0 0 rg | 0 g | 0 0 5 5 re | f | BT | /F1 12 Tf | 0.8 0 0 rg | (a) Tj | ET")
    );
    let ops = after(
        &plan(true, false),
        "",
        &[b"BT /F1 12 Tf 0.8 0 0 rg (a) Tj 0.95 0.95 0.95 rg (b) Tj ET"],
        vec![],
    );
    assert_eq!(
        ops,
        split("BT | /F1 12 Tf | 0.8 0 0 rg | 0 g | (a) Tj | 0.95 0.95 0.95 rg | 1 g | (b) Tj | ET")
    );
}

fn icc(bytes: &[u8], n: u8) -> Vec<u8> {
    [
        format!("<< /Length {} /N {n} >>\nstream\n", bytes.len()).as_bytes(),
        bytes,
        b"\nendstream",
    ]
    .concat()
}

#[test]
fn late_sc_restores_space() {
    // `sc` без `cs` после серии: возврат копией `cs` и значения.
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        &[b"/CS0 cs 0.5 0 0 sc BT /F1 12 Tf (a) Tj ET 0.7 0 0 sc 0 0 5 5 re f"],
        vec![icc(&srgb(), 3)],
    );
    assert_eq!(
        ops,
        split(
            "/CS0 cs | 0.5 0 0 sc | BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CS0 cs | 0.5 0 0 sc | 0.7 0 0 sc | 0 0 5 5 re | f"
        )
    );
    // `cs` внутри `q … Q` после `Q` не действует (решение 4): возврат — `cs` до `q`.
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] /CS1 [/ICCBased 6 0 R] >>",
        &[b"/CS0 cs 0.5 0 0 sc q /CS1 cs 0.3 sc Q BT /F1 12 Tf (a) Tj ET 0.7 0 0 sc 0 0 5 5 re f"],
        vec![icc(&srgb(), 3), icc(&gray(), 1)],
    );
    assert_eq!(
        ops,
        split(
            "/CS0 cs | 0.5 0 0 sc | q | /CS1 cs | 0.3 sc | Q | BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CS0 cs | 0.5 0 0 sc | 0.7 0 0 sc | 0 0 5 5 re | f"
        )
    );
}

#[test]
fn restore_takes_effective_color_after_q() {
    // Решение 4: действующий цвет по состоянию, не текстуально последний оператор.
    let ops = after(
        &plan(true, false),
        "",
        &[b"0.8 0 0 rg q 0 1 0 rg Q BT /F1 12 Tf (x) Tj ET 10 10 50 50 re f"],
        vec![],
    );
    assert_eq!(
        ops,
        split(
            "0.8 0 0 rg | q | 0 1 0 rg | Q | BT | /F1 12 Tf | 0 g | (x) Tj | ET | 0.8 0 0 rg | 10 10 50 50 re | f"
        )
    );
}

#[test]
fn series_ended_inside_q_resumes_after_q() {
    // Т10, ревью диффа Ч2 (1): серия, начатая снаружи `q` и кончившаяся внутри (рисование
    // вне класса, `rg`, `sc`), после `Q` снова действует — возврат перед следующим путём.
    for (content, want) in [
        (
            "0.8 0 0 rg BT /F1 12 Tf (x) Tj ET q 0 0 5 5 re f Q 10 10 5 5 re f",
            "0.8 0 0 rg | BT | /F1 12 Tf | 0 g | (x) Tj | ET | q | 0.8 0 0 rg | 0 0 5 5 re | f | Q | 0.8 0 0 rg | 10 10 5 5 re | f",
        ),
        (
            "0.8 0 0 rg BT /F1 12 Tf (x) Tj ET q 0 1 0 rg Q 10 10 5 5 re f",
            "0.8 0 0 rg | BT | /F1 12 Tf | 0 g | (x) Tj | ET | q | 0 1 0 rg | Q | 0.8 0 0 rg | 10 10 5 5 re | f",
        ),
    ] {
        let ops = after(&plan(true, false), "", &[content.as_bytes()], vec![]);
        assert_eq!(ops, split(want), "{content}");
    }
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        &[b"/CS0 cs 0.5 0 0 sc BT /F1 12 Tf (a) Tj ET q 0.7 0 0 sc 0 0 5 5 re f Q 10 10 5 5 re f"],
        vec![icc(&srgb(), 3)],
    );
    assert_eq!(
        ops,
        split(
            "/CS0 cs | 0.5 0 0 sc | BT | /F1 12 Tf | 0 g | (a) Tj | ET | q | /CS0 cs | 0.5 0 0 sc | 0.7 0 0 sc | 0 0 5 5 re | f | Q | /CS0 cs | 0.5 0 0 sc | 10 10 5 5 re | f"
        )
    );
}

#[test]
fn restore_before_stencil_only() {
    // Т10: прежний цвет заливки нужен трафарету (встроенному и XObject), другому
    // изображению — нет: возврата перед ним нет.
    let resources = "/XObject << /Im0 5 0 R /Mk0 6 0 R >>";
    let rest = || {
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
                b"x",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
                b"x",
            ),
        ]
    };
    for (body, restores) in [
        ("BI /W 1 /H 1 /CS /G /BPC 8 ID x EI", 0),
        ("/Im0 Do", 0),
        ("BI /W 1 /H 1 /IM true /BPC 1 ID x EI", 1),
        ("/Mk0 Do", 1),
    ] {
        let content = format!("0.8 0 0 rg BT /F1 12 Tf (x) Tj ET q 5 0 0 5 0 0 cm {body} Q");
        let ops = after(&plan(true, false), resources, &[content.as_bytes()], rest());
        let n = ops.iter().filter(|l| *l == "0.8 0 0 rg").count();
        assert_eq!(n, 1 + restores, "{body}: {ops:?}");
    }
}

#[test]
fn restore_across_contents_parts() {
    // Т10, М5: части `/Contents` — один поток; возврат копией во второй части.
    let mut doc = doc(
        "/ColorSpace << /CS0 [/ICCBased 6 0 R] >>",
        &[
            b"/CS0 cs 0.5 0 0 sc",
            b"BT /F1 12 Tf (a) Tj ET 10 10 50 50 re f",
        ],
        vec![icc(&srgb(), 3)],
    );
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(lines(&doc, Some(4)), split("/CS0 cs | 0.5 0 0 sc"));
    assert_eq!(
        lines(&doc, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CS0 cs | 0.5 0 0 sc | 10 10 50 50 re | f")
    );
}

#[test]
fn outside_class_untouched() {
    // Indexed, Separation, изображение-трафарет, путь при `vector: false`: байт в байт.
    let resources = "/ColorSpace << /I0 [/Indexed /DeviceRGB 1 <000000FFFFFF>] /S0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    for content in [
        &b"/I0 cs 0 sc BT /F1 12 Tf (a) Tj ET"[..],
        b"/S0 cs 1 sc BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f",
        b"0.2 g q 5 0 0 5 0 0 cm BI /W 1 /H 1 /IM true /BPC 1 ID \x00 EI Q",
        b"0.2 g 0 0 5 5 re f",
    ] {
        let mut doc = doc(resources, &[content], vec![]);
        let before = saved(&doc);
        let report = run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
        assert_eq!(saved(&doc), before, "{}", String::from_utf8_lossy(content));
        assert_eq!(report.black.streams, 0);
    }
}

#[test]
fn cal_spaces_in_class() {
    // Т7: CalRGB и CalGray — класс; гамма 2.2, белый D65, как в замере §1 (gs — `0 g`).
    let resources = "/ColorSpace << /CR [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>] /CW [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] /CG [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>] >>";
    for (color, want) in [
        ("/CR cs 0.8 0 0 sc", "0 g"),
        ("/CW cs 0.8 0 0 sc", "0 g"),
        ("/CG cs 0.5 sc", "0 g"),
        ("/CR cs 1 1 1 sc", "1 g"),
        ("/CG cs 1 sc", "1 g"),
    ] {
        let content = format!("{color} BT /F1 12 Tf (a) Tj ET");
        let ops = after(&plan(true, false), resources, &[content.as_bytes()], vec![]);
        let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
        assert_eq!(ops[at - 1], want, "{color}: {ops:?}");
    }
    // Путь после текста — прежний цвет Cal.
    let ops = after(
        &plan(true, false),
        resources,
        &[b"/CR cs 0.8 0 0 sc BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f"],
        vec![],
    );
    assert_eq!(
        ops,
        split(
            "/CR cs | 0.8 0 0 sc | BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CR cs | 0.8 0 0 sc | 0 0 5 5 re | f"
        )
    );
    // Т11, потоки без вызовов — тот же класс: неиспользуемые формы ресурсов (6, 9; в 9
    // `/DefaultRGB` = CalRGB), вид `/D` (8); выбранный `/N` (7) — вызываемый путь.
    let form = |colors: &str, color: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} {colors} >>"
            ),
            format!("{color} BT /F1 12 Tf (a) Tj ET").as_bytes(),
        )
    };
    let default_rgb = "/ColorSpace << /DefaultRGB [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>] >>";
    let mut doc = doc_with(
        "",
        "/Annots [5 0 R]",
        &format!("{resources} /XObject << /U 6 0 R /V 9 0 R >>"),
        &[b"q Q"],
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 7 0 R /D 8 0 R >> >>".to_vec(),
            form(resources, "/CR cs 0.8 0 0 sc"),
            form(resources, "/CG cs 0.5 sc"),
            form(resources, "/CR cs 0.8 0 0 sc"),
            form(default_rgb, "0.8 0 0 rg"),
        ],
    );
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    for num in [6, 7, 8, 9] {
        let ops = lines(&doc, Some(num));
        let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
        assert_eq!(ops[at - 1], "0 g", "obj {num}: {ops:?}");
    }
}

#[test]
fn overprint_mode_one_keeps_device_cmyk() {
    // Т9 п. 1 (решение 20): под OPM 1 чёрный — DeviceCMYK; под OPM 0 — `0 g`.
    let gs =
        "/ExtGState << /O1 << /OP true /op true /OPM 1 >> /O0 << /OP true /op true /OPM 0 >> >>";
    for (gs_name, color, want) in [
        ("O1", "0 0 0 1 k", "0 0 0 1 k"),
        ("O1", "0.8 0 0 0 k", "0 0 0 1 k"),
        ("O1", "0 0 0 0.02 k", "0 0 0 0 k"),
        ("O1", "0.8 0 0 rg", "0 g"),
        ("O0", "0 0 0 1 k", "0 g"),
    ] {
        let content = format!("/{gs_name} gs {color} BT /F1 12 Tf (a) Tj ET");
        let ops = after(&plan(true, false), gs, &[content.as_bytes()], vec![]);
        let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
        assert_eq!(ops[at - 1], want, "{gs_name} {color}");
    }
    // `sources.cmyk` ≠ P (С3): отказа нет, запись та же.
    let mut p = Plan::default();
    p.black = Some(BlackPaint {
        sources: Arc::new(Profiles::new(gray(), srgb(), other_cmyk(), coated())),
        ..black(true, false, 90.0, 3.0)
    });
    let ops = after(
        &p,
        gs,
        &[b"/O1 gs 0 0 0 1 k BT /F1 12 Tf (a) Tj ET"],
        vec![],
    );
    assert!(ops.contains(&"0 0 0 1 k".to_string()), "{ops:?}");
    // То же с переводом, `sources.cmyk` перевода ≠ P: отказа нет, DeviceCMYK на P.
    p.colors = Some(ColorTarget::new(
        coated(),
        Sources::new(gray(), srgb(), other_cmyk()),
    ));
    let ops = after(
        &p,
        gs,
        &[b"/O1 gs 0 0 0 1 k BT /F1 12 Tf (a) Tj ET"],
        vec![],
    );
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    assert_eq!(ops[at - 1], "0 0 0 1 k", "{ops:?}");
    // `/DefaultCMYK` ≠ P под OPM 1 — `0 g`, отказа нет (отклонение от буквы Т9 п. 1):
    // ненулевой режим — у DeviceCMYK и неявно преобразованного (ISO 32000-2 §8.6.7), а
    // подменённый ICC ≠ P неявно не преобразуется (§8.6.5.7) и и так выбивает.
    let ops = after(
        &plan(true, false),
        &format!("{gs} /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >>"),
        &[b"/O1 gs 0 0 0 1 k BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&other_cmyk(), 4)],
    );
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    assert_eq!(ops[at - 1], "0 g", "{ops:?}");
}

#[test]
fn default_gray_writes_device_cmyk() {
    // Т9 п. 2: под `/DefaultGray` — DeviceCMYK; вместе с `/DefaultCMYK` ≠ P — отказ.
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /DefaultGray [/ICCBased 5 0 R] >>",
        &[b"0.5 0 0 rg BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&gray(), 1)],
    );
    assert!(ops.contains(&"0 0 0 1 k".to_string()), "{ops:?}");
    // `sources.cmyk` ≠ P: так же, отказа нет.
    let mut p = Plan::default();
    p.black = Some(BlackPaint {
        sources: Arc::new(Profiles::new(gray(), srgb(), other_cmyk(), coated())),
        ..black(true, false, 90.0, 3.0)
    });
    let ops = after(
        &p,
        "/ColorSpace << /DefaultGray [/ICCBased 5 0 R] >>",
        &[b"0.5 0 0 rg BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&gray(), 1)],
    );
    assert!(ops.contains(&"0 0 0 1 k".to_string()), "{ops:?}");
    let mut doc = doc(
        "/ColorSpace << /DefaultGray [/ICCBased 5 0 R] /DefaultCMYK [/ICCBased 6 0 R] >>",
        &[b"0.5 0 0 rg BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&gray(), 1), icc(&other_cmyk(), 4)],
    );
    let before = saved(&doc);
    let error = run(&mut doc, &plan(true, false), &Limits::default()).expect_err("context");
    assert_eq!(error.code, code::CONTEXT);
    assert_eq!(saved(&doc), before);
}

#[test]
fn form_inherited_color_context() {
    // Форма с унаследованным RGB из двух мест: одно значение — правка; RGB и плашка — отказ.
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {FONT} >>"),
        b"BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f",
    );
    let resources = "/XObject << /X 5 0 R >> /ColorSpace << /S0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    let mut same = doc(
        resources,
        &[b"0.8 0 0 rg /X Do q 1 0 0 1 10 0 cm /X Do Q"],
        vec![form.clone()],
    );
    run(&mut same, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(
        lines(&same, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0.8 0 0 rg | 0 0 5 5 re | f")
    );
    let mut mixed = doc(
        resources,
        &[b"0.8 0 0 rg /X Do /S0 cs 1 sc /X Do"],
        vec![form],
    );
    let before = saved(&mixed);
    let error = run(&mut mixed, &plan(true, false), &Limits::default()).expect_err("context");
    assert_eq!(error.code, code::CONTEXT);
    assert_eq!(saved(&mixed), before);
}

#[test]
fn black_text_with_conversion_restores_converted() {
    // Решение 3: с переводом возврат — записью перевода (в выходе нет `rg`).
    let mut p = plan(true, false);
    p.colors = Some(ColorTarget::new(
        coated(),
        Sources::new(gray(), srgb(), coated()),
    ));
    let ops = after(
        &p,
        "",
        &[b"0.8 0 0 rg BT /F1 12 Tf (x) Tj ET 10 10 50 50 re f"],
        vec![],
    );
    assert!(!ops.iter().any(|l| l.ends_with(" rg")), "{ops:?}");
    let k: Vec<&String> = ops.iter().filter(|l| l.ends_with(" k")).collect();
    assert_eq!(k.len(), 2, "{ops:?}");
    assert_eq!(k[0], k[1]);
    assert!(ops.contains(&"0 g".to_string()), "{ops:?}");
}

#[test]
fn deterministic_and_untouched_streams() {
    // Поток без объектов класса — байт в байт; два прогона — одни байты.
    let make = || {
        doc(
            "",
            &[b"0.8 0 0 rg BT /F1 12 Tf (a) Tj ET", b"0 0 5 5 re W n"],
            vec![],
        )
    };
    let mut a = make();
    let mut b = make();
    run(&mut a, &plan(true, true), &Limits::default()).expect("run");
    run(&mut b, &plan(true, true), &Limits::default()).expect("run");
    assert_eq!(saved(&a), saved(&b));
    assert_eq!(lines(&a, Some(5)), split("0 0 5 5 re | W | n"));
}

#[test]
fn type3_untouched() {
    // Т11: глифы Type 3 не чернятся (`U`, §1), и сам показ шрифтом Type 3 — тоже.
    // Один словарь `/Font` на странице: с двумя ключами `/Font` шрифт T3 не находился, и
    // тест проходил и без правки шага (откат 6 был зелёным).
    let t3 = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >>";
    let glyph = stream("", b"1000 0 d0 0 0 1000 1000 re f");
    let mut doc = doc(t3, &[b"0.8 0 0 rg BT /T3 12 Tf (a) Tj ET"], vec![glyph]);
    let before = saved(&doc);
    let report = run(&mut doc, &plan(true, true), &Limits::default()).expect("run");
    assert_eq!(saved(&doc), before);
    assert_eq!(report.black.text, (0, 0));
}

#[test]
fn soft_mask_group_untouched() {
    // Т11, решение 2026-12-01: группа мягкой маски не правится.
    let mask = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> /Resources << {FONT} >>"
        ),
        b"0.8 0 0 rg 0 0 50 50 re f BT /F1 12 Tf (a) Tj ET",
    );
    let mut doc = doc(
        "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
        &[b"/M gs 0.5 0 0 rg 0 0 5 5 re f"],
        vec![mask],
    );
    run(&mut doc, &plan(true, true), &Limits::default()).expect("run");
    assert_eq!(
        lines(&doc, Some(5)),
        split("0.8 0 0 rg | 0 0 50 50 re | f | BT | /F1 12 Tf | (a) Tj | ET")
    );
    assert_eq!(
        lines(&doc, None),
        split("/M gs | 0.5 0 0 rg | 0 g | 0 0 5 5 re | f")
    );
}

#[test]
fn icc_equal_to_destination_under_overprint() {
    // Т9 п. 1: ICCBased = P (выходной профиль `sources`, не `sources.cmyk`) под OPM 1 —
    // DeviceCMYK.
    let mut p = Plan::default();
    p.black = Some(BlackPaint {
        sources: Arc::new(Profiles::new(gray(), srgb(), other_cmyk(), coated())),
        ..black(true, false, 90.0, 3.0)
    });
    let ops = after(
        &p,
        "/ExtGState << /O1 << /OP true /op true /OPM 1 >> >> /ColorSpace << /P [/ICCBased 5 0 R] >>",
        &[b"/O1 gs /P cs 0 0 0 1 sc BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&coated(), 4)],
    );
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    assert_eq!(ops[at - 1], "0 0 0 1 k", "{ops:?}");
}

/// Страница из `n` повторов `unit` (бомба).
fn repeated(unit: &str, n: usize) -> Document {
    doc("", &[unit.repeat(n).as_bytes()], vec![])
}

#[test]
fn bomb_many_texts_linear() {
    // Бомба: 10⁵ текстовых объектов, у каждого после `ET` — путь прежнего цвета. Каждому
    // тексту — одна вставка `0 g` и один возврат: выход 10 операторов на повтор.
    let n = 100_000;
    let unit = "0.8 0 0 rg BT /F1 12 Tf 10 10 Td (a) Tj ET 0 0 1 1 re f ";
    let mut doc = repeated(unit, n);
    let report = run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(report.black.text, (n, 0));
    let ops = lines(&doc, None);
    assert_eq!(ops.len(), 10 * n);
    assert_eq!(ops.iter().filter(|l| *l == "0 g").count(), n);
    assert_eq!(ops.iter().filter(|l| *l == "0.8 0 0 rg").count(), 2 * n);

    // Предел работы меньше прохода — `pdf.limit`, документ прежний.
    let mut doc = repeated(unit, n);
    let before = saved(&doc);
    let mut limits = Limits::default();
    limits.work = n as u64;
    let error = run(&mut doc, &plan(true, false), &limits).expect_err("предел");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&doc), before);
}

#[test]
fn bomb_nested_forms_end_with_error() {
    // Формы в формах глубже предела областей интерпретатора (1 024): ошибка, не паника;
    // документ прежний.
    let depth = 1100;
    let mut rest = Vec::new();
    for i in 0..depth {
        let (resources, data) = if i + 1 < depth {
            (
                format!("/Resources << {FONT} /XObject << /F {} 0 R >> >>", 6 + i),
                "0.8 0 0 rg BT /F1 12 Tf (a) Tj ET /F Do",
            )
        } else {
            (
                format!("/Resources << {FONT} >>"),
                "0.8 0 0 rg 0 0 1 1 re f",
            )
        };
        rest.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {resources}"),
            data.as_bytes(),
        ));
    }
    let mut doc = doc("/XObject << /F 5 0 R >>", &[b"/F Do"], rest);
    let before = saved(&doc);
    let result = run(&mut doc, &plan(true, true), &Limits::default());
    assert!(result.is_err(), "{result:?}");
    assert_eq!(saved(&doc), before);
}

/// Пластины страницы 1 на P (`coated`) с профилями `black` (8 или 16 бит).
fn plates(doc: &Document, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.profiles = ifpdf_render::Profiles::new(gray(), srgb(), coated(), coated());
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.iter().map(|v| u16::from(*v)).collect(),
            ifpdf_render::Samples::U16(s) => s.clone(),
        })
        .collect()
}

/// «Принцип» (в): пластины выхода шага равны пластинам PDF, где цвет класса вписан руками
/// (`expected`), ±0 на 8 и 16 битах; исходник рисуется иначе (случай не пустой).
fn same_plates(
    name: &str,
    plan: &Plan,
    input: &dyn Fn() -> Document,
    expected: &dyn Fn() -> Document,
) {
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let mut done = input();
        run(&mut done, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = plates(&expected(), bits);
        assert_eq!(plates(&done, bits), want, "{name} {bits:?}");
        assert_ne!(
            plates(&input(), bits),
            want,
            "{name} {bits:?}: случай пустой"
        );
    }
}

/// Страница с формами: `resources` страницы, `content`, `rest` с номера 5.
fn page(resources: &str, content: &str, rest: &[(&str, &str)]) -> Document {
    let rest = rest.iter().map(|(d, s)| stream(d, s.as_bytes())).collect();
    doc(resources, &[content.as_bytes()], rest)
}

#[test]
fn plates_text_and_vector_classes() {
    // §1, §2: текст и путь в Gray, RGB, CMYK, ICCBased; белый по порогу на чёрном фоне.
    let bg = "0 0 0 1 k 0 0 100 100 re f ";
    let cases: [(&str, Plan, String, String); 6] = [
        (
            "text rgb, path after",
            plan(true, false),
            "0.8 0 0 rg BT /F1 40 Tf 5 30 Td (H) Tj ET 0 0 30 20 re f".into(),
            "0 g BT /F1 40 Tf 5 30 Td (H) Tj ET 0.8 0 0 rg 0 0 30 20 re f".into(),
        ),
        (
            "vector cmyk fill and stroke",
            plan(false, true),
            "0.1 0.2 0.3 0.4 k 0.2 0.3 0.1 0 K 6 w 10 10 50 50 re B".into(),
            "0 g 0 G 6 w 10 10 50 50 re B".into(),
        ),
        (
            "text light gray to white",
            plan(true, false),
            format!("{bg}0.95 g BT /F1 40 Tf 5 30 Td (H) Tj ET"),
            format!("{bg}1 g BT /F1 40 Tf 5 30 Td (H) Tj ET"),
        ),
        (
            "text Tr 4-6 with clip",
            plan(true, false),
            "BT /F1 40 Tf 6 Tr 4 w 5 30 Td 0.8 0 0 rg 0 0 1 RG (H) Tj 4 Tr (I) Tj 5 Tr (J) Tj ET 0.5 0.5 0.5 rg 0 0 100 100 re f".into(),
            "BT /F1 40 Tf 6 Tr 4 w 5 30 Td 0 g 0 G (H) Tj 4 Tr (I) Tj 5 Tr (J) Tj ET 0.5 0.5 0.5 rg 0 0 100 100 re f".into(),
        ),
        (
            "text ' \" TJ",
            plan(true, false),
            "0.2 0.4 0.9 rg BT /F1 20 Tf 30 TL 5 70 Td (a) Tj (b) ' 2 1 (c) \" [(H) -300 (I)] TJ ET".into(),
            "0 g BT /F1 20 Tf 30 TL 5 70 Td (a) Tj (b) ' 2 1 (c) \" [(H) -300 (I)] TJ ET".into(),
        ),
        (
            "icc gray vector",
            plan(false, true),
            "/G cs 0.3 sc 10 10 50 50 re f".into(),
            "0 g 10 10 50 50 re f".into(),
        ),
    ];
    for (name, plan, input, expected) in &cases {
        let resources = "/ColorSpace << /G [/ICCBased 5 0 R] >>";
        let make = |content: &str| {
            let content = content.to_string();
            move || doc(resources, &[content.as_bytes()], vec![icc(&gray(), 1)])
        };
        same_plates(name, plan, &make(input), &make(expected));
    }
}

#[test]
fn plates_pattern_forms_annotation() {
    // Шаг 0: ячейка узора с цветом, вложенные формы (цвет вызывающего), вид аннотации.
    let pattern = |cell: &'static str| {
        move || {
            page(
                "/Pattern << /P 5 0 R >>",
                "/Pattern cs /P scn 0 0 100 100 re f",
                &[(
                    "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
                    cell,
                )],
            )
        }
    };
    same_plates(
        "pattern cell",
        &plan(false, true),
        &pattern("0.8 0 0 rg 0 0 5 5 re f"),
        &pattern("0 g 0 0 5 5 re f"),
    );
    let forms = |inner: &'static str| {
        move || {
            page(
                "/XObject << /F 5 0 R >>",
                "/F Do",
                &[
                    (
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /G 6 0 R >> >>",
                        "0.8 0 0 rg /G Do 60 60 30 30 re f",
                    ),
                    (
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
                        inner,
                    ),
                ],
            )
        }
    };
    same_plates(
        "nested forms",
        &plan(true, false),
        &forms("BT /F1 40 Tf 5 30 Td (H) Tj ET"),
        &forms("0 g BT /F1 40 Tf 5 30 Td (H) Tj ET"),
    );
    let annotation = |view: &'static str| {
        move || {
            let objects = vec![
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << >> /Annots [5 0 R] >>".to_vec(),
                stream("", b""),
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                    view.as_bytes(),
                ),
            ];
            let bytes = ifpdf_cos::testing::document(&objects);
            Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
        }
    };
    same_plates(
        "annotation view",
        &plan(false, true),
        &annotation("0 0.5 0 rg 10 10 50 50 re f"),
        &annotation("0 g 10 10 50 50 re f"),
    );
}

#[test]
fn plates_overprint_over_cmyk_image() {
    // Наложение с фоном-изображением DeviceCMYK (C, M): текст и путь DeviceCMYK под OPM 1 —
    // `0 0 0 1 k`, голубая и пурпурная пластины фона под ними остаются.
    let make = |color: &'static str| {
        move || {
            page(
                "/XObject << /I 5 0 R >> /ExtGState << /O << /OP true /op true /OPM 1 >> >>",
                &format!(
                    "q 100 0 0 100 0 0 cm /I Do Q /O gs {color} 10 10 50 50 re f BT /F1 40 Tf 5 70 Td (H) Tj ET"
                ),
                &[(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8",
                    "\u{40}\u{60}\u{00}\u{00}",
                )],
            )
        }
    };
    same_plates(
        "overprint over image",
        &plan(true, true),
        &make("0 0 0 0.7 k"),
        &make("0 0 0 1 k"),
    );
}

/// Форма с текстом и путём цветом `color` (вид аннотации или форма ресурсов).
fn colored_form(color: &str) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} >>"),
        format!("{color} BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f").as_bytes(),
    )
}

#[test]
fn uncalled_streams_blackened() {
    // Т11: потоки без вызовов — вид непечатной аннотации (8), невыбранный `/N` (10), `/D`
    // (11), неиспользуемая форма ресурсов (7) — рисуются с начальным состоянием, как
    // выбранный печатный вид (9), который исполняет интерпретатор.
    let mut doc = doc_with(
        "",
        "/Annots [5 0 R 6 0 R]",
        "/XObject << /U 7 0 R >>",
        &[b"0.5 g 0 0 5 5 re f"],
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 0 /AP << /N 8 0 R >> >>".to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AS /On /AP << /N << /On 9 0 R /Off 10 0 R >> /D 11 0 R >> >>".to_vec(),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
        ],
    );
    let report = run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    let expected =
        split("0 0 1 rg | BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0 0 1 rg | 0 0 5 5 re | f");
    for num in [7, 8, 9, 10, 11] {
        assert_eq!(lines(&doc, Some(num)), expected, "obj {num}");
    }
    assert_eq!(lines(&doc, None), split("0.5 g | 0 0 5 5 re | f"));
    assert_eq!(report.black.text, (5, 0));
}

#[test]
fn uncalled_initial_state_and_nested_form() {
    // Начальное состояние §8.4.1 (DeviceGray 0): текст без установки цвета — чёрный без
    // вставки возврата синтезом `0 g`; вложенная форма — с цветом вызывающего.
    let inner = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} >>"),
        b"BT /F1 12 Tf (b) Tj ET 0 0 5 5 re f",
    );
    let outer = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} /XObject << /I 6 0 R >> >>"
        ),
        b"BT /F1 12 Tf (a) Tj ET 0 1 0 rg /I Do",
    );
    let mut doc = doc("/XObject << /U 5 0 R >>", &[b"q Q"], vec![outer, inner]);
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(
        lines(&doc, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0 1 0 rg | /I Do")
    );
    assert_eq!(
        lines(&doc, Some(6)),
        split("BT | /F1 12 Tf | 0 g | (b) Tj | ET | 0 1 0 rg | 0 0 5 5 re | f")
    );
}

#[test]
fn hidden_form_takes_caller_color() {
    // Форма под `Do` с выключенным `/OC` исполнена не была: обход с цветом вызывающего,
    // возврат — синтез его `rg`.
    let mut form = colored_form("");
    let at = form.windows(6).position(|w| w == b"/BBox ").expect("bbox");
    form.splice(at..at, b"/OC 6 0 R ".iter().copied());
    let mut doc = doc_with(
        "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>",
        "",
        "/XObject << /X 5 0 R >>",
        &[b"0 0 1 rg /X Do"],
        vec![form, b"<< /Type /OCG /Name (off) >>".to_vec()],
    );
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(
        lines(&doc, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0 0 1 rg | 0 0 5 5 re | f")
    );
}

#[test]
fn uncalled_with_conversion_restores_converted() {
    // С переводом: возврат в потоке без вызовов — записью перевода его оператора.
    let mut p = plan(true, false);
    p.colors = Some(ColorTarget::new(
        coated(),
        Sources::new(gray(), srgb(), coated()),
    ));
    let mut doc = doc(
        "/XObject << /U 5 0 R >>",
        &[b"q Q"],
        vec![colored_form("0.8 0 0 rg")],
    );
    run(&mut doc, &p, &Limits::default()).expect("run");
    let ops = lines(&doc, Some(5));
    assert!(!ops.iter().any(|l| l.ends_with(" rg")), "{ops:?}");
    assert_eq!(ops[3], "0 g", "{ops:?}");
    assert_eq!(ops[6], ops[0], "{ops:?}");
    assert!(ops[0].ends_with(" k"), "{ops:?}");
}
