//! The shared link table of the converter (S1-178, K9): the weak file link record lives only as
//! long as the leaves of its converter, with a table as without one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ifpdf_content::{ColorSpace, Flow, Interpreter, Paint, PaintKind, Sink};
use ifpdf_model::{Bytes, Document};

use super::*;
use crate::testing;

/// A store of a test: a map and the hits.
#[derive(Default)]
struct Store {
    links: Mutex<BTreeMap<LinkKey, SharedLink>>,
    hits: Mutex<u64>,
}

impl LinkStore for Store {
    fn get(&self, key: &LinkKey) -> Option<SharedLink> {
        let found = self.links.lock().unwrap().get(key).cloned();
        if found.is_some() {
            *self.hits.lock().unwrap() += 1;
        }
        found
    }

    fn put(&self, key: LinkKey, link: SharedLink, _bytes: u64) {
        self.links.lock().unwrap().insert(key, link);
    }
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A one-page file with one fill in `/ICCBased` of the CMYK profile `profile`.
fn file(profile: &[u8]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    all.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources << /ColorSpace << /P \
          [/ICCBased 5 0 R] >> >> /Contents 4 0 R>>"
            .to_vec(),
    );
    all.insert(4, stream("", b"/P cs 0.2 0.4 0.6 0.1 scn 0 0 1 1 re f"));
    all.insert(5, stream("/N 4", profile));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (number, body) in &all {
        offsets.push(out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f\r\n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<</Size 6 /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

#[derive(Default)]
struct Fills(Vec<(Arc<ColorSpace>, Vec<f32>)>);

impl Sink for Fills {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { fill: Some(_), .. } = paint.kind {
            let color = &paint.state.fill;
            let components = color.components.iter().map(|&c| c as f32).collect();
            self.0.push((color.space.clone(), components));
        }
        Flow::Continue
    }
}

/// K9: a converter on the plates paints the fill, its space record (the leaf and its link) is
/// dropped while the weak link record stays, and it paints the fill again: the second paint builds
/// the link again and charges `links`, with a table (served by it) as without one. The profile is
/// PSO: the default output profile is ISO coated, and a source equal to it takes no link.
#[test]
fn weak_link_record_not_kept_alive() {
    let profile = testing::recipe(testing::PSO);
    let doc = Document::open(
        Bytes::from(file(profile.bytes().unwrap())),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = crate::planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut fills = Fills::default();
    interpreter.run(&page, &mut fills).unwrap();
    let (space, components) = fills.0.pop().unwrap();
    assert!(matches!(&*space, ColorSpace::IccBased { .. }));

    let store = Arc::new(Store::default());
    let table = LinkTable::new(store.clone());
    let options = Options::default();
    let mut outputs = Vec::new();
    for table in [None, Some(table)] {
        let mut converter = Converter::with_table(&doc, &planes, &options, table).unwrap();
        assert!(matches!(converter.target, Target::Planes));
        let mut paint = || {
            let mut values = vec![0u16; planes.count()];
            converter
                .convert(
                    &space,
                    &components,
                    Intent::RelativeColorimetric,
                    &mut values,
                )
                .unwrap();
            values
        };
        let first = paint();
        drop(paint);
        let record = converter
            .cache
            .take(&Key::Space(Arc::as_ptr(&space) as usize));
        assert!(matches!(record, Some(Cached::Space(_))));
        drop(record);
        let mut values = vec![0u16; planes.count()];
        converter
            .convert(
                &space,
                &components,
                Intent::RelativeColorimetric,
                &mut values,
            )
            .unwrap();
        assert_eq!(first, values);
        assert_eq!(converter.spent().links, 2);
        outputs.push(values);
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(*store.hits.lock().unwrap(), 1);
}
