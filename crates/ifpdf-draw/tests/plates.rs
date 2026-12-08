//! The plates of the own renderer and the colourants of the interpreter on scenes (brief S1-27, A4,
//! A5): the expectation by a formula (`common::scenes`). The comparison with Ghostscript is the
//! stand `render_stand` on the list of the `scenes` example.
mod common;

use common::required;
use common::scenes::{self, Scene};
use ifpdf_content::{Interpreter, Options as ContentOptions};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, Samples, render};

/// The OCG numbers whose print (`/Usage /Print /PrintState`) diverges from the view (`/Usage /View
/// /ViewState`), in the order of `/OCProperties /OCGs`.
fn split_layers(doc: &Document) -> Vec<u32> {
    use ifpdf_cos::{Body, Object};
    let get = |object: &Object| -> Option<Object> {
        match object {
            Object::Ref(id) => match &doc.get(*id).ok()??.body {
                Body::Object(object) => Some(object.clone()),
                Body::Stream(_) => None,
            },
            other => Some(other.clone()),
        }
    };
    let Some(Object::Dict(properties)) = doc.catalog().get(b"OCProperties").and_then(get) else {
        return Vec::new();
    };
    let Some(Object::Array(groups)) = properties.get(b"OCGs").and_then(get) else {
        return Vec::new();
    };
    let state = |ocg: &ifpdf_cos::Dict, event: &[u8], key: &[u8]| {
        ocg.get(b"Usage")
            .and_then(get)
            .and_then(|usage| usage.as_dict().and_then(|u| u.get(event)).and_then(get))
            .and_then(|entry| entry.as_dict().and_then(|e| e.get(key)).cloned())
    };
    groups
        .iter()
        .filter_map(|group| {
            let id = group.as_ref_id()?;
            let Some(Object::Dict(ocg)) = get(group) else {
                return None;
            };
            (state(&ocg, b"View", b"ViewState") != state(&ocg, b"Print", b"PrintState"))
                .then_some(id.num)
        })
        .collect()
}

/// A scene after writing and opening: the plates of each page with the expectation — as the
/// expectation, the colourants — as the expectation; the document and the interpreter without
/// remarks.
fn check(scene: &Scene, tables: &[&str]) {
    let doc = Document::open(Bytes::from(scene.bytes()), &Limits::default()).unwrap();
    assert!(doc.warnings().is_empty(), "{:?}", doc.warnings());
    // A8: the required keys by the ISO 32000-1 tables.
    let report = required::check(&doc);
    assert!(
        report.missing.is_empty(),
        "{}: {:?}",
        scene.name,
        report.missing
    );
    for table in tables {
        assert!(
            report.checked.contains_key(table),
            "{}: no object of table {table}: {:?}",
            scene.name,
            report.checked
        );
    }
    let interpreter = Interpreter::new(&doc, ContentOptions::default()).unwrap();
    // `pdf.gs_reading` is information of the model: the layer's print by `/AS` (as gs) diverges
    // from the view by `/D` (§8.11.4.5); every layer with `view` ≠ `print` gives it (R11) — exactly
    // these layers, once each.
    let split = split_layers(&doc);
    let noted: Vec<(&str, Option<u32>)> = interpreter
        .warnings
        .iter()
        .map(|warning| (warning.code, warning.object.map(|id| id.num)))
        .collect();
    let want: Vec<(&str, Option<u32>)> = split
        .iter()
        .map(|num| ("pdf.gs_reading", Some(*num)))
        .collect();
    assert_eq!(noted, want, "{}", scene.name);
    let interpreter = interpreter.value;
    for (index, expect) in scene.pages.iter().enumerate() {
        let number = index + 1;
        let page = doc.page(number).unwrap().unwrap();
        let outcome = interpreter.inks(&page).unwrap();
        assert!(
            outcome.warnings.is_empty() && outcome.repairs.is_empty(),
            "{} page {number}: {:?} {:?}",
            scene.name,
            outcome.warnings,
            outcome.repairs
        );
        let rendered = render(&doc, &page, &Options::default()).unwrap();
        // `pdf.by_standard` — the render draws a stroke per ISO 32000-1 where gs differs (S1-24);
        // `pdf.gs_reading` — layers, as above: information, not remarks on the file.
        assert!(
            rendered.warnings.iter().all(|warning| match warning.code {
                "pdf.by_standard" => true,
                "pdf.gs_reading" => warning.object.is_some_and(|id| split.contains(&id.num)),
                _ => false,
            }),
            "{} page {number}: {:?}",
            scene.name,
            rendered.warnings
        );
        let Some(expect) = expect else { continue };
        let spots: Vec<&[u8]> = outcome.inks.spots.iter().map(|n| n.as_bytes()).collect();
        let want: Vec<&[u8]> = expect.spots.iter().map(|s| s.as_bytes()).collect();
        assert_eq!(spots, want, "{} page {number}: colourants", scene.name);
        assert_eq!(
            outcome.inks.all, expect.all,
            "{} page {number}: All",
            scene.name
        );
        let plates = &rendered.plates;
        assert_eq!((plates.width, plates.height), (expect.width, expect.height));
        let planes = expect.planes();
        let slack = expect.slack();
        let glyphs = expect.glyphs();
        let inside = |name: &str, i: usize| {
            let (x, y) = (
                i as u32 % expect.width,
                expect.height - 1 - i as u32 / expect.width,
            );
            glyphs.iter().any(|(plane, [x0, y0, x1, y1])| {
                *plane == name && (*x0..*x1).contains(&x) && (*y0..*y1).contains(&y)
            })
        };
        let names: Vec<&[u8]> = plates.planes.iter().map(|p| p.name.as_bytes()).collect();
        let want_names: Vec<&[u8]> = planes.iter().map(|(n, _)| n.as_bytes()).collect();
        assert_eq!(names, want_names, "{} page {number}: plates", scene.name);
        for (plane, (name, want)) in plates.planes.iter().zip(&planes) {
            let Samples::U8(got) = &plane.samples else {
                panic!("not 8 bits");
            };
            // Text lines (`Op::Glyphs`): the plate is free, but painted somewhere.
            for (plane_name, [x0, y0, x1, y1]) in &glyphs {
                if plane_name != name {
                    continue;
                }
                let inked = (*y0..*y1).any(|y| {
                    (*x0..*x1)
                        .any(|x| got[((expect.height - 1 - y) * expect.width + x) as usize] != 0)
                });
                assert!(
                    inked,
                    "{} page {number}: the text string is empty",
                    scene.name
                );
            }
            let off = |(i, (a, b)): (usize, (&u8, &u8))| {
                a.abs_diff(*b) > slack[i] && !inside(name.as_str(), i)
            };
            if got.iter().zip(want).enumerate().any(off) {
                let first = got.iter().zip(want).enumerate().position(off).unwrap_or(0);
                let (x, y) = (first as u32 % expect.width, first as u32 / expect.width);
                let diff = got.iter().zip(want).enumerate().filter(|p| off(*p)).count();
                panic!(
                    "{} page {number}, plate {name}: {diff} samples differ; the first — x {x}, row {y}: {} against {}",
                    scene.name, got[first], want[first]
                );
            }
        }
    }
}

#[test]
fn levels_by_rule() {
    // The `tiffsep` measurements (`research/20` §3.5): 0.1 → 25, 0.25 → 63, 0.5 → 127, 0.75 → 191.
    for (c, level) in [
        (0.1, 25),
        (0.25, 63),
        (0.3, 76),
        (0.5, 127),
        (0.75, 191),
        (1.0, 255),
        (0.0, 0),
    ] {
        assert_eq!(scenes::level_k(c), level, "{c}");
    }
    assert_eq!(scenes::level_t(0.5), 127);
    assert_eq!(scenes::level_t(0.25), 63);
    assert_eq!(scenes::level_t(1.0), 255);
}

#[test]
fn part1_plates() {
    check(
        &scenes::part1(),
        &[
            "28",
            "29",
            "30",
            "38",
            "38 (тип 0, 4)",
            "40",
            "71",
            "72",
            "95",
        ],
    );
}

#[test]
fn part2_plates() {
    check(
        &scenes::part2(),
        &[
            "28", "29", "30", "38", "40", "58", "95", "98", "100", "101", "103", "144", "147",
            "315", "317",
        ],
    );
}

#[test]
fn part3_plates() {
    check(
        &scenes::part3(),
        &[
            "28", "29", "30", "38", "40", "58", "95", "98", "100", "101", "103", "117", "121",
            "122", "126", "127",
        ],
    );
}

#[test]
fn part4_plates() {
    check(
        &scenes::part4(),
        &[
            "28", "29", "30", "38", "40", "58", "89", "95", "98", "100", "101", "103", "117",
            "121", "122", "126", "127", "145",
        ],
    );
}

#[test]
fn a10_one_object_each() {
    use common::{array_head, count, has_name};
    use ifpdf_cos::Object;
    let doc = Document::open(Bytes::from(scenes::part4().bytes()), &Limits::default()).unwrap();
    // A mark is one form XObject for 8 placements (2 sheets × 4 corners); the second form XObject
    // is the transparency group of p. 4.
    let form = |o: &Object, group: bool| {
        has_name(o, b"Subtype", b"Form")
            && o.as_dict()
                .is_some_and(|d| d.get(b"Group").is_some() == group)
    };
    assert_eq!(count(&doc, |o| form(o, false)), 1);
    assert_eq!(count(&doc, |o| form(o, true)), 1);
    // The space of each colourant is one object.
    for ink in ["CutContour", "All", "Лак", "Голубая"] {
        let spaces = count(&doc, |o| {
            array_head(o, b"Separation")
                && matches!(o, Object::Array(items)
                    if items.get(1).and_then(Object::as_name) == Some(ink.as_bytes()))
        });
        assert_eq!(spaces, 1, "{ink}");
    }
    // Images: JPEG, PNG and its `/SMask`, a stencil mask, raw ones — one object each; the second
    // sheet places the same ones.
    assert_eq!(count(&doc, |o| has_name(o, b"Subtype", b"Image")), 5);
    assert_eq!(count(&doc, |o| has_name(o, b"Subtype", b"Type0")), 1);
}
