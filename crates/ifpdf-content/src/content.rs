//! The unpacked content stream and the places in it.
//!
//! The `/Contents` parts are one stream (Table 30, §7.7.3.3): the parts are joined by one LF byte,
//! so a part boundary is a token separator (O1: a number torn by a boundary is two tokens, class
//! 2). A place is translated back into 'part, offset'.
use std::sync::Arc;

use ifpdf_cos::lexer::whitespace;

use crate::events::{Pos, Span, StreamRef};

/// The stream for execution: the bytes and the starts of the parts.
#[derive(Debug)]
pub(crate) struct Content {
    pub(crate) bytes: Arc<[u8]>,
    /// The start of each part in `bytes` and its stream; for a form and the others, one part with
    /// 0.
    parts: Vec<(usize, StreamRef)>,
    /// The stream for places when there are no parts (an empty `/Contents`).
    fallback: StreamRef,
}

impl Content {
    /// One stream of an object.
    pub(crate) fn single(bytes: Arc<[u8]>, stream: StreamRef) -> Content {
        Content {
            bytes,
            parts: vec![(0, stream)],
            fallback: stream,
        }
    }

    /// The `/Contents` parts joined by LF.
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

    /// The number of the part where `offset` lies.
    fn part(&self, offset: usize) -> Option<usize> {
        let at = self.parts.partition_point(|(start, _)| *start <= offset);
        at.checked_sub(1)
    }

    /// The place of byte `offset` of the joined stream.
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

    /// Whether `from` and the last byte `to - 1` lie in different parts: the token is torn by a
    /// part boundary.
    pub(crate) fn crosses(&self, from: usize, to: usize) -> bool {
        to > from + 1 && self.part(from) != self.part(to - 1)
    }

    /// Whether `offset` stands in the last part (or there are no parts).
    pub(crate) fn in_last_part(&self, offset: usize) -> bool {
        match self.part(offset) {
            Some(index) => index + 1 >= self.parts.len(),
            None => true,
        }
    }
}

/// Where the data of an inline image ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InlineEnd {
    /// The data `data_start..data_end`, followed by `EI`, the lexer at `next`.
    Found { data_end: usize, next: usize },
    /// The length without a filter did not match `W·H`: the end is at the first `EI` (class G).
    Mismatch { data_end: usize, next: usize },
    /// No `EI` to the end of the stream (class 2 for full data).
    Missing,
}

/// `EI` as a token from the position `at`: white-space, `EI`, then white-space, a delimiter or the
/// end.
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

/// D3 (g) of S1-149 (measure `s1149_a`, `g_eiq`): at the expected end `end` of an unfiltered
/// inline image of known length where [`ei_at`] fails, white space, `EI` and a word glued to it
/// up to white space, a delimiter or the end of the stream: the span of that word. Only the
/// interpreter calls it, under the gs reading, before [`inline_end`]; [`inline_end`],
/// [`search_ei`] and the edit scanner do not.
pub(crate) fn glued_ei(bytes: &[u8], end: usize) -> Option<(usize, usize)> {
    if ei_at(bytes, end).is_some() {
        return None;
    }
    let mut index = end;
    while bytes.get(index).copied().is_some_and(whitespace) {
        index += 1;
    }
    if bytes.get(index..index + 2) != Some(b"EI") {
        return None;
    }
    let word = index + 2;
    let stop = bytes
        .get(word..)?
        .iter()
        .position(|byte| ifpdf_cos::lexer::boundary(*byte))
        .map_or(bytes.len(), |offset| word + offset);
    (stop > word).then_some((word, stop))
}

/// The first `EI` after `from`: white-space, `EI`, white-space, a delimiter or the end.
/// Returns (the end of the data, the position after `EI`).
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

/// The end of the data of an inline image from `data_start`. `expected` is the length without a
/// filter (`H · ⌈W · components · BPC / 8⌉`), `None` with a filter or an unknown length: the end is
/// looked up by `EI` between white-space.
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

/// Where an unfiltered inline image whose first `EI` comes before its W·H bytes ends (rule I, brief
/// S1-96 P2, measures `s196_e1_tail`), as Ghostscript reads it: the data is the W·H bytes from
/// `data_start` past that `EI`, or up to the end of the stream if fewer, and the content goes on
/// right after them (no `EI` can follow there: `inline_end` would have found it). `None` keeps the
/// refusal: an end other than `Mismatch`, a filter or an unknown length (`expected` is `None`), a
/// first `EI` at or after the W·H bytes ("longer"), a `/L` or `/Length` key (`length_key`, PDF 2.0,
/// not measured), or W·H bytes that cross a boundary of the `/Contents` parts. The interpreter
/// (`ops.rs`) and the edit scanner (`edit/scan.rs`) both resume here, so an edit never reads image
/// bytes as operators.
pub(crate) fn past_ei(
    content: &Content,
    bi: usize,
    data_start: usize,
    expected: Option<u128>,
    end: InlineEnd,
    length_key: bool,
) -> Option<usize> {
    let InlineEnd::Mismatch { data_end, .. } = end else {
        return None;
    };
    if length_key {
        return None;
    }
    let whole = usize::try_from(expected?)
        .ok()
        .and_then(|length| data_start.checked_add(length))?;
    if data_end >= whole {
        return None;
    }
    let whole = whole.min(content.bytes.len());
    (!content.crosses(bi, whole)).then_some(whole)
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
        // Without a filter the length is 5: '\0 EI\xff' is data, then EI.
        assert_eq!(
            inline_end(bytes, 3, Some(5)),
            InlineEnd::Found {
                data_end: 8,
                next: 11
            }
        );
        // With a filter: the first EI between white-space and before a token boundary.
        assert_eq!(
            inline_end(bytes, 3, None),
            InlineEnd::Found {
                data_end: 8,
                next: 11
            }
        );
        // The length did not match: the end is at the first EI.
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
