//! Stand for the `ifpdf-pdfa` comparison with veraPDF 1.30.4 (brief S1-60, P1, step 4;
//! 'Comparison', items 4–5).
//!
//! ```text
//! pdfa_stand verapdf <set root> [--landings P1,P2a] [--exceptions <tsv>]
//! pdfa_stand corpus <sets.tsv> [--part 1b|2b|3b] [--sets pub,web,prod] [--landings P1]
//! pdfa_stand time <file> [--part 2b]
//! pdfa_stand times <sets.tsv> [--part 2b] [--sets pub,web,prod]
//! pdfa_stand content-times <sets.tsv> [--part 2b] [--sets pub,web,prod]
//! pdfa_stand report <file> [--part 2b]
//! pdfa_stand convert <sets.tsv | file.pdf> [--part 1b|2b|3b] [--sets …] [--policy …] [--render <dpi>]
//! ```
//!
//! Variables — as in 'Comparison': `PDFE_VERAPDF`, `JAVA_HOME`.
//!
//! - `verapdf` — the veraPDF set: folders `PDF_A-1b` (profile 1b), `PDF_A-2b` (2b and 3b),
//!   `PDF_A-3b` (3b), `Isartor test files` (1b, report only, no gates). The files go into temporary
//!   flat folders `<n>.pdf` (encrypted ones — a folder of their own), the report — by the set's
//!   paths. Our `check` — with the profile's part. Gates: 'we are stricter' and 'we are more
//!   lenient' outside the exceptions — 0; files `-pass-` have no violations of ours of the checked
//!   rules. Exit code 1 — the gates are not passed.
//! - `corpus` — the files of the census `sets.tsv` (`method/s160_census.py`): set, label, path,
//!   SHA-256, part, level. The part is the file's claim (1–3), without a claim — `--part`,
//!   otherwise the file is skipped. The output shows the label (for `prod` — `bN-NN`), not the
//!   path. Below the table are groups — the P2a coverage (check 5): files with our violations of
//!   the P2a rules, with notes, with metadata streams outside the catalog and with embedded PDFs (a
//!   traversal of the stand's reachables, not `check`).
//!
//! - `convert` — conversion, veraPDF on every claimed output, render before/after (module
//!   `stand/convert.rs`; S1-60-P3b step 15, K9).
//! - `content-times` — the time of the P3a-1a content pass over the corpus pages against the base
//!   (brief P3a-1a, check 5): the median of the ratios over pages where the census without a sink
//!   is at least 1 ms, and the layout of the shares; the sums of the rules of P3a-1b (`graphics`)
//!   and P3a-2 (`color`) against the pass (brief P3a-1b and P3a-2, check 5); font judges of P3b
//!   (`fonts`) per file: their median against the median of the pass per file (S1-60-P3b, K5).
//!
//! The classes of the pair 'file, rule of the landing' — item 4 of 'Comparison': match, we are
//! stricter, we are more lenient, not checking, unchecked, parse error (match or divergence),
//! encrypted. An own rule (`Entry::own`, there is no pair in the veraPDF profile): our finding is
//! 'by the standard' (`design.md`, T6, T52; brief P3a-1b, check 3) — a separate count, outside the
//! 'stricter' gate and the `-pass-` gate.
//! The exceptions (`--exceptions`, data — `tests/data/verapdf-corpus-exceptions.tsv`) — TSV: the
//! path in the set, the part (1–3), the rule tail or `*` (the whole file, 'parse: divergence'), a
//! T-line. An exception that did not fire is also a gate not passed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ifpdf_conform::testing::verapdf::{Flavour, Outcome, VeraPdf};
use ifpdf_conform::{Level, Options, Part, Status, Verdict};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, ObjId, Object};
use ifpdf_model::{Bytes, Document, ErrorKind, Limits};
use ifpdf_pdfa::{A1A, A1B, A2A, A2B, A2U, A3A, A3B, A3U, RULES, check_bytes};

#[path = "stand/convert.rs"]
mod convert;
#[path = "../tests/common/verapdf.rs"]
mod verapdf;

/// The class of a 'file, rule' pair.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Class {
    Same,
    Stricter,
    Softer,
    Standard,
    NotChecked,
    Unchecked,
    ParseSame,
    ParseDiff,
    Encrypted,
}

const CLASSES: [(Class, &str); 9] = [
    (Class::Same, "совпал"),
    (Class::Stricter, "строже"),
    (Class::Softer, "мягче"),
    (Class::Standard, "по стандарту"),
    (Class::NotChecked, "не проверяем"),
    (Class::Unchecked, "unchecked"),
    (Class::ParseSame, "parse: same"),
    (Class::ParseDiff, "разбор: расхождение"),
    (Class::Encrypted, "зашифрован"),
];

/// A comparison file: the label for output, the bytes, the profile, the gates.
struct Input {
    label: String,
    bytes: Vec<u8>,
    flavour: Flavour,
    gated: bool,
    /// The part of the set's folder = the part of the profile; otherwise for `-pass-` it does not
    /// count in 6.6.4-2 (the claim `pdfaid:part` is the folder's part, the check — by another
    /// part).
    native: bool,
}

/// The result of a profile comparison: the count of classes by rule, divergences, `-pass-`
/// violations.
#[derive(Default)]
struct Tally {
    by_rule: BTreeMap<&'static str, BTreeMap<Class, usize>>,
    mismatches: Vec<String>,
    excused: usize,
    pass_failures: Vec<String>,
    /// The exceptions that fired (an excess exception is also a gate not passed).
    used: BTreeSet<(String, u8, String)>,
    /// Files on which the single-file veraPDF call was cut short by a wrapper panic (an exit code
    /// outside 0, 1, 7, 8) after the folder call failed.
    failed_calls: usize,
    /// The labels of these files go to the output.
    failed: Vec<String>,
    /// An own rule: the file and the rule with our finding ('by the standard', outside the gates).
    standard: Vec<String>,
}

fn part_of(flavour: Flavour) -> &'static Part {
    match flavour {
        Flavour::A1b => &A1B,
        Flavour::A2b => &A2B,
        Flavour::A3b => &A3B,
        Flavour::A1a => &A1A,
        Flavour::A2a => &A2A,
        Flavour::A2u => &A2U,
        Flavour::A3a => &A3A,
        Flavour::A3u => &A3U,
    }
}

fn number(flavour: Flavour) -> u8 {
    match flavour {
        Flavour::A1b | Flavour::A1a => 1,
        Flavour::A2b | Flavour::A2a | Flavour::A2u => 2,
        Flavour::A3b | Flavour::A3a | Flavour::A3u => 3,
    }
}

fn flavour(arg: &str) -> Option<Flavour> {
    match arg {
        "1" | "1b" => Some(Flavour::A1b),
        "2" | "2b" => Some(Flavour::A2b),
        "3" | "3b" => Some(Flavour::A3b),
        "1a" => Some(Flavour::A1a),
        "2a" => Some(Flavour::A2a),
        "2u" => Some(Flavour::A2u),
        "3a" => Some(Flavour::A3a),
        "3u" => Some(Flavour::A3u),
        _ => None,
    }
}

/// A rule of a part's landing: id, whether it is checked, whether it is own (there is no pair in
/// the veraPDF profile).
struct Ruled {
    id: &'static str,
    checked: bool,
    own: bool,
}

/// The rules of the landings `landings` of the part.
fn rules(part: &'static Part, landings: &[String]) -> Vec<Ruled> {
    RULES
        .iter()
        .filter(|entry| landings.iter().any(|landing| landing == entry.landing))
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| Ruled {
            id: entry.rule.id,
            checked: entry.rule.status == Status::Checked,
            own: entry.own,
        })
        .collect()
}

fn tail(id: &str) -> &str {
    id.split_once(':').map(|(_, tail)| tail).unwrap_or(id)
}

/// Our result: `None` — an open error; otherwise the violated ones and 'unchecked'. Our result: the
/// violated rules (the text of the first finding) and 'unchecked'; `None` — `Err`.
type Ours = Option<(BTreeMap<&'static str, String>, BTreeSet<&'static str>)>;

fn ours(bytes: &[u8], part: &'static Part) -> (Ours, bool) {
    let encrypted = matches!(
        Document::open(Bytes::from(bytes.to_vec()), &Limits::default()),
        Err(ref error) if error.kind == ErrorKind::Encrypted
    );
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let report = match check_bytes(Bytes::from(bytes.to_vec()), &options) {
        Ok(report) => report,
        Err(_) => return (None, encrypted),
    };
    let mut failed = BTreeMap::new();
    for found in &report.findings {
        failed
            .entry(found.rule)
            .or_insert_with(|| found.text.clone());
    }
    let unchecked = report.unchecked.iter().map(|item| item.rule).collect();
    (Some((failed, unchecked)), encrypted)
}

fn encrypt_rule(number: u8) -> String {
    format!("pdfa{number}:6.1.3-2")
}

/// A veraPDF call on a folder; a wrapper panic (an exit code outside 0, 1, 7, 8) — `None`.
fn call(vera: &VeraPdf, dir: &Path, flavour: Flavour) -> Option<BTreeMap<String, Outcome>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| vera.validate(dir, flavour)))
        .ok()
        .map(|run| run.files)
}

/// Compare the files of one profile: a veraPDF call on a folder (encrypted ones — a folder of their
/// own).
fn compare(
    vera: &VeraPdf,
    work: &Path,
    flavour: Flavour,
    inputs: &[Input],
    landings: &[String],
    exceptions: &BTreeSet<(String, u8, String)>,
    tally: &mut Tally,
) {
    let part = part_of(flavour);
    let rules = rules(part, landings);
    // The `-pass-` gate — the checked rules, the own one too (brief P3a-1b, check 3): its finding
    // on a `-pass-` file — an exception with a T-line, as for T57.
    let checked: Vec<&'static str> = rules
        .iter()
        .filter(|rule| rule.checked)
        .map(|rule| rule.id)
        .collect();
    let ours: Vec<(Ours, bool)> = inputs
        .iter()
        .map(|input| ours(&input.bytes, part))
        .collect();
    // A veraPDF call — on a folder of up to `CHUNK` files (encrypted ones — a folder of their own).
    // The wrapper treats an exit code outside 0, 1, 7, 8 as a panic: such a call is 'unchecked' for
    // its files.
    const CHUNK: usize = 100;
    let mut runs: BTreeMap<bool, BTreeMap<String, Outcome>> = BTreeMap::new();
    for encrypted in [false, true] {
        let members: Vec<usize> = (0..inputs.len())
            .filter(|index| ours[*index].1 == encrypted)
            .collect();
        for (chunk, indices) in members.chunks(CHUNK).enumerate() {
            let dir = work.join(format!("{}-{}-{chunk}", flavour.arg(), u8::from(encrypted)));
            std::fs::create_dir_all(&dir).expect("temporary folder");
            for index in indices {
                std::fs::write(dir.join(format!("{index}.pdf")), &inputs[*index].bytes)
                    .expect("file");
            }
            // A call failure on a folder (code 3 — Java out of memory, `CliConstants$ExitCodes` in
            // `cli-1.30.4.jar`): a retry file by file, so that the veraPDF report on the other
            // files of the folder is not lost; 'unchecked' — only for the file on which it failed.
            let files = match call(vera, &dir, flavour) {
                Some(files) => files,
                None => {
                    let mut files = BTreeMap::new();
                    for index in indices {
                        let single = dir.join(format!("single-{index}"));
                        std::fs::create_dir_all(&single).expect("temporary folder");
                        std::fs::write(single.join(format!("{index}.pdf")), &inputs[*index].bytes)
                            .expect("file");
                        match call(vera, &single, flavour) {
                            Some(found) => files.extend(found),
                            None => {
                                tally.failed_calls += 1;
                                tally.failed.push(format!(
                                    "{} PDF/A-{}: veraPDF call failed on a single file",
                                    inputs[*index].label,
                                    flavour.arg()
                                ));
                                files.insert(
                                    format!("{index}.pdf"),
                                    Outcome::Exception("сбой вызова".into()),
                                );
                            }
                        }
                        std::fs::remove_dir_all(&single).ok();
                    }
                    files
                }
            };
            runs.entry(encrypted).or_default().extend(files);
            std::fs::remove_dir_all(&dir).ok();
        }
    }
    for (index, input) in inputs.iter().enumerate() {
        let (mine, encrypted) = &ours[index];
        let theirs = runs
            .get(encrypted)
            .and_then(|files| files.get(&format!("{index}.pdf")))
            .expect("veraPDF outcome for the file");
        if input.gated
            && input.label.contains("-pass-")
            && let Some((failed, _)) = mine
        {
            let wrong: Vec<&str> = checked
                .iter()
                .filter(|id| failed.contains_key(*id))
                .filter(|id| input.native || tail(id) != "6.6.4-2")
                .filter(|id| {
                    let key = (input.label.clone(), number(flavour), tail(id).to_owned());
                    let excused = exceptions.contains(&key);
                    if excused {
                        tally.used.insert(key);
                    }
                    !excused
                })
                .map(|id| tail(id))
                .collect();
            if !wrong.is_empty() {
                tally.pass_failures.push(format!(
                    "{} {}: {}",
                    input.label,
                    part.name,
                    wrong.join(", ")
                ));
            }
        }
        for rule in &rules {
            let (id, is_checked, own) = (&rule.id, rule.checked, rule.own);
            let (clause, test) = tail(id).rsplit_once('-').expect("clause and number");
            let class = if *encrypted {
                if *id == encrypt_rule(number(flavour)) {
                    match theirs {
                        // veraPDF parsed the file (an owner-only password) — by its report.
                        Outcome::Encrypted | Outcome::ParseError => Class::Encrypted,
                        outcome if outcome.failed(clause, test) => Class::Encrypted,
                        Outcome::Validated { .. } => Class::Stricter,
                        Outcome::Exception(_) => Class::Unchecked,
                    }
                } else {
                    Class::Unchecked
                }
            } else if !is_checked {
                Class::NotChecked
            } else {
                match (mine, theirs) {
                    // There is no veraPDF verdict (an exception or a call failure) — 'unchecked',
                    // whether we opened the file or not.
                    (_, Outcome::Exception(_)) => Class::Unchecked,
                    (None, Outcome::ParseError | Outcome::Encrypted) => Class::ParseSame,
                    (None, _) | (Some(_), Outcome::ParseError | Outcome::Encrypted) => {
                        Class::ParseDiff
                    }
                    (Some((_, unchecked)), _) if unchecked.contains(id) => Class::Unchecked,
                    (Some((failed, _)), outcome) => {
                        match (failed.contains_key(id), outcome.failed(clause, test)) {
                            (true, false) if own => Class::Standard,
                            (true, false) => Class::Stricter,
                            (false, true) => Class::Softer,
                            _ => Class::Same,
                        }
                    }
                }
            };
            *tally
                .by_rule
                .entry(id)
                .or_default()
                .entry(class)
                .or_default() += 1;
            if class == Class::Standard {
                tally
                    .standard
                    .push(format!("{} {} {}", input.label, part.name, tail(id)));
            }
            if matches!(class, Class::Stricter | Class::Softer | Class::ParseDiff) && input.gated {
                // An exception — by rule or `*` for the whole file at 'parse: divergence'.
                let key = (input.label.clone(), number(flavour), tail(id).to_owned());
                let whole = (input.label.clone(), number(flavour), "*".to_owned());
                let hit = if exceptions.contains(&key) {
                    Some(key)
                } else if class == Class::ParseDiff && exceptions.contains(&whole) {
                    Some(whole)
                } else {
                    None
                };
                if let Some(hit) = hit {
                    tally.excused += 1;
                    tally.used.insert(hit);
                } else {
                    let name = CLASSES
                        .iter()
                        .find(|(c, _)| *c == class)
                        .map(|(_, name)| *name)
                        .unwrap_or_default();
                    // For 'stricter' — the text of our finding: the class of the divergence without
                    // reading the file.
                    let text = match (class, mine) {
                        (Class::Stricter, Some((failed, _))) => failed
                            .get(id)
                            .map(|text| format!(" — {text}"))
                            .unwrap_or_default(),
                        _ => String::new(),
                    };
                    tally.mismatches.push(format!(
                        "{} {} {}: {name}{text}",
                        input.label,
                        part.name,
                        tail(id)
                    ));
                }
            }
        }
    }
}

fn print(title: &str, tally: &Tally) {
    println!("## {title}");
    let mut header = String::from("правило");
    for (_, name) in CLASSES {
        header.push('\t');
        header.push_str(name);
    }
    println!("{header}");
    let mut totals: BTreeMap<Class, usize> = BTreeMap::new();
    for (rule, counts) in &tally.by_rule {
        let mut line = (*rule).to_owned();
        for (class, _) in CLASSES {
            let count = counts.get(&class).copied().unwrap_or(0);
            *totals.entry(class).or_default() += count;
            line.push_str(&format!("\t{count}"));
        }
        println!("{line}");
    }
    let mut line = String::from("итого");
    for (class, _) in CLASSES {
        line.push_str(&format!("\t{}", totals.get(&class).copied().unwrap_or(0)));
    }
    println!("{line}");
    println!(
        "divergences from the gate: {}; by exceptions: {}; violations of -pass-: {}; veraPDF call failures: {}",
        tally.mismatches.len(),
        tally.excused,
        tally.pass_failures.len(),
        tally.failed_calls
    );
    for line in tally
        .mismatches
        .iter()
        .chain(&tally.pass_failures)
        .chain(&tally.failed)
    {
        println!("  {line}");
    }
    println!(
        "own rule, by the standard (outside the gate): {}",
        tally.standard.len()
    );
    for line in &tally.standard {
        println!("  {line}");
    }
}

/// `*.pdf` under `dir` recursively, in path order.
fn pdfs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            pdfs(&path, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
}

fn exceptions(path: Option<&String>) -> BTreeSet<(String, u8, String)> {
    let Some(path) = path else {
        return BTreeSet::new();
    };
    let text = std::fs::read_to_string(path).expect("exceptions file");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            assert!(cols.len() >= 3, "exception: path, part, rule, T — {line}");
            let number = cols[1].parse().expect("part 1–3");
            (cols[0].to_owned(), number, cols[2].to_owned())
        })
        .collect()
}

fn verapdf_mode(vera: &VeraPdf, work: &Path, root: &Path, flags: &Flags) -> bool {
    let excused = exceptions(flags.get("--exceptions"));
    let mut used = BTreeSet::new();
    // S1-86, step 5: the A and U set — `PDF_A-2a` serves 2a and 3a, `PDF_A-2u` 2u and 3u, as
    // `PDF_A-2b` serves 3b; a root without a folder skips it.
    let plan: [(&str, &[Flavour], bool); 7] = [
        ("PDF_A-1b", &[Flavour::A1b], true),
        ("PDF_A-2b", &[Flavour::A2b, Flavour::A3b], true),
        ("PDF_A-3b", &[Flavour::A3b], true),
        ("Isartor test files", &[Flavour::A1b], false),
        ("PDF_A-1a", &[Flavour::A1a], true),
        ("PDF_A-2a", &[Flavour::A2a, Flavour::A3a], true),
        ("PDF_A-2u", &[Flavour::A2u, Flavour::A3u], true),
    ];
    let mut gate = true;
    for (folder, flavours, gated) in plan {
        let mut files = Vec::new();
        pdfs(&root.join(folder), &mut files);
        if files.is_empty() {
            println!("## {folder}: no files");
            continue;
        }
        for &flavour in flavours {
            let inputs: Vec<Input> = files
                .iter()
                .map(|path| Input {
                    label: path
                        .strip_prefix(root)
                        .unwrap_or(path)
                        .to_string_lossy()
                        .into_owned(),
                    bytes: std::fs::read(path).expect("set file"),
                    flavour,
                    gated,
                    native: folder.strip_prefix("PDF_A-").is_none_or(|rest| {
                        rest.as_bytes().first() == Some(&(b'0' + number(flavour)))
                    }),
                })
                .collect();
            let mut tally = Tally::default();
            compare(
                vera,
                work,
                flavour,
                &inputs,
                &flags.landings(),
                &excused,
                &mut tally,
            );
            print(
                &format!(
                    "{folder}, {} ({} файлов{})",
                    flavour.arg(),
                    inputs.len(),
                    if gated { "" } else { ", no gate" }
                ),
                &tally,
            );
            used.extend(tally.used.iter().cloned());
            gate &= !gated
                || (tally.mismatches.is_empty()
                    && tally.pass_failures.is_empty()
                    && tally.failed_calls == 0);
        }
    }
    let extra: Vec<_> = excused.difference(&used).collect();
    for (path, number, rule) in &extra {
        println!("superfluous exception: {path} part {number} {rule}");
    }
    gate &= extra.is_empty();
    println!(
        "gate of the veraPDF set: {}",
        if gate { "passed" } else { "not passed" }
    );
    gate
}

fn corpus_mode(vera: &VeraPdf, work: &Path, list: &Path, flags: &Flags) {
    let forced = flags
        .get("--part")
        .map(|arg| flavour(arg).expect("--part 1b|2b|3b|1a|2a|2u|3a|3u"));
    let force = flags.get("--force-part").is_some();
    assert!(!force || forced.is_some(), "--force-part needs --part");
    let tagged = flags.get("--tagged").is_some();
    let wanted: Vec<String> = flags
        .get("--sets")
        .map(|sets| sets.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["pub".into(), "web".into(), "prod".into()]);
    let text = std::fs::read_to_string(list).expect("sets.tsv");
    let mut groups: BTreeMap<(String, u8), Vec<Input>> = BTreeMap::new();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let mut untagged: BTreeMap<String, usize> = BTreeMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let [set, label, path, _sha, claimed, _level] = cols[..] else {
            panic!("sets.tsv: six columns");
        };
        if !wanted.iter().any(|want| want == set) {
            continue;
        }
        let claim = if force { None } else { flavour(claimed) };
        let Some(flavour) = claim.or(forced) else {
            *skipped.entry(set.to_owned()).or_default() += 1;
            continue;
        };
        let Ok(bytes) = std::fs::read(path) else {
            *skipped.entry(set.to_owned()).or_default() += 1;
            continue;
        };
        if tagged && !has_tree(&bytes) {
            *untagged.entry(set.to_owned()).or_default() += 1;
            continue;
        }
        groups
            .entry((set.to_owned(), number(flavour)))
            .or_default()
            .push(Input {
                label: label.to_owned(),
                bytes,
                flavour,
                gated: true,
                // The part is the claim of the file (`--part` without a claim or with `--force-part`).
                native: !force,
            });
    }
    for (set, count) in &skipped {
        println!("{set}: without a claim and without --part (or not on disk) — {count}");
    }
    for (set, count) in &untagged {
        println!("{set}: --tagged, no /StructTreeRoot in the catalog — {count}");
    }
    let landings = flags.landings();
    for ((set, _), inputs) in &groups {
        let flavour = inputs[0].flavour;
        let mut tally = Tally::default();
        compare(
            vera,
            work,
            flavour,
            inputs,
            &landings,
            &BTreeSet::new(),
            &mut tally,
        );
        print(
            &format!("{set}, {} ({} files)", flavour.arg(), inputs.len()),
            &tally,
        );
        coverage(flavour, inputs, &landings);
    }
}

/// The catalog of the file has `/StructTreeRoot` (`--tagged`); a file that does not open
/// counts as untagged.
fn has_tree(bytes: &[u8]) -> bool {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default())
        .is_ok_and(|doc| doc.catalog().get(b"StructTreeRoot").is_some())
}

/// The coverage of a corpus group (brief P2a, check 5; P2b-1, check 4): numbers of files with our
/// violations of the rules of the landings `--landings` (except P1), with notes by code, with
/// metadata streams outside the catalog, with extension descriptions, with embedded PDFs and with a
/// cut-short stand traversal.
fn coverage(flavour: Flavour, inputs: &[Input], landings: &[String]) {
    let part = part_of(flavour);
    let p2a: BTreeSet<&str> = RULES
        .iter()
        .filter(|entry| entry.landing != "P1" && landings.iter().any(|l| l == entry.landing))
        .map(|entry| entry.rule.id)
        .collect();
    let named = landings
        .iter()
        .filter(|landing| *landing != "P1")
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    let schemas = inputs
        .iter()
        .filter(|input| {
            input
                .bytes
                .windows(EXTENSION.len())
                .any(|window| window == EXTENSION)
        })
        .count();
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    // S1-86, K4: files meeting the part, files meeting its level rules (no error finding and
    // nothing unchecked among the rules of landing S1-86), the level rules left unchecked.
    let level: BTreeSet<&str> = RULES
        .iter()
        .filter(|entry| entry.landing == "S1-86" && entry.rule.clause(part).is_some())
        .map(|entry| entry.rule.id)
        .collect();
    let (mut conforming, mut level_met) = (0usize, 0usize);
    let mut level_cut = Vec::new();
    let mut violated: BTreeMap<&str, usize> = BTreeMap::new();
    let mut notes: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut outside, mut embedded, mut cut, mut unopened) = (0usize, 0usize, 0usize, 0usize);
    for input in inputs {
        if let Ok(report) = check_bytes(Bytes::from(input.bytes.clone()), &options) {
            let rules: BTreeSet<&str> = report
                .findings
                .iter()
                .map(|found| found.rule)
                .filter(|rule| p2a.contains(rule))
                .collect();
            for rule in rules {
                *violated.entry(tail(rule)).or_default() += 1;
            }
            conforming += usize::from(report.verdict == Verdict::Conforms);
            let failed = report
                .findings
                .iter()
                .any(|found| found.level == Level::Error && level.contains(found.rule));
            let open: Vec<_> = report
                .unchecked
                .iter()
                .filter(|item| level.contains(item.rule))
                .collect();
            level_met += usize::from(!failed && open.is_empty());
            if let Some(first) = open.first() {
                level_cut.push(format!(
                    "{} {} ({} level rules): {}",
                    input.label,
                    tail(first.rule),
                    open.len(),
                    first.reason
                ));
            }
            let codes: BTreeSet<&str> = report.notes.iter().map(|note| note.code).collect();
            for code in codes {
                *notes.entry(code).or_default() += 1;
            }
        }
        match Document::open(Bytes::from(input.bytes.clone()), &Limits::default()) {
            Ok(doc) => {
                let found = reach(&doc);
                outside += usize::from(found.outside);
                embedded += usize::from(found.embedded_pdf);
                cut += usize::from(found.cut);
            }
            Err(_) => unopened += 1,
        }
    }
    let list = |counts: &BTreeMap<&str, usize>| {
        if counts.is_empty() {
            return "—".to_owned();
        }
        counts
            .iter()
            .map(|(key, count)| format!("{key} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!(
        "coverage {named}: files with violations by rules: {}",
        list(&violated)
    );
    println!(
        "levels: {} of {}: conform {conforming}, meet the level rules {level_met}, level rules unchecked {}",
        part.name,
        inputs.len(),
        level_cut.len()
    );
    for line in &level_cut {
        println!("  level rules unchecked: {line}");
    }
    println!(
        "coverage {named}: with notes: {}; with metadata streams outside the catalog {outside}; with extension descriptions (by raw bytes) {schemas}; with embedded PDFs {embedded}; the stand walk cut off {cut}; not opened {unopened}",
        list(&notes)
    );
}

/// The URI of the extension description container (ISO 19005-2, 6.6.2.3.3) — a flag by the raw
/// bytes (compressed packets are not visible).
const EXTENSION: &[u8] = b"http://www.aiim.org/pdfa/ns/extension/";

/// A stand traversal independent of `check`: what is reachable from the trailer by references, up
/// to `REACH_OBJECTS` objects (beyond — `cut`).
#[derive(Default)]
struct Reach {
    /// A stream value of a dictionary's `/Metadata`, except the catalog's stream.
    outside: bool,
    /// A stream of an `/EF` dictionary that has `%PDF-` in the first `PDF_PROBE` bytes of its
    /// decompression.
    embedded_pdf: bool,
    cut: bool,
}

const REACH_OBJECTS: usize = 1_000_000;
const PDF_PROBE: usize = 1024;

fn reach(doc: &Document) -> Reach {
    let mut found = Reach::default();
    let Some(file) = doc.store().file() else {
        found.cut = true;
        return found;
    };
    let catalog_metadata = match doc.catalog().get(b"Metadata") {
        Some(Object::Ref(id)) => Some(*id),
        _ => None,
    };
    let mut work = Work::new(64 << 20);
    let mut queue: Vec<ObjId> = Vec::new();
    let mut seen = BTreeSet::new();
    let trailer = Object::Dict(file.trailer().clone());
    let mut visit = |root: &Object, queue: &mut Vec<ObjId>, found: &mut Reach| {
        let mut stack = vec![root];
        while let Some(object) = stack.pop() {
            match object {
                Object::Ref(id) => queue.push(*id),
                Object::Array(items) => stack.extend(items.iter()),
                Object::Dict(dict) => {
                    if let Some(Object::Ref(id)) = dict.get(b"Metadata")
                        && Some(*id) != catalog_metadata
                        && stream_of(doc, *id).is_some()
                    {
                        found.outside = true;
                    }
                    if embedded_pdf(doc, dict.get(b"EF"), &mut work) {
                        found.embedded_pdf = true;
                    }
                    stack.extend(dict.iter().map(|(_, value)| value));
                }
                _ => {}
            }
        }
    };
    visit(&trailer, &mut queue, &mut found);
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > REACH_OBJECTS {
            found.cut = true;
            break;
        }
        match doc.get(id) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Object(object) => visit(object, &mut queue, &mut found),
                Body::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        visit(value, &mut queue, &mut found);
                    }
                }
            },
            Ok(None) => {}
            Err(_) => found.cut = true,
        }
    }
    found
}

/// The stream of indirect object `id`, otherwise `None`.
fn stream_of(doc: &Document, id: ObjId) -> Option<ifpdf_cos::Stream> {
    match &doc.get(id).ok()??.body {
        Body::Stream(stream) => Some(stream.clone()),
        Body::Object(_) => None,
    }
}

/// An `/EF` value (a dictionary or a reference to it): there is a stream that has `%PDF-` in the
/// first `PDF_PROBE` bytes of its decompression.
fn embedded_pdf(doc: &Document, ef: Option<&Object>, work: &mut Work) -> bool {
    let parsed;
    let ef = match ef {
        Some(Object::Dict(ef)) => ef,
        Some(Object::Ref(id)) => match doc.get(*id) {
            Ok(Some(got)) => {
                parsed = got;
                match &parsed.body {
                    Body::Object(Object::Dict(ef)) => ef,
                    _ => return false,
                }
            }
            _ => return false,
        },
        _ => return false,
    };
    ef.iter().any(|(_, value)| {
        let Object::Ref(id) = value else {
            return false;
        };
        let Some(stream) = stream_of(doc, *id) else {
            return false;
        };
        let mut head = Vec::new();
        let _ = doc.decode(&stream, PDF_PROBE, work, |chunk| {
            let room = PDF_PROBE.saturating_sub(head.len());
            head.extend_from_slice(chunk.get(..room).unwrap_or(chunk));
        });
        head.windows(5).any(|window| window == b"%PDF-")
    })
}

/// The open and `check` time of one file (rollback 2 of P1: byte rules on 100 MB). Without veraPDF;
/// with unreachable bodies the dictionary pass is cheap, and the `check` time is an upper bound for
/// the byte rules.
fn time_mode(path: &Path, flags: &Flags) {
    let part = part_of(
        flags
            .get("--part")
            .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
            .unwrap_or(Flavour::A2b),
    );
    let bytes = Bytes::from(std::fs::read(path).expect("file"));
    let size = bytes.len();
    let start = Instant::now();
    let doc = Document::open(bytes, &Limits::default()).expect("opens");
    let opened = start.elapsed().as_secs_f64();
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let start = Instant::now();
    let report = ifpdf_pdfa::check(&doc, &options).expect("check");
    let checked = start.elapsed().as_secs_f64();
    println!(
        "{} MB, {}: opening {opened:.3} s, check {checked:.3} s; findings {}, unchecked {}",
        size / 1_000_000,
        part.name,
        report.findings.len(),
        report.unchecked.len()
    );
}

/// The `check` time on the corpus (brief, 'General checks'): the median and the worst file by
/// `sets.tsv`, without veraPDF. The output gets the set and the size of the worst file, no names.
fn times_mode(list: &Path, flags: &Flags) {
    let part = part_of(
        flags
            .get("--part")
            .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
            .unwrap_or(Flavour::A2b),
    );
    let wanted: Vec<String> = flags
        .get("--sets")
        .map(|sets| sets.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["pub".into(), "web".into(), "prod".into()]);
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let text = std::fs::read_to_string(list).expect("sets.tsv");
    // (check, open, set, size, unchecked)
    let mut times: Vec<(f64, f64, String, usize, usize)> = Vec::new();
    let (mut unread, mut unopened, mut failed) = (0usize, 0usize, 0usize);
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let [set, _label, path, ..] = cols[..] else {
            panic!("sets.tsv: six columns");
        };
        if !wanted.iter().any(|want| want == set) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            unread += 1;
            continue;
        };
        let size = bytes.len();
        let start = Instant::now();
        let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
            unopened += 1;
            continue;
        };
        let opened = start.elapsed().as_secs_f64();
        let start = Instant::now();
        let Ok(report) = ifpdf_pdfa::check(&doc, &options) else {
            failed += 1;
            continue;
        };
        let checked = start.elapsed().as_secs_f64();
        times.push((
            checked,
            opened,
            set.to_owned(),
            size,
            report.unchecked.len(),
        ));
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!(
        "{}: files {}, unread {unread}, not opened {unopened}, check with an error {failed}",
        part.name,
        times.len()
    );
    let Some(worst) = times.last() else {
        return;
    };
    let median = times[times.len() / 2].0;
    let total: f64 = times.iter().map(|time| time.0).sum();
    println!(
        "check: median {median:.4} s, worst {:.3} s (set {}, {:.1} MB, opening {:.3} s, unchecked {}), sum {total:.3} s",
        worst.0,
        worst.2,
        worst.3 as f64 / 1e6,
        worst.1,
        worst.4
    );
    for (checked, opened, set, size, _) in times.iter().rev().take(5) {
        println!(
            "  {checked:.3} s — {set}, {:.1} MB, opening {opened:.3} s",
            *size as f64 / 1e6
        );
    }
}

/// The content pass against the base by corpus pages (brief P3a-1a and P3a-1b, check 5): the pass —
/// the census with a sink, the list, decompression, records with facts, T27, the T53 names; the
/// base — the census without a sink and `each_operator` over the same streams. The best of three
/// for each share; the median counts the pages where the census without a sink takes at least 1 ms.
/// The rules of P3a-1b (`graphics`) and P3a-2 (`color`) — per file; their sums against the sum of
/// the pass over all pages (a 5 % threshold for each). No names in the output.
fn content_times_mode(list: &Path, flags: &Flags) {
    let part = flags
        .get("--part")
        .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
        .unwrap_or(Flavour::A2b);
    let wanted: Vec<String> = flags
        .get("--sets")
        .map(|sets| sets.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["pub".into(), "web".into(), "prod".into()]);
    let text = std::fs::read_to_string(list).expect("sets.tsv");
    let (mut files, mut unopened, mut pages) = (0usize, 0usize, 0usize);
    let mut ratios: Vec<f64> = Vec::new();
    // Shares by pages in the count: the census with a sink, the list, decompression, records, T27,
    // the T53 names, the census without a sink, the base records.
    let mut sums = [Duration::ZERO; 8];
    // The pass over all pages, the rules P3a-1b and P3a-2 over all files.
    let (mut pass_total, mut graphics_total, mut color_total) =
        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    // Per file: the font judges and the pass over all pages (S1-60-P3b, K5).
    let (mut fonts_files, mut pass_files): (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let [set, _label, path, ..] = cols[..] else {
            panic!("sets.tsv: six columns");
        };
        if !wanted.iter().any(|want| want == set) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            unopened += 1;
            continue;
        };
        let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
            unopened += 1;
            continue;
        };
        files += 1;
        let times = ifpdf_pdfa::content_times(&doc, part_of(part));
        graphics_total += times.graphics;
        color_total += times.color;
        fonts_files.push(times.fonts.as_secs_f64());
        pass_files.push(
            times
                .pages
                .iter()
                .map(|time| time.ours().as_secs_f64())
                .sum(),
        );
        for time in times.pages {
            pages += 1;
            pass_total += time.ours();
            if time.base_census < Duration::from_millis(1) {
                continue;
            }
            ratios.push(time.ours().as_secs_f64() / time.base().as_secs_f64());
            for (sum, share) in sums.iter_mut().zip([
                time.census,
                time.list,
                time.unpack,
                time.lex,
                time.t27,
                time.names,
                time.base_census,
                time.base_ops,
            ]) {
                *sum += share;
            }
        }
    }
    ratios.sort_by(f64::total_cmp);
    println!(
        "{}: files {files}, not opened {unopened}, pages {pages}, counted (census ≥ 1 ms) {}",
        part.arg(),
        ratios.len()
    );
    let Some(&worst) = ratios.last() else {
        return;
    };
    let at = |q: f64| ratios[((ratios.len() - 1) as f64 * q) as usize];
    println!(
        "ratio pass / base: median {:.3}, 90 % {:.3}, worst {worst:.3} (median threshold 1.5)",
        at(0.5),
        at(0.9)
    );
    let [
        census,
        listed,
        unpack,
        lex,
        t27,
        names,
        base_census,
        base_ops,
    ] = sums.map(|d| d.as_secs_f64());
    println!(
        "sum, s: census with a sink {census:.3} (sink {:.3}), list {listed:.3}, unpacking {unpack:.3}, records {lex:.3}, T27 {t27:.3}, names T53 {names:.3}; base: census {base_census:.3}, records {base_ops:.3}",
        census - base_census
    );
    let (pass_total, graphics_total, color_total) = (
        pass_total.as_secs_f64(),
        graphics_total.as_secs_f64(),
        color_total.as_secs_f64(),
    );
    let share = |part: f64| {
        if pass_total > 0.0 {
            part / pass_total * 100.0
        } else {
            0.0
        }
    };
    println!(
        "all pages, s: pass {pass_total:.3}, rules of P3a-1b (graphics) {graphics_total:.3} — {:.2} % of the pass, rules of P3a-2 (color) {color_total:.3} — {:.2} % of the pass (threshold 5 %)",
        share(graphics_total),
        share(color_total)
    );
    let median = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied().unwrap_or(0.0)
    };
    let fonts_sum: f64 = fonts_files.iter().sum();
    let (fonts_median, pass_median) = (median(&mut fonts_files), median(&mut pass_files));
    println!(
        "font judges (fonts) per file, s: median {fonts_median:.5}, pass median {pass_median:.5} ({}), worst {:.4}, sum {fonts_sum:.3}",
        if fonts_median <= pass_median {
            "gate passed"
        } else {
            "gate missed"
        },
        fonts_files.last().copied().unwrap_or(0.0)
    );
}

/// Our report on one file: the findings (rule, place, text) and 'unchecked' — for analysing
/// divergences without reading the file by eye.
fn report_mode(path: &Path, flags: &Flags) {
    let part = part_of(
        flags
            .get("--part")
            .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
            .unwrap_or(Flavour::A2b),
    );
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    match check_bytes(Bytes::from(std::fs::read(path).expect("file")), &options) {
        Ok(report) => {
            for found in &report.findings {
                println!("{}\t{:?}\t{}", found.rule, found.place, found.text);
            }
            for item in &report.unchecked {
                println!("{}\tunchecked\t{}", item.rule, item.reason);
            }
        }
        Err(error) => println!("error\t{error}"),
    }
}

/// `--key value` flags.
struct Flags(BTreeMap<String, String>);

/// Flags without a value (S1-86, step 5): `--force-part` — the `--part` value overrides the
/// file's claim in `corpus`; `--tagged` — `corpus` takes only files whose catalog has
/// `/StructTreeRoot`.
const SWITCHES: [&str; 2] = ["--force-part", "--tagged"];

impl Flags {
    fn parse(args: &[String]) -> Flags {
        let mut map = BTreeMap::new();
        let mut iter = args.iter();
        while let Some(key) = iter.next() {
            assert!(key.starts_with("--"), "extra argument {key}");
            if SWITCHES.contains(&key.as_str()) {
                map.insert(key.clone(), String::new());
                continue;
            }
            let value = iter
                .next()
                .unwrap_or_else(|| panic!("{key} without a value"));
            map.insert(key.clone(), value.clone());
        }
        Flags(map)
    }

    fn get(&self, key: &str) -> Option<&String> {
        self.0.get(key)
    }

    fn landings(&self) -> Vec<String> {
        self.get("--landings")
            .map(|list| list.split(',').map(str::to_owned).collect())
            .unwrap_or_else(|| vec!["P1".to_owned()])
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(mode), Some(target)) = (args.first(), args.get(1)) else {
        eprintln!("pdfa_stand verapdf <set root> | corpus <sets.tsv> | time <file> [flags]");
        return ExitCode::from(2);
    };
    let flags = Flags::parse(&args[2..]);
    // A landing label without a single rule — a refusal: otherwise `P2a` in Latin letters gives an
    // empty comparison.
    for landing in flags.landings() {
        if !ifpdf_pdfa::RULES
            .iter()
            .any(|entry| entry.landing == landing)
        {
            eprintln!("landing '{landing}' is not in the rule table (--landings)");
            return ExitCode::from(2);
        }
    }
    if mode == "time" {
        time_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    if mode == "times" {
        times_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    if mode == "content-times" {
        content_times_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    if mode == "report" {
        report_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    let work = std::env::temp_dir().join(format!("pdfa-stand-{}", std::process::id()));
    std::fs::create_dir_all(&work).expect("temporary folder");
    // The veraPDF time zone — UTC by the same function as in the test (brief P2b-1, 'How', item 8).
    let Some(vera) = verapdf::verapdf_utc(&work.join("vera")) else {
        std::fs::remove_dir_all(&work).ok();
        eprintln!("PDFE_VERAPDF is needed");
        return ExitCode::from(2);
    };
    let ok = match mode.as_str() {
        "verapdf" => verapdf_mode(&vera, &work, Path::new(target), &flags),
        "corpus" => {
            corpus_mode(&vera, &work, Path::new(target), &flags);
            true
        }
        "convert" => convert::convert_mode(&vera, &work, Path::new(target), &flags),
        other => {
            eprintln!("mode {other}: verapdf, corpus or convert");
            false
        }
    };
    std::fs::remove_dir_all(&work).ok();
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
