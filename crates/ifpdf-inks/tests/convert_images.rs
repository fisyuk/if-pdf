//! Замена плашки процессом: изображения и Indexed (бриф S1-43, Р13, В5; ответ Ильи (Б),
//! решения координатора 2026-12-02). Отношение без наложения — выход = вход на устройстве
//! без краски (`unavailable`), класс ±1 (квантование таблицы и отсчётов); под наложением
//! — каналы, не равные нулю тождественно, = эталону, прочие — страница без изображения.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, Ticket};
use ifpdf_model::Object;
use support::*;

const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]";
const GS: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";
type Plates = Vec<Vec<(String, Vec<u8>)>>;
/// Прочие объекты документа: номер и тело.
type Objects = Vec<(u32, Vec<u8>)>;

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

fn close(got: &Plates, want: &Plates, tol: u8) {
    assert_eq!(got.len(), want.len());
    for (a, b) in got.iter().zip(want) {
        assert_eq!(
            a.iter().map(|p| &p.0).collect::<Vec<_>>(),
            b.iter().map(|p| &p.0).collect::<Vec<_>>()
        );
        for ((name, x), (_, y)) in a.iter().zip(b) {
            let worst = x
                .iter()
                .zip(y)
                .map(|(p, q)| p.abs_diff(*q))
                .max()
                .unwrap_or(0);
            assert!(worst <= tol, "{name}: разница {worst}");
        }
    }
}

fn ink_names(bytes: &[u8]) -> Vec<String> {
    ifpdf_info::inks_with(&open(bytes), &ifpdf_info::Limits::default(), None)
        .unwrap()
        .inks
        .into_iter()
        .map(|ink| ink.name)
        .collect()
}

/// Страница с изображением `/Im` (объект 30) и прочими объектами; `op` — под наложением.
fn page_doc(op: bool, image: &[u8], extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    doc_with(op, "/Im Do", image, extra)
}

fn doc_with(op: bool, draw: &str, image: &[u8], extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let gs = if op { "/OP gs " } else { "" };
    let page = Page::new(
        format!("{BACK}{gs}q 80 0 0 40 10 30 cm {draw} Q").as_bytes(),
        &format!("<</XObject <</Im 30 0 R>> {GS}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]).obj(30, image);
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn image(cs: &str, extra: &str, data: &[u8]) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Image /Height 1 /ColorSpace {cs} {extra}"),
        data,
    )
}

/// Выгрузка для сверки с gs (`method/gs_convert.py`): `S143_DUMP=<папка>` — пары
/// `c_<вид><номер>_<in|out>.pdf`.
fn dump(kind: &str, input: &[u8], output: &[u8]) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    for (side, bytes) in [("in", input), ("out", output)] {
        let path = std::path::Path::new(&dir).join(format!("c_{kind}{n}_{side}.pdf"));
        std::fs::write(path, bytes).expect("запись");
    }
}

/// Выход = эталон `unavailable` (±1), X нет в `inks`; вернуть выход.
fn like_unavailable(input: &[u8], unavailable: &[&str]) -> Vec<u8> {
    let edited = edit(input, &convert(&["X"])).unwrap();
    dump("img", input, &edited.bytes);
    close(
        &plates(&edited.bytes),
        &plates_device(input, unavailable),
        1,
    );
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    edited.bytes
}

/// В5: Separation 8 и 1 бит, `/Decode [1 0]`, `/SMask`, `/SMask` с `/Matte` (Indexed,
/// `/Matte′` — индекс), Indexed над X, запасное Lab — ±1; данные потока — байт в байт.
#[test]
fn b5_separation_images() {
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[255, 128, 64, 255],
    );
    let matte = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [0.25]",
        &[255, 128, 64, 255],
    );
    let lab = "[/Separation /X [/Lab <</WhitePoint [0.9505 1 1.089] /Range [-90 90 -90 90]>>] \
               <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 100 -30] /N 1>>]";
    let cases: Vec<(String, Objects)> = vec![
        ("/Width 4 /BitsPerComponent 8".into(), vec![]),
        ("/Width 4 /BitsPerComponent 8 /Decode [1 0]".into(), vec![]),
        ("/Width 8 /BitsPerComponent 1 /Decode [1 0]".into(), vec![]),
        (
            "/Width 4 /BitsPerComponent 8 /SMask 31 0 R".into(),
            vec![(31, smask)],
        ),
        (
            "/Width 4 /BitsPerComponent 8 /Decode [0.2 1] /SMask 31 0 R".into(),
            vec![(31, matte)],
        ),
    ];
    for (extra, objects) in cases.iter().filter(|(e, _)| !e.contains("Decode [0.2 1]")) {
        let input = page_doc(false, &image(X, extra, &[0, 85, 170, 255]), objects);
        let output = like_unavailable(&input, &["X"]);
        // Данные потока байт в байт (Р13): сырые байты объекта кончаются теми же отсчётами.
        let tail = |bytes: &[u8]| {
            raws(bytes)
                .get(&30)
                .is_some_and(|raw| raw.windows(4).any(|w| w == [0, 0x55, 0xaa, 0xff]))
        };
        assert!(tail(&input) && tail(&output), "{extra}");
    }
    // `/SMask` с `/Matte` — отказ (решение координатора по шагу 2.4, п. 4: gs(выход) с
    // `/Matte′` — индексом не равен gs(двойника в DeviceCMYK); `measurements.md` «Шаг 2.5»).
    let (extra, objects) = &cases[4];
    assert!(extra.contains("Decode [0.2 1]"));
    let input = page_doc(false, &image(X, extra, &[0, 85, 170, 255]), objects);
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
    let indexed = format!("[/Indexed {X} 2 <00 80 FF>]");
    like_unavailable(
        &page_doc(
            false,
            &image(&indexed, "/Width 4 /BitsPerComponent 8", &[0, 1, 2, 1]),
            &[],
        ),
        &["X"],
    );
    let output = like_unavailable(
        &page_doc(
            false,
            &image(lab, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]),
            &[],
        ),
        &["X"],
    );
    let text = String::from_utf8_lossy(&output).to_string();
    assert!(text.contains("/Range [-128 127 -128 127]"), "Lab база");
}

/// В5: DeviceN 8 бит — отсчёты переведены и записаны заново (DeviceN `[/X /Y]` целиком);
/// 16 бит и JPX — `inks.convert_unsupported`.
#[test]
fn b5_devicen_and_refusals() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ exch dup 0.8 mul exch 0.2 mul 3 -1 roll dup 0.3 mul exch 0.9 mul 3 -1 roll }",
    );
    let input = page_doc(
        false,
        &image(
            devicen,
            "/Width 4 /BitsPerComponent 8",
            &[0, 255, 85, 170, 170, 85, 255, 0],
        ),
        &[(40, function.clone())],
    );
    like_unavailable(&input, &["X", "Y"]);
    for extra in [
        "/Width 4 /BitsPerComponent 16",
        "/Width 4 /BitsPerComponent 8 /Filter /JPXDecode",
    ] {
        let input = page_doc(false, &image(X, extra, &[0; 8]), &[]);
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_unsupported",
            "{extra}"
        );
    }
}

/// Ревью диффа посадки 2, Б-М1: цветовой ключ `/Mask` у Separation (→ Indexed) и у
/// Indexed над X — данные прежние, ключ верен (§8.9.6.4): перевод, выход = эталону ±1,
/// `/Mask` прежний; у DeviceN — `inks.convert_unsupported`.
#[test]
fn color_key_mask_kept_unless_devicen() {
    let data = [0u8, 255, 85, 170];
    for (space, mask) in [
        (X.to_string(), "[80 90]"),
        (X.to_string(), "[0 0]"),
        (format!("[/Indexed {X} 3 <00 55 AA FF>]"), "[1 1]"),
    ] {
        let bpc = if space.starts_with("[/Indexed") { 2 } else { 8 };
        let bytes: Vec<u8> = if bpc == 2 {
            vec![0b0001_1011]
        } else {
            data.to_vec()
        };
        let input = page_doc(
            false,
            &image(
                &space,
                &format!("/Width 4 /BitsPerComponent {bpc} /Mask {mask}"),
                &bytes,
            ),
            &[],
        );
        let output = like_unavailable(&input, &["X"]);
        let mask_of = |bytes: &[u8]| match open(bytes).get(ifpdf_model::ObjId::new(30, 0)) {
            Ok(Some(parsed)) => match &parsed.body {
                ifpdf_model::Body::Stream(s) => s.dict.get(b"Mask").cloned(),
                _ => None,
            },
            _ => None,
        };
        assert!(mask_of(&output).is_some(), "{space} {mask}");
        assert_eq!(mask_of(&output), mask_of(&input), "{space} {mask}");
    }
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]",
            "/Width 2 /BitsPerComponent 8 /Mask [0 0 0 0]",
            &[0, 0, 200, 50],
        ),
        &[(40, function)],
    );
    assert_eq!(
        refused(&input, &convert(&["X", "Y"])),
        "inks.convert_unsupported"
    );
}

/// Г3 (решение координатора по шагу 2.6, п. 1): кеш отсчётов DeviceN-изображения — ключ
/// u64 до 8 компонент и байтами у 9; повторы и новые отсчёты вперемешку — выход = эталон
/// `unavailable` (±1) по обоим путям. Повтор подряд (ревью диффа посадки 2, Б-М6: «как
/// предыдущий пиксель» до таблицы) — серии, нулевой отсчёт после ненулевого, возврат к
/// прежнему.
#[test]
fn devicen_image_cache_paths() {
    let four = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 4 1 roll 0.5 mul }",
    );
    let pixels: Vec<u8> = [
        [0, 10, 20, 30],
        [255, 0, 128, 64],
        [0, 10, 20, 30],
        [7, 7, 7, 7],
    ]
    .concat();
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y /Z /W] /DeviceCMYK 40 0 R]",
            "/Width 4 /BitsPerComponent 8",
            &pixels,
        ),
        &[(40, four)],
    );
    like_unavailable(&input, &["X", "Y", "Z", "W"]);
    let nine = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 8 -1 roll pop 7 -1 roll pop 6 -1 roll pop 5 -1 roll pop 4 -1 roll pop }",
    );
    let pixels: Vec<u8> = [
        [1, 2, 3, 4, 5, 200, 0, 90, 30],
        [9, 9, 9, 9, 9, 0, 255, 0, 255],
        [1, 2, 3, 4, 5, 200, 0, 90, 30],
        [1, 2, 3, 4, 6, 200, 0, 90, 30],
    ]
    .concat();
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y /Z /A /B /C /D /E /F] /DeviceCMYK 40 0 R]",
            "/Width 4 /BitsPerComponent 8",
            &pixels,
        ),
        &[(40, nine)],
    );
    like_unavailable(&input, &["X", "Y", "Z", "A", "B", "C", "D", "E", "F"]);
    let two = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    let pixels: Vec<u8> = [
        [200, 50],
        [200, 50],
        [0, 0],
        [0, 0],
        [9, 9],
        [0, 0],
        [200, 50],
        [200, 51],
    ]
    .concat();
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]",
            "/Width 8 /BitsPerComponent 8",
            &pixels,
        ),
        &[(40, two)],
    );
    like_unavailable(&input, &["X", "Y"]);
}

/// Ревью безопасности шага 2.6: отсчёты задаёт автор файла — 100 000 различных отсчётов
/// восьми компонент, у которых прежний фиксированный хеш кеша (`x = k·0x9E3779B97F4A7C15`,
/// `h = x ^ (x >> 29)`) даёт одну корзину и одну метку (младшие 32 и старшие 7 бит `h`
/// равны): с ним — квадратичное время; с хешем `RandomState` — правка в пределе времени.
#[test]
fn bomb_image_cache_collisions() {
    const C: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut inverse = C;
    for _ in 0..6 {
        inverse = inverse.wrapping_mul(2u64.wrapping_sub(C.wrapping_mul(inverse)));
    }
    let count = 100_000u64;
    let mut data = Vec::with_capacity(count as usize * 8);
    for j in 0..count {
        let h = (0x55u64 << 57) | (j << 32) | 0x1234_5678;
        let mut x = h;
        for _ in 0..3 {
            x = h ^ (x >> 29);
        }
        data.extend_from_slice(&x.wrapping_mul(inverse).to_be_bytes());
    }
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1000 /Height 100 /BitsPerComponent 8 /ColorSpace [/DeviceN [/A /B /C /D /E /F /G /H] /DeviceCMYK 40 0 R]",
        &data,
    );
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop pop }",
    );
    let input = page_doc(false, &image, &[(40, function)]);
    let edited = within(60, move || {
        edit(&input, &convert(&["*"])).map(|e| e.bytes.len())
    });
    assert!(edited.is_ok(), "{:?}", edited.err());
}

/// Ревью безопасности шага 2.6: обращение к кешу отсчётов — из бюджета `function_ops`.
/// Функция дорогая (10⁵ операторов в неисполняемой ветви): наибольшее число u различных
/// отсчётов, при котором правка проходит, — поиском; u различных и столько повторов
/// одного отсчёта, сколько стоят два вычисления (новых вычислений нет), — `pdf.limit`.
#[test]
fn bomb_image_cache_budget() {
    let mut program = String::from("{ 0 1 eq {");
    for _ in 0..100_000 {
        program.push_str(" 1 pop");
    }
    program.push_str(" } if pop pop 0 0 0 0 }");
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let run = |unique: u32, repeats: u32| -> Result<(), String> {
        let mut data = Vec::new();
        for k in 0..unique {
            data.extend_from_slice(&[(k >> 8) as u8, k as u8]);
        }
        data.resize(data.len() + 2 * repeats as usize, 0);
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {} /Height 1 /BitsPerComponent 8 /ColorSpace [/DeviceN [/X /Y] /DeviceCMYK 40 0 R]",
                unique + repeats
            ),
            &data,
        );
        let input = page_doc(false, &image, &[(40, function.clone())]);
        edit(&input, &convert(&["X"]))
            .map(|_| ())
            .map_err(|error| error.code.to_string())
    };
    let (mut pass, mut fail) = (1u32, 65_536u32);
    assert!(run(pass, 0).is_ok());
    assert_eq!(run(fail, 0), Err("pdf.limit".to_string()));
    while fail - pass > 1 {
        let mid = (pass + fail) / 2;
        if run(mid, 0).is_ok() {
            pass = mid;
        } else {
            fail = mid;
        }
    }
    let cost = ((1u64 << 32) / u64::from(pass)) as u32;
    assert_eq!(run(pass, 2 * cost), Err("pdf.limit".to_string()));
}

/// Под наложением (ответ (Б)): каналы `nonzero` = эталону `unavailable` (±1), прочие —
/// как страница без изображения (фон Magenta не выбит).
fn overprint(input: &[u8], without: &[u8], nonzero: &[&str]) -> Vec<u8> {
    let edited = edit(input, &convert(&["X"])).unwrap();
    dump("op", input, &edited.bytes);
    let got = plates(&edited.bytes);
    let want = plates_device(input, &["X", "Y"]);
    let bare = plates(without);
    for ((page, reference), clean) in got.iter().zip(&want).zip(&bare) {
        for (((name, a), (_, b)), (_, c)) in page.iter().zip(reference).zip(clean) {
            if nonzero.contains(&name.as_str()) {
                let worst = a
                    .iter()
                    .zip(b)
                    .map(|(p, q)| p.abs_diff(*q))
                    .max()
                    .unwrap_or(0);
                assert!(worst <= 1, "{name}: разница с эталоном {worst}");
            } else {
                assert_eq!(a, c, "{name}: не как страница без изображения");
            }
        }
    }
    edited.bytes
}

/// Р13 под наложением: Separation и Indexed над X — база DeviceN `[/Cyan /Yellow /Black]`;
/// DeviceN-изображение — отсчёты в DeviceN из ненулевых.
#[test]
fn b5_overprint_devicen_of_nonzero() {
    let without = doc_with(
        true,
        "",
        &image(X, "/Width 4 /BitsPerComponent 8", &[0; 4]),
        &[],
    );
    let input = page_doc(
        true,
        &image(X, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]),
        &[],
    );
    let output = overprint(&input, &without, &["Cyan", "Yellow", "Black"]);
    assert!(String::from_utf8_lossy(&output).contains("/DeviceN [/Cyan /Yellow /Black]"));
    let indexed = format!("[/Indexed {X} 2 <00 80 FF>]");
    let input = page_doc(
        true,
        &image(&indexed, "/Width 4 /BitsPerComponent 8", &[0, 1, 2, 1]),
        &[],
    );
    overprint(&input, &without, &["Cyan", "Yellow", "Black"]);
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop 0 exch 0 exch 0.5 mul 0 }",
    );
    let input = page_doc(
        true,
        &image(
            devicen,
            "/Width 4 /BitsPerComponent 8",
            &[0, 255, 85, 170, 170, 85, 255, 0],
        ),
        &[(40, function)],
    );
    overprint(&input, &without, &["Yellow"]);
}

/// Р13: все каналы нулевые под наложением — `Do` убран (`inks.convert_paints_nothing`);
/// без наложения — DeviceCMYK (выбивает); форма, рисуемая и так и так, —
/// `inks.convert_context`.
#[test]
fn b5_paints_nothing() {
    let zero = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 0] /N 1>>]";
    let im = image(zero, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]);
    let without = doc_with(true, "", &im, &[]);
    let input = page_doc(true, &im, &[]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates(&without));
    assert!(codes(&edited.applied).contains(&"inks.convert_paints_nothing"));
    like_unavailable(&page_doc(false, &im, &[]), &["X"]);
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources <</XObject <</Im 30 0 R>>>>",
        b"/Im Do",
    );
    let page = Page::new(
        format!("{BACK}q 80 0 0 40 10 30 cm /F Do Q /OP gs q 80 0 0 40 10 30 cm /F Do Q")
            .as_bytes(),
        &format!("<</XObject <</F 31 0 R>> {GS}>>"),
    );
    let input = Doc::new(vec![page]).obj(30, &im).obj(31, &form).bytes();
    assert_eq!(refused(&input, &convert(&["X"])), "inks.convert_context");
}

/// Встроенное изображение под наложением, которому нужен DeviceN из процессных (один
/// ненулевой канал или несколько), — `inks.convert_unsupported`.
#[test]
fn b6_inline_overprint() {
    let yellow = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0.7 0] /N 1>>]";
    let body = |cs: &str| {
        Page::new(
            format!("{BACK}/OP gs q 80 0 0 40 10 30 cm BI /W 4 /H 1 /CS /S /BPC 8 /F /AHx ID 0055AAFF> EI Q").as_bytes(),
            &format!("<</ColorSpace <</S {cs}>> {GS}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]")
    };
    // Одна процессная (Yellow) и несколько — DeviceN нужен, а в `BI` особое пространство
    // не пишется (§8.9.7; ревью диффа посадки 2, Б-Ж1) — отказ.
    for cs in [yellow, X] {
        let input = Doc::new(vec![body(cs)]).bytes();
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_unsupported"
        );
    }
}

/// Бомба (Р15): DeviceN 20 000 × 20 000 — `pdf.limit` до распаковки и выделения.
#[test]
fn bomb_devicen_image_limited() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop 0 0 0 0 }",
    );
    let input = doc_with(
        false,
        "/Im Do",
        &stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 20000 /Height 20000 /ColorSpace {devicen} /BitsPerComponent 8"
            ),
            &[0; 16],
        ),
        &[(40, function)],
    );
    let start = std::time::Instant::now();
    assert_eq!(refused(&input, &convert(&["X"])), "pdf.limit");
    assert!(start.elapsed().as_secs() < 30);
}

/// Бомба (Р15): новые данные изображений сверх `file_bytes` документа — `pdf.limit`.
#[test]
fn bomb_new_image_bytes_limited() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop 0 0 0 0 }",
    );
    let input = page_doc(
        false,
        &image(devicen, "/Width 4096 /BitsPerComponent 8", &vec![7u8; 8192]),
        &[(40, function)],
    );
    let limits = ifpdf_model::Limits {
        file_bytes: input.len() + 1024,
        ..ifpdf_model::Limits::default()
    };
    let doc = ifpdf_model::Document::open(ifpdf_model::Bytes::from(input), &limits).unwrap();
    // Новых данных 4 096 × 4 = 16 384 байт > `file_bytes` (вход + 1 024).
    let code = match ifpdf_inks::plan(&doc, &convert(&["X"])) {
        Err(error) => error.code.to_string(),
        Ok(_) => "принят".to_string(),
    };
    assert_eq!(code, "pdf.limit");
}

/// Бомба (ревью безопасности): отсчёты DeviceN считаются из бюджета `function_ops` —
/// 65 536 разных пар при функции с 10⁵ операторов в неисполняемой ветви — `pdf.limit`.
#[test]
fn bomb_image_function_work_limited() {
    let mut program = String::from("{ 0 1 eq {");
    for _ in 0..100_000 {
        program.push_str(" 1 pop");
    }
    program.push_str(" } if pop pop 0 0 0 0 }");
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let mut data = Vec::with_capacity(131_072);
    for a in 0..=255u8 {
        for b in 0..=255u8 {
            data.extend_from_slice(&[a, b]);
        }
    }
    let input = page_doc(
        false,
        &stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 256 /Height 256 /ColorSpace {devicen} /BitsPerComponent 8"
            ),
            &data,
        ),
        &[(
            40,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                program.as_bytes(),
            ),
        )],
    );
    let start = std::time::Instant::now();
    assert_eq!(refused(&input, &convert(&["X"])), "pdf.limit");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// JPEG 8 × 8 трёх компонент: `ycc` — `None` YCbCr (Adobe 1), `Some(false)` — без
/// преобразования (Adobe 0).
fn jpeg3(ycc: Option<bool>) -> Vec<u8> {
    let pixels: Vec<u8> = (0..64u32)
        .flat_map(|i| [(i * 4) as u8, (255 - i * 3) as u8, ((i * 37) % 256) as u8])
        .collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 8,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 90,
            subsampling: ifpdf_jpeg::Subsampling::S444,
            ycc,
            dpi: None,
        },
    )
    .unwrap()
}

fn dct_image(devicen: &str, jpeg: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace {devicen} \
             /BitsPerComponent 8 /Filter /DCTDecode"
        ),
        jpeg,
    )
}

/// DeviceN `[/X /Y /Z]` с DCT (решение координатора по шагу 2.4, п. 2): распаковка
/// `ifpdf-image` (YCbCr и без преобразования), отсчёты переведены и записаны заново — выход
/// = эталон `unavailable` ±1, в выходе Flate и DeviceCMYK; под наложением — DeviceN из
/// ненулевых; не рисуется ни разу — распаковать нечем, `inks.convert_unsupported`.
#[test]
fn b5_devicen_dct() {
    let devicen = "[/DeviceN [/X /Y /Z] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.6 mul 3 1 roll 0.5 mul 3 1 roll 0.8 mul 3 1 roll 0.1 }",
    );
    for ycc in [Some(false), None] {
        let im = dct_image(devicen, &jpeg3(ycc));
        let input = page_doc(false, &im, &[(40, function.clone())]);
        let output = like_unavailable(&input, &["X", "Y", "Z"]);
        let Object::Dict(dict) = object(&output, 30) else {
            panic!("не поток");
        };
        assert_eq!(
            dict.get(b"Filter"),
            Some(&Object::Name(ifpdf_model::Name::new("FlateDecode")))
        );
        assert_eq!(
            dict.get(b"ColorSpace"),
            Some(&Object::Name(ifpdf_model::Name::new("DeviceCMYK")))
        );
        let unused = doc_with(false, "", &im, &[(40, function.clone())]);
        assert_eq!(
            refused(&unused, &convert(&["X"])),
            "inks.convert_unsupported"
        );
    }
    let yellow = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.5 mul 3 1 roll pop pop 0 0 3 -1 roll 0 }",
    );
    let im = dct_image(devicen, &jpeg3(Some(false)));
    let input = page_doc(true, &im, &[(40, yellow.clone())]);
    let without = doc_with(true, "", &im, &[(40, yellow)]);
    overprint(&input, &without, &["Yellow"]);
}

/// Бомба (Р15): DeviceN с DCT, словарь 8 × 8, заголовок JPEG — 12 000 × 12 000 —
/// `pdf.limit` до разжатия (`ifpdf-image`: выход по заголовку против `Limits::decoded`).
#[test]
fn bomb_devicen_dct_header() {
    let mut jpeg = jpeg3(Some(false));
    let sof = jpeg
        .windows(2)
        .position(|w| w == [0xFF, 0xC0])
        .expect("SOF0");
    // FF C0, длина (2), точность (1), высота (2), ширина (2).
    jpeg[sof + 5..sof + 9].copy_from_slice(&[0x2E, 0xE0, 0x2E, 0xE0]);
    let devicen = "[/DeviceN [/X /Y /Z] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop 0 0 0 0 }",
    );
    let input = page_doc(false, &dct_image(devicen, &jpeg), &[(40, function)]);
    let start = std::time::Instant::now();
    assert_eq!(refused(&input, &convert(&["X"])), "pdf.limit");
    assert!(start.elapsed().as_secs() < 30);
}

/// A9 (посадка 2): одна замена дважды в одном процессе — одинаковые байты (DCT и
/// Separation, под наложением и без; два процесса CLI — `convert_corpus.py --twice`).
#[test]
fn a9_convert_twice_same_bytes() {
    let devicen = "[/DeviceN [/X /Y /Z] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.5 mul 3 1 roll pop pop 0 0 3 -1 roll 0 }",
    );
    for op in [false, true] {
        for im in [
            dct_image(devicen, &jpeg3(None)),
            image(X, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]),
        ] {
            let input = page_doc(op, &im, &[(40, function.clone())]);
            let first = edit(&input, &convert(&["X"])).unwrap().bytes;
            let second = edit(&input, &convert(&["X"])).unwrap().bytes;
            assert_eq!(first, second);
        }
    }
}

/// Ревью безопасности Б-С1: таблица Indexed переведённого изображения (256 × 4 байт у
/// 8 бит) — новые данные (Р15): 60 изображений X 1 × 1 при `file_bytes` 40 000 — 61 440
/// байт таблиц сверх предела, `pdf.limit` на плане; при пределе по умолчанию — план.
#[test]
fn indexed_tables_over_file_bytes() {
    let mut names = String::new();
    let mut doc = Doc::one(b"/I0 Do", "<</XObject 5 0 R>>");
    for i in 0..60u32 {
        names.push_str(&format!("/I{i} {} 0 R ", 100 + i));
        doc = doc.obj(
            100 + i,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {X} \
                     /BitsPerComponent 8"
                ),
                &[i as u8],
            ),
        );
    }
    let bytes = doc.obj(5, format!("<<{names}>>").as_bytes()).bytes();
    assert!(bytes.len() < 40_000, "{}", bytes.len());
    let small = ifpdf_model::Limits {
        file_bytes: 40_000,
        ..ifpdf_model::Limits::default()
    };
    let doc = ifpdf_model::Document::open(ifpdf_model::Bytes::from(bytes.clone()), &small).unwrap();
    let planned = ifpdf_inks::plan(&doc, &convert(&["X"]));
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
    assert!(ifpdf_inks::plan(&open(&bytes), &convert(&["X"])).is_ok());
}

/// Повторное ревью диффа посадки 2, В-Ж2 (проба `q6` ревьюера; бриф, Р16: переведённое
/// пространство — один объект на исходный ключ): общее косвенное Indexed над X (объект
/// 901, база — Separation 900) у `n` словарей ресурсов и Separation 900 у `n` изображений.
/// У всех словарей `/I` — одна ссылка на новый объект, у всех изображений `/ColorSpace` —
/// одна ссылка; выход не больше входа плюс одна запись значения и перезапись держателей
/// (копией в каждый держатель — около 2 КБ на словарь и на изображение); исходные 900 и
/// 901 — байт в байт; пластины = входу без X.
#[test]
fn shared_space_one_object() {
    let n = 200u32;
    let table: String = (0..=255u8).map(|v| format!("{v:02x}")).collect();
    let pages: Vec<Page> = (0..n)
        .map(|k| {
            Page::new(
                b"/I cs 200 sc 0 0 50 50 re f q 50 0 0 50 50 50 cm /Im Do Q",
                &format!(
                    "<</ColorSpace <</I 901 0 R>> /XObject <</Im {} 0 R>>>>",
                    1000 + k
                ),
            )
            .extra(" /MediaBox [0 0 100 100]")
        })
        .collect();
    let mut doc = Doc::new(pages)
        .obj(
            900,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0 1 0 0] /N 1>>]",
        )
        .obj(901, format!("[/Indexed 900 0 R 255 <{table}>]").as_bytes());
    for k in 0..n {
        doc = doc.obj(
            1000 + k,
            &stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace 900 0 R",
                &[0, 255],
            ),
        );
    }
    let input = doc.bytes();
    let edited = edit(&input, &convert(&["X"])).unwrap();
    let out = &edited.bytes;
    eprintln!(
        "В-Ж2, {n} держателей: вход {}, выход {}",
        input.len(),
        out.len()
    );
    let dict = |object: Object| match object {
        Object::Dict(dict) => dict,
        other => panic!("не словарь: {other:?}"),
    };
    let mut spaces = Vec::new();
    let mut images = Vec::new();
    for k in 0..n {
        let resources = dict(
            dict(object(out, 3 + 2 * k))
                .get(b"Resources")
                .cloned()
                .unwrap(),
        );
        spaces.push(
            dict(resources.get(b"ColorSpace").cloned().unwrap())
                .get(b"I")
                .cloned(),
        );
        images.push(dict(object(out, 1000 + k)).get(b"ColorSpace").cloned());
    }
    for (what, list) in [("словари", &spaces), ("изображения", &images)] {
        assert!(
            matches!(list[0], Some(Object::Ref(_))) && list.iter().all(|one| *one == list[0]),
            "{what}: {:?} … {:?}",
            list[0],
            list.last()
        );
    }
    // Одна запись значения (таблица 256 × 4 — около 2 КБ) и перезапись держателей (ссылка
    // на новый объект; запись словаря — до 16 байт длиннее); копия на держатель — 2 КБ.
    assert!(
        out.len() <= input.len() + 4096 + 16 * 2 * n as usize,
        "вход {}, выход {}",
        input.len(),
        out.len()
    );
    let (before, after) = (raws(&input), raws(out));
    assert_eq!((&before[&900], &before[&901]), (&after[&900], &after[&901]));
    assert_eq!(plates(out), plates_device(&input, &["X"]));
}
