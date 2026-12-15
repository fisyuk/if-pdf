//! M2 of S1-178 P2 (brief, "Measurements"): the time of viewer tiles rendered through a
//! [`KeptDocument`] against fresh tiles, for `ifpdf_render::render` and
//! `ifpdf_preview::preview_max_k` (max k 4), the tile in `Options::window`.
//!
//! Input: `S178_FILES` names a TSV file (role, sha12, path; no header); only the roles `a4a`,
//! `label` and `big` are timed. Levels √2 apart: a4a 212 (A) and 150 ppi (B), label 300 and 212,
//! big 72 and 51. Tiles of a grid of 1024 × 1024 output pixels from the raster origin: `c` holds
//! the page centre, `r` is its right neighbour, `d` the one below.
//!
//! Output: rows appended to `docs/tasks/S1-178/data/<S178_OUT>` (the header written when the file
//! is new; default `m2.tsv`, or `m2-base.tsv` with `S178_FRESH_ONLY`), a summary on stdout. Each
//! render waits for a one-minute load ≤ 8 (`sysctl -n vm.loadavg`).
//! - `S178_FRESH_ONLY`: only the fresh tiles;
//! - `S178_ROUNDS`: the fresh rounds, one render of every tile each (default 3);
//! - `S178_SEQUENCES`: the store sequences A c, A r, A d, B c, B r, A c, each with a new store of
//!   4 GiB (default 3; 0 with `S178_FRESH_ONLY`);
//! - `S178_SIDE`: the label of the fresh rows (default `p2`, `base` for the base binary);
//! - `S178_ENTRIES`: `render`, `preview` or both (default both).
//!
//! Run: `S178_FILES=<file> cargo test --release -p ifpdf-preview --test kept_tiles -- --ignored
//! --nocapture`.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_preview::{PreviewOptions, preview_max_k};
use ifpdf_render::{KeptDocument, KeptStats, Options, Window, geometry, render};

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/tasks/S1-178/data");

/// The store limit of a sequence (brief: 4 GiB).
const LIMIT: u64 = 4 << 30;

/// The side of a viewer tile, output pixels.
const TILE: u32 = 1024;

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

/// A tile of the sequence: its level and its place in the grid.
#[derive(Clone, Copy, Debug)]
struct Tile {
    level: char,
    name: char,
    ppi: u32,
    window: Window,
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
            preview_max_k(doc, &page, &preview, 4)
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

/// The store counters of a row.
fn stats_cells(stats: Option<KeptStats>) -> String {
    match stats {
        Some(s) => format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            s.held, s.items, s.hits, s.misses, s.evicted, s.pages, s.page_hits
        ),
        None => "\t\t\t\t\t\t".into(),
    }
}

/// The tiles `c`, `r`, `d` of a level: the grid tile holding the page centre, its right and its
/// lower neighbour. Each must intersect the page raster: a tile off the page is one no viewer
/// draws.
fn tiles(doc: &Document, level: char, ppi: u32, threads: usize) -> [Tile; 3] {
    let page = doc.page(1).expect("page 1").expect("page 1 opens");
    let mut options = Options::new(ppi);
    options.threads = threads;
    let size = geometry(&page, &options).expect("the geometry").value;
    let (cx, cy) = (size.width / 2 / TILE, size.height / 2 / TILE);
    let tile = |name: char, col: u32, row: u32| {
        assert!(
            col * TILE < size.width && row * TILE < size.height,
            "tile {level}{name} ({col}, {row}) at {ppi} ppi lies off the page raster {} × {}",
            size.width,
            size.height
        );
        Tile {
            level,
            name,
            ppi,
            window: Window {
                x: (col * TILE) as i32,
                y: (row * TILE) as i32,
                width: TILE,
                height: TILE,
            },
        }
    };
    [
        tile('c', cx, cy),
        tile('r', cx + 1, cy),
        tile('d', cx, cy + 1),
    ]
}

fn number(name: &str, default: usize) -> usize {
    std::env::var(name).map_or(default, |n| n.parse().expect("a number"))
}

#[test]
#[ignore = "M2 of S1-178 P2: timings of files outside the repository (S178_FILES)"]
fn kept_tiles() {
    let list = std::env::var("S178_FILES").expect("S178_FILES names the case file");
    let list = std::fs::read_to_string(list).expect("the case file reads");
    let fresh_only = std::env::var_os("S178_FRESH_ONLY").is_some();
    let name = std::env::var("S178_OUT").unwrap_or_else(|_| {
        if fresh_only {
            "m2-base.tsv".into()
        } else {
            "m2.tsv".into()
        }
    });
    let side = std::env::var("S178_SIDE").unwrap_or_else(|_| "p2".into());
    let rounds = number("S178_ROUNDS", 3);
    let sequences = number("S178_SEQUENCES", if fresh_only { 0 } else { 3 });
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
    std::fs::create_dir_all(DATA).unwrap();
    let path = format!("{DATA}/{name}");
    let new = !std::path::Path::new(&path).exists();
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("the TSV opens");
    if new {
        writeln!(
            out,
            "role\tsha12\tentry\tseries\tposition\ttile\tppi\tx\ty\tseconds\toutcome\theld\titems\thits\tmisses\tevicted\tpages\tpage_hits"
        )
        .unwrap();
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    for line in list.lines().filter(|line| !line.trim().is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [role, sha12, path] = fields[..] else {
            panic!("a case line is role, sha12, path: {line:?}");
        };
        let (a, b) = match role {
            "a4a" => (212, 150),
            "label" => (300, 212),
            "big" => (72, 51),
            _ => continue,
        };
        let bytes = std::fs::read(path).expect("the case file reads");
        let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default()).expect("opens"));
        let [ac, ar, ad] = tiles(&doc, 'A', a, threads);
        let [bc, br, _] = tiles(&doc, 'B', b, threads);
        let fresh_tiles = [ac, ar, ad, bc, br];
        let sequence = [ac, ar, ad, bc, br, ac];
        let options = |tile: &Tile| {
            let mut options = Options::new(tile.ppi);
            options.threads = threads;
            options.window = Some(tile.window);
            options
        };
        for &entry in &entries {
            let entry_name = format!("{entry:?}").to_lowercase();
            let mut row = |series: &str,
                           position: usize,
                           tile: &Tile,
                           run: &(f64, String),
                           stats: Option<KeptStats>| {
                writeln!(
                    out,
                    "{role}\t{sha12}\t{entry_name}\t{series}\t{position}\t{}{}\t{}\t{}\t{}\t{:.4}\t{}\t{}",
                    tile.level,
                    tile.name,
                    tile.ppi,
                    tile.window.x,
                    tile.window.y,
                    run.0,
                    run.1,
                    stats_cells(stats)
                )
                .unwrap();
            };
            let mut fresh = vec![Vec::new(); fresh_tiles.len()];
            for _ in 0..rounds {
                for (position, tile) in fresh_tiles.iter().enumerate() {
                    let run = timed(&doc, entry, &options(tile));
                    fresh[position].push(run.0);
                    row(&format!("fresh-{side}"), position, tile, &run, None);
                }
            }
            let mut kept_times = vec![Vec::new(); sequence.len()];
            for series in 1..=sequences {
                let kept = KeptDocument::new(doc.clone(), LIMIT);
                for (position, tile) in sequence.iter().enumerate() {
                    let mut served = options(tile);
                    served.kept = Some(kept.clone());
                    let run = timed(&doc, entry, &served);
                    kept_times[position].push(run.0);
                    row(
                        &format!("kept{series}"),
                        position,
                        tile,
                        &run,
                        Some(kept.stats()),
                    );
                }
                println!(
                    "{role}\t{entry_name}\tstats kept{series}\t{:?}",
                    kept.stats()
                );
            }
            for (position, tile) in fresh_tiles.iter().enumerate() {
                if !fresh[position].is_empty() {
                    println!(
                        "{role}\t{entry_name}\tfresh-{side}\t{}{}\t{}\t{:.4}",
                        tile.level,
                        tile.name,
                        tile.ppi,
                        median(&mut fresh[position])
                    );
                }
            }
            for (position, tile) in sequence.iter().enumerate() {
                if !kept_times[position].is_empty() {
                    println!(
                        "{role}\t{entry_name}\tkept\t{position}\t{}{}\t{}\t{:.4}",
                        tile.level,
                        tile.name,
                        tile.ppi,
                        median(&mut kept_times[position])
                    );
                }
            }
        }
    }
}
