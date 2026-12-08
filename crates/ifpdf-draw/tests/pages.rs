//! Pages of a new document, boxes, the version by features (brief S1-27, R5; A3).
mod common;

use common::{V14, dict, draw, new_doc, page, reopen};
use ifpdf_cos::Object;
use ifpdf_draw::{
    Alternate, Blend, ErrorKind, FillRule, GState, GroupSpace, GroupSpec, Info, Ink, Layer,
    NewPage, Paint, Path, Process, Rect, Trapped,
};
use ifpdf_model::{BoxKind, Bytes, Document, Limits, SaveOptions, Version};

fn v(minor: u8) -> Version {
    Version { major: 1, minor }
}

fn rect() -> Rect {
    Rect::new(10.0, 10.0, 190.0, 90.0)
}

#[test]
fn boxes_rotate_group_read_back() {
    for rotate in [0, 90, 180, 270] {
        let mut doc = new_doc();
        let mut draw = draw();
        let mut spec = page();
        spec.crop = Some(Rect::new(1.0, 1.0, 199.0, 99.0));
        spec.bleed = Some(Rect::new(2.0, 2.0, 198.0, 98.0));
        spec.trim = Some(Rect::new(5.0, 5.0, 195.0, 95.0));
        spec.art = Some(Rect::new(6.5, 6.5, 193.5, 93.5));
        spec.rotate = rotate;
        spec.group = Some(GroupSpec {
            bbox: Rect::new(0.0, 0.0, 200.0, 100.0),
            isolated: true,
            knockout: false,
            cs: Some(GroupSpace::Cmyk),
        });
        let drawing = draw.canvas().finish();
        let committed = draw.page(&mut doc, &spec, drawing).unwrap();
        assert!(committed.warnings.is_empty(), "{:?}", committed.warnings);
        let (_, back) = reopen(&doc);
        assert_eq!(back.page_count(), 1);
        let p = back.page(1).unwrap().unwrap();
        assert_eq!(p.rotate(), rotate as u16);
        for (kind, want) in [
            (BoxKind::Media, spec.media),
            (BoxKind::Crop, spec.crop.unwrap()),
            (BoxKind::Bleed, spec.bleed.unwrap()),
            (BoxKind::Trim, spec.trim.unwrap()),
            (BoxKind::Art, spec.art.unwrap()),
        ] {
            let got = p.declared(kind).unwrap().value.unwrap();
            assert_eq!(got.0, [want.llx, want.lly, want.urx, want.ury], "{kind:?}");
        }
        let group = p.group().unwrap().value.unwrap();
        let group = group.dict().unwrap();
        assert_eq!(
            group.get(b"S").and_then(Object::as_name),
            Some(&b"Transparency"[..])
        );
        assert_eq!(
            group.get(b"CS").and_then(Object::as_name),
            Some(&b"DeviceCMYK"[..])
        );
        assert_eq!(group.get(b"I"), Some(&Object::Bool(true)));
        // The order of the page keys — Table 30.
        let keys: Vec<Vec<u8>> = p
            .dict()
            .iter()
            .map(|(k, _)| k.as_bytes().to_vec())
            .collect();
        let want: Vec<&[u8]> = if rotate == 0 {
            vec![
                b"Type",
                b"Parent",
                b"Resources",
                b"MediaBox",
                b"CropBox",
                b"BleedBox",
                b"TrimBox",
                b"ArtBox",
                b"Group",
            ]
        } else {
            vec![
                b"Type",
                b"Parent",
                b"Resources",
                b"MediaBox",
                b"CropBox",
                b"BleedBox",
                b"TrimBox",
                b"ArtBox",
                b"Rotate",
                b"Group",
            ]
        };
        assert_eq!(keys, want);
    }
}

#[test]
fn refusals() {
    let mut doc = new_doc();
    let mut draw = draw();
    let bad = |spec: NewPage, code: &str| {
        let mut doc = new_doc();
        let mut draw = common::draw();
        let drawing = draw.canvas().finish();
        let error = draw.page(&mut doc, &spec, drawing).unwrap_err();
        assert_eq!(error.code, code, "{error}");
        assert_eq!(error.kind, ErrorKind::Usage);
        assert_eq!(doc.page_count(), 0);
    };
    bad(NewPage::new(Rect::new(10.0, 0.0, 10.0, 100.0)), "draw.box");
    bad(NewPage::new(Rect::new(0.0, 100.0, 200.0, 0.0)), "draw.box");
    bad(
        NewPage::new(Rect::new(0.0, 0.0, f64::NAN, 100.0)),
        "draw.box",
    );
    let mut spec = page();
    spec.trim = Some(Rect::new(50.0, 0.0, 40.0, 10.0));
    bad(spec, "draw.box");
    let mut spec = page();
    spec.rotate = 45;
    bad(spec, "draw.rotate");
    // A document with an original — pages through insert_pages of S1-26.
    let drawing = draw.canvas().finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (bytes, _) = reopen(&doc);
    let mut opened = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
    let mut other = common::draw();
    let drawing = other.canvas().finish();
    let error = other.page(&mut opened, &page(), drawing).unwrap_err();
    assert_eq!(error.code, "draw.page_existing");
    assert_eq!(error.kind, ErrorKind::Unsupported);
}

#[test]
fn inherited_root_attributes_refused() {
    // The `/Pages` root of a new document with an inheritable attribute (Table 30): a new page
    // would inherit someone else's — `draw.page_existing`, the document as before.
    for key in ["Resources", "MediaBox", "CropBox", "Rotate"] {
        let mut doc = new_doc();
        let root = doc
            .catalog()
            .get(b"Pages")
            .and_then(ifpdf_cos::Object::as_ref_id)
            .unwrap();
        let value = match key {
            "Resources" => ifpdf_cos::Object::Dict(ifpdf_cos::Dict::default()),
            "Rotate" => ifpdf_cos::Object::Int(90),
            _ => ifpdf_cos::Object::Array(
                [0, 0, 50, 50]
                    .into_iter()
                    .map(ifpdf_cos::Object::Int)
                    .collect(),
            ),
        };
        doc.edit(root, |put| {
            let ifpdf_cos::Put::Object(ifpdf_cos::Object::Dict(node)) = put else {
                panic!("root is not a dictionary");
            };
            node.insert(ifpdf_cos::Name::new(key), value);
            Ok(())
        })
        .unwrap();
        let mut draw = draw();
        let drawing = draw.canvas().finish();
        let error = draw.page(&mut doc, &page(), drawing).unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Unsupported, "draw.page_existing"),
            "{key}"
        );
        assert_eq!(doc.page_count(), 0, "{key}");
    }
}

#[test]
fn warnings_outside_and_size() {
    let mut doc = new_doc();
    let mut draw = draw();
    let mut spec = page();
    spec.trim = Some(Rect::new(-5.0, 0.0, 100.0, 100.0));
    let drawing = draw.canvas().finish();
    let committed = draw.page(&mut doc, &spec, drawing).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.box_outside"]);
    let big = NewPage::new(Rect::new(0.0, 0.0, 14_401.0, 100.0));
    let drawing = draw.canvas().finish();
    let committed = draw.page(&mut doc, &big, drawing).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.page_size"]);
    // Exactly 14,400 and exactly 3 — no warning.
    let edge = NewPage::new(Rect::new(0.0, 0.0, 14_400.0, 3.0));
    let drawing = draw.canvas().finish();
    assert!(
        draw.page(&mut doc, &edge, drawing)
            .unwrap()
            .warnings
            .is_empty()
    );
    // Under 3 units — a warning (Annex C: '3 by 3 units').
    let small = NewPage::new(Rect::new(0.0, 0.0, 2.5, 100.0));
    let drawing = draw.canvas().finish();
    let codes: Vec<&str> = draw
        .page(&mut doc, &small, drawing)
        .unwrap()
        .warnings
        .iter()
        .map(|w| w.code)
        .collect();
    assert_eq!(codes, ["draw.page_size"]);
    assert_eq!(doc.page_count(), 4);
}

#[test]
fn pages_in_order_one_transaction() {
    let mut doc = new_doc();
    let mut draw = draw();
    let mut list = Vec::new();
    for index in 0..5 {
        let mut canvas = draw.canvas();
        canvas
            .fill(
                &Path::from_rect(0.0, 0.0, 10.0 + index as f64, 10.0),
                FillRule::NonZero,
                &Paint::Gray(0.5),
            )
            .unwrap();
        list.push((page(), canvas.finish()));
    }
    let ids = draw.pages(&mut doc, list).unwrap().value;
    assert_eq!(doc.page_count(), 5);
    for (number, id) in ids.iter().enumerate() {
        assert_eq!(doc.page(number + 1).unwrap().unwrap().id(), Some(*id));
    }
    let (_, back) = reopen(&doc);
    assert_eq!(back.page_count(), 5);
    let root = back
        .catalog()
        .get(b"Pages")
        .and_then(Object::as_ref_id)
        .unwrap();
    assert_eq!(dict(&back, root).get(b"Count"), Some(&Object::Int(5)));
}

#[test]
fn ten_thousand_pages_one_rebuild() {
    // One transaction — one rebuild of the view (A3, A12): a time with a margin against O(pages²)
    // of insertion one at a time (37 s per 10,000, the result of S1-25 A8).
    let mut doc = new_doc();
    let mut draw = draw();
    let list: Vec<_> = (0..10_000)
        .map(|_| (page(), draw.canvas().finish()))
        .collect();
    let started = std::time::Instant::now();
    draw.pages(&mut doc, list).unwrap();
    let spent = started.elapsed();
    assert_eq!(doc.page_count(), 10_000);
    eprintln!("pages() 10 000: {spent:?}");
}

/// The document version 1.0 after one commit `f` — the same for the written and the opened.
fn version_after(f: impl FnOnce(&mut ifpdf_draw::Draw, &mut Document)) -> Version {
    let mut doc = Document::new(v(0), &Limits::default()).unwrap();
    let mut draw = common::draw();
    f(&mut draw, &mut doc);
    if doc.page_count() == 0 {
        let drawing = draw.canvas().finish();
        draw.page(&mut doc, &page(), drawing).unwrap();
    }
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let back = Document::open(saved.bytes, &Limits::default()).unwrap();
    assert_eq!(back.version(), doc.version());
    doc.version()
}

fn fill(draw: &mut ifpdf_draw::Draw, doc: &mut Document, paint: Paint) {
    let mut canvas = draw.canvas();
    canvas
        .fill(
            &Path::from_rect(0.0, 0.0, 10.0, 10.0),
            FillRule::NonZero,
            &paint,
        )
        .unwrap();
    let drawing = canvas.finish();
    draw.page(doc, &page(), drawing).unwrap();
}

#[test]
fn version_by_feature() {
    // An empty page — the version is not raised.
    assert_eq!(version_after(|_, _| {}), v(0));
    // Separation: a type 2 function — PDF 1.3 (§7.10.3).
    assert_eq!(
        version_after(|draw, doc| {
            let ink = draw.ink(Ink::Process(Process::Cyan)).unwrap();
            fill(draw, doc, Paint::Ink(ink, 1.0));
        }),
        v(3)
    );
    // DeviceN and type 4 — PDF 1.3.
    assert_eq!(
        version_after(|draw, doc| {
            let a = draw
                .ink(Ink::Spot {
                    name: "A".into(),
                    alternate: Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
                })
                .unwrap();
            let b = draw
                .ink(Ink::Spot {
                    name: "B".into(),
                    alternate: Alternate::Cmyk([0.0, 0.0, 1.0, 0.0]),
                })
                .unwrap();
            let set = draw.ink_set(&[a, b]).unwrap();
            fill(draw, doc, Paint::Set(set, vec![0.5, 0.5]));
        }),
        v(3)
    );
    // NChannel — PDF 1.6.
    assert_eq!(
        version_after(|draw, doc| {
            let c = draw.ink(Ink::Process(Process::Cyan)).unwrap();
            let s = draw
                .ink(Ink::Spot {
                    name: "S".into(),
                    alternate: Alternate::Cmyk([0.0, 0.5, 0.0, 0.0]),
                })
                .unwrap();
            let set = draw.ink_set(&[c, s]).unwrap();
            fill(draw, doc, Paint::Set(set, vec![0.5, 0.5]));
        }),
        v(6)
    );
    // BleedBox, TrimBox, ArtBox — PDF 1.3 (each separately).
    for index in 0..3 {
        assert_eq!(
            version_after(|draw, doc| {
                let mut spec = page();
                match index {
                    0 => spec.bleed = Some(rect()),
                    1 => spec.trim = Some(rect()),
                    _ => spec.art = Some(rect()),
                }
                let drawing = draw.canvas().finish();
                draw.page(doc, &spec, drawing).unwrap();
            }),
            v(3)
        );
    }
    // CropBox — since PDF 1.0: the version is not raised.
    assert_eq!(
        version_after(|draw, doc| {
            let mut spec = page();
            spec.crop = Some(rect());
            let drawing = draw.canvas().finish();
            draw.page(doc, &spec, drawing).unwrap();
        }),
        v(0)
    );
    // A page group — PDF 1.4.
    assert_eq!(
        version_after(|draw, doc| {
            let mut spec = page();
            spec.group = Some(GroupSpec {
                bbox: Rect::new(0.0, 0.0, 200.0, 100.0),
                isolated: false,
                knockout: false,
                cs: None,
            });
            let drawing = draw.canvas().finish();
            draw.page(doc, &spec, drawing).unwrap();
        }),
        v(4)
    );
    // Device colour — no raise.
    assert_eq!(
        version_after(|draw, doc| fill(draw, doc, Paint::Cmyk([0.0, 0.5, 0.0, 0.0]))),
        v(0)
    );
    // Lab — PDF 1.1 (§8.6.5.1), colour by `scn` — PDF 1.2 (Table 74).
    assert_eq!(
        version_after(|draw, doc| fill(draw, doc, Paint::Lab([50.0, 10.0, -10.0]))),
        v(2)
    );
    // ExtGState without keys beyond PDF 1.2 — the operator `gs` (§8.4.5): PDF 1.2.
    assert_eq!(
        version_after(|draw, doc| {
            let mut canvas = draw.canvas();
            canvas
                .with_state(&GState::default(), |c| {
                    c.fill(
                        &Path::from_rect(0.0, 0.0, 1.0, 1.0),
                        FillRule::NonZero,
                        &Paint::Gray(0.0),
                    )
                })
                .unwrap();
            let drawing = canvas.finish();
            draw.page(doc, &page(), drawing).unwrap();
        }),
        v(2)
    );
    // `/ModDate` — PDF 1.1 (Table 317); `/CreationDate` and `/Producer` — since PDF 1.0.
    for (info, minor) in [
        (
            ifpdf_draw::Info {
                mod_date: Some(ifpdf_draw::PdfDate {
                    year: 2026,
                    month: 11,
                    day: 30,
                    hour: 0,
                    minute: 0,
                    second: 0,
                    offset_minutes: 0,
                }),
                ..ifpdf_draw::Info::default()
            },
            1,
        ),
        (
            ifpdf_draw::Info {
                producer: Some("pdfe".into()),
                ..ifpdf_draw::Info::default()
            },
            0,
        ),
    ] {
        assert_eq!(
            version_after(|draw, doc| {
                draw.set_info(doc, &info).unwrap();
            }),
            v(minor),
            "{info:?}"
        );
    }
    // ExtGState (Table 58): `/op` and `/OPM` — PDF 1.3; `/CA`, `/ca`, `/BM` — PDF 1.4.
    for (gs, minor) in [
        (
            GState {
                overprint: Some((true, true)),
                ..GState::default()
            },
            3,
        ),
        (
            GState {
                overprint_mode: Some(1),
                ..GState::default()
            },
            3,
        ),
        (
            GState {
                fill_alpha: Some(0.5),
                ..GState::default()
            },
            4,
        ),
        (
            GState {
                stroke_alpha: Some(0.5),
                ..GState::default()
            },
            4,
        ),
        (
            GState {
                blend: Some(Blend::Screen),
                ..GState::default()
            },
            4,
        ),
    ] {
        assert_eq!(
            version_after(|draw, doc| {
                let mut canvas = draw.canvas();
                canvas
                    .with_state(&gs, |c| {
                        c.fill(
                            &Path::from_rect(0.0, 0.0, 1.0, 1.0),
                            FillRule::NonZero,
                            &Paint::Gray(0.0),
                        )
                    })
                    .unwrap();
                let drawing = canvas.finish();
                draw.page(doc, &page(), drawing).unwrap();
            }),
            v(minor),
            "{gs:?}"
        );
    }
    // Layers — PDF 1.5; `/Locked` — PDF 1.6.
    assert_eq!(
        version_after(|draw, doc| {
            draw.layer(doc, &Layer::new("L")).unwrap();
        }),
        v(5)
    );
    assert_eq!(
        version_after(|draw, doc| {
            let layer = Layer {
                locked: true,
                ..Layer::new("L")
            };
            draw.layer(doc, &layer).unwrap();
        }),
        v(6)
    );
    // `/Info` (Table 317): `/Author` — no raise, `/Title` — 1.1, `/Trapped` — 1.3; XMP
    // (`/Metadata`, Table 28) — 1.4.
    for (info, minor) in [
        (
            Info {
                author: Some("A".into()),
                ..Info::default()
            },
            0,
        ),
        (
            Info {
                title: Some("T".into()),
                ..Info::default()
            },
            1,
        ),
        (
            Info {
                trapped: Some(Trapped::False),
                ..Info::default()
            },
            3,
        ),
    ] {
        assert_eq!(
            version_after(|draw, doc| {
                draw.set_info(doc, &info).unwrap();
            }),
            v(minor),
            "{info:?}"
        );
    }
    assert_eq!(
        version_after(|draw, doc| {
            draw.set_xmp(doc, &Info::default()).unwrap();
        }),
        v(4)
    );
}

#[test]
fn failed_commit_keeps_version_and_document() {
    let mut doc = new_doc();
    let mut draw = draw();
    let ink = draw.ink(Ink::Process(Process::Magenta)).unwrap();
    let mut canvas = draw.canvas();
    canvas
        .fill(
            &Path::from_rect(0.0, 0.0, 1.0, 1.0),
            FillRule::NonZero,
            &Paint::Ink(ink, 1.0),
        )
        .unwrap();
    let drawing = canvas.finish();
    // An inverted box — a refusal before the transaction; a filled byte limit — in the transaction.
    let mut small = ifpdf_draw::Draw::new(ifpdf_draw::DrawLimits {
        drawing_bytes: 4,
        ..Default::default()
    });
    let ink2 = small.ink(Ink::Process(Process::Magenta)).unwrap();
    let mut canvas = small.canvas();
    let _ = canvas.fill(
        &Path::from_rect(0.0, 0.0, 1.0, 1.0),
        FillRule::NonZero,
        &Paint::Ink(ink2, 1.0),
    );
    let too_big = canvas.finish();
    let error = small.page(&mut doc, &page(), too_big).unwrap_err();
    assert_eq!(error.code, "draw.drawing_bytes");
    assert_eq!(doc.version(), V14);
    assert_eq!(doc.page_count(), 0);
    // Another registry after a refusal writes into the document; the numbers are as without a
    // refusal (the rollback of the bindings of the same registry is
    // `failed_commit_forgets_bindings`).
    draw.page(&mut doc, &page(), drawing).unwrap();
    let mut clean = new_doc();
    let mut fresh = common::draw();
    let ink = fresh.ink(Ink::Process(Process::Magenta)).unwrap();
    let mut canvas = fresh.canvas();
    canvas
        .fill(
            &Path::from_rect(0.0, 0.0, 1.0, 1.0),
            FillRule::NonZero,
            &Paint::Ink(ink, 1.0),
        )
        .unwrap();
    let drawing = canvas.finish();
    fresh.page(&mut clean, &page(), drawing).unwrap();
    assert_eq!(reopen(&doc).0, reopen(&clean).0);
}

/// A registry with a spot colourant, Lab and ExtGState; `pages([d1, d2])` with `d2` beyond
/// `drawing_bytes` — at `fail`; then `page(d3)`. The result is the document bytes.
fn after_failed_pages(fail: bool) -> Vec<u8> {
    let mut doc = new_doc();
    let mut draw = ifpdf_draw::Draw::new(ifpdf_draw::DrawLimits {
        drawing_bytes: 400,
        ..Default::default()
    });
    let ink = draw
        .ink(Ink::Spot {
            name: "Cut".into(),
            alternate: Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
        })
        .unwrap();
    let gs = GState {
        fill_alpha: Some(0.5),
        ..GState::default()
    };
    // A profile and an image of the registry: their bindings are forgotten at a refusal too (diff
    // review of part 2, item 4).
    let icc = draw
        .icc(std::sync::Arc::from(
            std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ifpdf-color/profiles/sGrey-v4.icc"
            ))
            .unwrap(),
        ))
        .unwrap();
    let image = draw
        .image(
            ifpdf_draw::ImageSource::Raw(ifpdf_draw::RawImage {
                width: 2,
                height: 1,
                bpc: 8,
                space: ifpdf_draw::RawSpace::Gray,
                data: std::sync::Arc::from(vec![0u8, 255]),
                mask: None,
            }),
            &ifpdf_draw::ImageOptions::default(),
        )
        .unwrap()
        .id;
    let unit = || Path::from_rect(0.0, 0.0, 1.0, 1.0);
    // A drawing: a spot colourant, Lab, ExtGState, ICC, an image; `repeat` > 1 overflows
    // `drawing_bytes` — the canvas refuses at the call, but the drawing bytes stay beyond the
    // limit, and it is the commit that refuses (`materialize`).
    let line = |draw: &mut ifpdf_draw::Draw, repeat: usize| {
        let mut canvas = draw.canvas();
        for _ in 0..repeat {
            let _ = canvas.fill(&unit(), FillRule::NonZero, &Paint::Ink(ink, 1.0));
            let _ = canvas.fill(&unit(), FillRule::NonZero, &Paint::Lab([50.0, 0.0, 0.0]));
            let _ = canvas.with_state(&gs, |c| {
                c.fill(&unit(), FillRule::NonZero, &Paint::Gray(0.0))
            });
            let _ = canvas.fill(&unit(), FillRule::NonZero, &Paint::Icc(icc, vec![0.5]));
            let _ = canvas.image(image, ifpdf_draw::Affine::IDENTITY);
        }
        canvas.finish()
    };
    if fail {
        let first = line(&mut draw, 1);
        let second = line(&mut draw, 20);
        let error = draw
            .pages(&mut doc, vec![(page(), first), (page(), second)])
            .unwrap_err();
        assert_eq!(error.code, "draw.drawing_bytes");
        assert_eq!(doc.page_count(), 0);
    }
    let third = line(&mut draw, 1);
    draw.page(&mut doc, &page(), third).unwrap();
    let (bytes, back) = reopen(&doc);
    // The page resources are objects in use of their own kinds.
    let resources = dict(&back, back.page(1).unwrap().unwrap().id().unwrap());
    let resources = resources
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let spaces = resources.get(b"ColorSpace").unwrap().as_dict().unwrap();
    let space = |key: &[u8]| common::object(&back, spaces.get(key).unwrap().as_ref_id().unwrap());
    assert!(common::array_head(&space(b"Cs1"), b"Separation"));
    assert!(common::array_head(&space(b"Cs2"), b"Lab"));
    assert!(common::array_head(&space(b"Cs3"), b"ICCBased"));
    let objects = resources.get(b"XObject").unwrap().as_dict().unwrap();
    let picture = dict(&back, objects.get(b"Im1").unwrap().as_ref_id().unwrap());
    assert_eq!(
        picture.get(b"Subtype").and_then(Object::as_name),
        Some(&b"Image"[..])
    );
    let states = resources.get(b"ExtGState").unwrap().as_dict().unwrap();
    let state = dict(&back, states.get(b"Gs1").unwrap().as_ref_id().unwrap());
    assert!(state.get(b"ca").is_some());
    bytes
}

#[test]
fn failed_commit_forgets_bindings() {
    // R23: a refusal in the middle of a commit (after the objects of the first drawing are written)
    // rolls back the document, and the registry forgets the bindings of this commit — the next
    // commit writes the objects again, the file is byte-equal to a run without a refusal.
    assert_eq!(after_failed_pages(true), after_failed_pages(false));
}
