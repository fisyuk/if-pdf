//! Вид RDF пакета XMP (ISO 16684-1:2012, §7.4, §7.9.2.5; бриф S1-60 П2а, Т32): один
//! разбор даёт и модель [`Packet`] (та же, что у [`crate::parse`]), и нарушения вида с
//! местом в байтах входа.
//!
//! Это вид, а не грамматика RDF/XML: проверяются только запреты XMP на верхнем уровне —
//! `rdf:RDF` ровно один, в нём только `rdf:Description`, непробельного текста прямо в
//! `rdf:RDF` и в верхнем `rdf:Description` нет, непустые `rdf:about` верхних
//! `rdf:Description` совпадают (пустой и отсутствующий терпимы, §7.4).
//!
//! Путь и пределы — как у [`crate::parse`]; отличие одно: ограничения движка отделены от
//! неправильного пакета. UTF-32 по метке порядка байтов (§7.1 его допускает), UTF-16 и
//! UTF-32 без метки (§7.1: метка у них — «should»; кодировка видна по первым байтам `<?`,
//! XML 1.0, приложение F.1) и DTD — `Unsupported`, а не `Malformed`.
use std::ops::Range;

use ifpdf_cos::{Error, ErrorKind};
use roxmltree::{Document, Node};

use crate::decode::{self, Decoded};
use crate::{Encoding, Packet, RDF, XMP_NODES, model};

/// A violation of the RDF shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Fault {
    /// There is not exactly one `rdf:RDF` in the packet (§7.4; Annex C, C.2.2: the element is
    /// required).
    RdfCount,
    /// A child element of `rdf:RDF` is not `rdf:Description`: a typed node or another element
    /// (§7.4, §7.9.2.5).
    TypedNode,
    /// Non-white-space text directly in `rdf:RDF` or in a top `rdf:Description` (§7.4).
    Text,
    /// The top `rdf:Description` elements have different non-empty `rdf:about` (§7.4).
    About,
}

/// A shape violation and its place — in input bytes (with the byte order mark).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Violation {
    pub fault: Fault,
    pub at: Range<usize>,
}

/// The result of [`shape`]: the packet model and the shape violations in the order of place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Shape {
    pub packet: Packet,
    pub violations: Vec<Violation>,
}

/// Начала `<?` в UTF-32 BE, LE и UTF-16 BE, LE без метки (XML 1.0, приложение F.1).
const UNMARKED: [&[u8]; 4] = [
    &[0, 0, 0, b'<'],
    &[b'<', 0, 0, 0],
    &[0, b'<', 0, b'?'],
    &[b'<', 0, b'?', 0],
];

/// Parse a packet and check the RDF shape.
///
/// Failures are as for [`crate::parse`] (`Limit` — the pre-check and the node limit, `Malformed` —
/// encoding and XML), except the engine's restrictions: UTF-32 by mark and DTD — `Unsupported`.
pub fn shape(bytes: &[u8]) -> Result<Shape, Error> {
    if bytes.starts_with(&[0, 0, 0xFE, 0xFF]) || bytes.starts_with(&[0xFF, 0xFE, 0, 0]) {
        return Err(Error::new(ErrorKind::Unsupported, "UTF-32 is unreadable"));
    }
    if UNMARKED.iter().any(|start| bytes.starts_with(start)) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "UTF-16 and UTF-32 without a byte order mark are unreadable",
        ));
    }
    let decoded = decode::decode(bytes)?;
    decode::precheck(decoded.text.as_bytes())?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: XMP_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    let tree = match Document::parse_with_options(&decoded.text, options) {
        Ok(tree) => tree,
        Err(roxmltree::Error::NodesLimitReached) => {
            return Err(Error::new(
                ErrorKind::Limit,
                format!("more than {XMP_NODES} nodes"),
            ));
        }
        Err(roxmltree::Error::DtdDetected) => {
            return Err(Error::new(ErrorKind::Unsupported, "DTD is unreadable"));
        }
        Err(error) => {
            return Err(Error::new(
                ErrorKind::Malformed,
                format!("not XML: {error}"),
            ));
        }
    };
    let packet = model::build(&tree, &decoded);
    let mut violations = faults(&tree);
    violations.sort_by_key(|violation| (violation.at.start, violation.at.end));
    locate(&mut violations, &decoded);
    Ok(Shape { packet, violations })
}

fn is_rdf(node: &Node<'_, '_>, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(RDF) && node.tag_name().name() == local
}

/// Пробельные знаки XML 1.0 (§2.3, правило [3]).
fn blank(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

/// Нарушения вида; места — в тексте после декодирования.
fn faults(tree: &Document<'_>) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut found = |fault: Fault, at: Range<usize>| out.push(Violation { fault, at });
    let mut count = 0usize;
    let mut about: Option<&str> = None;
    for rdf in tree.descendants().filter(|node| is_rdf(node, "RDF")) {
        count += 1;
        if count == 2 {
            found(Fault::RdfCount, rdf.range());
        }
        for child in rdf.children() {
            if child.is_text() {
                if !child.text().is_none_or(blank) {
                    found(Fault::Text, child.range());
                }
                continue;
            }
            if !child.is_element() {
                continue;
            }
            if !is_rdf(&child, "Description") {
                found(Fault::TypedNode, child.range());
                continue;
            }
            for inner in child.children().filter(Node::is_text) {
                if !inner.text().is_none_or(blank) {
                    found(Fault::Text, inner.range());
                }
            }
            let value = child.attribute((RDF, "about")).unwrap_or("");
            if value.is_empty() {
                continue;
            }
            match about {
                None => about = Some(value),
                Some(first) if first != value => found(Fault::About, child.range()),
                Some(_) => {}
            }
        }
    }
    if count == 0 {
        found(Fault::RdfCount, tree.root_element().range());
    }
    out
}

/// Места нарушений (отсортированных по началу) — из текста в байты входа.
fn locate(violations: &mut [Violation], decoded: &Decoded<'_>) {
    let bom = decoded.bom;
    if decoded.encoding == Encoding::Utf8 {
        for violation in violations {
            violation.at = violation.at.start + bom..violation.at.end + bom;
        }
        return;
    }
    // UTF-16: число единиц до каждого смещения — одним проходом по возрастанию.
    let text: &str = &decoded.text;
    let mut offsets: Vec<usize> = violations
        .iter()
        .flat_map(|violation| [violation.at.start, violation.at.end])
        .collect();
    offsets.sort_unstable();
    offsets.dedup();
    let mut mapped = Vec::with_capacity(offsets.len());
    let (mut position, mut units) = (0usize, 0usize);
    for &offset in &offsets {
        if let Some(between) = text.get(position..offset) {
            units += between.encode_utf16().count();
            position = offset;
        }
        mapped.push(bom + 2 * units);
    }
    let map = |at: usize| {
        offsets
            .binary_search(&at)
            .ok()
            .and_then(|index| mapped.get(index).copied())
            .unwrap_or(at)
    };
    for violation in violations {
        violation.at = map(violation.at.start)..map(violation.at.end);
    }
}
