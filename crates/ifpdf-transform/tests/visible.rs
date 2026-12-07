//! S1-52 П1в: наложение `overprint: Visible` (Т5) — запись DeviceN
//! `[/Cyan /Magenta /Yellow /Black]` вместо `k` под `OP` + `OPM 1`.
//!
//! Шаг 0а: рендер движка (`ifpdf-render`) рисует такую DeviceN как исходник — пластина C
//! под объектом выбита, как у RGB-исходника, а у `k` с теми же числами C остаётся
//! (`measurements.md` §2а: gs рисует так же; §11.7.4.3 ISO 32000-2 — ненулевой режим
//! наложения только у DeviceCMYK).
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits as OpenLimits};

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

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// Функция `{}` типа 4: четыре входа → четыре выхода (Т5).
fn identity4() -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{}",
    )
}

/// 1 — каталог, 2 — страницы, 3 — страница (`resources`), 4 — содержимое, далее `rest`.
fn doc(resources: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// Пиксель (C, M, Y, K) 0–255 страницы 1 в точке (`x`, `y`) от верхнего левого угла;
/// рендер на P (`coated`), 72 dpi.
fn pixel(doc: &Document, x: usize, y: usize) -> [u8; 4] {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = ifpdf_render::Bits::Eight;
    options.profiles = ifpdf_render::Profiles::new(gray(), srgb(), coated(), coated());
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    let plates = &rendered.plates;
    let at = y * plates.width as usize + x;
    let mut out = [0u8; 4];
    for (i, plane) in plates.planes.iter().take(4).enumerate() {
        out[i] = match &plane.samples {
            ifpdf_render::Samples::U8(s) => s[at],
            ifpdf_render::Samples::U16(s) => (s[at] >> 8) as u8,
        };
    }
    out
}

const OPM1: &str =
    "/ExtGState << /G1 << /OP true /op true /OPM 1 >> /G0 << /OP true /op true /OPM 0 >> >>";

/// Фон `1 0 0 0 k` на весь лист, поверх квадрат 40×40 под `gs` с покраской `paint`.
fn page(gs: &str, paint: &str) -> Document {
    let content = format!("1 0 0 0 k 0 0 100 100 re f /{gs} gs {paint} 30 30 40 40 re f");
    doc(
        &format!(
            "{OPM1} /ColorSpace << /DN0 [/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceCMYK 5 0 R] >>"
        ),
        content.as_bytes(),
        vec![identity4()],
    )
}

/// Шаг 0а: DeviceN процессных красок под `OPM 1` выбивает C, как исходник; `k` с теми же
/// числами C оставляет; `k` под `OPM 0` — как DeviceN.
#[test]
fn render_devicen_process_inks_knock_out_like_source() {
    let source = pixel(&page("G1", "1 0 0 rg"), 50, 50);
    let numbers = "0 0.918 0.973 0";
    let devicen = pixel(&page("G1", &format!("/DN0 cs {numbers} scn")), 50, 50);
    let cmyk = pixel(&page("G1", &format!("{numbers} k")), 50, 50);
    let opm0 = pixel(&page("G0", &format!("{numbers} k")), 50, 50);
    let background = pixel(&page("G1", "1 0 0 rg"), 5, 5);
    assert_eq!(background, [255, 0, 0, 0], "фон");
    assert_eq!(source[0], 0, "исходник выбивает C: {source:?}");
    assert_eq!(
        devicen[0], source[0],
        "DeviceN: {devicen:?}, исходник {source:?}"
    );
    assert_eq!(cmyk[0], 255, "`k` под OPM 1 оставляет C: {cmyk:?}");
    assert_eq!(opm0, devicen, "`k` под OPM 0 = DeviceN");
}

// --- Шаг 2: запись DeviceN (бриф П1в, п. 4) ---

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{ObjId, Object, SaveOptions};
use ifpdf_transform::{Blend, ColorTarget, Limits, Model, Overprint, Plan, Sources, code, run};

fn plan(f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let mut target = ColorTarget::new(coated(), Sources::new(gray(), srgb(), coated()));
    f(&mut target);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// Операторы потока `num` строками «операнды оператор».
fn ops(doc: &Document, num: u32) -> Vec<String> {
    operators(doc, OpTarget::Stream(ObjId { num, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

/// Пластины страницы 1 (8 бит, P, BPC цели), все пиксели.
fn plates(doc: &Document) -> Vec<Vec<u8>> {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = ifpdf_render::Bits::Eight;
    options.bpc = plan(|_| {}).colors.expect("colors").bpc;
    options.profiles = ifpdf_render::Profiles::new(gray(), srgb(), coated(), coated());
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .take(4)
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.to_vec(),
            ifpdf_render::Samples::U16(s) => s.iter().map(|v| (v >> 8) as u8).collect(),
        })
        .collect()
}

/// Пластины до и после перевода равны ±1.
fn same_plates(name: &str, before: &Document, after: &Document) {
    let (a, b) = (plates(before), plates(after));
    for (plane, (x, y)) in a.iter().zip(&b).enumerate() {
        for (i, (u, v)) in x.iter().zip(y).enumerate() {
            assert!(
                u.abs_diff(*v) <= 1,
                "{name}: пластина {plane}, пиксель {i}: {u} → {v}"
            );
        }
    }
}

/// Документ с фоном `1 0 0 0 k`: содержимое `content` (объект 4), ресурсы `extra`, далее
/// `rest` (с 5).
fn bg(extra: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    doc(
        &format!("{OPM1} {extra}"),
        format!("1 0 0 0 k 0 0 100 100 re f {content}").as_bytes(),
        rest,
    )
}

/// Перевод при `Visible`: пластины ±1 к исходнику; операторы потока 4 после.
fn visible(name: &str, make: &dyn Fn() -> Document) -> (ifpdf_transform::Report, Vec<String>) {
    let mut after = make();
    let report = run(&mut after, &plan(|_| {}), &Limits::default())
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    same_plates(name, &make(), &after);
    (report, ops(&after, 4))
}

/// Заливка, обводка, `B`, трафарет `Do` и `BI … /IM true` под `OPM 1` с нулём: установка,
/// которой рисуют только под правилом, — DeviceN на месте; пластины ±1 к исходнику.
#[test]
fn visible_devicen_kinds() {
    let image = "/XObject << /Im0 5 0 R >>";
    let mask = || {
        stream(
            "/Type /XObject /Subtype /Image /ImageMask true /Width 2 /Height 1 \
             /BitsPerComponent 1",
            b"A",
        )
    };
    let cases: [(&str, &str, &str, Vec<Vec<u8>>); 5] = [
        ("fill", "", "/G1 gs 1 0 0 rg 30 30 40 40 re f", vec![]),
        ("stroke", "", "/G1 gs 1 0 0 RG 9 w 30 30 40 40 re S", vec![]),
        (
            "B",
            "",
            "/G1 gs 1 0 0 rg 1 0 0 RG 9 w 30 30 40 40 re B",
            vec![],
        ),
        (
            "stencil Do",
            image,
            "/G1 gs 1 0 0 rg q 40 0 0 40 30 30 cm /Im0 Do Q",
            vec![mask()],
        ),
        (
            "BI",
            "",
            "/G1 gs 1 0 0 rg q 40 0 0 40 30 30 cm BI /W 2 /H 1 /IM true ID A EI Q",
            vec![],
        ),
    ];
    for (name, extra, content, rest) in cases {
        let make = || bg(extra, content, rest.clone());
        let (report, ops) = visible(name, &make);
        assert_eq!(
            report.devicen_settings,
            if name == "B" { 2 } else { 1 },
            "{name}"
        );
        assert_eq!(report.devicen, 0, "{name}");
        assert!(
            ops.iter().any(|o| o == "/DN0 cs" || o == "/DN0 CS"),
            "{name}: {ops:?}"
        );
    }
}

/// Числа `k` того же места при `overprint: Gs` (Т15): DeviceN пишет их же.
fn gs_numbers(make: &dyn Fn() -> Document, op: &str) -> String {
    let mut doc = make();
    run(
        &mut doc,
        &plan(|t| t.overprint = Overprint::Gs),
        &Limits::default(),
    )
    .expect("gs");
    let found = ops(&doc, 4)
        .into_iter()
        .rev()
        .find(|o| o.ends_with(&format!(" {op}")) && o.split(' ').count() == 5)
        .expect("k");
    found[..found.len() - op.len() - 1].to_string()
}

fn at(ops: &[String], what: &str) -> usize {
    ops.iter()
        .position(|o| o == what)
        .unwrap_or_else(|| panic!("{what}: {ops:?}"))
}

/// Установка, которой рисуют и под правилом, и без него: обёртка — DeviceN перед первым
/// span построения пути, возврат `k` после рисующего оператора; следующая покраска без
/// `OPM` — прежним `k`; числа DeviceN — числа `k` при `Gs`.
#[test]
fn visible_wraps_path_and_returns_k() {
    let make = || {
        bg(
            "",
            "/G1 gs 1 0 0 rg 0 0 50 50 re f /G0 gs 50 50 50 50 re f",
            vec![],
        )
    };
    let numbers = gs_numbers(&make, "k");
    let (report, ops) = visible("wrap", &make);
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
    let set = at(&ops, "/DN0 cs");
    assert_eq!(ops[set + 1], format!("{numbers} scn"), "{ops:?}");
    assert_eq!(
        ops[set + 2],
        "0 0 50 50 re",
        "перед первым span пути: {ops:?}"
    );
    assert_eq!(ops[set + 3], "f");
    assert_eq!(ops[set + 4], format!("{numbers} k"), "возврат: {ops:?}");
    assert_eq!(ops[set - 1], format!("{numbers} k"), "установка: {ops:?}");
}

/// Текст: `Tr 1` берёт флаг `OP` обводки (`op` ложен), `Tr 0` при ложном `op` — без
/// DeviceN; обёртка — перед `Tj`, возврат `K` после.
#[test]
fn visible_text_stroke_flag_and_wrap() {
    let extra = "/Font << /F0 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
                 /ExtGState << /G2 << /OP true /op false /OPM 1 >> /G0 << /OPM 0 >> >>";
    let make = |tr: u8| {
        move || {
            doc(
                extra,
                format!(
                    "/G2 gs 1 0 0 RG 1 0 0 rg BT /F0 9 Tf {tr} Tr 1 1 Td (A) Tj ET \
                     /G0 gs 0 0 5 5 re B"
                )
                .as_bytes(),
                vec![],
            )
        }
    };
    let numbers = gs_numbers(&make(1), "K");
    let mut doc = make(1)();
    let report = run(&mut doc, &plan(|_| {}), &Limits::default()).expect("Tr 1");
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
    let ops = ops(&doc, 4);
    let set = at(&ops, "/DN0 CS");
    assert_eq!(ops[set + 1], format!("{numbers} SCN"), "{ops:?}");
    assert!(ops[set + 2].ends_with(" Tj"), "перед Tj: {ops:?}");
    assert_eq!(ops[set + 3], format!("{numbers} K"), "возврат: {ops:?}");
    let mut doc = make(0)();
    let report = run(&mut doc, &plan(|_| {}), &Limits::default()).expect("Tr 0");
    assert_eq!(
        report.devicen + report.devicen_settings,
        0,
        "Tr 0 при op false"
    );
}

/// Два `sc` подряд в одном пространстве и `sc` во втором потоке `/Contents`: установка перед
/// `sc` своего канала — обёртками (иначе следующий `sc` шёл бы в DeviceN, табл. 73);
/// последняя — DeviceN на месте; пластины ±1.
#[test]
fn visible_next_sc_keeps_wraps() {
    let icc = stream("/N 3", &srgb());
    let make = |split: bool| {
        let first = "1 0 0 0 k 0 0 100 100 re f /G1 gs /CS0 cs 1 0 0 sc 0 0 50 50 re f";
        let second = "0 1 0 sc 50 50 50 50 re f";
        let (contents, streams) = if split {
            (
                "[4 0 R 5 0 R]",
                vec![stream("", first.as_bytes()), stream("", second.as_bytes())],
            )
        } else {
            (
                "4 0 R",
                vec![
                    stream("", format!("{first} {second}").as_bytes()),
                    b"null".to_vec(),
                ],
            )
        };
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} \
                 /Resources << {OPM1} /ColorSpace << /CS0 [/ICCBased 6 0 R] >> >> >>"
            )
            .into_bytes(),
        ];
        objects.extend(streams);
        objects.push(icc.clone());
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    for split in [false, true] {
        let name = if split { "second /Contents" } else { "two sc" };
        let mut after = make(split);
        let report = run(&mut after, &plan(|_| {}), &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        same_plates(name, &make(split), &after);
        assert_eq!((report.devicen, report.devicen_settings), (1, 1), "{name}");
        let ops = ops(&after, 4);
        // Начальный цвет после `cs` и первый `sc` — прежними операторами.
        let sc = ops.iter().filter(|o| o.ends_with(" sc")).count();
        assert_eq!(sc, 2, "{name}: первый sc — на месте: {ops:?}");
        assert!(
            ops[at(&ops, "/DN0 cs") - 1].ends_with(" sc"),
            "{name}: {ops:?}"
        );
    }
}

/// Форма в двух вызовах — под `OPM 1` и под `OPM 0`: DeviceN, если её требует хоть один
/// вызов (обёртки), без отказа; пластины ±1.
#[test]
fn visible_form_called_with_both_modes() {
    let make = || {
        bg(
            "/XObject << /Fm0 5 0 R >>",
            "/G1 gs q 1 0 0 1 5 5 cm /Fm0 Do Q /G0 gs q 1 0 0 1 55 55 cm /Fm0 Do Q",
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                b"1 0 0 rg 0 0 40 40 re f",
            )],
        )
    };
    let (report, _) = visible("form", &make);
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
}

/// Форма рисует унаследованным цветом (ревью диффа П1в, Д1): обёртка лежит в общей форме,
/// числа — от установки вызывающего. Второй вызывающий другим цветом (нетронутый `k`, другой
/// RGB) — отказ «overprint mode 1 with zero tone (DeviceN)» с местом в форме, документ
/// прежний; оба вызова под одной установкой — обёртка, пластины ±1.
#[test]
fn visible_inherited_form_two_callers() {
    let make = |second: &str| {
        let content = format!(
            "/G1 gs 1 0 0 rg q 1 0 0 1 5 5 cm /Fm0 Do Q {second} q 1 0 0 1 55 55 cm /Fm0 Do Q"
        );
        bg(
            "/XObject << /Fm0 5 0 R >>",
            &content,
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                b"0 0 40 40 re f",
            )],
        )
    };
    for (name, second) in [("cmyk untouched", "0 1 0 0 k"), ("other rgb", "0 0 1 rg")] {
        let mut doc = make(second);
        let before = saved(&doc);
        let error = run(&mut doc, &plan(|_| {}), &Limits::default()).expect_err(name);
        assert_eq!(error.code, code::NOT_READY, "{name}: {error}");
        assert!(
            error
                .message
                .contains("overprint mode 1 with zero tone (DeviceN)"),
            "{name}: {error}"
        );
        assert!(
            error.places.iter().any(|p| p.starts_with("obj 5 0 ")),
            "{name}: место в форме: {error}"
        );
        assert_eq!(saved(&doc), before, "{name}: документ изменён");
    }
    let (report, _) = visible("one caller", &|| make(""));
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
}

/// Цели `Gray` и `Rgb` — без правила Т5: DeviceN не пишется.
#[test]
fn visible_other_models_without_devicen() {
    for model in [Model::Gray, Model::Rgb] {
        // Источник с нулём после записи у цели: голубой у RGB, чёрный RGB у серого.
        let paint = if model == Model::Gray {
            "0 0 0 rg"
        } else {
            "1 0 0 0 k"
        };
        let mut doc = bg("", &format!("/G1 gs {paint} 30 30 40 40 re f"), vec![]);
        let destination = if model == Model::Gray { gray() } else { srgb() };
        let report = run(
            &mut doc,
            &plan(|t| {
                t.model = model;
                t.destination = destination;
            }),
            &Limits::default(),
        )
        .unwrap_or_else(|e| panic!("{model:?}: {e}"));
        assert_eq!(report.devicen + report.devicen_settings, 0, "{model:?}");
        assert!(
            !ops(&doc, 4).iter().any(|o| o.starts_with("/DN")),
            "{model:?}"
        );
    }
}

/// Детерминизм (принцип 5): два прогона — одни байты. Бомба: 10⁵ обёрток при малом
/// `Limits::memory` — `pdf.limit`, документ прежний.
#[test]
fn visible_deterministic_and_bounded() {
    let make = || {
        bg(
            "",
            "/G1 gs 1 0 0 rg 0 0 50 50 re f /G0 gs 0 0 5 5 re f",
            vec![],
        )
    };
    let once = || {
        let mut doc = make();
        run(&mut doc, &plan(|_| {}), &Limits::default()).expect("run");
        saved(&doc)
    };
    assert_eq!(once(), once());
    let paints = "0 0 1 1 re f ".repeat(100_000);
    let mut doc = bg(
        "",
        &format!("/G1 gs 1 0 0 rg {paints} /G0 gs 0 0 1 1 re f"),
        vec![],
    );
    let before = saved(&doc);
    let mut limits = Limits::default();
    limits.memory = 1 << 20;
    let error = run(&mut doc, &plan(|_| {}), &limits).expect_err("limit");
    assert_eq!(error.code, code::LIMIT, "{error:?}");
    assert_eq!(saved(&doc), before);
}

/// Документ с группой формы `/CS /DeviceRGB` (`Replace`) и DeviceN под `OPM 1` с нулём в ней
/// (`Visible`): `Report` и байты записи (бриф П1в, «Детерминизм»).
fn p1v_outcome() -> String {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
         /Group << /S /Transparency /I true /CS /DeviceRGB >> \
         /Resources << /ExtGState << /G1 << /OP true /op true /OPM 1 >> >> >>",
        b"/G1 gs 1 0 0 rg 0 0 50 50 re f",
    );
    let mut doc = bg("/XObject << /F 5 0 R >>", "/F Do", vec![form]);
    let report = run(
        &mut doc,
        &plan(|t| t.blend = Some(Blend::Replace)),
        &Limits::default(),
    )
    .expect("run");
    assert!(
        report.devicen + report.devicen_settings > 0 && report.groups.replaced == 1,
        "{report:?}"
    );
    let bytes = saved(&doc);
    let fnv = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{report:?}\nbytes {} {fnv:016x}", bytes.len())
}

#[test]
fn p1v_deterministic_child() {
    if std::env::var_os("S152_P1V_CHILD").is_some() {
        println!("ИТОГ<<{}>>ИТОГ", p1v_outcome());
    }
}

/// Одинаковые вход и план — одинаковые байты и `Report` в двух процессах (принцип 5).
#[test]
fn p1v_deterministic_in_two_processes() {
    let exe = std::env::current_exe().expect("тест");
    let out = std::process::Command::new(exe)
        .args([
            "p1v_deterministic_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("S152_P1V_CHILD", "1")
        .output()
        .expect("второй процесс");
    let text = String::from_utf8_lossy(&out.stdout);
    let theirs = text
        .split("ИТОГ<<")
        .nth(1)
        .and_then(|t| t.split(">>ИТОГ").next())
        .expect("итог второго процесса");
    assert_eq!(theirs, p1v_outcome());
}
