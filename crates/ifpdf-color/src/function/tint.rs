//! The tint check of a target (brief S1-184, D2): whether a Separation or DeviceN space, at the
//! components of a paint, is painted through its tint function on the target and the function
//! leaves fewer results than outputs ([`Fault::FewResults`]). gs 10.08 stops on such a paint under
//! `-dPDFSTOPONERROR` on the devices that paint the colour through the tint function (measures
//! `s1184`, `s1184_dev` of `docs/tasks/S1-184/measurements.md`); the content run asks the check
//! there ([`ifpdf_content::TintCheck`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use ifpdf_content::{ColorSpace, Src, TintCheck};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Name, ObjId, Object};

use super::{Fault, Function, Node, Reader};
use crate::{Limits, Reading};

/// The colourants a target paints through the tint function of their space.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TintTarget {
    /// Every colourant: a composite RGB or gray target, `txtwrite`, the `pdfwrite` check.
    Every,
    /// These colourants: a CMYK target without their plates paints them through the tint
    /// function (the colourants it lacks); the others have a plate. Inside a soft mask group
    /// every colourant (the `mask` of [`TintCheck::fewer`]).
    These(BTreeSet<Name>),
}

/// What the check keeps between calls: the functions parsed by object, the decompression budget
/// and the function steps left.
struct Kept {
    functions: BTreeMap<ObjId, Option<Arc<Function>>>,
    memory: usize,
    work: Work,
    ops_left: u64,
}

/// The tint check of `target` within `limits`: `true` for a space of the document where a colourant of
/// the space is painted through the tint function on the target or inside a soft mask group
/// ([`painted`]) and the function,
/// parsed once per function object and evaluated at the components, gives
/// [`Fault::FewResults`]. A function that does not parse, does not fit the space (its inputs or
/// outputs) or is over a limit: `false`, the converter decides on it.
pub fn tint_check(limits: Limits, target: TintTarget) -> TintCheck {
    let kept = Mutex::new(Kept {
        functions: BTreeMap::new(),
        memory: 0,
        work: Work::new(limits.decoded),
        ops_left: limits.function_ops,
    });
    TintCheck::new(move |doc, space, components, mask| {
        let (tint, alternate) = match space {
            ColorSpace::Separation {
                tint, alternate, ..
            }
            | ColorSpace::DeviceN {
                tint, alternate, ..
            } => (tint, alternate),
            _ => return false,
        };
        if !painted(space, &target, mask) {
            return false;
        }
        let Ok(mut kept) = kept.lock() else {
            return false;
        };
        let Some(function) = kept.function(doc, &limits, tint) else {
            return false;
        };
        if function.inputs() != components.len() || function.outputs() != alternate.components() {
            return false;
        }
        kept.fewer(&function, components)
    })
}

/// Whether a colourant of the Separation or DeviceN `space` is painted through the tint function
/// on `target`: every colourant, or one of the list; inside a soft mask group (`mask`) every
/// colourant on either target, the colour converted into the group's colour space (ISO 32000-2
/// §11.7.2); the special names `All` and `None` never (§8.6.6.4: no tint transform paints them),
/// a name cut to them at byte 0 is a colourant ([`ColorSpace::cut_name`]).
fn painted(space: &ColorSpace, target: &TintTarget, mask: bool) -> bool {
    let names = match space {
        ColorSpace::Separation { name, .. } => std::slice::from_ref(name),
        ColorSpace::DeviceN { names, .. } => names.as_slice(),
        _ => return false,
    };
    names.iter().enumerate().any(|(index, name)| {
        let special = matches!(name.as_bytes(), b"All" | b"None") && !space.cut_name(index);
        !special
            && match target {
                TintTarget::Every => true,
                TintTarget::These(list) => mask || list.contains(name),
            }
    })
}

impl Kept {
    /// The tint function of `tint`: by object from the cache, a direct one parsed at each call.
    fn function(&mut self, doc: &Document, limits: &Limits, tint: &Src) -> Option<Arc<Function>> {
        let node = match tint {
            Src::Value(value) => Node::Value(value.clone()),
            Src::Inline(object) => Node::Object(object.clone()),
        };
        let id = match &node {
            Node::Value(value) => match value.object() {
                Some(Object::Ref(id)) => Some(*id),
                _ => value.id(),
            },
            Node::Object(_) => None,
        };
        if let Some(id) = id
            && let Some(found) = self.functions.get(&id)
        {
            return found.clone();
        }
        let mut reader = Reader {
            doc,
            limits,
            work: &mut self.work,
            reading: Reading::Gs,
        };
        let parsed = match Function::parse(&mut reader, node) {
            Ok(Ok(function)) if function.memory() <= limits.cache => Some(Arc::new(function)),
            _ => None,
        };
        if let Some(id) = id {
            let memory = parsed.as_ref().map_or(64, |function| function.memory());
            if self.memory.saturating_add(memory) > limits.cache {
                self.functions.clear();
                self.memory = 0;
            }
            self.memory += memory;
            self.functions.insert(id, parsed.clone());
        }
        parsed
    }

    /// Whether `function` at `components` leaves fewer results than outputs; over the function
    /// steps left, `false`.
    fn fewer(&mut self, function: &Function, components: &[f64]) -> bool {
        let cost = function.cost();
        if cost > self.ops_left {
            return false;
        }
        self.ops_left -= cost;
        let input: Vec<f32> = components.iter().map(|&value| value as f32).collect();
        let mut output = vec![0f32; function.outputs()];
        matches!(
            function.eval(&input, &mut output, Reading::Gs),
            Err(Fault::FewResults)
        )
    }
}
