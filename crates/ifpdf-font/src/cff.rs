//! CFF (бриф S1-18, Р5; research/25 §4.4): границы до FreeType, единичная
//! FontMatrix в Top DICT, голый CFF из OpenType.
//!
//! Вставка FontMatrix: Top DICT INDEX собирается заново, все смещения в
//! переписанных словарях — 5-байтовые (оператор 29), поэтому длина нового Top
//! DICT от значений смещений не зависит. Абсолютные смещения сдвигаются на
//! разницу длины Top DICT INDEX: `CharStrings`, `Private`, `charset` > 2,
//! `Encoding` > 1, `FDSelect`; `charset` 0–2 и `Encoding` 0–1 — встроенные
//! таблицы (`src/cff/cffload.c` FreeType). FDArray собирается заново в конце
//! программы со сдвинутыми `Private` своих словарей; FontMatrix подшрифтов не
//! трогается (research/25 §18.4). `Subrs` отсчитывается от Private и не
//! меняется. CFF2 и несколько шрифтов — `Later`; смещение внутрь заголовка,
//! Name, Top DICT, String или Global Subr INDEX — `Broken`.

use crate::bytes::{be, byte, slice};
use crate::program::{DEFAULT_MATRIX, Fault};

const BAD_INDEX: Fault = Fault::Broken("CFF: INDEX past the end of the program");
const BAD_DICT: Fault = Fault::Broken("CFF: broken DICT");

/// INDEX: конец и элементы (абсолютные диапазоны).
pub(crate) struct Index {
    pub end: usize,
    pub items: Vec<(usize, usize)>,
}

/// INDEX с проверкой: `offSize` 1–4, смещения не убывают, конец в программе.
pub(crate) fn read_index(data: &[u8], pos: usize) -> Result<Index, Fault> {
    let count = be(data, pos, 2).ok_or(BAD_INDEX)?;
    if count == 0 {
        return Ok(Index {
            end: pos + 2,
            items: Vec::new(),
        });
    }
    let off_size = usize::from(byte(data, pos + 2).ok_or(BAD_INDEX)?);
    if !(1..=4).contains(&off_size) {
        return Err(Fault::Broken("CFF: INDEX offSize outside 1–4"));
    }
    let table = pos + 3;
    let table_len = (count + 1).checked_mul(off_size).ok_or(BAD_INDEX)?;
    if table + table_len > data.len() {
        return Err(BAD_INDEX);
    }
    let base = table + table_len - 1;
    let mut items = Vec::with_capacity(count);
    let mut prev = be(data, table, off_size).ok_or(BAD_INDEX)?;
    if prev < 1 {
        return Err(Fault::Broken("CFF: INDEX offset is less than 1"));
    }
    for i in 1..=count {
        let off = be(data, table + i * off_size, off_size).ok_or(BAD_INDEX)?;
        if off < prev {
            return Err(Fault::Broken("CFF: INDEX offsets decrease"));
        }
        items.push((base + prev, base + off));
        prev = off;
    }
    let end = base + prev;
    if end > data.len() {
        return Err(BAD_INDEX);
    }
    Ok(Index { end, items })
}

/// Операнд DICT: значение и диапазон сырых байтов.
#[derive(Clone, Debug)]
pub(crate) struct Operand {
    pub value: f64,
    pub raw: (usize, usize),
}

/// Запись DICT: оператор (`12 x` — 1200 + x), операнды, диапазон оператора.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub op: u16,
    pub operands: Vec<Operand>,
    pub op_raw: (usize, usize),
}

/// Вещественный операнд (оператор 30): nibble-запись; `i` — первый байт после 30.
fn real(data: &[u8], mut i: usize, end: usize) -> Result<(f64, usize), Fault> {
    let mut text = String::new();
    loop {
        if i >= end {
            return Err(BAD_DICT);
        }
        let b = byte(data, i).ok_or(BAD_DICT)?;
        i += 1;
        for nibble in [b >> 4, b & 0xF] {
            match nibble {
                0..=9 => text.push(char::from(b'0' + nibble)),
                0xA => text.push('.'),
                0xB => text.push('E'),
                0xC => text.push_str("E-"),
                0xE => text.push('-'),
                0xF => return Ok((text.parse::<f64>().unwrap_or(0.0), i)),
                _ => return Err(BAD_DICT),
            }
        }
    }
}

/// Разбор DICT в `data[start..end]`.
pub(crate) fn parse_dict(data: &[u8], start: usize, end: usize) -> Result<Vec<Entry>, Fault> {
    if end > data.len() || start > end {
        return Err(BAD_DICT);
    }
    let at = |i: usize| {
        if i < end {
            byte(data, i).ok_or(BAD_DICT)
        } else {
            Err(BAD_DICT)
        }
    };
    let mut out = Vec::new();
    let mut operands = Vec::new();
    let mut i = start;
    while i < end {
        let b0 = at(i)?;
        let begin = i;
        let value = match b0 {
            0..=11 | 13..=21 => {
                out.push(Entry {
                    op: u16::from(b0),
                    operands: std::mem::take(&mut operands),
                    op_raw: (i, i + 1),
                });
                i += 1;
                continue;
            }
            12 => {
                let b1 = at(i + 1)?;
                out.push(Entry {
                    op: 1200 + u16::from(b1),
                    operands: std::mem::take(&mut operands),
                    op_raw: (i, i + 2),
                });
                i += 2;
                continue;
            }
            28 => {
                let v = i16::from_be_bytes([at(i + 1)?, at(i + 2)?]);
                i += 3;
                f64::from(v)
            }
            29 => {
                let v = i32::from_be_bytes([at(i + 1)?, at(i + 2)?, at(i + 3)?, at(i + 4)?]);
                i += 5;
                f64::from(v)
            }
            30 => {
                let (v, next) = real(data, i + 1, end)?;
                i = next;
                v
            }
            32..=246 => {
                i += 1;
                f64::from(i32::from(b0) - 139)
            }
            247..=254 => {
                let b1 = i32::from(at(i + 1)?);
                i += 2;
                let b0 = i32::from(b0);
                f64::from(if b0 <= 250 {
                    (b0 - 247) * 256 + b1 + 108
                } else {
                    -(b0 - 251) * 256 - b1 - 108
                })
            }
            _ => return Err(BAD_DICT),
        };
        operands.push(Operand {
            value,
            raw: (begin, i),
        });
        if operands.len() > 48 {
            return Err(BAD_DICT);
        }
    }
    Ok(out)
}

/// 5-байтовое целое (оператор 29).
fn int5(v: isize) -> Result<[u8; 5], Fault> {
    let v = i32::try_from(v).map_err(|_| Fault::Broken("CFF: offset is greater than 2³¹"))?;
    let b = v.to_be_bytes();
    Ok([29, b[0], b[1], b[2], b[3]])
}

/// INDEX из элементов (offSize — наименьший достаточный).
pub(crate) fn build_index(items: &[Vec<u8>]) -> Vec<u8> {
    if items.is_empty() {
        return vec![0, 0];
    }
    let total: usize = items.iter().map(Vec::len).sum::<usize>() + 1;
    let size: usize = match total {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    };
    let mut out = Vec::with_capacity(3 + (items.len() + 1) * size + total);
    out.extend_from_slice(&(items.len() as u16).to_be_bytes());
    out.push(size as u8);
    let mut off = 1usize;
    let push = |out: &mut Vec<u8>, v: usize| {
        for k in (0..size).rev() {
            out.push((v >> (8 * k)) as u8);
        }
    };
    push(&mut out, off);
    for item in items {
        off += item.len();
        push(&mut out, off);
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

const CHARSET: u16 = 15;
const ENCODING: u16 = 16;
const CHARSTRINGS: u16 = 17;
const PRIVATE: u16 = 18;
#[cfg(test)]
const FONT_NAME_SID: u16 = 2;
#[cfg(test)]
const FAMILY_NAME_SID: u16 = 3;
const FONT_MATRIX: u16 = 1207;
const PAINT_TYPE: u16 = 1205;
const ROS: u16 = 1230;
const FD_ARRAY: u16 = 1236;
const FD_SELECT: u16 = 1237;
#[cfg(test)]
const CID_FONT_NAME: u16 = 1238;

/// Единичная FontMatrix: `1 0 0 1 0 0 FontMatrix`.
const IDENTITY: [u8; 8] = [140, 139, 139, 140, 139, 139, 12, 7];

/// Единственный неотрицательный целый операнд.
fn single(entry: &Entry) -> Result<usize, Fault> {
    match entry.operands.as_slice() {
        [o] if o.value >= 0.0 && o.value.fract() == 0.0 && o.value < 2_147_483_648.0 => {
            Ok(o.value as usize)
        }
        _ => Err(Fault::Broken("CFF: offset is not an integer")),
    }
}

/// `Private`: размер и смещение.
fn private(entry: &Entry) -> Result<(usize, usize), Fault> {
    match entry.operands.as_slice() {
        [size, offset]
            if [size.value, offset.value]
                .iter()
                .all(|v| *v >= 0.0 && v.fract() == 0.0 && *v < 2_147_483_648.0) =>
        {
            Ok((size.value as usize, offset.value as usize))
        }
        _ => Err(Fault::Broken("CFF: broken Private")),
    }
}

/// Сдвигается ли смещение записи: встроенные `charset` 0–2 и `Encoding` 0–1 — нет.
fn shifts(entry: &Entry) -> Result<bool, Fault> {
    Ok(match entry.op {
        CHARSET => single(entry)? > 2,
        ENCODING => single(entry)? > 1,
        CHARSTRINGS | FD_SELECT => true,
        _ => false,
    })
}

/// Абсолютное смещение лежит за заголовочными INDEX и в программе.
fn check_offset(offset: usize, header_end: usize, len: usize) -> Result<(), Fault> {
    if offset < header_end {
        return Err(Fault::Broken("CFF: offset into the header INDEXes"));
    }
    if offset >= len {
        return Err(Fault::Broken("CFF: offset past the end of the program"));
    }
    Ok(())
}

fn check_private(entries: &[Entry], header_end: usize, len: usize) -> Result<(), Fault> {
    for e in entries.iter().filter(|e| e.op == PRIVATE) {
        let (size, offset) = private(e)?;
        if size > 0 {
            check_offset(offset, header_end, len)?;
        }
        if offset.saturating_add(size) > len {
            return Err(Fault::Broken("CFF: Private past the end of the program"));
        }
    }
    Ok(())
}

fn copy(out: &mut Vec<u8>, data: &[u8], range: (usize, usize)) -> Result<(), Fault> {
    out.extend_from_slice(slice(data, range.0, range.1).ok_or(BAD_DICT)?);
    Ok(())
}

/// Словарь заново: сдвигаемые смещения — 5-байтовые плюс `delta`; `FDArray` —
/// `fd_array`; FontMatrix убирается, если `drop_matrix`.
fn rewrite(
    data: &[u8],
    entries: &[Entry],
    delta: isize,
    fd_array: isize,
    drop_matrix: bool,
) -> Result<Vec<u8>, Fault> {
    let moved = |v: usize| int5(v as isize + delta);
    let mut out = Vec::new();
    for e in entries {
        match e.op {
            FONT_MATRIX if drop_matrix => continue,
            FD_ARRAY => out.extend_from_slice(&int5(fd_array)?),
            PRIVATE => {
                let (_, offset) = private(e)?;
                let size = e.operands.first().ok_or(BAD_DICT)?;
                copy(&mut out, data, size.raw)?;
                out.extend_from_slice(&moved(offset)?);
            }
            _ if shifts(e)? => out.extend_from_slice(&moved(single(e)?)?),
            _ => {
                for o in &e.operands {
                    copy(&mut out, data, o.raw)?;
                }
            }
        }
        copy(&mut out, data, e.op_raw)?;
    }
    Ok(out)
}

/// FontMatrix записи: шесть чисел; иначе `None`.
fn matrix_of(entries: &[Entry]) -> Option<Option<[f64; 6]>> {
    let e = entries.iter().find(|e| e.op == FONT_MATRIX)?;
    let v: Vec<f64> = e.operands.iter().map(|o| o.value).collect();
    Some(<[f64; 6]>::try_from(v).ok())
}

/// Разобранный CFF: заголовочные INDEX и Top DICT.
pub(crate) struct Parsed {
    pub name: Index,
    pub top: Index,
    #[cfg_attr(not(test), allow(dead_code))]
    pub strings: Index,
    pub header_end: usize,
    pub entries: Vec<Entry>,
}

/// Заголовок, Name, Top DICT, String и Global Subr INDEX.
pub(crate) fn parse(data: &[u8]) -> Result<Parsed, Fault> {
    if data.len() < 4 {
        return Err(Fault::Broken("CFF: header is shorter than 4 bytes"));
    }
    match byte(data, 0) {
        Some(1) => {}
        Some(2) => return Err(Fault::Later("CFF2")),
        _ => return Err(Fault::Broken("CFF: header version")),
    }
    let hdr = usize::from(byte(data, 2).ok_or(BAD_INDEX)?);
    let off_size = byte(data, 3).ok_or(BAD_INDEX)?;
    if hdr < 4 || !(1..=4).contains(&off_size) {
        return Err(Fault::Broken("CFF: header"));
    }
    let name = read_index(data, hdr)?;
    match name.items.len() {
        1 => {}
        0 => return Err(Fault::Broken("CFF: empty Name INDEX")),
        _ => return Err(Fault::Later("several fonts in CFF")),
    }
    let top = read_index(data, name.end)?;
    let &[(top_start, top_end)] = top.items.as_slice() else {
        return Err(Fault::Broken("CFF: Top DICT INDEX"));
    };
    let strings = read_index(data, top.end)?;
    let gsubrs = read_index(data, strings.end)?;
    let entries = parse_dict(data, top_start, top_end)?;
    Ok(Parsed {
        name,
        top,
        strings,
        header_end: gsubrs.end,
        entries,
    })
}

/// Итог подготовки CFF.
pub(crate) struct Normalized {
    pub bytes: Vec<u8>,
    pub matrix: [f64; 6],
    pub cid: bool,
    /// Матрицы ширины `/W` у CIDFontType0 (`research/25` §25.2); `None` — FDSelect не
    /// читается.
    pub widths: Option<CidMatrices>,
}

/// The width matrices `/W` of CIDFontType0 (`research/25` §25.1–25.2): for a glyph gs carries the
/// width back through M⁻¹ and forward through the glyph matrix M × S, M = f32(FD × top dictionary),
/// the linear part (xx, xy, yx, yy) in `f32`, FD by the glyph's FDSelect. The FontMatrix of the top
/// dictionary is [0.001 0 0 0.001] by default, that of an FD is the identity; if the top one is
/// absent and the FD has one, it is FD × 1000 (each element f32(1000·x)). Without ROS there is one
/// M = the program's FontMatrix. The gs quirk 'the FontMatrix flag is not reset between FDs'
/// (§25.2, by the code, not measured) is not repeated: a queue line.
#[derive(Clone, Debug, PartialEq)]
pub struct CidMatrices {
    /// M by FD; when all FDs have the same M, one entry.
    matrices: Vec<[f32; 4]>,
    /// FD by CID, in ascending CID order; empty means a single M.
    by_cid: Vec<(u16, u8)>,
    /// The FD of glyph 0, for a CID outside the charset.
    notdef: u8,
}

impl CidMatrices {
    /// M of the glyph with CID `cid` (for a CFF without ROS, of glyph `cid`).
    pub fn of_cid(&self, cid: u32) -> Option<[f32; 4]> {
        if self.by_cid.is_empty() {
            return self.matrices.first().copied();
        }
        let fd = u16::try_from(cid)
            .ok()
            .and_then(|c| self.by_cid.binary_search_by_key(&c, |&(c, _)| c).ok())
            .and_then(|i| self.by_cid.get(i))
            .map_or(self.notdef, |&(_, fd)| fd);
        self.matrices.get(usize::from(fd)).copied()
    }

    /// Bytes in memory (the `held` count).
    pub(crate) fn weight(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.matrices.len() * std::mem::size_of::<[f32; 4]>()
            + self.by_cid.len() * std::mem::size_of::<(u16, u8)>()
    }
}

/// Линейная часть FontMatrix во `f32`.
fn linear(m: [f64; 6]) -> [f32; 4] {
    [m[0] as f32, m[1] as f32, m[2] as f32, m[3] as f32]
}

/// Произведение a × b (строка на матрицу) во `f64` от `f32`, элементы — `f32`
/// (`research/25` §25.1 п. 2).
fn product(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [a0, a1, a2, a3] = a.map(f64::from);
    let [b0, b1, b2, b3] = b.map(f64::from);
    [
        (a0 * b0 + a1 * b2) as f32,
        (a0 * b1 + a1 * b3) as f32,
        (a2 * b0 + a3 * b2) as f32,
        (a2 * b1 + a3 * b3) as f32,
    ]
}

/// FDSelect (форматы 0 и 3): FD по GID; битый — `None`.
fn fd_select(data: &[u8], at: usize, glyphs: usize, fds: usize) -> Option<Vec<u8>> {
    let ok = |fd: u8| usize::from(fd) < fds;
    match byte(data, at)? {
        0 => {
            let out = slice(data, at + 1, at + 1 + glyphs)?.to_vec();
            out.iter().all(|&fd| ok(fd)).then_some(out)
        }
        3 => {
            let ranges = be(data, at + 1, 2)?;
            let mut out = Vec::with_capacity(glyphs);
            let mut pos = at + 3;
            for i in 0..ranges {
                let first = be(data, pos, 2)?;
                let fd = byte(data, pos + 2)?;
                let next = be(data, pos + 3, 2)?;
                if (i == 0 && first != 0) || first != out.len() || next <= first || !ok(fd) {
                    return None;
                }
                out.resize(next.min(glyphs).max(out.len()), fd);
                pos += 3;
            }
            (out.len() == glyphs).then_some(out)
        }
        _ => None,
    }
}

/// Матрицы ширины `/W` (см. [`CidMatrices`]).
fn cid_matrices(
    data: &[u8],
    entries: &[Entry],
    fd_dicts: &[Vec<Entry>],
    glyphs: usize,
) -> Option<CidMatrices> {
    let top = matrix_of(entries);
    let top_present = matches!(top, Some(Some(_)));
    let top = linear(match top {
        Some(Some(m)) => m,
        _ => DEFAULT_MATRIX,
    });
    if !entries.iter().any(|e| e.op == ROS) || fd_dicts.is_empty() {
        return Some(CidMatrices {
            matrices: vec![top],
            by_cid: Vec::new(),
            notdef: 0,
        });
    }
    let matrices: Vec<[f32; 4]> = fd_dicts
        .iter()
        .map(|fd| {
            let own = match matrix_of(fd) {
                Some(Some(m)) => linear(m),
                _ => [1.0, 0.0, 0.0, 1.0],
            };
            let own = match (top_present, matrix_of(fd)) {
                (false, Some(Some(_))) => own.map(|x| (1000.0 * f64::from(x)) as f32),
                _ => own,
            };
            product(own, top)
        })
        .collect();
    if matrices.iter().all(|m| Some(m) == matrices.first()) {
        return Some(CidMatrices {
            matrices: matrices.into_iter().take(1).collect(),
            by_cid: Vec::new(),
            notdef: 0,
        });
    }
    let at = single(entries.iter().find(|e| e.op == FD_SELECT)?).ok()?;
    let fds = fd_select(data, at, glyphs, matrices.len())?;
    let cids = charset_cids(data, entries, glyphs).ok()?;
    let mut by_cid: Vec<(u16, u8)> = cids
        .iter()
        .zip(fds.iter().skip(1))
        .filter_map(|(&cid, &fd)| Some((u16::try_from(cid).ok()?, fd)))
        .collect();
    // Повтор CID в charset (битый charset): здесь остаётся наименьший FD, а FreeType
    // рисует глиф последнего GID с этим CID (`src/cff/cffload.c:863` 2.15.0) — ширина и
    // глиф могут взять разные FD (ревью диффа шага 6, п. 6: отметка, не правка).
    by_cid.sort_unstable();
    by_cid.dedup_by_key(|&mut (cid, _)| cid);
    Some(CidMatrices {
        matrices,
        by_cid,
        notdef: *fds.first()?,
    })
}

/// Голый CFF с единичной FontMatrix в Top DICT; границы проверены.
pub(crate) fn normalize(data: &[u8]) -> Result<Normalized, Fault> {
    let p = parse(data)?;
    let entries = &p.entries;
    let matrix = match matrix_of(entries) {
        None => DEFAULT_MATRIX,
        Some(Some(m)) => m,
        Some(None) => return Err(Fault::Broken("CFF: broken FontMatrix")),
    };
    if entries
        .iter()
        .any(|e| e.op == PAINT_TYPE && e.operands.first().is_some_and(|o| o.value != 0.0))
    {
        return Err(Fault::Later("PaintType ≠ 0"));
    }
    let cid = entries.iter().any(|e| e.op == ROS);

    let mut fd_dicts: Vec<Vec<Entry>> = Vec::new();
    let mut has_charstrings = false;
    let mut has_fd_array = false;
    let mut glyphs = 0;
    for e in entries {
        if shifts(e)? {
            check_offset(single(e)?, p.header_end, data.len())?;
        }
        match e.op {
            CHARSTRINGS => {
                glyphs = read_index(data, single(e)?)?.items.len();
                has_charstrings = true;
            }
            FD_ARRAY => {
                let at = single(e)?;
                check_offset(at, p.header_end, data.len())?;
                for &(s, t) in &read_index(data, at)?.items {
                    let dict = parse_dict(data, s, t)?;
                    check_private(&dict, p.header_end, data.len())?;
                    fd_dicts.push(dict);
                }
                has_fd_array = true;
            }
            _ => {}
        }
    }
    if !has_charstrings {
        return Err(Fault::Broken("CFF: no CharStrings"));
    }
    check_private(entries, p.header_end, data.len())?;

    // Длина нового Top DICT не зависит от значений смещений (все 5-байтовые).
    let mut probe = rewrite(data, entries, 0, 0, true)?;
    probe.extend_from_slice(&IDENTITY);
    let old_len = p.top.end - p.name.end;
    let new_len = build_index(&[probe]).len();
    let delta = new_len as isize - old_len as isize;
    let fd_array_at = data.len() as isize + delta;
    let mut top_dict = rewrite(data, entries, delta, fd_array_at, true)?;
    top_dict.extend_from_slice(&IDENTITY);
    let top_index = build_index(&[top_dict]);

    let mut out = Vec::with_capacity(data.len() + new_len + 64);
    out.extend_from_slice(slice(data, 0, p.name.end).ok_or(BAD_INDEX)?);
    out.extend_from_slice(&top_index);
    out.extend_from_slice(data.get(p.top.end..).ok_or(BAD_INDEX)?);
    if has_fd_array {
        let mut items = Vec::with_capacity(fd_dicts.len());
        for dict in &fd_dicts {
            items.push(rewrite(data, dict, delta, 0, false)?);
        }
        out.extend_from_slice(&build_index(&items));
    }
    let widths = cid_matrices(data, entries, &fd_dicts, glyphs);
    let matrix = match fd_scaled(entries, &fd_dicts)? {
        true => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        false => matrix,
    };
    Ok(Normalized {
        bytes: out,
        matrix,
        cid,
        widths,
    })
}

/// Верхний словарь CID-keyed CFF без FontMatrix, у FD — FontMatrix (`research/25`
/// §25.2): gs берёт FD × 1000 при верхней [0,001 …] по умолчанию, M = FD. FreeType
/// применяет FontMatrix FD после единичной верхнего словаря (нормализация), так что
/// для матрицы символа FontMatrix программы — единичная (ревью диффа шага 6, п. 1);
/// иначе глиф — 10⁻³ от нужного. `true` — так; FontMatrix у части FD — `GsOnly`:
/// FD без неё gs ведёт по причуде §25.2 (не замерено), FreeType — единичной.
fn fd_scaled(entries: &[Entry], fd_dicts: &[Vec<Entry>]) -> Result<bool, Fault> {
    if matrix_of(entries).is_some() || !entries.iter().any(|e| e.op == ROS) {
        return Ok(false);
    }
    let with = fd_dicts
        .iter()
        .filter(|fd| matches!(matrix_of(fd), Some(Some(_))))
        .count();
    match with {
        0 => Ok(false),
        n if n == fd_dicts.len() => Ok(true),
        _ => Err(Fault::GsOnly(
            "FontMatrix in some FDs without a top dictionary FontMatrix",
        )),
    }
}

/// FontMatrix верхнего словаря и FD: есть ли ROS, верхняя, по FD (`None` — записи нет,
/// `Some(None)` — битая). Для сухого прогона корпуса ([`crate::probe::font_matrices`]).
pub(crate) type Matrices = (
    bool,
    Option<Option<[f64; 6]>>,
    Vec<Option<Option<[f64; 6]>>>,
);

pub(crate) fn font_matrices(data: &[u8]) -> Result<Matrices, Fault> {
    let p = parse(data)?;
    let mut fds = Vec::new();
    if let Some(e) = p.entries.iter().find(|e| e.op == FD_ARRAY) {
        for &(s, t) in &read_index(data, single(e)?)?.items {
            fds.push(matrix_of(&parse_dict(data, s, t)?));
        }
    }
    Ok((
        p.entries.iter().any(|e| e.op == ROS),
        matrix_of(&p.entries),
        fds,
    ))
}

/// Строка по SID: стандартные (0–390) — `None`, свои — из String INDEX.
#[cfg(test)]
fn string(data: &[u8], p: &Parsed, sid: usize) -> Option<Vec<u8>> {
    let (s, t) = *p.strings.items.get(sid.checked_sub(391)?)?;
    slice(data, s, t).map(<[u8]>::to_vec)
}

/// Имена шрифта (Name INDEX, FullName/FamilyName/CIDFontName по SID) — для
/// теста Reserved Font Name (Р15).
#[cfg(test)]
pub(crate) fn names(data: &[u8]) -> Result<Vec<Vec<u8>>, Fault> {
    let p = parse(data)?;
    let mut out = Vec::new();
    for &(s, t) in &p.name.items {
        out.push(slice(data, s, t).ok_or(BAD_INDEX)?.to_vec());
    }
    for e in &p.entries {
        if matches!(e.op, FONT_NAME_SID | FAMILY_NAME_SID | CID_FONT_NAME)
            && let Some(name) = string(data, &p, single(e)?)
        {
            out.push(name);
        }
    }
    if let Some(fd) = p.entries.iter().find(|e| e.op == FD_ARRAY) {
        for &(s, t) in &read_index(data, single(fd)?)?.items {
            for e in parse_dict(data, s, t)? {
                if e.op == CID_FONT_NAME
                    && let Some(name) = string(data, &p, single(&e)?)
                {
                    out.push(name);
                }
            }
        }
    }
    Ok(out)
}

/// CID по charset CID-keyed CFF (форматы 0–2), без CID 0; не CID-keyed — пусто.
/// Для сверки A5 на программах корпуса.
pub(crate) fn cids(data: &[u8]) -> Result<Vec<u32>, Fault> {
    let p = parse(data)?;
    if !p.entries.iter().any(|e| e.op == ROS) {
        return Ok(Vec::new());
    }
    let cs = p
        .entries
        .iter()
        .find(|e| e.op == CHARSTRINGS)
        .ok_or(BAD_DICT)?;
    let glyphs = read_index(data, single(cs)?)?.items.len();
    charset_cids(data, &p.entries, glyphs)
}

/// CID глифов 1… по charset (форматы 0–2) Top DICT `entries`.
fn charset_cids(data: &[u8], entries: &[Entry], glyphs: usize) -> Result<Vec<u32>, Fault> {
    let Some(charset) = entries.iter().find(|e| e.op == CHARSET) else {
        return Ok((1..glyphs as u32).collect());
    };
    let at = single(charset)?;
    if at <= 2 {
        return Ok((1..glyphs as u32).collect());
    }
    let mut out = Vec::new();
    let format = byte(data, at).ok_or(BAD_INDEX)?;
    let mut pos = at + 1;
    while out.len() + 1 < glyphs {
        let first = be(data, pos, 2).ok_or(BAD_INDEX)? as u32;
        let left = match format {
            0 => {
                out.push(first);
                pos += 2;
                continue;
            }
            1 => {
                let n = u32::from(byte(data, pos + 2).ok_or(BAD_INDEX)?);
                pos += 3;
                n
            }
            2 => {
                let n = be(data, pos + 2, 2).ok_or(BAD_INDEX)? as u32;
                pos += 4;
                n
            }
            _ => return Err(Fault::Broken("CFF: charset format")),
        };
        out.extend((first..=first.saturating_add(left)).take(glyphs - 1 - out.len()));
    }
    Ok(out)
}

#[cfg(test)]
mod widths_tests {
    use super::*;

    /// Запись DICT с операндами `values` (сырые диапазоны не нужны правилу).
    fn entry(op: u16, values: &[f64]) -> Entry {
        Entry {
            op,
            operands: values
                .iter()
                .map(|&value| Operand { value, raw: (0, 0) })
                .collect(),
            op_raw: (0, 0),
        }
    }

    fn diag(k: f64) -> Entry {
        entry(FONT_MATRIX, &[k, 0.0, 0.0, k, 0.0, 0.0])
    }

    /// `research/25` §25.2: M = f32(FD × верхний); умолчания — [0,001 …] и единичная; нет
    /// у верхнего, есть у FD — FD × 1000; без ROS — FontMatrix программы. Числа — правило
    /// описания от входа (опыты e19).
    #[test]
    fn fd_matrix_by_rule() {
        let ros = entry(ROS, &[391.0, 392.0, 0.0]);
        let m = |top: Option<f64>, fd: Option<f64>| {
            let mut entries = vec![ros.clone()];
            entries.extend(top.map(diag));
            let fds = vec![fd.map(diag).into_iter().collect::<Vec<_>>()];
            cid_matrices(&[], &entries, &fds, 10)
                .unwrap()
                .of_cid(5)
                .unwrap()[0]
        };
        assert_eq!(m(Some(1.0), Some(0.001)), 0.001f32);
        assert_eq!(
            m(None, Some(0.001)),
            (1000.0 * f64::from(0.001f32)) as f32 * 0.001f32
        );
        assert_eq!(m(Some(0.0005), None), 0.0005f32);
        assert_eq!(
            m(Some(0.003), Some(1.0 / 3.0)),
            (f64::from((1.0f64 / 3.0) as f32) * f64::from(0.003f32)) as f32
        );
        assert_eq!(m(None, None), 0.001f32);
        // Без ROS — FontMatrix программы, FD не в счёт.
        let plain = cid_matrices(&[], &[diag(1.0 / 2048.0)], &[], 10).unwrap();
        assert_eq!(
            plain.of_cid(7),
            Some([(1.0f64 / 2048.0) as f32, 0.0, 0.0, (1.0f64 / 2048.0) as f32])
        );
    }

    /// Матрица символа CID-keyed CFF (ревью диффа шага 6, п. 1): без FontMatrix у
    /// верхнего словаря и с FontMatrix у каждого FD — единичная (M = FD, §25.2); есть у
    /// верхнего, нет у всех FD или нет ROS — FontMatrix программы; FontMatrix у части FD
    /// — `GsOnly`.
    #[test]
    fn fd_scaled_by_rule() {
        let ros = entry(ROS, &[391.0, 392.0, 0.0]);
        let with = |top: Option<f64>, fds: &[Option<f64>]| {
            let mut entries = vec![ros.clone()];
            entries.extend(top.map(diag));
            let fds: Vec<Vec<Entry>> = fds
                .iter()
                .map(|m| m.map(diag).into_iter().collect())
                .collect();
            fd_scaled(&entries, &fds)
        };
        assert_eq!(with(None, &[Some(0.001)]), Ok(true));
        assert_eq!(with(None, &[Some(0.001), Some(0.0005)]), Ok(true));
        assert_eq!(with(Some(1.0), &[Some(0.001)]), Ok(false));
        assert_eq!(with(None, &[None, None]), Ok(false));
        assert_eq!(with(None, &[]), Ok(false));
        assert!(matches!(
            with(None, &[Some(0.001), None]),
            Err(Fault::GsOnly(_))
        ));
        assert!(matches!(
            with(None, &[None, Some(0.001)]),
            Err(Fault::GsOnly(_))
        ));
        // Без ROS FD не в счёт.
        assert_eq!(fd_scaled(&[], &[vec![diag(0.001)]]), Ok(false));
    }

    /// FDSelect форматов 3 и 0 и charset формата 2: FD глифа — по CID (CID ≠ GID); CID вне
    /// charset — FD глифа 0; битый FDSelect (номер FD за FDArray) — `None`.
    #[test]
    fn fd_by_cid() {
        // charset формата 2 с 3 (0–2 — встроенные): CID 100…108 у GID 1…9; FDSelect формата
        // 3 с 10: GID 0…4 — FD 1, 5…9 — FD 0.
        let mut data = vec![0u8; 3];
        data.extend_from_slice(&[2, 0, 100, 0, 8]);
        while data.len() < 10 {
            data.push(0);
        }
        data.extend_from_slice(&[3, 0, 2, 0, 0, 1, 0, 5, 0, 0, 10]);
        let entries = vec![
            entry(ROS, &[391.0, 392.0, 0.0]),
            entry(CHARSET, &[3.0]),
            entry(FD_SELECT, &[10.0]),
        ];
        let fds = vec![vec![diag(0.001)], vec![diag(0.0005)]];
        let w = cid_matrices(&data, &entries, &fds, 10).unwrap();
        let fd = |cid| w.of_cid(cid).unwrap()[0];
        assert_eq!(
            fd(103),
            (f64::from(1000.0 * 0.0005f32) * 0.001) as f32,
            "GID 4"
        );
        assert_eq!(fd(104), 0.001f32, "GID 5");
        assert_eq!(fd(108), 0.001f32, "GID 9");
        assert_eq!(fd(50), fd(103), "вне charset — FD глифа 0");
        // Номер FD за FDArray — FDSelect не читается.
        let mut broken = data.clone();
        broken[15] = 2;
        assert_eq!(cid_matrices(&broken, &entries, &fds, 10), None);
        // FDSelect формата 0 (ревью диффа шага 6, п. 4): FD на каждый GID 0…9.
        let mut zero = data[..10].to_vec();
        zero.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0]);
        let entries = vec![
            entry(ROS, &[391.0, 392.0, 0.0]),
            entry(CHARSET, &[3.0]),
            entry(FD_SELECT, &[10.0]),
        ];
        let w = cid_matrices(&zero, &entries, &fds, 10).unwrap();
        let fd = |cid| w.of_cid(cid).unwrap()[0];
        let half = (f64::from(1000.0 * 0.0005f32) * 0.001) as f32;
        assert_eq!(fd(100), 0.001f32, "GID 1");
        assert_eq!(fd(101), half, "GID 2");
        assert_eq!(fd(102), 0.001f32, "GID 3");
        assert_eq!(fd(107), half, "GID 8");
        assert_eq!(fd(108), 0.001f32, "GID 9");
        assert_eq!(fd(50), half, "вне charset — FD глифа 0");
        // Короче числа глифов — не читается.
        assert_eq!(cid_matrices(&zero[..20], &entries, &fds, 10), None);
    }
}
