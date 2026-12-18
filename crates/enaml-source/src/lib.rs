use enaml_syntax::{SyntaxKind, SyntaxNode};
use rowan::{NodeOrToken, TextRange, TextSize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineColumn {
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Range {
    pub start: Utf16Position,
    pub end: Utf16Position,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceMap {
    text: Arc<String>,
    line_starts: Vec<usize>,
}

impl SourceMap {
    pub fn new(text: impl Into<String>) -> Self {
        let text = Arc::new(text.into());
        Self::from_arc(text)
    }

    pub fn from_arc(text: Arc<String>) -> Self {
        let mut line_starts = vec![0];
        let mut offset = 0usize;
        let bytes = text.as_bytes();
        while offset < bytes.len() {
            match bytes[offset] {
                b'\r' => {
                    offset += 1;
                    if offset < bytes.len() && bytes[offset] == b'\n' {
                        offset += 1;
                    }
                    line_starts.push(offset);
                }
                b'\n' => {
                    offset += 1;
                    line_starts.push(offset);
                }
                first => {
                    let width = if first & 0x80 == 0 {
                        1
                    } else if first & 0xe0 == 0xc0 {
                        2
                    } else if first & 0xf0 == 0xe0 {
                        3
                    } else {
                        4
                    };
                    offset = (offset + width).min(bytes.len());
                }
            }
        }
        Self { text, line_starts }
    }

    pub fn text(&self) -> &str {
        self.text.as_str()
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn line_start(&self, line: usize) -> Option<usize> {
        self.line_starts.get(line).copied()
    }

    pub fn line_end(&self, line: usize) -> Option<usize> {
        let start = self.line_start(line)?;
        if line + 1 < self.line_starts.len() {
            let mut end = self.line_starts[line + 1];
            if end > start && self.text.as_bytes()[end - 1] == b'\n' {
                end -= 1;
            }
            if end > start && self.text.as_bytes()[end - 1] == b'\r' {
                end -= 1;
            }
            Some(end)
        } else {
            Some(self.text.len())
        }
    }

    pub fn offset_to_line_column(&self, offset: usize) -> Option<LineColumn> {
        if offset > self.text.len() || !self.text.is_char_boundary(offset) {
            return None;
        }
        let line = self
            .line_starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        let start = self.line_starts[line];
        Some(LineColumn {
            line,
            column: offset.saturating_sub(start),
        })
    }

    pub fn offset_to_utf16(&self, offset: usize) -> Option<Utf16Position> {
        if offset > self.text.len() || !self.text.is_char_boundary(offset) {
            return None;
        }
        let line = self
            .line_starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        let start = self.line_starts[line];
        let end = offset.min(self.line_end(line).unwrap_or(self.text.len()));
        let character = self.text[start..end].encode_utf16().count();
        Some(Utf16Position {
            line: line as u32,
            character: character as u32,
        })
    }

    pub fn range_to_utf16(&self, range: TextRange) -> Option<Utf16Range> {
        Some(Utf16Range {
            start: self.offset_to_utf16(u32::from(range.start()) as usize)?,
            end: self.offset_to_utf16(u32::from(range.end()) as usize)?,
        })
    }

    pub fn offset_to_byte_column(&self, offset: usize) -> Option<LineColumn> {
        self.offset_to_line_column(offset)
    }

    pub fn semantic_range(&self, node: &SyntaxNode) -> TextRange {
        let mut first = None;
        let mut last = None;
        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && !matches!(
                    token.kind(),
                    SyntaxKind::Whitespace
                        | SyntaxKind::Comment
                        | SyntaxKind::Nl
                        | SyntaxKind::Newline
                        | SyntaxKind::Indent
                        | SyntaxKind::Dedent
                        | SyntaxKind::Eof
                )
            {
                first.get_or_insert(token.text_range().start());
                last = Some(token.text_range().end());
            }
        }

        match (first, last) {
            (Some(start), Some(end)) => TextRange::new(start, end),
            _ => node.text_range(),
        }
    }

    pub fn contains_offset(&self, range: TextRange, offset: usize) -> bool {
        let offset = u32::try_from(offset).ok();
        offset.is_some_and(|offset| range.contains(TextSize::from(offset)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_index_handles_crlf_and_unicode() {
        let source = "a\r\n😀b";
        let map = SourceMap::new(source);
        assert_eq!(map.line_count(), 2);
        assert_eq!(
            map.offset_to_utf16(3),
            Some(Utf16Position {
                line: 1,
                character: 0
            })
        );
        assert_eq!(
            map.offset_to_utf16(8),
            Some(Utf16Position {
                line: 1,
                character: 3
            })
        );
    }

    #[test]
    fn semantic_range_excludes_trivia() {
        let parsed = enaml_parser::parse("  value=1  # tail\r\n");
        let node = parsed
            .syntax()
            .descendants()
            .find(|node| node.kind() == SyntaxKind::AssignStmt)
            .unwrap();
        let map = SourceMap::new(parsed.text());
        let range = map.semantic_range(&node);
        assert_eq!(
            &map.text()[u32::from(range.start()) as usize..u32::from(range.end()) as usize],
            "value=1"
        );
    }
}
