//! Сканер операторов (бриф S1-26, Р10, A4): классы конца потока — те же, что у
//! интерпретатора; встроенные изображения; «трогает ли поток состояние на верхнем
//! уровне»; имена-операнды ресурсов.
mod common;

use common::{Page, has, open, run};
use ifpdf_content::edit::{Scan, scan};
use ifpdf_model::Category;

fn scanned(page: &Page) -> Scan {
    let doc = open(&page.bytes());
    let first = doc.page(1).unwrap().unwrap();
    scan(&doc, &first).unwrap()
}

fn names(scan: &Scan) -> Vec<(Category, String)> {
    scan.names
        .iter()
        .map(|used| {
            (
                used.category,
                String::from_utf8(used.name.as_bytes().to_vec()).unwrap(),
            )
        })
        .collect()
}

/// Класс конца потока у сканера и у интерпретатора (`run.rs`, `finish`): флаг сканера
/// поднят тогда и только тогда, когда интерпретатор пишет предупреждение класса.
#[test]
fn end_classes_match_the_interpreter() {
    type Flag = fn(&Scan) -> bool;
    let classes: [(&str, Flag, &str); 8] = [
        (
            "операнды без оператора",
            |s| s.operands,
            "operands without an operator at the end of the stream",
        ),
        (
            "незакрытый путь",
            |s| s.path,
            "unclosed path at the end of the stream",
        ),
        ("BX без EX", |s| s.compat > 0, "BX without EX"),
        (
            "BMC без EMC",
            |s| s.marks > 0,
            "BMC/BDC without EMC at the end of the page content",
        ),
        (
            "BT без ET",
            |s| s.text,
            "BT without ET at the end of the page content",
        ),
        (
            "q без Q",
            |s| s.depth > 0,
            "q without Q at the end of the page content",
        ),
        (
            "оборванная строка",
            |s| s.broken,
            "unclosed string at the end of the stream",
        ),
        ("лишний Q", |s| s.lowest < 0, "Q without q: skipped"),
    ];
    let inputs: [(&str, &[u8]); 9] = [
        ("чисто", b"q 0 g 0 0 10 10 re f Q"),
        ("операнды", b"0 g 1 0 0"),
        ("путь", b"0 0 m 10 10 l"),
        ("BX", b"BX 0 g"),
        ("BMC", b"/Tag BMC 0 g"),
        ("BT", b"BT /F1 12 Tf"),
        ("q", b"q q 0 g Q"),
        ("строка", b"BT (abc"),
        ("лишний Q", b"q Q Q 0 g"),
    ];
    let resources = b"<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>";
    for (label, content) in inputs {
        let page = Page::new(content, resources);
        let scan = scanned(&page);
        let (outcome, _) = run(&page.bytes());
        for (class, flag, text) in &classes {
            let code_hit =
                has(&outcome, "pdf.content", text) || has(&outcome, "pdf.gs_repair", text);
            assert_eq!(
                flag(&scan),
                code_hit,
                "вход «{label}», класс «{class}»: сканер {:?}, интерпретатор {:?}",
                scan,
                outcome
                    .warnings
                    .iter()
                    .chain(&outcome.repairs)
                    .collect::<Vec<_>>()
            );
        }
    }
}

/// Встроенное изображение без фильтра с именованным `/CS` из ресурсов (3 компоненты):
/// конец данных — по длине, `EI` внутри данных не обрывает их, как у интерпретатора.
#[test]
fn inline_image_by_components() {
    let resources = b"<< /ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> \
        /ExtGState << /GS1 << /LW 2 >> >> >>";
    // 2 × 1 пикселя RGB по 8 бит — 6 байт, среди них « EI ».
    let content = b"q 2 0 0 1 0 0 cm BI /W 2 /H 1 /CS /CS0 /BPC 8 ID a EI z EI Q /GS1 gs";
    let page = Page::new(content, resources);
    let scan = scanned(&page);
    assert!(scan.unknown.is_empty(), "{scan:?}");
    assert!(!scan.broken && !scan.operands);
    assert_eq!(
        names(&scan),
        [
            (Category::ColorSpace, "CS0".to_string()),
            (Category::ExtGState, "GS1".to_string())
        ]
    );
    assert!(scan.touches, "gs на верхнем уровне");
    let (outcome, _) = run(&page.bytes());
    assert!(
        !has(&outcome, "pdf.gs_repair", "") && !has(&outcome, "pdf.content", ""),
        "{:?}",
        outcome.warnings
    );
    // Пространство неизвестно (нет в ресурсах): конец ищется по `EI` — данные рвутся на
    // первом « EI », хвост `z` — неизвестный оператор.
    let page = Page::new(content, b"<< /ExtGState << /GS1 << /LW 2 >> >> >>");
    let scan = scanned(&page);
    assert_eq!(scan.unknown.len(), 1, "{scan:?}");
    // С фильтром — по `inline_end` без длины.
    let content = b"BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 61> EI 0 g";
    let scan = scanned(&Page::new(content, b"<< >>"));
    assert!(scan.unknown.is_empty() && !scan.broken, "{scan:?}");
    assert!(scan.touches);
    // Без `EI` до конца — оборвано.
    let scan = scanned(&Page::new(b"BI /W 1 /H 1 /CS /G /BPC 8 ID abc", b"<< >>"));
    assert!(scan.broken);
}

/// Верхний уровень (Р10): операторы состояния вне `q` — «трогает», внутри `q … Q` — нет.
#[test]
fn top_level_state() {
    let touching: [&[u8]; 6] = [
        b"2 0 0 2 0 0 cm",
        b"BT /F1 12 Tf ET",
        b"BT 0 -14 TD ET",
        b"BT 1 2 (x) \" ET",
        b"0 0 10 10 re W n",
        b"q Q 1 0 0 RG",
    ];
    let quiet: [&[u8]; 4] = [
        b"q 2 0 0 2 0 0 cm /F1 12 Tf 0 0 10 10 re W n 1 w Q",
        b"BT 0 0 Td (x) Tj ET",
        b"0 0 10 10 re f",
        b"",
    ];
    let resources = b"<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>";
    for content in touching {
        let scan = scanned(&Page::new(content, resources));
        assert!(scan.touches, "{}", String::from_utf8_lossy(content));
    }
    for content in quiet {
        let scan = scanned(&Page::new(content, resources));
        assert!(!scan.touches, "{}", String::from_utf8_lossy(content));
    }
}

/// Имена-операнды по категориям; `#xx` раскрыт; имена устройств и `Pattern` у `cs` — не
/// ресурсы; второй операнд `BDC` — имя `Properties`.
#[test]
fn resource_names_by_category() {
    let content = b"/F#31 12 Tf /F1 10 Tf /X1 Do /GS1 gs /CS1 cs /DeviceRGB CS /Pattern cs \
        /P1 scn 0.5 /P2 SCN /Sh1 sh /OC /MC0 BDC EMC /Span << /A 1 >> BDC EMC /OC /MC1 DP \
        BI /W 1 /H 1 /CS /CS2 /BPC 8 /F /AHx ID 00> EI BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 000000> EI";
    let scan = scanned(&Page::new(content, b"<< >>"));
    let expected: Vec<(Category, String)> = [
        (Category::Font, "F1"),
        (Category::Font, "F1"),
        (Category::XObject, "X1"),
        (Category::ExtGState, "GS1"),
        (Category::ColorSpace, "CS1"),
        (Category::Pattern, "P1"),
        (Category::Pattern, "P2"),
        (Category::Shading, "Sh1"),
        (Category::Properties, "MC0"),
        (Category::Properties, "MC1"),
        (Category::ColorSpace, "CS2"),
    ]
    .into_iter()
    .map(|(category, name)| (category, name.to_string()))
    .collect();
    assert_eq!(names(&scan), expected);
    assert!(scan.unknown.is_empty());
    // Место — от первого операнда до конца оператора.
    let first = &scan.names[0];
    assert_eq!(first.span.from.offset, 0);
    assert_eq!(first.span.to.offset, b"/F#31 12 Tf".len() as u64);
}

/// Неизвестный оператор вне `BX … EX` — в `unknown`, внутри — нет; места частей
/// `/Contents` — по частям.
#[test]
fn unknown_operators_and_parts() {
    let page = Page::parts(&[b"0 g foo", b"BX bar EX 1 g baz"], b"<< >>");
    let scan = scanned(&page);
    assert_eq!(scan.unknown.len(), 2);
    let second = scan.unknown[1];
    assert_eq!(second.from.stream.id().num, 41);
    assert_eq!(second.from.offset, b"BX bar EX 1 g ".len() as u64);
}

/// Длина данных встроенного изображения — счёт интерпретатора (ревью безопасности):
/// необычная разрядность, нулевая, огромные размеры — граница данных та же, что у
/// интерпретатора (он пишет «неизвестный оператор z», если рвёт данные на первом
/// « EI »), без паники.
#[test]
fn inline_length_matches_the_interpreter() {
    let dicts: [&str; 9] = [
        "/W 2 /H 1 /CS /RGB /BPC 8",
        "/W 2 /H 1 /CS /RGB /BPC 3",
        "/W 2 /H 1 /CS /RGB /BPC 0",
        "/W 2 /H 1 /CS /RGB /BPC 16",
        "/W 2 /H 1 /CS /RGB /BPC 8.5",
        "/W 6 /H 1 /CS /G /BPC 8",
        "/W 100000000000000 /H 100000000000000 /CS /CMYK /BPC 16",
        "/W 2 /H 1 /IM true",
        "/W 48 /H 1 /IM true /BPC 1",
    ];
    for dict in dicts {
        let content = format!("BI {dict} ID a EI z EI 0 g");
        let page = Page::new(content.as_bytes(), b"<< >>");
        let scan = scanned(&page);
        let (outcome, _) = run(&page.bytes());
        let split = has(&outcome, "pdf.content", "unknown operator z")
            || has(&outcome, "pdf.gs_repair", "unknown operator z")
            || has(&outcome, "pdf.gs_reading", "unknown operator z");
        assert_eq!(
            !scan.unknown.is_empty(),
            split,
            "{dict}: сканер {:?}, интерпретатор {:?}",
            scan.unknown,
            outcome
                .warnings
                .iter()
                .chain(&outcome.repairs)
                .collect::<Vec<_>>()
        );
    }
}

/// Конец потока в комментарии без конца строки (§7.2.3) — `Scan::comment`; комментарий,
/// закрытый концом строки, и `%` в строке — нет. У страницы — по последней части
/// (части склеены через LF).
#[test]
fn trailing_comment() {
    let cases: [(&[&[u8]], bool); 6] = [
        (&[b"0 g % comment"], true),
        (&[b"0 g % comment\n"], false),
        (&[b"0 g % one\r% two"], true),
        (&[b"(%) Tj"], false),
        (&[b"0 g % comment", b"1 g"], false),
        (&[b"0 g", b"1 g %"], true),
    ];
    for (parts, comment) in cases {
        let scan = scanned(&Page::parts(parts, b"<< >>"));
        assert_eq!(scan.comment, comment, "{parts:?}");
    }
}
