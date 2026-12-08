//! Conditions on a file (brief S1-47, R5): the class of a key is decided by the selected pages of
//! the input.
//! The information is the document model and `ifpdf-info`, without render (principle 2).

use std::sync::Arc;

use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Object};

use super::parse::{Switch, Value};

use crate::{CliError, PREFIX};

fn model(e: ifpdf_model::Error) -> CliError {
    CliError::new(e.kind.code(), e.message)
}

/// `-dPrinted=false`: the reason for refusal or `None` (R5; ISO 32000-2 §12.5.3, Table 167;
/// measurement §3 A). The modes draw differently an annotation without Hidden whose Print and
/// NoView
/// are both cleared or both set, and `/Link` without `/AP`; not counted if the input has
/// `-dShowAnnots=false`. `/AS` in `/OCProperties /D` is always counted.
pub fn printed(
    doc: &Document,
    pages: &[u32],
    show_annots: bool,
) -> Result<Option<String>, CliError> {
    if d_has_as(doc) {
        return Ok(Some(
            "/OCProperties /D has /AS: screen and print layers differ".into(),
        ));
    }
    if !show_annots {
        return Ok(None);
    }
    for &number in pages {
        let Some(page) = doc.page(number as usize) else {
            continue;
        };
        let annotations = page.map_err(model)?.annotations().map_err(model)?.value;
        for a in annotations {
            let (hidden, print, no_view) = (a.flags & 2 != 0, a.flags & 4 != 0, a.flags & 32 != 0);
            let link = a.subtype.as_bytes() == b"Link" && a.appearance.is_none() && !no_view;
            if !hidden && (print == no_view || link) {
                return Ok(Some(format!(
                    "page {number}: /{} annotation with /F {} is drawn differently on screen",
                    String::from_utf8_lossy(a.subtype.as_bytes()),
                    a.flags
                )));
            }
        }
    }
    Ok(None)
}

/// A dictionary by object, direct or indirect.
fn dict(doc: &Document, object: Option<&Object>) -> Option<ifpdf_model::Dict> {
    match object? {
        Object::Dict(d) => Some(d.clone()),
        Object::Ref(id) => doc.value(*id).ok()??.dict().cloned(),
        _ => None,
    }
}

/// `/OCProperties /D` has a non-empty `/AS`.
fn d_has_as(doc: &Document) -> bool {
    let Some(d) =
        dict(doc, doc.catalog().get(b"OCProperties")).and_then(|oc| dict(doc, oc.get(b"D")))
    else {
        return false;
    };
    match d.get(b"AS") {
        Some(Object::Array(a)) => !a.is_empty(),
        Some(Object::Ref(id)) => doc
            .value(*id)
            .ok()
            .flatten()
            .and_then(|v| v.object().cloned())
            .is_some_and(|o| matches!(o, Object::Array(a) if !a.is_empty())),
        _ => false,
    }
}

fn on(ranges: &[[u32; 2]], pages: &[u32]) -> Option<u32> {
    pages
        .iter()
        .copied()
        .find(|p| ranges.iter().any(|[a, b]| (*a..=*b).contains(p)))
}

/// The file information of one input for the font and spot conditions: one full `ifpdf-info`
/// pass. `exec::checks` computes it once per input and passes it to [`fonts`] and [`spots`].
pub fn facts(doc: &Document) -> Result<ifpdf_info::Data, CliError> {
    ifpdf_info::info(doc, &ifpdf_info::Limits::default())
        .map(|r| r.data)
        .map_err(model)
}

/// Substitution fonts: the first non-embedded font of the selected pages (R5).
pub fn fonts(data: &ifpdf_info::Data, pages: &[u32]) -> Option<String> {
    data.fonts.iter().find_map(|f| {
        let page = on(&f.pages, pages)?;
        (!f.embedded).then(|| {
            format!(
                "page {page}: font {} is not embedded; substitute glyphs differ",
                f.name.as_deref().unwrap_or("?")
            )
        })
    })
}

/// `-dMaxSpots=N`: the first selected page with more than N spot inks (R5; per page —
/// §3 C).
pub fn spots(data: &ifpdf_info::Data, pages: &[u32], max: i64) -> Option<String> {
    for &page in pages {
        let n = data
            .inks
            .iter()
            .filter(|i| i.kind == ifpdf_info::InkKind::Spot)
            .filter(|i| {
                i.plates
                    .as_deref()
                    .is_some_and(|r| on(r, &[page]).is_some())
            })
            .count();
        if i64::try_from(n).unwrap_or(i64::MAX) > max {
            return Some(format!(
                "page {page} has {n} spot colours, more than MaxSpots={max}"
            ));
        }
    }
    None
}

/// The number of the output intent by the keys (measurement P3, P3-A): `-dUsePDFX3Profile` and `=0`
/// — the first,
/// `=N` — the (N+1)-th; `=false`, negative — no key. `-sUseOutputIntent` changes the choice neither
/// alone nor with `-dUsePDFX3Profile` (P3-A) — for us no action.
pub fn intent_index(switches: &[Switch]) -> Option<usize> {
    let s = switches
        .iter()
        .rev()
        .find(|s| s.name == "UsePDFX3Profile")?;
    match &s.value {
        Value::Bool(true) | Value::None => Some(0),
        v => v.int().and_then(|n| usize::try_from(n).ok()),
    }
}

/// The chosen output intent: the ICC profile and the CMYK flag by the header (ICC.1:2010 §7.2.6,
/// the data colour space field, bytes 16–19). `None` — no key, the number is past the end of the
/// array or the intent has no `/DestOutputProfile`: the default profile, as in gs
/// (P3-A; `GhostscriptColorManagement.html` — an intent without an embedded profile is not
/// taken).
pub fn output_profile(
    doc: &Document,
    switches: &[Switch],
) -> Result<Option<IntentProfile>, CliError> {
    let Some(index) = intent_index(switches) else {
        return Ok(None);
    };
    let intents = doc.output_intents().map_err(model)?.value;
    let Some(id) = intents.get(index).and_then(|i| i.profile) else {
        return Ok(None);
    };
    let Some(value) = doc.value(id).map_err(model)? else {
        return Ok(None);
    };
    let Some(stream) = value.stream() else {
        return Err(CliError::new(
            "pdf.malformed",
            format!(
                "output intent {}: /DestOutputProfile is not a stream",
                index + 1
            ),
        ));
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(PROFILE_BUDGET);
    doc.decode(stream, PROFILE_BUDGET, &mut work, |block| {
        bytes.extend_from_slice(block)
    })
    .map_err(model)?;
    let cmyk = icc_space(&bytes) == Some(b"CMYK".as_slice());
    Ok(Some((cmyk, Arc::from(bytes))))
}

/// The data space of a profile by the ICC header (ICC.1:2010 §7.2.6, bytes 16–19: `GRAY`,
/// `RGB `, `CMYK` …).
pub fn icc_space(head: &[u8]) -> Option<&[u8]> {
    head.get(16..20)
}

/// The profile of the chosen output intent: whether it is CMYK, and the ICC bytes.
pub type IntentProfile = (bool, Arc<[u8]>);

/// Inflate limit of the output intent profile — as in `ifpdf-info` (64 MiB).
const PROFILE_BUDGET: usize = 64 << 20;

/// `-dUsePDFX3Profile`: the reason for refusal (R5; measurement P3, P3-A). The chosen profile is
/// not CMYK
/// or `-sOutputICCProfile` is also given — gs takes the intent as the proof profile and the output
/// is
/// different; there is no mechanism. Without an intent — the default profile, as in gs.
pub fn intent(doc: &Document, switches: &[Switch]) -> Result<Option<String>, CliError> {
    let Some((cmyk, _)) = output_profile(doc, switches)? else {
        return Ok(None);
    };
    if !cmyk {
        return Ok(Some(
            "the output intent profile is not CMYK (gs proofs with it)".to_owned(),
        ));
    }
    if switches.iter().any(|s| s.name == "OutputICCProfile") {
        return Ok(Some(
            "with -sOutputICCProfile gs proofs with the output intent profile".to_owned(),
        ));
    }
    Ok(None)
}

/// `-dUsePDFX3Profile` on RGB and grey devices without the print proof (brief S1-71 P2b,
/// item 6; M27): the selected intent has a profile — refused, gs proofs with it; none — no
/// action, gs output is as without the switch.
pub fn device_intent(doc: &Document, switches: &[Switch]) -> Result<Option<String>, CliError> {
    Ok(output_profile(doc, switches)?.map(|_| {
        format!("gs proofs with the output intent profile; use -d{PREFIX}Proof -dUsePDFX3Profile")
    }))
}

/// `pdfwrite`, `-dPreserveHalftoneInfo=false`: the first selected page where the `ExtGState` of the
/// page, its
/// forms, patterns, soft masks or annotation appearances has `/HT`
/// (gs removes it; S1-52 table, refusal — queue 11). The walk is by an explicit stack: nesting of
/// forms deeper than the interpreter limit (`ifpdf_content::Limits::depth`) is `pdf.limit`, as in
/// the page run (principle 7; diff review of P2, item 1).
pub fn halftone(doc: &Document, pages: &[u32]) -> Result<Option<String>, CliError> {
    for &number in pages {
        let Some(page) = doc.page(number as usize) else {
            continue;
        };
        let page = page.map_err(model)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut found = has_ht(
            doc,
            Node::Resources(page.resources().clone()),
            number,
            &mut seen,
        )?;
        for a in page.annotations().map_err(model)?.value {
            if found {
                break;
            }
            if let Some(view) = a.appearance {
                found = has_ht(doc, Node::Form(view), number, &mut seen)?;
            }
        }
        if found {
            return Ok(Some(format!(
                "page {number}: an ExtGState has /HT, gs removes halftones; \
                 not supported yet: removing device settings (engine queue)"
            )));
        }
    }
    Ok(None)
}

/// The value of dictionary key `value`: a reference is dereferenced.
fn child(
    doc: &Document,
    value: &ifpdf_model::Value,
    key: &[u8],
) -> Result<Option<ifpdf_model::Value>, CliError> {
    match value.dict().and_then(|d| d.get(key)) {
        Some(Object::Ref(id)) => doc.value(*id).map_err(model),
        Some(Object::Null) | None => Ok(None),
        Some(_) => Ok(value.key(key)),
    }
}

/// A node of the `halftone` walk: resources, a form (pattern, annotation appearance, soft mask
/// group) or an `ExtGState` dictionary.
enum Node<'a> {
    Resources(ifpdf_model::Resources<'a>),
    Form(ifpdf_model::Value),
    State(ifpdf_model::Value),
}

/// `/HT` in the `ExtGState` of the resources `start` and of nested forms, patterns and soft masks.
/// The depth of a node is the number of forms above it; deeper than the limit — `pdf.limit`. `seen`
/// — holders of the already walked resources (cycles and repeats).
fn has_ht<'a>(
    doc: &'a Document,
    start: Node<'a>,
    number: u32,
    seen: &mut std::collections::BTreeSet<ifpdf_model::ObjId>,
) -> Result<bool, CliError> {
    use ifpdf_model::Category;
    let limit = ifpdf_content::Limits::default().depth;
    let mut stack = vec![(start, 0usize)];
    while let Some((node, depth)) = stack.pop() {
        if depth > limit {
            return Err(CliError::new(
                ifpdf_model::ErrorKind::Limit.code(),
                format!("page {number}: forms nested deeper than {limit}"),
            ));
        }
        match node {
            Node::Resources(resources) => {
                if let Some(id) = resources.holder()
                    && !seen.insert(id)
                {
                    continue;
                }
                for (_, state) in resources.entries(Category::ExtGState).map_err(model)?.value {
                    stack.push((Node::State(state), depth));
                }
                for category in [Category::XObject, Category::Pattern] {
                    for (_, object) in resources.entries(category).map_err(model)?.value {
                        if object.dict().is_some_and(|d| {
                            d.get(b"Subtype").and_then(Object::as_name) == Some(b"Image")
                        }) {
                            continue;
                        }
                        if let Some(state) = child(doc, &object, b"ExtGState")? {
                            stack.push((Node::State(state), depth + 1));
                        }
                        stack.push((Node::Form(object), depth + 1));
                    }
                }
            }
            Node::State(state) => {
                if child(doc, &state, b"HT")?.is_some() {
                    return Ok(true);
                }
                if let Some(mask) = child(doc, &state, b"SMask")?
                    && let Some(group) = child(doc, &mask, b"G")?
                {
                    stack.push((Node::Form(group), depth + 1));
                }
            }
            Node::Form(form) => {
                if let Some(resources) =
                    ifpdf_model::Resources::of(doc, &form).map_err(model)?.value
                {
                    stack.push((Node::Resources(resources), depth));
                }
            }
        }
    }
    Ok(false)
}
