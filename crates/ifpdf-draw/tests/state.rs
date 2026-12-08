//! ExtGState, overprint, transparency, soft masks (brief S1-27, R10).
mod common;

use common::{count, dict, draw, has_name, new_doc, page, reference, reopen};
use ifpdf_cos::{Object, Version};
use ifpdf_draw::{
    Blend, ErrorKind, FillRule, FormSpec, GState, GroupSpace, GroupSpec, Mask, MaskKind, Paint,
    Path, Rect,
};
use ifpdf_model::{Document, Limits};

fn square() -> Path {
    Path::from_rect(10.0, 10.0, 20.0, 20.0)
}

fn keys(dict: &ifpdf_cos::Dict) -> Vec<String> {
    dict.iter()
        .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
        .collect()
}

/// The ExtGState of the first page by resource name.
fn ext_gstate(doc: &Document, key: &[u8]) -> ifpdf_cos::Dict {
    let page = doc.page(1).unwrap().unwrap();
    let resources = dict(doc, page.id().unwrap())
        .get(b"Resources")
        .unwrap()
        .clone();
    let states = resources
        .as_dict()
        .unwrap()
        .get(b"ExtGState")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    dict(doc, reference(&states, key))
}

#[test]
fn keys_in_table_58_order_and_only_given() {
    let mut doc = Document::new(Version { major: 1, minor: 2 }, &Limits::default()).unwrap();
    let mut draw = draw();
    let gs = GState {
        overprint: Some((true, false)),
        overprint_mode: Some(1),
        fill_alpha: Some(0.5),
        stroke_alpha: Some(0.25),
        blend: Some(Blend::Multiply),
    };
    let mut canvas = draw.canvas();
    canvas
        .with_state(&gs, |c| {
            c.fill(&square(), FillRule::NonZero, &Paint::Gray(0.0))
        })
        .unwrap();
    let drawing = canvas.finish();
    assert_eq!(
        drawing.content(),
        b"q\n/Gs1 gs\n0 g\n10 10 20 20 re\nf\nQ\n".as_slice()
    );
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    let state = ext_gstate(&back, b"Gs1");
    assert_eq!(keys(&state), ["Type", "OP", "op", "OPM", "BM", "CA", "ca"]);
    assert_eq!(state.get(b"OP"), Some(&Object::Bool(false)));
    assert_eq!(state.get(b"op"), Some(&Object::Bool(true)));
    assert_eq!(state.get(b"OPM"), Some(&Object::Int(1)));
    // Transparency is PDF 1.4 (Table 58).
    assert_eq!(back.version(), Version { major: 1, minor: 4 });

    // Only overprint: `/OP` and `/op` both explicit, version 1.3.
    let mut doc = Document::new(Version { major: 1, minor: 2 }, &Limits::default()).unwrap();
    let mut draw = common::draw();
    let mut canvas = draw.canvas();
    let only = GState {
        overprint: Some((true, true)),
        ..GState::default()
    };
    canvas
        .with_state(&only, |c| {
            c.fill(&square(), FillRule::NonZero, &Paint::Gray(0.0))
        })
        .unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    assert_eq!(keys(&ext_gstate(&back, b"Gs1")), ["Type", "OP", "op"]);
    assert_eq!(back.version(), Version { major: 1, minor: 3 });
}

#[test]
fn equal_states_are_one_object() {
    let mut doc = new_doc();
    let mut draw = draw();
    let gs = GState {
        overprint: Some((true, true)),
        overprint_mode: Some(1),
        ..GState::default()
    };
    let other = GState {
        fill_alpha: Some(0.5),
        ..GState::default()
    };
    let mut canvas = draw.canvas();
    for state in [&gs, &other, &gs] {
        canvas
            .with_state(state, |c| {
                c.fill(&square(), FillRule::NonZero, &Paint::Gray(0.0))
            })
            .unwrap();
    }
    let drawing = canvas.finish();
    let text = String::from_utf8(drawing.content().to_vec()).unwrap();
    assert_eq!(text.matches("/Gs1 gs").count(), 2);
    assert_eq!(text.matches("/Gs2 gs").count(), 1);
    draw.page(&mut doc, &page(), drawing).unwrap();
    // A second drawing with the same state — the same object.
    let mut canvas = draw.canvas();
    canvas
        .with_state(&gs, |c| {
            c.fill(&square(), FillRule::NonZero, &Paint::Gray(0.0))
        })
        .unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    assert_eq!(count(&back, |o| has_name(o, b"Type", b"ExtGState")), 2);
}

#[test]
fn state_refusals() {
    let mut draw = draw();
    let mut canvas = draw.canvas();
    for gs in [
        GState {
            overprint_mode: Some(2),
            ..GState::default()
        },
        GState {
            fill_alpha: Some(1.5),
            ..GState::default()
        },
        GState {
            stroke_alpha: Some(f64::NAN),
            ..GState::default()
        },
    ] {
        let error = canvas.with_state(&gs, |_| Ok(())).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Usage, "{gs:?}");
    }
    // A refusal before `q`: the drawing is empty.
    assert!(canvas.content().is_empty());
}

fn mask_group(
    draw: &mut ifpdf_draw::Draw,
    doc: &mut Document,
    cs: Option<GroupSpace>,
) -> ifpdf_draw::FormId {
    let mut canvas = draw.canvas();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Gray(1.0))
        .unwrap();
    let drawing = canvas.finish();
    let mut spec = FormSpec::new(Rect::new(0.0, 0.0, 200.0, 100.0));
    spec.group = Some(GroupSpec {
        bbox: Rect::new(0.0, 0.0, 200.0, 100.0),
        isolated: false,
        knockout: false,
        cs,
    });
    draw.form(doc, drawing, &spec).unwrap().value
}

#[test]
fn soft_mask_dictionary() {
    let mut doc = new_doc();
    let mut draw = draw();
    let group = mask_group(&mut draw, &mut doc, Some(GroupSpace::Gray));
    let mask = Mask {
        kind: MaskKind::Luminosity,
        group,
        backdrop: Some(vec![0.0]),
    };
    let mut canvas = draw.canvas();
    canvas
        .soft_mask(&mask, |c| {
            c.fill(
                &square(),
                FillRule::NonZero,
                &Paint::Cmyk([0.0, 1.0, 0.0, 0.0]),
            )
        })
        .unwrap();
    let drawing = canvas.finish();
    assert_eq!(
        drawing.content(),
        b"q\n/Gs1 gs\n0 1 0 0 k\n10 10 20 20 re\nf\nQ\n".as_slice()
    );
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    let state = ext_gstate(&back, b"Gs1");
    let smask = state.get(b"SMask").unwrap().as_dict().unwrap();
    assert_eq!(keys(smask), ["Type", "S", "G", "BC"]);
    assert!(has_name(&Object::Dict(smask.clone()), b"S", b"Luminosity"));
    let form = dict(&back, reference(smask, b"G"));
    assert!(has_name(&Object::Dict(form.clone()), b"Subtype", b"Form"));
    assert!(form.get(b"Group").is_some());
    let report = common::required::check(&back);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
    assert!(report.checked.contains_key("144"));
}

#[test]
fn mask_group_refusals() {
    let mut doc = new_doc();
    let mut draw = draw();
    let without_cs = mask_group(&mut draw, &mut doc, None);
    let gray = mask_group(&mut draw, &mut doc, Some(GroupSpace::Gray));
    let mut canvas = draw.canvas();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Gray(1.0))
        .unwrap();
    let drawing = canvas.finish();
    let plain = draw
        .form(
            &mut doc,
            drawing,
            &FormSpec::new(Rect::new(0.0, 0.0, 10.0, 10.0)),
        )
        .unwrap()
        .value;
    let mut canvas = draw.canvas();
    for (kind, group, backdrop) in [
        (MaskKind::Luminosity, without_cs, None),
        (MaskKind::Alpha, plain, None),
        (MaskKind::Luminosity, gray, Some(vec![0.0, 0.0, 0.0])),
        (MaskKind::Luminosity, gray, Some(vec![2.0])),
        (MaskKind::Alpha, gray, Some(vec![0.0])),
    ] {
        let mask = Mask {
            kind,
            group,
            backdrop,
        };
        let error = canvas.soft_mask(&mask, |_| Ok(())).unwrap_err();
        assert_eq!(error.code, "draw.mask_group", "{mask:?}");
    }
    // Alpha without /CS — allowed.
    let mask = Mask {
        kind: MaskKind::Alpha,
        group: without_cs,
        backdrop: None,
    };
    canvas.soft_mask(&mask, |_| Ok(())).unwrap();
}

#[test]
fn icc_group_space() {
    // Diff review of part 2, item 3 (R10, R15): the group's `/CS` is a reference to the `[/ICCBased
    // s]` of the registry's profile (the same object as in `Paint::Icc`); the `/BC` of a Luminosity
    // mask — by the number of the profile's channels.
    let profile: std::sync::Arc<[u8]> = std::sync::Arc::from(
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
        ))
        .unwrap(),
    );
    let mut doc = new_doc();
    let mut draw = draw();
    let cmyk = draw.icc(profile).unwrap();
    let group = mask_group(&mut draw, &mut doc, Some(GroupSpace::Icc(cmyk)));
    let mask = Mask {
        kind: MaskKind::Luminosity,
        group,
        backdrop: Some(vec![0.0; 4]),
    };
    let mut canvas = draw.canvas();
    canvas
        .soft_mask(&mask, |c| {
            c.group(
                &GroupSpec {
                    bbox: Rect::new(0.0, 0.0, 200.0, 100.0),
                    isolated: true,
                    knockout: false,
                    cs: Some(GroupSpace::Icc(cmyk)),
                },
                |g| {
                    g.fill(
                        &square(),
                        FillRule::NonZero,
                        &Paint::Icc(cmyk, vec![0.0, 0.0, 0.0, 0.5]),
                    )
                },
            )
        })
        .unwrap();
    let error = canvas
        .soft_mask(
            &Mask {
                kind: MaskKind::Luminosity,
                group,
                backdrop: Some(vec![0.0]),
            },
            |_| Ok(()),
        )
        .unwrap_err();
    assert_eq!(error.code, "draw.mask_group");
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    // All `/Group` with `/CS` refer to one ICCBased object.
    let groups: Vec<Object> = common::live(&back)
        .iter()
        .filter_map(|(_, object)| {
            object
                .as_dict()
                .and_then(|d| d.get(b"Group"))
                .and_then(Object::as_dict)
                .and_then(|g| g.get(b"CS"))
                .cloned()
        })
        .collect();
    assert_eq!(groups.len(), 2, "{groups:?}");
    let id = groups[0].as_ref_id().unwrap();
    assert!(groups.iter().all(|cs| cs.as_ref_id() == Some(id)));
    let space = common::object(&back, id);
    assert!(common::array_head(&space, b"ICCBased"));
    // A profile of another registry — `draw.wrong_draw` at the group.
    let mut other = common::draw();
    let mut canvas = other.canvas();
    let error = canvas
        .group(
            &GroupSpec {
                bbox: Rect::new(0.0, 0.0, 10.0, 10.0),
                isolated: false,
                knockout: false,
                cs: Some(GroupSpace::Icc(cmyk)),
            },
            |_| Ok(()),
        )
        .unwrap_err();
    assert_eq!(error.code, "draw.wrong_draw");
}
