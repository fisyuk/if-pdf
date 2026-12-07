//! A2: правила контракта сверх строк таблиц — предупреждения открытия, границы
//! номеров страниц, ленивые предупреждения общих объектов.
mod common;

use common::{BOXES, MARK, build, objects, open, run, stream};
use ifpdf_model::{Category, Document, ObjId, Warning};

/// Две страницы с общим `/Resources 5 0 R`, где ключ повторяется; корень без `/Type`,
/// у страницы 4 повтор `/Rotate`.
fn shared() -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Resources 5 0 R /Contents 6 0 R >>",
        ),
        (
            4,
            "<< /Type /Page /Parent 2 0 R /Rotate 90 /Rotate 180 /Resources 5 0 R /Contents 6 0 R >>",
        ),
        (
            5,
            "<< /ExtGState << /G0 << /ca 0.5 >> >> /ExtGState << /G1 << /ca 0.2 >> >> >>",
        ),
    ]);
    list.push((6, stream("", MARK)));
    build("1.7", &list, "", &[])
}

fn codes(warnings: &[Warning]) -> Vec<(&'static str, Option<ObjId>)> {
    warnings
        .iter()
        .map(|warning| (warning.code, warning.object))
        .collect()
}

#[test]
fn open_warnings_are_the_same_for_the_same_bytes_and_do_not_change() {
    let bytes = shared();
    let first = open(&bytes).unwrap();
    let second = open(&bytes).unwrap();
    assert_eq!(first.warnings(), second.warnings());
    assert_eq!(
        codes(first.warnings()),
        [
            ("pdf.page_tree", Some(ObjId::new(2, 0))),
            ("pdf.duplicate_key", Some(ObjId::new(4, 0))),
        ]
    );
    let before = first.warnings().to_vec();
    for number in [2, 1, 2] {
        let page = first.page(number).unwrap().unwrap();
        for kind in BOXES {
            page.effective(kind).unwrap();
        }
        page.resources().entries(Category::ExtGState).unwrap();
    }
    first.output_intents().unwrap();
    let _ = run(&bytes);
    assert_eq!(first.warnings(), before.as_slice());
    // Предупреждение повтора ключа объекта, прочитанного при открытии, — только в
    // `warnings()` открытия, не в шаге страницы.
    let page = first.page(2).unwrap().unwrap();
    assert_eq!(page.rotate(), 90);
    assert!(
        page.warnings()
            .iter()
            .all(|warning| warning.object != Some(ObjId::new(4, 0))),
        "{:?}",
        page.warnings()
    );
}

#[test]
fn pages_outside_one_to_count_are_none() {
    let document = open(&shared()).unwrap();
    assert_eq!(document.page_count(), 2);
    assert!(document.page(0).is_none());
    assert!(document.page(3).is_none());
    assert!(document.page(usize::MAX).is_none());
    assert!(document.page(1).is_some());
    assert!(document.page(2).is_some());
}

/// Общий `/Resources` с повтором ключа даёт `pdf.duplicate_key` в `Page::warnings()`
/// обеих страниц при любом порядке и повторе вызовов: модель не хранит, что уже
/// отдано.
#[test]
fn a_shared_object_reports_its_warnings_on_every_page() {
    let bytes = shared();
    let check = |document: &Document, number: usize| {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!(
            codes(page.warnings()),
            [("pdf.duplicate_key", Some(ObjId::new(5, 0)))],
            "страница {number}"
        );
    };
    for order in [[1, 2, 1, 2], [2, 1, 2, 1], [2, 2, 1, 1]] {
        let document = open(&bytes).unwrap();
        for number in order {
            check(&document, number);
        }
    }
    // Ленивые вызовы над тем же словарём отдают предупреждение тоже: каждый — своё.
    let document = open(&bytes).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let entries = page.resources().entries(Category::ExtGState).unwrap();
    assert!(entries.warnings.is_empty(), "{:?}", entries.warnings);
    let read = document
        .page(2)
        .unwrap()
        .unwrap()
        .resources()
        .lookup(Category::ExtGState, b"G0")
        .unwrap();
    assert!(read.warnings.is_empty());
    assert!(read.value.is_some());
}
