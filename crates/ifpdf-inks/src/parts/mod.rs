//! The edit of parts by an explicit condition (brief S1-68, `design.md` §4): to select the parts of
//! a page, the drawings that the interpreter executes in printing, one side each, by side, colour
//! and layer, and to write to them the overprint (`/OP`, `/op`, `/OPM`) and the colour (P2, §6a).
//! The condition and the value are call parameters; there are no defaults and no modes. The rules
//! are JSON (`serde`), like the ticket.
use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::plan::MAX_NAME;
use crate::{Applied, Error, Limits, Warning};
use ifpdf_model::{Document, EditOptions};

mod color;
mod decide;
mod meter;
mod pass;
mod write;

pub use decide::{Report, RuleReport, SideCount};

/// The rules in one call: not more than this (`design.md` §4).
pub const MAX_RULES: usize = 1024;

/// The side of a part (`design.md` §2): the overprint flag of strokes is `OP`, of the others `op`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Side {
    /// The painting of a path with a fill (`f`, `F`, `f*`, `B`…`b*`).
    PathFill,
    /// The painting of a path with a stroke (`S`, `s`, `B`…`b*`).
    PathStroke,
    /// The show of text at `Tr` 0, 2, 4, 6; the drawings of a Type 3 glyph `d1`, the fills of a
    /// glyph `d0`.
    TextFill,
    /// The show of text at `Tr` 1, 2, 5, 6; the strokes of a Type 3 glyph `d0`.
    TextStroke,
    /// An image (`Do`, `BI`), not a stencil mask.
    Image,
    /// A stencil mask (`/ImageMask true`, `BI /IM true`): the fill colour.
    Stencil,
    /// `sh`.
    Shading,
}

impl Side {
    /// The side of a stroke: its flag is `OP`.
    pub fn stroke(self) -> bool {
        matches!(self, Side::PathStroke | Side::TextStroke)
    }
}

/// The family of the current colour space, after `/Default*` (§8.6.5.6). CalCMYK is as DeviceCMYK,
/// NChannel is `DeviceN`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[non_exhaustive]
pub enum Family {
    DeviceGray,
    #[serde(rename = "DeviceRGB")]
    DeviceRgb,
    #[serde(rename = "DeviceCMYK")]
    DeviceCmyk,
    CalGray,
    #[serde(rename = "CalRGB")]
    CalRgb,
    Lab,
    #[serde(rename = "ICCBased")]
    IccBased,
    Indexed,
    Pattern,
    Separation,
    DeviceN,
}

impl Family {
    /// The number of components of the family, if it is known by the rule; for `ICCBased` and
    /// `DeviceN` it is by the part, and for `Indexed` and `Pattern` the components condition never
    /// passes.
    pub fn components(self) -> Option<usize> {
        match self {
            Family::DeviceGray | Family::CalGray | Family::Separation => Some(1),
            Family::DeviceRgb | Family::CalRgb | Family::Lab => Some(3),
            Family::DeviceCmyk => Some(4),
            Family::IccBased | Family::Indexed | Family::Pattern | Family::DeviceN => None,
        }
    }

    /// The component values lie in [0, 1] (Tables 61–63, §8.6.6.4, §8.6.6.5).
    fn unit_range(self) -> bool {
        matches!(
            self,
            Family::DeviceGray
                | Family::DeviceRgb
                | Family::DeviceCmyk
                | Family::Separation
                | Family::DeviceN
        )
    }
}

/// The colour condition of a part (`design.md` §3). The list of the conditions of a rule is OR; an
/// empty one is any colour. The intervals are closed, the comparison is by f32 without a tolerance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ColorTest {
    /// The family is equal.
    Family(Family),
    /// The family is equal, each component is in its interval `[lo, hi]`.
    Components {
        family: Family,
        ranges: Vec<[f32; 2]>,
    },
    /// A Separation with this name or a DeviceN where the name is in the array of names. `range` is
    /// the tint of this ink in the interval (`None`: the name is enough); `alone` means the other
    /// components of the DeviceN are 0.
    Colorant {
        name: String,
        #[serde(default)]
        range: Option<[f32; 2]>,
        #[serde(default)]
        alone: bool,
    },
}

/// Layers: hidden content (`Paint::visible == false`) is a part only with `All` (T4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Layers {
    Visible,
    All,
}

/// The selection of parts: a side from `sides`, a colour by `colors`, a layer by `layers`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Select {
    pub sides: BTreeSet<Side>,
    #[serde(default)]
    pub colors: Vec<ColorTest>,
    pub layers: Layers,
}

impl Select {
    /// The selection of the sides `sides` in the layers `layers`, of any colour (`colors` is
    /// empty).
    pub fn new(sides: BTreeSet<Side>, layers: Layers) -> Select {
        Select {
            sides,
            colors: Vec::new(),
            layers,
        }
    }
}

/// What to write to a selected part: the overprint flag of its side, the `OPM` of the operation and
/// the colour of the side (`design.md` §4, §6a). With the `f32` in [`NewColor`], without `Eq`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Change {
    #[serde(default)]
    pub overprint: Option<bool>,
    /// `OPM`: 0 or 1.
    #[serde(default)]
    pub mode: Option<u8>,
    /// The new colour of the side (P2): for `Image` and `Shading`, `parts.invalid`.
    #[serde(default)]
    pub color: Option<NewColor>,
}

/// The new colour of the side of a part (`design.md` §6a).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum NewColor {
    /// `v g` (`G`).
    Gray(f32),
    /// `c m y k k` (`K`).
    Cmyk([f32; 4]),
    /// `0 0 0 k' k`, k' = 1 − gray (§10.4.2.3): only for a part in DeviceGray.
    CmykFromGray,
    /// `/pdfeN cs t scn` (`CS`, `SCN`): a Separation space with the name `name`.
    Separation {
        name: String,
        definition: Definition,
        tint: Tint,
    },
}

/// The definition of the Separation space of the new colour (`design.md` §6a, T17, T19).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Definition {
    /// The first definition of the name, parsed by the interpreter in the pass of the plan.
    Existing,
    /// `[/Separation /name /DeviceCMYK <<a type 2 function: C0 is zeros, C1 is alternate>>]`.
    New { alternate: [f32; 4] },
}

/// The tint of the new Separation colour.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Tint {
    /// The tint `t`.
    Value(f32),
    /// The tint of a part: only for a Separation and a DeviceN with one name (T13).
    Same,
}

/// A rule: the selection and the edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub select: Select,
    pub change: Change,
}

fn invalid(index: usize, text: impl std::fmt::Display) -> Error {
    Error::new("parts.invalid", format!("rule {}: {text}", index + 1))
}

/// The check of the rules without a document (`design.md` §4): an error is `parts.invalid`.
pub fn check(rules: &[Rule]) -> Result<(), Error> {
    if rules.len() > MAX_RULES {
        return Err(Error::new(
            "parts.invalid",
            format!("{} rules: more than {MAX_RULES}", rules.len()),
        ));
    }
    for (index, rule) in rules.iter().enumerate() {
        if rule.select.sides.is_empty() {
            return Err(invalid(index, "no sides"));
        }
        let change = &rule.change;
        if change.overprint.is_none() && change.mode.is_none() && change.color.is_none() {
            return Err(invalid(index, "edit without fields"));
        }
        if let Some(mode) = change.mode
            && mode > 1
        {
            return Err(invalid(index, format!("OPM {mode} is neither 0 nor 1")));
        }
        if let Some(color) = &change.color {
            check_color(index, color)?;
            let sides = &rule.select.sides;
            if sides.contains(&Side::Shading) {
                return Err(invalid(
                    index,
                    "colour on the Shading side: shadings are not edited",
                ));
            }
            // An image has its colour at every sample: a flat target would fill it with one colour
            // (T20).
            let per_sample = matches!(
                color,
                NewColor::CmykFromGray
                    | NewColor::Separation {
                        tint: Tint::Same,
                        ..
                    }
            );
            if sides.contains(&Side::Image) && !per_sample {
                return Err(invalid(
                    index,
                    "colour on the Image side: only CmykFromGray and tint Same (T20)",
                ));
            }
        }
        for test in &rule.select.colors {
            check_test(index, test)?;
        }
    }
    // Two `New` of one name with different alternates (T17).
    let mut news: std::collections::BTreeMap<&str, [u32; 4]> = std::collections::BTreeMap::new();
    for (index, rule) in rules.iter().enumerate() {
        if let Some(NewColor::Separation {
            name,
            definition: Definition::New { alternate },
            ..
        }) = &rule.change.color
        {
            let bits = alternate.map(|v| plus_zero(v).to_bits());
            if *news.entry(name).or_insert(bits) != bits {
                return Err(invalid(
                    index,
                    format!("two New definitions of the ink {name:?} with different alternates"),
                ));
            }
        }
    }
    Ok(())
}

/// −0 → +0.
pub(crate) fn plus_zero(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

fn check_unit(index: usize, what: &str, v: f32) -> Result<(), Error> {
    if v.is_nan() || !(0.0..=1.0).contains(&v) {
        return Err(invalid(
            index,
            format!("{what} {v} is not a number in [0, 1]"),
        ));
    }
    Ok(())
}

fn check_name(index: usize, name: &str) -> Result<(), Error> {
    if name.is_empty() {
        return Err(invalid(index, "empty ink name"));
    }
    if name.as_bytes().contains(&0) {
        return Err(invalid(index, "ink name with a 0 byte"));
    }
    if name.len() > MAX_NAME {
        return Err(invalid(
            index,
            format!("ink name longer than {MAX_NAME} bytes"),
        ));
    }
    Ok(())
}

fn check_color(index: usize, color: &NewColor) -> Result<(), Error> {
    match color {
        NewColor::Gray(v) => check_unit(index, "grey", *v),
        NewColor::Cmyk(values) => values
            .iter()
            .try_for_each(|v| check_unit(index, "CMYK component", *v)),
        NewColor::CmykFromGray => Ok(()),
        NewColor::Separation {
            name,
            definition,
            tint,
        } => {
            check_name(index, name)?;
            if let Definition::New { alternate } = definition {
                for v in alternate {
                    check_unit(index, "alternate component", *v)?;
                }
            }
            match tint {
                Tint::Value(v) => check_unit(index, "tint", *v),
                Tint::Same => Ok(()),
            }
        }
    }
}

/// Rules with −0 → +0 in the numbers of the new colour (`design.md` §4).
fn normalized(rules: &[Rule]) -> Vec<Rule> {
    let mut rules = rules.to_vec();
    for rule in &mut rules {
        match &mut rule.change.color {
            Some(NewColor::Gray(v)) => *v = plus_zero(*v),
            Some(NewColor::Cmyk(values)) => values.iter_mut().for_each(|v| *v = plus_zero(*v)),
            Some(NewColor::Separation {
                definition, tint, ..
            }) => {
                if let Definition::New { alternate } = definition {
                    alternate.iter_mut().for_each(|v| *v = plus_zero(*v));
                }
                if let Tint::Value(v) = tint {
                    *v = plus_zero(*v);
                }
            }
            _ => {}
        }
    }
    rules
}

fn check_range(index: usize, family: Family, [lo, hi]: [f32; 2]) -> Result<(), Error> {
    if lo.is_nan() || hi.is_nan() {
        return Err(invalid(index, "interval with NaN"));
    }
    if lo > hi {
        return Err(invalid(
            index,
            format!("interval [{lo}, {hi}]: the start is greater than the end"),
        ));
    }
    if family.unit_range() && (lo < 0.0 || hi > 1.0) {
        return Err(invalid(
            index,
            format!("interval [{lo}, {hi}] outside [0, 1] for {family:?}"),
        ));
    }
    Ok(())
}

fn check_test(index: usize, test: &ColorTest) -> Result<(), Error> {
    match test {
        ColorTest::Family(_) => Ok(()),
        ColorTest::Components { family, ranges } => {
            for range in ranges {
                check_range(index, *family, *range)?;
            }
            match family.components() {
                Some(n) if n != ranges.len() => Err(invalid(
                    index,
                    format!("{} intervals for {family:?}, {n} components", ranges.len()),
                )),
                _ => Ok(()),
            }
        }
        ColorTest::Colorant { name, range, .. } => {
            check_name(index, name)?;
            match range {
                Some(range) => check_range(index, Family::Separation, *range),
                None => Ok(()),
            }
        }
    }
}

/// The plan of the parts edit: the document does not change (`design.md` §4). It holds a `Rewrite`,
/// not a `Prepared`: `apply` prepares and writes the streams in its own transaction.
#[derive(Debug)]
pub struct PartsPlan {
    report: Report,
    warnings: Vec<Warning>,
    written: write::Written,
}

impl PartsPlan {
    /// The numbers by rules and parts.
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// The warnings (`parts.no_match`).
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// There are no edits: `apply` writes nothing.
    pub fn is_empty(&self) -> bool {
        self.written.edits == 0
    }
}

/// The plan: the check of the rules, the pass over the parts, the target values and the refusals,
/// the writing into the `Rewrite` (`design.md` §5–§7). A refusal is an error of the whole plan.
pub fn plan(doc: &Document, rules: &[Rule], limits: &Limits) -> Result<PartsPlan, Error> {
    check(rules)?;
    let rules = normalized(rules);
    let collected = pass::Pass::new(doc, &rules, limits.edit_memory).run()?;
    // The count of `decide` and `write` — with `held` of the end of the pass (brief S1-76 P2).
    let mut meter = meter::Meter::new(collected.held, limits.edit_memory);
    meter.stage("decision");
    let decided = decide::decide(doc, &rules, collected, &mut meter)?;
    meter.stage("write");
    let written = write::write(
        doc,
        &decided.edits,
        &decided.images,
        &decided.defs,
        &mut meter,
        &mut || {},
    )?;
    let mut report = decided.report;
    report.new_states = written.states.len();
    report.new_spaces = written.new_spaces;
    Ok(PartsPlan {
        report,
        warnings: decided.warnings,
        written,
    })
}

/// Result of the measurement of T17 and T19 ([`definitions_probe`]): only numbers.
#[doc(hidden)]
#[derive(Clone, Debug, Default, Serialize)]
pub struct DefsProbe {
    /// Separation names that `walk` sees.
    pub names: usize,
    /// Names whose definition is parsed in the pass (`Existing` will take it).
    pub parsed_names: usize,
    /// T19: the first definition of a name by `walk` is not the first parsed one (another value or
    /// not parsed), although a parsed one exists.
    pub t19: usize,
    /// T17: the name is in `walk`, none of its definitions is parsed in the pass.
    pub t17_unparsed: usize,
    /// T17: the name is parsed, but `walk` has its definition with another value, which is not
    /// among the parsed ones (`New` will not notice it).
    pub t17_other: usize,
}

/// Measurement of T17 and T19 (brief P2, Check 5), not API: the Separation definitions that
/// [`crate::walk::walk`] sees, against those parsed in the pass of the plan of the rules `rules`
/// (equality — by value, `design.md` §6a). The document does not change.
#[doc(hidden)]
pub fn definitions_probe(
    doc: &Document,
    rules: &[Rule],
    limits: &Limits,
) -> Result<DefsProbe, Error> {
    check(rules)?;
    let rules = normalized(rules);
    let mut collected = pass::Pass::new(doc, &rules, limits.edit_memory).run()?;
    let walked = crate::walk::walk(doc, &mut crate::plan::Budget::default())?;
    // Name → definitions by `walk`: the order of the walk and the number of the equal parsed one.
    type Seen = Vec<((u32, usize), Option<u32>)>;
    let mut by_name: std::collections::BTreeMap<Vec<u8>, Seen> = std::collections::BTreeMap::new();
    for container in &walked.containers {
        if !matches!(container.role, crate::walk::Role::Separation) {
            continue;
        }
        let (Some(name), Some(def)) = (container.names.first(), container.definition.as_ref())
        else {
            continue;
        };
        let id = collected.colors.defs.parsed(doc, name, &def.0, &def.1)?;
        by_name
            .entry(name.clone())
            .or_default()
            .push((container.order, id));
    }
    let defs = &collected.colors.defs;
    let mut probe = DefsProbe {
        names: by_name.len(),
        parsed_names: defs.first.len(),
        ..DefsProbe::default()
    };
    for (name, list) in &by_name {
        let first = defs.first.get(name).copied();
        let walk_first = list
            .iter()
            .min_by_key(|(order, _)| *order)
            .and_then(|(_, id)| *id);
        if first.is_some() && walk_first != first {
            probe.t19 += 1;
        }
        if !defs.input.contains_key(name) {
            probe.t17_unparsed += 1;
        } else if list.iter().any(|(_, id)| id.is_none()) {
            probe.t17_other += 1;
        }
    }
    Ok(probe)
}

/// Result of the measurement of the plan memory ([`memory_probe`], S1-76): the estimates of the
/// pass, bytes.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct MemProbe {
    /// Peak of the memory estimate of the pass.
    pub pass_peak: usize,
    /// Memory estimate of the pass at its end.
    pub pass_end: usize,
    /// Charged under 'streams of places'.
    pub own_held: usize,
    /// Peak of the estimate in `decide` (from the `held` of the end of the pass).
    pub decide_peak: usize,
    /// Peak of the estimate in `write`.
    pub write_peak: usize,
    /// Charged through the canon of definitions in the pass (`Collected::defs_held`).
    pub defs_held: usize,
    /// Released from the estimate on exit from `decide`: the total of the pass without `defs_held`.
    pub released: usize,
}

/// Measurement of the plan memory (brief S1-76 P1, P2, T1), not API: the pass, `decide`, `write` —
/// as [`plan`]; `between` — after the pass, after `decide` and in `write` before and after the call
/// of `taken_names`. The document does not change.
#[doc(hidden)]
pub fn memory_probe(
    doc: &Document,
    rules: &[Rule],
    limits: &Limits,
    between: &mut dyn FnMut(),
) -> Result<MemProbe, Error> {
    check(rules)?;
    let rules = normalized(rules);
    let collected = pass::Pass::new(doc, &rules, limits.edit_memory).run()?;
    let mut probe = MemProbe {
        pass_peak: collected.peak,
        pass_end: collected.held,
        own_held: collected.own_held,
        defs_held: collected.defs_held,
        ..MemProbe::default()
    };
    between();
    let mut meter = meter::Meter::new(collected.held, limits.edit_memory);
    meter.stage("decision");
    let decided = decide::decide(doc, &rules, collected, &mut meter)?;
    probe.decide_peak = meter.peak;
    probe.released = meter.released;
    between();
    meter.stage("write");
    let written = write::write(
        doc,
        &decided.edits,
        &decided.images,
        &decided.defs,
        &mut meter,
        between,
    )?;
    probe.write_peak = meter.peak;
    drop(written);
    Ok(probe)
}

/// The edit by the plan in one `edit_pages` transaction; `/LastModified` is as for the ticket (the
/// pages and forms of the rewritten streams) and for the pages and forms that draw the edited image
/// (themselves or through a nested form); `/ModDate` is set with any of them.
pub fn apply(
    doc: &mut Document,
    plan: &PartsPlan,
    options: &EditOptions,
) -> Result<Applied, Error> {
    write::apply(doc, &plan.written, &plan.warnings, options, true)
}

/// As [`apply`], but without `/LastModified`: the pages and forms of the rewritten streams and the
/// pages and forms that draw the edited image are in [`Applied::touched`].
pub fn apply_untouched(
    doc: &mut Document,
    plan: &PartsPlan,
    options: &EditOptions,
) -> Result<Applied, Error> {
    write::apply(doc, &plan.written, &plan.warnings, options, false)
}
