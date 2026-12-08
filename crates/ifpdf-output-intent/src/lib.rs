//! Edit of the catalog output intents (brief S1-45, R4): set, replace or remove an output
//! intent (ISO 32000-1, §14.11.5, Table 365) without changing colour. The core is
//! [`ifpdf_draw::Draw::apply_intent_edit`]; the data is the set after the edit, parsed by
//! `ifpdf_info::output_intents` (S1-42). The edit does not change PDF/X claims in `/Info` and XMP
//! (R5), nor the page intents of PDF 2.0 (R12): warnings only. The edit fields are
//! explicit, the API has no defaults of its own (brief S1-46, R2, R3).
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::borrow::Cow;
use std::sync::Arc;

use ifpdf_draw::{
    Draw, DrawLimits, IntentAction, IntentEdit, IntentsEdited, OutputIntentSpec, ProfileUse,
};
use ifpdf_info::IntentData;
use ifpdf_model::{Bytes, Document, SaveOptions, Saved};
use schemars::JsonSchema;
use serde::Serialize;

/// The intent's `/S` of PDF/X: a PDF/X claim without it is marked by the edit with a warning.
const GTS_PDFX: &str = "GTS_PDFX";

/// The edit: what to do with the set. The write is a full save; appending is the product's
/// ([`edit_with`],
/// brief S1-51, T1).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options<'a> {
    pub change: Change<'a>,
}

/// What to do with the set of the catalog intents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Change<'a> {
    /// Intents with the same `/S` are replaced by the new one (at the place of the first of them);
    /// if there are none, the new
    /// `GTS_PDFX` goes first, another `/S` goes last. An equal intent is left unchanged.
    Replace(Intent<'a>),
    /// The new one only if there is no intent with the same `/S`.
    IfMissing(Intent<'a>),
    /// Remove the intents with this `/S` (`None` means all).
    Remove(Option<Vec<u8>>),
}

/// New intent: all strings are explicit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent<'a> {
    /// `/S` without the '/'.
    pub subtype: Vec<u8>,
    /// Bytes of the ICC profile of the output condition (`/DestOutputProfile`); `None` means no
    /// profile
    /// (a condition from the registry: `condition_identifier` and `registry_name`).
    pub profile: Option<&'a [u8]>,
    /// `/OutputConditionIdentifier`.
    pub condition_identifier: String,
    /// `/OutputCondition`; `None` means there is no key.
    pub condition: Option<String>,
    /// `/RegistryName`; `None` means there is no key.
    pub registry_name: Option<String>,
    pub info: Info,
}

/// `/Info` of the new intent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Info {
    /// The string as given; `None` means there is no key.
    Text(Option<String>),
    /// Profile description (`desc`); notes of its parsing are warnings. No profile or
    /// description (an empty one counts as none) gives a `ticket.invalid` refusal.
    Description,
}

/// Refusal of the edit: code and text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
}

impl Error {
    pub fn new(code: impl Into<Cow<'static, str>>, text: impl Into<String>) -> Self {
        Error {
            code: code.into(),
            text: text.into(),
        }
    }
}

/// Largest ICC profile of the edit, in bytes (`DrawLimits::icc_bytes` by default): a larger one
/// is refused with `draw.icc` before the bytes are copied.
pub fn profile_limit() -> usize {
    DrawLimits::default().icc_bytes
}

/// Outcome of the edit.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Replaced,
    Added,
    Kept,
    Removed,
    NoMatch,
}

/// Profile of the new element: a new stream, an equal stream of the file, or none.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    New,
    Existing,
    None,
}

/// The report data.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// `replaced`, `added`, `kept` (nothing changed), `removed`, `no_match`.
    pub action: Action,
    /// Elements of the former set removed.
    pub removed: usize,
    /// `new`: a new profile stream was written, `existing`: a reference to an equal stream of the
    /// file
    /// (for `kept` of `replace`, the profile of the kept element), `none`: a new element
    /// without a profile or not written (`kept` of `if_missing`, `removed`, `no_match`).
    pub profile: Profile,
    /// The set after the edit, as the `output_intents` of the `info` operation.
    pub output_intents: Vec<IntentData>,
}

/// A model kernel error: the kind code, the text — the message.
fn pdf_error(error: ifpdf_model::Error) -> Error {
    Error::new(error.kind.code(), error.message)
}

/// An `ifpdf-draw` error: its code (`draw.*` or `pdf.*`) and text.
fn draw_error(error: ifpdf_draw::Error) -> Error {
    Error::new(error.code, error.message)
}

/// A new intent: the profile goes through `Draw::icc`, `/Info` — a string or the profile
/// description. The second one — the notes of parsing the description, if `/Info` is taken from it
/// (diff review of S1-45, M6).
fn spec_of(intent: &Intent, draw: &mut Draw) -> Result<(OutputIntentSpec, Vec<String>), Error> {
    // The profile limit — before the copy of the bytes (diff review of S1-45, M3).
    if let Some(bytes) = intent.profile
        && bytes.len() > draw.limits().icc_bytes
    {
        return Err(Error::new(
            "draw.icc",
            format!(
                "ICC profile is {} bytes, limit {}",
                bytes.len(),
                draw.limits().icc_bytes
            ),
        ));
    }
    let bytes: Option<Arc<[u8]>> = intent.profile.map(Arc::from);
    let profile = match &bytes {
        Some(bytes) => Some(draw.icc(Arc::clone(bytes)).map_err(draw_error)?),
        None => None,
    };
    let mut notes = Vec::new();
    let info = match &intent.info {
        Info::Text(text) => text.clone(),
        Info::Description => {
            let header = bytes.as_deref().map(ifpdf_info::icc_header);
            // An empty description — as absent: `/Info ()` does not name the condition.
            let description = header
                .as_ref()
                .and_then(|header| header.description.clone())
                .filter(|text| !text.trim().is_empty());
            let Some(description) = description else {
                return Err(Error::new(
                    "ticket.invalid",
                    "profile has no description (desc): set info",
                ));
            };
            if let Some(header) = header {
                notes = header.notes;
            }
            if description.contains(char::REPLACEMENT_CHARACTER) {
                notes.push(
                    "description has U+FFFD (bytes outside ASCII or an unpaired surrogate)"
                        .to_string(),
                );
            }
            Some(description)
        }
    };
    let spec = OutputIntentSpec {
        subtype: intent.subtype.clone(),
        condition_identifier: intent.condition_identifier.clone(),
        condition: intent.condition.clone(),
        registry_name: intent.registry_name.clone(),
        info,
        profile,
    };
    Ok((spec, notes))
}

/// Result of [`edit`]: the document after the edit (in memory), the report data, the warnings in
/// order, the output bytes (for `kept` and `no_match`, the input buffer, without a copy).
pub struct Edited {
    pub doc: Document,
    pub data: Data,
    pub warnings: Vec<(Cow<'static, str>, String)>,
    pub bytes: Bytes,
}

/// Warnings in order.
#[derive(Default)]
struct Warnings(Vec<(Cow<'static, str>, String)>);

impl Warnings {
    fn warn(&mut self, code: impl Into<Cow<'static, str>>, text: impl Into<String>) {
        self.0.push((code.into(), text.into()));
    }
}

/// The edit: the profile of the new intent (limit, parsing, description), opening `input`, the edit
/// by the
/// core, warnings; the output is the bytes of `input` if nothing changed, otherwise a full
/// save.
pub fn edit(input: Vec<u8>, options: &Options) -> Result<Edited, Error> {
    edit_with(input, &options.change, |doc| {
        doc.save(&SaveOptions::default())
    })
}

/// [`edit`] with the write `save` instead of a full one: the product writes by appending with it
/// (`pdfe-incremental`, brief S1-51, T1). The write warnings come after the warnings of the
/// edit, as for [`edit`].
pub fn edit_with(
    input: Vec<u8>,
    change: &Change,
    save: impl FnOnce(&Document) -> Result<Saved, ifpdf_model::Error>,
) -> Result<Edited, Error> {
    let mut draw = Draw::new(DrawLimits::default());
    let mut warnings = Warnings::default();
    let change = match change {
        Change::Remove(subtype) => IntentEdit::Remove(subtype.clone()),
        Change::Replace(intent) | Change::IfMissing(intent) => {
            let (spec, notes) = spec_of(intent, &mut draw)?;
            for note in notes {
                warnings.warn(
                    "intents.profile_header",
                    format!("profile (/Info comes from its description): {note}"),
                );
            }
            if matches!(change, Change::Replace(_)) {
                IntentEdit::Replace(spec)
            } else {
                IntentEdit::IfMissing(spec)
            }
        }
    };
    let input = Bytes::from(input);
    let mut doc =
        Document::open(input.clone(), &ifpdf_model::Limits::default()).map_err(pdf_error)?;
    let done = draw
        .apply_intent_edit(&mut doc, &change)
        .map_err(draw_error)?;
    for warning in done.warnings {
        warnings.warn(warning.code, warning.text);
    }
    let (output_intents, notes) = ifpdf_info::output_intents(&doc).map_err(pdf_error)?;
    for note in notes {
        warnings.warn(note.code, note.text);
    }
    warn(&mut warnings, &doc, &change, &done.value, &output_intents)?;
    let bytes = match done.value.action {
        IntentAction::Kept | IntentAction::NoMatch => input,
        _ => {
            let saved = save(&doc).map_err(pdf_error)?;
            for warning in saved.warnings {
                warnings.warn(warning.code, warning.text);
            }
            saved.bytes
        }
    };
    let data = Data {
        action: match done.value.action {
            IntentAction::Replaced => Action::Replaced,
            IntentAction::Added => Action::Added,
            IntentAction::Kept => Action::Kept,
            IntentAction::Removed => Action::Removed,
            IntentAction::NoMatch => Action::NoMatch,
        },
        removed: done.value.removed,
        profile: match done.value.profile {
            ProfileUse::New(_) => Profile::New,
            ProfileUse::Existing(_) => Profile::Existing,
            ProfileUse::None => Profile::None,
        },
        output_intents,
    };
    Ok(Edited {
        doc,
        data,
        warnings: warnings.0,
        bytes,
    })
}

fn class_text(class: [u8; 4]) -> String {
    String::from_utf8_lossy(&class).into_owned()
}

/// Warnings of the edit (R4).
fn warn(
    out: &mut Warnings,
    doc: &Document,
    edit: &IntentEdit,
    done: &IntentsEdited,
    after: &[IntentData],
) -> Result<(), Error> {
    let facts = &done.facts;
    if facts.profiles_differ {
        out.warn(
            "intents.profiles_differ",
            "intents have different /DestOutputProfile streams: PDF/A requires one object (veraPDF 6.2.2-2, 6.2.3-2)",
        );
    }
    if let IntentEdit::Replace(spec) | IntentEdit::IfMissing(spec) = edit {
        if let Some(class) = facts.class {
            let wrong = match &spec.subtype[..] {
                b"GTS_PDFX" => &class != b"prtr",
                b"GTS_PDFA1" => &class != b"prtr" && &class != b"mntr",
                _ => false,
            };
            if wrong {
                out.warn(
                    "intents.class",
                    format!(
                        "profile class {} at /S /{}: PDF/X allows only prtr (PDFlib KB 'PDF/X Output Intents'), PDF/A allows prtr or mntr (veraPDF 6.2.3-1)",
                        class_text(class),
                        String::from_utf8_lossy(&spec.subtype)
                    ),
                );
            }
        }
        if !matches!(&spec.subtype[..], b"GTS_PDFX" | b"GTS_PDFA1" | b"ISO_PDFE1") {
            out.warn(
                "intents.subtype",
                format!(
                    "/S /{} is not GTS_PDFX, GTS_PDFA1, ISO_PDFE1: an ISO 32000 extension key (Table 365)",
                    String::from_utf8_lossy(&spec.subtype)
                ),
            );
        }
    }
    if let Some(need) = facts.version_low {
        let version = doc.version();
        out.warn(
            "intents.version",
            format!(
                "version {}.{} is below {}.{}: /OutputIntents needs PDF 1.4 (Table 28), the ICC profile is per Table 67; version not changed",
                version.major, version.minor, need.major, need.minor
            ),
        );
    }
    if facts.size_mismatch {
        out.warn(
            "intents.profile_size",
            "ICC profile size field (bytes 0–3) is not equal to its length",
        );
    }
    if done.action == IntentAction::NoMatch {
        out.warn(
            "intents.no_match",
            "no intents with this /S: file not changed",
        );
    }
    let pdfx = after
        .iter()
        .any(|intent| intent.subtype.as_deref() == Some(GTS_PDFX));
    if !pdfx {
        let info = doc
            .info()
            .is_some_and(|info| info.get(b"GTS_PDFXVersion").is_some());
        let (metadata, _) = ifpdf_info::metadata(doc).map_err(pdf_error)?;
        if info || metadata.gts_pdfx_version.is_some() {
            out.warn(
                "intents.pdfx_claim",
                "file claims PDF/X (/GTS_PDFXVersion in /Info or XMP), and there is no GTS_PDFX intent after the edit; claim not changed",
            );
        }
    }
    let pages = (1..=doc.page_count())
        .filter(|&number| {
            doc.page(number)
                .and_then(Result::ok)
                .is_some_and(|page| page.dict().get(b"OutputIntents").is_some())
        })
        .count();
    if pages > 0 {
        out.warn(
            "intents.page_level",
            format!("{pages} pages have their own intents (PDF 2.0), they are not changed"),
        );
    }
    Ok(())
}
