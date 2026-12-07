//! Пределы ревью безопасности S1-12: склейка частей `/Contents` с повторами, число разных
//! предупреждений, байты лексера и глифы с повторами областей. Малые пределы — чтобы
//! граница проверялась точно: значение предела — `Ok`, на единицу больше — `Limit`.
mod common;

use std::collections::BTreeMap;

use common::*;
use ifpdf_content::{Limits, Options};
use ifpdf_model::ErrorKind;

fn options(limits: Limits) -> Options {
    Options {
        limits,
        ..Options::default()
    }
}

fn quiet() -> Recorder {
    Recorder {
        quiet: true,
        ..Recorder::default()
    }
}

/// Страница, у которой `/Contents` — `times` ссылок на один поток `part`.
fn repeated_parts(part: &[u8], times: usize) -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    let refs = vec!["5 0 R"; times].join(" ");
    objects.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <<>> /Contents [{refs}]>>"
        )
        .into_bytes(),
    );
    objects.insert(5, stream(b"", part));
    build(&objects, b"")
}

/// Повторы одной части распаковываются один раз, но склейка растёт с каждым: её длина
/// с повторами (часть и LF на каждый повтор) — в пределе `decoded`.
#[test]
fn repeated_contents_parts_count_against_decoded() {
    let mut part = b"%".to_vec();
    part.extend(std::iter::repeat_n(b'x', 998));
    part.push(b'\n');
    let limits = Limits {
        decoded: 9 * (part.len() + 1),
        ..Limits::default()
    };
    let fits = run_with(&repeated_parts(&part, 9), options(limits), &mut quiet())
        .expect("девять повторов — в пределе");
    assert_eq!(fits.spent.decoded, part.len(), "часть распакована один раз");
    let error = run_with(&repeated_parts(&part, 10), options(limits), &mut quiet())
        .expect_err("десять повторов — сверх предела склейки");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert!(error.message.contains("joining"), "{error:?}");
}

/// N разных имён неизвестных операторов дают не больше `Limits::warnings` записей и
/// одну сводную на код со счётом остальных.
#[test]
fn distinct_warnings_are_capped() {
    let names: Vec<String> = (0..300).map(|index| format!("x{index}")).collect();
    let content = names.join(" ");
    let page = Page::new(content.as_bytes(), b"<<>>");
    let limits = Limits {
        warnings: 100,
        ..Limits::default()
    };
    let outcome = run_with(&page.bytes(), options(limits), &mut quiet()).expect("прогон");
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    assert_eq!(outcome.repairs.len(), 101, "100 записей и одна сводная");
    for (repair, name) in outcome.repairs.iter().zip(&names).take(100) {
        assert!(
            repair.text.contains(&format!("unknown operator {name}:")),
            "{repair:?}"
        );
    }
    let summary = outcome.repairs.last().expect("сводная");
    assert_eq!(summary.code, "pdf.gs_repair");
    assert!(summary.text.ends_with(": 200"), "{summary:?}");
    // Без предела те же 300 записей.
    let all = run_with(&page.bytes(), Options::default(), &mut quiet()).expect("прогон");
    assert_eq!(all.repairs.len(), 300);
}

/// Форма, где комментарий и встроенное изображение с фильтром (поиск `EI` идёт по
/// данным), вызвана `calls` раз.
fn form_called(calls: usize) -> (Vec<u8>, usize, usize) {
    let mut body = b"%".to_vec();
    body.extend(std::iter::repeat_n(b'x', 500));
    body.extend_from_slice(
        b"\nq 20 0 0 20 0 0 cm BI /W 2 /H 2 /BPC 8 /CS /G /F /AHx ID 00ff80c0> EI Q\n",
    );
    let content = vec!["/F Do"; calls].join(" ");
    let page = Page::new(content.as_bytes(), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&body, Some(b"<<>>"), b""));
    (page.bytes(), content.len(), body.len())
}

/// `spent.bytes` — все байты потоков, сколько раз они исполнены: страница один раз,
/// форма — на каждый `Do`.
#[test]
fn lexed_bytes_count_every_form_call() {
    let (bytes, page, form) = form_called(3);
    let (outcome, _) = run(&bytes);
    assert_eq!(outcome.spent.bytes, (page + 3 * form) as u64);
    let exact = Limits {
        bytes: (page + 3 * form) as u64,
        ..Limits::default()
    };
    run_with(&bytes, options(exact), &mut quiet()).expect("ровно предел — Ok");
    let less = Limits {
        bytes: exact.bytes - 1,
        ..Limits::default()
    };
    let error = run_with(&bytes, options(less), &mut quiet()).expect_err("на байт меньше");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert!(error.message.contains("lexer byte"), "{error:?}");
}

/// `spent.glyphs` — показанные глифы, в том числе скрытые и в повторах формы.
#[test]
fn glyphs_count_hidden_and_repeated() {
    let font = b"/Font <</F1 <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>";
    let resources = [
        b"<<".as_slice(),
        font,
        b" /XObject <</F 10 0 R>> /Properties <</oc1 20 0 R>>>>",
    ]
    .concat();
    let form_resources = [b"<<".as_slice(), font, b">>"].concat();
    let page = Page::new(
        b"/F Do /F Do /OC /oc1 BDC BT /F1 10 Tf 10 10 Td (xyz) Tj ET EMC",
        &resources,
    )
    .obj(
        10,
        &form(
            b"BT /F1 10 Tf 10 10 Td (abcde) Tj [(ab) 5 (c)] TJ ET",
            Some(&form_resources),
            b"",
        ),
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>");
    let bytes = page.bytes();
    let (outcome, _) = run(&bytes);
    assert_eq!(outcome.spent.glyphs, 2 * (5 + 3) + 3);
    let exact = Limits {
        glyphs: 19,
        ..Limits::default()
    };
    run_with(&bytes, options(exact), &mut quiet()).expect("ровно предел — Ok");
    let less = Limits {
        glyphs: 18,
        ..Limits::default()
    };
    let error = run_with(&bytes, options(less), &mut quiet()).expect_err("на глиф меньше");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert!(error.message.contains("glyph limit"), "{error:?}");
}

/// Страница с Type0 `Identity-H`, у потомка `/W [1 [n чисел]]`.
fn wide_w(n: usize) -> Vec<u8> {
    let widths = vec!["500"; n].join(" ");
    let font = format!(
        "<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /W [1 [{widths}]]>>]>>"
    );
    Page::new(
        b"BT /F 10 Tf <0001> Tj ET",
        format!("<</Font <</F {font}>>>>").as_bytes(),
    )
    .bytes()
}

/// Вес индекса `/W` в `held` — по размеру элемента (число точное и по чтению gs), а не
/// заданный вручную (ревью безопасности S1-18): 10⁵ ширин стоят не меньше 10⁵ ×
/// `size_of::<(f64, f32)>()` байт, и предел `held` между половиной и полным весом —
/// `Limit`.
#[test]
fn cid_widths_weigh_by_element_size() {
    let n = 100_000;
    let element = std::mem::size_of::<(f64, f32)>();
    let base = run_with(&wide_w(1), Options::default(), &mut quiet()).unwrap();
    let full = run_with(&wide_w(n + 1), Options::default(), &mut quiet()).unwrap();
    let grown = full.spent.held - base.spent.held;
    assert!(grown >= n * element, "{grown} < {n} × {element}");
    let limits = Limits {
        held: base.spent.held + n * element * 3 / 4,
        ..Limits::default()
    };
    let error = run_with(&wide_w(n + 1), options(limits), &mut quiet())
        .expect_err("вес /W сверх предела held");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
}
