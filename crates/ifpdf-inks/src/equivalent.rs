//! Equivalent of an ink definition for `ifpdf_info` (brief S1-43, R2): CMYK at tint 1 — only for
//! the alternates DeviceCMYK (values of the tint transform clamped to [0, 1]) and DeviceGray (C = M
//! = Y = 0, K = 1 − g, ISO 32000-1 §10.3.3); for other alternates the answer depends on the profile
//! — `None`. The function — by the evaluator `ifpdf_color::function` with the gs reading (as the
//! equivalent of `separate`, S1-16).
use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Limits, Reading};
use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::Document;

/// The hook `ifpdf_info::Equivalent`: the space of the first registration (Separation or DeviceN)
/// and the component number; for DeviceN, the function with the unit vector of the component. The
/// decompression comes from the shared `work` budget of the `info` call (security review).
pub fn equivalent(
    doc: &Document,
    space: &ColorSpace,
    component: usize,
    work: &mut ifpdf_model::filter::Work,
) -> Option<[f64; 4]> {
    let (alternate, tint, inputs) = match space {
        ColorSpace::Separation {
            alternate, tint, ..
        } => (alternate, tint, 1),
        ColorSpace::DeviceN {
            names,
            alternate,
            tint,
            ..
        } => (alternate, tint, names.len()),
        _ => return None,
    };
    if component >= inputs
        || !matches!(**alternate, ColorSpace::DeviceCMYK | ColorSpace::DeviceGray)
    {
        return None;
    }
    let limits = Limits::default();
    let mut reader = Reader {
        doc,
        limits: &limits,
        work,
        reading: Reading::Gs,
    };
    let node = match tint {
        Src::Value(value) => Node::Value(value.clone()),
        Src::Inline(object) => Node::Object(object.clone()),
    };
    let function = Function::parse(&mut reader, node).ok()?.ok()?;
    if function.inputs() != inputs {
        return None;
    }
    let mut tones = vec![0f32; inputs];
    *tones.get_mut(component)? = 1.0;
    let mut outputs = vec![0f32; function.outputs().max(4)];
    function.eval(&tones, &mut outputs, Reading::Gs).ok()?;
    let clamp = |value: f32| f64::from(value).clamp(0.0, 1.0);
    match **alternate {
        ColorSpace::DeviceCMYK if function.outputs() >= 4 => Some([
            clamp(*outputs.first()?),
            clamp(*outputs.get(1)?),
            clamp(*outputs.get(2)?),
            clamp(*outputs.get(3)?),
        ]),
        ColorSpace::DeviceGray if function.outputs() >= 1 => {
            Some([0.0, 0.0, 0.0, 1.0 - clamp(*outputs.first()?)])
        }
        _ => None,
    }
}
