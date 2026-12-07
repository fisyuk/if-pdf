//! Атрибуты DeviceN (§8.6.6.5, табл. 70–71): записи `/Colorants` и `/Process /ColorSpace`
//! (бриф П1б, п. 4). `ifpdf_content::ColorSpace` записи не разбирает (`colorants` — только
//! имена, `attributes` — `Src`), поэтому сырые значения разбираются здесь: запись
//! `/Colorants` — Separation с запасным Device*, ICCBased, Lab, CalGray, CalRGB; `/Process
//! /ColorSpace` — то же без Separation. Значения — разыменованные, как у `ifpdf-content`
//! (`Src::Value` разыменованного элемента), чтобы `Src` функции записи сравнивалась с той, что
//! у того же массива ресурсом.
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::{Document, Name, Object, Value};

/// Запись `/Colorants`: имя краски и Separation.
#[derive(Clone, Debug)]
pub(crate) struct Colorant {
    pub space: Arc<ColorSpace>,
    /// Семейство Device-запасного записи (`/Default*` области ему не подставляются — место в
    /// `Collected::colorant_devices`).
    pub device: Option<&'static str>,
}

/// Разобранные атрибуты DeviceN.
#[derive(Clone, Debug, Default)]
pub(crate) struct Attributes {
    pub colorants: Vec<Colorant>,
    /// `/Process /ColorSpace`.
    pub process: Option<Arc<ColorSpace>>,
}

/// Разыменование значения (ссылка — косвенный объект).
pub(crate) fn resolved(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(Object::Ref(id)) => doc.value(*id).ok().flatten(),
        _ => Some(value),
    }
}

/// Атрибуты DeviceN `src`. `Err` — вид отказа `transform.not_ready`.
pub(crate) fn parse(doc: &Document, src: &Src) -> Result<Attributes, &'static str> {
    let Src::Value(value) = src else {
        return Err("DeviceN attributes inline");
    };
    let mut out = Attributes::default();
    if let Some(colorants) = value.key(b"Colorants").and_then(|v| resolved(doc, v)) {
        let Some(dict) = colorants.dict() else {
            return Err("DeviceN /Colorants not a dictionary");
        };
        let names: Vec<Name> = dict.iter().map(|(name, _)| name.clone()).collect();
        for name in names {
            let entry = colorants
                .key(name.as_bytes())
                .and_then(|v| resolved(doc, v))
                .ok_or("DeviceN /Colorants entry not readable")?;
            out.colorants.push(separation(doc, &entry, name)?);
        }
    }
    if let Some(process) = value.key(b"Process").and_then(|v| resolved(doc, v)) {
        let space = process
            .key(b"ColorSpace")
            .and_then(|v| resolved(doc, v))
            .ok_or("DeviceN /Process without /ColorSpace")?;
        out.process = Some(Arc::new(simple(doc, &space)?.0));
    }
    Ok(out)
}

/// Запись `/Colorants` — массив Separation.
pub(crate) fn separation(
    doc: &Document,
    entry: &Value,
    name: Name,
) -> Result<Colorant, &'static str> {
    let unreadable = "DeviceN /Colorants entry not a Separation";
    match entry.object() {
        Some(Object::Array(items))
            if items.len() == 4
                && items.first().and_then(Object::as_name) == Some(&b"Separation"[..]) => {}
        _ => return Err(unreadable),
    }
    let alternate = entry
        .item(2)
        .and_then(|v| resolved(doc, v))
        .ok_or(unreadable)?;
    let tint = entry
        .item(3)
        .and_then(|v| resolved(doc, v))
        .ok_or(unreadable)?;
    let (alternate, device) = simple(doc, &alternate)?;
    Ok(Colorant {
        space: Arc::new(ColorSpace::Separation {
            name,
            alternate: Box::new(alternate),
            tint: Src::Value(tint),
        }),
        device,
    })
}

/// Запасное записи или `/Process /ColorSpace`: Device* (и семейство), ICCBased (`/N` 1, 3,
/// 4; `/Alternate` не читается), Lab, CalGray, CalRGB.
pub(crate) fn simple(
    doc: &Document,
    value: &Value,
) -> Result<(ColorSpace, Option<&'static str>), &'static str> {
    let unreadable = "DeviceN attribute color space not readable";
    match value.object() {
        Some(Object::Name(name)) => match name.as_bytes() {
            b"DeviceGray" => Ok((ColorSpace::DeviceGray, Some("Gray"))),
            b"DeviceRGB" => Ok((ColorSpace::DeviceRGB, Some("RGB"))),
            b"DeviceCMYK" => Ok((ColorSpace::DeviceCMYK, Some("CMYK"))),
            _ => Err(unreadable),
        },
        Some(Object::Array(items)) => {
            let family = items.first().and_then(Object::as_name).ok_or(unreadable)?;
            let second = value
                .item(1)
                .and_then(|v| resolved(doc, v))
                .ok_or(unreadable)?;
            match family {
                b"ICCBased" => {
                    let n = second
                        .dict()
                        .and_then(|d| d.get(b"N"))
                        .and_then(|n| match n {
                            Object::Int(i) => Some(*i),
                            _ => None,
                        })
                        .ok_or(unreadable)?;
                    if second.stream().is_none() || !matches!(n, 1 | 3 | 4) {
                        return Err(unreadable);
                    }
                    Ok((
                        ColorSpace::IccBased {
                            n: n as u8,
                            alternate: None,
                            profile: Src::Value(second),
                        },
                        None,
                    ))
                }
                b"Lab" | b"CalGray" | b"CalRGB" => {
                    if !matches!(second.object(), Some(Object::Dict(_))) {
                        return Err(unreadable);
                    }
                    let src = Src::Value(second);
                    Ok((
                        match family {
                            b"Lab" => ColorSpace::Lab(src),
                            b"CalGray" => ColorSpace::CalGray(src),
                            _ => ColorSpace::CalRGB(src),
                        },
                        None,
                    ))
                }
                _ => Err(unreadable),
            }
        }
        _ => Err(unreadable),
    }
}
