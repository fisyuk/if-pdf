//! Colourants are a first-class object (brief S1-27, R8, R9; principle 4).
//!
//! A colourant is a Separation (§8.6.6.4) with a type 2 tint transform (§7.10.3): `C0` is 'no
//! colourant' in the alternate colour space, `C1` is the alternate's values at tint 1. A set is
//! DeviceN (§8.6.6.5) with a DeviceCMYK alternate and a type 4 function (§7.10.5): k = 1 − ∏ᵢ (1 −
//! tᵢ·cᵢₖ); with a process member — NChannel (PDF 1.6).
use ifpdf_cos::Object;
use ifpdf_cos::write::content::number;

use crate::error::{Error, usage, within};
use crate::image::IccId;
use crate::pdf::{dict, name, num, nums};

/// A process colourant.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Process {
    Cyan,
    Magenta,
    Yellow,
    Black,
}

impl Process {
    pub fn name(self) -> &'static str {
        match self {
            Process::Cyan => "Cyan",
            Process::Magenta => "Magenta",
            Process::Yellow => "Yellow",
            Process::Black => "Black",
        }
    }

    /// CMYK of the colourant at tint 1.
    pub(crate) fn cmyk(self) -> [f64; 4] {
        match self {
            Process::Cyan => [1.0, 0.0, 0.0, 0.0],
            Process::Magenta => [0.0, 1.0, 0.0, 0.0],
            Process::Yellow => [0.0, 0.0, 1.0, 0.0],
            Process::Black => [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// Alternate of a spot colourant: values at tint 1.
#[derive(Clone, Debug, PartialEq)]
pub enum Alternate {
    Cmyk([f64; 4]),
    /// L*a*b* at D50: L 0…100, a and b in `[-128, 127]`.
    Lab([f64; 3]),
    Rgb([f64; 3]),
    Gray(f64),
    /// Space of a registry profile (`[/ICCBased s]`, R15): channel values 0…1 at
    /// tint 1, by the number of channels of the profile.
    Icc(IccId, Vec<f64>),
}

/// A colourant (R8).
#[derive(Clone, Debug, PartialEq)]
pub enum Ink {
    /// One process colourant: `[/Separation /Cyan /DeviceCMYK f]`.
    Process(Process),
    /// A spot colourant: `[/Separation /name alt f]`.
    Spot { name: String, alternate: Alternate },
    /// All colourants of the device.
    All,
    /// No colourant.
    None,
}

/// The D50 white point and the a, b range of the registry's Lab space (§8.6.5.4).
pub(crate) const LAB_WHITE: [f64; 3] = [0.9642, 1.0, 0.8249];
pub(crate) const LAB_RANGE: [f64; 4] = [-128.0, 127.0, -128.0, 127.0];

/// Names a spot colourant cannot carry: they have their own variants of [`Ink`].
const RESERVED: [&str; 6] = ["All", "None", "Cyan", "Magenta", "Yellow", "Black"];

/// The alternate space for comparing definitions (R8).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Alt {
    Device(&'static str),
    Lab {
        white: Vec<f64>,
        range: Vec<f64>,
    },
    /// `[/ICCBased s]`: the fingerprint of the profile bytes (`image::icc_digest`).
    Icc {
        digest: [u8; 32],
    },
}

/// The ICC alternate profile for a colourant definition: the number of channels and the
/// fingerprint.
#[derive(Clone, Copy, Debug)]
pub(crate) struct IccAlt {
    pub(crate) channels: u8,
    pub(crate) digest: [u8; 32],
}

/// A colourant definition: an alternate colour space and a type 2 function with `/N 1`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Def {
    pub(crate) alt: Alt,
    pub(crate) c0: Vec<f64>,
    pub(crate) c1: Vec<f64>,
}

impl Ink {
    /// Name of the colourant (the Separation component).
    pub fn name(&self) -> &str {
        match self {
            Ink::Process(process) => process.name(),
            Ink::Spot { name, .. } => name,
            Ink::All => "All",
            Ink::None => "None",
        }
    }

    /// Check (R8): the name of a spot colourant is not empty, ≤ 127 bytes (Annex C), not one of
    /// `All`, `None`,
    /// `Cyan`, `Magenta`, `Yellow`, `Black`, without byte 0; the alternate values are within
    /// the space.
    pub(crate) fn check(&self) -> Result<(), Error> {
        let Ink::Spot { name, alternate } = self else {
            return Ok(());
        };
        if name.is_empty() {
            return Err(usage("draw.ink_name", "spot colourant name is empty"));
        }
        if name.len() > 127 {
            return Err(usage(
                "draw.ink_name",
                format!(
                    "spot colourant name is longer than 127 bytes: {} bytes",
                    name.len()
                ),
            ));
        }
        if name.as_bytes().contains(&0) {
            return Err(usage("draw.ink_name", "byte 0 in the spot colourant name"));
        }
        if RESERVED.contains(&name.as_str()) {
            return Err(usage(
                "draw.ink_name",
                format!("spot colourant name {name} is taken: it has its own Ink variant"),
            ));
        }
        match alternate {
            Alternate::Cmyk(values) => {
                for value in values {
                    within(*value, 0.0, 1.0, "draw.color", "CMYK alternate")?;
                }
            }
            Alternate::Rgb(values) => {
                for value in values {
                    within(*value, 0.0, 1.0, "draw.color", "RGB alternate")?;
                }
            }
            Alternate::Gray(value) => {
                within(*value, 0.0, 1.0, "draw.color", "Gray alternate")?;
            }
            Alternate::Lab(values) => check_lab(values)?,
            Alternate::Icc(_, values) => {
                if values.is_empty() {
                    return Err(usage("draw.icc_channels", "ICC alternate without values"));
                }
                for value in values {
                    within(*value, 0.0, 1.0, "draw.color", "ICC alternate")?;
                }
            }
        }
        Ok(())
    }

    /// Definition: the alternate, `C0` is 'no colourant' in its space, `C1` is the
    /// values at tint 1 (R8). An ICC alternate is by the profile `icc` (registry): `C0` is the
    /// white paper of the profile space (GRAY 1, RGB 1 1 1, CMYK 0 0 0 0).
    pub(crate) fn def(&self, icc: Option<IccAlt>) -> Def {
        let cmyk = |c1: [f64; 4]| Def {
            alt: Alt::Device("DeviceCMYK"),
            c0: vec![0.0; 4],
            c1: c1.to_vec(),
        };
        match self {
            Ink::Process(process) => cmyk(process.cmyk()),
            Ink::All => cmyk([1.0; 4]),
            Ink::None => cmyk([0.0; 4]),
            Ink::Spot { alternate, .. } => match alternate {
                Alternate::Cmyk(values) => cmyk(*values),
                Alternate::Rgb(values) => Def {
                    alt: Alt::Device("DeviceRGB"),
                    c0: vec![1.0; 3],
                    c1: values.to_vec(),
                },
                Alternate::Gray(value) => Def {
                    alt: Alt::Device("DeviceGray"),
                    c0: vec![1.0],
                    c1: vec![*value],
                },
                Alternate::Lab(values) => Def {
                    alt: Alt::Lab {
                        white: LAB_WHITE.to_vec(),
                        range: LAB_RANGE.to_vec(),
                    },
                    c0: vec![100.0, 0.0, 0.0],
                    c1: values.to_vec(),
                },
                Alternate::Icc(_, values) => {
                    let IccAlt { channels, digest } = icc.unwrap_or(IccAlt {
                        channels: u8::try_from(values.len()).unwrap_or(u8::MAX),
                        digest: [0; 32],
                    });
                    Def {
                        alt: Alt::Icc { digest },
                        c0: if channels == 4 {
                            vec![0.0; 4]
                        } else {
                            vec![1.0; usize::from(channels)]
                        },
                        c1: values.clone(),
                    }
                }
            },
        }
    }

    /// CMYK at tint 1 for a set (R9); `None` means the alternate is not CMYK.
    pub(crate) fn cmyk(&self) -> Option<[f64; 4]> {
        match self {
            Ink::Process(process) => Some(process.cmyk()),
            Ink::Spot {
                alternate: Alternate::Cmyk(values),
                ..
            } => Some(*values),
            _ => None,
        }
    }
}

/// Lab: L 0…100, a and b in the `Range` of the registry's space.
pub(crate) fn check_lab(values: &[f64; 3]) -> Result<(), Error> {
    within(values[0], 0.0, 100.0, "draw.color", "Lab L*")?;
    within(
        values[1],
        LAB_RANGE[0],
        LAB_RANGE[1],
        "draw.color",
        "Lab a*",
    )?;
    within(
        values[2],
        LAB_RANGE[2],
        LAB_RANGE[3],
        "draw.color",
        "Lab b*",
    )?;
    Ok(())
}

impl Def {
    /// A type 2 tint transform (Tables 38, 40).
    pub(crate) fn function(&self) -> Result<Object, Error> {
        Ok(Object::Dict(dict(vec![
            ("FunctionType", Object::Int(2)),
            ("Domain", nums(&[0.0, 1.0])?),
            ("C0", nums(&self.c0)?),
            ("C1", nums(&self.c1)?),
            ("N", Object::Int(1)),
        ])?))
    }

    /// The same colourant: the same alternate and `C0`, `C1` to within 10⁻⁶ (R8).
    pub(crate) fn same(&self, other: &Def) -> bool {
        let close = |a: &[f64], b: &[f64]| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1e-6)
        };
        let alt = match (&self.alt, &other.alt) {
            (Alt::Device(a), Alt::Device(b)) => a == b,
            (
                Alt::Lab { white, range },
                Alt::Lab {
                    white: white2,
                    range: range2,
                },
            ) => close(white, white2) && close(range, range2),
            (Alt::Icc { digest }, Alt::Icc { digest: digest2 }) => digest == digest2,
            _ => false,
        };
        alt && close(&self.c0, &other.c0) && close(&self.c1, &other.c1)
    }

    /// The alternate in words for a warning.
    pub(crate) fn describe(&self) -> String {
        let alt = match &self.alt {
            Alt::Device(name) => (*name).to_string(),
            Alt::Lab { .. } => "Lab".to_string(),
            Alt::Icc { .. } => "ICCBased".to_string(),
        };
        format!("{alt} C0 {:?} C1 {:?}", self.c0, self.c1)
    }
}

/// The registry's Lab space: `[/Lab << /WhitePoint … /Range … >>]`.
pub(crate) fn lab_space() -> Result<Object, Error> {
    Ok(Object::Array(vec![
        name("Lab"),
        Object::Dict(dict(vec![
            ("WhitePoint", nums(&LAB_WHITE)?),
            ("Range", nums(&LAB_RANGE)?),
        ])?),
    ]))
}

/// The type 4 function program of a set (R9): inputs t₁…tₙ, outputs C, M, Y, K; k = 1 − ∏ᵢ (1 −
/// tᵢ·cᵢₖ) over the members with cᵢₖ ≠ 0. The text is deterministic, the numbers follow rule R3 (no
/// exponent).
pub(crate) fn program(members: &[[f64; 4]]) -> Result<Vec<u8>, Error> {
    let n = members.len();
    let mut tokens: Vec<Vec<u8>> = Vec::new();
    let word = |text: &str| text.as_bytes().to_vec();
    let number_token = |value: f64| -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        number(&mut out, value)?;
        Ok(out)
    };
    for k in 0..4 {
        let used: Vec<(usize, f64)> = members
            .iter()
            .enumerate()
            .filter_map(|(i, cmyk)| {
                let value = cmyk.get(k).copied().unwrap_or(0.0);
                (value != 0.0).then_some((i, value))
            })
            .collect();
        if used.is_empty() {
            tokens.push(word("0"));
            continue;
        }
        tokens.push(word("1"));
        for (i, coefficient) in used {
            // Above tᵢ: n − 1 − i inputs, k outputs and an accumulator.
            let depth = n - 1 - i + k + 1;
            tokens.push(number_token(depth as f64)?);
            tokens.push(word("index"));
            if coefficient != 1.0 {
                tokens.push(number_token(coefficient)?);
                tokens.push(word("mul"));
            }
            tokens.push(word("1"));
            tokens.push(word("exch"));
            tokens.push(word("sub"));
            tokens.push(word("mul"));
        }
        tokens.push(word("1"));
        tokens.push(word("exch"));
        tokens.push(word("sub"));
    }
    // Remove the inputs from under the four outputs.
    tokens.push(number_token((n + 4) as f64)?);
    tokens.push(word("4"));
    tokens.push(word("roll"));
    for _ in 0..n {
        tokens.push(word("pop"));
    }
    let mut out = vec![b'{'];
    let mut column = 1;
    for token in tokens {
        if column + 1 + token.len() > 120 {
            out.push(b'\n');
            column = 0;
        } else {
            out.push(b' ');
            column += 1;
        }
        column += token.len();
        out.extend_from_slice(&token);
    }
    out.extend_from_slice(b" }\n");
    Ok(out)
}

/// A tint 0…1 (R8).
pub(crate) fn check_tint(value: f64) -> Result<f64, Error> {
    within(value, 0.0, 1.0, "draw.color", "colourant tint")
}

/// A value for `/Domain` and `/Range` of a set: `[0 1]` per input or output.
pub(crate) fn unit_ranges(count: usize) -> Result<Object, Error> {
    let mut values = Vec::with_capacity(count * 2);
    for _ in 0..count {
        values.push(num(0.0)?);
        values.push(num(1.0)?);
    }
    Ok(Object::Array(values))
}
