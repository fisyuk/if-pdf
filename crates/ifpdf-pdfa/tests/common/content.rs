//! Синтетика проходов содержимого (`pdfa_p3a.rs`, `pdfa_p3a1b.rs`): файл из каталога,
//! `/Pages`, страницы и `/Contents`, формы, аннотации; отчёт по части.
use ifpdf_conform::{Options, Part, Report};
use ifpdf_model::Bytes;
use ifpdf_pdfa::check_bytes;

use super::{ID, pdf};

pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// Файл: каталог (1), `/Pages` (2, `pages`), страница (3, `page`), `/Contents` (4,
/// `content`), объекты `extras` с номера 5.
pub fn file(pages: &str, page: &str, content: &[u8], extras: Vec<Vec<u8>>) -> Vec<u8> {
    catalogued("", pages, page, content, extras)
}

/// [`file`] с добавкой `catalog` в словарь каталога.
pub fn catalogued(
    catalog: &str,
    pages: &str,
    page: &str,
    content: &[u8],
    extras: Vec<Vec<u8>>,
) -> Vec<u8> {
    // Свой `/Contents` в `page` (массив частей) — без ключа по умолчанию.
    let contents = if page.contains("/Contents") {
        ""
    } else {
        "/Contents 4 0 R"
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        format!("<< /Type /Pages /Kids [3 0 R] /Count 1 {pages} >>").into_bytes(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {contents} {page} >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend(extras);
    pdf(&objects, ID)
}

/// Страница со своим `/Resources` `resources`.
pub fn page(resources: &str, content: &[u8], extras: Vec<Vec<u8>>) -> Vec<u8> {
    file(
        "",
        &format!("/Resources << {resources} >>"),
        content,
        extras,
    )
}

pub fn form(dict: &str, data: &[u8]) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] {dict}"),
        data,
    )
}

pub fn rep(word: &str, count: usize) -> String {
    format!("{word} ").repeat(count)
}

/// Страница с аннотацией (5), `/AP /N` — `normal`, объекты вида с 6.
pub fn annotated(annotation: &str, normal: &str, streams: Vec<Vec<u8>>) -> Vec<u8> {
    let mut extras = vec![
        format!("<< /Type /Annot /Rect [10 10 20 20] {annotation} /AP << /N {normal} >> >>")
            .into_bytes(),
    ];
    extras.extend(streams);
    file("", "/Resources << >> /Annots [5 0 R]", b"0 g", extras)
}

pub fn report(bytes: &[u8], part: &'static Part) -> Report {
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("проверка")
}

pub fn tail_of(rule: &str) -> &str {
    rule.split_once(':').map_or(rule, |(_, tail)| tail)
}

pub fn part_number(part: &'static Part) -> u8 {
    match part.name {
        name if name.contains("-1") => 1,
        name if name.contains("-2") => 2,
        _ => 3,
    }
}
