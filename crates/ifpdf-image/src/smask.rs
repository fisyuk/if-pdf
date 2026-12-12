//! The `/SMask` mask of an image (brief S1-56, P1, step 4; T5): the mask samples are as for the
//! same stream opened as a separate DeviceGray image, the sizes are its own.
//!
//! `/SMask` has no drawing events, and `ifpdf_content::Image` has closed fields, so the mask event
//! is a clone of the parent's event with the image fields replaced by the mask's: the DeviceGray
//! space, `/Width`, `/Height`, `/BitsPerComponent`, the filters, `/Decode`, `/Interpolate`, the
//! dictionary (the `ifpdf-render` technique, `soft_mask`). [`Opened`] holds a borrow of the event,
//! so opening takes two steps: [`soft_mask`] builds the event, [`open_smask`] opens it as
//! [`crate::open`] does.
//!
//! The mask dictionary is ISO 32000-2 §11.6.5.2, Table 143: `/ColorSpace` is DeviceGray,
//! `/ImageMask`, `/Mask` and `/SMask` are absent. Anything else is [`Error::NotReady`] (as gs, not
//! measured), as in the renderer.

use std::sync::Arc;

use ifpdf_content::{ColorSpace, Image, Masks, Src};
use ifpdf_cos::filter::Work;
use ifpdf_model::{Document, Object};

use crate::dict::{self, Item};
use crate::{Error, Limits, Opened, not_ready};

/// The `/SMask` mask: the DeviceGray image event and `/Matte`.
#[derive(Clone, Debug)]
pub struct SoftMask {
    image: Image,
    /// `/Matte`: numbers by the components of the parent (ISO 32000-2 §11.6.5.2, Table 144).
    pub matte: Option<Vec<f64>>,
}

impl SoftMask {
    /// The mask event: the image fields are the mask's, the rest (the matrix is not in the event,
    /// `/OC` and the drawing place) is the parent's.
    pub fn image(&self) -> &Image {
        &self.image
    }
}

const DICT: &str = "image /SMask: dictionary is not as for DeviceGray (not measured)";

/// The mask event of `smask` (the `/SMask` stream) of the image `parent`.
pub fn soft_mask(doc: &Document, parent: &Image, smask: &Src) -> Result<SoftMask, Error> {
    let Src::Value(stream) = smask else {
        return Err(not_ready("/SMask on an inline image"));
    };
    if stream.stream().is_none() {
        return Err(not_ready("image /SMask is not a stream"));
    }
    let Some(sdict) = stream.dict() else {
        return Err(not_ready("image /SMask is not a stream"));
    };
    let item = |key: &[u8]| dict::get(doc, sdict, key, key);
    let number = |key: &[u8]| -> Result<Option<f64>, Error> {
        Ok(item(key)?
            .as_ref()
            .and_then(Item::object)
            .and_then(dict::number))
    };
    let (Some(width), Some(height), Some(bits)) = (
        number(b"Width")?,
        number(b"Height")?,
        number(b"BitsPerComponent")?,
    ) else {
        return Err(not_ready(DICT));
    };
    if width < 1.0 || height < 1.0 || ![1.0, 2.0, 4.0, 8.0, 16.0].contains(&bits) {
        return Err(not_ready(DICT));
    }
    if let Some(space) = item(b"ColorSpace")? {
        let gray = matches!(space.object(), Some(Object::Name(n)) if n.as_bytes() == b"DeviceGray");
        if !gray {
            return Err(not_ready(DICT));
        }
    }
    let image_mask = match item(b"ImageMask")? {
        None => false,
        Some(value) => !matches!(value.object(), Some(Object::Bool(false))),
    };
    if image_mask || sdict.get(b"SMask").is_some() || sdict.get(b"Mask").is_some() {
        return Err(not_ready(DICT));
    }
    let mut filters = Vec::new();
    if let Some(value) = item(b"Filter")? {
        match value.object() {
            Some(Object::Name(name)) => filters.push(name.clone()),
            Some(Object::Array(items)) => {
                for object in items {
                    match dict::resolve(doc, object)?.as_ref().and_then(Item::object) {
                        Some(Object::Name(name)) => filters.push(name.clone()),
                        _ => return Err(not_ready(DICT)),
                    }
                }
            }
            None | Some(Object::Null) => {}
            Some(_) => return Err(not_ready(DICT)),
        }
    }
    let matte = match item(b"Matte")? {
        None => None,
        Some(value) => match dict::numbers(doc, &value)? {
            Some(numbers) => Some(
                numbers
                    .into_iter()
                    .collect::<Option<Vec<f64>>>()
                    .ok_or_else(|| not_ready("/Matte is not made of numbers (not measured)"))?,
            ),
            None => return Err(not_ready("/Matte is not an array (not measured)")),
        },
    };
    let mut image = parent.clone();
    image.dict = smask.clone();
    image.space = Some(Arc::new(ColorSpace::DeviceGray));
    image.width = width.trunc();
    image.height = height.trunc();
    image.bits = Some(bits as i64);
    image.masks = Masks::default();
    image.filters = filters.into();
    image.decode = sdict.get(b"Decode").is_some();
    image.interpolate = matches!(
        item(b"Interpolate")?.as_ref().and_then(Item::object),
        Some(Object::Bool(true))
    );
    image.data = None;
    image.default_rgb = None;
    image.default_cmyk = None;
    image.declared_device = None;
    Ok(SoftMask { image, matte })
}

/// Opens a mask: as [`crate::open`] does, for its event.
pub fn open_smask<'a>(
    doc: &'a Document,
    mask: &'a SoftMask,
    limits: &Limits,
    work: &mut Work,
) -> Result<Opened<'a>, Error> {
    crate::open(doc, &mask.image, None, limits, work).map(crate::data::Opened::marked_mask)
}
