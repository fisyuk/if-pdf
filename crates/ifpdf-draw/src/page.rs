//! The pages of a new document and of a form XObject (brief S1-27, R5, R12).
use ifpdf_cos::{Body, Bytes, Dict, Name, ObjId, Object, Put, StreamData, Warning};
use ifpdf_model::Document;

use crate::canvas::{Drawing, GroupSpec};
use crate::draw::{Commit, Committed, Draw, FormEntry, FormId, LayerId};
use crate::error::{Error, limit, unsupported, usage, warning};
use crate::geom::{Affine, Rect};
use crate::pdf::{dict, name, nums};
use crate::version::Feature;

/// The inheritable attributes of a node (Table 30): with them a new page would inherit someone
/// else's.
const INHERITED: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

/// A page of the new document (R5).
#[derive(Clone, Debug, PartialEq)]
pub struct NewPage {
    pub media: Rect,
    pub crop: Option<Rect>,
    pub bleed: Option<Rect>,
    pub trim: Option<Rect>,
    pub art: Option<Rect>,
    /// A multiple of 90.
    pub rotate: i32,
    /// Page group (`/Group`, R10).
    pub group: Option<GroupSpec>,
}

impl NewPage {
    pub fn new(media: Rect) -> NewPage {
        NewPage {
            media,
            crop: None,
            bleed: None,
            trim: None,
            art: None,
            rotate: 0,
            group: None,
        }
    }

    /// Boxes in the order of Table 30.
    fn boxes(&self) -> [(&'static str, Option<Rect>); 5] {
        [
            ("MediaBox", Some(self.media)),
            ("CropBox", self.crop),
            ("BleedBox", self.bleed),
            ("TrimBox", self.trim),
            ("ArtBox", self.art),
        ]
    }

    /// Check and warnings: `draw.box_outside` (§14.11.2), `draw.page_size`
    /// (Annex C, 'should': 3…14 400 units at `/UserUnit` 1).
    fn check(&self, number: usize) -> Result<Vec<Warning>, Error> {
        let mut warnings = Vec::new();
        for (key, rect) in self.boxes() {
            let Some(rect) = rect else { continue };
            rect.check(&format!("page {number}, {key}"))?;
            if key != "MediaBox" && !rect.inside(&self.media) {
                warnings.push(warning(
                    "draw.box_outside",
                    format!("page {number}: {key} goes beyond MediaBox (§14.11.2)"),
                ));
            }
        }
        if self.rotate % 90 != 0 {
            return Err(usage(
                "draw.rotate",
                format!(
                    "page {number}: /Rotate {} is not a multiple of 90",
                    self.rotate
                ),
            ));
        }
        if let Some(group) = &self.group {
            group.bbox.check(&format!("page {number}, group BBox"))?;
        }
        // Annex C: 3…14,400 user space units by default; `/UserUnit` (set by the product, S1-63)
        // changes the size of a unit, not their number.
        let width = self.media.urx - self.media.llx;
        let height = self.media.ury - self.media.lly;
        if [width, height]
            .iter()
            .any(|side| *side > 14_400.0 || *side < 3.0)
        {
            warnings.push(warning(
                "draw.page_size",
                format!(
                    "page {number}: MediaBox side {width} × {height} units is outside 3…14 400 (Annex C)"
                ),
            ));
        }
        Ok(warnings)
    }
}

/// A form (R12): `/BBox` is required, `/Matrix` if it is not the identity.
#[derive(Clone, Debug, PartialEq)]
pub struct FormSpec {
    pub bbox: Rect,
    pub matrix: Affine,
    /// Transparency group of the form (`/Group`, R10).
    pub group: Option<GroupSpec>,
    /// Layer of the form (`/OC`, Table 95; R11).
    pub layer: Option<LayerId>,
}

impl FormSpec {
    pub fn new(bbox: Rect) -> FormSpec {
        FormSpec {
            bbox,
            matrix: Affine::IDENTITY,
            group: None,
            layer: None,
        }
    }
}

impl Draw {
    /// A page at the end of `/Kids` of the root of the new document (R5).
    pub fn page(
        &mut self,
        doc: &mut Document,
        page: &NewPage,
        drawing: Drawing,
    ) -> Result<Committed<ObjId>, Error> {
        let committed = self.pages(doc, vec![(page.clone(), drawing)])?;
        let value = committed
            .value
            .first()
            .copied()
            .ok_or_else(|| usage("draw.internal", "page is not written"))?;
        Ok(Committed {
            value,
            warnings: committed.warnings,
        })
    }

    /// Pages at the end of `/Kids` of the root in one transaction: one rebuild of the view (R5).
    /// Only for a document from `Document::new` without inheritable attributes of the root,
    /// otherwise
    /// `draw.page_existing` (pages of an existing document: `insert_pages` of S1-26).
    pub fn pages(
        &mut self,
        doc: &mut Document,
        pages: Vec<(NewPage, Drawing)>,
    ) -> Result<Committed<Vec<ObjId>>, Error> {
        for (_, drawing) in &pages {
            self.own(drawing)?;
        }
        if doc.store().file().is_some() {
            return Err(existing());
        }
        let root = doc
            .catalog()
            .get(b"Pages")
            .and_then(Object::as_ref_id)
            .ok_or_else(existing)?;
        let node = doc.get(root)?.ok_or_else(existing)?;
        let Body::Object(Object::Dict(node)) = &node.body else {
            return Err(existing());
        };
        if INHERITED.iter().any(|key| node.contains_key(key)) {
            return Err(existing());
        }
        let count = node.get(b"Count").and_then(Object::as_int).unwrap_or(0);
        let mut warnings = Vec::new();
        for (index, (spec, _)) in pages.iter().enumerate() {
            warnings.extend(spec.check(doc.page_count() + index + 1)?);
        }
        let added =
            i64::try_from(pages.len()).map_err(|_| limit("draw.pages", "pages are outside i64"))?;
        let mut committed = self.run(doc, false, |draw, c| {
            let mut kids = Vec::with_capacity(pages.len());
            for (spec, drawing) in pages {
                kids.push(draw.write_page(c, root, &spec, drawing)?);
            }
            c.batch.edit(root, |put| {
                let Put::Object(Object::Dict(node)) = put else {
                    return Err(ifpdf_cos::Error::new(
                        ifpdf_cos::ErrorKind::Malformed,
                        "page tree root is not a dictionary",
                    ));
                };
                let mut all = match node.get(b"Kids") {
                    Some(Object::Array(items)) => items.clone(),
                    _ => Vec::new(),
                };
                all.extend(kids.iter().map(|id| Object::Ref(*id)));
                node.insert(Name::new("Kids"), Object::Array(all));
                node.insert(Name::new("Count"), Object::Int(count + added));
                Ok(())
            })?;
            Ok(kids)
        })?;
        warnings.append(&mut committed.warnings);
        committed.warnings = warnings;
        Ok(committed)
    }

    /// Content, resources and page dictionary.
    fn write_page(
        &mut self,
        c: &mut Commit<'_, '_>,
        root: ObjId,
        spec: &NewPage,
        drawing: Drawing,
    ) -> Result<ObjId, Error> {
        let (ops, resources) = self.materialize(c, drawing)?;
        let contents = if ops.is_empty() {
            None
        } else {
            Some(c.add(Put::Stream {
                dict: Dict::default(),
                data: StreamData::Plain(Bytes::from(ops)),
            })?)
        };
        let mut pairs = vec![
            ("Type", name("Page")),
            ("Parent", Object::Ref(root)),
            ("Resources", Object::Dict(resources)),
        ];
        for (key, rect) in spec.boxes() {
            let Some(rect) = rect else { continue };
            if matches!(key, "BleedBox" | "TrimBox" | "ArtBox") {
                c.need(Feature::PrintBoxes);
            }
            pairs.push((key, nums(&rect.values())?));
        }
        if let Some(contents) = contents {
            pairs.push(("Contents", Object::Ref(contents)));
        }
        if spec.rotate != 0 {
            pairs.push(("Rotate", Object::Int(i64::from(spec.rotate))));
        }
        if let Some(group) = &spec.group {
            c.need(Feature::Group);
            pairs.push(("Group", Object::Dict(self.group_dict(c, group)?)));
        }
        c.add(Put::Object(Object::Dict(dict(pairs)?)))
    }

    /// A form (R12): a Form XObject with its own `/Resources`; one `FormId` is one object.
    pub fn form(
        &mut self,
        doc: &mut Document,
        drawing: Drawing,
        spec: &FormSpec,
    ) -> Result<Committed<FormId>, Error> {
        self.own(&drawing)?;
        spec.bbox.check("form BBox")?;
        spec.matrix.check("form Matrix")?;
        if let Some(group) = &spec.group {
            group.bbox.check("form group BBox")?;
        }
        let layer = spec
            .layer
            .map(|layer| self.own_layer(layer))
            .transpose()?
            .and_then(|index| self.layers.get(index as usize).copied());
        let scan = drawing.inks;
        let committed = self.run(doc, scan, |draw, c| {
            c.need(Feature::Form);
            let (ops, resources) = draw.materialize(c, drawing)?;
            let mut pairs = vec![
                ("Type", name("XObject")),
                ("Subtype", name("Form")),
                ("BBox", nums(&spec.bbox.values())?),
            ];
            if spec.matrix != Affine::IDENTITY {
                pairs.push(("Matrix", nums(&spec.matrix.0)?));
            }
            pairs.push(("Resources", Object::Dict(resources)));
            if let Some(group) = &spec.group {
                c.need(Feature::Group);
                pairs.push(("Group", Object::Dict(draw.group_dict(c, group)?)));
            }
            if let Some(layer) = layer {
                c.need(Feature::Layers);
                pairs.push(("OC", Object::Ref(layer)));
            }
            c.add(Put::Stream {
                dict: dict(pairs)?,
                data: StreamData::Plain(Bytes::from(ops)),
            })
        })?;
        let index = u32::try_from(self.forms.len())
            .map_err(|_| limit("draw.forms", "form number is outside u32"))?;
        self.forms.push(FormEntry {
            id: committed.value,
            group: spec.group.as_ref().map(|group| group.cs),
        });
        Ok(Committed {
            value: FormId {
                draw: self.id,
                index,
            },
            warnings: committed.warnings,
        })
    }
}

fn existing() -> Error {
    unsupported(
        "draw.page_existing",
        "pages of an existing document — insert_pages S1-26",
    )
}
