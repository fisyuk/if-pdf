//! Device link of the finished process plates (brief S1-78-P3, п. 7;
//! `-sDeviceLinkProfile`): a printer's option outside ISO 32000-2, off by default. The
//! page is rendered to the output profile as without it; then every pixel (C, M, Y, K) of
//! the process plates goes through the link — an ICC profile of class `link`, CMYK → CMYK
//! (ICC.1:2022, 8.6). Spot plates do not change. A pixel whose four process samples are
//! all 0 is left as it is.
//!
//! The filter sits between the render and the downscale reducer: it changes render rows
//! in place and holds nothing.

use ifpdf_render::{DeviceLink, DeviceLinkError, Plates, Samples};

use crate::Error;

/// The link of `bytes`; a profile that is no CMYK → CMYK link is `separate.ticket`.
pub(crate) fn open(bytes: &[u8]) -> Result<DeviceLink, Error> {
    ifpdf_render::device_link(bytes)
        .map_err(|error| Error::new("separate.ticket", format!("device_link: {error}")))
}

fn internal(text: String) -> Error {
    Error::new("internal.encode", text)
}

fn failed(error: DeviceLinkError) -> Error {
    internal(format!("device link: {error}"))
}

/// Sends the process plates of `rows` through `link`, in place.
pub(crate) fn apply(link: &DeviceLink, rows: &mut Plates) -> Result<(), Error> {
    let [c, m, y, k, ..] = rows.planes.as_mut_slice() else {
        return Err(internal(format!(
            "device link: {} plates, four process plates expected",
            rows.planes.len()
        )));
    };
    match (
        &mut c.samples,
        &mut m.samples,
        &mut y.samples,
        &mut k.samples,
    ) {
        (Samples::U8(c), Samples::U8(m), Samples::U8(y), Samples::U8(k)) => {
            link.apply::<u8>([c, m, y, k]).map_err(failed)
        }
        (Samples::U16(c), Samples::U16(m), Samples::U16(y), Samples::U16(k)) => {
            link.apply::<u16>([c, m, y, k]).map_err(failed)
        }
        _ => Err(internal(
            "device link: process plates of different depths".to_string(),
        )),
    }
}
