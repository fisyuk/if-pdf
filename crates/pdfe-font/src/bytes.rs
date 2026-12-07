//! Чтение байтов программы без индексации: выход за конец — `None`.

/// Байт по индексу.
pub(crate) fn byte(data: &[u8], at: usize) -> Option<u8> {
    data.get(at).copied()
}

/// Срез `[start, end)`.
pub(crate) fn slice(data: &[u8], start: usize, end: usize) -> Option<&[u8]> {
    data.get(start..end)
}

/// Целое без знака из `size` байт (big-endian), `size` ≤ 8.
pub(crate) fn be(data: &[u8], at: usize, size: usize) -> Option<usize> {
    let bytes = slice(data, at, at.checked_add(size)?)?;
    Some(
        bytes
            .iter()
            .fold(0usize, |acc, &b| (acc << 8) | usize::from(b)),
    )
}

/// Целое без знака из 4 байт (little-endian), длины сегментов PFB.
pub(crate) fn le32(data: &[u8], at: usize) -> Option<usize> {
    let bytes = slice(data, at, at.checked_add(4)?)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0usize, |acc, &b| (acc << 8) | usize::from(b)),
    )
}

/// Первое вхождение `needle` в `data[from..]`.
pub(crate) fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from);
    }
    data.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// Последнее вхождение `needle` в `data`.
pub(crate) fn rfind(data: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > data.len() {
        return None;
    }
    data.windows(needle.len()).rposition(|w| w == needle)
}
