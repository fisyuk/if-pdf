//! The canvas (brief S1-27, R7): paths, painting, clipping, state; colour is `Paint` before each
//! painting, without tracking the current state. The balance of `q`/`Q`, `BDC`/`EMC` is held by the
//! API closures. Resource names are in order of first use, the count in each category from 1 (R4).
use std::collections::BTreeMap;

use ifpdf_cos::write::content::{Operand, Ops};
use ifpdf_cos::{Dict, Object, Warning};

use crate::draw::{Draw, FormId, LayerId, Paint};
use crate::error::{Error, limit, usage, warning, within};
use crate::geom::{Affine, Cap, FillRule, Join, Line, Path, Rect, Segment};
use crate::ink::{check_lab, check_tint};
use crate::pdf::{dict, name};
use crate::state::{GState, Mask, mask_dict};
use crate::version::Feature;

/// The nesting of `q` per Annex C, Table C.1.
const NESTING: usize = 28;

/// The resource category in the order of Table 33.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Kind {
    ExtGState,
    ColorSpace,
    XObject,
    Font,
    Properties,
}

impl Kind {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Kind::ExtGState => "ExtGState",
            Kind::ColorSpace => "ColorSpace",
            Kind::XObject => "XObject",
            Kind::Font => "Font",
            Kind::Properties => "Properties",
        }
    }
}

/// The registry entry the drawing refers to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Res {
    Ink(u32),
    Set(u32),
    Lab,
    Form(u32),
    /// The transparency group of this drawing (the number in `groups`).
    Group(u32),
    /// The registry's ExtGState.
    State(u32),
    /// The registry's layer.
    Layer(u32),
    /// The registry's font.
    Font(u32),
    /// The registry's ICC profile (`[/ICCBased s]`).
    Icc(u32),
    /// The registry's image.
    Image(u32),
}

impl Res {
    fn kind(self) -> Kind {
        match self {
            Res::Ink(_) | Res::Set(_) | Res::Lab | Res::Icc(_) => Kind::ColorSpace,
            Res::Form(_) | Res::Group(_) | Res::Image(_) => Kind::XObject,
            Res::State(_) => Kind::ExtGState,
            Res::Layer(_) => Kind::Properties,
            Res::Font(_) => Kind::Font,
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Res::Ink(_) | Res::Set(_) | Res::Lab | Res::Icc(_) => "Cs",
            Res::Form(_) | Res::Group(_) => "Fm",
            Res::Image(_) => "Im",
            Res::State(_) => "Gs",
            Res::Layer(_) => "Oc",
            Res::Font(_) => "F",
        }
    }
}

/// Colour space of a transparency group (`/CS`, Table 147).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupSpace {
    Gray,
    Rgb,
    Cmyk,
    /// Registry profile: `/CS` is a reference to its `[/ICCBased s]` (R10, R15).
    Icc(crate::image::IccId),
}

impl GroupSpace {
    /// The name of a device space; `None` for ICC.
    pub(crate) fn device(self) -> Option<&'static str> {
        match self {
            GroupSpace::Gray => Some("DeviceGray"),
            GroupSpace::Rgb => Some("DeviceRGB"),
            GroupSpace::Cmyk => Some("DeviceCMYK"),
            GroupSpace::Icc(_) => None,
        }
    }

    /// The space in words (error texts).
    pub(crate) fn label(self) -> &'static str {
        self.device().unwrap_or("ICCBased")
    }
}

/// Transparency group (§11.6.6, Table 147): a form with `/Group`.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupSpec {
    pub bbox: Rect,
    pub isolated: bool,
    pub knockout: bool,
    /// `None` means there is no `/CS` key.
    pub cs: Option<GroupSpace>,
}

impl GroupSpec {
    /// The dictionary `/Group << /Type /Group /S /Transparency /CS … /I true /K true >>`; `/I`,
    /// `/K` only with `true` (the default is `false`). `cs` is the value of `/CS` that the registry
    /// gave (`Draw::group_dict`).
    pub(crate) fn dict(&self, cs: Option<ifpdf_cos::Object>) -> Result<Dict, Error> {
        let mut pairs = vec![("Type", name("Group")), ("S", name("Transparency"))];
        if let Some(cs) = cs {
            pairs.push(("CS", cs));
        }
        if self.isolated {
            pairs.push(("I", ifpdf_cos::Object::Bool(true)));
        }
        if self.knockout {
            pairs.push(("K", ifpdf_cos::Object::Bool(true)));
        }
        dict(pairs)
    }
}

/// The group of a drawing: its drawing and the `/Group` description (the dictionary is made at the
/// commit: the ICC `/CS` refers to the profile object).
#[derive(Debug)]
pub(crate) struct Group {
    pub(crate) spec: GroupSpec,
    pub(crate) drawing: Drawing,
}

/// An accumulated drawing: operator bytes, resources by first use, groups.
/// It is committed in its own registry (otherwise `draw.wrong_draw`).
#[derive(Debug)]
pub struct Drawing {
    pub(crate) draw: u64,
    pub(crate) ops: Vec<u8>,
    pub(crate) order: Vec<(Kind, Vec<u8>, Res)>,
    pub(crate) groups: Vec<Option<Group>>,
    pub(crate) warnings: Vec<Warning>,
    /// The drawing (or its groups) uses colourants: on commit to a document with a source
    /// the registry reads the colourants of the document (R8).
    pub(crate) inks: bool,
    /// Places of text codes (R17).
    pub(crate) sites: Vec<crate::text::Site>,
    /// Fonts with an embedding ban whose text was converted to curves (R20).
    pub(crate) licensed: std::collections::BTreeSet<u32>,
}

impl Drawing {
    /// Operator bytes.
    pub fn content(&self) -> &[u8] {
        &self.ops
    }
}

/// A canvas over the registry.
pub struct Canvas<'d> {
    pub(crate) draw: &'d mut Draw,
    ops: Ops,
    names: BTreeMap<Res, Vec<u8>>,
    order: Vec<(Kind, Vec<u8>, Res)>,
    counters: BTreeMap<&'static str, u32>,
    groups: Vec<Option<Group>>,
    pub(crate) warnings: Vec<Warning>,
    depth: usize,
    nesting_warned: bool,
    inks: bool,
    pub(crate) sites: Vec<crate::text::Site>,
    /// Fonts with an embedding ban whose text was converted to curves.
    pub(crate) licensed: std::collections::BTreeSet<u32>,
}

impl std::fmt::Debug for Canvas<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Canvas")
            .field("bytes", &self.ops.len())
            .finish()
    }
}

/// Number operands.
fn numbers(values: &[f64]) -> Vec<Operand<'static>> {
    values.iter().map(|value| Operand::Num(*value)).collect()
}

impl<'d> Canvas<'d> {
    pub(crate) fn new(draw: &'d mut Draw) -> Canvas<'d> {
        Canvas {
            draw,
            ops: Ops::new(),
            names: BTreeMap::new(),
            order: Vec::new(),
            counters: BTreeMap::new(),
            groups: Vec::new(),
            warnings: Vec::new(),
            depth: 0,
            nesting_warned: false,
            inks: false,
            sites: Vec::new(),
            licensed: std::collections::BTreeSet::new(),
        }
    }

    /// Operator bytes written.
    pub(crate) fn ops_len(&self) -> usize {
        self.ops.len()
    }

    /// Drawing: bytes and references to registry entries.
    pub fn finish(self) -> Drawing {
        let inks = self.inks || self.groups.iter().flatten().any(|group| group.drawing.inks);
        Drawing {
            draw: self.draw.id,
            ops: self.ops.into_bytes(),
            order: self.order,
            groups: self.groups,
            warnings: self.warnings,
            inks,
            sites: self.sites,
            licensed: self.licensed,
        }
    }

    /// Fill of a path (`f`, `f*`).
    pub fn fill(&mut self, path: &Path, rule: FillRule, paint: &Paint) -> Result<(), Error> {
        path.check()?;
        self.check_paint(paint)?;
        self.paint(paint, false)?;
        self.path(path)?;
        self.emit(&[], if rule == FillRule::NonZero { "f" } else { "f*" })
    }

    /// Stroke of a path (`S`): line and stroke colour.
    pub fn stroke(&mut self, path: &Path, line: &Line, paint: &Paint) -> Result<(), Error> {
        path.check()?;
        line.check()?;
        self.check_paint(paint)?;
        self.line(line)?;
        self.paint(paint, true)?;
        self.path(path)?;
        self.emit(&[], "S")
    }

    /// Fill and stroke (`B`, `B*`).
    pub fn fill_stroke(
        &mut self,
        path: &Path,
        rule: FillRule,
        fill: &Paint,
        line: &Line,
        stroke: &Paint,
    ) -> Result<(), Error> {
        path.check()?;
        line.check()?;
        self.check_paint(fill)?;
        self.check_paint(stroke)?;
        self.paint(fill, false)?;
        self.line(line)?;
        self.paint(stroke, true)?;
        self.path(path)?;
        self.emit(&[], if rule == FillRule::NonZero { "B" } else { "B*" })
    }

    /// Clipping (`W n`, `W* n`) until the end of the nearest `save`.
    pub fn clip(&mut self, path: &Path, rule: FillRule) -> Result<(), Error> {
        path.check()?;
        self.path(path)?;
        self.emit(&[], if rule == FillRule::NonZero { "W" } else { "W*" })?;
        self.emit(&[], "n")
    }

    /// `q` … `Q` around `f`; `Q` is written also when `f` fails.
    pub fn save(&mut self, f: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        self.push()?;
        let result = f(self);
        let closed = self.pop();
        result.and(closed)
    }

    /// The `cm` matrix (§8.4.4).
    pub fn transform(&mut self, m: Affine) -> Result<(), Error> {
        m.check("cm matrix")?;
        self.emit(&numbers(&m.0), "cm")
    }

    /// Transparency group (R10): a form with `/Group` and `Do` at the place of the call. If `f`
    /// fails,
    /// there is no group.
    pub fn group(
        &mut self,
        spec: &GroupSpec,
        f: impl FnOnce(&mut Canvas<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        spec.bbox.check("group BBox")?;
        if let Some(GroupSpace::Icc(id)) = spec.cs {
            self.draw.own_icc(id)?;
        }
        let mut inner = Canvas::new(&mut *self.draw);
        let result = f(&mut inner);
        let drawing = inner.finish();
        result?;
        let index = u32::try_from(self.groups.len())
            .map_err(|_| limit("draw.drawing_bytes", "groups are outside u32"))?;
        self.groups.push(Some(Group {
            spec: spec.clone(),
            drawing,
        }));
        let key = self.name(Res::Group(index));
        self.emit(&[Operand::Name(&key)], "Do")
    }

    /// Graphics state (R10): `q /GsN gs … Q`; equal `GState`s give one object.
    pub fn with_state(
        &mut self,
        gs: &GState,
        f: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let (dict, features) = gs.dict()?;
        let index = self.draw.state(dict, features)?;
        self.save(|c| {
            let key = c.name(Res::State(index));
            c.emit(&[Operand::Name(&key)], "gs")?;
            f(c)
        })
    }

    /// Soft mask (R10): `q /GsN gs … Q` with an ExtGState `/SMask`; `Q` removes the mask.
    /// The mask group is a registry form with a transparency group, with `/CS` for `Luminosity`,
    /// otherwise `draw.mask_group`.
    pub fn soft_mask(
        &mut self,
        mask: &Mask,
        f: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let index = self.draw.own_form(mask.group)?;
        let form = self
            .draw
            .forms
            .get(index as usize)
            .copied()
            .ok_or_else(|| usage("draw.wrong_draw", "form of another registry"))?;
        let group = match form.group {
            Some(Some(space)) => Some(Some((space, self.draw.group_components(space)?))),
            Some(None) => Some(None),
            None => None,
        };
        let dict = mask_dict(mask, Object::Ref(form.id), group)?;
        let index = self.draw.state(dict, vec![Feature::Transparency])?;
        self.save(|c| {
            let key = c.name(Res::State(index));
            c.emit(&[Operand::Name(&key)], "gs")?;
            f(c)
        })
    }

    /// Layer (R11): `/OC /OcN BDC … EMC`; `EMC` is written also when `f` fails.
    pub fn layer(
        &mut self,
        layer: LayerId,
        f: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let index = self.draw.own_layer(layer)?;
        let key = self.name(Res::Layer(index));
        self.emit(&[Operand::Name(b"OC"), Operand::Name(&key)], "BDC")?;
        let result = f(self);
        let closed = self.emit(&[], "EMC");
        result.and(closed)
    }

    /// A form with a matrix: `q a b c d e f cm /FmN Do Q` (R12).
    pub fn place(&mut self, form: FormId, m: Affine) -> Result<(), Error> {
        let index = self.draw.own_form(form)?;
        m.check("form matrix")?;
        self.push()?;
        self.emit(&numbers(&m.0), "cm")?;
        let key = self.name(Res::Form(index));
        self.emit(&[Operand::Name(&key)], "Do")?;
        self.pop()
    }

    /// An image in the unit square with a matrix: `q a b c d e f cm /ImN Do Q`
    /// (R14). A stencil mask goes only through [`Canvas::stencil`].
    pub fn image(&mut self, image: crate::image::ImageId, m: Affine) -> Result<(), Error> {
        let index = self.draw.own_image(image)?;
        let entry = self.draw.image_entry(index)?;
        if entry.is_stencil() {
            return Err(usage(
                "draw.image_kind",
                "a stencil mask is placed by canvas.stencil with a colourant",
            ));
        }
        if matches!(
            entry.space,
            Some(crate::image::Space::Ink(_) | crate::image::Space::Set(_))
        ) {
            self.inks = true;
        }
        m.check("image matrix")?;
        self.push()?;
        self.emit(&numbers(&m.0), "cm")?;
        let key = self.name(Res::Image(index));
        self.emit(&[Operand::Name(&key)], "Do")?;
        self.pop()
    }

    /// A stencil mask painted with the current fill colour (§8.9.6.2): `q cm colour /ImN Do Q`;
    /// bit 1 paints, a spot colourant included.
    pub fn stencil(
        &mut self,
        mask: crate::image::ImageId,
        paint: &Paint,
        m: Affine,
    ) -> Result<(), Error> {
        let index = self.draw.own_image(mask)?;
        if !self.draw.image_entry(index)?.is_stencil() {
            return Err(usage(
                "draw.image_kind",
                "canvas.stencil is only for draw.stencil",
            ));
        }
        self.check_paint(paint)?;
        m.check("stencil mask matrix")?;
        self.push()?;
        self.emit(&numbers(&m.0), "cm")?;
        self.paint(paint, false)?;
        let key = self.name(Res::Image(index));
        self.emit(&[Operand::Name(&key)], "Do")?;
        self.pop()
    }

    /// Bytes written (for checks and tests).
    pub fn content(&self) -> &[u8] {
        self.ops.as_bytes()
    }

    /// `q`; nesting deeper than 28 gives the warning `draw.nesting` (Annex C).
    pub(crate) fn push(&mut self) -> Result<(), Error> {
        self.emit(&[], "q")?;
        self.depth += 1;
        if self.depth > NESTING && !self.nesting_warned {
            self.nesting_warned = true;
            self.warnings.push(warning(
                "draw.nesting",
                format!("q nesting is deeper than {NESTING} (Annex C)"),
            ));
        }
        Ok(())
    }

    pub(crate) fn pop(&mut self) -> Result<(), Error> {
        self.depth = self.depth.saturating_sub(1);
        self.emit(&[], "Q")
    }

    /// An operator; the drawing bytes stay within `drawing_bytes`.
    pub(crate) fn emit(&mut self, operands: &[Operand<'_>], operator: &str) -> Result<(), Error> {
        self.ops
            .op(operands, operator)
            .map_err(|error| usage("draw.number", error.message))?;
        if self.ops.len() > self.draw.limits.drawing_bytes {
            return Err(limit(
                "draw.drawing_bytes",
                format!(
                    "the drawing has more than {} bytes of operators",
                    self.draw.limits.drawing_bytes
                ),
            ));
        }
        Ok(())
    }

    /// Name of a resource in the drawing: at first use, the next one in its category.
    pub(crate) fn name(&mut self, res: Res) -> Vec<u8> {
        if let Some(known) = self.names.get(&res) {
            return known.clone();
        }
        let counter = self.counters.entry(res.prefix()).or_insert(0);
        *counter += 1;
        let key = format!("{}{}", res.prefix(), counter).into_bytes();
        self.names.insert(res, key.clone());
        self.order.push((res.kind(), key.clone(), res));
        if matches!(res, Res::Ink(_) | Res::Set(_)) {
            self.inks = true;
        }
        key
    }

    /// The colour is checked: the registry entries are its own, the values are within limits.
    pub(crate) fn check_paint(&self, paint: &Paint) -> Result<(), Error> {
        match paint {
            Paint::Gray(value) => {
                within(*value, 0.0, 1.0, "draw.color", "Gray")?;
            }
            Paint::Rgb(values) => {
                for value in values {
                    within(*value, 0.0, 1.0, "draw.color", "RGB")?;
                }
            }
            Paint::Cmyk(values) => {
                for value in values {
                    within(*value, 0.0, 1.0, "draw.color", "CMYK")?;
                }
            }
            Paint::Lab(values) => check_lab(values)?,
            Paint::Ink(id, tint) => {
                self.draw.own_ink(*id)?;
                check_tint(*tint)?;
            }
            Paint::Icc(id, values) => {
                let index = self.draw.own_icc(*id)?;
                let channels = usize::from(self.draw.icc_channels(index)?);
                if values.len() != channels {
                    return Err(usage(
                        "draw.color",
                        format!("values {}, profile channels {channels}", values.len()),
                    ));
                }
                for value in values {
                    within(*value, 0.0, 1.0, "draw.color", "ICC")?;
                }
            }
            Paint::Set(id, tints) => {
                let index = self.draw.own_set(*id)?;
                let members = self.draw.set_entry(index)?.members.len();
                if tints.len() != members {
                    return Err(usage(
                        "draw.color",
                        format!("tints {}, set members {members}", tints.len()),
                    ));
                }
                for tint in tints {
                    check_tint(*tint)?;
                }
            }
        }
        Ok(())
    }

    /// Operators of the fill or stroke colour.
    pub(crate) fn paint(&mut self, paint: &Paint, stroke: bool) -> Result<(), Error> {
        let pick = |fill: &'static str, line: &'static str| if stroke { line } else { fill };
        match paint {
            Paint::Gray(value) => self.emit(&[Operand::Num(*value)], pick("g", "G")),
            Paint::Rgb(values) => self.emit(&numbers(values), pick("rg", "RG")),
            Paint::Cmyk(values) => self.emit(&numbers(values), pick("k", "K")),
            Paint::Lab(values) => self.space(Res::Lab, values, stroke),
            Paint::Ink(id, tint) => {
                let index = self.draw.own_ink(*id)?;
                self.space(Res::Ink(index), &[*tint], stroke)
            }
            Paint::Set(id, tints) => {
                let index = self.draw.own_set(*id)?;
                self.space(Res::Set(index), tints, stroke)
            }
            Paint::Icc(id, values) => {
                let index = self.draw.own_icc(*id)?;
                self.space(Res::Icc(index), values, stroke)
            }
        }
    }

    /// `/CsN cs v… scn` (or `CS`/`SCN`).
    fn space(&mut self, res: Res, values: &[f64], stroke: bool) -> Result<(), Error> {
        let key = self.name(res);
        self.emit(&[Operand::Name(&key)], if stroke { "CS" } else { "cs" })?;
        self.emit(&numbers(values), if stroke { "SCN" } else { "scn" })
    }

    /// Line parameters: `w J j M d` anew each time.
    pub(crate) fn line(&mut self, line: &Line) -> Result<(), Error> {
        self.emit(&[Operand::Num(line.width)], "w")?;
        let cap = match line.cap {
            Cap::Butt => 0,
            Cap::Round => 1,
            Cap::Square => 2,
        };
        let join = match line.join {
            Join::Miter => 0,
            Join::Round => 1,
            Join::Bevel => 2,
        };
        self.emit(&[Operand::Int(cap)], "J")?;
        self.emit(&[Operand::Int(join)], "j")?;
        self.emit(&[Operand::Num(line.miter)], "M")?;
        let (array, phase) = match &line.dash {
            Some((array, phase)) => (numbers(array), *phase),
            None => (Vec::new(), 0.0),
        };
        self.emit(&[Operand::Array(&array), Operand::Num(phase)], "d")
    }

    /// Path segments.
    pub(crate) fn path(&mut self, path: &Path) -> Result<(), Error> {
        for segment in path.segments() {
            match segment {
                Segment::Move(x, y) => self.emit(&numbers(&[*x, *y]), "m")?,
                Segment::Line(x, y) => self.emit(&numbers(&[*x, *y]), "l")?,
                Segment::Curve(values) => self.emit(&numbers(values), "c")?,
                Segment::Rect(x, y, w, h) => self.emit(&numbers(&[*x, *y, *w, *h]), "re")?,
                Segment::Close => self.emit(&[], "h")?,
            }
        }
        Ok(())
    }
}
