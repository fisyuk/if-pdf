//! Render keys of the gs command line on the CMYK raster devices (brief S1-78-P3, item 9,
//! item 10): switches → `ifpdf_render::Keys`. Of several switches of one name the last
//! wins, as gs does; the table (`switches.rs`) has refused every value this file does not
//! read.

use std::sync::Arc;

use ifpdf_color::{Intent, KeepCmyk, Kind, Overrides};
use ifpdf_content::Force;
use ifpdf_render::Keys;

use super::parse::{Switch, Value};
use super::raster::last;
use crate::CliError;

/// The keys of the command line: `-dFILTERIMAGE`, `-dFILTERTEXT`, `-dFILTERVECTOR`,
/// `-dNOTRANSPARENCY` (`true` — on, `false` — as without the key) and
/// `-dOverprint=/disable`.
pub(super) fn keys(switches: &[Switch]) -> Keys {
    let on = |name: &str| last(switches, name).is_some_and(|s| s.value == Value::Bool(true));
    Keys {
        force: Force {
            drop_vector: on("FILTERVECTOR"),
            drop_image: on("FILTERIMAGE"),
            drop_text: on("FILTERTEXT"),
            overprint_off: last(switches, "Overprint").and_then(|s| s.value.text())
                == Some("disable"),
            opaque: on("NOTRANSPARENCY"),
        },
        // The colour keys are read by `color`: they open files and can fail.
        color: None,
        // S1-123 I1: any value turns it on, `=false` and `=0` too, as gs.
        no_glyph_cache: last(switches, "NOCACHE").is_some(),
    }
}

/// The names of the keys by object kind: `-dVectorIntent`, `-sTextICCProfile`, ….
const KINDS: [(Kind, &str); 3] = [
    (Kind::Vector, "Vector"),
    (Kind::Text, "Text"),
    (Kind::Image, "Image"),
];

/// The colour keys of the command line (brief S1-78-P3, items 5, 6, 10):
/// `-dRenderIntent`, `-d{Vector,Text,Image}Intent` (0…3), `-d{…}BlackPt` (0, 1),
/// `-d{…}KPreserve` (0, 1, 2), `-s{…}ICCProfile` and `-sProofProfile`. Without any of them
/// — `None`. Another value is `switch.value`; a profile file that cannot be read is
/// `profile.read`, a proof profile the library cannot chain is `profile.class` (the
/// header of every profile file is checked before, `exec::profile`).
pub(super) fn color(switches: &[Switch]) -> Result<Option<Arc<Overrides>>, CliError> {
    let mut overrides = Overrides::default();
    overrides.intent = intent(switches, "RenderIntent")?;
    for (kind, prefix) in KINDS {
        let color = overrides.kind_mut(kind);
        color.intent = intent(switches, &format!("{prefix}Intent"))?;
        color.bpc = integer(switches, &format!("{prefix}BlackPt"), 1)?.map(|n| n == 1);
        color.keep = integer(switches, &format!("{prefix}KPreserve"), 2)?.map(|n| match n {
            1 => KeepCmyk::LcmsKOnly,
            2 => KeepCmyk::LcmsKPlane,
            _ => KeepCmyk::Off,
        });
        color.output = read(switches, &format!("{prefix}ICCProfile"))?;
    }
    overrides.proof = read(switches, "ProofProfile")?;
    if let (Some(proof), Some(switch)) = (&overrides.proof, last(switches, "ProofProfile"))
        && !ifpdf_color::proof_chains(proof)
    {
        return Err(CliError::new(
            "profile.class",
            format!(
                "{}: the profile cannot stand in the middle of a conversion",
                switch.raw
            ),
        ));
    }
    Ok((overrides != Overrides::default()).then(|| Arc::new(overrides)))
}

/// The last value of the switch `name`, an integer 0…`max`; another value is
/// `switch.value` (gs takes it with code 0: deliberate difference, item 10).
fn integer(switches: &[Switch], name: &str, max: i64) -> Result<Option<i64>, CliError> {
    let Some(switch) = last(switches, name) else {
        return Ok(None);
    };
    match switch.value {
        Value::Int(n) if (0..=max).contains(&n) => Ok(Some(n)),
        _ => Err(CliError::new(
            "switch.value",
            format!("{}: the value is an integer 0…{max}", switch.raw),
        )),
    }
}

fn intent(switches: &[Switch], name: &str) -> Result<Option<Intent>, CliError> {
    Ok(integer(switches, name, 3)?.map(|n| match n {
        0 => Intent::Perceptual,
        2 => Intent::Saturation,
        3 => Intent::AbsoluteColorimetric,
        _ => Intent::RelativeColorimetric,
    }))
}

/// The bytes of the file of the last switch `name`; the path as in the command line.
fn read(switches: &[Switch], name: &str) -> Result<Option<Arc<[u8]>>, CliError> {
    let Some(switch) = last(switches, name) else {
        return Ok(None);
    };
    let Some(path) = switch.value.text() else {
        return Ok(None);
    };
    std::fs::read(path)
        .map(|bytes| Some(Arc::from(bytes)))
        .map_err(|e| CliError::new("profile.read", format!("{}: {e}", switch.raw)))
}

/// The device link of the command line (brief S1-78-P3, item 7): the bytes of the file of
/// the last `-sDeviceLinkProfile`, `None` without the key. The header of the file is
/// checked before (`exec::profile`); a file the library does not take as a CMYK → CMYK
/// link is refused here, before any file is written: `profile.class`, `profile.space`,
/// or `profile.not_icc` when it cannot be read as a profile.
pub(super) fn device_link(switches: &[Switch]) -> Result<Option<Arc<[u8]>>, CliError> {
    let Some(bytes) = read(switches, "DeviceLinkProfile")? else {
        return Ok(None);
    };
    let raw = last(switches, "DeviceLinkProfile").map_or("", |switch| switch.raw.as_str());
    match ifpdf_render::device_link(&bytes) {
        Ok(_) => Ok(Some(bytes)),
        Err(error) => {
            let code = match error {
                ifpdf_render::DeviceLinkError::Class => "profile.class",
                ifpdf_render::DeviceLinkError::Space => "profile.space",
                _ => "profile.not_icc",
            };
            Err(CliError::new(code, format!("{raw}: {error}")))
        }
    }
}
