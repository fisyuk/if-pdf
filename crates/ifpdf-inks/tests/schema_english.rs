//! The JSON schema of every public type with `JsonSchema` has no Cyrillic text (S1-79 P8,
//! design §9): the descriptions of the schema are the doc comments of the types and fields.

use schemars::JsonSchema;

/// Whether `text` has a character of the Cyrillic block U+0400–U+04FF.
fn cyrillic(text: &str) -> Option<usize> {
    text.char_indices()
        .find(|(_, c)| ('\u{400}'..='\u{4FF}').contains(c))
        .map(|(at, _)| at)
}

/// The schema of `T` as text; the assert message names the type and shows the place.
fn english<T: JsonSchema>(name: &str) {
    let text = schemars::schema_for!(T).as_value().to_string();
    if let Some(at) = cyrillic(&text) {
        let from = text[..at]
            .char_indices()
            .rev()
            .nth(40)
            .map_or(0, |(i, _)| i);
        let to = text[at..]
            .char_indices()
            .nth(40)
            .map_or(text.len(), |(i, _)| at + i);
        panic!(
            "the schema of `{name}` has Cyrillic text: …{}…",
            &text[from..to]
        );
    }
}

#[test]
fn schemas_are_english() {
    english::<ifpdf_inks::Ticket>("Ticket");
    english::<ifpdf_inks::Convert>("Convert");
    english::<ifpdf_inks::OverprintZero>("OverprintZero");
    english::<ifpdf_inks::parts::SideCount>("parts::SideCount");
    english::<ifpdf_inks::parts::RuleReport>("parts::RuleReport");
    english::<ifpdf_inks::parts::Report>("parts::Report");
    english::<ifpdf_inks::parts::ColorTest>("parts::ColorTest");
    english::<ifpdf_inks::parts::Layers>("parts::Layers");
    english::<ifpdf_inks::parts::Select>("parts::Select");
    english::<ifpdf_inks::parts::Change>("parts::Change");
    english::<ifpdf_inks::parts::NewColor>("parts::NewColor");
    english::<ifpdf_inks::parts::Definition>("parts::Definition");
    english::<ifpdf_inks::parts::Tint>("parts::Tint");
    english::<ifpdf_inks::parts::Rule>("parts::Rule");
}
