//! K3 (b) of brief S1-88: `census` to PDF 1.4 and 1.3 on the files of one set of a set list
//! (TSV: set, label, path, …).
//!
//! ```text
//! k3_census <sets.tsv> <set> > census.tsv
//! ```
//!
//! One line per file and target: label, target, the outcome (`ok`, an open or census error
//! code, `panic`), the refused features, the number of kept ICC profiles newer than the
//! target. Totals on stderr: files, files refused, refusals per feature, files with kept
//! newer ICC profiles.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::collections::BTreeMap;

use ifpdf_model::{Bytes, Document, Version};
use ifpdf_version::{Class, Feature, Limits, census};

const TARGETS: [Version; 2] = [
    Version { major: 1, minor: 4 },
    Version { major: 1, minor: 3 },
];

/// The census of one file to each target: refused feature names and kept newer profiles.
type Found = Result<Vec<(Vec<String>, usize)>, String>;

fn run(bytes: Vec<u8>) -> Found {
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())
        .map_err(|e| e.code().to_owned())?;
    let limits = Limits::for_dpi(720);
    let mut out = Vec::new();
    for target in TARGETS {
        let census = census(&doc, target, &limits).map_err(|e| e.code.to_string())?;
        let refused: Vec<String> = census
            .features
            .iter()
            .filter(|f| f.class == Class::Refuse)
            .map(|f| f.feature.name())
            .collect();
        let icc = census
            .features
            .iter()
            .filter(|f| f.feature == Feature::IccProfile && f.class == Class::Keep)
            .map(|f| f.places.len().max(1))
            .sum();
        out.push((refused, icc));
    }
    Ok(out)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(list), Some(set)) = (args.get(1), args.get(2)) else {
        eprintln!("k3_census <sets.tsv> <set>");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(list).expect("set list");
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.first() != Some(&set.as_str()) || fields.len() < 3 {
            continue;
        }
        let (label, path) = (fields[1], fields[2]);
        *totals.entry("files".to_owned()).or_default() += 1;
        let found = match std::fs::read(path) {
            Ok(bytes) => {
                std::panic::catch_unwind(|| run(bytes)).unwrap_or_else(|_| Err("panic".to_owned()))
            }
            Err(_) => Err("read".to_owned()),
        };
        match found {
            Err(code) => {
                *totals.entry(format!("error {code}")).or_default() += 1;
                println!("{label}\t-\t{code}\t-\t-");
            }
            Ok(rows) => {
                for (target, (refused, icc)) in TARGETS.iter().zip(rows) {
                    let t = format!("{}.{}", target.major, target.minor);
                    if !refused.is_empty() {
                        *totals.entry(format!("{t} files refused")).or_default() += 1;
                    }
                    let mut seen: Vec<&String> = refused.iter().collect();
                    seen.dedup();
                    for feature in seen {
                        *totals
                            .entry(format!("{t} refused by {feature}"))
                            .or_default() += 1;
                    }
                    if icc > 0 {
                        *totals
                            .entry(format!("{t} files with kept newer ICC profiles"))
                            .or_default() += 1;
                    }
                    println!("{label}\t{t}\tok\t{}\t{icc}", refused.join(","));
                }
            }
        }
    }
    for (key, count) in &totals {
        eprintln!("{key}: {count}");
    }
}
