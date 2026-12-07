//! Бомбы операции аннотаций (бриф S1-57, П1, «Бомбы»): 10⁵ аннотаций на странице и
//! 10⁴ страниц по 10 — время линейно (отношение времени к N у двух размеров ≤ 2,5);
//! `/Annots` — ссылка на массив из 10⁶ `null`; цикл `/Parent` у всплывающих; паник 0.
//! Только release, по одной:
//! `cargo test --release -p ifpdf-content --test edit_annots_bombs -- --ignored --exact <имя>`;
//! пик памяти — `/usr/bin/time -l` на бинарнике теста с тем же фильтром.
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use ifpdf_content::edit::annots::{self, Annotations, Purpose, Report, Types};
use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, ErrorKind, Limits, Name, ObjId, Object,
};

/// PDF 1.7 из тел объектов 1…n по порядку (номер = место + 1); тело пишется прямо в
/// выход.
fn file(count: u32, body: impl Fn(u32, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::with_capacity(count as usize);
    for number in 1..=count {
        offsets.push(out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        body(number, &mut out);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", count + 1).as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            count + 1
        )
        .as_bytes(),
    );
    out
}

/// Словарь объекта `id` документа.
fn dict(doc: &Document, id: u32) -> Dict {
    match &doc
        .get(ObjId::new(id, 0))
        .expect("чтение")
        .expect("объект")
        .body
    {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

/// Прямой `/Annots` страницы `id`.
fn annots_of(doc: &Document, id: u32) -> Vec<Object> {
    match dict(doc, id).get(b"Annots") {
        Some(Object::Array(items)) => items.clone(),
        other => panic!("/Annots — прямой массив: {other:?}"),
    }
}

fn limits() -> Limits {
    Limits {
        entries: 200_000,
        ..Limits::default()
    }
}

fn open(bytes: Vec<u8>, limits: &Limits) -> Document {
    Document::open(Bytes::from(bytes), limits).expect("файл открывается")
}

/// Тройка аннотаций с номера `first`: `Square` (`/F 4`, `/Popup` на следующую),
/// закрытая всплывающая (`/Parent` на `Square`) и скрытый `Circle` (`/F 2`).
fn triple(first: u32, number: u32, page: u32, out: &mut Vec<u8>) {
    let text = match (number - first) % 3 {
        0 => format!(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /P {page} 0 R \
             /Popup {} 0 R >>",
            number + 1
        ),
        1 => format!(
            "<< /Type /Annot /Subtype /Popup /Rect [10 0 20 10] /F 4 /Parent {} 0 R >>",
            number - 1
        ),
        _ => String::from("<< /Type /Annot /Subtype /Circle /Rect [20 0 30 10] /F 2 >>"),
    };
    out.extend_from_slice(text.as_bytes());
}

const CONTENT: &[u8] = b"<< /Length 14 >>\nstream\n0 0 10 10 re f\nendstream";

/// Одна страница с `n` аннотациями (`n` кратно 3): 1 — каталог, 2 — дерево, 3 —
/// страница, 4 — содержимое, 5… — аннотации.
fn one_page(n: u32) -> Vec<u8> {
    file(4 + n, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => {
            out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                  /Annots [",
            );
            for id in 5..5 + n {
                out.extend_from_slice(format!("{id} 0 R ").as_bytes());
            }
            out.extend_from_slice(b"] >>");
        }
        4 => out.extend_from_slice(CONTENT),
        _ => triple(5, number, 3, out),
    })
}

/// `pages` страниц по `per` аннотаций (`per` кратно 3): 1 — каталог, 2 — дерево, 3 —
/// общее содержимое; страница k (с 0) — объект 4 + k·(per + 1), за ней её аннотации.
fn many_pages(pages: u32, per: u32) -> Vec<u8> {
    let step = per + 1;
    let page_of = |k: u32| 4 + k * step;
    file(3 + pages * step, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => {
            out.extend_from_slice(b"<< /Type /Pages /Kids [");
            for k in 0..pages {
                out.extend_from_slice(format!("{} 0 R ", page_of(k)).as_bytes());
            }
            out.extend_from_slice(format!("] /Count {pages} >>").as_bytes());
        }
        3 => out.extend_from_slice(CONTENT),
        _ => {
            let k = (number - 4) / step;
            let page = page_of(k);
            if number == page {
                out.extend_from_slice(
                    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 3 0 R \
                      /Annots [",
                );
                for id in page + 1..page + step {
                    out.extend_from_slice(format!("{id} 0 R ").as_bytes());
                }
                out.extend_from_slice(b"] >>");
            } else {
                triple(page + 1, number, page, out);
            }
        }
    })
}

/// `keep: Only{Square}`, `stamp: All`, печать: всплывающие закрыты и `Circle` скрыт —
/// кандидаты невидимы, сняты; у каждого `Square` снят ключ `/Popup` (Т9). Модель
/// читается на каждой странице.
fn plan() -> Annotations {
    Annotations {
        keep: Types::Only([Name::new("Square")].into_iter().collect()),
        stamp: Types::All,
        purpose: Purpose::Print,
    }
}

/// Время операции (лучшее из трёх, вход каждый раз открыт заново) и её итог.
fn timed(bytes: &[u8], limits: &Limits) -> (Duration, Report, Document) {
    let mut best = None;
    let mut last = None;
    for _ in 0..3 {
        let mut doc = open(bytes.to_vec(), limits);
        let start = Instant::now();
        let report = annots::apply(&mut doc, &plan(), &EditOptions::default()).expect("операция");
        let spent = start.elapsed();
        best = Some(best.map_or(spent, |b: Duration| b.min(spent)));
        last = Some((report, doc));
    }
    let (report, doc) = last.expect("три прогона");
    (best.expect("три прогона"), report, doc)
}

fn check(report: &Report, triples: usize) {
    assert_eq!(report.kept.get(&Name::new("Square")), Some(&triples));
    assert_eq!(report.dropped.get(&Name::new("Popup")), Some(&triples));
    assert_eq!(report.dropped.get(&Name::new("Circle")), Some(&triples));
    assert!(report.stamped.is_empty());
    assert!(report.content_removed);
}

/// Отношение времени к N у большого и малого размера.
fn ratio(small: (Duration, u32), large: (Duration, u32)) -> f64 {
    let per = |(time, n): (Duration, u32)| time.as_secs_f64() / f64::from(n);
    per(large) / per(small)
}

#[test]
#[ignore = "бомба: release, по одной"]
fn many_annotations_on_one_page_linear() {
    let limits = limits();
    let (small, large) = (20_001, 100_002);
    let (t1, report, _) = timed(&one_page(small), &limits);
    check(&report, small as usize / 3);
    let (t2, report, doc) = timed(&one_page(large), &limits);
    check(&report, large as usize / 3);
    // Т9: у оставленных `Square` нет `/Popup`, `/Annots` — только они.
    assert_eq!(annots_of(&doc, 3).len(), large as usize / 3);
    assert!(dict(&doc, 5).get(b"Popup").is_none());
    let r = ratio((t1, small), (t2, large));
    eprintln!("одна страница: {small} — {t1:?}, {large} — {t2:?}, отношение {r:.2}");
    assert!(r <= 2.5, "время не линейно: {r:.2}");
}

#[test]
#[ignore = "бомба: release, по одной"]
fn many_pages_linear() {
    let limits = limits();
    let (small, large) = (2_000, 10_000);
    let (t1, report, _) = timed(&many_pages(small, 9), &limits);
    check(&report, small as usize * 3);
    let (t2, report, _) = timed(&many_pages(large, 9), &limits);
    check(&report, large as usize * 3);
    let r = ratio((t1, small), (t2, large));
    eprintln!("страниц: {small} — {t1:?}, {large} — {t2:?}, отношение {r:.2}");
    assert!(r <= 2.5, "время не линейно: {r:.2}");
}

/// `/Annots` — ссылка на массив из 10⁶ `null` и `Square` в конце: при пределах по
/// умолчанию — `Limit`, при поднятых — `Square` снят, `null` остались, предупреждение
/// `annots.not_annotation`.
#[test]
#[ignore = "бомба: release, по одной"]
fn million_nulls() {
    const NULLS: usize = 1_000_000;
    let bytes = file(6, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
              /Annots 5 0 R >>",
        ),
        4 => out.extend_from_slice(CONTENT),
        5 => {
            out.push(b'[');
            for _ in 0..NULLS {
                out.extend_from_slice(b"null ");
            }
            out.extend_from_slice(b"6 0 R]");
        }
        _ => out.extend_from_slice(b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 >>"),
    });
    let drop_all = Annotations {
        keep: Types::None,
        stamp: Types::None,
        purpose: Purpose::Print,
    };
    let mut doc = open(bytes.clone(), &Limits::default());
    let start = Instant::now();
    let error =
        annots::apply(&mut doc, &drop_all, &EditOptions::default()).expect_err("предел элементов");
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(doc.store().changed().next().is_none());
    eprintln!("10⁶ null, пределы по умолчанию: {:?}", start.elapsed());
    let raised = Limits {
        items: 2_000_000,
        value_items: 2_000_000,
        ..Limits::default()
    };
    let mut doc = open(bytes, &raised);
    let start = Instant::now();
    let report = annots::apply(&mut doc, &drop_all, &EditOptions::default()).expect("операция");
    eprintln!("10⁶ null, поднятые пределы: {:?}", start.elapsed());
    assert_eq!(report.dropped.get(&Name::new("Square")), Some(&1));
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "annots.not_annotation")
    );
    let items = annots_of(&doc, 3);
    assert_eq!(items.len(), NULLS);
    assert!(items.iter().all(|item| *item == Object::Null));
}

/// Цикл `/Parent` у всплывающих: 5 ↔ 6, 7 — сам себе родитель, 8 — на `Square` 9,
/// чей `/Popup` — 8. Все планы — итог или отказ, без паники и зависания.
#[test]
#[ignore = "бомба: release, по одной"]
fn popup_parent_cycle() {
    let bytes = file(9, |number, out| {
        let text = match number {
            1 => String::from("<< /Type /Catalog /Pages 2 0 R >>"),
            2 => String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            3 => String::from(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                 /Annots [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R] >>",
            ),
            4 => String::from_utf8(CONTENT.to_vec()).expect("текст"),
            5 => popup_text(6),
            6 => popup_text(5),
            7 => popup_text(7),
            8 => popup_text(9),
            _ => String::from(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /Popup 8 0 R \
                 /Parent 9 0 R >>",
            ),
        };
        out.extend_from_slice(text.as_bytes());
    });
    let names = |list: &[&str]| -> BTreeSet<Name> { list.iter().map(|n| Name::new(*n)).collect() };
    let start = Instant::now();
    let mut outcomes = Vec::new();
    for keep in [
        Types::None,
        Types::Only(names(&["Popup"])),
        Types::Only(names(&["Square"])),
        Types::Only(names(&["Popup", "Square"])),
    ] {
        for stamp in [Types::None, Types::All] {
            for purpose in [Purpose::Print, Purpose::View] {
                let mut doc = open(bytes.clone(), &Limits::default());
                let plan = Annotations {
                    keep: keep.clone(),
                    stamp: stamp.clone(),
                    purpose,
                };
                let result = annots::apply(&mut doc, &plan, &EditOptions::default());
                if let Err(error) = &result {
                    assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
                    assert!(doc.store().changed().next().is_none());
                }
                outcomes.push(result.is_ok());
            }
        }
    }
    assert!(outcomes.iter().any(|ok| *ok));
    let doc = open(bytes, &Limits::default());
    let page = doc.page(1).expect("страница").expect("читается");
    for purpose in [Purpose::Print, Purpose::View] {
        let _ = page.annotations_for(purpose);
    }
    eprintln!("цикл /Parent: {:?}", start.elapsed());
}

/// Открытая видимая всплывающая с родителем `parent`.
fn popup_text(parent: u32) -> String {
    format!(
        "<< /Type /Annot /Subtype /Popup /Rect [0 0 10 10] /F 4 /Open true /Parent {parent} 0 R >>"
    )
}

/// Одна страница с `n` аннотациями `Square` (`/F 4`) с одним общим видом: 1 — каталог,
/// 2 — дерево, 3 — страница, 4 — содержимое, 5 — вид, 6… — аннотации.
fn one_view(n: u32) -> Vec<u8> {
    file(5 + n, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => {
            out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                  /Annots [",
            );
            for id in 6..6 + n {
                out.extend_from_slice(format!("{id} 0 R ").as_bytes());
            }
            out.extend_from_slice(b"] >>");
        }
        4 => out.extend_from_slice(CONTENT),
        5 => out.extend_from_slice(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >> \
              /Length 14 >>\nstream\n0 0 10 10 re f\nendstream",
        ),
        _ => {
            let x = number % 190;
            out.extend_from_slice(
                format!(
                    "<< /Type /Annot /Subtype /Square /Rect [{x} 0 {} 10] /F 4 \
                     /AP << /N 5 0 R >> >>",
                    x + 10
                )
                .as_bytes(),
            );
        }
    })
}

/// П2, «Бомбы»: 10⁵ аннотаций с одним видом на странице — впечатаны все, в ресурсах
/// страницы одна запись вида, часть впечатывания ≤ 10⁵ · 64 байт, время линейно.
#[test]
#[ignore = "бомба: release, по одной"]
fn many_stamps_of_one_view_linear() {
    let limits = limits();
    let plan = Annotations {
        keep: Types::None,
        stamp: Types::All,
        purpose: Purpose::Print,
    };
    let stamp = |n: u32| {
        let bytes = one_view(n);
        let mut best: Option<Duration> = None;
        let mut last = None;
        for _ in 0..3 {
            let mut doc = open(bytes.clone(), &limits);
            let start = Instant::now();
            let report = annots::apply(&mut doc, &plan, &EditOptions::default()).expect("операция");
            let spent = start.elapsed();
            best = Some(best.map_or(spent, |b| b.min(spent)));
            last = Some((report, doc));
        }
        let (report, doc) = last.expect("три прогона");
        assert_eq!(
            report.stamped.get(&Name::new("Square")),
            Some(&(n as usize))
        );
        (best.expect("три прогона"), doc)
    };
    let (small, large) = (20_000, 100_000);
    let (t1, _) = stamp(small);
    let (t2, doc) = stamp(large);
    let page = dict(&doc, 3);
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("/Resources: {page:?}");
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
        panic!("/XObject: {resources:?}");
    };
    assert_eq!(xobjects.len(), 1, "одна запись вида");
    let Some(Object::Array(parts)) = page.get(b"Contents") else {
        panic!("/Contents");
    };
    let last = parts
        .last()
        .and_then(Object::as_ref_id)
        .expect("часть впечатывания");
    let Body::Stream(stream) = &doc.get(last).expect("часть").expect("есть").body else {
        panic!("часть не поток");
    };
    let mut work = ifpdf_model::filter::Work::new(1 << 30);
    let mut size = 0usize;
    doc.decode(stream, 1 << 30, &mut work, |chunk| size += chunk.len())
        .expect("распаковка");
    assert!(
        size <= large as usize * 64,
        "часть впечатывания: {size} байт"
    );
    let r = ratio((t1, small), (t2, large));
    eprintln!("один вид: {small} — {t1:?}, {large} — {t2:?}, отношение {r:.2}, часть {size} байт");
    assert!(r <= 2.5, "время не линейно: {r:.2}");
}

/// Одна страница: `n` аннотаций по очереди `Square` (остаётся) и `Stamp` (впечатывается,
/// общий вид 5); `/Rect` не пересекаются; `views` — у каждой `Stamp` свой вид (объекты
/// после аннотаций). 1 — каталог, 2 — дерево, 3 — страница, 4 — содержимое, 5 — вид,
/// 6… — аннотации.
fn alternating(n: u32, views: bool) -> Vec<u8> {
    let extra = if views { n } else { 0 };
    file(5 + n + extra, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => {
            out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                  /Annots [",
            );
            for id in 6..6 + n {
                out.extend_from_slice(format!("{id} 0 R ").as_bytes());
            }
            out.extend_from_slice(b"] >>");
        }
        4 => out.extend_from_slice(CONTENT),
        _ if number == 5 || number >= 6 + n => out.extend_from_slice(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >> \
              /Length 14 >>\nstream\n0 0 10 10 re f\nendstream",
        ),
        _ => {
            let at = number - 6;
            let x = f64::from(at) * 2.0;
            let (subtype, view) = if at % 2 == 0 {
                ("Square", 5)
            } else if views {
                ("Stamp", 6 + n + at)
            } else {
                ("Stamp", 5)
            };
            out.extend_from_slice(
                format!(
                    "<< /Type /Annot /Subtype /{subtype} /Rect [{x} 0 {} 1] /F 4 \
                     /AP << /N {view} 0 R >> >>",
                    x + 1.0
                )
                .as_bytes(),
            );
        }
    })
}

/// Ревью диффа П2 (Д3): время операции на `alternating` у двух размеров; отношение к N.
fn alternating_ratio(views: bool, small: u32, large: u32) -> f64 {
    let limits = limits();
    let time = |n: u32| {
        let (spent, report, _) = timed(&alternating(n, views), &limits);
        assert_eq!(
            report.stamped.get(&Name::new("Stamp")),
            Some(&(n as usize / 2))
        );
        assert_eq!(
            report.kept.get(&Name::new("Square")),
            Some(&(n as usize / 2))
        );
        assert!(report.warnings.iter().all(|w| w.code != "annots.order"));
        spent
    };
    let (t1, t2) = (time(small), time(large));
    let r = ratio((t1, small), (t2, large));
    eprintln!("views {views}: {small} — {t1:?}, {large} — {t2:?}, отношение {r:.2}");
    r
}

/// П2, ревью диффа (Д3): оставленные и впечатанные вперемежку, `/Rect` не пересекаются
/// (`annots.order` проверяет каждую пару) — время линейно.
#[test]
#[ignore = "бомба: release, по одной"]
fn order_check_linear() {
    let r = alternating_ratio(false, 20_000, 100_000);
    assert!(r <= 2.5, "время не линейно: {r:.2}");
}

/// П2, ревью диффа (Д3): у каждой впечатанной свой вид (`add_resource` на каждый) — время
/// линейно (размеры — в пределах числа записей xref `limits()`).
#[test]
#[ignore = "бомба: release, по одной"]
fn many_views_linear() {
    let r = alternating_ratio(true, 10_000, 50_000);
    assert!(r <= 2.5, "время не линейно: {r:.2}");
}
