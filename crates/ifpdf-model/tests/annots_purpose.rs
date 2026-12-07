//! Режим чтения аннотаций (бриф S1-57, П1 шаг 1, Т4): `Annotation::shown()` при печати и
//! на экране против замера gs 10.08.0 `pdfwrite` (`measurements.md` S1-57 §1 пп. 3–4,
//! §3 п. 1); путь печати — `annotations()` = `annotations_for(Print)`.
#[path = "../../ifpdf-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

use ifpdf_model::{Bytes, Document, ErrorKind, Limits, Purpose};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("вход открывается")
}

/// `shown()` аннотаций страницы 1 по порядку `/Annots`.
fn shown(doc: &Document, purpose: Purpose) -> Vec<bool> {
    let page = doc.page(1).expect("страница").expect("читается");
    page.annotations_for(purpose)
        .expect("аннотации")
        .value
        .iter()
        .map(|a| a.shown())
        .collect()
}

/// Видимость по замеру gs для `/F` входа `flags` (`/F 4`, `0`, `6`, `36`, нет, `5`, `260`):
/// печать — §1 п. 3 (впечатаны `/F 4`, `36`, `5`, `260`), экран — §1 п. 4 (`/F 0`, нет,
/// `4`, `5`, `260`).
const GS_PRINT: [bool; 7] = [true, false, false, true, false, true, true];
const GS_VIEW: [bool; 7] = [true, true, false, false, true, true, true];

#[test]
fn flags_matrix_matches_gs() {
    let input = inputs::flags_with(false);
    let doc = open(&input.bytes);
    for (purpose, gs) in [(Purpose::Print, GS_PRINT), (Purpose::View, GS_VIEW)] {
        let got = shown(&doc, purpose);
        // `Square` 1–7, затем `Widget` 8–14 — одна и та же матрица.
        let expected: Vec<bool> = gs.iter().chain(gs.iter()).copied().collect();
        assert_eq!(got, expected, "{purpose:?}");
    }
    // `annotations()` — режим печати.
    let page = doc.page(1).unwrap().unwrap();
    let plain: Vec<bool> = page
        .annotations()
        .unwrap()
        .value
        .iter()
        .map(|a| a.shown())
        .collect();
    let expected: Vec<bool> = GS_PRINT.iter().chain(GS_PRINT.iter()).copied().collect();
    assert_eq!(plain, expected, "annotations()");
}

/// §3 п. 1: всплывающие без родителя — 1 без `/Open`, 2 `/Open false`, 3 `/Open true`,
/// 4 `/F 0 /Open true`. Печать — только 3; экран — 3 и 4.
#[test]
fn popups_match_gs() {
    let doc = open(&inputs::popup().bytes);
    assert_eq!(
        shown(&doc, Purpose::Print),
        [false, false, true, false],
        "печать"
    );
    assert_eq!(
        shown(&doc, Purpose::View),
        [false, false, true, true],
        "экран"
    );
}

/// Путь печати: `annotations()` и `annotations_for(Print)` — те же поля и предупреждения;
/// `shown()` при печати = `printed()`. Экран `printed()` не меняет.
#[test]
fn print_path_is_annotations() {
    for input in [
        inputs::flags_with(false),
        inputs::popup(),
        inputs::types(),
        inputs::pairs(),
        inputs::widgets(),
    ] {
        let doc = open(&input.bytes);
        let page = doc.page(1).unwrap().unwrap();
        let plain = page.annotations().unwrap();
        let print = page.annotations_for(Purpose::Print).unwrap();
        let view = page.annotations_for(Purpose::View).unwrap();
        assert_eq!(plain.warnings, print.warnings);
        assert_eq!(plain.value.len(), print.value.len());
        for ((a, b), v) in plain.value.iter().zip(&print.value).zip(&view.value) {
            assert_eq!(format!("{a:?}"), format!("{b:?}"));
            assert_eq!(a.shown(), a.printed());
            assert_eq!(v.printed(), a.printed());
        }
    }
}

/// Проверка виджета без `/FT` или `/T` — у видимых в своём режиме: `/F 36` (NoView +
/// Print) — отказ при печати, на экране невидим и читается; `/F 0` — наоборот.
#[test]
fn widget_check_follows_purpose() {
    let widget = |flags: u32| {
        let mut d = inputs::Doc::new();
        let ap = d.ap(1, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Widget /Rect [10 10 30 30] /F {flags} \
                 /AP << /N {ap} 0 R >> >>"
            ),
            "Widget",
            Some(1),
            true,
        );
        d.build("")
    };
    let doc = open(&widget(36).bytes);
    let page = doc.page(1).unwrap().unwrap();
    let error = page.annotations_for(Purpose::Print).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    let view = page.annotations_for(Purpose::View).unwrap();
    assert!(!view.value[0].shown());
    let doc = open(&widget(0).bytes);
    let page = doc.page(1).unwrap().unwrap();
    assert!(!page.annotations_for(Purpose::Print).unwrap().value[0].shown());
    let error = page.annotations_for(Purpose::View).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
}
