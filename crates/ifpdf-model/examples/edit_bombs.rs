//! Бомбы и пределы правки дерева и атрибутов (бриф S1-26, A7 части 2), release:
//! `cargo run --release -p ifpdf-model --example edit_bombs -- <имя>|all`; пик памяти —
//! `/usr/bin/time -l`. Сводка — в stdout строкой на замер: имя, время, итог.
//!
//! - `rotate-all`, `boxes-all`, `insert-10000`, `remove-5000`, `reorder-reverse` — 10 000
//!   страниц в плоском дереве, одним вызовом, порог 1 с;
//! - `rotate-each-1000`, `insert-each-1000` — по одной правке 1 000 раз, время без порога;
//! - `deep-60` — дерево глубиной 60, `wide-100000` — узел со 100 000 детей
//!   (`Limits { entries: 200_000, .. }`): вставка, удаление, перестановка без
//!   переполнения стека, порог 2 с на правку;
//! - часть 3а: `names-100000` — `add_resource` при 10⁵ имён в категории (порог 10 мс);
//!   `handle-resources-10000` — ресурс на 10 000 страниц одной ручкой (порог 1 с) и по
//!   одной ручке на страницу 1 000 раз (замер).
use std::time::Instant;

use ifpdf_model::{BoxKind, Bytes, Category, Document, Limits, Object, PageSpec, Rect};

/// Файл с таблицей xref из тел по номерам 1…n (тело `None` — свободный номер).
fn file(bodies: &[Option<String>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::with_capacity(bodies.len());
    for (index, body) in bodies.iter().enumerate() {
        match body {
            Some(body) => {
                offsets.push(Some(out.len()));
                out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
            }
            None => offsets.push(None),
        }
    }
    let xref = out.len();
    let size = bodies.len() + 1;
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        match offset {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 00000 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// Плоское дерево: каталог 1, корень 2, страницы 3…n+2.
fn flat(n: usize) -> Vec<u8> {
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", i + 3)).collect();
    let mut bodies = vec![
        Some("<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        Some(format!(
            "<< /Type /Pages /Count {n} /Kids [{}] /MediaBox [0 0 200 100] /Resources << >> >>",
            kids.join(" ")
        )),
    ];
    for _ in 0..n {
        bodies.push(Some("<< /Type /Page /Parent 2 0 R >>".to_string()));
    }
    file(&bodies)
}

/// Цепочка узлов глубиной `depth`, на каждом уровне — страница и следующий узел.
fn deep(depth: usize) -> Vec<u8> {
    // Узел k — номер 2 + 2k, его страница — 3 + 2k.
    let mut bodies = vec![Some("<< /Type /Catalog /Pages 2 0 R >>".to_string())];
    for level in 0..depth {
        let node = 2 + 2 * level;
        let page = node + 1;
        let next = node + 2;
        let count = depth - level;
        let kids = if level + 1 < depth {
            format!("{page} 0 R {next} 0 R")
        } else {
            format!("{page} 0 R")
        };
        let parent = if level == 0 {
            "/MediaBox [0 0 200 100]".to_string()
        } else {
            format!("/Parent {} 0 R", node - 2)
        };
        bodies.push(Some(format!(
            "<< /Type /Pages {parent} /Count {count} /Kids [{kids}] >>"
        )));
        bodies.push(Some(format!("<< /Type /Page /Parent {node} 0 R >>")));
    }
    file(&bodies)
}

fn open(bytes: Vec<u8>, limits: &Limits) -> Document {
    Document::open(Bytes::from(bytes), limits).expect("открытие")
}

fn time(name: &str, limit: Option<f64>, f: impl FnOnce()) {
    let started = Instant::now();
    f();
    let seconds = started.elapsed().as_secs_f64();
    let verdict = match limit {
        Some(limit) if seconds <= limit => format!("ok (≤ {limit} с)"),
        Some(limit) => format!("МЕДЛЕННО (> {limit} с)"),
        None => "замер".to_string(),
    };
    println!("{name}\t{seconds:.4} с\t{verdict}");
}

fn rect(left: f64, bottom: f64, right: f64, top: f64) -> Rect {
    Rect {
        left,
        bottom,
        right,
        top,
    }
}

fn run(name: &str) {
    let limits = Limits::default();
    let n = 10_000;
    let all: Vec<usize> = (1..=n).collect();
    match name {
        "rotate-all" => {
            let mut doc = open(flat(n), &limits);
            time(name, Some(1.0), || {
                doc.rotate(&all, 1).expect("rotate");
            });
            assert_eq!(doc.page(n).unwrap().unwrap().rotate(), 90);
        }
        "boxes-all" => {
            let mut doc = open(flat(n), &limits);
            let edits: Vec<_> = all
                .iter()
                .map(|page| {
                    let shift = (*page % 7) as f64;
                    (*page, BoxKind::Trim, Some(rect(shift, 1.0, 190.0, 90.0)))
                })
                .collect();
            time(name, Some(1.0), || {
                doc.set_boxes(&edits).expect("set_boxes");
            });
        }
        "insert-10000" => {
            let mut doc = open(flat(n), &limits);
            let specs = vec![PageSpec::new(rect(0.0, 0.0, 10.0, 10.0)); n];
            time(name, Some(1.0), || {
                doc.insert_pages(n / 2, &specs).expect("insert");
            });
            assert_eq!(doc.page_count(), 2 * n);
        }
        "remove-5000" => {
            let mut doc = open(flat(n), &limits);
            let half: Vec<usize> = (1..=n).step_by(2).collect();
            time(name, Some(1.0), || {
                doc.remove_pages(&half).expect("remove");
            });
            assert_eq!(doc.page_count(), n / 2);
        }
        "reorder-reverse" => {
            let mut doc = open(flat(n), &limits);
            let order: Vec<usize> = (1..=n).rev().collect();
            time(name, Some(1.0), || {
                doc.reorder_pages(&order).expect("reorder");
            });
        }
        "rotate-each-1000" => {
            let mut doc = open(flat(n), &limits);
            time(name, None, || {
                for page in 1..=1000 {
                    doc.rotate(&[page], 1).expect("rotate");
                }
            });
        }
        "insert-each-1000" => {
            let mut doc = open(flat(n), &limits);
            let spec = [PageSpec::new(rect(0.0, 0.0, 10.0, 10.0))];
            time(name, None, || {
                for _ in 0..1000 {
                    doc.insert_pages(1, &spec).expect("insert");
                }
            });
        }
        "deep-60" => {
            let mut doc = open(deep(60), &limits);
            time("deep-60 insert", Some(2.0), || {
                doc.insert_pages(60, &[PageSpec::new(rect(0.0, 0.0, 5.0, 5.0))])
                    .expect("insert");
            });
            time("deep-60 remove", Some(2.0), || {
                doc.remove_pages(&[59, 60]).expect("remove");
            });
            let order: Vec<usize> = (1..=doc.page_count()).rev().collect();
            time("deep-60 reorder", Some(2.0), || {
                doc.reorder_pages(&order).expect("reorder");
            });
        }
        "wide-100000" => {
            let wide = Limits {
                entries: 200_000,
                ..Limits::default()
            };
            let n = 100_000;
            let mut doc = open(flat(n), &wide);
            time("wide-100000 insert", Some(2.0), || {
                doc.insert_pages(n / 2, &[PageSpec::new(rect(0.0, 0.0, 5.0, 5.0))])
                    .expect("insert");
            });
            time("wide-100000 remove", Some(2.0), || {
                doc.remove_pages(&[1, n]).expect("remove");
            });
            let order: Vec<usize> = (1..=doc.page_count()).rev().collect();
            time("wide-100000 reorder", Some(2.0), || {
                doc.reorder_pages(&order).expect("reorder");
            });
        }
        "wide-100000-remove-half" => {
            // Каждая вторая из 100 000 (ревью диффа посадки 1, п. 3: поиск места в
            // `/Kids` на каждую страницу был квадратичен — 0,754 с у ревьюера).
            let wide = Limits {
                entries: 200_000,
                ..Limits::default()
            };
            let n = 100_000;
            let mut doc = open(flat(n), &wide);
            let half: Vec<usize> = (2..=n).step_by(2).collect();
            time("wide-100000 remove-half", None, || {
                doc.remove_pages(&half).expect("remove");
            });
        }
        "names-100000" => {
            let entries: Vec<String> = (1..=100_000).map(|n| format!("/pdfe{n} {n}")).collect();
            let bodies = vec![
                Some("<< /Type /Catalog /Pages 2 0 R >>".to_string()),
                Some("<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 10 10] >>".to_string()),
                Some(format!(
                    "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << {} >> >> >>",
                    entries.join(" ")
                )),
            ];
            // 10⁵ пар в одном словаре — на пределе `entries` по умолчанию.
            let wide = Limits {
                entries: 200_000,
                ..Limits::default()
            };
            let mut doc = open(file(&bodies), &wide);
            let none = std::collections::BTreeSet::new();
            time(name, Some(0.01), || {
                doc.add_resource(1, Category::ExtGState, Object::Int(0), None, &none)
                    .expect("add_resource");
            });
        }
        "handle-resources-10000" => {
            // Одна пересборка на `edit_pages`: ресурс на каждой из 10 000 страниц одной
            // ручкой; по одной ручке на страницу — 1 000 вызовов для сравнения.
            let mut doc = open(flat(n), &limits);
            let none = std::collections::BTreeSet::new();
            time(
                "handle-resources-10000 одна ручка",
                Some(1.0),
                || {
                    doc.edit_pages(|edit| {
                        for page in 1..=n {
                            edit.add_resource(
                                page,
                                Category::XObject,
                                Object::Int(1),
                                None,
                                &none,
                            )?;
                        }
                        Ok(())
                    })
                    .expect("edit_pages");
                },
            );
            let mut doc = open(flat(n), &limits);
            time("handle-resources-1000 по одной", None, || {
                for page in 1..=1000 {
                    doc.add_resource(page, Category::XObject, Object::Int(1), None, &none)
                        .expect("add_resource");
                }
            });
        }
        other => panic!("нет бомбы {other}"),
    }
}

const ALL: [&str; 12] = [
    "rotate-all",
    "boxes-all",
    "insert-10000",
    "remove-5000",
    "reorder-reverse",
    "rotate-each-1000",
    "insert-each-1000",
    "deep-60",
    "wide-100000",
    "wide-100000-remove-half",
    "names-100000",
    "handle-resources-10000",
];

fn main() {
    let name = std::env::args().nth(1).unwrap_or_else(|| "all".to_string());
    if name == "all" {
        for name in ALL {
            run(name);
        }
    } else {
        run(&name);
    }
}
