//! S1-52 П1в, шаг 1: группы (бриф П1в, пп. 1–2) — какая группа действует (страница при любом
//! `/I`, форма — с `/I true`, вне масок; пространство — `/CS`, без него `/ColorSpace`),
//! `blend: None` — `transform.group_space` с местом, `Keep` — словарь группы прежний, Т6 (а) —
//! перевод под ближайшей CIE-группой модели ≠ P.
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits as OpenLimits, SaveOptions};
use ifpdf_transform::{Blend, ColorTarget, Limits, Model, Plan, Report, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const GRAY_G18: &str = "ifpdf-transform/tests/data/s172_gray_g18.icc";
const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";

fn plan(model: Model, blend: Option<Blend>) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(P));
    let destination = match model {
        Model::Cmyk => profile(P),
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
    };
    let mut target = ColorTarget::new(destination, sources);
    target.model = model;
    target.blend = blend;
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// Одна страница: 1 — каталог, 2 — страницы, 3 — страница (`page` — лишние ключи), 4 —
/// содержимое, `rest` — с объекта 5.
fn one(page: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// Форма 5 с группой `group` и содержимым `content`.
fn form(group: &str, content: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency {group} >>"
        ),
        content,
    )
}

/// Профиль `rel` объектом с `/N n`.
fn icc(rel: &str, n: u8) -> Vec<u8> {
    stream(&format!("/N {n}"), &profile(rel))
}

/// `run` отказывает кодом `code` со словом `kind` и местом со словом `place`; документ прежний.
fn refused(name: &str, mut doc: Document, plan: &Plan, code: &str, kind: &str, place: &str) {
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error}");
    assert!(error.message.contains(kind), "{name}: {error}");
    assert!(
        error.places.iter().any(|p| p.contains(place)),
        "{name}: {error}"
    );
    assert_eq!(saved(&doc), before, "{name}: документ изменён");
}

/// `run` проходит; словарь `/Group` страницы и объект формы 5 (если есть) — прежние.
fn passed(name: &str, mut doc: Document, plan: &Plan) -> Document {
    let group = |doc: &Document| {
        let page = doc.page(1).expect("page").expect("page");
        page.dict().get(b"Group").cloned()
    };
    let form = |doc: &Document| {
        doc.get(ifpdf_model::ObjId { num: 5, r#gen: 0 })
            .ok()
            .flatten()
            .map(|p| format!("{:?}", p.body))
    };
    let (g, f) = (group(&doc), form(&doc));
    run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(group(&doc), g, "{name}: /Group страницы");
    if !name.contains("translated form") {
        assert_eq!(form(&doc), f, "{name}: объект 5");
    }
    doc
}

const RGB_FILL: &[u8] = b"0.1 0.2 0.3 rg 0 0 1 1 re f";

#[test]
fn none_refuses_acting_groups_only() {
    let none = plan(Model::Cmyk, None);
    let page_rgb = "/Group << /S /Transparency /CS /DeviceRGB >>";
    refused(
        "page /CS /DeviceRGB",
        one(page_rgb, b"0 0 1 1 re f", vec![]),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
    refused(
        "page /ColorSpace only",
        one(
            "/Group << /S /Transparency /ColorSpace /DeviceRGB >>",
            b"",
            vec![],
        ),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
    // Группа страницы действует и без `/I` (табл. 145).
    refused(
        "page /I false",
        one(
            "/Group << /S /Transparency /I false /CS /DeviceRGB >>",
            b"",
            vec![],
        ),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
    let calls = "/Resources << /XObject << /F 5 0 R >> >>";
    refused(
        "isolated form ICC sRGB",
        one(
            calls,
            b"/F Do",
            vec![form("/I true /CS [/ICCBased 6 0 R]", b""), icc(SRGB, 3)],
        ),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "obj 5 0",
    );
    // Группа формы без `/I true` наследует пространство (§11.7.2).
    passed(
        "form without /I",
        one(
            calls,
            b"/F Do",
            vec![form("/CS /DeviceRGB", b"0 0 1 1 re f")],
        ),
        &none,
    );
    passed(
        "page /CS /DeviceCMYK",
        one("/Group << /S /Transparency /CS /DeviceCMYK >>", b"", vec![]),
        &none,
    );
    passed(
        "page ICC = P",
        one(
            "/Group << /S /Transparency /CS [/ICCBased 5 0 R] >>",
            b"",
            vec![icc(P, 4)],
        ),
        &none,
    );
    // Группа мягкой маски — вне правил П1в (Т6).
    passed(
        "soft mask group",
        one(
            "/Resources << /ExtGState << /G0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
            b"/G0 gs 0 0 1 1 re f",
            vec![form("/CS /DeviceRGB", b"1 g 0 0 1 1 re f")],
        ),
        &none,
    );
    // Изолированная группа формы, вызванной из формы маски, — тоже внутри маски (Т6).
    let doc = passed("group inside soft mask", mask_calls_group_form(), &none);
    assert_eq!(body(&doc, 6), ("DeviceRGB".to_string(), false));
}

/// Мягкая маска с формой 5 (группа `/CS /DeviceRGB`), которая вызывает форму 6 с
/// изолированной группой `/CS /DeviceRGB`.
fn mask_calls_group_form() -> Document {
    one(
        "/Resources << /ExtGState << /G0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        b"/G0 gs 0 0 1 1 re f",
        vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
                 /Group << /S /Transparency /CS /DeviceRGB >> \
                 /Resources << /XObject << /F6 6 0 R >> >>",
                b"/F6 Do",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
                 /Group << /S /Transparency /I true /CS /DeviceRGB >>",
                b"1 g 0 0 1 1 re f",
            ),
        ],
    )
}

#[test]
fn none_refuses_per_model() {
    for (model, space) in [
        (Model::Gray, "/DeviceRGB"),
        (Model::Gray, "/DeviceCMYK"),
        (Model::Rgb, "/DeviceGray"),
        (Model::Rgb, "/DeviceCMYK"),
        (Model::Cmyk, "/DeviceGray"),
    ] {
        refused(
            &format!("{model:?} {space}"),
            one(
                &format!("/Group << /S /Transparency /CS {space} >>"),
                b"",
                vec![],
            ),
            &plan(model, None),
            code::GROUP_SPACE,
            "group /CS",
            "page 1",
        );
    }
    for (model, space) in [(Model::Gray, "/DeviceGray"), (Model::Rgb, "/DeviceRGB")] {
        passed(
            &format!("{model:?} {space}"),
            one(
                &format!("/Group << /S /Transparency /CS {space} >>"),
                b"",
                vec![],
            ),
            &plan(model, None),
        );
    }
}

#[test]
fn keep_leaves_group_and_translates_content() {
    let keep = plan(Model::Cmyk, Some(Blend::Keep));
    let doc = passed(
        "keep page /CS /DeviceRGB",
        one(
            "/Group << /S /Transparency /CS /DeviceRGB >>",
            RGB_FILL,
            vec![],
        ),
        &keep,
    );
    let ops = ifpdf_content::edit::operators(
        &doc,
        ifpdf_content::edit::OpTarget::Stream(ifpdf_model::ObjId { num: 4, r#gen: 0 }),
    )
    .expect("ops");
    assert!(
        ops.iter().any(|op| op.name == b"k") && !ops.iter().any(|op| op.name == b"rg"),
        "содержимое не переведено"
    );
    passed(
        "keep isolated translated form ICC sRGB",
        one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![
                form("/I true /CS [/ICCBased 6 0 R]", RGB_FILL),
                icc(SRGB, 3),
            ],
        ),
        &keep,
    );
}

#[test]
fn keep_refuses_translation_under_cie_group_other_than_destination() {
    let keep = plan(Model::Cmyk, Some(Blend::Keep));
    let pso_page = "/Group << /S /Transparency /CS [/ICCBased 5 0 R] >>";
    refused(
        "page ICC PSO",
        one(pso_page, RGB_FILL, vec![icc(PSO, 4)]),
        &keep,
        code::GROUP_SPACE,
        "Keep: CIE group",
        "obj 4 0",
    );
    // Device-группа формы цепочку не прерывает (§11.7.2, «nearest such ancestor»).
    refused(
        "DeviceCMYK form under ICC PSO page",
        one(
            "/Group << /S /Transparency /CS [/ICCBased 6 0 R] >> /Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![form("/I true /CS /DeviceCMYK", RGB_FILL), icc(PSO, 4)],
        ),
        &keep,
        code::GROUP_SPACE,
        "Keep: CIE group",
        "obj 5 0",
    );
    // Неизолированная форма с `/CS` PSO — без пространства: отказа нет.
    passed(
        "translated form without /I under PSO /CS",
        one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![form("/CS [/ICCBased 6 0 R]", RGB_FILL), icc(PSO, 4)],
        ),
        &keep,
    );
    // Группа = P — перевод разрешён.
    passed(
        "translated form page ICC = P",
        one(
            "/Group << /S /Transparency /CS [/ICCBased 5 0 R] >>",
            RGB_FILL,
            vec![icc(P, 4)],
        ),
        &keep,
    );
    // Серый: CalGray и ICC-серое ≠ P.
    let gray = plan(Model::Gray, Some(Blend::Keep));
    refused(
        "gray CalGray page",
        one(
            "/Group << /S /Transparency /CS [/CalGray << /WhitePoint [0.9505 1 1.089] >>] >>",
            RGB_FILL,
            vec![],
        ),
        &gray,
        code::GROUP_SPACE,
        "Keep: CIE group",
        "obj 4 0",
    );
}

/// Пространство словаря группы: имя `/CS` (`ref` — значение `/Group` ссылка) и наличие
/// `/ColorSpace`.
fn cs(group: Option<&ifpdf_model::Object>) -> (String, bool) {
    match group {
        Some(ifpdf_model::Object::Dict(d)) => (
            d.get(b"CS")
                .and_then(ifpdf_model::Object::as_name)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_else(|| format!("{:?}", d.get(b"CS"))),
            d.get(b"ColorSpace").is_some(),
        ),
        Some(ifpdf_model::Object::Ref(_)) => ("ref".to_string(), false),
        other => (format!("{other:?}"), false),
    }
}

/// `/Group` страницы.
fn page_group(doc: &Document) -> (String, bool) {
    let page = doc.page(1).expect("page").expect("page");
    cs(page.dict().get(b"Group"))
}

/// Словарь группы объекта `num`: сам объект или `/Group` потока.
fn body(doc: &Document, num: u32) -> (String, bool) {
    let parsed = doc
        .get(ifpdf_model::ObjId { num, r#gen: 0 })
        .ok()
        .flatten()
        .expect("object");
    match &parsed.body {
        ifpdf_model::Body::Stream(s) => cs(s.dict.get(b"Group")),
        ifpdf_model::Body::Object(o) => cs(Some(o)),
    }
}

/// Имена операторов потока `num`.
fn names(doc: &Document, num: u32) -> Vec<Vec<u8>> {
    ifpdf_content::edit::operators(
        doc,
        ifpdf_content::edit::OpTarget::Stream(ifpdf_model::ObjId { num, r#gen: 0 }),
    )
    .expect("ops")
    .iter()
    .map(|op| op.name.to_vec())
    .collect()
}

/// П1в, п. 2: `Replace` пишет `/CS` имени Device модели у групп ≠ этому имени (и у формы без
/// `/I`, и у ICC = P), снимает `/ColorSpace` без `/CS`; прямой `/Group` — в словаре
/// держателя, косвенный — на месте; группа с именем Device модели не трогается.
#[test]
fn replace_writes_device_name() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    for (name, group, rest) in [
        ("DeviceRGB", "/CS /DeviceRGB", vec![]),
        ("/ColorSpace only", "/ColorSpace /DeviceRGB", vec![]),
        ("ICC = P", "/CS [/ICCBased 5 0 R]", vec![icc(P, 4)]),
        ("ICC PSO", "/CS [/ICCBased 5 0 R]", vec![icc(PSO, 4)]),
    ] {
        let mut doc = one(
            &format!("/Group << /S /Transparency {group} >>"),
            RGB_FILL,
            rest,
        );
        let report =
            run(&mut doc, &replace, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            page_group(&doc),
            ("DeviceCMYK".to_string(), false),
            "{name}"
        );
        assert_eq!(report.groups.replaced, 1, "{name}");
        assert!(names(&doc, 4).contains(&b"k".to_vec()), "{name}: перевод");
    }
    // Имя Device модели — словарь прежний.
    let doc = passed(
        "replace DeviceCMYK page",
        one(
            "/Group << /S /Transparency /CS /DeviceCMYK >>",
            RGB_FILL,
            vec![],
        ),
        &replace,
    );
    assert!(names(&doc, 4).contains(&b"k".to_vec()));
    // Косвенный `/Group` — на месте; ссылка страницы прежняя.
    let mut doc = one(
        "/Group 5 0 R",
        RGB_FILL,
        vec![b"<< /S /Transparency /CS /DeviceRGB >>".to_vec()],
    );
    run(&mut doc, &replace, &Limits::default()).expect("indirect");
    assert_eq!(page_group(&doc).0, "ref");
    assert_eq!(body(&doc, 5), ("DeviceCMYK".to_string(), false));
    // Форма без `/I` — `/CS` правится (видимое прежнее, бриф П1в, п. 1); серый — `/DeviceGray`.
    for (model, device) in [(Model::Cmyk, "DeviceCMYK"), (Model::Gray, "DeviceGray")] {
        let mut doc = one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![form("/CS /DeviceRGB", RGB_FILL)],
        );
        run(
            &mut doc,
            &plan(model, Some(Blend::Replace)),
            &Limits::default(),
        )
        .expect("form");
        assert_eq!(body(&doc, 5), (device.to_string(), false));
    }
    // Группы маски и формы, вызванной из маски, — байт в байт (Т6).
    let mut doc = mask_calls_group_form();
    let object = |doc: &Document, num: u32| {
        doc.get(ifpdf_model::ObjId { num, r#gen: 0 })
            .ok()
            .flatten()
            .map(|p| format!("{:?}", p.body))
    };
    let (f5, f6) = (object(&doc, 5), object(&doc, 6));
    run(&mut doc, &replace, &Limits::default()).expect("group inside soft mask");
    assert_eq!((object(&doc, 5), object(&doc, 6)), (f5, f6));
}

/// Copy on write (П1д, decision 3): `run` passes, and the objects `kept` (masks,
/// `KeepContent` regions, the originals) stay untouched in the change layer, so they are
/// written byte for byte.
fn copied(name: &str, mut doc: Document, plan: &Plan, kept: &[u32]) -> (Document, Report) {
    let report = run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let changed: Vec<u32> = doc.store().changed().map(|id| id.num).collect();
    for num in kept {
        assert!(
            !changed.contains(num),
            "{name}: obj {num} changed ({changed:?})"
        );
    }
    (doc, report)
}

/// The value at `path` of direct dictionaries inside object `num` (a stream: its dictionary).
fn at(doc: &Document, num: u32, path: &[&[u8]]) -> Option<ifpdf_model::Object> {
    let parsed = doc.get(ifpdf_model::ObjId { num, r#gen: 0 }).ok()??;
    let mut value = match &parsed.body {
        ifpdf_model::Body::Stream(s) => ifpdf_model::Object::Dict(s.dict.clone()),
        ifpdf_model::Body::Object(o) => o.clone(),
    };
    for key in path {
        value = value.as_dict()?.get(key)?.clone();
    }
    Some(value)
}

fn reference(num: u32) -> Option<ifpdf_model::Object> {
    Some(ifpdf_model::Object::Ref(ifpdf_model::ObjId {
        num,
        r#gen: 0,
    }))
}

/// П1в, п. 2 and П1д, decision 3: a group dictionary or a form with a direct `/Group` that
/// `Replace` edits and a soft mask reaches is copied for the page (three cases); the mask
/// keeps the original.
#[test]
fn replace_copies_group_shared_with_soft_mask() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let gs = "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    let mask = |content: &[u8], group: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group {group} /Resources << /XObject << /F 5 0 R >> >>"
            ),
            content,
        )
    };
    let form_kind = std::collections::BTreeMap::from([("form".to_string(), 1)]);
    // The form is both under `Do` and `/G` of the mask.
    let (doc, report) = copied(
        "form both Do and /G",
        one(
            "/Resources << /XObject << /F 6 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>",
            b"/M gs /F Do 0 0 1 1 re f",
            vec![
                b"<< >>".to_vec(),
                mask(b"0 0 1 1 re f", "<< /S /Transparency /CS /DeviceRGB >>"),
            ],
        ),
        &replace,
        &[5, 6],
    );
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"F"]), reference(7));
    assert_eq!(
        at(&doc, 3, &[b"Resources", b"ExtGState", b"M", b"SMask", b"G"]),
        reference(6)
    );
    assert_eq!(body(&doc, 7), ("DeviceCMYK".to_string(), false));
    assert_eq!((report.copies, &report.copy_kinds), (1, &form_kind));
    // A form in the mask, drawn outside it too.
    let (doc, report) = copied(
        "form inside mask and outside",
        one(
            &format!("/Resources << /XObject << /F 5 0 R >> {gs} >>"),
            b"/M gs 0 0 1 1 re f /F Do",
            vec![
                form("/I true /CS /DeviceRGB", b"0 0 1 1 re f"),
                mask(b"/F Do", "<< /S /Transparency /CS /DeviceGray >>"),
            ],
        ),
        &replace,
        &[5, 6],
    );
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"F"]), reference(7));
    assert_eq!(at(&doc, 6, &[b"Resources", b"XObject", b"F"]), reference(5));
    assert_eq!(body(&doc, 7), ("DeviceCMYK".to_string(), false));
    assert_eq!((report.copies, &report.copy_kinds), (1, &form_kind));
    // The page `/Group` is the dictionary of the mask form's group.
    let (doc, report) = copied(
        "page /Group shared with mask form",
        one(
            &format!("/Group 7 0 R /Resources << {gs} >>"),
            b"/M gs 0 0 1 1 re f",
            vec![
                b"<< >>".to_vec(),
                mask(b"0 0 1 1 re f", "7 0 R"),
                b"<< /S /Transparency /CS /DeviceRGB >>".to_vec(),
            ],
        ),
        &replace,
        &[5, 6, 7],
    );
    assert_eq!(at(&doc, 3, &[b"Group"]), reference(8));
    assert_eq!(body(&doc, 8), ("DeviceCMYK".to_string(), false));
    assert_eq!(body(&doc, 7), ("DeviceRGB".to_string(), false));
    assert_eq!(report.copies, 1);
}

/// П1д, decision 3: a `cs /CS0` resource dictionary shared by a mask and the page is copied
/// for the page; a chain under a shared form is copied up to the unshared holder (the
/// page); a `/Contents` part a mask also draws is a shared region root: `transform.context`.
#[test]
fn copies_along_references() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let gs = "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    let mask_form = |resources: &str, content: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /CS /DeviceGray >> /Resources {resources}"
            ),
            content,
        )
    };
    // The page and the mask form use the resource dictionary 7: its `/CS0` (ICC sRGB) is
    // written `/DeviceCMYK` in the page's copy 9, the mask keeps 7 and its operators.
    let (doc, report) = copied(
        "shared resource dictionary",
        one(
            "/Resources 7 0 R",
            b"/M gs /CS0 cs 0.1 0.2 0.3 sc 0 0 1 1 re f",
            vec![
                b"<< >>".to_vec(),
                mask_form("7 0 R", b"/CS0 cs 0.5 0.5 0.5 sc 0 0 1 1 re f"),
                format!("<< /ColorSpace << /CS0 [/ICCBased 8 0 R] >> {gs} >>").into_bytes(),
                icc(SRGB, 3),
            ],
        ),
        &replace,
        &[5, 6, 7, 8],
    );
    assert_eq!(at(&doc, 3, &[b"Resources"]), reference(9));
    assert_eq!(
        at(&doc, 9, &[b"ColorSpace", b"CS0"]),
        Some(ifpdf_model::Object::Name(ifpdf_model::Name::new(
            &b"DeviceCMYK"[..]
        )))
    );
    assert_eq!(
        at(&doc, 9, &[b"ExtGState", b"M", b"SMask", b"G"]),
        reference(6)
    );
    assert_eq!(report.copy_kinds.get("resources"), Some(&1));
    // Form 5 is drawn by the mask and the page and draws form 7, which paints RGB: copies 8
    // (of 5) and 9 (of 7); the page points at 8, 8 at 9; the mask keeps 5 and 7.
    let calls_h =
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /H 7 0 R >> >>";
    let (doc, report) = copied(
        "chain under a shared form",
        one(
            &format!("/Resources << /XObject << /F 5 0 R >> {gs} >>"),
            b"/M gs 0 0 1 1 re f /F Do",
            vec![
                stream(calls_h, b"/H Do"),
                mask_form("<< /XObject << /F 5 0 R >> >>", b"/F Do"),
                stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", RGB_FILL),
            ],
        ),
        &replace,
        &[5, 6, 7],
    );
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"F"]), reference(8));
    assert_eq!(at(&doc, 8, &[b"Resources", b"XObject", b"H"]), reference(9));
    assert!(
        names(&doc, 9).contains(&b"k".to_vec()),
        "copy of 7 converted"
    );
    assert!(names(&doc, 7).contains(&b"rg".to_vec()), "7 kept");
    assert_eq!(
        (report.copies, report.copy_kinds.get("form")),
        (2, Some(&2))
    );
    // `/Contents` part 5 is also the mask's `/G`.
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents [4 0 R 5 0 R] /Resources << {} >> >>", gs.replace("6 0 R", "5 0 R")).into_bytes(),
        stream("", b"/M gs "),
        mask_form("<< >>", RGB_FILL),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let doc = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    refused(
        "shared /Contents part",
        doc,
        &replace,
        code::CONTEXT,
        "shared region root",
        "obj 5 0",
    );
}

/// П1в, п. 2: `KeepContent` — группа ≠ цели и всё внутри не переводятся, вне её — перевод;
/// группа = цели — содержимое переводится.
#[test]
fn keep_content_leaves_area() {
    let keep = plan(Model::Cmyk, Some(Blend::KeepContent));
    // Группа страницы ≠ цели: страница прежняя байт в байт.
    let mut doc = one(
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        RGB_FILL,
        vec![],
    );
    let before = saved(&doc);
    let report = run(&mut doc, &keep, &Limits::default()).expect("page area");
    assert_eq!(saved(&doc), before, "страница в области изменена");
    assert_eq!(report.groups.keep_content, 1);
    assert_eq!(report.groups.keep_content_paints, 1);
    // Изолированная форма ≠ цели — прежняя, страница вне неё — переведена.
    let page = "/Resources << /XObject << /F 5 0 R >> >>";
    let content = [RGB_FILL, b" /F Do"].concat();
    let doc = passed(
        "keep content form area",
        one(
            page,
            &content,
            vec![form("/I true /CS /DeviceRGB", RGB_FILL)],
        ),
        &keep,
    );
    assert!(
        names(&doc, 4).contains(&b"k".to_vec()),
        "страница вне области"
    );
    // Группа = цели (DeviceCMYK) — не область: форма переведена.
    let mut doc = one(
        page,
        b"/F Do",
        vec![form("/I true /CS /DeviceCMYK", RGB_FILL)],
    );
    run(&mut doc, &keep, &Limits::default()).expect("target group");
    assert!(
        names(&doc, 5).contains(&b"k".to_vec()),
        "форма в группе цели"
    );
}

/// П1в, п. 2 and П1д, decision 3: a stream converted outside a `KeepContent` region and
/// drawn in it is copied for the page; a paint in the region with the caller's colour
/// (Т6 (г)) is refused.
#[test]
fn keep_content_copies_shared_and_refuses_inherited() {
    let keep = plan(Model::Cmyk, Some(Blend::KeepContent));
    // Form 6 is drawn both in the region of form 5 and on the page: copy 7 for the page.
    let (doc, report) = copied(
        "stream in area and outside",
        one(
            "/Resources << /XObject << /F 5 0 R /G 6 0 R >> >>",
            b"/F Do /G Do",
            vec![
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /I true /CS /DeviceRGB >> /Resources << /XObject << /G 6 0 R >> >>",
                    b"/G Do",
                ),
                stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", RGB_FILL),
            ],
        ),
        &keep,
        &[5, 6],
    );
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"G"]), reference(7));
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"F"]), reference(5));
    assert!(names(&doc, 7).contains(&b"k".to_vec()), "copy converted");
    assert!(names(&doc, 6).contains(&b"rg".to_vec()), "region keeps 6");
    assert_eq!(report.copies, 1);
    // Цвет установлен вызывающим до `Do`, форма им рисует.
    refused(
        "inherited color",
        one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"0.1 0.2 0.3 rg /F Do",
            vec![form("/I true /CS /DeviceRGB", b"0 0 1 1 re f")],
        ),
        &keep,
        code::NOT_READY,
        "KeepContent group inherits caller's color",
        "obj 5 0",
    );
    // Своя установка в области — не наследование.
    passed(
        "own color in area",
        one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"0.1 0.2 0.3 rg /F Do",
            vec![form("/I true /CS /DeviceRGB", RGB_FILL)],
        ),
        &keep,
    );
}

/// П1в, п. 1 (табл. 145): Device-пространство группы под переводимым `/Default*` своего
/// семейства и `/CS`, записанный `Replace` под `/Default*` модели ≠ P, — отказ; та же группа
/// под записью модели = P (Т2: запись остаётся) — нет. `/CS` группы — сам использование
/// записи: `ifpdf-content` читает его через `/Default*`, и Т2 запись переводит.
#[test]
fn group_space_under_default() {
    let keep = plan(Model::Cmyk, Some(Blend::Keep));
    let under = |family: &str, profile_rel: &str, n: u8| {
        one(
            &format!(
                "/Group << /S /Transparency /CS /Device{family} >> /Resources << /ColorSpace << /Default{family} [/ICCBased 5 0 R] >> >>"
            ),
            b"0 0 0 1 k 0 0 1 1 re f",
            vec![icc(profile_rel, n)],
        )
    };
    refused(
        "DefaultRGB translated",
        under("RGB", SRGB, 3),
        &keep,
        code::NOT_READY,
        "group /CS under /Default*",
        "page 1",
    );
    refused(
        "DefaultCMYK PSO translated",
        under("CMYK", PSO, 4),
        &keep,
        code::NOT_READY,
        "group /CS under /Default*",
        "page 1",
    );
    passed("DefaultCMYK = P kept", under("CMYK", P, 4), &keep);
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let under = |profile_rel: &str| {
        one(
            "/Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >> >>",
            b"0 0 1 1 re f",
            vec![icc(profile_rel, 4)],
        )
    };
    refused(
        "Replace under DefaultCMYK PSO",
        under(PSO),
        &replace,
        code::NOT_READY,
        "group /CS under /Default*",
        "page 1",
    );
    let mut doc = under(P);
    run(&mut doc, &replace, &Limits::default()).expect("DefaultCMYK = P");
    assert_eq!(page_group(&doc), ("DeviceCMYK".to_string(), false));
    // Серый: `/DeviceGray`, записанный `Replace`, под `/DefaultGray` ≠ P — отказ; = P — нет.
    let gray = plan(Model::Gray, Some(Blend::Replace));
    let under = |profile_rel: &str| {
        one(
            "/Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ColorSpace << /DefaultGray [/ICCBased 5 0 R] >> >>",
            b"0.5 g 0 0 1 1 re f",
            vec![icc(profile_rel, 1)],
        )
    };
    refused(
        "Replace under DefaultGray ≠ P",
        under(GRAY_G18),
        &gray,
        code::NOT_READY,
        "group /CS under /Default*",
        "page 1",
    );
    let mut doc = under(SGREY);
    run(&mut doc, &gray, &Limits::default()).expect("DefaultGray = P");
    assert_eq!(page_group(&doc), ("DeviceGray".to_string(), false));
    // Неизолированная форма: её `/CS` не действует (табл. 145) — правила `/Default*` нет.
    for blend in [Blend::Keep, Blend::Replace] {
        let mut doc = one(
            "/Resources << /XObject << /F 5 0 R >> /ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >> >>",
            b"/F Do",
            vec![form("/CS /DeviceRGB", RGB_FILL), icc(SRGB, 3)],
        );
        run(
            &mut doc,
            &plan(Model::Cmyk, Some(blend)),
            &Limits::default(),
        )
        .unwrap_or_else(|e| panic!("non-isolated {blend:?}: {e}"));
    }
}

/// П1в, п. 2 (Т13): нетронутый DeviceCMYK под `OP true` и `OPM 1` в группе, которую
/// `Replace` делает DeviceCMYK, — `grpopm`; под CIE-группой CMYK ≠ P — `grpdev`; группа
/// DeviceCMYK — ни того, ни другого.
#[test]
fn replace_reports_grpopm_and_grpdev() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let content = b"/G0 gs 0 0 0 1 k 0 0 1 1 re f";
    let res = "/Resources << /ExtGState << /G0 << /OP true /OPM 1 >> >> >>";
    let mut doc = one(
        &format!("/Group << /S /Transparency /CS [/ICCBased 5 0 R] >> {res}"),
        content,
        vec![icc(PSO, 4)],
    );
    let report = run(&mut doc, &replace, &Limits::default()).expect("PSO group");
    assert_eq!(report.groups.opm_places.len(), 1, "{report}");
    assert_eq!(report.groups.dev_places.len(), 1, "{report}");
    let mut doc = one(
        &format!("/Group << /S /Transparency /CS /DeviceCMYK >> {res}"),
        content,
        vec![],
    );
    let report = run(&mut doc, &replace, &Limits::default()).expect("DeviceCMYK group");
    assert!(report.groups.opm_places.is_empty() && report.groups.dev_places.is_empty());
}

/// П1в, п. 3: форма без вызова (`lexical.rs`) с `/Group` — по значению `blend`, как у
/// прохода: `None` — отказ, `Replace` — `/CS`, `KeepContent` — форма прежняя, `Keep` —
/// Т6 (а) по цепочке групп обхода.
#[test]
fn uncalled_form_group_by_blend() {
    let unused = |group: &str| {
        one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"",
            vec![form(group, RGB_FILL), icc(PSO, 4)],
        )
    };
    let rgb = "/I true /CS /DeviceRGB";
    refused(
        "uncalled None",
        unused(rgb),
        &plan(Model::Cmyk, None),
        code::GROUP_SPACE,
        "group /CS",
        "obj 5 0",
    );
    let mut doc = unused(rgb);
    run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::Replace)),
        &Limits::default(),
    )
    .expect("uncalled Replace");
    assert_eq!(body(&doc, 5), ("DeviceCMYK".to_string(), false));
    assert!(names(&doc, 5).contains(&b"k".to_vec()), "перевод формы");
    let mut doc = unused(rgb);
    let report = run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::KeepContent)),
        &Limits::default(),
    )
    .expect("uncalled KeepContent");
    assert!(names(&doc, 5).contains(&b"rg".to_vec()), "форма в области");
    assert_eq!(report.groups.keep_content, 1);
    refused(
        "uncalled Keep under PSO",
        unused("/I true /CS [/ICCBased 6 0 R]"),
        &plan(Model::Cmyk, Some(Blend::Keep)),
        code::GROUP_SPACE,
        "Keep: CIE group",
        "obj 5 0",
    );
    // Без `/I` — без пространства (бриф П1в, п. 1): `Keep` переводит.
    let mut doc = unused("/CS [/ICCBased 6 0 R]");
    run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::Keep)),
        &Limits::default(),
    )
    .expect("uncalled Keep without /I");
    assert!(names(&doc, 5).contains(&b"k".to_vec()));
}

/// П1в, п. 1 (табл. 145): вид аннотации рисуется в пространстве группы страницы — область
/// `KeepContent` группы страницы его включает; при группе = цели вид переводится.
#[test]
fn keep_content_page_area_includes_annotation_appearance() {
    let keep = plan(Model::Cmyk, Some(Blend::KeepContent));
    let annotated = |group: &str| {
        one(
            &format!("/Group << /S /Transparency /CS {group} >> /Annots [5 0 R]"),
            b"",
            vec![
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /N 6 0 R >> >>"
                    .to_vec(),
                stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", RGB_FILL),
            ],
        )
    };
    let mut doc = annotated("/DeviceRGB");
    run(&mut doc, &keep, &Limits::default()).expect("page area");
    assert!(names(&doc, 6).contains(&b"rg".to_vec()), "вид в области");
    let mut doc = annotated("/DeviceCMYK");
    run(&mut doc, &keep, &Limits::default()).expect("target page group");
    assert!(names(&doc, 6).contains(&b"k".to_vec()), "вид вне области");
}

/// П1в, п. 1 (табл. 145): вид аннотации DeviceRGB под группой страницы ICC CMYK ≠ P —
/// `Keep` отказывает (перевод под CIE-группой ≠ цели), `KeepContent` оставляет вид байт в
/// байт (область группы страницы), `Replace` переводит.
#[test]
fn annotation_appearance_under_cie_page_group() {
    let annotated = || {
        one(
            "/Group << /S /Transparency /CS [/ICCBased 7 0 R] >> /Annots [5 0 R]",
            b"",
            vec![
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /N 6 0 R >> >>"
                    .to_vec(),
                stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", RGB_FILL),
                icc(PSO, 4),
            ],
        )
    };
    refused(
        "Keep",
        annotated(),
        &plan(Model::Cmyk, Some(Blend::Keep)),
        code::GROUP_SPACE,
        "Keep: CIE group /CS ≠ destination",
        "obj 6 0 ",
    );
    let appearance = |doc: &Document| {
        doc.get(ifpdf_model::ObjId { num: 6, r#gen: 0 })
            .ok()
            .flatten()
            .map(|p| format!("{:?}", p.body))
    };
    let mut doc = annotated();
    let before = appearance(&doc);
    run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::KeepContent)),
        &Limits::default(),
    )
    .expect("KeepContent");
    assert_eq!(appearance(&doc), before, "KeepContent: вид байт в байт");
    let mut doc = annotated();
    run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::Replace)),
        &Limits::default(),
    )
    .expect("Replace");
    assert!(
        names(&doc, 6).contains(&b"k".to_vec()),
        "Replace: вид переведён"
    );
}

/// `n` форм с группой `/CS /DeviceRGB` одна в другой (5, 6, …), в последней — `RGB_FILL`;
/// `called` — страница и формы вызывают следующую, иначе формы только в ресурсах (потоки без
/// вызовов).
fn nested(n: usize, called: bool) -> Document {
    let call: &[u8] = if called { b"/F Do" } else { b"" };
    let rest = (0..n)
        .map(|i| {
            let (resources, content) = if i + 1 < n {
                (
                    format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i),
                    call,
                )
            } else {
                (String::new(), RGB_FILL)
            };
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
                     /Group << /S /Transparency /I true /CS /DeviceRGB >> {resources}"
                ),
                content,
            )
        })
        .collect();
    one("/Resources << /XObject << /F 5 0 R >> >>", call, rest)
}

/// Бомба вложения (бриф П1в, «Бомбы»): при `depth` 8 семь форм с группой одна в другой — без
/// отказа, десять — `pdf.limit`, байты прежние; так же у потоков без вызовов.
#[test]
fn nested_groups_bounded_by_depth() {
    let mut limits = Limits::default();
    limits.depth = 8;
    let plan = plan(Model::Cmyk, Some(Blend::Keep));
    for called in [true, false] {
        let mut doc = nested(7, called);
        let report =
            run(&mut doc, &plan, &limits).unwrap_or_else(|e| panic!("7 форм, вызов {called}: {e}"));
        assert_eq!(report.groups.kept, 7, "вызов {called}");
        let mut doc = nested(10, called);
        let before = saved(&doc);
        let error = run(&mut doc, &plan, &limits).expect_err("10 форм");
        assert_eq!(error.code, code::LIMIT, "вызов {called}: {error}");
        assert_eq!(saved(&doc), before, "вызов {called}: документ изменён");
    }
}
