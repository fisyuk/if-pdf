//! PDF values (§7.3) and their parse from tokens.
//!
//! A repeated key is case 2: the first value stays, as in Ghostscript, the rest do not get into the
//! [`Dict`] but are parsed; the warning `pdf.duplicate_key` goes to [`Parsed::warnings`].
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::bytes::Slice;
use crate::error::{Error, Limits, Warning, limit, malformed, quote};
use crate::lexer::{self, Lexer, Token, TokenKind};
use crate::repair::RepairKind;

/// The number and generation of an indirect object.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjId {
    pub num: u32,
    pub r#gen: u16,
}

impl ObjId {
    pub fn new(num: u32, r#gen: u16) -> Self {
        Self { num, r#gen }
    }
}

/// A PDF value.
#[derive(Clone, Debug, PartialEq)]
pub enum Object {
    Null,
    Bool(bool),
    Int(i64),
    Real(Real),
    Str(Vec<u8>),
    Name(Name),
    Array(Vec<Object>),
    Dict(Dict),
    Ref(ObjId),
}

impl Object {
    pub fn as_dict(&self) -> Option<&Dict> {
        match self {
            Self::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_name(&self) -> Option<&[u8]> {
        match self {
            Self::Name(name) => Some(name.as_bytes()),
            _ => None,
        }
    }

    pub fn as_ref_id(&self) -> Option<ObjId> {
        match self {
            Self::Ref(id) => Some(*id),
            _ => None,
        }
    }
}

/// A real: the token as in the file and its `f64` (`str::parse`).
#[derive(Clone, PartialEq)]
pub struct Real {
    lexeme: Lexeme,
    value: f64,
}

/// `size_of::<Object>()` is part of the memory estimate of the parsed value (`ifpdf-content`,
/// `read.rs`): the token inside `Real` itself (brief S1-37, R8) does not increase it.
const _: () = assert!(std::mem::size_of::<Object>() <= 48);

/// The longest real token that is stored in the value itself, without the heap.
const SHORT: usize = 22;

/// The token bytes: a short one in the value itself, a long one on the heap (brief S1-37, R8: no
/// allocation per real content).
#[derive(Clone)]
enum Lexeme {
    Short { len: u8, bytes: [u8; SHORT] },
    Long(Box<[u8]>),
}

impl Lexeme {
    fn new(bytes: &[u8]) -> Self {
        match u8::try_from(bytes.len()) {
            Ok(len) if bytes.len() <= SHORT => {
                let mut short = [0; SHORT];
                if let Some(head) = short.get_mut(..bytes.len()) {
                    head.copy_from_slice(bytes);
                }
                Self::Short { len, bytes: short }
            }
            _ => Self::Long(bytes.into()),
        }
    }

    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Short { len, bytes } => bytes.get(..usize::from(*len)).unwrap_or_default(),
            Self::Long(bytes) => bytes,
        }
    }
}

impl PartialEq for Lexeme {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

/// Like the former `derive(Debug)` with the token `Vec<u8>`: `Real { lexeme: [..], value: .. }`.
impl std::fmt::Debug for Real {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Real")
            .field("lexeme", &self.lexeme.as_bytes())
            .field("value", &self.value)
            .finish()
    }
}

impl Real {
    /// A new real (brief S1-25, R5): the token is Rust `Display`, the shortest form with an exact
    /// round trip and without an exponent (§7.3.3, note 1; measurement — brief S1-25, 'Facts'); an
    /// integral value gets `.0`, so that reading it back gives a real. NaN and ∞ are `Malformed`.
    /// No rounding.
    pub fn new(value: f64) -> Result<Real, Error> {
        if !value.is_finite() {
            return Err(malformed("real number is not finite"));
        }
        let mut lexeme = format!("{value}").into_bytes();
        if !lexeme.contains(&b'.') {
            lexeme.extend_from_slice(b".0");
        }
        Ok(Real {
            lexeme: Lexeme::new(&lexeme),
            value,
        })
    }

    pub fn lexeme(&self) -> &[u8] {
        self.lexeme.as_bytes()
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    /// The value as Ghostscript 10.08.0 reads it (`docs/research/21_gs_fill_rules.md` §1.1,
    /// `docs/research/23_gs_color_rules.md` §5.1): in `float32` by its own parsing, not `f32` of
    /// the exact value. The integer part is a signed 32-bit; the fraction is the quotient of two
    /// `float32`, where each step `10·n + digit` is rounded once, as in the reference arm64 build;
    /// then an addition in `float32`. The render reference needs it.
    ///
    /// The second value is the gs reading limit: |integer part| ≥ 2³¹ (gs silently reads a negative
    /// one, and from 2³² modulo 2³² with a message). Then the value is `f32` of the exact
    /// [`Real::value`]: by the standard (decision on the gs limits, brief S1-14, R15).
    pub fn gs(&self) -> (f32, bool) {
        gs_real(self.lexeme.as_bytes()).unwrap_or((self.value as f32, true))
    }
}

/// Parsing a real from its token by the gs rule; `None` — |integer part| ≥ 2³¹.
fn gs_real(lexeme: &[u8]) -> Option<(f32, bool)> {
    // The accumulation of the fraction stops when n > (FLT_MAX − 9)/10 (`research/21` §1.1).
    const STOP: f32 = (f32::MAX - 9.0) / 10.0;
    let mut bytes = lexeme.iter().copied().peekable();
    let mut negative = false;
    while let Some(sign @ (b'+' | b'-')) = bytes.peek().copied() {
        negative |= sign == b'-';
        bytes.next();
    }
    let mut whole: u32 = 0;
    while let Some(digit @ b'0'..=b'9') = bytes.peek().copied() {
        whole = whole
            .checked_mul(10)
            .and_then(|value| value.checked_add(u32::from(digit - b'0')))
            .filter(|value| *value < 1 << 31)?;
        bytes.next();
    }
    let (mut n, mut d) = (0.0f32, 1.0f32);
    if bytes.next() == Some(b'.') {
        for digit in bytes.take_while(u8::is_ascii_digit) {
            if n > STOP {
                break;
            }
            n = n.mul_add(10.0, f32::from(digit - b'0'));
            d *= 10.0;
        }
    }
    let value = whole as f32 + n / d;
    Some((if negative { -value } else { value }, false))
}

/// A name after expanding `#xx`. The bytes are behind an `Arc`: a clone does not copy the name,
/// however many times call results hand out one shared name (result of S1-11, open question 3;
/// brief S1-12, item 11).
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Name {
    bytes: Arc<[u8]>,
}

impl Name {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: Arc::from(bytes.into()),
        }
    }

    /// Whether two names share one copy of the bytes.
    pub fn shares(&self, other: &Name) -> bool {
        Arc::ptr_eq(&self.bytes, &other.bytes)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// From how many pairs a dictionary gets an index by key.
const INDEXED: usize = 32;

/// A dictionary: pairs in file order, without repeated keys. A dictionary of [`INDEXED`] pairs or
/// more has an index: pair numbers in key order, a key lookup in O(log n). The index is 4 bytes per
/// pair, which is already counted in `Limits::items` and `Limits::value_items`.
#[derive(Clone, Default)]
pub struct Dict {
    entries: Vec<(Name, Object)>,
    index: Vec<u32>,
}

impl PartialEq for Dict {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl std::fmt::Debug for Dict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dict")
            .field("entries", &self.entries)
            .finish()
    }
}

impl Dict {
    /// Pairs without repeated keys; the index is for a dictionary of [`INDEXED`] pairs or more.
    fn new(entries: Vec<(Name, Object)>) -> Self {
        let mut index = Vec::new();
        if entries.len() >= INDEXED {
            // At most `Limits::items` pairs, the pair number fits in `u32`.
            index = (0..entries.len())
                .filter_map(|position| u32::try_from(position).ok())
                .collect();
            index.sort_unstable_by(|left, right| {
                Self::key_at(&entries, *left).cmp(Self::key_at(&entries, *right))
            });
        }
        Self { entries, index }
    }

    fn key_at(entries: &[(Name, Object)], position: u32) -> &[u8] {
        entries
            .get(position as usize)
            .map_or(&[][..], |(name, _)| name.as_bytes())
    }

    pub fn get(&self, key: &[u8]) -> Option<&Object> {
        if self.index.is_empty() {
            return self
                .entries
                .iter()
                .find(|(name, _)| name.as_bytes() == key)
                .map(|(_, value)| value);
        }
        let found = self
            .index
            .binary_search_by(|position| Self::key_at(&self.entries, *position).cmp(key))
            .ok()?;
        let position = *self.index.get(found)?;
        self.entries.get(position as usize).map(|(_, value)| value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Name, &Object)> {
        self.entries.iter().map(|(name, value)| (name, value))
    }

    /// Pairs in dictionary order.
    pub(crate) fn pairs(&self) -> &[(Name, Object)] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains_key(&self, key: &[u8]) -> bool {
        self.get(key).is_some()
    }

    /// A dictionary from pairs in their order; a repeated key is `Malformed` (brief S1-25,
    /// contract).
    pub fn from_pairs(pairs: Vec<(Name, Object)>) -> Result<Dict, Error> {
        let mut keys = BTreeSet::new();
        for (name, _) in &pairs {
            if !keys.insert(name.as_bytes()) {
                return Err(malformed(format!(
                    "duplicate key /{} in a dictionary",
                    quote(name.as_bytes())
                )));
            }
        }
        Ok(Dict::new(pairs))
    }

    /// Replace the value of a key in place or add a pair at the end; the previous value.
    pub fn insert(&mut self, key: Name, value: Object) -> Option<Object> {
        if let Some(position) = self.position(key.as_bytes()) {
            let slot = self.entries.get_mut(position)?;
            return Some(std::mem::replace(&mut slot.1, value));
        }
        self.entries.push((key, value));
        let position = self.entries.len() - 1;
        if self.entries.len() == INDEXED {
            *self = Dict::new(std::mem::take(&mut self.entries));
        } else if !self.index.is_empty()
            && let Ok(position) = u32::try_from(position)
        {
            let key = Self::key_at(&self.entries, position);
            let at = self
                .index
                .partition_point(|other| Self::key_at(&self.entries, *other) < key);
            self.index.insert(at, position);
        }
        None
    }

    /// Remove a key; the previous value. The index of a dictionary of [`INDEXED`] pairs or more is
    /// recomputed.
    pub fn remove(&mut self, key: &[u8]) -> Option<Object> {
        let position = self.position(key)?;
        let (_, value) = self.entries.remove(position);
        *self = Dict::new(std::mem::take(&mut self.entries));
        Some(value)
    }

    /// The number of the pair with key `key`.
    fn position(&self, key: &[u8]) -> Option<usize> {
        if self.index.is_empty() {
            return self
                .entries
                .iter()
                .position(|(name, _)| name.as_bytes() == key);
        }
        let found = self
            .index
            .binary_search_by(|position| Self::key_at(&self.entries, *position).cmp(key))
            .ok()?;
        self.index.get(found).map(|position| *position as usize)
    }
}

/// A stream: the dictionary and data as in the file — exactly `/Length` bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub dict: Dict,
    pub data: Slice,
}

/// The value of an indirect object.
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Object(Object),
    Stream(Stream),
}

/// The result of [`crate::File::get`]: the value and the value's warnings.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub body: Body,
    pub warnings: Vec<Warning>,
    /// The weight of a value by the `Limits::value_items` counter — the same that the `get` cache
    /// takes: array items and dictionary pairs together with the stream dictionary; a value without
    /// items weighs 1.
    pub items: usize,
}

/// One content operand (§7.8.2) starting at the token `token`, already taken from `lexer`: the same
/// rules and limits as for object values (S1-10) — `Limits::items`, `value_items` per operand and
/// `depth`; in a dictionary the first value of a repeated key stays, with the warning
/// `pdf.duplicate_key`. The lexer moves past the operand. Offsets of errors and warnings are
/// positions in the lexer's slice, there is no object.
pub fn operand(
    lexer: &mut Lexer<'_>,
    token: Token,
    limits: &Limits,
) -> Result<(Object, Vec<Warning>), Error> {
    content_operand(lexer, token, limits, false)
}

impl Object {
    /// [`operand`] under the gs reading of content (DECISIONS 2026-12-09, "gs repairs, general
    /// rule"; brief S1-102, K5): a word in exponent form (`5e1`, `5E+1`, `.5e2`, `5.e1`) is read
    /// as the real of its value, as an object value is read with `RepairKind::Number`, with the
    /// warning `pdf.repair_number`; the other content rules of [`operand`] (`#00` in a name, a
    /// reference out of range) are unchanged. An associated function, so that the entry point
    /// sits next to [`operand`].
    pub fn operand_gs(
        lexer: &mut Lexer<'_>,
        token: Token,
        limits: &Limits,
    ) -> Result<(Object, Vec<Warning>), Error> {
        content_operand(lexer, token, limits, true)
    }
}

/// A content operand; `numbers`: a word in exponent form is a real.
fn content_operand(
    lexer: &mut Lexer<'_>,
    token: Token,
    limits: &Limits,
    numbers: bool,
) -> Result<(Object, Vec<Warning>), Error> {
    let mut values = Values::new(lexer.clone(), None, limits, |at| at).numbers(numbers);
    values.content = true;
    let result = values.token_value(token, 0);
    *lexer = values.lexer;
    result.map(|object| (object, values.warnings))
}

/// The version from the header `%PDF-M.m`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Version {
    pub major: u8,
    pub minor: u8,
}

/// Parsing values from tokens. Lexer positions are turned into error offsets through `locate`: for
/// a direct object it is the offset in the file, for a compressed object of an `/ObjStm` — the
/// offset of the stream itself.
pub(crate) struct Values<'a, F: Fn(usize) -> usize> {
    pub(crate) lexer: Lexer<'a>,
    pub(crate) object: Option<ObjId>,
    pub(crate) limits: Limits,
    pub(crate) locate: F,
    pub(crate) warnings: Vec<Warning>,
    /// How many more array items and dictionary pairs can be parsed: the limit
    /// `Limits::value_items` per value or the shared open counter.
    pub(crate) items_left: usize,
    /// Repeated keys in a value: the first [`DUPLICATES`] get a warning each, the rest — one
    /// summary warning; `summary` is its place in `warnings`.
    duplicates: usize,
    summary: Option<usize>,
    /// A content operand ([`operand`]): `#00` in a name and a reference out of range stay errors
    /// (brief S1-95, R3, R4: content keeps its class).
    content: bool,
    /// The set holds `RepairKind::Number`: a word in exponent form is a real (brief S1-95, R2).
    numbers: bool,
    /// The codes already warned in this value: `pdf.name_nul`, `pdf.reference_range` — once per
    /// parsed object (brief S1-95, R3, R4).
    warned: BTreeSet<&'static str>,
}

/// The greatest number of `pdf.duplicate_key` warnings about a repeated key in one value; beyond it
/// — one summary warning with the same code. The model hands out the warnings of an object at every
/// lazy step, and half a million repeats in a shared `/Resources` would be repeated on every page
/// (a re-check of the diff review of S1-11, `b13`).
const DUPLICATES: usize = 16;

impl<'a, F: Fn(usize) -> usize> Values<'a, F> {
    pub(crate) fn new(lexer: Lexer<'a>, object: Option<ObjId>, limits: &Limits, locate: F) -> Self {
        Self {
            lexer,
            object,
            limits: *limits,
            locate,
            warnings: Vec::new(),
            items_left: limits.value_items,
            duplicates: 0,
            summary: None,
            content: false,
            numbers: false,
            warned: BTreeSet::new(),
        }
    }

    /// Read words in exponent form as reals (the set holds `RepairKind::Number`).
    pub(crate) fn numbers(mut self, on: bool) -> Self {
        self.numbers = on;
        self
    }

    /// A word in exponent form with `RepairKind::Number`: the real of its decimal value rounded once
    /// to `f64`, `pdf.repair_number` once per value (brief S1-95, R2); `None` — not such a word.
    /// In content only under the gs reading ([`Object::operand_gs`]).
    fn exponent(&mut self, bytes: &[u8], at: usize) -> Option<Result<Object, Error>> {
        if !self.numbers || !lexer::exponent_syntax(bytes) {
            return None;
        }
        let value = std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| text.parse::<f64>().ok())
            .filter(|value| value.is_finite());
        let Some(real) = value.and_then(|value| Real::new(value).ok()) else {
            return Some(Err(self.fail(malformed("real number out of range"), at)));
        };
        self.once(
            RepairKind::Number.code(),
            format!(
                "number in exponent form '{}': read as {} (§7.3.3)",
                quote(bytes),
                quote(real.lexeme())
            ),
            at,
        );
        Some(Ok(Object::Real(real)))
    }

    /// A warning with the code `code` once per parsed value.
    fn once(&mut self, code: &'static str, text: String, at: usize) {
        if self.warned.insert(code) {
            self.warnings
                .push(Warning::new(code, text).at(self.object, (self.locate)(at)));
        }
    }

    /// Name bytes of the token `bytes` (with the leading `/`): in an object `#00` is the byte 0x00
    /// with `pdf.name_nul` (brief S1-95, R4, case 2); in content an error as before.
    fn name(&mut self, bytes: &[u8], at: usize) -> Result<Vec<u8>, Error> {
        let raw = bytes.get(1..).unwrap_or_default();
        if self.content {
            return lexer::name(raw).map_err(|error| self.fail(error, at));
        }
        let (name, nul) = lexer::name_nul(raw).map_err(|error| self.fail(error, at))?;
        if nul {
            self.once(
                "pdf.name_nul",
                format!(
                    "#00 in the name /{}: read as the byte 0x00 (§7.3.5)",
                    quote(raw)
                ),
                at,
            );
        }
        Ok(name)
    }

    /// A repeat of the key `key` in a dictionary at position `at`.
    fn duplicate(&mut self, key: &[u8], at: usize) {
        self.duplicates += 1;
        if self.duplicates <= DUPLICATES {
            self.warnings.push(
                Warning::new(
                    "pdf.duplicate_key",
                    format!(
                        "duplicate key /{} in a dictionary: the first value is kept",
                        quote(key)
                    ),
                )
                .at(self.object, (self.locate)(at)),
            );
            return;
        }
        let text = format!(
            "more duplicate keys in the value: {}; the first value is kept for each",
            self.duplicates - DUPLICATES
        );
        match self.summary.and_then(|index| self.warnings.get_mut(index)) {
            Some(summary) => summary.text = text,
            None => {
                self.summary = Some(self.warnings.len());
                self.warnings.push(
                    Warning::new("pdf.duplicate_key", text).at(self.object, (self.locate)(at)),
                );
            }
        }
    }

    /// Take the remainder of the shared item counter instead of its own limit.
    pub(crate) fn sharing(mut self, items_left: usize) -> Self {
        self.items_left = items_left;
        self
    }

    fn fail(&self, error: Error, position: usize) -> Error {
        error.at(self.object, (self.locate)(position))
    }

    fn bytes(&self, token: &Token) -> &'a [u8] {
        token.bytes(self.lexer.source())
    }

    /// The next value; `None` — no more tokens.
    pub(crate) fn value(&mut self) -> Result<Option<Object>, Error> {
        let position = self.lexer.position();
        let token = self
            .lexer
            .next()
            .map_err(|error| self.fail(error, position))?;
        match token {
            Some(token) => self.token_value(token, 0).map(Some),
            None => Ok(None),
        }
    }

    /// Exactly one value up to the end of the lexer slice.
    pub(crate) fn single(&mut self) -> Result<Object, Error> {
        let start = self.lexer.position();
        let value = self
            .value()?
            .ok_or_else(|| self.fail(malformed("missing object value"), start))?;
        self.end()?;
        Ok(value)
    }

    /// After the value only white space and comments.
    pub(crate) fn end(&mut self) -> Result<(), Error> {
        let position = self.lexer.position();
        match self
            .lexer
            .next()
            .map_err(|error| self.fail(error, position))?
        {
            None => Ok(()),
            Some(token) => {
                let message = if token.is_word(self.lexer.source(), b"stream") {
                    "stream where only a value is allowed"
                } else {
                    "extra tokens after the value"
                };
                Err(self.fail(malformed(message), token.span.start))
            }
        }
    }

    fn next_token(&mut self) -> Result<Token, Error> {
        let position = self.lexer.position();
        self.lexer
            .next()
            .map_err(|error| self.fail(error, position))?
            .ok_or_else(|| self.fail(malformed("unclosed array or dictionary"), position))
    }

    fn token_value(&mut self, token: Token, depth: usize) -> Result<Object, Error> {
        let bytes = self.bytes(&token);
        let at = token.span.start;
        let fail = |error: Error| error.at(self.object, (self.locate)(at));
        match token.kind {
            TokenKind::Number if token.is_integer(self.lexer.source()) => {
                if let Some(reference) = self.reference(&token)? {
                    return Ok(reference);
                }
                lexer::integer(bytes)
                    .map(Object::Int)
                    .map_err(|error| self.fail(error, at))
            }
            TokenKind::Number => lexer::real(bytes)
                .map(|value| {
                    Object::Real(Real {
                        lexeme: Lexeme::new(bytes),
                        value,
                    })
                })
                .map_err(fail),
            TokenKind::Name => self
                .name(bytes, at)
                .map(|name| Object::Name(Name::new(name))),
            TokenKind::LiteralString => {
                let raw = bytes
                    .get(1..bytes.len().saturating_sub(1))
                    .unwrap_or_default();
                Ok(Object::Str(lexer::literal(raw)))
            }
            TokenKind::HexString => {
                let raw = bytes
                    .get(1..bytes.len().saturating_sub(1))
                    .unwrap_or_default();
                lexer::hex(raw).map(Object::Str).map_err(fail)
            }
            TokenKind::ArrayOpen => {
                self.nest(depth, at)?;
                let mut items = Vec::new();
                loop {
                    let token = self.next_token()?;
                    if token.kind == TokenKind::ArrayClose {
                        return Ok(Object::Array(items));
                    }
                    self.count(items.len(), token.span.start)?;
                    items.push(self.token_value(token, depth + 1)?);
                }
            }
            TokenKind::DictOpen => {
                self.nest(depth, at)?;
                self.dict(depth + 1).map(Object::Dict)
            }
            TokenKind::Word => match bytes {
                b"true" => Ok(Object::Bool(true)),
                b"false" => Ok(Object::Bool(false)),
                b"null" => Ok(Object::Null),
                _ => self.exponent(bytes, at).unwrap_or_else(|| {
                    Err(self.fail(
                        malformed(format!("unknown word '{}' in the value", quote(bytes))),
                        at,
                    ))
                }),
            },
            TokenKind::BraceOpen | TokenKind::BraceClose => {
                Err(self.fail(malformed("curly brace in the value"), at))
            }
            TokenKind::ArrayClose | TokenKind::DictClose => {
                Err(self.fail(malformed("unmatched closing bracket"), at))
            }
        }
    }

    fn nest(&self, depth: usize, at: usize) -> Result<(), Error> {
        if depth >= self.limits.depth {
            return Err(self.fail(limit("PDF value is nested too deeply"), at));
        }
        Ok(())
    }

    /// The limit of items of one array or dictionary and of the whole value.
    fn count(&mut self, items: usize, at: usize) -> Result<(), Error> {
        if items >= self.limits.items {
            return Err(self.fail(limit("too many elements in a PDF array or dictionary"), at));
        }
        self.items_left = self
            .items_left
            .checked_sub(1)
            .ok_or_else(|| self.fail(limit("too many elements in a PDF value"), at))?;
        Ok(())
    }

    /// A reference `N G R`: N from 0 to `u32::MAX`, G from 0 to 65 535. `0 0 R` is a reference.
    /// Unsigned N and G out of these ranges (N beyond `i64` too) in an object: a reference to an
    /// undefined object, `null` with `pdf.reference_range` (§7.3.10; brief S1-95, R3); the number is
    /// never truncated into range. A signed N or G and any such reference in content: an error.
    fn reference(&mut self, first: &Token) -> Result<Option<Object>, Error> {
        let source = self.lexer.source();
        let mut ahead = self.lexer.clone();
        let Some(second) = ahead.next().ok().flatten() else {
            return Ok(None);
        };
        if !second.is_integer(source) {
            return Ok(None);
        }
        let Some(third) = ahead.next().ok().flatten() else {
            return Ok(None);
        };
        if !third.is_word(source, b"R") {
            return Ok(None);
        }
        self.lexer = ahead;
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
            (Some(number), Some(generation)) => {
                Ok(Some(Object::Ref(ObjId::new(number, generation))))
            }
            _ if !self.content && first.is_unsigned(source) && second.is_unsigned(source) => {
                self.once(
                    "pdf.reference_range",
                    format!(
                        "reference {} {} R is outside the object number or generation range: \
                         null (§7.3.10)",
                        quote(first.bytes(source)),
                        quote(second.bytes(source))
                    ),
                    first.span.start,
                );
                Ok(Some(Object::Null))
            }
            _ => Err(self.fail(malformed("invalid reference N G R"), first.span.start)),
        }
    }

    fn dict(&mut self, depth: usize) -> Result<Dict, Error> {
        let mut entries: Vec<(Name, Object)> = Vec::new();
        // A repeat is looked up in a set of keys: the check is not quadratic in their number.
        let mut keys = BTreeSet::new();
        let mut pairs = 0;
        loop {
            let token = self.next_token()?;
            if token.kind == TokenKind::DictClose {
                return Ok(Dict::new(entries));
            }
            let at = token.span.start;
            self.count(pairs, at)?;
            pairs += 1;
            if token.kind != TokenKind::Name {
                return Err(self.fail(malformed("dictionary key is not a name"), at));
            }
            let key = self.name(self.bytes(&token), at)?;
            let value_token = self.next_token()?;
            if value_token.kind == TokenKind::DictClose {
                return Err(self.fail(malformed("dictionary key has no value"), at));
            }
            let value = self.token_value(value_token, depth)?;
            if !keys.insert(key.clone()) {
                self.duplicate(&key, at);
            } else {
                entries.push((Name::new(key), value));
            }
        }
    }
}

#[cfg(test)]
mod tests;
