//! Общее тестов `ifpdf-text-paths` (бриф S1-55, Р10): синтетика `cases.txt`, страницы
//! случая, пластины `ifpdf-render` и отношение «сдвиг края» E(r).
#![allow(dead_code)]

use std::path::PathBuf;

use ifpdf_model::{Body, Bytes, Dict, Document, Limits, Name, ObjId, Object, Put};
use ifpdf_render::{Options, Samples, render};

/// Пластина: имя, отсчёты 8 бит, ширина, высота.
pub type Plate = (String, Vec<u8>, usize, usize);

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Случай `cases.txt`: имя, первая страница (с 1), число страниц.
#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub first: usize,
    pub pages: usize,
}

/// Случаи по порядку строк `cases.txt` (страницы — подряд, как пишет скрипт фикстуры).
pub fn cases() -> Vec<Case> {
    let text = std::fs::read_to_string(fixture("cases.txt")).unwrap();
    let mut first = 1;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(4, '|');
        let name = parts.next().unwrap().to_string();
        let pages: usize = parts.next().unwrap().parse().unwrap();
        out.push(Case { name, first, pages });
        first += pages;
    }
    out
}

pub fn case(name: &str) -> Case {
    cases().into_iter().find(|c| c.name == name).unwrap()
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

/// Документ `file` только со страницами случая `name` (`Document::remove_pages`: объекты
/// прочих страниц остаются недостижимыми во входе). `/AcroForm` каталога держит виджет
/// случая `annot-shared` (вид `/D` с текстом — неисполненный держатель, Р7): у прочих
/// случаев он снимается, иначе шрифт этого виджета остался бы достижимым в их выходе
/// (решение 5 координатора, `review.md`, остановка П1 на шаге 6).
pub fn only(file: &str, name: &str) -> Document {
    only_many(file, &[name])
}

/// Как [`only`], страницы нескольких случаев (по порядку страниц входа).
pub fn only_many(file: &str, names: &[&str]) -> Document {
    let bytes = std::fs::read(fixture(file)).unwrap();
    let mut doc = open(&bytes);
    let keep: Vec<std::ops::Range<usize>> = names
        .iter()
        .map(|n| {
            let c = case(n);
            c.first..c.first + c.pages
        })
        .collect();
    let drop: Vec<usize> = (1..=doc.page_count())
        .filter(|n| !keep.iter().any(|k| k.contains(n)))
        .collect();
    if !drop.is_empty() {
        doc.remove_pages(&drop).unwrap();
    }
    if !names.contains(&"annot-shared") && doc.catalog().contains_key(b"AcroForm") {
        edit_catalog(&mut doc, |d| {
            d.remove(b"AcroForm");
        });
    }
    doc
}

/// Номер каталога.
pub fn root(doc: &Document) -> ObjId {
    doc.store()
        .trailer()
        .get(b"Root")
        .unwrap()
        .as_ref_id()
        .unwrap()
}

/// Правка словаря каталога одной транзакцией.
pub fn edit_catalog(doc: &mut Document, f: impl FnOnce(&mut Dict)) {
    let root = root(doc);
    doc.batch(|batch| {
        batch.edit(root, |put| {
            if let Put::Object(Object::Dict(d)) = put {
                f(d);
            }
            Ok(())
        })
    })
    .unwrap();
}

/// Слой `L1` синтетики включается: `/OCProperties /D /OFF` — пустой массив.
pub fn layer_on(doc: &mut Document) {
    edit_catalog(doc, |d| {
        let Some(Object::Dict(oc)) = d.get(b"OCProperties") else {
            panic!("нет /OCProperties");
        };
        let mut oc = oc.clone();
        let Some(Object::Dict(dd)) = oc.get(b"D") else {
            panic!("нет /D");
        };
        let mut dd = dd.clone();
        dd.insert(Name::new("OFF"), Object::Array(Vec::new()));
        oc.insert(Name::new("D"), Object::Dict(dd));
        d.insert(Name::new("OCProperties"), Object::Dict(oc));
    });
}

/// Живые объекты документа: номера индекса файла (`Direct`, `Packed`) и новые.
pub fn live(doc: &Document) -> Vec<ObjId> {
    let mut out = std::collections::BTreeSet::new();
    if let Some(file) = doc.store().file() {
        for (n, e) in &file.index().entries {
            match e {
                ifpdf_cos::Entry::Direct { r#gen, .. } => {
                    out.insert(ObjId::new(*n, *r#gen));
                }
                ifpdf_cos::Entry::Packed { .. } => {
                    out.insert(ObjId::new(*n, 0));
                }
                _ => {}
            }
        }
    }
    out.into_iter()
        .filter(|id| doc.get(*id).ok().flatten().is_some())
        .collect()
}

/// Ссылки значения.
pub fn refs(o: &Object, out: &mut Vec<ObjId>) {
    match o {
        Object::Ref(r) => out.push(*r),
        Object::Array(a) => a.iter().for_each(|v| refs(v, out)),
        Object::Dict(d) => d.iter().for_each(|(_, v)| refs(v, out)),
        _ => {}
    }
}

/// Достижимое от трейлера (`/Root`, `/Info`).
pub fn reachable(doc: &Document) -> std::collections::BTreeSet<ObjId> {
    let mut seen = std::collections::BTreeSet::new();
    let mut stack = Vec::new();
    for key in [&b"Root"[..], b"Info"] {
        if let Some(v) = doc.store().trailer().get(key) {
            refs(v, &mut stack);
        }
    }
    while let Some(id) = stack.pop() {
        let Ok(Some(p)) = doc.get(id) else { continue };
        if !seen.insert(id) {
            continue;
        }
        match &p.body {
            Body::Object(o) => refs(o, &mut stack),
            Body::Stream(s) => s.dict.iter().for_each(|(_, v)| refs(v, &mut stack)),
        }
    }
    seen
}

/// Словарь объекта (словарь или словарь потока).
pub fn dict(doc: &Document, id: ObjId) -> Dict {
    match &doc.get(id).unwrap().unwrap().body {
        Body::Object(Object::Dict(d)) => d.clone(),
        Body::Stream(s) => s.dict.clone(),
        Body::Object(o) => panic!("не словарь: {o:?}"),
    }
}

/// Объекты шрифтов: словари `/Type /Font`, `/FontDescriptor`, потоки программ
/// (`/FontFile*` в дескрипторах).
pub fn font_objects(doc: &Document) -> usize {
    live(doc)
        .into_iter()
        .filter(|id| match &doc.get(*id).unwrap().unwrap().body {
            Body::Object(Object::Dict(d)) => matches!(
                d.get(b"Type").and_then(Object::as_name),
                Some(b"Font" | b"FontDescriptor")
            ),
            Body::Stream(s) => {
                s.dict.contains_key(b"Length1")
                    || matches!(
                        s.dict.get(b"Subtype").and_then(Object::as_name),
                        Some(b"Type1C" | b"CIDFontType0C" | b"OpenType")
                    )
            }
            _ => false,
        })
        .count()
}

/// Операторы потока (имена).
pub fn ops(doc: &Document, id: ObjId) -> Vec<Vec<u8>> {
    ifpdf_content::edit::operators(doc, ifpdf_content::edit::OpTarget::Stream(id))
        .unwrap()
        .into_iter()
        .map(|o| o.name)
        .collect()
}

/// Распакованные данные потока.
pub fn data(doc: &Document, id: ObjId) -> Vec<u8> {
    let Body::Stream(s) = &doc.get(id).unwrap().unwrap().body else {
        panic!("не поток");
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 28);
    doc.decode(s, 1 << 28, &mut work, |b| out.extend_from_slice(b))
        .unwrap();
    out
}

/// Потоки содержимого: части `/Contents` страниц и потоки форм и ячеек узоров.
pub fn content_streams(doc: &Document) -> Vec<ObjId> {
    let mut out = Vec::new();
    for id in live(doc) {
        let Body::Stream(s) = &doc.get(id).unwrap().unwrap().body else {
            continue;
        };
        let form = s.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Form");
        let pattern = s.dict.get(b"PatternType").is_some();
        if form || pattern {
            out.push(id);
        }
    }
    for n in 1..=doc.page_count() {
        let page = dict(doc, doc.page(n).unwrap().unwrap().id().unwrap());
        let mut r = Vec::new();
        if let Some(c) = page.get(b"Contents") {
            refs(c, &mut r);
        }
        out.extend(r);
    }
    out
}

/// Пластины страницы `page`: имя, отсчёты 8 бит, ширина, высота.
pub fn plates(doc: &Document, page: usize, dpi: u32) -> Vec<Plate> {
    try_plates(doc, page, dpi).unwrap()
}

/// Как [`plates`]; отказ рендера (`NotReady` — например, плитки R9) — текстом.
pub fn try_plates(doc: &Document, page: usize, dpi: u32) -> Result<Vec<Plate>, String> {
    let page = doc.page(page).unwrap().unwrap();
    let mut options = Options::default();
    options.dpi = dpi;
    let rendered = render(doc, &page, &options).map_err(|e| format!("{e:?}"))?;
    let (w, h) = (
        rendered.plates.width as usize,
        rendered.plates.height as usize,
    );
    Ok(rendered
        .plates
        .planes
        .iter()
        .map(|plane| {
            let Samples::U8(samples) = &plane.samples else {
                panic!("не 8 бит");
            };
            (
                String::from_utf8_lossy(plane.name.as_bytes()).into_owned(),
                samples.clone(),
                w,
                h,
            )
        })
        .collect())
}

/// «Сдвиг края» (S1-27 A7, `crates/ifpdf-draw/tests/text_plates.rs`, `shift`): число
/// отличных отсчётов и наибольшее расстояние Чебышёва до отсчёта того же значения в
/// другом растре (0 — равны; не нашлось в пределах 8 — 99).
pub fn shift(a: &[u8], b: &[u8], w: usize, h: usize) -> (usize, u32) {
    let (w, h) = (w as i64, h as i64);
    let at = |x: i64, y: i64| (y * w + x) as usize;
    let mut count = 0;
    let mut far = 0;
    for y in 0..h {
        for x in 0..w {
            let p = at(x, y);
            if a[p] == b[p] {
                continue;
            }
            count += 1;
            let reach = |from: &[u8], value: u8| {
                (1..=8)
                    .find(|r: &i64| {
                        (-r..=*r).any(|dy| {
                            (-r..=*r).any(|dx| {
                                let (nx, ny) = (x + dx, y + dy);
                                nx >= 0 && ny >= 0 && nx < w && ny < h && from[at(nx, ny)] == value
                            })
                        })
                    })
                    .unwrap_or(99)
            };
            far = far.max(reach(b, a[p]).max(reach(a, b[p])) as u32);
        }
    }
    (count, far)
}

/// E по всем пластинам двух страниц: наибольшее расстояние и число отличных отсчётов;
/// наборы пластин должны совпасть.
pub fn edge(a: &Document, pa: usize, b: &Document, pb: usize, dpi: u32) -> (u32, usize) {
    try_edge(a, pa, b, pb, dpi).unwrap()
}

/// Как [`edge`]; отказ рендера — текстом.
pub fn try_edge(
    a: &Document,
    pa: usize,
    b: &Document,
    pb: usize,
    dpi: u32,
) -> Result<(u32, usize), String> {
    let x = try_plates(a, pa, dpi)?;
    let y = try_plates(b, pb, dpi)?;
    let names = |p: &[Plate]| p.iter().map(|(n, ..)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&x), names(&y), "наборы пластин");
    let mut far = 0;
    let mut count = 0;
    for ((_, sa, w, h), (_, sb, ..)) in x.iter().zip(&y) {
        let (c, f) = shift(sa, sb, *w, *h);
        far = far.max(f);
        count += c;
    }
    Ok((far, count))
}

/// Закрашенных отсчётов на всех пластинах (не 0).
pub fn ink(doc: &Document, page: usize, dpi: u32) -> usize {
    plates(doc, page, dpi)
        .iter()
        .map(|(_, s, ..)| s.iter().filter(|v| **v != 0).count())
        .sum()
}
