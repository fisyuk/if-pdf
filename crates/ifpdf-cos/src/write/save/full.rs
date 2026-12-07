//! Полная запись (бриф S1-25, Р4, Р6–Р8, Р10, Р13, Р14): живые записи слитого индекса
//! с прежними номерами и поколениями, плюс добавленные, минус освобождённые; нетронутое —
//! байтами исходника, изменённое — записью значения.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use crate::error::{Error, Warning, limit, malformed, unsupported};
use crate::file::{Entry, File, SectionKind, ZeroFound};
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed, Version};
use crate::store::{Change, Store};

use super::verify::{self, Expect, Kind};
use super::{
    Dropped, Expected, Layout, Output, SaveOptions, Saved, Summary, effective_version, file_id,
    internal, output_version, pack, trailer, with_length, write_value,
};

/// Что пишется под номером.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Item {
    /// Нетронутое прямое тело — байтами исходника.
    Raw(u16),
    /// Нетронутый член исходного `/ObjStm`.
    Member,
    /// Изменённый или новый объект — записью значения.
    Value(u16),
    /// Нетронутый прямой поток, чей косвенный `/Length` изменён или не записан: словарь
    /// заново с прямым `/Length`, данные сырые.
    Relength(u16),
    /// Тело с починкой тела (Р5, Т11): поколение выхода (Т10) и признак «словарь
    /// потока заново с прямым `/Length`» (вид `length` или `truncated`, либо косвенный
    /// `/Length` не пишется). Читается по поколению записи входа.
    Repaired(u16, bool),
}

impl Item {
    fn r#gen(self) -> u16 {
        match self {
            Self::Raw(r#gen)
            | Self::Value(r#gen)
            | Self::Relength(r#gen)
            | Self::Repaired(r#gen, _) => r#gen,
            Self::Member => 0,
        }
    }

    /// Тело исходника, которое пишется: нетронутое или с починкой тела.
    fn source(self) -> bool {
        matches!(
            self,
            Self::Raw(_) | Self::Member | Self::Relength(_) | Self::Repaired(..)
        )
    }
}

/// Отказ записи из-за дефекта входа, который починка чтения не снимает (Р5): вид —
/// ошибка чтения, текст — с `save.repaired`.
fn repaired_refusal(what: impl std::fmt::Display) -> Error {
    malformed(format!("save.repaired: {what}"))
}

/// Ссылки на цели: номер цели → (ссылка, откуда: номер объекта или трейлер).
type Referrers = BTreeMap<u32, Vec<(ObjId, Option<u32>)>>;

/// Объекты выхода и отброшенное.
pub(super) struct Plan<'a> {
    store: &'a Store,
    file: Option<&'a File>,
    items: BTreeMap<u32, Item>,
    dropped: Dropped,
    /// Номера, не живые во входе из-за дефекта: `ZeroOffset` и тела вне секций (Р8).
    defects: BTreeSet<u32>,
    /// Цели обхода ссылок `referrers`: дефектные номера, кандидаты линеаризации,
    /// номера с двумя поколениями (Т10).
    targets: BTreeSet<u32>,
    /// Т10: на номер ссылаются оба поколения, выбор — после чистки; обход чистки идёт
    /// по обоим.
    both: BTreeSet<u32>,
}

/// Новый `/ObjStm`: номер, члены по возрастанию (номер, байты значения, ожидаемое).
struct Container {
    number: u32,
    members: Vec<(u32, Vec<u8>, Arc<Parsed>)>,
}

/// A version as written in a header: `1.4`.
fn dotted(version: Version) -> String {
    format!("{}.{}", version.major, version.minor)
}

/// Членов в одном новом `/ObjStm` (Р7).
const MEMBERS: usize = 100;
/// Запас структурного бюджета на запись потока xref: байт на номер (тип, поле 2 до 8
/// байт, поле 3 до 2 байт, байт предиктора).
const XREF_ROW: usize = 12;

pub(super) fn save(store: &Store, options: &SaveOptions) -> Result<Saved, Error> {
    // The cap of `Store::set_header` (S1-88 T304): a requirement above it and a layout that needs a
    // later version refuse, never raise the header.
    let capped = store.cap().filter(|cap| *cap < pack::STREAMS);
    if let (Some(cap), Some(required)) = (store.cap(), store.required())
        && required > cap
    {
        return Err(unsupported(format!(
            "the output needs PDF {}, above the version {} the document was set to",
            dotted(required),
            dotted(cap)
        )));
    }
    let layout = match options.layout {
        Layout::Classic => Layout::Classic,
        Layout::Compact => match capped {
            Some(cap) => {
                return Err(unsupported(format!(
                    "the compact layout needs PDF {}, above the version {} the document was set to",
                    dotted(pack::STREAMS),
                    dotted(cap)
                )));
            }
            None => Layout::Compact,
        },
        Layout::Auto if capped.is_some() => Layout::Classic,
        Layout::Auto => match store
            .file()
            .and_then(|file| file.index().revisions.first())
            .map(|revision| revision.kind)
        {
            Some(SectionKind::Stream(_)) => Layout::Compact,
            _ => Layout::Classic,
        },
    };
    let compact = layout == Layout::Compact;
    // Заголовок выхода; действующая версия — ещё и с `/Version` каталога (§7.5.2).
    let version = output_version(store, compact.then_some(pack::STREAMS));
    let effective = effective_version(store, version);
    let compress = options.compress && effective >= pack::FLATE;
    let mut warnings = Vec::new();
    let mut plan = Plan::new(store);
    let mut referrers = plan.linearization(&mut warnings)?;
    plan.zeros(&mut referrers)?;
    plan.choose_generations(&referrers, options.strip_unreachable)?;
    if options.strip_unreachable {
        plan.strip()?;
    }
    plan.after_strip(&referrers)?;
    // Р8 — после `strip_unreachable`: ссылка из недостижимого объекта не пишется.
    plan.defective_references(&referrers)?;
    plan.relength();
    let root = store
        .root()
        .filter(|root| {
            plan.items
                .get(&root.num)
                .is_some_and(|item| item.r#gen() == root.r#gen)
        })
        .ok_or_else(|| malformed("output /Root is not an in-use object"))?;
    let largest = plan.items.keys().next_back().map_or(0, |number| number + 1);
    let source_size = plan.file.map_or(0, |file| file.index().size);
    let mut size = [source_size, largest, store.next]
        .into_iter()
        .max()
        .unwrap_or(1)
        .max(1);
    // Compact: новые `/ObjStm` и поток xref получают номера за добавленными (§7.5.7) и
    // за `/Size` входа; `Size` — после них.
    let containers = if compact {
        plan.pack(size)?
    } else {
        Vec::new()
    };
    let base = store.next.max(source_size);
    let xref_number = base
        .checked_add(u32::try_from(containers.len()).unwrap_or(u32::MAX))
        .filter(|number| *number < u32::MAX - 1)
        .ok_or_else(|| limit("xref stream number outside u32"))?;
    if compact {
        size = size.max(xref_number + 1);
        if plan.items.len() + containers.len() > store.limits.entries {
            return Err(limit("in-use objects with new /ObjStm exceed the limit"));
        }
    }
    if size as usize > store.limits.entries {
        return Err(limit("/Size of the output exceeds the section entry limit"));
    }
    let members: BTreeMap<u32, (u32, u32)> = containers
        .iter()
        .flat_map(|container| {
            container
                .members
                .iter()
                .enumerate()
                .map(|(index, (number, _, _))| (*number, (container.number, index as u32)))
        })
        .collect();

    let mut out = Output::new(store.limits.file_bytes);
    out.header(version);
    let mut offsets: BTreeMap<u32, (u16, usize)> = BTreeMap::new();
    let mut composed = Vec::new();
    let (mut raw, mut rewritten) = (0, 0);
    for (&number, &item) in &plan.items {
        if members.contains_key(&number) {
            match item {
                Item::Value(_) | Item::Repaired(..) => rewritten += 1,
                _ => raw += 1,
            }
            continue;
        }
        let id = ObjId::new(number, item.r#gen());
        let at = match item {
            Item::Raw(_) => {
                raw += 1;
                let file = plan.source()?;
                let body = file
                    .raw(id)?
                    .ok_or_else(|| internal(format!("no object body {number}")))?;
                out.raw(&body)
            }
            Item::Member => {
                raw += 1;
                let file = plan.source()?;
                // Разбор доказывает, что байты члена — ровно одно значение (Р8).
                file.get(id)?;
                let body = file
                    .raw(id)?
                    .ok_or_else(|| internal(format!("no compressed object {number}")))?;
                out.wrapped(id, &body)
            }
            Item::Value(_) => {
                rewritten += 1;
                let Some(Change::Value(value)) = store.changes.get(&number) else {
                    return Err(internal(format!("no edit {number}")));
                };
                write_value(&mut out, id, value, compress, &mut composed)?
            }
            Item::Relength(_) => {
                rewritten += 1;
                let parsed = plan
                    .source()?
                    .get(id)?
                    .ok_or_else(|| internal(format!("no stream {number}")))?;
                let Body::Stream(stream) = &parsed.body else {
                    return Err(internal(format!("object {number} is not a stream")));
                };
                let dict = with_length(&stream.dict, stream.data.len())?;
                let (at, _) = out.stream(id, &dict, &stream.data)?;
                composed.push((
                    id,
                    Expected::Stream {
                        dict: Box::new(dict),
                        length: stream.data.len(),
                    },
                ));
                at
            }
            Item::Repaired(_, fresh) => {
                rewritten += 1;
                let file = plan.source()?;
                let source = plan.source_id(number)?;
                let parsed = file
                    .get(source)?
                    .ok_or_else(|| internal(format!("no object body {number}")))?;
                let value = || {
                    file.raw_value(source)?
                        .ok_or_else(|| internal(format!("no value of object {number}")))
                };
                match &parsed.body {
                    // Т11: словарь заново с прямым `/Length`, данные исходные.
                    Body::Stream(stream) if fresh => {
                        let dict = with_length(&stream.dict, stream.data.len())?;
                        let (at, _) = out.stream(id, &dict, &stream.data)?;
                        composed.push((
                            id,
                            Expected::Stream {
                                dict: Box::new(dict),
                                length: stream.data.len(),
                            },
                        ));
                        at
                    }
                    // Т11: новый заголовок, словарь байтами исходника, исходные данные.
                    Body::Stream(stream) => {
                        let at = out.raw_stream(id, &value()?, &stream.data);
                        composed.push((
                            id,
                            Expected::Stream {
                                dict: Box::new(stream.dict.clone()),
                                length: stream.data.len(),
                            },
                        ));
                        at
                    }
                    // Т11: новый заголовок, байты значения, `endobj`.
                    Body::Object(_) => {
                        let at = out.wrapped(id, &value()?);
                        composed.push((id, Expected::Object(parsed.clone())));
                        at
                    }
                }
            }
        };
        offsets.insert(number, (id.r#gen, at));
        out.check()?;
    }
    for (container, number) in containers.iter().zip(base..) {
        let id = ObjId::new(number, 0);
        let (dict, data) = object_stream(container, compress)?;
        let (at, _) = out.stream(id, &dict, &data)?;
        offsets.insert(number, (0, at));
        composed.push((
            id,
            Expected::Stream {
                dict: Box::new(dict),
                length: data.len(),
            },
        ));
        for (member, _, parsed) in &container.members {
            composed.push((ObjId::new(*member, 0), Expected::Object(parsed.clone())));
        }
        out.check()?;
    }

    let live = |number: u32| {
        offsets.contains_key(&number)
            || members.contains_key(&number)
            || (compact && number == xref_number)
    };
    let free = plan.free_entries(size, &live);
    let mut chain = free.keys().copied().chain(std::iter::once(0));
    let head = chain.next().unwrap_or(0);
    let xref = out.bytes.len();
    let mut dict = trailer(store, size)?;
    if compact {
        // Поток xref последним телом (§7.5.8): запись о себе — тип 1.
        let mut rows = vec![pack::Row {
            kind: 0,
            field: u64::from(head),
            third: 65535,
        }];
        for number in 1..size {
            rows.push(if let Some((r#gen, at)) = offsets.get(&number) {
                pack::Row {
                    kind: 1,
                    field: *at as u64,
                    third: u64::from(*r#gen),
                }
            } else if let Some((container, index)) = members.get(&number) {
                pack::Row {
                    kind: 2,
                    field: u64::from(*container),
                    third: u64::from(*index),
                }
            } else if number == xref_number {
                pack::Row {
                    kind: 1,
                    field: xref as u64,
                    third: 0,
                }
            } else {
                pack::Row {
                    kind: 0,
                    field: u64::from(chain.next().unwrap_or(0)),
                    third: u64::from(free.get(&number).copied().unwrap_or(0)),
                }
            });
        }
        let pack::XrefStream {
            data,
            decoded,
            keys,
        } = pack::xref_stream(&rows, compress)?;
        if structural(&containers, compress)? + decoded > store.limits.structural {
            return Err(limit(
                "xref stream and /ObjStm exceed the structural decompression limit",
            ));
        }
        let mut without_id = Vec::new();
        crate::write::dict(&mut without_id, &dict)?;
        let id = file_id(
            store,
            None,
            effective,
            out.bytes.get(..xref).unwrap_or_default(),
            &without_id,
            &mut warnings,
        );
        let mut pairs = vec![
            (Name::new("Type"), Object::Name(Name::new("XRef"))),
            (Name::new("Size"), Object::Int(i64::from(size))),
        ];
        pairs.extend(
            keys.iter()
                .filter(|(key, _)| key.as_bytes() == b"W")
                .cloned(),
        );
        pairs.extend(
            dict.iter()
                .filter(|(key, _)| key.as_bytes() != b"Size")
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        pairs.push((Name::new("ID"), id));
        pairs.extend(keys.into_iter().filter(|(key, _)| key.as_bytes() != b"W"));
        let stream = with_length(&Dict::from_pairs(pairs)?, data.len())?;
        out.stream(ObjId::new(xref_number, 0), &stream, &data)?;
    } else {
        // Таблица одной подсекцией `0 Size` (§7.5.4) и список свободных.
        out.bytes
            .extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
        out.bytes
            .extend_from_slice(format!("{head:010} 65535 f \n").as_bytes());
        for number in 1..size {
            let row = match offsets.get(&number) {
                Some((r#gen, at)) => {
                    if *at > 9_999_999_999 {
                        return Err(limit("body offset does not fit in an xref entry"));
                    }
                    format!("{at:010} {gen:05} n \n")
                }
                None => {
                    let r#gen = free.get(&number).copied().unwrap_or(0);
                    let next = chain.next().unwrap_or(0);
                    format!("{next:010} {gen:05} f \n")
                }
            };
            out.bytes.extend_from_slice(row.as_bytes());
        }
        out.check()?;
        // Трейлер и `/ID` (Р6).
        let mut without_id = Vec::new();
        crate::write::dict(&mut without_id, &dict)?;
        let id = file_id(
            store,
            None,
            effective,
            out.bytes.get(..xref).unwrap_or_default(),
            &without_id,
            &mut warnings,
        );
        dict.insert(Name::new("ID"), id);
        out.bytes.extend_from_slice(b"trailer\n");
        crate::write::dict(&mut out.bytes, &dict)?;
        out.bytes.push(b'\n');
    }
    out.tail(xref);
    out.check()?;

    let added = store
        .changes
        .iter()
        .filter(|(number, change)| {
            matches!(change, Change::Value(_))
                && plan.file.is_none_or(|file| {
                    !matches!(
                        file.index().entries.get(number),
                        Some(Entry::Direct { .. } | Entry::Packed { .. })
                    )
                })
        })
        .count();
    let freed = store
        .changes
        .values()
        .filter(|change| matches!(change, Change::Freed { .. }))
        .count();
    let summary = Summary {
        layout,
        version: effective,
        raw,
        rewritten,
        added,
        freed,
        dropped: plan.dropped,
        object_streams: containers.len(),
    };
    let bytes = crate::bytes::Bytes::from(out.bytes);
    // Проверка открывает выход: план и черновики до неё освобождаются (пик памяти, A8).
    drop(plan.items);
    drop(containers);
    if options.verify {
        let mut entries: BTreeMap<u32, (u16, Kind)> = offsets
            .into_iter()
            .map(|(number, (r#gen, _))| (number, (r#gen, Kind::Direct)))
            .collect();
        entries.extend(
            members
                .into_keys()
                .map(|number| (number, (0, Kind::Packed))),
        );
        verify::check(
            store,
            &bytes,
            &Expect {
                size,
                root,
                entries,
                sections: vec![xref],
                composed,
                previous: None,
            },
        )?;
    }
    Ok(Saved {
        bytes,
        warnings,
        summary,
    })
}

/// Словарь и данные нового `/ObjStm` (§7.5.7): пары «номер смещение» через пробел и
/// LF (`/First` — их длина), члены через LF; при `compress` — Flate.
fn object_stream(container: &Container, compress: bool) -> Result<(Dict, Vec<u8>), Error> {
    let (header, body) = object_stream_data(container);
    let int = |value: usize| Object::Int(i64::try_from(value).unwrap_or(i64::MAX));
    let mut pairs = vec![
        (Name::new("Type"), Object::Name(Name::new("ObjStm"))),
        (Name::new("N"), int(container.members.len())),
        (Name::new("First"), int(header.len())),
    ];
    let mut data = header;
    data.extend_from_slice(&body);
    if compress {
        pairs.push((Name::new("Filter"), Object::Name(Name::new("FlateDecode"))));
        data = pack::flate(&data)?;
    }
    let dict = with_length(&Dict::from_pairs(pairs)?, data.len())?;
    Ok((dict, data))
}

/// Оглавление и тело нового `/ObjStm`.
fn object_stream_data(container: &Container) -> (Vec<u8>, Vec<u8>) {
    let mut header = Vec::new();
    let mut body = Vec::new();
    for (index, (number, bytes, _)) in container.members.iter().enumerate() {
        if index > 0 {
            header.push(b' ');
        }
        header.extend_from_slice(format!("{number} {}", body.len()).as_bytes());
        body.extend_from_slice(bytes);
        body.push(b'\n');
    }
    header.push(b'\n');
    (header, body)
}

/// Распакованный размер новых `/ObjStm`.
fn structural(containers: &[Container], _compress: bool) -> Result<usize, Error> {
    Ok(containers
        .iter()
        .map(|container| {
            let (header, body) = object_stream_data(container);
            header.len() + body.len()
        })
        .sum())
}

impl<'a> Plan<'a> {
    pub(super) fn new(store: &'a Store) -> Self {
        let file = store.file();
        let mut plan = Plan {
            store,
            file,
            items: BTreeMap::new(),
            dropped: Dropped::default(),
            defects: BTreeSet::new(),
            targets: BTreeSet::new(),
            both: BTreeSet::new(),
        };
        if let Some(file) = file {
            let index = file.index();
            for (&number, entry) in &index.entries {
                if store.changes.contains_key(&number) {
                    continue;
                }
                match entry {
                    Entry::Direct { .. } if store.is_service(number) => {
                        // Контейнер живых членов: устройство раскладки байтов (§7.5.7).
                        plan.dropped.object_streams += 1;
                    }
                    Entry::Direct { r#gen, .. } => {
                        // Тело с починкой тела — Т11; тело с двумя поколениями (Т2) —
                        // тоже: заголовок выхода пишется заново (Т10).
                        let fix = file.body_fix(ObjId::new(number, *r#gen)).ok().flatten();
                        let item = match fix {
                            Some(fix) => Item::Repaired(*r#gen, fix.frame),
                            None if file.generations(number).is_some() => {
                                Item::Repaired(*r#gen, false)
                            }
                            None => Item::Raw(*r#gen),
                        };
                        plan.items.insert(number, item);
                    }
                    Entry::Packed { .. } => {
                        plan.items.insert(number, Item::Member);
                    }
                    Entry::ZeroOffset { .. } => {
                        plan.dropped.not_live += 1;
                        plan.defects.insert(number);
                    }
                    Entry::Service { .. } | Entry::Free { .. } => {}
                }
            }
            plan.dropped.xref_streams = index
                .revisions
                .iter()
                .filter(|revision| {
                    !matches!(revision.kind, SectionKind::Table | SectionKind::Rebuilt)
                })
                .count();
            for orphan in &index.orphans {
                let live = matches!(
                    index.entries.get(&orphan.num),
                    Some(Entry::Direct { .. } | Entry::Packed { .. })
                );
                if !live && plan.defects.insert(orphan.num) {
                    plan.dropped.not_live += 1;
                }
            }
        }
        for (&number, change) in &store.changes {
            if let Change::Value(value) = change {
                plan.items.insert(number, Item::Value(value.r#gen));
            }
        }
        plan
    }

    fn source(&self) -> Result<&'a File, Error> {
        self.file.ok_or_else(|| internal("no source"))
    }

    /// Номер с поколением записи входа: так читается тело исходника, какое бы поколение
    /// ни получило в выходе (Т10).
    fn source_id(&self, number: u32) -> Result<ObjId, Error> {
        match self.source()?.index().entries.get(&number) {
            Some(Entry::Direct { r#gen, .. } | Entry::ZeroOffset { r#gen }) => {
                Ok(ObjId::new(number, *r#gen))
            }
            _ => Err(internal(format!("no input entry of object {number}"))),
        }
    }

    /// Номера записываемых тел с двумя поколениями (Т2, вид `generation`).
    fn two_generations(&self) -> BTreeMap<u32, (u16, u16)> {
        let Some(file) = self.file else {
            return BTreeMap::new();
        };
        self.items
            .iter()
            .filter(|(_, item)| matches!(item, Item::Repaired(..)))
            .filter_map(|(&number, _)| file.generations(number).map(|pair| (number, pair)))
            .collect()
    }

    /// Ссылка записывается: из трейлера или из объекта плана.
    fn written(&self, from: Option<u32>) -> bool {
        from.is_none_or(|from| self.items.contains_key(&from))
    }

    /// Р3а: номер со смещением 0, на который ссылается трейлер или объект плана, чьё
    /// тело найдено сканом, — в план (`Raw` или Т11) и из дефектов; ссылки найденного
    /// тела — к `referrers`, их цели-кандидаты — тем же правилом, номер — один раз. Не
    /// найдено или нужен вид `duplicate` — номер остаётся дефектом; прочая ошибка —
    /// наружу.
    fn zeros(&mut self, referrers: &mut Referrers) -> Result<(), Error> {
        let Some(file) = self.file else {
            return Ok(());
        };
        let zero_gen = |number: u32| match file.index().entries.get(&number) {
            Some(Entry::ZeroOffset { r#gen }) => Some(*r#gen),
            _ => None,
        };
        let mut queue: VecDeque<u32> = self
            .defects
            .iter()
            .copied()
            .filter(|number| {
                zero_gen(*number).is_some()
                    && referrers
                        .get(number)
                        .is_some_and(|refs| refs.iter().any(|(_, from)| self.written(*from)))
            })
            .collect();
        let mut seen = BTreeSet::new();
        while let Some(number) = queue.pop_front() {
            let Some(r#gen) = zero_gen(number) else {
                continue;
            };
            if !seen.insert(number) || !self.defects.contains(&number) {
                continue;
            }
            let id = ObjId::new(number, r#gen);
            if file.zero_found(id)? == ZeroFound::Missing {
                continue;
            }
            self.defects.remove(&number);
            self.dropped.not_live = self.dropped.not_live.saturating_sub(1);
            let item = match file.body_fix(id)? {
                Some(fix) => Item::Repaired(r#gen, fix.frame),
                None => Item::Raw(r#gen),
            };
            self.items.insert(number, item);
            let parsed = file
                .get(id)?
                .ok_or_else(|| internal(format!("no body {number} found")))?;
            let mut found = Vec::new();
            match &parsed.body {
                Body::Object(object) => visit_refs(object, &mut |target| found.push(target)),
                Body::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        visit_refs(value, &mut |target| found.push(target));
                    }
                }
            }
            for target in found {
                if !self.targets.contains(&target.num) {
                    continue;
                }
                referrers
                    .entry(target.num)
                    .or_default()
                    .push((target, Some(number)));
                if self.defects.contains(&target.num) && !seen.contains(&target.num) {
                    queue.push_back(target.num);
                }
            }
        }
        Ok(())
    }

    /// Т10: поколение выхода тела с двумя поколениями — поколение записываемых ссылок
    /// на номер до чистки: одно из {E, H} — оно, ссылок нет — E. Ссылки на оба — при
    /// чистке выбор после неё (обход идёт по обоим), без чистки — отказ.
    fn choose_generations(&mut self, referrers: &Referrers, strip: bool) -> Result<(), Error> {
        for (number, (entry, header)) in self.two_generations() {
            let (by_entry, by_header) = self.referenced(referrers, number, entry, header);
            let chosen = match (by_entry, by_header) {
                (true, true) if strip => {
                    self.both.insert(number);
                    entry
                }
                (true, true) => return Err(both_generations(number, entry, header)),
                (false, true) => header,
                _ => entry,
            };
            if let Some(Item::Repaired(r#gen, _)) = self.items.get_mut(&number) {
                *r#gen = chosen;
            }
        }
        Ok(())
    }

    /// Есть ли записываемые ссылки на номер с поколением записи и с поколением заголовка.
    fn referenced(
        &self,
        referrers: &Referrers,
        number: u32,
        entry: u16,
        header: u16,
    ) -> (bool, bool) {
        let refs = referrers.get(&number).map_or(&[][..], Vec::as_slice);
        let has = |r#gen: u16| {
            refs.iter()
                .any(|(id, from)| id.r#gen == r#gen && self.written(*from))
        };
        (has(entry), has(header))
    }

    /// После чистки (или вместо неё): Т10 «ссылки на оба поколения» — отказ, если
    /// записываются обе, иначе поколение оставшихся; нечитаемое тело исходника в плане —
    /// отказ (Р5). Правленый номер (`put`, `free`) телом исходника не пишется.
    fn after_strip(&mut self, referrers: &Referrers) -> Result<(), Error> {
        let Some(file) = self.file else {
            return Ok(());
        };
        for number in std::mem::take(&mut self.both) {
            let Some((entry, header)) = file.generations(number) else {
                continue;
            };
            if !self.items.contains_key(&number) {
                continue;
            }
            let chosen = match self.referenced(referrers, number, entry, header) {
                (true, true) => return Err(both_generations(number, entry, header)),
                (false, true) => header,
                _ => entry,
            };
            if let Some(Item::Repaired(r#gen, _)) = self.items.get_mut(&number) {
                *r#gen = chosen;
            }
        }
        for id in file.unreadable() {
            if self.items.get(&id.num).is_some_and(|item| item.source()) {
                let why = file
                    .get(id)
                    .err()
                    .map(|error| error.message)
                    .unwrap_or_default();
                return Err(repaired_refusal(format!(
                    "object body {} {} is unreadable: {why}",
                    id.num, id.r#gen
                )));
            }
        }
        Ok(())
    }

    fn id(&self, number: u32) -> Option<ObjId> {
        self.items
            .get(&number)
            .map(|item| ObjId::new(number, item.r#gen()))
    }

    /// Убрать номер из выхода: свободная запись с поколением +1.
    fn drop_item(&mut self, number: u32) {
        self.items.remove(&number);
    }

    /// Словарь линеаризации и hint-потоки (Р4; F.3.3, F.3.6, табл. F.1, F.2). Проход по
    /// ссылкам — один, общий с Р8, только если есть кандидаты или дефектные номера; его
    /// итог — ссылки на кандидатов и дефектные номера.
    fn linearization(&mut self, warnings: &mut Vec<Warning>) -> Result<Referrers, Error> {
        let mut dict = None;
        let mut hints: Vec<(ObjId, bool)> = Vec::new();
        let mut lengths: Vec<(ObjId, ObjId)> = Vec::new();
        if let Some(file) = self.file {
            self.candidates(file, &mut dict, &mut hints, &mut lengths);
        }
        let generations = self.two_generations();
        if dict.is_none() && self.defects.is_empty() && generations.is_empty() {
            return Ok(Referrers::new());
        }
        let mut candidates: BTreeSet<u32> = dict.iter().map(|id| id.num).collect();
        candidates.extend(hints.iter().map(|(id, _)| id.num));
        candidates.extend(lengths.iter().map(|(id, _)| id.num));
        let mut interesting: BTreeSet<u32> = self.defects.clone();
        interesting.extend(generations.keys().copied());
        interesting.extend(candidates.iter().copied());
        let referrers = self.references(&interesting)?;
        self.targets = interesting;
        // Внешняя ссылка — из трейлера или из записываемого объекта вне кандидатов.
        let external = |target: u32| -> Option<Option<u32>> {
            referrers.get(&target).and_then(|refs| {
                refs.iter()
                    .find(|(_, from)| from.is_none_or(|from| !candidates.contains(&from)))
                    .map(|(_, from)| *from)
            })
        };
        let kept = |id: ObjId, why: String, warnings: &mut Vec<Warning>| {
            warnings.push(
                Warning::new(
                    "pdf.linearization",
                    format!(
                        "linearization parameter dictionary or hint stream {} {} not dropped: {why}",
                        id.num, id.r#gen
                    ),
                )
                .at(Some(id), 0),
            );
        };
        let place = |from: Option<u32>| match from {
            Some(number) => format!("it is referenced by object {number}"),
            None => String::from("it is referenced by the trailer"),
        };
        let mut dropped = Vec::new();
        if let Some(id) = dict {
            match external(id.num) {
                Some(from) => kept(id, place(from), warnings),
                None => dropped.push(id),
            }
        }
        let mut dropped_hints = BTreeSet::new();
        for &(id, primary_without_s) in &hints {
            match external(id.num) {
                Some(from) => kept(id, place(from), warnings),
                None if primary_without_s => kept(
                    id,
                    String::from("primary hint stream has no /S (Table F.2)"),
                    warnings,
                ),
                None => {
                    dropped.push(id);
                    dropped_hints.insert(id.num);
                }
            }
        }
        for &(id, hint) in &lengths {
            let only_hints = referrers.get(&id.num).is_none_or(|refs| {
                refs.iter()
                    .all(|(_, from)| from.is_some_and(|from| dropped_hints.contains(&from)))
            });
            if dropped_hints.contains(&hint.num) && only_hints {
                dropped.push(id);
            }
        }
        dropped.sort_unstable();
        dropped.dedup();
        for id in &dropped {
            self.drop_item(id.num);
        }
        self.dropped.linearization = dropped;
        Ok(referrers)
    }

    /// Р8: ссылка из трейлера или записываемого объекта на номер, не живой из-за
    /// дефекта, — отказ: в выходе она стала бы ссылкой на свободный номер (молчаливая
    /// починка).
    fn defective_references(&self, referrers: &Referrers) -> Result<(), Error> {
        for &number in &self.defects {
            let Some(refs) = referrers.get(&number) else {
                continue;
            };
            for (target, from) in refs {
                let written = from.is_none_or(|from| self.items.contains_key(&from));
                if written {
                    let place = match from {
                        Some(from) => format!("from object {from}"),
                        None => String::from("from the trailer"),
                    };
                    return Err(malformed(format!(
                        "reference to object {} {}, which is not in use in the input (entry with offset 0 or body outside the xref tables), {place}",
                        target.num, target.r#gen
                    )));
                }
            }
        }
        Ok(())
    }

    /// Кандидаты линеаризации: словарь — живое прямое тело с наименьшим смещением в
    /// первых 1 024 байтах со словарём `/Linearized`; hint-потоки — живые прямые потоки
    /// ровно на смещениях `/H`; их косвенный `/Length` внутри диапазона `/H`. Правленое
    /// пользователем — не кандидат.
    fn candidates(
        &self,
        file: &File,
        dict: &mut Option<ObjId>,
        hints: &mut Vec<(ObjId, bool)>,
        lengths: &mut Vec<(ObjId, ObjId)>,
    ) {
        let direct = |number: u32| match file.index().entries.get(&number) {
            Some(Entry::Direct { r#gen, span }) => Some((ObjId::new(number, *r#gen), span.start)),
            _ => None,
        };
        let Some((first, start)) = file
            .index()
            .entries
            .iter()
            .filter_map(|(&number, entry)| match entry {
                Entry::Direct { r#gen, span } => Some((ObjId::new(number, *r#gen), span.start)),
                _ => None,
            })
            .min_by_key(|(_, start)| *start)
        else {
            return;
        };
        // Тело с починкой тела — тоже нетронутое: до `choose_generations` его поколение —
        // поколение записи входа.
        let untouched = |id: ObjId| {
            matches!(self.items.get(&id.num),
                Some(Item::Raw(r#gen) | Item::Repaired(r#gen, _)) if *r#gen == id.r#gen)
        };
        if start >= 1024 || !untouched(first) {
            return;
        }
        let Ok(Some(parsed)) = file.get(first) else {
            return;
        };
        let Body::Object(Object::Dict(linearized)) = &parsed.body else {
            return;
        };
        if !linearized.contains_key(b"Linearized") {
            return;
        }
        *dict = Some(first);
        let Some(Object::Array(h)) = linearized.get(b"H") else {
            return;
        };
        let numbers = h
            .iter()
            .map(|item| item.as_int().and_then(|value| usize::try_from(value).ok()))
            .collect::<Option<Vec<_>>>();
        let ranges: Vec<(usize, usize)> = match numbers.as_deref() {
            Some([offset, length]) => vec![(*offset, *length)],
            Some([offset1, length1, offset2, length2]) => {
                vec![(*offset1, *length1), (*offset2, *length2)]
            }
            _ => return,
        };
        for (position, (offset, length)) in ranges.into_iter().enumerate() {
            let Some(hint) = file
                .index()
                .entries
                .iter()
                .find_map(|(&number, entry)| match entry {
                    Entry::Direct { r#gen, span } if span.start == offset => {
                        Some(ObjId::new(number, *r#gen))
                    }
                    _ => None,
                })
            else {
                continue;
            };
            if !untouched(hint) || hint == first {
                continue;
            }
            let Ok(Some(parsed)) = file.get(hint) else {
                continue;
            };
            let Body::Stream(stream) = &parsed.body else {
                continue;
            };
            let primary_without_s = position == 0 && !stream.dict.contains_key(b"S");
            hints.push((hint, primary_without_s));
            if let Some(target) = file.length_ref(hint)
                && let Some((target, at)) = direct(target.num).filter(|(id, _)| *id == target)
                && untouched(target)
                && (offset..offset.saturating_add(length)).contains(&at)
            {
                lengths.push((target, hint));
            }
        }
    }

    /// Ссылки на номера `targets` из трейлера выхода (`None`) и записываемых объектов:
    /// цель → (ссылка, откуда). Объекты с ошибкой `get` пропускаются: их ссылок не видно.
    fn references(&self, targets: &BTreeSet<u32>) -> Result<Referrers, Error> {
        let mut found = Referrers::new();
        let mut note = |from: Option<u32>, value: &Object| {
            visit_refs(value, &mut |id| {
                if targets.contains(&id.num) {
                    found.entry(id.num).or_default().push((id, from));
                }
            });
        };
        for (key, value) in self.store.trailer().iter() {
            if !crate::store::WRITER_KEYS.contains(&key.as_bytes()) {
                note(None, value);
            }
        }
        for &number in self.items.keys() {
            let Some(id) = self.id(number) else {
                continue;
            };
            let Ok(Some(parsed)) = self.store.get(id) else {
                continue;
            };
            match &parsed.body {
                Body::Object(object) => note(Some(number), object),
                Body::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        note(Some(number), value);
                    }
                }
            }
        }
        Ok(found)
    }

    /// `strip_unreachable` (Р10): недостижимое не пишется.
    fn strip(&mut self) -> Result<(), Error> {
        let (reached, _) = self.reachable()?;
        let unreachable: Vec<u32> = self
            .items
            .keys()
            .copied()
            .filter(|number| !reached.contains(number))
            .collect();
        self.dropped.unreachable = unreachable.len();
        for number in unreachable {
            self.drop_item(number);
        }
        Ok(())
    }

    /// Достижимые номера (Р10): обход в ширину от ссылок трейлера выхода; достижимый
    /// объект с ошибкой `get` — отказ. Номер встаёт в очередь один раз: очередь не
    /// длиннее числа объектов, сколько бы ссылок ни было. Итог — достигнутые номера и
    /// наибольшая длина очереди.
    pub(super) fn reachable(&self) -> Result<(BTreeSet<u32>, usize), Error> {
        let mut queue = VecDeque::new();
        let mut queued = BTreeSet::new();
        for (key, value) in self.store.trailer().iter() {
            if !crate::store::WRITER_KEYS.contains(&key.as_bytes()) {
                visit_refs(value, &mut |id| self.enqueue(id, &mut queued, &mut queue));
            }
        }
        let mut peak = queue.len();
        let mut reached = BTreeSet::new();
        while let Some(id) = queue.pop_front() {
            let parsed = match self.store.get(id) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => continue,
                Err(error)
                    if self
                        .file
                        .is_some_and(|file| file.unreadable().any(|u| u == id)) =>
                {
                    // Нечитаемое тело перестройки (Р5): дефект входа, а не правки.
                    return Err(repaired_refusal(format!(
                        "reachable object body {} {} is unreadable: {}",
                        id.num, id.r#gen, error.message
                    )));
                }
                Err(error) => {
                    return Err(malformed(format!(
                        "reachable object {} {} is unreadable, the unreachable cannot be determined: {}",
                        id.num, id.r#gen, error.message
                    )));
                }
            };
            reached.insert(id.num);
            let mut push = |id| self.enqueue(id, &mut queued, &mut queue);
            match &parsed.body {
                Body::Object(object) => visit_refs(object, &mut push),
                Body::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        visit_refs(value, &mut push);
                    }
                }
            }
            peak = peak.max(queue.len());
        }
        Ok((reached, peak))
    }

    /// В очередь обхода — ссылка на записываемый объект, если номера там ещё не было.
    fn enqueue(&self, id: ObjId, queued: &mut BTreeSet<u32>, queue: &mut VecDeque<ObjId>) {
        // Т10: на номер ссылаются оба поколения — обход идёт по обоим.
        let both = self.both.contains(&id.num)
            && self
                .file
                .and_then(|file| file.generations(id.num))
                .is_some_and(|(entry, header)| id.r#gen == entry || id.r#gen == header);
        if (self.id(id.num) == Some(id) || both) && queued.insert(id.num) {
            queue.push_back(id);
        }
    }

    /// Члены новых `/ObjStm` (Р7): не потоки, поколение 0, не одна ссылка, `get` без
    /// ошибки; по возрастанию номера, не больше 100 в контейнере. Сумма распакованных
    /// `/ObjStm` с запасом на поток xref — не больше `structural`: объект, с которым она
    /// превысила бы предел, и все следующие остаются прямыми. Член исходного `/ObjStm` с
    /// ошибкой `get` — отказ (Р8).
    fn pack(&self, size: u32) -> Result<Vec<Container>, Error> {
        let rows = (size as usize)
            .saturating_add(self.items.len() / MEMBERS + 2)
            .saturating_mul(XREF_ROW);
        let budget = self.store.limits.structural.saturating_sub(rows);
        let mut used = 0usize;
        let mut containers: Vec<Container> = Vec::new();
        let mut current = Vec::new();
        let mut full = false;
        let base = self
            .store
            .next
            .max(self.file.map_or(0, |file| file.index().size));
        for (&number, &item) in &self.items {
            let id = ObjId::new(number, item.r#gen());
            let member = match item {
                Item::Raw(0) | Item::Repaired(0, _) => {
                    let file = self.source()?;
                    // Т11: не поток с починкой тела — членом, как нетронутое.
                    let source = self.source_id(number)?;
                    match file.get(source) {
                        Ok(Some(parsed)) if packable(&parsed.body) => file
                            .raw_value(source)?
                            .map(|bytes| (bytes.into_owned(), parsed)),
                        _ => None,
                    }
                }
                Item::Member => {
                    let file = self.source()?;
                    let parsed = file
                        .get(id)?
                        .ok_or_else(|| internal(format!("no compressed object {number}")))?;
                    if packable(&parsed.body) {
                        file.raw(id)?.map(|bytes| (bytes.into_owned(), parsed))
                    } else {
                        None
                    }
                }
                Item::Value(0) => match self.store.changes.get(&number) {
                    Some(Change::Value(value)) if packable(&value.parsed.body) => {
                        let Body::Object(object) = &value.parsed.body else {
                            continue;
                        };
                        let mut bytes = Vec::new();
                        crate::write::object(&mut bytes, object)?;
                        Some((bytes, value.parsed.clone()))
                    }
                    _ => None,
                },
                _ => None,
            };
            let Some((bytes, parsed)) = member else {
                continue;
            };
            // Пара «номер смещение» с разделителем, байты и LF.
            let cost = bytes.len() + 1 + 24;
            if full || used + cost > budget {
                full = true;
                continue;
            }
            used += cost;
            current.push((number, bytes, parsed));
            if current.len() == MEMBERS {
                containers.push(Container {
                    number: 0,
                    members: std::mem::take(&mut current),
                });
            }
        }
        if !current.is_empty() {
            containers.push(Container {
                number: 0,
                members: current,
            });
        }
        for (container, number) in containers.iter_mut().zip(base..) {
            container.number = number;
        }
        Ok(containers)
    }

    /// Нетронутые потоки, чей косвенный `/Length` изменён, освобождён или не
    /// записывается, — словарь заново с прямым `/Length` (Р4).
    fn relength(&mut self) {
        let Some(file) = self.file else {
            return;
        };
        let kept = |target: ObjId| {
            self.items
                .get(&target.num)
                .is_some_and(|item| item.source())
        };
        let changed: Vec<u32> = self
            .items
            .iter()
            .filter_map(|(&number, item)| match item {
                Item::Raw(r#gen) => {
                    let target = file.length_ref(ObjId::new(number, *r#gen))?;
                    (!kept(target)).then_some(number)
                }
                // Т11: косвенный `/Length`, который в выход не идёт, — словарь заново.
                Item::Repaired(_, false) => {
                    let target = file.length_ref(self.source_id(number).ok()?)?;
                    (!kept(target)).then_some(number)
                }
                _ => None,
            })
            .collect();
        for number in changed {
            if let Some(item) = self.items.get_mut(&number) {
                *item = match *item {
                    Item::Repaired(r#gen, _) => Item::Repaired(r#gen, true),
                    other => Item::Relength(other.r#gen()),
                };
            }
        }
    }

    /// Свободные записи `[1, size)` и их поколения (Р4): свободный в исходнике — его
    /// поколение; был живым или служебным и не записан, освобождён — +1 (не выше 65 535);
    /// не встречался — 0.
    fn free_entries(&self, size: u32, live: &impl Fn(u32) -> bool) -> BTreeMap<u32, u16> {
        let mut free = BTreeMap::new();
        for number in 1..size {
            if live(number) {
                continue;
            }
            let r#gen = match self.store.changes.get(&number) {
                Some(Change::Freed { r#gen }) => r#gen.saturating_add(1),
                Some(Change::Value(value)) => value.r#gen.saturating_add(1),
                None => match self.file.and_then(|file| file.index().entries.get(&number)) {
                    Some(Entry::Free { r#gen }) => *r#gen,
                    Some(
                        Entry::Direct { r#gen, .. }
                        | Entry::Service { r#gen }
                        | Entry::ZeroOffset { r#gen },
                    ) => r#gen.saturating_add(1),
                    Some(Entry::Packed { .. }) => 1,
                    None => 0,
                },
            };
            free.insert(number, r#gen);
        }
        free
    }
}

/// Т10: записываются ссылки на оба поколения тела — одна стала бы ссылкой на
/// неопределённый объект.
fn both_generations(number: u32, entry: u16, header: u16) -> Error {
    repaired_refusal(format!(
        "object {number} is referenced with both body generations, {entry} and {header}, while only one is in use in the output"
    ))
}

/// Значение можно положить в `/ObjStm` (§7.5.7): не поток и не одна ссылка.
fn packable(body: &Body) -> bool {
    matches!(body, Body::Object(object) if !matches!(object, Object::Ref(_)))
}

/// Все ссылки значения, без рекурсии.
pub(crate) fn visit_refs(value: &Object, visit: &mut impl FnMut(ObjId)) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Object::Ref(id) => visit(*id),
            Object::Array(items) => stack.extend(items.iter()),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
}
