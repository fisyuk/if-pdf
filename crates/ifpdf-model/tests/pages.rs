//! Editing the page tree and the attributes of a leaf (brief S1-26, part 2, A3): synthetics on
//! `ifpdf_cos::testing::Builder`. In each case the in-memory document and the same one after a
//! write (a full `Classic`; appending — `pdfe-incremental/tests/pages.rs`, brief S1-51, T1) and a
//! new open give the same pages and attributes; the set of changed numbers (`Store::changed()`) is
//! the expected one; the untouched objects of the `Classic` output are the same bytes.
mod common;

use std::collections::BTreeSet;

use common::{build, objects, stream};
use ifpdf_cos::Entry;
use ifpdf_model::{
    BoxKind, Bytes, Dict, Document, ErrorKind, Layout, Limits, ObjId, Object, PageSpec, Rect,
    Repair, SaveOptions, Transfer, Version,
};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn rect(left: f64, bottom: f64, right: f64, top: f64) -> Rect {
    Rect {
        left,
        bottom,
        right,
        top,
    }
}

/// A flat tree: root 2 with MediaBox `[0 0 200 100]` and empty resources, pages 10, 11, … with
/// content 100, 101, …; `page` — an addition to the page dictionaries, `catalog` — to the catalog,
/// `extra` — the other bodies.
fn flat_with(n: u32, page: &str, catalog: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 10 + i)).collect();
    let mut list = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            format!(
                "<< /Type /Pages /Count {n} /Kids [{}] /MediaBox [0 0 200 100] /Resources << >> >>",
                kids.join(" ")
            ),
        ),
    ];
    for i in 0..n {
        list.push((
            10 + i,
            format!(
                "<< /Type /Page /Parent 2 0 R /Contents {} 0 R {page} >>",
                100 + i
            ),
        ));
        list.push((100 + i, stream("", &format!("0 g {i} 0 10 10 re f"))));
    }
    list.extend(objects(extra));
    build("1.7", &list, "", &[])
}

fn flat(n: u32) -> Vec<u8> {
    flat_with(n, "", "", &[])
}

/// Three levels with unequal nodes and inheritance at different levels: root 2 `[A=3, 20, B=4]`
/// (MediaBox `[0 0 200 100]`, `/Resources 50 0 R`, `/Rotate 90`); A `[21 22]` (CropBox `[10 10 190
/// 90]`, direct `/Resources`, MediaBox by reference 51); B `[C=5, 25]` (`/Rotate 180`, `/CropBox
/// null`); C `[23 24]` (`/Rotate null`). Page order: 21, 22, 20, 23, 24, 25.
fn deep_with(catalog: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let mut list = objects(&[
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 20 0 R 4 0 R] /Count 6 /MediaBox [0 0 200 100] \
             /Resources 50 0 R /Rotate 90 >>",
        ),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids [21 0 R 22 0 R] /Count 2 \
             /CropBox [10 10 190 90] /Resources << /Font << >> >> /MediaBox 51 0 R >>",
        ),
        (
            4,
            "<< /Type /Pages /Parent 2 0 R /Kids [5 0 R 25 0 R] /Count 3 /Rotate 180 \
             /CropBox null >>",
        ),
        (
            5,
            "<< /Type /Pages /Parent 4 0 R /Kids [23 0 R 24 0 R] /Count 2 /Rotate null >>",
        ),
        (20, "<< /Type /Page /Parent 2 0 R >>"),
        (21, "<< /Type /Page /Parent 3 0 R >>"),
        (22, "<< /Type /Page /Parent 3 0 R >>"),
        (23, "<< /Type /Page /Parent 5 0 R >>"),
        (24, "<< /Type /Page /Parent 5 0 R >>"),
        (25, "<< /Type /Page /Parent 4 0 R >>"),
        (50, "<< >>"),
        (51, "[0 0 300 300]"),
    ]);
    list.push((1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")));
    list.extend(objects(extra));
    build("1.7", &list, "", &[])
}

fn deep() -> Vec<u8> {
    deep_with("", &[])
}

/// The object numbers of the pages in order.
fn pages(doc: &Document) -> Vec<u32> {
    (1..=doc.page_count())
        .map(|n| doc.page(n).unwrap().unwrap().id().unwrap().num)
        .collect()
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

fn set(numbers: &[u32]) -> BTreeSet<u32> {
    numbers.iter().copied().collect()
}

/// What the model reads of a page: the number, the effective boxes, rotation, `/UserUnit`,
/// resources (a dictionary).
#[derive(Debug, PartialEq)]
struct Seen {
    id: u32,
    boxes: Vec<[f64; 4]>,
    rotate: u16,
    user_unit: f64,
    resources: Dict,
}

fn seen(doc: &Document) -> Vec<Seen> {
    (1..=doc.page_count())
        .map(|n| {
            let page = doc.page(n).unwrap().unwrap();
            let boxes = [
                BoxKind::Media,
                BoxKind::Crop,
                BoxKind::Bleed,
                BoxKind::Trim,
                BoxKind::Art,
            ]
            .iter()
            .map(|kind| {
                let r = page.effective(*kind).unwrap().value;
                [r.left, r.bottom, r.right, r.top]
            })
            .collect();
            Seen {
                id: page.id().unwrap().num,
                boxes,
                rotate: page.rotate(),
                user_unit: page.user_unit(),
                resources: page.resources().dict().clone(),
            }
        })
        .collect()
}

fn classic() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    }
}

/// An object body in the file by the xref table.
fn raw(doc: &Document, number: u32) -> Option<Vec<u8>> {
    let file = doc.store().file()?;
    match file.index().entries.get(&number)? {
        Entry::Direct { span, .. } => Some(file.bytes()[span.clone()].to_vec()),
        _ => None,
    }
}

/// Write and a new open: the same pages and attributes; the untouched `Classic` objects — the same
/// bytes.
fn check_saved(doc: &Document) {
    let expected = seen(doc);
    let changed = changed(doc);
    let saved = doc.save(&classic()).unwrap();
    let reopened = open(&saved.bytes);
    assert_eq!(seen(&reopened), expected);
    let numbers: Vec<u32> = doc
        .store()
        .file()
        .unwrap()
        .index()
        .entries
        .keys()
        .copied()
        .collect();
    for number in numbers {
        if changed.contains(&number) {
            continue;
        }
        if let Some(before) = raw(doc, number) {
            assert_eq!(raw(&reopened, number), Some(before), "object {number}");
        }
    }
}

fn kind(error: ifpdf_model::Error) -> ErrorKind {
    error.kind
}

// --- insert_pages ------------------------------------------------------------------------

#[test]
fn insert_at_start_middle_and_end() {
    let source = flat(3);
    for (at, expected) in [
        (1, vec![0, 10, 11, 12]),
        (2, vec![10, 0, 11, 12]),
        (4, vec![10, 11, 12, 0]),
    ] {
        let mut doc = open(&source);
        let ids = doc
            .insert_pages(at, &[PageSpec::new(rect(0.0, 0.0, 300.0, 400.0))])
            .unwrap();
        assert_eq!(ids.len(), 1);
        let new = ids[0].num;
        let expected: Vec<u32> = expected
            .into_iter()
            .map(|n| if n == 0 { new } else { n })
            .collect();
        assert_eq!(pages(&doc), expected);
        assert_eq!(changed(&doc), set(&[2, new]));
        let page = doc.page(at).unwrap().unwrap();
        assert_eq!(page.media_box(), rect(0.0, 0.0, 300.0, 400.0));
        assert!(page.contents().unwrap().value.is_empty());
        assert!(page.resources().dict().is_empty());
        check_saved(&doc);
    }
}

#[test]
fn insert_into_a_single_page_document_and_several_at_once() {
    let mut doc = open(&flat(1));
    let specs = [
        PageSpec::new(rect(0.0, 0.0, 10.0, 20.0)),
        PageSpec::new(rect(0.0, 0.0, 30.0, 40.0)),
    ];
    let ids = doc.insert_pages(2, &specs).unwrap();
    // The numbers of new objects — in the order of `specs`.
    assert!(ids[0].num < ids[1].num);
    assert_eq!(pages(&doc), vec![10, ids[0].num, ids[1].num]);
    assert_eq!(
        doc.page(3).unwrap().unwrap().media_box(),
        rect(0.0, 0.0, 30.0, 40.0)
    );
    check_saved(&doc);
}

/// A node whose chain gives CropBox and `/Rotate`: a new page does not inherit them.
#[test]
fn inserted_page_inherits_nothing() {
    let mut doc = open(&deep());
    let ids = doc
        .insert_pages(1, &[PageSpec::new(rect(0.0, 0.0, 50.0, 60.0))])
        .unwrap();
    let new = ids[0].num;
    assert_eq!(pages(&doc), vec![new, 21, 22, 20, 23, 24, 25]);
    // Node A, the root and a new page.
    assert_eq!(changed(&doc), set(&[2, 3, new]));
    let page = doc.page(1).unwrap().unwrap();
    assert_eq!(page.media_box(), rect(0.0, 0.0, 50.0, 60.0));
    assert_eq!(page.crop_box(), rect(0.0, 0.0, 50.0, 60.0));
    assert_eq!(page.rotate(), 0);
    assert!(page.resources().dict().is_empty());
    let dict = page.dict();
    assert!(dict.contains_key(b"CropBox"));
    assert_eq!(dict.get(b"Rotate"), Some(&Object::Int(0)));
    check_saved(&doc);
    // A node without CropBox and `/Rotate` in the chain (the root of a flat tree) — without keys.
    let mut doc = open(&flat(2));
    doc.insert_pages(1, &[PageSpec::new(rect(0.0, 0.0, 50.0, 60.0))])
        .unwrap();
    let dict = doc.page(1).unwrap().unwrap().dict().clone();
    assert!(!dict.contains_key(b"CropBox"));
    assert!(!dict.contains_key(b"Rotate"));
}

#[test]
fn page_spec_with_all_boxes() {
    let mut doc = open(&build(
        "1.2",
        &[
            (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".into(),
            ),
        ],
        "",
        &[],
    ));
    let spec = PageSpec {
        media: rect(0.0, 0.0, 200.0, 300.0),
        crop: Some(rect(5.0, 5.0, 195.0, 295.0)),
        bleed: Some(rect(6.0, 6.0, 194.0, 294.0)),
        trim: Some(rect(9.5, 9.5, 190.5, 290.5)),
        art: Some(rect(20.0, 20.0, 180.0, 280.0)),
        rotate: -90,
    };
    doc.insert_pages(2, &[spec]).unwrap();
    // BleedBox, TrimBox, ArtBox — PDF 1.3 (Table 30); the engine does not set `/UserUnit` (S1-63).
    assert_eq!(doc.version(), Version { major: 1, minor: 3 });
    let page = doc.page(2).unwrap().unwrap();
    assert_eq!(page.rotate(), 270);
    assert_eq!(
        page.effective(BoxKind::Trim).unwrap().value,
        rect(9.5, 9.5, 190.5, 290.5)
    );
    assert_eq!(page.dict().get(b"Rotate"), Some(&Object::Int(270)));
    check_saved(&doc);
    // Without boxes the version does not grow.
    let mut doc = open(&flat(1));
    doc.insert_pages(1, &[PageSpec::new(rect(0.0, 0.0, 1.0, 1.0))])
        .unwrap();
    assert_eq!(doc.version(), Version { major: 1, minor: 7 });
}

#[test]
fn insert_arguments() {
    let mut doc = open(&flat(2));
    let spec = PageSpec::new(rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(
        kind(doc.insert_pages(0, &[spec]).unwrap_err()),
        ErrorKind::Argument
    );
    assert_eq!(
        kind(doc.insert_pages(4, &[spec]).unwrap_err()),
        ErrorKind::Argument
    );
    let bad = [
        PageSpec { rotate: 45, ..spec },
        PageSpec::new(rect(0.0, 0.0, 0.0, 10.0)),
        PageSpec::new(rect(0.0, 0.0, f64::NAN, 10.0)),
        PageSpec {
            trim: Some(rect(0.0, 0.0, f64::INFINITY, 1.0)),
            ..spec
        },
    ];
    for spec in bad {
        let error = doc.insert_pages(1, &[spec]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Argument, "{spec:?}");
        assert_eq!(error.code(), "edit.argument");
    }
    assert!(changed(&doc).is_empty());
    assert_eq!(doc.page_count(), 2);
}

/// Insertion into a document without pages (`Document::new`, S1-27, in `main` since part 1 of
/// S1-27): new pages go into the root (R5: 'in an empty document — the root'), the root's `/Count`
/// grows, the write opens with the same pages.
#[test]
fn insert_into_an_empty_document() {
    let mut doc = Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap();
    assert_eq!(doc.page_count(), 0);
    let media = Rect {
        left: 0.0,
        bottom: 0.0,
        right: 60.0,
        top: 40.0,
    };
    let ids = doc.insert_pages(1, &vec![PageSpec::new(media); 2]).unwrap();
    assert_eq!(doc.page_count(), 2);
    let root = doc
        .catalog()
        .get(b"Pages")
        .and_then(Object::as_ref_id)
        .unwrap();
    let count = |doc: &Document| match &doc.get(root).unwrap().unwrap().body {
        ifpdf_model::Body::Object(Object::Dict(dict)) => dict.get(b"Count").cloned(),
        other => panic!("{other:?}"),
    };
    assert_eq!(count(&doc), Some(Object::Int(2)));
    for (k, id) in ids.iter().enumerate() {
        let page = doc.page(k + 1).unwrap().unwrap();
        assert_eq!(page.id(), Some(*id));
        assert_eq!(page.dict().get(b"Parent"), Some(&Object::Ref(root)));
        assert_eq!(page.media_box(), media);
    }
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let reopened = open(&saved.bytes);
    assert_eq!(reopened.page_count(), 2);
    assert_eq!(reopened.page(2).unwrap().unwrap().media_box(), media);
}

// --- remove_pages ------------------------------------------------------------------------

#[test]
fn remove_one_and_several() {
    let mut doc = open(&flat(4));
    let removed = doc.remove_pages(&[2]).unwrap();
    assert!(removed.warnings.is_empty(), "{:?}", removed.warnings);
    assert_eq!(pages(&doc), vec![10, 12, 13]);
    assert_eq!(changed(&doc), set(&[2]));
    // The page object is in use.
    assert!(doc.get(ObjId::new(11, 0)).unwrap().is_some());
    check_saved(&doc);
    let mut doc = open(&flat(4));
    doc.remove_pages(&[4, 1]).unwrap();
    assert_eq!(pages(&doc), vec![11, 12]);
    check_saved(&doc);
}

/// The last pages of a node: the node leaves the `/Kids` of its node, the `/Count` of the
/// ancestors.
#[test]
fn removing_the_last_pages_of_a_node_removes_the_node() {
    let mut doc = open(&deep());
    doc.remove_pages(&[4, 5]).unwrap();
    assert_eq!(pages(&doc), vec![21, 22, 20, 25]);
    assert_eq!(changed(&doc), set(&[2, 4]));
    let b = doc.get(ObjId::new(4, 0)).unwrap().unwrap();
    let ifpdf_model::Body::Object(Object::Dict(b)) = &b.body else {
        panic!()
    };
    assert_eq!(
        b.get(b"Kids"),
        Some(&Object::Array(vec![Object::Ref(ObjId::new(25, 0))]))
    );
    assert_eq!(b.get(b"Count"), Some(&Object::Int(1)));
    check_saved(&doc);
    // A page from the middle of a node: only the node and the ancestors.
    let mut doc = open(&deep());
    doc.remove_pages(&[4]).unwrap();
    assert_eq!(pages(&doc), vec![21, 22, 20, 24, 25]);
    assert_eq!(changed(&doc), set(&[2, 4, 5]));
    check_saved(&doc);
}

#[test]
fn remove_arguments_and_all_pages() {
    let mut doc = open(&flat(3));
    assert_eq!(
        kind(doc.remove_pages(&[1, 2, 3]).unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(doc.remove_pages(&[1, 1]).unwrap_err()),
        ErrorKind::Argument
    );
    assert_eq!(
        kind(doc.remove_pages(&[0]).unwrap_err()),
        ErrorKind::Argument
    );
    assert_eq!(
        kind(doc.remove_pages(&[4]).unwrap_err()),
        ErrorKind::Argument
    );
    assert!(changed(&doc).is_empty());
}

/// Without external references `strip_unreachable` removes the removed page, with a bookmark it
/// does not, and the `edit.page_referenced` text says so.
#[test]
fn removed_page_and_strip_unreachable() {
    let strip = SaveOptions {
        strip_unreachable: true,
        ..classic()
    };
    let mut doc = open(&flat(2));
    doc.remove_pages(&[2]).unwrap();
    let out = open(&doc.save(&strip).unwrap().bytes);
    assert!(out.get(ObjId::new(11, 0)).unwrap().is_none());
    let mut doc = open(&flat_with(
        2,
        "",
        "/Outlines 30 0 R",
        &[
            (
                30,
                "<< /Type /Outlines /First 31 0 R /Last 31 0 R /Count 1 >>",
            ),
            (31, "<< /Title (b) /Parent 30 0 R /Dest [11 0 R /Fit] >>"),
        ],
    ));
    let removed = doc.remove_pages(&[2]).unwrap();
    assert_eq!(removed.warnings.len(), 1, "{:?}", removed.warnings);
    let warning = &removed.warnings[0];
    assert_eq!(warning.code, "edit.page_referenced");
    assert_eq!(warning.object, Some(ObjId::new(11, 0)));
    assert!(warning.text.contains("removed page 2"), "{}", warning.text);
    assert!(warning.text.contains("31"), "{}", warning.text);
    assert!(
        warning.text.contains("strip_unreachable"),
        "{}",
        warning.text
    );
    let out = open(&doc.save(&strip).unwrap().bytes);
    assert!(out.get(ObjId::new(11, 0)).unwrap().is_some());
}

/// R6: references from a bookmark, `/Dests`, `/Names /Dests`, `/OpenAction`, references of another
/// page and `/StructTreeRoot /Pg` — by count; an unreadable object — a skip and a count; a widget
/// and `/PageLabels`; references to the remaining pages — without warnings.
#[test]
fn references_to_removed_pages() {
    let catalog = "/Outlines 30 0 R /Dests 32 0 R /Names << /Dests 33 0 R >> \
                   /OpenAction [11 0 R /Fit] /StructTreeRoot 34 0 R /PageLabels 36 0 R";
    let extra = [
        (
            30,
            "<< /Type /Outlines /First 31 0 R /Last 31 0 R /Count 1 >>",
        ),
        (31, "<< /Title (b) /Parent 30 0 R /Dest [11 0 R /Fit] >>"),
        (32, "<< /a [11 0 R /Fit] /b [10 0 R /Fit] >>"),
        (33, "<< /Names [(x) [11 0 R /XYZ 0 0 0]] >>"),
        (34, "<< /Type /StructTreeRoot /K 35 0 R >>"),
        (35, "<< /Type /StructElem /S /P /P 34 0 R /Pg 11 0 R >>"),
        (36, "<< /Nums [0 << /S /D >>] >>"),
        // A reference of page 10 to page 11, a widget of page 11.
        (
            40,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] /Dest [11 0 R /Fit] /P 10 0 R >>",
        ),
        (
            41,
            "<< /Type /Annot /Subtype /Widget /Rect [0 0 1 1] /P 11 0 R /FT /Tx >>",
        ),
        // Not readable: an odd number of dictionary items.
        (42, "<< /Type >>"),
    ];
    let source = {
        let kids = "10 0 R 11 0 R 12 0 R";
        let mut list = vec![
            (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
            (
                2,
                format!(
                    "<< /Type /Pages /Count 3 /Kids [{kids}] /MediaBox [0 0 200 100] /Resources << >> >>"
                ),
            ),
            (
                10,
                "<< /Type /Page /Parent 2 0 R /Annots [40 0 R] >>".to_string(),
            ),
            (
                11,
                "<< /Type /Page /Parent 2 0 R /Annots [41 0 R] >>".to_string(),
            ),
            (12, "<< /Type /Page /Parent 2 0 R >>".to_string()),
        ];
        list.extend(objects(&extra));
        build("1.7", &list, "", &[])
    };
    let mut doc = open(&source);
    let removed = doc.remove_pages(&[2]).unwrap();
    let codes: Vec<&str> = removed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(
        codes,
        [
            "edit.page_referenced",
            "edit.page_widgets",
            "edit.page_labels"
        ]
    );
    let text = &removed.warnings[0].text;
    // The catalog (/OpenAction), bookmark 31, /Dests 32, name tree 33, item 35, reference 40.
    assert!(text.contains("1, 31, 32, 33, 35, 40"), "{text}");
    assert!(text.contains("(total 6)"), "{text}");
    assert!(text.contains("objects not read: 1"), "{text}");
    assert_eq!(pages(&doc), vec![10, 12]);
    // Removing a page referred to only by its own annotations and references to the remaining pages
    // — without `edit.page_referenced`.
    let mut doc = open(&source);
    let removed = doc.remove_pages(&[3]).unwrap();
    let codes: Vec<&str> = removed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.page_referenced", "edit.page_labels"]);
    assert!(removed.warnings[0].text.contains("are not checked"));
    // A reorder with /PageLabels.
    let mut doc = open(&source);
    let edited = doc.reorder_pages(&[3, 2, 1]).unwrap();
    let codes: Vec<&str> = edited.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.page_labels"]);
}

// --- reorder_pages -----------------------------------------------------------------------

#[test]
fn reorder_flat() {
    let mut doc = open(&flat(4));
    doc.reorder_pages(&[4, 3, 2, 1]).unwrap();
    assert_eq!(pages(&doc), vec![13, 12, 11, 10]);
    assert_eq!(changed(&doc), set(&[2]));
    check_saved(&doc);
    let mut doc = open(&flat(4));
    doc.reorder_pages(&[2, 3, 4, 1]).unwrap();
    assert_eq!(pages(&doc), vec![11, 12, 13, 10]);
    check_saved(&doc);
    let mut doc = open(&flat(4));
    let edited = doc.reorder_pages(&[1, 2, 3, 4]).unwrap();
    assert!(edited.warnings.is_empty());
    assert!(changed(&doc).is_empty());
    doc.move_page(1, 3).unwrap();
    assert_eq!(pages(&doc), vec![11, 12, 10, 13]);
}

#[test]
fn reorder_arguments() {
    let mut doc = open(&flat(3));
    for order in [
        &[1, 2][..],
        &[1, 1, 2],
        &[0, 1, 2],
        &[1, 2, 4],
        &[1, 2, 3, 4],
    ] {
        assert_eq!(
            kind(doc.reorder_pages(order).unwrap_err()),
            ErrorKind::Argument,
            "{order:?}"
        );
    }
    assert_eq!(kind(doc.move_page(0, 1).unwrap_err()), ErrorKind::Argument);
    assert!(changed(&doc).is_empty());
}

/// A page that changed node keeps the effective MediaBox, CropBox, `/Rotate`, `/Resources` by the
/// model's reading — including with `null` in the source and when the new node has another
/// `/Rotate`.
#[test]
fn reorder_keeps_effective_attributes() {
    let source = deep();
    let before = seen(&open(&source));
    let mut doc = open(&source);
    doc.reorder_pages(&[6, 5, 4, 3, 2, 1]).unwrap();
    assert_eq!(pages(&doc), vec![25, 24, 23, 20, 22, 21]);
    let after = seen(&doc);
    for item in &before {
        let moved = after.iter().find(|other| other.id == item.id).unwrap();
        assert_eq!(moved, item, "page {}", item.id);
    }
    // All pages changed node; nodes root, A, B, C.
    assert_eq!(changed(&doc), set(&[2, 3, 4, 5, 20, 21, 22, 23, 24, 25]));
    // Page 21 from A to B: resources — a copy of the direct dictionary, MediaBox — by reference,
    // CropBox — an array, `/Rotate` — an integer.
    let page = doc.get(ObjId::new(21, 0)).unwrap().unwrap();
    let ifpdf_model::Body::Object(Object::Dict(dict)) = &page.body else {
        panic!()
    };
    assert_eq!(dict.get(b"Parent"), Some(&Object::Ref(ObjId::new(4, 0))));
    assert_eq!(dict.get(b"MediaBox"), Some(&Object::Ref(ObjId::new(51, 0))));
    assert_eq!(dict.get(b"Rotate"), Some(&Object::Int(90)));
    assert!(matches!(dict.get(b"Resources"), Some(Object::Dict(_))));
    assert!(matches!(dict.get(b"CropBox"), Some(Object::Array(_))));
    // Page 23 (C, `/Rotate null` is the absent key: B's 180, S1-103 P2) to the root with `/Rotate
    // 90`: 180 is written.
    let page = doc.page(3).unwrap().unwrap();
    assert_eq!(page.id().unwrap().num, 23);
    assert_eq!(page.dict().get(b"Rotate"), Some(&Object::Int(180)));
    // `null` is not written (§7.3.7; diff review of part 1, item 2): 24 and 25 from B (`/CropBox
    // null` — CropBox = MediaBox) to A with CropBox `[10 10 190 90]` get the MediaBox as an array;
    // 23 (to the root, which gives no CropBox) has no key.
    let full = Object::Array([0, 0, 200, 100].map(Object::Int).to_vec());
    for (number, crop) in [(23, None), (24, Some(&full)), (25, Some(&full))] {
        let page = doc.get(ObjId::new(number, 0)).unwrap().unwrap();
        let ifpdf_model::Body::Object(Object::Dict(dict)) = &page.body else {
            panic!()
        };
        assert_eq!(dict.get(b"CropBox"), crop, "page {number}");
    }
    for number in 20..=25 {
        let page = doc.get(ObjId::new(number, 0)).unwrap().unwrap();
        let ifpdf_model::Body::Object(Object::Dict(dict)) = &page.body else {
            panic!()
        };
        assert!(
            dict.iter().all(|(_, value)| *value != Object::Null),
            "page {number}: null in the dictionary"
        );
    }
    check_saved(&doc);
}

/// T4 (S1-103 P4): the root 2 holds MediaBox, `/Rotate`, CropBox and `/Resources`; node N 10 holds
/// them null or missing (`/CropBox 9 0 R`, a free entry) over pages p1 31 (no keys) and p2 32 (its
/// own `/Rotate null`, `/Resources null`); node X 11 holds its own values over node M 12, which
/// holds `/Rotate null`, `/CropBox null`, `/Resources 6 0 R` (object 6 is `null`) over page p3 33.
fn passed_tree() -> Vec<u8> {
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 3 /MediaBox [0 0 200 100] /Rotate 90 \
             /CropBox [10 10 190 90] /Resources 50 0 R >>",
        ),
        (6, "null"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Kids [31 0 R 32 0 R] /Count 2 /MediaBox null \
             /Rotate null /CropBox 9 0 R /Resources null >>",
        ),
        (
            11,
            "<< /Type /Pages /Parent 2 0 R /Kids [12 0 R] /Count 1 /MediaBox [0 0 300 300] \
             /Rotate 180 /CropBox [20 20 180 80] /Resources 51 0 R >>",
        ),
        (
            12,
            "<< /Type /Pages /Parent 11 0 R /Kids [33 0 R] /Count 1 /Rotate null /CropBox null \
             /Resources 6 0 R >>",
        ),
        (31, "<< /Type /Page /Parent 10 0 R >>"),
        (
            32,
            "<< /Type /Page /Parent 10 0 R /Rotate null /Resources null >>",
        ),
        (33, "<< /Type /Page /Parent 12 0 R >>"),
        (50, "<< /ProcSet [/PDF] >>"),
        (51, "<< /ProcSet [/Text] >>"),
    ]);
    build("1.7", &list, "", &[9])
}

#[test]
fn reorder_past_passed_entries() {
    // p1 to M, p3 to N; then p2 to M, p3 to N.
    for (order, moved) in [([3, 2, 1], [31, 33]), ([1, 3, 2], [32, 33])] {
        let source = passed_tree();
        let before = seen(&open(&source));
        let mut doc = open(&source);
        doc.reorder_pages(&order).unwrap();
        let after = seen(&doc);
        for item in &before {
            let now = after.iter().find(|other| other.id == item.id).unwrap();
            assert_eq!(now, item, "{order:?}: page {}", item.id);
        }
        for number in moved {
            let page = doc.get(ObjId::new(number, 0)).unwrap().unwrap();
            let ifpdf_model::Body::Object(Object::Dict(dict)) = &page.body else {
                panic!()
            };
            assert!(
                dict.iter().all(|(_, value)| *value != Object::Null),
                "{order:?}: page {number}: null in the dictionary"
            );
        }
        check_saved(&doc);
    }
}

/// Diff review of S1-103 P1, item 2: the chain of page p3 gives `/Rotate` and CropBox from X past
/// the nulls of M (`Shape::gives`), so rotation 0 is written, a removed CropBox becomes the MediaBox
/// and a page inserted under M inherits neither. Second diff review, finding 3: the chain of page 25
/// of `deep` has `/CropBox null` (node B) and no entry that gives a crop box, so removing the
/// CropBox writes none.
#[test]
fn edits_past_passed_entries() {
    let mut doc = open(&deep());
    doc.set_box(&[6], BoxKind::Crop, None).unwrap();
    let page = doc.page(6).unwrap().unwrap();
    assert_eq!(page.dict().get(b"CropBox"), None);

    let mut doc = open(&passed_tree());
    doc.set_rotate(&[3], 0).unwrap();
    assert_eq!(doc.page(3).unwrap().unwrap().rotate(), 0);

    let mut doc = open(&passed_tree());
    doc.set_box(&[3], BoxKind::Crop, None).unwrap();
    let page = doc.page(3).unwrap().unwrap();
    assert_eq!(page.crop_box(), page.media_box());

    let mut doc = open(&passed_tree());
    doc.insert_pages(3, &[PageSpec::new(rect(0.0, 0.0, 50.0, 60.0))])
        .unwrap();
    let page = doc.page(3).unwrap().unwrap();
    assert_eq!(
        page.dict().get(b"Parent"),
        Some(&Object::Ref(ObjId::new(12, 0)))
    );
    assert_eq!(page.rotate(), 0);
    assert_eq!(page.crop_box(), rect(0.0, 0.0, 50.0, 60.0));
}

/// The former indirect `/Kids` of a rewritten or departed node is not a reference to a removed page
/// (diff review of part 1, item 1).
#[test]
fn old_indirect_kids_are_not_references() {
    let codes = |bytes: &[u8], numbers: &[usize]| -> Vec<&'static str> {
        let mut doc = open(bytes);
        let removed = doc.remove_pages(numbers).unwrap();
        check_saved(&doc);
        removed.warnings.iter().map(|w| w.code).collect()
    };
    // A root with `/Kids 3 0 R`.
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids 3 0 R /Count 3 /MediaBox [0 0 10 10] /Resources << >> >>",
        ),
        (3, "[10 0 R 11 0 R 12 0 R]"),
        (10, "<< /Type /Page /Parent 2 0 R >>"),
        (11, "<< /Type /Page /Parent 2 0 R >>"),
        (12, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    assert!(codes(&build("1.7", &list, "", &[]), &[2]).is_empty());
    // A node leaves whole, its `/Kids` is by reference.
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [4 0 R 12 0 R] /Count 3 /MediaBox [0 0 10 10] \
             /Resources << >> >>",
        ),
        (4, "<< /Type /Pages /Parent 2 0 R /Kids 5 0 R /Count 2 >>"),
        (5, "[10 0 R 11 0 R]"),
        (10, "<< /Type /Page /Parent 4 0 R >>"),
        (11, "<< /Type /Page /Parent 4 0 R >>"),
        (12, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    assert!(codes(&build("1.7", &list, "", &[]), &[1, 2]).is_empty());
}

// --- A page repeat and a direct dictionary ----------------------------------------------------

type Attempt = dyn Fn(&mut Document) -> Result<(), ifpdf_model::Error>;

#[test]
fn repeated_and_direct_pages_are_unsupported() {
    let repeated = build(
        "1.7",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Count 3 /Kids [3 0 R 3 0 R 4 0 R] /MediaBox [0 0 10 10] >>",
            ),
            (3, "<< /Type /Page /Parent 2 0 R >>"),
            (4, "<< /Type /Page /Parent 2 0 R >>"),
        ]),
        "",
        &[],
    );
    let direct = build(
        "1.7",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Count 2 /Kids [<< /Type /Page /Parent 2 0 R >> 4 0 R] \
                 /MediaBox [0 0 10 10] >>",
            ),
            (4, "<< /Type /Page /Parent 2 0 R >>"),
        ]),
        "",
        &[],
    );
    let r = rect(0.0, 0.0, 5.0, 5.0);
    // `remove_pages` removes an occurrence of an equal repeat whose node stands once
    // (`split.rs`, `an_occurrence_of_an_equal_repeat_is_removed`): tried on `direct` alone.
    for (source, is_repeated) in [(repeated, true), (direct, false)] {
        let mut tries: Vec<Box<Attempt>> = vec![
            Box::new(move |doc| doc.set_box(&[1], BoxKind::Trim, Some(r)).map(drop)),
            Box::new(|doc| doc.set_rotate(&[1], 90).map(drop)),
            Box::new(|doc| doc.rotate(&[1], 1).map(drop)),
            Box::new(|doc| doc.remove_user_units(&[1]).map(drop)),
            Box::new(move |doc| doc.insert_pages(1, &[PageSpec::new(r)]).map(drop)),
            Box::new(|doc| {
                let order: Vec<usize> = (1..=doc.page_count()).rev().collect();
                doc.reorder_pages(&order).map(drop)
            }),
        ];
        if !is_repeated {
            tries.push(Box::new(|doc| doc.remove_pages(&[1]).map(drop)));
        }
        for attempt in tries {
            let mut doc = open(&source);
            let error = attempt(&mut doc).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported, "{error:?}");
            assert!(changed(&doc).is_empty());
        }
    }
}

// --- set_boxes ---------------------------------------------------------------------------

#[test]
fn each_box_on_a_list_of_pages() {
    for kind in [
        BoxKind::Media,
        BoxKind::Crop,
        BoxKind::Bleed,
        BoxKind::Trim,
        BoxKind::Art,
    ] {
        let mut doc = open(&flat(3));
        let edits = [
            (1, kind, Some(rect(1.0, 2.0, 150.0, 90.0))),
            (3, kind, Some(rect(0.5, 0.25, 199.5, 99.75))),
        ];
        let edited = doc.set_boxes(&edits).unwrap();
        assert!(edited.warnings.is_empty(), "{kind:?}");
        assert_eq!(changed(&doc), set(&[10, 12]));
        let page = doc.page(1).unwrap().unwrap();
        assert_eq!(
            page.effective(kind).unwrap().value,
            rect(1.0, 2.0, 150.0, 90.0)
        );
        let page = doc.page(3).unwrap().unwrap();
        assert_eq!(
            page.effective(kind).unwrap().value,
            rect(0.5, 0.25, 199.5, 99.75)
        );
        // Integers — `Int`, the others — `Real`.
        let value = page.dict().get(kind.key_name().as_bytes()).unwrap().clone();
        assert!(matches!(&value, Object::Array(items) if matches!(items[0], Object::Real(_))));
        let value = doc
            .page(1)
            .unwrap()
            .unwrap()
            .dict()
            .get(kind.key_name().as_bytes())
            .unwrap()
            .clone();
        assert!(matches!(&value, Object::Array(items) if items[0] == Object::Int(1)));
        check_saved(&doc);
    }
}

trait KeyName {
    fn key_name(&self) -> &'static str;
}

impl KeyName for BoxKind {
    fn key_name(&self) -> &'static str {
        match self {
            BoxKind::Media => "MediaBox",
            BoxKind::Crop => "CropBox",
            BoxKind::Bleed => "BleedBox",
            BoxKind::Trim => "TrimBox",
            BoxKind::Art => "ArtBox",
        }
    }
}

#[test]
fn removing_boxes() {
    let mut doc = open(&flat_with(
        2,
        "/TrimBox [1 1 9 9] /CropBox [0 0 50 50]",
        "",
        &[],
    ));
    doc.set_boxes(&[(1, BoxKind::Trim, None), (1, BoxKind::Crop, None)])
        .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert!(!page.dict().contains_key(b"TrimBox"));
    assert!(!page.dict().contains_key(b"CropBox"));
    assert_eq!(page.crop_box(), page.media_box());
    check_saved(&doc);
    // An ancestor's CropBox: `None` writes the effective MediaBox.
    let mut doc = open(&deep());
    doc.set_box(&[1], BoxKind::Crop, None).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert_eq!(page.crop_box(), rect(0.0, 0.0, 300.0, 300.0));
    assert_eq!(changed(&doc), set(&[21]));
    // A page's own CropBox with an ancestor's CropBox — replaced in place (R17; diff review of part
    // 1, item 5).
    let mut doc = open(&deep());
    doc.set_box(&[1], BoxKind::Crop, Some(rect(1.0, 1.0, 9.0, 9.0)))
        .unwrap();
    doc.set_box(&[1], BoxKind::Bleed, Some(rect(1.0, 1.0, 9.0, 9.0)))
        .unwrap();
    doc.set_box(&[1], BoxKind::Crop, None).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let keys: Vec<&[u8]> = page.dict().iter().map(|(key, _)| key.as_bytes()).collect();
    assert_eq!(keys, [&b"Type"[..], b"Parent", b"CropBox", b"BleedBox"]);
    // MediaBox cannot be removed.
    let error = doc.set_box(&[2], BoxKind::Media, None).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
}

#[test]
fn box_arguments_warnings_and_versions() {
    let mut doc = open(&flat(3));
    let r = Some(rect(0.0, 0.0, 10.0, 10.0));
    let error = doc
        .set_boxes(&[(1, BoxKind::Trim, r), (1, BoxKind::Trim, r)])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    // An error in the middle of the list: the third page is NaN; the document as before.
    let mut doc = open(&flat(3));
    let error = doc
        .set_boxes(&[
            (1, BoxKind::Trim, r),
            (2, BoxKind::Trim, r),
            (3, BoxKind::Trim, Some(rect(0.0, f64::NAN, 1.0, 1.0))),
        ])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    assert!(changed(&doc).is_empty());
    let error = doc
        .set_box(&[1], BoxKind::Media, Some(rect(0.0, 0.0, 0.0, 5.0)))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    // Beyond the MediaBox and of zero area — a warning, the value is written as given.
    let edited = doc
        .set_boxes(&[
            (1, BoxKind::Trim, Some(rect(-5.0, 0.0, 10.0, 10.0))),
            (2, BoxKind::Art, Some(rect(5.0, 5.0, 5.0, 10.0))),
        ])
        .unwrap();
    let codes: Vec<&str> = edited.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.box_outside_media", "edit.box_outside_media"]);
    assert_eq!(
        doc.page(1)
            .unwrap()
            .unwrap()
            .effective(BoxKind::Trim)
            .unwrap()
            .value,
        rect(0.0, 0.0, 10.0, 10.0)
    );
    // The same value — without an edit.
    let mut doc = open(&flat_with(1, "/TrimBox [0 0 10 10]", "", &[]));
    doc.set_box(&[1], BoxKind::Trim, r).unwrap();
    assert!(changed(&doc).is_empty());
    // Version 1.3 for Bleed/Trim/Art on an input of 1.2.
    let mut doc = open(&build(
        "1.2",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>"),
        ]),
        "",
        &[],
    ));
    doc.set_box(&[1], BoxKind::Bleed, r).unwrap();
    assert_eq!(doc.version(), Version { major: 1, minor: 3 });
    check_saved(&doc);
    // The same box on an input of 1.2 — neither an edit nor a new version (diff review of part 1,
    // item 6; the same `/UserUnit` — a test of the product `pdfe-assembly`, S1-63).
    let mut doc = open(&build(
        "1.2",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /BleedBox [0 0 10 10] \
                 /UserUnit 2 >>",
            ),
        ]),
        "",
        &[],
    ));
    doc.set_box(&[1], BoxKind::Bleed, r).unwrap();
    assert!(changed(&doc).is_empty());
    assert_eq!(doc.version(), Version { major: 1, minor: 2 });
}

// --- Rotation -----------------------------------------------------------------------------

#[test]
fn set_rotations_and_rotate() {
    for (degrees, expected) in [
        (0, 0),
        (90, 90),
        (180, 180),
        (270, 270),
        (-90, 270),
        (450, 90),
    ] {
        let mut doc = open(&flat(2));
        doc.set_rotations(&[(1, degrees)]).unwrap();
        let page = doc.page(1).unwrap().unwrap();
        assert_eq!(page.rotate(), expected, "{degrees}");
        if expected == 0 {
            assert!(!page.dict().contains_key(b"Rotate"));
            assert!(changed(&doc).is_empty());
        } else {
            assert_eq!(
                page.dict().get(b"Rotate"),
                Some(&Object::Int(expected.into()))
            );
        }
        check_saved(&doc);
    }
    let mut doc = open(&flat(2));
    assert_eq!(
        kind(doc.set_rotate(&[1], 45).unwrap_err()),
        ErrorKind::Argument
    );
    assert_eq!(
        kind(doc.set_rotations(&[(1, 90), (1, 180)]).unwrap_err()),
        ErrorKind::Argument
    );
    assert_eq!(
        kind(doc.rotate(&[2, 2], 1).unwrap_err()),
        ErrorKind::Argument
    );
    // From the input `-90`, `45`, `91` and an inherited `/Rotate` — by the gs rule.
    for (own, expected) in [("/Rotate -90", 0), ("/Rotate 45", 90), ("/Rotate 91", 180)] {
        let mut doc = open(&flat_with(1, own, "", &[]));
        doc.rotate(&[1], 1).unwrap();
        assert_eq!(doc.page(1).unwrap().unwrap().rotate(), expected, "{own}");
    }
    let mut doc = open(&deep());
    // Page 21 (number 1) inherits 90 from the root; 23 (number 4) — B's 180 past `null` at C
    // (S1-103 P2).
    doc.rotate(&[1, 4], 1).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 180);
    assert_eq!(doc.page(4).unwrap().unwrap().rotate(), 270);
    // 0 with an ancestor's `/Rotate` — 0 is written.
    let mut doc = open(&deep());
    doc.set_rotate(&[3], 0).unwrap();
    let page = doc.page(3).unwrap().unwrap();
    assert_eq!(page.rotate(), 0);
    assert_eq!(page.dict().get(b"Rotate"), Some(&Object::Int(0)));
    check_saved(&doc);
    // A repeat with the same angle — without an edit.
    let mut doc = open(&flat_with(1, "/Rotate 90", "", &[]));
    doc.set_rotate(&[1], 90).unwrap();
    assert!(changed(&doc).is_empty());
}

/// Removing `/UserUnit` (R7; `-dNoUserUnit` in gs). Setting it belongs to the product
/// (`pdfe-assembly`, S1-63).
#[test]
fn user_units() {
    let mut doc = open(&flat_with(2, "/UserUnit 3", "", &[]));
    doc.remove_user_units(&[2]).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().user_unit(), 3.0);
    let page = doc.page(2).unwrap().unwrap();
    assert_eq!(page.user_unit(), 1.0);
    assert!(!page.dict().contains_key(b"UserUnit"));
    assert_eq!(changed(&doc), set(&[11]));
    assert_eq!(doc.version(), Version { major: 1, minor: 7 });
    check_saved(&doc);
    // A page without the key — without an edit.
    let mut doc = open(&flat(1));
    doc.remove_user_units(&[1]).unwrap();
    assert!(changed(&doc).is_empty());
    // A repeat and a number out of range — `edit.argument`, the document as before.
    let mut doc = open(&flat_with(2, "/UserUnit 3", "", &[]));
    for pages in [&[1, 1][..], &[0], &[3]] {
        assert_eq!(
            kind(doc.remove_user_units(pages).unwrap_err()),
            ErrorKind::Argument,
            "{pages:?}"
        );
    }
    assert!(changed(&doc).is_empty());
}

/// Determinism (A5): each kind of edit twice on a fresh document — the same `Classic` bytes;
/// `save(open(save(x))) == save(x)`.
#[test]
fn edits_are_deterministic() {
    type Edit = fn(&mut Document);
    let edits: [Edit; 5] = [
        |doc| {
            doc.insert_pages(2, &[PageSpec::new(rect(0.0, 0.0, 7.5, 8.0))])
                .unwrap();
        },
        |doc| {
            doc.remove_pages(&[2]).unwrap();
        },
        |doc| {
            doc.reorder_pages(&[6, 5, 4, 3, 2, 1]).unwrap();
        },
        |doc| {
            doc.set_box(&[1, 2], BoxKind::Trim, Some(rect(1.0, 1.0, 9.0, 9.0)))
                .unwrap();
        },
        |doc| {
            doc.rotate(&[1, 3, 5], 3).unwrap();
        },
    ];
    let source = deep();
    for edit in edits {
        let first = {
            let mut doc = open(&source);
            edit(&mut doc);
            doc.save(&classic()).unwrap().bytes.to_vec()
        };
        let second = {
            let mut doc = open(&source);
            edit(&mut doc);
            doc.save(&classic()).unwrap().bytes.to_vec()
        };
        assert_eq!(first, second);
        let again = open(&first).save(&classic()).unwrap().bytes.to_vec();
        assert_eq!(again, first);
    }
}

/// The ancestors' `/Count` after insertion and removal: the output opens with its own parse (it
/// checks `/Count` against the number of leaves).
#[test]
fn counts_of_ancestors_are_updated() {
    let mut doc = open(&deep());
    doc.insert_pages(5, &[PageSpec::new(rect(0.0, 0.0, 1.0, 1.0))])
        .unwrap();
    doc.remove_pages(&[1]).unwrap();
    let out = open(&doc.save(&classic()).unwrap().bytes);
    assert_eq!(out.page_count(), 6);
    let count = |doc: &Document, number: u32| {
        let parsed = doc.get(ObjId::new(number, 0)).unwrap().unwrap();
        match &parsed.body {
            ifpdf_model::Body::Object(Object::Dict(dict)) => dict.get(b"Count").cloned(),
            _ => None,
        }
    };
    assert_eq!(count(&out, 2), Some(Object::Int(6)));
    assert_eq!(count(&out, 3), Some(Object::Int(1)));
    assert_eq!(count(&out, 4), Some(Object::Int(4)));
    assert_eq!(count(&out, 5), Some(Object::Int(3)));
}

// --- null /Kids items (S1-157 D1) ----------------------------------------------------------

/// A page under node `parent`, `width` x `height`.
fn sized(parent: u32, width: u32, height: u32) -> String {
    format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 {width} {height}] >>")
}

/// The S1-102 shapes of a page tree with skipped `/Kids` items, each with the nodes that hold them
/// and their ancestors: `kids_n_mid` (a direct `null` between two pages), `kids_m_last` (a
/// reference to a free entry, last), `kids_nest_last` (a `null` last in a node under the root), an
/// item above `/Size` as `sz_kids`, `mix_own` (an item of another generation and a `null` in a
/// node under the root).
fn null_kids_shapes() -> Vec<(&'static str, Vec<u8>, BTreeSet<u32>)> {
    let tree = |list: &[(u32, &str)]| {
        let mut all = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>")];
        all.extend_from_slice(list);
        build("1.7", &objects(&all), "", &[])
    };
    let (a, b) = (sized(2, 100, 100), sized(2, 100, 60));
    let (a3, b3, c3) = (sized(3, 100, 100), sized(3, 100, 60), sized(3, 60, 100));
    vec![
        (
            "kids_n_mid",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R null 11 0 R] /Count 2 >>"),
                (10, &a),
                (11, &b),
            ]),
            set(&[2]),
        ),
        (
            "kids_m_last",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R 11 0 R 5 0 R] /Count 3 >>"),
                (10, &a),
                (11, &b),
            ]),
            set(&[2]),
        ),
        (
            "kids_nest_last",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R 3 0 R] /Count 3 >>"),
                (
                    3,
                    "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R null] /Count 2 >>",
                ),
                (10, &a),
                (11, &b3),
            ]),
            set(&[2, 3]),
        ),
        (
            "sz_kids",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R 99 0 R] /Count 2 >>"),
                (10, &a),
            ]),
            set(&[2]),
        ),
        (
            "mix_own",
            tree(&[
                (2, "<< /Type /Pages /Kids [3 0 R 11 0 R] /Count 3 >>"),
                (
                    3,
                    "<< /Type /Pages /Parent 2 0 R /Kids [10 0 R 12 1 R null] /Count 2 >>",
                ),
                (10, &a3),
                (11, &b),
                (12, &c3),
            ]),
            set(&[2, 3]),
        ),
    ]
}

/// The page sizes of the document.
fn sizes(doc: &Document) -> Vec<Rect> {
    (1..=doc.page_count())
        .map(|n| doc.page(n).unwrap().unwrap().media_box())
        .collect()
}

/// The D1 (b) refusal of a page tree edit on `doc`, which holds skipped `/Kids` items.
fn refuses_null_kids(doc: &Document, result: Result<(), ifpdf_model::Error>) {
    let (node, count) = doc.null_kids()[0];
    let error = result.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported, "{error:?}");
    assert_eq!(
        error.message,
        format!(
            "page tree: node {} {} holds {count} null /Kids items: drop them first \
             (Document::drop_null_kids)",
            node.num, node.r#gen
        )
    );
}

/// T1 (S1-157 D1 (a)–(c)): the default reading reads a tree with skipped `/Kids` items as the gs
/// reading does; an insert and a transfer into it refuse until `drop_null_kids`, which leaves the
/// pages found and `/Count` equal to them, changing only the nodes that held the items and their
/// ancestors.
#[test]
fn null_kids_items_in_the_default_reading() {
    let spec = [PageSpec::new(rect(0.0, 0.0, 30.0, 40.0))];
    let plain = open(&flat(1));
    for (name, bytes, nodes) in null_kids_shapes() {
        let mut doc = open(&bytes);
        let gs = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
            .unwrap();
        let found = sizes(&doc);
        assert_eq!(found, sizes(&gs), "{name}");
        let held = doc.null_kids();
        assert!(!held.is_empty(), "{name}");
        let at = doc.page_count() + 1;
        let insert = doc.insert_pages(at, &spec).map(drop);
        refuses_null_kids(&doc, insert);
        let transfer = Transfer::new(&plain).pages(&mut doc, &[1], at).map(drop);
        refuses_null_kids(&doc, transfer);
        assert!(changed(&doc).is_empty(), "{name}");
        let dropped = doc.drop_null_kids().unwrap();
        assert_eq!(dropped.warnings.len(), held.len(), "{name}");
        assert_eq!(changed(&doc), nodes, "{name}");
        assert!(doc.null_kids().is_empty(), "{name}");
        assert_eq!(sizes(&doc), found, "{name}");
        let saved = doc.save(&classic()).unwrap();
        let reopened = open(&saved.bytes);
        assert_eq!(sizes(&reopened), found, "{name}");
        assert!(reopened.null_kids().is_empty(), "{name}");
        let notes: Vec<&str> = reopened.warnings().iter().map(|w| w.code).collect();
        assert_eq!(notes, Vec::<&str>::new(), "{name}");
        doc.insert_pages(at, &spec).unwrap();
        assert_eq!(doc.page_count(), at, "{name}");
        assert_eq!(
            doc.page(at).unwrap().unwrap().media_box(),
            spec[0].media,
            "{name}"
        );
    }
}

/// S1-157 coordinator ruling (2): an edit on a tree that holds a skipped `/Kids` item read at open
/// and creates no new one is governed by D1 (b) only: an edit that rewrites no `/Kids` and no
/// `/Count` passes its view rebuild and the items stay (the page tree edit refusal is T1's).
#[test]
fn an_edit_keeps_the_skipped_items_read_at_open() {
    for (name, bytes, _) in null_kids_shapes() {
        let mut doc = open(&bytes);
        let held = doc.null_kids();
        doc.set_rotate(&[1], 90).unwrap();
        assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 90, "{name}");
        assert_eq!(doc.null_kids(), held, "{name}");
    }
}
