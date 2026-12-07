//! Краски, функции оттенка, наборы и краски существующего документа (бриф S1-27, Р8,
//! Р9; A4).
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

/// Страница с заливками `paints`; номер объекта страницы.
fn paint_page(draw: &mut Draw, doc: &mut Document, paints: &[Paint]) -> ObjId {
    let mut canvas = draw.canvas();
    for paint in paints {
        canvas.fill(&square(), FillRule::NonZero, paint).unwrap();
    }
    let drawing = canvas.finish();
    draw.page(doc, &page(), drawing).unwrap().value
}

/// Пространство `/Cs1` страницы.
fn first_space(doc: &Document, page: ObjId) -> ObjId {
    let page = dict(doc, page);
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("нет /Resources");
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("нет /ColorSpace");
    };
    reference(spaces, b"Cs1")
}

/// Функция из документа: разбор и вычисление `ifpdf-color` по стандарту, без поправок gs.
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
    /// Краска, альтернатива, `C0`, `C1`.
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
            panic!("{name}: не массив");
        };
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].as_name(), Some(&b"Separation"[..]));
        assert_eq!(items[1].as_name(), Some(name.as_bytes()));
        if alternate == b"Lab" {
            let lab = object(&back, items[2].as_ref_id().unwrap());
            let Object::Array(lab) = lab else {
                panic!("Lab не массив");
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

/// k = 1 − ∏ᵢ (1 − tᵢ·cᵢₖ) (Р9).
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

/// Набор из `members` в документе; функция набора и CMYK членов.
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
        panic!("не массив")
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
            "тоны {tints:?}, k {k}: {} против {}",
            got[k],
            want[k]
        );
    }
}

/// Все точки сетки 0, 0,25, …, 1 для n членов.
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
        // Только процессные — тождество.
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
                // Слова exch есть; экспоненты в числах — нет.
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
    // 1 000 точек: свой генератор с фиксированным зерном (LCG, Numerical Recipes).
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

// --- Краски существующего документа (Р8) -------------------------------------------

const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";

/// Документ из тел: каталог 1, корень 2 со страницами `pages` (номера с 3).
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

/// `realize` с заливкой краской `ink`: ресурс `/Cs1` и предупреждения.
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
    // Прямой массив в /Colorants: ссылаться не на что — своё, без предупреждения.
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
        // Тип 0 (поток) — другая.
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
    // Умолчания /C0 и /C1 (табл. 40) — у плашки с C1 [1] той же нет, но и разбор цел.
    let mut doc = existing(
        &[
            "<< /ColorSpace << /CS0 [/Separation /CutContour /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0.0000001] /N 1 >>] >> >>",
        ],
        &[],
    );
    // Прямой массив той же альтернативы с точностью 10⁻⁶ — своё, без предупреждения.
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    assert!(space.as_ref_id().is_some());
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn existing_direct_pages_read_each() {
    // Находка ревью брифа S1-31: у двух прямых страниц из `/Kids` держатель словаря
    // `/Resources` один — узел `/Pages` 2 0; словари разные, краски второй страницы
    // тоже в сверке: `CutContour` с тем же определением берёт её пространство 22 0.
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

/// `realize` краски `CutContour` (альтернатива — пурпурная CMYK) в документ `objects`
/// с пределами `limits`: предупреждения — код и текст.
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
    // Повторное ревью правок посадки 2, п. 1: прямой `[/Separation /CutContour …]` с
    // функцией типа 4 в унаследованном прямом `/Resources` узла — одно определение,
    // при любом кеше файла (`cache_items: 0` — без кеша). Ровно одно
    // `draw.ink_existing` («другая»), без ложного «несколько разных определений».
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
    // Ревью безопасности к п. 1: два прямых промежуточных узла `/Pages` в `/Kids`
    // косвенного корня, у каждого свой прямой `/Resources` (`SpotA` и `CutContour`),
    // под каждым — прямая страница, она его наследует. Держатель у обоих словарей один
    // (корень 2 0), но это не `/Resources` верхнего уровня корня — оба читаются; при
    // любом кеше файла.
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
    // Узел 3 с прямой страницей стоит в `/Kids` корня пять раз: её собственный прямой
    // `/Resources` (два пространства) читается на каждом повторе — в счёт потолка
    // `entries` документа (здесь 8; xref — 7 записей): пятое чтение (10 > 8) —
    // `draw.ink_scan`, краски первого чтения в сверке (`CutContour` берёт 6 0).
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
    assert_eq!(warnings, ["draw.ink_scan", "draw.ink_scan"]);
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
    // Ревью диффа посадки 2, п. 3 (Р8, Р15): альтернатива ICC — `[/ICCBased s]` профиля
    // реестра (тот же объект, что у `Paint::Icc`), `C0` — белая бумага пространства
    // профиля, `C1` — значения; число значений — число каналов профиля.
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
            panic!("{file}: не массив");
        };
        assert_eq!(items[0].as_name(), Some(&b"Separation"[..]), "{file}");
        let alt = items[2].as_ref_id().unwrap();
        assert_eq!(
            alt,
            reference(spaces, b"Cs2"),
            "{file}: один объект ICCBased"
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
    // Число значений не по каналам — `draw.icc_channels`; профиль чужого реестра —
    // `draw.wrong_draw`.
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

/// Документ с краской «Серая» на альтернативе `[/ICCBased 22 0 R]` из байтов `profile`.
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
    // Краска существующего документа с альтернативой ICCBased — та же, если байты профиля
    // и функция те же (Р8); другой профиль — своё пространство и `draw.ink_existing`.
    let grey = profile("sGrey-v4.icc");
    let mut changed = grey.to_vec();
    let last = changed.len() - 1;
    changed[last] ^= 0xFF;
    for (label, bytes, reused) in [("тот же", grey.to_vec(), true), ("другой", changed, false)]
    {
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

/// Документ: страница с `count` красками `/S0000…` на альтернативе ICCBased; поток
/// профиля краски i — `stream(i)` (номер объекта и байты тела, повторы — один объект).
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

/// Тело потока ICC: `/N 1`, данные как есть или Flate.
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

/// Краска `S{last}` реестра на профиле sGrey и `realize`: её пространство и предупреждения.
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
    // Ревью безопасности посадки 2: 10 000 красок на одном потоке ICC — поток
    // распаковывается один раз за сверку; иначе 10 000 × профиль исчерпали бы общий
    // счётчик (`file_bytes` документа, здесь 2 МиБ) и последняя краска стала бы «другой».
    let grey = profile("sGrey-v4.icc");
    let count = 10_000;
    assert!(count * grey.len() > 2 << 20);
    let limits = Limits {
        file_bytes: 2 << 20,
        ..Limits::default()
    };
    // Поток Flate: распаковка идёт в счёт общего счётчика (поток без фильтра — копия
    // байтов файла, их сумма по разным потокам не больше файла).
    let mut doc = many_icc_inks(count, |_| (6, icc_stream(&grey, true)), &limits);
    let started = std::time::Instant::now();
    let (space, codes) = realize_icc_ink(&mut doc, count - 1);
    assert!(codes.is_empty(), "{codes:?}");
    assert_eq!(space, ObjId::new(10 + count as u32 - 1, 0));
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn existing_icc_profiles_share_one_budget() {
    // 1 000 разных потоков по 64 КиБ нулей (Flate) — распаковка всех в счёт одного
    // счётчика на сверку (`file_bytes` документа, 2 МиБ): исчерпан — одно
    // `draw.ink_scan`, несверенная краска — «другая» (`draw.ink_existing`).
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
    // Повторное ревью правок посадки 2, п. 2: 40 разных потоков по 16 МиБ + 1 нулей —
    // каждый упирается в `icc_bytes` (16 МиБ). Неудачная распаковка списывает весь
    // бюджет потока со счётчика (`file_bytes` 32 МиБ): после двух потоков счётчик пуст,
    // остальным профилям его не хватает — `draw.ink_scan`, краска «другая».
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
    // Мелочь 7: нечитаемый поток (Flate с битыми данными) при остатке счётчика меньше
    // `icc_bytes` — краска «другая», но счётчик не «исчерпан»: `draw.ink_scan` только
    // от предела. Первый поток — 16 МиБ + 1 нулей: при `file_bytes` 24 МиБ его неудача
    // списывает 16 МиБ, остаток 8 МиБ < `icc_bytes`; второй поток битый.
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
    // Повторное ревью правок посадки 2, п. 5: 2 000 пространств ссылаются на одну
    // альтернативу — массив в 999 000 элементов — и одну функцию с `/C1` в 999 000
    // чисел (10⁶ — уже предел `value_items` разбора).
    // Альтернатива и функция по ссылке разбираются один раз (по номеру объекта), а не
    // на каждое пространство: сверка укладывается в секунды и в debug.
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
    eprintln!("2 000 ссылок на объекты в 999 000: {elapsed:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(space, Object::Ref(ObjId::new(22, 0)));
    assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
}

/// Документ с общими объектами по ссылке (вопрос к п. 5 повторного ревью): `pages`
/// косвенных страниц, у каждой свой `/Resources << /ColorSpace 7 0 R >>`. В общем
/// подсловаре 7 0 — `CutContour` (22 0) и по `spaces` пространств пяти видов:
/// DeviceN по ссылке (9 0), прямые DeviceN с атрибутами по ссылке (12 0), с
/// `/Colorants` по ссылке (13 0), с членом `/Colorants` по ссылке (14 0) и прямые
/// Separation со словарём Lab по ссылке (15 0). У 9 0, 12 0 и 13 0 по `members` членов
/// `/Colorants`; 14 0 и 15 0 несут по 999 000 элементов (предел `value_items` — 10⁶).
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
    // Вопрос к п. 5 повторного ревью (решение координатора): объект по ссылке
    // разбирается один раз за сверку — общий `/ColorSpace`, пространство, атрибуты
    // DeviceN, `/Colorants`, член `/Colorants` и словарь Lab. Без запоминания — 10⁴
    // страниц × 2,5 · 10⁴ пространств общего подсловаря, 5 000 × 5 000 членов или
    // 5 000 × 999 000 элементов; с ним сверка укладывается в секунды и в debug.
    let file = shared_objects(10_000, 5_000, 5_000);
    let size = file.len();
    let mut doc = Document::open(Bytes::from(file), &Limits::default()).unwrap();
    let started = std::time::Instant::now();
    let (space, warnings) = realize(&mut doc, cut([0.0, 1.0, 0.0, 0.0]));
    let elapsed = started.elapsed();
    eprintln!("общие объекты по ссылке, файл {size} байт: {elapsed:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(space, Object::Ref(ObjId::new(22, 0)));
    assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
}

#[test]
fn existing_broken_shared_space_read_once() {
    // Ошибка разбора объекта по ссылке запоминается так же: 2 000 страниц, у каждой
    // свой `/ColorSpace << /X 9 0 R >>`; 9 0 — DeviceN, в `/Colorants` 20 000 членов,
    // последний не массив. 9 0 разбирается один раз, а не на каждой странице; страницы
    // пропускаются с `draw.ink_scan`, `CutContour` последней страницы взят.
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
    eprintln!("битое общее пространство на {pages} стр.: {elapsed:?}");
    assert_eq!(space, Object::Ref(ObjId::new(22, 0)));
    assert_eq!(warnings, vec!["draw.ink_scan"; pages as usize]);
    assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
}
