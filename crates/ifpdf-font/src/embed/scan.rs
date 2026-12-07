//! Проход интерпретатора (цели, Т8) и обход документа от трейлера (обратные ссылки — Т7,
//! `/AcroForm /DR` — строка очереди 11, недостижимое — Т14, теги — Т5).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{Flow, Font, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_model::{Body, Document, ObjId, Object};

use super::Error;

/// Код строки Type0 до CMap: значение и длина в байтах.
pub(crate) type Raw = (u64, u8);

/// Шрифт, встреченный проходом: словарь и использованные коды (у Type0 — CID).
pub(crate) struct Seen {
    pub font: Arc<Font>,
    pub codes: BTreeSet<u32>,
    /// Type0: коды строки CID, первые на странице у своего `Arc<Font>` — по ним рендер
    /// выбирает глиф CID до конца страницы (`Fonts::cid_code`; бриф S1-58, П2, шаг 1).
    pub firsts: BTreeMap<u32, BTreeSet<Raw>>,
    /// Type0: все коды строки CID (`ToUnicode`, Т6).
    pub raws: BTreeMap<u32, BTreeSet<Raw>>,
}

/// Итог прохода: косвенные словари шрифтов по номеру и прямые словари.
#[derive(Default)]
pub(crate) struct Pass {
    pub fonts: BTreeMap<ObjId, Seen>,
    pub direct: Vec<Arc<Font>>,
}

struct Collect<'a> {
    pass: &'a mut Pass,
    /// CID, уже выбранные на текущей странице: (адрес `Arc<Font>`, CID) — память выбора
    /// рендера (`Fonts` на страницу, состояние по адресу шрифта).
    page: BTreeSet<(usize, u32)>,
}

impl Sink for Collect<'_> {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        // События текста идут и при `visible = false` (Т8).
        if let PaintKind::Text { font, glyphs } = &paint.kind {
            match font.value.id() {
                Some(id) => {
                    let seen = self.pass.fonts.entry(id).or_insert_with(|| Seen {
                        font: Arc::clone(font),
                        codes: BTreeSet::new(),
                        firsts: BTreeMap::new(),
                        raws: BTreeMap::new(),
                    });
                    seen.codes.extend(glyphs.iter().map(|g| g.code));
                    if !font.single_byte() {
                        let key = Arc::as_ptr(font) as *const () as usize;
                        for g in glyphs.iter() {
                            let raw = (g.raw, g.len);
                            if self.page.insert((key, g.code)) {
                                seen.firsts.entry(g.code).or_default().insert(raw);
                            }
                            seen.raws.entry(g.code).or_default().insert(raw);
                        }
                    }
                }
                None => {
                    if !self.pass.direct.iter().any(|f| Arc::ptr_eq(f, font)) {
                        self.pass.direct.push(Arc::clone(font));
                    }
                }
            }
        }
        Flow::Continue
    }
}

fn model_error(e: &ifpdf_model::Error) -> Error {
    let code = if e.kind == ifpdf_model::ErrorKind::Limit {
        super::LIMIT
    } else {
        super::PDF
    };
    Error::new(code, e.to_string(), Vec::new())
}

/// Проход по всем страницам с печатными аннотациями (Т8).
pub(crate) fn pass(doc: &Document, limits: &ifpdf_content::Limits) -> Result<Pass, Error> {
    let options = Options {
        limits: *limits,
        annotations: true,
        ..Options::default()
    };
    let interpreter = Interpreter::new(doc, options)
        .map_err(|e| model_error(&e))?
        .value;
    let mut pass = Pass::default();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page.map_err(|e| model_error(&e))?;
        let mut collect = Collect {
            pass: &mut pass,
            page: BTreeSet::new(),
        };
        interpreter
            .run(&page, &mut collect)
            .map_err(|e| model_error(&e))?;
    }
    Ok(pass)
}

/// Обход от трейлера: каждый косвенный объект — один раз.
#[derive(Default)]
pub(crate) struct Graph {
    /// Объект → объекты, чьи значения на него ссылаются.
    pub parents: BTreeMap<ObjId, BTreeSet<ObjId>>,
    /// Теги подмножеств имён `/BaseFont` и `/FontName` документа (Т5).
    pub tags: BTreeSet<[u8; 6]>,
}

fn refs(object: &Object, out: &mut BTreeSet<ObjId>, names: &mut Vec<Vec<u8>>) {
    match object {
        Object::Ref(id) => {
            out.insert(*id);
        }
        Object::Array(items) => items.iter().for_each(|o| refs(o, out, names)),
        Object::Dict(dict) => {
            for (key, value) in dict.iter() {
                if matches!(key.as_bytes(), b"BaseFont" | b"FontName")
                    && let Some(name) = value.as_name()
                {
                    names.push(name.to_vec());
                }
                refs(value, out, names);
            }
        }
        _ => {}
    }
}

pub(crate) fn walk(doc: &Document) -> Result<Graph, Error> {
    let mut graph = Graph::default();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut names = Vec::new();
    let mut start = BTreeSet::new();
    refs(
        &Object::Dict(doc.store().trailer().clone()),
        &mut start,
        &mut names,
    );
    let mut stack: Vec<ObjId> = start.into_iter().rev().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(parsed) = doc.get(id).map_err(|e| model_error(&e))? else {
            continue;
        };
        let mut children = BTreeSet::new();
        match &parsed.body {
            Body::Object(o) => refs(o, &mut children, &mut names),
            Body::Stream(s) => refs(&Object::Dict(s.dict.clone()), &mut children, &mut names),
        }
        for child in children.into_iter().rev() {
            graph.parents.entry(child).or_default().insert(id);
            if !seen.contains(&child) {
                stack.push(child);
            }
        }
    }
    for name in names {
        if ifpdf_content::substitute::subset_prefix(&name)
            && let Some(tag) = name.get(..6).and_then(|t| <[u8; 6]>::try_from(t).ok())
        {
            graph.tags.insert(tag);
        }
    }
    Ok(graph)
}

/// Значение по ссылке (одна ступень).
pub(crate) fn resolve(doc: &Document, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match &doc.get(*id).ok()??.body {
            Body::Object(o) => Some(o.clone()),
            Body::Stream(s) => Some(Object::Dict(s.dict.clone())),
        },
        other => Some(other.clone()),
    }
}

/// Словари шрифтов `/AcroForm /DR /Font` (строка очереди 11).
pub(crate) fn acroform(doc: &Document) -> BTreeSet<ObjId> {
    let font = || -> Option<BTreeSet<ObjId>> {
        let form = resolve(doc, doc.catalog().get(b"AcroForm")?)?;
        let dr = resolve(doc, form.as_dict()?.get(b"DR")?)?;
        let fonts = resolve(doc, dr.as_dict()?.get(b"Font")?)?;
        Some(
            fonts
                .as_dict()?
                .iter()
                .filter_map(|(_, v)| v.as_ref_id())
                .collect(),
        )
    };
    font().unwrap_or_default()
}
