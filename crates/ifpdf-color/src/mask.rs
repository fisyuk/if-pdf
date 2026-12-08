//! The gray of a soft mask (brief S1-20, R8; `research/27` §8.3).
//!
//! For the time of building the mask the content is converted to gray by the mask's own profiles,
//! not by the recipe profiles. The mask profiles are its own: built by the PostScript CMYK → RGB
//! formula and the measurement of the gs output (§8.3):
//! - **gray** is v4.2 `mntr`, PCS XYZ, white D50, `kTRC` gamma 1;
//! - **RGB** is a matrix with the Y row [`Y_ROW`], the curves are gamma 1;
//! - **CMYK** is `prtr`, A2B0 is `mft2` 4 → 3, grid 5⁴, linear curves; Y of a node is the
//!   PostScript formula, X and Z are from Y; B2A0 is `mft2` 3 → 4, grid 2, in all nodes (0, 0, 0,
//!   65308): by it lcms finds the black point for BPC.
//!
//! The conversion is an lcms link of 16 bits, `HIGHRESPRECALC | BLACKPOINTCOMPENSATION`, the intent
//! from the graphics state inside the mask group; the input u = ⌊f32(c)·65535⌋, the output v
//! becomes the mask value by path K (`m₁₆` = cv of path K from v, in an 8-bit buffer `m₁₆ ≫ 8`).
//! DeviceGray is the identity (the mask gray profile into itself).
//!
//! Beyond §8.3, by the measurement of step 3 (`docs/tasks/S1-20/measurements.md`, Z1):
//! - **ICCBased** is not by its own profile but by the mask Device profile by the number of
//!   components (1 is gray, 3 is RGB, 4 is CMYK), whatever the stream profile is;
//! - **Separation and DeviceN through the alternate**: the alternate colour by the mask Device
//!   profile, but by path C ([`Path::C`]), as outside a mask (`research/23` §5.3);
//! - **images**: a 16-bit link from b·257 and reduction to 8 bits, without path K
//!   ([`image_value`]); in the 16-bit compositor (S1-30, M2g) a 16-bit colour sample is the link as
//!   it is ([`image_value16`]).
//!
//! The profiles are one per process: they do not depend on the recipe and document profiles (§8.3).

use std::sync::{Arc, OnceLock};

use crate::iccw::{self, D50, Tag};
use crate::link::{Link, LinkError, LinkErrorKind, Model, Space};
use crate::quant::{Intent, path_c, path_k};

/// The Y row of the RGB mask matrix (§8.3). Origin — a measurement of the gs output: with these
/// numbers all the RGB rows of the Z1 measurement match, and each neighbour ±1/65536 (the
/// s15Fixed16 step of the profile) of any of the three components breaks at least one (the test
/// `y_row_neighbours_break_rgb`).
pub(crate) const Y_ROW: [f64; 3] = [0.311096, 0.625656, 0.063217];

/// The B2A0 output at K — the CMYK black point of the mask for BPC (§8.3: fitted to the gs output,
/// 65308 and 65309 give a full match).
pub(crate) const BLACK_K: u16 = 65308;

/// Y of a node of the PostScript conversion CMYK → RGB → Y (§8.3), in `f64`.
pub(crate) fn y_ps(c: f64, m: f64, y: f64, k: f64) -> f64 {
    let r = 1.0 - (c + k).min(1.0);
    let g = 1.0 - (m + k).min(1.0);
    let b = 1.0 - (y + k).min(1.0);
    Y_ROW[0] * r + Y_ROW[1] * g + Y_ROW[2] * b
}

/// The gray profile of the mask.
pub(crate) fn gray_bytes() -> Vec<u8> {
    iccw::profile(
        b"mntr",
        b"GRAY",
        b"XYZ ",
        &[
            Tag {
                sig: *b"wtpt",
                data: iccw::xyz(D50),
            },
            Tag {
                sig: *b"kTRC",
                data: iccw::curv_gamma(1.0),
            },
        ],
    )
}

/// The RGB profile of the mask with the Y row `y`. X and Z of the primaries do not affect gray
/// (§8.3); here — the rows of sRGB adapted to D50.
pub(crate) fn rgb_bytes(y: [f64; 3]) -> Vec<u8> {
    const X: [f64; 3] = [0.436075, 0.385065, 0.143080];
    const Z: [f64; 3] = [0.013932, 0.097104, 0.714173];
    let tags = [
        (*b"wtpt", iccw::xyz(D50)),
        (*b"rXYZ", iccw::xyz([X[0], y[0], Z[0]])),
        (*b"gXYZ", iccw::xyz([X[1], y[1], Z[1]])),
        (*b"bXYZ", iccw::xyz([X[2], y[2], Z[2]])),
        (*b"rTRC", iccw::curv_gamma(1.0)),
        (*b"gTRC", iccw::curv_gamma(1.0)),
        (*b"bTRC", iccw::curv_gamma(1.0)),
    ]
    .map(|(sig, data)| Tag { sig, data });
    iccw::profile(b"mntr", b"RGB ", b"XYZ ", &tags)
}

/// The CMYK profile of the mask: Y of a node — the PostScript formula; `black` — the B2A0 output at
/// K (`None` — without B2A0, a rollback).
pub(crate) fn cmyk_bytes(black: Option<u16>) -> Vec<u8> {
    let mut clut = Vec::with_capacity(625 * 3);
    let level = |i: usize| i as f64 / 4.0;
    for c in 0..5 {
        for m in 0..5 {
            for y in 0..5 {
                for k in 0..5 {
                    let base =
                        (32768.0 * y_ps(level(c), level(m), level(y), level(k)) + 0.5).floor();
                    let yy = (base as i64).clamp(0, 65535);
                    let x = ((D50[0] * yy as f64 + 0.5).floor() as i64).clamp(0, 65535);
                    let z = ((D50[2] * yy as f64 + 0.5).floor() as i64).clamp(0, 65535);
                    clut.extend([x as u16, yy as u16, z as u16]);
                }
            }
        }
    }
    let mut tags = vec![
        Tag {
            sig: *b"wtpt",
            data: iccw::xyz(D50),
        },
        Tag {
            sig: *b"A2B0",
            data: iccw::mft2(4, 3, 5, &clut),
        },
    ];
    if let Some(k) = black {
        let node = [0, 0, 0, k];
        let b2a: Vec<u16> = (0..8).flat_map(|_| node).collect();
        tags.push(Tag {
            sig: *b"B2A0",
            data: iccw::mft2(3, 4, 2, &b2a),
        });
    }
    iccw::profile(b"prtr", b"CMYK", b"XYZ ", &tags)
}

const INTENTS: [Intent; 4] = [
    Intent::Perceptual,
    Intent::RelativeColorimetric,
    Intent::Saturation,
    Intent::AbsoluteColorimetric,
];

fn intent_index(intent: Intent) -> usize {
    INTENTS.iter().position(|&i| i == intent).unwrap_or(1)
}

/// The mask profiles and the links between them by intent (`OnceLock`, outside the page count, as
/// the S1-15 default links): the source is gray, RGB, CMYK or Lab, the destination is the mask gray
/// or the internal profile of a nested isolated group with `/CS` (`research/27` §18.3 item 5). The
/// stream profiles have no links of their own: ICCBased goes by a Device link by the number of
/// components (measurement of step 3).
pub struct MaskProfiles {
    gray: Space,
    rgb: Space,
    cmyk: Space,
    lab: Space,
    identity: Link,
    /// Source (4) × destination (gray, RGB, CMYK) × intent (4).
    links: [OnceLock<Result<Link, LinkError>>; 48],
}

impl MaskProfiles {
    pub(crate) fn build(
        gray: Vec<u8>,
        rgb: Vec<u8>,
        cmyk: Vec<u8>,
    ) -> Result<MaskProfiles, LinkError> {
        let gray = Space::from_bytes(Arc::from(gray))?;
        let rgb = Space::from_bytes(Arc::from(rgb))?;
        let cmyk = Space::from_bytes(Arc::from(cmyk))?;
        let identity = Link::new(&gray, &gray, Intent::RelativeColorimetric)?;
        Ok(MaskProfiles {
            gray,
            rgb,
            cmyk,
            lab: Space::lab(),
            identity,
            links: std::array::from_fn(|_| OnceLock::new()),
        })
    }

    /// The mask gray profile is the destination of all mask links.
    pub fn gray(&self) -> &Space {
        &self.gray
    }

    /// The mask RGB profile (instead of the recipe DeviceRGB profile).
    pub fn rgb(&self) -> &Space {
        &self.rgb
    }

    /// The mask CMYK profile (instead of the recipe DeviceCMYK profile).
    pub fn cmyk(&self) -> &Space {
        &self.cmyk
    }

    /// The internal profile of a model (Lab is the built-in Lab D50).
    pub fn space(&self, model: Model) -> &Space {
        match model {
            Model::Gray => &self.gray,
            Model::Rgb => &self.rgb,
            Model::Cmyk => &self.cmyk,
            Model::Lab => &self.lab,
        }
    }

    /// The link into the mask gray with an intent: DeviceGray is the identity, DeviceRGB and
    /// DeviceCMYK by the mask profiles, Lab by the built-in Lab D50 (the input is `research/23`
    /// §4.3). ICCBased by the link of the Device model with the same number of components
    /// (measurement of step 3), Separation and DeviceN by the link of the alternate space.
    pub fn device(&self, model: Model, intent: Intent) -> Result<&Link, LinkError> {
        self.link(model, Model::Gray, intent)
    }

    /// The link of the internal profile `from` into the internal profile `to` (gray, RGB or CMYK)
    /// with the intent and BPC: the colour in a nested mask group and the conversion of its buffer
    /// (`research/27` §18.3 item 5) by the state intent at the group's `Do` (ISO 32000-2 §11.6.6;
    /// brief S1-50, Ts4m). One model is the identity.
    pub fn link(&self, from: Model, to: Model, intent: Intent) -> Result<&Link, LinkError> {
        if from == to {
            return Ok(&self.identity);
        }
        let row = match from {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
            Model::Lab => 3,
        };
        let column = match to {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
            Model::Lab => {
                return Err(LinkError::new(
                    LinkErrorKind::Usage,
                    "mask link: Lab is not a destination",
                ));
            }
        };
        let slot = (row * 3 + column) * 4 + intent_index(intent);
        let Some(cell) = self.links.get(slot) else {
            return Err(LinkError::new(LinkErrorKind::Usage, "mask link"));
        };
        cell.get_or_init(|| Link::new(self.space(from), self.space(to), intent))
            .as_ref()
            .map_err(Clone::clone)
    }
}

/// The mask profiles of the process: built once.
pub fn profiles() -> Result<&'static MaskProfiles, LinkError> {
    static PROFILES: OnceLock<Result<MaskProfiles, LinkError>> = OnceLock::new();
    PROFILES
        .get_or_init(|| {
            MaskProfiles::build(gray_bytes(), rgb_bytes(Y_ROW), cmyk_bytes(Some(BLACK_K)))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The path from the link output v to the mask value (`research/23` §5.2, §5.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Path {
    /// Colour in an ICC space (Device*, ICCBased, Lab): frac = (v ≫ 1) − (v ≫ 13).
    K,
    /// The alternate space of Separation and DeviceN (through the function):
    /// frac = ⌊v·32760/65535 + ½⌋ (measurement of step 3, `measurements.md`).
    C,
}

fn through(link: &Link, u: &[u16]) -> Result<u16, LinkError> {
    let mut v = [0u16; 1];
    if link.channels().1 != 1 {
        return Err(LinkError::new(
            LinkErrorKind::Usage,
            "mask link is not to gray",
        ));
    }
    link.apply(u, &mut v)?;
    Ok(v[0])
}

/// The mask value `m₁₆` of a fill (and stroke, shading) for the input u (by the link channels; u =
/// ⌊f32(c)·65535⌋, for Lab `research/23` §4.3): v = link(u), then the path `path` (§8.3). In an
/// 8-bit mask buffer `m₁₆ ≫ 8`.
pub fn value(link: &Link, u: &[u16], path: Path) -> Result<u16, LinkError> {
    let v = through(link, u)?;
    Ok(match path {
        Path::K => path_k(v),
        Path::C => path_c(v),
    })
}

/// The 8-bit mask value from an 8-bit image sample (measurement of step 3: ramps and random RGB and
/// CMYK, `measurements.md`): v = link(b·257) in 16 bits, the value is ⌊(v·65281 + 2²³) / 2²⁴⌋, not
/// path K. Images in masks are drawn by step 5 (S1-17).
pub fn image_value(link: &Link, samples: &[u8]) -> Result<u8, LinkError> {
    let u: Vec<u16> = samples.iter().map(|&b| crate::group::widen(b)).collect();
    Ok(crate::group::narrow(through(link, &u)?))
}

/// The mask value of the 16-bit compositor from a 16-bit sample of a colour image (brief S1-30, R3;
/// measurement M2g, `docs/tasks/S1-30/measurements.md`): link(s) by 16-bit formats as they are,
/// without path K and without reduction. From an 8-bit sample at 16 bits it is 257·[`image_value`]
/// (the same measurement).
pub fn image_value16(link: &Link, samples: &[u16]) -> Result<u16, LinkError> {
    through(link, samples)
}

#[cfg(test)]
mod tests;
