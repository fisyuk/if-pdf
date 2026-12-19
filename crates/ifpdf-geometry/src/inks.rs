//! The inks of a paint (D4; ISO 32000-2, 8.6.6.4, 8.6.6.5), by the rule of `ifpdf-info`'s `inks`
//! and [`ColorSpace::process_plane`].
use ifpdf_content::{Color, ColorSpace, PROCESS_NAMES, Src, no_ink};
use ifpdf_model::Object;

/// The inks of a part before interning.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Found {
    /// Name and tint; `None`: it varies.
    pub(crate) inks: Vec<(Vec<u8>, Option<f32>)>,
    pub(crate) converted: bool,
    /// The space, or the base of an Indexed space or an uncoloured tiling pattern, is a
    /// Separation.
    pub(crate) separation: bool,
    /// The part paints nothing (a Separation `None`).
    pub(crate) nothing: bool,
}

impl Found {
    fn process(tints: [Option<f32>; 4], converted: bool) -> Found {
        Found {
            inks: PROCESS_NAMES
                .iter()
                .zip(tints)
                .map(|(name, tint)| (name.to_vec(), tint))
                .collect(),
            converted,
            ..Found::default()
        }
    }

    /// Every tint `None`.
    pub(crate) fn varying(mut self) -> Found {
        for ink in &mut self.inks {
            ink.1 = None;
        }
        self
    }
}

fn tint(value: Option<&f64>) -> Option<f32> {
    value.map(|v| v.clamp(0.0, 1.0) as f32)
}

/// The inks of `space` at `components` (`None`: the tints vary).
pub(crate) fn of_space(space: &ColorSpace, components: Option<&[f64]>) -> Found {
    let at = |index: usize| match components {
        Some(values) => tint(values.get(index)),
        None => None,
    };
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } if space.is_all() => Found {
            inks: vec![(b"All".to_vec(), at(0))],
            separation: matches!(space, ColorSpace::Separation { .. }),
            ..Found::default()
        },
        ColorSpace::Separation { name, cut, .. } => {
            if no_ink(name.as_bytes()) {
                if *cut {
                    // Drawn through its alternate with no plate of its own.
                    return Found::process([None; 4], true);
                }
                return Found {
                    nothing: true,
                    ..Found::default()
                };
            }
            Found {
                inks: vec![(name.as_bytes().to_vec(), at(0))],
                separation: true,
                ..Found::default()
            }
        }
        ColorSpace::DeviceN { names, .. } => {
            let mut inks = Vec::with_capacity(names.len());
            for (index, name) in names.iter().enumerate() {
                if no_ink(name.as_bytes()) && !space.cut_name(index) {
                    continue;
                }
                let ink = match space.process_plane(index) {
                    Some(plane) => PROCESS_NAMES
                        .get(plane)
                        .copied()
                        .unwrap_or_default()
                        .to_vec(),
                    None => name.as_bytes().to_vec(),
                };
                inks.push((ink, at(index)));
            }
            Found {
                inks,
                ..Found::default()
            }
        }
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => {
            Found::process([at(0), at(1), at(2), at(3)], false)
        }
        ColorSpace::DeviceGray => {
            let black = components
                .and_then(|values| values.first())
                .map(|g| 1.0 - g);
            Found::process(
                [Some(0.0), Some(0.0), Some(0.0), tint(black.as_ref())],
                false,
            )
            .only_black()
        }
        ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } => {
            let looked = components
                .and_then(|values| values.first())
                .and_then(|index| looked_up(base, *hival, lookup, *index));
            of_space(base, looked.as_deref())
        }
        ColorSpace::Pattern { base: Some(base) } => of_space(base, components),
        ColorSpace::Pattern { base: None } => Found::default(),
        _ => Found::process([None; 4], true),
    }
}

impl Found {
    /// DeviceGray paints only `Black`.
    fn only_black(mut self) -> Found {
        self.inks.retain(|(name, _)| name == b"Black");
        self
    }
}

/// The base components of entry `index` of an Indexed table given as a string; a stream table
/// gives `None` (the tints vary): the walk does not decode it.
fn looked_up(base: &ColorSpace, hival: u8, lookup: &Src, index: f64) -> Option<Vec<f64>> {
    let bytes = match lookup.object()? {
        Object::Str(bytes) => bytes.as_slice(),
        _ => return None,
    };
    let m = base.components();
    let at = (index.round().clamp(0.0, f64::from(hival)) as usize).checked_mul(m)?;
    // A short table reads its missing bytes as 0.
    Some(
        (0..m)
            .map(|k| {
                let byte = at.checked_add(k).and_then(|i| bytes.get(i)).copied();
                f64::from(byte.unwrap_or(0)) / 255.0
            })
            .collect(),
    )
}

/// The inks of a colour that is not a pattern, or of an uncoloured tiling pattern's base.
pub(crate) fn of_color(color: &Color<'_>) -> Found {
    of_space(&color.space, Some(&color.components))
}
