//! Предопределённое для строк 44–45 (бриф S1-60 П2б-1, П2б-2; Т17, Т39): свойства, которые
//! предопределяет сама ISO 19005, типы-структуры описаний расширений и доступ к перечням
//! XMP Specification 2004 (ч.1) и 2005 (ч.2/3) — `xmp_lists.rs`, сгенерированным из
//! `docs/tasks/S1-60/data/xmp-*.tsv` (Т37). Источник — на строку.
use std::cmp::Ordering;

use crate::claim::PDFAID;
use crate::xmp_lists::{
    FIELDS_2004, FIELDS_2005, PROPERTIES_2004, PROPERTIES_2005, TYPES_2004, TYPES_2005,
};

/// Контейнер описаний (ISO 19005-2, 6.6.2.3.3, табл. 2; ч.1 — Cor.1, 6.7.8, табл. 2).
pub(crate) const EXTENSION: &str = "http://www.aiim.org/pdfa/ns/extension/";
/// Префикс контейнера: «The required schema namespace prefix is pdfaExtension».
pub(crate) const EXTENSION_PREFIX: &str = "pdfaExtension";
/// Свойство контейнера.
pub(crate) const SCHEMAS: &str = "schemas";
/// Пространство XMP Media Management (ISO 19005-1 Cor.2, 6.7.2).
const MM: &str = "http://ns.adobe.com/xap/1.0/mm/";

/// Свойство, предопределённое ISO 19005: пространство, локальное имя, тип по тексту и
/// источник.
#[derive(Debug)]
pub(crate) struct Defined {
    pub uri: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    #[allow(dead_code)] // Источник строки данных — для читателя.
    pub source: &'static str,
}

const fn defined(
    uri: &'static str,
    name: &'static str,
    kind: &'static str,
    source: &'static str,
) -> Defined {
    Defined {
        uri,
        name,
        kind,
        source,
    }
}

/// Ч.1: «the extension schemas defined in this part» (Cor.2, 6.7.2) и `xmpMM:InstanceID`.
const PART1: &[Defined] = &[
    defined(
        PDFAID,
        "part",
        "Open Choice of Integer",
        "ISO 19005-1, 6.7.11, Table 7 (Cor.2 — Table 8)",
    ),
    defined(
        PDFAID,
        "amd",
        "Open Choice of Text",
        "ISO 19005-1, 6.7.11, Table 7 (Cor.2 — Table 8)",
    ),
    defined(
        PDFAID,
        "conformance",
        "Closed Choice of Text",
        "ISO 19005-1, 6.7.11, Table 7 (Cor.2 — Table 8)",
    ),
    defined(
        EXTENSION,
        SCHEMAS,
        "bag Schema",
        "ISO 19005-1 Cor.1, 6.7.8, Table 2 (Cor.2 — Table 3)",
    ),
    defined(MM, "InstanceID", "URI", "ISO 19005-1 Cor.2, 6.7.2, Table 1"),
];

/// Ч.2: схемы своей части и ISO 19005-1 (6.6.2.3.1: «the XMP Specification, ISO 19005-1 or
/// this part of ISO 19005»).
const PART2: &[Defined] = &[
    defined(
        PDFAID,
        "part",
        "Open Choice of Integer",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "amd",
        "Open Choice of Text",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "corr",
        "Open Choice of Text",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "conformance",
        "Closed Choice of Text",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        EXTENSION,
        SCHEMAS,
        "Bag Schema",
        "ISO 19005-2, 6.6.2.3.3, Table 2",
    ),
    defined(
        MM,
        "InstanceID",
        "URI",
        "ISO 19005-1 Cor.2, 6.7.2, Table 1 (via ISO 19005-2, 6.6.2.3.1)",
    ),
];

/// Ч.3: то же по тексту ISO 19005-3 (своих схем, кроме этих, часть не вводит).
const PART3: &[Defined] = &[
    defined(
        PDFAID,
        "part",
        "Open Choice of Integer",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "amd",
        "Open Choice of Text",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "corr",
        "Open Choice of Text",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "conformance",
        "Closed Choice of Text",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        EXTENSION,
        SCHEMAS,
        "Bag Schema",
        "ISO 19005-3, 6.6.2.3.3, Table 2",
    ),
    defined(
        MM,
        "InstanceID",
        "URI",
        "ISO 19005-1 Cor.2, 6.7.2, Table 1 (via ISO 19005-3, 6.6.2.3.1)",
    ),
];

/// Свойства, предопределённые ISO 19005 для части `number`.
pub(crate) fn predefined(number: u8) -> &'static [Defined] {
    match number {
        1 => PART1,
        2 => PART2,
        _ => PART3,
    }
}

/// Вид типа текста XMP (`data/xmp-types-*.tsv`, столбец `kind`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Listed {
    /// Простой тип (`Text`, `Integer`, `Date`, …).
    Simple,
    /// `Lang Alt`.
    Array,
    /// Тип-структура с полями.
    Structure,
    /// Имя употреблено в тексте, но не определено (Т17): `String`, `Choice Text`, …
    Undefined,
}

/// Свойство текста XMP: пространство, локальное имя, тип дословно, источник.
#[derive(Debug)]
pub(crate) struct XmpProperty {
    pub uri: &'static str,
    pub name: &'static str,
    pub written: &'static str,
    #[allow(dead_code)] // Источник строки данных — для читателя.
    pub source: &'static str,
}

pub(crate) const fn xmp_property(
    uri: &'static str,
    name: &'static str,
    written: &'static str,
    source: &'static str,
) -> XmpProperty {
    XmpProperty {
        uri,
        name,
        written,
        source,
    }
}

/// Тип текста XMP: имя, вид, URI полей (у структуры; синонимы — по Т17), источник.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct XmpType {
    pub name: &'static str,
    pub kind: Listed,
    pub uris: &'static [&'static str],
    pub source: &'static str,
}

pub(crate) const fn xmp_type(
    name: &'static str,
    kind: Listed,
    uris: &'static [&'static str],
    source: &'static str,
) -> XmpType {
    XmpType {
        name,
        kind,
        uris,
        source,
    }
}

/// Поле типа-структуры текста XMP: тип, имя поля, тип поля дословно, источник.
#[derive(Debug)]
pub(crate) struct XmpField {
    pub owner: &'static str,
    pub name: &'static str,
    pub written: &'static str,
    #[allow(dead_code)] // Источник строки данных — для читателя.
    pub source: &'static str,
}

pub(crate) const fn xmp_field(
    owner: &'static str,
    name: &'static str,
    written: &'static str,
    source: &'static str,
) -> XmpField {
    XmpField {
        owner,
        name,
        written,
        source,
    }
}

/// Перечни одной редакции текста XMP.
#[derive(Debug)]
pub(crate) struct Edition {
    #[allow(dead_code)] // Год редакции — для читателя и отладки.
    pub year: u16,
    pub properties: &'static [XmpProperty],
    pub types: &'static [XmpType],
    pub fields: &'static [XmpField],
}

const EDITION_2004: Edition = Edition {
    year: 2004,
    properties: PROPERTIES_2004,
    types: TYPES_2004,
    fields: FIELDS_2004,
};

const EDITION_2005: Edition = Edition {
    year: 2005,
    properties: PROPERTIES_2005,
    types: TYPES_2005,
    fields: FIELDS_2005,
};

/// Редакция текста XMP части `number`: ч.1 — 2004 (ISO 19005-1, разд. 2), ч.2/3 — 2005
/// (ISO 19005-3, разд. 2; Т17).
pub(crate) fn edition(number: u8) -> &'static Edition {
    if number == 1 {
        &EDITION_2004
    } else {
        &EDITION_2005
    }
}

/// Сравнение имён без учёта регистра ASCII — порядок срезов типов.
pub(crate) fn cmp_ignore_case(left: &str, right: &str) -> Ordering {
    left.bytes()
        .map(|byte| byte.to_ascii_lowercase())
        .cmp(right.bytes().map(|byte| byte.to_ascii_lowercase()))
}

impl Edition {
    /// Свойство (URI, имя) текста.
    pub(crate) fn property(&self, uri: &str, name: &str) -> Option<&'static XmpProperty> {
        let properties = self.properties;
        properties
            .binary_search_by(|item| (item.uri, item.name).cmp(&(uri, name)))
            .ok()
            .and_then(|at| properties.get(at))
    }

    /// Тип текста по имени без учёта регистра ASCII.
    pub(crate) fn xmp_type(&self, name: &str) -> Option<&'static XmpType> {
        let types = self.types;
        types
            .binary_search_by(|item| cmp_ignore_case(item.name, name))
            .ok()
            .and_then(|at| types.get(at))
    }

    /// Поля типа-структуры `owner` (имя — как в перечне).
    pub(crate) fn fields(&self, owner: &str) -> &'static [XmpField] {
        let fields = self.fields;
        let start = fields.partition_point(|item| item.owner < owner);
        let end = fields.partition_point(|item| item.owner <= owner);
        fields.get(start..end).unwrap_or_default()
    }
}

/// Тип записи предопределённого свойства части `number`: ISO 19005 (`predefined`) или текст
/// XMP редакции части (Т17). Не предопределено — `None`.
pub(crate) fn predefined_type(number: u8, uri: &str, name: &str) -> Option<&'static str> {
    predefined(number)
        .iter()
        .find(|item| item.uri == uri && item.name == name)
        .map(|item| item.kind)
        .or_else(|| edition(number).property(uri, name).map(|item| item.written))
}

/// Структура описания расширения.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Struct {
    Schema,
    Property,
    ValueType,
    Field,
}

/// Вид значения поля.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// `Text`, `Open Choice of Text` — простое значение.
    Text,
    /// `URI` — простое значение.
    Uri,
    /// `Closed Choice of Text` поля `pdfaProperty:category`: `internal` или `external`
    /// (ISO 19005-2, табл. 4: «Property category: internal or external»).
    Category,
    /// `Seq <структура>` — `rdf:Seq` из структур.
    Seq(Struct),
}

/// Поле структуры: локальное имя, вид, тип по тексту ISO 19005-2 и номер проверки профиля
/// в 6.6.2.3.3 (ч.1 — номер на 1 больше в 6.7.8).
#[derive(Debug)]
pub(crate) struct FieldDef {
    pub name: &'static str,
    pub kind: Kind,
    pub written: &'static str,
    pub check: u8,
}

const fn field(name: &'static str, kind: Kind, written: &'static str, check: u8) -> FieldDef {
    FieldDef {
        name,
        kind,
        written,
        check,
    }
}

/// Тип-структура описания: пространство полей, обязательный префикс, поля, источник.
#[derive(Debug)]
pub(crate) struct StructDef {
    pub uri: &'static str,
    pub prefix: &'static str,
    pub fields: &'static [FieldDef],
    #[allow(dead_code)] // Источник строки данных — для читателя.
    pub source: &'static str,
}

const SCHEMA: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/schema#",
    prefix: "pdfaSchema",
    fields: &[
        field("schema", Kind::Text, "Text", 2),
        field("namespaceURI", Kind::Uri, "URI", 3),
        field("prefix", Kind::Text, "Text", 4),
        field("property", Kind::Seq(Struct::Property), "Seq Property", 5),
        field(
            "valueType",
            Kind::Seq(Struct::ValueType),
            "Seq ValueType",
            6,
        ),
    ],
    source: "ISO 19005-2, Table 3; ISO 19005-1 Cor.1, 6.7.8, Table 3 (Cor.2 — Table 4)",
};

const PROPERTY: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/property#",
    prefix: "pdfaProperty",
    fields: &[
        field("name", Kind::Text, "Text", 7),
        field("valueType", Kind::Text, "Open Choice of Text", 8),
        field("category", Kind::Category, "Closed Choice of Text", 9),
        field("description", Kind::Text, "Text", 10),
    ],
    source: "ISO 19005-2, Table 4; ISO 19005-1 Cor.1, 6.7.8, Table 4 (Cor.2 — Table 5)",
};

const VALUE_TYPE: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/type#",
    prefix: "pdfaType",
    fields: &[
        field("type", Kind::Text, "Text", 11),
        field("namespaceURI", Kind::Uri, "URI", 12),
        field("prefix", Kind::Text, "Text", 13),
        field("description", Kind::Text, "Text", 14),
        field("field", Kind::Seq(Struct::Field), "Seq Field", 15),
    ],
    source: "ISO 19005-2, Table 5; ISO 19005-1 Cor.1, 6.7.8, Table 5 (Cor.2 — Table 6)",
};

const FIELD: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/field#",
    prefix: "pdfaField",
    fields: &[
        field("name", Kind::Text, "Text", 16),
        field("valueType", Kind::Text, "Open Choice of Text", 17),
        field("description", Kind::Text, "Text", 18),
    ],
    source: "ISO 19005-2, Table 6; ISO 19005-1 Cor.1, 6.7.8, Table 6 (Cor.2 — Table 7)",
};

/// Тип-структура `which`.
pub(crate) fn structure(which: Struct) -> &'static StructDef {
    match which {
        Struct::Schema => &SCHEMA,
        Struct::Property => &PROPERTY,
        Struct::ValueType => &VALUE_TYPE,
        Struct::Field => &FIELD,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Номера проверок полей — 2…18 без пропусков и повторов (6.6.2.3.3-2…-18), у каждой
    /// строки данных есть источник.
    #[test]
    fn field_checks_cover_the_clause() {
        let mut checks: Vec<u8> = [
            Struct::Schema,
            Struct::Property,
            Struct::ValueType,
            Struct::Field,
        ]
        .iter()
        .flat_map(|which| structure(*which).fields.iter().map(|field| field.check))
        .collect();
        checks.sort_unstable();
        assert_eq!(checks, (2..=18).collect::<Vec<u8>>());
        for number in 1..=3 {
            assert!(
                predefined(number)
                    .iter()
                    .all(|item| !item.source.is_empty())
            );
        }
    }
}
