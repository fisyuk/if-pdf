//! Ведение (Т31) и снятие (Т35) заявки PDF/X в транзакции механизма (бриф S1-53, П2б).
//!
//! Чтение — только через `Batch`: при двух заявках второй вызов видит правки первого.
//! Пишутся только свойства и ключи, которые уже есть; пакет XMP правится на месте
//! (`ifpdf_xmp::set_text`, `ifpdf_xmp::remove`) и кладётся без фильтра. Код всех отказов —
//! [`CODE`]; отказ откатывает `batch` (механизм, П2а).
use std::cmp::Reverse;

use ifpdf_conform::{Claim, Date, Edit, Error, Part};
use ifpdf_model::filter::Work;
use ifpdf_model::{Batch, Body, Bytes, Dict, Name, ObjId, Object, Put, StreamData};
use ifpdf_xmp::{Packet, Property, Value};

use crate::facts::{PDFXID, XMP, text_of};
use crate::{X4, X4p, X5g, X5n, X5pg};

/// Код отказа ведения и снятия.
pub(crate) const CODE: &str = "pdfx.maintain";

/// Пространство зеркала Acrobat `pdfx:` (Т35).
const MIRROR: &str = "http://ns.adobe.com/pdfx/1.3/";

const VERSION: &str = "GTS_PDFXVersion";
const CONFORMANCE: &str = "GTS_PDFXConformance";

fn fail(text: impl Into<String>) -> Error {
    Error::new(CODE, text)
}

/// Что ведётся (Т31, по частям): X-4, X-4p, X-5* — `/Info ModDate`, `xmp:ModifyDate` и
/// `xmp:MetadataDate` при правке содержимого, только `xmp:MetadataDate` при правке
/// метаданных (ISO 15930-7 §6.10.5); старые части — все три всегда (ISO 15930-4 §6.7).
/// Носитель заявки столбцов не меняет.
struct Columns {
    mod_date: bool,
    modify_date: bool,
    metadata_date: bool,
}

fn columns(part: &Part, edit: Edit) -> Columns {
    let x4 = [&X4, &X4p, &X5g, &X5pg, &X5n]
        .iter()
        .any(|own| **own == *part);
    let content = !x4 || edit == Edit::Content;
    Columns {
        mod_date: content,
        modify_date: content,
        metadata_date: true,
    }
}

/// Поток `/Metadata` каталога: номер, словарь, распакованные байты и разбор.
pub(crate) struct Metadata {
    pub(crate) id: ObjId,
    dict: Dict,
    pub(crate) bytes: Vec<u8>,
    pub(crate) packet: Packet,
}

/// Разбор пакета; нечитаемый или срезанный по глубине — отказ.
fn parse(bytes: &[u8], id: ObjId) -> Result<Packet, Error> {
    let packet = ifpdf_xmp::parse(bytes)
        .map_err(|error| fail(format!("XMP packet is not read: {}", error.message)).at(id))?;
    if packet.truncated() {
        return Err(fail("XMP packet is not read: nesting deeper than the model limit").at(id));
    }
    Ok(packet)
}

/// Пакет XMP каталога. Каталог не читается — отказ. Ключа нет, `null` или ссылка на
/// отсутствующий объект — `None`; не поток, ошибка чтения или распаковки, фильтр
/// изображения, неразборчивый пакет — `Some(Err(…))`: ведение отказывает, снятие пакет
/// не трогает (П2в).
pub(crate) fn metadata(batch: &Batch<'_>) -> Result<Option<Result<Metadata, Error>>, Error> {
    let store = batch.store();
    let root = store
        .root()
        .ok_or_else(|| fail("no catalog: /Root of the trailer"))?;
    let catalog = batch
        .get(root)
        .map_err(|error| fail(format!("catalog is unreadable: {error}")).at(root))?;
    let Some(Body::Object(Object::Dict(catalog))) = catalog.as_deref().map(|parsed| &parsed.body)
    else {
        return Err(fail("the catalog is not a dictionary").at(root));
    };
    Ok(match catalog.get(b"Metadata") {
        None | Some(Object::Null) => None,
        Some(Object::Ref(id)) => packet(batch, *id).transpose(),
        Some(_) => Some(Err(fail(
            "XMP packet is not read: /Metadata is not a stream",
        )
        .at(root))),
    })
}

/// Поток пакета XMP `id`. Объекта нет или `null` — `None`; не поток, ошибка чтения или
/// распаковки, фильтр изображения, неразборчивый пакет — отказ.
fn packet(batch: &Batch<'_>, id: ObjId) -> Result<Option<Metadata>, Error> {
    let store = batch.store();
    let parsed = batch
        .get(id)
        .map_err(|error| fail(format!("XMP packet is not read: {error}")).at(id))?;
    let stream = match parsed.as_deref().map(|parsed| &parsed.body) {
        None | Some(Body::Object(Object::Null)) => return Ok(None),
        Some(Body::Stream(stream)) => stream,
        Some(Body::Object(_)) => {
            return Err(fail("XMP packet is not read: /Metadata is not a stream").at(id));
        }
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(ifpdf_xmp::XMP_BUDGET);
    let decoded = store
        .decode(stream, ifpdf_xmp::XMP_BUDGET, &mut work, |block| {
            bytes.extend_from_slice(block)
        })
        .map_err(|error| fail(format!("XMP packet is not read: {error}")).at(id))?;
    if decoded.image.is_some() {
        return Err(fail("XMP packet is not read: image filter").at(id));
    }
    let packet = parse(&bytes, id)?;
    Ok(Some(Metadata {
        id,
        dict: stream.dict.clone(),
        bytes,
        packet,
    }))
}

/// Записать правленый пакет (п. 7 брифа): байты не изменились — ничего; иначе разбор
/// заново и поток как `StreamData::Encoded` без `/Filter`, `/DecodeParms`, `/DL`,
/// `/Length` — запись кладёт его как есть.
pub(crate) fn write(
    batch: &mut Batch<'_>,
    metadata: &Metadata,
    bytes: Vec<u8>,
) -> Result<(), Error> {
    if bytes == metadata.bytes {
        return Ok(());
    }
    parse(&bytes, metadata.id)?;
    let mut dict = metadata.dict.clone();
    for key in [&b"Filter"[..], b"DecodeParms", b"DL", b"Length"] {
        dict.remove(key);
    }
    let length = bytes.len();
    batch
        .put(
            metadata.id,
            Put::Stream {
                dict,
                data: StreamData::Encoded(Bytes::from(bytes).slice(0..length)),
            },
        )
        .map_err(|error| fail(format!("XMP stream is not written: {error}")).at(metadata.id))
}

/// Где словарь `/Info`: косвенный объект или прямо в трейлере.
pub(crate) enum InfoAt {
    Object(ObjId),
    Trailer,
}

/// `/Info` трейлера. Нет, `null`, ссылка на отсутствующий объект или не словарь — `None`;
/// ошибка чтения — отказ.
pub(crate) fn info(batch: &Batch<'_>) -> Result<Option<(InfoAt, Dict)>, Error> {
    match batch.store().trailer().get(b"Info") {
        Some(Object::Ref(id)) => {
            let parsed = batch
                .get(*id)
                .map_err(|error| fail(format!("/Info is unreadable: {error}")).at(*id))?;
            Ok(match parsed.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(Object::Dict(dict))) => Some((InfoAt::Object(*id), dict.clone())),
                _ => None,
            })
        }
        Some(Object::Dict(dict)) => Ok(Some((InfoAt::Trailer, dict.clone()))),
        _ => Ok(None),
    }
}

/// Записать правленый словарь `/Info`, если он изменился.
pub(crate) fn put_info(
    batch: &mut Batch<'_>,
    at: InfoAt,
    before: &Dict,
    dict: Dict,
) -> Result<(), Error> {
    if *before == dict {
        return Ok(());
    }
    match at {
        InfoAt::Object(id) => batch
            .edit(id, |put| {
                *put = Put::Object(Object::Dict(dict));
                Ok(())
            })
            .map_err(|error| fail(format!("/Info is not written: {error}")).at(id)),
        InfoAt::Trailer => batch
            .set_trailer(Name::new("Info"), Some(Object::Dict(dict)))
            .map_err(|error| fail(format!("/Info is not written: {error}"))),
    }
}

/// Значение ключа `/Info` с разыменованием: ссылка на отсутствующий объект — `None`.
pub(crate) fn resolved(batch: &Batch<'_>, value: Option<&Object>) -> Result<Option<Object>, Error> {
    match value {
        Some(Object::Ref(id)) => {
            let parsed = batch
                .get(*id)
                .map_err(|error| fail(format!("/Info value is unreadable: {error}")).at(*id))?;
            Ok(match parsed.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(object)) => Some(object.clone()),
                _ => None,
            })
        }
        other => Ok(other.cloned()),
    }
}

/// Ведение дат заявки `claim` (Т31, п. 1–7 брифа П2б).
pub(crate) fn maintain(
    batch: &mut Batch<'_>,
    claim: &Claim,
    edit: Edit,
    date: &Date,
) -> Result<(), Error> {
    let columns = columns(claim.part, edit);
    if let Some(metadata) = metadata(batch)?.transpose()? {
        let stamp = date.xmp()?;
        let mut targets: Vec<&Property> = Vec::new();
        for property in metadata.packet.properties() {
            let wanted = property.uri == XMP
                && match property.name.as_str() {
                    "ModifyDate" => columns.modify_date,
                    "MetadataDate" => columns.metadata_date,
                    _ => false,
                };
            if !wanted {
                continue;
            }
            match &property.value {
                Value::Text(text) if text.is_empty() => {}
                Value::Text(_) => targets.push(property),
                _ => {
                    return Err(fail(format!(
                        "{}:{} is not a simple value (ISO 16684-1, C.2.12): the date cannot be written in",
                        property.prefix, property.name
                    ))
                    .at(metadata.id));
                }
            }
        }
        // С конца: замена не сдвигает места свойств, которые лежат раньше.
        targets.sort_by_key(|property| Reverse(property.span.start));
        let mut bytes = metadata.bytes.clone();
        for property in targets {
            bytes = ifpdf_xmp::set_text(&bytes, &metadata.packet, property, &stamp).map_err(
                |error| {
                    fail(format!(
                        "{}:{}: {}",
                        property.prefix, property.name, error.message
                    ))
                    .at(metadata.id)
                },
            )?;
        }
        write(batch, &metadata, bytes)?;
    }
    if columns.mod_date
        && let Some((at, before)) = info(batch)?
    {
        let current = resolved(batch, before.get(b"ModDate"))?;
        if matches!(current, Some(Object::Str(ref text)) if !text.is_empty()) {
            let mut dict = before.clone();
            dict.insert(Name::new("ModDate"), Object::Str(date.pdf()?));
            put_info(batch, at, &before, dict)?;
        }
    }
    Ok(())
}

/// Снятие заявки `claim` (Т35, п. 8–9 брифа П2б): каждое вхождение носителя со значением
/// `claim.value` — `pdfxid:GTS_PDFXVersion`, зеркало `pdfx:GTS_PDFXVersion` (а с ним
/// `pdfx:GTS_PDFXConformance` того же пакета), `/Info GTS_PDFXVersion` (а с ним
/// `/Info GTS_PDFXConformance`). Даты и output intents не трогаются; снимать нечего —
/// правок нет. Пакет не читается (не поток, ошибка чтения или распаковки, фильтр
/// изображения, не разбирается или срезан по вложенности) — пакет не трогается, `/Info`
/// снимается: заявки в таком пакете нет и для `identify` (П2в). Нечитаемый каталог —
/// отказ.
pub(crate) fn drop_claim(batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
    if let Some(Ok(metadata)) = metadata(batch)? {
        let claimed = |property: &Property| {
            property.name == VERSION
                && matches!(&property.value, Value::Text(text) if *text == claim.value)
        };
        let properties = metadata.packet.properties();
        let mirror = properties
            .iter()
            .any(|property| property.uri == MIRROR && claimed(property));
        let mut doomed: Vec<&Property> = properties
            .iter()
            .filter(|property| {
                ((property.uri == PDFXID || property.uri == MIRROR) && claimed(property))
                    || (mirror && property.uri == MIRROR && property.name == CONFORMANCE)
            })
            .collect();
        // С конца: удаление не сдвигает места свойств, которые лежат раньше.
        doomed.sort_by_key(|property| Reverse(property.whole.start));
        let mut bytes = metadata.bytes.clone();
        for property in doomed {
            bytes = ifpdf_xmp::remove(&bytes, &metadata.packet, property).map_err(|error| {
                fail(format!(
                    "{}:{}: {}",
                    property.prefix, property.name, error.message
                ))
                .at(metadata.id)
            })?;
        }
        write(batch, &metadata, bytes)?;
    }
    if let Some((at, before)) = info(batch)? {
        let version = resolved(batch, before.get(VERSION.as_bytes()))?;
        if text_of(version.as_ref()).as_deref() == Some(claim.value.as_str()) {
            let mut dict = before.clone();
            dict.remove(VERSION.as_bytes());
            dict.remove(CONFORMANCE.as_bytes());
            put_info(batch, at, &before, dict)?;
        }
    }
    Ok(())
}
