//! Перестройка таблицы xref сканом файла (бриф S1-61, Р3, вид `xref`).
//!
//! Цепочка не читается (закрытый список причин [`Cause`]) — таблица строится заново по
//! лексическому скану ([`crate::scan`]) и заменяет цепочку целиком: последнее тело
//! номера, члены найденных `/ObjStm` сильнее прямых тел, трейлер — последний кандидат с
//! `/Root`, без трейлеров — каталог с наибольшим номером.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use super::{
    Base, Cache, Cause, Entry, File, Found, History, Index, Kind, Located, Opener, Revision,
    SectionKind, container_offset, encrypted, header, is_catalog,
};
use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, Limits, Warning, limit, malformed};
use crate::indirect::{self, HeadKind, Length};
use crate::lexer::whitespace;
use crate::object::{Dict, Name, ObjId, Object};
use crate::objstm::Container;
use crate::repair::{Repair, RepairKind};
use crate::scan::{self, Header, Scan};
use crate::xref::{Raw, direct_name, optional_int, root_of};

/// Перестроить таблицу входа `input`, у которого `%PDF-` на `pct` (Т7: смещения от `%`).
pub(super) fn rebuild(
    input: Bytes,
    limits: &Limits,
    repair: Repair,
    pct: usize,
    cause: Cause,
) -> Result<File, Error> {
    let base = if pct == 0 {
        Base::Start
    } else {
        Base::Percent(pct)
    };
    let bytes = match base {
        Base::Percent(pct) => input.tail(pct),
        Base::Start | Base::Zero(_) => input.clone(),
    };
    let mut warnings = Vec::new();
    let header = header(&bytes, &mut warnings)?;
    if pct > 0 {
        warnings.push(
            Warning::new(
                "pdf.header",
                format!("{pct} bytes before %PDF-; offsets are from % (§7.5.2)"),
            )
            .at(None, 0),
        );
    }
    warnings.push(
        Warning::new(
            RepairKind::Xref.code(),
            format!("xref table rebuilt by scanning the file: {}", cause.text()),
        )
        .at(None, 0),
    );
    let scan = scan::scan(&bytes, 0, limits)?;
    let opener = Opener {
        marker: bytes.len(),
        bytes,
        input,
        limits: *limits,
        repair,
        start: 0,
        warnings,
        structural_left: limits.structural,
        items_left: limits.value_items,
        header,
        xref: 0,
        lengths: BTreeMap::new(),
        packed_lengths: BTreeMap::new(),
        cause: None,
        tolerant: true,
        unreadable: BTreeMap::new(),
        keywords: None,
    };
    opener.rebuild(&scan)
}

/// Член `/ObjStm`, найденный перестройкой.
#[derive(Clone, Copy)]
struct Member {
    stream: u32,
    index: u32,
    /// Смещение `/ObjStm`.
    container: usize,
}

impl Opener {
    /// Вид нужен перестройке: вне набора — отказ с именем вида (Р1).
    fn need(&self, kind: RepairKind, what: &str) -> Result<(), Error> {
        if self.repair.contains(kind) {
            Ok(())
        } else {
            Err(malformed(format!(
                "xref rebuild needs kind {}: {what}",
                kind.name()
            )))
        }
    }

    fn rebuild(mut self, scan: &Scan) -> Result<File, Error> {
        let headers = &scan.headers;
        let length = self.bytes.len();
        // Граница тела — начало следующего заголовка скана или конец файла.
        let bound = |i: usize| headers.get(i + 1).map_or(length, |next| next.start);
        let span = |i: usize, header: &Header| header.start..header.end.unwrap_or_else(|| bound(i));

        // Индекс, п. 1: последнее тело номера; тела различаются — вид `duplicate`.
        let mut winners: BTreeMap<u32, usize> = BTreeMap::new();
        let mut differ = BTreeSet::new();
        for (i, head) in headers.iter().enumerate() {
            if head.id.num == 0 {
                continue;
            }
            if let Some(previous) = winners.insert(head.id.num, i)
                && let Some(before) = headers.get(previous)
                && self.bytes.get(span(previous, before)) != self.bytes.get(span(i, head))
            {
                differ.insert(head.id.num);
            }
        }
        if winners.len() > self.limits.entries {
            return Err(limit("too many objects during the xref rebuild"));
        }
        let winner = |num: u32| {
            winners
                .get(&num)
                .and_then(|&i| headers.get(i).map(|h| (i, h)))
        };

        // Тела: ошибка тела — нечитаемое тело (п. 2), а не отказ.
        let mut history = History::new();
        let mut found = BTreeMap::new();
        for (&num, &i) in &winners {
            let Some(head) = headers.get(i) else {
                continue;
            };
            history.insert(
                num,
                vec![(
                    0,
                    Kind::Live(Raw::Direct {
                        offset: head.start,
                        r#gen: head.id.r#gen,
                    }),
                )],
            );
            let limit = bound(i);
            let fix = indirect::Fix::of(self.repair);
            match indirect::scan_with(&self.bytes, head.start, limit, Some(head.id), false, fix) {
                Ok(parsed) => {
                    self.warnings.extend(parsed.warnings.iter().cloned());
                    let end = match parsed.kind {
                        HeadKind::Plain { end } => Some(end),
                        HeadKind::Stream { .. } => None,
                    };
                    found.insert(
                        head.start,
                        Found {
                            head: parsed,
                            offset: head.start,
                            section: 0,
                            live: true,
                            end,
                            data: None,
                            limit,
                        },
                    );
                }
                Err(error) if error.kind == ErrorKind::Malformed => {
                    self.unreadable.insert(num, error);
                }
                Err(error) => return Err(error),
            }
        }

        // Индекс, п. 3: найденные `/ObjStm`; битый — отказ (Г10).
        let mut containers: BTreeMap<usize, Arc<Container>> = BTreeMap::new();
        let mut members_total = 0;
        let streams = found
            .iter()
            .filter_map(|(&offset, body)| match &body.head.kind {
                HeadKind::Stream { dict, .. } => self
                    .bytes
                    .get(dict.clone())
                    .is_some_and(|bytes| contains(bytes, b"ObjStm"))
                    .then(|| (offset, body.head.id, dict.clone())),
                HeadKind::Plain { .. } => None,
            })
            .collect::<Vec<_>>();
        for (offset, id, range) in streams {
            let objstm = indirect::dictionary(
                &self.bytes,
                range,
                Some(id),
                &self.limits,
                &mut self.items_left,
            )
            .map_or_else(
                |error| {
                    if error.kind == ErrorKind::Limit {
                        Err(error)
                    } else {
                        Ok(false)
                    }
                },
                |(dict, _)| Ok(direct_name(&dict, b"Type", b"ObjStm")),
            )?;
            if objstm {
                let container = self.read_container(
                    &mut found,
                    &history,
                    offset,
                    u32::MAX,
                    &mut members_total,
                )?;
                containers.insert(offset, Arc::new(container));
            }
        }
        // В-0.2: член `/ObjStm` сильнее прямого тела при любом порядке; из двух `/ObjStm` —
        // поздний в файле. Номер самого `/ObjStm` членом не перекрывается.
        let mut packed: BTreeMap<u32, Member> = BTreeMap::new();
        let holders = containers
            .values()
            .map(|container| container.id.num)
            .collect::<BTreeSet<_>>();
        for (&offset, container) in &containers {
            for (index, (num, _)) in container.members.iter().enumerate() {
                if holders.contains(num) {
                    continue;
                }
                let index = u32::try_from(index)
                    .map_err(|_| limit("too many compressed objects of /ObjStm"))?;
                packed.insert(
                    *num,
                    Member {
                        stream: container.id.num,
                        index,
                        container: offset,
                    },
                );
            }
        }
        for (&num, member) in &packed {
            if let Some((_, head)) = winner(num) {
                let direct = found.get(&head.start).and_then(|body| {
                    self.bytes
                        .get(body.head.value.clone())
                        .map(|value| trim(value).to_vec())
                });
                let packed_bytes = containers
                    .get(&member.container)
                    .and_then(|container| container.member(num, member.index).ok());
                if direct.as_deref() != packed_bytes {
                    differ.insert(num);
                }
                found.remove(&head.start);
                self.unreadable.remove(&num);
            }
            history.insert(
                num,
                vec![(
                    0,
                    Kind::Live(Raw::Packed {
                        stream: member.stream,
                        index: member.index,
                    }),
                )],
            );
        }
        if winners.len() + packed.len() > self.limits.entries {
            return Err(limit("too many objects during the xref rebuild"));
        }
        if let Some(&first) = differ.first() {
            self.need(
                RepairKind::Duplicate,
                &format!("the object number {first} has different bodies"),
            )?;
            for &num in &differ {
                let at = winner(num).map_or(0, |(_, head)| head.start);
                let text = if packed.contains_key(&num) {
                    "the object number has different bodies; the compressed object of /ObjStm is taken"
                } else {
                    "the object number has different bodies; the last one in the file is taken"
                };
                self.warnings.push(
                    Warning::new(RepairKind::Duplicate.code(), text)
                        .at(Some(ObjId::new(num, 0)), at),
                );
            }
        }

        self.frame_streams(&mut found, &history, &containers)?;

        // Слитые записи: прямые тела (и нечитаемые) и члены `/ObjStm`.
        let mut entries = BTreeMap::new();
        for (&num, &i) in &winners {
            let Some(head) = headers.get(i) else {
                continue;
            };
            if packed.contains_key(&num) {
                continue;
            }
            let end = found
                .get(&head.start)
                .and_then(|body| body.end)
                .unwrap_or_else(|| span(i, head).end);
            entries.insert(
                num,
                Entry::Direct {
                    r#gen: head.id.r#gen,
                    span: head.start..end,
                },
            );
        }
        for (&num, member) in &packed {
            entries.insert(
                num,
                Entry::Packed {
                    stream: member.stream,
                    index: member.index,
                },
            );
        }
        let present = |id: ObjId| match entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) => *r#gen == id.r#gen,
            Some(Entry::Packed { .. }) => id.r#gen == 0,
            _ => false,
        };

        // Трейлер (Г4): кандидаты — словари после `trailer` и словарь потока xref на
        // `startxref`; берётся последний с `/Root`.
        let mut candidates = scan
            .trailers
            .iter()
            .map(|trailer| (trailer.at, trailer.dict.clone()))
            .collect::<Vec<_>>();
        // Каждое смещение — один раз: повторы `startxref` на одно место не умножают разбор.
        let starts = scan
            .startxrefs
            .iter()
            .filter_map(|&(_, value)| usize::try_from(value).ok().filter(|at| *at < length))
            .collect::<BTreeSet<_>>();
        let positions = past_trivia(&self.bytes, &starts);
        for at in positions {
            let Some(HeadKind::Stream { dict: range, .. }) =
                found.get(&at).map(|body| body.head.kind.clone())
            else {
                continue;
            };
            if let Some((dict, _)) = probe(indirect::dictionary(
                &self.bytes,
                range,
                None,
                &self.limits,
                &mut self.items_left,
            ))? && direct_name(&dict, b"Type", b"XRef")
            {
                candidates.push((at, dict));
            }
        }
        candidates.sort_by_key(|(at, _)| *at);
        candidates.dedup_by_key(|(at, _)| *at);
        let rooted = candidates
            .iter()
            .filter_map(|(at, dict)| root_of(dict).ok().flatten().map(|root| (*at, dict, root)))
            .collect::<Vec<_>>();
        let (mut trailer, mut root, trailer_at) = match rooted.last() {
            Some(&(at, dict, root)) => {
                if rooted.iter().any(|(_, _, other)| *other != root) {
                    self.need(
                        RepairKind::Trailer,
                        "trailers with /Root pointing to different objects",
                    )?;
                    self.warnings.push(
                        Warning::new(
                            RepairKind::Trailer.code(),
                            "trailers with /Root pointing to different objects; the last is taken",
                        )
                        .at(Some(root), at),
                    );
                }
                (dict.clone(), Some(root), at)
            }
            None if !candidates.is_empty() => {
                return Err(malformed("no /Root in the found trailers"));
            }
            None => (Dict::default(), None, 0),
        };
        if trailer.contains_key(b"Encrypt") {
            return Err(encrypted());
        }
        if let Some(id) = root {
            if !present(id) {
                return Err(
                    malformed("/Root of the found trailer points to a missing object")
                        .at(Some(id), trailer_at),
                );
            }
            if !self.catalog(&found, &containers, &history, &entries, id)? {
                root = None;
            }
        }
        let root = match root {
            Some(root) => root,
            None => {
                let id = self.find_catalog(&found, &entries)?;
                trailer.insert(Name::new(&b"Root"[..]), Object::Ref(id));
                id
            }
        };
        let highest = entries.keys().next_back().map_or(0, |num| num + 1);
        let declared = optional_int(&trailer, b"Size")
            .ok()
            .flatten()
            .and_then(|size| u32::try_from(size).ok());
        if declared.is_none() {
            trailer.insert(Name::new(&b"Size"[..]), Object::Int(i64::from(highest)));
        }
        // Р3, «Индекс», п. 5: `/Size` после перестройки номера не отсекает.
        let size = declared.unwrap_or(0).max(highest);

        let mut located = BTreeMap::new();
        let mut owners = BTreeMap::new();
        let mut length_holders: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        for body in found.into_values() {
            if let Some(data) = &body.data {
                owners.insert(data.start, body.head.id);
            }
            if let HeadKind::Stream {
                length: Length::Ref(target),
                ..
            } = body.head.kind
            {
                length_holders.entry(target).or_default().push(body.head.id);
            }
            located.insert(
                body.head.id.num,
                Located {
                    head: body.head,
                    data: body.data,
                },
            );
        }
        for holders in length_holders.values_mut() {
            holders.sort_unstable();
        }
        let containers = containers
            .into_values()
            .map(|container| (container.id.num, container))
            .collect::<BTreeMap<_, _>>();
        // Р7: порядок предупреждений — по смещению, затем по коду.
        self.warnings
            .sort_by(|a, b| (a.offset, a.code).cmp(&(b.offset, b.code)));
        Ok(File {
            header: self.header,
            index: Index {
                size,
                entries: entries.clone(),
                revisions: vec![Revision {
                    offset: 0,
                    kind: SectionKind::Rebuilt,
                    trailer,
                    entries,
                }],
                orphans: BTreeSet::new(),
            },
            root,
            warnings: self.warnings,
            structural_used: self.limits.structural - self.structural_left,
            limits: self.limits,
            repair: self.repair,
            located,
            containers,
            owners,
            orphan_offsets: BTreeMap::new(),
            length_holders,
            unreadable: self.unreadable,
            lazy: Default::default(),
            bytes: self.bytes,
            input: self.input,
            cache: Mutex::new(Cache::default()),
            #[cfg(any(test, feature = "testing"))]
            parses: Default::default(),
        })
    }

    /// Объект `id` — словарь с `/Type /Catalog`.
    fn catalog(
        &mut self,
        found: &BTreeMap<usize, Found>,
        containers: &BTreeMap<usize, Arc<Container>>,
        history: &History,
        entries: &BTreeMap<u32, Entry>,
        id: ObjId,
    ) -> Result<bool, Error> {
        let parsed = match entries.get(&id.num) {
            Some(Entry::Packed { stream, index }) => container_offset(history, 0, *stream)
                .and_then(|offset| containers.get(&offset))
                .map(|container| container.parse(id, *index, &self.limits, &mut self.items_left)),
            Some(Entry::Direct { span, .. }) => found.get(&span.start).map(|body| {
                indirect::parse_counted(
                    &self.bytes,
                    &body.head,
                    body.data.clone(),
                    &self.limits,
                    &mut self.items_left,
                )
            }),
            _ => None,
        };
        Ok(match parsed {
            Some(result) => probe(result)?.is_some_and(|parsed| is_catalog(&parsed.body)),
            None => false,
        })
    }

    /// Поиск каталога (Г4): прямые тела с `/Type /Catalog`, наибольший номер; члены
    /// `/ObjStm` не видны. Один — вид `catalog`, несколько — `catalog_choice`.
    fn find_catalog(
        &mut self,
        found: &BTreeMap<usize, Found>,
        entries: &BTreeMap<u32, Entry>,
    ) -> Result<ObjId, Error> {
        let mut catalogs = Vec::new();
        for (&num, entry) in entries {
            let Entry::Direct { r#gen, span } = entry else {
                continue;
            };
            let Some(body) = found.get(&span.start) else {
                continue;
            };
            if !matches!(body.head.kind, HeadKind::Plain { .. })
                || !self
                    .bytes
                    .get(body.head.value.clone())
                    .is_some_and(|value| contains(value, b"Catalog"))
            {
                continue;
            }
            let id = ObjId::new(num, *r#gen);
            if probe(indirect::parse_counted(
                &self.bytes,
                &body.head,
                None,
                &self.limits,
                &mut self.items_left,
            ))?
            .is_some_and(|parsed| is_catalog(&parsed.body))
            {
                catalogs.push((id, span.start));
            }
        }
        let Some(&(id, at)) = catalogs.last() else {
            return Err(malformed("xref rebuild: catalog not found"));
        };
        let kind = if catalogs.len() == 1 {
            RepairKind::Catalog
        } else {
            RepairKind::CatalogChoice
        };
        self.need(kind, "catalog found by search")?;
        let text = if catalogs.len() == 1 {
            String::from("catalog found by search")
        } else {
            format!(
                "{} catalogs found; the highest number is taken",
                catalogs.len()
            )
        };
        self.warnings
            .push(Warning::new(kind.code(), text).at(Some(id), at));
        Ok(id)
    }
}

/// Конец пробельных и комментариев от каждого начала `starts` — то же, что
/// `Lexer::skip_trivia` от каждого, но одним проходом вперёд (Р8): лексеры, которые в
/// одном байте оба в пробельных или оба в комментарии, дальше идут одинаково. Поэтому в
/// каждом байте не больше двух групп, и байт просматривается один раз, а не от каждого
/// начала заново (`n` начал в одном участке длиной `m` дали бы n·m).
fn past_trivia(bytes: &[u8], starts: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut ends = BTreeSet::new();
    let mut starts = starts.iter().copied().peekable();
    // Есть ли лексеры в пробельных (смотрят байт `at`) и внутри комментария.
    let (mut blank, mut comment) = (false, false);
    let mut at = 0;
    loop {
        if !blank && !comment {
            match starts.peek() {
                Some(&next) => at = at.max(next),
                None => break,
            }
        }
        while starts.next_if(|&start| start <= at).is_some() {
            blank = true;
        }
        let Some(&byte) = bytes.get(at) else {
            ends.insert(at);
            break;
        };
        // Комментарий кончается перед CR или LF; сам перевод строки — пробельный.
        if comment && (byte == b'\r' || byte == b'\n') {
            comment = false;
            blank = true;
        }
        if blank && !whitespace(byte) {
            blank = false;
            if byte == b'%' {
                comment = true;
            } else {
                ends.insert(at);
            }
        }
        at += 1;
    }
    // Начала за концом байтов (их отсекает вызов): лексер остаётся на месте.
    ends.extend(starts);
    ends
}

/// Пробный разбор перестройки в общем бюджете открытия (`Opener::items_left`): предел —
/// ошибка открытия (`pdf.limit`), иной отказ — «не то» (`None`).
fn probe<T>(result: Result<T, Error>) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind == ErrorKind::Limit => Err(error),
        Err(_) => Ok(None),
    }
}

/// Байты без пробельных по краям.
fn trim(bytes: &[u8]) -> &[u8] {
    let lead = bytes.iter().take_while(|byte| whitespace(**byte)).count();
    let trail = bytes
        .iter()
        .rev()
        .take_while(|byte| whitespace(**byte))
        .count();
    bytes
        .get(lead..bytes.len().saturating_sub(trail).max(lead))
        .unwrap_or_default()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::past_trivia;
    use crate::lexer::Lexer;

    /// Два пути к одному ответу: `past_trivia` — объединение `Lexer::skip_trivia` от
    /// каждого начала. Все строки до 6 байтов из пробельных, `%`, CR, LF и прочего байта;
    /// начала — каждое по одному, все сразу и через одно.
    #[test]
    fn past_trivia_is_skip_trivia() {
        let alphabet = *b" \t%\r\na";
        let skip = |bytes: &[u8], starts: &BTreeSet<usize>| {
            starts
                .iter()
                .map(|&start| {
                    let mut lexer = Lexer::new(bytes, start);
                    lexer.skip_trivia();
                    lexer.position()
                })
                .collect::<BTreeSet<_>>()
        };
        let mut strings = vec![Vec::new()];
        let mut checked = 0;
        for _ in 0..6 {
            strings = strings
                .iter()
                .flat_map(|prefix| {
                    alphabet
                        .iter()
                        .map(move |&byte| [prefix.as_slice(), &[byte]].concat())
                })
                .collect();
            for bytes in &strings {
                let all = (0..bytes.len()).collect::<BTreeSet<_>>();
                let even = (0..bytes.len()).step_by(2).collect::<BTreeSet<_>>();
                let single = (0..bytes.len()).map(|start| BTreeSet::from([start]));
                for starts in [all, even].into_iter().chain(single) {
                    assert_eq!(
                        past_trivia(bytes, &starts),
                        skip(bytes, &starts),
                        "{:?} от {starts:?}",
                        String::from_utf8_lossy(bytes)
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 300_000);
    }
}
