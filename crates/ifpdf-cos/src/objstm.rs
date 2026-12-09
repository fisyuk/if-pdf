//! Object streams (§7.5.7). The header — `/N`, `/First`, the table of contents of N pairs — is
//! checked on open; the values of the compressed objects — on read.
use std::collections::BTreeSet;
use std::ops::Range;

use crate::error::{Error, Limits, limit, malformed};
use crate::lexer::{self, Lexer, delimiter, whitespace};
use crate::object::{ObjId, Object, Parsed, Values};

/// A decoded `/ObjStm` and the ranges of its compressed objects in the decoded data.
#[derive(Debug)]
pub(crate) struct Container {
    /// The stream itself: the number and the offset in the file.
    pub(crate) id: ObjId,
    pub(crate) offset: usize,
    pub(crate) data: Vec<u8>,
    /// The number of a compressed object and its bytes without outer white space.
    pub(crate) members: Vec<(u32, Range<usize>)>,
    /// The filter is outside Table 6 of ISO 32000-2 and the set holds `objstm`: the stream gives
    /// no objects, its compressed objects read as undefined ones (brief S1-95, R6).
    pub(crate) dropped: bool,
}

/// The `/ObjStm` table of contents: N pairs 'number, offset'; the offsets increase, the first is 0,
/// the numbers are not 0, less than `/Size` and not repeated.
pub(crate) fn read(
    id: ObjId,
    offset: usize,
    data: Vec<u8>,
    count: usize,
    first: usize,
    size: u32,
) -> Result<Container, Error> {
    let broken = || malformed("/ObjStm number–offset pairs do not match /N or /First");
    let bad_member = || malformed("invalid number or offset of a compressed object in /ObjStm");
    let (header, body) = data
        .split_at_checked(first)
        .ok_or_else(|| malformed("/First is beyond /ObjStm"))?;
    let mut lexer = Lexer::new(header, 0);
    let mut pairs: Vec<(u32, usize)> = Vec::with_capacity(count.min(header.len() / 4 + 1));
    let mut numbers = BTreeSet::new();
    for _ in 0..count {
        let number = unsigned(&mut lexer).ok_or_else(broken)?;
        let start = unsigned(&mut lexer).ok_or_else(broken)?;
        let number = u32::try_from(number).map_err(|_| bad_member())?;
        let start = usize::try_from(start).map_err(|_| bad_member())?;
        let ordered = pairs
            .last()
            .map_or(start == 0, |(_, previous)| start > *previous);
        if number == 0
            || number >= size
            || !numbers.insert(number)
            || !ordered
            || start >= body.len()
        {
            return Err(bad_member());
        }
        pairs.push((number, start));
    }
    if !matches!(lexer.next(), Ok(None))
        || (count == 0 && !body.iter().all(|byte| whitespace(*byte)))
        || (first > 0
            && header.last().is_some_and(|byte| !separator(*byte))
            && body.first().is_some_and(|byte| !separator(*byte)))
    {
        return Err(broken());
    }
    let mut members = Vec::with_capacity(pairs.len());
    let mut ordered = pairs.iter().peekable();
    while let Some(&(number, start)) = ordered.next() {
        let end = ordered.peek().map_or(body.len(), |(_, next)| *next);
        let span = body
            .get(start..end)
            .ok_or_else(|| malformed("compressed object of /ObjStm is out of bounds"))?;
        if ordered.peek().is_some()
            && span.last().is_some_and(|byte| !separator(*byte))
            && body.get(end).is_some_and(|byte| !separator(*byte))
        {
            return Err(malformed("compressed objects of /ObjStm are not separated"));
        }
        let lead = span.iter().take_while(|byte| whitespace(**byte)).count();
        let trail = span
            .iter()
            .rev()
            .take_while(|byte| whitespace(**byte))
            .count();
        let from = first + start + lead;
        let to = (first + end - trail).max(from);
        members.push((number, from..to));
    }
    Ok(Container {
        id,
        offset,
        data,
        members,
        dropped: false,
    })
}

fn separator(byte: u8) -> bool {
    whitespace(byte) || delimiter(byte)
}

fn unsigned(lexer: &mut Lexer<'_>) -> Option<u64> {
    let token = lexer.next().ok()??;
    if !token.is_unsigned(lexer.source()) {
        return None;
    }
    u64::try_from(lexer::integer(token.bytes(lexer.source())).ok()?).ok()
}

impl Container {
    /// An `/ObjStm` with an unknown filter read with the kind `objstm`: no objects (R6).
    pub(crate) fn dropped(id: ObjId, offset: usize) -> Self {
        Container {
            id,
            offset,
            data: Vec::new(),
            members: Vec::new(),
            dropped: true,
        }
    }

    /// The bytes of the compressed object `index`, if its number is `number`.
    pub(crate) fn member(&self, number: u32, index: u32) -> Result<&[u8], Error> {
        let (owner, span) = self
            .members
            .get(index as usize)
            .ok_or_else(|| malformed("xref index is beyond the /ObjStm number–offset pairs"))?;
        if *owner != number {
            return Err(malformed(
                "compressed object number does not match the /ObjStm slot",
            ));
        }
        self.data
            .get(span.clone())
            .ok_or_else(|| malformed("compressed object of /ObjStm goes beyond the stream"))
    }

    /// The value of a compressed object: exactly one value, not a single reference and not a
    /// stream. The items count toward `items_left`.
    pub(crate) fn parse(
        &self,
        id: ObjId,
        index: u32,
        limits: &Limits,
        items_left: &mut usize,
        numbers: bool,
    ) -> Result<Parsed, Error> {
        let offset = self.offset;
        let container = self.id.num;
        let span = self
            .members
            .get(index as usize)
            .map(|(_, span)| span.clone())
            .unwrap_or_default();
        let bytes = self
            .member(id.num, index)
            .map_err(|error| error.at(Some(id), offset))?;
        // The error offset of a compressed object is the offset of the stream itself in the file;
        // the place inside the decoded data is in the text.
        let mut values = Values::new(Lexer::new(bytes, 0), Some(id), limits, |at| at)
            .sharing(*items_left)
            .numbers(numbers);
        let parsed = values.single();
        *items_left = values.items_left;
        let place = |at: Option<usize>| {
            format!(
                "compressed object in /ObjStm {container}, byte {}",
                span.start + at.unwrap_or(0)
            )
        };
        let object = parsed.map_err(|error| Error {
            message: format!("{} ({})", error.message, place(error.offset)),
            offset: Some(offset),
            ..error
        })?;
        if matches!(object, Object::Ref(_)) {
            return Err(
                malformed("compressed object of /ObjStm is a single reference")
                    .at(Some(id), offset),
            );
        }
        let warnings = values
            .warnings
            .into_iter()
            .map(|warning| crate::error::Warning {
                text: format!("{} ({})", warning.text, place(warning.offset)),
                offset: Some(offset),
                ..warning
            })
            .collect();
        Ok(Parsed {
            body: crate::object::Body::Object(object),
            warnings,
            items: 1,
        })
    }
}

/// The limit of compressed objects of all `/ObjStm` of the file.
pub(crate) fn count_members(total: &mut usize, count: usize, limits: &Limits) -> Result<(), Error> {
    *total = total
        .checked_add(count)
        .filter(|total| *total <= limits.entries)
        .ok_or_else(|| limit("too many compressed objects of /ObjStm"))?;
    Ok(())
}
