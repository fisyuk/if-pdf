//! Обязательные ключи созданных объектов (бриф S1-27, A8): строка на таблицу
//! ISO 32000-1 с её номером; типы значений и необязательные ключи не проверяются.
//! Объекты — все живые объекты документа и словари внутри них (группы, маски,
//! атрибуты DeviceN, `/OCProperties`).
#![allow(dead_code)]

use std::collections::BTreeMap;

use ifpdf_cos::{Body, Dict, ObjId, Object};
use ifpdf_model::Document;

/// Таблица и её обязательные ключи.
struct Table {
    number: &'static str,
    keys: &'static [&'static str],
}

const CATALOG: Table = Table {
    number: "28",
    keys: &["Type", "Pages"],
};
const NODE: Table = Table {
    number: "29",
    keys: &["Type", "Kids", "Count"],
};
const PAGE: Table = Table {
    number: "30",
    keys: &["Type", "Parent", "Resources", "MediaBox"],
};
const FUNCTION: Table = Table {
    number: "38",
    keys: &["FunctionType", "Domain"],
};
/// Табл. 38: `Range` обязателен у типов 0 и 4.
const FUNCTION_RANGE: Table = Table {
    number: "38 (тип 0, 4)",
    keys: &["Range"],
};
const TYPE2: Table = Table {
    number: "40",
    keys: &["N"],
};
const EXTGSTATE: Table = Table {
    number: "58",
    keys: &[],
};
/// Табл. 71: `Colorants` и `Process` обязательны у NChannel (при плашках и процессных).
const NCHANNEL: Table = Table {
    number: "71",
    keys: &["Colorants", "Process"],
};
const PROCESS: Table = Table {
    number: "72",
    keys: &["ColorSpace", "Components"],
};
const FORM: Table = Table {
    number: "95",
    keys: &["Subtype", "BBox"],
};
const OCG: Table = Table {
    number: "98",
    keys: &["Type", "Name"],
};
const OC_PROPERTIES: Table = Table {
    number: "100",
    keys: &["OCGs", "D"],
};
const OC_CONFIG: Table = Table {
    number: "101",
    keys: &[],
};
/// Табл. 103: запись `/AS` конфигурации.
const USAGE_APPLICATION: Table = Table {
    number: "103",
    keys: &["Event", "Category"],
};
const CIDFONT: Table = Table {
    number: "117",
    keys: &[
        "Type",
        "Subtype",
        "BaseFont",
        "CIDSystemInfo",
        "FontDescriptor",
    ],
};
const TYPE0: Table = Table {
    number: "121",
    keys: &["Type", "Subtype", "BaseFont", "Encoding", "DescendantFonts"],
};
/// Табл. 122: `CapHeight` — для шрифтов с латиницей (у фикстур она есть).
const DESCRIPTOR: Table = Table {
    number: "122",
    keys: &[
        "Type",
        "FontName",
        "Flags",
        "FontBBox",
        "ItalicAngle",
        "Ascent",
        "Descent",
        "CapHeight",
        "StemV",
    ],
};
/// Табл. 126: программа CIDFontType2 — `FontFile2`, CIDFontType0 — `FontFile3`.
const PROGRAM_TRUETYPE: Table = Table {
    number: "126",
    keys: &["FontFile2"],
};
const PROGRAM_CFF: Table = Table {
    number: "126",
    keys: &["FontFile3"],
};
/// Табл. 127: `Length1` у TrueType, `Subtype` у `FontFile3`.
const FILE_TRUETYPE: Table = Table {
    number: "127",
    keys: &["Length1"],
};
const FILE_CFF: Table = Table {
    number: "127",
    keys: &["Subtype"],
};
const IMAGE: Table = Table {
    number: "89",
    keys: &["Subtype", "Width", "Height"],
};
/// Табл. 89: `ColorSpace` и `BitsPerComponent` — у изображений, кроме масок-трафаретов.
const IMAGE_COLOR: Table = Table {
    number: "89",
    keys: &["ColorSpace", "BitsPerComponent"],
};
/// Табл. 145: у изображения `/SMask` — `ColorSpace` (DeviceGray) и `BitsPerComponent`.
const SOFT_MASK_IMAGE: Table = Table {
    number: "145",
    keys: &["ColorSpace", "BitsPerComponent"],
};
const SOFT_MASK: Table = Table {
    number: "144",
    keys: &["S", "G"],
};
const GROUP: Table = Table {
    number: "147",
    keys: &["S"],
};
const METADATA: Table = Table {
    number: "315",
    keys: &["Type", "Subtype"],
};
const INFO: Table = Table {
    number: "317",
    keys: &[],
};

/// Итог: по таблице — сколько словарей проверено и чего не хватило.
#[derive(Debug, Default)]
pub struct Report {
    pub checked: BTreeMap<&'static str, usize>,
    pub missing: Vec<String>,
}

impl Report {
    fn check(&mut self, table: &Table, dict: &Dict, place: &str) {
        *self.checked.entry(table.number).or_default() += 1;
        for key in table.keys {
            if dict.get(key.as_bytes()).is_none() {
                self.missing
                    .push(format!("табл. {}: {place} без /{key}", table.number));
            }
        }
    }
}

fn name_is(dict: &Dict, key: &[u8], value: &[u8]) -> bool {
    dict.get(key).and_then(Object::as_name) == Some(value)
}

/// Значение по ссылке.
fn resolve(doc: &Document, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match &doc.get(*id).ok()??.body {
            Body::Object(object) => Some(object.clone()),
            Body::Stream(stream) => Some(Object::Dict(stream.dict.clone())),
        },
        other => Some(other.clone()),
    }
}

/// Все живые объекты: номера подряд до 64 пропусков.
fn live(doc: &Document) -> Vec<(ObjId, Dict, Option<Vec<Object>>)> {
    let mut out = Vec::new();
    let (mut number, mut misses) = (1, 0);
    while misses < 64 {
        let id = ObjId::new(number, 0);
        match doc.get(id).ok().flatten() {
            Some(parsed) => {
                misses = 0;
                match &parsed.body {
                    Body::Object(Object::Dict(dict)) => out.push((id, dict.clone(), None)),
                    Body::Stream(stream) => out.push((id, stream.dict.clone(), None)),
                    Body::Object(Object::Array(items)) => {
                        out.push((id, Dict::default(), Some(items.clone())))
                    }
                    Body::Object(_) => {}
                }
            }
            None => misses += 1,
        }
        number += 1;
    }
    out
}

/// Проверка документа.
pub fn check(doc: &Document) -> Report {
    let mut report = Report::default();
    let root = doc.store().root();
    let pages_root = doc.catalog().get(b"Pages").and_then(Object::as_ref_id);
    for (id, dict, array) in live(doc) {
        let place = format!("объект {}", id.num);
        if let Some(items) = array {
            // DeviceN: атрибуты и словарь процесса (табл. 71, 72).
            if items.first().and_then(Object::as_name) == Some(b"DeviceN")
                && let Some(Object::Dict(attributes)) = items.get(4).and_then(|a| resolve(doc, a))
            {
                if name_is(&attributes, b"Subtype", b"NChannel") {
                    report.check(&NCHANNEL, &attributes, &place);
                }
                if let Some(Object::Dict(process)) =
                    attributes.get(b"Process").and_then(|p| resolve(doc, p))
                {
                    report.check(&PROCESS, &process, &place);
                }
            }
            continue;
        }
        if Some(id) == root {
            report.check(&CATALOG, &dict, &place);
            if let Some(Object::Dict(properties)) =
                dict.get(b"OCProperties").and_then(|p| resolve(doc, p))
            {
                report.check(&OC_PROPERTIES, &properties, &place);
                if let Some(Object::Dict(config)) =
                    properties.get(b"D").and_then(|d| resolve(doc, d))
                {
                    report.check(&OC_CONFIG, &config, &place);
                    if let Some(Object::Array(entries)) =
                        config.get(b"AS").and_then(|a| resolve(doc, a))
                    {
                        for entry in &entries {
                            if let Some(Object::Dict(entry)) = resolve(doc, entry) {
                                report.check(&USAGE_APPLICATION, &entry, &place);
                            }
                        }
                    }
                }
            }
        }
        if name_is(&dict, b"Type", b"Pages") {
            report.check(&NODE, &dict, &place);
            if Some(id) != pages_root && dict.get(b"Parent").is_none() {
                report
                    .missing
                    .push(format!("табл. 29: {place} без /Parent"));
            }
        }
        if name_is(&dict, b"Type", b"Page") {
            report.check(&PAGE, &dict, &place);
        }
        if let Some(kind) = dict.get(b"FunctionType").and_then(Object::as_int) {
            report.check(&FUNCTION, &dict, &place);
            if kind == 0 || kind == 4 {
                report.check(&FUNCTION_RANGE, &dict, &place);
            }
            if kind == 2 {
                report.check(&TYPE2, &dict, &place);
            }
        }
        if name_is(&dict, b"Type", b"ExtGState") {
            report.check(&EXTGSTATE, &dict, &place);
            if let Some(Object::Dict(mask)) = dict.get(b"SMask").and_then(|m| resolve(doc, m)) {
                report.check(&SOFT_MASK, &mask, &place);
            }
        }
        if name_is(&dict, b"Subtype", b"Form") {
            report.check(&FORM, &dict, &place);
        }
        if (name_is(&dict, b"Subtype", b"Form") || name_is(&dict, b"Type", b"Page"))
            && let Some(Object::Dict(group)) = dict.get(b"Group").and_then(|g| resolve(doc, g))
        {
            report.check(&GROUP, &group, &place);
        }
        if name_is(&dict, b"Subtype", b"Image") {
            report.check(&IMAGE, &dict, &place);
            if dict.get(b"ImageMask") != Some(&Object::Bool(true)) {
                report.check(&IMAGE_COLOR, &dict, &place);
            }
            if let Some(Object::Dict(mask)) = dict.get(b"SMask").and_then(|m| resolve(doc, m)) {
                report.check(&SOFT_MASK_IMAGE, &mask, &place);
                if !name_is(&mask, b"ColorSpace", b"DeviceGray") {
                    report
                        .missing
                        .push(format!("табл. 145: {place}: /SMask не DeviceGray"));
                }
            }
        }
        if name_is(&dict, b"Type", b"OCG") {
            report.check(&OCG, &dict, &place);
        }
        if name_is(&dict, b"Type", b"Font") && name_is(&dict, b"Subtype", b"Type0") {
            report.check(&TYPE0, &dict, &place);
        }
        let truetype = name_is(&dict, b"Subtype", b"CIDFontType2");
        if name_is(&dict, b"Type", b"Font")
            && (truetype || name_is(&dict, b"Subtype", b"CIDFontType0"))
        {
            report.check(&CIDFONT, &dict, &place);
            if let Some(Object::Dict(descriptor)) =
                dict.get(b"FontDescriptor").and_then(|d| resolve(doc, d))
            {
                let (program, file, key) = if truetype {
                    (&PROGRAM_TRUETYPE, &FILE_TRUETYPE, &b"FontFile2"[..])
                } else {
                    (&PROGRAM_CFF, &FILE_CFF, &b"FontFile3"[..])
                };
                report.check(program, &descriptor, &place);
                if let Some(Object::Dict(stream)) =
                    descriptor.get(key).and_then(|f| resolve(doc, f))
                {
                    report.check(file, &stream, &place);
                }
            }
        }
        if name_is(&dict, b"Type", b"FontDescriptor") {
            report.check(&DESCRIPTOR, &dict, &place);
        }
        if name_is(&dict, b"Type", b"Metadata") {
            report.check(&METADATA, &dict, &place);
        }
    }
    if let Some(Object::Dict(info)) = doc
        .store()
        .trailer()
        .get(b"Info")
        .and_then(|i| resolve(doc, i))
    {
        report.check(&INFO, &info, "/Info");
    }
    report
}
