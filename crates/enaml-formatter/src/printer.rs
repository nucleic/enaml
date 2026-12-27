use crate::FormatOptions;
use enaml_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

#[derive(Debug)]
pub(crate) struct TokenPrinter<'a> {
    options: &'a FormatOptions,
    newline: &'static str,
    line_starts: Vec<usize>,
    output: String,
    depth: usize,
    bracket_depth: usize,
    line_start: bool,
    previous: Option<SyntaxKind>,
    previous_unary: bool,
    previous_prefix_star: bool,
    previous_compact_colon: bool,
    previous_compact_equal: bool,
    inline_suite: bool,
    pending_statement_break: bool,
    previous_string: Option<SyntaxNode>,
    previous_decorator: bool,
    decorator_line: bool,
    last_line_was_decorator: bool,
    pending_top_level_definition: bool,
    after_top_level_definition: bool,
}

impl<'a> TokenPrinter<'a> {
    pub(crate) fn new(options: &'a FormatOptions, source: &str) -> Self {
        Self {
            options,
            newline: if source.contains("\r\n") {
                "\r\n"
            } else if source.contains('\r') && !source.contains('\n') {
                "\r"
            } else {
                "\n"
            },
            line_starts: line_starts(source),
            output: String::new(),
            depth: 0,
            bracket_depth: 0,
            line_start: true,
            previous: None,
            previous_unary: false,
            previous_prefix_star: false,
            previous_compact_colon: false,
            previous_compact_equal: false,
            inline_suite: false,
            pending_statement_break: false,
            previous_string: None,
            previous_decorator: false,
            decorator_line: false,
            last_line_was_decorator: false,
            pending_top_level_definition: false,
            after_top_level_definition: false,
        }
    }

    pub(crate) fn token(&mut self, token: SyntaxToken) {
        let kind = token.kind();
        match kind {
            SyntaxKind::Eof | SyntaxKind::Whitespace => {}
            SyntaxKind::Indent => self.depth += 1,
            SyntaxKind::Dedent => {
                self.depth = self.depth.saturating_sub(1);
                if self.depth == 0 && self.pending_top_level_definition {
                    self.pending_top_level_definition = false;
                    self.after_top_level_definition = true;
                }
            }
            SyntaxKind::Newline | SyntaxKind::Nl => {
                self.newline();
                self.pending_statement_break = false;
            }
            SyntaxKind::Semicolon => self.pending_statement_break = true,
            SyntaxKind::Comment => self.comment(token),
            _ => self.semantic_token(token),
        }
    }

    pub(crate) fn finish(mut self) -> String {
        self.trim_line_end();
        if !self.output.is_empty() && !self.output.ends_with(self.newline) {
            self.output.push_str(self.newline);
        }
        self.output
    }

    fn semantic_token(&mut self, token: SyntaxToken) {
        if self.line_start {
            self.separate_top_level_definition(&token);
        }
        if self.previous == Some(SyntaxKind::Colon) && is_inline_suite(&token) {
            self.newline();
            self.depth += 1;
            self.inline_suite = true;
        } else if self.pending_statement_break {
            let continue_inline_suite = self.inline_suite;
            self.newline();
            if continue_inline_suite {
                self.depth += 1;
                self.inline_suite = true;
            }
            self.pending_statement_break = false;
        }
        if self.line_start {
            self.indent_for(token.kind(), token.text_range().start().into());
        } else if self.needs_space(&token) {
            self.output.push(' ');
        }
        if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            && self.previous == Some(SyntaxKind::Comma)
            && self.bracket_depth > 0
            && self.current_line_length() > self.options.line_width as usize
        {
            self.output = self.output.trim_end_matches([' ', '\t']).to_string();
            self.output.push('\n');
            self.output.extend(std::iter::repeat_n(
                ' ',
                (self.depth + 1).saturating_mul(self.options.indent_width as usize),
            ));
        }
        let text = normalized_text(&token);
        self.output.push_str(&text);
        if matches!(
            token.kind(),
            SyntaxKind::LParen | SyntaxKind::LBracket | SyntaxKind::LBrace
        ) {
            self.bracket_depth += 1;
        } else if matches!(
            token.kind(),
            SyntaxKind::RParen | SyntaxKind::RBracket | SyntaxKind::RBrace
        ) {
            self.bracket_depth = self.bracket_depth.saturating_sub(1);
        }
        self.previous_unary = matches!(
            token.kind(),
            SyntaxKind::Plus | SyntaxKind::Minus | SyntaxKind::Tilde
        ) && self.is_unary_token(&token);
        self.previous_prefix_star = matches!(token.kind(), SyntaxKind::Star | SyntaxKind::StarStar)
            && is_starred_context(&token);
        if token.kind() == SyntaxKind::StarStar
            && token
                .parent_ancestors()
                .any(|node| node.kind() == SyntaxKind::BinaryExpr)
        {
            self.previous_prefix_star = true;
        }
        self.previous_compact_colon =
            matches!(token.kind(), SyntaxKind::Colon | SyntaxKind::ColonColon)
                && token.parent_ancestors().any(|node| {
                    matches!(node.kind(), SyntaxKind::SliceExpr | SyntaxKind::IndexExpr)
                });
        self.previous_compact_equal = token.kind() == SyntaxKind::Equal && compact_equal(&token);
        self.previous_string = string_container(&token);
        self.previous_decorator = token.kind() == SyntaxKind::MatMul
            && token
                .parent_ancestors()
                .any(|node| node.kind() == SyntaxKind::Decorator);
        self.decorator_line |= self.previous_decorator;
        if self.depth == 0 && is_top_level_definition(&token) {
            self.pending_top_level_definition = true;
        }
        self.previous = Some(token.kind());
        self.line_start = false;
    }

    fn comment(&mut self, token: SyntaxToken) {
        let text = token.text();
        if self.line_start {
            if self.depth == 0 && self.after_top_level_definition {
                self.ensure_top_level_separation();
            }
            self.indent_for(SyntaxKind::Comment, token.text_range().start().into());
        } else {
            self.trim_line_end();
            if !self.output.ends_with("  ") {
                self.output.push_str("  ");
            }
        }
        self.output.push_str(text);
        self.previous = Some(SyntaxKind::Comment);
        self.line_start = false;
        self.previous_unary = false;
        self.previous_prefix_star = false;
        self.previous_compact_colon = false;
        self.previous_compact_equal = false;
        self.previous_string = None;
        self.previous_decorator = false;
    }

    fn newline(&mut self) {
        self.trim_line_end();
        self.output.push_str(self.newline);
        if self.inline_suite {
            self.depth = self.depth.saturating_sub(1);
            self.inline_suite = false;
            if self.depth == 0 && self.pending_top_level_definition {
                self.pending_top_level_definition = false;
                self.after_top_level_definition = true;
            }
        }
        self.line_start = true;
        self.previous = None;
        self.previous_unary = false;
        self.previous_prefix_star = false;
        self.previous_compact_colon = false;
        self.previous_compact_equal = false;
        self.previous_string = None;
        self.last_line_was_decorator = self.decorator_line;
        self.decorator_line = false;
        self.previous_decorator = false;
    }

    fn indent_for(&mut self, kind: SyntaxKind, offset: u32) {
        let original = self.original_indentation(offset as usize);
        let continuation = usize::from(
            self.bracket_depth > 0
                && !matches!(
                    kind,
                    SyntaxKind::RParen | SyntaxKind::RBracket | SyntaxKind::RBrace
                ),
        );
        let spaces = (self.depth + continuation).saturating_mul(self.options.indent_width as usize);
        let spaces = if kind == SyntaxKind::Comment && original == 0 {
            0
        } else {
            spaces
        };
        self.output.extend(std::iter::repeat_n(' ', spaces));
        self.line_start = false;
    }

    fn original_indentation(&self, offset: usize) -> usize {
        let line = self
            .line_starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        offset.saturating_sub(self.line_starts[line])
    }

    fn separate_top_level_definition(&mut self, token: &SyntaxToken) {
        if self.depth != 0
            || !(is_top_level_definition(token) || self.after_top_level_definition)
            || self.last_line_was_decorator
        {
            return;
        }
        self.ensure_top_level_separation();
    }

    fn ensure_top_level_separation(&mut self) {
        let content_len = self.output.trim_end_matches(['\n', '\r']).len();
        if content_len == 0 {
            return;
        }
        let target = self.newline.len() * 3;
        while self.output.len() - content_len < target {
            self.output.push_str(self.newline);
        }
        self.after_top_level_definition = false;
    }

    fn trim_line_end(&mut self) {
        while self.output.ends_with([' ', '\t']) {
            self.output.pop();
        }
    }

    fn current_line_length(&self) -> usize {
        self.output.rsplit(['\n', '\r']).next().map_or(0, str::len)
    }

    fn needs_space(&self, token: &SyntaxToken) -> bool {
        let Some(previous) = self.previous else {
            return false;
        };
        let current = token.kind();

        if previous == SyntaxKind::MatMul && self.previous_decorator {
            return false;
        }

        if token
            .parent_ancestors()
            .any(|node| node.kind() == SyntaxKind::ImportStmt)
            && matches!(
                (previous, current),
                (SyntaxKind::Keyword, SyntaxKind::Dot | SyntaxKind::Ellipsis)
                    | (SyntaxKind::Dot, SyntaxKind::Keyword)
            )
        {
            return true;
        }

        if (is_string_token(previous) || is_string_token(current))
            && self.previous_string.as_ref() == string_container(token).as_ref()
            && self.previous_string.is_some()
        {
            return false;
        }

        if matches!(
            current,
            SyntaxKind::RParen
                | SyntaxKind::RBracket
                | SyntaxKind::RBrace
                | SyntaxKind::Comma
                | SyntaxKind::Colon
                | SyntaxKind::Dot
        ) {
            return false;
        }

        if matches!(
            previous,
            SyntaxKind::LParen | SyntaxKind::LBracket | SyntaxKind::LBrace | SyntaxKind::Dot
        ) {
            return false;
        }

        if matches!(current, SyntaxKind::LParen | SyntaxKind::LBracket)
            && matches!(
                previous,
                SyntaxKind::Ident
                    | SyntaxKind::Keyword
                    | SyntaxKind::RParen
                    | SyntaxKind::RBracket
                    | SyntaxKind::RBrace
            )
        {
            return !is_postfix_opening(token)
                && !(current == SyntaxKind::LParen
                    && previous == SyntaxKind::Ident
                    && token
                        .parent_ancestors()
                        .any(|node| node.kind() == SyntaxKind::Pattern));
        }

        if matches!(previous, SyntaxKind::Comma | SyntaxKind::Semicolon) {
            return true;
        }

        if matches!(previous, SyntaxKind::Colon | SyntaxKind::ColonColon) {
            return !self.previous_compact_colon
                && !matches!(
                    current,
                    SyntaxKind::RParen
                        | SyntaxKind::RBracket
                        | SyntaxKind::RBrace
                        | SyntaxKind::Comma
                );
        }

        if previous == SyntaxKind::Ellipsis
            && token
                .parent_ancestors()
                .any(|node| node.kind() == SyntaxKind::ImportStmt)
            && current == SyntaxKind::Ident
        {
            return false;
        }

        if current == SyntaxKind::Equal {
            return !compact_equal(token);
        }

        if previous == SyntaxKind::Equal {
            return !self.previous_compact_equal;
        }

        if current == SyntaxKind::Star
            && token
                .parent_ancestors()
                .next()
                .is_some_and(|node| node.kind() == SyntaxKind::ExceptClause)
        {
            return false;
        }

        if current == SyntaxKind::StarStar
            && token
                .parent_ancestors()
                .any(|node| node.kind() == SyntaxKind::BinaryExpr)
        {
            return false;
        }

        if matches!(current, SyntaxKind::Star | SyntaxKind::StarStar) && is_starred_context(token) {
            return matches!(
                previous,
                SyntaxKind::Ident
                    | SyntaxKind::Keyword
                    | SyntaxKind::RParen
                    | SyntaxKind::RBracket
                    | SyntaxKind::RBrace
            );
        }

        if matches!(previous, SyntaxKind::Star | SyntaxKind::StarStar) && self.previous_prefix_star
        {
            return false;
        }

        if matches!(
            current,
            SyntaxKind::Plus | SyntaxKind::Minus | SyntaxKind::Tilde
        ) && self.is_unary_token(token)
        {
            return !self.previous_unary;
        }

        if matches!(
            previous,
            SyntaxKind::Plus | SyntaxKind::Minus | SyntaxKind::Tilde
        ) && self.previous_unary
        {
            return false;
        }

        if matches!(current, SyntaxKind::Bang) {
            return false;
        }

        if is_operator(current) || is_operator(previous) || is_word(previous) || is_word(current) {
            return true;
        }

        false
    }

    fn is_unary_token(&self, token: &SyntaxToken) -> bool {
        if is_unary_context(token) {
            return true;
        }
        token
            .parent_ancestors()
            .any(|node| node.kind() == SyntaxKind::Pattern)
            && !matches!(
                self.previous,
                Some(
                    SyntaxKind::Ident
                        | SyntaxKind::Number
                        | SyntaxKind::String
                        | SyntaxKind::RParen
                        | SyntaxKind::RBracket
                        | SyntaxKind::RBrace
                )
            )
    }
}

fn compact_equal(token: &SyntaxToken) -> bool {
    if let Some(param) = token
        .parent_ancestors()
        .find(|node| node.kind() == SyntaxKind::Param)
    {
        return !param
            .descendants_with_tokens()
            .any(|child| child.kind() == SyntaxKind::Colon);
    }
    if token
        .parent_ancestors()
        .any(|node| node.kind() == SyntaxKind::TypeParam)
    {
        return true;
    }
    let Some(parent) = token.parent() else {
        return false;
    };
    matches!(
        parent.kind(),
        SyntaxKind::TemplateParam
            | SyntaxKind::TemplateArg
            | SyntaxKind::TypeParam
            | SyntaxKind::TypeParamBound
            | SyntaxKind::CallExpr
            | SyntaxKind::PragmaArg
            | SyntaxKind::ClassDef
            | SyntaxKind::Pattern
    )
}

fn is_starred_context(token: &SyntaxToken) -> bool {
    matches!(
        token.parent_ancestors().next().map(|node| node.kind()),
        Some(
            SyntaxKind::StarredExpr
                | SyntaxKind::StarTarget
                | SyntaxKind::VarargParam
                | SyntaxKind::KwargParam
                | SyntaxKind::Param
                | SyntaxKind::ParamList
                | SyntaxKind::TemplateParam
                | SyntaxKind::TemplateArg
                | SyntaxKind::TypeParam
                | SyntaxKind::TypeParamList
                | SyntaxKind::CallExpr
                | SyntaxKind::TemplateArgList
                | SyntaxKind::Pattern
                | SyntaxKind::ClassDef
                | SyntaxKind::LambdaExpr
                | SyntaxKind::ListExpr
                | SyntaxKind::TupleExpr
                | SyntaxKind::SetExpr
                | SyntaxKind::DictExpr
        )
    )
}

fn is_unary_context(token: &SyntaxToken) -> bool {
    token.parent_ancestors().any(|node| {
        matches!(
            node.kind(),
            SyntaxKind::UnaryExpr | SyntaxKind::SignedPatternNumber
        )
    })
}

fn is_postfix_opening(token: &SyntaxToken) -> bool {
    token.parent_ancestors().any(|node| {
        matches!(
            node.kind(),
            SyntaxKind::CallExpr
                | SyntaxKind::IndexExpr
                | SyntaxKind::ParamList
                | SyntaxKind::FunctionDef
                | SyntaxKind::AsyncFunctionDef
                | SyntaxKind::ClassDef
                | SyntaxKind::TypeAliasStmt
                | SyntaxKind::TemplateParamList
                | SyntaxKind::TemplateArgList
                | SyntaxKind::EnamlDef
                | SyntaxKind::DeclFunc
                | SyntaxKind::Pragma
                | SyntaxKind::ClassPattern
        )
    })
}

fn string_container(token: &SyntaxToken) -> Option<SyntaxNode> {
    token
        .parent_ancestors()
        .find(|node| matches!(node.kind(), SyntaxKind::FString | SyntaxKind::TString))
}

fn is_string_token(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::FStringStart
            | SyntaxKind::FStringMiddle
            | SyntaxKind::FStringEnd
            | SyntaxKind::TStringStart
            | SyntaxKind::TStringMiddle
            | SyntaxKind::TStringEnd
    )
}

fn line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (offset, byte) in source.bytes().enumerate() {
        if byte == b'\n' || (byte == b'\r' && source.as_bytes().get(offset + 1) != Some(&b'\n')) {
            starts.push(offset + 1);
        }
    }
    starts
}

fn normalized_text(token: &SyntaxToken) -> String {
    let text = token.text();
    match token.kind() {
        SyntaxKind::String => normalize_plain_string(text),
        SyntaxKind::FStringStart
        | SyntaxKind::TStringStart
        | SyntaxKind::FStringEnd
        | SyntaxKind::TStringEnd
            if normalize_string_quotes(token) =>
        {
            text.strip_suffix('\'')
                .map_or_else(|| text.to_string(), |prefix| format!("{prefix}\""))
        }
        _ => text.to_string(),
    }
}

fn normalize_plain_string(text: &str) -> String {
    let Some(quote_offset) = text.find(['\'', '"']) else {
        return text.to_string();
    };
    let (prefix, quoted) = text.split_at(quote_offset);
    if !quoted.starts_with('\'') || quoted.starts_with("'''") || quoted.contains('"') {
        return text.to_string();
    }
    let prefix = if prefix.eq_ignore_ascii_case("u") {
        ""
    } else {
        prefix
    };
    format!("{prefix}\"{}\"", &quoted[1..quoted.len() - 1])
}

fn normalize_string_quotes(token: &SyntaxToken) -> bool {
    if !token.text().ends_with('\'') || token.text().ends_with("'''") {
        return false;
    }
    !string_container(token)
        .map(|node| node.text().to_string().contains('"'))
        .unwrap_or(true)
}

fn is_top_level_definition(token: &SyntaxToken) -> bool {
    let is_decorator = token.kind() == SyntaxKind::MatMul
        && token
            .parent_ancestors()
            .any(|node| node.kind() == SyntaxKind::Decorator);
    is_decorator
        || matches!(
            token.text(),
            "def" | "async" | "class" | "enamldef" | "template"
        ) && token.parent_ancestors().all(|node| {
            !matches!(
                node.kind(),
                SyntaxKind::Suite | SyntaxKind::EnamlDefBody | SyntaxKind::TemplateBody
            )
        })
}

fn is_inline_suite(token: &SyntaxToken) -> bool {
    token
        .parent_ancestors()
        .any(|node| node.kind() == SyntaxKind::Suite)
}

fn is_word(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Ident
            | SyntaxKind::Keyword
            | SyntaxKind::TrueKw
            | SyntaxKind::FalseKw
            | SyntaxKind::NoneKw
            | SyntaxKind::Number
            | SyntaxKind::String
            | SyntaxKind::FStringStart
            | SyntaxKind::FStringMiddle
            | SyntaxKind::FStringEnd
            | SyntaxKind::TStringStart
            | SyntaxKind::TStringMiddle
            | SyntaxKind::TStringEnd
    )
}

fn is_operator(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Equal
            | SyntaxKind::EqualEqual
            | SyntaxKind::NotEqual
            | SyntaxKind::Less
            | SyntaxKind::LessEqual
            | SyntaxKind::Greater
            | SyntaxKind::GreaterEqual
            | SyntaxKind::Walrus
            | SyntaxKind::Plus
            | SyntaxKind::Minus
            | SyntaxKind::Star
            | SyntaxKind::StarStar
            | SyntaxKind::Slash
            | SyntaxKind::SlashSlash
            | SyntaxKind::Percent
            | SyntaxKind::MatMul
            | SyntaxKind::Tilde
            | SyntaxKind::LShift
            | SyntaxKind::RShift
            | SyntaxKind::Amp
            | SyntaxKind::Pipe
            | SyntaxKind::Caret
            | SyntaxKind::LShiftEqual
            | SyntaxKind::RShiftEqual
            | SyntaxKind::StarStarEqual
            | SyntaxKind::SlashEqual
            | SyntaxKind::SlashSlashEqual
            | SyntaxKind::PercentEqual
            | SyntaxKind::PlusEqual
            | SyntaxKind::MinusEqual
            | SyntaxKind::StarEqual
            | SyntaxKind::MatMulEqual
            | SyntaxKind::AmpEqual
            | SyntaxKind::PipeEqual
            | SyntaxKind::CaretEqual
            | SyntaxKind::ColonColon
            | SyntaxKind::FatArrow
            | SyntaxKind::Arrow
    )
}
