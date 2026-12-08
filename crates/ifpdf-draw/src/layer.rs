//! Layers (brief S1-27, R11): an OCG is written at registration and supplements the catalog's
//! `/OCProperties`; other things in `/OCProperties` and `/D` are not touched (principle 1).
//! Visibility in print goes through `/AS` with `/Event /Print` and `/Usage /Print /PrintState`
//! (this is how gs and the own renderer take it; FACTS 'Layer visibility in Ghostscript').
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Put};
use ifpdf_model::{Batch, Document};

use crate::draw::{Commit, Committed, Draw, LayerId};
use crate::error::{Error, limit, unsupported, usage};
use crate::pdf::{dict, name, text};
use crate::version::Feature;

/// Layer intent (`/Intent`, Table 98).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Intent {
    View,
    Design,
    /// `[/View /Design]`.
    Both,
}

/// Layer (OCG, Tables 98, 102): the name is a text string; visibility on screen, in printing
/// and in export; `locked` goes to `/Locked` of the configuration (PDF 1.6); `extra` holds the OCG
/// keys beyond
/// Table 98 (the operation sets them), a clash with a core key is an error.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub intent: Intent,
    /// View: `/ViewState` and the state in `/D` (`/OFF` or `/ON`). By ISO 32000-1
    /// §8.11.4.5 a printing and assembling application takes the state of `/D` and does not
    /// apply the `/AS` entries (§8.11.4.4: usage application dictionaries are not for 'final form
    /// output'): a layer that reliably does not print everywhere is `view = false`.
    pub view: bool,
    /// Print: `/PrintState` and an `/AS` entry with `/Event /Print`. It is honoured by gs
    /// (`-dPrinted`) and by our own renderer (`Event::Print`); an application by §8.11.4.5 prints
    /// by `/D` (see [`Layer::view`]), so with `view = true, print = false` it will
    /// print the layer.
    pub print: bool,
    pub export: bool,
    pub locked: bool,
    pub extra: Vec<(Name, Object)>,
}

impl Layer {
    /// A layer with the intent `View`, visible everywhere, without a lock and without its own keys.
    pub fn new(name: impl Into<String>) -> Layer {
        Layer {
            name: name.into(),
            intent: Intent::View,
            view: true,
            print: true,
            export: true,
            locked: false,
            extra: Vec::new(),
        }
    }

    /// The OCG dictionary.
    fn dict(&self) -> Result<Dict, Error> {
        const CORE: [&[u8]; 4] = [b"Type", b"Name", b"Intent", b"Usage"];
        let state = |on: bool| name(if on { "ON" } else { "OFF" });
        let usage_dict = dict(vec![
            (
                "View",
                Object::Dict(dict(vec![("ViewState", state(self.view))])?),
            ),
            (
                "Print",
                Object::Dict(dict(vec![("PrintState", state(self.print))])?),
            ),
            (
                "Export",
                Object::Dict(dict(vec![("ExportState", state(self.export))])?),
            ),
        ])?;
        let intent = match self.intent {
            Intent::View => name("View"),
            Intent::Design => name("Design"),
            Intent::Both => Object::Array(vec![name("View"), name("Design")]),
        };
        let mut pairs = vec![
            (Name::new("Type"), name("OCG")),
            (Name::new("Name"), text(&self.name)),
            (Name::new("Intent"), intent),
            (Name::new("Usage"), Object::Dict(usage_dict)),
        ];
        for (key, value) in &self.extra {
            if CORE.contains(&key.as_bytes()) || pairs.iter().any(|(known, _)| known == key) {
                return Err(usage(
                    "draw.layer",
                    format!(
                        "key /{} in extra matches a layer key",
                        String::from_utf8_lossy(key.as_bytes())
                    ),
                ));
            }
            pairs.push((key.clone(), value.clone()));
        }
        Ok(Dict::from_pairs(pairs)?)
    }
}

fn foreign(text: impl Into<String>) -> Error {
    unsupported(
        "draw.ocproperties",
        format!("document /OCProperties is not parsed: {}", text.into()),
    )
}

/// The value of an indirect object (not a stream).
fn fetch(batch: &Batch<'_>, id: ObjId) -> Result<Object, Error> {
    let parsed = batch
        .get(id)?
        .ok_or_else(|| foreign(format!("no object {}", id.num)))?;
    match &parsed.body {
        Body::Object(object) => Ok(object.clone()),
        Body::Stream(_) => Err(foreign(format!("object {} is a stream", id.num))),
    }
}

/// The value for reading: by reference — the value of the object.
fn resolved(batch: &Batch<'_>, object: &Object) -> Result<Object, Error> {
    match object {
        Object::Ref(id) => fetch(batch, *id),
        other => Ok(other.clone()),
    }
}

/// Editing a value in place: a direct one — in the parent, by reference — the object with the same
/// number.
fn modify(
    batch: &mut Batch<'_>,
    holder: &mut Object,
    f: impl FnOnce(&mut Batch<'_>, &mut Object) -> Result<(), Error>,
) -> Result<(), Error> {
    match holder {
        Object::Ref(id) => {
            let id = *id;
            let mut value = fetch(batch, id)?;
            f(batch, &mut value)?;
            batch.put(id, Put::Object(value))?;
            Ok(())
        }
        other => f(batch, other),
    }
}

/// Append a reference to the array of the key `key` of a dictionary; no key — create the array.
fn append(batch: &mut Batch<'_>, dict: &mut Dict, key: &str, ocg: ObjId) -> Result<(), Error> {
    let mut value = dict
        .get(key.as_bytes())
        .cloned()
        .unwrap_or(Object::Array(Vec::new()));
    modify(batch, &mut value, |_, array| match array {
        Object::Array(items) => {
            items.push(Object::Ref(ocg));
            Ok(())
        }
        _ => Err(foreign(format!("/{key} is not an array"))),
    })?;
    dict.insert(Name::new(key), value);
    Ok(())
}

/// An `/AS` entry for an event: `<< /Event … /OCGs [ocg] /Category [/…] >>`.
fn usage_application(event: &str, ocg: ObjId) -> Result<Object, Error> {
    Ok(Object::Dict(dict(vec![
        ("Event", name(event)),
        ("OCGs", Object::Array(vec![Object::Ref(ocg)])),
        ("Category", Object::Array(vec![name(event)])),
    ])?))
}

/// An `/AS` entry with the event `event` and the category exactly `[event]`.
fn same_application(batch: &Batch<'_>, entry: &Object, event: &str) -> Result<bool, Error> {
    let Object::Dict(entry) = resolved(batch, entry)? else {
        return Ok(false);
    };
    let found = |key: &[u8]| -> Result<Option<Object>, Error> {
        entry
            .get(key)
            .map(|value| resolved(batch, value))
            .transpose()
    };
    let same_event = found(b"Event")?.as_ref().and_then(Object::as_name) == Some(event.as_bytes());
    let same_category = match found(b"Category")? {
        Some(Object::Array(items)) => {
            items.len() == 1
                && items
                    .first()
                    .map(|item| resolved(batch, item))
                    .transpose()?
                    .as_ref()
                    .and_then(Object::as_name)
                    == Some(event.as_bytes())
        }
        _ => false,
    };
    Ok(same_event && same_category)
}

/// Supplement the `/D` configuration (Tables 101, 103).
fn extend_config(
    batch: &mut Batch<'_>,
    config: &mut Dict,
    layer: &Layer,
    ocg: ObjId,
) -> Result<(), Error> {
    if config.get(b"Order").is_some() {
        append(batch, config, "Order", ocg)?;
    }
    let base = config
        .get(b"BaseState")
        .map(|value| resolved(batch, value))
        .transpose()?;
    let base_off = base.as_ref().and_then(Object::as_name) == Some(b"OFF");
    if !layer.view && !base_off {
        append(batch, config, "OFF", ocg)?;
    }
    if layer.view && base_off {
        append(batch, config, "ON", ocg)?;
    }
    if layer.locked {
        append(batch, config, "Locked", ocg)?;
    }
    let mut applications = config
        .get(b"AS")
        .cloned()
        .unwrap_or(Object::Array(Vec::new()));
    modify(batch, &mut applications, |batch, array| {
        let Object::Array(items) = array else {
            return Err(foreign("/AS is not an array"));
        };
        for event in ["View", "Print"] {
            let mut found = None;
            for (index, item) in items.iter().enumerate() {
                if same_application(batch, item, event)? {
                    found = Some(index);
                    break;
                }
            }
            match found.and_then(|index| items.get_mut(index)) {
                Some(item) => modify(batch, item, |batch, entry| {
                    let Object::Dict(entry) = entry else {
                        return Err(foreign("/AS entry is not a dictionary"));
                    };
                    append(batch, entry, "OCGs", ocg)
                })?,
                None => items.push(usage_application(event, ocg)?),
            }
        }
        Ok(())
    })?;
    config.insert(Name::new("AS"), applications);
    Ok(())
}

/// A new `/OCProperties` with one layer: the `/D` keys in the order of Table 101.
fn fresh(layer: &Layer, ocg: ObjId) -> Result<Object, Error> {
    let mut config = Vec::new();
    if !layer.view {
        config.push(("OFF", Object::Array(vec![Object::Ref(ocg)])));
    }
    config.push((
        "AS",
        Object::Array(vec![
            usage_application("View", ocg)?,
            usage_application("Print", ocg)?,
        ]),
    ));
    config.push(("Order", Object::Array(vec![Object::Ref(ocg)])));
    if layer.locked {
        config.push(("Locked", Object::Array(vec![Object::Ref(ocg)])));
    }
    Ok(Object::Dict(dict(vec![
        ("OCGs", Object::Array(vec![Object::Ref(ocg)])),
        ("D", Object::Dict(dict(config)?)),
    ])?))
}

/// Whether `/OCGs` has a layer with the same name bytes.
fn name_taken(batch: &Batch<'_>, properties: &Dict, encoded: &Object) -> Result<bool, Error> {
    let Some(groups) = properties.get(b"OCGs") else {
        return Ok(false);
    };
    let Object::Array(groups) = resolved(batch, groups)? else {
        return Ok(false);
    };
    for group in &groups {
        if let Ok(Object::Dict(group)) = resolved(batch, group)
            && group.get(b"Name") == Some(encoded)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Draw {
    /// Layer (R11): the OCG goes into the document and into `/OCProperties` of the catalog in one
    /// commit.
    /// The same name on two layers gives the warning `draw.layer_name`.
    pub fn layer(
        &mut self,
        doc: &mut Document,
        layer: &Layer,
    ) -> Result<Committed<LayerId>, Error> {
        if self.layers.len() >= self.limits.layers {
            return Err(limit(
                "draw.layers",
                format!("layers exceed {}", self.limits.layers),
            ));
        }
        let ocg_dict = layer.dict()?;
        let encoded = text(&layer.name);
        let committed = self.run(doc, false, |_, c| write(c, layer, ocg_dict, &encoded))?;
        let index = u32::try_from(self.layers.len())
            .map_err(|_| limit("draw.layers", "layer number is outside u32"))?;
        self.layers.push(committed.value);
        Ok(Committed {
            value: LayerId {
                draw: self.id,
                index,
            },
            warnings: committed.warnings,
        })
    }
}

/// An OCG and a catalog edit inside a commit.
fn write(
    c: &mut Commit<'_, '_>,
    layer: &Layer,
    ocg_dict: Dict,
    encoded: &Object,
) -> Result<ObjId, Error> {
    c.need(Feature::Layers);
    if layer.locked {
        c.need(Feature::Locked);
    }
    let root = c
        .batch
        .store()
        .root()
        .ok_or_else(|| foreign("no catalog"))?;
    let Object::Dict(mut catalog) = fetch(c.batch, root)? else {
        return Err(foreign("catalog is not a dictionary"));
    };
    let ocg = c.add(Put::Object(Object::Dict(ocg_dict)))?;
    let Some(mut properties) = catalog.get(b"OCProperties").cloned() else {
        catalog.insert(Name::new("OCProperties"), fresh(layer, ocg)?);
        c.batch.put(root, Put::Object(Object::Dict(catalog)))?;
        return Ok(ocg);
    };
    let mut taken = false;
    modify(c.batch, &mut properties, |batch, value| {
        let Object::Dict(properties) = value else {
            return Err(foreign("/OCProperties is not a dictionary"));
        };
        taken = name_taken(batch, properties, encoded)?;
        append(batch, properties, "OCGs", ocg)?;
        let mut config = properties
            .get(b"D")
            .cloned()
            .ok_or_else(|| foreign("no /D"))?;
        modify(batch, &mut config, |batch, config| {
            let Object::Dict(config) = config else {
                return Err(foreign("/D is not a dictionary"));
            };
            extend_config(batch, config, layer, ocg)
        })?;
        properties.insert(Name::new("D"), config);
        Ok(())
    })?;
    if taken {
        c.warn(
            "draw.layer_name",
            format!("a layer named '{}' already exists", layer.name),
        );
    }
    if !matches!(catalog.get(b"OCProperties"), Some(Object::Ref(_))) {
        catalog.insert(Name::new("OCProperties"), properties);
        c.batch.put(root, Put::Object(Object::Dict(catalog)))?;
    }
    Ok(ocg)
}
