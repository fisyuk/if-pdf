//! Помощники тестов `ifpdf-flatten` (бриф S1-59, П1а, «Проверки»): синтетика, параметры,
//! независимые проверки выхода (а′) и (б).
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_cos::testing::{document, stream_object};
use ifpdf_flatten::{Annotations, Color, Flatten, Limits, Report};
use ifpdf_model::{Body, Bytes, Document, ObjId, Object, SaveOptions};

/// Документ из тел объектов: каталог — объект 1.
pub fn open(objects: &[Vec<u8>]) -> Document {
    Document::open(
        Bytes::from(document(objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("синтетика открывается")
}

/// Одна страница 100×100: каталог 1 (`catalog` — доп. ключи), дерево 2, страница 3
/// (`page` — доп. ключи), содержимое 4, далее `rest` с номера 5.
pub fn single(catalog: &str, page: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    objects.extend(rest);
    objects
}

pub fn obj(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// Поток формы 40×40 с ресурсами `resources` и содержимым `content`.
pub fn form(resources: &str, content: &str) -> Vec<u8> {
    stream_object(
        content.as_bytes(),
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources {resources}"),
    )
}

pub fn limits() -> Limits {
    Limits {
        content: ifpdf_content::Limits::default(),
        walk: 1 << 20,
        bytes: u64::MAX,
        pixels: u64::MAX,
    }
}

/// Заголовок ICC с пространством данных CMYK (ICC.1 §7.2.6, байты 16…20): для проверки
/// цели вызова — растра в П1а нет.
pub fn cmyk_profile() -> Arc<[u8]> {
    let mut header = vec![0u8; 128];
    header[16..20].copy_from_slice(b"CMYK");
    header.into()
}

/// Профили набора `ifpdf-color` и второй CMYK-профиль (не встроенный) для «K остаётся K».
pub const GRAY: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");
pub const RGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
pub const COATED: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
pub const UNCOATED: &[u8] =
    include_bytes!("../../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");

/// Параметры сведения: 72 dpi, профили набора (P — встроенный CMYK), `Keep`, 8 компонент.
pub fn params() -> Flatten {
    Flatten {
        dpi: 72,
        color: Color {
            gray: Arc::from(GRAY),
            rgb: Arc::from(RGB),
            output: Arc::from(COATED),
        },
        annotations: Annotations::Keep,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 8,
    }
}

pub fn id(num: u32) -> ObjId {
    ObjId::new(num, 0)
}

/// Запись после сведения (Т11) и повторное открытие.
pub fn saved(doc: &Document) -> Document {
    let saved = doc
        .save(&SaveOptions {
            strip_unreachable: true,
            ..SaveOptions::default()
        })
        .expect("запись");
    Document::open(saved.bytes, &ifpdf_model::Limits::default()).expect("выход открывается")
}

/// Пластины всех страниц рендером по умолчанию (печатные аннотации рисуются).
pub fn plates(doc: &Document) -> Vec<ifpdf_render::Plates> {
    (1..=doc.page_count())
        .map(|number| {
            let page = doc
                .page(number)
                .expect("страница")
                .expect("страница читается");
            ifpdf_render::render(doc, &page, &ifpdf_render::Options::default())
                .expect("рендер")
                .plates
        })
        .collect()
}

/// Ключи прозрачности ISO 15930-4 §6.16 и `/CA`, `/ca`, `/BM` словарей аннотаций во всём,
/// что достижимо со страниц по любым ссылкам (кроме `/Group` словаря страницы, Т2):
/// независимо от обхода крейта — по всем словарям, без ролей.
pub fn residual(doc: &Document) -> Vec<String> {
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

/// `pages[].transparency` `ifpdf-info` по страницам.
pub fn info_transparency(doc: &Document) -> Vec<Option<bool>> {
    let report = ifpdf_info::info(doc, &ifpdf_info::Limits::default()).expect("ifpdf-info");
    report
        .data
        .pages
        .iter()
        .map(|page| page.transparency)
        .collect()
}

/// Изменённые объекты документа.
pub fn changed(doc: &Document) -> BTreeSet<ObjId> {
    doc.store().changed().collect()
}

/// Свести без сводимых страниц и проверить выход: (а′) рендер выхода = рендер исходника
/// побайтно; (б) ключей прозрачности нет, `ifpdf-info` — без прозрачности; изменены ровно
/// держатели `neutralized` и страницы снятых аннотаций — прочие объекты нетронуты;
/// держатели `neutralized` есть в выходе.
pub fn neutralized(objects: &[Vec<u8>]) -> (Report, Document) {
    let source = open(objects);
    let before = plates(&source);
    let mut doc = open(objects);
    let report = ifpdf_flatten::flatten(&mut doc, &params(), &limits()).expect("сведение");
    assert!(report.pages.is_empty(), "сводимых страниц нет");
    let mut expected: BTreeSet<ObjId> = report.neutralized.iter().map(|(id, _)| *id).collect();
    for dropped in &report.dropped_annotations {
        let page = doc
            .page(dropped.page as usize + 1)
            .expect("страница")
            .expect("страница читается");
        expected.insert(page.id().expect("косвенная страница"));
    }
    assert_eq!(changed(&doc), expected, "изменены ровно правленые объекты");
    let output = saved(&doc);
    for (holder, key) in &report.neutralized {
        assert!(
            output.get(*holder).expect("чтение").is_some(),
            "держатель {holder:?} ({key:?}) есть в выходе"
        );
    }
    assert_eq!(residual(&output), Vec::<String>::new(), "(б): ключей нет");
    // Ревью диффа П1а, М4: признак есть и он «нет» — `None` (признак не определён) не
    // проходит.
    assert!(
        info_transparency(&output).iter().all(|t| *t == Some(false)),
        "(б): ifpdf-info без прозрачности: {:?}",
        info_transparency(&output)
    );
    assert_eq!(plates(&output), before, "(а′): рендер побайтно прежний");
    (report, output)
}

/// Код отказа сведения.
pub fn refused(objects: &[Vec<u8>], flatten: &Flatten) -> ifpdf_flatten::Error {
    let mut doc = open(objects);
    let error = ifpdf_flatten::flatten(&mut doc, flatten, &limits()).expect_err("отказ");
    assert!(
        changed(&doc).is_empty(),
        "при отказе документ прежний (Т12)"
    );
    error
}

/// Параметры рендера сведения (П1б): пространство страницы (Т3), аннотации — при `Render`
/// (П2, проверка (а)), `unavailable` сведения по сортировке без повторов, профили с `cmyk`
/// = P (Т8). Обе стороны (а) рендерятся с ними.
pub fn sweep(flatten: &Flatten) -> ifpdf_render::Options {
    let mut options = ifpdf_render::Options::new(flatten.dpi);
    options.page_space = true;
    options.annotations = flatten.annotations == Annotations::Render;
    let unavailable: BTreeSet<Vec<u8>> = flatten
        .unavailable
        .iter()
        .map(|name| name.as_bytes().to_vec())
        .collect();
    options.unavailable = unavailable.into_iter().collect();
    options.profiles = ifpdf_render::Profiles::new(
        flatten.color.gray.clone(),
        flatten.color.rgb.clone(),
        flatten.color.output.clone(),
        flatten.color.output.clone(),
    );
    options
}

/// Пластины всех страниц с параметрами `options`.
pub fn plates_with(doc: &Document, options: &ifpdf_render::Options) -> Vec<ifpdf_render::Plates> {
    (1..=doc.page_count())
        .map(|number| {
            let page = doc
                .page(number)
                .expect("страница")
                .expect("страница читается");
            ifpdf_render::render(doc, &page, options)
                .expect("рендер")
                .plates
        })
        .collect()
}

/// (а): имена, порядок и отсчёты пластин побайтно, эквиваленты ±1 frac.
pub fn same_plates(before: &[ifpdf_render::Plates], after: &[ifpdf_render::Plates]) {
    assert_eq!(before.len(), after.len(), "страниц");
    for (page, (b, a)) in before.iter().zip(after).enumerate() {
        assert_eq!(
            (b.width, b.height),
            (a.width, a.height),
            "стр. {page}: размер"
        );
        let names = |p: &ifpdf_render::Plates| -> Vec<_> {
            p.planes.iter().map(|plane| plane.name.clone()).collect()
        };
        assert_eq!(names(b), names(a), "стр. {page}: имена и порядок пластин");
        for (pb, pa) in b.planes.iter().zip(&a.planes) {
            assert!(
                pb.samples == pa.samples,
                "стр. {page}: отсчёты пластины {:?}",
                pb.name
            );
            let (eb, ea) = (pb.equivalent.expect("экв."), pa.equivalent.expect("экв."));
            assert!(
                eb.iter().zip(ea).all(|(x, y)| x.abs_diff(y) <= 1),
                "стр. {page}: эквивалент {:?}: {eb:?} и {ea:?}",
                pb.name
            );
        }
    }
}

/// Изображения растра выхода: словарь и распакованные Flate данные (без предиктора).
pub fn raster_images(doc: &Document, report: &Report) -> Vec<(ifpdf_model::Dict, Vec<u8>)> {
    use std::io::Read as _;
    report
        .images
        .iter()
        .map(|id| {
            let parsed = doc.get(*id).expect("чтение").expect("изображение есть");
            let Body::Stream(stream) = &parsed.body else {
                panic!("изображение — поток");
            };
            let mut raw = Vec::new();
            flate2::read::ZlibDecoder::new(&stream.data[..])
                .read_to_end(&mut raw)
                .expect("Flate");
            (stream.dict.clone(), raw)
        })
        .collect()
}

/// Свести со сводимыми страницами и проверить выход: (а) на всех страницах, (б),
/// нетронутое (изменены только сведённые страницы, держатели `neutralized` и страницы
/// снятых аннотаций; прочие объекты входа — байт в байт), предиктор (байт фильтра каждой
/// строки — 2), версия входа.
pub fn flattened(objects: &[Vec<u8>], flatten: &Flatten) -> (Report, Document) {
    flattened_with(objects, flatten, &[])
}

/// [`flattened`], where the objects `also` may change too: holders of the links of the
/// annotations painted into the raster (П4: catalog, field nodes, `/Popup` parents).
pub fn flattened_with(objects: &[Vec<u8>], flatten: &Flatten, also: &[u32]) -> (Report, Document) {
    let source = open(objects);
    let options = sweep(flatten);
    let before = plates_with(&source, &options);
    let mut doc = open(objects);
    let report = ifpdf_flatten::flatten(&mut doc, flatten, &limits()).expect("сведение");
    assert!(!report.pages.is_empty(), "есть сведённые страницы");
    let mut allowed: BTreeSet<ObjId> = report.neutralized.iter().map(|(id, _)| *id).collect();
    allowed.extend(also.iter().map(|num| id(*num)));
    for number in report
        .pages
        .iter()
        .map(|p| p.page)
        .chain(report.dropped_annotations.iter().map(|d| d.page))
    {
        let page = source
            .page(number as usize + 1)
            .expect("страница")
            .expect("страница читается");
        allowed.insert(page.id().expect("косвенная страница"));
    }
    let next = source.store().next_id();
    for id in changed(&doc) {
        assert!(
            allowed.contains(&id) || id.num >= next.num,
            "объект входа {id:?} изменён"
        );
    }
    let output = saved(&doc);
    same_plates(&before, &plates_with(&output, &options));
    // П2, «без двойной печати»: на сведённых страницах выхода нет нарисованных аннотаций.
    if flatten.annotations == Annotations::Render {
        for page in &report.pages {
            let detection =
                ifpdf_flatten::detect(&output, page.page, &limits()).expect("обнаружение выхода");
            assert!(
                detection.annotations.iter().all(|a| !a.drawn),
                "стр. {}: нарисованная аннотация осталась (двойная печать)",
                page.page
            );
        }
    }
    assert_eq!(residual(&output), Vec::<String>::new(), "(б): ключей нет");
    assert!(
        info_transparency(&output).iter().all(|t| *t == Some(false)),
        "(б): ifpdf-info без прозрачности: {:?}",
        info_transparency(&output)
    );
    for (page, (dict, raw)) in report.pages.iter().zip(raster_images(&output, &report)) {
        let parms = dict
            .get(b"DecodeParms")
            .and_then(Object::as_dict)
            .expect("parms");
        let int = |key: &[u8]| match parms.get(key) {
            Some(Object::Int(v)) => *v,
            other => panic!("{other:?}"),
        };
        let n = 4 + page.spots.len();
        assert_eq!(int(b"Predictor"), 15);
        assert_eq!(int(b"Colors"), n as i64);
        assert_eq!(int(b"Columns"), i64::from(page.width));
        let stride = page.width as usize * n + 1;
        assert_eq!(raw.len(), stride * page.height as usize, "длина отсчётов");
        assert!(
            raw.chunks(stride).all(|row| row[0] == 2),
            "байт фильтра — 2"
        );
    }
    let header = |bytes: &[u8]| bytes[..8].to_vec();
    let saved_bytes = doc
        .save(&SaveOptions {
            strip_unreachable: true,
            ..SaveOptions::default()
        })
        .expect("запись")
        .bytes;
    assert_eq!(
        header(&saved_bytes),
        header(&document(objects)),
        "версия — как у входа"
    );
    (report, output)
}
