//! Занятые имена ресурсов страниц (бриф S1-26, Р12; решение 2026-11-28): имена
//! действующих `/Resources`, имена-операнды содержимого и имена, которые потоки,
//! достижимые со страницы, берут у неё — нет в собственных `/Resources` потока.
use std::cell::RefCell;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_model::{
    Body, Category, Dict, Document, Error, ErrorKind, Name, ObjId, Object, Page, Resources,
};

use super::scan::{Scan, scan_content};
use super::{
    Budget, CATEGORIES, Frame, Lookup, Steps, inline_components, limits, page_content, resolve,
    resolve_dict,
};
use crate::content::Content;
use crate::events::StreamRef;

/// Ответы поиска пространства встроенного изображения дальше своих ресурсов, которые
/// дал проход: имя `/CS` → число компонент (`None` — не нашлось, конец данных по `EI`).
/// Итог прохода годится для другого кадра, если там ответы те же.
type Answers = BTreeMap<Vec<u8>, Option<usize>>;

/// Итоги прохода потока с их ответами у вызывающих.
type Variants<'d> = Vec<(Reached<'d>, Answers)>;

/// Поток, достижимый со страницы: его имена без своего ресурса, потоки, до которых он
/// дотягивается своими `/Resources`, и сами эти ресурсы (ресурсы кадра его детей).
#[derive(Clone, Debug)]
struct Reached<'d> {
    borrowed: BTreeSet<(Category, Name)>,
    children: Vec<Child>,
    own: Option<Resources<'d>>,
}

/// Поток и держатель его собственных `/Resources`: сам поток (форма, узор, группа
/// маски, `/AP`) или шрифт Type 3 у процедуры глифа; `None` — держатель — прямой словарь
/// (своих ресурсов нет). `bound` — привязанный кадр интерпретатора (узор, глиф, группа
/// маски, вид аннотации): имя, которого нет в своих ресурсах, ищется сначала у страницы.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Child {
    pub(crate) id: ObjId,
    pub(crate) holder: Option<ObjId>,
    pub(crate) bound: bool,
}

/// The union of the taken names of the pages `pages` (numbers from 1). A number out of range is
/// `edit.argument`; a page that cannot be read gives its error. The decompression budget is per
/// page, the stream cache per call.
pub fn taken_names(doc: &Document, pages: &[usize]) -> Result<BTreeSet<(Category, Name)>, Error> {
    let mut walk = Taken::new(doc, pages)?;
    let mut taken = BTreeSet::new();
    for &number in pages {
        let page = doc.page(number).ok_or_else(|| {
            Error::new(
                ErrorKind::Argument,
                format!("page number {number} is outside 1..={}", doc.page_count()),
            )
        })??;
        let mut budget = Budget::new(walk.limits.decoded);
        taken.extend(walk.page(&page, None, &mut budget)?);
    }
    Ok(taken)
}

/// Проход сканера по содержимому страницы — то, что нужно правке: классы конца и
/// изоляции; имена — без повторов и без мест (`unknown` пуст).
fn compact(scan: &Scan) -> Scan {
    let mut seen = BTreeSet::new();
    Scan {
        names: scan
            .names
            .iter()
            .filter(|used| seen.insert((used.category, used.name.clone())))
            .cloned()
            .collect(),
        unknown: Vec::new(),
        ..scan.clone()
    }
}

/// Обход занятых имён страниц одного вызова (`taken_names`, план изоляции). Кеш на вызов (Р12;
/// ревью диффа посадки 2, п. 2; ревью безопасности посадки 2, п. 2):
/// - потоков `(поток, держатель)` — итог прохода с его ответами поиска у вызывающих
///   ([`Answers`]); у другого кадра итог берётся, если ответы те же, иначе поток
///   читается заново;
/// - содержимого страниц с общим набором частей `/Contents` (несколько страниц вызова) —
///   так же, по ответам у страницы;
/// - повторное чтение того, что вызов уже читал (ответы другие), — из общего бюджета
///   вызова `Limits::decoded`; первое — из бюджета страницы. Так поток, общий у многих
///   страниц, распаковывается один раз, а повторы ограничены.
pub(crate) struct Taken<'d> {
    doc: &'d Document,
    pub(crate) limits: crate::Limits,
    steps: Rc<Steps>,
    cache: BTreeMap<(ObjId, Option<ObjId>), Variants<'d>>,
    /// Наборы частей, которые стоят у нескольких страниц вызова, и их проходы.
    shared: BTreeMap<Vec<ObjId>, Vec<(Scan, Answers)>>,
    repeat: Budget,
}

impl<'d> Taken<'d> {
    /// Обход страниц `pages` (номера вне диапазона и нечитаемые страницы здесь
    /// пропускаются — их ошибку даёт обход страницы).
    pub(crate) fn new(doc: &'d Document, pages: &[usize]) -> Result<Taken<'d>, Error> {
        let limits = limits(doc);
        let mut count: BTreeMap<Vec<ObjId>, usize> = BTreeMap::new();
        for &number in pages {
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            let Ok(parts) = page.contents() else {
                continue;
            };
            let parts = parts_of(&parts.value);
            if !parts.is_empty() {
                *count.entry(parts).or_default() += 1;
            }
        }
        let shared = count
            .into_iter()
            .filter(|(_, pages)| *pages > 1)
            .map(|(parts, _)| (parts, Vec::new()))
            .collect();
        Ok(Taken {
            doc,
            limits,
            steps: Steps::new(),
            cache: BTreeMap::new(),
            shared,
            repeat: Budget::repeats(limits.decoded),
        })
    }

    /// Проход сканера по содержимому страницы `page` (кадр страницы); общий набор частей
    /// — из кеша вызова при тех же ответах. Распаковка — в бюджет `budget` страницы.
    pub(crate) fn content(&mut self, page: &Page<'d>, budget: &mut Budget) -> Result<Scan, Error> {
        let doc = self.doc;
        let frame = Frame::page(page, &self.steps);
        let parts = parts_of(&page.contents()?.value);
        if let Some(variants) = self.shared.get(&parts) {
            for (scan, answers) in variants {
                if same_answers(doc, &frame, answers) {
                    self.steps.check()?;
                    return Ok(scan.clone());
                }
            }
        }
        let content = page_content(doc, page, budget)?;
        let (scan, answers) = scan_in(doc, &content, &frame, &self.limits);
        self.steps.check()?;
        if let Some(variants) = self.shared.get_mut(&parts) {
            if !variants.is_empty() {
                self.repeat.charge(content.bytes.len(), None)?;
            }
            variants.push((compact(&scan), answers));
        }
        Ok(scan)
    }

    /// Занятые имена страницы `page`; `known` — уже готовый проход сканера по её
    /// содержимому (план изоляции сканирует его): второй раз оно не читается.
    /// Распаковка — в бюджет `budget` страницы.
    pub(crate) fn page(
        &mut self,
        page: &Page<'d>,
        known: Option<&Scan>,
        budget: &mut Budget,
    ) -> Result<BTreeSet<(Category, Name)>, Error> {
        let doc = self.doc;
        let mut taken = BTreeSet::new();
        let resources = page.resources().dict().clone();
        for (category, name) in dict_names(doc, &resources)? {
            taken.insert((category, name));
        }
        match known {
            Some(scan) => {
                taken.extend(scan.names.iter().map(|u| (u.category, u.name.clone())));
            }
            None => {
                let scan = self.content(page, budget)?;
                taken.extend(scan.names.into_iter().map(|u| (u.category, u.name)));
            }
        }
        // Обход достижимых потоков без рекурсии и без повторов на странице; у каждого —
        // кадр вызывающего (поиск имени пространства встроенного изображения).
        let page_frame = Rc::new(Frame::page(page, &self.steps));
        let mut stack: Vec<(Child, Rc<Frame<'d>>)> = children(doc, Some(page.resources()))?
            .into_iter()
            .chain(appearances(doc, page.dict())?)
            .map(|child| (child, Rc::clone(&page_frame)))
            .collect();
        let mut seen = BTreeSet::new();
        while let Some((child, caller)) = stack.pop() {
            if !seen.insert(child.id) {
                continue;
            }
            let key = (child.id, child.holder);
            let variants = self.cache.get(&key);
            let repeated = variants.is_some_and(|variants| !variants.is_empty());
            let mut hit = None;
            if let Some(variants) = variants {
                // Кадр для проверки ответов: свои ресурсы — те же, что у варианта.
                let own = variants
                    .first()
                    .and_then(|(reached, _)| reached.own.clone());
                let frame = Frame::called(own, child.bound, &caller, &self.limits)?;
                hit = variants
                    .iter()
                    .find(|(_, answers)| same_answers(doc, &frame, answers))
                    .map(|(reached, _)| (reached.clone(), frame));
                self.steps.check()?;
            }
            let (reached, frame) = match hit {
                Some(found) => found,
                None => {
                    let own = own_resources(doc, child.holder)?;
                    let frame = Frame::called(own, child.bound, &caller, &self.limits)?;
                    let repeat = repeated.then_some(&mut self.repeat);
                    let Some((reached, answers)) =
                        reach(doc, child, &frame, &self.limits, budget, repeat)?
                    else {
                        continue;
                    };
                    self.steps.check()?;
                    self.cache
                        .entry(key)
                        .or_default()
                        .push((reached.clone(), answers));
                    (reached, frame)
                }
            };
            taken.extend(reached.borrowed.iter().cloned());
            let frame = Rc::new(frame);
            stack.extend(reached.children.iter().map(|kid| (*kid, Rc::clone(&frame))));
        }
        Ok(taken)
    }
}

/// Номера частей `/Contents` (прямая часть — номер держателя).
fn parts_of(parts: &[ifpdf_model::Value]) -> Vec<ObjId> {
    parts
        .iter()
        .map(|part| part.id().unwrap_or_else(|| part.holder()))
        .collect()
}

/// Ответы `answers` в кадре `frame` те же.
fn same_answers(doc: &Document, frame: &Frame<'_>, answers: &Answers) -> bool {
    let lookup = Lookup::Frame(frame);
    answers.iter().all(|(name, components)| {
        inline_components(doc, &lookup, &Object::Name(Name::new(name.clone()))) == *components
    })
}

/// Проход сканера по `content` в кадре `frame` и ответы поиска у вызывающих.
fn scan_in(
    doc: &Document,
    content: &Content,
    frame: &Frame<'_>,
    limits: &crate::Limits,
) -> (Scan, Answers) {
    let answers = RefCell::new(Answers::new());
    let lookup = Lookup::Frame(frame);
    let space = |object: &Object| {
        let before = frame.borrowed.replace(false);
        let components = inline_components(doc, &lookup, object);
        if frame.borrowed.get()
            && let Object::Name(name) = object
        {
            answers
                .borrow_mut()
                .insert(name.as_bytes().to_vec(), components);
        }
        frame.borrowed.set(before || frame.borrowed.get());
        components
    };
    let scan = scan_content(content, &limits.operands, &space);
    (scan, answers.into_inner())
}

/// Свои `/Resources` держателя; нет держателя или ресурсов — `None`.
fn own_resources(doc: &Document, holder: Option<ObjId>) -> Result<Option<Resources<'_>>, Error> {
    Ok(match holder {
        Some(holder) => match doc.value(holder)? {
            Some(value) => Resources::of(doc, &value)?.value,
            None => None,
        },
        None => None,
    })
}

/// Имена ресурсов словаря `/Resources` по категориям.
fn dict_names(doc: &Document, resources: &Dict) -> Result<Vec<(Category, Name)>, Error> {
    let mut names = Vec::new();
    for (category, key) in CATEGORIES {
        let Some(value) = resources.get(key) else {
            continue;
        };
        if let Some(entries) = resolve_dict(doc, value)? {
            names.extend(entries.iter().map(|(name, _)| (category, name.clone())));
        }
    }
    Ok(names)
}

/// Поток `child` в кадре `frame`: сканер его данных, имена без своего ресурса, дети по
/// своим ресурсам, ответы поиска у вызывающих. Не поток — `None`. Распаковка — в бюджет
/// страницы `budget` и, если вызов этот поток уже читал, ещё в бюджет повторов `repeat`.
fn reach<'d>(
    doc: &'d Document,
    child: Child,
    frame: &Frame<'d>,
    limits: &crate::Limits,
    budget: &mut Budget,
    repeat: Option<&mut Budget>,
) -> Result<Option<(Reached<'d>, Answers)>, Error> {
    let Some(parsed) = doc.get(child.id)? else {
        return Ok(None);
    };
    let Body::Stream(stream) = &parsed.body else {
        return Ok(None);
    };
    let bytes = budget.decode(doc, stream, child.id)?;
    if let Some(repeat) = repeat {
        repeat.charge(bytes.len(), Some(child.id))?;
    }
    let content = Content::single(bytes, StreamRef::Object(child.id));
    // Пространство встроенного изображения: свои ресурсы, затем вызывающие (решение
    // 2026-11-28: имя берётся у вызывающих потоков, как у интерпретатора).
    let (scan, answers) = scan_in(doc, &content, frame, limits);
    let own = frame.resources.clone();
    let mut borrowed = BTreeSet::new();
    for used in scan.names {
        let present = match &own {
            Some(own) => own
                .lookup(used.category, used.name.as_bytes())?
                .value
                .is_some(),
            None => false,
        };
        if !present {
            borrowed.insert((used.category, used.name));
        }
    }
    let children = children(doc, own.as_ref())?;
    Ok(Some((
        Reached {
            borrowed,
            children,
            own,
        },
        answers,
    )))
}

/// Потоки, до которых дотягиваются ресурсы: формы `/XObject`, группы мягких масок
/// `/ExtGState … /SMask /G`, узорные заливки `/Pattern`, процедуры глифов Type 3 `/Font`.
fn children(doc: &Document, resources: Option<&Resources<'_>>) -> Result<Vec<Child>, Error> {
    let mut out = Vec::new();
    let Some(resources) = resources else {
        return Ok(out);
    };
    let resources = resources.dict();
    let entries = |key: &[u8]| -> Result<Vec<Object>, Error> {
        Ok(match resources.get(key) {
            Some(value) => resolve_dict(doc, value)?
                .map(|dict| dict.iter().map(|(_, value)| value.clone()).collect())
                .unwrap_or_default(),
            None => Vec::new(),
        })
    };
    for value in entries(b"XObject")? {
        if let Some(id) = value.as_ref_id()
            && stream_subtype(doc, id)?.as_deref() == Some(b"Form")
        {
            out.push(Child {
                id,
                holder: Some(id),
                bound: false,
            });
        }
    }
    for value in entries(b"Pattern")? {
        if let Some(id) = value.as_ref_id()
            && is_stream(doc, id)?
        {
            out.push(Child {
                id,
                holder: Some(id),
                bound: true,
            });
        }
    }
    for value in entries(b"ExtGState")? {
        let Some(state) = resolve_dict(doc, &value)? else {
            continue;
        };
        let Some(mask) = state.get(b"SMask") else {
            continue;
        };
        let Some(mask) = resolve_dict(doc, mask)? else {
            continue;
        };
        if let Some(id) = mask.get(b"G").and_then(Object::as_ref_id) {
            out.push(Child {
                id,
                holder: Some(id),
                bound: true,
            });
        }
    }
    for value in entries(b"Font")? {
        let Some(font) = resolve_dict(doc, &value)? else {
            continue;
        };
        if font.get(b"Subtype").and_then(Object::as_name) != Some(b"Type3") {
            continue;
        }
        // Ресурсы процедур глифов — `/Resources` шрифта (§9.6.5); у прямого словаря
        // шрифта держателя-объекта нет.
        let font_id = value.as_ref_id();
        let Some(procs) = font.get(b"CharProcs") else {
            continue;
        };
        let Some(procs) = resolve_dict(doc, procs)? else {
            continue;
        };
        for (_, proc) in procs.iter() {
            if let Some(id) = proc.as_ref_id() {
                out.push(Child {
                    id,
                    holder: font_id,
                    bound: true,
                });
            }
        }
    }
    Ok(out)
}

/// Виды `/AP` аннотаций страницы (`/N`, `/R`, `/D`, все состояния).
fn appearances(doc: &Document, page: &Dict) -> Result<Vec<Child>, Error> {
    let mut out = Vec::new();
    let Some(annots) = page.get(b"Annots") else {
        return Ok(out);
    };
    let Some(Object::Array(annots)) = resolve(doc, annots)? else {
        return Ok(out);
    };
    for annot in &annots {
        let Some(annot) = resolve_dict(doc, annot)? else {
            continue;
        };
        let Some(ap) = annot.get(b"AP") else {
            continue;
        };
        let Some(ap) = resolve_dict(doc, ap)? else {
            continue;
        };
        for key in [&b"N"[..], b"R", b"D"] {
            let Some(view) = ap.get(key) else {
                continue;
            };
            let mut ids = Vec::new();
            match view.as_ref_id() {
                Some(id) if is_stream(doc, id)? => ids.push(id),
                _ => {
                    if let Some(states) = resolve_dict(doc, view)? {
                        ids.extend(states.iter().filter_map(|(_, value)| value.as_ref_id()));
                    }
                }
            }
            for id in ids {
                if is_stream(doc, id)? {
                    out.push(Child {
                        id,
                        holder: Some(id),
                        bound: true,
                    });
                }
            }
        }
    }
    Ok(out)
}

fn is_stream(doc: &Document, id: ObjId) -> Result<bool, Error> {
    Ok(matches!(
        doc.get(id)?.as_deref().map(|parsed| &parsed.body),
        Some(Body::Stream(_))
    ))
}

fn stream_subtype(doc: &Document, id: ObjId) -> Result<Option<Vec<u8>>, Error> {
    Ok(match doc.get(id)?.as_deref().map(|parsed| &parsed.body) {
        Some(Body::Stream(stream)) => stream
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .map(<[u8]>::to_vec),
        _ => None,
    })
}

/// Дети потока по его своим ресурсам: ключ — поток и держатель ресурсов.
pub(crate) type StreamMemo = BTreeMap<(ObjId, Option<ObjId>), Vec<Child>>;

/// Первый путь к потоку в индексе правки по span: страница, где он найден первым (по
/// возрастанию номеров), держатель его ресурсов, привязан ли кадр и вызывающий поток
/// (`None` — страница). Цепочка по вызывающим кончается на этой странице: вызывающий
/// найден на той же странице раньше.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub(crate) page: usize,
    pub(crate) holder: Option<ObjId>,
    pub(crate) bound: bool,
    pub(crate) caller: Option<ObjId>,
}

/// Потоки, достижимые со страницы `number` через её ресурсы и `/AP` аннотаций (формы,
/// узоры, группы мягких масок, процедуры глифов Type 3, виды аннотаций и их формы), без
/// частей `/Contents` — индекс «поток → страницы» правки по span (Р14). Без рекурсии;
/// `memo` — дети потока по его своим ресурсам, общий на все страницы; `links` — первый
/// путь к каждому потоку (поиск имени у вызывающих).
pub(crate) fn page_streams(
    doc: &Document,
    number: usize,
    page: &Page<'_>,
    memo: &mut StreamMemo,
    links: &mut BTreeMap<ObjId, Link>,
) -> Result<BTreeSet<ObjId>, Error> {
    let mut stack: Vec<(Child, Option<ObjId>)> = children(doc, Some(page.resources()))?
        .into_iter()
        .chain(appearances(doc, page.dict())?)
        .map(|child| (child, None))
        .collect();
    let mut seen = BTreeSet::new();
    while let Some((child, caller)) = stack.pop() {
        if !seen.insert(child.id) {
            continue;
        }
        links.entry(child.id).or_insert(Link {
            page: number,
            holder: child.holder,
            bound: child.bound,
            caller,
        });
        let key = (child.id, child.holder);
        let kids = match memo.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let own = own_resources(doc, child.holder)?;
                entry.insert(children(doc, own.as_ref())?)
            }
        };
        stack.extend(kids.iter().map(|kid| (*kid, Some(child.id))));
    }
    Ok(seen)
}

/// Кадр потока `id` по первому пути индекса (`links`): цепочка вызывающих до страницы
/// пути; нет пути — `None`. Путь глубже `limits.depth` — `Limit`.
pub(crate) fn frame_of<'d>(
    doc: &'d Document,
    links: &BTreeMap<ObjId, Link>,
    id: ObjId,
    steps: &Rc<Steps>,
    limits: &crate::Limits,
) -> Result<Option<Frame<'d>>, Error> {
    let Some(first) = links.get(&id) else {
        return Ok(None);
    };
    // Путь от потока к странице; длина не больше числа путей (защита от цикла).
    let mut path = vec![*first];
    let mut at = first.caller;
    while let Some(caller) = at {
        let Some(link) = links.get(&caller) else {
            break;
        };
        if path.len() > links.len() {
            break;
        }
        path.push(*link);
        at = link.caller;
    }
    let Some(page) = doc.page(first.page).transpose()? else {
        return Ok(None);
    };
    let mut frame = Rc::new(Frame::page(&page, steps));
    let mut path = path.into_iter().rev().peekable();
    while let Some(link) = path.next() {
        let own = own_resources(doc, link.holder)?;
        let next = Frame::called(own, link.bound, &frame, limits)?;
        if path.peek().is_none() {
            return Ok(Some(next));
        }
        frame = Rc::new(next);
    }
    Ok(None)
}
