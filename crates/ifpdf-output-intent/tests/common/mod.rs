//! Common to the `ifpdf-output-intent` tests: a PDF by parts, profiles, a call of the `edit` API
//! and intents with explicit fields.
#![allow(dead_code)]

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_output_intent::{Change, Edited, Error, Info, Intent, Options, edit};
use serde_json::Value;

const ICC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/"
);
const PROFILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-color/profiles/");
const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/tests/fixtures/"
);

/// PSO Uncoated ISO12647 (basICColor): `prtr`, CMYK.
pub fn pso() -> Vec<u8> {
    std::fs::read(format!("{ICC}PSO_Uncoated_ISO12647_bas.ICC")).unwrap()
}

/// sRGB: `mntr`, RGB.
pub fn srgb() -> Vec<u8> {
    std::fs::read(format!("{PROFILES}sRGB.icc")).unwrap()
}

/// CGATS001: `scnr`, CMYK.
pub fn cgats() -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}CGATS001Compat-v2-micro.icc")).unwrap()
}

pub const PSO_INFO: &str = "PSO Uncoated ISO12647 (basICColor)";

/// PDF: catalog 1 with keys `extra`, pages 2, page 3 (`page` — its keys), then `objects` from
/// number 4; `trailer` — the trailer keys.
pub fn pdf_with(
    version: &str,
    extra: &str,
    page: &str,
    objects: &[Vec<u8>],
    trailer: &str,
) -> Vec<u8> {
    let mut builder = Builder::new(version);
    let mut bodies = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {extra}>>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> {page}>>")
            .into_bytes(),
    ];
    bodies.extend(objects.iter().cloned());
    let mut rows = vec![(0, Row::Free(65535))];
    for (index, body) in bodies.iter().enumerate() {
        let number = index as u32 + 1;
        let at = builder.obj(number, 0, body);
        rows.push((number, Row::At(at, 0)));
    }
    let xref = builder.table(
        &rows,
        &format!("/Size {} /Root 1 0 R {trailer}", bodies.len() + 1),
    );
    builder.startxref(xref);
    builder.0
}

pub fn pdf(extra: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    pdf_with("1.7", extra, "", objects, "")
}

/// A stream `<< {dict} /Length n >>` with the data as is.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// An intent dictionary `/S {s}` with `(Custom)`, `/Info` and the profile `profile`.
pub fn intent(s: &str, info: &str, profile: u32) -> Vec<u8> {
    format!(
        "<< /Type /OutputIntent /S /{s} /OutputConditionIdentifier (Custom) /Info ({info}) \
         /DestOutputProfile {profile} 0 R >>"
    )
    .into_bytes()
}

/// The text of the `FOGRA39` condition of the ICC registry
/// (https://registry.color.org/cmyk-registry/fogra39).
pub const FOGRA39_CONDITION: &str = "ISO 12647-2:2004 / Amd 1, Offset commercial and \
                                     specialty printing according to ISO 12647-2, paper \
                                     type 1 or 2 (gloss or matte coated offset, 115 g/m2), \
                                     screen frequency 60/cm";

/// `GTS_PDFX` `Custom` with the profile `profile`, `/Info` — its description.
pub fn described(profile: &[u8]) -> Intent<'_> {
    Intent {
        subtype: b"GTS_PDFX".to_vec(),
        profile: Some(profile),
        condition_identifier: "Custom".to_string(),
        condition: None,
        registry_name: None,
        info: Info::Description,
    }
}

/// Like [`described`], but `/Info` is `info`.
pub fn titled<'a>(profile: &'a [u8], info: &str) -> Intent<'a> {
    Intent {
        info: Info::Text(Some(info.to_string())),
        ..described(profile)
    }
}

/// `GTS_PDFX` `FOGRA39` with the built-in CMYK profile and ICC registry strings, `/Info` — the
/// profile description.
pub fn fogra39() -> Intent<'static> {
    Intent {
        subtype: b"GTS_PDFX".to_vec(),
        profile: Some(ifpdf_color::builtin_cmyk_profile()),
        condition_identifier: "FOGRA39".to_string(),
        condition: Some(FOGRA39_CONDITION.to_string()),
        registry_name: Some("http://www.color.org".to_string()),
        info: Info::Description,
    }
}

pub fn replace(intent: Intent<'_>) -> Options<'_> {
    Options {
        change: Change::Replace(intent),
    }
}

pub fn if_missing(intent: Intent<'_>) -> Options<'_> {
    Options {
        change: Change::IfMissing(intent),
    }
}

/// Remove the intents `/S {subtype}` (`None` — all).
pub fn remove(subtype: Option<&str>) -> Options<'static> {
    Options {
        change: Change::Remove(subtype.map(|s| s.as_bytes().to_vec())),
    }
}

/// The result of an API call.
pub type Run = Result<Edited, Error>;

/// An API call over a copy of the document.
pub fn run(options: Options, document: &[u8]) -> Run {
    edit(document.to_vec(), &options)
}

/// Warning codes.
pub fn warnings(run: &Run) -> Vec<String> {
    match run {
        Ok(edited) => edited
            .warnings
            .iter()
            .map(|(code, _)| code.to_string())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Error code.
pub fn error(run: &Run) -> String {
    match run {
        Err(error) => error.code.to_string(),
        Ok(edited) => panic!("no error: {:?}", edited.data),
    }
}

/// Output bytes.
pub fn edited(run: &Run) -> Vec<u8> {
    match run {
        Ok(edited) => edited.bytes.to_vec(),
        Err(error) => panic!("{error:?}"),
    }
}

/// The data as JSON, as in the report.
pub fn data(run: &Run) -> Value {
    match run {
        Ok(edited) => serde_json::to_value(&edited.data).unwrap(),
        Err(error) => panic!("{error:?}"),
    }
}
