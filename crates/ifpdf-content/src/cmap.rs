//! Type0 CMap (brief S1-41, R1, R2, R13): the predefined CMaps from the Adobe `cmap-resources` blob
//! (release 20171205, with which the gs 10.08.0 tables matched entirely, `measurements.md`, 'Step
//! 2.1') and CMap streams share one parser.
//!
//! The division of a string into codes follows ISO 32000-1 §9.7.6.2 (a match with a codespace range
//! is byte by byte) and §9.7.6.3 (an invalid code: a is the length of the shortest range, b is the
//! longest partial match, on a tie the shortest range; a code with no mapping is a notdef entry,
//! otherwise CID 0). Where the standard is silent, as gs does (measurement 2.1): a later entry wins
//! over an earlier one; a range `lo…hi` is a rectangle (each byte within its own limits, the CID is
//! the number in the rectangle, the last byte fastest); `/WMode` comes from the body of the CMap
//! and is not inherited from `usecmap`. gs reads codes longer than 4 bytes (a violation of
//! §9.7.6.2); we read up to 8 bytes the same way, with a note; for longer ones the entry is
//! dropped.
//!
//! The index of entries is sorted pieces without overlaps, searched by bisection (R13); a range is
//! stored as a range. The base of `usecmap` is a shared `Arc`.
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};

use ifpdf_model::Warning;

/// Longest code length, in bytes (gs reads longer ones too; the standard allows up to 4).
pub(crate) const MAX_CODE: usize = 8;
/// Limit on the number of codespace ranges (the 141 Adobe CMaps have at most 5 with the base).
pub(crate) const MAX_SPACES: usize = 64;
/// Limit on rectangles where more than the last byte changes and which cannot be split into rows
/// (Adobe has 0): CID entries and notdef entries each have their own, over the whole chain of bases
/// (diff review of part 2, M1: the code lookup goes along the chain).
pub(crate) const MAX_WIDE: usize = 64;
/// Depth of `usecmap` (Adobe has at most 2).
pub(crate) const MAX_DEPTH: usize = 8;
/// Limit on the CID and notdef entries of one CMap body (diff review of part 2, Zh2): Adobe's
/// largest is `UniCNS-UTF8-H` with 18 569 entry lines; the headroom is 56×. The index is built
/// fully before the count in `held`; the limit holds the build memory (~220 MB per 1 million
/// entries, review measurement).
pub const MAX_RECORDS: usize = 1 << 20;
/// Lines of one rectangle that are expanded into one-dimensional pieces.
const SPLIT_ROWS: u64 = 256;
/// Lines of all rectangles of a CMap that are expanded into pieces (beyond that, a linear search).
const SPLIT_BUDGET: u64 = 1 << 16;

/// Blob of the predefined CMaps: brotli of the concatenation of the files; the order and the sums
/// are in `index.txt`.
static BLOB: &[u8] = include_bytes!("../cmaps/cmaps.br");
/// 'name offset length SHA-256' per file.
static INDEX: &str = include_str!("../cmaps/index.txt");

/// What the code of a string gave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// A valid code with a CID entry.
    Mapped,
    /// A valid code with a notdef entry.
    Notdef,
    /// A valid code with no entries: CID 0.
    Unmapped,
    /// An invalid code (§9.7.6.3): a notdef entry or CID 0.
    Invalid,
    /// An incomplete last code: CID 0, as gs does (`research/25` §12.4, measurement e10).
    Partial,
}

/// The code of a string after the CMap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Decoded {
    /// The value of the code (big-endian).
    pub(crate) code: u64,
    /// The length of the code in bytes of the string.
    pub(crate) len: usize,
    pub(crate) cid: u32,
    pub(crate) kind: Kind,
    /// gs may divide or map differently (measurement S1-41, step 2.1): a code with no entries and
    /// an invalid code, except where the measurement gave the same as the standard.
    pub(crate) gs_differs: bool,
}

/// Codespace range: the length and the limits of each byte.
#[derive(Clone, Copy, Debug)]
struct Space {
    len: usize,
    lo: [u8; MAX_CODE],
    hi: [u8; MAX_CODE],
}

impl Space {
    /// How many of the first bytes of `bytes` lie within the limits (up to the length of the
    /// range).
    fn prefix(&self, bytes: &[u8]) -> usize {
        bytes
            .iter()
            .take(self.len)
            .zip(self.lo.iter().zip(&self.hi))
            .take_while(|&(&b, (&lo, &hi))| lo <= b && b <= hi)
            .count()
    }
}

/// A rectangle where more than the last byte changes: searched by linear search.
#[derive(Clone, Debug)]
struct Wide {
    seq: u32,
    len: usize,
    /// The code limits as a number (big-endian, `len` bytes): byte `k` has shift `8·(len−1−k)`.
    lo: u64,
    hi: u64,
    cid: u64,
}

impl Wide {
    /// The number of the code in the rectangle.
    fn get(&self, len: usize, code: u64) -> Option<u64> {
        if len != self.len {
            return None;
        }
        let mut index = 0u64;
        let mut shift = 8 * len.min(MAX_CODE);
        while shift > 0 {
            shift -= 8;
            let byte = |v: u64| (v >> shift) & 0xFF;
            let (b, lo, hi) = (byte(code), byte(self.lo), byte(self.hi));
            if b < lo || b > hi {
                return None;
            }
            index = index * (hi - lo + 1) + (b - lo);
        }
        Some(index)
    }
}

/// The CMap entries (CID or notdef) with the rule 'a later one wins'.
#[derive(Clone, Debug, Default)]
struct Table {
    /// The start of a one-dimensional range (the key is the length and the code) and its CID.
    starts: Vec<(u128, u64, u32)>,
    /// Pieces `[first, last]` → the number of the range in `starts`, ascending, without overlaps.
    pieces: Vec<(u128, u128, u32)>,
    wide: Vec<Wide>,
    /// notdef entries: the whole range is one CID (§9.7.6.3), without a shift by the code.
    same: bool,
}

/// Code key: the length in the high bits, the value in the low 64.
fn key(len: usize, code: u64) -> u128 {
    (len as u128) << 64 | u128::from(code)
}

impl Table {
    /// Entries `(seq, len, lo, hi, cid)` in file order.
    fn new(records: Vec<Record>, same: bool) -> Result<Table, String> {
        let mut runs: Vec<(u32, u128, u128, u64)> = Vec::new();
        let mut wide = Vec::new();
        let mut budget = SPLIT_BUDGET;
        for r in records {
            let n = r.len;
            let (Some((&lo_last, lo_head)), Some((&hi_last, hi_head))) = (
                r.lo.get(..n).and_then(<[u8]>::split_last),
                r.hi.get(..n).and_then(<[u8]>::split_last),
            ) else {
                continue;
            };
            let last = n - 1;
            let fixed = lo_head == hi_head;
            let width = u64::from(hi_last - lo_last) + 1;
            let rows: u64 = lo_head
                .iter()
                .zip(hi_head)
                .map(|(&l, &h)| u64::from(h - l) + 1)
                .try_fold(1u64, |acc, v| acc.checked_mul(v))
                .unwrap_or(u64::MAX);
            if fixed || (rows <= SPLIT_ROWS && rows <= budget) {
                if !fixed {
                    budget -= rows;
                }
                // The lines of a rectangle are one-dimensional pieces: line number × width.
                let mut prefix = r.lo;
                for row in 0..rows {
                    let head = value(prefix.get(..last).unwrap_or_default()) << 8;
                    let (a, b) = (head | u64::from(lo_last), head | u64::from(hi_last));
                    let cid = if same { r.cid } else { r.cid + row * width };
                    runs.push((r.seq, key(n, a), key(n, b), cid));
                    // The next prefix: the low byte of the prefix changes fastest.
                    for (p, (&l, &h)) in prefix
                        .iter_mut()
                        .zip(r.lo.iter().zip(&r.hi))
                        .take(last)
                        .rev()
                    {
                        if *p < h {
                            *p += 1;
                            break;
                        }
                        *p = l;
                    }
                }
            } else {
                if wide.len() >= MAX_WIDE {
                    return Err(format!(
                        "more than {MAX_WIDE} CMap ranges that change more than the last byte"
                    ));
                }
                wide.push(Wide {
                    seq: r.seq,
                    len: n,
                    lo: (value(lo_head) << 8) | u64::from(lo_last),
                    hi: (value(hi_head) << 8) | u64::from(hi_last),
                    cid: r.cid,
                });
            }
        }
        // 'A later one wins': from the end, a piece goes to the first one that covers it.
        let mut covered: BTreeMap<u128, u128> = BTreeMap::new();
        let mut starts = Vec::with_capacity(runs.len());
        let mut pieces = Vec::new();
        for &(seq, a, b, cid) in runs.iter().rev() {
            let mut overlap: Vec<(u128, u128)> = Vec::new();
            if let Some((&s, &e)) = covered.range(..a).next_back()
                && e >= a
            {
                overlap.push((s, e));
            }
            overlap.extend(covered.range(a..=b).map(|(&s, &e)| (s, e)));
            let index = starts.len() as u32;
            let mut cursor = a;
            let mut used = false;
            for &(s, e) in &overlap {
                if s > cursor {
                    pieces.push((cursor, s - 1, index));
                    used = true;
                }
                cursor = cursor.max(e.saturating_add(1));
            }
            if cursor <= b {
                pieces.push((cursor, b, index));
                used = true;
            }
            let lo = overlap.first().map_or(a, |&(s, _)| s.min(a));
            let hi = overlap.last().map_or(b, |&(_, e)| e.max(b));
            for (s, _) in &overlap {
                covered.remove(s);
            }
            covered.insert(lo, hi);
            if used {
                starts.push((a, cid, seq));
            }
        }
        pieces.sort_unstable_by_key(|p| p.0);
        Ok(Table {
            starts,
            pieces,
            wide,
            same,
        })
    }

    /// The CID of a code and the number of the entry.
    fn get(&self, len: usize, code: u64) -> Option<(u64, u32)> {
        let k = key(len, code);
        let mut found = None;
        let at = self.pieces.partition_point(|p| p.0 <= k);
        if let Some(&(_, last, index)) = at.checked_sub(1).and_then(|i| self.pieces.get(i))
            && k <= last
            && let Some(&(start, cid, seq)) = self.starts.get(index as usize)
        {
            let shift = if self.same { 0 } else { (k - start) as u64 };
            found = Some((cid + shift, seq));
        }
        for w in &self.wide {
            if found.is_some_and(|(_, seq)| seq > w.seq) {
                continue;
            }
            if let Some(index) = w.get(len, code) {
                let shift = if self.same { 0 } else { index };
                // An 8-byte code: the number up to 2⁶⁴ − 1; a CID beyond `u32` is CID 0
                // (`decoded`).
                found = Some((w.cid.saturating_add(shift), w.seq));
            }
        }
        found
    }

    fn weight(&self) -> usize {
        std::mem::size_of::<(u128, u64, u32)>() * self.starts.len()
            + std::mem::size_of::<(u128, u128, u32)>() * self.pieces.len()
            + std::mem::size_of::<Wide>() * self.wide.len()
    }

    fn len(&self) -> usize {
        self.starts.len() + self.wide.len()
    }
}

/// A number from the bytes of a code (big-endian).
fn value(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, b| acc << 8 | u64::from(*b))
}

/// An entry of a range in file order.
#[derive(Clone, Copy, Debug)]
struct Record {
    seq: u32,
    len: usize,
    lo: [u8; MAX_CODE],
    hi: [u8; MAX_CODE],
    cid: u64,
}

/// A parsed CMap.
#[derive(Debug)]
pub struct CMap {
    /// `/WMode` of the body (0 is horizontal).
    pub(crate) wmode: u8,
    /// The codespace ranges of the base and its own.
    spaces: Vec<Space>,
    /// The lengths of the codespace ranges ascending, without repeats.
    lens: Vec<usize>,
    cids: Table,
    notdefs: Table,
    base: Option<Arc<CMap>>,
    /// The number of 'wide' CID and notdef rectangles: its own and of all bases.
    wide: [usize; 2],
    /// The notes of the parse (dropped entries, violations), without repeats.
    pub(crate) notes: Vec<String>,
}

impl CMap {
    /// The next code of the string `bytes` (non-empty).
    pub(crate) fn decode(&self, bytes: &[u8]) -> Decoded {
        self.decode_with(bytes, true)
    }

    /// The same; `partial = false` is the A6 rollback of the brief: without the partial match of
    /// §9.7.6.3 b) (an invalid code is always the length of the shortest range).
    fn decode_with(&self, bytes: &[u8], partial: bool) -> Decoded {
        let avail = bytes.len();
        // §9.7.6.2: the first byte goes with the 1-byte ranges, then 2 bytes with the 2-byte ones,
        // and so on.
        for &n in &self.lens {
            let Some(head) = bytes.get(..n) else {
                break;
            };
            if self
                .spaces
                .iter()
                .any(|s| s.len == n && s.prefix(bytes) == n)
            {
                let code = value(head);
                return match self.cid(n, code) {
                    Some(cid) => self.decoded(code, n, cid, Kind::Mapped, false),
                    None => match self.notdef(n, code) {
                        Some(cid) => self.decoded(code, n, cid, Kind::Notdef, false),
                        // gs divides a code with no entry differently (byte by byte and so on) only
                        // for a multi-byte code with different code lengths; a 1-byte one (`05 41
                        // 80`, measurement 2.1) and a single code length are as the standard (diff
                        // review of part 2, M2).
                        None => {
                            let differs = n > 1 && self.lens.len() > 1;
                            self.decoded(code, n, 0, Kind::Unmapped, differs)
                        }
                    },
                };
            }
        }
        // §9.7.6.3: an invalid code is a partial match.
        let Some(&first) = bytes.first() else {
            return Decoded {
                code: 0,
                len: 0,
                cid: 0,
                kind: Kind::Partial,
                gs_differs: false,
            };
        };
        let matched = self
            .spaces
            .iter()
            .filter(|s| s.lo[0] <= first && first <= s.hi[0]);
        let mut best: Option<(usize, usize)> = None;
        let mut last = None;
        for s in matched {
            let p = s.prefix(bytes);
            best = match best {
                Some((bp, bl)) if bp > p || (bp == p && bl <= s.len) => Some((bp, bl)),
                _ => Some((p, s.len)),
            };
            last = Some(s.len);
        }
        let n = match best {
            Some((_, len)) if partial => len,
            _ => self.lens.first().copied().unwrap_or(1),
        };
        let Some(head) = bytes.get(..n) else {
            return Decoded {
                code: value(bytes),
                len: avail,
                cid: 0,
                kind: Kind::Partial,
                gs_differs: false,
            };
        };
        let code = value(head);
        let notdef = self.notdef(n, code);
        // gs goes from the entries (measurement 2.1): an entry of a code of any length applies
        // outside the codespace ranges too; without entries, with a 1-byte range it goes one byte
        // at a time, otherwise by the length of the last range in order with the same first byte.
        // The measurement gave the same as the standard only here: there are no entries and the
        // length is the same, or the code is under a notdef entry.
        let mapped = self.lens.iter().any(|&k| {
            bytes
                .get(..k)
                .is_some_and(|h| self.cid(k, value(h)).is_some())
        });
        let same_len = match best {
            None => true,
            Some(_) => self.lens.first() != Some(&1) && last == Some(n),
        };
        let gs_same = !mapped && (notdef.is_some() || same_len);
        self.decoded(code, n, notdef.unwrap_or(0), Kind::Invalid, !gs_same)
    }

    /// A CID beyond `u32` is CID 0.
    fn decoded(&self, code: u64, len: usize, cid: u64, kind: Kind, gs_differs: bool) -> Decoded {
        Decoded {
            code,
            len,
            cid: u32::try_from(cid).unwrap_or(0),
            kind,
            gs_differs,
        }
    }

    fn cid(&self, len: usize, code: u64) -> Option<u64> {
        match self.cids.get(len, code) {
            Some((cid, _)) => Some(cid),
            None => self.base.as_ref()?.cid(len, code),
        }
    }

    fn notdef(&self, len: usize, code: u64) -> Option<u64> {
        match self.notdefs.get(len, code) {
            Some((cid, _)) => Some(cid),
            None => self.base.as_ref()?.notdef(len, code),
        }
    }

    /// The bytes of its own indexes for `Spent::held` (the base separately, once).
    pub(crate) fn weight(&self) -> usize {
        64 + self.cids.weight()
            + self.notdefs.weight()
            + std::mem::size_of::<Space>() * self.spaces.len()
            + self.notes.iter().map(|n| 32 + n.len()).sum::<usize>()
    }

    /// The numbers of entries: CID ranges (after merging) and notdef, for tests.
    #[doc(hidden)]
    pub fn counts(&self) -> (usize, usize) {
        (self.cids.len(), self.notdefs.len())
    }

    /// The CID of the whole code `bytes` (for tests): `None` means it is not one code or not
    /// mapped.
    #[doc(hidden)]
    pub fn lookup(&self, bytes: &[u8]) -> Option<(u32, usize)> {
        let d = self.decode(bytes);
        matches!(d.kind, Kind::Mapped | Kind::Notdef).then_some((d.cid, d.len))
    }

    /// `/WMode` of the body.
    #[doc(hidden)]
    pub fn wmode(&self) -> u8 {
        self.wmode
    }

    /// The CID of the code `bytes` by a CID entry (with the `usecmap` base), without codespace
    /// ranges and notdef entries: the Uni-CMap inversion for the CID font substitution (brief
    /// S1-41, R7).
    #[doc(hidden)]
    pub fn mapped(&self, bytes: &[u8]) -> Option<u32> {
        if !(1..=MAX_CODE).contains(&bytes.len()) {
            return None;
        }
        self.cid(bytes.len(), value(bytes))
            .and_then(|cid| u32::try_from(cid).ok())
    }

    /// The notdef entry of a code of length `len` (with the base): a CID without a glyph in the
    /// CIDFont (§9.7.6.3, paragraph 1; brief S1-41, R2).
    pub fn notdef_of(&self, len: usize, code: u64) -> Option<u32> {
        self.notdef(len, code)
            .and_then(|cid| u32::try_from(cid).ok())
    }
}

/// `/ToUnicode` of a font (ISO 32000-2 §9.10.3). Two readings of one stream:
/// - [`ToUnicode::get`], for choosing the glyph that substitutes a non-embedded CID font (brief
///   S1-41, R7; gs measurement, `measurements.md`, 'Step 3.2'): a destination of 1–2 bytes is
///   Unicode (the value); for a longer one (a surrogate pair, several characters) gs finds no
///   glyph (GID 0); a `bfrange` string grows as a number, with carry;
/// - [`ToUnicode::text`], for text extraction (brief S1-77, decisions 2 and 5): a destination of
///   2–512 bytes, even, is UTF-16BE; a `bfrange` string grows byte by byte without carry; broken
///   destinations and ranges are read as gs 10.08 (research/34 §2.1), with a `pdf.gs_reading`
///   warning per kind (`warnings`).
///
/// Only `bfchar`/`bfrange` are read; a repeated code is a later entry. Ranges are stored as
/// ranges, so the stored entries are bounded by the stream.
#[derive(Debug, Default)]
pub struct ToUnicode {
    /// The entries of `get`.
    subst: Spans<Subst>,
    /// The entries of `text`.
    text: Spans<Dest>,
    /// The `pdf.gs_reading` warnings of the load, at most one per kind, without an object.
    warnings: Vec<Warning>,
}

/// An entry of `get`: the value of its first code, and whether it grows over the range.
#[derive(Clone, Copy, Debug)]
struct Subst {
    base: Option<u32>,
    grows: bool,
}

/// An entry of `text`.
#[derive(Debug)]
enum Dest {
    /// The scalars of one code, and whether a lone surrogate gave U+FFFD.
    Fixed(Box<[char]>, bool),
    /// The stored bytes of a `bfrange` string (or one-element array) destination; the code at
    /// offset d from the first one adds the bytes of d, aligned at the low end, each modulo 256.
    /// An odd count (3, from gs's reading) gives the first byte as a unit of its own.
    Grow(Box<[u8]>),
}

/// Entries of ranges of code keys with the rule 'a later one wins', as [`Table`].
#[derive(Debug)]
struct Spans<T> {
    /// The first code key of an entry and its value.
    starts: Vec<(u128, T)>,
    /// Pieces `[first, last]` → the number of the entry in `starts`, ascending, without overlaps.
    pieces: Vec<(u128, u128, u32)>,
}

impl<T> Default for Spans<T> {
    fn default() -> Self {
        Spans {
            starts: Vec::new(),
            pieces: Vec::new(),
        }
    }
}

impl<T> Spans<T> {
    /// Entries `(first, last, value)` in file order.
    fn new(runs: Vec<(u128, u128, T)>) -> Spans<T> {
        let mut covered: BTreeMap<u128, u128> = BTreeMap::new();
        let mut starts = Vec::new();
        let mut pieces = Vec::new();
        for (a, b, value) in runs.into_iter().rev() {
            let mut overlap: Vec<(u128, u128)> = Vec::new();
            if let Some((&s, &e)) = covered.range(..a).next_back()
                && e >= a
            {
                overlap.push((s, e));
            }
            overlap.extend(covered.range(a..=b).map(|(&s, &e)| (s, e)));
            let index = starts.len() as u32;
            let mut cursor = a;
            let mut used = false;
            for &(s, e) in &overlap {
                if s > cursor {
                    pieces.push((cursor, s - 1, index));
                    used = true;
                }
                cursor = cursor.max(e.saturating_add(1));
            }
            if cursor <= b {
                pieces.push((cursor, b, index));
                used = true;
            }
            let lo = overlap.first().map_or(a, |&(s, _)| s.min(a));
            let hi = overlap.last().map_or(b, |&(_, e)| e.max(b));
            for (s, _) in &overlap {
                covered.remove(s);
            }
            covered.insert(lo, hi);
            if used {
                starts.push((a, value));
            }
        }
        pieces.sort_unstable_by_key(|p| p.0);
        Spans { starts, pieces }
    }

    /// The entry of a code key and the offset of the key from the entry's first code.
    fn get(&self, k: u128) -> Option<(u64, &T)> {
        let at = self.pieces.partition_point(|p| p.0 <= k);
        let &(_, last, index) = at.checked_sub(1).and_then(|i| self.pieces.get(i))?;
        if k > last {
            return None;
        }
        let (start, value) = self.starts.get(index as usize)?;
        Some(((k - start) as u64, value))
    }

    /// The codes covered.
    fn codes(&self) -> usize {
        self.pieces
            .iter()
            .map(|&(a, b, _)| usize::try_from(b - a + 1).unwrap_or(usize::MAX))
            .fold(0usize, usize::saturating_add)
    }

    fn weight(&self, each: impl Fn(&T) -> usize) -> usize {
        self.starts
            .iter()
            .map(|(_, v)| std::mem::size_of::<(u128, T)>() + each(v))
            .sum::<usize>()
            + self.pieces.len() * std::mem::size_of::<(u128, u128, u32)>()
    }
}

impl ToUnicode {
    /// The destination of the code `code` of length `len` for the CID substitution: `None` means
    /// no entry; `Some(None)` an entry longer than two bytes; `Some(Some(u))` a Unicode value.
    pub fn get(&self, len: usize, code: u64) -> Option<Option<u32>> {
        let (offset, entry) = self.subst.get(key(len, code))?;
        Some(entry.base.map(|u| {
            if entry.grows {
                u.saturating_add(u32::try_from(offset).unwrap_or(u32::MAX))
            } else {
                u
            }
        }))
    }

    /// The Unicode scalars of the code `code` of length `len` for text extraction, appended to
    /// `out`. `None` means no entry (the code goes on down the chain of §9.10.2); `Some(true)`
    /// means a lone surrogate was written as U+FFFD (brief S1-77, D3).
    pub fn text(&self, len: usize, code: u64, out: &mut Vec<char>) -> Option<bool> {
        let (offset, entry) = self.text.get(key(len, code))?;
        Some(match entry {
            Dest::Fixed(chars, replaced) => {
                out.extend_from_slice(chars);
                *replaced
            }
            Dest::Grow(bytes) => {
                let mut grown = bytes.to_vec();
                for (b, d) in grown.iter_mut().rev().zip(offset.to_le_bytes()) {
                    *b = b.wrapping_add(d);
                }
                scalars(&units(&grown), out)
            }
        })
    }

    /// The first code, as its value and length, whose destination of [`ToUnicode::text`] is the one
    /// scalar `c`: shorter codes first, then by value; a code inside a growing range counts.
    pub fn find(&self, c: char) -> Option<(u64, usize)> {
        self.text.pieces.iter().find_map(|&(first, last, index)| {
            let (start, dest) = self.text.starts.get(index as usize)?;
            let at = match dest {
                Dest::Fixed(chars, replaced) => (!replaced && **chars == [c]).then_some(first),
                Dest::Grow(bytes) => {
                    let least = first - start;
                    let offset = least + grown_offset(bytes, least, c)?;
                    (offset <= last - start).then_some(start + offset)
                }
            }?;
            Some((at as u64, (at >> 64) as usize))
        })
    }

    /// The `pdf.gs_reading` warnings of the load: one per kind of broken destination or range,
    /// without an object (the caller knows the stream).
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// The bytes of the entries for `Spent::held`.
    pub fn weight(&self) -> usize {
        64 + self.subst.weight(|_| 0)
            + self.text.weight(|d| match d {
                Dest::Fixed(chars, _) => chars.len() * std::mem::size_of::<char>(),
                Dest::Grow(bytes) => bytes.len(),
            })
            + self
                .warnings
                .iter()
                .map(|w| std::mem::size_of::<Warning>() + w.text.len())
                .sum::<usize>()
    }

    /// Codes with an entry of `get`.
    pub fn len(&self) -> usize {
        self.subst.codes()
    }

    /// No entries of `get`.
    pub fn is_empty(&self) -> bool {
        self.subst.pieces.is_empty()
    }
}

/// The destination of `bfchar`/`bfrange`: 1–2 bytes are Unicode, otherwise none.
fn unit(dest: &[u8]) -> Option<u32> {
    match dest {
        [a] => Some(u32::from(*a)),
        [a, b] => Some(u32::from(*a) << 8 | u32::from(*b)),
        _ => None,
    }
}

/// UTF-16 units of stored bytes: pairs, big-endian; an odd count gives the first byte as a unit
/// of its own (one byte, today's meaning; three bytes, gs's 0x00hh, research/34 §2.1g).
fn units(bytes: &[u8]) -> Vec<u16> {
    let (head, pairs) = if bytes.len() % 2 == 1 {
        bytes.split_at(1)
    } else {
        bytes.split_at(0)
    };
    head.iter()
        .map(|&b| u16::from(b))
        .chain(
            pairs
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&p| u16::from_be_bytes(p)),
        )
        .collect()
}

/// How far past the offset `least` a growing destination of `bytes` first is the one scalar `c`:
/// the offset's bytes are added at the low end, each modulo 256, so the answer repeats with the
/// period of the destination's length. `None`: no offset gives it.
fn grown_offset(bytes: &[u8], least: u128, c: char) -> Option<u128> {
    let mut pair = [0; 2];
    let mut wanted = Vec::with_capacity(4);
    for unit in c.encode_utf16(&mut pair) {
        wanted.extend_from_slice(&unit.to_be_bytes());
    }
    // One stored byte is a unit of its own ([`units`]).
    if let ([_], [0, low]) = (bytes, wanted.as_slice()) {
        wanted = vec![*low];
    }
    if wanted.len() != bytes.len() {
        return None;
    }
    let offset = wanted.iter().zip(bytes).fold(0u128, |offset, (w, b)| {
        offset << 8 | u128::from(w.wrapping_sub(*b))
    });
    let period = 1u128 << (8 * bytes.len());
    Some((offset + period - least % period) % period)
}

/// Unicode scalars of UTF-16 units (§9.10.3): a surrogate pair is one scalar, a lone surrogate
/// U+FFFD; `true` when one was replaced.
fn scalars(units: &[u16], out: &mut Vec<char>) -> bool {
    let mut replaced = false;
    for c in char::decode_utf16(units.iter().copied()) {
        out.push(c.unwrap_or_else(|_| {
            replaced = true;
            char::REPLACEMENT_CHARACTER
        }));
    }
    replaced
}

/// A kind of broken destination or range, read as gs with a `pdf.gs_reading` warning (brief
/// S1-77, decisions 2, 5 and 14).
#[derive(Clone, Copy, Debug)]
enum Broken {
    /// D5: an empty destination.
    Empty,
    /// D6: a destination of an odd length of 3 bytes or more.
    Odd,
    /// A destination over 512 bytes.
    Long,
    /// A `bfrange` string range past the bound of §9.10.3.
    Bound,
    /// A `bfrange` whose first code is above its last, or whose array has other than
    /// srcCode2 − srcCode1 + 1 elements.
    Shape,
    /// A `bfrange` destination, or an item of its destination array, that is a name (brief S1-168,
    /// D4, measure `s1168_syn`, `tu_range`): skipped, as gs does.
    Name,
}

const KINDS: [Broken; 6] = [
    Broken::Empty,
    Broken::Odd,
    Broken::Long,
    Broken::Bound,
    Broken::Shape,
    Broken::Name,
];

/// The count and the first code of each kind.
#[derive(Debug, Default)]
struct Tally([(usize, Vec<u8>); 6]);

impl Tally {
    fn add(&mut self, kind: Broken, code: &[u8]) {
        if let Some((count, first)) = self.0.get_mut(kind as usize) {
            if *count == 0 {
                *first = code.to_vec();
            }
            *count += 1;
        }
    }

    fn warnings(&self) -> Vec<Warning> {
        KINDS
            .iter()
            .zip(&self.0)
            .filter(|(_, (count, _))| *count > 0)
            .map(|(&kind, (count, first))| {
                let code: String = first.iter().map(|b| format!("{b:02X}")).collect();
                let (what, standard, taken) = match kind {
                    Broken::Empty => (
                        "empty destination",
                        "an empty string maps to nothing",
                        "the empty string is no object and its block is re-paired from its end",
                    ),
                    Broken::Odd => (
                        "destination of an odd length of 3 bytes or more",
                        "UTF-16BE, an even length",
                        "the bytes folded into 32 bits by groups of four from the end",
                    ),
                    Broken::Long => (
                        "destination over 512 bytes",
                        "at most 512 bytes",
                        "the bytes folded into 32 bits by groups of four from the end",
                    ),
                    Broken::Bound => (
                        "bfrange string range past the bound",
                        "the last byte at most 255 - (srcCode2 - srcCode1)",
                        "each byte grows without carry, modulo 256",
                    ),
                    Broken::Shape => (
                        "bfrange range of undefined shape",
                        "srcCode1 at most srcCode2 and an array of srcCode2 - srcCode1 + 1 strings",
                        "a one-element array grows like a string, other ranges apply in part or not at all",
                    ),
                    Broken::Name => (
                        "bfrange destination is a name (or an item of its array)",
                        "a string or an array of strings",
                        "skipped, as gs does: its codes have no text",
                    ),
                };
                Warning {
                    code: "pdf.gs_reading",
                    text: format!(
                        "ToUnicode: {count} {what}, the first at code <{code}>; standard \
                         (ISO 32000-2 §9.10.3): {standard}; read as Ghostscript 10.08: {taken}"
                    ),
                    object: None,
                    offset: None,
                }
            })
            .collect()
    }
}

/// The items of a destination array: a string, or `None` for a name (brief S1-168, D4).
type Items = Vec<Option<Vec<u8>>>;

/// An object of a `bfchar`/`bfrange` block for `text`, after empty strings drop out.
#[derive(Debug)]
enum Obj {
    Hex(Vec<u8>),
    /// The non-empty strings of an array (`None`: a name item, skipped, brief S1-168, D4), and
    /// whether it held anything else.
    Array(Items, bool),
    /// A name (brief S1-168, D4).
    Name,
    Other,
}

/// One 32-bit number of a broken destination (research/34 §2.1b–c): bytes grouped by four from
/// the end, the groups added modulo 2³² (`bfchar`) or OR-ed (`bfrange`); the stored bytes by the
/// value: 2 up to 0xFFFF, 3 up to 0xFFFFFF, else 4.
fn fold(bytes: &[u8], sum: bool) -> Vec<u8> {
    let mut v = 0u32;
    for group in bytes.rchunks(4) {
        let g = group.iter().fold(0u32, |acc, &b| acc << 8 | u32::from(b));
        v = if sum { v.wrapping_add(g) } else { v | g };
    }
    let size = if v <= 0xFFFF {
        2
    } else if v <= 0xFF_FFFF {
        3
    } else {
        4
    };
    v.to_be_bytes().get(4 - size..).unwrap_or_default().to_vec()
}

/// The stored bytes of a destination: valid ones as they are (one byte as a 16-bit unit), broken
/// ones by gs's folding, counted in `tally`.
fn stored(dest: &[u8], sum: bool, code: &[u8], tally: &mut Tally) -> Vec<u8> {
    if let [b] = dest {
        return vec![0, *b];
    }
    match dest.len() {
        n if n > 512 => {
            tally.add(Broken::Long, code);
            fold(dest, sum)
        }
        n if n % 2 == 1 => {
            tally.add(Broken::Odd, code);
            fold(dest, sum)
        }
        _ => dest.to_vec(),
    }
}

fn fixed(bytes: &[u8]) -> Dest {
    let mut chars = Vec::new();
    let replaced = scalars(&units(bytes), &mut chars);
    Dest::Fixed(chars.into_boxed_slice(), replaced)
}

/// The `text` entries of one block (research/34 §2.1e–f): the objects are taken in pairs or
/// triples from the end of the block; leftover objects at its start are dropped; `bfchar` with
/// an odd count applies nothing.
fn block(
    objs: &[Obj],
    range: bool,
    tally: &mut Tally,
    runs: &mut Vec<(u128, u128, Dest)>,
) -> Result<(), String> {
    let codes = |o: &Obj| match o {
        Obj::Hex(h) if (1..=MAX_CODE).contains(&h.len()) => Some(h.clone()),
        _ => None,
    };
    if !range {
        if objs.len() % 2 == 1 {
            return Ok(());
        }
        for [c, d] in objs.as_chunks::<2>().0 {
            if let Obj::Hex(dest) = d
                && let Some(code) = codes(c)
            {
                let bytes = stored(dest, true, &code, tally);
                let k = key(code.len(), value(&code));
                runs.push((k, k, fixed(&bytes)));
            }
        }
    } else {
        let skip = objs.len() % 3;
        for [o0, o1, o2] in objs.get(skip..).unwrap_or_default().as_chunks::<3>().0 {
            let (Some(lo), Some(hi)) = (codes(o0), codes(o1)) else {
                continue;
            };
            if lo.len() != hi.len() {
                continue;
            }
            let (a, b) = (value(&lo), value(&hi));
            let (ka, kb) = (key(lo.len(), a), key(lo.len(), b));
            if list_names(o2) {
                tally.add(Broken::Name, &lo);
            }
            let string = match o2 {
                Obj::Hex(dest) => Some(dest),
                Obj::Array(list, false) if list.len() == 1 => {
                    // A reversed range is counted once, below.
                    if a < b {
                        tally.add(Broken::Shape, &lo);
                    }
                    list.first().and_then(Option::as_ref)
                }
                Obj::Array(list, false) => {
                    let m = u128::from(b.saturating_sub(a)) + 1;
                    let n = list.len() as u128;
                    if n != m || b < a {
                        tally.add(Broken::Shape, &lo);
                    }
                    if b <= a || n + 1 < m {
                        continue;
                    }
                    for (i, dest) in list.iter().enumerate().take(m.min(n) as usize) {
                        // A name item: its code has no text, the next items keep their codes.
                        let Some(dest) = dest else {
                            continue;
                        };
                        let bytes = stored(dest, false, &lo, tally);
                        let k = key(lo.len(), a + i as u64);
                        runs.push((k, k, fixed(&bytes)));
                    }
                    None
                }
                // An array holding another non-string (`Obj::Array(_, true)`) cannot reach this
                // reading today: `load_tounicode` refuses the whole map first. Skipping only
                // that range is kept for when the load does the same (gs: `TO MEASURE`). A name
                // destination falls back for every code of the range (brief S1-168, D4).
                _ => None,
            };
            let Some(dest) = string else {
                continue;
            };
            if a > b {
                tally.add(Broken::Shape, &lo);
                continue;
            }
            let bytes = stored(dest, false, &lo, tally);
            let last = bytes.last().copied().map_or(0, u64::from);
            if b - a > 255 - last.min(255) && matches!(o2, Obj::Hex(_)) {
                tally.add(Broken::Bound, &lo);
            }
            runs.push((ka, kb, Dest::Grow(bytes.into_boxed_slice())));
        }
    }
    if runs.len() > MAX_RECORDS {
        return Err(format!("more than {MAX_RECORDS} ToUnicode entries"));
    }
    Ok(())
}

/// A `bfrange` destination that is a name, or an array with a name item (brief S1-168, D4).
fn list_names(o: &Obj) -> bool {
    match o {
        Obj::Name => true,
        Obj::Array(list, false) => list.iter().any(Option::is_none),
        _ => false,
    }
}

/// The `text` entries and warnings of a ToUnicode stream (research/34 §2.1).
fn text_entries(data: &[u8]) -> Result<(Spans<Dest>, Vec<Warning>), String> {
    let mut lex = Lexer { data, at: 0 };
    let mut tally = Tally::default();
    let mut runs: Vec<(u128, u128, Dest)> = Vec::new();
    while let Some(tok) = lex.next()? {
        let (end, range): (&[u8], bool) = match tok {
            Tok::Word(b"beginbfchar") => (b"endbfchar", false),
            Tok::Word(b"beginbfrange") => (b"endbfrange", true),
            _ => continue,
        };
        let mut objs: Vec<Obj> = Vec::new();
        // The array being read: its strings (`None`: a name item), whether it held anything else,
        // its depth.
        let mut array: Option<(Items, bool, usize)> = None;
        // The last two strings of the block, for the code that a warning names.
        let mut last: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
        while let Some(t) = lex.next()? {
            match (&mut array, t) {
                (Some((list, bad, depth)), t) => match t {
                    Tok::Hex(h) if *depth == 1 => {
                        if h.is_empty() {
                            tally.add(Broken::Empty, &last[0]);
                        } else {
                            list.push(Some(h));
                        }
                    }
                    Tok::Name(_) if *depth == 1 => list.push(None),
                    Tok::Word(b"[") => {
                        *depth += 1;
                        *bad = true;
                    }
                    Tok::Word(b"]") if *depth > 1 => *depth -= 1,
                    Tok::Word(b"]") => {
                        let (list, bad, _) = array.take().unwrap_or_default();
                        objs.push(Obj::Array(list, bad));
                    }
                    _ => *bad = true,
                },
                (None, Tok::Word(w)) if w == end => break,
                (None, Tok::Hex(h)) if h.is_empty() => tally.add(Broken::Empty, &last[1]),
                (None, Tok::Hex(h)) => {
                    last = [std::mem::take(&mut last[1]), h.clone()];
                    objs.push(Obj::Hex(h));
                }
                (None, Tok::Word(b"[")) => array = Some((Vec::new(), false, 1)),
                (None, Tok::Name(_)) => objs.push(Obj::Name),
                (None, _) => objs.push(Obj::Other),
            }
            if objs.len() > 3 * MAX_RECORDS + 2 {
                return Err(format!("more than {MAX_RECORDS} ToUnicode entries"));
            }
        }
        block(&objs, range, &mut tally, &mut runs)?;
    }
    Ok((Spans::new(runs), tally.warnings()))
}

/// Parse `/ToUnicode` (`bfchar`, `bfrange` with a string or array destination): the entries of
/// `get` (for a string, the value of the range grows, as in a CID range) and of `text`. More than
/// [`MAX_RECORDS`] entries is an error.
pub fn load_tounicode(data: &[u8]) -> Result<ToUnicode, String> {
    let mut lex = Lexer { data, at: 0 };
    let mut runs: Vec<(u128, u128, Subst)> = Vec::new();
    let mut count = 0usize;
    let mut put = |runs: &mut Vec<(u128, u128, Subst)>, len: usize, a: u64, b: u64, entry| {
        count = count
            .saturating_add(usize::try_from(b - a).unwrap_or(usize::MAX))
            .saturating_add(1);
        if count > MAX_RECORDS {
            return Err(format!("more than {MAX_RECORDS} ToUnicode entries"));
        }
        runs.push((key(len, a), key(len, b), entry));
        Ok(())
    };
    while let Some(tok) = lex.next()? {
        let Tok::Word(word) = tok else {
            continue;
        };
        let (end, range): (&[u8], bool) = match word {
            b"beginbfchar" => (b"endbfchar", false),
            b"beginbfrange" => (b"endbfrange", true),
            _ => continue,
        };
        let mut items: Vec<Tok<'_>> = Vec::with_capacity(3);
        // The destination array being read; `None` items are names (brief S1-168, D4).
        let mut array: Option<Items> = None;
        loop {
            let Some(t) = lex.next()? else {
                return Err("truncated in the middle of a ToUnicode section".into());
            };
            if array.is_none() && t == Tok::Word(end) {
                break;
            }
            match (&mut array, t) {
                (Some(list), Tok::Hex(h)) => list.push(Some(h)),
                // A name item: its code is skipped, as gs does (brief S1-168, D4, measure
                // `s1168_syn`, `tu_range`); any other non-string refuses the map.
                (Some(list), Tok::Name(_)) => list.push(None),
                (Some(list), Tok::Word(b"]")) => {
                    let list = std::mem::take(list);
                    array = None;
                    if let [Tok::Hex(lo), Tok::Hex(hi)] = items.as_slice()
                        && lo.len() == hi.len()
                        && (1..=MAX_CODE).contains(&lo.len())
                    {
                        let (a, b) = (value(lo), value(hi));
                        for (k, dest) in list.iter().enumerate() {
                            let code = a.saturating_add(k as u64);
                            if code > b {
                                break;
                            }
                            let Some(dest) = dest else {
                                continue;
                            };
                            let entry = Subst {
                                base: unit(dest),
                                grows: false,
                            };
                            put(&mut runs, lo.len(), code, code, entry)?;
                        }
                    }
                    items.clear();
                }
                (Some(_), _) => return Err("a ToUnicode array holds a non-string".into()),
                (None, Tok::Word(b"[")) if range && items.len() == 2 => {
                    array = Some(Vec::new());
                }
                (None, t @ Tok::Hex(_)) => {
                    items.push(t);
                    let need = if range { 3 } else { 2 };
                    if items.len() == need {
                        match items.as_slice() {
                            [Tok::Hex(code), Tok::Hex(dest)]
                                if (1..=MAX_CODE).contains(&code.len()) =>
                            {
                                let c = value(code);
                                let entry = Subst {
                                    base: unit(dest),
                                    grows: false,
                                };
                                put(&mut runs, code.len(), c, c, entry)?;
                            }
                            [Tok::Hex(lo), Tok::Hex(hi), Tok::Hex(dest)]
                                if lo.len() == hi.len() && (1..=MAX_CODE).contains(&lo.len()) =>
                            {
                                let (a, b) = (value(lo), value(hi));
                                if b >= a && b - a >= MAX_RECORDS as u64 {
                                    return Err(format!(
                                        "more than {MAX_RECORDS} ToUnicode entries"
                                    ));
                                }
                                if b >= a {
                                    let entry = Subst {
                                        base: unit(dest),
                                        grows: true,
                                    };
                                    put(&mut runs, lo.len(), a, b, entry)?;
                                }
                            }
                            _ => {}
                        }
                        items.clear();
                    }
                }
                (None, _) => items.clear(),
            }
        }
    }
    let (text, warnings) = text_entries(data)?;
    Ok(ToUnicode {
        subst: Spans::new(runs),
        text,
        warnings,
    })
}

/// A token of the CMap parse.
#[derive(Clone, Debug, PartialEq)]
enum Tok<'a> {
    Name(&'a [u8]),
    Hex(Vec<u8>),
    Str,
    Int(i64),
    Word(&'a [u8]),
    Open,
}

fn is_white(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0)
}

fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// The tokens of the PostScript subset of a CMap; an error is an unclosed string or invalid hex.
struct Lexer<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Lexer<'a> {
    fn next(&mut self) -> Result<Option<Tok<'a>>, String> {
        let d = self.data;
        let at = |i: usize| d.get(i).copied();
        let word = |b: u8| !is_white(b) && !is_delim(b);
        loop {
            while at(self.at).is_some_and(is_white) {
                self.at += 1;
            }
            if at(self.at) == Some(b'%') {
                while at(self.at).is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
                continue;
            }
            break;
        }
        let Some(c) = at(self.at) else {
            return Ok(None);
        };
        match c {
            b'(' => {
                let mut depth = 0usize;
                while let Some(b) = at(self.at) {
                    match b {
                        b'\\' => self.at += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                self.at += 1;
                                return Ok(Some(Tok::Str));
                            }
                        }
                        _ => {}
                    }
                    self.at += 1;
                }
                Err("unclosed string".into())
            }
            b'<' if at(self.at + 1) == Some(b'<') => {
                self.at += 2;
                Ok(Some(Tok::Open))
            }
            b'>' if at(self.at + 1) == Some(b'>') => {
                self.at += 2;
                Ok(Some(Tok::Word(b">>")))
            }
            b'<' => {
                let start = self.at + 1;
                let rest = d.get(start..).unwrap_or_default();
                let Some(end) = rest.iter().position(|&b| b == b'>') else {
                    return Err("unclosed hexadecimal string".into());
                };
                let mut digits = Vec::with_capacity(end);
                for &b in rest.iter().take(end) {
                    if is_white(b) {
                        continue;
                    }
                    match (b as char).to_digit(16) {
                        Some(v) => digits.push(v as u8),
                        None => return Err("invalid hexadecimal string".into()),
                    }
                }
                if digits.len() % 2 == 1 {
                    digits.push(0);
                }
                self.at = start + end + 1;
                Ok(Some(Tok::Hex(
                    digits
                        .chunks(2)
                        .map(|p| p.iter().fold(0u8, |acc, &v| acc << 4 | v))
                        .collect(),
                )))
            }
            b'[' | b']' | b'{' | b'}' | b')' | b'>' => {
                let start = self.at;
                self.at += 1;
                Ok(Some(Tok::Word(d.get(start..self.at).unwrap_or_default())))
            }
            b'/' => {
                let start = self.at + 1;
                self.at = start;
                while at(self.at).is_some_and(word) {
                    self.at += 1;
                }
                Ok(Some(Tok::Name(d.get(start..self.at).unwrap_or_default())))
            }
            _ => {
                let start = self.at;
                while at(self.at).is_some_and(word) {
                    self.at += 1;
                }
                let text = d.get(start..self.at).unwrap_or_default();
                Ok(Some(
                    match std::str::from_utf8(text).ok().and_then(|s| s.parse().ok()) {
                        Some(v) => Tok::Int(v),
                        None => Tok::Word(text),
                    },
                ))
            }
        }
    }
}

/// The parsed body of a CMap before the indexes are built.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    wmode: u8,
    usecmap: Option<Vec<u8>>,
    spaces: Vec<Space>,
    cids: Vec<Record>,
    notdefs: Vec<Record>,
    dropped: BTreeMap<&'static str, usize>,
    long: bool,
}

impl Parsed {
    /// The name of the `usecmap` base of the body.
    pub(crate) fn usecmap(&self) -> Option<&[u8]> {
        self.usecmap.as_deref()
    }
}

/// A section of entries: the end, the kind (0 is codespace ranges, 1 is CID, 2 is notdef), the
/// number of tokens.
fn section(word: &[u8]) -> Option<(&'static [u8], u8, usize)> {
    Some(match word {
        b"begincodespacerange" => (b"endcodespacerange", 0, 2),
        b"begincidrange" => (b"endcidrange", 1, 3),
        b"begincidchar" => (b"endcidchar", 1, 2),
        b"beginnotdefrange" => (b"endnotdefrange", 2, 3),
        b"beginnotdefchar" => (b"endnotdefchar", 2, 2),
        _ => return None,
    })
}

fn parse(data: &[u8]) -> Result<Parsed, String> {
    let mut lex = Lexer { data, at: 0 };
    let mut out = Parsed::default();
    let mut prev: Vec<Tok<'_>> = Vec::new();
    let mut seq = 0u32;
    while let Some(tok) = lex.next()? {
        if let Tok::Word(word) = tok {
            if let Some((end, kind, arity)) = section(word) {
                let mut buf: Vec<Tok<'_>> = Vec::with_capacity(3);
                loop {
                    let Some(t) = lex.next()? else {
                        return Err("truncated in the middle of a section".into());
                    };
                    if t == Tok::Word(end) {
                        break;
                    }
                    match t {
                        Tok::Hex(_) | Tok::Int(_) => buf.push(t),
                        _ => return Err(
                            "a record section holds something that is neither a code nor a number"
                                .into(),
                        ),
                    }
                    if buf.len() == arity {
                        let items = std::mem::take(&mut buf);
                        seq = seq.saturating_add(1);
                        record(&mut out, kind, items, seq)?;
                    }
                }
                prev.clear();
                continue;
            }
            match word {
                b"beginbfchar" | b"beginbfrange" => {
                    let end: &[u8] = if word == b"beginbfchar" {
                        b"endbfchar"
                    } else {
                        b"endbfrange"
                    };
                    loop {
                        match lex.next()? {
                            None => return Err("truncated in the middle of a section".into()),
                            Some(Tok::Word(w)) if w == end => break,
                            Some(_) => {}
                        }
                    }
                    prev.clear();
                    continue;
                }
                b"usecmap" => {
                    if let Some(Tok::Name(name)) = prev.last() {
                        out.usecmap = Some(name.to_vec());
                    }
                }
                b"def" => {
                    if let [.., Tok::Name(key), value] = prev.as_slice()
                        && *key == b"WMode"
                        && let Tok::Int(v) = value
                    {
                        out.wmode = u8::from(*v == 1);
                    }
                }
                _ => {}
            }
        }
        prev.push(tok);
        if prev.len() > 2 {
            prev.remove(0);
        }
    }
    Ok(out)
}

/// An entry of a section: a codespace range or a range; an invalid one is dropped with a count.
fn record(out: &mut Parsed, kind: u8, items: Vec<Tok<'_>>, seq: u32) -> Result<(), String> {
    let hex = |t: &Tok<'_>| match t {
        Tok::Hex(h) => Some(h.clone()),
        _ => None,
    };
    let (lo, hi, cid) = match (kind, items.as_slice()) {
        (0, [a, b]) => (hex(a), hex(b), Some(0)),
        (_, [a, b, Tok::Int(c)]) => (hex(a), hex(b), Some(*c)),
        (_, [a, Tok::Int(c)]) => (hex(a), hex(a), Some(*c)),
        _ => (None, None, None),
    };
    let (Some(lo), Some(hi), Some(cid)) = (lo, hi, cid) else {
        *out.dropped.entry("not a code and a number").or_default() += 1;
        return Ok(());
    };
    if lo.len() != hi.len() || lo.is_empty() {
        *out.dropped
            .entry("lo and hi of different lengths")
            .or_default() += 1;
        return Ok(());
    }
    if lo.len() > MAX_CODE {
        *out.dropped.entry("code longer than 8 bytes").or_default() += 1;
        return Ok(());
    }
    if lo.iter().zip(&hi).any(|(a, b)| a > b) {
        *out.dropped.entry("lo > hi").or_default() += 1;
        return Ok(());
    }
    if !(0..=i64::from(u32::MAX)).contains(&cid) {
        *out.dropped.entry("CID outside 0…2³² − 1").or_default() += 1;
        return Ok(());
    }
    if lo.len() > 4 {
        out.long = true;
    }
    let n = lo.len();
    let mut a = [0u8; MAX_CODE];
    let mut b = [0u8; MAX_CODE];
    for (x, &y) in a.iter_mut().zip(&lo) {
        *x = y;
    }
    for (x, &y) in b.iter_mut().zip(&hi) {
        *x = y;
    }
    match kind {
        0 => {
            if out.spaces.len() >= MAX_SPACES {
                return Err(format!("more than {MAX_SPACES} code spaces"));
            }
            out.spaces.push(Space {
                len: n,
                lo: a,
                hi: b,
            });
        }
        _ => {
            if out.cids.len() + out.notdefs.len() >= MAX_RECORDS {
                return Err(format!("more than {MAX_RECORDS} CMap entries"));
            }
            let r = Record {
                seq,
                len: n,
                lo: a,
                hi: b,
                cid: cid as u64,
            };
            if kind == 1 {
                out.cids.push(r);
            } else {
                out.notdefs.push(r);
            }
        }
    }
    Ok(())
}

/// Parse the body of a CMap stream; the base (`usecmap` of the body or `/UseCMap` of the
/// dictionary) is looked up by the caller, then [`assemble`].
pub(crate) fn parse_body(data: &[u8]) -> Result<Parsed, String> {
    parse(data)
}

/// A CMap from the parsed body and the base.
pub(crate) fn assemble(parsed: Parsed, base: Option<Arc<CMap>>) -> Result<CMap, String> {
    let mut spaces: Vec<Space> = base.as_ref().map(|b| b.spaces.clone()).unwrap_or_default();
    spaces.extend(parsed.spaces.iter().copied());
    if spaces.len() > MAX_SPACES {
        return Err(format!("more than {MAX_SPACES} code spaces"));
    }
    if spaces.is_empty() {
        return Err("no code space".into());
    }
    let mut lens: Vec<usize> = spaces.iter().map(|s| s.len).collect();
    lens.sort_unstable();
    lens.dedup();
    let mut notes = Vec::new();
    for (why, count) in &parsed.dropped {
        notes.push(format!("CMap entries dropped ({why}): {count}"));
    }
    if parsed.long {
        notes.push(
            "CMap codes longer than 4 bytes (a violation of ISO 32000-1 §9.7.6.2): read, as gs does".into(),
        );
    }
    let cids = Table::new(parsed.cids, false)?;
    let notdefs = Table::new(parsed.notdefs, true)?;
    let below = base.as_ref().map_or([0, 0], |b| b.wide);
    let wide = [below[0] + cids.wide.len(), below[1] + notdefs.wide.len()];
    if wide.iter().any(|&n| n > MAX_WIDE) {
        return Err(format!(
            "more than {MAX_WIDE} CMap ranges that change more than the last byte, together with the base"
        ));
    }
    Ok(CMap {
        wmode: parsed.wmode,
        spaces,
        lens,
        cids,
        notdefs,
        base,
        wide,
        notes,
    })
}

/// Unpack the blob `compressed` into exactly `expected` bytes; otherwise an error, not a panic.
#[doc(hidden)]
pub fn unpack(compressed: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected);
    let reader = brotli_decompressor::Decompressor::new(compressed, 4096);
    reader
        .take(expected as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("CMap blob did not decompress: {e}"))?;
    if out.len() != expected {
        return Err(format!(
            "CMap blob: {} bytes instead of {expected}",
            out.len()
        ));
    }
    Ok(out)
}

/// The lines of the index: name, offset, length, SHA-256.
#[doc(hidden)]
pub fn index() -> impl Iterator<Item = (&'static str, usize, usize, &'static str)> {
    INDEX.lines().filter_map(|line| {
        let mut parts = line.split(' ');
        let name = parts.next()?;
        let at = parts.next()?.parse().ok()?;
        let len = parts.next()?.parse().ok()?;
        let sum = parts.next()?;
        Some((name, at, len, sum))
    })
}

/// The compressed blob (the tests check the size threshold and corrupt a copy).
#[doc(hidden)]
pub fn compressed() -> &'static [u8] {
    BLOB
}

/// The unpacked blob: once per process.
#[doc(hidden)]
pub fn blob() -> Result<&'static [u8], String> {
    static UNPACKED: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    UNPACKED
        .get_or_init(|| {
            let total = index().map(|(_, at, len, _)| at + len).max().unwrap_or(0);
            unpack(BLOB, total)
        })
        .as_deref()
        .map_err(Clone::clone)
}

/// The bytes of a CMap file by name.
fn file(name: &[u8]) -> Option<Result<&'static [u8], String>> {
    let (_, at, len, _) = index().find(|(n, ..)| n.as_bytes() == name)?;
    Some(blob().and_then(|b| {
        b.get(at..at + len)
            .ok_or_else(|| "CMap index beyond the blob".to_string())
    }))
}

/// `Identity-H`, `Identity-V` as built-in text (diff review of part 2, Zh1): the base of `usecmap`
/// and `/UseCMap` (ISO 32000-1, Table 118: predefined; Table 120: 'the name of a predefined CMap'),
/// 2 bytes, CID = code; `-V` is `/WMode 1`. The path of the font's `/Encoding /Identity-H|V` does
/// not take them: there the CID is two bytes of the string.
fn identity(name: &[u8]) -> Option<&'static [u8]> {
    match name {
        b"Identity-H" => Some(
            b"1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              1 begincidrange <0000> <FFFF> 0 endcidrange\n",
        ),
        b"Identity-V" => Some(
            b"/WMode 1 def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              1 begincidrange <0000> <FFFF> 0 endcidrange\n",
        ),
        _ => None,
    }
}

/// D3 of brief S1-168 (measure `s1168_cmap`, `docs/tasks/S1-168/measurements.md`): the Type 0
/// `/Encoding` names outside ISO 32000-2 Table 116 that gs 10.08 reads exactly as `Identity-H`,
/// silently, at 72 and 300 ppi, on codes below 0x0100, at or above it and `<FFFF>`. Every other
/// unknown name keeps its refusal (`Adobe-CNS1-8`, `Adobe-Identity-0`, `Identity` and the `-UCS2`
/// names are drawn otherwise by gs).
const READ_AS_IDENTITY_H: [&str; 24] = [
    "Adobe-CNS1-0",
    "Adobe-CNS1-1",
    "Adobe-CNS1-2",
    "Adobe-CNS1-3",
    "Adobe-CNS1-4",
    "Adobe-CNS1-5",
    "Adobe-CNS1-6",
    "Adobe-CNS1-7",
    "Adobe-GB1-0",
    "Adobe-GB1-1",
    "Adobe-GB1-2",
    "Adobe-GB1-3",
    "Adobe-GB1-4",
    "Adobe-GB1-5",
    "Adobe-Japan1-0",
    "Adobe-Japan1-1",
    "Adobe-Japan1-2",
    "Adobe-Japan1-3",
    "Adobe-Japan1-4",
    "Adobe-Japan1-5",
    "Adobe-Japan1-6",
    "Adobe-Korea1-0",
    "Adobe-Korea1-1",
    "Adobe-Korea1-2",
];

/// An unknown Type 0 `/Encoding` name that is read as `Identity-H`, as gs does (brief S1-168,
/// D3).
pub(crate) fn read_as_identity_h(name: &[u8]) -> bool {
    READ_AS_IDENTITY_H.iter().any(|n| n.as_bytes() == name)
}

/// A predefined CMap by name: once per process. `None` means the name is not among the 141 and not
/// `Identity-H`/`-V`.
pub(crate) fn predefined(name: &[u8]) -> Option<Result<Arc<CMap>, String>> {
    predefined_at(name, 0)
}

fn predefined_at(name: &[u8], depth: usize) -> Option<Result<Arc<CMap>, String>> {
    type Cache = Mutex<BTreeMap<Vec<u8>, Result<Arc<CMap>, String>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(found) = cache.lock().ok()?.get(name) {
        return Some(found.clone());
    }
    let data = match identity(name) {
        Some(data) => data,
        None => match file(name)? {
            Ok(data) => data,
            Err(e) => return Some(Err(e)),
        },
    };
    let built = (|| {
        let parsed = parse(data)?;
        let base = match &parsed.usecmap {
            Some(base) if depth < MAX_DEPTH => match predefined_at(base, depth + 1) {
                Some(found) => Some(found?),
                None => return Err(format!("usecmap /{}: no such CMap", lossy(base))),
            },
            Some(_) => return Err("usecmap deeper than 8".into()),
            None => None,
        };
        assemble(parsed, base).map(Arc::new)
    })();
    // The parse ran without a lock: another thread may have been first, so its `Arc` is taken.
    match cache.lock() {
        Ok(mut cache) => Some(cache.entry(name.to_vec()).or_insert(built).clone()),
        Err(_) => Some(built),
    }
}

/// A parsed predefined CMap (tests).
#[doc(hidden)]
pub fn load_predefined(name: &str) -> Option<Result<Arc<CMap>, String>> {
    predefined(name.as_bytes())
}

/// Parse the CMap stream `data` with a base by name (tests, R13 bombs).
#[doc(hidden)]
pub fn load_stream(data: &[u8]) -> Result<CMap, String> {
    let parsed = parse(data)?;
    let base = match &parsed.usecmap {
        Some(name) => match predefined(name) {
            Some(found) => Some(found?),
            None => return Err(format!("usecmap /{}: no such CMap", lossy(name))),
        },
        None => None,
    };
    assemble(parsed, base)
}

/// The division of a string into codes (tests, R13 bombs): CIDs and code lengths.
#[doc(hidden)]
pub fn split(cmap: &CMap, bytes: &[u8]) -> Vec<(u32, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|r| !r.is_empty()) {
        let d = cmap.decode(rest);
        out.push((d.cid, d.len));
        at += d.len.max(1);
    }
    out
}

fn lossy(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

#[cfg(test)]
mod tests;
