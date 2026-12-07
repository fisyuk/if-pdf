//! XMP-пакет `/Metadata` каталога (бриф S1-42, Р3): обёртка над `ifpdf-xmp` (бриф S1-53,
//! Р6). Кодировка, предпроверка и разбор — `ifpdf_xmp::parse`; здесь — свойства
//! [`PROPERTIES`] верхних `rdf:Description` и заметки с прежними кодами и текстами:
//! отказ `Limit` — заметка `info.limit`, прочий — `info.value`.
use ifpdf_model::ErrorKind;
use ifpdf_xmp::{Packet, Value};

use crate::data::MetadataData;
use crate::doc::{TEXT, cut};
use crate::pages::LIMIT;
use crate::read::VALUE;

/// Распакованных байтов пакета — не больше (`ifpdf_xmp::XMP_BUDGET`).
pub use ifpdf_xmp::XMP_BUDGET;

/// Свойства по порядку полей `MetadataData`: URI пространства, локальное имя, имя в заметках.
const PROPERTIES: [(&str, &str, &str); 2] = [
    (
        "http://www.npes.org/pdfx/ns/id/",
        "GTS_PDFXVersion",
        "pdfxid:GTS_PDFXVersion",
    ),
    ("http://ns.adobe.com/pdf/1.3/", "Trapped", "pdf:Trapped"),
];

/// Заметка: код и текст.
pub type Raw = (&'static str, String);

/// Пустой итог: пакет не прочитан.
pub fn unread() -> MetadataData {
    MetadataData {
        read: false,
        gts_pdfx_version: None,
        trapped: None,
    }
}

/// Пакет из распакованных байтов: свойства и заметки (тексты начинаются с «XMP: »).
pub fn read(bytes: &[u8], notes: &mut Vec<Raw>) -> MetadataData {
    let packet = match ifpdf_xmp::parse(bytes) {
        Ok(packet) => packet,
        Err(error) => {
            let code = if error.kind == ErrorKind::Limit {
                LIMIT
            } else {
                VALUE
            };
            notes.push((code, format!("XMP: {}", error.message)));
            return unread();
        }
    };
    let [gts_pdfx_version, trapped] = properties(&packet, notes);
    MetadataData {
        read: true,
        gts_pdfx_version,
        trapped,
    }
}

/// Свойства [`PROPERTIES`] по порядку документа: простой текст (`Value::Text`) — значение;
/// прочее — заметка «не простой текст». Первое вхождение; следующее с другим значением —
/// заметка.
fn properties(packet: &Packet, notes: &mut Vec<Raw>) -> [Option<String>; 2] {
    let mut found: [Option<String>; 2] = [None, None];
    for property in packet.properties() {
        let Some(index) = PROPERTIES
            .iter()
            .position(|&(uri, name, _)| property.uri == uri && property.name == name)
        else {
            continue;
        };
        let Some(&(_, _, label)) = PROPERTIES.get(index) else {
            continue;
        };
        let Value::Text(value) = &property.value else {
            notes.push((VALUE, format!("XMP: {label} is not a simple value")));
            continue;
        };
        let (value, long) = cut(value.clone());
        let Some(slot) = found.get_mut(index) else {
            continue;
        };
        match slot {
            None => {
                if long {
                    notes.push((
                        VALUE,
                        format!("XMP: {label} is longer than {TEXT} characters"),
                    ));
                }
                *slot = Some(value);
            }
            Some(first) if *first != value => {
                notes.push((
                    VALUE,
                    format!("XMP: {label} is repeated with another value"),
                ));
            }
            Some(_) => {}
        }
    }
    found
}
