//! Бриф S1-31, шаг 1 (Р3): `Resources::id` и `Page::holder` называют, где лежит
//! словарь ресурсов и словарь страницы. Остальные пути проходит A1 в
//! `ifpdf-content/tests/foreign.rs`.
mod common;

use common::{MARK, open, pdf, stream};
use ifpdf_model::ObjId;

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// Унаследованный прямой `/Resources` узла 2: словарь лежит в узле, сам он не объект.
#[test]
fn inherited_direct_resources_live_in_the_node() {
    let content = stream("", MARK);
    let bytes = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /Resources << /ExtGState << >> >> >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>",
        ),
        (4, &content),
    ]);
    let doc = open(&bytes).expect("файл открывается");
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    assert_eq!(page.id(), Some(id(3)));
    assert_eq!(page.holder(), id(3));
    assert!(!page.dict().contains_key(b"Resources"));
    let resources = page.resources();
    assert_eq!(resources.id(), None);
    assert_eq!(resources.holder(), Some(id(2)));
    assert!(resources.dict().contains_key(b"ExtGState"));
}

/// `/Resources 5 0 R` у страницы: словарь — сам объект 5, `id` равен `holder`.
#[test]
fn referenced_resources_are_their_own_object() {
    let content = stream("", MARK);
    let bytes = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources 5 0 R /Contents 4 0 R >>",
        ),
        (4, &content),
        (5, "<< /ExtGState << >> >>"),
    ]);
    let doc = open(&bytes).expect("файл открывается");
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let resources = page.resources();
    assert_eq!(resources.id(), Some(id(5)));
    assert_eq!(resources.id(), resources.holder());
}

/// Прямой словарь страницы в `/Kids` узла 2: номера нет, держатель — узел.
#[test]
fn direct_page_in_kids_lives_in_the_node() {
    let content = stream("", MARK);
    let bytes = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 4 0 R >>] >>",
        ),
        (4, &content),
    ]);
    let doc = open(&bytes).expect("файл открывается");
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    assert_eq!(page.id(), None);
    assert_eq!(page.holder(), id(2));
    assert!(page.dict().contains_key(b"Resources"));
    // Свой прямой `/Resources` прямой страницы — тоже в узле.
    assert_eq!(page.resources().id(), None);
    assert_eq!(page.resources().holder(), Some(id(2)));
}
