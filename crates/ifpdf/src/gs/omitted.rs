//! The records of what each drawn page leaves out on the command line
//! (`docs/guide/omitted.md`): one stderr line per page with records, and the JSON Lines file of
//! `-s<PREFIX>Omitted=<file>`, created empty at the start of the run for every device, one line
//! appended and flushed per drawn page.

use std::collections::BTreeMap;
use std::io::Write;

use schemars::JsonSchema;
use serde::Serialize;

use crate::CliError;

/// One line of the file: the records of one drawn page.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageLine {
    /// The input file's number on the command line, from 1.
    pub input: usize,
    /// The page number in the document, from 1.
    pub page: u32,
    /// The records in birth order, at most 1024 (`docs/guide/omitted.md`).
    pub omitted: Vec<Record>,
    /// The records past the limit, counted by reason.
    pub more: BTreeMap<String, u64>,
}

/// One object the page leaves out wholly or in part (`docs/guide/omitted.md`).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// What the file asks to paint: `Fill`, `Stroke`, `FillStroke`, `Text`, `Image`,
    /// `InlineImage`, `Form`, `Shading`, `Annotation`, `Stream`, `XObject`.
    pub kind: String,
    /// The reason id, one of the reasons table of `docs/guide/omitted.md`.
    pub reason: String,
    /// The clause of ISO 32000-2 the object breaks, where the note names one.
    pub clause: Option<String>,
    /// The code of the warning born with the record.
    pub code: String,
    /// The text of the warning born with the record.
    pub text: String,
    /// `[left, bottom, right, top]` in the page's default user space, unrotated; may be larger
    /// than the object.
    pub bounds: Option<[f64; 4]>,
    /// The object `[number, generation]`.
    pub object: Option<[u32; 2]>,
    /// The content stream `[number, generation]` of the painting operator.
    pub stream: Option<[u32; 2]>,
    /// The operator's byte offset in the decoded stream.
    pub offset: Option<u64>,
    /// The object is left out wholly; false: in part.
    pub whole: bool,
}

impl PageLine {
    /// The line of page `page` of input `input` from its set.
    pub fn of(input: usize, page: u32, set: &ifpdf_render::Omissions) -> PageLine {
        let id = |id: Option<ifpdf_model::ObjId>| id.map(|id| [id.num, u32::from(id.r#gen)]);
        PageLine {
            input,
            page,
            omitted: set
                .list
                .iter()
                .map(|r| Record {
                    // The kind's own name, as the schema and the guide list it.
                    kind: format!("{:?}", r.kind),
                    reason: r.reason.to_string(),
                    clause: r.clause.map(str::to_string),
                    code: r.code.to_string(),
                    text: r.text.clone(),
                    bounds: r.bounds.map(|b| [b.left, b.bottom, b.right, b.top]),
                    object: id(r.object),
                    stream: id(r.stream),
                    offset: r.offset.map(|o| o as u64),
                    whole: r.whole,
                })
                .collect(),
            more: set
                .more
                .iter()
                .map(|(reason, n)| ((*reason).to_string(), *n))
                .collect(),
        }
    }
}

/// The stderr line of a page with records: the total, `more` included.
pub fn warning(label: &str, page: u32, set: &ifpdf_render::Omissions) -> Option<String> {
    let total = set.total();
    (total > 0)
        .then(|| format!("Warning: render.omitted: {label}: page {page}: {total} objects left out"))
}

/// The stderr line of a run whose device draws no page: the file stays empty.
pub fn no_lines(device: &str) -> String {
    format!(
        "Warning: render.omitted: -s{}Omitted writes nothing for {device}: it draws no page",
        crate::PREFIX
    )
}

/// The records of a drawn page: the stderr line with their total and the line of the
/// `-s<PREFIX>Omitted` file of the run ([`super::exec::Report::omitted`]); `at` is the input's
/// index, its label and the page.
pub(super) fn records(
    report: &mut super::exec::Report,
    (index, label, page): (usize, &str, u32),
    set: &ifpdf_render::Omissions,
) -> Result<(), CliError> {
    report.warnings.extend(warning(label, page, set));
    match &mut report.omitted {
        Some(file) => file.page(index + 1, page, set),
        None => Ok(()),
    }
}

/// The file of `-s<PREFIX>Omitted`: created empty at the start of the run.
pub struct File {
    out: std::fs::File,
    path: String,
}

impl File {
    pub fn create(path: &str) -> Result<File, CliError> {
        let out = std::fs::File::create(path).map_err(|e| io_error(path, &e))?;
        Ok(File {
            out,
            path: path.to_string(),
        })
    }

    /// Appends the line of a drawn page and flushes it.
    pub fn page(
        &mut self,
        input: usize,
        page: u32,
        set: &ifpdf_render::Omissions,
    ) -> Result<(), CliError> {
        let line = serde_json::to_string(&PageLine::of(input, page, set))
            .map_err(|e| CliError::new("internal.encode", e.to_string()))?;
        writeln!(self.out, "{line}")
            .and_then(|()| self.out.flush())
            .map_err(|e| io_error(&self.path, &e))
    }
}

fn io_error(path: &str, error: &std::io::Error) -> CliError {
    CliError::new("output.write", format!("{path}: {error}"))
}

/// The JSON Schema of a line (`docs/guide/omitted-schema.json`).
pub fn schema() -> String {
    let schema = schemars::schema_for!(PageLine);
    let mut text = serde_json::to_string_pretty(&schema).unwrap_or_default();
    text.push('\n');
    text
}
