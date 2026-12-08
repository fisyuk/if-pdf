//! Reading program bytes without indexing: going past the end — `None`.

/// A byte by index.
pub(crate) fn byte(data: &[u8], at: usize) -> Option<u8> {
    data.get(at).copied()
}

/// The slice `[start, end)`.
pub(crate) fn slice(data: &[u8], start: usize, end: usize) -> Option<&[u8]> {
    data.get(start..end)
}

/// An unsigned integer of `size` bytes (big-endian), `size` ≤ 8.
pub(crate) fn be(data: &[u8], at: usize, size: usize) -> Option<usize> {
    let bytes = slice(data, at, at.checked_add(size)?)?;
    Some(
        bytes
            .iter()
            .fold(0usize, |acc, &b| (acc << 8) | usize::from(b)),
    )
}

/// An unsigned integer of 4 bytes (little-endian), the PFB segment lengths.
pub(crate) fn le32(data: &[u8], at: usize) -> Option<usize> {
    let bytes = slice(data, at, at.checked_add(4)?)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0usize, |acc, &b| (acc << 8) | usize::from(b)),
    )
}

/// The first occurrence of `needle` in `data[from..]`.
pub(crate) fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from);
    }
    data.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// The last occurrence of `needle` in `data`.
pub(crate) fn rfind(data: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > data.len() {
        return None;
    }
    data.windows(needle.len()).rposition(|w| w == needle)
}
