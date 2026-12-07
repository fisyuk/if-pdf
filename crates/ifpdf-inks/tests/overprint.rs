//! Наложение без `/OPM 1` (решения координатора по ревью диффа посадки 2, п. 10; ответ Ильи
//! (Б), `docs/DECISIONS.md` 2026-12-02): закраска вектором плашки X под `op`/`OP` при
//! `/OPM` ≠ 1 — запись X в DeviceN из процессных, не равных нулю тождественно (ISO 32000-1
//! §8.6.7: DeviceN под наложением не трогает краски вне своих имён). Отношение — пластина
//! Magenta (фон) выхода равна пластине Magenta входа на устройстве с X: наложение сохранено.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, OverprintZero, Ticket};
use ifpdf_model::Object;
use support::*;

const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                 /C1 [0.8 0 0.4 0.2] /N 1>>]";
const OP: &str = "/ExtGState <</OP <</OP true /op true>>>>";
const OPM1: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";

fn convert() -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: vec!["X".into()],
            except: Vec::new(),
            ..Default::default()
        }),
        ..Ticket::default()
    }
}

/// Страница 100 × 100 с фоном Magenta; `/ColorSpace` — объект 20 (`/X`).
fn doc(body: &str, resources: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(
        format!("{BACK}{body}").as_bytes(),
        &format!("<</ColorSpace 20 0 R {resources}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]).obj(20, format!("<</X {X}>>").as_bytes());
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn plate<'p>(plates: &'p [Vec<(String, Vec<u8>)>], name: &str) -> &'p [u8] {
    plates[0]
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, p)| p.as_slice())
        .expect("пластина")
}

/// Отсчёт пластины в точке (x, y) от левого нижнего угла.
fn at(plates: &[Vec<(String, Vec<u8>)>], name: &str, x: usize, y: usize) -> u8 {
    plate(plates, name)[(99 - y) * 100 + x]
}

/// Значение `/X` словаря объекта `number` выхода.
fn entry(bytes: &[u8], number: u32) -> Object {
    match object(bytes, number) {
        Object::Dict(dict) => deref(bytes, dict.get(b"X")).expect("/X"),
        other => panic!("не словарь: {other:?}"),
    }
}

/// Значение выхода со ссылкой разыменованной (переведённое пространство — один объект,
/// повторное ревью диффа посадки 2, В-Ж2).
fn deref(bytes: &[u8], value: Option<&Object>) -> Option<Object> {
    match value {
        Some(Object::Ref(id)) => Some(object(bytes, id.num)),
        other => other.cloned(),
    }
}

fn is_process_devicen(space: &Object, names: &[&str]) -> bool {
    let Object::Array(items) = space else {
        return false;
    };
    let got: Vec<String> = match items.get(1) {
        Some(Object::Array(list)) => list
            .iter()
            .filter_map(|o| match o {
                Object::Name(n) => Some(String::from_utf8_lossy(n.as_bytes()).into_owned()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    matches!(items.first(), Some(Object::Name(n)) if n.as_bytes() == b"DeviceN") && got == names
}

/// Проба ra11 ревьюера А: квадрат X и изображение X под `OP` без `/OPM` — Magenta фона под
/// обоими сохраняется (255), запись X — DeviceN [Cyan Yellow Black].
#[test]
fn ra11_vector_and_image_keep_overprint() {
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {X}"
        ),
        &[255u8],
    );
    let input = doc(
        "/OP gs /X cs 1 scn 10 10 30 30 re f q 30 0 0 30 60 60 cm /Im Do Q",
        &format!("{OP} /XObject <</Im 30 0 R>>"),
        &[(30, image)],
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(at(&after, "Magenta", 20, 20), 255);
    assert_eq!(at(&after, "Magenta", 75, 75), 255);
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
    assert_eq!(at(&after, "Cyan", 20, 20), 204);
    assert!(is_process_devicen(
        &entry(&edited.bytes, 20),
        &["Cyan", "Yellow", "Black"]
    ));
    // Изображение — Indexed с таблицей всех тонов: тон 0 — возможный нуль следа (М1).
    assert_eq!(only_images(&edited), Some(1));
}

/// Число изображений в `inks.convert_overprint_zero`, если в счёте только они.
fn only_images(edited: &Edited) -> Option<usize> {
    let text = &edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_overprint_zero")?
        .text;
    let rest = text
        .split(": vector 0, images with a possible zero ")
        .nth(1)?;
    let (count, tail) = rest.split_once(',')?;
    tail.starts_with(" shadings 0, patterns 0;")
        .then(|| count.parse().ok())
        .flatten()
}

/// Тот же вход с `/OPM 1`: единица — в классе `/OPM 1` переписи (проход наложения идёт и
/// при `/OPM 1`: нуль следа, ревью диффа посадки 2, ч. 6), нулей следа нет — запись
/// `/DeviceCMYK`, операнды — четыре числа (выход как до правки п. 10).
#[test]
fn opm1_device_cmyk_as_before() {
    let input = doc("/OP gs /X cs 1 scn 10 10 30 30 re f", OPM1, &[]);
    let planned = ifpdf_inks::plan(&open(&input), &convert()).unwrap();
    let census = planned.overprint_census().expect("перепись");
    assert_eq!((census.opm1, census.other, census.mixed), (1, 0, 0));
    let edited = edit(&input, &convert()).unwrap();
    assert_eq!(
        entry(&edited.bytes, 20),
        Object::Name(ifpdf_model::Name::new("DeviceCMYK"))
    );
    let text = String::from_utf8_lossy(&edited.bytes).into_owned();
    assert!(text.contains("0.8 0 0.4 0.2 scn"), "операнды CMYK");
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
}

/// Форма со своим `/X`, вызванная под наложением и без: запись формы — DeviceN; Magenta
/// выхода равна Magenta входа (под наложением — фон, без — выбивание).
#[test]
fn form_under_overprint_and_not() {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 50 50] /Resources <</ColorSpace 41 0 R>>",
        b"/X cs 1 scn 0 0 50 50 re f",
    );
    let input = doc(
        "q /OP gs /Fm Do Q q 1 0 0 1 50 50 cm /Fm Do Q",
        &format!("{OP} /XObject <</Fm 40 0 R>>"),
        &[(40, form), (41, format!("<</X {X}>>").into_bytes())],
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(at(&after, "Magenta", 25, 25), 255);
    assert_eq!(at(&after, "Magenta", 75, 75), 0);
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
    assert!(is_process_devicen(
        &entry(&edited.bytes, 41),
        &["Cyan", "Yellow", "Black"]
    ));
}

/// Унаследованный цвет: форма без ресурсов ставит `/X` вызывающего (`Need`) под наложением —
/// запись страницы DeviceN, операнды формы — три значения.
#[test]
fn inherited_name_under_overprint() {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 50 50]",
        b"/X cs 0.5 scn 0 0 50 50 re f",
    );
    let input = doc(
        "/OP gs /Fm Do",
        &format!("{OP} /XObject <</Fm 40 0 R>>"),
        &[(40, form)],
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
    assert_eq!(at(&after, "Cyan", 25, 25), 102);
    assert!(is_process_devicen(
        &entry(&edited.bytes, 20),
        &["Cyan", "Yellow", "Black"]
    ));
    let text = String::from_utf8_lossy(&edited.bytes).into_owned();
    assert!(text.contains("0.4 0.2 0.1 scn"), "операнды DeviceN");
}

/// Тон 0 под наложением без `/OPM 1`: компоненты маски дают ноль — предупреждение.
#[test]
fn zero_under_overprint_warns() {
    let input = doc("/OP gs /X cs 0 scn 10 10 30 30 re f", OP, &[]);
    let edited = edit(&input, &convert()).unwrap();
    assert!(codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
    let quiet = doc("/X cs 0 scn 10 10 30 30 re f", OP, &[]);
    let edited = edit(&quiet, &convert()).unwrap();
    assert!(!codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
}

/// Indexed над X под наложением без `/OPM 1` (ревью диффа посадки 2, ч. 7, решение 3;
/// прежде — отказ): Indexed над DeviceN следа [Cyan Yellow Black], таблица — переведённые
/// значения в каналах следа (ISO 32000-1 §8.6.6.3). Выход = эталону с такой записью руками
/// (X 1 → 0,8 0,4 0,2 → CC 66 33); Magenta фона = входу, каналы следа = входу через
/// запасное — наш рендер и gs.
#[test]
fn indexed_under_overprint_trace() {
    let doc = |space: &str| {
        let page = Page::new(
            format!("{BACK}/OP gs /I cs 1 sc 10 10 30 30 re f").as_bytes(),
            &format!("<</ColorSpace <</I {space}>> {OP}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page])
            .obj(
                40,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ 3 -1 roll 0 4 -2 roll }",
                ),
            )
            .bytes()
    };
    let input = doc(&format!("[/Indexed {X} 1 <00ff>]"));
    let twin =
        doc("[/Indexed [/DeviceN [/Cyan /Yellow /Black] /DeviceCMYK 40 0 R] 1 <000000CC6633>]");
    let edited = edit(&input, &convert()).unwrap();
    dump_trace(
        "indexed_trace",
        &input,
        &edited.bytes,
        &["Cyan", "Yellow", "Black"],
    );
    let (out, reference) = (plates(&edited.bytes), plates(&twin));
    for name in ["Cyan", "Magenta", "Yellow", "Black"] {
        assert_eq!(plate(&out, name), plate(&reference, name), "{name}");
    }
    assert_eq!(at(&out, "Magenta", 20, 20), 255);
    trace_relation(&input, &edited.bytes, &["Cyan", "Yellow", "Black"]);
}

/// Шейдинг-сетка (тип 4) с Indexed над X, след которой — все четыре процессные (Indexed
/// над DeviceCMYK): тот же файл без наложения переводится, под `OP` — отказ
/// `inks.convert_unsupported` (ограничение ч. 7; строка очереди ч. 8, решение 6).
#[test]
fn mesh_indexed_cmyk_under_overprint_refused() {
    let x4 = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0.2 0.3 0.4 0.5] /N 1>>]";
    let mesh = stream(
        &format!(
            "/ShadingType 4 /ColorSpace [/Indexed {x4} 1 <00ff>] /BitsPerCoordinate 8 \
             /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1]"
        ),
        &[0, 20, 60, 0, 0, 240, 60, 255, 0, 120, 230, 255],
    );
    let input = |body: &str| {
        let page = Page::new(
            format!("{BACK}{body}").as_bytes(),
            &format!("<</Shading <</Sh 30 0 R>> {OP}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page]).obj(30, &mesh).bytes()
    };
    edit(&input("/Sh sh"), &convert()).expect("без наложения — перевод");
    assert_eq!(
        refused(&input("/OP gs /Sh sh"), &convert()),
        "inks.convert_unsupported"
    );
}

/// DeviceN `[/X /Yellow]` (C = 0,8 · X, Y = Yellow) под Indexed `/I`, таблица `lookup`, с
/// `OP`+`OPM 1` (ревью диффа посадки 2, ч. 6, решение 1).
fn indexed_named(body: &str, lookup: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(
        format!("{BACK}/OP gs /I cs {body} 10 10 30 30 re f").as_bytes(),
        &format!(
            "<</ColorSpace <</I [/Indexed [/DeviceN [/X /Yellow] /DeviceCMYK 31 0 R] 1 \
             {lookup}]>> {OPM1}>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]).obj(
        31,
        &stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0.8 mul 0 3 -1 roll 0 }",
        ),
    );
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

/// Indexed над DeviceN с названной процессной под `OP`+`OPM 1` — как при `/OPM` ≠ 1
/// (повторное ревью диффа посадки 2, решение 2): база — DeviceN следа [Cyan Yellow] при любой
/// записи (1 — X 0,5, Yellow 1; 0 — Yellow 0) и при таблице-потоке, Indexed над ней пишется
/// (ч. 7, решение 3). Выход против входа: Magenta фона и Black = входу с X, Cyan и Yellow =
/// входу через запасное — наш рендер и gs.
#[test]
fn indexed_opm1_named_zero_by_value() {
    let input = indexed_named("1 sc", "<80008 0ff>", &[]);
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Yellow"), plate(&before, "Yellow"));
    let input = indexed_named("0 sc", "<80008 0ff>", &[]);
    let edited = edit(&input, &convert()).unwrap();
    dump_trace(
        "indexed_named_zero",
        &input,
        &edited.bytes,
        &["Cyan", "Yellow"],
    );
    trace_relation(&input, &edited.bytes, &["Cyan", "Yellow"]);
    assert_eq!(cmyk100(&plates(&edited.bytes), 20, 20), [102, 255, 0, 0]);
    let table = stream("", &[0x80, 0x00, 0x80, 0xff]);
    let input = indexed_named("1 sc", "32 0 R", &[(32, table)]);
    let edited = edit(&input, &convert()).unwrap();
    trace_relation(&input, &edited.bytes, &["Cyan", "Yellow"]);
}

/// Три случая пояснения `docs/board/q/s143-zero-tint.pdf` (ревью диффа посадки 2, ч. 6,
/// решение 2, «след плашки»): X → C 1, M 0,5 (C0 = 0); объект X тоном 0 под `OP`+`OPM 1`.
const ZERO_TINT: &str = "/CS0 cs 1 scn 40 60 150 150 re f\n\
    q /GS0 gs /CS0 cs 0 scn 85 105 60 60 re f Q\n\
    0.6 0.4 0.2 0 k 230 60 150 150 re f\n\
    q /GS0 gs /CS0 cs 0 scn 275 105 60 60 re f Q\n\
    0.6 0.4 0.2 0 k 420 60 150 150 re f\n\
    q /GS0 gs /CS0 cs 1 scn 445 85 100 100 re f Q\n\
    q /GS0 gs /CS0 cs 0 scn 465 105 60 60 re f Q\n";

fn zero_tint(body: &str, c1: &str) -> Vec<u8> {
    let page = Page::new(
        body.as_bytes(),
        "<</ColorSpace <</CS0 5 0 R>> /ExtGState <</GS0 6 0 R>>>>",
    )
    .extra(" /MediaBox [0 0 610 270]");
    Doc::new(vec![page])
        .obj(6, b"<</Type /ExtGState /OP true /op true /OPM 1>>")
        .obj(
            5,
            format!(
                "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                 /C1 [{c1}] /N 1>>]"
            )
            .as_bytes(),
        )
        .bytes()
}

/// Запись `/CS0` ресурсов страницы выхода.
fn cs0(bytes: &[u8]) -> Object {
    let Object::Dict(page) = object(bytes, 3) else {
        panic!("страница");
    };
    let lookup = |dict: &ifpdf_model::Dict, key: &[u8]| match dict.get(key) {
        Some(Object::Dict(inner)) => inner.clone(),
        Some(Object::Ref(id)) => match object(bytes, id.num) {
            Object::Dict(inner) => inner,
            other => panic!("не словарь: {other:?}"),
        },
        other => panic!("нет словаря: {other:?}"),
    };
    let spaces = lookup(&lookup(&page, b"Resources"), b"ColorSpace");
    deref(bytes, spaces.get(b"CS0")).expect("/CS0")
}

/// C, M, Y, K страницы 610 × 270 в точке (x, y) от левого нижнего угла.
fn cmyk(plates: &[Vec<(String, Vec<u8>)>], x: usize, y: usize) -> [u8; 4] {
    ["Cyan", "Magenta", "Yellow", "Black"].map(|name| plate(plates, name)[(269 - y) * 610 + x])
}

/// Тикет: X, нуль следа под наложением — `mode`.
fn convert_mode(mode: OverprintZero) -> Ticket {
    let mut ticket = convert();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = mode;
    }
    ticket
}

/// Точки трёх случаев (x, y) и C, M, Y, K выхода руками из функции перевода (C = t,
/// M = 0,5 · t → 255, 128; заливка 0,6 0,4 0,2 0 → 153 102 51 0): `erase` — окно случая 1
/// бумага, 2 — заливка без каналов следа (C, M), 3 — то же в окне; `keep` — нуль не красит:
/// в окне 1 — X 100 %, в 2 — заливка, в окне 3 — X 100 % над заливкой.
fn zero_tint_points(erase: bool) -> Vec<(usize, usize, [u8; 4])> {
    let x = [255, 128, 0, 0];
    let fill = [153, 102, 51, 0];
    let x_over_fill = [255, 128, 51, 0];
    vec![
        (115, 135, if erase { [0, 0, 0, 0] } else { x }),
        (50, 70, x),
        (305, 135, if erase { [0, 0, 51, 0] } else { fill }),
        (240, 70, fill),
        (495, 135, if erase { [0, 0, 51, 0] } else { x_over_fill }),
        (450, 90, x_over_fill),
        (425, 65, fill),
    ]
}

/// Значения пластин в точках — ±1 (M = 0,5 · 255).
fn assert_points(
    plates: &[Vec<(String, Vec<u8>)>],
    width: usize,
    height: usize,
    points: &[(usize, usize, [u8; 4])],
) {
    for (x, y, want) in points {
        let got = ["Cyan", "Magenta", "Yellow", "Black"]
            .map(|name| plate(plates, name)[(height - 1 - y) * width + x]);
        let close = got.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= 1);
        assert!(close, "({x}, {y}): {got:?} против {want:?}");
    }
}

/// Выгрузка для сверки с gs (`method/gs_convert.py`, режим точек): вход, выход и точки
/// с ожиданием руками (`c_<случай>_points.txt`: x y C M Y K).
fn dump_points(name: &str, input: &[u8], output: &[u8], points: &[(usize, usize, [u8; 4])]) {
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    for (kind, bytes) in [("in", input), ("out", output)] {
        std::fs::write(dir.join(format!("c_{name}_{kind}.pdf")), bytes).expect("запись");
    }
    let lines: Vec<String> = points
        .iter()
        .map(|(x, y, v)| format!("{x} {y} {} {} {} {}", v[0], v[1], v[2], v[3]))
        .collect();
    std::fs::write(dir.join(format!("c_{name}_points.txt")), lines.join("\n")).expect("запись");
}

/// Три случая пояснения при значении `mode` (ревью диффа посадки 2, ч. 8, решение 2):
/// точки руками (наш рендер; gs — выгрузка), запись `/CS0`, предупреждение — три закраски
/// вектором при любом значении.
fn zero_tint_cases(mode: OverprintZero, name: &str) {
    let input = zero_tint(ZERO_TINT, "1 0.5 0 0");
    let edited = edit(&input, &convert_mode(mode)).unwrap();
    let erase = mode != OverprintZero::Keep;
    let points = zero_tint_points(erase);
    dump_points(name, &input, &edited.bytes, &points);
    assert_points(&plates(&edited.bytes), 610, 270, &points);
    let record = cs0(&edited.bytes);
    if erase {
        assert!(is_process_devicen(&record, &["Cyan", "Magenta"]));
    } else {
        assert_eq!(record, Object::Name(ifpdf_model::Name::new("DeviceCMYK")));
    }
    let warning = edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_overprint_zero")
        .expect("предупреждение");
    assert!(
        warning
            .text
            .contains(": 3: vector 3, images with a possible zero 0, shadings 0, patterns 0;"),
        "{}",
        warning.text
    );
}

/// Жёлтый фон (процессная вне следа X, в следе Z), под `OP` изображение и осевой шейдинг
/// `[/X /Z]` (C = x, M = 0,5 · x, Y = z) с пустой Z (x = 1, z = 0): изображение — 10–40,
/// шейдинг — 60–90 по x, оба 10–40 по y. Во входе пустая Z стирает только свою пластину,
/// Yellow фона цел.
fn empty_ink_objects() -> Vec<u8> {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
         /ColorSpace 21 0 R",
        &[255, 0],
    );
    let shading = b"<</ShadingType 2 /ColorSpace 21 0 R /Coords [0 0 100 0] \
                    /Function [<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] /N 1>> \
                    <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1>>]>>";
    let page = Page::new(
        b"0 0 1 0 k 0 0 100 100 re f /OP gs q 30 0 0 30 10 10 cm /I Do Q \
          q 60 10 30 30 re W n /S sh Q",
        &format!("<</XObject <</I 30 0 R>> /Shading <</S 31 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page])
        .obj(30, &image)
        .obj(31, shading)
        .obj(21, b"[/DeviceN [/X /Z] /DeviceCMYK 22 0 R]")
        .obj(
            22,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.5 mul 3 -1 roll 0 }",
            ),
        )
        .bytes()
}

/// Изображение и шейдинг с пустой краской над процессным фоном при значении `mode`: точки
/// руками (C 255, M 128; Yellow — 0 у `erase`, иначе фон 255; вне объектов — фон), наш
/// рендер; gs — выгрузка. В счёте — изображение 1, шейдинг 1 при любом значении.
fn empty_ink_cases(mode: OverprintZero, name: &str) {
    let input = empty_ink_objects();
    let mut ticket = convert_xz();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = mode;
    }
    let edited = edit(&input, &ticket).unwrap();
    let yellow = if mode == OverprintZero::Erase { 0 } else { 255 };
    let points = vec![
        (25, 25, [255, 128, yellow, 0]),
        (75, 25, [255, 128, yellow, 0]),
        (50, 70, [0, 0, 255, 0]),
    ];
    dump_points(name, &input, &edited.bytes, &points);
    assert_points(&plates(&edited.bytes), 100, 100, &points);
    let warning = edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_overprint_zero")
        .expect("предупреждение");
    assert!(
        warning
            .text
            .contains(": 2: vector 0, images with a possible zero 1, shadings 1, patterns 0;"),
        "{}",
        warning.text
    );
}

/// `keep` — (А): нуль следа ничего не красит ни у вектора, ни у изображения и шейдинга.
#[test]
fn overprint_zero_keep() {
    zero_tint_cases(OverprintZero::Keep, "zero_keep");
    empty_ink_cases(OverprintZero::Keep, "empty_keep");
}

/// `erase` — (Б): нуль следа стирает канал у всех.
#[test]
fn overprint_zero_erase() {
    zero_tint_cases(OverprintZero::Erase, "zero_erase");
    empty_ink_cases(OverprintZero::Erase, "empty_erase");
}

/// `erase_vector` — (В): вектор — как `erase`, изображение и шейдинг — как `keep`.
#[test]
fn overprint_zero_erase_vector() {
    zero_tint_cases(OverprintZero::EraseVector, "zero_erase_vector");
    empty_ink_cases(OverprintZero::EraseVector, "empty_erase_vector");
}

/// Жёлтый фон; под `OP`+`OPM 1` (`opm1`, иначе `OP` без `/OPM`): вектор `/X` тоном `x`
/// (10–20), изображение `[/X /Z]`
/// отсчётом (`ix`, `iz`), осевой шейдинг `[/X /Z]` f ≡ (`sx`, `sz`), неокрашенный узор над X
/// (своя функция оттенка — своя единица) тоном `px`. X → C = x, M = 0,5 · x; Z → Y = z.
/// `xz` — есть ли пространство `[/X /Z]` (без него след X — C, M; с ним след по краске X —
/// C, M, Y: X тоном 1 даёт нуль следа в Y).
fn kinds(x: &str, image: [u8; 2], shading: [&str; 2], px: &str, xz: bool, opm1: bool) -> Vec<u8> {
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources <<>>",
        b"0 0 10 10 re f",
    );
    let space = if xz { "21 0 R" } else { "20 0 R" };
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace {space}"
        ),
        if xz { &image[..] } else { &image[..1] },
    );
    let f = |v: &str| format!("<</FunctionType 2 /Domain [0 1] /C0 [{v}] /C1 [{v}] /N 1>>");
    let functions = if xz {
        format!("[{} {}]", f(shading[0]), f(shading[1]))
    } else {
        f(shading[0])
    };
    let shading =
        format!("<</ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Function {functions}>>");
    let page = Page::new(
        format!(
            "0 0 1 0 k 0 0 100 100 re f /OP gs /X cs {x} scn 10 60 10 10 re f \
             q 30 0 0 30 10 10 cm /I Do Q q 60 10 30 30 re W n /S sh Q \
             /P cs {px} /T scn 60 60 30 30 re f"
        )
        .as_bytes(),
        &format!(
            "<</ColorSpace <</X 20 0 R {}/P [/Pattern [/Separation /X /DeviceCMYK 23 0 R]]>> \
             /XObject <</I 30 0 R>> /Shading <</S 31 0 R>> /Pattern <</T 41 0 R>> {}>>",
            if xz { "/XZ 21 0 R " } else { "" },
            if opm1 { OPM1 } else { OP }
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let function = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 1>>";
    let mut doc = Doc::new(vec![page]).obj(
        20,
        format!("[/Separation /X /DeviceCMYK {function}]").as_bytes(),
    );
    if xz {
        doc = doc.obj(21, b"[/DeviceN [/X /Z] /DeviceCMYK 22 0 R]").obj(
            22,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.5 mul 3 -1 roll 0 }",
            ),
        );
    }
    doc.obj(23, function.as_bytes())
        .obj(30, &image)
        .obj(31, shading.as_bytes())
        .obj(41, &cell)
        .bytes()
}

/// Тикет X и Z с нулём следа `mode`.
fn convert_xz_mode(mode: OverprintZero) -> Ticket {
    let mut ticket = convert_xz();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = mode;
    }
    ticket
}

const MODES: [OverprintZero; 3] = [
    OverprintZero::Keep,
    OverprintZero::Erase,
    OverprintZero::EraseVector,
];

/// Предупреждение по родам (ревью диффа посадки 2, ч. 8, решение 2): нуль следа у
/// вектора, изображения (пустая Z), шейдинга (пустая Z) и узора — по одной закраске при
/// любом значении, под `OPM 1` и без него. Узор под `OPM 1` — как без него (повторное ревью
/// диффа посадки 2, решение 2: `/OPM 1` к текущему пространству Pattern не применяется,
/// ISO 32000-2 §8.6.7): база — DeviceN следа при любом значении. Состав следа здесь не
/// проверяется (след по краске — `trace_by_ink_*`).
#[test]
fn overprint_zero_counts_by_kind() {
    let input = kinds("0", [255, 0], ["1", "0"], "0", true, true);
    // Без `/OPM 1` вектор и узор — DeviceN следа при любом значении: в счёте по роду.
    let other = kinds("0", [255, 0], ["1", "0"], "0", true, false);
    for mode in MODES {
        let edited = edit(&other, &convert_xz_mode(mode)).unwrap();
        let text = edited
            .applied
            .warnings
            .iter()
            .find(|w| w.code == "inks.convert_overprint_zero")
            .map(|w| w.text.clone())
            .unwrap_or_default();
        assert!(
            text.contains(": 4: vector 1, images with a possible zero 1, shadings 1, patterns 1;"),
            "{mode:?}: {text}"
        );
    }
    for mode in MODES {
        let edited = edit(&input, &convert_xz_mode(mode)).unwrap();
        let warning = edited
            .applied
            .warnings
            .iter()
            .find(|w| w.code == "inks.convert_overprint_zero")
            .expect("предупреждение");
        assert!(
            warning
                .text
                .contains(": 4: vector 1, images with a possible zero 1, shadings 1, patterns 1;"),
            "{mode:?}: {}",
            warning.text
        );
        let Object::Dict(page) = object(&edited.bytes, 3) else {
            panic!("страница");
        };
        let Some(Object::Dict(resources)) = page.get(b"Resources") else {
            panic!("ресурсы");
        };
        let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
            panic!("пространства");
        };
        let Some(Object::Array(items)) = deref(&edited.bytes, spaces.get(b"P")) else {
            panic!("/P");
        };
        let base = items.get(1).expect("база");
        let devicen = Object::Name(ifpdf_model::Name::new("DeviceN"));
        assert!(
            matches!(base, Object::Array(items) if items.first() == Some(&devicen)),
            "{mode:?}: {base:?}"
        );
    }
}

/// Страховка (ч. 8, решение 2): без нулей следа под наложением (только X, след C и M; все
/// значения не нулевые; под `OPM 1` и без него) выход побайтно один при любом значении,
/// предупреждения нет. Кроме изображения: Separation-изображение — Indexed с таблицей всех
/// тонов, запись тона 0 — нуль следа; возможный нулевой отсчёт — в счёте (повторное ревью
/// диффа посадки 2, М1; точность по отсчётам — строка очереди).
#[test]
fn overprint_zero_no_zeros_same_bytes() {
    for opm1 in [true, false] {
        let input = kinds("1", [255, 255], ["0.5", "0.5"], "1", false, opm1);
        let outputs: Vec<_> = MODES
            .iter()
            .map(|mode| edit(&input, &convert_xz_mode(*mode)).unwrap())
            .collect();
        for edited in &outputs {
            assert_eq!(only_images(edited), Some(1), "{opm1}");
            assert_ne!(edited.bytes, input);
        }
        assert!(outputs.windows(2).all(|w| w[0].bytes == w[1].bytes));
    }
}

/// След из всех четырёх (C1 = [0,8 0,1 0,4 0,2]): нуль под `OPM 1` — запись DeviceN всех
/// четырёх (DeviceCMYK при `/OPM 1` нуль не красит), окно случая 1 — бумага.
#[test]
fn zero_tint_full_trace() {
    let input = zero_tint(ZERO_TINT, "0.8 0.1 0.4 0.2");
    let edited = edit(&input, &convert_x()).unwrap();
    let out = plates(&edited.bytes);
    assert_eq!(cmyk(&out, 115, 135), [0, 0, 0, 0]);
    assert_eq!(cmyk(&out, 305, 135), [0, 0, 0, 0]);
    assert!(is_process_devicen(
        &cs0(&edited.bytes),
        &["Cyan", "Magenta", "Yellow", "Black"]
    ));
}

/// Без нулей следа под `OPM 1` выход прежний побайтно: тот же вход с наложением выключенным
/// (`/OP false` в отдельном объекте `ExtGState`) даёт те же объекты выхода, кроме этого
/// (он переносится как во входе); запись — `/DeviceCMYK`.
#[test]
fn zero_tint_no_zero_bytes_as_before() {
    let body = "/CS0 cs 1 scn 40 60 150 150 re f\n\
                q /GS0 gs /CS0 cs 0.5 scn 85 105 60 60 re f Q\n\
                q /GS0 gs /CS0 cs 1 scn 275 105 60 60 re f Q\n";
    let on = zero_tint(body, "1 0.5 0 0");
    let off = Doc::new(vec![
        Page::new(
            body.as_bytes(),
            "<</ColorSpace <</CS0 5 0 R>> /ExtGState <</GS0 6 0 R>>>>",
        )
        .extra(" /MediaBox [0 0 610 270]"),
    ])
    .obj(6, b"<</Type /ExtGState /OP false /op false /OPM 1>>")
    .obj(5, &object_bytes(&on, 5))
    .bytes();
    let (a, b) = (
        edit(&on, &convert_x()).unwrap(),
        edit(&off, &convert_x()).unwrap(),
    );
    let (mut ra, mut rb) = (raws(&a.bytes), raws(&b.bytes));
    assert!(ra.remove(&6) != rb.remove(&6));
    assert!(ra == rb, "объекты выхода, кроме ExtGState, различаются");
    assert_eq!(
        cs0(&a.bytes),
        Object::Name(ifpdf_model::Name::new("DeviceCMYK"))
    );
    assert!(!codes(&a.applied).contains(&"inks.convert_overprint_zero"));
}

/// Сырые байты объекта `number` входа.
fn object_bytes(bytes: &[u8], number: u32) -> Vec<u8> {
    raws(bytes).remove(&number).expect("объект")
}

fn convert_x() -> Ticket {
    convert_mode(OverprintZero::EraseVector)
}

/// X функцией типа 4 `fn` (`/ColorSpace` — `/X`), фон — Yellow, наложение `OP`+`OPM 1`.
fn calc_x(body: &str, program: &[u8]) -> Vec<u8> {
    let page = Page::new(
        format!("0 0 1 0 k 0 0 100 100 re f {body}").as_bytes(),
        &format!("<</ColorSpace <</X [/Separation /X /DeviceCMYK 33 0 R]>> {OPM1}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page])
        .obj(
            33,
            &stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                program,
            ),
        )
        .bytes()
}

/// След под `OPM 1` — по вычислению (ревью диффа посадки 2, ч. 6, решение 2): у функции
/// типа 4 разбор вида «неизвестно» по всем каналам, а X → (t, 0,5 t, 0, 0) — Y и K нулевые
/// тождественно. X тоном 1 под наложением — нулей следа (C, M) нет: запись DeviceCMYK,
/// жёлтый фон под X сохранён, как во входе с X.
#[test]
fn opm1_trace_by_evaluation() {
    let input = calc_x(
        "/OP gs /X cs 1 scn 10 10 30 30 re f",
        b"{ dup 0.5 mul 0 0 }",
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Yellow"), plate(&before, "Yellow"));
    assert_eq!(at(&after, "Cyan", 20, 20), 255);
    assert!(!codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
}

/// Канал, не застигнутый пробой (K = 1 только при 0,9700 < t < 0,9705 — уже шага сетки
/// 1/1024, ревью диффа посадки 2, ч. 7, решение 4), у записи со следом по вычислению:
/// значение вне следа потерялось бы — отказ, не тихая порча.
#[test]
fn opm1_value_outside_probed_trace_refused() {
    let input = calc_x(
        "/X cs 0.9702 scn 10 10 30 30 re f /OP gs 0 scn 50 50 20 20 re f",
        b"{ dup dup 0.9700 gt exch 0.9705 lt and { 1 } { 0 } ifelse 0 0 3 -1 roll }",
    );
    assert_eq!(
        refused(&input, &convert_mode(OverprintZero::EraseVector)),
        "inks.convert_unsupported"
    );
}

/// Выгрузка для сверки с gs (`method/gs_convert.py`, режим следа): вход, выход и каналы
/// следа (`c_<случай>_trace.txt`).
fn dump_trace(name: &str, input: &[u8], output: &[u8], trace: &[&str]) {
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    for (kind, bytes) in [("in", input), ("out", output)] {
        std::fs::write(dir.join(format!("c_{name}_{kind}.pdf")), bytes).expect("запись");
    }
    std::fs::write(dir.join(format!("c_{name}_trace.txt")), trace.join(" ")).expect("запись");
}

/// C, M, Y, K страницы 100 × 100 в точке (x, y) от левого нижнего угла.
fn cmyk100(plates: &[Vec<(String, Vec<u8>)>], x: usize, y: usize) -> [u8; 4] {
    ["Cyan", "Magenta", "Yellow", "Black"].map(|name| at(plates, name, x, y))
}

/// След — по краске (ревью диффа посадки 2, ч. 7, решение 1): X определён двумя
/// пространствами — `/CS0` (X → Magenta) и `/CS1` (X → Cyan). Нижний квадрат `/CS0` тоном 1,
/// верхний `/CS1` тоном 0 под `OP`+`OPM 1` на жёлтом фоне. Во входе оба красят пластину X:
/// верхний стирает нижний, Yellow не трогает. След X — Cyan и Magenta: верхний после
/// перевода стирает и Magenta нижнего (по своей записи — только Cyan), Yellow — как во входе.
/// Пространства — прямыми массивами ресурсов и косвенными объектами (ч. 8: косвенные в обзор
/// следов не попадали).
#[test]
fn trace_by_ink_two_alternates() {
    let fun = |c1: &str| {
        format!(
            "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [{c1}] /N 1>>]"
        )
    };
    for indirect in [false, true] {
        let spaces = if indirect {
            "/CS0 5 0 R /CS1 6 0 R".to_string()
        } else {
            format!("/CS0 {} /CS1 {}", fun("0 1 0 0"), fun("1 0 0 0"))
        };
        let page = Page::new(
            b"0 0 1 0 k 0 0 100 100 re f /CS0 cs 1 scn 10 10 50 50 re f \
              q /OP gs /CS1 cs 0 scn 30 30 50 50 re f Q",
            &format!("<</ColorSpace <<{spaces}>> {OPM1}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        let mut doc = Doc::new(vec![page]);
        if indirect {
            doc = doc
                .obj(5, fun("0 1 0 0").as_bytes())
                .obj(6, fun("1 0 0 0").as_bytes());
        }
        let input = doc.bytes();
        let edited = edit(&input, &convert_mode(OverprintZero::EraseVector)).unwrap();
        if !indirect {
            dump_trace(
                "ink_two_alternates",
                &input,
                &edited.bytes,
                &["Cyan", "Magenta"],
            );
        }
        let (before, after) = (plates(&input), plates(&edited.bytes));
        assert_eq!(cmyk100(&after, 40, 40), [0, 0, 0, 0], "верхний над нижним");
        assert_eq!(cmyk100(&after, 70, 70), [0, 0, 255, 0], "верхний над фоном");
        assert_eq!(cmyk100(&after, 20, 20), [0, 255, 0, 0], "нижний");
        assert_eq!(plate(&after, "Yellow"), plate(&before, "Yellow"));
        let Object::Dict(page) = object(&edited.bytes, 3) else {
            panic!("страница");
        };
        let Some(Object::Dict(resources)) = page.get(b"Resources") else {
            panic!("ресурсы");
        };
        let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
            panic!("пространства");
        };
        let cs1 = match spaces.get(b"CS1") {
            Some(Object::Ref(id)) => object(&edited.bytes, id.num),
            Some(other) => other.clone(),
            None => panic!("/CS1"),
        };
        assert!(
            is_process_devicen(&cs1, &["Cyan", "Magenta"]),
            "{indirect}: {cs1:?}"
        );
    }
}

/// Пластины следа выхода = входу через запасное (объект красит все каналы, нулём тоже),
/// прочие процессные = входу с X (наложение сохранено) — наш рендер, ±1.
fn trace_relation(input: &[u8], output: &[u8], trace: &[&str]) {
    let (out, with_x) = (plates(output), plates(input));
    let alternate = plates_device(input, &["X", "Z"]);
    for name in ["Cyan", "Magenta", "Yellow", "Black"] {
        let reference = if trace.contains(&name) {
            &alternate
        } else {
            &with_x
        };
        let (a, b) = (plate(&out, name), plate(reference, name));
        let worst = a.iter().zip(b).map(|(p, q)| p.abs_diff(*q)).max();
        // ±1 — округление M = 0,5 · 255 (таблица изображения против вычисления рендера).
        assert!(a.len() == b.len() && worst <= Some(1), "{name}: {worst:?}");
    }
}

/// Чёрный фон, нижний квадрат X тоном 1 (10–60, без наложения), под `OP` (без `/OPM`):
/// `under` — над нижним (30–50), `over` — над фоном вне следа (65–85). X → C = t,
/// M = 0,5 · t (объект 20); DeviceN `[/X /Z]` → (x, 0,5 · x, z, 0) функцией типа 4 (объект
/// 21, `/XZ`): след X и Z — Cyan, Magenta, Yellow (группа через общий DeviceN).
fn op_objects(under: &str, over: &str, resources: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(
        format!(
            "0 0 0 1 k 0 0 100 100 re f /X cs 1 scn 10 10 50 50 re f /OP gs \
             q 30 30 20 20 re W n {under} Q q 65 65 20 20 re W n {over} Q"
        )
        .as_bytes(),
        &format!("<</ColorSpace <</X 20 0 R /XZ 21 0 R>> {OP} {resources}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page])
        .obj(
            20,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [1 0.5 0 0] /N 1>>]",
        )
        .obj(21, b"[/DeviceN [/X /Z] /DeviceCMYK 22 0 R]")
        .obj(
            22,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.5 mul 3 -1 roll 0 }",
            ),
        );
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn convert_xz() -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: vec!["X".into(), "Z".into()],
            except: Vec::new(),
            ..Default::default()
        }),
        ..Ticket::default()
    }
}

/// X и Z, `erase` — весь след у изображений и шейдингов (ч. 7, решение 2; ч. 8, решение 2).
fn convert_xz_erase() -> Ticket {
    let mut ticket = convert_xz();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = OverprintZero::Erase;
    }
    ticket
}

/// Изображения под наложением при `erase` — весь след, нулём тоже (ревью диффа посадки 2,
/// ч. 7, решение 2; ч. 8 — значение параметра): изображение `[/X /Z]` с отсчётом (0, 0) над нижним квадратом X стирает
/// каналы следа (во входе стирает пластины X и Z; прежде — по ненулевым отсчётам — убиралось
/// как «без красящих каналов»); с отсчётом (255, 0) над чёрным фоном Black не трогает,
/// Yellow (канал Z) красит нулём. Выход против входа — наш рендер и gs.
#[test]
fn image_under_overprint_paints_trace() {
    let image = |x: u8| {
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace 21 0 R",
            &[x, 0],
        )
    };
    let input = op_objects(
        "30 0 0 30 25 25 cm /I0 Do",
        "30 0 0 30 60 60 cm /I1 Do",
        "/XObject <</I0 30 0 R /I1 31 0 R>>",
        &[(30, image(0)), (31, image(255))],
    );
    let edited = edit(&input, &convert_xz_erase()).unwrap();
    let trace = ["Cyan", "Magenta", "Yellow"];
    dump_trace("image_trace", &input, &edited.bytes, &trace);
    let out = plates(&edited.bytes);
    assert_eq!(cmyk100(&out, 40, 40), [0, 0, 0, 0], "стирает нижний");
    let over = cmyk100(&out, 75, 75);
    assert!(over[0] == 255 && matches!(over[1], 127 | 128) && over[2..] == [0, 255]);
    trace_relation(&input, &edited.bytes, &trace);
}

/// Шейдинги под наложением при `erase` — то же (решение 2): осевой шейдинг `[/X /Z]` с f ≡ (0, 0) над
/// нижним квадратом стирает каналы следа, с f ≡ (1, 0) над чёрным фоном Black не трогает
/// (прежде — по разбору g типа 4 «неизвестно» — DeviceCMYK, Black выбивался). Выход против
/// входа — наш рендер и gs.
#[test]
fn shading_under_overprint_paints_trace() {
    let shading = |x: &str| {
        format!(
            "<</ShadingType 2 /ColorSpace 21 0 R /Coords [0 0 100 0] /Extend [true true] \
             /Function [<</FunctionType 2 /Domain [0 1] /C0 [{x}] /C1 [{x}] /N 1>> \
             <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1>>]>>"
        )
        .into_bytes()
    };
    let input = op_objects(
        "/S0 sh",
        "/S1 sh",
        "/Shading <</S0 30 0 R /S1 31 0 R>>",
        &[(30, shading("0")), (31, shading("1"))],
    );
    let edited = edit(&input, &convert_xz_erase()).unwrap();
    let trace = ["Cyan", "Magenta", "Yellow"];
    dump_trace("shading_trace", &input, &edited.bytes, &trace);
    let out = plates(&edited.bytes);
    assert_eq!(cmyk100(&out, 40, 40), [0, 0, 0, 0], "стирает нижний");
    let over = cmyk100(&out, 75, 75);
    assert!(over[0] == 255 && matches!(over[1], 127 | 128) && over[2..] == [0, 255]);
    trace_relation(&input, &edited.bytes, &trace);
}

/// Неокрашенный узор над X под наложением без `/OPM 1` (ревью диффа посадки 2, ч. 7,
/// решение 3; прежде — отказ): `[/Pattern <DeviceN следа>]`, операнды `scn` — значения в
/// каналах следа (X 1 → Cyan 0,8, Yellow 0,4, Black 0,2). Наш рендер узоры `PaintType 2` не
/// рисует (ни во входе, ни в выходе) — выход против входа только у gs (режим следа
/// `gs_convert.py`: Magenta фона = входу с X, каналы следа = входу через запасное).
#[test]
fn uncolored_pattern_under_overprint_trace() {
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources <<>>",
        b"0 0 10 10 re f",
    );
    let page = Page::new(
        format!("{BACK}/OP gs /P cs 1 /T scn 10 10 30 30 re f").as_bytes(),
        &format!("<</ColorSpace <</P [/Pattern {X}]>> /Pattern <</T 41 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let input = Doc::new(vec![page]).obj(41, &cell).bytes();
    let edited = edit(&input, &convert()).unwrap();
    dump_trace(
        "pattern_trace",
        &input,
        &edited.bytes,
        &["Cyan", "Yellow", "Black"],
    );
    let Object::Dict(page) = object(&edited.bytes, 3) else {
        panic!("страница");
    };
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("ресурсы");
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("пространства");
    };
    match deref(&edited.bytes, spaces.get(b"P")) {
        Some(Object::Array(items)) => {
            assert_eq!(
                items.first(),
                Some(&Object::Name(ifpdf_model::Name::new("Pattern")))
            );
            assert!(is_process_devicen(
                items.get(1).expect("база"),
                &["Cyan", "Yellow", "Black"]
            ));
        }
        other => panic!("/P: {other:?}"),
    }
    let text = String::from_utf8_lossy(&edited.bytes).into_owned();
    assert!(text.contains("/P cs 0.8 0.4 0.2 /T scn"), "операнды");
}

/// Значение вне следа в отсчётах изображения (ревью диффа посадки 2, ч. 7, решение 4):
/// DeviceN `[/X /Z]` → (x, 0, z, k), k = 1 только при 0,9700 < x < 0,9705 (уже шага сетки
/// проб); изображение под наложением с `/Decode [0.9702 0.9702 0 1]` даёт K вне следа —
/// отказ с объектом, не тихая потеря канала.
#[test]
fn image_value_outside_trace_refused() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
         /ColorSpace [/DeviceN [/X /Z] /DeviceCMYK 33 0 R] /Decode [0.9702 0.9702 0 1]",
        &[255, 0],
    );
    let page = Page::new(
        format!("{BACK}/OP gs q 30 0 0 30 10 10 cm /I Do Q").as_bytes(),
        &format!("<</XObject <</I 30 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let input = Doc::new(vec![page])
        .obj(30, &image)
        .obj(
            33,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 1 index dup 0.9700 gt exch 0.9705 lt and { 1 } { 0 } ifelse 0 3 1 roll }",
            ),
        )
        .bytes();
    assert_eq!(refused(&input, &convert_xz()), "inks.convert_unsupported");
}

/// X функцией типа 4: (t, 0, 0, k), k = 1 только при 0,9725 < t < 0,9726 — между точками
/// сетки проб (995/1024 и 996/1024), но 248/255 и 0,97 + 0,01 · 257/1024 попадают.
const NARROW: &[u8] = b"{ dup dup 0.9725 gt exch 0.9726 lt and { 1 } { 0 } ifelse 0 0 3 -1 roll }";

/// Значение вне следа в таблице Indexed (решение 4): Indexed над X, запись 0 (t = 0) под
/// `OP`+`OPM 1` — нуль следа, база — DeviceN следа [Cyan]; запись 1 (байт F8, t = 248/255)
/// переводится с K = 1 вне следа — отказ, не тихая потеря.
#[test]
fn indexed_value_outside_trace_refused() {
    let page = Page::new(
        format!("{BACK}/OP gs /I cs 0 sc 10 10 30 30 re f").as_bytes(),
        &format!(
            "<</ColorSpace <</I [/Indexed [/Separation /X /DeviceCMYK 33 0 R] 1 <00F8>]>> \
             {OPM1}>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        NARROW,
    );
    let input = Doc::new(vec![page]).obj(33, &function).bytes();
    assert_eq!(refused(&input, &convert()), "inks.convert_unsupported");
}

/// Значение вне следа в функции шейдинга (решение 4): осевой шейдинг X под наложением,
/// f(t) = 0,97 + 0,01 · t; g ∘ f на сетке области шейдинга даёт K вне следа — отказ.
#[test]
fn shading_value_outside_trace_refused() {
    let page = Page::new(
        format!("{BACK}/OP gs /S sh").as_bytes(),
        &format!("<</Shading <</S 30 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let input = Doc::new(vec![page])
        .obj(
            30,
            b"<</ShadingType 2 /ColorSpace [/Separation /X /DeviceCMYK 33 0 R] \
              /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0.97] \
              /C1 [0.98] /N 1>>>>",
        )
        .obj(
            33,
            &stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                NARROW,
            ),
        )
        .bytes();
    assert_eq!(refused(&input, &convert()), "inks.convert_unsupported");
}

/// Страница 100 × 100: фон Cyan 60 %, квадрат и обводка X тоном 0,5 под `OP` без `/OPM`;
/// X → (0, t, 0, 0) функцией `tint` (объект 5). Проба `p1_f4_opm0_vec` повторного ревью
/// диффа посадки 2 (С1).
fn cyan_back(tint: &[u8]) -> Vec<u8> {
    let page = Page::new(
        b"0.6 0 0 0 k 0 0 100 100 re f /OP gs /CS0 cs 0.5 scn 25 25 50 50 re f \
          0.5 SCN /CS0 CS 4 w 10 90 m 90 90 l S",
        &format!("<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK 5 0 R]>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page]).obj(5, tint).bytes()
}

/// Вектор под `OP` без `/OPM 1` с функцией оттенка типов 4 и 0, след которой — только
/// Magenta (повторное ревью диффа посадки 2, С1, решение 1): маска — сетка проб, а не разбор
/// вида функции (тип 4 — «неизвестно», тип 0 — «не нуль» по всем четырём). Cyan фона под
/// объектом = входу с X (153), Magenta = входу через запасное — при всех трёх значениях;
/// наш рендер (gs — выгрузка `S143_DUMP`, `gs_convert.py`).
#[test]
fn opm0_trace_by_probes_type4_and_type0() {
    let type4 = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{0 exch 0 0}",
    );
    let type0 = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8",
        &[0, 0, 0, 0, 0, 255, 0, 0],
    );
    for (name, tint) in [("type4", type4), ("type0", type0)] {
        let input = cyan_back(&tint);
        assert_eq!(cmyk100(&plates(&input), 50, 50)[0], 153, "{name}: вход");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            if mode == OverprintZero::default() {
                dump_trace(&format!("opm0_{name}"), &input, &edited.bytes, &["Magenta"]);
            }
            trace_relation(&input, &edited.bytes, &["Magenta"]);
        }
    }
}

/// X → (0, t, 0, 0): Indexed `/I` над X (записи 0 и 1 — тон 0 и 1) и неокрашенный узор `/P`
/// над X; `/G1` — `OP` с `/OPM 1`.
fn opm1_wrapped(body: &str) -> Vec<u8> {
    let x = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 1 0 0] /N 1>>]";
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources <<>>",
        b"0 0 10 10 re f",
    );
    let page = Page::new(
        body.as_bytes(),
        &format!(
            "<</ColorSpace <</X {x} /I [/Indexed {x} 1 <00FF>] /P [/Pattern {x}]>> \
             /ExtGState <</G1 <</OP true /op true /OPM 1>>>> /Pattern <</T 41 0 R>>>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page]).obj(41, &cell).bytes()
}

/// Indexed (вектор) над X под `OP` с `/OPM 1` (повторное ревью диффа посадки 2, С2, решение
/// 2; пробы `p3_idxvec`, `p2_idxvec_opm1`): текущее пространство — Indexed, `/OPM 1` не
/// действует (ISO 32000-2 §8.6.7) — запись в DeviceN следа [Magenta] при любом значении
/// параметра. Запись 1 над Cyan 60 %: Cyan = входу с X (153). Запись 0 над левой половиной
/// (X 100 % под `OPM 1`) и правой (Cyan 60 %): Magenta слева стирается, Cyan справа цел.
/// Наш рендер (gs — выгрузка `S143_DUMP`, `gs_convert.py`).
#[test]
fn indexed_opm1_trace_any_mode() {
    let cases = [
        (
            "idx_opm1_one",
            "0.6 0 0 0 k 0 0 100 100 re f /G1 gs /I cs 1 sc 25 25 50 50 re f",
        ),
        (
            "idx_opm1_zero",
            "/G1 gs /X cs 1 scn 0 0 50 100 re f 0.6 0 0 0 k 50 0 50 100 re f \
             /I cs 0 sc 25 25 50 50 re f",
        ),
    ];
    for (name, body) in cases {
        let input = opm1_wrapped(body);
        let before = plates(&input);
        assert_eq!(cmyk100(&before, 60, 50)[0], 153, "{name}: вход");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            if mode == OverprintZero::default() {
                dump_trace(name, &input, &edited.bytes, &["Magenta"]);
            }
            trace_relation(&input, &edited.bytes, &["Magenta"]);
        }
    }
}

/// Неокрашенный узор над X под `OP` с `/OPM 1` (С2, решение 2; проба `p3_tile`): база — DeviceN
/// следа [Magenta] при любом значении параметра, операнды — значение в канале следа. Наш
/// рендер узоры `PaintType 2` не рисует — выход против входа у gs (выгрузка `S143_DUMP`,
/// `gs_convert.py`: Cyan фона = входу с X, Magenta = входу через запасное).
#[test]
fn uncolored_pattern_opm1_trace_any_mode() {
    let input = opm1_wrapped("0.6 0 0 0 k 0 0 100 100 re f /G1 gs /P cs 1 /T scn 25 25 50 50 re f");
    for mode in MODES {
        let edited = edit(&input, &convert_mode(mode)).unwrap();
        if mode == OverprintZero::default() {
            dump_trace("pattern_opm1", &input, &edited.bytes, &["Magenta"]);
        }
        let Object::Dict(page) = object(&edited.bytes, 3) else {
            panic!("страница");
        };
        let Some(Object::Dict(resources)) = page.get(b"Resources") else {
            panic!("ресурсы");
        };
        let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
            panic!("пространства");
        };
        let Some(Object::Array(items)) = deref(&edited.bytes, spaces.get(b"P")) else {
            panic!("/P");
        };
        assert!(
            is_process_devicen(items.get(1).expect("база"), &["Magenta"]),
            "{mode:?}: {items:?}"
        );
        let text = String::from_utf8_lossy(&edited.bytes).into_owned();
        assert!(text.contains("/P cs 1 /T scn"), "{mode:?}: операнды");
    }
}

/// X → (0, t, 0, 0) (`/CS0`); `/G1` — `OP`, с `/OPM 1` при `opm1`; `/St` — трафарет 1 × 1
/// (`/ImageMask true`), `/F3` — шрифт Type 3 с глифом `a` на `d1` (квадрат во всё поле;
/// цвет — текущий цвет заливки, ISO 32000-2 §9.6.4).
fn stencil_doc(body: &str, opm1: bool) -> Vec<u8> {
    let opm = if opm1 { " /OPM 1" } else { "" };
    let page = Page::new(
        body.as_bytes(),
        &format!(
            "<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>> /ExtGState <</G1 <</OP true /op true{opm}>>>> \
             /XObject <</St 50 0 R>> /Font <</F3 51 0 R>>>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page])
        .obj(
            50,
            &stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 \
                 /ImageMask true /Decode [1 0]",
                &[0xFF],
            ),
        )
        .obj(
            51,
            b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
              /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a 52 0 R>> \
              /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 \
              /Widths [1000] /Resources <<>>>>",
        )
        .obj(
            52,
            &stream("", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
        )
        .bytes()
}

const STENCIL: &str = "q 50 0 0 50 25 25 cm /St Do Q";
const GLYPH: &str = "BT /F3 50 Tf 25 25 Td (a) Tj ET";
const INLINE: &str =
    "q 50 0 0 50 25 25 cm BI /W 1 /H 1 /BPC 1 /IM true /D [1 0] /F /AHx ID FF> EI Q";

/// Трафарет (XObject и `BI /IM true`) и глиф Type 3 на `d1` цветом X под наложением (повторное ревью диффа посадки 2,
/// С3, решение 3; пробы `p1_f2_opm0_stencil`, `p2_stencil_opm1`) — как контур: (а) тоном 0,5
/// под `OP` без `/OPM` над Cyan 60 % — Cyan = входу с X (153), Magenta = входу через
/// запасное при всех значениях; (б) тоном 0 под `OP` с `/OPM 1` над X 100 % (левая
/// половина): `erase` и `erase_vector` стирают Magenta (как вход через запасное), `keep` — нет
/// (прежнее X 100 % слева, 255); нуль — в счёте предупреждения родом «вектор» (у глифа — показ
/// и контур глифа, две закраски). Наш рендер
/// (gs — выгрузка `S143_DUMP`, `gs_convert.py`).
#[test]
fn stencil_and_type3_d1_under_overprint() {
    for (name, paint) in [("stencil", STENCIL), ("inline", INLINE), ("glyph", GLYPH)] {
        let input = stencil_doc(
            &format!("0.6 0 0 0 k 0 0 100 100 re f /G1 gs /CS0 cs 0.5 scn {paint}"),
            false,
        );
        assert_eq!(cmyk100(&plates(&input), 50, 50)[0], 153, "{name}: вход");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            if mode == OverprintZero::default() {
                dump_trace(&format!("{name}_opm0"), &input, &edited.bytes, &["Magenta"]);
            }
            trace_relation(&input, &edited.bytes, &["Magenta"]);
        }
        let input = stencil_doc(
            &format!(
                "/G1 gs /CS0 cs 1 scn 0 0 50 100 re f 0.6 0 0 0 k 50 0 50 100 re f \
                 /CS0 cs 0 scn {paint}"
            ),
            true,
        );
        let before = plates(&input);
        assert_eq!(at(&before, "X", 35, 50), 0, "{name}: вход стирает X");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            let warning = edited
                .applied
                .warnings
                .iter()
                .find(|w| w.code == "inks.convert_overprint_zero")
                .map(|w| w.text.clone())
                .unwrap_or_default();
            // Глиф `d1` — две закраски: показ (`Tj`) и контур глифа.
            let count = if name == "glyph" {
                ": 2: vector 2,"
            } else {
                ": 1: vector 1,"
            };
            assert!(warning.contains(count), "{name} {mode:?}: {warning}");
            if mode == OverprintZero::Keep {
                let after = plates(&edited.bytes);
                assert_eq!(
                    at(&after, "Magenta", 35, 50),
                    at(&before, "X", 10, 50),
                    "{name}: keep"
                );
                assert_eq!(
                    plate(&after, "Cyan"),
                    plate(&before, "Cyan"),
                    "{name}: keep"
                );
            } else {
                if mode == OverprintZero::default() {
                    dump_trace(&format!("{name}_opm1"), &input, &edited.bytes, &["Magenta"]);
                }
                trace_relation(&input, &edited.bytes, &["Magenta"]);
            }
        }
    }
}

/// Наложение ссылкой на логическое значение (`/OP 30 0 R`, ISO 32000-2 §7.3.10: любой объект
/// может быть косвенным; ревью диффа посадки 2, ч. 11, решение 1 — значение читается):
/// вектор, шейдинг и изображение X под `OP` ссылкой на `true` — как под прямым: Cyan фона =
/// входу с X, Magenta = входу через запасное, при всех значениях параметра. Ссылкой на `false`
/// наложения нет: во входе X выбивает Cyan, выход на всех пластинах = входу через запасное,
/// прохода наложения нет (переписи нет). Объект, который не читается, — ошибка битого входа.
#[test]
fn indirect_overprint_flag() {
    let f4 = "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]";
    for (name, paint) in [
        ("vector", "/CS0 cs 0.5 scn 25 25 50 50 re f"),
        ("shading", "q 25 25 50 50 re W n /Sh sh Q"),
        ("image", "q 50 0 0 50 25 25 cm /Im Do Q"),
    ] {
        let input = |flag: &[u8]| {
            let page = Page::new(
                format!("0.6 0 0 0 k 0 0 100 100 re f /G1 gs {paint}").as_bytes(),
                "<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK 5 0 R]>> \
                  /ExtGState <</G1 <</OP 30 0 R /op 30 0 R>>>> \
                  /Shading <</Sh <</ShadingType 2 /ColorSpace [/Separation /X /DeviceCMYK 5 0 R] \
                  /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0.5] \
                  /C1 [0.5] /N 1>>>>>> /XObject <</Im 31 0 R>>>>",
            )
            .extra(" /MediaBox [0 0 100 100]");
            Doc::new(vec![page])
                .obj(5, &stream(f4, b"{0 exch 0 0}"))
                .obj(30, flag)
                .obj(
                    31,
                    &stream(
                        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                         /ColorSpace [/Separation /X /DeviceCMYK 5 0 R]",
                        &[128],
                    ),
                )
                .bytes()
        };
        for (flag, cyan, trace) in [
            (&b"true"[..], 153, &["Magenta"][..]),
            (b"false", 0, &["Cyan", "Magenta", "Yellow", "Black"]),
        ] {
            let input = input(flag);
            let what = format!("{name}, {}", String::from_utf8_lossy(flag));
            assert_eq!(cmyk100(&plates(&input), 50, 50)[0], cyan, "{what}: вход");
            let planned = ifpdf_inks::plan(&open(&input), &convert()).unwrap();
            assert_eq!(planned.overprint_census().is_some(), cyan != 0, "{what}");
            for mode in MODES {
                let edited = edit(&input, &convert_mode(mode)).unwrap();
                trace_relation(&input, &edited.bytes, trace);
            }
        }
        assert_eq!(
            refused(&input(b"tr ue"), &convert()),
            "pdf.malformed",
            "{name}"
        );
    }
}

/// `/OPM` ссылкой (ревью диффа посадки 2, ч. 11, решение 1): значение читается — ссылка на 1
/// прохода наложения не включает (`/OPM 1` без `OP`), на 0 — включает (перепись есть), как
/// прямое значение.
#[test]
fn indirect_overprint_mode() {
    let input = |opm: &str, value: &[u8]| {
        let page = Page::new(
            b"/G1 gs /CS0 cs 0.5 scn 25 25 50 50 re f",
            &format!("<</ColorSpace <</CS0 {X}>> /ExtGState <</G1 <</OPM {opm}>>>>>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page]).obj(30, value).bytes()
    };
    for (value, census) in [(&b"1"[..], false), (b"0", true)] {
        let census_of = |bytes: &[u8]| {
            ifpdf_inks::plan(&open(bytes), &convert())
                .unwrap()
                .overprint_census()
                .is_some()
        };
        let what = String::from_utf8_lossy(value);
        assert_eq!(census_of(&input(&what, b"null")), census, "прямое {what}");
        assert_eq!(census_of(&input("30 0 R", value)), census, "ссылкой {what}");
    }
}

/// Ошибка обзора следов — ошибка операции (повторное ревью диффа посадки 2, М3): X с негодной
/// функцией оттенка (`min`, ISO 32000-1 §7.10.5 — нет такого оператора) в объекте 40, который
/// страница не использует, при наложении в документе — тот же отказ с тем же объектом, что
/// и у страницы, рисующей им (прежде обзор молча пропускал, следы выходили неполными).
#[test]
fn survey_error_is_operation_error() {
    let broken = "[/Separation /X /DeviceCMYK 41 0 R]";
    let doc = |space: &str| {
        let page = Page::new(
            b"/OP gs /CS0 cs 1 scn 10 10 30 30 re f",
            &format!("<</ColorSpace <</CS0 {space}>> {OP}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page])
            .obj(40, broken.as_bytes())
            .obj(
                41,
                &stream(
                    "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ min 0 0 0 }",
                ),
            )
            .bytes()
    };
    let used = doc("40 0 R");
    let orphan = doc(X);
    let code = refused(&used, &convert());
    assert_eq!(refused(&orphan, &convert()), code);
    let object = |bytes: &[u8]| {
        ifpdf_inks::plan(&open(bytes), &convert())
            .unwrap_err()
            .object
            .map(|id| id.num)
    };
    assert_eq!(object(&orphan), object(&used));
}

/// Повторное ревью диффа посадки 2, решение 6 второй половины (проба `q7b` ревьюера): место
/// `Do` в глифе Type 3 без своих `/Resources` (у шрифта их нет — имя ищется в ресурсах
/// страницы, ISO 32000-2 §9.6.4) рисует на стр. 1 изображение X тоном 0 (`/Decode [0 0]`:
/// любой отсчёт — 0), на стр. 2 —
/// DeviceCMYK K 100 %; `sh` в форме-глифе — так же с шейдингом. Под наложением изображение
/// X не красит ничего, но место убирать нельзя: на стр. 2 оно рисует другое. Выход — отказ
/// `inks.convert_context` либо Cyan, Magenta, Yellow, Black обеих страниц = входу с X.
#[test]
fn removal_site_draws_other_object() {
    let cases: [(&str, &str, &[u8], &[u8]); 2] = [
        (
            "XObject",
            "q 100 0 0 100 0 0 cm /Im0 Do Q",
            b"<</Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 \
             /Decode [0 0] /ColorSpace [/Separation /X /DeviceCMYK 20 0 R] /Length 1>>\nstream\n\x00\nendstream",
            b"<</Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace /DeviceCMYK /Length 4>>\nstream\n\x00\x00\x00\xff\nendstream",
        ),
        (
            "Shading",
            "/Im0 sh",
            b"<</ShadingType 2 /ColorSpace [/Separation /X /DeviceCMYK 20 0 R] \
             /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] \
             /N 1>>>>",
            b"<</ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function \
             <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] /C1 [0 0 0 1] /N 1>>>>",
        ),
    ];
    for (category, call, first, second) in cases {
        let page = |object: u32| {
            Page::new(
                b"0.6 0 0 0 k 0 0 100 100 re f /G gs BT /T 1 Tf 0 0 Td (a) Tj ET",
                &format!(
                    "<</ExtGState <</G <</OP true /op true>>>> /Font <</T 50 0 R>> \
                     /{category} <</Im0 {object} 0 R>>>>"
                ),
            )
            .extra(" /MediaBox [0 0 100 100]")
        };
        let input = Doc::new(vec![page(10), page(11)])
            .obj(
                50,
                b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] \
                  /FontMatrix [1 0 0 1 0 0] /CharProcs <</a 51 0 R>> \
                  /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 \
                  /LastChar 97 /Widths [100]>>",
            )
            .obj(51, &stream("", format!("100 0 d0 {call}").as_bytes()))
            .obj(
                20,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
            )
            .obj(10, first)
            .obj(11, second)
            .bytes();
        let with_x = plates(&input);
        assert_eq!(cmyk100(&with_x, 50, 50), [153, 0, 0, 0], "{category}: вход");
        assert_eq!(
            cmyk100(&with_x[1..], 50, 50),
            [0, 0, 0, 255],
            "{category}: вход"
        );
        for mode in MODES {
            match edit(&input, &convert_mode(mode)) {
                Ok(edited) => {
                    let out = plates(&edited.bytes);
                    for page in 0..2 {
                        for name in ["Cyan", "Magenta", "Yellow", "Black"] {
                            let (a, b) = (plate(&out[page..], name), plate(&with_x[page..], name));
                            let worst = a.iter().zip(b).map(|(p, q)| p.abs_diff(*q)).max();
                            assert!(
                                worst <= Some(1),
                                "{category}, {mode:?}, стр. {}, {name}: {worst:?}",
                                page + 1
                            );
                        }
                    }
                }
                Err(error) => assert_eq!(error.code, "inks.convert_context", "{category}"),
            }
        }
    }
}

/// Умолчание `convert.overprint_zero` — `keep` (решение Ильи 2026-12-03: нулевой тон под
/// наложением ничего не рисует; основание — журнал продукта): тикет без поля
/// читается как `keep`, и правка без поля даёт те же байты, что с `keep`, а не с
/// `erase_vector` (на этом входе они различаются).
#[test]
fn overprint_zero_default_keep() {
    let parsed: Ticket = serde_json::from_str(r#"{"convert": {"inks": ["X"]}}"#).expect("тикет");
    assert_eq!(
        parsed.convert.map(|c| c.overprint_zero),
        Some(OverprintZero::Keep)
    );
    let input = zero_tint(ZERO_TINT, "1 0.5 0 0");
    let bytes = |ticket: &Ticket| edit(&input, ticket).unwrap().bytes;
    let plain = bytes(&convert());
    assert_eq!(plain, bytes(&convert_mode(OverprintZero::Keep)));
    assert_ne!(plain, bytes(&convert_mode(OverprintZero::EraseVector)));
}
