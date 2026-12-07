//! Свой разбор коробок JP2 (ISO/IEC 15444-1 = T.800, приложение I): `ihdr`, `colr`,
//! `pclr`, `cmap`, `cdef` внутри `jp2h`. Открытый API OpenJPEG сводит их в
//! `OPJ_CLRSPC_*` (бриф S1-17, Р1). Без `unsafe`, без выделений по числам файла
//! сверх длины самих данных.

use crate::{ChannelDef, Colr, Error, ErrorKind, Palette};

/// The `ihdr` box (I.5.3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ihdr {
    pub height: u32,
    pub width: u32,
    pub components: u16,
    /// BPC: 255 means it differs between components (then `bpcc` is present), otherwise (precision
    /// − 1) | sign << 7.
    pub bpc: u8,
    pub compression: u8,
}

/// Коробки `jp2h` в порядке файла; `jp2c` — смещение кодового потока.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub ihdr: Option<Ihdr>,
    pub colr: Vec<Colr>,
    pub pclr: Option<Palette>,
    pub cmap: Option<Vec<(u16, u8, u8)>>,
    pub cdef: Vec<ChannelDef>,
    pub has_jp2h: bool,
    pub has_jp2c: bool,
}

/// Сигнатура JP2 (I.5.1).
pub(crate) const SIGNATURE: [u8; 12] = [0, 0, 0, 12, b'j', b'P', b' ', b' ', 13, 10, 0x87, 10];
/// Начало кодового потока J2K: SOC и SIZ (T.800, A.4.1, A.5.1).
pub(crate) const SOC_SIZ: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];

fn malformed(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Malformed, text)
}

/// Тип и тело коробки.
type Box4<'a> = ([u8; 4], &'a [u8]);

/// Коробки подряд в `data`: (тип, тело). Длина 0 — до конца данных; 1 — XLBox.
fn boxes(data: &[u8]) -> Result<Vec<Box4<'_>>, Error> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let lbox = be32(data, pos)? as u64;
        let kind = data
            .get(pos + 4..pos + 8)
            .and_then(|k| <[u8; 4]>::try_from(k).ok())
            .ok_or_else(|| malformed("JP2: box header is truncated"))?;
        let (header, len) = match lbox {
            0 => (8u64, (data.len() - pos) as u64),
            1 => {
                let high = be32(data, pos + 8)? as u64;
                let low = be32(data, pos + 12)? as u64;
                (16, (high << 32) | low)
            }
            2..=7 => {
                return Err(malformed(format!(
                    "JP2: box length {lbox} is less than the header"
                )));
            }
            n => (8, n),
        };
        if len < header {
            return Err(malformed("JP2: box length is less than the header"));
        }
        let end = (pos as u64)
            .checked_add(len)
            .filter(|&e| e <= data.len() as u64)
            .ok_or_else(|| malformed("JP2: box is longer than the data"))?
            as usize;
        let body = data
            .get(pos + header as usize..end)
            .ok_or_else(|| malformed("JP2: box is longer than the data"))?;
        out.push((kind, body));
        if lbox == 0 {
            break;
        }
        pos = end;
    }
    Ok(out)
}

fn be16(b: &[u8], at: usize) -> Result<u16, Error> {
    b.get(at..at + 2)
        .and_then(|x| <[u8; 2]>::try_from(x).ok())
        .map(u16::from_be_bytes)
        .ok_or_else(|| malformed("JP2: box is truncated"))
}

fn be32(b: &[u8], at: usize) -> Result<u32, Error> {
    b.get(at..at + 4)
        .and_then(|x| <[u8; 4]>::try_from(x).ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| malformed("JP2: box is truncated"))
}

fn byte(b: &[u8], at: usize) -> Result<u8, Error> {
    b.get(at)
        .copied()
        .ok_or_else(|| malformed("JP2: box is truncated"))
}

/// Разбор файла JP2 после сигнатуры. Кодовый поток не трогается.
pub(crate) fn parse(data: &[u8]) -> Result<Parsed, Error> {
    let mut parsed = Parsed::default();
    let top = boxes(data)?;
    match top.first() {
        Some((kind, body)) if kind == b"jP  " && *body == [13, 10, 0x87, 10] => {}
        _ => return Err(malformed("JP2: no signature")),
    }
    for (kind, body) in top.iter().skip(1) {
        match kind {
            b"jp2h" if !parsed.has_jp2h => {
                parsed.has_jp2h = true;
                header(body, &mut parsed)?;
            }
            b"jp2c" => {
                parsed.has_jp2c = true;
                break;
            }
            _ => {}
        }
    }
    Ok(parsed)
}

fn header(data: &[u8], parsed: &mut Parsed) -> Result<(), Error> {
    for (kind, body) in boxes(data)? {
        match &kind {
            b"ihdr" => {
                parsed.ihdr = Some(Ihdr {
                    height: be32(body, 0)?,
                    width: be32(body, 4)?,
                    components: be16(body, 8)?,
                    bpc: byte(body, 10)?,
                    compression: byte(body, 11)?,
                });
            }
            b"colr" => parsed.colr.push(colr(body)?),
            b"pclr" if parsed.pclr.is_none() => parsed.pclr = Some(pclr(body)?),
            b"cmap" if parsed.cmap.is_none() => {
                if body.len() % 4 != 0 {
                    return Err(malformed("JP2: cmap length is not a multiple of 4"));
                }
                let mut rows = Vec::with_capacity(body.len() / 4);
                for at in (0..body.len()).step_by(4) {
                    rows.push((be16(body, at)?, byte(body, at + 2)?, byte(body, at + 3)?));
                }
                parsed.cmap = Some(rows);
            }
            b"cdef" if parsed.cdef.is_empty() => {
                let n = be16(body, 0)? as usize;
                let mut rows = Vec::with_capacity(n.min(body.len() / 6));
                for i in 0..n {
                    let at = 2 + 6 * i;
                    rows.push(ChannelDef {
                        index: be16(body, at)?,
                        kind: be16(body, at + 2)?,
                        assoc: be16(body, at + 4)?,
                    });
                }
                parsed.cdef = rows;
            }
            _ => {}
        }
    }
    if let (Some(pclr), Some(cmap)) = (parsed.pclr.as_mut(), parsed.cmap.as_ref()) {
        pclr.cmap = cmap.clone();
    }
    Ok(())
}

fn colr(body: &[u8]) -> Result<Colr, Error> {
    let method = byte(body, 0)?;
    // PREC (байт 1) и APPROX (байт 2) на разбор не влияют.
    match method {
        1 => Ok(Colr::Enumerated(be32(body, 3)?)),
        2 => Ok(Colr::Icc(
            body.get(3..).map(<[u8]>::to_vec).unwrap_or_default(),
        )),
        _ => Ok(Colr::Other { method }),
    }
}

fn pclr(body: &[u8]) -> Result<Palette, Error> {
    let entries = be16(body, 0)?;
    let ncols = byte(body, 2)? as usize;
    if entries == 0 || entries > 1024 || ncols == 0 {
        return Err(malformed(
            "JP2: pclr entry count is not 1…1024 or it has no columns",
        ));
    }
    let mut columns = Vec::with_capacity(ncols);
    for i in 0..ncols {
        let b = byte(body, 3 + i)?;
        columns.push(((b & 0x7F) + 1, b & 0x80 != 0));
    }
    let mut values = Vec::with_capacity(entries as usize * ncols);
    let mut pos = 3 + ncols;
    for _ in 0..entries {
        for &(bits, _) in &columns {
            let n = (bits as usize).div_ceil(8);
            if n > 4 {
                return Err(malformed("JP2: pclr column is wider than 32 bits"));
            }
            let raw = body
                .get(pos..pos + n)
                .ok_or_else(|| malformed("JP2: pclr box is truncated"))?;
            values.push(raw.iter().fold(0u32, |acc, &b| (acc << 8) | b as u32));
            pos += n;
        }
    }
    Ok(Palette {
        entries,
        columns,
        values,
        cmap: Vec::new(),
    })
}
