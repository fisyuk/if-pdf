//! Бриф S1-49, посадка 2: `/DefaultGray`, `/DefaultCMYK` в интерпретаторе (ISO 32000-2
//! §8.6.5.6). «Замена один раз» — модульно (`Options::unavailable` посадки 2 S1-43 в `main`
//! ещё нет; рендер-тест с ним — первой посадкой S1-49 после неё).

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{ColorSpace, DefaultKey, Flow, Options, Paint, PaintKind, Sink};

/// Страница: ресурсы `/ColorSpace << cs >>` и содержимое; объекты `extra` — с 10.
fn page(cs: &str, content: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.insert(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
    objects.insert(
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /ColorSpace << \
             {cs} >> >> /Contents 4 0 R >>"
        )
        .into_bytes(),
    );
    objects.insert(4, common::stream(b"", content.as_bytes()));
    objects.insert(
        5,
        common::stream(
            b"/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{}",
        ),
    );
    for (n, body) in extra {
        objects.insert(*n, body.clone());
    }
    common::build(&objects, b"")
}

const DN4: &str = "[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK 5 0 R]";

/// Пространства заливки нарисованных путей.
#[derive(Default)]
struct Fills(Vec<Arc<ColorSpace>>);

impl Sink for Fills {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { .. } = &paint.kind {
            self.0.push(paint.state.fill.space.clone());
        }
        Flow::Continue
    }
}

fn fills(bytes: &[u8]) -> (ifpdf_content::Outcome, Vec<Arc<ColorSpace>>) {
    let doc = common::open(bytes);
    let interpreter = ifpdf_content::Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница").expect("страница");
    let mut sink = Fills::default();
    let outcome = interpreter.run(&page, &mut sink).expect("прогон");
    (outcome, sink.0)
}

#[test]
fn substitution_happens_once() {
    // `0 0 0 1 k` при `/DefaultCMYK` DeviceN с запасным DeviceCMYK: заливка — это DeviceN, а
    // его запасное — DeviceCMYK: пространство в роли `/DefaultCMYK` второй раз не заменяется
    // (Ж6 повторного ревью; решение координатора 7) — при выбранном запасном рисуется
    // DeviceCMYK, цикла нет.
    let (_, spaces) = fills(&page(
        &format!("/DefaultCMYK {DN4}"),
        "0 0 0 1 k 0 0 10 10 re f",
        &[],
    ));
    let [space] = spaces.as_slice() else {
        panic!("одна заливка: {spaces:?}");
    };
    match &**space {
        ColorSpace::DeviceN {
            names, alternate, ..
        } => {
            assert_eq!(names.len(), 4);
            assert!(
                matches!(**alternate, ColorSpace::DeviceCMYK),
                "{alternate:?}"
            );
        }
        other => panic!("не DeviceN: {other:?}"),
    }
    // `/DefaultGray` Separation: `0.5 g` — оттенок, запасное DeviceCMYK не тронуто.
    let (_, spaces) = fills(&page(
        "/DefaultGray [/Separation /SpotA /DeviceCMYK 5 0 R]",
        "0.5 g 0 0 10 10 re f",
        &[],
    ));
    assert!(
        matches!(&*spaces[0], ColorSpace::Separation { alternate, .. }
            if matches!(**alternate, ColorSpace::DeviceCMYK)),
        "{spaces:?}"
    );
}

#[test]
fn explicit_device_n_default_refused() {
    // Тот же DeviceN явно (`/X cs`) на странице с ним же в `/DefaultCMYK`: запасное
    // заменилось бы на DeviceN (§8.6.6.4 не допускает); gs `cs` не исполняет и жалуется
    // (шаг 0, `k_dn4`) — случай (4) правила четырёх случаев: «Илья».
    let (outcome, _) = fills(&page(
        &format!("/DefaultCMYK {DN4} /X {DN4}"),
        "/X cs 0.2 0.4 0.6 0.1 scn 0 0 10 10 re f",
        &[],
    ));
    assert!(
        outcome
            .repairs
            .iter()
            .any(|w| w.text.starts_with("default_space (/DefaultCMYK")),
        "{:?}",
        outcome.repairs
    );
}

#[test]
fn applied_profiles_listed() {
    // `Outcome::default_applied` — ICCBased и CalGray, раз на пространство; Separation,
    // DeviceN, Device* — нет.
    let icc = (
        10,
        common::stream(
            b"/N 4",
            include_bytes!("../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
        ),
    );
    let (outcome, _) = fills(&page(
        "/DefaultCMYK [/ICCBased 10 0 R] /DefaultGray [/CalGray << /WhitePoint [0.9505 1 \
         1.089] >>]",
        "0 0 0 1 k 0 0 10 10 re f 0.2 0 0 0 k 0 0 10 10 re f 0.5 g 0 0 10 10 re f",
        &[icc],
    ));
    let keys: Vec<DefaultKey> = outcome.default_applied.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, [DefaultKey::Cmyk, DefaultKey::Gray]);
    for cs in [
        format!("/DefaultCMYK {DN4}"),
        "/DefaultGray [/Separation /SpotA /DeviceCMYK 5 0 R]".into(),
        "/DefaultCMYK /DeviceCMYK /DefaultGray /DeviceGray".into(),
    ] {
        let (outcome, _) = fills(&page(&cs, "0 0 0 1 k 0 0 10 10 re f 0 g 0 0 1 1 re f", &[]));
        assert!(outcome.default_applied.is_empty(), "{cs}");
    }
}

#[test]
fn broken_default_refusal_text() {
    // Негодный `/Default*` — отказ «Илья» `default_space` раз на контекст (бриф S1-49,
    // посадка 2). Пространство не того вида (Lab как `/DefaultGray`) — с замеренной жалобой
    // gs «Invalid DefaultGray…» (§5); не пространство вовсе (`[/Separation /SpotA]`) — без
    // неё: gs там молчит и рисует как без него (ревью диффа посадки 2, М5).
    let refusals = |cs: &str, content: &str| -> Vec<String> {
        let (outcome, _) = fills(&page(cs, content, &[]));
        outcome
            .repairs
            .iter()
            .filter(|w| w.text.starts_with("default_space (/Default"))
            .map(|w| w.text.clone())
            .collect()
    };
    let complaint = "gs reports that the default space is invalid and skipped";
    let lab = refusals(
        "/DefaultGray [/Lab << /WhitePoint [0.9505 1 1.089] >>]",
        "0.5 g 0 0 10 10 re f",
    );
    assert!(
        matches!(lab.as_slice(), [text] if text.contains(complaint)),
        "{lab:?}"
    );
    let short = refusals(
        "/DefaultCMYK [/Separation /SpotA]",
        "0 0 0 1 k 0 0 10 10 re f",
    );
    assert!(
        matches!(short.as_slice(), [text]
            if text.starts_with("default_space (/DefaultCMYK") && !text.contains("gs complains")),
        "{short:?}"
    );
}
