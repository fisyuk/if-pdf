//! Множество «аннотации и узлы полей источника» (бриф S1-35, Р4) и действия, которые
//! перенос страницей снимает (Р5, повторное ревью Ж2).
//!
//! Множество строится один раз на реестр из сырых ссылок: массивы `/Annots` страниц,
//! спуск по `/Kids` дерева `/AcroForm /Fields`, подъём по `/Parent` виджетов. Битое
//! (не словарь, висячая ссылка, глубина) пропускается без ошибки: ошибки — только у
//! переносимых страниц и виджетов. Объекты множества `walk` не обходит, копии строит
//! `pages` (аннотации) или шаг вызывающего в той же сессии (виджеты и узлы полей —
//! S1-63), ссылки на них ведёт `Rewriter` по ключу (объект, k).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{Body, Dict, Error, ErrorKind, ObjId, Object};

use crate::document::Document;

/// Множество Р4 и сведения об источнике, нужные `pages`.
#[derive(Debug, Default)]
pub(crate) struct Members {
    /// Аннотации `/Annots` всех страниц, кроме виджетов.
    pub(crate) annots: BTreeSet<ObjId>,
    /// Виджеты и узлы полей.
    pub(crate) form: BTreeSet<ObjId>,
    /// Объект страницы источника → запись дерева.
    pub(crate) page_ids: BTreeMap<ObjId, usize>,
    /// `/StructTreeRoot` у источника.
    pub(crate) structure: bool,
}

impl Members {
    pub(crate) fn contains(&self, id: &ObjId) -> bool {
        self.form.contains(id) || self.annots.contains(id)
    }
}

/// Значение по ссылке (одна ступень); отсутствующий или ошибка — `None`.
pub(crate) fn deref(doc: &Document, object: Option<&Object>) -> Option<Object> {
    match object? {
        Object::Ref(id) => match doc.get(*id).ok().flatten()?.body.clone() {
            Body::Object(object) => Some(object),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

/// Словарь косвенного объекта `id`; не словарь или нет — `None`.
pub(crate) fn dict_of(doc: &Document, id: ObjId) -> Option<Dict> {
    match &doc.get(id).ok().flatten()?.body {
        Body::Object(Object::Dict(dict)) => Some(dict.clone()),
        _ => None,
    }
}

/// Ссылки массива (прямого или по ссылке); не массив — пусто.
pub(crate) fn refs_of(doc: &Document, object: Option<&Object>) -> Vec<ObjId> {
    match deref(doc, object) {
        Some(Object::Array(items)) => items.iter().filter_map(Object::as_ref_id).collect(),
        _ => Vec::new(),
    }
}

fn present(dict: &Dict, key: &[u8]) -> bool {
    dict.get(key)
        .is_some_and(|value| !matches!(value, Object::Null))
}

pub(crate) fn is_widget(dict: &Dict) -> bool {
    dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Widget")
}

fn limit(count: usize, limits: usize) -> Result<(), Error> {
    if count > limits {
        return Err(Error::new(
            ErrorKind::Limit,
            format!(
                "transfer: annotations and field nodes of the source exceed the limit {limits}"
            ),
        ));
    }
    Ok(())
}

impl Members {
    /// Построение (Р4, повторное ревью Ж1): без рекурсии, с множеством просмотренных;
    /// больше `limits.entries` элементов — `Limit`.
    pub(crate) fn build(source: &Document) -> Result<Members, Error> {
        let limits = source.limits;
        let mut members = Members::default();
        let mut seen = 0usize;
        let mut widgets = Vec::new();
        let mut records = BTreeSet::new();
        for number in 1..=source.page_count() {
            let Some(entry) = source.tree.pages.get(number - 1) else {
                continue;
            };
            if let Some(id) = source.tree.records.get(entry.record).and_then(|r| r.id()) {
                members.page_ids.entry(id).or_insert(entry.record);
            }
            if !records.insert(entry.record) {
                continue;
            }
            let Some(Ok(page)) = source.page(number) else {
                continue;
            };
            for id in refs_of(source, page.dict().get(b"Annots")) {
                seen += 1;
                limit(seen, limits.entries)?;
                let Some(dict) = dict_of(source, id) else {
                    continue;
                };
                if is_widget(&dict) {
                    if members.form.insert(id) {
                        widgets.push(id);
                    }
                } else {
                    members.annots.insert(id);
                }
            }
        }
        let catalog = source.catalog();
        members.structure = catalog.contains_key(b"StructTreeRoot");
        if let Some(Object::Dict(acroform)) = deref(source, catalog.get(b"AcroForm")) {
            // Спуск по `/Kids` от `/Fields`.
            let mut visited = BTreeSet::new();
            let mut stack = refs_of(source, acroform.get(b"Fields"));
            stack.reverse();
            while let Some(id) = stack.pop() {
                if !visited.insert(id) {
                    continue;
                }
                seen += 1;
                limit(seen, limits.entries)?;
                let Some(dict) = dict_of(source, id) else {
                    continue;
                };
                members.form.insert(id);
                stack.extend(refs_of(source, dict.get(b"Kids")).into_iter().rev());
            }
        }
        // Подъём по `/Parent` виджетов: узлы вне `/Fields` (сироты) тоже в множестве.
        let mut climbed = BTreeSet::new();
        for widget in widgets {
            let mut current = widget;
            let mut level = 0usize;
            while let Some(dict) = dict_of(source, current) {
                let Some(parent) = dict.get(b"Parent").and_then(Object::as_ref_id) else {
                    break;
                };
                level += 1;
                if level > limits.depth || !climbed.insert(parent) {
                    break;
                }
                if dict_of(source, parent).is_none() {
                    break;
                }
                seen += 1;
                limit(seen, limits.entries)?;
                members.form.insert(parent);
                current = parent;
            }
        }
        Ok(members)
    }
}

/// Почему действие снимается целиком (Р5, повторное ревью Ж2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Death {
    /// `GoTo` без назначения: счёт `page_refs`.
    Page,
    /// Обязательный ключ — ссылка на аннотацию или поле без копии: `annot_refs`.
    Annot,
    /// `Thread` со ссылкой на статью: `document_refs`.
    Document,
}

/// Тип действия словаря: `/S` из известных, которые правила снимают или правят.
pub(crate) fn action(dict: &Dict) -> Option<&[u8]> {
    let kind = dict.get(b"S").and_then(Object::as_name)?;
    matches!(
        kind,
        b"GoTo" | b"Thread" | b"Hide" | b"GoTo3DView" | b"Movie" | b"Rendition" | b"JavaScript"
    )
    .then_some(kind)
}

/// Снимается ли действие целиком: `member(id)` — `Some(есть ли копия)` у объекта
/// множества, `None` — не объект множества; `gone(id)` — ссылка на страницу без копии.
pub(crate) fn dead(
    dict: &Dict,
    member: &dyn Fn(ObjId) -> Option<bool>,
    gone: &dyn Fn(ObjId) -> bool,
) -> Option<Death> {
    let missing =
        |key: &[u8]| dict.get(key).and_then(Object::as_ref_id).and_then(member) == Some(false);
    match action(dict)? {
        b"GoTo" => match dict.get(b"D") {
            Some(Object::Array(items))
                if items.iter().any(|item| item.as_ref_id().is_some_and(gone)) =>
            {
                Some(Death::Page)
            }
            _ => None,
        },
        b"Thread" => matches!(dict.get(b"D"), Some(Object::Ref(_))).then_some(Death::Document),
        // `T` обязателен (табл. 210): массив, у которого сняты все элементы, — как
        // одиночная ссылка без копии.
        b"Hide" => match dict.get(b"T") {
            Some(Object::Array(items)) => (!items.is_empty()
                && items
                    .iter()
                    .all(|item| item.as_ref_id().and_then(member) == Some(false)))
            .then_some(Death::Annot),
            _ => missing(b"T").then_some(Death::Annot),
        },
        b"GoTo3DView" => missing(b"TA").then_some(Death::Annot),
        b"Movie" => (missing(b"Annotation") && !present(dict, b"T")).then_some(Death::Annot),
        b"Rendition" => (missing(b"AN")
            && dict
                .get(b"OP")
                .and_then(Object::as_int)
                .is_some_and(|op| (0..=4).contains(&op)))
        .then_some(Death::Annot),
        _ => None,
    }
}

/// Ключ, который снимается без обхода (Р5): `/SD` у `GoTo`, `/B` ссылкой у `Thread`.
pub(crate) fn document_key(dict: &Dict, key: &[u8], value: &Object) -> bool {
    match action(dict) {
        Some(b"GoTo") => key == b"SD",
        Some(b"Thread") => key == b"B" && matches!(value, Object::Ref(_)),
        _ => false,
    }
}

/// Ссылки прямого значения для обхода режима `pages`: без снимаемых действий и ключей.
pub(crate) fn collect_live(
    object: &Object,
    out: &mut Vec<ObjId>,
    member: &dyn Fn(ObjId) -> Option<bool>,
    gone: &dyn Fn(ObjId) -> bool,
) {
    // Само значение — снимаемое действие (`/A`, `/PA` словаря): его подграф не обходится,
    // как у снимаемых элементов массивов и значений словаря ниже (Р5, Р12).
    if let Object::Dict(dict) = object
        && dead(dict, member, gone).is_some()
    {
        return;
    }
    // Без рекурсии: глубина значения ограничена разбором, но стек явный.
    let mut stack = vec![object];
    while let Some(object) = stack.pop() {
        match object {
            Object::Ref(id) => out.push(*id),
            Object::Array(items) => {
                for item in items.iter().rev() {
                    if let Object::Dict(dict) = item
                        && dead(dict, member, gone).is_some()
                    {
                        continue;
                    }
                    stack.push(item);
                }
            }
            Object::Dict(dict) => {
                let mut items = Vec::new();
                for (key, value) in dict.iter() {
                    if document_key(dict, key.as_bytes(), value) {
                        continue;
                    }
                    if let Object::Dict(inner) = value
                        && dead(inner, member, gone).is_some()
                    {
                        continue;
                    }
                    items.push(value);
                }
                stack.extend(items.into_iter().rev());
            }
            _ => {}
        }
    }
}
