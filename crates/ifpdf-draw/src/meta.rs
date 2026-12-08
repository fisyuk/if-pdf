//! `/Info` and XMP (brief S1-27, R6). Time is not read (principle 5): the dates are set by the
//! caller, otherwise there is no key; `/Producer` and the rest — only what is set.
use std::fmt::Write as _;

use ifpdf_cos::{Body, Bytes, Dict, Name, Object, Put, StreamData};
use ifpdf_model::Document;

use crate::draw::{Commit, Committed, Draw};
use crate::error::{Error, unsupported, usage};
use crate::pdf::{dict, name, text};
use crate::version::Feature;

/// Date and time with an offset from UTC in minutes (§7.9.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PdfDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// −1439…1439; 0 — UTC (`Z`).
    pub offset_minutes: i16,
}

impl PdfDate {
    fn check(&self) -> Result<(), Error> {
        let leap = self.year.is_multiple_of(4)
            && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400));
        let days = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => 0,
        };
        if self.year > 9999
            || days == 0
            || !(1..=days).contains(&self.day)
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
            || !(-1439..=1439).contains(&self.offset_minutes)
        {
            return Err(usage(
                "draw.date",
                format!("date is outside the calendar: {self:?}"),
            ));
        }
        Ok(())
    }

    /// `D:YYYYMMDDHHmmSSOHH'mm` (§7.9.4, without the trailing apostrophe); offset 0 — `Z`.
    fn pdf(&self) -> String {
        let mut out = format!(
            "D:{:04}{:02}{:02}{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        );
        let offset = self.offset_minutes;
        if offset == 0 {
            out.push('Z');
        } else {
            let sign = if offset > 0 { '+' } else { '-' };
            let total = offset.unsigned_abs();
            let _ = write!(out, "{sign}{:02}'{:02}", total / 60, total % 60);
        }
        out
    }
}

/// Trapping flag (`/Trapped`, Table 317).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trapped {
    True,
    False,
    Unknown,
}

impl Trapped {
    fn name(self) -> &'static str {
        match self {
            Trapped::True => "True",
            Trapped::False => "False",
            Trapped::Unknown => "Unknown",
        }
    }
}

/// `/Info` values (Table 317) and own keys. `None` means the key is not touched; an empty
/// string means there is no key (§14.3.3: 'should be omitted'), in an existing `/Info` it
/// is removed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    pub creation_date: Option<PdfDate>,
    pub mod_date: Option<PdfDate>,
    pub trapped: Option<Trapped>,
    /// Own keys: a name not from Table 317, the value is a text string.
    pub custom: Vec<(String, String)>,
}

/// The keys of Table 317 in order.
const STANDARD: [&str; 9] = [
    "Title",
    "Author",
    "Subject",
    "Keywords",
    "Creator",
    "Producer",
    "CreationDate",
    "ModDate",
    "Trapped",
];

impl Info {
    /// Pairs in the order of Table 317, then own keys: `Some(value)` — write, `None` — remove the
    /// key.
    fn pairs(&self) -> Result<Vec<(Name, Option<Object>)>, Error> {
        let mut pairs = Vec::new();
        let texts = [
            ("Title", &self.title),
            ("Author", &self.author),
            ("Subject", &self.subject),
            ("Keywords", &self.keywords),
            ("Creator", &self.creator),
            ("Producer", &self.producer),
        ];
        for (key, value) in texts {
            if let Some(value) = value {
                pairs.push((Name::new(key), (!value.is_empty()).then(|| text(value))));
            }
        }
        for (key, value) in [
            ("CreationDate", &self.creation_date),
            ("ModDate", &self.mod_date),
        ] {
            if let Some(date) = value {
                date.check()?;
                pairs.push((Name::new(key), Some(Object::Str(date.pdf().into_bytes()))));
            }
        }
        if let Some(trapped) = self.trapped {
            pairs.push((Name::new("Trapped"), Some(name(trapped.name()))));
        }
        for (key, value) in &self.custom {
            if key.is_empty() || key.len() > 127 || STANDARD.contains(&key.as_str()) {
                return Err(usage(
                    "draw.info",
                    format!(
                        "custom /Info key '{key}': empty, longer than 127 bytes or from Table 317"
                    ),
                ));
            }
            if pairs
                .iter()
                .any(|(known, _)| known.as_bytes() == key.as_bytes())
            {
                return Err(usage(
                    "draw.info",
                    format!("/Info key '{key}' is set twice"),
                ));
            }
            pairs.push((
                Name::new(key.as_bytes()),
                (!value.is_empty()).then(|| text(value)),
            ));
        }
        Ok(pairs)
    }
}

impl Draw {
    /// `/Info` (R6): an existing one is edited in place (the same number, other keys
    /// stay); if there is none, a new object and the trailer `/Info`. If the catalog
    /// has `/Metadata`, the warning `draw.info_xmp`.
    pub fn set_info(&mut self, doc: &mut Document, info: &Info) -> Result<Committed<()>, Error> {
        let pairs = info.pairs()?;
        self.run(doc, false, |_, c| write_info(c, pairs))
    }

    /// A new XMP packet (R6): the same commit applies `info` to `/Info` (as
    /// [`Draw::set_info`]) and builds the packet from the resulting `/Info`, with its former keys,
    /// so the XMP and `/Info` values agree; a stream without a filter and the catalog
    /// `/Metadata`. If there is `/Metadata`, `Unsupported` `draw.xmp_exists`; a character outside
    /// XML 1.0 in
    /// the own values of `info` gives `Usage` `draw.xmp`. A value of the resulting `/Info`
    /// that is not carried to XMP (not a text string, a character outside XML 1.0, a date not by
    /// §7.9.4 or without an offset when a time is given) gives the warning `draw.xmp_value`.
    pub fn set_xmp(&mut self, doc: &mut Document, info: &Info) -> Result<Committed<()>, Error> {
        if doc.catalog().get(b"Metadata").is_some() {
            return Err(unsupported(
                "draw.xmp_exists",
                "the catalog already has /Metadata: editing a foreign packet — with PDF/X",
            ));
        }
        // An own argument with a character outside XML 1.0 is a caller error; the same value
        // already lying in the document's `/Info` — a skip with `draw.xmp_value` (`values_of`).
        for value in [
            &info.title,
            &info.author,
            &info.subject,
            &info.keywords,
            &info.creator,
            &info.producer,
        ]
        .into_iter()
        .flatten()
        {
            escape(value)?;
        }
        let pairs = info.pairs()?;
        self.run(doc, false, |_, c| {
            write_info(c, pairs)?;
            let merged = match c.batch.store().trailer().get(b"Info").cloned() {
                Some(Object::Ref(id)) => match c.batch.get(id)? {
                    Some(parsed) => match &parsed.body {
                        Body::Object(Object::Dict(info)) => info.clone(),
                        _ => Dict::default(),
                    },
                    None => Dict::default(),
                },
                _ => Dict::default(),
            };
            let values = values_of(&merged, c);
            let packet = xmp(&values)?;
            c.need(Feature::Metadata);
            let root = c
                .batch
                .store()
                .root()
                .ok_or_else(|| usage("draw.internal", "no catalog"))?;
            let Some(parsed) = c.batch.get(root)? else {
                return Err(usage("draw.internal", "no catalog"));
            };
            let Body::Object(Object::Dict(mut catalog)) = parsed.body.clone() else {
                return Err(usage("draw.internal", "catalog is not a dictionary"));
            };
            let length = packet.len();
            let stream = c.add(Put::Stream {
                dict: dict(vec![("Type", name("Metadata")), ("Subtype", name("XML"))])?,
                data: StreamData::Encoded(Bytes::from(packet).slice(0..length)),
            })?;
            catalog.insert(Name::new("Metadata"), Object::Ref(stream));
            c.batch.put(root, Put::Object(Object::Dict(catalog)))?;
            Ok(())
        })
    }
}

fn write_info(c: &mut Commit<'_, '_>, pairs: Vec<(Name, Option<Object>)>) -> Result<(), Error> {
    if pairs
        .iter()
        .any(|(key, value)| value.is_some() && key.as_bytes() == b"Trapped")
    {
        c.need(Feature::Trapped);
    }
    if pairs.iter().any(|(key, value)| {
        value.is_some()
            && matches!(
                key.as_bytes(),
                b"Title" | b"Subject" | b"Keywords" | b"ModDate"
            )
    }) {
        c.need(Feature::InfoTitle);
    }
    let store = c.batch.store();
    if let Some(root) = store.root()
        && let Some(parsed) = c.batch.get(root)?
        && let Body::Object(Object::Dict(catalog)) = &parsed.body
        && catalog.get(b"Metadata").is_some()
    {
        c.warn(
            "draw.info_xmp",
            "/Info changed, XMP did not: the values diverge",
        );
    }
    let current = c.batch.store().trailer().get(b"Info").cloned();
    let apply = |info: &mut Dict| {
        for (key, value) in &pairs {
            match value {
                Some(value) => {
                    info.insert(key.clone(), value.clone());
                }
                None => {
                    info.remove(key.as_bytes());
                }
            }
        }
    };
    if let Some(Object::Ref(id)) = current
        && let Some(parsed) = c.batch.get(id)?
        && let Body::Object(Object::Dict(existing)) = &parsed.body
    {
        let mut info = existing.clone();
        apply(&mut info);
        c.batch.put(id, Put::Object(Object::Dict(info)))?;
        return Ok(());
    }
    // No `/Info` or a reference not to a dictionary: a new object, if there is something to write.
    // A direct `/Info` (a violation of Table 15) is not allowed by the model either when reading or
    // when editing the trailer.
    if pairs.iter().all(|(_, value)| value.is_none()) {
        return Ok(());
    }
    let mut info = Dict::default();
    apply(&mut info);
    let id = c.add(Put::Object(Object::Dict(info)))?;
    c.batch
        .set_trailer(Name::new("Info"), Some(Object::Ref(id)))?;
    Ok(())
}

/// A character is valid in XML 1.0 (`Char`: TAB, LF, CR, from U+0020, except U+FFFE, U+FFFF).
fn xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r') || (ch >= ' ' && ch != '\u{fffe}' && ch != '\u{ffff}')
}

/// XML escaping (`& < > " '`); characters outside XML 1.0 are an error.
fn escape(value: &str) -> Result<String, Error> {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            ch if ch < ' ' || ch == '\u{fffe}' || ch == '\u{ffff}' => {
                return Err(usage(
                    "draw.xmp",
                    format!(
                        "character U+{:04X} is not allowed in XML 1.0",
                        u32::from(ch)
                    ),
                ));
            }
            ch => out.push(ch),
        }
    }
    Ok(out)
}

/// The XMP packet values from the resulting `/Info`.
#[derive(Default)]
struct Values {
    title: Option<String>,
    author: Option<String>,
    subject: Option<String>,
    keywords: Option<String>,
    creator: Option<String>,
    producer: Option<String>,
    create: Option<String>,
    modify: Option<String>,
    trapped: Option<Trapped>,
}

/// A §7.9.4 date (`D:YYYYMMDDHHmmSSOHH'mm`, the tail is optional) → an XMP date (`YYYY`, `YYYY-MM`,
/// `YYYY-MM-DD` or `YYYY-MM-DDThh:mm:ss` with the offset `±hh:mm` or `Z`); a time without an offset
/// is not expressible in XMP — `None`.
fn xmp_date(raw: &str) -> Option<String> {
    let body = raw.strip_prefix("D:").unwrap_or(raw);
    let digits: String = body.chars().take_while(char::is_ascii_digit).collect();
    let rest = &body[digits.len()..];
    let field = |at: usize| {
        digits
            .get(at..at + 2)
            .and_then(|part| part.parse::<u32>().ok())
    };
    if digits.len() < 4 || digits.len() > 14 || !digits.len().is_multiple_of(2) {
        return None;
    }
    let year = &digits[..4];
    let month = field(4);
    let day = field(6);
    if month.is_some_and(|m| !(1..=12).contains(&m)) || day.is_some_and(|d| !(1..=31).contains(&d))
    {
        return None;
    }
    let Some(hour) = field(8) else {
        if !rest.is_empty() {
            return None;
        }
        return Some(match (month, day) {
            (Some(m), Some(d)) => format!("{year}-{m:02}-{d:02}"),
            (Some(m), None) => format!("{year}-{m:02}"),
            _ => year.to_string(),
        });
    };
    let minute = field(10).unwrap_or(0);
    let second = field(12).unwrap_or(0);
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let zone = match rest.chars().next()? {
        'Z' => "Z".to_string(),
        sign @ ('+' | '-') => {
            let tail: String = rest[1..].chars().filter(|ch| *ch != '\'').collect();
            let hh = tail.get(..2)?.parse::<u32>().ok()?;
            let mm = match tail.get(2..) {
                None | Some("") => 0,
                Some(part) => part.parse::<u32>().ok()?,
            };
            if hh > 23 || mm > 59 {
                return None;
            }
            format!("{sign}{hh:02}:{mm:02}")
        }
        _ => return None,
    };
    Some(format!(
        "{year}-{:02}-{:02}T{hour:02}:{minute:02}:{second:02}{zone}",
        month.unwrap_or(1),
        day.unwrap_or(1)
    ))
}

/// XMP values from `/Info`; the non-portable ones (not a text string, a character outside XML 1.0,
/// a date not per §7.9.4) — the warning `draw.xmp_value`.
fn values_of(info: &Dict, c: &mut Commit<'_, '_>) -> Values {
    let mut values = Values::default();
    let skip = |c: &mut Commit<'_, '_>, key: &str| {
        c.warn(
            "draw.xmp_value",
            format!("/Info /{key}: the value is not transferred to XMP"),
        );
    };
    for key in [
        "Title", "Author", "Subject", "Keywords", "Creator", "Producer",
    ] {
        let Some(value) = info.get(key.as_bytes()) else {
            continue;
        };
        let Object::Str(bytes) = value else {
            skip(c, key);
            continue;
        };
        let text = crate::pdf::decode_text(bytes);
        // A character outside XML 1.0 (a control one from a foreign or own `/Info`) — the value is
        // not carried over (diff review of part 2, item 8).
        if !text.chars().all(xml_char) {
            skip(c, key);
            continue;
        }
        let slot = match key {
            "Title" => &mut values.title,
            "Author" => &mut values.author,
            "Subject" => &mut values.subject,
            "Keywords" => &mut values.keywords,
            "Creator" => &mut values.creator,
            _ => &mut values.producer,
        };
        *slot = (!text.is_empty()).then_some(text);
    }
    for key in ["CreationDate", "ModDate"] {
        let Some(value) = info.get(key.as_bytes()) else {
            continue;
        };
        let date = match value {
            Object::Str(bytes) => xmp_date(&crate::pdf::decode_text(bytes)),
            _ => None,
        };
        if date.is_none() {
            skip(c, key);
        }
        if key == "CreationDate" {
            values.create = date;
        } else {
            values.modify = date;
        }
    }
    match info.get(b"Trapped") {
        None => {}
        Some(Object::Name(name)) if name.as_bytes() == b"True" => {
            values.trapped = Some(Trapped::True)
        }
        Some(Object::Name(name)) if name.as_bytes() == b"False" => {
            values.trapped = Some(Trapped::False)
        }
        Some(Object::Bool(flag)) => {
            values.trapped = Some(if *flag { Trapped::True } else { Trapped::False })
        }
        Some(Object::Name(name)) if name.as_bytes() == b"Unknown" => {
            values.trapped = Some(Trapped::Unknown)
        }
        Some(_) => skip(c, "Trapped"),
    }
    values
}

/// An XMP packet (R6): UTF-8, the `xpacket` wrapper, `dc:`, `xmp:`, `pdf:`.
fn xmp(info: &Values) -> Result<Vec<u8>, Error> {
    fn given(value: &Option<String>) -> Option<&str> {
        value.as_deref().filter(|value| !value.is_empty())
    }
    let mut body = String::new();
    body.push_str("   <dc:format>application/pdf</dc:format>\n");
    if let Some(title) = given(&info.title) {
        let _ = writeln!(
            body,
            "   <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>",
            escape(title)?
        );
    }
    if let Some(subject) = given(&info.subject) {
        let _ = writeln!(
            body,
            "   <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:description>",
            escape(subject)?
        );
    }
    if let Some(author) = given(&info.author) {
        let _ = writeln!(
            body,
            "   <dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>",
            escape(author)?
        );
    }
    if let Some(keywords) = given(&info.keywords) {
        let _ = writeln!(
            body,
            "   <pdf:Keywords>{}</pdf:Keywords>",
            escape(keywords)?
        );
    }
    if let Some(producer) = given(&info.producer) {
        let _ = writeln!(
            body,
            "   <pdf:Producer>{}</pdf:Producer>",
            escape(producer)?
        );
    }
    match info.trapped {
        Some(Trapped::True) => body.push_str("   <pdf:Trapped>True</pdf:Trapped>\n"),
        Some(Trapped::False) => body.push_str("   <pdf:Trapped>False</pdf:Trapped>\n"),
        Some(Trapped::Unknown) | None => {}
    }
    if let Some(creator) = given(&info.creator) {
        let _ = writeln!(
            body,
            "   <xmp:CreatorTool>{}</xmp:CreatorTool>",
            escape(creator)?
        );
    }
    if let Some(date) = &info.create {
        let _ = writeln!(body, "   <xmp:CreateDate>{date}</xmp:CreateDate>");
    }
    if let Some(date) = &info.modify {
        let _ = writeln!(body, "   <xmp:ModifyDate>{date}</xmp:ModifyDate>");
    }
    let packet = format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
         <rdf:Description rdf:about=\"\"\n    \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n    \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n    \
         xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\n\
         {body}  </rdf:Description>\n \
         </rdf:RDF>\n\
         </x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    );
    Ok(packet.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::xmp_date;

    #[test]
    fn dates_to_xmp() {
        for (raw, want) in [
            ("D:2026", Some("2026")),
            ("D:202611", Some("2026-11")),
            ("D:20261130", Some("2026-11-30")),
            ("D:202611301200Z", Some("2026-11-30T12:00:00Z")),
            ("D:20261130120000+03'00", Some("2026-11-30T12:00:00+03:00")),
            ("D:20261130120000-05'30'", Some("2026-11-30T12:00:00-05:30")),
            ("D:20261130120000+03", Some("2026-11-30T12:00:00+03:00")),
            ("20261130120000Z", Some("2026-11-30T12:00:00Z")),
            ("D:20261130120000", None),
            ("D:20261330", None),
            ("D:2026113", None),
            ("D:20261130250000Z", None),
            ("D:2026-11-30", None),
            ("", None),
        ] {
            assert_eq!(xmp_date(raw).as_deref(), want, "{raw}");
        }
    }
}
