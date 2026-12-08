//! Devices of the gs mode (brief S1-47, R3): the table is data; the help and the tests are built
//! from it.

use crate::CliError;

/// The device family: the class of keys depends on it (R5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    /// CMYK: plates, composite, coverage.
    Cmyk,
    /// RGB.
    Rgb,
    /// Gray devices (brief P5b, item 6).
    Gray,
    /// `nullpage`, `-dNODISPLAY`: parsing and drawing without output.
    Null,
    Pdfwrite,
    /// `txtwrite` (brief S1-77): text extraction.
    Text,
}

/// A row of the table R3.
#[derive(Clone, Copy, Debug)]
pub struct Device {
    pub name: &'static str,
    pub family: Family,
    /// The S1-47 part that implements the device.
    pub landing: &'static str,
    /// The device runs now; otherwise `device.not_ready`.
    pub ready: bool,
    /// With `-d<PREFIX>Proof` before the first input — a print proof (brief P5a, R1); without it —
    /// output in the device colour space (brief S1-71 P2b).
    pub proof: bool,
    /// The output is a file with rewinding: it does not write to stdout (R2).
    pub seekable: bool,
    /// The resolution without `-r` (§2 A).
    pub dpi: u32,
}

const fn dev(name: &'static str, family: Family, landing: &'static str, seekable: bool) -> Device {
    let ready = matches!(
        family,
        Family::Null | Family::Pdfwrite | Family::Cmyk | Family::Rgb | Family::Gray | Family::Text
    );
    // Proof by key — all RGB and gray devices (P5a, P5b; S1-78 P5a).
    let proof = matches!(family, Family::Rgb | Family::Gray);
    // The `tiffscaled*` family: 600 dpi, as gs (brief S1-78 P5a, decision 3; measure p5_dev2).
    let dpi = match name.as_bytes() {
        b"inkcov" | b"ink_cov" => 75,
        b"tiffscaled8" | b"tiffscaled24" | b"tiffscaled32" => 600,
        // `tiffscaled` and `tiffscaled4` as their family (brief S1-78 P5b, decision 7).
        b"tiffscaled" | b"tiffscaled4" => 600,
        _ => 72,
    };
    Device {
        name,
        family,
        landing,
        ready,
        proof,
        seekable,
        dpi,
    }
}

/// The devices of the first version (R3).
pub const DEVICES: [Device; 29] = [
    dev("nullpage", Family::Null, "P1", false),
    dev("pdfwrite", Family::Pdfwrite, "P2", false),
    dev("tiffsep", Family::Cmyk, "P3", true),
    dev("tiff32nc", Family::Cmyk, "P3", true),
    dev("pamcmyk32", Family::Cmyk, "P3", false),
    dev("inkcov", Family::Cmyk, "P3", false),
    dev("ink_cov", Family::Cmyk, "P3", false),
    dev("png16m", Family::Rgb, "P5a", false),
    dev("pngalpha", Family::Rgb, "P5a", false),
    dev("png16malpha", Family::Rgb, "P5a", false),
    dev("jpeg", Family::Rgb, "P5b", false),
    dev("tiff24nc", Family::Rgb, "P5b", true),
    dev("pnggray", Family::Gray, "P5b", false),
    dev("jpeggray", Family::Gray, "P5b", false),
    dev("tiffgray", Family::Gray, "P5b", true),
    dev("tiff64nc", Family::Cmyk, "S1-78 P1", true),
    dev("psdcmyk", Family::Cmyk, "S1-78 P1", false),
    dev("psdcmyk16", Family::Cmyk, "S1-78 P1", false),
    dev("jpegcmyk", Family::Cmyk, "S1-78 P1", false),
    dev("tiffscaled32", Family::Cmyk, "S1-78 P2b", true),
    dev("txtwrite", Family::Text, "S1-77", false),
    dev("tiffscaled8", Family::Gray, "S1-78 P5a", true),
    dev("tiffscaled24", Family::Rgb, "S1-78 P5a", true),
    dev("tiffsep1", Family::Cmyk, "S1-78 P5b", true),
    dev("tiffscaled4", Family::Cmyk, "S1-78 P5b", true),
    dev("pbmraw", Family::Gray, "S1-78 P5b", false),
    dev("pngmono", Family::Gray, "S1-78 P5b", false),
    dev("pngmonod", Family::Gray, "S1-78 P5b", false),
    dev("tiffscaled", Family::Gray, "S1-78 P5b", true),
];

/// Notable gs devices that are absent (R3, the last row; queue lines).
pub const NOT_SUPPORTED: [&str; 12] = [
    "bbox",
    "tiff48nc",
    "png48",
    "png256",
    "psdrgb",
    "psdrgb16",
    "ps2write",
    "eps2write",
    "docxwrite",
    "pdfimage8",
    "pdfocr8",
    "xpswrite",
];

/// The list of device names of the first version for the error text.
pub fn supported() -> String {
    DEVICES
        .iter()
        .map(|d| d.name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The device by the name `-sDEVICE`: not in the table — `device.unsupported` (gs gives code 1 on
/// an
/// unknown device, §1).
pub fn find(name: &str) -> Result<&'static Device, CliError> {
    DEVICES.iter().find(|d| d.name == name).ok_or_else(|| {
        CliError::new(
            "device.unsupported",
            format!("device {name} is not supported; supported: {}", supported()),
        )
    })
}

/// `nullpage`; `-dNODISPLAY` gives it too (stronger than `-sDEVICE`: `Use.html`, measurement P1).
pub fn null() -> &'static Device {
    &DEVICES[0]
}

/// The device is in the table, but its part is ahead — `device.not_ready` (P1, step 4).
/// The eight RGB and grey devices run with `-d<PREFIX>Proof` (print proof) and without it
/// (output in the device colour space, brief S1-71 P2b).
pub fn ready(device: &Device) -> Result<(), CliError> {
    if device.ready {
        Ok(())
    } else {
        Err(CliError::new(
            "device.not_ready",
            format!("device {} is not available yet", device.name),
        ))
    }
}
