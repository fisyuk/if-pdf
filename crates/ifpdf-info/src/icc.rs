//! Заголовок и описание профиля ICC output intent (бриф S1-42, Р4): свой разбор байтов,
//! без `ifpdf-icc` (тот тянет C-сборку lcms2). Источники: ICC.1:2022 §7.2 (заголовок),
//! §10.15 (`mluc`); ICC.1:2001-04 табл. 9 (байты 84–127 v2), табл. 68 (`desc`).
use crate::doc::{TEXT, cut};

/// Длина заголовка ICC.
const HEADER: usize = 128;

/// The header fields and the description; `notes` are the texts of the `info.value` notes without a
/// place.
pub struct Header {
    pub version: Option<String>,
    pub class: Option<String>,
    pub space: Option<String>,
    pub pcs: Option<String>,
    pub id: Option<String>,
    pub description: Option<String>,
    pub notes: Vec<String>,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    <[u8; 4]>::try_from(four).ok().map(u32::from_be_bytes)
}

/// Сигнатура: четыре байта 0x20–0x7E и первый не пробел — текстом без хвостовых
/// пробелов, иначе `"0x"` и 8 hex строчными.
fn signature(four: &[u8]) -> String {
    let printable = four.iter().all(|byte| (0x20..=0x7E).contains(byte));
    if printable && four.first() != Some(&b' ') {
        four.iter()
            .map(|&byte| char::from(byte))
            .collect::<String>()
            .trim_end_matches(' ')
            .to_string()
    } else {
        format!("0x{}", crate::text::hex(four))
    }
}

/// Parsing the header and the first `desc` tag; the length and SHA-256 are the caller's.
pub fn parse(bytes: &[u8]) -> Header {
    let mut header = Header {
        version: None,
        class: None,
        space: None,
        pcs: None,
        id: None,
        description: None,
        notes: Vec::new(),
    };
    let Some(head) = bytes.get(..HEADER) else {
        header.notes.push(format!(
            "profile is shorter than the ICC header ({} bytes)",
            bytes.len()
        ));
        return header;
    };
    if u32_at(head, 0).map(u64::from) != Some(bytes.len() as u64) {
        header
            .notes
            .push("size in the ICC header ≠ stream length".to_string());
    }
    if let Some(&[major, minor]) = head.get(8..10) {
        header.version = Some(format!("{major}.{}.{}", minor >> 4, minor & 0x0F));
    }
    header.class = head.get(12..16).map(signature);
    header.space = head.get(16..20).map(signature);
    header.pcs = head.get(20..24).map(signature);
    if head.get(36..40) != Some(b"acsp".as_slice()) {
        header
            .notes
            .push("no acsp signature (bytes 36–39)".to_string());
    }
    header.id = head
        .get(84..100)
        .filter(|id| id.iter().any(|&byte| byte != 0))
        .map(crate::text::hex);
    header.description = description(bytes, &mut header.notes);
    header
}

/// Первая запись `desc` таблицы тегов (с байта 128: число тегов, затем записи по 12 байт
/// «сигнатура, смещение, длина»); записей — не больше, чем умещается в профиль.
fn description(bytes: &[u8], notes: &mut Vec<String>) -> Option<String> {
    let count = u32_at(bytes, HEADER)?;
    let room = bytes.len().saturating_sub(HEADER + 4) / 12;
    if count as usize > room {
        notes.push(format!("tag table: {count} entries, {room} fit"));
    }
    let entry = (0..(count as usize).min(room)).find_map(|index| {
        let at = HEADER + 4 + index * 12;
        (bytes.get(at..at + 4) == Some(b"desc".as_slice())).then_some(at)
    })?;
    let offset = u64::from(u32_at(bytes, entry + 4)?);
    let length = u64::from(u32_at(bytes, entry + 8)?);
    let end = offset + length;
    if end > bytes.len() as u64 {
        notes.push("description: the desc tag is beyond the profile".to_string());
        return None;
    }
    let tag = bytes.get(offset as usize..end as usize)?;
    let text = match tag.get(..4) {
        Some(b"desc") => ascii(tag),
        Some(b"mluc") => mluc(tag),
        Some(other) => Err(format!("description: tag type {}", signature(other))),
        None => Err("description: tag is shorter than 4 bytes".to_string()),
    };
    match text {
        Ok(text) => {
            let (text, long) = cut(text);
            if long {
                notes.push(format!("description is longer than {TEXT} characters"));
            }
            Some(text)
        }
        Err(note) => {
            notes.push(note);
            None
        }
    }
}

/// `textDescriptionType` (ICC v2): ASCII длиной из байтов 8–11 до первого нуля; байты вне
/// 0x20–0x7E — U+FFFD. Знаков — не больше `TEXT + 1`: `cut` видит длинное, а строка не
/// растёт втрое против профиля (ревью диффа, Ж1).
fn ascii(tag: &[u8]) -> Result<String, String> {
    let length = u32_at(tag, 8).ok_or("description: the desc tag is shorter than 12 bytes")?;
    let raw = tag
        .get(12..)
        .and_then(|rest| rest.get(..length as usize))
        .ok_or("description: the desc string is beyond the tag")?;
    let raw = raw.split(|&byte| byte == 0).next().unwrap_or_default();
    Ok(raw
        .iter()
        .take(TEXT + 1)
        .map(|&byte| {
            if (0x20..=0x7E).contains(&byte) {
                char::from(byte)
            } else {
                char::REPLACEMENT_CHARACTER
            }
        })
        .collect())
}

/// `multiLocalizedUnicodeType` (ICC.1:2022 §10.15): первая запись, UTF-16BE; непарный
/// суррогат — U+FFFD. Знаков — не больше `TEXT + 1`, как у [`ascii`].
fn mluc(tag: &[u8]) -> Result<String, String> {
    let records = u32_at(tag, 8).ok_or("description: the mluc tag is shorter than 16 bytes")?;
    if records == 0 {
        return Err("description: mluc without entries".into());
    }
    let length = u32_at(tag, 20).ok_or("description: the mluc entry is beyond the tag")?;
    let offset = u32_at(tag, 24).ok_or("description: the mluc entry is beyond the tag")?;
    if length % 2 != 0 {
        return Err("description: the mluc string length is odd".into());
    }
    let raw = tag
        .get(offset as usize..)
        .and_then(|rest| rest.get(..length as usize))
        .ok_or("description: the mluc string is beyond the tag")?;
    let units = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_be_bytes(pair));
    Ok(char::decode_utf16(units)
        .take(TEXT + 1)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect())
}
