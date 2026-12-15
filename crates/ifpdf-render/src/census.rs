//! The not-ready by task (brief S1-14, R2, R10; S1-15, R11; S1-18, R11; S1-24, R12): the census
//! flags whose task is not ready (R4 with stroke, R5, R7 and R8 are ready), the not-ready kinds of
//! colour conversion (`R5+`), the gs colour conversion complaints ('Ilya') and the refusals of font
//! drawing — with kinds.

use std::collections::BTreeSet;

use ifpdf_content::Feature;

/// The unfinished work of one task: the label, the page features and the kinds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Missing {
    /// 'R5+', 'R6 (S1-16)', …, 'Ilya'.
    pub task: &'static str,
    pub features: Vec<Feature>,
    /// The kinds after the pass (brief S1-15, R11): the unfinished colour conversion kinds of
    /// `R5+`,
    /// gs colour conversion complaints of 'Ilya'; the text has no file lines. For census features
    /// it is
    /// empty. At most 16 kinds, then 'N more' (diff review of S1-18 step 4, N6).
    pub kinds: Vec<String>,
}

/// The task label and its place in the list: `R5+` (the R5 kinds not measured by step 0 of S1-15),
/// R6…R11 and `R11+` (the numbers S — `research/19` §7 and the board), then 'Ilya', then the tasks
/// that are not here: their label is the task line (the executor of the task will add its own
/// label). `None` — the flag is ready (R4 with stroke S1-24, R5, R7, R8; R11 — layers from part 1
/// of S1-21, the annotations kind — from part 2).
fn label(task: &'static str) -> Option<(u8, &'static str)> {
    Some(match task {
        "R4" | "R5" | "R7" | "R8" | "R11" | "R11 layers" => return None,
        "R5+" => (5, "R5+"),
        "R6" => (6, "R6 (S1-16)"),
        "R7+" => (7, "R7+ (S1-17)"),
        "R9" => (9, "R9 (S1-19)"),
        // R10 is ready (brief S1-20, step 4; 16 bit — S1-30); the kinds without a model and step 5
        // — their own labels.
        "R9 approximate" => (9, "R9 approximate"),
        "R9 tiling" => (9, "R9 tiling"),
        "R10" => return None,
        "R10+" => (10, "R10+ (S1-20)"),
        "R11+" => (12, "R11+ (S1-21)"),
        "Ilya" => (20, "Ilya"),
        other => (25, other),
    })
}

/// The R9 flags that are ready after part 3 of S1-19 (brief S1-19, R9): the shadings of all seven
/// types and the shading pattern (the type of its shading — by its own flag). In the compositor a
/// shading is drawn since step 5g of S1-20: the segments of the painter (`shading::fill::Canvas`)
/// of all types go to the compositor — a new type drawn through it is ready there too.
const READY_R9: [Feature; 10] = [
    Feature::ShadingFunction,
    Feature::ShadingAxial,
    Feature::ShadingRadial,
    Feature::ShadingFreeForm,
    Feature::ShadingLattice,
    Feature::ShadingCoons,
    Feature::ShadingTensor,
    Feature::ShadingPattern,
    // The tiling patterns (brief S1-49, part 3).
    Feature::TilingColored,
    Feature::TilingUncolored,
];

/// The unfinished work of a page by task; empty means the page is ready to render. Under the
/// compositor
/// there is no unfinished work of its own: it composes images, text, path strokes and shadings
/// (steps 5a–5d of S1-20), tiling patterns since part 3 of S1-49, and the stroke with a shading
/// pattern since P2 of S1-73 (brief, T4); its kinds without a model come after the pass.
pub fn missing(features: &BTreeSet<Feature>) -> Vec<Missing> {
    group(features.iter().map(|&feature| (feature.task(), feature)))
}

/// The unfinished work of a page by its run `outcome` (QUEUE line 1032): [`missing`] of its
/// features, the 'Ilya' group with the kinds of its gs repairs that fail the page
/// ([`refusing_kinds`]: `default_space (<kind>)` of brief S1-34, R10, among them), at most
/// [`KINDS`], then 'N more'. The group exists only by the flag `gs_repair`; a drawn kind
/// (a measured gs repair kind is drawn as gs) neither sets it nor is named.
pub fn missing_of(outcome: &ifpdf_content::Outcome) -> Vec<Missing> {
    let mut missing = missing(&outcome.features);
    let kinds = refusing_kinds(outcome);
    for m in missing.iter_mut().filter(|m| m.task == "Ilya") {
        let mut more = 0usize;
        for kind in &kinds {
            if m.kinds.contains(kind) {
                continue;
            }
            if m.kinds.len() < KINDS {
                m.kinds.push(kind.clone());
            } else {
                more += 1;
            }
        }
        if more > 0 {
            m.kinds.push(format!("{more} more"));
        }
    }
    missing
}

/// The texts of the `pdf.gs_repair` notes of `outcome` that fail the page, without repeats, in
/// order: all but the drawn kinds (a text equal to a base text of
/// [`ifpdf_content::Outcome::drawn`], or that base text followed by ` (more such cases`, its
/// summary). The note texts carry no file lines.
pub(crate) fn refusing_kinds(outcome: &ifpdf_content::Outcome) -> Vec<String> {
    let drawn = |text: &str| {
        outcome.drawn.iter().any(|base| {
            text.strip_prefix(base.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(" (more such cases"))
        })
    };
    let mut seen = BTreeSet::new();
    outcome
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair" && !drawn(&w.text))
        .filter(|w| seen.insert(w.text.as_str()))
        .map(|w| w.text.clone())
        .collect()
}

/// The flags by task: a group per label, the groups — by the task's place, then by the label; the
/// flags in a group — in order of arrival.
fn group(items: impl IntoIterator<Item = (&'static str, Feature)>) -> Vec<Missing> {
    let mut groups: Vec<(u8, Missing)> = Vec::new();
    for (task, feature) in items {
        if task == "R9" && READY_R9.contains(&feature) {
            continue;
        }
        // A stroke with a pattern (brief S1-24, R10 item 8) — S1-19 paints the stroke region with
        // the shading; a tiling pattern stays 'R9 tiles' through its own flag.
        if task == "S1-19" && feature == Feature::StrokePattern {
            continue;
        }
        // S1-166 P1 D5: a transfer function in an ExtGState is ignored by the standard (ISO
        // 32000-2 3.15, 10.5); the page function turns the feature into `pdf.by_standard`.
        if feature == Feature::Transfer {
            continue;
        }
        // S1-184 D3, S1-201 D1: the colourant a DeviceN naming `All` pushes beyond the capacity,
        // and a colourant of a colour space written in an inline image beyond it, is drawn as gs
        // draws it (no plate on a plate target, through its alternate where the target lacks it);
        // the feature stays for the flattening raster, `info` and the census CSV.
        if feature == Feature::InkDrop {
            continue;
        }
        let Some((rank, task)) = label(task) else {
            continue;
        };
        match groups.iter_mut().find(|(_, group)| group.task == task) {
            Some((_, group)) if group.features.contains(&feature) => {}
            Some((_, group)) => group.features.push(feature),
            None => groups.push((
                rank,
                Missing {
                    task,
                    features: vec![feature],
                    kinds: Vec::new(),
                },
            )),
        }
    }
    groups.sort_by_key(|(rank, group)| (*rank, group.task));
    groups.into_iter().map(|(_, group)| group).collect()
}

/// A drawing refusal (brief S1-18, R11): the task label ('Ilya', 'R8+', 'gs draws, we do not'), the
/// flag and the kind without file lines. The drawing is skipped, the pass runs to the end.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Refused {
    pub(crate) task: &'static str,
    pub(crate) feature: Feature,
    pub(crate) kind: String,
}

/// The kinds of a task in the list: the rest — by the count 'N more' (on a page with 10⁵ fonts
/// outside the map every one has its own kind).
pub(crate) const KINDS: usize = 16;

/// The not-ready after the pass (brief S1-15, R11; S1-18, R11): the flags met by the device; the
/// not-ready kinds of colour conversion — `R5+` with the colour space flag and the kinds `unready`;
/// the gs colour conversion complaints `repairs` — 'Ilya', `gs_repair`, with the kinds; the
/// not-ready kinds of images `images` (brief S1-17, R3, R16) — 'R7+ (S1-17)' with the flag `image`;
/// the drawing refusals `refused` — by their own label with the kind. The refusing gs repair kinds
/// of the content `content` ([`refusing_kinds`]) fill the 'Ilya' group, never create it.
pub(crate) fn after_pass(
    features: &BTreeSet<Feature>,
    unready: &BTreeSet<Feature>,
    unready_kinds: &[String],
    repairs: &[String],
    images: &[String],
    refused: &[Refused],
    content: &[String],
) -> Vec<Missing> {
    let mut items: Vec<(&'static str, Feature)> = features
        .iter()
        .map(|&feature| (feature.task(), feature))
        .collect();
    items.extend(unready.iter().map(|&feature| ("R5+", feature)));
    if !repairs.is_empty() {
        items.push(("Ilya", Feature::GsRepair));
    }
    if !images.is_empty() {
        items.push(("R7+", Feature::Image));
    }
    items.extend(refused.iter().map(|r| (r.task, r.feature)));
    let mut missing = group(items);
    for m in &mut missing {
        let (kinds, content): (&[String], &[String]) = match m.task {
            "R5+" => (unready_kinds, &[]),
            "Ilya" => (repairs, content),
            "R7+ (S1-17)" => (images, &[]),
            _ => (&[], &[]),
        };
        let own = refused
            .iter()
            .filter(|r| label(r.task).is_some_and(|(_, task)| task == m.task))
            .map(|r| &r.kind);
        let mut seen = BTreeSet::new();
        let mut more = 0usize;
        for kind in kinds.iter().chain(content).chain(own) {
            if !seen.insert(kind) {
                continue;
            }
            if m.kinds.len() < KINDS {
                m.kinds.push(kind.clone());
            } else {
                more += 1;
            }
        }
        if more > 0 {
            m.kinds.push(format!("{more} more"));
        }
    }
    missing
}

/// The list as a line: `R5+: icc (kind); R10 (S1-20): page_group; Ilya: gs_repair`.
pub(crate) fn list(missing: &[Missing]) -> String {
    missing
        .iter()
        .map(|m| {
            let names: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
            if m.kinds.is_empty() {
                format!("{}: {}", m.task, names.join(", "))
            } else if names.is_empty() {
                format!("{}: ({})", m.task, m.kinds.join("; "))
            } else {
                format!("{}: {} ({})", m.task, names.join(", "), m.kinds.join("; "))
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order of the known tasks — `R5+`, R6…R11, 'Ilya'; the flags R4 and R5 are not included
    /// (S1-15 draws them; the expectation of S1-14 was changed by A1 of the brief S1-15), the
    /// stroke too (S1-24 draws it; the expectation was changed by R12 of the brief S1-24).
    #[test]
    fn order_and_labels() {
        let features: BTreeSet<Feature> = [
            Feature::GsRepair,
            Feature::TextTrueType,
            Feature::Path,
            Feature::Overprint,
            Feature::DeviceRgb,
            Feature::Transfer,
            Feature::Stroke,
            Feature::Intent,
            Feature::DeviceCmyk,
        ]
        .into();
        let missing = missing(&features);
        assert_eq!(list(&missing), "Ilya: gs_repair");
        let ready: BTreeSet<Feature> = [
            Feature::Path,
            Feature::ClipPath,
            Feature::DeviceGray,
            Feature::DeviceCmyk,
            Feature::Intent,
            Feature::DeviceRgb,
            Feature::IccBased,
            Feature::Separation,
            Feature::DeviceN,
            Feature::Overprint,
            Feature::DeviceParams,
            Feature::Stroke,
        ]
        .into();
        assert!(super::missing(&ready).is_empty());
    }

    /// The compositor is on: text, images, stroke of paths and text, shadings of all types are
    /// ready (steps 5a–5g), tiling patterns — since part 3 of S1-49, a stroke with a shading
    /// pattern — since P2 of S1-73 (T4); without the compositor — only its own task.
    #[test]
    fn compositor_holds_tiling() {
        let plain: BTreeSet<Feature> = [
            Feature::Path,
            Feature::Image,
            Feature::TextType1,
            Feature::TextType3,
            Feature::TextClip,
            Feature::ConstantAlpha,
        ]
        .into();
        assert!(missing(&plain).is_empty());
        let mut composing = plain.clone();
        composing.insert(Feature::GsCompositor);
        assert!(missing(&composing).is_empty());
        // Shadings of all seven types and the shading pattern are ready since part 3 of S1-19, in
        // the compositor — since step 5g.
        let shadings = [
            Feature::ShadingFunction,
            Feature::ShadingAxial,
            Feature::ShadingRadial,
            Feature::ShadingFreeForm,
            Feature::ShadingLattice,
            Feature::ShadingCoons,
            Feature::ShadingTensor,
            Feature::ShadingPattern,
        ];
        let mut alone = plain.clone();
        alone.extend(shadings);
        assert!(missing(&alone).is_empty());
        composing.extend(shadings);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        // Tiling patterns in the compositor are ready (brief S1-49, part 3), a stroke with a
        // shading pattern — since P2 of S1-73 (T4).
        composing.insert(Feature::TilingColored);
        composing.insert(Feature::TilingUncolored);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        composing.insert(Feature::StrokePattern);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        // A stroke of paths (S1-24) in the compositor is ready (step 5v), a stroke of text — step
        // 5g.
        let mut stroked = plain.clone();
        stroked.insert(Feature::Stroke);
        stroked.insert(Feature::TextStroke);
        assert!(missing(&stroked).is_empty());
        stroked.insert(Feature::GsCompositor);
        assert!(missing(&stroked).is_empty(), "{}", list(&missing(&stroked)));
    }

    /// An item with kinds and no feature (the proof refusal of S1-78-P3) prints one space
    /// before the bracket; an item with features prints as before.
    #[test]
    fn item_without_features_has_one_space() {
        let item = |features: Vec<Feature>| Missing {
            task: crate::PROOF_TASK,
            features,
            kinds: vec![crate::PROOF_WITH_TRANSPARENCY.to_string()],
        };
        assert_eq!(
            list(&[item(Vec::new())]),
            "S1-78: (proof profile with transparency)"
        );
        assert_eq!(
            list(&[item(vec![Feature::GsRepair])]),
            "S1-78: gs_repair (proof profile with transparency)"
        );
    }

    /// After the pass: the not-ready kinds of colour conversion — `R5+` with the colour space flag
    /// and the kinds, the gs complaints — 'Ilya' with the kinds; the census flag `gs_repair` is not
    /// doubled.
    #[test]
    fn after_pass_keeps_kinds() {
        let features: BTreeSet<Feature> = [Feature::Stroke, Feature::GsRepair].into();
        let unready: BTreeSet<Feature> = [Feature::IccBased].into();
        let missing = after_pass(
            &features,
            &unready,
            &["ICCBased: профиль не Gray, RGB, CMYK, Lab".into()],
            &["ошибка вычисления функции оттенка: деление на 0".into()],
            &[],
            &[],
            &[],
        );
        assert_eq!(
            list(&missing),
            "R5+: icc (ICCBased: профиль не Gray, RGB, CMYK, Lab); Ilya: gs_repair \
             (ошибка вычисления функции оттенка: деление на 0)"
        );
        assert!(after_pass(&BTreeSet::new(), &BTreeSet::new(), &[], &[], &[], &[], &[]).is_empty());
    }

    /// The font drawing refusals (brief S1-18, R11): the own label, the flag and the kind; 'Ilya'
    /// shares a group with the gs complaints, the kinds are not doubled.
    #[test]
    fn refused_fonts_keep_kinds() {
        let refused = |task, feature, kind: &str| Refused {
            task,
            feature,
            kind: kind.into(),
        };
        let all = [
            refused("Ilya", Feature::TextUnembedded, "шрифт вне карты /FooBar"),
            refused("R8+", Feature::TextTrueType, "CFF2"),
            refused("gs draws, we do not", Feature::TextTrueType, "нет hmtx"),
            refused("Ilya", Feature::TextTrueType, "битая программа шрифта (x)"),
        ];
        let missing = after_pass(
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[],
            &["жалоба".into()],
            &[],
            &all,
            &[],
        );
        assert_eq!(
            list(&missing),
            "Ilya: gs_repair, text_unembedded, text_truetype (жалоба; шрифт вне карты \
             /FooBar; битая программа шрифта (x)); R8+: text_truetype (CFF2); gs draws, \
             we do not: text_truetype (нет hmtx)"
        );
    }

    /// T2 of S1-96 (QUEUE line 1032): the refusal before the pass names the refusing gs repair
    /// kinds of the page, at most [`KINDS`] and 'N more', each once, `default_space (…)` among
    /// them; a drawn kind and its summary are not named. Catches an unbounded or repeated refusal
    /// text on a page with 10⁵ repairs and the summary of a drawn kind leaking in.
    #[test]
    fn missing_of_names_refusing_kinds() {
        let note = |text: &str| ifpdf_model::Warning {
            code: "pdf.gs_repair",
            text: text.into(),
            object: None,
            offset: None,
        };
        let space = "default_space (DefaultRGB is not an RGB space)";
        let refusing: Vec<String> = (0..17)
            .map(|k| format!("too few operands for /op{k:02}: operator skipped"))
            .collect();
        let drawn = "form loop: repeated Do skipped";
        let mut repairs = vec![note(space)];
        repairs.extend(refusing.iter().map(|t| note(t)));
        repairs.insert(4, note(&refusing[1]));
        repairs.insert(6, note(drawn));
        repairs.push(note(&format!("{drawn} (more such cases: 3)")));
        let outcome = ifpdf_content::Outcome {
            repairs,
            drawn: vec![drawn.into()],
            features: [Feature::GsRepair].into(),
            ..Default::default()
        };
        let missing = missing_of(&outcome);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].task, "Ilya");
        // The `default_space` text and the 17 refusing ones: 18 distinct kinds.
        let mut expected = vec![space.to_owned()];
        expected.extend(refusing[..KINDS - 1].iter().cloned());
        expected.push(format!("{} more", 18 - KINDS));
        assert_eq!(missing[0].kinds, expected);
    }

    /// 10⁵ fonts outside the map — 10⁵ different kinds (diff review of S1-18 step 4, N6): the list
    /// has the first [`KINDS`] in order of refusals and 'N more'; a repeat of a kind is not
    /// counted.
    #[test]
    fn many_kinds_are_counted() {
        let n = 100_000;
        let mut all: Vec<Refused> = (0..n)
            .map(|k| Refused {
                task: "Ilya",
                feature: Feature::TextUnembedded,
                kind: format!("шрифт вне карты /F{k:06}"),
            })
            .collect();
        all.push(all[0].clone());
        let missing = after_pass(&BTreeSet::new(), &BTreeSet::new(), &[], &[], &[], &all, &[]);
        let kinds = &missing[0].kinds;
        assert_eq!(kinds.len(), KINDS + 1);
        assert_eq!(
            kinds[..KINDS],
            all[..KINDS]
                .iter()
                .map(|r| r.kind.clone())
                .collect::<Vec<_>>()[..]
        );
        assert_eq!(kinds[KINDS], format!("{} more", n - KINDS));
    }

    /// A task that is not in the label list (a neighbour's flag, for example `"R9+"`): the label is
    /// the task line, the place — after 'Ilya'; two such tasks — two groups (diff review of steps
    /// 4–5 S1-14, item 2; `R5+` of S1-15 and `R7+` of S1-17 are now known — the example was changed
    /// by A1 of the briefs S1-15 and S1-17).
    #[test]
    fn unknown_task_keeps_its_name() {
        assert_eq!(label("R9+"), Some((25, "R9+")));
        assert_eq!(label("R5+"), Some((5, "R5+")));
        assert_eq!(label("R7+"), Some((7, "R7+ (S1-17)")));
        let missing = group([
            ("R8+", Feature::TextTrueType),
            ("R9+", Feature::Overprint),
            ("Ilya", Feature::GsRepair),
            ("R6", Feature::DeviceRgb),
            ("R9+", Feature::DeviceN),
        ]);
        assert_eq!(
            list(&missing),
            "R6 (S1-16): device_rgb; Ilya: gs_repair; R8+: text_truetype; \
             R9+: overprint, device_n"
        );
    }
}
