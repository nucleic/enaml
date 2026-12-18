#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionError {
    OffsetOutOfRange { offset: usize, len: usize },
    OffsetNotCharBoundary { offset: usize },
    LineOutOfRange { line: u32, line_count: u32 },
    CharacterOutOfRange { character: u32, line_length: u32 },
    CharacterInSurrogatePair { character: u32, line_length: u32 },
    ReversedRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineIndex {
    text: String,
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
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
                byte => {
                    let width = utf8_char_width(byte);
                    offset = (offset + width).min(bytes.len());
                }
            }
        }

        Self { text, line_starts }
    }

    pub fn line_count(&self) -> u32 {
        self.line_starts.len() as u32
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn line_start(&self, line: u32) -> Option<usize> {
        self.line_starts.get(line as usize).copied()
    }

    pub fn line_end(&self, line: u32) -> Option<usize> {
        let start = self.line_start(line)?;
        if line as usize + 1 < self.line_starts.len() {
            let next = self.line_starts[line as usize + 1];
            if next > start {
                let mut end = next;
                if end > start && self.text.as_bytes()[end - 1] == b'\n' {
                    end -= 1;
                }
                if end > start && self.text.as_bytes()[end - 1] == b'\r' {
                    end -= 1;
                }
                return Some(end);
            }
        }

        Some(self.text.len())
    }

    pub fn line_length_utf16(&self, line: u32) -> Option<u32> {
        let start = self.line_start(line)?;
        let end = self.line_end(line)?;
        Some(self.text[start..end].encode_utf16().count() as u32)
    }

    pub fn offset_to_position(&self, offset: usize) -> Result<Position, ConversionError> {
        if offset > self.text.len() {
            return Err(ConversionError::OffsetOutOfRange {
                offset,
                len: self.text.len(),
            });
        }
        if !self.text.is_char_boundary(offset) {
            return Err(ConversionError::OffsetNotCharBoundary { offset });
        }

        let mut line = 0usize;
        for (index, start) in self.line_starts.iter().enumerate() {
            if *start <= offset {
                line = index;
            } else {
                break;
            }
        }

        let start = self.line_starts[line];
        let end = self.line_end(line as u32).unwrap_or(self.text.len());
        let prefix_end = offset.min(end);
        let character = self.text[start..prefix_end].encode_utf16().count() as u32;

        Ok(Position {
            line: line as u32,
            character,
        })
    }

    pub fn position_to_offset(&self, position: Position) -> Result<usize, ConversionError> {
        let line_count = self.line_count();
        if position.line >= line_count {
            return Err(ConversionError::LineOutOfRange {
                line: position.line,
                line_count,
            });
        }

        let start = self.line_starts[position.line as usize];
        let end = self.line_end(position.line).unwrap_or(self.text.len());
        let line_length = self.text[start..end].encode_utf16().count() as u32;

        if position.character > line_length {
            return Err(ConversionError::CharacterOutOfRange {
                character: position.character,
                line_length,
            });
        }

        if position.character == 0 {
            return Ok(start);
        }

        let mut utf16_offset = 0u32;
        for (relative, ch) in self.text[start..end].char_indices() {
            let next = utf16_offset + ch.len_utf16() as u32;
            if position.character == utf16_offset {
                return Ok(start + relative);
            }
            if position.character < next {
                return Err(ConversionError::CharacterInSurrogatePair {
                    character: position.character,
                    line_length,
                });
            }
            utf16_offset = next;
        }

        if position.character == utf16_offset {
            Ok(end)
        } else {
            Err(ConversionError::CharacterOutOfRange {
                character: position.character,
                line_length,
            })
        }
    }

    pub fn range_from_offsets(&self, start: usize, end: usize) -> Result<Range, ConversionError> {
        if start > end {
            return Err(ConversionError::ReversedRange);
        }
        Ok(Range {
            start: self.offset_to_position(start)?,
            end: self.offset_to_position(end)?,
        })
    }

    pub fn range_to_offsets(&self, range: Range) -> Result<(usize, usize), ConversionError> {
        let start = self.position_to_offset(range.start)?;
        let end = self.position_to_offset(range.end)?;
        if start > end {
            return Err(ConversionError::ReversedRange);
        }
        Ok((start, end))
    }
}

fn utf8_char_width(first: u8) -> usize {
    if first & 0x80 == 0 {
        1
    } else if first & 0xe0 == 0xc0 {
        2
    } else if first & 0xf0 == 0xe0 {
        3
    } else {
        4
    }
}

#[cfg(test)]
mod tests {
    use super::{ConversionError, LineIndex, Position, Range};

    #[test]
    fn converts_ascii_and_final_newline() {
        let index = LineIndex::new("a\nb\n");

        assert_eq!(
            index.offset_to_position(0).unwrap(),
            Position {
                line: 0,
                character: 0
            }
        );
        assert_eq!(
            index.offset_to_position(1).unwrap(),
            Position {
                line: 0,
                character: 1
            }
        );
        assert_eq!(
            index.offset_to_position(2).unwrap(),
            Position {
                line: 1,
                character: 0
            }
        );
        assert_eq!(
            index.offset_to_position(3).unwrap(),
            Position {
                line: 1,
                character: 1
            }
        );
        assert_eq!(
            index.offset_to_position(4).unwrap(),
            Position {
                line: 2,
                character: 0
            }
        );

        assert_eq!(
            index
                .position_to_offset(Position {
                    line: 0,
                    character: 1
                })
                .unwrap(),
            1
        );
        assert_eq!(
            index
                .position_to_offset(Position {
                    line: 1,
                    character: 0
                })
                .unwrap(),
            2
        );
        assert_eq!(
            index
                .position_to_offset(Position {
                    line: 2,
                    character: 0
                })
                .unwrap(),
            4
        );
    }

    #[test]
    fn converts_non_bmp_unicode_and_combining_text() {
        let index = LineIndex::new("A😀e\u{301}B");

        assert_eq!(
            index.offset_to_position(0).unwrap(),
            Position {
                line: 0,
                character: 0
            }
        );
        assert_eq!(
            index.offset_to_position(1).unwrap(),
            Position {
                line: 0,
                character: 1
            }
        );
        assert_eq!(
            index.offset_to_position(5).unwrap(),
            Position {
                line: 0,
                character: 3
            }
        );
        assert_eq!(
            index.offset_to_position(6).unwrap(),
            Position {
                line: 0,
                character: 4
            }
        );

        assert_eq!(
            index
                .position_to_offset(Position {
                    line: 0,
                    character: 3
                })
                .unwrap(),
            5
        );
        assert_eq!(
            index.position_to_offset(Position {
                line: 0,
                character: 2
            }),
            Err(ConversionError::CharacterInSurrogatePair {
                character: 2,
                line_length: 6,
            })
        );
    }

    #[test]
    fn handles_crlf_standalone_cr_and_lf() {
        let crlf = LineIndex::new("a\r\nb");
        assert_eq!(
            crlf.offset_to_position(1).unwrap(),
            Position {
                line: 0,
                character: 1
            }
        );
        assert_eq!(
            crlf.offset_to_position(3).unwrap(),
            Position {
                line: 1,
                character: 0
            }
        );
        assert_eq!(
            crlf.position_to_offset(Position {
                line: 0,
                character: 1
            })
            .unwrap(),
            1
        );
        assert_eq!(
            crlf.position_to_offset(Position {
                line: 1,
                character: 0
            })
            .unwrap(),
            3
        );

        let cr = LineIndex::new("a\rb");
        assert_eq!(
            cr.offset_to_position(1).unwrap(),
            Position {
                line: 0,
                character: 1
            }
        );
        assert_eq!(
            cr.offset_to_position(2).unwrap(),
            Position {
                line: 1,
                character: 0
            }
        );
    }

    #[test]
    fn rejects_invalid_offsets_positions_and_ranges() {
        let index = LineIndex::new("é");

        assert!(matches!(
            index.offset_to_position(1),
            Err(ConversionError::OffsetNotCharBoundary { offset: 1 })
        ));
        assert!(matches!(
            index.position_to_offset(Position {
                line: 1,
                character: 0
            }),
            Err(ConversionError::LineOutOfRange { .. })
        ));
        assert!(matches!(
            index.position_to_offset(Position {
                line: 0,
                character: 2
            }),
            Err(ConversionError::CharacterOutOfRange { .. })
        ));

        assert_eq!(
            index.range_from_offsets(1, 0),
            Err(ConversionError::ReversedRange)
        );
        assert_eq!(
            index.range_to_offsets(Range {
                start: Position {
                    line: 0,
                    character: 1
                },
                end: Position {
                    line: 0,
                    character: 0
                },
            }),
            Err(ConversionError::ReversedRange)
        );
    }

    #[test]
    fn round_trips_utf16_boundaries_across_each_line() {
        let index = LineIndex::new("A😀e\u{301}\r\nX😀");

        for line in 0..index.line_count() {
            let length = index.line_length_utf16(line).unwrap();
            for character in 0..=length {
                if let Ok(offset) = index.position_to_offset(Position { line, character }) {
                    let round_trip = index.offset_to_position(offset).unwrap();
                    assert_eq!(round_trip, Position { line, character });
                }
            }
        }
    }
}
