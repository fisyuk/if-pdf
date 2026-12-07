//! Бомбы работы сведения (ревью диффа П1а, С1): работа на враждебном входе растёт
//! ~линейно по его размеру. Порог — отношение, а не секунды (как `bomb_walk_warnings_
//! rename_convert` S1-51): время входа размера 8n меньше 24 × время входа размера n тем же
//! заходом. Линейная работа — ~8× (с логарифмом деревьев, промахами кеша и вытеснением
//! долгого прогона под нагрузкой — до ~12×), квадратичная — ~64× (замеры —
//! `measurements.md`, «Правки ревью диффа П1а»); порог — вдвое выше линейной и больше чем
//! вдвое ниже квадратичной. После разогрева большим входом прогоны малого и большого
//! чередуются, время каждого — наименьшее из трёх; бомбы файла идут по одной (замок),
//! чтобы соседние тесты не мешали замеру.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::{obj, params, single};
use ifpdf_model::{Bytes, Document, Object};

const OPAQUE: &str = "0 0 0 1 k 10 10 50 50 re f";

static SERIAL: Mutex<()> = Mutex::new(());

fn open(objects: &[Vec<u8>]) -> Document {
    Document::open(
        Bytes::from(ifpdf_cos::testing::document(objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("синтетика")
}

/// How long one run of `run` on a fresh document of `objects` takes: [`wall`] or [`cpu`].
type Clock = fn(&[Vec<u8>], &dyn Fn(&mut Document)) -> Duration;

/// Wall-clock time of `run`.
fn wall(objects: &[Vec<u8>], run: &dyn Fn(&mut Document)) -> Duration {
    let mut doc = open(objects);
    let started = Instant::now();
    run(&mut doc);
    started.elapsed()
}

/// CPU time of the test thread in `run` (`cpu_time`): other processes loading the machine
/// do not count (brief S1-81-P3). The run repeats on fresh documents until the sample
/// reaches `cpu_time::FLOOR`, so a coarse clock cannot read 0. The document is returned: it
/// is dropped outside the measurement.
fn cpu(objects: &[Vec<u8>], run: &dyn Fn(&mut Document)) -> Duration {
    let run = |mut doc: Document| {
        run(&mut doc);
        doc
    };
    cpu_time::per_run(|| open(objects), run).0
}

/// Время `run` на свежем документе из `objects`, по `clock`.
fn timed(objects: &[Vec<u8>], run: &impl Fn(&mut Document), clock: Clock) -> f64 {
    clock(objects, run).as_secs_f64()
}

/// Работа `run` на входе `build(n)` растёт ~линейно: размер 8n — меньше 24 × размер n.
fn linear(name: &str, n: u32, build: impl Fn(u32) -> Vec<Vec<u8>>, run: impl Fn(&mut Document)) {
    linear_by(wall, name, n, build, run);
}

/// [`linear`] with the time of each run measured by `clock`.
fn linear_by(
    clock: Clock,
    name: &str,
    n: u32,
    build: impl Fn(u32) -> Vec<Vec<u8>>,
    run: impl Fn(&mut Document),
) {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let small_input = build(n);
    let large_input = build(8 * n);
    // Разогрев: память под большой вход уже взята у системы.
    timed(&large_input, &run, clock);
    let (mut small, mut large) = (f64::INFINITY, f64::INFINITY);
    for _ in 0..3 {
        small = small.min(timed(&small_input, &run, clock));
        large = large.min(timed(&large_input, &run, clock));
    }
    let ratio = large / small;
    eprintln!(
        "{name}: n = {n} — {small:.3} с, 8n = {} — {large:.3} с, отношение {ratio:.2}",
        8 * n
    );
    assert!(
        ratio < 24.0,
        "{name}: работа не линейна: n = {n} — {small:.3} с, 8n — {large:.3} с"
    );
}

/// С1 (а): `n` непечатных аннотаций с общим прозрачным видом и `n` всплывающих при них —
/// все снимаются; запись снятия — одна перезапись `/Annots` страницы, а не правка массива
/// на каждую.
#[test]
fn bomb_dropped_annotations() {
    let build = |n: u32| {
        let view = 5 + 2 * n;
        let annots: Vec<String> = (0..2 * n).map(|i| format!("{} 0 R", 5 + i)).collect();
        let mut objects = single(
            "",
            &format!("/Annots [{}]", annots.join(" ")),
            OPAQUE,
            Vec::new(),
        );
        for i in 0..n {
            let markup = 5 + 2 * i;
            objects.push(obj(&format!(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /Popup {} 0 R \
                 /AP << /N {view} 0 R >> >>",
                markup + 1
            )));
            objects.push(obj(&format!(
                "<< /Type /Annot /Subtype /Popup /Rect [60 10 90 40] /Parent {markup} 0 R >>"
            )));
        }
        objects.push(common::form(
            &format!("<< /ExtGState << /G {} 0 R >> >>", view + 1),
            "/G gs 0 0 0 1 k 0 0 40 40 re f",
        ));
        objects.push(obj("<< /Type /ExtGState /ca 0.5 >>"));
        objects
    };
    linear("снятие аннотаций", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("сведение");
        assert!(!report.dropped_annotations.is_empty());
        let page = doc.page(1).expect("страница").expect("страница читается");
        assert!(page.dict().get(b"Annots").is_none(), "сняты все");
    });
}

/// С1 (б): 20 непечатных аннотаций с общим словарём состояний `/AP /N` из `n` потоков —
/// перечень потоков вида без повторов множеством, а не поиском по списку.
#[test]
fn bomb_appearance_states() {
    const ANNOTATIONS: u32 = 20;
    let build = |n: u32| {
        let states = 5 + ANNOTATIONS;
        let annots: Vec<String> = (0..ANNOTATIONS).map(|i| format!("{} 0 R", 5 + i)).collect();
        let mut objects = single(
            "",
            &format!("/Annots [{}]", annots.join(" ")),
            OPAQUE,
            Vec::new(),
        );
        for _ in 0..ANNOTATIONS {
            objects.push(obj(&format!(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /AP << /N {states} 0 R >> >>"
            )));
        }
        let entries: Vec<String> = (0..n)
            .map(|i| format!("/S{i} {} 0 R", states + 1 + i))
            .collect();
        objects.push(obj(&format!("<< {} >>", entries.join(" "))));
        for _ in 0..n {
            objects.push(common::form("<< >>", OPAQUE));
        }
        objects
    };
    linear("состояния вида", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("сведение");
        assert!(report.neutralized.is_empty() && report.dropped_annotations.is_empty());
    });
}

/// С1 (в): `n` состояний с `/Font` — ссылкой на один массив из 5n элементов — и `n` форм
/// с `/Group` — ссылкой на один словарь из 5n пар: из массива берётся первый элемент, из
/// словаря — `/S`, без копии всего объекта на каждое место.
#[test]
fn bomb_resolved_font_and_group() {
    let build = |n: u32| {
        let states: Vec<String> = (0..n)
            .map(|i| format!("/G{i} << /Font 5 0 R /LW 1 >>"))
            .collect();
        let forms: Vec<String> = (0..n).map(|i| format!("/F{i} {} 0 R", 8 + i)).collect();
        let mut objects = single(
            "",
            &format!(
                "/Resources << /ExtGState << {} >> /XObject << {} >> >>",
                states.join(" "),
                forms.join(" ")
            ),
            OPAQUE,
            Vec::new(),
        );
        let numbers: Vec<String> = (0..5 * n).map(|i| i.to_string()).collect();
        objects.push(obj(&format!("[6 0 R {}]", numbers.join(" "))));
        objects.push(obj(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        ));
        let pairs: Vec<String> = (0..5 * n).map(|i| format!("/K{i} {i}")).collect();
        objects.push(obj(&format!("<< /S /Transparency {} >>", pairs.join(" "))));
        for _ in 0..n {
            objects.push(ifpdf_cos::testing::stream_object(
                OPAQUE.as_bytes(),
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Group 7 0 R",
            ));
        }
        objects
    };
    linear("ссылки /Font и /Group", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("сведение");
        assert!(!report.neutralized.is_empty());
    });
}

/// Сверх ревью (тот же изъян, что С1 (в)): `n` заливок прямым узором-шейдингом (номера у
/// узора нет — память по номеру не помогает), его `/ExtGState` — ссылка на словарь из n
/// пар: суждение о прозрачности читает ключи, словарь не копируется.
#[test]
fn bomb_direct_shading_pattern_state() {
    let build = |n: u32| {
        let content = "/Pattern cs /P scn 0 0 10 10 re f\n".repeat(n as usize);
        let mut objects = single(
            "",
            "/Resources << /Pattern << /P << /Type /Pattern /PatternType 2 /Shading << \
             /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function << \
             /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >> >> \
             /ExtGState 5 0 R >> >> >>",
            &content,
            Vec::new(),
        );
        let pairs: Vec<String> = (0..n).map(|i| format!("/K{i} {i}")).collect();
        objects.push(obj(&format!("<< /ca 1 {} >>", pairs.join(" "))));
        objects
    };
    linear("прямой узор-шейдинг", 3_000, build, |doc| {
        let detection = ifpdf_flatten::detect(doc, 0, &common::limits()).expect("обнаружение");
        assert!(!detection.transparent());
    });
}

/// Повторное ревью П1а, Н1: прямые `/Resources` страницы с прямым `/ExtGState` из `n`
/// записей `<< /ca 0.5 >>` — `n` правок одного держателя с путём `/Resources /ExtGState
/// /Gi`: промежуточные словари правятся на месте, без копии на каждую правку.
/// The time is the CPU time of the test thread ([`cpu`], brief S1-81-P3).
#[test]
fn bomb_direct_ext_g_state_entries() {
    let build = |n: u32| {
        let states: Vec<String> = (0..n).map(|i| format!("/G{i} << /ca 0.5 >>")).collect();
        single(
            "",
            &format!("/Resources << /ExtGState << {} >> >>", states.join(" ")),
            OPAQUE,
            Vec::new(),
        )
    };
    linear_by(cpu, "прямой /ExtGState", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("сведение");
        assert!(report.pages.is_empty() && !report.neutralized.is_empty());
        let page = doc.page(1).expect("страница").expect("страница читается");
        let Some(Object::Dict(resources)) = page.dict().get(b"Resources") else {
            panic!("прямые /Resources");
        };
        let Some(Object::Dict(states)) = resources.get(b"ExtGState") else {
            panic!("прямой /ExtGState");
        };
        assert!(
            states
                .iter()
                .all(|(_, state)| state.as_dict().and_then(|s| s.get(b"ca"))
                    == Some(&Object::Int(1))),
            "все /ca нейтрализованы"
        );
    });
}

/// Повторное ревью П1а, Н1 (вариант Ср2): косвенный `/Annots` из `n` прямых аннотаций
/// `/CA 0.5` и одной снимаемой — правки массива переходят в страницу с путём `/Annots i`:
/// массив не копируется на каждую правку.
#[test]
fn bomb_direct_annotations_in_rewritten_annots() {
    let build = |n: u32| {
        let annotation = "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
                          /AP << /N 6 0 R >> >>";
        let annots: Vec<&str> = (0..n).map(|_| annotation).collect();
        single(
            "",
            "/Annots 5 0 R",
            OPAQUE,
            vec![
                obj(&format!("[{} 7 0 R]", annots.join(" "))),
                common::form("<< >>", "0 0 0 1 k 0 0 40 40 re f"),
                obj(
                    "<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 0 /AP << /N 8 0 R >> >>",
                ),
                common::form(
                    "<< /ExtGState << /G 9 0 R >> >>",
                    "/G gs 0 0 0 1 k 0 0 40 40 re f",
                ),
                obj("<< /Type /ExtGState /ca 0.5 >>"),
            ],
        )
    };
    linear(
        "прямые аннотации в косвенном /Annots",
        1_000,
        build,
        |doc| {
            let report =
                ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("сведение");
            assert_eq!(report.dropped_annotations.len(), 1);
            let page = doc.page(1).expect("страница").expect("страница читается");
            let Some(Object::Array(items)) = page.dict().get(b"Annots") else {
                panic!("прямой /Annots");
            };
            assert!(
                items
                    .iter()
                    .all(|item| item.as_dict().and_then(|a| a.get(b"CA")) == Some(&Object::Int(1))),
                "все /CA нейтрализованы, снимаемая снята"
            );
        },
    );
}
