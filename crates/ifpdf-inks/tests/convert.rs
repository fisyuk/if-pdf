//! Замена плашки процессом, вектор (бриф S1-43, Р9, Р11, Р12; В1–В4, В9, В11; ответ Ильи
//! (Б)). Отношение — выход на обычном устройстве = вход на устройстве без краски
//! (`unavailable`, Р10); под `OP`+`OPM 1` — двойник с `k` (наложение сохраняется).
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, OverprintZero, Ticket};
use support::*;

const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]";
const Y: &str = "[/Separation /Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.3 0.9 0] /N 1>>]";
const GS: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";

fn page(body: &str, resources: &str) -> Page {
    Page::new(format!("{BACK}{body}").as_bytes(), resources).extra(" /MediaBox [0 0 100 100]")
}

fn b1(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}/X cs 0.5 scn 10 10 30 30 re f /X CS 1 SCN 4 w 60 15 m 90 15 l S /X cs 60 60 30 30 re f \
             BT /F 12 Tf 0 Tr 5 80 Td (a) Tj 1 Tr (b) Tj 2 Tr (c) Tj ET"
        ),
        &format!(
            "<</ColorSpace <</X {X}>> {GS} /Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>"
        ),
    )
}

fn b1_twin(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}0.4 0 0.2 0.1 k 10 10 30 30 re f 0.8 0 0.4 0.2 K 4 w 60 15 m 90 15 l S 0.8 0 0.4 0.2 k 60 60 30 30 re f \
             BT /F 12 Tf 0 Tr 5 80 Td (a) Tj 1 Tr (b) Tj 2 Tr (c) Tj ET"
        ),
        &format!("<<{GS} /Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>"),
    )
}

fn b2() -> Page {
    page(
        "/La cs 1 scn 5 5 25 25 re f /Rg cs 0.5 scn 35 5 25 25 re f /Gy cs 1 scn 65 5 25 25 re f",
        "<</ColorSpace <</La [/Separation /X [/Lab <</WhitePoint [0.9505 1 1.089]>>] \
         <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 -30] /N 1>>] \
         /Rg [/Separation /X /DeviceRGB <</FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.2 0.6 0.4] /N 1>>] \
         /Gy [/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1>>]>>>>",
    )
}

fn b3() -> Page {
    page(
        "/D cs 0.5 0.7 scn 10 10 30 30 re f /C cs 0.6 0.3 scn 60 60 30 30 re f",
        "<</ColorSpace <</D [/DeviceN [/X /Y] /DeviceCMYK 100 0 R] \
         /C [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R]>>>>",
    )
}

fn b4(other: bool) -> Page {
    let p = if other {
        "/P cs 0.5 0.7 scn 65 5 25 25 re f "
    } else {
        ""
    };
    let q = if other {
        format!(
            "/P [/DeviceN [/X /Y] /DeviceCMYK 100 0 R <</Subtype /NChannel /Colorants <</X {X} /Y {Y}>>>>]"
        )
    } else {
        String::new()
    };
    page(
        &format!("/N cs 0.5 0.3 scn 5 5 25 25 re f /M cs 0.5 0.3 scn 35 5 25 25 re f {p}"),
        &format!(
            "<</ColorSpace <</N [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R \
             <</Subtype /NChannel /Colorants <</X {X}>>>>] \
             /M [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R <</Subtype /NChannel>>] {q}>> {GS}>>"
        ),
    )
}

fn doc(pages: Vec<Page>) -> Vec<u8> {
    Doc::new(pages)
        .obj(
            100,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul exch 0.2 mul 3 -1 roll dup 0.3 mul exch 0.9 mul 3 -1 roll }",
            ),
        )
        .obj(
            101,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul 3 -1 roll add 1 2 copy gt { exch } if pop exch 0 exch dup 0.4 mul exch 0.2 mul }",
            ),
        )
        .bytes()
}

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

fn ink_names(bytes: &[u8]) -> Vec<String> {
    let doc = open(bytes);
    ifpdf_info::inks_with(&doc, &ifpdf_info::Limits::default(), None)
        .unwrap()
        .inks
        .into_iter()
        .map(|ink| ink.name)
        .collect()
}

/// Выгрузка для сверки с gs (`method/gs_convert.py`): `S143_DUMP=<папка>` — файлы
/// `c_<случай>_<in|out|twin>.pdf`.
fn dump(name: &str, files: &[(&str, &[u8])]) {
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    for (kind, bytes) in files {
        let path = std::path::Path::new(&dir).join(format!("c_{name}_{kind}.pdf"));
        std::fs::write(path, bytes).expect("запись");
    }
}

/// В1 без наложения: выход = вход на устройстве без X — побайтно (вектор), начальный
/// цвет после `cs` — тон 1; X в выходе нет.
#[test]
fn b1_equals_unavailable() {
    let input = doc(vec![b1(false)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b1", &[("in", &input), ("out", &edited.bytes)]);
    let twin = doc(vec![b1_twin(false)]);
    dump(
        "b1t",
        &[("in", &input), ("out", &edited.bytes), ("twin", &twin)],
    );
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X"]));
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    assert!(
        codes(&edited.applied).is_empty(),
        "{:?}",
        edited.applied.warnings
    );
}

/// В1 под `OP`+`OPM 1` (ответ (Б)): нули процессных не трогаются — выход = двойник с `k`.
#[test]
fn b1_overprint_keeps_zeros() {
    let input = doc(vec![b1(true)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    let twin = doc(vec![b1_twin(true)]);
    dump(
        "b1op",
        &[("in", &input), ("out", &edited.bytes), ("twin", &twin)],
    );
    assert_eq!(plates(&edited.bytes), plates(&twin));
}

/// В2: запасные Lab, DeviceRGB, DeviceGray — само запасное, `inks.convert_not_cmyk` с
/// числом определений.
#[test]
fn b2_alternates_not_cmyk() {
    let input = doc(vec![b2()]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b2", &[("in", &input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X"]));
    let warning = edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_not_cmyk")
        .expect("convert_not_cmyk");
    assert!(warning.text.ends_with(": 3"), "{}", warning.text);
}

/// В3: DeviceN `[/X /Y]` — целиком, `inks.convert_devicen` называет Y.
#[test]
fn b3_devicen_whole() {
    let input = doc(vec![b3()]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b3", &[("in", &input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X", "Y"]));
    let warning = edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_devicen")
        .expect("convert_devicen");
    assert!(warning.text.contains('Y'), "{}", warning.text);
}

/// NChannel `[/X /Cyan]` под `OP`+`OPM 1` и двойник: X 1 → (0,8 0 0,4 0,2), Cyan 0,2 →
/// C = 1 − 0,8·0,8 = 0,84 (Р9); Magenta фона не трогается (ответ (Б)).
fn b4_op(twin: bool) -> Page {
    let body = if twin {
        "/OP gs 0.84 0 0.4 0.2 k 5 60 25 25 re f"
    } else {
        "/OP gs /N cs 1 0.2 scn 5 60 25 25 re f"
    };
    page(
        body,
        &format!(
            "<</ColorSpace <</N [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R \
             <</Subtype /NChannel /Colorants <</X {X}>>>>]>> {GS}>>"
        ),
    )
}

/// В4: NChannel `[/X /Cyan]` — по компонентам (Р9), без записи X — целиком
/// (`inks.convert_nchannel`); под наложением — двойник с `k`; с другой плашкой —
/// `inks.convert_unsupported`, документ прежний.
#[test]
fn b4_nchannel() {
    let input = doc(vec![b4(false)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b4", &[("in", &input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X"]));
    assert!(codes(&edited.applied).contains(&"inks.convert_nchannel"));
    let input = doc(vec![b4_op(false)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates(&doc(vec![b4_op(true)])));
    let input = doc(vec![b4(true)]);
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
}

/// Форма без `cs`, цвет от вызывающего (Р12, В9): один вызывающий с X — переписана по
/// интерпретатору; два с разными пространствами — `inks.convert_context`.
#[test]
fn b9_inherited_color() {
    let form = |number: u32| {
        (
            number,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                b"0.5 scn 20 20 20 20 re f",
            ),
        )
    };
    let one = Doc::new(vec![page(
        "/X cs /F Do",
        &format!("<</ColorSpace <</X {X}>> /XObject <</F 30 0 R>>>>"),
    )])
    .obj(form(30).0, &form(30).1)
    .bytes();
    let edited = edit(&one, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&one, &["X"]));
    let two = Doc::new(vec![page(
        "q /X cs /F Do Q q /G cs /F Do Q",
        &format!("<</ColorSpace <</X {X} /G /DeviceGray>> /XObject <</F 30 0 R>>>>"),
    )])
    .obj(form(30).0, &form(30).1)
    .bytes();
    assert_eq!(refused(&two, &convert(&["X"])), "inks.convert_context");
}

/// Бомба (ревью безопасности шага 2.3): 10⁵ разных `scn` при дорогой функции замены —
/// оценка работы (`Function::cost`: операторы типа 4, в том числе в неисполняемой ветви)
/// списывается из одного бюджета `function_ops` правки; сверх — `pdf.limit`, документ
/// прежний, за ограниченное время (исполняются дешёвые вычисления).
#[test]
fn bomb_function_work_is_limited() {
    let mut body = String::from("/X cs");
    for i in 0..100_000u32 {
        body.push_str(&format!(" {} scn", f64::from(i) / 100_000.0));
    }
    let mut program = String::from("{ 0 1 eq {");
    for _ in 0..50_000 {
        program.push_str(" 1 pop");
    }
    program.push_str(" } if dup dup dup }");
    let input = Doc::new(vec![page(
        &body,
        "<</ColorSpace <</X [/Separation /X /DeviceCMYK 100 0 R]>>>>",
    )])
    .obj(
        100,
        &stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            program.as_bytes(),
        ),
    )
    .bytes();
    let start = std::time::Instant::now();
    assert_eq!(refused(&input, &convert(&["X"])), "pdf.limit");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

type Plates = Vec<Vec<(String, Vec<u8>)>>;

/// Пластины равны с допуском `tol` уровней (класс «±1» Р13: квантование таблицы).
fn assert_close(got: &Plates, want: &Plates, tol: u8) {
    assert_eq!(got.len(), want.len(), "число страниц");
    for (page, (a, b)) in got.iter().zip(want).enumerate() {
        let names = |p: &Vec<(String, Vec<u8>)>| p.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
        assert_eq!(names(a), names(b), "пластины стр. {}", page + 1);
        for ((name, x), (_, y)) in a.iter().zip(b) {
            let worst = x
                .iter()
                .zip(y)
                .map(|(p, q)| p.abs_diff(*q))
                .max()
                .unwrap_or(0);
            assert!(worst <= tol, "стр. {} {name}: разница {worst}", page + 1);
        }
    }
}

/// Выход = вход на устройстве без X побайтно, X нет в `inks`.
fn same_as_unavailable(name: &str, input: &[u8]) -> Vec<u8> {
    let edited = edit(input, &convert(&["X"])).unwrap();
    dump(name, &[("in", input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(input, &["X"]));
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    edited.bytes
}

/// Встроенное изображение 2 × 2 (`/AHx`): `/CS` и прочие ключи словаря `BI`.
fn inline(cs: &str, extra: &str, data: &str) -> String {
    format!("q 40 0 0 40 30 30 cm BI /W 2 /H 2 /CS {cs} {extra} /F /AHx ID {data}> EI Q")
}

/// В6: `/CS` — ресурс X с запасным DeviceCMYK → Indexed в `BI` (`/D` свёрнут), ±1;
/// ресурс Indexed над X → `BI` без правки; запасное Lab и ресурс DeviceN — отказ.
#[test]
fn b6_inline_images() {
    let lab = "[/Separation /X [/Lab <</WhitePoint [0.9505 1 1.089]>>] \
               <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 -30] /N 1>>]";
    let res = format!(
        "<</ColorSpace <</S {X} /I [/Indexed {X} 1 <00FF>] /L {lab} \
         /D [/DeviceN [/X /Y] /DeviceCMYK 100 0 R]>>>>"
    );
    for (k, body) in [
        inline("/S", "/BPC 8", "0040A0FF"),
        inline("/S", "/BPC 1 /D [1 0]", "40C0"),
        inline("/S", "/BPC 4 /Decode [0.2 0.9]", "1F00E700"),
    ]
    .iter()
    .enumerate()
    {
        let input = doc(vec![page(body, &res)]);
        let edited = edit(&input, &convert(&["X"])).unwrap();
        dump(
            &format!("b6_{k}"),
            &[("in", &input), ("out", &edited.bytes)],
        );
        assert_close(&plates(&edited.bytes), &plates_device(&input, &["X"]), 1);
        assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    }
    let input = doc(vec![page(&inline("/I", "/BPC 8", "0001FF00"), &res)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b6_i", &[("in", &input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X"]));
    for (cs, extra, data) in [
        ("/L", "/BPC 8", "0040A0FF"),
        ("/D", "/BPC 8", "0040A0FF0040A0FF"),
    ] {
        let input = doc(vec![page(&inline(cs, extra, data), &res)]);
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_unsupported",
            "{cs}"
        );
    }
}

/// С2 (Р12): форма с прямыми `/Resources /ColorSpace` с X — запись формы `/DeviceCMYK`,
/// операнды потока переведены (словарь, правленный в транзакции, не затёрт записью
/// потока).
#[test]
fn c2_form_with_direct_resources() {
    let input = Doc::new(vec![page("/F Do", "<</XObject <</F 30 0 R>>>>")])
        .obj(
            30,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Resources <</ColorSpace <</CS0 {X}>>>>"
                ),
                b"/CS0 cs 0.5 scn 20 20 40 40 re f",
            ),
        )
        .bytes();
    let output = same_as_unavailable("c2", &input);
    let doc = open(&output);
    let page = doc.page(1).unwrap().unwrap();
    let form = page
        .resources()
        .category(ifpdf_model::Category::XObject)
        .unwrap()
        .value
        .unwrap()
        .lookup(b"F")
        .unwrap()
        .value
        .unwrap();
    let dict = form.dict().unwrap();
    let Some(ifpdf_model::Object::Dict(resources)) = dict.get(b"Resources") else {
        panic!("/Resources");
    };
    let Some(ifpdf_model::Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("/ColorSpace");
    };
    assert_eq!(
        spaces.get(b"CS0"),
        Some(&ifpdf_model::Object::Name(ifpdf_model::Name::new(
            "DeviceCMYK"
        )))
    );
}

/// В8: узор неокрашенный с базой X (после `cs` Pattern начальный цвет не вставляется,
/// `scn` с именем узора переводится) и окрашенный с X внутри ячейки.
#[test]
fn b8_patterns() {
    let cell = |paint: u8, body: &[u8], res: &str| {
        stream(
            &format!(
                "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 10 10] \
                 /XStep 10 /YStep 10 /Resources {res}"
            ),
            body,
        )
    };
    let uncolored = Doc::new(vec![page(
        "/P cs 0.5 /T scn 10 10 80 80 re f",
        &format!("<</ColorSpace <</P [/Pattern {X}]>> /Pattern <</T 30 0 R>>>>"),
    )])
    .obj(30, &cell(2, b"0 0 5 5 re f", "<<>>"))
    .bytes();
    same_as_unavailable("b8u", &uncolored);
    let colored = Doc::new(vec![page(
        "/Pattern cs /T scn 10 10 80 80 re f",
        "<</Pattern <</T 30 0 R>>>>",
    )])
    .obj(
        30,
        &cell(
            1,
            b"/CS0 cs 0.7 scn 0 0 5 5 re f",
            &format!("<</ColorSpace <</CS0 {X}>>>>"),
        ),
    )
    .bytes();
    same_as_unavailable("b8c", &colored);
}

/// В10: скрытое содержимое (`/OC` выключен) и непечатная аннотация с X — переведены тем
/// же проходом: X нет ни в `inks`, ни в объектах выхода.
#[test]
fn b10_hidden_and_annotation() {
    let page = Page::new(
        format!("{BACK}/OC /oc1 BDC /CS0 cs 1 scn 10 10 20 20 re f EMC").as_bytes(),
        &format!("<</ColorSpace <</CS0 {X}>> /Properties <</oc1 30 0 R>>>>"),
    )
    .extra(
        " /MediaBox [0 0 100 100] /Annots [<</Type /Annot /Subtype /Square /Rect [50 50 90 90] \
         /F 0 /AP <</N 31 0 R>>>>]",
    );
    let input = Doc::new(vec![page])
        .catalog(" /OCProperties <</OCGs [30 0 R] /D <</OFF [30 0 R]>>>>")
        .obj(30, b"<</Type /OCG /Name (hidden)>>")
        .obj(
            31,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 40 40] \
                     /Resources <</ColorSpace <</CS0 {X}>>>>"
                ),
                b"/CS0 cs 0.5 scn 0 0 40 40 re f",
            ),
        )
        .bytes();
    assert!(find(&input, b"X", &[]).hits > 0);
    let output = same_as_unavailable("b10", &input);
    assert_eq!(find(&output, b"X", &[]).hits, 0, "X в объектах выхода");
}

/// В12: X в изолированной группе прозрачности (CMYK и RGB) под `ca 0.5` — выход = эталон.
#[test]
fn b12_transparency_groups() {
    let group = |cs: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Group <</S /Transparency /I true /CS /{cs}>> \
                 /Resources <</ColorSpace <</CS0 {X}>>>>"
            ),
            b"/CS0 cs 1 scn 10 10 50 50 re f 0.4 scn 30 30 50 50 re f",
        )
    };
    for cs in ["DeviceCMYK", "DeviceRGB"] {
        let input = Doc::new(vec![page(
            "/H gs /F Do",
            "<</ExtGState <</H <</ca 0.5>>>> /XObject <</F 30 0 R>>>>",
        )])
        .obj(30, &group(cs))
        .bytes();
        same_as_unavailable(&format!("b12_{cs}"), &input);
    }
}

/// В13: X внутри группы мягкой маски яркости (ревьюер М8) — выходной цвет = эталону.
#[test]
fn b13_luminosity_mask() {
    let input = Doc::new(vec![page(
        "/M gs 0 0 1 0 k 0 0 100 100 re f",
        "<</ExtGState <</M <</SMask <</S /Luminosity /G 30 0 R>>>>>>>>",
    )])
    .obj(
        30,
        &stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Group <</S /Transparency /CS /DeviceCMYK>> \
                 /Resources <</ColorSpace <</CS0 {X}>>>>"
            ),
            b"/CS0 cs 0.6 scn 10 10 60 60 re f",
        ),
    )
    .bytes();
    same_as_unavailable("b13", &input);
}

/// В14: `/DefaultCMYK` с X — отказ, документ прежний.
#[test]
fn b14_default_space() {
    let input = doc(vec![page(
        "0.5 0 0 0 k 10 10 30 30 re f",
        "<</ColorSpace <</DefaultCMYK [/DeviceN [/X /Cyan /Magenta /Yellow] /DeviceCMYK 101 0 R]>>>>",
    )]);
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
}

/// Ревью диффа посадки 2, А-С1 (проба ra1): две формы с цветом от вызывающего, X и Y —
/// кеш значений по устойчивому номеру перевода, а не по адресу временного: цвет одной
/// формы не попадает в другую.
#[test]
fn ra1_cache_by_stable_key() {
    let form = |number: u32| {
        (
            number,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                b"0.5 scn 20 20 20 20 re f",
            ),
        )
    };
    let input = Doc::new(vec![page(
        "q /X cs /F1 Do Q q 1 0 0 1 40 40 cm /Y cs /F2 Do Q",
        &format!("<</ColorSpace <</X {X} /Y {Y}>> /XObject <</F1 30 0 R /F2 31 0 R>>>>"),
    )])
    .obj(form(30).0, &form(30).1)
    .obj(form(31).0, &form(31).1)
    .bytes();
    let edited = edit(&input, &convert(&["X", "Y"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X", "Y"]));
}

/// Ревью диффа посадки 2, А-С2 (проба ra2): `BI` в форме и в глифе Type 3 без
/// `/Resources`, имя `/CS` — из ресурсов вызывающего. Переводимое пространство у
/// вызывающего — `inks.convert_context` (данные `BI` по унаследованному имени не
/// переводятся, запись вызывающего не должна переводиться без них); непереводимое —
/// перевод прочего идёт, выход = эталону.
#[test]
fn ra2_inline_name_from_caller() {
    let bi = "q 40 0 0 40 30 30 cm BI /W 2 /H 2 /CS /CS0 /BPC 8 /F /AHx ID 00FF80C0> EI Q";
    let form = |cs0: &str| {
        Doc::new(vec![page(
            "/X cs 1 scn 0 0 10 10 re f /F Do",
            &format!("<</ColorSpace <</X {X} /CS0 {cs0}>> /XObject <</F 30 0 R>>>>"),
        )])
        .obj(
            30,
            &stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                bi.as_bytes(),
            ),
        )
        .bytes()
    };
    assert_eq!(refused(&form(X), &convert(&["X"])), "inks.convert_context");
    same_as_unavailable("ra2_gray", &form("/DeviceGray"));
}

/// А-С2, то же в глифе Type 3 без `/Resources`.
#[test]
fn ra2_glyph_inline_name_from_caller() {
    let glyph = Doc::new(vec![page(
        "BT /T3 50 Tf 10 10 Td (a) Tj ET",
        &format!("<</ColorSpace <</CS0 {X}>> /Font <</T3 125 0 R>>>>"),
    )])
    .obj(
        125,
        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
          /CharProcs <</a 126 0 R>> /Encoding <</Type /Encoding /Differences [97 /a]>> \
          /FirstChar 97 /LastChar 97 /Widths [10]>>",
    )
    .obj(
        126,
        &stream(
            "",
            b"10 0 0 0 10 10 d1 q 10 0 0 10 0 0 cm BI /W 2 /H 2 /CS /CS0 /BPC 8 /F /AHx ID 00FF80C0> EI Q",
        ),
    )
    .bytes();
    assert_eq!(refused(&glyph, &convert(&["X"])), "inks.convert_context");
}

const Z: &str = "[/Separation /Z /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>]";

/// Ревью диффа посадки 2, А-С3 (проба ra3): общая часть `/Contents` двух страниц, `/CS0`
/// — X на одной и Z на другой: место, которое одна страница правит, а другая нет, —
/// `inks.convert_context` (Р12); правят по-разному — тоже; при одном X у обеих — перевод,
/// выход = эталону.
#[test]
fn ra3_shared_contents_edit_and_keep() {
    let shared = |cs0: &str| {
        let p1 = page(
            "/CS0 cs 0.5 scn 10 10 30 30 re f",
            &format!("<</ColorSpace <</CS0 {X}>>>>"),
        );
        Doc::new(vec![p1.clone(), p1])
            .obj(
                5,
                format!(
                    "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] \
                     /Resources <</ColorSpace <</CS0 {cs0}>>>> /Contents 4 0 R>>"
                )
                .as_bytes(),
            )
            .bytes()
    };
    assert_eq!(
        refused(&shared(Z), &convert(&["X"])),
        "inks.convert_context"
    );
    // Обе страницы правят место, но по-разному (X и Y) — тоже конфликт.
    assert_eq!(
        refused(&shared(Y), &convert(&["X", "Y"])),
        "inks.convert_context"
    );
    same_as_unavailable("ra3_same", &shared(X));
}

/// Ревью диффа посадки 2, А-М2: `g`, `rg`, `k` ставят пространство Device* — следующий `sc`
/// не X (правки нет); `Q` возвращает пространство до `q` — `sc` после `q /X cs Q` тоже
/// не X. Выход = эталону `unavailable`.
#[test]
fn space_reset_by_device_and_q() {
    let res = format!("<</ColorSpace <</X {X}>>>>");
    for body in [
        "/X cs 0.5 scn 10 10 20 20 re f 0.5 g 0.3 sc 40 10 20 20 re f",
        "/X cs 0.5 scn 10 10 20 20 re f 0 0 1 rg 0.2 0.4 0.6 sc 40 10 20 20 re f",
        "/X cs 0.5 scn 10 10 20 20 re f 0 0 0 1 k 0.3 0.2 0.1 0 sc 40 10 20 20 re f",
        "/X CS 0.5 SCN 4 w 5 5 m 90 5 l S 0.5 G 0.3 SC 5 50 m 90 50 l S",
        "/X CS 0.5 SCN 4 w 5 5 m 90 5 l S 0 0 0 1 K 0.3 0.2 0.1 0 SC 5 50 m 90 50 l S",
        "0.5 g q /X cs 0.7 scn 10 10 20 20 re f Q 0.3 sc 40 10 20 20 re f",
        "0.5 G 4 w q /X CS 0.7 SCN 5 5 m 90 5 l S Q 0.3 SC 5 50 m 90 50 l S",
    ] {
        let input = doc(vec![page(body, &res)]);
        same_as_unavailable("space_reset", &input);
    }
}

/// Ревью диффа посадки 2, А-М1 (проба ra6): вид аннотации (`/AP`) начинается с DeviceGray,
/// как часть `/Contents` (бриф Р12): `0.5 sc` в нём — серый, правки нет; непечатная и
/// печатная аннотация с X на странице — перевод, выход = эталону, данные вида без X —
/// байт в байт. X в своих ресурсах вида — переводится. Вид, который ещё и XObject
/// ресурсов (`Do`) с цветом от вызывающего, — `inks.convert_context`.
#[test]
fn ra6_appearance_starts_gray() {
    let res = format!("<</ColorSpace <</X {X}>> /XObject <</Fm 31 0 R>>>>");
    let annots = |flags: u8, views: &str| {
        format!(
            " /MediaBox [0 0 100 100] /Annots [<</Type /Annot /Subtype /Square \
             /Rect [50 50 90 90] /F {flags} /AP <</N {views}>>>>]"
        )
    };
    let gray = b"0.5 sc 0 0 40 40 re f";
    let form = |data: &[u8], res: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources {res}"),
            data,
        )
    };
    for (flags, views) in [
        (0, "31 0 R"),
        (4, "31 0 R"),
        (4, "<</On 31 0 R /Off 32 0 R>>"),
    ] {
        let p = Page::new(
            format!("{BACK}/X cs 1 scn 10 10 30 30 re f").as_bytes(),
            &format!("<</ColorSpace <</X {X}>>>>"),
        )
        .extra(&annots(flags, views));
        let input = Doc::new(vec![p])
            .obj(31, &form(gray, "<<>>"))
            .obj(
                32,
                &form(
                    b"/X cs 0.7 scn 0 0 20 20 re f 0.3 sc 20 20 20 20 re f",
                    &format!("<</ColorSpace <</X {X}>>>>"),
                ),
            )
            .bytes();
        let output = same_as_unavailable("ra6", &input);
        let data = |bytes: &[u8]| match open(bytes).get(ifpdf_model::ObjId::new(31, 0)) {
            Ok(Some(parsed)) => match &parsed.body {
                ifpdf_model::Body::Stream(s) => s.data.as_ref().to_vec(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        assert_eq!(data(&output), data(&input), "{flags} {views}");
    }
    // Печатный вид проходит и интерпретатор (там начало DeviceGray — другое пространство,
    // отказ и без проверки вида); непечатный — только через `Do`: отказ — проверка вида.
    for flags in [0, 4] {
        let p = Page::new(format!("{BACK}/X cs 0.5 scn /Fm Do").as_bytes(), &res)
            .extra(&annots(flags, "31 0 R"));
        let input = Doc::new(vec![p]).obj(31, &form(gray, "<<>>")).bytes();
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_context",
            "{flags}"
        );
    }
}

/// Ревью диффа посадки 2, А-М5: шрифт Type 3 прямым словарём в `/Font` — глифы (`d0`) с
/// X: по имени из своих `/Resources` шрифта (прямых) и цветом от вызывающего (`sc` без
/// `cs`). Перевод, выход = эталону, X в `inks` нет. Тот же шрифт косвенным объектом —
/// тот же итог. У страницы `/CS0` — другая краска (Y): имя глифа — из ресурсов шрифта.
#[test]
fn type3_direct_font_dict() {
    let font = format!(
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
         /CharProcs <</a 126 0 R /b 127 0 R>> /Encoding <</Type /Encoding /Differences \
         [97 /a /b]>> /FirstChar 97 /LastChar 98 /Widths [10 10] \
         /Resources <</ColorSpace <</CS0 {X}>>>>>>"
    );
    let build = |direct: bool| {
        let fonts = if direct {
            format!("<</T3 {font}>>")
        } else {
            "<</T3 125 0 R>>".to_string()
        };
        Doc::new(vec![page(
            "/X cs 0.6 scn BT /T3 30 Tf 10 10 Td (ab) Tj ET",
            &format!("<</ColorSpace <</X {X} /CS0 {Y}>> /Font {fonts}>>"),
        )])
        .obj(125, font.as_bytes())
        .obj(126, &stream("", b"10 0 d0 /CS0 cs 0.8 scn 0 0 8 8 re f"))
        .obj(127, &stream("", b"10 0 d0 0.4 sc 0 0 8 8 re f"))
        .bytes()
    };
    for direct in [false, true] {
        same_as_unavailable("type3", &build(direct));
    }
}

/// Ревью диффа посадки 2, ч. 5, причина К-1 (самовыбивка плашки), ч. 6, решение 2 («след
/// плашки»): X тоном 1 (квадрат 10–45), поверх X тоном 0 (20–35) под `OP`+`OPM 1`, фон —
/// Magenta. Вход с X: пластина X в окне выбита, процессные C, Y, K — 0, Magenta — фон.
/// Выход: X тоном 0 красит свой след (C, Y, K: C1 = [0,8 0 0,4 0,2]) нулём — окно на
/// процессных такое же, как во входе с X; Magenta (не след) — фон. Прежнее правило (двойник
/// с `k`: нули не красят, в окне — перевод тона 1) — строка отката ч6-6.
fn hidden_backdrop() -> Vec<u8> {
    let body = "/OP gs /X cs 1 scn 10 10 35 35 re f 0 scn 20 20 15 15 re f";
    Doc::new(vec![page(
        body,
        &format!("<</ColorSpace <</X {X}>> {GS}>>"),
    )])
    .bytes()
}

#[test]
fn opm1_zero_conversion_hides_backdrop() {
    let mut erase_vector = convert(&["X"]);
    if let Some(convert) = erase_vector.convert.as_mut() {
        convert.overprint_zero = OverprintZero::EraseVector;
    }
    let input = hidden_backdrop();
    let edited = edit(&input, &erase_vector).unwrap();
    dump("hidden", &[("in", &input), ("out", &edited.bytes)]);
    let (out, with_x) = (plates(&edited.bytes), plates(&input));
    let at = |p: &[Vec<(String, Vec<u8>)>], name: &str, x: usize, y: usize| {
        plate_of(p, name)[(99 - y) * 100 + x]
    };
    for name in ["Cyan", "Magenta", "Yellow", "Black"] {
        for (x, y) in [(21, 21), (27, 27), (34, 34)] {
            assert_eq!(
                at(&out, name, x, y),
                at(&with_x, name, x, y),
                "{name} ({x}, {y})"
            );
        }
    }
    // Кольцо — перевод тона 1 при `/OPM 1`: 255 · (0,8, 0,4, 0,2) = 204, 102, 51; Magenta — фон.
    let ring: Vec<u8> = ["Cyan", "Magenta", "Yellow", "Black"]
        .iter()
        .map(|name| at(&out, name, 12, 12))
        .collect();
    assert_eq!(ring, [204, 255, 102, 51]);
}

/// Пластина `name` первой страницы.
fn plate_of<'p>(plates: &'p [Vec<(String, Vec<u8>)>], name: &str) -> &'p [u8] {
    plates[0]
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, p)| p.as_slice())
        .expect("пластина")
}

/// Ревью диффа посадки 2, ч. 6, решение 1 (причина К-2): DeviceN `[/X /Yellow]` (квадрат
/// 10–40) и NChannel `[/X /Yellow]` (квадрат 60–90) значением (0,5, 0) под `OP`+`OPM 1`
/// поверх жёлтой заливки. Вход красит названную процессную Yellow явно, нулём: и при
/// доступной X, и через запасное (OPM — только для DeviceCMYK, ISO 32000-1 §8.6.7).
/// Выход — DeviceN следа [Cyan Yellow]: C = 0,8 · 0,5 = 0,4, Y = 0 красится.
fn named_process() -> Vec<u8> {
    let colorant = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                    /C1 [0.8 0 0 0] /N 1>>]";
    Doc::new(vec![
        Page::new(
            b"0 0 1 0 k 0 0 100 100 re f /OP gs /N cs 0.5 0 scn 10 10 30 30 re f \
              /M cs 0.5 0 scn 60 60 30 30 re f",
            &format!(
                "<</ColorSpace <</N [/DeviceN [/X /Yellow] /DeviceCMYK 102 0 R] \
                 /M [/DeviceN [/X /Yellow] /DeviceCMYK 102 0 R <</Subtype /NChannel \
                 /Colorants <</X {colorant}>>>>]>> {GS}>>"
            ),
        )
        .extra(" /MediaBox [0 0 100 100]"),
    ])
    .obj(
        102,
        &stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0.8 mul 0 3 -1 roll 0 }",
        ),
    )
    .bytes()
}

/// Названная процессная красится явно, нулём тоже, при любом значении `overprint_zero`
/// (ревью диффа посадки 2, ч. 8, решение 2: параметр — только о следе плашки).
#[test]
fn opm1_named_process_painted() {
    let input = named_process();
    for mode in [
        OverprintZero::EraseVector,
        OverprintZero::Keep,
        OverprintZero::Erase,
    ] {
        let mut ticket = convert(&["X"]);
        if let Some(convert) = ticket.convert.as_mut() {
            convert.overprint_zero = mode;
        }
        let edited = edit(&input, &ticket).unwrap();
        if mode == OverprintZero::EraseVector {
            dump("named", &[("in", &input), ("out", &edited.bytes)]);
        }
        let out = plates(&edited.bytes);
        let with_x = plates(&input);
        let without_x = plates_device(&input, &["X"]);
        // Названная процессная: выход = вход в обоих вариантах.
        assert_eq!(plate_of(&out, "Yellow"), plate_of(&with_x, "Yellow"));
        assert_eq!(plate_of(&out, "Yellow"), plate_of(&without_x, "Yellow"));
        // Все процессные — как через запасное (фон — только Yellow, канал следа).
        for name in ["Cyan", "Magenta", "Yellow", "Black"] {
            assert_eq!(
                plate_of(&out, name),
                plate_of(&without_x, name),
                "{mode:?} {name}"
            );
        }
        // Руками: C = 255 · 0,4 = 102, Y = 0 в квадратах; Y = 255 вне.
        for (x, y) in [(25, 25), (75, 75)] {
            let at = |name: &str| plate_of(&out, name)[(99 - y) * 100 + x];
            assert_eq!((at("Cyan"), at("Yellow")), (102, 0), "({x}, {y})");
        }
        assert_eq!(plate_of(&out, "Yellow")[(99 - 50) * 100 + 50], 255);
        assert!(codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
    }
}

/// Ревью диффа посадки 2, ч. 5, причина Б3 (боевые 82–91): Indexed над X с запасным Lab →
/// Indexed над Lab (новый Lab с `/Range [-128 127 -128 127]`), таблица — байты (ISO
/// 32000-1 §8.6.6.3), запись — ближайший байт round(255·(v − min)/(max − min)) значения
/// функции оттенка. Выход = двойнику с такой таблицей; разница двойника с эталоном (Lab
/// без квантования) — свойство формата.
fn indexed_lab(twin: bool) -> Vec<u8> {
    let (c0, c1) = ([97.3f32, 0.3, -0.4], [3.1f32, 10.7, -20.3]);
    let lab = "[/Lab <</WhitePoint [0.9505 1 1.089]>>]";
    let space = if twin {
        let lab = "[/Lab <</WhitePoint [0.9505 1 1.089] /Range [-128 127 -128 127]>>]";
        let mut table = String::new();
        for i in 0..256u16 {
            let t = f32::from(i) / 255.0;
            for k in 0..3 {
                let v = c0[k] + t * (c1[k] - c0[k]);
                let (lo, hi) = if k == 0 {
                    (0.0, 100.0)
                } else {
                    (-128.0, 127.0)
                };
                let byte = ((v - lo) / (hi - lo) * 255.0).round() as u8;
                table.push_str(&format!("{byte:02X}"));
            }
        }
        format!("[/Indexed {lab} 255 <{table}>]")
    } else {
        let table: String = (0..256u16).map(|i| format!("{i:02X}")).collect();
        format!(
            "[/Indexed [/Separation /X {lab} <</FunctionType 2 /Domain [0 1] /C0 [97.3 0.3 -0.4] \
             /C1 [3.1 10.7 -20.3] /N 1>>] 255 <{table}>]"
        )
    };
    let data: Vec<u8> = (0..=255u8).collect();
    Doc::new(vec![page(
        "q 96 0 0 96 2 2 cm /Im Do Q",
        "<</XObject <</Im 103 0 R>>>>",
    )])
    .obj(
        103,
        &stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 16 /Height 16 /BitsPerComponent 8 \
                 /ColorSpace {space}"
            ),
            &data,
        ),
    )
    .bytes()
}

#[test]
fn indexed_lab_table_nearest_byte() {
    let input = indexed_lab(false);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    let twin = indexed_lab(true);
    dump(
        "indexed_lab",
        &[("in", &input), ("out", &edited.bytes), ("twin", &twin)],
    );
    assert_eq!(plates(&edited.bytes), plates(&twin));
}

/// Повторное ревью диффа посадки 2, В-Ж3 (а) (пробы `q5` ревьюера): операнды `sc`/`scn`
/// переводимого пространства — числа по числу его входов, у узора — и имя (ISO 32000-2
/// §8.6.8, табл. 73). Лишнее число, строка, нет операндов, одно число у DeviceN двух
/// красок, имя у Separation, узор без имени — отказ `inks.malformed`, документ прежний;
/// то же место в форме с цветом от вызывающего — тоже. Годные операнды — перевод, выход =
/// входу без X.
#[test]
fn malformed_operands_refused() {
    let dn = "[/DeviceN [/X /Cyan] /DeviceCMYK 21 0 R]";
    let pattern = format!("[/Pattern {X}]");
    let input = |space: &str, ops: &str| {
        Doc::new(vec![page(
            &format!("/S cs 0.2 scn {ops} 10 10 50 50 re f"),
            &format!("<</ColorSpace <</S {space}>>>>"),
        )])
        .obj(
            21,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch 0 0 }",
            ),
        )
        .bytes()
    };
    for (space, ops) in [
        (X, "0.5 0.3 scn"),
        (X, "(a) scn"),
        (X, "scn"),
        (X, "0.5 /P scn"),
        (dn, "0.5 scn"),
        (&pattern, "0.5 scn"),
    ] {
        assert_eq!(
            refused(&input(space, ops), &convert(&["X"])),
            "inks.malformed",
            "{space} {ops}"
        );
    }
    let good = input(X, "0.5 scn");
    let edited = edit(&good, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&good, &["X"]));
    let inherited = |ops: &str| {
        Doc::new(vec![page(
            "/X cs /F Do",
            &format!("<</ColorSpace <</X {X}>> /XObject <</F 30 0 R>>>>"),
        )])
        .obj(
            30,
            &stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                format!("{ops} 20 20 20 20 re f").as_bytes(),
            ),
        )
        .bytes()
    };
    assert_eq!(
        refused(&inherited("0.5 0.3 scn"), &convert(&["X"])),
        "inks.malformed"
    );
    let good = inherited("0.5 scn");
    let edited = edit(&good, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&good, &["X"]));
}

/// Повторное ревью диффа посадки 2, В-М1 (пробы `q1b` ревьюера): форма с цветом от
/// вызывающего на двух страницах, у каждой своё прямое `/CS0`. Одинаковые определения X в
/// разных словарях ресурсов — перевод, выход = входу без X; разные определения X (бриф,
/// строка 235: переводы разные) — `inks.convert_context`.
#[test]
fn inherited_same_direct_definitions() {
    let two = |second: &str| {
        let page = |cs0: &str| {
            page(
                "/CS0 cs 1 scn /F Do",
                &format!("<</ColorSpace <</CS0 {cs0}>> /XObject <</F 30 0 R>>>>"),
            )
        };
        Doc::new(vec![page(X), page(second)])
            .obj(
                30,
                &stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                    b"0.5 scn 20 20 50 50 re f",
                ),
            )
            .bytes()
    };
    let same = two(X);
    let edited = edit(&same, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&same, &["X"]));
    let other = X.replace("/C1 [0.8 0 0.4 0.2]", "/C1 [0 0.8 0.4 0.2]");
    assert_ne!(other, X);
    assert_eq!(
        refused(&two(&other), &convert(&["X"])),
        "inks.convert_context"
    );
}
