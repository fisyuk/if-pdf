//! Layers (brief S1-27, R11): OCG, `/OCProperties`, content and form XObject markup.
mod common;

use common::{dict, draw, has_name, new_doc, object, page, reference, reopen};
use ifpdf_cos::testing::flat;
use ifpdf_cos::{Dict, Name, ObjId, Object, Version};
use ifpdf_draw::{
    Affine, DrawLimits, ErrorKind, FillRule, FormSpec, Intent, Layer, Paint, Path, Rect,
};
use ifpdf_model::{Bytes, Document, Limits};

fn keys(dict: &Dict) -> Vec<String> {
    dict.iter()
        .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
        .collect()
}

fn refs(object: &Object) -> Vec<u32> {
    match object {
        Object::Array(items) => items
            .iter()
            .map(|item| item.as_ref_id().unwrap().num)
            .collect(),
        other => panic!("not an array: {other:?}"),
    }
}

/// The catalog's `/OCProperties` (direct or by reference).
fn properties(doc: &Document) -> Dict {
    match doc.catalog().get(b"OCProperties").unwrap() {
        Object::Dict(dict) => dict.clone(),
        Object::Ref(id) => dict(doc, *id),
        other => panic!("{other:?}"),
    }
}

fn config(doc: &Document) -> Dict {
    match properties(doc).get(b"D").unwrap() {
        Object::Dict(dict) => dict.clone(),
        Object::Ref(id) => dict(doc, *id),
        other => panic!("{other:?}"),
    }
}

/// The `/AS` entries: event, categories, OCG numbers.
fn applications(doc: &Document) -> Vec<(String, Vec<String>, Vec<u32>)> {
    let Some(Object::Array(items)) = config(doc).get(b"AS").cloned() else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let entry = match item {
                Object::Dict(dict) => dict.clone(),
                Object::Ref(id) => dict(doc, *id),
                other => panic!("{other:?}"),
            };
            let event = String::from_utf8_lossy(entry.get(b"Event").unwrap().as_name().unwrap())
                .into_owned();
            let category = match entry.get(b"Category").unwrap() {
                Object::Array(items) => items
                    .iter()
                    .map(|n| String::from_utf8_lossy(n.as_name().unwrap()).into_owned())
                    .collect(),
                other => panic!("{other:?}"),
            };
            (event, category, refs(entry.get(b"OCGs").unwrap()))
        })
        .collect()
}

fn square(c: &mut ifpdf_draw::Canvas<'_>) -> Result<(), ifpdf_draw::Error> {
    c.fill(
        &Path::from_rect(0.0, 0.0, 10.0, 10.0),
        FillRule::NonZero,
        &Paint::Gray(0.0),
    )
}

#[test]
fn new_document_layers_and_marking() {
    let mut doc = new_doc();
    let mut draw = draw();
    // Layers before the first page (A3).
    let print = draw.layer(&mut doc, &Layer::new("Print")).unwrap();
    assert!(print.warnings.is_empty());
    let cut = Layer {
        print: false,
        ..Layer::new("Cut")
    };
    let cut = draw.layer(&mut doc, &cut).unwrap().value;
    let hidden = Layer {
        view: false,
        intent: Intent::Design,
        ..Layer::new("Скрытый")
    };
    let hidden = draw.layer(&mut doc, &hidden).unwrap().value;
    let locked = Layer {
        view: false,
        print: false,
        export: false,
        locked: true,
        intent: Intent::Both,
        ..Layer::new("Locked")
    };
    let locked = draw.layer(&mut doc, &locked).unwrap().value;
    assert_eq!(doc.page_count(), 0);
    let mut canvas = draw.canvas();
    for layer in [print.value, cut, hidden, locked] {
        canvas.layer(layer, square).unwrap();
    }
    let drawing = canvas.finish();
    let text = String::from_utf8(drawing.content().to_vec()).unwrap();
    assert!(text.starts_with("/OC /Oc1 BDC\n0 g\n0 0 10 10 re\nf\nEMC\n/OC /Oc2 BDC\n"));
    assert_eq!(text.matches("EMC").count(), 4);
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    // `/Locked` is PDF 1.6 (Table 101).
    assert_eq!(back.version(), Version { major: 1, minor: 6 });
    let props = properties(&back);
    let groups = refs(props.get(b"OCGs").unwrap());
    assert_eq!(groups.len(), 4);
    let d = config(&back);
    // The first layer created `/D` in the order of Table 101; `/OFF` and `/Locked` are appended
    // later.
    assert_eq!(keys(&d), ["AS", "Order", "OFF", "Locked"]);
    assert_eq!(refs(d.get(b"Order").unwrap()), groups);
    assert_eq!(refs(d.get(b"OFF").unwrap()), [groups[2], groups[3]]);
    assert_eq!(refs(d.get(b"Locked").unwrap()), [groups[3]]);
    assert_eq!(
        applications(&back),
        [
            ("View".into(), vec!["View".into()], groups.clone()),
            ("Print".into(), vec!["Print".into()], groups.clone()),
        ]
    );
    // OCG: the keys of Table 98, `/Usage` — Table 102; a non-ASCII name — UTF-16BE with a BOM.
    let ocg = dict(&back, ObjId::new(groups[2], 0));
    assert_eq!(keys(&ocg), ["Type", "Name", "Intent", "Usage"]);
    let mut name = vec![0xfe, 0xff];
    for unit in "Скрытый".encode_utf16() {
        name.extend_from_slice(&unit.to_be_bytes());
    }
    assert_eq!(ocg.get(b"Name"), Some(&Object::Str(name)));
    assert!(has_name(&Object::Dict(ocg.clone()), b"Intent", b"Design"));
    let usage = ocg.get(b"Usage").unwrap().as_dict().unwrap();
    assert_eq!(keys(usage), ["View", "Print", "Export"]);
    let both = dict(&back, ObjId::new(groups[3], 0));
    assert_eq!(
        both.get(b"Intent"),
        Some(&Object::Array(vec![
            Object::Name(Name::new("View")),
            Object::Name(Name::new("Design"))
        ]))
    );
    // Visibility by the model: print (`/AS` `/Print`) and view (`/D`).
    let layers = back.layers().unwrap();
    // The model marks a layer whose print (`/AS`, as gs) diverges from the view by `/D`
    // (§8.11.4.5): 'Cut' and 'Skrytyy' (in Cyrillic), and only they.
    let noted: Vec<(&str, u32)> = layers
        .warnings()
        .iter()
        .map(|w| (w.code, w.object.unwrap().num))
        .collect();
    assert_eq!(
        noted,
        [("pdf.gs_reading", groups[1]), ("pdf.gs_reading", groups[2])]
    );
    let ids: Vec<ObjId> = groups.iter().map(|n| ObjId::new(*n, 0)).collect();
    let printed: Vec<bool> = ids.iter().map(|id| layers.is_on(*id)).collect();
    let viewed: Vec<bool> = ids.iter().map(|id| layers.is_on_default(*id)).collect();
    assert_eq!(printed, [true, false, true, false]);
    assert_eq!(viewed, [true, true, false, false]);
    // Markup: the page's `/Properties`.
    let page = back.page(1).unwrap().unwrap();
    let resources = dict(&back, page.id().unwrap())
        .get(b"Resources")
        .unwrap()
        .clone();
    let properties = resources
        .as_dict()
        .unwrap()
        .get(b"Properties")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    assert_eq!(keys(&properties), ["Oc1", "Oc2", "Oc3", "Oc4"]);
    assert_eq!(reference(&properties, b"Oc2").num, groups[1]);
    let report = common::required::check(&back);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
    for table in ["98", "100", "101"] {
        assert!(report.checked.contains_key(table), "{table}");
    }
}

#[test]
fn form_with_layer() {
    let mut doc = new_doc();
    let mut draw = draw();
    let layer = draw.layer(&mut doc, &Layer::new("Marks")).unwrap().value;
    let mut canvas = draw.canvas();
    square(&mut canvas).unwrap();
    let drawing = canvas.finish();
    let mut spec = FormSpec::new(Rect::new(0.0, 0.0, 10.0, 10.0));
    spec.layer = Some(layer);
    let form = draw.form(&mut doc, drawing, &spec).unwrap().value;
    let mut canvas = draw.canvas();
    canvas.place(form, Affine::IDENTITY).unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    let groups = refs(properties(&back).get(b"OCGs").unwrap());
    let forms: Vec<Dict> = common::live(&back)
        .into_iter()
        .filter(|(_, o)| has_name(o, b"Subtype", b"Form"))
        .map(|(_, o)| o.as_dict().unwrap().clone())
        .collect();
    assert_eq!(forms.len(), 1);
    let order = keys(&forms[0]);
    let at = |key: &str| order.iter().position(|k| k == key).unwrap();
    assert!(at("Resources") < at("OC"), "{order:?}");
    assert_eq!(reference(&forms[0], b"OC").num, groups[0]);
}

const PAGES: &str = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
const PAGE: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> >>";
const THEIRS: &str = "<< /Type /OCG /Name (Theirs) >>";

fn open(objects: &[(u32, &str)]) -> Document {
    let list: Vec<(u32, u16, &[u8])> = objects
        .iter()
        .map(|(number, body)| (*number, 0, body.as_bytes()))
        .collect();
    Document::open(Bytes::from(flat("1.7", &list)), &Limits::default()).unwrap()
}

#[test]
fn extends_foreign_properties_with_order() {
    let catalog = "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] \
                   /D << /Name (Their config) /Order [5 0 R] /OFF [5 0 R] \
                   /AS [<< /Event /Print /OCGs [5 0 R] /Category [/Print] >> \
                        << /Event /View /OCGs [5 0 R] /Category [/View /Zoom] >>] \
                   /RBGroups [] >> /Configs [] >> >>";
    let mut doc = open(&[(1, catalog), (2, PAGES), (3, PAGE), (5, THEIRS)]);
    let mut draw = draw();
    let hidden = Layer {
        view: false,
        ..Layer::new("Cut")
    };
    let committed = draw.layer(&mut doc, &hidden).unwrap();
    assert!(committed.warnings.is_empty());
    let (_, back) = reopen(&doc);
    let props = properties(&back);
    assert_eq!(keys(&props), ["OCGs", "D", "Configs"]);
    let groups = refs(props.get(b"OCGs").unwrap());
    assert_eq!(groups[0], 5);
    let ours = groups[1];
    let d = config(&back);
    assert_eq!(keys(&d), ["Name", "Order", "OFF", "AS", "RBGroups"]);
    assert_eq!(d.get(b"Name"), Some(&Object::Str(b"Their config".to_vec())));
    assert_eq!(refs(d.get(b"Order").unwrap()), [5, ours]);
    assert_eq!(refs(d.get(b"OFF").unwrap()), [5, ours]);
    assert!(d.get(b"ON").is_none());
    // `/Print` with the category `[/Print]` — appended; `/View` with `[/View /Zoom]` — not the same
    // category: its own entry at the end.
    assert_eq!(
        applications(&back),
        [
            ("Print".into(), vec!["Print".into()], vec![5, ours]),
            ("View".into(), vec!["View".into(), "Zoom".into()], vec![5]),
            ("View".into(), vec!["View".into()], vec![ours]),
        ]
    );
    let layers = back.layers().unwrap();
    assert!(!layers.is_on_default(ObjId::new(ours, 0)));
    assert!(layers.is_on(ObjId::new(ours, 0)));
}

#[test]
fn extends_indirect_properties_base_off_without_order() {
    let catalog = "<< /Type /Catalog /Pages 2 0 R /OCProperties 6 0 R >>";
    let props = "<< /OCGs 8 0 R /D 7 0 R >>";
    let config = "<< /BaseState /OFF /ON [5 0 R] /AS [9 0 R] >>";
    let print = "<< /Event /Print /OCGs [5 0 R] /Category [/Print] >>";
    let mut doc = open(&[
        (1, catalog),
        (2, PAGES),
        (3, PAGE),
        (5, THEIRS),
        (6, props),
        (7, config),
        (8, "[5 0 R]"),
        (9, print),
    ]);
    let catalog_before = dict(&doc, ObjId::new(1, 0));
    let mut draw = draw();
    let shown = Layer::new("Theirs");
    let committed = draw.layer(&mut doc, &shown).unwrap();
    // The same name as their OCG — a warning.
    let codes: Vec<_> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.layer_name"]);
    let (_, back) = reopen(&doc);
    // The catalog is not touched: the edits are in objects 6, 7, 8, 9 in place.
    assert_eq!(dict(&back, ObjId::new(1, 0)), catalog_before);
    assert_eq!(
        back.catalog().get(b"OCProperties"),
        Some(&Object::Ref(ObjId::new(6, 0)))
    );
    let ocgs = object(&back, ObjId::new(8, 0));
    let ours = refs(&ocgs)[1];
    assert_eq!(refs(&ocgs), [5, ours]);
    let d = dict(&back, ObjId::new(7, 0));
    assert!(d.get(b"Order").is_none());
    assert_eq!(refs(d.get(b"ON").unwrap()), [5, ours]);
    assert!(d.get(b"OFF").is_none());
    let entries = d.get(b"AS").unwrap();
    let Object::Array(items) = entries else {
        panic!()
    };
    assert_eq!(items[0], Object::Ref(ObjId::new(9, 0)));
    assert_eq!(
        applications(&back),
        [
            ("Print".into(), vec!["Print".into()], vec![5, ours]),
            ("View".into(), vec!["View".into()], vec![ours]),
        ]
    );
    let layers = back.layers().unwrap();
    assert!(layers.is_on_default(ObjId::new(ours, 0)));
}

#[test]
fn layer_refusals_keep_document() {
    let mut doc = new_doc();
    let mut draw = draw();
    let bad = Layer {
        extra: vec![(Name::new("Name"), Object::Int(1))],
        ..Layer::new("X")
    };
    let error = draw.layer(&mut doc, &bad).unwrap_err();
    assert_eq!((error.kind, error.code), (ErrorKind::Usage, "draw.layer"));
    assert!(doc.catalog().get(b"OCProperties").is_none());
    // Own keys — after the core's keys.
    let good = Layer {
        extra: vec![(Name::new("GTS_Metadata"), Object::Int(7))],
        ..Layer::new("X")
    };
    let id = draw.layer(&mut doc, &good).unwrap();
    assert!(id.warnings.is_empty());
    let groups = refs(doc_props(&doc).get(b"OCGs").unwrap());
    let ocg = dict(&doc, ObjId::new(groups[0], 0));
    assert_eq!(
        keys(&ocg),
        ["Type", "Name", "Intent", "Usage", "GTS_Metadata"]
    );
    // The limit of the number of layers.
    let mut small = ifpdf_draw::Draw::new(DrawLimits {
        layers: 1,
        ..DrawLimits::default()
    });
    let mut doc = new_doc();
    small.layer(&mut doc, &Layer::new("A")).unwrap();
    let error = small.layer(&mut doc, &Layer::new("B")).unwrap_err();
    assert_eq!((error.kind, error.code), (ErrorKind::Limit, "draw.layers"));
    // A foreign `/OCProperties` is not a dictionary — a refusal, the document as before.
    let catalog = "<< /Type /Catalog /Pages 2 0 R /OCProperties 7 >>";
    let mut doc = open(&[(1, catalog), (2, PAGES), (3, PAGE)]);
    let error = draw_new().layer(&mut doc, &Layer::new("A")).unwrap_err();
    assert_eq!(error.code, "draw.ocproperties");
    assert_eq!(doc.catalog().get(b"OCProperties"), Some(&Object::Int(7)));
}

fn doc_props(doc: &Document) -> Dict {
    properties(doc)
}

fn draw_new() -> ifpdf_draw::Draw {
    draw()
}
