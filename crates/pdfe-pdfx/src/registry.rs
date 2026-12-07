//! Снимок реестра ICC характеризованных условий печати (Т5): имена столбца Reference name
//! https://registry.color.org/cmyk-registry/ на дату снимка; сравнение — точное.
const SNAPSHOT: &str = include_str!("../data/icc-registry.txt");

/// The names of the snapshot entries in the order of the file (by bytes).
pub fn registry_names() -> impl Iterator<Item = &'static str> {
    SNAPSHOT
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
}

/// The date of the snapshot from the header (`# Snapshot: YYYY-MM-DD …`); with no header, an empty
/// string.
pub fn registry_date() -> &'static str {
    SNAPSHOT
        .lines()
        .find_map(|line| line.strip_prefix("# Snapshot: "))
        .and_then(|rest| rest.get(..10))
        .unwrap_or("")
}

/// Идентификатор — имя записи снимка (точно).
pub(crate) fn listed(identifier: &str) -> bool {
    registry_names().any(|name| name == identifier)
}
