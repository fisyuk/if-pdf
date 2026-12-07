//! Замена плашки процессом: шейдинги и функции (бриф S1-43, Р14, В7; ответ Ильи (Б),
//! решения координатора 2026-12-02). Два отношения без наложения: (1) значения новой
//! функции = g(f(t)) входа — композиция ±1 уровень из 255 по 4 097 точкам t (выборка —
//! ±2); (2) пластины выхода = вход на устройстве без краски (`unavailable`) — класс
//! «плавный цвет» S1-19 (порог 13): рендер нарезает шейдинг по виду функции (тип 2/3 —
//! не так, как тип 4), до 3 уровней при равных значениях функции (отклонение, `result.md`).
//! Под наложением — каналы, не равные нулю тождественно, = эталону, прочие — страница без
//! шейдинга.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, Ticket};
use ifpdf_model::Object;
use support::*;

const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
const G2: &str = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>";
const GS: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";
const F2: &str = "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>";
type Plates = Vec<Vec<(String, Vec<u8>)>>;
/// Порог пластин у шейдингов — наш рендер против нашего (ревью диффа посадки 2, Б-М5: замер
/// ревьюера — до 3–4 уровней); порог класса «плавный цвет» 13 (S1-19, решение 2026-11-28) — для
/// сверки с gs, здесь он пропустил бы ошибку выборки.
const SMOOTH: u8 = 4;

fn convert(inks: &[&str]) -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: inks.iter().map(|s| s.to_string()).collect(),
            except: Vec::new(),
            ..Default::default()
        }),
        ..Ticket::default()
    }
}

/// Наибольшая разница и число точек выше `tol` по всем пластинам.
fn worst(got: &Plates, want: &Plates, tol: u8) -> (u8, usize) {
    assert_eq!(got.len(), want.len());
    let mut most = 0;
    let mut over = 0;
    for (a, b) in got.iter().zip(want) {
        assert_eq!(
            a.iter().map(|p| &p.0).collect::<Vec<_>>(),
            b.iter().map(|p| &p.0).collect::<Vec<_>>()
        );
        for ((_, x), (_, y)) in a.iter().zip(b) {
            for (p, q) in x.iter().zip(y) {
                let d = p.abs_diff(*q);
                most = most.max(d);
                over += usize::from(d > tol);
            }
        }
    }
    (most, over)
}

fn ink_names(bytes: &[u8]) -> Vec<String> {
    ifpdf_info::inks_with(&open(bytes), &ifpdf_info::Limits::default(), None)
        .unwrap()
        .inks
        .into_iter()
        .map(|ink| ink.name)
        .collect()
}

/// Страница: фон Magenta 100 %, затем `draw` (под наложением, если `op`); шейдинг —
/// объект 30, узор — 32; прочие объекты.
fn page_doc(op: bool, draw: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let gs = if op { "/OP gs " } else { "" };
    let page = Page::new(
        format!("{BACK}{gs}q 0 20 100 60 re W n {draw} Q").as_bytes(),
        &format!("<</Shading <</Sh 30 0 R>> /Pattern <</P 32 0 R>> {GS}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]).obj(
        32,
        b"<</PatternType 2 /Shading 30 0 R /Matrix [1 0 0 1 0 0]>>",
    );
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn axial(cs: &str, function: &str, extra: &str) -> Vec<u8> {
    format!(
        "<</ShadingType 2 /ColorSpace {cs} /Coords [10 0 90 0] /Extend [true true] \
         /Function {function} {extra}>>"
    )
    .into_bytes()
}

fn sep(g: &str) -> String {
    format!("[/Separation /X /DeviceCMYK {g}]")
}

/// Выгрузка для сверки с gs (`method/gs_convert.py`): `S143_DUMP=<папка>`.
fn dump(input: &[u8], output: &[u8]) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    for (side, bytes) in [("in", input), ("out", output)] {
        let path = std::path::Path::new(&dir).join(format!("c_sh{n}_{side}.pdf"));
        std::fs::write(path, bytes).expect("запись");
    }
}

/// Выход = эталон `unavailable` с допуском `tol`; X нет в `inks`; выход и правка.
fn like_unavailable(input: &[u8], unavailable: &[&str], tol: u8) -> Edited {
    let edited = edit(input, &convert(&["X"])).unwrap();
    dump(input, &edited.bytes);
    let (most, over) = worst(
        &plates(&edited.bytes),
        &plates_device(input, unavailable),
        tol,
    );
    assert_eq!(over, 0, "разница до {most}");
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    edited
}

/// Функция по значению файла.
fn parse_fn(doc: &ifpdf_model::Document, object: &Object) -> ifpdf_color::function::Function {
    use ifpdf_color::function::{Function, Node, Reader};
    let node = match object {
        Object::Ref(id) => Node::Value(doc.value(*id).unwrap().unwrap()),
        other => Node::Object(other.clone()),
    };
    let limits = ifpdf_color::Limits::default();
    let mut work = ifpdf_model::filter::Work::new(limits.decoded);
    let mut reader = Reader {
        doc,
        limits: &limits,
        work: &mut work,
        reading: ifpdf_color::Reading::Gs,
    };
    Function::parse(&mut reader, node).unwrap().unwrap()
}

fn run(function: &ifpdf_color::function::Function, inputs: &[f32]) -> Vec<f32> {
    let mut out = vec![0f32; function.outputs()];
    function
        .eval(inputs, &mut out, ifpdf_color::Reading::Gs)
        .unwrap();
    out
}

/// Значения функции выхода = g(f(t)) входа (два пути к одному ответу): наибольшая
/// разница в уровнях 1/255 по 4 097 точкам t. Шейдинг — объект 30, f — одна функция,
/// g — функция оттенка Separation (объект 31 или прямая).
fn function_diff(input: &[u8], output: &[u8]) -> f32 {
    let (din, dout) = (open(input), open(output));
    let shading_in = dict(input, 30);
    let shading_out = dict(output, 30);
    let f = parse_fn(&din, shading_in.get(b"Function").unwrap());
    let g = match shading_in.get(b"ColorSpace") {
        Some(Object::Array(items)) => parse_fn(&din, &items[3]),
        other => panic!("{other:?}"),
    };
    let composed = parse_fn(&dout, shading_out.get(b"Function").unwrap());
    let domain = f.domain().to_vec();
    let mut most = 0f32;
    for i in 0..=4096 {
        let t = domain[0] + (domain[1] - domain[0]) * i as f32 / 4096.0;
        let want: Vec<f32> = run(&g, &run(&f, &[t]))
            .iter()
            .map(|v| v.clamp(0.0, 1.0))
            .collect();
        let got = run(&composed, &[t]);
        for (a, b) in got.iter().zip(&want) {
            most = most.max((a - b).abs() * 255.0);
        }
    }
    most
}

fn dict(bytes: &[u8], number: u32) -> ifpdf_model::Dict {
    match object(bytes, number) {
        Object::Dict(dict) => dict,
        other => panic!("не словарь: {other:?}"),
    }
}

/// `/ColorSpace` шейдинга `number` выхода; ссылка разыменована (переведённое пространство —
/// один объект, повторное ревью диффа посадки 2, В-Ж2).
fn shading_space(bytes: &[u8], number: u32) -> Option<Object> {
    match dict(bytes, number).get(b"ColorSpace").cloned() {
        Some(Object::Ref(id)) => Some(object(bytes, id.num)),
        other => other,
    }
}

/// Номер объекта новой функции шейдинга 30.
fn function_ref(bytes: &[u8]) -> u32 {
    match dict(bytes, 30).get(b"Function") {
        Some(Object::Ref(id)) => id.num,
        other => panic!("функция: {other:?}"),
    }
}

/// Сырые данные потока объекта (программа типа 4).
fn data(bytes: &[u8], number: u32) -> Vec<u8> {
    raws(bytes).remove(&number).expect("объект")
}

/// Глубина скобок программы (внешние — 1).
fn depth(program: &[u8]) -> usize {
    let (mut level, mut most) = (0usize, 0usize);
    for byte in program {
        match byte {
            b'{' => {
                level += 1;
                most = most.max(level);
            }
            b'}' => level = level.saturating_sub(1),
            _ => {}
        }
    }
    most
}

fn function_type(bytes: &[u8], number: u32) -> i64 {
    match dict(bytes, number).get(b"FunctionType") {
        Some(Object::Int(t)) => *t,
        other => panic!("тип: {other:?}"),
    }
}

/// В7: f типа 2, g типа 2 — композиция одной функцией типа 4, ±1.
#[test]
fn b7_axial_composed() {
    let input = page_doc(false, "/Sh sh", &[(30, axial(&sep(G2), F2, ""))]);
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    assert!(function_diff(&input, &edited.bytes) <= 1.0);
    let f = function_ref(&edited.bytes);
    assert_eq!(function_type(&edited.bytes, f), 4);
    assert_eq!(
        dict(&edited.bytes, 30).get(b"ColorSpace"),
        Some(&Object::Name(ifpdf_model::Name::new("DeviceCMYK")))
    );
}

/// Стыковка с жёстким стопом на 0,5 — ±1 (на стопе нет пятен).
#[test]
fn b7_hard_stop() {
    let f = "<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [\
             <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.3] /N 1>> \
             <</FunctionType 2 /Domain [0 1] /C0 [0.8] /C1 [1] /N 2>>]>>";
    let input = page_doc(false, "/Sh sh", &[(30, axial(&sep(G2), f, ""))]);
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    assert!(function_diff(&input, &edited.bytes) <= 1.0);
    assert_eq!(function_type(&edited.bytes, function_ref(&edited.bytes)), 4);
}

/// Ревью диффа посадки 2, Б-М2: последняя часть верхней стыковки — стыковка, до последней
/// части которой обрезанный вход не доходит (вход [0 0,5], граница 0,75): композиция —
/// программа (тип 4) без пустого куска (+∞, +∞), выход = эталону, функции равны ±1.
#[test]
fn nested_last_part_unreached() {
    let inner = "<</FunctionType 3 /Domain [0 1] /Bounds [0.75] /Encode [0 1 0 1] /Functions [\
                 <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.6] /N 1>> \
                 <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]>>";
    let f = format!(
        "<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 0.5] /Functions [\
         <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.3] /N 1>> {inner}]>>"
    );
    let input = page_doc(false, "/Sh sh", &[(30, axial(&sep(G2), &f, ""))]);
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    assert!(function_diff(&input, &edited.bytes) <= 1.0);
    assert_eq!(function_type(&edited.bytes, function_ref(&edited.bytes)), 4);
}

/// Стыковка из 12 кусков и вложенная стыковка: композиция, глубина скобок ≤ 10, ±1.
#[test]
fn b7_twelve_and_nested() {
    let pieces: Vec<String> = (0..12)
        .map(|i| {
            format!(
                "<</FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1>>",
                (i % 3) as f32 / 3.0,
                ((i + 1) % 4) as f32 / 4.0
            )
        })
        .collect();
    let bounds: Vec<String> = (1..12).map(|i| format!("{:.4}", i as f32 / 12.0)).collect();
    let twelve = format!(
        "<</FunctionType 3 /Domain [0 1] /Bounds [{}] /Encode [{}] /Functions [{}]>>",
        bounds.join(" "),
        "0 1 ".repeat(12),
        pieces.join(" ")
    );
    let inner = "<</FunctionType 3 /Domain [0 1] /Bounds [0.4] /Encode [0 1 1 0] /Functions [\
                 <</FunctionType 2 /Domain [0 1] /C0 [0.1] /C1 [0.6] /N 1>> \
                 <</FunctionType 2 /Domain [0 1] /C0 [0.9] /C1 [0.2] /N 1>>]>>";
    let nested = format!(
        "<</FunctionType 3 /Domain [0 1] /Bounds [0.3 0.7] /Encode [0 1 0.2 0.9 0 1] \
         /Functions [{inner} <</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] \
         /Functions [{inner} {F2}]>> {F2}]>>"
    );
    for f in [twelve, nested] {
        let input = page_doc(false, "/Sh sh", &[(30, axial(&sep(G2), &f, ""))]);
        let edited = like_unavailable(&input, &["X"], SMOOTH);
        assert!(function_diff(&input, &edited.bytes) <= 1.0);
        let number = function_ref(&edited.bytes);
        assert_eq!(function_type(&edited.bytes, number), 4);
        let program = data(&edited.bytes, number);
        assert!(depth(&program) <= 10, "глубина {}", depth(&program));
    }
}

/// g типа 4 — композиция; `/Domain [0.2 0.8]`; `/Function` — массив n функций (DeviceN).
#[test]
fn b7_type4_domain_array() {
    let g4 = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.8 mul exch dup 0 mul exch dup 0.4 mul exch 0.2 mul }",
    );
    let input = page_doc(
        false,
        "/Sh sh",
        &[(30, axial(&sep("31 0 R"), F2, "")), (31, g4)],
    );
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    assert!(function_diff(&input, &edited.bytes) <= 1.0);
    let f = "<</FunctionType 2 /Domain [0.2 0.8] /C0 [0.1] /C1 [0.9] /N 1.5>>";
    let input = page_doc(
        false,
        "/Sh sh",
        &[(30, axial(&sep(G2), f, "/Domain [0.2 0.8]"))],
    );
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    assert!(function_diff(&input, &edited.bytes) <= 1.0);
    let gn = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 1 index 0.8 mul 1 index 0.5 mul 3 index 0.4 mul 3 index 0.2 mul 6 4 roll pop pop }",
    );
    let fs = format!("[{F2} <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]");
    let input = page_doc(
        false,
        "/Sh sh",
        &[
            (30, axial("[/DeviceN [/X /Y] /DeviceCMYK 31 0 R]", &fs, "")),
            (31, gn),
        ],
    );
    let edited = edit(&input, &convert(&["X", "Y"])).unwrap();
    dump(&input, &edited.bytes);
    let (most, over) = worst(
        &plates(&edited.bytes),
        &plates_device(&input, &["X", "Y"]),
        SMOOTH,
    );
    assert_eq!(over, 0, "разница до {most}");
}

/// g типа 0 — выборка по кускам стыковки f (`inks.convert_sampled`), стоп сохранён:
/// функция — стыковка типа 3 с прежними `/Bounds`; класс «плавный цвет» (порог 13).
#[test]
fn b7_sampled() {
    let g0 = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8",
        &[0, 0, 0, 0, 204, 0, 102, 51],
    );
    let f = "<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [\
             <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.3] /N 1>> \
             <</FunctionType 2 /Domain [0 1] /C0 [0.8] /C1 [1] /N 1>>]>>";
    let input = page_doc(
        false,
        "/Sh sh",
        &[(30, axial(&sep("31 0 R"), f, "")), (31, g0)],
    );
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    assert!(codes(&edited.applied).contains(&"inks.convert_sampled"));
    let diff = function_diff(&input, &edited.bytes);
    assert!(diff <= 2.0, "выборка: {diff}");
    match dict(&edited.bytes, 30).get(b"Function") {
        Some(Object::Dict(stitch)) => {
            assert_eq!(stitch.get(b"FunctionType"), Some(&Object::Int(3)));
            assert_eq!(
                stitch.get(b"Bounds"),
                Some(&Object::Array(vec![Object::Real(
                    ifpdf_model::Real::new(0.5).unwrap()
                )]))
            );
        }
        other => panic!("функция: {other:?}"),
    }
}

/// `/Background` переведён (закраска узором-шейдингом, вне `/Coords` без `/Extend`).
#[test]
fn b7_background() {
    let shading = format!(
        "<</ShadingType 2 /ColorSpace {} /Coords [40 0 60 0] /Function {F2} /Background [0.5]>>",
        sep(G2)
    );
    let input = page_doc(
        false,
        "/Pattern cs /P scn 0 20 100 60 re f",
        &[(30, shading.into_bytes())],
    );
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    let background: Vec<f64> = match dict(&edited.bytes, 30).get(b"Background") {
        Some(Object::Array(list)) => list
            .iter()
            .map(|o| match o {
                Object::Real(r) => r.value(),
                Object::Int(i) => *i as f64,
                _ => f64::NAN,
            })
            .collect(),
        other => panic!("фон: {other:?}"),
    };
    let want = [0.4, 0.0, 0.2, 0.1];
    assert_eq!(background.len(), 4);
    for (got, want) in background.iter().zip(want) {
        assert!((got - want).abs() < 1e-6, "{background:?}");
    }
}

/// Сетка типа 4 без `/Function` в Separation — `/Function` = g (тот же объект), ±1.
#[test]
fn b7_mesh_without_function() {
    let mesh = stream(
        &format!(
            "/ShadingType 4 /ColorSpace {} /BitsPerCoordinate 8 /BitsPerComponent 8 \
             /BitsPerFlag 8 /Decode [0 100 0 100 0 1]",
            sep("31 0 R")
        ),
        &[0, 20, 60, 0, 0, 240, 60, 255, 0, 120, 230, 128],
    );
    let input = page_doc(false, "/Sh sh", &[(30, mesh), (31, G2.as_bytes().to_vec())]);
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    assert_eq!(function_ref(&edited.bytes), 31);
    let refused_mesh = stream(
        "/ShadingType 4 /ColorSpace [/DeviceN [/X /Y] /DeviceCMYK 31 0 R] /BitsPerCoordinate 8 \
         /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1]",
        &[0, 20, 60, 0, 0, 0, 240, 60, 255, 0, 0, 120, 230, 128, 0],
    );
    let gn = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop dup 0 0 3 index }",
    );
    let input = page_doc(false, "/Sh sh", &[(30, refused_mesh), (31, gn)]);
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
    let type1 = format!(
        "<</ShadingType 1 /ColorSpace {} /Function <</FunctionType 4 /Domain [0 1 0 1] /Range [0 1]>>>>",
        sep(G2)
    );
    let input = page_doc(false, "/Sh sh", &[(30, type1.into_bytes())]);
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
}

/// Ревью диффа посадки 2, ч. 4, решение 3: сетка типа 4, у которой область f уже интервала t
/// `/Decode` [0 1] (ISO 32000-1 табл. 84: область — надмножество интервала; вход битый,
/// строка очереди), — рендер её рисует, зажимая t вершин областью первой f; перевод ведёт
/// себя так же (домен новой функции — интервал, зажатый в эту область): выход = эталону
/// `unavailable` (порог плавного цвета). f линейная и нет, область внутри и с краю.
#[test]
fn mesh_function_domain_narrower_than_decode() {
    for (domain, n) in [("0 0.5", 1), ("0 0.5", 2), ("0.2 0.7", 1), ("0.3 2", 2)] {
        let mesh = stream(
            &format!(
                "/ShadingType 4 /ColorSpace {} /BitsPerCoordinate 8 /BitsPerComponent 8 \
                 /BitsPerFlag 8 /Decode [0 100 0 100 0 1] \
                 /Function <</FunctionType 2 /Domain [{domain}] /C0 [0] /C1 [1] /N {n}>>",
                sep("31 0 R")
            ),
            &[0, 20, 60, 0, 0, 240, 60, 255, 0, 120, 230, 128],
        );
        let input = page_doc(false, "/Sh sh", &[(30, mesh), (31, G2.as_bytes().to_vec())]);
        like_unavailable(&input, &["X"], SMOOTH);
    }
}

/// Каналы с номерами из маски = эталону ±1, прочие = страница без шейдинга.
fn split_close(got: &Plates, reference: &Plates, without: &Plates, keep: &[&str]) {
    for ((page, want), bare) in got.iter().zip(reference).zip(without) {
        for (((name, x), (_, y)), (_, z)) in page.iter().zip(want).zip(bare) {
            let other = if keep.contains(&name.as_str()) { y } else { z };
            let most = x
                .iter()
                .zip(other)
                .map(|(p, q)| p.abs_diff(*q))
                .max()
                .unwrap_or(0);
            assert!(most <= SMOOTH, "{name}: разница {most}");
        }
    }
}

/// Под наложением (ответ (Б)): DeviceN из ненулевых процессных, Magenta фона не выбита.
#[test]
fn b7_overprint_devicen_of_nonzero() {
    let input = page_doc(true, "/Sh sh", &[(30, axial(&sep(G2), F2, ""))]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump(&input, &edited.bytes);
    match shading_space(&edited.bytes, 30) {
        Some(Object::Array(items)) => {
            let names: Vec<String> = match items.get(1) {
                Some(Object::Array(list)) => list
                    .iter()
                    .filter_map(|o| o.as_name().map(|n| String::from_utf8_lossy(n).into_owned()))
                    .collect(),
                other => panic!("имена: {other:?}"),
            };
            assert_eq!(names, ["Cyan", "Yellow", "Black"]);
        }
        other => panic!("пространство: {other:?}"),
    }
    let without = page_doc(true, "", &[(30, axial(&sep(G2), F2, ""))]);
    split_close(
        &plates(&edited.bytes),
        &plates_device(&input, &["X"]),
        &plates_device(&without, &["X"]),
        &["Cyan", "Yellow", "Black"],
    );
    // Канал типа 4 по разбору не доказуем нулевым, но след — по вычислению (ревью диффа
    // посадки 2, ч. 7, решения 2 и 4): Magenta нулевой во всех пробах — не в следе, DeviceN
    // [Cyan Yellow Black], как у функции типа 2; предупреждения «не доказан» нет.
    let g4 = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.8 mul exch dup 0 mul exch dup 0.4 mul exch 0.2 mul }",
    );
    let input = page_doc(
        true,
        "/Sh sh",
        &[(30, axial(&sep("31 0 R"), F2, "")), (31, g4)],
    );
    let edited = edit(&input, &convert(&["X"])).unwrap();
    assert!(!codes(&edited.applied).contains(&"inks.convert_overprint_partly"));
    match shading_space(&edited.bytes, 30) {
        Some(Object::Array(items)) => {
            let names: Vec<String> = match items.get(1) {
                Some(Object::Array(list)) => list
                    .iter()
                    .filter_map(|o| o.as_name().map(|n| String::from_utf8_lossy(n).into_owned()))
                    .collect(),
                other => panic!("имена: {other:?}"),
            };
            assert_eq!(names, ["Cyan", "Yellow", "Black"]);
        }
        other => panic!("пространство: {other:?}"),
    }
}

/// NChannel `[/X /Cyan]` с записью X в `/Colorants`, f — массив (1 − t, t).
fn nchannel_axial(x: &str) -> Vec<u8> {
    axial(
        &format!(
            "[/DeviceN [/X /Cyan] /DeviceCMYK 31 0 R <</Subtype /NChannel /Colorants \
             <</X [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [{x}] /N 1>>]>>>>]"
        ),
        "[<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>> \
         <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>]",
        "",
    )
}

/// Тинт DeviceN `[/X /Cyan]`: C = 0,5·x + c (обрезка — `/Range`), Y = x.
fn nchannel_tint() -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ exch dup 0.5 mul 3 -1 roll add exch 0 exch 0 }",
    )
}

/// Ревью диффа посадки 2, Б-Ж2: шейдинг в NChannel `[/X /Cyan]` без наложения — смешение
/// (X — по `/Colorants`, Cyan — своим каналом; ISO 32000-1 §8.6.6.5) против эталона
/// `unavailable` с порогом пластин 4 (замер ревьюера — 3; Б-М5).
#[test]
fn nchannel_shading_mix() {
    let input = page_doc(
        false,
        "/Sh sh",
        &[(30, nchannel_axial("0.5 0 1 0")), (31, nchannel_tint())],
    );
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump(&input, &edited.bytes);
    let (most, over) = worst(&plates(&edited.bytes), &plates_device(&input, &["X"]), 4);
    assert_eq!(over, 0, "разница до {most}");
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
}

/// Ревью диффа посадки 2, ч. 4, решение 3: NChannel с негодной функцией оттенка (оператор
/// `min`, которого в ISO 32000-1 §7.10.5 нет) рендер и gs не рисуют, а смешение по
/// `/Colorants` её не вычисляет — перевод её не «чинит»: `inks.malformed` с объектом
/// (прямое пространство шейдинга — шейдинг; пространство ресурсов по ссылке — оно само),
/// документ прежний. С годной функцией тот же вход переводится (`nchannel_shading_mix`).
#[test]
fn nchannel_broken_tint_malformed() {
    let broken = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ min 0 0 0 }",
    );
    let input = page_doc(
        false,
        "/Sh sh",
        &[(30, nchannel_axial("0.5 0 1 0")), (31, broken.clone())],
    );
    assert_eq!(refused(&input, &convert(&["X"])), "inks.malformed");
    let error = ifpdf_inks::plan(&open(&input), &convert(&["X"])).unwrap_err();
    assert_eq!(error.object.map(|id| id.num), Some(30));
    // Без наложения в документе обзора следов нет (с ним объект называет обзор, ч. 10, М3):
    // объект — от самого перевода.
    let plain = Doc::new(vec![
        Page::new(
            format!("{BACK}q 0 20 100 60 re W n /Sh sh Q").as_bytes(),
            "<</Shading <</Sh 30 0 R>>>>",
        )
        .extra(" /MediaBox [0 0 100 100]"),
    ])
    .obj(30, &nchannel_axial("0.5 0 1 0"))
    .obj(31, &broken)
    .bytes();
    let error = ifpdf_inks::plan(&open(&plain), &convert(&["X"])).unwrap_err();
    assert_eq!(error.code, "inks.malformed");
    assert_eq!(error.object.map(|id| id.num), Some(30));
    let space = "[/DeviceN [/X /Cyan] /DeviceCMYK 31 0 R <</Subtype /NChannel /Colorants \
                 <</X [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                 /C1 [0.5 0 1 0] /N 1>>]>>>>]";
    let doc = |tint: &[u8]| {
        let page = Page::new(
            b"/N cs 0.5 0.5 scn 0 0 50 50 re f",
            "<</ColorSpace <</N 40 0 R>>>>",
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page])
            .obj(40, space.as_bytes())
            .obj(31, tint)
            .bytes()
    };
    assert_eq!(refused(&doc(&broken), &convert(&["X"])), "inks.malformed");
    let error = ifpdf_inks::plan(&open(&doc(&broken)), &convert(&["X"])).unwrap_err();
    assert_eq!(error.object.map(|id| id.num), Some(40));
    assert!(edit(&doc(&nchannel_tint()), &convert(&["X"])).is_ok());
}

/// Ревью диффа посадки 2, Б-Ж2: тот же NChannel под наложением (`OPM 1`), у X —
/// `C1 [0 0 1 0]`: процессная Cyan смешения не нулевая тождественно — DeviceN
/// `[/Cyan /Yellow]`, оба канала = эталону, прочие — страница без шейдинга.
#[test]
fn nchannel_shading_overprint() {
    let input = page_doc(
        true,
        "/Sh sh",
        &[(30, nchannel_axial("0 0 1 0")), (31, nchannel_tint())],
    );
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump(&input, &edited.bytes);
    match shading_space(&edited.bytes, 30) {
        Some(Object::Array(items)) => {
            let names: Vec<String> = match items.get(1) {
                Some(Object::Array(list)) => list
                    .iter()
                    .filter_map(|o| o.as_name().map(|n| String::from_utf8_lossy(n).into_owned()))
                    .collect(),
                other => panic!("имена: {other:?}"),
            };
            assert_eq!(names, ["Cyan", "Yellow"]);
        }
        other => panic!("пространство: {other:?}"),
    }
    let without = page_doc(
        true,
        "",
        &[(30, nchannel_axial("0 0 1 0")), (31, nchannel_tint())],
    );
    split_close(
        &plates(&edited.bytes),
        &plates_device(&input, &["X"]),
        &plates_device(&without, &["X"]),
        &["Cyan", "Yellow"],
    );
}

/// Все каналы нулевые под наложением — `sh` убран (`inks.convert_paints_nothing`);
/// закраска таким узором-шейдингом под наложением — `inks.convert_unsupported`.
#[test]
fn b7_overprint_paints_nothing() {
    let zero = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 0] /N 1>>";
    let input = page_doc(true, "/Sh sh", &[(30, axial(&sep(zero), F2, ""))]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    assert!(codes(&edited.applied).contains(&"inks.convert_paints_nothing"));
    let without = page_doc(true, "", &[(30, axial(&sep(zero), F2, ""))]);
    assert_eq!(plates(&edited.bytes), plates_device(&without, &["X"]));
    let input = page_doc(
        true,
        "/Pattern cs /P scn 0 20 100 60 re f",
        &[(30, axial(&sep(zero), F2, ""))],
    );
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
}

/// Бомба: стыковка из 10⁵ функций — программа типа 4 больше 1 МБ, `pdf.limit`.
#[test]
fn bomb_stitching_program_limit() {
    let count = 100_000;
    let mut f = String::from("/FunctionType 3 /Domain [0 1] /Bounds [");
    for i in 1..count {
        f.push_str(&format!("{} ", i as f64 / count as f64));
    }
    f.push_str("] /Encode [");
    f.push_str(&"0 1 ".repeat(count));
    f.push_str("] /Functions [");
    f.push_str(&"41 0 R ".repeat(count));
    f.push(']');
    let input = page_doc(
        false,
        "/Sh sh",
        &[
            (30, axial(&sep(G2), "40 0 R", "")),
            (40, format!("<<{f}>>").into_bytes()),
            (41, F2.as_bytes().to_vec()),
        ],
    );
    // Причина — предел программы, а не выборка (глубина 17 > 10 вела бы в неё).
    let error = edit(&input, &convert(&["X"])).err().expect("отказ");
    assert!(error.text.contains("1 MB"), "{}", error.text);
    assert_eq!(refused(&input, &convert(&["X"])), "pdf.limit");
}

/// Бомба: выборка с дорогой f (тип 4, 10⁵ операторов в неисполняемой ветви) у 50
/// шейдингов — вычисления f из бюджета `function_ops`, `pdf.limit`. У каждого шейдинга
/// свой объект f (та же программа): общая f выбирается один раз (Б-С1), здесь — 50 раз.
#[test]
fn bomb_sampling_budget() {
    let mut program = String::from("{ dup 2 gt { ");
    program.push_str(&"1 add ".repeat(50_000));
    program.push_str("} if }");
    let f = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1]",
        program.as_bytes(),
    );
    let g0 = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8",
        &[0, 0, 0, 0, 204, 0, 102, 51],
    );
    let mut shadings = String::new();
    let mut extra = vec![(31, g0)];
    for i in 0..50u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        extra.push((200 + i, f.clone()));
        extra.push((
            100 + i,
            axial(&sep("31 0 R"), &format!("{} 0 R", 200 + i), ""),
        ));
    }
    let page = Page::new(b"/S0 sh", &format!("<</Shading <<{shadings}>>>>"))
        .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]);
    for (number, body) in &extra {
        doc = doc.obj(*number, body);
    }
    assert_eq!(refused(&doc.bytes(), &convert(&["X"])), "pdf.limit");
}

/// Общий DAG стыковок: 30 уровней (объекты 40–69), каждый трижды ссылается на следующий
/// (3^30 путей); низ — объект 70. `encode` — `/Encode` каждого уровня.
fn dag(encode: &str, bottom: &str) -> Vec<(u32, Vec<u8>)> {
    let mut objects = Vec::new();
    for level in 0..30u32 {
        let next = 41 + level;
        objects.push((
            40 + level,
            format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{next} 0 R {next} 0 R {next} 0 R] \
                 /Bounds [0.25 0.5] /Encode [{encode}]>>"
            )
            .into_bytes(),
        ));
    }
    objects.push((70, bottom.as_bytes().to_vec()));
    objects
}

/// Бомба (ревью безопасности шага 2.5, пп. 1 и 2): f — общий DAG из 30 уровней стыковок,
/// 3^30 кусков при развёртке. «Есть выборка» считается при построении (не обходом DAG),
/// путь куска — общими звеньями, оценка программы — до развёртки: `pdf.limit` по оценке,
/// за ограниченное время.
#[test]
fn bomb_shared_stitching_dag() {
    let mut extra = dag("0 1 0 1 0 1", F2);
    extra.push((30, axial(&sep(G2), "40 0 R", "")));
    let input = page_doc(false, "/Sh sh", &extra);
    let (code, text) = within(60, move || match edit(&input, &convert(&["X"])) {
        Err(error) => (error.code.to_string(), error.text),
        Ok(_) => ("принят".to_string(), String::new()),
    });
    assert_eq!(code, "pdf.limit");
    assert!(text.contains("estimate"), "{text}");
}

/// Общий DAG у g под наложением (ревью безопасности шага 2.5, п. 2): `/Encode` нулями —
/// развёртка в три куска, а «тождественно ноль» по виду обходит все части. Ответ — за
/// ограниченное время. След — по вычислению (ревью диффа посадки 2, ч. 7, решения 2 и 4):
/// g(t) = низ(0) = 0 при всех t — X не переводится ни во что, шейдинг под наложением ничего
/// не красит и убирается (было: каналы по виду низа, Cyan и Black, нулём).
#[test]
fn shared_dag_zero_channels() {
    let mut extra = dag(
        "0 0 0 0 0 0",
        "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0 0.2] /N 1>>",
    );
    extra.push((30, axial(&sep("40 0 R"), F2, "")));
    let input = page_doc(true, "/Sh sh", &extra);
    let codes = within(60, move || {
        let edited = edit(&input, &convert(&["X"])).unwrap();
        codes(&edited.applied)
    });
    assert!(codes.contains(&"inks.convert_paints_nothing"), "{codes:?}");
}

/// `/Range` стыковки длиннее 2 × выходов (ревью безопасности шага 2.5, п. 1) — не путь
/// развёртки, а `inks.malformed`.
#[test]
fn stitching_range_longer_than_outputs() {
    let range = "0 1 ".repeat(10_000);
    let f = format!(
        "<</FunctionType 3 /Domain [0 1] /Functions [{F2} {F2}] /Bounds [0.5] \
         /Encode [0 1 0 1] /Range [{range}]>>"
    );
    let input = page_doc(false, "/Sh sh", &[(30, axial(&sep(G2), &f, ""))]);
    assert_eq!(refused(&input, &convert(&["X"])), "inks.malformed");
}

/// Ревью диффа посадки 2, Б-С1: три шейдинга с одной f и одним пространством X — одна
/// новая функция (принцип 3: повторы — ссылкой): у всех `/Function` — та же ссылка;
/// выход = эталону.
#[test]
fn shared_composition_one_object() {
    let space = sep(G2);
    let page = Page::new(
        format!("{BACK}q 0 20 100 60 re W n /Sh sh /S2 sh /S3 sh Q").as_bytes(),
        "<</Shading <</Sh 30 0 R /S2 31 0 R /S3 33 0 R>>>>",
    )
    .extra(" /MediaBox [0 0 100 100]");
    let input = Doc::new(vec![page])
        .obj(30, &axial(&space, F2, ""))
        .obj(31, &axial(&space, F2, ""))
        .obj(33, &axial(&space, F2, ""))
        .bytes();
    let edited = like_unavailable(&input, &["X"], SMOOTH);
    let refs: Vec<Option<Object>> = [30, 31, 33]
        .iter()
        .map(|n| dict(&edited.bytes, *n).get(b"Function").cloned())
        .collect();
    assert!(matches!(refs[0], Some(Object::Ref(_))), "{refs:?}");
    assert!(refs.iter().all(|r| *r == refs[0]), "{refs:?}");
}

/// Ревью диффа посадки 2, Б-С2: 50 шейдингов с одной дорогой f (тип 4, 10⁵ операторов в
/// неисполняемой ветви) и g типа 0 — выборка одна на (f, g, домен): бюджет `function_ops`
/// не исчерпан, у всех — одна новая функция.
#[test]
fn shared_f_sampled_once() {
    let mut program = String::from("{ dup 2 gt { ");
    program.push_str(&"1 add ".repeat(50_000));
    program.push_str("} if }");
    let f = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1]",
        program.as_bytes(),
    );
    let g0 = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8",
        &[0, 0, 0, 0, 204, 0, 102, 51],
    );
    let mut shadings = String::new();
    let mut doc_objects = vec![(31, g0), (33, f)];
    for i in 0..50u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        doc_objects.push((100 + i, axial(&sep("31 0 R"), "33 0 R", "")));
    }
    let page = Page::new(b"/S0 sh", &format!("<</Shading <<{shadings}>>>>"))
        .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]);
    for (number, body) in &doc_objects {
        doc = doc.obj(*number, body);
    }
    let edited = edit(&doc.bytes(), &convert(&["X"])).unwrap();
    let first = dict(&edited.bytes, 100).get(b"Function").cloned();
    assert!(first.is_some());
    for i in 1..50u32 {
        assert_eq!(
            dict(&edited.bytes, 100 + i).get(b"Function").cloned(),
            first
        );
    }
}

/// Ревью диффа посадки 2, Б-С3 (проба ревьюера): шейдинг типа 2 с `/Domain [0 2]`, f — тип
/// 0 с `/Domain [0 2]`, g — тип 0 (выборка): домен новой функции — t шейдинга, выход =
/// эталону (класс «плавный цвет»). То же с типом 2 у f (программа). Массив f с разными
/// доменами — `function_array_own_domains`.
#[test]
fn sampled_f_domain_from_shading() {
    let f0 = stream(
        "/FunctionType 0 /Domain [0 2] /Range [0 1] /Size [2] /BitsPerSample 8",
        &[0, 255],
    );
    let g0 = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8",
        &[0, 0, 0, 0, 204, 0, 102, 51],
    );
    for f in [
        "33 0 R",
        "<</FunctionType 2 /Domain [0 2] /C0 [0] /C1 [1] /N 1>>",
    ] {
        let input = page_doc(
            false,
            "/Sh sh",
            &[
                (
                    30,
                    axial("[/Separation /X /DeviceCMYK 31 0 R]", f, "/Domain [0 2]"),
                ),
                (31, g0.clone()),
                (33, f0.clone()),
            ],
        );
        like_unavailable(&input, &["X"], SMOOTH);
    }
}

/// Область f не накрывает `/Domain` шейдинга (решения координатора, ревью диффа посадки
/// 2, часть 3, п. 1; ISO 32000-1 §8.7.4.5.3: «Each function's domain shall be a superset
/// of that of the shading dictionary»): вход битый, наш рендер и gs его не рисуют (замер
/// gs 2026-12-03, `measurements.md`). Перевод — `inks.malformed` с объектом шейдинга,
/// документ прежний; и одна f, и f массива, и функция типа 2, и выборка.
#[test]
fn function_domain_not_covering_malformed() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 31 0 R]";
    let tint = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    let wide = "<</FunctionType 2 /Domain [0 2] /C0 [0] /C1 [0.5] /N 1>>";
    let sampled = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8",
        &[0, 128],
    );
    for narrow in [
        "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1>>",
        "33 0 R",
    ] {
        for (space, function, inks) in [
            (devicen, format!("[{narrow} {wide}]"), &["X", "Y"][..]),
            (devicen, format!("[{wide} {narrow}]"), &["X", "Y"][..]),
            (&sep("31 0 R")[..], narrow.to_string(), &["X"][..]),
        ] {
            let g = if inks.len() == 2 {
                tint.clone()
            } else {
                G2.as_bytes().to_vec()
            };
            let input = page_doc(
                false,
                "/Sh sh",
                &[
                    (30, axial(space, &function, "/Domain [0 2]")),
                    (31, g),
                    (33, sampled.clone()),
                ],
            );
            assert_eq!(
                refused(&input, &convert(inks)),
                "inks.malformed",
                "{function}"
            );
            let error = ifpdf_inks::plan(&open(&input), &convert(inks)).unwrap_err();
            assert_eq!(error.object.map(|id| id.num), Some(30), "{function}");
        }
    }
}

/// Массив f с разными доменами, каждый накрывает `/Domain` шейдинга (ревью диффа посадки
/// 2, Б-М3; ISO 32000-1 §7.10.1, §8.7.4.5.3): t зажимается по `/Domain` шейдинга, каждая f
/// вычисляется по своей области; выход = эталону (класс «плавный цвет»). Первая f — с
/// широкой областью [0 1000] и N 2: домен новой функции — t шейдинга, а не область первой
/// f (иначе выборка по [0 1000] теряет изгиб); выборка (вторая f) — по своей [0 1].
#[test]
fn function_array_own_domains() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 31 0 R]";
    let tint = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    let wide = "<</FunctionType 2 /Domain [0 1000] /C0 [0] /C1 [1] /N 2>>";
    let sampled = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8",
        &[0, 128],
    );
    for other in [
        "<</FunctionType 2 /Domain [-1 1] /C0 [0] /C1 [0.5] /N 1>>",
        "33 0 R",
    ] {
        let input = page_doc(
            false,
            "/Sh sh",
            &[
                (
                    30,
                    axial(devicen, &format!("[{wide} {other}]"), "/Domain [0 1]"),
                ),
                (31, tint.clone()),
                (33, sampled.clone()),
            ],
        );
        let edited = edit(&input, &convert(&["X", "Y"])).unwrap();
        dump(&input, &edited.bytes);
        let (most, over) = worst(
            &plates(&edited.bytes),
            &plates_device(&input, &["X", "Y"]),
            SMOOTH,
        );
        assert_eq!(over, 0, "{other}: разница до {most}");
    }
}

/// Функция оттенка типа 2 зажимает вход своим `/Domain` (ISO 32000-1 §7.10.1): g с
/// областью [0 0.5] над f(t) ∈ [0 1] — у t > 0.5 цвет g(0.5); выход = эталону.
#[test]
fn tint_type2_clips_to_own_domain() {
    let g = "<</FunctionType 2 /Domain [0 0.5] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>";
    let input = page_doc(false, "/Sh sh", &[(30, axial(&sep(g), F2, ""))]);
    like_unavailable(&input, &["X"], SMOOTH);
}
