//! Лексический проход по телу объекта, как оно лежит в файле (бриф S1-60, Т3): факты
//! байтовых правил (шестнадцатеричные строки, 6.1.6) и пределов объектов (6.1.13;
//! ч.1 — 6.1.12), ключи и `/Length` словаря потока. Данные потока не читаются: проход
//! кончается на `stream` или `endobj`. Ссылка `N G R` — одно значение, не два целых.
//!
//! Тот же лексер читает и распакованный поток содержимого ([`content`], Т27): там стоп-слов
//! уровня объекта нет (`stream`, `endobj`, `R` — слова, как все), хвосты `ID…EI` встроенных
//! изображений пропускаются.
use std::ops::Range;

use ifpdf_cos::ObjId;

/// Значение ключа верхнего словаря тела.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Top {
    Int(i64),
    Ref(ObjId),
    Other,
}

/// Итог прохода; смещения — от начала тела.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// Шестнадцатеричная строка с нечётным числом цифр.
    pub hex_odd: Vec<usize>,
    /// Шестнадцатеричная строка с символом вне 0–9, A–F, a–f.
    pub hex_bad: Vec<usize>,
    /// Целое вне [-2³¹, 2³¹ − 1].
    pub int_bad: Vec<usize>,
    /// Вещественные с |x| > 32 767 или 0 < |x| < 1,175·10⁻³⁸ (кандидаты обеих частей).
    pub reals: Vec<(usize, f64)>,
    /// Строки длиннее 32 767 байт (после раскрытия экранов).
    pub strings: Vec<(usize, usize)>,
    /// Имена длиннее 127 байт (после `#xx`).
    pub names: Vec<(usize, usize)>,
    /// Массивы больше 8 191 элемента.
    pub arrays: Vec<(usize, usize)>,
    /// Словари больше 4 095 пар.
    pub dicts: Vec<(usize, usize)>,
    /// Ключи верхнего словаря и значения-числа и ссылки.
    pub top: Vec<(Vec<u8>, Top)>,
    /// Конец ключевого слова `stream` (смещение байта за ним).
    pub stream: Option<usize>,
    /// Поток содержимого: смещение контейнера сверх предела вложенности; проход на нём
    /// кончился.
    pub deep: Option<usize>,
    /// Байт пройдено.
    pub bytes: usize,
}

fn white(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

fn delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn regular(byte: u8) -> bool {
    !white(byte) && !delimiter(byte)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Лексема верхнего словаря (для ключей и `/Length`).
#[derive(Clone, Debug)]
enum Token {
    Name(Vec<u8>),
    Int(i64),
    R,
    Other,
}

/// Число лексемы: `Some(Ok(целое))`, `Some(Err(вещественное))`; не число — `None`.
/// Целое шире `i64` — `Ok(i64::MAX)` (вне пределов всех частей).
fn number(lexeme: &[u8]) -> Option<Result<i64, f64>> {
    let text = std::str::from_utf8(lexeme).ok()?;
    let digits = text.trim_start_matches(['+', '-']);
    if digits.is_empty() || text.len() - digits.len() > 1 {
        return None;
    }
    if digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(Ok(text.parse::<i64>().unwrap_or(i64::MAX)));
    }
    let dots = digits.bytes().filter(|byte| *byte == b'.').count();
    if dots == 1
        && digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        if digits == "." {
            return None;
        }
        let body = if digits.ends_with('.') {
            format!("{text}0")
        } else if digits.starts_with('.') {
            text.replacen('.', "0.", 1)
        } else {
            text.to_owned()
        };
        return body.parse::<f64>().ok().map(Err);
    }
    None
}

struct Lexer<'a> {
    body: &'a [u8],
    at: usize,
    scan: Scan,
    /// Открытые контейнеры: словарь ли, число значений, начало.
    stack: Vec<(bool, usize, usize)>,
    /// Последние целые: два перед `R` — ссылка.
    pending: Vec<(usize, i64)>,
    /// Лексемы верхнего словаря.
    top: Vec<Token>,
    /// Поток содержимого: без стоп-слов уровня объекта и без ключей верхнего словаря.
    content: bool,
    /// Пропускаемые отрезки (хвосты `ID…EI`) по возрастанию и номер следующего.
    skips: &'a [Range<usize>],
    skip: usize,
    /// С этого смещения первое слово `BI` кончает проход.
    bi_after: Option<usize>,
    /// Предел открытых контейнеров: сверх него проход кончается (`Scan::deep`).
    depth: usize,
}

impl Lexer<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.body.get(at).copied()
    }

    fn range(&mut self, at: usize, value: i64) {
        if !(i64::from(i32::MIN)..=i64::from(i32::MAX)).contains(&value) {
            self.scan.int_bad.push(at);
        }
    }

    fn flush(&mut self) {
        for (at, value) in std::mem::take(&mut self.pending) {
            self.range(at, value);
        }
    }

    /// Значение в текущем контейнере.
    fn value(&mut self) {
        if let Some(top) = self.stack.last_mut() {
            top.1 += 1;
        }
    }

    fn in_top(&self) -> bool {
        self.stack.len() == 1 && self.stack.first().is_some_and(|top| top.0)
    }

    fn token(&mut self, token: Token) {
        if !self.content && self.in_top() {
            self.top.push(token);
        }
    }

    fn literal(&mut self) {
        let start = self.at;
        self.at += 1;
        let mut depth = 1usize;
        let mut length = 0usize;
        while let Some(byte) = self.byte(self.at) {
            self.at += 1;
            match byte {
                b'\\' => match self.byte(self.at) {
                    Some(b'\r') => {
                        self.at += 1;
                        if self.byte(self.at) == Some(b'\n') {
                            self.at += 1;
                        }
                    }
                    Some(b'\n') => self.at += 1,
                    Some(b'0'..=b'7') => {
                        let mut digits = 0;
                        while digits < 3 && matches!(self.byte(self.at), Some(b'0'..=b'7')) {
                            self.at += 1;
                            digits += 1;
                        }
                        length += 1;
                    }
                    Some(_) => {
                        self.at += 1;
                        length += 1;
                    }
                    None => {}
                },
                b'(' => {
                    depth += 1;
                    length += 1;
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    length += 1;
                }
                b'\r' => {
                    if self.byte(self.at) == Some(b'\n') {
                        self.at += 1;
                    }
                    length += 1;
                }
                _ => length += 1,
            }
        }
        if length > 32_767 {
            self.scan.strings.push((start, length));
        }
    }

    fn hex(&mut self) {
        let start = self.at;
        self.at += 1;
        let mut digits = 0usize;
        let mut bad = false;
        while let Some(byte) = self.byte(self.at) {
            self.at += 1;
            if byte == b'>' {
                break;
            }
            if white(byte) {
                continue;
            }
            digits += 1;
            if hex_value(byte).is_none() {
                bad = true;
            }
        }
        if digits % 2 == 1 {
            self.scan.hex_odd.push(start);
        }
        if bad {
            self.scan.hex_bad.push(start);
        }
        if digits.div_ceil(2) > 32_767 {
            self.scan.strings.push((start, digits.div_ceil(2)));
        }
    }

    fn name(&mut self) -> Vec<u8> {
        let start = self.at;
        self.at += 1;
        let mut decoded = Vec::new();
        while let Some(byte) = self.byte(self.at) {
            if !regular(byte) {
                break;
            }
            self.at += 1;
            if byte == b'#' {
                let high = self.byte(self.at).and_then(hex_value);
                let low = self.byte(self.at + 1).and_then(hex_value);
                if let (Some(high), Some(low)) = (high, low) {
                    decoded.push(high * 16 + low);
                    self.at += 2;
                    continue;
                }
            }
            decoded.push(byte);
        }
        if decoded.len() > 127 {
            self.scan.names.push((start, decoded.len()));
        }
        decoded
    }

    fn open(&mut self, dict: bool) {
        self.flush();
        self.token(Token::Other);
        self.value();
        let start = self.at;
        if self.stack.len() >= self.depth {
            self.scan.deep = Some(start);
            return;
        }
        self.at += if dict { 2 } else { 1 };
        self.stack.push((dict, 0, start));
    }

    fn close(&mut self, dict: bool) {
        self.flush();
        self.at += if dict { 2 } else { 1 };
        if self.stack.last().is_some_and(|top| top.0 == dict)
            && let Some((_, count, start)) = self.stack.pop()
        {
            if dict && count / 2 > 4_095 {
                self.scan.dicts.push((start, count / 2));
            }
            if !dict && count > 8_191 {
                self.scan.arrays.push((start, count));
            }
        }
    }

    /// Ключевое слово или число; `true` — конец прохода (`stream`, `endobj`).
    fn word(&mut self) -> bool {
        let start = self.at;
        while self.byte(self.at).is_some_and(regular) {
            self.at += 1;
        }
        let lexeme = self.body.get(start..self.at).unwrap_or_default();
        match number(lexeme) {
            Some(Ok(value)) => {
                self.pending.push((start, value));
                if self.pending.len() > 2 {
                    let (at, value) = self.pending.remove(0);
                    self.range(at, value);
                }
                self.token(Token::Int(value));
                self.value();
            }
            Some(Err(real)) => {
                self.flush();
                let magnitude = real.abs();
                if magnitude > 32_767.0 || (magnitude != 0.0 && magnitude < 1.175e-38) {
                    self.scan.reals.push((start, real));
                }
                self.token(Token::Other);
                self.value();
            }
            None => match lexeme {
                b"BI" if self.bi_after.is_some_and(|after| start >= after) => {
                    self.flush();
                    self.at = start;
                    return true;
                }
                _ if self.content => {
                    self.flush();
                    self.value();
                }
                b"R" => {
                    self.pending.clear();
                    self.token(Token::R);
                    if let Some(top) = self.stack.last_mut() {
                        top.1 = top.1.saturating_sub(1);
                    }
                }
                b"stream" if self.stack.is_empty() => {
                    self.flush();
                    self.scan.stream = Some(self.at);
                    return true;
                }
                b"endobj" if self.stack.is_empty() => {
                    self.flush();
                    return true;
                }
                _ => {
                    self.flush();
                    self.token(Token::Other);
                    self.value();
                }
            },
        }
        false
    }

    /// Перешагнуть пропускаемый отрезок, если проход дошёл до него.
    fn skip(&mut self) {
        while let Some(range) = self.skips.get(self.skip) {
            if self.at < range.start {
                break;
            }
            self.at = self.at.max(range.end);
            self.skip += 1;
        }
    }

    fn run(mut self) -> Scan {
        loop {
            self.skip();
            let Some(byte) = self.byte(self.at) else {
                break;
            };
            if self.scan.deep.is_some() {
                break;
            }
            match byte {
                _ if white(byte) => self.at += 1,
                b'%' => {
                    while self.byte(self.at).is_some_and(|b| b != b'\r' && b != b'\n') {
                        self.at += 1;
                    }
                }
                b'(' => {
                    self.flush();
                    self.token(Token::Other);
                    self.value();
                    self.literal();
                }
                b'<' if self.byte(self.at + 1) == Some(b'<') => self.open(true),
                b'<' => {
                    self.flush();
                    self.token(Token::Other);
                    self.value();
                    self.hex();
                }
                b'>' if self.byte(self.at + 1) == Some(b'>') => self.close(true),
                b'[' => self.open(false),
                b']' => self.close(false),
                b'/' => {
                    self.flush();
                    let name = self.name();
                    self.token(Token::Name(name));
                    self.value();
                }
                _ if delimiter(byte) => {
                    self.flush();
                    self.at += 1;
                }
                _ => {
                    if self.word() {
                        break;
                    }
                }
            }
        }
        self.flush();
        self.scan.bytes = self.at;
        self.scan.top = pairs(&self.top);
        self.scan
    }
}

/// Пары «ключ — значение» верхнего словаря: число, ссылка или прочее.
fn pairs(tokens: &[Token]) -> Vec<(Vec<u8>, Top)> {
    let mut out = Vec::new();
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let Token::Name(key) = token else {
            index += 1;
            continue;
        };
        let value = match (
            tokens.get(index + 1),
            tokens.get(index + 2),
            tokens.get(index + 3),
        ) {
            (Some(Token::Int(num)), Some(Token::Int(r#gen)), Some(Token::R)) => {
                index += 4;
                match (u32::try_from(*num), u16::try_from(*r#gen)) {
                    (Ok(num), Ok(r#gen)) => Top::Ref(ObjId::new(num, r#gen)),
                    _ => Top::Other,
                }
            }
            (Some(Token::Int(value)), _, _) => {
                index += 2;
                Top::Int(*value)
            }
            _ => {
                index += 2;
                Top::Other
            }
        };
        out.push((key.clone(), value));
    }
    out
}

/// Пройти тело `body` с байта `start` (за `obj`; у члена `/ObjStm` — 0).
pub(crate) fn scan(body: &[u8], start: usize) -> Scan {
    Lexer {
        body,
        at: start,
        scan: Scan::default(),
        stack: Vec::new(),
        pending: Vec::new(),
        top: Vec::new(),
        content: false,
        skips: &[],
        skip: 0,
        bi_after: None,
        depth: usize::MAX,
    }
    .run()
}

/// Пройти распакованный поток содержимого `bytes` (Т27; части `/Contents` склеены через LF).
/// `skips` — хвосты `ID…EI` встроенных изображений по возрастанию: их байты не лексемы.
/// `bi_after` — поток с оборванной лексемой: с этого смещения (конец последней записи)
/// проход кончается на первом слове `BI`, хвост без записи не найти.
/// `depth` — предел открытых контейнеров: стек не растёт с распакованным потоком
/// (ревью диффа П3а-1а, п. 1); сверх предела — `Scan::deep` и конец прохода.
pub(crate) fn content(
    bytes: &[u8],
    skips: &[Range<usize>],
    bi_after: Option<usize>,
    depth: usize,
) -> Scan {
    Lexer {
        body: bytes,
        at: 0,
        scan: Scan::default(),
        stack: Vec::new(),
        pending: Vec::new(),
        top: Vec::new(),
        content: true,
        skips,
        skip: 0,
        bi_after,
        depth,
    }
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_one_value_and_not_integers() {
        let scan = scan(b"<< /A [1 0 R 2 0 R 3000000000] /Length 5 0 R >>", 0);
        assert_eq!(scan.int_bad.len(), 1, "только 3000000000");
        assert_eq!(scan.top.len(), 2);
        assert_eq!(
            scan.top.get(1),
            Some(&(b"Length".to_vec(), Top::Ref(ObjId::new(5, 0))))
        );
    }

    #[test]
    fn hex_and_literal_lengths() {
        let scan = scan(b"[<0A1> <0G> (a\\\nb\\101)]", 0);
        assert_eq!(scan.hex_odd, vec![1]);
        assert_eq!(scan.hex_bad, vec![7]);
        let real = number(b"-.5").and_then(Result::err);
        assert_eq!(real, Some(-0.5));
        assert_eq!(number(b"4.").and_then(Result::err), Some(4.0));
    }
}
