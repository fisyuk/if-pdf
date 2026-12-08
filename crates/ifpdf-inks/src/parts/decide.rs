//! Target values of places and refusals (brief S1-68, step 3; `design.md` §5–§7): for a place field
//! (`op`, `OP`, `OPM`) — one value T equal to the requested one where the side is selected, and to
//! the current one where it is not; no such T — `parts.context`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::Span;
use ifpdf_model::{Document, ObjId, Object};
use schemars::JsonSchema;
use serde::Serialize;

use super::color::{ColorVal, DEFAULT_CMYK, DEFAULT_GRAY, Defs, SideColor, number};
use super::meter::{Meter, NODE, grown, sort_scratch};
use super::pass::{
    Collected, Decode, Eff, Holder, ImageObj, KeyInfo, Place, PlaceKey, Record, leaf,
};
use super::{Definition, NewColor, Rule, Side, Tint, plus_zero};
use crate::{Error, Warning};

/// `ExtGState` keys that the record writes: `None` — no key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Vals {
    /// `/OP`.
    pub stroke: Option<bool>,
    /// `/op`.
    pub fill: Option<bool>,
    /// `/OPM`.
    pub mode: Option<u8>,
}

/// The way of writing a place (`design.md` §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    /// `q /pdfeN gs <place> Q`.
    Wrap,
    /// `/pdfeN gs <place> /pdfeM gs`.
    Insert,
}

/// Edit of a place.
#[derive(Clone, Debug)]
pub(crate) struct Edit {
    pub stream: ObjId,
    pub spans: Vec<Span>,
    pub method: Method,
    pub set: Vals,
    /// Restoring the former values (only for an insertion).
    pub restore: Option<Vals>,
    pub holders: BTreeSet<Holder>,
    /// New colour of the fill and stroke side (P2, `design.md` §6a).
    pub colors: [Option<ColorVal>; 2],
    /// Restoring the former colour of the sides (only for an insertion).
    pub backs: [Option<Box<[u8]>>; 2],
}

/// The count of the parts of a side for a rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct SideCount {
    /// The executions of parts selected.
    pub selected: u64,
    /// Of them with an edit.
    pub edited: u64,
    /// Of them already with the needed value.
    pub already: u64,
}

/// The report of a rule: by sides.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct RuleReport {
    pub sides: BTreeMap<Side, SideCount>,
}

/// The report of the plan (`design.md` §4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct Report {
    pub rules: Vec<RuleReport>,
    /// All executions of parts.
    pub parts: u64,
    /// Not taken because of `Layers::Visible` and the drawings of a glyph at `Tr` 3.
    pub hidden: u64,
    /// The drawings in the groups of soft masks.
    pub masks: u64,
    /// The drawings in the cells of tiling patterns and of fills with a tiling pattern.
    pub cells: u64,
    /// What is not executed in printing: the `Do` of a form without entering the form, the shows of
    /// a hidden Type 3.
    pub unreached: u64,
    /// New `ExtGState` objects.
    pub new_states: usize,
    /// New space objects: Separation (P2) and Indexed arrays (P3).
    pub new_spaces: usize,
    /// The images with a new `/ColorSpace` (P3).
    pub images: usize,
    /// The edited streams.
    pub streams: usize,
    /// The different keys of parts 'side, colour, `visible`' (the work of the rules is the keys ×
    /// the rules).
    pub keys: usize,
}

/// The Indexed table of the input as is: the same indirect stream object or the same string bytes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Table {
    Ref(ObjId),
    Str(Box<[u8]>),
}

/// New space of an image object (`design.md` §6b).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ImageSpace {
    /// `[/Indexed /DeviceCMYK hival <table>]` (`CmykFromGray`, T21).
    Cmyk { hival: u8, table: Box<[u8]> },
    /// The target Separation is the definition object (the same as for the vector parts).
    Sep { def: u32 },
    /// `[/Indexed <target Separation> hival <input table>]`.
    IndexedSep { def: u32, hival: u8, table: Table },
}

/// Edit of an image object dictionary: the new `/ColorSpace`; `drop_decode` — `/Decode` is folded
/// into the table and removed.
#[derive(Clone, Debug)]
pub(crate) struct ImageEdit {
    pub id: ObjId,
    pub space: ImageSpace,
    pub drop_decode: bool,
    /// Pages that draw the object (`ImageObj::pages`).
    pub pages: Vec<usize>,
    /// Forms that draw the object (`ImageObj::forms`), ascending.
    pub forms: Vec<ObjId>,
}

/// Decompression budget of an Indexed table (`design.md` §6b).
pub(crate) const TABLE_BUDGET: usize = 4096;

/// Result of the decision.
pub(crate) struct Decided {
    pub edits: Vec<Edit>,
    pub images: Vec<ImageEdit>,
    pub defs: Defs,
    pub report: Report,
    pub warnings: Vec<Warning>,
}

fn context(key: PlaceKey, text: &str) -> Error {
    let error = Error::new("parts.context", text.to_string());
    match key {
        Some((id, _)) => error.at(id),
        None => error,
    }
}

/// One value for all executions: `Err` — there is more than one.
fn merge<T: PartialEq + Copy>(slot: &mut Option<T>, value: T) -> Result<(), ()> {
    match slot {
        Some(old) if *old != value => Err(()),
        _ => {
            *slot = Some(value);
            Ok(())
        }
    }
}

/// The field of one side of a record: the requested one (selected with `overprint`) or the current
/// one.
fn want(keys: &[KeyInfo], key: Option<u32>, current: bool) -> Option<(bool, &KeyInfo)> {
    let info = keys.get(key? as usize)?;
    Some((info.overprint.unwrap_or(current), info))
}

fn color_error(key: PlaceKey, text: &str) -> Error {
    let error = Error::new("parts.color", text.to_string());
    match key {
        Some((id, _)) => error.at(id),
        None => error,
    }
}

/// Numbers of the `New` definitions of the rules by name: `None` — the number is not written
/// exactly.
type News = BTreeMap<Vec<u8>, Option<u32>>;

/// Target colour of the selected part (`design.md` §6a): cannot be written exactly — `parts.color`.
fn target(
    new: &NewColor,
    color: &SideColor,
    defs: &Defs,
    news: &News,
    key: PlaceKey,
) -> Result<ColorVal, Error> {
    let exact = |bits: u32| {
        number(bits).map(|_| bits).ok_or_else(|| {
            color_error(
                key,
                "the number of the new colour does not read back to the same f32",
            )
        })
    };
    match new {
        NewColor::Gray(v) => {
            if color.defaults & DEFAULT_GRAY != 0 {
                return Err(color_error(
                    key,
                    "DeviceGray under /DefaultGray of the dictionary of the place",
                ));
            }
            Ok(ColorVal::Gray(exact(plus_zero(*v).to_bits())?))
        }
        NewColor::Cmyk(values) => {
            if color.defaults & DEFAULT_CMYK != 0 {
                return Err(color_error(
                    key,
                    "DeviceCMYK under /DefaultCMYK of the dictionary of the place",
                ));
            }
            let mut out = [0u32; 4];
            for (slot, v) in out.iter_mut().zip(values) {
                *slot = exact(plus_zero(*v).to_bits())?;
            }
            Ok(ColorVal::Cmyk(out))
        }
        NewColor::CmykFromGray => {
            let Some(gray) = color.gray else {
                return Err(color_error(
                    key,
                    "CmykFromGray on a part that is not in DeviceGray",
                ));
            };
            if color.defaults & DEFAULT_GRAY != 0 {
                return Err(color_error(
                    key,
                    "CmykFromGray under /DefaultGray of the dictionary of the place",
                ));
            }
            if color.defaults & DEFAULT_CMYK != 0 {
                return Err(color_error(
                    key,
                    "DeviceCMYK under /DefaultCMYK of the dictionary of the place",
                ));
            }
            let k = plus_zero(1.0 - f32::from_bits(gray));
            let zero = 0f32.to_bits();
            Ok(ColorVal::Cmyk([zero, zero, zero, exact(k.to_bits())?]))
        }
        NewColor::Separation {
            name,
            definition,
            tint,
        } => {
            let tint = match tint {
                Tint::Value(t) => plus_zero(*t).to_bits(),
                Tint::Same => color.tone.ok_or_else(|| {
                    color_error(
                        key,
                        "tint Same is not on a Separation or a DeviceN with one name",
                    )
                })?,
            };
            let tint = exact(tint)?;
            let def = sep_def(name, definition, defs, news, key)?;
            Ok(ColorVal::Sep { def, tint })
        }
    }
}

/// Target Separation definition (`design.md` §6a): `Existing` — the first parsed one, `New` — its
/// own, if the input has no other.
fn sep_def(
    name: &str,
    definition: &Definition,
    defs: &Defs,
    news: &News,
    key: PlaceKey,
) -> Result<u32, Error> {
    let name = name.as_bytes();
    match definition {
        Definition::Existing => defs.first.get(name).copied().ok_or_else(|| {
            color_error(key, "Existing: the name is not defined in the parsed input")
        }),
        Definition::New { .. } => {
            let id = news.get(name).copied().flatten().ok_or_else(|| {
                color_error(
                    key,
                    "New: the number of the alternate is not written exactly",
                )
            })?;
            if let Some(input) = defs.input.get(name)
                && !input.is_empty()
                && !input.contains(&id)
            {
                return Err(color_error(
                    key,
                    "New: the input has another definition of this name",
                ));
            }
            Ok(id)
        }
    }
}

fn unsupported(id: Option<ObjId>, text: &str) -> Error {
    let error = Error::new("parts.unsupported", text.to_string());
    match id {
        Some(id) => error.at(id),
        None => error,
    }
}

/// Bytes of the input Indexed table: the first `need` bytes; a stream — decompression with the
/// budget [`TABLE_BUDGET`]; over the budget or shorter than `need` — `parts.unsupported`.
fn table_bytes(doc: &Document, id: ObjId, table: &Table, need: usize) -> Result<Vec<u8>, Error> {
    let short = || unsupported(Some(id), "Indexed table is shorter than hival + 1");
    let bytes = match table {
        Table::Str(bytes) => bytes.to_vec(),
        Table::Ref(stream_id) => {
            let value = doc
                .value(*stream_id)?
                .ok_or_else(|| unsupported(Some(id), "Indexed table: no object"))?;
            let stream = value
                .stream()
                .ok_or_else(|| unsupported(Some(id), "Indexed table: not a stream"))?;
            let mut out = Vec::new();
            let mut work = ifpdf_model::filter::Work::new(TABLE_BUDGET);
            let decoded = doc.decode(stream, TABLE_BUDGET, &mut work, |chunk| {
                out.extend_from_slice(chunk)
            });
            // `parts.unsupported` — only the budget (§6b); other read errors — their codes as they
            // are (`design.md` §7).
            let over = || {
                unsupported(
                    Some(id),
                    &format!("Indexed table: decompression exceeds {TABLE_BUDGET} bytes"),
                )
            };
            match decoded {
                Err(e) if e.kind == ifpdf_model::ErrorKind::Limit => return Err(over()),
                Err(e) => return Err(e.into()),
                Ok(_) if out.len() > TABLE_BUDGET => return Err(over()),
                Ok(_) => {}
            }
            out
        }
    };
    bytes.get(..need).map(<[u8]>::to_vec).ok_or_else(short)
}

/// Decision on an image object (`design.md` §6b): `None` — no edit (not requested or 'already').
/// Order of refusals — kind, target, write, then T.
#[allow(clippy::too_many_arguments)]
fn image_edit(
    doc: &Document,
    id: Option<ObjId>,
    obj: &ImageObj,
    keys: &[KeyInfo],
    defs: &Defs,
    news: &News,
    smasks: &BTreeSet<ObjId>,
) -> Result<Option<ImageEdit>, Error> {
    let color_of = |key: u32| keys.get(key as usize).and_then(|k| k.color.as_ref());
    let requests: Vec<(&super::pass::ImageUse, &NewColor)> = obj
        .uses
        .keys()
        .filter_map(|u| color_of(u.key).map(|c| (u, c)))
        .collect();
    if requests.is_empty() {
        return Ok(None);
    }
    let place: PlaceKey = id.map(|id| (id, 0));
    // Kind.
    let (Some(id), Some(info)) = (id, obj.info.as_ref()) else {
        return Err(unsupported(
            id,
            "inline image (BI): the colour is not edited (T24)",
        ));
    };
    if !info.has_space || requests.iter().any(|(u, _)| u.eff == Eff::Absent) {
        return Err(unsupported(Some(id), "image without /ColorSpace"));
    }
    // Object kind: an alternate is drawn in at least one painting, and in an unselected one
    // (decision of the brief review of P3: a `Do` object ≠ a painting object —
    // `parts.unsupported`).
    if obj.uses.keys().any(|u| u.alternate) {
        return Err(unsupported(
            Some(id),
            "an alternate image is drawn (/Alternates, T24)",
        ));
    }
    for (u, color) in &requests {
        if matches!(color, NewColor::Separation { .. }) && u.eff == Eff::Many {
            return Err(unsupported(
                Some(id),
                "tint Same on an image in a DeviceN of several names",
            ));
        }
    }
    // Target.
    let defaults = obj.uses.keys().fold(0u8, |bits, u| bits | u.defaults);
    let mut defs_of = Vec::with_capacity(requests.len());
    for (u, color) in &requests {
        let def = match color {
            NewColor::CmykFromGray => {
                if !matches!(u.eff, Eff::Gray | Eff::IndexedGray) {
                    return Err(color_error(
                        place,
                        "CmykFromGray on an image that is not in DeviceGray or in Indexed over it",
                    ));
                }
                if defaults & (DEFAULT_GRAY | DEFAULT_CMYK) != 0 {
                    return Err(color_error(
                        place,
                        "CmykFromGray on an image: /DefaultGray or /DefaultCMYK in the dictionary of the place",
                    ));
                }
                None
            }
            NewColor::Separation {
                name,
                definition,
                tint: Tint::Same,
            } => {
                if !matches!(u.eff, Eff::One | Eff::IndexedOne) {
                    return Err(color_error(
                        place,
                        "tint Same on an image that is not in a Separation, a DeviceN with one name or an Indexed over them",
                    ));
                }
                Some(sep_def(name, definition, defs, news, place)?)
            }
            _ => {
                return Err(Error::new(
                    "parts.invalid",
                    "flat target on an image (T20)".to_string(),
                ));
            }
        };
        defs_of.push(def);
    }
    // Write.
    let mut target: Option<(ImageSpace, bool)> = None;
    for ((u, _), def) in requests.iter().zip(defs_of) {
        let value = match (def, u.eff) {
            (None, eff) => {
                if !matches!(info.bits, Some(1 | 2 | 4 | 8)) {
                    return Err(unsupported(
                        Some(id),
                        "CmykFromGray: the image depth is not 1, 2, 4 or 8 bits",
                    ));
                }
                if info.jpx {
                    return Err(unsupported(Some(id), "CmykFromGray: JPX image"));
                }
                if info.matte {
                    return Err(unsupported(
                        Some(id),
                        "CmykFromGray: /Matte in the /SMask of the image (T23)",
                    ));
                }
                match eff {
                    Eff::Gray => {
                        let inverted = match info.decode {
                            Decode::Absent | Decode::Unit => false,
                            Decode::Inverted => true,
                            Decode::Other => {
                                return Err(unsupported(
                                    Some(id),
                                    "CmykFromGray: /Decode is neither [0 1] nor [1 0]",
                                ));
                            }
                        };
                        let hival = (1u16 << info.bits.unwrap_or(8)) - 1;
                        let mut table = Vec::with_capacity(4 * (usize::from(hival) + 1));
                        for s in 0..=hival {
                            // hival = 2ⁿ − 1 divides 255: the byte is whole (T21).
                            let k = match inverted {
                                true => 255 * s / hival,
                                false => 255 * (hival - s) / hival,
                            };
                            table.extend_from_slice(&[0, 0, 0, k as u8]);
                        }
                        (
                            ImageSpace::Cmyk {
                                hival: hival as u8,
                                table: table.into(),
                            },
                            info.decode != Decode::Absent,
                        )
                    }
                    _ => {
                        let Some((hival, table)) = &info.indexed else {
                            return Err(unsupported(Some(id), "Indexed table is unreadable"));
                        };
                        let table = match table {
                            Object::Ref(t) => Table::Ref(*t),
                            Object::Str(b) => Table::Str(b.as_slice().into()),
                            _ => {
                                return Err(unsupported(Some(id), "Indexed table is unreadable"));
                            }
                        };
                        let bytes = table_bytes(doc, id, &table, usize::from(*hival) + 1)?;
                        let mut out = Vec::with_capacity(4 * bytes.len());
                        for b in bytes {
                            out.extend_from_slice(&[0, 0, 0, 255 - b]);
                        }
                        (
                            ImageSpace::Cmyk {
                                hival: *hival,
                                table: out.into(),
                            },
                            false,
                        )
                    }
                }
            }
            (Some(def), Eff::One) => (ImageSpace::Sep { def }, false),
            (Some(def), _) => {
                let Some((hival, table)) = &info.indexed else {
                    return Err(unsupported(Some(id), "Indexed table is unreadable"));
                };
                let table = match table {
                    Object::Ref(t) => Table::Ref(*t),
                    Object::Str(b) => Table::Str(b.as_slice().into()),
                    _ => return Err(unsupported(Some(id), "Indexed table is unreadable")),
                };
                (
                    ImageSpace::IndexedSep {
                        def,
                        hival: *hival,
                        table,
                    },
                    false,
                )
            }
        };
        match &target {
            Some(t) if *t != value => {
                return Err(context(
                    place,
                    "no single /ColorSpace of the image object for all drawings",
                ));
            }
            _ => target = Some(value),
        }
    }
    let Some((space, drop_decode)) = target else {
        return Ok(None);
    };
    // 'Already': the former space equals the new one (§6a; for Indexed — the base, hival, the
    // table).
    let already = match &space {
        ImageSpace::Cmyk { .. } => false,
        ImageSpace::Sep { def } => {
            info.indexed.is_none() && !info.device_n && info.def == Some(*def)
        }
        ImageSpace::IndexedSep { def, .. } => {
            info.indexed.is_some() && !info.device_n && info.def == Some(*def)
        }
    };
    if already {
        return Ok(None);
    }
    // T: unselected ones, without `color`, in a mask and a cell require the former.
    if obj.uses.keys().any(|u| color_of(u.key).is_none()) {
        return Err(context(
            place,
            "no single /ColorSpace of the image object for all drawings",
        ));
    }
    if smasks.contains(&id) {
        return Err(context(
            place,
            "an image with an edit is named in the /SMask of another drawn image",
        ));
    }
    Ok(Some(ImageEdit {
        id,
        space,
        drop_decode,
        pages: obj.pages.clone(),
        forms: obj.forms.iter().copied().collect(),
    }))
}

/// Colour of a side of a write: (target, current, return bytes, etc.); `None` — there are no sides
/// or no colour accounting.
fn side_color<'a>(
    keys: &[KeyInfo],
    key: Option<u32>,
    color: Option<u32>,
    table: &'a [SideColor],
    defs: &Defs,
    news: &News,
    place: PlaceKey,
) -> Result<Option<(ColorVal, &'a SideColor)>, Error> {
    let (Some(info), Some(current)) = (
        key.and_then(|k| keys.get(k as usize)),
        color.and_then(|c| table.get(c as usize)),
    ) else {
        return Ok(None);
    };
    let t = match &info.color {
        Some(new) => target(new, current, defs, news, place)?,
        None => current.val,
    };
    Ok(Some((t, current)))
}

/// Execution of a place: the write, the number, the edits of `op`, `OP`, `OPM` and the colours of
/// the sides.
type PartRow<'a> = (&'a Record, u64, bool, bool, bool, [bool; 2]);

/// Decision for a place: `None` — no edit.
#[allow(clippy::too_many_arguments)]
fn place_edit(
    key: PlaceKey,
    place: &Place,
    keys: &[KeyInfo],
    spaces: &[super::pass::SpaceDesc],
    table: &[SideColor],
    defs: &Defs,
    news: &News,
    tally: &mut [[u64; 2]],
    edited_images: &BTreeSet<ObjId>,
) -> Result<Option<Edit>, Error> {
    let mut t_colors: [Option<ColorVal>; 2] = [None, None];
    let mut ch_colors = [false, false];
    let mut t_fill = None;
    let mut t_stroke = None;
    let mut t_mode = None;
    let (mut ch_fill, mut ch_stroke, mut ch_mode) = (false, false, false);
    let mut fills = false;
    let mut parts: Vec<PartRow<'_>> = Vec::with_capacity(place.records.len());
    let mut currents: Vec<[Option<&SideColor>; 2]> = Vec::with_capacity(place.records.len());
    for (record, count) in &place.records {
        let fill = want(keys, record.fill, record.op);
        let stroke = want(keys, record.stroke, record.big_op);
        let colors = [
            side_color(keys, record.fill, record.fill_color, table, defs, news, key)?,
            side_color(
                keys,
                record.stroke,
                record.stroke_color,
                table,
                defs,
                news,
                key,
            )?,
        ];
        let mut color_changed = [false, false];
        for (((color, slot), changed), any) in colors
            .iter()
            .zip(t_colors.iter_mut())
            .zip(color_changed.iter_mut())
            .zip(ch_colors.iter_mut())
        {
            if let Some((t, current)) = color {
                merge(slot, *t).map_err(|()| {
                    context(
                        key,
                        "no single colour of the side for all executions of the place",
                    )
                })?;
                *changed = *t != current.val;
                *any |= *changed;
            }
        }
        currents.push([colors[0].map(|c| c.1), colors[1].map(|c| c.1)]);
        if let Some((value, _)) = fill {
            fills = true;
            merge(&mut t_fill, value).map_err(|()| {
                context(
                    key,
                    "different fill overprint in the executions of one place",
                )
            })?;
        }
        if let Some((value, _)) = stroke {
            merge(&mut t_stroke, value).map_err(|()| {
                context(
                    key,
                    "different stroke overprint in the executions of one place",
                )
            })?;
        }
        let fill_mode = fill.and_then(|(_, info)| info.mode);
        let stroke_mode = stroke.and_then(|(_, info)| info.mode);
        if let (Some(a), Some(b)) = (fill_mode, stroke_mode)
            && a != b
        {
            return Err(shared(
                key,
                "different OPM on the two sides of one operation",
            ));
        }
        let mode = fill_mode.or(stroke_mode).unwrap_or(record.mode);
        if mode != record.mode {
            // The other side without its own OPM — under overprint after the edit and in a space
            // where OPM can take effect (`design.md` §6).
            let other = match (fill_mode, stroke_mode) {
                (Some(_), None) => stroke,
                (None, Some(_)) => fill,
                _ => None,
            };
            // Space of the other side — after the edit of its colour (P2).
            let other_color = match (fill_mode, stroke_mode) {
                (Some(_), None) => colors[1],
                (None, Some(_)) => colors[0],
                _ => None,
            };
            let cmyk_after = |info: &KeyInfo| match other_color {
                Some((ColorVal::Cmyk(_), _)) => true,
                Some((ColorVal::Gray(_) | ColorVal::Sep { .. }, _)) => false,
                _ => spaces.get(info.space as usize).is_some_and(|s| s.cmyk),
            };
            if let Some((on, info)) = other
                && on
                && cmyk_after(info)
            {
                return Err(shared(
                    key,
                    "a change of the shared OPM with the other side under overprint without its own OPM",
                ));
            }
        }
        merge(&mut t_mode, mode)
            .map_err(|()| context(key, "different OPM in the executions of one place"))?;
        let f = fill.is_some_and(|(v, _)| v != record.op);
        let s = stroke.is_some_and(|(v, _)| v != record.big_op);
        let m = mode != record.mode;
        ch_fill |= f;
        ch_stroke |= s;
        ch_mode |= m;
        parts.push((record, *count, f, s, m, color_changed));
    }
    let over = ch_fill || ch_stroke || ch_mode;
    let changed = over || ch_colors[0] || ch_colors[1];
    for (record, count, f, s, m, c) in &parts {
        // An edit of the dictionary of an image object is an edit of a part of the `Image` side
        // (P3).
        let image = record.image.is_some_and(|id| edited_images.contains(&id))
            && record
                .fill
                .and_then(|k| keys.get(k as usize))
                .is_some_and(|k| k.color.is_some());
        if let Some(k) = record.fill
            && let Some(slot) = tally.get_mut(k as usize)
        {
            let [kept, edited] = slot;
            match image || (changed && (*f || *m || c[0])) {
                true => *edited += count,
                false => *kept += count,
            }
        }
        if let Some(k) = record.stroke
            && let Some(slot) = tally.get_mut(k as usize)
        {
            let [kept, edited] = slot;
            match changed && (*s || *m || c[1]) {
                true => *edited += count,
                false => *kept += count,
            }
        }
    }
    if !changed {
        return Ok(None);
    }
    let Some((stream, _)) = key else {
        return Err(context(
            key,
            "a part without a place in the stream: cannot be written",
        ));
    };
    let hazards = place.hazards;
    if over && hazards.foreign_gs {
        return Err(context(
            key,
            "a foreign gs with OP, op or OPM inside the place overrides the edit",
        ));
    }
    if hazards.unpaired {
        return Err(context(key, "an unpaired q or Q inside the place"));
    }
    if over && hazards.glyph_gs {
        return Err(context(
            key,
            "the d0 glyph of the show sets OP, op or OPM itself and overrides the edit",
        ));
    }
    if hazards.d1_stroke {
        return Err(context(
            key,
            "stroke in the d1 glyph of a show with an edit",
        ));
    }
    if hazards.ends {
        return Err(context(
            key,
            "different ends of the place in different executions",
        ));
    }
    let inside = [hazards.color_fill, hazards.color_stroke];
    let glyph = [hazards.glyph_fill, hazards.glyph_stroke];
    for (i, ((changed, inside), glyph)) in ch_colors.iter().zip(inside).zip(glyph).enumerate() {
        if !changed {
            continue;
        }
        if inside {
            return Err(context(
                key,
                "a colour operator of the side being changed inside the place",
            ));
        }
        if glyph {
            return Err(context(
                key,
                "a part of the d0 glyph of this side with the colour from the glyph in a show with a colour edit",
            ));
        }
        if currents
            .iter()
            .any(|c| c.get(i).copied().flatten().is_some_and(|c| c.pattern_gs))
        {
            return Err(Error::new(
                "parts.pattern",
                "colour edit of a part filled with a shading pattern with its own /ExtGState"
                    .to_string(),
            )
            .at(stream));
        }
    }
    // A shading pattern with its own `/ExtGState` (Table 75).
    for (record, ..) in parts.iter().filter(|_| over) {
        let clash = |gs: Option<super::pass::PatternGs>, fill_side: bool| {
            let Some(gs) = gs else { return false };
            let (own, target, changed) = match fill_side {
                true => (gs.fill.or(gs.stroke), t_fill, ch_fill),
                false => (gs.stroke, t_stroke, ch_stroke),
            };
            (changed && own.is_some_and(|v| Some(v) != target))
                || (ch_mode && gs.mode.is_some_and(|v| Some(v) != t_mode))
        };
        if clash(record.pattern, true) || clash(record.stroke_pattern, false) {
            return Err(Error::new(
                "parts.pattern",
                "edit against the /ExtGState of a shading pattern".to_string(),
            )
            .at(stream));
        }
    }
    let method = if place.wrap {
        Method::Wrap
    } else {
        Method::Insert
    };
    let mut set = Vals {
        stroke: ch_stroke.then_some(t_stroke).flatten(),
        fill: ch_fill.then_some(t_fill).flatten(),
        mode: ch_mode.then_some(t_mode).flatten(),
    };
    if set.stroke.is_some() && set.fill.is_none() {
        if fills {
            set.fill = t_fill;
        } else if method == Method::Insert {
            // In an insertion `/OP` is always with `/op` (Table 57): the former fill value.
            let mut current = None;
            for (record, ..) in &parts {
                merge(&mut current, record.op).map_err(|()| {
                    context(
                        key,
                        "different former fill overprint in an insertion with a restore",
                    )
                })?;
            }
            set.fill = current;
        }
    }
    let restore = match method {
        Method::Wrap => None,
        Method::Insert => {
            let mut back = Vals::default();
            for (record, ..) in &parts {
                let fail = |_| {
                    context(
                        key,
                        "different former values in an insertion with a restore",
                    )
                };
                if set.fill.is_some() {
                    merge(&mut back.fill, record.op).map_err(fail)?;
                }
                if set.stroke.is_some() {
                    merge(&mut back.stroke, record.big_op).map_err(fail)?;
                }
                if set.mode.is_some() {
                    merge(&mut back.mode, record.mode).map_err(fail)?;
                }
            }
            Some(back)
        }
    };
    let mut backs: [Option<Box<[u8]>>; 2] = [None, None];
    if method == Method::Insert {
        for (i, (back, changed)) in backs.iter_mut().zip(ch_colors).enumerate() {
            if !changed {
                continue;
            }
            let mut one: Option<&[u8]> = None;
            for current in currents.iter().filter_map(|c| c.get(i).copied().flatten()) {
                let bytes = current.restore.as_deref().map_err(|reason| {
                    context(
                        key,
                        &format!("the former colour cannot be restored: {reason}"),
                    )
                })?;
                if one.is_some_and(|o| o != bytes) {
                    return Err(context(
                        key,
                        "different former colour in an insertion with a restore",
                    ));
                }
                one = Some(bytes);
            }
            *back = one.map(Box::from);
        }
    }
    let [ch_fill_color, ch_stroke_color] = ch_colors;
    let [t_fill_color, t_stroke_color] = t_colors;
    let colors = [
        ch_fill_color.then_some(t_fill_color).flatten(),
        ch_stroke_color.then_some(t_stroke_color).flatten(),
    ];
    Ok(Some(Edit {
        stream,
        spans: place.spans.clone(),
        method,
        set,
        restore,
        holders: place.holders.clone(),
        colors,
        backs,
    }))
}

/// Memory of a place edit beyond the `Vec` element: a copy of the spans (`len × Span`, as in the
/// pass), a copy of the holders (the leaf of the first record, `NODE + Holder` for each next one),
/// the colour return bytes.
fn edit_size(edit: &Edit) -> usize {
    let holders = match edit.holders.len() {
        0 => 0,
        len => leaf::<Holder, ()>() + (len - 1) * (NODE + std::mem::size_of::<Holder>()),
    };
    let backs: usize = edit.backs.iter().flatten().map(|b| b.len()).sum();
    edit.spans.capacity() * std::mem::size_of::<Span>() + holders + backs
}

/// Memory of an image edit beyond the `Vec` element: the table, pages and forms.
fn image_size(edit: &ImageEdit) -> usize {
    let table = match &edit.space {
        ImageSpace::Cmyk { table, .. } => table.len(),
        ImageSpace::IndexedSep {
            table: Table::Str(bytes),
            ..
        } => bytes.len(),
        _ => 0,
    };
    table
        + edit.pages.capacity() * std::mem::size_of::<usize>()
        + edit.forms.capacity() * std::mem::size_of::<ObjId>()
}

fn shared(key: PlaceKey, text: &str) -> Error {
    let error = Error::new("parts.shared_mode", text.to_string());
    match key {
        Some((id, _)) => error.at(id),
        None => error,
    }
}

/// Decisions for all places, the report and warnings. The memory count is in `meter` (brief S1-76
/// P2): what grows with the input is charged, on exit the total of the pass is released, except
/// `Defs`.
pub(crate) fn decide(
    doc: &Document,
    rules: &[Rule],
    collected: Collected,
    meter: &mut Meter,
) -> Result<Decided, Error> {
    let keys = &collected.keys;
    let mut defs = collected.colors.defs;
    let mut news: News = BTreeMap::new();
    // The `news` map lives until the end of `decide`; the growth of `Defs` from `New` goes to
    // `write`.
    let mut news_held = 0;
    for rule in rules {
        if let Some(NewColor::Separation {
            name,
            definition: Definition::New { alternate },
            ..
        }) = &rule.change.color
            && let std::collections::btree_map::Entry::Vacant(slot) =
                news.entry(name.as_bytes().to_vec())
        {
            let (id, grown) = defs.new_def(name.as_bytes(), *alternate);
            slot.insert(id);
            let entry = super::pass::entry::<Vec<u8>, Option<u32>>() + name.len();
            news_held += entry;
            meter.charge(entry + grown, "New definitions")?;
        }
    }
    let table = &collected.colors.table;
    let mut tally = vec![[0u64; 2]; keys.len()];
    let tally_held = tally.capacity() * std::mem::size_of::<[u64; 2]>();
    meter.charge(tally_held, "side counts")?;
    // Image objects — by first appearance (P3, `design.md` §6b).
    let mut image_order: Vec<(&Option<ObjId>, &ImageObj)> = collected.images.iter().collect();
    let row = std::mem::size_of::<(&Option<ObjId>, &ImageObj)>();
    let image_order_held = image_order.capacity() * row;
    let scratch = sort_scratch(image_order.len(), row);
    meter.charge(image_order_held + scratch, "order of images")?;
    image_order.sort_by_key(|(_, obj)| obj.first);
    meter.release(scratch);
    let mut images = Vec::new();
    for (id, obj) in image_order {
        if let Some(edit) = image_edit(doc, *id, obj, keys, &defs, &news, &collected.smasks)? {
            let (cap, size) = (images.capacity(), image_size(&edit));
            images.push(edit);
            meter.charge(
                grown(cap, images.capacity(), std::mem::size_of::<ImageEdit>()) + size,
                "image edits",
            )?;
        }
    }
    meter.release(image_order_held);
    // A set from an iterator: a `Vec` of keys and a record — for the time of assembly (audit
    // measurement, §5).
    let set_entry = super::pass::entry::<ObjId, ()>();
    let set_temp = images.len() * std::mem::size_of::<ObjId>();
    let edited_held = images.len() * set_entry;
    meter.charge(edited_held + set_temp, "edited images")?;
    let edited_images: BTreeSet<ObjId> = images.iter().map(|e| e.id).collect();
    meter.release(set_temp);
    let mut order: Vec<(&PlaceKey, &Place)> = collected.places.iter().collect();
    let row = std::mem::size_of::<(&PlaceKey, &Place)>();
    let order_held = order.capacity() * row;
    let scratch = sort_scratch(order.len(), row);
    meter.charge(order_held + scratch, "order of places")?;
    order.sort_by_key(|(_, place)| place.first);
    meter.release(scratch);
    // The `parts` and `currents` rows of one place — for the time of its decision.
    let part_row = std::mem::size_of::<PartRow<'static>>()
        + std::mem::size_of::<[Option<&'static SideColor>; 2]>();
    let mut edits = Vec::new();
    for (key, place) in order {
        let rows = place.records.len() * part_row;
        meter.charge(rows, "executions of the place")?;
        let edit = place_edit(
            *key,
            place,
            keys,
            &collected.spaces,
            table,
            &defs,
            &news,
            &mut tally,
            &edited_images,
        )?;
        meter.release(rows);
        if let Some(edit) = edit {
            let (cap, size) = (edits.capacity(), edit_size(&edit));
            edits.push(edit);
            meter.charge(
                grown(cap, edits.capacity(), std::mem::size_of::<Edit>()) + size,
                "place edits",
            )?;
        }
    }
    meter.release(order_held);
    // The report: rule rows; the set of streams — for the time of counting.
    let streams_temp = edits.len() * (2 * std::mem::size_of::<ObjId>() + set_entry);
    meter.charge(
        rules.len() * std::mem::size_of::<RuleReport>() + streams_temp,
        "report",
    )?;
    let counts = collected.counts;
    let mut report = Report {
        rules: vec![RuleReport::default(); rules.len()],
        parts: counts.parts,
        hidden: counts.hidden,
        masks: counts.masks,
        cells: counts.cells,
        unreached: counts.unreached,
        new_states: 0,
        new_spaces: 0,
        images: images.len(),
        streams: edits
            .iter()
            .map(|e| e.stream)
            .collect::<BTreeSet<_>>()
            .len(),
        keys: keys.iter().filter(|k| !k.neutral).count(),
    };
    meter.release(streams_temp);
    for (info, [kept, edited]) in keys.iter().zip(&tally) {
        if info.hidden {
            report.hidden += info.count;
        }
        for rule in info.rules.iter() {
            if let Some(entry) = report.rules.get_mut(usize::from(*rule)) {
                let side = entry.sides.entry(info.side).or_default();
                side.selected += kept + edited;
                side.edited += edited;
                side.already += kept;
            }
        }
    }
    let warnings = report
        .rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.sides.values().all(|s| s.selected == 0))
        .map(|(index, _)| Warning {
            object: None,
            code: "parts.no_match",
            text: format!("rule {} selected no part", index + 1),
        })
        .collect::<Vec<_>>();
    // Rule sides (the first record is a leaf) and warnings.
    let side_leaf = leaf::<Side, SideCount>();
    let sides: usize = report
        .rules
        .iter()
        .map(|r| match r.sides.len() {
            0 => 0,
            len => side_leaf + (len - 1) * super::pass::entry::<Side, SideCount>(),
        })
        .sum();
    let texts: usize = warnings.iter().map(|w| w.text.capacity()).sum();
    meter.charge(
        sides + warnings.capacity() * std::mem::size_of::<Warning>() + texts,
        "report",
    )?;
    // Exit: the temporary `decide` and the total of the pass, except `Defs` (brief S1-76 P2, item
    // 3).
    meter.release(news_held + tally_held + edited_held);
    meter.release_pass(collected.held.saturating_sub(collected.defs_held));
    Ok(Decided {
        edits,
        images,
        defs,
        report,
        warnings,
    })
}
