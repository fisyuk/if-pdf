//! Colourants, tint transforms, sets and the colourants of an existing document (brief S1-27, R8,
//! R9; A4).
mod common;

use common::{array_head, count, dict, draw, new_doc, object, page, reference, reopen};
use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Limits as ColorLimits, Reading};
use ifpdf_cos::Object;
use ifpdf_cos::testing::flat;
use ifpdf_draw::{Alternate, Draw, ErrorKind, FillRule, Ink, InkId, Paint, Path, Process};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, Limits, ObjId};

fn square() -> Path {
    Path::from_rect(0.0, 0.0, 10.0, 10.0)
}

fn spot(name: &str, alternate: Alternate) -> Ink {
    Ink::Spot {
        name: name.into(),
        alternate,
    }
}

/// A page with fills `paints`; the page object number.
fn paint_page(draw: &mut Draw, doc: &mut Document, paints: &[Paint]) -> ObjId {
    let mut canvas = draw.canvas();
    for paint in paints {
        canvas.fill(&square(), FillRule::NonZero, paint).unwrap();
    }
    let drawing = canvas.finish();
    draw.page(doc, &page(), drawing).unwrap().value
}

/// The page space `/Cs1`.
fn first_space(doc: &Document, page: ObjId) -> ObjId {
    let page = dict(doc, page);
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("no /Resources");
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("no /ColorSpace");
    };
    reference(spaces, b"Cs1")
}

/// A function from the document: parse and evaluation by `ifpdf-color` per the standard, without gs
/// adjustments.
fn function(doc: &Document, id: ObjId) -> Function {
    let limits = ColorLimits::default();
    let mut work = Work::new(usize::MAX);
    let mut reader = Reader {
        doc,
        limits: &limits,
        work: &mut work,
        reading: Reading::Standard,
    };
    let value = doc.value(id).unwrap().unwrap();
    let function = Function::parse(&mut reader, Node::Value(value))
        .unwrap()
        .unwrap();
    assert_eq!(function.quirks(), ifpdf_color::function::Quirks::NONE);
    function
}

fn eval(function: &Function, input: &[f64], outputs: usize) -> Vec<f64> {
    let input: Vec<f32> = input.iter().map(|value| *value as f32).collect();
    let mut output = vec![0f32; outputs];
    let quirks = function
        .eval(&input, &mut output, Reading::Standard)
        .unwrap();
    assert_eq!(quirks, ifpdf_color::function::Quirks::NONE);
    output.iter().map(|value| f64::from(*value)).collect()
}

#[test]
fn tint_functions_by_alternate() {
    /// A colourant, alternate colour space, `C0`, `C1`.
    type Case = (Ink, &'static [u8], Vec<f64>, Vec<f64>);
    let cases: Vec<Case> = vec![
        (
            Ink::Process(Process::Cyan),
            b"DeviceCMYK",
            vec![0.0; 4],
            vec![1.0, 0.0, 0.0, 0.0],
        ),
        (
            Ink::Process(Process::Black),
            b"DeviceCMYK",
            vec![0.0; 4],
            vec![0.0, 0.0, 0.0, 1.0],
        ),
        (Ink::All, b"DeviceCMYK", vec![0.0; 4], vec![1.0; 4]),
        (Ink::None, b"DeviceCMYK", vec![0.0; 4], vec![0.0; 4]),
        (
            spot("Cmyk", Alternate::Cmyk([0.1, 0.2, 0.3, 0.4])),
            b"DeviceCMYK",
            vec![0.0; 4],
            vec![0.1, 0.2, 0.3, 0.4],
        ),
        (
            spot("Rgb", Alternate::Rgb([0.5, 0.25, 0.0])),
            b"DeviceRGB",
            vec![1.0; 3],
            vec![0.5, 0.25, 0.0],
        ),
        (
            spot("Gray", Alternate::Gray(0.3)),
            b"DeviceGray",
            vec![1.0],
            vec![0.3],
        ),
        (
            spot("Lab", Alternate::Lab([60.0, -20.5, 30.0])),
            b"Lab",
            vec![100.0, 0.0, 0.0],
            vec![60.0, -20.5, 30.0],
        ),
    ];
    for (ink, alternate, c0, c1) in cases {
        let name = ink.name().to_string();
        let mut doc = new_doc();
        let mut draw = draw();
        let id = draw.ink(ink).unwrap();
        let page = paint_page(&mut draw, &mut doc, &[Paint::Ink(id, 0.5)]);
        let (_, back) = reopen(&doc);
        let space = object(&back, first_space(&back, page));
        let Object::Array(items) = &space else {
            panic!("{name}: not an array");
        };
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].as_name(), Some(&b"Separation"[..]));
        assert_eq!(items[1].as_name(), Some(name.as_bytes()));
        if alternate == b"Lab" {
            let lab = object(&back, items[2].as_ref_id().unwrap());
            let Object::Array(lab) = lab else {
                panic!("Lab is not an array");
            };
            assert_eq!(lab[0].as_name(), Some(&b"Lab"[..]));
            let params = lab[1].as_dict().unwrap();
            assert_eq!(
                common::numbers(params.get(b"WhitePoint").unwrap()),
                [0.9642, 1.0, 0.8249]
            );
            assert_eq!(
                common::numbers(params.get(b"Range").unwrap()),
                [-128.0, 127.0, -128.0, 127.0]
            );
        } else {
            assert_eq!(items[2].as_name(), Some(alternate), "{name}");
        }
        let function_id = items[3].as_ref_id().unwrap();
        let fd = dict(&back, function_id);
        assert_eq!(fd.get(b"FunctionType"), Some(&Object::Int(2)));
        assert_eq!(common::numbers(fd.get(b"Domain").unwrap()), [0.0, 1.0]);
        assert_eq!(fd.get(b"N"), Some(&Object::Int(1)));
        assert_eq!(common::numbers(fd.get(b"C0").unwrap()), c0, "{name}");
        assert_eq!(common::numbers(fd.get(b"C1").unwrap()), c1, "{name}");
        let f = function(&back, function_id);
        for t in [0.0, 0.5, 1.0] {
            let got = eval(&f, &[t], c0.len());
            for (k, value) in got.iter().enumerate() {
                let want = c0[k] + t * (c1[k] - c0[k]);
                assert!(
                    (value - want).abs() <= 1e-5 * want.abs().max(1.0),
                    "{name} {t}"
                );
            }
        }
        assert_eq!(back.version().minor, 4);
    }
}

/// k = 1 − ∏ᵢ (1 − tᵢ·cᵢₖ) (R9).
fn formula(members: &[[f64; 4]], tints: &[f64]) -> [f64; 4] {
    let mut out = [0.0; 4];
    for (k, slot) in out.iter_mut().enumerate() {
        let product: f64 = members
            .iter()
            .zip(tints)
            .map(|(c, t)| 1.0 - t * c[k])
            .product();
        *slot = 1.0 - product;
    }
    out
}

/// A set of `members` in a document; the function of the set and the CMYK of the members.
fn set_function(members: &[Ink]) -> (Document, ObjId, Vec<[f64; 4]>) {
    let mut doc = new_doc();
    let mut draw = draw();
    let ids: Vec<InkId> = members
        .iter()
        .map(|ink| draw.ink(ink.clone()).unwrap())
        .collect();
    let set = draw.ink_set(&ids).unwrap();
    let page = paint_page(
        &mut draw,
        &mut doc,
        &[Paint::Set(set, vec![0.5; members.len()])],
    );
    let (_, back) = reopen(&doc);
    let space = object(&back, first_space(&back, page));
    let Object::Array(items) = space else {
        panic!("not an array")
    };
    assert_eq!(items[0].as_name(), Some(&b"DeviceN"[..]));
    assert_eq!(items[2].as_name(), Some(&b"DeviceCMYK"[..]));
    let cmyk = members
        .iter()
        .map(|ink| match ink {
            Ink::Process(Process::Cyan) => [1.0, 0.0, 0.0, 0.0],
            Ink::Process(Process::Magenta) => [0.0, 1.0, 0.0, 0.0],
            Ink::Process(Process::Yellow) => [0.0, 0.0, 1.0, 0.0],
            Ink::Process(Process::Black) => [0.0, 0.0, 0.0, 1.0],
            Ink::Spot {
                alternate: Alternate::Cmyk(c),
                ..
            } => *c,
            other => panic!("{other:?}"),
        })
        .collect();
    let id = items[3].as_ref_id().unwrap();
    (back, id, cmyk)
}

fn check(function: &Function, members: &[[f64; 4]], tints: &[f64]) {
    let got = eval(function, tints, 4);
    let want = formula(members, tints);
    for k in 0..4 {
        assert!(
            (got[k] - want[k]).abs() <= 1e-6,
            "tints {tints:?}, k {k}: {} against {}",
            got[k],
            want[k]
        );
    }
}

/// All grid points 0, 0.25, …, 1 for n members.
fn grid(n: usize, mut f: impl FnMut(&[f64])) {
    let steps = [0.0, 0.25, 0.5, 0.75, 1.0];
    let total = steps.len().pow(n as u32);
    let mut tints = vec![0.0; n];
    for mut index in 0..total {
        for slot in tints.iter_mut() {
            *slot = steps[index % steps.len()];
            index /= steps.len();
        }
        f(&tints);
    }
}

fn spots(count: usize) -> Vec<Ink> {
    (0..count)
        .map(|i| {
            let f = |k: usize| ((i * 7 + k * 13) % 11) as f64 / 10.0;
            spot(
                &format!("Spot {i}"),
                Alternate::Cmyk([f(0), f(1), f(2), f(3)].map(|v| v.min(1.0))),
            )
        })
        .collect()
}

#[test]
fn type4_by_formula_small_sets() {
    let sets: Vec<Vec<Ink>> = vec![
        vec![spot("A", Alternate::Cmyk([0.0, 0.5, 0.25, 0.1]))],
        vec![
            Ink::Process(Process::Cyan),
            spot("B", Alternate::Cmyk([0.3, 0.0, 0.7, 0.05])),
        ],
        vec![
            Ink::Process(Process::Cyan),
            Ink::Process(Process::Magenta),
            spot("C", Alternate::Cmyk([0.1, 0.2, 0.3, 0.4])),
            spot("D", Alternate::Cmyk([0.9, 0.0, 0.0, 0.5])),
            Ink::Process(Process::Black),
        ],
        // Process only — the identity.
        vec![
            Ink::Process(Process::Cyan),
            Ink::Process(Process::Magenta),
            Ink::Process(Process::Yellow),
            Ink::Process(Process::Black),
        ],
    ];
    for members in sets {
        let (doc, id, cmyk) = set_function(&members);
        let f = function(&doc, id);
        let fd = dict(&doc, id);
        assert_eq!(fd.get(b"FunctionType"), Some(&Object::Int(4)));
        assert_eq!(
            common::numbers(fd.get(b"Domain").unwrap()),
            [0.0, 1.0].repeat(members.len())
        );
        assert_eq!(
            common::numbers(fd.get(b"Range").unwrap()),
            [0.0, 1.0].repeat(4)
        );
        let program = common::data(&doc, id);
        assert!(
            !program.iter().any(|b| *b == b'e' || *b == b'E') || {
                // The words exch are present; exponents in numbers are not.
                String::from_utf8_lossy(&program)
                    .split_whitespace()
                    .filter(|w| w.starts_with(|c: char| c.is_ascii_digit() || c == '-'))
                    .all(|w| !w.contains(['e', 'E']))
            }
        );
        grid(members.len(), |tints| check(&f, &cmyk, tints));
    }
}

#[test]
fn type4_by_formula_32_members_sample() {
    let mut members = vec![
        Ink::Process(Process::Cyan),
        Ink::Process(Process::Magenta),
        Ink::Process(Process::Yellow),
        Ink::Process(Process::Black),
    ];
    members.extend(spots(28));
    let (doc, id, cmyk) = set_function(&members);
    let f = function(&doc, id);
    let steps = [0.0, 0.25, 0.5, 0.75, 1.0];
    for t in steps {
        check(&f, &cmyk, &[t; 32]);
    }
    for member in 0..32 {
        for base in [0.0, 1.0] {
            for t in steps {
                let mut tints = [base; 32];
                tints[member] = t;
                check(&f, &cmyk, &tints);
            }
        }
    }
    // 1,000 points: an own generator with a fixed seed (LCG, Numerical Recipes).
    let mut state: u64 = 20_261_130;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..1000 {
        let tints: Vec<f64> = (0..32).map(|_| next()).collect();
        check(&f, &cmyk, &tints);
    }
}

#[test]
fn nchannel_and_devicen_attributes() {
    let mut doc = new_doc();
    let mut draw = draw();
    let cyan = draw.ink(Ink::Process(Process::Cyan)).unwrap();
    let gold = draw
        .ink(spot("Gold", Alternate::Cmyk([0.0, 0.2, 0.8, 0.1])))
        .unwrap();
    let silver = draw
        .ink(spot("Silver", Alternate::Cmyk([0.1, 0.0, 0.0, 0.3])))
        .unwrap();
    let nchannel = draw.ink_set(&[cyan, gold]).unwrap();
    let devicen = draw.ink_set(&[silver, gold]).unwrap();
    let page = paint_page(
        &mut draw,
        &mut doc,
        &[
            Paint::Ink(gold, 1.0),
            Paint::Set(nchannel, vec![1.0, 0.5]),
            Paint::Set(devicen, vec![0.5, 0.5]),
        ],
    );
    let (_, back) = reopen(&doc);
    let resources = dict(&back, page);
    let spaces = resources
        .get(b"Resources")
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"ColorSpace"))
        .and_then(Object::as_dict)
        .unwrap()
        .clone();
    let gold_space = reference(&spaces, b"Cs1");
    let Object::Array(n) = object(&back, reference(&spaces, b"Cs2")) else {
        panic!()
    };
    let names: Vec<&[u8]> = match &n[1] {
        Object::Array(items) => items.iter().map(|i| i.as_name().unwrap()).collect(),
        _ => panic!(),
    };
    assert_eq!(names, [&b"Cyan"[..], b"Gold"]);
    let attrs = n[4].as_dict().unwrap();
    assert_eq!(
        attrs.get(b"Subtype").and_then(Object::as_name),
        Some(&b"NChannel"[..])
    );
    let colorants = attrs.get(b"Colorants").and_then(Object::as_dict).unwrap();
    assert_eq!(colorants.len(), 1);
    assert_eq!(reference(colorants, b"Gold"), gold_space);
    let process = attrs.get(b"Process").and_then(Object::as_dict).unwrap();
    assert_eq!(
        process.get(b"ColorSpace").and_then(Object::as_name),
        Some(&b"DeviceCMYK"[..])
    );
    let components: Vec<&[u8]> = match process.get(b"Components") {
        Some(Object::Array(items)) => items.iter().map(|i| i.as_name().unwrap()).collect(),
        _ => panic!(),
    };
    assert_eq!(components, [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"]);
    let Object::Array(d) = object(&back, reference(&spaces, b"Cs3")) else {
        panic!()
    };
    let attrs = d[4].as_dict().unwrap();
    assert!(attrs.get(b"Subtype").is_none());
    assert!(attrs.get(b"Process").is_none());
    let colorants = attrs.get(b"Colorants").and_then(Object::as_dict).unwrap();
    assert_eq!(reference(colorants, b"Gold"), gold_space);
    assert!(array_head(
        &object(&back, reference(colorants, b"Silver")),
        b"Separation"
    ));
    assert_eq!(back.version().minor, 6);
}

#[test]
fn set_refusals() {
    let mut draw = draw();
    let many: Vec<InkId> = spots(33)
        .into_iter()
        .map(|ink| draw.ink(ink).unwrap())
        .collect();
    let error = draw.ink_set(&many).unwrap_err();
    assert_eq!((error.kind, error.code), (ErrorKind::Usage, "draw.inkset"));
    assert!(draw.ink_set(&many[..32]).is_ok());
    assert_eq!(draw.ink_set(&[]).unwrap_err().code, "draw.inkset");
    assert_eq!(
        draw.ink_set(&[many[0], many[0]]).unwrap_err().code,
        "draw.inkset"
    );
    let all = draw.ink(Ink::All).unwrap();
    let none = draw.ink(Ink::None).unwrap();
    assert_eq!(
        draw.ink_set(&[many[0], all]).unwrap_err().code,
        "draw.inkset"
    );
    assert_eq!(draw.ink_set(&[none]).unwrap_err().code, "draw.inkset");
    let lab = draw
        .ink(spot("LabSpot", Alternate::Lab([50.0, 0.0, 0.0])))
        .unwrap();
    let error = draw.ink_set(&[many[0], lab]).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Unsupported, "draw.inkset_alternate")
    );
    let set = draw.ink_set(&[many[0], many[1]]).unwrap();
    let mut canvas = draw.canvas();
    assert_eq!(
        canvas
            .fill(&square(), FillRule::NonZero, &Paint::Set(set, vec![0.5]))
            .unwrap_err()
            .code,
        "draw.color"
    );
}

// --- The colourants of an existing document (R8) -------------------------------------------

const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";

/// A document from bodies: catalog 1, root 2 with the pages `pages` (numbers from 3).
fn existing(pages: &[&str], extra: &[(u32, &str)]) -> Document {
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 3 + i)).collect();
    let root = format!(
        "<< /Type /Pages /Kids [{}] /Count {} /MediaBox [0 0 200 100] >>",
        kids.join(" "),
        pages.len()
    );
    let page_bodies: Vec<String> = pages
        .iter()
        .map(|resources| format!("<< /Type /Page /Parent 2 0 R /Resources {resources} >>"))
        .collect();
    let mut objects: Vec<(u32, u16, &[u8])> = vec![(1, 0, CATALOG), (2, 0, root.as_bytes())];
    for (i, body) in page_bodies.iter().enumerate() {
        objects.push((3 + i as u32, 0, body.as_bytes()));
    }
    for (number, body) in extra {
        objects.push((*number, 0, body.as_bytes()));
    }
    let bytes = flat("1.7", &objects);
    Document::open(Bytes::from(bytes), &Limits::default()).unwrap()
}

const CUT: &str = "[/Separation /CutContour /DeviceCMYK 21 0 R]";
const MAGENTA_FN: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";

/// `realize` with a fill of the colourant `ink`: the resource `/Cs1` and warnings.
fn realize(doc: &mut Document, ink: Ink) -> (Object, Vec<&'static str>) {
    let mut draw = draw();
    let id = draw.ink(ink).unwrap();
    let mut canvas = draw.canvas();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Ink(id, 1.0))
        .unwrap();
    let drawing = canvas.finish();
    let committed = draw.realize(doc, drawing).unwrap();
    let spaces = committed
        .value
        .resources
        .get(b"ColorSpace")
        .and_then(Object::as_dict)
        .unwrap();
    assert_eq!(spaces.len(), 1);
    let codes = committed.warnings.iter().map(|w| w.code).collect();
    (spaces.get(b"Cs1").unwrap().clone(), codes)
}

fn cut(alternate: [f64; 4]) -> Ink {
    spot("CutContour", Alternate::Cmyk(alternate))
}

#[test]
fn existing_same_ink_reused() {
    let mut doc = existing(
        &["<< /ColorSpace << /CS0 20 0 R >> >>"],
        &[(20, CUT), (21, MAGENTA_FN)],
    );
    let before = count(&doc, |o| array_head(o, b"Separation"));
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert_eq!(space, Object::Ref(ObjId::new(20, 0)));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(count(&doc, |o| array_head(o, b"Separation")), before);
}

#[test]
fn existing_other_ink_own_space_and_warning() {
    let mut doc = existing(
        &["<< /ColorSpace << /CS0 20 0 R >> >>"],
        &[(20, CUT), (21, MAGENTA_FN)],
    );
    let (space, warnings) = realize(&mut doc, cut([1.0, 0.0, 0.0, 0.0]));
    let id = space.as_ref_id().unwrap();
    assert_ne!(id, ObjId::new(20, 0));
    assert!(array_head(&object(&doc, id), b"Separation"));
    assert_eq!(warnings, ["draw.ink_existing"]);
}

#[test]
fn existing_colorants_member_reused() {
    let devicen = "[/DeviceN [/CutContour /Gold] /DeviceCMYK 22 0 R << /Colorants << /CutContour 20 0 R /Gold [/Separation /Gold /DeviceCMYK 23 0 R] >> >>]";
    let mut doc = existing(
        &["<< /ColorSpace << /DN 24 0 R >> >>"],
        &[
            (20, CUT),
            (21, MAGENTA_FN),
            (
                22,
                "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
            ),
            (
                23,
                "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>",
            ),
            (24, devicen),
        ],
    );
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert_eq!(space, Object::Ref(ObjId::new(20, 0)));
    assert!(warnings.is_empty());
    // A direct array in /Colorants: there is nothing to refer to — its own, no warning.
    let (space, warnings) = realize(
        &mut doc,
        spot("Gold", Alternate::Cmyk([0.0, 0.2, 0.8, 0.1])),
    );
    assert!(space.as_ref_id().unwrap().num > 24);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn existing_different_functions_are_other() {
    for function in [
        // Type 0 (a stream) — another.
        "<< /FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8 /Length 8 >>\nstream\nabcdefgh\nendstream",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 2 >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0.1] /C1 [0 1 0 0] /N 1 >>",
    ] {
        let mut doc = existing(
            &["<< /ColorSpace << /CS0 20 0 R >> >>"],
            &[(20, CUT), (21, function)],
        );
        let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
        assert_ne!(space, Object::Ref(ObjId::new(20, 0)), "{function}");
        assert_eq!(warnings, ["draw.ink_existing"], "{function}");
    }
    // The defaults /C0 and /C1 (Table 40) — a spot colourant with C1 [1] has no same one, but the
    // parse is intact too.
    let mut doc = existing(
        &[
            "<< /ColorSpace << /CS0 [/Separation /CutContour /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0.0000001] /N 1 >>] >> >>",
        ],
        &[],
    );
    // A direct array of the same alternate colour space to within 10⁻⁶ — its own, no warning.
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert!(space.as_ref_id().is_some());
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn existing_direct_pages_read_each() {
    // A finding of the review of brief S1-31: two direct pages from `/Kids` have one holder of the
    // `/Resources` dictionary — the `/Pages` node 2 0; the dictionaries differ, the colourants of
    // the second page are in the check too: `CutContour` with the same definition takes its space
    // 22 0.
    let root = "<< /Type /Pages /Count 2 /MediaBox [0 0 200 100] /Kids [\
                << /Type /Page /Resources << /ColorSpace << /CS0 20 0 R >> >> >> \
                << /Type /Page /Resources << /ColorSpace << /CS0 22 0 R >> >> >>] >>";
    let objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, CATALOG),
        (2, 0, root.as_bytes()),
        (20, 0, b"[/Separation /SpotA /DeviceCMYK 21 0 R]"),
        (21, 0, MAGENTA_FN.as_bytes()),
        (22, 0, CUT.as_bytes()),
    ];
    let mut doc = Document::open(Bytes::from(flat("1.7", &objects)), &Limits::default()).unwrap();
    assert_eq!(doc.page_count(), 2);
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert_eq!(space, Object::Ref(ObjId::new(22, 0)));
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// `realize` of the colourant `CutContour` (the alternate is magenta CMYK) into the document
/// `objects` with the limits `limits`: warnings — code and text.
fn realize_cut(objects: &[(u32, u16, &[u8])], limits: &Limits) -> Vec<(&'static str, String)> {
    let mut doc = Document::open(Bytes::from(flat("1.7", objects)), limits).unwrap();
    let mut draw = draw();
    let id = draw.ink(cut([0.0, 1.0, 0.0, 0.0])).unwrap();
    let mut canvas = draw.canvas();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Ink(id, 1.0))
        .unwrap();
    let drawing = canvas.finish();
    let committed = draw.realize(&mut doc, drawing).unwrap();
    committed
        .warnings
        .iter()
        .map(|w| (w.code, w.text.clone()))
        .collect()
}

#[test]
fn existing_inherited_direct_read_once_without_cache() {
    // Re-review of the edits of part 2, item 1: a direct `[/Separation /CutContour …]` with a type
    // 4 function in the inherited direct `/Resources` of a node — one definition, with any file
    // cache (`cache_items: 0` — no cache). Exactly one `draw.ink_existing` ('other'), without a
    // false 'several different definitions'.
    let objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, CATALOG),
        (
            2,
            0,
            b"<< /Type /Pages /Count 2 /Kids [100 0 R 101 0 R] /MediaBox [0 0 200 100] \
              /Resources << /ColorSpace << /CS0 [/Separation /CutContour /DeviceCMYK 30 0 R] >> >> >>",
        ),
        (
            30,
            0,
            b"<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Length 22 >>\n\
              stream\n{0 exch 0 exch 0 exch}\nendstream",
        ),
        (100, 0, b"<< /Type /Page /Parent 2 0 R >>"),
        (101, 0, b"<< /Type /Page /Parent 2 0 R >>"),
    ];
    for cache_items in [Limits::default().cache_items, 0] {
        let limits = Limits {
            cache_items,
            ..Limits::default()
        };
        let warnings = realize_cut(&objects, &limits);
        let codes: Vec<&str> = warnings.iter().map(|(code, _)| *code).collect();
        assert_eq!(codes, ["draw.ink_existing"], "{cache_items}: {warnings:?}");
    }
}

#[test]
fn existing_direct_nodes_read_each() {
    // Security review for item 1: two direct intermediate `/Pages` nodes in the `/Kids` of an
    // indirect root, each with its own direct `/Resources` (`SpotA` and `CutContour`), under each a
    // direct page that inherits it. The holder of both dictionaries is one (root 2 0), but it is
    // not the root's top-level `/Resources` — both are read; with any file cache.
    let objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, CATALOG),
        (
            2,
            0,
            b"<< /Type /Pages /Count 2 /MediaBox [0 0 200 100] /Kids [\
              << /Type /Pages /Count 1 /Resources << /ColorSpace << /CS0 4 0 R >> >> \
                 /Kids [<< /Type /Page >>] >> \
              << /Type /Pages /Count 1 /Resources << /ColorSpace << /CS0 6 0 R >> >> \
                 /Kids [<< /Type /Page >>] >>] >>",
        ),
        (4, 0, b"[/Separation /SpotA /DeviceCMYK 5 0 R]"),
        (5, 0, MAGENTA_FN.as_bytes()),
        (6, 0, b"[/Separation /CutContour /DeviceCMYK 5 0 R]"),
    ];
    for cache_items in [Limits::default().cache_items, 0] {
        let limits = Limits {
            cache_items,
            ..Limits::default()
        };
        for (name, id) in [("SpotA", 4), ("CutContour", 6)] {
            let mut doc = Document::open(Bytes::from(flat("1.7", &objects)), &limits).unwrap();
            assert_eq!(doc.page_count(), 2);
            let ink = spot(name, Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]));
            let (space, warnings) = realize(&mut doc, ink);
            assert!(warnings.is_empty(), "{cache_items} {name}: {warnings:?}");
            assert_eq!(
                space,
                Object::Ref(ObjId::new(id, 0)),
                "{cache_items} {name}"
            );
        }
    }
}

#[test]
fn existing_direct_pages_reads_capped() {
    // Node 3 with a direct page stands in the root's `/Kids` five times: its own direct
    // `/Resources` (two spaces) is read at each repeat — counted against the `entries` ceiling of
    // the document (here 8; xref — 7 entries): the fifth read (10 > 8) — `draw.ink_scan`, the
    // colourants of the first read are in the check (`CutContour` takes 6 0).
    let objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, CATALOG),
        (
            2,
            0,
            b"<< /Type /Pages /Count 5 /Kids [3 0 R 3 0 R 3 0 R 3 0 R 3 0 R] \
              /MediaBox [0 0 200 100] >>",
        ),
        (
            3,
            0,
            b"<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [<< /Type /Page /Parent 3 0 R \
              /Resources << /ColorSpace << /CS0 6 0 R /CS1 4 0 R >> >> >>] >>",
        ),
        (4, 0, b"[/Separation /SpotA /DeviceCMYK 5 0 R]"),
        (5, 0, MAGENTA_FN.as_bytes()),
        (6, 0, b"[/Separation /CutContour /DeviceCMYK 5 0 R]"),
    ];
    let limits = Limits {
        entries: 8,
        ..Limits::default()
    };
    let mut doc = Document::open(Bytes::from(flat("1.7", &objects)), &limits).unwrap();
    assert_eq!(doc.page_count(), 5);
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert_eq!(space, Object::Ref(ObjId::new(6, 0)));
    assert_eq!(warnings, ["draw.ink_scan"]);
}

#[test]
fn existing_broken_page_skipped() {
    let mut doc = existing(
        &[
            "<< /ColorSpace 7 >>",
            "<< /ColorSpace << /X 99 0 R >> >>",
            "<< /ColorSpace << /CS0 20 0 R >> >>",
        ],
        &[(20, CUT), (21, MAGENTA_FN)],
    );
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert_eq!(space, Object::Ref(ObjId::new(20, 0)));
    // `/X 99 0 R` refers to a missing object: the item is skipped, page 2 is not broken (ISO
    // 32000-2 §7.3.10; S1-95 P2, B3).
    assert_eq!(warnings, ["draw.ink_scan"]);
}

#[test]
fn existing_conflicting_definitions_first_wins() {
    let mut doc = existing(
        &[
            "<< /ColorSpace << /CS0 20 0 R >> >>",
            "<< /ColorSpace << /CS0 25 0 R >> >>",
        ],
        &[
            (20, CUT),
            (21, MAGENTA_FN),
            (25, "[/Separation /CutContour /DeviceCMYK 26 0 R]"),
            (
                26,
                "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>",
            ),
        ],
    );
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert_eq!(space, Object::Ref(ObjId::new(20, 0)));
    assert_eq!(warnings, ["draw.ink_existing"]);
}

#[test]
fn existing_process_ink_reused() {
    let mut doc = existing(
        &["<< /ColorSpace << /C 20 0 R >> >>"],
        &[
            (20, "[/Separation /Cyan /DeviceCMYK 21 0 R]"),
            (
                21,
                "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>",
            ),
        ],
    );
    let (space, warnings) = realize(&mut doc, Ink::Process(Process::Cyan));
    assert_eq!(space, Object::Ref(ObjId::new(20, 0)));
    assert!(warnings.is_empty());
}

#[test]
fn realize_names_refs_and_version() {
    let mut doc = existing(&["<< >>"], &[]);
    assert_eq!(doc.version().minor, 7);
    let mut doc4 = {
        let bytes = flat(
            "1.2",
            &[
                (1, 0, CATALOG),
                (
                    2,
                    0,
                    b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 10 10] >>",
                ),
                (3, 0, b"<< /Type /Page /Parent 2 0 R /Resources << >> >>"),
            ],
        );
        Document::open(Bytes::from(bytes), &Limits::default()).unwrap()
    };
    for doc in [&mut doc, &mut doc4] {
        let mut draw = draw();
        let a = draw.ink(spot("A", Alternate::Gray(0.5))).unwrap();
        let b = draw.ink(Ink::All).unwrap();
        let mut canvas = draw.canvas();
        for paint in [Paint::Ink(b, 1.0), Paint::Ink(a, 1.0), Paint::Ink(b, 0.5)] {
            canvas.fill(&square(), FillRule::NonZero, &paint).unwrap();
        }
        let drawing = canvas.finish();
        let content = drawing.content().to_vec();
        let realized = draw.realize(doc, drawing).unwrap().value;
        assert_eq!(realized.content, content);
        let keys: Vec<&[u8]> = realized
            .resources
            .iter()
            .map(|(k, _)| k.as_bytes())
            .collect();
        assert_eq!(keys, [&b"ColorSpace"[..]]);
        let spaces = realized
            .resources
            .get(b"ColorSpace")
            .and_then(Object::as_dict)
            .unwrap();
        let names: Vec<&[u8]> = spaces.iter().map(|(k, _)| k.as_bytes()).collect();
        assert_eq!(names, [&b"Cs1"[..], b"Cs2"]);
        for (_, value) in spaces.iter() {
            let id = value.as_ref_id().unwrap();
            assert!(array_head(&object(doc, id), b"Separation"));
        }
        assert!(doc.version().minor >= 3);
    }
    assert_eq!(doc4.version().minor, 3);
}

const PROFILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-color/profiles/");

fn profile(name: &str) -> std::sync::Arc<[u8]> {
    std::sync::Arc::from(std::fs::read(format!("{PROFILES}{name}")).unwrap())
}

#[test]
fn icc_alternate_by_profile_space() {
    // Diff review of part 2, item 3 (R8, R15): the ICC alternate colour space is `[/ICCBased s]` of
    // the registry's profile (the same object as in `Paint::Icc`), `C0` is the paper white of the
    // profile space, `C1` — the values; the number of values is the number of the profile's
    // channels.
    for (file, values, c0) in [
        ("sGrey-v4.icc", vec![0.3], vec![1.0]),
        ("sRGB.icc", vec![0.1, 0.2, 0.3], vec![1.0; 3]),
        (
            "ISOcoated_v2_bas.ICC",
            vec![0.8, 0.1, 0.0, 0.0],
            vec![0.0; 4],
        ),
    ] {
        let mut doc = new_doc();
        let mut draw = draw();
        let icc = draw.icc(profile(file)).unwrap();
        let ink = draw
            .ink(spot("Голубая", Alternate::Icc(icc, values.clone())))
            .unwrap();
        let mut paint = vec![0.5; values.len()];
        paint[0] = 0.25;
        let page_id = paint_page(
            &mut draw,
            &mut doc,
            &[Paint::Ink(ink, 1.0), Paint::Icc(icc, paint)],
        );
        let (_, back) = reopen(&doc);
        let page_dict = dict(&back, page_id);
        let resources = page_dict
            .get(b"Resources")
            .and_then(Object::as_dict)
            .unwrap();
        let spaces = resources
            .get(b"ColorSpace")
            .and_then(Object::as_dict)
            .unwrap();
        let separation = object(&back, reference(spaces, b"Cs1"));
        let Object::Array(items) = &separation else {
            panic!("{file}: not an array");
        };
        assert_eq!(items[0].as_name(), Some(&b"Separation"[..]), "{file}");
        let alt = items[2].as_ref_id().unwrap();
        assert_eq!(
            alt,
            reference(spaces, b"Cs2"),
            "{file}: one ICCBased object"
        );
        assert!(array_head(&object(&back, alt), b"ICCBased"), "{file}");
        let function = object(&back, items[3].as_ref_id().unwrap());
        let f = function.as_dict().unwrap();
        let numbers = |key: &[u8]| -> Vec<f64> {
            match f.get(key).unwrap() {
                Object::Array(items) => items
                    .iter()
                    .map(|o| match o {
                        Object::Int(value) => *value as f64,
                        Object::Real(real) => real.value(),
                        other => panic!("{other:?}"),
                    })
                    .collect(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(numbers(b"C0"), c0, "{file}");
        assert_eq!(numbers(b"C1"), values, "{file}");
    }
    // A number of values not matching the channels — `draw.icc_channels`; a profile of another
    // registry — `draw.wrong_draw`.
    let mut draw = draw();
    let cmyk = draw.icc(profile("ISOcoated_v2_bas.ICC")).unwrap();
    let error = draw
        .ink(spot("Голубая", Alternate::Icc(cmyk, vec![0.5])))
        .unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Usage, "draw.icc_channels")
    );
    let mut other = common::draw();
    let error = other
        .ink(spot("Голубая", Alternate::Icc(cmyk, vec![0.5; 4])))
        .unwrap_err();
    assert_eq!(error.code, "draw.wrong_draw");
}

/// A document with the colourant 'Seraya' (in Cyrillic) on the alternate colour space `[/ICCBased
/// 22 0 R]` from the bytes `profile`.
fn existing_icc_ink(profile: &[u8]) -> Document {
    let head = format!("<< /N 1 /Length {} >>\nstream\n", profile.len());
    let mut stream = head.into_bytes();
    stream.extend_from_slice(profile);
    stream.extend_from_slice(b"\nendstream");
    let root = b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>".to_vec();
    let page =
        b"<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /CS0 20 0 R >> >> >>".to_vec();
    let objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, CATALOG),
        (2, 0, &root),
        (3, 0, &page),
        (20, 0, b"[/Separation /Grey [/ICCBased 22 0 R] 21 0 R]"),
        (
            21,
            0,
            b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1 >>",
        ),
        (22, 0, &stream),
    ];
    Document::open(Bytes::from(flat("1.7", &objects)), &Limits::default()).unwrap()
}

#[test]
fn existing_icc_alternate_compared_by_profile_bytes() {
    // A colourant of an existing document with an ICCBased alternate colour space — the same if the
    // profile bytes and the function are the same (R8); another profile — its own space and
    // `draw.ink_existing`.
    let grey = profile("sGrey-v4.icc");
    let mut changed = grey.to_vec();
    let last = changed.len() - 1;
    changed[last] ^= 0xFF;
    for (label, bytes, reused) in [
        ("the same", grey.to_vec(), true),
        ("другой", changed, false),
    ] {
        let mut doc = existing_icc_ink(&bytes);
        let mut draw = draw();
        let icc = draw.icc(grey.clone()).unwrap();
        let ink = draw
            .ink(spot("Grey", Alternate::Icc(icc, vec![0.3])))
            .unwrap();
        let mut canvas = draw.canvas();
        canvas
            .fill(&square(), FillRule::NonZero, &Paint::Ink(ink, 1.0))
            .unwrap();
        let drawing = canvas.finish();
        let committed = draw.realize(&mut doc, drawing).unwrap();
        let spaces = committed
            .value
            .resources
            .get(b"ColorSpace")
            .and_then(Object::as_dict)
            .unwrap();
        let space = spaces.get(b"Cs1").unwrap().as_ref_id().unwrap();
        let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
        if reused {
            assert_eq!(space, ObjId::new(20, 0), "{label}");
            assert!(codes.is_empty(), "{label}: {codes:?}");
        } else {
            assert_ne!(space, ObjId::new(20, 0), "{label}");
            assert_eq!(codes, ["draw.ink_existing"], "{label}");
        }
    }
}

/// A document: a page with `count` colourants `/S0000…` on an ICCBased alternate colour space; the
/// profile stream of colourant i is `stream(i)` (the object number and the body bytes, repeats —
/// one object).
fn many_icc_inks(
    count: usize,
    stream: impl Fn(usize) -> (u32, Vec<u8>),
    limits: &Limits,
) -> Document {
    let mut bodies: Vec<(u32, Vec<u8>)> = vec![
        (1, CATALOG.to_vec()),
        (
            2,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>".to_vec(),
        ),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace 4 0 R >> >>".to_vec(),
        ),
        (
            5,
            b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1 >>".to_vec(),
        ),
    ];
    let mut spaces = String::from("<<");
    let mut streams = std::collections::BTreeMap::new();
    for i in 0..count {
        let number = 10 + i as u32;
        let (stream_number, body) = stream(i);
        streams.entry(stream_number).or_insert(body);
        spaces.push_str(&format!(" /C{i} {number} 0 R"));
        bodies.push((
            number,
            format!("[/Separation /S{i:04} [/ICCBased {stream_number} 0 R] 5 0 R]").into_bytes(),
        ));
    }
    spaces.push_str(" >>");
    bodies.push((4, spaces.into_bytes()));
    bodies.extend(streams);
    bodies.sort_by_key(|(number, _)| *number);
    let objects: Vec<(u32, u16, &[u8])> = bodies
        .iter()
        .map(|(number, body)| (*number, 0, body.as_slice()))
        .collect();
    Document::open(Bytes::from(flat("1.7", &objects)), limits).unwrap()
}

/// The body of an ICC stream: `/N 1`, data as is or Flate.
fn icc_stream(data: &[u8], flate: bool) -> Vec<u8> {
    let data = if flate {
        use std::io::Write;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    } else {
        data.to_vec()
    };
    let filter = if flate { " /Filter /FlateDecode" } else { "" };
    let mut out = format!("<< /N 1{filter} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// The registry colourant `S{last}` on the sGrey profile and `realize`: its space and warnings.
fn realize_icc_ink(doc: &mut Document, last: usize) -> (ObjId, Vec<&'static str>) {
    let mut draw = draw();
    let icc = draw.icc(profile("sGrey-v4.icc")).unwrap();
    let ink = draw
        .ink(spot(&format!("S{last:04}"), Alternate::Icc(icc, vec![0.3])))
        .unwrap();
    let mut canvas = draw.canvas();
    canvas
        .fill(&square(), FillRule::NonZero, &Paint::Ink(ink, 1.0))
        .unwrap();
    let drawing = canvas.finish();
    let committed = draw.realize(doc, drawing).unwrap();
    let spaces = committed
        .value
        .resources
        .get(b"ColorSpace")
        .and_then(Object::as_dict)
        .unwrap();
    let space = spaces.get(b"Cs1").unwrap().as_ref_id().unwrap();
    (space, committed.warnings.iter().map(|w| w.code).collect())
}

#[test]
fn existing_icc_profile_read_once_per_stream() {
    // Security review of part 2: 10,000 colourants on one ICC stream — the stream is decompressed
    // once per check; otherwise 10,000 × the profile would exhaust the shared counter (the
    // document's `file_bytes`, here 2 MiB) and the last colourant would become 'other'.
    let grey = profile("sGrey-v4.icc");
    let count = 10_000;
    assert!(count * grey.len() > 2 << 20);
    let limits = Limits {
        file_bytes: 2 << 20,
        ..Limits::default()
    };
    // A Flate stream: decompression counts against the shared counter (a stream without a filter is
    // a copy of file bytes, their sum over different streams is not more than the file).
    let mut doc = many_icc_inks(count, |_| (6, icc_stream(&grey, true)), &limits);
    let started = std::time::Instant::now();
    let (space, codes) = realize_icc_ink(&mut doc, count - 1);
    assert!(codes.is_empty(), "{codes:?}");
    assert_eq!(space, ObjId::new(10 + count as u32 - 1, 0));
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn existing_icc_profiles_share_one_budget() {
    // 1,000 different streams of 64 KiB of zeros (Flate) — the decompression of all counts against
    // one counter per check (the document's `file_bytes`, 2 MiB): exhausted — one `draw.ink_scan`,
    // the unchecked colourant is 'other' (`draw.ink_existing`).
    let zeros = vec![0u8; 64 << 10];
    let count = 1_000;
    let limits = Limits {
        file_bytes: 2 << 20,
        ..Limits::default()
    };
    let mut doc = many_icc_inks(
        count,
        |i| (20_000 + i as u32, icc_stream(&zeros, true)),
        &limits,
    );
    let (space, codes) = realize_icc_ink(&mut doc, count - 1);
    assert_ne!(space, ObjId::new(10 + count as u32 - 1, 0));
    assert_eq!(codes, ["draw.ink_scan", "draw.ink_existing"]);
}

#[test]
fn existing_icc_failed_decode_charged() {
    // Re-review of the edits of part 2, item 2: 40 different streams of 16 MiB + 1 of zeros — each
    // hits `icc_bytes` (16 MiB). A failed decompression takes the whole stream budget off the
    // counter (`file_bytes` 32 MiB): after two streams the counter is empty, the remaining profiles
    // do not get enough of it — `draw.ink_scan`, the colourant is 'other'.
    let body = icc_stream(&vec![0u8; (16 << 20) + 1], true);
    let count = 40;
    let limits = Limits {
        file_bytes: 32 << 20,
        ..Limits::default()
    };
    let mut doc = many_icc_inks(count, |i| (20_000 + i as u32, body.clone()), &limits);
    let (space, codes) = realize_icc_ink(&mut doc, count - 1);
    assert_ne!(space, ObjId::new(10 + count as u32 - 1, 0));
    assert_eq!(codes, ["draw.ink_scan", "draw.ink_existing"]);
}

#[test]
fn existing_unreadable_icc_is_not_exhaustion() {
    // Minor item 7: an unreadable stream (Flate with broken data) with the rest of the counter
    // below `icc_bytes` — the colourant is 'other', but the counter is not 'exhausted':
    // `draw.ink_scan` only from the limit. The first stream is 16 MiB + 1 of zeros: with
    // `file_bytes` 24 MiB its failure takes off 16 MiB, the rest is 8 MiB < `icc_bytes`; the second
    // stream is broken.
    let big = icc_stream(&vec![0u8; (16 << 20) + 1], true);
    let broken = b"<< /N 1 /Filter /FlateDecode /Length 4 >>\nstream\nxxxx\nendstream".to_vec();
    let limits = Limits {
        file_bytes: 24 << 20,
        ..Limits::default()
    };
    let mut doc = many_icc_inks(
        2,
        |i| {
            if i == 0 {
                (20_000, big.clone())
            } else {
                (20_001, broken.clone())
            }
        },
        &limits,
    );
    let (_, codes) = realize_icc_ink(&mut doc, 1);
    assert_eq!(codes, ["draw.ink_existing"]);
}

#[test]
fn existing_shared_alternate_and_function_read_once() {
    // Re-review of the edits of part 2, item 5: 2,000 spaces refer to one alternate colour space —
    // an array of 999,000 elements — and one function with `/C1` of 999,000 numbers (10⁶ is already
    // the `value_items` limit of the parse). The alternate colour space and the function by
    // reference are parsed once (by object number), not for each space: the check fits in seconds,
    // in debug too.
    let count = 2_000;
    let big = format!("[{}]", "0 ".repeat(999_000));
    let function = format!(
        "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [{}] /N 1 >>",
        "1 ".repeat(999_000)
    );
    let mut spaces = String::from("<< /CSX 22 0 R");
    for i in 0..count {
        spaces.push_str(&format!(" /CS{i} [/Separation /S{i} 10 0 R 11 0 R]"));
    }
    spaces.push_str(" >>");
    let page = format!("<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace {spaces} >> >>");
    let objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, CATALOG),
        (
            2,
            0,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>",
        ),
        (3, 0, page.as_bytes()),
        (10, 0, big.as_bytes()),
        (11, 0, function.as_bytes()),
        (21, 0, MAGENTA_FN.as_bytes()),
        (22, 0, CUT.as_bytes()),
    ];
    let mut doc = Document::open(Bytes::from(flat("1.7", &objects)), &Limits::default()).unwrap();
    let started = std::time::Instant::now();
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    let elapsed = started.elapsed();
    eprintln!("2 000 references to objects in 999 000: {elapsed:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(space, Object::Ref(ObjId::new(22, 0)));
    assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
}

/// A document with shared objects by reference (the question to item 5 of the re-review): `pages`
/// indirect pages, each with its own `/Resources << /ColorSpace 7 0 R >>`. The shared subdictionary
/// 7 0 holds `CutContour` (22 0) and `spaces` spaces of five kinds each: DeviceN by reference (9
/// 0), direct DeviceN with attributes by reference (12 0), with `/Colorants` by reference (13 0),
/// with a member of `/Colorants` by reference (14 0) and direct Separation with a Lab dictionary by
/// reference (15 0). 9 0, 12 0 and 13 0 have `members` members of `/Colorants` each; 14 0 and 15 0
/// carry 999,000 elements each (the `value_items` limit is 10⁶).
fn shared_objects(pages: u32, spaces: usize, members: usize) -> Vec<u8> {
    let mut colorants = String::from("<<");
    for j in 0..members {
        colorants.push_str(&format!(" /M{j} [/Separation /M{j} /DeviceCMYK 5 0 R]"));
    }
    colorants.push_str(" >>");
    let devicen = |attributes: &str| format!("[/DeviceN [/X] /DeviceCMYK 5 0 R {attributes}]");
    let mut category = String::from("<< /CS 22 0 R");
    for i in 0..spaces {
        category.push_str(&format!(" /A{i} 9 0 R"));
        category.push_str(&format!(" /B{i} {}", devicen("12 0 R")));
        category.push_str(&format!(" /C{i} {}", devicen("<< /Colorants 13 0 R >>")));
        category.push_str(&format!(
            " /D{i} {}",
            devicen("<< /Colorants << /M 14 0 R >> >>")
        ));
        category.push_str(&format!(" /E{i} [/Separation /E [/Lab 15 0 R] 16 0 R]"));
    }
    category.push_str(" >>");
    let zeros = "0 ".repeat(999_000);
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 100 + i)).collect();
    let root = format!(
        "<< /Type /Pages /Count {pages} /MediaBox [0 0 200 100] /Kids [{}] >>",
        kids.join(" ")
    );
    let bodies: Vec<(u32, String)> = vec![
        (2, root),
        (5, MAGENTA_FN.into()),
        (7, category),
        (9, devicen(&format!("<< /Colorants {colorants} >>"))),
        (12, format!("<< /Colorants {colorants} >>")),
        (13, colorants.clone()),
        (14, format!("[/Separation /M /DeviceCMYK 5 0 R {zeros}]")),
        (
            15,
            format!("<< /WhitePoint [0.9505 1 1.089] /Junk [{zeros}] >>"),
        ),
        (
            16,
            "<< /FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 70] /N 1 >>".into(),
        ),
        (21, MAGENTA_FN.into()),
        (22, CUT.into()),
    ];
    let page = b"<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace 7 0 R >> >>";
    let mut objects: Vec<(u32, u16, &[u8])> = vec![(1, 0, CATALOG)];
    objects.extend(bodies.iter().map(|(n, body)| (*n, 0, body.as_bytes())));
    objects.extend((0..pages).map(|i| (100 + i, 0, &page[..])));
    flat("1.7", &objects)
}

#[test]
fn existing_shared_objects_read_once() {
    // The question to item 5 of the re-review (the coordinator's decision): an object by reference
    // is parsed once per check — the shared `/ColorSpace`, a space, the DeviceN attributes,
    // `/Colorants`, a member of `/Colorants` and a Lab dictionary. Without remembering — 10⁴ pages
    // × 2.5 · 10⁴ spaces of the shared subdictionary, 5,000 × 5,000 members or 5,000 × 999,000
    // elements; with it the check fits in seconds, in debug too.
    let file = shared_objects(10_000, 5_000, 5_000);
    let size = file.len();
    let mut doc = Document::open(Bytes::from(file), &Limits::default()).unwrap();
    let started = std::time::Instant::now();
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    let elapsed = started.elapsed();
    eprintln!("shared objects by reference, file {size} bytes: {elapsed:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(space, Object::Ref(ObjId::new(22, 0)));
    assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
}

#[test]
fn existing_broken_shared_space_read_once() {
    // A parse error of an object by reference is remembered the same way: 2,000 pages, each with
    // its own `/ColorSpace << /X 9 0 R >>`; 9 0 is a DeviceN, `/Colorants` has 20,000 members, the
    // last is not an array. 9 0 is parsed once, not on each page; the pages are skipped with
    // `draw.ink_scan`, `CutContour` of the last page is taken.
    let (pages, members) = (2_000u32, 20_000usize);
    let mut colorants = String::from("<<");
    for j in 0..members {
        colorants.push_str(&format!(" /M{j} [/Separation /M{j} /DeviceCMYK 5 0 R]"));
    }
    colorants.push_str(" /Bad 7 >>");
    let devicen = format!("[/DeviceN [/X] /DeviceCMYK 5 0 R << /Colorants {colorants} >>]");
    let kids: Vec<String> = (0..=pages).map(|i| format!("{} 0 R", 100 + i)).collect();
    let root = format!(
        "<< /Type /Pages /Count {} /MediaBox [0 0 200 100] /Kids [{}] >>",
        pages + 1,
        kids.join(" ")
    );
    let page = b"<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /X 9 0 R >> >> >>";
    let last = b"<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /CS0 22 0 R >> >> >>";
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, CATALOG),
        (2, 0, root.as_bytes()),
        (5, 0, MAGENTA_FN.as_bytes()),
        (9, 0, devicen.as_bytes()),
        (21, 0, MAGENTA_FN.as_bytes()),
        (22, 0, CUT.as_bytes()),
    ];
    objects.extend((0..pages).map(|i| (100 + i, 0, &page[..])));
    objects.push((100 + pages, 0, &last[..]));
    let mut doc = Document::open(Bytes::from(flat("1.7", &objects)), &Limits::default()).unwrap();
    let started = std::time::Instant::now();
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    let elapsed = started.elapsed();
    eprintln!("broken shared space on {pages} pages: {elapsed:?}");
    assert_eq!(space, Object::Ref(ObjId::new(22, 0)));
    assert_eq!(warnings, vec!["draw.ink_scan"; pages as usize]);
    assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
}
