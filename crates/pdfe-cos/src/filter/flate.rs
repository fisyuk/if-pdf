//! FlateDecode с ограничением на объём результата и точной границей потока.
//!
//! Заголовок zlib (RFC 1950) и контрольная сумма adler32 разбираются здесь, а данные
//! deflate распаковывает `flate2` без обёртки zlib. Так видно, где кончился поток:
//! внутри данных deflate (`pdf.flate_truncated`), на месте суммы (`pdf.flate_checksum`)
//! или раньше конца `/Length` (хвост: один EOL — молча, больше пробельных —
//! `pdf.flate_padding`, иное — `pdf.flate_tail`). Неверная сумма — отказ.
use flate2::{Decompress, FlushDecompress, Status};

use crate::error::{Error, Warning, limit, malformed};
use crate::lexer::whitespace;

/// Что допустимо после конца zlib внутри данных.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Tail {
    /// Любой хвост — `pdf.flate_tail` (старое чтение потоков xref в `pdfe-doc`).
    Exact,
    /// Один EOL — молча (§7.3.8.2), больше пробельных — `pdf.flate_padding`.
    Padded,
}

const UNREADABLE: &str = "unreadable FlateDecode";
const TRUNCATED: &str = "incomplete FlateDecode";

pub(super) fn inflate(
    data: &[u8],
    budget: usize,
    mut append: impl FnMut(&[u8]),
    tail: Tail,
) -> Result<Vec<Warning>, Error> {
    let Some((header, body)) = data.split_first_chunk::<2>() else {
        // Пустой поток или оборванный заголовок.
        if data.first().is_none_or(|cmf| valid_cmf(*cmf)) {
            return Ok(vec![truncated()]);
        }
        return Err(malformed(UNREADABLE));
    };
    let [cmf, flg] = *header;
    if !valid_cmf(cmf) || (u16::from(cmf) << 8 | u16::from(flg)) % 31 != 0 || flg & 0x20 != 0 {
        return Err(malformed(UNREADABLE));
    }
    let mut decoder = Decompress::new(false);
    let mut buffer = [0; 8192];
    let mut adler = Adler::default();
    loop {
        let previous_in = decoder.total_in();
        let previous_out = decoder.total_out();
        let input = body
            .get(previous_in as usize..)
            .ok_or_else(|| malformed(UNREADABLE))?;
        let status = decoder
            .decompress(input, &mut buffer, FlushDecompress::None)
            .map_err(|_| malformed(UNREADABLE))?;
        if decoder.total_out() > budget as u64 {
            return Err(limit("FlateDecode budget exceeded"));
        }
        let count = (decoder.total_out() - previous_out) as usize;
        let block = buffer.get(..count).ok_or_else(|| malformed(UNREADABLE))?;
        adler.update(block);
        append(block);
        if status == Status::StreamEnd {
            let rest = body
                .get(decoder.total_in() as usize..)
                .ok_or_else(|| malformed(UNREADABLE))?;
            return finish(rest, adler.value().to_be_bytes(), tail);
        }
        if decoder.total_in() == previous_in && decoder.total_out() == previous_out {
            return Ok(vec![truncated()]);
        }
    }
}

/// Метод 8 (deflate) и окно не больше 32 КиБ (RFC 1950, §2.2).
fn valid_cmf(cmf: u8) -> bool {
    cmf & 0x0f == 8 && cmf >> 4 <= 7
}

/// Контрольная сумма и хвост после конца данных deflate.
fn finish(rest: &[u8], expected: [u8; 4], tail: Tail) -> Result<Vec<Warning>, Error> {
    let mut warnings = Vec::new();
    let after = if let Some(after) = rest.strip_prefix(&expected) {
        after
    } else {
        // Суммы нет или она оборвана: начало суммы, затем только пробельные.
        let known = (0..expected.len().min(rest.len() + 1))
            .rev()
            .find(|count| {
                expected.get(..*count) == rest.get(..*count)
                    && rest
                        .get(*count..)
                        .is_some_and(|after| after.iter().all(|byte| whitespace(*byte)))
            })
            .ok_or_else(|| malformed("invalid adler32 checksum in FlateDecode"))?;
        warnings.push(Warning::new("pdf.flate_checksum", TRUNCATED));
        rest.get(known..).unwrap_or_default()
    };
    match tail {
        _ if after.is_empty() => {}
        Tail::Padded if matches!(after, b"\r" | b"\n" | b"\r\n") => {}
        Tail::Padded if after.iter().all(|byte| whitespace(*byte)) => warnings.push(Warning::new(
            "pdf.flate_padding",
            "white-space after FlateDecode beyond one EOL",
        )),
        _ => warnings.push(Warning::new(
            "pdf.flate_tail",
            "extra bytes after FlateDecode",
        )),
    }
    Ok(warnings)
}

fn truncated() -> Warning {
    Warning::new("pdf.flate_truncated", TRUNCATED)
}

/// adler32 по RFC 1950, §8.2: функция `zlib-rs` (векторная там, где есть NEON или AVX2;
/// бриф S1-37, Р12). Значение то же, что у побайтного счёта (тест — `flate/tests.rs`).
struct Adler(u32);

impl Default for Adler {
    fn default() -> Self {
        Self(1)
    }
}

impl Adler {
    fn update(&mut self, bytes: &[u8]) {
        self.0 = zlib_rs::adler32::adler32(self.0, bytes);
    }

    fn value(&self) -> u32 {
        self.0
    }
}

#[cfg(test)]
mod tests;
