//! A2 and A3 of brief S1-36 on files. The baseline — a render with one band, one thread, one pass
//! (`render`); compared are the plate samples (a hash by rows), the names, the equivalents, the
//! warnings, the complaints, `Spent` (except `memory`) and the errors (`pixels`/`memory` — the kind
//! and the limit, R4).
//!
//! - `S136_SET=corpus` — all pages of the files of `corpus-private/s112/stand_list.txt` of the main
//!   copy: a random band height per page, all threads (A2).
//! - `S136_SET=prod` — `prod-1…3`, `b2`, `b3`, `b4`: a random height; T = 1 in memory, 2 passes at
//!   T = 4 and 5 passes at all threads (A2). With `S136_A3=1` — instead of them the passes by the
//!   memory plan (`S136_A3_GIB`, default 4 and 16 GiB) at T = 1 and all, and 3 repeats at a smaller
//!   limit and all threads (A3).
//!
//! `S136_DPI` (comma-separated), `S136_JOBS` (pages at once, 1), `S136_SEED` (36),
//! `S136_MEMORY_GIB` — the baseline limit (28). A refusal by the work limit by passes when the
//! baseline is `Ok` — a repeat with limits × 64 (as `common::render`). The labels are `bN-NN`,
//! `prod-N`, for the corpus — 12 characters of the file's sha256 and the page number. Files of the
//! list that are not on disk — a skip counted in the total, not a divergence (the coordinator's
//! decision, part 3, A2 on the corpus, item 2).
//!
//! On a page refusal the whole error (code, text, limit, `need`) and `Spent` without `memory` and
//! `pixels` are compared: `pixels` is the additive counter B, at the moment of the refusal it
//! depends on how much painting managed to pass, and is compared only by the kind and the limit of
//! the refusal (R4, extended to any refusal — the coordinator's decision, part 3, A2 on the corpus,
//! item 1). `S136_ONLY` — only the pages `label:number` (comma-separated); `S136_REFUSALS=1` — on
//! the pages where the baseline refuses, instead of the set variants 3 repeats × T = 1 and all × a
//! band by the plan (0) and a random one, in memory: the error is the same as the baseline's.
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

/// The files of the set: the label and the path.
fn files(set: &str) -> Vec<(String, PathBuf)> {
    let root = gsref::cli::main_checkout().expect("main copy");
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
                    .expect("batch")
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
        other => panic!("S136_SET={other}: corpus or prod"),
    }
}

/// The plane hashes: the rows in order, each by one `write`.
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

/// The result without samples: what A2 compares.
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

/// The baseline: one band, one thread, the page in memory.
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

/// A streaming render with row hashes; passes.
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
            let (label, number) = x.split_once(':').expect("S136_ONLY: label:number");
            (
                label.to_string(),
                number.parse().expect("S136_ONLY: number"),
            )
        })
        .collect();
    let all = std::thread::available_parallelism().map_or(1, |n| n.get());
    let files = files(&set);
    eprintln!(
        "set {set}, files {}, dpi {dpis:?}, seed {seed}, A3 {a3}",
        files.len()
    );
    let next = AtomicUsize::new(0);
    let bad = Mutex::new(Vec::<String>::new());
    let refusals = Mutex::new(std::collections::HashMap::<(String, u64), String>::new());
    // pages, variants, repeats with limits × 64, baseline refusals, files not on disk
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
                    eprintln!("{label}: does not open");
                    continue;
                };
                for number in 1..=doc.page_count() {
                    if !only.is_empty() && !only.iter().any(|(l, n)| l == label && *n == number) {
                        continue;
                    }
                    let Some(Ok(page)) = doc.page(number) else {
                        eprintln!("{label} p. {number}: the page does not open");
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
                        // (band, threads, rows per pass or 0 — by the plan, the memory limit, in
                        // memory)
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
                            // A3: the plan's `memory` refusal is the same at any T on the same
                            // limit; otherwise — as the baseline.
                            let same = if a3 && got.starts_with("memory") {
                                let mut seen = refusals.lock().unwrap();
                                let at = seen.entry((name.clone(), mem)).or_insert_with(|| got.clone());
                                *at == got
                            } else {
                                got == want && got_h == want_h
                            };
                            line.push(format!("B{band_rows}/T{threads}/R{pass_rows}/{}G: {passes}", mem >> 30));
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
                        eprintln!("{name}: {:.1} s; baseline {}; {}", started.elapsed().as_secs_f64(), if want.starts_with('[') { "Ok" } else { want.split(' ').next().unwrap_or("") }, line.join(", "));
                    }
                }
            });
        }
    });
    let c = counts.into_inner().unwrap();
    let bad = bad.into_inner().unwrap();
    eprintln!(
        "total: pages × dpi {}, variants {}, repeats with limits × 64 {}, baseline refusals {}, files missing on disk {}, divergences {}",
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        bad.len()
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
