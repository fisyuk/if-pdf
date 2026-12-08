//! Form XObjects and repetition by reference (brief S1-27, R12; principle 3), transparency groups
//! (R10).
mod common;

use common::{count, data, dict, draw, has_name, new_doc, page, reference, reopen};
use ifpdf_cos::Object;
use ifpdf_draw::{
    Affine, Draw, FillRule, FormId, FormSpec, GroupSpace, GroupSpec, Paint, Path, Rect,
};
use ifpdf_model::Document;

fn mark(draw: &mut Draw, doc: &mut Document, spec: &FormSpec) -> FormId {
    let mut canvas = draw.canvas();
    canvas
        .fill(
            &Path::from_rect(0.0, 0.0, 4.0, 4.0),
            FillRule::NonZero,
            &Paint::Cmyk([1.0, 1.0, 1.0, 1.0]),
        )
        .unwrap();
    let drawing = canvas.finish();
    draw.form(doc, drawing, spec).unwrap().value
}

fn is_form(object: &Object) -> bool {
    has_name(object, b"Subtype", b"Form")
}

#[test]
fn one_form_object_for_all_placements() {
    let mut doc = new_doc();
    let mut draw = draw();
    let form = mark(
        &mut draw,
        &mut doc,
        &FormSpec::new(Rect::new(0.0, 0.0, 4.0, 4.0)),
    );
    // 1,000 placements on a page: the content is exactly the bytes of the placements.
    let mut canvas = draw.canvas();
    let mut expected = Vec::new();
    for i in 0..1000 {
        let (x, y) = ((i % 50) as f64 * 4.0, (i / 50) as f64 * 5.0);
        canvas.place(form, Affine::translate(x, y)).unwrap();
        expected.extend_from_slice(format!("q\n1 0 0 1 {x} {y} cm\n/Fm1 Do\nQ\n").as_bytes());
    }
    let drawing = canvas.finish();
    assert_eq!(drawing.content(), expected.as_slice());
    let first = draw.page(&mut doc, &page(), drawing).unwrap().value;
    // 100 pages with a placement.
    let list: Vec<_> = (0..100)
        .map(|i| {
            let mut canvas = draw.canvas();
            canvas
                .place(form, Affine::rotate(f64::from(i) * 90.0))
                .unwrap();
            (page(), canvas.finish())
        })
        .collect();
    draw.pages(&mut doc, list).unwrap();
    let (_, back) = reopen(&doc);
    assert_eq!(back.page_count(), 101);
    assert_eq!(count(&back, is_form), 1);
    let content = dict(&back, first);
    let stream = reference(&content, b"Contents");
    assert_eq!(data(&back, stream), expected);
    for number in 2..=101 {
        let p = back.page(number).unwrap().unwrap();
        let xobjects = p
            .dict()
            .get(b"Resources")
            .and_then(Object::as_dict)
            .and_then(|r| r.get(b"XObject"))
            .and_then(Object::as_dict)
            .unwrap();
        assert_eq!(
            reference(xobjects, b"Fm1"),
            reference(
                content
                    .get(b"Resources")
                    .and_then(Object::as_dict)
                    .and_then(|r| r.get(b"XObject"))
                    .and_then(Object::as_dict)
                    .unwrap(),
                b"Fm1"
            )
        );
    }
}

#[test]
fn form_dictionary() {
    let mut doc = new_doc();
    let mut draw = draw();
    let plain = FormSpec::new(Rect::new(-1.0, -2.0, 4.5, 4.0));
    let id_plain = mark(&mut draw, &mut doc, &plain);
    let mut turned = FormSpec::new(Rect::new(0.0, 0.0, 4.0, 4.0));
    turned.matrix = Affine([0.0, 1.0, -1.0, 0.0, 4.0, 0.0]);
    turned.group = Some(GroupSpec {
        bbox: Rect::new(0.0, 0.0, 4.0, 4.0),
        isolated: true,
        knockout: true,
        cs: Some(GroupSpace::Rgb),
    });
    let id_turned = mark(&mut draw, &mut doc, &turned);
    let mut canvas = draw.canvas();
    canvas.place(id_plain, Affine::IDENTITY).unwrap();
    canvas.place(id_turned, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    let page_id = draw.page(&mut doc, &page(), drawing).unwrap().value;
    let (_, back) = reopen(&doc);
    let xobjects = dict(&back, page_id)
        .get(b"Resources")
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"XObject"))
        .and_then(Object::as_dict)
        .unwrap()
        .clone();
    let a = dict(&back, reference(&xobjects, b"Fm1"));
    let keys: Vec<&[u8]> = a.iter().map(|(k, _)| k.as_bytes()).collect();
    assert_eq!(
        keys,
        [
            &b"Type"[..],
            b"Subtype",
            b"BBox",
            b"Resources",
            b"Length",
            b"Filter"
        ]
    );
    assert_eq!(
        common::numbers(a.get(b"BBox").unwrap()),
        [-1.0, -2.0, 4.5, 4.0]
    );
    let b = dict(&back, reference(&xobjects, b"Fm2"));
    assert_eq!(
        common::numbers(b.get(b"Matrix").unwrap()),
        [0.0, 1.0, -1.0, 0.0, 4.0, 0.0]
    );
    let group = b.get(b"Group").and_then(Object::as_dict).unwrap();
    assert!(has_name(
        &Object::Dict(group.clone()),
        b"S",
        b"Transparency"
    ));
    assert_eq!(group.get(b"K"), Some(&Object::Bool(true)));
    assert_eq!(back.version().minor, 4);
    // An empty or inverted BBox — a refusal, the document as before.
    let before = reopen(&doc).0;
    let drawing = draw.canvas().finish();
    let error = draw
        .form(
            &mut doc,
            drawing,
            &FormSpec::new(Rect::new(0.0, 0.0, 0.0, 1.0)),
        )
        .unwrap_err();
    assert_eq!(error.code, "draw.box");
    assert_eq!(reopen(&doc).0, before);
}

#[test]
fn group_is_form_with_group_and_do() {
    let mut doc = new_doc();
    let mut draw = draw();
    let mut canvas = draw.canvas();
    let spec = GroupSpec {
        bbox: Rect::new(0.0, 0.0, 50.0, 50.0),
        isolated: false,
        knockout: false,
        cs: Some(GroupSpace::Cmyk),
    };
    canvas
        .group(&spec, |c| {
            c.fill(
                &Path::from_rect(0.0, 0.0, 10.0, 10.0),
                FillRule::NonZero,
                &Paint::Cmyk([0.0, 1.0, 0.0, 0.0]),
            )
        })
        .unwrap();
    // An error inside a group — no group and no bytes.
    let before = canvas.content().len();
    assert!(
        canvas
            .group(&spec, |c| c.fill(
                &Path::from_rect(0.0, 0.0, 1.0, 1.0),
                FillRule::NonZero,
                &Paint::Gray(7.0)
            ))
            .is_err()
    );
    assert_eq!(canvas.content().len(), before);
    canvas.group(&spec, |_| Ok(())).unwrap();
    assert_eq!(canvas.content(), b"/Fm1 Do\n/Fm2 Do\n");
    let drawing = canvas.finish();
    let page_id = draw.page(&mut doc, &page(), drawing).unwrap().value;
    let (_, back) = reopen(&doc);
    assert_eq!(count(&back, is_form), 2);
    let xobjects = dict(&back, page_id)
        .get(b"Resources")
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"XObject"))
        .and_then(Object::as_dict)
        .unwrap()
        .clone();
    let form = dict(&back, reference(&xobjects, b"Fm1"));
    let group = form.get(b"Group").and_then(Object::as_dict).unwrap();
    assert!(has_name(&Object::Dict(group.clone()), b"CS", b"DeviceCMYK"));
    assert!(group.get(b"I").is_none() && group.get(b"K").is_none());
    assert_eq!(
        data(&back, reference(&xobjects, b"Fm1")),
        b"0 1 0 0 k\n0 0 10 10 re\nf\n"
    );
}
