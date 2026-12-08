//! A3 by the corpus (brief S1-16): the composite of gs plates against `p1.tif` on every page of the
//! list at 72 dpi, without our own renderer. The plates, the `%%SeparationColor` numbers and the
//! composite — the reference `tiffsep` through `gsref`; the rule — `composite_row8`.
//!
//! Run (macOS only, gs 10.08.0 by the `gsref` manifest): `cargo run --release -p ifpdf-plates
//! --example composite_stand -- <list.tsv> --cache <directory> [--inputs <directory>] [--jobs N]`.
//! The list — the `gsref` format (path, label, pages, tags, sha256; other columns are not read),
//! e.g. `docs/tasks/S1-13/baseline.tsv`.
//!
//! Prints the label, the page and the result: 'matched', 'mismatch' (pixels) or 'no reference' with
//! the `gsref` code. The names of spots and the `/Info` info are not printed. `gs.inks` — a
//! separate count: the set of gs files does not agree with the plates, usually the names are equal
//! ignoring case and the gs plate is lost. Exit code 1 — there is a 'mismatch'.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use gsref::inputs::{Resolved, Store, parse_list};
use gsref::{Cache, Device, Options, Recipe, RefError, Rendered, Samples, reference_full};
use ifpdf_plates::{Equivalent, composite_row8};

const GS: &str = "/opt/homebrew/bin/gs";
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

enum Outcome {
    Equal,
    Different(usize),
    NoReference(String),
    NoComposite,
}

/// The composite by the plates and the numbers of the reference against `p1.tif`: pixels with a
/// difference.
fn compare(rendered: &Rendered) -> Option<usize> {
    let composite = rendered.composite.as_ref()?;
    let spots = rendered.plates.len().checked_sub(4)?;
    if composite.colors.len() != spots {
        return None;
    }
    let mut rows: Vec<(&[u8], Equivalent)> = Vec::with_capacity(rendered.plates.len());
    for (k, plate) in rendered.plates.iter().enumerate() {
        let Samples::U8(ink) = &plate.ink else {
            return None;
        };
        let equivalent = match (k, PROCESS.iter().position(|p| *p == plate.name)) {
            (0..4, Some(c)) => Equivalent::PROCESS[c],
            (0..4, None) => return None,
            _ => Equivalent(*composite.colors.get(k - 4)?),
        };
        rows.push((ink, equivalent));
    }
    let w = rendered.width as usize;
    let mut line = vec![0u8; w * 4];
    let mut different = 0;
    for y in 0..rendered.height as usize {
        let row: Vec<(&[u8], Equivalent)> = rows
            .iter()
            .map(|(ink, e)| (ink.get(y * w..(y + 1) * w).unwrap_or_default(), *e))
            .collect();
        composite_row8(&row, &mut line);
        let theirs = composite.cmyk.get(y * w * 4..(y + 1) * w * 4)?;
        different += line
            .as_chunks::<4>()
            .0
            .iter()
            .zip(theirs.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
    }
    Some(different)
}

struct Args {
    list: PathBuf,
    cache: PathBuf,
    inputs: Option<PathBuf>,
    jobs: usize,
}

fn args() -> Result<Args, String> {
    let mut list = None;
    let mut cache = None;
    let mut inputs = None;
    let mut jobs = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut it = std::env::args_os().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{arg:?}: no value"));
        match arg.to_str() {
            Some("--cache") => cache = Some(PathBuf::from(value()?)),
            Some("--inputs") => inputs = Some(PathBuf::from(value()?)),
            Some("--jobs") => {
                jobs = value()?
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or("--jobs: a number above 0 is needed")?;
            }
            _ if list.is_none() => list = Some(PathBuf::from(arg)),
            _ => return Err(format!("extra argument {arg:?}")),
        }
    }
    Ok(Args {
        list: list.ok_or("no list")?,
        cache: cache.ok_or("no --cache")?,
        inputs,
        jobs,
    })
}

fn main() -> ExitCode {
    let args = match args() {
        Ok(args) => args,
        Err(error) => {
            eprintln!(
                "composite_stand: {error}\nusage: composite_stand <list.tsv> --cache <directory> [--inputs <directory>] [--jobs N]"
            );
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("composite_stand: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &Args) -> Result<bool, String> {
    let text = std::fs::read_to_string(&args.list).map_err(|e| format!("list: {e}"))?;
    let base = args.list.parent().unwrap_or(Path::new("."));
    let rows = parse_list(&text, base).map_err(|e| e.to_string())?;
    let cache =
        Cache::open(&args.cache, Path::new(GS), Options::default()).map_err(|e| e.to_string())?;
    let inputs = args
        .inputs
        .clone()
        .unwrap_or_else(|| args.cache.join("inputs"));
    let store = Store::open(&inputs).map_err(|e| e.to_string())?;
    let recipe = Recipe::new(Device::Tiffsep, 72);

    let mut tasks = Vec::new();
    for row in &rows {
        let resolved = store.resolve(row).map_err(|e| e.to_string())?;
        for &page in &row.pages {
            tasks.push((row.name(), page, resolved.clone()));
        }
    }
    let results: Mutex<Vec<Option<Outcome>>> = Mutex::new((0..tasks.len()).map(|_| None).collect());
    let next = AtomicUsize::new(0);
    let failure: Mutex<Option<String>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..args.jobs.min(tasks.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((_, page, resolved)) = tasks.get(k) else {
                        break;
                    };
                    let outcome = match resolved {
                        Resolved::Changed { .. } => Outcome::NoReference("input.changed".into()),
                        Resolved::Ready(input) => {
                            match reference_full(&cache, input, *page, &recipe) {
                                Ok((rendered, _)) => match compare(&rendered) {
                                    Some(0) => Outcome::Equal,
                                    Some(n) => Outcome::Different(n),
                                    None => Outcome::NoComposite,
                                },
                                Err(RefError::NoReference { code, .. }) => {
                                    Outcome::NoReference(code.to_string())
                                }
                                Err(RefError::Cache(error)) => {
                                    if let Ok(mut slot) = failure.lock() {
                                        slot.get_or_insert(error.to_string());
                                    }
                                    break;
                                }
                            }
                        }
                    };
                    if let Ok(mut slots) = results.lock()
                        && let Some(slot) = slots.get_mut(k)
                    {
                        *slot = Some(outcome);
                    }
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().map_err(|_| "thread failed")? {
        return Err(error);
    }
    let results = results.into_inner().map_err(|_| "thread failed")?;
    let (mut equal, mut different, mut lost, mut missing) = (0, 0, 0, 0);
    let mut codes: std::collections::BTreeMap<String, usize> = Default::default();
    for ((name, page, _), outcome) in tasks.iter().zip(results) {
        let text = match outcome {
            Some(Outcome::Equal) => {
                equal += 1;
                "совпал".to_string()
            }
            Some(Outcome::Different(n)) => {
                different += 1;
                format!("расхождение: {n} пикселей")
            }
            Some(Outcome::NoReference(code)) if code == "gs.inks" => {
                lost += 1;
                "нет эталона: gs.inks (пластина gs потеряна)".to_string()
            }
            Some(Outcome::NoReference(code)) => {
                *codes.entry(code.clone()).or_default() += 1;
                format!("нет эталона: {code}")
            }
            Some(Outcome::NoComposite) | None => {
                missing += 1;
                "нет композита или чисел".to_string()
            }
        };
        println!("{name}\t{page}\t{text}");
    }
    println!(
        "total pages {}: matched {equal}, differ {different}, gs.inks {lost}, no composite {missing}, others without a reference {codes:?}",
        tasks.len()
    );
    Ok(different == 0 && missing == 0)
}
