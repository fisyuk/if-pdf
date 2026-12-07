//! Editing the page content (brief S1-26, R10–R15): the operator scanner, the taken resource names,
//! the content isolation. The document is read before the transaction (`&Document`); the edits go
//! in one `Document::edit_pages`. Underlay and overlay are a product (`pdfe-overlay`, brief S1-51,
//! D2): the isolation plan ([`plan_pages`]), the writing helpers, the scanner of a foreign buffer
//! ([`scan_buffer`]) and the resource names ([`CATEGORIES`], [`category_key`], [`resolve`],
//! [`resolve_dict`]) are open to it.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Category, Dict, Document, Error, ErrorKind, ObjId, Object, Page, Resources, Stream, Value,
};

use crate::content::Content;
use crate::events::StreamRef;
use crate::read::Reads;
use crate::space::{Node, device, parse};

pub mod annots;
mod names;
mod place;
mod rewrite;
mod scan;

pub use names::taken_names;
pub use place::{Isolated, LEAD, PREFIX, PagePlan, check_pages, isolate, part, plan_pages, spread};
pub use rewrite::{Prepared, Rewrite, Rewritten, Scope};
pub use scan::{Inline, NameUse, OpRecord, Scan};

/// The resource categories (Table 33) and their keys in `/Resources`.
pub const CATEGORIES: [(Category, &[u8]); 7] = [
    (Category::ExtGState, b"ExtGState"),
    (Category::ColorSpace, b"ColorSpace"),
    (Category::Pattern, b"Pattern"),
    (Category::Shading, b"Shading"),
    (Category::XObject, b"XObject"),
    (Category::Font, b"Font"),
    (Category::Properties, b"Properties"),
];

/// The category key in `/Resources`.
pub fn category_key(category: Category) -> &'static [u8] {
    CATEGORIES
        .iter()
        .find(|(each, _)| *each == category)
        .map_or(&b""[..], |(_, key)| *key)
}

/// The page content scanner (R10): the `/Contents` parts are joined with LF, the places are by
/// parts; the components of a named colour space of an inline image come from the page's effective
/// `/Resources`.
pub fn scan(doc: &Document, page: &Page<'_>) -> Result<Scan, Error> {
    let limits = limits(doc);
    let mut budget = Budget::new(limits.decoded);
    let content = page_content(doc, page, &mut budget)?;
    let steps = Steps::new();
    let frame = Frame::page(page, &steps);
    let lookup = Lookup::Frame(&frame);
    let space = |object: &Object| inline_components(doc, &lookup, object);
    Ok(scan::scan_content(&content, &limits.operands, &space))
}

/// The scanner of a foreign buffer (brief S1-51, D2): the content `content` outside a document with
/// its resource dictionary `resources`, as [`scan`] does; the components of a named colour space of
/// an inline image come from `/ColorSpace` in `resources` (if absent, not found), the parse limits
/// are the document's. The places are those of a stream without a number (`StreamRef::Object` 0 0).
pub fn scan_buffer(doc: &Document, content: &[u8], resources: &Dict) -> Scan {
    let limits = limits(doc);
    let content = Content::single(content.into(), StreamRef::Object(ObjId::new(0, 0)));
    let lookup = Lookup::Dict(resources);
    let space = |object: &Object| inline_components(doc, &lookup, object);
    scan::scan_content(&content, &limits.operands, &space)
}

/// Whose stream [`operators`] reads.
#[derive(Clone, Copy)]
pub enum OpTarget<'p, 'd> {
    /// The parts of the page's `/Contents` joined with LF (as in [`scan`]); the places are by
    /// parts.
    Page(&'p Page<'d>),
    /// The stream of an object (a form, a pattern cell, a Type 3 glyph, an annotation appearance):
    /// the components of a named colour space of an inline image come from its own `/Resources`.
    Stream(ObjId),
}

/// The operators of a stream in order (brief S1-43, R12): the name, the operands and the place; `BI
/// … EI` is one entry with the dictionary and the tail. The tokens and the ends of inline images
/// are as in [`scan`] and [`Rewrite`]; the decompression budget is `Limits::decoded`. A stream with
/// a truncated token is `Unsupported` (an edit by span does not accept it).
pub fn operators(doc: &Document, target: OpTarget<'_, '_>) -> Result<Vec<OpRecord>, Error> {
    let mut records = Vec::new();
    each_operator(doc, target, &mut |record| {
        records.push(record);
        true
    })?;
    Ok(records)
}

/// The same as [`operators`], without the vector of entries (diff review of S1-43 part 2, A-C5):
/// each entry is given to `visit` in order, memory does not grow with the number of operators.
/// `visit` returned `false`: the pass is stopped, the result is `Ok` (the caller knows the reason).
/// A truncated token is seen only at the end of the stream: the entries before it are already
/// given, the result is `Unsupported`, as for [`operators`].
pub fn each_operator(
    doc: &Document,
    target: OpTarget<'_, '_>,
    visit: &mut dyn FnMut(OpRecord) -> bool,
) -> Result<(), Error> {
    let limits = limits(doc);
    let mut budget = Budget::new(limits.decoded);
    let steps = Steps::new();
    let (content, frame, id) = match target {
        OpTarget::Page(page) => (
            page_content(doc, page, &mut budget)?,
            Frame::page(page, &steps),
            page.id(),
        ),
        OpTarget::Stream(id) => {
            let parsed = doc.get(id)?.ok_or_else(|| Error {
                kind: ErrorKind::Argument,
                message: format!("no object {}", id.num),
                object: Some(id),
                offset: None,
            })?;
            let Body::Stream(stream) = &parsed.body else {
                return Err(Error {
                    kind: ErrorKind::Argument,
                    message: format!("object {} is not a stream", id.num),
                    object: Some(id),
                    offset: None,
                });
            };
            let bytes = budget.decode(doc, stream, id)?;
            let own = match doc.value(id)? {
                Some(value) => Resources::of(doc, &value)?.value,
                None => None,
            };
            (
                Content::single(bytes, StreamRef::Object(id)),
                Frame::alone(own, &steps),
                Some(id),
            )
        }
    };
    let lookup = Lookup::Frame(&frame);
    let space = |object: &Object| inline_components(doc, &lookup, object);
    let (broken, stopped) = scan::records(&content, &limits.operands, &space, visit);
    if stopped {
        return Ok(());
    }
    steps.check()?;
    if broken {
        return Err(Error {
            kind: ErrorKind::Unsupported,
            message: "stream ends with a truncated token: edit by span is not supported".into(),
            object: id,
            offset: None,
        });
    }
    Ok(())
}

/// Пределы правки: пределы разбора — документа (`Store::limits`, с ними он открыт),
/// бюджет распаковки — `crate::Limits::default().decoded` (у документа его нет).
pub(crate) fn limits(doc: &Document) -> crate::Limits {
    crate::Limits {
        operands: *doc.store().limits(),
        ..crate::Limits::default()
    }
}

/// Бюджет распаковки (`Limits::decoded`): на страницу (план изоляции, `taken_names`) или
/// на поток (`Rewrite`), как у интерпретатора — на прогон страницы.
pub(crate) struct Budget {
    left: usize,
    what: &'static str,
}

impl Budget {
    pub(crate) fn new(total: usize) -> Budget {
        Budget {
            left: total,
            what: "edit decompression",
        }
    }

    /// Бюджет повторного чтения потоков, которые вызов уже читал (ответы поиска у
    /// вызывающих другие): общий на вызов.
    pub(crate) fn repeats(total: usize) -> Budget {
        Budget {
            left: total,
            what: "edit call shared-stream re-read",
        }
    }

    /// Распакованные данные потока; сверх бюджета — `Limit`.
    pub(crate) fn decode(
        &mut self,
        doc: &Document,
        stream: &Stream,
        id: ObjId,
    ) -> Result<Arc<[u8]>, Error> {
        let mut work = Work::new(self.left);
        let mut bytes = Vec::new();
        doc.decode(stream, self.left, &mut work, |block| {
            bytes.extend_from_slice(block)
        })
        .map_err(|error| Error {
            object: error.object.or(Some(id)),
            ..error
        })?;
        self.charge(bytes.len(), Some(id))?;
        Ok(bytes.into())
    }

    /// Списать `bytes` байт; сверх бюджета — `Limit`.
    pub(crate) fn charge(&mut self, bytes: usize, id: Option<ObjId>) -> Result<(), Error> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| Error {
            kind: ErrorKind::Limit,
            message: format!("{} limit exceeded", self.what),
            object: id,
            offset: None,
        })?;
        Ok(())
    }
}

/// Части `/Contents` страницы одним потоком (как у интерпретатора).
pub(crate) fn page_content(
    doc: &Document,
    page: &Page<'_>,
    budget: &mut Budget,
) -> Result<Content, Error> {
    let parts = page.contents()?.value;
    let page_id = page.id().unwrap_or(ObjId::new(0, 0));
    let mut decoded = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        let id = part.id().unwrap_or_else(|| part.holder());
        let Some(stream) = part.stream() else {
            return Err(Error {
                kind: ErrorKind::Malformed,
                message: "/Contents part is not a stream".into(),
                object: Some(id),
                offset: None,
            });
        };
        let bytes = budget.decode(doc, stream, id)?;
        decoded.push((
            bytes,
            StreamRef::Contents {
                part: index as u32,
                id,
            },
        ));
    }
    Ok(Content::joined(decoded, StreamRef::Object(page_id)))
}

/// The value by reference (the object body); a direct one as it is; a stream is `None`, an absent
/// value and `null` are `None`.
pub fn resolve(doc: &Document, object: &Object) -> Result<Option<Object>, Error> {
    match object {
        Object::Ref(id) => match doc.get(*id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Null)) | None | Some(Body::Stream(_)) => Ok(None),
            Some(Body::Object(object)) => Ok(Some(object.clone())),
        },
        Object::Null => Ok(None),
        other => Ok(Some(other.clone())),
    }
}

/// A dictionary by reference or a direct one; anything else is `None`.
pub fn resolve_dict(doc: &Document, object: &Object) -> Result<Option<Dict>, Error> {
    Ok(match resolve(doc, object)? {
        Some(Object::Dict(dict)) => Some(dict),
        _ => None,
    })
}

/// Где ищется имя `/CS` встроенного изображения.
pub(crate) enum Lookup<'a> {
    /// Кадр потока в документе и его вызывающие (страница, форма, узор, ...).
    Frame(&'a Frame<'a>),
    /// Словарь ресурсов вне документа (чужой буфер, [`scan_buffer`]); нет ресурсов —
    /// пустой.
    Dict(&'a Dict),
}

/// Шагов поиска имени у вызывающих на вызов правки (ревью безопасности посадки 2,
/// п. 4): шаг — один кадр цепочки, найденное запоминается на каждом пройденном кадре,
/// так что шаги тратятся только на новые пары (кадр, имя). Сверх — `Limit`. 2^22 —
/// около 1,5 с худшего случая (бомба A7 `lookups_through_a_deep_chain`: 2^24 — 5,7 с).
const STEPS: u64 = 1 << 22;

/// Счётчик шагов поиска [`STEPS`] вызова: общий у всех кадров вызова.
pub(crate) struct Steps {
    left: Cell<u64>,
    over: Cell<bool>,
}

impl Steps {
    pub(crate) fn new() -> Rc<Steps> {
        Rc::new(Steps {
            left: Cell::new(STEPS),
            over: Cell::new(false),
        })
    }

    fn take(&self) -> bool {
        match self.left.get().checked_sub(1) {
            Some(left) => {
                self.left.set(left);
                true
            }
            None => {
                self.over.set(true);
                false
            }
        }
    }

    /// Шаги кончились: проход, где поиск оборвался, недостоверен — `Limit`.
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.over.get() {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "step limit exceeded in the search for a colour space name in the calling streams ({STEPS} per edit call)"
                ),
            ));
        }
        Ok(())
    }
}

/// Кадр вызова потока для поиска имени ресурса, как у интерпретатора (`ops.rs`,
/// `resolve`; решение 2026-11-28): свои `/Resources` потока; у привязанного кадра
/// (ячейка узора, глиф Type 3, группа мягкой маски, вид аннотации) и у формы без своих
/// `/Resources` (ISO 32000-2 §7.8.3; решение 2026-12-05, посадка Ц6 S1-50, Т4) — сразу
/// ресурсы страницы; затем вызывающие от ближнего к странице, за привязанным вызывающим
/// или формой без своих — ресурсы страницы. Кадр страницы — без вызывающего, его ресурсы —
/// ресурсы страницы.
///
/// Глубина цепочки — не больше `Limits::depth` интерпретатора (вложенность областей),
/// сверх — `Limit`; освобождение цепочки — без рекурсии (ревью безопасности посадки 2,
/// п. 3).
pub(crate) struct Frame<'a> {
    pub(crate) resources: Option<Resources<'a>>,
    bound: bool,
    caller: Option<Rc<Frame<'a>>>,
    /// Кадр страницы цепочки (`None` — это он сам).
    root: Option<Rc<Frame<'a>>>,
    depth: usize,
    steps: Rc<Steps>,
    /// Итог поиска от этого кадра вниз (свои, страница у привязанного, вызывающие) по
    /// имени: каждый кадр проходится для имени один раз.
    memo: RefCell<BTreeMap<Vec<u8>, Option<Value>>>,
    /// Поиск имени ушёл дальше своих ресурсов: итог прохода зависит от вызывающих.
    pub(crate) borrowed: Cell<bool>,
}

impl Drop for Frame<'_> {
    /// Цепочка вызывающих освобождается циклом: длинная цепочка не исчерпает стек.
    fn drop(&mut self) {
        let mut next = self.caller.take();
        while let Some(frame) = next {
            next = match Rc::try_unwrap(frame) {
                Ok(mut frame) => frame.caller.take(),
                Err(_) => None,
            };
        }
    }
}

impl<'a> Frame<'a> {
    /// Кадр страницы; `steps` — счётчик шагов вызова.
    pub(crate) fn page(page: &Page<'a>, steps: &Rc<Steps>) -> Frame<'a> {
        Frame::alone(Some(page.resources().clone()), steps)
    }

    /// Кадр без вызывающих с ресурсами `resources`: страница или поток, недостижимый со
    /// страниц (правка по span).
    pub(crate) fn alone(resources: Option<Resources<'a>>, steps: &Rc<Steps>) -> Frame<'a> {
        Frame {
            resources,
            bound: false,
            caller: None,
            root: None,
            depth: 0,
            steps: Rc::clone(steps),
            memo: RefCell::new(BTreeMap::new()),
            borrowed: Cell::new(false),
        }
    }

    /// Кадр потока со своими ресурсами `resources` (нет своих — `None`), вызванного из
    /// `caller`; глубже `limits.depth` — `Limit`.
    pub(crate) fn called(
        resources: Option<Resources<'a>>,
        bound: bool,
        caller: &Rc<Frame<'a>>,
        limits: &crate::Limits,
    ) -> Result<Frame<'a>, Error> {
        let depth = caller.depth + 1;
        if depth > limits.depth {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "nesting of streams from the page deeper than {} (Limits::depth)",
                    limits.depth
                ),
            ));
        }
        let root = match &caller.root {
            Some(root) => Rc::clone(root),
            None => Rc::clone(caller),
        };
        Ok(Frame {
            resources,
            bound,
            caller: Some(Rc::clone(caller)),
            root: Some(root),
            depth,
            steps: Rc::clone(&caller.steps),
            memo: RefCell::new(BTreeMap::new()),
            borrowed: Cell::new(false),
        })
    }

    /// Ищет ли кадр сразу за своими ресурсами у страницы: привязанный кадр и форма без
    /// своих `/Resources` (Т4 посадки Ц6 S1-50).
    fn takes_page(&self) -> bool {
        self.bound || self.resources.is_none()
    }

    /// Ресурс `/ColorSpace` по имени в своих ресурсах кадра; ошибка чтения — `Err`.
    fn own(&self, name: &[u8]) -> Result<Option<Value>, Error> {
        match &self.resources {
            Some(resources) => Ok(resources.lookup(Category::ColorSpace, name)?.value),
            None => Ok(None),
        }
    }

    /// Ресурс `/ColorSpace` по имени: свои ресурсы, затем по цепочке вызова. Ушёл дальше
    /// своих — признак [`Frame::borrowed`]; ошибка чтения или кончились шаги — `None`.
    fn find(&self, name: &[u8]) -> Option<Value> {
        if let Some(found) = self.own(name).ok()? {
            return Some(found);
        }
        // Кадр страницы: вызывающих нет.
        let caller = self.caller.as_deref()?;
        self.borrowed.set(true);
        if self.takes_page()
            && let Some(root) = &self.root
            && let Some(found) = root.own(name).ok()?
        {
            return Some(found);
        }
        caller.chain(name)
    }

    /// Итог поиска от этого кадра вниз: свои, у привязанного — страница, затем
    /// вызывающие. Цикл по цепочке; итог запоминается на каждом пройденном кадре.
    fn chain(&self, name: &[u8]) -> Option<Value> {
        let mut path: Vec<&Frame<'a>> = Vec::new();
        let mut at = Some(self);
        let mut answer = None;
        while let Some(frame) = at {
            if let Some(known) = frame.memo.borrow().get(name) {
                answer = known.clone();
                break;
            }
            if !self.steps.take() {
                return None;
            }
            path.push(frame);
            if let Some(found) = frame.own(name).ok()? {
                answer = Some(found);
                break;
            }
            if frame.takes_page()
                && let Some(root) = &frame.root
                && let Some(found) = root.own(name).ok()?
            {
                answer = Some(found);
                break;
            }
            at = frame.caller.as_deref();
        }
        for frame in path {
            frame
                .memo
                .borrow_mut()
                .insert(name.to_vec(), answer.clone());
        }
        answer
    }
}

/// Чтение объектов документа для разбора пространства (`space::parse`).
struct DocReads<'d>(&'d Document);

impl Reads for DocReads<'_> {
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        self.0.value(id)
    }
}

/// Компоненты пространства `/CS` встроенного изображения — как у интерпретатора
/// (`ops.rs`, `inline_image`): `/I` и `/Indexed` именем — отказ; имя устройства и
/// сокращение — устройство; иное имя — ресурс `/ColorSpace` по цепочке кадров
/// ([`Frame`]; разбор `space::parse` значения файла); массив — разбор встроенного. Отказ
/// разбора — `None`.
pub(crate) fn inline_components(
    doc: &Document,
    lookup: &Lookup<'_>,
    object: &Object,
) -> Option<usize> {
    let mut reads = DocReads(doc);
    let node = match object {
        Object::Name(name) => {
            if matches!(name.as_bytes(), b"I" | b"Indexed") {
                return None;
            }
            if let Some(space) = device(name.as_bytes(), true) {
                return Some(space.components());
            }
            match lookup {
                Lookup::Frame(frame) => {
                    let value = frame.find(name.as_bytes())?;
                    Node::File(crate::read::resolve(&mut reads, value).ok()??)
                }
                Lookup::Dict(dict) => {
                    let spaces = resolve_dict(doc, dict.get(b"ColorSpace")?).ok()??;
                    match spaces.get(name.as_bytes())? {
                        Object::Ref(id) => Node::File(doc.value(*id).ok()??),
                        other => Node::Inline(other.clone()),
                    }
                }
            }
        }
        other => Node::Inline(other.clone()),
    };
    let space = parse(&mut reads, node, 0).ok()?.ok()?;
    Some(space.components())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{Frame, Steps};

    /// Цепочка из миллиона кадров освобождается без рекурсии (ревью безопасности
    /// посадки 2, п. 3): рекурсивное освобождение исчерпало бы стек потока теста.
    #[test]
    fn long_chain_drops_without_recursion() {
        let steps = Steps::new();
        let limits = crate::Limits {
            depth: usize::MAX,
            ..crate::Limits::default()
        };
        let mut frame = Rc::new(Frame::alone(None, &steps));
        for _ in 0..1_000_000 {
            frame = Rc::new(Frame::called(None, false, &frame, &limits).unwrap());
        }
        assert_eq!(frame.depth, 1_000_000);
        drop(frame);
    }
}
