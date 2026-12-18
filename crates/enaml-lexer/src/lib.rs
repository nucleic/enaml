pub mod lexer;
use encoding_rs::Encoding;
use std::fs;
use std::io;
use std::path::Path;

pub use lexer::{Diagnostic, LexResult, Position, Span, Token, TokenKind, Trivia, TriviaKind, lex};

#[derive(Debug, Clone)]
pub struct DecodedSource {
    pub text: String,
    pub encoding: String,
}

pub fn decode_source_bytes(bytes: &[u8]) -> io::Result<DecodedSource> {
    let (encoding, source_bytes) = detect_python_encoding(bytes)?;
    let text = decode_python_source(source_bytes, &encoding)?;
    Ok(DecodedSource { text, encoding })
}

pub fn decode_source_file(path: impl AsRef<Path>) -> io::Result<DecodedSource> {
    let bytes = fs::read(path)?;
    decode_source_bytes(&bytes)
}

/// Reads a Python source file, detects its encoding, and returns the content as a `String`.
pub fn read_file(path: impl AsRef<Path>) -> std::io::Result<String> {
    Ok(decode_source_file(path)?.text)
}

fn detect_python_encoding(bytes: &[u8]) -> io::Result<(String, &[u8])> {
    let mut source = bytes;
    let bom_found = source.starts_with(b"\xEF\xBB\xBF");
    if bom_found {
        source = &source[3..];
    }

    let mut lines = python_source_lines(source);
    let first = lines.next();
    let second = lines.next();

    if let Some(line) = first {
        if let Some(name) = parse_python_encoding_cookie(line) {
            return validate_python_encoding(name, bom_found, source);
        }
        if !is_python_blank_line(line) {
            return Ok(("utf-8".to_string(), source));
        }
    }

    if let Some(line) = second
        && let Some(name) = parse_python_encoding_cookie(line)
    {
        return validate_python_encoding(name, bom_found, source);
    }

    Ok(("utf-8".to_string(), source))
}

fn python_source_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    PythonSourceLines { bytes, index: 0 }
}

struct PythonSourceLines<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl<'a> Iterator for PythonSourceLines<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.index == self.bytes.len() {
            return None;
        }
        if self.index > self.bytes.len() {
            return None;
        }

        let start = self.index;
        while self.index < self.bytes.len() {
            match self.bytes[self.index] {
                b'\n' => {
                    self.index += 1;
                    return Some(&self.bytes[start..self.index]);
                }
                b'\r' => {
                    if self.bytes.get(self.index + 1) == Some(&b'\n') {
                        self.index += 2;
                    } else {
                        self.index += 1;
                    }
                    return Some(&self.bytes[start..self.index]);
                }
                _ => self.index += 1,
            }
        }
        Some(&self.bytes[start..])
    }
}

fn validate_python_encoding(
    name: String,
    bom_found: bool,
    source: &[u8],
) -> io::Result<(String, &[u8])> {
    let normalized = normalize_python_encoding_name(&name);
    if bom_found && normalized != "utf-8" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "encoding problem: utf-8",
        ));
    }
    if Encoding::for_label(normalized.as_bytes()).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown encoding: {normalized}"),
        ));
    }
    Ok((normalized, source))
}

fn is_python_blank_line(line: &[u8]) -> bool {
    let mut index = 0;
    while index < line.len() && matches!(line[index], b' ' | b'\t' | b'\x0C') {
        index += 1;
    }

    if index >= line.len() {
        return true;
    }

    matches!(line[index], b'#' | b'\n' | b'\r')
}

fn parse_python_encoding_cookie(line: &[u8]) -> Option<String> {
    let mut index = 0;
    while index < line.len() && matches!(line[index], b' ' | b'\t' | b'\x0C') {
        index += 1;
    }
    if index >= line.len() || line[index] != b'#' {
        return None;
    }

    let rest = &line[index + 1..];
    let needle = b"coding";
    for pos in 0..=rest.len().saturating_sub(needle.len()) {
        if !rest[pos..pos + needle.len()].eq_ignore_ascii_case(needle) {
            continue;
        }

        let after = &rest[pos + needle.len()..];
        let mut cursor = 0;
        while cursor < after.len() && matches!(after[cursor], b' ' | b'\t' | b'\x0C') {
            cursor += 1;
        }
        if cursor >= after.len() || !matches!(after[cursor], b':' | b'=') {
            continue;
        }
        cursor += 1;
        while cursor < after.len() && matches!(after[cursor], b' ' | b'\t' | b'\x0C') {
            cursor += 1;
        }

        let start = cursor;
        while cursor < after.len()
            && matches!(
                after[cursor],
                b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'-' | b'.'
            )
        {
            cursor += 1;
        }

        if cursor > start {
            return Some(String::from_utf8_lossy(&after[start..cursor]).into_owned());
        }
    }

    None
}

fn normalize_python_encoding_name(name: &str) -> String {
    let normalized = name.trim();
    if normalized.is_empty() {
        return String::new();
    }

    let mut lowered = String::with_capacity(normalized.len());
    for ch in normalized.chars() {
        lowered.push(match ch {
            '_' => '-',
            c if c.is_ascii_uppercase() => c.to_ascii_lowercase(),
            c if c.is_ascii() => c,
            ch => ch.to_ascii_lowercase(),
        });
    }

    match lowered.as_str() {
        "utf8" => "utf-8".to_string(),
        "utf-8-sig" => "utf-8".to_string(),
        "latin1" | "iso8859-1" => "iso-8859-1".to_string(),
        "latin-1" => "iso-8859-1".to_string(),
        other => other.to_string(),
    }
}

fn decode_python_source(bytes: &[u8], encoding_name: &str) -> io::Result<String> {
    let encoding = Encoding::for_label(encoding_name.as_bytes()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown encoding: {encoding_name}"),
        )
    })?;

    let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
    if had_errors {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Input is not valid {}: invalid byte sequence",
                encoding_name
            ),
        ));
    }

    let mut text = text.into_owned();
    text = text.replace("\r\n", "\n").replace('\r', "\n");
    Ok(text)
}
