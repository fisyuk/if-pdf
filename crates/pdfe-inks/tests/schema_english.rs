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
    english::<pdfe_inks::Ticket>("Ticket");
    english::<pdfe_inks::Convert>("Convert");
    english::<pdfe_inks::OverprintZero>("OverprintZero");
    english::<pdfe_inks::parts::SideCount>("parts::SideCount");
    english::<pdfe_inks::parts::RuleReport>("parts::RuleReport");
    english::<pdfe_inks::parts::Report>("parts::Report");
    english::<pdfe_inks::parts::ColorTest>("parts::ColorTest");
    english::<pdfe_inks::parts::Layers>("parts::Layers");
    english::<pdfe_inks::parts::Select>("parts::Select");
    english::<pdfe_inks::parts::Change>("parts::Change");
    english::<pdfe_inks::parts::NewColor>("parts::NewColor");
    english::<pdfe_inks::parts::Definition>("parts::Definition");
    english::<pdfe_inks::parts::Tint>("parts::Tint");
    english::<pdfe_inks::parts::Rule>("parts::Rule");
}
