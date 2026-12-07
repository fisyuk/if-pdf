//! Обход полей подписи (Р11, принцип 7): бомбы ревью диффа части 4 (п. 1) — счёт
//! разборов и обхода по формуле, предел `Limits::items`. Время только печатается
//! (бриф S1-32, решение 11).
use std::time::{Duration, Instant};

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_cos::{Bytes, Limits};

use super::{Source, Walk, signed_with};
use crate::Document;

/// Файл: каталог 1 с `/AcroForm << /Fields [fields] >>`, корень 2, страница 3,
/// содержимое 4; `bodies` — прочие тела по возрастанию номера.
fn file(fields: &str, bodies: &[(u32, String)]) -> Vec<u8> {
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{fields}] >> >>");
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let base: [(u32, String); 4] = [
        (1, catalog),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>".into(),
        ),
        (4, "<< /Length 0 >>\nstream\n\nendstream".into()),
    ];
    for (number, body) in base.iter().chain(bodies) {
        rows.push((
            *number,
            Row::At(builder.obj(*number, 0, body.as_bytes()), 0),
        ));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}

fn refs(numbers: std::ops::Range<u32>) -> String {
    numbers
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Обход: итог, счёт, разборов `File::get` за обход (бриф S1-32, Р4) и время.
fn walk(bytes: Vec<u8>, limits: &Limits) -> (Result<bool, String>, Walk, usize, Duration) {
    let doc = Document::open(Bytes::from(bytes), limits).unwrap();
    let parses = || doc.store().file().map_or(0, |file| file.parse_count());
    let before = parses();
    let mut walk = Walk::default();
    let started = Instant::now();
    let signed = signed_with(Source::of(&doc), &mut walk);
    let elapsed = started.elapsed();
    (signed, walk, parses() - before, elapsed)
}

/// Бомба 1 ревью: в `/Fields` n прямых полей `<< /Kids 10 0 R >>`, объект 10 — массив
/// m ссылок (на отсутствующие объекты). Массив по ссылке обходится один раз: в стек
/// ложатся n корней и m элементов, а не n·m. Без кеша разборов за обход ровно 2:
/// каталог (`Source::catalog`) и массив 10 один раз; отсутствующий объект — не разбор.
#[test]
fn shared_kids_array_is_walked_once() {
    const N: usize = 32_000;
    const M: u32 = 32_000;
    let limits = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let fields = vec!["<< /Kids 10 0 R >>"; N].join(" ");
    let bytes = file(&fields, &[(10, format!("[{}]", refs(11..11 + M)))]);
    let (signed, walk, parses, elapsed) = walk(bytes, &limits);
    eprintln!(
        "n = m = 32 000: {elapsed:?}, разборов {parses}, в стек {}, пик {} ({} Б)",
        walk.pushed,
        walk.peak,
        walk.peak * size_of::<super::Item>()
    );
    assert_eq!(signed, Ok(false));
    assert_eq!(parses, 2);
    assert_eq!(walk.pushed, N + M as usize);
    assert!(walk.peak <= N + M as usize, "{walk:?}");
}

/// Бомба 2 ревью: 10⁵ полей `<< /Kids 10 0 R >>`, объект 10 — массив ссылок на них
/// всех. Раньше каждый уровень вложенности клал массив снова (пик — 64 копии массива);
/// теперь массив ложится один раз: в стек — корень и 10⁵ элементов. Без кеша разборов
/// за обход ровно N + 2: каталог, N полей и массив 10 один раз.
#[test]
fn self_referencing_kids_array_is_walked_once() {
    const N: u32 = 100_000;
    let limits = Limits {
        entries: 200_000,
        cache_items: 0,
        ..Limits::default()
    };
    let mut bodies = vec![(10, format!("[{}]", refs(11..11 + N)))];
    bodies.extend((11..11 + N).map(|number| (number, "<< /Kids 10 0 R >>".to_string())));
    let (signed, walk, parses, elapsed) = walk(file("11 0 R", &bodies), &limits);
    eprintln!(
        "10⁵ полей на массив 10: {elapsed:?}, разборов {parses}, в стек {}, пик {} ({} Б)",
        walk.pushed,
        walk.peak,
        walk.peak * size_of::<super::Item>()
    );
    assert_eq!(signed, Ok(false));
    assert_eq!(parses, N as usize + 2);
    assert_eq!(walk.pushed, 1 + N as usize);
    assert!(walk.peak <= N as usize, "{walk:?}");
}

/// Второй рубеж: m полей, у каждого прямой `/Kids` со ссылками на все m — каждое поле
/// читается один раз, но кладёт m элементов (m² за обход). Сверх `Limits::items` —
/// «предел», а не квадратичный обход.
#[test]
fn walk_beyond_items_is_a_limit() {
    const M: u32 = 200;
    let limits = Limits {
        items: 10_000,
        ..Limits::default()
    };
    let kids = format!("<< /Kids [{}] >>", refs(10..10 + M));
    let bodies: Vec<(u32, String)> = (10..10 + M).map(|number| (number, kids.clone())).collect();
    let (signed, walk, _, _) = walk(file("10 0 R", &bodies), &limits);
    let text = signed.unwrap_err();
    assert!(text.starts_with("limit"), "{text}");
    assert!(
        walk.pushed > limits.items && walk.peak <= limits.items,
        "{walk:?}"
    );
}
