//! S1-59 П3: шаг сведения в `run` (бриф П3, «Проверки» 1–7). Синтетика 72 dpi, тест растра
//! (проверка 2) — ещё и 150. P — `ISOcoated_v2_bas.ICC`; «цвет» — CMYK на P с `bpc: true`
//! (как режим gs), «сведение» — `Flatten` режима gs (Т17: `Render`, 32 компоненты).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_color::{Intent, Profiles};
use ifpdf_content::edit::annots::{Annotations as AnnotationPlan, Purpose, Types};
use ifpdf_cos::testing::{document, stream_object};
use ifpdf_flatten::{Annotations, Color, Flatten};
use ifpdf_model::{Body, Bytes, Dict, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{BlackPaint, ColorTarget, Limits, Model, Plan, Report, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn p() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

fn sources() -> Sources {
    Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        p(),
    )
}

/// Цвет: CMYK на P, BPC как в режиме gs (иначе Р4 (6)).
fn colors() -> ColorTarget {
    let mut target = ColorTarget::new(p(), sources());
    target.bpc = true;
    target
}

/// Сведение режима gs (Т17) при `dpi`.
fn flatten_at(dpi: u32) -> Flatten {
    let sources = sources();
    Flatten {
        dpi,
        color: Color {
            gray: sources.gray,
            rgb: sources.rgb,
            output: p(),
        },
        annotations: Annotations::Render,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 32,
    }
}

fn plan(colors: Option<ColorTarget>, flatten: Option<Flatten>) -> Plan {
    let mut plan = Plan::default();
    plan.colors = colors;
    plan.flatten = flatten;
    plan
}

fn obj(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

fn open(objects: &[Vec<u8>]) -> Document {
    Document::open(Bytes::from(document(objects)), &OpenLimits::default()).expect("open")
}

/// Запись после сведения (Т11).
fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions {
        strip_unreachable: true,
        ..SaveOptions::default()
    })
    .expect("save")
    .bytes
    .to_vec()
}

fn reopened(doc: &Document) -> Document {
    Document::open(Bytes::from(saved(doc)), &OpenLimits::default()).expect("reopen")
}

fn id(num: u32) -> ObjId {
    ObjId::new(num, 0)
}

/// Состояние `/G` с `ca 0.5` — объект 5 в [`page_doc`].
const ALPHA: &str = "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>";
/// Процесс, затем прозрачный прямоугольник.
const PAINT: &str = "0.2 0.4 0 0 k 0 0 100 100 re f /G gs 1 0 0 rg 10 10 50 50 re f";
/// Непрозрачное содержимое.
const OPAQUE: &str = "0.2 0.4 0 0 k 0 0 100 100 re f";

/// Одна страница 100×100: каталог 1, дерево 2, страница 3 (`page` — доп. ключи;
/// `/Resources` — `/ExtGState << /G 5 0 R >>` и `resources`), содержимое 4, `ALPHA` — 5,
/// `rest` — с 6.
fn page_doc(page: &str, resources: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> {resources} >> {page} >>"
        )
        .into_bytes(),
        stream_object(content.as_bytes(), ""),
        obj(ALPHA),
    ];
    objects.extend(rest);
    objects
}

/// Плашка `/SA` под прозрачностью (растр DeviceN, П1б).
fn spot_doc() -> Vec<Vec<u8>> {
    page_doc(
        "",
        "/ColorSpace << /SA 6 0 R >>",
        "0.2 0.4 0 0 k 0 0 100 100 re f /G gs /SA cs 1 scn 10 10 50 50 re f",
        vec![obj(
            "[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>]",
        )],
    )
}

/// Нарисованная печатная разметка на сводимой странице (`Render`, П2).
fn markup_doc() -> Vec<Vec<u8>> {
    page_doc(
        "/Annots [6 0 R]",
        "",
        PAINT,
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N 7 0 R >> >>"),
            stream_object(
                b"0 0 1 0 k 0 0 20 20 re f",
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
            ),
        ],
    )
}

/// Только нейтрализация (П1а): `/G` в ресурсах не рисует.
fn neutral_doc() -> Vec<Vec<u8>> {
    page_doc("", "", OPAQUE, Vec::new())
}

/// Сводимая страница с `/PieceInfo` без `/LastModified`.
fn piece_doc() -> Vec<Vec<u8>> {
    page_doc(
        "/PieceInfo << /App << /LastModified (D:20200101000000Z) /Private 1 >> >>",
        "",
        PAINT,
        Vec::new(),
    )
}

fn ok(objects: &[Vec<u8>], plan: &Plan) -> (Report, Document) {
    let mut doc = open(objects);
    let report = run(&mut doc, plan, &Limits::default()).expect("run");
    (report, doc)
}

/// Отказ `run`; документ после отказа побайтно прежний.
fn refused(objects: &[Vec<u8>], plan: &Plan) -> ifpdf_transform::Error {
    let mut doc = open(objects);
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err("отказ");
    assert_eq!(saved(&doc), before, "{error}: документ прежний");
    error
}

fn parsed(doc: &Document, id: ObjId) -> Body {
    doc.get(id)
        .expect("чтение")
        .expect("объект есть")
        .body
        .clone()
}

fn page_dict(doc: &Document, number: usize) -> Dict {
    doc.page(number)
        .expect("страница")
        .expect("страница читается")
        .dict()
        .clone()
}

/// Значение с разрешёнными ссылками (поток — словарь и данные).
fn resolved(doc: &Document, value: &Object, depth: usize) -> String {
    assert!(depth < 32, "глубина");
    match value {
        Object::Ref(target) => match parsed(doc, *target) {
            Body::Object(object) => resolved(doc, &object, depth + 1),
            Body::Stream(stream) => format!(
                "stream {} {:?}",
                resolved(doc, &Object::Dict(stream.dict.clone()), depth + 1),
                &stream.data[..]
            ),
        },
        Object::Dict(dict) => {
            let items: Vec<String> = dict
                .iter()
                .map(|(key, value)| {
                    format!(
                        "/{} {}",
                        String::from_utf8_lossy(key.as_bytes()),
                        resolved(doc, value, depth + 1)
                    )
                })
                .collect();
            format!("<< {} >>", items.join(" "))
        }
        Object::Array(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|item| resolved(doc, item, depth + 1))
                .collect();
            format!("[{}]", items.join(" "))
        }
        other => format!("{other:?}"),
    }
}

/// Данные потоков `/Contents` страницы по порядку.
fn contents(doc: &Document, number: usize) -> Vec<Vec<u8>> {
    let refs = match page_dict(doc, number).get(b"Contents") {
        Some(Object::Ref(target)) => vec![*target],
        Some(Object::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Object::Ref(target) => Some(*target),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    refs.into_iter()
        .map(|target| match parsed(doc, target) {
            Body::Stream(stream) => stream.data.to_vec(),
            Body::Object(_) => panic!("содержимое — поток"),
        })
        .collect()
}

/// Изображения растра сведения: словарь с разрешёнными ссылками и данные потока.
fn rasters(doc: &Document, report: &Report) -> Vec<(String, Vec<u8>)> {
    report
        .flatten
        .as_ref()
        .expect("Report::flatten")
        .images
        .iter()
        .map(|image| match parsed(doc, *image) {
            Body::Stream(stream) => (
                resolved(doc, &Object::Dict(stream.dict.clone()), 0),
                stream.data.to_vec(),
            ),
            Body::Object(_) => panic!("изображение — поток"),
        })
        .collect()
}

/// Ключи прозрачности ISO 15930-4 §6.16 и `/CA`, `/ca`, `/BM` словарей аннотаций во всём,
/// что достижимо со страниц (кроме `/Group` словаря страницы, Т2): копия
/// `tests/common::residual` `ifpdf-flatten` (бриф П3, проверка 2 (б)).
fn residual(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut stack: Vec<(String, Object)> = Vec::new();
    for number in 1..=doc.page_count() {
        let page = doc
            .page(number)
            .expect("страница")
            .expect("страница читается");
        stack.push((format!("стр. {number}"), Object::Dict(page.dict().clone())));
        stack.push((
            format!("ресурсы стр. {number}"),
            Object::Dict(page.resources().dict().clone()),
        ));
    }
    while let Some((at, object)) = stack.pop() {
        match object {
            Object::Ref(target) => {
                if !seen.insert(target) {
                    continue;
                }
                let Some(parsed) = doc.get(target).expect("чтение") else {
                    continue;
                };
                let place = format!("{} {}", target.num, target.r#gen);
                match &parsed.body {
                    Body::Object(object) => stack.push((place, object.clone())),
                    Body::Stream(stream) => stack.push((place, Object::Dict(stream.dict.clone()))),
                }
            }
            Object::Dict(dict) => {
                let page = dict.get(b"Type").and_then(Object::as_name) == Some(b"Page");
                for key in [&b"CA"[..], b"ca"] {
                    if let Some(value) = dict.get(key)
                        && number(value).is_some_and(|value| value != 1.0)
                    {
                        out.push(format!("{at}: /{}", String::from_utf8_lossy(key)));
                    }
                }
                if let Some(blend) = dict.get(b"BM")
                    && !matches!(blend.as_name(), Some(b"Normal" | b"Compatible"))
                {
                    out.push(format!("{at}: /BM"));
                }
                if let Some(mask) = dict.get(b"SMask")
                    && mask.as_name() != Some(b"None")
                {
                    out.push(format!("{at}: /SMask"));
                }
                if let Some(flag) = dict.get(b"SMaskInData")
                    && number(flag) != Some(0.0)
                {
                    out.push(format!("{at}: /SMaskInData"));
                }
                if !page
                    && let Some(group) = dict.get(b"Group")
                    && group_transparency(doc, group)
                {
                    out.push(format!("{at}: /Group /S /Transparency"));
                }
                for (_, value) in dict.iter() {
                    stack.push((at.clone(), value.clone()));
                }
            }
            Object::Array(items) => {
                for item in items {
                    stack.push((at.clone(), item));
                }
            }
            _ => {}
        }
    }
    out.sort();
    out
}

fn group_transparency(doc: &Document, group: &Object) -> bool {
    let dict = match group {
        Object::Dict(dict) => dict.clone(),
        Object::Ref(target) => match doc.get(*target).expect("чтение").as_deref() {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => dict.clone(),
                _ => return false,
            },
            None => return false,
        },
        _ => return false,
    };
    dict.get(b"S").and_then(Object::as_name) == Some(b"Transparency")
}

fn number(value: &Object) -> Option<f64> {
    match value {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Проверка 1: `run` только со сведением побайтно равен `flatten`; сводимой странице с `/PieceInfo`
/// ставится `/LastModified` (ISO 32000-2 §7.7.3.3, табл. 31).
#[test]
fn run_with_flatten_alone_is_flatten() {
    let flatten = flatten_at(72);
    for (name, objects) in [
        ("spot", spot_doc()),
        ("markup", markup_doc()),
        ("neutral", neutral_doc()),
        ("piece", piece_doc()),
    ] {
        let (report, doc) = ok(&objects, &plan(None, Some(flatten.clone())));
        let mut alone = open(&objects);
        let expected = ifpdf_flatten::flatten(
            &mut alone,
            &flatten,
            &ifpdf_flatten::Limits::for_dpi(flatten.dpi),
        )
        .expect("flatten");
        assert_eq!(report.flatten.as_ref(), Some(&expected), "{name}");
        assert_eq!(saved(&doc), saved(&alone), "{name}");
    }
    let (_, doc) = ok(&piece_doc(), &plan(None, Some(flatten)));
    assert!(
        page_dict(&reopened(&doc), 1).get(b"LastModified").is_some(),
        "/LastModified сводимой страницы с /PieceInfo"
    );
}

/// Две страницы: общий косвенный `/Resources` (остаточный `/G`, `/ColorSpace` с ICCBased,
/// форма), страница 1 сводится, страница 2 — RGB без прозрачности.
fn two_pages() -> Vec<Vec<u8>> {
    vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources 5 0 R >>",
        ),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 7 0 R /Resources 5 0 R >>",
        ),
        obj(
            "<< /ExtGState << /G 8 0 R >> /ColorSpace << /CS0 [/ICCBased 9 0 R] >> \
             /XObject << /Fm 10 0 R >> >>",
        ),
        stream_object(b"/G gs 1 0 0 rg 10 10 50 50 re f /Fm Do", ""),
        stream_object(
            b"0 0 1 rg 20 20 30 30 re f /CS0 cs 0 1 0 sc 0 0 10 10 re f /Fm Do",
            "",
        ),
        obj(ALPHA),
        stream_object(&sources().rgb, "/N 3"),
        stream_object(
            b"0 1 0 rg 0 0 10 10 re f",
            "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << >>",
        ),
    ]
}

/// Проверка 2: Цвет и сведение: растр как у одного сведения, остаточных ключей нет, страница 2 и
/// форма как у одного цвета, страница 1 — только растр, копий её содержимого нет.
#[test]
fn colors_and_flatten() {
    let objects = two_pages();
    let (color_report, color_only) = ok(&objects, &plan(Some(colors()), None));
    assert!(color_report.resources > 0, "цвет пишет запись /ColorSpace");
    for dpi in [72, 150] {
        let flatten = flatten_at(dpi);
        let (report, doc) = ok(&objects, &plan(Some(colors()), Some(flatten.clone())));
        let (flat_report, flat_only) = ok(&objects, &plan(None, Some(flatten)));
        let flat = report.flatten.as_ref().expect("Report::flatten");
        assert_eq!(flat.pages.len(), 1, "{dpi}");
        assert_eq!(flat.pages[0].page, 0);
        // (а)
        assert_eq!(
            rasters(&doc, &report),
            rasters(&flat_only, &flat_report),
            "{dpi}"
        );
        // (б)
        assert_eq!(residual(&doc), Vec::<String>::new(), "{dpi}");
        assert_eq!(residual(&reopened(&doc)), Vec::<String>::new(), "{dpi}");
        // (в)
        assert_eq!(contents(&doc, 2), contents(&color_only, 2), "{dpi}");
        assert_eq!(parsed(&doc, id(10)), parsed(&color_only, id(10)), "{dpi}");
        // (г)
        let page = page_dict(&doc, 1);
        assert!(page.get(b"Group").is_none());
        let resources = match page.get(b"Resources") {
            Some(Object::Dict(dict)) => dict.clone(),
            other => panic!("прямой /Resources: {other:?}"),
        };
        let keys: Vec<&[u8]> = resources.iter().map(|(key, _)| key.as_bytes()).collect();
        assert_eq!(keys, vec![&b"XObject"[..]]);
        let images: Vec<Object> = match resources.get(b"XObject") {
            Some(Object::Dict(dict)) => dict.iter().map(|(_, value)| value.clone()).collect(),
            other => panic!("/XObject: {other:?}"),
        };
        assert_eq!(images, vec![Object::Ref(flat.images[0])]);
        assert!(matches!(page.get(b"Contents"), Some(Object::Ref(_))));
        assert_eq!(contents(&doc, 1), contents(&flat_only, 1), "{dpi}");
        // (д)
        let out = reopened(&doc);
        let gone = [
            b"/G gs 1 0 0 rg 10 10 50 50 re f /Fm Do".to_vec(),
            contents(&color_only, 1).concat(),
        ];
        for num in 1..out.store().next_id().num {
            if let Some(parsed) = out.get(id(num)).expect("чтение")
                && let Body::Stream(stream) = &parsed.body
            {
                assert!(
                    !gone.contains(&stream.data.to_vec()),
                    "{dpi}: копия содержимого страницы 1 — объект {num}"
                );
            }
        }
    }
}

/// Две страницы со своими ресурсами и группой `group1` / `group2`: страница 1 сводится.
fn grouped(group1: &str, group2: &str) -> Vec<Vec<u8>> {
    vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources << /ExtGState << /G 7 0 R >> >> /Group {group1} >>"
        )
        .into_bytes(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R \
             /Resources << >> /Group {group2} >>"
        )
        .into_bytes(),
        stream_object(b"/G gs 1 0 0 rg 10 10 50 50 re f", ""),
        stream_object(b"0 0 1 rg 20 20 30 30 re f", ""),
        obj(ALPHA),
    ]
}

const GROUP_CMYK: &str = "<< /S /Transparency /CS /DeviceCMYK >>";

/// Проверка 3: Группа страницы: со сводимой снята, у несводимой — как у одного цвета; группа RGB
/// сводимой страницы — отказ цвета (Р3).
#[test]
fn page_group() {
    let objects = grouped(GROUP_CMYK, GROUP_CMYK);
    let (_, color_only) = ok(&objects, &plan(Some(colors()), None));
    let (_, doc) = ok(&objects, &plan(Some(colors()), Some(flatten_at(72))));
    assert!(page_dict(&doc, 1).get(b"Group").is_none());
    let group = |doc: &Document| {
        resolved(
            doc,
            page_dict(doc, 2).get(b"Group").expect("/Group страницы 2"),
            0,
        )
    };
    assert_eq!(group(&doc), group(&color_only));

    // A flattened page with an RGB group: colors alone refuse it (`blend: None` —
    // `transform.group_space`, S1-52 П1в, п. 2); with flatten the raster replaces the
    // page's content, so the colors pass skips it (S1-52 П1д–П3, decision 5): no refusal,
    // the group is gone, the replaced content stream keeps its bytes, page 2 is as with
    // colors alone on a file whose page 1 has a CMYK group.
    let objects = grouped("<< /S /Transparency /CS /DeviceRGB >>", GROUP_CMYK);
    let error = refused(&objects, &plan(Some(colors()), None));
    assert_eq!(error.code, code::GROUP_SPACE, "{error}");
    assert!(error.places.contains(&"page 1".to_string()), "{error:?}");
    let (_, doc) = ok(&objects, &plan(Some(colors()), Some(flatten_at(72))));
    assert!(page_dict(&doc, 1).get(b"Group").is_none());
    assert_eq!(parsed(&doc, id(5)), parsed(&open(&objects), id(5)));
    assert_eq!(parsed(&doc, id(6)), parsed(&color_only, id(6)));
    assert_ne!(parsed(&doc, id(6)), parsed(&open(&objects), id(6)));
}

/// Сводимая страница с нарисованной аннотацией: вид — RGB и ICCBased `/CS0`; `own` —
/// у вида свой `/Resources`, иначе `/CS0` — из ресурсов страницы.
fn kept(own: bool) -> Vec<Vec<u8>> {
    let view = b"1 0 0 rg 0 0 10 10 re f /CS0 cs 0 1 0 sc 0 0 5 5 re f";
    let (page_space, view_dict) = if own {
        (
            "",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
             /Resources << /ColorSpace << /CS0 [/ICCBased 8 0 R] >> >>",
        )
    } else {
        (
            "/ColorSpace << /CS0 [/ICCBased 8 0 R] >>",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
        )
    };
    page_doc(
        "/Annots [6 0 R]",
        page_space,
        PAINT,
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N 7 0 R >> >>"),
            stream_object(view, view_dict),
            stream_object(&sources().rgb, "/N 3"),
        ],
    )
}

/// Проверка 4: `Keep` на сводимой странице: вид — как у одного цвета, аннотация осталась; имена
/// вида без своего `/Resources` в новом `/Resources` страницы — те же значения.
#[test]
fn kept_annotation_on_flattened_page() {
    let mut flatten = flatten_at(72);
    flatten.annotations = Annotations::Keep;
    for own in [true, false] {
        let objects = kept(own);
        let color_alone = run(
            &mut open(&objects),
            &plan(Some(colors()), None),
            &Limits::default(),
        );
        let Ok(_) = color_alone else {
            let error = refused(&objects, &plan(Some(colors()), Some(flatten.clone())));
            assert_eq!(Err(error), color_alone, "{own}: отказ как у одного цвета");
            continue;
        };
        let (_, color_only) = ok(&objects, &plan(Some(colors()), None));
        let (report, doc) = ok(&objects, &plan(Some(colors()), Some(flatten.clone())));
        assert_eq!(report.flatten.as_ref().map(|f| f.pages.len()), Some(1));
        assert_eq!(parsed(&doc, id(7)), parsed(&color_only, id(7)), "{own}");
        assert_eq!(
            page_dict(&doc, 1).get(b"Annots"),
            Some(&Object::Array(vec![Object::Ref(id(6))]))
        );
        if !own {
            let space = |doc: &Document| {
                let page = doc.page(1).expect("страница").expect("страница читается");
                let resources = page.resources().dict().clone();
                let spaces = resources.get(b"ColorSpace").expect("/ColorSpace").clone();
                let spaces = match spaces {
                    Object::Ref(target) => match parsed(doc, target) {
                        Body::Object(Object::Dict(dict)) => dict,
                        other => panic!("{other:?}"),
                    },
                    Object::Dict(dict) => dict,
                    other => panic!("{other:?}"),
                };
                resolved(doc, spaces.get(b"CS0").expect("/CS0"), 0)
            };
            assert_eq!(space(&doc), space(&color_only));
        }
    }
}

fn black() -> BlackPaint {
    let sources = sources();
    BlackPaint {
        text: true,
        vector: true,
        threshold_l: 90.0,
        threshold_c: 3.0,
        sources: Arc::new(Profiles::new(sources.gray, sources.rgb, p(), p())),
    }
}

/// Аннотации: оставить подтипы `keep`, остальные снять (без впечатывания).
fn annotations(keep: Types) -> AnnotationPlan {
    AnnotationPlan {
        keep,
        stamp: Types::None,
        purpose: Purpose::Print,
    }
}

/// Проверка 5: Отказы сочетаний Р4 (1)–(6): код, документ прежний; (1), (4)–(6) без сводимых
/// страниц — успех. (5) — любой непустой шаг аннотаций (по «Стыку» с S1-57, п. 3): пустой
/// шаг на сводимой странице — успех.
#[test]
fn combinations_are_refused() {
    let flat = page_doc("", "", PAINT, Vec::new());
    let neutral = neutral_doc();
    let flatten = flatten_at(72);

    // (1)
    let mut with_black = plan(Some(colors()), Some(flatten.clone()));
    with_black.black = Some(black());
    let mut black_alone = plan(None, Some(flatten.clone()));
    black_alone.black = Some(black());
    // (4)
    let mut target = colors();
    target.override_embedded = true;
    let override_embedded = plan(Some(target), Some(flatten.clone()));
    // (6)
    let mut target = colors();
    target.intent = Some(Intent::Perceptual);
    let intent = plan(Some(target), Some(flatten.clone()));
    let mut target = colors();
    target.bpc = false;
    let no_bpc = plan(Some(target), Some(flatten.clone()));
    for (name, plan) in [
        ("black", &with_black),
        ("black alone", &black_alone),
        ("override_embedded", &override_embedded),
        ("intent", &intent),
        ("bpc", &no_bpc),
    ] {
        let error = refused(&flat, plan);
        assert_eq!(error.code, code::NOT_READY, "{name}: {error}");
        let (report, _) = ok(&neutral, plan);
        let flatten = report.flatten.expect("Report::flatten");
        assert!(
            flatten.pages.is_empty() && !flatten.neutralized.is_empty(),
            "{name}"
        );
    }

    // (5): снять аннотацию — шаг непуст; оставить все — шаг пуст.
    let mut drop_all = plan(None, Some(flatten.clone()));
    drop_all.annotations = Some(annotations(Types::None));
    let mut keep_all = plan(None, Some(flatten.clone()));
    keep_all.annotations = Some(annotations(Types::All));
    let error = refused(&markup_doc(), &drop_all);
    assert_eq!(error.code, code::NOT_READY, "annotations: {error}");
    let (report, _) = ok(&markup_doc(), &keep_all);
    let annotated = report.annotations.expect("Report::annotations");
    assert!(annotated.dropped.is_empty(), "{annotated:?}");
    assert!(!report.flatten.expect("Report::flatten").pages.is_empty());
    let neutral_annotated = page_doc(
        "/Annots [6 0 R]",
        "",
        OPAQUE,
        vec![obj(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 >>",
        )],
    );
    let (report, _) = ok(&neutral_annotated, &drop_all);
    let annotated = report.annotations.expect("Report::annotations");
    assert_eq!(
        annotated.dropped.values().sum::<usize>(),
        1,
        "{annotated:?}"
    );
    let flatten_report = report.flatten.expect("Report::flatten");
    assert!(
        flatten_report.pages.is_empty() && !flatten_report.neutralized.is_empty(),
        "annotations"
    );

    // (2)
    let mut target = ColorTarget::new(profile("ifpdf-color/profiles/sGrey-v4.icc"), sources());
    target.model = Model::Gray;
    target.bpc = true;
    for objects in [&flat, &neutral] {
        let error = refused(objects, &plan(Some(target.clone()), Some(flatten.clone())));
        assert_eq!(error.code, code::NOT_READY, "{error}");
    }

    // (3)
    let other = profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    for key in ["output", "gray", "rgb"] {
        let mut flatten = flatten.clone();
        match key {
            "output" => flatten.color.output = other.clone(),
            "gray" => flatten.color.gray = sources().rgb,
            _ => flatten.color.rgb = sources().gray,
        }
        for objects in [&flat, &neutral] {
            let error = refused(objects, &plan(Some(colors()), Some(flatten.clone())));
            assert_eq!(error.code, code::DESTINATION, "{key}: {error}");
        }
    }
}

/// Проверка 6: Ошибка сведения доходит до `run` с кодом и местом. Текст — как у самого
/// сведения, один раз; причины страниц, отличные от текста, — через `; page N: …` (ревью
/// диффа П3, F2).
#[test]
fn flatten_error_reaches_run() {
    let mut flatten = flatten_at(72);
    flatten.max_channels = 4;
    let error = refused(&spot_doc(), &plan(None, Some(flatten.clone())));
    assert_eq!(error.code, ifpdf_flatten::error::SPOTS, "{error}");
    assert!(error.places.contains(&"page 1".to_string()), "{error:?}");

    let limits = ifpdf_flatten::Limits::for_dpi(flatten.dpi);
    let direct = ifpdf_flatten::flatten(&mut open(&spot_doc()), &flatten, &limits)
        .expect_err("отказ сведения");
    assert_eq!(error.code, direct.code, "{error}");
    assert_eq!(
        error.message.matches(direct.text.as_str()).count(),
        1,
        "{error}"
    );
    for (page, reason) in &direct.pages {
        if *reason != direct.text {
            let part = format!("; page {}: {reason}", u64::from(*page) + 1);
            assert!(error.message.contains(&part), "{error}");
        }
    }
}

/// Проверка 7: `Report::flatten` и признак `strip_unreachable`.
#[test]
fn report_of_flatten() {
    let flat = page_doc("", "", PAINT, Vec::new());
    let (report, doc) = ok(&flat, &plan(Some(colors()), Some(flatten_at(72))));
    let flatten = report.flatten.as_ref().expect("Report::flatten");
    assert_eq!(flatten.pages.len(), 1);
    assert_eq!(flatten.pages[0].page, 0);
    assert_eq!(flatten.images.len(), 1);
    assert!(matches!(parsed(&doc, flatten.images[0]), Body::Stream(_)));
    let shown = report.to_string();
    let line = format!(
        "flatten pages={} neutralized={} dropped_annotations={} images={}",
        flatten.pages.len(),
        flatten.neutralized.len(),
        flatten.dropped_annotations.len(),
        flatten.images.len()
    );
    assert!(shown.contains(&line), "{shown}");
    assert_eq!(report.removed_refs, 0);
    assert!(report.strip_unreachable());

    let opaque = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>"),
        stream_object(b"1 0 0 rg 0 0 10 10 re f", ""),
    ];
    let (report, _) = ok(&opaque, &plan(Some(colors()), Some(flatten_at(72))));
    assert_eq!(report.flatten, Some(ifpdf_flatten::Report::default()));
    assert!(!report.strip_unreachable());
    let (report, _) = ok(&flat, &plan(Some(colors()), None));
    assert_eq!(report.flatten, None);
    assert!(!report.to_string().contains("flatten pages="), "{report}");
}
