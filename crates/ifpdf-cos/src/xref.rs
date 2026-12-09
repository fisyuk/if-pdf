//! Xref sections: a classic table (§7.5.4) with a trailer (§7.5.5) and an xref stream (§7.5.8). The
//! section entries are parsed here, the merge of the chain is in [`crate::file`].
use std::collections::BTreeMap;

use crate::error::{Error, ErrorKind, Limits, Warning, limit, malformed, quote, unsupported};
use crate::lexer::{Lexer, boundary, whitespace};
use crate::object::{Dict, ObjId, Object, Values};
use crate::repair::RepairKind;

/// A section entry before the merge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Raw {
    Free {
        r#gen: u16,
    },
    Direct {
        offset: usize,
        r#gen: u16,
    },
    Packed {
        stream: u32,
        index: u32,
    },
    /// An entry `n` at offset 0 (`pdf.xref_zero`).
    Zero {
        r#gen: u16,
    },
}

/// A classic table and its trailer.
#[derive(Debug)]
pub(crate) struct Table {
    pub(crate) start: usize,
    /// The end `>>` of the trailer.
    pub(crate) end: usize,
    pub(crate) entries: BTreeMap<u32, Raw>,
    /// Subsections: the first number and the number of entries.
    pub(crate) subsections: Vec<(u32, u32)>,
    pub(crate) trailer: Dict,
    pub(crate) warnings: Vec<Warning>,
}

pub(crate) fn xref_entry() -> Error {
    malformed("invalid classic xref table entry")
}

/// A classic table at `offset` with its own limit `Limits::value_items` of the trailer.
#[cfg(test)]
pub(crate) fn read_table(
    bytes: &[u8],
    offset: usize,
    marker: usize,
    limits: &Limits,
    remaining: &mut usize,
) -> Result<Table, Error> {
    read_table_counted(
        false,
        bytes,
        offset,
        marker,
        limits,
        remaining,
        &mut limits.value_items.clone(),
    )
}

/// A classic table at `offset`. The word `xref` stands exactly at `offset`; for the newest section
/// white space is allowed before it (`pdf.startxref`) — the caller checks that. The trailer items
/// count toward the shared open counter `items_left`. `fix_entry` — the kind `xref_entry` (G7): a
/// 19-byte entry (one EOL byte) and an in-use object 0 are read (as free), one warning
/// `pdf.repair_xref_entry` per section.
pub(crate) fn read_table_counted(
    fix_entry: bool,
    bytes: &[u8],
    offset: usize,
    marker: usize,
    limits: &Limits,
    remaining: &mut usize,
    items_left: &mut usize,
) -> Result<Table, Error> {
    let source = bytes.get(..marker).unwrap_or_default();
    if !keyword_at(source, offset, b"xref") {
        return Err(malformed("/Prev does not point to an xref section").offset(offset));
    }
    let mut cursor = offset + b"xref".len();
    let mut entries = BTreeMap::new();
    let mut subsections = Vec::new();
    let mut warnings = Vec::new();
    let (mut fixed_at, mut fixed_rows) = (None, 0usize);
    loop {
        cursor = skip_whitespace(source, cursor);
        if keyword_at(source, cursor, b"trailer") {
            let at = cursor + b"trailer".len();
            let mut values =
                Values::new(Lexer::new(source, at), None, limits, |at| at).sharing(*items_left);
            let parsed = values.value();
            *items_left = values.items_left;
            let trailer = match parsed {
                Ok(Some(Object::Dict(dict))) => dict,
                Ok(_) => return Err(malformed("unreadable trailer").offset(at)),
                Err(error) if error.kind == ErrorKind::Malformed => {
                    return Err(Error {
                        message: format!("unreadable trailer: {}", error.message),
                        ..error
                    });
                }
                Err(error) => return Err(error),
            };
            warnings.extend(values.warnings);
            if let Some(first) = fixed_at {
                warnings.push(
                    Warning::new(
                        RepairKind::XrefEntry.code(),
                        format!(
                            "classic xref table entries of 19 bytes or in-use object 0: {fixed_rows}"
                        ),
                    )
                    .at(None, first),
                );
            }
            return Ok(Table {
                start: offset,
                end: values.lexer.position(),
                entries,
                subsections,
                trailer,
                warnings,
            });
        }
        if cursor >= source.len() {
            return Err(malformed("missing trailer").offset(cursor));
        }
        let header = cursor;
        let (first, after) = digits(source, cursor).ok_or_else(|| xref_entry().offset(header))?;
        let gap = skip_whitespace(source, after);
        if gap == after {
            return Err(xref_entry().offset(header));
        }
        let (count, after) = digits(source, gap).ok_or_else(|| xref_entry().offset(header))?;
        let first = u32::try_from(first).map_err(|_| xref_entry().offset(header))?;
        let count = u32::try_from(count).map_err(|_| xref_entry().offset(header))?;
        if count as usize > limits.entries.saturating_sub(entries.len()) {
            return Err(limit("too many xref entries").offset(header));
        }
        *remaining = remaining
            .checked_sub(count as usize)
            .ok_or_else(|| limit("xref chain entry limit exceeded").offset(header))?;
        subsections.push((first, count));
        cursor = skip_whitespace(source, after);
        for index in 0..count {
            let at = cursor;
            let number = first
                .checked_add(index)
                .ok_or_else(|| xref_entry().offset(at))?;
            let standard = source
                .get(at..at + 20)
                .ok_or_else(xref_entry)
                .and_then(|row| entry(row, number));
            let (raw, written, width) = match standard {
                Ok((raw, written)) => (raw, written, 20),
                Err(error) => match fix_entry.then(|| fixed_entry(source, at, number)).flatten() {
                    Some(fixed) => {
                        if fixed_at.is_none() {
                            fixed_at = Some(at);
                        }
                        fixed_rows += 1;
                        fixed
                    }
                    None => return Err(error.offset(at)),
                },
            };
            // Warnings are by the generation from the file, before clamping (brief S1-34, R6): for
            // object 0 the former `pdf.xref_free0` (65536 is also 'not 65535'), for the other free
            // ones above 65535 — `pdf.xref_free_gen`.
            match raw {
                Raw::Zero { .. } => warnings.push(
                    Warning::new("pdf.xref_zero", "xref entry n with offset 0")
                        .at(Some(ObjId::new(number, 0)), at),
                ),
                Raw::Free { r#gen } if number == 0 && written != u32::from(u16::MAX) => warnings
                    .push(
                        Warning::new("pdf.xref_free0", "object 0 generation is not 65535")
                            .at(Some(ObjId::new(0, r#gen)), at),
                    ),
                Raw::Free { r#gen } if written > u32::from(u16::MAX) => warnings.push(
                    free_gen(number, u64::from(written)).at(Some(ObjId::new(number, r#gen)), at),
                ),
                _ => {}
            }
            if entries.insert(number, raw).is_some() {
                return Err(malformed(format!(
                    "invalid classic xref table entry: number {number} is repeated"
                ))
                .offset(at));
            }
            cursor = at + width;
        }
    }
}

/// A free xref entry with a generation above 65535 (§7.5.4: 'The maximum generation number is
/// 65,535'): read with generation 65535, gs is silent (brief S1-34, R6; measurement Sh0.5).
fn free_gen(number: u32, written: u64) -> Warning {
    Warning::new(
        "pdf.xref_free_gen",
        format!(
            "free xref entry of object {number} has generation {written} greater than 65535 (ISO 32000-1 §7.5.4); read as 65535, as gs does"
        ),
    )
}

/// An entry of exactly 20 bytes: 10 digits, SP, 5 digits, SP, `n` or `f`, a two-byte EOL — SP CR,
/// SP LF or CR LF (§7.5.4). The result is the entry and the generation as written: for a free entry
/// above 65535 — clamped to 65535 (R6), for an in-use one — a refusal.
fn entry(row: &[u8], number: u32) -> Result<(Raw, u32), Error> {
    let [field @ .., b' ', g0, g1, g2, g3, g4, b' ', kind, e0, e1] = row else {
        return Err(xref_entry());
    };
    let generation = [*g0, *g1, *g2, *g3, *g4];
    if field.len() != 10
        || !field.iter().chain(&generation).all(u8::is_ascii_digit)
        || !matches!((e0, e1), (b' ', b'\r') | (b' ', b'\n') | (b'\r', b'\n'))
    {
        return Err(xref_entry());
    }
    let offset = field.iter().fold(0usize, |value, digit| {
        value * 10 + usize::from(digit - b'0')
    });
    let r#gen = generation
        .iter()
        .fold(0u32, |value, digit| value * 10 + u32::from(digit - b'0'));
    let written = r#gen;
    if *kind == b'f' {
        let r#gen = u16::try_from(r#gen).unwrap_or(u16::MAX);
        return Ok((Raw::Free { r#gen }, written));
    }
    let r#gen = u16::try_from(r#gen).map_err(|_| xref_entry())?;
    match kind {
        b'n' if number == 0 => Err(malformed(
            "invalid classic xref table entry: object 0 is not free",
        )),
        b'n' if offset == 0 => Ok((Raw::Zero { r#gen }, written)),
        b'n' => Ok((Raw::Direct { offset, r#gen }, written)),
        _ => Err(xref_entry()),
    }
}

/// The kind `xref_entry`: a 20-byte entry with an in-use object 0 is free; a 19-byte entry — 10
/// digits, SP, 5 digits, SP, `n` or `f`, CR or LF. The result is the entry, the generation and the
/// width.
fn fixed_entry(source: &[u8], at: usize, number: u32) -> Option<(Raw, u32, usize)> {
    let free0 = |row: &[u8]| {
        let mut row = row.to_vec();
        if number == 0
            && let Some(kind) = row.get_mut(17)
            && *kind == b'n'
        {
            *kind = b'f';
        }
        entry(&row, number).ok()
    };
    if let Some(row) = source.get(at..at + 20)
        && let Some((raw, written)) = free0(row)
    {
        return Some((raw, written, 20));
    }
    let row = source.get(at..at + 19)?;
    if !matches!(row.get(18), Some(b'\r' | b'\n')) {
        return None;
    }
    let mut padded = row.get(..18)?.to_vec();
    padded.extend_from_slice(b" \n");
    free0(&padded).map(|(raw, written)| (raw, written, 19))
}

/// Digits at `at`, followed by a token boundary.
fn digits(source: &[u8], at: usize) -> Option<(u64, usize)> {
    let run = source
        .get(at..)?
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if run == 0 || run > 19 || source.get(at + run).is_some_and(|byte| !boundary(*byte)) {
        return None;
    }
    let value = source
        .get(at..at + run)?
        .iter()
        .fold(0u64, |value, digit| value * 10 + u64::from(digit - b'0'));
    Some((value, at + run))
}

pub(crate) fn skip_whitespace(source: &[u8], at: usize) -> usize {
    at + source
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| whitespace(**byte))
        .count()
}

/// The keyword `word` at `at`, followed by a token boundary or the end.
pub(crate) fn keyword_at(source: &[u8], at: usize, word: &[u8]) -> bool {
    source.get(at..).is_some_and(|rest| rest.starts_with(word))
        && source
            .get(at + word.len())
            .is_none_or(|byte| boundary(*byte))
}

/// Xref stream entries (§7.5.8.2–7.5.8.3, Tables 17–18) from the decoded data.
pub(crate) struct StreamLayout {
    pub(crate) widths: [usize; 3],
    pub(crate) row: usize,
    pub(crate) ranges: Vec<(u32, u32)>,
    pub(crate) predictor: bool,
}

impl StreamLayout {
    pub(crate) fn count(&self) -> usize {
        self.ranges.iter().map(|(_, count)| *count as usize).sum()
    }

    /// The expected size of the decoded data.
    pub(crate) fn expected(&self) -> Option<usize> {
        self.count()
            .checked_mul(self.row.checked_add(usize::from(self.predictor))?)
    }
}

pub(crate) fn structural_limit() -> Error {
    limit("total decompression budget for xref and /ObjStm exceeded")
}

/// `/W`, `/Index` and the predictor of the xref stream dictionary. The keys of Table 17 are direct.
pub(crate) fn stream_layout(
    dict: &Dict,
    size: u32,
    max_entries: usize,
) -> Result<StreamLayout, Error> {
    if size == 0 {
        return Err(malformed("zero /Size of the xref stream"));
    }
    let widths = direct_integers(dict, b"W")?.ok_or_else(|| malformed("missing /W"))?;
    let [kind, data, generation] = widths.as_slice() else {
        return Err(malformed("/W must contain three widths"));
    };
    if *data == 0 {
        return Err(malformed("zero width of a required /W field"));
    }
    let row = kind
        .checked_add(*data)
        .and_then(|row| row.checked_add(*generation))
        .ok_or_else(structural_limit)?;
    let index = direct_integers(dict, b"Index")?.unwrap_or_else(|| vec![0, size as usize]);
    let (pairs, remainder) = index.as_chunks::<2>();
    if pairs.is_empty() || !remainder.is_empty() {
        return Err(malformed(
            "/Index must contain pairs of index and entry count",
        ));
    }
    let mut end = 0usize;
    let mut count = 0usize;
    let mut ranges = Vec::with_capacity(pairs.len());
    for &[start, length] in pairs {
        let next = start
            .checked_add(length)
            .ok_or_else(|| malformed("/Index overflow"))?;
        // A subsection of zero entries is allowed (Table 17).
        if start < end || next > size as usize {
            return Err(malformed("overlapping or invalid /Index ranges"));
        }
        end = next;
        count += length;
        if count > max_entries {
            return Err(limit("too many xref stream entries"));
        }
        ranges.push((start as u32, length as u32));
    }
    let predictor = png_predictor(dict, row)?;
    Ok(StreamLayout {
        widths: [*kind, *data, *generation],
        row,
        ranges,
        predictor,
    })
}

/// Xref stream entries and warnings about them. Type 3 and above is a refusal (case 4: Ghostscript
/// repairs the xref). A free entry with a generation above 65535 — 65535 and `pdf.xref_free_gen`
/// for any number, 0 too (R6).
pub(crate) fn stream_entries(
    data: &[u8],
    layout: &StreamLayout,
    size: u32,
) -> Result<(BTreeMap<u32, Raw>, Vec<Warning>), Error> {
    let mut warnings = Vec::new();
    let row = layout.row;
    let data = if layout.predictor {
        undo_png(data, row)?
    } else {
        data.to_vec()
    };
    let mut records = data.chunks_exact(row.max(1));
    let mut entries = BTreeMap::new();
    let [kind_width, data_width, gen_width] = layout.widths;
    for &(start, length) in &layout.ranges {
        for number in start..start + length {
            let record = records
                .next()
                .ok_or_else(|| malformed("incomplete xref entry"))?;
            let (kind, rest) = big_endian(record, kind_width)?;
            let (field, rest) = big_endian(rest, data_width)?;
            let (third, _) = big_endian(rest, gen_width)?;
            let kind = if kind_width == 0 { 1 } else { kind };
            let raw = match kind {
                0 if field < u64::from(size) => {
                    if third > u64::from(u16::MAX) {
                        warnings.push(free_gen(number, third));
                    }
                    Raw::Free {
                        r#gen: u16::try_from(third).unwrap_or(u16::MAX),
                    }
                }
                1 if number != 0 && field > 0 && third <= u64::from(u16::MAX) => Raw::Direct {
                    offset: usize::try_from(field).map_err(|_| malformed("invalid xref offset"))?,
                    r#gen: third as u16,
                },
                2 if number != 0 && field > 0 && field < u64::from(size) => Raw::Packed {
                    stream: field as u32,
                    index: u32::try_from(third)
                        .map_err(|_| malformed("invalid index in /ObjStm"))?,
                },
                // §7.5.8.3: an entry of another type is a reference to the null object.
                3.. => {
                    warnings.push(Warning::new(
                        "pdf.xref_type",
                        format!(
                            "xref stream entry {number} of type {kind} is a reference to null (§7.5.8.3)"
                        ),
                    ));
                    Raw::Free { r#gen: 0 }
                }
                _ => return Err(malformed("invalid xref entry type or fields")),
            };
            entries.insert(number, raw);
        }
    }
    Ok((entries, warnings))
}

fn big_endian(bytes: &[u8], width: usize) -> Result<(u64, &[u8]), Error> {
    let (field, rest) = bytes
        .split_at_checked(width)
        .ok_or_else(|| malformed("incomplete xref column"))?;
    let value = field
        .iter()
        .try_fold(0u64, |value, byte| {
            value.checked_mul(256)?.checked_add(u64::from(*byte))
        })
        .ok_or_else(|| malformed("xref field too large"))?;
    Ok((value, rest))
}

/// The standard filter names: Table 6 of ISO 32000-2 (§7.4.1).
const STANDARD_FILTERS: [&[u8]; 10] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"LZWDecode",
    b"FlateDecode",
    b"RunLengthDecode",
    b"CCITTFaxDecode",
    b"JBIG2Decode",
    b"DCTDecode",
    b"JPXDecode",
    b"Crypt",
];

/// The first `/Filter` name of a structural stream outside Table 6 of ISO 32000-2, a name or an
/// item of an array: an unknown filter (brief S1-95, R6). A standard filter the engine does not
/// decode here is not unknown: it stays `pdf.unsupported` with any set.
pub(crate) fn unknown_filter(dict: &Dict) -> Option<&[u8]> {
    match dict.get(b"Filter")? {
        Object::Array(filters) => filters.iter().find_map(unknown_name),
        other => unknown_name(other),
    }
}

fn unknown_name(object: &Object) -> Option<&[u8]> {
    match object {
        Object::Name(name) if !STANDARD_FILTERS.contains(&name.as_bytes()) => Some(name.as_bytes()),
        _ => None,
    }
}

/// The filter of a structural stream: none or one FlateDecode; `/DecodeParms` is a dictionary.
pub(crate) struct StructuralFilter {
    pub(crate) flate: bool,
    pub(crate) params: Option<Dict>,
}

/// `/Filter` and `/DecodeParms` of a structural stream are direct values.
pub(crate) fn structural_filter(dict: &Dict) -> Result<StructuralFilter, Error> {
    let mut array = false;
    let flate = match direct(dict, b"Filter")? {
        None | Some(Object::Null) => false,
        Some(Object::Name(name)) if name.as_bytes() == b"FlateDecode" => true,
        Some(Object::Array(filters)) => {
            array = true;
            match filters.as_slice() {
                [Object::Name(name)] if name.as_bytes() == b"FlateDecode" => true,
                _ => return Err(unsupported("structural stream filter chain")),
            }
        }
        _ => return Err(unsupported("structural stream filter")),
    };
    let params = match direct(dict, b"DecodeParms")? {
        None | Some(Object::Null) => None,
        Some(Object::Dict(params)) if flate && !array => Some(params.clone()),
        Some(Object::Array(items)) if array => match items.as_slice() {
            [Object::Dict(params)] => Some(params.clone()),
            [Object::Null] => None,
            _ => return Err(unsupported("structural stream /DecodeParms")),
        },
        _ => return Err(unsupported("structural stream /DecodeParms")),
    };
    Ok(StructuralFilter { flate, params })
}

impl StructuralFilter {
    pub(crate) fn parameter(&self, key: &[u8], default: usize) -> Result<usize, Error> {
        match &self.params {
            Some(params) => Ok(optional_int(params, key)?.unwrap_or(default)),
            None => Ok(default),
        }
    }
}

fn png_predictor(dict: &Dict, width: usize) -> Result<bool, Error> {
    let filter = structural_filter(dict)?;
    match filter.parameter(b"Predictor", 1)? {
        1 => Ok(false),
        10..=15
            if filter.parameter(b"Colors", 1)? == 1
                && filter.parameter(b"BitsPerComponent", 8)? == 8
                && filter.parameter(b"Columns", 1)? == width =>
        {
            Ok(true)
        }
        _ => Err(unsupported("xref stream predictor parameters")),
    }
}

fn undo_png(data: &[u8], width: usize) -> Result<Vec<u8>, Error> {
    let mut output: Vec<u8> = Vec::with_capacity(data.len());
    for row in data.chunks_exact(width + 1) {
        let (filter, row) = row
            .split_first()
            .ok_or_else(|| malformed("empty PNG predictor row"))?;
        let start = output.len();
        for (column, &value) in row.iter().enumerate() {
            let left = if column == 0 {
                0
            } else {
                output.last().copied().unwrap_or(0)
            };
            let up = start
                .checked_sub(width)
                .and_then(|row| output.get(row + column))
                .copied()
                .unwrap_or(0);
            let upper_left = if column == 0 {
                0
            } else {
                start
                    .checked_sub(width)
                    .and_then(|row| output.get(row + column - 1))
                    .copied()
                    .unwrap_or(0)
            };
            let prediction = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => u8::midpoint(left, up),
                4 => paeth(left, up, upper_left),
                _ => return Err(malformed("unknown PNG predictor row filter")),
            };
            output.push(value.wrapping_add(prediction));
        }
    }
    Ok(output)
}

fn paeth(left: u8, up: u8, upper_left: u8) -> u8 {
    let value = i16::from(left) + i16::from(up) - i16::from(upper_left);
    let a = value.abs_diff(i16::from(left));
    let b = value.abs_diff(i16::from(up));
    let c = value.abs_diff(i16::from(upper_left));
    if a <= b && a <= c {
        left
    } else if b <= c {
        up
    } else {
        upper_left
    }
}

/// A direct value of a key: a reference is an error.
pub(crate) fn direct<'a>(dict: &'a Dict, key: &[u8]) -> Result<Option<&'a Object>, Error> {
    match dict.get(key) {
        Some(Object::Ref(_)) => Err(malformed(format!(
            "parameter /{} must be a direct value",
            quote(key)
        ))),
        value => Ok(value),
    }
}

/// A direct non-negative integer or its absence.
pub(crate) fn optional_int(dict: &Dict, key: &[u8]) -> Result<Option<usize>, Error> {
    let name = quote(key);
    match dict.get(key) {
        None => Ok(None),
        Some(Object::Int(value)) => usize::try_from(*value)
            .map(Some)
            .map_err(|_| malformed(format!("/{name} must be a non-negative integer"))),
        Some(_) => Err(malformed(format!("/{name} must be a direct integer"))),
    }
}

pub(crate) fn required_int(dict: &Dict, key: &[u8]) -> Result<usize, Error> {
    optional_int(dict, key)?
        .ok_or_else(|| malformed(format!("missing /{} in the dictionary", quote(key))))
}

fn direct_integers(dict: &Dict, key: &[u8]) -> Result<Option<Vec<usize>>, Error> {
    let name = quote(key);
    match direct(dict, key)? {
        None => Ok(None),
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match item {
                Object::Int(value) => usize::try_from(*value)
                    .map_err(|_| malformed(format!("/{name} must be a non-negative integer"))),
                _ => Err(malformed(format!("/{name} must contain direct integers"))),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(malformed(format!("/{name} must be an array"))),
    }
}

/// The name `value` of the key `key` is direct.
pub(crate) fn direct_name(dict: &Dict, key: &[u8], value: &[u8]) -> bool {
    matches!(dict.get(key), Some(Object::Name(name)) if name.as_bytes() == value)
}

/// The `/Root` reference of the trailer or of the xref stream dictionary.
pub(crate) fn root_of(dict: &Dict) -> Result<Option<ObjId>, Error> {
    match dict.get(b"Root") {
        Some(Object::Ref(id)) => Ok(Some(*id)),
        Some(_) => Err(malformed("/Root must be a reference")),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
