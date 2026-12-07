//! Запас пределов (бриф S1-14, «пределы, наибольшее на корпусе и синтетике при 600 dpi и
//! запас»; бриф S1-15, Р14 — счёт цвета и плашки) и `pdf.gs_limit` на готовых страницах
//! корпуса (A4). `#[ignore]`: нужен список `corpus-private/s115/ready.tsv` основной копии
//! (пример `census` после S1-15; до неё — `s114/ready.tsv`).
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test corpus -- --ignored --nocapture
//! ```

#[path = "synthetic/cases.rs"]
#[allow(dead_code)]
mod cases;
mod common;

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::Expect;
use common::*;
use ifpdf_render::{ColorLimits, Error, Limits, Rendered, render};

/// Наибольшее по каждому счёту и где оно.
#[derive(Default)]
struct Max {
    pixels: (u64, String),
    edges: (u64, String),
    records: (u64, String),
    work: (u64, String),
    memory: (u64, String),
    function_ops: (u64, String),
    links: (u64, String),
    decoded: (u64, String),
    color_memory: (u64, String),
    spots: (u64, String),
}

impl Max {
    fn add(&mut self, rendered: &Rendered, name: &str) {
        let put = |slot: &mut (u64, String), v: u64| {
            if v > slot.0 {
                *slot = (v, name.to_string());
            }
        };
        let spent = &rendered.spent;
        put(&mut self.pixels, spent.pixels);
        put(&mut self.edges, spent.edges as u64);
        put(&mut self.records, spent.records);
        put(&mut self.work, spent.work);
        put(&mut self.memory, spent.memory);
        put(&mut self.function_ops, spent.color.function_ops);
        put(&mut self.links, spent.color.links as u64);
        put(&mut self.decoded, spent.color.decoded);
        put(&mut self.color_memory, spent.color.memory);
        // Плоскости плашек со своим буфером (предел `spots`): именованные и общий буфер.
        let shared = rendered.plates.shared.is_some() as u64;
        put(
            &mut self.spots,
            (rendered.plates.planes.len() as u64).saturating_sub(4) + shared,
        );
    }

    /// Таблица и проверка запаса: предел по умолчанию ≥ 100 × наибольшего, кроме
    /// `pixels` и `memory` (их задаёт размер страницы, запас — сколько раз страница
    /// перекрашена). Счёт цвета (S1-15, Р14; ответ координатора в `review.md` S1-15):
    /// `function_ops` — ≥ 1000×; `decoded` и `cache` — ≥ 16× (их задаёт один профиль
    /// CMYK и его связь); `links` и `spots` — только в таблице (обоснование числом).
    fn report(&self, title: &str) {
        let limits = Limits::default();
        eprintln!("{title}: счёт\tнаибольшее\tпредел\tзапас\tгде");
        let rows = [
            ("pixels", &self.pixels, limits.pixels),
            ("edges", &self.edges, limits.edges as u64),
            ("records", &self.records, limits.records),
            ("work", &self.work, limits.work),
            ("memory", &self.memory, limits.memory),
        ];
        for (what, (max, at), limit) in rows {
            let margin = limit / (*max).max(1);
            eprintln!("{title}: {what}\t{max}\t{limit}\t{margin}×\t{at}");
            if !matches!(what, "pixels" | "memory") {
                assert!(margin >= 100, "{title}: запас {what} {margin}× < 100×");
            }
        }
        let color = ColorLimits::default();
        let rows = [
            (
                "function_ops",
                &self.function_ops,
                color.function_ops,
                Some(1000),
            ),
            ("links", &self.links, color.links as u64, None),
            ("decoded", &self.decoded, color.decoded as u64, Some(16)),
            ("cache", &self.color_memory, color.cache as u64, Some(16)),
            ("spots", &self.spots, color.spots as u64, None),
        ];
        let mut short = Vec::new();
        for (what, (max, at), limit, least) in rows {
            let margin = limit / (*max).max(1);
            eprintln!("{title}: {what}\t{max}\t{limit}\t{margin}×\t{at}");
            if let Some(least) = least
                && margin < least
            {
                short.push(format!("{what} {margin}× < {least}×"));
            }
        }
        assert!(
            short.is_empty(),
            "{title}: запас меньше порога: {}",
            short.join(", ")
        );
    }
}

/// Синтетика при 600 dpi (страницы не больше 100 × 100 pt) или при своём разрешении.
#[test]
#[ignore]
fn synthetic_spent_at_600() {
    let mut max = Max::default();
    for case in cases::all() {
        if !matches!(case.expect, Expect::Match) {
            continue;
        }
        let dpi = *case.dpis.iter().max().unwrap();
        let doc = open(&case.pdf);
        let page = doc.page(1).unwrap().unwrap();
        let mut options = common::gs_options(dpi);
        options.page_box = case.page_box;
        let rendered = render(&doc, &page, &options).unwrap();
        max.add(&rendered, &format!("{} {dpi}", case.name));
    }
    max.report("синтетика");
}

/// Готовые страницы корпуса при 600 dpi: `Ok`, без `pdf.gs_limit`; наибольшие счёты.
/// `NotReady` только «Илья» (жалоба gs перевода цвета) — счётом, без ошибки.
#[test]
#[ignore]
fn ready_corpus_at_600() {
    let root = gsref::cli::main_checkout().expect("основная копия");
    let list = root.join("corpus-private/s115/ready.tsv");
    let text = std::fs::read_to_string(&list).expect("corpus-private/s115/ready.tsv");
    let rows: Vec<(String, String, usize)> = text
        .lines()
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c[0].to_string(), c[1].to_string(), c[2].parse().unwrap())
        })
        .collect();
    let max = Mutex::new(Max::default());
    let errors = Mutex::new(Vec::new());
    let complaints = AtomicUsize::new(0);
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((path, label, number)) = rows.get(k) else {
                        break;
                    };
                    let name = if label.is_empty() {
                        format!("строка {} стр. {number}", k + 1)
                    } else {
                        format!("{label} стр. {number}")
                    };
                    let bytes = std::fs::read(path).unwrap();
                    let doc = open(&bytes);
                    let page = doc.page(*number).unwrap().unwrap();
                    match render(&doc, &page, &common::gs_options(600)) {
                        Ok(r) => {
                            if r.warnings.iter().any(|w| w.code == "pdf.gs_limit") {
                                errors.lock().unwrap().push(format!("{name}: pdf.gs_limit"));
                            }
                            max.lock().unwrap().add(&r, &name);
                        }
                        // Жалоба gs перевода цвета (S1-15, Р11: «Илья: gs_repair …») —
                        // «не умеем» A4, не ошибка предела.
                        Err(Error::NotReady(missing))
                            if missing.iter().all(|m| m.task == "Ilya") =>
                        {
                            complaints.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(e) => errors.lock().unwrap().push(format!("{name}: {}", e.code())),
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().unwrap();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    eprintln!(
        "корпус: страниц {}, «не умеем» с жалобой gs {}",
        rows.len(),
        complaints.into_inner()
    );
    max.into_inner().unwrap().report("корпус");
}
