//! A3 брифа S1-9: «Боксы», «Аннотации», «Страницы», «Обход и циклы», «Предел вызова».
mod common;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_info::{BoxName, InkKind, Limits, PageData, Work};
use ifpdf_model::BoxKind;

fn first(doc: &Doc) -> PageData {
    data(&doc.bytes()).pages.remove(0)
}

fn page(extra: &str) -> Doc {
    Doc::new(vec![Page::new(b"0 0 10 10 re f", "<<>>").extra(extra)])
}

#[test]
fn inherited_boxes_with_rotate() {
    let doc = Doc::new(vec![Page::new(b"", "<<>>").extra(" /Rotate 90")])
        .pages_extra(" /MediaBox [0 0 300 100] /CropBox [10 10 210 90]");
    let found = first(&doc);
    assert_eq!(found.rotate, Some(90));
    assert_eq!(found.size, Some([80.0, 200.0]));
    let boxes = found.boxes.expect("боксы");
    assert_eq!(boxes.media, [0.0, 0.0, 300.0, 100.0]);
    assert_eq!(boxes.crop, [10.0, 10.0, 210.0, 90.0]);
    assert_eq!(
        found.declared,
        Some(vec![BoxName::MediaBox, BoxName::CropBox])
    );
}

#[test]
fn user_unit() {
    let found = first(&page(" /MediaBox [0 0 100 50] /UserUnit 2"));
    assert_eq!(
        (found.size, found.user_unit),
        (Some([200.0, 100.0]), Some(2.0))
    );
    assert_eq!(found.boxes.expect("боксы").media, [0.0, 0.0, 100.0, 50.0]);
    let doc = page(" /MediaBox [0 0 100 50]").pages_extra(" /UserUnit 2");
    let found = first(&doc);
    assert_eq!(
        (found.size, found.user_unit),
        (Some([100.0, 50.0]), Some(1.0))
    );
}

#[test]
fn boxes_are_clipped_and_normalized() {
    let found = first(&page(" /MediaBox [0 0 600 200] /TrimBox [-10 -10 700 300]"));
    assert_eq!(found.boxes.expect("боксы").trim, [0.0, 0.0, 600.0, 200.0]);
    let outside = page(" /MediaBox [0 0 100 100] /TrimBox [200 200 300 300]");
    let bytes = outside.bytes();
    let doc = open(&bytes);
    let model = doc.page(1).expect("страница").expect("страница");
    let rect = model.effective(BoxKind::Trim).expect("бокс").value;
    let found = first(&outside);
    assert_eq!(
        found.boxes.expect("боксы").trim,
        [rect.left, rect.bottom, rect.right, rect.top]
    );
    assert_eq!(rect.right - rect.left, 0.0);
    let found = first(&page(" /MediaBox [600 200 0 0]"));
    assert_eq!(found.boxes.expect("боксы").media, [0.0, 0.0, 600.0, 200.0]);
    let found = first(&page(" /MediaBox [0 0 100 100] /TrimBox [0 0 50 50]"));
    assert_eq!(
        found.declared,
        Some(vec![BoxName::MediaBox, BoxName::TrimBox])
    );
}

#[test]
fn huge_size_is_null() {
    let big = format!("1{}.0", "0".repeat(307));
    let report = report(&page(&format!(" /MediaBox [-{big} 0 {big} 100] /UserUnit 1000")).bytes());
    let found = &report.data.pages[0];
    assert_eq!(found.size, None);
    assert!(found.boxes.is_some());
    assert!(codes(&report).iter().any(|code| code == "info.value"));
}

#[test]
fn annotations_count_printed_by_model() {
    let doc = Doc::new(vec![Page::new(b"", "<<>>").extra(
        " /MediaBox [0 0 200 200] /Annots [100 0 R 101 0 R 102 0 R 103 0 R 104 0 R]",
    )])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4>>",
    )
    .obj(
        101,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 0>>",
    )
    .obj(
        102,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 6>>",
    )
    .obj(
        103,
        b"<</Type /Annot /Subtype /PrinterMark /Rect [0 0 10 10] /F 4>>",
    )
    .obj(
        104,
        b"<</Type /Annot /Subtype /Popup /Rect [0 0 10 10] /F 4 /Open true>>",
    );
    let bytes = doc.bytes();
    let model = open(&bytes);
    let annotations = model
        .page(1)
        .expect("страница")
        .expect("страница")
        .annotations()
        .expect("аннотации")
        .value;
    let mut expected: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for annotation in &annotations {
        let entry = expected
            .entry(ifpdf_info::name(annotation.subtype.as_bytes()))
            .or_default();
        entry.0 += 1;
        entry.1 += u32::from(annotation.printed());
    }
    let found: BTreeMap<String, (u32, u32)> = first(&doc)
        .annotations
        .expect("аннотации")
        .into_iter()
        .map(|(name, count)| (name, (count.count, count.printed)))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(found.get("Square").map(|c| c.0), Some(3));
}

#[test]
fn equal_pages_group() {
    let same = Doc::new(vec![Page::new(b"0 0 10 10 re f", "<<>>"); 100]);
    let found = data(&same.bytes()).pages;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].numbers, [[1, 100]]);
    let different = Doc::new(vec![
        Page::new(b"", "<<>>"),
        Page::new(b"", "<<>>").extra(" /MediaBox [0 0 300 300]"),
        Page::new(b"", "<<>>"),
    ]);
    let found = data(&different.bytes()).pages;
    let numbers: Vec<_> = found.iter().map(|page| page.numbers.clone()).collect();
    assert_eq!(numbers, [vec![[1, 1], [3, 3]], vec![[2, 2]]]);
}

#[test]
fn form_cycle_is_repaired() {
    let doc = Doc::one(b"/A Do", "<</XObject <</A 100 0 R>>>>")
        .obj(100, &form(b"/B Do", "<</XObject <</B 101 0 R>>>>", ""))
        .obj(101, &form(b"/A Do", "<</XObject <</A 100 0 R>>>>", ""));
    let report = report(&doc.bytes());
    assert!(codes(&report).iter().any(|code| code == "pdf.gs_repair"));
    assert_eq!(report.data.pages[0].error, None);
}

#[test]
fn cycle_with_spot_on_two_pages() {
    let spot = format!("<</ColorSpace <</S {}>>>>", sep("Spot"));
    let doc = Doc::new(vec![
        Page::new(b"/A Do", "<</XObject <</A 100 0 R>>>>"),
        Page::new(b"/B Do", "<</XObject <</B 101 0 R>>>>"),
    ])
    .obj(
        100,
        &form(b"/B Do /C Do", "<</XObject <</B 101 0 R /C 102 0 R>>>>", ""),
    )
    .obj(101, &form(b"/A Do", "<</XObject <</A 100 0 R>>>>", ""))
    .obj(102, &form(b"/S cs 1 scn 0 0 10 10 re f", &spot, ""));
    let bytes = doc.bytes();
    let data = data(&bytes);
    for number in 1..=2 {
        assert_eq!(interpreter_inks(&bytes, number).0, ["Spot"]);
    }
    let found = ink(&data, InkKind::Spot, "Spot").expect("краска");
    assert_eq!(found.plates, Some(vec![[1, 2]]));
    assert_eq!(found.painted, Some(vec![[1, 2]]));
}

#[test]
fn shared_resources_spot_only_on_page_two() {
    let doc = Doc::new(vec![
        Page::new(b"0 0 1 rg 0 0 10 10 re f", ""),
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", ""),
    ])
    .pages_extra(&format!(
        " /Resources <</ColorSpace <</S {}>>>>",
        sep("Spot")
    ));
    let data = data(&doc.bytes());
    let found = ink(&data, InkKind::Spot, "Spot").expect("краска");
    assert_eq!(
        (found.plates.clone(), found.painted.clone()),
        (Some(vec![[2, 2]]), Some(vec![[2, 2]]))
    );
}

/// 14 форм, каждая трижды вызывает следующую: `run` исполнил бы 3^14 повторов.
pub fn forms14() -> Doc {
    let mut doc = Doc::one(b"/F0 Do", "<</XObject <</F0 100 0 R>>>>");
    for level in 0..14u32 {
        let body: Vec<u8> = if level == 13 {
            b"0 0 1 rg 0 0 10 10 re f".to_vec()
        } else {
            b"/N Do /N Do /N Do".to_vec()
        };
        let resources = if level == 13 {
            "<<>>".to_string()
        } else {
            format!("<</XObject <</N {} 0 R>>>>", 101 + level)
        };
        doc = doc.obj(100 + level, &form(&body, &resources, ""));
    }
    doc
}

#[test]
fn fourteen_forms_times_three() {
    let bytes = forms14().bytes();
    let started = Instant::now();
    let data = data(&bytes);
    let spent = started.elapsed();
    assert_eq!(spaces(&data), ["DeviceRGB 3 [page]"]);
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

fn three(content: &[u8], resources: &str) -> Vec<u8> {
    Doc::new(vec![Page::new(content, resources); 3])
        .obj(100, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        .bytes()
}

fn huge() -> Work {
    Work {
        operators: u64::MAX,
        bytes: u64::MAX,
        decoded: u64::MAX,
        items: u64::MAX,
        glyphs: u64::MAX,
    }
}

#[test]
fn call_limit_by_each_quantity() {
    let bytes = three(b"BT /F 12 Tf (abc) Tj ET", "<</Font <</F 100 0 R>>>>");
    let ceilings = [
        Work {
            operators: 1,
            ..huge()
        },
        Work { bytes: 1, ..huge() },
        Work {
            decoded: 1,
            ..huge()
        },
        Work { items: 0, ..huge() },
        Work {
            glyphs: 1,
            ..huge()
        },
    ];
    for ceiling in ceilings {
        let limits = Limits {
            ceiling,
            ..Limits::default()
        };
        let report = report_with(&bytes, &limits);
        let pages = &report.data.pages;
        assert_eq!(pages.len(), 2, "{ceiling:?}");
        assert_eq!(pages[0].numbers, [[1, 1]]);
        assert!(pages[0].error.is_none() && pages[0].features.is_some());
        assert_eq!(pages[1].numbers, [[2, 3]]);
        let error = pages[1].error.as_ref().expect("ошибка");
        assert_eq!(error.code, "info.limit");
        assert_eq!(pages[1].boxes, None);
        assert_eq!(report.data.unread, [[2, 3]], "{ceiling:?}");
        let limits_notes = report
            .notes
            .iter()
            .filter(|note| note.code == "info.limit")
            .count();
        assert_eq!(limits_notes, 1, "{ceiling:?}");
    }
}

/// Потолки по умолчанию — таблица Р12 брифа: операторы 2^30, байты лексера 2^34,
/// распаковка 16 ГиБ, элементы 64 000 000, глифы 2^30.
#[test]
fn default_ceilings() {
    assert_eq!(
        Work::default(),
        Work {
            operators: 1 << 30,
            bytes: 1 << 34,
            decoded: 16 << 30,
            items: 64_000_000,
            glyphs: 1 << 30,
        }
    );
    assert_eq!(Limits::default().ceiling, Work::default());
}

/// Распаковка — 64 × P, байты лексера — 1 × P (Р12): потолки `Work::scaled` от малых
/// пределов страницы.
#[test]
fn scaled_ceilings() {
    let scaled = |content: ifpdf_content::Limits| Limits {
        content,
        ceiling: Work::scaled(&content),
    };
    let limits = scaled(ifpdf_content::Limits {
        decoded: 1000,
        ..ifpdf_content::Limits::default()
    });
    // 8 страниц, каждая распаковывает почти P: при 64 × P все полны.
    let mut body = b"0 0 10 10 re f\n".to_vec();
    body.resize(990, b' ');
    let decoded = Doc::new(vec![Page::new(&body, "<<>>"); 8]).bytes();
    let report = report_with(&decoded, &limits);
    assert!(
        report.data.pages.iter().all(|page| page.error.is_none()),
        "{:?}",
        report.data.pages
    );
    let limits = scaled(ifpdf_content::Limits {
        bytes: 1000,
        ..ifpdf_content::Limits::default()
    });
    // Три страницы по 0,6 P байтов лексера: при 1 × P третья — сверх предела.
    let mut body = b"0 0 10 10 re f\n".to_vec();
    body.resize(600, b' ');
    let lexed = Doc::new(vec![Page::new(&body, "<<>>"); 3]).bytes();
    let report = report_with(&lexed, &limits);
    let numbers: Vec<_> = report
        .data
        .pages
        .iter()
        .map(|page| {
            (
                page.numbers.clone(),
                page.error.as_ref().map(|e| e.code.clone()),
            )
        })
        .collect();
    assert_eq!(
        numbers,
        [
            (vec![[1, 2]], None),
            (vec![[3, 3]], Some("info.limit".to_string()))
        ]
    );
}
