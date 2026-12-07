//! CID-шрифты (бриф S1-58, П2): набор глифов Type0 с невстроенным потомком, которого рендер
//! рисует подстановкой PDFE CJK Sans (`Substitute::Cjk`; Т2, Т4, Т6, Т9).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{CMapKind, Font};
use ifpdf_freetype::{Face, Library};
use ifpdf_model::{Document, ObjId};

use super::scan::Seen;
use super::sfnt::Slot;
use super::{Error, PDF, Reason, refusal_error};
use crate::select::Selector;
use crate::{Fonts, Pick, cjk, key_of};

/// Набор глифов CID-цели.
pub(crate) struct Glyphs {
    /// CID → что пишется (по возрастанию CID): коды прохода и CID 0 (Т9).
    pub entries: Vec<(u32, Slot)>,
    /// Использованные CID без глифа подстановки — пустой глиф (Т2).
    pub empty: Vec<u32>,
    /// `ToUnicode` (несжатый), если его не было и есть хоть одна запись (Т6).
    pub tounicode: Option<Vec<u8>>,
}

/// Отказ рендера: предел и отказ модели — ошибка, прочее — причина оставить невстроенным.
fn refused(r: &crate::Refusal, id: ObjId) -> Result<Reason, Error> {
    match refusal_error(r, id) {
        Some(e) => Err(e),
        None => Ok(Reason::Refusal(r.to_string())),
    }
}

/// Глифы CID-цели по выбору рендера (П2, шаг 1). Рендер держит глиф CID по первому коду
/// строки на странице (`Fonts::cid_code`): каждый такой код проверяется на свежем `Fonts`
/// (раунд — по одному коду на CID); глиф — функция CID, иначе `Reason::Cmap`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn glyphs(
    doc: &Document,
    library: &Library,
    limits: &crate::Limits,
    id: ObjId,
    font: &Arc<Font>,
    seen: &Seen,
    source: &Arc<[u8]>,
    upem: f64,
) -> Result<Result<Glyphs, Reason>, Error> {
    let new_fonts = || {
        Fonts::new(doc, library, limits).map_err(|r| {
            refusal_error(&r, id).unwrap_or_else(|| Error::new(PDF, r.to_string(), vec![id]))
        })
    };
    // Предел CID (`dict::CID_MAX`): выше — не встраивается, до выбора глифов и до выделения
    // `CIDToGIDMap` и `CIDSet` (постановление координатора 2026-12-05, п. 3).
    if let Some(&last) = seen.codes.last()
        && last > super::dict::CID_MAX
    {
        return Ok(Err(Reason::Subset(format!(
            "CID {last} is greater than {}",
            super::dict::CID_MAX
        ))));
    }
    let mut cids: BTreeSet<u32> = seen.codes.clone();
    cids.insert(0);
    let rounds = seen.firsts.values().map(BTreeSet::len).max().unwrap_or(0);
    let mut picks: BTreeMap<u32, Pick> = BTreeMap::new();
    let mut fonts = new_fonts()?;
    for round in 0..rounds.max(1) {
        if round > 0 {
            fonts = new_fonts()?;
        }
        for &cid in &cids {
            let hint = seen.firsts.get(&cid).and_then(|h| h.iter().nth(round));
            if round > 0 && hint.is_none() {
                continue;
            }
            if let Some(&(raw, len)) = hint
                && let Err(r) = fonts.cid_code(font, cid, raw, len)
            {
                return refused(&r, id).map(Err);
            }
            let pick = match fonts.pick_glyph(font, cid) {
                Ok(p) => p,
                Err(r) => return refused(&r, id).map(Err),
            };
            if *picks.entry(cid).or_insert(pick) != pick {
                return Ok(Err(Reason::Cmap));
            }
        }
    }
    // Ширины — те, с которыми рендер ставит следующий знак: `/W`, `/DW` (Т4).
    let mut entries = Vec::with_capacity(picks.len());
    let mut empty = Vec::new();
    for (&cid, pick) in &picks {
        let w = match font.width(cid) {
            Some(w) => w * 1000.0,
            None => match fonts.metrics(font, cid) {
                Ok(m) => m.advance,
                Err(r) => return refused(&r, id).map(Err),
            },
        };
        let aw = (w * upem / 1000.0).round().clamp(0.0, 65535.0) as u16;
        // Пустые глифы 1…PAD подстановки рисуют ничего — как `draw == false` (Т2).
        let slot = if !pick.draw || (1..=cjk::PAD).contains(&pick.gid) {
            if seen.codes.contains(&cid) {
                empty.push(cid);
            }
            Slot::Empty { aw }
        } else if pick.gid == 0 {
            Slot::Notdef
        } else {
            match u16::try_from(pick.gid) {
                Ok(gid) => Slot::Glyph { gid, aw },
                Err(_) => return Ok(Err(Reason::Subset("GID is greater than 65535".into()))),
            }
        };
        entries.push((cid, slot));
    }
    let had = font
        .value
        .dict()
        .is_some_and(|d| d.contains_key(b"ToUnicode"));
    let tounicode = if had {
        None
    } else {
        to_unicode(&fonts, font, library, source, seen, &picks)
    };
    Ok(Ok(Glyphs {
        entries,
        empty,
        tounicode,
    }))
}

/// Пространства кодов CMap шрифта, если все они двухбайтовые: `ToUnicode` пишется только с ними
/// — его пространство согласовано с кодировкой шрифта (ISO 32000-2 §9.10.3, «shall»; ревью
/// диффа П2, Д1). `Identity-H/V` — `<0000> <FFFF>`; предопределённая — по её тексту в
/// `ifpdf-content` ([`predefined_two_byte`]); смешанные длины и CMap-поток (пространств
/// `ifpdf-content` не отдаёт) — `None`, `ToUnicode` не пишется.
fn two_byte_spaces(kind: Option<&CMapKind>) -> Option<Vec<(u64, u64)>> {
    match kind {
        Some(CMapKind::IdentityH | CMapKind::IdentityV) => Some(vec![(0, 0xFFFF)]),
        Some(CMapKind::Predefined(name)) => {
            predefined_two_byte(std::str::from_utf8(name.as_bytes()).ok()?)
        }
        _ => None,
    }
}

/// Пространства предопределённой CMap `name` (с основой `usecmap`), если все — по два байта.
pub(crate) fn predefined_two_byte(name: &str) -> Option<Vec<(u64, u64)>> {
    let spaces = predefined_spaces(name, 0)?;
    (!spaces.is_empty() && spaces.iter().all(|(len, ..)| *len == 2))
        .then(|| spaces.into_iter().map(|(_, lo, hi)| (lo, hi)).collect())
}

/// Пространства (длина, нижний, верхний) предопределённой CMap по её тексту; `None` — нет
/// текста или он не разобран.
fn predefined_spaces(name: &str, depth: usize) -> Option<Vec<(usize, u64, u64)>> {
    if depth > 4 {
        return None;
    }
    let blob = ifpdf_content::cmap::blob().ok()?;
    let (_, at, len, _) = ifpdf_content::cmap::index().find(|e| e.0 == name)?;
    let text = String::from_utf8_lossy(blob.get(at..at.checked_add(len)?)?);
    let mut out = Vec::new();
    if let Some(i) = text.find("usecmap") {
        let slash = text[..i].rfind('/')?;
        out.extend(predefined_spaces(text[slash + 1..i].trim(), depth + 1)?);
    }
    let hex = |t: &str| -> Option<(usize, u64)> {
        let h = t.strip_prefix('<')?.strip_suffix('>')?;
        (h.len() % 2 == 0 && (2..=16).contains(&h.len()))
            .then(|| u64::from_str_radix(h, 16).ok().map(|v| (h.len() / 2, v)))?
    };
    let mut rest = &text[..];
    while let Some(b) = rest.find("begincodespacerange") {
        let after = &rest[b + "begincodespacerange".len()..];
        let e = after.find("endcodespacerange")?;
        let tokens: Vec<&str> = after[..e].split_whitespace().collect();
        for pair in tokens.chunks(2) {
            let (n, lo) = hex(pair.first()?)?;
            let (m, hi) = hex(pair.get(1)?)?;
            if n != m {
                return None;
            }
            out.push((n, lo, hi));
        }
        rest = &after[e..];
    }
    Some(out)
}

/// `ToUnicode` по юникоду, через который селектор нашёл глиф CID (Т6): первый юникод
/// списка CID (`cidtable`), у которого есть глиф подстановки; записи — по всем кодам строки
/// этого CID. Только у CMap с двухбайтовыми пространствами ([`two_byte_spaces`]).
fn to_unicode(
    fonts: &Fonts<'_, '_>,
    font: &Arc<Font>,
    library: &Library,
    source: &Arc<[u8]>,
    seen: &Seen,
    picks: &BTreeMap<u32, Pick>,
) -> Option<Vec<u8>> {
    let spaces = two_byte_spaces(font.cmap.as_ref())?;
    let state = fonts.states.get(&key_of(font))?;
    let Some(Selector::CidSubst {
        lists: Some(lists), ..
    }) = state.selector.as_ref()
    else {
        return None;
    };
    let mut face = Face::new(library, Arc::clone(source)).ok()?;
    let mut map: BTreeMap<u64, u32> = BTreeMap::new();
    let mut lens: BTreeSet<u8> = BTreeSet::new();
    for (cid, raws) in &seen.raws {
        let Some(pick) = picks.get(cid).filter(|p| p.draw && p.gid != 0) else {
            continue;
        };
        let Some(list) = lists.get(*cid) else {
            continue;
        };
        let found = list
            .iter()
            .map(|&u| (u, face.char_index(u).unwrap_or(0)))
            .find(|(_, gid)| *gid != 0);
        let Some((u, _)) = found.filter(|(_, gid)| *gid == pick.gid) else {
            continue;
        };
        for &(raw, len) in raws {
            lens.insert(len);
            map.insert(raw, u);
        }
    }
    match (lens.len(), lens.first()) {
        (1, Some(&len)) if !map.is_empty() => Some(super::dict::to_unicode_n(len, &spaces, &map)),
        _ => None,
    }
}
