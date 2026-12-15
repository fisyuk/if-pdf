//! M1 of S1-178 (brief, "Measurements"): the time of renders served by a [`KeptDocument`] against
//! fresh renders, for `ifpdf_render::render` and `ifpdf_preview::preview_max_k`.
//!
//! Input: the environment variable `S178_FILES` names a TSV file (role, sha12, path; no header).
//! Output: one row per render into `docs/tasks/S1-178/data/m1.tsv` (truncated at the start) and a
//! summary on stdout (medians and ratios to the fresh median). Each render waits for a one-minute
//! load ≤ 8 (`sysctl -n vm.loadavg`). Run:
//! `S178_FILES=<file> cargo test --release -p ifpdf-preview --test kept_timing -- --ignored --nocapture`.
//!
//! Switches (S1-178 P2, M0):
//! - `S178_ENTRIES`: the entries to time, comma-separated (`render`, `preview`; default both);
//! - `S178_SEQUENCES`: the store sequences (default 3);
//! - `S178_COLD_ONLY`: only the fresh render at the first resolution and the cold position,
//!   alternating one fresh render and one cold sequence;
//! - `S178_OUT`: the name of the TSV under `docs/tasks/S1-178/data/` (default `m1.tsv`).

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_preview::{PreviewOptions, preview_max_k};
use ifpdf_render::{KeptDocument, KeptStats, Options, render};

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/tasks/S1-178/data");

/// The store limit of a sequence (brief: 4 GiB).
const LIMIT: u64 = 4 << 30;

/// The one-minute load average, when the system reports it.
fn load() -> Option<f64> {
    let out = std::process::Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    text.split_whitespace()
        .find_map(|word| word.parse::<f64>().ok())
}

fn wait_for_load() {
    while load().is_some_and(|value| value > 8.0) {
        std::thread::sleep(Duration::from_secs(30));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry {
    Render,
    Preview,
}

/// One timed render: seconds and the outcome (`ok` or the error).
fn timed(doc: &Arc<Document>, entry: Entry, options: &Options) -> (f64, String) {
    wait_for_load();
    let page = doc.page(1).expect("page 1").expect("page 1 opens");
    let start = Instant::now();
    let outcome = match entry {
        Entry::Render => render(doc, &page, options)
            .map(|_| ())
            .map_err(|e| e.to_string()),
        Entry::Preview => {
            let preview = PreviewOptions {
                render: options.clone(),
                ..PreviewOptions::default()
            };
            preview_max_k(doc, &page, &preview, 1)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
    };
    let seconds = start.elapsed().as_secs_f64();
    (seconds, outcome.err().unwrap_or_else(|| "ok".into()))
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn stats_cells(stats: Option<KeptStats>) -> String {
    match stats {
        Some(s) => format!(
            "{}\t{}\t{}\t{}\t{}",
            s.held, s.items, s.hits, s.misses, s.evicted
        ),
        None => "\t\t\t\t".into(),
    }
}

#[test]
#[ignore = "M1 of S1-178: timings of files outside the repository (S178_FILES)"]
fn kept_timing() {
    let list = std::env::var("S178_FILES").expect("S178_FILES names the case file");
    let list = std::fs::read_to_string(list).expect("the case file reads");
    let name = std::env::var("S178_OUT").unwrap_or_else(|_| "m1.tsv".into());
    let entries: Vec<Entry> = match std::env::var("S178_ENTRIES") {
        Ok(names) => names
            .split(',')
            .map(|name| match name.trim() {
                "render" => Entry::Render,
                "preview" => Entry::Preview,
                other => panic!("S178_ENTRIES: unknown entry {other:?}"),
            })
            .collect(),
        Err(_) => vec![Entry::Render, Entry::Preview],
    };
    let sequences: usize = std::env::var("S178_SEQUENCES")
        .map(|n| n.parse().expect("S178_SEQUENCES is a number"))
        .unwrap_or(3);
    let cold_only = std::env::var_os("S178_COLD_ONLY").is_some();
    std::fs::create_dir_all(DATA).unwrap();
    let mut out = std::fs::File::create(format!("{DATA}/{name}")).expect("the TSV opens");
    writeln!(
        out,
        "role\tsha12\tentry\tseries\tposition\tppi\tseconds\toutcome\theld\titems\thits\tmisses\tevicted"
    )
    .unwrap();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!("role\tentry\tposition\tppi\tmedian_s\tfresh_s\tratio");
    for line in list.lines().filter(|line| !line.trim().is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [role, sha12, path] = fields[..] else {
            panic!("a case line is role, sha12, path: {line:?}");
        };
        let bytes = std::fs::read(path).expect("the case file reads");
        let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default()).expect("opens"));
        let ppis: &[u32] = match (role, cold_only) {
            (_, true) => &[72],
            ("big", _) => &[72, 150, 300],
            _ => &[72, 150, 300, 600],
        };
        let options = |ppi: u32| {
            let mut options = Options::new(ppi);
            options.threads = threads;
            options
        };
        for &entry in &entries {
            let entry_name = format!("{entry:?}").to_lowercase();
            let mut row = |series: &str, position: usize, ppi: u32, run: (f64, String), stats| {
                writeln!(
                    out,
                    "{role}\t{sha12}\t{entry_name}\t{series}\t{position}\t{ppi}\t{:.4}\t{}\t{}",
                    run.0,
                    run.1,
                    stats_cells(stats)
                )
                .unwrap();
            };
            // Fresh: 3 runs per resolution, the median; with `S178_COLD_ONLY` one run before each
            // sequence (alternating).
            let mut fresh = Vec::new();
            let mut fresh_times = Vec::new();
            for (position, &ppi) in ppis.iter().enumerate() {
                let mut times = Vec::new();
                for _ in 0..if cold_only { 0 } else { 3 } {
                    let run = timed(&doc, entry, &options(ppi));
                    times.push(run.0);
                    row("fresh", position, ppi, run, None);
                }
                fresh_times.push(times);
            }
            // Store sequences: 72 (cold), each higher resolution, the closing 72; with
            // `S178_COLD_ONLY` the cold position only.
            let sequence: Vec<u32> = if cold_only {
                ppis.to_vec()
            } else {
                ppis.iter().copied().chain([ppis[0]]).collect()
            };
            let mut times = vec![Vec::new(); sequence.len()];
            for series in 1..=sequences {
                if cold_only {
                    let run = timed(&doc, entry, &options(ppis[0]));
                    fresh_times[0].push(run.0);
                    row("fresh", 0, ppis[0], run, None);
                }
                let kept = KeptDocument::new(doc.clone(), LIMIT);
                for (position, &ppi) in sequence.iter().enumerate() {
                    let mut served = options(ppi);
                    served.kept = Some(kept.clone());
                    let run = timed(&doc, entry, &served);
                    times[position].push(run.0);
                    row(
                        &format!("kept{series}"),
                        position,
                        ppi,
                        run,
                        Some(kept.stats()),
                    );
                }
                println!(
                    "{role}\t{entry_name}\tstats kept{series}\t{:?}",
                    kept.stats()
                );
            }
            for times in &mut fresh_times {
                fresh.push(median(times));
            }
            for (position, &ppi) in sequence.iter().enumerate() {
                let at = ppis.iter().position(|&d| d == ppi).unwrap();
                let got = median(&mut times[position]);
                println!(
                    "{role}\t{entry_name}\t{position}\t{ppi}\t{got:.4}\t{:.4}\t{:.3}",
                    fresh[at],
                    got / fresh[at]
                );
            }
            for (at, &ppi) in ppis.iter().enumerate() {
                println!("{role}\t{entry_name}\tfresh\t{ppi}\t{:.4}", fresh[at]);
            }
        }
    }
}
