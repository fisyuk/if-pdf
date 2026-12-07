//! Выбор глифа (бриф S1-18, Р6; research/25 §12.2–§12.4).

use std::sync::Arc;

use ifpdf_content::cmap::ToUnicode;
use ifpdf_freetype::Face;

use crate::cidtable::Lists;
use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, WIN_ANSI};
use crate::info::{EncodingSpec, Info};
use crate::{Refusal, agl};

/// FreeType `FT_ENCODING_*` встроенных кодировок Type 1 и CFF
/// (`include/freetype/freetype.h`): ADOB, ADBE, ADBC, lat1.
const BUILTIN: [u32; 4] = [
    u32::from_be_bytes(*b"ADOB"),
    u32::from_be_bytes(*b"ADBE"),
    u32::from_be_bytes(*b"ADBC"),
    u32::from_be_bytes(*b"lat1"),
];

/// Символьные по имени `/BaseFont` (без префикса подмножества, §12.2 п. 3).
pub(crate) const SYMBOLIC_NAMES: [&[u8]; 4] =
    [b"Symbol", b"Wingdings2", b"Wingdings", b"ZapfDingbats"];

/// The glyph of a code: the GID and whether it is drawn (the empty glyph 0 of a nonsymbolic
/// TrueType).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pick {
    pub gid: u32,
    pub draw: bool,
}

/// Таблица кодировки по имени.
fn table(name: &[u8]) -> Option<&'static [&'static str; 256]> {
    match name {
        b"WinAnsiEncoding" => Some(&WIN_ANSI),
        b"MacRomanEncoding" => Some(&MAC_ROMAN),
        b"MacExpertEncoding" => Some(&MAC_EXPERT),
        b"StandardEncoding" => Some(&STANDARD),
        _ => None,
    }
}

fn names_of(t: &[&str; 256]) -> Vec<Option<Vec<u8>>> {
    t.iter()
        .map(|n| (!n.is_empty()).then(|| n.as_bytes().to_vec()))
        .collect()
}

/// Символьный по имени `/BaseFont` — имя целиком: с префиксом подмножества
/// (`ABCDEF+Symbol`) gs шрифт символьным не делает ни у TrueType, ни у Type 1 (замер,
/// `measurements.md`, «Семейства A5: правила кодировок»; `research/25` §12.2 п. 3
/// говорит обратное).
pub(crate) fn symbolic_name(info: &Info) -> bool {
    SYMBOLIC_NAMES.contains(&info.base_font.as_slice())
}

/// Код таблицы: имя или встроенная кодировка программы.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Name(Vec<u8>),
    Builtin,
}

/// Правила выбора шрифта, построенные по словарю и граням один раз.
#[derive(Clone, Debug)]
pub(crate) enum Selector {
    TrueType {
        symbolic: bool,
        /// Выбранный cmap (платформа, кодировка); `None` — выбор FreeType.
        cmap: Option<(u16, u16)>,
        names: Vec<Option<Vec<u8>>>,
        /// Правила ISO 32000-1 §9.6.6.4 предписывают выбор однозначно (флаги по табл.
        /// 123, абзацы §9.6.6.4 не спорят): Mac OS Roman табл. 115 в пути «имя → код →
        /// (1,0)», `.notdef` из `post` рисуется, (3,0) — все четыре диапазона. Иначе —
        /// чтение gs (решение Ильи 2026-11-29 «стандарт сильнее gs»).
        standard: bool,
    },
    Simple {
        slots: Vec<Slot>,
        builtin: Option<u32>,
        /// Имени нет в программе — имя того же юникода по AGL (чтение gs, `research/25`
        /// §12.3 п. 2); по стандарту — `.notdef` (§9.6.6.2).
        agl: bool,
    },
    CidTrueType {
        map: Option<Arc<[u8]>>,
    },
    CidCff,
    /// Невстроенный CID-шрифт — PDFE CJK Sans (бриф S1-41, Р7; правило gs по замеру,
    /// `measurements.md`, «Шаг 3.2»): `/ToUnicode` кода → списки юникодов CID по ROS
    /// потомка ([`crate::cidtable`]) → GID = CID.
    CidSubst {
        lists: Option<Arc<Lists>>,
        tounicode: Option<Arc<ToUnicode>>,
    },
}

/// Код строки к выбору глифа CID-шрифта (бриф S1-41, Р2, Р7): значение и длина кода до CMap
/// и notdef-запись CMap для него. Без кода (`None`) — выбор по CID.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Hint {
    pub raw: Option<(u64, u8)>,
    pub notdef: Option<u32>,
}

/// Пункт стандарта у CID без глифа в CIDFont (Р2): стандарт — глиф notdef-записи кода,
/// иначе CID 0; gs рисует глиф 0, и даже при notdef-CID 0 — не так, как свой глиф CID 0
/// (край на пиксель иначе при 72–300 dpi; замер S1-41, шаг 3.5, `Ш-gid-past-end`).
pub(crate) const CID_NOTDEF_CLAUSE: &str = "CID without a glyph in the CIDFont is the notdef entry of the code, otherwise CID 0 (ISO 32000-1 §9.7.6.3)";

/// GID CID по `CIDToGIDMap` (нет карты или CID за картой — сам CID, табл. 117).
fn mapped_gid(map: Option<&[u8]>, cid: u32) -> u32 {
    match map {
        Some(m) => {
            let at = 2 * cid as usize;
            match (m.get(at), m.get(at + 1)) {
                (Some(&hi), Some(&lo)) => u32::from(u16::from_be_bytes([hi, lo])),
                _ => cid,
            }
        }
        None => cid,
    }
}

/// Глиф юникода `u` в cmap грани (выбран Unicode); нет — 0.
fn unicode_gid(face: &mut Face<'_>, u: u32) -> Result<u32, Refusal> {
    found(face.char_index(u))
}

/// Имена кодировки TrueType после правил §12.2 (кроме дроп-случая symbolic).
fn tt_names(spec: &EncodingSpec) -> Vec<Option<Vec<u8>>> {
    let mut names = names_of(&WIN_ANSI);
    match spec {
        EncodingSpec::None => {}
        EncodingSpec::Name(n) => {
            if let Some(t) = table(n) {
                names = names_of(t);
            }
        }
        EncodingSpec::Dict { base, differences } => {
            names = match base.as_deref().and_then(table) {
                Some(t) => names_of(t),
                None => names_of(&STANDARD),
            };
            for (code, name) in differences.iter().flat_map(|d| d.iter()) {
                if let Some(slot) = names.get_mut(usize::from(*code)) {
                    *slot = Some(name.clone());
                }
            }
        }
    }
    names
}

impl Selector {
    /// Правила по словарю и грани; выбирает cmap грани. `cmaps` — подтаблицы файла
    /// ([`crate::sfnt::cmap_records`]): у TrueType в правилах §12.2 только они, без
    /// Unicode-таблицы, которую FreeType синтезирует по `post` (gs её не видит, замер
    /// семейства К: `К-mac-currency`, `К-sym-10-winansi`).
    ///
    /// `gs` — правила чтения gs там, где правило стандарта иное (решение Ильи 2026-11-29
    /// «стандарт сильнее gs»): выбор gs нужен, только чтобы узнать, где глиф по стандарту
    /// не тот, что у gs (`pdf.by_standard`, бриф S1-18, шаг 5).
    pub(crate) fn new(
        info: &Info,
        face: &mut Face<'_>,
        truetype: bool,
        cmaps: Option<&[(u16, u16)]>,
        gs: bool,
    ) -> Selector {
        if let Some(cid) = &info.cid {
            if info.program.is_none() {
                return Selector::CidSubst {
                    lists: cid.ordering.as_deref().and_then(crate::cidtable::lists),
                    tounicode: info.tounicode.clone(),
                };
            }
            return if cid.truetype {
                Selector::CidTrueType {
                    map: cid.cid_to_gid.clone(),
                }
            } else {
                Selector::CidCff
            };
        }
        let maps: Vec<(u16, u16)> = face
            .charmaps()
            .iter()
            .map(|c| (c.platform_id, c.encoding_id))
            .filter(|m| !truetype || cmaps.is_none_or(|file| file.contains(m)))
            .collect();
        if truetype {
            let flag_sym = info.flags & 4 != 0;
            let flag_non = info.flags & 32 != 0;
            // Ровно один из флагов 4 и 32 (ISO 32000-1, табл. 123): иначе вход нарушает
            // стандарт, и флаги читаются как у gs (`research/25` §12.2 пп. 1–3).
            let well_formed = flag_sym != flag_non;
            let named = matches!(&info.encoding, EncodingSpec::Name(n)
                if n == b"WinAnsiEncoding" || n == b"MacRomanEncoding");
            // Невстроенный под `/Type1`: коды → имена по правилам Type 1 (встроенная
            // кодировка шрифтов карты — StandardEncoding, ISO 32000-1 табл. 111 и
            // приложение D), имя → глиф подстановки — как у nonsymbolic TrueType.
            let substitute1 = info.type1 && info.program.is_none();
            let mut symbolic = flag_sym;
            if substitute1 {
                symbolic = false;
            } else if !well_formed || gs {
                // gs читает флаги так при любых флагах (`research/25` §12.2 пп. 1–3).
                if info.encoding.present() && flag_non {
                    symbolic = false;
                }
                if symbolic_name(info) {
                    symbolic = true;
                }
            }
            // §9.6.6.4: первый абзац (таблица имён) — при `/MacRomanEncoding`,
            // `/WinAnsiEncoding` или флаге Nonsymbolic; второй (сам код через (3,0) или
            // (1,0)) — без `/Encoding` или при флаге Symbolic. Предписан ровно один —
            // правило стандарта; оба (nonsymbolic без `/Encoding`, symbolic с именем
            // кодировки) — стандарт спорит сам с собой, правило gs.
            let first = named || !symbolic;
            let second = !info.encoding.present() || symbolic;
            let standard = !gs && !substitute1 && well_formed && first != second;
            // Невстроенный под `/Type1` без `/Encoding`: по стандарту встроенная — у gs
            // WinAnsi (`tt_names`).
            let mut names = if substitute1 && !info.encoding.present() && !gs {
                names_of(&STANDARD)
            } else {
                tt_names(&info.encoding)
            };
            // §9.6.6.4: у словаря `/Encoding` пустые места после `/BaseEncoding` и
            // `/Differences` — из StandardEncoding («Finally, any undefined entries in the
            // table shall be filled using StandardEncoding»): 12 кодов MacRoman, 34
            // MacExpert. gs не дополняет (замер `К-fill-*`; ревью диффа шага 4, Н4).
            // Битый `/Differences` (`None`) — вход вне стандарта: как gs, без дополнения
            // (короткое повторное ревью, Н4).
            let filled = matches!(
                info.encoding,
                EncodingSpec::Dict {
                    differences: Some(_),
                    ..
                }
            );
            if standard && !symbolic && filled {
                for (slot, fill) in names.iter_mut().zip(names_of(&STANDARD)) {
                    if slot.is_none() {
                        *slot = fill;
                    }
                }
            }
            // Symbolic без (3,0) с `/Encoding`: по стандарту `/Encoding` не действует и
            // код идёт через (1,0); без (1,0) стандарт выбор оставляет читателю — как
            // gs: nonsymbolic, WinAnsi или MacRoman, `/Differences` отброшены (§12.2 п. 4).
            let raw10 = standard && maps.contains(&(1, 0));
            if symbolic && !maps.contains(&(3, 0)) && info.encoding.present() && !raw10 {
                symbolic = false;
                names = names_of(if maps.contains(&(3, 1)) {
                    &WIN_ANSI
                } else {
                    &MAC_ROMAN
                });
            }
            let order: [(u16, u16); 4] = if symbolic {
                [(3, 0), (1, 0), (3, 0), (3, 10)]
            } else {
                [(3, 1), (1, 0), (3, 0), (3, 10)]
            };
            let cmap = order.into_iter().find(|p| maps.contains(p));
            let sel = Selector::TrueType {
                symbolic,
                cmap,
                names,
                standard,
            };
            sel.apply(face);
            return sel;
        }
        let builtin = face
            .charmaps()
            .iter()
            .find(|c| BUILTIN.contains(&c.encoding))
            .map(|c| c.encoding);
        // Программа встроена (невстроенный идёт через карту — TrueType). ISO 32000-1:
        // имя кодировки заменяет встроенную у любого шрифта (табл. 111, §9.6.6.1; gs у
        // Symbol, ZapfDingbats и Wingdings берёт встроенную — `research/25` §12.3);
        // словарь без `/BaseEncoding` у встроенного — разница от встроенной (табл. 114;
        // gs у nonsymbolic берёт StandardEncoding).
        // gs (`research/25` §12.3): имя кодировки у символьного по `/BaseFont` —
        // встроенная; словарь без `/BaseEncoding` у nonsymbolic — StandardEncoding (флаги
        // 4 и 32 вместе — как symbolic: замерить).
        let symbolic = info.flags & 4 != 0 || symbolic_name(info);
        let slots: Vec<Slot> = match &info.encoding {
            EncodingSpec::None => vec![Slot::Builtin; 256],
            EncodingSpec::Name(_) if gs && symbolic_name(info) => vec![Slot::Builtin; 256],
            EncodingSpec::Name(n) => match table(n) {
                Some(t) => names_of(t)
                    .into_iter()
                    .map(|n| n.map_or(Slot::Builtin, Slot::Name))
                    .collect(),
                None => vec![Slot::Builtin; 256],
            },
            EncodingSpec::Dict {
                differences: None, ..
            } => vec![Slot::Builtin; 256],
            EncodingSpec::Dict {
                base,
                differences: Some(diff),
            } => {
                let mut base = base.as_deref().and_then(table);
                if gs && base.is_none() && !symbolic {
                    base = Some(&STANDARD);
                }
                let mut slots: Vec<Slot> = match base {
                    Some(t) => names_of(t)
                        .into_iter()
                        .map(|n| n.map_or(Slot::Name(b".notdef".to_vec()), Slot::Name))
                        .collect(),
                    None => vec![Slot::Builtin; 256],
                };
                for (code, name) in diff.iter() {
                    if let Some(slot) = slots.get_mut(usize::from(*code)) {
                        *slot = Slot::Name(name.clone());
                    }
                }
                slots
            }
        };
        let sel = Selector::Simple {
            slots,
            builtin,
            agl: gs,
        };
        sel.apply(face);
        sel
    }

    /// Байт правил: записи таблиц кодов и имена (у CID — карта в счёте сведений).
    pub(crate) fn weight(&self) -> usize {
        let names = |n: &Option<Vec<u8>>| n.as_ref().map_or(0, Vec::len);
        match self {
            Selector::TrueType { names: list, .. } => {
                list.len() * std::mem::size_of::<Option<Vec<u8>>>()
                    + list.iter().map(names).sum::<usize>()
            }
            Selector::Simple { slots, .. } => {
                slots.len() * std::mem::size_of::<Slot>()
                    + slots
                        .iter()
                        .map(|s| match s {
                            Slot::Name(n) => n.len(),
                            Slot::Builtin => 0,
                        })
                        .sum::<usize>()
            }
            Selector::CidTrueType { .. } | Selector::CidCff | Selector::CidSubst { .. } => 0,
        }
    }

    /// Откат А6 S1-41 «таблица CID → Unicode снята»: у подстановки CID — GID = CID.
    pub(crate) fn drop_cid_table(&mut self) {
        if let Selector::CidSubst { lists, .. } = self {
            *lists = None;
        }
    }

    /// Выбрать cmap на грани (после открытия грани заново).
    pub(crate) fn apply(&self, face: &mut Face<'_>) {
        let maps = face.charmaps();
        let index = match self {
            Selector::TrueType {
                cmap: Some((p, e)), ..
            } => maps
                .iter()
                .position(|c| c.platform_id == *p && c.encoding_id == *e),
            Selector::Simple {
                builtin: Some(enc), ..
            } => maps.iter().position(|c| c.encoding == *enc),
            _ => None,
        };
        if let Some(i) = index {
            let _ = face.select_charmap(i);
        }
    }

    /// Глиф кода. `GsOnly` — GID простого TrueType ≥ `num_glyphs` (Р6). Второе — глиф по
    /// стандарту не тот, что у gs (CID без глифа, [`CID_NOTDEF_CLAUSE`]).
    pub(crate) fn pick(
        &self,
        face: &mut Face<'_>,
        code: u32,
        hint: Hint,
    ) -> Result<(Pick, bool), Refusal> {
        let pick = match self {
            Selector::TrueType {
                symbolic,
                cmap,
                names,
                standard,
            } => {
                let (gid, by_post) = tt_gid(face, *symbolic, *cmap, names, code, *standard)?;
                // Глиф 0 nonsymbolic gs рисует пустым; `.notdef`, найденный в `post`, по
                // ISO 32000-1 §9.6.6.4 — «associated glyph description shall be used».
                Pick {
                    gid,
                    draw: *symbolic || gid != 0 || (*standard && by_post),
                }
            }
            Selector::Simple {
                slots,
                builtin,
                agl,
            } => {
                let slot = usize::try_from(code)
                    .ok()
                    .and_then(|c| slots.get(c))
                    .cloned()
                    .unwrap_or(Slot::Builtin);
                ps_pick(face, slot, builtin.is_some(), code, *agl)?
            }
            Selector::CidTrueType { map } => {
                let n = face.num_glyphs();
                let gid = mapped_gid(map.as_deref(), code);
                if gid >= n {
                    // CID без глифа (§9.7.6.3, абз. 1): notdef-запись кода, иначе CID 0;
                    // gs рисует глиф 0 (замер S1-41, шаг 2.1) иначе, чем свой CID 0 (шаг
                    // 3.5): запись «по стандарту» — всегда.
                    let gid = [hint.notdef, Some(0)]
                        .into_iter()
                        .flatten()
                        .map(|cid| mapped_gid(map.as_deref(), cid))
                        .find(|&g| g < n)
                        .unwrap_or(0);
                    return Ok((Pick { gid, draw: true }, true));
                }
                Pick { gid, draw: true }
            }
            Selector::CidCff => Pick {
                gid: code,
                draw: true,
            },
            Selector::CidSubst { lists, tounicode } => {
                let n = face.num_glyphs();
                let told = match (hint.raw, tounicode) {
                    (Some((raw, len)), Some(t)) => t.get(usize::from(len), raw),
                    _ => None,
                };
                let gid = match told {
                    // Назначение длиннее двух байт — gs глифа не находит (замер, «Шаг 3.2»).
                    Some(Some(u)) => unicode_gid(face, u)?,
                    Some(None) => 0,
                    None => match lists.as_ref().and_then(|l| l.get(code)) {
                        Some(list) => {
                            let mut gid = 0;
                            for &u in list {
                                gid = unicode_gid(face, u)?;
                                if gid != 0 {
                                    break;
                                }
                            }
                            gid
                        }
                        None if code < n => code,
                        None => 0,
                    },
                };
                // `.notdef` подстановки gs не рисует (Р7, замер 4).
                Pick {
                    gid,
                    draw: gid != 0,
                }
            }
        };
        if matches!(self, Selector::TrueType { .. }) && pick.gid >= face.num_glyphs() {
            return Err(Refusal::GsOnly("GID past num_glyphs"));
        }
        Ok((pick, false))
    }
}

/// Поиск FreeType: отказ бюджета памяти — `Limit` (ревью диффа S1-18, п. 8).
fn found<T>(result: Result<T, ifpdf_freetype::Error>) -> Result<T, Refusal> {
    result.map_err(|e| crate::face_error(&e))
}

/// Имя в программе: `FT_Get_Name_Index` с проверкой (0 — не найдено, кроме `.notdef`).
fn by_name(face: &mut Face<'_>, name: &[u8]) -> Result<Option<u32>, Refusal> {
    let Ok(text) = std::str::from_utf8(name) else {
        return Ok(None);
    };
    let gid = found(face.name_index(text))?;
    Ok((gid != 0 || text == ".notdef").then_some(gid))
}

/// Имя в `post` TrueType: как [`by_name`], но `.notdef` найден, только если у грани
/// есть имена глифов (ревью диффа шага 4, Н7). Без имён (`post` 3.0, флаг грани
/// `GLYPH_NAMES` снят) `FT_Get_Name_Index` даёт 0 для любого имени; gs тогда идёт дальше,
/// к самому коду (замер `К-notdef-post3`: глиф кода 0x41).
fn post_name(face: &mut Face<'_>, name: &[u8]) -> Result<Option<u32>, Refusal> {
    if name == b".notdef" && !face.has_glyph_names() {
        return Ok(None);
    }
    by_name(face, name)
}

/// Код в Mac OS Roman (ISO 32000-1 §9.6.6.4, табл. 115): MacRomanEncoding приложения D,
/// `currency` заменён на `Euro` (219), плюс 15 кодов табл. 115.
fn mac_os_roman(name: &[u8]) -> Option<u32> {
    const EXTRA: [(&str, u32); 16] = [
        ("notequal", 173),
        ("infinity", 176),
        ("lessequal", 178),
        ("greaterequal", 179),
        ("partialdiff", 182),
        ("summation", 183),
        ("product", 184),
        ("pi", 185),
        ("integral", 186),
        ("Omega", 189),
        ("radical", 195),
        ("approxequal", 197),
        ("Delta", 198),
        ("lozenge", 215),
        ("Euro", 219),
        ("apple", 240),
    ];
    if let Some(&(_, code)) = EXTRA.iter().find(|(n, _)| n.as_bytes() == name) {
        return Some(code);
    }
    if name == b"currency" {
        return None;
    }
    MAC_ROMAN
        .iter()
        .position(|n| n.as_bytes() == name)
        .and_then(|c| u32::try_from(c).ok())
}

/// GID кода и найден ли он по имени в `post`.
fn tt_gid(
    face: &mut Face<'_>,
    symbolic: bool,
    cmap: Option<(u16, u16)>,
    names: &[Option<Vec<u8>>],
    code: u32,
    standard: bool,
) -> Result<(u32, bool), Refusal> {
    let raw = |face: &mut Face<'_>| found(face.char_index(code)).map(|gid| (gid, false));
    if symbolic {
        let gid = found(face.char_index(code))?;
        if gid == 0 && cmap == Some((3, 0)) {
            // gs: только 0x00 и 0xF0; ISO 32000-1 §9.6.6.4 — ещё 0xF1 и 0xF2.
            let highs: &[u32] = if standard {
                &[0xF000, 0xF100, 0xF200]
            } else {
                &[0xF000]
            };
            for high in highs {
                let gid = found(face.char_index(code | high))?;
                if gid != 0 {
                    return Ok((gid, false));
                }
            }
            return Ok((0, false));
        }
        return Ok((gid, false));
    }
    let name = usize::try_from(code)
        .ok()
        .and_then(|c| names.get(c))
        .cloned()
        .flatten();
    match (cmap, name) {
        (Some((3, 1) | (3, 10)), Some(name)) => {
            if let Some(u) = agl::unicode(&name) {
                let gid = found(face.char_index(u))?;
                if gid != 0 {
                    return Ok((gid, false));
                }
            }
            if agl::uni(&name).is_some() {
                // `uniXXXX` не в cmap: gs — глиф 0, без `post` и без самого кода
                // (`research/25` §23 п. 3; замер `К-agl-uniE000`). ISO 32000-1 §9.6.6.4
                // велит искать имя в `post`; дальше выбор читателя — как gs.
                if standard && let Some(gid) = post_name(face, &name)? {
                    return Ok((gid, true));
                }
                return Ok((0, false));
            }
            if let Some(gid) = post_name(face, &name)? {
                return Ok((gid, true));
            }
            raw(face)
        }
        (Some((1, 0)), Some(name)) => {
            // Имя → код: по стандарту Mac OS Roman (табл. 115), у gs — MacRomanEncoding
            // приложения D (`К-mac-currency`: gs — Euro кода 0xDB, стандарт — `post`).
            let mac = if standard {
                mac_os_roman(&name)
            } else {
                MAC_ROMAN
                    .iter()
                    .position(|n| n.as_bytes() == name)
                    .and_then(|c| u32::try_from(c).ok())
            };
            if let Some(mac) = mac {
                let gid = found(face.char_index(mac))?;
                if gid != 0 {
                    return Ok((gid, false));
                }
            }
            if let Some(gid) = post_name(face, &name)? {
                return Ok((gid, true));
            }
            // Нет и в `post` — сам код через cmap, как у (3,1): замер семейства К
            // (`К-mac-dagger`: имени нет ни в MacRoman-коде грани, ни в `post` — gs
            // рисует глиф кода 0x41); ISO 32000-1 §9.6.6.4 здесь оставляет выбор читателю.
            raw(face)
        }
        _ => raw(face),
    }
}

fn ps_pick(
    face: &mut Face<'_>,
    slot: Slot,
    has_builtin: bool,
    code: u32,
    agl: bool,
) -> Result<Pick, Refusal> {
    let notdef = |face: &mut Face<'_>| {
        Ok(match by_name(face, b".notdef")? {
            Some(gid) => Pick { gid, draw: true },
            None => Pick {
                gid: 0,
                draw: false,
            },
        })
    };
    let name = match slot {
        Slot::Builtin => {
            if has_builtin {
                let gid = found(face.char_index(code))?;
                if gid != 0 {
                    return Ok(Pick { gid, draw: true });
                }
            }
            return notdef(face);
        }
        Slot::Name(name) => name,
    };
    if let Some(gid) = by_name(face, &name)? {
        return Ok(Pick { gid, draw: true });
    }
    // Имени нет в программе — `.notdef` (ISO 32000-1 §9.6.6.2: «the .notdef glyph shall
    // be substituted»; gs ищет ещё имена того же юникода по AGL — `research/25` §12.3 п. 2,
    // e14: `/uni00C0` и `/Agrave` при глифе `uni00c0`).
    if agl && let Some(u) = agl::unicode(&name) {
        let upper = format!("uni{u:04X}");
        let lower = format!("uni{u:04x}");
        let names = agl::names(u).iter().copied();
        for other in names.chain([upper.as_str(), lower.as_str()]) {
            if other.as_bytes() != name.as_slice()
                && let Some(gid) = by_name(face, other.as_bytes())?
            {
                return Ok(Pick { gid, draw: true });
            }
        }
    }
    notdef(face)
}
