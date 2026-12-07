//! Правка пакета на месте (бриф S1-53, Т33, Т35): меняются только байты `span` (значение)
//! или `whole` (свойство целиком); пакет заново не сериализуется, заполнитель перед
//! `<?xpacket end` не трогается.
use ifpdf_cos::{Error, ErrorKind};

use crate::{Encoding, Packet, Property, Value};

/// Где стоит значение: в содержимом элемента или в значении атрибута.
#[derive(Clone, Copy)]
enum Place {
    Content,
    Attribute,
}

fn argument(message: &str) -> Error {
    Error::new(ErrorKind::Argument, message)
}

fn unsupported(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, message)
}

/// Знак входа, который начинается с байта `at`, в кодировке пакета.
fn char_at(bytes: &[u8], at: usize, encoding: Encoding) -> Option<char> {
    let unit = match encoding {
        Encoding::Utf8 => return bytes.get(at).map(|&byte| char::from(byte)),
        Encoding::Utf16Be => u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]),
        Encoding::Utf16Le => u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]),
    };
    char::from_u32(u32::from(unit))
}

/// Место значения по знаку сразу за `span`: `<` — конечный тег (содержимое), кавычка —
/// конец значения атрибута; `/` — пустой тег `<p/>`, текста в него не вписать.
fn place(bytes: &[u8], packet: &Packet, property: &Property) -> Result<Place, Error> {
    let span = &property.span;
    if span.start > span.end || span.end > bytes.len() || property.whole.end > bytes.len() {
        return Err(argument("property span is outside the packet"));
    }
    match char_at(bytes, span.end, packet.encoding()) {
        Some('<') => Ok(Place::Content),
        Some('"' | '\'') => Ok(Place::Attribute),
        Some('/') => Err(unsupported(format!(
            "property {}:{} is an empty tag, the value cannot be written in place",
            property.prefix, property.name
        ))),
        _ => Err(argument("property span is not from this packet")),
    }
}

/// Текст с экранированием XML 1.0 для места `place`. Знаки вне `Char` XML 1.0 (§2.2) —
/// `Unsupported`.
fn escape(text: &str, place: Place) -> Result<String, Error> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let allowed = matches!(c, '\t' | '\n' | '\r')
            || ('\u{20}'..='\u{D7FF}').contains(&c)
            || ('\u{E000}'..='\u{FFFD}').contains(&c)
            || c >= '\u{10000}';
        if !allowed {
            return Err(unsupported(format!(
                "character U+{:04X} is not written in XML 1.0",
                u32::from(c)
            )));
        }
        match (c, place) {
            ('&', _) => out.push_str("&amp;"),
            ('<', _) => out.push_str("&lt;"),
            ('>', _) => out.push_str("&gt;"),
            ('\r', _) => out.push_str("&#xD;"),
            ('"', Place::Attribute) => out.push_str("&quot;"),
            ('\'', Place::Attribute) => out.push_str("&apos;"),
            ('\t', Place::Attribute) => out.push_str("&#x9;"),
            ('\n', Place::Attribute) => out.push_str("&#xA;"),
            _ => out.push(c),
        }
    }
    Ok(out)
}

fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        Encoding::Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
    }
}

/// Байты `bytes`, где `range` заменён на `with`.
fn splice(bytes: &[u8], range: std::ops::Range<usize>, with: &[u8]) -> Result<Vec<u8>, Error> {
    let (Some(head), Some(tail)) = (bytes.get(..range.start), bytes.get(range.end..)) else {
        return Err(argument("property place is outside the packet"));
    };
    let mut out = Vec::with_capacity(head.len() + with.len() + tail.len());
    out.extend_from_slice(head);
    out.extend_from_slice(with);
    out.extend_from_slice(tail);
    Ok(out)
}

/// Write the simple text value `text` of the property `property` of the packet `packet` (parsed
/// from `bytes`) in place: only the bytes `span` are replaced, the text is in the packet encoding
/// with XML escaping (T33). A value that is not `Text` and an empty tag `<p/>` — `Unsupported`; a
/// property not from these bytes — `Argument`.
pub fn set_text(
    bytes: &[u8],
    packet: &Packet,
    property: &Property,
    text: &str,
) -> Result<Vec<u8>, Error> {
    if !matches!(property.value, Value::Text(_)) {
        return Err(unsupported(format!(
            "property {}:{} is not a simple value",
            property.prefix, property.name
        )));
    }
    let place = place(bytes, packet, property)?;
    let escaped = escape(text, place)?;
    splice(
        bytes,
        property.span.clone(),
        &encode(&escaped, packet.encoding()),
    )
}

/// Remove the property `property` of the packet `packet` (parsed from `bytes`) in place: only the
/// bytes `whole` are removed (T35). A property not from these bytes — `Argument`.
pub fn remove(bytes: &[u8], packet: &Packet, property: &Property) -> Result<Vec<u8>, Error> {
    let whole = &property.whole;
    let opens = match property.form {
        crate::Form::Element => char_at(bytes, whole.start, packet.encoding()) == Some('<'),
        crate::Form::Attribute => whole.start < whole.end,
    };
    if whole.start > whole.end || whole.end > bytes.len() || !opens {
        return Err(argument("property is not from this packet"));
    }
    splice(bytes, whole.clone(), &[])
}
