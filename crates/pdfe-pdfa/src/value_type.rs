//! Запись типа значения XMP (бриф S1-60 П2б-2, п. 3; Т17, Т39): одна функция разбора для
//! типов из текста XMP, `pdfaProperty:valueType` и `pdfaField:valueType`.
//!
//! Грамматика (толкование автора брифа П2б-2): слова без учёта регистра ASCII, между словами
//! ровно один пробел; рекурсивно:
//! - имя типа текста редакции (`data/xmp-types-*.tsv`, в том числе из нескольких слов:
//!   `Lang Alt`, `OECF/SFR`);
//! - `pdfaType:type` той же схемы (свой тип; имя — как записано);
//! - `alt|bag|seq <запись>`; голые `Alt`, `Bag`, `Seq` — массив без типа элементов (TN 0009,
//!   4.5);
//! - `[open|closed] Choice of <запись>` — как `<запись>`; `Choice`, `open Choice`,
//!   `closed Choice` — как `Text`.
//!
//! Имена вида `undefined` (Т17) — только в записи текста XMP: `String`, `Choice Text`,
//! `Closed Choice Text` — `Text`; `Seq of points (Integer, Integer)` — `seq` простых значений
//! (запись точки не проверяется). В описании расширения такое имя не определено (-8, -17).
use crate::predefined::{Edition, Listed, XmpType};

/// Вид массива.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Array {
    Alt,
    Bag,
    Seq,
}

/// Разобранная запись типа.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Type {
    /// Простой тип текста — имя из перечня (`Text`, `Integer`, `Date`, …).
    Simple(&'static str),
    /// `Lang Alt`.
    LangAlt,
    /// Массив вида с типом элементов или без него.
    Array(Array, Option<Box<Type>>),
    /// Тип-структура текста редакции.
    Structure(&'static XmpType),
    /// Свой тип: `pdfaType:type` той же схемы.
    Custom(String),
    /// Запись не разобрана или тип не определён.
    Unknown,
}

/// Откуда запись: текст XMP (имена вида `undefined` годятся) или описание расширения.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Origin {
    Text,
    Description,
}

/// Тип имени вида `undefined` в записи текста XMP (Т17); новое имя — «неизвестно» (тест
/// модуля это ловит).
fn undefined(name: &str) -> Type {
    match name {
        "String" | "Choice Text" | "Closed Choice Text" => Type::Simple("Text"),
        "Seq of points (Integer, Integer)" => {
            Type::Array(Array::Seq, Some(Box::new(Type::Simple("Text"))))
        }
        _ => Type::Unknown,
    }
}

/// Разбор записи `written` типа редакции `edition`; `custom` — есть ли свой тип с таким
/// именем у той же схемы.
pub(crate) fn parse(
    written: &str,
    edition: &Edition,
    origin: Origin,
    custom: &dyn Fn(&str) -> bool,
) -> Type {
    let words: Vec<&str> = written.split(' ').collect();
    if words.iter().any(|word| word.is_empty()) {
        return Type::Unknown;
    }
    words_of(&words, edition, origin, custom)
}

fn words_of(
    words: &[&str],
    edition: &Edition,
    origin: Origin,
    custom: &dyn Fn(&str) -> bool,
) -> Type {
    let whole = words.join(" ");
    if let Some(listed) = edition.xmp_type(&whole) {
        return match (listed.kind, origin) {
            (Listed::Simple, _) => Type::Simple(listed.name),
            (Listed::Array, _) => Type::LangAlt,
            (Listed::Structure, _) => Type::Structure(listed),
            (Listed::Undefined, Origin::Text) => undefined(listed.name),
            (Listed::Undefined, Origin::Description) => Type::Unknown,
        };
    }
    if custom(&whole) {
        return Type::Custom(whole);
    }
    let Some((first, rest)) = words.split_first() else {
        return Type::Unknown;
    };
    let array = if first.eq_ignore_ascii_case("alt") {
        Some(Array::Alt)
    } else if first.eq_ignore_ascii_case("bag") {
        Some(Array::Bag)
    } else if first.eq_ignore_ascii_case("seq") {
        Some(Array::Seq)
    } else {
        None
    };
    if let Some(array) = array {
        if rest.is_empty() {
            return Type::Array(array, None);
        }
        return match words_of(rest, edition, origin, custom) {
            Type::Unknown => Type::Unknown,
            item => Type::Array(array, Some(Box::new(item))),
        };
    }
    let choice = if first.eq_ignore_ascii_case("open") || first.eq_ignore_ascii_case("closed") {
        match rest.split_first() {
            Some((word, tail)) if word.eq_ignore_ascii_case("choice") => Some(tail),
            _ => None,
        }
    } else if first.eq_ignore_ascii_case("choice") {
        Some(rest)
    } else {
        None
    };
    match choice {
        Some([]) => Type::Simple("Text"),
        Some([of, tail @ ..]) if of.eq_ignore_ascii_case("of") && !tail.is_empty() => {
            words_of(tail, edition, origin, custom)
        }
        _ => Type::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::*;
    use crate::predefined::{cmp_ignore_case, edition};

    /// Строки TSV редакции `year` (без заголовка), столбцы по имени заголовка.
    fn tsv(name: &str) -> Vec<std::collections::BTreeMap<String, String>> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/tasks/S1-60/data")
            .join(name);
        let text = std::fs::read_to_string(&path).expect("TSV перечня");
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().expect("заголовок").split('\t').collect();
        lines
            .map(|line| {
                head.iter()
                    .zip(line.split('\t').chain(std::iter::repeat("")))
                    .map(|(key, value)| ((*key).to_owned(), value.to_owned()))
                    .collect()
            })
            .collect()
    }

    fn number(year: u16) -> u8 {
        if year == 2004 { 1 } else { 2 }
    }

    /// `xmp_lists.rs` совпадает с TSV построчно: свойства (URI, имя, тип), типы (имя, вид,
    /// URI полей без синонимов), поля (тип, имя, тип поля); числа строк равны.
    #[test]
    fn lists_match_tsv() {
        if closed_absent("docs/tasks/S1-60/data") {
            return;
        }
        for year in [2004u16, 2005] {
            let ed = edition(number(year));
            assert_eq!(ed.year, year);
            let props = tsv(&format!("xmp-predefined-{year}.tsv"));
            assert_eq!(props.len(), ed.properties.len(), "свойства {year}");
            for row in &props {
                let item = ed
                    .property(&row["namespace_uri"], &row["property"])
                    .unwrap_or_else(|| panic!("{year}: нет {row:?}"));
                assert_eq!(item.written, row["value_type"], "{year}: {row:?}");
                assert_eq!(item.source, format!("XMP {year}, p. {}", row["page"]));
            }
            let types = tsv(&format!("xmp-types-{year}.tsv"));
            let (fields, kinds): (Vec<_>, Vec<_>) =
                types.iter().partition(|row| !row["field"].is_empty());
            assert_eq!(kinds.len(), ed.types.len(), "типы {year}");
            assert_eq!(fields.len(), ed.fields.len(), "поля {year}");
            for row in kinds {
                let item = ed.xmp_type(&row["type"]).expect("тип");
                assert_eq!(item.name, row["type"]);
                let kind = match row["kind"].as_str() {
                    "simple" => Listed::Simple,
                    "array" => Listed::Array,
                    "structure" => Listed::Structure,
                    _ => Listed::Undefined,
                };
                assert_eq!(item.kind, kind, "{year}: {row:?}");
                let uri = row["namespace_uri"].as_str();
                assert_eq!(item.uris.first().copied().unwrap_or(""), uri);
            }
            for row in fields {
                let found = ed.fields(&row["type"]);
                let item = found
                    .iter()
                    .find(|item| item.name == row["field"])
                    .unwrap_or_else(|| panic!("{year}: нет поля {row:?}"));
                assert_eq!(item.written, row["field_type"], "{year}: {row:?}");
            }
        }
    }

    /// Срезы строго возрастают по ключу поиска.
    #[test]
    fn lists_are_sorted() {
        for number in [1, 2] {
            let ed = edition(number);
            assert!(
                ed.properties
                    .windows(2)
                    .all(|pair| (pair[0].uri, pair[0].name) < (pair[1].uri, pair[1].name))
            );
            assert!(ed.types.windows(2).all(|pair| {
                cmp_ignore_case(pair[0].name, pair[1].name) == std::cmp::Ordering::Less
            }));
            assert!(
                ed.fields
                    .windows(2)
                    .all(|pair| (pair[0].owner, pair[0].name) < (pair[1].owner, pair[1].name))
            );
        }
    }

    /// Каждое написание `value_type` и `field_type` обоих TSV разбирается как запись текста
    /// без «неизвестно».
    #[test]
    fn every_listed_spelling_parses() {
        if closed_absent("docs/tasks/S1-60/data") {
            return;
        }
        let none = |_: &str| false;
        for year in [2004u16, 2005] {
            let ed = edition(number(year));
            let mut spellings = BTreeSet::new();
            for row in tsv(&format!("xmp-predefined-{year}.tsv")) {
                spellings.insert(row["value_type"].clone());
            }
            for row in tsv(&format!("xmp-types-{year}.tsv")) {
                if !row["field_type"].is_empty() {
                    spellings.insert(row["field_type"].clone());
                }
            }
            for written in spellings {
                let parsed = parse(&written, ed, Origin::Text, &none);
                assert_ne!(parsed, Type::Unknown, "{year}: «{written}»");
            }
        }
    }

    /// Рекурсия, регистр, пробелы, голые массивы, имена `undefined` и свой тип (Т39).
    #[test]
    fn grammar() {
        let none = |_: &str| false;
        let ed = edition(2);
        let text = Type::Simple("Text");
        let seq_int = Type::Array(Array::Seq, Some(Box::new(Type::Simple("Integer"))));
        let d = Origin::Description;
        assert_eq!(parse("Closed Choice of seq Integer", ed, d, &none), seq_int);
        assert_eq!(
            parse("bag open Choice", ed, d, &none),
            Type::Array(Array::Bag, Some(Box::new(text.clone())))
        );
        for same in ["bag Text", "Bag Text", "BAG text"] {
            assert_eq!(
                parse(same, ed, d, &none),
                Type::Array(Array::Bag, Some(Box::new(text.clone())))
            );
        }
        assert_eq!(parse("bag  Text", ed, d, &none), Type::Unknown);
        assert_eq!(parse(" Text", ed, d, &none), Type::Unknown);
        assert_eq!(parse("closed choice of text", ed, d, &none), text);
        assert_eq!(parse("Seq", ed, d, &none), Type::Array(Array::Seq, None));
        assert_eq!(parse("Choice of", ed, d, &none), Type::Unknown);
        assert_eq!(parse("String", ed, Origin::Text, &none), text);
        assert_eq!(parse("String", ed, d, &none), Type::Unknown);
        assert_eq!(parse("Lang Alt", ed, d, &none), Type::LangAlt);
        assert!(matches!(
            parse("Bag Font", ed, d, &none),
            Type::Array(Array::Bag, Some(inner)) if matches!(*inner, Type::Structure(t) if t.name == "Font")
        ));
        let mine = |name: &str| name == "Mine";
        assert_eq!(
            parse("seq Mine", ed, d, &mine),
            Type::Array(Array::Seq, Some(Box::new(Type::Custom("Mine".to_owned()))))
        );
        assert_eq!(parse("mine", ed, d, &mine), Type::Unknown);
        // Редакция: `Colorant` есть только в 2005, `Thumbnail` — в обеих.
        assert_eq!(parse("Colorant", edition(1), d, &none), Type::Unknown);
        assert!(matches!(
            parse("Colorant", ed, d, &none),
            Type::Structure(_)
        ));
        assert!(matches!(
            parse("Thumbnail", edition(1), d, &none),
            Type::Structure(_)
        ));
    }

    /// Whether the closed directory `path` starts with (`docs/tasks/` or `docs/research/`) is
    /// absent, as in the public tree; if so, prints the skip line.
    fn closed_absent(path: &str) -> bool {
        let dir: String = path.split_inclusive('/').take(2).collect();
        let absent = !std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(dir)
            .is_dir();
        if absent {
            eprintln!("skipped: {path} is not in this tree");
        }
        absent
    }
}
