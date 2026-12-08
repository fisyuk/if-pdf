//! Census of the S1-52 corpus, step 0 of part P1a (brief, 'Steps', 0): a line per page.
//!
//! `cargo run -p ifpdf-transform --example transform_census -- <list>` — a list of lines
//! `label\tpath` (censuses of S1-49, `corpus-private/s149/{pub,web,prod}.tsv`); a run with a
//! timeout and in parallel — `docs/tasks/S1-52/method/s152_census_run.py`, the summary —
//! `s152_census_agg.py`.
//!
//! The pass is `Interpreter::run` with printing annotations (all calls, repeats are not
//! skipped); places in soft mask groups are not counted (T6). The colour space is what
//! the interpreter holds in its state after the `/Default*` substitution (§8.6.5.6).
//!
//! TSV columns: label, page (from 1), then `key=value`:
//! - kinds of P1a (the number of paintings outside masks): `rgb` (DeviceRGB), `icc1`, `icc3`,
//!   `icc4` (ICCBased with a profile ≠ P), `iccp` (ICCBased = P, T3), `lab`, `cal` (CalGray,
//!   CalRGB); `rgbop` — executed `rg`/`RG`, `rgbcs` — `/DeviceRGB cs`/`CS` as the operand;
//!   `default` — a scope with a `/Default*` that replaced a Device colour
//!   (`Outcome::default_applied`);
//! - kinds of the next parts (item 10 of the brief): `indexed`, `patbase`, `sep`, `devn`, `nchan`
//!   (with a convertible base or alternate), `groupcs` (a group with `/CS` ≠ the target outside
//!   masks), `image` (an image in a convertible space), `shading` (`sh` and a type 2 pattern);
//!   `opm` — a painting in a convertible space or ICC = P under an effective overprint flag and
//!   `OPM 1` (candidate of item 7: a zero after conversion is not counted by the census — an upper
//!   bound);
//! - refusal signs of P1a: `mask` — a stream with a convertible colour, executed in a mask too
//!   (item 6), `maskres` — a resource dictionary in which a space is looked up both in a mask and
//!   outside it (upper bound of item 6); `context` — a colour-setting place (span) that sees,
//!   across all calls of the document, different intents or different Device colour sources (item
//!   3, an upper bound: the census does not compare identical written bytes); `ubpc` — an
//!   `ExtGState` with the key `/UseBlackPtComp` in the painting resources (item 5); `needapp` —
//!   `/NeedAppearances true` (item 9, for the whole document);
//! - streams without calls (item 3; roots and traversal — as `run.rs` and `lexical.rs`): `unp` —
//!   kinds of non-printing annotations, `down` — `/D`, `roll` — `/R`, `as` — unselected states of
//!   `/N`, `unused` — forms of the page resources and (along the chain) of the forms entered,
//!   themselves not entered; for each `…rgb` — those of them with a convertible colour of the P1a
//!   kinds (DeviceRGB, ICCBased, Lab, Cal — by an operator or by a resource name) in the stream
//!   itself, the forms it calls and the forms of its resources not entered (lexically); `uncnext` —
//!   roots with the kinds of the next parts in the same places (an image and `sh` in a convertible
//!   space, Indexed, Pattern, Separation, DeviceN with a convertible base, a pattern, a Type 3
//!   font: the lexical path refuses them);
//! - details of the P1b kinds (brief P1b, step 0; the number of paintings): `idx.<base>`,
//!   `pat.<base>`, `sep.<alternate>`, `devn.<alternate>`, `nchan.<alternate>` — and with a
//!   non-convertible base or alternate (`dgray`, `dcmyk` — Device without the stream's `/Default*`,
//!   `dgrayd`, `dcmykd`, `rgbd` — with it, `rgb`, `icc1`, `icc3`, `icc4`, `iccp` (= P), `icclab`
//!   (ICCBased with a Lab profile), `lab`, `cal`, `idx`, `sep`, `devn`, `pat`, `other`); `idxhi` —
//!   the greatest hival + 1, `idxshort` — a table shorter than (hival + 1)·m; `fn0`, `fn2`, `fn3`,
//!   `fn4`, `fnx` — the function type of the alternate; `nmax` — the greatest n of DeviceN; `nsamp`
//!   — n from 7 to 20 (`transform.sampled`), `nbig` — n > 20; `proc.<kind>` — `/Process
//!   /ColorSpace` of DeviceN (the kind as for the alternate); `colorants` — `/Colorants` entries
//!   with a convertible alternate, `col.<alternate>` — by kinds; refusal signs of P1b item 4:
//!   `alab` — a convertible alternate or a `/Colorants` entry with a Lab profile, `procbad` —
//!   `/Process` neither DeviceCMYK nor P; `opm1b` — a pattern with a convertible base under an
//!   effective overprint flag and `OPM 1` (an upper bound, brief P1b, 'Overprint'); `image1b`,
//!   `shading1b` — an image and a shading in a P1b space with a conversion (item 7); `mask`,
//!   `maskres`, `context` count the P1b kinds too;
//! - document: `oi` — an output intent with a profile ≠ P (a number), `pdfx`, `pdfa` — claims
//!   (`/GTS_PDFXVersion`; XMP — by the URIs of the namespaces, T10); page annotations — `da`, `mk`,
//!   `c`, `ic` (entries `/DA`, `/MK`, `/C`, `/IC`);
//! - `error` — an open or run refusal (the code).
//!
//! Model (S1-72 P1, brief item 12): `transform_census [--model cmyk|gray|rgb] [--p <profile>]
//! <list>`; `cmyk` by default (the output is as before, byte for byte), P is the built-in CMYK, for
//! `gray` it is `sGrey-v4.icc`, for `rgb` `sRGB.icc` (`crates/ifpdf-color/profiles/`). Kinds are by
//! model (their own, not from the crate; S1-72 `design.md`, R2): for `gray` and `rgb` also `cmyk`
//! (DeviceCMYK), `calcmyk` (CalCMYK), `cmykop` (`k`/`K`), `cmykcs` (`/DeviceCMYK cs`); for `rgb`
//! DeviceRGB, `rg` and `/DeviceRGB cs` are not counted; `iccp` — ICCBased with the model's N and
//! profile P; DeviceGray outside `/Default*` is converted by no model. `opm` for `gray` and `rgb`
//! is a painting under an effective overprint flag at any `OPM` ('overprint', brief item 12: such
//! pages are without a gate). Streams without calls (`…rgb`) — what is convertible by the model.
//!
//! Columns of P1v (brief P1v, step 0v; a group is the `/Group` of a page, a form, an annotation
//! appearance outside masks; a space is `/CS`, without it `/ColorSpace`):
//! - `grp.<place>.<space>` — entries into groups with a space: the place `page`, `formi` (a form
//!   with `/I true`), `formn` (without it), `lex` (a stream without calls, by the stream); the
//!   space `dgray`, `drgb`, `dcmyk` (Device; with the suffix `d` — under the `/Default*` of its own
//!   family in the resources of the group's content, for a form without its own — the caller's),
//!   `icc1`, `icc3`, `icc4` (≠ P), `icc1p`, `icc3p`, `icc4p` (the model's N and profile P), `cal`,
//!   `lab`, `other`; `grpcsonly` — a space only from `/ColorSpace`; the effective group is the
//!   page's (at any `/I`) and an isolated form's (item 1);
//! - refusal signs of P1v: `grpcie` — a conversion (a painting, an image, a shading) whose nearest
//!   effective group is CIE with the model's N (Device groups do not interrupt) ≠ P (T6 (a),
//!   `Keep`); `grpdef` — an effective group with a Device space under the `/Default*` of its family
//!   or a group ≠ the name of the model's Device under the model's `/Default*` (an upper bound: the
//!   convertibility of `/Default*` is not checked); `grpmask` — a group dictionary or a form stream
//!   that `Replace` edits, reachable from a soft mask; `grpopm` — DeviceCMYK under the flag and
//!   `OPM 1` in the nearest effective group that `Replace` makes DeviceCMYK (only `cmyk`); `grpdev`
//!   — a painting in the model's Device space under the nearest CIE group of the model ≠ P;
//!   `keepshared` — streams with a conversion outside the `KeepContent` scope (a group ≠ the target
//!   and everything inside) and resource dictionaries with a convertible space outside it, executed
//!   in it too; `keepinh` — a painting in the scope with a convertible colour set before entering
//!   it (T6 (g)); `maskinh` — the same in a soft mask (`QUEUE.md` 2026-12-05);
//! - overprint (`cmyk`): `opm.path`, `opm.text`, `opm.do`, `opm.bi` — `opm` by kinds (a stencil is
//!   `Do` or `BI`); `opmicc` — ICCBased = P under the flag and `OPM 1`; `opmidx` — Indexed with a
//!   convertible base likewise (an upper bound: the zero of an element is not checked); `opmsc` —
//!   colour-setting places under the `Visible` rule where editing the setting is impossible (after
//!   it, before the channel's space is set — `sc`/`scn` of the channel, a form or a Type 3 glyph;
//!   or the same setting also paints outside the rule); `opmlex` — a stream without calls with a
//!   convertible colour and a `gs` with `/OPM 1` (lexically); `grpmaskgwg` — groups in soft masks
//!   with `/CS` ≠ DeviceCMYK (for the `/G` of a Luminosity mask — and ≠ DeviceGray; GWG 2015
//!   §4.25).
//!
//! Spot colourants through the API (brief P1g, step 2a): `--inks <patterns>` (separated by commas;
//! `all` — `Convert { inks: ["*"] }`). For pages with spot colourants (`sep`, `devn`, `nchan`) — a
//! page document (other pages removed, as in the stand), the plan `ifpdf_inks::plan_to` with the
//! rule 'ICC in the file = P' (`ifpdf_transform::same_profile`, the census's P) and `run` with the
//! stand's plan (`cmyk`, `Keep`) and `inks`, without rendering:
//! - `inkdef.<output>` — replaced `/ColorSpace` entries by the kind of output (`cmyk`, `procn`,
//!   `gray`, `alt` — the alternate as is), `inkimg.<output>`, `inksh.<output>` — images and
//!   shadings; `inkcol` — replaced DeviceN with a non-empty `/Colorants` (an upper bound of the P1b
//!   entries); `inkplanerr=<code>` — a plan refusal;
//! - `inkrun=ok` or `inkrun=<code>`; on refusal `inkref.<kind>=1` — the kinds from the refusal text
//!   (without the prefix 'not supported yet: ', separated by `; `, blanks become `_`).
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::ExitCode;
use std::sync::OnceLock;

use ifpdf_content::edit::{OpTarget, each_operator, resolve, resolve_dict};
use ifpdf_content::{
    Color, ColorSpace, Flow, GState, Interpreter, Lookup, Operator, Options, Paint, PaintKind,
    Scope, Sink, Src,
};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Category, Dict, Document, Limits, ObjId, Object, Page};

/// Limit of unpacking a profile and the XMP of the census.
const DECODE: usize = 64 << 20;

/// Census model (S1-72 P1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Model {
    Cmyk,
    Gray,
    Rgb,
}

impl Model {
    fn parse(text: &str) -> Option<Model> {
        match text {
            "cmyk" => Some(Model::Cmyk),
            "gray" => Some(Model::Gray),
            "rgb" => Some(Model::Rgb),
            _ => None,
        }
    }

    /// Number of components of the model's Device space.
    fn components(self) -> u8 {
        match self {
            Model::Cmyk => 4,
            Model::Gray => 1,
            Model::Rgb => 3,
        }
    }

    /// Default P: the built-in CMYK, `sGrey-v4`, `sRGB`.
    pub(crate) fn default_p(self) -> &'static [u8] {
        match self {
            Model::Cmyk => ifpdf_color::builtin_cmyk_profile(),
            Model::Gray => include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc"),
            Model::Rgb => include_bytes!("../../ifpdf-color/profiles/sRGB.icc"),
        }
    }
}

/// Model and P of the run.
pub(crate) struct Target {
    pub(crate) model: Model,
    pub(crate) p: Vec<u8>,
}

static TARGET: OnceLock<Target> = OnceLock::new();

/// Patterns of `--inks` (brief P1g, step 2a); `None` — no key.
static INKS: OnceLock<Option<Vec<String>>> = OnceLock::new();

/// `--run` (brief P1d–P3, step 0.2): the stand's `run` on each page document.
static RUN: OnceLock<bool> = OnceLock::new();

/// Patterns of `--inks`: `all` — `["*"]`, otherwise separated by commas.
pub(crate) fn inks() -> Option<&'static [String]> {
    INKS.get_or_init(|| None).as_deref()
}

/// Set the model and P before the first census; a repeat has no effect.
pub(crate) fn set_target(model: Model, p: Option<Vec<u8>>) {
    let p = p.unwrap_or_else(|| model.default_p().to_vec());
    let _ = TARGET.set(Target { model, p });
}

pub(crate) fn target() -> &'static Target {
    TARGET.get_or_init(|| Target {
        model: Model::Cmyk,
        p: Model::Cmyk.default_p().to_vec(),
    })
}

/// The keys `--model <model>` and `--p <profile>` and the list path; `Err` — the refusal text.
pub(crate) fn args() -> Result<(Model, Option<Vec<u8>>, String), String> {
    let mut model = Model::Cmyk;
    let mut p = None;
    let mut list = None;
    let mut inks = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model" => {
                let value = args.next().unwrap_or_default();
                model = Model::parse(&value).ok_or(format!("--model {value}"))?;
            }
            "--p" => {
                let path = args.next().unwrap_or_default();
                p = Some(std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?);
            }
            "--inks" => {
                let value = args.next().unwrap_or_default();
                let patterns: Vec<String> = match value.as_str() {
                    "all" => vec!["*".to_string()],
                    _ => value.split(',').map(str::to_string).collect(),
                };
                if patterns.iter().any(String::is_empty) {
                    return Err(format!("--inks {value}"));
                }
                inks = Some(patterns);
            }
            "--run" => {
                let _ = RUN.set(true);
            }
            // A stand key (`transform_stand`, P1v): the census does not read its value.
            "--blend" => {
                args.next();
            }
            _ if list.is_none() => list = Some(arg),
            _ => return Err(format!("extra argument {arg}")),
        }
    }
    let _ = INKS.set(inks);
    Ok((model, p, list.ok_or("no list")?))
}

fn main() -> ExitCode {
    let (model, p, list) = match args() {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!(
                "transform_census [--model cmyk|gray|rgb] [--p <profile>] [--inks <patterns>] <list label\\tpath>: {e}"
            );
            return ExitCode::from(2);
        }
    };
    set_target(model, p);
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("{list}: {e}");
            return ExitCode::from(2);
        }
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in text.lines() {
        let Some((label, path)) = line.split_once('\t') else {
            continue;
        };
        for row in file(label, path) {
            let _ = writeln!(out, "{row}");
        }
    }
    ExitCode::SUCCESS
}

/// Unpacked bytes of the stream of object `id`.
fn decoded(doc: &Document, id: ObjId) -> Option<Vec<u8>> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(DECODE);
    doc.decode(stream, DECODE, &mut work, |chunk| {
        bytes.extend_from_slice(chunk)
    })
    .ok()?;
    Some(bytes)
}

/// Document data: columns for all pages.
struct DocFacts {
    oi: usize,
    pdfx: bool,
    pdfa: bool,
    needapp: bool,
}

fn doc_facts(doc: &Document) -> DocFacts {
    let p = ifpdf_color::builtin_cmyk_profile();
    let mut oi = 0;
    if let Ok(read) = doc.output_intents() {
        for intent in &read.value {
            let same = intent
                .profile
                .and_then(|id| decoded(doc, id))
                .is_some_and(|bytes| bytes == p);
            if intent.profile.is_some() && !same {
                oi += 1;
            }
        }
    }
    let catalog = doc.catalog();
    let xmp = catalog
        .get(b"Metadata")
        .and_then(Object::as_ref_id)
        .and_then(|id| decoded(doc, id))
        .unwrap_or_default();
    let has = |needle: &[u8]| xmp.windows(needle.len()).any(|w| w == needle);
    let pdfx = doc
        .info()
        .is_some_and(|info| info.get(b"GTS_PDFXVersion").is_some())
        || has(b"http://www.npes.org/pdfx/ns/id/");
    let pdfa = has(b"http://www.aiim.org/pdfa/ns/id/");
    let needapp = catalog
        .get(b"AcroForm")
        .and_then(|form| resolve_dict(doc, form).ok().flatten())
        .and_then(|form| form.get(b"NeedAppearances").cloned())
        .and_then(|value| resolve(doc, &value).ok().flatten())
        .is_some_and(|value| value == Object::Bool(true));
    DocFacts {
        oi,
        pdfx,
        pdfa,
        needapp,
    }
}

/// Page lines of one file.
fn file(label: &str, path: &str) -> Vec<String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return vec![format!("{label}\t0\terror=io")],
    };
    let bytes = Bytes::from(bytes);
    let doc = match Document::open(bytes.clone(), &Limits::default()) {
        Ok(doc) => doc,
        Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
    };
    let mut rows = rows(label, &doc);
    inks_columns(&doc, &mut rows);
    if let Some(patterns) = inks() {
        inks_api_columns(&bytes, doc.page_count(), patterns, &mut rows);
    }
    if RUN.get().copied().unwrap_or(false) {
        run_columns(&bytes, doc.page_count(), &mut rows);
    }
    rows
}

/// Refusals of the stand's `run` (`cmyk`, `Keep`, `Flate`, without `inks`) by page documents (brief
/// P1d–P3, step 0.2): `run=ok` or `run=<code>`, on refusal `ref.<kind>=1` — the kinds from the
/// text.
fn run_columns(bytes: &Bytes, count: usize, rows: &mut [String]) {
    let mut plan = inks_plan(&ifpdf_inks::Convert::default());
    plan.inks = None;
    for row in rows.iter_mut().filter(|row| !row.contains("\terror=")) {
        let Some(number) = row.split('\t').nth(1).and_then(|n| n.parse::<usize>().ok()) else {
            continue;
        };
        let doc = Document::open(bytes.clone(), &Limits::default()).and_then(|mut doc| {
            let others: Vec<usize> = (1..=count).filter(|n| *n != number).collect();
            doc.remove_pages(&others).map(|_| doc)
        });
        let mut doc = match doc {
            Ok(doc) => doc,
            Err(e) => {
                row.push_str(&format!("\trun=open.{}", e.kind.code()));
                continue;
            }
        };
        match ifpdf_transform::run(&mut doc, &plan, &ifpdf_transform::Limits::default()) {
            Ok(_) => row.push_str("\trun=ok"),
            Err(e) => {
                row.push_str(&format!("\trun={}", e.code));
                let text = e
                    .message
                    .strip_prefix("not supported yet: ")
                    .unwrap_or(&e.message);
                let kinds: BTreeSet<String> = text
                    .split("; ")
                    .map(|kind| kind.split_whitespace().collect::<Vec<_>>().join("_"))
                    .collect();
                for kind in kinds {
                    row.push_str(&format!("\tref.{kind}=1"));
                }
            }
        }
    }
}

/// A line of a page with spot colourants (`sep`, `devn`, `nchan`).
fn has_spots(row: &str) -> bool {
    row.split('\t').skip(2).any(|field| {
        ["sep.", "devn.", "nchan."]
            .iter()
            .any(|prefix| field.starts_with(prefix))
    })
}

/// Plan of the stand's `run` (`cmyk`, `Keep`, the census's P) with `inks`.
fn inks_plan(convert: &ifpdf_inks::Convert) -> ifpdf_transform::Plan {
    use std::sync::Arc;
    let sources = ifpdf_transform::Sources::new(
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
        Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
        Arc::from(ifpdf_color::builtin_cmyk_profile()),
    );
    let mut target = ifpdf_transform::ColorTarget::new(Arc::from(&target().p[..]), sources);
    target.output_intent = Some(ifpdf_transform::OutputIntentRule::Keep);
    target.blend = Some(ifpdf_transform::Blend::Keep);
    target.image_encode = Some(ifpdf_transform::ImageEncode::Flate);
    let mut plan = ifpdf_transform::Plan::default();
    plan.colors = Some(target);
    plan.inks = Some(convert.clone());
    plan
}

/// Columns of spot colourants through the API (step 2a) for the lines of pages with spot
/// colourants.
fn inks_api_columns(bytes: &Bytes, count: usize, patterns: &[String], rows: &mut [String]) {
    let convert = ifpdf_inks::Convert {
        inks: patterns.to_vec(),
        ..Default::default()
    };
    let plan = inks_plan(&convert);
    for row in rows.iter_mut().filter(|row| has_spots(row)) {
        let Some(number) = row.split('\t').nth(1).and_then(|n| n.parse::<usize>().ok()) else {
            continue;
        };
        let fields = inks_page(bytes, count, number, &convert, &plan);
        for field in fields {
            row.push('\t');
            row.push_str(&field);
        }
    }
}

/// Columns of the page `number`: the plan and `run` on a page document.
fn inks_page(
    bytes: &Bytes,
    count: usize,
    number: usize,
    convert: &ifpdf_inks::Convert,
    plan: &ifpdf_transform::Plan,
) -> Vec<String> {
    let open = || -> Result<Document, String> {
        let mut doc = Document::open(bytes.clone(), &Limits::default())
            .map_err(|e| e.kind.code().to_string())?;
        let others: Vec<usize> = (1..=count).filter(|n| *n != number).collect();
        doc.remove_pages(&others)
            .map_err(|e| e.kind.code().to_string())?;
        Ok(doc)
    };
    let mut doc = match open() {
        Ok(doc) => doc,
        Err(code) => return vec![format!("inkplanerr={code}")],
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let ticket = ifpdf_inks::Ticket {
        convert: Some(convert.clone()),
        ..Default::default()
    };
    let p = &target().p;
    let same = |profile: &[u8]| ifpdf_transform::same_profile(profile, p);
    match ifpdf_inks::plan_to(
        &doc,
        &ticket,
        &ifpdf_inks::Limits::default(),
        ifpdf_inks::Destination::Bytes(&same),
    ) {
        Ok(inks_plan) => {
            for replaced in inks_plan.replaced() {
                let out = match replaced.output {
                    Some(ifpdf_inks::Output::DeviceCmyk) => "cmyk",
                    Some(ifpdf_inks::Output::ProcessN) => "procn",
                    Some(ifpdf_inks::Output::DeviceGray) => "gray",
                    Some(ifpdf_inks::Output::Alternate) => "alt",
                    None => "matte",
                };
                let kind = match &replaced.place {
                    ifpdf_inks::Place::Entry { holder, path } => {
                        if colorants(&doc, *holder, path) {
                            *counts.entry("inkcol".to_string()).or_default() += 1;
                        }
                        "inkdef"
                    }
                    ifpdf_inks::Place::Image(_) => "inkimg",
                    ifpdf_inks::Place::Shading { .. } => "inksh",
                };
                *counts.entry(format!("{kind}.{out}")).or_default() += 1;
            }
        }
        Err(e) => {
            counts.insert(format!("inkplanerr={}", e.code), usize::MAX);
        }
    }
    let mut fields: Vec<String> = counts
        .into_iter()
        .map(|(key, n)| match n {
            usize::MAX => key,
            n => format!("{key}={n}"),
        })
        .collect();
    match ifpdf_transform::run(&mut doc, plan, &ifpdf_transform::Limits::default()) {
        Ok(_) => fields.push("inkrun=ok".to_string()),
        Err(e) => {
            fields.push(format!("inkrun={}", e.code));
            let text = e
                .message
                .strip_prefix("not supported yet: ")
                .unwrap_or(&e.message);
            let kinds: BTreeSet<String> = text
                .split("; ")
                .map(|kind| kind.split_whitespace().collect::<Vec<_>>().join("_"))
                .collect();
            fields.extend(kinds.into_iter().map(|kind| format!("inkref.{kind}=1")));
        }
    }
    fields
}

/// A value of an `ifpdf-inks` entry (holder and path) — DeviceN with a non-empty `/Colorants`.
fn colorants(doc: &Document, holder: ObjId, path: &[ifpdf_inks::walk::Step]) -> bool {
    let mut at = doc.value(holder).ok().flatten();
    for step in path {
        at = at.and_then(|v| match step {
            ifpdf_inks::walk::Step::Key(name) => v.key(name.as_bytes()),
            ifpdf_inks::walk::Step::Index(index) => v.item(*index),
        });
    }
    let Some(value) = at.and_then(|v| v.object().cloned()) else {
        return false;
    };
    let Ok(Some(Object::Array(items))) = resolve(doc, &value) else {
        return false;
    };
    if items.first().and_then(Object::as_name) != Some(&b"DeviceN"[..]) {
        return false;
    }
    let Some(Ok(Some(Object::Dict(attributes)))) = items.get(4).map(|a| resolve(doc, a)) else {
        return false;
    };
    matches!(
        attributes.get(b"Colorants").map(|c| resolve(doc, c)),
        Some(Ok(Some(Object::Dict(c)))) if !c.is_empty()
    )
}

/// Columns of P1g (brief P1g, step 0a) of the first line of a document with spot colourants (a page
/// with `sep`, `devn` or `nchan`): the S1-43 overprint census (`ifpdf_inks::Plan::overprint_census`
/// at `Convert { inks: ["*"] }`, the render profile rule is for reference) — `inkop.none`,
/// `inkop.opm1`, `inkop.other`, `inkop.mixed`, `inkop.wrapped`, `inkop.sites`; a plan refusal —
/// `inkerr=<code>`.
fn inks_columns(doc: &Document, rows: &mut [String]) {
    let spots = |row: &String| {
        row.split('\t').skip(2).any(|field| {
            ["sep.", "devn.", "nchan."]
                .iter()
                .any(|prefix| field.starts_with(prefix))
        })
    };
    let Some(first) = rows.iter_mut().find(|row| spots(row)) else {
        return;
    };
    let ticket = ifpdf_inks::Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["*".to_string()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let limits = ifpdf_inks::Limits {
        overprint_census: true,
        ..Default::default()
    };
    match ifpdf_inks::plan_with(doc, &ticket, &limits) {
        Ok(plan) => {
            let c = plan.overprint_census().unwrap_or_default();
            for (key, n) in [
                ("none", c.none),
                ("opm1", c.opm1),
                ("other", c.other),
                ("mixed", c.mixed),
                ("wrapped", c.wrapped),
                ("sites", c.sites),
            ] {
                first.push_str(&format!("\tinkop.{key}={n}"));
            }
        }
        Err(e) => first.push_str(&format!("\tinkerr={}", e.code)),
    }
}

/// Census lines of an open document (the stand calls it on the conversion output: 'remained not
/// CMYK').
pub(crate) fn rows(label: &str, doc: &Document) -> Vec<String> {
    let options = Options {
        annotations: true,
        ..Options::default()
    };
    let interpreter = match Interpreter::new(doc, options) {
        Ok(read) => read.value,
        Err(e) => return vec![format!("{label}\t0\terror={}", e.kind.code())],
    };
    let facts = doc_facts(doc);
    let mut census = Census::new(doc);
    let mut pages: Vec<(usize, Result<Counts, String>)> = Vec::new();
    for number in 1..=doc.page_count() {
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            Some(Err(e)) => {
                pages.push((number, Err(e.kind.code().to_string())));
                continue;
            }
            None => continue,
        };
        let defaults = census.defaults_of(page.resources());
        census.start(number, defaults);
        let result = interpreter.run(&page, &mut census);
        let mut counts = std::mem::take(&mut census.counts);
        match result {
            Ok(outcome) => {
                counts.add("default", outcome.default_applied.len());
                uncalled(doc, &page, &census.entered, &mut counts);
                annotation_entries(&page, &mut counts);
                pages.push((number, Ok(counts)));
            }
            Err(e) => pages.push((number, Err(e.kind.code().to_string()))),
        }
    }
    let conflicted = census.conflicts();
    let (mask, maskres) = census.mask_pages();
    let [grpmask, keepshared, opmsc] = census.p1v_pages();
    let [imctx, shctx, formctx] = census.p2_contexts();
    pages
        .into_iter()
        .map(|(number, result)| {
            let mut fields = vec![label.to_string(), number.to_string()];
            match result {
                Ok(mut counts) => {
                    counts.add("context", conflicted.get(&number).copied().unwrap_or(0));
                    counts.add("mask", mask.get(&number).copied().unwrap_or(0));
                    counts.add("maskres", maskres.get(&number).copied().unwrap_or(0));
                    for (key, map) in [
                        ("grpmask", &grpmask),
                        ("keepshared", &keepshared),
                        ("opmsc", &opmsc),
                        ("imctx", &imctx),
                        ("shctx", &shctx),
                        ("formctx", &formctx),
                    ] {
                        let n = map.get(&number).copied().unwrap_or(0);
                        if n > 0 {
                            counts.add(key, n);
                        }
                    }
                    counts.add("oi", facts.oi);
                    counts.add("pdfx", usize::from(facts.pdfx));
                    counts.add("pdfa", usize::from(facts.pdfa));
                    counts.add("needapp", usize::from(facts.needapp));
                    fields.extend(counts.0.iter().map(|(k, v)| format!("{k}={v}")));
                }
                Err(code) => fields.push(format!("error={code}")),
            }
            fields.join("\t")
        })
        .collect()
}

/// Page counters by column name (the order is by name).
#[derive(Default)]
struct Counts(BTreeMap<String, usize>);

impl Counts {
    fn add(&mut self, key: &str, n: usize) {
        *self.0.entry(key.to_string()).or_insert(0) += n;
    }

    fn max(&mut self, key: &str, n: usize) {
        let slot = self.0.entry(key.to_string()).or_insert(0);
        *slot = (*slot).max(n);
    }
}

/// Kind of the pass scope.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    Plain,
    Mask,
    /// A `d1` glyph or a `PaintType 2` cell: the caller sets the colour.
    Uncolored,
}

/// Contexts of a place (intent, source) and the pages where the place was executed.
type Contexts = (BTreeSet<(Vec<u8>, String)>, BTreeSet<usize>);

/// Operator place: stream and offset.
type Place = (ObjId, u64);

/// The effective group of the level (item 1 of the brief of P1v).
#[derive(Clone, Copy)]
struct Grp {
    /// Name of the model's Device space: `Replace` does not touch it.
    device: bool,
    /// CIE with the model's N: `Some(profile P)`.
    cie: Option<bool>,
}

/// Pass level: the scope kind, the object and the P1v signs.
#[derive(Clone)]
struct Level {
    frame: Frame,
    group: Option<Grp>,
    /// `/Default*` of the level's content resources (Gray, RGB, CMYK).
    defaults: [bool; 3],
    /// Mark of entering a `KeepContent` scope (at it and the nested ones).
    region: Option<u64>,
    /// Mark of entering a soft mask.
    mask: Option<u64>,
    /// Colour-setting places (fill, stroke) since the last setting of the channel's space.
    open: [Vec<Place>; 2],
    saved: Vec<[Vec<Place>; 2]>,
}

struct Census<'d> {
    doc: &'d Document,
    page: usize,
    counts: Counts,
    frames: Vec<Level>,
    /// The mark is the number of the pass's operators; for a colour-setting place — the last
    /// execution.
    tick: u64,
    set_tick: BTreeMap<Place, u64>,
    /// `/Default*` of the page resources.
    page_defaults: [bool; 3],
    /// Page group: annotation appearances are drawn in its space.
    page_group: (Option<Grp>, Option<u64>),
    /// Setting places under the `Visible` rule, with painting outside the rule, with editing
    /// impossible.
    rule_places: BTreeMap<Place, BTreeSet<usize>>,
    plain_places: BTreeSet<Place>,
    bad_places: BTreeSet<Place>,
    /// What `Replace` edits (a form stream, an indirect group dictionary) and what is reachable
    /// from masks.
    edit_objs: BTreeMap<ObjId, BTreeSet<usize>>,
    mask_objs: BTreeSet<ObjId>,
    /// Streams and resources: in the `KeepContent` scope and with a conversion outside it.
    kc_objs: BTreeSet<ObjId>,
    out_objs: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Forms entered in the page pass.
    entered: BTreeSet<ObjId>,
    /// The ICCBased profile equals P — by the number of the profile object.
    same_p: BTreeMap<ObjId, bool>,
    /// The ICCBased profile is Lab, by the number of the profile object.
    lab: BTreeMap<ObjId, bool>,
    /// `/Default*` by the resource dictionary (or its holder).
    defaults: BTreeMap<ObjId, [bool; 3]>,
    /// `/UseBlackPtComp` in resources — by the resource dictionary object (or its holder).
    ubpc: BTreeMap<ObjId, bool>,
    /// Colour-setting place → contexts (intent, source) and pages.
    places: BTreeMap<(ObjId, u64), Contexts>,
    mask_streams: BTreeSet<ObjId>,
    free_streams: BTreeMap<ObjId, BTreeSet<usize>>,
    mask_res: BTreeSet<ObjId>,
    free_res: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Called forms in the pass stack (`formdepth`, brief P1g, item 6).
    forms: usize,
    /// Image XObjects and indirect shadings in a convertible space → contexts
    /// (intent, source) and pages (brief P1d–P3, step 0.2: `imctx`, `shctx`).
    image_ctx: BTreeMap<ObjId, Contexts>,
    shading_ctx: BTreeMap<ObjId, Contexts>,
}

impl<'d> Census<'d> {
    fn new(doc: &'d Document) -> Self {
        Census {
            doc,
            page: 0,
            counts: Counts::default(),
            frames: Vec::new(),
            tick: 0,
            set_tick: BTreeMap::new(),
            page_defaults: [false; 3],
            page_group: (None, None),
            rule_places: BTreeMap::new(),
            plain_places: BTreeSet::new(),
            bad_places: BTreeSet::new(),
            edit_objs: BTreeMap::new(),
            mask_objs: BTreeSet::new(),
            kc_objs: BTreeSet::new(),
            out_objs: BTreeMap::new(),
            entered: BTreeSet::new(),
            same_p: BTreeMap::new(),
            lab: BTreeMap::new(),
            defaults: BTreeMap::new(),
            ubpc: BTreeMap::new(),
            places: BTreeMap::new(),
            mask_streams: BTreeSet::new(),
            free_streams: BTreeMap::new(),
            mask_res: BTreeSet::new(),
            free_res: BTreeMap::new(),
            forms: 0,
            image_ctx: BTreeMap::new(),
            shading_ctx: BTreeMap::new(),
        }
    }

    fn start(&mut self, page: usize, defaults: [bool; 3]) {
        self.page = page;
        self.frames.clear();
        self.forms = 0;
        self.entered.clear();
        self.page_defaults = defaults;
        self.page_group = (None, None);
    }

    fn frame(&self) -> Frame {
        if self.frames.iter().any(|l| l.frame == Frame::Mask) {
            Frame::Mask
        } else {
            self.frames.last().map_or(Frame::Plain, |l| l.frame)
        }
    }

    /// A level nested in the top one: `/Default*`, scope and mask are its own.
    fn child(&self, frame: Frame) -> Level {
        let top = self.frames.last();
        Level {
            frame,
            group: None,
            defaults: top.map_or(self.page_defaults, |l| l.defaults),
            region: top.and_then(|l| l.region),
            mask: top.and_then(|l| l.mask),
            open: [Vec::new(), Vec::new()],
            saved: Vec::new(),
        }
    }

    /// The nearest effective CIE group with the model's N: `Some(= P)` (T6 (a)).
    fn chain(&self) -> Option<bool> {
        self.frames
            .iter()
            .rev()
            .filter_map(|l| l.group)
            .find_map(|g| g.cie)
    }

    /// The nearest effective group (the blending space of a painting).
    fn blend_group(&self) -> Option<Grp> {
        self.frames.iter().rev().find_map(|l| l.group)
    }

    fn is_p(&mut self, n: u8, profile: &Src) -> bool {
        let target = target();
        if target.model != Model::Cmyk && n != target.model.components() {
            return false;
        }
        let Some(id) = profile.value().and_then(|v| v.id()) else {
            return false;
        };
        if let Some(same) = self.same_p.get(&id) {
            return *same;
        }
        let same = decoded(self.doc, id).is_some_and(|b| b == target.p);
        self.same_p.insert(id, same);
        same
    }

    /// Space kind: `Some((column, P1a))`; `None` — not converted.
    fn kind(&mut self, space: &ColorSpace) -> Option<(&'static str, bool)> {
        let model = target().model;
        Some(match space {
            ColorSpace::DeviceRGB if model == Model::Rgb => return None,
            ColorSpace::DeviceRGB => ("rgb", true),
            ColorSpace::DeviceCMYK if model != Model::Cmyk => ("cmyk", true),
            ColorSpace::CalCMYK(_) if model != Model::Cmyk => ("calcmyk", true),
            ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) => ("cal", true),
            ColorSpace::Lab(_) => ("lab", true),
            ColorSpace::IccBased { n, profile, .. } => {
                if self.is_p(*n, profile) {
                    ("iccp", true)
                } else {
                    match n {
                        1 => ("icc1", true),
                        3 => ("icc3", true),
                        _ => ("icc4", true),
                    }
                }
            }
            ColorSpace::Indexed { base, .. } => {
                self.kind(base)?;
                ("indexed", false)
            }
            ColorSpace::Pattern { base: Some(base) } => {
                self.kind(base)?;
                ("patbase", false)
            }
            ColorSpace::Separation { alternate, .. } => {
                self.kind(alternate)?;
                ("sep", false)
            }
            ColorSpace::DeviceN {
                alternate,
                nchannel,
                ..
            } => {
                self.kind(alternate)?;
                (if *nchannel { "nchan" } else { "devn" }, false)
            }
            _ => return None,
        })
    }

    /// The ICCBased profile is Lab (ICC.1 header, bytes 16–19 `Lab `).
    fn is_lab(&mut self, profile: &Src) -> bool {
        let Some(id) = profile.value().and_then(|v| v.id()) else {
            return false;
        };
        if let Some(lab) = self.lab.get(&id) {
            return *lab;
        }
        let lab = decoded(self.doc, id).is_some_and(|b| b.get(16..20) == Some(b"Lab "));
        self.lab.insert(id, lab);
        lab
    }

    /// `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` in the stream's resources.
    fn defaults_of(&mut self, resources: &ifpdf_model::Resources<'_>) -> [bool; 3] {
        let key = resources
            .id()
            .or_else(|| resources.holder())
            .unwrap_or(ObjId { num: 0, r#gen: 0 });
        if let Some(found) = self.defaults.get(&key) {
            return *found;
        }
        let mut found = [false; 3];
        if let Ok(read) = resources.entries(Category::ColorSpace) {
            for (name, _) in read.value.iter() {
                match name.as_bytes() {
                    b"DefaultGray" => found[0] = true,
                    b"DefaultRGB" => found[1] = true,
                    b"DefaultCMYK" => found[2] = true,
                    _ => {}
                }
            }
        }
        self.defaults.insert(key, found);
        found
    }

    /// Kind of the base or alternate space for the P1b columns.
    fn alt(&mut self, space: &ColorSpace, defaults: [bool; 3]) -> &'static str {
        match space {
            ColorSpace::DeviceGray if defaults[0] => "dgrayd",
            ColorSpace::DeviceGray => "dgray",
            ColorSpace::DeviceRGB if defaults[1] => "rgbd",
            ColorSpace::DeviceRGB => "rgb",
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) if defaults[2] => "dcmykd",
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => "dcmyk",
            ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) => "cal",
            ColorSpace::Lab(_) => "lab",
            ColorSpace::IccBased { n, profile, .. } => {
                if self.is_p(*n, profile) {
                    "iccp"
                } else if self.is_lab(profile) {
                    "icclab"
                } else {
                    match n {
                        1 => "icc1",
                        3 => "icc3",
                        _ => "icc4",
                    }
                }
            }
            ColorSpace::Indexed { .. } => "idx",
            ColorSpace::Separation { .. } => "sep",
            ColorSpace::DeviceN { .. } => "devn",
            ColorSpace::Pattern { .. } => "pat",
        }
    }

    /// The alternate is converted (brief P1b, item 4, 'Convertible space').
    fn alt_translates(key: &str) -> bool {
        !matches!(key, "dgray" | "dcmyk" | "iccp")
    }

    /// Details of the P1b kinds (header, 'details of the P1b kinds').
    fn detail(&mut self, space: &ColorSpace, resources: &ifpdf_model::Resources<'_>, depth: usize) {
        if depth > 4 {
            return;
        }
        let defaults = self.defaults_of(resources);
        match space {
            ColorSpace::Indexed {
                base,
                hival,
                lookup,
            } => {
                let key = self.alt(base, defaults);
                self.counts.add(&format!("idx.{key}"), 1);
                self.counts.max("idxhi", usize::from(*hival) + 1);
                let need = (usize::from(*hival) + 1) * base.components();
                if self.table_len(lookup).is_some_and(|len| len < need) {
                    self.counts.add("idxshort", 1);
                }
                self.detail(base, resources, depth + 1);
            }
            ColorSpace::Pattern { base: Some(base) } => {
                let key = self.alt(base, defaults);
                self.counts.add(&format!("pat.{key}"), 1);
                self.detail(base, resources, depth + 1);
            }
            ColorSpace::Separation {
                alternate, tint, ..
            } => {
                let key = self.alt(alternate, defaults);
                self.counts.add(&format!("sep.{key}"), 1);
                if key == "icclab" {
                    self.counts.add("alab", 1);
                }
                if Self::alt_translates(key) {
                    let kind = self.function_type(tint);
                    self.counts.add(kind, 1);
                }
            }
            ColorSpace::DeviceN {
                names,
                alternate,
                tint,
                attributes,
                nchannel,
                ..
            } => {
                let key = self.alt(alternate, defaults);
                let prefix = if *nchannel { "nchan" } else { "devn" };
                self.counts.add(&format!("{prefix}.{key}"), 1);
                if key == "icclab" {
                    self.counts.add("alab", 1);
                }
                let n = names.len();
                self.counts.max("nmax", n);
                if Self::alt_translates(key) {
                    let kind = self.function_type(tint);
                    self.counts.add(kind, 1);
                    if n > 20 {
                        self.counts.add("nbig", 1);
                    } else if n >= 7 {
                        self.counts.add("nsamp", 1);
                    }
                }
                if let Some(attributes) = attributes {
                    self.attributes(attributes, defaults);
                }
            }
            _ => {}
        }
    }

    /// Length of an Indexed table: a string or a stream (unpacked).
    fn table_len(&self, lookup: &Src) -> Option<usize> {
        if let Some(id) = lookup.value().and_then(|v| v.id())
            && let Some(bytes) = decoded(self.doc, id)
        {
            return Some(bytes.len());
        }
        match lookup.object()? {
            Object::Str(bytes) => Some(bytes.len()),
            _ => None,
        }
    }

    /// Column of the alternate's function type.
    fn function_type(&self, tint: &Src) -> &'static str {
        let dict = tint
            .value()
            .and_then(|v| v.id())
            .and_then(|id| stream_dict(self.doc, id))
            .or_else(|| tint.object().and_then(|o| dict_of(self.doc, o)));
        match dict
            .as_ref()
            .and_then(|d| d.get(b"FunctionType"))
            .and_then(Object::as_int)
        {
            Some(0) => "fn0",
            Some(2) => "fn2",
            Some(3) => "fn3",
            Some(4) => "fn4",
            _ => "fnx",
        }
    }

    /// `/Process` and `/Colorants` of the DeviceN attributes (Tables 70, 71).
    fn attributes(&mut self, attributes: &Src, defaults: [bool; 3]) {
        let Some(dict) = attributes.object().and_then(|o| dict_of(self.doc, o)) else {
            return;
        };
        if let Some(process) = dict.get(b"Process").and_then(|v| dict_of(self.doc, v))
            && let Some(space) = process.get(b"ColorSpace")
        {
            let key = self.space_key(space, defaults);
            self.counts.add(&format!("proc.{key}"), 1);
            if !matches!(key, "dcmyk" | "iccp") {
                self.counts.add("procbad", 1);
            }
        }
        if let Some(colorants) = dict.get(b"Colorants").and_then(|v| dict_of(self.doc, v)) {
            for (_, value) in colorants.iter() {
                let value = resolve(self.doc, value)
                    .ok()
                    .flatten()
                    .unwrap_or(Object::Null);
                let alternate = match &value {
                    Object::Array(items) => items.get(2).cloned(),
                    _ => None,
                };
                let Some(alternate) = alternate else {
                    continue;
                };
                let key = self.space_key(&alternate, defaults);
                self.counts.add(&format!("col.{key}"), 1);
                if key == "icclab" {
                    self.counts.add("alab", 1);
                }
                if Self::alt_translates(key) {
                    self.counts.add("colorants", 1);
                }
            }
        }
    }

    /// Space kind by the file's value (attribute entries): as [`Census::alt`].
    fn space_key(&mut self, value: &Object, defaults: [bool; 3]) -> &'static str {
        let value = resolve(self.doc, value)
            .ok()
            .flatten()
            .unwrap_or(Object::Null);
        let family = match &value {
            Object::Name(n) => Some(n.as_bytes().to_vec()),
            Object::Array(items) => items.first().and_then(Object::as_name).map(<[u8]>::to_vec),
            _ => None,
        };
        match family.as_deref() {
            Some(b"DeviceGray" | b"G") => {
                if defaults[0] {
                    "dgrayd"
                } else {
                    "dgray"
                }
            }
            Some(b"DeviceRGB" | b"RGB") => {
                if defaults[1] {
                    "rgbd"
                } else {
                    "rgb"
                }
            }
            Some(b"DeviceCMYK" | b"CMYK") => {
                if defaults[2] {
                    "dcmykd"
                } else {
                    "dcmyk"
                }
            }
            Some(b"CalGray" | b"CalRGB") => "cal",
            Some(b"Lab") => "lab",
            Some(b"ICCBased") => {
                let id = match &value {
                    Object::Array(items) => items.get(1).and_then(Object::as_ref_id),
                    _ => None,
                };
                let bytes = id.and_then(|id| decoded(self.doc, id));
                match bytes {
                    Some(b) if b == ifpdf_color::builtin_cmyk_profile() => "iccp",
                    Some(b) if b.get(16..20) == Some(b"Lab ") => "icclab",
                    Some(b) => match b.get(16..20) {
                        Some(b"GRAY") => "icc1",
                        Some(b"CMYK") => "icc4",
                        _ => "icc3",
                    },
                    None => "other",
                }
            }
            _ => "other",
        }
    }

    /// Source label: the kind and the profile object (for `context`).
    fn source(space: &ColorSpace) -> String {
        let id = |src: &Src| src.value().and_then(|v| v.id()).map_or(0, |id| id.num);
        match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                Self::source(base)
            }
            ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
                Self::source(alternate)
            }
            ColorSpace::DeviceRGB => "rgb".into(),
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => "cmyk".into(),
            ColorSpace::CalGray(s) | ColorSpace::CalRGB(s) | ColorSpace::Lab(s) => {
                format!("cie{}", id(s))
            }
            ColorSpace::IccBased { profile, .. } => format!("icc{}", id(profile)),
            _ => "other".into(),
        }
    }

    /// Painting with the colour `color` (fill or stroke) in the state `state`.
    #[allow(clippy::too_many_arguments)]
    fn used(
        &mut self,
        color: &Color<'_>,
        state: &GState<'_>,
        fill: bool,
        stream: Option<ObjId>,
        resources: &ifpdf_model::Resources<'_>,
        what: &str,
    ) {
        // A type 2 pattern (§8.7.4.2): a shading in a convertible space — `shading`, as `sh`
        // (brief P1b, item 7; diff review, rd6).
        if let Some(pattern) = color.pattern.as_ref()
            && let Some((space, _)) = pattern.shading.as_ref()
            && let Some((cls, own)) = self.kind(space)
        {
            if let Some(shading) = pattern.pattern.key(b"Shading") {
                self.p3_shading(&shading, space, cls, &state.intent);
            }
            self.counts.add("shading", 1);
            if !own {
                self.counts.add("shading1b", 1);
            }
        }
        self.detail(&color.space, resources, 0);
        let flag = if fill {
            state.overprint.fill
        } else {
            state.overprint.stroke
        };
        let model = target().model;
        let cmyk = model == Model::Cmyk;
        // For gray and RGB — 'overprint': any painting under the flag (brief S1-72, item 12).
        if !cmyk && flag {
            self.counts.add("opm", 1);
        }
        let rule = cmyk && flag && state.overprint.mode == 1;
        let device = matches!(
            (model, color.space.as_ref()),
            (Model::Cmyk, ColorSpace::DeviceCMYK)
                | (Model::Gray, ColorSpace::DeviceGray)
                | (Model::Rgb, ColorSpace::DeviceRGB)
        );
        if device {
            if self.chain() == Some(false) {
                self.counts.add("grpdev", 1);
            }
            if rule && self.blend_group().is_some_and(|g| !g.device) {
                self.counts.add("grpopm", 1);
            }
        }
        let Some((key, own)) = self.kind(&color.space) else {
            return;
        };
        self.counts.add(key, 1);
        if self.chain() == Some(false) {
            self.counts.add("grpcie", 1);
        }
        let place = color
            .set_by
            .map(|span| (span.from.stream.id(), span.from.offset));
        if rule {
            if own {
                self.counts.add("opm", 1);
                self.counts.add(&format!("opm.{what}"), 1);
                if key == "iccp" {
                    self.counts.add("opmicc", 1);
                }
                if let Some(place) = place {
                    self.rule_places.entry(place).or_default().insert(self.page);
                }
            } else if matches!(color.space.as_ref(), ColorSpace::Pattern { .. }) {
                self.counts.add("opm1b", 1);
            } else if key == "indexed" {
                self.counts.add("opmidx", 1);
            }
        } else if own && let Some(place) = place {
            self.plain_places.insert(place);
        }
        let region = self.frames.last().and_then(|l| l.region);
        if let Some(start) = region {
            if place
                .and_then(|p| self.set_tick.get(&p))
                .is_some_and(|t| *t < start)
            {
                self.counts.add("keepinh", 1);
            }
        } else {
            for id in stream.iter().chain(place.as_ref().map(|p| &p.0)) {
                self.out_objs.entry(*id).or_default().insert(self.page);
            }
        }
        if let Some(id) = stream {
            self.free_streams.entry(id).or_default().insert(self.page);
        }
        if let Some(span) = color.set_by {
            let place = (span.from.stream.id(), span.from.offset);
            let entry = self.places.entry(place).or_default();
            entry
                .0
                .insert((state.intent.as_bytes().to_vec(), Self::source(&color.space)));
            entry.1.insert(self.page);
            self.free_streams
                .entry(span.from.stream.id())
                .or_default()
                .insert(self.page);
        }
    }

    /// Pages with a place that has more than one context: the number of places.
    fn conflicts(&self) -> BTreeMap<usize, usize> {
        let mut pages: BTreeMap<usize, usize> = BTreeMap::new();
        for (contexts, on) in self.places.values() {
            if contexts.len() > 1 {
                for page in on {
                    *pages.entry(*page).or_insert(0) += 1;
                }
            }
        }
        pages
    }

    fn ubpc_of(&mut self, resources: &ifpdf_model::Resources<'_>) -> bool {
        let key = resources
            .id()
            .or_else(|| resources.holder())
            .unwrap_or(ObjId { num: 0, r#gen: 0 });
        if let Some(found) = self.ubpc.get(&key) {
            return *found;
        }
        let found = resources
            .entries(Category::ExtGState)
            .map(|read| {
                read.value.iter().any(|(_, value)| {
                    value
                        .dict()
                        .is_some_and(|dict| dict.get(b"UseBlackPtComp").is_some())
                })
            })
            .unwrap_or(false);
        self.ubpc.insert(key, found);
        found
    }
}

impl Sink for Census<'_> {
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let mask = self.frame() == Frame::Mask;
        let level = match scope {
            Scope::SoftMask {
                mask: soft, group, ..
            } => {
                let mut level = self.child(Frame::Mask);
                level.mask = Some(self.tick);
                self.mask_objs.extend(soft.group.id());
                if let Some(group) = group {
                    self.mask_objs.extend(group.value.id());
                    let gray = soft.subtype.as_bytes() == b"Luminosity";
                    self.gwg(group, gray);
                }
                level
            }
            Scope::Form { form, group, .. } => {
                if let Some(id) = form.id() {
                    self.entered.insert(id);
                }
                self.forms += 1;
                self.counts.max("formdepth", self.forms);
                // A form with a call — the caller's colour-setting places are unavailable for
                // editing.
                self.close_open();
                let mut level = self.child(Frame::Plain);
                if let Some(found) = ifpdf_model::Resources::of(self.doc, form)
                    .ok()
                    .and_then(|read| read.value)
                {
                    level.defaults = self.defaults_of(&found);
                }
                if mask {
                    self.mask_objs.extend(form.id());
                    if let Some(group) = group {
                        self.mask_objs.extend(group.value.id());
                        self.gwg(group, false);
                    }
                } else if let Some(group) = group {
                    self.group(group);
                    let place = if group.isolated { "formi" } else { "formn" };
                    self.grp_enter(group, place, form.id(), group.isolated, &mut level);
                }
                level
            }
            Scope::Page { group } => {
                let mut level = self.child(Frame::Plain);
                if let Some(group) = group {
                    self.group(group);
                    self.grp_enter(group, "page", None, true, &mut level);
                    self.page_group = (level.group, level.region);
                }
                level
            }
            Scope::Pattern { pattern, .. } => {
                let uncolored = pattern
                    .dict()
                    .and_then(|d| d.get(b"PaintType"))
                    .and_then(Object::as_int)
                    == Some(2);
                let frame = if uncolored {
                    Frame::Uncolored
                } else {
                    Frame::Plain
                };
                self.child(frame)
            }
            Scope::Annotation { .. } => {
                // The kind is drawn in the space of the page group (Table 145).
                let mut level = self.child(Frame::Plain);
                if level.group.is_none() && !self.frames.iter().any(|l| l.group.is_some()) {
                    level.group = self.page_group.0;
                    level.region = level.region.or(self.page_group.1);
                }
                level
            }
            Scope::Glyph { .. } => {
                self.close_open();
                self.child(Frame::Plain)
            }
        };
        self.frames.push(level);
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Form { .. }) {
            self.forms = self.forms.saturating_sub(1);
        }
        self.frames.pop();
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let stream = op.span.from.stream.id();
        self.tick += 1;
        let place = (stream, op.span.from.offset);
        if matches!(
            op.name,
            b"cs"
                | b"CS"
                | b"sc"
                | b"SC"
                | b"scn"
                | b"SCN"
                | b"g"
                | b"G"
                | b"rg"
                | b"RG"
                | b"k"
                | b"K"
        ) {
            self.set_tick.insert(place, self.tick);
        }
        match self.frame() {
            Frame::Mask => {
                self.mask_streams.insert(stream);
                return Flow::Continue;
            }
            Frame::Uncolored => return Flow::Continue,
            Frame::Plain => {}
        }
        if self.frames.last().is_some_and(|l| l.region.is_some()) {
            self.kc_objs.insert(stream);
        }
        self.track(op.name, place);
        let model = target().model;
        match op.name {
            b"d1" => {
                if let Some(top) = self.frames.last_mut() {
                    top.frame = Frame::Uncolored;
                }
            }
            b"rg" | b"RG" if model != Model::Rgb => self.counts.add("rgbop", 1),
            b"k" | b"K" if model != Model::Cmyk => self.counts.add("cmykop", 1),
            b"cs" | b"CS" => match op.operands.first().and_then(Object::as_name) {
                Some(b"DeviceRGB") if model != Model::Rgb => self.counts.add("rgbcs", 1),
                Some(b"DeviceCMYK") if model != Model::Cmyk => self.counts.add("cmykcs", 1),
                _ => {}
            },
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        match self.frame() {
            Frame::Mask => {
                self.mask_inherited(paint);
                return Flow::Continue;
            }
            Frame::Uncolored => return Flow::Continue,
            Frame::Plain => {}
        }
        let stream = paint.spans.first().map(|s| s.from.stream.id());
        let state = paint.state;
        let mut colored = false;
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some() {
                    self.used(&state.fill, state, true, stream, paint.resources, "path");
                    colored = true;
                }
                if *stroke {
                    self.used(&state.stroke, state, false, stream, paint.resources, "path");
                    colored = true;
                }
            }
            PaintKind::Text { .. } => {
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    self.used(&state.fill, state, true, stream, paint.resources, "text");
                    colored = true;
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    self.used(&state.stroke, state, false, stream, paint.resources, "text");
                    colored = true;
                }
            }
            PaintKind::Image(image) => match &image.space {
                None => {
                    self.p2_jpx_own(image);
                    let what = match image.dict {
                        Src::Inline(_) => "bi",
                        Src::Value(_) => "do",
                    };
                    self.used(&state.fill, state, true, stream, paint.resources, what);
                    colored = true;
                }
                Some(space) => {
                    if let Some((cls, own)) = self.kind(space) {
                        self.p2_image(image, space, cls, state);
                        self.translated_object(stream);
                        self.counts.add("image", 1);
                        if !own {
                            self.counts.add("image1b", 1);
                        }
                    }
                }
            },
            PaintKind::Shading { shading, space } => {
                if let Some((cls, own)) = self.kind(space) {
                    self.p3_shading(shading, space, cls, &state.intent);
                    self.translated_object(stream);
                    self.counts.add("shading", 1);
                    if !own {
                        self.counts.add("shading1b", 1);
                    }
                }
            }
        }
        if colored && self.ubpc_of(paint.resources) {
            self.counts.add("ubpc", 1);
        }
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        if lookup.category != Category::ColorSpace {
            return;
        }
        let Some((value, resources)) = lookup.found else {
            return;
        };
        let Some(id) = resources.id().or_else(|| resources.holder()) else {
            return;
        };
        if self.frame() == Frame::Mask {
            self.mask_res.insert(id);
        } else {
            self.free_res.entry(id).or_default().insert(self.page);
            let translatable = value
                .object()
                .is_some_and(|v| class(self.doc, v, 0).translatable());
            if translatable {
                match self.frames.last().and_then(|l| l.region) {
                    Some(_) => {
                        self.kc_objs.insert(id);
                    }
                    None => {
                        self.out_objs.entry(id).or_default().insert(self.page);
                    }
                }
            }
        }
    }
}

impl Census<'_> {
    /// Entry into a group outside masks (item 1 of the brief of P1v): the `grp.*` columns, what
    /// `Replace` edits, the level's effective group, the `KeepContent` scope, `grpdef`.
    fn grp_enter(
        &mut self,
        group: &ifpdf_content::Group,
        place: &str,
        form: Option<ObjId>,
        effective: bool,
        level: &mut Level,
    ) {
        let Some(space) = group.space.as_ref().or(group.color_space.as_ref()) else {
            return;
        };
        if group.space.is_none() {
            self.counts.add("grpcsonly", 1);
        }
        let model = target().model;
        let n = model.components();
        let d = level.defaults;
        // The Device family — by name in the group dictionary: `ifpdf-content` reads it already via
        // `/Default*` of the resources (Table 145), the parsed one understated `dgrayd`, `drgbd`,
        // `dcmykd`.
        let name_key: &[u8] = if group.space.is_some() {
            b"CS"
        } else {
            b"ColorSpace"
        };
        let named = match group
            .value
            .dict()
            .and_then(|dict| dict.get(name_key))
            .and_then(ifpdf_model::Object::as_name)
        {
            Some(b"DeviceGray") => Some(0),
            Some(b"DeviceRGB") => Some(1),
            Some(b"DeviceCMYK") => Some(2),
            _ => None,
        };
        let (key, cie) = match (named, space.as_ref()) {
            (Some(0), _) | (None, ColorSpace::DeviceGray) => {
                (if d[0] { "dgrayd" } else { "dgray" }, None)
            }
            (Some(1), _) | (None, ColorSpace::DeviceRGB) => {
                (if d[1] { "drgbd" } else { "drgb" }, None)
            }
            (Some(_), _) | (None, ColorSpace::DeviceCMYK) => {
                (if d[2] { "dcmykd" } else { "dcmyk" }, None)
            }
            (None, ColorSpace::IccBased { n: m, profile, .. }) => {
                let p = *m == n && self.is_p(*m, profile);
                let key = match (*m, p) {
                    (1, true) => "icc1p",
                    (1, false) => "icc1",
                    (3, true) => "icc3p",
                    (3, false) => "icc3",
                    (_, true) => "icc4p",
                    _ => "icc4",
                };
                (key, (*m == n).then_some(p))
            }
            (None, ColorSpace::CalGray(_)) => ("cal", (n == 1).then_some(false)),
            (None, ColorSpace::CalRGB(_)) => ("cal", (n == 3).then_some(false)),
            (None, ColorSpace::Lab(_)) => ("lab", (n == 3).then_some(false)),
            _ => ("other", None),
        };
        self.counts.add(&format!("grp.{place}.{key}"), 1);
        let family = named.or(match space.as_ref() {
            ColorSpace::DeviceGray => Some(0),
            ColorSpace::DeviceRGB => Some(1),
            ColorSpace::DeviceCMYK => Some(2),
            _ => None,
        });
        let own_family = match model {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
        };
        let device = family == Some(own_family);
        if !device {
            for id in form.into_iter().chain(group.value.id()) {
                self.edit_objs.entry(id).or_default().insert(self.page);
            }
        }
        if !effective {
            return;
        }
        level.group = Some(Grp { device, cie });
        let own = device || cie == Some(true);
        if !own && level.region.is_none() {
            level.region = Some(self.tick);
        }
        if family.is_some_and(|f| d[f]) || (!device && d[own_family]) {
            self.counts.add("grpdef", 1);
        }
    }

    /// A group in a soft mask against GWG 2015 §4.25 (only `cmyk`): `/CS` DeviceCMYK, for the
    /// `/G` of a Luminosity mask — and DeviceGray.
    fn gwg(&mut self, group: &ifpdf_content::Group, gray: bool) {
        if target().model != Model::Cmyk {
            return;
        }
        let Some(space) = group.space.as_ref() else {
            return;
        };
        let ok = matches!(space.as_ref(), ColorSpace::DeviceCMYK)
            || (gray && matches!(space.as_ref(), ColorSpace::DeviceGray));
        if !ok {
            self.counts.add("grpmaskgwg", 1);
        }
    }

    /// A form call or a Type 3 glyph: the setting places in effect in it are unavailable for
    /// editing.
    fn close_open(&mut self) {
        let open: Vec<Place> = self
            .frames
            .iter()
            .flat_map(|l| l.open.iter().flatten().copied())
            .collect();
        self.bad_places.extend(open);
    }

    /// Channel colour-setting places since the last space setting (`opmsc`).
    fn track(&mut self, name: &[u8], place: Place) {
        let channel = match name {
            b"cs" | b"g" | b"rg" | b"k" | b"sc" | b"scn" => 0,
            b"CS" | b"G" | b"RG" | b"K" | b"SC" | b"SCN" => 1,
            b"q" => {
                if let Some(top) = self.frames.last_mut() {
                    let copy = top.open.clone();
                    top.saved.push(copy);
                }
                return;
            }
            b"Q" => {
                if let Some(top) = self.frames.last_mut()
                    && let Some(back) = top.saved.pop()
                {
                    top.open = back;
                }
                return;
            }
            _ => return,
        };
        if matches!(name, b"sc" | b"scn" | b"SC" | b"SCN") {
            // A colour in the previous space: the settings in effect now are unavailable for
            // editing.
            let open: Vec<Place> = self
                .frames
                .iter()
                .rev()
                .map(|l| &l.open[channel])
                .find(|o| !o.is_empty())
                .cloned()
                .unwrap_or_default();
            self.bad_places.extend(open);
            if let Some(top) = self.frames.last_mut() {
                top.open[channel].push(place);
            }
        } else if let Some(top) = self.frames.last_mut() {
            top.open[channel] = vec![place];
        }
    }

    /// Painting in a soft mask with a convertible colour set before entering it.
    fn mask_inherited(&mut self, paint: &Paint<'_>) {
        let Some(start) = self.frames.iter().rev().find_map(|l| l.mask) else {
            return;
        };
        let state = paint.state;
        let render = state.text.render;
        let (fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => (
                matches!(render, 0 | 2 | 4 | 6),
                matches!(render, 1 | 2 | 5 | 6),
            ),
            PaintKind::Image(image) => (image.space.is_none(), false),
            PaintKind::Shading { .. } => (false, false),
        };
        for (used, color) in [(fill, &state.fill), (stroke, &state.stroke)] {
            if !used || self.kind(&color.space).is_none() {
                continue;
            }
            let place = color
                .set_by
                .map(|span| (span.from.stream.id(), span.from.offset));
            if place
                .and_then(|p| self.set_tick.get(&p))
                .is_some_and(|t| *t < start)
            {
                self.counts.add("maskinh", 1);
            }
        }
    }

    /// An image or a shading with a conversion: T6 (a) and an object outside the `KeepContent`
    /// scope.
    fn translated_object(&mut self, stream: Option<ObjId>) {
        if self.chain() == Some(false) {
            self.counts.add("grpcie", 1);
        }
        if self.frames.last().and_then(|l| l.region).is_none()
            && let Some(id) = stream
        {
            self.out_objs.entry(id).or_default().insert(self.page);
        }
    }

    /// Pages with the P1v signs after the pass of all pages: `grpmask`, `keepshared`,
    /// `opmsc` — the number of objects or places.
    fn p1v_pages(&self) -> [BTreeMap<usize, usize>; 3] {
        let mut out: [BTreeMap<usize, usize>; 3] = Default::default();
        let mut add = |slot: usize, pages: &BTreeSet<usize>| {
            for page in pages {
                *out[slot].entry(*page).or_insert(0) += 1;
            }
        };
        for (id, pages) in &self.edit_objs {
            if self.mask_objs.contains(id) {
                add(0, pages);
            }
        }
        for (id, pages) in &self.out_objs {
            if self.kc_objs.contains(id) {
                add(1, pages);
            }
        }
        for (place, pages) in &self.rule_places {
            if self.bad_places.contains(place) || self.plain_places.contains(place) {
                add(2, pages);
            }
        }
        out
    }

    fn group(&mut self, group: &ifpdf_content::Group) {
        if self.frame() == Frame::Mask {
            return;
        }
        let Some(space) = group.space.as_ref().or(group.color_space.as_ref()) else {
            return;
        };
        // Target group: the model's Device space or ICCBased with its N and profile P.
        let model = target().model;
        let own = match (model, space.as_ref()) {
            (Model::Cmyk, ColorSpace::DeviceCMYK)
            | (Model::Gray, ColorSpace::DeviceGray)
            | (Model::Rgb, ColorSpace::DeviceRGB) => true,
            (_, ColorSpace::IccBased { n, profile, .. }) if *n == model.components() => {
                self.is_p(*n, profile)
            }
            _ => false,
        };
        if !own {
            self.counts.add("groupcs", 1);
        }
    }

    /// Signs of a page 'shared with a mask' (item 6) — after the pass of all pages.
    fn mask_pages(&self) -> (BTreeMap<usize, usize>, BTreeMap<usize, usize>) {
        let mut streams = BTreeMap::new();
        for (id, pages) in &self.free_streams {
            if self.mask_streams.contains(id) {
                for page in pages {
                    *streams.entry(*page).or_insert(0) += 1;
                }
            }
        }
        let mut res = BTreeMap::new();
        for (id, pages) in &self.free_res {
            if self.mask_res.contains(id) {
                for page in pages {
                    *res.entry(*page).or_insert(0) += 1;
                }
            }
        }
        (streams, res)
    }

    /// An image in a convertible space (brief P1d–P3, step 0.2): `im.<kind>.<filter>.<bit>`,
    /// `im.bi` (inline), `im.key` / `im.keybi` (colour key), `im.matte` (`/SMask` with `/Matte`),
    /// `im.decode` (`/Decode`), `im.smid` (`/SMaskInData` ≠ 0); the context of an image XObject is
    /// the intent (`/Intent`, otherwise the current one, T7) and the source (T9).
    fn p2_image(
        &mut self,
        image: &ifpdf_content::Image,
        space: &ColorSpace,
        cls: &str,
        state: &GState<'_>,
    ) {
        let bits = image.bits.map_or("x".to_string(), |b| b.to_string());
        self.counts.add(
            &format!("im.{cls}.{}.{bits}", filter_short(&image.filters)),
            1,
        );
        let inline = image.inline();
        if inline {
            self.counts.add("im.bi", 1);
        }
        if image.masks.color_key {
            self.counts
                .add(if inline { "im.keybi" } else { "im.key" }, 1);
        }
        if image.decode {
            self.counts.add("im.decode", 1);
        }
        let dict = match &image.dict {
            Src::Value(value) => value
                .stream()
                .map(|s| s.dict.clone())
                .or_else(|| value.dict().cloned()),
            Src::Inline(object) => resolve_dict(self.doc, object).ok().flatten(),
        };
        let Some(dict) = dict else {
            return;
        };
        if let Some(smask) = dict.get(b"SMask")
            && dict_of(self.doc, smask).is_some_and(|m| m.get(b"Matte").is_some())
        {
            self.counts.add("im.matte", 1);
        }
        if smask_in_data(&dict) {
            self.counts.add("im.smid", 1);
        }
        let intent = match dict.get(b"Intent") {
            Some(Object::Name(name)) => name.as_bytes().to_vec(),
            _ => state.intent.as_bytes().to_vec(),
        };
        if let Src::Value(value) = &image.dict
            && let Some(id) = value.id()
        {
            let entry = self.image_ctx.entry(id).or_default();
            entry.0.insert((intent, Self::source(space)));
            entry.1.insert(self.page);
        }
    }

    /// JPX without `/ColorSpace` and not a stencil: `im.jpxown`, with `/SMaskInData` ≠ 0 — also
    /// `im.smid`.
    fn p2_jpx_own(&mut self, image: &ifpdf_content::Image) {
        if image.masks.stencil || filter_short(&image.filters) != "jpx" {
            return;
        }
        self.counts.add("im.jpxown", 1);
        if let Src::Value(value) = &image.dict
            && value.stream().is_some_and(|s| smask_in_data(&s.dict))
        {
            self.counts.add("im.smid", 1);
        }
    }

    /// A shading in a convertible space (`sh` and a type 2 pattern): `sh.<type>.<kind>.<function>`
    /// (function `0`, `2`, `3`, `4`, `arr` — an array, `none`, `x` — not read), `sh.bg`
    /// (`/Background`), for meshes 4–7 — `meshcells` (the greatest upper estimate of the number of
    /// cells by the data length); the context of an indirect shading is as for an image.
    fn p3_shading(
        &mut self,
        shading: &ifpdf_model::Value,
        space: &ColorSpace,
        cls: &str,
        intent: &ifpdf_model::Name,
    ) {
        let (dict, stream) = match shading.stream() {
            Some(stream) => (stream.dict.clone(), shading.id()),
            None => match shading.dict() {
                Some(dict) => (dict.clone(), None),
                None => return,
            },
        };
        let int = |key: &[u8]| match dict.get(key) {
            Some(Object::Int(n)) => Some(*n),
            _ => None,
        };
        let kind = int(b"ShadingType").unwrap_or(0);
        let function = match dict.get(b"Function") {
            None => "none".to_string(),
            Some(value) => match resolve(self.doc, value).ok().flatten() {
                Some(Object::Array(_)) => "arr".to_string(),
                _ => match dict_of(self.doc, value).and_then(|d| match d.get(b"FunctionType") {
                    Some(Object::Int(n)) => Some(*n),
                    _ => None,
                }) {
                    Some(n) => n.to_string(),
                    None => "x".to_string(),
                },
            },
        };
        self.counts.add(&format!("sh.{kind}.{cls}.{function}"), 1);
        if dict.get(b"Background").is_some() {
            self.counts.add("sh.bg", 1);
        }
        if (4..=7).contains(&kind)
            && let Some(id) = stream
            && let Some(data) = decoded(self.doc, id)
        {
            let n = if function == "none" {
                space.components() as i64
            } else {
                1
            };
            let (bc, bk, bf) = (
                int(b"BitsPerCoordinate").unwrap_or(0),
                int(b"BitsPerComponent").unwrap_or(0),
                int(b"BitsPerFlag").unwrap_or(0),
            );
            let bits = data.len() as i64 * 8;
            let cells = match kind {
                4 => bits / (bf + 2 * bc + n * bk).max(1),
                5 => {
                    let row = int(b"VerticesPerRow").unwrap_or(2).max(2);
                    let vertices = bits / (2 * bc + n * bk).max(1);
                    2 * (vertices / row - 1).max(0) * (row - 1)
                }
                6 => bits / (bf + 16 * bc + 2 * n * bk).max(1),
                _ => bits / (bf + 24 * bc + 2 * n * bk).max(1),
            };
            self.counts
                .max("meshcells", usize::try_from(cells).unwrap_or(0));
        }
        if let Some(id) = shading.id() {
            let entry = self.shading_ctx.entry(id).or_default();
            entry
                .0
                .insert((intent.as_bytes().to_vec(), Self::source(space)));
            entry.1.insert(self.page);
        }
    }

    /// Pages with an object in several contexts (brief P1d–P3, step 0.2): images,
    /// shadings, forms with a colour-setting place in several contexts — the number of objects.
    fn p2_contexts(&self) -> [BTreeMap<usize, usize>; 3] {
        let mut out: [BTreeMap<usize, usize>; 3] = Default::default();
        let mut add = |slot: usize, pages: &BTreeSet<usize>| {
            for page in pages {
                *out[slot].entry(*page).or_insert(0) += 1;
            }
        };
        for (contexts, pages) in self.image_ctx.values() {
            if contexts.len() > 1 {
                add(0, pages);
            }
        }
        for (contexts, pages) in self.shading_ctx.values() {
            if contexts.len() > 1 {
                add(1, pages);
            }
        }
        let mut forms: BTreeMap<ObjId, (bool, BTreeSet<usize>)> = BTreeMap::new();
        for ((stream, _), (contexts, pages)) in &self.places {
            if contexts.len() > 1 && is_form(self.doc, *stream) {
                let entry = forms.entry(*stream).or_default();
                entry.0 = true;
                entry.1.extend(pages);
            }
        }
        for (_, pages) in forms.values() {
            add(2, pages);
        }
        out
    }
}

/// Last image filter by short name (brief P1d–P3, step 0.2).
fn filter_short(filters: &[ifpdf_model::Name]) -> &'static str {
    match filters.last().map(|n| n.as_bytes()) {
        None => "none",
        Some(b"DCTDecode" | b"DCT") => "dct",
        Some(b"JPXDecode") => "jpx",
        Some(b"FlateDecode" | b"Fl") => "flate",
        Some(b"LZWDecode" | b"LZW") => "lzw",
        Some(b"CCITTFaxDecode" | b"CCF") => "ccitt",
        Some(b"JBIG2Decode") => "jbig2",
        Some(b"RunLengthDecode" | b"RL") => "rl",
        Some(b"ASCIIHexDecode" | b"AHx" | b"ASCII85Decode" | b"A85") => "ascii",
        Some(_) => "other",
    }
}

/// `/SMaskInData` ≠ 0 (§8.9.5, JPX).
fn smask_in_data(dict: &Dict) -> bool {
    matches!(dict.get(b"SMaskInData"), Some(Object::Int(n)) if *n != 0)
}

/// What the lexical path (`src/lexical.rs`) sees in a stream without calls.
#[derive(Clone, Copy, Default)]
struct Found {
    /// Convertible colour of the P1a kinds: `rg`/`RG`, `cs`/`CS` with DeviceRGB, ICCBased, Lab,
    /// CalGray, CalRGB — both by name and by resource name.
    own: bool,
    /// Kinds of the next parts (the lexical path refuses them): an image and `sh` in a
    /// convertible space or without it, `cs`/`CS` with Indexed, Pattern, Separation,
    /// DeviceN with a convertible base, a pattern (`scn`/`SCN` with a name), a Type 3 font.
    next: bool,
    /// `gs` with `/OPM 1` (`opmlex`).
    opm: bool,
}

/// The space class by the resource value (as `translatable` of the lexical path).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    None,
    /// ICCBased with the profile P: the lexical path does not touch it.
    P,
    Own,
    Next,
}

impl Class {
    fn translatable(self) -> bool {
        matches!(self, Class::Own | Class::Next)
    }
}

fn class(doc: &Document, value: &Object, depth: usize) -> Class {
    if depth > 8 {
        return Class::Next;
    }
    let value = resolve(doc, value).ok().flatten().unwrap_or(Object::Null);
    let base = |index: usize, items: &[Object]| {
        if items
            .get(index)
            .is_some_and(|b| class(doc, b, depth + 1).translatable())
        {
            Class::Next
        } else {
            Class::None
        }
    };
    let model = target().model;
    match &value {
        Object::Name(n) if matches!(n.as_bytes(), b"DeviceRGB" | b"RGB") && model != Model::Rgb => {
            Class::Own
        }
        Object::Name(n)
            if matches!(n.as_bytes(), b"DeviceCMYK" | b"CMYK") && model != Model::Cmyk =>
        {
            Class::Own
        }
        Object::Array(items) => match items.first().and_then(Object::as_name) {
            Some(b"ICCBased") => {
                let p = items
                    .get(1)
                    .and_then(Object::as_ref_id)
                    .and_then(|id| decoded(doc, id))
                    .is_some_and(|b| b == target().p);
                if p { Class::P } else { Class::Own }
            }
            Some(b"CalRGB" | b"CalGray" | b"Lab") => Class::Own,
            Some(b"CalCMYK") if model != Model::Cmyk => Class::Own,
            Some(b"Indexed" | b"I" | b"Pattern") => base(1, items),
            Some(b"Separation" | b"DeviceN") => base(2, items),
            _ => Class::None,
        },
        _ => Class::None,
    }
}

/// The value of the resource `name` of the category `category` of the resource dictionary
/// `resources`.
fn resource(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> Option<Object> {
    let sub = resources
        .get(category)
        .and_then(|v| resolve_dict(doc, v).ok().flatten())?;
    sub.get(name).cloned()
}

/// The dictionary of the stream `id`.
fn stream_dict(doc: &Document, id: ObjId) -> Option<Dict> {
    let parsed = doc.get(id).ok().flatten()?;
    match &parsed.body {
        Body::Stream(stream) => Some(stream.dict.clone()),
        _ => None,
    }
}

/// A stream dictionary by reference, or the dictionary of the value `value`.
fn dict_of(doc: &Document, value: &Object) -> Option<Dict> {
    value
        .as_ref_id()
        .and_then(|id| stream_dict(doc, id))
        .or_else(|| resolve_dict(doc, value).ok().flatten())
}

/// The `/Resources` of the stream `id`.
fn stream_resources(doc: &Document, id: ObjId) -> Dict {
    let Some(parsed) = doc.get(id).ok().flatten() else {
        return Dict::default();
    };
    let Body::Stream(stream) = &parsed.body else {
        return Dict::default();
    };
    stream
        .dict
        .get(b"Resources")
        .and_then(|v| resolve_dict(doc, v).ok().flatten())
        .unwrap_or_default()
}

fn is_form(doc: &Document, id: ObjId) -> bool {
    doc.get(id).ok().flatten().is_some_and(|p| match &p.body {
        Body::Stream(s) => s.dict.get(b"Subtype").and_then(Object::as_name) == Some(&b"Form"[..]),
        _ => false,
    })
}

/// The `/XObject` forms of the resources of the stream `id`.
fn resource_forms(doc: &Document, id: ObjId) -> Vec<ObjId> {
    stream_resources(doc, id)
        .get(b"XObject")
        .and_then(|v| resolve_dict(doc, v).ok().flatten())
        .map(|x| {
            x.iter()
                .filter_map(|(_, v)| v.as_ref_id())
                .filter(|f| is_form(doc, *f))
                .collect()
        })
        .unwrap_or_default()
}

/// The lexical survey of the stream `id` without calls: what is in it itself and where the
/// traversal goes next — the forms it calls and the forms of its resources not entered in the pass
/// (as `lexical::walk`).
fn scan(doc: &Document, id: ObjId, entered: &BTreeSet<ObjId>) -> (Found, Vec<ObjId>) {
    let resources = stream_resources(doc, id);
    let model = target().model;
    let mut found = Found::default();
    let mut called: BTreeSet<ObjId> = BTreeSet::new();
    let _ = each_operator(doc, OpTarget::Stream(id), &mut |record| {
        let operand = record.operands.first().and_then(Object::as_name);
        let named = |category: &[u8]| operand.and_then(|n| resource(doc, &resources, category, n));
        match record.name.as_slice() {
            b"rg" | b"RG" if model != Model::Rgb => found.own = true,
            b"k" | b"K" if model != Model::Cmyk => found.own = true,
            b"cs" | b"CS" => match operand {
                Some(b"DeviceRGB") if model != Model::Rgb => found.own = true,
                Some(b"DeviceCMYK") if model != Model::Cmyk => found.own = true,
                Some(b"DeviceGray" | b"DeviceCMYK" | b"DeviceRGB" | b"Pattern") | None => {}
                Some(_) => match named(b"ColorSpace").map(|v| class(doc, &v, 0)) {
                    Some(Class::Own) => found.own = true,
                    Some(Class::Next) => found.next = true,
                    _ => {}
                },
            },
            b"scn" | b"SCN" => {
                if record.operands.last().and_then(Object::as_name).is_some() {
                    found.next = true;
                }
            }
            b"gs" => {
                let opm1 = named(b"ExtGState")
                    .and_then(|v| dict_of(doc, &v))
                    .and_then(|d| d.get(b"OPM").and_then(Object::as_int))
                    == Some(1);
                found.opm |= opm1;
            }
            b"sh" => {
                let space = named(b"Shading")
                    .and_then(|v| dict_of(doc, &v))
                    .and_then(|d| d.get(b"ColorSpace").cloned());
                if space.is_none_or(|s| class(doc, &s, 0).translatable()) {
                    found.next = true;
                }
            }
            b"BI" => {
                let dict = record.inline.as_ref().and_then(|i| i.dict.as_ref());
                let get = |a: &[u8], b: &[u8]| dict.and_then(|d| d.get(a).or_else(|| d.get(b)));
                let mask = get(b"IM", b"ImageMask") == Some(&Object::Bool(true));
                let translated = get(b"CS", b"ColorSpace").is_some_and(|cs| match cs {
                    Object::Name(n) => match n.as_bytes() {
                        b"G" | b"DeviceGray" => false,
                        b"CMYK" | b"DeviceCMYK" => model != Model::Cmyk,
                        b"RGB" | b"DeviceRGB" => model != Model::Rgb,
                        other => resource(doc, &resources, b"ColorSpace", other)
                            .is_none_or(|v| class(doc, &v, 0).translatable()),
                    },
                    other => class(doc, other, 0).translatable(),
                });
                if !mask && translated {
                    found.next = true;
                }
            }
            b"Do" => {
                if let Some(xid) = named(b"XObject").as_ref().and_then(Object::as_ref_id) {
                    if is_form(doc, xid) {
                        called.insert(xid);
                    } else if let Some(d) = stream_dict(doc, xid)
                        && d.get(b"Subtype").and_then(Object::as_name) == Some(&b"Image"[..])
                    {
                        // A stencil is painted with the current fill (as `lexical::walk`).
                        let mask = d
                            .get(b"ImageMask")
                            .and_then(|v| resolve(doc, v).ok().flatten())
                            == Some(Object::Bool(true));
                        let space = d.get(b"ColorSpace").cloned();
                        if !mask && space.is_none_or(|s| class(doc, &s, 0).translatable()) {
                            found.next = true;
                        }
                    }
                }
            }
            b"Tf" => {
                let type3 = named(b"Font")
                    .and_then(|v| dict_of(doc, &v))
                    .and_then(|d| {
                        d.get(b"Subtype")
                            .and_then(Object::as_name)
                            .map(|s| s == b"Type3")
                    })
                    .unwrap_or(false);
                if type3 {
                    found.next = true;
                }
            }
            _ => {}
        }
        true
    });
    let mut next: Vec<ObjId> = called.iter().copied().collect();
    next.extend(
        resource_forms(doc, id)
            .into_iter()
            .filter(|f| !called.contains(f) && !entered.contains(f)),
    );
    (found, next)
}

/// Streams without calls of a page (item 3; roots as `run.rs`): annotation appearances, forms of
/// the page resources and (along the chain) of the forms entered in the pass and the chosen
/// appearances, themselves not entered in the pass. For each root the traversal goes into the forms
/// it calls and the forms of its resources not entered in the pass.
fn uncalled(doc: &Document, page: &Page<'_>, entered: &BTreeSet<ObjId>, counts: &mut Counts) {
    let mut found: Vec<(&'static str, ObjId)> = Vec::new();
    let mut views: Vec<ObjId> = Vec::new();
    if let Ok(read) = page.annotations() {
        for annotation in &read.value {
            let selected = match annotation.appearance() {
                ifpdf_model::Appearance::Stream(value) => value.id(),
                _ => None,
            };
            let printed = annotation.printed();
            let Some(ap) = annotation
                .dict()
                .get(b"AP")
                .and_then(|ap| resolve_dict(doc, ap).ok().flatten())
            else {
                continue;
            };
            for (key, kind) in [(&b"N"[..], "as"), (&b"D"[..], "down"), (&b"R"[..], "roll")] {
                for id in appearance_streams(doc, &ap, key) {
                    if printed && kind == "as" && Some(id) == selected {
                        views.push(id);
                        continue;
                    }
                    found.push((if printed { kind } else { "unp" }, id));
                }
            }
        }
    }
    let mut forms: Vec<ObjId> = Vec::new();
    if let Ok(read) = page.resources().entries(Category::XObject) {
        for (_, value) in &read.value {
            if let Some(id) = value.id()
                && is_form(doc, id)
            {
                forms.push(id);
            }
        }
    }
    forms.extend(views.into_iter().filter(|id| entered.contains(id)));
    let mut visited: BTreeSet<ObjId> = BTreeSet::new();
    while let Some(id) = forms.pop() {
        if !visited.insert(id) {
            continue;
        }
        if entered.contains(&id) {
            forms.extend(resource_forms(doc, id));
        } else {
            found.push(("unused", id));
        }
    }
    let mut scanned: BTreeMap<ObjId, (Found, Vec<ObjId>)> = BTreeMap::new();
    let mut lex: BTreeSet<ObjId> = BTreeSet::new();
    for (kind, root) in found {
        counts.add(kind, 1);
        let mut all = Found::default();
        let mut stack = vec![root];
        let mut walked: BTreeSet<ObjId> = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if !walked.insert(id) {
                continue;
            }
            let (own, next) = scanned.entry(id).or_insert_with(|| scan(doc, id, entered));
            all.own |= own.own;
            all.next |= own.next;
            all.opm |= own.opm;
            stack.extend(next.iter().copied());
        }
        lex.extend(walked);
        if all.own {
            counts.add(
                match kind {
                    "unp" => "unprgb",
                    "down" => "downrgb",
                    "roll" => "rollrgb",
                    "as" => "asrgb",
                    _ => "unusedrgb",
                },
                1,
            );
        }
        if all.next {
            counts.add("uncnext", 1);
        }
        if all.own && all.opm && target().model == Model::Cmyk {
            counts.add("opmlex", 1);
        }
    }
    for id in lex {
        if let Some(key) = lex_group(doc, id) {
            counts.add(&format!("grp.lex.{key}"), 1);
        }
    }
}

/// The `/Group` space of a stream without calls (`/CS`, without it `/ColorSpace`) — the key of the
/// column `grp.lex.*`, as in the pass.
fn lex_group(doc: &Document, id: ObjId) -> Option<&'static str> {
    let dict = stream_dict(doc, id)?;
    let group = dict_of(doc, dict.get(b"Group")?)?;
    let space = group.get(b"CS").or_else(|| group.get(b"ColorSpace"))?;
    let space = resolve(doc, space).ok().flatten()?;
    let defaults = stream_resources(doc, id)
        .get(b"ColorSpace")
        .and_then(|v| resolve_dict(doc, v).ok().flatten())
        .map(|cs| {
            [b"DefaultGray".as_slice(), b"DefaultRGB", b"DefaultCMYK"].map(|k| cs.get(k).is_some())
        })
        .unwrap_or_default();
    let model = target().model;
    Some(match &space {
        Object::Name(n) => match n.as_bytes() {
            b"DeviceGray" | b"G" => {
                if defaults[0] {
                    "dgrayd"
                } else {
                    "dgray"
                }
            }
            b"DeviceRGB" | b"RGB" => {
                if defaults[1] {
                    "drgbd"
                } else {
                    "drgb"
                }
            }
            b"DeviceCMYK" | b"CMYK" => {
                if defaults[2] {
                    "dcmykd"
                } else {
                    "dcmyk"
                }
            }
            _ => "other",
        },
        Object::Array(items) => match items.first().and_then(Object::as_name) {
            Some(b"ICCBased") => {
                let profile = items.get(1).and_then(Object::as_ref_id);
                let n = profile
                    .and_then(|p| stream_dict(doc, p))
                    .and_then(|d| d.get(b"N").and_then(Object::as_int))
                    .unwrap_or(0);
                let p = n == i64::from(model.components())
                    && profile
                        .and_then(|p| decoded(doc, p))
                        .is_some_and(|b| b == target().p);
                match (n, p) {
                    (1, true) => "icc1p",
                    (1, false) => "icc1",
                    (3, true) => "icc3p",
                    (3, false) => "icc3",
                    (_, true) => "icc4p",
                    _ => "icc4",
                }
            }
            Some(b"CalGray" | b"CalRGB") => "cal",
            Some(b"Lab") => "lab",
            _ => "other",
        },
        _ => "other",
    })
}

/// The streams of an `/AP` entry `key`: a stream or a dictionary of states.
fn appearance_streams(doc: &Document, ap: &Dict, key: &[u8]) -> Vec<ObjId> {
    let Some(entry) = ap.get(key) else {
        return Vec::new();
    };
    if let Some(id) = entry.as_ref_id()
        && doc
            .get(id)
            .ok()
            .flatten()
            .is_some_and(|p| matches!(p.body, Body::Stream(_)))
    {
        return vec![id];
    }
    let Some(states) = resolve_dict(doc, entry).ok().flatten() else {
        return Vec::new();
    };
    let mut ids: Vec<ObjId> = states.iter().filter_map(|(_, v)| v.as_ref_id()).collect();
    ids.sort();
    ids
}

/// The `/DA`, `/MK`, `/C`, `/IC` entries of the page annotations (item 9).
fn annotation_entries(page: &Page<'_>, counts: &mut Counts) {
    let Ok(read) = page.annotations() else {
        return;
    };
    for annotation in &read.value {
        let dict = annotation.dict();
        for (key, column) in [
            (&b"DA"[..], "da"),
            (&b"MK"[..], "mk"),
            (&b"C"[..], "c"),
            (&b"IC"[..], "ic"),
        ] {
            if dict.get(key).is_some() {
                counts.add(column, 1);
            }
        }
    }
}
