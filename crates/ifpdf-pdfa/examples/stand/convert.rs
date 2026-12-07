//! Stand mode `convert` (S1-60 design, П4а/П4б step 7 and "Checks П4б"; S1-60-P3b step 15,
//! K9).
//!
//! ```text
//! pdfa_stand convert <sets.tsv | file.pdf> [--part 1b|2b|3b] [--sets pub,web,prod]
//!     [--policy keep|remove|fail] [--fields on|off] [--render <dpi>] [--out <dir>]
//! ```
//!
//! Every file of the sets (or the one file) is converted to each part (all three without
//! `--part`) under the policy (`remove` by default) with the fields `output_intent` and
//! `device_defaults` (off with `--fields off`): sRGB for every file, ISOcoated v2 for a file
//! that paints with DeviceCMYK (R0 of part 2 finds 6.2.4.3-3) or, for part 1, whose
//! transparency the `flatten` field takes (72 dpi, ISOcoated v2 raster); `device_defaults`
//! with the same profiles; `fonts` (every substituted font, `Unavailable::Fail`). The outcome per file is "claimed", "no claim" (`Keep`), "refused" with the
//! refusal code and rules, "write failed", "not opened" or "panic". Every claimed output goes
//! to veraPDF by its part: a rejection fails the run (exit 1).
//!
//! `--render <dpi>`: each file is converted once more under `Keep` without fields, so only
//! `Fix` steps run, and every page of the input and of the written output is rendered by
//! `ifpdf-render`; the plates must be equal byte for byte (S1-60 design, "Checks П4б",
//! third item). A page that differs fails the run. `--out <dir>` keeps the outputs.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ifpdf_conform::testing::verapdf::{Flavour, Outcome, VeraPdf};
use ifpdf_conform::{Options, Part};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_pdfa::{
    A1A, A1B, A2A, A2B, A2U, A3A, A3B, A3U, Converted, DeviceDefaults, PdfaIntent, PdfaTarget,
    Policy,
};

use super::Flags;

/// sRGB, ICC v2.1, class `mntr` (`ifpdf-color` profiles, README there).
const SRGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
/// ISOcoated v2 (FOGRA39), ICC v2.1, class `prtr` (`ifpdf-color` profiles, README there).
const ISOCOATED: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// sGrey, ICC v4, class `mntr` (`ifpdf-color` profiles, README there).
const SGREY: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");

/// Files in one veraPDF call (the stand's other modes use the same size).
const FOLDER: usize = 100;

/// The outcome of one file and part.
enum Done {
    NotOpened,
    Claimed(Bytes, Vec<&'static str>),
    NoClaim,
    /// Code, rules, whether an item is the T105 guard (packet outside the model).
    Refused(&'static str, Vec<String>, bool),
    WriteFailed(&'static str),
    Panic,
}

/// Counts of one set and part.
#[derive(Default)]
struct Group {
    files: usize,
    claimed: usize,
    no_claim: usize,
    not_opened: usize,
    write_failed: BTreeMap<&'static str, usize>,
    refused: BTreeMap<&'static str, usize>,
    /// Refusal rules (from the first 20 items of `pdfa.cannot_conform`): files per rule.
    rules: BTreeMap<String, usize>,
    /// Refused files with the T105 guard among their refusal items (rollback 6).
    t105: usize,
    /// Steps of claimed files: files per step kind.
    steps: BTreeMap<&'static str, usize>,
    panics: Vec<String>,
    compliant: usize,
    rejected: Vec<String>,
    vera_failed: Vec<String>,
    /// Claimed outputs waiting for veraPDF: file name in the folder → label.
    pending: Vec<String>,
    render: Render,
}

/// Render "before/after" counts.
#[derive(Default)]
struct Render {
    equal: usize,
    differ: Vec<String>,
    not_rendered: usize,
    files: usize,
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

fn intent(cmyk: bool) -> PdfaIntent {
    let (profile, info) = if cmyk {
        (ISOCOATED, "ISOcoated v2 (FOGRA39)")
    } else {
        (SRGB, "sRGB")
    };
    PdfaIntent {
        profile: Bytes::from(profile.to_vec()),
        condition_identifier: "Custom".into(),
        condition: None,
        registry_name: None,
        info: Some(info.into()),
    }
}

fn defaults() -> DeviceDefaults {
    DeviceDefaults {
        gray: None,
        rgb: Some(Bytes::from(SRGB.to_vec())),
        cmyk: Some(Bytes::from(ISOCOATED.to_vec())),
    }
}

/// The `flatten` field of the stand: 72 dpi, raster in ISOcoated v2 (its intent goes with
/// it), annotations kept, the part limit on channels.
fn flatten() -> ifpdf_flatten::Flatten {
    ifpdf_flatten::Flatten {
        dpi: 72,
        color: ifpdf_flatten::Color {
            gray: SGREY.into(),
            rgb: SRGB.into(),
            output: ISOCOATED.into(),
        },
        annotations: ifpdf_flatten::Annotations::Keep,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 32,
    }
}

/// The `fonts` field of the stand: every substituted font, refusal where none is available
/// (S1-60 design, neighbours seam item 4, for `Remove`).
fn fonts() -> ifpdf_font::embed::Embed {
    ifpdf_font::embed::Embed::new(Vec::new(), ifpdf_font::embed::Unavailable::Fail)
}

/// R0 of `part` finds a rule of `rules` (local ids by prefix).
fn finds(bytes: &[u8], part: &'static Part, rules: &[&str]) -> bool {
    let Ok(doc) = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()) else {
        return false;
    };
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    ifpdf_pdfa::check(&doc, &options).is_ok_and(|report| {
        report.findings.iter().any(|finding| {
            let local = finding
                .rule
                .split_once(':')
                .map_or(finding.rule, |(_, l)| l);
            rules.iter().any(|rule| local.starts_with(rule))
        })
    })
}

/// A file paints with DeviceCMYK where PDF/A wants a CMYK intent: R0 of part 2 finds
/// 6.2.4.3-3 (`fields::device_rules` of `convert`).
fn paints_cmyk(bytes: &[u8]) -> bool {
    finds(bytes, &A2B, &["6.2.4.3-3"])
}

/// Part 1 transparency the `flatten` field takes (rows of class `П:flatten`): the raster
/// is CMYK, so the file gets the CMYK intent.
fn flattened(bytes: &[u8]) -> bool {
    finds(bytes, &A1B, &["6.4-", "6.5.3-1"])
}

/// Rules of a refusal text: lines `- <rule> …` of `pdfa.cannot_conform`.
fn refusal_rules(message: &str) -> Vec<String> {
    let mut rules = BTreeSet::new();
    for line in message.lines() {
        let Some(rest) = line.strip_prefix("- ") else {
            continue;
        };
        // `pdfa2:6.2.4.3-2 (object 3 0): …` or `pdfa2:6.2.4.3-2: …`.
        let end = [rest.find(' '), rest.find(": ")]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(rest.len());
        rules.insert(rest[..end].to_owned());
    }
    rules.into_iter().collect()
}

/// Convert and write one file; a panic is caught and counted (principle 7).
fn run(bytes: &[u8], target: &PdfaTarget) -> (Done, Option<Converted>) {
    let limits = ifpdf_conform::Limits::default();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Ok(mut doc) = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()) else {
            return (Done::NotOpened, None);
        };
        let converted = match ifpdf_pdfa::convert(&mut doc, target, &limits) {
            Ok(converted) => converted,
            Err(error) => {
                let guard = error.message.contains("outside the model (T105)");
                return (
                    Done::Refused(error.code, refusal_rules(&error.message), guard),
                    None,
                );
            }
        };
        match ifpdf_pdfa::write(&mut doc, &converted, &limits) {
            Ok(written) if converted.claimable => {
                let mut kinds: Vec<&'static str> = converted
                    .fixed
                    .iter()
                    .chain(&converted.removed)
                    .map(|step| step.kind)
                    .collect();
                kinds.sort_unstable();
                kinds.dedup();
                (Done::Claimed(written.saved.bytes, kinds), Some(converted))
            }
            Ok(written) => (
                Done::Claimed(written.saved.bytes, Vec::new()),
                Some(converted),
            ),
            Err(error) => (Done::WriteFailed(error.code), Some(converted)),
        }
    }));
    match outcome {
        Ok((Done::Claimed(_, _), Some(converted))) if !converted.claimable => {
            (Done::NoClaim, Some(converted))
        }
        Ok(done) => done,
        Err(_) => (Done::Panic, None),
    }
}

/// Plates of every page; `None` for a page `ifpdf-render` does not render.
fn plates(bytes: &[u8], dpi: u32) -> Option<Vec<Option<ifpdf_render::Plates>>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let options = ifpdf_render::Options::new(dpi);
    let pages = (1..=doc.page_count())
        .map(|number| {
            let page = doc.page(number)?.ok()?;
            ifpdf_render::render(&doc, &page, &options)
                .ok()
                .map(|rendered| rendered.plates)
        })
        .collect();
    Some(pages)
}

/// Render "before/after" of the `Keep` conversion without fields: only `Fix` steps run.
fn render(bytes: &[u8], part: &'static Part, dpi: u32, label: &str, render: &mut Render) {
    let target = PdfaTarget {
        part,
        policy: Policy::Keep,
        output_intent: None,
        device_defaults: None,
        date: None,
        flatten: None,
        fonts: None,
    };
    let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
        let limits = ifpdf_conform::Limits::default();
        let converted = ifpdf_pdfa::convert(&mut doc, &target, &limits).ok()?;
        if converted.unchanged || converted.fixed.is_empty() {
            return None;
        }
        let written = ifpdf_pdfa::write(&mut doc, &converted, &limits).ok()?;
        Some(written.saved.bytes)
    }));
    let Ok(Some(after)) = written else {
        return;
    };
    let (Some(before), after) = (plates(bytes, dpi), plates(&after, dpi)) else {
        return;
    };
    render.files += 1;
    let after = after.unwrap_or_default();
    for (index, page) in before.iter().enumerate() {
        match (page, after.get(index)) {
            (None, _) => render.not_rendered += 1,
            (Some(a), Some(Some(b))) if a == b => render.equal += 1,
            _ => render.differ.push(format!("{label} p.{}", index + 1)),
        }
    }
    if after.len() > before.len() {
        render.differ.push(format!(
            "{label}: {} pages after, {} before",
            after.len(),
            before.len()
        ));
    }
}

/// veraPDF on the pending claimed outputs of a group.
fn validate(vera: &VeraPdf, dir: &Path, flavour: Flavour, group: &mut Group) {
    if group.pending.is_empty() {
        return;
    }
    match super::call(vera, dir, flavour) {
        Some(files) => {
            for (index, label) in group.pending.iter().enumerate() {
                match files.get(&format!("{index}.pdf")) {
                    Some(Outcome::Validated {
                        compliant: true, ..
                    }) => group.compliant += 1,
                    Some(Outcome::Validated { rules, .. }) => {
                        let failed: Vec<String> = rules
                            .iter()
                            .filter(|rule| rule.status == "failed")
                            .map(|rule| format!("{}-{}", rule.clause, rule.test))
                            .collect();
                        group
                            .rejected
                            .push(format!("{label}: {}", failed.join(", ")));
                    }
                    other => group.vera_failed.push(format!("{label}: {other:?}")),
                }
            }
        }
        None => group
            .vera_failed
            .extend(group.pending.iter().map(|label| format!("{label}: call"))),
    }
    group.pending.clear();
    std::fs::remove_dir_all(dir).ok();
    std::fs::create_dir_all(dir).expect("veraPDF folder");
}

/// Inputs: `(set, label, path)` of `sets.tsv` rows of `--sets`, or the one PDF file.
fn inputs(target: &Path, flags: &Flags) -> Vec<(String, String, PathBuf)> {
    if target.extension().is_some_and(|ext| ext == "pdf") {
        let label = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        return vec![("file".into(), label, target.to_owned())];
    }
    let wanted: Vec<String> = flags
        .get("--sets")
        .map(|sets| sets.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["pub".into(), "web".into(), "prod".into()]);
    let text = std::fs::read_to_string(target).expect("sets.tsv");
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let [set, label, path, ..] = cols[..] else {
            panic!("sets.tsv: six columns");
        };
        if wanted.iter().any(|want| want == set) {
            out.push((set.to_owned(), label.to_owned(), PathBuf::from(path)));
        }
    }
    out
}

fn print(set: &str, flavour: Flavour, policy: &str, fields: bool, group: &Group, secs: f64) {
    let refused: usize = group.refused.values().sum();
    let failed: usize = group.write_failed.values().sum();
    println!(
        "convert {set}, {}, {policy}, fields {} ({} files, {secs:.1} s): claimed {} (veraPDF \
         compliant {}, rejected {}, call failed {}), no claim {}, refused {refused}, write \
         failed {failed}, not opened {}, panics {}; T105 guard among refusal items {}",
        flavour.arg(),
        if fields { "on" } else { "off" },
        group.files,
        group.claimed,
        group.compliant,
        group.rejected.len(),
        group.vera_failed.len(),
        group.no_claim,
        group.not_opened,
        group.panics.len(),
        group.t105,
    );
    let line = |title: &str, map: &BTreeMap<String, usize>| {
        if !map.is_empty() {
            let mut sorted: Vec<_> = map.iter().collect();
            sorted.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let items: Vec<String> = sorted.iter().map(|(k, v)| format!("{k} {v}")).collect();
            println!("  {title}: {}", items.join(", "));
        }
    };
    let owned = |map: &BTreeMap<&'static str, usize>| -> BTreeMap<String, usize> {
        map.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    };
    line("refused by code", &owned(&group.refused));
    line("refusal rules (files)", &group.rules);
    line("write failed by code", &owned(&group.write_failed));
    line("steps of claimed files (files)", &owned(&group.steps));
    for (title, list) in [
        ("rejected by veraPDF", &group.rejected),
        ("veraPDF call failed", &group.vera_failed),
        ("panics", &group.panics),
    ] {
        for item in list.iter().take(30) {
            println!("  {title}: {item}");
        }
    }
    let render = &group.render;
    if render.files > 0 {
        println!(
            "  render before/after (Keep, no fields; {} files): pages equal {}, differ {}, \
             not rendered {}",
            render.files,
            render.equal,
            render.differ.len(),
            render.not_rendered
        );
        for item in render.differ.iter().take(30) {
            println!("  render differs: {item}");
        }
    }
}

/// The mode; `false` — a claimed output rejected by veraPDF, a veraPDF call failed, a panic or
/// a page rendered differently.
pub(super) fn convert_mode(vera: &VeraPdf, work: &Path, target: &Path, flags: &Flags) -> bool {
    let (policy, policy_name) = match flags.get("--policy").map(String::as_str) {
        None | Some("remove") => (Policy::Remove, "Remove"),
        Some("keep") => (Policy::Keep, "Keep"),
        Some("fail") => (Policy::Fail, "Fail"),
        Some(other) => panic!("--policy keep|remove|fail: {other}"),
    };
    let fields = flags.get("--fields").is_none_or(|value| value != "off");
    let dpi: Option<u32> = flags
        .get("--render")
        .map(|value| value.parse().expect("--render <dpi>"));
    let flavours: Vec<Flavour> = match flags.get("--part") {
        Some(arg) => vec![super::flavour(arg).expect("--part 1b|2b|3b")],
        None => vec![Flavour::A1b, Flavour::A2b, Flavour::A3b],
    };
    let out = flags.get("--out").map(PathBuf::from);
    if let Some(out) = &out {
        std::fs::create_dir_all(out).expect("--out folder");
    }
    let mut by_set: BTreeMap<String, Vec<(String, PathBuf)>> = BTreeMap::new();
    for (set, label, path) in inputs(target, flags) {
        by_set.entry(set).or_default().push((label, path));
    }
    let mut ok = true;
    for (set, files) in &by_set {
        let started = Instant::now();
        let mut groups: Vec<Group> = flavours.iter().map(|_| Group::default()).collect();
        let dirs: Vec<PathBuf> = flavours
            .iter()
            .map(|flavour| work.join(format!("convert-{set}-{}", flavour.arg())))
            .collect();
        for dir in &dirs {
            std::fs::create_dir_all(dir).expect("veraPDF folder");
        }
        for (label, path) in files {
            let Ok(bytes) = std::fs::read(path) else {
                for group in &mut groups {
                    group.files += 1;
                    group.not_opened += 1;
                }
                continue;
            };
            let cmyk = fields && paints_cmyk(&bytes);
            let one = fields && flavours.contains(&Flavour::A1b) && flattened(&bytes);
            for (index, flavour) in flavours.iter().enumerate() {
                let group = &mut groups[index];
                let part = part_of(*flavour);
                group.files += 1;
                let flat = one && *flavour == Flavour::A1b;
                let target = PdfaTarget {
                    part,
                    policy,
                    output_intent: fields.then(|| intent(cmyk || flat)),
                    device_defaults: fields.then(defaults),
                    date: None,
                    flatten: flat.then(flatten),
                    fonts: fields.then(fonts),
                };
                let (done, _) = run(&bytes, &target);
                match done {
                    Done::NotOpened => group.not_opened += 1,
                    Done::NoClaim => group.no_claim += 1,
                    Done::Panic => group.panics.push(label.clone()),
                    Done::WriteFailed(code) => *group.write_failed.entry(code).or_default() += 1,
                    Done::Refused(code, rules, guard) => {
                        *group.refused.entry(code).or_default() += 1;
                        group.t105 += usize::from(guard);
                        for rule in rules {
                            *group.rules.entry(rule).or_default() += 1;
                        }
                    }
                    Done::Claimed(output, kinds) => {
                        group.claimed += 1;
                        for kind in kinds {
                            *group.steps.entry(kind).or_default() += 1;
                        }
                        let name = format!("{}.pdf", group.pending.len());
                        std::fs::write(dirs[index].join(&name), &output[..])
                            .expect("veraPDF input");
                        if let Some(out) = &out {
                            let stem = Path::new(label)
                                .file_stem()
                                .map(|stem| stem.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let kept = format!("{stem}-{}-{policy_name}.pdf", flavour.arg());
                            std::fs::write(out.join(kept), &output[..]).expect("--out file");
                        }
                        group.pending.push(label.clone());
                        if group.pending.len() == FOLDER {
                            validate(vera, &dirs[index], *flavour, group);
                        }
                    }
                }
                if let Some(dpi) = dpi {
                    render(&bytes, part, dpi, label, &mut group.render);
                }
            }
        }
        for (index, flavour) in flavours.iter().enumerate() {
            validate(vera, &dirs[index], *flavour, &mut groups[index]);
            let group = &groups[index];
            print(
                set,
                *flavour,
                policy_name,
                fields,
                group,
                started.elapsed().as_secs_f64(),
            );
            ok &= group.rejected.is_empty()
                && group.vera_failed.is_empty()
                && group.panics.is_empty()
                && group.render.differ.is_empty();
            std::fs::remove_dir_all(&dirs[index]).ok();
        }
    }
    ok
}
