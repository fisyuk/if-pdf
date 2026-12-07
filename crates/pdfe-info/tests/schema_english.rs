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
    english::<pdfe_info::Data>("Data");
    english::<pdfe_info::ValueKind>("ValueKind");
    english::<pdfe_info::MetadataData>("MetadataData");
    english::<pdfe_info::FileData>("FileData");
    english::<pdfe_info::IntentData>("IntentData");
    english::<pdfe_info::ProfileData>("ProfileData");
    english::<pdfe_info::State>("State");
    english::<pdfe_info::LayerData>("LayerData");
    english::<pdfe_info::BoxName>("BoxName");
    english::<pdfe_info::Boxes>("Boxes");
    english::<pdfe_info::DeclaredBoxes>("DeclaredBoxes");
    english::<pdfe_info::AnnotationCount>("AnnotationCount");
    english::<pdfe_info::PageError>("PageError");
    english::<pdfe_info::PageData>("PageData");
    english::<pdfe_info::InkKind>("InkKind");
    english::<pdfe_info::InkData>("InkData");
    english::<pdfe_info::DefSource>("DefSource");
    english::<pdfe_info::InkDefData>("InkDefData");
    english::<pdfe_info::Context>("Context");
    english::<pdfe_info::ColorSpaceData>("ColorSpaceData");
    english::<pdfe_info::FontData>("FontData");
    english::<pdfe_info::Role>("Role");
    english::<pdfe_info::SpaceData>("SpaceData");
    english::<pdfe_info::ImageData>("ImageData");
}
