//! Замер S1-19 через сам `gsref` (решения Ильи 2026-11-28: порог (Б), край (1)): пары
//! «gs против gs» одного рисунка, сравнение — `run::execute` со стороной «исходное деление»
//! и маской по её покрытию. Не входит в обычный прогон (`#[ignore]`).
//!
//! Список (`docs/tasks/S1-19/method/pairs.py --dump`, `coverage.py --dump`): строки
//! «вариант, исходный рисунок, метка, тип, dpi, пластина покрытия» через табуляцию.
//! Сторона — исходный рисунок (эталон gs того же рецепта), маска M — пиксели, где у неё
//! пластина покрытия не пустая; источник — `Patch` у типов 6, 7 и `Shade` у 1, 4, 5.
//! Эталон — вариант. Итог — TSV: метка, dpi, разрядность, итог страницы и по каждой
//! единице с маской — пиксели M, «плавный цвет», выше порога, сверх допуска, «сдвиг на
//! краю», настоящие, сдвиги, группы с перекосом, перекос страницы, «плавный сдвиг на
//! краю», «трещина», пятна кандидатов допуска и пикселей в наибольшем (решение (А)),
//! крупнейшие области «настоящих» (рамка, пикселей, наибольшая |Δ|).
//!
//! Запуск: `GSREF_SMOOTH_PAIRS=<список> GSREF_SMOOTH_OUT=<итог.tsv> GSREF_SMOOTH_BITS=8,16
//! cargo test --release -p gsref --test smooth_pairs -- --ignored`. Откаты для замера:
//! `GSREF_SMOOTH_SOURCE=shade` — у всех типов источник без края; `GSREF_SMOOTH_T=<T>`,
//! `GSREF_SMOOTH_PER=<N>` и `GSREF_SMOOTH_SPOT=<N>` — порог, допуск и наибольшее пятно в
//! допуске вместо решений (Б), (А) и (1). `GSREF_SMOOTH_JOBS` — параллельных задач (gs и
//! сравнение), по умолчанию 1.
mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use common::*;
use gsref::inputs::{Resolved, Row, Store};
use gsref::run::{Outcome, Plan, execute};
use gsref::side::{Refusal, Side};
use gsref::{Cache, Device, Input, Options, Recipe, Rendered, Samples, Smooth, Source, reference};

struct Pair {
    base: Input,
    source: Source,
    marker: Vec<u8>,
}

struct Base<'a> {
    cache: &'a Cache,
    pairs: BTreeMap<[u8; 32], Pair>,
}

impl Side for Base<'_> {
    fn name(&self) -> String {
        "base".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        self.render_smooth(input, page, recipe).map(|(r, _)| r)
    }

    fn render_smooth(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<Smooth>), Refusal> {
        let pair = self.pairs.get(&input.sha256).expect("пара");
        let (rendered, _) = reference(self.cache, &pair.base, page, recipe).expect("эталон");
        let marker = &rendered
            .plates
            .iter()
            .find(|p| p.name == pair.marker)
            .expect("пластина покрытия")
            .ink;
        let mut smooth = Smooth::new(rendered.width, rendered.height);
        let painted: Vec<bool> = match marker {
            Samples::U8(v) => v.iter().map(|&x| x > 0).collect(),
            Samples::U16(v) => v.iter().map(|&x| x > 0).collect(),
        };
        for (slot, painted) in smooth.sources.iter_mut().zip(painted) {
            if painted {
                *slot = Some(pair.source);
            }
        }
        Ok((rendered, Some(smooth)))
    }
}

/// Крупнейшие области «настоящих» единицы: `x0,y0..x1,y1/пикселей/|Δ|` через `;`.
fn regions(unit: &gsref::UnitResult) -> String {
    let all: Vec<String> = unit
        .regions
        .iter()
        .map(|r| {
            let [x0, y0, x1, y1] = r.bbox;
            format!("{x0},{y0}..{x1},{y1}/{}/{}", r.area, r.max_delta)
        })
        .collect();
    all.join(";")
}

#[test]
#[ignore]
fn smooth_pairs() {
    if !gs_ready("smooth_pairs") {
        return;
    }
    let list = PathBuf::from(std::env::var_os("GSREF_SMOOTH_PAIRS").expect("GSREF_SMOOTH_PAIRS"));
    let out = PathBuf::from(std::env::var_os("GSREF_SMOOTH_OUT").expect("GSREF_SMOOTH_OUT"));
    let bits = std::env::var("GSREF_SMOOTH_BITS").unwrap_or_else(|_| "8".into());
    // Задача — процесс gs и сравнение; по умолчанию одна (правило нагрузки 2026-11-29: gs —
    // по одному процессу).
    let jobs = std::env::var("GSREF_SMOOTH_JOBS").map_or(1, |j| j.parse().unwrap());
    let temp = Temp::new("smooth-pairs");
    let store = Store::open(&temp.path("inputs")).unwrap();
    let cache = cache(&temp, Options::default());
    let resolve = |path: &str, label: &str| -> Input {
        let row = Row {
            line: 1,
            path: path.into(),
            label: Some(label.to_string()),
            pages: vec![1],
            tags: Vec::new(),
            sha256: None,
        };
        match store.resolve(&row).unwrap() {
            Resolved::Ready(input) => input,
            Resolved::Changed { .. } => unreachable!(),
        }
    };
    let mut by_dpi: BTreeMap<u32, Vec<Row>> = BTreeMap::new();
    let mut pairs = BTreeMap::new();
    for (k, line) in fs::read_to_string(&list).unwrap().lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let [variant, base, label, kind, dpi, marker] = f[..] else {
            panic!("строка {}: {line}", k + 1)
        };
        let input = resolve(variant, label);
        let base = resolve(base, &format!("{label}/base"));
        let source = match std::env::var("GSREF_SMOOTH_SOURCE").as_deref() {
            Ok("shade") => Source::Shade,
            _ if matches!(kind, "6" | "7") => Source::Patch,
            _ => Source::Shade,
        };
        pairs.insert(
            input.sha256,
            Pair {
                base,
                source,
                marker: marker.as_bytes().to_vec(),
            },
        );
        by_dpi.entry(dpi.parse().unwrap()).or_default().push(Row {
            line: k + 1,
            path: variant.into(),
            label: Some(label.to_string()),
            pages: vec![1],
            tags: Vec::new(),
            sha256: Some(input.sha256),
        });
    }
    let side = Base {
        cache: &cache,
        pairs,
    };
    let mut thresholds = gsref::Thresholds::default();
    if let Ok(t) = std::env::var("GSREF_SMOOTH_T") {
        thresholds.smooth_shade = gsref::Levels::of_eight(t.parse().unwrap());
    }
    if let Ok(per) = std::env::var("GSREF_SMOOTH_PER") {
        thresholds.smooth_shade_per = per.parse().unwrap();
    }
    if let Ok(spot) = std::env::var("GSREF_SMOOTH_SPOT") {
        thresholds.smooth_shade_spot = spot.parse().unwrap();
    }
    let mut text = String::from(
        "label\tdpi\tbits\tverdict\tunit\tmask\tsmooth\tabove\tover\tedge_shift\tmax_delta\tat_max\treal\tshift\tbiased_groups\tpage_bias\tedge_smooth\tedge_crack\tspots\tspot_max\tregions\n",
    );
    for (dpi, rows) in &by_dpi {
        for b in bits.split(',') {
            let device = if b == "16" {
                Device::Psdcmyk16
            } else {
                Device::Tiffsep
            };
            let recipes = [Recipe::new(device, *dpi)];
            let plan = Plan {
                cache: &cache,
                store: &store,
                rows,
                recipes: &recipes,
                side: Some(&side),
                thresholds: &thresholds,
                jobs,
                progress: None,
            };
            for page in execute(&plan).unwrap() {
                let d = &page.dpis[0];
                let verdict = d.verdict().map_or("—", |v| v.code());
                let Outcome::Compared(results) = &d.outcome else {
                    let _ = writeln!(text, "{}\t{dpi}\t{b}\t{verdict}", page.name);
                    continue;
                };
                for unit in results.units.iter().filter(|u| !u.smooth.is_empty()) {
                    for s in &unit.smooth {
                        let _ = writeln!(
                            text,
                            "{}\t{dpi}\t{b}\t{verdict}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                            page.name,
                            String::from_utf8_lossy(&unit.name),
                            s.mask,
                            s.smooth,
                            s.above,
                            u8::from(s.over),
                            s.edge_shift,
                            s.max_delta,
                            s.at_max,
                            unit.real,
                            unit.shift,
                            unit.biased_groups.len(),
                            u8::from(unit.page_bias),
                            s.edge_smooth,
                            s.edge_crack,
                            s.spots,
                            s.spot_max,
                            regions(unit),
                        );
                    }
                }
            }
        }
    }
    fs::write(&out, text).unwrap();
}
