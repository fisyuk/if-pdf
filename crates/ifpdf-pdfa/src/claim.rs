//! Заявка PDF/A: `pdfaid:part` и `pdfaid:conformance` в XMP каталога (ISO 19005-2, 6.6.4;
//! ч.1 — 6.7.11) — чтение и снятие (бриф S1-60, раздел API).
use ifpdf_conform::{Carrier, Claim, Error};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Dict, ObjId, Object, Put, Store, Stream, StreamData};
use ifpdf_model::{Batch, Document};
use ifpdf_xmp::{Packet, Value};

/// URI of the `pdfaid` namespace (ISO 19005-1, 6.7.11).
pub const PDFAID: &str = "http://www.aiim.org/pdfa/ns/id/";

/// Свойства `pdfaid`, которые снимает [`drop_pdfaid`].
const PROPERTIES: [&str; 4] = ["part", "conformance", "amd", "corr"];

/// Отказ снятия заявки.
const XMP: &str = "pdfa.xmp";

/// Поток `/Metadata` каталога: номер (если косвенный) и поток.
pub(crate) fn metadata_stream(
    catalog: &Dict,
    get: impl Fn(ObjId) -> Option<Body>,
) -> Option<(Option<ObjId>, Stream)> {
    match catalog.get(b"Metadata")? {
        Object::Ref(id) => match get(*id)? {
            Body::Stream(stream) => Some((Some(*id), stream)),
            Body::Object(_) => None,
        },
        _ => None,
    }
}

/// Распакованный пакет потока; фильтр изображения или ошибка распаковки — `None`.
fn packet_bytes(store: &Store, stream: &Stream) -> Option<Vec<u8>> {
    let budget = ifpdf_xmp::XMP_BUDGET;
    let mut bytes = Vec::new();
    let decoded = store
        .decode(stream, budget, &mut Work::new(budget), |block| {
            bytes.extend_from_slice(block);
        })
        .ok()?;
    decoded.image.is_none().then_some(bytes)
}

/// Простое текстовое значение верхнего свойства `pdfaid:<name>`.
fn text<'p>(packet: &'p Packet, name: &str) -> Option<&'p str> {
    match &packet.get(PDFAID, name)?.value {
        Value::Text(text) => Some(text.as_str()),
        _ => None,
    }
}

/// Заявки файла: одна или ни одной. Пакет не читается, не разбирается или значения не
/// образуют часть набора — заявки нет (нарушения идентификации ищут правила 6.6.4).
pub(crate) fn claims(doc: &Document) -> Vec<Claim> {
    let get = |id| doc.get(id).ok().flatten().map(|parsed| parsed.body.clone());
    let Some((_, stream)) = metadata_stream(doc.catalog(), get) else {
        return Vec::new();
    };
    let Some(bytes) = packet_bytes(doc.store(), &stream) else {
        return Vec::new();
    };
    let Ok(packet) = ifpdf_xmp::parse(&bytes) else {
        return Vec::new();
    };
    let Some(number) = text(&packet, "part") else {
        return Vec::new();
    };
    let conformance = text(&packet, "conformance");
    let Some(part) = crate::parts::by_claim(number, conformance) else {
        return Vec::new();
    };
    vec![Claim {
        part,
        carrier: Carrier::Xmp,
        value: format!("{}{}", number.trim(), conformance.unwrap_or("")),
    }]
}

/// Снять заявку: свойства `pdfaid` (`part`, `conformance`, `amd`, `corr`) удаляются на
/// месте (`ifpdf_xmp::remove`, остальные байты пакета — как были), поток `/Metadata`
/// кладётся заново без `/Filter` (`StreamData::Encoded`). Свойств нет — ничего не меняется.
pub(crate) fn drop_pdfaid(batch: &mut Batch<'_>, _claim: &Claim) -> Result<(), Error> {
    let store = batch.store();
    let root = store.root().ok_or_else(|| Error::new(XMP, "no catalog"))?;
    let catalog = match batch.get(root)?.as_deref().map(|parsed| &parsed.body) {
        Some(Body::Object(Object::Dict(catalog))) => catalog.clone(),
        _ => return Err(Error::new(XMP, "catalog is not a dictionary").at(root)),
    };
    let get = |id| {
        batch
            .get(id)
            .ok()
            .flatten()
            .map(|parsed| parsed.body.clone())
    };
    let Some((id, stream)) = metadata_stream(&catalog, get) else {
        return Err(Error::new(XMP, "no indirect /Metadata stream in the catalog").at(root));
    };
    let id = id.ok_or_else(|| Error::new(XMP, "/Metadata is not a reference").at(root))?;
    let mut bytes = packet_bytes(batch.store(), &stream)
        .ok_or_else(|| Error::new(XMP, "/Metadata stream cannot be decompressed").at(id))?;
    let packet = ifpdf_xmp::parse(&bytes)
        .map_err(|failure| Error::new(XMP, format!("XMP: {}", failure.message)).at(id))?;
    let mut doomed: Vec<_> = packet
        .properties()
        .iter()
        .filter(|property| property.uri == PDFAID && PROPERTIES.contains(&&*property.name))
        .collect();
    if doomed.is_empty() {
        return Ok(());
    }
    // С конца: удаление не сдвигает места свойств, которые лежат раньше.
    doomed.sort_by_key(|property| std::cmp::Reverse(property.whole.start));
    for property in doomed {
        bytes = ifpdf_xmp::remove(&bytes, &packet, property)
            .map_err(|failure| Error::new(XMP, format!("XMP: {}", failure.message)).at(id))?;
    }
    let mut dict = stream.dict.clone();
    for key in [&b"Filter"[..], b"DecodeParms", b"DL", b"Length"] {
        dict.remove(key);
    }
    let length = bytes.len();
    batch.put(
        id,
        Put::Stream {
            dict,
            data: StreamData::Encoded(Bytes::from(bytes).slice(0..length)),
        },
    )?;
    Ok(())
}
