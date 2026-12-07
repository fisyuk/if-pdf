//! A2 и A3 брифа S1-36 на файлах. Опора — рендер одной полосой, один поток, один проход
//! (`render`); сравниваются отсчёты пластин (хеш по строкам), имена, эквиваленты,
//! предупреждения, жалобы, `Spent` (кроме `memory`) и ошибки (`pixels`/`memory` — вид и
//! предел, Р4).
//!
//! - `S136_SET=corpus` — все страницы файлов `corpus-private/s112/stand_list.txt`
//!   основной копии: случайная высота полосы на страницу, все потоки (A2).
//! - `S136_SET=prod` — `prod-1…3`, `b2`, `b3`, `b4`: случайная высота; T = 1 в памяти,
//!   2 прохода при T = 4 и 5 проходов при всех потоках (A2). С `S136_A3=1` — вместо них
//!   проходы по плану памяти (`S136_A3_GIB`, умолчание 4 и 16 ГиБ) при T = 1 и всех, и
//!   3 повтора при меньшем пределе и всех потоках (A3).
//!
//! `S136_DPI` (через запятую), `S136_JOBS` (страниц сразу, 1), `S136_SEED` (36),
//! `S136_MEMORY_GIB` — предел опоры (28). Отказ пределом работы проходами при опоре `Ok`
//! — повтор с пределами × 64 (как `common::render`). Метки — `bN-NN`, `prod-N`, у корпуса
//! — 12 знаков sha256 файла и номер страницы. Файлы списка, которых нет на диске, —
//! пропуск числом в итоге, не расхождение (решение координатора, посадка 3, A2 на
//! корпусе, п. 2).
//!
//! При отказе страницы сравниваются ошибка целиком (код, текст, предел, `need`) и `Spent`
//! без `memory` и `pixels`: `pixels` — аддитивный счётчик Б, на момент отказа он зависит
//! от того, сколько закраски успело пройти, и сравнивается только видом и пределом отказа
//! (Р4, расширено на любой отказ — решение координатора, посадка 3, A2 на корпусе, п. 1).
//! `S136_ONLY` — только страницы `метка:номер` (через запятую); `S136_REFUSALS=1` — на
//! страницах, где опора отказывает, вместо вариантов набора 3 повтора × T = 1 и все ×
//! полоса по плану (0) и случайная, в памяти: ошибка — та же, что у опоры.
//!
//! ```sh
//! S136_SET=prod S136_DPI=72,300 cargo test --release -p ifpdf-render --test bands_files \
//!   -- --ignored --nocapture
//! ```

mod common;

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Error, Options, Plates, Rendered, Samples, Spent};

fn env<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Файлы набора: метка и путь.
fn files(set: &str) -> Vec<(String, PathBuf)> {
    let root = gsref::cli::main_checkout().expect("основная копия");
    match set {
        "corpus" => std::fs::read_to_string(root.join("corpus-private/s112/stand_list.txt"))
            .expect("stand_list.txt")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let bytes = std::fs::read(l).unwrap_or_default();
                (
                    gsref::hex(&gsref::sha256(&bytes))[..12].to_string(),
                    PathBuf::from(l),
                )
            })
            .collect(),
        "prod" => {
            let base = root.join("corpus-private/prod");
            let mut out: Vec<(String, PathBuf)> = (1..=3)
                .map(|k| (format!("prod-{k}"), base.join(format!("prod-{k}.pdf"))))
                .collect();
            for batch in ["b2", "b3", "b4"] {
                let mut names: Vec<PathBuf> = std::fs::read_dir(base.join(batch))
                    .expect("пачка")
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "pdf"))
                    .collect();
                names.sort();
                for p in names {
                    let stem = p.file_stem().unwrap().to_string_lossy().into_owned();
                    out.push((stem, p));
                }
            }
            out
        }
        other => panic!("S136_SET={other}: corpus или prod"),
    }
}

/// Хеши плоскостей: строки по порядку, каждая — одним `write`.
#[derive(Clone)]
struct Hashes(Vec<DefaultHasher>);

impl Hashes {
    fn add(&mut self, plates: &Plates) {
        if self.0.is_empty() {
            self.0 = vec![DefaultHasher::new(); plates.planes.len()];
        }
        let w = plates.width as usize;
        for (h, plane) in self.0.iter_mut().zip(&plates.planes) {
            for y in 0..plates.height as usize {
                match &plane.samples {
                    Samples::U8(v) => h.write(&v[y * w..(y + 1) * w]),
                    Samples::U16(v) => {
                        for s in &v[y * w..(y + 1) * w] {
                            h.write(&s.to_le_bytes());
                        }
                    }
                }
            }
        }
    }

    fn finish(&self) -> Vec<u64> {
        self.0.iter().map(Hasher::finish).collect()
    }
}

/// Итог без отсчётов: то, что сравнивает A2.
fn view(result: &Result<Rendered, Error>, spent: &Spent, content: &dyn std::fmt::Debug) -> String {
    match result {
        Ok(r) => {
            let mut inner = r.spent;
            inner.memory = 0;
            let names: Vec<_> = r
                .plates
                .planes
                .iter()
                .map(|p| (&p.name, &p.equivalent))
                .collect();
            format!(
                "{:?} {:?} {:?} {:?} {inner:?} {:?} {:?} {} × {}",
                names,
                r.warnings,
                r.repairs,
                r.skipped,
                r.content,
                r.smooth,
                r.plates.width,
                r.plates.height
            )
        }
        Err(Error::Limit {
            what: what @ ("pixels" | "memory"),
            limit,
            ..
        }) => format!("{what} {limit}"),
        Err(e) => {
            let mut s = *spent;
            (s.memory, s.pixels) = (0, 0);
            format!("{e} | {e:?} {s:?} {content:?}")
        }
    }
}

/// Опора: одна полоса, один поток, страница в памяти.
fn reference(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    o: &Options,
) -> (String, Vec<u64>, u32) {
    let mut o = o.clone();
    o.band_rows = u32::MAX;
    o.threads = 1;
    let (result, spent, content) = ifpdf_render::render_measured(doc, page, &o);
    let mut h = Hashes(Vec::new());
    let height = match &result {
        Ok(r) => {
            h.add(&r.plates);
            r.plates.height
        }
        Err(_) => 0,
    };
    (view(&result, &spent, &content), h.finish(), height)
}

/// Потоковый рендер с хешами строк; проходов.
fn rows(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    o: &Options,
) -> (Result<(), Error>, String, Vec<u64>, u32) {
    let mut h = Hashes(Vec::new());
    let mut passes = 0u32;
    let (result, spent, content) = {
        let mut sink = |_: u32, p: Plates| {
            passes += 1;
            h.add(&p);
            Ok(())
        };
        ifpdf_render::render_rows_measured(doc, page, o, &mut sink)
    };
    let v = view(&result, &spent, &content);
    (result.map(|_| ()), v, h.finish(), passes)
}

#[test]
#[ignore]
fn bands_on_files() {
    let set: String = env("S136_SET", "prod".to_string());
    let dpis: Vec<u32> = env("S136_DPI", "72".to_string())
        .split(',')
        .map(|d| d.parse().expect("S136_DPI"))
        .collect();
    let jobs: usize = env("S136_JOBS", 1);
    let seed: u64 = env("S136_SEED", 36);
    let a3 = env("S136_A3", 0u8) == 1;
    let gibs: Vec<u64> = env("S136_A3_GIB", "4,16".to_string())
        .split(',')
        .map(|d| d.parse().expect("S136_A3_GIB"))
        .collect();
    let memory: u64 = env("S136_MEMORY_GIB", 28u64) << 30;
    let refusals_mode = env("S136_REFUSALS", 0u8) == 1;
    let only: Vec<(String, usize)> = env("S136_ONLY", String::new())
        .split(',')
        .filter(|x| !x.is_empty())
        .map(|x| {
            let (label, number) = x.split_once(':').expect("S136_ONLY: метка:номер");
            (label.to_string(), number.parse().expect("S136_ONLY: номер"))
        })
        .collect();
    let all = std::thread::available_parallelism().map_or(1, |n| n.get());
    let files = files(&set);
    eprintln!(
        "набор {set}, файлов {}, dpi {dpis:?}, зерно {seed}, A3 {a3}",
        files.len()
    );
    let next = AtomicUsize::new(0);
    let bad = Mutex::new(Vec::<String>::new());
    let refusals = Mutex::new(std::collections::HashMap::<(String, u64), String>::new());
    // страниц, вариантов, повторов с пределами × 64, отказов опоры, файлов нет на диске
    let counts = Mutex::new([0u64; 5]);
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::Relaxed);
                let Some((label, path)) = files.get(k) else { break };
                if !only.is_empty() && !only.iter().any(|(l, _)| l == label) {
                    continue;
                }
                if !path.exists() {
                    counts.lock().unwrap()[4] += 1;
                    continue;
                }
                let Ok(bytes) = std::fs::read(path) else {
                    bad.lock().unwrap().push(format!("{label}: не читается"));
                    continue;
                };
                let Ok(doc) = ifpdf_model::Document::open(bytes.into(), &Default::default()) else {
                    eprintln!("{label}: не открывается");
                    continue;
                };
                for number in 1..=doc.page_count() {
                    if !only.is_empty() && !only.iter().any(|(l, n)| l == label && *n == number) {
                        continue;
                    }
                    let Some(Ok(page)) = doc.page(number) else {
                        eprintln!("{label} стр. {number}: страница не открывается");
                        continue;
                    };
                    for &dpi in &dpis {
                        let name = format!("{label} стр. {number} {dpi} dpi");
                        let mut o = Options::new(dpi);
                        o.limits.memory = memory;
                        let started = std::time::Instant::now();
                        let (want, want_h, height) = reference(&doc, &page, &o);
                        let mut turn = seed ^ (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (number as u64) << 32 ^ u64::from(dpi);
                        let mut random = || {
                            turn = turn.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                            1 + (turn >> 58) as u32
                        };
                        // (полоса, потоки, строк в проходе или 0 — по плану, предел памяти, в памяти)
                        let mut variants: Vec<(u32, usize, u32, u64, bool)> = Vec::new();
                        if refusals_mode && !want.starts_with('[') {
                            for _ in 0..3 {
                                for t in [1, all] {
                                    for b in [0, random()] {
                                        variants.push((b, t, 0, memory, true));
                                    }
                                }
                            }
                        } else if a3 {
                            for &g in &gibs {
                                for t in [1, all] {
                                    variants.push((0, t, 0, g << 30, false));
                                }
                            }
                            for _ in 0..3 {
                                variants.push((0, all, 0, gibs[0] << 30, false));
                            }
                        } else if set == "corpus" {
                            variants.push((random(), all, 0, memory, true));
                        } else {
                            variants.push((random(), 1, 0, memory, true));
                            variants.push((random(), 4, height.div_ceil(2).max(1), memory, false));
                            variants.push((random(), all, height.div_ceil(5).max(1), memory, false));
                        }
                        let mut line = Vec::new();
                        for (band_rows, threads, pass_rows, mem, whole) in variants {
                            let mut v = o.clone();
                            (v.band_rows, v.threads, v.pass_rows, v.limits.memory) = (band_rows, threads, pass_rows, mem);
                            let (got, got_h, passes) = if whole {
                                let (r, s, c) = ifpdf_render::render_measured(&doc, &page, &v);
                                let mut h = Hashes(Vec::new());
                                if let Ok(r) = &r {
                                    h.add(&r.plates);
                                }
                                (view(&r, &s, &c), h.finish(), 1)
                            } else {
                                let (r, mut g, mut gh, mut p) = rows(&doc, &page, &v);
                                let refused_work = matches!(&r, Err(Error::Limit { what, .. }) if *what != "memory");
                                if refused_work && want.starts_with('[') {
                                    scale_work(&mut v, 64);
                                    (_, g, gh, p) = rows(&doc, &page, &v);
                                    counts.lock().unwrap()[2] += 1;
                                }
                                (g, gh, p)
                            };
                            // A3: отказ `memory` плана — один и тот же при любых T на том же
                            // пределе; иначе — как опора.
                            let same = if a3 && got.starts_with("memory") {
                                let mut seen = refusals.lock().unwrap();
                                let at = seen.entry((name.clone(), mem)).or_insert_with(|| got.clone());
                                *at == got
                            } else {
                                got == want && got_h == want_h
                            };
                            line.push(format!("B{band_rows}/T{threads}/R{pass_rows}/{}Г: {passes}", mem >> 30));
                            counts.lock().unwrap()[1] += 1;
                            if !same {
                                bad.lock().unwrap().push(format!("{name}: {band_rows}/{threads}/{pass_rows}/{mem}\n  {got}\n  {want}"));
                            }
                        }
                        let mut c = counts.lock().unwrap();
                        c[0] += 1;
                        if !want.starts_with('[') {
                            c[3] += 1;
                        }
                        drop(c);
                        eprintln!("{name}: {:.1} с; опора {}; {}", started.elapsed().as_secs_f64(), if want.starts_with('[') { "Ok" } else { want.split(' ').next().unwrap_or("") }, line.join(", "));
                    }
                }
            });
        }
    });
    let c = counts.into_inner().unwrap();
    let bad = bad.into_inner().unwrap();
    eprintln!(
        "итог: страниц × dpi {}, вариантов {}, повторов с пределами × 64 {}, отказов опоры {}, файлов нет на диске {}, расхождений {}",
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        bad.len()
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
