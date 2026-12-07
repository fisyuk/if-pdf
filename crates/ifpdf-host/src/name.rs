//! Имя файла в выходной папке (`output.name`). Правило годится для Windows, macOS и Linux:
//! https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file

use crate::Error;

/// The name length in UTF-8 bytes, at most.
pub const NAME_MAX_BYTES: usize = 255;

/// Имена устройств Windows: запрещены без учёта регистра и с любым расширением.
const RESERVED: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "COM¹", "COM²", "COM³", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
    "LPT9", "LPT¹", "LPT²", "LPT³",
];

/// Check a file name of the output folder. A failure is `output.name` with a reason.
///
/// - 1…255 bytes;
/// - without `/ \ : * ? " < > |` and control characters U+0000–U+001F, U+007F–U+009F;
/// - not `.` or `..`, without a space at either end and without a trailing point;
/// - not a Windows device name (`CON`, `COM¹`, `lpt3.txt` …).
///
/// Uniqueness on volumes that ignore case and normalization is the duty of the operation.
pub fn check_output_name(name: &str) -> Result<(), Error> {
    let fail = |why: &str| Err(Error::new("output.name", format!("{why}: {name:?}")));
    if name.is_empty() {
        return fail("empty name");
    }
    if name.len() > NAME_MAX_BYTES {
        return fail("name is longer than 255 bytes");
    }
    if name == "." || name == ".." {
        return fail("name is a directory");
    }
    if let Some(ch) = name.chars().find(|&ch| forbidden(ch)) {
        return Err(Error::new(
            "output.name",
            format!("forbidden character U+{:04X}: {name:?}", u32::from(ch)),
        ));
    }
    if name.starts_with(' ') || name.ends_with(' ') {
        return fail("space at the start or end");
    }
    if name.ends_with('.') {
        return fail("dot at the end");
    }
    let stem = name.split('.').next().unwrap_or(name);
    if RESERVED.iter().any(|reserved| reserved_eq(reserved, stem)) {
        return fail("Windows device name");
    }
    Ok(())
}

fn forbidden(ch: char) -> bool {
    matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        || ('\u{0}'..='\u{1f}').contains(&ch)
        || ('\u{7f}'..='\u{9f}').contains(&ch)
}

/// Равенство без учёта регистра ASCII; `¹²³` регистра не имеют.
fn reserved_eq(reserved: &str, stem: &str) -> bool {
    let mut a = reserved.chars();
    let mut b = stem.chars();
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.eq_ignore_ascii_case(&y) => {}
            _ => return false,
        }
    }
}
