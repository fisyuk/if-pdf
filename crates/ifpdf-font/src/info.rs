//! Сведения словаря шрифта для выбора программы и глифа (бриф S1-18, Р5, Р6):
//! `/Subtype`, `/BaseFont`, `/Flags`, `/Encoding`, поток программы, CID-потомок.

use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::cmap::ToUnicode;
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, ObjId, Object, Value};

use crate::program::Key;
use crate::{Meter, Refusal};

/// Значение после разыменования ссылок (не глубже 8); ссылка в никуда — `None`.
pub(crate) fn resolve(doc: &Document, value: Value) -> Result<Option<Value>, Refusal> {
    let mut value = value;
    for _ in 0..8 {
        match value.object() {
            Some(Object::Ref(id)) => match doc.value(*id).map_err(Refusal::Pdf)? {
                Some(next) => value = next,
                None => return Ok(None),
            },
            _ => return Ok(Some(value)),
        }
    }
    Ok(None)
}

/// Ключ словаря после разыменования.
pub(crate) fn get(doc: &Document, value: &Value, key: &[u8]) -> Result<Option<Value>, Refusal> {
    match value.key(key) {
        Some(v) => resolve(doc, v),
        None => Ok(None),
    }
}

fn name_of(value: &Option<Value>) -> Option<Vec<u8>> {
    value
        .as_ref()
        .and_then(|v| v.object())
        .and_then(Object::as_name)
        .map(<[u8]>::to_vec)
}

fn int_of(value: &Option<Value>) -> Option<i64> {
    match value.as_ref().and_then(|v| v.object()) {
        Some(Object::Int(i)) => Some(*i),
        Some(Object::Real(r)) => Some(r.value() as i64),
        _ => None,
    }
}

/// Коды 0…255 `/Differences` и имена: по коду — последнее имя массива, по
/// возрастанию кода (ревью диффа S1-18, п. 1: прочие коды выбору глифа не нужны).
pub(crate) type Differences = Arc<[(u8, Vec<u8>)]>;

/// `/Encoding` простого шрифта.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EncodingSpec {
    None,
    Name(Vec<u8>),
    Dict {
        base: Option<Vec<u8>>,
        /// `None` — элемент `/Differences` не имя и не целое (§12.3).
        differences: Option<Differences>,
    },
}

impl EncodingSpec {
    pub(crate) fn present(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// Байты имён, которые копируются с каждой выдачей (`/Encoding` или
    /// `/BaseEncoding`); `/Differences` — общий `Arc`, в счёт не входит.
    fn copied(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Name(name) => name.len(),
            Self::Dict { base, .. } => base.as_ref().map_or(0, Vec::len),
        }
    }
}

/// CID-потомок Type0.
#[derive(Clone, Debug)]
pub(crate) struct CidInfo {
    /// `CIDFontType2` — TrueType, иначе CFF.
    pub truetype: bool,
    pub cid_to_gid: Option<Arc<[u8]>>,
    /// `/Ordering` `/CIDSystemInfo` потомка при `/Registry (Adobe)`: списки юникодов
    /// подстановки (бриф S1-41, Р7).
    pub ordering: Option<Vec<u8>>,
}

/// Сведения шрифта.
#[derive(Clone, Debug)]
pub(crate) struct Info {
    pub base_font: Vec<u8>,
    /// Словарь `/Type1` или `/MMType1`: у невстроенного (подстановка TrueType по карте)
    /// встроенная кодировка — StandardEncoding (ISO 32000-1, табл. 111 и приложение D).
    pub type1: bool,
    pub flags: i64,
    pub encoding: EncodingSpec,
    pub cid: Option<CidInfo>,
    /// Поток программы и ключ.
    pub program: Option<(Value, Key)>,
    /// `/ToUnicode` невстроенного CID-шрифта (выбор глифа подстановки, бриф S1-41, Р7);
    /// нет, не поток или не разобран — `None`.
    pub tounicode: Option<Arc<ToUnicode>>,
}

/// Разобранное за страницу по объектам (ревью диффа S1-18, пп. 1–2): общий
/// `/Encoding`, `/Differences` или `CIDToGIDMap` у N шрифтов разбирается и
/// распаковывается один раз; байты `/Differences` и карты — общий `Arc` и идут
/// в счёт `held` один раз, а имена `/Encoding` и `/BaseEncoding` копируются
/// и идут в счёт при каждой выдаче (короткая проверка S1-18, Н1).
#[derive(Default)]
pub(crate) struct Memo {
    encodings: HashMap<ObjId, Result<EncodingSpec, Refusal>>,
    differences: HashMap<ObjId, Result<Option<Differences>, Refusal>>,
    maps: HashMap<ObjId, Result<Arc<[u8]>, Refusal>>,
    tounicodes: HashMap<ObjId, Option<Arc<ToUnicode>>>,
}

/// Номер объекта, если значение — ссылка.
fn ref_of(value: Option<Value>) -> Option<ObjId> {
    match value.as_ref().and_then(Value::object) {
        Some(Object::Ref(id)) => Some(*id),
        _ => None,
    }
}

/// Поток целиком в счёт `budget`; больше — `Limit`. Второе — пик буфера: сумма старой
/// и новой ёмкости при росте (и при ошибке распаковки).
pub(crate) fn decode(
    doc: &Document,
    value: &Value,
    budget: usize,
) -> (Result<Vec<u8>, Refusal>, usize) {
    let Some(stream) = value.stream() else {
        return (Err(Refusal::Broken("font program is not a stream")), 0);
    };
    let mut out = Vec::new();
    let mut peak = 0usize;
    let mut work = Work::new(budget);
    let result = doc.decode(stream, budget, &mut work, |block| {
        let before = out.capacity();
        out.extend_from_slice(block);
        if out.capacity() != before {
            peak = peak.max(before.saturating_add(out.capacity()));
        }
    });
    peak = peak.max(out.capacity());
    (result.map(|_| out).map_err(Refusal::Pdf), peak)
}

/// Байт `CIDToGIDMap`, которые нужны: CID не больше 65 535 (CMap даёт 16-битные CID,
/// ISO 32000-1, приложение C), GID — по смещению 2·CID (§12.4).
pub(crate) const MAP_BYTES: usize = 2 * 65_536;

/// Начало потока `CIDToGIDMap` не длиннее [`MAP_BYTES`]; хвост отбрасывается.
/// Распаковка — с бюджетом 2·`MAP_BYTES`: у FlateDecode порция не больше 8 КиБ, и
/// при отказе бюджета начало уже собрано (замер gs: карта 10⁶ байт и CID 65 535 —
/// как карта 131 072 байт, `measurements.md`). Начало короче — цепочка, где бюджет
/// превысило промежуточное звено, или поток без фильтра: тогда весь поток в счёт
/// `budget`, но хранится только начало. Работа обеих попыток (выход всех звеньев) —
/// в счёт `programs`, хранимое начало — в счёт `held` (ревью диффа S1-18, п. 2).
fn map_prefix(
    doc: &Document,
    value: &Value,
    budget: usize,
    meter: &mut Meter,
) -> Result<Arc<[u8]>, Refusal> {
    let stream = value
        .stream()
        .ok_or(Refusal::Broken("CIDToGIDMap is not a stream"))?;
    let collect = |cap: usize| {
        let mut out = Vec::new();
        let mut delivered = 0usize;
        let mut work = Work::new(cap);
        let result = doc.decode(stream, cap, &mut work, |block| {
            delivered = delivered.saturating_add(block.len());
            let room = MAP_BYTES.saturating_sub(out.len());
            out.extend_from_slice(block.get(..room.min(block.len())).unwrap_or_default());
        });
        // Без фильтров счётчик работы не меняется: тогда работа — выданные байты.
        let spent = cap.saturating_sub(work.left()).max(delivered);
        (out, result, spent as u64)
    };
    let (out, result, spent) = collect(2 * MAP_BYTES);
    meter.work(spent)?;
    let out = match result {
        Ok(_) => out,
        Err(e) if e.kind == ifpdf_model::ErrorKind::Limit && out.len() == MAP_BYTES => out,
        Err(e) if e.kind == ifpdf_model::ErrorKind::Limit => {
            let (out, result, spent) = collect(budget);
            meter.work(spent)?;
            result.map_err(Refusal::Pdf)?;
            out
        }
        Err(e) => return Err(Refusal::Pdf(e)),
    };
    meter.hold(out.len())?;
    Ok(Arc::from(out))
}

/// `CIDToGIDMap` CID-потомка: поток — один раз на объект за страницу.
fn cid_to_gid(
    doc: &Document,
    descendant: &Value,
    budget: usize,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<Option<Arc<[u8]>>, Refusal> {
    let Some(map) = get(doc, descendant, b"CIDToGIDMap")? else {
        return Ok(None);
    };
    if map.stream().is_none() {
        return Ok(None);
    }
    let id = ref_of(descendant.key(b"CIDToGIDMap"));
    if let Some(id) = id
        && let Some(found) = memo.maps.get(&id)
    {
        return found.clone().map(Some);
    }
    let found = map_prefix(doc, &map, budget, meter);
    if let Some(id) = id {
        memo.maps.insert(id, found.clone());
    }
    found.map(Some)
}

/// Строка значения (после разыменования).
fn str_of(value: &Option<Value>) -> Option<Vec<u8>> {
    match value.as_ref().and_then(|v| v.object()) {
        Some(Object::Str(s)) => Some(s.clone()),
        _ => None,
    }
}

/// `/Ordering` потомка при `/Registry (Adobe)` (`/CIDSystemInfo`, табл. 116).
fn ordering(doc: &Document, descendant: &Value) -> Result<Option<Vec<u8>>, Refusal> {
    let Some(info) = get(doc, descendant, b"CIDSystemInfo")? else {
        return Ok(None);
    };
    let registry = str_of(&get(doc, &info, b"Registry")?);
    Ok(match registry.as_deref() {
        Some(b"Adobe") => str_of(&get(doc, &info, b"Ordering")?),
        _ => None,
    })
}

/// `/ToUnicode` шрифта `font`: поток — один разбор на объект за страницу, работа
/// распаковки — в счёт `programs`, записи — в счёт `held`. Не поток или не разобран —
/// `None` (выбор глифа — по таблице, как без `/ToUnicode`).
fn tounicode(
    doc: &Document,
    font: &Value,
    budget: usize,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<Option<Arc<ToUnicode>>, Refusal> {
    let Some(stream) = get(doc, font, b"ToUnicode")? else {
        return Ok(None);
    };
    if stream.stream().is_none() {
        return Ok(None);
    }
    let id = ref_of(font.key(b"ToUnicode"));
    if let Some(id) = id
        && let Some(found) = memo.tounicodes.get(&id)
    {
        return Ok(found.clone());
    }
    let (data, _) = decode(doc, &stream, budget);
    let found = match data {
        Ok(data) => {
            meter.work(data.len() as u64)?;
            match ifpdf_content::cmap::load_tounicode(&data) {
                Ok(t) => {
                    meter.hold(t.weight())?;
                    Some(Arc::new(t))
                }
                Err(_) => None,
            }
        }
        Err(Refusal::Pdf(_)) => None,
        Err(r) => return Err(r),
    };
    if let Some(id) = id {
        memo.tounicodes.insert(id, found.clone());
    }
    Ok(found)
}

/// `/Encoding` простого шрифта: по ссылке — один разбор на объект за страницу.
fn encoding(
    doc: &Document,
    font: &Value,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<EncodingSpec, Refusal> {
    let id = ref_of(font.key(b"Encoding"));
    if let Some(id) = id
        && let Some(found) = memo.encodings.get(&id)
    {
        if let Ok(spec) = found {
            meter.hold(spec.copied())?;
        }
        return found.clone();
    }
    let found = encoding_of(doc, font, memo, meter);
    if let Some(id) = id {
        memo.encodings.insert(id, found.clone());
    }
    found
}

fn encoding_of(
    doc: &Document,
    font: &Value,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<EncodingSpec, Refusal> {
    let Some(enc) = get(doc, font, b"Encoding")? else {
        return Ok(EncodingSpec::None);
    };
    if let Some(name) = enc.object().and_then(Object::as_name) {
        meter.hold(name.len())?;
        return Ok(EncodingSpec::Name(name.to_vec()));
    }
    if enc.dict().is_none() {
        return Ok(EncodingSpec::None);
    }
    let base = name_of(&get(doc, &enc, b"BaseEncoding")?);
    meter.hold(base.as_ref().map_or(0, Vec::len))?;
    let id = ref_of(enc.key(b"Differences"));
    if let Some(id) = id
        && let Some(found) = memo.differences.get(&id)
    {
        let differences = found.clone()?;
        return Ok(EncodingSpec::Dict { base, differences });
    }
    let found = match get(doc, &enc, b"Differences") {
        Ok(None) => Ok(Some(Arc::from(Vec::new()))),
        Ok(Some(diff)) => differences(doc, &diff, meter),
        Err(e) => Err(e),
    };
    if let Some(id) = id {
        memo.differences.insert(id, found.clone());
    }
    Ok(EncodingSpec::Dict {
        base,
        differences: found?,
    })
}

/// Разбор `/Differences` (§12.3): число — следующий код, имя — код и следующий;
/// хранятся только коды 0…255 (последнее имя кода), и байты имён до записи
/// проверяются по остатку `held`: массив из 10⁵ имён держит не больше 256.
fn differences(
    doc: &Document,
    diff: &Value,
    meter: &mut Meter,
) -> Result<Option<Differences>, Refusal> {
    let mut slots: Vec<Option<Vec<u8>>> = vec![None; 256];
    let mut bytes = 0usize;
    let mut code: i64 = 0;
    let mut i = 0;
    while let Some(item) = diff.item(i) {
        i += 1;
        let item = resolve(doc, item)?;
        match item.as_ref().and_then(|v| v.object()) {
            Some(Object::Int(n)) => code = *n,
            Some(Object::Name(name)) => {
                if let Some(slot) = usize::try_from(code).ok().and_then(|c| slots.get_mut(c)) {
                    bytes = bytes - slot.as_ref().map_or(0, Vec::len) + name.as_bytes().len();
                    meter.room(bytes)?;
                    *slot = Some(name.as_bytes().to_vec());
                }
                code = code.saturating_add(1);
            }
            _ => return Ok(None),
        }
    }
    let list: Vec<(u8, Vec<u8>)> = slots
        .into_iter()
        .zip(0u8..=255)
        .filter_map(|(name, code)| Some((code, name?)))
        .collect();
    meter.hold(list.len() * std::mem::size_of::<(u8, Vec<u8>)>() + bytes)?;
    Ok(Some(Arc::from(list)))
}

fn program_of(doc: &Document, descriptor: &Value) -> Result<Option<(Value, Key)>, Refusal> {
    for (name, key) in [
        (&b"FontFile"[..], Key::FontFile),
        (b"FontFile2", Key::FontFile2),
        (b"FontFile3", Key::FontFile3),
    ] {
        let Some(stream) = get(doc, descriptor, name)? else {
            continue;
        };
        if stream.stream().is_none() {
            continue;
        }
        let key = if key == Key::FontFile3 {
            match name_of(&get(doc, &stream, b"Subtype")?).as_deref() {
                Some(b"Type1C") => Key::FontFile3Type1C,
                Some(b"CIDFontType0C") => Key::FontFile3CidType0C,
                Some(b"OpenType") => Key::FontFile3OpenType,
                _ => Key::FontFile3,
            }
        } else {
            key
        };
        return Ok(Some((stream, key)));
    }
    Ok(None)
}

/// Сведения шрифта `font` (словарь уже разыменован); `budget` — предел
/// `CIDToGIDMap`; общие объекты страницы — по `memo`, счёт — `meter`.
pub(crate) fn read(
    doc: &Document,
    font: &Value,
    budget: usize,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<Info, Refusal> {
    let subtype = name_of(&get(doc, font, b"Subtype")?).unwrap_or_default();
    let base_font = name_of(&get(doc, font, b"BaseFont")?).unwrap_or_default();
    meter.hold(base_font.len())?;
    let (holder, cid) = if subtype == b"Type0" {
        let descendant = get(doc, font, b"DescendantFonts")?
            .and_then(|array| array.item(0))
            .map(|item| resolve(doc, item))
            .transpose()?
            .flatten()
            .ok_or(Refusal::Broken("Type0 without DescendantFonts"))?;
        let cid_subtype = name_of(&get(doc, &descendant, b"Subtype")?).unwrap_or_default();
        let cid_to_gid = cid_to_gid(doc, &descendant, budget, memo, meter)?;
        let info = CidInfo {
            truetype: cid_subtype == b"CIDFontType2",
            cid_to_gid,
            ordering: ordering(doc, &descendant)?,
        };
        (descendant, Some(info))
    } else {
        (font.clone(), None)
    };
    let descriptor = get(doc, &holder, b"FontDescriptor")?;
    let flags = descriptor
        .as_ref()
        .map(|d| get(doc, d, b"Flags"))
        .transpose()?
        .flatten();
    let program = match &descriptor {
        Some(d) => program_of(doc, d)?,
        None => None,
    };
    let tounicode = if cid.is_some() && program.is_none() {
        tounicode(doc, font, budget, memo, meter)?
    } else {
        None
    };
    Ok(Info {
        type1: subtype == b"Type1" || subtype == b"MMType1",
        base_font,
        flags: int_of(&flags).unwrap_or(0),
        encoding: if cid.is_some() {
            EncodingSpec::None
        } else {
            encoding(doc, font, memo, meter)?
        },
        cid,
        program,
        tounicode,
    })
}
