//! A row of the rule table: the mechanism rule, the conversion class, the landing, the row of
//! `requirements.md` (brief S1-60, P1). The rows themselves are [`crate::RULES`] (`table.rs`).
use ifpdf_conform::Rule;

/// The `PdfaTarget` field that fixes the violation (class `P:<field>`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Field {
    OutputIntent,
    DeviceDefaults,
    Flatten,
    Colors,
    Fonts,
}

/// The conversion class (the 'Conversion' column of `requirements.md`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Class {
    /// `V·z` — fixed by `write` itself (header, `/ID`, `%%EOF`, xref layout).
    Writer,
    /// `V` — always fixed; the kind and the meaning do not change.
    Fix,
    /// `U` — removed with `Remove`.
    Remove,
    /// `P:<field>` — fixed only by the given field.
    Field(Field),
    /// `N` — not fixed.
    Cannot,
    /// Identification rules: closed by the claim of `write` (Principle (e)).
    Claim,
}

/// A row of the table of rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub rule: Rule,
    pub class: Class,
    /// The task part that checks the rule (`P1`, `P3a`, …; for stubs, a queue line).
    pub landing: &'static str,
    /// The row number of the table in `requirements.md`; 0 is a level stub.
    pub row: u8,
    /// An own rule with no pair in the veraPDF profile.
    pub own: bool,
}

/// The table row by rule id.
pub fn entry(id: &str) -> Option<&'static Entry> {
    crate::RULES.iter().find(|entry| entry.rule.id == id)
}
