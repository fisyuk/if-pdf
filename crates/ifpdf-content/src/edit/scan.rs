//! Сканер операторов (бриф S1-26, Р10): один проход по распакованному потоку лексером
//! `ifpdf-cos`, операторы и их места, встроенные изображения по длине или `inline_end`.
//! Шрифтов и прочих ресурсов сканер не читает: компоненты именованного пространства
//! встроенного изображения даёт вызывающий.
use ifpdf_cos::lexer::{Lexer, TokenKind, whitespace};
use ifpdf_model::{Category, Dict, Name, Object};

use crate::content::{Content, InlineEnd, inline_end};
use crate::events::Span;

/// A resource operand name and the place of its operator (from the first operand to the end of the
/// operator).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NameUse {
    pub category: Category,
    pub name: Name,
    pub span: Span,
}

/// The result of a pass (R10).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Scan {
    /// The `q` depth at the end; an extra `Q` does not reduce it (as in the interpreter).
    pub depth: usize,
    /// The smallest `q` depth along the way: −1 means there was an extra `Q`.
    pub lowest: i64,
    /// `BT` is open at the end.
    pub text: bool,
    /// `BT` inside `BT` or `ET` without `BT`.
    pub text_unbalanced: bool,
    /// The `BMC`/`BDC` depth at the end.
    pub marks: usize,
    /// The smallest `BMC`/`BDC` depth: −1 means there was an extra `EMC`.
    pub lowest_marks: i64,
    /// The `BX` depth at the end.
    pub compat: usize,
    /// There was an extra `EX`.
    pub extra_ex: bool,
    /// A path is built and not painted at the end.
    pub path: bool,
    /// Operands without an operator at the end.
    pub operands: bool,
    /// A truncated token (a string, an array, a dictionary) or an inline image without an end.
    pub broken: bool,
    /// The stream touches the graphics state at the top level (an operator of [`TOUCH`] at `q`
    /// depth = 0, also inside `BT`).
    pub touches: bool,
    /// The resource operand names.
    pub names: Vec<NameUse>,
    /// The unknown operators outside `BX … EX`.
    pub unknown: Vec<Span>,
    /// The stream ends with a comment without an end-of-line (§7.2.3): for a page, the last part of
    /// `/Contents` (the parts are joined with LF). The test stand counts such pages (diff review of
    /// part 2, item 4: the tail and the call part start with LF).
    pub comment: bool,
}

/// A stream operator for editing (brief S1-43, R12): the name, the operands and the place from the
/// first operand to the end of the operator. Extra `]`, `>>`, `{`, `}` are entries too (as in the
/// scanner). `BI` is the whole inline image `BI … EI` as one place (the tokens count it as one
/// token), `operands` is empty, the dictionary and the tail are in [`Inline`].
#[derive(Clone, Debug, PartialEq)]
pub struct OpRecord {
    pub name: Vec<u8>,
    pub operands: Vec<Object>,
    pub span: Span,
    pub inline: Option<Inline>,
}

/// An inline image: the dictionary (the tokens between `BI` and `ID`; `None` if not parsed) and the
/// tail, the bytes from `ID` to the end of `EI` as in the stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Inline {
    pub dict: Option<Dict>,
    pub tail: Vec<u8>,
}

/// Операторы, которые меняют состояние графики после себя (Р10).
pub(crate) const TOUCH: [&[u8]; 32] = [
    b"cm", b"w", b"J", b"j", b"M", b"d", b"ri", b"i", b"gs", b"CS", b"cs", b"SC", b"SCN", b"sc",
    b"scn", b"G", b"g", b"RG", b"rg", b"K", b"k", b"Tc", b"Tw", b"Tz", b"TL", b"Tf", b"Tr", b"Ts",
    b"TD", b"\"", b"W", b"W*",
];

/// Операторы содержимого (ISO 32000-1, прил. A, табл. A.1).
const KNOWN: [&[u8]; 73] = [
    b"b", b"B", b"b*", b"B*", b"BDC", b"BI", b"BMC", b"BT", b"BX", b"c", b"cm", b"CS", b"cs", b"d",
    b"d0", b"d1", b"Do", b"DP", b"EI", b"EMC", b"ET", b"EX", b"f", b"F", b"f*", b"G", b"g", b"gs",
    b"h", b"i", b"ID", b"j", b"J", b"K", b"k", b"l", b"m", b"M", b"MP", b"n", b"q", b"Q", b"re",
    b"RG", b"rg", b"ri", b"s", b"S", b"SC", b"sc", b"SCN", b"scn", b"sh", b"T*", b"Tc", b"Td",
    b"TD", b"Tf", b"Tj", b"TJ", b"TL", b"Tm", b"Tr", b"Ts", b"Tw", b"Tz", b"v", b"w", b"W", b"W*",
    b"y", b"'", b"\"",
];

const CONSTRUCT: [&[u8]; 7] = [b"m", b"l", b"c", b"v", b"y", b"h", b"re"];
const PAINT: [&[u8]; 10] = [
    b"S", b"s", b"f", b"F", b"f*", b"B", b"B*", b"b", b"b*", b"n",
];

/// Операндов на стеке не больше, чем у интерпретатора.
const OPERANDS: usize = 128;

/// Признаки оператора в [`flags`].
const IS_KNOWN: u8 = 1;
const IS_TOUCH: u8 = 2;
const IS_CONSTRUCT: u8 = 4;
const IS_PAINT: u8 = 8;

/// Признаки оператора по таблицам [`KNOWN`], [`TOUCH`], [`CONSTRUCT`], [`PAINT`]: одна
/// выборка из упорядоченного словаря вместо линейных поисков на каждый оператор.
fn flags(word: &[u8]) -> u8 {
    static TABLE: std::sync::OnceLock<std::collections::BTreeMap<&'static [u8], u8>> =
        std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = std::collections::BTreeMap::new();
        for (list, flag) in [
            (&KNOWN[..], IS_KNOWN),
            (&TOUCH[..], IS_TOUCH),
            (&CONSTRUCT[..], IS_CONSTRUCT),
            (&PAINT[..], IS_PAINT),
        ] {
            for word in list {
                *table.entry(*word).or_insert(0) |= flag;
            }
        }
        table
    });
    table.get(word).copied().unwrap_or(0)
}

struct Pass<'c> {
    content: &'c Content,
    limits: &'c ifpdf_model::Limits,
    space: &'c dyn Fn(&Object) -> Option<usize>,
    scan: Scan,
    operands: Vec<Object>,
    first: Option<usize>,
    /// Режим записи операторов ([`records`]): запись отдаётся сразу, без вектора
    /// (ревью диффа S1-43 посадки 2, А-С5); `false` — остановить проход.
    records: Option<&'c mut dyn FnMut(OpRecord) -> bool>,
    /// Получатель записей остановил проход.
    stopped: bool,
}

/// Проход по `content`. `space` — компоненты пространства встроенного изображения по
/// значению `/CS`, которое не имя устройства и не массив известного семейства (имя
/// ресурса этого потока, `ICCBased`); `None` — неизвестно, конец данных ищется по `EI`.
pub(crate) fn scan_content(
    content: &Content,
    limits: &ifpdf_model::Limits,
    space: &dyn Fn(&Object) -> Option<usize>,
) -> Scan {
    let mut pass = Pass {
        content,
        limits,
        space,
        scan: Scan::default(),
        operands: Vec::new(),
        first: None,
        records: None,
        stopped: false,
    };
    pass.run();
    pass.scan.operands = !pass.operands.is_empty();
    pass.scan
}

/// Операторы потока по порядку (бриф S1-43, Р12) — тот же проход, что у сканера: те же
/// лексемы и концы встроенных изображений. Каждая запись отдаётся `visit` сразу (память
/// прохода не растёт с числом операторов; ревью диффа посадки 2, А-С5); `visit` вернул
/// `false` — проход остановлен. Итог — (оборван ли поток, остановлен ли проход):
/// оборванный поток — записи до места обрыва.
pub(crate) fn records<'c>(
    content: &'c Content,
    limits: &'c ifpdf_model::Limits,
    space: &'c dyn Fn(&Object) -> Option<usize>,
    visit: &'c mut dyn FnMut(OpRecord) -> bool,
) -> (bool, bool) {
    let mut pass = Pass {
        content,
        limits,
        space,
        scan: Scan::default(),
        operands: Vec::new(),
        first: None,
        records: Some(visit),
        stopped: false,
    };
    pass.run();
    (pass.scan.broken, pass.stopped)
}

/// Лексемы потока для правки по span (Р14): места `[начало, конец)` лексем лексера по
/// порядку; встроенное изображение `BI … EI` — одна лексема (конец данных — как у
/// сканера). Оборванная лексема или изображение — `None`.
pub(crate) fn lexemes(
    content: &Content,
    limits: &ifpdf_model::Limits,
    space: &dyn Fn(&Object) -> Option<usize>,
) -> Option<Vec<(usize, usize)>> {
    let mut pass = Pass {
        content,
        limits,
        space,
        scan: Scan::default(),
        operands: Vec::new(),
        first: None,
        records: None,
        stopped: false,
    };
    let bytes: &[u8] = &content.bytes;
    let mut out = Vec::new();
    let mut at = 0usize;
    loop {
        let mut lexer = Lexer::new(bytes, at);
        let token = match lexer.next() {
            Ok(Some(token)) => token,
            Ok(None) => return Some(out),
            Err(_) => return None,
        };
        if token.kind == TokenKind::Word && token.bytes(bytes) == b"BI" {
            let next = pass.inline_image(token.span.start, token.span.end)?;
            out.push((token.span.start, next));
            at = next;
        } else {
            out.push((token.span.start, token.span.end));
            at = token.span.end;
        }
    }
}

/// Хвост потока после последней лексемы — пробельные и комментарии — кончается
/// комментарием без конца строки (§7.2.3: комментарий — до CR или LF).
fn open_comment(rest: &[u8]) -> bool {
    let mut inside = false;
    for &byte in rest {
        match byte {
            b'\r' | b'\n' => inside = false,
            b'%' => inside = true,
            _ => {}
        }
    }
    inside
}

impl Pass<'_> {
    fn run(&mut self) {
        let bytes: &[u8] = &self.content.bytes;
        let mut at = 0usize;
        loop {
            if self.stopped {
                return;
            }
            let mut lexer = Lexer::new(bytes, at);
            let token = match lexer.next() {
                Ok(Some(token)) => token,
                Ok(None) => {
                    self.scan.comment = open_comment(bytes.get(at..).unwrap_or_default());
                    return;
                }
                Err(_) => {
                    // Незакрытая строка: до конца потока.
                    self.scan.broken = true;
                    return;
                }
            };
            match token.kind {
                TokenKind::Word => {
                    let word = token.bytes(bytes);
                    match word {
                        b"true" | b"false" | b"null" => {
                            at = self.operand(lexer, token);
                        }
                        b"BI" => match self.inline_image(token.span.start, token.span.end) {
                            Some(next) => at = next,
                            None => return,
                        },
                        _ => {
                            at = token.span.end;
                            self.operator(word, token.span.start, token.span.end);
                        }
                    }
                }
                TokenKind::Number
                | TokenKind::Name
                | TokenKind::LiteralString
                | TokenKind::HexString
                | TokenKind::ArrayOpen
                | TokenKind::DictOpen => {
                    at = self.operand(lexer, token);
                    if self.scan.broken {
                        return;
                    }
                }
                TokenKind::ArrayClose
                | TokenKind::DictClose
                | TokenKind::BraceOpen
                | TokenKind::BraceClose => {
                    at = token.span.end;
                    let word = token.bytes(bytes);
                    self.operator(word, token.span.start, token.span.end);
                }
            }
        }
    }

    /// Операнд на стек; позиция после него. Оборванный массив или словарь — конец.
    fn operand(&mut self, mut lexer: Lexer<'_>, token: ifpdf_cos::lexer::Token) -> usize {
        let start = token.span.start;
        match ifpdf_cos::operand(&mut lexer, token, self.limits) {
            Ok((object, _)) => {
                if self.first.is_none() {
                    self.first = Some(start);
                }
                if self.operands.len() >= OPERANDS {
                    self.operands.remove(0);
                }
                self.operands.push(object);
                lexer.position()
            }
            Err(_) => {
                self.scan.broken = true;
                self.content.bytes.len()
            }
        }
    }

    fn operator(&mut self, word: &[u8], start: usize, end: usize) {
        // Запись операторов имён ресурсов не собирает: их память росла бы с потоком.
        let recording = self.records.is_some();
        let from = self.first.take().unwrap_or(start);
        // Место считается только для неизвестного оператора и имени ресурса.
        let content = self.content;
        let span = || content.span(from, end);
        let operands = &self.operands;
        let scan = &mut self.scan;
        let flags = flags(word);
        if scan.depth == 0 && flags & IS_TOUCH != 0 {
            scan.touches = true;
        }
        match word {
            b"q" => scan.depth += 1,
            b"Q" => {
                if scan.depth == 0 {
                    scan.lowest = -1;
                } else {
                    scan.depth -= 1;
                }
            }
            b"BT" => {
                if scan.text {
                    scan.text_unbalanced = true;
                }
                scan.text = true;
            }
            b"ET" => {
                if !scan.text {
                    scan.text_unbalanced = true;
                }
                scan.text = false;
            }
            b"BMC" | b"BDC" => scan.marks += 1,
            b"EMC" => {
                if scan.marks == 0 {
                    scan.lowest_marks = -1;
                } else {
                    scan.marks -= 1;
                }
            }
            b"BX" => scan.compat += 1,
            b"EX" => {
                if scan.compat == 0 {
                    scan.extra_ex = true;
                } else {
                    scan.compat -= 1;
                }
            }
            _ => {}
        }
        if flags & IS_CONSTRUCT != 0 {
            scan.path = true;
        } else if flags & IS_PAINT != 0 {
            scan.path = false;
        }
        if scan.compat == 0 && flags & IS_KNOWN == 0 {
            scan.unknown.push(span());
        }
        let name_at = |index: usize| match operands.get(index) {
            Some(Object::Name(name)) => Some(name.clone()),
            _ => None,
        };
        let last = operands.len().checked_sub(1);
        let used = match word {
            b"Tf" => operands
                .len()
                .checked_sub(2)
                .and_then(name_at)
                .map(|name| (Category::Font, name)),
            b"Do" => last.and_then(name_at).map(|name| (Category::XObject, name)),
            b"gs" => last
                .and_then(name_at)
                .map(|name| (Category::ExtGState, name)),
            b"sh" => last.and_then(name_at).map(|name| (Category::Shading, name)),
            b"cs" | b"CS" => last
                .and_then(name_at)
                .filter(|name| {
                    !matches!(
                        name.as_bytes(),
                        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"
                    )
                })
                .map(|name| (Category::ColorSpace, name)),
            b"scn" | b"SCN" => last.and_then(name_at).map(|name| (Category::Pattern, name)),
            b"BDC" | b"DP" if operands.len() >= 2 => last
                .and_then(name_at)
                .map(|name| (Category::Properties, name)),
            _ => None,
        };
        if let Some((category, name)) = used
            && !recording
        {
            scan.names.push(NameUse {
                category,
                name,
                span: span(),
            });
        }
        match &mut self.records {
            Some(visit) => {
                let record = OpRecord {
                    name: word.to_vec(),
                    operands: std::mem::take(&mut self.operands),
                    span: content.span(from, end),
                    inline: None,
                };
                if !visit(record) {
                    self.stopped = true;
                }
            }
            None => self.operands.clear(),
        }
    }

    /// `BI … ID данные EI`: позиция после `EI`; конца нет — `None` (оборвано). Словарь,
    /// пространство и длина данных — как у интерпретатора (`ops.rs`, `inline_image`):
    /// словарь — лексемы до `ID` одним `<< … >>`, длина — после `check_dict`.
    fn inline_image(&mut self, bi: usize, after_bi: usize) -> Option<usize> {
        let bytes: &[u8] = &self.content.bytes;
        // Операнды перед `BI` оператору не достаются (как у интерпретатора).
        self.operands.clear();
        self.first = None;
        let mut lexer = Lexer::new(bytes, after_bi);
        let id_token = loop {
            match lexer.next() {
                Ok(Some(token)) if token.is_word(bytes, b"ID") => break token,
                Ok(Some(_)) => continue,
                Ok(None) | Err(_) => {
                    self.scan.broken = true;
                    return None;
                }
            }
        };
        let region = bytes.get(after_bi..id_token.span.start).unwrap_or_default();
        let mut synthetic = Vec::with_capacity(region.len() + 4);
        synthetic.extend_from_slice(b"<<");
        synthetic.extend_from_slice(region);
        synthetic.extend_from_slice(b">>");
        let mut dict_lexer = Lexer::new(&synthetic, 0);
        let parsed = match dict_lexer.next() {
            Ok(Some(token)) if token.kind == TokenKind::DictOpen => {
                match ifpdf_cos::operand(&mut dict_lexer, token, self.limits) {
                    Ok((Object::Dict(dict), _)) if dict_lexer.position() == synthetic.len() => {
                        Some(dict)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let id_end = id_token.span.end;
        let data_start = if bytes.get(id_end).copied().is_some_and(whitespace) {
            id_end + 1
        } else {
            id_end
        };
        let expected = match &parsed {
            Some(dict) => {
                if let Some(Object::Name(name)) = inline_get(dict, b"CS", b"ColorSpace")
                    && crate::space::device(name.as_bytes(), true).is_none()
                    && !matches!(name.as_bytes(), b"I" | b"Indexed")
                    && self.records.is_none()
                {
                    self.scan.names.push(NameUse {
                        category: Category::ColorSpace,
                        name: name.clone(),
                        span: self.content.span(bi, id_end),
                    });
                }
                inline_length(dict, self.space)
            }
            None => None,
        };
        match inline_end(bytes, data_start, expected) {
            InlineEnd::Found { next, .. } | InlineEnd::Mismatch { next, .. } => {
                if let Some(visit) = &mut self.records {
                    let record = OpRecord {
                        name: b"BI".to_vec(),
                        operands: Vec::new(),
                        span: self.content.span(bi, next),
                        inline: Some(Inline {
                            dict: parsed,
                            tail: bytes
                                .get(id_token.span.start..next)
                                .unwrap_or_default()
                                .to_vec(),
                        }),
                    };
                    if !visit(record) {
                        self.stopped = true;
                    }
                }
                Some(next)
            }
            InlineEnd::Missing => {
                self.scan.broken = true;
                None
            }
        }
    }
}

/// Длина данных встроенного изображения без фильтра — счёт интерпретатора (`ops.rs`,
/// `inline_image`): правила E8, E9 (трафарет), E12 (нет `/CS` — DeviceRGB), значения
/// после `check_dict`, `H · ⌈W · компоненты · BPC / 8⌉`. С фильтром, при отказе
/// пространства или неизвестных размерах — `None` (конец ищется по `EI`). Умножения —
/// с проверкой: переполнение — `None`.
pub(crate) fn inline_length(
    dict: &ifpdf_model::Dict,
    space: &dyn Fn(&Object) -> Option<usize>,
) -> Option<u128> {
    use crate::image::{DictKeys, Shape, check_dict};
    use crate::read::number;
    let filter = inline_get(dict, b"F", b"Filter");
    let filtered = filter.is_some_and(|f| !matches!(f, Object::Null));
    let jpx = match filter {
        Some(Object::Name(name)) => name.as_bytes() == b"JPXDecode",
        Some(Object::Array(items)) => items
            .iter()
            .rev()
            .find_map(|item| match item {
                Object::Name(name) => Some(name),
                _ => None,
            })
            .is_some_and(|name| name.as_bytes() == b"JPXDecode"),
        _ => false,
    };
    let image_mask = matches!(
        inline_get(dict, b"IM", b"ImageMask"),
        Some(Object::Bool(true))
    );
    let width = inline_get(dict, b"W", b"Width");
    let height = inline_get(dict, b"H", b"Height");
    let bits = inline_get(dict, b"BPC", b"BitsPerComponent");
    let mask = inline_get(dict, b"Mask", b"Mask");
    let cs = inline_get(dict, b"CS", b"ColorSpace");
    let both = image_mask && cs.is_some();
    let bpc_one = bits.is_none_or(|found| number(found) == Some(1.0));
    let stencil = image_mask && (!both || (bpc_one && mask.is_none()));
    let components = if stencil {
        Some(1usize)
    } else {
        match cs {
            Some(cs) => space(cs),
            // E12: без `/ColorSpace` — DeviceRGB; у JPX пространство даёт файл.
            None if !jpx => Some(3),
            None => None,
        }
    };
    let items = |object: &Object| -> Vec<Option<f64>> {
        match object {
            Object::Array(items) => items.iter().map(number).collect(),
            _ => vec![None],
        }
    };
    let keys = DictKeys {
        width,
        height,
        bits,
        decode: inline_get(dict, b"D", b"Decode").map(items),
        key: mask.filter(|m| matches!(m, Object::Array(_))).map(items),
        intent: inline_get(dict, b"Intent", b"Intent"),
        interpolate: inline_get(dict, b"I", b"Interpolate"),
        abbreviated: Vec::new(),
    };
    let checked = check_dict(
        &keys,
        &Shape {
            stencil,
            components,
            jpx,
        },
    );
    let width = width.and_then(number).map(|_| checked.width);
    let height = height.and_then(number).map(|_| checked.height);
    let bpc = if stencil {
        Some(1.0)
    } else {
        checked.bits.map(|b| b as f64)
    };
    match (filtered, width, height, bpc, components) {
        (false, Some(w), Some(h), Some(b), Some(c))
            if w >= 0.0 && h >= 0.0 && b > 0.0 && w < 1e15 && h < 1e15 =>
        {
            let row = (w as u128)
                .checked_mul(c as u128)?
                .checked_mul(b as u128)?
                .div_ceil(8);
            row.checked_mul(h as u128)
        }
        _ => None,
    }
}

/// Ключ словаря встроенного изображения: сокращение, иначе полное имя (как `inline_get`
/// интерпретатора).
fn inline_get<'o>(dict: &'o ifpdf_model::Dict, short: &[u8], long: &[u8]) -> Option<&'o Object> {
    dict.get(short).or_else(|| dict.get(long))
}
