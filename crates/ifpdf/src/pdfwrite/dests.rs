//! Именованные назначения второго и следующих входов склейки (бриф S1-47, Р8; ревью
//! диффа П2, решение 2): `/Dest` аннотации и `/D` действия GoTo (`/A`, дополнительные
//! действия `/AA` аннотации и страницы — §12.6.3, повторное ревью П2, решение 1 — и
//! цепочка `/Next`) с именем или строкой разворачиваются в явное назначение по `/Dests` каталога и дереву
//! `/Names /Dests` своего входа (ISO 32000-2 §12.3.2.4, §7.9.6) до `Transfer::pages`:
//! деревья имён выхода — от первого входа, и имя второго указало бы на его страницы. gs
//! разворачивает так же (замер П2, шаг 0, P2-A: `/Dest (n3)` → `/Dest [стр. 3 /Fit]`).
//! Явное назначение дальше переносит `Transfer` (страница вне выбора — `null`). Имени нет
//! — ключ снят (`null` равно отсутствию, §7.3.7), как ссылка на удалённую страницу
//! (`links`).

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Dict, Document, Error, Name, ObjId, Object, Put};

/// Косвенный объект в очереди обхода.
#[derive(Debug, Clone, Copy)]
enum Queued {
    /// Действие.
    Action(ObjId),
    /// Словарь дополнительных действий `/AA`: значение каждого ключа — действие.
    Triggers(ObjId),
}

/// Итог: развёрнуто и снято (имени нет во входе).
#[derive(Debug, Default)]
pub struct Expanded {
    pub found: usize,
    pub missing: usize,
}

/// Значение по ссылке (цепочка ссылок — до 32 шагов); `null`, поток, отсутствующий
/// объект — `None`.
fn deref(doc: &Document, object: Option<&Object>) -> Result<Option<Object>, Error> {
    let Some(mut current) = object.cloned() else {
        return Ok(None);
    };
    for _ in 0..32 {
        match current {
            Object::Ref(id) => match doc.value(id)?.and_then(|v| v.object().cloned()) {
                Some(next) => current = next,
                None => return Ok(None),
            },
            Object::Null => return Ok(None),
            other => return Ok(Some(other)),
        }
    }
    Ok(None)
}

/// У входа есть оглавление: `/Outlines` каталога с `/First`.
pub fn has_outline(doc: &Document) -> Result<bool, Error> {
    Ok(match deref(doc, doc.catalog().get(b"Outlines"))? {
        Some(Object::Dict(d)) => !matches!(d.get(b"First"), None | Some(Object::Null)),
        _ => false,
    })
}

/// Назначения входа по имени.
struct Names {
    /// `/Dests` каталога: имя → назначение.
    dests: Dict,
    /// `/Names /Dests`: строка → назначение; строится при первом запросе.
    tree: Option<BTreeMap<Vec<u8>, Object>>,
}

impl Names {
    fn new(doc: &Document) -> Result<Names, Error> {
        let dests = match deref(doc, doc.catalog().get(b"Dests"))? {
            Some(Object::Dict(d)) => d,
            _ => Dict::default(),
        };
        Ok(Names { dests, tree: None })
    }

    /// Дерево `/Names /Dests` (§7.9.6): листья `/Names [ключ значение …]`, узлы `/Kids`;
    /// обход явным стеком, узел — один раз; при повторе ключа — первый по порядку.
    fn tree(&mut self, doc: &Document) -> Result<&BTreeMap<Vec<u8>, Object>, Error> {
        if self.tree.is_none() {
            let mut map = BTreeMap::new();
            let root = match deref(doc, doc.catalog().get(b"Names"))? {
                Some(Object::Dict(names)) => names.get(b"Dests").cloned(),
                _ => None,
            };
            let mut stack: Vec<Object> = root.into_iter().collect();
            let mut seen: BTreeSet<ObjId> = BTreeSet::new();
            while let Some(node) = stack.pop() {
                if let Object::Ref(id) = node
                    && !seen.insert(id)
                {
                    continue;
                }
                let Some(Object::Dict(node)) = deref(doc, Some(&node))? else {
                    continue;
                };
                if let Some(Object::Array(pairs)) = deref(doc, node.get(b"Names"))? {
                    for pair in pairs.chunks(2) {
                        if let [Object::Str(key), value] = pair {
                            map.entry(key.clone()).or_insert_with(|| value.clone());
                        }
                    }
                }
                if let Some(Object::Array(kids)) = deref(doc, node.get(b"Kids"))? {
                    stack.extend(kids.into_iter().rev());
                }
            }
            self.tree = Some(map);
        }
        Ok(self.tree.get_or_insert_with(BTreeMap::new))
    }

    /// Явное назначение по имени (`/Dests` каталога) или строке (`/Names /Dests`); как
    /// у читалок, при промахе — во втором месте. Значение — массив или словарь с `/D`
    /// (§12.3.2.4); иначе `None`.
    fn target(&mut self, doc: &Document, key: &Object) -> Result<Option<Object>, Error> {
        let (bytes, name) = match key {
            Object::Name(n) => (n.as_bytes().to_vec(), true),
            Object::Str(s) => (s.clone(), false),
            _ => return Ok(None),
        };
        let in_dests = self.dests.get(&bytes).cloned();
        let value = if name && in_dests.is_some() {
            in_dests
        } else {
            match self.tree(doc)?.get(&bytes).cloned() {
                Some(v) => Some(v),
                None => in_dests,
            }
        };
        Ok(match deref(doc, value.as_ref())? {
            Some(Object::Array(a)) => Some(Object::Array(a)),
            Some(Object::Dict(d)) => match deref(doc, d.get(b"D"))? {
                Some(Object::Array(a)) => Some(Object::Array(a)),
                _ => None,
            },
            _ => None,
        })
    }

    /// Назначение `key` словаря `dict` — явным, если оно именное.
    fn resolve(
        &mut self,
        doc: &Document,
        dict: &Dict,
        key: &[u8],
        out: &mut Option<Dict>,
        done: &mut Expanded,
    ) -> Result<(), Error> {
        let Some(named @ (Object::Name(_) | Object::Str(_))) = dict.get(key) else {
            return Ok(());
        };
        let target = self.target(doc, named)?;
        let d = out.get_or_insert_with(|| dict.clone());
        match target {
            Some(explicit) => {
                d.insert(Name::new(key), explicit);
                done.found += 1;
            }
            None => {
                d.remove(key);
                done.missing += 1;
            }
        }
        Ok(())
    }

    /// Аннотация: `/Dest`, действие `/A` и `/AA` (косвенные — в очередь); `None` — без
    /// замен.
    fn annot(
        &mut self,
        doc: &Document,
        dict: &Dict,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<Option<Dict>, Error> {
        let mut out = None;
        self.resolve(doc, dict, b"Dest", &mut out, done)?;
        match dict.get(b"A") {
            Some(Object::Ref(id)) => queue.push(Queued::Action(*id)),
            Some(Object::Dict(action)) => {
                if let Some(new) = self.action(doc, action, queue, done)? {
                    out.get_or_insert_with(|| dict.clone())
                        .insert(Name::new("A"), Object::Dict(new));
                }
            }
            _ => {}
        }
        self.additional(doc, dict, &mut out, queue, done)?;
        Ok(out)
    }

    /// `/AA` словаря `dict` (аннотации или страницы): прямой — в `out`, косвенный — в
    /// очередь.
    fn additional(
        &mut self,
        doc: &Document,
        dict: &Dict,
        out: &mut Option<Dict>,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<(), Error> {
        match dict.get(b"AA") {
            Some(Object::Ref(id)) => queue.push(Queued::Triggers(*id)),
            Some(Object::Dict(triggers)) => {
                if let Some(new) = self.triggers(doc, triggers, queue, done)? {
                    out.get_or_insert_with(|| dict.clone())
                        .insert(Name::new("AA"), Object::Dict(new));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Словарь `/AA`: каждое значение — действие (косвенное — в очередь); `None` — без
    /// замен.
    fn triggers(
        &mut self,
        doc: &Document,
        triggers: &Dict,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<Option<Dict>, Error> {
        let mut out: Option<Dict> = None;
        for (key, value) in triggers.iter() {
            match value {
                Object::Ref(id) => queue.push(Queued::Action(*id)),
                Object::Dict(action) => {
                    if let Some(new) = self.action(doc, action, queue, done)? {
                        out.get_or_insert_with(|| triggers.clone())
                            .insert(key.clone(), Object::Dict(new));
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Действие: `/D` у GoTo и цепочка `/Next` (косвенные — в очередь; прямые вложены не
    /// глубже предела значений разбора); `None` — без замен.
    fn action(
        &mut self,
        doc: &Document,
        action: &Dict,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<Option<Dict>, Error> {
        let mut out = None;
        if action.get(b"S").and_then(Object::as_name) == Some(b"GoTo") {
            self.resolve(doc, action, b"D", &mut out, done)?;
        }
        let next = match action.get(b"Next") {
            Some(Object::Ref(id)) => {
                queue.push(Queued::Action(*id));
                None
            }
            Some(Object::Dict(next)) => self.action(doc, next, queue, done)?.map(Object::Dict),
            Some(Object::Array(items)) => {
                let mut changed = false;
                let mut new = items.clone();
                for (slot, item) in new.iter_mut().zip(items) {
                    match item {
                        Object::Ref(id) => queue.push(Queued::Action(*id)),
                        Object::Dict(next) => {
                            if let Some(d) = self.action(doc, next, queue, done)? {
                                *slot = Object::Dict(d);
                                changed = true;
                            }
                        }
                        _ => {}
                    }
                }
                changed.then_some(Object::Array(new))
            }
            _ => None,
        };
        if let Some(next) = next {
            out.get_or_insert_with(|| action.clone())
                .insert(Name::new("Next"), next);
        }
        Ok(out)
    }
}

/// Объект по номеру, если это словарь.
fn dict_at(doc: &Document, id: ObjId) -> Result<Option<Dict>, Error> {
    Ok(match doc.value(id)?.and_then(|v| v.object().cloned()) {
        Some(Object::Dict(d)) => Some(d),
        _ => None,
    })
}

/// Развернуть именованные назначения аннотаций и `/AA` страниц `pages`. Прямые
/// аннотации и `/AA` прямого словаря страницы в `/Kids` (вне ISO 32000-2 §7.7.3.2) не
/// правятся.
pub fn expand(doc: &mut Document, pages: &[u32]) -> Result<Expanded, Error> {
    let mut names = Names::new(doc)?;
    let mut done = Expanded::default();
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut queue: Vec<Queued> = Vec::new();
    let numbers: BTreeSet<u32> = pages.iter().copied().collect();
    for number in numbers {
        let Some(page) = doc.page(number as usize) else {
            continue;
        };
        let page = page?;
        // Новый словарь страницы: `/Annots` в нём или `/AA`.
        let mut page_out: Option<Dict> = None;
        // `/Annots` — массив в словаре страницы или косвенный массив.
        let annots = match page.dict().get(b"Annots") {
            Some(Object::Ref(id)) => match doc.value(*id)?.and_then(|v| v.object().cloned()) {
                Some(Object::Array(items)) => Some((Some(*id), items)),
                _ => None,
            },
            Some(Object::Array(items)) => Some((None, items.clone())),
            _ => None,
        };
        if let Some((holder, items)) = annots {
            let mut new = items.clone();
            let mut changed = false;
            for (slot, item) in new.iter_mut().zip(&items) {
                match item {
                    Object::Ref(id) => {
                        if !seen.insert(*id) {
                            continue;
                        }
                        if let Some(dict) = dict_at(doc, *id)?
                            && let Some(d) = names.annot(doc, &dict, &mut queue, &mut done)?
                        {
                            edits.push((*id, Object::Dict(d)));
                        }
                    }
                    Object::Dict(dict) => {
                        if let Some(d) = names.annot(doc, dict, &mut queue, &mut done)? {
                            *slot = Object::Dict(d);
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
            if changed {
                match holder {
                    Some(id) => edits.push((id, Object::Array(new))),
                    None => {
                        page_out
                            .get_or_insert_with(|| page.dict().clone())
                            .insert(Name::new("Annots"), Object::Array(new));
                    }
                }
            }
        }
        names.additional(doc, page.dict(), &mut page_out, &mut queue, &mut done)?;
        if let (Some(dict), Some(id)) = (page_out, page.id()) {
            edits.push((id, Object::Dict(dict)));
        }
    }
    while let Some(item) = queue.pop() {
        let (Queued::Action(id) | Queued::Triggers(id)) = item;
        if !seen.insert(id) {
            continue;
        }
        let Some(dict) = dict_at(doc, id)? else {
            continue;
        };
        let new = match item {
            Queued::Action(_) => names.action(doc, &dict, &mut queue, &mut done)?,
            Queued::Triggers(_) => names.triggers(doc, &dict, &mut queue, &mut done)?,
        };
        if let Some(d) = new {
            edits.push((id, Object::Dict(d)));
        }
    }
    if !edits.is_empty() {
        doc.batch(|batch| {
            for (id, object) in edits {
                batch.put(id, Put::Object(object))?;
            }
            Ok(())
        })?;
    }
    Ok(done)
}
