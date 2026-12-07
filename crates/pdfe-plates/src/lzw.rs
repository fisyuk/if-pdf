//! LZW полосы TIFF (TIFF 6.0, с. 57–61): коды от старшего бита, ширина 9…12 бит с ранней
//! сменой (как LZWDecode PDF с `/EarlyChange 1`). Полоса начинается с Clear (256) и
//! кончается EOI (257), дописанным до границы байта. Clear пишется сразу после записи
//! 4093 в таблицу: записей ≥ 4094 нет (с. 60).
//!
//! Ширина кода считается по числу записей кодера `next`: 10 бит — когда `next` дошёл до
//! 512, и так далее. Декодер добавляет запись на код позже, а меняет ширину на код раньше
//! (`EarlyChange`), — моменты совпадают. После последнего кода данных декодер ещё добавит
//! запись, поэтому ширина EOI считается с ней.
//!
//! Путь серий (бриф S1-37, Р5). Кодер жадный: префикс растёт, пока строка «префикс + байт»
//! есть в таблице. Словарь LZW замкнут по префиксам, поэтому если в нём есть `b^m` (байт `b`
//! m раз), то есть и `b^1…b^(m−1)`: длины чистых серий байта в словаре идут подряд от 1 до
//! наибольшей. Серия длины `r` впереди префикса `b` поэтому проходится без поиска на каждый
//! байт: префикс становится `b^min(1 + r, m)`, а если серия длиннее `m` — код `b^m`,
//! запись `b^(m+1)`, и снова от `b`. Это тот же поток кодов, что даёт побайтный проход.
//! Учёт серий — по коду, не по байту. Запись `b^(k+1)` появляется только на промахе, когда
//! префикс — `b^k`, а байт — `b`; раз `b^(k+1)` в таблице нет, `k` — наибольшая длина серии
//! `b` в ней. Поэтому серией новая запись бывает, только если префикс — код наибольшей серии
//! этого байта (`top`): одно сравнение на промах, без таблицы по кодам. Путь серий
//! включается только в точке выдачи кода, когда выданный код — серия байта длиной не меньше
//! [`RUN_MIN`], а новый префикс — тот же байт. Побайтный путь серий не видит и лишней
//! работы на байт не делает.
//!
//! Таблица — хеш на 8192 места, слот упакован в `u64`: поколение, ключ «префикс + байт» и
//! код (выбор замером: хеш со структурой слота, упакованный слот и прямая таблица
//! `[код][байт]` на почти пустом листе, изображении под обрез, листе с полями и плашке —
//! бриф S1-37, шаг 2, `measurements.md` §11).

use crate::buf::Capped;
use crate::error::Error;

const CLEAR: u16 = 256;
const EOI: u16 = 257;
const FIRST: u16 = 258;
/// Число записей, при котором пишется Clear (после записи 4093).
const LIMIT: u16 = 4094;
const SLOTS: usize = 8192;
const MASK: usize = SLOTS - 1;
/// Кодов не больше 4096 (12 бит); коды записей — меньше [`LIMIT`].
const CODES: usize = 4096;
/// Наименьшая длина серии выданного кода, с которой включается путь серий (замер 2, 8, 32 —
/// бриф S1-37, шаг 2: 8 — наименьшая сумма кодирования).
const RUN_MIN: u32 = 8;

/// Кодер одной полосы за другой; таблица переиспользуется.
pub(crate) struct Lzw {
    slots: Box<[u64; SLOTS]>,
    generation: u32,
    next: u16,
    width: u32,
    acc: u32,
    bits: u32,
    prefix: Option<u16>,
    /// Наибольшая серия байта `b` в таблице: `(длина << 16) | код` строки `b^длина`; после
    /// `reset` — `(1 << 16) | b`.
    top: [u32; 256],
    /// Коды серий: `runs[b · CODES + k]` — код строки `b^k`; верны для 2 ≤ k ≤ длины `top[b]`.
    runs: Vec<u16>,
}

/// `top` после `reset`: у каждого байта — серия длины 1, сам байт.
fn top_reset(top: &mut [u32; 256]) {
    for (byte, top) in (0u32..).zip(top.iter_mut()) {
        *top = (1 << 16) | byte;
    }
}

impl Lzw {
    pub(crate) fn new() -> Self {
        let mut top = [0; 256];
        top_reset(&mut top);
        Self {
            slots: Box::new([0u64; SLOTS]),
            generation: 0,
            next: FIRST,
            width: 9,
            acc: 0,
            bits: 0,
            prefix: None,
            top,
            runs: vec![0u16; 256 * CODES],
        }
    }

    /// Начать полосу: Clear 9 битами.
    pub(crate) fn begin(&mut self, out: &mut Capped) -> Result<(), Error> {
        self.reset();
        self.prefix = None;
        self.acc = 0;
        self.bits = 0;
        self.emit(out, CLEAR)
    }

    pub(crate) fn feed(&mut self, out: &mut Capped, data: &[u8]) -> Result<(), Error> {
        let (mut prefix, rest) = match (self.prefix, data.split_first()) {
            (Some(prefix), _) => (prefix, data),
            (None, Some((&byte, rest))) => (u16::from(byte), rest),
            (None, None) => return Ok(()),
        };
        let result = self.feed_from(out, &mut prefix, rest);
        self.prefix = Some(prefix);
        result
    }

    fn feed_from(&mut self, out: &mut Capped, prefix: &mut u16, data: &[u8]) -> Result<(), Error> {
        let mut rest = data;
        while let Some((&byte, tail)) = rest.split_first() {
            rest = tail;
            let key = (u32::from(*prefix) << 8) | u32::from(byte);
            match self.find(key) {
                Ok(code) => *prefix = code,
                Err(at) => {
                    let run = self.add(out, at, key, *prefix, byte)?;
                    *prefix = u16::from(byte);
                    // выданный код — серия `byte` длины run − 1, новый префикс — тот же байт
                    if run > RUN_MIN {
                        rest = self.absorb(out, prefix, byte, rest)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Путь серий: префикс — `byte`, впереди в `rest` — серия того же байта. Префикс
    /// поглощает серию по кодам `byte^k`; возвращает остаток входа после серии.
    fn absorb<'a>(
        &mut self,
        out: &mut Capped,
        prefix: &mut u16,
        byte: u8,
        rest: &'a [u8],
    ) -> Result<&'a [u8], Error> {
        let ahead = rest.iter().position(|&b| b != byte).unwrap_or(rest.len());
        let tail = rest.get(ahead..).unwrap_or_default();
        // длина серии префикса и сколько её байт впереди ещё не поглощено
        let mut have = 1usize;
        let mut left = ahead;
        loop {
            let most = usize::from(self.longest(byte));
            if left <= most - have {
                *prefix = self.run_code(byte, have + left)?;
                return Ok(tail);
            }
            left -= most - have;
            let code = self.run_code(byte, most)?;
            // `byte^(most+1)` в таблице нет: длины серий в словаре идут подряд
            let key = (u32::from(code) << 8) | u32::from(byte);
            let Err(at) = self.find(key) else {
                return Err(Error::Codec(format!(
                    "LZW: string of length {} is already in the table",
                    most + 1
                )));
            };
            self.add(out, at, key, code, byte)?;
            *prefix = u16::from(byte);
            have = 1;
            left -= 1;
        }
    }

    /// Промах: код префикса, запись «префикс + байт» под кодом `next`, затем Clear или рост
    /// ширины. Возвращает длину серии новой записи (0 — не серия).
    fn add(
        &mut self,
        out: &mut Capped,
        at: usize,
        key: u32,
        prefix: u16,
        byte: u8,
    ) -> Result<u32, Error> {
        self.emit(out, prefix)?;
        let code = self.next;
        self.put(at, key, code);
        let mut len = 0;
        if let Some(top) = self.top.get_mut(usize::from(byte))
            && *top as u16 == prefix
        {
            len = (*top >> 16) + 1;
            *top = (len << 16) | u32::from(code);
            if let Some(slot) = self.runs.get_mut(usize::from(byte) * CODES + len as usize) {
                *slot = code;
            }
        }
        self.next += 1;
        self.advance(out)?;
        Ok(len)
    }

    /// Наибольшая длина серии `byte` в таблице, не меньше 1.
    fn longest(&self, byte: u8) -> u16 {
        (self.top.get(usize::from(byte)).copied().unwrap_or(1 << 16) >> 16) as u16
    }

    /// Код строки `byte^len` (1 ≤ len ≤ `longest(byte)`).
    fn run_code(&self, byte: u8, len: usize) -> Result<u16, Error> {
        if len == 1 {
            return Ok(u16::from(byte));
        }
        self.runs
            .get(usize::from(byte) * CODES + len)
            .copied()
            .ok_or_else(|| Error::Codec(format!("LZW: no string of length {len}")))
    }

    /// Закончить полосу: последний код, EOI, добивка нулями до байта.
    pub(crate) fn finish(&mut self, out: &mut Capped) -> Result<(), Error> {
        if let Some(prefix) = self.prefix.take() {
            self.emit(out, prefix)?;
            // запись, которую декодер добавит, прочитав этот код
            self.next += 1;
            self.advance(out)?;
        }
        self.emit(out, EOI)?;
        if self.bits > 0 {
            let byte = (self.acc << (8 - self.bits)) as u8;
            out.push_byte(byte)?;
            self.acc = 0;
            self.bits = 0;
        }
        Ok(())
    }

    /// После новой записи: Clear при 4094 записях, иначе рост ширины.
    fn advance(&mut self, out: &mut Capped) -> Result<(), Error> {
        if self.next == LIMIT {
            self.emit(out, CLEAR)?;
            self.reset();
        } else if u32::from(self.next) > (1u32 << self.width) - 1 {
            self.width += 1;
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.slots.fill(0);
            self.generation = 1;
        }
        self.next = FIRST;
        self.width = 9;
        top_reset(&mut self.top);
    }

    /// Код записи `key` или место для неё: слот — `(поколение << 32) | (key << 12) | код`.
    fn find(&self, key: u32) -> Result<u16, usize> {
        let tag = u64::from(self.generation) << 32;
        let want = u64::from(key) << 12;
        let mut at = (key.wrapping_mul(0x9E37_79B1) >> 19) as usize & MASK;
        loop {
            match self.slots.get(at) {
                Some(&slot) if slot & 0xFFFF_FFFF_0000_0000 == tag => {
                    if slot & 0xFFFF_F000 == want {
                        return Ok((slot & 0xFFF) as u16);
                    }
                }
                _ => return Err(at),
            }
            at = (at + 1) & MASK;
        }
    }

    /// Запись `key` с кодом `code` на место `at` из [`Self::find`].
    fn put(&mut self, at: usize, key: u32, code: u16) {
        let tag = u64::from(self.generation) << 32;
        if let Some(slot) = self.slots.get_mut(at) {
            *slot = tag | (u64::from(key) << 12) | u64::from(code);
        }
    }

    #[inline]
    fn emit(&mut self, out: &mut Capped, code: u16) -> Result<(), Error> {
        self.acc = (self.acc << self.width) | u32::from(code);
        self.bits += self.width;
        while self.bits >= 8 {
            self.bits -= 8;
            out.push_byte((self.acc >> self.bits) as u8)?;
        }
        self.acc &= (1u32 << self.bits) - 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
