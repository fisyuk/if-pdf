//! Распакованный поток содержимого и места в нём.
//!
//! Части `/Contents` — один поток (табл. 30, §7.7.3.3): части склеиваются через один
//! байт LF, так что граница частей — разделитель лексем (О1: число, разорванное
//! границей, — две лексемы, класс 2). Место переводится обратно в «часть, смещение».
use std::sync::Arc;

use ifpdf_cos::lexer::whitespace;

use crate::events::{Pos, Span, StreamRef};

/// Поток для исполнения: байты и начала частей.
#[derive(Debug)]
pub(crate) struct Content {
    pub(crate) bytes: Arc<[u8]>,
    /// Начало каждой части в `bytes` и её поток; у формы и прочих — одна часть с 0.
    parts: Vec<(usize, StreamRef)>,
    /// Поток для мест, когда частей нет (пустой `/Contents`).
    fallback: StreamRef,
}

impl Content {
    /// Один поток объекта.
    pub(crate) fn single(bytes: Arc<[u8]>, stream: StreamRef) -> Content {
        Content {
            bytes,
            parts: vec![(0, stream)],
            fallback: stream,
        }
    }

    /// Части `/Contents`, склеенные через LF.
    pub(crate) fn joined(parts: Vec<(Arc<[u8]>, StreamRef)>, fallback: StreamRef) -> Content {
        if parts.len() == 1 {
            let mut parts = parts;
            if let Some((bytes, stream)) = parts.pop() {
                return Content::single(bytes, stream);
            }
            return Content::single(Arc::from(&b""[..]), fallback);
        }
        let total = parts
            .iter()
            .map(|(bytes, _)| bytes.len() + 1)
            .sum::<usize>();
        let mut joined = Vec::with_capacity(total);
        let mut starts = Vec::with_capacity(parts.len());
        for (index, (bytes, stream)) in parts.iter().enumerate() {
            if index > 0 {
                joined.push(b'\n');
            }
            starts.push((joined.len(), *stream));
            joined.extend_from_slice(bytes);
        }
        Content {
            bytes: joined.into(),
            parts: starts,
            fallback,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Номер части, где лежит `offset`.
    fn part(&self, offset: usize) -> Option<usize> {
        let at = self.parts.partition_point(|(start, _)| *start <= offset);
        at.checked_sub(1)
    }

    /// Место байта `offset` склеенного потока.
    pub(crate) fn pos(&self, offset: usize) -> Pos {
        match self.part(offset).and_then(|index| self.parts.get(index)) {
            Some((start, stream)) => Pos {
                stream: *stream,
                offset: (offset - start) as u64,
            },
            None => Pos {
                stream: self.fallback,
                offset: offset as u64,
            },
        }
    }

    pub(crate) fn span(&self, from: usize, to: usize) -> Span {
        Span {
            from: self.pos(from),
            to: self.pos(to),
        }
    }

    /// Лежат ли `from` и последний байт `to - 1` в разных частях: лексема разорвана
    /// границей частей.
    pub(crate) fn crosses(&self, from: usize, to: usize) -> bool {
        to > from + 1 && self.part(from) != self.part(to - 1)
    }

    /// Стоит ли `offset` в последней части (или частей нет).
    pub(crate) fn in_last_part(&self, offset: usize) -> bool {
        match self.part(offset) {
            Some(index) => index + 1 >= self.parts.len(),
            None => true,
        }
    }
}

/// Где кончаются данные встроенного изображения.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InlineEnd {
    /// Данные `data_start..data_end`, за ними `EI`, лексер — на `next`.
    Found { data_end: usize, next: usize },
    /// Длина без фильтра не совпала с `W·H`: конец по первому `EI` (класс Г).
    Mismatch { data_end: usize, next: usize },
    /// `EI` нет до конца потока (класс 2 у полных данных).
    Missing,
}

/// `EI` как лексема с позиции `at`: пробельные, `EI`, затем пробельный, разделитель
/// или конец.
fn ei_at(bytes: &[u8], at: usize) -> Option<usize> {
    let mut index = at;
    while bytes.get(index).copied().is_some_and(whitespace) {
        index += 1;
    }
    if bytes.get(index..index + 2) != Some(b"EI") {
        return None;
    }
    match bytes.get(index + 2) {
        None => Some(index + 2),
        Some(byte) if ifpdf_cos::lexer::boundary(*byte) => Some(index + 2),
        Some(_) => None,
    }
}

/// Первое `EI` после `from`: пробельный, `EI`, пробельный, разделитель или конец.
/// Возвращает (конец данных, позиция после `EI`).
fn search_ei(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut index = from;
    while let Some(found) = bytes
        .get(index..)
        .and_then(|rest| rest.windows(2).position(|pair| pair == b"EI"))
    {
        let at = index + found;
        let before = at.checked_sub(1).and_then(|prior| bytes.get(prior));
        let after = bytes.get(at + 2);
        let starts = at == from || before.copied().is_some_and(whitespace);
        let ends = after.is_none_or(|byte| ifpdf_cos::lexer::boundary(*byte));
        if starts && ends {
            let data_end = if at > from { at - 1 } else { at };
            return Some((data_end, at + 2));
        }
        index = at + 1;
    }
    None
}

/// Конец данных встроенного изображения с `data_start`. `expected` — длина без фильтра
/// (`H · ⌈W · компоненты · BPC / 8⌉`), `None` — с фильтром или длина неизвестна:
/// конец ищется по `EI` между пробельными.
pub(crate) fn inline_end(bytes: &[u8], data_start: usize, expected: Option<u128>) -> InlineEnd {
    if let Some(expected) = expected {
        let end = usize::try_from(expected)
            .ok()
            .and_then(|length| data_start.checked_add(length));
        if let Some(end) = end
            && end <= bytes.len()
        {
            if let Some(next) = ei_at(bytes, end) {
                return InlineEnd::Found {
                    data_end: end,
                    next,
                };
            }
            let rest = bytes.get(end..).unwrap_or_default();
            if rest.iter().all(|byte| whitespace(*byte)) {
                return InlineEnd::Missing;
            }
        }
        return match search_ei(bytes, data_start) {
            Some((data_end, next)) => InlineEnd::Mismatch { data_end, next },
            None => InlineEnd::Missing,
        };
    }
    match search_ei(bytes, data_start) {
        Some((data_end, next)) => InlineEnd::Found { data_end, next },
        None => InlineEnd::Missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_model::ObjId;

    fn stream(n: u32) -> StreamRef {
        StreamRef::Object(ObjId::new(n, 0))
    }

    #[test]
    fn joined_parts_map_back_to_their_streams() {
        let content = Content::joined(
            vec![
                (Arc::from(&b"1 0 0"[..]), stream(4)),
                (Arc::from(&b"0 k"[..]), stream(5)),
            ],
            stream(3),
        );
        assert_eq!(&*content.bytes, b"1 0 0\n0 k");
        assert_eq!(content.pos(4).stream, stream(4));
        assert_eq!(content.pos(5).offset, 5);
        assert_eq!(
            content.pos(6),
            Pos {
                stream: stream(5),
                offset: 0
            }
        );
        assert!(content.crosses(4, 7));
        assert!(!content.crosses(6, 9));
        assert!(content.in_last_part(7));
        assert!(!content.in_last_part(2));
    }

    #[test]
    fn inline_end_by_length_and_by_search() {
        let bytes = b"ID \x00 EI\xff EI Q";
        // Без фильтра длина 5: «\0 EI\xff» — данные, затем EI.
        assert_eq!(
            inline_end(bytes, 3, Some(5)),
            InlineEnd::Found {
                data_end: 8,
                next: 11
            }
        );
        // С фильтром — первое EI между пробельными и перед границей лексемы.
        assert_eq!(
            inline_end(bytes, 3, None),
            InlineEnd::Found {
                data_end: 8,
                next: 11
            }
        );
        // Длина не совпала: конец по первому EI.
        assert_eq!(
            inline_end(bytes, 3, Some(2)),
            InlineEnd::Mismatch {
                data_end: 8,
                next: 11
            }
        );
        assert_eq!(inline_end(b"ID \x00\x01", 3, Some(2)), InlineEnd::Missing);
        assert_eq!(
            inline_end(b"ID \x00\x01 EI", 3, Some(1_000_000_000_000)),
            InlineEnd::Mismatch {
                data_end: 5,
                next: 8
            }
        );
    }
}
