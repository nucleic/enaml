use logos::Logos;

#[allow(dead_code)]
#[derive(Logos, Debug, PartialEq, Clone, Eq)]
enum RawTokenKind {
    #[regex(r"[ \t\f]+")]
    Whitespace,
    #[regex(r"#.*", allow_greedy = true)]
    Comment,
    #[regex(r"\r\n|\r|\n")]
    Newline,
    #[regex(r"(?i)(?:False|None|True|and|as|assert|async|await|break|class|continue|def|del|elif|else|except|finally|for|from|global|if|import|in|is|lambda|nonlocal|not|or|pass|raise|return|try|while|with|yield)")]
    Keyword,
    #[regex(r"(?i)(?:enamldef|attr|alias|func|template|event|const|pragma)")]
    SoftKeyword,
    #[regex(r"(?:0[xX][0-9a-fA-F_]+(?:[pP][+-]?[0-9_]+)?|0[bB][01_]+|0[oO][0-7_]+|(?:[0-9][0-9_]*\.[0-9_]*|\.[0-9_]+)(?:[eE][+-]?[0-9_]+)?(?:[jJ])?|[0-9][0-9_]*(?:[eE][+-]?[0-9_]+)?(?:[jJ])?)")]
    Number,
    #[regex(r"[A-Za-z_][A-Za-z0-9_]*")]
    Identifier,
    #[regex(r"[(){}\[\]:,.;]")]
    Punctuation,
    #[regex(r"==|!=|<=|>=|:=|<<|>>|\*\*|[+\-*/%&|^~<>!=@]")]
    Operator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Position {
    pub line: usize,
    pub column: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriviaKind {
    Whitespace,
    Comment,
    Nl,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Trivia<'a> {
    pub kind: TriviaKind,
    pub text: &'a str,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind<'a> {
    Identifier(&'a str),
    Keyword(&'a str),
    Number(&'a str),
    String(&'a str),
    FStringStart(&'a str),
    FStringMiddle(&'a str),
    FStringEnd(&'a str),
    TStringStart(&'a str),
    TStringMiddle(&'a str),
    TStringEnd(&'a str),
    Newline,
    Indent,
    Dedent,
    Punctuation(&'a str),
    Operator(&'a str),
    Eof,
    Error(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Token<'a> {
    pub kind: TokenKind<'a>,
    pub text: &'a str,
    pub span: Span,
    pub leading_trivia: Vec<Trivia<'a>>,
    pub trailing_trivia: Vec<Trivia<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
    pub offending: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LexResult<'a> {
    pub tokens: Vec<Token<'a>>,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> LexResult<'a> {
    pub fn is_valid(&self) -> bool {
        self.diagnostics.is_empty()
    }

    pub fn reconstruct(&self) -> String {
        let mut result = String::new();
        for token in &self.tokens {
            for trivia in &token.leading_trivia {
                result.push_str(trivia.text);
            }
            result.push_str(token.text);
            for trivia in &token.trailing_trivia {
                result.push_str(trivia.text);
            }
        }
        result
    }
}

pub fn lex<'a>(source: &'a str) -> LexResult<'a> {
    Lexer::new(source).run()
}

pub struct Lexer<'a> {
    source: &'a str,
    line_starts: Vec<usize>,
    offset: usize,
    line: usize,
    column: usize,
    at_line_start: bool,
    indent_stack: Vec<usize>,
    bracket_stack: Vec<char>,
    pending_trivia: Vec<Trivia<'a>>,
    line_has_code: bool,
    tokens: Vec<Token<'a>>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a str) -> Self {
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let mut line_starts = vec![0usize];
        let mut offset = 0usize;
        while offset < source.len() {
            if source.as_bytes()[offset] == b'\r' {
                offset += 1;
                if offset < source.len() && source.as_bytes()[offset] == b'\n' {
                    offset += 1;
                }
                line_starts.push(offset);
            } else if source.as_bytes()[offset] == b'\n' {
                offset += 1;
                line_starts.push(offset);
            } else {
                let width = source[offset..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(1);
                offset = (offset + width).min(source.len());
            }
        }
        Self {
            source,
            line_starts,
            offset: 0,
            line: 1,
            column: 1,
            at_line_start: true,
            indent_stack: vec![0],
            bracket_stack: Vec::new(),
            pending_trivia: Vec::new(),
            line_has_code: false,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn position_at_offset(&self, offset: usize) -> Position {
        let offset = offset.min(self.source.len());
        let line_index = self
            .line_starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        let line_start = self.line_starts[line_index];
        let prefix = &self.source[line_start..offset];
        Position {
            line: line_index + 1,
            column: prefix.chars().count() + 1,
            offset,
        }
    }

    fn span_for(&self, start: usize, end: usize) -> Span {
        Span {
            start: self.position_at_offset(start),
            end: self.position_at_offset(end),
        }
    }

    pub fn run(mut self) -> LexResult<'a> {
        while self.offset < self.source.len() {
            self.step();
        }

        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.emit_inserted(TokenKind::Dedent, "");
        }

        let eof_pos = self.position_at_offset(self.source.len());
        self.emit(
            TokenKind::Eof,
            &self.source[self.source.len()..],
            self.source.len(),
            self.source.len(),
        );

        let eof_token = self.tokens.last_mut().unwrap();
        eof_token.span = Span {
            start: eof_pos,
            end: eof_pos,
        };

        LexResult {
            tokens: self.tokens,
            diagnostics: self.diagnostics,
        }
    }

    fn step(&mut self) {
        if self.offset >= self.source.len() {
            return;
        }

        if self.at_line_start {
            self.handle_line_start();
            if self.offset >= self.source.len() {
                return;
            }
        }

        let rest = &self.source[self.offset..];

        if !rest.starts_with("\r\n")
            && !rest.starts_with('\r')
            && !rest.starts_with('\n')
            && !rest.starts_with('#')
            && !rest.starts_with(' ')
            && !rest.starts_with('\t')
            && !rest.starts_with('\x0c')
        {
            self.line_has_code = true;
        }

        if rest.starts_with('\\')
            && let Some((newline_len, newline_text)) = line_ending_after_backslash(rest)
        {
            let start = self.offset;
            let end = start + 1 + newline_len;
            let text = &self.source[start..end];
            self.attach_trivia(Trivia {
                kind: TriviaKind::Nl,
                text,
                span: self.span_for(start, end),
            });
            self.offset = end;
            self.line += newline_text.matches('\n').count();
            if newline_text.starts_with('\r') && !newline_text.starts_with("\r\n") {
                self.line += 1;
            }
            self.column = 1;
            self.at_line_start = false;
            return;
        }

        if rest.starts_with("\r\n") || rest.starts_with("\n") || rest.starts_with("\r") {
            self.emit_newline();
            return;
        }

        if rest.starts_with('#') {
            let start = self.offset;
            let end = self.scan_until_line_end();
            let text = &self.source[start..end];
            self.attach_trivia(Trivia {
                kind: TriviaKind::Comment,
                text,
                span: self.span_for(start, end),
            });
            self.offset = end;
            self.column += text.chars().count();
            self.at_line_start = true;
            return;
        }

        if rest.starts_with(' ') || rest.starts_with('\t') || rest.starts_with('\x0c') {
            let ws_end = self.scan_whitespace();
            let text = &self.source[self.offset..ws_end];
            self.attach_trivia(Trivia {
                kind: TriviaKind::Whitespace,
                text,
                span: self.span_for(self.offset, ws_end),
            });
            self.offset = ws_end;
            self.column += text.len();
            self.at_line_start = false;
            return;
        }

        if rest.starts_with('"') || rest.starts_with('\'') || starts_with_string_prefix(rest) {
            if self.try_scan_formatted_string() {
                return;
            }
            if let Some((end, text, kind)) = self.scan_string_literal() {
                self.emit(kind, text, self.offset, end);
                self.offset = end;
                self.column += text.chars().count();
                self.at_line_start = false;
                return;
            }

            if let Some((prefix_len, _)) = split_string_prefix(rest) {
                let lower_prefix = rest[..prefix_len].to_ascii_lowercase();
                if (lower_prefix.contains('f') || lower_prefix.contains('t'))
                    && self.offset >= self.source.len()
                {
                    return;
                }
            }

            if split_string_prefix(rest).is_some() {
                let start = self.offset;
                let end = self.source.len();
                let text = &self.source[start..end];
                let span = self.span_for(start, end);
                self.diagnostics.push(Diagnostic {
                    message: "unterminated string literal".to_string(),
                    span,
                    offending: text.to_string(),
                });
                self.emit(TokenKind::Error(text), text, start, end);
                self.offset = end;
                self.column += text.chars().count();
                self.at_line_start = false;
                return;
            }
        }

        let first_is_digit = rest.chars().next().is_some_and(|ch| ch.is_ascii_digit());
        let next_after_dot_is_digit = rest
            .get(1..)
            .and_then(|tail| tail.chars().next())
            .is_some_and(|ch| ch.is_ascii_digit());
        if (first_is_digit || (rest.starts_with('.') && next_after_dot_is_digit))
            && let Some((end, text)) = self.scan_number_literal()
        {
            self.emit(TokenKind::Number(text), text, self.offset, end);
            self.offset = end;
            self.column += text.chars().count();
            self.at_line_start = false;
            return;
        }

        let ch = rest.chars().next().unwrap();

        if ch == '_' || ch.is_alphabetic() {
            let end = self.scan_identifier_end();
            let text = &self.source[self.offset..end];
            let token_kind = classify_identifier(text);
            self.emit(token_kind, text, self.offset, end);
            self.offset = end;
            self.column += text.chars().count();
            self.at_line_start = false;
            return;
        }

        if !ch.is_ascii() {
            let start = self.offset;
            let end = start + ch.len_utf8();
            let text = &self.source[start..end];
            let span = self.span_for(start, end);
            self.diagnostics.push(Diagnostic {
                message: format!("Unexpected character {}", ch.escape_default()),
                span,
                offending: text.to_string(),
            });
            self.emit(TokenKind::Error(text), text, start, end);
            self.offset = end;
            self.column += 1;
            self.at_line_start = false;
            return;
        }

        if matches!(ch, '(' | '[' | '{') {
            let start = self.offset;
            let end = start + ch.len_utf8();
            let text = &self.source[start..end];
            self.bracket_stack.push(ch);
            self.emit(TokenKind::Punctuation(text), text, start, end);
            self.offset = end;
            self.column += 1;
            self.at_line_start = false;
            return;
        }

        if matches!(ch, ')' | ']' | '}') {
            let start = self.offset;
            let end = start + ch.len_utf8();
            let text = &self.source[start..end];
            if !self.bracket_stack.is_empty() {
                let expected = match ch {
                    ')' => Some('('),
                    ']' => Some('['),
                    '}' => Some('{'),
                    _ => None,
                };
                if let Some(expected) = expected
                    && self.bracket_stack.last() == Some(&expected)
                {
                    self.bracket_stack.pop();
                }
            }
            self.emit(TokenKind::Punctuation(text), text, start, end);
            self.offset = end;
            self.column += 1;
            self.at_line_start = false;
            return;
        }

        if let Some(operator) = longest_operator(rest) {
            let start = self.offset;
            let end = start + operator.len();
            let text = &self.source[start..end];
            self.emit(TokenKind::Operator(text), text, start, end);
            self.offset = end;
            self.column += text.chars().count();
            self.at_line_start = false;
            return;
        }

        if matches!(ch, ':' | ',' | ';' | '.') {
            let start = self.offset;
            let end = start + ch.len_utf8();
            let text = &self.source[start..end];
            self.emit(TokenKind::Punctuation(text), text, start, end);
            self.offset = end;
            self.column += 1;
            self.at_line_start = false;
            return;
        }

        let start = self.offset;
        let end = start + ch.len_utf8();
        let text = &self.source[start..end];
        self.emit(TokenKind::Punctuation(text), text, start, end);
        self.offset = end;
        self.column += 1;
        self.at_line_start = false;
    }

    fn handle_line_start(&mut self) {
        self.line_has_code = false;
        let start = self.offset;
        let mut prefix_len = 0;
        while self.offset + prefix_len < self.source.len()
            && matches!(
                self.source.as_bytes()[self.offset + prefix_len] as char,
                ' ' | '\t' | '\x0c'
            )
        {
            prefix_len += 1;
        }

        let indent_text = &self.source[start..self.offset + prefix_len];
        if prefix_len > 0 {
            let whitespace_text = indent_text;
            self.pending_trivia.push(Trivia {
                kind: TriviaKind::Whitespace,
                text: whitespace_text,
                span: self.span_for(start, start + prefix_len),
            });
        }

        let indent_width = count_indent(indent_text);
        let next_index = self.offset + prefix_len;
        let next_char = self.source[next_index..].chars().next();
        if matches!(next_char, Some('#') | Some('\n') | Some('\r') | None) {
            self.offset += prefix_len;
            self.column += prefix_len;
            self.at_line_start = true;
            return;
        }

        if !self.bracket_stack.is_empty() {
            self.offset += prefix_len;
            self.column += prefix_len;
            self.at_line_start = false;
            return;
        }

        let previous = *self.indent_stack.last().unwrap_or(&0);
        if indent_width > previous {
            self.indent_stack.push(indent_width);
            self.emit_inserted(TokenKind::Indent, "");
            self.offset += prefix_len;
            self.column += prefix_len;
            self.at_line_start = false;
            return;
        }
        if indent_width < previous {
            while self
                .indent_stack
                .last()
                .is_some_and(|&current| current > indent_width)
            {
                self.indent_stack.pop();
                self.emit_inserted(TokenKind::Dedent, "");
            }
            if self.indent_stack.last().copied().unwrap_or(0) != indent_width {
                let span = self.span_for(start, start + prefix_len);
                self.diagnostics.push(Diagnostic {
                    message: format!(
                        "Indentation does not match any previous block level: {} vs {}",
                        indent_width,
                        self.indent_stack.last().copied().unwrap_or(0)
                    ),
                    span,
                    offending: self.source[start..start + prefix_len].to_string(),
                });
            }
        }
        self.offset += prefix_len;
        self.column += prefix_len;
        self.at_line_start = false;
    }

    fn emit_newline(&mut self) {
        let start = self.offset;
        let newline_len = if self.source[start..].starts_with("\r\n") {
            2
        } else if self.source[start..].starts_with('\r') || self.source[start..].starts_with('\n') {
            1
        } else {
            0
        };

        let text = &self.source[start..start + newline_len];
        let span = self.span_for(start, start + newline_len);
        if !self.bracket_stack.is_empty() || !self.line_has_code {
            self.attach_trivia(Trivia {
                kind: TriviaKind::Nl,
                text,
                span,
            });
            self.offset += newline_len;
            self.line += if text.contains('\n') || text.contains('\r') {
                1
            } else {
                0
            };
            self.column = 1;
            self.at_line_start = true;
            self.line_has_code = false;
            return;
        }

        self.emit(TokenKind::Newline, text, start, start + newline_len);
        self.offset += newline_len;
        self.line += if text.contains('\n') || text.contains('\r') {
            1
        } else {
            0
        };
        self.column = 1;
        self.at_line_start = true;
        self.line_has_code = false;
    }

    fn scan_until_line_end(&self) -> usize {
        let bytes = self.source.as_bytes();
        let mut i = self.offset;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\n' || b == b'\r' {
                break;
            }
            i += 1;
        }
        i
    }

    fn scan_whitespace(&self) -> usize {
        let bytes = self.source.as_bytes();
        let mut i = self.offset;
        while i < bytes.len() && matches!(bytes[i] as char, ' ' | '\t' | '\x0c') {
            i += 1;
        }
        i
    }

    fn scan_identifier_end(&mut self) -> usize {
        let mut i = self.offset;
        while let Some(ch) = self.source[i..].chars().next() {
            if ch == '_' || ch.is_alphanumeric() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        i
    }

    fn try_scan_formatted_string(&mut self) -> bool {
        let rest = &self.source[self.offset..];
        let Some((prefix_len, delim)) = split_string_prefix(rest) else {
            return false;
        };

        let prefix = &rest[..prefix_len];
        let lower_prefix = prefix.to_ascii_lowercase();
        let is_f_string = lower_prefix.contains('f');
        let is_t_string = lower_prefix.contains('t');
        if !is_f_string && !is_t_string {
            return false;
        }

        let start_text = &self.source[self.offset..self.offset + prefix_len + delim.len()];
        let start_kind = if is_f_string {
            TokenKind::FStringStart(start_text)
        } else {
            TokenKind::TStringStart(start_text)
        };
        self.emit(
            start_kind,
            start_text,
            self.offset,
            self.offset + start_text.len(),
        );
        self.offset += start_text.len();
        self.column += start_text.chars().count();
        self.at_line_start = false;

        let mut chunk_start = self.offset;
        while self.offset < self.source.len() {
            let remaining = &self.source[self.offset..];
            if remaining.starts_with(delim) {
                if chunk_start < self.offset {
                    let text = &self.source[chunk_start..self.offset];
                    let kind = if is_f_string {
                        TokenKind::FStringMiddle(text)
                    } else {
                        TokenKind::TStringMiddle(text)
                    };
                    self.emit(kind, text, chunk_start, self.offset);
                }
                let end_text = &self.source[self.offset..self.offset + delim.len()];
                let end_kind = if is_f_string {
                    TokenKind::FStringEnd(end_text)
                } else {
                    TokenKind::TStringEnd(end_text)
                };
                self.emit(end_kind, end_text, self.offset, self.offset + delim.len());
                self.offset += delim.len();
                self.column += end_text.chars().count();
                self.at_line_start = false;
                return true;
            }

            if remaining.starts_with("{{") || remaining.starts_with("}}") {
                if chunk_start < self.offset {
                    let text = &self.source[chunk_start..self.offset];
                    let kind = if is_f_string {
                        TokenKind::FStringMiddle(text)
                    } else {
                        TokenKind::TStringMiddle(text)
                    };
                    self.emit(kind, text, chunk_start, self.offset);
                }

                let literal = if remaining.starts_with("{{") {
                    "{{"
                } else {
                    "}}"
                };
                let literal_text = &self.source[self.offset..self.offset + literal.len()];
                let literal_kind = if is_f_string {
                    TokenKind::FStringMiddle(literal_text)
                } else {
                    TokenKind::TStringMiddle(literal_text)
                };
                self.emit(
                    literal_kind,
                    literal_text,
                    self.offset,
                    self.offset + literal.len(),
                );
                self.offset += literal.len();
                self.column += literal.chars().count();
                chunk_start = self.offset;
                continue;
            }

            if remaining.starts_with('{') {
                if chunk_start < self.offset {
                    let text = &self.source[chunk_start..self.offset];
                    let kind = if is_f_string {
                        TokenKind::FStringMiddle(text)
                    } else {
                        TokenKind::TStringMiddle(text)
                    };
                    self.emit(kind, text, chunk_start, self.offset);
                }

                let brace_text = &self.source[self.offset..self.offset + 1];
                self.emit(
                    TokenKind::Punctuation(brace_text),
                    brace_text,
                    self.offset,
                    self.offset + 1,
                );
                self.offset += 1;
                self.column += 1;
                self.bracket_stack.push('{');

                let mut brace_depth = 1usize;
                while self.offset < self.source.len() {
                    let remaining = &self.source[self.offset..];
                    if remaining.starts_with('}') {
                        if brace_depth == 1 {
                            break;
                        }
                        brace_depth -= 1;
                        self.step();
                        continue;
                    }
                    if remaining.starts_with('{') {
                        brace_depth += 1;
                        self.step();
                        continue;
                    }
                    self.step();
                }

                if self.offset >= self.source.len() {
                    let start = self.offset.saturating_sub(1);
                    let span = self.span_for(start, self.source.len());
                    self.diagnostics.push(Diagnostic {
                        message: format!(
                            "unterminated {} literal",
                            if is_f_string { "f-string" } else { "t-string" }
                        ),
                        span,
                        offending: self.source[start..].to_string(),
                    });
                    return false;
                }

                let closing_brace_text = &self.source[self.offset..self.offset + 1];
                if self.bracket_stack.last() == Some(&'{') {
                    self.bracket_stack.pop();
                }
                self.emit(
                    TokenKind::Punctuation(closing_brace_text),
                    closing_brace_text,
                    self.offset,
                    self.offset + 1,
                );
                self.offset += 1;
                self.column += 1;
                chunk_start = self.offset;
                continue;
            }

            let ch = remaining.chars().next().unwrap();
            self.offset += ch.len_utf8();
            self.column += ch.len_utf8();
        }

        if chunk_start < self.source.len() {
            let text = &self.source[chunk_start..];
            let kind = if is_f_string {
                TokenKind::FStringMiddle(text)
            } else {
                TokenKind::TStringMiddle(text)
            };
            self.emit(kind, text, chunk_start, self.source.len());
        }

        let start = self.offset.saturating_sub(1);
        let span = self.span_for(start, self.source.len());
        self.diagnostics.push(Diagnostic {
            message: format!(
                "unterminated {} literal",
                if is_f_string { "f-string" } else { "t-string" }
            ),
            span,
            offending: self.source[start..].to_string(),
        });

        false
    }

    fn scan_string_literal(&self) -> Option<(usize, &'a str, TokenKind<'a>)> {
        let rest = &self.source[self.offset..];
        let mut prefix_len = 0usize;
        while prefix_len < rest.len() {
            let ch = rest.as_bytes()[prefix_len] as char;
            if matches!(ch, 'r' | 'R' | 'u' | 'U' | 'b' | 'B' | 'f' | 'F') {
                prefix_len += ch.len_utf8();
                continue;
            }
            break;
        }

        let tail = &rest[prefix_len..];
        if tail.is_empty() {
            return None;
        }

        let quote = tail.chars().next()?;
        if quote != '\'' && quote != '"' {
            return None;
        }

        let is_triple = tail.starts_with("\"\"\"") || tail.starts_with("'''");
        let quote_len = if is_triple { 3 } else { 1 };
        let delim = if is_triple {
            format!("{}{}{}", quote, quote, quote)
        } else {
            quote.to_string()
        };
        let mut escaped = false;
        let mut i = self.offset + prefix_len + quote_len;

        while i < self.source.len() {
            let slice = &self.source[i..];
            if escaped {
                escaped = false;
                let next_char = slice.chars().next().unwrap();
                i += next_char.len_utf8();
                continue;
            }
            if self.source[i..].starts_with('\\') {
                escaped = true;
                i += '\\'.len_utf8();
                continue;
            }
            if slice.starts_with(&delim) {
                let end = i + delim.len();
                let text = &self.source[self.offset..end];
                return Some((end, text, TokenKind::String(text)));
            }
            let next_char = slice.chars().next().unwrap();
            i += next_char.len_utf8();
        }

        None
    }

    fn scan_number_literal(&self) -> Option<(usize, &'a str)> {
        let rest = &self.source[self.offset..];
        let mut i = 0usize;
        let bytes = rest.as_bytes();

        if bytes.get(i) == Some(&b'.') {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i > 1 {
                while i < bytes.len() && (bytes[i] as char).is_ascii_alphabetic() {
                    i += 1;
                }
                let text = &rest[..i];
                return Some((self.offset + i, text));
            }
            return None;
        }

        if bytes.get(i) == Some(&b'0') && i + 1 < bytes.len() {
            let second = bytes[i + 1] as char;
            match second.to_ascii_lowercase() {
                'x' => {
                    i += 2;
                    while i < bytes.len()
                        && (((bytes[i] as char).is_ascii_hexdigit()) || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    return Some((self.offset + i, &rest[..i]));
                }
                'b' => {
                    i += 2;
                    while i < bytes.len() && matches!(bytes[i] as char, '0' | '1' | '_') {
                        i += 1;
                    }
                    return Some((self.offset + i, &rest[..i]));
                }
                'o' => {
                    i += 2;
                    while i < bytes.len() && matches!(bytes[i] as char, '0'..='7' | '_') {
                        i += 1;
                    }
                    return Some((self.offset + i, &rest[..i]));
                }
                _ => {}
            }
        }

        while i < bytes.len() && (((bytes[i] as char).is_ascii_digit()) || bytes[i] == b'_') {
            i += 1;
        }

        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            while i < bytes.len() && (((bytes[i] as char).is_ascii_digit()) || bytes[i] == b'_') {
                i += 1;
            }
        }

        if i < bytes.len() && matches!(bytes[i] as char, 'e' | 'E') {
            let mut j = i + 1;
            if j < bytes.len() && matches!(bytes[j] as char, '+' | '-') {
                j += 1;
            }
            while j < bytes.len() && (((bytes[j] as char).is_ascii_digit()) || bytes[j] == b'_') {
                j += 1;
            }
            i = j;
        }

        if i < bytes.len() && matches!(bytes[i] as char, 'j' | 'J') {
            i += 1;
        }

        if i == 0 {
            return None;
        }

        let text = &rest[..i];
        Some((self.offset + i, text))
    }

    fn attach_trivia(&mut self, trivia: Trivia<'a>) {
        if self.at_line_start || self.tokens.last().is_none() {
            self.pending_trivia.push(trivia);
        } else {
            self.tokens.last_mut().unwrap().trailing_trivia.push(trivia);
        }
    }

    fn emit_inserted(&mut self, kind: TokenKind<'a>, text: &'a str) {
        let start = self.offset;
        let span = Span {
            start: self.position_at_offset(start),
            end: self.position_at_offset(start),
        };
        let leading_trivia = std::mem::take(&mut self.pending_trivia);
        self.tokens.push(Token {
            kind,
            text,
            span,
            leading_trivia,
            trailing_trivia: Vec::new(),
        });
    }

    fn emit(&mut self, kind: TokenKind<'a>, text: &'a str, start: usize, end: usize) {
        let span = self.span_for(start, end);
        let leading_trivia = std::mem::take(&mut self.pending_trivia);
        self.tokens.push(Token {
            kind,
            text,
            span,
            leading_trivia,
            trailing_trivia: Vec::new(),
        });
    }
}

fn line_ending_after_backslash(rest: &str) -> Option<(usize, &str)> {
    let tail = rest.get(1..)?;
    if tail.starts_with("\r\n") {
        Some((2, &tail[..2]))
    } else if tail.starts_with('\r') || tail.starts_with('\n') {
        Some((1, &tail[..1]))
    } else {
        None
    }
}

fn longest_operator(rest: &str) -> Option<&str> {
    [
        "...", "::", "=>", "->", "**=", "<<=", ">>=", "//=", "**", "==", "!=", "<=", ">=", ":=",
        "<<", ">>", "//", "+=", "-=", "*=", "/=", "%=", "@=", "&=", "|=", "^=", "~=", "+", "-",
        "*", "/", "%", "@", "&", "|", "^", "~", "<", ">", "=", "!", "|", "\\", "\n",
    ]
    .into_iter()
    .find(|&candidate| rest.starts_with(candidate))
}

fn classify_identifier(text: &str) -> TokenKind<'_> {
    match text {
        "False" | "None" | "True" | "and" | "as" | "assert" | "async" | "await" | "break"
        | "class" | "continue" | "def" | "del" | "elif" | "else" | "except" | "finally" | "for"
        | "from" | "global" | "if" | "import" | "in" | "is" | "lambda" | "nonlocal" | "not"
        | "or" | "pass" | "raise" | "return" | "try" | "while" | "with" | "yield" => {
            TokenKind::Keyword(text)
        }
        _ => TokenKind::Identifier(text),
    }
}

fn count_indent(text: &str) -> usize {
    text.chars().fold(0usize, |count, ch| match ch {
        ' ' => count + 1,
        '\t' => count + 4,
        _ => count,
    })
}

fn split_string_prefix(rest: &str) -> Option<(usize, &str)> {
    let mut prefix_len = 0usize;
    while prefix_len < rest.len() {
        let ch = rest.as_bytes()[prefix_len] as char;
        if matches!(
            ch,
            'r' | 'R' | 'u' | 'U' | 'b' | 'B' | 'f' | 'F' | 't' | 'T'
        ) {
            prefix_len += ch.len_utf8();
            continue;
        }
        break;
    }

    let tail = &rest[prefix_len..];
    let first = tail.chars().next()?;
    if !matches!(first, '\'' | '"') {
        return None;
    }

    let delim_len = if tail.starts_with("\"\"\"") || tail.starts_with("'''") {
        3
    } else {
        1
    };

    Some((prefix_len, &tail[..delim_len]))
}

fn starts_with_string_prefix(rest: &str) -> bool {
    split_string_prefix(rest).is_some()
}
