//! Отсчёты против Homebrew libopenjp2 arm64 (`jp2h.tsv`): на arm64 — З1, на
//! прочих целях CI — З2 (флаги FMA `build.rs`, бриф S1-17, Р15).

use super::boxes::reference;
use super::{decode_fixture, describe, fixture_files};

#[test]
fn planes_match_homebrew_arm64() {
    let files = fixture_files();
    let mut mismatched = Vec::new();
    for (raw, name, expected) in reference() {
        let data = &files.iter().find(|(n, _)| *n == name).unwrap().1;
        let decoded = decode_fixture(data, raw).unwrap();
        // Поля цвета сверяет boxes.rs; здесь — только компоненты и отсчёты.
        let ours: Vec<String> = describe(&name, &decoded, 0, &[])
            .split('\t')
            .skip(4)
            .map(str::to_string)
            .collect();
        let want: Vec<String> = expected.split('\t').skip(4).map(str::to_string).collect();
        if ours != want {
            mismatched.push(format!("{name} raw {raw}: {ours:?} ≠ {want:?}"));
        }
    }
    assert!(
        mismatched.is_empty(),
        "флаги FMA {:?}:\n{}",
        crate::fma_flags(),
        mismatched.join("\n")
    );
}
