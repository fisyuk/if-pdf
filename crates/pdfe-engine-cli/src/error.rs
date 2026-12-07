//! A CLI error: code and text (R10). Printed as the line `Error: <code>: <text>`.

use std::fmt;

/// A CLI error: exit code 1.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CliError {
    pub code: &'static str,
    pub text: String,
}

impl CliError {
    pub fn new(code: &'static str, text: impl Into<String>) -> Self {
        CliError {
            code,
            text: text.into(),
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Error: {}: {}", self.code, self.text)
    }
}

impl std::error::Error for CliError {}
