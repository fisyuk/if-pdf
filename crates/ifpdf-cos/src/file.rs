//! An opened file: header, tail, chain of xref sections, revision index, bodies and gaps (§7.5).
//! One path for all files — the rules of the S1-6 chain without a rebuild.
//!
//! [`File::open`] checks the bounds and the structure; the values of objects are parsed by
//! [`File::get`]. The open warnings do not depend on what was read afterwards.
use std::borrow::Cow;
use std::collections::btree_map::Entry as Slot;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex};

use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, Limits, Warning, limit, malformed, quote, unsupported};
use crate::filter::{self, Filter, Params, Predictor, PredictorKind, Work};
use crate::indirect::{self, Closing, Fix, Head, HeadKind, Length, Word};
use crate::lexer::{Lexer, boundary, whitespace};
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed, Stream, Version};
use crate::objstm::{self, Container};
use crate::repair::{Repair, RepairKind, is_repair_code};
use crate::scan;
use crate::xref::{
    self, Raw, direct_name, keyword_at, optional_int, required_int, root_of, skip_whitespace,
    structural_limit,
};

/// An entry of the merged index or of a section.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Entry {
    /// The body in the file: from the first digit of N to the end of `endobj`.
    Direct {
        r#gen: u16,
        span: Range<usize>,
    },
    /// A compressed object of `/ObjStm` number `stream`, at index `index`.
    Packed {
        stream: u32,
        index: u32,
    },
    Free {
        r#gen: u16,
    },
    /// An entry of a stream section about itself or pointing to the start of another section: it
    /// closes the number.
    Service {
        r#gen: u16,
    },
    /// The entry `n` with offset 0 (`pdf.xref_zero`): not in use.
    ZeroOffset {
        r#gen: u16,
    },
}

/// Kind of section.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionKind {
    Table,
    Stream(ObjId),
    /// A table with an `/XRefStm` stream at `offset`.
    Hybrid {
        stream: ObjId,
        offset: usize,
    },
    /// A table rebuilt by scanning the file (kind `xref`, S1-61 R3): the section is not in the
    /// file, `Revision::offset` is 0.
    Rebuilt,
}

/// A section of the chain and its own entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision {
    pub offset: usize,
    pub kind: SectionKind,
    /// The trailer of a table or the dictionary of a stream section.
    pub trailer: Dict,
    pub entries: BTreeMap<u32, Entry>,
}

/// The revision index: merged entries without selection by reachability.
#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    /// `/Size` of the newest section; with kind `size` — the number equal to `/Size`, + 1.
    pub size: u32,
    pub entries: BTreeMap<u32, Entry>,
    /// From the new section to the old one.
    pub revisions: Vec<Revision>,
    /// Bodies outside sections (`pdf.gap`).
    pub orphans: BTreeSet<ObjId>,
}

impl Index {
    /// Whether the number has an in-use entry above `/Size`: missing by ISO 32000-2 Table 15
    /// (`pdf.size`), so it is not in `entries`, while the newest section that lists it holds a body
    /// or a compressed object. A number with no entry, or with a free one, gives `false`; after a
    /// rebuild `/Size` cuts nothing, so the answer is `false` for every number.
    pub fn above_size(&self, number: u32) -> bool {
        !self.entries.contains_key(&number)
            && self
                .revisions
                .iter()
                .find_map(|revision| revision.entries.get(&number))
                .is_some_and(|entry| matches!(entry, Entry::Direct { .. } | Entry::Packed { .. }))
    }
}

/// The result of [`File::decode`].
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub warnings: Vec<Warning>,
    /// The image filter at which decompression stopped.
    pub image: Option<ImageFilter>,
}

/// The parsed `/Filter` chain of a stream.
struct Chain {
    filters: Vec<Filter>,
    params: Vec<Params>,
    /// Predictor of the last link in the chain (brief S1-17, R4).
    predictor: Option<Predictor>,
    real_predictor: bool,
    image: Option<ImageFilter>,
}

/// The image filter at the end of the chain and its `/DecodeParms`.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageFilter {
    pub name: Name,
    pub params: Option<Dict>,
}

/// A live direct body: the boundary and the stream frame.
#[derive(Clone, Debug)]
struct Located {
    head: Head,
    data: Option<Range<usize>>,
}

/// Cache of [`File::get`] with the shared limit `Limits::cache_items`: an entry weighs as many
/// items as the value has (at least 1), the oldest are evicted over the limit.
#[derive(Debug, Default)]
struct Cache {
    values: BTreeMap<ObjId, (Result<Arc<Parsed>, Error>, usize)>,
    /// Insertion order.
    order: VecDeque<ObjId>,
    items: usize,
}

impl Cache {
    fn get(&self, id: ObjId) -> Option<Result<Arc<Parsed>, Error>> {
        self.values.get(&id).map(|(result, _)| result.clone())
    }

    /// Remember the result of `get`. A repeat of the same number (two streams at once) does not
    /// change the count; a value heavier than the limit is not cached.
    fn insert(&mut self, id: ObjId, result: Result<Arc<Parsed>, Error>, weight: usize, cap: usize) {
        let weight = weight.max(1);
        if weight > cap || self.values.contains_key(&id) {
            return;
        }
        while self.items + weight > cap {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, freed)) = self.values.remove(&oldest) {
                self.items -= freed;
            }
        }
        self.values.insert(id, (result, weight));
        self.order.push_back(id);
        self.items += weight;
    }
}

/// A body at offset 0 found by scanning (R3a): the body, its end, the header and frame warnings
/// with `pdf.repair_xref_zero` last, and the body repair.
#[derive(Clone, Debug)]
struct Zero {
    located: Located,
    end: usize,
    warnings: Vec<Warning>,
    fix: Option<BodyFix>,
}

/// Why the body at offset 0 was not taken (R3a): the result of the search, as a value, not text.
#[derive(Clone, Debug)]
enum Miss {
    /// By scanning there is no body of the number with this generation.
    Absent(Error),
    /// The bodies of the number differ, and the set has no `duplicate` kind.
    Duplicate(Error),
    /// Another error: scan, header, frame.
    Failed(Error),
}

impl Miss {
    fn error(self) -> Error {
        match self {
            Self::Absent(error) | Self::Duplicate(error) | Self::Failed(error) => error,
        }
    }
}

/// Body repair (R5, 'body with body repair'): on open or on reading the R3a body, the kind
/// `length`, `truncated`, `endobj`, `stream_keyword` or `generation` fired.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct BodyFix {
    /// `length` or `truncated` fired: the stream frame is not by `/Length`.
    pub(crate) frame: bool,
}

/// Kinds of body repair (R5).
const BODY_KINDS: [RepairKind; 5] = [
    RepairKind::Length,
    RepairKind::Truncated,
    RepairKind::Endobj,
    RepairKind::StreamKeyword,
    RepairKind::Generation,
];

/// Count the warning kind in the body repair: the code is compared with the code of the kind, not
/// the text.
fn fold_fix(fix: &mut Option<BodyFix>, code: &str) {
    if BODY_KINDS.iter().any(|kind| kind.code() == code) {
        let frame = code == RepairKind::Length.code() || code == RepairKind::Truncated.code();
        fix.get_or_insert_with(BodyFix::default).frame |= frame;
    }
}

/// The body warning lies within the bounds of the body `span`: the kind `generation` at the start
/// of the body (the header), the others after the start, not past the end (`endobj` — at the end).
/// So an adjacent dead body of the same number (`>>5 0 obj`, `endobj5 0 obj`) does not belong to
/// the live one.
fn in_body(span: &Range<usize>, warning: &Warning) -> bool {
    let Some(at) = warning.offset else {
        return false;
    };
    if warning.code == RepairKind::Generation.code() {
        at == span.start
    } else {
        span.start < at && at <= span.end
    }
}

/// Result of the search for the body at offset 0 for an entry (R3a).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ZeroFound {
    Found,
    /// Not found or the `duplicate` kind is needed: the number stays a defect.
    Missing,
}

/// Results of reading after open: each is counted once — per file (scan) or per number (body at
/// offset 0, indirect `/Length`), successful or with an error. So one target read from many places
/// is parsed once (principle 7).
#[derive(Debug, Default)]
struct Lazy {
    /// Lexical scan for the point repair of offset 0 (R3a).
    scanned: std::sync::OnceLock<Result<Bodies, Error>>,
    zeros: Mutex<BTreeMap<ObjId, Result<Zero, Miss>>>,
    /// Body repair of the live direct bodies by the open warnings (R5).
    fixes: std::sync::OnceLock<BTreeMap<u32, BodyFix>>,
    /// The integer of an indirect `/Length` by target; the error is without the place of the owner.
    lengths: Mutex<BTreeMap<ObjId, Result<usize, Error>>>,
    /// The repair warnings of bodies read by [`File::get`] (`pdf.repair_number`, brief S1-95, R2).
    read: Mutex<BTreeMap<ObjId, Vec<Warning>>>,
    /// `pdf.repair_adler32` of stream data decoded after open ([`File::decode`], `Store::decode`),
    /// one per object that owns the data (S1-133 P1, D3). A log of its own: a cache reread of a body
    /// inserts its `read` entry again.
    adler32: Mutex<BTreeMap<ObjId, Warning>>,
}

/// Body headers by scan and by number — the last body and whether the bodies of the number differ.
#[derive(Debug)]
struct Bodies {
    headers: Vec<scan::Header>,
    last: BTreeMap<u32, (usize, bool)>,
    /// Positions of `endstream` and `endobj`: the stream boundary of the body at offset 0 (R4).
    keywords: scan::Keywords,
}

impl Bodies {
    /// Linear: each body is compared only with the last body of its number, and the bodies do not
    /// overlap.
    fn new(bytes: &[u8], scanned: scan::Scan) -> Self {
        let (headers, keywords) = (scanned.headers, scanned.keywords);
        let mut last = BTreeMap::new();
        for (i, head) in headers.iter().enumerate() {
            last.insert(head.id.num, (i, false));
        }
        for (i, head) in headers.iter().enumerate() {
            if let Some((winner, differ)) = last.get_mut(&head.id.num)
                && !*differ
                && *winner != i
            {
                *differ = bytes.get(span(&headers, bytes.len(), i))
                    != bytes.get(span(&headers, bytes.len(), *winner));
            }
        }
        Self {
            headers,
            last,
            keywords,
        }
    }
}

/// The body of the `i`-th header: up to the end of `endobj` or up to the next header (the end of
/// the file).
fn span(headers: &[scan::Header], len: usize, i: usize) -> Range<usize> {
    let bound = headers.get(i + 1).map_or(len, |next| next.start);
    headers
        .get(i)
        .map_or(0..0, |head| head.start..head.end.unwrap_or(bound))
}

/// Exactly one token `source[from..to]` is an integer; otherwise `None` after at most two tokens:
/// the container is not parsed (principle 7). The second is the token count.
fn sole_integer(source: &[u8], from: usize, to: usize) -> (Option<i64>, usize) {
    let Some(source) = source.get(..to) else {
        return (None, 0);
    };
    let mut lexer = Lexer::new(source, from);
    let first = match lexer.next() {
        Ok(Some(token)) if token.is_integer(source) => token,
        _ => return (None, 1),
    };
    if !matches!(lexer.next(), Ok(None)) {
        return (None, 2);
    }
    (crate::lexer::integer(first.bytes(source)).ok(), 2)
}

/// An open PDF.
#[derive(Debug)]
pub struct File {
    /// The PDF bytes: with `%PDF-` at byte 0 if offsets count from `%` (T7), otherwise the whole
    /// input.
    bytes: Bytes,
    /// The input as given, with the bytes before `%PDF-`: `bytes` is its tail.
    input: Bytes,
    header: Version,
    index: Index,
    root: ObjId,
    limits: Limits,
    /// The set of repair kinds the file is opened with.
    repair: Repair,
    warnings: Vec<Warning>,
    structural_used: usize,
    /// Direct bodies in use.
    located: BTreeMap<u32, Located>,
    /// `/ObjStm` in use by number.
    containers: BTreeMap<u32, Arc<Container>>,
    /// The start of stream data → its object: the place of `decode` errors.
    owners: BTreeMap<usize, ObjId>,
    /// Offsets of bodies outside sections.
    orphan_offsets: BTreeMap<u32, usize>,
    /// The indirect `/Length` object → direct streams in use whose frame takes it.
    length_holders: BTreeMap<ObjId, Vec<ObjId>>,
    /// Unreadable bodies of the rebuild: the number is in the index, reading gives this error (R3).
    unreadable: BTreeMap<u32, Error>,
    /// Read results counted once per file or per number (principle 7).
    lazy: Lazy,
    cache: Mutex<Cache>,
    /// The count of [`File::get`] parses for work tests (brief S1-32, R4).
    #[cfg(any(test, feature = "testing"))]
    parses: Parses,
}

/// Parses of [`File::get`]: passes of the parse branch (successful and with a parse error) and the
/// sum of `Parsed::items` of the successful ones. A cache hit and early exits are not counted.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Default)]
struct Parses {
    count: std::sync::atomic::AtomicUsize,
    items: std::sync::atomic::AtomicUsize,
    /// Resolutions of an indirect `/Length` on reading and the tokens they read.
    lengths: std::sync::atomic::AtomicUsize,
    length_tokens: std::sync::atomic::AtomicUsize,
}

impl File {
    /// Open by the standard, without repair: `open_with(…, Repair::off())`.
    pub fn open(bytes: Bytes, limits: &Limits) -> Result<File, Error> {
        Self::open_with(bytes, limits, Repair::off())
    }

    /// Open with a set of repair kinds (S1-61, R1).
    pub fn open_with(bytes: Bytes, limits: &Limits, repair: Repair) -> Result<File, Error> {
        if bytes.len() > limits.file_bytes {
            return Err(limit("file size limit exceeded"));
        }
        let pct = signature(&bytes, limits.header_window)?;
        let attempt =
            |base: Base| Opener::new(bytes.clone(), limits, repair, base).and_then(Opener::run);
        let failure = if pct == 0 {
            match attempt(Base::Start) {
                Ok(file) => return Ok(file),
                Err(failure) => failure,
            }
        } else {
            // T7: first offsets from `%` (§7.5.2); if unreadable — a fallback base from byte 0
            // (case 2, `pdf.offset_base`).
            match attempt(Base::Percent(pct)) {
                Ok(file) => return Ok(file),
                Err(first) if first.error.kind() == ErrorKind::Malformed => {
                    match attempt(Base::Zero(pct)) {
                        Ok(file) => return Ok(file),
                        Err(_) => first,
                    }
                }
                Err(first) => first,
            }
        };
        // R3, T7: the chain is unreadable from `%` and from byte 0 — with the kind `xref` a rebuild
        // by scanning, without it the former error.
        match failure.cause {
            Some(cause) if repair.contains(RepairKind::Xref) => {
                rebuild::rebuild(bytes, limits, repair, pct, cause)
            }
            _ => Err(failure.error),
        }
    }

    /// The set of repair kinds the file is opened with.
    pub fn repair(&self) -> Repair {
        self.repair
    }

    /// Whether the open warnings include a repair (`pdf.repair_*`). Point repairs while reading
    /// (`xref_zero`) are in `Parsed::warnings` and are not included here.
    pub fn repaired(&self) -> bool {
        self.warnings
            .iter()
            .any(|warning| is_repair_code(warning.code))
    }

    /// The bytes a PDF is read from: xref offsets count from their start.
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }

    /// The input as given: `bytes()` is its tail without the bytes before `%PDF-`, if offsets are
    /// read from `%` (§7.5.2; S1-61, T7), otherwise the same.
    pub fn input(&self) -> &Bytes {
        &self.input
    }

    pub fn header(&self) -> Version {
        self.header
    }

    /// The limits the file is opened with.
    pub(crate) fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    /// Whether the number has an in-use entry above `/Size` ([`Index::above_size`]): the object is
    /// missing by ISO 32000-2 Table 15 and is not read, where Ghostscript reads it.
    pub fn above_size(&self, number: u32) -> bool {
        self.index.above_size(number)
    }

    /// The trailer of the newest section; for a hybrid, the trailer of the table.
    pub fn trailer(&self) -> &Dict {
        static EMPTY: std::sync::OnceLock<Dict> = std::sync::OnceLock::new();
        self.index
            .revisions
            .first()
            .map(|revision| &revision.trailer)
            .unwrap_or_else(|| EMPTY.get_or_init(Dict::default))
    }

    pub fn root(&self) -> ObjId {
        self.root
    }

    /// Warnings of opening.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Repair warnings `pdf.repair_*` (S1-61 P4): first those of opening, then those of bodies with
    /// offset 0 (R3a) read by this time, by ascending number, then the other repair warnings of
    /// bodies read by this time (`pdf.repair_number`, brief S1-95, R2), by ascending number, then
    /// `pdf.repair_adler32` of the stream data decoded by this time, one per object, by ascending
    /// number.
    pub fn repair_warnings(&self) -> Vec<Warning> {
        let repair = |warning: &&Warning| is_repair_code(warning.code);
        let mut warnings: Vec<Warning> = self.warnings.iter().filter(repair).cloned().collect();
        let zeros = self
            .lazy
            .zeros
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for zero in zeros.values().filter_map(|zero| zero.as_ref().ok()) {
            warnings.extend(zero.warnings.iter().filter(repair).cloned());
        }
        drop(zeros);
        let read = self
            .lazy
            .read
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        warnings.extend(read.values().flatten().cloned());
        drop(read);
        let adler32 = self
            .lazy
            .adler32
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        warnings.extend(adler32.values().cloned());
        warnings
    }

    /// Record `pdf.repair_adler32` of a decode of data that `object` owns, once per object.
    pub(crate) fn record_adler32(&self, object: Option<ObjId>, warnings: &[Warning]) {
        let code = RepairKind::Adler32.code();
        let (Some(object), Some(warning)) =
            (object, warnings.iter().find(|warning| warning.code == code))
        else {
            return;
        };
        self.lazy
            .adler32
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(object)
            .or_insert_with(|| warning.clone());
    }

    /// How much was taken from the structural decompression budget.
    pub fn structural_used(&self) -> usize {
        self.structural_used
    }

    /// The value of an in-use entry with this generation; `None` — the object is absent (§7.3.10).
    /// The value is parsed within the limit `Limits::value_items`.
    pub fn get(&self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        if let Some(result) = self.cached(id) {
            return result.map(Some);
        }
        self.readable(id)?;
        let mut items_left = self.limits.value_items;
        let result = match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == id.r#gen => {
                let located = self
                    .located
                    .get(&id.num)
                    .ok_or_else(|| malformed("no verified object body").at(Some(id), 0))?;
                indirect::parse_counted(
                    &self.bytes,
                    &located.head,
                    located.data.clone(),
                    &self.limits,
                    &mut items_left,
                    self.repair.contains(RepairKind::Number),
                )
            }
            Some(Entry::Direct { .. }) if self.other_gen(id) => {
                let located = self
                    .located
                    .get(&id.num)
                    .ok_or_else(|| malformed("no verified object body").at(Some(id), 0))?;
                indirect::parse_counted(
                    &self.bytes,
                    &located.head,
                    located.data.clone(),
                    &self.limits,
                    &mut items_left,
                    self.repair.contains(RepairKind::Number),
                )
            }
            Some(Entry::Packed { stream, index }) if id.r#gen == 0 => {
                let container = self.containers.get(stream).ok_or_else(|| {
                    malformed("no /ObjStm for the compressed object").at(Some(id), 0)
                })?;
                if container.gone(*index) {
                    return Ok(None);
                }
                container.parse(
                    id,
                    *index,
                    &self.limits,
                    &mut items_left,
                    self.repair.contains(RepairKind::Number),
                )
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                self.zero(id).map_err(Miss::error).and_then(|zero| {
                    let mut parsed = indirect::parse_counted(
                        &self.bytes,
                        &zero.located.head,
                        zero.located.data,
                        &self.limits,
                        &mut items_left,
                        self.repair.contains(RepairKind::Number),
                    )?;
                    parsed.warnings.extend(zero.warnings);
                    Ok(parsed)
                })
            }
            Some(Entry::ZeroOffset { .. }) => {
                return Err(malformed("xref entry with offset 0").at(Some(id), 0));
            }
            Some(Entry::Direct { .. } | Entry::Packed { .. }) => return Ok(None),
            _ => match self.orphan_offsets.get(&id.num) {
                Some(offset) => {
                    return Err(
                        malformed("object body outside the xref tables").at(Some(id), *offset)
                    );
                }
                None => return Ok(None),
            },
        };
        // An error and a value without items weigh 1.
        let weight = match &result {
            Ok(_) => (self.limits.value_items - items_left).max(1),
            Err(_) => 1,
        };
        #[cfg(any(test, feature = "testing"))]
        {
            use std::sync::atomic::Ordering::Relaxed;
            self.parses.count.fetch_add(1, Relaxed);
            if result.is_ok() {
                self.parses.items.fetch_add(weight, Relaxed);
            }
        }
        let result = result.map(|mut parsed| {
            parsed.items = weight;
            Arc::new(parsed)
        });
        if let Ok(parsed) = &result {
            let number = RepairKind::Number.code();
            let repairs: Vec<Warning> = parsed
                .warnings
                .iter()
                .filter(|warning| warning.code == number)
                .cloned()
                .collect();
            if !repairs.is_empty() {
                self.lazy
                    .read
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(id, repairs);
            }
        }
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(id, result.clone(), weight, self.limits.cache_items);
        }
        result.map(Some)
    }

    /// The reference the compressed object `id` holds when its value is a single reference: the
    /// object [`File::get`] refuses with the error [`Error::is_single_reference`] names. `None`
    /// for any other object.
    pub(crate) fn single_reference(&self, id: ObjId) -> Option<ObjId> {
        let Some(Entry::Packed { stream, index }) = self.index.entries.get(&id.num) else {
            return None;
        };
        if id.r#gen != 0 {
            return None;
        }
        let container = self.containers.get(stream)?;
        if container.gone(*index) {
            return None;
        }
        container.single_reference(id, *index, &self.limits)
    }

    /// A point repair of offset 0 (R3a, kind `xref_zero`): the body of the number by lexical scan
    /// (once per file), the last one; if the bodies differ, kind `duplicate` is needed. The body,
    /// its end and the warning `pdf.repair_xref_zero`; the result is once per number.
    fn zero(&self, id: ObjId) -> Result<Zero, Miss> {
        let known = |zeros: &BTreeMap<ObjId, Result<Zero, Miss>>| zeros.get(&id).cloned();
        let lock = || {
            self.lazy
                .zeros
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        };
        if let Some(result) = known(&lock()) {
            return result;
        }
        let result = self.zero_uncached(id);
        lock().entry(id).or_insert_with(|| result.clone());
        result
    }

    fn zero_uncached(&self, id: ObjId) -> Result<Zero, Miss> {
        let (parsed, limit) = self.zero_head(id)?;
        let start = parsed.start;
        let mut warnings = parsed.warnings.clone();
        let (data, end) = match parsed.kind {
            HeadKind::Plain { end } => (None, end),
            HeadKind::Stream {
                keyword, length, ..
            } => {
                let length = match length {
                    Length::Direct(length) => Ok(length),
                    Length::Ref(target) => self.length_integer(target, id, start),
                    Length::Missing => Err(indirect::missing_length(&parsed)),
                };
                let keywords = self
                    .lazy
                    .scanned
                    .get()
                    .and_then(|bodies| bodies.as_ref().ok())
                    .map(|bodies| &bodies.keywords);
                let frame = indirect::frame_fixed(
                    &self.bytes,
                    &parsed,
                    keyword,
                    length,
                    limit,
                    false,
                    Fix::of(self.repair),
                    &mut |word, at| Ok(keywords.and_then(|keywords| keywords.from(word, at))),
                )
                .map_err(Miss::Failed)?;
                warnings.extend(frame.warnings);
                (Some(frame.data), frame.end)
            }
        };
        let mut fix = None;
        for warning in &warnings {
            fold_fix(&mut fix, warning.code);
        }
        warnings.push(
            Warning::new(
                RepairKind::XrefZero.code(),
                "xref entry with offset 0: object body found by scanning",
            )
            .at(Some(id), start),
        );
        Ok(Zero {
            located: Located { head: parsed, data },
            end,
            warnings,
            fix,
        })
    }

    /// The result of searching the body for an entry with offset 0 (R3a): found; not found or kind
    /// `duplicate` needed; any other error goes outside. Without kind `xref_zero` — not found.
    pub(crate) fn zero_found(&self, id: ObjId) -> Result<ZeroFound, Error> {
        if !self.repair.contains(RepairKind::XrefZero) {
            return Ok(ZeroFound::Missing);
        }
        match self.zero(id) {
            Ok(_) => Ok(ZeroFound::Found),
            Err(Miss::Absent(_) | Miss::Duplicate(_)) => Ok(ZeroFound::Missing),
            Err(Miss::Failed(error)) => Err(error),
        }
    }

    /// A repair of the body of a number (R5): for an in-use direct body — by the warnings of
    /// opening, for a body with offset 0 — by the reading of the R3a body. `None` — a body without
    /// body repair.
    pub(crate) fn body_fix(&self, id: ObjId) -> Result<Option<BodyFix>, Error> {
        match self.index.entries.get(&id.num) {
            Some(Entry::Direct { .. }) => Ok(self
                .lazy
                .fixes
                .get_or_init(|| {
                    let mut fixes: BTreeMap<u32, Option<BodyFix>> = BTreeMap::new();
                    for warning in &self.warnings {
                        let Some(object) = warning.object else {
                            continue;
                        };
                        // Only the warnings of a live body: a dead body of the same number (an
                        // earlier revision, an early duplicate of the rebuild) sets no flag.
                        if let Some(Entry::Direct { span, .. }) =
                            self.index.entries.get(&object.num)
                            && in_body(span, warning)
                        {
                            fold_fix(fixes.entry(object.num).or_default(), warning.code);
                        }
                    }
                    fixes
                        .into_iter()
                        .filter_map(|(num, fix)| fix.map(|fix| (num, fix)))
                        .collect()
                })
                .get(&id.num)
                .copied()),
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                self.zero(id).map(|zero| zero.fix).map_err(Miss::error)
            }
            _ => Ok(None),
        }
    }

    /// The generations of the entry and of the header of an in-use direct body, if they differ and
    /// the body is read by both (T2, kind `generation`).
    pub(crate) fn generations(&self, num: u32) -> Option<(u16, u16)> {
        if !self.repair.contains(RepairKind::Generation) {
            return None;
        }
        let Some(Entry::Direct { r#gen, .. }) = self.index.entries.get(&num) else {
            return None;
        };
        let header = self.located.get(&num)?.head.id.r#gen;
        (header != *r#gen).then_some((*r#gen, header))
    }

    /// The header of the body of a number with offset 0 by scan and the body boundary — without
    /// stream framing and without resolving references: resolving `/Length` does not recurse
    /// (principle 7).
    fn zero_head(&self, id: ObjId) -> Result<(Head, usize), Miss> {
        let bodies = self.lazy.scanned.get_or_init(|| {
            // The scan is from `%PDF-` (R3): with a base from byte 0 the bytes before it are not
            // read.
            let from = if self.bytes.len() == self.input.len() {
                signature(&self.bytes, self.limits.header_window).unwrap_or(0)
            } else {
                0
            };
            scan::scan(&self.bytes, from, &self.limits)
                .map(|scanned| Bodies::new(&self.bytes, scanned))
        });
        let bodies = bodies
            .as_ref()
            .map_err(|error| Miss::Failed(error.clone().at(Some(id), 0)))?;
        let not_found = || {
            Miss::Absent(
                malformed("xref entry with offset 0; object body not found by scanning")
                    .at(Some(id), 0),
            )
        };
        let &(last, differ) = bodies.last.get(&id.num).ok_or_else(not_found)?;
        let head = bodies.headers.get(last).ok_or_else(not_found)?;
        if head.id.r#gen != id.r#gen {
            return Err(not_found());
        }
        if differ && !self.repair.contains(RepairKind::Duplicate) {
            return Err(Miss::Duplicate(
                malformed(format!(
                    "xref entry with offset 0: the object number has different bodies, kind {} is needed",
                    RepairKind::Duplicate.name()
                ))
                .at(Some(id), head.start),
            ));
        }
        let limit = bodies
            .headers
            .get(last + 1)
            .map_or(self.bytes.len(), |next| next.start);
        let fix = Fix::of(self.repair);
        let parsed = indirect::scan_with(&self.bytes, head.start, limit, Some(id), false, fix)
            .map_err(Miss::Failed)?;
        Ok((parsed, limit))
    }

    /// The indirect `/Length` of the stream `owner` when reading: an integer of a direct body, of a
    /// compressed object or of a body with offset 0 by scan. One parse per target, the result is
    /// cached (principle 7).
    fn length_integer(&self, target: ObjId, owner: ObjId, at: usize) -> Result<usize, Error> {
        let lock = || {
            self.lazy
                .lengths
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        };
        let known = lock().get(&target).cloned();
        let result = known.unwrap_or_else(|| {
            let result = self.resolve_length(target);
            lock().entry(target).or_insert_with(|| result.clone());
            result
        });
        result.map_err(|error| error.at(Some(owner), at))
    }

    /// The integer target of `/Length`: the value is exactly one integer. If the first token is not
    /// an integer — an error at once, without parsing the container. If the target is a stream — an
    /// error: the `/Length` of the target is not resolved (depth 1, without `get`). An error
    /// without a place gets the place of the owner.
    fn resolve_length(&self, target: ObjId) -> Result<usize, Error> {
        let unresolved = || malformed("indirect /Length did not resolve to an integer");
        let to_stream = || malformed("indirect /Length points to a stream");
        let plain = |head: &Head| match head.kind {
            HeadKind::Plain { .. } => Ok((&self.bytes[..], head.value.start, head.value.end)),
            HeadKind::Stream { .. } => Err(to_stream()),
        };
        let zero;
        let (source, from, to) = match self.index.entries.get(&target.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == target.r#gen => {
                plain(&self.located.get(&target.num).ok_or_else(unresolved)?.head)?
            }
            Some(Entry::Packed { stream, index }) if target.r#gen == 0 => {
                let container = self
                    .containers
                    .get(stream)
                    .filter(|container| !container.gone(*index))
                    .ok_or_else(unresolved)?;
                let member = container.member(target.num, *index)?;
                (member, 0, member.len())
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == target.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                zero = self.zero_head(target).map_err(Miss::error)?.0;
                plain(&zero)?
            }
            _ => return Err(unresolved()),
        };
        let (value, tokens) = sole_integer(source, from, to);
        #[cfg(any(test, feature = "testing"))]
        {
            use std::sync::atomic::Ordering::Relaxed;
            self.parses.lengths.fetch_add(1, Relaxed);
            self.parses.length_tokens.fetch_add(tokens, Relaxed);
        }
        #[cfg(not(any(test, feature = "testing")))]
        let _ = tokens;
        value
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(unresolved)
    }

    /// T2, kind `generation`: the generation of the reference does not match the entry but matches
    /// the body header (`gen_entry1_body0`) — the body. It matches the entry while the header
    /// differs (`gen_mismatch`) — the body by the entry (the first branch of the caller); it
    /// matches nothing — the object is absent (§7.3.10).
    fn other_gen(&self, id: ObjId) -> bool {
        self.repair.contains(RepairKind::Generation)
            && self
                .located
                .get(&id.num)
                .is_some_and(|located| located.head.id.r#gen == id.r#gen)
            && matches!(
                self.index.entries.get(&id.num),
                Some(Entry::Direct { r#gen, .. }) if *r#gen != id.r#gen
            )
    }

    /// An unreadable body of the rebuild (R3, 'Index', item 2) is an error of reading the number.
    fn readable(&self, id: ObjId) -> Result<(), Error> {
        match (
            self.unreadable.get(&id.num),
            self.index.entries.get(&id.num),
        ) {
            (Some(error), Some(Entry::Direct { r#gen, span })) if *r#gen == id.r#gen => {
                Err(error.clone().at(Some(id), span.start))
            }
            _ => Ok(()),
        }
    }

    /// A compressed object of an `/ObjStm` with an unknown filter, or one lost where the
    /// FlateDecode data of its `/ObjStm` breaks, read with the kind `objstm`: not in use in the
    /// input (brief S1-95, R6, R9; brief S1-107, D3.4).
    pub(crate) fn dropped_member(&self, number: u32) -> bool {
        match self.index.entries.get(&number) {
            Some(Entry::Packed { stream, index }) => self
                .containers
                .get(stream)
                .is_some_and(|container| container.gone(*index)),
            _ => false,
        }
    }

    /// The index was rebuilt and holds an `/ObjStm` dropped for an unknown filter or for broken
    /// Flate data whose pairs do not read (brief S1-107, D3.3): its object list is not read, so its members have no index entry and a number without one may be a member
    /// (brief S1-95, R9).
    pub(crate) fn rebuilt_with_dropped(&self) -> bool {
        self.containers.values().any(|container| container.dropped)
            && self
                .index
                .revisions
                .iter()
                .any(|revision| revision.kind == SectionKind::Rebuilt)
    }

    /// Unreadable bodies of the rebuild by ascending number.
    pub fn unreadable(&self) -> impl Iterator<Item = ObjId> + '_ {
        self.unreadable
            .keys()
            .filter_map(|&num| match self.index.entries.get(&num) {
                Some(Entry::Direct { r#gen, .. }) => Some(ObjId::new(num, *r#gen)),
                _ => None,
            })
    }

    fn cached(&self, id: ObjId) -> Option<Result<Arc<Parsed>, Error>> {
        self.cache.lock().map_or_else(
            |poisoned| poisoned.into_inner().get(id),
            |cache| cache.get(id),
        )
    }

    /// How many items the `get` cache holds.
    #[cfg(any(test, feature = "testing"))]
    pub fn cached_items(&self) -> usize {
        self.cache
            .lock()
            .map_or_else(|poisoned| poisoned.into_inner().items, |cache| cache.items)
    }

    /// How many times [`File::get`] parsed an object: every parse pass over a direct or compressed
    /// body, successful or with a parse error. A cache hit, an absent object and other early exits
    /// are not counted (brief S1-32, R4).
    #[cfg(any(test, feature = "testing"))]
    pub fn parse_count(&self) -> usize {
        self.parses.count.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Resolutions of an indirect `/Length` while reading (without the cache) and the tokens they
    /// read.
    #[cfg(any(test, feature = "testing"))]
    pub fn length_resolutions(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            self.parses.lengths.load(Relaxed),
            self.parses.length_tokens.load(Relaxed),
        )
    }

    /// The sum of `Parsed::items` of successful parses of [`File::get`] (brief S1-32, R4).
    #[cfg(any(test, feature = "testing"))]
    pub fn parsed_items(&self) -> usize {
        self.parses.items.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The source bytes: for a direct object from the first digit of N to the end of `endobj`, for
    /// a compressed one the bytes of the compressed object.
    pub fn raw(&self, id: ObjId) -> Result<Option<Cow<'_, [u8]>>, Error> {
        self.readable(id)?;
        match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, span }) if *r#gen == id.r#gen || self.other_gen(id) => {
                Ok(self.bytes.get(span.clone()).map(Cow::Borrowed))
            }
            Some(Entry::Packed { stream, index }) if id.r#gen == 0 => {
                let container = self.containers.get(stream).ok_or_else(|| {
                    malformed("no /ObjStm for the compressed object").at(Some(id), 0)
                })?;
                if container.gone(*index) {
                    return Ok(None);
                }
                container
                    .member(id.num, *index)
                    .map(|bytes| Some(Cow::Borrowed(bytes)))
                    .map_err(|error| error.at(Some(id), container.offset))
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                let zero = self.zero(id).map_err(Miss::error)?;
                Ok(self
                    .bytes
                    .get(zero.located.head.start..zero.end)
                    .map(Cow::Borrowed))
            }
            Some(Entry::ZeroOffset { .. }) => {
                Err(malformed("xref entry with offset 0").at(Some(id), 0))
            }
            Some(Entry::Direct { .. } | Entry::Packed { .. }) => Ok(None),
            _ => match self.orphan_offsets.get(&id.num) {
                Some(offset) => {
                    Err(malformed("object body outside the xref tables").at(Some(id), *offset))
                }
                None => Ok(None),
            },
        }
    }

    /// The bytes of the value without `N G obj` and `endobj` (brief S1-25, contract): for a direct
    /// object — the tokens of the value without outer white-space (for a stream, the dictionary),
    /// for a compressed one — the bytes of the compressed object, as [`File::raw`]. For a number
    /// with offset 0 and kind `xref_zero` — by the body found by scan (R3a), as for a direct one.
    pub fn raw_value(&self, id: ObjId) -> Result<Option<Cow<'_, [u8]>>, Error> {
        let trimmed = |head: &Head| {
            let value = self.bytes.get(head.value.clone()).unwrap_or_default();
            let lead = value.iter().take_while(|byte| whitespace(**byte)).count();
            let trail = value
                .iter()
                .rev()
                .take_while(|byte| whitespace(**byte))
                .count();
            Some(Cow::Borrowed(
                value
                    .get(lead..value.len().saturating_sub(trail).max(lead))
                    .unwrap_or_default(),
            ))
        };
        match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == id.r#gen || self.other_gen(id) => {
                let located = self
                    .located
                    .get(&id.num)
                    .ok_or_else(|| malformed("no verified object body").at(Some(id), 0))?;
                Ok(trimmed(&located.head))
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                let zero = self.zero(id).map_err(Miss::error)?;
                Ok(trimmed(&zero.located.head))
            }
            _ => self.raw(id),
        }
    }

    /// The indirect `/Length` of the in-use direct stream `id` or of a stream with offset 0 whose
    /// body was found by scan (R3a).
    pub fn length_ref(&self, id: ObjId) -> Option<ObjId> {
        let zero;
        let head = match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == id.r#gen => {
                &self.located.get(&id.num)?.head
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                zero = self.zero(id).ok()?;
                &zero.located.head
            }
            _ => return None,
        };
        match head.kind {
            HeadKind::Stream {
                length: Length::Ref(target),
                ..
            } => Some(target),
            _ => None,
        }
    }

    /// In-use direct streams whose indirect `/Length` is `target`, by ascending number (the frame
    /// map built on opening).
    pub fn length_holders(&self, target: ObjId) -> &[ObjId] {
        self.length_holders
            .get(&target)
            .map_or(&[][..], Vec::as_slice)
    }

    /// The slice is bytes of this file (the same buffer).
    pub(crate) fn owns(&self, data: &crate::bytes::Slice) -> bool {
        let buffer: &[u8] = data.bytes();
        let own: &[u8] = &self.bytes;
        std::ptr::eq(buffer.as_ptr(), own.as_ptr()) && buffer.len() == own.len()
    }

    /// The object whose data is `data`: only for a slice of bytes of this file.
    pub(crate) fn owner(&self, data: &crate::bytes::Slice) -> Option<ObjId> {
        if !self.owns(data) {
            return None;
        }
        self.owners.get(&data.range().start).copied()
    }

    /// Decompress a stream. `/Filter` and `/DecodeParms` are parsed with references; a chain ending
    /// in an image filter is decompressed up to it. The work counter is held by the caller. Data of
    /// this file is read with its repair kind `adler32`, and the warning of that kind is also kept
    /// for [`File::repair_warnings`].
    pub fn decode(
        &self,
        stream: &Stream,
        budget: usize,
        work: &mut Work,
        append: impl FnMut(&[u8]),
    ) -> Result<Decoded, Error> {
        let object = self.owners.get(&stream.data.range().start).copied();
        let adler32 = self.owns(&stream.data) && self.repair.contains(RepairKind::Adler32);
        let decoded = decode_with(
            stream,
            object,
            budget,
            work,
            append,
            &|id| self.get(id),
            adler32,
        )?;
        self.record_adler32(object, &decoded.warnings);
        Ok(decoded)
    }
}

/// Reading an object to dereference `/Filter` and `/DecodeParms`.
pub(crate) type Getter<'a> = dyn Fn(ObjId) -> Result<Option<Arc<Parsed>>, Error> + 'a;

/// Decoding a stream (shared by [`File::decode`] and `Store::decode`): `get` dereferences the
/// references, the place of errors is `object` and the start of the data. `adler32`: the repair
/// kind of that name in the set of the file the data belongs to (off for data of no source file).
pub(crate) fn decode_with(
    stream: &Stream,
    object: Option<ObjId>,
    budget: usize,
    work: &mut Work,
    append: impl FnMut(&[u8]),
    get: &Getter<'_>,
    adler32: bool,
) -> Result<Decoded, Error> {
    let at = stream.data.range().start;
    let place = |error: Error| error.at(object, at);
    let dict = &stream.dict;
    if [&b"F"[..], b"FFilter", b"FDecodeParms"]
        .into_iter()
        .any(|key| dict.contains_key(key))
    {
        return Err(place(unsupported("external stream")));
    }
    let chain = codec(dict, get).map_err(place)?;
    let mut warnings: Vec<Warning> = filter::decode_predicted_with(
        &stream.data,
        &chain.filters,
        &chain.params,
        chain.predictor,
        budget,
        work,
        append,
        adler32,
    )
    .map_err(place)?
    .into_iter()
    .map(|warning| warning.at(object, at))
    .collect();
    if chain.real_predictor {
        warnings.push(
            Warning::new("pdf.predictor_real", "/Predictor in fractional notation").at(object, at),
        );
    }
    Ok(Decoded {
        warnings,
        image: chain.image,
    })
}

/// A value with a reference resolved through `get`; a missing one is null.
fn resolve_with(value: &Object, get: &Getter<'_>) -> Result<Object, Error> {
    let Object::Ref(id) = value else {
        return Ok(value.clone());
    };
    match get(*id)? {
        None => Ok(Object::Null),
        Some(parsed) => match &parsed.body {
            Body::Object(object) => Ok(object.clone()),
            Body::Stream(_) => Err(malformed("a value expected, not a stream")),
        },
    }
}

fn codec(dict: &Dict, get: &Getter<'_>) -> Result<Chain, Error> {
    let resolve = |value: &Object| resolve_with(value, get);
    chain_of(
        dict.get(b"Filter").map(resolve).transpose()?,
        dict.get(b"DecodeParms").map(resolve).transpose()?,
        get,
    )
}

/// The chain by the values of `/Filter` and `/DecodeParms`, themselves resolved: the mapping of
/// names to links for every stream, the structural ones included (brief S1-107, D1).
fn chain_of(
    filter: Option<Object>,
    parms: Option<Object>,
    get: &Getter<'_>,
) -> Result<Chain, Error> {
    let resolve = |value: &Object| resolve_with(value, get);
    let names = match filter {
        None | Some(Object::Null) => Vec::new(),
        Some(Object::Name(name)) => vec![name],
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match resolve(item)? {
                Object::Name(name) => Ok(name),
                _ => Err(malformed("invalid name in /Filter")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(malformed("unreadable /Filter of the stream")),
    };
    if names.iter().any(|name| name.as_bytes() == b"Crypt") {
        return Err(unsupported("encrypted /Crypt stream"));
    }
    let dicts = match parms {
        None | Some(Object::Null) => vec![None; names.len()],
        Some(Object::Dict(params)) => vec![Some(params)],
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match resolve(item)? {
                Object::Null => Ok(None),
                Object::Dict(params) => Ok(Some(params)),
                _ => Err(malformed("unreadable /DecodeParms element")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(malformed("unreadable /DecodeParms of the stream")),
    };
    if dicts.len() != names.len() {
        return Err(malformed("/DecodeParms length differs from /Filter length"));
    }
    let mut filters = Vec::new();
    let mut params = Vec::new();
    let mut image = None;
    let mut predictors = Vec::new();
    let mut real = false;
    for (name, parms) in names.into_iter().zip(dicts) {
        if image.is_some() {
            return Err(unsupported(
                "image filter is not the last filter in the chain",
            ));
        }
        if image_codec(name.as_bytes()) {
            image = Some(ImageFilter {
                name,
                params: parms,
            });
            continue;
        }
        let filter = Filter::from_name(name.as_bytes()).ok_or_else(|| {
            unsupported(format!("filter /{} in the stream", quote(name.as_bytes())))
        })?;
        let (link, predictor, is_real) = decode_params(filter, parms.as_ref(), get)?;
        params.push(link);
        predictors.push(predictor);
        real |= is_real;
        filters.push(filter);
    }
    // The predictor is only on the last link before the codec or the end (R4 of S1-17).
    let last = predictors.pop().flatten();
    if predictors.iter().any(Option::is_some) {
        return Err(unsupported(
            "predictor is not on the last filter in the filter chain",
        ));
    }
    Ok(Chain {
        filters,
        params,
        predictor: last,
        real_predictor: real,
        image,
    })
}

/// Parameters of a link: for LZW `/EarlyChange 0|1`; for Flate and LZW the predictor (`/Predictor`,
/// `/Colors`, `/BitsPerComponent`, `/Columns`; defaults 1, 1, 8, 1). Invalid predictor parameters
/// are an error at creation (brief S1-17, R4); `/Colors`, `/BitsPerComponent` and `/Columns` are
/// read only when `/Predictor` ≠ 1: without a predictor gs does not look at them (diff review of
/// part 1 of S1-17, item 5). The result is the parameters, the predictor and the flag of a
/// `/Predictor` in fractional form (`15.0`: gs accepts it with a message — the warning
/// `pdf.predictor_real`, measurement S1-17, M9).
fn decode_params(
    filter: Filter,
    dict: Option<&Dict>,
    get: &Getter<'_>,
) -> Result<(Params, Option<Predictor>, bool), Error> {
    let mut params = Params::default();
    let Some(dict) = dict else {
        return Ok((params, None, false));
    };
    let predictive = matches!(filter, Filter::Flate | Filter::Lzw);
    let mut predictor = 1i64;
    let (mut colors, mut bits, mut columns) = (None, None, None);
    let mut real = false;
    for (key, value) in dict.iter() {
        match key.as_bytes() {
            b"Predictor" if predictive => {
                let (number, is_real) = integer(value, "invalid /Predictor", get)?;
                predictor = number;
                real = is_real && number != 1;
            }
            b"Colors" if predictive => colors = Some(value),
            b"BitsPerComponent" if predictive => bits = Some(value),
            b"Columns" if predictive => columns = Some(value),
            b"EarlyChange" if filter == Filter::Lzw => {
                params.early_change = match resolve_with(value, get)? {
                    Object::Int(0) => false,
                    Object::Int(1) => true,
                    Object::Real(real) if real.value() == 0.0 => false,
                    Object::Real(real) if real.value() == 1.0 => true,
                    _ => return Err(malformed("/EarlyChange is neither 0 nor 1")),
                }
            }
            other => {
                return Err(unsupported(format!(
                    "key /{} in /DecodeParms",
                    quote(other)
                )));
            }
        }
    }
    if !predictive || predictor == 1 {
        return Ok((params, None, real));
    }
    let read = |value: Option<&Object>, default: i64, what: &'static str| {
        value.map_or(Ok(default), |value| Ok(integer(value, what, get)?.0))
    };
    let colors = read(colors, 1, "invalid /Colors")?;
    let bits = read(bits, 8, "invalid /BitsPerComponent")?;
    let columns = read(columns, 1, "invalid /Columns")?;
    Ok((
        params,
        Some(Predictor::new(predictor, colors, bits, columns)?),
        real,
    ))
}

/// An integer parameter value; a fractional spelling of an integer is (number, yes).
fn integer(value: &Object, what: &'static str, get: &Getter<'_>) -> Result<(i64, bool), Error> {
    match resolve_with(value, get)? {
        Object::Int(number) => Ok((number, false)),
        Object::Real(real)
            if real.value().fract() == 0.0
                && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&real.value()) =>
        {
            Ok((real.value() as i64, true))
        }
        _ => Err(malformed(what)),
    }
}

/// How a structural stream (an xref stream, an `/ObjStm`) is decoded (brief S1-107, D1).
enum Route {
    /// The present path: the bytes as they are or one FlateDecode with no predictor (on an xref
    /// stream also with PNG rows of the `/W` width, undone by the reader of the entries).
    Present { flate: bool },
    /// Every other shape of the general filters: the general decoder.
    General(Chain),
}

/// The route by the values of `/Filter` and `/DecodeParms`, themselves direct. `kind` names the
/// stream in the texts; `row` is the row width of an xref stream by `/W`. A filter name other than
/// the five general ones of ISO 32000-2 Table 6 (an image filter, `/Crypt`, an abbreviation, an
/// unknown name) and a reference nested in either value are `pdf.unsupported` naming themselves.
fn structural_route(
    filter: Option<&Object>,
    parms: Option<&Object>,
    kind: &'static str,
    row: Option<usize>,
) -> Result<Route, Error> {
    if let Some((flate, _)) = xref::present(filter, parms, row) {
        return Ok(Route::Present { flate });
    }
    for name in filter_names(filter) {
        if !matches!(
            name,
            b"FlateDecode"
                | b"LZWDecode"
                | b"ASCIIHexDecode"
                | b"ASCII85Decode"
                | b"RunLengthDecode"
        ) {
            return Err(unsupported(format!(
                "filter /{} on the {kind}",
                quote(name)
            )));
        }
    }
    let nested = |id: ObjId| {
        Err(unsupported(format!(
            "reference {} {} R inside /Filter or /DecodeParms of the {kind}",
            id.num, id.r#gen
        )))
    };
    chain_of(filter.cloned(), parms.cloned(), &nested).map(Route::General)
}

/// The direct names of a `/Filter` value: the name itself or the names of the array.
fn filter_names(filter: Option<&Object>) -> impl Iterator<Item = &[u8]> {
    let items = match filter {
        Some(Object::Array(items)) => items.as_slice(),
        Some(other) => std::slice::from_ref(other),
        None => &[],
    };
    items.iter().filter_map(|item| match item {
        Object::Name(name) => Some(name.as_bytes()),
        _ => None,
    })
}

/// Image codecs and their abbreviations (§7.4, Table 6; §8.9.7, Table 94).
fn image_codec(name: &[u8]) -> bool {
    matches!(
        name,
        b"DCTDecode" | b"DCT" | b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode" | b"CCF"
    )
}

/// A classic table or an xref stream and their place in the file.
struct Part {
    start: usize,
    end: usize,
    entries: BTreeMap<u32, Raw>,
}

/// A section of the chain. A hybrid one is a table with an `/XRefStm` stream.
struct Section {
    dict: Dict,
    table: Option<Part>,
    stream: Option<(ObjId, Part)>,
    subsections: Vec<(u32, u32)>,
}

impl Section {
    fn parts(&self) -> impl Iterator<Item = &Part> {
        self.table
            .iter()
            .chain(self.stream.iter().map(|(_, part)| part))
    }

    fn start(&self) -> usize {
        self.parts().map(|part| part.start).next().unwrap_or(0)
    }

    fn kind(&self) -> SectionKind {
        match (&self.table, &self.stream) {
            (Some(_), Some((id, part))) => SectionKind::Hybrid {
                stream: *id,
                offset: part.start,
            },
            (None, Some((id, _))) => SectionKind::Stream(*id),
            _ => SectionKind::Table,
        }
    }
}

/// An entry after parsing a section. A service one closes the number like `f` but defines no body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Free(u16),
    Zero(u16),
    Service(u16),
    Live(Raw),
}

/// Entries of a number by sections, from the newest.
type History = BTreeMap<u32, Vec<(usize, Kind)>>;

/// A body indexed by a non-service entry of the chain.
struct Found {
    head: Head,
    offset: usize,
    /// The newest section where an entry indexes the body.
    section: usize,
    live: bool,
    /// The end of the object and the stream data.
    end: Option<usize>,
    data: Option<Range<usize>>,
    /// Bytes up to the next boundary.
    limit: usize,
}

/// The base of the file offsets for a file with bytes before `%PDF-` (T7).
#[derive(Clone, Copy, Debug)]
enum Base {
    /// `%PDF-` at byte 0.
    Start,
    /// The bytes are read from `%` (`pct` bytes before it): offsets are from `%` (§7.5.2).
    Percent(usize),
    /// The whole file, offsets from byte 0; `%PDF-` at `pct`.
    Zero(usize),
}

/// The xref rebuild reason is a closed list (brief S1-61, R3, 'When it starts'). Set at the place
/// of detection; an error without a reason does not start a rebuild.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cause {
    /// 1: no `startxref` or no number after it.
    NoStartxref,
    /// 2: `startxref` or `/Prev` is not at the start of a section or is past the end of the file.
    NotSection,
    /// 3: the section is unreadable.
    BadSection,
    /// 4: the entry of a live number is not at the `N G obj` header of this number.
    BadEntry,
    /// 5: the `/Root` of the trailer has no live entry.
    RootMissing,
    /// 6: `/Root` is not a catalog.
    RootNotCatalog,
}

impl Cause {
    fn text(self) -> &'static str {
        match self {
            Cause::NoStartxref => "no startxref",
            Cause::NotSection => "startxref or /Prev does not point to an xref section",
            Cause::BadSection => "xref section is unreadable",
            Cause::BadEntry => "xref entry does not point to the header of its object",
            Cause::RootMissing => "/Root has no in-use xref entry",
            Cause::RootNotCatalog => "/Root does not point to a catalog",
        }
    }
}

/// An open refusal along the chain and the rebuild reason, if there is one.
struct Failure {
    error: Error,
    cause: Option<Cause>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure { error, cause: None }
    }
}

struct Opener {
    bytes: Bytes,
    input: Bytes,
    limits: Limits,
    repair: Repair,
    /// The start of `%PDF-` in `bytes`: the bytes before it are not PDF and do not count as a gap.
    start: usize,
    warnings: Vec<Warning>,
    structural_left: usize,
    /// The shared counter of items of values parsed in full on open.
    items_left: usize,
    header: Version,
    /// The position of the last `startxref`: bodies and sections lie before it.
    marker: usize,
    xref: usize,
    /// Results of an indirect `/Length`: many streams refer to one body, and parsing the body takes
    /// as long as it has bytes. By the offset of the direct body of the target.
    lengths: BTreeMap<usize, Result<usize, Error>>,
    /// The same for a compressed target: the `/ObjStm` offset, the index and the number of the
    /// compressed object.
    packed_lengths: BTreeMap<(usize, u32, u32), Result<usize, Error>>,
    /// The rebuild reason found at a refusal (R3).
    cause: Option<Cause>,
    /// Rebuild: a body error is not an open refusal but an unreadable body (R3, 'Index', item 2).
    tolerant: bool,
    /// Unreadable bodies of the rebuild by number; with a readable table, the live bodies made
    /// unreadable by the kind `body` (brief S1-95, R5).
    unreadable: BTreeMap<u32, Error>,
    /// Bodies at a correct entry made unreadable by the kind `body`: offset → object (R5).
    lost: BTreeMap<usize, ObjId>,
    /// Positions of `endstream` and `endobj` for the frame repair (R4): one search per open.
    keywords: Option<scan::Keywords>,
}

impl Opener {
    /// The rebuild reason of a `Malformed` error; the first one found stays.
    fn tag(&mut self, error: Error, cause: Cause) -> Error {
        if error.kind == ErrorKind::Malformed && self.cause.is_none() {
            self.cause = Some(cause);
        }
        error
    }

    fn new(input: Bytes, limits: &Limits, repair: Repair, base: Base) -> Result<Self, Failure> {
        let bytes = match base {
            Base::Percent(pct) => input.tail(pct),
            Base::Start | Base::Zero(_) => input.clone(),
        };
        let mut warnings = Vec::new();
        let start = match base {
            Base::Zero(pct) => pct,
            Base::Start | Base::Percent(_) => 0,
        };
        let header = header(bytes.get(start..).unwrap_or_default(), &mut warnings)
            .map_err(|error| error.offset(start))?;
        match base {
            Base::Start => {}
            Base::Percent(pct) => warnings.push(
                Warning::new(
                    "pdf.header",
                    format!("{pct} bytes before %PDF-; offsets are from % (§7.5.2)"),
                )
                .at(None, 0),
            ),
            Base::Zero(pct) => warnings.push(
                Warning::new(
                    "pdf.offset_base",
                    format!("xref offsets are from byte 0, not from %PDF- ({pct} bytes before it)"),
                )
                .at(None, pct),
            ),
        }
        let (xref, marker) = tail(&bytes, &mut warnings).map_err(|error| Failure {
            cause: (error.kind == ErrorKind::Malformed).then_some(Cause::NoStartxref),
            error,
        })?;
        Ok(Self {
            bytes,
            input,
            limits: *limits,
            repair,
            start,
            warnings,
            structural_left: limits.structural,
            items_left: limits.value_items,
            header,
            marker,
            xref,
            lengths: BTreeMap::new(),
            packed_lengths: BTreeMap::new(),
            cause: None,
            tolerant: false,
            unreadable: BTreeMap::new(),
            lost: BTreeMap::new(),
            keywords: None,
        })
    }

    fn run(mut self) -> Result<File, Failure> {
        match self.build() {
            Ok(file) => Ok(file),
            Err(error) => Err(Failure {
                error,
                cause: self.cause,
            }),
        }
    }

    fn build(&mut self) -> Result<File, Error> {
        let sections = self.read_chain()?;
        let starts = sections
            .iter()
            .flat_map(Section::parts)
            .map(|part| part.start)
            .collect::<BTreeSet<_>>();
        let mut history = History::new();
        let mut revisions_kinds = Vec::with_capacity(sections.len());
        for (index, section) in sections.iter().enumerate() {
            let kinds = combine(section, &starts)?;
            for (&number, &kind) in &kinds {
                history.entry(number).or_default().push((index, kind));
            }
            revisions_kinds.push(kinds);
        }
        let newest = sections
            .first()
            .ok_or_else(|| malformed("empty xref chain"))?;
        let at = newest.start();
        let size = required_int(&newest.dict, b"Size")
            .map_err(|error| self.tag(error.offset(at), Cause::BadSection))?;
        let size = u32::try_from(size)
            .map_err(|_| self.tag(malformed("invalid /Size").offset(at), Cause::BadSection))?;
        // T3, Table 15: a number greater than /Size is absent (the body stays part of the file
        // layout but does not serve as an object); a number equal to /Size is the kind `size`.
        let beyond = history
            .range(size..)
            .filter(|(_, versions)| matches!(versions.first(), Some((_, Kind::Live(_)))))
            .map(|(&number, _)| number)
            .collect::<Vec<_>>();
        let mut index_size = size;
        if beyond.first() == Some(&size) {
            if !self.repair.contains(RepairKind::Size) {
                return Err(
                    malformed(format!("object number {size} is not less than /Size")).offset(at),
                );
            }
            self.warnings.push(
                Warning::new(
                    RepairKind::Size.code(),
                    format!("object number {size} equals /Size"),
                )
                .at(None, at),
            );
            index_size = size.saturating_add(1);
        }
        let absent = beyond
            .into_iter()
            .filter(|&number| number > size)
            .collect::<BTreeSet<_>>();
        if let Some(first) = absent.first() {
            self.warnings.push(
                Warning::new(
                    "pdf.size",
                    format!(
                        "numbers above /Size {size}: {} (first {first}); the objects are missing (Table 15)",
                        absent.len()
                    ),
                )
                .at(None, at),
            );
        }
        let live = history
            .iter()
            .filter_map(|(&number, versions)| match versions.first() {
                Some((_, Kind::Live(raw))) => Some((number, *raw)),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        if live.len() > self.limits.entries {
            return Err(limit("too many in-use xref objects"));
        }
        let root = root_of(&newest.dict)
            .map_err(|error| error.offset(at))
            .and_then(|root| {
                root.ok_or_else(|| {
                    malformed("no /Root reference in the trailer of the last section").offset(at)
                })
            })
            .map_err(|error| self.tag(error, Cause::RootMissing))?;
        if sections.len() == 1
            && newest.stream.is_none()
            && !matches!(newest.subsections.as_slice(), [(0, _)])
        {
            self.warnings.push(
                Warning::new(
                    "pdf.xref_subsection",
                    "a single-section file does not have exactly one subsection starting at 0",
                )
                .at(None, newest.start()),
            );
        }

        let mut found = self.read_bodies(&sections, &history, &live)?;
        let containers = self.read_containers(&mut found, &history, &live, size)?;
        self.frame_streams(&mut found, &history, &containers)?;
        let orphans = self.check_layout(&sections, &found)?;

        // Index: entries by sections and the merged view.
        let entry = |kind: Kind| -> Result<Entry, Error> {
            Ok(match kind {
                Kind::Free(r#gen) => Entry::Free { r#gen },
                Kind::Zero(r#gen) => Entry::ZeroOffset { r#gen },
                Kind::Service(r#gen) => Entry::Service { r#gen },
                Kind::Live(Raw::Packed { stream, index }) => Entry::Packed { stream, index },
                Kind::Live(Raw::Direct { offset, r#gen }) if self.lost.contains_key(&offset) => {
                    Entry::Direct {
                        r#gen,
                        span: offset..offset,
                    }
                }
                Kind::Live(Raw::Direct { offset, r#gen }) => {
                    let body = found
                        .get(&offset)
                        .ok_or_else(|| malformed("no verified object body"))?;
                    Entry::Direct {
                        r#gen,
                        span: body.head.start..body.end.unwrap_or(body.head.start),
                    }
                }
                Kind::Live(Raw::Free { r#gen }) => Entry::Free { r#gen },
                Kind::Live(Raw::Zero { r#gen }) => Entry::ZeroOffset { r#gen },
            })
        };
        let mut revisions = Vec::with_capacity(sections.len());
        for (section, kinds) in sections.into_iter().zip(revisions_kinds) {
            let entries = kinds
                .into_iter()
                .map(|(number, kind)| entry(kind).map(|entry| (number, entry)))
                .collect::<Result<BTreeMap<_, _>, _>>()?;
            revisions.push(Revision {
                offset: section.start(),
                kind: section.kind(),
                trailer: section.dict,
                entries,
            });
        }
        let entries = history
            .iter()
            .filter_map(|(&number, versions)| versions.first().map(|(_, kind)| (number, *kind)))
            .filter(|(number, _)| !absent.contains(number))
            .map(|(number, kind)| entry(kind).map(|entry| (number, entry)))
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let alive = match entries.get(&root.num) {
            Some(Entry::Direct { r#gen, .. }) => *r#gen == root.r#gen,
            Some(Entry::Packed { .. }) => root.r#gen == 0,
            _ => false,
        };
        if !alive {
            let error = malformed("/Root is missing from the verified objects").offset(at);
            return Err(self.tag(error, Cause::RootMissing));
        }
        // Reason 6 (R3): `/Root` is not a catalog. Checked only if a rebuild is possible: without
        // the kind `xref` the open result is the former one.
        if self.repair.contains(RepairKind::Xref) {
            let mut items = self.limits.value_items;
            let parsed = match entries.get(&root.num) {
                Some(Entry::Packed { stream, index }) => container_offset(&history, 0, *stream)
                    .and_then(|offset| containers.get(&offset))
                    .map(|container| {
                        container.parse(
                            root,
                            *index,
                            &self.limits,
                            &mut items,
                            self.repair.contains(RepairKind::Number),
                        )
                    }),
                _ => found
                    .values()
                    .find(|body| body.live && body.head.id == root)
                    .map(|body| {
                        indirect::parse_counted(
                            &self.bytes,
                            &body.head,
                            body.data.clone(),
                            &self.limits,
                            &mut items,
                            self.repair.contains(RepairKind::Number),
                        )
                    }),
            };
            if !parsed.is_some_and(|parsed| parsed.is_ok_and(|parsed| is_catalog(&parsed.body))) {
                let error = malformed("/Root does not point to a catalog").offset(at);
                return Err(self.tag(error, Cause::RootNotCatalog));
            }
        }

        let mut located = BTreeMap::new();
        let mut owners = BTreeMap::new();
        let mut length_holders: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        for body in found.into_values() {
            if let Some(data) = &body.data {
                owners.insert(data.start, body.head.id);
            }
            if body.live
                && let HeadKind::Stream {
                    length: Length::Ref(target),
                    ..
                } = body.head.kind
            {
                length_holders.entry(target).or_default().push(body.head.id);
            }
            if body.live && !absent.contains(&body.head.id.num) {
                located.insert(
                    body.head.id.num,
                    Located {
                        head: body.head,
                        data: body.data,
                    },
                );
            }
        }
        for holders in length_holders.values_mut() {
            holders.sort_unstable();
        }
        let containers = containers
            .into_values()
            .map(|container| (container.id.num, container))
            .collect::<BTreeMap<_, _>>();
        let orphan_offsets = orphans
            .iter()
            .map(|(id, offset)| (id.num, *offset))
            .collect::<BTreeMap<_, _>>();
        Ok(File {
            header: self.header,
            index: Index {
                size: index_size,
                entries,
                revisions,
                orphans: orphans.into_keys().collect(),
            },
            root,
            warnings: std::mem::take(&mut self.warnings),
            structural_used: self.limits.structural - self.structural_left,
            limits: self.limits,
            repair: self.repair,
            located,
            containers,
            owners,
            orphan_offsets,
            length_holders,
            unreadable: std::mem::take(&mut self.unreadable),
            lazy: Lazy::default(),
            bytes: self.bytes.clone(),
            input: self.input.clone(),
            cache: Mutex::new(Cache::default()),
            #[cfg(any(test, feature = "testing"))]
            parses: Parses::default(),
        })
    }

    /// Sections from the last `startxref` along `/Prev`, the newest first.
    fn read_chain(&mut self) -> Result<Vec<Section>, Error> {
        let mut sections = Vec::new();
        let mut read = BTreeSet::new();
        let mut streams = BTreeSet::new();
        // Read parts of the chain, start → end. A section inside a read part or over it is a
        // refusal at once, not in `check_layout`: otherwise nested sections copy each other in the
        // trailers and memory grows by the number of sections times.
        let mut extents = BTreeMap::new();
        let mut parts = 0;
        let mut remaining = self.limits.chain_entries;
        let mut offset = self.xref;
        loop {
            let newest = sections.is_empty();
            if read.contains(&offset) {
                return Err(malformed("/Prev loop in the xref chain").offset(offset));
            }
            self.count_section(&mut parts)?;
            if offset >= self.marker {
                let error = malformed("xref section is outside the file").offset(offset);
                return Err(self.tag(error, Cause::NotSection));
            }
            inside(&extents, offset)?;
            // S1 of S1-107: the `startxref` offset of the newest section may hold white space or
            // the `%` of a comment before the section, as gs reads it without a repair.
            let at = if newest {
                skip_blank(&self.bytes, offset, self.marker)
            } else {
                offset
            };
            let holds = if self.bytes.get(offset) == Some(&b'%') {
                "a comment"
            } else {
                "white-space"
            };
            let classic_at =
                (at < self.marker && keyword_at(&self.bytes, at, b"xref")).then_some(at);
            let section = if let Some(at) = classic_at {
                if at != offset {
                    self.warnings.push(
                        Warning::new(
                            "pdf.startxref",
                            format!("startxref points to {holds} before xref"),
                        )
                        .at(None, offset),
                    );
                }
                let table = xref::read_table_counted(
                    self.repair.contains(RepairKind::XrefEntry),
                    &self.bytes,
                    at,
                    self.marker,
                    &self.limits,
                    &mut remaining,
                    &mut self.items_left,
                )
                .map_err(|error| self.tag(error, Cause::BadSection))?;
                cover(&mut extents, table.start, table.end)?;
                read.insert(offset);
                self.warnings.extend(table.warnings);
                if table.trailer.contains_key(b"Encrypt") {
                    return Err(encrypted());
                }
                let stream = match optional_int(&table.trailer, b"XRefStm")
                    .map_err(|e| e.offset(table.start))?
                {
                    // The same stream is already counted in a newer section.
                    Some(position) if streams.contains(&position) => None,
                    Some(position) => {
                        const NOT_STREAM: &str = "/XRefStm does not point to an xref stream";
                        if position >= self.marker {
                            return Err(malformed("/XRefStm is outside the file").offset(position));
                        }
                        if read.contains(&position) {
                            return Err(malformed(NOT_STREAM).offset(position));
                        }
                        self.count_section(&mut parts)?;
                        inside(&extents, position)?;
                        // `/XRefStm` off the mark — not measured, a refusal without a rebuild (R3).
                        let (id, dict, part) = self
                            .stream_section(position, NOT_STREAM, &mut remaining)
                            .inspect_err(|_| self.cause = None)?;
                        cover(&mut extents, part.start, part.end)?;
                        if let (Some(stream_root), Some(trailer_root)) =
                            (root_of(&dict)?, root_of(&table.trailer)?)
                            && stream_root != trailer_root
                        {
                            return Err(malformed(
                                "/Root of the /XRefStm stream does not match the /Root of the trailer",
                            )
                            .offset(position));
                        }
                        read.insert(position);
                        streams.insert(position);
                        // The `/Prev` of the stream dictionary in a hybrid file is not used (Table
                        // 17).
                        Some((id, part))
                    }
                    None => None,
                };
                Section {
                    dict: table.trailer,
                    table: Some(Part {
                        start: table.start,
                        end: table.end,
                        entries: table.entries,
                    }),
                    stream,
                    subsections: table.subsections,
                }
            } else {
                let message = if newest {
                    "no /XRef stream at the startxref offset"
                } else {
                    "/Prev does not point to an xref section"
                };
                // No xref stream after the white space or the comment: the refusal of the offset
                // itself, as before.
                let (id, dict, part) = self
                    .stream_section(at, message, &mut remaining)
                    .map_err(|error| match at != offset && error.message == message {
                        true => error.offset(offset),
                        false => error,
                    })
                    .map_err(|error| self.tag(error, Cause::BadSection))?;
                if at != offset {
                    self.warnings.push(
                        Warning::new(
                            "pdf.startxref",
                            format!("startxref points to {holds} before the xref stream"),
                        )
                        .at(None, offset),
                    );
                }
                cover(&mut extents, part.start, part.end)?;
                // A stream section is from PDF 1.5 (§7.5.8.1); the `/XRefStm` of a hybrid is
                // allowed at any 1.x.
                if !matches!(
                    self.header,
                    Version {
                        major: 1,
                        minor: 5..
                    } | Version { major: 2.., .. }
                ) {
                    self.warnings.push(
                        Warning::new("pdf.version", "xref stream with a header below PDF 1.5")
                            .at(Some(id), offset),
                    );
                }
                read.insert(offset);
                streams.insert(offset);
                Section {
                    dict,
                    table: None,
                    stream: Some((id, part)),
                    subsections: Vec::new(),
                }
            };
            let previous = optional_int(&section.dict, b"Prev")
                .map_err(|e| self.tag(e.offset(offset), Cause::BadSection))?;
            sections.push(section);
            let Some(previous) = previous else {
                return Ok(sections);
            };
            if previous >= self.marker {
                let error = malformed("/Prev is outside the file").offset(offset);
                return Err(self.tag(error, Cause::NotSection));
            }
            offset = previous;
        }
    }

    fn count_section(&self, parts: &mut usize) -> Result<(), Error> {
        if *parts >= self.limits.sections {
            return Err(limit("xref section limit exceeded"));
        }
        *parts += 1;
        Ok(())
    }

    /// An xref stream section at `offset`; otherwise an error with the text `message`.
    fn stream_section(
        &mut self,
        offset: usize,
        message: &str,
        remaining: &mut usize,
    ) -> Result<(ObjId, Dict, Part), Error> {
        let not_section = || malformed(message).offset(offset);
        let head = match indirect::scan(&self.bytes, offset, self.marker, None, false) {
            Ok(head) => head,
            Err(error) if error.kind == ErrorKind::Malformed => {
                return Err(self.tag(not_section(), Cause::NotSection));
            }
            Err(error) => return Err(error),
        };
        let id = Some(head.id);
        let HeadKind::Stream {
            dict: range,
            keyword,
            ..
        } = head.kind.clone()
        else {
            return Err(self.tag(not_section(), Cause::NotSection));
        };
        let (dict, warnings) = indirect::dictionary(
            &self.bytes,
            range.clone(),
            id,
            &self.limits,
            &mut self.items_left,
        )?;
        if !direct_name(&dict, b"Type", b"XRef") {
            return Err(self.tag(not_section(), Cause::NotSection));
        }
        self.warnings.extend(warnings);
        let place = |error: Error| error.at(id, range.start);
        if dict.contains_key(b"Encrypt") {
            return Err(encrypted().at(id, range.start));
        }
        if dict.contains_key(b"XRefStm") {
            return Err(place(unsupported("/XRefStm in an xref stream dictionary")));
        }
        external(&dict).map_err(place)?;
        let size = required_int(&dict, b"Size").map_err(place)?;
        if size > self.limits.entries.saturating_add(1) {
            return Err(place(limit("invalid /Size of the xref stream")));
        }
        let size =
            u32::try_from(size).map_err(|_| place(limit("invalid /Size of the xref stream")))?;
        let layout =
            xref::stream_layout(&dict, size, self.limits.entries.min(*remaining)).map_err(place)?;
        // `/Filter` and `/DecodeParms` are direct (§7.5.8.2). R6 of S1-95: an xref stream with an
        // unknown filter is unreadable (cause 3); so is one that names `/Crypt` ("shall not have a
        // Filter entry that specifies a Crypt filter", §7.5.8.2; brief S1-107, F3). The error stays
        // `pdf.unsupported`, with the kind `xref` a rebuild.
        let filter = xref::direct(&dict, b"Filter").map_err(place)?;
        let parms = xref::direct(&dict, b"DecodeParms").map_err(place)?;
        let route =
            structural_route(filter, parms, "xref stream", Some(layout.row)).map_err(|error| {
                let unreadable = xref::unknown_filter(filter).is_some()
                    || filter_names(filter).any(|name| name == b"Crypt");
                if unreadable && self.cause.is_none() {
                    self.cause = Some(Cause::BadSection);
                }
                place(error)
            })?;
        let length = required_int(&dict, b"Length").map_err(place)?;
        let frame = indirect::frame(
            &self.bytes,
            &head,
            keyword,
            length,
            self.marker,
            Closing::Section,
        )?;
        self.warnings.extend(frame.warnings);
        let expected = layout.expected().ok_or_else(structural_limit)?;
        let bytes = self.bytes.clone();
        let data = bytes.get(frame.data.clone()).unwrap_or_default();
        let decoded = match &route {
            Route::Present { flate } => {
                self.structural(data, *flate, Some(expected), id, frame.data.start)
            }
            Route::General(chain) => {
                self.structural_chain(data, chain, Some(expected), id, frame.data.start)
            }
        }
        .map_err(|error| error.at(id, frame.data.start))?;
        let (entries, warnings) = xref::stream_entries(&decoded, &layout, size).map_err(place)?;
        // Entry warnings (brief S1-34, R6) are at the start of the xref stream.
        self.warnings
            .extend(warnings.into_iter().map(|w| w.at(id, frame.data.start)));
        *remaining = remaining.saturating_sub(entries.len());
        Ok((
            head.id,
            dict,
            Part {
                start: offset,
                end: frame.end,
                entries,
            },
        ))
    }

    /// Structural decoding counted in the budget `Limits::structural`. The warnings get the object
    /// `id` and the data offset `at`.
    fn structural(
        &mut self,
        data: &[u8],
        flate: bool,
        expected: Option<usize>,
        id: Option<ObjId>,
        at: usize,
    ) -> Result<Vec<u8>, Error> {
        if expected.is_some_and(|size| size > self.structural_left) {
            return Err(structural_limit());
        }
        let decoded = if flate {
            let mut out = Vec::new();
            let cap = expected.unwrap_or(self.structural_left);
            let adler32 = self.repair.contains(RepairKind::Adler32);
            let warnings = filter::inflate_structural(
                data,
                cap,
                |block| out.extend_from_slice(block),
                adler32,
            )
            .map_err(|error| match (error.kind, expected) {
                (ErrorKind::Limit, Some(_)) => malformed("decoded xref size exceeds /W and /Index"),
                (ErrorKind::Limit, None) => structural_limit(),
                _ => error,
            })?;
            self.warnings
                .extend(warnings.into_iter().map(|warning| warning.at(id, at)));
            out
        } else {
            data.to_vec()
        };
        if expected.is_some_and(|size| size != decoded.len()) {
            return Err(malformed("decoded xref size does not match /W and /Index"));
        }
        self.structural_left = self
            .structural_left
            .checked_sub(decoded.len())
            .ok_or_else(structural_limit)?;
        Ok(decoded)
    }

    /// The same through the general decoder (brief S1-107, D1): the output of every link of the
    /// chain counts in `Limits::structural`. `expected` is the size of an xref stream by `/W` and
    /// `/Index`: the decoded size must equal it, and the last link is capped by the size before
    /// the predictor (PNG: a tag byte per predictor row).
    fn structural_chain(
        &mut self,
        data: &[u8],
        chain: &Chain,
        expected: Option<usize>,
        id: Option<ObjId>,
        at: usize,
    ) -> Result<Vec<u8>, Error> {
        if expected.is_some_and(|size| size > self.structural_left) {
            return Err(structural_limit());
        }
        let xref_size = match (expected, chain.predictor) {
            (Some(size), Some(predictor)) if predictor.kind == PredictorKind::Png => {
                let row = predictor.row_bytes();
                let rows = (size as u64).div_ceil(row.max(1));
                Some(
                    rows.checked_mul(row + 1)
                        .and_then(|bytes| usize::try_from(bytes).ok())
                        .ok_or_else(structural_limit)?,
                )
            }
            (expected, _) => expected,
        };
        let mut work = Work::new(self.structural_left);
        let result = filter::decode_structural(
            data,
            &chain.filters,
            &chain.params,
            chain.predictor,
            xref_size,
            &mut work,
            self.repair.contains(RepairKind::Adler32),
        );
        self.structural_left = work.left();
        let (decoded, warnings) = result.map_err(|error| match error.kind {
            ErrorKind::Limit => structural_limit(),
            _ => error,
        })?;
        self.warnings
            .extend(warnings.into_iter().map(|warning| warning.at(id, at)));
        if chain.real_predictor {
            self.warnings.push(
                Warning::new("pdf.predictor_real", "/Predictor in fractional notation").at(id, at),
            );
        }
        if expected.is_some_and(|size| size != decoded.len()) {
            return Err(malformed("decoded xref size does not match /W and /Index"));
        }
        Ok(decoded)
    }

    /// All bodies indexed by non-service entries of the chain: live, replaced and deleted. Here —
    /// the boundary of the value; the stream frames come later.
    fn read_bodies(
        &mut self,
        sections: &[Section],
        history: &History,
        live: &BTreeMap<u32, Raw>,
    ) -> Result<BTreeMap<usize, Found>, Error> {
        let mut indexed = BTreeMap::new();
        for (&number, versions) in history {
            for &(section, kind) in versions {
                let Kind::Live(Raw::Direct { offset, r#gen }) = kind else {
                    continue;
                };
                let id = ObjId::new(number, r#gen);
                match indexed.entry(offset) {
                    Slot::Vacant(slot) => {
                        slot.insert((id, section));
                    }
                    Slot::Occupied(slot) if slot.get().0 == id => {}
                    Slot::Occupied(_) => {
                        let error =
                            malformed("one offset under different object numbers").offset(offset);
                        return Err(self.tag(error, Cause::BadEntry));
                    }
                }
            }
        }
        let mut boundaries = indexed.keys().copied().collect::<BTreeSet<_>>();
        boundaries.extend(
            sections
                .iter()
                .flat_map(Section::parts)
                .map(|part| part.start),
        );
        // The body of an entry runs to the next table offset, the start of a section or
        // `startxref`.
        let marker = self.marker;
        let next_boundary = |offset: usize| {
            boundaries
                .range(offset + 1..)
                .next()
                .map_or(marker, |next| (*next).min(marker))
        };
        // Reason 4 of R3 comes before the body errors: an entry off the header splits a foreign
        // body at the boundary, and its error ('no endobj') would hide the reason (`inc_upd_bad`).
        // Only with the kind `xref`: without it the refusal and its text are the former ones. The
        // lexer and the header go to the next boundary, as in the body parse below (R8): without it
        // the entries of different sections inside one long run of white space or a comment would
        // each pass through it anew.
        if self.repair.contains(RepairKind::Xref) {
            for (&offset, &(id, _)) in &indexed {
                if offset >= marker {
                    continue;
                }
                let source = self.bytes.get(..next_boundary(offset)).unwrap_or_default();
                let at = {
                    let mut lexer = Lexer::new(source, offset);
                    lexer.skip_trivia();
                    lexer.position()
                };
                if header_at(source, at).is_none_or(|head| head.num != id.num) {
                    let error = malformed("xref entry does not point to an object header")
                        .at(Some(id), offset);
                    return Err(self.tag(error, Cause::BadEntry));
                }
            }
        }
        let mut found = BTreeMap::new();
        for (&offset, &(id, section)) in &indexed {
            if offset >= marker {
                let error =
                    malformed("xref object offset is outside the file").at(Some(id), offset);
                return Err(self.tag(error, Cause::BadEntry));
            }
            let next = next_boundary(offset);
            let fix = Fix::of(self.repair);
            let head = match indirect::scan_with(&self.bytes, offset, next, Some(id), true, fix) {
                Ok(head) => head,
                Err(error) => {
                    // Reason 4 is only a header of another number or not a header; an error inside
                    // the body and the generation (T2) do not start a rebuild. The pass without a
                    // boundary here is one per open: a return follows it.
                    let at = {
                        let mut lexer = Lexer::new(&self.bytes, offset);
                        lexer.skip_trivia();
                        lexer.position()
                    };
                    if header_at(&self.bytes, at).is_none_or(|head| head.num != id.num) {
                        return Err(self.tag(error, Cause::BadEntry));
                    }
                    // R5 of S1-95: the header of the entry is in place, the body cannot be read
                    // after the boundary kinds — with `body` the number is unreadable.
                    if self.repair.contains(RepairKind::Body) && error.kind == ErrorKind::Malformed
                    {
                        self.warnings.push(
                            Warning::new(
                                RepairKind::Body.code(),
                                format!(
                                    "object {} {}: body at a correct xref entry cannot be read \
                                     ({}); the object is unreadable",
                                    id.num, id.r#gen, error.message
                                ),
                            )
                            .at(Some(id), offset),
                        );
                        let is_live = live.get(&id.num)
                            == Some(&Raw::Direct {
                                offset,
                                r#gen: id.r#gen,
                            });
                        if is_live {
                            self.unreadable.insert(id.num, error);
                        }
                        self.lost.insert(offset, id);
                        continue;
                    }
                    return Err(error);
                }
            };
            self.warnings.extend(head.warnings.iter().cloned());
            let is_live = live.get(&id.num)
                == Some(&Raw::Direct {
                    offset,
                    r#gen: id.r#gen,
                });
            let end = match head.kind {
                HeadKind::Plain { end } => Some(end),
                HeadKind::Stream { .. } => None,
            };
            found.insert(
                offset,
                Found {
                    head,
                    offset,
                    section,
                    live: is_live,
                    end,
                    data: None,
                    limit: next,
                },
            );
        }
        Ok(found)
    }

    /// Only `/ObjStm` with live compressed objects are decoded; they are checked against the
    /// `/Size` of the last section. Dead `/ObjStm` are checked only as bodies.
    fn read_containers(
        &mut self,
        found: &mut BTreeMap<usize, Found>,
        history: &History,
        live: &BTreeMap<u32, Raw>,
        size: u32,
    ) -> Result<BTreeMap<usize, Arc<Container>>, Error> {
        let missing = || malformed("xref entry refers to a missing /ObjStm");
        let mut containers = BTreeMap::new();
        let mut members = 0;
        for (&number, raw) in live {
            let Raw::Packed { stream, index } = *raw else {
                continue;
            };
            let id = Some(ObjId::new(number, 0));
            let offset = container_offset(history, 0, stream).ok_or_else(|| missing().at(id, 0))?;
            if let Slot::Vacant(slot) = containers.entry(offset) {
                let container = self.read_container(found, history, offset, size, &mut members)?;
                slot.insert(Arc::new(container));
            }
            let container = containers.get(&offset).ok_or_else(missing)?;
            if container.dropped {
                continue;
            }
            container
                .member(number, index)
                .map_err(|error| error.at(id, offset))?;
        }
        Ok(containers)
    }

    fn read_container(
        &mut self,
        found: &mut BTreeMap<usize, Found>,
        history: &History,
        offset: usize,
        size: u32,
        members: &mut usize,
    ) -> Result<Container, Error> {
        let missing = || malformed("xref entry refers to a missing /ObjStm");
        let body = found.get(&offset).ok_or_else(|| missing().offset(offset))?;
        let id = body.head.id;
        let place = |error: Error| error.at(Some(id), offset);
        let HeadKind::Stream {
            dict: range,
            keyword,
            length,
        } = body.head.kind.clone()
        else {
            return Err(place(missing()));
        };
        let (dict, warnings) = indirect::dictionary(
            &self.bytes,
            range,
            Some(id),
            &self.limits,
            &mut self.items_left,
        )?;
        if !direct_name(&dict, b"Type", b"ObjStm") {
            return Err(place(missing()));
        }
        self.warnings.extend(warnings);
        if id.r#gen != 0 {
            return Err(place(malformed("/ObjStm generation must be zero")));
        }
        external(&dict).map_err(place)?;
        let count = required_int(&dict, b"N").map_err(place)?;
        objstm::count_members(members, count, &self.limits).map_err(place)?;
        let first = required_int(&dict, b"First").map_err(place)?;
        // `/Length` is a direct integer or a reference to a direct, not compressed, integer entry.
        let length = match length {
            Length::Direct(length) => length,
            Length::Ref(target) => self.direct_integer(found, history, 0, target)?,
            Length::Missing => return Err(indirect::missing_length(&body.head)),
        };
        let limit = body.limit;
        let head = body.head.clone();
        let frame = indirect::frame(&self.bytes, &head, keyword, length, limit, Closing::Endobj)?;
        self.warnings.extend(frame.warnings);
        if let Some(body) = found.get_mut(&offset) {
            body.end = Some(frame.end);
            body.data = Some(frame.data.clone());
        }
        // F2 of S1-107: either value may be a reference (§7.5.7: "the regular keys for streams").
        let filter = self
            .objstm_value(found, history, &dict, b"Filter")
            .map_err(place)?;
        let parms = self
            .objstm_value(found, history, &dict, b"DecodeParms")
            .map_err(place)?;
        let (filter, parms) = (filter.as_ref(), parms.as_ref());
        let route = match structural_route(filter, parms, "object stream", None) {
            Ok(route) => route,
            Err(error) => {
                // R6 of S1-95: an unknown filter with the kind `objstm` — the stream gives no
                // objects; its compressed objects read as undefined ones (§7.3.10).
                let Some(name) = xref::unknown_filter(filter)
                    .filter(|_| self.repair.contains(RepairKind::Objstm))
                else {
                    return Err(place(error));
                };
                self.warnings.push(
                    Warning::new(
                        RepairKind::Objstm.code(),
                        format!(
                            "object stream {} {} has the unknown filter /{}: its compressed \
                             objects are not read, a reference to one is null (§7.3.10)",
                            id.num,
                            id.r#gen,
                            quote(name)
                        ),
                    )
                    .at(Some(id), offset),
                );
                return Ok(Container::dropped(id, offset));
            }
        };
        let bytes = self.bytes.clone();
        let data = bytes.get(frame.data.clone()).unwrap_or_default();
        let at = frame.data.start;
        let (decoded, ended) = match &route {
            Route::Present { flate: true } => self.inflate_objstm(data, id, at),
            Route::Present { flate: false } => self
                .structural(data, false, None, Some(id), at)
                .map(|decoded| (decoded, None)),
            Route::General(chain) => self
                .structural_chain(data, chain, None, Some(id), at)
                .map(|decoded| (decoded, None)),
        }
        .map_err(|error| error.at(Some(id), at))?;
        match ended {
            Some(error) => self.read_broken(id, offset, decoded, count, first, size, error),
            None => objstm::read(id, offset, decoded, count, first, size, false).map_err(place),
        }
    }

    /// The only filter of an `/ObjStm` is FlateDecode with no predictor (brief S1-107, D3; brief
    /// S1-111, D2): the bytes inflated and how the data broke. `Some(Some(refusal))` — the inflater
    /// reported a data error, with every set: the bytes are those before it, and `refusal` is its
    /// error at the start of the stream data, the answer where the stream is not read.
    /// `Some(None)` — with the kind `objstm`, the data ended early (`pdf.flate_truncated`).
    fn inflate_objstm(
        &mut self,
        data: &[u8],
        id: ObjId,
        at: usize,
    ) -> Result<(Vec<u8>, Option<Option<Error>>), Error> {
        let mut out = Vec::new();
        let cap = self.structural_left;
        let result = filter::inflate_structural(
            data,
            cap,
            |block| out.extend_from_slice(block),
            self.repair.contains(RepairKind::Adler32),
        );
        let kind = self.repair.contains(RepairKind::Objstm);
        let ended = match result {
            Ok(warnings) => {
                let truncated = warnings
                    .iter()
                    .any(|warning| warning.code == "pdf.flate_truncated");
                self.warnings
                    .extend(warnings.into_iter().map(|w| w.at(Some(id), at)));
                (kind && truncated).then_some(None)
            }
            Err(error) if filter::inflater_error(&error) => Some(Some(error.at(Some(id), at))),
            Err(error) if error.kind == ErrorKind::Limit => return Err(structural_limit()),
            Err(error) => return Err(error),
        };
        self.structural_left = self
            .structural_left
            .checked_sub(out.len())
            .ok_or_else(structural_limit)?;
        Ok((out, ended))
    }

    /// An `/ObjStm` whose FlateDecode data breaks (brief S1-107, D3.2–D3.5; brief S1-111, D2).
    /// `data` is every byte inflated before the break; `error`: the refusal of the inflater that
    /// reported a data error, otherwise the data ended early (only with the kind `objstm`). Every
    /// compressed object is read once from its extent in `data`, each against a
    /// `Limits::value_items` of its own (not the open counter: a file the default set reads must
    /// not hit a limit here), and kept when its value reads whole or hits a limit (it is refused
    /// when fetched); after a data error a number that ends at the last byte of `data` is lost
    /// too.
    ///
    /// A data error with every object kept is read with every set as a whole stream, with the
    /// warning `pdf.flate_broken` and no repair. A stream that loses an object, or whose pairs do
    /// not read, is read with the kind `objstm` (`pdf.repair_objstm`; pairs that do not read give
    /// no objects) and is the inflater's refusal without it. Data that ends early with every
    /// object whole reads as before, with no repair warning.
    #[allow(clippy::too_many_arguments)]
    fn read_broken(
        &mut self,
        id: ObjId,
        offset: usize,
        data: Vec<u8>,
        count: usize,
        first: usize,
        size: u32,
        error: Option<Error>,
    ) -> Result<Container, Error> {
        let kind = self.repair.contains(RepairKind::Objstm);
        let warning = |code: &'static str, outcome: String| {
            Warning::new(
                code,
                format!(
                    "object stream {} {}: FlateDecode data breaks{outcome}",
                    id.num, id.r#gen
                ),
            )
            .at(Some(id), offset)
        };
        let partly = |kept: usize| {
            format!(
                ": {kept} of {count} compressed objects are read, a reference to another is null \
                 (§7.3.10)"
            )
        };
        let repaired = RepairKind::Objstm.code();
        let Ok(mut container) = objstm::read(id, offset, data, count, first, size, true) else {
            if let Some(refusal) = error.filter(|_| !kind) {
                return Err(refusal);
            }
            self.warnings.push(warning(repaired, partly(0)));
            return Ok(Container::dropped(id, offset));
        };
        let numbers = self.repair.contains(RepairKind::Number);
        for index in 0..u32::try_from(count).unwrap_or(u32::MAX) {
            if container.lost.contains(&index) {
                continue;
            }
            let whole = container.whole(index, &self.limits, numbers);
            if whole.is_none_or(|last_number| last_number && error.is_some()) {
                container.lost.insert(index);
            }
        }
        match (container.lost.len(), error) {
            (0, None) => {}
            // Nothing is lost: no kind is asked and nothing is repaired (brief S1-111, D1, D3).
            (0, Some(_)) => self.warnings.push(warning(
                "pdf.flate_broken",
                format!(" after its last compressed object: all {count} are read"),
            )),
            (_, Some(refusal)) if !kind => return Err(refusal),
            (lost, _) => self.warnings.push(warning(repaired, partly(count - lost))),
        }
        Ok(container)
    }

    /// `/Filter` or `/DecodeParms` of an `/ObjStm`: the value itself or, by a reference, the value
    /// of a live, uncompressed, plain object, found as the target of an indirect `/Length` is
    /// (brief S1-107, F2). Another target is `pdf.unsupported` naming the reference.
    fn objstm_value(
        &mut self,
        found: &BTreeMap<usize, Found>,
        history: &History,
        dict: &Dict,
        key: &[u8],
    ) -> Result<Option<Object>, Error> {
        let Some(Object::Ref(target)) = dict.get(key) else {
            return Ok(dict.get(key).cloned());
        };
        let unresolved = || {
            unsupported(format!(
                "/{} {} {} R of the object stream does not point to a plain uncompressed object",
                quote(key),
                target.num,
                target.r#gen
            ))
        };
        let body = match lookup(history, 0, target.num) {
            Some(Kind::Live(Raw::Direct { offset, r#gen })) if r#gen == target.r#gen => {
                found.get(&offset).ok_or_else(unresolved)?
            }
            _ => return Err(unresolved()),
        };
        if !matches!(body.head.kind, HeadKind::Plain { .. }) {
            return Err(unresolved());
        }
        let parsed = indirect::parse_counted(
            &self.bytes,
            &body.head,
            None,
            &self.limits,
            &mut self.items_left,
            false,
        )?;
        self.warnings.extend(parsed.warnings);
        match parsed.body {
            Body::Object(object) => Ok(Some(object)),
            Body::Stream(_) => Err(unresolved()),
        }
    }

    /// The integer of a direct, not compressed, object `target` as the section `view` sees it.
    fn direct_integer(
        &mut self,
        found: &BTreeMap<usize, Found>,
        history: &History,
        view: usize,
        target: ObjId,
    ) -> Result<usize, Error> {
        let unresolved = || malformed("indirect /Length did not resolve to an integer");
        let body = match lookup(history, view, target.num) {
            Some(Kind::Live(Raw::Direct { offset, r#gen })) if r#gen == target.r#gen => {
                found.get(&offset).ok_or_else(unresolved)?
            }
            _ => return Err(unresolved().at(Some(target), 0)),
        };
        if !matches!(body.head.kind, HeadKind::Plain { .. }) {
            return Err(unresolved().at(Some(target), body.offset));
        }
        if let Some(known) = self.lengths.get(&body.offset) {
            return known.clone();
        }
        let result = indirect::parse_counted(
            &self.bytes,
            &body.head,
            None,
            &self.limits,
            &mut self.items_left,
            false,
        )
        .and_then(|parsed| {
            self.warnings.extend(parsed.warnings);
            match parsed.body {
                Body::Object(Object::Int(value)) => {
                    usize::try_from(value).map_err(|_| unresolved().at(Some(target), body.offset))
                }
                _ => Err(unresolved().at(Some(target), body.offset)),
            }
        });
        self.lengths.insert(body.offset, result.clone());
        result
    }

    /// Stream frames. The indirect `/Length` of a live body is resolved by the final set, of a dead
    /// one — by the newest indexing section and the older ones.
    fn frame_streams(
        &mut self,
        found: &mut BTreeMap<usize, Found>,
        history: &History,
        containers: &BTreeMap<usize, Arc<Container>>,
    ) -> Result<(), Error> {
        let offsets = found
            .iter()
            .filter(|(_, body)| body.end.is_none())
            .map(|(offset, _)| *offset)
            .collect::<Vec<_>>();
        for offset in offsets {
            let Some(body) = found.get(&offset) else {
                continue;
            };
            let HeadKind::Stream {
                keyword, length, ..
            } = body.head.kind.clone()
            else {
                continue;
            };
            let view = if body.live { 0 } else { body.section };
            let (head, limit) = (body.head.clone(), body.limit);
            let length = match length {
                Length::Direct(length) => Ok(length),
                Length::Ref(target) => self
                    .length_of(found, history, containers, view, target)
                    .map_err(|error| error.at(Some(head.id), head.start)),
                Length::Missing => Err(indirect::missing_length(&head)),
            };
            let fix = Fix::of(self.repair);
            let (bytes, limits, keywords) = (&self.bytes, &self.limits, &mut self.keywords);
            // Positions of `endstream` — one search per open, only if the frame did not match (R8).
            let mut find = |word: Word, at: usize| -> Result<Option<usize>, Error> {
                if keywords.is_none() {
                    *keywords = Some(scan::Keywords::find(bytes, 0, limits)?);
                }
                Ok(keywords
                    .as_ref()
                    .and_then(|keywords| keywords.from(word, at)))
            };
            // With a readable table the body does not go past the next table offset (T9).
            let table = !self.tolerant;
            let frame =
                indirect::frame_fixed(bytes, &head, keyword, length, limit, table, fix, &mut find);
            let frame = match frame {
                Ok(frame) => frame,
                // Rebuild: an unreadable body, not an open refusal (R3, 'Index', item 2).
                Err(error) if self.tolerant && error.kind == ErrorKind::Malformed => {
                    self.unreadable.insert(head.id.num, error);
                    found.remove(&offset);
                    continue;
                }
                Err(error) => return Err(error),
            };
            self.warnings.extend(frame.warnings);
            if let Some(body) = found.get_mut(&offset) {
                body.end = Some(frame.end);
                body.data = Some(frame.data);
            }
        }
        Ok(())
    }

    fn length_of(
        &mut self,
        found: &BTreeMap<usize, Found>,
        history: &History,
        containers: &BTreeMap<usize, Arc<Container>>,
        view: usize,
        target: ObjId,
    ) -> Result<usize, Error> {
        let unresolved = || malformed("indirect /Length did not resolve to an integer");
        match lookup(history, view, target.num) {
            Some(Kind::Live(Raw::Direct { .. })) => {
                self.direct_integer(found, history, view, target)
            }
            Some(Kind::Live(Raw::Packed { stream, index })) if target.r#gen == 0 => {
                let (offset, container) = container_offset(history, view, stream)
                    .and_then(|offset| containers.get_key_value(&offset))
                    .filter(|(_, container)| !container.gone(index))
                    .ok_or_else(unresolved)?;
                let key = (*offset, index, target.num);
                if let Some(known) = self.packed_lengths.get(&key) {
                    return known.clone();
                }
                let result = container
                    .parse(target, index, &self.limits, &mut self.items_left, false)
                    .and_then(|parsed| {
                        self.warnings.extend(parsed.warnings);
                        match parsed.body {
                            Body::Object(Object::Int(value)) => {
                                usize::try_from(value).map_err(|_| unresolved())
                            }
                            _ => Err(unresolved()),
                        }
                    });
                self.packed_lengths.insert(key, result.clone());
                result
            }
            _ => Err(unresolved()),
        }
    }

    /// Between the header, the bodies and the sections there is white space, comments and
    /// `startxref` with a number. Anything else is `pdf.gap`: the garbage is skipped, the bodies in
    /// it are `orphans`.
    fn check_layout(
        &mut self,
        sections: &[Section],
        found: &BTreeMap<usize, Found>,
    ) -> Result<BTreeMap<ObjId, usize>, Error> {
        let mut extents = found
            .values()
            .map(|body| (body.offset, body.end.unwrap_or(body.offset)))
            .chain(
                sections
                    .iter()
                    .flat_map(Section::parts)
                    .map(|part| (part.start, part.end)),
            )
            .collect::<Vec<_>>();
        extents.sort_unstable();
        let mut orphans = BTreeMap::new();
        let mut cursor = self.start;
        for (start, end) in extents {
            if start < cursor {
                return Err(overlap().offset(start));
            }
            self.gap(cursor, start, &mut orphans)?;
            cursor = end;
        }
        if cursor > self.marker {
            return Err(
                malformed("body or xref section extends past the last startxref").offset(cursor),
            );
        }
        self.gap(cursor, self.marker, &mut orphans)?;
        Ok(orphans)
    }

    /// One warning per gap; the number of bodies outside sections is at most `Limits::entries`.
    fn gap(
        &mut self,
        start: usize,
        end: usize,
        orphans: &mut BTreeMap<ObjId, usize>,
    ) -> Result<(), Error> {
        let bytes = self.bytes.clone();
        let gap = bytes.get(start..end).unwrap_or_default();
        let Some(garbage) = garbage(gap) else {
            return Ok(());
        };
        let mut bodies = 0usize;
        for (at, id) in headers(gap, garbage) {
            orphans.entry(id).or_insert(start + at);
            if orphans.len() > self.limits.entries {
                return Err(limit("too many bodies outside xref sections").offset(start + at));
            }
            bodies += 1;
        }
        let text = if bodies == 0 {
            String::from("bytes outside bodies and xref sections skipped")
        } else {
            format!(
                "bytes outside bodies and xref sections skipped; N G obj headers in them: {bodies}, such bodies are not indexed"
            )
        };
        self.warnings
            .push(Warning::new("pdf.gap", text).at(None, start + garbage));
        Ok(())
    }
}

/// The end of the run of white space and comments from `from`, not past `end`.
fn skip_blank(bytes: &[u8], from: usize, end: usize) -> usize {
    let mut at = from;
    loop {
        at = skip_whitespace(bytes, at).min(end);
        if at >= end || bytes.get(at) != Some(&b'%') {
            return at;
        }
        at = bytes
            .get(at..end)
            .and_then(|rest| rest.iter().position(|byte| matches!(byte, b'\r' | b'\n')))
            .map_or(end, |eol| at + eol);
    }
}

/// The value is a dictionary with `/Type /Catalog` (§7.7.2).
fn is_catalog(body: &Body) -> bool {
    matches!(body, Body::Object(Object::Dict(dict)) if direct_name(dict, b"Type", b"Catalog"))
}

fn overlap() -> Error {
    malformed("bodies and xref sections overlap")
}

/// A new section of the chain cannot start inside an already read part.
fn inside(extents: &BTreeMap<usize, usize>, offset: usize) -> Result<(), Error> {
    match extents.range(..=offset).next_back() {
        Some((_, &end)) if offset < end => Err(overlap().offset(offset)),
        _ => Ok(()),
    }
}

/// The part `start..end` does not cover the read ones; otherwise a refusal, and the part is
/// remembered.
fn cover(extents: &mut BTreeMap<usize, usize>, start: usize, end: usize) -> Result<(), Error> {
    inside(extents, start)?;
    if extents.range(start..end.max(start)).next().is_some() {
        return Err(overlap().offset(start));
    }
    extents.insert(start, end);
    Ok(())
}

fn encrypted() -> Error {
    Error::new(ErrorKind::Encrypted, "encrypted PDF is not supported")
}

/// An external structural stream is a refusal.
fn external(dict: &Dict) -> Result<(), Error> {
    if [&b"F"[..], b"FFilter", b"FDecodeParms"]
        .into_iter()
        .any(|key| dict.contains_key(key))
    {
        return Err(unsupported("external structural stream"));
    }
    Ok(())
}

/// The header `%PDF-M.m` from byte 0. Outside the list 1.0…1.7, 2.0 — `pdf.header`. The start of
/// `%PDF-`: in the first `window` bytes of the file (T4), otherwise the file is not PDF.
fn signature(bytes: &[u8], window: usize) -> Result<usize, Error> {
    const MAGIC: &[u8] = b"%PDF-";
    let end = window.saturating_add(MAGIC.len() - 1).min(bytes.len());
    bytes
        .get(..end)
        .unwrap_or_default()
        .windows(MAGIC.len())
        .position(|window| window == MAGIC)
        .ok_or_else(|| malformed("no %PDF- header at the start of the file").offset(0))
}

fn header(bytes: &[u8], warnings: &mut Vec<Warning>) -> Result<Version, Error> {
    let missing = || malformed("no %PDF- header at the start of the file").offset(0);
    let rest = bytes.strip_prefix(b"%PDF-").ok_or_else(missing)?;
    let major_len = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let minor = rest
        .get(major_len..)
        .and_then(|rest| rest.strip_prefix(b"."))
        .ok_or_else(missing)?;
    let minor_len = minor
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let number =
        |digits: &[u8]| -> Option<u8> { std::str::from_utf8(digits).ok()?.parse::<u8>().ok() };
    let (Some(major), Some(minor)) = (
        rest.get(..major_len).and_then(number),
        minor.get(..minor_len).and_then(number),
    ) else {
        return Err(missing());
    };
    let version = Version { major, minor };
    let known = (major == 1 && minor <= 7 && minor_len == 1 && major_len == 1)
        || (major == 2 && minor == 0 && minor_len == 1 && major_len == 1);
    if !known {
        warnings.push(
            Warning::new(
                "pdf.header",
                format!("PDF header {major}.{minor} is outside the list 1.0–1.7, 2.0"),
            )
            .at(None, 0),
        );
    }
    Ok(version)
}

/// The last `startxref` with a number and the xref offset. No `%%EOF` after it or garbage after
/// `%%EOF` — `pdf.eof`.
fn tail(bytes: &[u8], warnings: &mut Vec<Warning>) -> Result<(usize, usize), Error> {
    const WORD: &[u8] = b"startxref";
    let mut search = bytes.len();
    loop {
        let found = bytes
            .get(..search)
            .unwrap_or_default()
            .windows(WORD.len())
            .rposition(|window| window == WORD)
            .ok_or_else(|| malformed("missing startxref"))?;
        search = found + WORD.len() - 1;
        let before_ok = found == 0 || bytes.get(found - 1).is_some_and(|byte| boundary(*byte));
        let after = skip_whitespace(bytes, found + WORD.len());
        if !before_ok || after == found + WORD.len() {
            continue;
        }
        let digits = bytes
            .get(after..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let end = after + digits;
        if digits == 0 || bytes.get(end).is_some_and(|byte| !boundary(*byte)) {
            continue;
        }
        let offset = std::str::from_utf8(bytes.get(after..end).unwrap_or_default())
            .ok()
            .and_then(|text| text.parse::<usize>().ok())
            .ok_or_else(|| malformed("invalid xref offset").offset(after))?;
        let rest = bytes.get(skip_whitespace(bytes, end)..).unwrap_or_default();
        let eof = rest
            .strip_prefix(b"%%EOF")
            .is_some_and(|after| after.iter().all(|byte| whitespace(*byte)));
        if !eof {
            warnings.push(
                Warning::new("pdf.eof", "no %%EOF after startxref or bytes after %%EOF")
                    .at(None, end),
            );
        }
        return Ok((offset, found));
    }
}

/// Entries of one section. The stream number of a section and an entry at the start of any section
/// of the chain are service ones. In a hybrid section `f` does not hide a live entry of the other
/// part (§7.5.8.4).
fn combine(section: &Section, starts: &BTreeSet<usize>) -> Result<BTreeMap<u32, Kind>, Error> {
    let own = section.stream.as_ref().map(|(id, _)| id.num);
    let classify = |number: u32, raw: Raw| match raw {
        Raw::Free { r#gen } => Kind::Free(r#gen),
        Raw::Zero { r#gen } => Kind::Zero(r#gen),
        Raw::Direct { r#gen, .. } if own == Some(number) => Kind::Service(r#gen),
        Raw::Packed { .. } if own == Some(number) => Kind::Service(0),
        Raw::Direct { offset, r#gen } if starts.contains(&offset) => Kind::Service(r#gen),
        raw => Kind::Live(raw),
    };
    let mut kinds = BTreeMap::new();
    for (&number, &raw) in section.table.iter().flat_map(|part| &part.entries) {
        kinds.insert(number, classify(number, raw));
    }
    let stream = section.stream.iter().flat_map(|(_, part)| &part.entries);
    for (&number, &raw) in stream {
        let kind = classify(number, raw);
        match kinds.entry(number) {
            Slot::Vacant(slot) => {
                slot.insert(kind);
            }
            Slot::Occupied(mut slot) => {
                let merged = match (*slot.get(), kind) {
                    (table, stream) if table == stream => table,
                    (Kind::Free(_), other) | (other, Kind::Free(_)) => other,
                    (Kind::Zero(_), other) | (other, Kind::Zero(_)) => other,
                    _ => {
                        return Err(malformed(format!(
                            "conflict between the table and /XRefStm for object {number}"
                        )));
                    }
                };
                slot.insert(merged);
            }
        }
    }
    Ok(kinds)
}

/// The entry of a number as the section `view` sees it together with the older ones.
fn lookup(history: &History, view: usize, number: u32) -> Option<Kind> {
    let versions = history.get(&number)?;
    let at = versions.partition_point(|(section, _)| *section < view);
    versions.get(at).map(|(_, kind)| *kind)
}

fn container_offset(history: &History, view: usize, stream: u32) -> Option<usize> {
    match lookup(history, view, stream) {
        Some(Kind::Live(Raw::Direct { offset, .. })) => Some(offset),
        _ => None,
    }
}

/// The start of garbage in a gap: everything except white space, comments and `startxref` with a
/// number.
fn garbage(gap: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        at = skip_whitespace(gap, at);
        match gap.get(at) {
            None => return None,
            Some(b'%') => {
                at += gap
                    .get(at..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|byte| **byte != b'\r' && **byte != b'\n')
                    .count();
            }
            Some(_) if keyword_at(gap, at, b"startxref") => {
                let number = skip_whitespace(gap, at + b"startxref".len());
                let digits = gap
                    .get(number..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|byte| byte.is_ascii_digit())
                    .count();
                if digits == 0
                    || number == at + b"startxref".len()
                    || gap
                        .get(number + digits)
                        .is_some_and(|byte| !boundary(*byte))
                {
                    return Some(at);
                }
                at = number + digits;
            }
            Some(_) => return Some(at),
        }
    }
}

/// `N G obj` headers in the garbage from `from`: bodies without an entry.
fn headers(gap: &[u8], from: usize) -> impl Iterator<Item = (usize, ObjId)> + '_ {
    (from..gap.len()).filter_map(move |at| {
        let starts = gap.get(at).is_some_and(u8::is_ascii_digit)
            && (at == 0 || gap.get(at - 1).is_some_and(|byte| boundary(*byte)));
        if starts {
            header_at(gap, at).map(|id| (at, id))
        } else {
            None
        }
    })
}

fn header_at(gap: &[u8], at: usize) -> Option<ObjId> {
    let number_len = gap
        .get(at..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let space = at + number_len;
    let generation = skip_whitespace(gap, space);
    if generation == space {
        return None;
    }
    let generation_len = gap
        .get(generation..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let after = generation + generation_len;
    let keyword = skip_whitespace(gap, after);
    if generation_len == 0 || keyword == after || !keyword_at(gap, keyword, b"obj") {
        return None;
    }
    let number = std::str::from_utf8(gap.get(at..space)?)
        .ok()?
        .parse::<u32>()
        .ok()?;
    let generation = std::str::from_utf8(gap.get(generation..after)?)
        .ok()?
        .parse::<u16>()
        .ok()?;
    Some(ObjId::new(number, generation))
}

mod rebuild;

#[cfg(test)]
mod tests;
