//! Перенос страницей (бриф S1-35, Р2–Р5, Р11–Р13): словарь страницы, аннотации
//! аннотациями. Виджеты полей перенос движка не переносит, как gs
//! (`strict-fields-merge`, S1-63): их список — шагу вызывающего в той же сессии.
//!
//! Вызов идёт проходами. План: номер копии k каждой страницы и судьба каждой записи
//! `/Annots` — без индексов, чтобы обход знал, у каких объектов множества Р4 и страниц
//! будет копия. Места: индексы в порядке Р12 и обход значений. Запись
//! (`Session::finish`), затем узлы дерева.
use std::collections::BTreeMap;

use ifpdf_cos::{Dict, Error, Name, ObjId, Object, Put};

use super::annots::is_widget;
use super::walk::{Rewriter, Session};
use super::{Report, argument};
use crate::edit::Batch;
use crate::tree::{ATTRIBUTES, CROP, MEDIA, RESOURCES, ROTATE};

/// Копия словаря аннотации (Р4).
#[derive(Clone, Debug)]
struct AnnotCopy {
    dict: Dict,
    k: usize,
    /// Новая страница для `/P`.
    page: ObjId,
}

impl AnnotCopy {
    fn build(&self, rw: &mut Rewriter<'_>) -> Result<Dict, Error> {
        let saved = rw.set_k(self.k);
        let result = self.pairs(rw);
        rw.set_k(saved);
        Dict::from_pairs(result?)
    }

    fn pairs(&self, rw: &mut Rewriter<'_>) -> Result<Vec<(Name, Object)>, Error> {
        let mut pairs = Vec::with_capacity(self.dict.len());
        for (key, value) in self.dict.iter() {
            let value = match key.as_bytes() {
                b"P" => Some(Object::Ref(self.page)),
                b"StructParent" => None,
                b"Dest" | b"A" => {
                    rw.set_dest_k(Some(self.k));
                    let value = rw.entry(&self.dict, key, value);
                    rw.set_dest_k(None);
                    value?
                }
                _ => rw.entry(&self.dict, key, value)?,
            };
            if let Some(value) = value {
                pairs.push((key.clone(), value));
            }
        }
        Ok(pairs)
    }

    /// Обход значений копии (Р12): без `/P` и `/StructParent`.
    fn walk(&self, session: &mut Session<'_, '_>, batch: &Batch<'_>) -> Result<(), Error> {
        for (key, value) in self.dict.iter() {
            match key.as_bytes() {
                b"P" | b"StructParent" => {}
                _ => session.walk_live(batch, value, self.k)?,
            }
        }
        Ok(())
    }
}

/// Запись `/Annots` копии страницы.
#[derive(Clone, Debug)]
enum Entry {
    Indirect(ObjId),
    Direct(Box<AnnotCopy>),
}

/// Унаследованный атрибут копии страницы (Р2).
#[derive(Clone, Debug)]
enum Inherit {
    /// Значение в терминах источника.
    Value(Object),
    /// Общий новый объект прямых `/Resources` держателя.
    Shared(ObjId),
}

/// Копия словаря страницы (Р2).
#[derive(Clone, Debug)]
struct PageCopy {
    dict: Dict,
    k: usize,
    node: ObjId,
    annots: Option<Vec<Entry>>,
    inherited: Vec<(Name, Inherit)>,
}

impl PageCopy {
    fn build(&self, rw: &mut Rewriter<'_>) -> Result<Put, Error> {
        let saved = rw.set_k(self.k);
        let result = self.pairs(rw);
        rw.set_k(saved);
        Ok(Put::Object(Object::Dict(Dict::from_pairs(result?)?)))
    }

    fn pairs(&self, rw: &mut Rewriter<'_>) -> Result<Vec<(Name, Object)>, Error> {
        let mut pairs = Vec::with_capacity(self.dict.len() + self.inherited.len());
        for (key, value) in self.dict.iter() {
            let value = match key.as_bytes() {
                b"Parent" => Some(Object::Ref(self.node)),
                b"Annots" => {
                    let mut items = Vec::new();
                    for entry in self.annots.as_deref().unwrap_or(&[]) {
                        items.push(match entry {
                            Entry::Indirect(id) => Object::Ref(*id),
                            Entry::Direct(copy) => Object::Dict(copy.build(rw)?),
                        });
                    }
                    Some(Object::Array(items))
                }
                b"StructParents" | b"B" | b"DPart" => None,
                _ => rw.entry(&self.dict, key, value)?,
            };
            if let Some(value) = value {
                pairs.push((key.clone(), value));
            }
        }
        for (key, value) in &self.inherited {
            pairs.push((
                key.clone(),
                match value {
                    Inherit::Value(value) => rw.object(value)?,
                    Inherit::Shared(id) => Object::Ref(*id),
                },
            ));
        }
        Ok(pairs)
    }
}

/// Судьба записи `/Annots` в плане.
#[derive(Clone, Debug)]
enum Fate {
    /// Виджет поля: перенос движка его не переносит (S1-63), записи нет.
    Widget,
    /// Копия аннотации.
    Copy { id: Option<ObjId>, dict: Dict },
}

/// План страницы вызова.
pub(crate) struct PagePlan {
    record: usize,
    k: usize,
    dict: Dict,
    fates: Vec<Fate>,
    /// Унаследованные атрибуты: ключ, значение, держатель прямых `/Resources`.
    inherited: Vec<(usize, Object, Option<usize>)>,
    /// Ключ `/Annots` есть у источника.
    has_annots: bool,
}

/// A field widget of a page of the call that the engine's transfer does not transfer (S1-63, P-TM;
/// as gs `strict-fields-merge`): it can be transferred by a step of the caller in the same session
/// ([`super::PagesStep`]).
#[derive(Clone, Debug)]
pub struct PageWidget {
    /// A page of the call: the place in the list `pages` (from 0).
    pub page: usize,
    /// The copy number k of the page (R4).
    pub k: usize,
    /// The place of the entry in the source `/Annots` (from 0).
    pub place: usize,
    /// The widget number in the source; `None` — a direct dictionary in `/Annots`.
    pub id: Option<ObjId>,
    /// The widget dictionary.
    pub dict: Dict,
}

/// Номер копии записи страницы `record`: копий в реестре и в вызове плюс один.
fn next_k(session: &Session<'_, '_>, counts: &BTreeMap<usize, usize>, record: usize) -> usize {
    session.tr.page_copies.get(&record).map_or(0, Vec::len)
        + counts.get(&record).copied().unwrap_or(0)
        + 1
}

/// Проход 1 вызова `pages` (Р2–Р4): план без индексов и виджеты страниц.
pub(crate) fn plan(
    session: &mut Session<'_, '_>,
    numbers: &[usize],
    gives: (bool, bool),
) -> Result<(Vec<PagePlan>, Vec<PageWidget>), Error> {
    let source = session.tr.source;
    if session.members.is_none() {
        return Err(argument("page transfer without the R4 set"));
    }
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    let mut plans = Vec::with_capacity(numbers.len());
    let mut widgets = Vec::new();
    for (call_page, &number) in numbers.iter().enumerate() {
        let entry = source
            .tree
            .pages
            .get(number - 1)
            .ok_or_else(|| argument(format!("no page {number}")))?
            .clone();
        let record = entry.record;
        let k = next_k(session, &counts, record);
        *counts.entry(record).or_default() += 1;
        session.planned.pages.insert(record);
        let page = source
            .page(number)
            .ok_or_else(|| argument(format!("no page {number}")))??;
        let annotations = page.annotations()?.value;
        let mut fates = Vec::with_capacity(annotations.len());
        for (place, annotation) in annotations.into_iter().enumerate() {
            let dict = annotation.dict().clone();
            let id = annotation.id;
            if is_widget(&dict) {
                widgets.push(PageWidget {
                    page: call_page,
                    k,
                    place,
                    id,
                    dict,
                });
                fates.push(Fate::Widget);
                continue;
            }
            if let Some(id) = id {
                session.planned.annots.insert((id, k));
            }
            fates.push(Fate::Copy { id, dict });
        }
        let dict = page.dict().clone();
        let mut inherited = Vec::new();
        for key in [RESOURCES, MEDIA, CROP, ROTATE] {
            let holder = entry.sources.get(key).and_then(|source| source.record);
            if holder == Some(record) {
                continue;
            }
            let raw = match holder {
                Some(holder) => {
                    crate::edit::record_value(source, holder, attribute(key).as_bytes())?
                        .filter(|value| !matches!(value, Object::Null))
                }
                None => None,
            };
            let shared = match (&raw, holder) {
                (Some(Object::Dict(_)), Some(holder)) if key == RESOURCES => Some(holder),
                _ => None,
            };
            let value = match (key, raw) {
                (ROTATE, Some(_)) => Some(Object::Int(i64::from(page.rotate()))),
                (ROTATE, None) if gives.1 => Some(Object::Int(0)),
                (CROP, None) if gives.0 => Some(crate::edit::rect_object(&page.media_box())?),
                (MEDIA, None) => Some(crate::edit::rect_object(&page.media_box())?),
                (RESOURCES, None) => Some(Object::Dict(Dict::default())),
                (_, value) => value,
            };
            if let Some(value) = value {
                inherited.push((key, value, shared));
            }
        }
        plans.push(PagePlan {
            record,
            k,
            dict,
            fates,
            inherited,
            has_annots: page.dict().contains_key(b"Annots"),
        });
    }
    Ok((plans, widgets))
}

/// Места вызова `pages` (Р12): места страниц, обход значений и места аннотаций (запись —
/// проход 2, `Session::finish`); итог — номера новых страниц по порядку плана.
pub(crate) fn place(
    session: &mut Session<'_, '_>,
    batch: &Batch<'_>,
    plans: Vec<PagePlan>,
    node: ObjId,
) -> Result<Vec<ObjId>, Error> {
    let mut page_ids = Vec::with_capacity(plans.len());
    let mut slots = Vec::with_capacity(plans.len());
    for plan in &plans {
        let index = session.reserve()?;
        session
            .copies
            .pages
            .entry(plan.record)
            .or_default()
            .push(index);
        slots.push(index);
        page_ids.push(session.id_of(index)?);
    }
    let mut shared: BTreeMap<usize, ObjId> = BTreeMap::new();
    let mut report = Report::default();
    for (plan, (&slot, &page_id)) in plans.iter().zip(slots.iter().zip(&page_ids)) {
        let k = plan.k;
        // Значения словаря страницы.
        for (key, value) in plan.dict.iter() {
            match key.as_bytes() {
                b"Parent" | b"Annots" | b"StructParents" => {}
                b"B" => {
                    report.beads += match value {
                        Object::Array(items) => items.len().max(1),
                        _ => 1,
                    };
                }
                b"DPart" => report.document_refs += 1,
                _ => session.walk_live(batch, value, k)?,
            }
        }
        let mut inherited = Vec::new();
        for (key, value, holder) in &plan.inherited {
            let name = Name::new(attribute(*key));
            if let Some(holder) = holder {
                let id = match shared.get(holder) {
                    Some(id) => *id,
                    None => {
                        let index = session.reserve()?;
                        let id = session.id_of(index)?;
                        session.walk_live(batch, value, 1)?;
                        let dict = value.clone();
                        session.fill(
                            index,
                            Box::new(move |rw: &mut Rewriter<'_>| {
                                Ok(Put::Object(rw.object(&dict)?))
                            }),
                        );
                        shared.insert(*holder, id);
                        id
                    }
                };
                inherited.push((name, Inherit::Shared(id)));
                continue;
            }
            session.walk_live(batch, value, k)?;
            inherited.push((name, Inherit::Value(value.clone())));
        }
        // Аннотации по порядку `/Annots`; виджеты — шаг вызывающего.
        let mut entries = Vec::with_capacity(plan.fates.len());
        for fate in &plan.fates {
            let Fate::Copy { id, dict } = fate else {
                continue;
            };
            let subtype = dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .map(|name| Name::new(name.to_vec()))
                .unwrap_or_else(|| Name::new(""));
            *report.carried.entry(subtype).or_default() += 1;
            let copy = AnnotCopy {
                dict: dict.clone(),
                k,
                page: page_id,
            };
            let index = match id {
                Some(id) => {
                    let index = session.reserve()?;
                    session.copies.annots.entry((*id, k)).or_insert(index);
                    Some(index)
                }
                None => None,
            };
            copy.walk(session, batch)?;
            match index {
                Some(index) => {
                    let id = session.id_of(index)?;
                    session.fill(
                        index,
                        Box::new(move |rw: &mut Rewriter<'_>| {
                            Ok(Put::Object(Object::Dict(copy.build(rw)?)))
                        }),
                    );
                    entries.push(Entry::Indirect(id));
                }
                None => entries.push(Entry::Direct(Box::new(copy))),
            }
        }
        let copy = PageCopy {
            dict: plan.dict.clone(),
            k,
            node,
            annots: plan.has_annots.then_some(entries),
            inherited,
        };
        session.fill(slot, Box::new(move |rw: &mut Rewriter<'_>| copy.build(rw)));
    }
    report.pages = plans.len();
    merge_report(&mut session.report, report);
    Ok(page_ids)
}

/// Имя наследуемого атрибута по номеру (табл. 30).
fn attribute(key: usize) -> &'static str {
    ATTRIBUTES.get(key).copied().unwrap_or("")
}

fn merge_report(into: &mut Report, from: Report) {
    into.pages += from.pages;
    for (key, count) in from.carried {
        *into.carried.entry(key).or_default() += count;
    }
    into.beads += from.beads;
    into.document_refs += from.document_refs;
}
