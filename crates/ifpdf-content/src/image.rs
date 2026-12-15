//! An image: an XObject or an inline one (§8.9). The data is not unpacked.
//!
//! The dictionary is checked by the table R3 of brief S1-17 and the measurements M8 (`research/24`
//! §8): a kind that gs complains about is `repair` (G), a kind outside the standard where gs is
//! silent is `content` (class 2). An image that gs does not draw is not drawn here either; the rest
//! goes with the gs values ('draft'). The kinds that are not visible without data, and the
//! unmeasured ones, belong to `ifpdf-image`.
use std::ops::Range;
use std::sync::Arc;

use ifpdf_model::{Name, Object};

use crate::color::{ColorSpace, Src};
use crate::events::Span;

/// The masks of an image (§8.9.6).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Masks {
    /// `/ImageMask true`: a stencil mask in the fill colour.
    pub stencil: bool,
    /// `/Mask` as an array: a colour key mask.
    pub color_key: bool,
    /// `/Mask` as a stream: an explicit mask.
    pub explicit: bool,
    /// `/SMask` or `/SMaskInData`.
    pub soft: bool,
}

/// An image to draw.
#[derive(Clone, Debug)]
pub struct Image {
    /// The dictionary: the XObject stream, or the dictionary of an inline image (`BI … ID`, the
    /// keys as in the file).
    pub dict: Src,
    /// The space; `None` for a stencil mask and for a JPX without `/ColorSpace`.
    pub space: Option<Arc<ColorSpace>>,
    pub width: f64,
    pub height: f64,
    pub bits: Option<i64>,
    pub masks: Masks,
    /// The filters in order, the names as in the file (for an inline image, with the
    /// abbreviations); a shared `/Filter` object is one list per run.
    pub filters: Arc<[Name]>,
    /// The census features by filter, once per list (final re-check of the diff review, B1).
    pub(crate) filter_features: Arc<[crate::census::Feature]>,
    pub decode: bool,
    pub interpolate: bool,
    /// The data of an inline image: from the byte after `ID` and the white-space to `EI`.
    pub data: Option<Span>,
    /// The space is the shared `Arc` of the run (an image XObject, a `/ColorSpace` resource of the
    /// inline image), not one parsed from the inline image dictionary at this `BI`.
    pub(crate) shared_space: bool,
    /// The space is written in the inline image dictionary as an array, not as a family or a
    /// `/ColorSpace` resource name (brief S1-201, D1, I1): ISO 32000-2 §8.9.7 allows only a device
    /// space, an Indexed over one or a resource name there.
    pub(crate) written_space: bool,
    /// The bytes of the content stream of the inline image and the segment of its data in them: a
    /// slice without a copy (brief S1-17, R2).
    pub(crate) inline_bytes: Option<(Arc<[u8]>, Range<usize>)>,
    /// The kinds of the dictionary (R3): written at every drawing.
    pub(crate) notes: Arc<[DictNote]>,
    /// gs does not draw the image (kind G 'not drawn').
    pub(crate) skip: Skip,
    /// The space is an `/Indexed` whose table is shorter than (hival + 1)·m bytes, drawn as gs
    /// draws it (brief S1-148, D7): [`Image::short_table`].
    pub(crate) short_table: bool,
    /// A JPX without `/ColorSpace`: the `/DefaultRGB` of the stream where the image is drawn
    /// (§8.6.5.6); the renderer takes it instead of DeviceRGB for `colr` 18, not for `colr` 16
    /// (measurement Sh0.6, brief S1-34, R10). `None` means no replacement.
    pub default_rgb: Option<Arc<ColorSpace>>,
    /// A JPX without `/ColorSpace`: the `/DefaultCMYK` of the stream; the renderer takes it instead
    /// of DeviceCMYK for `colr` 12 (brief S1-49, part 2, step 0: `jpx_k_*`). `None` means no
    /// replacement.
    pub default_cmyk: Option<Arc<ColorSpace>>,
    /// A JPX without `/ColorSpace`: the `/DefaultGray` of the stream (§8.6.5.6); the renderer takes
    /// it instead of the DeviceGray that ISO 32000-2 §7.4.9 selects for 1 channel without a
    /// supported `colr` box (brief S1-172, D2). gs does not apply `/DefaultGray` to `colr` 17
    /// (`jpx_g_*`), the enumerated grey space: there it is not taken. `None` means no replacement.
    pub gray_default_space: Option<Arc<ColorSpace>>,
    /// `space` is the replacement of the `/ColorSpace` DeviceGray, DeviceRGB or DeviceCMYK of the
    /// dictionary by the `/Default*` of the stream (ISO 32000-2 §8.6.5.6); here it is the declared
    /// Device space: the default `/Decode` is that of it, [0 1] (Table 90), not by the `/Range` of
    /// the ICCBased replacement (brief S1-34, R10).
    pub declared_device: Option<ColorSpace>,
    /// Rule I (brief S1-96 P2): the data of an unfiltered inline image whose first `EI` comes
    /// before its W·H bytes, read past that `EI` as Ghostscript draws it (`content::past_ei`). A
    /// reader that writes the data back (conversion, downsampling) keeps such an image as before:
    /// its own data is shorter than its size.
    pub past_ei: bool,
}

/// Whether gs draws an image with the dictionary kind: by the measurement M8, gs finds some kinds
/// before the space is set (no colourant), some after (there is a colourant on `tiffsep`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Skip {
    #[default]
    No,
    /// The space is registered, there is no drawing.
    Paint,
    /// Neither a space nor a drawing.
    All,
}

impl Image {
    pub fn inline(&self) -> bool {
        matches!(self.dict, Src::Inline(_))
    }

    /// Whether the image's space is an `/Indexed` whose table is shorter than (hival + 1)·m bytes
    /// (ISO 32000-2 §8.6.6.3) and the image is drawn as Ghostscript draws it, the missing bytes
    /// read as 0, with the note `pdf.gs_repair` (brief S1-148, D7). Elsewhere such a table is
    /// refused.
    pub fn short_table(&self) -> bool {
        self.short_table
    }

    /// The data of an inline image is a slice of the content stream, from the byte after `ID` to
    /// `EI`; for an XObject, `None`.
    pub fn inline_data(&self) -> Option<&[u8]> {
        let (bytes, range) = self.inline_bytes.as_ref()?;
        bytes.get(range.clone())
    }
}

/// A note of an image dictionary and its kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DictNote {
    pub kind: NoteKind,
    pub text: String,
}

/// The kind of a [`DictNote`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoteKind {
    /// Class G, refusing (`Run::repair`).
    Repair,
    /// Class G drawn as gs draws it (`Run::drawn_repair`).
    DrawnRepair,
    /// Class G drawn as gs draws it, which gs stops on under `-dPDFSTOPONERROR`
    /// (`Run::stop_repair`).
    StopRepair,
    /// Class 2 (`pdf.content`).
    Content,
    /// Class 1≠ (`pdf.gs_reading`).
    Reading,
}

/// The values of the dictionary keys after dereferencing; arrays by elements (`None` means not a
/// number).
#[derive(Default)]
pub(crate) struct DictKeys<'o> {
    pub width: Option<&'o Object>,
    pub height: Option<&'o Object>,
    pub bits: Option<&'o Object>,
    pub decode: Option<Vec<Option<f64>>>,
    /// `/Mask` as an array.
    pub key: Option<Vec<Option<f64>>>,
    pub intent: Option<&'o Object>,
    pub interpolate: Option<&'o Object>,
    /// Key abbreviations in an XObject (E13).
    pub abbreviated: Vec<&'static str>,
}

/// The check result: the values that gs takes, the kinds and the 'not drawn' flag.
pub(crate) struct Checked {
    pub width: f64,
    pub height: f64,
    pub bits: Option<i64>,
    pub notes: Vec<DictNote>,
    pub skip: Skip,
}

/// An image description suitable for the check.
pub(crate) struct Shape {
    /// The stencil mask after the rule E8, E9.
    pub stencil: bool,
    /// The components of a space; `None` means unknown (JPX without `/ColorSpace`).
    pub components: Option<usize>,
    /// The last filter is `JPXDecode`: the bit depth and the space come from the file.
    pub jpx: bool,
}

const INTENTS: [&[u8]; 4] = [
    b"AbsoluteColorimetric",
    b"RelativeColorimetric",
    b"Saturation",
    b"Perceptual",
];

/// The dictionary check by the table R3 (M8). The sizes: `None` at a key means the caller has
/// already refused ('no /Width').
pub(crate) fn check_dict(keys: &DictKeys<'_>, shape: &Shape) -> Checked {
    let mut notes = Vec::new();
    let mut skip = Skip::No;
    // A kind 'after the space' does not cancel a kind 'before it'.
    let paint_off = |skip: &mut Skip| {
        if *skip == Skip::No {
            *skip = Skip::Paint;
        }
    };
    let repair = |notes: &mut Vec<DictNote>, text: String| {
        notes.push(DictNote {
            kind: NoteKind::Repair,
            text,
        })
    };
    let content = |notes: &mut Vec<DictNote>, text: String| {
        notes.push(DictNote {
            kind: NoteKind::Content,
            text,
        })
    };
    for short in &keys.abbreviated {
        repair(
            &mut notes,
            format!("abbreviation /{short} in an image XObject dictionary: accepted (E13)"),
        );
    }
    let size = |value: Option<&Object>, what: &str, notes: &mut Vec<DictNote>| -> f64 {
        let Some(number) = value.and_then(crate::read::number) else {
            return 0.0;
        };
        if number < 0.0 {
            // 0 is taken: there is no drawing after the space is set (SG8).
            repair(notes, format!("negative /{what}: 0 is taken (M8)"));
            return 0.0;
        }
        let whole = number.trunc();
        let fraction = number - whole;
        if fraction >= 0.5 {
            repair(
                notes,
                format!(
                    "fractional /{what} with a fraction of at least 0.5: the integer part is taken (E6)"
                ),
            );
        } else if fraction > 0.0 {
            content(
                notes,
                format!("fractional /{what}: the integer part is taken (M8, class 2)"),
            );
        }
        whole
    };
    let width = size(keys.width, "Width", &mut notes);
    let height = size(keys.height, "Height", &mut notes);
    let mut bits = None;
    if shape.stencil {
        match keys.bits {
            None => bits = Some(1),
            Some(object) => match crate::read::number(object) {
                Some(1.0) => bits = Some(1),
                _ => {
                    repair(
                        &mut notes,
                        "ImageMask with /BitsPerComponent other than 1: not drawn (E7)".into(),
                    );
                    skip = Skip::All;
                }
            },
        }
    } else {
        match keys.bits {
            None if shape.jpx => {}
            None => {
                content(
                    &mut notes,
                    "no /BitsPerComponent: 1 is taken (E15, class 2)".into(),
                );
                bits = Some(1);
            }
            Some(object) => {
                let value = crate::read::number(object);
                match value {
                    Some(v) if [1.0, 2.0, 4.0, 8.0, 16.0].contains(&v) => {
                        if matches!(object, Object::Real(_)) {
                            repair(
                                &mut notes,
                                "/BitsPerComponent written as a fraction (M8)".into(),
                            );
                        }
                        bits = Some(v as i64);
                    }
                    _ if shape.jpx => {}
                    _ => {
                        repair(
                            &mut notes,
                            "/BitsPerComponent is not one of 1, 2, 4, 8, 16: not drawn (E4)".into(),
                        );
                        skip = Skip::All;
                    }
                }
            }
        }
    }
    let pairs = shape.components;
    if let Some(decode) = &keys.decode {
        if decode.iter().any(Option::is_none) {
            repair(
                &mut notes,
                "/Decode with a non-number: not drawn (M8)".into(),
            );
            paint_off(&mut skip);
        } else if decode.len() % 2 == 0
            && let Some(n) = pairs
        {
            if decode.len() < 2 * n {
                content(
                    &mut notes,
                    "/Decode shorter than 2·n: the missing pairs are [0 1] (E11, class 2)".into(),
                );
            } else if decode.len() > 2 * n {
                content(
                    &mut notes,
                    "/Decode longer than 2·n: the extra has no effect (M8, class 2)".into(),
                );
            }
        }
    }
    if let Some(key) = &keys.key
        && let Some(n) = pairs
        && !shape.stencil
    {
        let numbers: Vec<f64> = key.iter().map(|v| v.unwrap_or(f64::NAN)).collect();
        let max = bits.map(|b| ((1u64 << b.clamp(1, 16)) - 1) as f64);
        if numbers.iter().any(|v| *v < 0.0) {
            repair(
                &mut notes,
                "/Mask with a negative number: not drawn (M8)".into(),
            );
            paint_off(&mut skip);
        } else if numbers.len() < 2 * n {
            content(
                &mut notes,
                "/Mask shorter than 2·n: the key has no effect (M8, class 2)".into(),
            );
        } else if numbers.len() == 2 * n {
            if numbers.iter().any(|v| v.fract() != 0.0) {
                repair(&mut notes, "/Mask with a fractional number (M16)".into());
            }
            if let Some(max) = max
                && numbers.iter().any(|v| (*v + 0.5).trunc() > max)
            {
                repair(
                    &mut notes,
                    "/Mask with a number above 2^bpc − 1 (M15, M19, M20, M24)".into(),
                );
            }
            if numbers
                .chunks(2)
                .any(|pair| matches!(pair, [min, max] if (min + 0.5).trunc() > (max + 0.5).trunc()))
            {
                content(
                    &mut notes,
                    "/Mask: min is greater than max: the key has no effect (M14, class 2)".into(),
                );
            }
        }
    }
    match keys.intent {
        None => {}
        Some(Object::Name(name)) if INTENTS.contains(&name.as_bytes()) => {}
        Some(Object::Name(_)) => content(
            &mut notes,
            "/Intent is an unknown name: RelativeColorimetric (ISO 32000-2 §8.6.5.8)".into(),
        ),
        Some(_) => {
            repair(&mut notes, "/Intent is not a name: not drawn (M8)".into());
            skip = Skip::All;
        }
    }
    if let Some(object) = keys.interpolate
        && !matches!(object, Object::Bool(_))
    {
        repair(
            &mut notes,
            "/Interpolate is not a boolean: not drawn (M8)".into(),
        );
        skip = Skip::All;
    }
    Checked {
        width,
        height,
        bits,
        notes,
        skip,
    }
}
