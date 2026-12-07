//! Бомбы брифа S1-43 (Р15, A12) и ревью безопасности посадки 1. Лёгкие — обычные
//! тесты; тяжёлые — `#[ignore]`, release, по одному под `/usr/bin/time -l`:
//! `cargo test --release -p ifpdf-inks --test bombs -- --ignored --exact <имя>`. Время
//! и память — в `measurements.md`.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use std::time::Instant;

use common::{Doc, Page};
use ifpdf_inks::{Ticket, plan};
use ifpdf_model::{Bytes, Document};
use support::*;

fn timed_plan(
    label: &str,
    bytes: &[u8],
    ticket: &Ticket,
) -> Result<ifpdf_inks::Plan, ifpdf_inks::Error> {
    let started = Instant::now();
    let limits = ifpdf_model::Limits {
        entries: 400_000,
        ..ifpdf_model::Limits::default()
    };
    let doc = Document::open(Bytes::from(bytes.to_vec()), &limits).expect("файл");
    let opened = started.elapsed().as_secs_f64();
    let started = Instant::now();
    let planned = plan(&doc, ticket);
    eprintln!(
        "{label}: открытие {opened:.2} с, план {:.2} с, итог {:?}",
        started.elapsed().as_secs_f64(),
        planned
            .as_ref()
            .map(|plan| plan.warnings.len())
            .map_err(|error| error.code.clone())
    );
    planned
}

/// Функция типа 0 на 2^20 отсчётов × 4 выхода (4 МБ распакованных), Flate; у тона 1 —
/// (1, 0, 0, 0). `extra` — ключи словаря (разные функции с теми же данными).
fn sampled(extra: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "<</FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [1048576] \
         /BitsPerSample 8 /Filter /FlateDecode {extra} /Length {}>>\nstream\n",
        data.len()
    )
    .into_bytes();
    body.extend(data);
    body.extend(b"\nendstream");
    body
}

fn samples() -> Vec<u8> {
    let mut raw = vec![0u8; 4 << 20];
    let at = raw.len() - 4;
    raw[at] = 255;
    ifpdf_cos::testing::zlib(&raw)
}

/// Страница с плашками `S0`…`S{count−1}` через функции `functions(k)` — каждая
/// нарисована; функции — объекты с 60 000.
fn shared_function_file(count: u32, distinct: bool) -> Vec<u8> {
    let spaces: String = (0..count)
        .map(|k| format!("/C{k} {} 0 R ", 1000 + k))
        .collect();
    let content: String = (0..count)
        .map(|k| format!("/C{k} cs 1 scn 0 0 1 1 re f "))
        .collect();
    let data = samples();
    let mut doc = Doc::one(content.as_bytes(), "<</ColorSpace 5 0 R>>")
        .obj(5, format!("<<{spaces}>>").as_bytes());
    for k in 0..count {
        let function = if distinct { 60_000 + k } else { 60_000 };
        doc = doc.obj(
            1000 + k,
            format!("[/Separation /S{k} /DeviceCMYK {function} 0 R]").as_bytes(),
        );
        if distinct || k == 0 {
            doc = doc.obj(function, &sampled(&format!("/Id {k}"), &data));
        }
    }
    doc.bytes()
}

/// Ревью безопасности: 100 плашек с одной функцией на 4 МБ — крючок эквивалента один раз
/// на значение определения (кеш), общий бюджет 256 МБ не тратится на повторы: у всех
/// 100 плашек эквивалент есть.
#[test]
fn bomb_shared_function_equivalent_once() {
    let bytes = shared_function_file(100, false);
    let doc = open(&bytes);
    let inks = ifpdf_info::inks_with(
        &doc,
        &ifpdf_info::Limits::default(),
        Some(ifpdf_inks::equivalent),
    )
    .expect("inks")
    .inks;
    let found: Vec<Option<[f64; 4]>> = inks
        .iter()
        .filter(|ink| ink.name.starts_with('S'))
        .map(|ink| {
            ink.definitions
                .first()
                .and_then(|definition| definition.equivalent)
        })
        .collect();
    assert_eq!(found.len(), 100);
    assert!(
        found
            .iter()
            .all(|value| *value == Some([1.0, 0.0, 0.0, 0.0])),
        "{found:?}"
    );
}

/// Ревью безопасности (тяжёлая, release): 70 разных функций по 4 МБ — общий бюджет
/// крючка на вызов 256 МБ кончается, дальше эквивалент `null` и запись `info.limit`.
#[test]
#[ignore]
fn equivalent_budget_is_shared() {
    let bytes = shared_function_file(70, true);
    let doc = open(&bytes);
    let started = Instant::now();
    let report = ifpdf_info::info_with(
        &doc,
        &ifpdf_info::Limits::default(),
        Some(ifpdf_inks::equivalent),
    )
    .expect("info");
    let values: Vec<bool> = report
        .data
        .inks
        .iter()
        .filter(|ink| ink.name.starts_with('S'))
        .map(|ink| {
            ink.definitions
                .first()
                .is_some_and(|d| d.equivalent.is_some())
        })
        .collect();
    eprintln!(
        "70 функций × 4 МБ: {:.2} с, с эквивалентом {} из {}",
        started.elapsed().as_secs_f64(),
        values.iter().filter(|known| **known).count(),
        values.len()
    );
    assert!(values.iter().any(|known| *known));
    assert!(values.iter().any(|known| !*known));
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "info.limit" && note.text.contains("ink equivalents")),
        "{:?}",
        report.notes
    );
}

/// Ревью безопасности: 300 разных Indexed над Separation `X` (разные функции) — баз
/// одного имени больше предела (256): запись `info.limit`; источник первого определения —
/// `separation` (база Indexed — установленное пространство).
#[test]
fn bomb_indexed_bases_limited() {
    let mut content = String::new();
    let mut spaces = String::new();
    for k in 0..300 {
        spaces.push_str(&format!(
            "/I{k} [/Indexed [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0 0 {}] /N 1>>] 0 <ff>] ",
            f64::from(k) / 300.0
        ));
        content.push_str(&format!("/I{k} cs 0 sc 0 0 1 1 re f\n"));
    }
    let bytes = Doc::one(content.as_bytes(), &format!("<</ColorSpace <<{spaces}>>>>")).bytes();
    let doc = open(&bytes);
    let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default()).expect("info");
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "info.limit" && note.text.contains("Separation bases")),
        "{:?}",
        report.notes
    );
    let ink = report
        .data
        .inks
        .iter()
        .find(|ink| ink.name == "X")
        .expect("X");
    assert_eq!(
        ink.definitions.first().map(|definition| definition.source),
        Some(ifpdf_info::DefSource::Separation)
    );
}

/// Ревью диффа посадки 1, С5: 400 массивов DeviceN `array(k)` (объекты с 1000, в
/// ресурсах страницы) и общие объекты `shared`; план по тикету `ticket`. Общий объект
/// на 10⁵ элементов разрешается один раз на `ObjId`: 400 разрешений — 4·10⁷ элементов,
/// больше предела работы плана 2^25 (`pdf.limit`).
fn shared_place_plan(
    array: impl Fn(u32) -> String,
    shared: &[(u32, Vec<u8>)],
    ticket: &Ticket,
) -> Result<ifpdf_inks::Plan, ifpdf_inks::Error> {
    let count = 400u32;
    let spaces: String = (0..count)
        .map(|k| format!("/C{k} {} 0 R ", 1000 + k))
        .collect();
    // Страница не рисует: перепись `info` здесь не меряется.
    let mut doc = Doc::one(b"0 0 10 10 re f", "<</ColorSpace 5 0 R>>")
        .obj(5, format!("<<{spaces}>>").as_bytes())
        .obj(
            100,
            b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
        );
    for (number, body) in shared {
        doc = doc.obj(*number, body);
    }
    for k in 0..count {
        doc = doc.obj(1000 + k, array(k).as_bytes());
    }
    plan(&open(&doc.bytes()), ticket)
}

/// Массив `[/N0 … /N{count−1}]`.
fn big_names(count: usize) -> Vec<u8> {
    let list: String = (0..count).map(|k| format!("/N{k} ")).collect();
    format!("[{list}]").into_bytes()
}

/// С5: общий массив имён 10⁵ у 400 NChannel со своими `/Process /Components`.
#[test]
fn bomb_shared_devicen_names_once() {
    let planned = shared_place_plan(
        |_| {
            "[/DeviceN 6 0 R /DeviceGray 100 0 R <</Subtype /NChannel /Process \
             <</ColorSpace /DeviceCMYK /Components [/Cyan]>>>>]"
                .to_string()
        },
        &[(6, big_names(100_000))],
        &Ticket::default(),
    );
    planned.expect("план");
}

/// С5: общий словарь атрибутов на 10⁵ элементов у 400 DeviceN (не NChannel).
#[test]
fn bomb_shared_devicen_attributes_once() {
    let pad = "0 ".repeat(100_000);
    let planned = shared_place_plan(
        |_| "[/DeviceN [/A] /DeviceGray 100 0 R 7 0 R]".to_string(),
        &[(
            7,
            format!("<</Subtype /DeviceN /Pad [{pad}]>>").into_bytes(),
        )],
        &Ticket::default(),
    );
    planned.expect("план");
}

/// С5: общий `/Process` с `/Components` на 10⁵ имён у 400 NChannel.
#[test]
fn bomb_shared_process_components_once() {
    let mut process = b"<</ColorSpace /DeviceCMYK /Components ".to_vec();
    process.extend(big_names(100_000));
    process.extend(b">>");
    let planned = shared_place_plan(
        |_| "[/DeviceN [/A] /DeviceGray 100 0 R <</Subtype /NChannel /Process 7 0 R>>]".to_string(),
        &[(7, process)],
        &Ticket::default(),
    );
    planned.expect("план");
}

/// Ревью диффа посадки 1, С5 (тяжёлая, release): общий массив 10⁶ имён у 2 000 массивов
/// DeviceN, пустой тикет (до правки — 39 с и 2,4 ГБ: копия массива на каждую ссылку).
#[test]
#[ignore]
fn shared_names_2000_arrays() {
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>")
        .obj(6, &big_names(1_000_000))
        .obj(
            100,
            b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
        );
    for k in 0..2_000u32 {
        doc = doc.obj(1000 + k, b"[/DeviceN 6 0 R /DeviceGray 100 0 R]");
    }
    let bytes = doc.bytes();
    timed_plan("10⁶ имён × 2 000 DeviceN", &bytes, &Ticket::default()).expect("план");
}

/// П. 16 ревью диффа посадки 1: 400 NChannel с общим `/Process 7 0 R` (`/Components` на
/// 10⁵ имён) и своими 250 именами каждый — место `/Components` одно, его плашки
/// объединяются: членство — по множеству (работа — плашки), проход по растущему списку —
/// 250 · 250 · Σk ≈ 5·10⁹ сверок, больше предела работы плана.
#[test]
fn bomb_components_union_by_set() {
    let mut process = b"<</ColorSpace /DeviceCMYK /Components ".to_vec();
    process.extend(big_names(100_000));
    process.extend(b">>");
    let planned = shared_place_plan(
        |k| {
            let names: String = (250 * k..250 * (k + 1))
                .map(|n| format!("/N{n} "))
                .collect();
            format!(
                "[/DeviceN [{names}] /DeviceGray 100 0 R <</Subtype /NChannel /Process 7 0 R>>]"
            )
        },
        &[(7, process)],
        &Ticket::default(),
    );
    planned.expect("план");
}

/// Ревью диффа посадки 1, Ж3 (тяжёлая, release): у первой плашки Lab со ссылкой на поток
/// 255,5 МБ нулей (Flate) — от общего бюджета распаковки подписей (256 МБ) остаётся
/// 512 КБ; дальше SA
/// и SB с функциями типа 0 одного словаря на 1 МБ отсчётов (C = t и M = t): их распаковка
/// для подписи тоже отказывает, подписи значений свои у объекта — эквивалент SB свой
/// (0, 1, 0, 0), заметка `info.limit` о подписях есть.
#[test]
#[ignore]
fn signature_budget_keeps_equivalents_apart() {
    // Остаток общего бюджета подписей (256 МБ) после потока — 512 КБ: меньше отсчётов SA.
    let zeros = vec![0u8; (256 << 20) - (512 << 10)];
    let junk = common::stream("/Filter /FlateDecode", &ifpdf_cos::testing::zlib(&zeros));
    drop(zeros);
    let function = |last: [u8; 4]| {
        let mut samples = vec![0u8; 1 << 20];
        let at = samples.len() - 4;
        samples[at..].copy_from_slice(&last);
        common::stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [262144] \
             /BitsPerSample 8 /Filter /FlateDecode",
            &ifpdf_cos::testing::zlib(&samples),
        )
    };
    let bytes = Doc::one(
        b"/S0 cs 1 scn 0 0 1 1 re f /SA cs 1 scn 0 0 1 1 re f /SB cs 1 scn 0 0 1 1 re f",
        "<</ColorSpace <</S0 [/Separation /S0 [/Lab 400 0 R] 100 0 R] \
         /SA [/Separation /SA /DeviceCMYK 600 0 R] /SB [/Separation /SB /DeviceCMYK 601 0 R]>>>>",
    )
    .obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [100 0 0] /N 1>>",
    )
    .obj(400, b"<</WhitePoint [0.95 1 1.09] /Junk 401 0 R>>")
    .obj(401, &junk)
    .obj(600, &function([255, 0, 0, 0]))
    .obj(601, &function([0, 255, 0, 0]))
    .bytes();
    let started = Instant::now();
    let report = ifpdf_info::info_with(
        &open(&bytes),
        &ifpdf_info::Limits::default(),
        Some(ifpdf_inks::equivalent),
    )
    .expect("info");
    eprintln!(
        "подписи сверх бюджета: info {:.2} с",
        started.elapsed().as_secs_f64()
    );
    let equivalent = |name: &str| {
        report
            .data
            .inks
            .iter()
            .find(|ink| ink.name == name)
            .and_then(|ink| ink.definitions.first())
            .and_then(|definition| definition.equivalent)
    };
    assert_eq!(equivalent("SA"), Some([1.0, 0.0, 0.0, 0.0]));
    assert_eq!(equivalent("SB"), Some([0.0, 1.0, 0.0, 0.0]));
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "info.limit" && note.text.contains("signatures")),
        "{:?}",
        report.notes
    );
}

/// Ревью диффа посадки 1, Ж4 (тяжёлая, release): 5 массивов DeviceN по 999 000 разных
/// имён (54 МБ), пустой тикет (до правки — 4,78 ГБ пика, около 950 Б на имя).
#[test]
#[ignore]
fn plan_memory_5m_names() {
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
    );
    for a in 0..5u32 {
        let list: String = (0..999_000).map(|k| format!("/N{a}x{k} ")).collect();
        doc = doc.obj(
            10 + a,
            format!("[/DeviceN [{list}] /DeviceGray 100 0 R]").as_bytes(),
        );
    }
    let bytes = doc.bytes();
    timed_plan("5 × 999 000 имён", &bytes, &Ticket::default()).expect("план");
}

/// A12 (посадка 2): поток из 10⁶ операторов `scn` с переводимым пространством — замена
/// всех (`convert.inks ["X"]`) за один лексический проход; выход — правка каждого `scn`.
#[test]
#[ignore]
fn convert_scn_1m() {
    let mut content = String::from("/X cs\n");
    for k in 0..1_000_000u32 {
        content.push_str(&format!("{} scn\n", k % 100 / 10));
    }
    let page = Page::new(content.as_bytes(), "<</ColorSpace <</X 5 0 R>>>>");
    let bytes = Doc::new(vec![page])
        .obj(
            5,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]",
        )
        .bytes();
    let ticket = Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["X".to_string()],
            except: Vec::new(),
            ..Default::default()
        }),
        ..Ticket::default()
    };
    let started = Instant::now();
    let edited = edit(&bytes, &ticket).expect("правка");
    eprintln!(
        "10⁶ scn: вход {} байт, выход {} байт, {:.2} с",
        bytes.len(),
        edited.bytes.len(),
        started.elapsed().as_secs_f64()
    );
    let inks = ifpdf_info::inks_with(&open(&edited.bytes), &ifpdf_info::Limits::default(), None)
        .expect("inks")
        .inks;
    assert!(inks.iter().all(|ink| ink.name != "X"));
}

/// Г3 (решение координатора по шагу 2.6, п. 1): DeviceN-изображение 2048 × 2048, четыре
/// компоненты, 2^22 различных отсчёта (кеш отсчётов полон) — перевод каждого отсчёта
/// функцией типа 4; время и скорость (МБ отсчётов в секунду) — в `measurements.md`.
#[test]
#[ignore]
fn convert_devicen_image_4m_colors() {
    let side = 2048u32;
    let mut data = Vec::with_capacity((side * side * 4) as usize);
    for k in 0..side * side {
        data.extend_from_slice(&[k as u8, (k >> 8) as u8, (k >> 16) as u8, (k >> 3) as u8]);
    }
    let image = common::stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent 8 /ColorSpace [/DeviceN [/X /Y /Z /W] /DeviceCMYK 6 0 R]"
        ),
        &data,
    );
    let function = common::stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 4 1 roll 0.5 mul }",
    );
    let page = Page::new(
        b"q 100 0 0 100 0 0 cm /Im Do Q",
        "<</XObject <</Im 5 0 R>>>>",
    );
    let bytes = Doc::new(vec![page])
        .obj(5, &image)
        .obj(6, &function)
        .bytes();
    let ticket = Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["*".to_string()],
            except: Vec::new(),
            ..Default::default()
        }),
        ..Ticket::default()
    };
    let started = Instant::now();
    let edited = edit(&bytes, &ticket).expect("правка");
    let spent = started.elapsed().as_secs_f64();
    eprintln!(
        "DeviceN 2048²×4, 2^22 отсчётов: {:.2} с, {:.1} МБ отсчётов/с, выход {} байт",
        spent,
        data.len() as f64 / spent / 1e6,
        edited.bytes.len()
    );
    let inks = ifpdf_info::inks_with(&open(&edited.bytes), &ifpdf_info::Limits::default(), None)
        .expect("inks")
        .inks;
    assert!(inks.iter().all(|ink| ink.kind != ifpdf_info::InkKind::Spot));
}

/// Поток со сжатием Flate.
fn flate(content: &[u8]) -> Vec<u8> {
    let packed = ifpdf_cos::testing::zlib(content);
    let mut body = format!(
        "<</Filter /FlateDecode /Length {}>>\nstream\n",
        packed.len()
    )
    .into_bytes();
    body.extend(packed);
    body.extend(b"\nendstream");
    body
}

/// Страница X (объекты 3, 4), `/Contents` — `content` со сжатием.
fn packed_page(content: &[u8]) -> Vec<u8> {
    let x = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0.8 0 0.4 0.2] /N 1>>]";
    Doc::one(b"", &format!("<</ColorSpace <</X {x}>>>>"))
        .obj(4, &flate(content))
        .bytes()
}

fn convert_x() -> Ticket {
    Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["X".into()],
            except: Vec::new(),
            ..Default::default()
        }),
        ..Ticket::default()
    }
}

/// Ревью диффа посадки 2, А-С5: сжатый поток 64 МиБ распакованного, `n` × 2^25 после
/// одной закраски X — записи операторов не копятся (проход колбэком): план под
/// `/usr/bin/time -l` — пик памяти в `measurements.md` (порог 1 ГиБ).
#[test]
#[ignore]
fn operators_64mb_packed() {
    let mut content = b"/X cs 1 scn 0 0 1 1 re f\n".to_vec();
    content.extend(b"n\n".repeat(1 << 25));
    let bytes = packed_page(&content);
    eprintln!("файл {} байт", bytes.len());
    timed_plan("64 МиБ n", &bytes, &convert_x()).expect("план");
}

/// А-С5, правки: сжатый поток 64 МиБ распакованного, `0.5 scn` × 2^23 под X — 2^23
/// правок сверх оценки памяти правок (256 МиБ — около 1,6·10⁶): `pdf.limit` на плане до
/// роста, пик памяти (`/usr/bin/time -l`) — в `measurements.md`.
#[test]
#[ignore]
fn edits_64mb_packed() {
    let mut content = b"/X cs\n".to_vec();
    content.extend(b"0.5 scn\n".repeat(1 << 23));
    let bytes = packed_page(&content);
    eprintln!("файл {} байт", bytes.len());
    let planned = timed_plan("64 МиБ scn", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Страница X (объекты 3, 4) с ресурсами `extra`, `/Contents` — `content` со сжатием.
fn packed_page_with(content: &[u8], extra: &str, objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let x = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0.8 0 0.4 0.2] /N 1>>]";
    let mut doc =
        Doc::one(b"", &format!("<</ColorSpace <</X {x}>> {extra}>>")).obj(4, &flate(content));
    for (number, body) in objects {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

/// Ревью безопасности А-С5: места вызовов `Do` (сжатый поток, 4·10⁶ `Do` изображения
/// DeviceGray после одной закраски X) — в оценке памяти правок: `pdf.limit` на плане.
#[test]
#[ignore]
fn calls_do_4m_packed() {
    let mut content = b"/X cs 1 scn 0 0 1 1 re f\n".to_vec();
    content.extend(b"/I Do\n".repeat(4_000_000));
    let image = b"<</Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                  /BitsPerComponent 8 /Length 1>>\nstream\n\x80\nendstream"
        .to_vec();
    let bytes = packed_page_with(&content, "/XObject <</I 30 0 R>>", &[(30, image)]);
    eprintln!("файл {} байт", bytes.len());
    let planned = timed_plan("4·10⁶ Do", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// То же с `sh` (шейдинг DeviceGray): `pdf.limit` на плане.
#[test]
#[ignore]
fn calls_sh_4m_packed() {
    let mut content = b"/X cs 1 scn 0 0 1 1 re f\n".to_vec();
    content.extend(b"/S sh\n".repeat(4_000_000));
    let shading = b"<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] \
                    /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>"
        .to_vec();
    let bytes = packed_page_with(&content, "/Shading <</S 30 0 R>>", &[(30, shading)]);
    eprintln!("файл {} байт", bytes.len());
    let planned = timed_plan("4·10⁶ sh", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Ревью безопасности А-С5: места с цветом от вызывающего, собранные интерпретатором, —
/// в той же оценке. Форма из 1,3·10⁶ `0.5 scn` (сжатая), вызвана после `/DeviceGray cs`:
/// записи мест и копия для интерпретатора — в пределе, собранное прогоном — сверх:
/// `pdf.limit` на плане (без правок потоков: пространство не переводится).
#[test]
#[ignore]
fn found_1300k_packed() {
    let content = b"/X cs 1 scn 0 0 1 1 re f /DeviceGray cs /F Do\n";
    let body = b"0.5 scn\n".repeat(1_300_000);
    let packed = ifpdf_cos::testing::zlib(&body);
    let form = format!(
        "<</Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources <<>> \
         /Filter /FlateDecode /Length {}>>",
        packed.len()
    );
    let mut stream = format!("{form}\nstream\n").into_bytes();
    stream.extend(packed);
    stream.extend(b"\nendstream");
    let bytes = packed_page_with(content, "/XObject <</F 30 0 R>>", &[(30, stream)]);
    eprintln!("файл {} байт", bytes.len());
    let planned = timed_plan("1,3·10⁶ мест", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Ревью диффа посадки 2, Б-С1 (проба ревьюера): N = 400 шейдингов, у всех g — один тип 4
/// с плоским телом около 880 КБ (сжат), f у каждого своя — 400 разных программ
/// композиции: их длина входит в новые потоки (`file_bytes`, Р15) — `pdf.limit` на плане.
#[test]
#[ignore]
fn calc_programs_400() {
    let mut body = String::from("{ ");
    body.push_str(&"dup pop ".repeat(110_000));
    body.push_str("0.8 mul 0 0 0 }");
    let mut shadings = String::new();
    let mut doc = Doc::one(b"/S0 sh", "<</Shading 5 0 R>>")
        .obj(
            31,
            &flate_dict(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                body.as_bytes(),
            ),
        )
        .obj(32, b"[/Separation /X /DeviceCMYK 31 0 R]");
    for i in 0..400u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        doc = doc.obj(
            100 + i,
            format!(
                "<</ShadingType 2 /ColorSpace 32 0 R /Coords [0 0 100 0] /Function \
                 <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N {}>>>>",
                1 + i
            )
            .as_bytes(),
        );
    }
    let bytes = doc.obj(5, format!("<<{shadings}>>").as_bytes()).bytes();
    eprintln!("файл {} байт", bytes.len());
    let planned = timed_plan("400 программ", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Поток со словарём `dict` и сжатием Flate.
fn flate_dict(dict: &str, content: &[u8]) -> Vec<u8> {
    let packed = ifpdf_cos::testing::zlib(content);
    let mut body = format!(
        "<<{dict} /Filter /FlateDecode /Length {}>>\nstream\n",
        packed.len()
    )
    .into_bytes();
    body.extend(packed);
    body.extend(b"\nendstream");
    body
}

/// Ревью диффа посадки 2, Б-С2 (проба ревьюера): f = T — стыковка из 256 частей S с узким
/// `/Encode`, S — стыковка из 2·10⁵ ссылок на одну функцию типа 2; 1 024 шейдинга с f = T.
/// Перебор частей при каждом заходе — в счёте звеньев развёртки (256 заходов × 2·10⁵ —
/// сверх 2^20: `pdf.limit`), разбор f по ссылке — один на объект: итог за 60 с.
#[test]
fn flatten_long_stitch_1024() {
    let (k, m) = (200_000usize, 256usize);
    let mut s = String::from("<</FunctionType 3 /Domain [0 1] /Bounds [");
    for i in 1..k {
        s.push_str(&format!("{} ", i as f64 / k as f64));
    }
    s.push_str("] /Encode [");
    s.push_str(&"0 1 ".repeat(k));
    s.push_str("] /Functions [");
    s.push_str(&"41 0 R ".repeat(k));
    s.push_str("]>>");
    let mut t = String::from("<</FunctionType 3 /Domain [0 1] /Bounds [");
    for i in 1..m {
        t.push_str(&format!("{} ", i as f64 / m as f64));
    }
    t.push_str("] /Encode [");
    t.push_str(&"0 0.000001 ".repeat(m - 1));
    t.push_str("0.999999 1 ] /Functions [");
    t.push_str(&"40 0 R ".repeat(m));
    t.push_str("]>>");
    let mut shadings = String::new();
    let mut doc = Doc::one(b"/S0 sh", "<</Shading 5 0 R>>")
        .obj(39, t.as_bytes())
        .obj(40, s.as_bytes())
        .obj(
            41,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
        )
        .obj(
            32,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0.8 0 0.4 0.2] /N 1>>]",
        );
    for i in 0..1024u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        doc = doc.obj(
            100 + i,
            b"<</ShadingType 2 /ColorSpace 32 0 R /Coords [0 0 100 0] /Function 39 0 R>>",
        );
    }
    let bytes = doc.obj(5, format!("<<{shadings}>>").as_bytes()).bytes();
    let planned = within(60, move || {
        timed_plan("стыковка 1024", &bytes, &convert_x()).map(|_| ())
    });
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Ревью безопасности Б-С1: 100 шейдингов с выборкой (g — тип 0), у каждого свой объект
/// f — стыковка из 256 частей: выборка каждого — 256 кусков по 1 024 отсчёта CMYK (2 МБ).
/// Отсчёты выборок в кеше композиции (около 205 МБ) — в пределе `file_bytes`, вместе с
/// записанными объектами — нет: `pdf.limit` на плане.
#[test]
#[ignore]
fn sampled_written_100() {
    let parts = 256usize;
    let mut f = String::from("<</FunctionType 3 /Domain [0 1] /Bounds [");
    for i in 1..parts {
        f.push_str(&format!("{} ", i as f64 / parts as f64));
    }
    f.push_str("] /Encode [");
    f.push_str(&"0 1 ".repeat(parts));
    f.push_str("] /Functions [");
    f.push_str(&"41 0 R ".repeat(parts));
    f.push_str("]>>");
    let g = b"<</FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] \
              /BitsPerSample 8 /Length 8>>\nstream\n\x00\x00\x00\x00\xcc\x00\x66\x33\nendstream";
    let mut shadings = String::new();
    let mut doc = Doc::one(b"/S0 sh", "<</Shading 5 0 R>>")
        .obj(31, g)
        .obj(32, b"[/Separation /X /DeviceCMYK 31 0 R]")
        .obj(
            41,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
        );
    for i in 0..100u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        doc = doc.obj(300 + i, f.as_bytes()).obj(
            100 + i,
            format!(
                "<</ShadingType 2 /ColorSpace 32 0 R /Coords [0 0 100 0] /Function {} 0 R>>",
                300 + i
            )
            .as_bytes(),
        );
    }
    let bytes = doc.obj(5, format!("<<{shadings}>>").as_bytes()).bytes();
    eprintln!("файл {} байт", bytes.len());
    let planned = timed_plan("100 выборок", &bytes, &convert_x());
    if let Err(error) = &planned {
        eprintln!("{}", error.text);
    }
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Ревью диффа посадки 2, Б-Ж3 (проба ревьюера Б): DeviceN-изображение шириной 2^60 и
/// высотой 0 — w · n · bpc переполняет u64; размеры — насыщающим умножением, `pdf.limit`.
#[test]
fn image_width_2_60() {
    let image = common::stream(
        "/Type /XObject /Subtype /Image /Width 1152921504606846976 /Height 0 \
         /BitsPerComponent 8 /ColorSpace [/DeviceN [/X /Cyan] /DeviceCMYK 6 0 R]",
        b"",
    );
    let function = common::stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ exch 0 0 0 }",
    );
    let page = Page::new(
        b"q 100 0 0 100 0 0 cm /Im Do Q",
        "<</XObject <</Im 5 0 R>>>>",
    );
    let bytes = Doc::new(vec![page])
        .obj(5, &image)
        .obj(6, &function)
        .bytes();
    let planned = timed_plan("ширина 2^60", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Решения координатора, часть 2, п. 1: предел оценки памяти правок — поле
/// `Limits::edit_memory` вызывающего; текст `pdf.limit` называет предел и чем он исчерпан.
#[test]
fn edit_memory_from_caller() {
    let resources = "<</ColorSpace <</X [/Separation /X /DeviceCMYK 6 0 R]>>>>";
    let content = "/X cs 0.5 scn 0 0 10 10 re f ".repeat(100);
    let bytes = Doc::one(content.as_bytes(), resources)
        .obj(
            6,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
        )
        .bytes();
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("файл");
    assert!(plan(&doc, &convert_x()).is_ok());
    let tight = ifpdf_inks::Limits {
        edit_memory: 4096,
        ..ifpdf_inks::Limits::default()
    };
    let error = ifpdf_inks::plan_with(&doc, &convert_x(), &tight).expect_err("предел");
    assert_eq!(error.code, "pdf.limit");
    assert!(
        error.text.contains("Limits::edit_memory limit (4096 bytes"),
        "{}",
        error.text
    );
    assert!(
        error.text.contains("exhausted: colour edits"),
        "{}",
        error.text
    );
}

/// Ревью диффа посадки 2, А-М4: общая часть `/Contents` трёх страниц — первый проход даром,
/// каждый следующий списывает её распакованный размер из общего на документ
/// `Limits::repeat_decoded`. Предел ровно на два повтора — план есть; на байт меньше —
/// `pdf.limit`, текст называет предел.
#[test]
fn repeat_decoded_shared_contents() {
    let resources = "<</ColorSpace <</X [/Separation /X /DeviceCMYK 20 0 R]>>>>";
    let content = "/X cs 0.5 scn 0 0 10 10 re f ".repeat(40);
    let page = Page::new(content.as_bytes(), resources);
    let mut doc = Doc::new(vec![page.clone(), page.clone(), page]).obj(
        20,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
    );
    for number in [5, 7] {
        doc = doc.obj(
            number,
            format!(
                "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources {resources} \
                 /Contents 4 0 R>>"
            )
            .as_bytes(),
        );
    }
    let doc =
        Document::open(Bytes::from(doc.bytes()), &ifpdf_model::Limits::default()).expect("файл");
    let size = content.len();
    let with = |repeat_decoded: usize| {
        let limits = ifpdf_inks::Limits {
            repeat_decoded,
            ..ifpdf_inks::Limits::default()
        };
        ifpdf_inks::plan_with(&doc, &convert_x(), &limits)
    };
    assert!(with(2 * size).is_ok());
    let error = with(2 * size - 1).expect_err("предел");
    assert_eq!(error.code, "pdf.limit");
    assert!(
        error.text.contains("Limits::repeat_decoded"),
        "{}",
        error.text
    );
}

/// Повторное ревью диффа посадки 2, В-Ж1 (проба `b1.py` ревьюера): форма 5 — `need` раз
/// `0.5 scn` с цветом от вызывающего (`/DeviceGray cs` перед вызовом: правок нет, места для
/// интерпретатора есть), `views` видов аннотаций, каждый — и `/XObject` страницы. Проверка
/// «вид аннотации и форма с цветом от вызывающего» ищет места потока диапазоном ключей:
/// время линейно (перебором всех мест на каждый вид — 21 с на 8·10⁵ × 5·10³).
fn views_and_needs(need: usize, views: u32) -> Vec<u8> {
    let names: String = (0..views)
        .map(|k| format!("/A{k} {} 0 R ", 10 + k))
        .collect();
    let annots: String = (0..views).map(|k| format!("{} 0 R ", 20_000 + k)).collect();
    let page = Page::new(
        b"/CS0 cs 0.5 scn 0 0 10 10 re f /DeviceGray cs /F Do /A0 Do",
        &format!(
            "<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>> /XObject <</F 5 0 R {names}>>>>"
        ),
    )
    .extra(&format!(" /MediaBox [0 0 100 100] /Annots [{annots}]"));
    let packed = ifpdf_cos::testing::zlib(&b"0.5 scn\n".repeat(need));
    let mut form = format!(
        "<</Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>> \
         /Filter /FlateDecode /Length {}>>\nstream\n",
        packed.len()
    )
    .into_bytes();
    form.extend(packed);
    form.extend(b"\nendstream");
    let mut doc = Doc::new(vec![page]).obj(5, &form);
    for k in 0..views {
        doc = doc
            .obj(
                10 + k,
                b"<</Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 12>>\nstream\n\
                  0 0 1 1 re f\nendstream",
            )
            .obj(
                20_000 + k,
                format!(
                    "<</Type /Annot /Subtype /Square /Rect [0 0 1 1] /AP <</N {} 0 R>>>>",
                    10 + k
                )
                .as_bytes(),
            );
    }
    doc.bytes()
}

/// В-Ж1 (тяжёлая, release): 10⁵ мест × 10³ видов и 8·10⁵ × 10⁴ — правка проходит, время
/// растёт с размером входа (числа — в выводе), большой случай — в пределах 10 с (перебором
/// — около 43 с).
#[test]
#[ignore]
fn views_times_needs_linear() {
    let mut times = Vec::new();
    for (need, views) in [(100_000, 1_000), (800_000, 10_000)] {
        let bytes = views_and_needs(need, views);
        let size = bytes.len();
        let seconds = within(10, move || {
            let started = Instant::now();
            let edited = edit(&bytes, &convert_x());
            (
                started.elapsed().as_secs_f64(),
                edited.map(|_| ()).map_err(|e| e.code),
            )
        });
        assert_eq!(seconds.1, Ok(()), "{need} × {views}");
        eprintln!("{need} × {views}: файл {size} байт, {:.2} с", seconds.0);
        times.push(seconds.0);
    }
    eprintln!("отношение времени {:.1}", times[1] / times[0].max(1e-3));
}

/// One overprint rule over path fills (brief S1-73-P3, B5).
fn overprint_fills() -> Vec<ifpdf_inks::parts::Rule> {
    let mut change = ifpdf_inks::parts::Change::default();
    change.overprint = Some(true);
    vec![ifpdf_inks::parts::Rule {
        select: ifpdf_inks::parts::Select::new(
            [ifpdf_inks::parts::Side::PathFill].into_iter().collect(),
            ifpdf_inks::parts::Layers::All,
        ),
        change,
    }]
}

/// `n` pages, each calls form 3000 without own `/Resources`, which fills.
fn form_without_resources_on(n: usize) -> Vec<u8> {
    let page = Page::new(b"0 0 0 1 k /F Do", "<</XObject <</F 3000 0 R>>>>");
    Doc::new(vec![page; n])
        .obj(3000, &common::form(b"0 0 50 50 re f", "", ""))
        .bytes()
}

/// Brief S1-73-P3, D4 (B5): one form without own `/Resources` on 1 000 pages with an
/// overprint edit. Each page holds the place (ISO 32000-2 §7.8.3), so the plan edits the form
/// stream once and writes the new name into all 1 000 page dictionaries. With `edit_memory`
/// between the one-page pass and the 1 000-page pass, the meter refuses with `pdf.limit`
/// while counting the places' holders, without a panic.
#[test]
fn form_without_resources_on_1000_pages() {
    use ifpdf_inks::parts::{apply, memory_probe, plan as parts_plan};
    let rules = overprint_fills();
    let bytes = form_without_resources_on(1000);
    let mut doc = support::open(&bytes);
    let planned = parts_plan(&doc, &rules, &ifpdf_inks::Limits::default()).expect("plan");
    assert_eq!(planned.report().streams, 1, "one stream edit");
    let applied = apply(&mut doc, &planned, &ifpdf_model::EditOptions::default()).expect("apply");
    let written: std::collections::BTreeSet<_> = applied.objects.iter().copied().collect();
    for index in 0..1000 {
        let id = ifpdf_model::ObjId::new(Doc::page_object(index), 0);
        assert!(written.contains(&id), "page {index} dictionary edited");
    }
    let probe = |bytes: &[u8]| {
        memory_probe(
            &support::open(bytes),
            &rules,
            &ifpdf_inks::Limits::default(),
            &mut || {},
        )
        .expect("probe")
    };
    let one = probe(&form_without_resources_on(1));
    let all = probe(&bytes);
    assert!(
        all.pass_end > one.pass_peak,
        "holders grow: {} > {}",
        all.pass_end,
        one.pass_peak
    );
    let limits = ifpdf_inks::Limits {
        edit_memory: one.pass_peak + (all.pass_end - one.pass_peak) / 2,
        ..ifpdf_inks::Limits::default()
    };
    let error = within(60, move || {
        parts_plan(&support::open(&bytes), &rules, &limits)
            .err()
            .map(|e| (e.code.into_owned(), e.text))
    })
    .expect("limit");
    assert_eq!(error.0, "pdf.limit", "{}", error.1);
    assert!(error.1.contains("edit_memory"), "{}", error.1);
    eprintln!(
        "one page: pass peak {} B; 1 000 pages: pass end {} B; refusal: {}",
        one.pass_peak, all.pass_end, error.1
    );
}

/// Walk of `bytes` (entries up to 10⁶) with a fresh budget: result and seconds.
fn timed_walk(bytes: &[u8]) -> (Result<ifpdf_inks::walk::Walk, ifpdf_inks::Error>, f64) {
    let limits = ifpdf_model::Limits {
        entries: 1_000_000,
        ..ifpdf_model::Limits::default()
    };
    let doc = Document::open(Bytes::from(bytes.to_vec()), &limits).expect("файл");
    let started = Instant::now();
    let walked = ifpdf_inks::walk::walk(&doc, &mut ifpdf_inks::plan::Budget::default());
    (walked, started.elapsed().as_secs_f64())
}

/// Security review of `ef48b958` (S1-50 C5b): 6 000 NChannels with a CMYK `/Process`, each
/// with its names array and `/Colorants` in one object, give 12 000 places to drop
/// `/Components` names from and about 30 000 containers; one pass over the containers, not
/// one per place (before: 12 000 passes, 3.6·10⁸ container visits).
#[test]
fn bomb_nchannel_process_places_one_pass() {
    let count = 6_000u32;
    let spaces: String = (0..count)
        .map(|k| {
            format!(
                "/C{k} [/DeviceN [/S{k} /Cy] /DeviceCMYK 100 0 R <</Subtype /NChannel /Process \
                 <</ColorSpace /DeviceCMYK /Components [/Cy /Ma /Ye /Bk]>> /Colorants <</S{k} \
                 [/Separation /S{k} /DeviceCMYK 100 0 R] /Cy [/Separation /Cy /DeviceCMYK 100 0 \
                 R]>>>>] "
            )
        })
        .collect();
    let bytes = Doc::one(b"0 0 10 10 re f", "<</ColorSpace 5 0 R>>")
        .obj(5, format!("<<{spaces}>>").as_bytes())
        .obj(
            100,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>",
        )
        .bytes();
    let (walked, seconds) = timed_walk(&bytes);
    let walked = walked.expect("обход");
    eprintln!("{count} NChannel: {seconds:.2} s");
    // `/Cy` (place 0) leaves every names array and `/Colorants`; the spots stay.
    assert!(
        walked
            .containers
            .iter()
            .all(|c| !c.names.contains(&b"Cy".to_vec()))
    );
    let spots = walked
        .containers
        .iter()
        .filter(|c| c.names.iter().any(|n| n.starts_with(b"S")))
        .count();
    assert!(spots >= count as usize, "{spots}");
    assert!(seconds < 5.0, "{seconds:.2} s");
}

/// Security review of `ef48b958` (S1-50 C5b): 2 000 DeviceN share NChannel attributes
/// `7 0 R` whose `/Process` holds `/Components` of 10⁵ names. They are read once, charged to
/// the walk budget (before: an uncharged copy of the attributes per DeviceN, 2·10⁸ names).
#[test]
fn bomb_shared_attributes_components_once() {
    let mut attributes =
        b"<</Subtype /NChannel /Process <</ColorSpace /DeviceRGB /Components ".to_vec();
    attributes.extend(big_names(100_000));
    attributes.extend(b">>>>");
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").obj(7, &attributes).obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
    );
    for k in 0..2_000u32 {
        doc = doc.obj(1000 + k, b"[/DeviceN [/A] /DeviceGray 100 0 R 7 0 R]");
    }
    let (walked, seconds) = timed_walk(&doc.bytes());
    eprintln!("2 000 DeviceN, shared attributes: {seconds:.2} s");
    walked.expect("обход");
    assert!(seconds < 5.0, "{seconds:.2} s");
}
