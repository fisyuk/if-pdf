//! Косвенный объект (§7.3.10) и рамка потока (§7.3.8): границы при открытии,
//! значение при чтении.
//!
//! При открытии проверяются только границы: `N G obj`, баланс скобок и закрытые строки,
//! рамка потока по `/Length`, `endobj`. Из словаря потока нужен только `/Length`: его
//! достаёт терпимый разбор — первое вхождение, как у Ghostscript.
use std::ops::Range;

use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, Limits, Warning, malformed};
use crate::lexer::{self, Lexer, Token, TokenKind, boundary, whitespace};
use crate::object::{Body, Dict, ObjId, Object, Parsed, Stream, Values};
use crate::repair::{Repair, RepairKind};

/// `/Length` потока: прямое целое или ссылка, которую разрешает вызывающий.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Length {
    Direct(usize),
    Ref(ObjId),
    /// `/Length` нет или он не целое и не ссылка: ошибка рамки, с видом `length` — граница
    /// по `endstream` (Р4).
    Missing,
}

/// Починки границы тела и рамки потока, включённые набором (S1-61, Р4, Т2).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Fix {
    pub(crate) length: bool,
    pub(crate) truncated: bool,
    pub(crate) endobj: bool,
    pub(crate) keyword: bool,
    pub(crate) generation: bool,
}

impl Fix {
    pub(crate) fn of(repair: Repair) -> Self {
        Self {
            length: repair.contains(RepairKind::Length),
            truncated: repair.contains(RepairKind::Truncated),
            endobj: repair.contains(RepairKind::Endobj),
            keyword: repair.contains(RepairKind::StreamKeyword),
            generation: repair.contains(RepairKind::Generation),
        }
    }

    fn frame(self) -> bool {
        self.length || self.truncated || self.endobj || self.keyword
    }
}

fn repaired(kind: RepairKind, what: &str, id: Option<ObjId>, at: usize) -> Warning {
    Warning::new(kind.code(), what).at(id, at)
}

/// Заголовок и граница значения косвенного объекта.
#[derive(Clone, Debug)]
pub(crate) struct Head {
    pub(crate) id: ObjId,
    /// Первая цифра N.
    pub(crate) start: usize,
    /// Лексемы значения: от `obj` до `endobj` или `stream`.
    pub(crate) value: Range<usize>,
    pub(crate) kind: HeadKind,
    pub(crate) warnings: Vec<Warning>,
}

#[derive(Clone, Debug)]
pub(crate) enum HeadKind {
    /// Конец `endobj`.
    Plain { end: usize },
    /// Словарь потока и конец слова `stream`.
    Stream {
        dict: Range<usize>,
        keyword: usize,
        length: Length,
    },
}

/// Рамка потока: данные ровно `/Length` байт и конец объекта.
#[derive(Clone, Debug)]
pub(crate) struct Frame {
    pub(crate) data: Range<usize>,
    pub(crate) end: usize,
    pub(crate) warnings: Vec<Warning>,
}

/// Слово конца тела, позиции которого собраны одним поиском (Р8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Word {
    Endstream,
    Endobj,
}

/// Как кончается поток.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Closing {
    /// `endobj` обязателен.
    Endobj,
    /// Секция-поток xref: без `endobj` — `pdf.endobj`.
    Section,
}

fn bad_header() -> Error {
    malformed("unreadable object header N G obj")
}

/// Заголовок и граница значения объекта на `offset`; байты дальше `limit` не читаются.
/// `lenient` разрешает пробельные и комментарии перед `N` (`pdf.xref_offset`).
pub(crate) fn scan(
    bytes: &[u8],
    offset: usize,
    limit: usize,
    expected: Option<ObjId>,
    lenient: bool,
) -> Result<Head, Error> {
    scan_with(bytes, offset, limit, expected, lenient, Fix::default())
}

/// [`scan`] с починками набора: вид `generation` — поколение заголовка может отличаться
/// от ожидаемого (номер — нет); вид `endobj` — значение без `endobj` кончается перед
/// заголовком следующего тела, `endstream` или границей `limit` (`pdf.repair_endobj`).
pub(crate) fn scan_with(
    bytes: &[u8],
    offset: usize,
    limit: usize,
    expected: Option<ObjId>,
    lenient: bool,
    fix: Fix,
) -> Result<Head, Error> {
    let source = bytes.get(..limit.min(bytes.len())).unwrap_or_default();
    let mut lexer = Lexer::new(source, offset);
    let mut warnings = Vec::new();
    if !source.get(offset).is_some_and(u8::is_ascii_digit) {
        lexer.skip_trivia();
        if !lenient
            || lexer.position() == offset
            || !source.get(lexer.position()).is_some_and(u8::is_ascii_digit)
        {
            return Err(bad_header().at(expected, offset));
        }
        warnings.push(
            Warning::new(
                "pdf.xref_offset",
                "xref offset points to white-space or a comment before the object",
            )
            .at(expected, offset),
        );
    }
    let start = lexer.position();
    let header = |lexer: &mut Lexer<'_>| -> Option<(u32, u16)> {
        let number = lexer.next().ok()??;
        let generation = lexer.next().ok()??;
        let keyword = lexer.next().ok()??;
        if !number.is_unsigned(source)
            || !generation.is_unsigned(source)
            || !keyword.is_word(source, b"obj")
        {
            return None;
        }
        let number = u32::try_from(lexer::integer(number.bytes(source)).ok()?).ok()?;
        let generation = u16::try_from(lexer::integer(generation.bytes(source)).ok()?).ok()?;
        Some((number, generation))
    };
    let (number, generation) = header(&mut lexer)
        .filter(|(number, _)| *number != 0)
        .ok_or_else(|| bad_header().at(expected, start))?;
    let id = ObjId::new(number, generation);
    let other_gen = expected.is_some_and(|expected| {
        fix.generation && expected.num == id.num && expected.r#gen != id.r#gen
    });
    if !other_gen && expected.is_some_and(|expected| expected != id) {
        return Err(
            malformed("xref points to an object with a different number or generation")
                .at(expected, start),
        );
    }
    let value_start = lexer.position();
    let fail = |error: Error, at: usize| error.at(Some(id), at);

    // Баланс скобок; ключевое слово на нулевой глубине заканчивает значение.
    let mut stack: Vec<TokenKind> = Vec::new();
    // Первая лексема верхнего уровня и число значений на нём.
    let mut top: (Option<Token>, usize) = (None, 0);
    let note = |top: &mut (Option<Token>, usize), token: Token| {
        top.1 += 1;
        if top.0.is_none() {
            top.0 = Some(token);
        }
    };
    if other_gen {
        warnings.push(repaired(
            RepairKind::Generation,
            "generation in the object body header does not match the xref entry",
            expected,
            start,
        ));
    }
    // Начала двух последних лексем верхнего уровня: `N G` перед чужим `obj` (вид `endobj`).
    let mut last_two: [Option<usize>; 2] = [None, None];
    let unclosed = |value_end: usize, mut warnings: Vec<Warning>| {
        warnings.push(repaired(
            RepairKind::Endobj,
            "object has no endobj",
            Some(id),
            value_end,
        ));
        Head {
            id,
            start,
            value: value_start..value_end,
            kind: HeadKind::Plain { end: value_end },
            warnings,
        }
    };
    loop {
        let position = lexer.position();
        let token = match lexer.next().map_err(|error| fail(error, position))? {
            Some(token) => token,
            None if fix.endobj && stack.is_empty() => {
                return Ok(unclosed(position, warnings));
            }
            None => return Err(fail(malformed("object has no endobj"), position)),
        };
        let at = token.span.start;
        if stack.is_empty() {
            last_two = [last_two[1], Some(at)];
        }
        match token.kind {
            TokenKind::DictOpen | TokenKind::ArrayOpen => {
                if stack.is_empty() {
                    note(&mut top, token.clone());
                }
                stack.push(token.kind);
                continue;
            }
            TokenKind::DictClose | TokenKind::ArrayClose => {
                let open = if token.kind == TokenKind::DictClose {
                    TokenKind::DictOpen
                } else {
                    TokenKind::ArrayOpen
                };
                if stack.pop() != Some(open) {
                    return Err(fail(malformed("unbalanced brackets in the object"), at));
                }
                continue;
            }
            TokenKind::Word => {}
            _ => {
                if stack.is_empty() {
                    note(&mut top, token);
                }
                continue;
            }
        }
        let word = token.bytes(source);
        let keyword = matches!(word, b"endobj" | b"stream" | b"obj" | b"endstream");
        if !keyword {
            if stack.is_empty() {
                note(&mut top, token);
            }
            continue;
        }
        if fix.endobj && stack.is_empty() && matches!(word, b"obj" | b"endstream") {
            // `obj` — чужой заголовок: значение кончается перед его `N G`.
            let end = match (word, last_two) {
                (b"obj", [Some(number), Some(_)]) => number,
                _ => at,
            };
            return Ok(unclosed(end.max(value_start), warnings));
        }
        if !stack.is_empty() || matches!(word, b"obj" | b"endstream") {
            return Err(fail(malformed("object has no endobj"), at));
        }
        let value = value_start..at;
        if word == b"endobj" {
            return Ok(Head {
                id,
                start,
                value,
                kind: HeadKind::Plain {
                    end: token.span.end,
                },
                warnings,
            });
        }
        // `stream`: значение — ровно один словарь.
        let dict = match &top {
            (Some(open), 1) if open.kind == TokenKind::DictOpen => open.span.start..at,
            _ => return Err(fail(malformed("stream dictionary is missing"), at)),
        };
        // Ошибка `/Length` — при рамке (`Length::Missing`): с видом `length` граница — по
        // `endstream` (Р4).
        let length = stream_length(source, dict.clone()).unwrap_or(Length::Missing);
        return Ok(Head {
            id,
            start,
            value,
            kind: HeadKind::Stream {
                dict,
                keyword: token.span.end,
                length,
            },
            warnings,
        });
    }
}

/// Терпимый разбор `/Length` словаря потока: первое вхождение ключа на верхнем уровне,
/// прямое целое ≥ 0 или ссылка. Остальные значения словаря проверяет `get`.
fn stream_length(source: &[u8], dict: Range<usize>) -> Result<Length, Error> {
    let missing = || malformed("missing or invalid /Length of the stream");
    let mut lexer = Lexer::new(source.get(..dict.end).unwrap_or_default(), dict.start);
    lexer.next()?; // `<<`
    let mut key = true;
    while let Some(token) = lexer.next()? {
        if token.kind == TokenKind::DictClose {
            break;
        }
        if !key {
            skip_item(&mut lexer, &token)?;
            key = true;
            continue;
        }
        if token.kind != TokenKind::Name {
            skip_item(&mut lexer, &token)?;
            continue;
        }
        key = false;
        let raw = token.bytes(source).get(1..).unwrap_or_default();
        if lexer::name(raw).ok().as_deref() != Some(b"Length") {
            continue;
        }
        let value = lexer.next()?.ok_or_else(missing)?;
        if !value.is_integer(source) {
            return Err(missing());
        }
        if let Some((number, generation)) =
            reference_after(&mut lexer, &value).map_err(|_| missing())?
        {
            return Ok(Length::Ref(ObjId::new(number, generation)));
        }
        let length = lexer::integer(value.bytes(source)).map_err(|_| missing())?;
        return usize::try_from(length)
            .map(Length::Direct)
            .map_err(|_| missing());
    }
    Err(missing())
}

/// Если за целым `first` идут `G R`, сдвинуть лексер за них и вернуть ссылку.
fn reference_after(lexer: &mut Lexer<'_>, first: &Token) -> Result<Option<(u32, u16)>, Error> {
    let source = lexer.source();
    let mut ahead = lexer.clone();
    let (Some(second), Some(third)) = (ahead.next().ok().flatten(), ahead.next().ok().flatten())
    else {
        return Ok(None);
    };
    if !second.is_integer(source) || !third.is_word(source, b"R") {
        return Ok(None);
    }
    *lexer = ahead;
    let number = first
        .is_unsigned(source)
        .then(|| lexer::integer(first.bytes(source)).ok())
        .flatten()
        .and_then(|value| u32::try_from(value).ok());
    let generation = second
        .is_unsigned(source)
        .then(|| lexer::integer(second.bytes(source)).ok())
        .flatten()
        .and_then(|value| u16::try_from(value).ok());
    match (number, generation) {
        (Some(number), Some(generation)) => Ok(Some((number, generation))),
        _ => Err(malformed("invalid reference N G R")),
    }
}

/// Пропустить значение, которое начинается лексемой `token`.
fn skip_item(lexer: &mut Lexer<'_>, token: &Token) -> Result<(), Error> {
    match token.kind {
        TokenKind::DictOpen | TokenKind::ArrayOpen => {
            let mut depth = 1usize;
            while depth > 0 {
                let Some(token) = lexer.next()? else {
                    return Ok(());
                };
                match token.kind {
                    TokenKind::DictOpen | TokenKind::ArrayOpen => depth += 1,
                    TokenKind::DictClose | TokenKind::ArrayClose => depth -= 1,
                    _ => {}
                }
            }
        }
        _ if token.is_integer(lexer.source()) => {
            let _ = reference_after(lexer, token);
        }
        _ => {}
    }
    Ok(())
}

/// Рамка потока после слова `stream` (§7.3.8.1, табл. 5):
/// - `stream`, затем CRLF или LF; пробелы перед EOL — `pdf.stream_keyword`;
/// - данные — ровно `length` байт;
/// - необязательный EOL и `endstream`; больше пробельных — `pdf.stream_end`;
/// - пробельные и комментарии (§7.2.4), затем `endobj`.
pub(crate) fn frame(
    bytes: &[u8],
    head: &Head,
    keyword: usize,
    length: usize,
    limit: usize,
    closing: Closing,
) -> Result<Frame, Error> {
    let id = Some(head.id);
    let source = bytes.get(..limit.min(bytes.len())).unwrap_or_default();
    let mut warnings = Vec::new();
    let spaces = source
        .get(keyword..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| **byte == b' ')
        .count();
    let eol = keyword + spaces;
    let rest = source.get(eol..).unwrap_or_default();
    let start = if rest.starts_with(b"\r\n") {
        eol + 2
    } else if rest.starts_with(b"\n") {
        eol + 1
    } else {
        return Err(malformed("missing end-of-line after stream").at(id, keyword));
    };
    if spaces > 0 {
        warnings.push(
            Warning::new(
                "pdf.stream_keyword",
                "spaces between stream and end-of-line",
            )
            .at(id, keyword),
        );
    }
    let end = start
        .checked_add(length)
        .filter(|end| *end <= source.len())
        .ok_or_else(|| malformed("/Length is beyond the stream boundary").at(id, start))?;
    let padding = source
        .get(end..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| whitespace(**byte))
        .count();
    let after = end + padding;
    if !keyword_at(source, after, b"endstream") {
        return Err(malformed("/Length does not match the endstream boundary").at(id, end));
    }
    let eol = source.get(end..after).unwrap_or_default();
    if !matches!(eol, b"" | b"\r" | b"\n" | b"\r\n") {
        warnings.push(
            Warning::new(
                "pdf.stream_end",
                "white-space before endstream beyond one EOL",
            )
            .at(id, end),
        );
    }
    let closed = after + b"endstream".len();
    // Комментарий — пробельный символ (§7.2.4).
    let mut gap = 0;
    loop {
        let rest = source.get(closed + gap..).unwrap_or_default();
        let spaces = rest.iter().take_while(|byte| whitespace(**byte)).count();
        gap += spaces;
        if rest.get(spaces) != Some(&b'%') {
            break;
        }
        gap += rest
            .get(spaces..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| **byte != b'\r' && **byte != b'\n')
            .count();
    }
    let object_end = if keyword_at(source, closed + gap, b"endobj") {
        closed + gap + b"endobj".len()
    } else if closing == Closing::Section {
        warnings.push(Warning::new("pdf.endobj", "xref stream has no endobj").at(id, closed));
        closed
    } else {
        return Err(malformed("stream has no endobj after endstream").at(id, closed));
    };
    Ok(Frame {
        data: start..end,
        end: object_end,
        warnings,
    })
}

/// Ошибка рамки при `Length::Missing`: как прежде при открытии.
pub(crate) fn missing_length(head: &Head) -> Error {
    let at = match &head.kind {
        HeadKind::Stream { dict, .. } => dict.start,
        HeadKind::Plain { .. } => head.start,
    };
    malformed("missing or invalid /Length of the stream").at(Some(head.id), at)
}

/// Рамка потока с починками набора (Р4). Сначала — по стандарту ([`frame`]); не вышло —
/// по видам:
/// - `stream_keyword`: один CR после `stream` — данные с байта после него;
/// - верный `/Length` (за данными — EOL и `endstream`) берётся; нет `endobj` — вид `endobj`;
/// - `length`: верный `/Length`, нет `endstream`, есть `endobj` — данные по `/Length`;
///   иначе — до первого `endstream` после `stream`, без одного EOL перед ним;
/// - `truncated`: `endstream` нет до конца файла — данные пусты, тело — до конца файла.
///
/// `table` — тело прочитано по записи читаемой таблицы, и `limit` — следующее смещение
/// таблицы или начало секции (решение координатора 2026-12-04, Т9): тело за `limit` не
/// выходит, `endstream` за ним — чужой. Тогда с видом `truncated` у потока без `endstream`:
/// - есть `endobj` до `limit` — данные до него, без одного EOL (так и gs);
/// - нет `endobj` — данные до `limit`, без одного EOL; но целый `/Length` и ни `endstream`,
///   ни `endobj` до конца файла — данные пусты (так читает gs: `tt_last_noendobj_*`).
///
/// `find(word, at)` — первое слово не раньше `at` (позиции собраны одним поиском, Р8);
/// его ошибка (предел) — ошибка рамки.
#[allow(clippy::too_many_arguments)]
pub(crate) fn frame_fixed(
    bytes: &[u8],
    head: &Head,
    keyword: usize,
    length: Result<usize, Error>,
    limit: usize,
    table: bool,
    fix: Fix,
    find: &mut dyn FnMut(Word, usize) -> Result<Option<usize>, Error>,
) -> Result<Frame, Error> {
    let standard = length
        .clone()
        .and_then(|length| frame(bytes, head, keyword, length, limit, Closing::Endobj));
    let error = match standard {
        Ok(frame) => return Ok(frame),
        Err(error) => error,
    };
    if error.kind != ErrorKind::Malformed
        || !fix.frame()
        || length
            .as_ref()
            .is_err_and(|error| error.kind != ErrorKind::Malformed)
    {
        return Err(error);
    }
    let id = Some(head.id);
    let mut warnings = Vec::new();
    let bytes = if table {
        bytes.get(..limit).unwrap_or(bytes)
    } else {
        bytes
    };
    let spaces = bytes
        .get(keyword..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| **byte == b' ')
        .count();
    let eol = keyword + spaces;
    let rest = bytes.get(eol..).unwrap_or_default();
    let start = if rest.starts_with(b"\r\n") {
        eol + 2
    } else if rest.starts_with(b"\n") {
        eol + 1
    } else if rest.starts_with(b"\r") && fix.keyword {
        warnings.push(repaired(
            RepairKind::StreamKeyword,
            "single CR after stream",
            id,
            keyword,
        ));
        eol + 1
    } else {
        return Err(error);
    };
    if spaces > 0 {
        warnings.push(
            Warning::new(
                "pdf.stream_keyword",
                "white-space between stream and end-of-line",
            )
            .at(id, keyword),
        );
    }
    let integer = length.is_ok();
    let by_length = length
        .ok()
        .and_then(|length| start.checked_add(length))
        .filter(|end| *end <= bytes.len());
    // Один EOL перед границей данных в данные не входит (В-0.3).
    let before = |end: usize| {
        let eol = match bytes.get(start..end) {
            Some([.., b'\r', b'\n']) => 2,
            Some([.., b'\r' | b'\n']) => 1,
            _ => 0,
        };
        end - eol
    };
    // Слово целиком внутри тела: при таблице слово за `limit` — чужое.
    let inside = |found: Option<usize>, word: &[u8]| {
        found.filter(|at| {
            at.checked_add(word.len())
                .is_some_and(|end| end <= bytes.len())
        })
    };
    let endstream_after = |end: usize| {
        let eol = match bytes.get(end..) {
            Some([b'\r', b'\n', ..]) => 2,
            Some([b'\r' | b'\n', ..]) => 1,
            _ => 0,
        };
        keyword_at(bytes, end + eol, b"endstream").then_some(end + eol + b"endstream".len())
    };
    let by_endobj = by_length.filter(|end| keyword_at(bytes, skip_gap(bytes, *end), b"endobj"));
    let (data_end, closed, fixed) = match by_length
        .and_then(|end| Some((end, endstream_after(end)?)))
    {
        Some((end, closed)) => (end, closed, false),
        None if fix.length
            && let Some(end) = by_endobj =>
        {
            (end, end, true)
        }
        // Верный `/Length` без `endstream`, но с `endobj` — только вид `length`.
        None if by_endobj.is_some() => return Err(error),
        None => match inside(find(Word::Endstream, start)?, b"endstream") {
            Some(found) if fix.length => (before(found), found + b"endstream".len(), true),
            None if fix.truncated && table => {
                let (data_end, end, what) = match inside(find(Word::Endobj, start)?, b"endobj") {
                    Some(found) => (
                        before(found),
                        found + b"endobj".len(),
                        "stream has no endstream: data up to endobj",
                    ),
                    None if integer
                        && find(Word::Endstream, start)?.is_none()
                        && find(Word::Endobj, start)?.is_none() =>
                    {
                        (
                            start,
                            bytes.len(),
                            "stream cut off by the end of the file: data is empty",
                        )
                    }
                    None => (
                        before(bytes.len()),
                        bytes.len(),
                        "stream has no endstream: data up to the next object of the table",
                    ),
                };
                warnings.push(repaired(RepairKind::Truncated, what, id, start));
                return Ok(Frame {
                    data: start..data_end,
                    end,
                    warnings,
                });
            }
            None if fix.truncated => {
                warnings.push(repaired(
                    RepairKind::Truncated,
                    "stream cut off by the end of the file: data is empty",
                    id,
                    start,
                ));
                return Ok(Frame {
                    data: start..start,
                    end: bytes.len(),
                    warnings,
                });
            }
            _ => return Err(error),
        },
    };
    if fixed {
        warnings.push(repaired(
            RepairKind::Length,
            "stream boundary by endstream, not by /Length",
            id,
            start,
        ));
    }
    let gap = skip_gap(bytes, closed);
    let end = if keyword_at(bytes, gap, b"endobj") {
        gap + b"endobj".len()
    } else if fix.endobj {
        warnings.push(repaired(
            RepairKind::Endobj,
            "stream has no endobj",
            id,
            closed,
        ));
        closed
    } else {
        return Err(malformed("stream has no endobj after endstream").at(id, closed));
    };
    Ok(Frame {
        data: start..data_end,
        end,
        warnings,
    })
}

/// Пробельные и комментарии (§7.2.4) с `at`.
fn skip_gap(source: &[u8], at: usize) -> usize {
    let mut at = at;
    loop {
        let rest = source.get(at..).unwrap_or_default();
        let spaces = rest.iter().take_while(|byte| whitespace(**byte)).count();
        at += spaces;
        if rest.get(spaces) != Some(&b'%') {
            return at;
        }
        at += rest
            .get(spaces..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| **byte != b'\r' && **byte != b'\n')
            .count();
    }
}

/// Ключевое слово `word` на `at`, за ним — граница лексемы или конец.
fn keyword_at(source: &[u8], at: usize, word: &[u8]) -> bool {
    source.get(at..).is_some_and(|rest| rest.starts_with(word))
        && source
            .get(at + word.len())
            .is_none_or(|byte| boundary(*byte))
}

/// Значение прямого объекта по проверенной при открытии границе; свой предел
/// `Limits::value_items`.
#[cfg(test)]
pub(crate) fn parse(
    bytes: &Bytes,
    head: &Head,
    data: Option<Range<usize>>,
    limits: &Limits,
) -> Result<Parsed, Error> {
    parse_counted(bytes, head, data, limits, &mut limits.value_items.clone())
}

/// То же в счёт `items_left` — остатка элементов значения или общего счётчика открытия.
pub(crate) fn parse_counted(
    bytes: &Bytes,
    head: &Head,
    data: Option<Range<usize>>,
    limits: &Limits,
    items_left: &mut usize,
) -> Result<Parsed, Error> {
    let id = Some(head.id);
    match (&head.kind, data) {
        (HeadKind::Plain { .. }, _) => {
            let source = bytes.get(..head.value.end).unwrap_or_default();
            let mut values = Values::new(Lexer::new(source, head.value.start), id, limits, |at| at)
                .sharing(*items_left);
            let object = values.single();
            *items_left = values.items_left;
            Ok(Parsed {
                body: Body::Object(object?),
                warnings: values.warnings,
                items: 1,
            })
        }
        (HeadKind::Stream { dict, .. }, Some(data)) => {
            let source = bytes.get(..dict.end).unwrap_or_default();
            let mut values = Values::new(Lexer::new(source, dict.start), id, limits, |at| at)
                .sharing(*items_left);
            let parsed = values.single();
            *items_left = values.items_left;
            let Object::Dict(dict) = parsed? else {
                return Err(malformed("stream dictionary is missing").at(id, dict.start));
            };
            Ok(Parsed {
                body: Body::Stream(Stream {
                    dict,
                    data: bytes.slice(data),
                }),
                warnings: values.warnings,
                items: 1,
            })
        }
        (HeadKind::Stream { dict, .. }, None) => {
            Err(malformed("no stream frame").at(id, dict.start))
        }
    }
}

/// Словарь целиком на `range`: структурные словари разбираются при открытии, в счёт
/// общего счётчика элементов `items_left`.
pub(crate) fn dictionary(
    bytes: &[u8],
    range: Range<usize>,
    object: Option<ObjId>,
    limits: &Limits,
    items_left: &mut usize,
) -> Result<(Dict, Vec<Warning>), Error> {
    let source = bytes.get(..range.end).unwrap_or_default();
    let mut values =
        Values::new(Lexer::new(source, range.start), object, limits, |at| at).sharing(*items_left);
    let parsed = values.single();
    *items_left = values.items_left;
    match parsed? {
        Object::Dict(dict) => Ok((dict, values.warnings)),
        _ => Err(malformed("PDF dictionary expected").at(object, range.start)),
    }
}

#[cfg(test)]
mod tests;
