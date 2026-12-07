//! Настройки сборки против Homebrew (бриф S1-18, Р2, A2): разница
//! сгенерированного `ftoption.h` с `ftoption.h` кега — ровно перечисленные
//! опции; `ftmodule.h` — подпоследовательность списка Homebrew; в своём
//! `ftoption.h` не определены `ENVIRONMENT_PROPERTIES` и `USE_HARFBUZZ`.

use std::fs;

use crate::vendor_check::homebrew_ready;

const OPTIONS: &str = include_str!(concat!(env!("OUT_DIR"), "/cfg/pdfe_ftoption.h"));
const MODULES: &str = include_str!(concat!(env!("OUT_DIR"), "/cfg/pdfe_ftmodule.h"));

/// Опции, которыми свой `ftoption.h` отличается от Homebrew (бриф, Р2).
const DIFFERENT: [&str; 8] = [
    "FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES",
    "FT_CONFIG_OPTION_USE_LZW",
    "FT_CONFIG_OPTION_USE_ZLIB",
    "FT_CONFIG_OPTION_SYSTEM_ZLIB",
    "FT_CONFIG_OPTION_USE_BZIP2",
    "FT_CONFIG_OPTION_USE_PNG",
    "FT_CONFIG_OPTION_USE_BROTLI",
    "FT_CONFIG_OPTION_HVF",
];

const KEG: &str = "/opt/homebrew/opt/freetype/include/freetype2/freetype/config";

/// Опции, определённые строкой `#define X` (без комментария).
fn defined(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix("#define")?;
            Some(rest.split_whitespace().next()?.to_string())
        })
        .collect()
}

#[test]
fn generated_options_have_no_environment_or_harfbuzz() {
    let names = defined(OPTIONS);
    for name in [
        "FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES",
        "FT_CONFIG_OPTION_USE_HARFBUZZ",
        "FT_CONFIG_OPTION_USE_HARFBUZZ_DYNAMIC",
        "FT_CONFIG_OPTION_USE_ZLIB",
        "FT_CONFIG_OPTION_USE_LZW",
    ] {
        assert!(!names.iter().any(|n| n == name), "{name} определена");
    }
    for name in [
        "TT_CONFIG_OPTION_BYTECODE_INTERPRETER",
        "TT_CONFIG_OPTION_SUBPIXEL_HINTING",
        "FT_CONFIG_OPTION_INCREMENTAL",
        "FT_CONFIG_OPTION_INLINE_MULFIX",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} не определена");
    }
    assert!(OPTIONS.contains("#define TT_CONFIG_OPTION_MAX_RUNNABLE_OPCODES  1000000L"));
}

#[test]
fn options_differ_from_homebrew_only_as_listed() {
    if !homebrew_ready("options_differ_from_homebrew_only_as_listed") {
        return;
    }
    let path = format!("{KEG}/ftoption.h");
    let keg = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let ours: Vec<&str> = OPTIONS.lines().collect();
    let theirs: Vec<&str> = keg.lines().collect();
    assert_eq!(ours.len(), theirs.len(), "число строк ftoption.h");
    let mut changed = Vec::new();
    for (a, b) in ours.iter().zip(&theirs) {
        if a != b {
            let name = DIFFERENT
                .iter()
                .find(|n| a.contains(&format!("{n} ")) || a.ends_with(*n))
                .unwrap_or_else(|| panic!("лишняя разница: `{a}` против `{b}`"));
            assert!(b.contains(name), "`{a}` против `{b}`");
            changed.push(*name);
        }
    }
    changed.sort_unstable();
    let mut want = DIFFERENT.to_vec();
    want.sort_unstable();
    assert_eq!(changed, want);
}

#[test]
fn modules_are_subsequence_of_homebrew() {
    if !homebrew_ready("modules_are_subsequence_of_homebrew") {
        return;
    }
    let path = format!("{KEG}/ftmodule.h");
    let keg = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let take = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.starts_with("FT_USE_MODULE"))
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    };
    let ours = take(MODULES);
    let theirs = take(&keg);
    assert_eq!(ours.len(), 11);
    let mut rest = theirs.iter();
    for module in &ours {
        assert!(
            rest.any(|m| m == module),
            "{module} нет в ftmodule.h Homebrew или порядок другой"
        );
    }
}

/// Зеркала структур стороны Homebrew совпадают со вложенными заголовками.
#[cfg(target_os = "macos")]
#[test]
fn homebrew_mirrors_match_vendored_headers() {
    assert_eq!(crate::ffi::homebrew::mirror_layout(), crate::ffi::layout());
}

#[test]
fn long_width() {
    let want = if cfg!(windows) { 32 } else { 64 };
    assert_eq!(crate::long_bits(), want);
}
