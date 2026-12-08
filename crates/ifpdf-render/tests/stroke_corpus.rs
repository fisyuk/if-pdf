//! The margin of the stroke limits (brief S1-24, R14: 'checks the defaults against the largest on
//! the corpus (digest R16) and on synthetics at 600 dpi'), `pdf.gs_limit` on the ready pages of the
//! corpus (A4) and the time per page of the digest (A8, for reference). `#[ignore]`, release:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test stroke_corpus -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The lists are `corpus-private/s124/ready.tsv` and `corpus-private/s124/digest/list72.txt` of the
//! main copy (the examples `census` and `stroke_digest`).
//!
//! Results (`differs-*.tsv`, `digest-contour.tsv`) go into `PDFE_STROKE_CORPUS_OUT`, else
//! `<copy>/target/tmp/stroke_corpus` (`CARGO_TARGET_TMPDIR`, S1-82); `digest_contours_against_gs`
//! reads `differs-digest.tsv` from the same folder. The output path goes to stderr, run with `--
//! --no-capture` to see it. `cargo clean` and removing the worktree erase `target/`: for long runs
//! set `PDFE_STROKE_CORPUS_OUT` outside it. The former layout — `PDFE_STROKE_CORPUS_OUT=<main
//! checkout>/corpus-private/s124`.

#[path = "stroke/cases.rs"]
#[allow(dead_code)]
mod cases;
mod common;
#[path = "stroke/contour.rs"]
mod contour;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use common::*;
use ifpdf_render::{Error, Limits, Spent, render};

/// The largest of each count and where it is.
#[derive(Default)]
struct Max {
    rows: Vec<(&'static str, u64, String)>,
}

impl Max {
    fn add(&mut self, spent: &Spent, name: &str) {
        let values = [
            ("stroke_segments", spent.stroke_segments),
            ("stroke_edges", spent.stroke_edges),
            ("stroke_thin_pixels", spent.stroke_thin_pixels),
            ("work", spent.work),
            ("memory", spent.memory),
            ("strokes", spent.strokes),
            ("gradient_after", spent.gradient_after),
            ("stroke_gs_differs", spent.stroke_gs_differs),
        ];
        if self.rows.is_empty() {
            self.rows = values.iter().map(|(w, _)| (*w, 0, String::new())).collect();
        }
        for (slot, (_, v)) in self.rows.iter_mut().zip(values) {
            if v > slot.1 {
                slot.1 = v;
                slot.2 = name.to_string();
            }
        }
    }

    /// The table: the largest, the limit, the margin. Under 100×: explain in `result.md`.
    fn report(&self, title: &str) {
        let l = Limits::default();
        eprintln!("{title}: count\tlargest\tlimit\tmargin\twhere");
        for (what, max, at) in &self.rows {
            let limit = match *what {
                "stroke_segments" => Some(l.stroke_segments),
                "stroke_edges" => Some(l.stroke_edges),
                "stroke_thin_pixels" => Some(l.stroke_thin_pixels),
                "work" => Some(l.work),
                "memory" => Some(l.memory),
                _ => None,
            };
            match limit {
                Some(limit) => {
                    let margin = limit / (*max).max(1);
                    eprintln!("{title}: {what}\t{max}\t{limit}\t{margin}×\t{at}");
                }
                None => eprintln!("{title}: {what}\t{max}\t—\t—\t{at}"),
            }
        }
    }
}

/// Output folder of the results (S1-82): `PDFE_STROKE_CORPUS_OUT`, else
/// `<copy>/target/tmp/stroke_corpus`; created, its path printed to stderr.
fn out_dir(test: &str) -> PathBuf {
    let out = std::env::var_os("PDFE_STROKE_CORPUS_OUT").map_or_else(
        || PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("stroke_corpus"),
        PathBuf::from,
    );
    eprintln!("{test}: output {}", out.display());
    std::fs::create_dir_all(&out).unwrap();
    out
}

fn main_copy() -> PathBuf {
    gsref::cli::main_checkout().expect("the main copy")
}

#[test]
#[ignore]
fn stroke_synthetic_spent_at_600() {
    let mut max = Max::default();
    for case in cases::all() {
        let doc = open(&case.pdf);
        let page = doc.page(1).unwrap().unwrap();
        match render(&doc, &page, &common::gs_options(600)) {
            Ok(r) => max.add(&r.spent, &format!("{} 600", case.name)),
            Err(e) => eprintln!("{}: {}", case.name, e.code()),
        }
    }
    max.report("stroke synthetics");
}

/// The ready pages of the corpus at 600 dpi: `Ok`, without `pdf.gs_limit`; the largest counts.
/// `NotReady` is only a list: the census does not see the gs complaint about the ICC profile stream
/// (the same 5 pages 'not supported' at the stand, `measurements.md` §7). One more list is the
/// refusal `Error::Limit { what: "memory" }` on a page without a stroke (`ready.tsv` has no
/// `stroke` flag): the planes of the page exceed the limit, a refusal before allocation (principle
/// 7; the coordinator's decision on the repeated review, item 1). Any other refusal and any limit
/// on a page with a stroke is a failure.
#[test]
#[ignore]
fn stroke_ready_corpus_at_600() {
    let list = main_copy().join("corpus-private/s124/ready.tsv");
    let text = std::fs::read_to_string(&list).expect("corpus-private/s124/ready.tsv");
    let rows: Vec<(String, String, usize, bool)> = text
        .lines()
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            // The label is a file hash and the page: the corpus file name does not go into the
            // output.
            (
                c[0].to_string(),
                c[4].chars().take(12).collect(),
                c[2].parse().unwrap(),
                c[3].split(',').any(|tag| tag == "stroke"),
            )
        })
        .collect();
    let max = Mutex::new(Max::default());
    let errors = Mutex::new(Vec::new());
    let unready = Mutex::new(Vec::new());
    let oversized = Mutex::new(Vec::new());
    let next = AtomicUsize::new(0);
    // Two threads (Ilya's decision of 2026-11-29 about the load): the page memory is held by the
    // `memory` limit (4 GiB by default); a page whose planes at 600 dpi need more is refused before
    // allocation (the corpus has one: 57.6 GB, without a stroke).
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((path, label, number, stroked)) = rows.get(k) else {
                        break;
                    };
                    let name = format!("{label}-p{number}");
                    let bytes = std::fs::read(path).unwrap();
                    let doc = open(&bytes);
                    let page = doc.page(*number).unwrap().unwrap();
                    match render(&doc, &page, &common::gs_options(600)) {
                        Ok(r) => {
                            if r.warnings.iter().any(|w| w.code == "pdf.gs_limit") {
                                errors.lock().unwrap().push(format!("{name}: pdf.gs_limit"));
                            }
                            max.lock().unwrap().add(&r.spent, &name);
                        }
                        Err(e) if e.code() == "render.not_ready" => {
                            unready.lock().unwrap().push(format!("{name}: {e}"))
                        }
                        Err(Error::Limit {
                            what: "memory",
                            need,
                            limit,
                        }) if !stroked => oversized
                            .lock()
                            .unwrap()
                            .push(format!("{name}: memory, needed {need}, limit {limit}")),
                        Err(e) => errors.lock().unwrap().push(format!("{name}: {}", e.code())),
                    }
                }
            });
        }
    });
    let unready = unready.into_inner().unwrap();
    eprintln!(
        "corpus, 600 dpi: pages {}, NotReady {}",
        rows.len(),
        unready.len()
    );
    for line in &unready {
        eprintln!("  {line}");
    }
    let oversized = oversized.into_inner().unwrap();
    eprintln!(
        "without a stroke beyond the memory limit: {}",
        oversized.len()
    );
    for line in &oversized {
        eprintln!("  {line}");
    }
    let errors = errors.into_inner().unwrap();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    max.into_inner().unwrap().report("корпус");
}

/// The digest of strokes at 600 dpi in one thread: the largest counts and the time per page (the
/// median and the largest).
#[test]
#[ignore]
fn stroke_digest_at_600() {
    let dir = main_copy().join("corpus-private/s124/digest");
    let text = std::fs::read_to_string(dir.join("list72.txt")).expect("digest/list72.txt");
    let mut max = Max::default();
    let mut times = Vec::new();
    let mut errors = Vec::new();
    for line in text.lines() {
        let (file, label) = line.split_once('\t').unwrap_or((line, ""));
        let bytes = std::fs::read(dir.join(file)).unwrap();
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let start = Instant::now();
        let result = render(&doc, &page, &common::gs_options(600));
        times.push((start.elapsed().as_secs_f64(), label.to_string()));
        match result {
            Ok(r) => {
                if r.warnings.iter().any(|w| w.code == "pdf.gs_limit") {
                    eprintln!("{label}: pdf.gs_limit");
                }
                max.add(&r.spent, label);
            }
            Err(e) => errors.push(format!("{label}: {}", e.code())),
        }
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    if let (Some(mid), Some(last)) = (times.get(times.len() / 2), times.last()) {
        eprintln!(
            "digest, 600 dpi: pages {}, median {:.3} s, largest {:.3} s ({})",
            times.len(),
            mid.0,
            last.0,
            last.1
        );
    }
    max.report("выжимка");
    eprintln!("refusals {}: {}", errors.len(), errors.join("; "));
}

/// The count `Spent::stroke_gs_differs` (known differences from gs: the standard wins over gs) for
/// the ready pages of the corpus and for the digest at 72 and 300 dpi, for the analysis of the A4
/// stand: a page with count 0 must match gs, one with count above 0 is 'by the standard'. Results —
/// `differs-ready.tsv` and `differs-digest.tsv` in the output folder (module doc; label `<sha256 of
/// file, 12>-p<N>`, dpi, count), in four threads.
#[test]
#[ignore]
fn stroke_corpus_differs() {
    let root = main_copy().join("corpus-private/s124");
    let results = out_dir("stroke_corpus_differs");
    let ready = std::fs::read_to_string(root.join("ready.tsv")).expect("ready.tsv");
    let mut jobs: Vec<(PathBuf, String, usize, u32, &str)> = Vec::new();
    for l in ready.lines() {
        let c: Vec<&str> = l.split('\t').collect();
        let label = format!("{}-p{}", c[4].chars().take(12).collect::<String>(), c[2]);
        for dpi in [72, 300] {
            jobs.push((
                PathBuf::from(c[0]),
                label.clone(),
                c[2].parse().unwrap(),
                dpi,
                "ready",
            ));
        }
    }
    let digest = root.join("digest");
    for (list, dpi) in [("list72.txt", 72), ("list300.txt", 300)] {
        let text = std::fs::read_to_string(digest.join(list)).expect(list);
        for line in text.lines() {
            let (file, label) = line.split_once('\t').unwrap_or((line, ""));
            jobs.push((digest.join(file), label.to_string(), 1, dpi, "digest"));
        }
    }
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((path, label, number, dpi, _)) = jobs.get(k) else {
                        break;
                    };
                    let bytes = std::fs::read(path).unwrap();
                    let doc = open(&bytes);
                    let page = doc.page(*number).unwrap().unwrap();
                    let count = match render(&doc, &page, &common::gs_options(*dpi)) {
                        Ok(r) => r.spent.stroke_gs_differs.to_string(),
                        Err(e) => e.code().to_string(),
                    };
                    out.lock()
                        .unwrap()
                        .push((k, format!("{label}\t{dpi}\t{count}\n")));
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort();
    for kind in ["ready", "digest"] {
        let mut text = String::from("# метка\tdpi\tstroke_gs_differs или код отказа\n");
        let mut counted = 0;
        for (k, line) in &out {
            if jobs[*k].4 == kind {
                if !line.ends_with("\t0\n") {
                    counted += 1;
                }
                text.push_str(line);
            }
        }
        std::fs::write(results.join(format!("differs-{kind}.tsv")), text).unwrap();
        eprintln!("{kind}: pages × dpi with a nonzero count: {counted}");
    }
}

/// The digest, pages 'by the standard' (count `stroke_gs_differs` not 0, `differs-digest.tsv` of
/// the output folder from [`stroke_corpus_differs`]): the own result against gs on the contour of
/// the pieces ([`contour::contour`], 72 dpi, `tiffsep`). The contour is equivalent only if the own
/// result of the contour equals the own result of the page (without clip, fills `B`, `b`);
/// otherwise the page is 'not equivalent'. Result — `digest-contour.tsv` in the output folder; gs
/// is one process at a time, the own render in four threads.
#[test]
#[ignore]
fn digest_contours_against_gs() {
    if !gs_ready("digest_contours_against_gs") {
        return;
    }
    let root = main_copy().join("corpus-private/s124");
    let results = out_dir("digest_contours_against_gs");
    let counts = std::fs::read_to_string(results.join("differs-digest.tsv"))
        .expect("stroke_corpus_differs first");
    let jobs: Vec<(String, u32)> = counts
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c.len() == 3 && c[2] != "0" && c[2].parse::<u64>().is_ok())
                .then(|| (c[0].to_string(), c[1].parse().unwrap()))
        })
        .collect();
    let cache = cache();
    let inputs = Temp::new("digest-contour");
    let gs = Mutex::new(());
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((label, dpi)) = jobs.get(k) else {
                        break;
                    };
                    let bytes =
                        std::fs::read(root.join("digest").join(format!("{label}.pdf"))).unwrap();
                    let verdict = contour_verdict(&bytes, label, *dpi, &cache, &inputs.0, &gs);
                    out.lock()
                        .unwrap()
                        .push((k, format!("{label}\t{dpi}\t{verdict}\n")));
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort();
    let mut text = String::from("# метка\tdpi\tитог против gs на контуре\n");
    let mut tally = std::collections::BTreeMap::<String, usize>::new();
    for (_, line) in &out {
        let verdict = line.split('\t').nth(2).unwrap().trim();
        let key = verdict.split(':').next().unwrap().to_string();
        *tally.entry(key).or_default() += 1;
        text.push_str(line);
    }
    std::fs::write(results.join("digest-contour.tsv"), text).unwrap();
    eprintln!(
        "digest 'by the standard' against gs on the contour, {} pages × dpi: {tally:?}",
        jobs.len()
    );
}

fn contour_verdict(
    pdf: &[u8],
    label: &str,
    dpi: u32,
    cache: &gsref::Cache,
    dir: &std::path::Path,
    gs: &Mutex<()>,
) -> String {
    let options = common::gs_options(dpi);
    let (rendered, equivalent) = contour::contour(pdf, 1, &options);
    let (Ok(rendered), Some(equivalent)) = (rendered, equivalent) else {
        return "отказ".into();
    };
    let ours = plates_hash(&to_gsref(&rendered.plates));
    let doc = open(&equivalent);
    let page = doc.page(1).unwrap().unwrap();
    let Ok(theirs) = render(&doc, &page, &common::gs_options(72)) else {
        return "отказ контура".into();
    };
    if plates_hash(&to_gsref(&theirs.plates)) != ours {
        return "неравносилен".into();
    }
    let input = input(dir, &format!("{label}-{dpi}"), &equivalent);
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
    recipe.profiles = Some(Set::Gsref.recipe());
    let reference = {
        let _one = gs.lock().unwrap();
        gsref::reference(cache, &input, 1, &recipe)
    };
    match reference {
        Ok((r, _)) if plates_hash(&r) == ours => "равен gs".into(),
        Ok((r, _)) => {
            let side = to_gsref(&rendered.plates);
            let results = gsref::compare(&side, &r, &gsref::Thresholds::default());
            format!("расходится: {:?}", results.verdict())
        }
        Err(e) => format!("нет эталона: {e:?}"),
    }
}
