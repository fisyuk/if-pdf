//! Описания расширений XMP (строка 45; бриф S1-60 П2б-1, Т39, Т40): проверка описаний по
//! таблицам ISO 19005-2, 6.6.2.3.3 (ч.1 — Cor.1, 6.7.8) и индексы описаний по
//! `pdfaSchema:namespaceURI`. Зовёт `xmp::objects` на пакете, уже разобранном для строки 44.
//!
//! «`valueType` определён» (6.6.2.3.3-8, -17; ч.1 — 6.7.8-9, -18; П2б-2): запись разбирается
//! `value_type::parse` по редакции текста XMP части и своим типам той же схемы (Т39).
//! `pdfaSchema:valueType` и `pdfaType:field` необязательны, поля экземпляров ValueType и Field
//! не пусты — A029 (TN 0010; Т39).
use std::collections::BTreeMap;
use std::ops::Range;

use ifpdf_conform::{Cause, Place};
use ifpdf_cos::ObjId;
use ifpdf_xmp::{Encoding, Packet, Property, RDF, Value};

use super::Ctx;
use super::xmp::State;
use crate::predefined::{EXTENSION, EXTENSION_PREFIX, Kind, SCHEMAS, Struct, edition, structure};
use crate::value_type::{self, Origin, Type};

/// Проверки «`valueType` определён»: поле `valueType` свойства и поля.
const VALUE_TYPE: [u8; 2] = [8, 17];

/// Правило поля с номером проверки `check` (ч.2/3 — 6.6.2.3.3; ч.1 — на 1 больше в 6.7.8).
fn field_rule(number: u8, check: u8) -> String {
    if number == 1 {
        format!("6.7.8-{}", check + 1)
    } else {
        format!("6.6.2.3.3-{check}")
    }
}

/// Лишнее поле: 6.6.2.3.2-1 (ч.1 — 6.7.8-1).
fn extra_rule(number: u8) -> &'static str {
    if number == 1 {
        "6.7.8-1"
    } else {
        "6.6.2.3.2-1"
    }
}

/// Контейнер: 6.6.2.3.3-1 (ч.1 — 6.7.8-2).
fn container_rule(number: u8) -> &'static str {
    if number == 1 {
        "6.7.8-2"
    } else {
        "6.6.2.3.3-1"
    }
}

/// Правила описаний (П2б-1 и «`valueType` определён» П2б-2) части `number`.
pub(super) fn rules(number: u8) -> Vec<String> {
    let mut out = vec![
        extra_rule(number).to_owned(),
        container_rule(number).to_owned(),
    ];
    out.extend((2..=18).map(|check| field_rule(number, check)));
    out
}

/// Все правила П2б-1 части — «не проверено».
pub(super) fn unchecked(cx: &mut Ctx<'_>, reason: &str, cause: Cause) {
    for rule in rules(cx.number) {
        cx.unchecked(&rule, reason, cause);
    }
}

/// Правила описаний к пакету потока `id` по его состоянию (таблица «Пакет потока» брифа);
/// `index` — применимые описания потока (Т40), для «`valueType` определён».
pub(super) fn check(
    cx: &mut Ctx<'_>,
    id: ObjId,
    state: &State,
    bytes: Option<&[u8]>,
    index: &Layered<'_>,
) {
    match state {
        State::Stopped(stop) => unchecked(cx, &stop.reason, stop.cause),
        State::Malformed(_) => {}
        State::Parsed(shape) if shape.packet.truncated() => unchecked(
            cx,
            &format!(
                "XMP packet model cut off deeper than {}",
                ifpdf_xmp::XMP_DEPTH
            ),
            Cause::Engine,
        ),
        State::Parsed(shape) => descriptions(cx, id, &shape.packet, bytes, index),
    }
}

/// Место находки: поток и байты свойства пакета.
fn place(id: ObjId, span: &Range<usize>) -> Place {
    Place {
        object: Some(id),
        span: Some(span.clone()),
        ..Place::default()
    }
}

/// Простое значение: `Value::Text`, `Value::Uri` (ISO 16684-1, 7.5) или `rdf:value`
/// квалифицированного значения (7.8).
pub(super) fn simple(value: &Value) -> Option<&str> {
    match value {
        Value::Text(text) | Value::Uri(text) => Some(text),
        Value::Struct(fields) => fields
            .iter()
            .find(|field| field.uri == RDF && field.name == "value")
            .and_then(|field| simple(&field.value)),
        _ => None,
    }
}

/// Элементы массива любого вида.
fn list(value: &Value) -> Vec<&Value> {
    match value {
        Value::Seq(items) | Value::Bag(items) => items.iter().collect(),
        Value::Alt(items) => items.iter().map(|(_, item)| item).collect(),
        _ => Vec::new(),
    }
}

/// Структуры-элементы массива любого вида (индекс: у не-структуры имён нет).
fn items(value: &Value) -> Vec<&[Property]> {
    list(value)
        .into_iter()
        .filter_map(|item| match item {
            Value::Struct(fields) => Some(fields.as_slice()),
            _ => None,
        })
        .collect()
}

/// Элементы массива как структуры для проверки полей: элемент не структура — структура без
/// полей (все поля таблицы отсутствуют; сам вид элемента — правило массива).
fn checked_items(value: &Value) -> Vec<&[Property]> {
    list(value)
        .into_iter()
        .map(|item| match item {
            Value::Struct(fields) => fields.as_slice(),
            _ => &[],
        })
        .collect()
}

/// Поле `name` структуры `which` (по URI полей и имени) — первое.
fn get<'p>(fields: &'p [Property], which: Struct, name: &str) -> Option<&'p Property> {
    let uri = structure(which).uri;
    fields
        .iter()
        .find(|field| field.uri == uri && field.name == name)
}

/// Контейнеры описаний пакета: все повторы `pdfaExtension:schemas` (Т39).
fn containers(packet: &Packet) -> impl Iterator<Item = &Property> {
    packet
        .properties()
        .iter()
        .filter(|property| property.uri == EXTENSION && property.name == SCHEMAS)
}

/// Значения атрибутов с локальным именем `local` при любом префиксе в тексте `text`.
pub(super) fn attribute_values<'t>(text: &'t str, local: &str) -> Vec<&'t str> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|rest| rest.find(local)) {
        let start = from + at;
        from = start + local.len();
        let before = text.get(..start).and_then(|head| head.chars().next_back());
        if !before.is_some_and(|symbol| symbol == ':' || symbol.is_whitespace()) {
            continue;
        }
        let Some(rest) = text.get(from..).map(str::trim_start) else {
            break;
        };
        let Some(rest) = rest.strip_prefix('=').map(str::trim_start) else {
            continue;
        };
        let Some(quote) = rest.chars().next().filter(|q| *q == '"' || *q == '\'') else {
            continue;
        };
        let Some(value) = rest.get(1..) else {
            continue;
        };
        if let Some(close) = value.find(quote)
            && let Some(value) = value.get(..close)
        {
            out.push(value);
        }
    }
    out
}

/// Текст свойства `whole` в кодировке пакета.
pub(super) fn text_of(bytes: &[u8], encoding: Encoding, whole: &Range<usize>) -> Option<String> {
    let slice = bytes.get(whole.clone())?;
    Some(match encoding {
        Encoding::Utf8 => String::from_utf8_lossy(slice).into_owned(),
        Encoding::Utf16Be | Encoding::Utf16Le => {
            let units = slice.as_chunks::<2>().0.iter().map(|pair| {
                if encoding == Encoding::Utf16Be {
                    u16::from_be_bytes(*pair)
                } else {
                    u16::from_le_bytes(*pair)
                }
            });
            char::decode_utf16(units)
                .map(|symbol| symbol.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
    })
}

/// Откат 1 брифа: вид значения вне модели `ifpdf-xmp` — атрибуты `parseType` (не `Resource`)
/// и `datatype` при любом префиксе в тексте свойства `whole` в кодировке пакета.
pub(super) fn unmodelled(bytes: &[u8], encoding: Encoding, whole: &Range<usize>) -> Option<String> {
    let text = text_of(bytes, encoding, whole)?;
    if let Some(kind) = attribute_values(&text, "parseType")
        .into_iter()
        .find(|kind| *kind != "Resource")
    {
        return Some(format!("rdf:parseType=\"{kind}\""));
    }
    if !attribute_values(&text, "datatype").is_empty() {
        return Some("rdf:datatype".to_owned());
    }
    None
}

/// Описания пакета (Т39).
fn descriptions(
    cx: &mut Ctx<'_>,
    id: ObjId,
    packet: &Packet,
    bytes: Option<&[u8]>,
    index: &Layered<'_>,
) {
    let number = cx.number;
    for property in containers(packet) {
        if let Some(bytes) = bytes
            && let Some(why) = unmodelled(bytes, packet.encoding(), &property.whole)
        {
            unchecked(
                cx,
                &format!(
                    "extension descriptions in stream {} {}: {why}: the value kind is outside the ifpdf-xmp model",
                    id.num, id.r#gen
                ),
                Cause::Engine,
            );
            continue;
        }
        let at = place(id, &property.whole);
        let rule = container_rule(number);
        if property.prefix != EXTENSION_PREFIX {
            cx.fail(
                rule,
                at.clone(),
                format!(
                    "description container with prefix '{}', not {EXTENSION_PREFIX}",
                    property.prefix
                ),
            );
        }
        match &property.value {
            Value::Bag(list) if list.iter().all(|item| matches!(item, Value::Struct(_))) => {}
            Value::Bag(_) => cx.fail(
                rule,
                at.clone(),
                "pdfaExtension:schemas element is not a structure",
            ),
            _ => cx.fail(rule, at.clone(), "pdfaExtension:schemas is not rdf:Bag"),
        }
        for fields in checked_items(&property.value) {
            let scope = Scope { index, uri: None };
            fields_of(cx, id, Struct::Schema, fields, &property.whole, &scope);
        }
    }
}

/// Вид значения поля не тот — причина.
fn wrong_kind(kind: Kind, value: &Value) -> Option<&'static str> {
    match kind {
        Kind::Text | Kind::Uri => simple(value).is_none().then_some("not a simple value"),
        Kind::Category => match simple(value) {
            None => Some("not a simple value"),
            Some("internal" | "external") => None,
            Some(_) => Some("neither internal nor external"),
        },
        Kind::Seq(_) => match value {
            Value::Seq(list) if list.iter().all(|item| matches!(item, Value::Struct(_))) => None,
            Value::Seq(_) => Some("rdf:Seq element is not a structure"),
            _ => Some("not rdf:Seq"),
        },
    }
}

/// Где разбирается запись типа: применимые описания потока и `pdfaSchema:namespaceURI`
/// описания, в котором лежит структура («та же схема», Т39).
struct Scope<'s, 'c> {
    index: &'s Layered<'c>,
    uri: Option<&'s str>,
}

/// «`valueType` определён» (-8, -17; ч.1 — -9, -18): запись `written` разбирается по
/// редакции текста XMP части и своим типам той же схемы (Т39). Не определён — нарушение;
/// индекс неполон (каталог не прочитан) — «не проверено» с его причиной.
fn defined_type(cx: &mut Ctx<'_>, rule: &str, at: Place, name: &str, written: &str, scope: &Scope) {
    let custom = |kind: &str| {
        scope
            .uri
            .is_some_and(|uri| scope.index.value_type(uri, kind).is_some())
    };
    if value_type::parse(written, edition(cx.number), Origin::Description, &custom) != Type::Unknown
    {
        return;
    }
    match scope.index.incomplete() {
        Some((reason, cause)) => cx.unchecked(rule, reason.clone(), *cause),
        None => cx.fail(
            rule,
            at,
            format!("field {name}: type '{written}' is not defined (neither in the XMP text nor in pdfaType of the same schema)"),
        ),
    }
}

/// Поля структуры `which` (Т39): нет поля, повтор, префикс, вид значения — правило поля;
/// поле вне таблицы — 6.6.2.3.2-1 (ч.1 — 6.7.8-1), одно на структуру. `span` — байты
/// ближайшего свойства пакета (контейнера или поля-массива).
fn fields_of(
    cx: &mut Ctx<'_>,
    id: ObjId,
    which: Struct,
    fields: &[Property],
    span: &Range<usize>,
    scope: &Scope,
) {
    let number = cx.number;
    let def = structure(which);
    let own;
    let scope = if which == Struct::Schema {
        own = Scope {
            index: scope.index,
            uri: get(fields, Struct::Schema, "namespaceURI").and_then(|f| simple(&f.value)),
        };
        &own
    } else {
        scope
    };
    for field in def.fields {
        let found: Vec<&Property> = fields
            .iter()
            .filter(|item| item.uri == def.uri && item.name == field.name)
            .collect();
        if let Kind::Seq(inner) = field.kind {
            for item in &found {
                for nested in checked_items(&item.value) {
                    fields_of(cx, id, inner, nested, &item.whole, scope);
                }
            }
        }
        let rule = field_rule(number, field.check);
        let name = format!("{}:{}", def.prefix, field.name);
        match found.as_slice() {
            // A029 (TN 0010, резолюция рабочей группы ISO; Т39): `pdfaSchema:valueType` и
            // `pdfaType:field` могут отсутствовать — пустой массив.
            [] if (which == Struct::Schema && field.name == "valueType")
                || (which == Struct::ValueType && field.name == "field") => {}
            [] => cx.fail(&rule, place(id, span), format!("no field {name}")),
            [one] => {
                if one.prefix != def.prefix {
                    cx.fail(
                        &rule,
                        place(id, &one.whole),
                        format!("field {name} with prefix '{}'", one.prefix),
                    );
                }
                if let Some(why) = wrong_kind(field.kind, &one.value) {
                    cx.fail(
                        &rule,
                        place(id, &one.whole),
                        format!("field {name}: {why} (type {})", field.written),
                    );
                } else if matches!(which, Struct::ValueType | Struct::Field)
                    && simple(&one.value) == Some("")
                {
                    // A029: поля экземпляров ValueType и Field — «present and not empty».
                    cx.fail(
                        &rule,
                        place(id, &one.whole),
                        format!("field {name} is empty (TN 0010, A029)"),
                    );
                } else if VALUE_TYPE.contains(&field.check)
                    && let Some(written) = simple(&one.value)
                {
                    defined_type(cx, &rule, place(id, &one.whole), &name, written, scope);
                }
            }
            many => cx.fail(
                &rule,
                place(id, span),
                format!("field {name} repeated ({} times)", many.len()),
            ),
        }
    }
    let extra: Vec<String> = fields
        .iter()
        .filter(|item| !(item.uri == def.uri && def.fields.iter().any(|f| f.name == item.name)))
        .map(|item| format!("{}:{}", item.prefix, item.name))
        .collect();
    if let Some(first) = extra.first() {
        cx.fail(
            extra_rule(number),
            place(id, span),
            format!(
                "field outside the table in structure {}: {first} (such fields: {})",
                def.prefix,
                extra.len()
            ),
        );
    }
}

/// Свой тип описания: пространство полей и поля (имя → `pdfaField:valueType`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Defined {
    pub namespace: Option<String>,
    pub fields: BTreeMap<String, Option<String>>,
}

/// Описание одной схемы: свойства (имя → `pdfaProperty:valueType`) и свои типы.
#[derive(Debug, Default)]
struct Described {
    properties: BTreeMap<String, Option<String>>,
    types: BTreeMap<String, Defined>,
}

/// Индекс описаний одного пакета по `pdfaSchema:namespaceURI` (Т40): объединение описаний
/// той же URI из всех контейнеров пакета (первое имя — в силе). Пакет не прочитан —
/// индекс «неполон» с причиной.
#[derive(Debug, Default)]
pub(crate) struct Index {
    schemas: BTreeMap<String, Described>,
    incomplete: Option<(String, Cause)>,
}

impl Index {
    /// Индекс пакета по состоянию (таблица «Пакет потока» брифа): нет пакета и `Malformed` —
    /// пуст; не прочитан или срезан — «неполон».
    pub(crate) fn of(state: Option<&State>) -> Index {
        match state {
            None | Some(State::Malformed(_)) => Index::default(),
            Some(State::Stopped(stop)) => Index {
                incomplete: Some((stop.reason.clone(), stop.cause)),
                ..Index::default()
            },
            Some(State::Parsed(shape)) if shape.packet.truncated() => Index {
                incomplete: Some((
                    format!(
                        "XMP packet model cut off deeper than {}",
                        ifpdf_xmp::XMP_DEPTH
                    ),
                    Cause::Engine,
                )),
                ..Index::default()
            },
            Some(State::Parsed(shape)) => Index::build(&shape.packet),
        }
    }

    /// Индекс разобранного пакета; описания с дефектами Т39 тоже описывают (Т40).
    pub(crate) fn build(packet: &Packet) -> Index {
        let mut index = Index::default();
        for container in containers(packet) {
            for schema in items(&container.value) {
                let Some(uri) = get(schema, Struct::Schema, "namespaceURI")
                    .and_then(|field| simple(&field.value))
                else {
                    continue;
                };
                let described = index.schemas.entry(uri.to_owned()).or_default();
                for field in schema.iter().filter(|field| {
                    field.uri == structure(Struct::Schema).uri && field.name == "property"
                }) {
                    for property in items(&field.value) {
                        let Some(name) =
                            get(property, Struct::Property, "name").and_then(|f| simple(&f.value))
                        else {
                            continue;
                        };
                        let kind = get(property, Struct::Property, "valueType")
                            .and_then(|f| simple(&f.value))
                            .map(str::to_owned);
                        described.properties.entry(name.to_owned()).or_insert(kind);
                    }
                }
                for field in schema.iter().filter(|field| {
                    field.uri == structure(Struct::Schema).uri && field.name == "valueType"
                }) {
                    for kind in items(&field.value) {
                        let Some(name) =
                            get(kind, Struct::ValueType, "type").and_then(|f| simple(&f.value))
                        else {
                            continue;
                        };
                        let mut defined = Defined {
                            namespace: get(kind, Struct::ValueType, "namespaceURI")
                                .and_then(|f| simple(&f.value))
                                .map(str::to_owned),
                            fields: BTreeMap::new(),
                        };
                        for list in kind.iter().filter(|f| {
                            f.uri == structure(Struct::ValueType).uri && f.name == "field"
                        }) {
                            for item in items(&list.value) {
                                let Some(field_name) =
                                    get(item, Struct::Field, "name").and_then(|f| simple(&f.value))
                                else {
                                    continue;
                                };
                                let field_type = get(item, Struct::Field, "valueType")
                                    .and_then(|f| simple(&f.value))
                                    .map(str::to_owned);
                                defined
                                    .fields
                                    .entry(field_name.to_owned())
                                    .or_insert(field_type);
                            }
                        }
                        described.types.entry(name.to_owned()).or_insert(defined);
                    }
                }
            }
        }
        index
    }

    /// Причина, по которой индекс неполон.
    pub(crate) fn incomplete(&self) -> Option<&(String, Cause)> {
        self.incomplete.as_ref()
    }

    /// Свойство `name` схемы `uri`: `Some(тип)` — описано (тип может не быть задан).
    fn property(&self, uri: &str, name: &str) -> Option<&Option<String>> {
        self.schemas.get(uri)?.properties.get(name)
    }

    /// Свой тип `name` схемы `uri`.
    fn value_type(&self, uri: &str, name: &str) -> Option<&Defined> {
        self.schemas.get(uri)?.types.get(name)
    }
}

/// Индекс потока вне каталога поверх каталожного (Т40, ISO 19005-2, 6.6.2.3.2): схема —
/// объединение описаний той же URI, своё (URI, имя) вытесняет каталожное. Каталожный
/// строится один раз на проверку и только читается.
pub(crate) struct Layered<'c> {
    catalog: &'c Index,
    own: Index,
}

impl<'c> Layered<'c> {
    pub(crate) fn new(catalog: &'c Index, own: Index) -> Self {
        Layered { catalog, own }
    }

    pub(crate) fn property(&self, uri: &str, name: &str) -> Option<&Option<String>> {
        self.own
            .property(uri, name)
            .or_else(|| self.catalog.property(uri, name))
    }

    pub(crate) fn value_type(&self, uri: &str, name: &str) -> Option<&Defined> {
        self.own
            .value_type(uri, name)
            .or_else(|| self.catalog.value_type(uri, name))
    }

    /// Неполон свой индекс или каталожный — причина (сначала своя).
    pub(crate) fn incomplete(&self) -> Option<&(String, Cause)> {
        self.own.incomplete().or_else(|| self.catalog.incomplete())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::Stop;

    const NS: &str = "http://example.com/ns/";

    /// Пакет с одним описанием схемы `NS`: свойства (имя, тип) и свои типы (имя).
    fn packet(properties: &[(&str, &str)], types: &[&str]) -> Packet {
        let properties: String = properties
            .iter()
            .map(|(name, kind)| {
                format!(
                    "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>{name}</pdfaProperty:name>\
                     <pdfaProperty:valueType>{kind}</pdfaProperty:valueType>\
                     <pdfaProperty:category>external</pdfaProperty:category>\
                     <pdfaProperty:description>d</pdfaProperty:description></rdf:li>"
                )
            })
            .collect();
        let types: String = types
            .iter()
            .map(|name| {
                format!(
                    "<rdf:li rdf:parseType=\"Resource\"><pdfaType:type>{name}</pdfaType:type>\
                     <pdfaType:namespaceURI>{NS}t#</pdfaType:namespaceURI>\
                     <pdfaType:prefix>t</pdfaType:prefix>\
                     <pdfaType:description>d</pdfaType:description>\
                     <pdfaType:field><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
                     <pdfaField:name>f</pdfaField:name><pdfaField:valueType>Text</pdfaField:valueType>\
                     <pdfaField:description>d</pdfaField:description></rdf:li></rdf:Seq>\
                     </pdfaType:field></rdf:li>"
                )
            })
            .collect();
        let text = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
             xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" \
             xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
             xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
             xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\" \
             xmlns:pdfaType=\"http://www.aiim.org/pdfa/ns/type#\" \
             xmlns:pdfaField=\"http://www.aiim.org/pdfa/ns/field#\">\
             <pdfaExtension:schemas><rdf:Bag><rdf:li rdf:parseType=\"Resource\">\
             <pdfaSchema:schema>s</pdfaSchema:schema>\
             <pdfaSchema:namespaceURI>{NS}</pdfaSchema:namespaceURI>\
             <pdfaSchema:prefix>ex</pdfaSchema:prefix>\
             <pdfaSchema:property><rdf:Seq>{properties}</rdf:Seq></pdfaSchema:property>\
             <pdfaSchema:valueType><rdf:Seq>{types}</rdf:Seq></pdfaSchema:valueType>\
             </rdf:li></rdf:Bag></pdfaExtension:schemas></rdf:Description></rdf:RDF></x:xmpmeta>"
        );
        ifpdf_xmp::parse(text.as_bytes()).expect("пакет")
    }

    /// Тип каталожного описания той же схемы виден потоку страницы; своё (URI, имя)
    /// вытесняет каталожное (Т40; ревью брифа П2б, адвокат 4).
    #[test]
    fn catalog_type_is_seen_by_page() {
        let catalog = Index::build(&packet(&[("p", "Text")], &["Mine"]));
        let page = Index::build(&packet(&[("p", "Mine"), ("q", "Integer")], &[]));
        let layered = Layered::new(&catalog, page);
        let mine = layered.value_type(NS, "Mine").expect("тип каталога");
        assert_eq!(mine.namespace.as_deref(), Some("http://example.com/ns/t#"));
        assert_eq!(mine.fields.get("f"), Some(&Some("Text".to_owned())));
        assert_eq!(layered.property(NS, "p"), Some(&Some("Mine".to_owned())));
        assert_eq!(layered.property(NS, "q"), Some(&Some("Integer".to_owned())));
        assert_eq!(layered.property(NS, "r"), None);
        assert_eq!(layered.property("http://other/", "p"), None);
        assert!(layered.incomplete().is_none());
    }

    /// Пакет каталога не распакован (ошибка фильтра) — индекс каталога «неполон» (`File`), и
    /// индекс страницы поверх него — тоже; `Malformed` и «нет пакета» — пуст и полон.
    #[test]
    fn unread_catalog_is_incomplete() {
        let stopped = State::Stopped(Stop {
            reason: "поток 4 0: не распаковывается".into(),
            cause: Cause::File,
        });
        let catalog = Index::of(Some(&stopped));
        assert_eq!(
            catalog.incomplete().map(|(_, cause)| *cause),
            Some(Cause::File)
        );
        let layered = Layered::new(&catalog, Index::build(&packet(&[("p", "Text")], &[])));
        assert_eq!(
            layered.incomplete().map(|(_, cause)| *cause),
            Some(Cause::File)
        );
        assert!(layered.property(NS, "p").is_some());
        assert!(
            Index::of(Some(&State::Malformed("x".into())))
                .incomplete()
                .is_none()
        );
        assert!(Index::of(None).incomplete().is_none());
    }

    /// Откат 1: `parseType` не `Resource` и `datatype` при любом префиксе — вне модели.
    #[test]
    fn unmodelled_attributes() {
        let text = "<a rdf:parseType=\"Resource\"><b x:parseType = 'Literal'/></a>";
        let whole = 0..text.len();
        assert!(unmodelled(text.as_bytes(), Encoding::Utf8, &whole).is_some());
        let text = "<a rdf:parseType=\"Resource\"><b>parseType=\"Literal\"</b></a>";
        assert!(unmodelled(text.as_bytes(), Encoding::Utf8, &(0..text.len())).is_none());
        let text = "<a q:datatype=\"x\"/>";
        assert!(unmodelled(text.as_bytes(), Encoding::Utf8, &(0..text.len())).is_some());
    }
}
