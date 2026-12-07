//! Части ISO 19005 (бриф S1-60, Т1): уровень B частей 1–3 проверяется; уровни A и U тех же
//! частей — правила B и заглушка уровня; части 4 узнаются, правил у них нет.
use ifpdf_conform::Part;

const fn part(name: &'static str, standard: &'static str, supported: bool) -> Part {
    Part {
        set: "pdfa",
        name,
        standard,
        supported,
    }
}

const ISO1: &str = "ISO 19005-1:2005";
const ISO2: &str = "ISO 19005-2:2011";
const ISO3: &str = "ISO 19005-3:2012";
const ISO4: &str = "ISO 19005-4:2020";

pub static A1B: Part = part("PDF/A-1b", ISO1, true);
pub static A1A: Part = part("PDF/A-1a", ISO1, true);
pub static A2B: Part = part("PDF/A-2b", ISO2, true);
pub static A2A: Part = part("PDF/A-2a", ISO2, true);
pub static A2U: Part = part("PDF/A-2u", ISO2, true);
pub static A3B: Part = part("PDF/A-3b", ISO3, true);
pub static A3A: Part = part("PDF/A-3a", ISO3, true);
pub static A3U: Part = part("PDF/A-3u", ISO3, true);
pub static A4: Part = part("PDF/A-4", ISO4, false);
pub static A4E: Part = part("PDF/A-4e", ISO4, false);
pub static A4F: Part = part("PDF/A-4f", ISO4, false);

/// Все части набора; порядок — номер части, затем уровень.
pub(crate) static PARTS: [&Part; 11] = [
    &A1B, &A1A, &A2B, &A2A, &A2U, &A3B, &A3A, &A3U, &A4, &A4E, &A4F,
];

/// Часть по значениям `pdfaid:part` и `pdfaid:conformance` (регистр уровня не важен:
/// неверный регистр — нарушение правил идентификации, а не отсутствие заявки).
pub(crate) fn by_claim(number: &str, conformance: Option<&str>) -> Option<&'static Part> {
    let level = conformance.map(str::to_ascii_uppercase);
    let part = match (number.trim(), level.as_deref()) {
        ("1", Some("B")) => &A1B,
        ("1", Some("A")) => &A1A,
        ("2", Some("B")) => &A2B,
        ("2", Some("A")) => &A2A,
        ("2", Some("U")) => &A2U,
        ("3", Some("B")) => &A3B,
        ("3", Some("A")) => &A3A,
        ("3", Some("U")) => &A3U,
        ("4", None) => &A4,
        ("4", Some("E")) => &A4E,
        ("4", Some("F")) => &A4F,
        _ => return None,
    };
    Some(part)
}

/// Номер части 1–3 (префикс id правил `pdfa<n>:`); части 4 — `None`.
pub(crate) fn number(part: &Part) -> Option<u8> {
    match part.standard {
        ISO1 => Some(1),
        ISO2 => Some(2),
        ISO3 => Some(3),
        _ => None,
    }
}

/// Conformance level of a part (ISO 19005-2, 5.2-5.4): level A meets every requirement,
/// level U all but 6.7, level B the rest (S1-86, D2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Conformance {
    A,
    B,
    U,
}

/// The identification rule of a part of level `target` accepts a claim of level `claim` of
/// the same part (S1-86, D2, as `checks/xmp.rs`): level A only A; level U U or A (an A file
/// meets U); level B any level.
pub(crate) fn accepts(target: Conformance, claim: Conformance) -> bool {
    match target {
        Conformance::A => claim == Conformance::A,
        Conformance::U => claim != Conformance::B,
        Conformance::B => true,
    }
}

/// Level of `part` by the letter that ends its name (`PDF/A-2u`); part 4 and others — `B`.
pub(crate) fn conformance(part: &Part) -> Conformance {
    match part.name.as_bytes().last() {
        Some(b'a') => Conformance::A,
        Some(b'u') => Conformance::U,
        _ => Conformance::B,
    }
}
