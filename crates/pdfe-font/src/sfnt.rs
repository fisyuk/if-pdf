//! sfnt (TrueType, OpenType): границы до FreeType (бриф S1-18, Р5) и голый CFF
//! из OpenType.
//!
//! Обрезанный TrueType FreeType открывает (бриф, З7), поэтому каталог таблиц и
//! записи таблиц, которые FreeType читает для этого формата, проверяются здесь.
//! `hmtx`/`vmtx` FreeType принимает обрезанными и лишние записи за концом
//! пропускает (`src/sfnt/ttload.c`, `ttmtx.c`) — их границы не проверяются.

use crate::bytes::{be, slice};
use crate::program::Fault;

const BAD_DIR: Fault = Fault::Broken("sfnt: table directory past the end of the program");

/// Таблицы, которые FreeType читает при открытии грани и загрузке глифа
/// TrueType (`src/sfnt/sfobjs.c`, `src/truetype/ttobjs.c`, `ttgload.c`).
const READ_TT: [&[u8; 4]; 12] = [
    b"head", b"hhea", b"maxp", b"cmap", b"name", b"OS/2", b"post", b"loca", b"glyf", b"cvt ",
    b"fpgm", b"prep",
];

/// Начало каталога таблиц: у `ttcf` — первый шрифт коллекции.
fn directory(data: &[u8]) -> Result<usize, Fault> {
    match slice(data, 0, 4) {
        Some(b"ttcf") => be(data, 12, 4).ok_or(BAD_DIR),
        Some(_) => Ok(0),
        None => Err(BAD_DIR),
    }
}

/// Записи каталога: (тег, смещение, длина).
fn tables(data: &[u8]) -> Result<Vec<([u8; 4], usize, usize)>, Fault> {
    let dir = directory(data)?;
    let num = be(data, dir + 4, 2).ok_or(BAD_DIR)?;
    let end = dir + 12 + 16 * num;
    if end > data.len() {
        return Err(BAD_DIR);
    }
    let mut out = Vec::with_capacity(num);
    for i in 0..num {
        let rec = dir + 12 + 16 * i;
        let tag: [u8; 4] = slice(data, rec, rec + 4)
            .and_then(|t| t.try_into().ok())
            .ok_or(BAD_DIR)?;
        let off = be(data, rec + 8, 4).ok_or(BAD_DIR)?;
        let len = be(data, rec + 12, 4).ok_or(BAD_DIR)?;
        out.push((tag, off, len));
    }
    Ok(out)
}

/// Таблица по тегу: (смещение, длина); каталог проверен.
pub(crate) fn table(data: &[u8], tag: &[u8; 4]) -> Result<Option<(usize, usize)>, Fault> {
    Ok(tables(data)?
        .into_iter()
        .find(|(t, _, _)| t == tag)
        .map(|(_, off, len)| (off, len)))
}

/// Границы TrueType: каталог и читаемые FreeType таблицы в программе.
pub(crate) fn check_truetype(data: &[u8]) -> Result<(), Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    for (tag, off, len) in tables(data)? {
        if READ_TT.contains(&&tag) && off.checked_add(len).is_none_or(|end| end > data.len()) {
            return Err(Fault::Broken("sfnt: table past the end of the program"));
        }
    }
    Ok(())
}

/// Подтаблицы `cmap` программы: (платформа, кодировка) записей в порядке файла.
/// `Some(пусто)` — таблицы нет; `None` — заголовок не читается (тогда правила выбора
/// берут список грани как есть).
///
/// Нужен, чтобы отличить подтаблицы файла от Unicode-таблицы, которую FreeType
/// синтезирует по именам `post`, если своей Unicode в файле нет (`sfnt_load_face`,
/// `src/sfnt/sfobjs.c` 2.15.0, `FT_CONFIG_OPTION_POSTSCRIPT_NAMES`): gs её не видит
/// (`measurements.md`, «Семейства A5: правила кодировок»).
pub(crate) fn cmap_records(data: &[u8]) -> Option<Vec<(u16, u16)>> {
    let Ok(found) = table(data, b"cmap") else {
        return None;
    };
    let Some((off, _)) = found else {
        return Some(Vec::new());
    };
    let count = be(data, off.checked_add(2)?, 2)?;
    let mut out = Vec::with_capacity(count.min(64));
    for i in 0..count {
        let rec = off.checked_add(4 + 8 * i)?;
        let platform = u16::try_from(be(data, rec, 2)?).ok()?;
        let encoding = u16::try_from(be(data, rec + 2, 2)?).ok()?;
        out.push((platform, encoding));
    }
    Some(out)
}

/// Есть ли таблица `glyf` (OpenType с `glyf` — как TrueType, Р5).
pub(crate) fn has_glyf(data: &[u8]) -> Result<bool, Fault> {
    Ok(table(data, b"glyf")?.is_some())
}

/// Голый CFF из OpenType (`CFF `); `CFF2` — `Later`.
pub(crate) fn extract_cff(data: &[u8]) -> Result<Vec<u8>, Fault> {
    if table(data, b"CFF2")?.is_some() {
        return Err(Fault::Later("CFF2"));
    }
    let (off, len) = table(data, b"CFF ")?.ok_or(Fault::Broken("OpenType: no CFF table"))?;
    let end = off
        .checked_add(len)
        .ok_or(Fault::Broken("OpenType: CFF table past the end"))?;
    slice(data, off, end)
        .map(<[u8]>::to_vec)
        .ok_or(Fault::Broken("OpenType: CFF table past the end"))
}

/// Строки таблицы `name`, кроме ID 0, 7, 13, 14 (тест Reserved Font Name, Р15):
/// (ID, байты как есть).
#[cfg(test)]
pub(crate) fn names(data: &[u8]) -> Result<Vec<(u16, Vec<u8>)>, Fault> {
    let Some((off, _)) = table(data, b"name")? else {
        return Ok(Vec::new());
    };
    let bad = Fault::Broken("sfnt: битая таблица name");
    let count = be(data, off + 2, 2).ok_or(bad)?;
    let strings = off + be(data, off + 4, 2).ok_or(bad)?;
    let mut out = Vec::new();
    for i in 0..count {
        let rec = off + 6 + 12 * i;
        let id = be(data, rec + 6, 2).ok_or(bad)? as u16;
        let len = be(data, rec + 8, 2).ok_or(bad)?;
        let at = strings + be(data, rec + 10, 2).ok_or(bad)?;
        if matches!(id, 0 | 7 | 13 | 14) {
            continue;
        }
        out.push((id, slice(data, at, at + len).ok_or(bad)?.to_vec()));
    }
    Ok(out)
}
