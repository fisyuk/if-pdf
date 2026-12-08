//! Errors and warnings (brief S1-27, R23).
use std::fmt;

pub use ifpdf_cos::Warning;

/// Kind of a refusal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    /// Invalid call: number, box, name, a foreign `Drawing` or document.
    Usage,
    /// Broken font, image or profile file (principle 7).
    Input,
    /// The feature is not supported.
    Unsupported,
    /// A [`crate::DrawLimits`] or document limit.
    Limit,
    /// A core error (`ifpdf-cos`, `ifpdf-model`) with its `pdf.*` code.
    Pdf(ifpdf_cos::ErrorKind),
}

/// Refusal of a call: kind, code (`draw.*` or a core code `pdf.*`) and text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub kind: ErrorKind,
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, code: &'static str, message: impl Into<String>) -> Error {
        Error {
            kind,
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_cos::Error> for Error {
    /// The core code is in `code`; the text is the core message with the object and offset, without
    /// repeating the code.
    fn from(error: ifpdf_cos::Error) -> Error {
        let mut message = error.message.clone();
        if let Some(object) = error.object {
            message.push_str(&format!(" (object {} {})", object.num, object.r#gen));
        }
        if let Some(offset) = error.offset {
            message.push_str(&format!(" (offset {offset})"));
        }
        Error {
            kind: ErrorKind::Pdf(error.kind),
            code: error.code(),
            message,
        }
    }
}

pub(crate) fn usage(code: &'static str, message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Usage, code, message)
}

pub(crate) fn unsupported(code: &'static str, message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, code, message)
}

pub(crate) fn limit(code: &'static str, message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Limit, code, message)
}

/// A `draw.*` warning.
pub(crate) fn warning(code: &'static str, text: impl Into<String>) -> Warning {
    Warning {
        code,
        text: text.into(),
        object: None,
        offset: None,
    }
}

/// The call number is finite (R3), otherwise `draw.number`.
pub(crate) fn finite(value: f64, what: &str) -> Result<f64, Error> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(usage(
            "draw.number",
            format!("{what}: the number is not finite"),
        ))
    }
}

/// The call value is in `[low, high]`, otherwise `code`.
pub(crate) fn within(
    value: f64,
    low: f64,
    high: f64,
    code: &'static str,
    what: &str,
) -> Result<f64, Error> {
    finite(value, what)?;
    if (low..=high).contains(&value) {
        Ok(value)
    } else {
        Err(usage(
            code,
            format!("{what}: {value} is outside [{low}, {high}]"),
        ))
    }
}
