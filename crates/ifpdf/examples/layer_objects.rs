//! Brief S1-259 P2, K2: per layer with a processing step (ISO 19593-1), the inks `info_request`
//! lists under the layer (`Data::layer_inks`) against the objects `ifpdf_geometry` finds under it.
//!
//! `layer_objects <list> --out <CSV>`: a list line is 'path' or 'path<TAB>label'; without a label,
//! the line number. One row per step layer, numbers only: the label, the layer's index, the inks of
//! the `layer_inks` sets that hold it, the objects of `PageGeometry::new` (default options, every
//! page) whose `oc` names its group (an `OcEntry::Group` of its object, or an
//! `OcEntry::Membership` whose `groups` hold it), the objects whose membership dictionary, read by
//! `Layers::members`, holds it while its `groups` do not, and the pages geometry refuses.
use std::collections::BTreeSet;
use std::io::Write;

use ifpdf_geometry::{OcEntry, PageGeometry};
use ifpdf_model::{Bytes, Document, ObjId, Object};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [list, flag, out] = args.as_slice() else {
        eprintln!("layer_objects <list> --out <CSV>");
        std::process::exit(2);
    };
    if flag != "--out" {
        eprintln!("layer_objects <list> --out <CSV>");
        std::process::exit(2);
    }
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let Ok(mut file) = std::fs::File::create(out) else {
        eprintln!("the CSV does not open: {out}");
        std::process::exit(2);
    };
    let _ = writeln!(file, "label,layer,inks,objects,ocmd_only,pages_refused");
    for (index, line) in text.lines().enumerate() {
        let mut fields = line.split('\t');
        let path = fields.next().unwrap_or("").trim();
        if path.is_empty() {
            continue;
        }
        let label = fields
            .next()
            .map_or((index + 1).to_string(), str::to_string);
        for row in rows(path) {
            let _ = writeln!(file, "{label},{row}");
        }
        let _ = file.flush();
    }
}

fn id_of(id: ObjId) -> [u32; 2] {
    [id.num, u32::from(id.r#gen)]
}

/// The rows of one file: `layer,inks,objects,ocmd_only,pages_refused`; a refused file, one row
/// `open` or `info`.
fn rows(path: &str) -> Vec<String> {
    let Ok(raw) = std::fs::read(path) else {
        return vec!["read,,,,".to_string()];
    };
    let Ok(doc) = Document::open(Bytes::from(raw), &ifpdf_model::Limits::default()) else {
        return vec!["open,,,,".to_string()];
    };
    let mut request = ifpdf_info::Request::default();
    request.layer_inks = true;
    let Ok(report) = ifpdf_info::info_request(&doc, &request, &ifpdf_host::Cancel::new()) else {
        return vec!["info,,,,".to_string()];
    };
    let data = report.data;
    let steps: Vec<(usize, [u32; 2])> = data
        .layers
        .iter()
        .enumerate()
        .filter(|(_, layer)| layer.processing_step.is_some())
        .map(|(at, layer)| (at, layer.id))
        .collect();
    if steps.is_empty() {
        return Vec::new();
    }
    let layers = doc.layers().unwrap_or_else(|_| doc.layers_absent());
    let options = ifpdf_geometry::Options::default();
    let mut objects = vec![0u64; steps.len()];
    let mut ocmd_only = vec![0u64; steps.len()];
    let mut refused = 0u64;
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            refused += 1;
            continue;
        };
        let Ok(geometry) = PageGeometry::new(&doc, &page, &options) else {
            refused += 1;
            continue;
        };
        for object in geometry.objects() {
            for (at, (_, id)) in steps.iter().enumerate() {
                let mut named = false;
                let mut by_ocmd = false;
                for entry in object.oc.iter() {
                    match entry {
                        OcEntry::Group { object, .. } => named |= object == id,
                        OcEntry::Membership { object, groups } => {
                            if groups.iter().any(|(group, _)| group == id) {
                                named = true;
                            } else if let Some([num, r#gen]) = object {
                                let members = layers
                                    .members(&Object::Ref(ObjId::new(*num, *r#gen as u16)))
                                    .unwrap_or_default();
                                by_ocmd |= members.iter().any(|member| id_of(*member) == *id);
                            }
                        }
                        _ => {}
                    }
                }
                if named {
                    objects[at] += 1;
                } else if by_ocmd {
                    ocmd_only[at] += 1;
                }
            }
        }
    }
    let sets = data.layer_inks.unwrap_or_default();
    steps
        .iter()
        .enumerate()
        .map(|(at, (layer, _))| {
            let inks: BTreeSet<&str> = sets
                .iter()
                .filter(|set| set.layers.contains(layer))
                .flat_map(|set| set.inks.iter().map(|ink| ink.name.as_str()))
                .collect();
            format!(
                "{layer},{},{},{},{refused}",
                inks.len(),
                objects[at],
                ocmd_only[at]
            )
        })
        .collect()
}
