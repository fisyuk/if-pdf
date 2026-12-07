//! Занятые имена ресурсов (бриф S1-26, Р12, A4): объединение имён ресурсов и
//! содержимого страниц и имена, которые достижимые потоки берут у страницы. Те же случаи
//! с надпечаткой (`place`) — в продукте, `pdfe-overlay/tests/names.rs` (бриф S1-62, П-Д2).
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{build, form, open, run, stream};
use ifpdf_content::edit::{plan_pages, taken_names};
use ifpdf_model::{Category, ErrorKind, Name};

/// Документ: каталог 1, узел 2, страницы 3 и 4 с содержимым 5 и 6; `objects` — прочее.
fn two_pages(first: (&str, &[u8]), second: (&str, &[u8]), objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    all.insert(
        2,
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] >>".to_vec(),
    );
    for (number, contents, (extra, content)) in [(3, 5, first), (4, 6, second)] {
        all.insert(
            number,
            format!("<< /Type /Page /Parent 2 0 R /Contents {contents} 0 R {extra} >>")
                .into_bytes(),
        );
        all.insert(contents, stream(b"", content));
    }
    for (number, body) in objects {
        all.insert(*number, body.clone());
    }
    build(&all, b"")
}

fn set(list: &[(Category, &str)]) -> BTreeSet<(Category, Name)> {
    list.iter()
        .map(|(category, name)| (*category, Name::new(name.as_bytes())))
        .collect()
}

fn taken(bytes: &[u8], pages: &[usize]) -> BTreeSet<(Category, Name)> {
    taken_names(&open(bytes), pages).unwrap()
}

const FONT: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";

#[test]
fn union_of_resources_content_and_borrowed() {
    let bytes = two_pages(
        (
            "/Resources << /Font << /F1 10 0 R >> >>",
            b"BT /F9 12 Tf ET",
        ),
        ("/Resources << /XObject << /X1 20 0 R >> >>", b"/X1 Do"),
        &[
            (10, FONT.to_vec()),
            (11, FONT.to_vec()),
            (
                20,
                form(
                    b"BT /F1 10 Tf /F2 8 Tf ET",
                    Some(b"<< /Font << /F2 11 0 R >> >>"),
                    b"",
                ),
            ),
        ],
    );
    // Страница 1: ресурс F1 и имя без ресурса F9.
    assert_eq!(
        taken(&bytes, &[1]),
        set(&[(Category::Font, "F1"), (Category::Font, "F9")])
    );
    // Страница 2: ресурс X1 и F1, которого нет в ресурсах формы; F2 у формы свой.
    assert_eq!(
        taken(&bytes, &[2]),
        set(&[(Category::XObject, "X1"), (Category::Font, "F1")])
    );
    assert_eq!(
        taken(&bytes, &[1, 2]),
        set(&[
            (Category::Font, "F1"),
            (Category::Font, "F9"),
            (Category::XObject, "X1"),
        ])
    );
    // Номер вне диапазона — ошибка вызова.
    let error = taken_names(&open(&bytes), &[3]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
}

/// Форма без `/Resources` отдаёт странице все свои имена; вложенная — тоже; имя, которое
/// есть в ресурсах формы, — нет.
#[test]
fn forms_without_resources_borrow_from_the_page() {
    let bytes = two_pages(
        (
            "/Resources << /XObject << /X1 20 0 R /X3 22 0 R >> >>",
            b"/X1 Do /X3 Do",
        ),
        ("/Resources << >>", b""),
        &[
            (20, form(b"/GS7 gs BT /F3 1 Tf ET", None, b"")),
            (
                22,
                form(b"/X2 Do", Some(b"<< /XObject << /X2 21 0 R >> >>"), b""),
            ),
            (21, form(b"BT /F5 1 Tf ET 0 0 m /Mx sh", None, b"")),
        ],
    );
    assert_eq!(
        taken(&bytes, &[1]),
        set(&[
            (Category::XObject, "X1"),
            (Category::XObject, "X3"),
            (Category::ExtGState, "GS7"),
            (Category::Font, "F3"),
            (Category::Font, "F5"),
            (Category::Shading, "Mx"),
        ])
    );
}

/// `/AP` аннотаций (`/N` и состояния `/D`), группы мягких масок, узоры, процедуры
/// глифов Type 3: их имена без своего ресурса заняты у страницы.
#[test]
fn appearances_masks_patterns_and_type3() {
    let page = "/Annots [40 0 R] /Resources << /ExtGState << /GS1 41 0 R >> \
                /Pattern << /P1 43 0 R >> /Font << /T3 45 0 R >> >>";
    let bytes = two_pages(
        (page, b""),
        ("/Resources << >>", b""),
        &[
            (
                40,
                b"<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /FT /Btn \
                  /AP << /N 30 0 R /D << /On 31 0 R /Off 32 0 R >> >> >>"
                    .to_vec(),
            ),
            (30, form(b"BT /Fa 1 Tf ET", None, b"")),
            (31, form(b"BT /Fb 1 Tf ET", None, b"")),
            (
                32,
                form(
                    b"BT /Fc 1 Tf ET",
                    Some(b"<< /Font << /Fc 10 0 R >> >>"),
                    b"",
                ),
            ),
            (10, FONT.to_vec()),
            (41, b"<< /SMask << /S /Luminosity /G 42 0 R >> >>".to_vec()),
            (
                42,
                form(b"/Sh9 sh", None, b" /Group << /S /Transparency >>"),
            ),
            (
                43,
                stream(
                    b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
                      /BBox [0 0 10 10] /XStep 10 /YStep 10",
                    b"/GS8 gs",
                ),
            ),
            (
                45,
                b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
                  /CharProcs << /a 46 0 R >> /Encoding << /Differences [97 /a] >> \
                  /FirstChar 97 /LastChar 97 /Widths [1] >>"
                    .to_vec(),
            ),
            (46, stream(b"", b"1 0 0 0 1 1 d1 /X9 Do")),
        ],
    );
    assert_eq!(
        taken(&bytes, &[1]),
        set(&[
            (Category::ExtGState, "GS1"),
            (Category::Pattern, "P1"),
            (Category::Font, "T3"),
            (Category::Font, "Fa"),
            (Category::Font, "Fb"),
            (Category::Shading, "Sh9"),
            (Category::ExtGState, "GS8"),
            (Category::XObject, "X9"),
        ])
    );
}

/// Форма, которая зовёт сама себя, и форма, общая у двух страниц, — обход конечен, без
/// повторов.
#[test]
fn cycles_and_shared_forms() {
    let bytes = two_pages(
        ("/Resources << /XObject << /X1 20 0 R >> >>", b"/X1 Do"),
        ("/Resources << /XObject << /X1 20 0 R >> >>", b"/X1 Do"),
        &[(
            20,
            form(
                b"/X1 Do /GS2 gs",
                Some(b"<< /XObject << /X1 20 0 R >> >>"),
                b"",
            ),
        )],
    );
    assert_eq!(
        taken(&bytes, &[1, 2]),
        set(&[(Category::XObject, "X1"), (Category::ExtGState, "GS2")])
    );
}

/// Форма без `/Resources` на двух страницах с разными `/CS0` (ревью безопасности): её
/// встроенное изображение читается по ресурсам страницы, и имена каждой страницы —
/// свои; обход страниц в любом порядке даёт одно объединение.
#[test]
fn form_without_resources_reads_each_page() {
    // 1 компонента — данные `abcdef`, дальше `/F7 1 Tf`; 3 компоненты — данные
    // `abcdef EI /F7 1 Tf` (18 байт), имени нет.
    let gray = "/Resources << /ColorSpace << /CS0 [/CalGray << /WhitePoint [0.9505 1 1.089] >>] >> \
                /XObject << /X1 20 0 R >> >>";
    let rgb = "/Resources << /ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> \
               /XObject << /X1 20 0 R >> >>";
    let bytes = two_pages(
        (gray, b"/X1 Do"),
        (rgb, b"/X1 Do"),
        &[(
            20,
            form(
                b"BI /W 6 /H 1 /CS /CS0 /BPC 8 ID abcdef EI /F7 1 Tf EI",
                None,
                b"",
            ),
        )],
    );
    let base = [(Category::ColorSpace, "CS0"), (Category::XObject, "X1")];
    let mut first = base.to_vec();
    first.push((Category::Font, "F7"));
    assert_eq!(taken(&bytes, &[1]), set(&first));
    assert_eq!(taken(&bytes, &[2]), set(&base));
    assert_eq!(taken(&bytes, &[2, 1]), set(&first));
    assert_eq!(taken(&bytes, &[1, 2]), set(&first));
}

/// Имена `Do`, которых интерпретатор не нашёл на первой странице, и число входов в формы.
fn interpreter_view(bytes: &[u8]) -> (BTreeSet<Name>, usize) {
    let (outcome, sink) = run(bytes);
    let missing = outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter_map(|warning| {
            let rest = warning.text.split("Do: resource /XObject /").nth(1)?;
            let name = rest.split(" not found").next()?;
            Some(Name::new(name.as_bytes()))
        })
        .collect();
    let forms = sink
        .events
        .iter()
        .filter(|event| matches!(event, common::Event::Enter("form")))
        .count();
    (missing, forms)
}

/// Пространство `/CS0` встроенного изображения в форме со своими `/Resources`, где его
/// нет, берётся у вызывающих, от ближнего к странице, как у интерпретатора (решение
/// 2026-11-28; ревью диффа посадки 2, п. 3): граница данных изображения у сканера та же,
/// имена `Do` за ним, которых интерпретатор не нашёл, заняты — и у плана изоляции.
#[test]
fn inline_space_from_callers() {
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    // (а) Форма у страницы (проба ревьюера): 3 компоненты страницы — данные
    // `a EI (bcd`, дальше `/pdfe1 Do`; поиск `EI` кончил бы данные на `a` и потерял имя
    // в оборванной строке.
    let direct = two_pages(
        (
            &format!("/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /X1 20 0 R >> >>"),
            b"/X1 Do",
        ),
        ("/Resources << >>", b"0 g"),
        &[(
            20,
            form(
                b"BI /W 3 /H 1 /CS /CS0 /BPC 8 ID a EI (bcd EI /pdfe1 Do",
                Some(b"<< /ProcSet [/PDF] >>"),
                b"",
            ),
        )],
    );
    // (б) Цепочка страница → форма 20 (свой `/CS0`, 1 компонента) → форма 21 без `/CS0`:
    // ближний вызывающий даёт 3 байта `EI(`, дальше `/N1 Do`; страница (3 компоненты) —
    // 9 байт `EI( EI /N` и `1 Do`; поиск `EI` — оборванную строку.
    let nested = two_pages(
        (
            &format!("/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /A 20 0 R >> >>"),
            b"/A Do",
        ),
        ("/Resources << >>", b"0 g"),
        &[
            (
                20,
                form(
                    b"/B Do",
                    Some(
                        format!("<< /ColorSpace << /CS0 {gray} >> /XObject << /B 21 0 R >> >>")
                            .as_bytes(),
                    ),
                    b"",
                ),
            ),
            (
                21,
                form(
                    b"BI /W 3 /H 1 /CS /CS0 /BPC 8 ID EI( EI /N1 Do",
                    Some(b"<< /ProcSet [/PDF] >>"),
                    b"",
                ),
            ),
        ],
    );
    for (bytes, name) in [(&direct, "pdfe1"), (&nested, "N1")] {
        let (missing, _) = interpreter_view(bytes);
        assert_eq!(missing, BTreeSet::from([Name::new(name.as_bytes())]));
        let taken = taken(bytes, &[1]);
        assert!(
            taken.contains(&(Category::XObject, Name::new(name.as_bytes()))),
            "{name}: {taken:?}"
        );
    }
    // План изоляции с занятыми именами (его берёт надпечатка продукта) чужую ссылку не
    // «чинит»: имя `pdfe1` занято.
    let plans = plan_pages(&open(&direct), &[1], true, true).unwrap();
    assert!(
        plans[0].taken.contains(&Name::new("pdfe1")),
        "{:?}",
        plans[0].taken
    );
}

/// Форма со своими `/Resources` без `/CS0` на двух страницах с разными `/CS0`: итог,
/// найденный у вызывающих, берётся из кеша вызова только при тех же ответах — имена
/// каждой страницы свои, обход в любом порядке даёт одно объединение (ревью диффа
/// посадки 2, п. 3; ревью безопасности, п. 2).
#[test]
fn borrowed_inline_space_follows_each_page() {
    let gray = "/Resources << /ColorSpace << /CS0 [/CalGray << /WhitePoint [0.9505 1 1.089] >>] \
                >> /XObject << /X1 20 0 R >> >>";
    let rgb = "/Resources << /ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> \
               /XObject << /X1 20 0 R >> >>";
    let bytes = two_pages(
        (gray, b"/X1 Do"),
        (rgb, b"/X1 Do"),
        &[(
            20,
            form(
                b"BI /W 6 /H 1 /CS /CS0 /BPC 8 ID abcdef EI /F7 1 Tf EI",
                Some(b"<< /ProcSet [/PDF] >>"),
                b"",
            ),
        )],
    );
    let base = [(Category::ColorSpace, "CS0"), (Category::XObject, "X1")];
    let mut first = base.to_vec();
    first.push((Category::Font, "F7"));
    assert_eq!(taken(&bytes, &[1]), set(&first));
    assert_eq!(taken(&bytes, &[2]), set(&base));
    assert_eq!(taken(&bytes, &[2, 1]), set(&first));
    assert_eq!(taken(&bytes, &[1, 2]), set(&first));
}

/// Цепочка вложенных форм глубже предела интерпретатора (`Limits::depth`, 1 024) —
/// `Limit` у `taken_names` и у плана изоляции с занятыми именами (ревью безопасности
/// посадки 2, п. 3); цепочка в 1 000 — без отказа.
#[test]
fn nesting_deeper_than_the_interpreter_is_a_limit() {
    for (count, deep) in [(1_000u32, false), (1_100, true)] {
        let mut objects = Vec::new();
        for k in 0..count {
            let body = if k + 1 < count {
                form(
                    b"/N Do",
                    Some(format!("<< /XObject << /N {} 0 R >> >>", 21 + k).as_bytes()),
                    b"",
                )
            } else {
                form(b"/Deep 12 Tf", None, b"")
            };
            objects.push((20 + k, body));
        }
        let bytes = two_pages(
            ("/Resources << /XObject << /C 20 0 R >> >>", b"/C Do"),
            ("/Resources << >>", b"0 g"),
            &objects,
        );
        let doc = open(&bytes);
        let result = taken_names(&doc, &[1]).map_err(|e| e.kind);
        let planned = plan_pages(&doc, &[1], true, true);
        if deep {
            assert_eq!(result, Err(ErrorKind::Limit), "{count}");
            assert_eq!(
                planned.map(|_| ()).map_err(|e| e.kind),
                Err(ErrorKind::Limit)
            );
        } else {
            assert!(
                result
                    .unwrap()
                    .contains(&(Category::Font, Name::new("Deep")))
            );
            planned.unwrap();
        }
    }
}

/// Т4 посадки Ц6 S1-50: F2 без `/Resources` в X3 со своим `/F5`, в F2 `/F5 1 Tf` — имя
/// занято у страницы, есть ли `/F5` у страницы или нет (страница ищется первой, затем
/// вызывающие).
#[test]
fn form_without_resources_names_go_to_the_page() {
    for page_font in [false, true] {
        let fonts = match page_font {
            true => "/Font << /F5 30 0 R >> ",
            false => "",
        };
        let bytes = two_pages(
            (
                &format!("/Resources << {fonts}/XObject << /X3 20 0 R >> >>"),
                b"/X3 Do",
            ),
            ("/Resources << >>", b"0 g"),
            &[
                (
                    20,
                    form(
                        b"/F2 Do",
                        Some(b"<< /Font << /F5 30 0 R >> /XObject << /F2 21 0 R >> >>"),
                        b"",
                    ),
                ),
                (21, form(b"BT /F5 1 Tf ET", None, b"")),
                (30, FONT.to_vec()),
            ],
        );
        let taken = taken(&bytes, &[1]);
        assert!(
            taken.contains(&(Category::Font, Name::new("F5"))),
            "/F5 у страницы {page_font}: {taken:?}"
        );
    }
}

/// Т4 посадки Ц6 S1-50: пространство `/CS0` встроенного изображения в форме без своих
/// `/Resources` — сначала страница, затем вызывающие, как у интерпретатора. Страница →
/// форма 20 (свой `/CS0`, 1 компонента) → форма 21 без `/Resources`: страница (3
/// компоненты) даёт 9 байт `EI( EI /N`, дальше `1 Do` — имени `N1` нет ни у сканера, ни у
/// интерпретатора; ближний вызывающий (3 байта) открыл бы `/N1 Do`.
#[test]
fn inline_space_in_form_without_resources_takes_the_page() {
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    let bytes = two_pages(
        (
            &format!("/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /A 20 0 R >> >>"),
            b"/A Do",
        ),
        ("/Resources << >>", b"0 g"),
        &[
            (
                20,
                form(
                    b"/B Do",
                    Some(
                        format!("<< /ColorSpace << /CS0 {gray} >> /XObject << /B 21 0 R >> >>")
                            .as_bytes(),
                    ),
                    b"",
                ),
            ),
            (
                21,
                form(b"BI /W 3 /H 1 /CS /CS0 /BPC 8 ID EI( EI /N1 Do", None, b""),
            ),
        ],
    );
    let (missing, _) = interpreter_view(&bytes);
    assert_eq!(missing, BTreeSet::new(), "интерпретатор: страница первой");
    let taken = taken(&bytes, &[1]);
    assert!(
        !taken.contains(&(Category::XObject, Name::new("N1"))),
        "сканер: страница первой: {taken:?}"
    );
}
