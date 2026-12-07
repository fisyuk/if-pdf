//! Модель пакета из дерева `roxmltree`: обёртка (§7.3.2), объявления пространств имён,
//! свойства верхних `rdf:Description` (§7.4) и их значения (§7.5–7.9), места в байтах входа.
use std::ops::Range;

use roxmltree::{Attribute, Document, Node};

use crate::decode::Decoded;
use crate::{Encoding, Form, Packet, Property, RDF, Value, XML, XMP_DEPTH, XPacket};

pub(crate) fn build(tree: &Document<'_>, decoded: &Decoded<'_>) -> Packet {
    let text: &str = &decoded.text;
    let mut properties = Vec::new();
    let mut truncated = false;
    for rdf in tree.descendants().filter(|node| is_rdf(node, "RDF")) {
        for description in rdf.children().filter(|node| is_rdf(node, "Description")) {
            fields(description, text, 0, &mut truncated, &mut properties);
        }
    }
    translate(&mut properties, decoded);
    Packet {
        encoding: decoded.encoding,
        header: xpacket(tree),
        namespaces: namespaces(tree, text),
        properties,
        truncated,
    }
}

fn is_rdf(node: &Node<'_, '_>, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(RDF) && node.tag_name().name() == local
}

/// Атрибуты RDF, которые читаются и без пространства имён: неквалифицированные `ID`,
/// `about`, `resource`, `parseType`, `type` — атрибуты `rdf:` (W3C
/// REC-rdf-syntax-grammar-20040210, 6.1.4); прочие неквалифицированные — как в файле.
const BARE_RDF: [&str; 5] = ["ID", "about", "resource", "parseType", "type"];

/// Локальное имя атрибута RDF: `rdf:имя` или неквалифицированный двойник из [`BARE_RDF`].
fn rdf_name<'a>(attribute: &Attribute<'a, '_>) -> Option<&'a str> {
    match attribute.namespace() {
        Some(RDF) => Some(attribute.name()),
        None if BARE_RDF.contains(&attribute.name()) => Some(attribute.name()),
        _ => None,
    }
}

/// Атрибут RDF `local` узла: `rdf:local`, иначе неквалифицированный двойник.
pub(crate) fn rdf_attribute<'a, 'input>(
    node: &Node<'a, 'input>,
    local: &str,
) -> Option<Attribute<'a, 'input>> {
    node.attribute_node((RDF, local)).or_else(|| {
        BARE_RDF
            .contains(&local)
            .then(|| node.attribute_node(local))
            .flatten()
    })
}

/// Атрибут `rdf:Description`, который свойством не является (§7.4; прил. C, C.2.4).
fn service(attribute: &Attribute<'_, '_>) -> bool {
    attribute.namespace() == Some(XML)
        || matches!(rdf_name(attribute), Some("about" | "ID" | "nodeID"))
}

/// Поля `rdf:Description` (верхнего или вложенного): атрибуты, затем дочерние элементы.
/// `cut` — признак среза вложенности ([`XMP_DEPTH`]).
fn fields(
    description: Node<'_, '_>,
    text: &str,
    depth: usize,
    cut: &mut bool,
    out: &mut Vec<Property>,
) {
    for attribute in description.attributes().filter(|a| !service(a)) {
        out.push(attribute_property(&attribute, text));
    }
    for child in description.children().filter(Node::is_element) {
        out.push(element_property(child, text, depth, cut));
    }
}

/// Префикс имени `qname` (`p:name` → `p`; без двоеточия — пустой).
fn prefix(qname: &str) -> String {
    qname
        .split_once(':')
        .map_or(String::new(), |(prefix, _)| prefix.to_string())
}

/// Начало пробельных знаков перед `at`.
fn space_before(text: &str, at: usize) -> usize {
    let head = text.as_bytes().get(..at).unwrap_or_default();
    let kept = head
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        .map_or(0, |index| index + 1);
    kept.min(at)
}

fn attribute_property(attribute: &Attribute<'_, '_>, text: &str) -> Property {
    let range = attribute.range();
    let qname = text.get(attribute.range_qname()).unwrap_or_default();
    Property {
        uri: rdf_name(attribute)
            .map_or(attribute.namespace().unwrap_or_default(), |_| RDF)
            .to_string(),
        prefix: prefix(qname),
        name: attribute.name().to_string(),
        value: Value::Text(attribute.value().to_string()),
        form: Form::Attribute,
        span: attribute.range_value(),
        whole: space_before(text, range.start)..range.end,
    }
}

/// Конец начального тега элемента с `<` в `start`: индекс `>` вне кавычек и признак
/// пустого тега `<p/>`.
fn start_tag(text: &str, start: usize) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut quote = None;
    let mut at = start + 1;
    while let Some(&byte) = bytes.get(at) {
        match quote {
            Some(q) if byte == q => quote = None,
            Some(_) => {}
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if byte == b'>' => {
                let empty = at > start && bytes.get(at - 1) == Some(&b'/');
                return (at, empty);
            }
            None => {}
        }
        at += 1;
    }
    (bytes.len(), false)
}

/// Содержимое элемента: от конца начального тега до начала конечного; у пустого тега —
/// пустой диапазон перед `/>`.
fn content(node: &Node<'_, '_>, text: &str) -> Range<usize> {
    let range = node.range();
    let (gt, empty) = start_tag(text, range.start);
    if empty {
        let at = gt.saturating_sub(1);
        return at..at;
    }
    let start = (gt + 1).min(range.end);
    let end = text
        .as_bytes()
        .get(start..range.end)
        .and_then(|inner| inner.windows(2).rposition(|pair| pair == b"</"))
        .map_or(range.end, |at| start + at);
    start..end
}

fn element_property(node: Node<'_, '_>, text: &str, depth: usize, cut: &mut bool) -> Property {
    let range = node.range();
    let qname: &str = text
        .get(range.start + 1..)
        .and_then(|rest| {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .unwrap_or(rest.len());
            rest.get(..end)
        })
        .unwrap_or_default();
    let (value, span) = value_of(node, text, depth, cut);
    Property {
        uri: node.tag_name().namespace().unwrap_or_default().to_string(),
        prefix: prefix(qname),
        name: node.tag_name().name().to_string(),
        value,
        form: Form::Element,
        span,
        whole: range,
    }
}

/// Значение элемента-свойства или `rdf:li` и его span (§7.5–7.9). Пустой элемент — по
/// правилам ISO 16684-1 прил. C, C.2.12, в их порядке: `rdf:value` — простое значение
/// (правило 1), `rdf:resource` — URI (правило 2, §7.5), иначе пустой текст (правило 3)
/// или поля-атрибуты (правило 4, §7.9.2.4). `rdf:resource` у непустого элемента — URI, как
/// читал S1-42. `rdf:parseType` и `rdf:resource` — и без префикса ([`BARE_RDF`]).
fn value_of(node: Node<'_, '_>, text: &str, depth: usize, cut: &mut bool) -> (Value, Range<usize>) {
    let span = content(&node, text);
    if depth >= XMP_DEPTH {
        *cut = true;
        return (Value::Struct(Vec::new()), span);
    }
    let elements: Vec<Node<'_, '_>> = node.children().filter(Node::is_element).collect();
    if rdf_attribute(&node, "parseType").map(|kind| kind.value()) == Some("Resource") {
        let fields = elements
            .into_iter()
            .map(|child| element_property(child, text, depth + 1, cut))
            .collect();
        return (Value::Struct(fields), span);
    }
    if let [only] = elements.as_slice() {
        if is_rdf(only, "Seq") || is_rdf(only, "Bag") || is_rdf(only, "Alt") {
            return (array(*only, text, depth + 1, cut), span);
        }
        if is_rdf(only, "Description") {
            let mut out = Vec::new();
            fields(*only, text, depth + 1, cut, &mut out);
            return (Value::Struct(out), span);
        }
    }
    if !elements.is_empty() {
        let fields = elements
            .into_iter()
            .map(|child| element_property(child, text, depth + 1, cut))
            .collect();
        return (Value::Struct(fields), span);
    }
    let value: String = node
        .children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect();
    if value.is_empty()
        && let Some(simple) = node.attribute_node((RDF, "value"))
    {
        return (
            Value::Text(simple.value().to_string()),
            simple.range_value(),
        );
    }
    if let Some(resource) = rdf_attribute(&node, "resource") {
        return (
            Value::Uri(resource.value().to_string()),
            resource.range_value(),
        );
    }
    if value.is_empty() {
        let fields: Vec<Property> = node
            .attributes()
            .filter(|attribute| !service(attribute) && rdf_name(attribute) != Some("parseType"))
            .map(|attribute| attribute_property(&attribute, text))
            .collect();
        if !fields.is_empty() {
            return (Value::Struct(fields), span);
        }
    }
    (Value::Text(value), span)
}

/// Массив (§7.7): элементы `rdf:li` по порядку; у `Alt` — `xml:lang` элемента.
fn array(list: Node<'_, '_>, text: &str, depth: usize, cut: &mut bool) -> Value {
    let items = list.children().filter(|node| is_rdf(node, "li"));
    if is_rdf(&list, "Alt") {
        return Value::Alt(
            items
                .map(|item| {
                    let lang = item.attribute((XML, "lang")).map(str::to_string);
                    (lang, value_of(item, text, depth, cut).0)
                })
                .collect(),
        );
    }
    let values = items
        .map(|item| value_of(item, text, depth, cut).0)
        .collect();
    if is_rdf(&list, "Seq") {
        Value::Seq(values)
    } else {
        Value::Bag(values)
    }
}

/// Псевдоатрибуты инструкции обработки: `имя="значение"` или `имя='значение'`.
fn pseudo(value: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = value;
    loop {
        rest = rest.trim_start();
        let Some(eq) = rest.find('=') else {
            return out;
        };
        let (name, tail) = rest.split_at(eq);
        let name = name.trim_end();
        let tail = tail.get(1..).unwrap_or_default().trim_start();
        let Some(quote) = tail.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            return out;
        };
        let body = tail.get(1..).unwrap_or_default();
        let Some(end) = body.find(quote) else {
            return out;
        };
        out.push((name, body.get(..end).unwrap_or_default()));
        rest = body.get(end + 1..).unwrap_or_default();
    }
}

/// Обёртка `xpacket` (§7.3.2): первый заголовок с `begin` и первый хвост с `end` после
/// него.
fn xpacket(tree: &Document<'_>) -> Option<XPacket> {
    let mut header: Option<XPacket> = None;
    for node in tree.descendants() {
        let Some(pi) = node.pi() else { continue };
        if pi.target != "xpacket" {
            continue;
        }
        let attributes = pseudo(pi.value.unwrap_or_default());
        let get = |key: &str| {
            attributes
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.to_string())
        };
        match header.as_mut() {
            None => {
                if let Some(begin) = get("begin") {
                    header = Some(XPacket {
                        begin,
                        id: get("id"),
                        bytes: get("bytes"),
                        encoding: get("encoding"),
                        end: None,
                    });
                }
            }
            Some(found) => {
                if let Some(end) = get("end") {
                    found.end = Some(end);
                    break;
                }
            }
        }
    }
    header
}

/// Объявления пространств имён по первому появлению: у элементов, в начальном теге
/// которых есть `xmlns` (их не больше [`crate::XMP_XMLNS`] после предпроверки), — новые
/// пары области видимости.
fn namespaces(tree: &Document<'_>, text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for node in tree.descendants().filter(Node::is_element) {
        let start = node.range().start;
        let (gt, _) = start_tag(text, start);
        let declares = text
            .as_bytes()
            .get(start..gt)
            .is_some_and(|tag| tag.windows(5).any(|window| window == b"xmlns"));
        if !declares {
            continue;
        }
        for namespace in node.namespaces() {
            let name = namespace.name().unwrap_or_default();
            if name == "xml" {
                continue;
            }
            if !out
                .iter()
                .any(|(prefix, uri)| prefix == name && uri == namespace.uri())
            {
                out.push((name.to_string(), namespace.uri().to_string()));
            }
        }
    }
    out
}

/// Смещения модели (в тексте после декодирования) — в байты входа.
fn translate(properties: &mut [Property], decoded: &Decoded<'_>) {
    if decoded.encoding == Encoding::Utf8 {
        let bom = decoded.bom;
        apply(properties, &mut |at| at + bom);
        return;
    }
    let mut offsets = Vec::new();
    collect(properties, &mut offsets);
    offsets.sort_unstable();
    offsets.dedup();
    let text: &str = &decoded.text;
    let mut mapped = Vec::with_capacity(offsets.len());
    let (mut position, mut units) = (0usize, 0usize);
    for &offset in &offsets {
        if let Some(between) = text.get(position..offset) {
            units += between.encode_utf16().count();
            position = offset;
        }
        mapped.push(decoded.bom + 2 * units);
    }
    apply(properties, &mut |at| {
        offsets
            .binary_search(&at)
            .ok()
            .and_then(|index| mapped.get(index).copied())
            .unwrap_or(at)
    });
}

fn collect(properties: &[Property], out: &mut Vec<usize>) {
    for property in properties {
        out.extend([
            property.span.start,
            property.span.end,
            property.whole.start,
            property.whole.end,
        ]);
        collect_value(&property.value, out);
    }
}

fn collect_value(value: &Value, out: &mut Vec<usize>) {
    match value {
        Value::Struct(fields) => collect(fields, out),
        Value::Seq(items) | Value::Bag(items) => {
            items.iter().for_each(|item| collect_value(item, out));
        }
        Value::Alt(items) => items.iter().for_each(|(_, item)| collect_value(item, out)),
        Value::Text(_) | Value::Uri(_) => {}
    }
}

fn apply(properties: &mut [Property], map: &mut impl FnMut(usize) -> usize) {
    for property in properties {
        property.span = map(property.span.start)..map(property.span.end);
        property.whole = map(property.whole.start)..map(property.whole.end);
        apply_value(&mut property.value, map);
    }
}

fn apply_value(value: &mut Value, map: &mut impl FnMut(usize) -> usize) {
    match value {
        Value::Struct(fields) => apply(fields, map),
        Value::Seq(items) | Value::Bag(items) => {
            items.iter_mut().for_each(|item| apply_value(item, map));
        }
        Value::Alt(items) => items
            .iter_mut()
            .for_each(|(_, item)| apply_value(item, map)),
        Value::Text(_) | Value::Uri(_) => {}
    }
}
