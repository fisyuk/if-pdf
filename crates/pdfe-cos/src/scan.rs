//! Скан файла по лексемам §7.2 для перестройки xref (бриф S1-61, Р3, «Скан») и позиции
//! ключевых слов `endstream` и `endobj` для границы потока (Р4, Р8).
//!
//! Один линейный проход от `%PDF-` до конца: заголовки тел `N G obj`, `endobj`,
//! словари после `trailer` и числа после `startxref`. Строки, комментарии и данные
//! потоков скрывают своё содержимое. Курсор идёт только вперёд; прыжок через данные
//! потока — двоичным поиском в позициях `endstream`, собранных одним поиском по байтам.

use crate::error::{Error, Limits, limit};
use crate::indirect;
use crate::lexer::{Lexer, Token, TokenKind};
use crate::object::{Dict, ObjId};

const ENDSTREAM: &[u8] = b"endstream";
const ENDOBJ: &[u8] = b"endobj";

/// Позиции `endstream` и `endobj` по байтам (вне лексем: и внутри строк и данных), по
/// возрастанию. Каждого слова — не больше `Limits::chain_entries` (Р8).
#[derive(Debug, Default)]
pub(crate) struct Keywords {
    endstream: Vec<usize>,
    endobj: Vec<usize>,
}

impl Keywords {
    /// Один проход по байтам с `from`.
    pub(crate) fn find(bytes: &[u8], from: usize, limits: &Limits) -> Result<Self, Error> {
        let mut keywords = Keywords::default();
        let mut at = from;
        while let Some(found) = bytes
            .get(at..)
            .and_then(|rest| rest.iter().position(|b| *b == b'e'))
        {
            let start = at + found;
            let rest = bytes.get(start..).unwrap_or_default();
            if rest.starts_with(ENDSTREAM) {
                push(&mut keywords.endstream, start, limits, "endstream")?;
                at = start + ENDSTREAM.len();
            } else if rest.starts_with(ENDOBJ) {
                push(&mut keywords.endobj, start, limits, "endobj")?;
                at = start + ENDOBJ.len();
            } else {
                at = start + 1;
            }
        }
        Ok(keywords)
    }

    /// Первый `endstream`, который начинается не раньше `at`.
    pub(crate) fn endstream_from(&self, at: usize) -> Option<usize> {
        first_from(&self.endstream, at)
    }

    /// Первое слово `word`, которое начинается не раньше `at`.
    pub(crate) fn from(&self, word: crate::indirect::Word, at: usize) -> Option<usize> {
        match word {
            crate::indirect::Word::Endstream => self.endstream_from(at),
            crate::indirect::Word::Endobj => self.endobj_from(at),
        }
    }

    /// Первый `endobj`, который начинается не раньше `at`.
    pub(crate) fn endobj_from(&self, at: usize) -> Option<usize> {
        first_from(&self.endobj, at)
    }
}

fn first_from(positions: &[usize], at: usize) -> Option<usize> {
    positions
        .get(positions.partition_point(|&position| position < at))
        .copied()
}

fn push(list: &mut Vec<usize>, at: usize, limits: &Limits, what: &str) -> Result<(), Error> {
    if list.len() >= limits.chain_entries {
        return Err(limit(format!("too many {what} during the scan")).offset(at));
    }
    list.push(at);
    Ok(())
}

/// Данные потока по скану: `stream` и первый `endstream` после него.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Data {
    /// `stream` на `keyword`, первый `endstream` после него — на `endstream`.
    Ended { keyword: usize, endstream: usize },
    /// После `stream` на `keyword` нет `endstream` до конца файла: остаток — данные (п. 4).
    Truncated { keyword: usize },
}

/// Заголовок тела, найденный сканом.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Header {
    pub(crate) id: ObjId,
    /// Начало `N`.
    pub(crate) start: usize,
    /// Конец `endobj` этого тела; `None` — до следующего заголовка или конца файла его нет.
    pub(crate) end: Option<usize>,
    pub(crate) data: Option<Data>,
}

/// Словарь после `trailer`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Trailer {
    /// Начало слова `trailer`.
    pub(crate) at: usize,
    pub(crate) dict: Dict,
}

/// Итог скана; позиции — в срезе, который сканировался.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub(crate) headers: Vec<Header>,
    pub(crate) trailers: Vec<Trailer>,
    /// Начало слова `startxref` и число за ним.
    pub(crate) startxrefs: Vec<(usize, u64)>,
    pub(crate) keywords: Keywords,
}

/// Словарь после `trailer`, который ещё не закрыт.
struct Pending {
    at: usize,
    start: usize,
    depth: usize,
}

/// Скан с `from` (начало `%PDF-`) до конца `bytes` (Р3, «Скан», п. 1–6).
pub(crate) fn scan(bytes: &[u8], from: usize, limits: &Limits) -> Result<Scan, Error> {
    let keywords = Keywords::find(bytes, from, limits)?;
    let mut scan = Scan::default();
    let mut lexer = Lexer::new(bytes, from);
    // Две лексемы перед текущей: заголовок — целое, целое, `obj` подряд.
    let mut previous: [Option<Token>; 2] = [None, None];
    // Тело, у которого ещё нет `endobj`.
    let mut open = false;
    let mut after_trailer: Option<usize> = None;
    let mut after_startxref: Option<usize> = None;
    let mut pending: Option<Pending> = None;
    let mut items_left = limits.value_items;
    // После незакрытой `<…` закрывающей `>` дальше нет: одиночная `<` — ошибка лексемы.
    let mut angle_closes = true;
    loop {
        lexer.skip_trivia();
        let at = lexer.position();
        let Some(&byte) = bytes.get(at) else {
            break;
        };
        let lone_angle = byte == b'<' && bytes.get(at + 1) != Some(&b'<');
        let token = if lone_angle && !angle_closes {
            None
        } else {
            match lexer.next() {
                Ok(Some(token)) => Some(token),
                Ok(None) => break,
                // Незакрытая строка поглощает остаток файла (п. 2).
                Err(_) if byte == b'(' => break,
                Err(_) => {
                    angle_closes &= !lone_angle;
                    None
                }
            }
        };
        // Ошибка лексемы вне строк и комментариев — байт пропускается (п. 5).
        let Some(token) = token else {
            lexer.set_position(at + 1);
            previous = [None, None];
            after_trailer = None;
            after_startxref = None;
            pending = None;
            continue;
        };
        if let Some(trailer) = after_trailer.take()
            && token.kind == TokenKind::DictOpen
        {
            pending = Some(Pending {
                at: trailer,
                start: token.span.start,
                depth: 0,
            });
        }
        if let Some(keyword) = after_startxref.take()
            && token.is_unsigned(bytes)
            && let Some(value) = std::str::from_utf8(token.bytes(bytes))
                .ok()
                .and_then(|text| text.parse::<u64>().ok())
        {
            if scan.startxrefs.len() >= limits.chain_entries {
                return Err(limit("too many startxref during the scan").offset(keyword));
            }
            scan.startxrefs.push((keyword, value));
        }
        let word = |text: &[u8]| token.kind == TokenKind::Word && token.bytes(bytes) == text;
        if let Some(dict) = pending.as_mut() {
            match token.kind {
                TokenKind::DictOpen => dict.depth += 1,
                TokenKind::DictClose => dict.depth = dict.depth.saturating_sub(1),
                _ => {}
            }
            if token.kind == TokenKind::DictClose && dict.depth == 0 {
                let range = dict.start..token.span.end;
                let trailer = dict.at;
                pending = None;
                if let Ok((parsed, _)) =
                    indirect::dictionary(bytes, range, None, limits, &mut items_left)
                {
                    if scan.trailers.len() >= limits.chain_entries {
                        return Err(limit("too many trailer during the scan").offset(trailer));
                    }
                    scan.trailers.push(Trailer {
                        at: trailer,
                        dict: parsed,
                    });
                }
            } else if token.kind == TokenKind::Word
                && [&b"obj"[..], b"endobj", b"stream", b"trailer", b"startxref"]
                    .contains(&token.bytes(bytes))
            {
                // Ключевое слово тела или файла в словаре — словарь не закрыт.
                pending = None;
            }
        }
        if word(b"obj")
            && let [Some(number), Some(generation)] = &previous
            && number.is_unsigned(bytes)
            && generation.is_unsigned(bytes)
            && let Some(id) = id_of(bytes, number, generation)
        {
            if scan.headers.len() >= limits.chain_entries {
                return Err(
                    limit("too many N G obj headers during the scan").offset(number.span.start)
                );
            }
            open = true;
            scan.headers.push(Header {
                id,
                start: number.span.start,
                end: None,
                data: None,
            });
        } else if word(ENDOBJ) {
            if std::mem::take(&mut open)
                && let Some(header) = scan.headers.last_mut()
            {
                header.end = Some(token.span.end);
            }
        } else if word(b"trailer") {
            after_trailer = Some(token.span.start);
        } else if word(b"startxref") {
            after_startxref = Some(token.span.start);
        } else if word(b"stream") {
            // Прыжок к первому `endstream` по байтам; `/Length` не используется (п. 3).
            let keyword = token.span.start;
            let Some(endstream) = keywords.endstream_from(token.span.end) else {
                if open && let Some(header) = scan.headers.last_mut() {
                    header.data = Some(Data::Truncated { keyword });
                }
                break;
            };
            if open && let Some(header) = scan.headers.last_mut() {
                header.data = Some(Data::Ended { keyword, endstream });
            }
            let after = endstream + ENDSTREAM.len();
            // Следующая лексема за `endstream` (п. 3): пробельные и комментарии — лексером,
            // комментарий равен пробелу (§7.2.3). Первый `endobj` по байтам от её начала —
            // она сама, если она `endobj` (тело кончается ею; `endobj` без границы лексер
            // дальше прочтёт как другое слово); иначе — следующий `endobj`; нет — конец
            // скана. Лексема за пробельными не разбирается: длинная строка или комментарий
            // за `endstream` иначе читались бы здесь, а после возврата к `endobj` внутри
            // них — снова, у каждого `stream` в них (n², Р8). Курсор назад не уходит.
            let mut ahead = Lexer::new(bytes, after);
            ahead.skip_trivia();
            let Some(next) = keywords.endobj_from(ahead.position()) else {
                break;
            };
            lexer.set_position(next);
            previous = [None, None];
            continue;
        }
        previous = [previous[1].take(), Some(token)];
    }
    scan.keywords = keywords;
    Ok(scan)
}

fn id_of(bytes: &[u8], number: &Token, generation: &Token) -> Option<ObjId> {
    let parse = |token: &Token| std::str::from_utf8(token.bytes(bytes)).ok();
    let num = parse(number)?.parse::<u32>().ok()?;
    let r#gen = parse(generation)?.parse::<u16>().ok()?;
    Some(ObjId::new(num, r#gen))
}

#[cfg(test)]
mod tests;
