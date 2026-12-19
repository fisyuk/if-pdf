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
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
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

/// A one-page file with a fill in Lab, with components beyond its `/Range`, and a fill in Indexed.
fn lab_file() -> Vec<u8> {
    let page =
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources << /ColorSpace << /L \
                 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>] /I [/Indexed \
                 /DeviceRGB 3 <00000040408080C0C0FFFFFF>] >> >> \
                 /Contents 4 0 R>>";
    let body: [&[u8]; 4] = [
        b"<</Type /Catalog /Pages 2 0 R>>",
        b"<</Type /Pages /Kids [3 0 R] /Count 1>>",
        page,
        &stream(
            "",
            b"/L cs 50 120 -140 scn 0 0 1 1 re f /I cs 1.7 scn 0 0 1 1 re f",
        ),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in body.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 5\n0000000000 65535 f\r\n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<</Size 5 /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// T2 of S1-197 (lever (c)): a row of shading colours through
/// [`Converter::convert_shade_row`] gives the values, notes, marks and `spent` of the same colours
/// through [`Converter::convert_shade`] one by one: `DeviceRGB` to the CMYK planes and to an RGB
/// target, Lab beyond its `/Range` (a space with marks) and Indexed with fractional indices (a
/// space with a note, `pdf.by_standard`). The row repeats colours
/// (the last result of the record, another record memory) and changes them.
#[test]
fn shade_row_equals_single_calls() {
    let doc = Document::open(Bytes::from(lab_file()), &ifpdf_model::Limits::default()).unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = crate::planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut fills = Fills::default();
    interpreter.run(&page, &mut fills).unwrap();
    let (indexed, _) = fills.0.pop().unwrap();
    let (lab, _) = fills.0.pop().unwrap();
    assert!(matches!(&*lab, ColorSpace::Lab(_)));
    assert!(matches!(&*indexed, ColorSpace::Indexed { .. }));
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let rgb_row = [
        0.1, 0.2, 0.3, 0.1, 0.2, 0.3, 0.9, 0.5, 0.0, 0.25, 0.75, 1.0, 0.25, 0.75, 1.0, 0.1, 0.2,
        0.3,
    ];
    let lab_row = [
        50.0, 120.0, -140.0, 50.0, 120.0, -140.0, 70.0, 10.0, 20.0, 30.0, -90.0, 90.0, 30.0, -90.0,
        90.0, 50.0, 120.0, -140.0,
    ];
    // 1.499995: the index by the standard is 1, by the rule of gs 2 (a note).
    let indexed_row = [1.499995, 1.499995, 0.2, 2.5, 2.5, 1.499995];
    let rows: [(&Arc<ColorSpace>, &[f32], usize); 3] = [
        (&rgb, &rgb_row, 3),
        (&lab, &lab_row, 3),
        (&indexed, &indexed_row, 1),
    ];
    for (space, row, n) in rows {
        for rgb_target in [false, true] {
            let run = |by_row: bool| {
                let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
                if rgb_target {
                    c.set_target(Target::Process(GroupSpace::device(crate::link::Model::Rgb)));
                }
                let mut values = Vec::new();
                for colour in row.chunks(n) {
                    let mut out = vec![0u16; planes.count()];
                    let intent = Intent::RelativeColorimetric;
                    let painted = if by_row {
                        c.convert_shade_row(space, colour, intent, &mut out)
                    } else {
                        c.convert_shade(space, colour, intent, &mut out)
                    };
                    values.push((format!("{painted:?}"), out));
                }
                if by_row {
                    c.shade_row_end();
                }
                let marks = c.gray_pending;
                let spent = format!("{:?}", c.spent());
                (values, marks, spent, c.finish())
            };
            let single = run(false);
            if std::ptr::eq(space, &lab) && !rgb_target {
                assert!(single.1 != 0, "{single:?}");
            }
            if std::ptr::eq(space, &indexed) {
                assert!(single.3 != Notes::default(), "{single:?}");
            }
            assert_eq!(run(true), single);
        }
    }
}
