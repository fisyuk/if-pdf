//! The ExtGState graphics state (brief S1-27, R10): overprint, overprint mode, transparency and
//! blend mode, soft mask. Overprint is a property of painting, not of a colourant: the defaults of
//! technical colourants are set by the operation ticket.
use ifpdf_cos::{Dict, Object};

use crate::canvas::GroupSpace;
use crate::draw::FormId;
use crate::error::{Error, usage, within};
use crate::pdf::{dict, name, num, nums};
use crate::version::Feature;

/// Blend mode (§11.3.5, Tables 136–137).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl Blend {
    /// Name of the mode in PDF.
    pub fn name(self) -> &'static str {
        match self {
            Blend::Normal => "Normal",
            Blend::Multiply => "Multiply",
            Blend::Screen => "Screen",
            Blend::Overlay => "Overlay",
            Blend::Darken => "Darken",
            Blend::Lighten => "Lighten",
            Blend::ColorDodge => "ColorDodge",
            Blend::ColorBurn => "ColorBurn",
            Blend::HardLight => "HardLight",
            Blend::SoftLight => "SoftLight",
            Blend::Difference => "Difference",
            Blend::Exclusion => "Exclusion",
            Blend::Hue => "Hue",
            Blend::Saturation => "Saturation",
            Blend::Color => "Color",
            Blend::Luminosity => "Luminosity",
        }
    }
}

/// ExtGState parameters (§8.4.5, Table 58); `None` means there is no key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GState {
    /// Overprint of fill and stroke: `/op` and `/OP`, both explicit.
    pub overprint: Option<(bool, bool)>,
    /// `/OPM`: 0 or 1.
    pub overprint_mode: Option<u8>,
    /// `/ca`, 0…1.
    pub fill_alpha: Option<f64>,
    /// `/CA`, 0…1.
    pub stroke_alpha: Option<f64>,
    /// `/BM`.
    pub blend: Option<Blend>,
}

impl GState {
    /// An ExtGState dictionary: the given keys in the order of Table 58 and the features for the
    /// version.
    pub(crate) fn dict(&self) -> Result<(Dict, Vec<Feature>), Error> {
        let mut pairs = vec![("Type", name("ExtGState"))];
        let mut features = Vec::new();
        if let Some((fill, stroke)) = self.overprint {
            pairs.push(("OP", Object::Bool(stroke)));
            pairs.push(("op", Object::Bool(fill)));
            features.push(Feature::FillOverprint);
        }
        if let Some(mode) = self.overprint_mode {
            if mode > 1 {
                return Err(usage(
                    "draw.state",
                    format!("/OPM {mode}: only 0 or 1 (Table 58)"),
                ));
            }
            pairs.push(("OPM", Object::Int(i64::from(mode))));
            features.push(Feature::OverprintMode);
        }
        if let Some(blend) = self.blend {
            pairs.push(("BM", name(blend.name())));
            features.push(Feature::Transparency);
        }
        if let Some(alpha) = self.stroke_alpha {
            within(alpha, 0.0, 1.0, "draw.state", "/CA")?;
            pairs.push(("CA", num(alpha)?));
            features.push(Feature::Transparency);
        }
        if let Some(alpha) = self.fill_alpha {
            within(alpha, 0.0, 1.0, "draw.state", "/ca")?;
            pairs.push(("ca", num(alpha)?));
            features.push(Feature::Transparency);
        }
        Ok((dict(pairs)?, features))
    }
}

/// Source of the soft mask values (`/S`, Table 144).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaskKind {
    Alpha,
    Luminosity,
}

/// Soft mask (§11.6.5, Table 144): the transparency group `group` is a form with `/Group`;
/// for `Luminosity` the group must have `/CS`, and `backdrop` (`/BC`) has the number of its
/// components; for `Alpha`, `/BC` is neither read nor set.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub kind: MaskKind,
    pub group: FormId,
    pub backdrop: Option<Vec<f64>>,
}

/// An ExtGState with `/SMask << /Type /Mask /S … /G … /BC … >>`; `group` is the form XObject and
/// its group (`None` — form XObjects without a group).
pub(crate) fn mask_dict(
    mask: &Mask,
    form: Object,
    group: Option<Option<(GroupSpace, usize)>>,
) -> Result<Dict, Error> {
    let Some(space) = group else {
        return Err(usage(
            "draw.mask_group",
            "soft mask group — a form without a transparency group (Table 144)",
        ));
    };
    let mut pairs = vec![
        ("Type", name("Mask")),
        (
            "S",
            name(match mask.kind {
                MaskKind::Alpha => "Alpha",
                MaskKind::Luminosity => "Luminosity",
            }),
        ),
        ("G", form),
    ];
    match (mask.kind, space, &mask.backdrop) {
        (MaskKind::Alpha, _, None) => {}
        (MaskKind::Alpha, _, Some(_)) => {
            return Err(usage(
                "draw.mask_group",
                "/BC of an Alpha mask is not read (Table 144)",
            ));
        }
        (MaskKind::Luminosity, None, _) => {
            return Err(usage(
                "draw.mask_group",
                "Luminosity mask group without /CS (Table 144: shall contain a CS entry)",
            ));
        }
        (MaskKind::Luminosity, Some(_), None) => {}
        (MaskKind::Luminosity, Some((space, components)), Some(values)) => {
            if values.len() != components {
                return Err(usage(
                    "draw.mask_group",
                    format!(
                        "/BC of {} numbers, /CS {} has {components} components",
                        values.len(),
                        space.label()
                    ),
                ));
            }
            for value in values {
                within(*value, 0.0, 1.0, "draw.mask_group", "/BC")?;
            }
            pairs.push(("BC", nums(values)?));
        }
    }
    dict(vec![
        ("Type", name("ExtGState")),
        ("SMask", Object::Dict(dict(pairs)?)),
    ])
}
