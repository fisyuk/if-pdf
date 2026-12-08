//! The ink name patterns (brief S1-43, R4): the ticket string is split by `*`, the pieces are the
//! name bytes by `ifpdf_info::name_bytes` (`#2a` is a literal `*`). The search is linear: the first
//! piece is a prefix, the last is a suffix, the middle ones are the first occurrence from left to
//! right (KMP, no backtracking).

/// The pattern of an ink name: the pieces between `*`; without `*`, the exact name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    /// The pieces as in the ticket (the name bytes).
    pieces: Vec<Vec<u8>>,
    /// The pieces for the comparison: folded when `case_sensitive: false`.
    folded: Vec<Vec<u8>>,
    case_sensitive: bool,
}

/// The ticket string as pieces split by `*` with the `name_bytes` conversion; a format error is
/// given as text.
pub fn split(text: &str) -> Result<Vec<Vec<u8>>, String> {
    text.split('*').map(ifpdf_info::name_bytes).collect()
}

/// Case folding (R4): UTF-8 — `char::to_lowercase` by characters; otherwise — ASCII only. Together
/// with the folded bytes — the start of the source character of each folded byte and the length of
/// the source at the end.
fn fold(bytes: &[u8]) -> (Vec<u8>, Vec<usize>) {
    let mut out = Vec::with_capacity(bytes.len());
    let mut origin = Vec::with_capacity(bytes.len() + 1);
    match std::str::from_utf8(bytes) {
        Ok(text) => {
            for (at, ch) in text.char_indices() {
                let mut buffer = [0u8; 4];
                for lower in ch.to_lowercase() {
                    for &byte in lower.encode_utf8(&mut buffer).as_bytes() {
                        out.push(byte);
                        origin.push(at);
                    }
                }
            }
        }
        Err(_) => {
            for (at, byte) in bytes.iter().enumerate() {
                out.push(byte.to_ascii_lowercase());
                origin.push(at);
            }
        }
    }
    origin.push(bytes.len());
    (out, origin)
}

impl Pattern {
    /// The pattern of the pieces `pieces` with the case rule `case_sensitive`.
    pub fn new(pieces: Vec<Vec<u8>>, case_sensitive: bool) -> Pattern {
        let folded = match case_sensitive {
            true => pieces.clone(),
            false => pieces.iter().map(|piece| fold(piece).0).collect(),
        };
        Pattern {
            pieces,
            folded,
            case_sensitive,
        }
    }

    /// A pattern without `*`: the exact name (the ticket bytes).
    pub fn literal(&self) -> Option<&[u8]> {
        match self.pieces.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    /// The length of the pattern in bytes without `*`, for the name length limit (`MAX_NAME`); the
    /// emptiness of the pattern is not needed separately.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.pieces.iter().map(Vec::len).sum()
    }

    /// Whether the name `name` matches the pattern without `*` by the case rule.
    pub fn equals(&self, name: &[u8]) -> bool {
        self.literal().is_some() && self.captures(name).is_some()
    }

    /// The captures of `*` in order (bytes of the original name) or `None` if it did not match.
    pub fn captures(&self, name: &[u8]) -> Option<Vec<Vec<u8>>> {
        let (subject, origin) = match self.case_sensitive {
            true => (name.to_vec(), (0..=name.len()).collect::<Vec<_>>()),
            false => fold(name),
        };
        let spans = self.spans(&subject)?;
        // A position in the folded text → in the source: the start of the character; the middle of
        // the fold of a character — its end (the next character).
        let back = |at: usize| -> usize {
            let start = origin.get(at).copied().unwrap_or(name.len());
            if at == 0 || origin.get(at.wrapping_sub(1)) != Some(&start) {
                start
            } else {
                origin
                    .iter()
                    .skip(at)
                    .copied()
                    .find(|&next| next != start)
                    .unwrap_or(name.len())
            }
        };
        Some(
            spans
                .into_iter()
                .map(|(from, to)| {
                    let (from, to) = (back(from), back(to));
                    name.get(from..to.max(from)).unwrap_or_default().to_vec()
                })
                .collect(),
        )
    }

    /// The places of the captures in `subject` (folded if needed): the start and the end of each
    /// `*`; without `*`, an empty list if equal.
    fn spans(&self, subject: &[u8]) -> Option<Vec<(usize, usize)>> {
        let pieces = &self.folded;
        let (first, rest) = pieces.split_first()?;
        if rest.is_empty() {
            return (subject == first.as_slice()).then(Vec::new);
        }
        let (last, middle) = rest.split_last()?;
        if subject.len() < first.len() + last.len()
            || !subject.starts_with(first)
            || !subject.ends_with(last)
        {
            return None;
        }
        let end = subject.len() - last.len();
        let mut at = first.len();
        let mut spans = Vec::with_capacity(pieces.len() - 1);
        for piece in middle {
            let window = subject.get(at..end)?;
            let found = find(window, piece)?;
            spans.push((at, at + found));
            at += found + piece.len();
        }
        spans.push((at, end));
        Some(spans)
    }
}

/// The first occurrence of `needle` in `haystack` (KMP, linear).
pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let mut fail = vec![0usize; needle.len()];
    let mut k = 0;
    for i in 1..needle.len() {
        while k > 0 && needle.get(i) != needle.get(k) {
            k = fail.get(k - 1).copied().unwrap_or(0);
        }
        if needle.get(i) == needle.get(k) {
            k += 1;
        }
        if let Some(slot) = fail.get_mut(i) {
            *slot = k;
        }
    }
    let mut k = 0;
    for (i, byte) in haystack.iter().enumerate() {
        while k > 0 && needle.get(k) != Some(byte) {
            k = fail.get(k - 1).copied().unwrap_or(0);
        }
        if needle.get(k) == Some(byte) {
            k += 1;
        }
        if k == needle.len() {
            return Some(i + 1 - k);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(text: &str, case: bool) -> Pattern {
        Pattern::new(split(text).expect("pattern"), case)
    }

    #[test]
    fn find_is_first_occurrence() {
        assert_eq!(find(b"abcabd", b"abd"), Some(3));
        assert_eq!(find(b"aaaab", b"aab"), Some(2));
        assert_eq!(find(b"abc", b"x"), None);
        assert_eq!(find(b"abc", b""), Some(0));
    }

    #[test]
    fn captures_follow_brief() {
        let p = pattern("A*B*C", true);
        assert_eq!(
            p.captures(b"A1B2B3C"),
            Some(vec![b"1".to_vec(), b"2B3".to_vec()])
        );
        assert_eq!(pattern("*", true).captures(b""), Some(vec![Vec::new()]));
        assert_eq!(pattern("AB*B", true).captures(b"AB"), None);
        assert_eq!(
            pattern("*C", true).captures(b"185 C"),
            Some(vec![b"185 ".to_vec()])
        );
    }

    #[test]
    fn folding_maps_back_to_original_bytes() {
        let p = pattern("pms *", false);
        assert_eq!(p.captures(b"PMS 185 C"), Some(vec![b"185 C".to_vec()]));
        assert_eq!(
            pattern("я*", false).captures("ЯРКИЙ".as_bytes()),
            Some(vec!["РКИЙ".as_bytes().to_vec()])
        );
        // `İ` → `i̇`: a capture after `i` is the whole character, without half of the fold.
        assert_eq!(
            pattern("i*", false).captures("İX".as_bytes()),
            Some(vec![b"X".to_vec()])
        );
        assert!(pattern("ss", false).captures("ß".as_bytes()).is_none());
    }
}
