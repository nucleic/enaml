use crate::FormatOptions;
use enaml_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

#[derive(Debug)]
pub(crate) struct TokenPrinter<'a> {
    options: &'a FormatOptions,
    newline: &'static str,
    output: String,
    depth: usize,
    line_start: bool,
    previous: Option<SyntaxKind>,
    previous_unary: bool,
    previous_prefix_star: bool,
    previous_compact_colon: bool,
    inline_suite: bool,
    pending_statement_break: bool,
    previous_string: Option<SyntaxNode>,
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
            output: String::new(),
            depth: 0,
            line_start: true,
            previous: None,
            previous_unary: false,
            previous_prefix_star: false,
            previous_compact_colon: false,
            inline_suite: false,
            pending_statement_break: false,
            previous_string: None,
        }
    }

    pub(crate) fn token(&mut self, token: SyntaxToken) {
        let kind = token.kind();
        match kind {
            SyntaxKind::Eof | SyntaxKind::Whitespace => {}
            SyntaxKind::Indent => self.depth += 1,
            SyntaxKind::Dedent => self.depth = self.depth.saturating_sub(1),
            SyntaxKind::Newline | SyntaxKind::Nl => {
                self.newline();
                self.pending_statement_break = false;
            }
            SyntaxKind::Semicolon => self.pending_statement_break = true,
            SyntaxKind::Comment => self.comment(token.text()),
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
            self.indent();
        } else if self.needs_space(&token) {
            self.output.push(' ');
        }
        self.output.push_str(token.text());
        self.previous_unary = matches!(
            token.kind(),
            SyntaxKind::Plus | SyntaxKind::Minus | SyntaxKind::Tilde
        ) && is_unary_context(&token);
        self.previous_prefix_star = matches!(token.kind(), SyntaxKind::Star | SyntaxKind::StarStar)
            && is_starred_context(&token);
        if token.kind() == SyntaxKind::StarStar
            && token
                .parent_ancestors()
                .any(|node| node.kind() == SyntaxKind::BinaryExpr)
        {
            self.previous_prefix_star = true;
        }
        self.previous_compact_colon = token.kind() == SyntaxKind::Colon
            && token
                .parent_ancestors()
                .any(|node| matches!(node.kind(), SyntaxKind::SliceExpr | SyntaxKind::IndexExpr));
        self.previous_string = string_container(&token);
        self.previous = Some(token.kind());
        self.line_start = false;
    }

    fn comment(&mut self, text: &str) {
        if self.line_start {
            self.indent();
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
        self.previous_string = None;
    }

    fn newline(&mut self) {
        self.trim_line_end();
        self.output.push_str(self.newline);
        if self.inline_suite {
            self.depth = self.depth.saturating_sub(1);
            self.inline_suite = false;
        }
        self.line_start = true;
        self.previous = None;
        self.previous_unary = false;
        self.previous_prefix_star = false;
        self.previous_compact_colon = false;
        self.previous_string = None;
    }

    fn indent(&mut self) {
        let spaces = self
            .depth
            .saturating_mul(self.options.indent_width as usize);
        self.output.extend(std::iter::repeat_n(' ', spaces));
        self.line_start = false;
    }

    fn trim_line_end(&mut self) {
        while self.output.ends_with([' ', '\t']) {
            self.output.pop();
        }
    }

    fn needs_space(&self, token: &SyntaxToken) -> bool {
        let Some(previous) = self.previous else {
            return false;
        };
        let current = token.kind();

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
            return !is_postfix_opening(token);
        }

        if matches!(previous, SyntaxKind::Comma | SyntaxKind::Semicolon) {
            return true;
        }

        if matches!(previous, SyntaxKind::Colon) {
            return !self.previous_compact_colon
                && !matches!(
                    current,
                    SyntaxKind::RParen
                        | SyntaxKind::RBracket
                        | SyntaxKind::RBrace
                        | SyntaxKind::Comma
                );
        }

        if current == SyntaxKind::Equal {
            return !compact_equal(token);
        }

        if previous == SyntaxKind::Equal {
            return !compact_equal_context(token);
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
        ) && is_unary_context(token)
        {
            return false;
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
}

fn compact_equal(token: &SyntaxToken) -> bool {
    token.parent_ancestors().any(|node| {
        matches!(
            node.kind(),
            SyntaxKind::Param
                | SyntaxKind::TemplateParam
                | SyntaxKind::TemplateArg
                | SyntaxKind::CallExpr
                | SyntaxKind::Pragma
        )
    })
}

fn compact_equal_context(token: &SyntaxToken) -> bool {
    compact_equal(token)
        || token
            .parent_ancestors()
            .any(|node| node.kind() == SyntaxKind::DefaultValue)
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
                | SyntaxKind::TemplateParam
                | SyntaxKind::TemplateArg
                | SyntaxKind::CallExpr
                | SyntaxKind::TemplateArgList
                | SyntaxKind::ListExpr
                | SyntaxKind::TupleExpr
                | SyntaxKind::SetExpr
                | SyntaxKind::DictExpr
        )
    )
}

fn is_unary_context(token: &SyntaxToken) -> bool {
    token
        .parent_ancestors()
        .any(|node| node.kind() == SyntaxKind::UnaryExpr)
}

fn is_postfix_opening(token: &SyntaxToken) -> bool {
    token.parent_ancestors().any(|node| {
        matches!(
            node.kind(),
            SyntaxKind::CallExpr
                | SyntaxKind::IndexExpr
                | SyntaxKind::ParamList
                | SyntaxKind::TemplateParamList
                | SyntaxKind::TemplateArgList
                | SyntaxKind::EnamlDef
                | SyntaxKind::DeclFunc
                | SyntaxKind::Pragma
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
