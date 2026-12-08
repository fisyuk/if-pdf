//! The canvas: operators, resource names, one object per value, a foreign registry and document
//! (brief S1-27, R4, R7, R23).
mod common;

use common::{array_head, count, dict, draw, new_doc, page, reference, reopen};
use ifpdf_cos::Object;
use ifpdf_draw::{
    Affine, Alternate, Cap, ErrorKind, FillRule, FormSpec, Ink, Join, Line, Paint, Path, Process,
    Rect,
};

fn square() -> Path {
    Path::from_rect(0.0, 0.0, 10.0, 10.0)
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

#[test]
fn operators_in_order() {
    let mut draw = draw();
    let mut canvas = draw.canvas();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Gray(0.5))
        .unwrap();
    canvas
        .fill(&square(), FillRule::EvenOdd, &Paint::Rgb([1.0, 0.0, 0.25]))
        .unwrap();
    let line = Line {
        width: 2.0,
        cap: Cap::Round,
        join: Join::Bevel,
        miter: 4.0,
        dash: Some((vec![3.0, 1.5], 0.5)),
    };
    let mut path = Path::new();
    path.move_to(1.0, 2.0)
        .line_to(3.0, 4.0)
        .curve_to(5.0, 6.0, 7.0, 8.0, 9.0, 10.0)
        .close();
    canvas
        .stroke(&path, &line, &Paint::Cmyk([0.0, 1.0, 0.0, 0.0]))
        .unwrap();
    canvas
        .fill_stroke(
            &square(),
            FillRule::EvenOdd,
            &Paint::Gray(1.0),
            &Line::default(),
            &Paint::Gray(0.0),
        )
        .unwrap();
    canvas
        .save(|c| {
            c.clip(&square(), FillRule::NonZero)?;
            c.transform(Affine::translate(5.0, -0.5))
        })
        .unwrap();
    assert_eq!(
        text(canvas.content()),
        "0.5 g\n0 0 10 10 re\nf\n\
         1 0 0.25 rg\n0 0 10 10 re\nf*\n\
         2 w\n1 J\n2 j\n4 M\n[3 1.5] 0.5 d\n0 1 0 0 K\n1 2 m\n3 4 l\n5 6 7 8 9 10 c\nh\nS\n\
         1 g\n1 w\n0 J\n0 j\n10 M\n[] 0 d\n0 G\n0 0 10 10 re\nB*\n\
         q\n0 0 10 10 re\nW\nn\n1 0 0 1 5 -0.5 cm\nQ\n"
    );
}

#[test]
fn refused_call_writes_nothing() {
    let mut draw = draw();
    let other = {
        let mut other = common::draw();
        other.ink(Ink::Process(Process::Cyan)).unwrap()
    };
    let mut canvas = draw.canvas();
    let cases: Vec<(Paint, &str)> = vec![
        (Paint::Gray(1.5), "draw.color"),
        (Paint::Gray(f64::NAN), "draw.number"),
        (Paint::Cmyk([0.0, -0.1, 0.0, 0.0]), "draw.color"),
        (Paint::Lab([101.0, 0.0, 0.0]), "draw.color"),
        (Paint::Lab([50.0, 128.0, 0.0]), "draw.color"),
        (Paint::Ink(other, 1.0), "draw.wrong_draw"),
    ];
    for (paint, code) in cases {
        let error = canvas
            .fill(&square(), FillRule::NonZero, &paint)
            .unwrap_err();
        assert_eq!(error.code, code, "{paint:?}");
        assert_eq!(error.kind, ErrorKind::Usage);
    }
    let mut bad = Path::new();
    bad.move_to(f64::INFINITY, 0.0);
    assert_eq!(
        canvas
            .fill(&bad, FillRule::NonZero, &Paint::Gray(0.0))
            .unwrap_err()
            .code,
        "draw.number"
    );
    let line = Line {
        dash: Some((vec![0.0, 0.0], 0.0)),
        ..Line::default()
    };
    assert_eq!(
        canvas
            .stroke(&square(), &line, &Paint::Gray(0.0))
            .unwrap_err()
            .code,
        "draw.line"
    );
    assert!(canvas.content().is_empty());
}

#[test]
fn save_closes_on_error_and_warns_nesting() {
    let mut draw = draw();
    let mut canvas = draw.canvas();
    let result = canvas.save(|c| c.fill(&square(), FillRule::NonZero, &Paint::Gray(2.0)));
    assert!(result.is_err());
    assert_eq!(text(canvas.content()), "q\nQ\n");
    fn nest(c: &mut ifpdf_draw::Canvas<'_>, left: usize) -> Result<(), ifpdf_draw::Error> {
        if left == 0 {
            return Ok(());
        }
        c.save(|c| nest(c, left - 1))
    }
    let mut canvas = draw.canvas();
    nest(&mut canvas, 28).unwrap();
    let mut doc = new_doc();
    let drawing = canvas.finish();
    let committed = draw.page(&mut doc, &page(), drawing).unwrap();
    assert!(committed.warnings.is_empty());
    let mut canvas = draw.canvas();
    nest(&mut canvas, 29).unwrap();
    let drawing = canvas.finish();
    let committed = draw.page(&mut doc, &page(), drawing).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.nesting"]);
}

#[test]
fn names_by_first_use_per_category() {
    let mut draw = draw();
    let cyan = draw.ink(Ink::Process(Process::Cyan)).unwrap();
    let spot = draw
        .ink(Ink::Spot {
            name: "Gold".into(),
            alternate: Alternate::Cmyk([0.0, 0.2, 0.8, 0.1]),
        })
        .unwrap();
    let mut doc = new_doc();
    let form = {
        let mut canvas = draw.canvas();
        canvas
            .fill(&square(), FillRule::NonZero, &Paint::Gray(0.0))
            .unwrap();
        let drawing = canvas.finish();
        draw.form(
            &mut doc,
            drawing,
            &FormSpec::new(Rect::new(0.0, 0.0, 10.0, 10.0)),
        )
        .unwrap()
        .value
    };
    let mut canvas = draw.canvas();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Ink(spot, 0.5))
        .unwrap();
    canvas.place(form, Affine::IDENTITY).unwrap();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Lab([50.0, 0.0, 0.0]))
        .unwrap();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Ink(cyan, 1.0))
        .unwrap();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Ink(spot, 1.0))
        .unwrap();
    let content = text(canvas.content()).to_string();
    assert!(content.starts_with("/Cs1 cs\n0.5 scn\n"));
    assert!(content.contains("q\n1 0 0 1 0 0 cm\n/Fm1 Do\nQ\n"));
    assert!(content.contains("/Cs2 cs\n50 0 0 scn\n"));
    assert!(content.contains("/Cs3 cs\n1 scn\n"));
    assert!(content.ends_with("/Cs1 cs\n1 scn\n0 0 10 10 re\nf\n"));
    let drawing = canvas.finish();
    let page_id = draw.page(&mut doc, &page(), drawing).unwrap().value;
    let (_, back) = reopen(&doc);
    let resources = dict(&back, page_id);
    let Some(Object::Dict(resources)) = resources.get(b"Resources") else {
        panic!("no /Resources");
    };
    let keys: Vec<&[u8]> = resources.iter().map(|(k, _)| k.as_bytes()).collect();
    assert_eq!(keys, [&b"ColorSpace"[..], b"XObject"]);
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("no /ColorSpace");
    };
    let names: Vec<&[u8]> = spaces.iter().map(|(k, _)| k.as_bytes()).collect();
    assert_eq!(names, [&b"Cs1"[..], b"Cs2", b"Cs3"]);
    for (_, value) in spaces.iter() {
        assert!(matches!(value, Object::Ref(_)));
    }
    let gold = common::object(&back, reference(spaces, b"Cs1"));
    assert!(array_head(&gold, b"Separation"));
    let lab = common::object(&back, reference(spaces, b"Cs2"));
    assert!(array_head(&lab, b"Lab"));
}

#[test]
fn one_object_per_value() {
    let mut doc = new_doc();
    let mut draw = draw();
    let spot = draw
        .ink(Ink::Spot {
            name: "CutContour".into(),
            alternate: Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
        })
        .unwrap();
    // A repeated registration of the same value — the same number.
    let again = draw
        .ink(Ink::Spot {
            name: "CutContour".into(),
            alternate: Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
        })
        .unwrap();
    assert_eq!(spot, again);
    let cyan = draw.ink(Ink::Process(Process::Cyan)).unwrap();
    let set = draw.ink_set(&[cyan, spot]).unwrap();
    assert_eq!(draw.ink_set(&[cyan, spot]).unwrap(), set);
    for _ in 0..3 {
        let mut canvas = draw.canvas();
        for paint in [
            Paint::Ink(spot, 1.0),
            Paint::Lab([10.0, 0.0, 0.0]),
            Paint::Set(set, vec![0.2, 0.3]),
            Paint::Ink(spot, 0.5),
        ] {
            canvas.fill(&square(), FillRule::NonZero, &paint).unwrap();
        }
        let drawing = canvas.finish();
        draw.page(&mut doc, &page(), drawing).unwrap();
    }
    let (_, back) = reopen(&doc);
    let separations = count(&back, |object| array_head(object, b"Separation"));
    assert_eq!(separations, 1);
    assert_eq!(count(&back, |object| array_head(object, b"Lab")), 1);
    assert_eq!(count(&back, |object| array_head(object, b"DeviceN")), 1);
    // Functions: a type 2 for a colourant and a type 4 for a set — one each.
    let functions = count(&back, |object| {
        object
            .as_dict()
            .is_some_and(|d| d.get(b"FunctionType").is_some())
    });
    assert_eq!(functions, 2);
}

#[test]
fn ink_conflict_and_names() {
    let mut draw = draw();
    draw.ink(Ink::Spot {
        name: "Gold".into(),
        alternate: Alternate::Cmyk([0.0, 0.2, 0.8, 0.1]),
    })
    .unwrap();
    let error = draw
        .ink(Ink::Spot {
            name: "Gold".into(),
            alternate: Alternate::Cmyk([0.0, 0.2, 0.8, 0.2]),
        })
        .unwrap_err();
    assert_eq!(error.code, "draw.ink_conflict");
    let spot = |name: String| Ink::Spot {
        name,
        alternate: Alternate::Gray(0.5),
    };
    for (name, code) in [
        (String::new(), "draw.ink_name"),
        ("x".repeat(128), "draw.ink_name"),
        ("a\0b".to_string(), "draw.ink_name"),
        ("All".to_string(), "draw.ink_name"),
        ("None".to_string(), "draw.ink_name"),
        ("Cyan".to_string(), "draw.ink_name"),
        ("Black".to_string(), "draw.ink_name"),
    ] {
        assert_eq!(draw.ink(spot(name)).unwrap_err().code, code);
    }
    assert!(draw.ink(spot("x".repeat(127))).is_ok());
    // A name — UTF-8 as is, delimiters and space are allowed (§7.3.5, `#xx`).
    assert!(draw.ink(spot("PANTONE 485 C/Ü".to_string())).is_ok());
    for alternate in [
        Alternate::Gray(1.2),
        Alternate::Rgb([0.0, 0.0, -1.0]),
        Alternate::Cmyk([0.0, 0.0, 0.0, f64::NAN]),
        Alternate::Lab([50.0, -129.0, 0.0]),
    ] {
        let error = draw
            .ink(Ink::Spot {
                name: "Bad".into(),
                alternate,
            })
            .unwrap_err();
        assert!(
            matches!(error.code, "draw.color" | "draw.number"),
            "{error}"
        );
    }
}

#[test]
fn foreign_drawing_and_document() {
    let mut first = draw();
    let mut second = draw();
    let drawing = first.canvas().finish();
    let mut doc = new_doc();
    let error = second.page(&mut doc, &page(), drawing).unwrap_err();
    assert_eq!(error.code, "draw.wrong_draw");
    assert_eq!(doc.page_count(), 0);
    // The registry remembers the document of the first entry.
    let drawing = first.canvas().finish();
    first.page(&mut doc, &page(), drawing).unwrap();
    let mut other = new_doc();
    let drawing = first.canvas().finish();
    let error = first.page(&mut other, &page(), drawing).unwrap_err();
    assert_eq!(error.code, "draw.wrong_document");
    assert_eq!(other.page_count(), 0);
    // A form XObject of another registry on the canvas — a refusal.
    let form = {
        let drawing = second.canvas().finish();
        let mut third_doc = new_doc();
        second
            .form(
                &mut third_doc,
                drawing,
                &FormSpec::new(Rect::new(0.0, 0.0, 1.0, 1.0)),
            )
            .unwrap()
            .value
    };
    let mut canvas = first.canvas();
    assert_eq!(
        canvas.place(form, Affine::IDENTITY).unwrap_err().code,
        "draw.wrong_draw"
    );
}

#[test]
fn rotate_helper_exact_on_quarters() {
    assert_eq!(Affine::rotate(90.0).0, [0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
    assert_eq!(Affine::rotate(180.0).0, [-1.0, 0.0, -0.0, -1.0, 0.0, 0.0]);
    assert_eq!(Affine::rotate(-90.0).0, [0.0, -1.0, 1.0, 0.0, 0.0, 0.0]);
    let m = Affine::rotate(30.0).0;
    assert!((m[0] - 3f64.sqrt() / 2.0).abs() < 1e-15);
    assert!((m[1] - 0.5).abs() < 1e-15);
    let then = Affine::translate(1.0, 2.0).then(&Affine::scale(2.0, 3.0));
    assert_eq!(then.0, [2.0, 0.0, 0.0, 3.0, 2.0, 6.0]);
}

#[test]
fn path_starts_with_move_or_rect() {
    // §8.5.2.1: the first path operator is `m` or `re`.
    let mut draw = common::draw();
    let mut canvas = draw.canvas();
    let mut starts = Vec::new();
    let mut line = Path::new();
    line.line_to(10.0, 10.0).line_to(50.0, 0.0).close();
    starts.push(line);
    let mut curve = Path::new();
    curve.curve_to(0.0, 0.0, 1.0, 1.0, 2.0, 0.0);
    starts.push(curve);
    let mut close = Path::new();
    close.close();
    starts.push(close);
    for path in &starts {
        let error = canvas
            .fill(path, FillRule::NonZero, &Paint::Gray(0.0))
            .unwrap_err();
        assert_eq!(error.code, "draw.path", "{path:?}");
        let error = canvas.clip(path, FillRule::NonZero).unwrap_err();
        assert_eq!(error.code, "draw.path", "{path:?}");
    }
    let mut moved = Path::new();
    moved
        .move_to(0.0, 0.0)
        .line_to(10.0, 10.0)
        .close()
        .line_to(5.0, 0.0);
    canvas
        .fill(&moved, FillRule::NonZero, &Paint::Gray(0.0))
        .unwrap();
    canvas
        .fill(
            &Path::from_rect(0.0, 0.0, 1.0, 1.0),
            FillRule::NonZero,
            &Paint::Gray(0.0),
        )
        .unwrap();
}
