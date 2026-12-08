//! The PostScript tokens of `-c` without execution (brief S1-47, R6).

use crate::CliError;

/// A PostScript token.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Number,
    /// An executable name.
    Name(String),
    /// `/name`.
    Literal,
    /// `(…)`, `<…>`, `<~…~>`.
    String,
    /// `[`, `]`, `{`, `}`, `<<`, `>>`.
    Delim,
}

/// Split the `-c` text into tokens. An unclosed string — `postscript.syntax`.
pub fn tokens(text: &str) -> Result<Vec<Token>, CliError> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let delim = |c: u8| b"()<>[]{}/%".contains(&c) || is_space(c);
    let syntax = |what: &str| CliError::new("postscript.syntax", format!("-c: {what}"));
    while let Some(&c) = b.get(i) {
        match c {
            _ if is_space(c) => i += 1,
            b'%' => {
                while b.get(i).is_some_and(|&c| c != b'\n' && c != b'\r') {
                    i += 1;
                }
            }
            b'(' => {
                let mut depth = 0usize;
                loop {
                    match b.get(i) {
                        None => return Err(syntax("unterminated string")),
                        Some(b'\\') => i += 1,
                        Some(b'(') => depth += 1,
                        Some(b')') => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i += 1;
                out.push(Token::String);
            }
            b'<' if b.get(i + 1) == Some(&b'<') => {
                i += 2;
                out.push(Token::Delim);
            }
            b'>' if b.get(i + 1) == Some(&b'>') => {
                i += 2;
                out.push(Token::Delim);
            }
            // ASCII85 `<~…~>`: the end is the first `~>` pair after the opening `<~`.
            b'<' if b.get(i + 1) == Some(&b'~') => {
                i += 2;
                while i < b.len() && !(b[i] == b'~' && b.get(i + 1) == Some(&b'>')) {
                    i += 1;
                }
                if i >= b.len() {
                    return Err(syntax("unterminated ASCII85 string"));
                }
                i += 2;
                out.push(Token::String);
            }
            b'<' => {
                i += 1;
                while b.get(i).is_some_and(|&c| c != b'>') {
                    i += 1;
                }
                if b.get(i).is_none() {
                    return Err(syntax("unterminated hex string"));
                }
                i += 1;
                out.push(Token::String);
            }
            b'[' | b']' | b'{' | b'}' => {
                i += 1;
                out.push(Token::Delim);
            }
            b')' | b'>' => return Err(syntax("unbalanced delimiter")),
            _ => {
                let literal = c == b'/';
                let start = i;
                i += 1;
                while b.get(i).is_some_and(|&c| !delim(c)) {
                    i += 1;
                }
                // Word boundaries are ASCII separator bytes, so the slice is by characters; no
                // panic even on a foreign byte (principle 7).
                let word = String::from_utf8_lossy(&b[start..i]);
                out.push(if literal {
                    Token::Literal
                } else if is_number(&word) {
                    Token::Number
                } else {
                    Token::Name(word.into_owned())
                });
            }
        }
    }
    Ok(out)
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0')
}

fn is_number(word: &str) -> bool {
    word.parse::<f64>().is_ok()
        || word.split_once('#').is_some_and(|(r, d)| {
            r.parse::<u32>().is_ok_and(|r| (2..=36).contains(&r))
                && !d.is_empty()
                && d.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

/// Type conversion operators: they build an operand and change no state.
const OPERAND: [&str; 5] = ["cvn", "cvx", "cvlit", "cvi", "cvr"];

/// The class of the `-c` text (R6): `Ok` — no action; otherwise a refusal with the code by the
/// first
/// executable name that is not in the white list.
pub fn classify(args: &[String]) -> Result<(), CliError> {
    let text = args.join(" ");
    let tokens = tokens(&text)?;
    let mut i = 0;
    while i < tokens.len() {
        let name = |k: usize| match tokens.get(k) {
            Some(Token::Name(n)) => n.as_str(),
            _ => "",
        };
        // `quit` at the end; `N setvmthreshold`; `save pop` (§2 C).
        if name(i) == "quit" && i + 1 == tokens.len() {
            i += 1;
        } else if (tokens.get(i) == Some(&Token::Number) && name(i + 1) == "setvmthreshold")
            || (name(i) == "save" && name(i + 1) == "pop")
        {
            i += 2;
        } else {
            // Operand type conversions (`cvn` etc., PLRM 3rd ed., ch. 8) only build
            // values: the code is by the next name (brief P6a, item 5; K11, row 11).
            let op = tokens[i..]
                .iter()
                .find_map(|t| match t {
                    Token::Name(n) if !OPERAND.contains(&n.as_str()) => Some(n.as_str()),
                    _ => None,
                })
                .unwrap_or("");
            let (code, hint) = match op {
                "setpagedevice" => (
                    "postscript.setpagedevice",
                    "page device parameters from PostScript are not supported; use -d/-s switches",
                ),
                "setdistillerparams" => (
                    "postscript.setdistillerparams",
                    "distiller parameters from PostScript are not supported yet",
                ),
                "pdfmark" => (
                    "postscript.pdfmark",
                    "pdfmark is not supported in -c; give the pdfmarks as a definition file input (/DOCINFO, /OBJ and /PUT, as the gs PDF/A definition file)",
                ),
                _ => (
                    "postscript.unsupported",
                    "only PDF input is supported; -c accepts quit, N setvmthreshold and save pop",
                ),
            };
            return Err(CliError::new(code, format!("-c {text}: {hint}")));
        }
    }
    Ok(())
}
