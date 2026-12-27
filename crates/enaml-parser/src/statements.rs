use super::Parser;
use crate::{current_span, current_text};
use enaml_lexer::{Position, Span, TokenKind};
use enaml_syntax::SyntaxKind;

impl<'a> Parser<'a> {
    pub(super) fn parse_module_items(&mut self) {
        self.start_node(SyntaxKind::ModuleItemList);
        let mut guard = 0usize;

        while !matches!(self.current_kind(), Some(SyntaxKind::Eof) | None) {
            guard += 1;
            if guard > self.lex.tokens.len() * 4 + 16 {
                self.error(
                    "parser progress guard exceeded",
                    super::current_span(self.current()),
                    super::current_text(self.current()),
                );
                break;
            }

            match self.current_kind() {
                Some(SyntaxKind::Newline)
                | Some(SyntaxKind::Nl)
                | Some(SyntaxKind::Indent)
                | Some(SyntaxKind::Dedent) => self.bump(),
                _ => {
                    let before = self.index;
                    self.parse_module_item();
                    if self.index == before {
                        self.recover_to_sync();
                    }
                }
            }
        }
        self.finish_node();
    }

    pub(super) fn parse_module_item(&mut self) {
        if let Some(text) = self.soft_keyword_text() {
            match text {
                "enamldef" => {
                    self.parse_enamldef();
                    return;
                }
                "template" => {
                    self.parse_template();
                    return;
                }
                "pragma" => {
                    self.parse_pragma();
                    return;
                }
                _ => {}
            }
        }
        self.parse_statement();
    }

    pub(super) fn parse_statement(&mut self) {
        if matches!(self.current_kind(), Some(SyntaxKind::MatMul)) {
            self.parse_decorators();
        }
        if let Some(text) = self.word_text() {
            match text {
                "if" => {
                    self.parse_if_stmt();
                    return;
                }
                "while" => {
                    self.parse_while_stmt();
                    return;
                }
                "for" => {
                    self.parse_for_stmt(false);
                    return;
                }
                "def" => {
                    self.parse_function_def(false);
                    return;
                }
                "class" => {
                    self.parse_class_def();
                    return;
                }
                "with" => {
                    self.parse_with_stmt(false);
                    return;
                }
                "try" => {
                    self.parse_try_stmt();
                    return;
                }
                "match" => {
                    let next_is_assignment =
                        self.lex.tokens.get(self.index + 1).is_some_and(|token| {
                            matches!(
                                token.kind,
                                TokenKind::Operator(
                                    "=" | "+="
                                        | "-="
                                        | "*="
                                        | "/="
                                        | "//="
                                        | "%="
                                        | "@="
                                        | "&="
                                        | "|="
                                        | "^="
                                        | "<<="
                                        | ">>="
                                        | "**="
                                ) | TokenKind::Punctuation(":")
                            )
                        });
                    if !next_is_assignment {
                        self.parse_match_stmt();
                        return;
                    }
                }
                "async" => {
                    self.parse_async_stmt();
                    return;
                }
                _ => {}
            }
        }
        self.parse_simple_stmt();
    }

    fn parse_simple_stmt(&mut self) {
        self.start_node(SyntaxKind::SimpleStmtList);
        loop {
            let before = self.index;
            self.parse_simple_stmt_one();
            if self.index == before {
                self.recover_to_sync();
            }

            if matches!(self.current_kind(), Some(SyntaxKind::Semicolon)) {
                self.bump();
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Newline | SyntaxKind::Nl) | Some(SyntaxKind::Eof)
                ) {
                    break;
                }
                continue;
            }
            break;
        }
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Newline | SyntaxKind::Nl)
        ) {
            self.bump();
        }
        self.finish_node();
    }

    fn parse_simple_stmt_one(&mut self) {
        if let Some(text) = self.word_text() {
            match text {
                "pass" => {
                    self.start_node(SyntaxKind::PassStmt);
                    self.bump();
                    self.finish_node();
                    return;
                }
                "break" => {
                    self.start_node(SyntaxKind::BreakStmt);
                    self.bump();
                    self.finish_node();
                    return;
                }
                "continue" => {
                    self.start_node(SyntaxKind::ContinueStmt);
                    self.bump();
                    self.finish_node();
                    return;
                }
                "return" => {
                    self.start_node(SyntaxKind::ReturnStmt);
                    self.bump();
                    if !matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Newline)
                            | Some(SyntaxKind::Semicolon)
                            | Some(SyntaxKind::Eof)
                    ) {
                        let _ = self.parse_expression_list();
                    }
                    self.finish_node();
                    return;
                }
                "raise" => {
                    self.start_node(SyntaxKind::RaiseStmt);
                    self.bump();
                    if !matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Newline)
                            | Some(SyntaxKind::Semicolon)
                            | Some(SyntaxKind::Eof)
                    ) {
                        let _ = self.parse_expression(0);
                        if self.keyword_text() == Some("from") {
                            self.bump();
                            let _ = self.parse_expression(0);
                        }
                    }
                    self.finish_node();
                    return;
                }
                "assert" => {
                    self.start_node(SyntaxKind::AssertStmt);
                    self.bump();
                    let _ = self.parse_expression(0);
                    if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                        self.bump();
                        let _ = self.parse_expression(0);
                    }
                    self.finish_node();
                    return;
                }
                "global" | "nonlocal" => {
                    let kind = if text == "global" {
                        SyntaxKind::GlobalStmt
                    } else {
                        SyntaxKind::NonlocalStmt
                    };
                    self.start_node(kind);
                    self.bump();
                    loop {
                        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                            self.bump();
                        } else {
                            break;
                        }
                        if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    self.finish_node();
                    return;
                }
                "del" => {
                    self.start_node(SyntaxKind::DelStmt);
                    self.bump();
                    let checkpoint = self.builder.checkpoint();
                    loop {
                        if matches!(
                            self.current_kind(),
                            Some(SyntaxKind::Newline | SyntaxKind::Semicolon | SyntaxKind::Eof)
                        ) {
                            break;
                        }
                        let target_checkpoint = self.builder.checkpoint();
                        let _ = self.parse_expression(0);
                        self.start_node_at(target_checkpoint, SyntaxKind::Target);
                        self.finish_node();
                        if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    self.start_node_at(checkpoint, SyntaxKind::TargetList);
                    self.finish_node();
                    self.finish_node();
                    return;
                }
                "yield" => {
                    self.start_node(SyntaxKind::YieldStmt);
                    self.bump();
                    if self.current().is_some_and(|token| token.text == "from") {
                        self.start_node(SyntaxKind::YieldFromExpr);
                        self.bump();
                        if !self.parse_expression(0) {
                            self.error(
                                "expected expression after yield from",
                                super::current_span(self.current()),
                                super::current_text(self.current()),
                            );
                        }
                        self.finish_node();
                    } else if !matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Newline)
                            | Some(SyntaxKind::Semicolon)
                            | Some(SyntaxKind::Eof)
                    ) {
                        let _ = self.parse_expression_list();
                    }
                    self.finish_node();
                    return;
                }
                "type" => {
                    self.start_node(SyntaxKind::TypeAliasStmt);
                    self.bump();
                    if matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                    ) {
                        self.start_node(SyntaxKind::NameExpr);
                        self.bump();
                        self.finish_node();
                    }
                    if matches!(self.current_kind(), Some(SyntaxKind::LBracket)) {
                        self.parse_type_parameters();
                    }
                    if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
                        self.bump();
                        let _ = self.parse_expression(0);
                    }
                    self.finish_node();
                    return;
                }
                "import" | "from" => {
                    self.parse_import_stmt();
                    return;
                }
                "lazy" => {
                    if self.looks_like_lazy_import() {
                        self.parse_import_stmt();
                    } else {
                        self.parse_assignment_or_expression();
                    }
                    return;
                }
                _ => {}
            }
        }
        self.parse_assignment_or_expression();
    }

    fn assignment_target_has_comma(&self) -> bool {
        if self.keyword_text_at_current() == Some("lambda") {
            return false;
        }
        let mut round_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut brace_depth = 0usize;
        for token in &self.lex.tokens[self.index..] {
            match token.kind {
                TokenKind::Punctuation("(") => round_depth += 1,
                TokenKind::Punctuation(")") => round_depth = round_depth.saturating_sub(1),
                TokenKind::Punctuation("[") => bracket_depth += 1,
                TokenKind::Punctuation("]") => bracket_depth = bracket_depth.saturating_sub(1),
                TokenKind::Punctuation("{") => brace_depth += 1,
                TokenKind::Punctuation("}") => brace_depth = brace_depth.saturating_sub(1),
                TokenKind::Punctuation(",")
                    if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 =>
                {
                    return true;
                }
                TokenKind::Keyword("in") | TokenKind::Identifier("in")
                    if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 =>
                {
                    break;
                }
                TokenKind::Punctuation(":")
                | TokenKind::Operator("=")
                | TokenKind::Operator("+=")
                | TokenKind::Operator("-=")
                | TokenKind::Operator("*=")
                | TokenKind::Operator("/=")
                | TokenKind::Operator("//=")
                | TokenKind::Operator("%=")
                | TokenKind::Operator("@=")
                | TokenKind::Operator("&=")
                | TokenKind::Operator("|=")
                | TokenKind::Operator("^=")
                | TokenKind::Operator("<<=")
                | TokenKind::Operator(">>=")
                | TokenKind::Operator("**=") => break,
                TokenKind::Newline => break,
                _ => {}
            }
        }
        false
    }

    fn assignment_target_is_parenthesized_tuple(&self) -> bool {
        if !matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            return false;
        }
        let mut round_depth = 0usize;
        for token in &self.lex.tokens[self.index..] {
            match token.kind {
                TokenKind::Punctuation("(") => round_depth += 1,
                TokenKind::Punctuation(")") if round_depth > 0 => {
                    round_depth -= 1;
                    if round_depth == 0 {
                        break;
                    }
                }
                TokenKind::Punctuation(",") if round_depth == 1 => return true,
                TokenKind::Newline | TokenKind::Eof => break,
                _ => {}
            }
        }
        false
    }

    fn assignment_target_followed_by_assignment_operator(&self) -> bool {
        let mut round_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut brace_depth = 0usize;
        for token in &self.lex.tokens[self.index..] {
            match token.kind {
                TokenKind::Punctuation("(") => round_depth += 1,
                TokenKind::Punctuation(")") if round_depth > 0 => round_depth -= 1,
                TokenKind::Punctuation("[") => bracket_depth += 1,
                TokenKind::Punctuation("]") if bracket_depth > 0 => bracket_depth -= 1,
                TokenKind::Punctuation("{") => brace_depth += 1,
                TokenKind::Punctuation("}") if brace_depth > 0 => brace_depth -= 1,
                TokenKind::Punctuation(":")
                    if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 =>
                {
                    return true;
                }
                TokenKind::Operator(
                    "=" | "+=" | "-=" | "*=" | "/=" | "//=" | "%=" | "@=" | "&=" | "|=" | "^="
                    | "<<=" | ">>=" | "**=",
                ) if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 => {
                    return true;
                }
                TokenKind::Newline | TokenKind::Eof => break,
                _ => {}
            }
        }
        false
    }

    fn parse_assignment_target_sequence(&mut self, checkpoint: rowan::Checkpoint) {
        loop {
            let before = self.index;
            let _ = self.parse_expression(0);
            if self.index == before {
                self.bump();
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                continue;
            }
            break;
        }
        self.start_node_at(checkpoint, SyntaxKind::TupleExpr);
        self.finish_node();
        self.start_node_at(checkpoint, SyntaxKind::Target);
        self.finish_node();
        self.start_node_at(checkpoint, SyntaxKind::TargetList);
        self.finish_node();
    }

    fn parse_assignment_or_expression(&mut self) {
        let checkpoint = self.builder.checkpoint();
        let tuple_target = (self.assignment_target_has_comma()
            || self.assignment_target_is_parenthesized_tuple())
            && self.assignment_target_followed_by_assignment_operator();
        if tuple_target {
            self.parse_assignment_target_sequence(checkpoint);
        } else if !self.parse_expression(0) {
            self.start_node_at(checkpoint, SyntaxKind::ErrorNode);
            if !matches!(
                self.current_kind(),
                Some(SyntaxKind::Newline) | Some(SyntaxKind::Semicolon) | Some(SyntaxKind::Eof)
            ) {
                self.bump();
            }
            self.finish_node();
            return;
        }

        if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
            if !tuple_target {
                self.start_node_at(checkpoint, SyntaxKind::Target);
                self.finish_node();
            }
            self.start_node_at(checkpoint, SyntaxKind::AssignStmt);
            self.bump();
            loop {
                let value_checkpoint = self.builder.checkpoint();
                let _ = self.parse_expression_list();
                if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
                    self.start_node_at(value_checkpoint, SyntaxKind::Target);
                    self.finish_node();
                    self.bump();
                } else {
                    break;
                }
            }
            self.finish_node();
        } else if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
            self.start_node_at(checkpoint, SyntaxKind::Target);
            self.finish_node();
            self.start_node_at(checkpoint, SyntaxKind::AnnAssignStmt);
            self.bump();
            let _ = self.parse_expression(0);
            if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
                self.bump();
                let _ = self.parse_expression_list();
            }
            self.finish_node();
        } else if matches!(
            self.current_kind(),
            Some(
                SyntaxKind::PlusEqual
                    | SyntaxKind::MinusEqual
                    | SyntaxKind::StarEqual
                    | SyntaxKind::SlashEqual
                    | SyntaxKind::SlashSlashEqual
                    | SyntaxKind::PercentEqual
                    | SyntaxKind::MatMulEqual
                    | SyntaxKind::AmpEqual
                    | SyntaxKind::PipeEqual
                    | SyntaxKind::CaretEqual
                    | SyntaxKind::LShiftEqual
                    | SyntaxKind::RShiftEqual
                    | SyntaxKind::StarStarEqual
            )
        ) {
            self.start_node_at(checkpoint, SyntaxKind::Target);
            self.finish_node();
            self.start_node_at(checkpoint, SyntaxKind::AugAssignStmt);
            self.bump();
            let _ = self.parse_expression(0);
            self.finish_node();
        } else {
            self.start_node_at(checkpoint, SyntaxKind::ExprStmt);
            self.finish_node();
        }
    }

    fn parse_import_stmt(&mut self) {
        self.start_node(SyntaxKind::ImportStmt);
        if self.keyword_text() == Some("lazy") {
            self.bump();
        }
        let is_from_import = self
            .lex
            .tokens
            .get(self.index)
            .is_some_and(|token| token.text == "from");
        let trailing_comma = is_from_import
            && self.lex.tokens[self.index..].windows(2).any(|window| {
                matches!(window[0].kind, TokenKind::Punctuation(","))
                    && matches!(window[1].kind, TokenKind::Newline | TokenKind::Eof)
            });
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Keyword) | Some(SyntaxKind::Ident)
        ) {
            self.bump();
        }

        loop {
            if matches!(
                self.current_kind(),
                Some(SyntaxKind::Ident)
                    | Some(SyntaxKind::Dot)
                    | Some(SyntaxKind::Ellipsis)
                    | Some(SyntaxKind::Star)
                    | Some(SyntaxKind::Keyword)
                    | Some(SyntaxKind::Comma)
                    | Some(SyntaxKind::LParen)
                    | Some(SyntaxKind::RParen)
            ) {
                self.bump();
            } else {
                break;
            }
        }
        if trailing_comma {
            let span = current_span(self.current());
            let span = Span {
                start: span.start,
                end: Position {
                    line: span.start.line,
                    column: span.start.column + 1,
                    offset: span.start.offset + 1,
                },
            };
            self.error(
                "trailing comma not allowed without surrounding parentheses",
                span,
                current_text(self.current()),
            );
        }
        self.finish_node();
    }

    fn parse_if_stmt(&mut self) {
        self.start_node(SyntaxKind::IfStmt);
        self.bump();
        let _ = self.parse_expression(0);
        self.expect(SyntaxKind::Colon, "expected ':' after if condition");
        self.parse_suite();
        while self.keyword_text() == Some("elif") {
            self.start_node(SyntaxKind::ElifClause);
            self.bump();
            let _ = self.parse_expression(0);
            self.expect(SyntaxKind::Colon, "expected ':' after elif condition");
            self.parse_suite();
            self.finish_node();
        }
        if self.keyword_text() == Some("else") {
            self.start_node(SyntaxKind::ElseClause);
            self.bump();
            self.expect(SyntaxKind::Colon, "expected ':' after else");
            self.parse_suite();
            self.finish_node();
        }
        self.finish_node();
    }

    fn parse_while_stmt(&mut self) {
        self.start_node(SyntaxKind::WhileStmt);
        self.bump();
        let _ = self.parse_expression(0);
        self.expect(SyntaxKind::Colon, "expected ':' after while condition");
        self.parse_suite();
        if self.keyword_text() == Some("else") {
            self.start_node(SyntaxKind::ElseClause);
            self.bump();
            self.expect(SyntaxKind::Colon, "expected ':' after else");
            self.parse_suite();
            self.finish_node();
        }
        self.finish_node();
    }

    fn parse_for_stmt(&mut self, async_loop: bool) {
        self.start_node(if async_loop {
            SyntaxKind::AsyncForStmt
        } else {
            SyntaxKind::ForStmt
        });
        self.bump();
        if async_loop {
            self.bump();
        }
        let checkpoint = self.builder.checkpoint();
        if self.assignment_target_has_comma() || self.assignment_target_is_parenthesized_tuple() {
            loop {
                if self.word_text() == Some("in") {
                    break;
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Star)) {
                    self.start_node(SyntaxKind::StarredExpr);
                    self.bump();
                    if !self.parse_primary() {
                        self.error(
                            "expected starred for target",
                            super::current_span(self.current()),
                            super::current_text(self.current()),
                        );
                    }
                    self.finish_node();
                } else if !self.parse_primary() {
                    break;
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    self.bump();
                    continue;
                }
                break;
            }
            self.start_node_at(checkpoint, SyntaxKind::TupleExpr);
            self.finish_node();
            self.start_node_at(checkpoint, SyntaxKind::Target);
            self.finish_node();
            self.start_node_at(checkpoint, SyntaxKind::TargetList);
            self.finish_node();
        } else {
            let _ = self.parse_primary();
        }
        if self.word_text() == Some("in") {
            self.bump();
            let _ = self.parse_expression(0);
        }
        self.expect(SyntaxKind::Colon, "expected ':' after for header");
        self.parse_suite();
        if self.keyword_text() == Some("else") {
            self.start_node(SyntaxKind::ElseClause);
            self.bump();
            self.expect(SyntaxKind::Colon, "expected ':' after else");
            self.parse_suite();
            self.finish_node();
        }
        self.finish_node();
    }

    fn parse_function_def(&mut self, async_function: bool) {
        self.start_node(if async_function {
            SyntaxKind::AsyncFunctionDef
        } else {
            SyntaxKind::FunctionDef
        });
        if async_function {
            self.bump();
            if self.keyword_text() == Some("def") {
                self.bump();
            }
        } else {
            self.bump();
        }
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Ident) | Some(SyntaxKind::Keyword)
        ) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LBracket)) {
            self.parse_type_parameters();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.start_node(SyntaxKind::ParamList);
            self.parse_call_parameters();
            self.finish_node();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Arrow)) {
            self.bump();
            let _ = self.parse_expression(0);
        }
        self.expect(SyntaxKind::Colon, "expected ':' after function header");
        self.parse_suite();
        self.finish_node();
    }

    fn parse_async_stmt(&mut self) {
        let next_word = self.lex.tokens[self.index + 1..]
            .iter()
            .find(|token| matches!(token.kind, TokenKind::Keyword(_) | TokenKind::Identifier(_)))
            .and_then(|token| match token.kind {
                TokenKind::Keyword(text) => Some(text),
                TokenKind::Identifier(text) => Some(text),
                _ => None,
            });
        match next_word {
            Some("def") => self.parse_function_def(true),
            Some("for") => self.parse_for_stmt(true),
            Some("with") => self.parse_with_stmt(true),
            _ => {
                self.bump();
                self.parse_simple_stmt();
            }
        }
    }

    fn parse_type_parameters(&mut self) {
        self.start_node(SyntaxKind::TypeParamList);
        self.bump();
        loop {
            if matches!(
                self.current_kind(),
                Some(SyntaxKind::RBracket | SyntaxKind::Newline | SyntaxKind::Eof)
            ) {
                break;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                continue;
            }
            self.start_node(SyntaxKind::TypeParam);
            if matches!(
                self.current_kind(),
                Some(SyntaxKind::Star | SyntaxKind::StarStar)
            ) {
                self.bump();
            }
            if matches!(
                self.current_kind(),
                Some(SyntaxKind::Ident | SyntaxKind::Keyword)
            ) {
                self.bump();
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                self.start_node(SyntaxKind::TypeParamBound);
                self.bump();
                let _ = self.parse_expression(0);
                self.finish_node();
            }
            self.finish_node();
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(SyntaxKind::RBracket, "expected ']' after type parameters");
        self.finish_node();
    }

    fn parse_decorators(&mut self) {
        self.start_node(SyntaxKind::DecoratorList);
        let mut guard = 0usize;
        while matches!(self.current_kind(), Some(SyntaxKind::MatMul)) {
            guard += 1;
            if guard > self.lex.tokens.len() + 16 {
                break;
            }
            self.start_node(SyntaxKind::Decorator);
            self.bump();
            let _ = self.parse_expression(0);
            if matches!(
                self.current_kind(),
                Some(SyntaxKind::Newline | SyntaxKind::Nl)
            ) {
                self.bump();
            }
            self.finish_node();
        }
        self.finish_node();
    }

    fn parse_class_def(&mut self) {
        self.start_node(SyntaxKind::ClassDef);
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LBracket)) {
            self.parse_type_parameters();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.parse_call_arguments();
        }
        self.expect(SyntaxKind::Colon, "expected ':' after class header");
        self.parse_suite();
        self.finish_node();
    }

    fn parse_with_stmt(&mut self, async_with: bool) {
        self.start_node(if async_with {
            SyntaxKind::AsyncWithStmt
        } else {
            SyntaxKind::WithStmt
        });
        self.bump();
        if async_with && matches!(self.current_kind(), Some(SyntaxKind::Keyword)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.bump();
            loop {
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::RParen | SyntaxKind::Newline | SyntaxKind::Eof)
                ) {
                    break;
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    self.bump();
                    continue;
                }
                self.start_node(SyntaxKind::WithItem);
                let _ = self.parse_expression(0);
                if self.word_text() == Some("as") {
                    self.bump();
                    let checkpoint = self.builder.checkpoint();
                    let _ = self.parse_expression(0);
                    self.start_node_at(checkpoint, SyntaxKind::Target);
                    self.finish_node();
                }
                self.finish_node();
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    self.bump();
                    continue;
                }
                break;
            }
            self.expect(SyntaxKind::RParen, "expected ')' after with items");
        } else {
            loop {
                self.start_node(SyntaxKind::WithItem);
                let _ = self.parse_expression(0);
                if self.word_text() == Some("as") {
                    self.bump();
                    let checkpoint = self.builder.checkpoint();
                    let _ = self.parse_expression(0);
                    self.start_node_at(checkpoint, SyntaxKind::Target);
                    self.finish_node();
                }
                self.finish_node();
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    self.bump();
                    continue;
                }
                break;
            }
        }
        self.expect(SyntaxKind::Colon, "expected ':' after with header");
        self.parse_suite();
        self.finish_node();
    }

    fn parse_try_stmt(&mut self) {
        self.start_node(SyntaxKind::TryStmt);
        self.bump();
        self.expect(SyntaxKind::Colon, "expected ':' after try");
        self.parse_suite();
        while self.keyword_text() == Some("except") {
            self.start_node(SyntaxKind::ExceptClause);
            self.bump();
            if matches!(self.current_kind(), Some(SyntaxKind::Star)) {
                self.bump();
            }
            if !matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                let _ = self.parse_expression_list();
                if self.keyword_text() == Some("as") {
                    self.bump();
                    if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                        self.bump();
                    }
                }
            }
            self.expect(SyntaxKind::Colon, "expected ':' after except");
            self.parse_suite();
            self.finish_node();
        }
        if self.keyword_text() == Some("else") {
            self.start_node(SyntaxKind::ElseClause);
            self.bump();
            self.expect(SyntaxKind::Colon, "expected ':' after else");
            self.parse_suite();
            self.finish_node();
        }
        if self.keyword_text() == Some("finally") {
            self.start_node(SyntaxKind::FinallyClause);
            self.bump();
            self.expect(SyntaxKind::Colon, "expected ':' after finally");
            self.parse_suite();
            self.finish_node();
        }
        self.finish_node();
    }

    fn parse_match_stmt(&mut self) {
        self.start_node(SyntaxKind::MatchStmt);
        self.bump();
        let subject_checkpoint = self.builder.checkpoint();
        let _ = self.parse_expression(0);
        if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
            self.start_node_at(subject_checkpoint, SyntaxKind::TupleExpr);
            while matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Colon) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
                ) {
                    break;
                }
                let _ = self.parse_expression(0);
            }
            self.finish_node();
        }
        self.start_node_at(subject_checkpoint, SyntaxKind::SubjectExpr);
        self.finish_node();
        self.expect(SyntaxKind::Colon, "expected ':' after match subject");
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Newline | SyntaxKind::Nl)
        ) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Indent)) {
            self.start_node(SyntaxKind::StmtList);
            self.bump();
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::Dedent) | Some(SyntaxKind::Eof)
            ) {
                if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                    self.bump();
                    continue;
                }
                if self.word_text() == Some("case") {
                    self.start_node(SyntaxKind::MatchCase);
                    self.bump();
                    self.start_node(SyntaxKind::Pattern);
                    let mut round_depth = 0usize;
                    let mut bracket_depth = 0usize;
                    let mut brace_depth = 0usize;
                    let mut guard_started = false;
                    while !matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
                    ) {
                        match self.current_kind() {
                            Some(SyntaxKind::LParen) => round_depth += 1,
                            Some(SyntaxKind::RParen) if round_depth > 0 => round_depth -= 1,
                            Some(SyntaxKind::LBracket) => bracket_depth += 1,
                            Some(SyntaxKind::RBracket) if bracket_depth > 0 => bracket_depth -= 1,
                            Some(SyntaxKind::LBrace) => brace_depth += 1,
                            Some(SyntaxKind::RBrace) if brace_depth > 0 => brace_depth -= 1,
                            Some(SyntaxKind::Colon)
                                if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 =>
                            {
                                break;
                            }
                            Some(SyntaxKind::Keyword)
                                if self.keyword_text() == Some("if")
                                    && round_depth == 0
                                    && bracket_depth == 0
                                    && brace_depth == 0 =>
                            {
                                guard_started = true;
                                break;
                            }
                            _ => {}
                        }
                        self.bump();
                    }
                    self.finish_node();
                    if guard_started {
                        self.start_node(SyntaxKind::Guard);
                        self.bump();
                        let _ = self.parse_expression(0);
                        self.finish_node();
                    }
                    self.expect(SyntaxKind::Colon, "expected ':' after case pattern");
                    self.parse_suite();
                    self.finish_node();
                } else {
                    let before = self.index;
                    self.recover_to_sync();
                    if self.index == before {
                        break;
                    }
                }
            }
            self.expect(SyntaxKind::Dedent, "expected dedent after match cases");
            self.finish_node();
        }
        self.finish_node();
    }

    #[allow(dead_code)]
    fn parse_match_pattern(&mut self) {
        self.start_node(SyntaxKind::Pattern);
        if self.top_level_pattern_has_comma()
            && !matches!(
                self.current_kind(),
                Some(SyntaxKind::LParen | SyntaxKind::LBracket | SyntaxKind::LBrace)
            )
        {
            self.start_node(SyntaxKind::SequencePattern);
            self.start_node(SyntaxKind::PatternList);
            let mut guard = 0usize;
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::Colon) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
            ) && !(self.keyword_text() == Some("if"))
            {
                guard += 1;
                if guard > self.lex.tokens.len() * 2 + 16 {
                    break;
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    self.bump();
                    continue;
                }
                self.parse_match_pattern_primary();
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Pipe | SyntaxKind::Keyword)
                ) && (self.current_kind() == Some(SyntaxKind::Pipe)
                    || self.keyword_text() == Some("as"))
                {
                    if self.current_kind() == Some(SyntaxKind::Pipe) {
                        self.start_node(SyntaxKind::OrPattern);
                        self.bump();
                        self.parse_match_pattern_primary();
                        self.finish_node();
                    } else {
                        self.start_node(SyntaxKind::AsPattern);
                        self.bump();
                        if matches!(
                            self.current_kind(),
                            Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                        ) {
                            self.start_node(SyntaxKind::CapturePattern);
                            self.bump();
                            self.finish_node();
                        }
                        self.finish_node();
                    }
                }
            }
            self.finish_node();
            self.finish_node();
            self.finish_node();
            return;
        }
        self.parse_match_pattern_primary();

        while matches!(
            self.current_kind(),
            Some(SyntaxKind::Pipe | SyntaxKind::Keyword)
        ) && (self.current_kind() == Some(SyntaxKind::Pipe)
            || self.keyword_text() == Some("as"))
        {
            if self.current_kind() == Some(SyntaxKind::Pipe) {
                self.start_node(SyntaxKind::OrPattern);
                self.bump();
                self.parse_match_pattern_primary();
                self.finish_node();
            } else {
                self.start_node(SyntaxKind::AsPattern);
                self.bump();
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                ) {
                    self.start_node(SyntaxKind::CapturePattern);
                    self.bump();
                    self.finish_node();
                }

                self.finish_node();
            }
        }
        self.finish_node();
    }

    #[allow(dead_code)]
    fn top_level_pattern_has_comma(&self) -> bool {
        let mut round_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut brace_depth = 0usize;
        for token in &self.lex.tokens[self.index..] {
            match token.kind {
                TokenKind::Punctuation("(") => round_depth += 1,
                TokenKind::Punctuation(")") if round_depth > 0 => round_depth -= 1,
                TokenKind::Punctuation("[") => bracket_depth += 1,
                TokenKind::Punctuation("]") if bracket_depth > 0 => bracket_depth -= 1,
                TokenKind::Punctuation("{") => brace_depth += 1,
                TokenKind::Punctuation("}") if brace_depth > 0 => brace_depth -= 1,
                TokenKind::Punctuation(",")
                    if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 =>
                {
                    return true;
                }
                TokenKind::Punctuation(":")
                    if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 =>
                {
                    break;
                }
                TokenKind::Keyword("if")
                    if round_depth == 0 && bracket_depth == 0 && brace_depth == 0 =>
                {
                    break;
                }
                TokenKind::Newline => break,
                _ => {}
            }
        }
        false
    }

    #[allow(dead_code)]
    fn parse_match_pattern_primary(&mut self) {
        match self.current_kind() {
            Some(SyntaxKind::Minus) => {
                self.start_node(SyntaxKind::SignedPatternNumber);
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::Number)) {
                    self.bump();
                }
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Plus | SyntaxKind::Minus)
                ) {
                    self.bump();
                    if matches!(self.current_kind(), Some(SyntaxKind::Number)) {
                        self.bump();
                    }
                }
                self.finish_node();
            }
            Some(SyntaxKind::Number) => {
                let next = self.lex.tokens.get(self.index + 1).map(|token| token.kind);
                if matches!(
                    next,
                    Some(TokenKind::Operator("+") | TokenKind::Operator("-"))
                ) {
                    self.start_node(SyntaxKind::SignedPatternNumber);
                    self.bump();
                    if matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Plus | SyntaxKind::Minus)
                    ) {
                        self.bump();
                        if matches!(self.current_kind(), Some(SyntaxKind::Number)) {
                            self.bump();
                        }
                    }
                    self.finish_node();
                } else {
                    self.start_node(SyntaxKind::LiteralPattern);
                    self.bump();
                    self.finish_node();
                }
            }
            Some(SyntaxKind::String)
            | Some(SyntaxKind::TrueKw)
            | Some(SyntaxKind::FalseKw)
            | Some(SyntaxKind::NoneKw)
            | Some(SyntaxKind::Ellipsis) => {
                self.start_node(SyntaxKind::LiteralPattern);
                self.bump();
                self.finish_node();
            }
            Some(SyntaxKind::Star) => {
                self.start_node(SyntaxKind::StarPattern);
                self.bump();
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                ) {
                    self.start_node(SyntaxKind::CapturePattern);
                    self.bump();
                    self.finish_node();
                }
                self.finish_node();
            }
            Some(SyntaxKind::LParen) => self.parse_group_or_sequence_pattern(),
            Some(SyntaxKind::LBracket) => self.parse_sequence_pattern(),
            Some(SyntaxKind::LBrace) => self.parse_mapping_pattern(),
            Some(SyntaxKind::Ident | SyntaxKind::Keyword) => {
                if self.ident_text() == Some("_") || self.word_text() == Some("_") {
                    self.start_node(SyntaxKind::WildcardPattern);
                    self.bump();
                    self.finish_node();
                } else {
                    let next = self.lex.tokens.get(self.index + 1).map(|token| token.kind);
                    if matches!(
                        next,
                        Some(TokenKind::Punctuation("(") | TokenKind::Punctuation("."))
                    ) {
                        if matches!(next, Some(TokenKind::Punctuation("("))) {
                            self.start_node(SyntaxKind::ClassPattern);
                            self.bump();
                            self.parse_pattern_argument_list(SyntaxKind::RParen);
                            self.finish_node();
                        } else {
                            let dotted_is_class = self.lex.tokens[self.index..]
                                .iter()
                                .take_while(|token| {
                                    !matches!(
                                        token.kind,
                                        TokenKind::Punctuation(":")
                                            | TokenKind::Punctuation(",")
                                            | TokenKind::Punctuation("|")
                                            | TokenKind::Keyword("if")
                                            | TokenKind::Newline
                                    )
                                })
                                .any(|token| matches!(token.kind, TokenKind::Punctuation("(")));
                            if dotted_is_class {
                                self.start_node(SyntaxKind::ClassPattern);
                                self.parse_dotted_pattern_name();
                                self.parse_pattern_argument_list(SyntaxKind::RParen);
                                self.finish_node();
                            } else {
                                self.start_node(SyntaxKind::ValuePattern);
                                self.parse_dotted_pattern_name();
                                self.finish_node();
                            }
                        }
                    } else {
                        self.start_node(SyntaxKind::CapturePattern);
                        self.bump();
                        self.finish_node();
                    }
                }
            }
            _ => {
                self.start_node(SyntaxKind::Pattern);
                self.bump();
                self.finish_node();
            }
        }
    }

    #[allow(dead_code)]
    fn parse_dotted_pattern_name(&mut self) {
        while matches!(
            self.current_kind(),
            Some(SyntaxKind::Ident | SyntaxKind::Keyword)
        ) {
            self.bump();
            if matches!(self.current_kind(), Some(SyntaxKind::Dot)) {
                self.bump();
                continue;
            }
            break;
        }
    }

    #[allow(dead_code)]
    fn parse_group_or_sequence_pattern(&mut self) {
        if self.lex.tokens[self.index..]
            .iter()
            .take_while(|token| {
                !matches!(token.kind, TokenKind::Punctuation(")") | TokenKind::Newline)
            })
            .any(|token| matches!(token.kind, TokenKind::Punctuation(",")))
        {
            self.start_node(SyntaxKind::SequencePattern);
            self.bump();
            self.parse_pattern_argument_list(SyntaxKind::RParen);
            self.finish_node();
        } else {
            self.start_node(SyntaxKind::GroupPattern);
            self.bump();
            if matches!(self.current_kind(), Some(SyntaxKind::RParen)) {
                self.bump();
            } else {
                self.parse_match_pattern();
            }
            self.expect(SyntaxKind::RParen, "expected ')' after group pattern");
            self.finish_node();
        }
    }

    #[allow(dead_code)]
    fn parse_sequence_pattern(&mut self) {
        self.start_node(SyntaxKind::SequencePattern);
        self.bump();
        self.start_node(SyntaxKind::PatternList);
        let mut guard = 0usize;
        while !matches!(
            self.current_kind(),
            Some(SyntaxKind::RBracket | SyntaxKind::Newline | SyntaxKind::Eof)
        ) {
            guard += 1;
            if guard > self.lex.tokens.len() * 2 + 16 {
                break;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                continue;
            }
            self.parse_match_pattern_primary();
        }
        self.finish_node();
        self.expect(SyntaxKind::RBracket, "expected ']' after sequence pattern");
        self.finish_node();
    }

    #[allow(dead_code)]
    fn parse_mapping_pattern(&mut self) {
        self.start_node(SyntaxKind::MappingPattern);
        self.bump();
        self.start_node(SyntaxKind::PatternList);
        let mut guard = 0usize;
        while !matches!(
            self.current_kind(),
            Some(SyntaxKind::RBrace | SyntaxKind::Newline | SyntaxKind::Eof)
        ) {
            guard += 1;
            if guard > self.lex.tokens.len() * 2 + 16 {
                break;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::StarStar)) {
                self.start_node(SyntaxKind::DoubleStarPattern);
                self.bump();
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                ) {
                    self.start_node(SyntaxKind::CapturePattern);
                    self.bump();
                    self.finish_node();
                }
                self.finish_node();
            } else {
                self.start_node(SyntaxKind::KeyValuePattern);
                let _ = self.parse_expression(0);
                if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                    self.bump();
                    self.parse_match_pattern_primary();
                    while matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Pipe | SyntaxKind::Keyword)
                    ) && (self.current_kind() == Some(SyntaxKind::Pipe)
                        || self.keyword_text() == Some("as"))
                    {
                        if self.current_kind() == Some(SyntaxKind::Pipe) {
                            self.start_node(SyntaxKind::OrPattern);
                            self.bump();
                            self.parse_match_pattern_primary();
                            self.finish_node();
                        } else {
                            self.start_node(SyntaxKind::AsPattern);
                            self.bump();
                            if matches!(
                                self.current_kind(),
                                Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                            ) {
                                self.start_node(SyntaxKind::CapturePattern);
                                self.bump();
                                self.finish_node();
                            }
                            self.finish_node();
                        }
                    }
                }
                self.finish_node();
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
            }
        }
        self.finish_node();
        self.expect(SyntaxKind::RBrace, "expected '}' after mapping pattern");
        self.finish_node();
    }

    #[allow(dead_code)]
    fn parse_pattern_argument_list(&mut self, close: SyntaxKind) {
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.bump();
        }
        self.start_node(SyntaxKind::PatternList);
        let mut guard = 0usize;
        while self.current_kind() != Some(close)
            && !matches!(
                self.current_kind(),
                Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
            )
        {
            guard += 1;
            if guard > self.lex.tokens.len() * 2 + 16 {
                break;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                continue;
            }
            if matches!(
                self.current_kind(),
                Some(SyntaxKind::Ident | SyntaxKind::Keyword)
            ) && self
                .lex
                .tokens
                .get(self.index + 1)
                .is_some_and(|token| matches!(token.kind, TokenKind::Operator("=")))
            {
                self.start_node(SyntaxKind::KeywordPattern);
                self.bump();
                self.expect(SyntaxKind::Equal, "expected '=' after keyword pattern");
                self.parse_match_pattern_primary();
                self.finish_node();
            } else {
                self.parse_match_pattern_primary();
            }
        }
        self.finish_node();
        self.expect(close, "expected ')' after pattern");
    }

    pub(super) fn parse_suite(&mut self) {
        self.start_node(SyntaxKind::Suite);
        let mut had_line_break = self.current_has_leading_nl();
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Newline | SyntaxKind::Nl)
        ) {
            self.bump();
            had_line_break = true;
        }
        if had_line_break && matches!(self.current_kind(), Some(SyntaxKind::Indent)) {
            self.bump();
            let mut guard = 0usize;
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::Dedent) | Some(SyntaxKind::Eof)
            ) {
                guard += 1;
                if guard > self.lex.tokens.len() * 4 + 16 {
                    self.recover_to_sync();
                    break;
                }
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Newline | SyntaxKind::Nl)
                ) {
                    self.bump();
                    continue;
                }
                let before = self.index;
                self.parse_statement();
                if self.index == before {
                    self.recover_to_sync();
                }
            }
            self.expect(SyntaxKind::Dedent, "expected block dedent");
        } else if had_line_break {
            self.error(
                "expected indented block",
                super::current_span(self.current()),
                super::current_text(self.current()),
            );
        } else {
            self.parse_simple_stmt();
        }
        self.finish_node();
    }

    pub(super) fn parse_call_parameters(&mut self) {
        self.bump();
        let mut guard = 0usize;
        let mut saw_star = false;
        let mut saw_var_keyword = false;
        let mut saw_slash = false;
        let mut saw_default = false;
        while !matches!(
            self.current_kind(),
            Some(SyntaxKind::RParen) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
        ) {
            guard += 1;
            if guard > self.lex.tokens.len() * 2 + 16 {
                self.error(
                    "parameter parser progress guard exceeded",
                    super::current_span(self.current()),
                    super::current_text(self.current()),
                );
                break;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                continue;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Slash)) {
                if saw_var_keyword {
                    let span = super::current_span(self.current());
                    self.error(
                        "parameters cannot follow var-keyword parameter",
                        span,
                        "/".to_string(),
                    );
                }
                if saw_slash {
                    let span = super::current_span(self.current());
                    self.error("/ may appear only once", span, "/".to_string());
                }
                saw_slash = true;
                self.bump();
                continue;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::StarStar)) {
                if saw_var_keyword {
                    let span = super::current_span(self.current());
                    self.error(
                        "arguments cannot follow var-keyword parameter",
                        span,
                        "**".to_string(),
                    );
                }
                saw_var_keyword = true;
                self.start_node(SyntaxKind::KwargParam);
                self.bump();
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                ) {
                    self.bump();
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                    self.start_node(SyntaxKind::Annotation);
                    self.bump();
                    let _ = self.parse_expression(0);
                    self.finish_node();
                }
                self.finish_node();
                continue;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Star)) {
                if saw_star {
                    let span = super::current_span(self.current());
                    self.error("* may appear only once", span, "*".to_string());
                }
                saw_star = true;
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    if matches!(
                        self.lex.tokens.get(self.index + 1).map(|token| token.kind),
                        Some(TokenKind::Punctuation(")") | TokenKind::Punctuation(","))
                    ) {
                        let span = super::current_span(self.current());
                        self.error(
                            "named parameters must follow bare *",
                            span,
                            super::current_text(self.current()),
                        );
                    }
                    continue;
                }
                self.start_node(SyntaxKind::VarargParam);
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Ident | SyntaxKind::Keyword)
                ) {
                    self.bump();
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                    self.start_node(SyntaxKind::Annotation);
                    self.bump();
                    let _ = self.parse_expression(0);
                    self.finish_node();
                }
                self.finish_node();
                continue;
            }
            self.start_node(SyntaxKind::Param);
            if saw_var_keyword {
                let span = super::current_span(self.current());
                self.error(
                    "parameters cannot follow var-keyword parameter",
                    span,
                    super::current_text(self.current()),
                );
            }
            let param_span = super::current_span(self.current());
            let param_text = super::current_text(self.current());
            self.bump();
            if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                self.start_node(SyntaxKind::Annotation);
                self.bump();
                let _ = self.parse_expression(0);
                self.finish_node();
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
                self.start_node(SyntaxKind::DefaultValue);
                self.bump();
                let _ = self.parse_expression(0);
                self.finish_node();
                saw_default = true;
            } else if saw_default {
                self.error(
                    "parameter without a default follows parameter with a default",
                    param_span,
                    param_text,
                );
            }
            self.finish_node();
        }
        self.expect(SyntaxKind::RParen, "expected ')' after parameters");
    }

    pub(super) fn recover_to_sync(&mut self) {
        let mut guard = 0usize;
        while !matches!(
            self.current_kind(),
            Some(SyntaxKind::Newline)
                | Some(SyntaxKind::Dedent)
                | Some(SyntaxKind::Indent)
                | Some(SyntaxKind::Eof)
        ) {
            guard += 1;
            if guard > self.lex.tokens.len() + 16 {
                break;
            }
            self.bump();
        }
    }

    pub(super) fn keyword_text(&self) -> Option<&'a str> {
        match self.current()?.kind {
            TokenKind::Keyword(text) => Some(text),
            _ => None,
        }
    }

    pub(super) fn word_text(&self) -> Option<&'a str> {
        self.keyword_text().or_else(|| self.ident_text())
    }

    pub(super) fn ident_text(&self) -> Option<&'a str> {
        match self.current()?.kind {
            TokenKind::Identifier(text) => Some(text),
            _ => None,
        }
    }

    pub(super) fn soft_keyword_text(&self) -> Option<&'a str> {
        self.ident_text().filter(|text| {
            matches!(
                *text,
                "enamldef" | "template" | "pragma" | "attr" | "event" | "const" | "alias" | "func"
            )
        })
    }

    fn looks_like_lazy_import(&self) -> bool {
        self.lex.tokens.get(self.index + 1).is_some_and(|token| {
            matches!(
                token.kind,
                TokenKind::Keyword("import") | TokenKind::Keyword("from")
            )
        })
    }
}
